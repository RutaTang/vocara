//! The centre line of a take's pitch: a vibrato's frames at the centre it
//! swings round, every other frame at its own pitch.
//!
//! The pitches are made by hand, in MIDI semitones, on the production
//! framing (93.75 frames a second): a note starts and ends in silence, and
//! takes 60 ms over a move, as a voice does.

use std::f64::consts::PI;

use vocara_model::models::note_centre::{CentreLine, MAX_NOTE_GAP};
use vocara_model::models::voice_metrics::{
    analyze_voice_profile, VoiceMetrics, VoiceProfileOptions,
};

const FRAMES_PER_SECOND: f64 = 48000.0 / 512.0;

/// The metrics of a take singing `midi` (NaN is unvoiced).
fn singing(midi: &[f64]) -> VoiceMetrics {
    let n = midi.len();
    let hz = |m: &f64| (440.0 * 2f64.powf((m - 69.0) / 12.0)) as f32;
    let nan = vec![f32::NAN; n];
    VoiceMetrics {
        frames: n,
        hop: 512,
        fft_size: 2048,
        sample_rate: 48000,
        ring: vec![0.0; n],
        tilt: vec![0.0; n],
        cpp: vec![0.0; n],
        loudness: vec![-20.0; n],
        steady: None,
        active: midi.iter().map(|m| u8::from(m.is_finite())).collect(),
        f0: midi.iter().map(hz).collect(),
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

fn centre_of(midi: &[f64]) -> CentreLine {
    CentreLine::of(&singing(midi), MAX_NOTE_GAP)
}

/// `midi` with a vibrato of `extent` semitones either way, `hz` times a
/// second.
fn with_vibrato(midi: &[f64], extent: f64, hz: f64) -> Vec<f64> {
    midi.iter()
        .enumerate()
        .map(|(i, m)| m + extent * (2.0 * PI * hz * i as f64 / FRAMES_PER_SECOND).sin())
        .collect()
}

/// Notes of `(semitones, frames)`, joined by moves of `glide` frames, which
/// are the start of the note moved to.
fn melody(notes: &[(f64, usize)], glide: usize) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    for &(midi, frames) in notes {
        let from = out.last().copied().unwrap_or(midi);
        out.extend((0..frames).map(|i| {
            let there = ((i + 1) as f64 / (glide + 1) as f64).min(1.0);
            from + (midi - from) * (0.5 - 0.5 * (PI * there).cos())
        }));
    }
    out
}

/// Every frame of `midi` reads its own pitch, as `f32` Hz keeps it.
fn assert_untouched(midi: &[f64], what: &str) {
    let line = centre_of(midi);
    for (fr, (&is, &was)) in line.midi.iter().zip(midi).enumerate() {
        assert!(!line.vibrato[fr], "{what}: frame {fr} is in no vibrato");
        assert!(
            (is.is_nan() && was.is_nan()) || (is - was).abs() < 1e-5,
            "{what}: frame {fr} at {is}, sung at {was}"
        );
    }
}

/// Three seconds held, at every size, rate and place between two semitones:
/// all of it at its centre, from its first frame to its last. The slow ones
/// that go between two semitones, from their first frame, were cut into notes.
#[test]
fn a_held_vibrato_is_at_its_centre_throughout() {
    for extent in [0.2, 0.4, 0.6, 0.8, 1.0, 1.25, 1.5] {
        for hz in [3.6, 4.0, 4.5, 5.0, 5.5, 6.0, 7.0, 8.0] {
            for off in [0.0, 0.2, 0.4, 0.5] {
                let mut midi = vec![f64::NAN; 20];
                midi.extend(with_vibrato(&vec![60.0 + off; 281], extent, hz));
                midi.extend([f64::NAN; 20]);
                let line = centre_of(&midi);
                for fr in 20..301 {
                    let away = (line.midi[fr] - 60.0 - off).abs();
                    let what = format!("±{extent} at {hz} Hz, {off} off, frame {fr}");
                    assert!(line.vibrato[fr], "{what}: in no vibrato");
                    assert!(away < 0.1 + 0.05 * extent, "{what}: {away} away");
                }
                assert!(line.midi[..20].iter().all(|m| m.is_nan()));
                assert!(line.midi[301..].iter().all(|m| m.is_nan()));
            }
        }
    }
}

/// A take from an old library can be of 22 to 32 kHz: few frames see a cycle
/// of its vibrato, and their median cuts the ends off each. A wide one looked
/// to stay on two notes as a trill does. One that does stay is still a trill.
#[test]
fn a_vibrato_that_few_frames_see_is_one_note() {
    // As the analysis smooths a pitch.
    let median = |midi: &[f64]| -> Vec<f64> {
        let of = |at: usize| {
            let mut near = midi[at.saturating_sub(2)..(at + 3).min(midi.len())].to_vec();
            near.sort_by(f64::total_cmp);
            near[near.len() / 2]
        };
        (0..midi.len()).map(of).collect()
    };
    for sample_rate in [22_050, 24_000, 32_000] {
        let frames_per_second = sample_rate as f64 / 512.0;
        let line = |swing: &dyn Fn(f64) -> f64| {
            let frames = 0..(3.0 * frames_per_second) as usize;
            let midi: Vec<f64> = frames
                .map(|i| swing(i as f64 / frames_per_second))
                .collect();
            let mut metrics = singing(&median(&midi));
            metrics.sample_rate = sample_rate;
            CentreLine::of(&metrics, MAX_NOTE_GAP)
        };
        for hz in [3.6, 4.0, 4.5, 5.0, 5.5, 6.0, 6.5] {
            for extent in [0.5, 1.0, 1.5] {
                let line = line(&|t| 60.0 + extent * (2.0 * PI * hz * t).sin());
                // The turn at either end is as good as not there.
                for fr in 5..line.midi.len() - 5 {
                    let midi = line.midi[fr];
                    let what = format!("±{extent} at {hz} Hz of {sample_rate}, frame {fr}");
                    assert!(line.vibrato[fr], "{what}: in no vibrato");
                    assert!((midi - 60.0).abs() < 0.3, "{what} at {midi}");
                }
            }
        }
        // Seven notes a second, each held but for a moment.
        let line = line(&|t| 60.0 + (4.0 * (2.0 * PI * 3.5 * t).sin()).clamp(-1.0, 1.0));
        assert!(!line.vibrato.contains(&true), "a trill of {sample_rate}");
    }
}

/// A dropout of the tracker's within a vibrato stays one, and the frames
/// either side are of the same vibrato.
#[test]
fn a_vibrato_is_followed_over_a_dropout() {
    let mut midi = with_vibrato(&[60.0; 200], 1.0, 5.5);
    midi[100..100 + MAX_NOTE_GAP].fill(f64::NAN);
    let line = centre_of(&midi);
    for (fr, (&is, &was)) in line.midi.iter().zip(&midi).enumerate() {
        if was.is_nan() {
            assert!(is.is_nan(), "frame {fr} is made up");
        } else {
            assert!((is - 60.0).abs() < 0.15, "frame {fr} at {is}");
        }
    }
}

/// What is sung without a vibrato reads as it is: its notes, however quick,
/// its moves and its small wavering.
#[test]
fn what_is_sung_straight_keeps_its_own_pitch() {
    assert_untouched(&[60.3; 200], "a straight note");
    let wavering = with_vibrato(&[60.3; 200], 0.08, 5.5);
    assert_untouched(&wavering, "a note wavering by ±8 cents");
    let slide: Vec<f64> = (0..200).map(|i| 60.0 + 0.04 * f64::from(i)).collect();
    assert_untouched(&slide, "a slide");
    let scoop = melody(&[(58.0, 1), (60.0, 150)], 14);
    assert_untouched(&scoop, "a scoop");
    for frames in [9, 12, 16, 24, 31] {
        let scale: Vec<_> = [0, 2, 4, 5, 7, 9, 11, 12, 11, 9, 7, 5, 4, 2, 0]
            .iter()
            .map(|&up| (60.0 + f64::from(up), frames))
            .collect();
        assert_untouched(
            &melody(&scale, 4),
            &format!("a scale, {frames} frames a note"),
        );
    }
    let turn = melody(
        &[(60.0, 60), (61.0, 12), (60.0, 12), (59.0, 12), (60.0, 60)],
        4,
    );
    assert_untouched(&turn, "a turn");
}

/// A note so short that its vibrato swings once and a half was two or three
/// notes: a cycle alone is as often a passing note and back. Here it is all
/// there is between two silences.
#[test]
fn a_short_note_under_a_vibrato_is_at_its_centre() {
    for extent in [0.6, 0.8, 1.0, 1.25, 1.5] {
        for hz in [5.0, 5.5, 6.0, 7.0] {
            let frames = (1.6 * FRAMES_PER_SECOND / hz) as usize;
            let mut midi = vec![f64::NAN; 10];
            midi.extend(with_vibrato(&vec![60.0; frames], extent, hz));
            midi.extend([f64::NAN; 10]);
            let line = centre_of(&midi);
            for fr in 10..10 + frames {
                let away = (line.midi[fr] - 60.0).abs();
                let what = format!("±{extent} at {hz} Hz, frame {fr} of {frames}");
                assert!(line.vibrato[fr], "{what}: in no vibrato");
                assert!(away < 0.1 + 0.2 * extent, "{what}: {away} away");
            }
        }
    }
}

/// The same cycle with something sung before or after it is a passing note and
/// back, as are three quick notes between two silences, which the voice stays
/// on, and any so slow that it had the time to.
#[test]
fn a_note_and_back_is_no_short_vibrato() {
    let rest = [f64::NAN; 10];
    let figure = |notes: &[(f64, usize)], glide| [&rest, &melody(notes, glide)[..], &rest].concat();
    for apart in [1.0, 2.0] {
        for frames in [7, 8, 10, 13] {
            let quick = [(60.0, frames), (60.0 + apart, frames), (60.0, frames)];
            assert_untouched(&figure(&quick, 3), &format!("{quick:?}"));
        }
        let slow = with_vibrato(&[60.0; 39], apart / 2.0, 3.9);
        assert_untouched(&[&rest, &slow[..], &rest].concat(), "a slow one");
        let held = [vec![60.0; 40], with_vibrato(&[60.0; 27], apart / 2.0, 5.5)].concat();
        assert_untouched(&[&rest, &held[..], &rest].concat(), "one after a held note");
    }
}

/// Where a trill ends and a vibrato begins: two notes a semitone or a tone
/// apart, sung in turn, stay two while the voice stays on each for two fifths
/// of it or more, and are a vibrato's two ends once it only swings through.
#[test]
fn a_trill_is_two_notes_while_the_voice_stays_on_each() {
    for apart in [1.0, 2.0] {
        for frames in [8, 9, 10, 11] {
            let notes: Vec<_> = (0..16)
                .map(|i| (60.0 + apart * f64::from(i % 2), frames))
                .collect();
            let what = format!("{apart} apart, {frames} frames each");
            assert_untouched(&melody(&notes, 2 * frames / 5), &format!("a trill {what}"));
            // Quicker ones measure as much as some singers' vibratos.
            if frames > 8 {
                assert_untouched(
                    &melody(&notes, 3 * frames / 5),
                    &format!("a soft one {what}"),
                );
            }
            let swung = centre_of(&melody(&notes, frames));
            let within = 3 * frames..13 * frames;
            assert!(
                swung.vibrato[within.clone()].iter().all(|&v| v),
                "swung {what}"
            );
            for midi in &swung.midi[within] {
                assert!((midi - 60.0 - apart / 2.0).abs() < 0.15, "{midi}, {what}");
            }
        }
    }
}

/// `count` notes of `frames` in turn, the lower first and the other `apart`
/// above it, the voice on the move for `glide` frames of each. (Without the
/// note before the first, which it glides from.)
fn in_turn(low: f64, apart: f64, frames: usize, glide: usize, count: usize) -> Vec<f64> {
    let notes: Vec<_> = (0..=count)
        .map(|i| (low + apart * f64::from(i % 2 == 0), frames))
        .collect();
    melody(&notes, glide).split_off(frames)
}

/// `midi` after a note held at `held` for two thirds of a second.
fn after(held: f64, midi: &[f64]) -> Vec<f64> {
    [&vec![held; 60][..], midi].concat()
}

/// The middle of `midi`'s last `frames` is in a vibrato round `centre`.
fn assert_swings_round(centre: f64, midi: &[f64], frames: usize, what: &str) {
    let line = centre_of(midi);
    for fr in midi.len() - frames * 3 / 4..midi.len() - frames / 5 {
        assert!(line.vibrato[fr], "{what}: frame {fr} is in no vibrato");
        let away = (line.midi[fr] - centre).abs();
        assert!(away < 0.15, "{what}: frame {fr} is {away} away");
    }
}

/// Eight notes a second or fewer, the voice gliding for two thirds of each,
/// were one note with a vibrato in the middle of them. They are notes when
/// they are two: by how far apart they are and where, or, whatever that is, by
/// the note held before them.
#[test]
fn a_slow_trill_that_glides_is_two_notes() {
    for frames in [12, 13] {
        let trill = |low, apart| in_turn(low, apart, frames, frames * 2 / 3, 16);
        for (low, apart) in [(60.0, 1.0), (60.1, 1.0), (60.0, 2.0), (59.9, 2.1)] {
            assert_untouched(&trill(low, apart), &format!("{apart} up from {low}"));
        }
        // From one of its notes, sung flat; and from the middle of the swing.
        assert_untouched(&after(60.4, &trill(60.4, 1.0)), "a flat trill");
        assert_untouched(&after(60.5, &trill(60.5, 2.0)), "a flat trill of a tone");
        for (what, midi, centre) in [
            ("too small", trill(59.7, 0.6), 60.0),
            ("of no size of notes", trill(59.2, 1.6), 60.0),
            ("round a note", trill(59.5, 1.0), 60.0),
            ("round a quarter tone", trill(59.5, 2.0), 60.5),
            ("from its middle", after(60.5, &trill(60.0, 1.0)), 60.5),
            ("wide, from it", after(61.0, &trill(60.0, 2.0)), 61.0),
        ] {
            assert_swings_round(centre, &midi, 16 * frames, &format!("{what}, {frames}"));
        }
    }
}

/// A slow wobble was cut into notes when its ends were a semitone or a tone
/// apart and on the scale, or when it began at one of them. A voice that never
/// rests on two notes sings one, wherever it swings and whatever it comes from.
#[test]
fn a_slow_wobble_is_one_note_wherever_it_swings() {
    for frames in [11, 12, 13] {
        for (low, apart) in [(60.0, 1.0), (60.0, 2.0), (59.9, 2.1), (60.4, 1.0)] {
            let wobble = in_turn(low, apart, frames, frames, 16);
            let centre = low + apart / 2.0;
            let what = format!("{apart} up from {low}, {frames} frames");
            assert_swings_round(centre, &wobble, 16 * frames, &what);
            for held in [low, low + apart] {
                let what = format!("{what}, after {held}");
                assert_swings_round(centre, &after(held, &wobble), 16 * frames, &what);
            }
        }
    }
}

/// What rests on two notes only for a moment, or on others each time, is a
/// wobble too: a learner's grows and shrinks.
#[test]
fn an_uneven_slow_wobble_is_one_note() {
    for count in [5, 6] {
        let short = in_turn(60.0, 1.0, 12, 8, count);
        assert_swings_round(60.5, &short, 12 * count, &format!("{count} swings over"));
    }
    let mut midi = in_turn(0.0, 1.0, 12, 8, 16);
    for (fr, midi) in midi.iter_mut().enumerate() {
        let size = 1.0 + 0.5 * (2.0 * PI * fr as f64 / 96.0).sin();
        *midi = 60.5 + (*midi - 0.5) * size;
    }
    assert_swings_round(60.5, &midi, 16 * 12, "now ±25 cents, now ±75");
}

/// A trill after a long vibrato, without a break, is not made part of it.
#[test]
fn a_trill_after_a_long_vibrato_stays_a_trill() {
    let mut midi = with_vibrato(&[60.0; 290], 0.6, 5.5);
    let trill: Vec<_> = (0..12)
        .map(|i| (60.0 + 2.0 * f64::from((i + 1) % 2), 10))
        .collect();
    midi.extend(melody(&trill, 2));
    let line = centre_of(&midi);
    for (fr, (&is, &was)) in line.midi.iter().zip(&midi).enumerate().skip(330) {
        assert!((is - was).abs() < 1e-5, "frame {fr}");
    }
}

/// A change of note under a vibrato is where the voice makes it, and no
/// frame is put between the two notes.
#[test]
fn a_step_under_a_vibrato_parts_its_two_notes() {
    for step in [1.0, 2.0, 5.0] {
        for extent in [0.3, 0.6, 1.0] {
            let midi = with_vibrato(&melody(&[(60.0, 100), (60.0 + step, 100)], 5), extent, 5.5);
            let line = centre_of(&midi);
            let what = format!("a step of {step} under ±{extent}");
            let after = line
                .midi
                .iter()
                .position(|m| m - 60.0 > step / 2.0)
                .expect("the second note");
            assert!(after.abs_diff(102) <= 4, "{what} at frame {after}");
            // The frames of the move itself, where the vibrato's own cycles
            // don't tell which note they are of, aside.
            for fr in (0..92).chain(112..200) {
                let note = if fr < 100 { 60.0 } else { 60.0 + step };
                let away = (line.midi[fr] - note).abs();
                assert!(away < 0.25, "{what}: frame {fr} is {away} away");
            }
        }
    }
}

/// The swing of ±100 cents goes on over a step of a semitone, wherever in it
/// the step comes: each cycle's mean is of the one note or of the other. A
/// mean across the step put a tenth of a second between the two.
#[test]
fn no_frame_is_between_a_semitones_two_notes() {
    for at in 100..117 {
        let steps = melody(&[(60.0, at), (61.0, 200 - at)], 5);
        let line = centre_of(&with_vibrato(&steps, 1.0, 5.5));
        let between = |m: &f64| (m - 60.0).abs() > 0.25 && (m - 61.0).abs() > 0.25;
        assert_eq!(line.midi.iter().position(between), None, "stepping at {at}");
        let first = line.midi.iter().filter(|m| **m < 60.5).count();
        assert!(first.abs_diff(at + 2) <= 4, "stepping at {at}: {first}");
    }
}

/// A note held with a vibrato has a range of one note, and its register's
/// frames are of that one. Frame by frame, ±100 cents read as two semitones.
#[test]
fn the_range_of_a_held_vibrato_is_its_note() {
    for extent in [0.6, 1.0, 1.5] {
        let m = singing(&with_vibrato(&[60.1; 280], extent, 5.5));
        let p = analyze_voice_profile(&m, VoiceProfileOptions::default());
        for (what, midi) in [
            ("low", p.low_midi),
            ("high", p.high_midi),
            ("tessitura's low", p.tess_lo_midi),
            ("tessitura's high", p.tess_hi_midi),
        ] {
            assert_eq!(midi, Some(60), "{what} under ±{extent}");
        }
    }
}
