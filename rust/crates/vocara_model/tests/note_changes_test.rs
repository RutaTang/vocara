//! Where the Timbre analysis cuts a run of voiced frames at a change of note
//! ([`note_changes`]), and where it never does: steps under a vibrato,
//! scales and arpeggios, a vibrato alone, slides, a tracker's octave slips,
//! straight moves, the framings the app analyses at, and the live monitor's
//! stream.

use std::f64::consts::PI;
use std::ops::Range;

use vocara_model::models::voice_metrics::{
    note_changes, steady_frames_between, steady_frames_of, steady_reach, timbre_edge_frames,
    SteadyStream,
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

/// [`changes_at`], and the take's steady frames as
/// `VoiceMetrics::steady_frames` works them out, from one run of the rule.
fn cuts_and_steady(f0: &[f32], sample_rate: i64) -> (Vec<usize>, Vec<bool>) {
    let pitch = pitch_of(f0);
    let voiced: Vec<bool> = pitch.iter().map(Option::is_some).collect();
    let changes = note_changes(&pitch, HOP, sample_rate);
    let at = (0..f0.len()).filter(|&fr| changes[fr]).collect();
    (
        at,
        steady_frames_between(&voiced, &changes, timbre_edge_frames(HOP, FFT)),
    )
}

/// Every frame within two of each change (the first frame of its new note)
/// is cut, and no cut lands more than four frames from one.
fn assert_cut_at(f0: &[f32], sample_rate: i64, changes: &[usize], case: &str) {
    if let Some(miss) = cut_miss(f0, sample_rate, changes, case) {
        panic!("{miss}");
    }
}

/// What [`assert_cut_at`] finds wrong, if anything: a change whose frames
/// stay steady, or else a cut far from every change.
fn cut_miss(f0: &[f32], sample_rate: i64, changes: &[usize], case: &str) -> Option<String> {
    let (at, steady) = cuts_and_steady(f0, sample_rate);
    cut_miss_of(&at, &steady, changes, case)
}

/// [`cut_miss`] of the cuts `at` and the `steady` frames they leave.
fn cut_miss_of(at: &[usize], steady: &[bool], changes: &[usize], case: &str) -> Option<String> {
    if let Some(c) = changes
        .iter()
        .find(|&&c| steady[c - 2..=c + 2].contains(&true))
    {
        return Some(format!(
            "{case}: the frames at {c} stay steady, cut at {at:?}"
        ));
    }
    at.iter()
        .find(|fr| !changes.iter().any(|c| c.abs_diff(**fr) <= 4))
        .map(|fr| format!("{case}: cut at {fr}, changes at {changes:?}"))
}

fn phases(count: u32) -> impl Iterator<Item = f64> {
    (0..count).map(move |i| f64::from(i) * 2.0 * PI / f64::from(count))
}

/// The vibratos of each of `extents` (semitones either way) at each of
/// `rates` (times a second), `count` phases of each: extent, rate, phase. A
/// rate's phases lie between the other rates', so that together they try
/// `count` times as many phases as there are rates. A straight tone comes
/// once: no rate or phase tells one from another.
fn vibratos(extents: &[f64], rates: &[f64], count: u32) -> Vec<(f64, f64, f64)> {
    let mut vibratos = Vec::new();
    for &extent in extents {
        if extent == 0.0 {
            vibratos.push((0.0, rates[0], 0.0));
            continue;
        }
        for (i, &rate) in rates.iter().enumerate() {
            let between = 2.0 * PI * i as f64 / (rates.len() as f64 * f64::from(count));
            vibratos.extend(phases(count).map(|phase| (extent, rate, phase + between)));
        }
    }
    vibratos
}

// The cut landed where the vibrato crossed a level, as far as ten frames
// from the step, so the frames at the change stayed steady in a third to a
// half of the phases (1 st under ±0.75 or ±1.0, 2 st under ±1.5); and a slow
// wide vibrato (4.5 Hz, ±1.0) missed the step altogether in some. A step
// stands out of the vibrato's smooth curve: the cut is at the step itself,
// in every phase, and nowhere else. (Each note is held for 0.75 s, longer
// than the rule reads either side of a frame.)
#[test]
fn a_note_change_under_a_vibrato_is_cut_at_the_step_in_every_phase() {
    let cases: [(f64, &[f64]); 2] = [(1.0, &[0.0, 0.5, 0.75, 1.0]), (2.0, &[1.0, 1.5])];
    for (step, extents) in cases {
        for (extent, rate, phase) in vibratos(extents, &[4.5, 5.5, 6.5], 12) {
            for way in [1.0, -1.0] {
                let note = |fr: usize| if fr < 70 { 0.0 } else { way * step };
                let f0 = sung(SR, note, 140, extent, rate, phase);
                let case = format!("{} st ±{extent} at {rate} Hz, phase {phase:.2}", way * step);
                let (at, steady) = cuts_and_steady(&f0, SR);
                if let Some(miss) = cut_miss_of(&at, &steady, &[70], &case) {
                    panic!("{miss}");
                }
                // Each note's own frames stay steady.
                assert!(
                    steady[4..62].iter().chain(&steady[78..136]).all(|&s| s),
                    "{case}"
                );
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
    let mut misses = Vec::new();
    for (name, degrees) in [("scale", &scale[..]), ("arpeggio", &arpeggio[..])] {
        for ms in [150.0, 200.0, 250.0, 300.0, 350.0] {
            // A figure's six or eight changes each fall at a phase of their
            // own, so a few phases of it try many. Sixteen for the scale
            // that is known to miss in a few, below.
            let count = if name == "scale" && ms == 250.0 {
                16
            } else {
                4
            };
            for (extent, rate, phase) in vibratos(&[0.0, 0.25, 0.5, 0.75], &[4.5, 5.5, 6.5], count)
            {
                let (f0, changes) = figure(degrees, frames_of(ms, SR), extent, rate, phase);
                let case =
                    format!("{name} of {ms} ms notes, ±{extent} at {rate} Hz, phase {phase:.2}");
                misses.extend(cut_miss(&f0, SR, &changes, &case));
            }
        }
    }
    // Every change is cut. In a few phases of a scale of 250 ms notes (two
    // readings and a frame) under a vibrato, a fit mid-note reaches both
    // steps either side and reads a change there too: 6 of the 145 such
    // scales lose some ten frames of a note so (`note_changes` states it).
    let left_in = misses.iter().filter(|m| m.contains("stay steady")).count();
    assert!(
        left_in == 0 && misses.len() <= 6,
        "{} missed:\n{}",
        misses.len(),
        misses.join("\n")
    );
}

// A vibrato swings as far and as fast as a note change: a semitone and a
// half either way, 8 times a second, moves three semitones in 63 ms. It
// is never one, at any rate from 3 to 8 times a second. (Inside the note
// the fits come at every phase of it; the phases tried are for its ends.)
#[test]
fn a_vibrato_alone_is_never_cut() {
    let rates = [3.0, 3.5, 4.0, 4.5, 5.0, 5.5, 6.0, 6.5, 7.0, 7.5, 8.0];
    for (extent, rate, phase) in vibratos(&[0.25, 0.5, 0.75, 1.0, 1.25, 1.5], &rates, 5) {
        let f0 = sung(SR, |_| 0.0, 160, extent, rate, phase);
        let at = changes_at(&f0, SR);
        assert!(
            at.is_empty(),
            "±{extent} at {rate} Hz, phase {phase:.2}: {at:?}"
        );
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
        for (extent, rate, phase) in vibratos(&[0.0, 0.25, 0.35, 0.5, 0.75], &[4.5, 5.5, 6.5], 8) {
            let f0 = sung(SR, slide, frames + 2 * lead, extent, rate, phase);
            let at = changes_at(&f0, SR);
            assert!(
                at.is_empty(),
                "{span} st over {ms} ms, ±{extent} at {rate} Hz, phase {phase:.2}: {at:?}"
            );
        }
    }
}

// A tracker's octave (or fifth, or twelfth) slip of a few frames inside a
// held note is no change of note: the fit leaves its frames out, with or
// without a vibrato. As long as a note, it is one: cut at both ends. (A
// slip of 85 to 117 ms, 8 to 11 frames, is as long as a quick note, and is
// cut in some phases.)
#[test]
fn a_tracker_octave_slip_of_a_few_frames_is_never_cut() {
    for slip in [12.0, -12.0, 7.0, 19.0] {
        for (extent, rate, phase) in vibratos(&[0.0, 0.5, 1.0], &[5.5], 8) {
            for frames in [1usize, 3, 5, 14, 20] {
                let note = |fr: usize| {
                    if (70..70 + frames).contains(&fr) {
                        slip
                    } else {
                        0.0
                    }
                };
                let f0 = sung(SR, note, 160, extent, rate, phase);
                let case = format!("{slip} st for {frames} frames, ±{extent}, phase {phase:.2}");
                if frames <= 5 {
                    let at = changes_at(&f0, SR);
                    assert!(at.is_empty(), "{case}: {at:?}");
                } else {
                    assert_cut_at(&f0, SR, &[70, 70 + frames], &case);
                }
            }
        }
    }
}

// Between straight tones a move of half a semitone is a change and one of
// 0.4 is not, at any pitch. A semitone was the threshold, and moves of 0.8
// to 0.98 semitone stayed in: their windows hold two notes as a semitone's
// do, and spike. (A clean track's step, in one frame, reads a third over
// its size; through the tracker's smear, every move of 0.7 and more is cut:
// the end-to-end tests in `vocara_services` hold that.)
#[test]
fn a_straight_move_is_a_change_from_half_a_semitone_at_any_pitch() {
    // Every fifth quarter semitone over six octaves: each quarter's offset
    // from the semitone (where the f32 rounding of the Hz differs) comes
    // round, and the rule's fits keep the run short.
    for quarter in (-144..=144).step_by(5) {
        let base = f64::from(quarter) / 4.0;
        for way in [1.0, -1.0] {
            for (moved, change) in [
                (0.25, false),
                (0.4, false),
                (0.5, true),
                (0.75, true),
                (0.8, true),
                (0.9, true),
                (0.98, true),
                (1.0, true),
                (1.5, true),
            ] {
                let f0: Vec<f32> = (0..120)
                    .map(|fr| hz(base + if fr < 60 { 0.0 } else { way * moved }))
                    .collect();
                let case = format!("{} st from {base}", way * moved);
                if change {
                    assert_cut_at(&f0, SR, &[60], &case);
                } else {
                    assert_eq!(changes_at(&f0, SR), Vec::<usize>::new(), "{case}");
                }
            }
        }
    }
}

// The rule's spans are times, not frames: at 44.1 and 96 kHz (the app's
// 512-sample hop, 11.6 and 5.3 ms frames) it cuts as at 48 kHz. On longer
// frames (32 kHz and under) it still cuts a straight move of a semitone,
// and from 11 kHz up never a vibrato, nor a slide but one under a slow,
// light vibrato at 16 kHz and under.
#[test]
fn the_rule_keeps_its_times_at_every_framing() {
    for sample_rate in [44100, 96000] {
        let at = |fr: usize| frames_of(fr as f64 * 1000.0 * 512.0 / 48000.0, sample_rate);
        let (start, total) = (at(70), at(140));
        for (step, extent, rate) in [(1.0, 0.75, 5.5), (1.0, 1.0, 4.5), (2.0, 1.5, 6.5)] {
            for phase in phases(12) {
                let note = |fr: usize| if fr < start { 0.0 } else { step };
                let f0 = sung(sample_rate, note, total, extent, rate, phase);
                let case =
                    format!("{step} st ±{extent} at {rate} Hz at {sample_rate}, phase {phase:.2}");
                assert_cut_at(&f0, sample_rate, &[start], &case);
            }
        }
        for phase in phases(6) {
            let f0 = sung(sample_rate, |_| 0.0, at(160), 1.5, 8.0, phase);
            assert!(changes_at(&f0, sample_rate).is_empty(), "{sample_rate}");
            let (lead, frames) = (at(66), at(56));
            let slide =
                |fr: usize| 3.0 * (fr.saturating_sub(lead).min(frames) as f64 / frames as f64);
            let f0 = sung(sample_rate, slide, frames + 2 * lead, 0.5, 5.5, phase);
            assert!(changes_at(&f0, sample_rate).is_empty(), "{sample_rate}");
        }
    }
    let mut misses = Vec::new();
    for sample_rate in [8000, 11025, 16000, 22050, 32000] {
        let (start, total) = (
            frames_of(1500.0, sample_rate),
            frames_of(3000.0, sample_rate),
        );
        for base in [-12.0, -0.3, 0.0, 7.5] {
            for (moved, change) in [(0.25, false), (1.0, true), (-1.0, true), (2.0, true)] {
                let note = |fr: usize| base + if fr < start { 0.0 } else { moved };
                let f0 = sung(sample_rate, note, total, 0.0, 5.5, 0.0);
                let case = format!("{moved} st at {sample_rate}");
                if change {
                    assert_cut_at(&f0, sample_rate, &[start], &case);
                } else {
                    assert_eq!(changes_at(&f0, sample_rate), Vec::<usize>::new(), "{case}");
                }
            }
        }
        if sample_rate < 11025 {
            // At 8 kHz a frame is 64 ms, and a vibrato of 5.5 Hz or more
            // swings in under three frames: past what the fit can follow (a
            // slide under it is cut at its start).
            continue;
        }
        let rates = [3.0, 4.0, 5.5, 6.5, 8.0];
        for (extent, rate, phase) in vibratos(&[0.25, 0.5, 1.0, 1.5], &rates, 6) {
            let f0 = sung(sample_rate, |_| 0.0, total, extent, rate, phase);
            let at = changes_at(&f0, sample_rate);
            if !at.is_empty() {
                misses.push(format!("±{extent} at {rate} Hz at {sample_rate}: {at:?}"));
            }
            if sample_rate <= 16000 && rate <= 4.0 && rate * extent < 2.0 {
                // On frames of 32 ms a slide under a slow, light vibrato
                // climbs in terraces a few frames long, and is cut at one in
                // some phases (6 to 11 of 96 at 3 to 4 Hz; a limitation
                // `note_changes` states; the app analyses at 48 kHz).
                continue;
            }
            let half = extent / 2.0;
            let lead = frames_of(700.0, sample_rate);
            let frames = frames_of(600.0, sample_rate);
            let slide =
                |fr: usize| 3.0 * (fr.saturating_sub(lead).min(frames) as f64 / frames as f64);
            let f0 = sung(sample_rate, slide, frames + 2 * lead, half, rate, phase);
            let at = changes_at(&f0, sample_rate);
            if !at.is_empty() {
                misses.push(format!(
                    "slide ±{half} at {rate} Hz at {sample_rate}: {at:?}"
                ));
            }
        }
    }
    assert!(
        misses.is_empty(),
        "{} missed:\n{}",
        misses.len(),
        misses.join("\n")
    );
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

// A take's fits are made in runs of 256 frames, those of a take over 2048
// frames shared out over the cores to spare; the live stream makes them a
// frame at a time on one thread. Each fit reads the pitch alone, so a long
// take's changes are the same either way, at the runs' joins too. (On a
// machine with no core to spare this thread makes every run: the rule's own
// test lends it helpers on any. A flat Ring: the steady frames are the
// changes' alone.)
#[test]
fn a_long_takes_fits_over_the_cores_are_the_streams() {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let pitch = random_take(&mut rng, 4700);
    let voiced: Vec<bool> = pitch.iter().map(|p| p.is_some()).collect();
    let changes = note_changes(&pitch, HOP, SR);
    assert!(changes.contains(&true));
    let want = steady_frames_between(&voiced, &changes, timbre_edge_frames(HOP, FFT));
    let ring = vec![-20.0; pitch.len()];
    assert_eq!(steady_frames_of(&pitch, &ring, HOP, FFT, SR), want);
    let mut stream = SteadyStream::new(HOP, FFT, SR);
    let mut got = vec![false; pitch.len()];
    for (fr, &p) in pitch.iter().enumerate() {
        stream.push(p, -20.0, fr, |fr| got[fr] = true);
    }
    stream.finish(|fr| got[fr] = true);
    assert_eq!(got, want);
}

// The live monitor's averages keep the take's rule a frame at a time, on
// any singing: each frame decided once the rule's reach follows it, silence
// or voice, or when the stream finishes (mid-note, as a take's end).
// That reach is how far Live runs behind the voice: 480 ms at 48 kHz. A
// pitch that is no Hz (NaN, zero, negative) is a frame unvoiced, in both.
// The Ring spikes now and then, at a step or anywhere, so that the quick
// runs' frames are cut in some takes. (That a frame reads no further than
// the reach is checked at ten frames of a take, anywhere in it: each runs
// the rule again over the frames in reach.)
#[test]
fn the_live_stream_matches_the_take_on_random_singing() {
    assert_eq!(steady_reach(HOP, FFT, SR), 45);
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut cut_as_quick = 0;
    for sample_rate in [48000, 96000, 44100, 22050] {
        for _ in 0..15 {
            let frames = 200 + rng.below(400);
            let mut pitch = random_take(&mut rng, frames);
            for _ in 0..3 {
                let fr = rng.below(pitch.len());
                pitch[fr] = Some([f64::NAN, 0.0, -220.0][rng.below(3)]);
            }
            let ring: Vec<f64> = (0..pitch.len())
                .map(|fr| {
                    let stepped = fr > 0
                        && pitch[fr]
                            .zip(pitch[fr - 1])
                            .is_some_and(|(a, b)| (a / b).ln().abs() > 0.03);
                    let spike = if stepped || rng.below(40) == 0 {
                        30.0
                    } else {
                        0.0
                    };
                    -20.0 + 4.0 * rng.next() + spike
                })
                .collect();
            let voiced: Vec<bool> = pitch
                .iter()
                .map(|p| p.is_some_and(|hz| hz.is_finite() && hz > 0.0))
                .collect();
            let changes = note_changes(&pitch, HOP, sample_rate);
            let edge = timbre_edge_frames(HOP, FFT);
            let by_changes = steady_frames_between(&voiced, &changes, edge);
            let want = steady_frames_of(&pitch, &ring, HOP, FFT, sample_rate);
            cut_as_quick += (0..want.len())
                .filter(|&fr| by_changes[fr] && !want[fr])
                .count();
            let mut stream = SteadyStream::new(HOP, FFT, sample_rate);
            let mut got = vec![false; pitch.len()];
            for (fr, (&p, &r)) in pitch.iter().zip(&ring).enumerate() {
                stream.push(p, r, fr, |fr| got[fr] = true);
            }
            stream.finish(|fr| got[fr] = true);
            assert_eq!(got, want, "at {sample_rate}");
            // A frame's steadiness reads the frames within the reach alone.
            let reach = steady_reach(HOP, FFT, sample_rate);
            for _ in 0..10 {
                let fr = rng.below(pitch.len());
                let from = fr.saturating_sub(reach);
                let to = (fr + reach + 1).min(pitch.len());
                let local =
                    steady_frames_of(&pitch[from..to], &ring[from..to], HOP, FFT, sample_rate);
                assert_eq!(local[fr - from], want[fr], "frame {fr} at {sample_rate}");
            }
        }
    }
    assert!(cut_as_quick > 0, "no frame was cut as a quick run's");
}

/// A held note's Ring in [`quick_run`], in dB.
const NOTE_RING: f64 = -20.0;

/// Quick notes as an analysis reads them ([`quick_run`]).
struct QuickRun {
    pitch: Vec<Option<f64>>,
    ring: Vec<f64>,
    /// Each note's own frames: those whose window holds it alone.
    notes: Vec<Range<usize>>,
}

/// A run of quick notes of `note_ms`, stepping `step` semitones up and back
/// from A4, between two held notes, as the tracker reads it (each step
/// smeared over two frames), with each frame's Ring: [`NOTE_RING`] on a
/// note, and 35 dB more on the frames whose window holds two notes (the two
/// smeared and the one before them), as a step reads.
fn quick_run(note_ms: f64, step: f64, notes: usize) -> QuickRun {
    let note = frames_of(note_ms, SR);
    let held = 0..39;
    let (mut semitones, mut own) = (vec![0.0; 40], vec![held]);
    let mut from = 0.0;
    for i in 0..=notes {
        let level = if i % 2 == 0 { step } else { 0.0 };
        // The last note is held.
        let frames = if i < notes { note - 2 } else { 40 };
        semitones.extend([
            from + (level - from) / 3.0,
            from + 2.0 * (level - from) / 3.0,
        ]);
        let start = semitones.len();
        semitones.extend(std::iter::repeat_n(level, frames));
        // Its last frame's window holds the next note as well.
        let end = semitones.len();
        own.push(start..if i < notes { end - 1 } else { end });
        from = level;
    }
    let mut ring = vec![NOTE_RING + 35.0; semitones.len()];
    for note in &own {
        ring[note.clone()].fill(NOTE_RING);
    }
    let pitch = semitones.iter().map(|&s| Some(f64::from(hz(s)))).collect();
    QuickRun {
        pitch,
        ring,
        notes: own,
    }
}

// In a run of quick notes the rule's readings (128 ms either side) span two
// or three notes, a fit beside a change reads the next one too, and some
// changes are left in: their two-note windows spike the Ring by up to
// 40 dB. Where a frame's Ring stands out from its neighbours' and a short
// reading reads the step, the frame is cut: no steady frame spikes, and
// each note keeps the steady frames whose windows hold it alone, but for one
// at most (four to seven of a quick note's here). Ring alone is no sign: a
// held note whose Ring swings by 30 dB (its partials crossing the band)
// keeps its frames under an ordinary vibrato.
#[test]
fn a_quick_runs_spikes_are_cut_and_no_note_is_lost() {
    let edge = timbre_edge_frames(HOP, FFT);
    let mut left_by_the_changes = 0;
    for (note_ms, step) in [(80.0, 2.0), (90.0, -2.0), (100.0, 3.0), (110.0, 1.0)] {
        let run = quick_run(note_ms, step, 9);
        let voiced = vec![true; run.pitch.len()];
        let changes = note_changes(&run.pitch, HOP, SR);
        let by_changes = steady_frames_between(&voiced, &changes, edge);
        let steady = steady_frames_of(&run.pitch, &run.ring, HOP, FFT, SR);
        let spikes = |steady: &[bool]| -> Vec<usize> {
            (0..steady.len())
                .filter(|&fr| steady[fr] && run.ring[fr] > NOTE_RING)
                .collect()
        };
        left_by_the_changes += spikes(&by_changes).len();
        assert_eq!(spikes(&steady), [0; 0], "{note_ms} ms, {step}");
        for note in &run.notes {
            let kept = |steady: &[bool]| steady[note.clone()].iter().filter(|&&s| s).count();
            let (kept, of) = (kept(&steady), kept(&by_changes));
            assert!(
                kept + 1 >= of && (kept > 0 || of == 0),
                "{note_ms} ms, {step}: the note at {note:?} keeps {kept} of its {of} frames"
            );
        }
    }
    assert!(left_by_the_changes > 0, "the changes alone leave some in");
    // A held note under a vibrato, its Ring swinging by 30 dB.
    for extent in [0.0, 0.25, 0.5] {
        for phase in phases(4) {
            let f0 = sung(SR, |_| 0.0, 200, extent, 5.5, phase);
            let pitch = pitch_of(&f0);
            let ring: Vec<f64> = (0..f0.len())
                .map(|fr| -20.0 + 15.0 * (fr as f64 * 0.9 + phase).sin())
                .collect();
            let voiced = vec![true; pitch.len()];
            let by_changes = steady_frames_between(&voiced, &note_changes(&pitch, HOP, SR), edge);
            assert_eq!(
                steady_frames_of(&pitch, &ring, HOP, FFT, SR),
                by_changes,
                "±{extent} at {phase}"
            );
        }
    }
}

// Half a cycle of a wide or fast vibrato steps as far as a quick run's note
// change, in as many frames, and the short reading read a step at some two
// frames in five of a held note: only its Ring kept them. A Ring that swings
// with the vibrato, twice a cycle (a partial crossing the band's edge each
// way), lost a quarter to a third of the note's frames. One note under a
// vibrato fits those frames better than two notes do, and none is lost.
#[test]
fn a_held_note_keeps_its_frames_however_its_vibrato_swings_its_ring() {
    let edge = timbre_edge_frames(HOP, FFT);
    for rate in [6.0, 6.5, 7.0] {
        for extent in [0.5, 1.0, 1.5] {
            for phase in phases(2) {
                let pitch = pitch_of(&sung(SR, |_| 0.0, 120, extent, rate, phase));
                let voiced = vec![true; pitch.len()];
                let by_changes =
                    steady_frames_between(&voiced, &note_changes(&pitch, HOP, SR), edge);
                for (db, ring_phase) in [(10.0, 0.3), (20.0, 1.9)] {
                    let ring: Vec<f64> = (0..pitch.len())
                        .map(|fr| {
                            let secs = fr as f64 * HOP as f64 / SR as f64;
                            let swing = 2.0 * (2.0 * PI * rate * secs + phase) + ring_phase;
                            -20.0 + db * swing.sin()
                        })
                        .collect();
                    let steady = steady_frames_of(&pitch, &ring, HOP, FFT, SR);
                    let lost = (0..pitch.len())
                        .filter(|&fr| by_changes[fr] && !steady[fr])
                        .count();
                    assert_eq!(
                        lost, 0,
                        "±{extent} at {rate} Hz, phase {phase:.2}, Ring ±{db} dB"
                    );
                }
            }
        }
    }
}
