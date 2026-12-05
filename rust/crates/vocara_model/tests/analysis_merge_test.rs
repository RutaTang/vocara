//! Port of `client/test/analysis_merge_test.dart`. Dart's `identical` on a
//! merge result is [`Arc::ptr_eq`].

use std::sync::Arc;

use vocara_model::models::spectrogram::{
    merge_spectrograms, AnalysisFraming, Spectrogram, SpectrogramPart, MAX_MERGED_LANE_FRAMES,
};
use vocara_model::models::voice_metrics::{
    merge_voice_metrics, note_changes, steady_average, steady_frames, steady_frames_between,
    timbre_edge_frames, SteadyStream, VoiceMetrics, VoiceMetricsPart,
};

// Test framing: hop=100 @ 1 kHz → one frame per 100 ms, so an offset of
// N·100 ms lands exactly at frame N and the placement math stays readable.
const HOP: i64 = 100;
const SR: i64 = 1000;

struct M {
    ring: Vec<f32>,
    active: Vec<u8>,
    hop: i64,
    fft_size: i64,
    sample_rate: i64,
    clipped_fraction: f64,
    snr_db: f64,
    f0: Option<Vec<f32>>,
}

fn m(ring: &[f32], active: &[u8]) -> M {
    M {
        ring: ring.to_vec(),
        active: active.to_vec(),
        hop: HOP,
        fft_size: 2048,
        sample_rate: SR,
        clipped_fraction: 0.0,
        snr_db: f64::NAN,
        f0: None,
    }
}

/// [`m`] with a window one hop long: the timbre averages leave out one
/// frame at each end of a run of voiced frames (`timbre_edge_frames`), which
/// keeps the runs these tests average short.
fn hop_window(ring: &[f32], active: &[u8]) -> M {
    M {
        fft_size: HOP,
        ..m(ring, active)
    }
}

impl M {
    fn build(self) -> Arc<VoiceMetrics> {
        let n = self.ring.len();
        let flat = |v: f32| vec![v; n];
        Arc::new(VoiceMetrics {
            frames: n,
            hop: self.hop,
            fft_size: self.fft_size,
            sample_rate: self.sample_rate,
            ring: self.ring,
            tilt: flat(0.0),
            cpp: flat(0.0),
            loudness: flat(0.0),
            // Voiced by default (finite F0) so the timbre averages count these frames;
            // pass an explicit f0 with NaNs to model unvoiced (breath/consonant) frames.
            f0: self.f0.unwrap_or_else(|| flat(200.0)),
            f1: flat(f32::NAN),
            f2: flat(f32::NAN),
            f3: flat(f32::NAN),
            h1h2: flat(f32::NAN),
            steady: None,
            active: self.active,
            h1h2_avg: f64::NAN,
            ring_avg: 0.0,
            tilt_avg: 0.0,
            cpp_avg: 0.0,
            peak_dbfs: f64::NAN,
            clipped_fraction: self.clipped_fraction,
            snr_db: self.snr_db,
        })
    }
}

fn spec(db: &[f32], frames: usize, min_db: f64, max_db: f64, bins: usize) -> Arc<Spectrogram> {
    Arc::new(Spectrogram {
        frames,
        bins,
        max_hz: 5000.0,
        sample_rate: SR,
        fft_size: 2048,
        hop: HOP,
        db: db.to_vec(),
        min_db,
        max_db,
    })
}

/// A clip's metrics positioned at [offset_ms] after the lane's span start.
fn m_at(offset_ms: i64, metrics: &Arc<VoiceMetrics>) -> VoiceMetricsPart {
    VoiceMetricsPart {
        offset_ms,
        metrics: Arc::clone(metrics),
    }
}

/// A clip's spectrogram positioned at [offset_ms] after the lane's span start.
fn s_at(offset_ms: i64, spectrogram: &Arc<Spectrogram>) -> SpectrogramPart {
    SpectrogramPart {
        offset_ms,
        spectrogram: Arc::clone(spectrogram),
    }
}

fn all_nan(v: &[f32]) -> bool {
    v.iter().all(|x| x.is_nan())
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-9
}

// --- mergeVoiceMetrics ---

#[test]
fn returns_none_for_empty_and_a_lone_origin_part_unchanged() {
    assert!(merge_voice_metrics(&[]).is_none());
    let one = m(&[1.0, 2.0], &[1, 1]).build();
    // Single-clip lane: the very same object as the input.
    assert!(Arc::ptr_eq(
        &merge_voice_metrics(&[m_at(0, &one)]).unwrap(),
        &one
    ));
}

#[test]
fn a_lone_part_off_the_lane_origin_is_padded_with_a_leading_gap() {
    // The earliest clip's analysis failed, so the only surviving part starts
    // 300 ms into the lane — it must NOT slide back to the origin.
    let one = m(&[7.0, 8.0], &[1, 1]).build();
    let r = merge_voice_metrics(&[m_at(300, &one)]).unwrap();
    assert_eq!(r.frames, 5);
    assert!(all_nan(&r.ring[..3]));
    assert!(all_nan(&r.f0[..3]));
    assert!(r.active[..3].iter().all(|a| *a == 0));
    assert_eq!(r.ring[3..], [7.0, 8.0]);
}

