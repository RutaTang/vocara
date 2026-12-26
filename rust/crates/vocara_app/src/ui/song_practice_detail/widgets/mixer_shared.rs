//! The plumbing the mixer UI's two widgets (`fx_panel`, `mixer_strip`)
//! share, where Flutter gave it to them for free:
//!
//! - [`PopupMenu`]: the instant studio menu (`showStudioMenu` with
//!   `menuAnchorBelow`, and the click-anchored context menu), as
//!   `track_context_menu.dart`'s `_InstantMenuRoute` / `_MenuLayoutDelegate`
//!   / `_MenuRow` draw it. The open menu is the trigger's own state (Dart
//!   pushed a popup route), so the host keeps nothing for it; a picked item
//!   reports its messages, in order, as the item's `onTap` called the view
//!   model.
//! - [`tap`]: a `GestureDetector(onTap: ...)` that may report more than one
//!   message (an FX toggle is a live edit AND its commit).
//! - [`Keyed`]: a row whose children keep their state by key
//!   (Flutter's `ValueKey`s on the strips and insert cards). iced's own keyed
//!   column only follows a single contiguous insert or removal; a reorder, or
//!   a lane removed before the one being dragged, handed one child's state
//!   to another.

#[cfg(test)]
pub mod testing;

use std::any::Any;
use std::cell::Cell;
use std::rc::Rc;

use crate::ui::core::text;
use iced::advanced::layout::{self, flex, Layout};
use iced::advanced::widget::{operation, tree, Id, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::alignment::Vertical;
use iced::keyboard::key::Named;
use iced::widget::scrollable::AbsoluteOffset;
use iced::widget::{column, container, row, Column, Space};
use iced::{
    keyboard, mouse, window, Alignment, Background, Border, Element, Event, Length, Padding, Point,
    Rectangle, Renderer, Shadow, Size, Theme, Vector,
};

use super::track_context_menu::{MenuRow as StudioRow, SELECTED_CHECK};
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::{self, font, height, radius, type_scale, Studio};
use crate::ui::core::widgets::animated::{animated_container, Decoration};
use crate::ui::core::widgets::fading_scrollbar::{no_scrollbar, scrollable};
use crate::ui::core::widgets::focus_ring::{self, stop};
use crate::ui::core::widgets::focus_traversal::{self, menu_scope, CurrentRow};
use crate::ui::core::widgets::gesture::{barrier_holds, pointer};
use crate::ui::core::widgets::handed_on;
use crate::ui::core::widgets::just_placed::menu_just_placed;
use crate::ui::core::widgets::line_icon::{glyphs, line_icon_stroked};
use crate::ui::core::widgets::material_tooltip::name_tooltip;
use crate::ui::core::widgets::menu_barrier::MenuBarrier;
use crate::ui::core::widgets::studio_text::{line_width, studio_text};
use crate::ui::core::widgets::wrap::Wrap;

// ------------------------------------------------------------- pop-up face

/// A pop-up button's face (`DESIGN.md`, Pop-up button: the look of
/// `controls::popup_button`) for a [`PopupMenu`]'s trigger, which takes the
/// press itself (a button would capture it): 22 px, radius 5,
/// `SURFACE_RAISED` (`CONTROL_ACTIVE` under the pointer) with an inset
/// `BORDER_STRONG` outline, the label in 11 px (`TEXT_SECONDARY` when it is
/// a placeholder, else `TEXT_PRIMARY`) and an up-down chevron in
/// `TEXT_FAINT` at the right. `width`: `Shrink` hugs the label.
pub fn popup_face<'a, M: 'a>(
    label: impl Into<std::borrow::Cow<'a, str>>,
    placeholder: bool,
    width: Length,
) -> Element<'a, M> {
    let label = studio_text(label.into())
        .size(type_scale::LABEL)
        .line_height(iced::Pixels(type_scale::LINE))
        .color(if placeholder {
            Studio::TEXT_SECONDARY
        } else {
            Studio::TEXT_PRIMARY
        })
        .ellipsis(1);
    let content = row![
        container(label).width(if width == Length::Shrink {
            Length::Shrink
        } else {
            Length::Fill
        }),
        line_icon_stroked(glyphs::UP_DOWN, 10.0, Studio::TEXT_FAINT, 1.0),
    ]
    .spacing(8)
    .align_y(Vertical::Center);
    animated_container(content, std::time::Duration::ZERO)
        .width(width)
        .height(height::CONTROL)
        .padding(Padding {
            top: 0.0,
            right: 6.0,
            bottom: 0.0,
            left: 8.0,
        })
        .align((-1.0, 0.0))
        .style(|hovered| {
            Decoration::boxed(
                if hovered {
                    Studio::CONTROL_ACTIVE
                } else {
                    Studio::SURFACE_RAISED
                },
                radius::CONTROL,
                Studio::BORDER_STRONG,
                1.0,
            )
        })
        .into()
}

// ------------------------------------------------------------------- tap

/// `kTouchSlop`: how far a press may travel and still be a tap
/// (`TapGestureRecognizer`'s pre-accept slop).
pub const TAP_SLOP: f32 = 18.0;

/// `GestureDetector(onTap: ...)` around `content`: a primary press the
/// content did not take, released within [`TAP_SLOP`] of where it went down,
/// reports `on_tap` in order, as do Space and Return while it has the
/// keyboard's ring (`focus_ring`). `cursor` is the `MouseRegion`'s, if any.
pub fn tap<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    on_tap: Vec<M>,
    cursor: Option<mouse::Interaction>,
) -> Element<'a, M> {
    let pressed = on_tap.clone();
    let wrap = Wrap::<M, Option<Point>>::new(
        content,
        Box::new(move |down, event, bounds, at, shell| match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                if shell.is_event_captured() {
                    return;
                }
                if let Some(p) = at.position_over(bounds) {
                    *down = Some(p);
                    shell.capture_event();
                }
            }
            Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                if let (Some(from), Some(p)) = (*down, pointer(at)) {
                    if from.distance(p) > TAP_SLOP {
                        *down = None;
                    }
                }
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let tapped = down.take().is_some() && at.is_over(bounds);
                if tapped {
                    for m in &on_tap {
                        shell.publish(m.clone());
                    }
                    shell.capture_event();
                }
            }
            _ => {}
        }),
    );
    let wrap = match cursor {
        Some(interaction) => wrap.interaction(Box::new(move |_, bounds, at| {
            at.is_over(bounds).then_some(interaction)
        })),
        None => wrap,
    };
    stop(wrap).press(pressed).into()
}

