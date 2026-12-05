//! Escape as an editor's way out: the key a macOS sheet's Cancel button
//! answers (its key equivalent), for an editor whose Cancel is on the page
//! (the technique editor's toolbar, the lyrics editor's buttons).
//!
//! As in a sheet, Escape in the editor's text field cancels at once: the
//! field gives up the focus as it lets the key go, and the editor has it
//! (it took two, the first only taking the focus out of the field, and the
//! technique editor opens with its Name field focused). Only something
//! closer takes it first: an open menu (a field's context menu, which
//! closes and keeps the key), a field that keeps the focus as it uses the
//! key (a search field clearing its text), a video's fullscreen holding
//! the keyboard; an input method's composition never hands it on (the
//! system's input method cancels the composition with it). The app's
//! dialogs over the page take every key before the page sees one, so
//! Escape on the discard prompt closes the prompt only.
//!
//! [`on_escape`] is a page's: it also has an Escape that no field held the
//! keyboard for and nothing took. [`on_escape_in_field`] is a panel's on a
//! page with keys of its own (the lyrics editor beside the practice's
//! timeline): it has Escape only from its own fields, and leaves the rest
//! to the page (whose Escape lets go of a selected clip first).
//!
//! [`on_escape_back`] is Escape as a full page's Back (Settings, its
//! Licenses, the technique library and a technique's read view), as a
//! macOS window's Escape closes it where it has a Cancel: only one that no
//! field held the keyboard for and nothing took. In a field, Escape stays
//! the field's (the next one is the page's): it takes the focus out of
//! the field, or clears a search, as it does on every other page, and
//! going back from a field with its text in it would lose that text.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::keyboard::{self, key::Named};
use iced::{mouse, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

use super::focus_traversal::holds_focus;

/// `content`, a page, publishing `message` for an Escape that nothing
/// closer in it takes (see the module docs), in a field or not; with
/// `None`, nothing (the page has no way out by Escape now).
pub fn on_escape<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    message: Option<M>,
) -> Element<'a, M> {
    Element::new(OnEscape {
        content: content.into(),
        message,
        reach: Reach::Anywhere,
    })
}

/// `content`, a panel on a page, publishing `message` for an Escape in one
/// of its text fields that nothing closer takes; an Escape with none of its
/// fields focused goes on to the page.
pub fn on_escape_in_field<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    message: M,
) -> Element<'a, M> {
    Element::new(OnEscape {
        content: content.into(),
        message: Some(message),
        reach: Reach::Fields,
    })
}

