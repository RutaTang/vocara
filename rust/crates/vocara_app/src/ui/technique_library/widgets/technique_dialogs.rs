//! Port of `ui/technique_library/widgets/technique_dialogs.dart`: the
//! name-first create dialog for a new technique (`showNewTechniqueDialog`).
//! It returns the trimmed name, or nothing if cancelled; Create waits for a
//! name. Tags and the rest of the body are filled in the detail editor
//! afterward.
//!
//! The dialog is a modal like the studio dialogs (`confirm_dialog`): the same
//! barrier, Escape and barrier tap cancel, and it speaks their
//! [`Message`]s. The app's dialog stack owns it (`Dialog::NewTechnique`):
//! it draws [`view`](NewTechniqueDialog::view) over the window, runs
//! [`focus`](NewTechniqueDialog::focus) when it opens (`autofocus`), and
//! feeds it the messages until [`update`](NewTechniqueDialog::update) says it
//! closed. Unlike `showStudioPrompt`, a blank name keeps it open: closed, it
//! created nothing and said nothing. So does another technique's name
//! ([`NewTechniqueDialog::taken`]), the field marked with why as it is
//! typed, as the rename prompts mark one. (Dart owned the field's
//! controller in the dialog's state so it was disposed only after the exit
//! transition; the state here is plain data and goes with the dialog.)

use iced::widget::{column, Space};
use iced::{widget, Element, Task};
use vocara_model::util::dart_string;
use vocara_model::util::name::{is_blank, same_name};

use super::studio_field::studio_field;
use crate::ui::core::widgets::confirm_dialog::{buttons, card, modal, title, DialogResult, Fade};
use crate::ui::core::widgets::controls::DialogButton;
use crate::ui::technique_library::view_model::technique_library_view_model::name_taken_message;

pub use crate::ui::core::widgets::confirm_dialog::Message;

/// An open new-technique dialog: the name as typed.
#[derive(Debug, Clone)]
pub struct NewTechniqueDialog {
    name: String,
    input: widget::Id,
    /// The library's names, which a new technique may not take.
    taken: Vec<String>,
}

impl Default for NewTechniqueDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl NewTechniqueDialog {
    pub fn new() -> Self {
        Self {
            name: String::new(),
            input: widget::Id::unique(),
            taken: Vec::new(),
        }
    }

    /// The names the library's techniques have ([`same_name`]): while the
    /// field holds one, Create waits for another, Return does nothing, and
    /// the field says why under it. Two techniques of one name could be told
    /// apart only by their tag line.
    pub fn taken(mut self, names: impl IntoIterator<Item = String>) -> Self {
        self.taken = names.into_iter().collect();
        self
    }

    /// The dialog over `name`, typed before a create that failed.
    pub fn named(mut self, name: &str) -> Self {
        self.name = name.to_string();
        self
    }

    /// The dialog again over `name`, which the create refused as another
    /// technique's (one the list it was checked against did not have yet):
    /// taken now, the field marked with why.
    pub fn refused(mut self, name: &str) -> Self {
        self = self.named(name);
        if !self.taken.iter().any(|t| same_name(t, name)) {
            self.taken.push(name.to_string());
        }
        self
    }

    /// Why Create refuses the name in the field, if it does: the technique
    /// it is, by its own name, not as typed.
    pub fn error(&self) -> Option<String> {
        let name = self.trimmed()?;
        let other = self.taken.iter().find(|t| same_name(t, name))?;
        Some(name_taken_message(other))
    }

    /// The name as typed.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The name field's id.
    pub fn input_id(&self) -> widget::Id {
        self.input.clone()
    }

