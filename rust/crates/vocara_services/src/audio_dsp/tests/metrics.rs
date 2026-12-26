//! The take's voice metrics: voice_metrics_test.dart's batch, streaming,
//! formant, timbre, quality and gating tests. (Its segmentPitchNotes,
//! pitchSemitoneRange and the off-pitch-note tests exercise the pitch
//! lane's note segmentation, a screen helper ported with the pitch lane;
//! noteOf/noteLabel are vocara_model's.)

use std::f64::consts::PI;

use vocara_model::models::voice_metrics::{
    analyze_vibrato, compute_ltas, timbre_edge_frames, VibratoOptions, VoiceMetrics,
};

use super::super::lpc::ordered_formants;
use super::super::metrics::quick_moves;
use super::super::{
    compute_spectrogram, compute_voice_metrics, AnalysisParams, StreamingTakeAnalyzer,
};
use super::support::{
    assert_bits_eq, assert_close, assert_scalar_eq, finite_sorted, median, noise, sung_vowel,
    tones, vibrato_tone, vowel, vowel_at, DartRandom, SR,
};

fn metrics(samples: &[f32], sr: i64) -> VoiceMetrics {
    compute_voice_metrics(samples, sr, AnalysisParams::default())
}

#[test]
fn streaming_take_analyzer_equals_compute_voice_metrics_bit_for_bit_over_ragged_chunks() {
    // Same pass body, decimators reproducing the batch decimation exactly,
    // identical zero-pad edges — pinned here, NaNs compared by bits (the
    // batch is the oracle).
    for (sr, seconds) in [(SR, 1.2), (48000, 0.9), (22050, 0.7)] {
        let base = vibrato_tone(220.0, 5.5, 30.0, seconds, sr);
        // Splice in silence and a noisy tail so voicing gates/NaN paths and
        // the zero-padded final frame all exercise.
        let n = base.len();
        let mut samples = vec![0.0f32; n + 700];
        samples[..n].copy_from_slice(&base);
        let mut rng = DartRandom::new(11);
        for i in 0..500 {
            samples[n + 200 + i] = ((rng.next_double() - 0.5) * 0.02) as f32;
        }
        let batch = metrics(&samples, sr);
        let b_spec = compute_spectrogram(&samples, sr, AnalysisParams::default());

        let len = samples.len();
        let mut uniform = vec![777; len / 777];
        uniform.push(len % 777);
        for chunk_sizes in [vec![len], vec![1, 313, 4097, len - 1 - 313 - 4097], uniform] {
            let mut an =
                StreamingTakeAnalyzer::new(sr, AnalysisParams::default(), batch.frames, true);
            let mut at = 0;
            for c in chunk_sizes {
                if c == 0 {
                    continue;
                }
                an.add(&samples[at..at + c], None);
                at += c;
            }
            assert_eq!(at, len, "fixture sanity");
            let out = an.finish();
            let m = &out.metrics;
            assert_eq!(m.frames, batch.frames, "sr={sr} frames");
            assert_bits_eq(&m.ring, &batch.ring, "ring");
            assert_bits_eq(&m.tilt, &batch.tilt, "tilt");
            assert_bits_eq(&m.cpp, &batch.cpp, "cpp");
            assert_bits_eq(&m.loudness, &batch.loudness, "loudness");
            assert_bits_eq(&m.f0, &batch.f0, "f0");
            assert_bits_eq(&m.f1, &batch.f1, "f1");
            assert_bits_eq(&m.f2, &batch.f2, "f2");
            assert_bits_eq(&m.f3, &batch.f3, "f3");
            assert_bits_eq(&m.h1h2, &batch.h1h2, "h1h2");
            assert_eq!(m.active, batch.active, "active");
            assert_scalar_eq(m.ring_avg, batch.ring_avg, "ringAvg");
            assert_scalar_eq(m.tilt_avg, batch.tilt_avg, "tiltAvg");
            assert_scalar_eq(m.cpp_avg, batch.cpp_avg, "cppAvg");
            assert_scalar_eq(m.peak_dbfs, batch.peak_dbfs, "peakDbfs");
            assert_scalar_eq(
                m.clipped_fraction,
                batch.clipped_fraction,
                "clippedFraction",
            );
            assert_scalar_eq(m.snr_db, batch.snr_db, "snrDb");
            // The bundled spectrogram equals the batch one too.
            let spec = out.spectrogram.expect("asked for a spectrogram");
            assert_eq!(spec.frames, b_spec.frames);
            assert_bits_eq(&spec.db, &b_spec.db, "spectrogram db");
        }
    }

    // Sub-fftSize and empty inputs match the batch edge semantics.
    let tiny: Vec<f32> = (0..300)
        .map(|i| ((i as f64 / 5.0).sin() * 0.4) as f32)
        .collect();
    let tb = metrics(&tiny, SR);
    let mut ta = StreamingTakeAnalyzer::new(SR, AnalysisParams::default(), tb.frames, true);
    ta.add(&tiny, None);
    assert_eq!(ta.finish().metrics.frames, tb.frames);
    let eb = metrics(&[], SR);
    let ea = StreamingTakeAnalyzer::new(SR, AnalysisParams::default(), 0, true);
    assert_eq!(ea.finish().metrics.frames, eb.frames);
}

#[test]
fn the_streaming_analyzer_without_a_spectrogram_and_with_a_wrong_frame_hint() {
    // spectrogram: false keeps none; a hint below the real count still
    // yields every frame (the outputs grow past their reservation).
    let samples = vibrato_tone(220.0, 5.5, 30.0, 0.5, SR);
    let batch = metrics(&samples, SR);
    for hint in [0, batch.frames / 2, batch.frames + 9] {
        let mut an = StreamingTakeAnalyzer::new(SR, AnalysisParams::default(), hint, false);
        for c in samples.chunks(1000) {
            an.add(c, None);
        }
        let out = an.finish();
        assert!(out.spectrogram.is_none());
        assert_eq!(out.metrics.frames, batch.frames);
        assert_bits_eq(&out.metrics.f0, &batch.f0, &format!("f0 (hint {hint})"));
    }
}

#[test]
fn the_loudest_channel_drives_the_peak_and_clipping_scan() {
    // A full-scale channel beside a silent one averages to half scale; the
    // scan reads the loudest channel when the caller hands it over.
    let loud: Vec<f32> = (0..SR as usize)
        .map(|i| (2.0 * (2.0 * PI * 220.0 * i as f64 / SR as f64).sin()).clamp(-1.0, 1.0) as f32)
        .collect();
    let mixed: Vec<f32> = loud.iter().map(|&v| v / 2.0).collect();
    let mut an = StreamingTakeAnalyzer::new(SR, AnalysisParams::default(), 0, false);
    an.add(&mixed, Some(&loud));
    let m = an.finish().metrics;
    assert!(m.is_clipped());
    assert_close(m.peak_dbfs, 0.0, 1e-6, "peak of the loudest channel");
}

