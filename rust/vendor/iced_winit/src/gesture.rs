//! vocara: the gesture a wheel event belongs to, which iced's
//! `mouse::Event::WheelScrolled` cannot carry. Not part of upstream
//! iced_winit (see `rust/vendor/README.md`).
//!
//! winit 0.30 reports a scroll's phase with macOS's momentum phase merged
//! into it, and iced drops even that. Flutter's macOS embedder told them
//! apart (`FlutterViewController.mm`, Flutter 3.38.4:
//! `dispatchGestureEvent:` and `dispatchMouseEvent:phase:`):
//!
//! - a scroll with a gesture phase (a trackpad's two fingers, a Magic
//!   Mouse's) became a pan-zoom gesture: `kPanZoomStart` on `Began` or
//!   `MayBegin`, `kPanZoomUpdate` on `Changed` (its pan the sum of the
//!   `scrollingDelta`s), `kPanZoomEnd` on `Ended` or `Cancelled`; a start
//!   while one is under way, or an end with none, was dropped;
//! - a trackpad's pinch (`magnifyWithEvent:`, through the same
//!   `dispatchGestureEvent:`) was part of the same pan-zoom gesture, by the
//!   same phases ("Multiple gesture recognizers could be active at once, we
//!   can't send multiple kPanZoomStart"): a pinch and a two-finger scroll
//!   under way together made one gesture, its start the first one's. Each
//!   kind kept the phase of its last start or end (`pan_gesture_phase`,
//!   `scale_gesture_phase`), and an end was dropped while the other kind's
//!   was `Began` ("a different type is still active"). A pinch's `Changed`
//!   added its `magnification` to the gesture's (`_mouseState.scale`), and
//!   each update of the gesture, a scroll's as well as a pinch's, carried 2
//!   to the power of that sum as its `scale` (`pow(2.0, ...)`: the zoom
//!   since the gesture's start, 1 before any pinch); a pinch's update moved
//!   its pan by nothing. The end that went out reset the gesture
//!   (`GestureReset`: its scale, whether one is under way, both phases).
//!   Only a scroll's start cleared the momentum's stamp (below);
//! - a scroll with neither phase nor momentum phase (a mouse wheel, or a
//!   precise device that sends no phases) became a scroll signal, its
//!   delta `scrollingDelta` (times 40 when not precise);
//! - the momentum macOS sends after the fingers lift reached no widget at
//!   all ("the framework will generate scroll momentum"), nor did a
//!   `Stationary` phase; each of its `Changed` events stamped the time
//!   (`last_scroll_momentum_changed_time`, from the first `Changed` on: a
//!   workaround for `touchesBegan:` in low power mode), which a pan-zoom
//!   start cleared;
//! - a finger touching the trackpad (`touchesBeganWithEvent:` with a touch
//!   in `allTouches`; the view allowed indirect touches and wanted resting
//!   ones, `viewDidLoad`) less than 50 ms after that stamp
//!   (`kTrackpadTouchInertiaCancelWindowMs`) became a
//!   `kFlutterPointerSignalKindScrollInertiaCancel` signal where the
//!   pointer was (`locationInWindow`), and cleared the stamp: one cancel
//!   per momentum. The framework handed it to every scrollable its hit
//!   test reached, which stopped what was moving it
//!   (`PointerScrollInertiaCancelEvent`).
//!
//! The run loop reads, while it converts a `MouseWheel`, the event AppKit
//! is dispatching (`NSApp.currentEvent`: winit handles the scroll inside
//! the view's `scrollWheel:` and iced converts it before it returns),
//! checks it is the one winit made the event of, runs the embedder's
//! state machine over it ([`Embedder`]), and hands each wheel event to the
//! interface on its own with its [`Wheel`] set ([`update_each`]): a widget
//! reads it with [`current`] while it handles that `WheelScrolled`. Off
//! macOS, and for an event whose `NSEvent` cannot be read back, there is
//! none; the app takes such a wheel event as a scroll signal.
//!
//! winit reports a pinch itself (`WindowEvent::PinchGesture`, from the
//! view's `magnifyWithEvent:`: its phase, `Began`, `Changed`, `Ended` or
//! `Cancelled`, the others dropped, and its magnification), which iced
//! drops. The run loop runs the same embedder over it ([`Embedder::pinch`];
//! its time the `NSEvent`'s while AppKit is dispatching it) and hands it to
//! the interface as a `WheelScrolled` of no delta with its gesture
//! ([`pinch_event`]), hit tested at the cursor, which winit moves to the
//! pinch's place first. A rotation (`rotateWithEvent:`) was the embedder's
//! third kind of the gesture; the app has no use for its angle, and winit's
//! `RotationGesture` is not read, so a rotation neither starts a gesture
//! nor holds one open.
//!
//! Flutter's embedder never ended a gesture whose end AppKit did not send.
//! A pinch whose `Ended` never came (the window resigning key mid-pinch,
//! say, as a system prompt takes the focus) then held every later
//! two-finger scroll inside it: each scroll's start dropped as one already
//! under way, its end held while the pinch was still `Began`, so every
//! scroll was an update of the stale gesture, which only the view it
//! started on follows. So the window's losing its focus ends the gesture
//! under way, if one is, and resets it ([`Embedder::focus`]); the end
//! reaches the interface as a wheel event of no delta ([`end_event`]). A
//! pinch is not ended for having had no event for a while: AppKit sends
//! none while the fingers hold still mid-pinch, so that would cut short a
//! slow pinch that pauses.
//!
//! winit reads no touches, so each window's view is set up as Flutter's
//! was and its class given a `touchesBeganWithEvent:` that records each
//! touch ([`accept_touches`], [`Touch`]) and calls through to what the
//! class had. Before each event it handles, the run loop takes the touches
//! recorded since ([`take_touches`]) and runs the embedder's rule over
//! each ([`Embedder::touched`]): an inertia cancel reaches the interface
//! as a `WheelScrolled` of no delta whose gesture is
//! [`Pointer::ScrollInertiaCancel`], hit tested where the touch was
//! ([`cursor`]). Off macOS there are no touches.
//!
//! The run loop hands a frame's events to the interface in one batch, with
//! one cursor: where the pointer was once they were all in. A slow frame's
//! batch held a double click's second press, its release and the moves
//! after them, so a hand that moved on 6 px or more after the click had
//! the press judged where it ended up (a dialog's guard let it through,
//! and the button there took it). So the run loop records, as each event
//! comes in, where the window's cursor is then ([`Arrival`]: winit moves
//! the cursor to a press or release first, and a touch carries its place),
//! and hands each mouse button's press or release and each finger's press,
//! lift or loss to the interface on its own with that cursor, as it does
//! each wheel event, and the events between them, a run at a time, with
//! the cursor their last left ([`update_pass`], [`cursor`]). With the
//! batch's last cursor, the moves before a press told a widget the pointer
//! was where it went after it: a menu that lights the row under a move and
//! takes the press for that row picked the row the hand had moved on to,
//! a drag jumped there before its release, and a wheel turned before the
//! hand moved on scrolled what it moved to. It also reads, while it
//! converts a mouse button's event, the `NSEvent` AppKit is dispatching,
//! checks it is the one winit made the event of, and records its time: the
//! widgets time a press by when it happened ([`arrival`]), not by when a
//! slow frame let it be handled. Off macOS (winit drops X11's times) and
//! for a finger there is no time.
//!
//! The interface is built again, with what a click or a key set off, only
//! once the batch is handed in, so a press that came after that waits for
//! the next, after the frame that draws the change ([`update_pass`]).

use crate::core::event;
use crate::core::mouse;
use crate::core::time::{Duration, Instant};
use crate::core::{Event, Point, Vector, input_method, keyboard, touch};
use crate::runtime::user_interface;

use std::cell::Cell;

/// `kTrackpadTouchInertiaCancelWindowMs` (in seconds, despite its name):
/// how soon after the momentum's last change a touch cancels it ("to
/// account for delays in event propagation observed in macOS Ventura").
pub const INERTIA_CANCEL_WINDOW: Duration = Duration::from_millis(50);

/// A phase of a scroll gesture, as AppKit reports it (`NSEventPhase`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// `NSEventPhaseNone`.
    #[default]
    None,
    /// `NSEventPhaseBegan`.
    Began,
    /// `NSEventPhaseStationary` (or a value AppKit does not document).
    Stationary,
    /// `NSEventPhaseChanged`.
    Changed,
    /// `NSEventPhaseEnded`.
    Ended,
    /// `NSEventPhaseCancelled`.
    Cancelled,
    /// `NSEventPhaseMayBegin`.
    MayBegin,
}

/// What AppKit said of a scroll event beyond what winit passes on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Platform {
    /// `NSEvent.phase`: the fingers' phase.
    pub phase: Phase,
    /// `NSEvent.momentumPhase`: the momentum's phase after they lifted.
    pub momentum_phase: Phase,
    /// `hasPreciseScrollingDeltas`: the deltas are points, not lines.
    pub precise: bool,
    /// `scrollingDeltaX` and `scrollingDeltaY`: points (lines when not
    /// precise), positive toward the right and the bottom (the content
    /// moving with the fingers, in macOS's natural direction).
    pub delta: Vector,
    /// When it happened (`NSEvent.timestamp`, on this process's clock):
    /// Flutter's `PointerEvent.timeStamp`, which its velocity trackers
    /// sample.
    pub time: Instant,
}

/// What Flutter's embedder sent the framework for a scroll event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pointer {
    /// `kHover` with a scroll signal: a `PointerScrollEvent`.
    Signal,
    /// `kPanZoomStart`: a `PointerPanZoomStartEvent`.
    PanZoomStart,
    /// `kPanZoomUpdate`: a `PointerPanZoomUpdateEvent`, its `panDelta`
    /// the event's [`Platform::delta`] (none for a pinch's), its `scale`
    /// the [`Wheel::scale`].
    PanZoomUpdate,
    /// `kPanZoomEnd`: a `PointerPanZoomEndEvent`.
    PanZoomEnd,
    /// `kFlutterPointerSignalKindScrollInertiaCancel`: a
    /// `PointerScrollInertiaCancelEvent`, which a touch on the trackpad
    /// sent while macOS's momentum ran (see the module docs). Not a
    /// scroll: the run loop makes its wheel event, of no delta.
    ScrollInertiaCancel,
    /// Nothing: momentum, a `Stationary` phase, or a start or an end the
    /// embedder dropped.
    None,
}

