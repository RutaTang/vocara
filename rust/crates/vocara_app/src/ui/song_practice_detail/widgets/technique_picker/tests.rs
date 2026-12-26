//! The technique picker's tests: the picker half of `marker_dialogs_test.dart`
//! (what it says when the library cannot be read), and what it lets through,
//! shows and returns.

use iced::keyboard::{self, key::Named};
use iced::Point;
use vocara_model::util::dart_date_time::DateTime;

use super::*;

fn technique(id: &str, name: &str, aliases: &[&str], tags: &[&str]) -> Technique {
    let at = DateTime::utc_ymd(2026, 1, 1);
    Technique {
        aliases: aliases.iter().map(|s| s.to_string()).collect(),
        tags: tags.iter().map(|s| s.to_string()).collect(),
        ..Technique::new(id, name, at, at)
    }
}

fn library() -> Vec<Technique> {
    vec![
        technique("t1", "Twang", &["Edge"], &["Quality"]),
        technique("t2", "Mixed voice", &[], &["Register", "Belt"]),
        technique("t3", "Vocal fry", &["Creak"], &[]),
    ]
}

fn loaded(list: Option<Vec<Technique>>) -> TechniquePicker {
    let mut picker = TechniquePicker::new(DEFAULT_TITLE);
    picker.loaded(list);
    picker
}

/// What the picker shows, asked for `label`.
fn shows(picker: &TechniquePicker, label: &str) -> bool {
    let mut ui = iced_test::simulator(picker.view());
    confirm_dialog::testing::show(&mut ui);
    ui.find(label).is_ok()
}

// ------------------------------------------------ marker_dialogs_test

#[test]
fn a_library_that_could_not_be_read_is_not_called_empty() {
    let picker = loaded(None);
    assert!(shows(
        &picker,
        "Couldn\u{2019}t open the technique library. Try again in a moment."
    ));
    assert!(!shows(
        &picker,
        "No techniques yet. Add some in the technique library first."
    ));
}

// ------------------------------------------------------- the states

#[test]
fn it_spins_until_the_library_arrives_then_says_when_it_is_empty() {
    let mut picker = TechniquePicker::new("Add technique at 0:12");
    assert!(picker.is_loading());
    assert!(shows(&picker, "Add technique at 0:12"));
    assert!(!shows(
        &picker,
        "No techniques yet. Add some in the technique library first."
    ));
    picker.loaded(Some(Vec::new()));
    assert!(!picker.is_loading());
    assert!(shows(
        &picker,
        "No techniques yet. Add some in the technique library first."
    ));
    assert!(!shows(
        &picker,
        "Couldn\u{2019}t open the technique library. Try again in a moment."
    ));
}

// "No techniques yet. Add some in the technique library first." had no way
// there, where the app's other empty states offer their next step.
#[test]
fn an_empty_library_offers_a_button_to_the_library() {
    let mut picker = loaded(Some(Vec::new()));
    let messages: Vec<Message> = {
        let mut ui = iced_test::simulator(picker.view());
        confirm_dialog::testing::show(&mut ui);
        ui.click(OPEN_LIBRARY).expect("the button");
        ui.into_messages().collect()
    };
    assert_eq!(messages, vec![Message::OpenLibrary]);
    assert!(!picker.opens_library());
    assert_eq!(
        picker.update(Message::OpenLibrary),
        Some(None),
        "closed, nothing picked"
    );
    assert!(picker.opens_library());
    // Not while the page may not be left, nor once there is a library.
    let picker = loaded(Some(Vec::new())).library_button(false);
    assert!(shows(&picker, EMPTY_LIBRARY) && !shows(&picker, OPEN_LIBRARY));
    assert!(!shows(&loaded(Some(library())), OPEN_LIBRARY));
}

#[test]
fn each_technique_shows_its_name_and_its_tags() {
    let picker = loaded(Some(library()));
    assert!(shows(&picker, "Twang"));
    assert!(shows(&picker, "Quality"));
    assert!(shows(&picker, "Register · Belt"));
    assert!(shows(&picker, "Vocal fry"));
    // The search field, with its hint.
    let mut ui = iced_test::simulator(picker.view());
    confirm_dialog::testing::show(&mut ui);
    assert!(ui.find(picker.search_id()).is_ok());
}