#[test]
fn formants_land_near_a_synthetic_a() {
    // F1~700, F2~1200.
    let m = metrics(&vowel(700.0, 1200.0, 2600.0, 130.0, 1.0), SR);
    let (f1, f2) = (median(&m.f1), median(&m.f2));
    assert!((560.0..=860.0).contains(&f1), "F1 median {f1}");
    assert!((1040.0..=1420.0).contains(&f2), "F2 median {f2}");
}

#[test]
fn formants_track_a_different_vowel_i() {
    // F1~320, F2~2300.
    let m = metrics(&vowel(320.0, 2300.0, 3200.0, 130.0, 1.0), SR);
    let (f1, f2) = (median(&m.f1), median(&m.f2));
    assert!((220.0..=500.0).contains(&f1), "F1 median {f1}");
    assert!((2020.0..=2580.0).contains(&f2), "F2 median {f2}");
}

#[test]
fn lpc_formant_tracks_are_stable_on_a_sustained_vowel() {
    let m = metrics(&vowel(700.0, 1200.0, 2600.0, 130.0, 1.0), SR);
    let vals: Vec<f64> =
        m.f1.iter()
            .filter(|x| !x.is_nan())
            .map(|&x| f64::from(x))
            .collect();
    assert!(vals.len() > 10);
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    let sd = (vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / vals.len() as f64).sqrt();
    assert!(sd < 60.0, "F1 stddev={sd} Hz (should be steady)");
}

#[test]
fn f0_tracks_the_fundamental_of_a_synthetic_vowel() {
    let m = metrics(&vowel_at(700.0, 1200.0, 2600.0, 196.0), SR);
    let vals = finite_sorted(&m.f0);
    assert!(vals.len() > 10);
    let med = vals[vals.len() / 2];
    assert!((186.0..=206.0).contains(&med), "F0 median={med} Hz");
}

#[test]
fn f0_stays_accurate_for_a_high_note() {
    // E5 (~660 Hz): with YIN on the coarse 11 kHz formant decimation, the lag
    // spacing here is ~1 semitone and prone to octave/quantization error. The
    // ~22 kHz YIN path must still land on the root.
    let m = metrics(&vowel_at(700.0, 1200.0, 2600.0, 660.0), SR);
    let vals = finite_sorted(&m.f0);
    assert!(vals.len() > 10);
    let med = vals[vals.len() / 2];
    assert!(
        (630.0..=690.0).contains(&med),
        "F0 median={med} Hz (E5≈660)"
    );
}

#[test]
fn vibrato_jitter_is_finite_and_low_for_an_even_vibrato() {
    let m = metrics(&vibrato_tone(440.0, 5.5, 60.0, 1.6, SR), SR);
    let v = analyze_vibrato(&m, 0, m.frames as i64 - 1, VibratoOptions::default());
    assert!(v.present, "should detect the 5.5 Hz vibrato");
    assert_close(v.rate_hz, 5.5, 1.0, "rate");
    assert!(!v.jitter.is_nan());
    assert!(v.jitter < 0.15, "even-vibrato jitter={}", v.jitter);
}

#[test]
fn loudness_tracks_signal_amplitude() {
    // dB drops ~20 for a 0.1x signal.
    let base = tones(&[440.0], 1.0);
    let loud = metrics(&base, SR);
    let quiet_samples: Vec<f32> = base.iter().map(|&s| (f64::from(s) * 0.1) as f32).collect();
    let quiet = metrics(&quiet_samples, SR);
    let peak = |x: &[f32]| x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    assert!(
        peak(&loud.loudness) > peak(&quiet.loudness) + 10.0,
        "loud peak={} quiet={}",
        peak(&loud.loudness),
        peak(&quiet.loudness)
    );
}

#[test]
fn a_window_too_short_for_the_lowest_pitch_voices_nothing() {
    // The YIN slice spans fftSize / sampleRate seconds while the fmin search
    // lag is a fixed 1/63 s, so past ~129 kHz yin_pitch bails out unvoiced for
    // EVERY frame regardless of content — the reason a take of a high rate is
    // brought down before its analysis (spectrogram_service).
    let tone = |sr: i64| -> Vec<f32> {
        (0..sr as usize)
            .map(|i| (0.6 * (2.0 * PI * 220.0 * i as f64 / sr as f64).sin()) as f32)
            .collect()
    };
    let voiced = |m: &VoiceMetrics| m.f0.iter().filter(|f| !f.is_nan()).count();
    assert!(voiced(&metrics(&tone(96000), 96000)) > 0);
    assert_eq!(voiced(&metrics(&tone(192000), 192000)), 0);
}

#[test]
fn cpp_is_higher_for_a_periodic_voice_than_for_noise() {
    let voice = metrics(&vowel(700.0, 1200.0, 2600.0, 130.0, 1.0), SR);
    let noise = metrics(&noise(1.0, 7), SR);
    assert!(!voice.cpp_avg.is_nan());
    // Noise voices no frame, so it has no CPP average at all ("—"), which is
    // the sharpest form of "lower". Per frame, the voice still beats it.
    assert!(noise.cpp_avg.is_nan());
    assert!(median(&voice.cpp) > median(&noise.cpp));
}

#[test]
fn a_take_with_no_voiced_frame_reports_its_timbre_averages_as_no_data() {
    // Breath, a whispered exercise or a muted mic: there is no voiced frame
    // to average. NaN is what every readout renders as "—".
    for (what, m) in [
        ("noise", metrics(&noise(1.0, 7), SR)),
        ("silence", metrics(&vec![0.0; SR as usize], SR)),
        ("empty", metrics(&[], SR)),
    ] {
        assert!(m.f0.iter().all(|v| !v.is_finite()), "{what}");
        assert!(m.ring_avg.is_nan(), "{what} ringAvg");
        assert!(m.tilt_avg.is_nan(), "{what} tiltAvg");
        assert!(m.cpp_avg.is_nan(), "{what} cppAvg");
    }
}

/// Notes of three partials, none over 2 kHz, each `on` seconds long and cut
/// in and out of digital silence `off` seconds long, at `sr` and in 16 bits:
/// the shape of the take the Timbre tab's spikes were seen on.
fn gated_notes(sr: i64, f0s: &[f64], on: f64, off: f64) -> Vec<f32> {
    let sr_f = sr as f64;
    let (on_n, off_n) = ((on * sr_f) as usize, (off * sr_f) as usize);
    let mut out = vec![0.0f32; off_n];
    for &f0 in f0s {
        out.extend((0..on_n).map(|i| {
            let t = i as f64 / sr_f;
            let v = 0.25 * (2.0 * PI * f0 * t).sin()
                + 0.1 * (2.0 * PI * 2.0 * f0 * t).sin()
                + 0.05 * (2.0 * PI * 3.0 * f0 * t).sin();
            ((v * 32767.0).round() / 32768.0) as f32
        }));
        out.extend(std::iter::repeat_n(0.0, off_n));
    }
    out
}

