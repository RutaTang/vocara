//! The Timbre analysis's note changes end to end: sung phrases synthesized
//! at 48 kHz ([`super::sung`]), run through the take's analysis and Live's
//! as the app runs them (the real tracker, its smoothing and the rule), and
//! judged on the symptom the cut exists for. A frame whose window holds two
//! notes reads garbage (Ring jumps some 35 dB): none may be steady, no
//! steady frame may spike, and the notes keep their own frames.
//!
//! The thresholds are the rule's measured behaviour with a margin: a
//! change costs each note at most [`AT_A_CHANGE`] frames beside it (up to
//! eight measured on these kinds), and the other bounds sit at least half
//! as much again above the most measured, on these phrases and on some
//! 2800 more of the same kinds. They were measured on Linux x86-64; CI
//! runs on macOS, whose libm can round the synthesis's sines and powers
//! differently in the last bit. To see what a difference that small
//! moves, every phrase here was also run with noise 100 and 120 dB down
//! added to its samples, far above the last bit of a sample: every
//! verdict counted the same but the quick runs', whose spiking and
//! two-note frames moved by up to two ([`QUICK_RUN_LARGE_SPIKES`]).

use std::f64::consts::PI;

use vocara_model::models::voice_metrics::steady_frames_of;

use super::sung::{judge, live, take, Analysed, Phrase, Rng, Timbre, Truth, Verdict, HOP, WIN};

/// The most frames of a note a change may cost beside it: the frames whose
/// windows reach the step (four), the cut's own reach past them (four),
/// and two for the tracker's smear.
const AT_A_CHANGE: usize = 10;

/// The take's verdict and Live's on one phrase.
fn verdicts(p: &Phrase) -> (Verdict, Verdict) {
    let samples = p.samples();
    let truth = p.truth();
    let t = take(&samples);
    let l = live(&samples, |f| f.f0_raw);
    (judge(&truth, &t), judge(&truth, &l))
}

/// What a phrase's two verdicts may show and still hold, beyond what none
/// may: a steady frame that spikes, a note gone, more than [`AT_A_CHANGE`]
/// frames of a note lost beside a change.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    /// Steady frames whose window holds two notes (none spiking).
    two_notes: usize,
    /// Frames of the phrase lost away from any change.
    stray: usize,
}

/// Every two-note frame out, every other frame kept.
const EXACT: Bounds = Bounds {
    two_notes: 0,
    stray: 0,
};

/// The frames a glitch of the tracker's may cost at a phrase's start or
/// end, past the edge every phrase loses there: the tracker can read the
/// first or last frame a third of a semitone off the note (at 660 Hz, or
/// at 196 Hz in Live), and a fit with three or four frames on that side
/// reads a change there. Up to eight frames, measured.
const AT_AN_END: usize = 12;

/// What a phrase of steps under a vibrato `extent` semitones wide may
/// show (1800 phrases of steps of 1 to 3 semitones, at 220, 440 and
/// 660 Hz, at five rates and eight phases, measured through both analyses):
/// under a vibrato of a semitone or wider, a step that falls on the
/// vibrato's swing the other way can leave up to six steady frames (nine
/// at ±1.5) whose windows hold two notes, none spiking (of 1080 more such
/// phrases, one spikes: a frame of Live's, its H1−H2 3.3 dB off), and the
/// fit can read a change mid-note, losing up to ten frames of a held note
/// (46 at ±1.5, at 660 Hz; 38 in Live). A narrower one leaves none in on
/// the phrases here; of 3840 changes more under ±0.75, nine left up to three
/// frames, none spiking.
fn under_a_vibrato(extent: f64) -> Bounds {
    if extent > 1.0 {
        Bounds {
            two_notes: 14,
            stray: 69,
        }
    } else if extent >= 1.0 {
        Bounds {
            two_notes: 9,
            stray: 15,
        }
    } else {
        Bounds {
            two_notes: 0,
            stray: AT_AN_END,
        }
    }
}

/// The cases whose verdicts miss: a test checks all its cases, then fails
/// once, listing every miss.
#[derive(Default)]
struct Misses(Vec<String>);

