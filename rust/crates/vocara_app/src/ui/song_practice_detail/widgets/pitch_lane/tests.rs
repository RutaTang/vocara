//! The pitch lane's tests: `pitch_memo_test.dart`, the pitch parts of
//! `voice_metrics_test.dart`, `lane_painter_window_test.dart`,
//! `analysis_frame_timing_test.dart` and `analysis_lanes_test.dart`.
//!
//! Where a Dart test analysed real audio (`computeVoiceMetrics`, not ported
//! yet), the metrics are built by hand with the F0 the analysis gives such
//! audio, on the production framing. Raster comparisons render through
//! `iced_test`'s headless renderer.

use std::f64::consts::PI;
use std::io::BufReader;
use std::path::Path as FsPath;

use iced::widget::{canvas as canvas_widget, row, Space};
use iced::Settings;
use vocara_model::models::audio_track::AudioTrackKind;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::dart_num::pow_f64;

use super::*;
use crate::ui::core::theme::app_theme;
use crate::ui::core::widgets::painter::testing::assert_alike;
use crate::ui::core::widgets::studio_text;

const SR: i64 = 48000;
const HOP: i64 = 512;
const FFT: i64 = 2048;

/// Hand-built metrics on a framing: `f0(i)` per frame (NaN = unvoiced), the
/// other curves flat.
fn metrics_with(frames: usize, hop: i64, f0: impl Fn(usize) -> f64) -> VoiceMetrics {
    let f0: Vec<f32> = (0..frames).map(|i| f0(i) as f32).collect();
    let nan = vec![f32::NAN; frames];
    VoiceMetrics {
        frames,
        hop,
        fft_size: FFT,
        sample_rate: SR,
        ring: vec![0.0; frames],
        tilt: vec![0.0; frames],
        cpp: vec![0.0; frames],
        loudness: vec![-20.0; frames],
        steady: None,
        active: f0.iter().map(|hz| u8::from(hz.is_finite())).collect(),
        f0,
        f1: nan.clone(),
        f2: nan.clone(),
        f3: nan.clone(),
        h1h2: nan,
        h1h2_avg: f64::NAN,
        ring_avg: 0.0,
        tilt_avg: 0.0,
        cpp_avg: 0.0,
        peak_dbfs: f64::NAN,
        clipped_fraction: 0.0,
        snr_db: f64::NAN,
    }
}

fn track(start_ms: i64, duration_ms: i64) -> AudioTrack {
    AudioTrack::new(
        "t1",
        AudioTrackKind::Vocal,
        "Take 1",
        DateTime::utc_ymd(2026, 1, 1),
    )
    .with_audio("/x.wav", start_ms, duration_ms, Vec::new())
}

// ------------------------------------------------------------ formatting

#[test]
fn notes_and_cents_read_as_the_dart_labels() {
    assert_eq!(semi_name(57), "A3");
    assert_eq!(semi_name(60), "C4");
    assert_eq!(semi_name(61), "C♯4");
    // Dart's `%` is never negative and its `~/` truncates.
    assert_eq!(semi_name(-1), "B-1");
    assert_eq!(semi_name(-13), "B-2");
    assert_eq!(cents_str(12.4), "+12¢");
    assert_eq!(cents_str(-7.5), "−8¢");
    assert_eq!(cents_str(-0.4), "0¢");
    assert_eq!(cents_str(0.0), "0¢");
}

#[test]
fn the_sung_line_is_in_tune_green_and_out_of_tune_orange() {
    assert_eq!(contour_color(true), Studio::IN_TUNE);
    assert_eq!(contour_color(false), Studio::OUT_OF_TUNE);
}

#[test]
fn a_note_is_judged_by_the_cents_it_reads() {
    let off = |median_cents: f64| PitchNote {
        start_frame: 0,
        end_frame: 10,
        semitone: 60,
        median_cents,
    };
    for sign in [1.0, -1.0] {
        assert!(off(sign * 25.0).in_tune() && off(sign * 25.4).in_tune());
        assert!(!off(sign * 25.6).in_tune(), "26");
        let notes = [off(sign * 30.4), off(sign * 30.6)];
        assert_eq!(cents_str(notes[0].median_cents.abs()), "+30¢");
        assert_eq!(worst_notes(&notes), BTreeSet::from([1]), "beyond 30");
    }
}

#[test]
fn the_header_sums_up_the_range_and_the_average_deviation() {
    let note = |start_frame, end_frame, semitone, median_cents| PitchNote {
        start_frame,
        end_frame,
        semitone,
        median_cents,
    };
    // C4 for 10 frames at +6¢, D5 for 30 at +2¢: avg +3¢.
    assert_eq!(
        pitch_summary(&[note(0, 9, 60, 6.0), note(10, 39, 74, 2.0)]).as_deref(),
        Some("C4 – D5 · avg +3¢")
    );
    assert_eq!(
        pitch_summary(&[note(0, 9, 57, -12.0)]).as_deref(),
        Some("A3 · avg −12¢")
    );
    assert_eq!(pitch_summary(&[]), None);
}

// -------------------------------------------------- voice_metrics_test

/// A steady sung pitch: `hz` with a ±`wobble_cents` 5.5 Hz wobble, voiced
/// from 0.1 s to 0.9 s of a one-second take (as the analysis reads a
/// synthetic vowel).
fn steady(hz: f64, wobble_cents: f64) -> VoiceMetrics {
    let fps = SR as f64 / HOP as f64;
    metrics_with(90, HOP, |i| {
        if !(9..=84).contains(&i) {
            return f64::NAN;
        }
        let cents = wobble_cents * (2.0 * PI * 5.5 * i as f64 / fps).sin();
        hz * pow_f64(2.0, cents / 1200.0)
    })
}

fn longest(notes: &[PitchNote]) -> PitchNote {
    *notes
        .iter()
        .reduce(|a, b| if a.frames() >= b.frames() { a } else { b })
        .expect("notes")
}

#[test]
fn segment_pitch_notes_groups_a_steady_vowel_into_one_note_near_its_pitch() {
    let m = steady(196.0, 6.0); // G3
    let notes = segment_pitch_notes(&m, MIN_NOTE_FRAMES, MAX_NOTE_GAP);
    assert!(!notes.is_empty());
    let main = longest(&notes);
    assert_eq!(main.semitone, 55, "G3 = MIDI 55");
    assert!(main.median_cents.abs() < 20.0);
    assert!(pitch_in_tune_percent(&notes) > 80.0);
}