/// Notes at [f0s] sung legato in one phrase between [off] s of silence,
/// each [on] s with a light vibrato (5.5 Hz, ±15 cents), the pitch stepping
/// from one to the next at once without a break in the wave; the timbre of
/// [`gated_notes`] (nothing over 2 kHz), 16-bit as a recorded file is.
fn legato_notes(sr: i64, f0s: &[f64], on: f64, off: f64) -> Vec<f32> {
    let sr_f = sr as f64;
    let (on_n, off_n) = ((on * sr_f) as usize, (off * sr_f) as usize);
    let mut out = vec![0.0f32; off_n];
    let mut phase = 0.0f64;
    for &f0 in f0s {
        out.extend((0..on_n).map(|i| {
            let t = i as f64 / sr_f;
            let cents = 15.0 * (2.0 * PI * 5.5 * t).sin();
            phase += 2.0 * PI * f0 * pow2(cents / 1200.0) / sr_f;
            let v = 0.25 * phase.sin() + 0.1 * (2.0 * phase).sin() + 0.05 * (3.0 * phase).sin();
            ((v * 32767.0).round() / 32768.0) as f32
        }));
    }
    out.extend(std::iter::repeat_n(0.0, off_n));
    out
}

fn pow2(x: f64) -> f64 {
    vocara_model::util::dart_num::pow_f64(2.0, x)
}

#[test]
fn a_note_change_inside_a_phrase_stays_out_of_the_timbre_curves_and_averages() {
    // The tester's vocal2.wav: two notes a phrase, sung legato. The frames
    // whose window holds the change read both notes, the harmonics smeared
    // as the pitch moves under them: Ring jumped some 35 dB there, set the
    // Ring curve's range, and squashed both notes flat at its bottom.
    let m = metrics(&legato_notes(48000, &[444.0, 489.5], 0.8, 0.3), 48000);
    let voiced: Vec<usize> = (0..m.frames).filter(|&fr| m.is_voiced(fr)).collect();
    assert!(
        voiced.windows(2).all(|w| w[1] == w[0] + 1),
        "one phrase: no silence between the notes"
    );
    let steady = m.steady_frames();
    let steady_ring: Vec<f32> = (0..m.frames)
        .filter(|&fr| steady[fr])
        .map(|fr| m.ring[fr])
        .collect();
    let note_ring = median(&steady_ring);
    // The spike is the analysis's, not a bug: it is there in the frames.
    let spiked = voiced
        .iter()
        .filter(|&&fr| f64::from(m.ring[fr]) - note_ring > 20.0)
        .count();
    assert!(spiked >= 2, "{spiked} frames over the notes' ring");
    // None of them is steady, so the curves, the readouts and the averages
    // all leave them out, and the curve spans the notes alone.
    let (lo, hi) = steady_ring
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &r| {
            (lo.min(f64::from(r)), hi.max(f64::from(r)))
        });
    assert!(
        hi - note_ring < 10.0,
        "the steady ring spans {lo}..{hi} over notes at {note_ring}"
    );
    assert!(
        (m.ring_avg - note_ring).abs() < 1.0,
        "avg {} over notes at {note_ring}",
        m.ring_avg
    );
    // The change cuts the phrase in two, each note keeping its own steady
    // frames: the vibrato is no change.
    let runs = steady.windows(2).filter(|w| !w[0] && w[1]).count();
    assert_eq!(runs, 2);
    assert!((0..m.frames).all(|fr| steady[fr] == m.is_steady(fr)));
}

#[test]
fn a_notes_edge_frames_measure_its_boundary_and_stay_out_of_the_timbre_averages() {
    // The frames whose analysis window holds a note's step into or out of
    // silence read its splatter, not the note: up to a window's worth at
    // each end (the voicing gate holds a frame while the note fills only
    // the head of its window), at a level near the note's own. They pulled
    // the take's Ring average 2 dB above every frame of the notes.
    let m = metrics(
        &gated_notes(48000, &[440.0, 523.25, 392.0], 1.7, 0.3),
        48000,
    );
    let edge = timbre_edge_frames(m.hop, m.fft_size);
    assert_eq!(edge, 4, "a 2048-sample window, 512 apart");
    let steady = m.steady_frames();
    let steady_ring: Vec<f32> = (0..m.frames)
        .filter(|&fr| steady[fr])
        .map(|fr| m.ring[fr])
        .collect();
    let note_ring = median(&steady_ring);
    let note_level = median(
        &(0..m.frames)
            .filter(|&fr| steady[fr])
            .map(|fr| m.loudness[fr])
            .collect::<Vec<_>>(),
    );
    let mut runs = Vec::new();
    let mut fr = 0;
    while fr < m.frames {
        if !m.is_voiced(fr) {
            fr += 1;
            continue;
        }
        let start = fr;
        while fr < m.frames && m.is_voiced(fr) {
            fr += 1;
        }
        runs.push((start, fr));
    }
    assert_eq!(runs.len(), 3, "{runs:?}");
    let far = |fr: usize| f64::from(m.ring[fr]) - note_ring > 10.0;
    for &(start, end) in &runs {
        // Several frames at each end, not only the outermost one.
        let head = (start..start + edge).filter(|&fr| far(fr)).count();
        let tail = (end - edge..end).filter(|&fr| far(fr)).count();
        assert!(head >= 2 && tail >= 2, "{start}..{end}: {head} {tail}");
        // None further in than a window.
        let inner = start + edge..end - edge;
        assert!(
            inner.clone().all(|fr| steady[fr] && !far(fr)),
            "{start}..{end}: {:?}",
            &m.ring[inner]
        );
        // At the note's level, near enough: no level gate tells them apart.
        let quiet = (start..end)
            .filter(|&fr| far(fr))
            .map(|fr| note_level - f64::from(m.loudness[fr]))
            .fold(f64::INFINITY, f64::min);
        assert!(quiet < 1.0, "{start}..{end}: {quiet} dB under the note");
    }
    assert!(
        (m.ring_avg - note_ring).abs() < 0.5,
        "avg {} over notes at {note_ring}",
        m.ring_avg
    );
    let (ring, tilt, cpp) = m.timbre_averages();
    assert_eq!(
        (m.ring_avg, m.tilt_avg, m.cpp_avg),
        (ring, tilt, cpp),
        "the curves' rule"
    );
}

#[test]
fn ring_index_rises_when_there_is_strong_2_4_khz_energy() {
    let bright = metrics(&tones(&[400.0, 3000.0], 1.0), SR);
    let dark = metrics(&tones(&[400.0, 700.0], 1.0), SR);
    assert!(bright.ring_avg > dark.ring_avg);
}

