//! The ruler's tests: `ruler_bar_test.dart` (the loop handles: a click still
//! seeks, a narrow region still moves left, a trackpad swipe leaves the
//! handles alone, a slow drag at deep zoom keeps up with the pointer), and
//! the geometry and the body's scrub through the pure functions and a
//! headless ruler.

use iced::{mouse, Event, Point, Settings, Size};
use iced_test::Simulator;

use super::*;
use crate::ui::core::widgets::gesture::testing::{assert_same_when_scrolled, hand_in};

const TIMELINE_MS: i64 = 10_000;
const SCREEN_W: f32 = 800.0;
/// The ticks' width: the window less the side insets and the header corner.
const LANE_W: f32 = SCREEN_W - 2.0 * TIMELINE_H_MARGIN - TRACK_HEADER_W;
const MID_Y: f32 = RULER_HEIGHT / 2.0;

fn ruler(view_start_ms: i64, view_ms: i64, loop_start_ms: i64, loop_end_ms: i64) -> RulerBar {
    RulerBar {
        timeline_duration_ms: view_ms,
        view_start_ms,
        position: Duration::ZERO,
        loop_start_ms,
        loop_end_ms,
        loop_enabled: true,
        song_end_ms: 8_000,
    }
}

/// The ruler at the window's top-left, 800 px wide, as the Dart test pumped
/// it.
fn pump(r: RulerBar) -> Simulator<'static, Message> {
    Simulator::with_size(
        Settings::default(),
        Size::new(SCREEN_W, 600.0),
        container(ruler_bar(r)).width(SCREEN_W),
    )
}

/// The ruler's x for `ms` of the 10 s view.
fn at(ms: f64) -> Point {
    at_of(ms, TIMELINE_MS)
}

fn at_of(ms: f64, view_ms: i64) -> Point {
    Point::new(
        TIMELINE_H_MARGIN + TRACK_HEADER_W + (ms / view_ms as f64) as f32 * LANE_W,
        MID_Y,
    )
}

fn press() -> Event {
    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))
}

fn release() -> Event {
    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
}

fn move_to(p: Point) -> Event {
    Event::Mouse(mouse::Event::CursorMoved { position: p })
}

/// A press at `from`, then moves by each of `steps` (x only), then the
/// release.
fn drag(from: Point, steps: &[f32]) -> Vec<Event> {
    let mut events = vec![press()];
    let mut x = from.x;
    for dx in steps {
        x += dx;
        events.push(move_to(Point::new(x, from.y)));
    }
    events.push(release());
    events
}

fn starts(messages: &[Message]) -> Vec<i64> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::SetLoopStart(ms) => Some(*ms),
            _ => None,
        })
        .collect()
}

fn ends(messages: &[Message]) -> Vec<i64> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::SetLoopEnd(ms) => Some(*ms),
            _ => None,
        })
        .collect()
}

fn seeks(messages: &[Message]) -> Vec<i64> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::Seek(d) => Some(d.as_millis() as i64),
            _ => None,
        })
        .collect()
}

fn run(r: RulerBar, at: Point, events: Vec<Event>) -> Vec<Message> {
    let mut ui = pump(r);
    ui.point_at(at);
    let _ = hand_in(&mut ui, events);
    ui.into_messages().collect()
}

// ------------------------------------------------------- ruler_bar_test.dart

#[test]
fn a_click_on_a_loop_handle_still_seeks() {
    // The default loop starts at 0: its handle covered the start of the
    // ruler, and a click there to go back to 0:00 did nothing.
    let click = at(0.0) + iced::Vector::new(3.0, 0.0);
    let messages = run(
        ruler(0, TIMELINE_MS, 0, 8000),
        click,
        vec![press(), release()],
    );
    let s = seeks(&messages);
    assert_eq!(s.len(), 1, "{messages:?}");
    let expected = 3.0 / f64::from(LANE_W) * TIMELINE_MS as f64;
    assert!((s[0] as f64 - expected).abs() <= 2.0, "{s:?} vs {expected}");
    assert!(starts(&messages).is_empty());
}

