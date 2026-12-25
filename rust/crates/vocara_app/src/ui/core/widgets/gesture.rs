//! Flutter's pan and double-tap recognizers, as the studio widgets wire them
//! (`GestureDetector(onPanStart, onPanUpdate, onPanEnd, onDoubleTap)`), for a
//! mouse: the arena outcome the Dart widgets got.
//!
//! - A press becomes a PAN once the pointer is more than [`DRAG_SLOP`] from
//!   where it went down, however it went there. The
//!   pan then wins the arena, so the press is no longer a tap. Its start
//!   reports the movement past those pixels ([`drag_from`]): swallowed too,
//!   as Dart did (`DragStartBehavior.start`), all of a quick drag could be
//!   lost.
//! - A press released before that is a TAP. A tap whose press is a double
//!   click's second after the previous tap ([`is_double`]) completes a
//!   DOUBLE TAP on release.
//!   Flutter's `kDoubleTapMinTime` (a second press at least 40 ms after the
//!   first, against a touch screen's bounce) is left out: iced's events
//!   carry no time, so a press is timed when it is handled
//!   ([`tap_time`]), and on a busy frame both clicks of a real double
//!   click are handled in one update, 0 ms apart, and the minimum threw
//!   the double click away. A mouse does not bounce.
//!
//! Only the primary (left) button: Flutter's pan and double-tap recognizers
//! take `kPrimaryButton` only.
//!
//! What follows a press reads where the pointer went off the cursor it is
//! given ([`pointer`]), never off the event.
//!
//! [`AnyTap`] is a modal barrier's tap (`ModalBarrier`'s
//! `_AnyTapGestureRecognizer`, which dismisses a dialog or popup route): a
//! press of ANY button that comes back up within [`TOUCH_SLOP`]
//! (`kTouchSlop`) of where it went down, with no other button pressed
//! meanwhile, is a tap — on its release, not its press.

use std::time::{Duration, Instant};

use iced::{mouse, Point, Vector};

use super::confirm_dialog::settle;

/// Where the pointer is while a press is followed, wherever it has gone: out
/// of the control, of the scroll view around it, over a layer above.
///
/// A widget reads it here, off the cursor its `update` is given, and never
/// off a `CursorMoved` or a `FingerMoved`. That event's position is the
/// window's; the cursor's is in the coordinates the widget is laid out in,
/// which a scroll view moves by as much as it is scrolled. With the press
/// read off one and the moves off the other, the first move came with the
/// whole of that scroll: a pan knob in a mixer scrolled one notch went hard
/// left on 1 px of drag, and no control on a scrolled page took a wobbling
/// click for one. (Nor off `Cursor::position`, which has none over a layer
/// above or out of the scroll view, where the drag goes on.) A test here
/// reads every widget's source for it.
pub fn pointer(cursor: mouse::Cursor) -> Option<Point> {
    cursor.land().position()
}

/// How far from where it went down a press is a drag, on every control whose
/// drag sets something: up to here it is a click that wobbled, and moves
/// nothing. Flutter's (`kPrecisePointerPanSlop`, 2 px along the path, and
/// `kPrecisePointerHitSlop`, 1 px one way) took a click with a wobble of 3 px
/// for a drag, and it was saved: an EQ band went 10 dB up, a pan knob 4 %
/// off, a loop's edge out of its place.
///
/// Past it, what follows the pointer itself (a clip, a note, a loop's edge, a
/// playhead, the scroll thumb, the dock's edge) has moved as far as the
/// pointer has, from the press on. What holds a value (a slider, a fader, a
/// knob, an EQ band) goes on from the value it had, these pixels behind the
/// pointer ([`drag_from`]).
pub const DRAG_SLOP: f32 = 4.0;

/// Where a value's drag counts from, once the pointer has left the press at
/// `from` for `to`; `None` while the press is still a click ([`DRAG_SLOP`]).
/// It is that many pixels from the press, towards the pointer: the value
/// goes on from where it stood, pixel by pixel, and a quick drag loses those
/// pixels only, not the whole of its first movement. Counted from the press,
/// a slow drag did nothing for 4 px and then jumped by all of them: a
/// threshold went from -34 to -31.4 dB at once, and setting it 1 dB up took
/// going past it and back.
pub fn drag_from(from: Point, to: Point) -> Option<Point> {
    let away = from.distance(to);
    (away > DRAG_SLOP).then(|| from + (to - from) * (DRAG_SLOP / away))
}

/// `kDoubleTapTimeout`: the shortest a double click's interval is taken to
/// be, whatever the system's (`confirm_dialog::SETTLE_RANGE`).
pub const DOUBLE_TAP_TIMEOUT: Duration = Duration::from_millis(300);