/// A wheel event's gesture: see the module docs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Wheel {
    /// What AppKit said of it; for an inertia cancel, the touch's time
    /// alone (no phases, no delta); for a pinch, its phase and time (no
    /// delta).
    pub platform: Platform,
    /// What the embedder made of it.
    pub pointer: Pointer,
    /// An update's `scale` (`PointerPanZoomUpdateEvent.scale`): how far its
    /// gesture's pinch has zoomed since the gesture's start, 2 to the power
    /// of the magnifications so far, 1 while it has not pinched; 1 for an
    /// event that is no update.
    pub scale: f64,
    /// The pan-zoom gesture it belongs to, counted from 1 (a new one at
    /// each start the embedder sends); an event after it (its momentum, a
    /// signal, an inertia cancel) carries the last one's, 0 before any.
    pub gesture: u64,
    /// Where an inertia cancel's touch was (`locationInWindow`), in the
    /// interface's coordinates: the run loop hands the widgets that as the
    /// cursor for its event ([`cursor`]). None for a scroll, which moved
    /// the cursor itself (winit's `scrollWheel:` reports its location
    /// first), and for a cancel a test sends where its pointer is.
    pub position: Option<Point>,
}

thread_local! {
    static CURRENT: Cell<Option<Wheel>> = const { Cell::new(None) };
}

/// The wheel event being handled now: the gesture of the `WheelScrolled`
/// a widget is handling, if the platform told it.
pub fn current() -> Option<Wheel> {
    CURRENT.with(Cell::get)
}

/// Runs `f` with [`current`] answering `wheel` (on this thread), as the
/// run loop does around each wheel event; a test feeds its own.
pub fn with<R>(wheel: Option<Wheel>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Wheel>);

    impl Drop for Restore {
        fn drop(&mut self) {
            CURRENT.with(|current| current.set(self.0));
        }
    }

    let _restore = Restore(CURRENT.with(|current| current.replace(wheel)));
    f()
}

/// Where the pointer was and when, as an event came in (see the module
/// docs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arrival {
    /// The window's cursor once it was in: where a press or release came
    /// down (winit moves the cursor there first), where a finger was, where
    /// a move went.
    pub cursor: mouse::Cursor,
    /// When it happened (`NSEvent.timestamp`, on this process's clock): a
    /// mouse button's on macOS, when the event AppKit was dispatching is
    /// the one winit made it of ([`button_time`]); none for any other
    /// event, and none off macOS.
    pub time: Option<Instant>,
}

thread_local! {
    static ARRIVAL: Cell<Option<Arrival>> = const { Cell::new(None) };
}

/// The event being handled now, or the last of its run ([`update_each`]):
/// where the pointer was, and when, as it came in, if the run loop recorded
/// it.
pub fn arrival() -> Option<Arrival> {
    ARRIVAL.with(Cell::get)
}

/// Runs `f` with [`arrival`] answering `arrival` (on this thread), as the
/// run loop does around each event it hands in on its own, and each run of
/// the others; a test feeds its own.
pub fn arriving<R>(arrival: Option<Arrival>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arrival>);

    impl Drop for Restore {
        fn drop(&mut self) {
            ARRIVAL.with(|current| current.set(self.0));
        }
    }

    let _restore = Restore(ARRIVAL.with(|current| current.replace(arrival)));
    f()
}

/// Whether the run loop hands `event` to the interface on its own, where
/// and when it came in ([`Arrival`]): a mouse button's press or release, a
/// finger's press, lift or loss.
pub fn is_arrival(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(
            mouse::Event::ButtonPressed(_) | mouse::Event::ButtonReleased(_)
        ) | Event::Touch(
            touch::Event::FingerPressed { .. }
                | touch::Event::FingerLifted { .. }
                | touch::Event::FingerLost { .. }
        )
    )
}

/// Whether `event` is a press of a button or a finger.
fn is_press(event: &Event) -> bool {
    matches!(
        event,
        Event::Mouse(mouse::Event::ButtonPressed(_))
            | Event::Touch(touch::Event::FingerPressed { .. })
    )
}

/// Whether `event` is a wheel's.
fn is_wheel(event: &Event) -> bool {
    matches!(event, Event::Mouse(mouse::Event::WheelScrolled { .. }))
}

/// Whether `event` is typing: a key's press, or a repeat of it, or the text
/// an input method makes of keys, or of none (dictation, the emoji picker).
fn is_typing(event: &Event) -> bool {
    matches!(
        event,
        Event::Keyboard(keyboard::Event::KeyPressed { .. })
            | Event::InputMethod(
                input_method::Event::Preedit(..)
                    | input_method::Event::Commit(_)
            )
    )
}

/// Whether `event` is a press of a key that answers what is up, and has the
/// next thing take its place: Return, or Escape. Not a repeat of it, which
/// is typing: held in a text editor on a slow machine, Return made a line a
/// frame, and went on for seconds after it was let go.
fn answers(event: &Event) -> bool {
    matches!(
        event,
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: keyboard::Key::Named(
                keyboard::key::Named::Enter | keyboard::key::Named::Escape
            ),
            repeat: false,
            ..
        })
    )
}

/// The arrivals of `events`, one each, as the run loop's window state
/// records them: the cursor `cursor` before the first event, following each
/// move, leave and touch as it comes; no times. Public so a test harness
/// dispatches as the run loop does.
pub fn arrivals(
    cursor: mouse::Cursor,
    events: &[Event],
) -> Vec<Option<Arrival>> {
    let mut cursor = cursor;
    events
        .iter()
        .map(|event| {
            match event {
                Event::Mouse(mouse::Event::CursorMoved { position })
                | Event::Touch(
                    touch::Event::FingerPressed { position, .. }
                    | touch::Event::FingerMoved { position, .. }
                    | touch::Event::FingerLifted { position, .. }
                    | touch::Event::FingerLost { position, .. },
                ) => cursor = mouse::Cursor::Available(*position),
                Event::Mouse(mouse::Event::CursorLeft) => {
                    cursor = mouse::Cursor::Unavailable;
                }
                _ => {}
            }
            Some(Arrival { cursor, time: None })
        })
        .collect()
}

/// The cursor the widgets get with the event being handled: an inertia
/// cancel's where its touch was ([`Wheel::position`]), any other's where
/// the pointer was as it came in, or the last of its run did
/// ([`Arrival::cursor`]), and `cursor`, the window's, where that was not
/// recorded. The run loop's, public so a test harness dispatches as it
/// does.
pub fn cursor(cursor: mouse::Cursor) -> mouse::Cursor {
    if let Some(position) = current().and_then(|wheel| wheel.position) {
        return mouse::Cursor::Available(position);
    }
    arrival().map_or(cursor, |arrival| arrival.cursor)
}

/// The wheel event an inertia cancel reaches the widgets as: no delta.
pub fn inertia_cancel_event() -> Event {
    no_delta()
}

/// The wheel event a pinch reaches the widgets as: no delta (its zoom is
/// its gesture's [`Wheel::scale`]).
pub fn pinch_event() -> Event {
    no_delta()
}

/// The wheel event the end of a gesture the window's losing its focus
/// ended reaches the widgets as ([`Embedder::focus`]): no delta.
pub fn end_event() -> Event {
    no_delta()
}

fn no_delta() -> Event {
    Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels { x: 0.0, y: 0.0 },
    })
}

/// A pinch on the trackpad, as winit reports it (`WindowEvent::PinchGesture`,
/// made of an `NSEvent` of `NSEventTypeMagnify`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Magnify {
    /// `NSEvent.phase`: `Began`, `Changed`, `Ended` or `Cancelled` (winit
    /// passes on no other).
    pub phase: Phase,
    /// `NSEvent.magnification` (winit's `delta`): how far the fingers moved
    /// apart (positive) or together since the event before, as a part of
    /// the zoom.
    pub magnification: f64,
    /// When it happened (`NSEvent.timestamp`, on this process's clock).
    pub time: Instant,
}

/// Which kind of the pan-zoom gesture an event is (`NSEvent.type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `NSEventTypeScrollWheel`: a two-finger scroll.
    Scroll,
    /// `NSEventTypeMagnify`: a pinch.
    Magnify,
}

/// The embedder's state across scroll and pinch events
/// (`FlutterViewController`'s `_mouseState`, its gesture fields): whether
/// a pan-zoom has started, each kind's phase in it, its pinch so far, and
/// when the momentum last changed.
#[derive(Debug, Clone, Default)]
pub struct Embedder {
    started: bool,
    gesture: u64,
    /// `pan_gesture_phase`: the phase of the gesture's last scroll start or
    /// end.
    pan_phase: Phase,
    /// `scale_gesture_phase`: the same of its last pinch start or end.
    scale_phase: Phase,
    /// `_mouseState.scale`: the gesture's magnifications added up.
    magnification: f64,
    /// `last_scroll_momentum_changed_time`, while set (Flutter's 0 is
    /// none).
    momentum_changed: Option<Instant>,
}

