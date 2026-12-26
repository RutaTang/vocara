//! The keyboard on the app's controls: the one mechanism behind every
//! button, menu, slider, fader and knob that can be reached and used without
//! the pointer.
//!
//! A control that takes keys is a [`stop`]: the shared button
//! (`widgets::button`) is one, and so is whatever is built from it; a slider,
//! a fader or a knob is one that takes [`Steps`]. Tab and ⇧Tab move the
//! keyboard's focus from one to the next (`focus_traversal`, among the text
//! fields as they come), and what has it shows a ring. It is the keyboard's
//! alone:
//!
//! - The ring goes at the next press of the pointer, wherever that comes
//!   down, and a click gives none.
//! - Space and Return press what has it; Escape takes it away, where no
//!   dialog, menu or layer over the page is up, which that key closes, and Tab
//!   goes on from there. A slider has nothing to press, so Space there is
//!   still the page's: Play. A button that greys under the key that pressed it
//!   (Zoom in, at its limit) keeps the ring, and the key does nothing.
//! - Without it a control takes no key at all, so every shortcut of a page
//!   (Space: Play) stays what it is until a ring shows, and the pointer over
//!   a control never makes the arrow keys its own.
//! - A key held down presses once: its repeats do nothing. The guards against
//!   a double click (`last_press`, `just_placed`) are about clicks and hold no
//!   key.
//!
//! One thing in the window has the keyboard: a stop, a text field, or
//! nothing ([`At`]). A field that takes the focus takes the ring away, by
//! whatever way it came to it ([`typing`]). What comes up over the page and
//! holds the keyboard (a dialog, a menu, the note editor) takes the ring off
//! what it covers, and gives it back as it goes, unless the pointer was
//! pressed meanwhile ([`Scope`]).
//!
//! The ring is a control's, not a widget's. iced matches the widgets of one
//! view with the next's by their place and their kind, so a control that is
//! built another way after its press, or has another before it in its row, is
//! a new widget, and in its old place is one that is something else. Where
//! that can be, the control has a name ([`Control::named`]), and the ring goes
//! where the name does: Record to Stop, a clip along the lane, the button that
//! folds a panel to the strip that unfolds it. Without one it would be gone,
//! or on what came into its place, and the next Space would play the song or
//! press what nobody chose.
//!
//! Whether Tab stops on controls at all is the system's setting on macOS
//! (System Settings, Keyboard, "Keyboard navigation"), read when the app
//! starts and again each time its window comes to the front; without it Tab
//! goes between text fields, as in any Mac app. The arrow keys on cards and in
//! menus, and the keys of a control that has the ring, do not depend on it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::operation::Focusable;
use iced::advanced::widget::{tree, Id, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::keyboard::{self, key::Named};
use iced::{
    mouse, window, Background, Border, Color, Element, Event, Length, Rectangle, Renderer, Size,
    Theme, Vector,
};

use super::focus_traversal::Traversable;
use super::gesture::tap_time;
use super::keyboard_back::LetGo;
use super::last_press::pressed;
use super::typed_value::Ask;
use crate::ui::core::theme::{radius, Studio};

// ------------------------------------------------------- who has the keyboard

/// What in the window has the keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum At {
    #[default]
    Nothing,
    /// The stop of this number, which shows the ring.
    Stop(u64),
    /// A text field; which time one took the focus.
    Field(u64),
}

/// What had the ring until something came up over it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Covered {
    /// The stop of this number.
    Stop(u64),
    /// The one of these names: the widget it was is gone meanwhile.
    Named(Names),
}

/// What a stop is called, and what its ring goes to once nothing is called
/// that ([`Control::named`], [`Control::or`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Names {
    own: Option<Id>,
    heir: Option<Id>,
}

impl Names {
    fn some(&self) -> Option<&Self> {
        (self.own.is_some() || self.heir.is_some()).then_some(self)
    }

    /// Its own first.
    fn each(&self) -> impl Iterator<Item = &Id> {
        self.own.iter().chain(&self.heir)
    }
}

/// What a scope took the ring off as it came up.
#[derive(Debug)]
struct Taken {
    scope: u64,
    from: Covered,
}

/// Where Tab goes on from while nothing has the ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// Where the ring was: what had it left the window with it.
    Place,
    /// The stop of this number, which Escape took it from.
    Stop(u64),
}

/// What the ring goes to, once a view has it.
#[derive(Debug)]
struct Sought {
    names: Names,
    /// The frame by which it is there, or it is gone.
    frame: Option<Instant>,
}

impl Sought {
    /// Whether it may be there yet, with `event`.
    fn may_come(&self, event: &Event) -> bool {
        let Some(frame) = self.frame else {
            return true;
        };
        matches!(event, Event::Window(window::Event::RedrawRequested(now)) if *now == frame)
    }
}

#[derive(Debug)]
struct Ring {
    at: At,
    /// The last number given to a stop, a scope or a field's focus.
    numbers: u64,
    /// What the scopes that came up took the ring off.
    taken: Vec<Taken>,
    /// Those whose scope has gone since: the last that is there still has the
    /// ring again.
    back: Vec<Covered>,
    /// What a field was given the focus over (a dialog's, as it opens: before
    /// the dialog's scope has had an event to take the ring by), or what had the
    /// ring until the menu that opened the dialog took it, or what it goes to
    /// next. The last that is there still, as in `back`.
    left: Vec<Covered>,
    from: Option<Origin>,
    sought: Option<Sought>,
    /// How many presses of the pointer the window has had.
    presses: u64,
    /// Why what is being handed an event takes no input, if it takes none.
    unheard: Option<Unheard>,
    /// Whether it lies in a scope that Escape closes.
    closes: bool,
    /// How what it lies in is lined up, if the arrow keys go along that.
    along: Option<Along>,
    /// The stop whose Return asks for the field its value is typed in, until
    /// that comes up ([`takes_asked`]).
    asks: Option<u64>,
    /// Whether Tab stops on controls ([`navigates`]).
    navigates: bool,
}

thread_local! {
    static RING: RefCell<Ring> = const { RefCell::new(Ring {
        at: At::Nothing,
        numbers: 0,
        taken: Vec::new(),
        back: Vec::new(),
        left: Vec::new(),
        from: None,
        sought: None,
        presses: 0,
        unheard: None,
        closes: false,
        along: None,
        asks: None,
        navigates: true,
    }) };
}

impl Ring {
    /// Something has the keyboard now, or the pointer: nothing is given it
    /// back, and Tab goes on from what has it.
    fn settle(&mut self) {
        self.back.clear();
        self.left.clear();
        self.from = None;
        self.sought = None;
        self.asks = None;
    }

