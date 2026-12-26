//! What a key has pressed keeps the keyboard's ring, or hands it to what takes
//! its place: on every page, in every state of it. Without it the next Space
//! would play the song, or press what nobody chose.

use std::collections::HashMap;

use iced::keyboard::key::Named;
use iced::Rectangle;

use super::by_keyboard::{full_technique, on_a_song, settings, song_without_audio, state, State};
use super::click_runs::{home, techniques};
use super::keyboard_back::User;
use super::*;
use crate::ui::core::widgets::animated::testing::MS;
use crate::ui::core::widgets::focus_ring::{testing as keys, RING_COLOR};
use crate::ui::core::widgets::focus_traversal::testing::{give_to, stop_at, Stop};
use crate::ui::song_practice_detail::widgets::left_panel::{EMPTY_SLOT, REMOVE_SEND};
use crate::ui::song_practice_detail::widgets::song_practice_detail_screen::{
    NEW_INTERPRETATION, RENAME_INTERPRETATION,
};
use crate::ui::song_practice_detail::widgets::track_context_menu::{
    ADD_NOTE_AT_PLAYHEAD, ADD_TECHNIQUE_AT_PLAYHEAD, DELETE_TAKE, RENAME,
};
use crate::ui::song_practice_detail::widgets::track_row::{MISSING_FILE, TRACK_MENU};

fn is_in(outer: &Rectangle, inner: &Rectangle) -> bool {
    outer.expand(0.5).contains(inner.center())
}

impl User {
    /// What the control at `at` reads or is labelled, its icons left out.
    fn named(&mut self, at: &Rectangle) -> String {
        let icon = |c| ('\u{e000}'..'\u{f8ff}').contains(&c);
        let mut names: Vec<String> = self
            .screen
            .texts()
            .into_iter()
            .filter(|(text, on)| is_in(at, on) && !text.chars().any(icon))
            .map(|(text, _)| text)
            .collect();
        names.dedup();
        names.truncate(3);
        names.join("/")
    }

    fn page_id(&self) -> Option<PageId> {
        self.screen.app.top().map(|(id, _)| id)
    }

    /// Whether the ring is on what is at `on`.
    pub(super) fn stays(&mut self, on: &Rectangle) -> bool {
        let ring = self.ring();
        ring.is_some_and(|ring| is_in(&ring, on) && (ring.width - on.width).abs() < 2.0)
    }
}

/// What hands the ring on, and to what: a button that says the other thing once
/// pressed, one that goes with what it closes, a page's Back, and Sync, whose
/// Space is the song's from then on.
const HANDED: [(&str, &str); 16] = [
    ("Hide inspector", "Show inspector"),
    ("Show inspector", "Hide inspector"),
    ("Hide side panel", "Show side panel"),
    ("Show side panel", "Hide side panel"),
    ("Hide analysis panel", "Show analysis panel"),
    ("Show analysis panel", "Hide analysis panel"),
    ("Hide mixer", "Show mixer"),
    ("Hide analysis lanes", "Show analysis lanes"),
    ("Show analysis lanes", "Hide analysis lanes"),
    ("Enter focus view", "Exit focus view"),
    ("Exit focus view", "Enter focus view"),
    ("Cancel", "Edit"),
    ("Save", "Edit"),
    ("Done", "Sync lyrics to the song"),
    ("Sync lyrics to the song", ""),
    ("Back", ""),
];

