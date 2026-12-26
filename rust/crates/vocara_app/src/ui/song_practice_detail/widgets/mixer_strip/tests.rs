// The mixer desk on screen, headless: Dart's mixer_strip_test, the desk's
// part of kept_subtree_fresh_build_test (callbacks of kept strips, faders
// keeping their drag when strips come and go) and of playhead_repaint_test
// (a fader tick redraws its own strip alone).

use std::sync::Arc;

use iced::{Point, Rectangle, Size};
use iced_test::selector::{Candidate, Target};
use iced_test::Simulator;
use vocara_model::models::audio_fx::TrackFx;
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::fx_bus::FxBus;

use crate::ui::song_practice_detail::widgets::track_context_menu::{
    argb, DELETE_BUS, DELETE_TAKE, MAIN_OUTPUT, RENAME, UNFED_BUS,
};
use crate::ui::song_practice_detail::widgets::track_row::take_color;
use vocara_model::util::dart_date_time::DateTime;

use super::*;
use crate::ui::core::widgets::pan_zoom::testing as pan_zoom;
use crate::ui::song_practice_detail::widgets::mixer_shared::testing::*;
use crate::ui::song_practice_detail::widgets::mixer_shared::MENU_MAX_WIDTH;

fn take(n: usize) -> Arc<AudioTrack> {
    Arc::new(AudioTrack::new(
        format!("t{n}"),
        AudioTrackKind::Vocal,
        format!("Take {n}"),
        DateTime::local_ymd(2026, 1, 1),
    ))
}

fn takes(range: std::ops::Range<usize>) -> Vec<Arc<AudioTrack>> {
    range.map(take).collect()
}

fn fx_bus(id: &str, name: &str) -> Arc<FxBus> {
    Arc::new(FxBus::new(id, name, TrackFx::flat()))
}

/// The desk as the bottom dock shows it, the master at 0.8 (its dB field
/// "−1.9" apart from the takes' "0.0").
fn desk<'a>(
    tracks: &'a [Arc<AudioTrack>],
    buses: &'a [Arc<FxBus>],
    effects: bool,
) -> MixerStrip<'a> {
    MixerStrip {
        supports_effects: effects,
        master_volume: 0.8,
        ..MixerStrip::new(tracks, buses)
    }
}

/// The master's dB field.
const MASTER_DB: &str = "\u{2212}1.9";

/// The fader canvas (its column and its `meters` meters) between a knob's
/// value label and a dB field: 10 px under the label (the knob slot's 6 px
/// and the fader slot's 4), 16 px over the field (the slot's 6 px over its
/// 20 px box), centred on the strip.
fn fader_between(label: Rectangle, field: Rectangle, meters: usize) -> Rectangle {
    let top = label.y + label.height + 10.0;
    let bottom = field.center_y() - 10.0 - 6.0;
    let width = fader_meters_width(meters);
    Rectangle::new(
        Point::new(label.center_x() - width / 2.0, top),
        Size::new(width, bottom - top),
    )
}

/// The point on a fader canvas's column at `dy` from its top.
fn on_column(fader: Rectangle, dy: f32) -> Point {
    Point::new(fader.x + FADER_WIDTH / 2.0, fader.y + dy)
}

/// The `n`-th take strip's fader box.
fn take_fader(ui: &mut Simulator<'_, Message>, n: usize) -> Rectangle {
    let label = text_at(ui, "C", n).expect("the pan label");
    let field = text_at(ui, "0.0", n).expect("the dB field");
    fader_between(label, field, 2)
}

/// The `n`-th bus strip's fader box.
fn bus_fader(ui: &mut Simulator<'_, Message>, n: usize, field: &str) -> Rectangle {
    let label = text_at(ui, "C", n).expect("the pan label");
    let field = text_at(ui, field, n).expect("the dB field");
    fader_between(label, field, 2)
}

/// The text reading `label` nearest `x` across.
fn text_near(ui: &mut Simulator<'_, Message>, label: &str, x: f32) -> Rectangle {
    (0..)
        .map_while(|n| text_at(ui, label, n))
        .min_by(|a, b| {
            (a.center_x() - x)
                .abs()
                .total_cmp(&(b.center_x() - x).abs())
        })
        .unwrap_or_else(|| panic!("{label} is not on the desk"))
}

/// The master strip's fader box: under its name (a 26 px row under the
/// 3 px cap) and the room a take's buttons and knob take, over its field.
fn master_fader(ui: &mut Simulator<'_, Message>) -> Rectangle {
    let field = text_at(ui, MASTER_DB, 0).expect("the master's field");
    let title = text_near(ui, "Master", field.center_x());
    let top = title.center_y() + 13.0 + BUTTONS_AND_KNOB + 4.0;
    let bottom = field.center_y() - 10.0 - 6.0;
    let width = fader_meters_width(2);
    Rectangle::new(
        Point::new(field.center_x() - width / 2.0, top),
        Size::new(width, bottom - top),
    )
}

/// A strip's step across the desk: its width and its gap.
const STEP: f32 = STRIP_WIDTH + STRIP_GAP;

fn volumes(messages: &[Message]) -> Vec<(String, f64)> {
    messages
        .iter()
        .filter_map(|m| match m {
            Message::SetTrackVolumeLive { id, volume } => Some((id.clone(), *volume)),
            _ => None,
        })
        .collect()
}

fn count_of(messages: &[Message], message: &Message) -> usize {
    messages.iter().filter(|m| *m == message).count()
}

// ------------------------------------------------------------- the layout

// Regression guard: an earlier fix wrapped the strip columns in
// IntrinsicHeight, and every layout threw. The desk lays out at a normal
// AND a squeezed height, and its faders work at both.
#[test]
fn the_desk_lays_out_and_the_fader_works_at_a_normal_dock_height() {
    let tracks = takes(1..2);
    let size = Size::new(600.0, 400.0);
    let mut ui = simulator(size, desk(&tracks, &[], false).view());
    // Tall enough: the plain column — the fader fills what the fixed rows
    // leave, well past the squeezed fallback's 120.
    let fader = take_fader(&mut ui, 0);
    assert!(fader.height > SQUEEZED_FADER_HEIGHT + 40.0, "{fader:?}");
    // The dB field sits over the strip's 30 px output row, at the desk's
    // inner bottom.
    let field = text_at(&mut ui, "0.0", 0).expect("the dB field");
    assert!((field.center_y() - (400.0 - 10.0 - 30.0 - 10.0)).abs() < 1.0);
    // The fader is live: dragging it reports volume ticks.
    let c = on_column(fader, fader.height / 2.0);
    drive(
        &mut ui,
        &drag_steps(
            c,
            &[Point::new(c.x, c.y - 20.0), Point::new(c.x, c.y - 40.0)],
        ),
    );
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(!volumes(&messages).is_empty());
    assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 1);
}

#[test]
fn a_squeezed_desk_scrolls_per_strip_and_the_fader_still_works() {
    // 230 − the desk's padding (20) − the strip's cap (3) = 207 inner px:
    // below the threshold, so the scrolling fallback kicks in.
    let tracks = takes(1..2);
    let size = Size::new(600.0, 230.0);
    let mut ui = simulator(size, desk(&tracks, &[], false).view());
    let fader = take_fader(&mut ui, 0);
    assert!(
        (fader.height - SQUEEZED_FADER_HEIGHT).abs() < 0.5,
        "{fader:?}"
    );
    // The master strip is squeezed too.
    let master = master_fader(&mut ui);
    assert!((master.height - SQUEEZED_FADER_HEIGHT).abs() < 0.5);
    // The fixed-height fader inside the scroll view is interactive.
    let c = on_column(fader, fader.height / 2.0);
    drive(&mut ui, &drag_steps(c, &[Point::new(c.x, c.y - 30.0)]));
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(!volumes(&messages).is_empty());
}

#[test]
fn a_severely_squeezed_desk_still_lays_out() {
    let tracks = takes(1..2);
    let mut ui = simulator(Size::new(600.0, 80.0), desk(&tracks, &[], false).view());
    assert!(text_at(&mut ui, "Take 1", 0).is_some());
    assert!(text_at(&mut ui, MASTER_DB, 0).is_some());
}

#[test]
fn the_squeeze_threshold_is_the_tallest_strips_fixed_rows_plus_travel() {
    // Inner height = dock − 20 (desk padding) − 3 (the strip's cap).
    let inner = |dock: f32| dock - 23.0;
    assert!(inner(400.0) >= STRIP_MIN_CONTENT_HEIGHT);
    assert!(inner(230.0) < STRIP_MIN_CONTENT_HEIGHT);
    assert!(inner(238.0) >= STRIP_MIN_CONTENT_HEIGHT);
    // The fixed rows: cap, name, buttons, knob, the fader's padding, the
    // field and the output; plus 56 px of travel.
    let fixed = 3.0 + 26.0 + 26.0 + (26.0 + 2.0 + 10.0 + 6.0) + 10.0 + 20.0 + 30.0;
    assert_eq!(STRIP_MIN_CONTENT_HEIGHT, fixed + 56.0);
}

#[test]
fn the_dock_at_its_least_mixer_height_shows_whole_strips() {
    use crate::ui::song_practice_detail::view_model::analysis_cache::MIXER_MIN_DOCK_HEIGHT;
    // The dock's floor on the Mixer is exactly the squeeze threshold: the
    // desk's padding and a strip's cap round the strip's least content.
    let least = MIXER_MIN_DOCK_HEIGHT as f32;
    let inner = least - DESK_PADDING.top - DESK_PADDING.bottom - 3.0;
    assert_eq!(inner, STRIP_MIN_CONTENT_HEIGHT);
    // There the strips are whole columns, their faders filling the room
    // left (no strip scrolling on its own), and their dB fields show.
    let tracks = takes(1..3);
    let mut ui = simulator(Size::new(900.0, least), desk(&tracks, &[], false).view());
    let fader = take_fader(&mut ui, 0);
    assert!(fader.height >= 50.0, "{fader:?}");
    assert!(
        (fader.height - SQUEEZED_FADER_HEIGHT).abs() > 0.5,
        "{fader:?}"
    );
    let field = text_at(&mut ui, "0.0", 1).expect("the second take's dB field");
    assert!(field.y + field.height <= least, "{field:?}");
}

#[test]
fn an_empty_desk_says_so() {
    let mut ui = simulator(Size::new(600.0, 300.0), MixerStrip::new(&[], &[]).view());
    assert!(text_at(&mut ui, "No tracks yet", 0).is_some());
    assert!(text_at(&mut ui, "Master", 0).is_none());
}

/// On the native engine an empty desk keeps the input strip: the record gain
/// and the monitor level are set there before the first take.
#[test]
fn an_empty_desk_on_the_effects_engine_keeps_the_input_strip() {
    let desk = MixerStrip {
        supports_effects: true,
        ..MixerStrip::new(&[], &[])
    };
    let mut ui = simulator(Size::new(900.0, 400.0), desk.view());
    assert!(text_at(&mut ui, "Input", 0).is_some());
    assert!(text_at(&mut ui, "Master", 0).is_some());
    assert!(text_at(&mut ui, "No tracks yet", 0).is_none());
}

#[test]
fn the_effects_engine_adds_the_mic_strip_the_buses_and_plus_bus() {
    let tracks = takes(1..2);
    let buses = vec![fx_bus("b1", "Verb")];
    let mut ui = simulator(
        Size::new(1200.0, 400.0),
        desk(&tracks, &buses, false).view(),
    );
    assert!(text_at(&mut ui, "Input", 0).is_none());
    assert!(text_at(&mut ui, "Verb", 0).is_none());
    assert!(text_at(&mut ui, ADD_BUS_LABEL, 0).is_none());
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&tracks, &buses, true).view());
    assert!(text_at(&mut ui, "Input", 0).is_some());
    assert!(text_at(&mut ui, "Verb", 0).is_some());
    assert!(text_at(&mut ui, ADD_BUS_LABEL, 0).is_some());
}

