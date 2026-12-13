//! Sung phrases for the end-to-end note-change tests: audio synthesized at
//! 48 kHz (the rate every recording, import and Live analyses at), the
//! truth of what each analysis frame's window holds, the app's own two
//! analyses of it (the take's and Live's), and the judge of their steady
//! frames.

use std::f64::consts::PI;

use vocara_model::models::voice_metrics::SteadyStream;

use super::super::{compute_voice_metrics, AnalysisParams, LiveVoiceAnalyzer};

/// The analysis framing: 512 samples a frame, a 2048-sample window.
pub const HOP: usize = 512;
pub const WIN: usize = 2048;

/// How a phrase sounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timbre {
    /// Three partials, nothing over 2 kHz: the seeded take's voice, whose
    /// ring reads the noise floor on a note and spikes some 35 dB where a
    /// window holds two.
    Plain,
    /// A harmonic voice (−6 dB an octave) through the formants of an open
    /// vowel, up to 5 kHz: a ring and an H1−H2 that move with the
    /// harmonics as a voice's do.
    Voice,
}

/// xorshift64*: deterministic numbers for jitter and random phrases.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> f64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform in `lo..hi`.
    pub fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next()
    }
}

/// One sung phrase, built sample by sample: the note's pitch (its
/// contour, in semitones over `base_hz`, without the vibrato or the
/// jitter), whether the voice sounds, and which held note each sample is.
pub struct Phrase {
    pub sr: f64,
    pub base_hz: f64,
    pub timbre: Timbre,
    /// Vibrato: times a second, semitones either way, phase at the start.
    pub rate: f64,
    pub extent: f64,
    pub phase: f64,
    /// Pitch jitter: up to this many cents either way, a new value every
    /// 5 ms (linearly between).
    pub jitter_cents: f64,
    pub seed: u64,
    contour: Vec<f64>,
    on: Vec<bool>,
    note: Vec<i32>,
    noise: Vec<bool>,
    odd_off: Vec<bool>,
    level: f64,
    open: Option<i32>,
    notes: i32,
}

impl Phrase {
    pub fn new(base_hz: f64, timbre: Timbre) -> Self {
        Phrase {
            sr: 48000.0,
            base_hz,
            timbre,
            rate: 5.5,
            extent: 0.0,
            phase: 0.0,
            jitter_cents: 0.0,
            seed: 1,
            contour: Vec::new(),
            on: Vec::new(),
            note: Vec::new(),
            noise: Vec::new(),
            odd_off: Vec::new(),
            level: 0.0,
            open: None,
            notes: 0,
        }
    }

    pub fn vibrato(mut self, rate: f64, extent: f64, phase: f64) -> Self {
        (self.rate, self.extent, self.phase) = (rate, extent, phase);
        self
    }

    pub fn jitter(mut self, cents: f64, seed: u64) -> Self {
        (self.jitter_cents, self.seed) = (cents, seed);
        self
    }

    pub fn len(&self) -> usize {
        self.contour.len()
    }

    fn samples_in(&self, ms: f64) -> usize {
        (ms / 1000.0 * self.sr).round() as usize
    }

    fn open_note(&mut self) -> i32 {
        *self.open.get_or_insert_with(|| {
            self.notes += 1;
            self.notes - 1
        })
    }

    fn push(&mut self, contour: f64, on: bool, note: i32) {
        self.contour.push(contour);
        self.on.push(on);
        self.note.push(note);
        self.noise.push(false);
        self.odd_off.push(false);
    }

    /// Silence: the note ends.
    pub fn rest(&mut self, ms: f64) -> &mut Self {
        self.open = None;
        for _ in 0..self.samples_in(ms) {
            self.push(self.level, false, -1);
        }
        self
    }

    /// Holds the current pitch (a new note after a rest, a step or a glide).
    pub fn hold(&mut self, ms: f64) -> &mut Self {
        let note = self.open_note();
        for _ in 0..self.samples_in(ms) {
            self.push(self.level, true, note);
        }
        self
    }

    /// Moves to `to` at once: the next hold is a new note.
    pub fn step(&mut self, to: f64) -> &mut Self {
        self.glide(to, 0.0)
    }

    /// Moves to `to` evenly over `ms`, between notes: the next hold is a
    /// new note.
    pub fn glide(&mut self, to: f64, ms: f64) -> &mut Self {
        self.open = None;
        let n = self.samples_in(ms);
        let from = self.level;
        for i in 0..n {
            let at = (i as f64 + 0.5) / n as f64;
            self.push(from + (to - from) * at, true, -1);
        }
        self.level = to;
        self
    }