// ------------------------------------------------------------------ keyed

/// Reconciles `trees` (the children last shown under `old_keys`) with
/// `children` under `keys`: each child takes the state of the old child with
/// its key, wherever that one was, and a new key starts afresh.
pub fn diff_keyed<'a, K: PartialEq, M>(
    old_keys: &[K],
    trees: &mut Vec<Tree>,
    keys: &[K],
    children: &[Element<'a, M>],
) {
    if old_keys.len() == trees.len() && old_keys == keys {
        // Nothing moved: diff in place.
        for (tree, child) in trees.iter_mut().zip(children) {
            tree.diff(child);
        }
        return;
    }
    let mut old: Vec<Option<Tree>> = std::mem::take(trees).into_iter().map(Some).collect();
    for (key, child) in keys.iter().zip(children) {
        let kept = old_keys
            .iter()
            .position(|k| k == key)
            .and_then(|i| old.get_mut(i).and_then(Option::take));
        trees.push(match kept {
            Some(mut tree) => {
                tree.diff(child);
                tree
            }
            None => Tree::new(child),
        });
    }
}

/// A row of children that keep their widget state by key: see the module
/// docs.
pub struct Keyed<'a, K: Copy + PartialEq + 'static, M> {
    keys: Vec<K>,
    children: Vec<Element<'a, M>>,
    vertical: bool,
    width: Length,
    height: Length,
    padding: Padding,
    align: Alignment,
}

/// A keyed row.
pub fn keyed_row<'a, K: Copy + PartialEq + 'static, M>() -> Keyed<'a, K, M> {
    Keyed {
        keys: Vec::new(),
        children: Vec::new(),
        vertical: false,
        width: Length::Shrink,
        height: Length::Shrink,
        padding: Padding::ZERO,
        align: Alignment::Start,
    }
}

/// A keyed column (the song page's lane list, whose rows Dart keyed by
/// take, bus and section).
pub fn keyed_column<'a, K: Copy + PartialEq + 'static, M>() -> Keyed<'a, K, M> {
    Keyed {
        vertical: true,
        ..keyed_row()
    }
}

impl<'a, K: Copy + PartialEq + 'static, M> Keyed<'a, K, M> {
    pub fn push(mut self, key: K, child: impl Into<Element<'a, M>>) -> Self {
        let child = child.into();
        let hint = child.as_widget().size_hint();
        self.width = self.width.enclose(hint.width);
        self.height = self.height.enclose(hint.height);
        self.keys.push(key);
        self.children.push(child);
        self
    }

    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }
}

struct KeyedState<K> {
    keys: Vec<K>,
}

