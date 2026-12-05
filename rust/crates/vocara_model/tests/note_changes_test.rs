//! Where the Timbre analysis cuts a run of voiced frames at a change of note
//! ([`note_changes`]), and where it never does: steps under a vibrato,
//! scales and arpeggios, a vibrato alone, slides, a tracker's octave slips,
//! straight moves, the framings the app analyses at, and the live monitor's
//! stream.

use std::f64::consts::PI;

use vocara_model::models::voice_metrics::{
    note_changes, steady_frames_between, steady_reach, timbre_edge_frames, SteadyStream,
};

/// The app's analysis framing: 512 samples a frame, a 2048-sample window.
const HOP: i64 = 512;
const FFT: i64 = 2048;
const SR: i64 = 48000;

/// `semitones` above A4 as Hz.
fn hz(semitones: f64) -> f32 {
    (440.0 * 2f64.powf(semitones / 12.0)) as f32
}

/// `ms` in frames at `sample_rate`.
fn frames_of(ms: f64, sample_rate: i64) -> usize {
    (ms / 1000.0 * sample_rate as f64 / HOP as f64).round() as usize
}

/// `semitones` above A4 per frame at `sample_rate`, with a vibrato `extent`
/// semitones either way, `rate` times a second, starting at `phase`.
fn sung(
    sample_rate: i64,
    semitones: impl Fn(usize) -> f64,
    frames: usize,
    extent: f64,
    rate: f64,
    phase: f64,
) -> Vec<f32> {
    (0..frames)
        .map(|fr| {
            let secs = fr as f64 * HOP as f64 / sample_rate as f64;
            hz(semitones(fr) + extent * (2.0 * PI * rate * secs + phase).sin())
        })
        .collect()
}

fn pitch_of(f0: &[f32]) -> Vec<Option<f64>> {
    f0.iter()
        .map(|&hz| (hz > 0.0).then_some(f64::from(hz)))
        .collect()
}

/// The frames a note change steps into.
fn changes_at(f0: &[f32], sample_rate: i64) -> Vec<usize> {
    let changes = note_changes(&pitch_of(f0), HOP, sample_rate);
    (0..f0.len()).filter(|&fr| changes[fr]).collect()
}

/// The take's steady frames, as `VoiceMetrics::steady_frames` works them out.
fn steady(f0: &[f32], sample_rate: i64) -> Vec<bool> {
    let pitch = pitch_of(f0);
    let voiced: Vec<bool> = pitch.iter().map(Option::is_some).collect();
    let changes = note_changes(&pitch, HOP, sample_rate);
    steady_frames_between(&voiced, &changes, timbre_edge_frames(HOP, FFT))
}

/// Every frame within two of each change (the first frame of its new note)
/// is cut, and no cut lands more than four frames from one.
fn assert_cut_at(f0: &[f32], sample_rate: i64, changes: &[usize], case: &str) {
    let at = changes_at(f0, sample_rate);
    let steady = steady(f0, sample_rate);
    for &c in changes {
        assert!(
            !steady[c - 2..=c + 2].contains(&true),
            "{case}: the frames at {c} stay steady, cut at {at:?}"
        );
    }
    for fr in &at {
        assert!(
            changes.iter().any(|c| c.abs_diff(*fr) <= 4),
            "{case}: cut at {fr}, changes at {changes:?}"
        );
    }
}

fn phases(count: u32) -> impl Iterator<Item = f64> {
    (0..count).map(move |i| f64::from(i) * 2.0 * PI / f64::from(count))
}

// The cut landed where the vibrato crossed a level, as far as ten frames
// from the step, so the frames at the change stayed steady in a third to a
// half of the phases (1 st under ±0.75 or ±1.0, 2 st under ±1.5); and a slow
// wide vibrato (4.5 Hz, ±1.0) missed the step altogether in some. A step
// stands out of the vibrato's smooth curve: the cut is at the step itself,
// in every phase, and nowhere else.
#[test]
fn a_note_change_under_a_vibrato_is_cut_at_the_step_in_every_phase() {
    let cases: [(f64, &[f64]); 2] = [(1.0, &[0.0, 0.5, 0.75, 1.0]), (2.0, &[1.0, 1.5])];
    for (step, extents) in cases {
        for &extent in extents {
            for rate in [4.5, 5.5, 6.5] {
                for way in [1.0, -1.0] {
                    for phase in phases(32) {
                        let note = |fr: usize| if fr < 130 { 0.0 } else { way * step };
                        let f0 = sung(SR, note, 260, extent, rate, phase);
                        let case =
                            format!("{} st ±{extent} at {rate} Hz, phase {phase:.2}", way * step);
                        assert_cut_at(&f0, SR, &[130], &case);
                        // Each note's own frames stay steady.
                        let steady = steady(&f0, SR);
                        assert!(
                            steady[4..122].iter().chain(&steady[138..256]).all(|&s| s),
                            "{case}"
                        );
                    }
                }
            }
        }
    }
}