/// Every control in `state` that the state before it, `known`, has not is
/// pressed, twice. After each press the ring is on it or on one of the same
/// name (it moved, a list with it), or it opened something (another page too), and
/// Escape gives it back; or else it is on what [`HANDED`] says.
fn what_is_pressed_keeps_the_ring(state: &State, known: Option<&State>) {
    let kind = |user: &mut User, stop: &Stop| {
        let name = user
            .named(&stop.drawn)
            .replace(|c: char| c.is_ascii_digit(), "");
        (name, stop.drawn.width as i32, stop.drawn.height as i32)
    };
    let mut met = HashMap::new();
    if let Some(known) = known {
        let mut user = known.user();
        for stop in user.stops() {
            met.insert(kind(&mut user, &stop), 2);
        }
    }

    let mut user = state.user();
    let count = user.stops().len();
    // Whether the page is as it was opened.
    let mut fresh = true;
    let mut pressed = 0;
    let mut lost = Vec::new();
    for n in 0..count {
        if !fresh {
            user = state.user();
        }
        let stop = user.stops()[n];
        // Two of a kind stand for the rest (the cards, the takes).
        let met = met.entry(kind(&mut user, &stop)).or_insert(0);
        *met += 1;
        if stop.field || *met > 2 {
            fresh = true;
            continue;
        }
        fresh = false;
        pressed += 1;
        give_to(n, |operation| user.screen.operate(operation));
        let (on, name) = (stop.drawn, user.named(&stop.drawn));
        let (page, dialogs) = (user.page_id(), user.dialogs());
        for _ in 0..2 {
            user.tap(Named::Space);
            user.settles();
            if !user.screen.all("Loading practice").is_empty() {
                break;
            }
            if user.stays(&on) {
                continue;
            }
            let ring = user.ring();
            let to = ring.map(|ring| user.named(&ring)).unwrap_or_default();
            let handed = |(from, on): &(&str, &str)| {
                name.contains(from) && to.contains(on) && to.is_empty() == on.is_empty()
            };
            if (!name.is_empty() && to == name) || HANDED.iter().any(handed) {
                break;
            }
            user.tap(Named::Escape);
            user.settles();
            let back = (user.page_id(), user.dialogs()) == (page, dialogs);
            if !back || !user.stays(&on) {
                lost.push((name.clone(), on, to));
            }
            break;
        }
    }
    assert!(pressed > 0);
    assert!(lost.is_empty(), "{:?}: from, to {lost:#?}", state.clicks);
}

/// `what_is_pressed_keeps_the_ring` in one state each.
macro_rules! presses_all {
    ($($name:ident: $state:expr, $known:expr;)*) => {
        $(#[test]
        fn $name() {
            what_is_pressed_keeps_the_ring(&$state, $known);
        })*
    };
}

const SONG: State = on_a_song(&[]);

presses_all! {
    on_home: state(home, &[]), None;
    in_the_settings: state(settings, &[]), None;
    in_the_technique_library:
        state(|| techniques(|_| crate::router::TECHNIQUE_LIBRARY.to_string()), &[]), None;
    on_a_technique: state(|| full_technique(false), &[]), None;
    in_the_techniques_editor: state(|| full_technique(true), &[]), None;
    on_a_song_page: SONG, None;
    with_a_take_and_its_notes: on_a_song(&["Take 2", "Notes"]), Some(&SONG);
    with_a_takes_techniques: on_a_song(&["Take 1", "Techniques"]), Some(&SONG);
    in_the_lyrics_editor: on_a_song(&["Edit lyrics"]), Some(&SONG);
    in_the_lyrics_sync: on_a_song(&["Sync lyrics to the song"]), Some(&SONG);
    in_the_lyrics_focus_view: on_a_song(&["Enter focus view"]), Some(&SONG);
    in_the_analysis_lanes: on_a_song(&["Show analysis lanes"]), Some(&SONG);
    in_the_mixer: on_a_song(&["Show analysis panel", "Mixer", "Loop"]), Some(&SONG);
    in_the_analysis_panel: on_a_song(&["Show analysis panel", "Pitch"]), Some(&SONG);
    with_a_bus: on_a_song(&["Bus 1"]), Some(&SONG);
    where_audio_is_missing: {
        let state = state(song_without_audio, &["Take 2"]);
        let shown = state.user().screen.all(MISSING_FILE).len();
        assert!(shown > 0, "it says so");
        state
    }, Some(&SONG);
    with_every_takes_notes: on_a_song(&["Bus 1", "Notes"]), Some(&SONG);
    with_every_takes_techniques: on_a_song(&["Bus 1", "Techniques"]), Some(&SONG);
}

impl User {
    /// The last `label`'s control used from the keyboard.
    fn uses(&mut self, label: &str) {
        let on = *self.screen.all(label).last().expect(label);
        self.uses_at(on);
    }

