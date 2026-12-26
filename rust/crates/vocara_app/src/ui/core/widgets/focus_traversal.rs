//! The keyboard's way through a window: Tab and Shift+Tab move its focus to
//! the next and the previous control, the arrow keys to the card or the
//! menu's row beside the one that has it.
//!
//! [`page_scope`] and [`focus_scope`] are a route's `FocusScope`: the top
//! page, each dialog, and an overlay that holds the keyboard
//! ([`holds_keyboard`]) each wrap their content in one. Tab moves among what
//! is inside it alone and goes round at its ends: a dialog's scope looped
//! (`TraversalEdgeBehavior.closedLoop`, `showDialog`'s), a page's handed
//! the focus to the navigator's scope (`parentScope`), whose only
//! traversable route was the page again, and `HoldsKeyboard`'s scope
//! looped. With nothing focused, Tab takes the first and Shift+Tab the last
//! (`findFirstFocus`, `findLastFocus`); where what had the focus is gone (a
//! deleted card), the one after or before its place, and where Escape took the
//! ring away, the one after or before what had it. The key is the scope's (the
//! action consumed it) whether or not anything took the focus.
//!
//! Tab stops on text fields and on whatever is a stop of the keyboard's
//! (`focus_ring`: buttons, menus, sliders, cards), unless the system's
//! setting keeps it to text fields ([`focus_ring::navigates`]).
//!
//! Controls that belong together are one stop of Tab's where there are many
//! such ([`row_of`], [`column_of`], [`strip_of`]: a take's header, an effect, a
//! strip of the mixer), as a table's row or a toolbar is on the Mac: Tab lands on
//! the first, the arrow keys along them go from one to the next, and those across
//! them to what is in the same place in the row over or under it, or the strip
//! beside it. A slider among them has the other two.
//! With 24 takes the page had 282 stops, and the panel under them was the
//! 270th. F6 and Shift+F6 go from one of a page's panels to the next
//! ([`panel`]).
//!
//! The order is the order in the widget tree, which on every screen is the
//! reading order: a row's from left to right, a column's top to bottom. (One
//! laid out otherwise is a bug of its view, which a test of the pages looks
//! for: `app::tests::by_keyboard`.)
//!
//! A field the traversal focuses is focused "from outside": a single-line
//! one selects all its text (`EditableText.selectAllOnFocus`, true on
//! macOS in Flutter 3.38: `_adjustedSelectionWhenFocused`, not
//! multi-line, not an internal focus change), a multi-line one keeps its
//! selection. A disabled field takes no focus (`canRequestFocus` false),
//! a read-only one (`SelectableText`) does. The scroll views around the
//! field it lands on then show it (`Scrollable.ensureVisible`, at once):
//! moving forward, its bottom at the view's bottom if it was below it
//! (`keepVisibleAtEnd`); back, its top at the view's top if it was above
//! (`keepVisibleAtStart`); after which the field reveals its caret as its
//! focus coming does ([`text_field::input::scroll`]). A control is shown by
//! the least scroll that has it in view, its ring with it.
//!
//! A multi-line field focused by Tab keeps its caret where its `Content`
//! has it, the start of one it was never put elsewhere in, where Flutter
//! put a field that had had no selection yet at its end (the app's own
//! focus requests do the same).
//!
//! [`holds_keyboard`]: super::holds_keyboard
//! [`text_field::input::scroll`]: super::text_field::input::scroll

use std::any::Any;
use std::collections::HashMap;

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::operation::scrollable::AbsoluteOffset;
use iced::advanced::widget::operation::Scrollable as ScrollableState;
use iced::advanced::widget::{tree, Id, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::keyboard::{self, key::Named};
use iced::{mouse, window, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

use super::focus_ring::{self, Along, Place, Scope, Shown, RING_GAP, RING_WIDTH};
use super::keyboard_back::LetGo;
use super::text_field::{editor, input};
use crate::ui::core::theme;

/// What the traversal can move the focus to: the state of one of the app's
/// text fields or of a stop (`focus_ring`), as its `operate` hands it over
/// (`Operation::custom`, with the field's text box or the control as its
/// bounds).
pub trait Traversable {
    /// It is a text field, which every key goes to while it has the focus.
    fn is_field(&self) -> bool {
        true
    }
    /// It can take the focus (`canRequestFocus`: not disabled).
    fn can_focus(&self) -> bool;
    /// It has the focus.
    fn is_focused(&self) -> bool;
    /// The traversal focuses it (see the module docs).
    fn focus_by_traversal(&mut self);
    /// The traversal moves the focus away from it.
    fn unfocus_by_traversal(&mut self);
    /// When it last let go of the focus, if it has had it
    /// (`keyboard_back`).
    fn let_go(&self) -> Option<LetGo>;
    /// It has the focus again (`keyboard_back`), its caret and its selection
    /// where they were.
    fn focus_again(&mut self);
}

/// The traversable state behind an operation's `custom` call, if it is a
/// text field's or a stop's.
pub(super) fn traversable(state: &mut dyn Any) -> Option<&mut dyn Traversable> {
    if state.is::<input::State>() {
        return state
            .downcast_mut::<input::State>()
            .map(|s| s as &mut dyn Traversable);
    }
    if state.is::<focus_ring::State>() {
        return state
            .downcast_mut::<focus_ring::State>()
            .map(|s| s as &mut dyn Traversable);
    }
    state
        .downcast_mut::<editor::State>()
        .map(|s| s as &mut dyn Traversable)
}

/// What a scope is, which says what keys it has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A page: Tab.
    Page,
    /// What comes up over one and holds the keyboard, and Escape closes.
    Cover,
    /// A menu: the arrow keys move among its rows too.
    Menu,
    /// What comes up in a part of a page, which Tab leaves as it came.
    Part,
    /// Cards on a page, which the arrow keys move between.
    Cards,
    /// Controls that are one stop of Tab's, in a table of such.
    Group(Group),
    /// A part of a page that F6 goes to.
    Panel(&'static str),
    /// A text that the keys scroll.
    Text,
}

/// Controls that are one stop of Tab's ([`row_of`], [`column_of`],
/// [`strip_of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Group {
    /// What the keys go on to at its ends, or across it: the others of this
    /// name.
    table: &'static str,
    along: Along,
    /// Their order is that of where they begin, not the widget tree's.
    placed: bool,
}

impl Kind {
    /// Tab goes round in it, and it draws the ring of what is in it.
    fn holds(self) -> bool {
        matches!(self, Self::Page | Self::Cover | Self::Menu)
    }

    /// What comes up with it takes the ring, and gives it back.
    fn comes_up(self) -> bool {
        self.holds() || self == Self::Part
    }
}

/// `content`, a page, as a focus scope (see the module docs).
pub fn page_scope<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    scope(content, Kind::Page)
}