    /// Slides to `to` evenly over `ms` within the note (no change of
    /// note: the pitch is the note's, moving).
    pub fn slide(&mut self, to: f64, ms: f64) -> &mut Self {
        let note = self.open_note();
        let n = self.samples_in(ms);
        let from = self.level;
        for i in 0..n {
            let at = (i as f64 + 0.5) / n as f64;
            self.push(from + (to - from) * at, true, note);
        }
        self.level = to;
        self
    }

    /// A breathy dropout within the note: `ms` of noise in place of the
    /// voice.
    pub fn dropout(&mut self, ms: f64) -> &mut Self {
        let note = self.open_note();
        for _ in 0..self.samples_in(ms) {
            self.push(self.level, true, note);
            *self.noise.last_mut().unwrap() = true;
        }
        self
    }

    /// `ms` of the note with its odd harmonics gone: periodic at half its
    /// period, so the pitch tracker reads it an octave up.
    pub fn octave_slip(&mut self, ms: f64) -> &mut Self {
        let note = self.open_note();
        for _ in 0..self.samples_in(ms) {
            self.push(self.level, true, note);
            *self.odd_off.last_mut().unwrap() = true;
        }
        self
    }

    /// The pitch actually sung at each sample: contour, vibrato, jitter.
    fn sung_pitch(&self) -> Vec<f64> {
        let mut rng = Rng(self.seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
        let knot = self.samples_in(5.0).max(1);
        let knots: Vec<f64> = (0..self.len() / knot + 2)
            .map(|_| self.jitter_cents / 100.0 * (2.0 * rng.next() - 1.0))
            .collect();
        (0..self.len())
            .map(|i| {
                let t = i as f64 / self.sr;
                let (k, frac) = (i / knot, (i % knot) as f64 / knot as f64);
                let jitter = knots[k] + (knots[k + 1] - knots[k]) * frac;
                self.contour[i]
                    + self.extent * (2.0 * PI * self.rate * t + self.phase).sin()
                    + jitter
            })
            .collect()
    }

    /// The phrase's audio: phase-continuous, 16-bit as a recorded file is.
    pub fn samples(&self) -> Vec<f32> {
        let n = self.len();
        let pitch = self.sung_pitch();
        // The voice's envelope: 30 ms raised-cosine ramps at each start and
        // end of its sounding, 3 ms either side of a dropout.
        let ramp = |len: f64, at: f64| {
            if at >= len {
                1.0
            } else {
                0.5 - 0.5 * (PI * at / len).cos()
            }
        };
        let (attack, edge) = (self.sr * 0.030, self.sr * 0.003);
        let mut amp = vec![0.0f64; n];
        let mut i = 0;
        while i < n {
            if !self.on[i] {
                i += 1;
                continue;
            }
            let start = i;
            while i < n && self.on[i] {
                i += 1;
            }
            for (j, a) in amp.iter_mut().enumerate().take(i).skip(start) {
                *a = ramp(attack, (j - start) as f64).min(ramp(attack, (i - 1 - j) as f64));
            }
        }
        let mut voice = vec![0.0f64; n];
        for (j, v) in voice.iter_mut().enumerate() {
            if self.noise[j] {
                continue;
            }
            // Distance to the nearest dropout sample, for its ramps.
            *v = 1.0;
        }
        for j in 0..n {
            if self.noise[j] {
                let lo = j.saturating_sub(edge as usize);
                let hi = (j + edge as usize + 1).min(n);
                for (k, v) in voice.iter_mut().enumerate().take(hi).skip(lo) {
                    if !self.noise[k] {
                        *v = v.min(ramp(edge, k.abs_diff(j) as f64));
                    }
                }
            }
        }
        let mut rng = Rng(self.seed ^ 0x5151_2727_b3b3_c9c9);
        let mut out = Vec::with_capacity(n);
        let mut phase = 0.0f64;
        let mut gains: Vec<f64> = Vec::new();
        let norm = self.norm();
        for j in 0..n {
            let hz = self.base_hz * 2f64.powf(pitch[j] / 12.0);
            phase += 2.0 * PI * hz / self.sr;
            if phase > 2.0 * PI * 1e6 {
                phase -= 2.0 * PI * 1e6;
            }
            if j % 32 == 0 {
                gains = self.harmonic_gains(hz, self.odd_off[j]);
            }
            let mut v = 0.0;
            for (k, g) in gains.iter().enumerate() {
                if *g != 0.0 {
                    v += g * ((k + 1) as f64 * phase).sin();
                }
            }
            v *= norm * amp[j] * voice[j];
            if self.noise[j] {
                v += 0.08 * amp[j] * (2.0 * rng.next() - 1.0);
            }
            out.push(((v * 32767.0).round() / 32768.0) as f32);
        }
        out
    }

    /// The scale that puts the voice near 0.5 peak at the base pitch.
    fn norm(&self) -> f64 {
        match self.timbre {
            Timbre::Plain => 1.0,
            Timbre::Voice => 0.5 / self.harmonic_gains(self.base_hz, false).iter().sum::<f64>(),
        }
    }

    /// Each harmonic's amplitude at `hz`.
    fn harmonic_gains(&self, hz: f64, odd_off: bool) -> Vec<f64> {
        let mut gains = match self.timbre {
            Timbre::Plain => vec![0.25, 0.1, 0.05],
            Timbre::Voice => {
                // An open vowel's formants (Hz, bandwidth), each a two-pole
                // resonance at unity gain at 0 Hz.
                const FORMANTS: [(f64, f64); 4] = [
                    (700.0, 80.0),
                    (1220.0, 90.0),
                    (2600.0, 120.0),
                    (3300.0, 150.0),
                ];
                let top = 5000.0f64.min(0.45 * self.sr);
                (1..)
                    .map(|k| k as f64 * hz)
                    .take_while(|f| *f < top)
                    .enumerate()
                    .map(|(k, f)| {
                        let envelope: f64 = FORMANTS
                            .iter()
                            .map(|&(fc, bw)| {
                                let c2 = fc * fc + bw * bw / 4.0;
                                c2 / ((c2 - f * f).powi(2) + (bw * f).powi(2)).sqrt()
                            })
                            .product();
                        // Fade the top harmonic in and out as the pitch
                        // moves it across 5 kHz.
                        let fade = ((top - f) / 300.0).clamp(0.0, 1.0);
                        envelope * fade / (k + 1) as f64
                    })
                    .collect()
            }
        };
        if odd_off {
            for (k, g) in gains.iter_mut().enumerate() {
                if k % 2 == 0 {
                    *g = 0.0;
                }
            }
        }
        gains
    }

    /// What each analysis frame's window holds.
    pub fn truth(&self) -> Truth {
        let n = self.len();
        let frames = super::super::stft_frame_count(n, WIN, HOP);
        let least = self.samples_in(5.0);
        let mut truth = Truth {
            span: vec![0.0; frames],
            pure: vec![None; frames],
            near: vec![None; frames],
            excused: vec![false; frames],
        };
        let mut held: Vec<f64> = Vec::with_capacity(WIN);
        for fr in 0..frames {
            let (from, to) = (fr * HOP, (fr * HOP + WIN).min(n));
            held.clear();
            let mut one: Option<i32> = None;
            let mut pure = to - from == WIN;
            for i in from..to {
                if self.noise[i] || self.odd_off[i] {
                    truth.excused[fr] = true;
                }
                if self.on[i] && !self.noise[i] {
                    held.push(self.contour[i]);
                }
                let note = self.note[i];
                let clean = note >= 0 && self.on[i] && !self.noise[i] && !self.odd_off[i];
                if !clean || *one.get_or_insert(note) != note {
                    pure = false;
                }
            }
            if pure {
                truth.pure[fr] = one.map(|n| n as usize);
            }
            if held.len() >= 2 * least {
                held.sort_by(f64::total_cmp);
                truth.span[fr] = held[held.len() - least] - held[least - 1];
            }
            // The note sounding nearest the window's middle.
            let mid = fr * HOP + WIN / 2;
            truth.near[fr] = (0..WIN)
                .flat_map(|d| [mid.checked_sub(d), Some(mid + d)])
                .flatten()
                .filter(|&i| i < n)
                .find(|&i| self.note[i] >= 0 && self.on[i])
                .map(|i| self.note[i] as usize);
        }
        truth
    }
}

/// What each analysis frame's window holds.
pub struct Truth {
    /// How far apart the two pitches farthest apart are that it holds at
    /// least 5 ms of each of (the notes' pitches, without the vibrato), in
    /// semitones: over half a semitone, it holds two notes.
    pub span: Vec<f64>,
    /// The held note filling the whole window, if one does.
    pub pure: Vec<Option<usize>>,
    /// The held note nearest the window's middle.
    pub near: Vec<Option<usize>>,
    /// It holds a dropout or a tracker's octave slip: its timbre is the
    /// audio's own, not a note's.
    pub excused: Vec<bool>,
}

/// Two notes in one window: the frames the rule must keep out.
pub const TWO_NOTES_SEMITONES: f64 = 0.5;

/// How far a steady frame's Ring or H1−H2 may read outside the range its
/// note's own frames (those whose whole window holds it) span, in dB.
pub const SPIKE_DB: f64 = 3.0;

/// How near a change (a frame holding two notes) a lost frame of a note is
/// the change's, in frames: the cut's own reach and a little.
pub const NEAR_CHANGE_FRAMES: usize = 6;

/// What one analysis of a phrase lets through and what it loses, judged on
/// the symptom: the frames a note change spikes, and the notes' own.
#[derive(Debug, Default)]
pub struct Verdict {
    /// Steady frames whose window holds two notes.
    pub two_notes: Vec<usize>,
    /// Steady frames whose Ring or H1−H2 reads more than [`SPIKE_DB`]
    /// outside their note's range, and by how much.
    pub spikes: Vec<(usize, f64)>,
    /// Frames whose window holds one note alone, voiced, left out of the
    /// steady frames though no change, silence, dropout or tracker slip is
    /// near: a real sung frame lost.
    pub stray: Vec<usize>,
    /// The most frames of one note lost beside one change.
    pub most_lost_at_a_change: usize,
    /// Notes with no steady frame at all.
    pub notes_gone: usize,
}

impl Verdict {
    /// Whether no steady frame spikes, no more than `two_notes` steady
    /// frames hold two notes, no note is gone, and the phrase loses no more
    /// than `stray` frames away from a change, nor a note more than
    /// `at_a_change` beside one.
    pub fn holds(&self, two_notes: usize, stray: usize, at_a_change: usize) -> bool {
        self.two_notes.len() <= two_notes
            && self.spikes.is_empty()
            && self.stray.len() <= stray
            && self.most_lost_at_a_change <= at_a_change
            && self.notes_gone == 0
    }
}

/// Judges `a`'s steady frames against what each frame's window holds.
pub fn judge(truth: &Truth, a: &Analysed) -> Verdict {
    let n = truth.span.len().min(a.steady.len());
    let mut v = Verdict::default();
    let two: Vec<bool> = (0..n)
        .map(|fr| truth.span[fr] > TWO_NOTES_SEMITONES)
        .collect();
    v.two_notes = (0..n).filter(|&fr| two[fr] && a.steady[fr]).collect();
    // Each note's range: what its own frames read, whatever the mask.
    let notes = truth.pure.iter().flatten().max().map_or(0, |&m| m + 1);
    let range = |curve: &[f64], note: usize| {
        let mut lo_hi: Option<(f64, f64)> = None;
        let frames = curve[..n].iter().zip(&truth.pure[..n]).zip(&a.voiced[..n]);
        for ((&v, &pure), &voiced) in frames {
            if pure == Some(note) && voiced && v.is_finite() {
                let (lo, hi) = lo_hi.get_or_insert((v, v));
                *lo = lo.min(v);
                *hi = hi.max(v);
            }
        }
        lo_hi
    };
    let ranges: Vec<[Option<(f64, f64)>; 2]> = (0..notes)
        .map(|note| [range(&a.ring, note), range(&a.h1h2, note)])
        .collect();
    for fr in 0..n {
        if !a.steady[fr] || truth.excused[fr] {
            continue;
        }
        // A note shorter than a window has no frame of its own, and no
        // range to judge by: the last such has no entry at all.
        let Some(&note_ranges) = truth.near[fr].and_then(|note| ranges.get(note)) else {
            continue;
        };
        for (curve, r) in [&a.ring, &a.h1h2].into_iter().zip(note_ranges) {
            if let Some((lo, hi)) = r {
                let off = (lo - curve[fr]).max(curve[fr] - hi);
                if curve[fr].is_finite() && off > SPIKE_DB {
                    v.spikes.push((fr, off));
                }
            }
        }
    }
    // The frames near a change, and near an edge (silence, a dropout, a
    // slip) whose own cut is the voicing's.
    let mut near_change = vec![false; n];
    let mut near_edge = vec![false; n];
    for fr in 0..n {
        if two[fr] {
            let lo = fr.saturating_sub(NEAR_CHANGE_FRAMES);
            near_change[lo..(fr + NEAR_CHANGE_FRAMES + 1).min(n)].fill(true);
        }
        if !a.voiced[fr] || truth.excused[fr] {
            near_edge[fr.saturating_sub(4)..(fr + 5).min(n)].fill(true);
        }
    }
    let lost = |fr: usize| truth.pure[fr].is_some() && a.voiced[fr] && !a.steady[fr];
    v.stray = (0..n)
        .filter(|&fr| lost(fr) && !near_change[fr] && !near_edge[fr])
        .collect();
    // Each run of lost frames beside a change, per note.
    let mut fr = 0;
    while fr < n {
        if lost(fr) && near_change[fr] && !near_edge[fr] {
            let (start, note) = (fr, truth.pure[fr]);
            while fr < n && lost(fr) && truth.pure[fr] == note {
                fr += 1;
            }
            v.most_lost_at_a_change = v.most_lost_at_a_change.max(fr - start);
        } else {
            fr += 1;
        }
    }
    for note in 0..notes {
        let own: Vec<usize> = (0..n)
            .filter(|&fr| truth.pure[fr] == Some(note) && a.voiced[fr] && !near_edge[fr])
            .collect();
        if own.len() >= 3 && !own.iter().any(|&fr| a.steady[fr]) {
            v.notes_gone += 1;
        }
    }
    v
}

/// One analysis of a phrase: per frame, voiced, the pitch, the steady mask
/// and the two curves the change spikes.
pub struct Analysed {
    pub voiced: Vec<bool>,
    /// The f0 the analysis shows (the take's median; Live's trailing one).
    pub f0: Vec<f64>,
    /// Each frame's own YIN pitch, unsmoothed, where voiced.
    pub f0_raw: Vec<f64>,
    pub steady: Vec<bool>,
    pub ring: Vec<f64>,
    pub h1h2: Vec<f64>,
}

/// The take's analysis, as the app runs it.
pub fn take(samples: &[f32]) -> Analysed {
    let m = compute_voice_metrics(samples, 48000, AnalysisParams::default());
    let raw = raw_take_pitch(samples);
    let voiced: Vec<bool> = (0..m.frames).map(|fr| m.is_voiced(fr)).collect();
    Analysed {
        f0_raw: (0..m.frames)
            .map(|fr| if voiced[fr] { raw[fr] } else { f64::NAN })
            .collect(),
        voiced,
        f0: m.f0.iter().map(|&v| f64::from(v)).collect(),
        steady: m.steady_frames(),
        ring: m.ring.iter().map(|&v| f64::from(v)).collect(),
        h1h2: m.h1h2.iter().map(|&v| f64::from(v)).collect(),
    }
}

/// The take's per-frame YIN pitch before its median, worked out as the
/// analysis does (the same decimated signal and centred windows).
pub fn raw_take_pitch(samples: &[f32]) -> Vec<f64> {
    use super::super::filter::decimate;
    use super::super::{pad_slice_into, stft_frame_count, yin_pitch};
    let frames = stft_frame_count(samples.len(), WIN, HOP);
    let sig = decimate(samples, 2, 48000.0);
    let mut window = vec![0.0f32; WIN / 2];
    (0..frames)
        .map(|fr| {
            let centre = ((fr * HOP) as f64 + WIN as f64 / 2.0) / 2.0;
            let start = centre.round() as i64 - (WIN / 4) as i64;
            pad_slice_into(&mut window, &sig, start, sig.len());
            yin_pitch(&window, 24000.0).f0
        })
        .collect()
}

/// Live's analysis, as the monitor runs it: the analyzer fed 512-sample
/// chunks, each frame's pitch into the steady stream as it comes.
pub fn live(samples: &[f32], pitch: impl Fn(&super::super::LiveFrame) -> f64) -> Analysed {
    let mut analyzer = LiveVoiceAnalyzer::new(48000, AnalysisParams::default());
    let mut stream: SteadyStream<usize> = SteadyStream::new(HOP as i64, WIN as i64, 48000);
    let mut a = Analysed {
        voiced: Vec::new(),
        f0: Vec::new(),
        f0_raw: Vec::new(),
        steady: Vec::new(),
        ring: Vec::new(),
        h1h2: Vec::new(),
    };
    let mut steady = Vec::new();
    for chunk in samples.chunks(512) {
        analyzer.add_samples(chunk, |f| {
            let voiced = f.active && f.f0_confidence > 0.0;
            let fr = a.voiced.len();
            a.voiced.push(voiced);
            a.f0.push(f.f0);
            a.f0_raw.push(f.f0_raw);
            a.ring.push(f.ring);
            a.h1h2.push(f.h1h2);
            stream.push(voiced.then(|| pitch(&f)), f.ring, fr, |fr| steady.push(fr));
        });
    }
    stream.finish(|fr| steady.push(fr));
    a.steady = vec![false; a.voiced.len()];
    for fr in steady {
        a.steady[fr] = true;
    }
    a
}
