//! Per-frame voice-timbre metrics and the summaries derived from them (port
//! of `lib/domain/models/voice_metrics.dart`).
//!
//! The curves are `Float32List`s in Dart: values are stored as `f32` and read
//! back widened to `f64`, exactly where the Dart code stores and reads them,
//! so every derived number matches bit for bit. Like the spectrogram, these
//! types compare by identity in Dart: no value equality here, [`Arc`]s where
//! identity matters.

use std::collections::{BTreeMap, VecDeque};
use std::f64::consts::{LN_10, LN_2, SQRT_2};
use std::sync::Arc;

use super::note_centre::{CentreLine, MAX_NOTE_GAP};
use super::spectrogram::{
    can_lay_out, is_silent, lane_is_too_long, AnalysisFraming, PartFrames, Spectrogram,
};
use crate::util::dart_num::{
    ceil_to_i64, clamp_f64, clamp_i64, compare_f64, floor_to_i64, min_f64, pow_f64, round_to_i64,
};
use crate::util::spare_cores::{spare_cores, SpareCores};

/// Per-frame voice-timbre metrics derived from a take's STFT, aligned to the
/// same framing as its [`Spectrogram`] ([hop] / [fft_size] / [sample_rate]; see
/// [`AnalysisFraming`] for where each frame sits in time). Every curve has
/// length [frames]; formant/F0 values are in Hz, or NaN on unvoiced/low-energy
/// frames. See `computeVoiceMetrics` for how each is computed.
#[derive(Clone, Debug)]
pub struct VoiceMetrics {
    pub frames: usize,
    pub hop: i64,
    /// The analysis window length in samples. Frame times are window-CENTRED,
    /// so the mapping needs it as much as [hop].
    pub fft_size: i64,
    pub sample_rate: i64,
    /// Singing Power Ratio (F18): peak dB in 2–4 kHz minus peak dB in 0–2 kHz.
    /// Higher (closer to 0) = more "ring" / projection.
    pub ring: Vec<f32>,
    /// Spectral tilt / alpha ratio (F19): 10·log10(energy>1kHz / energy<1kHz), dB.
    /// Higher = brighter / more pressed; lower = darker / breathier.
    pub tilt: Vec<f32>,
    /// Cepstral Peak Prominence (F20), dB. Higher = cleaner, well-closed tone;
    /// lower = breathier / leakier.
    pub cpp: Vec<f32>,
    /// Per-frame loudness (F9): RMS level in dBFS, normally ≤ 0 (float takes can
    /// exceed 0 when the record gain drives past full scale; chart axes clamp).
    /// The dynamics/phrasing envelope — drops at phrase ends, swells on
    /// crescendos.
    pub loudness: Vec<f32>,
    /// Fundamental frequency F0 in Hz per frame (the pitch / lowest harmonic);
    /// NaN on unvoiced frames.
    pub f0: Vec<f32>,
    /// Formant frequencies in Hz per frame (F17); NaN where not estimated.
    pub f1: Vec<f32>,
    pub f2: Vec<f32>,
    pub f3: Vec<f32>,
    /// H1−H2: level of the 1st harmonic minus the 2nd (dB), per voiced frame; NaN
    /// when unvoiced. A classic register cue — low/negative in chest voice (strong
    /// H2), rising/positive toward head voice & falsetto (H1 dominant), so a step
    /// up as pitch climbs marks the passaggio.
    pub h1h2: Vec<f32>,
    /// 1 where the frame carries enough energy to be voice (drives the averages).
    pub active: Vec<u8>,
    /// Per frame, whether it is steady ([`VoiceMetrics::steady_frames`]),
    /// decided as the frames are analysed: on each voiced frame's own pitch,
    /// before [f0]'s median ([`steady_frames_of`]), and where the frames
    /// come from several files (a multi-clip lane's [`merge_voice_metrics`])
    /// each clip's own, decided within its own file. `None` where metrics
    /// are made without it (tests), decided then from [f0].
    pub steady: Option<Vec<bool>>,
    /// Averages over the steady voiced frames ([`VoiceMetrics::timbre_averages`]:
    /// each run of voiced frames less the frames at its ends, which measure
    /// the note's boundary); NaN when there are none (breath, a whisper, a
    /// muted mic), which every readout shows as "—".
    pub ring_avg: f64,
    pub tilt_avg: f64,
    pub cpp_avg: f64,
    /// H1−H2 over the same steady frames ([`VoiceMetrics::h1h2_average`]):
    /// the take's balance of its first two harmonics, a phonation measure
    /// voice research averages over sustained notes as these are.
    pub h1h2_avg: f64,
    /// Peak sample level of the clip in dBFS (0 = full scale). NaN when unknown
    /// (the Dart default).
    pub peak_dbfs: f64,
    /// Fraction of samples inside a flat-topped clipped run (0..1). Above ~0.001
    /// the recording is audibly clipped and the spectral metrics are unreliable.
    pub clipped_fraction: f64,
    /// Rough signal-to-noise ratio (dB): the median loudness of voiced frames over
    /// the room's noise, measured in the pauses or, without any, under the singing.
    /// NaN when undetermined (the Dart default).
    pub snr_db: f64,
}

impl AnalysisFraming for VoiceMetrics {
    fn frames(&self) -> usize {
        self.frames
    }
    fn hop(&self) -> i64 {
        self.hop
    }
    fn fft_size(&self) -> i64 {
        self.fft_size
    }
    fn sample_rate(&self) -> i64 {
        self.sample_rate
    }
}

impl VoiceMetrics {
    /// Resident bytes one frame costs: the nine Float32 curves below plus the
    /// one-byte [active] mask and the one-byte [steady] mask every take
    /// carries. Everything that budgets metrics by size measures with
    /// this, so adding a curve here is what moves those budgets — there is no
    /// second copy of the number to forget.
    pub const BYTES_PER_FRAME: usize = 9 * 4 + 2;

    /// True when the recording is clipped enough to distort the analysis.
    pub fn is_clipped(&self) -> bool {
        self.clipped_fraction > 0.001
    }

    /// True when the signal-to-noise ratio is too low to trust the timbre metrics.
    pub fn is_low_snr(&self) -> bool {
        self.snr_db.is_finite() && self.snr_db < 10.0
    }

    /// `frames` frames, framed as `like`, in which nothing was measured: they
    /// read as the gaps between a lane's clips do.
    pub fn of_nothing(frames: usize, like: &VoiceMetrics) -> VoiceMetrics {
        let gap = || vec![f32::NAN; frames];
        VoiceMetrics {
            frames,
            hop: like.hop,
            fft_size: like.fft_size,
            sample_rate: like.sample_rate,
            ring: gap(),
            tilt: gap(),
            cpp: gap(),
            loudness: gap(),
            f0: gap(),
            f1: gap(),
            f2: gap(),
            f3: gap(),
            h1h2: gap(),
            active: vec![0; frames],
            steady: Some(vec![false; frames]),
            ring_avg: f64::NAN,
            tilt_avg: f64::NAN,
            cpp_avg: f64::NAN,
            h1h2_avg: f64::NAN,
            peak_dbfs: f64::NAN,
            clipped_fraction: 0.0,
            snr_db: f64::NAN,
        }
    }

    /// The loudest finite frame of [loudness], or `None` for a recording of
    /// nothing but silence ([`VoiceMetrics::SILENCE_DBFS`]).
    pub fn loudest(&self) -> Option<f64> {
        let mut loudest: Option<f64> = None;
        for &v in &self.loudness {
            let v = f64::from(v);
            if v.is_finite() && v > Self::SILENCE_DBFS && loudest.is_none_or(|p| v > p) {
                loudest = Some(v);
            }
        }
        loudest
    }

    /// Under this a frame holds no sound: a recording of nothing (the
    /// microphone not allowed) is measured at −180 dBFS, and drawn under its
    /// own peak it was as loud from end to end as a take can be. Noise,
    /// however faint, lies far over it: a 16-bit file's least is at −96.
    const SILENCE_DBFS: f64 = -120.0;

    /// The value of a curve at the frame centred nearest [seconds] (NaN if there
    /// are no frames).
    pub fn sample_at(&self, curve: &[f32], seconds: f64) -> f64 {
        if self.frames == 0 {
            f64::NAN
        } else {
            f64::from(curve[self.frame_at_time(seconds)])
        }
    }

    /// Whether frame [fr] is voiced: audible, with a pitch. The analysis
    /// measures ring, tilt and CPP on every frame, silence and breath
    /// included, where they read as finite extremes (a ring of −100 dB, a CPP
    /// at the floor).
    pub fn is_voiced(&self, fr: usize) -> bool {
        let f0 = self.f0.get(fr).map_or(f64::NAN, |&v| f64::from(v));
        self.active.get(fr) == Some(&1) && f0.is_finite() && f0 > 0.0
    }

    /// Per frame, whether it measures its note's timbre
    /// ([`steady_frames_of`] its pitch and Ring, or the [steady] mask the
    /// analysis or a merge placed): what the timbre curves draw, the
    /// readouts read and [ring_avg]/[tilt_avg]/[cpp_avg] average.
    pub fn steady_frames(&self) -> Vec<bool> {
        if let Some(steady) = &self.steady {
            return (0..self.frames)
                .map(|fr| steady.get(fr) == Some(&true))
                .collect();
        }
        self.steady_between(0, self.frames)
    }

    /// Whether frame [fr] is one of [`VoiceMetrics::steady_frames`], without
    /// working them all out: the rule over the frames it reaches
    /// ([`steady_reach`]).
    pub fn is_steady(&self, fr: usize) -> bool {
        if let Some(steady) = &self.steady {
            return fr < self.frames && steady.get(fr) == Some(&true);
        }
        if fr >= self.frames {
            return false;
        }
        let reach = steady_reach(self.hop, self.fft_size, self.sample_rate);
        let from = fr.saturating_sub(reach);
        self.steady_between(from, (fr + reach + 1).min(self.frames))[fr - from]
    }

    /// [`VoiceMetrics::steady_frames`] of the frames `from..to` alone, the
    /// frames past either end counting as silence.
    fn steady_between(&self, from: usize, to: usize) -> Vec<bool> {
        let pitch: Vec<Option<f64>> = (from..to)
            .map(|fr| self.is_voiced(fr).then(|| f64::from(self.f0[fr])))
            .collect();
        let ring: Vec<f64> = (from..to)
            .map(|fr| self.ring.get(fr).map_or(f64::NAN, |&v| f64::from(v)))
            .collect();
        steady_frames_of(&pitch, &ring, self.hop, self.fft_size, self.sample_rate)
    }

    /// The ring, tilt and CPP averages over the take's steady frames: NaN
    /// when it has none (breath, a whisper, a muted mic, notes too short to
    /// outlast their edges), which every readout shows as "—".
    pub fn timbre_averages(&self) -> (f64, f64, f64) {
        let (ring, tilt, cpp, _) = self.steady_averages();
        (ring, tilt, cpp)
    }

    /// The H1−H2 average over the take's steady frames, as
    /// [`VoiceMetrics::timbre_averages`]: NaN when none has a value (H1−H2
    /// needs its harmonics found).
    pub fn h1h2_average(&self) -> f64 {
        self.steady_averages().3
    }

    /// [`VoiceMetrics::timbre_averages`] and [`VoiceMetrics::h1h2_average`]
    /// over one working out of the steady frames (the note-change rule runs
    /// once): ring, tilt, CPP, H1−H2.
    pub fn steady_averages(&self) -> (f64, f64, f64, f64) {
        let steady = self.steady_frames();
        (
            steady_average(&self.ring, &steady),
            steady_average(&self.tilt, &steady),
            steady_average(&self.cpp, &steady),
            steady_average(&self.h1h2, &steady),
        )
    }
}

/// How many frames at each end of a run of voiced frames measure the run's
/// boundary rather than its note: the frames whose analysis window can hold
/// it, one window's worth (`fft_size / hop`, rounded up: 4 frames, 43 ms, at
/// the defaults). The voicing gate keeps a frame voiced while the note fills
/// as little as the head of its window (YIN integrates from the window's
/// start), so a run's boundary can lie anywhere in its last frame's window,
/// and each frame less than a window before it holds the step into silence or
/// breath. Those frames read far past the note: a tone with no partials over
/// 2 kHz rings at −98 dB, and at −83, −46, −36 and −27 dB over its last four
/// frames, at a level within 0.2 to 7 dB of the note's, so no level gate
/// tells them apart. Dropping only a run's first and last frame left the
/// spikes in.
pub fn timbre_edge_frames(hop: i64, fft_size: i64) -> usize {
    if hop <= 0 {
        return 1;
    }
    ((fft_size.max(1) + hop - 1) / hop) as usize
}

/// How far a note's level moves at a note change ([`note_changes`]), in
/// semitones: the frames whose windows hold a change read two notes at once,
/// the harmonics smeared as the pitch moves under them. A tone with no
/// partials over 2 kHz rings at −98 dB on each note and at −66 and −62 dB
/// across a legato step of 1.7 semitones, and the spike set the Ring curve's
/// range, squashing both notes flat. A window holding two notes 0.7 semitone
/// apart spikes as well (by up to 40 dB). Through the tracker, which smears
/// a step over two or three frames, the fit reads a straight move of 0.7
/// semitone as 0.6 to 0.7: from 0.6, every move of 0.7 or more is a change.
/// (A clean track's step, in one frame, reads a third over its size: there
/// half a semitone is one, and 0.4 is not.) The fit takes a vibrato out as a
/// sine, however wide. A wide one that swings unevenly it can read as a move
/// of the level mid-note ([`note_changes`] says what that costs).
pub const NOTE_CHANGE_SEMITONES: f64 = 0.6;

/// How far each note's pitch is read on either side of a note change, to
/// fit its level: 128 ms, a note of a quick scale. A longer reading reached
/// into the next note of a figure and read a change mid-note.
pub const NOTE_READ_MS: f64 = 128.0;

/// The least frames a reading holds, at any framing: on frames of 21 ms or
/// longer (a take at 24 kHz or under) [`NOTE_READ_MS`] is too few frames to
/// tell a vibrato from a step.
const NOTE_READ_LEAST_FRAMES: usize = 6;

/// The least voiced frames on each side of a change for its notes to be
/// read: a change within that of a silence is left to the run's edges.
const NOTE_SIDE_LEAST_FRAMES: usize = 3;

/// How long a glide between two notes may take: a glide is a straight ramp
/// between them, read out of the fit as a step's frames are. The tracker
/// smears a step over two or three frames (its window straddles both notes);
/// a glide adds its own time, tried at these lengths up to 150 ms.
pub const NOTE_GLIDE_MS: [f64; 5] = [30.0, 55.0, 85.0, 115.0, 150.0];

/// The fastest a note's level may drift (a slide, a sag), in semitones a
/// second: a slide of three semitones over 600 ms drifts five. A faster
/// move the fit reads as it reads a glide, a ramp between two levels.
/// Through the tracker it still reads a slide of up to some 12 semitones a
/// second as one note (a siren up an octave and back at 12 keeps 96% of
/// its frames), and cuts 55 to 70% of the frames of one at 15 to 25. Those
/// frames read the Ring no further off the held notes' than a slide's at 12
/// does (up to 11 dB, as a glide's up to 12, against a step's 35 to 40),
/// so the cut clears no spike there; but a drift fast enough to keep them
/// reads glides as one note too: at 16 semitones a second, 104 more of
/// 792 changes by glides were left in, and steady two-note frames
/// doubled.
pub const NOTE_DRIFT_SEMITONES_PER_SECOND: f64 = 9.375;

