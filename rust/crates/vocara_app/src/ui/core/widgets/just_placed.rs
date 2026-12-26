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
//! [`just_placed`] keeps that click from what it wraps by the rule a dialog
//! that a click opened keeps it by (`confirm_dialog::settling`; both are
//! [`Settle`]). From its first frame it settles around the window's last
//! click (`last_press`, which the app's root takes in) if that click is
//! still held or ended within a double click's interval
//! (`confirm_dialog::settle`, the system's) before the frame, until that
//! interval after the frame, or after the click's release where that comes
//! later. Before it is on screen (its third frame) it keeps a press near a
//! click that came down there however late its first frame came: an
//! update slow enough held the double click's second as well. Meanwhile a
//! press on it within [`DRIFT_SLOP`](super::gesture::DRIFT_SLOP) of that
//! click (a finger's within
//! [`DOUBLE_TAP_SLOP`](super::gesture::DOUBLE_TAP_SLOP)), which would be a
//! double click's second, reaches nothing in it and nothing beneath (it is
//! taken as a disabled button takes one, so it neither moves nor zooms the
//! window from the title-bar band), and its release reaches nothing in it
//! either. A click on a panel over the window (an open panel's "Open")
//! came down nowhere the window knows, and a press anywhere on it is kept.
//! A press anywhere else is meant and goes through at once, as does any
//! once it has settled, or on a control no click put in place (a key's,
//! however soon after a click, or one there from the start that a test never
//! drew). A press it keeps may be one of a run of quick clicks, so it
//! settles around that one in turn ([`Settle::kept`]): none of the run
//! reaches it, however long it goes on, and a click after a short pause
//! does.
//!
//! A slow update may hold the double click's second press with the first's
//! release: both came to the window before it was built again. That press
//! went to what was there, and a toggle, the same button under another
//! `key`, was still pressed as it came into place: let go, it switched back.
//! So a press it came into place under, if a double click's second, lets go
//! of what it holds away from everything.
//!
//! It times a press by its frames, as the dialog does, not by the press's
//! time, which is when it was handled where the platform does not tell
//! when it happened: the window hands in what came while it was busy
//! after a frame, so a press it gets after a frame came after the frame
//! before began. Timed by when it was handled, a double click on Save,
//! its second press handled after a slow frame of the read bar, read as
//! past the interval and asked to delete what it had just saved; and a bar
//! whose first frame came an interval after the click never settled.
//!
//! Where it would not take a click it does not look as if it would: under
//! the pointer there, nothing in it is given the pointer (no hover, no
//! tooltip), and it shows the arrow, which also keeps the pointer from what
//! lies beneath it in a stack. It asks for the frames that put it on screen
//! and for the one at which it settles, so the hover comes back with no
//! move of the pointer.
//!
//! What destroys, or leads to what does ([`just_placed_to_destroy`]), waits
//! out slower clicks too, for as long as the run of them that put it there
//! goes on on that spot (`last_press` says when it is over). It keeps them
//! as it keeps a double click's second, and looks the same meanwhile.
//!
//! From the keyboard it is the ring that would press what has come into place:
//! where that destroys, or leads to what does, the ring does not stay on it,
//! so a second press of Space on Save does not land on the trash.
//!
//! What is new is told by its `key` and its place in the tree: iced keeps a
//! widget's state for as long as its place holds a widget of the same kind,
//! so the key says when the same place holds something else (the trash where
//! Save was), and that starts it afresh.

use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree};
use iced::advanced::{overlay, renderer, Clipboard, Shell, Widget};
use iced::window::RedrawRequest;
use iced::{mouse, window, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector};
use iced_winit::occlusion;

use super::confirm_dialog::{settle, READ};
use super::focus_ring;
use super::gesture::tap_time;
use super::last_press::{self, pressed, Pointer, Settle, Shown};

/// `content`, newly in place: it takes no press that would be the second
/// click of the double click that put it there (see the module docs).
/// `key` tells it apart from what held its place before.
pub fn just_placed<'a, M: 'a>(
    key: impl Hash,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    of_kind(Kind::Control, key, content)
}