/// `kDoubleTapSlop`: how far a finger's second tap may land from the first.
pub const DOUBLE_TAP_SLOP: f32 = 100.0;

/// How near the last a press must land to count on from it as a double
/// click's second, as iced's `mouse::Click` counts ([`Click`]).
pub const CLICK_SLOP: f32 = 6.0;

/// How near a click a press counts as its double click's second: to what
/// takes double clicks ([`is_double`]), and to what that click has just put
/// there, which then takes none of it (`last_press::Settle`: a dialog, a
/// control that took another's place). Wider than [`CLICK_SLOP`], by which
/// a text field counts one: a hand on a trackpad drifts 10 to 18 px between
/// the two, and at 6 px a drifted double click on the technique editor's
/// Save asked to delete what it had just saved, and one on a card's trash
/// closed the dialog it had opened. Narrower than the step from a toolbar's
/// button to the next one's (28 px and their gap), where a click is meant.
pub const DRIFT_SLOP: f32 = 24.0;

/// Whether a press at `at`, at `now`, is a double click's second, after a
/// click that went down at `first` and was let go at `up`: within the
/// system's double-click interval ([`settle`]) and [`DRIFT_SLOP`] of it, as
/// what keeps a double click's second from what its first brought up counts
/// one (`last_press::Settle`). Flutter's fixed 300 ms and 100 px were the
/// rule once: a double click 400 ms apart, well within a Mac's default
/// 0.5 s, renamed nothing and reset nothing, and two quick clicks on a
/// fader, meant for two levels, put it back at its reset ([`is_reset`]).
pub fn is_double(first: Point, up: Instant, at: Point, now: Instant) -> bool {
    is_double_within(DRIFT_SLOP, first, up, at, now)
}

/// [`is_double`], on a control that sets a value where it is clicked (a
/// fader, a slider, a knob), whose double click puts it back at its reset:
/// within [`CLICK_SLOP`]. A click further off sets another value, and is
/// meant: a fader clicked low down, then 10 px further along to correct it,
/// jumped to 0 dB, its loudest. It resets on its release, unless it was
/// dragged: a click on the knob, then a drag of it, is that drag, from where
/// the knob is.
pub fn is_reset(first: Point, up: Instant, at: Point, now: Instant) -> bool {
    is_double_within(CLICK_SLOP, first, up, at, now)
}

fn is_double_within(slop: f32, first: Point, up: Instant, at: Point, now: Instant) -> bool {
    now.saturating_duration_since(up) <= settle() && first.distance(at) < slop
}

/// `kTouchSlop`: how far a tap may travel from where it went down and still
/// be a tap (the pre-accept slop of `PrimaryPointerGestureRecognizer`, which
/// a barrier's tap recognizer is). Flutter's desktop gesture settings set no
/// touch slop of their own, so a mouse gets this one too.
pub const TOUCH_SLOP: f32 = 18.0;

/// What a pointer event completed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    /// The press at `from` became a pan, the pointer now `by` from where it
    /// counts from ([`drag_from`]).
    PanStart {
        from: Point,
        by: Vector,
    },
    /// The movement since the last pan event.
    PanUpdate(Vector),
    PanEnd,
    DoubleTap,
}

#[derive(Debug, Clone, Copy)]
struct Down {
    at: Point,
    last: Point,
    panning: bool,
    second_tap: bool,
}

#[derive(Debug, Clone, Copy)]
struct FirstTap {
    at: Point,
    up: Instant,
}

/// One widget's pan + double-tap recognizer state.
#[derive(Debug, Default, Clone)]
pub struct PanDoubleTap {
    down: Option<Down>,
    first_tap: Option<FirstTap>,
}

impl PanDoubleTap {
    /// The primary button went down at `at`.
    pub fn press(&mut self, at: Point, now: Instant) {
        self.press_within(DRIFT_SLOP, at, now);
    }

    /// [`PanDoubleTap::press`], on a control that sets a value there
    /// ([`is_reset`]).
    pub fn press_on_value(&mut self, at: Point, now: Instant) {
        self.press_within(CLICK_SLOP, at, now);
    }

    fn press_within(&mut self, slop: f32, at: Point, now: Instant) {
        let second_tap = match self.first_tap {
            Some(first) if is_double_within(slop, first.at, first.up, at, now) => true,
            _ => {
                // Timed out or too far: this press starts afresh.
                self.first_tap = None;
                false
            }
        };
        self.down = Some(Down {
            at,
            last: at,
            panning: false,
            second_tap,
        });
    }