impl Misses {
    /// Checks that the take's verdict and Live's hold on `p` within `b`.
    fn check(&mut self, p: &Phrase, b: Bounds, case: &str) {
        let (t, l) = verdicts(p);
        for (which, v) in [("take", t), ("Live", l)] {
            if !v.holds(b.two_notes, b.stray, AT_A_CHANGE) {
                self.0.push(format!("{which}, {case}: {v:?}"));
            }
        }
    }

    fn assert_none(self) {
        assert!(
            self.0.is_empty(),
            "{} missed:\n{}",
            self.0.len(),
            self.0.join("\n")
        );
    }
}

/// Notes of these lengths (ms) alternating between the base and `step`.
fn steps(p: &mut Phrase, step: f64, lens: &[f64], change: impl Fn(&mut Phrase, f64)) {
    p.rest(300.0);
    for (i, &ms) in lens.iter().enumerate() {
        if i > 0 {
            change(p, if i % 2 == 1 { step } else { 0.0 });
        }
        p.hold(ms);
    }
    p.rest(300.0);
}

const LENS: [f64; 5] = [410.0, 455.0, 380.0, 430.0, 470.0];

// V's rule, fed the take's smoothed pitch, missed a third to a half of
// semitone steps under an ordinary vibrato: the frames across the step
// stayed steady and Ring spiked some 35 dB in the curve and the averages.
// Steps of 1 to 3 semitones, up and down, under a vibrato up to ±1.5, at a
// low, a middle and a high voice's pitch, in both timbres, in the take and
// Live alike: no steady frame spikes, and under a vibrato up to ±0.75
// every frame that holds two notes is out ([`under_a_vibrato`]). (Every
// other phrase of the grid: each step and vibrato at one or two of the
// pitches, its four changes each at another point of the vibrato.)
#[test]
fn a_step_under_a_vibrato_leaves_no_spike_steady() {
    let mut misses = Misses::default();
    let mut rng = Rng(0x5eed_0001);
    let mut phrases = 0;
    let cases: [(f64, &[f64]); 3] = [
        (1.0, &[0.0, 0.25, 0.5, 0.75, 1.0]),
        (2.0, &[0.5, 1.0, 1.5]),
        (3.0, &[0.5, 1.0]),
    ];
    for (step, extents) in cases {
        for &extent in extents {
            for (i, base) in [220.0, 440.0, 660.0].into_iter().enumerate() {
                let timbre = if i % 2 == 0 {
                    Timbre::Voice
                } else {
                    Timbre::Plain
                };
                let rate = rng.range(4.5, 6.5);
                let phase = rng.range(0.0, 2.0 * PI);
                let way = if rng.next() < 0.5 { 1.0 } else { -1.0 };
                phrases += 1;
                if phrases % 2 == 0 {
                    continue;
                }
                let mut p = Phrase::new(base, timbre).vibrato(rate, extent, phase);
                steps(&mut p, way * step, &LENS, |p, to| {
                    p.step(to);
                });
                let case = format!("{} st ±{extent} at {rate:.2} Hz from {base} Hz", way * step);
                misses.check(&p, under_a_vibrato(extent), &case);
            }
        }
    }
    // And the two phrases measured nearest the bounds at ±1.5: one that
    // loses 46 frames of its notes, and one that leaves nine two-note
    // frames in.
    for (base, step, rate, phase) in [
        (660.0, -2.0, 6.5, 0.5 * PI + 0.3),
        (220.0, 1.0, 6.0, 1.5 * PI + 0.3),
    ] {
        let mut p = Phrase::new(base, Timbre::Voice).vibrato(rate, 1.5, phase);
        steps(&mut p, step, &SEVEN, |p, to| {
            p.step(to);
        });
        let case = format!("{step} st ±1.5 at {rate} Hz, phase {phase:.2}, from {base} Hz");
        misses.check(&p, under_a_vibrato(1.5), &case);
    }
    misses.assert_none();
}

/// The notes of the phrases under a wide vibrato: seven, as in the corpus
/// the bounds were measured on.
const SEVEN: [f64; 7] = [410.0, 455.0, 380.0, 430.0, 470.0, 400.0, 445.0];

