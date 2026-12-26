//! The analysis lanes' tests:
//!
//! - `analysis_lanes_test.dart`: the spectrogram, power and loudness lanes
//!   (and the whole fold-out, the pitch lane among them; its own cases are
//!   `pitch_lane`'s) rendered against the analysis the REAL DSP produces for
//!   degenerate audio and over degenerate spans; and the marker lanes' range
//!   drag (ordered, held in times across a page flip, never from a trackpad
//!   swipe).
//! - The loudness half of `lane_painter_window_test.dart`: the windowed
//!   envelope draws exactly the whole-take pixels, and nothing outside its
//!   box. (The pitch half is `pitch_lane`'s, the formant dots
//!   `spectrogram_painter`'s.)
//! - The loudness half of `analysis_frame_timing_test.dart`: the envelope
//!   swells at the onset, frames drawn at their window centres.
//! - The lane half of `playhead_repaint_test.dart` ("an expanded take
//!   repaints its playheads and the power spectrum per tick, nothing
//!   else"): a playhead tick or a screen notification leaves the loudness
//!   envelope's recording alone. The rest of that file needs the detail
//!   screen.
//! - The lane side of `marker_dialogs_test.dart`: a drag hands the editors
//!   its range in time order (the too-short-range title is the note
//!   editor's).
//!
//! A lane "renders" when the headless renderer draws it — layout, every
//! canvas and every text — without a panic (Flutter's `takeException`).

use std::f64::consts::PI;
use std::panic::{catch_unwind, AssertUnwindSafe};

use iced::advanced::renderer::Headless;
use iced::widget::{column, row};
use iced::{Font, Pixels, Settings};
use iced_test::runtime::user_interface::{self, UserInterface};
use iced_test::selector::Candidate;
use iced_test::Simulator;
use vocara_model::models::audio_track::AudioTrackKind;
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::technique_marker::TechniqueMarker;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::dart_num::pow_f64;
use vocara_services::audio_dsp::{compute_spectrogram, compute_voice_metrics, AnalysisParams};

use super::*;
use crate::ui::core::theme::app_theme;
use crate::ui::core::widgets::painter::testing::assert_alike;
use crate::ui::song_practice_detail::widgets::live_spectrogram::tests::{raster, sine, Raster};
use crate::ui::song_practice_detail::widgets::live_ui::{
    move_to, press, redraw, release, right_click, LiveUi,
};

const SR: i64 = 48000;
const HOP: i64 = 512;
const FFT: i64 = 2048;

fn at() -> DateTime {
    DateTime::utc_ymd(2026, 1, 1)
}

fn track(start_ms: i64, duration_ms: i64) -> AudioTrack {
    AudioTrack::new("t1", AudioTrackKind::Vocal, "Take 1", at()).with_audio(
        "/x.wav",
        start_ms,
        duration_ms,
        Vec::new(),
    )
}

/// The analysis the real DSP produces for `samples`.
struct Analysis {
    metrics: Option<Arc<VoiceMetrics>>,
    spectrogram: Option<Arc<Spectrogram>>,
}

fn analyzed(samples: &[f32]) -> Analysis {
    let params = AnalysisParams::default();
    Analysis {
        metrics: Some(Arc::new(compute_voice_metrics(samples, SR, params))),
        spectrogram: Some(Arc::new(compute_spectrogram(samples, SR, params))),
    }
}

/// The take image for `spec`, rendered (as the screen's task would land it).
fn image_for(spec: Option<&Arc<Spectrogram>>) -> LaneImage {
    let mut image = LaneImage::new();
    if let Some(request) = image.sync_request(spec) {
        image.rendered(request.run());
    }
    image
}

/// Draws `element` in a 1440-wide window `height` tall; panics surface.
fn render(element: Element<'_, Message>, height: f32) {
    let mut ui = Simulator::with_size(Settings::default(), Size::new(1440.0, height), element);
    ui.snapshot(&app_theme()).expect("the lane renders");
}

/// Every lane over one (track, span, analysis) combination, one at a time —
/// a lane that panics must not be masked by a sibling, and the failure names
/// which one — then the whole fold-out with every lane on.
fn pump_lanes(
    track: &AudioTrack,
    timeline_ms: i64,
    analysis: &Analysis,
    view_start_ms: i64,
    position_ms: i64,
    loading: bool,
) {
    let image = image_for(analysis.spectrogram.as_ref());
    fn boxed<'b>(
        f: impl Fn() -> Element<'b, Message> + 'b,
    ) -> Box<dyn Fn() -> Element<'b, Message> + 'b> {
        Box::new(f)
    }
    let lanes = [
        (
            "Spectrogram",
            boxed(|| {
                spectrogram_lane(
                    track,
                    timeline_ms,
                    view_start_ms,
                    position_ms,
                    loading,
                    analysis.spectrogram.clone(),
                    Some(&image),
                )
            }),
        ),
        (
            "Power",
            boxed(|| {
                power_lane(
                    track,
                    position_ms,
                    loading,
                    analysis.spectrogram.as_deref(),
                    analysis.metrics.as_deref(),
                )
            }),
        ),
        (
            "Loudness",
            boxed(|| {
                loudness_lane(
                    track,
                    timeline_ms,
                    view_start_ms,
                    position_ms,
                    loading,
                    analysis.metrics.clone(),
                )
            }),
        ),
        (
            "Notes",
            boxed(|| notes_lane(track, timeline_ms, view_start_ms, position_ms)),
        ),
        (
            "Techniques",
            boxed(|| technique_lane(track, timeline_ms, view_start_ms, position_ms)),
        ),
        (
            "All",
            boxed(|| {
                analysis_lanes(
                    track,
                    AnalysisLane::ALL.into_iter().collect(),
                    timeline_ms,
                    position_ms,
                )
                .view_start_ms(view_start_ms)
                .metrics(loading, analysis.metrics.clone())
                .spectrogram(loading, analysis.spectrogram.clone(), &image)
                .into()
            }),
        ),
    ];
    for (name, lane) in lanes {
        let drawn = catch_unwind(AssertUnwindSafe(|| render(lane(), 900.0)));
        assert!(drawn.is_ok(), "the {name} lane panicked");
    }
}

/// A take carrying a note and a technique marker of each kind, so the marker
/// lanes have chips to place.
fn annotated(start_ms: i64, duration_ms: i64) -> AudioTrack {
    let mut t = track(start_ms, duration_ms);
    t.notes = vec![
        note("n1", 200, None, "breath"),
        note(
            "n2",
            300,
            Some(900),
            "a long phrase that runs on and on and on",
        ),
    ];
    t.technique_markers = vec![
        marker("m1", 100, None, "Twang"),
        marker("m2", 400, Some(800), "Belt"),
    ];
    t
}

fn note(id: &str, start: i64, end: Option<i64>, content: &str) -> PracticeNote {
    PracticeNote {
        id: id.into(),
        position_ms: start,
        end_ms: end,
        content: content.into(),
        created_at: at(),
        updated_at: at(),
    }
}

fn marker(id: &str, start: i64, end: Option<i64>, name: &str) -> TechniqueMarker {
    TechniqueMarker {
        id: id.into(),
        position_ms: start,
        end_ms: end,
        technique_id: "tech".into(),
        technique_name: name.into(),
        created_at: at(),
        updated_at: at(),
    }
}

// ------------------------------------------------- analysis_lanes_test

#[test]
fn a_normal_take_renders_in_every_lane() {
    let analysis = analyzed(&sine(48000, 220.0, SR as f64));
    pump_lanes(&annotated(0, 1000), 20000, &analysis, 0, 250, false);
}

#[test]
fn a_silent_take_renders_in_every_lane() {
    pump_lanes(
        &annotated(0, 1000),
        20000,
        &analyzed(&[0.0; 48000]),
        0,
        250,
        false,
    );
}

#[test]
fn audio_carrying_non_finite_samples_renders_in_every_lane() {
    let mut data = sine(48000, 220.0, SR as f64);
    data[100] = f32::NAN;
    data[200] = f32::INFINITY;
    data[300] = f32::NEG_INFINITY;
    pump_lanes(&annotated(0, 1000), 20000, &analyzed(&data), 0, 250, false);
}

#[test]
fn a_take_stopped_after_one_buffer_renders_in_every_lane() {
    pump_lanes(
        &annotated(0, 5),
        20000,
        &analyzed(&sine(256, 220.0, SR as f64)),
        0,
        250,
        false,
    );
}

#[test]
fn no_analysis_yet_renders_in_every_lane() {
    let none = Analysis {
        metrics: None,
        spectrogram: None,
    };
    pump_lanes(&annotated(0, 1000), 20000, &none, 0, 250, true);
    // Loading hides even analysis already in hand; without it, each lane
    // says what can be analyzed.
    let t = track(0, 1000);
    for lane in [
        spectrogram_lane(&t, 20000, 0, 250, true, None, None),
        power_lane(&t, 250, true, None, None),
        loudness_lane(&t, 20000, 0, 250, true, None),
    ] {
        let mut ui = iced_test::simulator(lane);
        assert!(ui.find(ANALYZING_HINT).is_ok());
    }
    for (lane, hint) in [
        (
            spectrogram_lane(&t, 20000, 0, 250, false, None, None),
            NO_SPECTROGRAM_HINT,
        ),
        (power_lane(&t, 250, false, None, None), NO_POWER_HINT),
        (
            loudness_lane(&t, 20000, 0, 250, false, None),
            NO_LOUDNESS_HINT,
        ),
    ] {
        let mut ui = iced_test::simulator(lane);
        assert!(ui.find(hint).is_ok(), "{hint}");
    }
}

#[test]
fn loudness_with_no_frames_says_what_can_be_analyzed() {
    let empty = analyzed(&[]);
    assert_eq!(empty.metrics.as_ref().map(|m| m.frames), Some(0));
    let mut ui = iced_test::simulator(loudness_lane(
        &track(0, 1000),
        20000,
        0,
        250,
        false,
        empty.metrics,
    ));
    assert!(ui.find(NO_LOUDNESS_HINT).is_ok());
}

/// A recording of nothing (the microphone not allowed) was drawn as loud
/// from end to end as a take can be, "Peak −180 dB" beside it, and its pitch
/// lane was empty and said nothing, then "No singing found in this
/// recording.", under "— in tune". Its spectrogram and its power lane were
/// empty plots.
#[test]
fn the_lanes_of_a_silent_take_say_so() {
    let texts = |samples: &[f32]| {
        let analysis = analyzed(samples);
        let t = track(0, 1000);
        let image = LaneImage::default();
        let lane = |lane| {
            analysis_lanes(&t, [lane].into(), 20000, 250)
                .metrics(false, analysis.metrics.clone())
                .spectrogram(false, analysis.spectrogram.clone(), &image)
        };
        let lanes = [
            loudness_lane(&t, 20000, 0, 250, false, analysis.metrics.clone()),
            super::super::pitch_lane::pitch_lane(
                &t,
                20000,
                250,
                200.0,
                false,
                analysis.metrics.clone(),
            )
            .into(),
            lane(AnalysisLane::Spectrogram).into(),
            lane(AnalysisLane::Power).into(),
        ];
        lanes.map(|lane| {
            let mut found = Vec::new();
            let _ = iced_test::simulator(lane).find(|c: Candidate<'_>| {
                if let Candidate::Text { content, .. } = c {
                    found.push(content.to_string());
                }
                None::<()>
            });
            found
        })
    };
    let says = |lane: &[String], hint: &str| lane.iter().any(|t| t == hint);
    let [loudness, pitch, spectrogram, power] = texts(&vec![0.0; SR as usize]);
    assert_eq!(loudness, ["Loudness", SILENT_HINT]);
    assert_eq!(pitch, ["Pitch", SILENT_HINT]);
    assert!(says(&spectrogram, SILENT_HINT), "{spectrogram:?}");
    assert!(!says(&spectrogram, "Up to 5 kHz"), "{spectrogram:?}");
    assert!(says(&power, SILENT_HINT), "{power:?}");
    // One sung at -80 dBFS is quiet, not silent.
    let quiet: Vec<f32> = sine(SR as usize, 220.0, SR as f64)
        .iter()
        .map(|v| v * 0.0002)
        .collect();
    let lanes = texts(&quiet);
    assert!(lanes[0][1].starts_with("Peak −"), "{lanes:?}");
    assert!(lanes[1][1].starts_with("A3 · avg"), "{lanes:?}");
    assert!(!lanes.iter().any(|lane| says(lane, SILENT_HINT)));
    // Noise is not silence, and has no singing in it.
    let mut last = 1u32;
    let noise: Vec<f32> = std::iter::repeat_with(|| {
        last = last.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (f64::from(last) / f64::from(u32::MAX) * 0.02 - 0.01) as f32
    })
    .take(SR as usize)
    .collect();
    let [_, pitch, spectrogram, _] = texts(&noise);
    let unsung = super::super::voiceprint_view::NOTHING_SUNG_HINT;
    assert_eq!(pitch, ["Pitch", unsung]);
    assert!(says(&spectrogram, "Up to 5 kHz"), "{spectrogram:?}");
}

#[test]
fn degenerate_spans_render() {
    let analysis = analyzed(&sine(48000, 220.0, SR as f64));
    // A zero-length timeline is not divided by.
    pump_lanes(&annotated(0, 1000), 0, &analysis, 0, 250, false);
    // A zero-length TAKE.
    pump_lanes(&annotated(0, 0), 20000, &analysis, 0, 250, false);
    // A viewport scrolled past the end.
    pump_lanes(&annotated(0, 1000), 20000, &analysis, 999_999, 250, false);
    // A take starting beyond the timeline.
    pump_lanes(&annotated(999_999, 1000), 20000, &analysis, 0, 250, false);
    // The playhead far outside the take (a day in).
    pump_lanes(&annotated(0, 1000), 20000, &analysis, 0, 86_400_000, false);
}

