//! A control that has just come into place under the pointer, and the
//! double click whose first click put it there.
//!
//! A click that swaps a bar's buttons in place (the technique editor's Save
//! for the read view's Edit and trash), or brings in a panel or a page,
//! puts something new under the pointer while that click may still be a
//! double click's first. The second click came down on whatever had come
//! into place there: on the technique page a double click on Save asked to
//! delete the technique it had just saved, the trash having taken Save's
//! place.
//!
//! [`just_placed`] keeps that click from what it wraps, as a dialog that a
//! click opened keeps it (`confirm_dialog::settling`): from its first frame
//! it settles around the window's last press (`last_press`, which the app's
//! root takes in) if that came within a double click's interval
//! (`confirm_dialog::settle`, the system's) before the frame, until that
//! interval after the press. Meanwhile a press on it within
//! [`CLICK_SLOP`](super::gesture::CLICK_SLOP) of that one, which would be a
//! double click's second, reaches nothing in it and nothing beneath (it is
//! taken as a disabled button takes one, so it neither moves nor zooms the
//! window from the title-bar band), and its release reaches nothing in it
//! either. A press anywhere else is meant and goes through at once, as does
//! any once the interval is over, or on a control no click put in place (a
//! key's, or one there from the start that a test never drew).
//!
//! Where it would not take a click it does not look as if it would: under
//! the pointer there, nothing in it is given the pointer (no hover, no
//! tooltip), and it shows the arrow, which also keeps the pointer from what
//! lies beneath it in a stack. It asks for the frame at which it settles, so
//! the hover comes back with no move of the pointer.
//!
//! What is new is told by its `key` and its place in the tree: iced keeps a
//! widget's state for as long as its place holds a widget of the same kind,
//! so the key says when the same place holds something else (the trash where
//! Save was), and that starts it afresh.

use std::hash::{Hash, Hasher};
use std::time::Duration;

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::{
    mouse, touch, window, Element, Event, Length, Point, Rectangle, Renderer, Size, Theme, Vector,
};

use super::confirm_dialog::settle;
use super::gesture::{tap_time, CLICK_SLOP};
use super::last_press::{self, Press};

/// `content`, newly in place: it takes no press that would be the second
/// click of the double click that put it there (see the module docs).
/// `key` tells it apart from what held its place before.
pub fn just_placed<'a, M: 'a>(
    key: impl Hash,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    Element::new(JustPlaced {
        key: key_of(key),
        content: content.into(),
        settle: settle(),
    })
}

/// `key`, hashed.
fn key_of(key: impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

struct JustPlaced<'a, M> {
    key: u64,
    content: Element<'a, M>,
    /// How long it settles from the press that put it in place.
    settle: Duration,
}

/// A button or a finger.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Pointer {
    Button(mouse::Button),
    Finger(touch::Finger),
}

/// The button or finger `event` presses (`true`) or lets go (`false`).
fn pressed(event: &Event) -> Option<(Pointer, bool)> {
    match *event {
        Event::Mouse(mouse::Event::ButtonPressed(button)) => Some((Pointer::Button(button), true)),
        Event::Mouse(mouse::Event::ButtonReleased(button)) => {
            Some((Pointer::Button(button), false))
        }
        Event::Touch(touch::Event::FingerPressed { id, .. }) => Some((Pointer::Finger(id), true)),
        Event::Touch(
            touch::Event::FingerLifted { id, .. } | touch::Event::FingerLost { id, .. },
        ) => Some((Pointer::Finger(id), false)),
        _ => None,
    }
}

/// A [`just_placed`] widget's state.
#[derive(Debug)]
struct State {
    /// The key it was made for.
    key: u64,
    /// Whether a frame has drawn it.
    drawn: bool,
    /// Where the press it settles around came down, and when it settles:
    /// read at its first frame, none if no press came within its settle
    /// before.
    around: Option<(Point, iced::time::Instant)>,
    /// Whether the last frame came before then.
    settling: bool,
    /// The buttons and fingers whose press it kept: their release is kept
    /// too.
    kept: Vec<Pointer>,
}

impl State {
    fn new(key: u64) -> Self {
        Self {
            key,
            drawn: false,
            around: None,
            settling: false,
            kept: Vec::new(),
        }
    }

    /// A frame at `at`, for a widget that settles over `settle` from the
    /// window's last press, `last`: when it settles, while it is still
    /// settling.
    fn frame(
        &mut self,
        at: iced::time::Instant,
        settle: Duration,
        last: Option<Press>,
    ) -> Option<iced::time::Instant> {
        if !std::mem::replace(&mut self.drawn, true) {
            self.around = last
                .filter(|press| press.at <= at && at.duration_since(press.at) < settle)
                .map(|press| (press.position, press.at + settle));
        }
        let (_, settles) = self.around?;
        self.settling = at < settles;
        self.settling.then_some(settles)
    }