/// [`just_placed`], for a button that destroys or leads to one that does (a
/// dialog's red button, which `controls::dialog_button` wraps in it; a trash
/// that took another button's place): nor does it take any press of the run
/// of clicks that put it there, however slow (`last_press`).
pub fn just_placed_to_destroy<'a, M: 'a>(
    key: impl Hash,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    of_kind(Kind::Destroys, key, content)
}

/// [`just_placed`], for a menu a click opened, `key` which it is of those
/// that open in its place: where it hangs from the pointer, a click on its
/// first row is taken as soon as it comes, and where it took the place of
/// another of them, one on a row beside the one picked there as soon as it
/// has shown for as long as a dialog must ([`READ`],
/// [`Settle::holds_in_menu`]). A run of quick clicks goes on around it too,
/// where its barrier keeps them (`menu_barrier`).
pub fn menu_just_placed<'a, M: 'a>(
    key: impl Hash,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    of_kind(Kind::Menu, key, content)
}

fn of_kind<'a, M: 'a>(
    kind: Kind,
    key: impl Hash,
    content: impl Into<Element<'a, M>>,
) -> Element<'a, M> {
    Element::new(JustPlaced {
        key: key_of(key),
        content: content.into(),
        settle: settle(),
        kind,
    })
}

/// `key`, hashed.
pub fn key_of(key: impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    key.hash(&mut hasher);
    hasher.finish()
}

/// What it is that came into place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// See [`just_placed`].
    Control,
    /// See [`menu_just_placed`].
    Menu,
    /// See [`just_placed_to_destroy`].
    Destroys,
}

struct JustPlaced<'a, M> {
    key: u64,
    content: Element<'a, M>,
    /// How long it settles from the click that put it in place.
    settle: Duration,
    kind: Kind,
}

/// A [`just_placed`] widget's state.
#[derive(Debug)]
struct State {
    /// The key it was made for.
    key: u64,
    /// Its frames, and the click it settles around.
    settle: Settle,
    /// The buttons and fingers whose press it kept: their release is kept
    /// too.
    kept: Vec<Pointer>,
    /// The button or finger held as it came into place whose press was a
    /// double click's second, and went to what was there before: it lets go
    /// over nothing.
    before: Option<Pointer>,
    /// Whether it is a menu that took the place of another.
    replaced: bool,
    /// The click it came up after (`last_press::placed`).
    placed: Option<u64>,
}

impl State {
    /// Made anew (built after the update a click set off: the window's
    /// last click is the one that put it there).
    fn new(key: u64, settle: Duration) -> Self {
        let last = last_press::last_click();
        Self {
            key,
            settle: Settle::after(last),
            kept: Vec::new(),
            before: last.and_then(|click| click.held_second(settle)),
            replaced: false,
            placed: last_press::placed(),
        }
    }

    /// Whether the run of clicks that put it there goes on, and is to be
    /// waited out.
    fn in_run(&self, kind: Kind) -> bool {
        kind == Kind::Destroys && last_press::run_goes_on(self.placed)
    }

    /// The frame by which that run is over, at `at` (`last_press::run_asks`).
    fn run_asks(&self, kind: Kind, at: Instant) -> RedrawRequest {
        match kind {
            Kind::Destroys => last_press::run_asks(self.placed, at),
            Kind::Control | Kind::Menu => RedrawRequest::Wait,
        }
    }

    /// Whether the pointer, at `cursor`, is over it (`bounds`) where a
    /// press may still be a double click's second, or one of the run of
    /// clicks it waits out. A pointer over something above it (an overlay's,
    /// a dialog's) is not its, nor is one beside it (a control that was
    /// there all along).
    fn holds(&self, cursor: mouse::Cursor, bounds: Rectangle, kind: Kind) -> bool {
        let over = cursor.position_over(bounds);
        // Where the click it settles around came down in the window: this may
        // lie in a view that is scrolled.
        over.zip(last_press::in_window(cursor))
            .is_some_and(|(here, at)| match kind {
                Kind::Menu => {
                    let bounds = bounds + (at - here);
                    self.settle.holds_in_menu(at, bounds, self.replaced)
                }
                Kind::Control => self.settle.holds(Some(at)),
                Kind::Destroys => self.in_run(kind) || self.settle.holds(Some(at)),
            })
    }