// A long tag list was cut at its end ("Classical · EVT · Voice quality ·
// …"), then in the middle, mid-tag, its start and its end read as one
// list. A row shows the first three tags and how many more, as a library
// card does; the tooltip reads every tag. A list of three or fewer reads
// whole, with a tooltip only while cut.
#[test]
fn a_long_tag_list_shows_its_first_tags_and_how_many_more() {
    // The tip's fill is the card's: what tells it is its outline and text.
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in;
    let tags = [
        "Classical",
        "EVT",
        "Voice quality",
        "Supercalifragilistic tag name here",
        "Bright",
    ];
    let picker = loaded(Some(vec![
        technique("t1", "Twang", &[], &tags),
        technique("t2", "Belt", &[], &["EVT"]),
    ]));
    let at = |label: &str| {
        let mut ui = iced_test::simulator(picker.view());
        confirm_dialog::testing::show(&mut ui);
        ui.find(label).expect(label).bounds()
    };
    let long = at("Classical \u{b7} EVT \u{b7} Voice quality");
    let more = at("+2");
    assert!(
        close(more.x, long.x + long.width + TAG_COUNT_GAP) && more.y == long.y,
        "right after them: {long:?}, {more:?}"
    );
    let short = at("EVT");
    let size = iced::Size::new(1024.0, 768.0);
    assert!(tip_fades_in(size, long.center(), || picker.view()), "more");
    assert!(tip_fades_in(size, more.center(), || picker.view()), "more");
    assert!(
        !tip_fades_in(size, short.center(), || picker.view()),
        "whole"
    );
}

/// Within a pixel (a count's room is a whole number of them).
fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1.0
}

#[test]
fn tags_stand_in_their_order_whichever_way_they_read() {
    let tags = |tags: &[&str]| tags.iter().map(ToString::to_string).collect::<Vec<_>>();
    assert_eq!(in_order(&tags(&["Belting", "Twang"])), "Belting · Twang");
    assert_eq!(in_order(&tags(&["גרון"])), "גרון");
    // Two that read from the right were one line that does, its first tag
    // the last from the left.
    assert_eq!(
        in_order(&tags(&["גרון 2", "Twang", "נשימה"])),
        "\u{2068}גרון 2\u{2069} · Twang · \u{2068}נשימה\u{2069}"
    );
}

// Three long tags were cut in the middle, so the start of one and the end
// of another read as one tag ("Estill Voice Training · Contem…ech-level
// singing +19"). They are cut at their end, with how many more whole after
// them, on the narrowest row too: one already added, over a scrollbar.
#[test]
fn a_row_with_no_room_for_its_first_tags_cuts_them_at_their_end() {
    crate::ui::core::theme::font::install();
    let first = [
        "Estill Voice Training",
        "Contemporary commercial music",
        "Speech-level singing",
    ];
    let more: Vec<String> = (0..19).map(|i| format!("Tag {i}")).collect();
    let tags: Vec<&str> = first
        .into_iter()
        .chain(more.iter().map(String::as_str))
        .collect();
    let mut techniques = vec![technique("t0", "Belt", &[], &tags)];
    techniques.extend((1..30).map(|i| technique(&format!("t{i}"), "Twang", &[], &["EVT"])));
    for added in [false, true] {
        let mut picker = loaded(Some(techniques.clone()));
        if added {
            picker = picker.marked(["t0".to_string()]);
        }
        let mut ui = iced_test::simulator(picker.view());
        confirm_dialog::testing::show(&mut ui);
        let whole = first.join(" \u{b7} ");
        let line = ui.find(whole.as_str()).expect("the tags").bounds();
        let mut shown = String::new();
        let _ = ui.find(|c: iced_test::selector::Candidate<'_>| {
            if let iced_test::selector::Candidate::Text { content, .. } = &c {
                if content.starts_with("Estill") && content.contains('\u{2026}') {
                    shown = content.to_string();
                }
            }
            None::<iced_test::selector::Target>
        });
        let kept = shown.strip_suffix('\u{2026}').expect("cut at the end");
        assert!(
            whole.starts_with(kept) && kept.len() > first[0].len(),
            "{shown}"
        );
        let count = ui.find("+19").expect("the count").bounds();
        let width = line_width("+19", theme::type_scale::LABEL, font::REGULAR);
        assert!(close(count.width, width), "whole: {count:?}");
        assert!(count.x >= line.x + line.width, "{line:?}, {count:?}");
        let end = if added {
            ui.find(ADDED).expect("the row's end").bounds().x
        } else {
            (1024.0 + WIDTH) / 2.0
        };
        assert!(
            count.x + count.width < end,
            "{count:?} in the row, to {end}"
        );
    }
}

// --------------------------------------------------------- the search

fn names(picker: &TechniquePicker) -> Vec<&str> {
    picker.filtered().iter().map(|t| t.name.as_str()).collect()
}