/// `content`, which Escape closes (a dialog, a layer over a page), as a focus
/// scope (see the module docs). While it is up what had the ring under it
/// has none, and has it again once it is gone (`focus_ring::Scope`).
pub fn focus_scope<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    scope(content, Kind::Cover)
}

/// `content`, which comes up in a part of a page with a field to type in (the
/// lyrics' editor): what had the ring as it came up has it again once it is
/// gone, as after a dialog, but Tab goes on from it to the rest of the page.
pub fn gives_back<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    scope(content, Kind::Part)
}

/// `content`, a menu, as a focus scope: ↑ and ↓ move among its rows, and →
/// and ← where some lie side by side (the colour swatches), Home and End to
/// the first and the last. Come up from the keyboard, it has the ring at once,
/// on its current row or its first.
pub fn menu_scope<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    scope(content, Kind::Menu)
}

/// `content`, in which lies a grid or a list of cards (`focus_ring`'s
/// [`card`](focus_ring::Stop::card)): the arrow keys move from one to the
/// one beside it, as they are laid out, and scroll it into view. None has
/// the ring until the first of those keys, which gives it to the first card
/// (→ and ↓) or the last (← and ↑). The keys are a text field's while it is
/// typed in, and any control's that takes them (a slider); a search field's ↓
/// (`TextInput::leaves_down`) and its Return go to the first card it has found.
pub fn card_grid<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    scope(content, Kind::Cards)
}

/// `content`, controls side by side, as one stop of Tab's: it lands on the
/// first of them, ← and → go from one to the next, and ↑ and ↓ to what is in the
/// same place in the row over or under it, of all those of the same `table`.
/// Home and End are the first and the last. A slider among them is set with ↑
/// and ↓, and those keys come to none from another row: the next would set it.
pub fn row_of<'a, M: 'a>(
    table: &'static str,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    group_of(table, Along::Row, false, content)
}

/// [`row_of`] for what lies on a timeline, in no order (a take's clips, then its
/// notes): ← and → go by where each begins.
pub fn timeline_of<'a, M: 'a>(
    table: &'static str,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    group_of(table, Along::Row, true, content)
}

/// [`row_of`] for controls under one another: ↑ and ↓ go from one to the next,
/// and on to the next column's of the `table`. A slider among them is set with
/// ← and →.
pub fn column_of<'a, M: 'a>(
    table: &'static str,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    group_of(table, Along::Column, false, content)
}

/// [`row_of`] on its side, for controls under one another in one of many that
/// lie side by side (the mixer's strips): ↑ and ↓ go from one to the next, and ←
/// and → to what is in the same place in the strip beside it. A slider among
/// them is set with ← and →.
pub fn strip_of<'a, M: 'a>(
    table: &'static str,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    group_of(table, Along::Strip, false, content)
}

fn group_of<'a, M: 'a>(
    table: &'static str,
    along: Along,
    placed: bool,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    let group = Group {
        table,
        along,
        placed,
    };
    scope(content, Kind::Group(group))
}

/// `content`, a part of a page: F6 goes to the next of them and Shift+F6 to the
/// one before, round at the ends, to what had the ring there last or its first
/// control.
pub fn panel<'a, M: 'a>(name: &'static str, content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    scope(content, Kind::Panel(name))
}

/// `content`, a scroll view of text with nothing in it that can be focused: it
/// is one stop of Tab's, and the arrow keys, Page Up and Page Down, Space, Home
/// and End scroll it.
pub fn read_by_keys<'a, M: Clone + 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    scope(focus_ring::stop(content).radius(0.0).reads(), Kind::Text)
}

/// What a panel's button says of [`panel`]'s keys. The app has F6 either way: on
/// a Mac's own keyboard it is fn-F6, unless the system's setting makes the top row
/// function keys, and on others F6.
pub const PANELS_HINT: &str = "F6 (or fn-F6) goes from panel to panel";

fn scope<'a, M: 'a>(content: impl Into<Element<'a, M>>, kind: Kind) -> Element<'a, M> {
    Element::new(FocusScope {
        content: content.into(),
        kind,
    })
}

struct FocusScope<'a, M> {
    content: Element<'a, M>,
    kind: Kind,
}

/// A scope's state in the widget tree.
#[derive(Debug)]
struct ScopeState {
    kind: Kind,
    scope: Scope,
    /// Where the ring was at the last frame it was in this scope.
    was: Option<Was>,
    /// Where it is drawn, if it shows here.
    shown: Option<Shown>,
    /// The widget that had it last in each panel.
    last: HashMap<&'static str, u64>,
}

impl ScopeState {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            scope: Scope::comes_up(),
            was: None,
            shown: None,
            last: HashMap::new(),
        }
    }
}

/// Where the ring was, by the widgets that could be focused then (none for a
/// field), in order.
#[derive(Debug)]
struct Was {
    at: usize,
    all: Vec<Option<u64>>,
}

/// Tells an operation that the scope it met last ([`ScopeState`]) and that
/// has not ended ends here.
struct ScopeEnd;

/// Tells an operation that a group or a panel begins or ends here.
enum Bound {
    Begins(Kind),
    Ends(Kind),
}

/// Marks the row of a menu that comes next as its current one: an operation
/// scrolls it into view as the menu opens, and the ring comes up on it.
pub struct CurrentRow;

/// One of what is in a scope.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Item {
    field: bool,
    /// It can take the focus.
    open: bool,
    focused: bool,
    /// Escape took the ring from it, and nothing has had it since.
    left: bool,
    card: bool,
    /// The widget it is (`focus_ring::State`), none for a field.
    widget: Option<u64>,
    /// Which of the groups it is reached in: none for a field, which has the
    /// arrow keys itself, nor for a handle that moves by all of them.
    group: Option<usize>,
    /// Tab comes to it, not to the first of its group.
    current: bool,
    /// Arrow keys set its value.
    slides: bool,
    panel: Option<&'static str>,
    /// A field's text box, or the whole of a control.
    bounds: Rectangle,
}

/// What can be focused in a scope, in order.
#[derive(Default)]
struct Survey {
    items: Vec<Item>,
    /// Where a menu's current row is ([`CurrentRow`]).
    current: Option<usize>,
    groups: Vec<Group>,
    /// Whether what comes next lies in the last of them.
    grouped: bool,
    panel: Option<&'static str>,
}

