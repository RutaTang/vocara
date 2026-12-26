//! The app used from the keyboard: which control has the ring
//! (`focus_ring`), where the arrow keys and Tab take it, and what its keys do.

use iced::keyboard::key::Named;
use iced::{mouse, Point, Rectangle};
use vocara_model::models::audio_fx::TrackFx;
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::fx_bus::FxBus;
use vocara_model::models::lyric_line::LyricLine;
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::song_practice::SongPractice;
use vocara_model::models::technique::Technique;
use vocara_model::models::technique_marker::TechniqueMarker;
use vocara_model::models::technique_media::{TechniqueMedia, TechniqueMediaKind};
use vocara_services::audio_dsp::write_wav_mono;

use super::click_runs::{day, home, id, opened, practice, techniques, Opened, Screen, WIDTH};
use super::keyboard_back::User;
use super::*;
use crate::ui::core::widgets::animated::testing::MS;
use crate::ui::core::widgets::focus_ring::{self, testing as keys, Along};
use crate::ui::core::widgets::focus_traversal::testing::{ring, stop_at, stops, toward, Stop};
use crate::ui::core::widgets::slide;
use crate::ui::home::home_screen;
use crate::ui::settings::{licenses, settings_screen};
use crate::ui::song_practice_detail;

impl User {
    /// What the ring goes round.
    pub(super) fn ring(&mut self) -> Option<Rectangle> {
        let at = self.later();
        self.screen.drawn(at);
        ring(|operation| self.screen.operate(operation))
    }

    /// Whether the ring goes round the first `label`.
    fn is_on(&mut self, label: &str) -> bool {
        let ring = self.ring();
        let shown = self.screen.all(label);
        ring.zip(shown.first().copied())
            .is_some_and(|(ring, label)| ring.contains(label.center()))
    }

    fn holds(&mut self, key: Named) {
        self.tap(key);
        let at = self.later();
        self.screen.feed_in(&[keys::repeat(key)], at);
    }

    pub(super) fn dialogs(&self) -> usize {
        self.screen.app.dialogs()
    }

    pub(super) fn routes(&self) -> usize {
        self.screen.app.routes().len()
    }
}

// ------------------------------------------------- Home and the techniques

/// The page of cards `open` opens, its cards `names` in order.
struct Cards {
    open: fn() -> Opened,
    /// The text on the card `n` places after the first.
    name: fn(usize) -> String,
    /// What a key asks as it asks to rename it: in a dialog, or on a page.
    renames_in_a_dialog: bool,
}

const PAGES: [Cards; 2] = [
    Cards {
        open: home,
        name: |n| format!("Practice {}", 16 - n),
        renames_in_a_dialog: true,
    },
    Cards {
        open: || techniques(|_| crate::router::TECHNIQUE_LIBRARY.to_string()),
        name: |n| format!("Technique {}", 69 - n),
        renames_in_a_dialog: false,
    },
];

/// Neither could be used from the keyboard at all: no key chose a card, let
/// alone opened, renamed or deleted one.
#[test]
fn the_arrow_keys_choose_a_card_and_its_keys_do_what_its_menu_does() {
    use Named::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp, Backspace, Enter, Escape, F2};
    for Cards {
        open,
        name,
        renames_in_a_dialog,
    } in PAGES
    {
        let Opened { app, left } = open();
        let mut user = User::of(app);
        // Whatever the system says of Tab.
        focus_ring::set_navigates(false);
        let all = left();
        assert_eq!(user.ring(), None, "none is chosen");
        for key in [Enter, Backspace, F2] {
            user.tap(key);
            assert_eq!((user.dialogs(), user.routes()), (0, 1), "{key:?}");
        }
        // Four across.
        for (key, n) in [
            (ArrowRight, 0),
            (ArrowRight, 1),
            (ArrowDown, 5),
            (ArrowLeft, 4),
            (ArrowLeft, 3),
            (ArrowUp, 3),
            (ArrowDown, 7),
        ] {
            user.tap(key);
            assert!(user.is_on(&name(n)), "{key:?}: {} has it", name(n));
        }

        // Asked to delete it, as its trash does; held down or pressed twice,
        // the key answers nothing.
        user.holds(Backspace);
        assert_eq!(user.dialogs(), 1);
        user.tap(Backspace);
        user.tap(Named::Space);
        assert_eq!((user.dialogs(), left()), (1, all));
        user.tap(Escape);
        assert_eq!(user.dialogs(), 0);
        assert!(user.is_on(&name(7)), "asked, and kept");

        // Renamed.
        user.tap(F2);
        if renames_in_a_dialog {
            assert_eq!(user.dialogs(), 1);
            user.tap(Escape);
        } else {
            // Out of the form, then of the page.
            assert_eq!(user.routes(), 2);
            user.tap(Escape);
            user.tap(Escape);
        }
        assert_eq!((user.dialogs(), user.routes()), (0, 1));
        assert!(user.is_on(&name(7)), "after its rename");

        // Deleted, and only by the question's own button.
        user.tap(Backspace);
        user.tap(Enter);
        assert_eq!((user.dialogs(), left()), (1, all));
        user.clicks("Delete");
        assert_eq!((user.dialogs(), left()), (0, all - 1));
        assert_eq!(user.ring(), None, "the pointer was pressed");
        user.tap(ArrowRight);
        assert!(user.is_on(&name(0)));

        // Escape lets it go, and is the page's own only then.
        user.tap(Escape);
        assert_eq!((user.ring(), user.routes()), (None, 1));
    }
}

