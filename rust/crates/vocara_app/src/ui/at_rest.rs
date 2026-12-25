//! At rest the window is not drawn: with nothing playing, moving or being
//! worked on, no screen asks for a frame, and no subscription sends a message
//! (the whole app is drawn again after each). A page that repaints for
//! nothing keeps a Mac's processors from sleeping, and its battery from
//! lasting. Each screen is run here as the run loop runs it, until nothing
//! is asked for any more; the song page, over the native engine and with
//! everything it can show switched on, in its own tests
//! (`song_practice_detail_screen::tests::at_rest`).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use iced::advanced::subscription::{self, into_recipes};
use iced::futures::{stream, StreamExt};
use iced::time::Instant;
use iced::{window, Element, Event, Size, Subscription, Task};
use vocara_model::config::environment::AppEnvironment;
use vocara_model::models::technique::Technique;
use vocara_model::models::technique_media::{TechniqueMedia, TechniqueMediaKind};
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::new_id;
use vocara_services::audio_dsp::write_wav_mono;

use crate::app::library::{Library, LibraryOpen};
use crate::app::{App, Boot, LibraryEvent, Message};
use crate::router;
use crate::services::Services;
use crate::ui::core::widgets::animated::testing::Frames;
use crate::ui::home::testing::run_task;
use crate::ui::settings::settings_screen;
use crate::ui::technique_library::widgets::technique_detail_screen;

/// How long a screen must ask for nothing: longer than any timer's period.
const A_MINUTE: Duration = Duration::from_secs(60);

/// The most often a caret at rest is drawn: as it blinks.
const BLINK: Duration = Duration::from_millis(400);

/// What a screen settles into.
#[derive(Debug, PartialEq)]
pub(crate) enum Rest {
    /// Nothing is drawn any more.
    Still,
    /// Only the caret of the field with the keyboard is, as it blinks.
    Blinking,
}

/// What a window runs: the app, or a screen of it.
pub(crate) trait Shown {
    type Message: Send + 'static;

    fn view(&self) -> Element<'_, Self::Message>;

    fn subscription(&self) -> Subscription<Self::Message>;

    /// Takes `message`, and what it leads to.
    fn take_in(&mut self, message: Self::Message);
}

/// A window as the run loop runs it, on a clock that skips to the next thing
/// due.
pub(crate) struct Window<T> {
    pub shown: T,
    frames: Frames,
    at: Instant,
}

impl<T: Shown> Window<T> {
    pub fn over(shown: T) -> Self {
        Self {
            shown,
            frames: Frames::new(Size::new(1440.0, 900.0)),
            at: Instant::now(),
        }
    }

    /// Draws the window once, hands it `events`, and has it take what they
    /// lead to.
    pub fn hand(&mut self, events: &[Event]) {
        self.at = self.at.max(Instant::now());
        let (messages, _) = self.frames.pass(self.shown.view(), events, self.at);
        for message in messages {
            self.shown.take_in(message);
        }
    }

    /// Runs the window until it rests; fails after a thousand frames, more
    /// than any animation takes.
    pub fn settle(&mut self, what: &str) -> Rest {
        let mut blinks = 0;
        for _ in 0..1000 {
            self.at = self.at.max(Instant::now());
            let (mut messages, _) = self.frames.pass(self.shown.view(), &[], self.at);
            let next = self.frames.next(self.at);
            let wait = next.map_or(A_MINUTE, |next| next - self.at);
            messages.extend(heard(self.shown.subscription(), self.at, wait));
            if messages.is_empty() {
                match next {
                    None => return Rest::Still,
                    Some(_) if wait >= BLINK => blinks += 1,
                    Some(_) => blinks = 0,
                }
                if blinks == 10 {
                    return Rest::Blinking;
                }
            } else {
                blinks = 0;
            }
            for message in messages {
                self.shown.take_in(message);
            }
            self.at += wait.min(Duration::from_secs(1));
        }
        panic!("{what}: still drawn after a thousand frames");
    }
}

impl Shown for App {
    type Message = Message;

    fn view(&self) -> Element<'_, Message> {
        App::view(self)
    }

    fn subscription(&self) -> Subscription<Message> {
        App::subscription(self)
    }

    fn take_in(&mut self, message: Message) {
        let mut queue = VecDeque::from([message]);
        while let Some(message) = queue.pop_front() {
            let task: Task<Message> = self.update(message);
            queue.extend(run_task(task));
        }
    }
}

