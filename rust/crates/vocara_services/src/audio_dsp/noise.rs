//! How far a take's singing stands above its noise: the room's, and the hum
//! of the mains.

use std::f64::consts::LN_10;

use vocara_model::util::dart_num::compare_f64;

use super::fft::{hanning, RealFft};
use super::filter::{butterworth_hp, Biquad, BiquadState};
use super::VOICED_CONFIDENCE;

/// What is lower than this nobody hears, in Hz: a draft on the microphone, a
/// step on its stand, a circuit's slow wander or its constant offset from zero.
/// It is no noise, nor does it make the voice louder. (The filter takes 28 dB
/// off 8 Hz, 10 off 15 Hz, 4 off 20 Hz and 1 off 30 Hz.)
const HEARD_FROM_HZ: f64 = 18.0;

/// How long the voice is silent in a pause, in seconds, at least: longer than
/// in a consonant.
const PAUSE_SECONDS: f64 = 0.2;

/// Quieter than any room, in dBFS: what a noise gate or an edit leaves.
const NO_ROOM_DBFS: f64 = -120.0;

/// How much louder the pauses may be than the noise under the singing gets, in
/// dB, and still be the room's.
const PAUSE_OVER_SUNG_DB: f64 = 6.0;

/// How far under its pauses a take's quietest moment is, in dB, when it may be
/// the voice that is heard in them: no room is ever so much quieter than it is
/// at most times.
const PAUSE_OVER_QUIETEST_DB: f64 = 20.0;

/// The fewest sung frames that say how loud the singing is.
const LEAST_FRAMES: usize = 8;

/// How many bins the harmonics must be apart for the noise between them to
/// show. Each spreads over two to either side of it in a Hann window's
/// spectrum, so nearer ones leave nothing between them that isn't theirs: a
/// bass's lowest notes, and more where 2048 samples are a shorter time.
const HARMONIC_BINS: f64 = 4.0;

/// Up to where the harmonics of a wavering voice stay apart, in Hz. Higher up
/// they sweep over what is between them, as many times as far as they are
/// harmonics, and there no more noise is believed than there is below this.
const HARMONICS_APART_HZ: f64 = 1000.0;

/// How much of the voice's swell (in dB for dB) is too much for a room's
/// noise: rooms measure 0 to 0.3, a voice's own breath and roughness 0.5 to 1.
const SWELLS_ALONG: f64 = 0.4;

/// How far the noise between the harmonics may waver, in dB from its
/// quietest tenth to its middle, and still be a room's: one that measures more
/// is the voice's, whose harmonics sweep over the gaps in a wide vibrato.
const ROOM_WAVERS_DB: f64 = 3.0;

/// What a steady noise's quietest quarter is short of all of it, in dB, and
/// for how long the singing must last before that is made up for, in seconds:
/// within less a take is not called noisy by so little.
const QUARTER_SHORT_DB: f64 = 1.0;
const QUARTER_HOLDS_SECONDS: f64 = 0.5;

/// The mains, in Hz, and up to where their harmonics are looked for.
const MAINS_HZ: [f64; 2] = [50.0, 60.0];
const HUM_TOP_HZ: f64 = 1200.0;

/// The hum's window and the step between two, in samples of the decimated
/// signal (about 11 kHz): 0.37 s and a quarter of it. Long enough to tell a
/// line of the mains from a note a few Hz beside it.
const HUM_WINDOW: usize = 4096;
const HUM_HOP: usize = HUM_WINDOW / 4;

/// How many times the power beside it a line of the mains has at least.
const HUM_STANDS_OUT: f64 = 15.0;

/// The fewest windows a line of the mains is heard in, and the fewest such
/// lines that make a hum: one or two may be anything's.
const HUM_WINDOWS: usize = 3;
const HUM_LINES: usize = 3;

/// In more than one of how many frames of a window a harmonic is on a line that
/// is the voice's then. Sung on the line it is there in all of them, but a
/// trill's leaps over the lines between its two notes, and a wide vibrato's
/// sweeps over them.
const SUNG_ONE_IN: usize = 8;

/// How much louder than a hum or a rumble a frame is that has singing in it, in
/// dB: they have a pitch, and alone in a pause they pass for a voice.
const OVER_HUM_DB: f64 = 3.0;