impl Operation for Survey {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
        if state.is::<CurrentRow>() {
            self.current = Some(self.items.len());
            return;
        }
        match state.downcast_ref::<Bound>() {
            Some(Bound::Begins(Kind::Group(group))) => {
                self.groups.push(*group);
                self.grouped = true;
            }
            Some(Bound::Ends(Kind::Group(_))) => self.grouped = false,
            Some(Bound::Begins(Kind::Panel(name))) => self.panel = Some(name),
            Some(Bound::Ends(Kind::Panel(_))) => self.panel = None,
            _ => {}
        }
        let stop = state.downcast_ref::<focus_ring::State>();
        let card = stop.is_some_and(|stop| stop.place() == Place::Card);
        let left = stop.is_some_and(focus_ring::State::was_left);
        let widget = stop.map(focus_ring::State::number);
        let current = stop.is_some_and(focus_ring::State::is_current);
        let slides = stop.is_some_and(focus_ring::State::slides);
        let lines_up = stop.is_some_and(|stop| !stop.takes_every_arrow());
        let group = (self.grouped && lines_up).then(|| self.groups.len() - 1);
        if let Some(item) = traversable(state) {
            self.items.push(Item {
                field: item.is_field(),
                open: item.can_focus(),
                focused: item.is_focused(),
                left,
                card,
                widget,
                group,
                current,
                slides,
                panel: self.panel,
                bounds,
            });
        }
    }
}

impl Survey {
    fn of<M>(
        content: &mut Element<'_, M>,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
    ) -> Self {
        let mut survey = Self::default();
        content
            .as_widget_mut()
            .operate(tree, layout, renderer, &mut survey);
        survey
    }

    fn focused(&self) -> Option<usize> {
        self.items.iter().position(|item| item.focused)
    }

    /// Which of all that can be focused now is in the place of what had the
    /// ring and is gone (one after the last, if that was the last): the first
    /// that came after it and is there still, or else the one after the last
    /// that came before it. Counted from the top it would be another, where
    /// more goes with it than what had the ring (the whole of a take) or
    /// something before it changes (the inspector, for the take selected next).
    fn place_of(&self, was: &Was) -> usize {
        let now = |widget: &Option<u64>| {
            let its = |item: &Item| item.widget.is_some() && item.widget == *widget;
            self.items.iter().position(its)
        };
        let after = was.all[was.at..].iter().find_map(now);
        let before = || was.all[..was.at].iter().rev().find_map(now);
        after
            .or_else(|| before().map(|before| before + 1))
            .unwrap_or(was.at.min(self.items.len()))
    }

    /// What Tab (`forward`) or Shift+Tab lands on, among those that
    /// can take the focus; `was`, where what had it and is gone was.
    fn target(&self, forward: bool, was: Option<usize>) -> Option<usize> {
        let navigates = focus_ring::navigates();
        let count = self.items.len();
        let at = self.focused().or_else(|| self.left());
        let here = at.and_then(|at| self.items[at].group);
        let open = |i: &usize| {
            let item = &self.items[*i];
            let lands = item.group.is_none_or(|group| self.entry(group) == Some(*i));
            item.open && (item.field || navigates) && lands
        };
        let beyond = |i: &usize| {
            let group = self.items[*i].group;
            open(i) && (group.is_none() || group != here)
        };
        // Those after it and those before it: what had the focus is neither,
        // and what came into the place of one gone is after it.
        let (after, before) = match (at, was) {
            (Some(at), _) => (at + 1, at),
            (None, Some(at)) => (at, at),
            (None, None) => (0, count),
        };
        if forward {
            let next = (after..count).find(beyond);
            next.or_else(|| (0..count).find(open))
        } else {
            let last = (0..before).rfind(beyond);
            last.or_else(|| (0..count).rfind(open))
        }
    }

    /// Where Escape took the ring from.
    fn left(&self) -> Option<usize> {
        self.items.iter().position(|item| item.left)
    }

    /// What of the `n`th group can have the focus, or has it, in the order that
    /// the keys go through it.
    fn group(&self, n: usize) -> impl Iterator<Item = usize> + Clone {
        let here = |&i: &usize| {
            let item = &self.items[i];
            item.group == Some(n) && (item.open || item.focused)
        };
        let mut all: Vec<usize> = (0..self.items.len()).filter(here).collect();
        if self.groups[n].placed {
            let left = |i: usize| self.items[i].bounds.x;
            all.sort_by(|&a, &b| left(a).total_cmp(&left(b)));
        }
        all.into_iter()
    }

    /// Which of the `n`th group Tab comes to.
    fn entry(&self, n: usize) -> Option<usize> {
        let mut open = self.group(n).filter(|&i| self.items[i].open);
        let current = open.clone().find(|&i| self.items[i].current);
        current.or_else(|| open.next())
    }

    /// What the arrow key `to` lands on from what has the ring in a group; None
    /// at the ends.
    fn in_group(&self, to: Arrow) -> Option<usize> {
        let at = self.focused()?;
        let n = self.items[at].group?;
        let all: Vec<usize> = self.group(n).collect();
        let k = all.iter().position(|&i| i == at)?;
        let along = self.groups[n].along;
        let open = |i: &usize| self.items[*i].open;
        // The nearest other of its table that way, and what is there. From
        // across, no slider: the next such key would set it (the Master's level,
        // after the mute of each of the others).
        let group = |onward: bool| {
            let table = |g: &usize| self.groups[*g].table == self.groups[n].table;
            let comes = |i: &usize| open(i) && (along == Along::Column || !self.items[*i].slides);
            let there = |g: usize| -> Option<Vec<usize>> {
                let there: Vec<usize> = self.group(g).filter(comes).collect();
                (!there.is_empty()).then_some(there)
            };
            if onward {
                (n + 1..self.groups.len()).filter(table).find_map(there)
            } else {
                (0..n).rev().filter(table).find_map(there)
            }
        };
        // How far two begin and end from one another across the table: a take's
        // header lies round all that is in it.
        let apart = |(a, along_a): (f32, f32), (b, along_b): (f32, f32)| {
            (a - b).abs() + (a + along_a - b - along_b).abs()
        };
        let aside = |i: usize| {
            let (a, b) = (self.items[at].bounds, self.items[i].bounds);
            if along == Along::Row {
                return apart((a.x, a.width), (b.x, b.width));
            }
            // And how far in: two buttons lie side by side in a strip.
            let left = |i: usize| {
                let first = self.items[i].group.and_then(|g| self.group(g).next());
                first.map_or(0.0, |first| self.items[first].bounds.x)
            };
            let across = (a.x - left(at)) - (b.x - left(i));
            apart((a.y, a.height), (b.y, b.height)) + across.abs()
        };
        let beside =
            |all: Vec<usize>| (all.into_iter()).min_by(|&a, &b| aside(a).total_cmp(&aside(b)));
        let onward = || all[k + 1..].iter().copied().find(open);
        let back = || all[..k].iter().copied().rfind(open);
        match (along, to) {
            (_, Arrow::First) => all.iter().copied().find(open),
            (_, Arrow::Last) => all.iter().copied().rfind(open),
            (Along::Row, Arrow::Right) | (Along::Strip, Arrow::Down) => onward(),
            (Along::Row, Arrow::Left) | (Along::Strip, Arrow::Up) => back(),
            (Along::Row, Arrow::Down) | (Along::Strip, Arrow::Right) => {
                group(true).and_then(beside)
            }
            (Along::Row, Arrow::Up) | (Along::Strip, Arrow::Left) => group(false).and_then(beside),
            (Along::Column, Arrow::Down) => onward().or_else(|| group(true)?.first().copied()),
            (Along::Column, Arrow::Up) => back().or_else(|| group(false)?.last().copied()),
            (Along::Column, Arrow::Left | Arrow::Right) => None,
        }
    }