impl<K: Copy + PartialEq + 'static, M> Widget<M, Theme, Renderer> for Keyed<'_, K, M> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<KeyedState<K>>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(KeyedState {
            keys: self.keys.clone(),
        })
    }

    fn children(&self) -> Vec<Tree> {
        self.children.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        let Tree {
            state, children, ..
        } = tree;
        let state = state.downcast_mut::<KeyedState<K>>();
        diff_keyed(&state.keys, children, &self.keys, &self.children);
        state.keys.clone_from(&self.keys);
    }

    fn size(&self) -> Size<Length> {
        Size::new(self.width, self.height)
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let axis = if self.vertical {
            flex::Axis::Vertical
        } else {
            flex::Axis::Horizontal
        };
        flex::resolve(
            axis,
            renderer,
            limits,
            self.width,
            self.height,
            self.padding,
            0.0,
            self.align,
            &mut self.children,
            &mut tree.children,
        )
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        operation.traverse(&mut |operation| {
            for ((child, state), layout) in self
                .children
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                child
                    .as_widget_mut()
                    .operate(state, layout, renderer, operation);
            }
        });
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
        for ((child, state), layout) in self
            .children
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                state, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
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
        self.children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((child, state), layout)| {
                child
                    .as_widget()
                    .mouse_interaction(state, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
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
        for ((child, state), layout) in self
            .children
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
        {
            child
                .as_widget()
                .draw(state, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        overlay::from_children(
            &mut self.children,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, K: Copy + PartialEq + 'static, M: 'a> From<Keyed<'a, K, M>> for Element<'a, M> {
    fn from(keyed: Keyed<'a, K, M>) -> Self {
        Element::new(keyed)
    }
}

// ------------------------------------------------------------------- menu

/// How close the menu may come to the window's edges
/// (`_MenuLayoutDelegate`'s 8 px).
pub const MENU_MARGIN: f32 = 8.0;

/// The menu's tallest; a longer list scrolls inside it.
pub const MENU_MAX_HEIGHT: f32 = 440.0;

/// `menuAnchorBelow`'s default `dy`: the gap under the trigger.
pub const ANCHOR_GAP: f32 = 4.0;

/// One entry of a studio menu (`StudioMenuItem`).
#[derive(Debug, Clone)]
pub struct MenuItem<M> {
    pub label: String,
    /// What a pick reports, in order (`onTap`).
    pub on_tap: Vec<M>,
    /// A one-line description shown faintly under the label.
    pub subtitle: Option<String>,
    pub selected: bool,
    pub danger: bool,
    /// A divider above this item.
    pub divider: bool,
}

impl<M> MenuItem<M> {
    pub fn new(label: impl Into<String>, on_tap: Vec<M>) -> Self {
        Self {
            label: label.into(),
            on_tap,
            subtitle: None,
            selected: false,
            danger: false,
            divider: false,
        }
    }

    pub fn subtitle(mut self, subtitle: Option<String>) -> Self {
        self.subtitle = subtitle;
        self
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn danger(mut self, danger: bool) -> Self {
        self.danger = danger;
        self
    }
}

/// How a [`PopupMenu`] opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opens {
    /// A primary tap on the trigger opens it just below the trigger
    /// (`showStudioMenu(context, menuAnchorBelow(context), ...)`).
    BelowOnTap,
    /// A secondary press on the trigger opens it at the press
    /// (`onSecondaryTapDown: (d) => showStudioMenu(context,
    /// d.globalPosition, ...)`).
    AtSecondaryPress,
}

/// Where `_MenuLayoutDelegate` puts a menu of `menu` size asked for at `at`
/// in a window of `window` size: at the point, pulled back inside the 8 px
/// margin at the right and the bottom, and never above or left of it.
pub fn menu_position(at: Point, menu: Size, window: Size) -> Point {
    let mut x = at.x;
    let mut y = at.y;
    if x + menu.width > window.width - MENU_MARGIN {
        x = window.width - menu.width - MENU_MARGIN;
    }
    if y + menu.height > window.height - MENU_MARGIN {
        y = window.height - menu.height - MENU_MARGIN;
    }
    Point::new(
        x.max(MENU_MARGIN).min(window.width.max(MENU_MARGIN)),
        y.max(MENU_MARGIN).min(window.height.max(MENU_MARGIN)),
    )
}

/// A trigger that opens a studio menu of items: see the module docs.
pub struct PopupMenu<'a, M> {
    trigger: Element<'a, M>,
    menu: Element<'a, M>,
    picked: Rc<Cell<bool>>,
    /// Set as Space or Return is pressed on the trigger, which opens it too.
    asked: Rc<Cell<bool>>,
    opens: Opens,
    /// What it reports as the menu opens.
    on_open: Vec<M>,
    /// See [`PopupMenu::of_card`].
    card: Option<Card>,
}

/// The card a menu is of, and the keys its rows name.
#[derive(Debug, Clone)]
struct Card {
    id: Id,
    keys: Vec<Named>,
}

impl<'a, M: Clone + 'a> PopupMenu<'a, M> {
    /// `trigger`, opening `items` in a menu `width` wide as `opens` says.
    pub fn new(
        trigger: impl Into<Element<'a, M>>,
        items: Vec<MenuItem<M>>,
        width: f32,
        opens: Opens,
    ) -> Self {
        let picked = Rc::new(Cell::new(false));
        let asked = Rc::default();
        Self {
            trigger: opener(trigger.into(), opens, &asked),
            menu: menu_scope(menu_just_placed("menu", menu_card(items, width, &picked))),
            picked,
            asked,
            opens,
            on_open: Vec::new(),
            card: None,
        }
    }

    /// `trigger`, opening `menu` (a menu card of its own, as the arrange's
    /// lane menus are) as `opens` says; whatever it reports is `on_pick`'s,
    /// and closes it.
    pub fn with_menu<A: 'a>(
        trigger: impl Into<Element<'a, M>>,
        menu: Element<'a, A>,
        on_pick: impl Fn(A) -> M + 'a,
        opens: Opens,
    ) -> Self {
        let picked = Rc::new(Cell::new(false));
        let close = Rc::clone(&picked);
        let asked = Rc::default();
        Self {
            trigger: opener(trigger.into(), opens, &asked),
            menu: menu_scope(menu_just_placed(
                "menu",
                menu.map(move |a| {
                    close.set(true);
                    on_pick(a)
                }),
            )),
            picked,
            asked,
            opens,
            on_open: Vec::new(),
            card: None,
        }
    }

    /// It is the menu of the card `id` (`focus_ring`), whose `keys` its rows
    /// name: pressed while it is open, one of them closes it and is the card's,
    /// and Escape leaves the card with the ring, as Finder leaves what was
    /// right-clicked selected, so that they do there what was read.
    pub fn of_card(mut self, id: Id, keys: impl Into<Vec<Named>>) -> Self {
        let keys = keys.into();
        self.card = Some(Card { id, keys });
        self
    }

    /// Reports `messages` as the menu opens, before any pick (a strip
    /// selects its channel as its right-click menu opens).
    pub fn on_open(mut self, messages: Vec<M>) -> Self {
        self.on_open = messages;
        self
    }
}

/// `trigger`, as a stop of the keyboard's that sets `asked` where a click opens
/// its menu: what a right click opens (a strip's menu) is asked for elsewhere
/// too (its lane's ⋯).
fn opener<'a, M: Clone + 'a>(
    trigger: Element<'a, M>,
    opens: Opens,
    asked: &Rc<Cell<bool>>,
) -> Element<'a, M> {
    let asked = Rc::clone(asked);
    match opens {
        Opens::BelowOnTap => stop(trigger)
            .press_with(move |shell| {
                asked.set(true);
                shell.request_redraw();
            })
            .into(),
        Opens::AtSecondaryPress => trigger,
    }
}

/// The widest a menu grows to fit its longest row (the window holds it
/// narrower still): past it, a row is cut in the middle.
pub const MENU_MAX_WIDTH: f32 = 360.0;

/// The width a menu of `items` takes: `width`, or wider, up to
/// [`MENU_MAX_WIDTH`], where its longest row needs it (a row's label or its
/// subtitle, its 14 px inset either side, the check column on a menu with a
/// current item, and the card's outline). At a fixed 160 px, a bus named "Long Reverb
/// Hall Bus Name" and its copy both read "Long Reverb H…".
pub fn menu_width<M>(items: &[MenuItem<M>], width: f32) -> f32 {
    let checks = items.iter().any(|i| i.selected);
    let chrome = 2.0 * 14.0
        + 2.0
        + if checks {
            CHECK_COLUMN + CHECK_GAP
        } else {
            0.0
        };
    let longest = items
        .iter()
        .map(|item| {
            let (_, font) = label_style(item);
            let subtitle = item.subtitle.as_deref().map_or(0.0, |subtitle| {
                line_width(subtitle, SUBTITLE_SIZE, font::REGULAR)
            });
            line_width(&item.label, 13.0, font).max(subtitle)
        })
        .fold(0.0f32, f32::max);
    (longest.ceil() + chrome).clamp(width, MENU_MAX_WIDTH.max(width))
}

/// The menu card (`_showStudioMenu`'s `Material` + `Container`): rows in a
/// scroll view capped at [`MENU_MAX_HEIGHT`], on `Studio.surfaceRaised`,
/// radius 10, a `Studio.border` outline.
fn menu_card<'a, M: Clone + 'a>(
    items: Vec<MenuItem<M>>,
    width: f32,
    picked: &Rc<Cell<bool>>,
) -> Element<'a, M> {
    // The current item's check has a column of its own, on every row: at
    // the end of a row's text it read as part of its description
    // ("…bypassed,✓").
    let checks = items.iter().any(|i| i.selected);
    let mut rows = Column::new().width(Length::Fill);
    for item in items {
        if item.divider {
            rows = rows.push(menu_divider());
        }
        rows = rows.push(MenuRow::new(item, Rc::clone(picked), checks));
    }
    container(no_scrollbar(scrollable(rows)))
        .width(width)
        .max_height(MENU_MAX_HEIGHT)
        // Inside the 1 px border (the decoration's padding).
        .padding(1)
        .style(theme::menu)
        .clip(true)
        .into()
}

