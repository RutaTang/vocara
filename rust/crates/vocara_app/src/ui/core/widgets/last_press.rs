//! The window's last press: when it was handled and where, for a dialog
//! that comes up after it (`confirm_dialog::settling`). A dialog a click
//! opened comes up under the pointer while that click may still be a
//! double click's first, and takes no press near it until it no longer
//! can be; one a key opened, or one that came up on its own, has no such
//! click to wait out.
//!
//! The app's root (`held_modifiers::track`) takes each press in before
//! anything else has the event, an overlay's too (a menu item's, whose
//! click opens a rename prompt): whatever takes a press keeps it from what
//! lies beneath.

use std::cell::Cell;
use std::time::Instant;

use iced::{mouse, touch, Event, Point};

use super::gesture::tap_time;

/// A press of a button or a finger.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Press {
    /// When it was handled, on the pointer events' clock
    /// (`gesture::tap_time`, which a test sets).
    pub at: Instant,
    /// Where it came down in the window.
    pub position: Point,
}

thread_local! {
    /// The last press taken in.
    static LAST: Cell<Option<Press>> = const { Cell::new(None) };
}

/// The window's last press, if it has had one.
pub fn last() -> Option<Press> {
    LAST.with(Cell::get)
}

/// Takes in `event` if it presses a button or a finger, the pointer at
/// `cursor`. A press with no pointer over the window is an overlay's,
/// which took it in first.
pub fn saw(event: &Event, cursor: mouse::Cursor) {
    let position = match event {
        Event::Mouse(mouse::Event::ButtonPressed(_)) => cursor.position(),
        Event::Touch(touch::Event::FingerPressed { position, .. }) => Some(*position),
        _ => return,
    };
    if let Some(position) = position {
        let press = Press {
            at: tap_time(),
            position,
        };
        LAST.with(|last| last.set(Some(press)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::widget::{button, Space};
    use iced::Length;

    /// The root takes a press in whatever then takes it (an overlay's:
    /// see `held_modifiers`' tests).
    #[test]
    fn the_root_takes_in_each_press_when_and_where_it_came() {
        let t0 = Instant::now();
        let mut ui = iced_test::simulator(track(
            button(Space::new().width(Length::Fill).height(Length::Fill)).on_press(()),
        ));
        assert_eq!(last(), None);
        ui.point_at(Point::new(40.0, 50.0));
        let _ = handled_at(t0, || {
            ui.simulate([Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))])
        });
        assert_eq!(
            last(),
            Some(Press {
                at: t0,
                position: Point::new(40.0, 50.0)
            }),
            "a press the button took"
        );
        // A release or a move is no press.
        ui.point_at(Point::new(90.0, 10.0));
        let _ = ui.simulate([Event::Mouse(mouse::Event::ButtonReleased(
            mouse::Button::Left,
        ))]);
        assert_eq!(
            last().map(|press| press.position),
            Some(Point::new(40.0, 50.0))
        );
        let _ = ui.simulate([Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Right,
        ))]);
        assert_eq!(
            last().map(|press| press.position),
            Some(Point::new(90.0, 10.0))
        );
    }
}