// An empty song's desk had two dividers side by side, the takes' group
// between them empty.
#[test]
fn one_divider_stands_between_two_groups_whichever_are_there() {
    use crate::ui::song_practice_detail::widgets::live_ui::LiveUi;
    let takes = takes(1..3);
    let buses = vec![fx_bus("b1", "Verb"), fx_bus("b2", "Echo")];
    let size = Size::new(1400.0, 400.0);
    let rgba = |color: Color| color.into_rgba8();
    let dividers = |tracks: &[Arc<AudioTrack>], buses: &[Arc<FxBus>]| {
        let frame = LiveUi::new(size).snapshot(desk(tracks, buses, true).view());
        // A 1 px line of the divider's colour on the desk, down the strips'
        // whole height.
        (1..size.width as usize - 1)
            .filter(|&x| {
                [40, 150, 300, 370].iter().all(|&y| {
                    frame.pixel(x, y) == rgba(Studio::BORDER)
                        && frame.pixel(x - 1, y) == rgba(DESK)
                        && frame.pixel(x + 1, y) == rgba(DESK)
                })
            })
            .count()
    };
    assert_eq!(
        dividers(&takes, &buses),
        3,
        "input | takes | buses | master"
    );
    assert_eq!(dividers(&takes, &[]), 2, "input | takes | master");
    assert_eq!(dividers(&[], &buses), 2, "input | buses | master");
    assert_eq!(dividers(&[], &[]), 1, "input | master");
}

// ------------------------------------------------------------ the faders

fn one_take() -> Vec<Arc<AudioTrack>> {
    takes(0..1)
}

const STRIP: Size = Size::new(600.0, 400.0);

#[test]
fn a_click_on_a_fader_sets_and_saves_the_level() {
    let tracks = one_take();
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    let fader = take_fader(&mut ui, 0);
    ui.point_at(on_column(fader, FADER_PAD + 20.0));
    let _ = ui.simulate([press(), release()]);
    let messages: Vec<_> = ui.into_messages().collect();
    let v = volumes(&messages);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].0, "t0");
    assert!((v[0].1 - vertical_fader_value(FADER_PAD + 20.0, fader.height)).abs() < 1e-3);
    assert_eq!(messages.last(), Some(&Message::CommitTrackVolume));
    assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 1);
}

// The tap is cancelled when the drag wins, and saving there too wrote the
// level mid-drag on top of the drag's own save at its end.
#[test]
fn a_held_press_that_turns_into_a_drag_saves_once() {
    let tracks = one_take();
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    let c = {
        let f = take_fader(&mut ui, 0);
        on_column(f, f.height / 2.0)
    };
    drive(
        &mut ui,
        &[
            (c, press()),
            (
                Point::new(c.x, c.y - 30.0),
                move_to(Point::new(c.x, c.y - 30.0)),
            ),
            (
                Point::new(c.x, c.y - 40.0),
                move_to(Point::new(c.x, c.y - 40.0)),
            ),
        ],
    );
    ui.point_at(Point::new(c.x, c.y - 40.0));
    let _ = ui.simulate([release()]);
    let messages: Vec<_> = ui.into_messages().collect();
    let v = volumes(&messages);
    assert_eq!(v.len(), 3);
    assert!(v[2].1 > v[0].1, "up is louder");
    assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 1);
    assert_eq!(messages.last(), Some(&Message::CommitTrackVolume));
}

#[test]
fn a_press_that_slips_sideways_before_its_drag_saves_once() {
    let tracks = one_take();
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    let c = {
        let f = take_fader(&mut ui, 0);
        on_column(f, f.height / 2.0)
    };
    drive(
        &mut ui,
        &drag_steps(
            c,
            &[
                Point::new(c.x + 20.0, c.y),
                Point::new(c.x + 20.0, c.y - 20.0),
                Point::new(c.x + 20.0, c.y - 30.0),
            ],
        ),
    );
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 1);
}

#[test]
fn a_two_finger_trackpad_swipe_over_a_strip_moves_nothing() {
    // The swipe scrolls the desk; it must not also move (and save) the
    // fader or knob it crosses.
    let tracks = one_take();
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    let fader = {
        let f = take_fader(&mut ui, 0);
        on_column(f, f.height / 2.0)
    };
    let knob = text_at(&mut ui, "C", 0).expect("the knob's label");
    let knob = Point::new(knob.center_x(), knob.y - 15.0);
    for at in [fader, knob] {
        ui.point_at(at);
        let swipe = pan_zoom::swipe(&[(30.0, -40.0), (60.0, -80.0)], iced::time::Instant::now());
        pan_zoom::simulate(&mut ui, swipe);
    }
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(messages.is_empty(), "{messages:?}");
}

// With a dozen takes the buses and the master lay out of sight to the right,
// and nothing said that they were there.
#[test]
fn a_desk_whose_strips_go_on_out_of_sight_has_a_bar_that_reaches_the_master() {
    use crate::ui::core::widgets::animated::testing::{near, Frames as Window};
    let buses = [fx_bus("b", "Hall")];
    // In the desk's padding, under the strips.
    let bar = Point::new(24.0, STRIP.height - 6.0);
    let shown = |takes: &[Arc<AudioTrack>]| {
        let mut window = Window::new(STRIP);
        window.frame(desk(takes, &buses, true).view(), &[], Instant::now());
        !near(window.pixel(bar), DESK)
    };
    assert!(!shown(&takes(0..1)), "they all fit");
    let twelve = takes(0..12);
    assert!(shown(&twelve));

    let mut ui = simulator(STRIP, desk(&twelve, &buses, true).view());
    let in_sight = |ui: &mut Simulator<'_, Message>| {
        let field = ui.find(nth(MASTER_DB, 0)).expect("in the tree");
        field.visible_bounds().is_some()
    };
    assert!(!in_sight(&mut ui));
    let end = Point::new(STRIP.width, bar.y);
    drive(&mut ui, &drag_steps(bar, &[end]));
    assert!(in_sight(&mut ui), "dragged to its end");
    assert!(ui.into_messages().next().is_none(), "and it sets nothing");
}

#[test]
fn a_strip_fader_scrolled_away_mid_drag_still_saves_its_level() {
    // A sideways scroll during the drag moves the strip out of view; the
    // release still ends its drag, and saves once.
    let tracks = takes(0..30);
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    let c = {
        let f = take_fader(&mut ui, 0);
        on_column(f, f.height / 2.0)
    };
    drive(
        &mut ui,
        &[
            (c, press()),
            (
                Point::new(c.x, c.y - 30.0),
                move_to(Point::new(c.x, c.y - 30.0)),
            ),
            (
                Point::new(c.x, c.y - 40.0),
                move_to(Point::new(c.x, c.y - 40.0)),
            ),
            (Point::new(300.0, 200.0), swipe(-2500.0, 0.0)),
        ],
    );
    let first = ui.find(nth("Take 0", 0)).expect("still in the tree");
    assert!(first.visible_bounds().is_none(), "scrolled out of view");
    ui.point_at(Point::new(300.0, 200.0));
    let _ = ui.simulate([release()]);
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(!volumes(&messages).is_empty());
    assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 1);
}

#[test]
fn the_fader_maps_its_travel_linearly_and_clamps() {
    // The cap's half height at each end; the top of the travel is unity.
    assert_eq!(FADER_PAD, 6.0);
    assert_eq!(vertical_fader_value(FADER_PAD, 216.0), 1.0);
    assert_eq!(vertical_fader_value(216.0 - FADER_PAD, 216.0), 0.0);
    assert!((vertical_fader_value(108.0, 216.0) - 0.5).abs() < 1e-12);
    assert_eq!(vertical_fader_value(-30.0, 216.0), 1.0);
    assert_eq!(vertical_fader_value(400.0, 216.0), 0.0);
    // Laid out under 2 × the pad (a master strip squeezed to nothing): the
    // span holds at 1 px instead of flipping the clamp.
    assert_eq!(vertical_fader_value(6.5, 10.0), 0.5);
    assert_eq!(vertical_fader_value(0.0, 0.5), 1.0);
    // The cap's centre is where the level reads.
    for v in [0.0, 0.3, 0.5, 1.0] {
        let y = vertical_fader_y(v, 216.0);
        assert!((vertical_fader_value(y, 216.0) - v).abs() < 1e-6, "{v}");
    }
}

/// A take at `volume`.
fn take_at(volume: f64) -> Vec<Arc<AudioTrack>> {
    vec![Arc::new(AudioTrack {
        volume,
        ..(*take(0)).clone()
    })]
}

#[test]
fn a_press_on_the_cap_holds_it_where_it_was_grabbed() {
    let tracks = take_at(0.5);
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    let fader = bus_fader(&mut ui, 0, &strip_db(0.5));
    let cap = vertical_fader_y(0.5, fader.height);
    assert_eq!(cap_grab(cap + 4.0, 0.5, fader.height), Some(4.0));
    assert_eq!(cap_grab(cap + 30.0, 0.5, fader.height), None);
    // Pressed 4 px below the cap's centre: the level stays; 24 px up from
    // there, 20 past a click's 4, it reads the cap 20 px up.
    let at = on_column(fader, cap + 4.0);
    drive(&mut ui, &drag_steps(at, &[Point::new(at.x, at.y - 24.0)]));
    let messages: Vec<_> = ui.into_messages().collect();
    let v = volumes(&messages);
    assert_eq!(v.len(), 1, "the press alone moved nothing: {v:?}");
    let expected = vertical_fader_value(cap - 20.0, fader.height);
    assert!((v[0].1 - expected).abs() < 1e-3, "{v:?} vs {expected}");
    assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 1);
    // A click on the cap, unmoved, neither changes nor saves the level.
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    ui.point_at(on_column(fader, cap - 3.0));
    let _ = ui.simulate([press(), release()]);
    assert!(ui.into_messages().next().is_none());
    // Off the cap, a press still sets the level where it lands.
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    ui.point_at(on_column(fader, cap + 40.0));
    let _ = ui.simulate([press(), release()]);
    let messages: Vec<_> = ui.into_messages().collect();
    let v = volumes(&messages);
    assert!((v[0].1 - vertical_fader_value(cap + 40.0, fader.height)).abs() < 1e-3);
    assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 1);
}