#[test]
fn spectral_tilt_is_higher_for_more_high_frequency_energy() {
    let bright = metrics(&tones(&[400.0, 3000.0, 4000.0], 1.0), SR);
    let dark = metrics(&tones(&[300.0, 500.0], 1.0), SR);
    assert!(bright.tilt_avg > dark.tilt_avg);
}

#[test]
fn truly_empty_input_yields_zero_frames_without_panicking() {
    let m = metrics(&[], SR);
    assert_eq!(m.frames, 0);
    assert!(m.ring_avg.is_nan()); // nothing to average: no data, not 0 dB
}

#[test]
fn a_sub_fft_size_take_still_yields_a_zero_padded_frame() {
    let m = metrics(&vec![0.0; 1000], SR); // < 2048 samples
    assert!(m.frames >= 1);
    assert_eq!(m.f1.len(), m.frames);
}

#[test]
fn the_voicing_gate_survives_median_smoothing() {
    // No F0/formants painted onto a mid-take silence gap.
    let (fft, hop) = (2048usize, 512usize);
    let v = vowel(700.0, 1200.0, 2600.0, 200.0, 0.7);
    let gap_len = (SR as f64 * 0.35).round() as usize;
    let n = v.len() * 2 + gap_len;
    let mut samples = vec![0.0f32; n];
    samples[..v.len()].copy_from_slice(&v);
    samples[v.len() + gap_len..].copy_from_slice(&v);
    let m = metrics(&samples, SR);

    // Frames whose analysis window lies FULLY inside the gap are pure
    // silence: the gate must keep them NaN even though the ±2-frame median
    // bridges NaN dropouts on voiced frames (the voicing mask is re-applied
    // after smoothing).
    let first_full = v.len().div_ceil(hop);
    let last_full = (v.len() + gap_len - fft) / hop;
    assert!(
        last_full - first_full > 10,
        "the gap should span many frames"
    );
    for fr in first_full..=last_full {
        assert!(m.f0[fr].is_nan(), "f0 painted onto silence @{fr}");
        assert!(m.f1[fr].is_nan(), "f1 painted onto silence @{fr}");
        assert!(m.h1h2[fr].is_nan(), "h1h2 painted onto silence @{fr}");
    }
    // Sanity: the voiced regions themselves do carry pitch.
    assert!(m.f0[10..40].iter().any(|v| !v.is_nan()));
}

#[test]
fn median_smoothing_bridges_measurement_dropouts_on_voiced_frames() {
    // h1h2 holes from 2·F0 crossing Nyquist are filled. A pure FM sine around
    // 1000 Hz at sr 4000: every frame is loud and periodic (voiced) and F0
    // stays in-band, but H1−H2 is only measurable while 2·F0 < Nyquist. The
    // slow FM therefore punches deterministic few-frame NaN holes into the
    // raw h1h2 track on VOICED frames — exactly the measurement dropouts the
    // ±2-frame median must bridge.
    let sr = 4000i64;
    let n = sr as usize * 2;
    let mut phase = 0.0f64;
    let samples: Vec<f32> = (0..n)
        .map(|i| {
            let hz = 1000.0 + 60.0 * (2.0 * PI * 5.0 * i as f64 / sr as f64).sin();
            phase += 2.0 * PI * hz / sr as f64;
            (0.7 * phase.sin()) as f32
        })
        .collect();
    let m = compute_voice_metrics(
        &samples,
        sr,
        AnalysisParams {
            fft_size: 512,
            hop: 128,
            ..AnalysisParams::default()
        },
    );

    // Interior frames only (the zero-padded edge windows may gate unvoiced).
    let (mut voiced, mut h1h2_finite) = (0usize, 0usize);
    for fr in 3..m.frames - 3 {
        if !m.f0[fr].is_nan() {
            voiced += 1;
        }
        if !m.h1h2[fr].is_nan() {
            h1h2_finite += 1;
        }
    }
    assert!(
        voiced as f64 > ((m.frames - 6) as f64 * 0.9).round(),
        "the tone should be voiced throughout"
    );
    // Without bridging, only the below-1000 Hz half of each FM cycle carries
    // h1h2 (~50% of voiced frames); with dropout bridging nearly all do.
    assert!(h1h2_finite as f64 > (voiced as f64 * 0.8).round());
}

#[test]
fn frame_count_matches_the_spectrogram_framing() {
    // Any non-empty take: the formant overlay and per-frame playhead read
    // must line up with the spectrogram columns.
    for len in [1000, 2048, 3000, 22050, 44100, 50000, 100000] {
        let samples = vec![0.0f32; len];
        let m = metrics(&samples, SR);
        let s = compute_spectrogram(&samples, SR, AnalysisParams::default());
        assert_eq!(m.frames, s.frames, "len={len}");
    }
}

#[test]
fn smoothed_formants_stay_ordered_across_a_vowel_change() {
    // /E/ (600/1800/2500) into a front rounded /y/ (300/1900/2200), at E4.
    let a = sung_vowel(330.0, &[600.0, 1800.0, 2500.0], 0.25, 0.3);
    let b = sung_vowel(330.0, &[300.0, 1900.0, 2200.0], 0.25, 0.3);
    let both: Vec<f32> = a.iter().chain(&b).copied().collect();
    let m = metrics(&both, SR);
    let mut measured = 0;
    for fr in 0..m.frames {
        let (f1, f2, f3) = (m.f1[fr], m.f2[fr], m.f3[fr]);
        if f2.is_finite() && f3.is_finite() {
            measured += 1;
            assert!(f2 < f3, "frame {fr}: F2={f2} F3={f3}");
        }
        if f1.is_finite() && f2.is_finite() {
            assert!(f1 < f2, "frame {fr}: F1={f1} F2={f2}");
        }
    }
    assert!(measured > 10, "the vowels must be measured");
}

#[test]
fn ordered_formants_sorts_the_measured_ones_and_keeps_the_gaps() {
    assert_eq!(
        ordered_formants(600.0, 1900.0, 1800.0),
        (600.0, 1800.0, 1900.0)
    );
    assert_eq!(
        ordered_formants(2500.0, 700.0, 1200.0),
        (700.0, 1200.0, 2500.0)
    );
    let (a, b, c) = ordered_formants(f64::NAN, 2000.0, 1900.0);
    assert!(a.is_nan());
    assert_eq!((b, c), (1900.0, 2000.0));
    let (d, e, f) = ordered_formants(1000.0, f64::NAN, 900.0);
    assert_eq!((d, f), (900.0, 1000.0));
    assert!(e.is_nan());
}

#[test]
fn a_dc_offset_leaves_the_singers_formant_reading_alone() {
    // Soft singing (-30 dBFS peak) on an interface with a -40 dBFS DC offset:
    // read from bin 0, the offset was taken for the voice's low peak.
    let clean = sung_vowel(220.0, &[600.0, 1100.0, 3000.0], 2.0, 0.03);
    let offset: Vec<f32> = clean
        .iter()
        .map(|&v| (f64::from(v) + 0.01) as f32)
        .collect();
    let sf = |s: &[f32]| {
        compute_ltas(
            &compute_spectrogram(s, SR, AnalysisParams::default()),
            Some(&metrics(s, SR)),
        )
        .singers_formant_db
    };
    assert!((sf(&clean) - sf(&offset)).abs() < 1.0);
}