#[test]
fn the_search_matches_names_aliases_and_tags_in_any_case() {
    let mut picker = loaded(Some(library()));
    assert_eq!(names(&picker), ["Mixed voice", "Twang", "Vocal fry"]);
    for (query, expected) in [
        ("tw", vec!["Twang"]),
        ("  MIXED ", vec!["Mixed voice"]),
        ("edge", vec!["Twang"]),
        ("creak", vec!["Vocal fry"]),
        ("belt", vec!["Mixed voice"]),
        ("o", vec!["Mixed voice", "Vocal fry"]),
        ("   ", vec!["Mixed voice", "Twang", "Vocal fry"]),
        ("zzz", vec![]),
    ] {
        picker.update(Message::Query(query.into()));
        assert_eq!(names(&picker), expected, "{query:?}");
    }
    // Whatever the accents and the width, as in the technique library.
    let mut picker = loaded(Some(vec![
        technique("1", "\u{c9}mission claire", &["Voix \u{e9}tir\u{e9}e"], &[]),
        technique("2", "Belt", &[], &["D\u{e9}tente"]),
    ]));
    for (query, expected) in [
        ("emis", "\u{c9}mission claire"),
        ("etiree", "\u{c9}mission claire"),
        ("detente", "Belt"),
        ("\u{ff22}\u{ff25}\u{ff2c}\u{ff34}", "Belt"),
    ] {
        picker.update(Message::Query(query.into()));
        assert_eq!(names(&picker), [expected], "{query:?}");
    }
    // Nothing through: said so.
    picker.update(Message::Query("zzz".into()));
    assert!(shows(&picker, "No techniques match."));
    assert!(!shows(&picker, "Twang"));
}

// The list came in the library's order, the technique changed last
// first: it read as no order at all where one looks for a name, and moved
// a technique each time it was edited. It reads by name, whatever its case
// and accents, its numbers by their value (`NameOrder`): by lower case
// alone, "Émission" came after "Vocal fry", and "Drill 10" before "Drill 2".
#[test]
fn the_list_reads_by_name() {
    let picker = loaded(Some(vec![
        technique("t1", "twang", &[], &[]),
        technique("t2", "Belt", &[], &[]),
        technique("t3", "Vocal fry", &[], &[]),
        technique("t4", "cry", &[], &[]),
        technique("t5", "Drill 10", &[], &[]),
        technique("t6", "Émission", &[], &[]),
        technique("t7", "Drill 2", &[], &[]),
        // One name twice: by their ids.
        technique("t8", "cry", &[], &[]),
    ]));
    assert_eq!(
        names(&picker),
        [
            "Belt",
            "cry",
            "cry",
            "Drill 2",
            "Drill 10",
            "Émission",
            "twang",
            "Vocal fry"
        ]
    );
    let ids: Vec<&str> = picker.filtered().iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids[1..3], ["t4", "t8"]);
    // The first row is the one Return picks.
    assert_eq!(picker.highlighted().map(|t| t.id.as_str()), Some("t2"));
}

#[test]
fn typing_goes_through_the_search_field() {
    let picker = loaded(Some(library()));
    let mut ui = iced_test::simulator(picker.view());
    confirm_dialog::testing::show(&mut ui);
    ui.click(picker.search_id()).expect("the search field");
    let _ = ui.typewrite("fr");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![Message::Query("f".into()), Message::Query("fr".into())]
    );
}

#[test]
fn the_search_field_is_a_design_field_under_the_title() {
    // The title and the field inside the card's 20 px padding; the field
    // 28 px tall (12 px text on a 16 px line, 6 above and below) and as
    // wide as the card's content, under the title (an 18 px line) and 12.
    let picker = loaded(Some(library()));
    let mut ui = iced_test::simulator(picker.view());
    confirm_dialog::testing::show(&mut ui);
    let title = ui.find(DEFAULT_TITLE).expect("the title").bounds();
    let field = ui
        .find(picker.search_id())
        .expect("the search field")
        .bounds();
    let card_left = (1024.0 - WIDTH) / 2.0;
    assert_eq!(title.x, card_left + 20.0, "{title:?}");
    assert_eq!(field.x, title.x, "{field:?}");
    assert_eq!(field.width, WIDTH - 2.0 * 20.0, "{field:?}");
    assert_eq!(field.height, theme::FIELD_HEIGHT, "{field:?}");
    assert_eq!(field.y, title.y + 18.0 + 12.0, "{field:?}");
    // Its text starts past the search glyph (9 px in, 14 px wide).
    assert_eq!(SEARCH_TEXT_INSET, 9.0 + 14.0 + 7.0);
}