    /// What F6 (`forward`) or Shift+F6 lands on, where the ring is in `panel`:
    /// in the next panel or the one before, round at the ends, what had it there
    /// `last`, or its first stop of Tab's. None on a page that has no other.
    fn panel_beside(
        &self,
        forward: bool,
        panel: Option<&'static str>,
        last: &HashMap<&'static str, u64>,
    ) -> Option<usize> {
        let mut panels: Vec<&'static str> = Vec::new();
        for item in self.items.iter().filter(|item| item.open) {
            let new = item.panel.filter(|name| !panels.contains(name));
            panels.extend(new);
        }
        let at = panel.and_then(|panel| panels.iter().position(|name| *name == panel));
        let next = match (at, forward) {
            (Some(at), true) => (at + 1) % panels.len(),
            (Some(at), false) => (at + panels.len() - 1) % panels.len(),
            (None, true) => 0,
            (None, false) => panels.len().checked_sub(1)?,
        };
        let name = *panels.get(next)?;
        let there = |item: &Item| item.open && item.panel == Some(name);
        let last = last.get(name).and_then(|last| {
            let its = |item: &Item| there(item) && item.widget == Some(*last);
            self.items.iter().position(its)
        });
        last.or_else(|| self.items.iter().position(there))
    }

    /// What an arrow key `to` lands on, among `kind`'s: the cards, or a
    /// menu's rows. None at the ends.
    fn beside(&self, to: Arrow, kind: Kind, was: Option<usize>) -> Option<usize> {
        let cards = kind == Kind::Cards;
        let all: Vec<usize> = (0..self.items.len())
            .filter(|&i| {
                let item = &self.items[i];
                item.open && !item.field && item.card == cards
            })
            .collect();
        let onward = matches!(to, Arrow::Right | Arrow::Down | Arrow::First);
        let at = self.focused().and_then(|focused| {
            // What lies on a card (its trash) is at the card.
            all.iter().rposition(|&i| i <= focused).filter(|&at| {
                all[at] == focused
                    || self.items[all[at]]
                        .bounds
                        .contains(self.items[focused].bounds.center())
            })
        });
        let Some(at) = at else {
            // What is gone was before the one in its place.
            let near = was.and_then(|was| {
                if onward {
                    all.iter().find(|&&i| i >= was)
                } else {
                    all.iter().rfind(|&&i| i < was)
                }
            });
            let end = if onward { all.first() } else { all.last() };
            return near.or(end).copied();
        };
        let bounds = |k: usize| self.items[all[k]].bounds;
        let here = bounds(at);
        let row = |a: Rectangle, b: Rectangle| {
            (a.center_y() - b.center_y()).abs() < a.height.min(b.height) / 2.0
        };
        let next = match to {
            Arrow::First => Some(0),
            Arrow::Last => Some(all.len() - 1),
            // Cards read on from one row to the next; a menu's rows are not
            // beside one another.
            Arrow::Right => {
                (at + 1 < all.len() && (cards || row(here, bounds(at + 1)))).then_some(at + 1)
            }
            Arrow::Left => at.checked_sub(1).filter(|&k| cards || row(here, bounds(k))),
            Arrow::Down | Arrow::Up => {
                let down = to == Arrow::Down;
                let beyond = |k: &usize| {
                    let there = bounds(*k);
                    !row(here, there) && (there.center_y() > here.center_y()) == down
                };
                // The nearest row that way, and in it the one most nearly
                // under or over this one.
                let distance = |k: usize| (bounds(k).center_y() - here.center_y()).abs();
                let aside = |k: usize| (bounds(k).center_x() - here.center_x()).abs();
                (0..all.len())
                    .filter(beyond)
                    .min_by(|&a, &b| distance(a).total_cmp(&distance(b)))
                    .and_then(|nearest| {
                        (0..all.len())
                            .filter(beyond)
                            .filter(|&k| row(bounds(nearest), bounds(k)))
                            .min_by(|&a, &b| aside(a).total_cmp(&aside(b)))
                    })
            }
        };
        next.map(|k| all[k])
    }
}

/// Where an arrow key goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Arrow {
    Left,
    Right,
    Up,
    Down,
    /// Home and End, in a menu or a group.
    First,
    Last,
}

/// Whether the stop of this name is there, or without one that which has the
/// ring.
struct Find<'a> {
    name: Option<&'a Id>,
    found: bool,
}

impl Operation for Find<'_> {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Any) {
        if let Some(stop) = state.downcast_ref::<focus_ring::State>() {
            let is = |name| stop.is_named(name);
            self.found |= self.name.map_or(stop.has_ring(), is);
        }
    }
}

/// Gives the ring to the stop of this name.
struct Give {
    name: Id,
    given: bool,
}

impl Operation for Give {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Any) {
        let stop = state.downcast_ref::<focus_ring::State>();
        if let Some(stop) = stop.filter(|stop| !self.given && stop.is_named(&self.name)) {
            stop.take_ring();
            self.given = true;
        }
    }
}

/// Moves the focus to what is at `target` (counting all that can have it),
/// away from any other.
struct Move {
    target: usize,
    index: usize,
}

impl Operation for Move {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(&mut self, _id: Option<&Id>, _bounds: Rectangle, state: &mut dyn Any) {
        if let Some(item) = traversable(state) {
            if self.index == self.target {
                item.focus_by_traversal();
            } else if item.is_focused() {
                item.unfocus_by_traversal();
            }
            self.index += 1;
        }
    }
}

/// A scroll view around something, as laid out.
#[derive(Debug, Clone, Copy)]
struct View {
    /// Which of all the views the operation meets it is.
    index: usize,
    bounds: Rectangle,
    content: Rectangle,
    translation: Vector,
}