#[test]
fn clipping_reads_a_held_rail_not_a_loud_low_note_cresting_above_it() {
    // The engine records float after its input gain: a clean low note can
    // crest above 1.0, its peak samples a few 1e-5 apart, and it read as
    // clipped ("lower the mic gain") though nothing clipped.
    let tone = |hz: f64, amp: f64, rail: Option<f64>| -> Vec<f32> {
        (0..SR as usize * 2)
            .map(|i| {
                let v = amp * (2.0 * PI * hz * i as f64 / SR as f64).sin();
                (match rail {
                    None => v,
                    Some(r) => v.clamp(-r, r),
                }) as f32
            })
            .collect()
    };
    for hz in [73.4, 82.4, 110.0] {
        let m = metrics(&tone(hz, 2.0, None), SR);
        assert_eq!(m.clipped_fraction, 0.0, "{hz} Hz cresting at 2.0");
        assert!(!m.is_clipped());
    }
    // A file clipped where it was made holds the rail exactly.
    let clipped = metrics(&tone(220.0, 2.0, Some(1.0)), SR);
    assert!(clipped.is_clipped());
    assert!(clipped.clipped_fraction > 0.5);
}

/// A take of `secs` that swells 6 dB and back every two seconds, its sung
/// part at -20 dBFS, with a pause of `pause` of the time in each two seconds:
/// the singing, and how loud it is meant at each sample (0 in a pause).
fn swelling(secs: f64, pause: f64) -> (Vec<f64>, Vec<f64>) {
    let sr = SR as f64;
    let mut phase = 0.0;
    (0..(secs * sr) as usize)
        .map(|i| {
            let t = i as f64 / sr;
            let into = (t % 2.0) / 2.0;
            let note = [0.0, 2.0, 4.0, 5.0][(t / 0.5) as usize % 4];
            phase += 2.0 * PI * 220.0 * pow2((note + 0.3 * (2.0 * PI * 5.5 * t).sin()) / 12.0) / sr;
            let voice: f64 = (1..=10)
                .map(|k| (f64::from(k) * phase).sin() / f64::from(k))
                .sum();
            // The voice comes and goes within 5 ms.
            let sung = if pause > 0.0 {
                (400.0 * (into - pause).min(1.0 - into)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let level = 0.1 * pow2(-0.5 * (2.0 * PI * into).cos()) * sung;
            (0.8 * voice * level, level)
        })
        .unzip()
}

/// `singing` and noise of the loudness `level` gives each sample, both as
/// powers.
fn in_noise(singing: &[f64], level: impl Fn(usize) -> f64) -> VoiceMetrics {
    let mut rng = DartRandom::new(5);
    let samples: Vec<f32> = singing
        .iter()
        .enumerate()
        .map(|(i, v)| (v + level(i) * 12f64.sqrt() * (rng.next_double() - 0.5)) as f32)
        .collect();
    metrics(&samples, SR)
}

/// The quietest tenth of a take was its noise: in a phrase sung in one breath
/// that is its softest singing, and a clean take read "Low SNR (3 dB)".
#[test]
fn a_clean_take_is_not_noisy_however_few_its_pauses() {
    for (secs, pause) in [(0.3, 0.0), (4.0, 0.0), (4.0, 0.05), (4.0, 0.25)] {
        for room in [0.0, 1e-4] {
            let m = in_noise(&swelling(secs, pause).0, |_| room);
            assert!(!m.is_low_snr(), "{secs} s, {pause}: {} dB", m.snr_db);
        }
    }
    let m = in_noise(&swelling(4.0, 0.25).0, |_| 1e-4);
    assert_close(m.snr_db, 60.0, 3.0, "the pauses' noise");
}

/// A room 5 dB under the voice is told by its pauses, by the singing alone,
/// and where the pauses were cut to silence.
#[test]
fn a_noisy_room_is_told_with_pauses_and_without() {
    let room = 0.1 * pow2(-5.0 / 6.02);
    for pause in [0.0, 0.05, 0.25] {
        let m = in_noise(&swelling(4.0, pause).0, |_| room);
        assert!(m.is_low_snr(), "{pause}: {} dB", m.snr_db);
        assert!(m.snr_db > 4.0, "{pause}: {} dB", m.snr_db);
    }
    // The last frame let through before a gate closed passed for the room.
    let (singing, level) = swelling(4.0, 0.25);
    for ms in [0, 2, 8, 20, 100] {
        let open = ms * SR as usize / 1000;
        let sung = |i: usize| level[i.saturating_sub(open)..=i].iter().any(|v| *v > 0.0);
        let m = in_noise(&singing, |i| if sung(i) { room } else { 0.0 });
        assert!(m.is_low_snr(), "cut after {ms} ms: {} dB", m.snr_db);
    }
}

/// A breathy voice's breath swells with it, a rough one's noise comes and
/// goes, and a long hiss is far louder than what is under the singing: none
/// of them is the room's.
#[test]
fn the_noise_a_singer_makes_is_not_the_rooms() {
    let (singing, level) = swelling(4.0, 0.0);
    let breathy = in_noise(&singing, |i| 0.5 * level[i]);
    assert!(!breathy.is_low_snr(), "breathy: {} dB", breathy.snr_db);
    let rough = |i: usize| 0.05 * pow2((2.0 * PI * 3.0 * i as f64 / SR as f64).sin());
    let rough = in_noise(&singing, rough);
    assert!(!rough.is_low_snr(), "rough: {} dB", rough.snr_db);
    let hissed = |i: usize| (i as f64 / SR as f64 - 2.0).abs() < 0.25;
    let singing: Vec<f64> = singing
        .iter()
        .enumerate()
        .map(|(i, v)| if hissed(i) { 0.0 } else { *v })
        .collect();
    let m = in_noise(&singing, |i| if hissed(i) { 0.05 } else { 1e-4 });
    assert!(!m.is_low_snr(), "hissed: {} dB", m.snr_db);
}

/// `secs` of a voice with `harmonics` of the loudness each has, at the pitch
/// `hz` gives each second, as loud all the way through (0.1 of full scale).
fn even_voice(secs: f64, harmonics: &[f64], hz: impl Fn(f64) -> f64) -> Vec<f64> {
    let sr = SR as f64;
    let power: f64 = harmonics.iter().map(|a| a * a / 2.0).sum();
    let mut phase = 0.0;
    (0..(secs * sr) as usize)
        .map(|i| {
            phase += 2.0 * PI * hz(i as f64 / sr) / sr;
            let voice: f64 = (1..)
                .zip(harmonics)
                .map(|(k, a)| a * (f64::from(k) * phase).sin())
                .sum();
            0.1 * voice / power.sqrt()
        })
        .collect()
}

/// Harmonics that get softer by the octave, as a voice's do: `count` of them,
/// each `k` to the power of -`by`.
fn harmonics(count: i32, by: f64) -> Vec<f64> {
    (1..=count).map(|k| f64::from(k).powf(-by)).collect()
}

/// A room 5 dB under the voice was not told in less than a second of singing,
/// nor under a note held so evenly that nothing swells.
#[test]
fn a_noisy_room_is_told_in_a_moment_and_under_an_even_note() {
    let room = 0.1 * pow2(-5.0 / 6.02);
    for secs in [0.3, 0.5, 1.0] {
        let m = in_noise(&swelling(secs, 0.0).0, |_| room);
        assert!(m.is_low_snr(), "{secs} s: {} dB", m.snr_db);
    }
    // The harmonics of the lowest two are too close together to look between.
    for hz in [68.0, 75.0, 110.0, 220.0, 440.0] {
        let note = even_voice(4.0, &harmonics(10, 1.0), |_| hz);
        let m = in_noise(&note, |_| 1e-4);
        assert!(!m.is_low_snr(), "a note of {hz} Hz: {} dB", m.snr_db);
        if hz > 100.0 {
            let m = in_noise(&note, |_| room);
            assert_close(m.snr_db, 6.2, 1.5, "an even note in noise");
        }
    }
}

/// A wide vibrato's harmonics sweep over all that is between them high up,
/// where a bright voice has much of its loudness: what is there is no noise,
/// and hides none.
#[test]
fn a_wide_vibrato_is_not_noise_and_hides_none() {
    let bright = harmonics(30, 0.3);
    let room = 0.1 * pow2(-5.0 / 6.02);
    for hz in [180.0, 300.0, 400.0] {
        for (secs, rate) in [(0.3, 5.0), (0.3, 6.0), (0.5, 5.5), (1.0, 6.0)] {
            let wide = |t: f64| hz * pow2(1.2 * (2.0 * PI * rate * t).sin() / 12.0);
            let sung = even_voice(secs, &bright, wide);
            let m = in_noise(&sung, |_| 1e-4);
            assert!(!m.is_low_snr(), "{hz} Hz, {secs} s: {} dB", m.snr_db);
            let m = in_noise(&sung, |_| room);
            assert!(m.is_low_snr(), "{hz} Hz, {secs} s, noisy: {} dB", m.snr_db);
        }
    }
}

/// The mains' hum has a pitch: in the pauses it passed for singing, and under
/// a voice it doesn't show in how evenly that repeats.
#[test]
fn the_mains_hum_is_told_and_a_note_on_its_lines_is_not() {
    for mains in [50.0, 60.0] {
        // Twice the mains is loudest, as of a lamp or a transformer.
        let hum = even_voice(4.0, &[0.3, 1.0, 0.2, 0.5, 0.1, 0.3, 0.1, 0.2], |_| mains);
        for (secs, pause) in [(0.8, 0.0), (4.0, 0.0), (4.0, 0.25)] {
            let singing = swelling(secs, pause).0;
            let humming: Vec<f64> = singing.iter().zip(&hum).map(|(v, h)| v + 0.5 * h).collect();
            let m = in_noise(&humming, |_| 1e-4);
            assert!(
                m.is_low_snr(),
                "{mains} Hz, {secs} s, {pause}: {} dB",
                m.snr_db
            );
            assert!(
                m.snr_db > 3.0,
                "{mains} Hz, {secs} s, {pause}: {} dB",
                m.snr_db
            );
        }
        // Alone it is no singing: in a take that is mostly pauses, a faint one
        // was as loud as what was taken for the voice.
        let singing = swelling(4.0, 0.7).0;
        let humming: Vec<f64> = singing.iter().zip(&hum).map(|(v, h)| v + 0.1 * h).collect();
        let m = in_noise(&humming, |_| 1e-4);
        assert_close(m.snr_db, 17.0, 3.0, "a faint hum");
        // Every line of a note of twice the mains is one of theirs. (66 Hz is
        // lower than a pitch is looked for: how low the note is isn't known.)
        for hz in [2.0 * mains, 66.0] {
            let wavering = |t: f64| hz * pow2(0.2 * (2.0 * PI * 5.0 * t).sin() / 12.0);
            let m = in_noise(&even_voice(4.0, &harmonics(10, 1.0), wavering), |_| 1e-4);
            assert!(!m.is_low_snr(), "a note of {hz} Hz: {} dB", m.snr_db);
        }
    }
}

/// A trill's harmonics leap over the mains' lines between its two notes, and a
/// wide vibrato's sweep over them. They were taken for the mains, and the clean
/// take read "Low SNR". A loud hum is one all the same, if the trill leaves
/// enough of its lines alone.
#[test]
fn a_trill_or_a_wide_vibrato_is_no_hum() {
    let hz_of = |midi: f64| 440.0 * pow2((midi - 69.0) / 12.0);
    for (middle, clear) in [(56.0, true), (58.0, false), (61.0, false), (62.0, true)] {
        // Loudest around 700 Hz, as an open vowel is.
        let vowel = |k: i32| {
            let off = (f64::from(k) * hz_of(middle) - 700.0) / 200.0;
            1.0 / (1.0 + off * off) + 0.03
        };
        let vowel: Vec<f64> = (1..=16).map(vowel).collect();
        // Eight notes a second, a whole tone apart.
        let trill = |t: f64| hz_of(middle + (4.0 * (2.0 * PI * 4.0 * t).sin()).tanh());
        let trill = even_voice(4.0, &vowel, trill);
        let m = in_noise(&trill, |_| 1e-3);
        assert!(!m.is_low_snr(), "a trill on {middle}: {} dB", m.snr_db);
        for mains in [50.0, 60.0].into_iter().filter(|_| clear) {
            let hum = even_voice(4.0, &[0.3, 1.0, 0.2, 0.5, 0.1, 0.3, 0.1, 0.2], |_| mains);
            let humming: Vec<f64> = trill.iter().zip(&hum).map(|(v, h)| v + 0.5 * h).collect();
            let m = in_noise(&humming, |_| 1e-3);
            assert!(m.is_low_snr(), "{mains} Hz, {middle}: {} dB", m.snr_db);
        }
    }
    for (middle, rate, wide, by) in [
        (60.4, 3.6, 0.8, 1.0),
        (60.4, 3.6, 0.8, 1.5),
        (55.4, 5.0, 1.5, 1.5),
    ] {
        let vibrato = |t: f64| hz_of(middle + wide * (2.0 * PI * rate * t).sin());
        let m = in_noise(&even_voice(3.0, &harmonics(16, by), vibrato), |_| 1e-4);
        assert!(
            !m.is_low_snr(),
            "a vibrato of {rate} Hz, {wide}: {} dB",
            m.snr_db
        );
    }
    // Too low to have a pitch that is looked for, and gliding.
    let low = |t: f64| 58.0 * pow2((PI * t).sin() / 12.0);
    let m = in_noise(&even_voice(3.0, &harmonics(16, 1.0), low), |_| 1e-4);
    assert!(!m.is_low_snr(), "a very low voice: {} dB", m.snr_db);
}

/// A note can end in a creak: pulses too slow and too uneven to have a pitch.
/// It passed for a pause in a loud room, though the moment before the note was
/// far quieter. Where a room is as loud as that, it is so at every moment.
#[test]
fn a_creak_is_no_noise_and_a_room_that_wavers_is() {
    let sr = SR as f64;
    for seed in 0..6 {
        let mut rng = DartRandom::new(seed);
        let lead = (0.15 * sr) as usize;
        let (singing, level) = swelling(1.5, 0.0);
        let mut take = vec![0.0; lead];
        take.extend(singing);
        let from = take.len();
        take.resize(from + sr as usize, 0.0);
        let mut pulse = 0.0;
        while pulse < 0.95 {
            let at = from + (pulse * sr) as usize;
            let loud = 0.22 + 0.2 * rng.next_double();
            for (i, v) in take[at..].iter_mut().take(4800).enumerate() {
                let t = i as f64 / sr;
                let ring = |hz: f64| (2.0 * PI * hz * t).sin() * (-t * 250.0).exp();
                *v += loud * (ring(700.0) + ring(1100.0));
            }
            pulse += 0.02 + 0.02 * rng.next_double();
        }
        let breath = |i: usize| level.get(i.wrapping_sub(lead)).map_or(0.0, |v| 0.35 * v);
        let m = in_noise(&take, |i| breath(i).max(1e-4));
        assert!(!m.is_low_snr(), "a creak {seed}: {} dB", m.snr_db);
    }
    // Traffic: 6 dB up as often as down, loudest in the pauses.
    let singing = swelling(4.0, 0.25).0;
    let room = 0.1 * pow2(-6.0 / 6.02);
    let wavers = |i: usize| room * pow2((PI * (i as f64 / sr - 0.25)).cos());
    let m = in_noise(&singing, wavers);
    assert!(m.is_low_snr(), "a room that wavers: {} dB", m.snr_db);
}

/// `singing` in a `room` of that loudness, with what `of` gives each second.
fn with(singing: &[f64], room: f64, of: impl Fn(f64) -> f64) -> VoiceMetrics {
    let samples: Vec<f64> = singing
        .iter()
        .enumerate()
        .map(|(i, v)| v + of(i as f64 / SR as f64))
        .collect();
    in_noise(&samples, |_| room)
}

/// Tones of `hz`, each of the loudness `level`, at `t`.
fn low_tones(hz: &[f64], level: f64, t: f64) -> f64 {
    let tone = |(i, hz): (usize, &f64)| (2.0 * PI * hz * t + i as f64).sin();
    level * 2f64.sqrt() * hz.iter().enumerate().map(tone).sum::<f64>()
}

/// A room's rumble is lower than the voice. In a take without a pause only what
/// of it is below 47 Hz was heard, and a loud one was not told.
#[test]
fn a_rooms_rumble_is_told_with_pauses_and_without() {
    for pause in [0.0, 0.25] {
        let singing = swelling(4.0, pause).0;
        for hz in [[31.0, 37.0, 43.0], [52.0, 58.0, 71.0], [33.0, 57.0, 89.0]] {
            let m = with(&singing, 1e-4, |t| low_tones(&hz, 0.035, t));
            assert!(m.is_low_snr(), "{hz:?}, {pause}: {} dB", m.snr_db);
            assert!(m.snr_db > 2.0, "{hz:?}, {pause}: {} dB", m.snr_db);
            let m = with(&singing, 1e-4, |t| low_tones(&hz, 0.008, t));
            assert!(!m.is_low_snr(), "a soft {hz:?}: {} dB", m.snr_db);
        }
    }
}

/// A faint hum of one or two lines, or a rumble, has a pitch: in a take that is
/// mostly rests it passed for the singing, and the take read "Low SNR (0 dB)". A
/// loud one is told, and by how loud the rests are that it fills.
#[test]
fn a_faint_hum_in_the_rests_is_no_singing() {
    let hums = [
        &[60.0][..],
        &[60.0, 120.0],
        &[60.0, 72.0, 85.0],
        &[62.0, 71.0, 89.0],
    ];
    let hum = |hz: &[f64], pause: f64, level: f64| {
        let level = level / (hz.len() as f64).sqrt();
        let singing = swelling(4.0, pause).0;
        with(&singing, 1e-4, |t| low_tones(hz, level, t))
    };
    for hz in hums {
        let m = hum(hz, 0.6, 0.014);
        assert!(!m.is_low_snr(), "a faint {hz:?}: {} dB", m.snr_db);
    }
    for (hz, pause) in [
        (hums[0], 0.6),
        (hums[1], 0.6),
        (hums[1], 0.25),
        (hums[3], 0.25),
    ] {
        let m = hum(hz, pause, 0.035);
        assert!(m.is_low_snr(), "a loud {hz:?}, {pause}: {} dB", m.snr_db);
        assert!(m.snr_db > 3.0, "a loud {hz:?}, {pause}: {} dB", m.snr_db);
    }
    // A bass whose voice flips up now and then, for so short a time that the low
    // note is still heard, under the high one: he sings softly, and it's no hum
    // in a take whose pause is far quieter.
    let sr = SR as f64;
    let bass = |t: f64| if t % 0.5 < 0.03 { 280.0 } else { 70.0 };
    let bass: Vec<f64> = even_voice(6.0, &harmonics(20, 0.7), bass)
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let t = i as f64 / sr;
            let sung = (100.0 * (4.0 - t)).clamp(0.0, 1.0);
            v * sung * pow2(-2.0 * (PI * t).cos())
        })
        .collect();
    let m = in_noise(&bass, |_| 1e-4);
    assert!(m.snr_db > 40.0, "a bass whose voice flips: {} dB", m.snr_db);
}