// ------------------------------------------------------ the outcomes

#[test]
fn a_tap_picks_the_technique() {
    let mut picker = loaded(Some(library()));
    picker.update(Message::Query("mix".into()));
    let messages: Vec<Message> = {
        let mut ui = iced_test::simulator(picker.view());
        confirm_dialog::testing::show(&mut ui);
        ui.click("Mixed voice").expect("the row");
        ui.into_messages().collect()
    };
    assert_eq!(messages, vec![Message::Pick("t2".into())]);
    let picked = picker.update(messages[0].clone());
    assert_eq!(picked, Some(Some(library()[1].clone())));
    // A technique the list no longer holds keeps the picker open.
    assert_eq!(picker.update(Message::Pick("gone".into())), None);
}

#[test]
fn escape_and_the_barrier_cancel_it() {
    let mut picker = loaded(Some(library()));
    let messages: Vec<Message> = {
        let mut ui = iced_test::simulator(picker.view());
        confirm_dialog::testing::show(&mut ui);
        let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
        // Below the title-bar band, whose clicks are the window's.
        ui.point_at(Point::new(5.0, 100.0));
        let _ = ui.simulate(iced_test::simulator::click());
        // A tap on the card is not a barrier tap.
        ui.click("Add technique at playhead").expect("the title");
        ui.into_messages().collect()
    };
    assert_eq!(messages, vec![Message::Cancel, Message::Cancel]);
    assert_eq!(picker.update(Message::Cancel), Some(None));
}

/// Like every dialog it takes no click where the click that opened it came
/// down while it settles, so that click's second press neither picks nor
/// cancels.
#[test]
fn it_takes_no_click_while_it_settles() {
    use crate::ui::core::widgets::confirm_dialog::{settle, testing};
    use iced::time::Instant;
    use iced::window::RedrawRequest;
    let frame = |at| iced::Event::Window(iced::window::Event::RedrawRequested(at));
    let t0 = Instant::now();
    let settle = settle();
    let picker = loaded(Some(library()));
    let row = iced_test::simulator(picker.view())
        .find("Mixed voice")
        .expect("the row")
        .bounds()
        .center();
    // It asks for the frames that put it on screen, the frame at which it
    // settles and the one after, and for none once it has.
    let next = std::time::Duration::from_millis(16);
    testing::opened_by_a_click(row, t0);
    let mut frames = testing::first_frames(t0).to_vec();
    frames.extend([t0 + settle, t0 + settle + next]);
    assert_eq!(
        testing::frames_ask(picker.view(), &frames),
        [
            RedrawRequest::NextFrame,
            RedrawRequest::NextFrame,
            RedrawRequest::NextFrame,
            RedrawRequest::At(t0 + settle),
            RedrawRequest::NextFrame,
            RedrawRequest::Wait,
        ]
    );
    // Below the title-bar band, the barrier.
    for at in [row, Point::new(5.0, 100.0)] {
        testing::opened_by_a_click(at, t0);
        let mut ui = iced_test::simulator(picker.view());
        ui.point_at(at);
        let _ = ui.simulate(testing::shown(t0));
        let _ = ui.simulate(iced_test::simulator::click());
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), [], "{at:?}");
    }
    testing::opened_by_a_click(row, t0);
    let settled: Vec<Message> = {
        let mut ui = iced_test::simulator(picker.view());
        let _ = ui.simulate(testing::shown(t0));
        let _ = ui.simulate([frame(t0 + settle), frame(t0 + settle + next)]);
        ui.click("Mixed voice").expect("the row");
        ui.into_messages().collect()
    };
    assert_eq!(settled, [Message::Pick("t2".into())]);
}

/// A click in the title-bar band over the picker moves the window, and it
/// took the keyboard from the search: what was typed next went nowhere.
#[test]
fn a_press_in_the_title_bar_band_leaves_its_search_the_keyboard() {
    use crate::ui::core::widgets::confirm_dialog::testing;
    use iced::mouse::{Button, Cursor, Event as Mouse};
    use iced::Event;
    let picker = loaded(Some(library()));
    let typed =
        iced_test::simulator::press_key(keyboard::Key::Character("X".into()), Some("X".into()));
    let messages = testing::opened_with(
        picker.view(),
        picker.focus(),
        &[
            (
                Cursor::Available(Point::new(300.0, 5.0)),
                vec![
                    Event::Mouse(Mouse::ButtonPressed(Button::Left)),
                    Event::Mouse(Mouse::ButtonReleased(Button::Left)),
                ],
            ),
            (Cursor::Unavailable, vec![typed]),
        ],
    );
    assert_eq!(messages, [Message::Query("X".into())]);
}