// A slow drag did nothing for the 4 px of a click and then jumped by them:
// a fader went from -20 to -22.4 dB, and 1 dB down took going past it and
// back.
#[test]
fn a_slow_drag_goes_on_from_where_the_fader_and_the_monitor_knob_stand() {
    use crate::ui::core::widgets::gesture::testing::assert_goes_on;
    let along = |at: Point, path: &[iced::Vector]| {
        let path: Vec<_> = path.iter().map(|&by| at + by).collect();
        drag_steps(at, &path)
    };
    for (value, far) in [(0.2, 30), (0.5, 100), (0.8, 30)] {
        let tracks = take_at(value);
        let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
        let fader = bus_fader(&mut ui, 0, &strip_db(value));
        let (at, on) = (vertical_fader_y(value, fader.height), 3.0);
        let per_px =
            vertical_fader_value(at - 1.0, fader.height) - vertical_fader_value(at, fader.height);
        let up = iced::Vector::new(0.0, -1.0);
        assert_goes_on(value, up, per_px, far, |path| {
            let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
            drive(&mut ui, &along(on_column(fader, at + on), path));
            let messages: Vec<_> = ui.into_messages().collect();
            volumes(&messages).into_iter().map(|(_, v)| v).collect()
        });
    }
    let tracks = one_take();
    for (value, reading) in [(0.3, "30%"), (0.5, "50%"), (0.7, "70%")] {
        let desk = MixerStrip {
            mic: MicInput {
                monitor_gain: value,
                ..MicInput::default()
            },
            ..desk(&tracks, &[], true)
        };
        let across = iced::Vector::new(1.0, 0.0);
        assert_goes_on(value, across, 1.0 / LEVEL_DRAG_PIXELS, 50, |path| {
            let mut ui = simulator(STRIP, desk.view());
            let at = monitor_knob(&mut ui, reading);
            drive(&mut ui, &along(at, path));
            ui.into_messages()
                .filter_map(|m| match m {
                    Message::SetMonitorGainLive { gain } => Some(gain),
                    _ => None,
                })
                .collect()
        });
    }
}

#[test]
fn a_scrolled_strip_answers_as_at_rest() {
    use crate::ui::core::widgets::gesture::testing::assert_same_when_scrolled;
    let tracks = take_at(0.5);
    let desk = MixerStrip {
        mic: MicInput {
            monitor_gain: 0.5,
            ..MicInput::default()
        },
        ..desk(&tracks, &[], true)
    };
    let mut ui = simulator(STRIP, desk.view());
    let fader = bus_fader(&mut ui, 0, &strip_db(0.5));
    let on_cap = on_column(fader, vertical_fader_y(0.5, fader.height) + 1.0);
    let presses = [
        on_cap,
        Point::new(on_cap.x, on_cap.y + 60.0),
        monitor_knob(&mut ui, "50%"),
        monitor_knob(&mut ui, "C"),
    ];
    assert_same_when_scrolled(STRIP, &presses, || desk.view());
}

// Scrolled one notch, a pan knob went to hard left on 1 px of drag, and it was
// saved.
#[test]
fn a_pan_knob_of_a_desk_scrolled_sideways_goes_on_from_where_it_stands() {
    let tracks = takes(0..12);
    for (by, panned) in [
        (vec![1.0], vec![]),
        (vec![1.0, 3.0], vec![]),
        (vec![24.0], vec![0.25]),
        (vec![8.0, -44.0], vec![0.05, -0.6]),
    ] {
        let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
        ui.point_at(Point::new(300.0, 200.0));
        let _ = ui.simulate([swipe(-80.0, 0.0)]);
        // The third strip's, 80 px to the left of where it was laid out.
        let label = text_at(&mut ui, "C", 2).expect("the pan label");
        let over = 2.0 + PAN_KNOB_SIZE / 2.0;
        let knob = Point::new(label.center_x() - 80.0, label.y - over);
        let path: Vec<_> = by
            .iter()
            .map(|&dx| knob + iced::Vector::new(dx, 0.0))
            .collect();
        ui.point_at(knob);
        let _ = ui.simulate([press()]);
        for &to in &path {
            ui.point_at(to);
            let _ = ui.simulate([move_to(to)]);
        }
        let _ = ui.simulate([release()]);
        let messages: Vec<_> = ui.into_messages().collect();
        let pans: Vec<_> = messages
            .iter()
            .filter_map(|m| match m {
                Message::SetTrackPanLive { id, pan } if id == "t2" => Some(*pan),
                _ => None,
            })
            .collect();
        assert_eq!(pans.len(), panned.len(), "{by:?}: {messages:?}");
        for (pan, expected) in pans.iter().zip(&panned) {
            assert!((pan - expected).abs() < 1e-6, "{by:?}: {pans:?}");
        }
    }
}

// A knob goes by how far the pointer moved over it: a scroll that slid it on
// under a held pointer would be taken for that.
#[test]
fn a_scroll_while_a_knob_is_held_does_not_move_it() {
    let tracks = takes(0..12);
    let desk = MixerStrip {
        mic: MicInput {
            monitor_gain: 0.5,
            ..MicInput::default()
        },
        ..desk(&tracks, &[], true)
    };
    for label in ["C", "50%"] {
        let mut ui = simulator(STRIP, desk.view());
        let knob = monitor_knob(&mut ui, label);
        let to = knob + iced::Vector::new(24.0, 0.0);
        let steps = [
            (knob, press()),
            (to, move_to(to)),
            (to, swipe(-80.0, 0.0)),
            (to, move_to(to)),
            (to, release()),
        ];
        drive(&mut ui, &steps);
        let sent: Vec<_> = ui.into_messages().collect();
        let values: Vec<_> = sent
            .iter()
            .filter_map(|m| match m {
                Message::SetTrackPanLive { pan, .. } => Some(*pan),
                Message::SetMonitorGainLive { gain } => Some(*gain),
                _ => None,
            })
            .collect();
        assert_eq!(values.len(), 2, "{label}: {sent:?}");
        assert_eq!(values[0], values[1], "{label}");
    }
}

#[test]
fn a_double_click_resets_a_fader_to_0_db() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
    let tracks = take_at(0.5);
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    let fader = bus_fader(&mut ui, 0, &strip_db(0.5));
    ui.point_at(on_column(fader, vertical_fader_y(0.5, fader.height)));
    // 400 ms apart on the clock the fader times its clicks by.
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let _ = handled_at(unhurried_tick(), || ui.simulate([press(), release()]));
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(
        messages,
        vec![
            Message::SetTrackVolumeLive {
                id: "t0".to_string(),
                volume: 1.0,
            },
            Message::CommitTrackVolume,
        ]
    );
    assert_eq!(fader_db(1.0), "0.0");
    // The master's too.
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    let master = master_fader(&mut ui);
    ui.point_at(on_column(master, master.height - FADER_PAD));
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(messages.contains(&Message::SetMasterVolumeLive { gain: 1.0 }));
    assert_eq!(messages.last(), Some(&Message::CommitMasterVolume));
}

// Two clicks on a fader 6 to 24 px apart, the second to correct the first,
// put it at 0 dB, its loudest. So did a click on its cap, then a drag of it,
// which went on from there.
#[test]
fn two_clicks_apart_on_a_fader_or_a_click_then_a_drag_reset_nothing() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
    let tracks = take_at(0.8);
    let view = || desk(&tracks, &[], false);
    let mut ui = simulator(STRIP, view().view());
    let fader = bus_fader(&mut ui, 0, &strip_db(0.8));
    let cap = vertical_fader_y(0.8, fader.height);
    let low = cap + 30.0;
    for on in [7.0, 12.0, 18.0, 23.0] {
        let strip = view();
        let mut ui = simulator(STRIP, strip.view());
        ui.point_at(on_column(fader, low));
        let _ = handled_at(tick(), || ui.simulate([press(), release()]));
        ui.point_at(on_column(fader, low + on));
        let _ = handled_at(unhurried_tick(), || ui.simulate([press(), release()]));
        let messages: Vec<_> = ui.into_messages().collect();
        let set: Vec<f64> = volumes(&messages).iter().map(|v| v.1).collect();
        let at = |y: f32| vertical_fader_value(y, fader.height);
        assert_eq!(set.len(), 2, "{on} px on: {messages:?}");
        assert!((set[0] - at(low)).abs() < 1e-3, "{on} px on: {set:?}");
        assert!((set[1] - at(low + on)).abs() < 1e-3, "{on} px on: {set:?}");
        assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 2);
    }
    // A click on the cap that wobbles sets nothing.
    let at = on_column(fader, cap);
    let strip = view();
    let mut ui = simulator(STRIP, strip.view());
    let wobble = [Point::new(at.x, at.y + 3.0), at];
    drive(&mut ui, &drag_steps(at, &wobble));
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(volumes(&messages), [], "{messages:?}");
    assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 0);
    let strip = view();
    let mut ui = simulator(STRIP, strip.view());
    ui.point_at(at);
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let second = drag_steps(at, &[Point::new(at.x, at.y + 24.0)]);
    handled_at(unhurried_tick(), || drive(&mut ui, &second));
    let messages: Vec<_> = ui.into_messages().collect();
    let v = volumes(&messages);
    assert_eq!(v.len(), 1, "{messages:?}");
    let expected = vertical_fader_value(cap + 20.0, fader.height);
    assert!((v[0].1 - expected).abs() < 1e-3, "{v:?} vs {expected}");
    assert_eq!(count_of(&messages, &Message::CommitTrackVolume), 1);
}

// ------------------------------------------ strips keep their own drag

// Matched by position, the master strip's fader was rebuilt from scratch
// whenever a take or bus came or went: a master drag stopped following the
// pointer as an import landed.
#[test]
fn the_master_fader_keeps_its_drag_as_takes_come_and_go() {
    let size = Size::new(900.0, 400.0);
    let before = takes(1..2);
    let after = takes(1..3);
    let at = {
        let mut ui = simulator(size, desk(&before, &[], false).view());
        let f = master_fader(&mut ui);
        on_column(f, f.height / 2.0)
    };
    let mut frames = Frames::new(size);
    let pressed = frames.run(desk(&before, &[], false).view(), at, &[press()]);
    assert!(matches!(
        pressed.messages.as_slice(),
        [Message::SetMasterVolumeLive { .. }]
    ));
    // A take lands: the master strip moves one strip right; the drag goes
    // on.
    let moved = Point::new(at.x + STEP, at.y - 30.0);
    let frame = frames.run(
        desk(&after, &[], false).view(),
        moved,
        &[move_to(moved), release()],
    );
    match frame.messages.as_slice() {
        [Message::SetMasterVolumeLive { gain }, Message::CommitMasterVolume] => {
            assert!(*gain > 0.0);
        }
        other => panic!("the drag must go on: {other:?}"),
    }
}

#[test]
fn a_take_fader_keeps_its_drag_when_a_take_before_it_goes() {
    let size = Size::new(900.0, 400.0);
    let three = takes(0..3);
    let two: Vec<_> = three[1..].to_vec();
    let at = {
        let mut ui = simulator(size, desk(&three, &[], false).view());
        let f = take_fader(&mut ui, 1);
        on_column(f, f.height / 2.0)
    };
    let mut frames = Frames::new(size);
    let pressed = frames.run(desk(&three, &[], false).view(), at, &[press()]);
    assert_eq!(volumes(&pressed.messages)[0].0, "t1");
    // Take 0 is deleted: t1's strip moves left into its place, under the
    // pointer of nobody else.
    let moved = Point::new(at.x - STEP, at.y - 30.0);
    let frame = frames.run(
        desk(&two, &[], false).view(),
        moved,
        &[move_to(moved), release()],
    );
    let v = volumes(&frame.messages);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].0, "t1", "t2 must not take the rest of t1's drag");
    assert_eq!(frame.messages.last(), Some(&Message::CommitTrackVolume));
}

#[test]
fn a_bus_fader_keeps_its_drag_when_a_bus_before_it_goes() {
    let size = Size::new(1400.0, 420.0);
    let buses = vec![fx_bus("A", "A"), fx_bus("B", "B"), fx_bus("C", "C")];
    let fewer: Vec<_> = buses[1..].to_vec();
    let at = {
        let mut ui = simulator(size, desk(&[], &buses, true).view());
        let f = bus_fader(&mut ui, 1, "0.0");
        on_column(f, f.height / 2.0)
    };
    let mut frames = Frames::new(size);
    let pressed = frames.run(desk(&[], &buses, true).view(), at, &[press()]);
    assert!(matches!(
        pressed.messages.as_slice(),
        [Message::SetBusVolumeLive { id, .. }] if id == "B"
    ));
    let moved = Point::new(at.x - STEP, at.y - 30.0);
    let frame = frames.run(
        desk(&[], &fewer, true).view(),
        moved,
        &[move_to(moved), release()],
    );
    match frame.messages.as_slice() {
        [Message::SetBusVolumeLive { id, .. }, Message::CommitFx] => {
            assert_eq!(id, "B", "C must not take the rest of B's drag");
        }
        other => panic!("the drag must go on: {other:?}"),
    }
}

