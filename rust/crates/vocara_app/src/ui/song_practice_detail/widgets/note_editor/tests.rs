//! The note editor's tests: the note-editor half of
//! `marker_dialogs_test.dart` (a note with no text cannot be added or
//! saved; a drag too short for a range is titled as the point it is saved
//! as), and what the editor shows and returns.

use std::sync::Arc;

use iced::keyboard::{self, key::Named};
use iced_test::Simulator;
use vocara_model::util::dart_date_time::DateTime;

use super::*;
use crate::ui::core::widgets::last_press;

/// The detail view model's `normalizeMarkerRange` (with its 120 ms
/// `kMinMarkerRangeMs`), which the screen passes in.
fn normalize(start_ms: i64, end_ms: Option<i64>) -> (i64, Option<i64>) {
    let Some(end_ms) = end_ms else {
        return (start_ms.max(0), None);
    };
    let s = start_ms.min(end_ms).max(0);
    let e = start_ms.max(end_ms);
    if e - s < 120 {
        return (s, None);
    }
    (s, Some(e))
}

fn note(position_ms: i64, end_ms: Option<i64>, content: &str) -> PracticeNote {
    PracticeNote {
        id: "n".into(),
        position_ms,
        end_ms,
        content: content.into(),
        created_at: DateTime::utc_ymd(2026, 1, 1),
        updated_at: DateTime::utc_ymd(2026, 1, 1),
    }
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

/// `enterText`: the field's whole text at once.
fn enter_text(editor: &mut NoteEditor, text: &str) {
    assert_eq!(
        editor.update(Message::Edit(text_editor::Action::SelectAll)),
        Step::Stay
    );
    assert_eq!(
        editor.update(Message::Edit(text_editor::Action::Edit(
            text_editor::Edit::Paste(Arc::new(text.to_string()))
        ))),
        Step::Stay
    );
}

/// Drives the editor's view once, on screen (a dialog takes no press
/// before), and feeds what it reported back.
fn drive(editor: &mut NoteEditor, steps: impl FnOnce(&mut Simulator<'_, Message>)) -> Vec<Step> {
    drive_from(editor, |ui| {
        confirm_dialog::testing::show(ui);
        steps(ui);
    })
}

/// [`drive`], from its first frame: the frames are the steps' own.
fn drive_from(
    editor: &mut NoteEditor,
    steps: impl FnOnce(&mut Simulator<'_, Message>),
) -> Vec<Step> {
    let messages: Vec<Message> = {
        let mut ui = iced_test::simulator(editor.view());
        steps(&mut ui);
        ui.into_messages().collect()
    };
    messages.into_iter().map(|m| editor.update(m)).collect()
}

// ------------------------------------------------- marker_dialogs_test.dart

#[test]
fn a_note_with_no_text_cannot_be_added_or_saved() {
    // Empty, "Save" closed as if it had saved, the note keeping its old text.
    let existing = note(0, None, "breath");
    let mut editor = NoteEditor::new(Some(&existing), Duration::ZERO, None, normalize);
    assert_eq!(editor.text(), "breath");
    enter_text(&mut editor, "   ");
    assert!(!editor.can_save());
    let steps = drive(&mut editor, |ui| {
        ui.click("Save").expect("the save button");
    });
    assert!(steps.is_empty(), "the dialog stays open: {steps:?}");
    assert!(iced_test::simulator(editor.view()).find("Save").is_ok());

    enter_text(&mut editor, "sharp");
    let steps = drive(&mut editor, |ui| {
        ui.click("Save").expect("the save button");
    });
    assert_eq!(steps, vec![Step::Save("sharp".into())]);
}

#[test]
fn a_drag_too_short_for_a_range_is_titled_as_the_point_it_is_saved_as() {
    let editor = NoteEditor::new(None, ms(12_000), Some(ms(12_050)), normalize);
    assert_eq!(editor.title(), "Note at 0:12");
    assert!(iced_test::simulator(editor.view())
        .find("Note at 0:12")
        .is_ok());
}

// ------------------------------------------------------------------ the rest

#[test]
fn a_range_is_titled_by_its_span_earlier_edge_first() {
    let forward = NoteEditor::new(None, ms(12_000), Some(ms(20_000)), normalize);
    assert_eq!(forward.title(), "Note across 0:12 \u{2013} 0:20");
    // A drag drawn right to left.
    let backward = NoteEditor::new(None, ms(20_000), Some(ms(12_000)), normalize);
    assert_eq!(backward.title(), "Note across 0:12 \u{2013} 0:20");
}

#[test]
fn a_time_off_the_whole_second_is_titled_to_the_tenth() {
    // To the second alone, a note at 23.96 s read "Note at 0:23".
    let end_breath = note(23_960, None, "End breath");
    let editor = NoteEditor::new(Some(&end_breath), ms(0), None, normalize);
    assert_eq!(editor.title(), "Note at 0:23.9");
    // On the whole second, as its card in the Notes tab reads it, another
    // note in its second or not.
    let whole = note(23_000, None, "Sharp ending");
    let editor = NoteEditor::new(Some(&whole), ms(0), None, normalize);
    assert_eq!(editor.title(), "Note at 0:23");
    let range = NoteEditor::new(None, ms(12_000), Some(ms(20_450)), normalize);
    assert_eq!(range.title(), "Note across 0:12.0 \u{2013} 0:20.4");
}

#[test]
fn an_existing_note_is_titled_by_its_own_range() {
    let existing = note(65_000, Some(70_000), "flat");
    let editor = NoteEditor::new(Some(&existing), ms(3_000), None, normalize);
    assert_eq!(editor.title(), "Note across 1:05 \u{2013} 1:10");
    let point = note(65_000, None, "flat");
    let editor = NoteEditor::new(Some(&point), ms(3_000), Some(ms(9_000)), normalize);
    assert_eq!(editor.title(), "Note at 1:05");
}

#[test]
fn a_new_note_is_added_and_an_existing_one_saved_or_deleted() {
    let mut adding = NoteEditor::new(None, ms(1_000), None, normalize);
    assert!(!adding.editing());
    let mut ui = iced_test::simulator(adding.view());
    assert!(ui.find("Add").is_ok());
    assert!(ui.find("Save").is_err());
    assert!(ui.find("Delete").is_err(), "nothing to delete yet");
    drop(ui);
    enter_text(&mut adding, "  breath runs out \n");
    let steps = drive(&mut adding, |ui| {
        ui.click("Add").expect("the add button");
    });
    assert_eq!(steps, vec![Step::Save("breath runs out".into())]);

    let existing = note(0, None, "breath");
    let mut editing = NoteEditor::new(Some(&existing), Duration::ZERO, None, normalize);
    let steps = drive(&mut editing, |ui| {
        ui.click("Delete").expect("the delete button");
    });
    assert_eq!(steps, vec![Step::Delete]);
}

#[test]
fn cancel_escape_and_the_barrier_close_it_with_nothing() {
    let existing = note(0, None, "breath");
    let mut editor = NoteEditor::new(Some(&existing), Duration::ZERO, None, normalize);
    let steps = drive(&mut editor, |ui| {
        ui.click("Cancel").expect("the cancel button");
        let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
        // Below the title-bar band, whose clicks are the window's.
        ui.point_at(iced::Point::new(5.0, 100.0));
        let _ = ui.simulate(iced_test::simulator::click());
    });
    assert_eq!(steps, vec![Step::Closed; 3]);
}

/// A click on the barrier, below the title-bar band.
fn click_barrier(ui: &mut Simulator<'_, Message>) {
    ui.point_at(iced::Point::new(5.0, 100.0));
    let _ = ui.simulate(iced_test::simulator::click());
}

/// It comes up where the click that opened it was (a note on the
/// timeline): like every dialog it takes no click there while it settles,
/// so that click's second press neither cancels nor saves it.
#[test]
fn it_takes_no_click_while_it_settles() {
    use confirm_dialog::testing::{first_frames, frames_ask, opened_by_a_click, shown};
    use iced::time::Instant;
    use iced::window::RedrawRequest;
    let settle = confirm_dialog::settle();
    let next = std::time::Duration::from_millis(16);
    let frame = |at| iced::Event::Window(iced::window::Event::RedrawRequested(at));
    let t0 = Instant::now();
    let existing = note(0, None, "breath");
    let mut editor = NoteEditor::new(Some(&existing), Duration::ZERO, None, normalize);
    let [cancel, save, delete] = {
        let mut ui = iced_test::simulator(editor.view());
        ["Cancel", "Save", "Delete"].map(|label| ui.find(label).expect(label).bounds().center())
    };
    // It asks for the frames that put it on screen, the frame at which it
    // settles and the one after, and then for the one at which a run of
    // clicks from the first is over, which its Delete waits out.
    opened_by_a_click(save, t0);
    let mut frames = first_frames(t0).to_vec();
    frames.extend([t0 + settle, t0 + settle + next]);
    assert_eq!(
        frames_ask(editor.view(), &frames),
        [
            RedrawRequest::NextFrame,
            RedrawRequest::NextFrame,
            RedrawRequest::NextFrame,
            RedrawRequest::At(t0 + settle),
            RedrawRequest::NextFrame,
            RedrawRequest::At(t0 + last_press::RUN_PAUSE),
        ]
    );
    // Below the title-bar band, the barrier.
    for at in [cancel, save, delete, iced::Point::new(5.0, 100.0)] {
        opened_by_a_click(at, t0);
        let steps = drive_from(&mut editor, |ui| {
            ui.point_at(at);
            let _ = ui.simulate(shown(t0));
            let _ = ui.simulate(iced_test::simulator::click());
        });
        assert_eq!(steps, [], "{at:?}");
    }
    opened_by_a_click(cancel, t0);
    let steps = drive_from(&mut editor, |ui| {
        let _ = ui.simulate(shown(t0));
        let _ = ui.simulate([frame(t0 + settle), frame(t0 + settle + next)]);
        ui.click("Cancel").expect("the cancel button");
    });
    assert_eq!(steps, [Step::Closed]);
}

/// Clicks on a note one after another, where the editor the first opened has
/// its Delete, do not ask to delete the note, however slow they are; one
/// after a pause does.
#[test]
fn its_delete_takes_no_click_of_the_run_that_opened_it() {
    use confirm_dialog::testing::{pressed, released, Live};
    use iced::time::Instant;
    let ms = std::time::Duration::from_millis;
    let t0 = Instant::now();
    let existing = note(0, None, "breath");
    let editor = NoteEditor::new(Some(&existing), Duration::ZERO, None, normalize);
    let delete = {
        let mut ui = iced_test::simulator(editor.view());
        ui.find("Delete").expect("Delete").bounds().center()
    };
    for apart in [60, 200, 360, 400, 500, 700, 950].map(ms) {
        last_press::forget();
        pressed(delete, t0);
        released(t0 + ms(40));
        let mut window = Live::new(editor.view(), delete, t0 + ms(50));
        let mut last = t0;
        for n in 1..8 {
            last = t0 + n * apart;
            let took = window.click(last);
            assert!(
                took.is_empty(),
                "click {}, {apart:?} apart: {took:?}",
                n + 1
            );
        }
        let took = window.click(last + ms(60) + last_press::RUN_PAUSE + ms(40));
        assert!(matches!(took[..], [Message::Delete]), "{apart:?}: {took:?}");
    }
}

/// A click in the title-bar band over the editor moves the window, and it
/// took the keyboard from the editor's field: what was typed next went
/// nowhere.
#[test]
fn a_press_in_the_title_bar_band_leaves_its_field_the_keyboard() {
    use iced::mouse::{Button, Cursor, Event as Mouse};
    use iced::Event;
    let editor = NoteEditor::new(None, Duration::ZERO, None, normalize);
    let in_band = iced::Point::new(300.0, 5.0);
    let typed =
        iced_test::simulator::press_key(keyboard::Key::Character("X".into()), Some("X".into()));
    let messages = confirm_dialog::testing::opened_with(
        editor.view(),
        editor.focus(),
        &[
            (
                Cursor::Available(in_band),
                vec![
                    Event::Mouse(Mouse::ButtonPressed(Button::Left)),
                    Event::Mouse(Mouse::ButtonReleased(Button::Left)),
                ],
            ),
            (Cursor::Unavailable, vec![typed]),
        ],
    );
    assert!(
        messages
            .iter()
            .any(|m| matches!(m, Message::Edit(text_editor::Action::Edit(_)))),
        "{messages:?}"
    );
}

// A stray click outside the card threw the typed text away silently; kept
// open since, it gave no word why. Escape and Cancel threw it away without
// a word, where the lyrics and technique editors ask. Over changed text all
// three ask first, the text kept meanwhile.
#[test]
fn cancel_escape_and_the_barrier_ask_first_over_unsaved_text() {
    let leaves: [fn(&mut Simulator<'_, Message>); 3] = [click_barrier, tap_escape, click_cancel];
    let mut editor = NoteEditor::new(None, Duration::ZERO, None, normalize);
    enter_text(&mut editor, "breath runs out");
    for leave in leaves {
        assert_eq!(drive(&mut editor, leave), vec![Step::AskDiscard]);
        assert_eq!(editor.text(), "breath runs out");
    }
    // An existing note edited: the same.
    let existing = note(0, None, "breath");
    let mut editing = NoteEditor::new(Some(&existing), Duration::ZERO, None, normalize);
    enter_text(&mut editing, "breath, then flat");
    for leave in leaves {
        assert_eq!(drive(&mut editing, leave), vec![Step::AskDiscard]);
    }
    // Changed back, nothing is lost: each closes it at once.
    for leave in leaves {
        let mut editing = NoteEditor::new(Some(&existing), Duration::ZERO, None, normalize);
        enter_text(&mut editing, "breath ");
        assert_eq!(drive(&mut editing, leave), vec![Step::Closed]);
    }
}

fn tap_escape(ui: &mut Simulator<'_, Message>) {
    let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
}

fn click_cancel(ui: &mut Simulator<'_, Message>) {
    ui.click("Cancel").expect("the cancel button");
}

// The question over a changed note is the lyrics and technique editors' own;
// over a new one, which asked about "unsaved changes" to a note that was
// never added, it is about the note. Its Escape keeps editing, and Return
// does not discard.
#[test]
fn the_discard_question_says_what_goes() {
    use crate::ui::technique_library::widgets::technique_detail_screen::DISCARD_TITLE;
    let existing = note(0, None, "breath");
    for (editor, title, body) in [
        (
            NoteEditor::new(Some(&existing), Duration::ZERO, None, normalize),
            DISCARD_TITLE,
            "Your edits to this note have not been saved yet. This cannot be undone.",
        ),
        (
            NoteEditor::new(None, Duration::ZERO, None, normalize),
            "Discard this note?",
            "It hasn\u{2019}t been added yet. This cannot be undone.",
        ),
    ] {
        let dialog = editor.discard_dialog();
        assert_eq!(dialog.title, title);
        assert_eq!(dialog.body.as_deref(), Some(body));
        assert_eq!(
            (dialog.confirm_label.as_str(), dialog.cancel_label.as_str()),
            ("Discard", "Keep editing")
        );
        assert!(dialog.destructive);
    }
}

/// Cmd+Return (Ctrl+Return off macOS).
fn command_return() -> iced::Event {
    iced::Event::Keyboard(keyboard::Event::KeyPressed {
        key: keyboard::Key::Named(Named::Enter),
        modified_key: keyboard::Key::Named(Named::Enter),
        physical_key: keyboard::key::Physical::Code(keyboard::key::Code::Enter),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::COMMAND,
        text: None,
        repeat: false,
    })
}

#[test]
fn command_return_saves_without_breaking_the_line() {
    let mut editor = NoteEditor::new(None, Duration::ZERO, None, normalize);
    let id = editor.input_id();
    let steps = drive(&mut editor, |ui| {
        ui.click(id).expect("the field");
        let _ = ui.typewrite("pitchflat");
        // The caret between the words, where Return breaks the line.
        for _ in 0..4 {
            let _ = ui.tap_key(keyboard::Key::Named(Named::ArrowLeft));
        }
        let _ = ui.simulate([command_return()]);
    });
    assert_eq!(
        steps.last(),
        Some(&Step::Save("pitchflat".into())),
        "{steps:?}"
    );
    // With nothing to save it does nothing, as the dead Add button.
    let mut empty = NoteEditor::new(None, Duration::ZERO, None, normalize);
    let id = empty.input_id();
    let steps = drive(&mut empty, |ui| {
        ui.click(id).expect("the field");
        let _ = ui.simulate([command_return()]);
    });
    assert!(steps.iter().all(|s| *s == Step::Stay), "{steps:?}");
    assert_eq!(empty.text(), "");
}

#[test]
fn typing_goes_through_the_field_and_return_breaks_the_line() {
    let mut editor = NoteEditor::new(None, Duration::ZERO, None, normalize);
    let id = editor.input_id();
    let steps = drive(&mut editor, |ui| {
        ui.click(id).expect("the field");
        let _ = ui.typewrite("pitch");
        let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));
        let _ = ui.typewrite("flat");
    });
    assert!(steps.iter().all(|s| *s == Step::Stay), "{steps:?}");
    assert_eq!(editor.text(), "pitch\nflat");
}

// Save and Add are drawn as the default button: once a click on the card has
// left the field, Return presses them.
#[test]
fn return_saves_once_the_field_has_been_left() {
    let mut editor = NoteEditor::new(None, Duration::ZERO, None, normalize);
    enter_text(&mut editor, "pitch");
    let (id, title) = (editor.input_id(), editor.title.clone());
    let steps = drive(&mut editor, |ui| {
        ui.click(id).expect("the field");
        ui.click(title.as_str()).expect("the title");
        let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));
    });
    assert_eq!(steps.last(), Some(&Step::Save("pitch".into())), "{steps:?}");
}

#[test]
fn an_existing_note_opens_with_the_caret_at_its_end() {
    // At its start, what was typed went in front of the note: "XA note".
    let existing = note(0, None, "breath\nruns out");
    let mut editor = NoteEditor::new(Some(&existing), Duration::ZERO, None, normalize);
    assert_eq!(
        editor.content.cursor().position,
        text_editor::Position { line: 1, column: 8 }
    );
    assert_eq!(editor.content.cursor().selection, None, "nothing selected");
    let typed = editor.update(Message::Edit(text_editor::Action::Edit(
        text_editor::Edit::Insert('X'),
    )));
    assert_eq!(typed, Step::Stay);
    assert_eq!(editor.text(), "breath\nruns outX");
}

// Its text on its way to the disk, the editor takes nothing that would change
// or drop it, a second Add included; what was not saved is as it was.
#[test]
fn a_note_being_saved_takes_nothing_until_it_is_known_to_have_landed() {
    let mut editor = NoteEditor::new(None, Duration::ZERO, None, normalize);
    enter_text(&mut editor, "breath runs out");
    assert!(editor.unsaved());
    assert_eq!(
        editor.update(Message::Save),
        Step::Save("breath runs out".into())
    );
    assert!(!editor.unsaved() && !editor.can_save());
    let steps = drive(&mut editor, |ui| {
        ui.click("Add").expect("the add button");
        let _ = ui.simulate([command_return()]);
        click_cancel(ui);
        tap_escape(ui);
        click_barrier(ui);
    });
    assert!(steps.iter().all(|s| *s == Step::Stay), "{steps:?}");
    for ignored in [
        Message::Save,
        Message::Edit(text_editor::Action::Edit(text_editor::Edit::Insert('X'))),
    ] {
        assert_eq!(editor.update(ignored), Step::Stay);
    }
    assert_eq!(editor.text(), "breath runs out");

    editor.save_failed();
    assert!(editor.unsaved() && editor.can_save());
    assert_eq!(editor.update(Message::Cancel), Step::AskDiscard);
}

#[test]
fn a_save_with_nothing_to_save_closes_with_nothing() {
    // `_save`: the button is dead then, but the path pops null.
    let mut editor = NoteEditor::new(None, Duration::ZERO, None, normalize);
    assert_eq!(editor.update(Message::Save), Step::Closed);
}

#[test]
fn the_card_is_at_most_460_wide_and_centred() {
    let editor = NoteEditor::new(None, ms(12_000), None, normalize);
    // The default 1024 px window: the title inside the card's 20 px
    // padding (its outline is inset).
    let mut ui = iced_test::simulator(editor.view());
    let title = ui.find("Note at 0:12").expect("the title").bounds();
    let card_left = (1024.0 - CARD_MAX_WIDTH) / 2.0;
    assert!((title.x - (card_left + 20.0)).abs() < 0.5, "{title:?}");
}

#[test]
fn the_field_holds_three_to_six_lines_and_its_inset() {
    // `minLines: 3, maxLines: 6` of 12 px on an 18 px line, and the field
    // padding: 6 above and below, 10 at the sides.
    let line = field_line();
    assert_eq!(line, 18.0);
    let mut editor = NoteEditor::new(None, Duration::ZERO, None, normalize);
    let long = "line\n".repeat(12);
    for (text, lines) in [("short", MIN_LINES), (long.as_str(), MAX_LINES)] {
        enter_text(&mut editor, text);
        let mut ui = iced_test::simulator(editor.view());
        let field = ui.find(editor.input_id()).expect("the field").bounds();
        assert!(
            (field.height - (lines * line + 12.0)).abs() < 1e-3,
            "{lines} lines: {field:?}"
        );
        // The card's 20: the field draws its own well.
        let card_left = (1024.0 - CARD_MAX_WIDTH) / 2.0;
        assert_eq!(field.x, card_left + 20.0, "{field:?}");
    }
}