#[test]
fn back_to_back_clips_concatenate_and_recompute_the_averages() {
    let a = hop_window(&[1.0, 2.0, 3.0], &[1, 1, 1]).build();
    let b = hop_window(&[4.0, 5.0, 6.0], &[1, 1, 0]).build();
    // b starts exactly where a ends (3 frames = 300 ms).
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(300, &b)]).unwrap();
    assert_eq!(r.frames, 6);
    assert_eq!(r.ring, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert_eq!(r.active, [1, 1, 1, 1, 1, 0]);
    // ring_avg over each clip's steady frames, decided within its own file:
    // a's run is frames 0–2 (frame 1 steady), b's is 3–4, no longer than its
    // two ends. Counted as one run across the clips' seam, a's last frame and
    // b's first were steady (an average of 3), though each reads past the
    // end of its own file.
    assert!(close(r.ring_avg, 2.0));
}

#[test]
fn the_frames_at_a_seam_within_a_window_of_either_files_end_are_not_steady() {
    // Two abutting voiced clips at a window of four hops (edge 4): each
    // clip's last four frames read past the end of its file, and its first
    // four before the start; both stayed in the curves and averages, as the
    // lane's voicing ran on across the seam.
    let edge = timbre_edge_frames(HOP, 4 * HOP);
    assert_eq!(edge, 4);
    let clip = |ring: f32| {
        M {
            fft_size: 4 * HOP,
            ..m(&[ring; 20], &[1; 20])
        }
        .build()
    };
    let (a, b) = (clip(1.0), clip(3.0));
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(2000, &b)]).unwrap();
    assert_eq!(r.frames, 40);
    let steady = r.steady_frames();
    let want: Vec<bool> = (0..40)
        .map(|fr| (4..16).contains(&fr) || (24..36).contains(&fr))
        .collect();
    assert_eq!(steady, want);
    assert!((0..r.frames).all(|fr| steady[fr] == r.is_steady(fr)));
    // The averages run over the same frames: 12 of each clip's.
    assert!(close(r.ring_avg, 2.0));
    assert_eq!(r.timbre_averages().0, r.ring_avg);
}

#[test]
fn a_gap_between_clips_becomes_nan_inactive_frames() {
    let a = hop_window(&[1.0, 2.0, 3.0], &[1, 1, 1]).build();
    let b = hop_window(&[5.0, 6.0, 7.0], &[1, 1, 1]).build();
    // a covers frames 0–2; b starts at 500 ms → frames 5–7; 3–4 are the gap.
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(500, &b)]).unwrap();
    assert_eq!(r.frames, 8);
    assert_eq!(r.ring[..3], [1.0, 2.0, 3.0]);
    for fr in 3..5 {
        assert!(r.ring[fr].is_nan());
        assert!(r.f0[fr].is_nan());
        assert!(r.loudness[fr].is_nan());
        assert_eq!(r.active[fr], 0);
    }
    assert_eq!(r.ring[5..], [5.0, 6.0, 7.0]);
    // The gap frames are unvoiced, so they don't dilute the average, and
    // each clip's run loses its ends there as at a silence: frames 1 and 6.
    assert!(close(r.ring_avg, (2.0 + 6.0) / 2.0));
}

#[test]
fn overlapping_clips_the_clip_stacked_above_wins_tails_survive() {
    let a = hop_window(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], &[1; 6]).build();
    let b = hop_window(&[9.0, 9.0], &[0, 0]).build();
    // b overlaps a's frames 1–2; a's tail (frames 3–5) stays visible.
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(100, &b)]).unwrap();
    assert_eq!(r.frames, 6);
    assert_eq!(r.ring, [1.0, 9.0, 9.0, 4.0, 5.0, 6.0]);
    assert_eq!(r.active, [1, 0, 0, 1, 1, 1]);
    // Overwritten frames don't count toward the average. a's frames after
    // b keep a's own verdict: its audio went on under b, so frame 3 is
    // inside a's run (frames 0–5, steady 1–4), and frame 5 is its end.
    assert!(close(r.ring_avg, (4.0 + 5.0) / 2.0));
    assert_eq!(r.steady_frames(), [false, false, false, true, true, false]);
}