    /// The stop `number`, called `names`, is a stop no more, or is another now.
    fn lost(&mut self, number: u64, names: &Names) {
        let names = names.some();
        if self.at == At::Stop(number) {
            self.at = At::Nothing;
            self.from = Some(Origin::Place);
            let sought = |names| Sought { names, frame: None };
            self.sought = names.cloned().map(sought);
        }
        if self.from == Some(Origin::Stop(number)) {
            self.from = Some(Origin::Place);
        }
        // Whether it is to have the ring again under its name, if at all.
        let keep = |from: &mut Covered| {
            if *from == Covered::Stop(number) {
                let Some(names) = names else {
                    return false;
                };
                *from = Covered::Named(names.clone());
            }
            true
        };
        let had = self.taken.len() + self.back.len();
        self.taken.retain_mut(|taken| keep(&mut taken.from));
        self.back.retain_mut(keep);
        self.left.retain_mut(keep);
        if self.taken.len() + self.back.len() < had {
            self.from = Some(Origin::Place);
        }
    }
}

fn number() -> u64 {
    RING.with_borrow_mut(|ring| {
        ring.numbers += 1;
        ring.numbers
    })
}

/// [`RING`], unless the thread is ending: a widget's state may be dropped
/// after it.
fn ending(f: impl FnOnce(&mut Ring)) {
    let _ = RING.try_with(|ring| f(&mut ring.borrow_mut()));
}

/// Whether Tab stops on controls, not on text fields alone (see the module
/// docs).
pub fn navigates() -> bool {
    RING.with_borrow(|ring| ring.navigates)
}

/// Reads the system's setting: once the app's window has opened, and again
/// each time it comes to the front ([`saw`]). Until then Tab stops on
/// controls.
pub fn read_setting() {
    let navigates = vocara_services::keyboard_navigation::enabled();
    RING.with_borrow_mut(|ring| ring.navigates = navigates);
}

/// Tab stops on controls or does not, whatever the system says.
#[cfg(test)]
pub(crate) fn set_navigates(navigates: bool) {
    RING.with_borrow_mut(|ring| ring.navigates = navigates);
}

/// Whether something shows the ring.
pub fn shows() -> bool {
    RING.with_borrow(|ring| matches!(ring.at, At::Stop(_)))
}

/// Whether what had the ring left the window with it, and nothing has had it
/// since.
pub fn vanished() -> bool {
    RING.with_borrow(|ring| ring.from == Some(Origin::Place))
}

/// The names of what the ring is to go to, the first there is, of which a
/// widget that is there with `event` is told: until the end of the first frame
/// since it was lost.
pub fn sought(event: &Event) -> Vec<Id> {
    RING.with_borrow_mut(|ring| {
        let Some(sought) = ring.sought.as_mut().filter(|_| ring.unheard.is_none()) else {
            return Vec::new();
        };
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            sought.frame.get_or_insert(*now);
        }
        let here = sought.may_come(event);
        let names = sought.names.each().filter(|_| here);
        names.cloned().collect()
    })
}

/// What is named `name` is to have the ring, if it is there by the next frame.
pub fn give(name: impl Into<Id>) {
    RING.with_borrow_mut(|ring| {
        ring.settle();
        ring.at = At::Nothing;
        let names = Names {
            own: Some(name.into()),
            heir: None,
        };
        ring.sought = Some(Sought { names, frame: None });
    });
}

/// Nothing has the ring (the window is another, a new app's), nor had it.
pub fn forget() {
    RING.with_borrow_mut(|ring| {
        ring.at = At::Nothing;
        ring.taken.clear();
        ring.settle();
    });
}

/// Takes in `event` before any widget has it (the app's root does,
/// `held_modifiers::track`): what takes the ring away ([`let_go`]), and the
/// window coming to the front, when the system's setting may be another.
/// Whether the ring went.
pub fn saw(event: &Event) -> bool {
    if matches!(event, Event::Window(window::Event::Focused)) {
        read_setting();
    }
    let_go(event)
}

/// Takes the ring away if `event` is a press of the pointer: whether it did.
/// Each stop asks it too, so that one in a tree without the app's root (a
/// test's) lets go as well.
fn let_go(event: &Event) -> bool {
    if matches!(event, Event::Keyboard(keyboard::Event::KeyPressed { .. })) {
        RING.with_borrow_mut(|ring| ring.left.clear());
    }
    if !matches!(pressed(event), Some((_, true))) {
        return false;
    }
    RING.with_borrow_mut(|ring| {
        ring.presses += 1;
        ring.taken.clear();
        ring.settle();
        let shown = matches!(ring.at, At::Stop(_));
        if shown {
            ring.at = At::Nothing;
        }
        shown
    })
}

/// Why something takes no input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unheard {
    /// A page that another slides in over.
    Covered,
    /// A page sliding out, a dialog fading.
    Leaving,
}

/// Hands an event to what takes no input, which draws as it was: nothing in it
/// has the ring or takes it away.
pub fn unheard<R>(why: Unheard, f: impl FnOnce() -> R) -> R {
    let before = RING.with_borrow_mut(|ring| ring.unheard.replace(why));
    let r = f();
    RING.with_borrow_mut(|ring| ring.unheard = before);
    r
}

fn is_unheard() -> bool {
    RING.with_borrow(|ring| ring.unheard.is_some())
}

/// That a text field has the focus, for as long as it is kept: while a field
/// has it, no control does.
#[derive(Debug)]
pub struct Typing(u64);

/// A text field takes the focus now.
pub fn typing() -> Rc<Typing> {
    let n = number();
    RING.with_borrow_mut(|ring| {
        let left = match (ring.at, ring.sought.take()) {
            (At::Stop(stop), _) => vec![Covered::Stop(stop)],
            _ if !ring.back.is_empty() => std::mem::take(&mut ring.back),
            (_, Some(sought)) => vec![Covered::Named(sought.names)],
            _ => std::mem::take(&mut ring.left),
        };
        ring.settle();
        ring.left = left;
        ring.at = At::Field(n);
    });
    Rc::new(Typing(n))
}

impl Drop for Typing {
    fn drop(&mut self) {
        ending(|ring| {
            if ring.at == At::Field(self.0) {
                ring.at = At::Nothing;
            }
        });
    }
}

/// A scope of the keyboard's (`focus_traversal::focus_scope`), in the widget
/// tree: a page, a dialog, a menu. As it comes up it takes the ring off what
/// lies outside it, and what had it has it again once it is gone.
#[derive(Debug)]
pub struct Scope {
    number: u64,
    entered: bool,
    left: bool,
}