// ---------------------------------------------- a tick redraws one fader

#[test]
fn a_mixer_fader_tick_redraws_its_own_strip_alone() {
    let size = Size::new(900.0, 400.0);
    let mut tracks = takes(0..3);
    let mut frames = Frames::new(size);
    let before = fader_draws();
    let _ = frames.run(desk(&tracks, &[], false).view(), Point::ORIGIN, &[]);
    assert_eq!(fader_draws() - before, 4, "three takes and the master");

    // A fader tick on one take.
    let mut t1 = (*tracks[1]).clone();
    t1.volume = 0.51;
    tracks[1] = Arc::new(t1);
    let before = fader_draws();
    let _ = frames.run(desk(&tracks, &[], false).view(), Point::ORIGIN, &[]);
    assert_eq!(fader_draws() - before, 1, "nor the master strip");

    // An unrelated rebuild (a selection): nothing.
    let before = fader_draws();
    let selected = MixerStrip {
        selected_track_id: Some("t2"),
        ..desk(&tracks, &[], false)
    };
    let _ = frames.run(selected.view(), Point::ORIGIN, &[]);
    assert_eq!(fader_draws() - before, 0);
}

#[test]
fn a_bus_fader_tick_redraws_its_own_strip_alone() {
    // Every strip compared the bus list by identity, and each bus tick
    // makes a new one: every strip in the mixer was rebuilt at pointer rate.
    let size = Size::new(1400.0, 420.0);
    let tracks = takes(0..2);
    let mut buses = vec![fx_bus("v", "Verb")];
    let mut frames = Frames::new(size);
    let _ = frames.run(desk(&tracks, &buses, true).view(), Point::ORIGIN, &[]);
    let mut b = (*buses[0]).clone();
    b.volume = 0.5;
    buses[0] = Arc::new(b);
    let before = fader_draws();
    let _ = frames.run(desk(&tracks, &buses, true).view(), Point::ORIGIN, &[]);
    assert_eq!(fader_draws() - before, 1);
}

// ------------------------------------------------------ the strips' taps

#[test]
fn a_strip_selects_its_take_and_its_buttons_reach_the_take() {
    let tracks = takes(0..2);
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    ui.click(nth("Take 1", 0)).expect("t1's title");
    ui.click(nth("M", 0)).expect("t0's M");
    ui.click(nth("S", 1)).expect("t1's S");
    // Its delete is its right-click menu's.
    let title = text_at(&mut ui, "Take 1", 0).expect("t1's title");
    ui.point_at(title.center());
    let _ = ui.simulate([right_press(), right_release()]);
    ui.click(nth(DELETE_TAKE, 0)).expect("the menu's delete");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![
            Message::SelectTrack { id: "t1".into() },
            Message::ToggleMute { id: "t0".into() },
            Message::ToggleSolo { id: "t1".into() },
            // Selected as its menu opens.
            Message::SelectTrackForMenu { id: "t1".into() },
            Message::TrackMenu {
                id: "t1".into(),
                action: TrackAction::Delete
            },
        ]
    );
}

// A take strip's menu offered Delete alone: no Rename, Colour or Duplicate
// as on the take's lane, though a bus strip could be renamed.
#[test]
fn a_take_strips_menu_renames_colours_duplicates_and_deletes_as_its_lane() {
    use crate::ui::song_practice_detail::widgets::track_context_menu::TRACK_COLOR_PALETTE;
    let tracks = takes(0..2);
    let open = |ui: &mut Simulator<'_, Message>| {
        let title = text_at(ui, "Take 1", 0).expect("t1's title");
        ui.point_at(title.center());
        let _ = ui.simulate([right_press(), right_release()]);
    };
    for (row, action) in [
        (RENAME, TrackAction::Rename),
        ("Duplicate", TrackAction::Duplicate),
        (DELETE_TAKE, TrackAction::Delete),
    ] {
        let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
        open(&mut ui);
        assert!(text_at(&mut ui, "Color", 0).is_some(), "the colour grid");
        ui.click(nth(row, 0)).expect(row);
        let messages: Vec<_> = ui.into_messages().collect();
        assert_eq!(
            messages.last(),
            Some(&Message::TrackMenu {
                id: "t1".into(),
                action
            }),
            "{row}"
        );
    }
    // A swatch: the grid's first is the palette's first (a take has no
    // Auto).
    let mut ui = simulator(STRIP, desk(&tracks, &[], false).view());
    open(&mut ui);
    let caption = text_at(&mut ui, "Color", 0).expect("the colour grid");
    let swatch = Point::new(
        caption.x + crate::ui::song_practice_detail::widgets::track_context_menu::SWATCH / 2.0,
        caption.y + caption.height + 8.0 + 10.0,
    );
    ui.point_at(swatch);
    let _ = ui.simulate(iced_test::simulator::click());
    assert_eq!(
        ui.into_messages().last(),
        Some(Message::TrackMenu {
            id: "t1".into(),
            action: TrackAction::PickColor(Some(TRACK_COLOR_PALETTE[0]))
        })
    );
}

// A bus strip's menu offered Rename and Delete bus; its lane's menu has
// Colour and Duplicate too.
#[test]
fn a_bus_strips_menu_is_its_lanes() {
    let buses = vec![fx_bus("b1", "Lead Vox")];
    for (row, action) in [
        (RENAME, BusAction::Rename),
        ("Duplicate", BusAction::Duplicate),
        (DELETE_BUS, BusAction::Delete),
        (
            crate::ui::song_practice_detail::widgets::track_context_menu::AUTO,
            BusAction::PickColor(None),
        ),
    ] {
        let mut ui = simulator(Size::new(900.0, 420.0), desk(&[], &buses, true).view());
        let title = text_at(&mut ui, "Lead Vox", 0).expect("the bus strip");
        ui.point_at(title.center());
        let _ = ui.simulate([right_press(), right_release()]);
        ui.click(nth(row, 0)).expect(row);
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![
                Message::SelectBus { id: "b1".into() },
                Message::BusMenu {
                    id: "b1".into(),
                    action
                }
            ],
            "{row}"
        );
    }
}

// A right click on a strip opened its menu with the selection left on
// another strip, so the menu's delete was for a take the inspector did not
// show.
#[test]
fn a_right_click_selects_the_strips_channel_as_its_menu_opens() {
    let tracks = takes(0..2);
    let buses = vec![fx_bus("bus1", "Verb")];
    let mut ui = simulator(STRIP, desk(&tracks, &buses, true).view());
    let title = text_at(&mut ui, "Take 0", 0).expect("t0's title");
    ui.point_at(title.center());
    let _ = ui.simulate([right_press(), right_release()]);
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![Message::SelectTrackForMenu { id: "t0".into() }]
    );
    let mut ui = simulator(STRIP, desk(&tracks, &buses, true).view());
    let title = text_at(&mut ui, "Verb", 0).expect("the bus's title");
    ui.point_at(title.center());
    let _ = ui.simulate([right_press(), right_release()]);
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![Message::SelectBus { id: "bus1".into() }]
    );
}

#[test]
fn a_take_can_be_routed_through_its_chip_to_the_current_bus() {
    // Rename a bus, then route a strip through its chip menu: the menu lists
    // the current bus name.
    let tracks = takes(0..2);
    let buses = vec![fx_bus("bus1", "Renamed")];
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&tracks, &buses, true).view());
    let titles = count(&mut ui, "Renamed");
    ui.click(nth("Master", 1)).expect("t1's output");
    assert_eq!(
        count(&mut ui, "Renamed"),
        titles + 1,
        "the menu lists the bus"
    );
    ui.click(nth("Renamed", titles))
        .expect("the bus in the menu");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![Message::SetTrackBus {
            id: "t1".into(),
            bus_id: Some("bus1".into())
        }]
    );
}

// Two devices each made a "Bus 1" offline: a take's and a bus's output menu
// say under each what tells it from the other, as the inspector's do.
#[test]
fn the_output_menus_tell_two_buses_of_one_name_apart() {
    let mut routed = (*take(1)).clone();
    routed.bus_id = Some("b".into());
    // In an interpretation not shown: the desk has no strip of it.
    let all = vec![take(0), Arc::new(routed)];
    let buses = vec![
        fx_bus("a", "Bus 1"),
        fx_bus("b", "Bus 1"),
        fx_bus("c", "Room"),
    ];
    let view = || {
        MixerStrip {
            takes: &all,
            ..desk(&all[..1], &buses, true)
        }
        .view()
    };
    let size = Size::new(1200.0, 400.0);
    // The desk's "Master"s, left to right: the outputs of the take and of
    // the three buses, then the master's title.
    for (output, picks) in [
        (
            0,
            Message::SetTrackBus {
                id: "t0".into(),
                bus_id: Some("b".into()),
            },
        ),
        (
            3,
            Message::SetBusOutput {
                id: "c".into(),
                output_bus_id: Some("b".into()),
            },
        ),
    ] {
        let mut ui = simulator(size, view());
        ui.click(nth("Master", output)).expect("the output");
        assert_eq!(count(&mut ui, UNFED_BUS), 1, "output {output}");
        ui.click(nth("1 take", 0)).expect("the bus t1 feeds");
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), [picks]);
    }
    // A bus named as the master is, in a take's menu and in a bus's.
    let tracks = takes(0..1);
    let buses = [fx_bus("a", "Master"), fx_bus("b", "Room")];
    // The desk's: the take's output, the bus's title and output, Room's
    // output, the master's title.
    for output in [0, 3] {
        let mut ui = simulator(size, desk(&tracks, &buses, true).view());
        ui.click(nth("Master", output)).expect("the output");
        for subtitle in [MAIN_OUTPUT, UNFED_BUS] {
            assert_eq!(count(&mut ui, subtitle), 1, "{subtitle}, output {output}");
        }
    }
}

// Two strips read "Bus 1", in one colour where each was its device's first
// bus, and a take's output "Bus 1" whichever it went to: the tooltip of
// each says which.
#[test]
fn a_strip_of_a_name_two_buses_have_says_which_it_is_in_its_tooltip() {
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    let mut routed = (*take(0)).clone();
    routed.bus_id = Some("b".into());
    let tracks = [Arc::new(routed)];
    let mut a = (*fx_bus("a", "Bus 1")).clone();
    a.output_bus_id = Some("b".into());
    let buses = [Arc::new(a), fx_bus("b", "Bus 1")];
    let size = Size::new(1200.0, 400.0);
    let view = || desk(&tracks, &buses, true).view();
    let mut ui = simulator(size, view());
    let (a, b) = (
        "Bus 1 \u{b7} Nothing routed to it",
        "Bus 1 \u{b7} 1 take and 1 bus",
    );
    // The desk's, left to right: the take's output, the first bus's title
    // and output, the second's title.
    for (n, tip) in [b, a, b, b].into_iter().enumerate() {
        let at = text_at(&mut ui, "Bus 1", n).expect("on the desk").center();
        assert!(tip_reads(size, at, view(), tip), "{n}");
    }
}