/// Under a low voice there is no room to look for a rumble. One or two frames
/// whose pitch was misread an octave or two up said that all of the voice was
/// below it, and a clean phrase in one breath read "Low SNR". Under a loud hum
/// too only a few frames have a pitch with room below, and what they say holds.
#[test]
fn a_few_misread_frames_are_not_a_low_voices_noise() {
    let sr = SR as f64;
    for (hz, up) in [(70.0, 3.0), (70.0, 4.0), (76.0, 4.0)] {
        let misread = |t: f64| (1.0..1.04).contains(&t);
        let wavers = |t: f64| pow2(0.3 * (2.0 * PI * 5.0 * t).sin() / 12.0);
        let low = |t: f64| hz * if misread(t) { up } else { wavers(t) };
        // The voice swells, and its breath with it.
        let level = |i: usize| pow2(-(PI * i as f64 / sr).cos());
        let sung: Vec<f64> = even_voice(4.0, &harmonics(20, 0.7), low)
            .iter()
            .enumerate()
            .map(|(i, v)| v * level(i))
            .collect();
        let m = in_noise(&sung, |i| 0.003 * level(i));
        assert!(!m.is_low_snr(), "{hz} Hz, {up}: {} dB", m.snr_db);
    }
    for (secs, pause) in [(4.0, 0.5), (4.0, 0.6), (2.0, 0.5)] {
        let singing = swelling(secs, pause).0;
        let m = with(&singing, 1e-4, |t| low_tones(&[60.0], 0.05, t));
        assert!(
            m.is_low_snr(),
            "a loud hum, {secs} s, {pause}: {} dB",
            m.snr_db
        );
    }
}

