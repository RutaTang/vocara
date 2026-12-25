//! The window's last press, when and where it came down ([`last`]), and
//! its last click ([`last_click`]): when it went down and where, and when
//! it was let go, for what comes up under the pointer after it ([`Settle`]:
//! a dialog, `confirm_dialog::settling`; a control that took another's
//! place, `just_placed`). What a click put there comes up while that click
//! may still be a double click's first, and takes no press near it until
//! it no longer can be; what a key put there, or what came up on its own,
//! has no such click to wait out.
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
use std::time::{Duration, Instant};

use iced::window::RedrawRequest;
use iced::{keyboard, mouse, touch, window, Event, Point, Rectangle};

use super::gesture::{tap_time, CLICK_SLOP, DOUBLE_TAP_SLOP, DRIFT_SLOP};
use super::pan_zoom::platform_time;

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
    /// When it went down, on the pointer events' clock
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
    /// How long after the click before it ended this one came down, near
    /// where that one did, if that one may have gone on: a double click's
    /// second, if within its interval.
    pub follows: Option<Duration>,
    /// What pressed it, whose release lets it go.
    by: Option<Pointer>,
}

impl Click {
    /// When it ended: its release, or its press while it is held.
    pub fn ended(&self) -> Instant {
        self.released.unwrap_or(self.at)
    }

    /// The button or finger that still holds it, if it is a double click's
    /// second, `interval` long: what that double click's first set off may
    /// have taken the place of what it came down on.
    pub fn held_second(&self, interval: Duration) -> Option<Pointer> {
        let held = self.by.filter(|_| self.released.is_none());
        held.filter(|_| self.follows.is_some_and(|gap| gap < interval))
    }

    /// Whether what came up after it may be its doing, and a press near it
    /// its double click's second: no key went down since (what came up is
    /// the key's), and it was no secondary click (which opens a menu at the
    /// pointer, and a press on a row of it there is meant).
    fn may_go_on(&self) -> bool {
        let secondary =
            matches!(self.by, Some(Pointer::Button(button)) if button != mouse::Button::Left);
        !self.keyed && !secondary
    }

    /// Whether the pointer, at `at`, is where its double click's second
    /// would come down: within [`DRIFT_SLOP`] of it, or
    /// [`DOUBLE_TAP_SLOP`] of a finger's, whose second tap lands further
    /// off. One the window never saw came down anywhere.
    fn near(&self, at: Option<Point>) -> bool {
        match (self.position, at) {
            (Some(press), Some(at)) if self.finger => at.distance(press) <= DOUBLE_TAP_SLOP,
            (Some(press), Some(at)) => at.distance(press) < DRIFT_SLOP,
            _ => true,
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
        let follows = self.click.and_then(|last| match last.released {
            // Taken in twice: an overlay it came to did not take it.
            None if last.by == by => last.follows,
            Some(ended) if last.position.is_some() && last.may_go_on() && last.near(position) => {
                Some(at.saturating_duration_since(ended))
            }
            _ => None,
        });
        self.clicks += 1;
        self.click = Some(Click {
            serial: self.clicks,
            at,
            position,
            finger: matches!(by, Some(Pointer::Finger(_))),
            released,
            keyed: false,
            follows,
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

/// Whether the window has lost its focus and not had it back.
pub fn unfocused() -> bool {
    SEEN.with(Cell::get).unfocused
}

/// The window's last click, if it has had one: its last press, or the
/// click on a panel over it that gave it its focus back since.
pub fn last_click() -> Option<Click> {
    SEEN.with(Cell::get).click
}

/// Takes in `event`, the pointer at `cursor`: a press of a button or a
/// finger, or its release; a key after it; the window losing its focus, or
/// getting it back. A press with no pointer over the window is an
/// overlay's, which took it in first.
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
                // Since it ended, a key while it was held does not count.
                if let Some(last) = seen
                    .click
                    .as_mut()
                    .filter(|last| last.by == Some(by) && last.released.is_none())
                {
                    last.released = Some(now);
                    last.keyed = false;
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
                    last.keyed |=
                        matches!(event, Event::Keyboard(keyboard::Event::KeyPressed { .. }));
                }
            }
        }
        cell.set(seen);
    });
}