/// `_MenuDivider`: `Divider(height: 9, thickness: 1, color: Studio.border)`.
fn menu_divider<'a, M: 'a>() -> Element<'a, M> {
    container(
        container(Space::new())
            .width(Length::Fill)
            .height(1)
            .style(theme::fill(Studio::BORDER)),
    )
    .height(9)
    .align_y(Vertical::Center)
    .into()
}

#[derive(Debug, Default)]
struct PopupState {
    /// Where the open menu is anchored, from the trigger's top-left.
    open: Option<Vector>,
    /// The menu just opened: its next layout scrolls its current item into
    /// view ([`reveal_current`]).
    reveal: bool,
    /// A primary press on the trigger that may become the opening tap.
    down: Option<Point>,
    /// What lies around the open menu, a tap on which closes it.
    barrier: MenuBarrier,
    /// What the open menu shows under the pointer, for the overlays it
    /// hands on to report (`handed_on`).
    own: mouse::Interaction,
}

impl<'a, M: Clone + 'a> Widget<M, Theme, Renderer> for PopupMenu<'a, M> {
    fn size(&self) -> Size<Length> {
        self.trigger.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.trigger.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<PopupState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(PopupState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.trigger), Tree::new(&self.menu)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.children.resize_with(2, Tree::empty);
        tree.children[0].diff(&self.trigger);
        tree.children[1].diff(&self.menu);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.trigger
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
        self.trigger.as_widget().draw(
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
        self.trigger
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
        self.trigger.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        let bounds = layout.bounds();
        let state = tree.state.downcast_mut::<PopupState>();
        let was_open = state.open.is_some();
        let open = |state: &mut PopupState, at: Vector, shell: &mut Shell<'_, M>| {
            state.open = Some(at);
            state.barrier = MenuBarrier::opened();
            shell.capture_event();
            shell.invalidate_layout();
            shell.request_redraw();
        };
        match (self.opens, event) {
            _ if self.asked.take() => {
                open(state, Vector::new(0.0, bounds.height + ANCHOR_GAP), shell);
            }
            (Opens::BelowOnTap, Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))) => {
                if shell.is_event_captured() {
                    return;
                }
                if let Some(p) = cursor.position_over(bounds) {
                    state.down = Some(p);
                    shell.capture_event();
                }
            }
            (Opens::BelowOnTap, Event::Mouse(mouse::Event::CursorMoved { .. })) => {
                if let (Some(from), Some(p)) = (state.down, pointer(cursor)) {
                    if from.distance(p) > TAP_SLOP {
                        state.down = None;
                    }
                }
            }
            (
                Opens::BelowOnTap,
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
            ) => {
                if state.down.take().is_some() && cursor.is_over(bounds) {
                    open(state, Vector::new(0.0, bounds.height + ANCHOR_GAP), shell);
                }
            }
            (
                Opens::AtSecondaryPress,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
            ) => {
                if shell.is_event_captured() {
                    return;
                }
                if let Some(p) = cursor.position_over(bounds) {
                    open(state, p - bounds.position(), shell);
                }
            }
            _ => {}
        }
        // The menu opens fresh, scrolled to show its current item (or at its
        // top): its tree outlived the last opening, and a long list (the
        // presets) reopened where it was scrolled, so a click where a row had
        // been picked another; opened at its top, a current preset far down
        // the list was checked out of sight.
        if !was_open && state.open.is_some() {
            tree.children[1] = Tree::new(&self.menu);
            state.reveal = true;
            for m in &self.on_open {
                shell.publish(m.clone());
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
        let inner = self.trigger.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        );
        // The dropdowns and route chips sit in `MouseRegion(cursor: click)`.
        if self.opens == Opens::BelowOnTap
            && inner == mouse::Interaction::None
            && cursor.is_over(layout.bounds())
        {
            return mouse::Interaction::Pointer;
        }
        inner
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        let Tree {
            state, children, ..
        } = tree;
        let state = state.downcast_mut::<PopupState>();
        let [trigger_tree, menu_tree] = children.as_mut_slice() else {
            return None;
        };
        match state.open {
            Some(offset) => Some(overlay::Element::new(Box::new(MenuOverlay {
                menu: &mut self.menu,
                tree: menu_tree,
                state,
                at: layout.bounds().position() + offset + translation,
                picked: Rc::clone(&self.picked),
                card: self.card.as_ref(),
                seen: handed_on::Seen::default(),
            }))),
            None => self.trigger.as_widget_mut().overlay(
                trigger_tree,
                layout,
                renderer,
                viewport,
                translation,
            ),
        }
    }
}

impl<'a, M: Clone + 'a> From<PopupMenu<'a, M>> for Element<'a, M> {
    fn from(menu: PopupMenu<'a, M>) -> Self {
        Element::new(menu)
    }
}

/// The open menu over the whole window: a barrier with no color, so a tap
/// outside the menu (`menu_barrier`: not the second of the double click that
/// opened it), Escape or the window losing the focus closes it, and nothing
/// beneath sees the pointer or the keyboard meanwhile.
struct MenuOverlay<'a, 'b, M> {
    menu: &'b mut Element<'a, M>,
    tree: &'b mut Tree,
    state: &'b mut PopupState,
    at: Point,
    picked: Rc<Cell<bool>>,
    card: Option<&'b Card>,
    /// Where the overlays it hands on saw the pointer (`handed_on`).
    seen: handed_on::Seen,
}