/// Opened with Return, a card has the ring again as its page is left with a
/// key: the next goes on from there. Left with a click, none has.
#[test]
fn a_card_opened_with_return_has_the_ring_again_on_the_way_back() {
    for Cards { open, name, .. } in PAGES {
        for click in [false, true] {
            let mut user = User::of(open().app);
            for _ in 0..3 {
                user.tap(Named::ArrowDown);
            }
            assert!(user.is_on(&name(8)));
            user.tap(Named::Enter);
            // Home's "Loading practice" holds the keyboard for its beat.
            let opening = match user.top() {
                Page::Home(home) => home
                    .timers()
                    .into_iter()
                    .find(|timer| matches!(timer, home_screen::Timer::Opening(_))),
                _ => None,
            };
            if let Some(opening) = opening {
                user.tap(Named::ArrowDown);
                assert_eq!(user.ring(), None);
                let id = user.screen.app.top().expect("Home").0;
                user.screen
                    .take_in(vec![Message::Home(id, opening.message())]);
            }
            assert_eq!(user.routes(), 2);
            assert_eq!(user.ring(), None, "nothing on the page it opened");
            // It has slid in: the cards' widgets are gone.
            let slid = std::time::Instant::now() + slide::PAGE_TRANSITION;
            user.screen.take_in(vec![Message::Frame(slid)]);
            if click {
                user.clicks_at(Point::new(600.0, 890.0));
            }
            // A practice's page has no key for its Back.
            if let Some((id, Page::Song(_))) = user.screen.app.top() {
                user.screen
                    .take_in(vec![Message::Song(id, song_practice_detail::Message::Back)]);
            } else {
                user.tap(Named::Escape);
            }
            assert_eq!(user.routes(), 1);
            assert_eq!(user.ring().is_some(), !click);
            if !click {
                assert!(user.is_on(&name(8)));
            }
        }
    }
}

/// A card out of view is scrolled into it, its ring too.
#[test]
fn the_card_the_arrow_keys_reach_is_scrolled_into_view() {
    for Cards { open, .. } in PAGES {
        let size = Size::new(WIDTH, 640.0);
        let mut screen = Screen::new(open().app, size, true);
        for key in [Named::ArrowDown, Named::ArrowUp] {
            for _ in 0..15 {
                let at = screen.now + 100 * MS;
                screen.drawn(at);
                screen.feed_in(&[keys::key(key)], at);
                screen.drawn(at + 50 * MS);
                let ring = ring(|operation| screen.operate(operation)).expect("a ring");
                assert!(
                    ring.y >= 52.0 + 3.0 && ring.y + ring.height <= size.height - 3.0,
                    "{key:?}: {ring:?}"
                );
            }
        }
    }
}

// ------------------------------------------------------------- every page

/// A practice with something of everything on its page: takes long enough to
/// analyze, with notes, techniques and effects, a backing track, a bus, and
/// lyrics, some of them timed.
pub(super) fn full_song() -> Opened {
    song_with(&["Twang"], false)
}

/// `full_song`, whose second take's file is missing and which has an empty one.
pub(super) fn song_without_audio() -> Opened {
    song_with(&["Twang"], true)
}

/// `full_song`, with these techniques in the library, and what
/// `song_without_audio` has if `lacks`.
fn song_with(names: &[&str], lacks: bool) -> Opened {
    song_of(2, names, lacks)
}

/// [`song_with`], of so many takes.
fn song_of(count: i64, names: &[&str], lacks: bool) -> Opened {
    let library = Arc::new(Library::in_memory());
    let created = library.song_repo.create_practice("Song").expect("created");
    let dir = tempfile::tempdir().expect("a temp dir");
    let hum: Vec<f32> = (0..16_000)
        .map(|n| 0.3 * (n as f32 * 220.0 * std::f32::consts::TAU / 8000.0).sin())
        .collect();
    let track = |n: i64| {
        let file = dir.path().join(format!("take{n}.wav"));
        std::fs::write(&file, write_wav_mono(&hum, 8000)).expect("a wav");
        AudioTrack {
            version_id: created.active_version_id.clone(),
            ..AudioTrack::new(
                id("take", n),
                AudioTrackKind::Vocal,
                format!("Take {n}"),
                day(),
            )
            .with_audio(file.to_string_lossy(), 0, 2000, Vec::new())
        }
    };
    let mut take = track(1);
    take.fx = Some(TrackFx {
        eq_on: true,
        comp_on: true,
        de_esser_on: true,
        gate_on: true,
        delay_on: true,
        saturation_on: true,
        doubler_on: true,
        limiter_on: true,
        reverb_on: true,
        ..TrackFx::flat()
    });
    take.notes = vec![PracticeNote {
        id: id("note", 1),
        position_ms: 500,
        end_ms: None,
        content: "Breath".into(),
        created_at: day(),
        updated_at: day(),
    }];
    take.technique_markers = vec![TechniqueMarker {
        id: id("marker", 1),
        position_ms: 900,
        end_ms: Some(1400),
        technique_id: id("technique", 1),
        technique_name: "Twang".into(),
        created_at: day(),
        updated_at: day(),
    }];
    let mut takes = vec![Arc::new(take)];
    takes.extend((2..=count).map(|n| Arc::new(track(n))));
    if lacks {
        let mut empty = track(count + 1);
        empty.clips.clear();
        takes.push(Arc::new(empty));
    }
    let practice = SongPractice {
        vocal_tracks: takes,
        lyrics: vec![
            LyricLine::new("First line", Some(100)),
            LyricLine::new("Second line", Some(900)),
            LyricLine::new("Third line", None),
        ],
        fx_buses: vec![Arc::new(FxBus::new(id("bus", 1), "Bus 1", TrackFx::flat()))],
        ..created.clone()
    };
    library.song_repo.save_practice(&practice).expect("saved");
    if lacks {
        let saved = library.song_repo.get_practice(&created.id).expect("it");
        let file = &saved.vocal_tracks[1].clips[0].audio_file_path;
        std::fs::remove_file(file).expect("removed");
    }
    for (n, name) in (1..).zip(names) {
        let technique = Technique::new(id("technique", n), *name, day(), day());
        library
            .technique_repo
            .save_technique(&technique)
            .expect("saved");
    }
    let app = opened(library, &crate::router::song_practice(&created.id));
    Opened {
        app,
        left: Box::new(move || dir.path().exists() as usize),
    }
}