impl Drop for Scope {
    fn drop(&mut self) {
        self.leave();
    }
}

impl Scope {
    /// It is gone: what it took the ring off has it again.
    fn leave(&self) {
        ending(|ring| {
            let mine = |taken: &mut Taken| taken.scope == self.number;
            let mine = ring.taken.extract_if(.., mine).map(|taken| taken.from);
            ring.back.extend(mine);
        });
    }

    /// It is handed an event: the page it is may be on its way out, and what
    /// is under it need not wait for the ring until it has slid. Whether it
    /// was the first since: nothing in it has the ring any more.
    pub fn leaves(&mut self) -> bool {
        let leaves = RING.with_borrow(|ring| ring.unheard == Some(Unheard::Leaving)) && !self.left;
        if leaves {
            self.left = true;
            self.leave();
        }
        leaves
    }

    /// One that comes up now.
    pub fn comes_up() -> Self {
        Self {
            number: number(),
            entered: false,
            left: false,
        }
    }

    /// It is handed an event: on the first, it has come up, and takes the
    /// ring if that is not in it, nor is to go to something there. `has` says
    /// whether the stop of a name is in it, or the one with the ring. Whether
    /// it took it.
    pub fn enter(&mut self, event: &Event, mut has: impl FnMut(Option<&Id>) -> bool) -> bool {
        if self.entered || is_unheard() {
            return false;
        }
        self.entered = true;
        // What a menu that has just gone gives back, this one, which it
        // opened, takes in turn; and the field in it may have the focus
        // already.
        let given = RING.with_borrow_mut(|ring| match ring.at {
            At::Field(_) => std::mem::take(&mut ring.back),
            _ => Vec::new(),
        });
        give_back(event);
        let (at, left, sought) = RING.with_borrow_mut(|ring| {
            let left = std::mem::take(&mut ring.left);
            (ring.at, left, ring.sought.take())
        });
        if matches!(at, At::Stop(_)) && has(None) {
            return false;
        }
        // A page come back to has it at once where it had it before, while the
        // one that took it off there slides out.
        let named = |taken: &Taken| match &taken.from {
            Covered::Named(names) => Some((taken.scope, names.clone())),
            Covered::Stop(_) => None,
        };
        let covered: Vec<_> =
            RING.with_borrow(|ring| ring.taken.iter().filter_map(named).collect());
        let mut here = |names: &Names| names.each().any(|name| has(Some(name)));
        if let Some((scope, names)) = covered.into_iter().rfind(|(_, names)| here(names)) {
            RING.with_borrow_mut(|ring| {
                ring.taken.retain(|taken| taken.scope != scope);
                ring.at = At::Nothing;
                ring.sought = Some(Sought { names, frame: None });
            });
            return false;
        }
        let from = match (at, sought) {
            (At::Stop(stop), _) => vec![Covered::Stop(stop)],
            (At::Field(_), _) if given.is_empty() => left,
            (At::Field(_), _) => given,
            // Pressed, it is another widget at once with what it brought up,
            // or gone with its page, which has it again on the way back.
            (At::Nothing, Some(sought)) if here(&sought.names) => {
                RING.with_borrow_mut(|ring| ring.sought = Some(sought));
                return false;
            }
            (At::Nothing, Some(sought)) => vec![Covered::Named(sought.names)],
            (At::Nothing, None) => Vec::new(),
        };
        RING.with_borrow_mut(|ring| {
            // What waits to have it again, should that not be there, is under
            // this one now.
            let scope = self.number;
            let all = std::mem::take(&mut ring.back).into_iter().chain(from);
            let had = ring.taken.len();
            (ring.taken).extend(all.map(|from| Taken { scope, from }));
            let took = ring.taken.len() > had;
            if took && matches!(ring.at, At::Stop(_)) {
                ring.at = At::Nothing;
            }
            took
        })
    }

    /// Hands an event to what is in it; `closes` where Escape closes it, so
    /// that a control in it leaves that key alone.
    pub fn hand_down<R>(closes: bool, f: impl FnOnce() -> R) -> R {
        let before = RING.with_borrow_mut(|ring| {
            let before = ring.closes;
            ring.closes |= closes;
            before
        });
        let r = f();
        RING.with_borrow_mut(|ring| ring.closes = before);
        r
    }
}

/// How controls that are one stop of Tab's lie (`focus_traversal::row_of`,
/// `focus_traversal::column_of`, `focus_traversal::strip_of`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Along {
    /// Side by side, the next such row under them.
    Row,
    /// Under one another, the next such column under them.
    Column,
    /// Under one another, the next such column beside them: a row on its side.
    Strip,
}

impl Along {
    /// `key` is none of a slider's among them. The arrow keys along them always
    /// go on, and the two others are the slider's. In a row and in a strip it has
    /// no more: Home and End go to the ends from a slider too, as from what lies
    /// beside it. (Home, to get back to the start of a take's header, had
    /// silenced the take from its fader.)
    fn goes_on(self, key: &keyboard::Key) -> bool {
        let keyboard::Key::Named(key) = key else {
            return false;
        };
        match self {
            Self::Row => !matches!(key, Named::ArrowUp | Named::ArrowDown),
            Self::Column => matches!(key, Named::ArrowUp | Named::ArrowDown),
            Self::Strip => !matches!(key, Named::ArrowLeft | Named::ArrowRight),
        }
    }

    /// Hands an event to what lies so.
    pub fn hand_down<R>(self, f: impl FnOnce() -> R) -> R {
        let before = RING.with_borrow_mut(|ring| ring.along.replace(self));
        let r = f();
        RING.with_borrow_mut(|ring| ring.along = before);
        r
    }
}

/// Gives the ring back to what had it before a scope that is gone took it, if
/// nothing has it now, as a widget that is there with `event` asks. Whether
/// something has it again, or is to by the next frame.
pub fn give_back(event: &Event) -> bool {
    RING.with_borrow_mut(|ring| {
        if ring.unheard.is_some() || ring.back.is_empty() {
            return false;
        }
        if ring.at != At::Nothing {
            ring.back.clear();
            return false;
        }
        // What has just lost it goes before what lost it to a scope, if it is
        // there under its name: a picker's row is not, once the picker is gone,
        // and what opened that has the ring.
        if ring.sought.as_ref().is_some_and(|it| it.may_come(event)) {
            return true;
        }
        ring.sought = None;
        match ring.back.pop() {
            Some(Covered::Stop(stop)) => {
                ring.back.clear();
                ring.at = At::Stop(stop);
                ring.from = None;
            }
            Some(Covered::Named(names)) => {
                ring.sought = Some(Sought { names, frame: None });
            }
            None => {}
        }
        true
    })
}

