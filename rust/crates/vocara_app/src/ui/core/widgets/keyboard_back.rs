//! The keyboard given back to the text field that had it when a question
//! came up over it (a dialog, "Keep editing"), its caret and its selection
//! where they were, as a macOS sheet hands it back to its window's field.
//!
//! A field loses the keyboard before the question is up: to the Escape that
//! asks it, to the press on the button that does (a press anywhere outside a
//! field takes the keyboard out of it), or to the field of the dialog. No
//! page sees that, so each could only guess which field it was: the
//! technique editor gave it to the one last typed in, and what was typed
//! next went into that one, where the user had since clicked or tabbed into
//! another. Under a question asked from the technique library its search
//! lost it for good.
//!
//! So a field takes in when it lets go of the keyboard ([`LetGo`]), in its
//! state, and whoever asks notes from when on that was to the question
//! ([`asked`]): from the press or the key that has just asked it, or, for a
//! dialog that comes up on its own, from now. Once it is answered, the last
//! field to have let go since has the keyboard again ([`since`]), if it is
//! still there and no other has it. One the user had left before, by a press
//! somewhere else, does not: the page's keys are theirs then.

use std::cell::Cell;
use std::time::Instant;

use iced::advanced::widget::operation::{focusable, Outcome};
use iced::advanced::widget::{Id, Operation};
use iced::{keyboard, Event, Rectangle, Task};
use iced_winit::runtime::{task, Action};

use super::focus_traversal::traversable;
use super::gesture::tap_time;
use super::last_press::{pressed, ASKED_WITHIN};

/// That a field let go of the keyboard, and which time a field did so that
/// was: the later, the greater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LetGo(u64);

impl LetGo {
    /// A field lets go of the keyboard now.
    pub fn now() -> Self {
        KEYBOARD.with(|cell| {
            let seen = cell.get();
            let let_go = seen.let_go + 1;
            cell.set(Keyboard { let_go, ..seen });
            Self(let_go)
        })
    }
}

/// From when on a field that let go of the keyboard did so to a question
/// ([`asked`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asked(u64);

/// What the root has taken in.
#[derive(Debug, Clone, Copy, Default)]
struct Keyboard {
    /// How many times a field has let go of the keyboard.
    let_go: u64,
    /// How many times one had as the last press or key came in.
    before: u64,
    /// When that came, or a button was let go since.
    at: Option<Instant>,
}

thread_local! {
    static KEYBOARD: Cell<Keyboard> = const {
        Cell::new(Keyboard {
            let_go: 0,
            before: 0,
            at: None,
        })
    };
}

/// Takes in `event`, before any widget has it (the app's root does,
/// `held_modifiers::track`): a press or a key, which may take the keyboard
/// out of a field, or a button let go.
pub fn saw(event: &Event) {
    let key = matches!(event, Event::Keyboard(keyboard::Event::KeyPressed { .. }));
    let press = pressed(event).map(|(_, down)| down);
    if !key && press.is_none() {
        return;
    }
    KEYBOARD.with(|cell| {
        let mut seen = cell.get();
        if key || press == Some(true) {
            seen.before = seen.let_go;
        }
        seen.at = Some(tap_time());
        cell.set(seen);
    });
}

/// A question comes up now: a field that let go of the keyboard to the
/// click or the key that has just asked it, or that does from now on, did so
/// to the question.
pub fn asked() -> Asked {
    let seen = KEYBOARD.with(Cell::get);
    let just = seen
        .at
        .is_some_and(|at| tap_time().saturating_duration_since(at) < ASKED_WITHIN);
    Asked(if just { seen.before } else { seen.let_go })
}

/// The question that came up as `asked` says is answered: the field that had
/// the keyboard then has it again (see the module docs).
pub fn since<T>(asked: Asked) -> Task<T> {
    give_back(asked, None)
}

/// Whichever field had the keyboard last has it again, however long ago it
/// let go; `or`, if none in the window has had it since it was drawn.
pub fn to_the_last<T>(or: Id) -> Task<T> {
    give_back(Asked(0), Some(or))
}

fn give_back<T>(asked: Asked, or: Option<Id>) -> Task<T> {
    task::effect(Action::widget(GiveBack {
        asked,
        or,
        fields: 0,
        had: false,
        last: None,
    }))
}

/// Finds the field to give the keyboard back to.
struct GiveBack {
    asked: Asked,
    or: Option<Id>,
    /// How many fields it has seen.
    fields: usize,
    /// Whether one has the keyboard: nothing is to be given back.
    had: bool,
    /// The last to have let go of it, and which field that is.
    last: Option<(LetGo, usize)>,
}

impl Operation for GiveBack {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn std::any::Any) {
        let Some(field) = traversable(state) else {
            return;
        };
        self.had |= field.is_focused();
        let since = |let_go: &LetGo| let_go.0 > self.asked.0;
        if let Some(let_go) = field.let_go().filter(|_| field.can_focus()).filter(since) {
            self.last = self.last.max(Some((let_go, self.fields)));
        }
        self.fields += 1;
    }

    fn finish(&self) -> Outcome<()> {
        match (self.last, &self.or) {
            _ if self.had => Outcome::None,
            (Some((_, field)), _) => Outcome::Chain(Box::new(FocusAgain { field, seen: 0 })),
            (None, Some(id)) => Outcome::Chain(Box::new(focusable::focus(id.clone()))),
            (None, None) => Outcome::None,
        }
    }
}

/// Gives the keyboard back to the field it says (counting every field).
struct FocusAgain {
    field: usize,
    seen: usize,
}

impl Operation for FocusAgain {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn std::any::Any) {
        if let Some(field) = traversable(state) {
            if self.seen == self.field {
                field.focus_again();
            }
            self.seen += 1;
        }
    }
}