#[test]
fn the_lanes_show_their_labels_and_chips() {
    let analysis = analyzed(&sine(4800, 220.0, SR as f64));
    let image = image_for(analysis.spectrogram.as_ref());
    let t = annotated(0, 1000);
    let lanes = analysis_lanes(&t, AnalysisLane::ALL.into_iter().collect(), 2000, 250)
        .metrics(false, analysis.metrics.clone())
        .spectrogram(false, analysis.spectrogram.clone(), &image);
    let mut ui = Simulator::with_size(
        Settings::default(),
        Size::new(1440.0, 900.0),
        Element::from(lanes),
    );
    for label in [
        // The tabs, which the lanes' header cells repeat.
        "Pitch",
        "Loudness",
        "Spectrogram",
        "Power",
        "Notes",
        "Techniques",
        // The header cells' own.
        "Power spectrum",
        "At the playhead",
        "2 notes",
        "2 markers",
        // The markers.
        "breath",
        "Twang",
        "Belt",
    ] {
        assert!(ui.find(label).is_ok(), "{label}");
    }
    // Only the lanes that are on.
    let only_notes = analysis_lanes(&t, BTreeSet::from([AnalysisLane::Notes]), 2000, 250);
    let mut ui = iced_test::simulator(Element::from(only_notes));
    assert!(ui.find("2 notes").is_ok());
    assert!(ui.find("Power spectrum").is_err());
    assert!(ui.find("2 markers").is_err());
    assert!(ui.find("Loudness").is_ok(), "every tab, on or off");
}

// A take whose only clip was deleted read "Pitch is available for recorded
// WAV takes." in its Pitch lane, as if its format were the trouble; its
// other analysis lanes alike.
#[test]
fn an_empty_takes_analysis_lanes_say_it_has_no_audio() {
    use crate::ui::song_practice_detail::widgets::mixer_shared::testing::nth;
    let empty = AudioTrack::new("t1", AudioTrackKind::Vocal, "Take 1", at());
    let lanes = [
        AnalysisLane::Pitch,
        AnalysisLane::Loudness,
        AnalysisLane::Spectrogram,
        AnalysisLane::Power,
    ];
    let mut ui = Simulator::with_size(
        Settings::default(),
        Size::new(1440.0, 900.0),
        Element::from(analysis_lanes(&empty, lanes.into_iter().collect(), 2000, 0)),
    );
    for n in 0..lanes.len() {
        assert!(ui.find(nth(NO_AUDIO_HINT, n)).is_ok(), "lane {n} says so");
    }
    for hint in [NO_SPECTROGRAM_HINT, NO_POWER_HINT, NO_LOUDNESS_HINT] {
        assert!(ui.find(hint).is_err(), "{hint}");
    }
    assert!(ui
        .find("Pitch is available for recorded WAV takes.")
        .is_err());
    // A take with audio but no analysis still says what it is available
    // for.
    let t = track(0, 1000);
    let mut ui = Simulator::with_size(
        Settings::default(),
        Size::new(1440.0, 900.0),
        Element::from(analysis_lanes(&t, lanes.into_iter().collect(), 2000, 0)),
    );
    assert!(ui.find(NO_AUDIO_HINT).is_err());
    assert!(ui.find(NO_LOUDNESS_HINT).is_ok());
}

#[test]
fn a_chip_toggles_its_lane() {
    let t = track(0, 1000);
    let mut ui = iced_test::simulator(Element::from(analysis_lanes(
        &t,
        BTreeSet::from([AnalysisLane::Pitch]),
        2000,
        0,
    )));
    let _ = ui.click("Power").expect("the Power chip");
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(matches!(
        messages.as_slice(),
        [Message::ToggleLane {
            track_id,
            lane: AnalysisLane::Power
        }] if track_id == "t1"
    ));
}

#[test]
fn a_lane_lacking_data_asks_once_per_revision_after_its_frame() {
    let t = track(0, 1000);
    let view = |lacks: bool, revision: u64| {
        Element::from(
            analysis_lanes(&t, BTreeSet::from([AnalysisLane::Pitch]), 2000, 0)
                .lacks_data(lacks, revision),
        )
    };
    let mut ui = LiveUi::new(Size::new(1440.0, 400.0));
    let heals = |messages: Vec<Message>| {
        messages
            .into_iter()
            .filter(|m| matches!(m, Message::HealLane(id) if id == "t1"))
            .count()
    };
    assert_eq!(heals(ui.run(view(false, 1), [redraw()])), 0);
    // Built lacking: asked after the frame, not during the build.
    assert_eq!(heals(ui.run(view(true, 1), [])), 0);
    assert_eq!(heals(ui.run(view(true, 1), [redraw()])), 1);
    // A rebuild with nothing new asks nothing.
    assert_eq!(heals(ui.run(view(true, 1), [redraw(), redraw()])), 0);
    // A notification of the screen rebuilds the lanes, which ask again.
    assert_eq!(heals(ui.run(view(true, 2), [redraw()])), 1);
}

#[test]
fn a_note_chip_edits_its_note_and_a_technique_chip_its_marker() {
    let t = annotated(0, 1000);
    let mut ui = Simulator::with_size(
        Settings::default(),
        Size::new(1440.0, 200.0),
        column![notes_lane(&t, 2000, 0, 0), technique_lane(&t, 2000, 0, 0)],
    );
    let _ = ui.click("breath").expect("the note's chip");
    let _ = ui.click("Belt").expect("the marker's chip");
    let messages: Vec<_> = ui.into_messages().collect();
    assert!(matches!(
        messages.as_slice(),
        [Message::EditNote(n), Message::EditTechnique(m)] if n == "n1" && m == "m2"
    ));
}

// ------------------------------------------- the range drag (marker lanes)

/// The notes lane over a minute-long take, a 10-second window from
/// `view_start` (follow-cursor moves it mid-gesture), in a 1440 × 56 window.
fn notes_view<'a>(t: &'a AudioTrack, view_start: i64) -> Element<'a, Message> {
    notes_lane(t, 10000, view_start, 0)
}

const LANE_W: f32 = 1440.0;
const LANE_CY: f32 = 28.0;

/// What a press at `from`, two moves of `by / 2` and a release added; the
/// release lands on `release_view`'s lane.
fn drag(ui: &mut LiveUi, t: &AudioTrack, from: f32, by: f32, release_view: i64) -> Vec<Message> {
    let mut out = ui.run(
        notes_view(t, 0),
        [
            move_to(from, LANE_CY),
            press(),
            move_to(from + by / 2.0, LANE_CY),
            move_to(from + by, LANE_CY),
        ],
    );
    // A frame between the moves and the release, as the app draws one.
    out.extend(ui.run(notes_view(t, release_view), [redraw(), release()]));
    out
}