    /// The task that puts the keyboard in the name field when the dialog
    /// opens (`autofocus: true`).
    pub fn focus<T: Send + 'static>(&self) -> Task<T> {
        iced::widget::operation::focus(self.input.clone())
    }

    /// The trimmed name, when there is one to create.
    fn trimmed(&self) -> Option<&str> {
        (!is_blank(&self.name)).then(|| dart_string::trim(&self.name))
    }

    /// Handles `message`; `Some` when the dialog closes:
    /// `DialogResult::Text(Some(name))` to create, `Text(None)` cancelled.
    pub fn update(&mut self, message: Message) -> Option<DialogResult> {
        match message {
            Message::Input(name) => {
                self.name = name;
                None
            }
            Message::Cancel | Message::Decline => Some(DialogResult::Text(None)),
            // A blank name keeps it open: closed, it created nothing and said
            // nothing. Another technique's keeps it open too, saying so.
            Message::Confirm if self.error().is_some() => None,
            Message::Confirm => {
                let name = self.trimmed()?.to_string();
                Some(DialogResult::Text(Some(name)))
            }
            // It has no second action.
            Message::Secondary => None,
        }
    }

    /// The dialog over the whole window, all in: the barrier and the
    /// centred card (the studio dialog card, `confirm_dialog::card`).
    pub fn view(&self) -> Element<'_, Message> {
        self.view_at(Fade::SHOWN)
    }

    /// The dialog at `fade` (`confirm_dialog`'s module docs).
    pub fn view_at(&self, fade: Fade) -> Element<'_, Message> {
        let error = self.error();
        let creates = self.trimmed().is_some() && error.is_none();
        let content = column![
            title("New technique"),
            Space::new().height(14),
            studio_field("Name", &self.name)
                .hint("e.g. Twang, Mixed voice, Curbing")
                .id(self.input.clone())
                .error(error)
                .on_input(Message::Input)
                // Return creates, as in the app's other name dialogs.
                .on_submit(Message::Confirm),
            Space::new().height(12),
            buttons(
                "Cancel",
                Message::Cancel,
                "Create",
                creates.then_some(Message::Confirm),
                DialogButton::Primary,
            ),
        ];
        // As it does in the field.
        modal(card(content.into()), fade, Some(Message::Confirm))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::keyboard::{self, key::Named};

    /// Drives the dialog's view once, on screen (a dialog takes no press
    /// before), and feeds what it reported back.
    fn drive(
        dialog: &mut NewTechniqueDialog,
        steps: impl FnOnce(&mut iced_test::Simulator<'_, Message>, widget::Id),
    ) -> Vec<Option<DialogResult>> {
        let id = dialog.input_id();
        let messages: Vec<Message> = {
            let mut ui = iced_test::simulator(dialog.view());
            crate::ui::core::widgets::confirm_dialog::testing::show(&mut ui);
            steps(&mut ui, id);
            ui.into_messages().collect()
        };
        messages.into_iter().map(|m| dialog.update(m)).collect()
    }

    #[test]
    fn the_card_pads_its_content_inside_its_border() {
        use crate::ui::core::widgets::confirm_dialog::{CARD_PADDING, CARD_WIDTH};
        // The studio dialog card, centred in the 1024-wide window, its
        // content in its padding: the title and the name field start there,
        // and the field spans the rest.
        let dialog = NewTechniqueDialog::new();
        let mut ui = iced_test::simulator(dialog.view());
        let title = ui.find("New technique").expect("the title").bounds();
        let card_left = (1024.0 - CARD_WIDTH) / 2.0;
        assert_eq!(title.x, card_left + CARD_PADDING, "{title:?}");
        let field = ui.find(dialog.input_id()).expect("the field").bounds();
        assert_eq!(field.x, card_left + CARD_PADDING, "{field:?}");
        assert_eq!(field.width, CARD_WIDTH - 2.0 * CARD_PADDING, "{field:?}");
    }

    #[test]
    fn return_in_the_name_field_creates_the_technique() {
        let mut dialog = NewTechniqueDialog::new();
        // `enterText`: the field's whole text at once.
        assert_eq!(dialog.update(Message::Input("  Twang ".into())), None);
        let results = drive(&mut dialog, |ui, id| {
            ui.click(id).expect("the name field");
            let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));
        });
        // Return closes the dialog with the trimmed name.
        assert_eq!(
            results,
            vec![Some(DialogResult::Text(Some("Twang".into())))]
        );
    }

    // The reason came and went under the field: the card, centred, moved up
    // 11 px and grew 22 as Create refused a name.
    #[test]
    fn a_refused_name_moves_nothing_in_the_dialog() {
        let long = "A name far too long for its reason to stand on one line under the field";
        let mut dialog = NewTechniqueDialog::new().taken(["Twang".to_string(), long.to_string()]);
        let mut places = |typed: &str| {
            dialog.update(Message::Input(typed.into()));
            dialog.update(Message::Confirm);
            let mut ui = iced_test::simulator(dialog.view());
            ["New technique", "Name", typed, "Create"]
                .map(|text| ui.find(text).expect(text).bounds().y)
        };
        let free = places("Belt");
        assert_eq!(places("Twang"), free, "refused");
        assert_eq!(places(long), free, "refused, its reason cut to one line");
    }

    #[test]
    fn typing_goes_through_the_name_field() {
        let mut dialog = NewTechniqueDialog::new();
        dialog.update(Message::Input("Twan".into()));
        drive(&mut dialog, |ui, id| {
            ui.click(id).expect("the name field");
            let _ = ui.tap_key(keyboard::Key::Named(Named::End));
            let _ = ui.typewrite("g");
        });
        assert_eq!(dialog.name(), "Twang");
    }

    #[test]
    fn a_blank_name_creates_nothing_and_keeps_the_dialog_open() {
        let mut dialog = NewTechniqueDialog::new();
        dialog.update(Message::Input("   ".into()));
        let results = drive(&mut dialog, |ui, id| {
            ui.click(id).expect("the name field");
            let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));
            // Create is disabled: the tap does nothing.
            ui.click("Create").expect("the create button");
        });
        assert_eq!(results, vec![None], "Return reported, and stayed open");
        // Still open, still titled.
        let mut ui = iced_test::simulator(dialog.view());
        assert!(ui.find("New technique").is_ok());
        assert!(ui.find("Name").is_ok());
        drop(ui);
        // One of characters that show nothing is blank too.
        dialog.update(Message::Input(" \u{200B} ".into()));
        assert_eq!(dialog.update(Message::Confirm), None);
    }

    #[test]
    fn cancel_escape_and_the_barrier_close_it_with_nothing() {
        let mut dialog = NewTechniqueDialog::new();
        dialog.update(Message::Input("Twang".into()));
        let results = drive(&mut dialog, |ui, _| {
            ui.click("Cancel").expect("the cancel button");
            let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
            // Below the title-bar band, whose clicks are the window's.
            ui.point_at(iced::Point::new(5.0, 100.0));
            let _ = ui.simulate(iced_test::simulator::click());
        });
        assert_eq!(results, vec![Some(DialogResult::Text(None)); 3]);
    }

    #[test]
    fn the_create_button_takes_a_named_technique() {
        let mut dialog = NewTechniqueDialog::new();
        dialog.update(Message::Input("Mixed voice".into()));
        let results = drive(&mut dialog, |ui, _| {
            ui.click("Create").expect("the create button");
        });
        assert_eq!(
            results,
            vec![Some(DialogResult::Text(Some("Mixed voice".into())))]
        );
    }

    // A new technique could take another's name, and the library then
    // showed two cards of it. The field refuses it as it is typed (case and
    // surrounding spaces aside), saying why under it, with Create disabled,
    // as the rename prompts do: Create stayed enabled until it was pressed.
    #[test]
    fn another_techniques_name_is_refused_and_says_why() {
        use crate::ui::core::widgets::confirm_dialog::{DialogState, DialogStep};
        let taken = || NewTechniqueDialog::new().taken(["Twang voice".to_string()]);
        let mut dialog = taken();
        dialog.update(Message::Input(" twang VOICE ".into()));
        // Which technique it is: its own name, not what was typed.
        let why = "A technique named \u{201c}Twang voice\u{201d} already exists.";
        assert_eq!(dialog.error().as_deref(), Some(why));
        let results = drive(&mut dialog, |ui, id| {
            assert!(ui.find(why).is_ok(), "said under the field");
            ui.click("Create").expect("the create button");
            ui.click(id).expect("the name field");
            let _ = ui.tap_key(keyboard::Key::Named(Named::Enter));
        });
        assert_eq!(results, vec![None], "Return's alone, and it stays open");
        dialog.update(Message::Input("Twang voice, belted".into()));
        assert_eq!(dialog.error(), None);
        assert_eq!(
            dialog.update(Message::Confirm),
            Some(DialogResult::Text(Some("Twang voice, belted".into())))
        );

        // On the app's dialog stack, the refusal gives the field the
        // keyboard back.
        let dialog = taken();
        let id = dialog.input_id();
        let mut state = DialogState::new(dialog);
        state.step(Message::Input("Twang voice".into()));
        assert_eq!(state.step(Message::Confirm), DialogStep::Refocus(id));
        state.step(Message::Input("Mixed voice".into()));
        assert_eq!(
            state.step(Message::Confirm),
            DialogStep::Closed(DialogResult::Text(Some("Mixed voice".into())))
        );
    }
}