impl<M> MenuOverlay<'_, '_, M> {
    fn close(&mut self, shell: &mut Shell<'_, M>) {
        self.state.open = None;
        focus_traversal::closed(self.tree);
        shell.invalidate_layout();
        shell.request_redraw();
    }
}

impl<M> overlay::Overlay<M, Theme, Renderer> for MenuOverlay<'_, '_, M> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        // `BoxConstraints.loose(biggest).deflate(EdgeInsets.all(8))`.
        let limits = layout::Limits::new(
            Size::ZERO,
            Size::new(
                (bounds.width - 2.0 * MENU_MARGIN).max(0.0),
                (bounds.height - 2.0 * MENU_MARGIN).max(0.0),
            ),
        );
        let node = self
            .menu
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        let at = menu_position(self.at, node.size(), bounds);
        let node = node.move_to(at);
        if std::mem::take(&mut self.state.reveal) {
            reveal_current(self.menu, self.tree, &node, renderer);
        }
        layout::Node::with_children(bounds, vec![node])
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        let cursor = handed_on::cursor(cursor, &self.seen);
        let Some(menu) = layout.children().next() else {
            return;
        };
        self.menu.as_widget().draw(
            self.tree,
            renderer,
            theme,
            style,
            menu,
            cursor,
            &layout.bounds(),
        );
    }

    fn operate(&mut self, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        if let Some(menu) = layout.children().next() {
            self.menu
                .as_widget_mut()
                .operate(self.tree, menu, renderer, operation);
        }
    }

    // The menu's own overlays (a tooltip in one of its rows), handed on:
    // without, none would show, as a cut name's tip in the marker menu's
    // header never did.
    //
    // Handed on as they are, a tip showing over the menu took the pointer's
    // interaction from it, and the page beneath had the real cursor
    // (`handed_on`).
    fn overlay<'c>(
        &'c mut self,
        layout: Layout<'c>,
        renderer: &Renderer,
    ) -> Option<overlay::Element<'c, M, Theme, Renderer>> {
        self.seen.set(None);
        let menu = layout.children().next()?;
        let overlay = self.menu.as_widget_mut().overlay(
            self.tree,
            menu,
            renderer,
            &layout.bounds(),
            Vector::ZERO,
        )?;
        Some(handed_on::wrap(overlay, self.state.own, &self.seen))
    }

    fn update(
        &mut self,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, M>,
    ) {
        // The pointer, and what the menu shows under it, for the overlays
        // it hands on to report.
        let cursor = handed_on::cursor(cursor, &self.seen);
        let own = overlay::Overlay::<M, Theme, Renderer>::mouse_interaction(
            self, layout, cursor, renderer,
        );
        self.state.own = own;
        let Some(menu) = layout.children().next() else {
            return;
        };
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(key),
            modifiers,
            repeat,
            ..
        }) = event
        {
            if *key == Named::Escape {
                self.close(shell);
                if let Some(card) = self.card {
                    focus_ring::give(card.id.clone());
                }
                shell.capture_event();
                return;
            }
            // (Return is a row's, if one has the ring.)
            let its = self.card.filter(|card| {
                card.keys.contains(key) && !(*key == Named::Enter && focus_ring::shows())
            });
            if let Some(card) = its.filter(|_| modifiers.is_empty() && !repeat) {
                self.close(shell);
                // Which has this key next, as the page is handed it.
                focus_ring::give(card.id.clone());
                return;
            }
        }
        // As a Mac's menu goes with its app's focus.
        // (Closed, it has the event no more: its scope would come up again, and
        // take the ring from what the menu gives it back to.)
        if let Event::Window(window::Event::Unfocused) = event {
            self.close(shell);
            return;
        }
        let (tapped, taken) = self
            .state
            .barrier
            .event(event, menu.bounds(), cursor, shell);
        if tapped {
            self.close(shell);
        }
        if taken {
            shell.capture_event();
            return;
        }
        self.menu.as_widget_mut().update(
            self.tree,
            event,
            menu,
            cursor,
            renderer,
            clipboard,
            shell,
            &layout.bounds(),
        );
        if self.picked.replace(false) {
            self.close(shell);
        }
        if barrier_holds(event) {
            shell.capture_event();
        }
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let interaction =
            layout
                .children()
                .next()
                .map_or_else(mouse::Interaction::default, |menu| {
                    self.menu.as_widget().mouse_interaction(
                        self.tree,
                        menu,
                        cursor,
                        &layout.bounds(),
                        renderer,
                    )
                });
        if interaction == mouse::Interaction::None {
            mouse::Interaction::Idle
        } else {
            interaction
        }
    }
}

/// `content`, marked as its menu's current row for [`reveal_current`] (the
/// studio menus' rows, `track_context_menu::MenuRow`, which are buttons).
pub(crate) fn current_row<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    Element::new(Current {
        content: content.into(),
    })
}

/// [`current_row`]'s widget: its content, reporting [`CurrentRow`].
struct Current<'a, M> {
    content: Element<'a, M>,
}

impl<M> Widget<M, Theme, Renderer> for Current<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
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
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.custom(None, layout.bounds(), &mut CurrentRow);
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

    // The row's tooltip (a name cut to fit, whole): the current row of a
    // menu showed none, where every other row did.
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