#[test]
fn a_scrolled_ruler_answers_as_at_rest() {
    let presses = [at(2000.0), at(5000.0), at(8000.0)];
    let messages = assert_same_when_scrolled(Size::new(SCREEN_W, RULER_HEIGHT), &presses, || {
        ruler_bar(ruler(0, TIMELINE_MS, 2000, 8000))
    });
    assert!(!starts(&messages).is_empty() && !ends(&messages).is_empty());
    assert!(!seeks(&messages).is_empty());
}

/// The ruler with Loop off (its region still set, as the default one is).
// The playhead and the loop's edges took the pointer alone.
#[test]
fn the_keys_move_the_playhead_and_the_loops_edges() {
    use crate::ui::core::widgets::focus_ring::testing::{key, shift};
    use crate::ui::core::widgets::focus_traversal::{page_scope, testing::Window};
    use iced::keyboard::key::Named;

    let r = RulerBar {
        position: Duration::from_secs(3),
        ..ruler(0, TIMELINE_MS, 2_000, 6_000)
    };
    let mut window = Window::new(Size::new(SCREEN_W, 100.0), || page_scope(ruler_bar(r)));
    // The playhead's is the whole ruler, then each edge where it is.
    window.does(key(Named::Tab));
    let ruler = window.ring().expect("the ruler");
    assert!((ruler.width - LANE_W).abs() < 2.0, "{ruler:?}");
    let sent = window.does(key(Named::ArrowRight));
    assert_eq!(seeks(&sent), [4_000]);
    let sent = window.all(&[shift(Named::ArrowLeft), key(Named::End)]);
    assert_eq!(seeks(&sent), [0, 8_000], "the song's end");
    let edge = window.to(key(Named::Tab)).expect("the start");
    assert!((edge.center_x() - at(2_000.0).x).abs() < 1.0, "{edge:?}");
    let sent = window.does(key(Named::ArrowLeft));
    assert_eq!(starts(&sent), [1_900]);
    let sent = window.does(key(Named::End));
    assert_eq!(starts(&sent), [5_850], "as short as a loop can be");
    let edge = window.to(key(Named::Tab)).expect("the end");
    assert!((edge.center_x() - at(6_000.0).x).abs() < 1.0, "{edge:?}");
    let sent = window.all(&[key(Named::PageUp), key(Named::Home)]);
    assert_eq!(ends(&sent), [7_000, 2_150]);

    // With no loop there is the playhead alone.
    let r = not_looping(2_000, 6_000);
    let mut window = Window::new(Size::new(SCREEN_W, 100.0), || page_scope(ruler_bar(r)));
    assert_eq!(window.stops().len(), 1);
}

fn not_looping(loop_start_ms: i64, loop_end_ms: i64) -> RulerBar {
    RulerBar {
        loop_enabled: false,
        ..ruler(0, TIMELINE_MS, loop_start_ms, loop_end_ms)
    }
}

#[test]
fn with_the_loop_off_a_drag_on_the_playhead_at_the_start_scrubs() {
    // The default loop runs from 0 to the end, and its start handle lay
    // under the playhead's marker at 0:00: a drag on the marker moved the
    // hidden loop edge, and the playhead stayed put.
    let from = at(0.0) + iced::Vector::new(3.0, 0.0);
    let messages = run(not_looping(0, 8000), from, drag(from, &[10.0, 20.0, 30.0]));
    assert!(starts(&messages).is_empty(), "{messages:?}");
    assert!(ends(&messages).is_empty(), "{messages:?}");
    let expected = |dx: f64| (3.0 + dx) / f64::from(LANE_W) * TIMELINE_MS as f64;
    let s = seeks(&messages);
    assert_eq!(s.len(), 3, "{messages:?}");
    assert!((s[2] as f64 - expected(60.0)).abs() <= 1.0, "{s:?}");
}

