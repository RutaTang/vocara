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
//! winit says so only as it changes: a window that comes up behind others
//! (the app started in the background) is never said to be covered. So the
//! run loop asks AppKit itself at a window's first frame ([`hidden`]).
//!
//! The run loop keeps which windows are covered ([`Windows`]) and hands each
//! its frames with [`covered`] saying so (`pass::draw`). A dialog, which
//! waits to be read, counts none of those, and asks for no more: the run loop
//! draws the window as it is uncovered.

use std::cell::Cell;

use rustc_hash::FxHashMap;
use winit::event::WindowEvent;

use crate::core::window;

thread_local! {
    static COVERED: Cell<bool> = const { Cell::new(false) };
}

/// Whether the frame being handled is a covered window's.
pub fn covered() -> bool {
    COVERED.with(Cell::get)
}

/// Runs `f` with [`covered`] answering `covered` (on this thread), as the
/// run loop does around each frame; a test feeds its own. As it was before
/// once `f` is over, by a panic too (the app catches some).
pub fn with<R>(covered: bool, f: impl FnOnce() -> R) -> R {
    struct Restore(bool);

    impl Drop for Restore {
        fn drop(&mut self) {
            COVERED.with(|cell| cell.set(self.0));
        }
    }

    let _restore = Restore(COVERED.with(|cell| cell.replace(covered)));
    f()
}

/// Which windows are covered.
#[derive(Debug, Default)]
pub struct Windows(FxHashMap<window::Id, Covered>);

impl Windows {
    /// Whether window `id` is as a frame of it is drawn. Until winit has
    /// said, or an event has shown it, `hidden` does.
    pub fn is(
        &mut self,
        id: window::Id,
        hidden: impl FnOnce() -> bool,
    ) -> bool {
        self.0.entry(id).or_default().is(hidden)
    }

    /// Takes in window `id`'s `event`: whether it has just been uncovered,
    /// and is to be drawn.
    pub fn event(&mut self, id: window::Id, event: &WindowEvent) -> bool {
        self.0.entry(id).or_default().event(event)
    }
}

/// Whether nobody can see any of `window`, as AppKit has it now
/// (`NSWindow.occlusionState`); never off macOS. A window on its way onto
/// the screen reads so until the window server has it there, which winit
/// then reports: what is read here and what it reports are one state.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
pub fn hidden(window: &winit::window::Window) -> bool {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSView, NSWindowOcclusionState};
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    if MainThreadMarker::new().is_none() {
        return false;
    }
    let Ok(handle) = window.window_handle() else {
        return false;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return false;
    };
    // SAFETY: an AppKit window handle's `ns_view` is the live `NSView`
    // winit made for this window, which the window keeps alive; it is read
    // on the main thread, as AppKit requires.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    view.window().is_some_and(|window| {
        !window
            .occlusionState()
            .contains(NSWindowOcclusionState::Visible)
    })
}

/// Off macOS a window's frames are taken for seen until winit says not.
#[cfg(not(target_os = "macos"))]
pub fn hidden(_window: &winit::window::Window) -> bool {
    false
}

/// Whether a window is covered, by its events, once known.
#[derive(Debug, Default)]
struct Covered(Option<bool>);

impl Covered {
    /// Whether it is now ([`Windows::is`]).
    fn is(&mut self, hidden: impl FnOnce() -> bool) -> bool {
        *self.0.get_or_insert_with(hidden)
    }

    /// Takes in `event`: whether it has just been uncovered, and is to be
    /// drawn. A press or a scroll that reached it shows that it is, whatever
    /// winit last said: had it missed the window's coming back, a dialog in
    /// it would have waited to be seen for good. A move does not (AppKit
    /// sends the window with the focus every one).
    fn event(&mut self, event: &WindowEvent) -> bool {
        let covered = match event {
            WindowEvent::Occluded(covered) => *covered,
            WindowEvent::MouseInput { .. }
            | WindowEvent::MouseWheel { .. }
            | WindowEvent::Touch(_) => false,
            _ => return false,
        };
        self.0.replace(covered) == Some(true) && !covered
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winit::dpi::PhysicalPosition;
    use winit::event::{DeviceId, ElementState, MouseButton};

    /// Asked of the system when it need not be.
    fn known() -> bool {
        panic!("known")
    }

    fn press() -> WindowEvent {
        WindowEvent::MouseInput {
            device_id: DeviceId::dummy(),
            state: ElementState::Pressed,
            button: MouseButton::Left,
        }
    }

    #[test]
    fn a_window_is_drawn_as_it_is_uncovered() {
        let (mut windows, id) = (Windows::default(), window::Id::unique());
        assert!(
            !windows.event(id, &WindowEvent::Occluded(false)),
            "never was"
        );
        assert!(!windows.event(id, &WindowEvent::Occluded(true)));
        assert!(windows.is(id, known));
        assert!(!windows.is(window::Id::unique(), || false), "another");
        assert!(!windows.event(id, &WindowEvent::Focused(true)));
        assert!(windows.is(id, known), "a covered window may have the focus");
        assert!(windows.event(id, &WindowEvent::Occluded(false)));
        assert!(!windows.is(id, known));
        assert!(!windows.event(id, &WindowEvent::Occluded(false)), "once");
    }

    // Come up behind another app's window, it changed nothing for winit to
    // tell: its frames were taken for seen.
    #[test]
    fn a_window_that_comes_up_covered_is_known_to_be() {
        let (mut windows, id) = (Windows::default(), window::Id::unique());
        assert!(!windows.event(id, &WindowEvent::Focused(false)));
        assert!(windows.is(id, || true), "asked at its first frame");
        assert!(windows.is(id, known), "once");
        assert!(windows.event(id, &WindowEvent::Occluded(false)));
        assert!(!windows.is(id, known));
    }

    // winit's word that it is back missed, a press that reached it is as
    // good.
    #[test]
    fn a_press_on_a_window_uncovers_it() {
        let (mut windows, id) = (Windows::default(), window::Id::unique());
        assert!(!windows.event(id, &press()), "nothing to draw anew");
        let _ = windows.event(id, &WindowEvent::Occluded(true));
        let moved = WindowEvent::CursorMoved {
            device_id: DeviceId::dummy(),
            position: PhysicalPosition::new(1.0, 2.0),
        };
        assert!(!windows.event(id, &moved));
        assert!(windows.is(id, known));
        assert!(windows.event(id, &press()));
        assert!(!windows.is(id, known));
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
        // One that panicked left every frame after it covered.
        let panicked = std::panic::catch_unwind(|| {
            with(true, || panic!("in a frame"));
        });
        assert!(panicked.is_err());
        assert!(!covered());
    }
}
