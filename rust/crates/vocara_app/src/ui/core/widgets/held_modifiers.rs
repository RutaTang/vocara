//! The keyboard modifiers the window holds, for the widgets that read them
//! at a click or a key (a text field's ⇧-click, its ⌘ shortcuts).
//!
//! A widget hears of them only through `ModifiersChanged`, which whatever
//! lies over it may take with every other key: a dialog or a layer that
//! holds the keyboard (the app's dialogs, the note editor,
//! [`holds_keyboard`](super::holds_keyboard)), or an overlay, which iced
//! hands each event before any widget beneath (a menu, whose barrier keeps
//! the keyboard from the page). ⇧ let go while one was up stayed held for a
//! field beneath it, or for one opened after it (a rename dialog's, from a
//! menu), and a plain click there afterwards grew its selection; a ⌘ kept
//! held would have made typed letters shortcuts.
//!
//! So the app's root ([`track`]) takes in each change before anything else
//! has the event: before its content, and before every overlay over it
//! (an overlay's own overlays too, which iced hands the event first). The
//! window's losing its focus lets them all go, as winit does then. A widget
//! that has the event takes it in too, so one in a tree without that root
//! (a test's) reads the changes it sees.
//!
//! The root takes in each click the same way, and what comes after it
//! ([`last_press`]), for the dialog that comes up after it, and tells what
//! is in it where in the window the pointer is that it hands down.

use std::cell::Cell;

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::{
    keyboard, mouse, window, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
};

use super::{focus_ring, last_press, one_button};

thread_local! {
    /// The modifiers as last changed.
    static HELD: Cell<keyboard::Modifiers> = const { Cell::new(keyboard::Modifiers::empty()) };
}

/// The modifiers the window holds.
pub fn held() -> keyboard::Modifiers {
    HELD.with(Cell::get)
}

/// Takes in `event` if it changes the modifiers: a change, or the window
/// losing its focus, which lets them all go.
pub fn saw(event: &Event) {
    let held = match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => *modifiers,
        Event::Window(window::Event::Unfocused) => keyboard::Modifiers::empty(),
        _ => return,
    };
    HELD.with(|cell| cell.set(held));
}

/// `content`, each event taken in ([`saw`], a click and what comes after it
/// by `last_press::saw`, what may take the keyboard out of a field by
/// `keyboard_back::saw`, and what takes the ring off a control by
/// `focus_ring::saw`) before any widget or overlay in it has it, and a
/// second button's kept from them all (`one_button::keeps`): the app's root.
pub fn track<'a, M: 'a>(content: impl Into<Element<'a, M>>) -> Element<'a, M> {
    Element::new(Track {
        content: content.into(),
    })
}

/// See [`track`].
struct Track<'a, M> {
    content: Element<'a, M>,
}

impl<M> Widget<M, Theme, Renderer> for Track<'_, M> {
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::stateless()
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
        last_press::handing_down(cursor, || {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
        });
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
        if one_button::keeps(event) {
            shell.capture_event();
            return;
        }
        saw(event);
        last_press::saw(event, cursor);
        super::keyboard_back::saw(event);
        if focus_ring::saw(event) {
            shell.request_redraw();
        }
        last_press::handing_down(cursor, || {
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
        });
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        last_press::handing_down(cursor, || {
            self.content.as_widget().mouse_interaction(
                &tree.children[0],
                layout,
                cursor,
                viewport,
                renderer,
            )
        })
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.content
            .as_widget_mut()
            .overlay(
                &mut tree.children[0],
                layout,
                renderer,
                viewport,
                translation,
            )
            .map(seen)
    }
}

/// `overlay`, each event taken in before it has it.
fn seen<'a, M: 'a>(
    overlay: overlay::Element<'a, M, Theme, Renderer>,
) -> overlay::Element<'a, M, Theme, Renderer> {
    overlay::Element::new(Box::new(Seen(overlay)))
}

/// See [`seen`]. Its own overlays are seen too: iced hands an event to the
/// innermost first, and one there that takes it keeps it from this one.
struct Seen<'a, M>(overlay::Element<'a, M, Theme, Renderer>);