/// Scrolls the menu laid out as `node` so its current row shows, centred
/// where the list allows; a menu with no current row, or one that fits,
/// stays at its top. The studio menus (`track_context_menu::MenuHost`)
/// and the technique library's tag menu open this way too.
pub(crate) fn reveal_current<M>(
    menu: &mut Element<'_, M>,
    tree: &mut Tree,
    node: &layout::Node,
    renderer: &Renderer,
) {
    /// The list's bounds and its content's, and the current row's.
    #[derive(Default)]
    struct Find {
        list: Option<(Rectangle, Rectangle)>,
        row: Option<Rectangle>,
    }
    impl Operation for Find {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn scrollable(
            &mut self,
            _id: Option<&Id>,
            bounds: Rectangle,
            content_bounds: Rectangle,
            _translation: Vector,
            _state: &mut dyn operation::Scrollable,
        ) {
            self.list.get_or_insert((bounds, content_bounds));
        }
        fn custom(&mut self, _id: Option<&Id>, bounds: Rectangle, state: &mut dyn Any) {
            if state.is::<CurrentRow>() {
                self.row.get_or_insert(bounds);
            }
        }
    }
    /// Scrolls the list to `0` down.
    struct ScrollTo(f32);
    impl Operation for ScrollTo {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn scrollable(
            &mut self,
            _id: Option<&Id>,
            _bounds: Rectangle,
            _content_bounds: Rectangle,
            _translation: Vector,
            state: &mut dyn operation::Scrollable,
        ) {
            state.scroll_to(AbsoluteOffset {
                x: None,
                y: Some(self.0),
            });
        }
    }
    let layout = Layout::new(node);
    let mut find = Find::default();
    menu.as_widget_mut()
        .operate(tree, layout, renderer, &mut find);
    let (Some((list, content)), Some(row)) = (find.list, find.row) else {
        return;
    };
    let room = content.height - list.height;
    if room <= 0.0 {
        return;
    }
    let y = (row.y - content.y + row.height / 2.0 - list.height / 2.0).clamp(0.0, room);
    menu.as_widget_mut()
        .operate(tree, layout, renderer, &mut ScrollTo(y));
}

/// The check column's width (the check glyph's) and its gap from the text.
const CHECK_COLUMN: f32 = 14.0;
const CHECK_GAP: f32 = 10.0;

/// A row's subtitle's text size.
const SUBTITLE_SIZE: f32 = 10.5;

/// A row label's line (13 px text, line height 1.3), which the check is
/// centred on.
const LABEL_LINE: f32 = 13.0 * 1.3;

/// `_MenuRow`: an `InkWell` row — `Studio.hover` under the pointer — with
/// the label, its optional subtitle, and, in a menu with a current item, a
/// column for that item's check, level with its label. A pick reports the
/// item's messages and closes the menu.
struct MenuRow<'a, M> {
    content: Element<'a, M>,
    on_tap: Vec<M>,
    picked: Rc<Cell<bool>>,
    /// The menu's current item.
    current: bool,
}

/// A row's label colour and weight: the inspector menus' (`DESIGN.md`,
/// Menus, `track_context_menu::MenuRow`), so every menu marks its current
/// item alike — the label in medium weight, an [`SELECTED_CHECK`] check at
/// its end. (Here the label went coral, there it stayed white.)
fn label_style<M>(item: &MenuItem<M>) -> (iced::Color, iced::Font) {
    let row = StudioRow::new("", ())
        .danger(item.danger)
        .selected(item.selected);
    (row.color(), row.font())
}

impl<'a, M: Clone + 'a> MenuRow<'a, M> {
    /// `item`'s row; `checks` when its menu has a current item, which
    /// gives every row the check's column.
    fn new(item: MenuItem<M>, picked: Rc<Cell<bool>>, checks: bool) -> Self {
        let (color, font) = label_style(&item);
        // One line, as the inspector's menus set a name: a long bus name
        // ("Long Reverb Hall Bus Name") was cut without an ellipsis; cut at
        // its end, it read as its copy did. Cut in the middle, the end shows,
        // and the whole name in a tooltip while it is cut (past the menu's
        // widest), as everywhere a name is cut.
        let name = item.label.clone();
        let mut labels = column![name_tooltip(
            container(
                studio_text(item.label)
                    .size(13.0)
                    .line_height(iced::Pixels(LABEL_LINE))
                    .font(font)
                    .color(color)
                    .ellipsis_middle()
            )
            .width(Length::Fill)
            .clip(true),
            name,
        )];
        if let Some(subtitle) = item.subtitle {
            labels = labels.push(Space::new().height(2)).push(
                text(subtitle)
                    .size(SUBTITLE_SIZE)
                    .line_height(1.3)
                    .color(Studio::TEXT_FAINT),
            );
        }
        let content: Element<'a, M> = if checks {
            let check: Element<'a, M> = if item.selected {
                icons::icon(Icon::Check, CHECK_COLUMN, SELECTED_CHECK).into()
            } else {
                Space::new().into()
            };
            row![
                labels.width(Length::Fill),
                container(check).width(CHECK_COLUMN).center_y(LABEL_LINE),
            ]
            .spacing(CHECK_GAP)
            .align_y(Vertical::Top)
            .into()
        } else {
            row![labels.width(Length::Fill)]
                .align_y(Vertical::Center)
                .into()
        };
        Self {
            content: container(content).padding([9, 14]).into(),
            on_tap: item.on_tap,
            picked,
            current: item.selected,
        }
    }
}

impl<M: Clone> Widget<M, Theme, Renderer> for MenuRow<'_, M> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<RowState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(RowState::default())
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
        let limits = limits.width(Length::Fill);
        let node = self
            .content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, &limits);
        let size = limits.resolve(Length::Fill, Length::Shrink, node.size());
        layout::Node::with_children(size, vec![node])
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
        use iced::advanced::Renderer as _;
        if cursor.is_over(layout.bounds()) {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: layout.bounds(),
                    border: Border::default(),
                    shadow: Shadow::default(),
                    snap: false,
                },
                Background::Color(Studio::HOVER),
            );
        }
        if let Some(content) = layout.children().next() {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                content,
                cursor,
                viewport,
            );
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(content) = layout.children().next() {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                content,
                renderer,
                operation,
            );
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
        // The label's tooltip (a name cut short) follows the pointer and
        // the frames; nothing in a row takes a press of its own.
        if let Some(content) = layout.children().next() {
            self.content.as_widget_mut().update(
                &mut tree.children[0],
                event,
                content,
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
        let state = tree.state.downcast_mut::<RowState>();
        let bounds = layout.bounds();
        let hovered = cursor.is_over(bounds);
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) if hovered => {
                state.pressed = true;
                shell.capture_event();
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                let tapped = std::mem::take(&mut state.pressed) && hovered;
                if tapped {
                    for m in &self.on_tap {
                        shell.publish(m.clone());
                    }
                    self.picked.set(true);
                    shell.capture_event();
                }
            }
            // The hover fill follows the pointer.
            Event::Mouse(mouse::Event::CursorMoved { .. }) if hovered != state.hovered => {
                state.hovered = hovered;
                shell.request_redraw();
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        _tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        _renderer: &Renderer,
    ) -> mouse::Interaction {
        if cursor.is_over(layout.bounds()) {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
    }

    // The label's tooltip, handed on to the menu (which hands it on to the
    // window).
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
            layout.children().next()?,
            renderer,
            viewport,
            translation,
        )
    }
}