fn added(messages: Vec<Message>) -> Vec<(i64, Option<i64>)> {
    messages
        .into_iter()
        .filter_map(|m| match m {
            Message::AddNote { start_ms, end_ms } => Some((start_ms, end_ms)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_scrolled_notes_lane_answers_as_at_rest() {
    use crate::ui::core::widgets::gesture::testing::assert_same_when_scrolled;
    let t = track(0, 60000);
    let size = Size::new(LANE_W, 2.0 * LANE_CY);
    let sent = assert_same_when_scrolled(size, &[Point::new(700.0, LANE_CY)], || notes_view(&t, 0));
    let ranges = added(sent);
    assert!(ranges.iter().any(|(_, end)| end.is_some()), "{ranges:?}");
}

#[test]
fn a_right_to_left_drag_commits_an_ordered_range() {
    let t = track(0, 60000);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let added = added(drag(&mut ui, &t, LANE_W - 100.0, -400.0, 0));
    let [(start, Some(end))] = added.as_slice() else {
        panic!("one range: {added:?}");
    };
    assert!(start < end);
}

// The range began where the first move past the slop took the pointer: pressed
// at 0:13.4 and moved 12 px at once, a note started at 0:14.1. It begins at
// the press, on either lane and in either direction, and where the view pages
// on before the first move as well.
#[test]
fn a_dragged_range_starts_where_it_was_pressed() {
    let t = track(0, 60000);
    let body_w = f64::from(LANE_W - TRACK_HEADER_W);
    let ms = |x: f32, view: i64| lane_ms_of(f64::from(x - TRACK_HEADER_W), 10000, view, body_w);
    let range = |by: f32, moved_view: i64, technique: bool| {
        let lane = |view| match technique {
            true => technique_lane(&t, 10000, view, 0),
            false => notes_view(&t, view),
        };
        let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
        let mut out = ui.run(lane(0), [move_to(800.0, LANE_CY), press()]);
        // One long move, as a quick drag begins.
        out.extend(ui.run(
            lane(moved_view),
            [redraw(), move_to(800.0 + by, LANE_CY), release()],
        ));
        let ranges: Vec<(i64, i64)> = out
            .into_iter()
            .filter_map(|m| match m {
                Message::AddNote { start_ms, end_ms }
                | Message::AddTechnique { start_ms, end_ms } => Some((start_ms, end_ms?)),
                _ => None,
            })
            .collect();
        ranges
    };
    for technique in [false, true] {
        assert_eq!(
            range(120.0, 0, technique),
            [(ms(800.0, 0), ms(920.0, 0))],
            "technique: {technique}"
        );
        assert_eq!(
            range(-120.0, 0, technique),
            [(ms(680.0, 0), ms(800.0, 0))],
            "technique: {technique}"
        );
        assert_eq!(
            range(120.0, 7800, technique),
            [(ms(800.0, 0), ms(920.0, 7800))],
            "technique: {technique}"
        );
    }
}

// The user scrolls the view under a held button (it does not follow the
// playhead meanwhile: `PlaybackController::hold_view`). A drag's range keeps
// the time it was pressed at, and its end goes with the timeline to what
// lies under the pointer now, where the next move took it before; a click
// adds its note at the time it was pressed on, not the one a page later that
// lies there on its release.
#[test]
fn a_page_flip_under_a_held_button_keeps_the_time_that_was_pressed() {
    let t = track(0, 60000);
    let body_w = f64::from(LANE_W - TRACK_HEADER_W);
    let from = TRACK_HEADER_W + (LANE_W - TRACK_HEADER_W) / 2.0 - 200.0;
    let ms = |x: f32, view: i64| lane_ms_of(f64::from(x - TRACK_HEADER_W), 10000, view, body_w);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let dragged = added(drag(&mut ui, &t, from, 240.0, 0));
    assert_eq!(dragged, [(ms(from, 0), Some(ms(from + 240.0, 0)))]);
    let flipped = added(drag(&mut ui, &t, from, 240.0, 7800));
    assert_eq!(flipped, [(ms(from, 0), Some(ms(from + 240.0, 7800)))]);

    let mut clicked = ui.run(notes_view(&t, 0), [move_to(from, LANE_CY), press()]);
    clicked.extend(ui.run(notes_view(&t, 7800), [redraw(), release()]));
    assert_eq!(added(clicked), [(ms(from, 0), None)]);
}

// Escape did nothing to a range being dragged, and the release opened the
// editor for it.
#[test]
fn escape_lets_go_of_a_range_being_dragged() {
    use iced::event::Status;
    use iced::keyboard::{key::Named, Key};

    let t = track(0, 60000);
    let escape = || iced_test::simulator::press_key(Key::Named(Named::Escape), None);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let inside = |ui: &mut LiveUi| ui.snapshot(notes_view(&t, 0)).pixel(850, 5);
    let bare = inside(&mut ui);
    ui.run(
        notes_view(&t, 0),
        [move_to(800.0, LANE_CY), press(), move_to(900.0, LANE_CY)],
    );
    assert_ne!(inside(&mut ui), bare, "the range shows");
    ui.run(notes_view(&t, 0), [escape()]);
    assert_eq!(inside(&mut ui), bare, "and is gone");
    let out = ui.run(notes_view(&t, 0), [move_to(950.0, LANE_CY), release()]);
    assert!(added(out).is_empty());

    // The key is the drag's then, not the page's (which lets go of the
    // selected clip on it); with no button held it is the page's.
    let window = Size::new(LANE_W, 56.0);
    let mut ui = Simulator::with_size(Settings::default(), window, notes_view(&t, 0));
    ui.point_at(Point::new(800.0, LANE_CY));
    assert_eq!(ui.simulate([escape()]), [Status::Ignored]);
    ui.simulate([press()]);
    assert_eq!(ui.simulate([escape()]), [Status::Captured]);
}

#[test]
fn a_two_finger_trackpad_swipe_adds_nothing() {
    // It reaches iced as a wheel scroll, and pans the timeline; over a
    // marker lane it once opened the editor for a range nobody drew.
    use crate::ui::core::widgets::pan_zoom::testing as pan_zoom;

    let t = track(0, 60000);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let mut sent = vec![(move_to(800.0, LANE_CY), None)];
    sent.extend(pan_zoom::swipe(
        &[(-60.0, 0.0), (-240.0, 0.0)],
        iced::time::Instant::now(),
    ));
    sent.push((redraw(), None));
    let messages = ui.run_sent(notes_view(&t, 0), sent);
    assert!(added(messages).is_empty());
}

#[test]
fn a_mouse_drag_still_adds_its_range() {
    let t = track(0, 60000);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let added = added(drag(&mut ui, &t, 800.0, 240.0, 0));
    let [(start, Some(end))] = added.as_slice() else {
        panic!("one range: {added:?}");
    };
    assert!(end > start);
}

#[test]
fn a_tap_on_the_lane_adds_a_point_where_it_landed() {
    let t = track(0, 60000);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let body_w = f64::from(LANE_W - TRACK_HEADER_W);
    let x = TRACK_HEADER_W + 300.0;
    let messages = ui.run(
        notes_view(&t, 2000),
        [move_to(x, LANE_CY), press(), release()],
    );
    assert_eq!(
        added(messages),
        vec![(lane_ms_of(300.0, 10000, 2000, body_w), None)]
    );
    // A press that wanders off vertically past the tap slop adds nothing.
    let messages = ui.run(
        notes_view(&t, 2000),
        [move_to(x, 5.0), press(), move_to(x, 50.0), release()],
    );
    assert!(added(messages).is_empty());
}

#[test]
fn the_technique_lane_adds_techniques() {
    let t = track(0, 60000);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let messages = ui.run(
        technique_lane(&t, 10000, 0, 0),
        [
            move_to(600.0, LANE_CY),
            press(),
            move_to(700.0, LANE_CY),
            move_to(800.0, LANE_CY),
            release(),
        ],
    );
    assert!(matches!(
        messages.as_slice(),
        [Message::AddTechnique { start_ms, end_ms: Some(end) }] if start_ms < end
    ));
}

#[test]
fn a_press_on_a_chip_is_the_chips_not_the_lanes() {
    let t = annotated(0, 1000);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    // The point note at 200 ms of a 2 s window: its pill starts there.
    let x = TRACK_HEADER_W + (LANE_W - TRACK_HEADER_W) * 0.1 + 10.0;
    let messages = ui.run(
        notes_lane(&t, 2000, 0, 0),
        [move_to(x, LANE_CY), press(), release()],
    );
    assert!(matches!(messages.as_slice(), [Message::EditNote(id)] if id == "n1"));
}

// A right-click (a Control-click comes as one) on a note's pill, a
// technique marker's, a range's or a cluster's did nothing, though one on
// the lane's clip opens its menu; then one on a note opened the note's
// editor, as a click does, where the others open a menu. It opens a menu on
// each: the note's, the marker's, the cluster's list.
#[test]
fn a_right_click_on_a_chip_opens_its_menu() {
    let mut t = annotated(0, 1000);
    t.notes.push(note("n3", 1500, None, "close"));
    t.notes.push(note("n4", 1510, None, "by"));
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    // 10 px into the chip of what starts at `ms` of the 2 s window.
    let x = |ms: f32| TRACK_HEADER_W + (LANE_W - TRACK_HEADER_W) * ms / 2000.0 + 10.0;
    let mut right = |lane: Element<'_, Message>, ms: f32| {
        let [down, up] = right_click();
        ui.run(lane, [move_to(x(ms), LANE_CY), down, up])
    };
    let opened = right(notes_lane(&t, 2000, 0, 0), 200.0);
    assert!(
        matches!(opened.as_slice(), [Message::NoteMenu(id)] if id == "n1"),
        "{opened:?}"
    );
    let opened = right(notes_lane(&t, 2000, 0, 0), 600.0);
    assert!(
        matches!(opened.as_slice(), [Message::NoteMenu(id)] if id == "n2"),
        "the range: {opened:?}"
    );
    let opened = right(notes_lane(&t, 2000, 0, 0), 1500.0);
    assert!(
        matches!(opened.as_slice(), [Message::NoteCluster(ids)] if ids == &["n3", "n4"]),
        "the cluster: {opened:?}"
    );
    let opened = right(technique_lane(&t, 2000, 0, 0), 100.0);
    assert!(
        matches!(opened.as_slice(), [Message::EditTechnique(id)] if id == "m1"),
        "{opened:?}"
    );
    let opened = right(technique_lane(&t, 2000, 0, 0), 600.0);
    assert!(
        matches!(opened.as_slice(), [Message::EditTechnique(id)] if id == "m2"),
        "the range: {opened:?}"
    );
    // The lane between them still takes none.
    let opened = right(technique_lane(&t, 2000, 0, 0), 1200.0);
    assert!(opened.is_empty(), "{opened:?}");
}

// A note at the lane's end was placed wholly past it: neither seen nor
// opened there. One near the end showed its glyph and a letter.
#[test]
fn a_note_at_the_lanes_end_shows_its_label_inside_the_lane_and_opens() {
    let mut t = track(0, 10000);
    t.notes = vec![
        note("near", 9600, None, "Sharp on the last word"),
        note("end", 10000, None, "Breath"),
    ];
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    for (id, label) in [("near", "Sharp on the last word"), ("end", "Breath")] {
        let shown = ui
            .find(notes_view(&t, 0), label)
            .unwrap_or_else(|| panic!("{label}"))
            .bounds();
        assert!(
            shown.x >= TRACK_HEADER_W && shown.x + shown.width <= LANE_W,
            "{label} inside the lane: {shown:?}"
        );
        let messages = ui.run(
            notes_view(&t, 0),
            [move_to(shown.center_x(), LANE_CY), press(), release()],
        );
        assert!(
            matches!(messages.as_slice(), [Message::EditNote(n)] if n == id),
            "{label}: {messages:?}"
        );
    }
}

// Notes close together drew their labels over each other, down to
// fragments ("E", "ʋ"), some notes hidden whole.
#[test]
fn a_notes_label_stops_where_the_next_note_starts_and_each_opens() {
    let mut t = track(0, 10000);
    t.notes = vec![
        note("a", 1000, None, "First note with a long label"),
        note("b", 1500, Some(3000), "A range that runs on"),
        note("c", 1520, None, "Squeezed"),
        note("d", 2000, None, "Last"),
    ];
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let x = |ms: i64| TRACK_HEADER_W + lane_x_of(ms, 10000, 0, body) as f32;
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let text = |ui: &mut LiveUi, label: &str| {
        ui.find(notes_view(&t, 0), label)
            .unwrap_or_else(|| panic!("{label}"))
            .bounds()
    };
    let a = text(&mut ui, "First note with a long label");
    assert!(a.x + a.width <= x(1500) + 0.5, "{a:?} stops at b");
    // c starts 2 px into b: b's label has no room, its glyph alone shows.
    let b = text(&mut ui, "A range that runs on");
    assert_eq!(b.width, 0.0, "{b:?} shows no text");
    let c = text(&mut ui, "Squeezed");
    assert!(c.x + c.width <= x(2000) + 0.5, "{c:?} stops at d");
    // Each opens from where it shows: a and d by their labels, b by its
    // bar past c, c by its glyph.
    for (id, at) in [
        ("a", a.x + 4.0),
        ("b", x(2800)),
        ("c", x(1520) + 10.0),
        ("d", x(2000) + 10.0),
    ] {
        let messages = ui.run(
            notes_view(&t, 0),
            [move_to(at, LANE_CY), press(), release()],
        );
        assert!(
            matches!(messages.as_slice(), [Message::EditNote(n)] if n == id),
            "{id}: {messages:?}"
        );
    }
}

// An empty take's lanes drew no playhead, while the loop's band crossed
// them; drawn, it must not cut "No audio in this take yet." in two.
#[test]
fn an_empty_lanes_hint_has_the_playhead_broken_around_it() {
    crate::ui::core::theme::font::install();
    let size = Size::new(600.0, 80.0);
    let white = |px: [u8; 4]| px[..3].iter().all(|&c| c > 200);
    let column = |position_ms: i64, x: usize| {
        let frame = LiveUi::new(size).snapshot(hint_with_playhead::<Message>(
            NO_AUDIO_HINT,
            position_ms,
            10_000,
            0,
        ));
        (0..80)
            .map(|y| white(frame.pixel(x, y)))
            .collect::<Vec<bool>>()
    };
    let text = hint_box(NO_AUDIO_HINT, size);
    // Through the hint (x 300): above and below it only.
    let through = column(5_000, 300);
    assert!(text.x < 300.0 && text.x + text.width > 300.0, "{text:?}");
    for (y, lit) in through.iter().enumerate() {
        let inside = (y as f32) >= text.y - 4.0 && (y as f32) < text.y + text.height + 4.0;
        assert_eq!(*lit, !inside, "y {y}: {text:?}");
    }
    // Clear of it (x 60): the lane's whole height.
    assert!(column(1_000, 60).iter().all(|lit| *lit));
}

// The playhead over an empty lane's hint shaped the hint again on every
// frame of playback, under the font system's lock: it is measured once for
// its label and lane size.
#[test]
fn an_empty_lanes_playhead_measures_its_hint_once() {
    crate::ui::core::theme::font::install();
    let measures = || HINT_MEASURES.with(std::cell::Cell::get);
    let mut ui = LiveUi::new(Size::new(600.0, 80.0));
    let before = measures();
    // Frames of playback, each a new view on the last one's widgets.
    for position_ms in (1_000..6_000).step_by(500) {
        let _ = ui.snapshot(hint_with_playhead::<Message>(
            NO_AUDIO_HINT,
            position_ms,
            10_000,
            0,
        ));
    }
    assert_eq!(measures() - before, 1);
    // Another hint is measured for itself.
    let _ = ui.snapshot(hint_with_playhead::<Message>(
        ANALYZING_HINT,
        6_000,
        10_000,
        0,
    ));
    assert_eq!(measures() - before, 2);
}

// A note at 8.1 s and two at 8.8 s: the 8.1 s pill was moved back to end at
// its diamond, and the two at 8.8 s drew as two pills over each other.
#[test]
fn crowded_notes_start_at_their_notes_and_share_a_cluster_that_lists_them() {
    let mut t = track(0, 10000);
    t.notes = vec![
        note("early", 8100, None, "Breath"),
        note("first", 8800, None, "Flat"),
        note("second", 8800, None, "Jaw"),
    ];
    let dur = 30_000;
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let x = |ms: i64| TRACK_HEADER_W + lane_x_of(ms, dur, 0, body) as f32;
    let view = || notes_lane(&t, dur, 0, 0);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let early = ui.find(view(), "Breath").expect("8.1 s's label").bounds();
    assert!(
        early.x > x(8100),
        "{early:?} starts at its note, {}",
        x(8100)
    );
    assert!(ui.find(view(), "Flat").is_none() && ui.find(view(), "Jaw").is_none());
    let cluster = ui.find(view(), "2").expect("the cluster's count").bounds();
    assert!(
        cluster.x > x(8800) && cluster.x < x(8800) + cluster_width(2, font::REGULAR),
        "{cluster:?} at the first one's time, {}",
        x(8800)
    );
    let messages = ui.run(
        view(),
        [move_to(cluster.center_x(), LANE_CY), press(), release()],
    );
    assert!(
        matches!(
            messages.as_slice(),
            [Message::NoteCluster(ids)] if ids == &["first".to_string(), "second".to_string()]
        ),
        "{messages:?}"
    );
}

// --------------------------------------------------- pure geometry

#[test]
fn ranges_are_ordered_and_the_highlight_is_clamped_to_the_box() {
    assert_eq!(ordered_range(500, 200), (200, 500));
    assert_eq!(ordered_range(200, 500), (200, 500));
    assert_eq!(ordered_range(300, 300), (300, 300));
    // 1 px per 10 ms on a 1000 px lane from 0.
    assert_eq!(
        drag_highlight((1000, 3000), 10000, 0, 1000.0),
        (100.0, 200.0)
    );
    // Scrolled partly out: clamped to the box, at least a pixel.
    assert_eq!(
        drag_highlight((-5000, 3000), 10000, 0, 1000.0),
        (0.0, 300.0)
    );
    assert_eq!(drag_highlight((3000, 3000), 10000, 0, 1000.0), (300.0, 1.0));
    assert_eq!(
        drag_highlight((50000, 60000), 10000, 0, 1000.0),
        (1000.0, 1.0)
    );
}

#[test]
fn markers_are_culled_past_a_margin_and_ranges_keep_their_label_in_view() {
    // A point 15 px left of the view is still placed; 25 px is not.
    assert_eq!(
        marker_box(-150, None, 10000, 0, 1000.0),
        Some(MarkerBox::Point { left: -15.0 })
    );
    assert_eq!(marker_box(-250, None, 10000, 0, 1000.0), None);
    // At the lane's end the pill is held inside it; past it, nothing of it
    // would show.
    assert_eq!(
        marker_box(10000, None, 10000, 0, 1000.0),
        Some(MarkerBox::Point { left: 1000.0 })
    );
    assert_eq!(marker_box(10010, None, 10000, 0, 1000.0), None);
    assert_eq!(marker_box(10000, Some(11000), 10000, 0, 1000.0), None);
    // A range beginning off-screen keeps its left edge (icon and label) at
    // the viewport's edge.
    assert_eq!(
        marker_box(-5000, Some(2000), 10000, 0, 1000.0),
        Some(MarkerBox::Range {
            left: 0.0,
            width: 200.0
        })
    );
    // At least 22 px wide.
    assert_eq!(
        marker_box(1000, Some(1010), 10000, 0, 1000.0),
        Some(MarkerBox::Range {
            left: 100.0,
            width: 22.0
        })
    );
    // An end not past the start is a point.
    assert_eq!(
        marker_box(1000, Some(1000), 10000, 0, 1000.0),
        Some(MarkerBox::Point { left: 100.0 })
    );
    assert_eq!(marker_box(-9000, Some(-3000), 10000, 0, 1000.0), None);
}

/// The chips were matched by their place in the lane: as the view followed the
/// playhead past one, the ring went on to the next, and Space opened that; and
/// one begun just past the lane's end was a stop, unseen.
#[test]
fn the_ring_stays_with_its_chip_as_another_leaves_the_view() {
    use crate::ui::core::widgets::focus_ring::testing::key;
    use crate::ui::core::widgets::focus_traversal::{page_scope, testing::Window};
    use iced::keyboard::key::Named;
    use std::cell::Cell;

    let t = AudioTrack {
        technique_markers: vec![
            marker("a", 1000, None, "Twang"),
            marker("b", 5000, Some(6000), "Belt"),
            marker("c", 9000, None, "Cry"),
            // Ten pixels past a lane of 1000.
            marker("d", 10_100, None, "Hum"),
        ],
        ..track(0, 12_000)
    };
    // What Space does on the `n`th, once the view starts at 3 s.
    let after = |n: usize| {
        let view_start = Cell::new(0);
        let mut window = Window::new(Size::new(TRACK_HEADER_W + 1000.0, 40.0), || {
            page_scope(technique_lane(&t, 10_000, view_start.get(), 0))
        });
        let stops = window.stops::<Message>();
        // (A range's bar and its label.)
        assert_eq!(stops.len(), 4, "a, b and c: {stops:?}");
        window.reach(stops[n].drawn.center());
        view_start.set(3000);
        let sent = window.does(key(Named::Space));
        sent.into_iter().map(|message| match message {
            Message::EditTechnique(id) => id,
            other => panic!("{other:?}"),
        })
    };
    assert_eq!(after(3).collect::<Vec<_>>(), ["c"], "in view still");
    assert_eq!(after(0).count(), 0, "gone from it");
}

#[test]
fn the_lane_maps_times_and_pixels_both_ways() {
    assert_eq!(lane_x_of(2500, 10000, 500, 1000.0), 200.0);
    assert_eq!(lane_ms_of(200.0, 10000, 500, 1000.0), 2500);
    // No timeline: nothing to divide by.
    assert_eq!(lane_x_of(2500, 0, 500, 1000.0), 0.0);
    assert_eq!(lane_ms_of(200.0, 0, 500, 1000.0), 0);
    // The take box: at least a pixel.
    assert_eq!(take_box(1000, 2000, 10000, 0, 1000.0), (100.0, 200.0));
    assert_eq!(take_box(1000, 0, 10000, 0, 1000.0), (100.0, 1.0));
    // Zoomed in, the box runs past both edges at the take's own scale.
    assert_eq!(take_box(0, 60000, 1000, 30000, 1000.0), (-30000.0, 60000.0));
}

#[test]
fn the_power_lane_reads_the_frame_under_the_playhead_and_nothing_outside_the_take() {
    let analysis = analyzed(&sine(48000, 220.0, SR as f64));
    let spec = analysis.spectrogram.as_deref().expect("spectrogram");
    let m = analysis.metrics.as_deref().expect("metrics");
    // A take placed at 2 s: 2.25 s is 250 ms into it.
    let (column, formants) = playhead_power(2250, 2000, 1000, spec, Some(m));
    assert_eq!(&*column, spec.column_at_time(0.25));
    let fr = m.frame_at_time(0.25);
    assert_eq!(formants.len(), 3);
    for (got, want) in formants.iter().zip([m.f1[fr], m.f2[fr], m.f3[fr]]) {
        assert!(got.to_bits() == f64::from(want).to_bits());
    }
    // Before and after the take: an empty spectrum, not its edge frame.
    for position in [1999, 3001, 86_400_000] {
        let (column, formants) = playhead_power(position, 2000, 1000, spec, Some(m));
        assert!(column.is_empty() && formants.is_empty(), "{position}");
    }
    // No metrics: the spectrum alone.
    let (column, formants) = playhead_power(2250, 2000, 1000, spec, None);
    assert!(!column.is_empty() && formants.is_empty());
}

#[test]
fn the_peak_is_the_loudest_finite_frame_found_once_per_take() {
    let m = Arc::new(loudness_metrics(100));
    let fresh = m.loudest();
    assert_eq!(loudness_peak_of(&m), fresh);
    assert!(fresh.is_some_and(f64::is_finite));
    // A copy is another take, with its own entry.
    let other = Arc::new(VoiceMetrics::clone(&m));
    assert_eq!(loudness_peak_of(&other), fresh);
    // Nothing finite: no peak, and no envelope.
    let mut silent = loudness_metrics(10);
    silent.loudness = vec![f32::NAN, f32::NEG_INFINITY, f32::INFINITY]
        .into_iter()
        .cycle()
        .take(10)
        .collect();
    let silent = Arc::new(silent);
    assert_eq!(loudness_peak_of(&silent), None);
    let p = LoudnessLanePainter {
        metrics: silent,
        timeline_duration_ms: 1000,
        start_ms: 0,
        view_start_ms: 0,
    };
    assert_eq!(p.shape(LANE), None);
}

#[test]
fn a_nan_gap_breaks_the_envelope_into_runs() {
    let mut m = loudness_metrics(60);
    for v in &mut m.loudness[20..25] {
        *v = f32::NAN;
    }
    let p = LoudnessLanePainter {
        metrics: Arc::new(m),
        timeline_duration_ms: 1000,
        start_ms: 0,
        view_start_ms: 0,
    };
    let shape = p.shape(LANE).expect("an envelope");
    assert_eq!(shape.lines.len(), 2);
    assert_eq!(shape.areas.len(), 2);
    assert_eq!(shape.lines[0].len(), 20);
    assert_eq!(shape.lines[1].len(), 35);
    for (area, line) in shape.areas.iter().zip(&shape.lines) {
        // Down to the bottom at either end of its run.
        let h = f64::from(LANE.height);
        assert_eq!(area.first(), Some(&(line[0].0, h)));
        assert_eq!(area.last(), Some(&(line[line.len() - 1].0, h)));
        assert_eq!(&area[1..area.len() - 1], line.as_slice());
    }
}

// Every frame of an hour's take was a point of one shape to fill, and the
// window froze for a minute at each step of a zoom. The loudest of the frames
// that share a pixel is the one seen, wherever the view is scrolled to.
#[test]
fn of_the_frames_that_share_a_pixel_the_loudest_is_drawn() {
    let mut m = loudness_metrics(6000);
    m.loudness = (0..6000).map(|i| -40.0 + (i * 7 % 11) as f32).collect();
    m.loudness[3003] = -10.0;
    // A silence shorter than a pixel, and a longer one.
    m.loudness[1000] = f32::NAN;
    m.loudness[4000..4100].fill(f32::NAN);
    let metrics = Arc::new(m);
    let of = |view_start_ms| {
        let painter = LoudnessLanePainter {
            metrics: Arc::clone(&metrics),
            timeline_duration_ms: 64_000,
            start_ms: 0,
            view_start_ms,
        };
        painter.shape(LANE).expect("an envelope")
    };
    let whole = of(0);
    let [before, after] = &whole.lines[..] else {
        panic!("cut at the longer silence alone: {}", whole.lines.len());
    };
    let points = before.len() + after.len();
    let across = LANE.width as usize;
    assert!((across..=2 * across + 2).contains(&points), "{points}");
    let x = |frame: i64| metrics.time_of_frame(frame) / 64.0 * f64::from(LANE.width);
    let top = before.iter().min_by(|a, b| a.1.total_cmp(&b.1));
    assert_eq!(
        top,
        Some(&(x(3003), 0.0)),
        "the loudest frame, in its place"
    );
    // Every step of these has a frame at the top of its range.
    let level = before[10].1;
    for p in before.iter().filter(|p| p.0 != x(3003)) {
        assert!((p.1 - level).abs() < 3.0, "{p:?}, not at {level}");
    }

    // Scrolled by a part of a pixel, the same frames are drawn.
    let scrolled = of(37);
    let by = 37.0 / 64_000.0 * f64::from(LANE.width);
    for (a, b) in before.iter().zip(&scrolled.lines[0]).skip(20).take(400) {
        assert!((a.0 - b.0 - by).abs() < 1e-6 && a.1 == b.1, "{a:?} {b:?}");
    }
}

#[test]
fn a_lane_image_follows_the_spectrogram_it_shows() {
    let a = analyzed(&sine(4800, 220.0, SR as f64))
        .spectrogram
        .expect("spec");
    let b = analyzed(&sine(4800, 330.0, SR as f64))
        .spectrogram
        .expect("spec");
    let mut image = LaneImage::new();
    let first = image.sync_request(Some(&a)).expect("a render");
    assert!(image.shows(&a));
    assert!(
        image.sync_request(Some(&a)).is_none(),
        "the same one is kept"
    );
    // Another take's render landing late is dropped.
    let _second = image.sync_request(Some(&b)).expect("a render");
    image.rendered(first.run());
    assert!(image.shows(&b) && !image.shows(&a));
    assert!(image.image.image().is_none());
    // Folded in: let go.
    assert!(image.sync_request(None).is_none());
    assert!(!image.shows(&b));
}

// Zoomed in, an hour's spectrogram went in steps of a fifth of a second: the
// image of a whole take has several frames to a column.
#[test]
fn a_long_take_seen_large_shows_each_of_its_frames_where_it_is() {
    const START: i64 = 3_000;
    let frames = 40_000;
    let loud = |frame: usize| frame.is_multiple_of(2) || frame % 10 == 3;
    let spec = Arc::new(Spectrogram {
        frames,
        bins: 4,
        max_hz: 5000.0,
        sample_rate: SR,
        fft_size: FFT,
        hop: HOP,
        db: (0..frames * 4)
            .map(|i| if loud(i / 4) { 60.0 } else { -12.0 })
            .collect(),
        loudest: Vec::new(),
        min_db: -12.0,
        max_db: 60.0,
    });
    let track = track(START, ((frames as i64 - 1) * HOP + FFT) * 1000 / SR);
    let mut image = image_for(Some(&spec));
    let width = 1000.0;
    let mut ui = LiveUi::new(Size::new(TRACK_HEADER_W + width, PITCH_LANE_HEIGHT));
    // A second across, at three places, then one scrolled on by a tenth
    // within the part there is.
    for (view_start, asked) in [
        (START, true),
        (200_000, true),
        (429_000, true),
        (428_900, false),
    ] {
        let request = image.part_request(view_start - START, view_start - START + 1000);
        assert_eq!(request.is_some(), asked, "{view_start}");
        if let Some(request) = request {
            image.rendered(request.run());
        }
        let frame = ui.snapshot(spectrogram_lane(
            &track,
            1000,
            view_start,
            0,
            false,
            Some(Arc::clone(&spec)),
            Some(&image),
        ));
        let mut seen = 0;
        for f in 0..frames {
            let at = START as f64 + spec.time_of_frame(f as i64) * 1000.0 - view_start as f64;
            if !(5.0..995.0).contains(&at) {
                continue;
            }
            // Between two lines of the frequency grid.
            let [r, ..] = frame.pixel((f64::from(TRACK_HEADER_W) + at) as usize, 30);
            assert_eq!(r > 0x80, loud(f), "frame {f} at {at} from {view_start}");
            seen += 1;
        }
        assert!(seen > 60, "{seen}");
    }
}

// ------------------------------------------ lane_painter_window_test

const LANE: Size = Size {
    width: 300.0,
    height: 96.0,
};

/// `frames` of synthetic analysis: loudness swinging ±10 dB around −30
/// dBFS, with a NaN gap (as between the clips of a multi-clip take) every
/// 900 frames.
fn loudness_metrics(frames: usize) -> VoiceMetrics {
    let curve = |f: &dyn Fn(usize) -> f64| (0..frames).map(|i| f(i) as f32).collect::<Vec<_>>();
    let voiced = |i: usize| i % 47 < 33;
    VoiceMetrics {
        frames,
        hop: HOP,
        fft_size: FFT,
        sample_rate: SR,
        ring: vec![0.0; frames],
        tilt: vec![0.0; frames],
        cpp: vec![0.0; frames],
        loudness: curve(&|i| {
            if i % 900 > 860 {
                f64::NAN
            } else {
                -30.0 + 10.0 * (i as f64 / 40.0).sin()
            }
        }),
        f0: curve(&|i| {
            if voiced(i) {
                220.0
                    * pow_f64(2.0, ((i / 47) % 12) as f64 / 12.0)
                    * (1.0 + 0.01 * (i as f64).sin())
            } else {
                f64::NAN
            }
        }),
        f1: vec![f32::NAN; frames],
        f2: vec![f32::NAN; frames],
        f3: vec![f32::NAN; frames],
        h1h2: vec![f32::NAN; frames],
        steady: None,
        active: (0..frames).map(|i| u8::from(voiced(i))).collect(),
        h1h2_avg: f64::NAN,
        ring_avg: 0.0,
        tilt_avg: 0.0,
        cpp_avg: 0.0,
        peak_dbfs: f64::NAN,
        clipped_fraction: 0.0,
        snr_db: f64::NAN,
    }
}

/// The loudness lane exactly as it painted before windowing: every frame of
/// the take, as a frozen reference (`_WholeTakeLoudness`).
struct WholeTakeLoudness(LoudnessLanePainter);

impl canvas::Program<Message> for WholeTakeLoudness {
    type State = ();

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        _: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let p = &self.0;
        let (dur, m) = (p.timeline_duration_ms, &p.metrics);
        if dur <= 0 || m.frames == 0 {
            return vec![frame.into_geometry()];
        }
        let mut peak = -1e9;
        for &v in &m.loudness {
            let v = f64::from(v);
            if v.is_finite() && v > peak {
                peak = v;
            }
        }
        // On the scale of the look the painter's own canvas draws in.
        let (floor, range) = match LoudnessLook::ACCENT.scale {
            LoudnessScale::UnderPeak => (peak - 48.0, 48.0),
            LoudnessScale::Dbfs { floor, top } => (floor, top - floor),
        };
        let (w, h) = (f64::from(bounds.width), f64::from(bounds.height));
        let x_of = |ms: f64| (ms - p.view_start_ms as f64) / dur as f64 * w;
        let y_of = |db: f64| (1.0 - ((db - floor) / range).clamp(0.0, 1.0)) * h;
        let pt = |x: f64, y: f64| Point::new(x as f32, y as f32);
        let mut runs: Vec<Vec<(f64, f64)>> = vec![Vec::new()];
        for fr in 0..m.frames {
            let db = f64::from(m.loudness[fr]);
            if !db.is_finite() {
                if !runs.last().is_some_and(Vec::is_empty) {
                    runs.push(Vec::new());
                }
                continue;
            }
            let x = x_of(p.start_ms as f64 + m.time_of_frame(fr as i64) * 1000.0);
            if let Some(run) = runs.last_mut() {
                run.push((x, y_of(db)));
            }
        }
        runs.retain(|r| !r.is_empty());
        let area = Path::new(|b| {
            for run in &runs {
                b.move_to(pt(run[0].0, h));
                for &(x, y) in run {
                    b.line_to(pt(x, y));
                }
                b.line_to(pt(run[run.len() - 1].0, h));
                b.close();
            }
        });
        let line = Path::new(|b| {
            for run in &runs {
                b.move_to(pt(run[0].0, run[0].1));
                for &(x, y) in &run[1..] {
                    b.line_to(pt(x, y));
                }
            }
        });
        frame.fill(&area, alpha(Studio::ACCENT, 0.18));
        frame.stroke(
            &line,
            Stroke::default()
                .with_color(alpha(Studio::ACCENT, 0.85))
                .with_width(1.5),
        );
        vec![frame.into_geometry()]
    }
}

/// One minute of synthetic analysis at 48 kHz / 512, its loudness painter
/// over a window.
fn window_painter(dur_ms: i64, view_start_ms: i64, start_ms: i64) -> LoudnessLanePainter {
    LoudnessLanePainter {
        metrics: Arc::new(loudness_metrics(5625)),
        timeline_duration_ms: dur_ms,
        start_ms,
        view_start_ms,
    }
}

/// Windows across the take: the whole of it, deep zoom (a 1-second window),
/// deeper still (a quarter second, whose 8 px margin is narrower than the
/// half window each frame is drawn past its start, so the frame window must
/// bracket frames by their CENTRES), either end, a window cutting a
/// loudness gap, a take placed later on the timeline, and a window past the
/// take's end: `(dur_ms, view_start_ms, start_ms)`.
const WINDOWS: [(i64, i64, i64); 8] = [
    (70000, 0, 0),
    (1000, 30017, 0),
    (250, 30025, 0),
    (5000, 0, 0),
    (4000, 57000, 0),
    (2300, 9411, 0),
    (6000, 41000, 12000),
    (5000, 64000, 0),
];

fn rasterize(element: Element<'_, Message>, size: Size) -> Raster {
    let mut ui = Simulator::with_size(Settings::default(), size, element);
    raster(&mut ui)
}

#[test]
fn the_windowed_loudness_lane_draws_exactly_the_whole_take_pixels() {
    for (dur, view, start) in WINDOWS {
        let p = window_painter(dur, view, start);
        let want = rasterize(
            canvas_widget(WholeTakeLoudness(p.clone()))
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            LANE,
        );
        let got = rasterize(p.view(), LANE);
        // The whole minute has eleven frames to a step across.
        let thinned = dur == WINDOWS[0].0;
        assert_alike(&got.rgba, &want.rgba, thinned, (dur, view, start));
    }
}

#[test]
fn a_zoomed_loudness_lane_paints_nothing_outside_its_box() {
    let inset = 100.0;
    let p = window_painter(5000, 25000, 0);
    let view = row![
        Space::new().width(inset),
        container(p.view()).width(LANE.width).height(LANE.height),
        Space::new().width(inset),
    ];
    let r = rasterize(
        view.into(),
        Size::new(LANE.width + 2.0 * inset, LANE.height),
    );
    let background = Studio::BACKGROUND.into_rgba8();
    // The snapshot may be at a multiple of the logical size.
    let scale = r.width as f32 / (LANE.width + 2.0 * inset);
    let (lo, hi) = (
        (inset * scale) as usize,
        ((inset + LANE.width) * scale) as usize,
    );
    let (mut inside, mut outside) = (0, 0);
    for (i, px) in r.pixels().enumerate() {
        if px == background {
            continue;
        }
        let x = i % r.width;
        if x < lo || x >= hi {
            outside += 1;
        } else {
            inside += 1;
        }
    }
    assert!(inside > 0, "the window shows the take");
    assert_eq!(outside, 0, "the rest of the take stays off screen");
}

// --------------------------------------- analysis_frame_timing_test

/// Silence, then a steady 220 Hz tone from exactly 500 ms, 1.2 s in all.
fn burst() -> Vec<f32> {
    let n = (1200 * SR / 1000) as usize;
    let onset = (500 * SR / 1000) as usize;
    (0..n)
        .map(|i| {
            if i < onset {
                0.0
            } else {
                (0.3 * (2.0 * PI * 220.0 * (i - onset) as f64 / SR as f64).sin()) as f32
            }
        })
        .collect()
}

/// The first x along `run` at or above the height `y` (smaller y =
/// higher), walking it in quarter-pixel steps.
fn first_x_at_or_above(runs: &[Vec<(f64, f64)>], y: f64) -> f64 {
    for run in runs {
        for pair in run.windows(2) {
            let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
            let len = (x1 - x0).hypot(y1 - y0);
            let mut d = 0.0;
            while d <= len {
                let t = if len == 0.0 { 0.0 } else { d / len };
                let (px, py) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
                if py <= y {
                    return px;
                }
                d += 0.25;
            }
        }
    }
    f64::NAN
}

#[test]
fn the_loudness_lane_swells_at_500_ms() {
    // 1 px per ms: x reads directly as a time.
    let lane = Size::new(1200.0, 96.0);
    let m = Arc::new(compute_voice_metrics(
        &burst(),
        SR,
        AnalysisParams::default(),
    ));
    let shape = LoudnessLanePainter {
        metrics: m,
        timeline_duration_ms: 1200,
        start_ms: 0,
        view_start_ms: 0,
    }
    .shape(lane)
    .expect("an envelope");
    // The painter auto-ranges 48 dB under the take's peak (the steady tone);
    // find where the envelope first comes within 3 dB of it.
    let y3 = 3.0103 / 48.0 * f64::from(lane.height);
    let hop_ms = HOP as f64 / SR as f64 * 1000.0;
    let x = first_x_at_or_above(&shape.lines, y3);
    assert!((x - 500.0).abs() <= hop_ms, "swells at {x}");
}

// ------------------------------------------- playhead_repaint_test

fn renderer() -> iced::Renderer {
    iced_test::futures::futures::executor::block_on(<iced::Renderer as Headless>::new(
        Font::with_name("Fira Sans"),
        Pixels(16.0),
        None,
    ))
    .expect("a headless renderer")
}

fn loudness_records() -> usize {
    LOUDNESS_RECORDS.with(std::cell::Cell::get)
}

/// Rebuilds a view across frames as the app does — a new view each frame,
/// diffed into the last frame's widget tree — and counts what each frame's
/// loudness envelopes recorded.
struct Frames {
    renderer: iced::Renderer,
    cache: user_interface::Cache,
}

impl Frames {
    fn new() -> Self {
        Self {
            renderer: renderer(),
            cache: user_interface::Cache::default(),
        }
    }

    fn draw(&mut self, view: Element<'_, Message>) -> usize {
        let before = loudness_records();
        let mut ui = UserInterface::build(
            view,
            Size::new(1440.0, 600.0),
            std::mem::take(&mut self.cache),
            &mut self.renderer,
        );
        ui.draw(
            &mut self.renderer,
            &app_theme(),
            &iced::advanced::renderer::Style {
                text_color: Color::WHITE,
            },
            mouse::Cursor::Unavailable,
        );
        self.cache = ui.into_cache();
        loudness_records() - before
    }
}

#[test]
fn a_playhead_tick_redraws_the_playheads_and_the_power_spectrum_not_the_envelope() {
    let analysis = analyzed(&sine(48000, 220.0, SR as f64));
    let image = image_for(analysis.spectrogram.as_ref());
    let t = track(0, 1000);
    let lanes = BTreeSet::from([
        AnalysisLane::Pitch,
        AnalysisLane::Loudness,
        AnalysisLane::Power,
        AnalysisLane::Spectrogram,
    ]);
    let view = |position_ms: i64, metrics: Option<Arc<VoiceMetrics>>| -> Element<'_, Message> {
        analysis_lanes(&t, lanes.clone(), 2000, position_ms)
            .metrics(false, metrics)
            .spectrogram(false, analysis.spectrogram.clone(), &image)
            .into()
    };
    let mut frames = Frames::new();
    assert_eq!(frames.draw(view(100, analysis.metrics.clone())), 1);
    for ms in (116..=260).step_by(16) {
        assert_eq!(
            frames.draw(view(ms, analysis.metrics.clone())),
            0,
            "a tick at {ms} ms"
        );
    }
    // A notification of the screen with nothing new for the lane.
    assert_eq!(frames.draw(view(260, analysis.metrics.clone())), 0);
    // A new analysis (a new Arc) is drawn again.
    let again = analyzed(&sine(48000, 220.0, SR as f64)).metrics;
    assert_eq!(frames.draw(view(260, again)), 1, "a new analysis redraws");
}

// At 1100 px with the side panels open the lane tabs ran past the lane,
// the last one cut to "Tec" with no sign the strip scrolled on.
#[test]
fn the_lane_tabs_fade_out_at_an_edge_with_more_beyond() {
    assert_eq!(
        more_beyond(
            Rectangle::new(Point::ORIGIN, Size::new(200.0, 28.0)),
            Rectangle::new(Point::ORIGIN, Size::new(390.0, 28.0)),
            Vector::ZERO
        ),
        (false, true)
    );
    assert_eq!(
        more_beyond(
            Rectangle::new(Point::ORIGIN, Size::new(200.0, 28.0)),
            Rectangle::new(Point::ORIGIN, Size::new(390.0, 28.0)),
            Vector::new(190.0, 0.0)
        ),
        (true, false)
    );
    // The lit Spectrogram tab, cut by the strip's right edge, is faded to
    // the arrange's background there; the lit Pitch tab, whole at the left,
    // is not.
    let lanes: BTreeSet<AnalysisLane> = [AnalysisLane::Pitch, AnalysisLane::Spectrogram].into();
    let view = |width: f32| -> Element<'static, Message> {
        container(lane_toolbar(&lanes, "t1"))
            .width(width)
            .style(fill(Studio::BACKGROUND))
            .into()
    };
    let mut wide = LiveUi::new(Size::new(600.0, LANE_TOOLBAR_HEIGHT));
    let spectrogram = wide
        .find(view(600.0), "Spectrogram")
        .expect("the tab")
        .bounds();
    let pitch = wide.find(view(600.0), "Pitch").expect("the tab").bounds();
    let width = spectrogram.center_x().round();
    let mut ui = LiveUi::new(Size::new(width, LANE_TOOLBAR_HEIGHT));
    let frame = ui.snapshot(view(width));
    let y = (LANE_TOOLBAR_HEIGHT / 2.0) as usize;
    let near = |px: [u8; 4], c: Color| {
        let c = c.into_rgba8();
        (0..3).all(|i| px[i].abs_diff(c[i]) <= 6)
    };
    let edge = frame.pixel((width - SCROLLBAR_ROOM) as usize - 1, y);
    assert!(
        near(edge, Studio::BACKGROUND),
        "faded at the edge: {edge:?}"
    );
    let lit = frame.pixel((pitch.x - 4.0) as usize, y);
    assert!(
        near(lit, Studio::CONTROL_ACTIVE),
        "the first tab whole: {lit:?}"
    );
}