// ----------------------------------------------------- the keyboard

/// The keys a view reports, fed back into `picker` in turn: what the picker
/// closed with, if it did.
fn keys(picker: &mut TechniquePicker, keys: &[Named]) -> Option<Option<Technique>> {
    let messages: Vec<Message> = {
        let mut ui = iced_test::simulator(picker.view());
        confirm_dialog::testing::show(&mut ui);
        ui.click(picker.search_id()).expect("the search field");
        for key in keys {
            let _ = ui.tap_key(keyboard::Key::Named(*key));
        }
        ui.into_messages().collect()
    };
    let mut closed = None;
    for message in messages {
        if let Some(outcome) = picker.update(message) {
            closed = Some(outcome);
        }
    }
    closed
}

/// Return picks the highlighted row: the first match while the search
/// changes ("edge" matches Twang's alias), so a search with one match is
/// picked with Return alone.
#[test]
fn return_picks_the_first_match() {
    let mut picker = loaded(Some(library()));
    picker.update(Message::Query("edge".into()));
    assert_eq!(
        keys(&mut picker, &[Named::Enter]),
        Some(Some(library()[0].clone()))
    );
    // With no match, Return picks nothing and the picker stays.
    let mut picker = loaded(Some(library()));
    picker.update(Message::Query("zzz".into()));
    assert_eq!(keys(&mut picker, &[Named::Enter]), None);
}

/// Down and Up move the highlight a row (not past the ends); the search
/// field's caret stays where the typing is; a new search highlights its
/// first match again.
#[test]
fn up_and_down_move_the_highlight_and_return_picks_it() {
    // By name: Mixed voice, Twang, Vocal fry.
    let mut picker = loaded(Some(library()));
    assert_eq!(picker.highlighted().map(|t| t.id.as_str()), Some("t2"));
    assert_eq!(
        keys(
            &mut picker,
            &[
                Named::ArrowDown,
                Named::ArrowDown,
                Named::ArrowDown,
                Named::Enter
            ]
        ),
        Some(Some(library()[2].clone())),
        "held at the last row"
    );
    let mut picker = loaded(Some(library()));
    assert_eq!(
        keys(
            &mut picker,
            &[
                Named::ArrowDown,
                Named::ArrowDown,
                Named::ArrowUp,
                Named::Enter
            ]
        ),
        Some(Some(library()[0].clone()))
    );
    let mut picker = loaded(Some(library()));
    picker.update(Message::Next);
    picker.update(Message::Query("v".into()));
    assert_eq!(picker.highlighted().map(|t| t.id.as_str()), Some("t2"));
    // The arrows are the list's, not the field's: they send no edit, and
    // the caret stays at the end of the search, where typing goes on.
    let messages: Vec<Message> = {
        let mut ui = iced_test::simulator(picker.view());
        confirm_dialog::testing::show(&mut ui);
        ui.click(picker.search_id()).expect("the search field");
        let _ = ui.tap_key(keyboard::Key::Named(Named::End));
        let _ = ui.tap_key(keyboard::Key::Named(Named::ArrowUp));
        let _ = ui.typewrite("o");
        ui.into_messages().collect()
    };
    assert_eq!(
        messages,
        vec![Message::Previous, Message::Query("vo".into())]
    );
}

/// The card keeps its place while the list filters: the search field stays
/// where it was as the list shrinks, rather than the card re-centring.
#[test]
fn the_card_keeps_its_place_as_the_list_filters() {
    let field_at = |picker: &TechniquePicker| {
        let mut ui = iced_test::simulator(picker.view());
        confirm_dialog::testing::show(&mut ui);
        ui.find(picker.search_id())
            .expect("the search field")
            .bounds()
    };
    let mut picker = loaded(Some(library()));
    let all = field_at(&picker);
    picker.update(Message::Query("fry".into()));
    assert_eq!(field_at(&picker), all, "one match");
    picker.update(Message::Query("zzz".into()));
    assert_eq!(field_at(&picker), all, "no match");
    // A full list's card sits where a centred card would.
    let many: Vec<Technique> = (0..30)
        .map(|i| technique(&format!("t{i}"), &format!("Technique {i}"), &[], &[]))
        .collect();
    let full = loaded(Some(many));
    let field = field_at(&full);
    assert_eq!(field.y, all.y);
    let card_top = field.y - 18.0 - 12.0 - 20.0;
    let card_bottom = card_top + CARD_MAX_HEIGHT;
    assert!(
        ((card_top + card_bottom) / 2.0 - 768.0 / 2.0).abs() < 1.0,
        "{card_top} {card_bottom}"
    );
}