    fn uses_at(&mut self, on: Rectangle) {
        let n = stop_at(&self.stops(), on.center());
        give_to(n, |operation| self.screen.operate(operation));
        self.tap(Named::Space);
        self.settles();
    }

    /// What the control with the ring reads or is labelled.
    pub(super) fn on(&mut self) -> String {
        let ring = self.ring();
        ring.map(|ring| self.named(&ring)).unwrap_or_default()
    }
}

/// A dialog that a menu's row opens gives the ring back to what opened the
/// menu, whichever way it is answered: with Return in its field, with Escape or
/// with its button.
#[test]
fn a_dialog_opened_from_a_menu_gives_the_ring_back_to_the_menus_button() {
    let versions = "Interpretation 1";
    // (The note's Return is a new line.)
    for (opener, row, keys) in [
        (TRACK_MENU, RENAME, true),
        (TRACK_MENU, ADD_NOTE_AT_PLAYHEAD, false),
        (TRACK_MENU, ADD_TECHNIQUE_AT_PLAYHEAD, false),
        (TRACK_MENU, DELETE_TAKE, false),
        (versions, NEW_INTERPRETATION, true),
        (versions, RENAME_INTERPRETATION, true),
    ] {
        for close in ["Escape", "Cancel", "Return"] {
            let mut user = on_a_song(&["Take 2"]).user();
            // The first take's.
            let opener = user.screen.all(opener)[0];
            user.uses_at(opener);
            user.uses(row);
            match close {
                "Escape" => user.tap(Named::Escape),
                // (The technique picker has none.)
                "Cancel" if !user.screen.all("Cancel").is_empty() => user.uses("Cancel"),
                "Return" if keys => {
                    user.types("Breathe");
                    user.tap(Named::Enter);
                }
                _ => continue,
            }
            user.settles();
            assert!(user.screen.all(row).is_empty(), "closed");
            let ring = user.ring();
            let ring = ring.unwrap_or_else(|| panic!("{row}, {close}: no ring"));
            assert!(ring.contains(opener.center()), "{row}, {close}: {ring:?}");
        }
    }
}

/// A bus chosen for a send, and a send removed, had left the ring nowhere, or
/// on the X of the send after it.
#[test]
fn a_sends_slot_keeps_the_ring_as_its_send_comes_and_goes() {
    let mut user = on_a_song(&["Take 2", "New bus"]).user();
    user.clicks_the_last("Take 2");
    user.settles();
    for bus in ["Bus 1", "Bus 2"] {
        user.uses(EMPTY_SLOT);
        // The first it offers.
        user.tap(Named::Enter);
        user.settles();
        assert!(user.on().contains(bus), "the send's: {}", user.on());
    }
    let first = *user.screen.all(REMOVE_SEND).first().expect("two sends");
    user.uses_at(first);
    let on = user.on();
    assert!(on.contains("Bus 2"), "the send that is there now: {on}");
    user.uses(REMOVE_SEND);
    assert!(user.on().contains(EMPTY_SLOT), "{}", user.on());
}