    /// Whether the button is held on what this follows.
    pub fn is_pressed(&self) -> bool {
        self.down.is_some()
    }

    /// The pointer moved to `to`.
    pub fn moved(&mut self, to: Point) -> Option<Gesture> {
        let down = self.down.as_mut()?;
        if down.panning {
            let delta = to - down.last;
            down.last = to;
            return Some(Gesture::PanUpdate(delta));
        }
        down.last = to;
        let start = drag_from(down.at, to)?;
        // The pan wins the arena: no tap, and no double tap either.
        down.panning = true;
        self.first_tap = None;
        Some(Gesture::PanStart {
            from: down.at,
            by: to - start,
        })
    }

    /// The primary button went up.
    pub fn release(&mut self, now: Instant) -> Option<Gesture> {
        let down = self.down.take()?;
        if down.panning {
            return Some(Gesture::PanEnd);
        }
        if down.second_tap {
            self.first_tap = None;
            return Some(Gesture::DoubleTap);
        }
        self.first_tap = Some(FirstTap {
            at: down.at,
            up: now,
        });
        None
    }
}

/// When a pointer event happened, for timing a double click: the pointer
/// events' clock ([`pan_zoom::event_time`](super::pan_zoom::event_time)),
/// in the app a press's or release's time as the platform told it (macOS),
/// else when it is handled, and the time a test hands its events in at.
/// Timed when handled, a double click whose second click a slow frame held
/// back came apart into two single clicks; read off the wall clock, a
/// test's did when the machine was busy.
pub fn tap_time() -> Instant {
    super::pan_zoom::event_time()
}

/// A primary click, counted as iced's `mouse::Click` counts it (which the
/// text fields and the settings' slider used): a press within 6 px and the
/// system's double-click interval ([`settle`]; iced's is 300 ms) of the last
/// counts on from it (single, double, triple, then double again), timed by
/// [`tap_time`].
#[derive(Debug, Clone, Copy)]
pub struct Click {
    kind: iced::advanced::mouse::click::Kind,
    position: Point,
    time: Instant,
}

impl Click {
    /// A press at `position`, after `previous`.
    pub fn new(position: Point, previous: Option<Click>) -> Click {
        use iced::advanced::mouse::click::Kind;
        let time = tap_time();
        let kind = match previous {
            Some(previous)
                if previous.position.distance(position) < CLICK_SLOP
                    && time.saturating_duration_since(previous.time) <= settle()
                    && time >= previous.time =>
            {
                match previous.kind {
                    Kind::Single => Kind::Double,
                    Kind::Double => Kind::Triple,
                    Kind::Triple => Kind::Double,
                }
            }
            _ => Kind::Single,
        };
        Click {
            kind,
            position,
            time,
        }
    }

    pub fn kind(&self) -> iced::advanced::mouse::click::Kind {
        self.kind
    }

    pub fn position(&self) -> Point {
        self.position
    }
}

/// A modal barrier's tap (see the module docs), fed the pointer events the
/// barrier sees: [`press`](Self::press) for a button going down on it,
/// [`moved`](Self::moved), and [`release`](Self::release), which says
/// whether that release completed a tap.
///
/// A second button pressed while one is down changes the pointer's buttons,
/// which rejects the tap (`BaseTapGestureRecognizer.handlePrimaryPointer`);
/// the press is over once every button is back up.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct AnyTap {
    /// Where the tap in progress went down; `None` once it is rejected.
    down: Option<Point>,
    /// How many buttons are down since the first went down on the barrier.
    held: u8,
}

impl AnyTap {
    /// A button went down at `at`: the first starts a tap there, another
    /// rejects the one in progress.
    pub fn press(&mut self, at: Point) {
        self.down = (self.held == 0).then_some(at);
        self.held = self.held.saturating_add(1);
    }

    /// The pointer moved to `to`: past the slop, it is no tap.
    pub fn moved(&mut self, to: Point) {
        if self.down.is_some_and(|at| at.distance(to) > TOUCH_SLOP) {
            self.down = None;
        }
    }

    /// A button went up: whether that completed a tap (the last button up,
    /// the tap not rejected).
    pub fn release(&mut self) -> bool {
        if self.held == 0 {
            // A press the barrier did not see.
            return false;
        }
        self.held -= 1;
        if self.held > 0 {
            self.down = None;
            return false;
        }
        self.down.take().is_some()
    }

    /// Whether a press that went down on the barrier is still down.
    pub fn is_pressed(&self) -> bool {
        self.held > 0
    }

    /// The pointer is gone (a lost touch): no tap.
    pub fn cancel(&mut self) {
        *self = Self::default();
    }
}