/// The vibrato rates the fit tries, times a second: 3 to 8, a quarter
/// apart. Coarser steps left a vibrato's cycle in the fit's miss.
const VIBRATO_RATE_LOW: f64 = 3.0;
const VIBRATO_RATE_HIGH: f64 = 8.0;
const VIBRATO_RATE_STEP: f64 = 0.25;

/// How long an unvoiced gap inside a note may last and still be read
/// across: 25 ms, two frames at 48 kHz (a tracker's dropout).
const NOTE_BRIDGE_MS: f64 = 25.0;

/// How much better a longer ramp must fit to be read instead of a shorter:
/// its miss, with [`FIT_NOISE`] added to both, a quarter again as small.
/// Under the tracker's noise any ramp fits a held note, and a glide's
/// longer ramp fits a step as well as the step's own.
const RAMP_GAIN: f64 = 1.25;

/// The miss (semitones², mean squared) under which two fits differ only by
/// the tracker's noise.
const FIT_NOISE: f64 = 1e-3;

/// How far a frame may miss the first fit before the fit is made again
/// without it (an octave slip, a stray frame): this many semitones, or
/// three times the middle frame's miss ([`FIT_OUTLIER_MISSES`]), whichever
/// is more. The middle miss, not the mean: a slip of a few frames pulls
/// the first fit off every frame, and its own misses swell the mean. A
/// frame left out is still charged as missed by this many semitones.
const FIT_OUTLIER_SEMITONES: f64 = 0.5;
const FIT_OUTLIER_MISSES: f64 = 3.0;

/// A touch of weight on every term of the fit, so that a term the frames
/// cannot tell apart (a vibrato at the framing's own rate) stays finite.
const FIT_RIDGE: f64 = 1e-3;

/// How much better than one note a change's fit must miss the pitch over
/// the same frames (one level, one drift, the same vibrato), with
/// [`ONE_NOTE_NOISE`] added to both: half again as small. Under a vibrato
/// as wide as a semitone and a half, a fit with a ramp on the vibrato's
/// flank trades the ramp against the vibrato and reads a level move of
/// most of a semitone mid-note, missing the pitch by no more than one
/// note does; near a note's start or end, a side of a few frames does the
/// same. A real change misses as one note by many times its own fit.
const ONE_NOTE_GAIN: f64 = 1.5;

/// The tracker's noise for [`ONE_NOTE_GAIN`]'s comparison, in semitones²
/// (mean squared): the fits of a held note differ by this much and no
/// more, however small their misses.
const ONE_NOTE_NOISE: f64 = 0.004;

/// How far a change's level must move for the size of the vibrato its fit
/// reads: by this share of the vibrato's swing either way, or more (0.68
/// semitone under a vibrato of ±1.5). It sets one size against the other:
/// which way the vibrato swings as the level moves is not looked at. Under so
/// wide a vibrato a fit on the vibrato's flank can still trade a ramp against
/// the swing, read a move of most of a semitone mid-note and miss the pitch
/// clearly less than one note does, and the frames around it were cut: up to
/// 21 of a held note at 220 Hz, and over 1080 phrases of steps under vibratos
/// up to ±1.5, 1175 frames of held notes in the take (762 with this). A step
/// of a semitone or more moves the level further, but for a few that the
/// swing hides: three more of those phrases' 6480 changes are left in, in the
/// take and in Live, and none of their frames spikes.
const NOTE_CHANGE_VIBRATO_SHARE: f64 = 0.45;

/// How long a frame of `hop` samples at `sample_rate` lasts, in seconds;
/// the defaults' where either is no length.
fn frame_seconds(hop: i64, sample_rate: i64) -> f64 {
    if hop > 0 && sample_rate > 0 {
        hop as f64 / sample_rate as f64
    } else {
        512.0 / 48000.0
    }
}

/// The vibrato rates the fits try ([`VIBRATO_RATE_LOW`] to
/// [`VIBRATO_RATE_HIGH`]), in radians a frame.
fn vibrato_rates(hop: i64, sample_rate: i64) -> Vec<f64> {
    let secs = frame_seconds(hop, sample_rate);
    (0..)
        .map(|i| VIBRATO_RATE_LOW + f64::from(i) * VIBRATO_RATE_STEP)
        .take_while(|rate| *rate <= VIBRATO_RATE_HIGH + 1e-9)
        .map(|rate| 2.0 * std::f64::consts::PI * rate * secs)
        .collect()
}

/// `ms` in frames of `hop` samples at `sample_rate`, at least one.
fn frames_in(ms: f64, hop: i64, sample_rate: i64) -> usize {
    if hop <= 0 || sample_rate <= 0 {
        return 1;
    }
    ((ms / 1000.0 * sample_rate as f64 / hop as f64).round() as usize).max(1)
}

/// The fit's terms per frame of a reading ([`NoteFit`]): the first note's
/// level, the second's, each note's drift, and the vibrato's sine and cosine.
type Terms = [f64; 6];

/// The note-change fit at one framing ([`note_changes`]): its spans in
/// frames, and its terms per frame for each ramp and vibrato rate.
#[derive(Debug, Clone)]
struct NoteFit {
    /// [`NOTE_READ_MS`] each side, at least [`NOTE_READ_LEAST_FRAMES`].
    side: usize,
    /// The ramps tried, shortest first: the tracker's two and three
    /// frames, and each of [`NOTE_GLIDE_MS`] on top of two.
    ramps: Vec<usize>,
    /// [`NOTE_DRIFT_SEMITONES_PER_SECOND`] a frame.
    drift: f64,
    /// [`NOTE_BRIDGE_MS`].
    bridge: usize,
    /// How far either side a change's fit must miss the pitch least: half a
    /// reading (64 ms at 48 kHz). A fit beside a change reaches across it
    /// into the next note and reads a level there too, but misses the
    /// pitch by more than the fit at the change.
    best_within: usize,
    /// Per ramp, per vibrato rate: the fit's terms ([`RateTerms`]).
    terms: Vec<Vec<RateTerms>>,
    /// The same for one note over those frames ([`ONE_NOTE_GAIN`]): one
    /// level and one drift, the second level's and drift's terms naught.
    one_note: Vec<Vec<RateTerms>>,
}

/// The fit's terms at one ramp and vibrato rate: each frame's, from `side`
/// frames before the ramp to `side` after it; and, for a reading with
/// every frame voiced, their normal matrix (the sums of their products,
/// with [`FIT_RIDGE`]) and its eliminations ([`Eliminations`]), the same
/// at every frame.
#[derive(Debug, Clone)]
struct RateTerms {
    rows: Vec<Terms>,
    normal: [Terms; 6],
    eliminated: Eliminations,
}

/// The note-change fit's spans at a framing, in frames ([`NoteFit`]):
/// [`NOTE_READ_MS`] each side, at least [`NOTE_READ_LEAST_FRAMES`]; and the
/// ramps tried, shortest first: the tracker's two and three frames, and
/// each of [`NOTE_GLIDE_MS`] on top of two.
fn reading_spans(hop: i64, sample_rate: i64) -> (usize, Vec<usize>) {
    let side = frames_in(NOTE_READ_MS, hop, sample_rate).max(NOTE_READ_LEAST_FRAMES);
    let mut ramps = vec![2, 3];
    for ms in NOTE_GLIDE_MS {
        let ramp = frames_in(ms, hop, sample_rate) + 2;
        if !ramps.contains(&ramp) {
            ramps.push(ramp);
        }
    }
    (side, ramps)
}

/// How many frames after a frame [`change_at`] compares its fit with, for
/// readings of `side` frames each side and ramps up to `longest`: half a
/// reading, or the longest ramp past its first frame.
fn change_ahead(side: usize, longest: usize) -> usize {
    (side / 2).max(longest - 1)
}

/// How many frames past a frame whether it is a change reads: the fits
/// [`change_ahead`] of it, each over its longest ramp and its notes'
/// readings.
fn change_reach(side: usize, longest: usize) -> usize {
    change_ahead(side, longest) + longest + side - 1
}

impl NoteFit {
    fn new(hop: i64, sample_rate: i64) -> Self {
        let (side, ramps) = reading_spans(hop, sample_rate);
        let rates = vibrato_rates(hop, sample_rate);
        let terms_of = |terms_at: fn(f64, usize, f64) -> Terms| -> Vec<Vec<RateTerms>> {
            ramps
                .iter()
                .map(|&ramp| {
                    rates
                        .iter()
                        .map(|&w| {
                            let rows: Vec<Terms> = (0..2 * side + ramp)
                                .map(|o| terms_at(o as f64 - side as f64, ramp, w))
                                .collect();
                            let mut normal = [[0.0; 6]; 6];
                            for row in &rows {
                                add_products(&mut normal, row);
                            }
                            mirror(&mut normal);
                            for (i, line) in normal.iter_mut().enumerate() {
                                line[i] += FIT_RIDGE;
                            }
                            RateTerms {
                                rows,
                                normal,
                                eliminated: Eliminations::of(&normal),
                            }
                        })
                        .collect()
                })
                .collect()
        };
        let (terms, one_note) = (terms_of(Self::terms_at), terms_of(Self::one_note_at));
        Self {
            side,
            ramps,
            drift: NOTE_DRIFT_SEMITONES_PER_SECOND * frame_seconds(hop, sample_rate),
            bridge: frames_in(NOTE_BRIDGE_MS, hop, sample_rate),
            best_within: side / 2,
            terms,
            one_note,
        }
    }

    /// [`NoteFit::terms_at`] for one note over the same frames: one level,
    /// one drift, the same vibrato.
    fn one_note_at(x: f64, ramp: usize, w: f64) -> Terms {
        let v = w * (x - (ramp as f64 - 1.0) / 2.0);
        [1.0, 0.0, x + 0.5, 0.0, v.sin(), v.cos()]
    }

    /// The terms of the frame `x` frames from a ramp's first frame: before
    /// the ramp the first note's level and drift (from the ramp's start),
    /// after it the second's (from its end), on the ramp a straight line
    /// between the two levels; and the vibrato, phased from the ramp's
    /// middle.
    fn terms_at(x: f64, ramp: usize, w: f64) -> Terms {
        let g = ramp as f64;
        let (first, second, drift_first, drift_second) = if x < 0.0 {
            (1.0, 0.0, x + 0.5, 0.0)
        } else if x < g {
            let t = (x + 1.0) / (g + 1.0);
            (1.0 - t, t, 0.0, 0.0)
        } else {
            (0.0, 1.0, 0.0, x - g + 0.5)
        };
        let v = w * (x - (g - 1.0) / 2.0);
        [first, second, drift_first, drift_second, v.sin(), v.cos()]
    }

    /// The longest ramp tried.
    fn longest(&self) -> usize {
        self.ramps.iter().copied().max().unwrap_or(2)
    }

    /// [`change_ahead`] at this framing.
    fn ahead(&self) -> usize {
        change_ahead(self.side, self.longest())
    }

    /// The fit of the notes either side of a ramp starting at frame `k` of
    /// `semitones` (NaN where unvoiced), over each ramp; the frames past
    /// either end of `semitones` count as unvoiced.
    fn reading(&self, semitones: &[f64], k: usize, scratch: &mut Scratch) -> Reading {
        let mut best: Option<Reading> = None;
        for (ri, &ramp) in self.ramps.iter().enumerate() {
            let Some(reading) = self.reading_over(semitones, k, ri, ramp, scratch) else {
                continue;
            };
            best = match best {
                // A longer ramp is read when it fits clearly better: under
                // the tracker's noise any ramp fits a held note.
                Some(b) if (reading.miss + FIT_NOISE) * RAMP_GAIN >= b.miss + FIT_NOISE => Some(b),
                _ => Some(reading),
            };
        }
        let Some(mut best) = best else {
            return Reading::NONE;
        };
        // One note's fit is read only where it may matter: a change.
        if best.change.abs() >= NOTE_CHANGE_SEMITONES {
            let ri = self.ramps.iter().position(|&r| r == best.ramp).unwrap_or(0);
            best.one_note = self.one_note_over(semitones, k, ri, best.ramp, scratch);
        }
        best
    }

    /// [`NoteFit::reading`] over the ramp `ramp`, the `ri`th: `None` when
    /// the frames around it are not one note's run joined across the ramp,
    /// or either side holds fewer than [`NOTE_SIDE_LEAST_FRAMES`].
    fn reading_over(
        &self,
        semitones: &[f64],
        k: usize,
        ri: usize,
        ramp: usize,
        scratch: &mut Scratch,
    ) -> Option<Reading> {
        let every = self.frames_read(semitones, k, ramp, scratch)?;
        let levels = LevelSums::of(&self.terms[ri][0].rows, scratch, every);
        let mut best: Option<Reading> = None;
        for terms in &self.terms[ri] {
            let Some((change, miss, vibrato)) = self.fit(terms, every, &levels, ramp, scratch)
            else {
                continue;
            };
            if best.is_none_or(|b| miss < b.miss) {
                best = Some(Reading {
                    change,
                    miss,
                    ramp,
                    one_note: f64::INFINITY,
                    vibrato,
                });
            }
        }
        best
    }

    /// One note's least miss over the frames [`NoteFit::reading_over`] reads,
    /// at any vibrato rate ([`ONE_NOTE_GAIN`]).
    fn one_note_over(
        &self,
        semitones: &[f64],
        k: usize,
        ri: usize,
        ramp: usize,
        scratch: &mut Scratch,
    ) -> f64 {
        let Some(every) = self.frames_read(semitones, k, ramp, scratch) else {
            return f64::INFINITY;
        };
        let levels = LevelSums::of(&self.one_note[ri][0].rows, scratch, every);
        self.one_note[ri]
            .iter()
            .filter_map(|terms| self.fit(terms, every, &levels, ramp, scratch))
            .map(|(_, miss, _)| miss)
            .fold(f64::INFINITY, f64::min)
    }