/// Whether the stop `number`, which has the ring, asked for the field its value
/// is typed in: once. The ring keeps it, not the two widgets, whose view may be
/// another by the time the field's is asked: that Return ends a run of the arrow
/// keys, and saves what they set.
pub(super) fn takes_asked(number: u64) -> bool {
    RING.with_borrow_mut(|ring| {
        let asks = ring.at == At::Stop(number) && ring.asks == Some(number);
        if asks {
            ring.asks = None;
        }
        asks
    })
}

/// A stop that had the ring, which something it opened for a moment (the
/// field its value is typed in) gives it back to, unless the pointer was
/// pressed meanwhile.
#[derive(Debug, Clone, Copy)]
pub struct Held {
    stop: u64,
    presses: u64,
}

/// What has the ring now.
pub fn held() -> Option<Held> {
    RING.with_borrow(|ring| match ring.at {
        At::Stop(stop) => Some(Held {
            stop,
            presses: ring.presses,
        }),
        _ => None,
    })
}

impl Held {
    pub fn again(self) {
        RING.with_borrow_mut(|ring| {
            if ring.at == At::Nothing && ring.presses == self.presses {
                ring.at = At::Stop(self.stop);
                ring.left.clear();
            }
        });
    }
}

// ------------------------------------------------------------------- a stop

/// Which way a key takes a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// A fine step up or down: an arrow key.
    Up,
    Down,
    /// A coarse one: an arrow key with ⇧, Page Up or Page Down.
    FarUp,
    FarDown,
    /// The least and the most it can be: Home and End.
    Least,
    Most,
}

/// The step a key press asks for: right and up go up. None with any modifier
/// but ⇧, which are other shortcuts'.
fn step(key: &keyboard::Key, modifiers: keyboard::Modifiers) -> Option<Step> {
    if modifiers.control() || modifiers.alt() || modifiers.logo() {
        return None;
    }
    toward(key, modifiers.shift())
}

fn toward(key: &keyboard::Key, far: bool) -> Option<Step> {
    match key {
        keyboard::Key::Named(Named::ArrowRight | Named::ArrowUp) => {
            Some(if far { Step::FarUp } else { Step::Up })
        }
        keyboard::Key::Named(Named::ArrowLeft | Named::ArrowDown) => {
            Some(if far { Step::FarDown } else { Step::Down })
        }
        keyboard::Key::Named(Named::PageUp) => Some(Step::FarUp),
        keyboard::Key::Named(Named::PageDown) => Some(Step::FarDown),
        keyboard::Key::Named(Named::Home) => Some(Step::Least),
        keyboard::Key::Named(Named::End) => Some(Step::Most),
        _ => None,
    }
}

/// What a step sends: from the values of all the [`Steps`]' axes.
type OnChange<'a, M> = Box<dyn Fn(&[f64]) -> M + 'a>;

/// A value that keys move: what a slider, a fader or a knob does with them
/// while it has the ring. Each step is sent as a drag's moves are, and the run
/// of them ends as a drag does, once ([`RUN_END`]).
pub struct Steps<'a, M> {
    /// The value, or the three of a handle that moves in a plane
    /// ([`Steps::plane`]).
    axes: Vec<Axis<'a>>,
    on_change: OnChange<'a, M>,
    on_end: Option<M>,
}

/// One value, and where a step takes it.
pub struct Axis<'a> {
    value: f64,
    next: Box<dyn Fn(f64, Step) -> f64 + 'a>,
}

impl<'a> Axis<'a> {
    pub fn new(value: f64, next: impl Fn(f64, Step) -> f64 + 'a) -> Self {
        Self {
            value,
            next: Box::new(next),
        }
    }
}

/// How long after the last key of a run the value is saved: the run is over.
/// Long enough to press the next key of one unhurriedly, short enough that a
/// value stepped to is saved by the time one looks for it.
pub const RUN_END: Duration = Duration::from_millis(600);

/// A key whose release never came (the window lost it) holds up a run's end
/// for this long and no more. A key held down repeats far sooner.
const HELD_AT_MOST: Duration = Duration::from_secs(3);

impl<'a, M> Steps<'a, M> {
    /// `value`, from which `next` says where a key takes it.
    pub fn new(
        value: f64,
        next: impl Fn(f64, Step) -> f64 + 'a,
        on_change: impl Fn(f64) -> M + 'a,
    ) -> Self {
        Self {
            axes: vec![Axis::new(value, next)],
            on_change: Box::new(move |values| on_change(values[0])),
            on_end: None,
        }
    }

    /// What is dragged in a plane, and has a third value (an EQ band: its
    /// gain, its frequency and its width): ↑, ↓ and the keys that go far move
    /// `up`, ← and → `across`, and ⌥↑ and ⌥↓ `third`. All three are sent at
    /// each step, in that order.
    pub fn plane(
        up: Axis<'a>,
        across: Axis<'a>,
        third: Axis<'a>,
        on_change: impl Fn([f64; 3]) -> M + 'a,
    ) -> Self {
        Self {
            axes: vec![up, across, third],
            on_change: Box::new(move |values| on_change([values[0], values[1], values[2]])),
            on_end: None,
        }
    }

    /// Every arrow key moves one of its values.
    fn takes_every_arrow(&self) -> bool {
        self.axes.len() > 1
    }

    /// Which of its values a key press moves, and how: none by those that go
    /// on to the control beside it, where there is a way past it by them.
    fn asked(&self, key: &keyboard::Key, modifiers: keyboard::Modifiers) -> Option<(usize, Step)> {
        let along = RING.with_borrow(|ring| ring.along);
        let goes_on = along.is_some_and(|along| along.goes_on(key));
        if goes_on && !self.takes_every_arrow() {
            return None;
        }
        self.moved(key, modifiers)
    }

    fn moved(&self, key: &keyboard::Key, modifiers: keyboard::Modifiers) -> Option<(usize, Step)> {
        use Named::{ArrowDown, ArrowLeft, ArrowRight, ArrowUp};
        if self.axes.len() == 1 {
            return step(key, modifiers).map(|step| (0, step));
        }
        let keyboard::Key::Named(named) = key else {
            return None;
        };
        if modifiers.alt() {
            return (matches!(named, ArrowUp | ArrowDown)
                && !modifiers.control()
                && !modifiers.logo())
            .then(|| toward(key, modifiers.shift()))
            .flatten()
            .map(|step| (2, step));
        }
        let across = matches!(named, ArrowLeft | ArrowRight);
        step(key, modifiers).map(|step| (usize::from(across), step))
    }