#[test]
fn with_the_loop_off_a_drag_at_the_loops_end_scrubs() {
    let from = at(8000.0);
    let messages = run(not_looping(0, 8000), from, drag(from, &[-10.0, -30.0]));
    assert!(ends(&messages).is_empty(), "{messages:?}");
    assert!(starts(&messages).is_empty(), "{messages:?}");
    let s = seeks(&messages);
    assert_eq!(s.len(), 2, "{messages:?}");
    assert!(s[1] < s[0] && s[0] < 8000, "{s:?}");
}

#[test]
fn with_the_loop_off_a_click_on_its_edge_still_seeks() {
    let click = at(0.0) + iced::Vector::new(3.0, 0.0);
    let messages = run(not_looping(0, 8000), click, vec![press(), release()]);
    assert_eq!(seeks(&messages).len(), 1, "{messages:?}");
}

/// Looping from 2 s to 8 s, the playhead on the loop's start (where Loop
/// on snaps it).
fn at_the_loop_start() -> RulerBar {
    RulerBar {
        position: Duration::from_millis(2000),
        ..ruler(0, TIMELINE_MS, 2000, 8000)
    }
}

// With Loop on, the playhead snaps to the loop's start, and a drag on its
// marker moved the loop's start instead, the playhead following it.
#[test]
fn with_the_loop_on_a_drag_on_the_playhead_marker_over_its_start_scrubs() {
    let from = Point::new(at(2000.0).x, 4.0);
    let messages = run(at_the_loop_start(), from, drag(from, &[10.0, 20.0, 30.0]));
    assert!(starts(&messages).is_empty(), "{messages:?}");
    assert!(ends(&messages).is_empty(), "{messages:?}");
    let s = seeks(&messages);
    assert_eq!(s.len(), 3, "{messages:?}");
    let expected = 2000.0 + 60.0 / f64::from(LANE_W) * TIMELINE_MS as f64;
    assert!((s[2] as f64 - expected).abs() <= 1.0, "{s:?}");
    // At the marker's tip too, a little off its centre.
    let tip = Point::new(at(2000.0).x + 4.0, 8.5);
    let messages = run(at_the_loop_start(), tip, drag(tip, &[10.0, 20.0]));
    assert!(starts(&messages).is_empty(), "{messages:?}");
    assert!(!seeks(&messages).is_empty(), "{messages:?}");
}

#[test]
fn with_the_loop_on_its_start_handle_is_still_reached_down_its_edge() {
    let from = at(2000.0);
    assert!(from.y >= MARKER_HIT_HEIGHT, "below the marker's head");
    let messages = run(at_the_loop_start(), from, drag(from, &[10.0, 20.0, 30.0]));
    assert!(seeks(&messages).is_empty(), "{messages:?}");
    let s = starts(&messages);
    assert!(!s.is_empty(), "{messages:?}");
    assert!(*s.last().unwrap() > 2000, "{s:?}");
    // And beside the marker's head, on the handle's grip.
    let beside = Point::new(at(2000.0).x - 7.5, 4.0);
    let messages = run(at_the_loop_start(), beside, drag(beside, &[-10.0, -20.0]));
    assert!(!starts(&messages).is_empty(), "{messages:?}");
}

#[test]
fn the_marker_takes_a_press_on_its_head_alone() {
    assert!(on_marker(Point::new(100.0, 0.0), Some(100.0)));
    assert!(on_marker(Point::new(106.0, 9.0), Some(100.0)));
    assert!(!on_marker(Point::new(107.0, 4.0), Some(100.0)));
    assert!(!on_marker(Point::new(100.0, 10.0), Some(100.0)));
    assert!(!on_marker(Point::new(100.0, 4.0), None), "out of view");
}