    /// The frames a reading at `k` over `ramp` reads, into `scratch`: which
    /// are voiced, and joined to the ramp across no gap longer than
    /// `bridge` frames; and their pitch. Whether all are; `None` when the
    /// frames around the ramp are not one note's run joined across it, or
    /// either side holds fewer than [`NOTE_SIDE_LEAST_FRAMES`].
    fn frames_read(
        &self,
        semitones: &[f64],
        k: usize,
        ramp: usize,
        scratch: &mut Scratch,
    ) -> Option<bool> {
        let at = |j: isize| -> f64 {
            if j < 0 {
                f64::NAN
            } else {
                semitones.get(j as usize).copied().unwrap_or(f64::NAN)
            }
        };
        let k = k as isize;
        let (side, g) = (self.side as isize, ramp as isize);
        // The frames read: voiced, and joined to the ramp across no gap
        // longer than `bridge` frames.
        let voiced = &mut scratch.voiced;
        voiced.clear();
        voiced.resize(2 * self.side + ramp, false);
        let mut gap = 0;
        for j in (k - side..k).rev() {
            if at(j).is_finite() {
                if gap > self.bridge {
                    break;
                }
                gap = 0;
                voiced[(j - k + side) as usize] = true;
            } else {
                gap += 1;
                if j == k - 1 {
                    return None;
                }
            }
        }
        gap = 0;
        for j in k..k + g {
            if at(j).is_finite() {
                gap = 0;
                voiced[(j - k + side) as usize] = true;
            } else {
                gap += 1;
                if gap > self.bridge {
                    return None;
                }
            }
        }
        if !at(k + g).is_finite() {
            return None;
        }
        gap = 0;
        for j in k + g..k + g + side {
            if at(j).is_finite() {
                if gap > self.bridge {
                    break;
                }
                gap = 0;
                voiced[(j - k + side) as usize] = true;
            } else {
                gap += 1;
            }
        }
        let count =
            |keep: &[bool], from: usize, to: usize| keep[from..to].iter().filter(|&&v| v).count();
        let (before, after) = (0..self.side, self.side + ramp..2 * self.side + ramp);
        if count(voiced, before.start, before.end) < NOTE_SIDE_LEAST_FRAMES
            || count(voiced, after.start, after.end) < NOTE_SIDE_LEAST_FRAMES
        {
            return None;
        }
        let every = voiced.iter().all(|&v| v);
        scratch.y.clear();
        scratch
            .y
            .extend((0..voiced.len()).map(|o| at(k - side + o as isize)));
        Some(every)
    }

    /// One fit at one vibrato rate (`terms`) of the frames `scratch` read
    /// ([`NoteFit::frames_read`]), the sums of their level and drift terms
    /// `levels`: the change its notes' levels move beyond their drift, and
    /// its miss ([`Reading::miss`]), and its vibrato's size
    /// ([`Reading::vibrato`]). A frame the first fit misses by far
    /// ([`FIT_OUTLIER_SEMITONES`]) is left out of a second.
    fn fit(
        &self,
        terms: &RateTerms,
        every: bool,
        levels: &LevelSums,
        ramp: usize,
        scratch: &mut Scratch,
    ) -> Option<(f64, f64, f64)> {
        let Scratch {
            voiced,
            y,
            misses,
            middle,
            keep,
        } = scratch;
        let rows = &terms.rows;
        let mut rhs = [0.0; 6];
        rhs[..4].copy_from_slice(&levels.pitch);
        for ((row, &v), _) in rows
            .iter()
            .zip(y.iter())
            .zip(voiced.iter())
            .filter(|(_, on)| **on)
        {
            rhs[4] += row[4] * v;
            rhs[5] += row[5] * v;
        }
        // The first fit, of every frame read: with every frame voiced, its
        // normal matrix is the same at every frame, and eliminated once.
        // Else each sum adds the frames in order, as one sum over all six
        // terms would: the level and drift terms' sums are the same at
        // every rate, and added once.
        let mut c = if every {
            solve_drift_capped(&terms.normal, Some(&terms.eliminated), rhs, self.drift)?
        } else {
            let mut normal = [[0.0; 6]; 6];
            for (line, shared) in normal.iter_mut().zip(&levels.products) {
                line[..4].copy_from_slice(shared);
            }
            for (row, _) in rows.iter().zip(voiced.iter()).filter(|(_, on)| **on) {
                add_vibrato_products(&mut normal, row);
            }
            mirror(&mut normal);
            for (i, line) in normal.iter_mut().enumerate() {
                line[i] += FIT_RIDGE;
            }
            solve_drift_capped(&normal, None, rhs, self.drift)?
        };
        // Each voiced frame's miss, worked out once. No frame missed by
        // FIT_OUTLIER_SEMITONES or less is left out, whatever the middle
        // miss: where none is missed by more, there is no second fit to
        // make; and where more than half are missed by a third of that or
        // less, so is the middle miss, and the least a frame is left out
        // for is FIT_OUTLIER_SEMITONES itself.
        if misses.len() < rows.len() {
            misses.resize(rows.len(), 0.0);
        }
        let (mut sse, mut n, mut small, mut within) = (0.0, 0, 0, true);
        let frames = rows.iter().zip(y.iter()).zip(voiced.iter());
        for (((row, &v), _), miss) in frames.zip(misses.iter_mut()).filter(|((_, on), _)| **on) {
            let e = v - dot(row, &c);
            sse += e * e;
            *miss = e.abs();
            n += 1;
            within &= *miss <= FIT_OUTLIER_SEMITONES;
            small += usize::from(FIT_OUTLIER_MISSES * *miss <= FIT_OUTLIER_SEMITONES);
        }
        let side = self.side;
        if !within {
            let limit = if small > n / 2 {
                FIT_OUTLIER_SEMITONES
            } else {
                middle.clear();
                let voiced_misses = misses.iter().zip(voiced.iter()).filter(|(_, on)| **on);
                middle.extend(voiced_misses.map(|(&miss, _)| miss));
                let typical = if middle.is_empty() {
                    0.0
                } else {
                    *middle.select_nth_unstable_by(n / 2, f64::total_cmp).1
                };
                FIT_OUTLIER_SEMITONES.max(FIT_OUTLIER_MISSES * typical)
            };
            keep.clear();
            keep.extend(
                voiced
                    .iter()
                    .zip(misses.iter())
                    .map(|(&on, &miss)| on && miss <= limit),
            );
            let kept = |from: usize, to: usize| keep[from..to].iter().filter(|&&k| k).count();
            if keep != voiced
                && kept(0, side) >= NOTE_SIDE_LEAST_FRAMES
                && kept(side + ramp, 2 * side + ramp) >= NOTE_SIDE_LEAST_FRAMES
            {
                (c, sse) = self.fit_kept(rows, y, keep)?;
                // A frame left out still counts, as missed by the least a
                // frame is left out for: else a fit a frame or two off a
                // step, which leaves out the other note's first frames,
                // would miss less than the fit at it.
                let left_out = n - keep.iter().filter(|&&k| k).count();
                sse += left_out as f64 * FIT_OUTLIER_SEMITONES * FIT_OUTLIER_SEMITONES;
            }
        }
        // The miss per frame of the notes, the ramp's frames not counted:
        // they add their miss but not their number, or a longer ramp's fit
        // would thin out a slip's miss over more frames than a shorter's.
        let notes = voiced[..side].iter().chain(&voiced[side + ramp..]);
        let notes = notes.filter(|&&on| on).count();
        let change = (c[1] - c[0]) - (ramp as f64 + 1.0) * (c[2] + c[3]) / 2.0;
        Some((change, sse / notes.max(1) as f64, c[4].hypot(c[5])))
    }

    /// The fit of the frames `keep` marks alone, and its squared miss of
    /// them.
    fn fit_kept(&self, rows: &[Terms], y: &[f64], keep: &[bool]) -> Option<(Terms, f64)> {
        let mut normal = [[0.0; 6]; 6];
        for (row, _) in rows.iter().zip(keep).filter(|(_, k)| **k) {
            add_products(&mut normal, row);
        }
        mirror(&mut normal);
        for (i, line) in normal.iter_mut().enumerate() {
            line[i] += FIT_RIDGE;
        }
        let mut rhs = [0.0; 6];
        for ((row, &v), _) in rows.iter().zip(y).zip(keep).filter(|(_, k)| **k) {
            for (r, t) in rhs.iter_mut().zip(row) {
                *r += t * v;
            }
        }
        let c = solve_drift_capped(&normal, None, rhs, self.drift)?;
        let mut sse = 0.0;
        for ((row, &v), _) in rows.iter().zip(y).zip(keep).filter(|(_, k)| **k) {
            let e = v - dot(row, &c);
            sse += e * e;
        }
        Some((c, sse))
    }
}

/// The buffers a reading works in, kept from frame to frame (a take's
/// analysis for a run of frames, Live for all): no fit allocates its own.
#[derive(Debug, Clone, Default)]
struct Scratch {
    /// The frames read ([`NoteFit::frames_read`]): which are voiced, and
    /// their pitch.
    voiced: Vec<bool>,
    y: Vec<f64>,
    /// Each voiced frame's miss of a fit (stale where not voiced), the
    /// voiced frames' misses to find their middle in, and the frames kept
    /// for the fit made again.
    misses: Vec<f64>,
    middle: Vec<f64>,
    keep: Vec<bool>,
}

/// A reading's sums over its voiced frames of the level and drift terms
/// (the first four of [`Terms`], the same at every vibrato rate): their
/// products with each other (as [`add_products`] adds them, on the
/// diagonal and above it), and with the pitch.
struct LevelSums {
    products: [[f64; 4]; 4],
    pitch: [f64; 4],
}

impl LevelSums {
    /// The sums over the frames `scratch` read of `rows`' level and drift
    /// terms, in frame order; the products only where not `every` frame is
    /// voiced (else the reading's own sums of all frames hold them).
    fn of(rows: &[Terms], scratch: &Scratch, every: bool) -> Self {
        let mut sums = LevelSums {
            products: [[0.0; 4]; 4],
            pitch: [0.0; 4],
        };
        let frames = rows.iter().zip(&scratch.y).zip(&scratch.voiced);
        for ((row, &v), _) in frames.filter(|(_, on)| **on) {
            if !every {
                for i in 0..4 {
                    if row[i] != 0.0 {
                        for j in i..4 {
                            sums.products[i][j] += row[i] * row[j];
                        }
                    }
                }
            }
            for (p, &t) in sums.pitch.iter_mut().zip(row) {
                *p += t * v;
            }
        }
        sums
    }
}

/// [`add_products`] for the products that hold a vibrato term (the last
/// two of [`Terms`]) alone.
fn add_vibrato_products(sums: &mut [Terms; 6], row: &Terms) {
    for i in 0..6 {
        if row[i] != 0.0 {
            for j in i.max(4)..6 {
                sums[i][j] += row[i] * row[j];
            }
        }
    }
}

/// Adds `row`'s products of terms into `sums`, on the diagonal and above
/// it ([`mirror`] fills in the rest). A product with a term naught at the
/// frame (each note's terms are, on the other note's frames) is not added:
/// it would leave the sum as it is.
fn add_products(sums: &mut [Terms; 6], row: &Terms) {
    for i in 0..6 {
        if row[i] != 0.0 {
            for j in i..6 {
                sums[i][j] += row[i] * row[j];
            }
        }
    }
}

/// Fills in `sums` below the diagonal from above it: each product of two
/// terms is the same either way round, and so is each sum of them.
fn mirror<const N: usize>(sums: &mut [[f64; N]; N]) {
    for i in 1..N {
        let (above, from_here) = sums.split_at_mut(i);
        for (below, line) in from_here[0].iter_mut().zip(above.iter()) {
            *below = line[i];
        }
    }
}

fn dot(a: &Terms, b: &Terms) -> f64 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// The least-squares terms for `normal`·c = `rhs`, each note's drift (terms
/// 2 and 3) held within `cap` either way: a drift past it is set at the cap
/// and the rest fitted again. `eliminated`, where `normal` is shared by
/// many fits, holds its eliminations, each made once.
fn solve_drift_capped(
    normal: &[Terms; 6],
    eliminated: Option<&Eliminations>,
    rhs: Terms,
    cap: f64,
) -> Option<Terms> {
    let solve = |fixed: &[Option<f64>; 6]| -> Option<Terms> {
        let (mut a, mut b) = (*normal, rhs);
        hold(&mut a, &mut b, fixed);
        match eliminated {
            Some(eliminated) => Some(eliminated.held(fixed)?.solve(b)),
            None => Some(Elimination::of(a)?.solve(b)),
        }
    };
    let mut fixed: [Option<f64>; 6] = [None; 6];
    let mut c = solve(&fixed)?;
    for _ in 0..2 {
        let mut changed = false;
        for i in [2, 3] {
            if fixed[i].is_none() && c[i].abs() > cap {
                fixed[i] = Some(cap.copysign(c[i]));
                changed = true;
            }
        }
        if !changed {
            break;
        }
        c = solve(&fixed)?;
    }
    Some(c)
}

/// Sets in `a`·c = `b` the terms `fixed` holds: each one's column moved
/// over to `b`, and its row made its own.
fn hold(a: &mut [Terms; 6], b: &mut Terms, fixed: &[Option<f64>; 6]) {
    for (i, f) in fixed.iter().enumerate() {
        if let Some(v) = *f {
            for r in 0..6 {
                b[r] -= a[r][i] * v;
                a[r][i] = 0.0;
            }
            a[i] = [0.0; 6];
            a[i][i] = 1.0;
            b[i] = v;
        }
    }
}

/// A normal matrix's eliminations ([`Elimination`]) with each set of the
/// notes' drifts held ([`solve_drift_capped`]): none, the first's, the
/// second's, both. Which a matrix with terms held eliminates to does not
/// hang on what they are held at. `None` where singular.
#[derive(Debug, Clone)]
struct Eliminations([Option<Elimination>; 4]);

impl Eliminations {
    fn of(normal: &[Terms; 6]) -> Self {
        Self(std::array::from_fn(|held| {
            let mut fixed = [None; 6];
            fixed[2] = (held & 1 != 0).then_some(1.0);
            fixed[3] = (held & 2 != 0).then_some(1.0);
            let (mut a, mut b) = (*normal, [0.0; 6]);
            hold(&mut a, &mut b, &fixed);
            Elimination::of(a)
        }))
    }

    /// The elimination with the drifts `fixed` holds held (it holds no
    /// other term).
    fn held(&self, fixed: &[Option<f64>; 6]) -> Option<&Elimination> {
        let held = usize::from(fixed[2].is_some()) | usize::from(fixed[3].is_some()) << 1;
        self.0[held].as_ref()
    }
}

/// A matrix eliminated by rows with partial pivoting: the row swapped in
/// at each column, the multiple of it taken off each row below, and the
/// upper triangle left. The right-hand side goes through the same steps in
/// the same order whenever it is solved, so a matrix many fits share (a
/// reading with every frame voiced) is eliminated once, and each fit gets
/// exactly what eliminating it afresh would give.
#[derive(Debug, Clone)]
struct Elimination {
    pivots: [usize; 6],
    multiples: [Terms; 6],
    upper: [Terms; 6],
}

impl Elimination {
    /// `None` when `a` is singular.
    fn of(mut a: [Terms; 6]) -> Option<Self> {
        let mut pivots = [0; 6];
        let mut multiples = [[0.0; 6]; 6];
        for col in 0..6 {
            let pivot = (col..6).max_by(|&x, &y| a[x][col].abs().total_cmp(&a[y][col].abs()))?;
            if a[pivot][col].abs() < 1e-12 {
                return None;
            }
            a.swap(col, pivot);
            pivots[col] = pivot;
            let pivot_row = a[col];
            for r in col + 1..6 {
                let f = a[r][col] / pivot_row[col];
                if f != 0.0 {
                    for (x, p) in a[r][col..].iter_mut().zip(&pivot_row[col..]) {
                        *x -= f * p;
                    }
                    multiples[r][col] = f;
                }
            }
        }
        Some(Self {
            pivots,
            multiples,
            upper: a,
        })
    }

    /// The c with `a`·c = `b`.
    fn solve(&self, mut b: Terms) -> Terms {
        for col in 0..6 {
            b.swap(col, self.pivots[col]);
            for r in col + 1..6 {
                let f = self.multiples[r][col];
                if f != 0.0 {
                    b[r] -= f * b[col];
                }
            }
        }
        let a = &self.upper;
        let mut x = [0.0; 6];
        for r in (0..6).rev() {
            let s: f64 = (r + 1..6).map(|c| a[r][c] * x[c]).sum();
            x[r] = (b[r] - s) / a[r][r];
        }
        x
    }
}