/// [`AnyTap`] fed an event: a press (any button, or a touch) where
/// `on_barrier` says the barrier took it, every move and release. Whether
/// the event completed a tap, and whether the barrier took the event (a
/// press it starts or joins, a release that completes a tap), which its
/// caller then captures.
pub fn any_tap_event(
    tap: &mut AnyTap,
    event: &iced::Event,
    on_barrier: impl Fn(Point) -> bool,
    cursor: mouse::Cursor,
) -> (bool, bool) {
    use iced::{touch, Event};
    match event {
        Event::Mouse(mouse::Event::ButtonPressed(_))
        | Event::Touch(touch::Event::FingerPressed { .. }) => {
            // A second button joins the press wherever the pointer is: it is
            // the same pointer, still the barrier's.
            match cursor.position() {
                Some(at) if tap.is_pressed() || on_barrier(at) => {
                    tap.press(at);
                    (false, true)
                }
                None if tap.is_pressed() => {
                    tap.press(Point::ORIGIN);
                    (false, true)
                }
                _ => (false, false),
            }
        }
        Event::Mouse(mouse::Event::CursorMoved { .. })
        | Event::Touch(touch::Event::FingerMoved { .. }) => {
            if let Some(to) = pointer(cursor) {
                tap.moved(to);
            }
            (false, false)
        }
        Event::Mouse(mouse::Event::ButtonReleased(_))
        | Event::Touch(touch::Event::FingerLifted { .. }) => {
            let tapped = tap.release();
            (tapped, tapped)
        }
        Event::Touch(touch::Event::FingerLost { .. }) => {
            tap.cancel();
            (false, false)
        }
        _ => (false, false),
    }
}

/// Whether a modal barrier over the window (an open menu's) keeps `event`
/// from what lies beneath: the pointer, touches, keys and the input
/// method. Not a change of the modifiers held, which presses nothing and
/// which what lies beneath must still have when the barrier goes: a text
/// field's ⇧ let go under a menu stayed held for it, and a plain click
/// there afterwards grew its selection.
pub fn barrier_holds(event: &iced::Event) -> bool {
    use iced::{keyboard, Event};
    match event {
        Event::Keyboard(keyboard::Event::ModifiersChanged(_)) => false,
        Event::Mouse(_) | Event::Touch(_) | Event::Keyboard(_) | Event::InputMethod(_) => true,
        Event::Window(_) => false,
    }
}

#[cfg(test)]
pub mod testing {
    use std::fmt::Debug;

    use iced::widget::{container, scrollable};
    use iced::{Element, Event, Length, Padding, Size};

    use super::*;
    use crate::ui::song_practice_detail::widgets::mixer_shared;

    /// Hands `ui` `events` as the app's window does: each with the cursor
    /// where the last move took it. (`Simulator::simulate` hands them all in
    /// with the cursor where `point_at` left it, a move's too.)
    pub fn hand_in<M>(
        ui: &mut iced_test::Simulator<'_, M>,
        events: impl IntoIterator<Item = Event>,
    ) -> Vec<iced::event::Status> {
        let mut statuses = Vec::new();
        for event in events {
            if let Event::Mouse(mouse::Event::CursorMoved { position }) = event {
                ui.point_at(position);
            }
            statuses.extend(ui.simulate([event]));
        }
        statuses
    }

    /// `control`, `size` large, in a scroll view scrolled by `scroll`: the
    /// window with it, and its top left there.
    pub fn scrolled<'a, M: 'a>(
        size: Size,
        control: Element<'a, M>,
        scroll: Vector,
    ) -> (iced_test::Simulator<'a, M>, Point) {
        const ROUND: f32 = 200.0;
        let window = Size::new(size.width + 2.0 * ROUND, size.height + 2.0 * ROUND);
        let laid = container(control)
            .width(window.width + scroll.x)
            .height(window.height + scroll.y)
            .padding(Padding {
                top: ROUND,
                left: ROUND,
                right: ROUND + scroll.x,
                bottom: ROUND + scroll.y,
            });
        let bar = scrollable::Scrollbar::default();
        let view = scrollable(laid)
            .direction(scrollable::Direction::Both {
                vertical: bar,
                horizontal: bar,
            })
            .width(Length::Fill)
            .height(Length::Fill);
        let mut ui =
            iced_test::Simulator::with_size(mixer_shared::testing::settings(), window, view);
        // As far as it goes.
        ui.point_at(Point::new(1.0, 1.0));
        let delta = mouse::ScrollDelta::Pixels {
            x: -2.0 * scroll.x,
            y: -2.0 * scroll.y,
        };
        let _ = ui.simulate([Event::Mouse(mouse::Event::WheelScrolled { delta })]);
        (ui, Point::new(ROUND, ROUND) - scroll)
    }