#[test]
fn a_fifty_cent_off_note_near_a_semitone_boundary_survives_as_one_off_note() {
    // 201.7 Hz ≈ 50 cents above G3 — without hysteresis the wobble would
    // flip-flop round() and fragment it into dropped sub-min runs, vanishing
    // entirely.
    let m = steady(201.7, 8.0);
    let notes = segment_pitch_notes(&m, MIN_NOTE_FRAMES, MAX_NOTE_GAP);
    assert!(!notes.is_empty());
    let main = longest(&notes);
    assert!(
        main.median_cents.abs() > 35.0,
        "should stay flagged off-pitch, not disappear"
    );
    assert_eq!(main.frames(), 76, "one note over every voiced frame");
}

/// A take of `midi` (NaN is unvoiced), ten unvoiced frames before and after.
fn singing(midi: &[f64]) -> VoiceMetrics {
    metrics_with(midi.len() + 20, HOP, |i| {
        let midi = i.checked_sub(10).and_then(|i| midi.get(i));
        midi.map_or(f64::NAN, |m| 440.0 * pow_f64(2.0, (m - 69.0) / 12.0))
    })
}

/// `midi` with a vibrato: `extent` semitones either way, `hz` times a second.
fn with_vibrato(midi: &[f64], extent: f64, hz: f64) -> Vec<f64> {
    let fps = SR as f64 / HOP as f64;
    midi.iter()
        .enumerate()
        .map(|(i, m)| m + extent * (2.0 * PI * hz * i as f64 / fps).sin())
        .collect()
}

/// Each bar as (first frame, last frame, semitone), frames counted from the
/// first sung.
fn bars(midi: &[f64]) -> Vec<(usize, usize, i64)> {
    segment_pitch_notes(&singing(midi), MIN_NOTE_FRAMES, MAX_NOTE_GAP)
        .iter()
        .map(|n| (n.start_frame - 10, n.end_frame - 10, n.semitone))
        .collect()
}

/// A note held three seconds with ±40 to ±150 cents read as a dozen bars, or
/// as none, each swing leaving the band round its semitone. The slowest, which
/// can go from semitone to semitone as a trill does, were cut again later.
#[test]
fn a_held_note_is_one_bar_whatever_its_vibrato() {
    for extent in [0.4, 0.6, 0.8, 1.0, 1.25, 1.5] {
        for hz in [3.6, 4.0, 5.5, 7.0, 8.0] {
            for off in [-0.4, 0.0, 0.2, 0.4] {
                let sung = with_vibrato(&[60.0 + off; 281], extent, hz);
                let notes = segment_pitch_notes(&singing(&sung), MIN_NOTE_FRAMES, MAX_NOTE_GAP);
                let what = format!("±{extent} at {hz} Hz, {off} off: {notes:?}");
                let [note] = notes[..] else { panic!("{what}") };
                assert_eq!((note.start_frame, note.end_frame), (10, 290), "{what}");
                assert_eq!(note.semitone, 60, "{what}");
                assert!((note.median_cents - 100.0 * off).abs() < 5.0, "{what}");
            }
        }
    }
}

/// A semitone's or a whole tone's two notes in turn, seven a second and the
/// voice gliding from each to the next for most of it, were one note between
/// them, out of tune with both.
#[test]
fn a_quick_trill_has_a_bar_for_each_note() {
    for apart in [1.0, 2.0] {
        // The ends of a wider swing cut off are the rest on each note.
        let sung: Vec<f64> = with_vibrato(&[0.0; 260], 1.25, 93.75 / 26.0)
            .iter()
            .map(|swing| 60.0 + apart * (0.5 + 0.5 * swing.clamp(-1.0, 1.0)))
            .collect();
        let notes = segment_pitch_notes(&singing(&sung), MIN_NOTE_FRAMES, MAX_NOTE_GAP);
        for semitone in [60, 60 + apart as i64] {
            let of = notes.iter().filter(|n| n.semitone == semitone);
            assert_eq!(of.clone().count(), 10, "{apart} apart: {notes:?}");
            assert!(of.clone().all(PitchNote::in_tune), "{notes:?}");
        }
    }
}

/// Short notes one after another, each with the time for a swing and a half of
/// a wide vibrato, were two bars each or none.
#[test]
fn short_notes_under_a_wide_vibrato_have_a_bar_each() {
    let rest = [f64::NAN; 8];
    for extent in [0.8, 1.0, 1.5] {
        let note = with_vibrato(&[62.0; 26], extent, 5.75);
        let sung = [&note[..], &rest, &note, &rest, &note].concat();
        assert_eq!(
            bars(&sung),
            [(0, 25, 62), (34, 59, 62), (68, 93, 62)],
            "±{extent}"
        );
    }
}

/// As voices swing: a vibrato that sets in after the note does, quickens
/// from 4.5 to 6.5 Hz and swings now ±50, now ±110 cents.
#[test]
fn an_uneven_vibrato_is_one_bar() {
    let fps = SR as f64 / HOP as f64;
    let mut phase = 0.0;
    let sung: Vec<f64> = (0..300)
        .map(|i| {
            let into = f64::from(i) / 300.0;
            phase += 2.0 * PI * (4.5 + 2.0 * into) / fps;
            let extent = 0.8 + 0.3 * (17.0 * into).sin();
            60.3 + extent * (4.0 * into).min(1.0) * phase.sin()
        })
        .collect();
    assert_eq!(bars(&sung), [(0, 299, 60)]);
}

/// Each note of a tune sung with a wide vibrato has its own bar, a semitone
/// apart as a fifth, which changes where the voice does.
#[test]
fn notes_under_a_wide_vibrato_have_a_bar_each() {
    let tune = [60.0, 61.0, 63.0, 62.0, 67.0, 60.0];
    let level: Vec<f64> = tune.iter().flat_map(|&midi| [midi; 90]).collect();
    for extent in [0.5, 0.8, 1.0] {
        let bars = bars(&with_vibrato(&level, extent, 5.5));
        assert_eq!(bars.len(), tune.len(), "±{extent}: {bars:?}");
        for (i, (&(start, end, semitone), &midi)) in bars.iter().zip(&tune).enumerate() {
            assert_eq!(semitone as f64, midi, "±{extent}: {bars:?}");
            assert!(start.abs_diff(90 * i) <= 5, "±{extent}: {bars:?}");
            assert!((end + 1).abs_diff(90 * (i + 1)) <= 5, "±{extent}: {bars:?}");
        }
    }
}