/// A technique with everything filled in, and an example of each kind.
pub(super) fn full_technique(edit: bool) -> Opened {
    let library = Arc::new(Library::in_memory());
    let dir = tempfile::tempdir().expect("a temp dir");
    let example = |n: i64, file: &str, kind: TechniqueMediaKind| {
        let path = dir.path().join(file);
        std::fs::write(&path, write_wav_mono(&vec![0.1; 16_000], 8000)).expect("a file");
        TechniqueMedia {
            id: id("example", n),
            path: path.to_string_lossy().into_owned(),
            kind,
            label: String::new(),
            added_at: day(),
        }
    };
    let technique = Technique {
        aliases: vec!["Edge".into()],
        tags: vec!["Quality".into()],
        summary: "Bright".into(),
        media: vec![
            example(1, "twang.wav", TechniqueMediaKind::Audio),
            example(2, "twang.mp4", TechniqueMediaKind::Video),
        ],
        ..Technique::new(id("technique", 1), "Twang", day(), day())
    };
    library
        .technique_repo
        .save_technique(&technique)
        .expect("saved");
    let page = crate::router::technique_detail(&id("technique", 1));
    let app = opened(library, &if edit { format!("{page}/edit") } else { page });
    Opened {
        app,
        left: Box::new(move || dir.path().exists() as usize),
    }
}

/// The page `open` opens, and what is clicked on it, one after another.
pub(super) struct State {
    pub(super) open: fn() -> Opened,
    pub(super) clicks: &'static [&'static str],
}

pub(super) const fn state(open: fn() -> Opened, clicks: &'static [&'static str]) -> State {
    State { open, clicks }
}

pub(super) const fn on_a_song(clicks: &'static [&'static str]) -> State {
    state(full_song, clicks)
}

pub(super) fn settings() -> Opened {
    techniques(|_| crate::router::SETTINGS.to_string())
}

/// Each page, with what can be on it.
const OPEN_PAGES: [State; 11] = [
    state(home, &[]),
    state(settings, &[]),
    state(|| full_technique(false), &[]),
    state(|| full_technique(true), &[]),
    on_a_song(&["Notes"]),
    on_a_song(&["Edit lyrics"]),
    on_a_song(&["Sync lyrics to the song"]),
    on_a_song(&["Enter focus view"]),
    on_a_song(&["Show analysis panel", "Mixer", "Loop"]),
    on_a_song(&["Show analysis lanes", "Notes", "Techniques"]),
    state(song_without_audio, &["Take 2"]),
];

/// The menus and the dialogs that come up over them.
const OPEN_OVER: [State; 10] = [
    state(home, &["New practice"]),
    state(|| full_technique(true), &["Remove"]),
    state(|| full_technique(true), &["Rename"]),
    on_a_song(&["Take 2", "Flat"]),
    on_a_song(&["Interpretation 1"]),
    on_a_song(&["Interpretation 1", "New interpretation\u{2026}"]),
    on_a_song(&["Track menu"]),
    on_a_song(&["Track menu", "Delete bus\u{2026}"]),
    on_a_song(&["Add note at playhead"]),
    on_a_song(&["Add technique at playhead"]),
];

impl State {
    pub(super) fn user(&self) -> User {
        let mut user = User::of((self.open)().app);
        focus_ring::set_navigates(true);
        for label in self.clicks {
            user.clicks_the_last(label);
        }
        user.settles();
        user
    }
}

impl User {
    /// All that comes of the last thing done has: the page is in.
    pub(super) fn settles(&mut self) {
        let slid = std::time::Instant::now() + slide::PAGE_TRANSITION;
        self.screen.take_in(vec![Message::Frame(slid)]);
        if let Some((id, Page::Settings(_))) = self.screen.app.top() {
            // The licenses, which slide over them.
            let slid = settings_screen::Message::Frame(slid);
            self.screen.take_in(vec![Message::Settings(id, slid)]);
        }
        for _ in 0..2 {
            let at = self.later();
            self.screen.drawn(at);
        }
    }

    /// Clicks the last `label`: what is over the page comes after it.
    pub(super) fn clicks_the_last(&mut self, label: &str) {
        self.settles();
        let shown = self.screen.all(label);
        let on = shown.last().unwrap_or_else(|| panic!("no {label}"));
        self.clicks_at(on.center());
    }

    pub(super) fn stops(&mut self) -> Vec<Stop> {
        stops(|operation| self.screen.operate(operation))
    }

    /// Which of all the stops `key` goes to.
    pub(super) fn goes(&mut self, key: Named) -> usize {
        let at = self.screen.now + 16 * MS;
        self.screen.feed_in(&[keys::key(key)], at);
        let has_it = self.stops().iter().position(|stop| stop.focused);
        has_it.unwrap_or_else(|| panic!("{key:?} lands on something"))
    }

    /// Which of all the stops the keys go to, from the first that Tab lands on
    /// round to it again, and how many of them Tab does: the arrow keys go on
    /// from there where more lie in line with it.
    pub(super) fn walk(&mut self) -> (Vec<usize>, usize) {
        self.walk_and(|_, _| ())
    }

