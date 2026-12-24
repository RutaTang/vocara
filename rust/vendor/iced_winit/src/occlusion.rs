//! Whether anyone can see the window a frame is for (`rust/vendor/README.md`:
//! a Vocara patch).
//!
//! winit says when a window is fully covered, minimized, hidden or on another
//! Space, and when some of it shows again (`WindowEvent::Occluded`, from
//! AppKit's `windowDidChangeOcclusionState:`), which iced drops. The run loop
//! goes on drawing such a window when asked, so what comes up in it (a
//! dialog) drew its first frames before anyone could see them, and took them
//! for having been read: the first click after the window came back answered
//! it. The window's focus does not tell: a window on a Space swiped away from
//! may keep it.
//!
//! The run loop keeps which windows are covered ([`Covered`]) and hands each
//! its frames with [`covered`] saying so. A widget that waits to be seen
//! counts none of those, and asks for no more: the run loop draws the window
//! as it is uncovered.

use std::cell::Cell;

use winit::event::WindowEvent;

thread_local! {
    static COVERED: Cell<bool> = const { Cell::new(false) };
}

/// Whether the frame being handled is a covered window's.
pub fn covered() -> bool {
    COVERED.with(Cell::get)
}

/// Runs `f` with [`covered`] answering `covered` (on this thread), as the
/// run loop does around each frame; a test feeds its own.
pub fn with<R>(covered: bool, f: impl FnOnce() -> R) -> R {
    let before = COVERED.with(|cell| cell.replace(covered));
    let result = f();
    COVERED.with(|cell| cell.set(before));
    result
}

/// Whether a window is covered, by its events.
#[derive(Debug, Default)]
pub struct Covered(bool);

impl Covered {
    /// Whether it is now.
    pub fn is(&self) -> bool {
        self.0
    }

    /// Takes in `event`: whether it has just been uncovered, and is to be
    /// drawn. A press or a scroll that reached it shows that it is, whatever
    /// winit last said: had it missed the window's coming back, a dialog in
    /// it would have waited to be seen for good. A move does not (AppKit
    /// sends the window with the focus every one).
    pub fn event(&mut self, event: &WindowEvent) -> bool {
        let covered = match event {
            WindowEvent::Occluded(covered) => *covered,
            WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::Touch(_) => false,
            _ => return false,
        };
        std::mem::replace(&mut self.0, covered) && !covered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;
    use winit::event::{DeviceId, ElementState, MouseButton};

    #[test]
    fn a_window_is_drawn_as_it_is_uncovered() {
        let mut window = Covered::default();
        assert!(!window.event(&WindowEvent::Occluded(false)), "never was");
        assert!(!window.event(&WindowEvent::Occluded(true)));
        assert!(window.is());
        assert!(!window.event(&WindowEvent::Focused(true)));
        assert!(window.is(), "a covered window may have the focus");
        assert!(window.event(&WindowEvent::Occluded(false)));
        assert!(!window.is());
        assert!(!window.event(&WindowEvent::Occluded(false)), "once");
    }

    // winit's word that it is back missed, a press that reached it is as
    // good.
    #[test]
    fn a_press_on_a_window_uncovers_it() {
        let device_id = DeviceId::dummy();
        let press = WindowEvent::MouseInput {
            device_id,
            state: ElementState::Pressed,
            button: MouseButton::Left,
        };
        let mut window = Covered::default();
        assert!(!window.event(&press), "nothing to draw anew");
        let _ = window.event(&WindowEvent::Occluded(true));
        let moved = WindowEvent::CursorMoved {
            device_id,
            position: PhysicalPosition::new(1.0, 2.0),
        };
        assert!(!window.event(&moved));
        assert!(window.is());
        assert!(window.event(&press));
        assert!(!window.is());
    }

    #[test]
    fn only_the_frame_being_handled_is_covered() {
        assert!(!covered());
        with(true, || {
            assert!(covered());
            with(false, || assert!(!covered()));
            assert!(covered());
        });
        assert!(!covered());
    }
}