/// The fit of the notes around a ramp ([`NoteFit::reading`]).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Reading {
    /// How far the second note's level moves from the first's, beyond what
    /// their drift carries across the ramp, in semitones.
    change: f64,
    /// The fit's squared miss of the voiced frames, in semitones², a frame
    /// left out counted as missed by [`FIT_OUTLIER_SEMITONES`], per voiced
    /// frame of its two notes (the ramp's not counted); infinite where
    /// there is no fit.
    miss: f64,
    /// The ramp's length in frames.
    ramp: usize,
    /// One note's miss over the same frames, as `miss` is counted
    /// ([`ONE_NOTE_GAIN`]); infinite where not read (no change).
    one_note: f64,
    /// The fit's vibrato, its swing either way, in semitones
    /// ([`NOTE_CHANGE_VIBRATO_SHARE`]).
    vibrato: f64,
}

impl Reading {
    /// Where there is no fit: no change.
    const NONE: Reading = Reading {
        change: 0.0,
        miss: f64::INFINITY,
        ramp: 2,
        one_note: f64::INFINITY,
        vibrato: 0.0,
    };
}

/// Semitones above A4 per frame, NaN where unvoiced (or the Hz is not a
/// pitch).
fn semitones_of(pitch: &[Option<f64>]) -> Vec<f64> {
    pitch.iter().map(|hz| semitone_of(*hz)).collect()
}

fn semitone_of(hz: Option<f64>) -> f64 {
    match hz {
        Some(hz) if hz.is_finite() && hz > 0.0 => 12.0 * (hz / 440.0).log2(),
        _ => f64::NAN,
    }
}

/// How many frames to either side a frame's steadiness reads
/// ([`steady_frames_between`] its run's edges and [`note_changes`]): 45,
/// 480 ms, at the defaults, how far the live monitor's averages run behind
/// the voice ([`SteadyStream`]).
pub fn steady_reach(hop: i64, fft_size: i64, sample_rate: i64) -> usize {
    let (side, ramps) = reading_spans(hop, sample_rate);
    let longest = ramps.into_iter().max().unwrap_or(2);
    let edge = timbre_edge_frames(hop, fft_size);
    (edge + change_reach(side, longest) - 1).max(quick_reach(edge).1)
}

/// Whether the fit at frame `at` of `readings` (one a frame) is a change:
/// its notes' levels move [`NOTE_CHANGE_SEMITONES`] or more, and by
/// [`NOTE_CHANGE_VIBRATO_SHARE`] of its vibrato; it misses the pitch
/// clearly less than one note does ([`ONE_NOTE_GAIN`]); and it misses it
/// least within `best_within` frames before it and to
/// `best_within` after it or its ramp's end, whichever is further (the
/// earliest, on a tie). A glide's ramp that ends at a step reads the
/// step too, but misses by more than the fit at the step. If so, how many
/// frames from `at` its cuts reach: the frames on its ramp after the first
/// are stepped into, so the cuts clear the frames whose windows hold both
/// notes.
fn change_at(readings: &[Reading], at: usize, best_within: usize) -> Option<usize> {
    let r = readings[at];
    if r.change.abs() < NOTE_CHANGE_SEMITONES
        || r.change.abs() < NOTE_CHANGE_VIBRATO_SHARE * r.vibrato
        || (r.miss + ONE_NOTE_NOISE) * ONE_NOTE_GAIN >= r.one_note + ONE_NOTE_NOISE
    {
        return None;
    }
    let from = at.saturating_sub(best_within);
    let to = (at + best_within.max(r.ramp - 1) + 1).min(readings.len());
    let closest = (from..to)
        .all(|j| j == at || readings[j].miss > r.miss || (readings[j].miss == r.miss && j > at));
    closest.then_some(r.ramp)
}

/// Per frame of `pitch` (Hz, `None` where unvoiced; frames `hop` samples
/// apart at `sample_rate`), whether a note change steps into it: the
/// frames whose windows hold both notes, so the cuts there clear them.
///
/// The rule. At every frame it fits the pitch [`NOTE_READ_MS`] either side
/// as two notes joined by a straight ramp: each note a level with a slow
/// drift (up to [`NOTE_DRIFT_SEMITONES_PER_SECOND`]), one vibrato swinging
/// over both (3 to 8 times a second, its size and phase fitted), the ramp
/// two or three frames (a step, as the tracker's window smears it) or a
/// glide of up to 150 ms, a longer ramp read only where it fits clearly
/// better ([`RAMP_GAIN`]). A frame the fit misses by half a semitone or
/// more (a tracker's octave slip, a stray frame) is left out of it, and
/// charged that half semitone ([`FIT_OUTLIER_SEMITONES`]). The frame is a
/// change where three things hold: the second level moves
/// [`NOTE_CHANGE_SEMITONES`] or more from the first, beyond the drift, and
/// by nearly half the vibrato's swing or more ([`NOTE_CHANGE_VIBRATO_SHARE`]);
/// the fit misses the pitch clearly less than one note does over the same
/// frames ([`ONE_NOTE_GAIN`]); and it misses the pitch least of the fits
/// from half a reading (64 ms) before it to half a reading or its ramp's
/// end after it. A vibrato swings both notes alike and never moves a
/// level; a step moves it and stays. The rule reads each frame's own
/// pitch: through a median a step reached its neighbours' frames cut in
/// two, and a third to a half of the semitones sung with a vibrato were
/// missed.
///
/// Measured through the app's own analyses, the take's and Live's, on
/// phrases sung at 48 kHz (`vocara_services`' end-to-end tests, and some
/// 4700 phrases more): every frame whose window holds two notes is out at
/// steps of 1 to 3 semitones and wide intervals under a vibrato up to
/// ±0.75 semitone, but for a few that spike nothing, at straight moves of
/// 0.7 semitone and more, at the changes of scales and arpeggios of 150 ms
/// notes and longer, at glides of 20 ms (and of 40 ms over two semitones or
/// more), at changes 60 ms from an onset, a release or a dropout, and
/// beside a tracker's octave slip. What it misses or gets wrong:
/// - a step that falls on the vibrato's swing the other way can leave a few
///   two-note frames in: under ±1 and ±1.5, at 7 and 28 changes of 2160 in
///   the take (5 and 27 in Live); under ±0.5 and ±0.75, up to three frames
///   at 1 and 9 changes of 3840 (2 and 8 in Live), all of two or three
///   semitones. None of them spikes the Ring; one frame of Live's reads its
///   H1−H2 3.3 dB off its note's;
/// - it takes a vibrato for a sine. What is left of one that swings unevenly
///   it can read as a move of the level, and a held note loses many of its
///   frames, in the take and in Live alike (those kept are still the note's
///   own). Of two-second notes at 220 to 523 Hz under a vibrato of 5 to
///   6.5 Hz with a second harmonic of 10%, 57% of the frames are kept at
///   ±0.75 semitone and 36% at ±1, and all at ±0.5; with one of 5%, 92% at
///   ±1 and 38% at ±1.5; with one of 15%, 66% at ±0.5. Under a sine 99% or
///   more are kept up to ±1.5. Those phrases are synthesized. Trained
///   singers' vibratos have a second harmonic of 8.3% in the middle case and
///   under 15.4% in nine of ten (25 readings on held notes of the VocalSet
///   recordings), and of 71 such notes a copy of this rule in Python keeps
///   87.6% of the frames, 83.8% under ±0.75 and wider;
/// - a glide is left in more often the longer it takes: of the changes by
///   glides of 40, 75, 110 and 150 ms, 198 of 216, 125 of 144, 75 of 144
///   and 67 of 72 are cleared, and the frames left in spike up to 12 dB;
/// - in a run of quick notes the fits reach across several notes: about
///   half the changes beside a note of 100 to 120 ms are left in, three in
///   four beside one of 80 to 100 ms, one in five beside one of 120 to
///   140 ms. [`steady_frames_of`] then cuts most of their frames that spike
///   ([`quick_two_notes`]): of 256 such changes, 90 are still left in and
///   17 of those spike by more than 10 dB, up to 21.6 dB (19 of 92 in Live,
///   up to 27.2 dB);
/// - that cut looks for a frame whose Ring stands out from the frames three
///   and four either side, and where those hold two notes as well it stays:
///   in dense runs, in fast trills and at a lone grace note, sung in a voice
///   with little over 2 kHz. A trill of sixteen notes, up and back 8 times a
///   second, there keeps 19 to 41 frames that spike by more than 10 dB: by
///   up to 25 dB at 220 Hz, and by up to 54 dB at 523 Hz. A grace note of
///   60 ms keeps one of 41 dB. A voice with partials over 2 kHz spikes 12 dB
///   at most in any of these (15 dB in a whole-tone trill that moves
///   smoothly from note to note), and the cut hardly fires;
/// - it cuts some frames of a held note: up to eight at a phrase's start
///   or end, where the tracker's first or last frame reads off the note;
///   up to 46 of a phrase under a vibrato of ±1.5 at 660 Hz (38 in Live),
///   and up to ten under ±1; up to 32 of a two-second note under ±30
///   cents of jitter (none under ±20); some ten mid-note in a few phases
///   of a scale of 250 ms notes under a vibrato, where a fit reaches the
///   steps either side;
/// - a jump, a slide and a jump the same way (a scoop between two steps)
///   under a vibrato is read as one slow move and left in;
/// - a slide faster than some 12 semitones a second (a siren up an octave
///   in under a second) is read as a glide, and half its frames or more
///   are cut ([`NOTE_DRIFT_SEMITONES_PER_SECOND`]);
/// - on a clean track, which no tracker gives, a step of half a semitone
///   is cut;
/// - at 16 kHz and under (64 ms frames at 8 kHz) a vibrato swings within
///   a few frames and a light slow one under a slide can be cut.
///
/// Tried against the uneven vibratos, and not in: a second, longer reading
/// wherever a change is read. It fitted one note, with a vibrato and its
/// second and third harmonics, to the pitch 256 ms either side of the ramp,
/// and dropped the change where the fit was good, the harmonics small, and
/// the pitch's mean over the whole cycle before the ramp within 0.2 semitone
/// of the one after it. A held note under ±0.9 to ±1.2 with a second
/// harmonic of 10% kept 90% of its frames for 56%, and the cost was 0.2% of
/// the fits'. But some of the cuts it drops hid a spike. Over 6900
/// synthesized phrases a neighbour note of 68 ms, a semitone down under a
/// vibrato of ±0.49, lost its cut: 6610 steady frames spiked by more than
/// 10 dB for 6609 (in Live 6803 for 6802). With the means held to 0.15
/// semitone, over 6900 others, no neighbour did; but where Live's tracker
/// hears a note through a rest of under 80 ms and on, at one pitch, the cut
/// at the rest went, and two more frames spiked, by up to 20 dB (6994 for
/// 6992; the take's 6822 stayed). At most one more had been set as the
/// limit before that run.
///
/// Pure and local: whether a frame is one reads only the frames within
/// [`steady_reach`] less the run's edges, 480 ms at 48 kHz.
pub fn note_changes(pitch: &[Option<f64>], hop: i64, sample_rate: i64) -> Vec<bool> {
    let fit = NoteFit::new(hop, sample_rate);
    let semitones = semitones_of(pitch);
    let n = semitones.len();
    let readings = readings_of(&fit, &semitones, spare_cores());
    let mut steps = vec![false; n];
    for at in 0..n {
        if let Some(ramp) = change_at(&readings, at, fit.best_within) {
            for step in steps.iter_mut().take(at + ramp).skip(at + 1) {
                *step = true;
            }
        }
    }
    steps
}

/// The fewest frames whose fits [`readings_of`] shares out to each further
/// thread: some 300 ms of work, against a thread's start of a few dozen µs.
const READINGS_PER_THREAD_LEAST: usize = 2048;

/// How many frames' fits a thread makes before it takes on more: some 40 ms
/// of work on a core of its own. At the end the analysis waits for the runs
/// its helpers are still at, one each at most: longer than that where the
/// system gives a helper a slow core or little time.
const READINGS_PER_RUN: usize = 256;

/// Each frame's fit ([`NoteFit::reading`]) of `semitones`, shared out in
/// runs of frames over this thread and the `cores` it can borrow: a take's
/// analysis makes some 150 fits a frame, a few seconds' work for ten
/// minutes on one core. Each fit reads `semitones` alone, so it is the same
/// whichever thread makes it.
fn readings_of(fit: &NoteFit, semitones: &[f64], cores: &SpareCores) -> Vec<Reading> {
    let n = semitones.len();
    let mut readings = vec![Reading::NONE; n];
    let helpers = n.div_ceil(READINGS_PER_THREAD_LEAST).saturating_sub(1);
    cores.fill_in_runs(
        "vocara-note-fits",
        &mut readings,
        READINGS_PER_RUN,
        helpers,
        |from, run| {
            let mut scratch = Scratch::default();
            for (i, reading) in run.iter_mut().enumerate() {
                *reading = fit.reading(semitones, from + i, &mut scratch);
            }
        },
    );
    readings
}

/// [`steady_frames_of`], as frames come (the live monitor's): each frame
/// is decided once [`steady_reach`] more follow it, or at
/// [`SteadyStream::finish`], and handed back with its `T` if steady. The
/// take's rule exactly, a frame at a time: each frame's fit is made once,
/// as soon as the frames it reads are in, from the same frames a take's
/// is.
#[derive(Debug, Clone)]
pub struct SteadyStream<T> {
    fit: NoteFit,
    /// [`vibrato_rates`], for the short readings ([`quick_two_notes`]).
    rates: Vec<f64>,
    scratch: Scratch,
    edge: usize,
    /// The frames kept, the first of them frame `first` of the stream:
    /// semitones (NaN where unvoiced), Ring, value, whether stepped into.
    semitones: VecDeque<f64>,
    rings: VecDeque<f64>,
    values: VecDeque<T>,
    steps: VecDeque<bool>,
    /// The fits made, from frame `first` on.
    readings: VecDeque<Reading>,
    first: usize,
    /// How many frames have come.
    count: usize,
    /// How many frames are tested as changes.
    changed: usize,
    /// How many frames are decided.
    decided: usize,
}

impl<T: Clone> SteadyStream<T> {
    /// A stream at the analyzer's framing.
    pub fn new(hop: i64, fft_size: i64, sample_rate: i64) -> Self {
        Self {
            fit: NoteFit::new(hop, sample_rate),
            rates: vibrato_rates(hop, sample_rate),
            scratch: Scratch::default(),
            edge: timbre_edge_frames(hop, fft_size),
            semitones: VecDeque::new(),
            rings: VecDeque::new(),
            values: VecDeque::new(),
            steps: VecDeque::new(),
            readings: VecDeque::new(),
            first: 0,
            count: 0,
            changed: 0,
            decided: 0,
        }
    }

    /// Takes in the next frame, its pitch `Some` when voiced (a pitch that
    /// is not a finite positive Hz counts as unvoiced) and its Ring in dB:
    /// `steady` gets each frame's value now decided steady, in frame order.
    pub fn push(&mut self, pitch: Option<f64>, ring: f64, value: T, mut steady: impl FnMut(T)) {
        self.semitones.push_back(semitone_of(pitch));
        self.rings.push_back(ring);
        self.values.push_back(value);
        self.steps.push_back(false);
        self.count += 1;
        self.advance(false, &mut steady);
    }