    /// Whether it keeps a press it gets now where it [`holds`](Self::holds)
    /// it: not one that, the platform says, came once it had settled.
    fn keeps(&self, cursor: mouse::Cursor, bounds: Rectangle, kind: Kind) -> bool {
        self.holds(cursor, bounds, kind) && (self.in_run(kind) || !self.settle.settled_at_press())
    }

    /// Whether a press it gets now, the pointer at `cursor` and not over it,
    /// may be of the run of quick clicks that opened it, a menu.
    fn keeps_beside(&self, cursor: mouse::Cursor) -> bool {
        self.settle.holds(last_press::in_window(cursor)) && !self.settle.settled_at_press()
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
        tree::State::new(State::new(self.key, self.settle))
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        if state.key != self.key {
            *state = State {
                replaced: self.kind == Kind::Menu,
                ..State::new(self.key, self.settle)
            };
            if self.kind == Kind::Destroys {
                focus_ring::let_go_in(&tree.children[0]);
            }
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
            .holds(cursor, layout.bounds(), self.kind)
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
        let last = last_press::last_click();
        if let Event::Window(window::Event::RedrawRequested(at)) = event {
            let read = if state.replaced {
                READ
            } else {
                last_press::Read::default()
            };
            let next = state
                .settle
                .frame(*at, self.settle, read, last, Shown::Clearly);
            // A window nobody can see is drawn again as it is uncovered.
            if !occlusion::covered() {
                shell.request_redraw_at(next.min(state.run_asks(self.kind, *at)));
            }
        } else if let Some(settles) = state.settle.took_in(last) {
            // The click it settles around let go since it came.
            shell.request_redraw_at(settles);
        }
        if let Some((_, false)) = pressed(event) {
            // The run is over that long after its last is let go.
            shell.request_redraw_at(state.run_asks(self.kind, tap_time()));
        }
        if let Some((pointer, true)) = pressed(event) {
            // Pressed again: its last press was let go where this never saw.
            state.kept.retain(|kept| *kept != pointer);
            state.before = state.before.filter(|before| *before != pointer);
        }
        match pressed(event) {
            // The release of a press it kept, however late.
            Some((pointer, false)) if state.kept.contains(&pointer) => {
                state.kept.retain(|kept| *kept != pointer);
                return;
            }
            // Let go, so what it pressed is no longer, but over nothing.
            Some((pointer, false)) if state.before == Some(pointer) => {
                state.before = None;
                given = mouse::Cursor::Unavailable;
            }
            // Perhaps a double click's second, or one of a run of quick
            // clicks, which none of it takes: a run on a dialog's Delete
            // got through to the dialog beneath, and answered that.
            Some((pointer, true)) if state.keeps(cursor, layout.bounds(), self.kind) => {
                state.kept.push(pointer);
                state.settle.kept(last, self.settle);
                shell.capture_event();
                return;
            }
            // Beside the menu, on its button: the next of the run may drift
            // onto a row.
            Some((_, true)) if self.kind == Kind::Menu && state.keeps_beside(cursor) => {
                state.settle.kept(last, self.settle);
            }
            Some(_) => {}
            // A wheel is no part of a double click: what is under the
            // pointer scrolls.
            None if matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. })) => {}
            // Nothing is hovered where nothing takes a press.
            None if state.holds(cursor, layout.bounds(), self.kind) => {
                given = mouse::Cursor::Unavailable
            }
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
            .holds(cursor, layout.bounds(), self.kind)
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
    use iced::Point;

    use super::*;
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::confirm_dialog::testing as dialog;
    use crate::ui::core::widgets::gesture::DRIFT_SLOP;
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Msg {
        Save,
        Delete,
        Edit,
    }