// The strip's output menu wrapped a long bus name and cut its second
// line ("Long Reverb Hall"); the inspector's ellipsized it on one line. The
// menu now grows to the name, and shows it on one line, whole.
#[test]
fn a_long_bus_name_in_the_output_menu_is_one_whole_line() {
    let tracks = takes(0..2);
    let name = "Long Reverb Hall Bus Name";
    let buses = vec![fx_bus("bus1", name)];
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&tracks, &buses, true).view());
    let titles = count(&mut ui, name);
    ui.click(nth("Master", 1)).expect("t1's output");
    let masters = count(&mut ui, "Master");
    let master = ui
        .find(nth("Master", masters - 1))
        .expect("Master in the menu")
        .bounds();
    let row = ui
        .find(nth(name, titles))
        .expect("the bus in the menu")
        .bounds();
    assert!(
        row.height <= master.height + 0.5,
        "one line, as Master's: {row:?} vs {master:?}"
    );
    let width = menu_width(
        &[
            MenuItem::new("Master", Vec::<Message>::new()),
            MenuItem::new(name, Vec::new()),
        ],
        ROUTE_MENU_WIDTH,
    );
    assert!(width > ROUTE_MENU_WIDTH, "grown to the name: {width}");
    assert!(
        row.x + row.width <= master.x + width,
        "inside the menu: {row:?}"
    );
    // Whole: the row shows no cut of it.
    let cut_on_row = ui
        .find(|candidate: Candidate<'_>| match &candidate {
            Candidate::Text {
                content, bounds, ..
            } if content.contains('\u{2026}')
                && (bounds.center_y() - row.center_y()).abs() < 1.0 =>
            {
                Some(Target::from(candidate))
            }
            _ => None,
        })
        .is_ok();
    assert!(!cut_on_row, "whole on the menu's row");
}

// A bus and its copy read alike: "Long Reverb H…" in the strip's output
// menu, "Long Rever…" on both strips. A menu grows to its longest name (up
// to a cap), a name cut still keeps its end, and so does a strip's, whose
// tooltip has it whole.
#[test]
fn a_long_bus_and_its_copy_read_apart_in_their_menus_and_on_their_strips() {
    let tracks = takes(0..1);
    let name = "Long Reverb Hall Bus Name For Testing Ellipsis";
    let copy = format!("{name} copy");
    let buses = vec![fx_bus("bus1", name), fx_bus("bus2", &copy)];
    let items = [
        MenuItem::new("Master", Vec::<Message>::new()),
        MenuItem::new(name, Vec::new()),
        MenuItem::new(copy.clone(), Vec::new()),
    ];
    let width = menu_width(&items, ROUTE_MENU_WIDTH);
    assert!(
        width > ROUTE_MENU_WIDTH && width <= MENU_MAX_WIDTH,
        "{width}"
    );
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&tracks, &buses, true).view());
    // Each strip's name, cut in the middle: its start, "…", its end.
    let cut_ending = |ui: &mut Simulator<'_, Message>, end: &'static str| {
        ui.find(move |candidate: Candidate<'_>| match &candidate {
            Candidate::Text { content, .. }
                if content.contains('\u{2026}')
                    && content.starts_with("Lo")
                    && content.ends_with(end) =>
            {
                Some(Target::from(candidate))
            }
            _ => None,
        })
        .is_ok()
    };
    assert!(cut_ending(&mut ui, "copy"), "the copy's end shows");
    assert!(cut_ending(&mut ui, "sis"), "the name's end shows");
}

// A take named "Take 1 copy 2 copy" read "Take…copy" on its strip, as
// did other copies of a take's copies: cut at whole words, its numbers
// kept first, each tells which it is, a lone "…" between its start and its
// end. The spaces stay beside the "…": "Take…2 copy" beside "Take 2 copy"
// read as that one's name.
#[test]
fn copies_of_copies_read_apart_on_their_strips() {
    crate::ui::core::theme::font::install();
    let names = [
        "Take 1 copy 2 copy",
        "Take 1 copy copy",
        "Take 1 copy 2",
        "Take 2 copy",
    ];
    let tracks = named(&names);
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&tracks, &[], true).view());
    let mut shown = Vec::new();
    let _ = ui.find(|candidate: Candidate<'_>| {
        if let Candidate::Text { content, .. } = &candidate {
            if content.starts_with("Take") {
                shown.push(content.to_string());
            }
        }
        None::<Target>
    });
    // Each name whole, as finders read it, then what shows of it where cut.
    assert_eq!(
        shown,
        [
            names[0],
            "Take \u{2026} 2 copy",
            names[1],
            "Take 1 \u{2026} copy",
            names[2],
            names[3],
        ]
    );
}

/// Takes named `names`.
fn named(names: &[&str]) -> Vec<Arc<AudioTrack>> {
    let track = |(i, name): (usize, &&str)| {
        Arc::new(AudioTrack {
            display_name: (*name).to_string(),
            ..(*take(i)).clone()
        })
    };
    names.iter().enumerate().map(track).collect()
}

// A long name was measured some six ways on every redraw to find its cut:
// 48 such strips filled the measured widths' 256 places each time, so
// playback laid them all out again for every frame. The title is laid out
// once, and again only when its name or its room changes.
#[test]
fn a_mixer_of_long_names_lays_no_title_out_again_as_it_redraws() {
    use crate::ui::core::widgets::studio_text::testing::LAID_OUT;
    use crate::ui::song_practice_detail::widgets::live_ui::LiveUi;
    use iced::advanced::graphics::text::font_system;
    crate::ui::core::theme::font::install();
    let names: Vec<String> = (0..48)
        .map(|i| format!("Take {i} copy 2 copy of the chorus"))
        .collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut renamed = names.clone();
    renamed[7] = "Another name too long for its strip";
    // How many texts each of three draws lays out: the first, one as it
    // was, one with a strip renamed. A font another test loads meanwhile
    // has every text laid out again: such a run does not count.
    let version = || font_system().read().expect("the fonts").version();
    let draws = || {
        let mut ui = LiveUi::new(Size::new(48.0 * 90.0, 400.0));
        let fonts = version();
        let laid_out = [&names, &names, &renamed].map(|names| {
            let tracks = named(names);
            let before = LAID_OUT.get();
            ui.run(desk(&tracks, &[], true).view(), []);
            LAID_OUT.get() - before
        });
        (version() == fonts).then_some(laid_out)
    };
    let [first, again, renamed] = loop {
        if let Some(laid_out) = draws() {
            break laid_out;
        }
    };
    assert!(first >= 48, "{first}");
    assert_eq!(again, 0, "as it was");
    assert_eq!(renamed, 1, "the one renamed");
}

// A take routed to a long-named bus read "Long…lipsis" on its strip's
// output button, with no tooltip: the name could be read only by opening
// the menu, while the strip's title and the inspector's Output showed it
// whole. Cut, it shows whole in a tip; whole ("Master"), it has none.
#[test]
fn a_strips_output_cut_short_shows_its_bus_whole_in_a_tooltip() {
    use crate::ui::core::widgets::material_tooltip::testing::shows_tip;
    let name = "Long Reverb Hall Bus Name For Testing Ellipsis";
    let mut routed = (*take(0)).clone();
    routed.bus_id = Some("bus1".into());
    let tracks = vec![Arc::new(routed), take(1)];
    let buses = vec![fx_bus("bus1", name)];
    let size = Size::new(1200.0, 400.0);
    let view = || desk(&tracks, &buses, true).view();
    let mut ui = simulator(size, view());
    // The routed output, the lowest of the name's cuts (the bus's strip's
    // title is the other).
    let mut cuts = Vec::new();
    let _ = ui.find(|candidate: Candidate<'_>| {
        if let Candidate::Text {
            content, bounds, ..
        } = &candidate
        {
            if content.contains('\u{2026}') && content.ends_with("sis") {
                cuts.push(*bounds);
            }
        }
        None::<Target>
    });
    let output = cuts
        .iter()
        .copied()
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("the routed output, cut");
    assert!(cuts.len() == 2, "{cuts:?}");
    assert!(shows_tip(size, output.center(), view), "cut: its tip");
    let master = text_at(&mut ui, "Master", 0).expect("the other take's output");
    assert!(!shows_tip(size, master.center(), view), "whole: no tip");
}

// A route menu grows to its longest name up to a cap, past which a row cuts
// the name in the middle: with no tooltip, the name could not be read
// whole anywhere in the menu.
#[test]
fn a_route_menus_row_cut_short_shows_its_name_whole_in_a_tooltip() {
    use crate::ui::core::widgets::animated::testing::{Frames as Window, MS};
    use crate::ui::core::widgets::material_tooltip::testing::tip_change;
    let name = "An Extremely Long Reverb Hall Bus Name That Goes On Past The Widest Menu";
    let tracks = takes(0..2);
    let buses = vec![fx_bus("bus1", name)];
    let size = Size::new(1200.0, 500.0);
    let view = || desk(&tracks, &buses, true).view();
    let mut ui = simulator(size, view());
    let output = text_at(&mut ui, "Master", 1).expect("t1's output");
    ui.click(nth("Master", 1)).expect("t1's output");
    // The bus's cuts: its strip's title and, nearer the take's output, the
    // menu's row.
    let mut cuts = Vec::new();
    let _ = ui.find(|candidate: Candidate<'_>| {
        if let Candidate::Text {
            content, bounds, ..
        } = &candidate
        {
            if content.contains('\u{2026}') && content.starts_with("An") {
                cuts.push(*bounds);
            }
        }
        None::<Target>
    });
    let row = cuts
        .iter()
        .copied()
        .min_by(|a, b| a.x.total_cmp(&b.x))
        .expect("the bus's row, cut");
    assert!(
        cuts.len() == 2,
        "the strip's title and the menu's row: {cuts:?}"
    );
    // The menu opened in a window drawn frame by frame and left to settle,
    // then the pointer on the row. The menu is on the tip's own fill, so
    // what tells the tip is what changes as it fades in: its outline and
    // its text.
    let mut window = Window::new(size);
    let t0 = iced::time::Instant::now();
    window.point_at(output.center());
    window.frame(view(), &[], t0);
    window.frame(view(), &[press(), release()], t0 + 16 * MS);
    window.frame(view(), &[], t0 + 600 * MS);
    let changed = tip_change(&mut window, row.center(), view, t0 + 616 * MS);
    assert!(
        changed > 200,
        "the row's tip reads it whole: {changed} pixels"
    );
}