/// The app over `library`, at `start`.
fn open(library: &Arc<Library>, start: &str) -> Window<App> {
    let mut boot = Boot::new(AppEnvironment::Dev);
    boot.start = Some(start.to_string());
    boot.services = Services::detached;
    let (app, _open) = App::new(boot);
    let mut window = Window::over(app);
    window
        .shown
        .take_in(Message::Library(LibraryEvent::Finished(
            LibraryOpen::Opened(Arc::clone(library)),
        )));
    window
}

/// What `subscription` sends within `time` of a frame drawn at `at`, the
/// clock skipping over the waits. What each stream sends as it starts is
/// left out: the run loop starts one once.
pub(crate) fn heard<M: Send + 'static>(
    subscription: Subscription<M>,
    at: Instant,
    time: Duration,
) -> Vec<M> {
    const STARTED: Duration = Duration::from_millis(1);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .expect("a runtime");
    runtime.block_on(async {
        let frame = subscription::Event::Interaction {
            window: window::Id::unique(),
            event: Event::Window(window::Event::RedrawRequested(at)),
            status: iced::event::Status::Ignored,
        };
        let begun = tokio::time::Instant::now();
        let streams = into_recipes(subscription).into_iter().map(|recipe| {
            let frame = frame.clone();
            let events = stream::once(async move {
                tokio::time::sleep_until(begun + STARTED).await;
                frame
            });
            recipe.stream(events.chain(stream::pending()).boxed())
        });
        stream::select_all(streams)
            .map(|message| (begun.elapsed(), message))
            .take_until(tokio::time::sleep_until(begun + STARTED + time))
            .filter_map(|(sent, message)| async move { (sent >= STARTED).then_some(message) })
            .collect()
            .await
    })
}

/// A second of a tone, as an example's file.
fn tone(dir: &std::path::Path) -> String {
    let samples: Vec<f32> = (0..44_100).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
    let path = dir.join("tone.wav");
    std::fs::write(&path, write_wav_mono(&samples, 44_100)).expect("a wav");
    path.to_string_lossy().into_owned()
}

/// A library holding a song and a technique with an example, their ids, and
/// the folder its file is in.
fn seeded() -> (Arc<Library>, String, String, tempfile::TempDir) {
    let library = Arc::new(Library::in_memory());
    let files = tempfile::tempdir().expect("a temp dir");
    let now = DateTime::local_ymd(2026, 6, 20);
    let technique = Technique {
        summary: "Brightens the tone.".into(),
        tags: vec!["Tone".into()],
        media: vec![TechniqueMedia {
            id: new_id(),
            path: tone(files.path()),
            kind: TechniqueMediaKind::Audio,
            label: "Example".into(),
            added_at: now,
        }],
        ..Technique::new(new_id(), "Twang", now, now)
    };
    library
        .technique_repo
        .save_technique(&technique)
        .expect("a technique");
    let song = library
        .song_repo
        .create_practice("Seeded song")
        .expect("a song");
    (library, song.id, technique.id, files)
}

#[test]
fn every_page_rests_as_opened() {
    let (library, song, technique, _files) = seeded();
    for start in [
        "/".to_string(),
        "/techniques".to_string(),
        "/settings".to_string(),
        router::song_practice(&song),
        router::technique_detail(&technique),
    ] {
        let mut window = open(&library, &start);
        assert_eq!(window.settle(&start), Rest::Still, "{start}");
    }
}

#[test]
fn a_technique_being_edited_and_the_licenses_rest() {
    let (library, _, technique, _files) = seeded();
    let mut window = open(&library, &router::technique_detail(&technique));
    let (id, _) = window.shown.top().expect("running");
    window.shown.take_in(Message::Technique(
        id,
        technique_detail_screen::Message::Edit,
    ));
    assert_eq!(window.settle("edited"), Rest::Still);

    let mut window = open(&library, "/settings");
    let (id, _) = window.shown.top().expect("running");
    window.shown.take_in(Message::Settings(
        id,
        settings_screen::Message::OpenLicenses,
    ));
    assert_eq!(window.settle("the licenses"), Rest::Still);
}
