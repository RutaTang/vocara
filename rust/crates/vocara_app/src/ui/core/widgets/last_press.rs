//! The window's last press, when it was handled and where ([`last`]), and
//! its last click ([`last_click`]): when it went down and where, when it
//! was let go, and when the window last took something in since (an event,
//! a frame), for a dialog that comes up after it
//! (`confirm_dialog::settling`). A dialog a click opened comes up under the
//! pointer while that click may still be a double click's first, and takes
//! no press near it until it no longer can be; one a key opened, or one
//! that came up on its own, has no such click to wait out.
//!
//! A click on a native panel over the window (an open panel's "Open") is
//! one the window never sees, but its double click's second press comes
//! down on the window once the panel has gone, and a dialog the panel's
//! choice opened may be up by then (the lyrics import's "Replace the
//! current lyrics?"). The panel took the window's focus and gives it back
//! as it goes, so the window getting its focus back stands for such a
//! click, at no place the window knows.
//!
//! The app's root (`held_modifiers::track`) takes each event in before
//! anything else has it, an overlay's too (a menu item's, whose click
//! opens a rename prompt): whatever takes a press keeps it from what lies
//! beneath.

use std::cell::Cell;
use std::time::Instant;

use iced::{keyboard, mouse, touch, window, Event, Point};

use super::gesture::tap_time;

/// A button or a finger.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pointer {
    Button(mouse::Button),
    Finger(touch::Finger),
}

/// The button or finger `event` presses (`true`) or lets go (`false`).
pub fn pressed(event: &Event) -> Option<(Pointer, bool)> {
    use touch::Event as Touch;
    match *event {
        Event::Mouse(mouse::Event::ButtonPressed(button)) => Some((Pointer::Button(button), true)),
        Event::Mouse(mouse::Event::ButtonReleased(button)) => {
            Some((Pointer::Button(button), false))
        }
        Event::Touch(Touch::FingerPressed { id, .. }) => Some((Pointer::Finger(id), true)),
        Event::Touch(Touch::FingerLifted { id, .. } | Touch::FingerLost { id, .. }) => {
            Some((Pointer::Finger(id), false))
        }
        _ => None,
    }
}

/// A press of a button or a finger.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Press {
    /// When it was handled, on the pointer events' clock
    /// (`gesture::tap_time`, which a test sets).
    pub at: Instant,
    /// Where it came down in the window.
    pub position: Point,
}

/// A click: a press of a button or a finger, or one on a panel over the
/// window that the window never saw.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Click {
    /// Which click this is: each the window takes in is another.
    pub serial: u64,
    /// When it went down, on the pointer events' clock
    /// (`gesture::tap_time`, which a test sets).
    pub at: Instant,
    /// Where it came down in the window; none for one the window never
    /// saw.
    pub position: Option<Point>,
    /// Whether a finger made it: a double tap's second lands further off
    /// than a double click's.
    pub finger: bool,
    /// When it was let go, once it was (one the window never saw: when the
    /// window got its focus back).
    pub released: Option<Instant>,
    /// Whether a key went down since it ended.
    pub keyed: bool,
    /// When the window last took something in since it ended (since it
    /// went down, while it is held), the last frame aside: an event, or a
    /// frame before that one.
    seen: Instant,
    /// The last frame the window drew since it ended.
    frame: Option<Instant>,
    /// What pressed it, whose release lets it go.
    by: Option<Pointer>,
}

impl Click {
    /// When it ended: its release, or its press while it is held.
    pub fn ended(&self) -> Instant {
        self.released.unwrap_or(self.at)
    }

    /// When the window last took something in (an event, a frame) since
    /// it ended, before a frame at `at`: a dialog that frame first draws
    /// takes a press only once it is on screen (`confirm_dialog::settling`),
    /// so one it takes came after then.
    pub fn seen_before(&self, at: Instant) -> Instant {
        match self.frame {
            Some(frame) if frame != at => self.seen.max(frame),
            _ => self.seen,
        }
    }
}

/// What the root has taken in.
#[derive(Debug, Clone, Copy, Default)]
struct Seen {
    /// The last press it saw.
    press: Option<Press>,
    /// The last click, and what came after it.
    click: Option<Click>,
    /// How many clicks it has taken in.
    clicks: u64,
    /// Whether the window has lost its focus and not had it back.
    unfocused: bool,
}