/// What a key does away with leaves the ring on what takes its place, or on what
/// it came from: a panel's button on the strip that unfolds it, an editor's
/// Cancel on the pencil. It was gone, and the next Space played the song.
#[test]
fn the_ring_goes_to_what_takes_the_place_of_what_was_pressed() {
    const ESCAPE: &str = "\u{1b}";
    let technique = || state(|| full_technique(true), &[]);
    let cases: [(State, &[&str], &str); 13] = [
        (on_a_song(&[]), &["Hide inspector"], "Show inspector"),
        (
            on_a_song(&["Hide inspector"]),
            &["Show inspector"],
            "Hide inspector",
        ),
        (on_a_song(&[]), &["Hide side panel"], "Show side panel"),
        (
            on_a_song(&["Hide side panel"]),
            &["Show side panel"],
            "Hide side panel",
        ),
        (on_a_song(&[]), &["Edit lyrics", ESCAPE], "Edit lyrics"),
        (on_a_song(&[]), &["Edit lyrics", "Cancel"], "Edit lyrics"),
        (on_a_song(&["Edit lyrics"]), &["Cancel"], "Edit lyrics"),
        (on_a_song(&["Edit lyrics"]), &["Save"], "Edit lyrics"),
        (
            on_a_song(&["Sync lyrics to the song"]),
            &["Done"],
            "Sync lyrics to the song",
        ),
        (
            on_a_song(&[]),
            &["Enter focus view", ESCAPE],
            "Enter focus view",
        ),
        (
            on_a_song(&["Enter focus view"]),
            &["Exit focus view"],
            "Enter focus view",
        ),
        (technique(), &["Cancel"], "Edit"),
        (technique(), &["Save"], "Edit"),
    ];
    for (state, uses, on) in cases {
        let mut user = state.user();
        for label in uses {
            if *label == ESCAPE {
                user.tap(Named::Escape);
                user.settles();
            } else {
                user.uses(label);
            }
        }
        assert!(user.on().contains(on), "{uses:?}: on {:?}", user.on());
        assert_eq!(user.dialogs(), 0);
    }
}

/// The licenses are a page of their own over the settings: Tab begins at its
/// top, not where it was on what they cover, and closed they leave the ring on
/// what opened them.
#[test]
fn the_licenses_opened_with_a_key_give_the_ring_back() {
    let mut user = state(settings, &[]).user();
    // The last on the page.
    user.press(iced::keyboard::Key::Named(Named::Tab), true);
    assert!(user.on().contains("Licenses"));
    user.tap(Named::Space);
    user.settles();
    assert_eq!(user.ring(), None);
    user.tap(Named::Tab);
    assert_eq!(user.on(), "Back");
    user.tap(Named::Escape);
    user.settles();
    assert!(user.on().contains("Licenses"), "on {:?}", user.on());
}

/// Deleted from the keyboard, a take leaves Tab at its neighbour: it went on
/// from as many controls down the page as had come before it, past the next
/// take, or up in the inspector, which another take fills otherwise.
#[test]
fn tab_goes_on_at_the_neighbour_of_a_deleted_take() {
    for (back, on) in [(false, "Take 2"), (true, "Interpretation 1")] {
        // Take 1's effects fill the inspector.
        let mut user = on_a_song(&["Take 1"]).user();
        let menu = user.screen.all(TRACK_MENU)[0];
        user.uses_at(menu);
        user.uses(DELETE_TAKE);
        user.uses("Delete");
        assert!(user.screen.all("Take 1").is_empty(), "deleted");
        assert_eq!(user.ring(), None);
        user.press(iced::keyboard::Key::Named(Named::Tab), back);
        assert!(user.on().contains(on), "{on}: on {:?}", user.on());
    }
}

/// What a key opens over a page, and what is clicked before.
const OPENED: [(State, &str); 11] = [
    (state(home, &[]), "New practice"),
    (state(|| full_technique(true), &[]), "Remove"),
    (state(|| full_technique(true), &[]), "Rename"),
    (on_a_song(&["Take 2"]), "Flat"),
    (on_a_song(&["Take 2"]), EMPTY_SLOT),
    (on_a_song(&[]), "Interpretation 1"),
    (on_a_song(&[]), TRACK_MENU),
    (on_a_song(&[]), "Add note at playhead"),
    (on_a_song(&[]), "Add technique at playhead"),
    (on_a_song(&["Take 1", "Notes"]), "Breath"),
    (on_a_song(&[]), "Enter focus view"),
];

/// Pages, what is on them, and what a key brings in there.
const COMING_IN: [(State, &str); 11] = [
    (state(home, &[]), "Techniques"),
    (state(home, &[]), "Settings"),
    (state(|| full_technique(false), &[]), "Edit"),
    (state(|| full_technique(true), &[]), "Cancel"),
    (state(|| full_technique(true), &[]), "Save"),
    (on_a_song(&[]), "Back"),
    (on_a_song(&[]), "Show analysis panel"),
    (on_a_song(&["Show analysis panel"]), "Pitch"),
    (on_a_song(&["Show analysis panel"]), "Mixer"),
    (on_a_song(&["Hide inspector"]), "Show inspector"),
    (on_a_song(&["Hide side panel"]), "Show side panel"),
];