    /// [`User::walk`], and `on` each of them, while it has the ring.
    pub(super) fn walk_and(&mut self, mut on: impl FnMut(&mut Self, usize)) -> (Vec<usize>, usize) {
        let mut walked = Vec::new();
        let mut tabs = 0;
        loop {
            let has_it = self.goes(Named::Tab);
            if walked.first() == Some(&has_it) {
                return (walked, tabs);
            }
            assert!(!walked.contains(&has_it), "round to the first");
            walked.push(has_it);
            on(self, has_it);
            tabs += 1;
            let group = self.stops()[has_it].group;
            let Some((_, along)) = group else {
                continue;
            };
            let key = match along {
                Along::Row => Named::ArrowRight,
                Along::Column | Along::Strip => Named::ArrowDown,
            };
            loop {
                let next = self.goes(key);
                if walked.last() == Some(&next) {
                    break;
                }
                if self.stops()[next].group != group {
                    // On to the one after, and back.
                    let back = self.goes(Named::ArrowUp);
                    assert_eq!(walked.last(), Some(&back));
                    break;
                }
                assert!(!walked.contains(&next), "to the end");
                walked.push(next);
                on(self, next);
            }
        }
    }
}

/// Whether `b`, read after `a`, comes before it on the page: to its left in
/// its row, or over it. (Over it and further right is the next column.)
fn reads_backwards(a: &Stop, b: &Stop) -> bool {
    let (a, b) = (a.drawn, b.drawn);
    let row = (a.center_y() - b.center_y()).abs() < a.height.min(b.height) / 2.0;
    let over = b.y + b.height <= a.y + 1.0;
    (row && b.x < a.x) || (over && b.x < a.center_x())
}

/// Tab goes to all that a click presses (where the pointer is a hand) in each
/// of `states`, and in the order it is read.
fn tab_reaches_all(states: &[State]) {
    for state in states {
        let mut user = state.user();
        let clicks = state.clicks;
        let before = user.stops();
        let mut walked = user.walk().0;
        // It began where the dialog put the focus.
        walked.sort_unstable();
        let inside = |stop: &Stop| {
            stop.drawn.intersection(&stop.clip).is_some_and(|shown| {
                shown.width >= stop.drawn.width - 1.0 && shown.height >= stop.drawn.height - 1.0
            })
        };
        let read: Vec<&Stop> = walked.iter().map(|&at| &before[at]).collect();
        let read: Vec<&Stop> = read.into_iter().filter(|stop| inside(stop)).collect();
        for pair in read.windows(2) {
            assert!(
                !reads_backwards(pair[0], pair[1]),
                "{clicks:?}: after {:?} comes {:?}",
                pair[0].drawn,
                pair[1].drawn
            );
        }

        let stops = user.stops();
        let hands = user.screen.hands(8);
        assert!(hands.len() > 20, "{clicks:?}: the pointer finds buttons");
        let out: Vec<Point> = hands
            .into_iter()
            .filter(|at| {
                !walked
                    .iter()
                    .any(|&stop| stops[stop].drawn.contains(*at) && stops[stop].clip.contains(*at))
            })
            .collect();
        assert!(
            out.is_empty(),
            "{clicks:?}: Tab does not reach what is at {out:?}"
        );
    }
}

#[test]
fn tab_reaches_all_that_a_click_presses_on_every_page() {
    tab_reaches_all(&OPEN_PAGES);
}

#[test]
fn tab_reaches_all_that_a_click_presses_in_menus_and_dialogs_and_nothing_under_them() {
    tab_reaches_all(&OPEN_OVER);
    for state in OPEN_OVER {
        let mut user = state.user();
        assert!(user.walk().1 < 20, "{:?}: its own", state.clicks);
    }
}

// ------------------------------------------------------ menus and dialogs

impl User {
    /// Tab, and the arrow keys, until the ring is round `label`, the last that
    /// shows: the
    /// smallest control it lies on, not the card or the row round that.
    fn tabs_to(&mut self, label: &str) {
        let on = *self.screen.all(label).last().expect(label);
        self.tabs_into(on);
    }

    fn tabs_into(&mut self, on: Rectangle) {
        let target = stop_at(&self.stops(), on.center());
        while !self.stops()[target].focused {
            let key = toward(&self.stops(), target);
            self.goes(key);
        }
        self.at = self.at.max(self.screen.now);
    }
}

/// A menu that Space opens has the ring on the row that is its current one,
/// or its first; the arrow keys go on from there, Escape closes it and gives
/// the ring back, and what a row does, its key does.
#[test]
fn a_menu_opened_with_a_key_is_used_with_the_keys_and_gives_the_ring_back() {
    for (opener, first, second) in [
        ("Flat", "Flat", "Warm Lead"),
        (
            "Interpretation 1",
            "Interpretation 1",
            "New interpretation\u{2026}",
        ),
        ("Track menu", "Auto", ""),
    ] {
        let mut user = on_a_song(&["Take 2"]).user();
        user.tabs_to(opener);
        let trigger = user.ring().expect("on it");
        user.holds(Named::Space);
        assert!(user.is_on_the_last(first), "{opener}: on {first}");
        let row = user.ring().expect("in the menu");
        // It hangs from what opened it, not from where the pointer was.
        let below = row.position() - (trigger.position() + iced::Vector::new(0.0, trigger.height));
        assert!(
            below.x.abs() < 40.0 && (0.0..60.0).contains(&below.y),
            "{opener}: {row:?} by {trigger:?}"
        );
        if !second.is_empty() {
            user.tap(Named::ArrowDown);
            assert!(user.is_on_the_last(second), "{opener}: on {second}");
        }
        user.tap(Named::Escape);
        assert_eq!(user.ring(), Some(trigger), "{opener}: closed");
    }

    // A preset picked: the menu goes, and its button has the ring.
    let mut user = on_a_song(&["Take 2"]).user();
    user.tabs_to("Flat");
    let trigger = user.ring();
    for key in [Named::Space, Named::ArrowDown, Named::Enter] {
        user.tap(key);
    }
    user.settles();
    assert_eq!(user.screen.all("Warm Lead").len(), 1, "picked");
    assert_eq!(user.ring(), trigger);
    // And a click takes it away for good.
    user.tap(Named::Space);
    user.clicks_the_last("Bright Lead");
    assert_eq!(user.ring(), None);
}