impl Seen {
    fn click(&mut self, by: Option<Pointer>, position: Option<Point>, released: Option<Instant>) {
        let at = tap_time();
        self.clicks += 1;
        self.click = Some(Click {
            serial: self.clicks,
            at,
            position,
            finger: matches!(by, Some(Pointer::Finger(_))),
            released,
            keyed: false,
            seen: at,
            frame: None,
            by,
        });
    }
}

thread_local! {
    static SEEN: Cell<Seen> = const {
        Cell::new(Seen {
            press: None,
            click: None,
            clicks: 0,
            unfocused: false,
        })
    };
}

/// Forgets every press and click taken in: the window has had none (a new
/// app's). What is taken in is the window's, kept for its thread (the one
/// the app's updates run on, which has one window), as the widgets that
/// read it have no other way to the app.
pub fn forget() {
    SEEN.with(|cell| cell.set(Seen::default()));
}

/// The window's last press, if it has had one.
pub fn last() -> Option<Press> {
    SEEN.with(Cell::get).press
}

/// The window's last click, if it has had one: its last press, or the
/// click on a panel over it that gave it its focus back since.
pub fn last_click() -> Option<Click> {
    SEEN.with(Cell::get).click
}

/// Takes in `event`, the pointer at `cursor`: a press of a button or a
/// finger, or its release; whatever comes after it (a frame, a key, a
/// move); the window losing its focus, or getting it back. A press with no
/// pointer over the window is an overlay's, which took it in first.
pub fn saw(event: &Event, cursor: mouse::Cursor) {
    SEEN.with(|cell| {
        let mut seen = cell.get();
        let position = match event {
            Event::Touch(touch::Event::FingerPressed { position, .. }) => Some(*position),
            _ => cursor.position(),
        };
        match (pressed(event), event) {
            (Some((by, true)), _) if position.is_some() => {
                seen.press = position.map(|position| Press {
                    at: tap_time(),
                    position,
                });
                seen.click(Some(by), position, None);
            }
            (Some((by, false)), _) => {
                let now = tap_time();
                match seen.click.as_mut() {
                    // Since it ended, what came while it was held does not
                    // count.
                    Some(last) if last.by == Some(by) && last.released.is_none() => {
                        last.released = Some(now);
                        last.keyed = false;
                        last.seen = now;
                        last.frame = None;
                    }
                    Some(last) => last.seen = last.seen.max(now),
                    None => {}
                }
            }
            (None, Event::Window(window::Event::RedrawRequested(at))) => {
                if let Some(last) = seen.click.as_mut().filter(|last| last.frame != Some(*at)) {
                    if let Some(frame) = last.frame {
                        last.seen = last.seen.max(frame);
                    }
                    last.frame = Some(*at);
                }
            }
            // Got back (not got at launch): a click on a panel over it may
            // have just closed that panel.
            (None, Event::Window(window::Event::Focused)) if seen.unfocused => {
                seen.unfocused = false;
                seen.click(None, None, Some(tap_time()));
            }
            _ => {
                if matches!(event, Event::Window(window::Event::Unfocused)) {
                    seen.unfocused = true;
                }
                if let Some(last) = seen.click.as_mut() {
                    last.seen = last.seen.max(tap_time());
                    last.keyed |=
                        matches!(event, Event::Keyboard(keyboard::Event::KeyPressed { .. }));
                }
            }
        }
        cell.set(seen);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::widget::{button, Space};
    use iced::Length;
    use std::time::Duration;

    /// The root takes a press in whatever then takes it (an overlay's:
    /// see `held_modifiers`' tests), and its release, and a frame or a key
    /// after it.
    #[test]
    fn the_root_takes_in_each_click_when_and_where_it_came_and_what_came_after() {
        let t0 = Instant::now();
        let ms = Duration::from_millis;
        let mut ui = iced_test::simulator(track(
            button(Space::new().width(Length::Fill).height(Length::Fill)).on_press(()),
        ));
        assert_eq!(last_click(), None);
        assert_eq!(last(), None);
        ui.point_at(Point::new(40.0, 50.0));
        let _ = handled_at(t0, || {
            ui.simulate([Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))])
        });
        let pressed = last_click().expect("a press the button took");
        assert_eq!(
            (
                pressed.at,
                pressed.position,
                pressed.released,
                pressed.finger
            ),
            (t0, Some(Point::new(40.0, 50.0)), None, false)
        );
        // The press itself, as it was read before clicks were.
        let at = Point::new(40.0, 50.0);
        assert_eq!(
            last(),
            Some(Press {
                at: t0,
                position: at
            })
        );
        // Frames while it is held, then its release elsewhere: let go where
        // it came down, nothing taken in since.
        let frame = |at| Event::Window(window::Event::RedrawRequested(at));
        let _ = ui.simulate([frame(t0 + ms(16)), frame(t0 + ms(32))]);
        let held = last_click().expect("the press");
        assert_eq!(held.seen_before(t0 + ms(32)), t0 + ms(16), "by that frame");
        assert_eq!(held.seen_before(t0 + ms(48)), t0 + ms(32), "by a later");
        ui.point_at(Point::new(90.0, 10.0));
        let _ = handled_at(t0 + ms(150), || {
            ui.simulate([Event::Mouse(mouse::Event::ButtonReleased(
                mouse::Button::Left,
            ))])
        });
        let released = last_click().expect("the press");
        assert_eq!(
            (released.serial, released.position, released.released),
            (pressed.serial, pressed.position, Some(t0 + ms(150)))
        );
        assert_eq!(released.seen_before(t0 + ms(170)), t0 + ms(150));
        // A frame since, the same frame again (a frame whose update
        // rebuilt the view), then a key.
        let _ = ui.simulate([frame(t0 + ms(170)), frame(t0 + ms(170))]);
        let drawn = last_click().expect("the press");
        assert_eq!(drawn.seen_before(t0 + ms(170)), t0 + ms(150));
        assert!(!drawn.keyed);
        let _ = handled_at(t0 + ms(400), || {
            ui.tap_key(keyboard::Key::Named(keyboard::key::Named::Backspace))
        });
        let keyed = last_click().expect("the press");
        assert_eq!(keyed.seen_before(t0 + ms(420)), t0 + ms(400));
        assert!(keyed.keyed);
        // A move is no press, but taken in; another button's is another
        // click.
        let moved = Point::new(91.0, 10.0);
        ui.point_at(moved);
        let _ = handled_at(t0 + ms(500), || {
            ui.simulate([Event::Mouse(mouse::Event::CursorMoved { position: moved })])
        });
        let after = last_click().expect("the press");
        assert_eq!(after.serial, pressed.serial);
        assert_eq!(after.seen_before(t0 + ms(520)), t0 + ms(500));
        let _ = ui.simulate([Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Right,
        ))]);
        let right = last_click().expect("the right press");
        assert_ne!(right.serial, pressed.serial);
        assert_eq!(right.position, Some(moved));
        assert_eq!(last().map(|press| press.position), Some(moved));
        // The left button's release does not let it go.
        let _ = ui.simulate([Event::Mouse(mouse::Event::ButtonReleased(
            mouse::Button::Left,
        ))]);
        assert_eq!(last_click().and_then(|click| click.released), None);
    }

    /// A finger's press is a finger's: its double tap's second may land
    /// further off.
    #[test]
    fn a_fingers_press_is_taken_in_where_the_finger_came_down() {
        let mut ui = iced_test::simulator(track::<()>(Space::new()));
        let id = touch::Finger(7);
        let at = Point::new(120.0, 80.0);
        let _ = ui.simulate([Event::Touch(touch::Event::FingerPressed {
            id,
            position: at,
        })]);
        let press = last_click().expect("the finger's");
        assert_eq!((press.position, press.finger), (Some(at), true));
        let _ = ui.simulate([Event::Touch(touch::Event::FingerLifted {
            id,
            position: at,
        })]);
        assert!(last_click().is_some_and(|click| click.released.is_some()));
    }

    /// The window getting its focus back, after losing it to a panel over
    /// it, stands for the click that closed that panel; getting it at
    /// launch does not.
    #[test]
    fn the_window_getting_its_focus_back_stands_for_a_click_it_never_saw() {
        let t0 = Instant::now();
        let mut ui = iced_test::simulator(track::<()>(Space::new()));
        let _ = handled_at(t0, || ui.simulate([Event::Window(window::Event::Focused)]));
        assert_eq!(last_click(), None, "at launch");
        let _ = ui.simulate([Event::Window(window::Event::Unfocused)]);
        let _ = handled_at(t0, || ui.simulate([Event::Window(window::Event::Focused)]));
        let unseen = last_click().expect("the panel's click");
        assert_eq!(
            (unseen.at, unseen.position, unseen.released),
            (t0, None, Some(t0))
        );
        assert_eq!(last(), None, "a click, but no press the window saw");
        // Focused once more without losing it first: nothing new.
        let _ = ui.simulate([Event::Window(window::Event::Focused)]);
        assert_eq!(last_click().map(|click| click.serial), Some(unseen.serial));
    }
}