#[test]
fn a_loop_narrower_than_a_handle_still_moves_left() {
    // The end's handle lies over the start's: a leftward drag took the end,
    // which stops at the start, so the region could not move left at all.
    let r = ruler(0, TIMELINE_MS, 5000, 5100);
    let from = at(5050.0);
    // Past the drag slop, then on.
    let left = run(r, from, drag(from, &[-10.0, -20.0]));
    assert!(!starts(&left).is_empty(), "{left:?}");
    assert!(*starts(&left).last().unwrap() < 5000);
    assert!(ends(&left).is_empty());

    let right = run(r, from, drag(from, &[10.0, 20.0]));
    assert!(*ends(&right).last().unwrap() > 5100, "{right:?}");
}

// At the shortest loop (0.2 s of 24 s) the playhead, snapped to the
// loop's start, laid its marker's head over the end's grip as well: a press
// there scrubbed, and the end could not be grabbed.
#[test]
fn at_the_shortest_loop_the_end_handle_is_grabbed_under_the_playhead_marker() {
    let r = RulerBar {
        position: Duration::from_millis(20200),
        ..ruler(0, 24000, 20200, 20400)
    };
    let end = at_of(20400.0, 24000);
    for dx in [-2.0, 0.0, 2.0, 5.0] {
        let from = Point::new(end.x + dx, 4.0);
        let right = run(r, from, drag(from, &[10.0, 20.0, 30.0]));
        assert!(seeks(&right).is_empty(), "{dx}: {right:?}");
        assert!(*ends(&right).last().expect("the end moves") > 20400, "{dx}");
        // Leftward, it still moves the start.
        let left = run(r, from, drag(from, &[-10.0, -20.0]));
        assert!(
            *starts(&left).last().expect("the start moves") < 20200,
            "{dx}"
        );
    }
    // The start's own grip, left of the end's, is still the marker's on
    // its head (a drag there scrubs), and the start's below it.
    let start = at_of(20200.0, 24000);
    let head = Point::new(start.x - 4.0, 4.0);
    let scrub = run(r, head, drag(head, &[-10.0, -20.0]));
    assert!(!seeks(&scrub).is_empty(), "{scrub:?}");
    let below = Point::new(start.x - 4.0, MID_Y);
    let moved = run(r, below, drag(below, &[-10.0, -20.0]));
    assert!(!starts(&moved).is_empty(), "{moved:?}");
}

#[test]
fn a_narrow_loop_whose_start_grip_shows_still_shrinks_from_the_end() {
    // 12 px wide: the end's handle covers part of the start's, not its grip.
    let ms = 12.0 / f64::from(LANE_W) * TIMELINE_MS as f64;
    let r = ruler(0, TIMELINE_MS, 5000, (5000.0 + ms).round() as i64);
    let from = at(5000.0 + ms);
    let messages = run(r, from, drag(from, &[-2.0, -3.0]));
    assert!(!ends(&messages).is_empty(), "{messages:?}");
    assert!(starts(&messages).is_empty());
}

#[test]
fn a_two_finger_trackpad_swipe_over_a_loop_handle_leaves_it() {
    // iced delivers the swipe as wheel scrolls (a pan-zoom gesture's),
    // never as a button drag.
    use crate::ui::core::widgets::pan_zoom::testing as pan_zoom;

    let mut ui = pump(ruler(0, TIMELINE_MS, 2000, 8000));
    ui.point_at(at(8000.0));
    let swipe = pan_zoom::swipe(&[(-40.0, 0.0), (-120.0, 0.0)], iced::time::Instant::now());
    pan_zoom::simulate(&mut ui, swipe);
    let messages: Vec<Message> = ui.into_messages().collect();
    assert!(messages.is_empty(), "{messages:?}");
}

#[test]
fn a_mouse_drag_still_moves_the_loop_edge() {
    let from = at(8000.0);
    let messages = run(
        ruler(0, TIMELINE_MS, 2000, 8000),
        from,
        drag(from, &[-30.0, -30.0]),
    );
    assert!(!ends(&messages).is_empty(), "{messages:?}");
    assert!(*ends(&messages).last().unwrap() < 8000);
}