    /// `value` from `least` to `most`, by `fine` or `coarse` a key. A step
    /// lands on a multiple of its size, as a value typed or read would be: a
    /// level a drag left at −8.73 dB goes to −8.5, then −8.0.
    pub fn even(
        value: f64,
        (least, most): (f64, f64),
        (fine, coarse): (f64, f64),
        on_change: impl Fn(f64) -> M + 'a,
    ) -> Self {
        Self::new(value, even(least, most, fine, coarse), on_change)
    }

    /// [`Self::even`] in steps of a hundredth and a tenth of the way from
    /// `least` to `most`, rounded down to a 1, a 2 or a 5 of its place, and
    /// none finer than `shown` says a value's readout shows: a key that
    /// changes nothing one can read looks like one that does nothing.
    pub fn by_range(
        value: f64,
        (least, most): (f64, f64),
        shown: impl Fn(f64) -> f64 + 'a,
        on_change: impl Fn(f64) -> M + 'a,
    ) -> Self {
        Self::new(value, by_range(least, most, shown), on_change)
    }

    /// What it sends once a run of keys that changed it is over (a drag's
    /// release).
    pub fn on_end(mut self, message: M) -> Self {
        self.on_end = Some(message);
        self
    }
}

/// Where a key takes a value from `least` to `most` in steps of `fine` or
/// `coarse` ([`Steps::even`]).
pub fn even(least: f64, most: f64, fine: f64, coarse: f64) -> impl Fn(f64, Step) -> f64 {
    move |value, step| {
        // Within a thousandth of a step it is on it already.
        let up = |by: f64| ((value / by + 1e-3).floor() + 1.0) * by;
        let down = |by: f64| ((value / by - 1e-3).ceil() - 1.0) * by;
        let to = match step {
            Step::Up => up(fine),
            Step::Down => down(fine),
            Step::FarUp => up(coarse),
            Step::FarDown => down(coarse),
            Step::Least => least,
            Step::Most => most,
        };
        // Three steps of a tenth are 0.3, not 0.30000000000000004.
        ((to * 1e9).round() / 1e9).clamp(least, most)
    }
}

/// Where a key takes a value from `least` to `most` that moves by itself (a
/// playhead): `fine` or `coarse` from where it is. Taken to a whole step, it
/// would go back no further than the one it has just passed.
pub fn from_there(least: f64, most: f64, fine: f64, coarse: f64) -> impl Fn(f64, Step) -> f64 {
    move |value, step| {
        let to = match step {
            Step::Up => value + fine,
            Step::Down => value - fine,
            Step::FarUp => value + coarse,
            Step::FarDown => value - coarse,
            Step::Least => least,
            Step::Most => most,
        };
        to.clamp(least, most)
    }
}

/// Where a key takes a value from `least` to `most` ([`Steps::by_range`]).
pub fn by_range(least: f64, most: f64, shown: impl Fn(f64) -> f64) -> impl Fn(f64, Step) -> f64 {
    let hundredth = round_step((most - least) / 100.0);
    move |value, step| {
        // Just under a value that a step down from it leaves: 10 ms goes to
        // 9.5, not to 9.
        let from = match step {
            Step::Down | Step::FarDown => value - value.abs() * 1e-6,
            _ => value + value.abs() * 1e-6,
        };
        let fine = hundredth.max(shown(from));
        even(least, most, fine, (10.0 * hundredth).max(fine))(value, step)
    }
}

/// The 1, 2 or 5 of its place at or under `step`: 0.48 gives 0.2.
fn round_step(step: f64) -> f64 {
    // (Written out, so that a step is the number it reads as.)
    let place = step.log10().floor() as i32;
    let of = |digit: f64| {
        if place < 0 {
            digit / 10f64.powi(-place)
        } else {
            digit * 10f64.powi(place)
        }
    };
    [5.0, 2.0, 1.0]
        .into_iter()
        .map(of)
        .find(|round| *round <= step * (1.0 + 1e-9))
        .unwrap_or(step)
}

/// A run of keys that has moved a value and not ended.
#[derive(Debug, Clone, Copy)]
struct Run {
    /// When its last key went down, repeated or came up.
    at: Instant,
    /// Whether that key is down.
    held: bool,
}

impl Run {
    fn ends(&self) -> Instant {
        self.at + if self.held { HELD_AT_MOST } else { RUN_END }
    }
}

/// What a stop is to the arrow keys of the page it lies on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    /// Nothing: Tab reaches it.
    #[default]
    Control,
    /// One of a grid of cards, which the arrow keys move between
    /// (`focus_traversal::card_grid`).
    Card,
}

/// A stop's state in the widget tree.
#[derive(Debug)]
pub struct State {
    number: u64,
    names: Names,
    leaves: Option<Leaves>,
    /// Whether it does anything now: a disabled control is passed over.
    enabled: bool,
    place: Place,
    /// Whether arrow keys move its value, and whether every one does.
    slides: bool,
    takes_every_arrow: bool,
    /// Whether it is the one of its group that Tab comes to.
    current: bool,
    radius: f32,
    /// Its ring lies along the inside of its edge.
    inside: bool,
    /// The value its keys have moved to since the last view, which may not
    /// have come round yet: two keys in one frame are two steps.
    reached: Option<Vec<f64>>,
    run: Option<Run>,
    /// Whether something in it had the ring when it last said so
    /// ([`Stop::on_ring_within`]).
    within: bool,
}

impl State {
    fn new() -> Self {
        Self {
            number: number(),
            names: Names::default(),
            leaves: None,
            enabled: false,
            place: Place::Control,
            slides: false,
            takes_every_arrow: false,
            current: false,
            radius: radius::CONTROL,
            inside: false,
            reached: None,
            run: None,
            within: false,
        }
    }

    pub fn has_ring(&self) -> bool {
        RING.with_borrow(|ring| ring.at == At::Stop(self.number))
    }

    pub fn take_ring(&self) {
        RING.with_borrow_mut(|ring| {
            ring.at = At::Stop(self.number);
            ring.settle();
        });
    }

    /// The ring is taken from it, if it has it: Tab goes on from here.
    fn leave(&self) {
        RING.with_borrow_mut(|ring| {
            if ring.at == At::Stop(self.number) {
                ring.at = At::Nothing;
                ring.from = Some(Origin::Stop(self.number));
            }
        });
    }

    /// Whether Tab goes on from here, though it has no ring.
    pub fn was_left(&self) -> bool {
        RING.with_borrow(|ring| ring.from == Some(Origin::Stop(self.number)))
    }

