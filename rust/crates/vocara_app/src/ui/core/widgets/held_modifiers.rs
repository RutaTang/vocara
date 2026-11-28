//! The keyboard modifiers the window holds, for the widgets that read them
//! at a click (a text field's ⇧-click).
//!
//! A widget hears of them only through `ModifiersChanged`, which a dialog
//! or an overlay over it takes with every other key (the app's dialogs, the
//! note editor, [`holds_keyboard`](super::holds_keyboard)): ⇧ let go while
//! one was up stayed held for a field beneath it, and a plain click there
//! afterwards grew its selection. The app's root takes in each change
//! before any widget has the event ([`track`]). A widget that has the event
//! takes it in too, so one in a tree without that root (a test's) reads the
//! changes it sees.

use std::cell::Cell;

use iced::{keyboard, Element, Event};

use super::wrap::Wrap;

thread_local! {
    /// The modifiers as last changed.
    static HELD: Cell<keyboard::Modifiers> = const { Cell::new(keyboard::Modifiers::empty()) };
}

/// The modifiers the window holds.
pub fn held() -> keyboard::Modifiers {
    HELD.with(Cell::get)
}

/// Takes in `event` if it changes the modifiers.
pub fn saw(event: &Event) {
    if let Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) = event {
        HELD.with(|held| held.set(*modifiers));
    }
}

/// `content`, each event taken in ([`saw`]) before any widget in it has
/// it: the app's root.
pub fn track<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    Wrap::<M, ()>::new(content, Box::new(|_, event, _, _, _| saw(event)))
        .first()
        .into()
}
