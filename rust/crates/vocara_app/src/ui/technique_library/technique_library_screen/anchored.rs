//! A trigger with, while it is open, a menu anchored under it: the tag
//! filter's dropdown (`_TagMenuRoute`, a `PopupRoute` laid out by
//! `_TagMenuDelegate`).
//!
//! The menu right-aligns under the trigger, 6 px below it, kept 8 px inside
//! the window; it is laid out within the window less those 8 px all round.
//! Like the popup route, it is modal with no barrier color: a tap outside
//! the menu (`menu_barrier`: not the second of the double click that opened
//! it), Escape or the window losing the focus dismisses it, and while it is
//! open nothing beneath sees the pointer or the keyboard. The menu is drawn
//! from the current state on every view, so a reload landing while it is
//! open updates it (Dart rebuilt it with a `ListenableBuilder` for that).
//! It opens scrolled to its current row (`current_row`), as a macOS pop-up
//! menu opens at its checked item: it opened at its top, the checked tag
//! out of sight below.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::{
    keyboard, mouse, window, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme,
    Vector,
};

use crate::ui::core::widgets::focus_traversal::menu_scope;
use crate::ui::core::widgets::gesture::barrier_holds;
use crate::ui::core::widgets::handed_on;
use crate::ui::core::widgets::just_placed::menu_just_placed;
use crate::ui::core::widgets::menu_barrier::MenuBarrier;
use crate::ui::song_practice_detail::widgets::mixer_shared::reveal_current;

/// The gap between the trigger's bottom and the menu.
pub const GAP: f32 = 6.0;
/// How close the menu may come to the window's edges.
pub const MARGIN: f32 = 8.0;

/// See the module docs.
pub struct Anchored<'a, M> {
    trigger: Element<'a, M, Theme, Renderer>,
    menu: Option<Element<'a, M, Theme, Renderer>>,
    on_dismiss: M,
}

impl<'a, M: 'a> Anchored<'a, M> {
    /// `trigger`, with `menu` open under it when `Some`; a tap outside the
    /// menu, Escape or the window losing the focus reports `on_dismiss`.
    pub fn new(
        trigger: impl Into<Element<'a, M, Theme, Renderer>>,
        menu: Option<Element<'a, M, Theme, Renderer>>,
        on_dismiss: M,
    ) -> Self {
        Self {
            trigger: trigger.into(),
            menu: menu.map(|menu| menu_scope(menu_just_placed("menu", menu))),
            on_dismiss,
        }
    }
}

/// Where `_TagMenuDelegate` puts a menu of `menu` size in a window of
/// `window` size, anchored to `anchor`: right-aligned under it, then pulled
/// back inside the margin.
pub fn position(anchor: Rectangle, menu: Size, window: Size) -> Point {
    let mut x = anchor.x + anchor.width - menu.width;
    let mut y = anchor.y + anchor.height + GAP;
    if x + menu.width > window.width - MARGIN {
        x = window.width - menu.width - MARGIN;
    }
    if y + menu.height > window.height - MARGIN {
        y = window.height - menu.height - MARGIN;
    }
    Point::new(
        x.max(MARGIN).min(window.width.max(MARGIN)),
        y.max(MARGIN).min(window.height.max(MARGIN)),
    )
}