/// What [`Locate`] looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sought {
    /// What is at this place, counting all that can be focused.
    At(usize),
    /// What has the ring.
    Ring,
}

/// Finds something in a scope, and the scroll views it lies in.
struct Locate {
    sought: Sought,
    /// All that can be focused that it has met, as [`Was`] has them, and how
    /// many scroll views.
    all: Vec<Option<u64>>,
    views: usize,
    /// The views around where it is, the outermost first, and one it is
    /// about to go into.
    around: Vec<View>,
    entering: Option<View>,
    /// How many scopes within this one it is in.
    scopes: usize,
    panel: Option<&'static str>,
    found: Option<Located>,
}

struct Located {
    index: usize,
    bounds: Rectangle,
    radius: f32,
    /// Its ring is drawn inside it.
    inside: bool,
    /// It lies in a scope within this one, which draws its ring.
    nested: bool,
    panel: Option<&'static str>,
    views: Vec<View>,
}

impl Locate {
    fn new(sought: Sought) -> Self {
        Self {
            sought,
            all: Vec::new(),
            views: 0,
            around: Vec::new(),
            entering: None,
            scopes: 0,
            panel: None,
            found: None,
        }
    }
}

impl Operation for Locate {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        let view = self.entering.take();
        self.around.extend(view);
        operate(self);
        if view.is_some() {
            self.around.pop();
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        _state: &mut dyn ScrollableState,
    ) {
        self.entering = Some(View {
            index: self.views,
            bounds,
            content,
            translation,
        });
        self.views += 1;
    }

    fn custom(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
        if state.is::<ScopeState>() {
            self.scopes += 1;
            return;
        }
        if state.is::<ScopeEnd>() {
            self.scopes -= 1;
            return;
        }
        match state.downcast_ref::<Bound>() {
            Some(Bound::Begins(Kind::Panel(name))) => self.panel = Some(name),
            Some(Bound::Ends(Kind::Panel(_))) => self.panel = None,
            _ => {}
        }
        let stop = state.downcast_ref::<focus_ring::State>();
        let radius = stop.map(focus_ring::State::radius);
        let inside = stop.is_some_and(focus_ring::State::is_inside);
        let widget = stop.map(focus_ring::State::number);
        let Some(item) = traversable(state) else {
            return;
        };
        let it = match self.sought {
            Sought::At(at) => at == self.all.len(),
            Sought::Ring => item.is_focused() && !item.is_field(),
        };
        if it && self.found.is_none() {
            self.found = Some(Located {
                index: self.all.len(),
                bounds,
                radius: radius.unwrap_or_default(),
                inside,
                nested: self.scopes > 0,
                panel: self.panel,
                views: self.around.clone(),
            });
        }
        self.all.push(widget);
    }
}

impl Located {
    /// Where its ring is drawn.
    fn shown(&self) -> Shown {
        let mut clip = Rectangle::with_size(Size::INFINITE);
        let mut moved = Vector::ZERO;
        for view in &self.views {
            let bounds = view.bounds - moved;
            clip = clip.intersection(&bounds).unwrap_or(Rectangle {
                width: 0.0,
                height: 0.0,
                ..bounds
            });
            moved += view.translation;
        }
        Shown {
            around: self.bounds - moved,
            clip,
            radius: self.radius,
            inside: self.inside,
        }
    }

    /// How far each view around it is to scroll to show it.
    fn reveal(&self, how: Reveal) -> Vec<(usize, Vector)> {
        let mut rect = match how {
            Reveal::Field { .. } => self.bounds,
            Reveal::Control => self.bounds.expand(REVEAL_MARGIN),
        };
        let mut to = Vec::new();
        // The innermost first: how far that one scrolls says where in the
        // next it lies.
        for view in self.views.iter().rev() {
            let across = |at: f32, long: f32, view: f32, content: f32, pixels: f32| {
                let range = (content - view).max(0.0);
                if range == 0.0 {
                    return pixels;
                }
                let end = (at + long - view).clamp(0.0, range);
                let start = at.clamp(0.0, range);
                match how {
                    Reveal::Field { forward: true } => end.max(pixels),
                    Reveal::Field { forward: false } => start.min(pixels),
                    // Its start, if it is longer than the view.
                    Reveal::Control => pixels.max(end).min(start),
                }
            };
            let (size, content) = (view.bounds.size(), view.content);
            let offset = Vector::new(
                if matches!(how, Reveal::Field { .. }) {
                    view.translation.x
                } else {
                    across(
                        rect.x - content.x,
                        rect.width,
                        size.width,
                        content.width,
                        view.translation.x,
                    )
                },
                across(
                    rect.y - content.y,
                    rect.height,
                    size.height,
                    content.height,
                    view.translation.y,
                ),
            );
            if offset != view.translation {
                to.push((view.index, offset));
            }
            rect = rect - offset;
        }
        to
    }
}

/// How what the focus moved to is brought into view (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reveal {
    Field { forward: bool },
    Control,
}

/// What is kept in view round a control: its ring, and a little more, so
/// that it is seen to end there.
const REVEAL_MARGIN: f32 = RING_GAP + RING_WIDTH + 5.0;

/// Scrolls the views at the places given.
struct ScrollTo {
    to: Vec<(usize, Vector)>,
    views: usize,
}

impl Operation for ScrollTo {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        _content: Rectangle,
        translation: Vector,
        state: &mut dyn ScrollableState,
    ) {
        if let Some((_, to)) = self.to.iter().find(|(view, _)| *view == self.views) {
            let changed = |to: f32, from: f32| (to != from).then_some(to);
            state.scroll_to(AbsoluteOffset {
                x: changed(to.x, translation.x),
                y: changed(to.y, translation.y),
            });
        }
        self.views += 1;
    }
}

/// How far a key scrolls a text.
#[derive(Debug, Clone, Copy)]
enum Scroll {
    /// Three lines of it, up or down.
    Lines(f32),
    /// What shows of it, but for two lines that show still.
    Pages(f32),
    Start,
    End,
}

impl Scroll {
    fn of(key: Named, shift: bool) -> Option<Self> {
        Some(match key {
            Named::Space if shift => Self::Pages(-1.0),
            Named::Space => Self::Pages(1.0),
            _ if shift => return None,
            Named::ArrowUp => Self::Lines(-1.0),
            Named::ArrowDown => Self::Lines(1.0),
            Named::PageUp => Self::Pages(-1.0),
            Named::PageDown => Self::Pages(1.0),
            Named::Home => Self::Start,
            Named::End => Self::End,
            _ => return None,
        })
    }
}

/// Scrolls the first view there by it.
struct ScrollBy {
    by: Option<Scroll>,
}