    /// Ends the frames, as a take's end does: `steady` gets the value of
    /// each frame left that is decided steady, in frame order, and the
    /// stream starts afresh. For the end of the frames (the stream stopped
    /// mid-note), which a take's rule reads as silence: left undecided, a
    /// note still sounding at the end lost its last frames from what the
    /// stream counted.
    pub fn finish(&mut self, mut steady: impl FnMut(T)) {
        self.advance(true, &mut steady);
        self.clear();
    }

    /// Forgets the frames.
    pub fn clear(&mut self) {
        self.semitones.clear();
        self.rings.clear();
        self.values.clear();
        self.steps.clear();
        self.readings.clear();
        self.first = 0;
        self.count = 0;
        self.changed = 0;
        self.decided = 0;
    }

    /// Makes each fit, tests each change and decides each frame whose
    /// frames are in: all of them once the frames have `ended`.
    fn advance(&mut self, ended: bool, steady: &mut impl FnMut(T)) {
        let longest = self.fit.longest();
        let lead = |frames: usize, by: usize| {
            if ended {
                frames
            } else {
                frames.saturating_sub(by)
            }
        };
        // A fit reads `side` frames past its longest ramp.
        let fits_to = lead(self.count, longest + self.fit.side - 1);
        let semitones = self.semitones.make_contiguous();
        while self.first + self.readings.len() < fits_to {
            let k = self.readings.len();
            let reading = self.fit.reading(semitones, k, &mut self.scratch);
            self.readings.push_back(reading);
        }
        // A change reads the fits `best_within` before it and `ahead` after.
        let made = self.first + self.readings.len();
        let changes_to = lead(made, self.fit.ahead());
        let readings = self.readings.make_contiguous();
        while self.changed < changes_to {
            let at = self.changed - self.first;
            if let Some(ramp) = change_at(readings, at, self.fit.best_within) {
                for fr in at + 1..at + ramp {
                    if let Some(s) = self.steps.get_mut(fr) {
                        *s = true;
                    }
                }
            }
            self.changed += 1;
        }
        // A frame reads the voicing and the steps `edge` either side, and
        // the pitch and Ring `quick_reach` either side; a frame's step is
        // known once the changes before it are.
        let (quick_back, quick_ahead) = quick_reach(self.edge);
        let decide_to = if ended {
            self.count
        } else {
            (self.changed + 1)
                .saturating_sub(self.edge)
                .min(self.count.saturating_sub(quick_ahead))
        };
        let semitones: &[f64] = self.semitones.make_contiguous();
        let rings: &[f64] = self.rings.make_contiguous();
        while self.decided < decide_to {
            let fr = self.decided - self.first;
            let edge = self.edge;
            let voiced = |j: usize| semitones.get(j).is_some_and(|s| s.is_finite());
            let is = self.decided >= edge
                && (fr - edge..=fr + edge).all(voiced)
                && !(fr + 1 - edge..=fr + edge).any(|j| self.steps.get(j) == Some(&true))
                && !quick_two_notes(semitones, rings, fr, edge, &self.rates);
            if is {
                steady(self.values[fr].clone());
            }
            self.decided += 1;
        }
        // The frames no fit, change or frame still to come reads.
        let keep_from = made
            .saturating_sub(self.fit.side)
            .min(self.changed.saturating_sub(self.fit.best_within))
            .min(self.decided.saturating_sub(self.edge.max(quick_back)));
        while self.first < keep_from {
            self.semitones.pop_front();
            self.rings.pop_front();
            self.values.pop_front();
            self.steps.pop_front();
            self.readings.pop_front();
            self.first += 1;
        }
    }
}

/// How far a steady frame's Ring must stand from its neighbours' to be
/// read as a two-note window's in a run of quick notes
/// ([`quick_two_notes`]), in dB: above or below every voiced frame three
/// and four frames away (a window away, at the defaults), on both sides,
/// by more than this. A window holding two notes reads garbage, Ring
/// jumping by up to 40 dB; one note's frames read within a few dB of each
/// other, though a note with partials near 2 kHz swings by tens of dB
/// under a vibrato, which is why the pitch must also step there.
const QUICK_RING_DB: f64 = 10.0;

/// How much better than one note the short reading's two notes must fit
/// the pitch ([`quick_two_notes`]), with [`QUICK_NOISE`] added to both:
/// twice as well. A held note's frames, and a slide's, fit one note.
const QUICK_GAIN: f64 = 2.0;

/// The tracker's noise for the short reading, in semitones² (mean
/// squared).
const QUICK_NOISE: f64 = 0.002;

/// How much better than the short reading's two notes one note under a
/// vibrato must fit the same frames for the step read there to be the
/// vibrato's swing, with [`QUICK_NOISE`] added to both: half again as well.
/// Half a cycle of a vibrato of 5 Hz and up is as long as the reading, and
/// steps as two notes do: on held notes under vibratos of ±0.5 to ±1.5 at 5
/// to 7.5 Hz a step was read at 43% of the frames, and only the Ring kept
/// them (one swinging twice a cycle by 20 dB either way lost a quarter of a
/// held note's frames, a third at 6.5 Hz). With this one is read at 1 frame
/// in 10,000 under a vibrato that swings as a sine; at 3 in 100 with 20
/// cents of jitter or a second harmonic of 15%, and at 11 in 100 with one of
/// 25%.
///
/// What it costs: of the steps in quick runs, whose notes hold their level,
/// one in a thousand is taken for a vibrato, and over 714 other phrases
/// (steps, scales, glides, trills, random singing) 12 more frames that spike
/// by more than 10 dB stay in (399, and 402 in Live). A whole-tone trill
/// sung with smooth moves of 60 ms between its notes swings as a wide
/// vibrato does: over sixty of them, at 65 to 110 ms a note, 69 frames stay
/// that would be cut, 14 of them spiking by more than 10 dB (85 against 71),
/// by up to 15 dB either way.
const QUICK_VIBRATO_GAIN: f64 = 1.5;

/// The ramps the short reading tries, for windows `edge` frames long: the
/// tracker reads each frame's pitch over the frame's own window, and smears
/// a step over half a window's frames to three quarters of them. Two and
/// three frames at the app's framing (a window of 2048 samples, frames 512
/// apart: four frames).
fn quick_ramps(edge: usize) -> [usize; 2] {
    [edge / 2, edge * 3 / 4].map(|ramp| ramp.max(1))
}

/// A short reading at one frame ([`quick_reading`]).
#[derive(Clone, Copy, Debug)]
struct QuickReading {
    /// How far the second note's level is from the first's, in semitones.
    change: f64,
    /// Its miss of the pitch and one note's, in semitones² (mean squared).
    miss: f64,
    one_note: f64,
    /// The ramp's length in frames.
    ramp: usize,
}

/// The short reading at frame `k` of `semitones` over a ramp of `ramp`
/// frames: `side` frames either side of the ramp fitted as two notes
/// sharing one slope, and as one note with one slope. `None` unless all
/// its frames are voiced (the frames past either end are not).
fn quick_fit(semitones: &[f64], k: isize, side: usize, ramp: usize) -> Option<QuickReading> {
    let pitch = |j: isize| -> Option<f64> {
        let s = *semitones.get(usize::try_from(j).ok()?)?;
        s.is_finite().then_some(s)
    };
    let (side, g) = (side as isize, ramp as isize);
    if (k - side..k + g + side).any(|j| pitch(j).is_none()) {
        return None;
    }
    // Each frame read: its distance from the ramp's middle, its pitch.
    let middle = (ramp as f64 - 1.0) / 2.0;
    let point = |j: isize| ((j - k) as f64 - middle, pitch(j).unwrap_or(f64::NAN));
    let (first, second) = (k - side..k, k + g..k + g + side);
    let means = |frames: &mut dyn Iterator<Item = isize>, n: f64| {
        let (x, y) = frames
            .map(point)
            .fold((0.0, 0.0), |(sx, sy), (x, y)| (sx + x, sy + y));
        (x / n, y / n)
    };
    let centred = |frames: &mut dyn Iterator<Item = isize>, (mx, my): (f64, f64)| {
        frames.map(point).fold((0.0, 0.0), |(sxy, sxx), (x, y)| {
            (sxy + (x - mx) * (y - my), sxx + (x - mx) * (x - mx))
        })
    };
    let squared = |frames: &mut dyn Iterator<Item = isize>, level: f64, slope: f64| {
        frames.map(point).fold(0.0, |sum, (x, y)| {
            let e = y - level - slope * x;
            sum + e * e
        })
    };
    let n = side as f64;
    // Two notes, one slope.
    let (a, b) = (means(&mut first.clone(), n), means(&mut second.clone(), n));
    let (a_xy, a_xx) = centred(&mut first.clone(), a);
    let (b_xy, b_xx) = centred(&mut second.clone(), b);
    let slope = (a_xy + b_xy) / (a_xx + b_xx);
    let (first_level, second_level) = (a.1 - slope * a.0, b.1 - slope * b.0);
    let miss = (squared(&mut first.clone(), first_level, slope)
        + squared(&mut second.clone(), second_level, slope))
        / (2.0 * n);
    // One note, one slope.
    let both = || first.clone().chain(second.clone());
    let one = means(&mut both(), 2.0 * n);
    let (xy, xx) = centred(&mut both(), one);
    let one_slope = xy / xx;
    let one_level = one.1 - one_slope * one.0;
    let one_note = squared(&mut both(), one_level, one_slope) / (2.0 * n);
    Some(QuickReading {
        change: second_level - first_level,
        miss,
        one_note,
        ramp,
    })
}

/// The short reading at frame `k` ([`quick_fit`]), a window's frames
/// (`side`) either side, over the ramp of [`quick_ramps`] that fits best, a
/// longer one only where it fits clearly better ([`RAMP_GAIN`]).
fn quick_reading(semitones: &[f64], k: isize, side: usize) -> Option<QuickReading> {
    let mut best: Option<QuickReading> = None;
    for ramp in quick_ramps(side) {
        let Some(r) = quick_fit(semitones, k, side, ramp) else {
            continue;
        };
        if best.is_some_and(|b| (r.miss + QUICK_NOISE) * RAMP_GAIN >= b.miss + QUICK_NOISE) {
            continue;
        }
        best = Some(r);
    }
    best
}

/// Whether a short reading reads a step: its notes' levels move
/// [`NOTE_CHANGE_SEMITONES`] or more, and it fits clearly better than one
/// note ([`QUICK_GAIN`]).
fn quick_step(r: &QuickReading) -> bool {
    r.change.abs() >= NOTE_CHANGE_SEMITONES
        && (r.miss + QUICK_NOISE) * QUICK_GAIN < r.one_note + QUICK_NOISE
}

/// One note's least miss under a vibrato, at any of `rates` (radians a
/// frame), of the frames `r`, the short reading at frame `k`, reads, its
/// ramp's included: in semitones² (mean squared). The note is one level, the
/// vibrato a sine and a cosine from the frames' middle: about it the sine
/// is odd and the other two even, and each term's share of the pitch's
/// swing about its mean comes off alone.
fn quick_vibrato_miss(
    semitones: &[f64],
    k: isize,
    side: usize,
    r: &QuickReading,
    rates: &[f64],
) -> f64 {
    let from = usize::try_from(k - side as isize).unwrap_or(0);
    let pitch = &semitones[from..from + 2 * side + r.ramp];
    let n = pitch.len() as f64;
    let mean = pitch.iter().sum::<f64>() / n;
    let swing: f64 = pitch.iter().map(|y| (y - mean) * (y - mean)).sum();
    let angle = |i: usize, w: f64| w * (i as f64 - (n - 1.0) / 2.0);
    // How much of the swing `term` takes off, less its mean.
    let share = |term: &dyn Fn(usize) -> f64| {
        let level = (0..pitch.len()).map(term).sum::<f64>() / n;
        let (mut with_pitch, mut own) = (0.0, 0.0);
        for (i, y) in pitch.iter().enumerate() {
            let t = term(i) - level;
            with_pitch += t * (y - mean);
            own += t * t;
        }
        if own > 1e-9 {
            with_pitch * with_pitch / own
        } else {
            0.0
        }
    };
    let taken = rates
        .iter()
        .map(|&w| share(&|i| angle(i, w).sin()) + share(&|i| angle(i, w).cos()))
        .fold(0.0, f64::max);
    (swing - taken).max(0.0) / n
}

/// The ramp of the step the short reading reads at frame `k`, if it does
/// and misses the pitch least of the steps read within `best_within`
/// frames either side (the earliest, on a tie), and one note's vibrato
/// does not fit clearly better ([`QUICK_VIBRATO_GAIN`]).
fn quick_step_at(
    semitones: &[f64],
    k: isize,
    side: usize,
    best_within: usize,
    rates: &[f64],
) -> Option<usize> {
    let r = quick_reading(semitones, k, side).filter(quick_step)?;
    let best_within = best_within as isize;
    let closest = (k - best_within..=k + best_within).all(|j| {
        j == k
            || quick_reading(semitones, j, side)
                .filter(quick_step)
                .is_none_or(|q| q.miss > r.miss || (q.miss == r.miss && j > k))
    });
    if !closest {
        return None;
    }
    let vibrato = quick_vibrato_miss(semitones, k, side, &r, rates);
    let swings = (vibrato + QUICK_NOISE) * QUICK_VIBRATO_GAIN < r.miss + QUICK_NOISE;
    (!swings).then_some(r.ramp)
}

/// How many frames [`quick_two_notes`] reads before a frame and after it,
/// for runs' edges of `edge` frames: the short readings of the steps
/// whose ramps reach the frame, and of those they are measured against.
fn quick_reach(edge: usize) -> (usize, usize) {
    let [_, longest] = quick_ramps(edge);
    let (side, best_within) = (edge, edge / 2);
    (
        longest - 1 + best_within + side,
        1 + best_within + longest + side - 1,
    )
}