/// A figure of `degrees` (semitones), `note` frames a note after a lead-in
/// of half a second, its last note a second long: its frames, and the
/// frames each change steps into.
fn figure(
    degrees: &[f64],
    note: usize,
    extent: f64,
    rate: f64,
    phase: f64,
) -> (Vec<f32>, Vec<usize>) {
    let lead = frames_of(500.0, SR);
    let last = frames_of(1000.0, SR);
    let mut notes = vec![degrees[0]; lead];
    let mut changes = Vec::new();
    for (i, &d) in degrees.iter().enumerate() {
        if i > 0 {
            changes.push(notes.len());
        }
        let frames = if i + 1 < degrees.len() { note } else { last };
        notes.extend(std::iter::repeat_n(d, frames));
    }
    (
        sung(SR, |fr| notes[fr], notes.len(), extent, rate, phase),
        changes,
    )
}

// In a passage moving one way, the readings either side of a frame
// straddled other changes, and their middle fell near the middle note's
// pitch, which its own vibrato crosses: scales and arpeggios with a vibrato
// were cut mid-note. Each note's reading stops at the next note's step.
#[test]
fn scales_and_arpeggios_under_a_vibrato_are_cut_at_every_change_and_nowhere_else() {
    let scale = [0.0, 2.0, 4.0, 5.0, 7.0, 5.0, 4.0, 2.0, 0.0];
    let arpeggio = [0.0, 4.0, 7.0, 12.0, 7.0, 4.0, 0.0];
    for (name, degrees) in [("scale", &scale[..]), ("arpeggio", &arpeggio[..])] {
        for ms in [150.0, 200.0, 250.0, 300.0, 350.0] {
            for extent in [0.0, 0.25, 0.5, 0.75] {
                for rate in [4.5, 5.5, 6.5] {
                    for phase in phases(16) {
                        let (f0, changes) = figure(degrees, frames_of(ms, SR), extent, rate, phase);
                        let case = format!(
                            "{name} of {ms} ms notes, ±{extent} at {rate} Hz, phase {phase:.2}"
                        );
                        assert_cut_at(&f0, SR, &changes, &case);
                    }
                }
            }
        }
    }
}

// A vibrato swings as far and as fast as a note change: a semitone and a
// half either way, 8 times a second, moves three semitones in 63 ms. It
// is never one, at any rate from 3 to 8 times a second.
#[test]
fn a_vibrato_alone_is_never_cut() {
    for rate in [3.0, 3.5, 4.0, 4.5, 5.0, 5.5, 6.0, 6.5, 7.0, 7.5, 8.0] {
        for extent in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5] {
            for phase in phases(16) {
                let f0 = sung(SR, |_| 0.0, 240, extent, rate, phase);
                let at = changes_at(&f0, SR);
                assert!(
                    at.is_empty(),
                    "±{extent} at {rate} Hz, phase {phase:.2}: {at:?}"
                );
            }
        }
    }
}

// Under a vibrato of ±0.25 or more, a slide of two semitones over 600 ms
// was cut about once a cycle, losing a third to a half of its frames. A
// slide moves smoothly under its vibrato, with no jump, and its terraces
// under a light vibrato are too short to be notes.
#[test]
fn a_slide_under_a_vibrato_is_never_cut() {
    let lead = frames_of(700.0, SR);
    for (span, ms) in [(2.0, 600.0), (3.0, 600.0)] {
        let frames = frames_of(ms, SR);
        let slide = |fr: usize| span * (fr.saturating_sub(lead).min(frames) as f64 / frames as f64);
        for extent in [0.0, 0.25, 0.35, 0.5, 0.75] {
            for rate in [4.5, 5.5, 6.5] {
                for phase in phases(16) {
                    let f0 = sung(SR, slide, frames + 2 * lead, extent, rate, phase);
                    let at = changes_at(&f0, SR);
                    assert!(
                        at.is_empty(),
                        "{span} st over {ms} ms, ±{extent} at {rate} Hz, phase {phase:.2}: {at:?}"
                    );
                }
            }
        }
    }
}