/// What has just come up under the pointer (a dialog,
/// `confirm_dialog::settling`; a control that took another's place,
/// `just_placed`), and the click that may have put it there: the window's
/// last click as its first frame began, unless that click cannot have.
///
/// It takes in its frames ([`Settle::frame`]): it is on screen ([`seen`])
/// from the third that shows it clearly, and once it has shown for as long
/// as it asks to ([`Read`]: a dialog, for a user to take it in). The window
/// hands in a frame before the presses it took while busy: those that came
/// before a frame began come in once that frame is drawn, and those that
/// came while it was drawn after the next. So a press it gets after a frame
/// came after the frame before began, and one it gets after the third that
/// showed it came after it was on screen. A press's time (`tap_time`) is
/// when it happened only where the platform tells it (a mouse button's, on
/// macOS); elsewhere it is when it was handled, as late as the frames were
/// slow.
///
/// A click may have put it there if it ended within `settle` (a double
/// click's interval) before the first frame began ([`opened`]), or is still
/// held, and no key went down since (what came up is the key's), unless it
/// was a secondary click: the second press of its double click comes within
/// `settle` of its end, and any press it takes once it is on screen came
/// after that frame.
/// It settles until `settle` after that frame, or after the click's release
/// where that comes later (a click held as it came up), and a press it gets
/// is settled if the frame before began by then ([`settling`]). Before it
/// is on screen a press near the click may be its double click's second
/// however late its first frame came, a slow update having held both: what
/// a press could have put there ([`holds`]). What it keeps presses from may
/// settle around those in turn ([`kept`]): as long as a run of quick clicks
/// goes on on one spot, each within [`RUN_APART`] of the last, it takes none
/// of them.
///
/// [`kept`]: Settle::kept
/// [`seen`]: Settle::seen
/// [`settling`]: Settle::settling
/// [`holds`]: Settle::holds
#[derive(Debug, Default)]
pub struct Settle {
    /// How many frames have shown it clearly, up to [`SEEN_AT`].
    frames: u8,
    /// When the last of those began.
    shown: Option<Instant>,
    /// The first frame its time to be read counts ([`Read`]).
    since: Option<Instant>,
    /// When it has shown for that long, from the frame after that one, by
    /// which that one is on screen.
    read: Option<Instant>,
    /// When the last frame that drew it began, and the one before.
    last: Option<Instant>,
    before: Option<Instant>,
    /// The window's last click as its first frame began.
    click: Option<Click>,
    /// Whether that click asked for it, so somebody expects it ([`Read`]).
    asked: bool,
    /// When it settles around that click, if that click may have put it
    /// there.
    settles: Option<Instant>,
    /// How long that is, at least, after the click is let go.
    lasts: Duration,
}

/// How much of it a frame draws ([`Settle::frame`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// None of it: a dialog's first frames, its card not yet begun to come
    /// in.
    Nothing,
    /// Some, too faint for a user to make out, but enough to catch the eye
    /// of one waiting for it ([`Read::asked`]).
    Barely,
    /// All, or near enough.
    Clearly,
}

/// How long what comes up must show before it is taken to be read
/// ([`Settle::frame`]). It counts from when a frame is on screen, which is
/// when the next begins: it counted from when that one began once, and where
/// a frame took a tenth of a second to draw, half the time was gone before
/// anyone could see a thing.
#[derive(Debug, Clone, Copy, Default)]
pub struct Read {
    /// What a click has just asked for, from the first frame that shows any
    /// of it: the user waits for it, and mostly knows what it will say.
    pub asked: Duration,
    /// What no click has just asked for (it came up on its own, or by a
    /// key), from the first that shows it clearly: the user may be about
    /// something else, and has it to notice first.
    pub unasked: Duration,
}

/// How long after a click ended what it asked for comes up, at most, whatever
/// the system's double-click interval: what comes later than that (a job's
/// end, after a save) the user no longer waits for ([`Read::unasked`]).
pub const ASKED_WITHIN: Duration = Duration::from_millis(500);

/// How long after one press of a run of quick clicks the next may come down,
/// at most: what the run came down on settles for that long after each
/// ([`Settle::kept`]). From press to press, as the pace of clicking is,
/// however long each is held. Longer than clicks three a second apart, so no
/// such run gets one in, and short enough of 400 ms for the two frames from
/// which a press counts as settled to come before a click that much later.
pub const RUN_APART: Duration = Duration::from_millis(360);

/// The frame that shows it clearly from which a press it gets came after it
/// was on screen ([`Settle`]): it came after the frame before began, after
/// the first that showed it had been drawn.
pub const SEEN_AT: u8 = 3;