/// Whether steady frame `fr` is a two-note window's in a run of quick
/// notes, which the note-change rule leaves in: its Ring (`ring`, dB, one
/// a frame) stands out from its neighbours' ([`QUICK_RING_DB`]), and a
/// short reading reads a step whose ramp reaches it, from the frame before
/// the ramp to the ramp's last. The rule reads each note over 128 ms
/// either side of a change, and in a run of notes of 80 to 120 ms that
/// spans two or three notes: a fit beside the change reads the next one
/// too and misses less, and the change is left in, spiking as a step does.
/// The short reading reads a window's frames (`edge`) either side, inside
/// one note each, and its step is none where one note's vibrato fits those
/// frames better (`rates`, [`vibrato_rates`]). Ring alone is no sign: a
/// vibrato swings it.
///
/// What it costs: of the frames whose window holds one note, 27 of 14,600
/// in 128 quick runs, whose steady frames spiking by more than 10 dB fall
/// from 1518 to 274; and 5 of 240,000 in 1080 phrases of steps under
/// vibratos of ±0.75 to ±1.5, where it finds no spike to cut (the same in
/// Live). What it misses, [`note_changes`] lists.
fn quick_two_notes(semitones: &[f64], ring: &[f64], fr: usize, edge: usize, rates: &[f64]) -> bool {
    let voiced_ring = |j: usize| -> Option<f64> {
        let (s, r) = (*semitones.get(j)?, *ring.get(j)?);
        (s.is_finite() && r.is_finite()).then_some(r)
    };
    let Some(here) = voiced_ring(fr) else {
        return false;
    };
    // The Ring's range over the voiced frames a window away on one side.
    let range = |frames: std::ops::RangeInclusive<usize>| {
        frames.filter_map(voiced_ring).fold(None, |range, v| {
            Some(range.map_or((v, v), |(lo, hi): (f64, f64)| (lo.min(v), hi.max(v))))
        })
    };
    let (near, far) = (edge.saturating_sub(1).max(1), edge.max(1));
    let before = if fr >= near {
        range(fr.saturating_sub(far)..=fr - near)
    } else {
        None
    };
    let (Some(before), Some(after)) = (before, range(fr + near..=fr + far)) else {
        return false;
    };
    let (lo, hi) = (before.0.min(after.0), before.1.max(after.1));
    if here - hi <= QUICK_RING_DB && lo - here <= QUICK_RING_DB {
        return false;
    }
    let ([_, longest], best_within) = (quick_ramps(edge), edge / 2);
    let fr = fr as isize;
    (fr - (longest as isize - 1)..=fr + 1).any(|k| {
        quick_step_at(semitones, k, edge, best_within, rates)
            .is_some_and(|ramp| k - 1 <= fr && fr < k + ramp as isize)
    })
}

/// Per frame of `pitch` (Hz, `None` where unvoiced; a value that is not a
/// finite positive Hz counts as unvoiced, as in [`SteadyStream`]) and its
/// Ring (`ring`, dB), whether it measures its note's timbre:
/// [`steady_frames_between`] the voiced frames and the [`note_changes`] of
/// their pitch, less the two-note windows of quick runs the changes leave
/// in ([`quick_two_notes`]).
pub fn steady_frames_of(
    pitch: &[Option<f64>],
    ring: &[f64],
    hop: i64,
    fft_size: i64,
    sample_rate: i64,
) -> Vec<bool> {
    let semitones = semitones_of(pitch);
    let voiced: Vec<bool> = semitones.iter().map(|s| s.is_finite()).collect();
    let steps = note_changes(pitch, hop, sample_rate);
    let edge = timbre_edge_frames(hop, fft_size);
    let rates = vibrato_rates(hop, sample_rate);
    let mut steady = steady_frames_between(&voiced, &steps, edge);
    for (fr, steady) in steady.iter_mut().enumerate() {
        if *steady && quick_two_notes(&semitones, ring, fr, edge, &rates) {
            *steady = false;
        }
    }
    steady
}

/// Per frame of [voiced], whether it measures its note's timbre: voiced,
/// with at least [edge] voiced frames before and after it in its run (the
/// take's ends counting as silence). A run of 2·[edge] frames or fewer has
/// none.
pub fn steady_frames(voiced: &[bool], edge: usize) -> Vec<bool> {
    steady_frames_between(voiced, &[], edge)
}

/// [`steady_frames`], with each run also cut before every frame [steps]
/// marks (the pitch stepping into it: [`note_changes`]), the frames on
/// either side of the cut its edges as at a silence.
pub fn steady_frames_between(voiced: &[bool], steps: &[bool], edge: usize) -> Vec<bool> {
    let n = voiced.len();
    let mut steady = vec![false; n];
    let step = |fr: usize| steps.get(fr) == Some(&true);
    let mut fr = 0;
    while fr < n {
        if !voiced[fr] {
            fr += 1;
            continue;
        }
        let start = fr;
        fr += 1;
        while fr < n && voiced[fr] && !step(fr) {
            fr += 1;
        }
        // The run is start..fr.
        let (from, to) = (start + edge, fr.saturating_sub(edge));
        if from < to {
            steady[from..to].fill(true);
        }
    }
    steady
}

/// The mean of [curve]'s finite values over the [steady] frames; NaN when
/// there are none.
pub fn steady_average(curve: &[f32], steady: &[bool]) -> f64 {
    let (mut sum, mut n) = (0.0f64, 0usize);
    for (&v, &s) in curve.iter().zip(steady) {
        let v = f64::from(v);
        if s && v.is_finite() {
            sum += v;
            n += 1;
        }
    }
    if n == 0 {
        f64::NAN
    } else {
        sum / n as f64
    }
}

/// One clip's metrics and its start relative to the lane's span start
/// (Dart's `({int offsetMs, VoiceMetrics metrics})`).
#[derive(Clone, Debug)]
pub struct VoiceMetricsPart {
    pub offset_ms: i64,
    pub metrics: Arc<VoiceMetrics>,
}

/// Merges several clips' [`VoiceMetrics`] into one lane-spanning analysis for a
/// multi-clip take. Each part carries [offset_ms] — the clip's start relative to
/// the LANE's span start (clip.start_ms − track.start_ms, so ≥ 0) — and its
/// frames are placed at that offset, so frame f of the result's window always
/// starts f·hop/sample_rate seconds after the lane start — its time_of_frame
/// is lane-relative exactly as each part's is clip-relative. Gaps between
/// clips become NaN frames (inactive), which every curve consumer already
/// treats as "no voice"; where clips overlap, the clip stacked
/// above wins (the lane's later one, see `audio_track::lane_stack_order`).
///
/// The result is framed as the first part that has frames. A part framed
/// otherwise (a file of another sample rate) is laid on that grid by time
/// ([`PartFrames`]): skipped, its clip read as unsung and the averages left it
/// out. Frameless parts are skipped. Returns `None` when nothing
/// survives or when two or more parts span past the merged-lane budget, and a
/// lone survivor starting at the lane origin unchanged (the very same [`Arc`]).
/// Each part's steady frames are placed as its curves are ([steady]), and
/// [ring_avg]/[tilt_avg]/[cpp_avg] are recomputed over them; the
/// input-quality gate keeps the worst clip's values.
/// Pure.
pub fn merge_voice_metrics(parts: &[VoiceMetricsPart]) -> Option<Arc<VoiceMetrics>> {
    debug_assert!(
        parts.iter().all(|p| p.offset_ms >= 0),
        "offsets are lane-relative and must be >= 0"
    );
    // Skip frameless parts: they carry nothing to place, and must not
    // stretch the output span with pure gap.
    let first = &parts.iter().find(|p| p.metrics.frames > 0)?.metrics;
    let kept: Vec<(PartFrames, &Arc<VoiceMetrics>)> = parts
        .iter()
        .filter_map(|p| {
            let m = &p.metrics;
            Some((PartFrames::of(p.offset_ms, m.as_ref(), first.as_ref())?, m))
        })
        .collect();
    // A lone part at the lane origin IS the whole lane's analysis — unchanged.
    if let [(at, lone)] = kept.as_slice() {
        if at.from == 0 {
            return Some(Arc::clone(lone));
        }
    }

    // Place parts as the lane stacks its clips, so a clip stacked above another
    // overwrites its frames where they overlap: what plays is what is shown.
    let order = crate::models::audio_track::lane_stack_order(kept.len());

    let mut total: i64 = 0;
    for (at, _) in &kept {
        if at.to > total {
            total = at.to;
        }
    }

    // Nine span-sized Float32 curves plus the active mask follow, so the same
    // limit the spectrogram merge of this lane honors has to be paid here
    // FIRST — this is the merge that allocates first, which is what let a
    // corrupt or hostile offset size an allocation the sibling merge would have
    // refused. Past it there is no merged view; the caller shows the aggregate
    // as unavailable.
    let framed = parts.iter().map(|p| (p.offset_ms, p.metrics.as_ref() as _));
    if !can_lay_out(total, first.as_ref()) || lane_is_too_long(framed) {
        return None;
    }
    let total = total as usize;

    // Pre-fill the curves with NaN (and leave `active` 0) so the frames no clip
    // covers read as gaps, exactly like unvoiced silence within a clip.
    let gap_filled = || vec![f32::NAN; total];
    let mut ring = gap_filled();
    let mut tilt = gap_filled();
    let mut cpp = gap_filled();
    let mut loudness = gap_filled();
    let mut f0 = gap_filled();
    let mut f1 = gap_filled();
    let mut f2 = gap_filled();
    let mut f3 = gap_filled();
    let mut h1h2 = gap_filled();
    let mut active = vec![0u8; total];
    // Each clip's steady frames, decided within its own file: a clip's last
    // frames read past the end of its file (its windows run into the zero
    // padding) wherever the lane goes on after it — the next clip abutting
    // it, or the clip under a punch-in resuming. Decided over the merged
    // voicing, a run going on across that seam counted them as steady: a
    // spike at each seam, in the averages and squashing the curves.
    let mut steady = vec![false; total];

    for i in order {
        let (at, p) = &kept[i];
        let frames = at.from..at.to;
        let source = |frame: i64| at.source(frame, p.as_ref(), first.as_ref());
        let place = |dst: &mut [f32], src: &[f32]| {
            for frame in frames.clone() {
                dst[frame as usize] = src[source(frame)];
            }
        };
        place(&mut ring, &p.ring);
        place(&mut tilt, &p.tilt);
        place(&mut cpp, &p.cpp);
        place(&mut loudness, &p.loudness);
        place(&mut f0, &p.f0);
        place(&mut f1, &p.f1);
        place(&mut f2, &p.f2);
        place(&mut f3, &p.f3);
        place(&mut h1h2, &p.h1h2);
        let part_steady = p.steady_frames();
        for frame in frames {
            active[frame as usize] = p.active[source(frame)];
            steady[frame as usize] = part_steady[source(frame)];
        }
    }

    // Aggregate the quality gate across clips so a multi-clip take still flags a
    // clipped / noisy take (otherwise the merged metrics keep the NaN/0 defaults
    // and the quality banner never fires). Be protective: the loudest peak, the
    // worst clipping, and the worst (lowest) SNR drive the warning.
    let mut peak = f64::NEG_INFINITY;
    let mut worst_clip = 0.0;
    let mut worst_snr = f64::INFINITY;
    for (_, p) in &kept {
        if p.peak_dbfs.is_finite() && p.peak_dbfs > peak {
            peak = p.peak_dbfs;
        }
        if p.clipped_fraction > worst_clip {
            worst_clip = p.clipped_fraction;
        }
        if p.snr_db.is_finite() && p.snr_db < worst_snr {
            worst_snr = p.snr_db;
        }
    }

    let mut merged = VoiceMetrics {
        frames: total,
        hop: first.hop,
        fft_size: first.fft_size,
        sample_rate: first.sample_rate,
        ring,
        tilt,
        cpp,
        loudness,
        f0,
        f1,
        f2,
        f3,
        h1h2,
        active,
        steady: Some(steady),
        h1h2_avg: f64::NAN,
        ring_avg: f64::NAN,
        tilt_avg: f64::NAN,
        cpp_avg: f64::NAN,
        peak_dbfs: if peak.is_finite() { peak } else { f64::NAN },
        clipped_fraction: worst_clip,
        snr_db: if worst_snr.is_finite() {
            worst_snr
        } else {
            f64::NAN
        },
    };
    // Recompute the timbre averages over the placed steady frames, each
    // clip's by the same rule as computeVoiceMetrics's single-clip averages,
    // so each clip's audio reads the same in a multi-clip aggregate as on
    // its own. Gap frames are never steady; around a clip stacked over
    // another, the lower clip's frames keep its own file's verdict, as its
    // audio went on under the upper one.
    (
        merged.ring_avg,
        merged.tilt_avg,
        merged.cpp_avg,
        merged.h1h2_avg,
    ) = merged.steady_averages();
    Some(Arc::new(merged))
}

const NOTE_NAMES: [&str; 12] = [
    "C", "C♯", "D", "D♯", "E", "F", "F♯", "G", "G♯", "A", "A♯", "B",
];

/// A note name with its octave, and the signed cents deviation from it.
#[derive(Clone, Debug, PartialEq)]
pub struct Note {
    pub name: String,
    pub cents: f64,
}

fn name_for_midi(m: i64) -> String {
    format!("{}{}", NOTE_NAMES[m.rem_euclid(12) as usize], m / 12 - 1)
}

/// The nearest equal-tempered note (name + octave) and signed cents deviation
/// for [hz] (A4=440), or `None` when [hz] isn't a valid pitch. e.g. 223 Hz →
/// (name: 'A3', cents: +24.x). (Dart throws on an infinite [hz]; `None` here.)
pub fn note_of(hz: f64) -> Option<Note> {
    if hz.is_nan() || hz <= 0.0 || hz.is_infinite() {
        return None;
    }
    let midi = 69.0 + 12.0 * ((hz / 440.0).ln() / LN_2);
    let m = round_to_i64(midi);
    Some(Note {
        name: name_for_midi(m),
        cents: (midi - m as f64) * 100.0,
    })
}

/// Formats a frequency as a note name + cents, e.g. 223 Hz → "A3 +24¢";
/// "—" for NaN/≤0.
pub fn note_label(hz: f64) -> String {
    let Some(n) = note_of(hz) else {
        return "—".to_string();
    };
    let c = round_to_i64(n.cents);
    format!("{} {}{}¢", n.name, if c >= 0 { '+' } else { '−' }, c.abs())
}

/// The note name + octave for an integer MIDI number, e.g. 57 → "A3".
pub fn note_name_for_midi(midi: i64) -> String {
    name_for_midi(midi)
}

/// The notes from [low] to [high] by name: "A3 – E5", and "A3" for one note.
pub fn note_span_for_midi(low: i64, high: i64) -> String {
    if low == high {
        name_for_midi(low)
    } else {
        format!("{} – {}", name_for_midi(low), name_for_midi(high))
    }
}

/// A whole-take voice summary derived from [`VoiceMetrics`]: the sung range and
/// comfortable tessitura, an estimated register break (passaggio), and the
/// dynamic span. MIDI fields are `None` when there isn't enough voiced audio.
#[derive(Clone, Debug)]
pub struct VoiceProfile {
    /// Sung range — 5th/95th percentile of voiced F0 (MIDI); `None` if no pitch.
    pub low_midi: Option<i64>,
    pub high_midi: Option<i64>,
    /// Comfortable tessitura — the central 50% (25th/75th percentile) of voiced
    /// F0 where the singer spends most time (MIDI).
    pub tess_lo_midi: Option<i64>,
    pub tess_hi_midi: Option<i64>,
    /// Estimated register break (MIDI), or `None` if not confidently detected.
    pub passaggio_midi: Option<i64>,
    /// How abrupt the break is (the H1−H2 jump in dB at the passaggio); 0 if none.
    pub passaggio_jump_db: f64,
    /// Dynamic span — soft (5th pct), loud (95th pct) and median loudness (dBFS)
    /// over audible frames; NaN when there are no audible frames.
    pub soft_db: f64,
    pub loud_db: f64,
    pub median_db: f64,
}

impl VoiceProfile {
    pub fn has_range(&self) -> bool {
        self.low_midi.is_some() && self.high_midi.is_some()
    }

    pub fn has_passaggio(&self) -> bool {
        self.passaggio_midi.is_some()
    }

    pub fn has_dynamics(&self) -> bool {
        !self.soft_db.is_nan() && !self.loud_db.is_nan()
    }