#[test]
fn the_lanes_later_clip_wins_wherever_it_starts() {
    // As playback hears it: the clip stacked above (the lane's later one) is the one
    // sounding, even where it starts before the clip it covers.
    let a = m(&[1.0, 2.0, 3.0, 4.0, 5.0], &[1, 1, 1, 1, 1]).build();
    let b = m(&[9.0, 9.0], &[0, 0]).build();
    let over = merge_voice_metrics(&[m_at(100, &b), m_at(0, &a)]).unwrap();
    assert_eq!(over.ring, [1.0, 2.0, 3.0, 4.0, 5.0]);
    assert_eq!(over.active, [1, 1, 1, 1, 1]);
    let under = merge_voice_metrics(&[m_at(0, &a), m_at(100, &b)]).unwrap();
    assert_eq!(under.ring, [1.0, 9.0, 9.0, 4.0, 5.0]);
}

#[test]
fn timbre_averages_gate_on_voiced_frames() {
    // Each clip's last frame is audible but unvoiced (NaN F0): it must NOT
    // pull ring_avg.
    let a = M {
        f0: Some(vec![200.0, 200.0, 200.0, f32::NAN]),
        ..hop_window(&[2.0, 3.0, 4.0, 99.0], &[1; 4])
    }
    .build();
    let b = M {
        f0: Some(vec![200.0, 200.0, 200.0, f32::NAN]),
        ..hop_window(&[6.0, 7.0, 8.0, 99.0], &[1; 4])
    }
    .build();
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(400, &b)]).unwrap();
    // Only the voiced frames count, less each run's ends (ring 3 and 7).
    assert!(close(r.ring_avg, 5.0));
}

#[test]
fn a_runs_edge_frames_stay_out_of_the_timbre_averages() {
    // At the production framing (a 2048-sample window, 512 apart) the frames
    // within a window of a run's end measure its boundary: a note read 2
    // frames high at its start and 4 at its end, and the take's average
    // with them.
    let edge = timbre_edge_frames(512, 2048);
    assert_eq!(edge, 4);
    let n = 30;
    let ring: Vec<f32> = (0..n)
        .map(|f| if f < 2 || f >= n - 4 { -30.0 } else { -98.0 })
        .collect();
    let mut f0 = vec![220.0; n];
    f0[0] = f32::NAN; // breath before the note: audible, no pitch
    let one = M {
        hop: 512,
        sample_rate: 48000,
        f0: Some(f0),
        ..m(&ring, &[1; 30])
    }
    .build();
    let r = merge_voice_metrics(&[m_at(0, &one), m_at(2000, &one)]).unwrap();
    assert!(close(r.ring_avg, -98.0), "{}", r.ring_avg);
    // The rule is the timbre curves' and readouts'.
    let steady = r.steady_frames();
    assert_eq!(
        steady[..12],
        [false, false, false, false, false, true, true, true, true, true, true, true]
    );
    assert!(steady[21..26].iter().all(|&s| s) && !steady[26..30].iter().any(|&s| s));
    assert!((0..r.frames).all(|fr| steady[fr] == r.is_steady(fr)));
    assert_eq!(r.timbre_averages().0, r.ring_avg);
}

#[test]
fn a_note_change_cuts_a_run_as_a_silence_does() {
    // A legato step from one note to the next inside a phrase: the frames
    // whose window holds it read both notes.
    let mut steps = [false; 12];
    steps[6] = true;
    let steady = steady_frames_between(&[true; 12], &steps, 2);
    let want: Vec<bool> = (0..12)
        .map(|fr| (2..4).contains(&fr) || (8..10).contains(&fr))
        .collect();
    assert_eq!(steady, want);
    // In a take's metrics (512 samples at 48 kHz): a legato step of 1.7
    // semitones over two frames, cut where it passes its middle, and down
    // again.
    let n = 130;
    let f0: Vec<f32> = (0..n)
        .map(|fr| match fr {
            ..40 => 444.0,
            40 => 466.0,
            41..80 => 489.5,
            _ => 444.0,
        })
        .collect();
    let r = production(&f0);
    let changes = note_changes(&pitch_of(&f0), 512, 48000);
    let at: Vec<usize> = (0..n).filter(|&fr| changes[fr]).collect();
    assert_eq!(at, [41, 80]);
    let edge = timbre_edge_frames(512, 2048);
    let want: Vec<bool> = (0..n)
        .map(|fr| {
            (edge..41 - edge).contains(&fr)
                || (41 + edge..80 - edge).contains(&fr)
                || (80 + edge..n - edge).contains(&fr)
        })
        .collect();
    assert_eq!(r.steady_frames(), want);
    assert!((0..n).all(|fr| r.is_steady(fr) == want[fr]));
    assert!(note_changes(&[None, Some(444.0), Some(489.5)], 512, 48000)
        .iter()
        .all(|c| !c));
}

/// Metrics at the production framing (512 samples at 48 kHz, a 2048
/// window), voiced wherever `f0` has a pitch.
fn production(f0: &[f32]) -> Arc<VoiceMetrics> {
    M {
        hop: 512,
        fft_size: 2048,
        sample_rate: 48000,
        f0: Some(f0.to_vec()),
        ..m(&vec![0.0; f0.len()], &vec![1; f0.len()])
    }
    .build()
}