/// The tag menu of the technique library took no key but Escape: nothing in it
/// had the ring.
#[test]
fn the_tag_menu_is_used_with_the_keys() {
    let library = Arc::new(Library::in_memory());
    for (n, tag) in [(1, Some("Bright")), (2, Some("Dark")), (3, None)] {
        let technique = Technique {
            tags: tag.into_iter().map(String::from).collect(),
            ..Technique::new(id("technique", n), "Twang", day(), day())
        };
        let saved = library.technique_repo.save_technique(&technique);
        saved.expect("saved");
    }
    let mut user = User::of(opened(library, crate::router::TECHNIQUE_LIBRARY));
    focus_ring::set_navigates(true);
    user.tabs_to("All tags");
    let trigger = user.ring();
    user.tap(Named::Space);
    assert!(user.is_on_the_last("All tags"), "its current row");
    for (key, on) in [
        (Named::ArrowDown, "Untagged"),
        (Named::ArrowDown, "Bright"),
        (Named::End, "Dark"),
        (Named::Home, "All tags"),
        (Named::ArrowUp, "All tags"),
    ] {
        user.tap(key);
        assert!(user.is_on_the_last(on), "{key:?}: {on}");
    }
    user.tap(Named::Escape);
    assert_eq!(user.ring(), trigger, "closed");
    for key in [Named::Space, Named::End, Named::Enter] {
        user.tap(key);
    }
    user.settles();
    assert_eq!(user.screen.all("1 of 3").len(), 1, "filtered");
    assert!(user.is_on("Dark"), "on the button, which reads it");
    user.tap(Named::Space);
    assert!(user.is_on_the_last("Dark"), "its current row");
}

impl User {
    fn is_on_the_last(&mut self, label: &str) -> bool {
        let ring = self.ring();
        let shown = self.screen.all(label).last().copied();
        ring.zip(shown)
            .is_some_and(|(ring, label)| ring.contains(label.center()))
    }
}

/// Return is a dialog's default button's, unless another has the ring; Tab
/// keeps to the dialog's own, and Escape closes it at once.
#[test]
fn a_dialog_is_answered_with_the_keys() {
    let ask = || {
        let Opened { app, left } = home();
        let mut user = User::of(app);
        focus_ring::set_navigates(true);
        user.tabs_to("New practice");
        user.tap(Named::Enter);
        user.settles();
        assert_eq!((user.dialogs(), user.ring()), (1, None), "its field");
        user.types("Song");
        (user, left)
    };
    // Return in the field creates it.
    let (mut user, left) = ask();
    user.tap(Named::Enter);
    user.settles();
    assert_eq!((user.dialogs(), left()), (0, 17));
    // On Cancel it is Cancel's, and the ring is back on what asked.
    let (mut user, left) = ask();
    user.tabs_to("Cancel");
    user.tap(Named::Enter);
    user.settles();
    assert_eq!((user.dialogs(), left()), (0, 16));
    assert!(user.is_on("New practice"));
    // Escape is the dialog's while it is up, with the ring in it too.
    let (mut user, left) = ask();
    user.tabs_to("Cancel");
    user.tap(Named::Escape);
    user.settles();
    assert_eq!((user.dialogs(), left()), (0, 16));
    assert!(user.is_on("New practice"));
}

/// The guards against a run of clicks hold no key back: a key held down, or
/// pressed again on what it brought up, answers no question.
#[test]
fn a_key_held_or_pressed_again_confirms_no_delete() {
    // A card's trash, then the technique's own.
    for (open, trash) in [
        (home as fn() -> Opened, "Delete practice"),
        (|| full_technique(false), "Delete technique"),
    ] {
        for key in [Named::Space, Named::Enter] {
            let mut user = state(open, &[]).user();
            let first = user.screen.all(trash)[0];
            user.tabs_into(first);
            user.holds(key);
            user.holds(key);
            user.tap(key);
            assert_eq!((user.dialogs(), user.routes()), (1, 1), "{trash}: {key:?}");
        }
    }

    // Saved, the technique has its trash where Save was: the ring is not on
    // it.
    let mut user = state(|| full_technique(true), &[]).user();
    user.tabs_to("Save");
    user.holds(Named::Space);
    user.settles();
    assert!(!user.screen.all("Delete technique").is_empty(), "saved");
    user.holds(Named::Space);
    user.tap(Named::Enter);
    assert_eq!(user.dialogs(), 0);
}