/// What is too low to hear is no noise: a draft, a step, an offset from zero
/// that stays or wanders. A clean take with one half as loud as the voice read
/// "Low SNR".
#[test]
fn what_is_too_low_to_hear_is_no_noise() {
    for pause in [0.0, 0.25] {
        let singing = swelling(4.0, pause).0;
        for (hz, level) in [(0.3, 0.1), (3.0, 0.1), (8.0, 0.05), (15.0, 0.04)] {
            let m = with(&singing, 1e-4, |t| low_tones(&[hz], level, t));
            assert!(!m.is_low_snr(), "{hz} Hz, {pause}: {} dB", m.snr_db);
        }
        let m = with(&singing, 1e-4, |_| 0.1);
        let without = with(&singing, 1e-4, |_| 0.0);
        assert_close(m.snr_db, without.snr_db, 1.0, "an offset");
    }
}

/// Nor does it make the voice louder: a noisy take with an offset from zero as
/// large as the voice, or with a slow wander, passed for a clean one.
#[test]
fn what_is_too_low_to_hear_hides_no_noise() {
    let room = 0.1 * pow2(-5.0 / 6.02);
    for pause in [0.0, 0.25] {
        let singing = swelling(4.0, pause).0;
        let without = with(&singing, room, |_| 0.0).snr_db;
        assert!(without < 7.0, "{without} dB");
        for offset in [0.05, 0.2] {
            let m = with(&singing, room, |_| offset);
            assert_close(m.snr_db, without, 0.5, "an offset");
        }
        let m = with(&singing, room, |t| low_tones(&[0.3], 0.1, t));
        assert_close(m.snr_db, without, 0.5, "a wander");
    }
}