fn pitch_of(f0: &[f32]) -> Vec<Option<f64>> {
    f0.iter()
        .map(|&hz| (hz > 0.0).then_some(f64::from(hz)))
        .collect()
}

/// `semitones` above A4 as Hz.
fn hz(semitones: f64) -> f32 {
    (440.0 * 2f64.powf(semitones / 12.0)) as f32
}

/// A frame's time at the production framing.
fn secs(fr: usize) -> f64 {
    fr as f64 * 512.0 / 48000.0
}

// The take's C5 to A4 was sung as a glide over several frames, under half
// a semitone each, so a rule between neighbouring frames never cut it, and
// its smeared frames shot H1−H2 and tilt to the top of their plots. A move
// of a semitone or more within 80 ms that stays moved is a change, however
// many frames it takes.
#[test]
fn a_note_change_glided_over_several_frames_cuts_the_run() {
    for glide in [3, 7, 10, 14] {
        let f0: Vec<f32> = (0..120)
            .map(|fr| match fr {
                ..50 => hz(3.0),
                fr if fr < 50 + glide => hz(3.0 - 3.0 * (fr - 49) as f64 / glide as f64),
                _ => hz(0.0),
            })
            .collect();
        let changes = note_changes(&pitch_of(&f0), 512, 48000);
        let at: Vec<usize> = (0..120).filter(|&fr| changes[fr]).collect();
        assert!(
            !at.is_empty() && at.iter().all(|&fr| (50..50 + glide).contains(&fr)),
            "over {glide} frames: {at:?}"
        );
        // The frames across it are not steady, each note's middle is.
        let steady = production(&f0).steady_frames();
        let middle = 50 + glide / 2;
        assert!(!steady[middle - 2..=middle + 2].contains(&true), "{glide}");
        assert!(steady[20] && steady[100], "{glide}");
    }
}

/// `semitones` above A4 per frame, with a vibrato `extent` semitones either
/// way, `rate` times a second, starting at `phase`.
fn sung(
    semitones: impl Fn(usize) -> f64,
    frames: usize,
    extent: f64,
    rate: f64,
    phase: f64,
) -> Vec<f32> {
    (0..frames)
        .map(|fr| {
            let swing = (2.0 * std::f64::consts::PI * rate * secs(fr) + phase).sin();
            hz(semitones(fr) + extent * swing)
        })
        .collect()
}

fn changes_at(f0: &[f32]) -> Vec<usize> {
    let changes = note_changes(&pitch_of(f0), 512, 48000);
    (0..f0.len()).filter(|&fr| changes[fr]).collect()
}

// A semitone sung with a vibrato of ±0.75 semitone or more was never cut,
// nor a whole tone with ±1: both notes swing back across the change's
// middle, so no frame stays past it, and the frames across the change
// spiked Ring and H1−H2 as an unvibrated one did. Where the vibrato's
// middle moves is a change: its range over a cycle on either side moves,
// top and bottom. Cut within half a cycle of the step, wherever in its
// cycle the vibrato is, and nowhere else.
#[test]
fn a_note_change_sung_with_a_vibrato_cuts_the_run() {
    let cases: [(f64, &[f64]); 2] = [(1.0, &[0.0, 0.5, 0.75, 1.0]), (2.0, &[1.0, 1.5])];
    for (step, extents) in cases {
        for &extent in extents {
            for rate in [5.0, 5.5, 6.0, 6.5] {
                for glide in [0usize, 2] {
                    for phase in 0..16 {
                        let phase = f64::from(phase) * std::f64::consts::PI / 8.0;
                        let note = |fr: usize| match fr {
                            ..130 => 0.0,
                            fr if fr < 130 + glide => step * (fr - 129) as f64 / (glide + 1) as f64,
                            _ => step,
                        };
                        let f0 = sung(note, 260, extent, rate, phase);
                        let at = changes_at(&f0);
                        let case =
                            format!("{step} st over {glide}, ±{extent} at {rate} Hz: {at:?}");
                        let middle = 130 + glide / 2;
                        assert!(at.iter().any(|fr| fr.abs_diff(middle) <= 8), "{case}");
                        assert!(at.iter().all(|fr| fr.abs_diff(middle) <= 16), "{case}");
                        // Each note's frames are steady, but around the change.
                        let steady = production(&f0).steady_frames();
                        let notes = (4..middle - 20).chain(middle + 21..256);
                        assert!(notes.into_iter().all(|fr| steady[fr]), "{case}");
                    }
                }
            }
        }
    }
    // Descending too, and the readouts keep the curves' rule.
    let f0 = sung(|fr| if fr < 130 { 1.0 } else { 0.0 }, 260, 0.75, 5.5, 1.0);
    assert!(changes_at(&f0).iter().all(|fr| fr.abs_diff(130) <= 16));
    assert!(!changes_at(&f0).is_empty());
    let r = production(&f0);
    let steady = r.steady_frames();
    assert!((0..r.frames).all(|fr| r.is_steady(fr) == steady[fr]));
}