// Under a vibrato of ±1.5 a fit on the vibrato's flank traded its ramp
// against the swing and read a move of most of a semitone mid-note: these
// phrases at 220 Hz lost 8 to 21 frames of their notes' middles, away from
// any change. A change must now move its level by nearly half the
// vibrato's swing as well, which a step does.
#[test]
fn a_wide_vibrato_keeps_its_notes_middles() {
    let mut misses = Misses::default();
    for (step, phase) in [(3.0, 0.3), (3.0, PI + 0.3), (-2.0, 0.3), (-2.0, PI + 0.3)] {
        let mut p = Phrase::new(220.0, Timbre::Voice).vibrato(6.5, 1.5, phase);
        steps(&mut p, step, &SEVEN, |p, to| {
            p.step(to);
        });
        let b = Bounds {
            two_notes: under_a_vibrato(1.5).two_notes,
            stray: AT_AN_END,
        };
        let case = format!("{step} st, ±1.5 at 6.5 Hz, phase {phase:.2}");
        misses.check(&p, b, &case);
    }
    misses.assert_none();
}

// A straight move between 0.7 and 1 semitone held two notes in its
// windows as a semitone's does and spiked as high, but a semitone was the
// threshold: they all stayed in. At six pitches, in both timbres: 0.7 and
// 1 semitone at each, and one of the moves between, each up and back.
#[test]
fn a_straight_move_of_seven_tenths_of_a_semitone_or_more_is_cut() {
    let mut misses = Misses::default();
    for (i, base) in [196.0, 247.0, 330.0, 392.0, 440.0, 523.0]
        .into_iter()
        .enumerate()
    {
        for (j, moved) in [0.7, [0.8, 0.9, 0.98][i % 3], 1.0].into_iter().enumerate() {
            let timbre = if (i + j) % 2 == 0 {
                Timbre::Voice
            } else {
                Timbre::Plain
            };
            let mut p = Phrase::new(base, timbre);
            steps(&mut p, moved, &LENS[..3], |p, to| {
                p.step(to);
            });
            let b = Bounds {
                two_notes: 0,
                stray: AT_AN_END,
            };
            misses.check(&p, b, &format!("{moved} st from {base} Hz"));
        }
    }
    misses.assert_none();
}

// Scales and arpeggios of 150 to 300 ms notes: each change is cut, and
// the notes between keep their frames but for a few (up to ten in a
// phrase, measured over 256 figures; the bound allows 15). Of each length
// and vibrato, the scale or the arpeggio, in turn.
#[test]
fn scales_and_arpeggios_are_cut_at_every_change() {
    let mut misses = Misses::default();
    let scale = [0.0, 2.0, 4.0, 5.0, 7.0, 5.0, 4.0, 2.0, 0.0];
    let arpeggio = [0.0, 4.0, 7.0, 12.0, 7.0, 4.0, 0.0];
    let mut rng = Rng(0x5eed_0002);
    let mut figures = 0;
    for (degrees, base) in [(&scale[..], 220.0), (&arpeggio[..], 440.0)] {
        for ms in [150.0, 200.0, 250.0, 300.0] {
            for extent in [0.0, 0.25, 0.5] {
                let rate = rng.range(4.5, 6.5);
                figures += 1;
                if (figures + usize::from(base > 300.0)) % 2 == 1 {
                    continue;
                }
                let mut p = Phrase::new(base, Timbre::Voice).vibrato(rate, extent, 1.3);
                p.rest(300.0).hold(400.0);
                for (i, &d) in degrees.iter().enumerate().skip(1) {
                    p.step(d);
                    p.hold(if i + 1 == degrees.len() { 500.0 } else { ms });
                }
                p.rest(300.0);
                let case = format!(
                    "{} notes of {ms} ms, ±{extent} at {rate:.2} Hz",
                    degrees.len()
                );
                misses.check(
                    &p,
                    Bounds {
                        two_notes: 0,
                        stray: 15,
                    },
                    &case,
                );
            }
        }
    }
    misses.assert_none();
}