/// What has more bars than one keeps them: quick notes, a trill that stays
/// on its two, a note sung again after a rest, a slow slide, a drift.
#[test]
fn what_is_more_than_one_note_stays_so() {
    let quick: Vec<f64> = [60, 62, 64, 65, 67, 65, 64, 62, 60]
        .iter()
        .flat_map(|&midi| [f64::from(midi); MIN_NOTE_FRAMES])
        .collect();
    assert_eq!(bars(&quick).len(), 9);
    let trill: Vec<f64> = (0..16).flat_map(|i| [60.0 + f64::from(i % 2); 9]).collect();
    assert_eq!(bars(&trill).len(), 16);
    let again: Vec<f64> = (0..4)
        .flat_map(|_| [&[60.0; 40][..], &[f64::NAN; MAX_NOTE_GAP + 1]].concat())
        .collect();
    let again_swung = with_vibrato(&again, 0.8, 5.5);
    let one_each = [(0, 39, 60), (44, 83, 60), (88, 127, 60), (132, 171, 60)];
    assert_eq!(bars(&again), one_each);
    assert_eq!(bars(&again_swung), one_each);
    // Three semitones in three seconds, and a sag of three quarters of one,
    // both straight and swinging.
    let slide: Vec<f64> = (0..282).map(|i| 60.0 + f64::from(i) / 94.0).collect();
    let sag: Vec<f64> = (0..282).map(|i| 60.0 - f64::from(i) / 376.0).collect();
    for (sung, count) in [(&slide, 4), (&sag, 2)] {
        assert_eq!(bars(sung).len(), count);
        let swung = bars(&with_vibrato(sung, 0.6, 5.5));
        assert_eq!(swung.len(), count, "{swung:?}");
    }
}

#[test]
fn pitch_semitone_range_brackets_the_f0_with_at_least_an_octave_span() {
    let m = steady(196.0, 6.0); // ≈ G3 ≈ MIDI 55
    let r = pitch_semitone_range(&m);
    assert!(r.lo < 55);
    assert!(r.hi > 55);
    assert!(r.hi - r.lo >= 12);
    // Nothing voiced: C3..C5.
    let silent = metrics_with(40, HOP, |_| f64::NAN);
    assert_eq!(pitch_semitone_range(&silent), DEFAULT_SEMITONE_RANGE);
    // A wide range keeps its ± 2.
    let wide = metrics_with(40, HOP, |i| if i < 20 { 110.0 } else { 880.0 });
    assert_eq!(
        pitch_semitone_range(&wide),
        SemitoneRange { lo: 43, hi: 83 }
    );
}

#[test]
fn a_dropout_up_to_the_gap_is_bridged_and_a_longer_one_splits_the_note() {
    let with_gap = |gap: usize| {
        metrics_with(40, HOP, move |i| {
            if (10..10 + gap).contains(&i) {
                f64::NAN
            } else {
                220.0
            }
        })
    };
    let bridged = segment_pitch_notes(&with_gap(3), MIN_NOTE_FRAMES, MAX_NOTE_GAP);
    assert_eq!(bridged.len(), 1);
    assert_eq!((bridged[0].start_frame, bridged[0].end_frame), (0, 39));
    let split = segment_pitch_notes(&with_gap(4), MIN_NOTE_FRAMES, MAX_NOTE_GAP);
    assert_eq!(split.len(), 2);
    assert_eq!((split[0].start_frame, split[0].end_frame), (0, 9));
    // A run shorter than the minimum is dropped.
    let short = metrics_with(20, HOP, |i| if i < 6 { 220.0 } else { f64::NAN });
    assert!(segment_pitch_notes(&short, MIN_NOTE_FRAMES, MAX_NOTE_GAP).is_empty());
}

#[test]
fn an_infinite_or_negative_f0_reads_as_unvoiced() {
    let m = metrics_with(30, HOP, |i| match i {
        3 => f64::INFINITY,
        4 => f64::NEG_INFINITY,
        5 => -100.0,
        _ => 220.0,
    });
    let notes = segment_pitch_notes(&m, MIN_NOTE_FRAMES, MAX_NOTE_GAP);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].semitone, 57);
    assert_eq!(pitch_semitone_range(&m), SemitoneRange { lo: 51, hi: 63 });
}

// ------------------------------------------------------- pitch_memo_test

/// 1.6 s notes with a ±25¢ 5.5 Hz vibrato, every fourth sung `detune_cents`
/// sharp.
fn memo_metrics(frames: usize, detune_cents: f64) -> Arc<VoiceMetrics> {
    let fps = SR as f64 / HOP as f64;
    Arc::new(metrics_with(frames, HOP, |i| {
        if i % 160 >= 150 {
            return f64::NAN;
        }
        let note = i / 160;
        let cents = (if note % 4 == 0 { detune_cents } else { 0.0 })
            + 25.0 * (2.0 * PI * 5.5 * i as f64 / fps).sin();
        220.0 * pow_f64(2.0, (note % 7) as f64 / 12.0) * pow_f64(2.0, cents / 1200.0)
    }))
}

#[test]
fn the_memoized_notes_are_the_fresh_segmentation_computed_once() {
    let m = memo_metrics(4000, 40.0);
    let notes = pitch_notes_of(&m);
    assert!(!notes.is_empty());
    assert_eq!(
        &notes[..],
        &segment_pitch_notes(&m, MIN_NOTE_FRAMES, MAX_NOTE_GAP)[..]
    );
    assert!(Arc::ptr_eq(&pitch_notes_of(&m), &notes));
}

#[test]
fn the_memoized_range_is_the_fresh_range() {
    let m = memo_metrics(4000, 40.0);
    assert_eq!(pitch_range_of(&m), pitch_semitone_range(&m));
    assert_eq!(pitch_range_of(&m), pitch_range_of(&m));
}

#[test]
fn the_memoized_flagged_notes_are_the_up_to_3_most_off_pitch_ones() {
    let m = memo_metrics(4000, 40.0);
    let notes = pitch_notes_of(&m);
    let worst = worst_notes_of(&notes);
    // The same rule, computed fresh: by |cents| descending, beyond 30¢, top 3.
    let mut by_cents: Vec<usize> = (0..notes.len()).collect();
    by_cents.sort_by(|&a, &b| {
        notes[b]
            .median_cents
            .abs()
            .total_cmp(&notes[a].median_cents.abs())
    });
    let want: BTreeSet<usize> = by_cents
        .into_iter()
        .filter(|&i| notes[i].median_cents.abs().round() > 30.0)
        .take(3)
        .collect();
    assert!(!want.is_empty(), "the detuned notes should be flagged");
    assert_eq!(*worst, want);
    assert!(Arc::ptr_eq(&worst_notes_of(&notes), &worst));
}