// A tracker's octave (or twelfth) slip inside a held note is no change of
// note: shorter than a note holds (128 ms), it is never cut, with or
// without a vibrato. As long as a note, it is one: cut at both ends.
#[test]
fn a_tracker_octave_slip_shorter_than_a_note_holds_is_never_cut() {
    for slip in [12.0, -12.0, 7.0, 19.0] {
        for extent in [0.0, 0.5, 1.0] {
            for phase in phases(16) {
                for frames in [3usize, 5, 8, 11] {
                    let note = |fr: usize| {
                        if (100..100 + frames).contains(&fr) {
                            slip
                        } else {
                            0.0
                        }
                    };
                    let at = changes_at(&sung(SR, note, 240, extent, 5.5, phase), SR);
                    assert!(
                        at.is_empty(),
                        "{slip} st for {frames} frames, ±{extent}, phase {phase:.2}: {at:?}"
                    );
                }
                for frames in [14usize, 20] {
                    let note = |fr: usize| {
                        if (100..100 + frames).contains(&fr) {
                            slip
                        } else {
                            0.0
                        }
                    };
                    let f0 = sung(SR, note, 240, extent, 5.5, phase);
                    let case =
                        format!("{slip} st for {frames} frames, ±{extent}, phase {phase:.2}");
                    assert_cut_at(&f0, SR, &[100, 100 + frames], &case);
                }
            }
        }
    }
}

// Between straight tones a move of a semitone is a change and one under it
// is not, at any pitch: at exactly 0.75 semitone the old rule cut or not by
// the f32 rounding of the Hz.
#[test]
fn a_straight_move_is_a_change_from_a_semitone_at_any_pitch() {
    for quarter in -144..=144 {
        let base = f64::from(quarter) / 4.0;
        for way in [1.0, -1.0] {
            for (moved, change) in [
                (0.5, false),
                (0.75, false),
                (0.9, false),
                (0.99, false),
                (1.0, true),
                (1.01, true),
                (1.5, true),
            ] {
                let f0: Vec<f32> = (0..220)
                    .map(|fr| hz(base + if fr < 100 { 0.0 } else { way * moved }))
                    .collect();
                let at = changes_at(&f0, SR);
                let want: &[usize] = if change { &[100] } else { &[] };
                assert_eq!(at, want, "{} st from {base}", way * moved);
            }
        }
    }
}

// The rule's spans are times, not frames: at 44.1 and 96 kHz (the app's
// 512-sample hop, 11.6 and 5.3 ms frames) it cuts as at 48 kHz. On longer
// frames (32 kHz and under) a vibrato's swing is a frame or two, as a step
// is, and a slide's terraces are jumps: there only moves between quiet notes
// are cut, so a change sung with a vibrato is left in, and a vibrato or a
// slide is never cut.
#[test]
fn the_rule_keeps_its_times_at_every_framing() {
    for sample_rate in [44100, 96000] {
        let at = |fr: usize| frames_of(fr as f64 * 1000.0 * 512.0 / 48000.0, sample_rate);
        let (start, total) = (at(130), at(260));
        for (step, extent, rate) in [(1.0, 0.75, 5.5), (1.0, 1.0, 4.5), (2.0, 1.5, 6.5)] {
            for phase in phases(16) {
                let note = |fr: usize| if fr < start { 0.0 } else { step };
                let f0 = sung(sample_rate, note, total, extent, rate, phase);
                let case =
                    format!("{step} st ±{extent} at {rate} Hz at {sample_rate}, phase {phase:.2}");
                assert_cut_at(&f0, sample_rate, &[start], &case);
            }
        }
        for phase in phases(16) {
            let f0 = sung(sample_rate, |_| 0.0, at(240), 1.5, 8.0, phase);
            assert!(changes_at(&f0, sample_rate).is_empty(), "{sample_rate}");
            let (lead, frames) = (at(66), at(56));
            let slide =
                |fr: usize| 3.0 * (fr.saturating_sub(lead).min(frames) as f64 / frames as f64);
            let f0 = sung(sample_rate, slide, frames + 2 * lead, 0.5, 5.5, phase);
            assert!(changes_at(&f0, sample_rate).is_empty(), "{sample_rate}");
        }
    }
    for sample_rate in [8000, 11025, 16000, 22050, 32000] {
        let (start, total) = (
            frames_of(1500.0, sample_rate),
            frames_of(3000.0, sample_rate),
        );
        for base in [-12.0, -0.3, 0.0, 7.5] {
            for (moved, change) in [(0.99, false), (1.0, true), (-1.0, true), (2.0, true)] {
                let note = |fr: usize| base + if fr < start { 0.0 } else { moved };
                let f0 = sung(sample_rate, note, total, 0.0, 5.5, 0.0);
                let want: &[usize] = if change { &[start] } else { &[] };
                assert_eq!(
                    changes_at(&f0, sample_rate),
                    want,
                    "{moved} st at {sample_rate}"
                );
                if change {
                    assert_cut_at(&f0, sample_rate, &[start], &format!("{sample_rate}"));
                }
            }
        }
        for rate in [3.0, 4.0, 5.5, 6.5, 8.0] {
            for extent in [0.25, 0.5, 1.0, 1.5] {
                for phase in phases(16) {
                    let f0 = sung(sample_rate, |_| 0.0, total, extent, rate, phase);
                    let at = changes_at(&f0, sample_rate);
                    assert!(
                        at.is_empty(),
                        "±{extent} at {rate} Hz at {sample_rate}: {at:?}"
                    );
                    if rate < 4.5 {
                        // A slide under a slow, light vibrato climbs in quiet
                        // terraces (a limitation `note_changes` states).
                        continue;
                    }
                    let lead = frames_of(700.0, sample_rate);
                    let frames = frames_of(600.0, sample_rate);
                    let slide = |fr: usize| {
                        3.0 * (fr.saturating_sub(lead).min(frames) as f64 / frames as f64)
                    };
                    let f0 = sung(
                        sample_rate,
                        slide,
                        frames + 2 * lead,
                        extent / 2.0,
                        rate,
                        phase,
                    );
                    let at = changes_at(&f0, sample_rate);
                    assert!(
                        at.is_empty(),
                        "slide ±{} at {rate} Hz at {sample_rate}: {at:?}",
                        extent / 2.0
                    );
                }
            }
        }
    }
}

