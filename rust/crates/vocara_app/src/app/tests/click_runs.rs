//! Runs of clicks on one spot, on each thing that asks before it deletes, in
//! a window where the question's red Delete comes up right there: however
//! slow, up to the pause that ends a run (`last_press`), they delete nothing.
//! And that a click which is meant still is one.

use std::borrow::Cow;
use std::collections::VecDeque;

use iced::advanced::widget::operation::black_box;
use iced::mouse::{self, Button};
use iced::{Event, Point, Rectangle, Vector};
use iced_test::selector::{Candidate, Selector};
use iced_test::Simulator;
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::song_practice::SongPractice;
use vocara_model::models::take_version::TakeVersion;
use vocara_model::models::technique::Technique;
use vocara_model::util::dart_date_time::DateTime;
use vocara_services::audio_dsp::write_wav_mono;

use super::*;
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::font;
use crate::ui::core::widgets::animated::testing::{move_to, Frames, MS};
use crate::ui::core::widgets::last_press::{self, RUN_PAUSE};
use crate::ui::core::widgets::pan_zoom::testing::handled_at;
use crate::ui::home::testing::run_task;
use crate::ui::song_practice_detail::widgets::song_practice_detail_screen::DELETE_INTERPRETATION;
use crate::ui::song_practice_detail::widgets::track_context_menu::{
    DELETE_CLIP, DELETE_NOTE, DELETE_TAKE,
};

/// A window to line a menu's row up in, wide enough for lanes under it.
const WIDTH: f32 = 1200.0;

/// The gaps between the clicks of a run, in milliseconds.
const PACES: [u32; 8] = [60, 200, 360, 380, 400, 500, 700, 950];

/// Runs `task` and everything it leads to.
fn settle(app: &mut App, task: Task<Message>) {
    let mut queue: VecDeque<Message> = run_task(task).into();
    while let Some(message) = queue.pop_front() {
        let task = app.update(message);
        queue.extend(run_task(task));
    }
}

fn feed(app: &mut App, messages: Vec<Message>) {
    for message in messages {
        let task = app.update(message);
        settle(app, task);
    }
    // Its dialogs all the way in, or gone: as soon as any may be answered.
    app.on_screen();
}

/// The app at `start` over `library`, every task run.
fn opened(library: Arc<Library>, start: &str) -> App {
    let mut boot = Boot::new(AppEnvironment::Dev);
    boot.start = Some(start.to_string());
    let (mut app, _open) = App::new(boot);
    let task = app.update(Message::Library(LibraryEvent::Finished(
        LibraryOpen::Opened(library),
    )));
    settle(&mut app, task);
    app
}

