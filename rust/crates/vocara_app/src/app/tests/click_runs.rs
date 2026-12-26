//! Runs of clicks on one spot, on each thing that asks before it deletes, in
//! a window where the question's red Delete comes up right there: however
//! slow, up to the pause that ends a run (`last_press`), however long each is
//! held, and however late a busy app takes them in, they delete nothing. And
//! that a click which is meant still is one. Then double clicks on each button
//! that opens a menu, which leave it open as a click does. Each both where the
//! platform tells when a button went down (macOS) and where it does not, and
//! what lies in a view that scrolls both scrolled and not: a widget there is
//! given the pointer in the coordinates of what scrolls.

use std::borrow::Cow;
use std::collections::VecDeque;

use iced::advanced::widget::operation::{black_box, Outcome};
use iced::advanced::widget::Operation;
use iced::mouse::{self, Button};
use iced::{window, Color, Event, Point, Rectangle, Vector};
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
use crate::ui::core::widgets::animated::testing::{move_to, near, Frames, MS};
use crate::ui::core::widgets::last_press::{self, pressed, RUN_PAUSE};
use crate::ui::core::widgets::pan_zoom::testing::handled_at;
use crate::ui::home::testing::{run_task, run_task_on};
use crate::ui::song_practice_detail::view_model::analysis_cache::AnalysisLane;
use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::SongPracticeDetailViewModel;
use crate::ui::song_practice_detail::widgets::analysis_lanes::lane_label;
use crate::ui::song_practice_detail::widgets::song_practice_detail_screen::{
    DELETE_INTERPRETATION, NEW_INTERPRETATION,
};
use crate::ui::song_practice_detail::widgets::track_context_menu::{
    DELETE_CLIP, DELETE_NOTE, DELETE_TAKE, MERGE_DOWN,
};
use crate::ui::song_practice_detail::widgets::track_row::{SHOW_LANES, TRACK_MENU};

/// A window to line a menu's row up in, wide enough for lanes under it.
pub(super) const WIDTH: f32 = 1200.0;

/// How long each click of a run is held, and let go before the next, in
/// milliseconds.
const PACES: [(u32, u32); 12] = [
    (40, 20),
    (40, 160),
    (40, 320),
    (40, 340),
    (40, 360),
    (40, 460),
    (40, 660),
    (40, 910),
    (40, 960),
    (600, 400),
    (700, 300),
    (900, 950),
];

/// A few of them, for what is run in more than one place.
const SOME_PACES: [(u32, u32); 4] = [(40, 160), (40, 360), (40, 960), (600, 400)];

/// Whether the platform tells when a button went down.
const TOLD: [bool; 2] = [true, false];

/// Runs `task` and everything it leads to.
fn settle(app: &mut App, task: Task<Message>) {
    let mut queue: VecDeque<Message> = run_task(task).into();
    while let Some(message) = queue.pop_front() {
        let task = app.update(message);
        queue.extend(run_task(task));
    }
}