impl Settle {
    /// What came up after the window's last click, `click`, as it was
    /// built (a view built after the update a click set off): it settles
    /// around that click, and keeps a press near it from before its first
    /// frame (one that came while the update ran is handed in after it,
    /// when the window took it in before that frame).
    pub fn after(click: Option<Click>) -> Self {
        Self {
            click,
            ..Self::default()
        }
    }

    /// A frame at `at`, which shows `shown` of it, the window's last click
    /// `last`, for what settles over `settle` and must show for as long as
    /// `read` says before it is on screen: the frame it asks for next.
    pub fn frame(
        &mut self,
        at: Instant,
        settle: Duration,
        read: Read,
        last: Option<Click>,
        shown: Shown,
    ) -> RedrawRequest {
        // The window hands a frame in again when an update it set off
        // changed what it draws.
        if shown == Shown::Clearly && self.shown.is_none_or(|shown| shown < at) {
            self.shown = Some(at);
            self.frames = (self.frames + 1).min(SEEN_AT);
        }
        if self.last.is_none_or(|last| last < at) {
            if self.last.is_none() {
                // The click it came after ([`Settle::after`]), else the
                // window's last; one the root took in before this frame
                // began (a test's clock may run either way).
                self.click = self.click.or(last).filter(|click| click.at <= at);
                self.lasts = settle;
                self.settles = self
                    .click
                    .filter(|click| opened(click, at, settle))
                    .map(|click| (at + settle).max(click.at + RUN_APART));
                self.asked = self.settles.is_some()
                    && self.click.is_some_and(|click| {
                        // One on a panel may have only brought the window
                        // back, to what came up while it was away.
                        click.position.is_some()
                            && at.saturating_duration_since(click.ended()) < ASKED_WITHIN
                    });
            }
            self.before = self.last.replace(at);
        }
        let (counts, read) = if self.asked {
            (shown != Shown::Nothing, read.asked)
        } else {
            (shown == Shown::Clearly, read.unasked)
        };
        match self.since {
            Some(since) if since < at => {
                self.read.get_or_insert(at + read);
            }
            None if counts => self.since = Some(at),
            _ => {}
        }
        let _ = self.took_in(last);
        if !self.seen() {
            return match self.read {
                Some(read) if self.frames >= SEEN_AT && at < read => RedrawRequest::At(read),
                _ => RedrawRequest::NextFrame,
            };
        }
        match self.settles {
            Some(settles) if at < settles => RedrawRequest::At(settles),
            // At or past it, but a press may yet have come before it.
            Some(_) if self.settling() => RedrawRequest::NextFrame,
            _ => RedrawRequest::Wait,
        }
    }

    /// Takes in the window's last click, `last`, at an event: if the click
    /// it settles around was held as it came up and has been let go since,
    /// a double click's second may come for as long after, and it asks for
    /// the frame at which it then settles.
    pub fn took_in(&mut self, last: Option<Click>) -> Option<RedrawRequest> {
        let (click, now) = self.click.as_mut().zip(last)?;
        let released = now.released.filter(|_| now.serial == click.serial)?;
        if click.released.is_some() {
            return None;
        }
        *click = now;
        let settles = self.settles.as_mut()?;
        *settles = (*settles).max(released + self.lasts);
        Some(RedrawRequest::At(*settles))
    }

    /// It kept a press, now the window's last click, `last`: it settles
    /// around that one now. A double click's first (meant for what was there
    /// before) may have a second for `settle` after it ends. A second has
    /// none, but may be one of a run of quick clicks: the next of that comes
    /// within [`RUN_APART`]. So may any that came near the last once this
    /// was on screen: it was kept only for want of a frame since this
    /// settled, and clicks that far apart would each put it off again.
    ///
    /// It settled around each for `settle` once: somebody clicking a button
    /// in it once a second, the system's double-click speed set slow, never
    /// got an answer in. And it kept two of a run at most once: the fourth
    /// of a run of clicks on a card's trash, nothing seeming to happen on a
    /// slow machine, came down on Delete in the dialog the first opened, and
    /// deleted the practice for good.
    pub fn kept(&mut self, last: Option<Click>, settle: Duration) {
        let Some(click) = last else {
            return;
        };
        let on = click.follows.is_some_and(|gap| gap < settle || self.seen());
        self.lasts = if on { Duration::ZERO } else { settle };
        self.settles = Some((click.at + RUN_APART).max(click.ended() + self.lasts));
        self.click = Some(click);
    }