impl Operation for ScrollBy {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        content: Rectangle,
        translation: Vector,
        state: &mut dyn ScrollableState,
    ) {
        let Some(by) = self.by.take() else {
            return;
        };
        let line = theme::type_scale::LINE;
        let most = (content.height - bounds.height).max(0.0);
        let to = match by {
            Scroll::Lines(way) => translation.y + way * 3.0 * line,
            Scroll::Pages(way) => {
                let page = (bounds.height - 2.0 * line).max(line);
                translation.y + way * page
            }
            Scroll::Start => 0.0,
            Scroll::End => most,
        };
        state.scroll_to(AbsoluteOffset {
            x: None,
            y: Some(to.clamp(0.0, most)),
        });
    }
}

/// Whether a text field in `content` (laid out as `layout`) has the focus:
/// it holds the keyboard, and a screen's shortcuts leave every key to it.
/// Asked before the field has the key: a multi-line field lets Escape go
/// by uncaptured as it gives up the focus. (A control with the ring takes
/// the keys it has itself, and leaves the rest to the screen.)
pub fn holds_focus<M>(
    content: &mut Element<'_, M>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
) -> bool {
    Survey::of(content, tree, layout, renderer)
        .items
        .iter()
        .any(|item| item.field && item.focused)
}

/// Where in `content` (laid out as `layout`) the ring is, if it is there: a
/// menu that a key opens there hangs from it, as one that a click opens does
/// from the pointer.
pub fn ring_in<M>(
    content: &mut Element<'_, M>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
) -> Option<Rectangle> {
    if !focus_ring::shows() {
        return None;
    }
    let mut locate = Locate::new(Sought::Ring);
    let widget = content.as_widget_mut();
    widget.operate(tree, layout, renderer, &mut locate);
    locate.found.map(|located| located.shown().around)
}

/// The menu in `tree` closes, but is kept to open again: nothing in it has the
/// ring any more, and what had it before the menu has it again, as when a
/// scope leaves the window.
pub fn closed(tree: &mut Tree) {
    if tree.tag == tree::Tag::of::<ScopeState>() {
        let state = tree.state.downcast_mut::<ScopeState>();
        *state = ScopeState::new(state.kind);
    }
    focus_ring::let_go_in(tree);
    tree.children.iter_mut().for_each(closed);
}

/// Moves the focus to what is at `target` in `content`, and shows it.
fn go<M>(
    content: &mut Element<'_, M>,
    tree: &mut Tree,
    layout: Layout<'_>,
    renderer: &Renderer,
    survey: &Survey,
    target: usize,
    forward: bool,
) {
    let widget = content.as_widget_mut();
    if survey.focused() != Some(target) {
        widget.operate(tree, layout, renderer, &mut Move { target, index: 0 });
    }
    let mut locate = Locate::new(Sought::At(target));
    widget.operate(tree, layout, renderer, &mut locate);
    let Some(located) = locate.found else {
        return;
    };
    let to = located.reveal(if survey.items[target].field {
        Reveal::Field { forward }
    } else {
        Reveal::Control
    });
    if !to.is_empty() {
        widget.operate(tree, layout, renderer, &mut ScrollTo { to, views: 0 });
    }
}

impl<M> FocusScope<'_, M> {
    /// Does what `key`, which nothing in the scope took, asks for. Whether
    /// it is the scope's key.
    fn key(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        key: Named,
        modifiers: keyboard::Modifiers,
    ) -> bool {
        // Plain Tab and Shift+Tab only (`SingleActivator`s), and the arrow
        // keys alone.
        if modifiers.control() || modifiers.alt() || modifiers.logo() {
            return false;
        }
        if self.kind == Kind::Text {
            let by = Scroll::of(key, modifiers.shift());
            let read = by.is_some() && focus_ring::has_ring_on(&tree.children[0]);
            if read {
                let (widget, tree) = (self.content.as_widget_mut(), &mut tree.children[0]);
                widget.operate(tree, layout, renderer, &mut ScrollBy { by });
            }
            return read;
        }
        let arrow = match key {
            Named::ArrowLeft => Some(Arrow::Left),
            Named::ArrowRight => Some(Arrow::Right),
            Named::ArrowUp => Some(Arrow::Up),
            Named::ArrowDown => Some(Arrow::Down),
            Named::Enter if self.kind == Kind::Cards => Some(Arrow::Down),
            Named::Home if self.kind != Kind::Cards => Some(Arrow::First),
            Named::End if self.kind != Kind::Cards => Some(Arrow::Last),
            _ => None,
        }
        .filter(|_| !modifiers.shift());
        let panels = key == Named::F6 && self.kind == Kind::Page;
        let takes = match self.kind {
            Kind::Cards => arrow.is_some(),
            kind => kind.holds() && (arrow.is_some() || key == Named::Tab || panels),
        };
        if !takes {
            return false;
        }
        let state = tree.state.downcast_mut::<ScopeState>();
        let content = &mut tree.children[0];
        let survey = Survey::of(&mut self.content, content, layout, renderer);
        let was = state.was.as_ref().filter(|_| focus_ring::vanished());
        let was = was.map(|was| survey.place_of(was));
        let (target, forward) = match arrow {
            _ if panels => {
                let forward = !modifiers.shift();
                let at = survey.focused().or_else(|| survey.left()).or(was);
                let panel = at.and_then(|at| survey.items.get(at)?.panel);
                let target = survey.panel_beside(forward, panel, &state.last);
                if target.is_none() {
                    return false;
                }
                (target, forward)
            }
            Some(arrow) if matches!(self.kind, Kind::Page | Kind::Cover) => {
                let at = survey.focused();
                if at.is_none_or(|at| survey.items[at].group.is_none()) {
                    return false;
                }
                (survey.in_group(arrow), true)
            }
            Some(arrow) => {
                // The arrow keys are a text field's, those too that it has no
                // use for, but the one that a search field leaves; and Return is
                // that field's alone.
                let field = survey.items.iter().any(|item| item.field && item.focused);
                if field && arrow != Arrow::Down || !field && key == Named::Enter {
                    return false;
                }
                // Those of a page with no card on it are nobody's.
                if self.kind == Kind::Cards && !survey.items.iter().any(|item| item.card) {
                    return false;
                }
                (survey.beside(arrow, self.kind, was), true)
            }
            None => {
                let forward = !modifiers.shift();
                (survey.target(forward, was), forward)
            }
        };
        if let Some(target) = target {
            go(
                &mut self.content,
                content,
                layout,
                renderer,
                &survey,
                target,
                forward,
            );
        }
        true
    }

    /// Finds the ring, for the frame about to be drawn.
    fn find_ring(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer) {
        let state = tree.state.downcast_mut::<ScopeState>();
        state.shown = None;
        if !focus_ring::shows() {
            return;
        }
        let mut locate = Locate::new(Sought::Ring);
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, &mut locate);
        if let Some(located) = locate.found {
            state.was = Some(Was {
                at: located.index,
                all: locate.all,
            });
            let widget = state.was.as_ref().and_then(|was| was.all[was.at]);
            if let Some((panel, widget)) = located.panel.zip(widget) {
                state.last.insert(panel, widget);
            }
            if !located.nested && self.kind.holds() {
                state.shown = Some(located.shown());
            }
        }
    }
}

