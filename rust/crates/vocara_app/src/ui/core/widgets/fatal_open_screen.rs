//! Port of `ui/core/widgets/fatal_open_screen.dart`: the minimal window shown
//! when the library cannot open at launch.
//!
//! Deliberately tiny and dependency-light: no router, no services — when the
//! library cannot open, this screen must still be able to render. The app
//! shows it in place of everything else (Dart's `FatalOpenApp`), and its
//! window is visible from the start, so a fatal open never looks like the app
//! simply never launched.
//!
//! Drawn as the design system's dialogs are (`DESIGN.md`), on the page's
//! background: a centred column at most 460 wide, the title 15 px
//! semibold, the message 12 px `TEXT_SECONDARY` on 18 px lines, the error
//! detail in a well (11 px tabular, selectable through Copy details), and
//! the actions as dialog buttons: the secondary ones outlined, Quit Vocara
//! (or going to the copy already open) the one filled primary action.

use crate::ui::core::text;
use iced::alignment::Horizontal;
use iced::widget::{center, column, container, row, Space};
use iced::{keyboard, Element, Event, Length, Pixels};
use vocara_services::persistence::OpenTrouble;

use crate::ui::core::theme::{self, font, radius, type_scale, Studio};
use crate::ui::core::widgets::controls::{primary_button, secondary_button};
use crate::ui::core::widgets::fading_scrollbar::{scrollable, Fading};
use crate::ui::core::widgets::trouble_notice::{reason, remedy};
use crate::ui::core::widgets::wrap::Wrap;

/// What the user can do on the fatal window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Copy the error detail to the clipboard (plain text here cannot be
    /// selected, and the details are what support needs).
    CopyDetails,
    /// Open the library folder in Finder (for backups or support).
    RevealLibrary,
    /// Bring the Vocara that has the library open to the front, and quit
    /// this one.
    ShowOther,
    /// Quit Vocara.
    Quit,
}

/// What the app does for a [`Message`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Put this text on the clipboard.
    Copy(String),
    RevealLibrary,
    /// Bring the app with this process id to the front, then quit.
    ShowOther(u32),
    Quit,
}

/// `FatalOpenScreen`: a title, a message, an optional raw error detail and
/// the actions that help.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FatalOpenScreen {
    pub title: String,
    pub message: String,
    /// Raw error detail, shown in an inset box when present.
    pub detail: Option<String>,
    /// Whether the Reveal Library Folder action is offered.
    pub reveal_library: bool,
    /// The process id of the Vocara that has the library open, when that is
    /// what keeps this one from it and the system says which.
    pub other: Option<u32>,
}

impl FatalOpenScreen {
    /// The library on disk was written by a newer Vocara: refuse cleanly and
    /// tell the user the one action that helps. No detail and no folder
    /// button; the data is fine, only the app is too old.
    pub fn newer_library() -> Self {
        Self {
            title: "This library was created by a newer version of Vocara.".into(),
            message: "Please update Vocara to open it.".into(),
            detail: None,
            reveal_library: false,
            other: None,
        }
    }

    /// Another Vocara, the process [other], has the library open: each would
    /// show, and save over, what it had read before the other's changes.
    /// The app asks for the library again until it is free, and opens then.
    /// Until the other quits that cannot help, so say what does, for one that
    /// cannot be quit too: hung, or stuck on its way out without a window.
    /// (By its process, when known: macOS lists both copies as "Vocara".)
    pub fn library_in_use(other: Option<u32>) -> Self {
        let force_quit = match other {
            Some(pid) => format!(
                "force it to quit in Activity Monitor, where it is the process with the PID {pid}."
            ),
            None => "force it to quit: choose Force Quit from the Apple menu.".to_string(),
        };
        Self {
            title: "Vocara is already open.".into(),
            message: format!(
                "Another copy of Vocara is using your library, and only one can at a time. To \
                 use this copy instead, quit the other one. This window then opens your library \
                 by itself.\n\nIf the other copy doesn\u{2019}t respond, {force_quit}"
            ),
            detail: None,
            reveal_library: false,
            other,
        }
    }

    /// Another Vocara is still starting up on the library (recovering a
    /// crashed take can take a while), and this one waits for it before it
    /// opens: running alongside that boot, unguarded, its cleanup could trash
    /// what this one records. Not an error — the real window replaces this
    /// one as soon as the wait ends — but the same minimal chrome.
    pub fn waiting_for_library() -> Self {
        Self {
            title: "Waiting for another Vocara to finish starting up…".into(),
            message: "This window opens by itself as soon as it has. Quit if you \
                      would rather not wait."
                .into(),
            detail: None,
            reveal_library: false,
            other: None,
        }
    }