#[test]
fn a_slow_drag_at_deep_zoom_moves_the_edge_as_far_as_the_pointer() {
    // Each tick added its own rounded delta: at about 1.3 ms per px a quarter
    // pixel rounds to nothing, so the handle never moved.
    const VIEW_MS: i64 = 1000;
    let from = at_of(500.0, VIEW_MS);
    let mut steps = vec![4.0]; // past the drag slop
    steps.extend(std::iter::repeat_n(0.25, 240));
    let messages = run(ruler(7500, VIEW_MS, 2000, 8000), from, drag(from, &steps));
    let e = ends(&messages);
    let moved = e.last().unwrap() - 8000;
    let expected = 64.0 / f64::from(LANE_W) * VIEW_MS as f64;
    assert!(
        (moved as f64 - expected).abs() <= 2.0,
        "{moved} vs {expected}"
    );
}

// The edge's drag began where it won over a tap, its first move swallowed:
// the handle then trailed the pointer by that move for the whole drag (at a
// steady pace, one move behind). It takes the whole travel since the press.
#[test]
fn a_loop_handle_stays_under_the_pointer_from_its_drags_first_move() {
    let r = ruler(0, TIMELINE_MS, 2000, 8000);
    let ms = |from: f64, px: f32| (from + f64::from(px / LANE_W) * TIMELINE_MS as f64).round();
    let end = at(8000.0);
    let messages = run(r, end, drag(end, &[-30.0, -30.0, -30.0]));
    let expected: Vec<i64> = [-30.0, -60.0, -90.0]
        .iter()
        .map(|px| ms(8000.0, *px) as i64)
        .collect();
    assert_eq!(ends(&messages), expected, "{messages:?}");
    // A click that wobbles moves no edge: it seeks, as a click there does.
    let messages = run(
        ruler(0, TIMELINE_MS, 2000, 8000),
        end,
        drag(end, &[2.0, 1.0, -3.0, 2.0]),
    );
    assert!(ends(&messages).is_empty(), "{messages:?}");
    assert_eq!(seeks(&messages).len(), 1, "{messages:?}");
    let start = at(2000.0);
    let messages = run(r, start, drag(start, &[25.0, 25.0]));
    let expected: Vec<i64> = [25.0, 50.0]
        .iter()
        .map(|px| ms(2000.0, *px) as i64)
        .collect();
    assert_eq!(starts(&messages), expected, "{messages:?}");
}

// ------------------------------------------------------------------ the body

#[test]
fn a_drag_on_the_body_scrubs_from_its_first_move() {
    // Each move seeks to where the pointer is, clamped to the view, the one
    // that wins the drag too: a quick flick has no other.
    let from = at(4000.0);
    let messages = run(
        ruler(0, TIMELINE_MS, 0, TIMELINE_MS),
        from,
        drag(from, &[10.0, 20.0, 2000.0]),
    );
    let s = seeks(&messages);
    let on = |px: f64| (4000.0 + px / f64::from(LANE_W) * TIMELINE_MS as f64).round() as i64;
    assert_eq!(s, vec![on(10.0), on(30.0), TIMELINE_MS], "{messages:?}");
}

#[test]
fn a_press_that_strays_up_or_down_is_neither_a_tap_nor_a_scrub() {
    let from = at(4000.0);
    let mut ui = pump(ruler(0, TIMELINE_MS, 0, TIMELINE_MS));
    ui.point_at(from);
    let _ = hand_in(
        &mut ui,
        [
            press(),
            move_to(Point::new(from.x, from.y + 30.0)),
            release(),
        ],
    );
    assert!(ui.into_messages().next().is_none());
}