// A note sung after a silence, scooped up into from below, is no change:
// it has no note before it, and its first frames are the run's edge. Out
// of a held note, the scoop is the change it ends, cut where it passes the
// middle. A quick figure (a neighbour note, a turn) shorter than the hold
// is not cut, nor, sung with a vibrato, one shorter than a vibrato's
// cycle: it swings and comes back as a vibrato or a trill does. Held
// longer, it is two changes.
#[test]
fn a_scoop_and_a_quick_neighbour_note_are_cut_only_as_changes() {
    let scoop = |fr: usize| -2.0 + 2.0 * (fr.min(8) as f64 / 8.0);
    let mut f0: Vec<f32> = vec![f32::NAN; 20];
    f0.extend(sung(scoop, 140, 0.0, 5.5, 0.0));
    assert!(changes_at(&f0).is_empty());
    f0 = vec![f32::NAN; 20];
    f0.extend(sung(scoop, 140, 0.5, 5.5, 0.0));
    assert!(changes_at(&f0).is_empty());
    // From a held note, two semitones up to the scoop's bottom, then up.
    let legato = |fr: usize| match fr {
        ..100 => 0.0,
        100..108 => 1.0 + (fr - 100) as f64 / 8.0,
        _ => 3.0,
    };
    for extent in [0.0, 0.5] {
        let at = changes_at(&sung(legato, 240, extent, 5.5, 0.3));
        assert!(
            !at.is_empty() && at.iter().all(|fr| (98..110).contains(fr)),
            "±{extent}: {at:?}"
        );
    }
    // A neighbour note a semitone or two up, for `frames`.
    let neighbour = |step: f64, frames: usize| {
        move |fr: usize| {
            if (100..100 + frames).contains(&fr) {
                step
            } else {
                0.0
            }
        }
    };
    for step in [1.0, 2.0] {
        for extent in [0.0, 0.5] {
            // 50 and 100 ms.
            for frames in [5, 9] {
                let at = changes_at(&sung(neighbour(step, frames), 240, extent, 5.5, 0.3));
                assert!(at.is_empty(), "{step} st for {frames}, ±{extent}: {at:?}");
            }
            // 300 ms: there and back.
            let at = changes_at(&sung(neighbour(step, 28), 240, extent, 5.5, 0.3));
            assert!(
                at.iter().any(|fr| (96..106).contains(fr))
                    && at.iter().any(|fr| (124..134).contains(fr)),
                "{step} st for 28, ±{extent}: {at:?}"
            );
        }
    }
}

// A vibrato swings as far and as fast as a note change: a semitone and a
// half either way, 7.5 times a second, moves three semitones in 67 ms. It
// is never one: it comes back across what it crossed within half a cycle,
// and its range over a cycle stays where it is, at any rate from 3.5 to
// 7.5 times a second. Nor is a slow portamento, nor a vibrato on two notes
// a change apart cut but at the change.
#[test]
fn a_vibrato_and_a_slow_portamento_are_never_note_changes() {
    for rate in [3.5, 4.5, 5.5, 6.5, 7.5] {
        for extent in [0.25, 0.5, 0.75, 1.0, 1.5] {
            for phase in 0..16 {
                let phase = f64::from(phase) * std::f64::consts::PI / 8.0;
                let f0: Vec<f32> = (0..200)
                    .map(|fr| {
                        let swing = (2.0 * std::f64::consts::PI * rate * secs(fr) + phase).sin();
                        hz(extent * swing)
                    })
                    .collect();
                let changes = note_changes(&pitch_of(&f0), 512, 48000);
                assert!(!changes.contains(&true), "{rate} Hz, ±{extent}");
                let steady = production(&f0).steady_frames();
                assert!(steady[4..196].iter().all(|&s| s), "{rate} Hz, ±{extent}");
            }
        }
    }
    // Two and three semitones over 600 ms, and five over a second.
    for (span, frames) in [(2.0, 56usize), (3.0, 56), (5.0, 94)] {
        let f0: Vec<f32> = (0..frames + 80)
            .map(|fr| hz(span * (fr.saturating_sub(40).min(frames) as f64 / frames as f64)))
            .collect();
        let changes = note_changes(&pitch_of(&f0), 512, 48000);
        assert!(!changes.contains(&true), "{span} st over {frames} frames");
    }
    // A vibrato of a semitone either way on C5 and on A4: the change alone.
    let f0: Vec<f32> = (0..200)
        .map(|fr| {
            let note = if fr < 100 { 3.0 } else { 0.0 };
            hz(note + (2.0 * std::f64::consts::PI * 6.0 * secs(fr)).sin())
        })
        .collect();
    let changes = note_changes(&pitch_of(&f0), 512, 48000);
    let at: Vec<usize> = (0..200).filter(|&fr| changes[fr]).collect();
    assert!(
        !at.is_empty() && at.iter().all(|&fr| (96..104).contains(&fr)),
        "{at:?}"
    );
}