    /// The open takes longer than a moment: a library of many thousands of
    /// takes is read through for damage first.
    pub fn opening_library() -> Self {
        Self {
            title: "Opening your library\u{2026}".into(),
            message: "Vocara checks it for damage first. With a large library, this can take a \
                      few seconds."
                .into(),
            detail: None,
            reveal_library: false,
            other: None,
        }
    }

    /// Any other fatal open failure: say what helps, as far as it is known
    /// what was wrong, show the error and offer the library folder (for
    /// backups or support) plus quit.
    pub fn open_failed(detail: impl Into<String>, trouble: Option<OpenTrouble>) -> Self {
        let message = match trouble {
            Some(OpenTrouble::Damaged) => {
                "Part of the library couldn\u{2019}t be read. Nothing was changed. Quit and reopen \
                 Vocara to try again. If that doesn\u{2019}t help, make a copy of the library \
                 folder, then restore the folder from a backup, such as Time Machine."
                    .to_string()
            }
            Some(OpenTrouble::InUse) => {
                "Another program is using the library. Quit that program, then quit and reopen \
                 Vocara."
                    .to_string()
            }
            Some(OpenTrouble::Unwritable(why)) => format!(
                "{} {}, then quit and reopen Vocara.",
                reason(why),
                remedy(why)
            ),
            None => "Quit and reopen Vocara to try again. If this keeps happening, the details \
                     below can help."
                .to_string(),
        };
        Self {
            title: "Vocara couldn\u{2019}t open its library.".into(),
            message,
            detail: Some(detail.into()),
            reveal_library: true,
            other: None,
        }
    }

    /// What `message` asks the app to do.
    pub fn update(&self, message: Message) -> Option<Action> {
        match message {
            Message::CopyDetails => self.detail.clone().map(Action::Copy),
            Message::RevealLibrary => self.reveal_library.then_some(Action::RevealLibrary),
            Message::ShowOther => self.other.map(Action::ShowOther),
            Message::Quit => Some(Action::Quit),
        }
    }

    /// What the action drawn as the default asks, and Return with it.
    fn default_action(&self) -> Message {
        match self.other {
            Some(_) => Message::ShowOther,
            None => Message::Quit,
        }
    }

    /// Return presses the default button, and Escape quits, as they do in a
    /// dialog. (Neither held down since before the window came up.)
    pub fn view(&self) -> Element<'_, Message> {
        Wrap::<Message, ()>::new(
            self.page(),
            Box::new(|_, event, _, _, shell| {
                if let Event::Keyboard(keyboard::Event::KeyPressed {
                    key: keyboard::Key::Named(named),
                    repeat: false,
                    ..
                }) = event
                {
                    match named {
                        keyboard::key::Named::Enter => shell.publish(self.default_action()),
                        keyboard::key::Named::Escape => shell.publish(Message::Quit),
                        _ => {}
                    }
                }
            }),
        )
        .into()
    }

    fn page(&self) -> Element<'_, Message> {
        let mut content = column![
            text(self.title.as_str())
                .size(type_scale::HEADING)
                .font(font::SEMIBOLD)
                .line_height(Pixels(20.0))
                .align_x(Horizontal::Center)
                .width(Length::Fill)
                .color(Studio::TEXT_PRIMARY),
            Space::new().height(8),
            text(self.message.as_str())
                .size(type_scale::BODY)
                .line_height(Pixels(18.0))
                .align_x(Horizontal::Center)
                .width(Length::Fill)
                .color(Studio::TEXT_SECONDARY),
        ];
        if let Some(detail) = &self.detail {
            content = content.push(Space::new().height(16)).push(
                container(
                    scrollable(
                        container(
                            text(detail.as_str())
                                .size(type_scale::LABEL)
                                .line_height(Pixels(type_scale::LINE))
                                .color(Studio::TEXT_SECONDARY),
                        )
                        .padding([8, 10])
                        .width(Length::Fill),
                    )
                    .fading(),
                )
                .max_height(140)
                .width(Length::Fill)
                .style(theme::well(radius::WELL)),
            );
        }
        // Wrapping, not a plain row: the window can be resized narrow, and
        // the actions must stay visible at any width.
        let mut actions = row![].spacing(8);
        if self.detail.is_some() {
            actions = actions.push(secondary_button(COPY_DETAILS, Some(Message::CopyDetails)));
        }
        if self.reveal_library {
            actions = actions.push(secondary_button(
                REVEAL_LIBRARY,
                Some(Message::RevealLibrary),
            ));
        }
        let default = if self.other.is_some() {
            actions = actions.push(secondary_button(QUIT_THIS, Some(Message::Quit)));
            SHOW_OTHER
        } else {
            QUIT
        };
        actions = actions.push(primary_button(default, Some(self.default_action())));
        content = content
            .push(Space::new().height(20))
            .push(container(actions.wrap().vertical_spacing(8)).center_x(Length::Fill));
        container(center(container(content).max_width(460).padding(32)))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::page)
            .into()
    }
}