impl User {
    /// Space, on what is at `on`.
    fn opens(&mut self, on: Rectangle) {
        let n = stop_at(&self.stops(), on.center());
        give_to(n, |operation| self.screen.operate(operation));
        self.tap(Named::Space);
    }
}

/// The first and the last eight of what the keys go through there.
fn ends(mut of: Vec<usize>) -> Vec<usize> {
    of.sort_unstable();
    if of.len() > 16 {
        of.drain(8..of.len() - 8);
    }
    of
}

/// Whatever has the ring in it as it closes: what is gone with it had been to
/// have the ring again, before what opened it (review 26, 1).
#[test]
fn escape_anywhere_in_what_a_key_opened_gives_the_ring_back() {
    for (state, opener) in &OPENED {
        let mut user = state.user();
        let shown = user.screen.all(opener);
        let on = *shown.last().unwrap_or_else(|| panic!("{opener}"));
        user.opens(on);
        user.settles();
        let reached = ends(user.walk().0);
        user = state.user();
        for n in reached {
            user.opens(on);
            user.settles();
            if !user.stops()[n].field {
                give_to(n, |operation| user.screen.operate(operation));
            }
            let from = user.on();
            user.tap(Named::Escape);
            user.settles();
            let ring = user.ring();
            let back = ring.is_some_and(|ring| ring.contains(on.center()));
            assert!(back, "{opener}: from {n} {from:?} to {ring:?}");
        }
    }
}

/// The ring that comes to a page or a dialog before it is all in is there once
/// it is (review 26, 7).
#[test]
fn what_comes_in_keeps_the_ring_that_comes_to_it_on_the_way() {
    for (state, opener) in OPENED.iter().chain(&COMING_IN) {
        for tabs in [1, 2, 4, 9] {
            let mut user = state.user();
            let shown = user.screen.all(opener);
            let on = *shown.last().unwrap_or_else(|| panic!("{opener}"));
            user.opens(on);
            for _ in 0..tabs {
                let at = user.screen.now + 16 * MS;
                user.screen.feed_in(&[keys::key(Named::Tab)], at);
            }
            let has_it = |user: &mut User| user.stops().iter().position(|stop| stop.focused);
            let (on, name) = (has_it(&mut user), user.on());
            assert!(on.is_some(), "{opener}, {tabs}");
            user.settles();
            assert_eq!(
                (has_it(&mut user), user.on()),
                (on, name),
                "{opener}, {tabs}"
            );
        }
    }
}

/// What is out of a zoomed timeline's view is no stop: the ring went to a note
/// or a technique there, where nothing showed (review 26, 2).
#[test]
fn the_keys_come_to_nothing_out_of_view_on_a_zoomed_timeline() {
    const LANES: &str = "Show analysis lanes";
    let whole = on_a_song(&[LANES, LANES, "Loop"]);
    let zoomed = on_a_song(&[LANES, LANES, "Loop", "Zoom in", "Zoom in", "Zoom in"]);
    let as_it_was: Vec<_> = whole.user().stops().iter().map(|stop| stop.drawn).collect();
    for key in [Named::Home, Named::End] {
        let mut user = zoomed.user();
        // The view's bar, long and flat, which the keys move it by.
        let bar = |stop: &Stop| stop.drawn.height <= 10.0 && stop.drawn.width > 200.0;
        let bar = user.stops().iter().position(bar).expect("its bar");
        give_to(bar, |operation| user.screen.operate(operation));
        user.tap(key);
        user.settles();
        let mut looked = 0;
        user.walk_and(|user, at| {
            let stop = user.stops()[at];
            if stop.field || as_it_was.contains(&stop.drawn) {
                return;
            }
            looked += 1;
            let ring = user.screen.painted(stop.drawn.expand(4.0), RING_COLOR);
            assert!(ring > 12, "{key:?}: {} {:?}", user.on(), stop.drawn);
        });
        assert!(looked > 3, "{key:?}: {looked}");
    }
}