// The live monitor's averages keep the take's rule a frame at a time: each
// frame decided once enough follow it in its run, or its run ends.
#[test]
fn the_live_stream_finds_the_steady_frames_a_take_does() {
    let mut f0: Vec<f32> = Vec::new();
    let vibrato =
        |fr: usize, extent: f64| extent * (2.0 * std::f64::consts::PI * 5.5 * secs(fr)).sin();
    for fr in 0..520usize {
        f0.push(match fr {
            ..30 => hz(2.0),
            30..33 => f32::NAN,
            33..120 => hz(2.0 + 0.8 * (2.0 * std::f64::consts::PI * 5.0 * secs(fr)).sin()),
            120..128 => hz(2.0 - 3.0 * (fr - 119) as f64 / 8.0),
            128..200 => hz(-1.0),
            200..210 => f32::NAN,
            210..300 => hz(4.0 + 2.0 * (fr - 210) as f64 / 90.0),
            300..302 => hz(9.0),
            // A semitone sung with a vibrato as wide.
            302..400 => hz(9.0 + vibrato(fr, 0.8)),
            _ => hz(10.0 + vibrato(fr, 0.8)),
        });
    }
    let pitch = pitch_of(&f0);
    let voiced: Vec<bool> = pitch.iter().map(Option::is_some).collect();
    let changes = note_changes(&pitch, 512, 48000);
    assert!(changes[390..410].contains(&true));
    let want = steady_frames_between(&voiced, &changes, timbre_edge_frames(512, 2048));
    assert!(want.contains(&true) && want.contains(&false));
    let mut stream = SteadyStream::new(512, 2048, 48000);
    let mut got = vec![false; f0.len()];
    for (fr, &p) in pitch.iter().enumerate() {
        stream.push(p, fr, |fr| got[fr] = true);
    }
    // The end of the input ends the last run.
    stream.push(None, usize::MAX, |fr| got[fr] = true);
    assert_eq!(got, want);
}

#[test]
fn a_run_no_longer_than_its_two_edges_has_no_steady_frame() {
    assert_eq!(steady_frames(&[true; 8], 4), [false; 8]);
    let nine = steady_frames(&[true; 9], 4);
    assert_eq!(nine.iter().filter(|&&s| s).count(), 1);
    assert!(nine[4]);
    assert!(steady_average(&[1.0; 8], &[false; 8]).is_nan());
    // A non-finite value is skipped, not averaged.
    assert_eq!(steady_average(&[1.0, f32::NAN, 3.0], &[true; 3]), 2.0);
}

#[test]
fn a_lane_with_no_voiced_frame_has_no_timbre_averages() {
    // Audible but unvoiced throughout (breath between phrases on both
    // clips): nothing to average, which the readouts show as "—".
    let a = M {
        f0: Some(vec![f32::NAN, f32::NAN]),
        ..m(&[2.0, 3.0], &[1, 1])
    }
    .build();
    let b = M {
        f0: Some(vec![f32::NAN, f32::NAN]),
        ..m(&[4.0, 5.0], &[1, 1])
    }
    .build();
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(200, &b)]).unwrap();
    assert!(r.ring_avg.is_nan());
    assert!(r.tilt_avg.is_nan());
    assert!(r.cpp_avg.is_nan());
}

#[test]
fn aggregates_the_quality_gate_so_a_clipped_or_noisy_clip_still_warns() {
    let clean = M {
        snr_db: 30.0,
        ..m(&[1.0, 1.0], &[1, 1])
    }
    .build();
    let bad = M {
        clipped_fraction: 0.05,
        snr_db: 5.0,
        ..m(&[1.0, 1.0], &[1, 1])
    }
    .build();
    let r = merge_voice_metrics(&[m_at(0, &clean), m_at(200, &bad)]).unwrap();
    assert!(r.is_clipped()); // worst clip drives it
    assert!(r.is_low_snr()); // worst (lowest) snr drives it
    assert_eq!(r.clipped_fraction, 0.05);
    assert_eq!(r.snr_db, 5.0);
}

#[test]
fn clean_clips_merge_with_no_false_quality_warning() {
    let a = M {
        snr_db: 30.0,
        ..m(&[1.0, 1.0], &[1, 1])
    }
    .build();
    let b = M {
        snr_db: 28.0,
        ..m(&[1.0, 1.0], &[1, 1])
    }
    .build();
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(200, &b)]).unwrap();
    assert!(!r.is_clipped());
    assert!(!r.is_low_snr());
}

#[test]
fn skips_parts_whose_framing_differs_from_the_first() {
    let a = m(&[1.0, 2.0], &[1, 1]).build();
    let b = M {
        sample_rate: 48000,
        ..m(&[9.0], &[1])
    }
    .build();
    // b is dropped (different sample_rate), so only a survives — unchanged.
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(200, &b)]).unwrap();
    assert!(Arc::ptr_eq(&r, &a));
}