fn db(power: f64) -> f64 {
    10.0 * (power.max(1e-14).ln() / LN_10)
}

fn sorted(mut of: Vec<f64>) -> Vec<f64> {
    of.sort_by(|a, b| compare_f64(*a, *b));
    of
}

/// What turns the squared magnitude of a frame windowed with [window] into the
/// power of its bin.
fn bin_power(window: &[f64]) -> f64 {
    let squares: f64 = window.iter().map(|w| w * w).sum();
    2.0 / (squares * window.len() as f64)
}

/// The value a [share] of the way up in [sorted].
fn at_share(sorted: &[f64], share: f64) -> f64 {
    sorted[(share * (sorted.len() - 1) as f64) as usize]
}

/// Collects what tells a take's noise, frame by frame and beside them, and
/// weighs it at the end. All powers are in full scale squared, so their dB are
/// the loudness curve's dBFS.
pub(crate) struct NoiseMeter {
    bin_hz: f64,
    /// See [`bin_power`].
    bin_power: f64,
    /// Takes out what is too low to hear ([`HEARD_FROM_HZ`]), in two rounds.
    high_pass: Biquad,
    rounds: [BiquadState; 2],
    hop: usize,
    /// The frame's samples without it, the frame windowed and its magnitudes.
    heard: Vec<f32>,
    window: Vec<f64>,
    fft: RealFft,
    frame: Vec<f64>,
    mags: Vec<f64>,
    /// How loud each frame is, in dBFS.
    loudness: Vec<f32>,
    /// Per frame: the power between the harmonics, NaN where they are too
    /// close together (or there is no pitch); that of the two lowest bins; and
    /// that of all below the first harmonic.
    between: Vec<f32>,
    lowest: Vec<f32>,
    below: Vec<f32>,
    hum: HumMeter,
}

impl NoiseMeter {
    /// For frames as long as [window] at [sample_rate], [frames] of them and
    /// each [hop] samples after the one before, and a decimated signal at
    /// [ds_rate].
    pub(crate) fn new(
        sample_rate: f64,
        window: &[f64],
        hop: usize,
        ds_rate: f64,
        frames: usize,
    ) -> Self {
        NoiseMeter {
            bin_hz: sample_rate / window.len() as f64,
            bin_power: bin_power(window),
            high_pass: butterworth_hp(HEARD_FROM_HZ, sample_rate),
            rounds: [BiquadState::default(); 2],
            hop,
            heard: vec![0.0; window.len()],
            window: window.to_vec(),
            fft: RealFft::new(window.len()),
            frame: vec![0.0; window.len()],
            mags: vec![0.0; window.len() / 2 + 1],
            loudness: Vec::with_capacity(frames),
            between: Vec::with_capacity(frames),
            lowest: Vec::with_capacity(frames),
            below: Vec::with_capacity(frames),
            hum: HumMeter::new(ds_rate),
        }
    }

    /// Takes the next frame's [samples] and its pitch.
    pub(crate) fn add_frame(&mut self, samples: &[f32], f0: f64) {
        // Its samples but for the last [hop] were in the frame before.
        let known = if self.loudness.is_empty() {
            self.rounds[0] = BiquadState::settled_at(samples[0]);
            0
        } else {
            self.heard.copy_within(self.hop.min(samples.len()).., 0);
            samples.len().saturating_sub(self.hop)
        };
        let new = &mut self.heard[known..];
        new.copy_from_slice(&samples[known..]);
        for state in &mut self.rounds {
            state.run_in_place(new, self.high_pass);
        }

        let mut squares = 0.0;
        for ((x, &s), &w) in self.frame.iter_mut().zip(&self.heard).zip(&self.window) {
            let s = f64::from(s);
            squares += s * s;
            *x = s * w;
        }
        // The filter rings on where a take is cut to silence, as softly as the
        // quietest room.
        let still = samples.iter().all(|s| (s - samples[0]).abs() < 1e-6);
        let power = squares / samples.len() as f64;
        self.loudness
            .push(db(if still { 0.0 } else { power }) as f32);
        let (mut lowest, mut between, mut before) = (f64::NAN, f64::NAN, f64::NAN);
        let apart = f0 / self.bin_hz;
        if apart >= HARMONIC_BINS {
            self.fft.transform(&self.frame);
            let bins = self.mags.len();
            self.fft.magnitudes_into(&mut self.mags, bins);
            let mags = &self.mags;
            lowest = mags[0] * mags[0] / 2.0 + mags[1] * mags[1];
            (between, before) = power_between(mags, apart, HARMONICS_APART_HZ / f0);
        }
        self.lowest.push((lowest * self.bin_power) as f32);
        self.between.push((between * self.bin_power) as f32);
        self.below.push(((lowest + before) * self.bin_power) as f32);
    }