fn same(x: f64, y: f64) -> bool {
    x == y || (x.is_nan() && y.is_nan())
}

#[test]
fn the_memoized_vibrato_of_a_note_is_the_fresh_analysis_computed_once() {
    let m = memo_metrics(4000, 40.0);
    let notes = pitch_notes_of(&m);
    let mut present = 0;
    for n in notes.iter() {
        let v = note_vibrato_of(&m, n);
        let fresh = analyze_vibrato(
            &m,
            n.start_frame as i64,
            n.end_frame as i64,
            VibratoOptions::default(),
        );
        assert_eq!(v.present, fresh.present);
        assert!(same(v.rate_hz, fresh.rate_hz));
        assert!(same(v.extent_cents, fresh.extent_cents));
        assert!(same(v.regularity, fresh.regularity));
        assert!(same(v.jitter, fresh.jitter));
        assert!(same(v.onset_ms, fresh.onset_ms));
        assert_eq!(
            v.deviation_cents
                .iter()
                .map(|c| c.to_bits())
                .collect::<Vec<_>>(),
            fresh
                .deviation_cents
                .iter()
                .map(|c| c.to_bits())
                .collect::<Vec<_>>()
        );
        assert!(Arc::ptr_eq(&note_vibrato_of(&m, n), &v));
        if v.present {
            present += 1;
        }
    }
    assert!(present > 0, "the notes carry a vibrato");
}

#[test]
fn memos_never_leak_between_takes() {
    let a = memo_metrics(4000, 0.0);
    let b = memo_metrics(3000, 45.0);
    let notes_a = pitch_notes_of(&a);
    let notes_b = pitch_notes_of(&b);
    assert!(!Arc::ptr_eq(&notes_a, &notes_b));
    assert_eq!(
        &notes_a[..],
        &segment_pitch_notes(&a, MIN_NOTE_FRAMES, MAX_NOTE_GAP)[..]
    );
    assert_eq!(
        &notes_b[..],
        &segment_pitch_notes(&b, MIN_NOTE_FRAMES, MAX_NOTE_GAP)[..]
    );
    assert!(worst_notes_of(&notes_a).is_empty());
    assert!(!worst_notes_of(&notes_b).is_empty());
    assert_eq!(pitch_range_of(&b), pitch_semitone_range(&b));
}

#[test]
fn a_memo_entry_goes_with_its_take() {
    let gone = memo_metrics(500, 40.0);
    let _ = pitch_notes_of(&gone);
    let weak = Arc::downgrade(&gone);
    drop(gone);
    // The next lookup sweeps the dead entry (the weak key here keeps its
    // address from being reused meanwhile).
    let _ = pitch_notes_of(&memo_metrics(200, 0.0));
    let table = NOTES_MEMO.lock().unwrap_or_else(|e| e.into_inner());
    assert!(!table
        .iter()
        .any(|(k, _)| std::ptr::addr_eq(k.as_ptr(), weak.as_ptr())));
}

// ------------------------------------------------- lane_painter_window_test

/// `frames` of synthetic analysis: a note every ~0.5 s with vibrato, mostly
/// voiced.
fn window_metrics(frames: usize) -> Arc<VoiceMetrics> {
    Arc::new(metrics_with(frames, HOP, |i| {
        if i % 47 < 33 {
            220.0 * pow_f64(2.0, ((i / 47) % 12) as f64 / 12.0) * (1.0 + 0.01 * (i as f64).sin())
        } else {
            f64::NAN
        }
    }))
}

/// The lane as `_WholeTakePitch` painted it before windowing: every note and
/// every contour frame of the take, as a frozen reference.
fn whole_take_plan(p: &PitchLanePainter, size: Size) -> PitchLanePlan {
    let Some(a) = p.axes(size) else {
        return PitchLanePlan::default();
    };
    let block_h = TARGET_NOTE_HEIGHT;
    let mut notes = Vec::new();
    for (i, n) in p.notes.iter().enumerate() {
        let x0 = a.x_of_frame(n.start_frame);
        let x1 = a.x_of_frame(n.end_frame).max(x0 + 2.0);
        let yc = a.y_of(n.semitone as f64);
        notes.push(PitchOp::Block {
            index: i,
            left: x0,
            top: yc - block_h / 2.0,
            right: x1,
            bottom: yc + block_h / 2.0,
            fill: TARGET_NOTE,
        });
    }
    let mut contour = Vec::new();
    for n in p.notes.iter() {
        let mut prev = None;
        for fr in n.start_frame..=n.end_frame {
            let Some(hz) = voiced_hz(p.metrics.f0[fr]) else {
                prev = None;
                continue;
            };
            let q = (a.x_of_frame(fr), a.y_of(hz_to_midi(hz)));
            if let Some(from) = prev {
                contour.push(PitchOp::Contour {
                    from,
                    to: q,
                    in_tune: n.in_tune(),
                });
            }
            prev = Some(q);
        }
    }
    PitchLanePlan {
        grid: p.grid_ops(size),
        notes,
        contour,
        labels: p.labels(&a).iter().flat_map(|l| p.ops_of(l)).collect(),
    }
}

/// Draws a fixed list of ops, as one of the painter's layers does.
struct OpsCanvas(Vec<PitchOp>);

impl canvas::Program<()> for OpsCanvas {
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
        draw_ops(&mut frame, bounds.size(), &self.0);
        vec![frame.into_geometry()]
    }
}

fn plan_view(plan: PitchLanePlan) -> Element<'static, ()> {
    let layer = |ops| {
        Element::from(
            canvas_widget(OpsCanvas(ops))
                .width(Length::Fill)
                .height(Length::Fill),
        )
    };
    stack![
        layer(plan.grid),
        layer(plan.notes),
        layer(plan.contour),
        layer(plan.labels)
    ]
    .into()
}

/// A rendered frame: its physical size and RGBA bytes.
struct Raster {
    width: usize,
    rgba: Vec<u8>,
}

/// Renders `element` in a `size` window through `iced_test`'s headless
/// renderer and reads the pixels back, with the app's faces loaded first,
/// as the app loads them before it draws. The font system is every test's:
/// without them, the cents labels were set in whatever it held, so another
/// test installing Inter between a comparison's two renders changed the
/// labels of the second, and the comparison failed under a full parallel
/// run only.
fn raster(element: Element<'_, ()>, size: Size) -> Raster {
    crate::ui::core::theme::font::install();
    let dir = tempfile::tempdir().expect("temp dir");
    let mut ui = iced_test::Simulator::with_size(Settings::default(), size, element);
    let snapshot = ui.snapshot(&app_theme()).expect("snapshot");
    // A first match writes the image (named after the renderer).
    assert!(snapshot
        .matches_image(dir.path().join("frame.png"))
        .expect("write"));
    let file = std::fs::read_dir(dir.path())
        .expect("list")
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "png"))
        .expect("png written");
    decode(&file)
}

