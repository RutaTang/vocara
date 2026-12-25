//! Port of `ui/home/widgets/new_practice_dialog.dart`: the modal to name a
//! new song practice. It returns the trimmed title, or nothing if the user
//! cancelled; Create waits for a title. Dark studio styling (matches the rest of the
//! app's dialogs): it is a studio prompt, which the screen shows with
//! `Update::dialog(new_practice_dialog(), ...)` and reads back with
//! `DialogResult::text`.

use crate::ui::core::widgets::confirm_dialog::StudioPrompt;
use crate::ui::home::home_screen::NEW_PRACTICE;

/// `showNewPracticeDialog(context)`, titled as the button that asks for it.
pub fn new_practice_dialog() -> StudioPrompt {
    StudioPrompt::new(NEW_PRACTICE)
        .label("Title")
        .hint("e.g. 海阔天空")
        .confirm_label("Create")
}

/// The prompt that retitles a practice, from Home's card menu and the
/// practice's toolbar: as a take's or an interpretation's rename prompt,
/// prefilled with the title as it is (selected), Rename waiting for one.
pub fn rename_practice_dialog(current: &str) -> StudioPrompt {
    StudioPrompt::new("Rename practice")
        .hint("Practice title")
        .initial(current)
        .confirm_label("Rename")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::core::widgets::confirm_dialog::{
        DialogResult, DialogState, DialogStep, Message,
    };

    #[test]
    fn the_new_practice_prompt_asks_for_a_title() {
        let mut state = DialogState::new(new_practice_dialog());
        state.update(Message::Input("Song".into()));
        let messages: Vec<Message> = {
            let mut ui = iced_test::simulator(state.view());
            crate::ui::core::widgets::confirm_dialog::testing::show(&mut ui);
            assert!(ui.find(NEW_PRACTICE).is_ok());
            assert!(ui.find("Title").is_ok());
            assert!(ui.find("Cancel").is_ok());
            ui.click("Create").expect("the create button");
            ui.into_messages().collect()
        };
        assert_eq!(messages, vec![Message::Confirm]);
        assert_eq!(new_practice_dialog().hint, "e.g. 海阔天空");
    }

    #[test]
    fn it_returns_the_trimmed_title_and_waits_for_one() {
        let mut state = DialogState::new(new_practice_dialog());
        state.update(Message::Input("  Hai Kuo Tian Kong ".into()));
        assert_eq!(
            state.update(Message::Confirm),
            Some(DialogResult::Text(Some("Hai Kuo Tian Kong".into())))
        );
        // Blank: Create is disabled and Return keeps it open.
        let mut state = DialogState::new(new_practice_dialog());
        state.update(Message::Input("   ".into()));
        assert_eq!(state.step(Message::Confirm), DialogStep::Stay);
        let mut state = DialogState::new(new_practice_dialog());
        assert_eq!(
            state.update(Message::Cancel),
            Some(DialogResult::Text(None))
        );
    }

    /// A double click on a menu's "Rename…" opened its prompt with the first
    /// click, and the second came down on the prompt: outside the field its
    /// press took the field's focus, so typing went nowhere, and on the
    /// barrier it closed the prompt it had just opened. While the prompt
    /// settles neither press nor release reaches anything in it where that
    /// click came down: the field keeps its focus and its selected text,
    /// and the prompt stays.
    #[test]
    fn a_click_as_a_rename_prompt_settles_leaves_its_field_focused_and_its_text_selected() {
        use crate::ui::core::widgets::confirm_dialog::{settle, testing};
        use crate::ui::core::widgets::toolbar;
        use crate::ui::song_practice_detail::widgets::track_context_menu::rename_dialog;
        use iced::mouse::{Button, Cursor, Event as Mouse};
        use iced::{keyboard, window, Event, Point};
        let t0 = iced::time::Instant::now();
        let frame = |at| Event::Window(window::Event::RedrawRequested(at));
        let click = vec![
            Event::Mouse(Mouse::ButtonPressed(Button::Left)),
            Event::Mouse(Mouse::ButtonReleased(Button::Left)),
        ];
        let typed =
            iced_test::simulator::press_key(keyboard::Key::Character("X".into()), Some("X".into()));
        let barrier = Point::new(5.0, toolbar::HEIGHT + 5.0);
        for prompt in [
            rename_practice_dialog("Practice 1"),
            rename_dialog("Take 1"),
        ] {
            let title = prompt.title.clone();
            let state = DialogState::new(prompt);
            let on_title = iced_test::simulator(state.view())
                .find(title.as_str())
                .expect("the title")
                .bounds()
                .center();
            for at in [on_title, barrier] {
                testing::opened_by_a_click(at, t0);
                let messages = testing::opened_with(
                    state.view(),
                    state.focus(),
                    &[
                        (Cursor::Unavailable, testing::shown(t0).to_vec()),
                        (Cursor::Available(at), click.clone()),
                        (
                            Cursor::Unavailable,
                            vec![frame(t0 + settle() / 2), typed.clone()],
                        ),
                    ],
                );
                assert_eq!(messages, [Message::Input("X".into())], "{title} {at:?}");
            }
        }
    }
}