impl Embedder {
    /// `dispatchGestureEvent:` for a scroll AppKit reported as `platform`.
    pub fn dispatch(&mut self, platform: Platform) -> Wheel {
        let pointer = match platform.phase {
            Phase::Began | Phase::MayBegin => {
                // "Ensure scroll inertia cancel event is not sent
                // afterwards", a dropped start too.
                self.momentum_changed = None;
                self.start(Kind::Scroll, platform.phase)
            }
            Phase::Changed => Pointer::PanZoomUpdate,
            Phase::Ended | Phase::Cancelled => {
                self.end(Kind::Scroll, platform.phase)
            }
            Phase::None if platform.momentum_phase == Phase::None => {
                Pointer::Signal
            }
            // "Skip momentum update events, the framework will generate
            // scroll momentum."
            Phase::None | Phase::Stationary => {
                // From its first change on ("touchesBegan: is called
                // unexpectedly while in low power mode within the interval
                // between momentum start and the first momentum change").
                if platform.momentum_phase == Phase::Changed {
                    self.momentum_changed = Some(platform.time);
                }
                Pointer::None
            }
        };
        self.made(platform, pointer)
    }

    /// `dispatchGestureEvent:` for a pinch: a start, an update that adds
    /// its magnification to the gesture's, or an end, by the same rule as a
    /// scroll's; its start leaves the momentum's stamp be.
    pub fn magnify(&mut self, magnify: Magnify) -> Wheel {
        let pointer = match magnify.phase {
            Phase::Began | Phase::MayBegin => {
                self.start(Kind::Magnify, magnify.phase)
            }
            Phase::Changed => {
                // winit warns the magnification may be NaN, which would
                // leave every later scale of the gesture NaN: it adds
                // nothing.
                if magnify.magnification.is_finite() {
                    self.magnification += magnify.magnification;
                }
                Pointer::PanZoomUpdate
            }
            Phase::Ended | Phase::Cancelled => {
                self.end(Kind::Magnify, magnify.phase)
            }
            // A hover to Flutter, no gesture's (winit passes on neither).
            Phase::None | Phase::Stationary => Pointer::None,
        };
        let platform = Platform {
            phase: magnify.phase,
            momentum_phase: Phase::None,
            precise: true,
            delta: Vector::ZERO,
            time: magnify.time,
        };
        self.made(platform, pointer)
    }

    /// `dispatchMouseEvent:phase:` for a `kPanZoomStart` of `kind` in
    /// `phase`: the start, unless one is under way.
    fn start(&mut self, kind: Kind, phase: Phase) -> Pointer {
        *self.phase_of(kind) = phase;
        if self.started {
            // "Already started on a previous gesture type".
            return Pointer::None;
        }
        self.started = true;
        self.gesture += 1;
        Pointer::PanZoomStart
    }

    /// `dispatchMouseEvent:phase:` for a `kPanZoomEnd` of `kind` in
    /// `phase`: the end, if one is under way and the other kind is not
    /// (its phase `Began`, or `Changed`, which no start or end records),
    /// after which the gesture is reset (`GestureReset`).
    fn end(&mut self, kind: Kind, phase: Phase) -> Pointer {
        *self.phase_of(kind) = phase;
        if !self.started {
            // "we have no active gesture to cancel".
            return Pointer::None;
        }
        let active =
            |phase: Phase| matches!(phase, Phase::Began | Phase::Changed);
        if active(self.pan_phase) || active(self.scale_phase) {
            // "Even though this gesture type ended, a different type is
            // still active."
            return Pointer::None;
        }
        self.reset();
        Pointer::PanZoomEnd
    }

    /// `GestureReset`: no gesture under way, no phases, no pinch; the
    /// momentum's stamp is left be.
    fn reset(&mut self) {
        self.started = false;
        self.pan_phase = Phase::None;
        self.scale_phase = Phase::None;
        self.magnification = 0.0;
    }

    /// The window lost its focus at `time`: the end of the gesture under
    /// way, whatever its kinds' phases, after which it is reset (see the
    /// module docs); nothing if none is.
    pub fn unfocused(&mut self, time: Instant) -> Option<Wheel> {
        if !self.started {
            return None;
        }
        self.reset();
        let platform = Platform {
            phase: Phase::Cancelled,
            momentum_phase: Phase::None,
            precise: true,
            delta: Vector::ZERO,
            time,
        };
        Some(self.made(platform, Pointer::PanZoomEnd))
    }

    /// [`Embedder::unfocused`], now, if `event` is the window losing its
    /// focus (`WindowEvent::Focused(false)`).
    pub fn focus(
        &mut self,
        event: &winit::event::WindowEvent,
    ) -> Option<Wheel> {
        match event {
            winit::event::WindowEvent::Focused(false) => {
                self.unfocused(Instant::now())
            }
            _ => None,
        }
    }

    /// The phase kept for `kind`.
    fn phase_of(&mut self, kind: Kind) -> &mut Phase {
        match kind {
            Kind::Scroll => &mut self.pan_phase,
            Kind::Magnify => &mut self.scale_phase,
        }
    }

    /// The gesture of an event AppKit reported as `platform`, which the
    /// embedder made `pointer` of: an update carries the gesture's scale
    /// (`pow(2.0, _mouseState.scale)`).
    fn made(&self, platform: Platform, pointer: Pointer) -> Wheel {
        let scale = if pointer == Pointer::PanZoomUpdate {
            2f64.powf(self.magnification)
        } else {
            1.0
        };
        Wheel {
            platform,
            pointer,
            scale,
            gesture: self.gesture,
            position: None,
        }
    }

    /// `touchesBeganWithEvent:` for a touch on the trackpad at `time`: the
    /// inertia cancel the embedder sent if the momentum last changed less
    /// than [`INERTIA_CANCEL_WINDOW`] before (or after: a touch stamped
    /// earlier counts too), after which none until it changes again. Its
    /// [`Wheel::position`] is none (where the pointer is).
    pub fn touch(&mut self, time: Instant) -> Option<Wheel> {
        let changed = self.momentum_changed?;
        if time.saturating_duration_since(changed) >= INERTIA_CANCEL_WINDOW {
            return None;
        }
        // "Ensure no further scroll inertia cancel event will be sent."
        self.momentum_changed = None;
        Some(Wheel {
            platform: Platform {
                phase: Phase::None,
                momentum_phase: Phase::None,
                precise: true,
                delta: Vector::ZERO,
                time,
            },
            pointer: Pointer::ScrollInertiaCancel,
            scale: 1.0,
            gesture: self.gesture,
            position: None,
        })
    }

    /// [`Embedder::touch`] for `touch`, which AppKit reported to this
    /// embedder's window: the event the widgets get and its gesture, hit
    /// tested where the touch was. `backing_scale` is the window's
    /// (winit's `scale_factor`), `scale_factor` the interface's (iced's
    /// window state's), as a cursor position is converted.
    pub fn touched(
        &mut self,
        touch: &Touch,
        backing_scale: f64,
        scale_factor: f32,
    ) -> Option<(Event, Wheel)> {
        let wheel = self.touch(touch.time)?;
        let position = crate::conversion::cursor_position(
            touch.position.to_physical(backing_scale),
            scale_factor,
        );
        Some((
            inertia_cancel_event(),
            Wheel {
                position: Some(position),
                ..wheel
            },
        ))
    }

    /// The gesture of `event`, if it is a `MouseWheel` whose `NSEvent` is
    /// the one AppKit is dispatching; `backing_scale` is its window's
    /// (`backingScaleFactor`, winit's `scale_factor`), which winit scaled
    /// a precise delta by.
    pub fn wheel(
        &mut self,
        event: &winit::event::WindowEvent,
        backing_scale: f64,
    ) -> Option<Wheel> {
        let winit::event::WindowEvent::MouseWheel { delta, .. } = event else {
            return None;
        };
        platform(delta, backing_scale).map(|platform| self.dispatch(platform))
    }

    /// The gesture of `event`, if it is a `PinchGesture`: its phase and
    /// magnification as winit reported them, its time the `NSEvent`'s
    /// AppKit is dispatching if that is the one winit made it of, else now.
    pub fn pinch(
        &mut self,
        event: &winit::event::WindowEvent,
    ) -> Option<Wheel> {
        use winit::event::TouchPhase;

        let winit::event::WindowEvent::PinchGesture { delta, phase, .. } =
            *event
        else {
            return None;
        };
        let phase = match phase {
            TouchPhase::Started => Phase::Began,
            TouchPhase::Moved => Phase::Changed,
            TouchPhase::Ended => Phase::Ended,
            TouchPhase::Cancelled => Phase::Cancelled,
        };
        Some(self.magnify(Magnify {
            phase,
            magnification: delta,
            time: magnify_time(delta).unwrap_or_else(Instant::now),
        }))
    }
}

/// When the magnify event AppKit is dispatching happened, if winit made
/// `magnification` of it (`-[WinitView magnifyWithEvent:]`).
#[cfg(target_os = "macos")]
fn magnify_time(magnification: f64) -> Option<Instant> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEventType};

    let mtm = MainThreadMarker::new()?;
    let event = NSApplication::sharedApplication(mtm).currentEvent()?;
    // Another event's time is not this one's (a NaN matches none: the
    // pinch is timed now).
    let same = event.r#type() == NSEventType::Magnify
        && event.magnification() == magnification;
    same.then(|| event_time(event.timestamp())).flatten()
}

/// When the magnify event AppKit is dispatching happened: unknown, off
/// macOS.
#[cfg(not(target_os = "macos"))]
fn magnify_time(_magnification: f64) -> Option<Instant> {
    None
}