/// xorshift64*: a deterministic stream of numbers for the random takes.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() * n as f64) as usize % n.max(1)
    }
}

/// A random take: silences, notes held with a vibrato or straight, steps,
/// glides, slides and tracker slips, with jitter.
fn random_take(rng: &mut Rng, frames: usize) -> Vec<Option<f64>> {
    let mut out = Vec::new();
    let mut level = 0.0;
    while out.len() < frames {
        let len = 3 + rng.below(60);
        let extent = [0.0, 0.0, 0.3, 0.75, 1.5][rng.below(5)];
        let rate = 3.0 + 5.0 * rng.next();
        let phase = 2.0 * PI * rng.next();
        let slope = if rng.below(4) == 0 {
            6.0 * rng.next() - 3.0
        } else {
            0.0
        };
        match rng.below(6) {
            0 => out.extend(std::iter::repeat_n(None, 1 + rng.below(8))),
            1 => level += 0.5 + 2.0 * rng.next(),
            2 => level -= 0.5 + 2.0 * rng.next(),
            _ => {}
        }
        let slip = if rng.below(8) == 0 { 12.0 } else { 0.0 };
        for i in 0..len {
            let secs = i as f64 * HOP as f64 / SR as f64;
            let jitter = 0.05 * (rng.next() - 0.5);
            let st = level
                + slope * secs
                + extent * (2.0 * PI * rate * secs + phase).sin()
                + jitter
                + if i < 4 { slip } else { 0.0 };
            out.push(Some(f64::from(hz(st))));
        }
        level += slope * len as f64 * HOP as f64 / SR as f64;
    }
    out.truncate(frames);
    out
}

// The live monitor's averages keep the take's rule a frame at a time, on
// any singing: each frame decided once the rule's reach follows it in its
// run, or when its run ends (a silence, or the stream finishing mid-note).
// That reach is how far Live runs behind the voice: 384 ms at 48 kHz.
#[test]
fn the_live_stream_matches_the_take_on_random_singing() {
    assert_eq!(steady_reach(HOP, FFT, SR), 36);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for sample_rate in [48000, 96000, 44100, 22050] {
        for _ in 0..60 {
            let frames = 200 + rng.below(400);
            let pitch = random_take(&mut rng, frames);
            let voiced: Vec<bool> = pitch.iter().map(Option::is_some).collect();
            let changes = note_changes(&pitch, HOP, sample_rate);
            let want = steady_frames_between(&voiced, &changes, timbre_edge_frames(HOP, FFT));
            let mut stream = SteadyStream::new(HOP, FFT, sample_rate);
            let mut got = vec![false; pitch.len()];
            for (fr, &p) in pitch.iter().enumerate() {
                stream.push(p, fr, |fr| got[fr] = true);
            }
            stream.finish(|fr| got[fr] = true);
            assert_eq!(got, want, "at {sample_rate}");
            // A frame's steadiness reads the frames within the reach alone.
            let reach = steady_reach(HOP, FFT, sample_rate);
            for fr in (0..pitch.len()).step_by(7) {
                let from = fr.saturating_sub(reach);
                let to = (fr + reach + 1).min(pitch.len());
                let part = &pitch[from..to];
                let local = steady_frames_between(
                    &voiced[from..to],
                    &note_changes(part, HOP, sample_rate),
                    timbre_edge_frames(HOP, FFT),
                );
                assert_eq!(local[fr - from], want[fr], "frame {fr} at {sample_rate}");
            }
        }
    }
}
