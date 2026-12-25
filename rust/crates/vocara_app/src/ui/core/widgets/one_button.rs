//! One button at a time: while the primary button is held, whatever it went
//! down on has the pointer, and a press of any other button goes nowhere, nor
//! does that button's release, whenever it comes. So AppKit has it, whose
//! controls take the primary button's events alone while they track it.
//!
//! The right button pressed during a drag of a fader opened the menu of the
//! strip under it, and the menu's barrier took the fader's release: the
//! fader followed the pointer with no button held, and the next click
//! anywhere stored what it had come to. A clip slid to the song's start so,
//! and was saved there.
//!
//! The window's root asks ([`keeps`], from `held_modifiers::track`) before
//! anything has the event, so every control is held to it, one yet to be
//! written too. A button that was down before the primary is not kept: what
//! its press reached waits for its release.
//!
//! The window's own drag takes the primary button's release from the app (a
//! toolbar's empty part, `App`'s `DragWindow`), which says so
//! ([`let_go`]). A release that never comes for any other reason costs the
//! right clicks before the next click.

use std::cell::RefCell;

use iced::{mouse, Event};

/// The buttons the root has taken in.
#[derive(Debug, Default)]
struct Buttons {
    /// Whether the primary button is held.
    primary: bool,
    /// The others held whose press was kept.
    kept: Vec<mouse::Button>,
}

thread_local! {
    static BUTTONS: RefCell<Buttons> = const {
        RefCell::new(Buttons {
            primary: false,
            kept: Vec::new(),
        })
    };
}

/// Takes in `event`, and says whether to keep it from everything in the
/// window (see the module docs). One it keeps is captured there; any other
/// it is told again by the next to have it (an overlay, then what lies
/// beneath), and answers the same.
pub fn keeps(event: &Event) -> bool {
    let (button, down) = match event {
        Event::Mouse(mouse::Event::ButtonPressed(button)) => (*button, true),
        Event::Mouse(mouse::Event::ButtonReleased(button)) => (*button, false),
        _ => return false,
    };
    BUTTONS.with_borrow_mut(|buttons| {
        if button == mouse::Button::Left {
            buttons.primary = down;
            return false;
        }
        let was_kept = buttons.kept.contains(&button);
        buttons.kept.retain(|kept| *kept != button);
        if down && buttons.primary {
            buttons.kept.push(button);
        }
        if down {
            buttons.primary
        } else {
            was_kept
        }
    })
}

/// The primary button's release will not come: the window's drag takes it,
/// or the window is another (a new app's).
pub fn let_go() {
    BUTTONS.with_borrow_mut(|buttons| *buttons = Buttons::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use mouse::Button::{Left, Middle, Right};

    fn press(button: mouse::Button) -> bool {
        keeps(&Event::Mouse(mouse::Event::ButtonPressed(button)))
    }

    fn release(button: mouse::Button) -> bool {
        keeps(&Event::Mouse(mouse::Event::ButtonReleased(button)))
    }

    #[test]
    fn a_button_pressed_while_the_primary_is_held_is_kept_until_it_is_let_go() {
        for other in [Right, Middle] {
            assert!(!press(Left));
            assert!(press(other), "{other:?}");
            assert!(release(other), "{other:?}");
            // Let go after the primary, it is still the press that was kept.
            assert!(press(other));
            assert!(!release(Left));
            assert!(release(other), "{other:?}, let go last");
            // On its own it is the window's again.
            assert!(!press(other));
            assert!(!release(other));
        }
    }

    #[test]
    fn a_button_down_before_the_primary_is_let_go_where_it_went_down() {
        assert!(!press(Right));
        assert!(!press(Left));
        assert!(!release(Right));
        assert!(!release(Left));
    }

    // The window's drag takes the release (AppKit's, a window manager's): the
    // next right click opened nothing.
    #[test]
    fn a_button_the_windows_drag_took_is_held_no_more() {
        assert!(!press(Left));
        let_go();
        assert!(!press(Right));
        assert!(!release(Right));
    }

    #[test]
    fn a_press_whose_last_release_never_came_is_judged_anew() {
        assert!(!press(Left));
        assert!(press(Right));
        assert!(!release(Left));
        assert!(!press(Right), "nothing is held now");
        assert!(!release(Right));
    }
}