impl<M> Widget<M, Theme, Renderer> for FocusScope<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<ScopeState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(ScopeState::new(self.kind))
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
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
        let shown = tree.state.downcast_ref::<ScopeState>().shown;
        if let Some(shown) = shown.filter(|_| focus_ring::shows()) {
            // A menu's row fills it from side to side; a swatch among them
            // has the room round it, and could not show a ring in itself.
            let across = shown.around.width > layout.bounds().width / 2.0;
            let inside = shown.inside || self.kind == Kind::Menu && across;
            shown.draw(renderer, viewport, inside);
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let (scope, bounds) = (self.kind.holds(), layout.bounds());
        let part = matches!(self.kind, Kind::Group(_) | Kind::Panel(_));
        if scope {
            let state = tree.state.downcast_mut::<ScopeState>();
            operation.custom(None, bounds, state);
        } else if part {
            operation.custom(None, bounds, &mut Bound::Begins(self.kind));
        }
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
        if scope {
            operation.custom(None, bounds, &mut ScopeEnd);
        } else if part {
            operation.custom(None, bounds, &mut Bound::Ends(self.kind));
        }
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
        if self.kind.comes_up() {
            let state = tree.state.downcast_mut::<ScopeState>();
            let content = &mut tree.children[0];
            if state.scope.leaves() {
                focus_ring::let_go_in(content);
            }
            let came_from_keys = state.scope.enter(event, |name| {
                let mut find = Find { name, found: false };
                let widget = self.content.as_widget_mut();
                widget.operate(content, layout, renderer, &mut find);
                find.found
            });
            if came_from_keys && self.kind == Kind::Menu {
                let survey = Survey::of(&mut self.content, content, layout, renderer);
                let current = survey.current.filter(|&row| survey.items[row].open);
                let first = || survey.beside(Arrow::First, self.kind, None);
                if let Some(row) = current.or_else(first) {
                    let content = (&mut self.content, content);
                    go(content.0, content.1, layout, renderer, &survey, row, true);
                }
            }
            if came_from_keys | focus_ring::give_back(event) {
                shell.request_redraw();
            }
            for name in focus_ring::sought(event) {
                let mut give = Give { name, given: false };
                let content = &mut tree.children[0];
                self.content
                    .as_widget_mut()
                    .operate(content, layout, renderer, &mut give);
                if give.given {
                    shell.request_redraw();
                    break;
                }
            }
        }
        let kind = self.kind;
        let mut content = || {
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
        };
        match kind {
            Kind::Group(group) => return group.along.hand_down(content),
            Kind::Panel(_) => return content(),
            _ => Scope::hand_down(matches!(kind, Kind::Cover | Kind::Menu), content),
        }
        if matches!(event, Event::Window(window::Event::RedrawRequested(_))) {
            self.find_ring(tree, layout, renderer);
        }
        if shell.is_event_captured() {
            return;
        }
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(key),
            modifiers,
            ..
        }) = event
        {
            if self.key(tree, layout, renderer, *key, *modifiers) {
                shell.capture_event();
                shell.request_redraw();
            }
        }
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

/// Where the ring is and what it can go to, for tests of what lies in a
/// scope: each takes what runs an operation over the window's widgets.
#[cfg(test)]
pub(crate) mod testing {
    use std::time::{Duration, Instant};

    use iced::Point;

    use super::*;
    use crate::ui::core::widgets::animated::testing::Frames;
    use crate::ui::core::widgets::pan_zoom::testing::set_event_time;

    /// A window whose view is built anew for each event and again for the frame
    /// after it, as the app's is ([`Frames::turn`]), and which is used from the
    /// keyboard.
    pub struct Window<F> {
        pub frames: Frames,
        view: F,
        at: Instant,
    }

    impl<F> Window<F> {
        pub fn new<'a, M: 'a>(size: Size, view: F) -> Self
        where
            F: Fn() -> Element<'a, M>,
        {
            // One before it had the thread's ring.
            focus_ring::forget();
            let mut window = Self {
                frames: Frames::new(size),
                view,
                at: Instant::now(),
            };
            window.wait(Duration::ZERO);
            window
        }

        /// What `event` makes it publish.
        pub fn does<'a, M: 'a>(&mut self, event: Event) -> Vec<M>
        where
            F: Fn() -> Element<'a, M>,
        {
            self.all(&[event])
        }

        /// What `events`, all come before the view is built anew, make it
        /// publish.
        pub fn all<'a, M: 'a>(&mut self, events: &[Event]) -> Vec<M>
        where
            F: Fn() -> Element<'a, M>,
        {
            set_event_time(Some(self.at));
            self.frames.turn(&self.view, events, self.at)
        }

        /// What it publishes by itself, `time` later.
        pub fn wait<'a, M: 'a>(&mut self, time: Duration) -> Vec<M>
        where
            F: Fn() -> Element<'a, M>,
        {
            self.at += time;
            self.all(&[])
        }

        /// Whether `events`, handed in after a frame, ask for another at once,
        /// before anything they publish has been taken in.
        pub fn redraws<'a, M: 'a>(&mut self, events: &[Event]) -> bool
        where
            F: Fn() -> Element<'a, M>,
        {
            set_event_time(Some(self.at));
            self.frames.pass((self.view)(), events, self.at);
            self.frames.next(self.at) == Some(self.at + Duration::from_millis(16))
        }

        /// Runs `operation` over its widgets.
        pub fn operate<'a, M: 'a>(&mut self, operation: &mut dyn Operation)
        where
            F: Fn() -> Element<'a, M>,
        {
            self.frames.operate((self.view)(), operation);
        }

        /// What the ring goes round.
        pub fn ring<'a, M: 'a>(&mut self) -> Option<Rectangle>
        where
            F: Fn() -> Element<'a, M>,
        {
            ring(|operation| self.frames.operate((self.view)(), operation))
        }

        /// The key pressed, and where the ring is after it.
        pub fn to<'a, M: 'a>(&mut self, event: Event) -> Option<Rectangle>
        where
            F: Fn() -> Element<'a, M>,
        {
            self.does(event);
            self.ring()
        }