/// What a key pressed has the ring still, whatever its press changed about it
/// (an effect's header drawn in a layer while it is off, a chevron turning, the
/// red dot that comes before a take's \u{22ef}): the next Space is its own, and
/// does not start playback.
#[test]
fn what_a_key_presses_has_the_ring_still() {
    let presses = |state: &State, on: Rectangle| {
        let mut user = state.user();
        let page = user.screen.app.top().map(|(id, _)| id);
        user.tabs_into(on);
        user.tap(Named::Space);
        user.settles();
        // Closes the menu it opened, which gives the ring back.
        if !user.screen.all("Rename\u{2026}").is_empty() {
            user.tap(Named::Escape);
            user.settles();
        }
        let there = user.stops().into_iter().find(|stop| stop.drawn == on);
        let stays = user.dialogs() == 0 && user.screen.app.top().map(|(id, _)| id) == page;
        if let Some(stop) = there.filter(|_| stays) {
            assert!(stop.focused, "{:?}: {on:?}", state.clicks);
            return true;
        }
        false
    };
    for edit in [false, true] {
        let page: fn() -> Opened = if edit {
            || full_technique(true)
        } else {
            || full_technique(false)
        };
        let page = state(page, &[]);
        let stops = page.user().stops();
        let controls = stops.iter().filter(|stop| !stop.field);
        let kept = controls.filter(|stop| presses(&page, stop.drawn)).count();
        assert!(kept > 5, "editing {edit}: {kept}");
    }
    // Take 1 is not the one selected.
    let song = on_a_song(&["Take 2"]);
    let mut user = song.user();
    let power = user
        .stops()
        .into_iter()
        .find(|stop| stop.drawn.width == 18.0);
    let mut on = vec![power.expect("an effect's power button").drawn];
    for label in ["Track menu", "Show analysis lanes", "M", "Loop"] {
        let label = user.screen.all(label)[0];
        let stops = user.stops();
        on.push(stops[stop_at(&stops, label.center())].drawn);
    }
    for on in on {
        assert!(presses(&song, on), "{on:?} is where it was");
    }
}

/// A control takes Return alone, and a dialog's default button any Return:
/// ⇧Return on Cancel created the practice.
#[test]
fn return_with_shift_on_cancel_is_not_the_default_buttons() {
    let Opened { app, left } = home();
    let mut user = User::of(app);
    focus_ring::set_navigates(true);
    let before = left();
    user.tabs_to("New practice");
    user.tap(Named::Enter);
    user.settles();
    assert_eq!(user.dialogs(), 1);
    user.types("Song");
    user.tabs_to("Cancel");
    user.press(iced::keyboard::Key::Named(Named::Enter), true);
    user.settles();
    assert_eq!(left(), before, "nothing created");
}

/// The keys a card's menu names are the card's: pressed while the menu is open,
/// and after Escape has closed it. They did nothing in either place unless an
/// arrow key had chosen the card.
#[test]
fn the_keys_a_cards_menu_names_do_what_it_says() {
    for Cards {
        open,
        name,
        renames_in_a_dialog,
    } in PAGES
    {
        for escaped in [false, true] {
            let menu_of = |n: usize| {
                let mut user = User::of(open().app);
                focus_ring::set_navigates(false);
                user.settles();
                let card = user.screen.all(&name(n))[0];
                let at = user.later();
                (user.screen).click_with(mouse::Button::Right, card.center(), at);
                assert!(!user.screen.all("\u{232B}").is_empty(), "its menu");
                if escaped {
                    user.tap(Named::Escape);
                    assert!(user.screen.all("\u{232B}").is_empty(), "closed");
                    assert!(user.is_on(&name(n)), "chosen");
                }
                user
            };
            let mut user = menu_of(5);
            user.holds(Named::Backspace);
            assert_eq!(user.dialogs(), 1, "asks to delete, {escaped}");
            assert!(user.screen.all("\u{232B}").is_empty(), "and closes");
            user.tap(Named::Escape);
            assert!(user.is_on(&name(5)));

            let mut user = menu_of(5);
            user.tap(Named::F2);
            let renames = (user.dialogs(), user.routes());
            let asked = if renames_in_a_dialog { (1, 1) } else { (0, 2) };
            assert_eq!(renames, asked, "renames, {escaped}");
        }
    }
}

/// Escape takes the ring away, and Tab goes on from there: the next control, or
/// with ⇧ the one before. Once the pointer has been pressed it begins
/// again.
#[test]
fn tab_goes_on_from_where_escape_took_the_ring() {
    let mut user = on_a_song(&["Take 2"]).user();
    user.tabs_to("Loop");
    let at = |user: &mut User| user.stops().iter().position(|stop| stop.focused);
    let on = at(&mut user).expect("a ring");
    user.tap(Named::Escape);
    assert_eq!(user.ring(), None);
    user.tap(Named::Tab);
    assert_eq!(at(&mut user), Some(on + 1));
    user.tap(Named::Escape);
    user.press(iced::keyboard::Key::Named(Named::Tab), true);
    assert_eq!(at(&mut user), Some(on));
    // The next one has nothing to do with it.
    user.tap(Named::Escape);
    user.clicks_at(Point::new(700.0, 20.0));
    user.tap(Named::Tab);
    assert_eq!(at(&mut user), Some(0));
}

/// Each take was a stop of Tab's for every button of its header, no key went
/// from one take to the next, and the panel under 24 of them was the 270th
/// stop.
#[test]
fn a_takes_header_is_one_stop_of_tabs_and_f6_goes_past_them_all() {
    let mut user = on_a_song(&["Take 2"]).user();
    let menus = user.screen.all("Track menu");
    let [first, second, bus] = menus[..] else {
        panic!("a menu for each take and the bus: {menus:?}");
    };
    user.tabs_into(first);
    for (key, on) in [(Named::ArrowDown, second), (Named::ArrowDown, bus)] {
        user.tap(key);
        assert!(user.stays(&on), "{key:?}");
    }
    user.tap(Named::ArrowUp);
    assert!(user.stays(&second));
    // Its menu opens there, and gives the ring back.
    user.tap(Named::Space);
    assert!(!user.screen.all("Rename\u{2026}").is_empty(), "its menu");
    user.tap(Named::Escape);
    user.settles();
    assert!(user.stays(&second));

    // To each panel once, and back to it.
    let f6 = iced::keyboard::Key::Named(Named::F6);
    let mut at = Vec::new();
    for _ in 0..5 {
        user.press(f6.clone(), false);
        at.push(user.ring().expect("a ring"));
    }
    assert!(user.stays(&second), "{at:?}");
    for (n, ring) in at.iter().enumerate() {
        assert!(!at[..n].contains(ring), "{at:?}");
    }
    user.press(f6, true);
    assert_eq!(user.ring(), at.get(3).copied(), "back");

    // One of Tab's each: the header, and what lies in the lane.
    user.tabs_into(first);
    user.tap(Named::Tab);
    assert!(user.ring().is_some_and(|ring| ring.x > first.x), "the clip");
    user.tap(Named::Tab);
    let header = user.ring().expect("a ring");
    assert!(header.contains(second.center()) && header.width > 150.0);
}