#[test]
fn a_part_with_a_different_window_is_a_different_framing_too() {
    // Same hop and rate, but frames are placed at their window centre, so a
    // 1024-sample window puts every frame of b at another time than the
    // merged result's frame would claim: b is dropped, not misplaced.
    let a = m(&[1.0, 2.0], &[1, 1]).build();
    let b = M {
        fft_size: 1024,
        ..m(&[9.0], &[1])
    }
    .build();
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(200, &b)]).unwrap();
    assert!(Arc::ptr_eq(&r, &a));
    assert_eq!(r.fft_size, 2048);
}

#[test]
fn the_merged_result_keeps_the_parts_window_length() {
    let a = M {
        fft_size: 400,
        ..m(&[1.0, 2.0], &[1, 1])
    }
    .build();
    let b = M {
        fft_size: 400,
        ..m(&[3.0], &[1])
    }
    .build();
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(300, &b)]).unwrap();
    assert_eq!(r.fft_size, 400);
    // hop 100 @ 1 kHz with a 400-sample window: frame f is centred at
    // f·100 + 200 ms, so b's lone frame (placed at frame 3) reads 500 ms.
    assert!(close(r.time_of_frame(3), 0.5));
    assert!(close(r.time_of_frame(3), 0.3 + b.time_of_frame(0)));
}

#[test]
fn a_dropped_part_leaves_its_gap_instead_of_shifting_the_survivor() {
    // The clip at the lane origin has a mismatched framing and is dropped;
    // the surviving later clip must keep its offset, not slide back to 0.
    let mismatched = M {
        sample_rate: 48000,
        ..m(&[9.0], &[1])
    }
    .build();
    let b = m(&[7.0, 8.0], &[1, 1]).build();
    let r = merge_voice_metrics(&[m_at(300, &b), m_at(0, &mismatched)]).unwrap();
    assert_eq!(r.frames, 5);
    assert!(all_nan(&r.ring[..3]));
    assert_eq!(r.ring[3..], [7.0, 8.0]);
}

#[test]
fn frameless_metrics_parts_are_filtered_out() {
    let a = m(&[1.0, 2.0], &[1, 1]).build();
    let empty = m(&[], &[]).build();
    // The empty clip (e.g. a degenerate recording) contributes nothing and
    // must not stretch the merged span to its offset.
    let r = merge_voice_metrics(&[m_at(0, &a), m_at(500, &empty)]).unwrap();
    assert!(Arc::ptr_eq(&r, &a));
    assert!(merge_voice_metrics(&[m_at(0, &empty)]).is_none());
}

// --- mergeSpectrograms ---

#[test]
fn spectrograms_return_none_for_empty_and_a_lone_origin_part_unchanged() {
    assert!(merge_spectrograms(&[]).is_none());
    let one = spec(&[1.0, 2.0], 1, 0.0, 2.0, 2);
    assert!(Arc::ptr_eq(
        &merge_spectrograms(&[s_at(0, &one)]).unwrap(),
        &one
    ));
}