// A glide between two notes is a change spread over its time. One of
// 20 ms is cut as a step is, and one of 40 ms that moves two semitones or
// more. Longer glides, and a semitone over 40 ms, are often left in:
// measured over 180 phrases at 220 and 523 Hz, of the changes by glides of
// 40, 75, 110 and 150 ms, 198 of 216, 125 of 144, 75 of 144 and 67 of 72
// are cleared (V's rule: 170, 25, 0 and 0), and the frames left in spike
// up to 12 dB, a third of a step's spike. A note can lose up to 13 frames
// away from a glide (the bound allows 20). Each glide at one of two
// pitches and in one timbre, in turn.
#[test]
fn a_quick_glide_between_notes_is_cut() {
    let mut misses = Misses::default();
    let glides = [
        (20.0, 1.0, 0.0),
        (20.0, 2.0, 0.25),
        (20.0, 3.0, 0.5),
        (20.0, -1.0, 0.5),
        (20.0, -2.0, 0.5),
        (40.0, 2.0, 0.25),
        (40.0, 3.0, 0.5),
        (40.0, -2.0, 0.5),
        (40.0, -3.0, 0.0),
    ];
    for (i, (glide, step, extent)) in glides.into_iter().enumerate() {
        let base = [523.0, 220.0][i / 2 % 2];
        let timbre = if i % 2 == 0 {
            Timbre::Voice
        } else {
            Timbre::Plain
        };
        let mut p = Phrase::new(base, timbre).vibrato(5.5, extent, 0.7);
        steps(&mut p, step, &LENS, |p, to| {
            p.glide(to, glide);
        });
        let case = format!("{step} st over {glide} ms, ±{extent}, from {base} Hz");
        misses.check(
            &p,
            Bounds {
                two_notes: 0,
                stray: 20,
            },
            &case,
        );
    }
    misses.assert_none();
}

// A change 60 to 150 ms after the voice starts, or as long before it
// stops, and one beside a short breathy dropout or a tracker's octave
// slip: each still cut.
#[test]
fn a_change_near_an_onset_a_release_a_dropout_or_a_slip_is_cut() {
    let mut misses = Misses::default();
    for (i, ms) in [60.0, 100.0, 150.0].into_iter().enumerate() {
        let timbre = if i % 2 == 0 {
            Timbre::Voice
        } else {
            Timbre::Plain
        };
        let mut p = Phrase::new(440.0, timbre).vibrato(5.5, 0.5, 0.2);
        p.rest(300.0).hold(ms).step(1.0).hold(500.0).rest(300.0);
        misses.check(&p, EXACT, &format!("{ms} ms after the onset"));
        let mut p = Phrase::new(440.0, timbre).vibrato(5.5, 0.5, 0.2);
        p.rest(300.0).hold(500.0).step(1.0).hold(ms).rest(300.0);
        misses.check(&p, EXACT, &format!("{ms} ms before the release"));
    }
    for offset in [-80.0, -30.0, 30.0, 80.0] {
        let mut p = Phrase::new(440.0, Timbre::Voice).vibrato(5.5, 0.5, 0.5);
        p.rest(300.0);
        if offset < 0.0 {
            p.hold(500.0 + offset)
                .dropout(25.0)
                .hold(-offset - 25.0)
                .step(1.0)
                .hold(500.0);
        } else {
            p.hold(500.0)
                .step(1.0)
                .hold(offset)
                .dropout(25.0)
                .hold(500.0 - offset);
        }
        p.rest(300.0);
        misses.check(&p, EXACT, &format!("a dropout {offset} ms from the change"));
        let mut p = Phrase::new(220.0, Timbre::Voice).vibrato(5.5, 0.5, 0.5);
        p.rest(300.0);
        if offset < 0.0 {
            p.hold(500.0 + offset)
                .octave_slip(40.0)
                .hold(-offset - 40.0)
                .step(2.0)
                .hold(500.0);
        } else {
            p.hold(500.0)
                .step(2.0)
                .hold(offset)
                .octave_slip(40.0)
                .hold(500.0 - offset);
        }
        p.rest(300.0);
        misses.check(
            &p,
            EXACT,
            &format!("an octave slip {offset} ms from the change"),
        );
    }
    misses.assert_none();
}