/// The actions' labels (sentence case, `DESIGN.md`).
pub const COPY_DETAILS: &str = "Copy details";
pub const REVEAL_LIBRARY: &str = "Reveal library folder";

/// What a page says where a list of an open library can't be read: what is
/// known, and what may help. That the data is safe, as it said, is nothing
/// an unreadable library tells.
pub const LIBRARY_UNREADABLE: &str =
    "Vocara couldn\u{2019}t read all of your library. Nothing was changed. Try again. If that \
     doesn\u{2019}t help, make a copy of the library folder, then restore the folder from a \
     backup, such as Time Machine.";

/// What it says instead where something in a row can't be read, a length or a
/// time, say, which takes the whole list with it. A repair finds those.
pub const LIBRARY_DAMAGED: &str =
    "Something in your library is damaged and can\u{2019}t be read. Run Repair library in \
     Settings. If that doesn\u{2019}t help, make a copy of the library folder, then restore \
     the folder from a backup, such as Time Machine.";

/// What a page says of a list whose load failed with [why], as
/// [`list_failure`] has it.
pub fn list_unread(why: Option<&String>) -> &'static str {
    match why.is_some_and(|why| why == LIBRARY_DAMAGED) {
        true => LIBRARY_DAMAGED,
        false => LIBRARY_UNREADABLE,
    }
}

/// The error a list's load fails with for [e].
pub fn list_failure(e: &vocara_store::Error) -> String {
    match e.unread() {
        true => LIBRARY_DAMAGED.to_string(),
        false => e.to_string(),
    }
}
pub const QUIT: &str = "Quit Vocara";
pub const QUIT_THIS: &str = "Quit this copy";
pub const SHOW_OTHER: &str = "Show the open copy";

#[cfg(test)]
mod tests {
    use super::*;

    fn clicks(screen: &FatalOpenScreen, labels: &[&str]) -> Vec<Message> {
        let mut ui = iced_test::simulator(screen.view());
        for label in labels {
            ui.click(*label).expect("action shown");
        }
        ui.into_messages().collect()
    }

    #[test]
    fn the_newer_library_window_shows_the_update_copy_and_quits() {
        let screen = FatalOpenScreen::newer_library();
        let mut ui = iced_test::simulator(screen.view());
        assert!(ui
            .find("This library was created by a newer version of Vocara.")
            .is_ok());
        assert!(ui.find("Please update Vocara to open it.").is_ok());
        // The data is fine and no folder action is offered, only quitting.
        assert!(ui.find(REVEAL_LIBRARY).is_err());
        assert_eq!(clicks(&screen, &[QUIT]), vec![Message::Quit]);
        assert_eq!(screen.update(Message::Quit), Some(Action::Quit));
    }

    // Of a library cut off the window said to quit and reopen, neither that
    // nothing was changed nor what helps.
    #[test]
    fn a_library_that_does_not_open_is_said_to_be_damaged_read_only_or_on_a_full_disk() {
        use vocara_store::error::Unwritable;
        let says = |trouble: Option<OpenTrouble>, said: &str| {
            let screen = FatalOpenScreen::open_failed("detail", trouble);
            let mut ui = iced_test::simulator(screen.view());
            assert!(ui.find(said).is_ok(), "{trouble:?}: {}", screen.message);
            assert!(ui.find("detail").is_ok() && ui.find(REVEAL_LIBRARY).is_ok());
        };
        says(
            Some(OpenTrouble::Damaged),
            "Part of the library couldn\u{2019}t be read. Nothing was changed. Quit and reopen \
             Vocara to try again. If that doesn\u{2019}t help, make a copy of the library \
             folder, then restore the folder from a backup, such as Time Machine.",
        );
        says(
            Some(OpenTrouble::Unwritable(Unwritable::ReadOnly)),
            "Vocara isn\u{2019}t allowed to write to its library folder. Check the permissions of \
             the library folder and of the disk it is on, then quit and reopen Vocara.",
        );
        says(
            Some(OpenTrouble::Unwritable(Unwritable::NoRoom)),
            "The disk is full. Make some room on the disk, then quit and reopen Vocara.",
        );
        says(
            None,
            "Quit and reopen Vocara to try again. If this keeps happening, the details below can \
             help.",
        );
    }