/// Notes in `shown` where each text reading `label` shows, the last drawn
/// last.
fn noting<'a>(
    label: &'a str,
    shown: &'a mut Vec<Rectangle>,
) -> impl FnMut(Candidate<'_>) -> Option<()> + Send + use<'a> {
    move |candidate| {
        if let Candidate::Text {
            content,
            visible_bounds: Some(bounds),
            ..
        } = candidate
        {
            if content == label {
                shown.push(bounds);
            }
        }
        None
    }
}

/// Where each text of the app reading `label` shows in a new window of
/// `size` ([`noting`]).
fn all(app: &App, size: Size, label: &str) -> Vec<Rectangle> {
    let mut settings = settings();
    settings.fonts = font::FACES
        .iter()
        .copied()
        .chain([icons::FONT_BYTES])
        .map(Cow::Borrowed)
        .collect();
    let mut shown = Vec::new();
    let _ = Simulator::with_size(settings, size, app.view()).find(noting(label, &mut shown));
    shown
}

/// The app in its window, drawn as it asks to be, on the test's clock.
struct Screen {
    app: App,
    size: Size,
    window: Frames,
    pointer: Point,
    /// When it was last drawn.
    now: Instant,
}

impl Screen {
    fn new(app: App, size: Size) -> Self {
        // One that has had no press.
        last_press::forget();
        let mut screen = Self {
            app,
            size,
            window: Frames::new(size),
            pointer: Point::ORIGIN,
            now: Instant::now(),
        };
        screen.feed_in(&[], screen.now);
        screen
    }

    /// Draws a frame at `at`, then hands in `events`: the app has what comes
    /// of them.
    fn feed_in(&mut self, events: &[Event], at: Instant) {
        let messages = handled_at(at, || {
            let (messages, held) = self.window.pass(self.app.view(), events, at);
            assert!(held.is_empty(), "one at a time");
            messages
        });
        self.now = at;
        if !messages.is_empty() {
            feed(&mut self.app, messages);
        }
    }

    /// Draws each frame asked for before `at`, and the ones by which what
    /// the app did last is on screen.
    fn drawn(&mut self, at: Instant) {
        for _ in 0..3 {
            if self.now + 16 * MS < at {
                self.feed_in(&[], self.now + 16 * MS);
            }
        }
        while let Some(next) = self.window.next(self.now).filter(|next| *next < at) {
            self.feed_in(&[], next);
        }
    }

    /// Moves the pointer to `to`, if it is not there, and clicks `button` at
    /// `at`, held 40 ms.
    fn click_with(&mut self, button: Button, to: Point, at: Instant) {
        self.drawn(at);
        if self.pointer != to {
            self.pointer = to;
            self.window.point_at(to);
            self.feed_in(&[move_to(to)], at - MS);
        }
        self.feed_in(&[Event::Mouse(mouse::Event::ButtonPressed(button))], at);
        let released = Event::Mouse(mouse::Event::ButtonReleased(button));
        self.feed_in(&[released], at + 40 * MS);
    }

    fn click(&mut self, to: Point, at: Instant) {
        self.click_with(Button::Left, to, at);
    }

    /// Where each text reading `label` shows ([`noting`]).
    fn all(&mut self, label: &str) -> Vec<Rectangle> {
        let mut shown = Vec::new();
        let mut find = noting(label, &mut shown).find();
        self.window
            .operate(self.app.view(), &mut black_box(&mut find));
        drop(find);
        shown
    }
}

/// Where a dialog's `label` shows against the window's centre, where a
/// dialog is at any size.
fn from_centre(app: &App, label: &str) -> Rectangle {
    let size = Size::new(1280.0, 800.0);
    let shown = *all(app, size, label).last().expect(label);
    shown - Vector::new(size.width / 2.0, size.height / 2.0)
}

/// The window, of a size the app's may have, in which one of `spots` lies on
/// the button whose label shows at `label` against its centre, and where it
/// does.
fn lined_up(label: Rectangle, spots: impl Fn(Size) -> Vec<Point>) -> (Size, Point) {
    for width in (960..=1920).step_by(8).map(|width| width as f32) {
        let centre = width / 2.0 + label.center_x();
        for spot in spots(Size::new(width, 900.0)) {
            // The dialog's buttons at the spot's height.
            let height = (2.0 * (spot.y - label.center_y())).round();
            if (spot.x - centre).abs() > label.width / 2.0 + 8.0
                || !(MIN_WINDOW_SIZE.height..=1400.0).contains(&height)
            {
                continue;
            }
            let size = Size::new(width, height);
            if spots(size).iter().any(|at| at.distance(spot) < 1.0) {
                return (size, spot);
            }
        }
    }
    panic!("no window lines one up");
}

/// A page with something on it to delete, and how much of it there is left.
struct Opened {
    app: App,
    left: Box<dyn Fn() -> usize>,
}

/// Runs of clicks at `at` on what `open` opens in a window of `size`, whose
/// first asks to delete something: `ready` has it on screen, from the time
/// given, for a click at the time it says. None of eight clicks, at any
/// pace, answers the question. One after a pause deletes: the runs were on
/// its Delete.
fn runs(
    open: impl Fn() -> Opened,
    size: Size,
    at: Point,
    ready: impl Fn(&mut Screen, Instant) -> Instant,
) {
    for apart in PACES {
        let Opened { app, left } = open();
        let all_of_it = left();
        let mut screen = Screen::new(app, size);
        let now = screen.now + 16 * MS;
        let first = ready(&mut screen, now);
        let mut last = first;
        for n in 0..8 {
            last = first + n * apart * MS;
            screen.click(at, last);
            let after = (screen.app.dialogs(), left());
            assert_eq!(after, (1, all_of_it), "click {}, {apart} ms apart", n + 1);
        }
        screen.click(at, last + RUN_PAUSE + 40 * MS);
        let after = (screen.app.dialogs(), left());
        assert_eq!(after, (0, all_of_it - 1), "after a pause, {apart} ms apart");
    }
}

fn day() -> DateTime {
    DateTime::local_ymd(2026, 6, 20)
}

/// The id of the `n`th `thing`.
fn id(thing: &str, n: i64) -> String {
    format!("{thing}-{n:026}")
}

fn trash() -> String {
    char::from(Icon::Trash2).to_string()
}

/// Home, over sixteen practices.
fn home() -> Opened {
    let library = Arc::new(Library::in_memory());
    for n in 1..=16 {
        let title = format!("Practice {n}");
        library.song_repo.create_practice(&title).expect("created");
    }
    let app = opened(library.clone(), crate::router::HOME);
    let left = move || library.song_repo.list_practice_summaries().unwrap().len();
    Opened {
        app,
        left: Box::new(left),
    }
}

/// The technique library at `start`, holding thirty techniques.
fn techniques(start: impl Fn(&str) -> String) -> Opened {
    let library = Arc::new(Library::in_memory());
    for n in 10..40 {
        let name = format!("Technique {n}");
        let technique = Technique::new(id("technique", n), name, day(), day());
        let saved = library.technique_repo.save_technique(&technique);
        saved.expect("saved");
    }
    let app = opened(library.clone(), &start(&id("technique", 10)));
    let left = move || library.technique_repo.list_techniques().unwrap().len();
    Opened {
        app,
        left: Box::new(left),
    }
}

/// Where the question a click on the first `label` asks has its Delete,
/// against the window's centre.
fn delete_of(mut app: App, label: &str) -> Rectangle {
    let size = Size::new(1280.0, 800.0);
    let at = all(&app, size, label)[0].center();
    let mut screen = Screen::new(app, size);
    screen.click(at, screen.now + 16 * MS);
    app = screen.app;
    assert_eq!(app.dialogs(), 1);
    from_centre(&app, "Delete")
}

/// Runs of clicks on a card's trash.
fn runs_on_a_trash(open: fn() -> Opened) {
    let delete = delete_of(open().app, &trash());
    let app = open().app;
    let (size, at) = lined_up(delete, |size| {
        all(&app, size, &trash())
            .iter()
            .map(Rectangle::center)
            .collect()
    });
    runs(open, size, at, |_, now| now);
}

/// Clicks on a practice's trash 0.4 s apart or more, in a window where the
/// dialog's Delete comes up right over it, deleted the practice for good by
/// the third.
#[test]
fn no_run_of_clicks_on_a_cards_trash_deletes_the_practice() {
    runs_on_a_trash(home);
}

#[test]
fn no_run_of_clicks_on_a_techniques_trash_deletes_it() {
    runs_on_a_trash(|| techniques(|_| crate::router::TECHNIQUE_LIBRARY.to_string()));
}

/// Clicks on the technique page's Save 0.4 s apart asked to delete what the
/// first had saved, by the trash that took Save's place.
#[test]
fn no_run_of_clicks_on_save_asks_to_delete_the_technique() {
    let size = Size::new(WIDTH, 800.0);
    for apart in PACES {
        let Opened { app, left } = techniques(crate::router::technique_detail);
        let mut screen = Screen::new(app, size);
        let now = screen.now;
        let edit = screen.all("Edit")[0].center();
        screen.click(edit, now + 16 * MS);
        let save = screen.all("Save")[0].center();
        let first = now + 2000 * MS;
        let mut last = first;
        for n in 0..8 {
            last = first + n * apart * MS;
            screen.click(save, last);
            assert!(!screen.all("Edit").is_empty(), "saved");
            assert_eq!(screen.app.dialogs(), 0, "click {}, {apart} ms", n + 1);
        }
        screen.click(save, last + RUN_PAUSE + 40 * MS);
        assert_eq!(screen.app.dialogs(), 1, "after a pause, {apart} ms apart");
        assert_eq!(left(), 30);
    }
}

/// A practice of eight takes, the last ten seconds long, the others'
/// `takes_ms`, each with a note every 100 ms of its second half if `noted`;
/// two interpretations beside the takes' own; and how much of what `count`
/// counts it holds.
fn song(takes_ms: i64, noted: bool, count: fn(&SongPractice) -> usize) -> Opened {
    let library = Arc::new(Library::in_memory());
    let created = library.song_repo.create_practice("Song").expect("created");
    let dir = tempfile::tempdir().expect("a temp dir");
    let take = |n: i64| {
        let ms = if n == 8 { 10_000 } else { takes_ms };
        let file = dir.path().join(format!("take{n}.wav"));
        std::fs::write(&file, write_wav_mono(&vec![0.1; ms as usize], 1000)).expect("a wav");
        let mut take = AudioTrack {
            version_id: created.active_version_id.clone(),
            ..AudioTrack::new(
                id("take", n),
                AudioTrackKind::Vocal,
                format!("Take {n}"),
                day(),
            )
            .with_audio(file.to_string_lossy(), 0, ms, Vec::new())
        };
        if noted {
            take.notes = (50..95)
                .map(|at| PracticeNote {
                    id: id("note", n * 1000 + at),
                    position_ms: at * 100,
                    end_ms: None,
                    content: "Breath".into(),
                    created_at: day(),
                    updated_at: day(),
                })
                .collect();
        }
        Arc::new(take)
    };
    let mut versions = created.versions.clone();
    versions.extend(
        [(1, "Softer"), (2, "Belted")]
            .map(|(n, name)| Arc::new(TakeVersion::new(id("version", n), name, day()))),
    );
    let practice = SongPractice {
        vocal_tracks: (1..=8).map(take).collect(),
        versions,
        ..created.clone()
    };
    library.song_repo.save_practice(&practice).expect("saved");
    let app = opened(library.clone(), &crate::router::song_practice(&created.id));
    let left = move || {
        let _files = &dir;
        count(&library.song_repo.get_practice(&created.id).expect("kept"))
    };
    Opened {
        app,
        left: Box::new(left),
    }
}

/// Runs of clicks on the row `label`, which asks before it deletes, of the
/// menu a right click in the lanes of what `open` opens brings up.
fn runs_on_a_menus(label: &str, open: impl Fn() -> Opened) {
    // Where the row comes up against the right click, and the question's
    // Delete against the window's centre.
    let menu = |size: Size, at: Point| {
        let mut screen = Screen::new(open().app, size);
        screen.click_with(Button::Right, at, screen.now + 16 * MS);
        let row = screen.all(label).last().map(Rectangle::center);
        row.map(|row| (screen, row))
    };
    let size = Size::new(WIDTH, 900.0);
    let (mut screen, on, row) = (120..700)
        .step_by(4)
        .find_map(|y| {
            let at = Point::new(680.0, y as f32);
            menu(size, at).map(|(screen, row)| (screen, at, row))
        })
        .expect("a right click that opens it");
    screen.click(row, screen.now + 500 * MS);
    assert_eq!(screen.app.dialogs(), 1);
    let delete = from_centre(&screen.app, "Delete");
    // The window in which a right click brings the row up over it.
    let (size, on, row) = (640..1000)
        .step_by(4)
        .find_map(|height| {
            let size = Size::new(WIDTH, height as f32);
            let centre = Point::new(size.width / 2.0, size.height / 2.0);
            let delete = delete + Vector::new(centre.x, centre.y);
            let on = delete.center() - (row - on);
            let (_, row) = menu(size, on)?;
            delete.contains(row).then_some((size, on, row))
        })
        .expect("a window that lines them up");
    runs(&open, size, row, |screen, now| {
        screen.click_with(Button::Right, on, now);
        now + 400 * MS
    });
}

#[test]
fn no_run_of_clicks_on_delete_clip_deletes_it() {
    let clips = |song: &SongPractice| song.vocal_tracks.iter().map(|t| t.clips.len()).sum();
    runs_on_a_menus(DELETE_CLIP, || song(10_000, false, clips));
}

#[test]
fn no_run_of_clicks_on_delete_take_deletes_it() {
    // Short of the row, so a right click there is on the lane.
    runs_on_a_menus(DELETE_TAKE, || song(1000, false, |s| s.vocal_tracks.len()));
}

#[test]
fn no_run_of_clicks_on_delete_note_deletes_it() {
    let notes = |song: &SongPractice| song.vocal_tracks.iter().map(|t| t.notes.len()).sum();
    runs_on_a_menus(DELETE_NOTE, || song(10_000, true, notes));
}

#[test]
fn no_run_of_clicks_on_delete_interpretation_deletes_it() {
    let open = || song(10_000, false, |s| s.versions.len());
    // Opens the interpretations' menu at `now`.
    let menu = |screen: &mut Screen, now: Instant| {
        let active = screen.app.top().and_then(|(_, page)| match page {
            Page::Song(song) => song.view_model().practice()?.active_version(),
            _ => None,
        });
        let name = active.expect("an interpretation").name.clone();
        let trigger = all(&screen.app, screen.size, &name)[0].center();
        screen.click(trigger, now);
        now + 700 * MS
    };
    let mut screen = Screen::new(open().app, Size::new(WIDTH, 900.0));
    let now = screen.now + 16 * MS;
    let then = menu(&mut screen, now);
    let shown = |size: Size| -> Vec<Point> {
        let rows = all(&screen.app, size, DELETE_INTERPRETATION);
        rows.iter().map(Rectangle::center).collect()
    };
    let row = shown(screen.size)[0];
    let delete = {
        let mut screen = Screen::new(open().app, screen.size);
        let _ = menu(&mut screen, now);
        screen.click(row, then);
        assert_eq!(screen.app.dialogs(), 1);
        from_centre(&screen.app, "Delete")
    };
    let (size, at) = lined_up(delete, shown);
    runs(open, size, at, menu);
}

/// A click that is meant still is one: three practices deleted in a row,
/// each click 0.6 s from the last, the trash and the dialog's Delete apart;
/// and a question answered half a second after the click that asked it.
#[test]
fn practices_deleted_one_after_another_all_go() {
    let size = Size::new(1280.0, 800.0);
    for apart in [500, 600].map(|ms| ms * MS) {
        let Opened { app, left } = home();
        let trash = all(&app, size, &trash())[0].center();
        let delete = delete_of(home().app, &self::trash()).center()
            + Vector::new(size.width / 2.0, size.height / 2.0);
        assert!(trash.distance(delete) > 100.0);
        let mut screen = Screen::new(app, size);
        let mut at = screen.now;
        for n in 1..=3 {
            for spot in [trash, delete] {
                at += apart;
                screen.click(spot, at);
            }
            assert_eq!((screen.app.dialogs(), left()), (0, 16 - n), "{apart:?}");
        }
    }
}