// Faded at the lane's edge, the last tab still read as a tab cut short
// ("Tec"), and a mouse with no sideways wheel had no way to it. A chevron
// over each faded edge pages the strip that way; a press on it lights no
// tab.
#[test]
fn an_arrow_over_a_faded_edge_pages_the_lane_tabs() {
    use crate::ui::core::icons;
    use std::borrow::Cow;
    iced_test::renderer::graphics::text::font_system()
        .write()
        .expect("the font system")
        .load_font(Cow::Borrowed(icons::FONT_BYTES));
    // As wide as the lane at 1100 px with the side panels open.
    const WIDTH: f32 = 330.0;
    let lanes: BTreeSet<AnalysisLane> = [AnalysisLane::Pitch].into();
    let view = || -> Element<'static, Message> {
        container(lane_toolbar(&lanes, "t1"))
            .width(WIDTH)
            .style(fill(Studio::BACKGROUND))
            .into()
    };
    let mut ui = LiveUi::new(Size::new(WIDTH, LANE_TOOLBAR_HEIGHT));
    let y = LANE_TOOLBAR_HEIGHT / 2.0;
    let whole = |ui: &mut LiveUi, label: &str| {
        let tab = ui.find(view(), label).expect("the tab");
        tab.visible_bounds()
            .is_some_and(|shown| shown.width >= tab.bounds().width - 0.5)
    };
    // The arrow's strokes, light on the fade's dark end: how many pixels
    // of the 8 px around `x` are.
    let strokes = |ui: &mut LiveUi, x: f32| {
        let frame = ui.snapshot(view());
        let mut n = 0;
        for px in (x - 4.0) as usize..(x + 4.0) as usize {
            for py in (y - 7.0) as usize..(y + 7.0) as usize {
                if frame.pixel(px, py)[0] > 0x80 {
                    n += 1;
                }
            }
        }
        n
    };
    let right = WIDTH - SCROLLBAR_ROOM - EDGE_ARROW_WIDTH / 2.0;
    let left = EDGE_ARROW_WIDTH / 2.0;
    let _ = ui.run(view(), [redraw()]);
    assert!(whole(&mut ui, "Pitch") && !whole(&mut ui, "Techniques"));
    assert!(strokes(&mut ui, right) > 4, "the right arrow");

    // A press on it: a page on, to the end; no lane toggled.
    let messages = ui.run(view(), [move_to(right, y), press(), release(), redraw()]);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(whole(&mut ui, "Techniques") && !whole(&mut ui, "Pitch"));
    assert!(strokes(&mut ui, left) > 4, "the left arrow");

    // And back.
    let messages = ui.run(view(), [move_to(left, y), press(), release(), redraw()]);
    assert!(messages.is_empty(), "{messages:?}");
    assert!(whole(&mut ui, "Pitch"));
}