impl<M> overlay::Overlay<M, Theme, Renderer> for Seen<'_, M> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        self.0.as_overlay_mut().layout(renderer, bounds)
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        last_press::handing_down(cursor, || {
            self.0
                .as_overlay()
                .draw(renderer, theme, style, layout, cursor);
        });
    }

    fn operate(&mut self, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.0.as_overlay_mut().operate(layout, renderer, operation);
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
        if one_button::keeps(event) {
            shell.capture_event();
            return;
        }
        saw(event);
        last_press::saw(event, cursor);
        super::keyboard_back::saw(event);
        if focus_ring::saw(event) {
            shell.request_redraw();
        }
        last_press::handing_down(cursor, || {
            self.0
                .as_overlay_mut()
                .update(event, layout, cursor, renderer, clipboard, shell);
        });
    }

    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        last_press::handing_down(cursor, || {
            self.0
                .as_overlay()
                .mouse_interaction(layout, cursor, renderer)
        })
    }

    fn overlay<'b>(
        &'b mut self,
        layout: Layout<'b>,
        renderer: &Renderer,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.0.as_overlay_mut().overlay(layout, renderer).map(seen)
    }

    fn index(&self) -> f32 {
        self.0.as_overlay().index()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::event;
    use iced::widget::Space;

    /// A menu's barrier at its most grasping: an overlay over the window
    /// that takes every event, a modifier change too, its own overlay over
    /// it while `depth` is above one (a submenu's over a menu's), which iced
    /// hands each event first.
    struct Grasping(usize);

    impl Widget<(), Theme, Renderer> for Grasping {
        fn size(&self) -> Size<Length> {
            Size::new(Length::Fill, Length::Fill)
        }

        fn layout(
            &mut self,
            _tree: &mut Tree,
            _renderer: &Renderer,
            limits: &layout::Limits,
        ) -> layout::Node {
            layout::Node::new(limits.max())
        }

        fn draw(
            &self,
            _tree: &Tree,
            _renderer: &mut Renderer,
            _theme: &Theme,
            _style: &renderer::Style,
            _layout: Layout<'_>,
            _cursor: mouse::Cursor,
            _viewport: &Rectangle,
        ) {
        }

        fn overlay<'b>(
            &'b mut self,
            _tree: &'b mut Tree,
            _layout: Layout<'b>,
            _renderer: &Renderer,
            _viewport: &Rectangle,
            _translation: Vector,
        ) -> Option<overlay::Element<'b, (), Theme, Renderer>> {
            Some(overlay::Element::new(Box::new(Barrier(self.0))))
        }
    }

    /// [`Grasping`]'s overlay, `.0` deep.
    struct Barrier(usize);

    impl overlay::Overlay<(), Theme, Renderer> for Barrier {
        fn layout(&mut self, _renderer: &Renderer, bounds: Size) -> layout::Node {
            layout::Node::new(bounds)
        }

        fn draw(
            &self,
            _renderer: &mut Renderer,
            _theme: &Theme,
            _style: &renderer::Style,
            _layout: Layout<'_>,
            _cursor: mouse::Cursor,
        ) {
        }

        fn update(
            &mut self,
            _event: &Event,
            _layout: Layout<'_>,
            _cursor: mouse::Cursor,
            _renderer: &Renderer,
            _clipboard: &mut dyn Clipboard,
            shell: &mut Shell<'_, ()>,
        ) {
            shell.capture_event();
        }

        fn overlay<'b>(
            &'b mut self,
            _layout: Layout<'b>,
            _renderer: &Renderer,
        ) -> Option<overlay::Element<'b, (), Theme, Renderer>> {
            (self.0 > 1).then(|| overlay::Element::new(Box::new(Barrier(self.0 - 1))) as _)
        }
    }

    fn changed(modifiers: keyboard::Modifiers) -> Event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers))
    }

    /// ⇧ or ⌘ (Ctrl off macOS) held, then let go while a menu over the
    /// window took every key: the modifier stayed held for every field
    /// afterwards.
    #[test]
    fn a_modifier_let_go_under_a_menu_that_takes_the_change_is_let_go() {
        let none = keyboard::Modifiers::empty();
        for modifier in [keyboard::Modifiers::SHIFT, keyboard::Modifiers::COMMAND] {
            for depth in [1, 2] {
                let mut page = iced_test::simulator(track::<()>(Space::new()));
                page.simulate([changed(modifier)]);
                assert_eq!(held(), modifier);
                let mut menu = iced_test::simulator(track(Element::new(Grasping(depth))));
                let statuses = menu.simulate([changed(none)]);
                assert_eq!(statuses, [event::Status::Captured], "the menu took it");
                assert_eq!(held(), none, "{modifier:?} let go under {depth} overlays");
                // Held under it, it is held.
                menu.simulate([changed(modifier)]);
                assert_eq!(held(), modifier, "{modifier:?} held under {depth} overlays");
                menu.simulate([changed(none)]);
            }
        }
    }

    /// winit lets the modifiers go when the window loses its focus, and so
    /// does the window's root, whatever is over the page.
    #[test]
    fn the_window_losing_its_focus_lets_the_modifiers_go() {
        let both = keyboard::Modifiers::SHIFT | keyboard::Modifiers::COMMAND;
        let mut page = iced_test::simulator(track::<()>(Space::new()));
        page.simulate([changed(both)]);
        assert_eq!(held(), both);
        page.simulate([Event::Window(window::Event::Unfocused)]);
        assert_eq!(held(), keyboard::Modifiers::empty());
        let mut menu = iced_test::simulator(track(Element::new(Grasping(1))));
        menu.simulate([changed(both)]);
        menu.simulate([Event::Window(window::Event::Unfocused)]);
        assert_eq!(held(), keyboard::Modifiers::empty(), "under a menu");
    }

    /// A press on a menu (a "Rename…" whose click opens a prompt) is the
    /// window's last too, though the menu takes it from all beneath.
    #[test]
    fn a_press_a_menu_takes_is_taken_in_as_the_last() {
        use crate::ui::core::widgets::last_press::last;
        for depth in [1, 2] {
            let mut menu = iced_test::simulator(track(Element::new(Grasping(depth))));
            let at = iced::Point::new(30.0 * depth as f32, 20.0);
            menu.point_at(at);
            let statuses = menu.simulate([Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))]);
            assert_eq!(statuses, [event::Status::Captured], "the menu took it");
            assert_eq!(last().map(|press| press.position), Some(at), "{depth}");
        }
    }
}