/// From the search field no key went to what it had found but Tab, past all
/// that lies between.
#[test]
fn down_and_return_go_from_the_search_to_the_first_card() {
    for key in [Named::ArrowDown, Named::Enter] {
        let library = || techniques(|_| crate::router::TECHNIQUE_LIBRARY.to_string());
        let mut user = state(library, &[]).user();
        let field = |user: &mut User| user.stops().iter().any(|stop| stop.field && stop.focused);
        while !field(&mut user) {
            user.goes(Named::Tab);
        }
        user.types("Technique 12");
        user.settles();
        assert_eq!(user.ring(), None);
        user.tap(Named::ArrowUp);
        assert!(field(&mut user), "its own");
        user.tap(key);
        assert!(user.is_on("Technique 12"), "{key:?}");
        user.press(iced::keyboard::Key::Named(Named::Tab), true);
        user.tap(Named::Escape);
        user.settles();
    }
}

/// Each of the hundreds of packages was a stop of Tab's, and no key scrolled the
/// text of one.
#[test]
fn the_licenses_are_a_list_and_a_text_that_the_keys_go_through() {
    let mut user = state(settings, &[]).user();
    user.press(iced::keyboard::Key::Named(Named::Tab), true);
    user.tap(Named::Space);
    user.settles();
    let data = licenses::license_data();
    // One whose text is longer than the page.
    let long = |name: &String| {
        let text = |entry: &&licenses::LicenseEntry| entry.text.len();
        data.licenses_of(name).iter().map(text).sum::<usize>() > 10_000
    };
    let n = data.packages().iter().skip(1).position(long).expect("one") + 1;
    assert_eq!(user.goes(Named::Tab), 0, "Back");
    user.goes(Named::Tab);
    let is_on = |user: &mut User, n: usize| user.on().starts_with(&data.packages()[n]);
    assert!(is_on(&mut user, 0));
    for _ in 0..=n {
        user.goes(Named::ArrowDown);
    }
    assert!(is_on(&mut user, n + 1));
    user.goes(Named::ArrowUp);
    assert!(is_on(&mut user, n));
    user.tap(Named::Enter);
    user.settles();
    user.goes(Named::Tab);
    let text = user.ring().expect("the text");
    assert!(text.width > 500.0 && text.height > 500.0, "{text:?}");
    let before = user.screen.texts();
    user.tap(Named::End);
    assert!(user.screen.texts() != before, "scrolled");
    // Back to the package that shows, not to the first.
    user.press(iced::keyboard::Key::Named(Named::Tab), true);
    assert!(is_on(&mut user, n), "on {}", user.on());
}

/// The picker has one highlight, and the ring keeps to it: they were on two
/// rows, and Return picked the one that did not light up.
#[test]
fn the_technique_pickers_ring_and_its_highlight_are_on_one_row() {
    let open = || song_with(&["Belt", "Cry", "Hum", "Sob"], false);
    let clicks = &["Techniques", "Add technique at playhead"];
    let mut user = state(open, clicks).user();
    // From the search field, the highlight alone.
    user.tap(Named::ArrowDown);
    assert_eq!(user.ring(), None);
    for (key, on) in [
        (Named::Tab, "Cry"),
        (Named::ArrowDown, "Hum"),
        (Named::ArrowDown, "Sob"),
        (Named::Home, "Sob"),
        (Named::ArrowUp, "Hum"),
    ] {
        user.tap(key);
        assert!(user.is_on_the_last(on), "{key:?}: {on}");
    }
    // The pointer takes both along.
    let belt = user.screen.all("Belt").last().expect("a row").center();
    let at = user.later();
    user.screen.move_to(belt, at);
    user.settles();
    assert!(user.is_on_the_last("Belt"));
    // One stop of Tab's: on from the list, and back to the same row.
    user.tap(Named::Tab);
    assert!(!user.is_on_the_last("Cry"), "{}", user.on());
    user.press(iced::keyboard::Key::Named(Named::Tab), true);
    assert!(user.is_on_the_last("Belt"));
    user.tap(Named::ArrowDown);
    user.tap(Named::Enter);
    user.settles();
    assert_eq!(user.screen.all("Hum").len(), 0, "closed");
    assert!(!user.screen.all("Cry").is_empty(), "added");
}

/// Review 26, 1: closed from its search field, the picker gave the ring back to
/// what opened it; from a row of its list, by Return or by Escape, it left it
/// nowhere, and the next Space played the song.
#[test]
fn the_technique_picker_gives_the_ring_back_from_its_list_too() {
    const ADD: &str = "Add technique at playhead";
    for close in [Named::Enter, Named::Escape] {
        let mut user = on_a_song(&["Take 2"]).user();
        // In the first take's header.
        let opener = user.screen.all(ADD)[0];
        user.tabs_into(opener);
        user.tap(Named::Space);
        user.settles();
        assert_eq!(user.ring(), None, "in its search field");
        user.tap(Named::Tab);
        assert!(user.is_on_the_last("Twang"), "its row: on {}", user.on());
        user.tap(close);
        user.settles();
        let ring = user.ring();
        let ring = ring.unwrap_or_else(|| panic!("{close:?}: no ring"));
        assert!(ring.contains(opener.center()), "{close:?}: {ring:?}");
    }
}