    pub(super) fn number(&self) -> u64 {
        self.number
    }

    pub fn is_named(&self, name: &Id) -> bool {
        self.names.own.as_ref() == Some(name)
    }

    pub fn let_go(&self) {
        RING.with_borrow_mut(|ring| {
            if ring.at == At::Stop(self.number) {
                ring.at = At::Nothing;
            }
        });
    }

    pub fn place(&self) -> Place {
        self.place
    }

    pub fn slides(&self) -> bool {
        self.slides
    }

    pub fn takes_every_arrow(&self) -> bool {
        self.takes_every_arrow
    }

    pub fn is_current(&self) -> bool {
        self.current
    }

    /// Whether the ring lies along the inside of its edge, where there is no
    /// room round it.
    pub fn is_inside(&self) -> bool {
        self.inside
    }

    /// The corner radius of what the ring goes round.
    pub fn radius(&self) -> f32 {
        self.radius
    }
}

/// Nothing in `tree` has the ring: what it is for is another thing now, though
/// its widgets are kept.
pub fn let_go_in(tree: &Tree) {
    if tree.tag == tree::Tag::of::<State>() {
        tree.state.downcast_ref::<State>().let_go();
    }
    tree.children.iter().for_each(let_go_in);
}

/// Whether the control in `tree`, the first stop there, has the ring.
pub fn has_ring_on(tree: &Tree) -> bool {
    fn first(tree: &Tree) -> Option<bool> {
        if tree.tag == tree::Tag::of::<State>() {
            return Some(tree.state.downcast_ref::<State>().has_ring());
        }
        tree.children.iter().find_map(first)
    }
    shows() && first(tree).unwrap_or_default()
}

/// Whether something in `tree` has the ring.
pub fn has_ring_in(tree: &Tree) -> bool {
    let here =
        tree.tag == tree::Tag::of::<State>() && tree.state.downcast_ref::<State>().has_ring();
    here || tree.children.iter().any(has_ring_in)
}

impl Drop for State {
    fn drop(&mut self) {
        ending(|ring| ring.lost(self.number, &self.names));
    }
}

impl Traversable for State {
    fn is_field(&self) -> bool {
        false
    }

    fn can_focus(&self) -> bool {
        self.enabled
    }

    fn is_focused(&self) -> bool {
        self.has_ring()
    }

    fn focus_by_traversal(&mut self) {
        self.take_ring();
    }

    fn unfocus_by_traversal(&mut self) {
        State::let_go(self);
    }

    /// Never to a question: what covers a stop gives the ring back itself
    /// ([`Scope`]).
    fn let_go(&self) -> Option<LetGo> {
        None
    }

    fn focus_again(&mut self) {
        self.take_ring();
    }
}

/// For iced's own operations: a field focused by its id takes the focus from
/// everything else in the window, and a card is given it by its own.
impl Focusable for State {
    fn is_focused(&self) -> bool {
        self.has_ring()
    }

    fn focus(&mut self) {
        self.take_ring();
    }

    fn unfocus(&mut self) {
        RING.with_borrow_mut(|ring| {
            if ring.at == At::Stop(self.number) {
                ring.at = At::Nothing;
                ring.left = vec![Covered::Stop(self.number)];
            }
        });
    }
}

/// The keys that delete what has the ring, asked first ([`Stop::key`]): ⌫, and
/// ⌦ on a keyboard that has it.
pub const DELETE_KEYS: [Named; 2] = [Named::Backspace, Named::Delete];

/// What Space and Return do to a stop.
type OnPress<'a, M> = Box<dyn Fn(&mut Shell<'_, M>) + 'a>;

/// See [`stop`].
pub struct Stop<'a, M> {
    content: Element<'a, M>,
    on_press: Option<OnPress<'a, M>>,
    steps: Option<Steps<'a, M>>,
    keys: Vec<(Vec<Named>, M)>,
    place: Place,
    name: Option<Id>,
    radius: f32,
    tells: Option<Rc<Cell<bool>>>,
    types: Option<Ask>,
    within: Option<Box<dyn Fn(bool) -> M + 'a>>,
    rests: bool,
    reads: bool,
}

/// `content`, a control, as a stop of the keyboard's (see the module docs):
/// it does nothing by itself, and is passed over, until it is told what
/// [`press`](Stop::press) or [`steps`](Stop::steps) do.
pub fn stop<'a, M>(content: impl Into<Element<'a, M>>) -> Stop<'a, M> {
    Stop {
        content: content.into(),
        on_press: None,
        steps: None,
        keys: Vec::new(),
        place: Place::Control,
        name: None,
        radius: radius::CONTROL,
        tells: None,
        types: None,
        within: None,
        rests: false,
        reads: false,
    }
}

impl<'a, M> Stop<'a, M> {
    /// Space and Return send `messages`, as a click on it does; none, and it
    /// is disabled.
    pub fn press(self, messages: Vec<M>) -> Self
    where
        M: Clone + 'a,
    {
        if messages.is_empty() {
            return self;
        }
        self.press_with(move |shell| {
            for message in &messages {
                shell.publish(message.clone());
            }
        })
    }