/// `content`, a full page with a back control, publishing `message` (that
/// control's) for an Escape that no field of its held the keyboard for and
/// nothing in it took (see the module docs).
pub fn on_escape_back<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    message: M,
) -> Element<'a, M> {
    Element::new(OnEscape {
        content: content.into(),
        message: Some(message),
        reach: Reach::Unfocused,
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
    reach: Reach,
}

/// Which Escapes an [`OnEscape`] has (that nothing closer took).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// One in a field of its, or with none focused: an editor's Cancel.
    Anywhere,
    /// One in a field of its only: a panel's Cancel.
    Fields,
    /// One with no field of its focused: a page's Back.
    Unfocused,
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
        // Asked before the field has the key, which it gives up with it.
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
        let reaches = match self.reach {
            Reach::Anywhere => true,
            Reach::Fields => typing,
            Reach::Unfocused => !typing,
        };
        if !escape || !reaches {
            return;
        }
        // A field that took the key only to give up the focus took nothing
        // from the editor; one that kept the focus used it (a search
        // field's clear), as did anything else that took it.
        let taken = shell.is_event_captured()
            && !(typing
                && !holds_focus(&mut self.content, &mut tree.children[0], layout, renderer));
        if taken {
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
        Cleared,
    }

    /// A one-line field at the top (y 0 to 40), a multi-line one under it
    /// (y 40 to 120), and a search field that Escape clears (y 120 to
    /// 160), with Escape as `reach` has it: in an editor, a panel or a
    /// page with a back control.
    fn page<'a>(content: &'a Content, value: &'a str, reach: Reach) -> Element<'a, Msg> {
        let fields = column![
            container(text_input("", value).on_input(Msg::Typed)).height(40),
            container(text_editor(content).on_action(|_| Msg::Edited)).height(80),
            container(
                text_input("", value)
                    .on_input(Msg::Typed)
                    .on_escape(Msg::Cleared)
            )
            .height(40),
        ];
        match reach {
            Reach::Anywhere => on_escape(fields, Some(Msg::Escaped)),
            Reach::Fields => on_escape_in_field(fields, Msg::Escaped),
            Reach::Unfocused => on_escape_back(fields, Msg::Escaped),
        }
    }

    /// The one-line field, the multi-line one.
    const FIELDS: [Point; 2] = [Point::new(20.0, 20.0), Point::new(20.0, 60.0)];
    /// The search field.
    const SEARCH: Point = Point::new(20.0, 140.0);

    /// Escape pressed `times` after a click at `at` (none for `None`):
    /// how many times the page had it.
    fn escapes(at: Option<Point>, times: usize) -> usize {
        escapes_in(at, times, Reach::Anywhere)
    }

    /// [`escapes`], with Escape as `reach` has it.
    fn escapes_in(at: Option<Point>, times: usize, reach: Reach) -> usize {
        let content = Content::with_text("Some text");
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(400.0, 200.0),
            page(&content, "Name", reach),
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

    /// As a sheet's Cancel answers Escape in its text field, the first
    /// Escape in a field is the editor's: it took two, the first only
    /// taking the focus out of the field (the one-line field took the key
    /// to do it, the multi-line one let it go by).
    #[test]
    fn the_first_escape_in_a_field_is_the_editors() {
        for at in FIELDS {
            assert_eq!(escapes(Some(at), 1), 1, "{at:?}");
        }
    }

    /// A field that uses Escape and keeps the focus (a search field
    /// clearing its text) takes it from the editor.
    #[test]
    fn a_field_that_keeps_the_focus_as_it_uses_escape_takes_it() {
        let content = Content::with_text("Some text");
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(400.0, 200.0),
            page(&content, "Name", Reach::Anywhere),
        );
        ui.point_at(SEARCH);
        let _ = ui.simulate(simulator::click());
        let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
        let messages: Vec<Msg> = ui.into_messages().collect();
        assert!(messages.contains(&Msg::Cleared), "{messages:?}");
        assert!(!messages.contains(&Msg::Escaped), "{messages:?}");
    }

    /// A panel has Escape from its own fields only: the rest is the
    /// page's.
    #[test]
    fn a_panel_has_escape_from_its_fields_only() {
        for at in FIELDS {
            assert_eq!(escapes_in(Some(at), 1, Reach::Fields), 1, "{at:?}");
        }
        assert_eq!(escapes_in(None, 1, Reach::Fields), 0);
        let content = Content::new();
        let mut ui = iced_test::Simulator::with_size(
            iced::Settings::default(),
            Size::new(400.0, 200.0),
            page(&content, "Name", Reach::Fields),
        );
        assert_eq!(
            ui.tap_key(keyboard::Key::Named(Named::Escape)),
            iced::event::Status::Ignored,
            "goes on to the page"
        );
    }

    /// A page's Back has an Escape with no field focused; in a field, the
    /// first is the field's (it takes the focus out of it), the next the
    /// page's. The Licenses page ignored Escape, and Settings and the
    /// technique library with it.
    #[test]
    fn a_pages_back_has_escape_once_no_field_holds_the_keyboard() {
        assert_eq!(escapes_in(None, 1, Reach::Unfocused), 1);
        for at in FIELDS {
            assert_eq!(escapes_in(Some(at), 1, Reach::Unfocused), 0, "{at:?}");
            assert_eq!(escapes_in(Some(at), 2, Reach::Unfocused), 1, "{at:?}");
        }
        // A search field with text in it clears it, and keeps the focus.
        assert_eq!(escapes_in(Some(SEARCH), 1, Reach::Unfocused), 0);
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