fn decode(path: &FsPath) -> Raster {
    let decoder = png::Decoder::new(BufReader::new(std::fs::File::open(path).expect("open")));
    let mut reader = decoder.read_info().expect("png header");
    let mut rgba = vec![0; reader.output_buffer_size().expect("size")];
    let info = reader.next_frame(&mut rgba).expect("png frame");
    rgba.truncate(info.buffer_size());
    Raster {
        width: info.width as usize,
        rgba,
    }
}

const LANE: Size = Size {
    width: 300.0,
    height: 96.0,
};

/// Windows across the take: the whole of it, deep zoom (a 1-second window),
/// deeper still (a quarter second, whose 8 px margin is narrower than the
/// half window each frame is drawn past its start, so the frame window must
/// bracket frames by their CENTRES), either end, a window cutting a note, a
/// take placed later on the timeline, and a window past the take's end:
/// `(dur_ms, view_start_ms, start_ms)`.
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

/// One minute at 48 kHz / 512, its notes, and every fifth note flagged (the
/// flagged notes carry a cents label right of their start). A 5-second
/// window in the middle of the minute by default.
fn window_painter(dur_ms: i64, view_start_ms: i64, start_ms: i64) -> PitchLanePainter {
    let m = window_metrics(5625);
    let notes: Arc<[PitchNote]> = segment_pitch_notes(&m, MIN_NOTE_FRAMES, MAX_NOTE_GAP).into();
    let range = pitch_semitone_range(&m);
    let worst = (0..notes.len()).step_by(5).collect();
    PitchLanePainter {
        metrics: m,
        notes,
        worst: Arc::new(worst),
        timeline_duration_ms: dur_ms,
        start_ms,
        view_start_ms,
        lo_semi: range.lo,
        hi_semi: range.hi,
    }
}

#[test]
fn the_windowed_pitch_lane_keeps_exactly_the_whole_take_ops_that_reach_the_box() {
    for (dur, view, start) in WINDOWS {
        let p = window_painter(dur, view, start);
        let got = p.plan(LANE);
        let want = whole_take_plan(&p, LANE);
        // Every op drawn is one the whole-take walk drew, in the same order.
        // (The whole minute has eleven frames to a step across, and draws the
        // line between the lowest and the highest of them.)
        let whole = dur == WINDOWS[0].0;
        assert!(!whole || got.contour.len() * 2 < want.contour.len());
        for (got, want) in [
            (&got.notes, &want.notes),
            (&got.contour, &want.contour),
            (&got.labels, &want.labels),
        ] {
            let mut rest = want.iter();
            for op in got {
                assert!(
                    (whole && matches!(op, PitchOp::Contour { .. })) || rest.any(|w| w == op),
                    "{op:?} not in the whole-take walk ({dur}, {view}, {start})"
                );
            }
        }
        assert!(got.contour.len() <= want.contour.len());
    }
}

/// A painter of `m` with all its notes flagged, `ms` of it across the lane,
/// from `lo` to `hi`.
fn all_flagged(m: VoiceMetrics, ms: i64, lo: i64, hi: i64) -> PitchLanePainter {
    let notes: Arc<[PitchNote]> = segment_pitch_notes(&m, MIN_NOTE_FRAMES, MAX_NOTE_GAP).into();
    PitchLanePainter {
        worst: Arc::new((0..notes.len()).collect()),
        metrics: Arc::new(m),
        notes,
        timeline_duration_ms: ms,
        start_ms: 0,
        view_start_ms: 0,
        lo_semi: lo,
        hi_semi: hi,
    }
}

/// How far each label's middle is above its note's bar, `None` of one that
/// stands on a plate; the others are clear of the sung line, the bars, the
/// edges and one another.
fn labels_above_their_bars(p: &PitchLanePainter) -> Vec<Option<f64>> {
    let a = p.axes(LANE).expect("a timeline");
    let labels = p.labels(&a);
    let plan = p.plan(LANE);
    let drawn = plan.notes.iter().chain(&plan.contour).map(|op| match op {
        PitchOp::Block {
            left,
            top,
            right,
            bottom,
            ..
        } => [*left, *top, *right, *bottom],
        PitchOp::Contour { from, to, .. } => {
            [from.0, from.1.min(to.1) - 0.8, to.0, from.1.max(to.1) + 0.8]
        }
        op => panic!("{op:?}"),
    });
    // The digits are 6.5 px tall.
    let ink = |l: &CentsLabel| [l.left, l.y - 3.3, l.right, l.y + 3.3];
    let mut things: Vec<[f64; 4]> = drawn.collect();
    things.extend(labels.iter().map(ink));
    let clear = labels.iter().filter(|l| l.is_clear);
    for (l, of) in clear.map(|l| (l, ink(l))) {
        let on = |b: &&[f64; 4]| b[0] < of[2] && of[0] < b[2] && b[1] < of[3] && of[1] < b[3];
        assert_eq!(things.iter().filter(on).count(), 1, "only itself: {l:?}");
        assert!(of[1] > 0.0 && of[3] < a.height, "{l:?}");
    }
    let above = |l: &CentsLabel| a.y_of(p.notes[l.index].semitone as f64) - l.y;
    let each = labels.iter();
    each.map(|l| l.is_clear.then(|| above(l))).collect()
}

// "+40¢" stood where a note sung 40 cents sharp is drawn, and under it.
#[test]
fn the_cents_of_a_note_are_clear_of_its_line() {
    // A lane's 12 semitones are 8 px each.
    let above = |midi: &[f64], ms: i64| {
        let p = all_flagged(singing(midi), ms, 54, 66);
        labels_above_their_bars(&p)
    };
    let held = |midi: f64| vec![midi; 200];
    for midi in [60.4, 59.6, 60.49] {
        for (sung, ms) in [
            (held(midi), 2_500),
            (held(midi), 250),
            (with_vibrato(&held(midi), 0.56, 5.0), 2_500),
            // Short: narrower than its label.
            (vec![midi; 12], 4_000),
        ] {
            let up = above(&sung, ms);
            let [Some(up)] = up[..] else {
                panic!("{midi}: {up:?}")
            };
            assert!((8.0..20.0).contains(&up), "just above: {midi} {up}");
        }
    }
    // Slid into from below, it is as near.
    let slid: Vec<f64> = (0..200)
        .map(|i| 60.4 - 2.0 * (-f64::from(i) / 6.0).exp())
        .collect();
    let up = above(&slid, 2_500);
    assert!(up.iter().all(Option::is_some), "{up:?}");
}