    #[test]
    fn the_library_in_use_window_says_to_quit_the_other_vocara() {
        // "Quit and reopen" (the generic copy) can't help while the other
        // copy runs: the window must name the one action that does, and how
        // to take it when the other copy does not answer.
        let screen = FatalOpenScreen::library_in_use(None);
        assert!(screen.message.contains("quit the other one"));
        assert!(screen.message.contains("Force Quit from the Apple menu"));
        let mut ui = iced_test::simulator(screen.view());
        assert!(ui.find("Vocara is already open.").is_ok());
        assert!(ui.find(screen.message.as_str()).is_ok());
        assert!(ui.find(REVEAL_LIBRARY).is_err());
        assert!(ui.find(SHOW_OTHER).is_err(), "not known which");
        assert_eq!(clicks(&screen, &[QUIT]), vec![Message::Quit]);
    }

    #[test]
    fn the_library_in_use_window_goes_to_the_vocara_that_has_it_open() {
        let screen = FatalOpenScreen::library_in_use(Some(41));
        assert!(screen.message.ends_with("the process with the PID 41."));
        assert_eq!(
            clicks(&screen, &[SHOW_OTHER, QUIT_THIS]),
            vec![Message::ShowOther, Message::Quit]
        );
        assert_eq!(
            screen.update(Message::ShowOther),
            Some(Action::ShowOther(41))
        );
    }

    // Return did nothing, though one button is drawn as the default.
    #[test]
    fn return_presses_the_default_button_and_escape_quits() {
        use keyboard::key::Named;
        for (screen, default) in [
            (
                FatalOpenScreen::library_in_use(Some(41)),
                Message::ShowOther,
            ),
            (FatalOpenScreen::library_in_use(None), Message::Quit),
            (FatalOpenScreen::open_failed("x", None), Message::Quit),
        ] {
            for (key, does) in [(Named::Enter, &default), (Named::Escape, &Message::Quit)] {
                let mut press = iced_test::simulator::press_key(keyboard::Key::Named(key), None);
                let mut ui = iced_test::simulator(screen.view());
                let _ = ui.simulate([press.clone()]);
                assert_eq!(
                    ui.into_messages().collect::<Vec<_>>(),
                    std::slice::from_ref(does)
                );
                // Held down since before the window came up.
                if let Event::Keyboard(keyboard::Event::KeyPressed { repeat, .. }) = &mut press {
                    *repeat = true;
                }
                let mut ui = iced_test::simulator(screen.view());
                let _ = ui.simulate([press]);
                assert_eq!(ui.into_messages().count(), 0);
            }
        }
    }

    #[test]
    fn the_waiting_window_says_what_it_waits_for_and_can_quit() {
        let screen = FatalOpenScreen::waiting_for_library();
        let mut ui = iced_test::simulator(screen.view());
        assert!(ui
            .find("Waiting for another Vocara to finish starting up…")
            .is_ok());
        assert!(ui.find(REVEAL_LIBRARY).is_err());
        assert_eq!(clicks(&screen, &[QUIT]), vec![Message::Quit]);
    }

    #[test]
    fn the_open_failed_window_shows_the_error_detail_and_both_actions_work() {
        let detail = "SqliteException(11): database disk image is malformed";
        let screen = FatalOpenScreen::open_failed(detail, None);
        let mut ui = iced_test::simulator(screen.view());
        assert!(ui.find("Vocara couldn\u{2019}t open its library.").is_ok());
        assert!(ui.find(detail).is_ok());
        assert_eq!(
            clicks(&screen, &[REVEAL_LIBRARY, QUIT, COPY_DETAILS]),
            vec![Message::RevealLibrary, Message::Quit, Message::CopyDetails]
        );
        assert_eq!(
            screen.update(Message::RevealLibrary),
            Some(Action::RevealLibrary)
        );
        // The details are what support needs; as plain text they could not
        // be selected.
        assert_eq!(
            screen.update(Message::CopyDetails),
            Some(Action::Copy(detail.to_string()))
        );
    }
}