/// Up and Down past the list's edge scroll it so the highlighted row shows
/// whole: a long library scrolled out from under the highlight before.
#[test]
fn the_list_follows_the_highlight_past_its_edge() {
    // 20 rows of 28 px (no tags) in a 360 px list: 572 px of content.
    let rows = vec![28.0; 20];
    // In view: nothing to do.
    assert_eq!(reveal(&rows, 3, 0.0, 360.0), None);
    // Row 12 (top 342, bottom 370) runs past the bottom: scrolled so its
    // bottom meets the list's.
    assert_eq!(reveal(&rows, 12, 0.0, 360.0), Some(10.0));
    // The last row shows the padding under it too.
    assert_eq!(reveal(&rows, 19, 0.0, 360.0), Some(212.0));
    // Back up above the offset: scrolled to its top, the first to 0.
    assert_eq!(reveal(&rows, 5, 200.0, 360.0), Some(146.0));
    assert_eq!(reveal(&rows, 0, 200.0, 360.0), Some(0.0));
    // A list that fits never scrolls.
    assert_eq!(reveal(&rows[..5], 4, 0.0, 360.0), None);
}

#[test]
fn down_past_the_lists_bottom_asks_for_a_scroll_and_a_search_for_the_top() {
    let many: Vec<Technique> = (0..20)
        .map(|i| {
            let at = DateTime::utc_ymd(2026, 1, 1);
            Technique::new(format!("t{i}"), format!("Technique {i:02}"), at, at)
        })
        .collect();
    let mut picker = loaded(Some(many));
    for _ in 0..12 {
        let _ = picker.update(Message::Next);
    }
    assert!(
        picker.reveal.is_some(),
        "row 12 runs past the list's bottom"
    );
    let _: Task<()> = picker.take_reveal();
    assert!(picker.reveal.is_none(), "taken once");
    let _ = picker.update(Message::Query("Technique".into()));
    assert_eq!(picker.reveal, Some(0.0), "a new search starts at the top");
}

// The row under the pointer lit up beside the one Return picks, in the same
// shade: two rows read as chosen. There is one highlight, and the pointer
// moves it, as Up and Down do.
#[test]
fn the_pointer_moves_the_highlight() {
    use crate::ui::core::widgets::animated::testing::near;
    // Each event with the pointer over `name`'s row, and what comes of it.
    let over = |picker: &mut TechniquePicker, name: &str, events: &[Event]| {
        let messages: Vec<Message> = {
            let mut ui = iced_test::simulator(picker.view());
            confirm_dialog::testing::show(&mut ui);
            let row = ui.find(name).expect("the row").bounds().center();
            ui.point_at(row);
            let _ = ui.simulate(events.iter().cloned());
            ui.into_messages().collect()
        };
        for message in messages {
            assert_eq!(picker.update(message), None);
        }
        picker.highlighted().expect("one").name.clone()
    };
    let moved = Event::Mouse(mouse::Event::CursorMoved {
        position: Point::ORIGIN,
    });
    let frame = Event::Window(window::Event::RedrawRequested(iced::time::Instant::now()));

    // By name: Mixed voice, Twang, Vocal fry. The pointer comes to a row.
    let mut picker = loaded(Some(library()));
    let moves = std::slice::from_ref(&moved);
    assert_eq!(over(&mut picker, "Vocal fry", moves), "Vocal fry");
    for name in ["Mixed voice", "Twang", "Vocal fry"] {
        let lit = near(row_fill(&picker, name), Studio::HOVER);
        assert_eq!(lit, name == "Vocal fry", "{name}");
    }
    // The keys go on from there, whatever row the pointer rests on.
    let _ = picker.update(Message::Previous);
    let rests = std::slice::from_ref(&frame);
    assert_eq!(over(&mut picker, "Vocal fry", rests), "Twang");

    // Over a row already added, it stays where it was.
    let mut picker = TechniquePicker::new(DEFAULT_TITLE).marked(["t3".to_string()]);
    picker.loaded(Some(library()));
    assert_eq!(over(&mut picker, "Vocal fry", moves), "Mixed voice");
}

#[test]
fn the_row_under_the_pointer_is_found_where_the_list_is_scrolled_to() {
    let rows = [28.0, 42.0, 28.0];
    for (y, row) in [
        (0.0, None),
        (5.9, None),
        (6.0, Some(0)),
        (33.9, Some(0)),
        (34.0, Some(1)),
        (75.9, Some(1)),
        (76.0, Some(2)),
        (103.9, Some(2)),
        (104.0, None),
    ] {
        assert_eq!(row_at(&rows, y), row, "{y}");
    }
}