/// In the middle of a wide, fast vibrato's swing a voice's pitch moves so far
/// within a frame that its periods don't match, a bright voice's least of all.
/// The frames there had no pitch, and the note was in pieces.
#[test]
fn a_wide_and_fast_vibrato_has_a_pitch_all_through() {
    for (hz, extent, rate) in [
        (80.0, 1.5, 7.5),
        (90.0, 1.25, 6.0),
        (110.0, 1.5, 6.0),
        (150.0, 1.5, 7.5),
    ] {
        for brightness in [12, 20] {
            // Held for a moment before and after, for a hole's ends.
            let sung = |t: f64| {
                let swung = (t - 0.1).clamp(0.0, 4.0 / 3.0);
                hz * pow2(extent * (2.0 * PI * rate * swung).sin() / 12.0)
            };
            let voice = even_voice(1.6, &harmonics(brightness, 0.0), sung);
            let voice: Vec<f32> = voice.iter().map(|&v| v as f32).collect();
            let m = metrics(&voice, SR);
            for (fr, &f0) in m.f0.iter().enumerate().take(m.frames - 4) {
                let at = sung((fr * 512 + 1024) as f64 / SR as f64);
                let off = 12.0 * (f64::from(f0) / at).log2();
                assert!(
                    off.abs() < 0.8,
                    "{hz} Hz, ±{extent} at {rate} Hz, {brightness} harmonics, frame {fr}: {f0} Hz for {at}"
                );
            }
        }
    }
}

/// So short a look finds a pitch in a breath and in a room's ring as well:
/// only what leads quickly from the note before to the one after is the voice.
#[test]
fn a_second_look_is_believed_only_between_the_pitches_it_leads_to() {
    let moves = |midi: &[f64], unheard: &[usize], unseen: &[usize]| {
        let hz = |m: &f64| (440.0 * pow2((m - 69.0) / 12.0)) as f32;
        let f0: Vec<f32> = midi.iter().map(hz).collect();
        let (all, hole) = (0..midi.len(), 2..5);
        let voiced: Vec<u8> = all.clone().map(|i| u8::from(!hole.contains(&i))).collect();
        let audible: Vec<u8> = all
            .clone()
            .map(|i| u8::from(!unheard.contains(&i)))
            .collect();
        let again: Vec<bool> = all.map(|i| !unseen.contains(&i)).collect();
        let filled = quick_moves(&f0, &voiced, &audible, &again);
        assert!(filled.iter().all(|frames| *frames == hole), "{filled:?}");
        !filled.is_empty()
    };
    let swing = [56.4, 56.2, 55.6, 54.4, 53.3, 52.9, 53.0];
    assert!(moves(&swing, &[], &[]));
    // It may turn on the way.
    let turning = [56.4, 56.2, 55.0, 54.0, 53.6, 53.9, 54.4];
    assert!(moves(&turning, &[], &[]));

    assert!(!moves(&swing, &[3], &[]), "silence in it");
    assert!(!moves(&swing, &[], &[4]), "no pitch in it");
    assert!(!moves(&swing[..5], &[], &[]), "nothing after it");
    let octave = [48.0, 48.0, 48.3, 60.4, 48.9, 49.3, 49.3];
    assert!(!moves(&octave, &[], &[]), "a slip of an octave");
    let ring = [57.0, 57.0, 57.1, 57.0, 56.9, 57.1, 57.0];
    assert!(!moves(&ring, &[], &[]), "the ring between two notes");
    let hiss = [57.0, 57.0, 44.0, 71.0, 50.0, 64.0, 64.0];
    assert!(!moves(&hiss, &[], &[]), "a hiss between two notes");
}

/// The noise shows in how far a pitch falls short of repeating, which a second
/// look at a wide vibrato's swing doesn't tell from the swing.
#[test]
fn a_noisy_room_is_told_under_a_low_and_wide_vibrato() {
    for (secs, rate) in [(1.0, 6.0), (1.0, 7.5), (1.5, 6.0), (1.5, 7.5)] {
        let wide = |t: f64| 95.0 * pow2(1.5 * (2.0 * PI * rate * t).cos() / 12.0);
        let sung = even_voice(secs, &harmonics(20, 0.0), wide);
        let m = in_noise(&sung, |_| 0.08);
        assert!(m.is_low_snr(), "{secs} s at {rate} Hz: {} dB", m.snr_db);
    }
}