    /// Space and Return do `on_press`.
    pub fn press_with(mut self, on_press: impl Fn(&mut Shell<'_, M>) + 'a) -> Self {
        self.on_press = Some(Box::new(on_press));
        self
    }

    /// The arrow keys, Page Up and Down, Home and End move its value. Space
    /// stays the page's.
    pub fn steps(mut self, steps: Steps<'a, M>) -> Self {
        self.steps = Some(steps);
        self
    }

    /// It has the ring and does nothing with it, as a click on it does not: the
    /// keys go on from it to what is in it, and to others like it (the Master's
    /// header, under those that select their track).
    pub fn rests(mut self) -> Self {
        self.rests = true;
        self
    }

    /// It is read, and does nothing: what it lies in has its keys
    /// (`focus_traversal::read_by_keys`).
    pub(super) fn reads(mut self) -> Self {
        self.reads = true;
        self
    }

    /// Return asks for the field its value is typed in (`typed_value`).
    pub fn types(mut self, field: Ask) -> Self {
        self.types = Some(field);
        self
    }

    /// Any of `keys`, alone, sends `message` (⌫ on a card).
    pub fn key(mut self, keys: impl Into<Vec<Named>>, message: M) -> Self {
        self.keys.push((keys.into(), message));
        self
    }

    /// See [`Control::named`].
    pub fn named(mut self, name: impl Into<Id>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// One of a grid of cards, which arrow keys move between; `name`, by which
    /// it can be given the ring.
    pub fn card(mut self, name: impl Into<Id>) -> Self {
        self.place = Place::Card;
        self.named(name)
    }

    /// The corner radius of what the ring goes round.
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// `has` says at every frame whether it has the ring, for what shows more
    /// then (an EQ band's readout).
    pub fn tells(mut self, has: Rc<Cell<bool>>) -> Self {
        self.tells = Some(has);
        self
    }

    /// `message` says that the ring has come to something in it, and that it
    /// has gone, for what shows more then (the buttons of a card that show
    /// under the pointer).
    pub fn on_ring_within(mut self, message: impl Fn(bool) -> M + 'a) -> Self {
        self.within = Some(Box::new(message));
        self
    }

    fn tell(&self, state: &mut State) {
        let said = SAID.take().unwrap_or_default();
        let names = Names {
            own: self.name.clone().or(said.names.own),
            heir: said.names.heir,
        };
        if state.names.own != names.own {
            RING.with_borrow_mut(|ring| ring.lost(state.number, &state.names));
            state.run = None;
        }
        state.names = names;
        state.leaves = said.leaves;
        state.current = said.current;
        state.inside = self.reads;
        let does = self.on_press.is_some() || self.steps.is_some();
        state.enabled = does || self.rests || self.reads;
        state.place = self.place;
        if let Some(field) = &self.types {
            field.is_of(state.number);
        }
        let steps = self.steps.as_ref();
        state.slides = steps.is_some();
        state.takes_every_arrow = steps.is_some_and(Steps::takes_every_arrow);
        state.radius = self.radius;
    }
}

impl<M: Clone> Stop<'_, M> {
    /// Does what `event`, a key going down, asks for while it has the ring.
    /// Whether it took the key.
    fn key_down(
        &self,
        state: &mut State,
        event: &keyboard::Event,
        shell: &mut Shell<'_, M>,
    ) -> bool {
        let keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        } = event
        else {
            return false;
        };
        // Greyed under the key that pressed it, it has the ring still.
        let greyed = !state.enabled;
        let asked = self
            .steps
            .as_ref()
            .and_then(|steps| Some((steps, steps.asked(key, *modifiers)?)));
        if let Some((steps, (axis, step))) = asked {
            let mut values = (state.reached.take())
                .unwrap_or_else(|| steps.axes.iter().map(|axis| axis.value).collect());
            let from = values[axis];
            let to = (steps.axes[axis].next)(from, step);
            if to != from {
                values[axis] = to;
                shell.publish((steps.on_change)(&values));
            }
            state.reached = Some(values);
            // A key that moves nothing, at an end, keeps a run going and
            // begins none.
            if to != from || state.run.is_some() {
                state.run = Some(Run {
                    at: tap_time(),
                    held: true,
                });
            }
            shell.request_redraw();
            return true;
        }
        let keyboard::Key::Named(named) = key else {
            return false;
        };
        if !modifiers.is_empty() {
            // Its Return with another key is not what it does, nor is it the
            // default button's of the dialog it lies in.
            return *named == Named::Enter && (greyed || self.on_press.is_some());
        }
        match named {
            Named::Enter if self.types.is_some() && !greyed => {
                if !repeat {
                    RING.with_borrow_mut(|ring| ring.asks = Some(state.number));
                    shell.request_redraw();
                }
                true
            }
            Named::Space | Named::Enter => {
                let Some(on_press) = &self.on_press else {
                    return greyed;
                };
                // Held down, it is one press: what the first one opened is
                // not answered by its repeats, nor is this pressed again.
                if !repeat {
                    on_press(shell);
                    if state.leaves == Some(Leaves::Pressed) {
                        state.leave();
                        shell.request_redraw();
                    }
                }
                true
            }
            Named::Escape => {
                // What is up over the page is what Escape closes.
                if RING.with_borrow(|ring| ring.closes) {
                    return false;
                }
                if !repeat {
                    state.leave();
                    shell.request_redraw();
                }
                true
            }
            named => {
                let sent = self.keys.iter().find(|(keys, _)| keys.contains(named));
                if let (Some((_, message)), false) = (sent, repeat) {
                    shell.publish(message.clone());
                }
                sent.is_some()
            }
        }
    }

    /// Ends the run of keys once it is over: a pause after the last, or
    /// another key, which may take the control out of the window before the
    /// pause is; or the ring gone to something else, or the window's focus,
    /// which takes the keys' releases with it.
    fn end_run(&self, state: &mut State, event: &Event, shell: &mut Shell<'_, M>) {
        let Some(run) = &mut state.run else {
            return;
        };
        let over = match event {
            Event::Keyboard(keyboard::Event::KeyReleased { key, .. }) if run.held => {
                if step(key, keyboard::Modifiers::empty()).is_some() {
                    *run = Run {
                        at: tap_time(),
                        held: false,
                    };
                }
                false
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                let held = matches!(key, keyboard::Key::Named(Named::Shift | Named::Alt));
                let steps = self.steps.as_ref();
                !held && steps.is_none_or(|steps| steps.asked(key, *modifiers).is_none())
            }
            Event::Window(window::Event::Unfocused) => true,
            Event::Window(window::Event::RedrawRequested(now)) => *now >= run.ends(),
            _ => false,
        };
        let ends = run.ends();
        if over || !state.has_ring() {
            state.run = None;
            if let Some(end) = self.steps.as_ref().and_then(|steps| steps.on_end.clone()) {
                shell.publish(end);
            }
        } else {
            shell.request_redraw_at(ends);
        }
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for Stop<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        let mut state = State::new();
        self.tell(&mut state);
        tree::State::new(state)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        self.tell(state);
        // The view has come round: what the keys sent is in its value.
        state.reached = None;
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();
        let name = state.names.own.clone();
        operation.focusable(name.as_ref(), layout.bounds(), state);
        operation.custom(name.as_ref(), layout.bounds(), state);
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_mut::<State>();
        if !is_unheard() {
            if let_go(event) {
                shell.request_redraw();
            }
            self.end_run(state, event, shell);
            if state.leaves == Some(Leaves::Greyed) && !state.enabled {
                state.leave();
            }
            if let (Some(has), Event::Window(window::Event::RedrawRequested(_))) =
                (&self.tells, event)
            {
                has.set(state.enabled && state.has_ring());
            }
            if let (Some(message), Event::Window(window::Event::RedrawRequested(_))) =
                (&self.within, event)
            {
                let within = has_ring_in(&tree.children[0]);
                if std::mem::replace(&mut state.within, within) != within {
                    shell.publish(message(within));
                }
            }
            // One scrolled out of sight has no keys, though Tab goes on from
            // it: a line of the lyrics that the song had gone on past took the
            // Space that was to pause it, and went back there.
            if let Event::Keyboard(key) = event {
                if !shell.is_event_captured()
                    && state.has_ring()
                    && viewport.intersects(&layout.bounds())
                    && self.key_down(state, key, shell)
                {
                    shell.capture_event();
                    return;
                }
            }
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: Clone + 'a> From<Stop<'a, M>> for Element<'a, M> {
    fn from(stop: Stop<'a, M>) -> Self {
        Element::new(stop)
    }
}

// ------------------------------------------------- what is said of a control

/// When the ring leaves a control by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Leaves {
    /// As a key presses it.
    Pressed,
    /// As it is disabled.
    Greyed,
}

/// What a [`Control`] says of the stop in it.
#[derive(Debug, Default)]
struct Said {
    names: Names,
    leaves: Option<Leaves>,
    current: bool,
}

thread_local! {
    /// What the control whose widgets are being matched with those of the last
    /// view says of its stop, until that is come to.
    static SAID: RefCell<Option<Said>> = const { RefCell::new(None) };
}

/// See [`control`].
pub struct Control<'a, M> {
    content: Element<'a, M>,
    names: Names,
    leaves: Option<Leaves>,
    current: bool,
}