    /// Takes the next samples of the decimated signal.
    pub(crate) fn add_decimated(&mut self, samples: &[f32]) {
        self.hum.add(samples);
    }

    /// The signal-to-noise ratio, in dB: the median loudness of the sung
    /// frames over the noise; NaN where that can't be told. The quietest tenth
    /// of the take was the noise once, and in a take with less than a tenth of
    /// pauses that is soft singing: most phrases sung in one breath were said
    /// to be badly recorded.
    ///
    /// The room's noise is the median loudness of the pauses: stretches with
    /// no pitch, too long for a consonant. It is under the singing too, where
    /// it shows between the voice's harmonics. So
    /// - pauses much louder than that aren't the room's but whispered, hissed
    ///   or growled;
    /// - without a pause that is the noise, when it stays as it is while the
    ///   voice swells and wavers. The breath in a breathy voice swells with
    ///   it. (A breathy note held as evenly as a room's noise can't be told
    ///   from a clear one in a room that hisses like breath.)
    ///
    /// A room's rumble, lower than the voice, and the hum of the mains are heard
    /// by themselves: a rumble wavers more than a room's hiss does, and is there
    /// whatever the rest under the voice is. A hum has a pitch, so to the pauses
    /// it is singing; and between a voice's harmonics are only some of its lines.
    pub(crate) fn snr_db(
        self,
        periodicity: &[f32],
        voiced: &[u8],
        f0: &[f32],
        frames_per_second: f64,
        half_window: usize,
    ) -> f64 {
        let hum = self.hum.level(voiced, f0, frames_per_second, half_window);
        let loudness = &self.loudness;
        let loud = |&at: &usize| f64::from(loudness[at]);
        // The frames louder than a hum, and the rest. If too few are, all of
        // them count as sung.
        let split = |frames: Vec<usize>, hum: f64| {
            let sung = |at: &usize| loud(at) > hum + OVER_HUM_DB;
            let (sung, rest): (Vec<_>, Vec<_>) = frames.iter().partition(|at| sung(at));
            if sung.len() < LEAST_FRAMES {
                (frames, Vec::new())
            } else {
                (sung, rest)
            }
        };
        let mut frames: Vec<usize> = (0..loudness.len()).filter(|&at| voiced[at] == 1).collect();
        if let Some(hum) = hum {
            frames = split(frames, hum).0;
        }
        if frames.len() < LEAST_FRAMES {
            return f64::NAN;
        }
        // A hum too faint to be told by its lines, and a rumble, are what is
        // lower than the voice. Where they are alone for as long as a pause is,
        // they are the room's noise as much as one.
        let mut hummed = None;
        let below = frames.iter().map(|&at| f64::from(self.below[at]));
        let below = sorted(below.filter(|below| !below.is_nan()).collect());
        if below.len() >= LEAST_FRAMES {
            let (sung, rest) = split(frames, db(at_share(&below, 0.5)));
            if rest.len() as f64 >= PAUSE_SECONDS * frames_per_second {
                hummed = Some(at_share(&sorted(rest.iter().map(loud).collect()), 0.5));
            }
            frames = sung;
        }
        let signal = sorted(frames.iter().map(loud).collect())[frames.len() / 2];

        let (mut lowest, mut below) = (Vec::new(), Vec::new());
        // Each frame's harmonics and noise, in dB. Where the harmonics are too
        // close the noise is what doesn't repeat from period to period.
        let parts: Vec<(f64, f64)> = frames
            .iter()
            .map(|at| {
                let all = 10f64.powf(loud(at) / 10.0);
                let between = f64::from(self.between[*at]);
                let noise = if between.is_nan() {
                    all * (1.0 - f64::from(periodicity[*at]))
                } else {
                    lowest.push(f64::from(self.lowest[*at]));
                    below.push(f64::from(self.below[*at]));
                    between
                };
                (db((all - noise).max(all * 1e-3)), db(noise))
            })
            .collect();
        let middle = |of: Vec<f64>| match of.len() {
            0 => 0.0,
            _ => at_share(&sorted(of), 0.5),
        };
        // Under a low voice there is no room to look, and what a few frames say
        // is below it is the voice itself: their pitch was misread. (A loud hum
        // leaves few frames too, but the others have no pitch.)
        let low = frames
            .iter()
            .filter(|&&at| f0[at] > 0.0 && self.below[at].is_nan());
        let misread =
            below.len() < LEAST_FRAMES.max(frames.len() / 20) && low.count() * 2 > frames.len();
        let rumble = middle(lowest);
        let below = if misread { rumble } else { middle(below) };
        let with_rumble = |noise: f64| db(10f64.powf(noise / 10.0) + rumble);
        let under = sorted(parts.iter().map(|p| p.1).collect());

        // A creak at the end of a note has no pitch, and passed for a pause in
        // a loud room.
        let over_sung = |pause: f64, share: f64| {
            pause - with_rumble(at_share(&under, share)) > PAUSE_OVER_SUNG_DB
        };
        let creaks = |pause: f64| {
            over_sung(pause, 0.5)
                && pause - quietest(loudness, periodicity, half_window) > PAUSE_OVER_QUIETEST_DB
        };
        let pause = pause_level(loudness, periodicity, frames_per_second, half_window);
        let room = match pause {
            Some(pause) if !over_sung(pause, 0.9) && !creaks(pause) => pause,
            _ if at_share(&under, 0.5) - at_share(&under, 0.1) < ROOM_WAVERS_DB
                && swell_along(&parts) < SWELLS_ALONG =>
            {
                let lasts = frames.len() as f64 >= QUARTER_HOLDS_SECONDS * frames_per_second;
                with_rumble(at_share(&under, 0.25)) + if lasts { QUARTER_SHORT_DB } else { 0.0 }
            }
            _ if below > 0.0 => db(below),
            _ => f64::NEG_INFINITY,
        };
        // Louder than the pauses it is soft singing.
        let hummed =
            hummed.filter(|hummed| pause.is_none_or(|pause| *hummed < pause + OVER_HUM_DB));
        let noise = hum.into_iter().chain(hummed).fold(room, f64::max);
        if noise.is_finite() {
            signal - noise
        } else {
            f64::NAN
        }
    }
}