// A song 1:31 long has its end's line through "1:30".
#[test]
fn the_songs_end_stops_clear_of_a_ticks_label() {
    use crate::ui::song_practice_detail::widgets::live_ui::LiveUi;
    let size = Size::new(SCREEN_W, RULER_HEIGHT);
    let ending = |song_end_ms: i64| {
        let ruler = RulerBar {
            song_end_ms,
            ..not_looping(0, 0)
        };
        LiveUi::new(size).snapshot(container(ruler_bar(ruler)).width(SCREEN_W))
    };
    let none = ending(0);
    let left = TIMELINE_H_MARGIN + TRACK_HEADER_W;
    // The rows the line of a song ending at `x` in the ticks is drawn in.
    let drawn = |x: f32| -> Vec<usize> {
        let ruler = ending((x / LANE_W * TIMELINE_MS as f32).round() as i64);
        let col = (left + x) as usize;
        let differs =
            |y: &usize| (col - 1..=col + 1).any(|col| ruler.pixel(col, *y) != none.pixel(col, *y));
        // Its last row is the hairline under the ruler.
        (0..RULER_HEIGHT as usize - 1).filter(differs).collect()
    };
    // Through "0:00", 4.5 px right of its tick and 7 to 19 px down.
    let through = drawn(12.0);
    assert!(through.contains(&2) && through.contains(&24), "{through:?}");
    assert!(!through.iter().any(|y| (6..20).contains(y)), "{through:?}");
    // Clear of it, all the way down.
    assert_eq!(
        drawn(60.0),
        (0..RULER_HEIGHT as usize - 1).collect::<Vec<_>>()
    );
}

// At high zoom the loop's edge ran through a tick's label ("0:20.4"): the
// label is drawn over it now, and its glyphs stay whole.
#[test]
fn a_ticks_label_draws_over_a_loop_edge() {
    use crate::ui::song_practice_detail::widgets::live_ui::LiveUi;
    let size = Size::new(SCREEN_W, RULER_HEIGHT);
    let view = |end_ms: i64| container(ruler_bar(ruler(0, TIMELINE_MS, 0, end_ms))).width(SCREEN_W);
    let edge = LOOP_EDGE.into_rgba8();
    let left = TIMELINE_H_MARGIN + TRACK_HEADER_W;
    // The "0:00" label: 4.5 px right of its tick, 10 px type from 7 px down.
    let covered = (left as usize + 6..left as usize + 20).any(|col| {
        let ms = ((col as f32 + 0.5 - left) / LANE_W * TIMELINE_MS as f32).round() as i64;
        let frame = LiveUi::new(size).snapshot(view(ms));
        (8..17).any(|y| {
            let px = frame.pixel(col, y);
            (0..3).any(|i| px[i].abs_diff(edge[i]) > 24)
        })
    });
    assert!(covered, "a glyph over the edge somewhere across the label");
}

#[test]
fn with_no_span_the_ruler_takes_no_input() {
    let messages = run(ruler(0, 0, 0, 0), at(0.0), vec![press(), release()]);
    assert!(messages.is_empty());
}

#[test]
fn a_click_on_the_header_corner_is_not_the_ruler() {
    let messages = run(
        ruler(0, TIMELINE_MS, 2000, 8000),
        Point::new(TIMELINE_H_MARGIN + 100.0, MID_Y),
        vec![press(), release()],
    );
    assert!(messages.is_empty());
}

#[test]
fn the_ruler_draws_in_every_state() {
    for r in [
        ruler(0, TIMELINE_MS, 2000, 8000),
        ruler(0, 0, 0, 0),
        // A loop overflowing the view on both sides.
        ruler(3000, 1000, 0, TIMELINE_MS),
        RulerBar {
            position: Duration::from_millis(5000),
            loop_enabled: false,
            ..ruler(0, TIMELINE_MS, 6000, 2000)
        },
    ] {
        let mut ui = pump(r);
        ui.snapshot(&crate::ui::core::theme::app_theme())
            .expect("snapshot");
    }
}

// ----------------------------------------------------------------- geometry