#[test]
fn the_cents_of_a_note_keep_to_the_lane_and_off_the_next_notes() {
    // At the top and at the bottom of the view.
    for (lo, hi, above) in [(48, 60, false), (60, 72, true)] {
        let p = all_flagged(singing(&[60.0; 200]), 2_500, lo, hi);
        let up = labels_above_their_bars(&p);
        let [Some(up)] = up[..] else { panic!("{up:?}") };
        assert_eq!(up > 0.0, above, "{up}");
    }
    // Of a C at the left edge, where the grid's own "C4" is.
    let p = all_flagged(singing(&[60.4; 200]), 2_500, 54, 66);
    let grid = |p: &PitchLanePainter| {
        let ops = p.grid_ops(LANE).into_iter();
        ops.filter(|op| matches!(op, PitchOp::Label { .. })).count()
    };
    assert_eq!(grid(&p), 0);
    let later = PitchLanePainter {
        start_ms: 500,
        ..p.clone()
    };
    assert_eq!(grid(&later), 1);
    // A short one with the next one just above it: where it was put, that
    // one is.
    let next_to = [vec![60.4; 14], vec![61.4; 200]].concat();
    let p = all_flagged(singing(&next_to), 6_000, 54, 66);
    assert_eq!(p.notes.len(), 2);
    let up = labels_above_their_bars(&p);
    assert!(up.iter().all(Option::is_some), "{up:?}");
    // One where the line is all over the view: on a plate, by its bar.
    let all_over = with_vibrato(&[60.4; 400], 5.5, 5.0);
    let mut p = all_flagged(singing(&all_over), 20_000, 54, 66);
    p.notes = [PitchNote {
        start_frame: 10,
        end_frame: 409,
        semitone: 60,
        median_cents: 40.0,
    }]
    .into();
    p.worst = Arc::new(BTreeSet::from([0]));
    assert_eq!(labels_above_their_bars(&p), [None]);
    let [PitchOp::Block { top, bottom, .. }, PitchOp::Label { y, .. }] = p.label_ops(LANE)[..]
    else {
        panic!("a plate and the label on it");
    };
    assert!(top < y - 3.3 && y + 3.3 < bottom);
    // It is drawn over the line.
    let plan = p.plan(LANE);
    assert_eq!(plan.ops().last(), plan.labels.last());
}

#[test]
fn a_label_stays_where_it_is_as_the_lane_is_scrolled() {
    let at = |view_start_ms: i64| {
        let p = window_painter(2_000, view_start_ms, 0);
        let a = p.axes(LANE).expect("a timeline");
        p.labels(&a)
    };
    let (here, there) = (at(30_000), at(30_500));
    assert!(here.len() > 20);
    for (here, there) in here.iter().zip(&there) {
        assert!((here.left - there.left - 75.0).abs() < 1e-6);
        assert!((here.y - there.y).abs() < 1e-6 && here.is_clear == there.is_clear);
    }
    labels_above_their_bars(&window_painter(2_000, 30_000, 0));
}

// An hour of quick notes on one screen drew each of its bars, by the ten
// thousand, one over the other.
#[test]
fn bars_with_no_gap_to_be_seen_between_them_are_one() {
    // A note every 100 ms, on one semitone and the next.
    let notes: Vec<PitchNote> = (0..600)
        .map(|i| PitchNote {
            start_frame: i * 9,
            end_frame: i * 9 + 7,
            semitone: 60 + (i % 2) as i64,
            median_cents: 0.0,
        })
        .collect();
    let painter = PitchLanePainter {
        notes: notes.clone().into(),
        worst: Arc::default(),
        lo_semi: 55,
        hi_semi: 65,
        ..window_painter(60_000, 0, 0)
    };
    let bars = |painter: &PitchLanePainter| -> Vec<(f64, f64, f64)> {
        let ops = painter.note_ops(LANE).into_iter();
        ops.map(|op| match op {
            PitchOp::Block {
                left, right, top, ..
            } => (left, right, top),
            op => panic!("a bar, not {op:?}"),
        })
        .collect()
    };
    let axes = painter.axes(LANE).expect("a timeline");
    let whole = bars(&painter);
    assert_eq!(whole.len(), 2, "{whole:?}");
    for (bar, (first, last)) in whole.iter().zip([(0, 598), (1, 599)]) {
        assert_eq!(bar.0, axes.x_of_frame(notes[first].start_frame));
        assert!((bar.1 - axes.x_of_frame(notes[last].end_frame)).abs() <= 2.0);
    }
    // Two seconds of them have gaps between.
    let zoomed = bars(&PitchLanePainter {
        timeline_duration_ms: 2_000,
        ..painter
    });
    assert!((20..=23).contains(&zoomed.len()), "{}", zoomed.len());
}

#[test]
fn the_windowed_pitch_lane_draws_exactly_the_whole_take_pixels() {
    for (dur, view, start) in WINDOWS {
        let p = window_painter(dur, view, start);
        let want = raster(plan_view(whole_take_plan(&p, LANE)), LANE);
        let got = raster(p.view(), LANE);
        // The whole minute has eleven frames to a step across.
        let thinned = dur == WINDOWS[0].0;
        assert_alike(&got.rgba, &want.rgba, thinned, (dur, view, start));
    }
}