// The wheel turned over a long library, the pointer at rest: the highlight
// is the row it came to lie on, as drawn.
#[test]
fn a_scrolled_list_highlights_the_row_that_came_under_the_pointer() {
    use crate::ui::core::widgets::animated::testing::{near, Frames, MS};
    use iced::time::Instant;
    let many: Vec<Technique> = (0..30)
        .map(|i| technique(&format!("t{i}"), &format!("Technique {i:02}"), &[], &[]))
        .collect();
    let mut picker = loaded(Some(many));
    let mut window = Frames::new(iced::Size::new(1024.0, 768.0));
    let mut now = Instant::now();
    // A second of frames, `events` between the first two.
    let mut run = |picker: &mut TechniquePicker, window: &mut Frames, events: &[Event]| {
        let mut events = events.to_vec();
        for _ in 0..60 {
            now += MS * 16;
            let (messages, rest) = window.pass(picker.view(), &events, now);
            events = rest;
            for message in messages {
                assert_eq!(picker.update(message), None);
            }
        }
        window.record(picker.view(), now);
        window.shoot();
    };
    run(&mut picker, &mut window, &[]);
    // In the rows' left padding, clear of their icons.
    let at = Point::new((1024.0 - WIDTH) / 2.0 + LIST_PADDING + 4.0, 420.0);
    window.point_at(at);
    let moved = Event::Mouse(mouse::Event::CursorMoved { position: at });
    run(&mut picker, &mut window, &[moved]);
    let before = picker.highlight;
    assert!(near(window.pixel(at), Studio::HOVER), "row {before}");
    let wheel = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -200.0 },
    });
    run(&mut picker, &mut window, &[wheel]);
    assert!(picker.list_offset > 100.0, "{}", picker.list_offset);
    assert!(picker.highlight > before + 3, "{}", picker.highlight);
    assert!(
        near(window.pixel(at), Studio::HOVER),
        "{}",
        picker.highlight
    );
    // The list the keys scroll leaves the highlight to them.
    let there = picker.highlight;
    let _ = picker.update(Message::Next);
    let _ = picker.update(Message::Scrolled(picker.list_offset + 60.0));
    run(&mut picker, &mut window, &[]);
    assert_eq!(picker.highlight, there + 1);
    // And one row is lit, not the one under the pointer beside it.
    assert!(!near(window.pixel(at), Studio::HOVER));
}

// A list scrolled down, then a search with fewer matches than fill it: the
// list is at its top again, which iced does not report of one that fits, so
// the rows were looked for where the longer list had been scrolled to. The
// pointer lit none of them, or one further down, which Return picked.
#[test]
fn the_pointer_finds_its_row_in_a_short_search_after_the_list_was_scrolled() {
    use crate::ui::core::widgets::animated::testing::{move_to, near, Frames, MS};
    use iced::advanced::widget::operation::scrollable::scroll_to;
    use iced::time::Instant;
    let mut many: Vec<Technique> = (0..30)
        .map(|i| technique(&format!("t{i}"), &format!("Technique {i:02}"), &[], &[]))
        .collect();
    for name in ["A", "B", "C"] {
        many.push(technique(name, &format!("Vibrato {name}"), &[], &[]));
    }
    let mut picker = loaded(Some(many));
    let mut window = Frames::new(iced::Size::new(1024.0, 768.0));
    let mut now = Instant::now();
    // A second of frames, `events` between the first two.
    let mut run = |picker: &mut TechniquePicker, window: &mut Frames, events: &[Event]| {
        let mut events = events.to_vec();
        for _ in 0..60 {
            now += MS * 16;
            let (messages, rest) = window.pass(picker.view(), &events, now);
            events = rest;
            for message in messages {
                assert_eq!(picker.update(message), None);
            }
        }
        window.record(picker.view(), now);
        window.shoot();
    };
    run(&mut picker, &mut window, &[]);
    let over_the_list = Point::new((1024.0 - WIDTH) / 2.0 + LIST_PADDING + 4.0, 420.0);
    window.point_at(over_the_list);
    let wheel = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -200.0 },
    });
    run(&mut picker, &mut window, &[move_to(over_the_list), wheel]);
    assert!(picker.list_offset > 100.0, "{}", picker.list_offset);

    // Typed, and the scroll it asks for run, as the runtime does.
    assert_eq!(picker.update(Message::Query("vibrato".into())), None);
    assert_eq!(names(&picker), ["Vibrato A", "Vibrato B", "Vibrato C"]);
    let y = picker.reveal.take();
    let top = AbsoluteOffset { x: None, y };
    window.operate(
        picker.view(),
        &mut scroll_to::<()>(picker.list.clone(), top),
    );
    run(&mut picker, &mut window, &[]);
    let second = {
        let mut ui = iced_test::simulator(picker.view());
        confirm_dialog::testing::show(&mut ui);
        ui.find("Vibrato B").expect("the second match").bounds()
    };
    let at = Point::new(over_the_list.x, second.center_y());
    window.point_at(at);
    run(&mut picker, &mut window, &[move_to(at)]);
    assert_eq!(picker.highlight, 1, "offset {}", picker.list_offset);
    assert!(near(window.pixel(at), Studio::HOVER), "it is not lit");
}