    /// What it has shown nobody may have seen, and does not count: the
    /// window was covered, or did not have the focus (it may have been
    /// minimized or behind another). Nor does anyone wait for it any more.
    pub fn unseen(&mut self) {
        self.frames = 0;
        self.since = None;
        self.read = None;
        self.asked = false;
    }

    /// Whether a press it gets now came after it was on screen, and had
    /// shown for as long as it asks to.
    pub fn seen(&self) -> bool {
        self.frames >= SEEN_AT
            && self
                .read
                .zip(self.before)
                .is_some_and(|(read, before)| before >= read)
    }

    /// Whether the press being handled came down once it was on screen and
    /// had settled, where the platform tells when it came: no double click's
    /// second nor one of a run, however late a slow frame has it handled.
    pub fn settled_at_press(&self) -> bool {
        self.seen()
            && platform_time()
                .zip(self.settles)
                .is_some_and(|(at, settles)| settles <= at)
    }

    /// Whether a press it gets now may have come before it settles.
    pub fn settling(&self) -> bool {
        self.settles
            .zip(self.before)
            .is_some_and(|(settles, before)| before < settles)
    }

    /// Whether a press it gets now, the pointer at `at`, may be the second
    /// of the double click whose first put it there: near that click, while
    /// it settles, or before it is on screen if a click could have put it
    /// there (one that came down somewhere, near which only a double click's
    /// second lands, or any that may have opened it).
    pub fn holds(&self, at: Option<Point>) -> bool {
        let Some(click) = self.click.filter(Click::may_go_on) else {
            return false;
        };
        let placed = self.settles.is_some() || click.position.is_some();
        click.near(at) && (self.settling() || !self.seen() && placed)
    }

    /// [`Settle::holds`] of a menu over `bounds`, which mostly hangs from
    /// the pointer that opened it, its first row a few pixels under it: a
    /// click on that row on purpose lands as near as a double click's second
    /// that drifts, and was kept for as long as one might come. So once the
    /// menu is on screen, for somebody to aim at, only one within
    /// [`CLICK_SLOP`] is, by which a double click is counted; and near a
    /// click the menu lies over (pulled back into the window, it came up
    /// over what was clicked) as ever. Unless it took the place of the menu
    /// (`replaced`) that click picked a row of, whose rows were as close
    /// together: there too, once it has shown for as long as it asks to (it
    /// has a row right there, for a drifting second to pick).
    pub fn holds_in_menu(&self, at: Point, bounds: Rectangle, replaced: bool) -> bool {
        let press = self
            .click
            .filter(|click| !click.finger)
            .and_then(|click| click.position);
        let aimed = press.is_some_and(|press| {
            let across = press.x > bounds.x - 1.0 && press.x < bounds.x + bounds.width + 1.0;
            let hangs = across && (press.y - bounds.y).abs() < 1.0;
            (hangs || replaced) && self.seen() && at.distance(press) >= CLICK_SLOP
        });
        self.holds(Some(at)) && !aimed
    }
}

/// Whether `click` may have put there what a frame at `at` first draws,
/// over `settle` ([`Settle`]): it is still held, or it ended within
/// `settle` before that frame began. A press taken once that is on screen
/// came after that frame began: had the click ended `settle` or more
/// before, the press is no double click's second. The window may have
/// taken nothing in since (a window left idle after a panel's click, a
/// dialog that came up on its own much later): it settled for up to 1.5 s
/// all the same, deaf to clicks on what the user could read.
pub fn opened(click: &Click, at: Instant, settle: Duration) -> bool {
    // After a key a click near the last one is no double click's second:
    // Edit clicked, closed again by Escape, then clicked again was held as
    // if the first click had put it there.
    if !click.may_go_on() {
        return false;
    }
    click.released.is_none() || at.saturating_duration_since(click.ended()) < settle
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
        // it came down.
        let frame = |at| Event::Window(window::Event::RedrawRequested(at));
        let _ = ui.simulate([frame(t0 + ms(16)), frame(t0 + ms(32))]);
        assert_eq!(last_click(), Some(pressed), "held");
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
        assert_eq!(released.ended(), t0 + ms(150));
        // A frame since, then a key.
        let _ = ui.simulate([frame(t0 + ms(170))]);
        assert!(!last_click().expect("the press").keyed);
        let _ = handled_at(t0 + ms(400), || {
            ui.tap_key(keyboard::Key::Named(keyboard::key::Named::Backspace))
        });
        let keyed = last_click().expect("the press");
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