#[test]
fn back_to_back_clips_concatenate_rows_and_span_min_max() {
    let a = spec(&[1.0, 2.0, 3.0, 4.0], 2, 0.0, 5.0, 2);
    let b = spec(&[5.0, 6.0], 1, -1.0, 7.0, 2);
    let s = merge_spectrograms(&[s_at(0, &a), s_at(200, &b)]).unwrap();
    assert_eq!(s.frames, 3);
    assert_eq!(s.db, [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
    assert_eq!(s.min_db, -1.0);
    assert_eq!(s.max_db, 7.0);
}

#[test]
fn a_gap_between_clips_becomes_floor_columns() {
    let a = spec(&[1.0, 2.0, 3.0, 4.0], 2, 0.0, 5.0, 2);
    let b = spec(&[5.0, 6.0], 1, -1.0, 7.0, 2);
    // a covers frames 0–1; b starts at 400 ms → frame 4; 2–3 are the gap.
    let s = merge_spectrograms(&[s_at(0, &a), s_at(400, &b)]).unwrap();
    assert_eq!(s.frames, 5);
    assert_eq!(s.db, [1.0, 2.0, 3.0, 4.0, -1.0, -1.0, -1.0, -1.0, 5.0, 6.0]);
    assert_eq!(s.min_db, -1.0);
    assert_eq!(s.max_db, 7.0);
}

#[test]
fn overlapping_spectrograms_the_clip_stacked_above_wins() {
    let a = spec(&[1.0, 2.0, 3.0, 4.0], 2, 0.0, 5.0, 2);
    let b = spec(&[9.0, 9.0], 1, 0.0, 9.0, 2);
    // b lands on a's frame 1.
    let s = merge_spectrograms(&[s_at(0, &a), s_at(100, &b)]).unwrap();
    assert_eq!(s.frames, 2);
    assert_eq!(s.db, [1.0, 2.0, 9.0, 9.0]);
    // Stacked under a (earlier in the lane), b is covered where they overlap.
    let r = merge_spectrograms(&[s_at(100, &b), s_at(0, &a)]).unwrap();
    assert_eq!(r.db, [1.0, 2.0, 3.0, 4.0]);
}

#[test]
fn a_lone_spectrogram_off_the_lane_origin_is_padded_with_a_leading_gap() {
    let one = spec(&[5.0, 6.0], 1, -2.0, 6.0, 2);
    let s = merge_spectrograms(&[s_at(200, &one)]).unwrap();
    assert_eq!(s.frames, 3);
    assert_eq!(s.db, [-2.0, -2.0, -2.0, -2.0, 5.0, 6.0]);
}

#[test]
fn skips_parts_whose_bin_or_framing_differs_from_the_first() {
    let a = spec(&[1.0, 2.0, 3.0, 4.0], 2, 0.0, 5.0, 2);
    let b = spec(&[9.0, 9.0, 9.0], 1, 0.0, 9.0, 3);
    // b has different bins → dropped; only a survives — unchanged.
    let s = merge_spectrograms(&[s_at(0, &a), s_at(200, &b)]).unwrap();
    assert!(Arc::ptr_eq(&s, &a));
}

#[test]
fn frameless_spectrogram_parts_are_filtered_out() {
    let a = spec(&[1.0, 2.0, 3.0, 4.0], 2, 0.0, 5.0, 2);
    let empty = spec(&[], 0, 0.0, 0.0, 2);
    let s = merge_spectrograms(&[s_at(0, &a), s_at(500, &empty)]).unwrap();
    assert!(Arc::ptr_eq(&s, &a));
    assert!(merge_spectrograms(&[s_at(0, &empty)]).is_none());
}

#[test]
fn an_absurd_lane_span_fails_soft_instead_of_allocating_by_the_gap() {
    // The merged array is sized by offset + frames: two TINY clips with a
    // huge gap between them used to allocate gigabytes of silence columns.
    // Beyond the span cap the merge yields no view rather than an OOM.
    let a = spec(&[1.0, 2.0], 1, 0.0, 5.0, 2);
    let b = spec(&[3.0, 4.0], 1, 0.0, 5.0, 2);
    // ~10 years of lane offset at this framing.
    assert!(merge_spectrograms(&[s_at(0, &a), s_at(320_000_000_000, &b)]).is_none());
    // A sane gap still merges.
    assert!(merge_spectrograms(&[s_at(0, &a), s_at(500, &b)]).is_some());
}

// --- shared lane-span budget ---

#[test]
fn a_lane_span_past_the_budget_is_refused_by_both_merges() {
    // Both merges are sized by the lane SPAN, not by the audio in it. The
    // metrics merge allocates nine span-sized Float32 curves and runs
    // FIRST, so a corrupt or hostile offset used to size that allocation
    // behind a release-stripped assert while the sibling merge's cap never
    // got a say.
    let offset_ms = (MAX_MERGED_LANE_FRAMES + 10) * 1000 * HOP / SR; // past the budget
    let part = m(&[1.0, 2.0], &[1, 1]).build();
    assert!(merge_voice_metrics(&[m_at(0, &part), m_at(offset_ms, &part)]).is_none());
    let s = spec(&[0.0, 0.0, 0.0, 0.0], 2, -60.0, 0.0, 2);
    assert!(merge_spectrograms(&[s_at(0, &s), s_at(offset_ms, &s)]).is_none());
}

#[test]
fn a_span_exactly_at_the_budget_still_merges() {
    // The bound is inclusive, so the admissible lane is not one frame
    // shorter than the constant advertises.
    let offset_ms = (MAX_MERGED_LANE_FRAMES - 2) * 1000 * HOP / SR;
    let part = m(&[1.0, 2.0], &[1, 1]).build();
    let merged = merge_voice_metrics(&[m_at(0, &part), m_at(offset_ms, &part)]).unwrap();
    assert_eq!(merged.frames as i64, MAX_MERGED_LANE_FRAMES);
}

#[test]
fn both_merges_convert_an_offset_to_the_same_frame() {
    // The two outputs are read against ONE lane axis, so a one-frame
    // disagreement slides the pitch/formant overlays off the columns they
    // annotate.
    for offset_ms in [0, 49, 50, 51, 150, 12345] {
        let part = m(&[1.0], &[1]).build();
        let mm = merge_voice_metrics(&[m_at(0, &part), m_at(offset_ms, &part)]).unwrap();
        let s = spec(&[0.0, 0.0], 1, -60.0, 0.0, 2);
        let ss = merge_spectrograms(&[s_at(0, &s), s_at(offset_ms, &s)]).unwrap();
        assert_eq!(mm.frames, ss.frames, "offset {offset_ms}");
    }
}