/// The squared [mags] between a voice's harmonics [apart] bins from each other,
/// as much of them under these as beside them, and those before the first. The
/// two lowest bins, which tell a room's rumble, are in neither. Only the first
/// [low] harmonics are taken not to sweep over what is between them.
fn power_between(mags: &[f64], apart: f64, low: f64) -> (f64, f64) {
    let near = (0.42 * apart).min(2.2);
    // The bins of the gap over harmonic [k], and their power.
    let gap = |k: usize| {
        let from = match k {
            0 => 2,
            _ => ((k as f64 * apart + near).ceil() as usize).max(2),
        };
        let to = ((k + 1) as f64 * apart - near).floor() as usize + 1;
        let to = to.min(mags.len()).max(from);
        let power: f64 = mags[from..to].iter().map(|m| m * m).sum();
        ((to - from) as f64, power)
    };
    let harmonics = ((mags.len() - 1) as f64 / apart) as usize;
    if harmonics < 2 {
        return (f64::NAN, f64::NAN);
    }
    // How much a bin has, over the lowest gaps.
    let low = (low as usize).clamp(2, harmonics);
    let (mut bins, mut power) = (0.0, 0.0);
    for k in 1..low {
        let (b, p) = gap(k);
        bins += b;
        power += p;
    }
    if bins == 0.0 {
        return (f64::NAN, f64::NAN);
    }
    let per_bin = power / bins;
    let first = gap(0).1;
    let above: f64 = (1..harmonics)
        .map(|k| match gap(k) {
            (0.0, _) => per_bin,
            (b, p) => (p / b).min(per_bin),
        })
        .sum();
    (first + per_bin * near + above * apart, first)
}

