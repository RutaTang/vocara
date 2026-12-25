//! A column of three whose ends are always in view: a dialog's title and its
//! buttons, and what is between them, which has the room they leave. iced's
//! `Column` gives its children their room one after another, so where there
//! was too little the last had none, and that was the buttons.

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::{mouse, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};

/// `top`, `middle` and `bottom` under one another, as wide as there is room
/// and as tall as they are; where that is taller than the room, `middle` is
/// the one to be shorter (a scroll view, which then scrolls).
pub fn ends_in_view<'a, M: 'a>(
    top: impl Into<Element<'a, M>>,
    middle: impl Into<Element<'a, M>>,
    bottom: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    Element::new(EndsInView {
        parts: [top.into(), middle.into(), bottom.into()],
    })
}

struct EndsInView<'a, M> {
    parts: [Element<'a, M>; 3],
}

impl<M> Widget<M, Theme, Renderer> for EndsInView<'_, M> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn children(&self) -> Vec<Tree> {
        self.parts.iter().map(Tree::new).collect()
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&self.parts);
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let limits = limits.width(Length::Fill).height(Length::Shrink);
        let room = limits.max();
        let mut left = room.height;
        let mut lay_out = |part: usize| {
            let node = self.parts[part].as_widget_mut().layout(
                &mut tree.children[part],
                renderer,
                &layout::Limits::new(Size::ZERO, Size::new(room.width, left)),
            );
            left = (left - node.size().height).max(0.0);
            node
        };
        let (top, bottom) = (lay_out(0), lay_out(2));
        let middle = lay_out(1);
        let mut down = 0.0;
        let nodes: Vec<_> = [top, middle, bottom]
            .into_iter()
            .map(|node| {
                let y = down;
                down += node.size().height;
                node.move_to((0.0, y))
            })
            .collect();
        let size = limits.resolve(Length::Fill, Length::Shrink, Size::new(room.width, down));
        layout::Node::with_children(size, nodes)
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
        for ((part, tree), layout) in self
            .parts
            .iter_mut()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            part.as_widget_mut().update(
                tree, event, layout, cursor, renderer, clipboard, shell, viewport,
            );
        }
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
        for ((part, tree), layout) in self.parts.iter().zip(&tree.children).zip(layout.children()) {
            part.as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        }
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
            for ((part, tree), layout) in self
                .parts
                .iter_mut()
                .zip(&mut tree.children)
                .zip(layout.children())
            {
                part.as_widget_mut()
                    .operate(tree, layout, renderer, operation);
            }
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
        self.parts
            .iter()
            .zip(&tree.children)
            .zip(layout.children())
            .map(|((part, tree), layout)| {
                part.as_widget()
                    .mouse_interaction(tree, layout, cursor, viewport, renderer)
            })
            .max()
            .unwrap_or_default()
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
            &mut self.parts,
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}