/// What AppKit says of the scroll event it is dispatching, if winit made
/// `delta` of it (`-[WinitView scrollWheel:]`).
#[cfg(target_os = "macos")]
pub fn platform(
    delta: &winit::event::MouseScrollDelta,
    backing_scale: f64,
) -> Option<Platform> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEventPhase, NSEventType};
    use winit::dpi::LogicalPosition;
    use winit::event::MouseScrollDelta;

    fn phase(phase: NSEventPhase) -> Phase {
        if phase == NSEventPhase::None {
            Phase::None
        } else if phase == NSEventPhase::Began {
            Phase::Began
        } else if phase == NSEventPhase::Changed {
            Phase::Changed
        } else if phase == NSEventPhase::Ended {
            Phase::Ended
        } else if phase == NSEventPhase::Cancelled {
            Phase::Cancelled
        } else if phase == NSEventPhase::MayBegin {
            Phase::MayBegin
        } else {
            Phase::Stationary
        }
    }

    let mtm = MainThreadMarker::new()?;
    let event = NSApplication::sharedApplication(mtm).currentEvent()?;
    if event.r#type() != NSEventType::ScrollWheel {
        return None;
    }
    let precise = event.hasPreciseScrollingDeltas();
    let (x, y) = (event.scrollingDeltaX(), event.scrollingDeltaY());
    // The delta as winit made it of this event: another event's is not
    // this one's.
    let same = match *delta {
        MouseScrollDelta::LineDelta(dx, dy) => {
            !precise && dx == x as f32 && dy == y as f32
        }
        MouseScrollDelta::PixelDelta(position) => {
            precise
                && position
                    == LogicalPosition::new(x, y)
                        .to_physical::<f64>(backing_scale)
        }
    };
    if !same {
        return None;
    }
    Some(Platform {
        phase: phase(event.phase()),
        momentum_phase: phase(event.momentumPhase()),
        precise,
        delta: Vector::new(x as f32, y as f32),
        time: event_time(event.timestamp()).unwrap_or_else(Instant::now),
    })
}

/// What AppKit says of the scroll event it is dispatching: nothing, off
/// macOS.
#[cfg(not(target_os = "macos"))]
pub fn platform(
    _delta: &winit::event::MouseScrollDelta,
    _backing_scale: f64,
) -> Option<Platform> {
    None
}

/// When the mouse button event AppKit is dispatching happened, if winit
/// made `event` of it (`-[WinitView mouseDown:]` and the others): read
/// before a control-click becomes the right button's (`secondary_click`).
#[cfg(target_os = "macos")]
pub fn button_time(event: &winit::event::WindowEvent) -> Option<Instant> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEventType};
    use winit::event::{ElementState, WindowEvent};

    let WindowEvent::MouseInput { state, button, .. } = event else {
        return None;
    };
    let mtm = MainThreadMarker::new()?;
    let current = NSApplication::sharedApplication(mtm).currentEvent()?;
    let kind = current.r#type();
    let went = if kind == NSEventType::LeftMouseDown
        || kind == NSEventType::RightMouseDown
        || kind == NSEventType::OtherMouseDown
    {
        ElementState::Pressed
    } else if kind == NSEventType::LeftMouseUp
        || kind == NSEventType::RightMouseUp
        || kind == NSEventType::OtherMouseUp
    {
        ElementState::Released
    } else {
        return None;
    };
    // Another event's time is not this one's.
    same_button(went, current.buttonNumber(), *state, *button)
        .then(|| event_time(current.timestamp()))
        .flatten()
}

/// When the mouse button event AppKit is dispatching happened: unknown,
/// off macOS.
#[cfg(not(target_os = "macos"))]
pub fn button_time(_event: &winit::event::WindowEvent) -> Option<Instant> {
    None
}

/// Whether an `NSEvent` of a button going `went` (down: `Pressed`), its
/// `buttonNumber` `number`, is one winit makes a `MouseInput` of `state`
/// and `button` of (`mouse_button` in winit's view: 0 the left, 1 the
/// right, 2 the middle, 3 back, 4 forward, any other by its number).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn same_button(
    went: winit::event::ElementState,
    number: isize,
    state: winit::event::ElementState,
    button: winit::event::MouseButton,
) -> bool {
    use winit::event::MouseButton;

    let made = match number {
        0 => MouseButton::Left,
        1 => MouseButton::Right,
        2 => MouseButton::Middle,
        3 => MouseButton::Back,
        4 => MouseButton::Forward,
        n => MouseButton::Other(n as u16),
    };
    went == state && made == button
}

/// An `NSEvent.timestamp` on this process's clock, if it has one
/// ([`time_at`]).
#[cfg(target_os = "macos")]
fn event_time(timestamp: f64) -> Option<Instant> {
    use objc2_foundation::NSProcessInfo;

    let now = Instant::now();
    time_at(
        timestamp,
        NSProcessInfo::processInfo().systemUptime(),
        now,
    )
}

/// When an event of `timestamp` happened, where the system has been up for
/// `uptime` at `now`: both are seconds since it started. None where the
/// event carries no time: one a program made and posted (an automation
/// tool) may say 0. Taken for a time, that was the system's start, so every
/// click it sent came down at one moment, long before what the window
/// showed. One that says it is still to come happens now.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn time_at(timestamp: f64, uptime: f64, now: Instant) -> Option<Instant> {
    (timestamp > 0.0)
        .then(|| Duration::try_from_secs_f64((uptime - timestamp).max(0.0)))?
        .ok()
        .and_then(|ago| now.checked_sub(ago))
}

/// A finger landing on the trackpad, as AppKit reported it to a window's
/// view (`touchesBeganWithEvent:` with a touch in `allTouches`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touch {
    /// The view it went to, by address: a window's, as [`view_of`] gives
    /// it.
    pub view: usize,
    /// When (`NSEvent.timestamp`, on this process's clock).
    pub time: Instant,
    /// Where the pointer was (`locationInWindow`, in the view: points
    /// from its top left, winit's view being flipped).
    pub position: winit::dpi::LogicalPosition<f64>,
}

/// The touches AppKit reported since the last call, in order, on this
/// thread (the main one). The run loop takes them before each event it
/// handles, so a touch comes before what AppKit dispatched after it.
pub fn take_touches() -> Vec<Touch> {
    #[cfg(target_os = "macos")]
    {
        touches::take()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Vec::new()
    }
}

/// The address of `window`'s view (winit's `WinitView`, its content
/// view), which [`Touch::view`] names; none off macOS.
pub fn view_of(window: &winit::window::Window) -> Option<usize> {
    #[cfg(target_os = "macos")]
    {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::AppKit(handle) => {
                Some(handle.ns_view.as_ptr() as usize)
            }
            _ => None,
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        None
    }
}

/// Has `window`'s view report trackpad touches as Flutter's view did
/// (`viewDidLoad`: `setAllowedTouchTypes:NSTouchTypeMaskIndirect`,
/// `setWantsRestingTouches:YES`), and gives its class a
/// `touchesBeganWithEvent:` that records each touch for
/// [`take_touches`], then calls through to the one the class had (its
/// own, or the one it inherited: `NSResponder`'s, which hands the event up
/// the responder chain). Once per class; nothing off macOS. The run loop
/// calls it on each window it makes.
pub fn accept_touches(window: &winit::window::Window) {
    #[cfg(target_os = "macos")]
    touches::accept(window);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

/// The touches' side of AppKit: the view's set-up, the method added to its
/// class, and what it records.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod touches {
    use super::{Instant, Touch, event_time};

    use std::cell::RefCell;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::ptr;

    use objc2::MainThreadMarker;
    use objc2::runtime::{AnyClass, AnyObject, Imp, Method, Sel};
    use objc2::{ffi, sel};
    use objc2_app_kit::{NSEvent, NSTouchTypeMask, NSView};
    use winit::dpi::LogicalPosition;

    /// `touchesBeganWithEvent:`'s implementation, as the runtime calls it.
    type TouchesBegan =
        unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut NSEvent);

    thread_local! {
        /// The touches recorded since they were last taken.
        static TOUCHES: RefCell<Vec<Touch>> =
            const { RefCell::new(Vec::new()) };
        /// The classes given the method, each with the implementation it
        /// had, which the method calls through to.
        static INSTALLED: RefCell<Vec<(&'static AnyClass, Option<Imp>)>> =
            const { RefCell::new(Vec::new()) };
    }

    pub(super) fn take() -> Vec<Touch> {
        TOUCHES.with(|touches| std::mem::take(&mut *touches.borrow_mut()))
    }

    pub(super) fn accept(window: &winit::window::Window) {
        let Some(view) = super::view_of(window) else {
            return;
        };
        if MainThreadMarker::new().is_none() {
            return;
        }
        // SAFETY: winit's AppKit handle is its window's view, which lives
        // as long as the window; this is the main thread.
        let view: &NSView = unsafe { &*(view as *const NSView) };
        view.setAllowedTouchTypes(NSTouchTypeMask::Indirect);
        view.setWantsRestingTouches(true);
        install(view.class());
    }

    /// Gives `class` the method, unless it has it already, its own or
    /// inherited (calling through to itself, it would never end).
    fn install(class: &'static AnyClass) {
        let selector = sel!(touchesBeganWithEvent:);
        // `void (id self, SEL _cmd, NSEvent *event)`.
        let types = c"v@:@";
        // SAFETY: the runtime calls an `Imp` with the arguments its types
        // say, which `touches_began` takes.
        let ours =
            unsafe { std::mem::transmute::<TouchesBegan, Imp>(touches_began) };
        let current =
            class.instance_method(selector).map(Method::implementation);
        if current.is_some_and(|current| ptr::fn_addr_eq(current, ours)) {
            return;
        }
        let target = ptr::from_ref(class).cast_mut();
        // SAFETY: a registered class, changed on the main thread; the
        // types are the method's.
        let added = unsafe {
            ffi::class_addMethod(target, selector, ours, types.as_ptr())
        };
        let previous = if added.as_bool() {
            // The one it inherited.
            current
        } else {
            // Its own: replaced, and called through.
            // SAFETY: as above.
            unsafe {
                ffi::class_replaceMethod(target, selector, ours, types.as_ptr())
            }
        };
        INSTALLED
            .with(|installed| installed.borrow_mut().push((class, previous)));
    }

    /// What the method had before on `class`, or the nearest class above it
    /// that was given it.
    fn previous(mut class: &'static AnyClass) -> Option<Imp> {
        loop {
            let found = INSTALLED.with(|installed| {
                installed
                    .borrow()
                    .iter()
                    .find(|(c, _)| ptr::eq(*c, class))
                    .map(|(_, previous)| *previous)
            });
            if let Some(previous) = found {
                return previous;
            }
            class = class.superclass()?;
        }
    }

    /// `touchesBeganWithEvent:` on a view of a class given it.
    unsafe extern "C-unwind" fn touches_began(
        this: *mut AnyObject,
        cmd: Sel,
        event: *mut NSEvent,
    ) {
        // SAFETY: AppKit sends it, on the main thread, to a view, with the
        // event that has its touches.
        let (view, touch_event) =
            unsafe { (this.cast::<NSView>().as_ref(), event.as_ref()) };
        let Some(view) = view else {
            return;
        };
        if let Some(touch_event) = touch_event {
            // Nothing of the recording may unwind into AppKit.
            let _ =
                catch_unwind(AssertUnwindSafe(|| record(view, touch_event)));
        }
        if let Some(previous) = previous(view.class()) {
            // SAFETY: the implementation the class had for this selector,
            // called as the runtime would have.
            unsafe {
                let previous =
                    std::mem::transmute::<Imp, TouchesBegan>(previous);
                previous(this, cmd, event);
            }
        }
    }

    /// Records the touch `event` reports to `view`, if it has one
    /// (`event.allTouches.anyObject`: the embedder sent nothing without).
    fn record(view: &NSView, event: &NSEvent) {
        if event.allTouches().anyObject().is_none() {
            return;
        }
        let at = view.convertPoint_fromView(event.locationInWindow(), None);
        let touch = Touch {
            view: ptr::from_ref(view) as usize,
            time: event_time(event.timestamp()).unwrap_or_else(Instant::now),
            position: LogicalPosition::new(at.x, at.y),
        };
        TOUCHES.with(|touches| touches.borrow_mut().push(touch));
    }
}