// A wheel or a trackpad's swipe over a lane-tab arrow did nothing (the strip
// lost the pointer there), where the same a few pixels in scrolled the
// tabs: the arrow is where the user looks for more. It scrolls the strip as
// over the tabs; a press there still pages.
#[test]
fn a_wheel_or_a_swipe_over_a_lane_tab_arrow_scrolls_the_tabs() {
    use crate::ui::core::widgets::pan_zoom::testing as pan_zoom;
    use crate::ui::song_practice_detail::widgets::live_ui::scroll;
    use iced_test::selector::{Candidate, Target};
    const WIDTH: f32 = 330.0;
    let lanes: BTreeSet<AnalysisLane> = [AnalysisLane::Pitch].into();
    let view = || -> Element<'static, Message> {
        container(lane_toolbar(&lanes, "t1"))
            .width(WIDTH)
            .style(fill(Studio::BACKGROUND))
            .into()
    };
    let scrolled = |ui: &mut LiveUi| {
        let strip = ui.find(view(), |c: Candidate<'_>| match &c {
            Candidate::Scrollable { .. } => Some(Target::from(c)),
            _ => None,
        });
        match strip {
            Some(Target::Scrollable { translation, .. }) => translation.x,
            other => panic!("the strip: {other:?}"),
        }
    };
    let mut ui = LiveUi::new(Size::new(WIDTH, LANE_TOOLBAR_HEIGHT));
    let y = LANE_TOOLBAR_HEIGHT / 2.0;
    let (left, right) = (
        EDGE_ARROW_WIDTH / 2.0,
        WIDTH - SCROLLBAR_ROOM - EDGE_ARROW_WIDTH / 2.0,
    );
    let _ = ui.run(view(), [redraw()]);
    assert_eq!(scrolled(&mut ui), 0.0);

    // The wheel over the right arrow: on toward the end, no lane toggled.
    let messages = ui.run(view(), [move_to(right, y), scroll(-100.0, 0.0), redraw()]);
    assert!(messages.is_empty(), "{messages:?}");
    let wheeled = scrolled(&mut ui);
    assert!(wheeled > 0.0, "{wheeled}");

    // A swipe over the left arrow, now shown: back toward the start.
    let mut sent = vec![(move_to(left, y), None)];
    sent.extend(pan_zoom::swipe(
        &[(15.0, 0.0), (15.0, 0.0)],
        iced::time::Instant::now(),
    ));
    sent.push((redraw(), None));
    let messages = ui.run_sent(view(), sent);
    assert!(messages.is_empty(), "{messages:?}");
    let swiped = scrolled(&mut ui);
    assert!(swiped < wheeled, "{swiped} < {wheeled}");

    // A press on the arrow still pages, to the start.
    let _ = ui.run(view(), [move_to(left, y), press(), release(), redraw()]);
    assert_eq!(scrolled(&mut ui), 0.0);
}

