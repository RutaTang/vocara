//! A menu's own overlays (a tooltip in one of its rows), handed on to the
//! window by the menu's overlay over the window (a modal barrier: the
//! studio menus, the mixer's popups, the library's tag menu).
//!
//! iced asks only the innermost overlay for the pointer's interaction
//! (`overlay::Nested::mouse_interaction`), and a tooltip, which takes no
//! input, reports `None`. While a tip showed over a menu, iced then handed
//! the page beneath the barrier the real cursor: the page drew its hover
//! under the menu (a library card's trash), and the pointer took the
//! page's shape (a clip's grab). Handed on through [`wrap`], the overlay
//! reports the larger of its own interaction and the menu's under the
//! pointer.
//!
//! iced takes an overlay that reports an interaction as over the one that
//! handed it on, which it then hands no pointer (`Nested::update`,
//! `Nested::draw`). Where the handed-on overlay does not take the pointer
//! itself, it notes where it saw it, and the menu takes the pointer from
//! there ([`cursor`]): its rows keep their hover and their clicks under
//! the tip, and a click outside it still dismisses it.

use std::cell::Cell;

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::Operation;
use iced::advanced::{overlay, renderer, Clipboard, Shell};
use iced::{mouse, Event, Point, Renderer, Size, Theme};

/// Where the overlays a menu hands on last saw the pointer, when they do
/// not take it: kept by the menu's overlay, which clears it each time iced
/// asks it for them, whether it has any or not (iced asks just before it
/// hands the menu the pointer, or none).
pub type Seen = Cell<Option<Point>>;

/// `overlay`, a menu's own, handed on to the window from the menu's
/// overlay over it, whose own interaction under the pointer is `menu`,
/// noting the pointer in the menu's `seen` (see the module docs).
pub fn wrap<'a, M: 'a>(
    overlay: overlay::Element<'a, M, Theme, Renderer>,
    menu: mouse::Interaction,
    seen: &'a Seen,
) -> overlay::Element<'a, M, Theme, Renderer> {
    overlay::Element::new(Box::new(HandedOn {
        overlay,
        menu,
        seen,
    }))
}

/// The pointer for the menu's overlay: `cursor` as iced hands it, or, when
/// iced hands it none for an overlay it handed on that does not take the
/// pointer, where that overlay saw it.
pub fn cursor(cursor: mouse::Cursor, seen: &Seen) -> mouse::Cursor {
    match (cursor, seen.get()) {
        (mouse::Cursor::Unavailable, Some(at)) => mouse::Cursor::Available(at),
        (cursor, _) => cursor,
    }
}

/// See [`wrap`].
struct HandedOn<'a, M> {
    overlay: overlay::Element<'a, M, Theme, Renderer>,
    menu: mouse::Interaction,
    seen: &'a Seen,
}

impl<M> overlay::Overlay<M, Theme, Renderer> for HandedOn<'_, M> {
    fn layout(&mut self, renderer: &Renderer, bounds: Size) -> layout::Node {
        self.overlay.as_overlay_mut().layout(renderer, bounds)
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) {
        self.overlay
            .as_overlay()
            .draw(renderer, theme, style, layout, cursor);
    }

    fn operate(&mut self, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.overlay
            .as_overlay_mut()
            .operate(layout, renderer, operation);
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
        self.overlay
            .as_overlay_mut()
            .update(event, layout, cursor, renderer, clipboard, shell);
    }

    // iced asks this before it hands the menu the pointer (or none), in an
    // update and a draw alike: the place to note where the pointer is.
    fn mouse_interaction(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let own = self
            .overlay
            .as_overlay()
            .mouse_interaction(layout, cursor, renderer);
        self.seen.set(
            cursor
                .position()
                .filter(|_| own == mouse::Interaction::None),
        );
        own.max(self.menu)
    }

    fn overlay<'b>(
        &'b mut self,
        layout: Layout<'b>,
        renderer: &Renderer,
    ) -> Option<overlay::Element<'b, M, Theme, Renderer>> {
        self.overlay.as_overlay_mut().overlay(layout, renderer)
    }

    fn index(&self) -> f32 {
        self.overlay.as_overlay().index()
    }
}