    pub fn dynamic_range_db(&self) -> f64 {
        if self.has_dynamics() {
            self.loud_db - self.soft_db
        } else {
            f64::NAN
        }
    }
}

/// Linear-interpolated [p]-quantile (0..1) of an already-sorted list.
fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let idx = clamp_f64(
        p * (sorted.len() - 1) as f64,
        0.0,
        sorted.len() as f64 - 1.0,
    );
    let lo = floor_to_i64(idx) as usize;
    let hi = ceil_to_i64(idx) as usize;
    if lo == hi {
        return sorted[lo];
    }
    sorted[lo] * (hi as f64 - idx) + sorted[hi] * (idx - lo as f64)
}

pub(super) fn hz_to_midi(hz: f64) -> f64 {
    69.0 + 12.0 * ((hz / 440.0).ln() / LN_2)
}

/// Dart's `List<double>.sort()` (by `compareTo`).
fn sort_doubles(v: &mut [f64]) {
    v.sort_by(|a, b| compare_f64(*a, *b));
}

/// The fewest voiced frames a take's range and registers are measured from.
const MEASURED_FRAMES: usize = 8;

/// The tuning knobs of [`analyze_voice_profile`], at Dart's defaults.
#[derive(Clone, Copy, Debug)]
pub struct VoiceProfileOptions {
    pub passaggio_min_frames_per_bin: usize,
    pub passaggio_min_span_semis: i64,
    pub passaggio_min_jump_db: f64,
    pub min_frames: usize,
}

impl Default for VoiceProfileOptions {
    fn default() -> Self {
        VoiceProfileOptions {
            passaggio_min_frames_per_bin: 8,
            passaggio_min_span_semis: 6,
            passaggio_min_jump_db: 3.0,
            min_frames: MEASURED_FRAMES,
        }
    }
}

/// Summarizes a take's [`VoiceMetrics`] into a [`VoiceProfile`]: range/tessitura
/// from voiced F0, a passaggio estimate from the largest upward H1−H2 step
/// between adjacent semitone bins, and dynamics from the audible loudness. A
/// vibrato counts as the note it swings round ([`CentreLine`]): frame by
/// frame, one note held with ±100 cents read as a range of two semitones.
/// Pure.
pub fn analyze_voice_profile(m: &VoiceMetrics, opts: VoiceProfileOptions) -> VoiceProfile {
    // Range + tessitura from voiced F0 (in continuous MIDI). Needs enough voiced
    // frames to be meaningful — a 1-frame take is not a "range".
    let sung = CentreLine::of(m, MAX_NOTE_GAP).midi;
    let mut pitches: Vec<f64> = sung.iter().copied().filter(|midi| !midi.is_nan()).collect();
    let (mut low_midi, mut high_midi, mut tess_lo, mut tess_hi) = (None, None, None, None);
    if pitches.len() >= opts.min_frames {
        sort_doubles(&mut pitches);
        low_midi = Some(round_to_i64(percentile(&pitches, 0.05)));
        high_midi = Some(round_to_i64(percentile(&pitches, 0.95)));
        tess_lo = Some(round_to_i64(percentile(&pitches, 0.25)));
        tess_hi = Some(round_to_i64(percentile(&pitches, 0.75)));
    }

    // Passaggio: median H1−H2 per semitone bin, then the largest upward jump
    // between adjacent (≤3-semitone-apart) sufficiently-populated bins. Bins are
    // confined to the reported [low_midi, high_midi] range so an outlier excursion
    // can't put the marker off the range bar.
    let mut bin_vals: BTreeMap<i64, Vec<f64>> = BTreeMap::new();
    if let (Some(lo), Some(hi)) = (low_midi, high_midi) {
        for (&midi, &h) in sung.iter().zip(&m.h1h2) {
            let h = f64::from(h);
            if midi.is_nan() || h.is_nan() {
                continue;
            }
            let mr = round_to_i64(midi);
            if mr < lo || mr > hi {
                continue;
            }
            bin_vals.entry(mr).or_default().push(h);
        }
    }
    let mut bins: BTreeMap<i64, f64> = BTreeMap::new();
    for (midi, vals) in bin_vals.iter_mut() {
        if vals.len() >= opts.passaggio_min_frames_per_bin {
            sort_doubles(vals);
            bins.insert(*midi, vals[vals.len() / 2]);
        }
    }
    let mut passaggio_midi = None;
    let mut passaggio_jump = 0.0;
    if bins.len() >= 2 {
        // BTreeMap keys are already in ascending order (Dart sorts them).
        let keys: Vec<i64> = bins.keys().copied().collect();
        let (first_key, last_key) = (keys[0], keys[keys.len() - 1]);
        if last_key - first_key >= opts.passaggio_min_span_semis {
            for i in 1..keys.len() {
                if keys[i] - keys[i - 1] > 3 {
                    continue; // skip across big gaps
                }
                // A "break" touching the very top/bottom of the sung range is usually a
                // sparse-bin / low-F0 artifact — but a genuine edge break (e.g. a high
                // belt flip) is real, so accept an edge boundary only when BOTH its bins
                // are well populated (≥ 2× the per-bin minimum), instead of excluding it
                // outright.
                if keys[i - 1] == first_key || keys[i] == last_key {
                    let lo_n = bin_vals.get(&keys[i - 1]).map_or(0, Vec::len);
                    let hi_n = bin_vals.get(&keys[i]).map_or(0, Vec::len);
                    if lo_n < opts.passaggio_min_frames_per_bin * 2
                        || hi_n < opts.passaggio_min_frames_per_bin * 2
                    {
                        continue;
                    }
                }
                let jump = bins[&keys[i]] - bins[&keys[i - 1]];
                if jump > passaggio_jump {
                    passaggio_jump = jump;
                    passaggio_midi = Some(keys[i]);
                }
            }
            if passaggio_jump < opts.passaggio_min_jump_db {
                passaggio_midi = None;
                passaggio_jump = 0.0;
            }
        }
    }

    // Dynamics from audible loudness.
    let mut louds = Vec::new();
    for i in 0..m.frames {
        if m.active[i] == 1 {
            let v = f64::from(m.loudness[i]);
            if v.is_finite() {
                louds.push(v);
            }
        }
    }
    let (mut soft_db, mut loud_db, mut med_db) = (f64::NAN, f64::NAN, f64::NAN);
    if louds.len() >= opts.min_frames {
        sort_doubles(&mut louds);
        soft_db = percentile(&louds, 0.05);
        loud_db = percentile(&louds, 0.95);
        med_db = percentile(&louds, 0.5);
    }

    VoiceProfile {
        low_midi,
        high_midi,
        tess_lo_midi: tess_lo,
        tess_hi_midi: tess_hi,
        passaggio_midi,
        passaggio_jump_db: passaggio_jump,
        soft_db,
        loud_db,
        median_db: med_db,
    }
}

/// Long-term average spectrum: the per-bin average power (in dB) over a take's
/// voiced frames — the take's overall spectral signature (brightness + the
/// singer's-formant cluster), independent of the moment-to-moment notes/vowels.
#[derive(Clone, Debug)]
pub struct Ltas {
    /// Average magnitude per bin in dB (same 20·log10 convention as the
    /// spectrogram); bin b ≈ b·[bin_hz] Hz.
    pub db: Vec<f32>,
    pub bin_hz: f64,
    pub max_hz: f64,
    pub max_db: f64,
    /// Alpha ratio: 10·log10(energy>1 kHz / energy<1 kHz). Higher = brighter.
    pub alpha_ratio: f64,
    /// Singer's-formant prominence: peak LTAS level in 2.6–3.8 kHz minus the peak
    /// below 2 kHz (dB). Higher = a stronger carrying "ring" cluster.
    pub singers_formant_db: f64,
    /// Number of frames averaged (voiced where possible).
    pub frame_count: usize,
}

impl Ltas {
    /// Whether it is of any sound: a silence's was drawn as one block, and
    /// its two measures, of nothing over nothing, read 0 dB.
    pub fn has_data(&self) -> bool {
        self.frame_count > 0 && !is_silent(&self.db)
    }
}

/// Averages a take's [`Spectrogram`] over its voiced frames (gated by
/// [m].active, falling back to all frames if too few are voiced) into an [`Ltas`].
/// The two are of one take, but a long one's spectrogram keeps only every
/// second, third… of the metrics' frames
/// ([`column_stride`](super::spectrogram::column_stride)): a column is gated by
/// the frame it was kept of.
/// Averaging is done in linear power (10^(dB/10)) then converted back to dB.
pub fn compute_ltas(s: &Spectrogram, m: Option<&VoiceMetrics>) -> Ltas {
    let bins = s.bins;
    let metrics_frame = |column: usize, m: &VoiceMetrics| {
        if s.hop == m.hop || m.hop <= 0 {
            column
        } else {
            (column as i64 * s.hop / m.hop) as usize
        }
    };
    let frames = match m {
        None => s.frames,
        Some(m) => (0..s.frames)
            .rev()
            .find(|&column| metrics_frame(column, m) < m.frames)
            .map_or(0, |last| last + 1),
    };
    let mut pow_sum = vec![0.0f64; bins];

    let mut accumulate = |include: &dyn Fn(usize) -> bool| {
        pow_sum.iter_mut().for_each(|p| *p = 0.0);
        let mut n = 0;
        for fr in 0..frames {
            if !include(fr) {
                continue;
            }
            let base = fr * bins;
            for (b, sum) in pow_sum.iter_mut().enumerate() {
                // db = 20·log10(mag) ⇒ mag² = 10^(db/10) = power.
                *sum += pow_f64(10.0, f64::from(s.db[base + b]) / 10.0);
            }
            n += 1;
        }
        n
    };

    let mut n = match m {
        None => 0,
        Some(m) => accumulate(&|column| m.active[metrics_frame(column, m)] == 1),
    };
    if n < 8 {
        n = accumulate(&|_| true);
    }

    finalize_ltas(&pow_sum, n, bins, s.bin_hz(), s.max_hz)
}

/// Converts an accumulated per-bin power sum ([pow_sum] over [n] frames) into an
/// [`Ltas`] (per-bin dB, alpha ratio, singer's-formant prominence). Shared by the
/// take ([`compute_ltas`]) and the live running accumulator.
pub fn finalize_ltas(pow_sum: &[f64], n: usize, bins: usize, bin_hz: f64, max_hz: f64) -> Ltas {
    let mut db = vec![0.0f32; bins];
    let mut max_db = 0.0;
    if n > 0 {
        max_db = -1e9;
        for b in 0..bins {
            db[b] = (10.0 * ((pow_sum[b] / n as f64 + 1e-12).ln() / LN_10)) as f32;
            if f64::from(db[b]) > max_db {
                max_db = f64::from(db[b]);
            }
        }
    }

    // Dart throws (an inverted clamp range) for a zero-bin spectrum; here every
    // band below is simply empty.
    let bin_of = |hz: f64| clamp_i64(round_to_i64(hz / bin_hz), 0, bins as i64 - 1);
    let band_pow = |lo: i64, hi: i64| {
        let mut e = 0.0;
        let mut b = lo;
        while b < hi && b < bins as i64 {
            e += pow_sum[b as usize];
            b += 1;
        }
        if n > 0 {
            e / n as f64
        } else {
            0.0
        }
    };

    let e_low = band_pow(bin_of(50.0), bin_of(1000.0));
    let e_high = band_pow(bin_of(1000.0), bin_of(min_f64(5000.0, max_hz)));
    let alpha = 10.0 * (((e_high + 1e-12) / (e_low + 1e-12)).ln() / LN_10);

    let peak_db = |lo: i64, hi: i64| {
        let mut p = -1e9;
        let mut b = lo;
        while b < hi && b < bins as i64 {
            if f64::from(db[b as usize]) > p {
                p = f64::from(db[b as usize]);
            }
            b += 1;
        }
        p
    };

    let sf_hi = peak_db(bin_of(2600.0), bin_of(3800.0));
    // From 50 Hz, as the alpha ratio's low band: from bin 0, a DC offset (a
    // cheap interface's, a mic's bias) was read as the voice's low peak, and the
    // singer's formant came out several dB low.
    let sf_lo = peak_db(bin_of(50.0), bin_of(2000.0));
    let sf = if sf_hi <= -1e8 || sf_lo <= -1e8 {
        0.0
    } else {
        sf_hi - sf_lo
    };

    Ltas {
        db,
        bin_hz,
        max_hz,
        max_db,
        alpha_ratio: alpha,
        singers_formant_db: sf,
        frame_count: n,
    }
}

/// Vibrato measured on one sustained note: the pitch oscillation's rate, extent
/// and regularity. [present] is false for short or straight notes.
#[derive(Clone, Debug)]
pub struct Vibrato {
    pub present: bool,
    /// Oscillation rate (Hz); ~5–7 is healthy.
    pub rate_hz: f64,
    /// Half the peak-to-peak pitch swing (± cents).
    pub extent_cents: f64,
    /// 0..1 — how regular the oscillation is (normalized autocorrelation peak).
    pub regularity: f64,
    /// Cycle-to-cycle rate jitter: the coefficient of variation of successive
    /// vibrato-cycle periods (0 = perfectly even rate; ~0.05 is a steady trained
    /// vibrato, > ~0.15 reads as uneven/wobbly). NaN when no vibrato is present.
    pub jitter: f64,
    /// Delay from the note start to vibrato onset (ms), or NaN.
    pub onset_ms: f64,
    /// Per-(voiced)-frame pitch deviation from the note median (cents) — the
    /// vibrato waveform, for drawing.
    pub deviation_cents: Vec<f32>,
}

impl Vibrato {
    /// Whether there was a note held long enough to judge.
    pub fn measured(&self) -> bool {
        !self.deviation_cents.is_empty()
    }
}

fn no_vibrato() -> Vibrato {
    Vibrato {
        present: false,
        rate_hz: f64::NAN,
        extent_cents: 0.0,
        regularity: 0.0,
        jitter: f64::NAN,
        onset_ms: f64::NAN,
        deviation_cents: Vec::new(),
    }
}

/// Cycle-to-cycle rate jitter of the detrended vibrato oscillation [osc]: the
/// coefficient of variation (std/mean) of the periods between successive
/// rising zero-crossings. NaN when fewer than ~3 cycles are present.
fn vibrato_jitter(osc: &[f64]) -> f64 {
    let mut crossings = Vec::new();
    for i in 1..osc.len() {
        if osc[i - 1] < 0.0 && osc[i] >= 0.0 {
            crossings.push(i);
        }
    }
    if crossings.len() < 4 {
        return f64::NAN; // need ≥3 full periods
    }
    let mut sum = 0.0;
    let mut periods = Vec::new();
    for i in 1..crossings.len() {
        let p = (crossings[i] - crossings[i - 1]) as f64;
        periods.push(p);
        sum += p;
    }
    let mean = sum / periods.len() as f64;
    if mean <= 0.0 {
        return f64::NAN;
    }
    let mut v = 0.0;
    for p in &periods {
        v += (p - mean) * (p - mean);
    }
    (v / periods.len() as f64).sqrt() / mean
}