// At 1100×720 the lane tabs' right arrow lay half under the timeline's
// scrollbar: the pointer over the arrow brought the bar in, and a press on
// the arrow's centre then paged the timeline down, not the tabs. The strip
// ends short of the bar's track, so all of the arrow is the strip's.
#[test]
fn a_press_on_the_lane_tabs_right_arrow_pages_the_tabs_not_the_timeline() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::fading_scrollbar::Fading;
    use iced::advanced::widget::operation::{self, Operation};
    use iced::time::Instant;

    /// Each scroll view's bounds and scroll, outermost first.
    #[derive(Default)]
    struct Scrolls(Vec<(Rectangle, Vector)>);
    impl Operation for Scrolls {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }
        fn scrollable(
            &mut self,
            _id: Option<&iced::widget::Id>,
            bounds: Rectangle,
            _content_bounds: Rectangle,
            translation: Vector,
            _state: &mut dyn operation::Scrollable,
        ) {
            self.0.push((bounds, translation));
        }
    }

    const WIDTH: f32 = 330.0;
    let lanes: BTreeSet<AnalysisLane> = [AnalysisLane::Pitch].into();
    // A take's lanes at the top of a timeline taller than its view.
    let view = || -> Element<'static, Message> {
        let take = column![
            lane_toolbar(&lanes, "t1"),
            Space::new().width(Length::Fill).height(600)
        ];
        container(
            scrollable(take)
                .width(Length::Fill)
                .height(Length::Fill)
                .fading(),
        )
        .style(fill(Studio::BACKGROUND))
        .into()
    };
    let scrolls = |window: &mut Frames| {
        let mut scrolls = Scrolls::default();
        window.operate(view(), &mut scrolls);
        match scrolls.0[..] {
            [(_, timeline), (strip, tabs)] => (timeline, strip, tabs),
            ref other => panic!("the timeline and the strip: {other:?}"),
        }
    };
    let mut window = Frames::new(Size::new(WIDTH, 200.0));
    let t0 = Instant::now();
    let _ = window.frame(view(), &[], t0);
    let (_, strip, _) = scrolls(&mut window);
    let arrow = Point::new(
        strip.x + strip.width - EDGE_ARROW_WIDTH / 2.0,
        strip.center_y(),
    );

    // The pointer comes over the arrow, near enough the timeline's edge to
    // bring its bar in; then, the bar shown, a press on the arrow.
    window.point_at(arrow);
    let mut at = t0;
    for _ in 0..40 {
        at += 10 * MS;
        let _ = window.frame(view(), &[], at);
    }
    let _ = window.frame(view(), &[press(), release()], at + 10 * MS);
    for i in 2..30 {
        let _ = window.frame(view(), &[], at + i * 10 * MS);
    }
    let (timeline, _, tabs) = scrolls(&mut window);
    assert_eq!(timeline, Vector::ZERO, "the timeline paged");
    assert!(tabs.x > 0.0, "the tabs paged: {tabs:?}");
}

#[test]
fn chips_stop_at_the_next_and_stay_inside_the_lane() {
    let places = |chips: &[(f32, Option<f32>, f32, bool)]| chip_places(chips, 1000.0);
    // Near the end and at it: held inside by its glyph; with room for a
    // few letters, at its note, cut at the end.
    assert_eq!(
        places(&[(980.0, None, 80.0, false)]),
        [(978.0, CHIP_ICON_ONLY)]
    );
    assert_eq!(
        places(&[(1000.0, None, 80.0, false)]),
        [(978.0, CHIP_ICON_ONLY)]
    );
    assert_eq!(places(&[(950.0, None, 80.0, false)]), [(950.0, 50.0)]);
    // Out of the view: left where it is.
    assert_eq!(places(&[(1010.0, None, 80.0, false)]), [(1010.0, 80.0)]);
    // A label stops at the next chip's start.
    assert_eq!(
        places(&[(100.0, None, 120.0, false), (150.0, None, 60.0, false)]),
        [(100.0, 50.0), (150.0, 60.0)]
    );
    // No room for a letter: the glyph alone, where its note is.
    assert_eq!(
        places(&[(100.0, None, 120.0, false), (130.0, None, 60.0, false)]),
        [(100.0, CHIP_ICON_ONLY), (130.0, 60.0)]
    );
    // A range's label stops at a chip on its bar; the bar stays put.
    assert_eq!(
        places(&[
            (100.0, Some(300.0), 200.0, false),
            (150.0, None, 60.0, false)
        ]),
        [(100.0, 50.0), (150.0, 60.0)]
    );
    assert_eq!(
        places(&[
            (100.0, Some(300.0), 200.0, false),
            (120.0, None, 60.0, false)
        ]),
        [(100.0, CHIP_ICON_ONLY), (120.0, 60.0)]
    );
    // A chip held inside at the end keeps the one before it at its note.
    assert_eq!(
        places(&[(890.0, None, 40.0, false), (1000.0, None, 80.0, false)]),
        [(890.0, 40.0), (978.0, CHIP_ICON_ONLY)]
    );
}

// H's rule moved a crowded pill back to end at the next note's start, so the
// icons no longer lined up with their diamonds on the clip row: 8.1 s ended
// at its diamond instead of starting there.
#[test]
fn points_too_close_to_draw_apart_share_one_cluster_at_the_first_ones_time() {
    // A cluster's pill 41 px wide, whatever its count.
    let groups = |points: &[f32]| point_groups(points, &[], 1000.0, |_| 41.0);
    // Apart: each its own.
    assert_eq!(groups(&[100.0, 130.0, 200.0]), [vec![0], vec![1], vec![2]]);
    // Too close for the first one's glyph, or at the same time: one cluster,
    // which takes in what starts under its own pill.
    assert_eq!(
        groups(&[100.0, 110.0, 110.0, 130.0, 200.0]),
        [vec![0, 1, 2, 3], vec![4]]
    );
    // At the lane's end, where the pills are held inside it.
    assert_eq!(groups(&[985.0, 1000.0]), [vec![0, 1]]);
    // Past either edge: left as they are.
    assert_eq!(groups(&[-15.0, 1015.0]), [vec![0], vec![1]]);
    // A cluster held back from the end by its count takes in the pill it
    // would be drawn over.
    assert_eq!(groups(&[950.0, 985.0, 995.0]), [vec![0, 1, 2]]);
    assert_eq!(groups(&[900.0, 985.0, 995.0]), [vec![0], vec![1, 2]]);
}

// The lane grouped points by a cluster pill sized for a two-figure count
// but drew each pill as wide as its count measures: a "2" pill took in a
// note whose own pill would have been drawn clear of it, and a "100" pill
// ran over the note after it without taking it in.
#[test]
fn a_cluster_groups_by_the_width_its_count_is_drawn_at() {
    crate::ui::core::theme::font::install();
    let dur = 30_000;
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let ms_at = |px: f32| round_to_i64(f64::from(px) * dur as f64 / body);
    // `count` notes at one time, 100 px in, and one `gap` px after them.
    let lane = |count: usize, gap: f32| {
        let mut t = track(0, 10_000);
        t.notes = (0..count)
            .map(|i| note(&format!("n{i}"), ms_at(100.0), None, "Crowd"))
            .chain([note("next", ms_at(100.0 + gap), None, "Lone")])
            .collect();
        t
    };
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let (two, hundred) = (
        cluster_width(2, font::REGULAR),
        cluster_width(100, font::REGULAR),
    );
    // Narrower and wider than a two-figure count's pill.
    assert!(two + 4.0 < CHIP_ICON_ONLY + 19.0 && hundred - 4.0 > CHIP_ICON_ONLY + 19.0);
    // Just clear of the "2" pill: a pill of its own beside it.
    let t = lane(2, two + 2.0);
    let count = ui.find(notes_lane(&t, dur, 0, 0), "2").expect("the count");
    let lone = ui
        .find(notes_lane(&t, dur, 0, 0), "Lone")
        .expect("its own pill");
    assert!(
        count.bounds().x + count.bounds().width < lone.bounds().x,
        "{:?} {:?}",
        count.bounds(),
        lone.bounds()
    );
    // Under the "100" pill: taken in.
    let t = lane(100, hundred - 2.0);
    assert!(ui.find(notes_lane(&t, dur, 0, 0), "101").is_some());
    assert!(ui.find(notes_lane(&t, dur, 0, 0), "Lone").is_none());
}

// A point cluster just before a range marker drew under the range's bar
// and label, which also took the press; one near the lane's end with a
// range after it ran past the end and was clipped.
#[test]
fn a_clusters_count_stays_whole_and_inside_the_lane_before_a_range() {
    let places = |chips: &[(f32, Option<f32>, f32, bool)]| chip_places(chips, 1000.0);
    // Held back to end where the range starts, the range left where it is.
    assert_eq!(
        places(&[(100.0, None, 34.0, true), (120.0, Some(200.0), 80.0, false)]),
        [(86.0, 34.0), (120.0, 80.0)]
    );
    // Near the end: inside the lane, and before the range.
    assert_eq!(
        places(&[(975.0, None, 34.0, true), (990.0, Some(10.0), 80.0, false)]),
        [(956.0, 34.0), (990.0, CHIP_ICON_ONLY)]
    );
    // A lone pill there is held back before the range by its glyph.
    assert_eq!(
        places(&[(990.0, None, 80.0, false), (995.0, Some(5.0), 80.0, false)]),
        [(973.0, CHIP_ICON_ONLY), (995.0, CHIP_ICON_ONLY)]
    );
    // The cluster held back takes in the pill it would be drawn over.
    let groups = |points: &[f32]| point_groups(points, &[120.0], 1000.0, |_| 34.0);
    assert_eq!(groups(&[100.0, 105.0]), [vec![0, 1]]);
    assert_eq!(groups(&[70.0, 100.0, 105.0]), [vec![0, 1, 2]]);
    assert_eq!(groups(&[40.0, 100.0, 105.0]), [vec![0], vec![1, 2]]);
    // A point past the range's start is a pill of its own.
    assert_eq!(groups(&[100.0, 105.0, 125.0]), [vec![0, 1], vec![2]]);
    // The lane: the count reads whole and opens the cluster's list.
    crate::ui::core::theme::font::install();
    let dur = 30_000;
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let ms_at = |px: f32| round_to_i64(f64::from(px) * dur as f64 / body);
    let x = |px: f32| TRACK_HEADER_W + px;
    let mut t = track(0, 10_000);
    t.technique_markers = vec![
        marker("a", ms_at(400.0), None, "Twang"),
        marker("b", ms_at(404.0), None, "Belt"),
        marker("r", ms_at(420.0), Some(ms_at(700.0)), "Cry"),
    ];
    let view = || technique_lane(&t, dur, 0, 0);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let count = ui.find(view(), "2").expect("the cluster's count").bounds();
    assert!(
        count.x + count.width <= x(420.0),
        "{count:?} before the range"
    );
    let messages = ui.run(
        view(),
        [move_to(count.center_x(), LANE_CY), press(), release()],
    );
    assert!(
        matches!(
            messages.as_slice(),
            [Message::TechniqueCluster(ids)] if ids == &["a".to_string(), "b".to_string()]
        ),
        "{messages:?}"
    );
}

// A cluster at the lane's start with a range starting under its count
// (notes at 4.2 px, a range at 17.5 px: no room to hold the 34 px pill back
// before it) was held to x = 0 and drawn under the range: the range's label
// covered the count, and a click on it opened the range.
#[test]
fn a_clusters_count_at_the_lanes_start_stays_over_a_range_starting_under_it() {
    let places = |chips: &[(f32, Option<f32>, f32, bool)]| chip_places(chips, 1000.0);
    // The cluster at the start, whole; the range's label past its count,
    // stopping where it did (the bar stays at 17.5).
    assert_eq!(
        places(&[(4.2, None, 34.0, true), (17.5, Some(200.0), 80.0, false)]),
        [(0.0, 34.0), (34.0, 80.0)]
    );
    assert_eq!(
        places(&[
            (4.2, None, 34.0, true),
            (17.5, Some(200.0), 80.0, false),
            (80.0, None, 50.0, false)
        ]),
        [(0.0, 34.0), (34.0, 46.0), (80.0, 50.0)]
    );
    // A range too short to show its glyph past the count: left where it
    // was, under the count (moved, its glyph ended past its bar), and
    // listed in the cluster instead.
    assert_eq!(
        places(&[(4.2, None, 34.0, true), (17.5, Some(20.0), 80.0, false)]),
        [(0.0, 34.0), (17.5, CHIP_ICON_ONLY)]
    );
    // (The range after the points at the pill's time; the lane lists them
    // in time order.)
    assert_eq!(
        lane_groups(&[4.2, 8.0], &[(17.5, 20.0)], 1000.0, |_| 34.0),
        [vec![0, 2, 1]]
    );
    // The lane: the count reads, clear of the range's label, and opens
    // the cluster's list.
    crate::ui::core::theme::font::install();
    let dur = 30_000;
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let ms_at = |px: f32| round_to_i64(f64::from(px) * dur as f64 / body);
    let mut t = track(0, 10_000);
    t.technique_markers = vec![
        marker("a", ms_at(4.2), None, "Twang"),
        marker("b", ms_at(8.0), None, "Belt"),
        marker("r", ms_at(17.5), Some(ms_at(700.0)), "Cry"),
    ];
    let view = || technique_lane(&t, dur, 0, 0);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let count = ui.find(view(), "2").expect("the cluster's count").bounds();
    let cry = ui.find(view(), "Cry").expect("the range's label").bounds();
    // At the lane's start, with its 6 px padding and 10 px glyph and the
    // glyph's 5 px gap before the count; the range's label after the
    // pill's 6 px padding, with the same before its text.
    assert!(
        (count.x - 21.0 - TRACK_HEADER_W).abs() < 0.5,
        "{count:?} at the start"
    );
    assert!(
        count.x + count.width + 6.0 <= cry.x - 21.0 + 0.5,
        "{count:?} {cry:?}"
    );
    let messages = ui.run(
        view(),
        [move_to(count.center_x(), LANE_CY), press(), release()],
    );
    assert!(
        matches!(
            messages.as_slice(),
            [Message::TechniqueCluster(ids)] if ids == &["a".to_string(), "b".to_string()]
        ),
        "{messages:?}"
    );
}