/// Review 26, 5: Delete asked about the selected clip, whatever had the ring: on
/// one take's header, about another's.
#[test]
fn delete_is_about_what_has_the_ring() {
    let mut user = on_a_song(&["Take 2"]).user();
    let menus = user.screen.all("Track menu");
    user.tabs_into(menus[0]);
    // The first take's clip, which Space selects.
    user.tap(Named::Tab);
    user.tap(Named::Space);
    let asks = |user: &mut User| {
        user.tap(Named::Backspace);
        let asks = user.dialogs() == 1;
        if asks {
            assert!(!user.screen.all("Delete this clip?").is_empty());
            user.tap(Named::Escape);
            user.settles();
        }
        asks
    };
    assert!(asks(&mut user), "on the clip");
    user.tap(Named::Tab);
    assert!(user.on().contains("Take 2"), "its header: {}", user.on());
    assert!(!asks(&mut user), "on a take's header");
    user.tap(Named::ArrowRight);
    assert!(!asks(&mut user), "and on what is in it: {}", user.on());
    user.tap(Named::Escape);
    assert_eq!(user.ring(), None);
    assert!(asks(&mut user), "the selected clip's");
}

/// Review 26, 7: what had come to the licenses as they slid in was gone once
/// they were in.
#[test]
fn the_ring_that_comes_to_the_licenses_on_their_way_in_stays() {
    let mut user = state(settings, &[]).user();
    user.press(iced::keyboard::Key::Named(Named::Tab), true);
    user.tap(Named::Space);
    user.tap(Named::Tab);
    assert_eq!(user.on(), "Back", "as they slide in");
    user.settles();
    assert_eq!(user.on(), "Back", "they are in");
}

/// ↓ through the headers ended at the last bus, and only Tab came to the
/// Master's level. Its header is the last of them; and ↓ held down on a button
/// of the others does not go on into the level, which the next would set.
#[test]
fn down_goes_through_the_headers_to_the_master() {
    let mut user = on_a_song(&["Take 2"]).user();
    let volume = |user: &User| {
        let song = practice(&user.screen).practice().expect("a song");
        song.master_volume
    };
    let menus = user.screen.all("Track menu");
    let bus = *menus.last().expect("the bus's");
    user.tabs_into(bus);
    for _ in 0..3 {
        user.tap(Named::ArrowDown);
        assert!(user.on().starts_with("Master"), "{}", user.on());
    }
    assert_eq!(volume(&user), 1.0);
    // Space is not its: it plays the song, as with no ring at all.
    user.tap(Named::ArrowRight);
    let fader = user.ring().expect("its level");
    user.tap(Named::ArrowDown);
    assert!(volume(&user) < 1.0, "set");
    assert_eq!(user.ring(), Some(fader));
    user.tap(Named::ArrowLeft);
    assert!(user.on().starts_with("Master"), "{}", user.on());
    user.tap(Named::ArrowUp);
    let ring = user.ring().expect("a ring");
    assert!(ring.contains(bus.center()), "the bus's header: {ring:?}");
}

/// Five takes, whose mixer took 39 stops of Tab's more than another tab.
pub(super) fn five_takes() -> Opened {
    song_of(5, &["Twang"], false)
}

/// A strip of the mixer is one stop of Tab's, as a header is, and ← and → go
/// to the same control of the next, but on a knob or a fader, which they set.
#[test]
fn a_strip_of_the_mixer_is_one_stop_of_tabs_and_left_and_right_go_to_the_next() {
    let opened = |clicks| state(five_takes, clicks).user();
    let pitch = opened(&["Show analysis panel", "Pitch"]).walk().1;
    let mut user = opened(&["Show analysis panel", "Mixer"]);
    let mixer = user.walk().1;
    println!("Tab's stops: {pitch} with Pitch, {mixer} with the mixer");
    // The takes', the bus's and the Master's; the input's and the tile for
    // another bus.
    assert!(mixer <= pitch + 5 + 2 + 2, "{pitch}, then {mixer}");

    let solos = user.screen.all("S");
    let [.., fourth, fifth, bus] = solos[..] else {
        panic!("{solos:?}");
    };
    user.tabs_into(fourth);
    for (key, on) in [
        (Named::ArrowRight, fifth),
        (Named::ArrowRight, bus),
        (Named::ArrowLeft, fifth),
    ] {
        user.tap(key);
        let ring = user.ring().expect("a ring");
        let on_it = ring.contains(on.center()) && ring.width < 30.0;
        assert!(on_it, "{key:?}: {ring:?}, not round {on:?}");
    }
    // Under it the knob, which they turn.
    let pan = |user: &User| {
        let song = practice(&user.screen).practice().expect("a song");
        song.vocal_tracks[4].pan
    };
    user.tap(Named::ArrowDown);
    let knob = user.ring().expect("its knob");
    user.tap(Named::ArrowRight);
    assert!(pan(&user) > 0.0);
    assert_eq!(user.ring(), Some(knob));
    // From a strip on, to the last, whose level none of them sets.
    user.tap(Named::Home);
    for _ in 0..4 {
        user.tap(Named::ArrowRight);
    }
    assert!(user.on().starts_with("Master"), "{}", user.on());
    let song = practice(&user.screen).practice().expect("a song");
    assert_eq!(song.master_volume, 1.0);
}