/// How much louder the noise is, in dB, for each dB that the harmonics beside
/// it in [parts] are louder.
fn swell_along(parts: &[(f64, f64)]) -> f64 {
    let count = parts.len() as f64;
    let mean = |of: fn(&(f64, f64)) -> f64| parts.iter().map(of).sum::<f64>() / count;
    let (voice, noise) = (mean(|p| p.0), mean(|p| p.1));
    let (mut swell, mut along) = (0.0, 0.0);
    for p in parts {
        swell += (p.0 - voice).powi(2);
        along += (p.0 - voice) * (p.1 - noise);
    }
    // A voice this even (a twentieth of a dB) shows nothing.
    if swell < count * 0.05f64.powi(2) {
        0.0
    } else {
        along / swell
    }
}

/// Whether nothing within two windows of frame [at] is digital silence. Of what
/// a gate lets through before it closes, the last frame is all but silent, and
/// passed for a quiet room.
fn clear_of_silence(loudness: &[f32], at: usize, half_window: usize) -> bool {
    let reach = 2 * half_window;
    let near = at.saturating_sub(reach)..(at + reach + 1).min(loudness.len());
    let heard = |db: &f32| f64::from(*db) > NO_ROOM_DBFS;
    loudness[near].iter().all(heard)
}

/// The loudness of the quietest frame without a pitch, infinite if there is
/// none.
fn quietest(loudness: &[f32], periodicity: &[f32], half_window: usize) -> f64 {
    // The last frame can reach over the take's end.
    (0..loudness.len() - 1)
        .filter(|&at| f64::from(periodicity[at]) < VOICED_CONFIDENCE)
        .filter(|&at| clear_of_silence(loudness, at, half_window))
        .map(|at| f64::from(loudness[at]))
        .fold(f64::INFINITY, f64::min)
}

/// The median loudness of the pauses, if there is one.
fn pause_level(
    loudness: &[f32],
    periodicity: &[f32],
    frames_per_second: f64,
    half_window: usize,
) -> Option<f64> {
    let pitched = |p: &f32| f64::from(*p) >= VOICED_CONFIDENCE;
    let mut pauses = Vec::new();
    let mut from = 0;
    for stretch in periodicity.chunk_by(|a, b| pitched(a) == pitched(b)) {
        let to = from + stretch.len();
        if !pitched(&stretch[0]) && stretch.len() as f64 >= PAUSE_SECONDS * frames_per_second {
            // Less the frames whose windows reach into the singing beside it.
            let first = if from == 0 { 0 } else { from + half_window };
            let last = if to == loudness.len() {
                to
            } else {
                to.saturating_sub(half_window)
            };
            let pause = &loudness[first.min(last)..last];
            let clear = |at: &usize| clear_of_silence(pause, *at, half_window);
            let room = (0..pause.len()).filter(clear);
            pauses.extend(room.map(|at| f64::from(pause[at])));
        }
        from = to;
    }
    (!pauses.is_empty()).then(|| {
        let middle = pauses.len() / 2;
        sorted(pauses)[middle]
    })
}

/// Listens for the hum of the mains: lines at the multiples of 50 or of 60 Hz
/// that stand as loud, window after window, whatever is sung.
struct HumMeter {
    rate: f64,
    window: Vec<f64>,
    /// As [`NoiseMeter::bin_power`].
    bin_power: f64,
    fft: RealFft,
    /// The decimated samples from the next window's first on.
    pending: Vec<f32>,
    frame: Vec<f64>,
    mags: Vec<f64>,
    /// The power of every line in [MAINS_HZ]'s order, window after window; 0
    /// where none stands out.
    lines: Vec<f32>,
}

/// How many lines of [mains] Hz are looked for.
fn lines_of(mains: f64) -> usize {
    (HUM_TOP_HZ / mains) as usize
}

impl HumMeter {
    fn new(rate: f64) -> Self {
        let window = hanning(HUM_WINDOW);
        HumMeter {
            rate,
            bin_power: bin_power(&window),
            window,
            fft: RealFft::new(HUM_WINDOW),
            pending: Vec::with_capacity(HUM_WINDOW),
            frame: vec![0.0; HUM_WINDOW],
            mags: vec![0.0; HUM_WINDOW / 2 + 1],
            lines: Vec::new(),
        }
    }

