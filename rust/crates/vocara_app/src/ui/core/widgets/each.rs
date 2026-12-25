//! A canvas that publishes several messages for one event. An action of a
//! canvas's program carries one at most (`canvas::Action`), and a control
//! drawn on one may owe two: a double click on a fader sends the level it
//! resets to, then the save of it, both at its release. One of them left for
//! the next frame would be lost with a control gone by then.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{renderer, Clipboard, Shell, Widget};
use iced::widget::{canvas, Canvas};
use iced::{mouse, Element, Event, Length, Rectangle, Renderer, Size, Theme};

/// `canvas`, whose program publishes a list of messages at a time: each of
/// them, in turn. It is the canvas itself in the widget tree.
pub fn each<'a, M: 'a, P>(canvas: Canvas<P, Vec<M>>) -> Element<'a, M>
where
    P: canvas::Program<Vec<M>> + 'a,
{
    Element::new(Each(canvas.into()))
}

struct Each<'a, M>(Element<'a, Vec<M>>);

impl<M> Widget<M, Theme, Renderer> for Each<'_, M> {
    fn size(&self) -> Size<Length> {
        self.0.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.0.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        self.0.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.0.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.0.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.0.as_widget().diff(tree);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.0.as_widget_mut().layout(tree, renderer, limits)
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
        self.0
            .as_widget()
            .draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.0
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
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
        let mut published = Vec::new();
        let mut its = Shell::new(&mut published);
        self.0.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, &mut its, viewport,
        );
        // All a canvas tells its shell besides.
        shell.request_redraw_at(its.redraw_request());
        if its.is_event_captured() {
            shell.capture_event();
        }
        for message in published.into_iter().flatten() {
            shell.publish(message);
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
        self.0
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }
}