#[derive(Debug, Default)]
struct RowState {
    pressed: bool,
    hovered: bool,
}

impl<'a, M: Clone + 'a> From<MenuRow<'a, M>> for Element<'a, M> {
    fn from(row: MenuRow<'a, M>) -> Self {
        let current = row.current;
        let (on_tap, picked) = (row.on_tap.clone(), Rc::clone(&row.picked));
        let row = stop(Element::new(row))
            .radius(0.0)
            .press_with(move |shell| {
                for m in &on_tap {
                    shell.publish(m.clone());
                }
                picked.set(true);
            });
        if current {
            current_row(row)
        } else {
            row.into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::song_practice_detail::widgets::track_context_menu::argb;

    #[test]
    fn a_row_marks_the_current_item_as_the_inspector_menus_do() {
        // The current item: a white label in medium weight, and the
        // inspector menus' check (the label was coral here).
        let item = MenuItem::new("Master", vec![()]).selected(true);
        assert_eq!(
            label_style(&item),
            (Studio::TEXT_PRIMARY, crate::ui::core::theme::font::MEDIUM)
        );
        let plain = MenuItem::new("Bus 1", vec![()]);
        assert_eq!(
            label_style(&plain),
            (Studio::TEXT_PRIMARY, crate::ui::core::theme::font::REGULAR)
        );
        assert_eq!(SELECTED_CHECK, Studio::ACCENT_BRIGHT);
    }

    #[test]
    fn argb_reads_like_flutters_color() {
        let c = argb(0xFFE3_604E);
        assert_eq!(c.into_rgba8(), [0xE3, 0x60, 0x4E, 0xFF]);
        let half = argb(0x8000_00FF);
        assert_eq!(half.into_rgba8(), [0, 0, 0xFF, 0x80]);
    }

    #[test]
    fn the_menu_opens_at_the_point_and_stays_inside_the_window() {
        let window = Size::new(800.0, 600.0);
        let menu = Size::new(160.0, 100.0);
        assert_eq!(
            menu_position(Point::new(100.0, 50.0), menu, window),
            Point::new(100.0, 50.0)
        );
        // Past the right and bottom edges: pulled back inside the margin.
        assert_eq!(
            menu_position(Point::new(700.0, 550.0), menu, window),
            Point::new(800.0 - 160.0 - 8.0, 600.0 - 100.0 - 8.0)
        );
        // Never above or left of the margin.
        assert_eq!(
            menu_position(Point::new(2.0, 1.0), menu, window),
            Point::new(8.0, 8.0)
        );
    }

    /// A menu asked for near the window's foot is pulled up over its
    /// trigger (a mixer strip's "Add effect"), and a double click on the
    /// trigger picked whichever row had come up under it. What the first
    /// click opened takes no second near it for a double click's interval;
    /// a click on a row away from it is meant at once.
    #[test]
    fn a_double_click_on_a_trigger_its_menu_covers_picks_nothing() {
        use crate::ui::core::widgets::animated::testing::{Frames, MS};
        use crate::ui::core::widgets::confirm_dialog::settle;
        use crate::ui::core::widgets::held_modifiers::track;
        use crate::ui::core::widgets::last_press;
        use crate::ui::core::widgets::pan_zoom::testing::handled_at;
        use iced::time::{Duration, Instant};
        #[derive(Debug, Clone, PartialEq)]
        struct Add(usize);
        let click = [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ];
        let view = || {
            let items = (0..5)
                .map(|n| MenuItem::new(format!("Effect {n}"), vec![Add(n)]))
                .collect();
            let trigger = container(Space::new()).width(80).height(24);
            let menu = PopupMenu::new(trigger, items, 160.0, Opens::BelowOnTap);
            track(
                container(menu)
                    .height(Length::Fill)
                    .align_y(Vertical::Bottom),
            )
        };
        let on_trigger = Point::new(40.0, 190.0);
        let row_above = Point::new(40.0, 120.0);
        // What a click on the trigger, then one at `at`, `after` it, picked.
        let picked = |at: Point, after: Duration| {
            last_press::forget();
            let mut window = Frames::new(Size::new(300.0, 200.0));
            window.point_at(on_trigger);
            let t0 = Instant::now();
            let _ = window.frame(view(), &[], t0 - 100 * MS);
            let (_, first) = handled_at(t0, || window.frame_messages(view(), &click, t0));
            assert_eq!(first, [], "it opens");
            let second = t0 + after;
            let _ = window.drawn(view, t0 + 16 * MS, second - MS);
            window.point_at(at);
            handled_at(second, || window.frame_messages(view(), &click, second)).1
        };
        assert_eq!(picked(on_trigger, 200 * MS), []);
        assert_eq!(picked(on_trigger, settle() * 4 / 5), []);
        assert_eq!(picked(row_above, 200 * MS).len(), 1);
        // It covers the trigger: a click there once it has settled picks.
        assert_eq!(picked(on_trigger, settle() + 100 * MS).len(), 1);
    }

    #[test]
    fn a_held_tap_and_a_held_row_have_the_pointer_alone() {
        use crate::ui::core::widgets::animated::testing::{Frames, MS};
        use crate::ui::core::widgets::gesture::testing::assert_held_alone;
        use crate::ui::core::widgets::held_modifiers::track;
        use crate::ui::core::widgets::{last_press, one_button};
        use iced::time::Instant;
        let size = Size::new(80.0, 24.0);
        assert_held_alone(size, &[Point::new(40.0, 12.0)], || {
            tap(Space::new().width(80).height(24), vec!["tapped"], None)
        });
        // The trigger's click with another button in it opens the menu, and a
        // row's picks it: neither closes it, nor picks twice.
        last_press::forget();
        one_button::let_go();
        let view = || {
            let items = vec![MenuItem::new("Effect", vec!["picked"])];
            let trigger = container(Space::new()).width(80).height(24);
            track(PopupMenu::new(trigger, items, 160.0, Opens::BelowOnTap))
        };
        let button = |button, down| {
            Event::Mouse(if down {
                mouse::Event::ButtonPressed(button)
            } else {
                mouse::Event::ButtonReleased(button)
            })
        };
        let click = [
            button(mouse::Button::Left, true),
            button(mouse::Button::Right, true),
            button(mouse::Button::Right, false),
            button(mouse::Button::Left, false),
        ];
        let mut window = Frames::new(Size::new(300.0, 200.0));
        let t0 = Instant::now();
        window.point_at(Point::new(40.0, 12.0));
        let (_, sent) = window.frame_messages(view(), &click, t0);
        assert_eq!(sent, [""; 0]);
        window.frame(view(), &[], t0 + 1000 * MS);
        window.point_at(Point::new(60.0, 48.0));
        let (_, sent) = window.frame_messages(view(), &click, t0 + 2000 * MS);
        assert_eq!(sent, ["picked"]);
    }

    /// A menu stayed open as another app came to the front, and its rows
    /// worked once back, where a Mac's menu closes.
    #[test]
    fn a_menu_closes_as_the_window_loses_the_focus() {
        use crate::ui::core::widgets::animated::testing::{Frames, MS};
        use iced::time::Instant;
        let click = [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ];
        // What a click on its row picked, `meanwhile` first.
        let picked = |meanwhile: &[Event]| {
            let view = || {
                let items = vec![MenuItem::new("Effect", vec![()])];
                let trigger = container(Space::new()).width(80).height(24);
                Element::from(PopupMenu::new(trigger, items, 160.0, Opens::BelowOnTap))
            };
            let mut window = Frames::new(Size::new(300.0, 200.0));
            let t0 = Instant::now();
            window.point_at(Point::new(40.0, 12.0));
            let _ = window.frame(view(), &click, t0);
            let _ = window.frame(view(), meanwhile, t0 + 1000 * MS);
            window.point_at(Point::new(60.0, 48.0));
            window.frame_messages(view(), &click, t0 + 2000 * MS).1
        };
        assert_eq!(picked(&[]), [()]);
        let away = [window::Event::Unfocused, window::Event::Focused].map(Event::Window);
        assert_eq!(picked(&away), []);
    }

    /// Escape closed a menu, and a click on what it covered came in the
    /// same slow frame's batch: iced left off where the menu closed, the run
    /// loop took the click's events for the ones left, and handed them in
    /// again. A mute was muted and unmuted.
    #[test]
    fn a_click_batched_behind_the_escape_that_closed_a_menu_counts_once() {
        use crate::ui::core::widgets::animated::testing::{move_to, Frames, MS};
        use iced::time::Instant;
        #[derive(Debug, Clone, PartialEq)]
        enum Did {
            Picked,
            Muted,
        }
        let [press, release] = [mouse::Event::ButtonPressed, mouse::Event::ButtonReleased]
            .map(|event| Event::Mouse(event(mouse::Button::Left)));
        let view = || {
            let items = vec![MenuItem::new("Effect", vec![Did::Picked])];
            let trigger = container(Space::new()).width(80).height(24);
            let mute = iced::widget::button(Space::new()).width(80).height(24);
            row![
                PopupMenu::new(trigger, items, 160.0, Opens::BelowOnTap),
                Space::new().width(100),
                mute.on_press(Did::Muted),
            ]
        };
        let mut window = Frames::new(Size::new(300.0, 200.0));
        window.point_at(Point::new(40.0, 12.0));
        let t0 = Instant::now();
        let open = [press.clone(), release.clone()];
        let _ = window.frame(view(), &open, t0);
        let mute = Point::new(220.0, 12.0);
        window.point_at(mute);
        let _ = window.frame(view(), &[], t0 + 16 * MS);
        let open = window.interaction() != mouse::Interaction::Pointer;
        assert!(open, "the menu covers it");
        // Held since it closed what lay over the menu: a first press the run
        // loop hands in alone, and none of its call is left off.
        let mut escape = iced_test::simulator::press_key(
            iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
            None,
        );
        if let Event::Keyboard(iced::keyboard::Event::KeyPressed { repeat, .. }) = &mut escape {
            *repeat = true;
        }
        // The hand on its way there: as many events after the Escape, in the
        // same call, as the click has.
        let moves = [Point::new(130.0, 60.0), mute].map(move_to);
        let mut events = [&[escape][..], &moves, &[press, release]].concat();
        let mut did = Vec::new();
        for n in 2.. {
            if events.is_empty() {
                break;
            }
            let (messages, rest) = window.pass(view(), &events, t0 + n * 16 * MS);
            assert!(rest.len() < events.len(), "each pass handles some");
            did.extend(messages);
            events = rest;
        }
        assert_eq!(did, [Did::Muted]);
    }

    // Closed as the window lost the focus, the menu had the event
    // after that, and took the ring again to a row that is not there.
    #[test]
    fn a_menu_closed_by_the_window_losing_the_focus_gives_the_ring_back() {
        use crate::ui::core::widgets::focus_ring::testing::key;
        use crate::ui::core::widgets::focus_traversal::page_scope;
        use crate::ui::core::widgets::focus_traversal::testing::Window;
        use iced::keyboard::key::Named;

        let view = || {
            let items = vec![MenuItem::new("Effect", vec!["picked"])];
            let trigger = container(Space::new()).width(80).height(24);
            let menu = PopupMenu::new(trigger, items, 160.0, Opens::BelowOnTap);
            page_scope(Element::from(menu))
        };
        let mut shown = Window::new(Size::new(300.0, 200.0), view);
        shown.reach(Point::new(40.0, 12.0));
        let trigger = shown.ring();
        assert!(trigger.is_some());
        shown.does(key(Named::Space));
        shown.wait(std::time::Duration::from_secs(1));
        assert_ne!(shown.ring(), trigger, "in the menu");
        shown.does(Event::Window(window::Event::Unfocused));
        shown.does(Event::Window(window::Event::Focused));
        assert_eq!(shown.ring(), trigger);
        // And it opens it again.
        shown.does(key(Named::Space));
        shown.wait(std::time::Duration::from_secs(1));
        assert_eq!(shown.does(key(Named::Enter)), ["picked"]);
    }
}