impl<'a, M: Clone + 'a> Widget<M, Theme, Renderer> for Anchored<'a, M> {
    fn size(&self) -> Size<Length> {
        self.trigger.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.trigger.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Barrier>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Barrier::opened())
    }

    fn children(&self) -> Vec<Tree> {
        vec![
            Tree::new(&self.trigger),
            self.menu.as_ref().map_or_else(Tree::empty, Tree::new),
        ]
    }

    fn diff(&self, tree: &mut Tree) {
        let barrier = tree.state.downcast_mut::<Barrier>();
        if self.menu.is_none() || !barrier.laid_out {
            // It goes with the menu, and comes anew as that opens.
            *barrier = Barrier::opened();
        }
        tree.children.resize_with(2, Tree::empty);
        tree.children[0].diff(&self.trigger);
        match &self.menu {
            Some(menu) => tree.children[1].diff(menu),
            None => tree.children[1] = Tree::empty(),
        }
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
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.trigger.as_widget().mouse_interaction(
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
        let Tree {
            state, children, ..
        } = tree;
        let [trigger_tree, menu_tree] = children.as_mut_slice() else {
            return None;
        };
        match &mut self.menu {
            Some(menu) => {
                let Barrier {
                    around,
                    own,
                    laid_out,
                } = state.downcast_mut::<Barrier>();
                Some(overlay::Element::new(Box::new(Menu {
                    menu,
                    tree: menu_tree,
                    anchor: layout.bounds() + translation,
                    barrier: around,
                    own,
                    laid_out,
                    seen: handed_on::Seen::default(),
                    on_dismiss: self.on_dismiss.clone(),
                })))
            }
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

impl<'a, M: Clone + 'a> From<Anchored<'a, M>> for Element<'a, M, Theme, Renderer> {
    fn from(anchored: Anchored<'a, M>) -> Self {
        Element::new(anchored)
    }
}

/// The menu's barrier, and what the open menu shows under the pointer, for
/// the overlays it hands on to report (`handed_on`).
#[derive(Debug)]
struct Barrier {
    around: MenuBarrier,
    own: mouse::Interaction,
    /// The open menu has been laid out (scrolled to its current row).
    laid_out: bool,
}

impl Barrier {
    /// That of a menu that opens now.
    fn opened() -> Self {
        Self {
            around: MenuBarrier::opened(),
            own: mouse::Interaction::default(),
            laid_out: false,
        }
    }
}

/// The open menu over the whole window.
struct Menu<'a, 'b, M> {
    menu: &'b mut Element<'a, M, Theme, Renderer>,
    tree: &'b mut Tree,
    anchor: Rectangle,
    /// [`Barrier::around`].
    barrier: &'b mut MenuBarrier,
    /// What the menu shows under the pointer ([`Barrier::own`]).
    own: &'b mut mouse::Interaction,
    /// [`Barrier::laid_out`].
    laid_out: &'b mut bool,
    /// Where the overlays it hands on saw the pointer (`handed_on`).
    seen: handed_on::Seen,
    on_dismiss: M,
}

impl<M: Clone> overlay::Overlay<M, Theme, Renderer> for Menu<'_, '_, M> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        let limits = layout::Limits::new(
            Size::ZERO,
            Size::new(
                (bounds.width - 2.0 * MARGIN).max(0.0),
                (bounds.height - 2.0 * MARGIN).max(0.0),
            ),
        );
        let node = self
            .menu
            .as_widget_mut()
            .layout(self.tree, renderer, &limits);
        let at = position(self.anchor, node.size(), bounds);
        let node = node.move_to(at);
        // Opened, scrolled to its current row.
        if !std::mem::replace(self.laid_out, true) {
            reveal_current(self.menu, self.tree, &node, renderer);
        }
        // The node spans the window (the barrier); its one child is the
        // menu.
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
        Some(handed_on::wrap(overlay, *self.own, &self.seen))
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
        *self.own = own;
        let Some(menu) = layout.children().next() else {
            return;
        };
        if let Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(keyboard::key::Named::Escape),
            ..
        }) = event
        {
            shell.publish(self.on_dismiss.clone());
            shell.capture_event();
            return;
        }
        // As a Mac's menu goes with its app's focus.
        if let Event::Window(window::Event::Unfocused) = event {
            shell.publish(self.on_dismiss.clone());
        }
        let (tapped, taken) = self.barrier.event(event, menu.bounds(), cursor, shell);
        if tapped {
            shell.publish(self.on_dismiss.clone());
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
        // The barrier: nothing beneath sees the pointer or the keyboard
        // (but for the modifiers held, `barrier_holds`).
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
        // Anything but `None` keeps the cursor from the page beneath: the
        // barrier covers the whole window.
        if interaction == mouse::Interaction::None {
            mouse::Interaction::Idle
        } else {
            interaction
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_right_aligns_under_its_trigger() {
        let window = Size::new(1440.0, 900.0);
        let anchor = Rectangle::new(Point::new(1100.0, 40.0), Size::new(120.0, 34.0));
        let at = position(anchor, Size::new(240.0, 200.0), window);
        assert_eq!(at, Point::new(1220.0 - 240.0, 40.0 + 34.0 + GAP));
    }

    #[test]
    fn the_menu_stays_inside_the_window_margin() {
        let window = Size::new(400.0, 300.0);
        // Past the right edge: pulled left.
        let anchor = Rectangle::new(Point::new(380.0, 10.0), Size::new(30.0, 20.0));
        let at = position(anchor, Size::new(240.0, 100.0), window);
        assert_eq!(at.x, 400.0 - 240.0 - MARGIN);
        // Past the bottom: pulled up; past the left: held at the margin.
        let anchor = Rectangle::new(Point::new(0.0, 250.0), Size::new(30.0, 20.0));
        let at = position(anchor, Size::new(240.0, 100.0), window);
        assert_eq!(at, Point::new(MARGIN, 300.0 - 100.0 - MARGIN));
        // Taller than the window: held at the top margin.
        let at = position(anchor, Size::new(240.0, 400.0), window);
        assert_eq!(at.y, MARGIN);
    }
}