// What is no change keeps its frames: a vibrato alone up to ±1.5 at 3 to
// 8 Hz, a slide of 2 or 3 semitones over 600 ms under a vibrato, and a held
// note with up to ±30 cents of jitter. All but a few, measured: a vibrato
// of ±1.5 has lost up to seven frames of a two-second note, ±30 cents of
// jitter under a vibrato up to 32; ±20 cents or less, and a slide, none.
#[test]
fn a_vibrato_a_slide_and_jitter_keep_their_frames() {
    let mut misses = Misses::default();
    for (extent, rate) in [(0.5, 3.0), (1.0, 4.0), (1.5, 5.5), (1.0, 7.0), (1.5, 8.0)] {
        let mut p = Phrase::new(440.0, Timbre::Voice).vibrato(rate, extent, 0.9);
        p.rest(300.0).hold(2000.0).rest(300.0);
        let b = Bounds {
            two_notes: 0,
            stray: if extent > 1.0 { 16 } else { AT_AN_END },
        };
        misses.check(&p, b, &format!("±{extent} at {rate} Hz"));
    }
    for (span, extent, rate) in [(2.0, 0.0, 5.5), (3.0, 0.5, 4.5), (-3.0, 0.75, 6.5)] {
        let mut p = Phrase::new(220.0, Timbre::Voice).vibrato(rate, extent, 0.4);
        p.rest(300.0)
            .hold(700.0)
            .slide(span, 600.0)
            .hold(700.0)
            .rest(300.0);
        misses.check(&p, EXACT, &format!("a slide of {span} st, ±{extent}"));
    }
    for (cents, seed) in [(10.0, 1), (20.0, 2), (30.0, 3)] {
        let mut p = Phrase::new(330.0, Timbre::Voice)
            .vibrato(5.5, 0.5, 0.3)
            .jitter(cents, seed);
        p.rest(300.0).hold(2000.0).rest(300.0);
        let b = Bounds {
            two_notes: 0,
            stray: if cents > 20.0 { 48 } else { AT_AN_END },
        };
        misses.check(&p, b, &format!("±{cents} cents of jitter"));
    }
    misses.assert_none();
}

/// A random phrase: notes held, stepped or glided between, slides,
/// dropouts and rests, under a vibrato.
fn random_phrase(rng: &mut Rng) -> Phrase {
    let base = [196.0, 262.0, 349.0, 440.0, 587.0][(rng.next() * 5.0) as usize % 5];
    let timbre = if rng.next() < 0.5 {
        Timbre::Voice
    } else {
        Timbre::Plain
    };
    let extent = [0.0, 0.25, 0.5, 1.0][(rng.next() * 4.0) as usize % 4];
    let mut p = Phrase::new(base, timbre)
        .vibrato(rng.range(4.0, 7.0), extent, rng.range(0.0, 2.0 * PI))
        .jitter(rng.range(0.0, 20.0), rng.0);
    p.rest(200.0);
    let mut level = 0.0;
    for _ in 0..8 {
        level += rng.range(-3.0, 3.0);
        match (rng.next() * 6.0) as usize {
            0 => {
                p.rest(rng.range(50.0, 300.0));
            }
            1 => {
                p.glide(level, rng.range(20.0, 120.0));
            }
            2 => {
                p.slide(level, rng.range(300.0, 600.0));
            }
            3 => {
                p.dropout(rng.range(5.0, 25.0));
            }
            _ => {
                p.step(level);
            }
        }
        p.hold(rng.range(150.0, 600.0));
    }
    p.rest(200.0);
    p
}

/// A run of sixteen quick notes of `lo` to `hi` ms at 330 Hz, each a
/// semitone or two from the last and within three of the first, between
/// two held notes.
fn quick_run(timbre: Timbre, lo: f64, hi: f64, extent: f64, seed: u64) -> Phrase {
    let mut rng = Rng(seed * 7919);
    let mut p = Phrase::new(330.0, timbre).vibrato(5.5, extent, 0.1);
    p.rest(300.0).hold(300.0);
    let mut level = 0.0f64;
    for _ in 0..16 {
        let size = if rng.next() < 0.5 { 1.0 } else { 2.0 };
        let way = if level > 3.0 || (level > -3.0 && rng.next() < 0.5) {
            -1.0
        } else {
            1.0
        };
        level += way * size;
        p.step(level).hold(rng.range(lo, hi));
    }
    p.hold(300.0).rest(300.0);
    p
}