    /// Two buttons, Edit then Delete in the read view, Delete where Save
    /// was; each 80 by 30.
    fn buttons<'a>(editing: bool) -> Element<'a, Msg> {
        let pressable = |label: &'static str, message: Msg| {
            button(text(label)).width(80).height(30).on_press(message)
        };
        if editing {
            row![pressable("Edit", Msg::Edit), pressable("Save", Msg::Save)].into()
        } else {
            row![
                just_placed("edit", pressable("Edit", Msg::Edit)),
                just_placed("delete", pressable("Delete", Msg::Delete)),
            ]
            .into()
        }
    }

    /// The window: a bar with [`buttons`] at its top right.
    fn bar<'a>(editing: bool) -> Element<'a, Msg> {
        track(column![
            row![Space::new().width(Length::Fill), buttons(editing)],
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

    /// A window over the edit bar, the pointer on Save, the last click
    /// long before (none of an earlier test's on this thread).
    fn window() -> Frames {
        last_press::forget();
        let mut window = Frames::new(SIZE);
        window.point_at(SAVE);
        window
    }

    /// A click on Save at `t0`; the read view drawn from 30 ms later, each
    /// frame it asks for as the window would draw it; then a click at `at`,
    /// `after` the first: what the second click did.
    fn second_click(at: Point, after: Duration) -> Vec<Msg> {
        let t0 = Instant::now();
        let mut window = window();
        let _ = window.frame(bar(true), &[], t0 - 100 * MS);
        let (_, saved) = handled_at(t0, || window.frame_messages(bar(true), &[press()], t0));
        assert!(saved.is_empty(), "{saved:?}");
        let (_, saved) = handled_at(t0 + 10 * MS, || {
            window.frame_messages(bar(true), &[release()], t0 + 10 * MS)
        });
        assert_eq!(saved, [Msg::Save]);
        // The save swaps the bar.
        let second = t0 + after;
        let _ = window.drawn(|| bar(false), t0 + 30 * MS, second - MS);
        window.point_at(at);
        let (_, messages) = handled_at(second, || {
            window.frame_messages(bar(false), &[press(), release()], second)
        });
        messages
    }

    /// The technique page's case: a double click on Save, its clicks 400
    /// or 450 ms apart, asked to delete what it had just saved. It settles
    /// an interval from its first frame (30 ms on), until the frame after
    /// the one at which it settles is drawn: a press it gets before then
    /// may have come before.
    #[test]
    fn the_second_click_of_a_double_click_on_what_was_there_is_not_taken() {
        let settle = settle();
        for after in [
            100 * MS,
            settle / 2,
            settle * 4 / 5,
            settle - MS,
            settle + 40 * MS,
        ] {
            assert_eq!(second_click(SAVE, after), [], "{after:?} after");
        }
        // Once it has settled, a click there is meant.
        let settled = 30 * MS + settle + 16 * MS;
        assert_eq!(second_click(SAVE, settled + MS), [Msg::Delete]);
        assert_eq!(second_click(SAVE, settle + 300 * MS), [Msg::Delete]);
    }

    /// A click on Save at `t0`, the read view's first frame at `first` and
    /// each after `draw` long, the second press handled after the frame
    /// `frames` on (the window hands in what came while it drew after the
    /// frame): what that click did.
    fn after_slow_frames(first: Duration, draw: Duration, frames: u32) -> Vec<Msg> {
        let t0 = Instant::now();
        let mut window = window();
        let _ = handled_at(t0, || window.frame(bar(true), &[press(), release()], t0));
        for n in 0..frames {
            let _ = window.frame(bar(false), &[], t0 + first + n * draw);
        }
        // Handled once that frame was drawn.
        let handled = t0 + first + frames * draw;
        let (_, messages) = handled_at(handled, || {
            window.frame_messages(bar(false), &[press(), release()], handled)
        });
        messages
    }

    /// The machine drew a frame in 400 ms and more, and a double click's
    /// second press that came as the read bar's first frame was drawn was
    /// handled past the interval: timed by when it was handled, it reached
    /// the trash. Where the save itself took an interval, the bar never
    /// settled at all. A press it gets before it is on screen, near the
    /// click, is kept however late; one after it is timed from the frame
    /// before.
    #[test]
    fn a_double_clicks_second_handled_after_slow_frames_is_not_taken() {
        let settle = settle();
        let ms = |n| n * MS;
        assert_eq!(
            after_slow_frames(ms(350), ms(400), 1),
            [],
            "the first frame"
        );
        assert_eq!(after_slow_frames(ms(350), ms(400), 2), [], "the second");
        assert_eq!(
            after_slow_frames(settle + ms(100), ms(400), 1),
            [],
            "a slow save"
        );
        // On screen: the frame before began within the interval of the
        // first.
        assert_eq!(after_slow_frames(ms(30), settle / 3, 3), [], "on screen");
        // A press from then on came after the frame before began, past it.
        assert_eq!(
            after_slow_frames(ms(30), settle, 4),
            [Msg::Delete],
            "settled"
        );
    }

    /// A double click on an open panel's file: its first click closed the
    /// panel (the window got its focus back) and put the reader where the
    /// editor was; the second came down on the window. The window never
    /// saw where the first came down: anywhere on it is near.
    #[test]
    fn a_panels_double_click_is_kept_anywhere_on_what_its_first_put_there() {
        let t0 = Instant::now();
        let settle = settle();
        // Each a window of its own: once the second has come down, a click
        // elsewhere is no part of that double click.
        for (at, meant) in [(SAVE, Msg::Delete), (Point::new(280.0, 15.0), Msg::Edit)] {
            last_press::forget();
            let mut window = window();
            let _ = window.frame(bar(true), &[], t0 - 100 * MS);
            dialog::refocused(t0);
            let _ = window.drawn(|| bar(false), t0 + 30 * MS, t0 + 100 * MS);
            window.point_at(at);
            let mut click = |when: Instant| {
                handled_at(when, || {
                    window.frame_messages(bar(false), &[press(), release()], when)
                })
                .1
            };
            let second = t0 + 150 * MS;
            assert_eq!(click(second), [], "{at:?}");
            // Settled around it.
            let next = second + settle + 33 * MS;
            let _ = window.drawn(|| bar(false), second + 16 * MS, next - MS);
            let (_, messages) = handled_at(next, || {
                window.frame_messages(bar(false), &[press(), release()], next)
            });
            assert_eq!(messages, [meant]);
        }
    }

    /// Clicks in quick succession on Save: none reaches the trash that
    /// took its place, however many, at the system's fastest double-click
    /// speed too. The third did, an interval after the first. One after a
    /// short pause does.
    #[test]
    fn a_run_of_quick_clicks_reaches_nothing_its_first_put_there() {
        let run = |apart: Duration| {
            last_press::forget();
            let t0 = Instant::now();
            let mut window = window();
            let click = [press(), release()];
            let _ = handled_at(t0, || window.frame(bar(true), &click, t0));
            let mut last = t0;
            let mut clicked = |at: Instant| {
                let _ = window.drawn(|| bar(false), last + 16 * MS, at - MS);
                last = at;
                handled_at(at, || window.frame_messages(bar(false), &click, at)).1
            };
            for n in 1..=12 {
                let messages = clicked(t0 + n * apart);
                assert_eq!(messages, [], "click {n}, {apart:?} apart");
            }
            let paused = clicked(t0 + 12 * apart + 400 * MS);
            assert_eq!(paused, [Msg::Delete], "{apart:?} apart");
        };
        for speed in [150, 500, 5000].map(|n| n * MS) {
            dialog::with_system_interval(speed, || {
                for apart in [100, 200, 350] {
                    run(apart * MS);
                }
            });
        }
    }

    /// Away from the first click, a quick click is meant: on the other
    /// button, or on this one past the slop.
    #[test]
    fn a_click_away_from_the_first_is_taken_at_once() {
        let away = Vector::new(DRIFT_SLOP, 0.0);
        assert_eq!(second_click(SAVE + away, 100 * MS), [Msg::Delete]);
        assert_eq!(second_click(SAVE - away, 100 * MS), [Msg::Delete]);
        for drift in [1.0, 6.0, 15.0, 18.0, DRIFT_SLOP - 1.0] {
            let near = Vector::new(drift, 0.0);
            assert_eq!(second_click(SAVE - near, 100 * MS), [], "{drift} px");
        }
        // Edit, which took Delete's neighbour's place.
        assert_eq!(second_click(Point::new(280.0, 15.0), 100 * MS), [Msg::Edit]);
    }

    /// A view that scrolls gives what it holds the pointer in the coordinates
    /// of what scrolls: scrolled, the double click's second lay that far from
    /// its first, and asked to delete what that one had saved; and a click on
    /// the button as far beside it as the view was scrolled was kept.
    #[test]
    fn a_double_click_is_told_in_a_scrolled_view_as_in_any() {
        use iced::widget::scrollable::{Direction, Scrollbar};
        // The buttons at the window's top left, however far it is scrolled.
        let page = |editing: bool, by: Vector| -> Element<'static, Msg> {
            let room = iced::Padding::from(400.0).left(by.x).top(by.y);
            let both = Direction::Both {
                vertical: Scrollbar::new(),
                horizontal: Scrollbar::new(),
            };
            let page = container(buttons(editing)).padding(room);
            let page = iced::widget::scrollable(page).direction(both);
            track(page.width(SIZE.width).height(SIZE.height))
        };
        // On Delete, where Save was, and on Edit beside it.
        let (delete, edit) = (Point::new(120.0, 15.0), Point::new(40.0, 15.0));
        for by in [(0, 0), (0, 40), (0, 390), (80, 0), (390, 390)] {
            let by = Vector::new(by.0 as f32, by.1 as f32);
            for (at, sent) in [(delete, vec![]), (edit, vec![Msg::Edit])] {
                last_press::forget();
                let mut window = Frames::new(SIZE);
                window.point_at(delete);
                let t0 = Instant::now();
                let delta = mouse::ScrollDelta::Pixels { x: -by.x, y: -by.y };
                let wheel = Event::Mouse(mouse::Event::WheelScrolled { delta });
                let _ = window.frame(page(true, by), &[wheel], t0 - 100 * MS);
                let click = [press(), release()];
                let (_, saved) =
                    handled_at(t0, || window.frame_messages(page(true, by), &click, t0));
                assert_eq!(saved, [Msg::Save], "scrolled {by:?}");
                let second = t0 + 200 * MS;
                let _ = window.drawn(|| page(false, by), t0 + 30 * MS, second - MS);
                window.point_at(at);
                let (_, messages) = handled_at(second, || {
                    window.frame_messages(page(false, by), &click, second)
                });
                assert_eq!(messages, sent, "at {at}, scrolled {by:?}");
            }
        }
    }

    /// A press it kept is no click, however late its release: it reaches
    /// nothing, and takes nothing beneath it either.
    #[test]
    fn a_kept_press_is_no_click_when_it_is_let_go_after_the_interval() {
        let t0 = Instant::now();
        let settle = settle();
        let mut window = window();
        let _ = handled_at(t0, || window.frame(bar(true), &[press(), release()], t0));
        let kept_at = t0 + settle * 4 / 5;
        let _ = window.drawn(|| bar(false), t0 + 30 * MS, kept_at - MS);
        let (_, kept) = handled_at(kept_at, || {
            window.frame_messages(bar(false), &[press()], kept_at)
        });
        assert!(kept.is_empty());
        let late_at = t0 + settle + 100 * MS;
        let (_, late) = handled_at(late_at, || {
            window.frame_messages(bar(false), &[release()], late_at)
        });
        assert!(late.is_empty(), "{late:?}");
        // The next click there, once it has settled around that one, is the
        // button's.
        let next = kept_at + last_press::RUN_APART + 40 * MS;
        let _ = window.drawn(|| bar(false), late_at + 16 * MS, next - MS);
        let (_, clicked) = handled_at(next, || {
            window.frame_messages(bar(false), &[press(), release()], next)
        });
        assert_eq!(clicked, [Msg::Delete]);
    }

    /// A control no click put in place (the last ended an interval or more
    /// before its first frame) takes a click at once once it is on screen.
    #[test]
    fn with_no_recent_click_it_takes_a_click_at_once() {
        let t0 = Instant::now();
        let settle = settle();
        let mut window = window();
        let _ = handled_at(t0 - settle, || {
            window.frame(bar(true), &[press(), release()], t0 - settle)
        });
        let frames = dialog::first_frames(t0);
        for at in frames {
            let _ = window.frame(bar(false), &[], at);
        }
        let at = frames[3] + 10 * MS;
        let (_, clicked) = handled_at(at, || {
            window.frame_messages(bar(false), &[press(), release()], at)
        });
        assert_eq!(clicked, [Msg::Delete]);
    }

    /// While it settles under the pointer it shows no hover and the arrow,
    /// and asks for the frames that put it on screen and the one at which
    /// it settles; then it shows them again with no move of the pointer.
    #[test]
    fn nothing_looks_pressable_where_it_settles() {
        let t0 = Instant::now();
        let settle = settle();
        let mut window = window();
        let _ = handled_at(t0, || window.frame(bar(true), &[press(), release()], t0));
        assert_eq!(window.interaction(), mouse::Interaction::Pointer);
        let first = t0 + 30 * MS;
        for (n, at) in dialog::first_frames(first).into_iter().enumerate() {
            let more = window.frame_still(bar(false), &[], at);
            assert_eq!(more, n < 2, "it asks for the next after frame {n}");
            assert_eq!(window.interaction(), mouse::Interaction::Idle, "frame {n}");
        }
        let _ = window.frame_still(bar(false), &[], first + settle);
        assert_eq!(window.interaction(), mouse::Interaction::Idle, "at its end");
        let _ = window.frame_still(bar(false), &[], first + settle + 16 * MS);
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
        last_press::forget();
        let mut window = Frames::new(SIZE);
        window.point_at(at);
        // Settled long ago.
        let _ = window.drawn(|| view("a"), t0 - 10 * settle(), t0 - settle());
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

    /// A toggle, one button that stays the same widget on or off, in a
    /// window it settled in long ago; the pointer on it.
    fn toggle<'a>(on: bool) -> Element<'a, Msg> {
        let target = button(text("Edit")).width(80).height(30);
        track(container(just_placed(on, target.on_press(Msg::Edit))).padding(10))
    }

    fn toggle_window(t0: Instant) -> Frames {
        last_press::forget();
        let mut window = Frames::new(SIZE);
        window.point_at(Point::new(50.0, 25.0));
        let _ = window.drawn(|| toggle(false), t0 - 10 * settle(), t0 - settle());
        window
    }

    /// The main thread busy, a double click's second press came with its
    /// first's release: both went to the button before the page was built
    /// again, switched. The button was still pressed as it came into place
    /// under its new key, and let go it switched the toggle back.
    #[test]
    fn a_second_press_batched_with_the_firsts_release_does_not_switch_it_back() {
        let t0 = Instant::now();
        let mut window = toggle_window(t0);
        let mut sent = |on: bool, events: &[Event], at: Instant| {
            handled_at(at, || window.frame_messages(toggle(on), events, at)).1
        };
        assert_eq!(sent(false, &[press()], t0), []);
        let first = sent(false, &[release(), press()], t0 + 200 * MS);
        assert_eq!(first, [Msg::Edit], "the first click switches it");
        assert_eq!(sent(true, &[], t0 + 220 * MS), []);
        assert_eq!(sent(true, &[release()], t0 + 300 * MS), [], "the second");
        // Nothing of it is left: a click once it has settled is taken, once.
        let later = t0 + 300 * MS + 2 * settle();
        for n in 0..3 {
            assert_eq!(sent(true, &[], later + n * 16 * MS), []);
        }
        let later = later + 60 * MS;
        assert_eq!(sent(true, &[release()], later), []);
        assert_eq!(sent(true, &[press(), release()], later), [Msg::Edit]);
    }

    /// The main thread busy for longer still, both clicks of the double
    /// click came at once: the button took both, and what it switched it
    /// switched back. The run loop holds the second back until the page is
    /// built again, and it settles there as ever.
    #[test]
    fn a_double_click_in_one_batch_switches_a_toggle_once() {
        let t0 = Instant::now();
        let mut window = toggle_window(t0);
        let mut events = vec![press(), release(), press(), release()];
        let (mut on, mut switched, mut at) = (false, 0, t0);
        while !events.is_empty() {
            let (messages, held) = handled_at(at, || window.pass(toggle(on), &events, at));
            assert!(held.len() < events.len(), "each pass handles some");
            for _ in messages {
                on = !on;
                switched += 1;
            }
            events = held;
            at += 16 * MS;
        }
        assert_eq!((on, switched), (true, 1));
    }

    /// A click whose press came down before the toggle was switched by
    /// something else is still a click: it was no double click's second.
    #[test]
    fn a_click_held_as_it_is_switched_by_something_else_is_taken() {
        let t0 = Instant::now();
        let mut window = toggle_window(t0);
        let mut sent = |on: bool, events: &[Event], at: Instant| {
            handled_at(at, || window.frame_messages(toggle(on), events, at)).1
        };
        // The last click long over, then one near it.
        let last = t0 - 2 * settle();
        assert_eq!(sent(false, &[press(), release()], last), [Msg::Edit]);
        assert_eq!(sent(false, &[press()], t0), []);
        assert_eq!(sent(true, &[], t0 + 50 * MS), []);
        assert_eq!(sent(true, &[release()], t0 + 100 * MS), [Msg::Edit]);
    }

    /// Pressed with a key, what comes up in a control's place has the ring as
    /// that had it, but for what destroys: the next Space would press it.
    #[test]
    fn the_ring_does_not_stay_on_what_destroys_as_it_comes_into_place() {
        use crate::ui::core::widgets::button::button;
        use crate::ui::core::widgets::focus_ring::testing::key;
        use crate::ui::core::widgets::focus_traversal::{page_scope, testing::Window};
        use iced::keyboard::key::Named;
        use std::cell::Cell;

        for (destroys, then) in [(false, vec![Msg::Delete]), (true, vec![])] {
            let saved = Cell::new(false);
            let placed = |key: &'static str, message: Msg| {
                let there = button(text(key)).width(80).height(30).on_press(message);
                if destroys {
                    just_placed_to_destroy(key, there)
                } else {
                    just_placed(key, there)
                }
            };
            let mut window = Window::new(SIZE, || {
                page_scope(if saved.get() {
                    placed("delete", Msg::Delete)
                } else {
                    placed("save", Msg::Save)
                })
            });
            assert!(window.to(key(Named::Tab)).is_some());
            assert_eq!(window.does(key(Named::Space)), [Msg::Save]);
            saved.set(true);
            window.wait(Duration::from_secs(5));
            assert_eq!(window.ring().is_some(), !destroys);
            assert_eq!(window.does(key(Named::Space)), then);
            assert!(window.to(key(Named::Tab)).is_some(), "Tab goes to it");
        }
    }

    /// Edit clicked, closed again by Escape, then clicked again within a
    /// double click's interval: what is there the key put there, and the
    /// click is meant. It was held as the second of a double click the key
    /// had come between.
    #[test]
    fn a_click_on_what_a_key_put_there_is_taken_however_soon() {
        use iced::keyboard::{key::Named, Key};
        let t0 = Instant::now();
        let mut window = toggle_window(t0);
        let mut sent = |on: bool, events: &[Event], at: Instant| {
            handled_at(at, || window.frame_messages(toggle(on), events, at)).1
        };
        assert_eq!(sent(false, &[press(), release()], t0), [Msg::Edit]);
        let _ = sent(true, &[], t0 + 16 * MS);
        let escape = iced_test::simulator::press_key(Key::Named(Named::Escape), None);
        let _ = sent(true, &[escape], t0 + 150 * MS);
        for at in [170, 186, 202] {
            let _ = sent(false, &[], t0 + at * MS);
        }
        let again = sent(false, &[press(), release()], t0 + 250 * MS);
        assert_eq!(again, [Msg::Edit]);
        // Before it is on screen too.
        let escape = iced_test::simulator::press_key(Key::Named(Named::Escape), None);
        let _ = sent(true, &[escape], t0 + 270 * MS);
        let again = sent(false, &[press(), release()], t0 + 290 * MS);
        assert_eq!(again, [Msg::Edit], "at once");
    }
}