    fn add(&mut self, mut samples: &[f32]) {
        while !samples.is_empty() {
            let (now, later) = samples.split_at(samples.len().min(HUM_WINDOW - self.pending.len()));
            self.pending.extend_from_slice(now);
            samples = later;
            if self.pending.len() == HUM_WINDOW {
                self.measure();
                self.pending.drain(..HUM_HOP);
            }
        }
    }

    fn measure(&mut self) {
        for ((f, &s), &w) in self.frame.iter_mut().zip(&self.pending).zip(&self.window) {
            *f = f64::from(s) * w;
        }
        self.fft.transform(&self.frame);
        self.fft.magnitudes_into(&mut self.mags, HUM_WINDOW / 2 + 1);
        let power = |bins: std::ops::Range<usize>| bins.map(|bin| self.mags[bin].powi(2));
        for mains in MAINS_HZ {
            for line in 1..=lines_of(mains) {
                // The mains keep to within 0.2 % of their frequency; the
                // window spreads a line over two bins to either side.
                let at = line as f64 * mains / self.rate * HUM_WINDOW as f64;
                let reach = (at * 0.002).ceil() as usize + 1;
                let at = at.round() as usize;
                let own = at.saturating_sub(reach)..at + reach + 1;
                let below = own.start.saturating_sub(9).max(1)..own.start.saturating_sub(1).max(1);
                let beside = power(below).chain(power(own.end + 1..own.end + 9));
                let beside = at_share(&sorted(beside.collect()), 0.5) * own.len() as f64;
                let line: f64 = power(own).sum();
                self.lines.push(if line > HUM_STANDS_OUT * beside {
                    ((line - beside) * self.bin_power) as f32
                } else {
                    0.0
                });
            }
        }
    }

    /// The hum's loudness, if there is one. A line that a harmonic of the
    /// pitch sung ([f0], in the [voiced] frames) may be isn't heard as the
    /// mains' meanwhile, or a note held on G1 was a hum of 50 Hz. Nor is any
    /// while what is sung is lower than a pitch is looked for.
    fn level(
        &self,
        voiced: &[u8],
        f0: &[f32],
        frames_per_second: f64,
        half_window: usize,
    ) -> Option<f64> {
        let across: usize = MAINS_HZ.into_iter().map(lines_of).sum();
        // How many frames have their middles in a window, and what is sung in
        // them.
        let sung: Vec<(usize, Vec<f64>)> = (0..self.lines.len() / across)
            .map(|window| {
                let frame = |sample: usize| {
                    let middle = sample as f64 / self.rate * frames_per_second;
                    ((middle - half_window as f64).ceil().max(0.0) as usize).min(f0.len())
                };
                let start = window * HUM_HOP;
                let frames = frame(start)..frame(start + HUM_WINDOW);
                let count = frames.len();
                let pitches = frames.filter(|&at| voiced[at] == 1);
                (count, pitches.map(|at| f64::from(f0[at])).collect())
            })
            .collect();
        let mut first = 0;
        let mut loudest = None;
        for mains in MAINS_HZ {
            let (mut power, mut lines) = (0.0, 0);
            for line in 1..=lines_of(mains) {
                let hz = line as f64 * mains;
                let near = (0.015 * hz).max(12.0);
                let is_sung = |(frames, pitches): &(usize, Vec<f64>)| {
                    let on = |f: &&f64| {
                        f.is_nan() || ((hz / *f).round().max(1.0) * *f - hz).abs() < near
                    };
                    pitches.iter().filter(on).count() * SUNG_ONE_IN > *frames
                };
                let heard: Vec<f64> = self
                    .lines
                    .chunks_exact(across)
                    .zip(&sung)
                    .filter(|(_, sung)| !is_sung(sung))
                    .map(|(lines, _)| f64::from(lines[first + line - 1]))
                    .collect();
                if heard.len() >= HUM_WINDOWS {
                    let steady = at_share(&sorted(heard), 0.4);
                    power += steady;
                    lines += usize::from(steady > 0.0);
                }
            }
            first += lines_of(mains);
            if lines >= HUM_LINES && loudest.is_none_or(|l| power > l) {
                loudest = Some(power);
            }
        }
        loudest.map(db)
    }
}