    /// Whether a press now, the pointer at `cursor`, would be a double
    /// click's second: [`Self::holds`], unless the interval ran out since
    /// the last frame (the frame it asked for has not come yet).
    fn keeps_press(&mut self, cursor: mouse::Cursor, bounds: Rectangle) -> bool {
        if self
            .around
            .is_some_and(|(_, settles)| tap_time() >= settles)
        {
            self.settling = false;
        }
        self.holds(cursor, bounds)
    }

    /// Whether the pointer, at `cursor`, is over it (`bounds`) where a
    /// press is still a double click's second. A pointer over something
    /// above it (an overlay's, a dialog's) is not its, nor is one beside it
    /// (a control that was there all along).
    fn holds(&self, cursor: mouse::Cursor, bounds: Rectangle) -> bool {
        self.settling
            && self.around.is_some_and(|(press, _)| {
                cursor
                    .position_over(bounds)
                    .is_some_and(|at| at.distance(press) < CLICK_SLOP)
            })
    }
}

impl<M> Widget<M, Theme, Renderer> for JustPlaced<'_, M> {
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
        tree::State::new(State::new(self.key))
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        if state.key != self.key {
            *state = State::new(self.key);
        }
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
        let cursor = if tree
            .state
            .downcast_ref::<State>()
            .holds(cursor, layout.bounds())
        {
            mouse::Cursor::Unavailable
        } else {
            cursor
        };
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
        let state = tree.state.downcast_mut::<State>();
        let mut given = cursor;
        if let Event::Window(window::Event::RedrawRequested(at)) = event {
            if let Some(settles) = state.frame(*at, self.settle, last_press::last()) {
                shell.request_redraw_at(settles);
            }
        }
        match pressed(event) {
            // The release of a press it kept, however late.
            Some((pointer, false)) if state.kept.contains(&pointer) => {
                state.kept.retain(|kept| *kept != pointer);
                return;
            }
            // Perhaps a double click's second.
            Some((pointer, true)) if state.keeps_press(cursor, layout.bounds()) => {
                state.kept.push(pointer);
                shell.capture_event();
                return;
            }
            Some(_) => {}
            // A wheel is no part of a double click: what is under the
            // pointer scrolls.
            None if matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. })) => {}
            // Nothing is hovered where nothing takes a press.
            None if state.holds(cursor, layout.bounds()) => given = mouse::Cursor::Unavailable,
            None => {}
        }
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            layout,
            given,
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
        if tree
            .state
            .downcast_ref::<State>()
            .holds(cursor, layout.bounds())
        {
            return mouse::Interaction::Idle;
        }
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
    use iced::time::Instant;
    use iced::widget::{button, column, container, row, text, Space};

    use super::*;
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Msg {
        Save,
        Delete,
        Edit,
    }

    /// The window: a bar of two buttons at its top right, Edit then Delete
    /// in the read view, Delete where Save was; each 80 by 30.
    fn bar<'a>(editing: bool) -> Element<'a, Msg> {
        let pressable = |label: &'static str, message: Msg| {
            button(text(label)).width(80).height(30).on_press(message)
        };
        let buttons: Element<'a, Msg> = if editing {
            row![pressable("Edit", Msg::Edit), pressable("Save", Msg::Save)].into()
        } else {
            row![
                just_placed("edit", pressable("Edit", Msg::Edit)),
                just_placed("delete", pressable("Delete", Msg::Delete)),
            ]
            .into()
        };
        track(column![
            row![Space::new().width(Length::Fill), buttons],
            container(Space::new()).height(Length::Fill),
        ])
    }

    const SIZE: Size = Size::new(400.0, 200.0);
    /// Where Save is, and Delete after it.
    const SAVE: Point = Point::new(360.0, 15.0);

    fn press() -> Event {
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
    }

    fn release() -> Event {
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
    }

    /// A click on Save at `t0`, the read view drawn 30 ms later, then a
    /// click at `at`, `after` the first: what the second click did.
    fn second_click(at: Point, after: Duration) -> Vec<Msg> {
        let t0 = Instant::now();
        let mut window = Frames::new(SIZE);
        window.point_at(SAVE);
        let _ = window.frame(bar(true), &[], t0 - 100 * MS);
        let (_, saved) = handled_at(t0, || window.frame_messages(bar(true), &[press()], t0));
        assert!(saved.is_empty(), "{saved:?}");
        let (_, saved) = handled_at(t0 + 10 * MS, || {
            window.frame_messages(bar(true), &[release()], t0 + 10 * MS)
        });
        assert_eq!(saved, [Msg::Save]);
        // The save swaps the bar.
        let _ = window.frame(bar(false), &[], t0 + 30 * MS);
        window.point_at(at);
        let second = t0 + after;
        let (_, messages) = handled_at(second, || {
            window.frame_messages(bar(false), &[press(), release()], second)
        });
        messages
    }

    /// The technique page's case: a double click on Save, its clicks 400
    /// or 450 ms apart, asked to delete what it had just saved.
    #[test]
    fn the_second_click_of_a_double_click_on_what_was_there_is_not_taken() {
        let settle = settle();
        for after in [100 * MS, 400 * MS, 450 * MS, settle - MS] {
            assert_eq!(second_click(SAVE, after), [], "{after:?} after");
        }
        // Once the interval is over, a click there is meant.
        assert_eq!(second_click(SAVE, settle), [Msg::Delete]);
        assert_eq!(second_click(SAVE, settle + 300 * MS), [Msg::Delete]);
    }

    /// Away from the first click, a quick click is meant: on the other
    /// button, or on this one past the slop.
    #[test]
    fn a_click_away_from_the_first_is_taken_at_once() {
        let away = Vector::new(CLICK_SLOP, 0.0);
        assert_eq!(second_click(SAVE + away, 100 * MS), [Msg::Delete]);
        assert_eq!(second_click(SAVE - away, 100 * MS), [Msg::Delete]);
        let near = Vector::new(CLICK_SLOP - 1.0, 0.0);
        assert_eq!(second_click(SAVE - near, 100 * MS), []);
        // Edit, which took Delete's neighbour's place.
        assert_eq!(second_click(Point::new(280.0, 15.0), 100 * MS), [Msg::Edit]);
    }

    /// A press it kept is no click, however late its release: it reaches
    /// nothing, and takes nothing beneath it either.
    #[test]
    fn a_kept_press_is_no_click_when_it_is_let_go_after_the_interval() {
        let t0 = Instant::now();
        let settle = settle();
        let mut window = Frames::new(SIZE);
        window.point_at(SAVE);
        let _ = handled_at(t0, || window.frame(bar(true), &[press(), release()], t0));
        let _ = window.frame(bar(false), &[], t0 + 30 * MS);
        let (_, kept) = handled_at(t0 + 400 * MS, || {
            window.frame_messages(bar(false), &[press()], t0 + 400 * MS)
        });
        assert!(kept.is_empty());
        let (_, late) = handled_at(t0 + settle + 100 * MS, || {
            window.frame_messages(bar(false), &[release()], t0 + settle + 100 * MS)
        });
        assert!(late.is_empty(), "{late:?}");
        // The next click there is the button's.
        let next = t0 + settle + 200 * MS;
        let (_, clicked) = handled_at(next, || {
            window.frame_messages(bar(false), &[press(), release()], next)
        });
        assert_eq!(clicked, [Msg::Delete]);
    }

    /// A control no click put in place (none came within the interval
    /// before its first frame) takes a click at once.
    #[test]
    fn with_no_recent_press_it_takes_a_click_at_once() {
        let t0 = Instant::now();
        let settle = settle();
        let mut window = Frames::new(SIZE);
        window.point_at(SAVE);
        let _ = handled_at(t0 - settle, || {
            window.frame(bar(true), &[press(), release()], t0 - settle)
        });
        let _ = window.frame(bar(false), &[], t0);
        let (_, clicked) = handled_at(t0 + 10 * MS, || {
            window.frame_messages(bar(false), &[press(), release()], t0 + 10 * MS)
        });
        assert_eq!(clicked, [Msg::Delete]);
    }

    /// While it settles under the pointer it shows no hover and the arrow,
    /// and asks for the frame at which it settles; then it shows them
    /// again with no move of the pointer.
    #[test]
    fn nothing_looks_pressable_where_it_settles() {
        let t0 = Instant::now();
        let settle = settle();
        let mut window = Frames::new(SIZE);
        window.point_at(SAVE);
        let _ = handled_at(t0, || window.frame(bar(true), &[press(), release()], t0));
        assert_eq!(window.interaction(), mouse::Interaction::Pointer);
        let _ = window.frame_still(bar(false), &[], t0 + 30 * MS);
        assert_eq!(window.interaction(), mouse::Interaction::Idle, "settling");
        let _ = window.frame_still(bar(false), &[], t0 + settle);
        assert_eq!(window.interaction(), mouse::Interaction::Pointer, "settled");
    }

    /// The same place holding something else starts it afresh: the key
    /// tells them apart.
    #[test]
    fn a_new_key_in_the_same_place_starts_afresh() {
        let view = |key: &'static str| -> Element<'static, Msg> {
            track(
                container(just_placed(
                    key,
                    button(text("Go")).width(80).height(30).on_press(Msg::Save),
                ))
                .padding(10),
            )
        };
        let at = Point::new(50.0, 25.0);
        let t0 = Instant::now();
        let mut window = Frames::new(SIZE);
        window.point_at(at);
        // Settled long ago.
        let _ = window.frame(view("a"), &[], t0 - 10 * settle());
        let (_, first) = handled_at(t0, || {
            window.frame_messages(view("a"), &[press(), release()], t0)
        });
        assert_eq!(first, [Msg::Save], "the same control takes a double click");
        let (_, second) = handled_at(t0 + 100 * MS, || {
            window.frame_messages(view("a"), &[press(), release()], t0 + 100 * MS)
        });
        assert_eq!(second, [Msg::Save]);
        let _ = window.frame(view("b"), &[], t0 + 120 * MS);
        let (_, third) = handled_at(t0 + 200 * MS, || {
            window.frame_messages(view("b"), &[press(), release()], t0 + 200 * MS)
        });
        assert_eq!(third, [], "another control in its place");
    }
}