    /// Checks that `control`, `size` large, answers the pointer in a view
    /// scrolled both ways as it does at rest ([`pointer`]): pressed at each
    /// of `presses` (from its top left) with a wobbling click, a wobbling
    /// double click, and drags, slow and quick, along both axes. What it
    /// sent, the same both times, is given back.
    pub fn assert_same_when_scrolled<'a, M: Debug + 'a>(
        size: Size,
        presses: &[Point],
        control: impl Fn() -> Element<'a, M>,
    ) -> Vec<M> {
        // Where the pointer goes, from the press, while a button is held.
        let mut paths: Vec<Vec<Vec<Vector>>> = Vec::new();
        for way in [[1.0, 0.0], [-1.0, 0.0], [0.0, 1.0], [0.0, -1.0]] {
            let along = |px: &[u8]| {
                px.iter()
                    .map(|&px| Vector::from(way) * f32::from(px))
                    .collect()
            };
            paths.push(vec![along(&[1, 3])]);
            paths.push(vec![along(&[1]), along(&[3, 2])]);
            paths.push(vec![along(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10])]);
            paths.push(vec![along(&[16, 8, 48])]);
        }
        let mut all = Vec::new();
        for &at in presses {
            let mut answers = 0;
            for path in &paths {
                let [rest, scrolled] = [[0.0, 0.0], [150.0, 90.0]].map(|scroll| {
                    let (mut ui, origin) = scrolled(size, control(), scroll.into());
                    let at = origin + (at - Point::ORIGIN);
                    let to = |position: Point| mouse::Event::CursorMoved { position };
                    for held in path {
                        let moves = held.iter().map(|&by| to(at + by));
                        let events = [to(at), mouse::Event::ButtonPressed(mouse::Button::Left)]
                            .into_iter()
                            .chain(moves)
                            .chain([mouse::Event::ButtonReleased(mouse::Button::Left)]);
                        let _ = hand_in(&mut ui, events.map(Event::Mouse));
                    }
                    ui.into_messages().collect::<Vec<M>>()
                });
                assert_eq!(
                    format!("{scrolled:?}"),
                    format!("{rest:?}"),
                    "pressed at {at:?}, then {path:?}"
                );
                answers += rest.len();
                all.extend(rest);
            }
            assert!(answers > 0, "nothing to press at {at:?}");
        }
        all
    }

    /// Checks that a value's drag goes on from where the value stands
    /// ([`drag_from`]), along `way` (a pixel) and back the other way, a pixel
    /// worth `per_px`: pixel by pixel, each of them its own value, and `far`
    /// pixels, in one movement or in many, all of them but the click's.
    /// `drag` hands a control standing at `from` a press, the pointer's path
    /// from there and a release, and gives the values it set.
    pub fn assert_goes_on(
        from: f64,
        way: Vector,
        per_px: f64,
        far: u16,
        mut drag: impl FnMut(&[Vector]) -> Vec<f64>,
    ) {
        let near = |a: f64, b: f64| (a - b).abs() < per_px.abs() / 100.0;
        for (way, per_px) in [(way, per_px), (way * -1.0, -per_px)] {
            let at = |px: u16| from + per_px * f64::from(px);
            let mut path = |step: u16, to: u16| {
                let steps = (1..).map(|i| i * step).take_while(|&px| px < to);
                let path: Vec<_> = steps.chain([to]).map(|px| way * f32::from(px)).collect();
                drag(&path)
            };
            let sent = path(1, 20);
            assert!(
                sent.len() == 16 && sent.iter().zip(1..).all(|(&v, px)| near(v, at(px))),
                "from {from}, {per_px} a pixel: {sent:?}"
            );
            for step in [far, 9, 1] {
                let sent = path(step, far);
                assert!(
                    sent.last().is_some_and(|&v| near(v, at(far - 4))),
                    "from {from}, {far} px, {step} at a time: {sent:?}"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f32) -> Point {
        Point::new(x, 0.0)
    }

    #[test]
    fn a_pan_reports_the_movement_that_started_it() {
        let mut g = PanDoubleTap::default();
        let t = Instant::now();
        g.press(at(5.0), t);
        assert_eq!(g.moved(at(6.0)), None);
        assert_eq!(
            g.moved(at(20.0)),
            Some(Gesture::PanStart {
                from: at(5.0),
                by: Vector::new(11.0, 0.0)
            })
        );
        assert_eq!(
            g.moved(at(28.0)),
            Some(Gesture::PanUpdate(Vector::new(8.0, 0.0)))
        );
        assert_eq!(g.release(t), Some(Gesture::PanEnd));
    }

    // The one rule for where the pointer is ([`pointer`]), kept: the place in
    // an event is the window's, and in a scrolled view the first move came
    // with all of its scroll. It went unseen for as long as nobody dragged a
    // control on a scrolled page.
    #[test]
    fn no_widget_reads_where_the_pointer_went_off_the_event() {
        // Handed every event at the window's root, where the two are one.
        const AT_THE_ROOT: [&str; 1] = ["last_press.rs"];
        const TESTS_ALONE: [&str; 4] =
            ["tests.rs", "testing.rs", "live_ui.rs", "through_the_app.rs"];

        /// Every source file under `dir`, but the tests'.
        fn sources(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).expect("the sources") {
                let path = entry.expect("an entry").path();
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if path.is_dir() {
                    if name != "tests" {
                        sources(&path, found);
                    }
                } else if !TESTS_ALONE.iter().any(|tests| name.ends_with(tests)) {
                    found.push(path);
                }
            }
        }
        /// `source` without its comments, its tests and its spaces.
        fn code(source: &str) -> String {
            let mut lines = source.lines().peekable();
            let mut code = String::new();
            while let Some(line) = lines.next() {
                if line == "#[cfg(test)]" && lines.peek().is_some_and(|l| l.ends_with('{')) {
                    // To the item's own closing brace.
                    let _ = lines.by_ref().find(|line| *line == "}");
                } else {
                    let line = line.split("//").next().unwrap_or_default();
                    code.extend(line.split_whitespace());
                }
            }
            code
        }
        /// The events in `code` whose position it takes.
        fn read(code: &str) -> Vec<&str> {
            [
                "CursorMoved{",
                "FingerMoved{",
                "FingerPressed{",
                "FingerLifted{",
            ]
            .iter()
            .flat_map(|event| code.match_indices(event))
            .filter_map(|(at, _)| code[at..].split_inclusive('}').next())
            .filter(|taken| taken.contains("position"))
            .collect()
        }
        let taken = "Event::CursorMoved {\n    position\n} => 1,\n// CursorMoved { position }";
        assert_eq!(read(&code(taken)), ["CursorMoved{position}"]);
        assert!(read(&code("Event::CursorMoved { .. } => at(position),")).is_empty());

        let mut files = Vec::new();
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        sources(&src, &mut files);
        assert!(files.len() > 100, "{} files", files.len());
        let mut moves = 0;
        for path in files {
            let code = code(&std::fs::read_to_string(&path).expect("a source file"));
            moves += code.matches("CursorMoved{").count();
            let read = read(&code);
            let root = AT_THE_ROOT.iter().any(|root| path.ends_with(root));
            assert!(
                root || read.is_empty(),
                "{}: {read:?}: take it from `gesture::pointer(cursor)`",
                path.display()
            );
        }
        assert!(moves > 20, "{moves} moves handled");
    }

    // Counted from the press, a slow drag did nothing for 4 px and then
    // jumped by them; with the whole of its first movement taken off, a quick
    // one moved nothing.
    #[test]
    fn a_values_drag_counts_from_the_click_s_edge_whichever_way_it_goes() {
        let press = Point::new(10.0, 20.0);
        for within in [[0.0, 0.0], [4.0, 0.0], [0.0, -4.0], [2.8, 2.8]] {
            assert_eq!(drag_from(press, press + within.into()), None, "{within:?}");
        }
        for (to, start) in [
            ([5.0, 0.0], [4.0, 0.0]),
            ([-100.0, 0.0], [-4.0, 0.0]),
            ([0.0, 8.0], [0.0, 4.0]),
            ([30.0, -40.0], [2.4, -3.2]),
        ] {
            let start = press + Vector::from(start);
            let from = drag_from(press, press + to.into()).expect("a drag");
            assert!(from.distance(start) < 1e-4, "{to:?}: {from:?}");
        }
    }

    // Two pixels along the path made a drag, whose first movement moves what
    // is held: a click with a wobble moved a knob, and was no click any more.
    #[test]
    fn a_press_that_wobbles_is_a_tap_and_a_pan_goes_on_from_there() {
        let mut g = PanDoubleTap::default();
        let t = Instant::now();
        for press in 0..2 {
            g.press(at(10.0), t);
            for x in [13.0, 10.0, 6.0, 14.0, 10.0] {
                assert_eq!(g.moved(at(x)), None, "press {press}, at {x}");
            }
            let double = (press == 1).then_some(Gesture::DoubleTap);
            assert_eq!(g.release(t), double, "press {press}");
        }
        g.press(at(10.0), t);
        assert_eq!(g.moved(at(13.0)), None);
        assert_eq!(
            g.moved(at(15.0)),
            Some(Gesture::PanStart {
                from: at(10.0),
                by: Vector::new(1.0, 0.0)
            })
        );
        // Then however near the press.
        assert_eq!(
            g.moved(at(11.0)),
            Some(Gesture::PanUpdate(Vector::new(-4.0, 0.0)))
        );
    }

    #[test]
    fn two_quick_taps_make_a_double_tap() {
        let mut g = PanDoubleTap::default();
        let t = Instant::now();
        g.press(at(0.0), t);
        assert_eq!(g.release(t + Duration::from_millis(30)), None);
        g.press(at(3.0), t + Duration::from_millis(120));
        assert_eq!(
            g.release(t + Duration::from_millis(150)),
            Some(Gesture::DoubleTap)
        );
    }

    // On a busy frame both clicks of a double click are handled in one
    // update, timed alike (`tap_time`): the 40 ms Flutter asks between the
    // presses threw the double click away, and a fader or a knob was not
    // reset.
    #[test]
    fn two_taps_handled_at_the_same_time_make_a_double_tap() {
        let mut g = PanDoubleTap::default();
        let t = Instant::now();
        g.press(at(0.0), t);
        assert_eq!(g.release(t), None);
        g.press(at(0.0), t);
        assert_eq!(g.release(t), Some(Gesture::DoubleTap));
    }

    #[test]
    fn a_late_second_tap_is_a_new_first_tap() {
        let mut g = PanDoubleTap::default();
        let t = Instant::now();
        g.press(at(0.0), t);
        g.release(t);
        g.press(at(0.0), t + Duration::from_millis(600));
        assert_eq!(g.release(t + Duration::from_millis(620)), None);
        g.press(at(0.0), t + Duration::from_millis(700));
        assert_eq!(
            g.release(t + Duration::from_millis(720)),
            Some(Gesture::DoubleTap)
        );
    }

    // A double click's interval was a fixed 300 ms: 350 to 450 ms apart, a
    // double click by a Mac's default, a take was not renamed.
    #[test]
    fn a_double_click_is_timed_by_the_systems_interval_and_lands_near_its_first() {
        use super::super::confirm_dialog::testing::with_system_interval;
        use super::super::pan_zoom::testing::handled_at;
        use iced::advanced::mouse::click::Kind;
        let ms = Duration::from_millis;
        let t = Instant::now();
        // The system's speed, and the latest second press that counts.
        for (system, latest) in [(150, 300), (500, 500), (1000, 1000), (5000, 1500)] {
            with_system_interval(ms(system), || {
                for (apart, double) in [(latest, true), (latest + 1, false)] {
                    let case = format!("{system} ms set, {apart} ms apart");
                    let second = t + ms(apart);
                    assert_eq!(is_double(at(0.0), t, at(4.0), second), double, "{case}");
                    let first = handled_at(t, || Click::new(at(0.0), None));
                    let next = handled_at(second, || Click::new(at(4.0), Some(first)));
                    assert_eq!(next.kind() == Kind::Double, double, "{case}");
                }
            });
        }
        // As far on as a hand on a trackpad drifts, and further.
        assert!(is_double(at(0.0), t, at(18.0), t + ms(100)));
        assert!(!is_double(at(0.0), t, at(30.0), t + ms(100)));
    }

    // Where a click sets a value, one 10 px further on sets another: on a
    // fader the two made a double click, and put it at its loudest.
    #[test]
    fn a_double_click_that_resets_a_value_lands_where_its_first_did() {
        let t = Instant::now();
        let ms = Duration::from_millis;
        for (on, double) in [(0.0, true), (5.0, true), (6.0, false), (23.0, false)] {
            assert_eq!(is_reset(at(0.0), t, at(on), t + ms(400)), double, "{on} px");
            let mut g = PanDoubleTap::default();
            g.press_on_value(at(0.0), t);
            g.release(t);
            g.press_on_value(at(on), t + ms(400));
            let second = g.release(t + ms(450));
            assert_eq!(second == Some(Gesture::DoubleTap), double, "{on} px");
        }
        assert!(!is_reset(at(0.0), t, at(0.0), t + settle() + ms(1)));
    }

    #[test]
    fn a_pan_between_taps_cancels_the_double_tap() {
        let mut g = PanDoubleTap::default();
        let t = Instant::now();
        g.press(at(0.0), t);
        g.release(t);
        g.press(at(0.0), t + Duration::from_millis(100));
        assert!(matches!(g.moved(at(10.0)), Some(Gesture::PanStart { .. })));
        assert_eq!(
            g.release(t + Duration::from_millis(150)),
            Some(Gesture::PanEnd)
        );
    }

    #[test]
    fn a_barrier_tap_is_any_button_and_lands_on_release() {
        let mut tap = AnyTap::default();
        tap.press(at(0.0));
        assert!(tap.is_pressed());
        tap.moved(at(18.0));
        assert!(tap.release(), "up within the slop");
        assert!(!tap.is_pressed());
        assert!(!tap.release(), "a release the barrier never saw go down");
    }

    #[test]
    fn a_barrier_press_dragged_past_the_slop_is_no_tap() {
        let mut tap = AnyTap::default();
        tap.press(at(0.0));
        tap.moved(at(18.5));
        tap.moved(at(1.0));
        assert!(!tap.release(), "once past the slop, coming back is no tap");
    }

    #[test]
    fn a_second_button_rejects_the_barrier_tap() {
        let mut tap = AnyTap::default();
        tap.press(at(0.0));
        tap.press(at(0.0));
        assert!(!tap.release());
        assert!(tap.is_pressed(), "one button still down");
        assert!(!tap.release());
        // A fresh press afterwards taps again.
        tap.press(at(0.0));
        assert!(tap.release());
    }

    #[test]
    fn a_barrier_takes_any_buttons_press_on_it_and_the_release_that_taps() {
        use iced::Event;
        let press = |b| Event::Mouse(mouse::Event::ButtonPressed(b));
        let release = |b| Event::Mouse(mouse::Event::ButtonReleased(b));
        let on_barrier = |p: Point| p.x < 100.0;
        let mut tap = AnyTap::default();
        // Off the barrier (on the card): not its press.
        let off = mouse::Cursor::Available(at(150.0));
        assert_eq!(
            any_tap_event(&mut tap, &press(mouse::Button::Left), on_barrier, off),
            (false, false)
        );
        assert_eq!(
            any_tap_event(&mut tap, &release(mouse::Button::Left), on_barrier, off),
            (false, false)
        );
        // The secondary button on the barrier taps on its release.
        let on = mouse::Cursor::Available(at(10.0));
        assert_eq!(
            any_tap_event(&mut tap, &press(mouse::Button::Right), on_barrier, on),
            (false, true),
            "taken, no tap yet"
        );
        assert_eq!(
            any_tap_event(&mut tap, &release(mouse::Button::Right), on_barrier, on),
            (true, true)
        );
    }

    // A menu's barrier kept the modifier changes from the page too: a text
    // field there still held ⇧ let go under the menu.
    #[test]
    fn a_barrier_lets_a_modifier_change_through_and_holds_the_rest() {
        use iced::{keyboard, mouse, window, Event};
        let key = keyboard::Key::Character("a".into());
        let press = iced_test::simulator::press_key(key, Some("a".into()));
        assert!(barrier_holds(&press));
        assert!(barrier_holds(&Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left
        ))));
        let shift = keyboard::Modifiers::SHIFT;
        assert!(!barrier_holds(&Event::Keyboard(
            keyboard::Event::ModifiersChanged(shift)
        )));
        assert!(!barrier_holds(&Event::Window(window::Event::Unfocused)));
    }

    // A slow frame held back a double click's second press: handled 400 ms
    // after the first, it read as a single click, and the field selected
    // no word. Each is timed by when it happened, as the platform told the
    // run loop (macOS's `NSEvent.timestamp`), and makes a double click.
    #[test]
    fn a_double_click_is_timed_by_when_its_presses_happened() {
        use super::super::pan_zoom::testing::handled_at;
        use iced::advanced::mouse::click::Kind;
        use iced_winit::gesture::{arriving, Arrival};
        let ms = Duration::from_millis;
        let pressed = |previous: Option<Click>, at: Option<Instant>| {
            let arrival = Arrival {
                cursor: iced::mouse::Cursor::Available(Point::ORIGIN),
                time: at,
            };
            arriving(Some(arrival), || Click::new(Point::ORIGIN, previous))
        };
        // The first handled as it happened, 400 ms ago; the second, 200 ms
        // after it, handled now.
        let first_at = Instant::now() - ms(400);
        let first = handled_at(first_at, || pressed(None, Some(first_at)));
        let second = pressed(Some(first), Some(first_at + ms(200)));
        assert_eq!(second.kind(), Kind::Double);
        assert_eq!(second.time, first_at + ms(200));
        // Untimed (a finger's, or off macOS), a press is timed now, when
        // it is handled.
        let before = Instant::now();
        assert!(pressed(None, None).time >= before);
    }
}