// ------------------------------------------------- already added

// Picked twice at the same time, a technique stacked two identical
// markers. One already marked where this one lands shows a check and
// "Added", takes no tap and is not picked; the keyboard passes it over.
#[test]
fn a_technique_already_marked_here_shows_as_added_and_is_not_picked() {
    // Mixed voice, the first row (the list reads by name).
    let mut picker = TechniquePicker::new(DEFAULT_TITLE).marked(["t2".to_string()]);
    picker.loaded(Some(library()));
    let mut ui = iced_test::simulator(picker.view());
    // On screen first: it takes no press before it is drawn.
    confirm_dialog::testing::show(&mut ui);
    // Mixed voice's row is the added one: the only row with the label.
    let mixed = ui.find("Mixed voice").expect("Mixed voice").bounds();
    let added = ui.find(ADDED).expect("the label").bounds();
    assert!(
        (mixed.y..mixed.y + 34.0).contains(&added.center_y()),
        "{mixed:?} {added:?}"
    );
    ui.click("Mixed voice").expect("the row");
    ui.click("Twang").expect("the row");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        [Message::Pick("t1".into())],
        "Mixed voice takes no tap"
    );
    assert_eq!(
        picker.update(Message::Pick("t2".into())),
        None,
        "still open"
    );

    // The highlight starts past it and Up does not go back to it.
    assert_eq!(picker.highlighted().map(|t| t.id.as_str()), Some("t1"));
    let _ = picker.update(Message::Previous);
    assert_eq!(picker.highlighted().map(|t| t.id.as_str()), Some("t1"));
    let _ = picker.update(Message::Next);
    assert_eq!(picker.highlighted().map(|t| t.id.as_str()), Some("t3"));
    // A search that finds only it: nothing to pick with Return.
    let _ = picker.update(Message::Query("mixed".into()));
    assert_eq!(picker.highlighted(), None);
    assert_eq!(keys(&mut picker, &[Named::Enter]), None);
    // Unmarked, it is a row like the others.
    let picker = loaded(Some(library()));
    assert!(!shows(&picker, ADDED));
    assert_eq!(picker.highlighted().map(|t| t.id.as_str()), Some("t2"));
}

/// What `picker` draws at the left of `name`'s row (in its padding, clear of
/// the icon), once it is on screen.
fn row_fill(picker: &TechniquePicker, name: &str) -> iced::Color {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use iced::time::Instant;
    let mut ui = iced_test::simulator(picker.view());
    confirm_dialog::testing::show(&mut ui);
    let label = ui.find(name).expect("the row").bounds();
    let mut window = Frames::new(iced::Size::new(1024.0, 768.0));
    let t0 = Instant::now();
    for i in 0..60 {
        if !window.frame(picker.view(), &[], t0 + MS * (16 * i)) {
            break;
        }
    }
    // The row's 10 px padding, then its 14 px icon and a 10 px gap.
    window.pixel(Point::new(label.x - 30.0, label.center_y()))
}

// Every match added: Return picks nothing, and the one row still stood
// highlighted as if it would.
#[test]
fn a_row_that_cannot_be_picked_is_never_drawn_highlighted() {
    use crate::ui::core::widgets::animated::testing::near;
    let mut picker = loaded(Some(library()));
    let _ = picker.update(Message::Query("twang".into()));
    assert!(
        near(row_fill(&picker, "Twang"), Studio::HOVER),
        "a row Return picks is highlighted"
    );

    let mut picker = TechniquePicker::new(DEFAULT_TITLE).marked(["t1".to_string()]);
    picker.loaded(Some(library()));
    let _ = picker.update(Message::Query("twang".into()));
    assert_eq!(picker.highlighted(), None);
    let fill = row_fill(&picker, "Twang");
    assert!(!near(fill, Studio::HOVER), "{fill:?}");
}
