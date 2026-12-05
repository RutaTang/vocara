//! Escape as a page's way out: the key a macOS sheet's Cancel button
//! answers (its key equivalent), for a page that edits in place, whose
//! Cancel is in its toolbar (the technique editor).
//!
//! The page has the key only once everything on it has had the key and left
//! it, as the practice page's shortcuts do: a text field with the focus
//! before the key keeps it whatever it does with it, so the first Escape in
//! a field only takes the focus out of it (a multi-line field lets the key
//! go by uncaptured as it does), and the next is the page's. A menu or a
//! video holding the keyboard takes it first, and the app's dialogs over
//! the page take every key before the page sees one.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::keyboard::{self, key::Named};
use iced::{mouse, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

use super::focus_traversal::holds_focus;

/// `content`, publishing `message` for an Escape that nothing in it takes
/// and that no text field in it held the keyboard for; with `None`,
/// nothing (the page has no way out by Escape now).
pub fn on_escape<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    message: Option<M>,
) -> Element<'a, M> {
    Element::new(OnEscape {
        content: content.into(),
        message,
    })
}

/// Whether `event` is a first press of Escape with no modifier.
fn is_escape(event: &Event) -> bool {
    matches!(
        event,
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(Named::Escape),
            modifiers,
            repeat: false,
            ..
        }) if modifiers.is_empty()
    )
}

struct OnEscape<'a, M> {
    content: Element<'a, M>,
    message: Option<M>,
}

impl<M: Clone> Widget<M, Theme, Renderer> for OnEscape<'_, M> {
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
        let escape = self.message.is_some() && is_escape(event);
        // Asked before the field has the key (see the module docs).
        let typing =
            escape && holds_focus(&mut self.content, &mut tree.children[0], layout, renderer);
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
        if !escape || typing || shell.is_event_captured() {
            return;
        }
        if let Some(message) = &self.message {
            shell.publish(message.clone());
            shell.capture_event();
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

#[cfg(test)]
mod tests {
    use iced::widget::{column, container};
    use iced::{Point, Size};
    use iced_test::simulator;

    use super::*;
    use crate::ui::core::widgets::text_field::{text_editor, text_input, Content};

    #[derive(Debug, Clone, PartialEq)]
    enum Msg {
        Escaped,
        Typed(String),
        Edited,
    }

    /// A one-line field at the top (y 0 to 40), a multi-line one under it
    /// (y 40 to 120), in the page.
    fn page<'a>(content: &'a Content, value: &'a str) -> Element<'a, Msg> {
        on_escape(
            column![
                container(text_input("", value).on_input(Msg::Typed)).height(40),
                container(text_editor(content).on_action(|_| Msg::Edited)).height(80),
            ],
            Some(Msg::Escaped),
        )
    }

    /// Escape pressed `times` after a click at `at` (none for `None`):
    /// how many times the page had it.
    fn escapes(at: Option<Point>, times: usize) -> usize {
        let content = Content::with_text("Some text");
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(400.0, 200.0),
            page(&content, "Name"),
        );
        if let Some(at) = at {
            ui.point_at(at);
            let _ = ui.simulate(simulator::click());
        }
        for _ in 0..times {
            let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
        }
        ui.into_messages()
            .filter(|message| *message == Msg::Escaped)
            .count()
    }

    #[test]
    fn escape_with_no_field_focused_is_the_pages() {
        assert_eq!(escapes(None, 1), 1);
    }

    /// The first Escape takes the focus out of the field, the next is the
    /// page's: a field let it go by (the multi-line one) or took it, and
    /// the page went on as if nothing had it.
    #[test]
    fn the_first_escape_in_a_field_only_leaves_the_field() {
        for at in [Point::new(20.0, 20.0), Point::new(20.0, 60.0)] {
            assert_eq!(escapes(Some(at), 1), 0, "{at:?}");
            assert_eq!(escapes(Some(at), 2), 1, "{at:?}");
        }
    }

    #[test]
    fn with_no_message_escape_goes_on_untaken() {
        let content = Content::new();
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(400.0, 200.0),
            on_escape(
                container(text_editor(&content).on_action(|_| Msg::Edited)),
                None,
            ),
        );
        assert_eq!(
            ui.tap_key(keyboard::Key::Named(Named::Escape)),
            iced::event::Status::Ignored
        );
    }
}