#[test]
fn a_time_maps_onto_the_ticks_and_back() {
    let w = f64::from(LANE_W);
    assert_eq!(x_of(7500, 7500, 1000, w), 0.0);
    assert!((x_of(8000, 7500, 1000, w) - w / 2.0).abs() < 1e-9);
    // Off the view on either side: unclamped.
    assert!(x_of(0, 7500, 1000, w) < 0.0);
    assert_eq!(ms_at(w / 2.0, 7500, 1000, w), 8000);
    // Clamped to the view, and rounded half away from zero.
    assert_eq!(ms_at(-50.0, 7500, 1000, w), 7500);
    assert_eq!(ms_at(w + 50.0, 7500, 1000, w), 8500);
    assert_eq!(ms_at(1.0, 0, 3, 2.0), 2);
}

#[test]
fn the_band_is_clamped_to_the_view_and_tinted_by_the_loop_state() {
    assert_eq!(loop_fill(-40.0, 900.0, 564.0), (0.0, 564.0));
    assert_eq!(loop_fill(10.0, 20.0, 564.0), (10.0, 20.0));
    // An accent band while it loops; nothing otherwise.
    assert!((loop_fill_color(true).a - 0.16).abs() < 1e-6);
    assert_eq!(loop_fill_color(false).a, 0.0);
}

#[test]
fn the_end_handle_lies_over_the_start_handle() {
    let w = 564.0;
    assert_eq!(handle_at(100.0, w, 100.0, 104.0), Some(Edge::End));
    assert_eq!(handle_at(93.0, w, 100.0, 104.0), Some(Edge::Start));
    assert_eq!(handle_at(120.0, w, 100.0, 104.0), None);
    // Only inside the ruler: the start handle at 0 is half off it.
    assert_eq!(handle_at(-3.0, w, 0.0, 300.0), None);
    assert_eq!(handle_at(3.0, w, 0.0, 300.0), Some(Edge::Start));
    assert!(end_takes_leftward(100.0, 107.9));
    assert!(!end_takes_leftward(100.0, 112.0));
}

#[test]
fn a_handle_drag_adds_the_whole_distance_not_each_rounded_tick() {
    let ms_per_px = 1000.0 / 564.0;
    let mut dx = 0.0;
    let mut last = 8000;
    for _ in 0..240 {
        dx += 0.25;
        last = dragged_edge_ms(8000, dx, ms_per_px);
    }
    assert_eq!(last, 8000 + (60.0 * ms_per_px).round() as i64);
    // Rounding each quarter pixel on its own would never have moved it.
    assert_eq!((0.25f64 * ms_per_px).round(), 0.0);
}

// A key took the playhead to a whole second (⇧: to a multiple of ten): while
// the song played, ← went to the start of the second it was in and never past
// it.
#[test]
fn the_keys_go_back_past_the_second_that_plays() {
    use crate::ui::core::widgets::focus_ring::testing::{key, shift};
    use crate::ui::core::widgets::focus_traversal::{page_scope, testing::Window};
    use iced::keyboard::key::Named;
    use std::cell::Cell;

    let position = Cell::new(4_300);
    let mut window = Window::new(Size::new(SCREEN_W, 100.0), || {
        page_scope(ruler_bar(RulerBar {
            position: Duration::from_millis(position.get()),
            song_end_ms: 60_000,
            ..not_looping(0, 60_000)
        }))
    });
    window.does(key(Named::Tab));
    // Pressed twice a second as it plays on.
    let mut went = Vec::new();
    for _ in 0..3 {
        let to = seeks(&window.does(key(Named::ArrowLeft)))[0];
        went.push(to);
        position.set(u64::try_from(to).unwrap() + 500);
    }
    assert!(went[1] < went[0] && went[2] < went[1], "{went:?}");
    // On by about a second, not by what is left of this one.
    position.set(4_900);
    let on = seeks(&window.does(key(Named::ArrowRight)))[0];
    assert!(on >= 5_500, "{on}");
    position.set(31_000);
    let back = seeks(&window.does(shift(Named::ArrowLeft)))[0];
    assert!(back <= 25_000, "{back}");
}