// While a row's tip showed, the menu reported nothing of the pointer (iced
// asks only the innermost overlay, the tip, which takes no input): the
// strips beneath had the real cursor and its shape. The row keeps its
// pointer, and a click on it under its tip still routes the take there.
#[test]
fn a_route_menus_row_keeps_the_pointer_and_its_click_under_its_tip() {
    use crate::ui::core::widgets::animated::testing::{Frames as Window, MS};
    use crate::ui::core::widgets::material_tooltip::testing::tip_change;
    let name = "An Extremely Long Reverb Hall Bus Name That Goes On Past The Widest Menu";
    let tracks = takes(0..2);
    let buses = vec![fx_bus("bus1", name)];
    let size = Size::new(1200.0, 500.0);
    let view = || desk(&tracks, &buses, true).view();
    let mut ui = simulator(size, view());
    let output = text_at(&mut ui, "Master", 1).expect("t1's output");
    ui.click(nth("Master", 1)).expect("t1's output");
    // The menu's row: the cut nearest the take's output (the bus strip's
    // title is the other).
    let mut cuts = Vec::new();
    let _ = ui.find(|candidate: Candidate<'_>| {
        if let Candidate::Text {
            content, bounds, ..
        } = &candidate
        {
            if content.contains('\u{2026}') && content.starts_with("An") {
                cuts.push(*bounds);
            }
        }
        None::<Target>
    });
    let row = cuts
        .iter()
        .copied()
        .min_by(|a, b| a.x.total_cmp(&b.x))
        .expect("the bus's row, cut");
    let mut window = Window::new(size);
    let t0 = iced::time::Instant::now();
    window.point_at(output.center());
    window.frame(view(), &[], t0);
    window.frame(view(), &[press(), release()], t0 + 16 * MS);
    window.frame(view(), &[], t0 + 600 * MS);
    let changed = tip_change(&mut window, row.center(), view, t0 + 616 * MS);
    assert!(changed > 200, "its tip shows: {changed} pixels");
    assert_eq!(
        window.interaction(),
        iced::mouse::Interaction::Pointer,
        "the row's, under its tip"
    );
    // The pointer moving on along the row: the row still has it, and its
    // tip stays (handed no pointer, the row's tooltip took it for gone).
    let shown = window.pixels().to_vec();
    window.point_at(row.center() + iced::Vector::new(4.0, 0.0));
    window.frame(view(), &[], t0 + 1100 * MS);
    window.frame(view(), &[], t0 + 1500 * MS);
    let gone = shown
        .chunks(4)
        .zip(window.pixels().chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(gone < 50, "the tip stays: {gone} pixels changed");
    assert_eq!(window.interaction(), iced::mouse::Interaction::Pointer);
    let (_, picked) = window.frame_messages(view(), &[press(), release()], t0 + 1600 * MS);
    assert_eq!(
        picked,
        vec![Message::SetTrackBus {
            id: "t1".into(),
            bus_id: Some("bus1".into())
        }]
    );
}

#[test]
fn a_routed_take_reads_its_bus_and_goes_back_to_the_master() {
    let mut routed = (*take(0)).clone();
    routed.bus_id = Some("bus1".into());
    let tracks = vec![Arc::new(routed)];
    let buses = vec![fx_bus("bus1", "Lead")];
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&tracks, &buses, true).view());
    let masters = count(&mut ui, "Master");
    ui.click(nth("Lead", 0)).expect("the routed output");
    ui.click(nth("Master", masters))
        .expect("Master in the menu");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![Message::SetTrackBus {
            id: "t0".into(),
            bus_id: None
        }]
    );
}

#[test]
fn the_backing_track_plays_dry_with_no_route_chip() {
    let backing = Arc::new(AudioTrack::new(
        "acc",
        AudioTrackKind::Accompaniment,
        "Backing",
        DateTime::local_ymd(2026, 1, 1),
    ));
    let tracks = vec![backing, take(1)];
    let buses = vec![fx_bus("bus1", "Verb")];
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&tracks, &buses, true).view());
    // The backing's output opens nothing: it reads where it goes.
    let verbs = count(&mut ui, "Verb");
    ui.click(nth("Master", 0)).expect("the backing's output");
    assert_eq!(count(&mut ui, "Verb"), verbs, "no menu");
    // The take's does.
    ui.click(nth("Master", 1)).expect("the take's output");
    assert_eq!(count(&mut ui, "Verb"), verbs + 1, "the menu lists the bus");
    // Without buses, the take's opens nothing either.
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&tracks, &[], true).view());
    ui.click(nth("Master", 1)).expect("the take's output");
    let _ = ui.into_messages();
}

#[test]
fn a_buss_own_output_never_offers_itself() {
    let buses = vec![fx_bus("a", "Reverb"), fx_bus("b", "Delay")];
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&[], &buses, true).view());
    let reverbs = count(&mut ui, "Reverb");
    let delays = count(&mut ui, "Delay");
    // Reverb's output (the first bus output).
    ui.click(nth("Master", 0)).expect("the bus's output");
    assert_eq!(count(&mut ui, "Reverb"), reverbs, "never itself");
    assert_eq!(count(&mut ui, "Delay"), delays + 1);
    ui.click(nth("Delay", delays)).expect("Delay in the menu");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![Message::SetBusOutput {
            id: "a".into(),
            output_bus_id: Some("b".into())
        }]
    );
}

// Delay's output on Reverb: Reverb's output menu offered Delay, which the
// output then refused as a feedback loop.
#[test]
fn a_buss_output_never_offers_a_bus_that_would_loop_back_to_it() {
    let buses = vec![
        fx_bus("a", "Reverb"),
        Arc::new(FxBus {
            output_bus_id: Some("a".into()),
            ..(*fx_bus("b", "Delay")).clone()
        }),
        fx_bus("c", "Room"),
    ];
    let mut ui = simulator(Size::new(1200.0, 400.0), desk(&[], &buses, true).view());
    let delays = count(&mut ui, "Delay");
    let rooms = count(&mut ui, "Room");
    // Reverb's output (the first bus output).
    ui.click(nth("Master", 0)).expect("the bus's output");
    assert_eq!(count(&mut ui, "Room"), rooms + 1, "the menu is open");
    assert_eq!(count(&mut ui, "Delay"), delays, "never the loop");
}

// Regression guard: the bus strip's trash icon (and its right-click "Delete
// bus") deleted on the spot, while the timeline's bus lane asks first — and
// a delete takes the bus's whole FX chain and every send into it, with no
// undo. The desk now hands the delete to the host's prompt.
mod deleting_a_bus_asks_first {
    use super::*;

    const SIZE: Size = Size::new(900.0, 420.0);

    fn lead_vox() -> Vec<Arc<FxBus>> {
        vec![fx_bus("b1", "Lead Vox")]
    }

    fn delete() -> Message {
        Message::BusMenu {
            id: "b1".into(),
            action: BusAction::Delete,
        }
    }

    #[test]
    fn the_strip_deletes_through_its_menu_alone() {
        // No trash icon on the strip: a press anywhere on it selects.
        let buses = lead_vox();
        let mut ui = simulator(SIZE, desk(&[], &buses, true).view());
        let title = text_at(&mut ui, "Lead Vox", 0).expect("the bus strip");
        ui.point_at(Point::new(title.center_x(), title.y + 300.0));
        let _ = ui.simulate([press(), release()]);
        assert!(!ui.into_messages().any(|m| m == delete()));
    }

    #[test]
    fn the_right_click_menu() {
        let buses = lead_vox();
        let mut ui = simulator(SIZE, desk(&[], &buses, true).view());
        let title = text_at(&mut ui, "Lead Vox", 0).expect("the bus strip");
        ui.point_at(title.center());
        let _ = ui.simulate([right_press(), right_release()]);
        ui.click(nth(DELETE_BUS, 0)).expect("the menu's delete");
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![Message::SelectBus { id: "b1".into() }, delete()]
        );
    }

    #[test]
    fn the_right_click_menu_opens_at_the_click() {
        // It anchored below the full-height strip, opening at the bottom of
        // the mixer however high up the strip was clicked.
        let buses = lead_vox();
        let mut ui = simulator(SIZE, desk(&[], &buses, true).view());
        let click = text_at(&mut ui, "Lead Vox", 0)
            .expect("the bus strip")
            .center();
        ui.point_at(click);
        let _ = ui.simulate([right_press(), right_release()]);
        // Its first row, the colour grid's caption, by the click.
        let item = text_at(&mut ui, "Color", 0).expect("the menu");
        assert!((item.y - click.y).abs() < 40.0, "{item:?} vs {click:?}");
    }

    #[test]
    fn rename_asks_for_a_name_from_the_current_one() {
        let buses = lead_vox();
        let mut ui = simulator(SIZE, desk(&[], &buses, true).view());
        let title = text_at(&mut ui, "Lead Vox", 0).expect("the bus strip");
        ui.point_at(title.center());
        let _ = ui.simulate([right_press(), right_release()]);
        ui.click(nth(RENAME, 0)).expect("Rename");
        assert_eq!(
            ui.into_messages().collect::<Vec<_>>(),
            vec![
                Message::SelectBus { id: "b1".into() },
                Message::BusMenu {
                    id: "b1".into(),
                    action: BusAction::Rename
                }
            ]
        );
    }

    #[test]
    fn a_tap_outside_closes_the_menu_on_its_release_and_nothing_beneath_sees_it() {
        let buses = lead_vox();
        let mut ui = simulator(SIZE, desk(&[], &buses, true).view());
        let title = text_at(&mut ui, "Lead Vox", 0).expect("the bus strip");
        ui.point_at(title.center());
        let _ = ui.simulate([right_press(), right_release()]);
        assert!(text_at(&mut ui, RENAME, 0).is_some());
        // The "+ Bus" button sits under the barrier, which dismisses on a
        // tap's release (`ModalBarrier`), not its press.
        let add = text_at(&mut ui, ADD_BUS_LABEL, 0).expect("the add-bus tile");
        ui.point_at(add.center());
        let _ = ui.simulate([press()]);
        assert!(text_at(&mut ui, RENAME, 0).is_some(), "still open");
        let _ = ui.simulate([release()]);
        assert!(text_at(&mut ui, RENAME, 0).is_none(), "closed");
        // A secondary click outside dismisses as well.
        ui.point_at(title.center());
        let _ = ui.simulate([right_press(), right_release()]);
        assert!(text_at(&mut ui, RENAME, 0).is_some());
        ui.point_at(add.center());
        let _ = ui.simulate([right_press(), right_release()]);
        assert!(text_at(&mut ui, RENAME, 0).is_none(), "closed again");
        // Only the bus each opening selected.
        assert!(ui
            .into_messages()
            .all(|m| m == Message::SelectBus { id: "b1".into() }));
    }
}

#[test]
fn a_bus_strip_selects_its_bus_and_its_buttons_reach_the_bus() {
    let buses = vec![fx_bus("b1", "Verb")];
    let mut ui = simulator(Size::new(900.0, 420.0), desk(&[], &buses, true).view());
    ui.click(nth("Verb", 0)).expect("the title");
    ui.click(nth("M", 0)).expect("M");
    ui.click(nth("S", 0)).expect("S");
    ui.click(nth(ADD_BUS_LABEL, 0)).expect("the add-bus tile");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![
            Message::SelectBus { id: "b1".into() },
            Message::ToggleBusMute { id: "b1".into() },
            Message::ToggleBusSolo { id: "b1".into() },
            Message::CreateBus,
        ]
    );
}

#[test]
fn a_bus_fader_commits_through_the_fx_commit() {
    let buses = vec![fx_bus("b1", "Verb")];
    let mut ui = simulator(Size::new(900.0, 420.0), desk(&[], &buses, true).view());
    let c = {
        let f = bus_fader(&mut ui, 0, "0.0");
        on_column(f, f.height / 2.0)
    };
    drive(&mut ui, &drag_steps(c, &[Point::new(c.x, c.y + 30.0)]));
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(matches!(
        messages.first(),
        Some(Message::SetBusVolumeLive { id, .. }) if id == "b1"
    ));
    assert_eq!(messages.last(), Some(&Message::CommitFx));
}

// ------------------------------------------------------- the mic strip