/// The app at `start` over `library`, every task run.
pub(super) fn opened(library: Arc<Library>, start: &str) -> App {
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
pub(super) struct Screen {
    pub(super) app: App,
    size: Size,
    window: Frames,
    pointer: Point,
    /// When it was last drawn.
    pub(super) now: Instant,
    /// Whether the platform tells it when a button went down.
    told: bool,
}

impl Screen {
    pub(super) fn new(app: App, size: Size, told: bool) -> Self {
        // One that has had no press.
        last_press::forget();
        // Any button may be pressed here, those that open a file panel too.
        vocara_services::unattended::declare();
        let mut screen = Self {
            app,
            size,
            window: Frames::new(size),
            pointer: Point::ORIGIN,
            now: Instant::now(),
            told,
        };
        screen.feed_in(&[], screen.now);
        screen
    }

    /// Draws a frame at `at`, then hands in `events`, which come then: the
    /// app has what comes of them.
    pub(super) fn feed_in(&mut self, events: &[Event], at: Instant) {
        let events = events.iter().map(|event| (event.clone(), at)).collect();
        let held = self.turn(events, at);
        assert!(held.is_empty(), "one at a time");
    }

    /// Draws a frame at `at`, then hands in `events`, each with when it came,
    /// as far as the view takes them before it is built anew: the app has
    /// what comes of them. Those that wait for the next.
    fn turn(&mut self, events: Vec<(Event, Instant)>, at: Instant) -> Vec<(Event, Instant)> {
        let came: Vec<Instant> = events.iter().map(|(_, came)| *came).collect();
        // A button's event is timed by the platform, or as it is handled, as
        // any other is.
        let told = self.told && events.iter().any(|(event, _)| pressed(event).is_some());
        let events = events
            .into_iter()
            .map(|(event, came)| (event, told.then_some(came)))
            .collect();
        let pass = || self.window.pass_told(self.app.view(), events, at);
        let (messages, held) = if told { pass() } else { handled_at(at, pass) };
        self.now = at;
        if !messages.is_empty() {
            handled_at(at, || self.take_in(messages));
        }
        let waits = came.len() - held.len();
        let held = held.into_iter().map(|(event, _)| event);
        held.zip(came.into_iter().skip(waits)).collect()
    }

    /// The app has `messages`, and its window what they lead to asks of the
    /// widgets (to have the keyboard).
    pub(super) fn take_in(&mut self, messages: Vec<Message>) {
        let mut queue = VecDeque::from(messages);
        while let Some(message) = queue.pop_front() {
            let task = self.app.update(message);
            queue.extend(run_task_on(task, |operation| {
                let mut next = Some(operation);
                while let Some(mut operation) = next.take() {
                    self.window.operate(self.app.view(), &mut *operation);
                    if let Outcome::Chain(then) = operation.finish() {
                        next = Some(then);
                    }
                }
            }));
        }
        // Its dialogs all the way in, or gone: as soon as any may be
        // answered.
        self.app.on_screen();
    }

    /// Clicks at `to`, where the pointer is, at `first` and then at `pace`
    /// ([`PACES`]), `clicks` in all, the app busy from before the first for
    /// `busy`: it draws a frame, then has what came meanwhile.
    fn clicks_while_busy(
        &mut self,
        to: Point,
        first: Instant,
        (held, gap): (u32, u32),
        clicks: u32,
        busy: Duration,
    ) {
        self.move_to(to, first - MS);
        let mut coming: VecDeque<(Event, Instant)> = (0..clicks)
            .flat_map(|n| {
                let down = first + n * (held + gap) * MS;
                [
                    (mouse::Event::ButtonPressed(Button::Left), down),
                    (mouse::Event::ButtonReleased(Button::Left), down + held * MS),
                ]
            })
            .map(|(event, at)| (Event::Mouse(event), at))
            .collect();
        let (mut waits, mut now) = (Vec::new(), first + busy);
        while !(coming.is_empty() && waits.is_empty()) {
            while coming.front().is_some_and(|(_, at)| *at <= now) {
                waits.extend(coming.pop_front());
            }
            waits = self.turn(waits, now);
            now += 16 * MS;
        }
    }

    /// Draws each frame asked for before `at`, and the ones by which what
    /// the app did last is on screen.
    pub(super) fn drawn(&mut self, at: Instant) {
        for _ in 0..3 {
            if self.now + 16 * MS < at {
                self.feed_in(&[], self.now + 16 * MS);
            }
        }
        while let Some(next) = self.window.next(self.now).filter(|next| *next < at) {
            self.feed_in(&[], next);
        }
    }

    /// Moves the pointer to `to` at `at`, if it is not there.
    pub(super) fn move_to(&mut self, to: Point, at: Instant) {
        self.drawn(at);
        if self.pointer != to {
            self.pointer = to;
            self.window.point_at(to);
            self.feed_in(&[move_to(to)], at);
        }
    }

    /// Turns the wheel at `over`, by which the view there is scrolled by `by`.
    fn scroll(&mut self, over: Point, by: Vector) {
        self.move_to(over, self.now + 16 * MS);
        let (x, y) = (-by.x, -by.y);
        let delta = mouse::ScrollDelta::Pixels { x, y };
        let wheel = Event::Mouse(mouse::Event::WheelScrolled { delta });
        self.feed_in(&[wheel], self.now + 16 * MS);
        self.drawn(self.now + 100 * MS);
    }

    /// Clicks `button` at `to` at `at`, held for `held` ms.
    fn click_held(&mut self, button: Button, to: Point, at: Instant, held: u32) {
        self.move_to(to, at - MS);
        self.feed_in(&[Event::Mouse(mouse::Event::ButtonPressed(button))], at);
        let up = at + held * MS;
        self.drawn(up);
        let released = Event::Mouse(mouse::Event::ButtonReleased(button));
        self.feed_in(&[released], up);
    }

    /// [`Screen::click_held`] for 40 ms.
    pub(super) fn click_with(&mut self, button: Button, to: Point, at: Instant) {
        self.click_held(button, to, at, 40);
    }

    pub(super) fn click(&mut self, to: Point, at: Instant) {
        self.click_with(Button::Left, to, at);
    }

    /// How many pixels in `on` are of `color`, a frame on.
    pub(super) fn painted(&mut self, on: Rectangle, color: Color) -> usize {
        self.now += 16 * MS;
        self.window.record(self.app.view(), self.now);
        self.window.shoot();
        let on = on.intersection(&Rectangle::with_size(self.size));
        let Some(on) = on else {
            return 0;
        };
        let across = on.x as usize..(on.x + on.width) as usize;
        let down = on.y as usize..(on.y + on.height) as usize;
        let points = down.flat_map(|y| across.clone().map(move |x| (x, y)));
        points
            .filter(|&(x, y)| near(self.window.pixel(Point::new(x as f32, y as f32)), color))
            .count()
    }

    /// The points of a grid over the window, `step` apart, where the pointer
    /// is a hand: over what a click presses.
    pub(super) fn hands(&mut self, step: usize) -> Vec<Point> {
        let (width, height) = (self.size.width as usize, self.size.height as usize);
        let grid = (step / 2..height).step_by(step).flat_map(|y| {
            (step / 2..width)
                .step_by(step)
                .map(move |x| Point::new(x as f32, y as f32))
        });
        let asked = self.window.interactions(self.app.view(), grid);
        let hand = |asked: &(Point, _)| asked.1 == mouse::Interaction::Pointer;
        asked.into_iter().filter(hand).map(|(at, _)| at).collect()
    }

    /// Runs `operation` over the window's widgets.
    pub(super) fn operate(&mut self, operation: &mut dyn Operation) {
        self.window.operate(self.app.view(), operation);
    }

    /// Each text that shows, and where.
    pub(super) fn texts(&mut self) -> Vec<(String, Rectangle)> {
        let mut shown = Vec::new();
        let mut note = |candidate: Candidate<'_>| {
            if let Candidate::Text {
                content,
                visible_bounds: Some(bounds),
                ..
            } = candidate
            {
                shown.push((content.to_string(), bounds));
            }
            None::<()>
        };
        self.operate(&mut black_box(&mut (&mut note).find()));
        shown
    }

    /// Where each text reading `label` shows ([`noting`]).
    pub(super) fn all(&mut self, label: &str) -> Vec<Rectangle> {
        let mut shown = Vec::new();
        let mut find = noting(label, &mut shown).find();
        self.operate(&mut black_box(&mut find));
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
pub(super) struct Opened {
    pub(super) app: App,
    pub(super) left: Box<dyn Fn() -> usize>,
}

/// Runs of clicks at `at` on what `open` opens in a window of `size`, whose
/// first asks to delete something: `ready` has it on screen, from the time
/// given, for a click at the time it says. None of eight clicks, at any of
/// `apart`, answers the question. One after a pause deletes: the runs were on
/// its Delete.
fn runs(
    open: impl Fn() -> Opened,
    size: Size,
    at: Point,
    apart: &[(u32, u32)],
    ready: impl Fn(&mut Screen, Instant) -> Instant,
) {
    for (told, (held, gap)) in paces(apart) {
        let pace = format!("held {held} ms, then let go for {gap}, told: {told}");
        let Opened { app, left } = open();
        let all_of_it = left();
        let mut screen = Screen::new(app, size, told);
        let now = screen.now + 16 * MS;
        let first = ready(&mut screen, now);
        let mut last = first;
        for n in 0..8 {
            last = first + n * (held + gap) * MS;
            screen.click_held(Button::Left, at, last, held);
            let after = (screen.app.dialogs(), left());
            assert_eq!(after, (1, all_of_it), "click {}, {pace}", n + 1);
        }
        screen.click(at, last + held * MS + RUN_PAUSE + 40 * MS);
        let after = (screen.app.dialogs(), left());
        assert_eq!(after, (0, all_of_it - 1), "after a pause, {pace}");
    }
}

/// Each of `paces`, where the platform tells when a button went down and
/// where it does not.
fn paces(paces: &[(u32, u32)]) -> impl Iterator<Item = (bool, (u32, u32))> + use<'_> {
    TOLD.into_iter()
        .flat_map(|told| paces.iter().map(move |pace| (told, *pace)))
}

pub(super) fn day() -> DateTime {
    DateTime::local_ymd(2026, 6, 20)
}

/// The id of the `n`th `thing`.
pub(super) fn id(thing: &str, n: i64) -> String {
    format!("{thing}-{n:026}")
}

pub(super) fn trash() -> String {
    char::from(Icon::Trash2).to_string()
}

/// Home, over sixteen practices.
pub(super) fn home() -> Opened {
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

/// The technique library at `start`, holding sixty techniques: more than any
/// window here shows at once, so that they scroll.
pub(super) fn techniques(start: impl Fn(&str) -> String) -> Opened {
    let library = Arc::new(Library::in_memory());
    for n in 10..70 {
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
    let mut screen = Screen::new(app, size, true);
    screen.click(at, screen.now + 16 * MS);
    app = screen.app;
    assert_eq!(app.dialogs(), 1);
    from_centre(&app, "Delete")
}

/// Runs of clicks on a card's trash, the cards scrolled down and not.
fn runs_on_a_trash(open: fn() -> Opened) {
    let delete = delete_of(open().app, &trash());
    for (down, apart) in [(0.0, &PACES[..]), (60.0, &SOME_PACES)] {
        let (size, at) = over_a_trash(open, delete, down);
        runs(open, size, at, apart, |screen, now| {
            if down > 0.0 {
                screen.scroll(at, Vector::new(0.0, down));
            }
            let mut cards = screen.all(&trash()).into_iter();
            assert!(
                cards.any(|trash| trash.center().distance(at) < 1.0),
                "no trash at {at:?}, scrolled by {down}"
            );
            now.max(screen.now + 16 * MS)
        });
    }
}

/// The window in which a card's trash lies under its question's Delete, at
/// `delete` ([`delete_of`]), once the cards are scrolled by `down`, and where
/// it does.
fn over_a_trash(open: fn() -> Opened, delete: Rectangle, down: f32) -> (Size, Point) {
    let app = open().app;
    lined_up(delete, |size| {
        all(&app, size, &trash())
            .iter()
            .map(|trash| trash.center() - Vector::new(0.0, down))
            .collect()
    })
}

/// Clicks on a practice's trash 0.4 s apart or more, in a window where the
/// dialog's Delete comes up right over it, deleted the practice for good by
/// the third.
#[test]
fn no_run_of_clicks_on_a_cards_trash_deletes_the_practice() {
    runs_on_a_trash(home);
}

/// Clicks on a trash while the app is busy for a second or more, handed in
/// once it no longer is, a frame each: where the platform tells when they
/// came down, they were a run each, and one deleted the practice.
#[test]
fn no_run_of_clicks_that_waited_for_the_app_deletes_the_practice() {
    let (size, at) = over_a_trash(home, delete_of(home().app, &trash()), 0.0);
    for told in TOLD {
        for busy in [500, 1000, 1100, 1500, 2500].map(|ms| ms * MS) {
            for pace in [(40, 330), (40, 360), (40, 460), (40, 660), (40, 910)] {
                let Opened { app, left } = home();
                let mut screen = Screen::new(app, size, told);
                let first = screen.now + 1000 * MS;
                screen.clicks_while_busy(at, first, pace, 12, busy);
                let after = (screen.app.dialogs(), left());
                assert_eq!(after, (1, 16), "{pace:?} ms, busy {busy:?}, told: {told}");
            }
        }
    }
}

/// The first of a run held on, however long the rest take; and the window
/// losing its focus and getting it back within one. Neither is a pause.
#[test]
fn no_run_of_clicks_held_long_or_broken_by_the_focus_deletes_the_practice() {
    let (size, at) = over_a_trash(home, delete_of(home().app, &trash()), 0.0);
    for told in TOLD {
        for (held, gap, flickers) in [
            (600, 400, false),
            (1000, 500, false),
            (2000, 300, false),
            (40, 360, true),
            (40, 460, true),
            (40, 660, true),
            (40, 860, true),
        ] {
            let case = format!("held {held}, then {gap}, told: {told}");
            let Opened { app, left } = home();
            let mut screen = Screen::new(app, size, told);
            let first = screen.now + 16 * MS;
            screen.click_held(Button::Left, at, first, held);
            let up = first + held * MS;
            if flickers {
                let back = up + gap / 2 * MS;
                screen.drawn(back);
                for event in [window::Event::Unfocused, window::Event::Focused] {
                    screen.feed_in(&[Event::Window(event)], back);
                }
            }
            for n in 0..6 {
                screen.click(at, up + (gap + n * (40 + gap)) * MS);
                let after = (screen.app.dialogs(), left());
                assert_eq!(after, (1, 16), "click {}, {case}", n + 2);
            }
        }
    }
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
    for (told, (held, gap)) in paces(&PACES) {
        let pace = format!("held {held} ms, then let go for {gap}, told: {told}");
        let Opened { app, left } = techniques(crate::router::technique_detail);
        let mut screen = Screen::new(app, size, told);
        let now = screen.now;
        let edit = screen.all("Edit")[0].center();
        screen.click(edit, now + 16 * MS);
        let save = screen.all("Save")[0].center();
        let first = now + 2000 * MS;
        let mut last = first;
        for n in 0..8 {
            last = first + n * (held + gap) * MS;
            screen.click_held(Button::Left, save, last, held);
            assert!(!screen.all("Edit").is_empty(), "saved");
            assert_eq!(screen.app.dialogs(), 0, "click {}, {pace}", n + 1);
        }
        screen.click(save, last + held * MS + RUN_PAUSE + 40 * MS);
        assert_eq!(screen.app.dialogs(), 1, "after a pause, {pace}");
        assert_eq!(left(), 60);
    }
}

/// A practice of eight takes, the last ten seconds long, the others'
/// `takes_ms`, each as `changed` leaves it, by its number; two
/// interpretations beside the takes' own; and how much of what `count` counts
/// it holds.
pub(super) fn song(
    takes_ms: i64,
    changed: fn(i64, &mut AudioTrack),
    count: fn(&SongPractice) -> usize,
) -> Opened {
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
        changed(n, &mut take);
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

/// A take of [`song`] as it is.
pub(super) fn as_it_is(_: i64, _: &mut AudioTrack) {}

/// Runs of clicks on the row `label`, which asks before it deletes, of the
/// menu a right click in the lanes of what `open` opens brings up.
fn runs_on_a_menus(label: &str, open: impl Fn() -> Opened) {
    runs_on_a_row(label, "Delete", open);
}

/// [`runs_on_a_menus`], the question answered by its button `confirm`.
fn runs_on_a_row(label: &str, confirm: &str, open: impl Fn() -> Opened) {
    // Where the row comes up against the right click, and the question's
    // button against the window's centre.
    let menu = |size: Size, at: Point| {
        let mut screen = Screen::new(open().app, size, true);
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
    let button = from_centre(&screen.app, confirm);
    // The window in which a right click brings the row up over it.
    let (size, on, row) = (640..1000)
        .step_by(4)
        .find_map(|height| {
            let size = Size::new(WIDTH, height as f32);
            let centre = Point::new(size.width / 2.0, size.height / 2.0);
            let button = button + Vector::new(centre.x, centre.y);
            let on = button.center() - (row - on);
            let (_, row) = menu(size, on)?;
            button.contains(row).then_some((size, on, row))
        })
        .expect("a window that lines them up");
    runs(&open, size, row, &PACES, |screen, now| {
        screen.click_with(Button::Right, on, now);
        now + 400 * MS
    });
}

#[test]
fn no_run_of_clicks_on_delete_clip_deletes_it() {
    let clips = |song: &SongPractice| song.vocal_tracks.iter().map(|t| t.clips.len()).sum();
    runs_on_a_menus(DELETE_CLIP, || song(10_000, as_it_is, clips));
}

#[test]
fn no_run_of_clicks_on_delete_take_deletes_it() {
    // Short of the row, so a right click there is on the lane.
    runs_on_a_menus(DELETE_TAKE, || {
        song(1000, as_it_is, |s| s.vocal_tracks.len())
    });
}

/// Has `take`, the `n`th, with a note every 100 ms from its first second on.
fn noted(n: i64, take: &mut AudioTrack) {
    take.notes = (10..95)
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

/// How many notes `song` has.
fn notes(song: &SongPractice) -> usize {
    song.vocal_tracks.iter().map(|t| t.notes.len()).sum()
}

#[test]
fn no_run_of_clicks_on_delete_note_deletes_it() {
    runs_on_a_menus(DELETE_NOTE, || song(10_000, noted, notes));
}

/// A click on a note in its lane opens its editor, whose Delete may come up
/// right there: no run of them asks to delete the note. One after a pause
/// does. The takes scrolled down, and not.
#[test]
fn no_run_of_clicks_on_a_note_asks_to_delete_it() {
    // Its Delete, left of the window's centre, over the lanes.
    const WIDE: f32 = 1600.0;
    let editing = |screen: &Screen| match screen.app.top() {
        Some((_, Page::Song(song))) => song.note_editor().is_some(),
        _ => false,
    };
    // The window of `height`, the takes scrolled by `down`, clicked at `at`.
    let clicked = |height: f32, down: f32, at: Point, told: bool| {
        let app = song(10_000, noted, notes).app;
        let mut screen = Screen::new(app, Size::new(WIDE, height), told);
        if down > 0.0 {
            screen.scroll(at, Vector::new(0.0, down));
        }
        let first = screen.now + 16 * MS;
        (screen, first)
    };
    // Where the Delete of the editor a click there opens comes up.
    let delete = |height: f32, down: f32, at: Point| {
        let (mut screen, first) = clicked(height, down, at, true);
        screen.click(at, first);
        editing(&screen).then(|| screen.all("Delete").pop())?
    };
    let height = 700.0;
    let shown = (120..600)
        .step_by(4)
        .find_map(|y| delete(height, 0.0, Point::new(680.0, y as f32)))
        .expect("a click that opens it");
    // Against the window's centre.
    let shown = shown.center() - Point::new(WIDE / 2.0, height / 2.0);
    for down in [0.0, 60.0] {
        // The window in which it comes up over a note.
        let (height, at) = (600..1000)
            .step_by(4)
            .find_map(|height| {
                let height = height as f32;
                let at = Point::new(WIDE / 2.0, height / 2.0) + shown;
                let over = delete(height, down, at)?.expand(1.0).contains(at);
                over.then_some((height, at))
            })
            .expect("a window that lines them up");
        for (told, (held, gap)) in paces(&SOME_PACES) {
            let pace = format!("held {held} ms, then let go for {gap}, told: {told}, {down} down");
            let (mut screen, mut next) = clicked(height, down, at, told);
            for n in 1..=6 {
                // Held long, a press on a note picks its clip up.
                let held = if n == 1 { 40 } else { held };
                screen.click_held(Button::Left, at, next, held);
                next += (held + gap) * MS;
                let after = (editing(&screen), screen.app.dialogs());
                assert_eq!(after, (true, 0), "click {n}, {pace}");
            }
            screen.click(at, screen.now + RUN_PAUSE + 40 * MS);
            assert_eq!(screen.app.dialogs(), 1, "after a pause, {pace}");
        }
    }
}

/// Merge is no red button (no clip goes), but it cannot be undone: the third
/// click on the menu's row merged the takes.
#[test]
fn no_run_of_clicks_on_merge_merges_the_takes() {
    // One after another, each mixed its own way: it asks.
    let apart = |n: i64, take: &mut AudioTrack| {
        take.clips[0].start_ms = (n - 1) * 1200;
        take.volume = n as f64 / 10.0;
    };
    let open = || song(1000, apart, |s| s.vocal_tracks.len());
    runs_on_a_row(MERGE_DOWN, "Merge", open);
}

#[test]
fn no_run_of_clicks_on_delete_interpretation_deletes_it() {
    let open = || song(10_000, as_it_is, |s| s.versions.len());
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
    let mut screen = Screen::new(open().app, Size::new(WIDTH, 900.0), true);
    let now = screen.now + 16 * MS;
    let then = menu(&mut screen, now);
    let shown = |size: Size| -> Vec<Point> {
        let rows = all(&screen.app, size, DELETE_INTERPRETATION);
        rows.iter().map(Rectangle::center).collect()
    };
    let row = shown(screen.size)[0];
    let delete = {
        let mut screen = Screen::new(open().app, screen.size, true);
        let _ = menu(&mut screen, now);
        screen.click(row, then);
        assert_eq!(screen.app.dialogs(), 1);
        from_centre(&screen.app, "Delete")
    };
    let (size, at) = lined_up(delete, shown);
    runs(open, size, at, &PACES, menu);
}

/// A click that is meant still is one: three practices deleted in a row,
/// each click 0.6 s from the last, the trash and the dialog's Delete apart;
/// and a question answered half a second after the click that asked it.
#[test]
fn practices_deleted_one_after_another_all_go() {
    let size = Size::new(1280.0, 800.0);
    for (told, apart) in TOLD
        .into_iter()
        .flat_map(|told| [500, 600].map(|ms| (told, ms * MS)))
    {
        let Opened { app, left } = home();
        let trash = all(&app, size, &trash())[0].center();
        let delete = delete_of(home().app, &self::trash()).center()
            + Vector::new(size.width / 2.0, size.height / 2.0);
        assert!(trash.distance(delete) > 100.0);
        let mut screen = Screen::new(app, size, told);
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

/// Something that opens a menu: a click of `with` on the first text reading
/// `label` of what `open` opens, on which a text reading `row` comes up. The
/// first that shows once the view around it is `scrolled`, if it is.
struct Menu {
    open: fn() -> Opened,
    label: &'static str,
    with: Button,
    row: &'static str,
    scrolled: bool,
}

impl Menu {
    /// Its button in a window of its own, and that window.
    fn window(&self, told: bool) -> (Screen, Rectangle) {
        let height = if self.scrolled { 640.0 } else { 900.0 };
        let size = Size::new(WIDTH, height);
        let mut screen = Screen::new((self.open)().app, size, told);
        let before = screen.all(self.label);
        if !self.scrolled {
            return (screen, before[0]);
        }
        screen.scroll(Point::new(600.0, 300.0), Vector::new(0.0, 70.0));
        let shown = screen.all(self.label);
        // Clear of the view's top edge.
        let button = shown.into_iter().find(|b| b.y > 150.0).expect(self.label);
        assert!(!before.contains(&button), "{}: scrolled", self.label);
        (screen, button)
    }
}

/// A menu of each kind the app has: at the pointer, below its button (the
/// takes', the inspector's), a control's own, the tag filter's, a card's;
/// then those of the kinds that open in a view that scrolls, scrolled.
fn menus() -> Vec<Menu> {
    let (left, right) = (Button::Left, Button::Right);
    let song = || song(10_000, as_it_is, |s| s.vocal_tracks.len());
    let library = || techniques(|_| crate::router::TECHNIQUE_LIBRARY.to_string());
    [
        (song as fn() -> Opened, TRACK_MENU, left, DELETE_TAKE, false),
        (song, "Interpretation 1", left, NEW_INTERPRETATION, false),
        (song, "Master", left, "Master", false),
        (song, "Flat", left, "Warm Lead", false),
        (library, "All tags", left, "Untagged", false),
        (home, "Practice 16", right, "Rename\u{2026}", false),
        (song, TRACK_MENU, left, DELETE_TAKE, true),
        (home, "Practice 8", right, "Rename\u{2026}", true),
    ]
    .map(|(open, label, with, row, scrolled)| Menu {
        open,
        label,
        with,
        row,
        scrolled,
    })
    .into()
}

/// A double click on a take's "\u{2026}" closed the menu it had opened when its
/// second click landed a pixel left of its first or above it, and any on a
/// pop-up button did. On each it leaves the menu open, as a click does,
/// drifted or not; a later click there closes it; and one elsewhere does at
/// once.
#[test]
fn a_double_click_on_a_menus_button_leaves_the_menu_open() {
    let drifts = [(0, 0), (-1, 0), (0, -1), (1, 0), (0, 1), (-9, -9)]
        .map(|(x, y)| Vector::new(x as f32, y as f32));
    for (told, menu) in TOLD
        .into_iter()
        .flat_map(|told| menus().into_iter().map(move |menu| (told, menu)))
    {
        let Menu {
            label, with, row, ..
        } = menu;
        let (mut screen, button) = menu.window(told);
        let button = button.center();
        let closed = screen.all(row).len();
        let open = |screen: &mut Screen| screen.all(row).len() > closed;
        let mut at = screen.now;
        for apart in [60, 250, 450] {
            for drift in drifts {
                let case = format!("{label}: {apart} ms apart, {drift:?}, told: {told}");
                at += 2000 * MS;
                screen.click_with(with, button, at);
                assert!(open(&mut screen), "{case}: opened");
                at += apart * MS;
                screen.click_with(with, button + drift, at);
                assert!(open(&mut screen), "{case}: a double click");
                at += 700 * MS;
                screen.click_with(with, button + drift, at);
                assert!(!open(&mut screen), "{case}: a later click");
            }
        }
        // Elsewhere, and with another button beside where a right click
        // opened it.
        let beside = button - Vector::new(2.0, 2.0);
        let elsewhere = (with == Button::Right).then_some(beside);
        let foot = Point::new(600.0, screen.size.height - 50.0);
        for to in elsewhere.into_iter().chain([foot]) {
            at += 2000 * MS;
            screen.click_with(with, button, at);
            assert!(open(&mut screen), "{label}: opened");
            screen.click(to, at + 200 * MS);
            assert!(!open(&mut screen), "{label}: a click at {to}, told: {told}");
        }
    }
}

/// So do quick clicks one after another, near the button's foot, whose last
/// drifts down onto the menu's first row: it was picked.
#[test]
fn a_run_of_quick_clicks_on_a_menus_button_leaves_the_menu_open() {
    for (told, menu) in TOLD
        .into_iter()
        .flat_map(|told| menus().into_iter().map(move |menu| (told, menu)))
    {
        let (mut screen, button) = menu.window(told);
        let foot = Point::new(button.center_x(), button.y + button.height - 1.0);
        let closed = screen.all(menu.row).len();
        let first = screen.now + 16 * MS;
        for (n, down) in [0.0, -1.0, 1.0, 16.0].into_iter().enumerate() {
            let at = first + n as u32 * 300 * MS;
            screen.click_with(menu.with, foot + Vector::new(0.0, down), at);
            let open = screen.all(menu.row).len() > closed;
            assert!(open, "{}: click {}, told: {told}", menu.label, n + 1);
        }
    }
}

/// The song page's view model.
pub(super) fn practice(screen: &Screen) -> &SongPracticeDetailViewModel {
    match screen.app.top() {
        Some((_, Page::Song(song))) => song.view_model(),
        _ => panic!("the song page"),
    }
}

/// Scrolled down, the takes' arrows took both clicks of a double click: it
/// opened a take's analysis and closed it again. Nor does one on a tab of
/// its lanes, their strip scrolled sideways too, switch the lane back. A
/// later click does.
#[test]
fn a_double_click_among_scrolled_takes_leaves_what_its_first_click_did() {
    let list = Point::new(600.0, 300.0);
    let size = Size::new(MIN_WINDOW_SIZE.width, 640.0);
    let lane = AnalysisLane::Technique;
    for (told, down) in TOLD
        .into_iter()
        .flat_map(|told| [(told, 0.0), (told, 70.0)])
    {
        let case = format!("told: {told}, scrolled {down}");
        let app = song(10_000, as_it_is, |s| s.vocal_tracks.len()).app;
        let mut screen = Screen::new(app, size, told);
        if down > 0.0 {
            let before = screen.all(SHOW_LANES);
            screen.scroll(list, Vector::new(0.0, down));
            assert_ne!(screen.all(SHOW_LANES), before);
        }
        let mut arrows = screen.all(SHOW_LANES).into_iter();
        let arrow = arrows.find(|b| b.y > 150.0).expect("an arrow").center();
        // Clicks at `spot`, then again `apart`, then once more much later:
        // whether what they switch, which `on` tells, is on after each.
        let switched = |screen: &mut Screen, spot: Point, on: &dyn Fn(&Screen) -> bool| {
            [60, 250, 450].map(|apart| {
                let first = screen.now + 2000 * MS;
                [first, first + apart * MS, first + 2000 * MS].map(|at| {
                    screen.click(spot, at);
                    on(screen)
                })
            })
        };
        let open = |screen: &Screen| {
            let vm = practice(screen);
            (1..=8).any(|n| vm.analysis().is_track_expanded(&id("take", n)))
        };
        let left_on = [[true, true, false]; 3];
        assert_eq!(switched(&mut screen, arrow, &open), left_on, "{case}");

        screen.click(arrow, screen.now + 2000 * MS);
        let label = lane_label(lane);
        let strip = screen.all(lane_label(AnalysisLane::Loudness));
        let strip = strip.first().expect("the lanes' tabs").center();
        let tab = |screen: &mut Screen| {
            let mut tabs = screen.all(label).into_iter();
            tabs.find(|tab| (tab.center_y() - strip.y).abs() < 1.0)
        };
        let before = tab(&mut screen);
        screen.scroll(strip, Vector::new(200.0, 0.0));
        let tab = tab(&mut screen).expect("a tab").center();
        assert_ne!(before.map(|tab| tab.center()), Some(tab), "scrolled");
        let shows = |screen: &Screen| {
            let vm = practice(screen);
            (1..=8).any(|n| vm.analysis().lanes_for(&id("take", n)).contains(&lane))
        };
        assert_eq!(switched(&mut screen, tab, &shows), left_on, "{case}: a tab");
    }
}