/// Hands `events` to `update` in order, each wheel event in a call of its
/// own with its gesture (the next of `wheels`, one per wheel event) as
/// [`current`], each button or touch event ([`is_arrival`]) in a call of
/// its own, and the events between them a run at a time (a key that
/// answers, [`answers`], alone too); each call with the last arrival
/// recorded of its events (of `arrivals`, one per event, none for those
/// past their end) as [`arrival`]. Merges what the calls return as one call
/// over them all would have: any outdated, else the last cursor, the
/// soonest redraw, the first input method enabled, any layout change. What
/// a call leaves of its events ([`update_pass`]) goes in with the next.
/// Public so a test harness hands its events in as the run loop does.
pub fn update_each(
    events: &[Event],
    wheels: &[Option<Wheel>],
    arrivals: &[Option<Arrival>],
    mut update: impl FnMut(&[Event]) -> (user_interface::State, Vec<event::Status>),
) -> (user_interface::State, Vec<event::Status>) {
    hand_over(events, wheels, arrivals, false, |events| {
        let (state, statuses) = update(events);
        (state, statuses, false)
    })
}

/// [`update_each`] as far as the interface can take `events` before it is
/// built again, which it is only once the pass is over. The run loop holds
/// the rest back for its next pass ([`hold_back`]), after the frame that
/// draws the change; as many statuses as it handled events, one at least.
///
/// It stops at what comes after a click, a Return or an Escape that the
/// interface answered: one that `update` says (the last it returns)
/// published a message, or left the interface outdated. What that sets off
/// changes what a press comes down on and what a key goes to: a slow
/// frame's batch held a double click whole, and both its clicks went to the
/// one toggle, which switched and switched back, or to the one dialog, the
/// second answering the dialog under it, as a click did after the Escape
/// that closed the one over it. So the next press waits, and the next key
/// press or input method's text (typed after a click on Rename…, it went to
/// the page and not to the prompt). After any other key that was answered,
/// or a repeat of Return, only a press does:
/// what is typed goes on in one update, its field keeping up by itself,
/// where a slow machine would have fallen a frame behind with each letter.
///
/// And it stops at the first event of a call's that has no status. iced's
/// interface leaves off where an overlay closes part way through a call,
/// and says nothing of the rest, which nobody got: the presses after them
/// were handed in, and counted as those (a click after the Escape that
/// closed a menu was handled twice, a mute muted and unmuted).
pub fn update_pass(
    events: &[Event],
    wheels: &[Option<Wheel>],
    arrivals: &[Option<Arrival>],
    update: impl FnMut(
        &[Event],
    ) -> (user_interface::State, Vec<event::Status>, bool),
) -> (user_interface::State, Vec<event::Status>) {
    hand_over(events, wheels, arrivals, true, update)
}

/// [`update_pass`], or, not to stop (`stops`), [`update_each`].
fn hand_over(
    events: &[Event],
    wheels: &[Option<Wheel>],
    arrivals: &[Option<Arrival>],
    stops: bool,
    mut update: impl FnMut(
        &[Event],
    ) -> (user_interface::State, Vec<event::Status>, bool),
) -> (user_interface::State, Vec<event::Status>) {
    if events.is_empty() {
        let (state, statuses, _) = update(events);
        return (state, statuses);
    }
    let alone =
        |event: &Event| is_wheel(event) || is_arrival(event) || answers(event);
    let mut wheels = wheels.iter().copied();
    let mut merged: Option<user_interface::State> = None;
    let mut statuses = Vec::with_capacity(events.len());
    let (mut presses_wait, mut keys_wait) = (false, false);
    while statuses.len() < events.len() {
        let start = statuses.len();
        let waits = |event: &Event| {
            presses_wait && is_press(event) || keys_wait && is_typing(event)
        };
        if waits(&events[start]) {
            break;
        }
        let end = if alone(&events[start]) {
            start + 1
        } else {
            events[start..]
                .iter()
                .position(|event| alone(event) || waits(event))
                .map_or(events.len(), |run| start + run)
        };
        let run = &events[start..end];
        let wheel = if is_wheel(&run[0]) {
            wheels.next().flatten()
        } else {
            None
        };
        let arrival = arrivals
            .get(start..end.min(arrivals.len()))
            .and_then(|run| run.iter().rev().find_map(|arrival| *arrival));
        let (state, mut handled, answered) =
            with(wheel, || arriving(arrival, || update(run)));
        if answered {
            let clicked = is_arrival(&run[0]) || answers(&run[0]);
            keys_wait |= clicked;
            presses_wait |= clicked || run.iter().any(is_typing);
        }
        // One at least, or a call that took none would be made for good.
        handled
            .resize(handled.len().clamp(1, run.len()), event::Status::Ignored);
        let left = handled.len() < run.len();
        statuses.extend(handled);
        merged = Some(match merged {
            None => state,
            Some(before) => merge(before, state),
        });
        if left && stops {
            break;
        }
    }
    (merged.unwrap_or(user_interface::State::Outdated), statuses)
}

/// Takes from a window's `events`, their `wheels` (one per wheel event) and
/// `arrivals` (one per event) those past the first `handled`
/// ([`update_pass`]), for the next pass.
pub fn hold_back(
    events: &mut Vec<Event>,
    wheels: &mut Vec<Option<Wheel>>,
    arrivals: &mut Vec<Option<Arrival>>,
    handled: usize,
) -> (Vec<Event>, Vec<Option<Wheel>>, Vec<Option<Arrival>>) {
    let held = events.split_off(handled.min(events.len()));
    let scrolled = events.iter().filter(|event| is_wheel(event)).count();
    (
        held,
        wheels.split_off(scrolled.min(wheels.len())),
        arrivals.split_off(handled.min(arrivals.len())),
    )
}