#[test]
fn the_input_strip_sets_the_record_gain_and_commits_the_gains() {
    let mic = MicInput {
        record_gain_db: 20.0,
        monitor_gain: 0.5,
        ..MicInput::default()
    };
    let tracks = one_take();
    let view = MixerStrip {
        mic,
        ..desk(&tracks, &[], true)
    };
    let mut ui = simulator(STRIP, view.view());
    assert!(text_at(&mut ui, "+20.0", 0).is_some());
    assert!(text_at(&mut ui, "50%", 0).is_some());
    let label = text_at(&mut ui, "50%", 0).expect("the monitor's reading");
    let field = text_at(&mut ui, "+20.0", 0).expect("the record gain's field");
    let fader = fader_between(label, field, 1);
    // Pressed off its cap (below it) and dragged up: the press sets the
    // gain, the drag raises it.
    let c = on_column(fader, fader.height - FADER_PAD);
    drive(&mut ui, &drag_steps(c, &[Point::new(c.x, c.y - 40.0)]));
    let messages: Vec<_> = ui.into_messages().collect();
    let dbs: Vec<f64> = messages
        .iter()
        .filter_map(|m| match m {
            Message::SetRecordGainDbLive { db } => Some(*db),
            _ => None,
        })
        .collect();
    assert_eq!(dbs.len(), 2);
    assert!(dbs[1] > dbs[0]);
    assert_eq!(messages.last(), Some(&Message::CommitAudioGains));
}

// A double click on the Input fader put the record gain at +0.0 dB, the
// bottom of its travel, where the take faders go back to 0 dB; a new
// library starts it at +12 dB, and that is where it goes back to.
#[test]
fn a_double_click_puts_the_record_gain_back_where_a_new_library_starts_it() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    let mic = MicInput {
        record_gain_db: 20.0,
        monitor_gain: 0.5,
        ..MicInput::default()
    };
    let tracks = one_take();
    let view = || MixerStrip {
        mic,
        ..desk(&tracks, &[], true)
    };
    let mut ui = simulator(STRIP, view().view());
    let label = text_at(&mut ui, "50%", 0).expect("the monitor's reading");
    let field = text_at(&mut ui, "+20.0", 0).expect("the record gain's field");
    let fader = fader_between(label, field, 1);
    // On its cap, so the first click alone moves nothing.
    let at = on_column(
        fader,
        vertical_fader_y(record_gain_position(20.0), fader.height),
    );
    let mut ui = simulator(STRIP, view().view());
    ui.point_at(at);
    // At successive ticks of the clock the fader times its clicks by.
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let messages: Vec<_> = ui.into_messages().collect();
    match messages.as_slice() {
        [Message::SetRecordGainDbLive { db }, Message::CommitAudioGains] => {
            assert!((db - 12.0).abs() < 1e-9, "{db}");
        }
        other => panic!("reset and saved: {other:?}"),
    }
    assert_eq!(AppSettingsService::DEFAULT_RECORD_GAIN_DB, 12.0);
}

/// The input strip's monitor knob: over its reading.
fn monitor_knob(ui: &mut Simulator<'_, Message>, reading: &str) -> Point {
    let label = text_at(ui, reading, 0).expect("the monitor's reading");
    Point::new(label.center_x(), label.y - 2.0 - PAN_KNOB_SIZE / 2.0)
}

#[test]
fn the_monitor_knob_sets_how_loud_you_hear_yourself() {
    let mic = MicInput {
        monitor_gain: 0.5,
        ..MicInput::default()
    };
    let tracks = one_take();
    let view = MixerStrip {
        mic,
        ..desk(&tracks, &[], true)
    };
    let mut ui = simulator(STRIP, view.view());
    let at = monitor_knob(&mut ui, "50%");
    drive(
        &mut ui,
        &drag_steps(
            at,
            &[Point::new(at.x + 20.0, at.y), Point::new(at.x + 44.0, at.y)],
        ),
    );
    let messages: Vec<_> = ui.into_messages().collect();
    let gains: Vec<f64> = messages
        .iter()
        .filter_map(|m| match m {
            Message::SetMonitorGainLive { gain } => Some(*gain),
            _ => None,
        })
        .collect();
    assert!(!gains.is_empty(), "{messages:?}");
    // Right is louder: 40 px of 160, past a click's 4, is a quarter of the
    // range.
    assert!((gains.last().unwrap() - level_after_drag(0.5, 40.0)).abs() < 1e-9);
    assert_eq!(level_after_drag(0.5, 40.0), 0.75);
    assert_eq!(level_after_drag(0.9, 80.0), 1.0);
    assert_eq!(messages.last(), Some(&Message::CommitAudioGains));
}

// The monitor knob had no double click back to where it starts, where the
// pan knob re-centers and the faders go back to 0 dB.
#[test]
fn a_double_click_puts_the_monitor_knob_back_off() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick, unhurried_tick};
    let mic = MicInput {
        monitor_gain: 0.5,
        ..MicInput::default()
    };
    let tracks = one_take();
    let view = || MixerStrip {
        mic,
        ..desk(&tracks, &[], true)
    };
    let mut ui = simulator(STRIP, view().view());
    let at = monitor_knob(&mut ui, "50%");
    ui.point_at(at);
    // At successive ticks of the clock the knob times its clicks by.
    drive(&mut ui, &drag_steps(at, &[Point::new(at.x + 3.0, at.y)]));
    let first: Vec<_> = ui.into_messages().collect();
    assert!(
        first.is_empty(),
        "a click alone sets nothing, wobble and all: {first:?}"
    );
    let mut ui = simulator(STRIP, view().view());
    ui.point_at(at);
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let _ = handled_at(unhurried_tick(), || ui.simulate([press(), release()]));
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(
        messages,
        vec![
            Message::SetMonitorGainLive {
                gain: AppSettingsService::DEFAULT_MONITOR_GAIN
            },
            Message::CommitAudioGains,
        ]
    );
    assert_eq!(AppSettingsService::DEFAULT_MONITOR_GAIN, 0.0);
    // Nor does a click then a drag of it, which goes on from where it is, or
    // two clicks apart.
    let mut ui = simulator(STRIP, view().view());
    ui.point_at(at);
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let second = drag_steps(at, &[Point::new(at.x + 44.0, at.y)]);
    handled_at(unhurried_tick(), || drive(&mut ui, &second));
    let messages: Vec<_> = ui.into_messages().collect();
    let gain = level_after_drag(0.5, 40.0);
    assert_eq!(
        messages,
        vec![
            Message::SetMonitorGainLive { gain },
            Message::CommitAudioGains
        ]
    );
    let mut ui = simulator(STRIP, view().view());
    for (at, when) in [
        (Point::new(at.x - 5.0, at.y), tick()),
        (Point::new(at.x + 5.0, at.y), unhurried_tick()),
    ] {
        ui.point_at(at);
        let _ = handled_at(when, || ui.simulate([press(), release()]));
    }
    assert!(ui.into_messages().next().is_none(), "two clicks apart");
}

#[test]
fn a_locked_monitor_reads_speaker_and_ignores_the_pointer() {
    let mic = MicInput {
        monitor_allowed: false,
        monitor_gain: 0.8,
        ..MicInput::default()
    };
    let tracks = one_take();
    let view = MixerStrip {
        mic,
        ..desk(&tracks, &[], true)
    };
    let mut ui = simulator(STRIP, view.view());
    assert!(text_at(&mut ui, "spkr", 0).is_some());
    let at = monitor_knob(&mut ui, "spkr");
    drive(&mut ui, &drag_steps(at, &[Point::new(at.x + 40.0, at.y)]));
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(
        !messages.iter().any(|m| matches!(
            m,
            Message::SetMonitorGainLive { .. } | Message::CommitAudioGains
        )),
        "{messages:?}"
    );
}

// The monitor knob's tooltip read "Monitor level" alone, though a double
// click puts it back off, where every other resettable control says so; a
// locked one still says why it is locked, and nothing of a reset.
#[test]
fn the_monitor_knob_says_a_double_click_resets_it() {
    use crate::ui::core::widgets::controls::RESET_HINT;
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    let tracks = one_take();
    let strip = |allowed| MixerStrip {
        mic: MicInput {
            monitor_allowed: allowed,
            monitor_gain: 0.5,
            ..MicInput::default()
        },
        ..desk(&tracks, &[], true)
    };
    let at = monitor_knob(&mut simulator(STRIP, strip(true).view()), "50%");
    let hinted = format!("{MONITOR_TIP}\n{RESET_HINT}");
    assert!(tip_reads(STRIP, at, strip(true).view(), &hinted));
    let at = monitor_knob(&mut simulator(STRIP, strip(false).view()), "spkr");
    let why = monitor_lock_message(&strip(false).mic).expect("locked");
    assert!(tip_reads(STRIP, at, strip(false).view(), why));
    assert!(!tip_reads(STRIP, at, strip(false).view(), &hinted));
}

#[test]
fn r_records_and_i_arms_the_mic_as_the_toolbar_does() {
    let tracks = one_take();
    let mut ui = simulator(STRIP, desk(&tracks, &[], true).view());
    ui.click(nth("R", 0)).expect("R");
    ui.click(nth("I", 0)).expect("I");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![Message::StartRecording, Message::ToggleInputMonitor]
    );
    // A take in flight: R ends it.
    let taking = MixerStrip {
        mic: MicInput {
            taking: true,
            ..MicInput::default()
        },
        ..desk(&tracks, &[], true)
    };
    let mut ui = simulator(STRIP, taking.view());
    ui.click(nth("R", 0)).expect("R");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![Message::StopRecording]
    );
}

#[test]
fn the_db_fields_read_with_a_true_minus_sign() {
    assert_eq!(strip_db(1.0), "0.0");
    assert_eq!(strip_db(0.8), MASTER_DB);
    assert_eq!(strip_db(0.0), "\u{2212}∞");
    assert_eq!(record_gain_label(12.0), "+12.0");
    assert_eq!(record_gain_label(0.0), "+0.0");
    assert_eq!(record_gain_label(-3.5), "\u{2212}3.5");
    // Just under zero it read "−0.0".
    assert_eq!(record_gain_label(-0.04), "+0.0");
}

#[test]
fn the_monitor_readout_and_its_lock() {
    let mic = |allowed, gain, mark| MicInput {
        monitor_allowed: allowed,
        monitor_gain: gain,
        suggest_headphones_mark: mark,
        ..MicInput::default()
    };
    assert_eq!(monitor_readout(&mic(false, 0.7, false)), "spkr");
    assert_eq!(monitor_readout(&mic(true, 0.0005, false)), "off");
    assert_eq!(monitor_readout(&mic(true, 0.355, false)), "36%");
    assert_eq!(monitor_lock_message(&mic(true, 0.5, true)), None);
    assert!(monitor_lock_message(&mic(false, 0.5, true))
        .is_some_and(|m| m.contains("\u{201c}Headphones only\u{201d} in Settings")));
    assert_eq!(
        monitor_lock_message(&mic(false, 0.5, false)),
        Some("Hearing yourself is off on this output so speakers can\u{2019}t feed back.")
    );
}

#[test]
fn the_record_gain_maps_onto_the_rec_fader() {
    assert_eq!(record_gain_position(0.0), 0.0);
    assert_eq!(record_gain_position(20.0), 0.5);
    assert_eq!(record_gain_position(55.0), 1.0);
    assert_eq!(record_gain_at(0.25), 10.0);
}

// ---------------------------------------------------------- the colors

#[test]
fn a_take_without_a_tint_keeps_a_stable_color_from_its_id() {
    let mut tinted = (*take(1)).clone();
    tinted.color_value = Some(0xFF22_CC44);
    assert_eq!(track_accent(&tinted), argb(0xFF22_CC44));
    let backing = AudioTrack::new(
        "acc",
        AudioTrackKind::Reference,
        "Original",
        DateTime::local_ymd(2026, 1, 1),
    );
    // The strip's cap is its lane's colour: the backing's neutral, a take's
    // its own, by its id.
    assert_eq!(track_accent(&backing), Studio::TRACK_BACKING);
    assert_eq!(track_accent(&take(2)), take_color(&take(2)));
    assert_eq!(
        track_accent(&take(2)),
        Studio::default_track_color(&take(2).id)
    );
    // A bus's cap is its lane's: periwinkle untinted.
    assert_eq!(bus_accent(&fx_bus("a", "Verb")), Studio::TRACK_PERIWINKLE);
}