/// Removes a best-fit linear trend from [y] into [out] — so a scoop/slide into
/// or out of a sustained note (and slow drift) doesn't contaminate the vibrato.
fn linear_detrend(y: &[f64], out: &mut [f64]) {
    let n = y.len();
    if n < 2 {
        out.iter_mut().take(n).for_each(|o| *o = 0.0);
        return;
    }
    let (mut sx, mut sy, mut sxx, mut sxy) = (0.0, 0.0, 0.0, 0.0);
    for (i, yi) in y.iter().enumerate() {
        let x = i as f64;
        sx += x;
        sy += yi;
        sxx += x * x;
        sxy += x * yi;
    }
    let nf = n as f64;
    let d = nf * sxx - sx * sx;
    let b = if d.abs() < 1e-12 {
        0.0
    } else {
        (nf * sxy - sx * sy) / d
    };
    let a = (sy - b * sx) / nf;
    for i in 0..n {
        out[i] = y[i] - (a + b * i as f64);
    }
}

/// The vibrato detector's knobs, at Dart's defaults.
#[derive(Clone, Copy, Debug)]
pub struct VibratoOptions {
    pub min_rate_hz: f64,
    pub max_rate_hz: f64,
    pub min_extent_cents: f64,
    pub min_regularity: f64,
}

impl Default for VibratoOptions {
    fn default() -> Self {
        VibratoOptions {
            min_rate_hz: 3.5,
            max_rate_hz: 9.0,
            min_extent_cents: 20.0,
            min_regularity: 0.55,
        }
    }
}

/// Vibrato of the note spanning frames [start_frame]..[end_frame] (inclusive).
pub fn analyze_vibrato(
    m: &VoiceMetrics,
    start_frame: i64,
    end_frame: i64,
    opts: VibratoOptions,
) -> Vibrato {
    let lo = start_frame.max(0);
    let frames = m.frames as i64;
    let hi = if end_frame >= frames {
        frames - 1
    } else {
        end_frame
    };
    if hi < lo {
        return no_vibrato();
    }
    vibrato_of(
        |i| f64::from(m.f0[i]),
        lo as usize,
        hi as usize,
        m.sample_rate as f64 / m.hop as f64,
        opts,
    )
}

/// Dart's default `windowSec` of [`analyze_vibrato_live`].
pub const LIVE_VIBRATO_WINDOW_SEC: f64 = 1.6;

/// Live vibrato over the trailing [window_sec] (Dart's default:
/// [`LIVE_VIBRATO_WINDOW_SEC`]) of a rolling per-frame F0 history.
pub fn analyze_vibrato_live(
    f0_history: &[f64],
    frame_rate: f64,
    window_sec: f64,
    opts: VibratoOptions,
) -> Vibrato {
    let n = f0_history.len() as i64;
    if n == 0 {
        return no_vibrato();
    }
    let w = round_to_i64(frame_rate * window_sec);
    let lo = if n - w < 0 { 0 } else { n - w };
    vibrato_of(
        |i| f0_history[i],
        lo as usize,
        (n - 1) as usize,
        frame_rate,
        opts,
    )
}

/// Core: vibrato of the per-frame F0 in [f0] over [lo]..[hi] (NaN = unvoiced;
/// uniform frame spacing). Builds the cents deviation on the full grid
/// (interpolating short unvoiced gaps so the time axis is uniform), removes a
/// linear trend (scoop/drift), then finds the dominant oscillation in the
/// [min_rate_hz]..[max_rate_hz] band by normalized autocorrelation (parabolic-
/// interpolated, with a subharmonic guard). Needs ≥ 1 s, ≥ 70 % voiced. Pure.
fn vibrato_of(
    f0: impl Fn(usize) -> f64,
    lo: usize,
    hi: usize,
    frame_rate: f64,
    opts: VibratoOptions,
) -> Vibrato {
    let span = hi - lo + 1;
    if (span as i64) < round_to_i64(frame_rate * 1.0) {
        return no_vibrato(); // need ≥ ~1 s
    }

    // Cents deviation (NaN on unvoiced) relative to the voiced median.
    let mut voiced = Vec::new();
    let mut dev = vec![f64::NAN; span];
    for i in 0..span {
        let hz = f0(lo + i);
        if !hz.is_nan() && hz > 0.0 {
            voiced.push(hz);
        }
    }
    if (voiced.len() as i64) < round_to_i64(span as f64 * 0.7) {
        return no_vibrato(); // too gappy
    }
    let mut sorted = voiced.clone();
    sort_doubles(&mut sorted);
    let med = sorted[sorted.len() / 2];
    for (i, d) in dev.iter_mut().enumerate() {
        let hz = f0(lo + i);
        if !hz.is_nan() && hz > 0.0 {
            *d = 1200.0 * ((hz / med).ln() / LN_2);
        }
    }

    // Interpolate unvoiced gaps so the series is uniform; edges hold the nearest.
    let mut first_v = 0usize;
    while first_v < span && dev[first_v].is_nan() {
        first_v += 1;
    }
    let mut last_v = span as i64 - 1;
    while last_v >= 0 && dev[last_v as usize].is_nan() {
        last_v -= 1;
    }
    if first_v as i64 > last_v {
        return no_vibrato();
    }
    let last_v = last_v as usize;
    for i in 0..first_v {
        dev[i] = dev[first_v];
    }
    for i in last_v + 1..span {
        dev[i] = dev[last_v];
    }
    let mut g = first_v;
    while g <= last_v {
        if !dev[g].is_nan() {
            g += 1;
            continue;
        }
        let mut j = g;
        while j <= last_v && dev[j].is_nan() {
            j += 1;
        }
        let (a, b) = (dev[g - 1], dev[j]);
        // dev[k] = a + (b - a) * (k - g + 1) / (j - g + 1), for k in g..j.
        for (rel, d) in dev[g..j].iter_mut().enumerate() {
            *d = a + (b - a) * (rel + 1) as f64 / (j - g + 1) as f64;
        }
        g = j;
    }

    // Detrend (remove scoop/slide) → the oscillatory signal.
    let mut osc = vec![0.0; span];
    linear_detrend(&dev, &mut osc);

    // (Dart throws on the inverted range when span < 2; the bound below
    // returns no vibrato for it either way.)
    let lag_min = clamp_i64(
        floor_to_i64(frame_rate / opts.max_rate_hz),
        1,
        span as i64 - 1,
    );
    let hi_bound = span as i64 / 2;
    if hi_bound < lag_min + 1 {
        return no_vibrato();
    }
    let lag_max = clamp_i64(
        ceil_to_i64(frame_rate / opts.min_rate_hz),
        lag_min + 1,
        hi_bound,
    );
    let (lag_min, lag_max) = (lag_min as usize, lag_max as usize);

    let mut norm = vec![0.0; lag_max + 1];
    let mut best_lag = lag_min;
    let mut best_norm = -1e30;
    for lag in lag_min..=lag_max {
        let (mut r, mut e1, mut e2) = (0.0, 0.0, 0.0);
        let mut t = 0;
        while t + lag < span {
            r += osc[t] * osc[t + lag];
            e1 += osc[t] * osc[t];
            e2 += osc[t + lag] * osc[t + lag];
            t += 1;
        }
        norm[lag] = if e1 > 0.0 && e2 > 0.0 {
            r / (e1 * e2).sqrt()
        } else {
            0.0
        };
        if norm[lag] > best_norm {
            best_norm = norm[lag];
            best_lag = lag;
        }
    }
    if best_norm <= 0.0 {
        // Held, and nothing in it comes round again: a straight tone, which
        // is measured all the same.
        return Vibrato {
            deviation_cents: osc.iter().map(|v| *v as f32).collect(),
            ..no_vibrato()
        };
    }

    // Subharmonic guard: prefer the shortest lag that is nearly as strong (the
    // true period rather than an integer multiple of it).
    if let Some(lag) = (lag_min..best_lag).find(|&lag| norm[lag] >= best_norm * 0.92) {
        best_lag = lag;
    }
    // Parabolic interpolation for sub-lag rate precision.
    let mut lag_f = best_lag as f64;
    if best_lag > lag_min && best_lag < lag_max {
        let (y0, y1, y2) = (norm[best_lag - 1], norm[best_lag], norm[best_lag + 1]);
        let den = y0 - 2.0 * y1 + y2;
        if den.abs() > 1e-12 {
            lag_f = best_lag as f64 + 0.5 * (y0 - y2) / den;
        }
    }

    // Regularity is the strength of the STRONGEST periodicity peak; the subharmonic
    // guard above only re-points [best_lag] for the rate, so a true vibrato can't be
    // dropped by the (≥0.92) guard lowering the reported self-similarity.
    let regularity = clamp_f64(best_norm, 0.0, 1.0);
    let raw_rate = frame_rate / lag_f;
    let mut sq = 0.0;
    for v in &osc {
        sq += v * v;
    }
    let extent = (sq / span as f64).sqrt() * SQRT_2;

    // A small tolerance keeps a true vibrato sitting on a band edge from being
    // dropped by lag quantization; the displayed rate is clamped into the band.
    let in_band = raw_rate >= opts.min_rate_hz - 0.6 && raw_rate <= opts.max_rate_hz + 0.6;
    let present = regularity >= opts.min_regularity && extent >= opts.min_extent_cents && in_band;
    let rate_hz = clamp_f64(raw_rate, opts.min_rate_hz, opts.max_rate_hz);

    let mut onset_ms = f64::NAN;
    if present {
        let mut t = 0;
        while t + best_lag < span {
            let mut a = 0.0;
            for k in 0..best_lag {
                let av = osc[t + k].abs();
                if av > a {
                    a = av;
                }
            }
            if a >= extent * 0.5 {
                onset_ms = t as f64 / frame_rate * 1000.0;
                break;
            }
            t += 1;
        }
    }

    Vibrato {
        present,
        rate_hz,
        extent_cents: extent,
        regularity,
        jitter: if present {
            vibrato_jitter(&osc)
        } else {
            f64::NAN
        },
        onset_ms,
        deviation_cents: osc.iter().map(|v| *v as f32).collect(),
    }
}

/// The register a frame's score counts as. A take's shares, the live ones,
/// and every name and colour a register gets go by this one split, so that
/// a curve, its legend and the numbers beside it agree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Register {
    Chest,
    Mix,
    Head,
}

impl Register {
    /// The score from which a frame is mix, and no longer chest.
    pub const MIX_FROM: f64 = 0.4;
    /// The score from which a frame is head, and no longer mix.
    pub const HEAD_FROM: f64 = 0.6;

    /// The three, from chest to head.
    pub const ALL: [Register; 3] = [Register::Chest, Register::Mix, Register::Head];

    /// The register of a [`register_score`].
    pub fn of(score: f64) -> Register {
        if score < Register::MIX_FROM {
            Register::Chest
        } else if score < Register::HEAD_FROM {
            Register::Mix
        } else {
            Register::Head
        }
    }
}

/// A per-frame vocal-register estimate from H1−H2: 0 = chest, 1 = head/falsetto
/// (NaN where unvoiced), plus the chest/mix/head time fractions. An *indicator*,
/// not a verdict — H1−H2 is individual and also moves with vowel/dynamics.
#[derive(Clone, Debug)]
pub struct RegisterMap {
    /// Per-frame register score in [0,1] (0 = chest, 1 = head); NaN unvoiced.
    pub score: Vec<f32>,
    pub chest_pct: f64,
    pub mix_pct: f64,
    pub head_pct: f64,
    pub voiced_frames: usize,
}

impl RegisterMap {
    /// Whether there is enough of a voice to share out: as much as for its
    /// range, or a cough read "No pitch detected" over "head 100".
    pub fn has_data(&self) -> bool {
        self.voiced_frames >= MEASURED_FRAMES
    }
}

/// The register mapping's centre and scale (dB), at Dart's defaults
/// (3.5 / 4.0).
#[derive(Clone, Copy, Debug)]
pub struct RegisterOptions {
    pub center_db: f64,
    pub scale_db: f64,
}

impl Default for RegisterOptions {
    fn default() -> Self {
        RegisterOptions {
            center_db: 3.5,
            scale_db: 4.0,
        }
    }
}

/// Maps an H1−H2 value (dB) to a register score in [0,1] (0 = chest, 1 = head)
/// via a soft absolute sigmoid centered near the chest↔head boundary.
pub fn register_score(h1h2: f64, opts: RegisterOptions) -> f64 {
    clamp_f64(
        1.0 / (1.0 + (-(h1h2 - opts.center_db) / opts.scale_db).exp()),
        0.0,
        1.0,
    )
}

/// Per-frame register from H1−H2 via [`register_score`] (absolute mapping, so a
/// take sung entirely in one register isn't artificially split). Pure.
pub fn analyze_register(m: &VoiceMetrics, opts: RegisterOptions) -> RegisterMap {
    let n = m.frames;
    let mut score = vec![f32::NAN; n];
    let (mut chest, mut mix, mut head) = (0usize, 0usize, 0usize);
    for (i, slot) in score.iter_mut().enumerate() {
        let h = f64::from(m.h1h2[i]);
        if !(h.is_finite() && f64::from(m.f0[i]) > 0.0) {
            continue;
        }
        let s = register_score(h, opts);
        *slot = s as f32;
        match Register::of(s) {
            Register::Chest => chest += 1,
            Register::Mix => mix += 1,
            Register::Head => head += 1,
        }
    }
    let v = chest + mix + head;
    let inv = if v == 0 { 0.0 } else { 100.0 / v as f64 };
    RegisterMap {
        score,
        chest_pct: chest as f64 * inv,
        mix_pct: mix as f64 * inv,
        head_pct: head as f64 * inv,
        voiced_frames: v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The two and three frames the quick runs' cut was measured with, at the
    // framing the app analyses at, and a ramp at any other.
    #[test]
    fn the_short_readings_ramps_are_the_trackers_smear_at_the_apps_framing() {
        assert_eq!(quick_ramps(timbre_edge_frames(512, 2048)), [2, 3]);
        for edge in 1..=16 {
            let [short, long] = quick_ramps(edge);
            assert!(1 <= short && short <= long && long <= edge, "{edge}");
        }
    }

    // A take's fits are shared out over the cores to spare in runs of
    // frames, and on a machine with none all are made on one thread: the
    // same fits either way, at the runs' joins too. Two helpers are lent
    // here on any machine (`spare_cores`' own tests hold that each lent one
    // takes its runs).
    #[test]
    fn a_long_takes_fits_shared_out_are_the_fits_made_one_by_one() {
        let fit = NoteFit::new(512, 48000);
        // Notes of 37 frames, a step up or down apart, under a vibrato, with
        // a silence every eighth.
        let semitones: Vec<f64> = (0..2 * READINGS_PER_THREAD_LEAST + 100)
            .map(|fr| {
                let note = fr / 37;
                if note % 8 == 7 {
                    return f64::NAN;
                }
                let level = [0.0, 2.0, -1.0, 4.0, 3.0][note % 5];
                level + 0.4 * (0.37 * fr as f64).sin()
            })
            .collect();
        let shared = readings_of(&fit, &semitones, &SpareCores::new(2));
        let mut scratch = Scratch::default();
        let one_by_one: Vec<Reading> = (0..semitones.len())
            .map(|k| fit.reading(&semitones, k, &mut scratch))
            .collect();
        assert!(one_by_one.iter().any(|r| r.miss.is_finite()));
        assert_eq!(shared, one_by_one);
        assert_eq!(
            readings_of(&fit, &semitones, &SpareCores::new(0)),
            one_by_one
        );
    }
}