#[test]
fn a_zoomed_pitch_lane_paints_nothing_outside_its_box() {
    let inset = 100.0;
    let p = window_painter(5000, 25000, 0);
    let view: Element<'static, ()> = row![
        Space::new().width(inset),
        container(p.view()).width(LANE.width).height(LANE.height),
        Space::new().width(inset),
    ]
    .into();
    let r = raster(view, Size::new(LANE.width + 2.0 * inset, LANE.height));
    let background = Studio::BACKGROUND.into_rgba8();
    // The snapshot is at twice the logical size.
    let scale = r.width as f32 / (LANE.width + 2.0 * inset);
    let (lo, hi) = (
        (inset * scale) as usize,
        ((inset + LANE.width) * scale) as usize,
    );
    let (mut inside, mut outside) = (0, 0);
    for (i, px) in r.rgba.as_chunks::<4>().0.iter().enumerate() {
        if *px == background {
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

#[test]
fn lane_visible_frames_brackets_the_viewport_by_frame_centres() {
    let m = window_metrics(5625);
    // No frames, or no axis.
    let none = metrics_with(0, HOP, |_| 0.0);
    assert!(lane_visible_frames(&none, 0, 0, 1000, 300.0, LANE_MARGIN_PX).is_empty());
    assert_eq!(
        lane_visible_frames(m.as_ref(), 0, 0, 0, 300.0, LANE_MARGIN_PX),
        FrameWindow {
            first: 0,
            last: 5624
        }
    );
    assert_eq!(
        lane_visible_frames(m.as_ref(), 0, 0, 1000, 0.0, LANE_MARGIN_PX),
        FrameWindow {
            first: 0,
            last: 5624
        }
    );
    // A 1 s window at 30 s: the frames centred in it, plus the margin and
    // one frame each side.
    let w = lane_visible_frames(m.as_ref(), 0, 30000, 1000, 300.0, LANE_MARGIN_PX);
    let margin_s = LANE_MARGIN_PX * 1000.0 / 300.0 / 1000.0;
    assert_eq!(
        w.first,
        m.frame_position(30.0 - margin_s).floor() as i64 - 1
    );
    assert_eq!(w.last, m.frame_position(31.0 + margin_s).ceil() as i64 + 1);
    assert!(m.time_of_frame(w.first + 1) < 30.0);
    assert!(m.time_of_frame(w.last - 1) > 31.0);
    // Past the end: empty.
    assert!(lane_visible_frames(m.as_ref(), 0, 999_999, 1000, 300.0, LANE_MARGIN_PX).is_empty());
}

// ----------------------------------------------- analysis_frame_timing_test

/// The production framing: frame f analyses the 2048-sample window starting
/// at f·512, so it sits at the window's CENTRE.
fn centre_seconds(f: i64) -> f64 {
    (f * HOP + FFT / 2) as f64 / SR as f64
}

const HOP_MS: f64 = HOP as f64 / SR as f64 * 1000.0;

#[test]
fn the_pitch_lane_starts_the_note_block_and_contour_at_500_ms() {
    // A 1.2 s take, silent then a steady 220 Hz tone from exactly 500 ms: the
    // analysis voices the frames whose window centre is past the onset.
    let frames = ((1200 * SR / 1000 - FFT) / HOP + 1) as usize;
    let m = Arc::new(metrics_with(frames, HOP, |f| {
        if centre_seconds(f as i64) >= 0.5 {
            220.0
        } else {
            f64::NAN
        }
    }));
    let notes: Arc<[PitchNote]> = segment_pitch_notes(&m, MIN_NOTE_FRAMES, MAX_NOTE_GAP).into();
    assert_eq!(notes.len(), 1);
    // 1 px per ms: x reads directly as a time.
    let p = PitchLanePainter {
        metrics: Arc::clone(&m),
        notes: Arc::clone(&notes),
        worst: Arc::new(BTreeSet::new()),
        timeline_duration_ms: 1200,
        start_ms: 0,
        view_start_ms: 0,
        lo_semi: 50,
        hi_semi: 62,
    };
    let plan = p.plan(Size::new(1200.0, 96.0));
    let Some(PitchOp::Block { left, .. }) = plan.notes.first() else {
        panic!("a block")
    };
    assert!((left - 500.0).abs() <= HOP_MS, "{left}");
    assert!((left - m.time_of_frame(notes[0].start_frame as i64) * 1000.0).abs() < 1e-6);
    // The contour's first segment begins on the same frame, and its last ends
    // on the last voiced frame's centre — not half a window early.
    let PitchOp::Contour { from, .. } = plan.contour.first().expect("contour") else {
        panic!("a segment")
    };
    assert!((from.0 - 500.0).abs() <= HOP_MS);
    let PitchOp::Contour { to, .. } = plan.contour.last().expect("contour") else {
        panic!("a segment")
    };
    assert!((to.0 - m.time_of_frame(notes[0].end_frame as i64) * 1000.0).abs() < 1e-6);
}

/// Frames 0..19 sing A3, frames 20..39 sing C4: a playhead two hops early or
/// late reads the wrong side.
fn step_metrics() -> Arc<VoiceMetrics> {
    Arc::new(metrics_with(
        40,
        HOP,
        |f| if f < 20 { 220.0 } else { 261.6256 },
    ))
}

#[test]
fn the_pitch_lane_names_the_note_the_frame_under_it_sings() {
    let step = step_metrics();
    let notes = pitch_notes_of(&step);
    // The last A3 frame's centre (224 ms): a start-anchored mapping reads two
    // hops ahead, into the C4 frames.
    let at_last_a3 = (centre_seconds(19) * 1000.0).round() as i64;
    assert_eq!(
        playhead_note_text(&step, &notes, 0, at_last_a3),
        "A3 0¢ median"
    );
    // Inside the LAST frame's cell, past its centre, is still over the take.
    let in_last_cell = (step.cell_end(39) * 1000.0).floor() as i64;
    assert_eq!(
        playhead_note_text(&step, &notes, 0, in_last_cell),
        "C4 0¢ median"
    );
    // Off the take either side: no note (frame_at_time would clamp).
    assert_eq!(playhead_note_text(&step, &notes, 0, 1000), "—");
    assert_eq!(playhead_note_text(&step, &notes, 300, 100), "—");
    // Placed later on the timeline, the take reads from its start.
    assert_eq!(
        playhead_note_text(&step, &notes, 5000, 5000 + at_last_a3),
        "A3 0¢ median"
    );

    // And the lane shows it.
    let lane = |position_ms| {
        Element::<()>::from(pitch_lane(
            &track(0, 500),
            500,
            position_ms,
            180.0,
            false,
            Some(Arc::clone(&step)),
        ))
    };
    let mut ui = iced_test::simulator(lane(at_last_a3));
    assert!(ui.find("A3 0¢ median").is_ok());
    assert!(ui.find("Pitch").is_ok());
    let mut ui = iced_test::simulator(lane(in_last_cell));
    assert!(ui.find("C4 0¢ median").is_ok());
}

/// The note under the playhead sits beside its label in a track's lane and
/// under it in the Pitch tab's narrower column: inside the column either
/// way, at its whole width (it ran on past the column into the well). The
/// column's label took two lines, a dash between them beside it.
#[test]
fn the_note_at_the_playhead_stays_inside_the_header_column() {
    let step = step_metrics();
    let at = (centre_seconds(19) * 1000.0).round() as i64;
    let bounds = |at: i64, reads: &str, header_width: f32, height: f32| {
        let mut ui = iced_test::simulator(Element::<()>::from(
            pitch_lane(
                &track(0, 500),
                500,
                at,
                header_width,
                false,
                Some(Arc::clone(&step)),
            )
            .height(height),
        ));
        let label = ui.find(AT_PLAYHEAD).expect("the label").bounds();
        let value = ui.find(reads).expect("the note").bounds();
        (label, value)
    };
    // A track's lane: beside the label, within the lane's height (its
    // bottom padding 10) and the column (its right padding 10 and line 1).
    let a3 = "A3 0¢ median";
    let (label, beside) = bounds(at, a3, TRACK_HEADER_W, PITCH_LANE_HEIGHT);
    assert_eq!(beside.y, label.y);
    assert!(
        beside.x + beside.width <= TRACK_HEADER_W - 11.0,
        "{beside:?}"
    );
    assert!(
        beside.y + beside.height <= PITCH_LANE_HEIGHT - 10.0,
        "{beside:?}"
    );
    // As would the widest there is.
    let widest = studio_text::line(
        "A♯3 −50¢ median",
        type_scale::LABEL,
        iced::Pixels(type_scale::LINE).into(),
        font::REGULAR,
        true,
    );
    assert!(
        beside.x + widest.1.width <= TRACK_HEADER_W - 11.0,
        "{widest:?}"
    );
    // The Pitch tab's 132 px column (`pitch_tab`): under the label, which
    // takes one line, whatever it reads.
    let (label, dash) = bounds(2_000, "—", 132.0, 400.0);
    assert_eq!((dash.x, dash.y), (label.x, label.y + type_scale::LINE));
    let (label, under) = bounds(at, a3, 132.0, 400.0);
    assert_eq!((under.x, under.y), (label.x, label.y + type_scale::LINE));
    assert_eq!(under.width, beside.width);
    assert!(under.x + under.width <= 132.0 - 11.0, "{under:?}");
    assert!(label.x + label.width <= 132.0 - 11.0, "{label:?}");
}

// ------------------------------------------------------ analysis_lanes_test

/// Renders the lane (drawing every layer) and returns what it shows.
fn render_lane(lane: PitchLane) {
    let mut ui = iced_test::Simulator::with_size(
        Settings::default(),
        Size::new(1440.0, 96.0),
        Element::<()>::from(lane),
    );
    ui.snapshot(&app_theme()).expect("the lane renders");
}

/// A one-second take at 220 Hz with breaths, as the analysis reads a sine.
fn normal_take() -> Arc<VoiceMetrics> {
    Arc::new(metrics_with(90, HOP, |i| {
        if i % 30 < 26 {
            220.0
        } else {
            f64::NAN
        }
    }))
}

#[test]
fn the_lane_renders_every_kind_of_analysis() {
    let takes = [
        ("normal", normal_take()),
        // Silence: nothing voiced.
        ("silent", Arc::new(metrics_with(90, HOP, |_| f64::NAN))),
        // Non-finite values in the F0 curve.
        (
            "non-finite",
            Arc::new(metrics_with(90, HOP, |i| match i % 10 {
                1 => f64::NAN,
                2 => f64::INFINITY,
                3 => f64::NEG_INFINITY,
                _ => 220.0,
            })),
        ),
        // A take stopped after one buffer: one frame, or none.
        ("one frame", Arc::new(metrics_with(1, HOP, |_| 220.0))),
        ("no frames", Arc::new(metrics_with(0, HOP, |_| 220.0))),
    ];
    for (_, m) in takes {
        render_lane(pitch_lane(
            &track(0, 1000),
            20000,
            250,
            180.0,
            false,
            Some(m),
        ));
    }
}

#[test]
fn no_analysis_yet_shows_the_hints() {
    let lane = pitch_lane(&track(0, 1000), 20000, 250, 180.0, true, None);
    let mut ui = iced_test::simulator(Element::<()>::from(lane.clone()));
    assert!(ui.find("Analyzing pitch…").is_ok());
    assert!(ui.find("Pitch").is_ok());
    render_lane(lane);
    // Loading hides even metrics already in hand.
    let mut ui = iced_test::simulator(Element::<()>::from(pitch_lane(
        &track(0, 1000),
        20000,
        250,
        180.0,
        true,
        Some(normal_take()),
    )));
    assert!(ui.find("Analyzing pitch…").is_ok());
    let mut ui = iced_test::simulator(Element::<()>::from(pitch_lane(
        &track(0, 1000),
        20000,
        250,
        180.0,
        false,
        None,
    )));
    assert!(ui
        .find("Pitch is available for recorded WAV takes.")
        .is_ok());
    assert!(ui.find("—").is_err(), "no readout without metrics");
}

#[test]
fn degenerate_spans_render() {
    let m = normal_take();
    let lane = |start_ms, duration_ms, timeline_ms, view_start_ms, position_ms| {
        pitch_lane(
            &track(start_ms, duration_ms),
            timeline_ms,
            position_ms,
            180.0,
            false,
            Some(Arc::clone(&m)),
        )
        .view_start_ms(view_start_ms)
    };
    // A zero-length timeline is not divided by.
    render_lane(lane(0, 1000, 0, 0, 250));
    // A zero-length TAKE.
    render_lane(lane(0, 0, 20000, 0, 250));
    // A viewport scrolled past the end.
    render_lane(lane(0, 1000, 20000, 999_999, 250));
    // A take starting beyond the timeline.
    render_lane(lane(999_999, 1000, 20000, 0, 250));
    // The playhead far outside the take (a day in).
    render_lane(lane(0, 1000, 20000, 0, 86_400_000));
    // Take-local (the Pitch dock tab), and a taller lane.
    render_lane(
        lane(4000, 1000, 1000, 0, 4250)
            .take_local(true)
            .height(300.0),
    );
}

#[test]
fn the_header_scores_the_take() {
    let m = normal_take();
    let notes = pitch_notes_of(&m);
    assert_eq!(pitch_in_tune_percent(&notes), 100.0);
    assert!(pitch_in_tune_percent(&[]).is_nan());
    let off = PitchNote {
        start_frame: 0,
        end_frame: 9,
        semitone: 57,
        median_cents: 40.0,
    };
    let on = PitchNote {
        start_frame: 10,
        end_frame: 39,
        semitone: 57,
        median_cents: -25.0,
    };
    assert_eq!(pitch_in_tune_percent(&[off, on]), 75.0);
    assert_eq!(worst_notes(&[off, on]), BTreeSet::from([0]));
}