        /// Double-clicks at `at`, types `text` there and presses Return: what
        /// that publishes, but the first click.
        pub fn type_over<'a, M: 'a>(&mut self, at: Point, text: &str) -> Vec<M>
        where
            F: Fn() -> Element<'a, M>,
        {
            use focus_ring::testing::{key, typed};
            use iced::mouse::{Button, Event as Pointer};
            // (Another double click than one before it.)
            self.at += Duration::from_secs(5);
            self.frames.point_at(at);
            let press = Event::Mouse(Pointer::ButtonPressed(Button::Left));
            let release = Event::Mouse(Pointer::ButtonReleased(Button::Left));
            self.all(&[press.clone(), release.clone()]);
            let mut events = vec![press, release];
            events.extend(typed(text));
            events.push(key(Named::Enter));
            self.all(&events)
        }

        /// Tab, and the arrow keys in a group, until what is drawn at `at` has
        /// the ring: the smallest control there, not the row or the card round
        /// it.
        pub fn reach<'a, M: 'a>(&mut self, at: Point)
        where
            F: Fn() -> Element<'a, M>,
        {
            let target = stop_at(&self.stops(), at);
            for _ in 0..200 {
                let key = toward(&self.stops(), target);
                self.does(focus_ring::testing::key(key));
                if self.stops()[target].focused {
                    return;
                }
            }
            panic!("no key comes to {at:?}");
        }

        /// Whether a text there reads `text`, a tooltip's too.
        pub fn reads<'a, M: 'a>(&mut self, text: &str) -> bool
        where
            F: Fn() -> Element<'a, M>,
        {
            use iced::advanced::widget::operation;
            use iced_test::selector::Selector;
            let mut find = Selector::find(text.to_string());
            let mut looking = operation::black_box(&mut find);
            self.frames.operate((self.view)(), &mut looking);
            drop(looking);
            matches!(find.finish(), operation::Outcome::Some(Some(_)))
        }

        pub fn stops<'a, M: 'a>(&mut self) -> Vec<Stop>
        where
            F: Fn() -> Element<'a, M>,
        {
            stops(|operation| self.frames.operate((self.view)(), operation))
        }
    }

    /// What the ring goes round, where it is drawn.
    pub fn ring(mut operate: impl FnMut(&mut dyn Operation)) -> Option<Rectangle> {
        let mut locate = Locate::new(Sought::Ring);
        operate(&mut locate);
        locate.found.map(|located| located.shown().around)
    }

    /// One of all that the keys stop on.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Stop {
        /// Where it is drawn, and what the scroll views round it show.
        pub drawn: Rectangle,
        pub clip: Rectangle,
        pub field: bool,
        pub focused: bool,
        /// The widget it is (`focus_ring::State`), none for a field.
        pub widget: Option<u64>,
        /// Arrow keys set its value.
        pub slides: bool,
        /// Which group it is reached in, and how that lies.
        pub group: Option<(usize, Along)>,
        /// Its place in that.
        pub place: usize,
    }

    /// The key that takes the ring on toward the `target`th of `stops`.
    pub fn toward(stops: &[Stop], target: usize) -> Named {
        let at = stops.iter().position(|stop| stop.focused);
        let group = stops[target].group;
        let Some((at, (_, along))) = at.zip(group).filter(|(at, _)| stops[*at].group == group)
        else {
            return Named::Tab;
        };
        match (along, stops[target].place > stops[at].place) {
            (Along::Row, true) => Named::ArrowRight,
            (Along::Row, false) => Named::ArrowLeft,
            (Along::Column | Along::Strip, true) => Named::ArrowDown,
            (Along::Column | Along::Strip, false) => Named::ArrowUp,
        }
    }

    /// It can be focused, or was and has greyed since.
    fn listed(item: &Item) -> bool {
        item.open || item.focused
    }

    /// The `n`th of [`stops`] has the focus.
    pub fn give_to(n: usize, mut operate: impl FnMut(&mut dyn Operation)) {
        let mut survey = Survey::default();
        operate(&mut survey);
        let all = survey.items.iter().enumerate();
        let target = all.filter(|(_, item)| listed(item)).nth(n);
        let target = target.expect("one of them").0;
        operate(&mut Move { target, index: 0 });
    }

    /// All that can be focused, in order.
    pub fn stops(mut operate: impl FnMut(&mut dyn Operation)) -> Vec<Stop> {
        let mut survey = Survey::default();
        operate(&mut survey);
        let places = (0..survey.items.len()).map(|at| Locate::new(Sought::At(at)));
        let mut each = Each(places.collect());
        operate(&mut each);
        let items = survey.items.iter().zip(each.0).enumerate();
        items
            .filter(|(_, (item, _))| listed(item))
            .map(|(i, (item, locate))| {
                let place = item
                    .group
                    .and_then(|n| survey.group(n).position(|k| k == i));
                let shown = locate.found.expect("it is there").shown();
                Stop {
                    drawn: shown.around,
                    clip: shown.clip,
                    field: item.field,
                    focused: item.focused,
                    widget: item.widget,
                    slides: item.slides,
                    group: item.group.map(|n| (n, survey.groups[n].along)),
                    place: place.unwrap_or_default(),
                }
            })
            .collect()
    }

    /// Which of `stops` is at `at`: the smallest there.
    pub fn stop_at(stops: &[Stop], at: Point) -> usize {
        let area = |stop: &Stop| stop.drawn.width * stop.drawn.height;
        let there = stops.iter().enumerate();
        let there = there.filter(|(_, stop)| stop.drawn.contains(at));
        there
            .min_by(|(_, a), (_, b)| area(a).total_cmp(&area(b)))
            .unwrap_or_else(|| panic!("no control at {at:?}"))
            .0
    }

    /// Several looked for in one go.
    struct Each(Vec<Locate>);

    impl Operation for Each {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            let into = |locate: &mut Locate| {
                let view = locate.entering.take();
                locate.around.extend(view);
                view.is_some()
            };
            let entered: Vec<bool> = self.0.iter_mut().map(into).collect();
            operate(self);
            for (locate, entered) in self.0.iter_mut().zip(entered) {
                if entered {
                    locate.around.pop();
                }
            }
        }

        fn scrollable(
            &mut self,
            id: Option<&Id>,
            bounds: Rectangle,
            content: Rectangle,
            translation: Vector,
            state: &mut dyn ScrollableState,
        ) {
            for locate in &mut self.0 {
                locate.scrollable(id, bounds, content, translation, state);
            }
        }

        fn custom(&mut self, id: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
            for locate in &mut self.0 {
                locate.custom(id, bounds, state);
            }
        }
    }
}

#[cfg(test)]
mod tests;