/// `content`, a control (the first stop in it), with what is to be said of it.
/// It is always built so, not only at times: it is a widget of its own.
pub fn control<'a, M>(content: impl Into<Element<'a, M>>) -> Control<'a, M> {
    Control {
        content: content.into(),
        names: Names::default(),
        leaves: None,
        current: false,
    }
}

impl<M> Control<'_, M> {
    /// If `current`, it is the one of its group that Tab comes to, not the first
    /// (`focus_traversal::column_of`): a list's selected row.
    pub fn current(mut self, current: bool) -> Self {
        self.current = current;
        self
    }

    /// Which control it is, one of its scope's alone: the ring goes where the
    /// name does, whatever widget has it in the next view, and leaves the
    /// widget when that has another. For one that can be built another way or
    /// have another place in its row while it has the ring (see the module
    /// docs), and for what takes its place.
    pub fn named(mut self, name: impl Into<Id>) -> Self {
        self.names.own = Some(name.into());
        self
    }

    /// Once it is gone, the ring goes to what is called `name`: what does the
    /// next thing there (Save, Cancel: the pencil that opens the editor again).
    pub fn or(mut self, name: impl Into<Id>) -> Self {
        self.names.heir = Some(name.into());
        self
    }

    /// If `leaves`, the ring goes as a key presses it: what it opens wants the
    /// page's keys (Sync, Space).
    pub fn leaves_as_pressed(mut self, leaves: bool) -> Self {
        self.leaves = leaves.then_some(Leaves::Pressed);
        self
    }

    /// The ring goes as it is disabled, and Space is the page's again.
    pub fn leaves_as_greyed(mut self) -> Self {
        self.leaves = Some(Leaves::Greyed);
        self
    }

    /// Says it to the stop that `f` comes to.
    fn say<R>(&self, f: impl FnOnce() -> R) -> R {
        let said = Said {
            names: self.names.clone(),
            leaves: self.leaves,
            current: self.current,
        };
        let before = SAID.replace(Some(said));
        let r = f();
        SAID.set(before);
        r
    }
}

impl<M> Widget<M, Theme, Renderer> for Control<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn children(&self) -> Vec<Tree> {
        self.say(|| vec![Tree::new(&self.content)])
    }

    fn diff(&self, tree: &mut Tree) {
        self.say(|| tree.diff_children(std::slice::from_ref(&self.content)));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, M: 'a> From<Control<'a, M>> for Element<'a, M> {
    fn from(control: Control<'a, M>) -> Self {
        Element::new(control)
    }
}

// ----------------------------------------------------------------- the ring

/// The ring's colour and width, and its gap from what it goes round. It is
/// drawn outside the control, the gap showing what lies behind, so it reads on
/// a button filled with the accent as on a clear one.
pub const RING_COLOR: Color = Studio::ACCENT_BRIGHT;
pub const RING_WIDTH: f32 = 2.0;
pub const RING_GAP: f32 = 1.0;

/// Where the ring is drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shown {
    /// What it goes round, where it is drawn on the window.
    pub around: Rectangle,
    /// The views it is scrolled in, which cut it off.
    pub clip: Rectangle,
    pub radius: f32,
    /// It lies along the inside of its edge, whatever it lies in.
    pub inside: bool,
}

impl Shown {
    /// Draws the ring over what has it: round it, or, `inside` (a menu's
    /// rows, which fill the menu from side to side), along its edge.
    pub fn draw(&self, renderer: &mut Renderer, viewport: &Rectangle, inside: bool) {
        use iced::advanced::Renderer as _;
        let out = if inside { -1.0 } else { RING_GAP + RING_WIDTH };
        let Some(clip) = self.clip.expand(out.max(0.0)).intersection(viewport) else {
            return;
        };
        let bounds = Rectangle {
            x: self.around.x - out,
            y: self.around.y - out,
            width: (self.around.width + 2.0 * out).max(0.0),
            height: (self.around.height + 2.0 * out).max(0.0),
        };
        renderer.with_layer(clip, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: Border {
                        color: RING_COLOR,
                        width: RING_WIDTH,
                        radius: (self.radius + out).max(0.0).into(),
                    },
                    ..renderer::Quad::default()
                },
                Background::Color(Color::TRANSPARENT),
            );
        });
    }
}

/// What a stop does, in tests of what is built from one.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A press of `key`.
    pub fn key(named: Named) -> Event {
        with(named, keyboard::Modifiers::empty(), false)
    }

    /// The key held down: its repeat.
    pub fn repeat(named: Named) -> Event {
        with(named, keyboard::Modifiers::empty(), true)
    }

    /// ⇧ and the key.
    pub fn shift(named: Named) -> Event {
        with(named, keyboard::Modifiers::SHIFT, false)
    }

    pub fn with(named: Named, modifiers: keyboard::Modifiers, repeat: bool) -> Event {
        let key = keyboard::Key::Named(named);
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat,
        })
    }

    /// The keys that type `text`.
    pub fn typed(text: &str) -> Vec<Event> {
        let key = |c: char| {
            let c = c.to_string();
            let key = keyboard::Key::Character(c.as_str().into());
            iced_test::simulator::press_key(key, Some(c.into()))
        };
        text.chars().map(key).collect()
    }

    pub fn up(named: Named) -> Event {
        let key = keyboard::Key::Named(named);
        Event::Keyboard(keyboard::Event::KeyReleased {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
        })
    }
}