// Over random lanes, grouped as the lane groups them: every cluster in view
// keeps its whole count inside the lane, no other cluster's pill drawn over
// it (the clusters' pills are drawn over everything else), and no later
// range's label starts under it.
#[test]
fn a_clusters_count_is_never_covered_on_a_random_lane() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move |below: f32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32 / (1u64 << 24) as f32 * below
    };
    let width = 1000.0;
    let cluster = |n: usize| 27.0 + 7.0 * n.to_string().len() as f32;
    for lane in 0..20_000 {
        let mut points: Vec<f32> = (0..(next(12.0) as usize))
            .map(|_| next(width + 80.0) - 40.0)
            .collect();
        points.sort_by(f32::total_cmp);
        let ranges: Vec<(f32, f32)> = (0..(next(4.0) as usize))
            .map(|_| (next(width + 80.0) - 40.0, 5.0 + next(300.0)))
            .collect();
        let groups = lane_groups(&points, &ranges, width, cluster);
        let mut chips: Vec<(f32, Option<f32>, f32, bool)> = Vec::new();
        for group in &groups {
            let whole = group.len() > 1;
            let natural = if whole {
                cluster(group.len())
            } else {
                22.0 + next(150.0)
            };
            chips.push((points[group[0]], None, natural, whole));
        }
        // The ranges not listed in a cluster.
        for (r, &(left, bar)) in ranges.iter().enumerate() {
            if !groups.iter().flatten().any(|&i| i == points.len() + r) {
                chips.push((left, Some(bar), 22.0 + next(150.0), false));
            }
        }
        // As the lane sorts them: stable, a pill before a range at its time.
        chips.sort_by(|a, b| a.0.total_cmp(&b.0));
        let places = chip_places(&chips, width);
        let pill = |i: usize| (places[i].0, places[i].0 + places[i].1);
        for (i, &(left, _, natural, whole)) in chips.iter().enumerate() {
            if !whole || !(0.0..=width).contains(&left) {
                continue;
            }
            let (a, b) = pill(i);
            let case = || format!("lane {lane}: chip {i} of {chips:?} at {places:?}");
            assert!(places[i].1 == natural, "cut: {}", case());
            assert!(a >= 0.0 && b <= width + 0.01, "past the lane: {}", case());
            for (j, &(_, bar, _, other)) in chips.iter().enumerate() {
                let (c, d) = pill(j);
                if j != i && other {
                    assert!(d <= a + 0.01 || c >= b - 0.01, "under {j}: {}", case());
                }
                if j > i && bar.is_some() {
                    assert!(c >= b - 0.01, "range {j}'s label over it: {}", case());
                }
            }
        }
    }
}

// A point note at 0:06.1 and a range from 0:06.3: the note's pill stayed
// at its note, and the range, drawn after it, covered all of it but a 6 px
// sliver, which alone still opened the note. Held back before the range by
// its glyph, as a cluster is by its count, it shows whole and opens.
#[test]
fn a_lone_pill_just_before_a_range_is_held_back_clear_of_it() {
    let places = |chips: &[(f32, Option<f32>, f32, bool)]| chip_places(chips, 1000.0);
    assert_eq!(
        places(&[
            (100.0, None, 80.0, false),
            (106.0, Some(200.0), 80.0, false)
        ]),
        [(84.0, CHIP_ICON_ONLY), (106.0, 80.0)]
    );
    // At the range's own time too (the lane orders the pill first).
    assert_eq!(
        places(&[
            (106.0, None, 80.0, false),
            (106.0, Some(200.0), 80.0, false)
        ]),
        [(84.0, CHIP_ICON_ONLY), (106.0, 80.0)]
    );
    // Held back over the pill before it, it joins that one's group.
    let groups = |points: &[f32]| point_groups(points, &[106.0], 1000.0, |_| 34.0);
    assert_eq!(groups(&[100.0]), [vec![0]]);
    assert_eq!(groups(&[70.0, 100.0]), [vec![0, 1]]);
    assert_eq!(groups(&[40.0, 100.0]), [vec![0], vec![1]]);
    // The lanes: a press on the glyph's middle opens the note (or the
    // marker), and one on the range opens the range.
    crate::ui::core::theme::font::install();
    let dur = 30_000;
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let ms_at = |px: f32| round_to_i64(f64::from(px) * dur as f64 / body);
    let x = |px: f32| TRACK_HEADER_W + px;
    let mut t = track(0, 10_000);
    t.notes = vec![
        note("p", ms_at(300.0), None, "Breath"),
        note("r", ms_at(306.0), Some(ms_at(600.0)), "Phrase"),
    ];
    t.technique_markers = vec![
        marker("p", ms_at(300.0), None, "Twang"),
        marker("r", ms_at(306.0), Some(ms_at(600.0)), "Belt"),
    ];
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let mut tap = |lane: Element<'_, Message>, px: f32| {
        ui.run(lane, [move_to(x(px), LANE_CY), press(), release()])
    };
    let notes = tap(notes_lane(&t, dur, 0, 0), 306.0 - 11.0);
    assert!(
        matches!(notes.as_slice(), [Message::EditNote(id)] if id == "p"),
        "{notes:?}"
    );
    let notes = tap(notes_lane(&t, dur, 0, 0), 320.0);
    assert!(
        matches!(notes.as_slice(), [Message::EditNote(id)] if id == "r"),
        "{notes:?}"
    );
    let markers = tap(technique_lane(&t, dur, 0, 0), 306.0 - 11.0);
    assert!(
        matches!(markers.as_slice(), [Message::EditTechnique(id)] if id == "p"),
        "{markers:?}"
    );
    let markers = tap(technique_lane(&t, dur, 0, 0), 320.0);
    assert!(
        matches!(markers.as_slice(), [Message::EditTechnique(id)] if id == "r"),
        "{markers:?}"
    );
}

// A range at 300–400 px, a point note at 306 px and a range from 312 px:
// the note's pill, held back before the second range, lay over the first
// range's label from 290 px, and the second range over the rest of it and
// over its bar, so no press on the lane opened the first range and its
// label was overprinted. Under the held-back pill, it is listed in the
// pill's cluster.
#[test]
fn a_range_starting_under_a_held_back_pill_is_listed_in_its_cluster() {
    // The pill, held back to 290, over the first range's start: taken in
    // (a range's index past the points'), and the cluster, wider, held
    // back before the second range.
    assert_eq!(
        lane_groups(&[306.0], &[(300.0, 100.0), (312.0, 200.0)], 1000.0, |_| {
            34.0
        }),
        [vec![0, 1]]
    );
    assert_eq!(
        chip_places(
            &[(306.0, None, 34.0, true), (312.0, Some(200.0), 80.0, false)],
            1000.0
        ),
        [(278.0, 34.0), (312.0, 80.0)]
    );
    // A cluster held back over one too.
    assert_eq!(
        lane_groups(
            &[300.0, 304.0],
            &[(290.0, 30.0), (312.0, 200.0)],
            1000.0,
            |_| 34.0
        ),
        [vec![0, 2, 1]]
    );
    // And at the lane's end, where a pill is held inside it.
    assert_eq!(
        lane_groups(&[995.0], &[(985.0, 22.0)], 1000.0, |_| 34.0),
        [vec![0, 1]]
    );
    // A range starting before the held-back pill keeps its own chip.
    assert_eq!(
        lane_groups(&[306.0], &[(260.0, 100.0), (312.0, 200.0)], 1000.0, |_| {
            34.0
        }),
        [vec![0]]
    );
    // The lane: the cluster lists both, in time order, and the second
    // range opens from its label.
    crate::ui::core::theme::font::install();
    let dur = 30_000;
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let ms_at = |px: f32| round_to_i64(f64::from(px) * dur as f64 / body);
    let mut t = track(0, 10_000);
    t.notes = vec![
        note("a", ms_at(300.0), Some(ms_at(400.0)), "Belt"),
        note("p", ms_at(306.0), None, "Twang"),
        note("r", ms_at(312.0), Some(ms_at(512.0)), "Phrase"),
    ];
    let view = || notes_lane(&t, dur, 0, 0);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    assert!(ui.find(view(), "Belt").is_none(), "no label of its own");
    let count = ui.find(view(), "2").expect("the cluster's count").bounds();
    let messages = ui.run(
        view(),
        [move_to(count.center_x(), LANE_CY), press(), release()],
    );
    assert!(
        matches!(
            messages.as_slice(),
            [Message::NoteCluster(ids)] if ids == &["a".to_string(), "p".to_string()]
        ),
        "{messages:?}"
    );
    let phrase = ui.find(view(), "Phrase").expect("its label").bounds();
    assert!(phrase.x >= count.x + count.width, "{count:?} {phrase:?}");
    let messages = ui.run(
        view(),
        [move_to(phrase.center_x(), LANE_CY), press(), release()],
    );
    assert!(
        matches!(messages.as_slice(), [Message::EditNote(id)] if id == "r"),
        "{messages:?}"
    );
}

// Every range's label under a pill at the lane's start went to one place
// past it, the later drawn over the earlier, so the earlier could not be
// reached; and a short range's glyph went past its own bar, reading as a
// mark of its own. Each moved label now starts past the one before it, and
// a range with no room for its glyph on its bar past them is listed in the
// pill's cluster.
#[test]
fn labels_moved_past_a_pill_at_the_lanes_start_stack_and_stay_on_their_bars() {
    let places = |chips: &[(f32, Option<f32>, f32, bool)]| chip_places(chips, 1000.0);
    // A lone pill at the lane's start, a range under its glyph: the
    // range's label past the glyph.
    assert_eq!(
        places(&[(4.0, None, 80.0, false), (10.0, Some(200.0), 80.0, false)]),
        [(0.0, CHIP_ICON_ONLY), (22.0, 80.0)]
    );
    // Two: one after the other, the first its glyph alone (the second
    // starts under it).
    assert_eq!(
        places(&[
            (4.0, None, 80.0, false),
            (10.0, Some(200.0), 80.0, false),
            (15.0, Some(200.0), 80.0, false)
        ]),
        [(0.0, CHIP_ICON_ONLY), (22.0, CHIP_ICON_ONLY), (44.0, 80.0)]
    );
    // One too short for its glyph past the pill stays where it was...
    assert_eq!(
        places(&[(4.0, None, 80.0, false), (10.0, Some(30.0), 80.0, false)]),
        [(0.0, CHIP_ICON_ONLY), (10.0, CHIP_ICON_ONLY)]
    );
    // ...and the lane lists it in the pill's cluster, a range's index
    // past the points'; a longer one keeps its bar.
    let groups = |ranges: &[(f32, f32)]| lane_groups(&[4.0], ranges, 1000.0, |_| 34.0);
    assert_eq!(groups(&[(10.0, 30.0)]), [vec![0, 1]]);
    assert_eq!(groups(&[(10.0, 200.0)]), [vec![0]]);
    // Taken in, the pill (now a cluster, wider) can leave the next one no
    // room either.
    assert_eq!(groups(&[(10.0, 30.0), (12.0, 40.0)]), [vec![0, 1, 2]]);
    // So is a pill starting under the labels moved past it: drawn over
    // them, it covered a moved label's glyph (here at 22 to 44, with room
    // for no more before the pill at 40).
    assert_eq!(
        lane_groups(&[4.0, 40.0], &[(10.0, 200.0)], 1000.0, |_| 34.0),
        [vec![0, 1]]
    );
    // The lane: the short range opens from the cluster's list, the long
    // one from its label past the pill.
    crate::ui::core::theme::font::install();
    let dur = 30_000;
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let ms_at = |px: f32| round_to_i64(f64::from(px) * dur as f64 / body);
    let mut t = track(0, 10_000);
    t.notes = vec![
        note("p", ms_at(4.0), None, "Breath"),
        note("short", ms_at(10.0), Some(ms_at(30.0)), "Short"),
        note("long", ms_at(12.0), Some(ms_at(400.0)), "Long"),
    ];
    let view = || notes_lane(&t, dur, 0, 0);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let count = ui.find(view(), "2").expect("the cluster's count").bounds();
    let messages = ui.run(
        view(),
        [move_to(count.center_x(), LANE_CY), press(), release()],
    );
    assert!(
        matches!(
            messages.as_slice(),
            [Message::NoteCluster(ids)] if ids == &["p".to_string(), "short".to_string()]
        ),
        "{messages:?}"
    );
    let long = ui
        .find(view(), "Long")
        .expect("the long range's label")
        .bounds();
    assert!(long.x >= count.x + count.width, "{count:?} {long:?}");
    let messages = ui.run(
        view(),
        [move_to(long.center_x(), LANE_CY), press(), release()],
    );
    assert!(
        matches!(messages.as_slice(), [Message::EditNote(id)] if id == "long"),
        "{messages:?}"
    );
}