/// Two updates' states as one: see [`update_each`].
fn merge(
    before: user_interface::State,
    after: user_interface::State,
) -> user_interface::State {
    use user_interface::State;

    match (before, after) {
        (
            State::Updated {
                redraw_request: earlier_redraw,
                input_method: mut earlier_input,
                has_layout_changed: earlier_layout,
                ..
            },
            State::Updated {
                mouse_interaction,
                redraw_request,
                input_method,
                has_layout_changed,
            },
        ) => {
            earlier_input.merge(&input_method);
            State::Updated {
                mouse_interaction,
                redraw_request: earlier_redraw.min(redraw_request),
                input_method: earlier_input,
                has_layout_changed: earlier_layout || has_layout_changed,
            }
        }
        _ => State::Outdated,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Arrival, Duration, Embedder, Instant, Magnify, Phase, Platform,
        Pointer, Vector, Wheel, arrival, arrivals, current, cursor, end_event,
        hold_back, pinch_event, same_button, time_at, update_each, update_pass,
    };
    use crate::core::{Event, Point, input_method, keyboard, mouse, touch};
    use crate::runtime::user_interface;

    const MS: Duration = Duration::from_millis(1);

    /// A two-finger scroll of `dy` points in `phase` at `time`.
    fn scroll(
        embedder: &mut Embedder,
        phase: Phase,
        dy: f32,
        time: Instant,
    ) -> Wheel {
        embedder.dispatch(Platform {
            phase,
            momentum_phase: Phase::None,
            precise: true,
            delta: Vector::new(0.0, dy),
            time,
        })
    }

    /// A pinch by `magnification` in `phase` at `time`.
    fn pinch(
        embedder: &mut Embedder,
        phase: Phase,
        magnification: f64,
        time: Instant,
    ) -> Wheel {
        embedder.magnify(Magnify {
            phase,
            magnification,
            time,
        })
    }

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-12
    }

    #[test]
    fn a_pinch_is_a_pan_zoom_its_updates_scaled_by_its_magnifications() {
        let t = Instant::now();
        let mut embedder = Embedder::default();
        let began = pinch(&mut embedder, Phase::Began, 0.0, t);
        assert_eq!(began.pointer, Pointer::PanZoomStart);
        assert_eq!((began.gesture, began.scale), (1, 1.0));
        assert_eq!(began.platform.time, t);
        // The zoom since the start: 2 to the power of the magnifications
        // so far, the pan none.
        let opened = pinch(&mut embedder, Phase::Changed, 0.5, t + MS);
        assert_eq!(opened.pointer, Pointer::PanZoomUpdate);
        assert!(near(opened.scale, 2f64.sqrt()), "{}", opened.scale);
        assert_eq!(opened.platform.delta, Vector::ZERO);
        assert_eq!(opened.platform.time, t + MS);
        let wider = pinch(&mut embedder, Phase::Changed, 0.5, t + 2 * MS);
        assert!(near(wider.scale, 2.0), "{}", wider.scale);
        let closed = pinch(&mut embedder, Phase::Changed, -1.5, t + 3 * MS);
        assert!(near(closed.scale, 0.5f64.sqrt()), "{}", closed.scale);
        let ended = pinch(&mut embedder, Phase::Ended, 0.0, t + 4 * MS);
        assert_eq!(ended.pointer, Pointer::PanZoomEnd);
        assert_eq!((ended.gesture, ended.scale), (1, 1.0));
        // The next pinch is a gesture of its own, zoomed from 1 again; a
        // cancel ends it as an end does.
        let again = pinch(&mut embedder, Phase::Began, 0.0, t + 5 * MS);
        assert_eq!((again.pointer, again.gesture), (Pointer::PanZoomStart, 2));
        let opened = pinch(&mut embedder, Phase::Changed, 1.0, t + 6 * MS);
        assert!(near(opened.scale, 2.0), "{}", opened.scale);
        let cancelled = pinch(&mut embedder, Phase::Cancelled, 0.0, t + 7 * MS);
        assert_eq!(cancelled.pointer, Pointer::PanZoomEnd);
        // An end with none under way: dropped.
        let late = pinch(&mut embedder, Phase::Ended, 0.0, t + 8 * MS);
        assert_eq!((late.pointer, late.gesture), (Pointer::None, 2));
    }

    #[test]
    fn a_pinch_inside_a_scroll_is_one_gesture_ended_by_the_last_to_end() {
        let t = Instant::now();
        let mut embedder = Embedder::default();
        let start = scroll(&mut embedder, Phase::Began, 0.0, t);
        assert_eq!((start.pointer, start.gesture), (Pointer::PanZoomStart, 1));
        let swiped = scroll(&mut embedder, Phase::Changed, 4.0, t);
        assert_eq!(swiped.pointer, Pointer::PanZoomUpdate);
        assert_eq!(
            (swiped.platform.delta, swiped.scale),
            (Vector::new(0.0, 4.0), 1.0)
        );
        // The pinch's start: one is under way.
        let pinched = pinch(&mut embedder, Phase::Began, 0.0, t);
        assert_eq!((pinched.pointer, pinched.gesture), (Pointer::None, 1));
        let opened = pinch(&mut embedder, Phase::Changed, 1.0, t);
        assert_eq!(opened.pointer, Pointer::PanZoomUpdate);
        assert_eq!(
            (opened.platform.delta, opened.scale, opened.gesture),
            (Vector::ZERO, 2.0, 1)
        );
        // The scroll's next update carries the zoom as it is.
        let swiped = scroll(&mut embedder, Phase::Changed, 2.0, t);
        assert_eq!(
            (swiped.platform.delta, swiped.scale),
            (Vector::new(0.0, 2.0), 2.0)
        );
        // The pinch ends while the scroll goes on: no end yet.
        let lifted = pinch(&mut embedder, Phase::Ended, 0.0, t);
        assert_eq!(lifted.pointer, Pointer::None);
        let swiped = scroll(&mut embedder, Phase::Changed, 1.0, t);
        assert_eq!(
            (swiped.pointer, swiped.scale),
            (Pointer::PanZoomUpdate, 2.0)
        );
        let ended = scroll(&mut embedder, Phase::Ended, 0.0, t);
        assert_eq!((ended.pointer, ended.gesture), (Pointer::PanZoomEnd, 1));
        // Reset: the next gesture's updates start from no zoom.
        let start = scroll(&mut embedder, Phase::Began, 0.0, t);
        assert_eq!((start.pointer, start.gesture), (Pointer::PanZoomStart, 2));
        assert_eq!(scroll(&mut embedder, Phase::Changed, 1.0, t).scale, 1.0);
    }

    #[test]
    fn a_scroll_inside_a_pinch_waits_for_the_pinch_to_end() {
        let t = Instant::now();
        let mut embedder = Embedder::default();
        let start = pinch(&mut embedder, Phase::Began, 0.0, t);
        assert_eq!(start.pointer, Pointer::PanZoomStart);
        let swipe = scroll(&mut embedder, Phase::Began, 0.0, t);
        assert_eq!(swipe.pointer, Pointer::None);
        let lifted = scroll(&mut embedder, Phase::Ended, 0.0, t);
        assert_eq!(lifted.pointer, Pointer::None);
        let opened = pinch(&mut embedder, Phase::Changed, 0.25, t);
        assert!(near(opened.scale, 2f64.powf(0.25)), "{}", opened.scale);
        let ended = pinch(&mut embedder, Phase::Ended, 0.0, t);
        assert_eq!(ended.pointer, Pointer::PanZoomEnd);
    }

    // `MayBegin` (fingers resting, not yet moving) starts a gesture but is
    // no kind under way, so a pinch's end inside it ends the gesture.
    #[test]
    fn a_scroll_that_may_only_begin_does_not_hold_a_pinchs_end() {
        let t = Instant::now();
        let mut embedder = Embedder::default();
        let start = scroll(&mut embedder, Phase::MayBegin, 0.0, t);
        assert_eq!(start.pointer, Pointer::PanZoomStart);
        let pinched = pinch(&mut embedder, Phase::Began, 0.0, t);
        assert_eq!(pinched.pointer, Pointer::None);
        let _ = pinch(&mut embedder, Phase::Changed, 0.5, t);
        let ended = pinch(&mut embedder, Phase::Ended, 0.0, t);
        assert_eq!((ended.pointer, ended.gesture), (Pointer::PanZoomEnd, 1));
        let next = scroll(&mut embedder, Phase::Began, 0.0, t);
        assert_eq!((next.pointer, next.gesture), (Pointer::PanZoomStart, 2));
    }

    // Only a scroll's start cleared the momentum's stamp: a touch after a
    // pinch starts still cancels the momentum.
    #[test]
    fn a_pinchs_start_leaves_the_chance_to_cancel_the_momentum() {
        let t = Instant::now();
        let mut embedder = Embedder::default();
        let _ = embedder.dispatch(Platform {
            phase: Phase::None,
            momentum_phase: Phase::Changed,
            precise: true,
            delta: Vector::new(0.0, -3.0),
            time: t,
        });
        let _ = pinch(&mut embedder, Phase::Began, 0.0, t + 5 * MS);
        let cancel = embedder.touch(t + 10 * MS).expect("a cancel");
        assert_eq!(cancel.pointer, Pointer::ScrollInertiaCancel);
        assert_eq!(cancel.scale, 1.0);
    }

    #[test]
    fn a_nan_magnification_zooms_by_nothing() {
        let t = Instant::now();
        let mut embedder = Embedder::default();
        let _ = pinch(&mut embedder, Phase::Began, 0.0, t);
        let _ = pinch(&mut embedder, Phase::Changed, 1.0, t);
        let nan = pinch(&mut embedder, Phase::Changed, f64::NAN, t);
        assert_eq!((nan.pointer, nan.scale), (Pointer::PanZoomUpdate, 2.0));
        assert_eq!(pinch(&mut embedder, Phase::Changed, 1.0, t).scale, 4.0);
    }

    // A pinch whose end never came (the window resigning key mid-pinch, a
    // prompt taking the focus) held every later scroll inside it: each
    // scroll's start dropped as one already under way, its end held while
    // the pinch was still `Began`. The window's losing its focus ends it.
    #[test]
    fn a_pinch_with_no_end_is_ended_when_the_window_loses_its_focus() {
        let t = Instant::now();
        let mut embedder = Embedder::default();
        let start = pinch(&mut embedder, Phase::Began, 0.0, t);
        assert_eq!((start.pointer, start.gesture), (Pointer::PanZoomStart, 1));
        let _ = pinch(&mut embedder, Phase::Changed, 0.5, t + MS);
        // Left so, a scroll is the stale gesture's.
        let mut stuck = embedder.clone();
        let swipe = scroll(&mut stuck, Phase::Began, 0.0, t + 2 * MS);
        assert_eq!((swipe.pointer, swipe.gesture), (Pointer::None, 1));
        let lifted = scroll(&mut stuck, Phase::Ended, 0.0, t + 3 * MS);
        assert_eq!(lifted.pointer, Pointer::None);
        // The focus lost: the gesture's end, once.
        let end = embedder.unfocused(t + 2 * MS).expect("the end");
        assert_eq!(
            (end.pointer, end.gesture, end.scale),
            (Pointer::PanZoomEnd, 1, 1.0)
        );
        assert_eq!(
            (end.platform.delta, end.platform.time),
            (Vector::ZERO, t + 2 * MS)
        );
        assert_eq!(embedder.unfocused(t + 3 * MS), None, "none under way");
        // The next scroll starts a gesture of its own, from no zoom, and
        // its own end ends it.
        let start = scroll(&mut embedder, Phase::Began, 0.0, t + 4 * MS);
        assert_eq!((start.pointer, start.gesture), (Pointer::PanZoomStart, 2));
        let swiped = scroll(&mut embedder, Phase::Changed, 3.0, t + 5 * MS);
        assert_eq!(
            (swiped.pointer, swiped.scale),
            (Pointer::PanZoomUpdate, 1.0)
        );
        let ended = scroll(&mut embedder, Phase::Ended, 0.0, t + 6 * MS);
        assert_eq!((ended.pointer, ended.gesture), (Pointer::PanZoomEnd, 2));
        // The pinch's end, should it come late: dropped.
        let late = pinch(&mut embedder, Phase::Ended, 0.0, t + 7 * MS);
        assert_eq!(late.pointer, Pointer::None);
    }

    // The run loop's reading of winit's focus: only its loss ends the
    // gesture, which reaches the widgets as a wheel event of no delta.
    #[test]
    fn the_run_loop_ends_the_gesture_at_winits_focus_loss() {
        use winit::event::WindowEvent;

        let mut embedder = Embedder::default();
        let lost = WindowEvent::Focused(false);
        assert_eq!(embedder.focus(&lost), None, "none under way");
        let _ = scroll(&mut embedder, Phase::Began, 0.0, Instant::now());
        assert_eq!(embedder.focus(&WindowEvent::Focused(true)), None);
        let end = embedder.focus(&lost).expect("the end");
        assert_eq!((end.pointer, end.gesture), (Pointer::PanZoomEnd, 1));
        assert_eq!(end_event(), pinch_event());
    }

    // The run loop's reading of winit's pinch: its phases as AppKit's, its
    // magnification, timed now where there is no `NSEvent` to read (off
    // macOS); it reaches the widgets as a wheel event of no delta.
    #[test]
    fn the_run_loop_reads_winits_pinch() {
        use winit::event::{DeviceId, TouchPhase, WindowEvent};

        let event = |phase, delta| WindowEvent::PinchGesture {
            device_id: DeviceId::dummy(),
            delta,
            phase,
        };
        let read = |embedder: &mut Embedder, phase, delta| {
            embedder.pinch(&event(phase, delta)).expect("a pinch")
        };
        let mut embedder = Embedder::default();
        let before = Instant::now();
        let start = read(&mut embedder, TouchPhase::Started, 0.0);
        assert_eq!(
            (start.pointer, start.platform.phase),
            (Pointer::PanZoomStart, Phase::Began)
        );
        assert!(start.platform.time >= before);
        let moved = read(&mut embedder, TouchPhase::Moved, 0.5);
        assert_eq!(
            (moved.pointer, moved.platform.phase),
            (Pointer::PanZoomUpdate, Phase::Changed)
        );
        assert!(near(moved.scale, 2f64.sqrt()), "{}", moved.scale);
        assert_eq!(moved.position, None, "at the cursor");
        let cancelled = read(&mut embedder, TouchPhase::Cancelled, 0.0);
        assert_eq!(
            (cancelled.pointer, cancelled.platform.phase),
            (Pointer::PanZoomEnd, Phase::Cancelled)
        );
        let _ = read(&mut embedder, TouchPhase::Started, 0.0);
        let ended = read(&mut embedder, TouchPhase::Ended, 0.0);
        assert_eq!(
            (ended.pointer, ended.platform.phase),
            (Pointer::PanZoomEnd, Phase::Ended)
        );
        let other = WindowEvent::CursorLeft {
            device_id: DeviceId::dummy(),
        };
        assert_eq!(embedder.pinch(&other), None);
        assert_eq!(
            pinch_event(),
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y: 0.0 },
            })
        );
    }
    /// What `update_each` handed each call: its events, the cursor it
    /// would give the widgets (`cursor`, the window's at `end`), the
    /// arrival and the wheel.
    type Call = (Vec<Event>, mouse::Cursor, Option<Arrival>, Option<Wheel>);

    fn calls(
        events: &[Event],
        wheels: &[Option<Wheel>],
        arrivals: &[Option<Arrival>],
        end: mouse::Cursor,
    ) -> Vec<Call> {
        calls_taking(events, wheels, arrivals, end, |run| run.len())
    }

    /// [`calls`] to an interface that takes `takes` of a call's events, as
    /// iced's does where an overlay closes part way through.
    fn calls_taking(
        events: &[Event],
        wheels: &[Option<Wheel>],
        arrivals: &[Option<Arrival>],
        end: mouse::Cursor,
        takes: impl Fn(&[Event]) -> usize,
    ) -> Vec<Call> {
        let mut calls = Vec::new();
        let (state, statuses) = update_each(events, wheels, arrivals, |run| {
            calls.push((run.to_vec(), cursor(end), arrival(), current()));
            (updated(), ignored(takes(run)))
        });
        assert!(matches!(state, user_interface::State::Updated { .. }));
        assert_eq!(statuses.len(), events.len(), "a status for each");
        calls
    }

    fn updated() -> user_interface::State {
        user_interface::State::Updated {
            mouse_interaction: mouse::Interaction::None,
            redraw_request: crate::core::window::RedrawRequest::Wait,
            input_method: crate::core::InputMethod::Disabled,
            has_layout_changed: false,
        }
    }

    fn ignored(n: usize) -> Vec<crate::core::event::Status> {
        vec![crate::core::event::Status::Ignored; n]
    }

    /// The events each call of each pass over `events` got, one pass after
    /// another until none is left ([`update_pass`], [`hold_back`]): an
    /// interface that answers those `answers` says, and takes `takes` of
    /// each call's.
    fn passes(
        events: &[Event],
        answers: impl Fn(&Event) -> bool,
        takes: impl Fn(&[Event]) -> usize,
    ) -> Vec<Vec<Vec<Event>>> {
        let mut events = events.to_vec();
        let mut wheels = vec![];
        let mut recorded = arrivals(at(0.0), &events);
        let mut passes = Vec::new();
        while !events.is_empty() {
            let mut calls = Vec::new();
            let (_, statuses) =
                update_pass(&events, &wheels, &recorded, |run| {
                    let taken = takes(run);
                    calls.push(run[..taken].to_vec());
                    let answered = run[..taken].iter().any(&answers);
                    (updated(), ignored(taken), answered)
                });
            assert!(!statuses.is_empty(), "each pass handles one at least");
            passes.push(calls);
            (events, wheels, recorded) = hold_back(
                &mut events,
                &mut wheels,
                &mut recorded,
                statuses.len(),
            );
        }
        passes
    }

    fn key(key: keyboard::Key) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers: keyboard::Modifiers::empty(),
            text: None,
            repeat: false,
        })
    }

    fn named(name: keyboard::key::Named) -> Event {
        key(keyboard::Key::Named(name))
    }

    fn letter(c: &str) -> Event {
        key(keyboard::Key::Character(c.into()))
    }

    fn moved(x: f32) -> Event {
        Event::Mouse(mouse::Event::CursorMoved {
            position: Point::new(x, 0.0),
        })
    }

    fn at(x: f32) -> mouse::Cursor {
        mouse::Cursor::Available(Point::new(x, 0.0))
    }

    const PRESS: Event =
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    const RELEASE: Event =
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));

    // A slow frame's batch: a double click's second press, its release,
    // and the hand moving on 20 px. Handed in at once, the press was judged
    // where the pointer ended up.
    #[test]
    fn a_press_in_a_batch_is_handed_in_where_it_came_down() {
        let t = Instant::now();
        let events = [moved(10.0), PRESS, RELEASE, moved(30.0)];
        let mut recorded = arrivals(at(0.0), &events);
        for (n, time) in [(1, t), (2, t + 80 * MS)] {
            recorded[n] = Some(Arrival {
                cursor: at(10.0),
                time: Some(time),
            });
        }
        let calls = calls(&events, &[], &recorded, at(30.0));
        let seen: Vec<_> = calls
            .iter()
            .map(|(run, cursor, arrival, _)| (run.clone(), *cursor, *arrival))
            .collect();
        assert_eq!(
            seen,
            [
                (vec![moved(10.0)], at(10.0), recorded[0]),
                (vec![PRESS], at(10.0), recorded[1]),
                (vec![RELEASE], at(10.0), recorded[2]),
                (vec![moved(30.0)], at(30.0), recorded[3]),
            ]
        );
        assert_eq!(super::arrival(), None, "none after");
    }

    // The moves before a button's or a wheel's event leave the pointer
    // where they went, not where a later move took it: a drag's move handed
    // in where the hand went after its release dragged on to there, and a
    // wheel's event scrolled what the hand moved to after it.
    #[test]
    fn each_run_of_moves_leaves_the_pointer_where_its_last_went() {
        let key = Event::Keyboard(keyboard::Event::ModifiersChanged(
            keyboard::Modifiers::SHIFT,
        ));
        let events = [
            scroll_event(),
            moved(10.0),
            moved(20.0),
            key.clone(),
            PRESS,
            moved(40.0),
            RELEASE,
            Event::Mouse(mouse::Event::CursorLeft),
            scroll_event(),
            moved(90.0),
        ];
        let recorded = arrivals(at(3.0), &events);
        let calls = calls(&events, &[None, None], &recorded, at(90.0));
        let cursors: Vec<_> = calls
            .iter()
            .map(|(run, cursor, ..)| (run.len(), *cursor))
            .collect();
        assert_eq!(
            cursors,
            [
                (1, at(3.0)),
                (3, at(20.0)),
                (1, at(20.0)),
                (1, at(40.0)),
                (1, at(40.0)),
                (1, mouse::Cursor::Unavailable),
                (1, mouse::Cursor::Unavailable),
                (1, at(90.0)),
            ]
        );
    }

    // A double click whole in one batch: its second press waits until what
    // the first set off is built, with all that came after it. A click that
    // set nothing off holds nothing back, nor does what is no click, nor
    // the release of the press that did.
    #[test]
    fn a_press_after_a_click_that_set_something_off_waits_for_the_next_pass() {
        let events =
            [PRESS, RELEASE, moved(4.0), PRESS, scroll_event(), RELEASE];
        let handled = |events: &[Event], answers: &dyn Fn(&Event) -> bool| {
            let recorded = arrivals(at(0.0), events);
            let (_, statuses) =
                update_pass(events, &[None], &recorded, |run| {
                    (
                        user_interface::State::Outdated,
                        ignored(run.len()),
                        run.iter().any(answers),
                    )
                });
            statuses.len()
        };
        assert_eq!(handled(&events, &|event| *event == RELEASE), 3);
        assert_eq!(handled(&events, &|event| *event == PRESS), 3);
        assert_eq!(handled(&events, &|_| false), 6);
        assert_eq!(handled(&events, &|event| *event == moved(4.0)), 6);
        // Each pass handles one press at least.
        assert_eq!(handled(&events[3..], &|_| true), 3);

        let mut queued = events.to_vec();
        let mut wheels = vec![None];
        let mut recorded = arrivals(at(0.0), &events);
        let last = recorded[3..].to_vec();
        let held = hold_back(&mut queued, &mut wheels, &mut recorded, 3);
        assert_eq!(queued, events[..3]);
        assert_eq!((wheels.len(), recorded.len()), (0, 3));
        assert_eq!(held.0, events[3..]);
        assert_eq!((held.1.len(), held.2), (1, last));
    }

    // A menu open, Escape and then a click on what it covered, all in one
    // batch: the Escape closed the menu, and the interface left off there.
    // The click was handed in, then counted as the events left, and handed
    // in again at the next pass: a mute muted and unmuted. The events it
    // left had reached nobody.
    #[test]
    fn a_click_after_a_call_left_off_part_way_is_handed_in_once() {
        let events = [
            letter("a"),
            moved(4.0),
            moved(5.0),
            PRESS,
            RELEASE,
            moved(6.0),
        ];
        // It leaves off at the first of a call's events.
        let one = |run: &[Event]| run.len().min(1);
        assert_eq!(
            passes(&events, |_| false, one),
            [
                vec![vec![letter("a")]],
                vec![vec![moved(4.0)]],
                vec![
                    vec![moved(5.0)],
                    vec![PRESS],
                    vec![RELEASE],
                    vec![moved(6.0)]
                ],
            ]
        );
        // Handed in all at once, what a call left goes in with the next.
        let calls = calls_taking(
            &events,
            &[],
            &arrivals(at(0.0), &events),
            at(6.0),
            one,
        );
        let runs: Vec<_> = calls
            .iter()
            .map(|(run, cursor, ..)| (run.len(), *cursor))
            .collect();
        assert_eq!(
            runs,
            [
                (3, at(5.0)),
                (2, at(5.0)),
                (1, at(5.0)),
                (1, at(5.0)),
                (1, at(5.0)),
                (1, at(6.0)),
            ]
        );
    }

    // An interface that took none of a call's events would have been handed
    // them for good.
    #[test]
    fn a_call_that_takes_no_event_ends_all_the_same() {
        let events = [moved(4.0), moved(5.0), PRESS];
        assert_eq!(passes(&events, |_| false, |_| 0).len(), 2);
        let calls = calls_taking(&events, &[], &[], at(5.0), |_| 0);
        assert_eq!(calls.len(), 3);
    }

    // Escape closed one dialog and a click behind it, in one batch, went to
    // that dialog all the same, and answered the one under it; a letter
    // after a click on Rename… went to the page and not to the prompt. What
    // is typed on goes in in one call: held back a letter at a time, a slow
    // machine fell a frame behind with each.
    #[test]
    fn what_comes_after_an_answer_waits_for_what_it_brings() {
        use keyboard::key::Named::{Enter, Escape};
        let all = |run: &[Event]| run.len();
        for answer in [named(Escape), named(Enter), RELEASE] {
            for next in [PRESS, letter("a"), named(Enter)] {
                let events =
                    [answer.clone(), moved(4.0), next.clone(), moved(5.0)];
                let answered = passes(&events, |e| *e == answer, all);
                assert_eq!(answered.len(), 2, "{answer:?} {next:?}");
                assert_eq!(answered[1][0][0], next);
                assert_eq!(passes(&events, |_| false, all).len(), 1);
            }
        }
        // An input method's text is typed too.
        let text = [
            input_method::Event::Preedit("か".into(), None),
            input_method::Event::Commit("か".into()),
        ];
        for text in text.map(Event::InputMethod) {
            let events = [RELEASE, moved(4.0), text.clone(), moved(5.0)];
            let answered = passes(&events, |e| *e == RELEASE, all);
            assert_eq!(answered[1..], [vec![vec![text, moved(5.0)]]]);
        }
        let typed = [letter("a"), letter("b"), letter("c"), PRESS];
        assert_eq!(
            passes(&typed, |_| true, all),
            [vec![typed[..3].to_vec()], vec![vec![PRESS]]]
        );
    }

    // Held in a text editor, Return makes a line with each repeat: each
    // held the next back until a frame was drawn, and on a slow machine
    // they went on for seconds after it was let go.
    #[test]
    fn a_held_return_is_handed_in_in_one_update() {
        use keyboard::key::Named::Enter;
        let mut held = named(Enter);
        if let Event::Keyboard(keyboard::Event::KeyPressed { repeat, .. }) =
            &mut held
        {
            *repeat = true;
        }
        let events = [named(Enter), held.clone(), held.clone(), held.clone()];
        assert_eq!(
            passes(&events, |_| true, |run| run.len()),
            [vec![vec![named(Enter)]], vec![vec![held; 3]]]
        );
    }

    fn scroll_event() -> Event {
        Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: 1.0 },
        })
    }

    #[test]
    fn a_batch_without_buttons_or_wheels_is_one_update() {
        let events = [moved(10.0), moved(30.0)];
        let calls = calls(&events, &[], &[], at(30.0));
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, events);
    }

    // Wheels go on their own as before, with their gestures; a finger's
    // press, lift and loss too; a finger's move stays in its run.
    #[test]
    fn wheels_and_fingers_each_go_alone_with_their_own() {
        let finger = touch::Finger(1);
        let pressed = Event::Touch(touch::Event::FingerPressed {
            id: finger,
            position: Point::new(5.0, 0.0),
        });
        let slid = Event::Touch(touch::Event::FingerMoved {
            id: finger,
            position: Point::new(7.0, 0.0),
        });
        let lifted = Event::Touch(touch::Event::FingerLifted {
            id: finger,
            position: Point::new(9.0, 0.0),
        });
        let wheel = Wheel {
            platform: Platform {
                phase: Phase::None,
                momentum_phase: Phase::None,
                precise: true,
                delta: Vector::new(0.0, 1.0),
                time: Instant::now(),
            },
            pointer: Pointer::Signal,
            scale: 1.0,
            gesture: 0,
            position: None,
        };
        let scrolled = Event::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Pixels { x: 0.0, y: 1.0 },
        });
        let events = [
            pressed.clone(),
            slid.clone(),
            scrolled.clone(),
            lifted.clone(),
        ];
        let recorded = arrivals(at(0.0), &events);
        let arrived = |x: f32| {
            Some(Arrival {
                cursor: at(x),
                time: None,
            })
        };
        assert_eq!(
            recorded,
            [arrived(5.0), arrived(7.0), arrived(7.0), arrived(9.0)]
        );
        let calls = calls(&events, &[Some(wheel)], &recorded, at(9.0));
        let seen: Vec<_> = calls
            .iter()
            .map(|(run, cursor, _, wheel)| {
                (run.clone(), *cursor, wheel.is_some())
            })
            .collect();
        assert_eq!(
            seen,
            [
                (vec![pressed], at(5.0), false),
                (vec![slid], at(7.0), false),
                (vec![scrolled], at(7.0), true),
                (vec![lifted], at(9.0), false),
            ]
        );
    }

    // As the window's state records them: the cursor follows each move and
    // leave as it comes.
    #[test]
    fn arrivals_follow_the_pointer_through_the_batch() {
        let events = [
            PRESS,
            moved(20.0),
            RELEASE,
            Event::Mouse(mouse::Event::CursorLeft),
            PRESS,
        ];
        let cursors: Vec<_> = arrivals(at(3.0), &events)
            .into_iter()
            .map(|arrival| arrival.map(|arrival| arrival.cursor))
            .collect();
        assert_eq!(
            cursors,
            [
                Some(at(3.0)),
                Some(at(20.0)),
                Some(at(20.0)),
                Some(mouse::Cursor::Unavailable),
                Some(mouse::Cursor::Unavailable)
            ]
        );
    }

    // A button event with no arrival recorded (a harness's that records
    // none) still goes alone, at the window's cursor; a run has the last
    // recorded of its events' (text macOS inserts is given none).
    #[test]
    fn a_button_with_no_arrival_is_at_the_windows_cursor() {
        let calls = calls(&[moved(1.0), PRESS, moved(2.0)], &[], &[], at(2.0));
        assert_eq!(calls.len(), 3);
        assert_eq!((calls[1].1, calls[1].2), (at(2.0), None));
        let mut recorded = arrivals(at(0.0), &[moved(1.0), moved(1.5), PRESS]);
        recorded[1] = None;
        let calls = self::calls(
            &[moved(1.0), moved(1.5), PRESS],
            &[],
            &recorded,
            at(9.0),
        );
        assert_eq!((calls[0].1, calls[1].1), (at(1.0), at(1.5)));
    }

    // winit's view makes its button of the `NSEvent`'s `buttonNumber`, and
    // its state of the event's type: another event's time is not this
    // one's.
    #[test]
    fn a_button_is_timed_by_the_event_winit_made_it_of() {
        use winit::event::{ElementState, MouseButton};
        let (down, up) = (ElementState::Pressed, ElementState::Released);
        for (number, button) in [
            (0, MouseButton::Left),
            (1, MouseButton::Right),
            (2, MouseButton::Middle),
            (3, MouseButton::Back),
            (4, MouseButton::Forward),
            (7, MouseButton::Other(7)),
        ] {
            assert!(same_button(down, number, down, button), "{button:?}");
            assert!(same_button(up, number, up, button), "{button:?}");
            assert!(!same_button(up, number, down, button), "{button:?}");
        }
        assert!(!same_button(down, 0, down, MouseButton::Right));
        assert!(!same_button(down, 1, down, MouseButton::Left));
    }

    // An event a program made and posted may carry no time: it is timed as
    // any other the platform does not time, not at the system's start.
    #[test]
    fn an_event_that_carries_no_time_has_none() {
        let now = Instant::now() + 60 * MS;
        assert_eq!(time_at(1000.0, 1000.5, now), Some(now - 500 * MS));
        assert_eq!(time_at(1000.0, 1000.0, now), Some(now));
        assert_eq!(time_at(1000.1, 1000.0, now), Some(now), "to come");
        for none in [0.0, -0.0, -1.0, f64::NAN] {
            assert_eq!(time_at(none, 1000.0, now), None, "{none}");
        }
    }
}