/// The most steady frames of [`a_quick_runs_large_spikes_are_cut`]'s runs
/// that may spike by more than 10 dB: 46 measured (44 to 46 with noise
/// 100 dB down added), against 206 before quick runs were read for.
const QUICK_RUN_LARGE_SPIKES: usize = 80;

// In a run of notes of 80 to 120 ms the rule reads each note 128 ms either
// side of a change, across two or three notes: a fit beside a change reads
// the next one too and misses less, and a third to two thirds of the
// changes were left in, their two-note frames spiking the Ring by up to
// 40 dB. A frame whose Ring stands out from its neighbours' by 10 dB,
// where a short reading of the pitch reads a step, is cut now. Not every
// two-note frame is (one whose Ring does not stand out, or whose step the
// short reading misses, stays): in eight such runs, through the take and
// Live, the frames spiking by more than 10 dB fall from 206 to 46, the
// largest spike from 39.6 dB to 21.6, and no frame away from a change is
// lost.
#[test]
fn a_quick_runs_large_spikes_are_cut() {
    let (mut large, mut misses) = (0, Misses::default());
    for timbre in [Timbre::Plain, Timbre::Voice] {
        for extent in [0.0, 0.3] {
            for seed in [3, 4] {
                let p = quick_run(timbre, 80.0, 120.0, extent, seed);
                let (truth, samples) = (p.truth(), p.samples());
                let analyses = [
                    ("take", take(&samples)),
                    ("Live", live(&samples, |f| f.f0_raw)),
                ];
                for (which, a) in analyses {
                    let v = judge(&truth, &a);
                    large += v.spikes.iter().filter(|s| s.1 > 10.0).count();
                    if v.stray.len() > AT_AN_END {
                        let case = format!("{timbre:?}, ±{extent}, seed {seed}");
                        misses.0.push(format!("{which}, {case}: {v:?}"));
                    }
                }
            }
        }
    }
    misses.assert_none();
    assert!(
        large <= QUICK_RUN_LARGE_SPIKES,
        "{large} steady frames spike by more than 10 dB"
    );
}

// The live monitor keeps the take's rule a frame at a time: on random
// singing through Live's own analysis, its steady frames are the rule's on
// Live's own frames (their pitch and Ring), exactly. And Live's frames are
// the take's, near enough that the two agree on all but a few frames in a
// hundred (the two analyses voice a frame or two differently at a note's
// ends).
#[test]
fn live_keeps_the_takes_steady_frames_on_random_singing() {
    let mut rng = Rng(0x5eed_0003);
    let (mut agree, mut frames) = (0usize, 0usize);
    for _ in 0..6 {
        let samples = random_phrase(&mut rng).samples();
        let l = live(&samples, |f| f.f0_raw);
        let want = steady_frames_of(&l.pitch, &l.ring, HOP as i64, WIN as i64, 48000);
        assert_eq!(l.steady, want);
        let t = take(&samples);
        let n = t.steady.len().min(l.steady.len());
        agree += (0..n).filter(|&fr| t.steady[fr] == l.steady[fr]).count();
        frames += n;
    }
    assert!(
        agree * 100 >= frames * 97,
        "{agree} of {frames} frames agree"
    );
}

// The judge reads each note's range from the note's own frames (those
// whose window holds it alone). A note shorter than a window has none, and
// the last such has no range at all: judging a steady frame beside it read
// past the ranges' end and panicked.
#[test]
fn the_judge_reads_a_note_with_no_frame_of_its_own() {
    let frames = 12;
    let truth = Truth {
        span: vec![0.0; frames],
        pure: (0..frames).map(|fr| (fr < 8).then_some(0)).collect(),
        near: (0..frames).map(|fr| Some(usize::from(fr >= 8))).collect(),
        excused: vec![false; frames],
    };
    let a = Analysed {
        voiced: vec![true; frames],
        pitch: vec![Some(440.0); frames],
        steady: vec![true; frames],
        ring: (0..frames)
            .map(|fr| if fr < 8 { -20.0 } else { 10.0 })
            .collect(),
        h1h2: vec![5.0; frames],
    };
    let v = judge(&truth, &a);
    // The second note's frames, with no range of their own, are not judged.
    assert!(v.spikes.is_empty(), "{v:?}");
    assert_eq!(v.notes_gone, 0);
}