// Over random lanes, laid out as the lane lays them out: the pointer reaches
// every range in the lane (its label, its bar, or the pill of the cluster
// that lists it) and every point in it (its pill, or its cluster's); each
// pill in the lane over its whole glyph, and each label moved past a pill
// at the lane's start over its whole glyph too, which never ends past its
// own bar. (A range is reached somewhere, however little: one starting
// just before a pill or another range shows only the stretch up to it.)
#[test]
fn every_chip_on_a_random_lane_can_be_reached_and_no_label_leaves_its_bar() {
    let mut seed = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move |below: f32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed >> 40) as f32 / (1u64 << 24) as f32 * below
    };
    // What a chip is.
    #[derive(Debug, Clone, Copy)]
    enum Of {
        Group(usize),
        Range(usize),
    }
    let width = 1000.0;
    let cluster = |n: usize| 27.0 + 7.0 * n.to_string().len() as f32;
    for lane in 0..20_000 {
        // Every other lane crowded at its start, where pills cannot be
        // held back before a range. As `marker_box` places them: points up
        // to 20 px past either edge, ranges inside the lane and at least a
        // glyph wide.
        let span = if lane % 2 == 0 { 120.0 } else { width + 40.0 };
        let mut points: Vec<f32> = (0..(next(8.0) as usize))
            .map(|_| next(span) - 20.0)
            .collect();
        points.sort_by(f32::total_cmp);
        let mut ranges: Vec<(f32, f32)> = (0..(next(5.0) as usize))
            .map(|_| (next(span) - 20.0, CHIP_ICON_ONLY + next(150.0)))
            .filter(|r| (0.0..=width).contains(&r.0))
            .collect();
        ranges.sort_by(|a, b| a.0.total_cmp(&b.0));
        let groups = lane_groups(&points, &ranges, width, cluster);
        let listed = |r: usize| groups.iter().flatten().any(|&i| i == points.len() + r);
        // As the lane builds them: the pills, then the ranges not listed.
        let mut built: Vec<(ChipShape, Of)> = Vec::new();
        for (g, group) in groups.iter().enumerate() {
            let whole = group.len() > 1;
            let natural = if whole {
                cluster(group.len())
            } else {
                22.0 + next(150.0)
            };
            built.push(((points[group[0]], None, natural, whole), Of::Group(g)));
        }
        for (r, &(left, bar)) in ranges.iter().enumerate() {
            if !listed(r) {
                built.push(((left, Some(bar), 27.0 + next(150.0), false), Of::Range(r)));
            }
        }
        built.sort_by(|a, b| a.0 .0.total_cmp(&b.0 .0));
        let (chips, of): (Vec<_>, Vec<_>) = built.into_iter().unzip();
        let places = chip_places(&chips, width);
        // Each element in drawing order: its stretch, what the pointer
        // reaches it after (bars, then labels, then pills: MarkerChips) and
        // its chip.
        let mut elements: Vec<(f32, f32, u8, usize)> = Vec::new();
        for (i, &(left, bar, _, whole)) in chips.iter().enumerate() {
            if let Some(bar) = bar {
                elements.push((left, left + bar, 0, i));
            }
            let (at, w) = places[i];
            let pill = bar.is_none() && (whole || left >= 0.0);
            elements.push((at, at + w, if pill { 2 } else { 1 }, i));
        }
        // Where in the lane the pointer reaches element `e`: its stretch,
        // less what it reaches first.
        let reached = |e: usize| -> Vec<(f32, f32)> {
            let (a, b, rank, _) = elements[e];
            let mut free = vec![(a.max(0.0), b.min(width))];
            for (o, &(c, d, other, _)) in elements.iter().enumerate() {
                if other < rank || (other == rank && o <= e) {
                    continue;
                }
                free = free
                    .into_iter()
                    .flat_map(|(x, y)| [(x, y.min(c)), (x.max(d), y)])
                    .filter(|(x, y)| y > x)
                    .collect();
            }
            free.retain(|(x, y)| y > x);
            free
        };
        // How much of chip `i`'s glyph (its label's first 22 px, in the
        // lane) the pointer reaches.
        let glyph_shown = |i: usize| {
            let (at, w) = places[i];
            let glyph = (at.max(0.0), (at + w.min(CHIP_ICON_ONLY)).min(width));
            let label = (0..elements.len())
                .rfind(|&e| elements[e].3 == i)
                .expect("its label");
            let shown: f32 = reached(label)
                .iter()
                .map(|&(x, y)| (y.min(glyph.1) - x.max(glyph.0)).max(0.0))
                .sum();
            shown >= glyph.1 - glyph.0 - 0.02
        };
        // Whether the pointer reaches chip `i` anywhere in the lane.
        let reachable =
            |i: usize| (0..elements.len()).any(|e| elements[e].3 == i && !reached(e).is_empty());
        let case = || format!("lane {lane}: {chips:?} at {places:?}, groups {groups:?}");
        for (i, &(left, bar, _, whole)) in chips.iter().enumerate() {
            let (at, w) = places[i];
            match bar {
                Some(bar) if at != left => {
                    assert!(glyph_shown(i), "moved label {i} covered: {}", case());
                    assert!(
                        at + w <= left + bar + 0.01,
                        "label {i} past its bar: {}",
                        case()
                    );
                }
                None if (0.0..=width).contains(&left) => {
                    assert!(
                        glyph_shown(i),
                        "pill {i} (whole: {whole}) covered: {}",
                        case()
                    );
                }
                _ => {}
            }
        }
        // Every range starting in the lane (one at its end lies past it),
        // and every point in it, through its own chip or its cluster's.
        let chip_of = |member: usize| {
            of.iter()
                .position(|&o| match o {
                    Of::Range(r) => points.len() + r == member,
                    Of::Group(g) => groups[g].contains(&member),
                })
                .expect("its chip")
        };
        for (r, &(left, _)) in ranges.iter().enumerate() {
            if left < width {
                let i = chip_of(points.len() + r);
                assert!(reachable(i), "range {r} (chip {i}) unreached: {}", case());
            }
        }
        for (p, &left) in points.iter().enumerate() {
            if (0.0..=width).contains(&left) {
                let i = chip_of(p);
                assert!(reachable(i), "point {p} (chip {i}) unreached: {}", case());
            }
        }
    }
}

// The playhead was drawn over a marker's pill and cut its text ("Twan|g"):
// it breaks around a chip's label, and crosses the lane above and below it.
#[test]
fn the_playhead_breaks_around_a_chips_label() {
    crate::ui::core::theme::font::install();
    let mut t = track(0, 10_000);
    t.notes = vec![note("n", 5_000, None, "Twang")];
    let dur = 10_000;
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let x = |ms: i64| TRACK_HEADER_W + lane_x_of(ms, dur, 0, body) as f32;
    let lit = |px: [u8; 4]| px[..3].iter().all(|&c| c > 200);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let label = ui
        .find(notes_lane(&t, dur, 0, 5_200), "Twang")
        .expect("the label")
        .bounds();
    let at = x(5_200);
    assert!(label.x < at && at < label.x + label.width, "{label:?} {at}");
    let column = at.floor() as usize;
    // Under the text, on the pill's face: no line; above the pill: the line.
    let face = (label.y + label.height + 1.0) as usize;
    let frame = ui.snapshot(notes_lane(&t, dur, 0, 5_200));
    assert!(!lit(frame.pixel(column, face)), "through the pill");
    assert!(lit(frame.pixel(column, 2)), "above it");
    // Clear of the pill: down the lane.
    let frame = ui.snapshot(notes_lane(&t, dur, 0, 2_000));
    assert!(lit(frame.pixel(x(2_000).floor() as usize, face)));
}

// Two notes at 23.7 s and 23.9 s, at the end of a 24 s timeline, drew as one
// pill with no count, held back by its glyph alone: it read as one note.
#[test]
fn a_cluster_at_the_lanes_end_keeps_its_count_over_its_notes() {
    let places = |chips: &[(f32, Option<f32>, f32, bool)]| chip_places(chips, 1000.0);
    // Held inside by its glyph and count, reaching over its notes to the
    // lane's end.
    assert_eq!(places(&[(990.0, None, 34.0, true)]), [(966.0, 34.0)]);
    assert_eq!(places(&[(1000.0, None, 34.0, true)]), [(966.0, 34.0)]);
    // With room, at its first note.
    assert_eq!(places(&[(900.0, None, 34.0, true)]), [(900.0, 34.0)]);
    // A pill after it, clear of it, leaves it at its note.
    assert_eq!(
        places(&[(900.0, None, 41.0, true), (941.0, None, 50.0, false)]),
        [(900.0, 41.0), (941.0, 50.0)]
    );
    // The lane: the pill reads "2", inside the lane, over both notes.
    let mut t = track(0, 24_000);
    t.notes = vec![
        note("a", 23_700, None, "Flat"),
        note("b", 23_900, None, "Jaw"),
    ];
    let dur = 24_000;
    let body = f64::from(LANE_W - TRACK_HEADER_W);
    let x = |ms: i64| TRACK_HEADER_W + lane_x_of(ms, dur, 0, body) as f32;
    let view = || notes_lane(&t, dur, 0, 0);
    let mut ui = LiveUi::new(Size::new(LANE_W, 56.0));
    let count = ui.find(view(), "2").expect("the cluster's count").bounds();
    assert!(count.x + count.width <= LANE_W, "{count:?} inside the lane");
    // Its glyph sits before the count, 6 px in from the pill's left.
    let pill_left = count.x - 5.0 - 10.0 - 6.0;
    assert!(
        pill_left < x(23_700) && count.x + count.width + 6.0 >= x(23_900),
        "{count:?} over its notes at {} and {}",
        x(23_700),
        x(23_900)
    );
    let messages = ui.run(
        view(),
        [move_to(count.center_x(), LANE_CY), press(), release()],
    );
    assert!(
        matches!(
            messages.as_slice(),
            [Message::NoteCluster(ids)] if ids == &["a".to_string(), "b".to_string()]
        ),
        "{messages:?}"
    );
}

// A deleted technique's marker said so in the Techniques tab, not in the
// lane, and a chip cut short (to its glyph, "…") could not be read there at
// all: the lane's chips handed their tooltips' overlays to nothing. Now a
// cut chip shows its whole name, a deleted technique's says it was
// deleted, as the tab does, and a chip shown whole has no tip.
#[test]
fn a_lane_chip_cut_short_shows_its_name_and_a_deleted_ones_says_so() {
    use crate::ui::core::widgets::material_tooltip::testing::shows_tip;
    let item = |id: &str, ms: i64, label: &str, gone: Option<&'static str>| LaneItem {
        id: id.into(),
        start_ms: ms,
        end_ms: None,
        label: label.into(),
        on_tap: Message::EditTechnique(id.into()),
        on_menu: Message::EditTechnique(id.into()),
        gone,
    };
    let items = vec![
        item("whole", 1000, "Belt", None),
        // 30 px before the next: its glyph alone.
        item("cut", 3000, "Head voice through the passaggio", None),
        item("next", 3500, "Twang", None),
        item("deleted", 7000, "Falsetto", Some(DELETED_TECHNIQUE)),
    ];
    let view = || -> Element<'_, Message> {
        let lane = marker_lane(
            Space::new().into(),
            MarkerStyle::technique(Studio::track_color(0)),
            items.clone(),
            10_000,
            0,
            0,
            Lane::Technique,
        );
        container(container(lane.body).width(600).height(MARKER_LANE_HEIGHT))
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    };
    let size = Size::new(600.0, 200.0);
    let on = |ms: i64| Point::new(ms as f32 * 600.0 / 10_000.0 + 8.0, MARKER_LANE_HEIGHT / 2.0);
    assert!(!shows_tip(size, on(1000), view), "shown whole");
    assert!(shows_tip(size, on(3000), view), "cut short");
    assert!(!shows_tip(size, on(3500), view), "the next, whole");
    assert!(shows_tip(size, on(7000), view), "deleted");
}

// Two techniques whose long names start alike ("An Absurdly Long Technique
// Name … Alpha", "… Beta") both read "An Absurdly Long …" on their pills,
// with no tooltip: a pill's label stops at 150 px, so it measured no wider
// than that and never counted as cut. A technique's name is cut in the
// middle, its end showing, and shows whole in a tip while cut (on a
// range's bar too); a note's text keeps its start, cut at its end.
#[test]
fn long_technique_names_that_start_alike_read_apart_on_their_pills() {
    use crate::ui::core::widgets::material_tooltip::testing::shows_tip;
    use iced_test::selector::Candidate;
    let name = |end: &str| format!("An Absurdly Long Technique Name For Testing {end}");
    let item = |id: &str, ms: i64, end_ms: Option<i64>, end: &str| LaneItem {
        id: id.into(),
        start_ms: ms,
        end_ms,
        label: name(end),
        on_tap: Message::EditTechnique(id.into()),
        on_menu: Message::EditTechnique(id.into()),
        gone: None,
    };
    // 180 px apart on a 600 px lane: room for a whole 150 px label each.
    let items = vec![
        item("alpha", 1000, None, "Alpha"),
        item("beta", 4000, None, "Beta"),
        item("gamma", 7000, Some(9000), "Gamma"),
    ];
    let view_of = |style: MarkerStyle| {
        let items = items.clone();
        move || -> Element<'static, Message> {
            let lane = marker_lane(
                Space::new().into(),
                style,
                items.clone(),
                10_000,
                0,
                0,
                Lane::Technique,
            );
            container(container(lane.body).width(600).height(MARKER_LANE_HEIGHT))
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        }
    };
    let size = Size::new(600.0, 200.0);
    let shown = |view: &dyn Fn() -> Element<'static, Message>| -> Vec<String> {
        LiveUi::new(size).find_all(view(), |candidate: Candidate<'_>| match candidate {
            Candidate::Text { content, .. } if content.contains('\u{2026}') => {
                Some(content.to_string())
            }
            _ => None,
        })
    };
    let techniques = view_of(MarkerStyle::technique(Studio::track_color(0)));
    let cut = shown(&techniques);
    for end in ["Alpha", "Beta", "Gamma"] {
        assert!(
            cut.iter().any(|c| c.starts_with("An") && c.ends_with(end)),
            "{end}'s end shows: {cut:?}"
        );
    }
    let on = |ms: i64| Point::new(ms as f32 * 600.0 / 10_000.0 + 8.0, MARKER_LANE_HEIGHT / 2.0);
    assert!(shows_tip(size, on(1000), &techniques), "Alpha whole");
    assert!(shows_tip(size, on(4000), &techniques), "Beta whole");
    assert!(shows_tip(size, on(7000), &techniques), "Gamma whole");
    // A note's text, cut at its end.
    let notes = shown(&view_of(MarkerStyle::NOTE));
    assert!(
        notes
            .iter()
            .any(|c| c.starts_with("An Absurdly") && c.ends_with('\u{2026}')),
        "{notes:?}"
    );
}

/// Its chip was nearly three times as strong as a live technique's, under
/// grey text.
#[test]
fn the_marker_of_a_deleted_technique_is_fainter_than_a_live_one_and_can_be_read() {
    use crate::ui::core::theme::contrast;
    for color in Studio::TRACK_COLORS {
        let live = MarkerStyle::technique(color);
        let gone = live.faint();
        assert!(gone.fill.a < live.fill.a && gone.border.a < live.border.a);
        assert!(gone.icon_color.a < live.icon_color.a);
        let on = |under: f32, over: f32| under + (over - under) * gone.fill.a;
        let chip = iced::Color::from_rgb(
            on(Studio::WELL.r, gone.fill.r),
            on(Studio::WELL.g, gone.fill.g),
            on(Studio::WELL.b, gone.fill.b),
        );
        let read = contrast(gone.label_color, chip);
        assert!(read >= 4.0, "{read} on {color:?}");
    }
}