#[test]
fn a_route_reads_its_bus_name_or_the_master() {
    let buses = vec![fx_bus("a", "Verb")];
    assert_eq!(bus_name(&buses, None), "Master");
    assert_eq!(bus_name(&buses, Some("a")), "Verb");
    assert_eq!(bus_name(&buses, Some("gone")), "Master");
}

// A double click put a mixer fader back at 0 dB, and nothing said so.
#[test]
fn a_mixer_fader_says_a_double_click_resets_it() {
    use crate::ui::core::widgets::controls::RESET_HINT;
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    use iced::widget::container;
    let fader = |tip: &'static str| -> Element<'static, Message> {
        container(fader_meters(
            0.5,
            Vec::new(),
            Some(FaderInput {
                on_changed: Rc::new(|_| Message::CommitAudioGains),
                on_change_end: Message::CommitAudioGains,
                reset: 1.0,
                next: level_step,
                tip,
                types: Ask::default(),
            }),
        ))
        .padding(20)
        .height(200)
        .into()
    };
    let size = Size::new(200.0, 240.0);
    let at = Point::new(20.0 + FADER_WIDTH / 2.0, 100.0);
    for tip in [FADER_TIP, RECORD_GAIN_TIP] {
        assert!(
            tip_reads(size, at, fader(tip), &format!("{tip}\n{RESET_HINT}")),
            "{tip}"
        );
    }
    // A meter alone, with no fader to reset, has none.
    let meter: Element<'static, Message> = container(fader_meters(0.5, Vec::new(), None))
        .padding(20)
        .height(200)
        .into();
    assert!(!tip_reads(
        size,
        at,
        meter,
        &format!("{FADER_TIP}\n{RESET_HINT}")
    ));
}

// Such a name lay past its strip's right edge, on the next one's
// (`ui/right_to_left.rs`).
#[test]
fn a_name_that_reads_from_the_right_lies_on_its_strip() {
    use crate::ui::core::widgets::animated::testing::Frames as Window;
    let words = ["مرحبا", "שיר", "Take 3"];
    let named = |(n, name): (usize, &&str)| {
        let mut take = (*take(n)).clone();
        take.display_name = name.to_string();
        Arc::new(take)
    };
    let tracks: Vec<_> = words.iter().enumerate().map(named).collect();
    let windows = [Some(Window::in_software(STRIP)), Window::on_a_gpu(STRIP)];
    for mut window in windows.into_iter().flatten() {
        window.frame(desk(&tracks, &[], true).view(), &[], Instant::now());
        let mut ui = simulator(STRIP, desk(&tracks, &[], true).view());
        for name in words {
            let at = text_at(&mut ui, name, 0).expect("its name");
            let row = |from: f32, to: f32| {
                window.ink(Point::new(from, at.y), Point::new(to, at.y + at.height))
            };
            assert!(row(at.x, at.x + at.width) > 0x80, "{name} at {at:?}");
            let beside = at.x + at.width + 2.0;
            assert!(row(beside, beside + 12.0) < 0x80, "nothing beside {name}");
        }
    }
}

// ------------------------------------------------------- from the keyboard

/// What a message sets, and to what: dB for a level.
fn set_to(message: &Message) -> (&'static str, f64) {
    let db = |level: f64| 20.0 * level.log10();
    match message {
        Message::SetMonitorGainLive { gain } => ("monitor", *gain),
        Message::SetRecordGainDbLive { db } => ("record gain", *db),
        Message::SetTrackPanLive { id, pan } if id == "t0" => ("take's pan", *pan),
        Message::SetTrackVolumeLive { id, volume } if id == "t0" => ("take's level", db(*volume)),
        Message::SetBusPanLive { id, pan } if id == "b" => ("bus's pan", *pan),
        Message::SetBusVolumeLive { id, volume } if id == "b" => ("bus's level", db(*volume)),
        Message::SetMasterVolumeLive { gain } => ("master's level", db(*gain)),
        other => panic!("{other:?}"),
    }
}

// The dB under a fader was a number to read, not one to type.
#[test]
fn a_db_field_takes_what_is_typed_in_it_up_to_the_faders_ends() {
    use crate::ui::core::widgets::focus_ring::testing::{key, typed};
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use iced::keyboard::key::Named;

    let tracks = take_at(0.5);
    let buses = [Arc::new(FxBus {
        volume: 0.25,
        ..FxBus::clone(&fx_bus("b", "Hall"))
    })];
    let desk = MixerStrip {
        mic: MicInput {
            record_gain_db: 12.0,
            ..MicInput::default()
        },
        ..desk(&tracks, &buses, true)
    };
    let size = Size::new(900.0, 400.0);
    let mut ui = simulator(size, desk.view());
    let off = f64::NEG_INFINITY;
    let (take, bus) = (strip_db(0.5), strip_db(0.25));
    // Each number, and what three texts set it to: one in its range, one past
    // an end, one in words.
    let fields = [
        (
            "+12.0",
            "record gain",
            [6.5, 40.0, 0.0],
            Message::CommitAudioGains,
        ),
        (
            &*take,
            "take's level",
            [-6.5, 0.0, off],
            Message::CommitTrackVolume,
        ),
        (&*bus, "bus's level", [-6.5, 0.0, off], Message::CommitFx),
        (
            MASTER_DB,
            "master's level",
            [-6.5, 0.0, off],
            Message::CommitMasterVolume,
        ),
    ];
    let mut window = Window::new(size, || page_scope(desk.view()));
    for (label, what, to, save) in fields {
        let at = text_at(&mut ui, label, 0).unwrap_or_else(|| panic!("{label}"));
        let half = if to[0] > 0.0 { "6,5" } else { "\u{2212}6.5 dB" };
        for (text, to) in [(half, to[0]), ("+90", to[1]), ("-\u{221E}", to[2])] {
            let sent = window.type_over(at.center(), text);
            assert_eq!(sent.len(), 2, "{what}: {sent:?}");
            let (it, value) = set_to(&sent[0]);
            assert_eq!(it, what);
            assert!(
                value == to || (value - to).abs() < 1e-6,
                "{text}: {value}, not {to}"
            );
            assert_eq!(sent[1], save);
        }
        assert_eq!(window.type_over(at.center(), "loud"), []);
        // From its fader, by Return.
        let above = Point::new(at.center_x() - 12.0, at.y - 40.0);
        window.reach(above);
        assert_eq!(window.does(key(Named::Enter)), []);
        assert_eq!(window.all(&typed("3")), []);
        let sent = window.does(key(Named::Enter));
        assert_eq!(sent.len(), 2, "{what}: {sent:?}");
        assert_eq!(set_to(&sent[0]).0, what);
    }
}

// No key moved a fader or a knob of the mixer.
#[test]
fn the_keys_move_each_fader_and_knob_of_the_desk_and_save_a_run_of_them_once() {
    use crate::ui::core::widgets::animated::testing::MS;
    use crate::ui::core::widgets::focus_ring::testing::{key, shift, up};
    use crate::ui::core::widgets::focus_ring::RUN_END;
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use iced::keyboard::key::Named;

    let mut take = AudioTrack::clone(&take_at(0.5)[0]);
    take.pan = 0.2;
    let tracks = [Arc::new(take)];
    let buses = [Arc::new(FxBus {
        volume: 0.25,
        pan: -0.5,
        ..FxBus::clone(&fx_bus("b", "Hall"))
    })];
    let desk = MixerStrip {
        mic: MicInput {
            monitor_gain: 0.5,
            record_gain_db: 12.0,
            ..MicInput::default()
        },
        ..desk(&tracks, &buses, true)
    };
    let size = Size::new(900.0, 400.0);
    let mut ui = simulator(size, desk.view());
    // (Of the fader over a dB field, a place on its column's lower part.)
    let over = |ui: &mut Simulator<'_, Message>, field: &str, meters: usize| {
        let field = text_at(ui, field, 0).unwrap_or_else(|| panic!("{field}"));
        let column = field.center_x() - fader_meters_width(meters) / 2.0 + FADER_WIDTH / 2.0;
        Point::new(column, field.y - 40.0)
    };
    // Each one's place, what it is, where it is, and where ↑, ⇧↓, Home and
    // End take it from there.
    let off = f64::NEG_INFINITY;
    let controls = [
        (
            monitor_knob(&mut ui, "50%"),
            ("monitor", 0.51, 0.4, 0.0, 1.0),
            Message::CommitAudioGains,
        ),
        (
            over(&mut ui, "+12.0", 1),
            ("record gain", 12.5, 9.0, 0.0, 40.0),
            Message::CommitAudioGains,
        ),
        (
            monitor_knob(&mut ui, "R20"),
            ("take's pan", 0.21, 0.1, -1.0, 1.0),
            Message::CommitTrackVolume,
        ),
        (
            over(&mut ui, &strip_db(0.5), 2),
            ("take's level", -6.0, -9.0, off, 0.0),
            Message::CommitTrackVolume,
        ),
        (
            monitor_knob(&mut ui, "L50"),
            ("bus's pan", -0.49, -0.6, -1.0, 1.0),
            Message::CommitFx,
        ),
        (
            over(&mut ui, &strip_db(0.25), 2),
            ("bus's level", -12.0, -15.0, off, 0.0),
            Message::CommitFx,
        ),
        (
            over(&mut ui, MASTER_DB, 2),
            ("master's level", -1.5, -3.0, off, 0.0),
            Message::CommitMasterVolume,
        ),
    ];
    let mut window = Window::new(size, || page_scope(desk.view()));
    for (at, (what, fine, coarse, least, most), save) in controls {
        // The pointer over it does not make the keys its own.
        window.frames.point_at(at);
        assert_eq!(window.does(key(Named::ArrowUp)), [], "{what}");
        window.reach(at);
        for (event, to) in [
            (key(Named::ArrowUp), fine),
            (key(Named::ArrowRight), fine),
            (shift(Named::ArrowDown), coarse),
            (key(Named::PageDown), coarse),
            (key(Named::Home), least),
            (key(Named::End), most),
        ] {
            let sent = window.does(event);
            assert_eq!(sent.len(), 1, "{what}: {sent:?}");
            let (it, value) = set_to(&sent[0]);
            assert_eq!(it, what);
            assert!(
                value == to || (value - to).abs() < 1e-6,
                "{sent:?}, not {to}"
            );
        }
        window.does(up(Named::End));
        assert_eq!(window.wait(RUN_END - MS), []);
        assert_eq!(window.wait(MS), [save], "{what}");
        // The ring gone, so are the keys.
        window.does(press());
        window.does(release());
        window.wait(RUN_END);
        assert_eq!(window.ring(), None);
    }
}

#[test]
fn a_locked_monitor_takes_no_key() {
    use crate::ui::core::widgets::focus_traversal::testing::stops;
    let of = |monitor_allowed| {
        let desk = MixerStrip {
            mic: MicInput {
                monitor_allowed,
                ..MicInput::default()
            },
            ..desk(&[], &[], true)
        };
        let mut ui = simulator(STRIP, desk.view());
        let reading = if monitor_allowed { "off" } else { "spkr" };
        let knob = monitor_knob(&mut ui, reading);
        let mut frames = crate::ui::core::widgets::animated::testing::Frames::new(STRIP);
        let stops = stops(|operation| frames.operate(desk.view(), operation));
        stops.iter().any(|stop| stop.drawn.contains(knob))
    };
    assert_eq!((of(true), of(false)), (true, false));
}
