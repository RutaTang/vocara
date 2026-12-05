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

use super::spectrogram::{merge_frame_of, merged_span_is_legal, AnalysisFraming, Spectrogram};
use crate::util::dart_num::{
    ceil_to_i64, clamp_f64, clamp_i64, compare_f64, floor_to_i64, min_f64, pow_f64, round_to_i64,
};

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
    /// where the frames come from several files (a multi-clip lane's
    /// [`merge_voice_metrics`]): each clip's own, decided within its own
    /// file. `None` for one file's frames, decided from their voicing.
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
    /// the noise floor (10th-percentile frame loudness). NaN when undetermined
    /// (the Dart default).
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
    /// one-byte [active] mask and the one-byte [steady] mask a multi-clip
    /// lane's carries. Everything that budgets metrics by size measures with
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
    /// ([`steady_frames_between`] the voiced frames and the note changes
    /// inside their runs, [`note_changes`], or the [steady] mask a merge
    /// placed): what the timbre curves draw, the readouts read and
    /// [ring_avg]/[tilt_avg]/[cpp_avg] average.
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
        let voiced: Vec<bool> = pitch.iter().map(Option::is_some).collect();
        let steps = note_changes(&pitch, self.hop, self.sample_rate);
        steady_frames_between(&voiced, &steps, timbre_edge_frames(self.hop, self.fft_size))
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
/// range, squashing both notes flat. Between straight tones this is the
/// threshold itself, whatever the pitch: a move of 0.99 semitone is no change,
/// one of a semitone is (the Hz are `f32`, so the semitones carry a rounding
/// of about a millionth, which the rule allows 0.0001 for). Sung with a
/// vibrato, the level read over less than its cycle strays from the note's
/// middle, so the threshold comes down with the vibrato's extent, by half of
/// it, to [`NOTE_LEVEL_SEMITONES`]; a glide's notes are quiet, so for a glide
/// it stays a semitone.
pub const NOTE_CHANGE_SEMITONES: f64 = 1.0;

/// The least a note's level moves at a change sung with a vibrato as wide as
/// the change or wider (see [`NOTE_CHANGE_SEMITONES`]).
pub const NOTE_LEVEL_SEMITONES: f64 = 0.5;

/// How far the top and the bottom of the pitch's range each move, the same
/// way, across a note change. A range that only grows or shrinks moves them
/// apart: a vibrato widening as a note goes on, a straight tone breaking into
/// one, or a stray octave from the pitch tracker.
pub const NOTE_RANGE_SEMITONES: f64 = 0.4;

/// How long each note holds on either side of a note change, for it to be
/// one: a note, and its level, need that long. Shorter is a figure, cut
/// nowhere: a tracker's octave slip, a neighbour note, a turn, a quick scoop
/// out of one note and back. A slip or a neighbour note as long is two
/// changes, cut at both ends. Notes of 150 ms (a scale at four notes a
/// second) hold long enough.
pub const NOTE_HOLD_MS: f64 = 128.0;

/// How far each note's pitch is read on either side of a note change, for
/// its level (the middle of its range) and its vibrato's extent: about one
/// vibrato cycle (4.8 times a second), so that the highest and the lowest
/// pitch are a peak and a trough. A reading stops sooner at a silence or at
/// another note's jump ([`NOTE_JUMP_MS`]), so that it holds one note.
pub const NOTE_LEVEL_MS: f64 = 210.0;

/// How much the pitch jumps at a note change, in semitones, net of the slope
/// it moves at around the jump: the jump less the pitch's moves on the frames
/// just before and just after it, scaled to the jump's length. A vibrato or a
/// slide moves smoothly, so their slope on either side matches their move
/// across, and a vibrato as wide and as fast as a semitone and a half either
/// way, 8 times a second, nets less than this; a step between notes moves at
/// once, and nets its size under any vibrato. The jump also moves more on its
/// steepest frame than the pitch does on either frame beside it.
pub const NOTE_JUMP_SEMITONES: f64 = 0.5;

/// How long a jump may take: 25 ms, two frames at 48 kHz. A step sung
/// legato is a frame or two in the pitch track.
pub const NOTE_JUMP_MS: f64 = 25.0;

/// How long a jump may take when the pitch tracker smears a step: 45 ms.
/// Over that long a fast vibrato's own curve strays from its slope by as
/// much as its extent, so a jump longer than [`NOTE_JUMP_MS`] must net
/// [`NOTE_JUMP_SEMITONES`] and the vibrato's extent either way; and it does
/// not stop the readings of the notes around it.
pub const NOTE_SMEAR_MS: f64 = 45.0;

/// How long a glide between two quiet notes may take ([`NOTE_QUIET_MS`]):
/// C5 to A4 glided over seven or more frames, under half a semitone each, so
/// a rule between neighbouring frames left it in and the curves spiked
/// there. A slower glide (a portamento of a few semitones a second) smears
/// less, and is left in.
pub const NOTE_GLIDE_MS: f64 = 150.0;

/// How long each note around a glide ([`NOTE_GLIDE_MS`]) holds quiet: its
/// pitch within [`NOTE_QUIET_SEMITONES`] over 180 ms. A slide under a light
/// vibrato climbs in terraces, flat while the vibrato falls against it and
/// steep while it rises with it: a slide of three semitones over 600 ms,
/// under a vibrato of up to a third of a semitone either way 4.5 times a
/// second, holds quiet for 170 ms at most.
pub const NOTE_QUIET_MS: f64 = 180.0;

/// How far the pitch of a quiet note ranges ([`NOTE_QUIET_MS`]), in
/// semitones.
pub const NOTE_QUIET_SEMITONES: f64 = 0.3;

/// The longest frame (`hop` samples) that samples a vibrato finely enough
/// to tell its swing from a jump: 12 ms, the hop at 44.1 kHz and over. On
/// longer frames (a take at 32 kHz or under) a vibrato's swing is a frame or
/// two, as a step is, and a slide's terraces are jumps; there only glides
/// between quiet notes are changes, so a note change sung with a vibrato is
/// not cut.
pub const NOTE_VIBRATO_FRAME_MS: f64 = 12.0;

/// The least a span of frames moves to be a jump or a glide, in semitones.
const NOTE_MOVE_SEMITONES: f64 = 0.3;

/// How close to its steepest a frame of a jump moves to be where it steps.
const STEEPEST_TIE_SEMITONES: f64 = 0.02;

/// What [`NOTE_CHANGE_SEMITONES`] and [`NOTE_QUIET_SEMITONES`] allow for the
/// `f32` rounding of the Hz they are read from.
const ROUNDING_SEMITONES: f64 = 1e-4;

/// `ms` in frames of `hop` samples at `sample_rate`, at least one.
fn frames_in(ms: f64, hop: i64, sample_rate: i64) -> usize {
    if hop <= 0 || sample_rate <= 0 {
        return 1;
    }
    ((ms / 1000.0 * sample_rate as f64 / hop as f64).round() as usize).max(1)
}

/// The note-change rule's spans in frames of a framing ([`note_changes`]).
#[derive(Clone, Copy, Debug)]
struct NoteSpans {
    /// [`NOTE_JUMP_MS`]; none on frames longer than [`NOTE_VIBRATO_FRAME_MS`].
    jump: usize,
    /// [`NOTE_SMEAR_MS`], at least `jump`; none where `jump` is none.
    smear: usize,
    /// [`NOTE_GLIDE_MS`].
    glide: usize,
    /// [`NOTE_QUIET_MS`] between a hold's first frame and its last.
    quiet: usize,
    /// [`NOTE_HOLD_MS`].
    hold: usize,
    /// [`NOTE_LEVEL_MS`], at least `hold`.
    level: usize,
}

impl NoteSpans {
    fn new(hop: i64, sample_rate: i64) -> Self {
        let fine = hop > 0
            && sample_rate > 0
            && hop as f64 * 1000.0 / sample_rate as f64 <= NOTE_VIBRATO_FRAME_MS;
        let jump = if fine {
            frames_in(NOTE_JUMP_MS, hop, sample_rate)
        } else {
            0
        };
        let smear = if fine {
            frames_in(NOTE_SMEAR_MS, hop, sample_rate).max(jump)
        } else {
            0
        };
        let hold = frames_in(NOTE_HOLD_MS, hop, sample_rate);
        Self {
            jump,
            smear,
            glide: frames_in(NOTE_GLIDE_MS, hop, sample_rate),
            quiet: frames_in(NOTE_QUIET_MS, hop, sample_rate) + 1,
            hold,
            level: frames_in(NOTE_LEVEL_MS, hop, sample_rate).max(hold),
        }
    }

    /// How many frames to either side whether a frame is a note change
    /// reads: a jump's span, its notes' readings and the frames that tell
    /// whether a jump stops them; or a glide's span and its holds.
    fn reach(&self) -> usize {
        (self.smear + self.level + self.jump).max(self.glide + self.quiet)
    }
}

/// How many frames to either side a frame's steadiness reads
/// ([`steady_frames_between`] its run's edges and [`note_changes`]): 36,
/// 384 ms, at the defaults, how far the live monitor's averages run behind
/// the voice ([`SteadyStream`]).
pub fn steady_reach(hop: i64, fft_size: i64, sample_rate: i64) -> usize {
    timbre_edge_frames(hop, fft_size) + NoteSpans::new(hop, sample_rate).reach()
}

/// How a span of frames moves from one note to another ([`note_changes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MoveKind {
    /// Within [`NOTE_JUMP_MS`].
    Jump,
    /// Longer, within [`NOTE_SMEAR_MS`].
    Smear,
    /// Between quiet holds, within [`NOTE_GLIDE_MS`].
    Glide,
}

/// A span `from..=to` of frames that may be a note change ([`note_changes`]).
#[derive(Clone, Copy, Debug)]
struct NoteMove {
    from: usize,
    to: usize,
    /// 1 up, −1 down.
    way: f64,
    /// The move net of the slope around it, the move's way (a jump's).
    net: f64,
    /// Where the pitch steps: the middle of the span's steepest frames.
    at: usize,
    kind: MoveKind,
}

/// Per frame of `pitch` (Hz, `None` where unvoiced; frames `hop` samples
/// apart at `sample_rate`), whether a note change steps into it. The frame
/// is where the pitch steps, the steepest of the change's frames, so the cut
/// there clears the frames whose windows hold both notes.
///
/// A change is a quick move between two notes that each hold, at levels a
/// semitone apart:
///
/// - The move is a jump, over [`NOTE_JUMP_MS`] or less (or, under
///   [`NOTE_SMEAR_MS`], a step the pitch tracker smeared), moving
///   [`NOTE_JUMP_SEMITONES`] or more net of the slope the pitch moves at
///   on either side of it: a step stands out of a vibrato's or a slide's
///   smooth curve, which the frames around it follow. Or it is a glide over
///   [`NOTE_GLIDE_MS`] or less between notes that hold quiet for
///   [`NOTE_QUIET_MS`] on either side.
/// - Each note is read from the move out to [`NOTE_LEVEL_MS`], a silence,
///   or another jump, and holds at least [`NOTE_HOLD_MS`] (a glide's notes
///   are read over their quiet holds).
/// - The second note's range moves the move's way from the first's, its top
///   and its bottom each by [`NOTE_RANGE_SEMITONES`], and its middle (the
///   note's level) by [`NOTE_CHANGE_SEMITONES`], less half the vibrato's
///   extent, down to [`NOTE_LEVEL_SEMITONES`] (a glide's quiet notes by the
///   whole of it).
///
/// So a vibrato is never one, however wide (a semitone and a half either
/// way) and at any rate from 3 to 8 times a second, nor a slide (two or
/// three semitones over 600 ms, under a vibrato up to three quarters of a
/// semitone either way 4.5 to 8 times a second), nor a straight move under a
/// semitone, nor a quick figure whose note holds under [`NOTE_HOLD_MS`] (a
/// tracker's octave slip, a neighbour note, a turn); nor a change within that
/// of a silence, its frames left to the run's edges. On frames longer than
/// [`NOTE_VIBRATO_FRAME_MS`] only glides between quiet notes are changes.
/// Pure, and local: whether a frame is one reads only the frames within
/// [`steady_reach`] less the edges of it.
///
/// What it misses: a step under a vibrato that the tracker smears over three
/// frames or more is cut in some of the vibrato's phases and not in others
/// (never anywhere but at the step); and a slide under a slow, light vibrato
/// (3 to 4 times a second, a third of a semitone either way or less) climbs
/// in quiet terraces a semitone apart, which are glides, and is cut at them.
pub fn note_changes(pitch: &[Option<f64>], hop: i64, sample_rate: i64) -> Vec<bool> {
    let n = pitch.len();
    let spans = NoteSpans::new(hop, sample_rate);
    let semitones: Vec<Option<f64>> = pitch
        .iter()
        .map(|hz| {
            hz.filter(|hz| *hz > 0.0)
                .map(|hz| 12.0 * (hz / 440.0).log2())
        })
        .collect();
    // How far the pitch moves into each frame from the one before.
    let moved: Vec<Option<f64>> = (0..n)
        .map(|fr| {
            let before = semitones[fr.checked_sub(1)?]?;
            Some(semitones[fr]? - before)
        })
        .collect();
    // The pitch's range over frames `from..=to`, all voiced.
    let range = |from: usize, to: usize| {
        semitones[from..=to]
            .iter()
            .try_fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), p| {
                p.map(|p| (low.min(p), high.max(p)))
            })
    };
    // Whether the `quiet` frames ending at each frame hold quiet.
    let quiet_to: Vec<bool> = (0..n)
        .map(|fr| {
            (fr + 1 >= spans.quiet)
                .then(|| range(fr + 1 - spans.quiet, fr))
                .flatten()
                .is_some_and(|(low, high)| high - low <= NOTE_QUIET_SEMITONES + ROUNDING_SEMITONES)
        })
        .collect();
    let quiet_from = |fr: usize| fr + spans.quiet <= n && quiet_to[fr + spans.quiet - 1];

    let mut moves: Vec<NoteMove> = Vec::new();
    for from in 0..n {
        let Some(start) = semitones[from] else {
            continue;
        };
        // The steepest frame so far, up and down.
        let (mut up, mut down) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for to in from + 1..n.min(from + spans.glide.max(spans.smear) + 1) {
            let (Some(end), Some(step)) = (semitones[to], moved[to]) else {
                break;
            };
            up = up.max(step);
            down = down.max(-step);
            let span = to - from;
            let total = end - start;
            if total.abs() < NOTE_MOVE_SEMITONES {
                continue;
            }
            let way = total.signum();
            let steepest = if way > 0.0 { up } else { down };
            let at = || {
                let steep = |fr: &usize| {
                    moved[*fr].is_some_and(|m| m * way >= steepest - STEEPEST_TIE_SEMITONES)
                };
                let count = (from + 1..=to).filter(steep).count();
                (from + 1..=to).filter(steep).nth(count / 2).unwrap_or(to)
            };
            if span <= spans.smear {
                // The frames just before and just after the span.
                let beside = [moved[from], moved.get(to + 1).copied().flatten()];
                if beside.iter().flatten().all(|m| m.abs() < steepest) {
                    let (sum, count) = beside
                        .iter()
                        .flatten()
                        .fold((0.0, 0usize), |(sum, count), m| (sum + m, count + 1));
                    let slope = if count == 0 { 0.0 } else { sum / count as f64 };
                    let net = (total - span as f64 * slope) * way;
                    if net >= NOTE_JUMP_SEMITONES {
                        let kind = if span <= spans.jump {
                            MoveKind::Jump
                        } else {
                            MoveKind::Smear
                        };
                        moves.push(NoteMove {
                            from,
                            to,
                            way,
                            net,
                            at: at(),
                            kind,
                        });
                    }
                }
            }
            if span > spans.jump && span <= spans.glide && quiet_to[from] && quiet_from(to) {
                moves.push(NoteMove {
                    from,
                    to,
                    way,
                    net: total.abs(),
                    at: at(),
                    kind: MoveKind::Glide,
                });
            }
        }
    }

    // A note's reading stops at another jump (the frame it steps into, and
    // its way). From a jump, a jump the same way before the note holds is
    // part of the same move (a scoop with a step at either end), and the
    // reading goes on past it.
    let mut jumps: Vec<Option<bool>> = vec![None; n];
    for m in moves.iter().filter(|m| m.kind == MoveKind::Jump) {
        jumps[m.at] = Some(m.way > 0.0);
    }
    let stops = |fr: usize, m: &NoteMove, held: usize| {
        jumps[fr]
            .is_some_and(|up| m.kind != MoveKind::Jump || up != (m.way > 0.0) || held >= spans.hold)
    };
    let mut steps = vec![false; n];
    for m in &moves {
        let (first, last) = if m.kind == MoveKind::Glide {
            (m.from + 1 - spans.quiet, m.to + spans.quiet - 1)
        } else {
            let mut first = m.from;
            while m.from - first + 1 < spans.level
                && first > 0
                && semitones[first - 1].is_some()
                && !stops(first, m, m.from - first + 1)
            {
                first -= 1;
            }
            let mut last = m.to;
            while last - m.to + 1 < spans.level
                && last + 1 < n
                && semitones[last + 1].is_some()
                && !stops(last + 1, m, last - m.to + 1)
            {
                last += 1;
            }
            if m.from - first + 1 < spans.hold || last - m.to + 1 < spans.hold {
                continue;
            }
            (first, last)
        };
        let (Some(before), Some(after)) = (range(first, m.from), range(m.to, last)) else {
            continue;
        };
        let bottom = (after.0 - before.0) * m.way;
        let top = (after.1 - before.1) * m.way;
        // The vibrato's extent either way, over both notes.
        let vibrato = ((before.1 - before.0) + (after.1 - after.0)) / 4.0;
        if m.kind == MoveKind::Smear && m.net < NOTE_JUMP_SEMITONES + vibrato {
            continue;
        }
        // A glide's notes are quiet: their level is their pitch.
        let level = if m.kind == MoveKind::Glide {
            NOTE_CHANGE_SEMITONES
        } else {
            (NOTE_CHANGE_SEMITONES - vibrato / 2.0).max(NOTE_LEVEL_SEMITONES)
        };
        if bottom >= NOTE_RANGE_SEMITONES
            && top >= NOTE_RANGE_SEMITONES
            && (bottom + top) / 2.0 >= level - ROUNDING_SEMITONES
        {
            steps[m.at] = true;
        }
    }
    steps
}

/// [`steady_frames_between`] the voiced frames and [`note_changes`], as
/// frames come (the live monitor's): each voiced frame is decided once
/// [`steady_reach`] more follow it in its run, or when its run ends (a
/// silence, or [`SteadyStream::finish`] at the end of the frames), and
/// handed back with its `T` if steady. The take's rule exactly, a frame
/// at a time.
#[derive(Debug, Clone)]
pub struct SteadyStream<T> {
    edge: usize,
    reach: usize,
    hop: i64,
    sample_rate: i64,
    /// The current run's last frames: pitch, value, whether decided.
    run: VecDeque<(f64, T, bool)>,
}

impl<T: Clone> SteadyStream<T> {
    /// A stream at the analyzer's framing.
    pub fn new(hop: i64, fft_size: i64, sample_rate: i64) -> Self {
        Self {
            edge: timbre_edge_frames(hop, fft_size),
            reach: steady_reach(hop, fft_size, sample_rate),
            hop,
            sample_rate,
            run: VecDeque::new(),
        }
    }

    /// Takes in the next frame, its pitch `Some` when voiced: `steady`
    /// gets each frame's value now decided steady, in frame order.
    pub fn push(&mut self, pitch: Option<f64>, value: T, mut steady: impl FnMut(T)) {
        match pitch {
            Some(hz) => {
                self.run.push_back((hz, value, false));
                if self.run.len() > self.reach {
                    let at = self.run.len() - 1 - self.reach;
                    self.decide(at..at + 1, &mut steady);
                }
                // A run's older frames are decided and read by none to
                // come.
                while self.run.len() > 2 * self.reach + 1 {
                    self.run.pop_front();
                }
            }
            None => self.finish(steady),
        }
    }

    /// Ends the current run, as a silence does: `steady` gets the value of
    /// each frame left that is decided steady with the run's end, in frame
    /// order. For the end of the frames (the stream stopped mid-note), which
    /// a take's rule reads as silence: left undecided, a note still sounding
    /// at the end lost its last frames from what the stream counted.
    pub fn finish(&mut self, mut steady: impl FnMut(T)) {
        let undecided = self.run.iter().position(|(_, _, done)| !done);
        if let Some(from) = undecided {
            self.decide(from..self.run.len(), &mut steady);
        }
        self.run.clear();
    }

    /// Forgets the current run.
    pub fn clear(&mut self) {
        self.run.clear();
    }

    fn decide(&mut self, frames: std::ops::Range<usize>, steady: &mut impl FnMut(T)) {
        let pitch: Vec<Option<f64>> = self.run.iter().map(|(hz, _, _)| Some(*hz)).collect();
        let steps = note_changes(&pitch, self.hop, self.sample_rate);
        let is = steady_frames_between(&vec![true; pitch.len()], &steps, self.edge);
        for fr in frames {
            let (_, value, done) = &mut self.run[fr];
            if !*done {
                *done = true;
                if is[fr] {
                    steady(value.clone());
                }
            }
        }
    }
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
/// Parts must share [hop], [fft_size] and [sample_rate] — they do when computed
/// by the same SpectrogramService defaults; the window length matters because
/// it places every frame in time — and any part whose framing differs from the
/// first is skipped, as are frameless parts. Returns `None` when nothing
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
    let first = &parts.first()?.metrics;
    // Skip frameless parts too: they carry nothing to place, and must not
    // stretch the output span with pure gap.
    let kept: Vec<&VoiceMetricsPart> = parts
        .iter()
        .filter(|p| {
            let m = &p.metrics;
            m.frames > 0
                && m.hop == first.hop
                && m.fft_size == first.fft_size
                && m.sample_rate == first.sample_rate
        })
        .collect();
    if kept.is_empty() {
        return None;
    }
    let frame_of = |offset_ms: i64| merge_frame_of(offset_ms, first.sample_rate, first.hop);
    // A lone part at the lane origin IS the whole lane's analysis — unchanged.
    if kept.len() == 1 && frame_of(kept[0].offset_ms) == 0 {
        return Some(Arc::clone(&kept[0].metrics));
    }

    // Place parts as the lane stacks its clips, so a clip stacked above another
    // overwrites its frames where they overlap: what plays is what is shown.
    let order = crate::models::audio_track::lane_stack_order(kept.len());

    let mut total: i64 = 0;
    for p in &kept {
        let end = frame_of(p.offset_ms).saturating_add(p.metrics.frames as i64);
        if end > total {
            total = end;
        }
    }

    // Nine span-sized Float32 curves plus the active mask follow, so the same
    // span budget the spectrogram merge of this lane honors has to be paid here
    // FIRST — this is the merge that allocates first, which is what let a
    // corrupt or hostile offset size an allocation the sibling merge would have
    // refused. Past it there is no merged view; the caller shows the aggregate
    // as unavailable.
    if !merged_span_is_legal(total) {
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
        let p = &kept[i].metrics;
        let off = frame_of(kept[i].offset_ms) as usize;
        let n = p.frames;
        let place = |dst: &mut [f32], src: &[f32]| dst[off..off + n].copy_from_slice(&src[..n]);
        place(&mut ring, &p.ring);
        place(&mut tilt, &p.tilt);
        place(&mut cpp, &p.cpp);
        place(&mut loudness, &p.loudness);
        place(&mut f0, &p.f0);
        place(&mut f1, &p.f1);
        place(&mut f2, &p.f2);
        place(&mut f3, &p.f3);
        place(&mut h1h2, &p.h1h2);
        active[off..off + n].copy_from_slice(&p.active[..n]);
        steady[off..off + n].copy_from_slice(&p.steady_frames()[..n]);
    }

    // Aggregate the quality gate across clips so a multi-clip take still flags a
    // clipped / noisy take (otherwise the merged metrics keep the NaN/0 defaults
    // and the quality banner never fires). Be protective: the loudest peak, the
    // worst clipping, and the worst (lowest) SNR drive the warning.
    let mut peak = f64::NEG_INFINITY;
    let mut worst_clip = 0.0;
    let mut worst_snr = f64::INFINITY;
    for part in &kept {
        let p = &part.metrics;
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

fn hz_to_midi(hz: f64) -> f64 {
    69.0 + 12.0 * ((hz / 440.0).ln() / LN_2)
}

/// Dart's `List<double>.sort()` (by `compareTo`).
fn sort_doubles(v: &mut [f64]) {
    v.sort_by(|a, b| compare_f64(*a, *b));
}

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
            min_frames: 8,
        }
    }
}

/// Summarizes a take's [`VoiceMetrics`] into a [`VoiceProfile`]: range/tessitura
/// from voiced F0, a passaggio estimate from the largest upward H1−H2 step
/// between adjacent semitone bins, and dynamics from the audible loudness. Pure.
pub fn analyze_voice_profile(m: &VoiceMetrics, opts: VoiceProfileOptions) -> VoiceProfile {
    // Range + tessitura from voiced F0 (in continuous MIDI). Needs enough voiced
    // frames to be meaningful — a 1-frame take is not a "range".
    let mut pitches = Vec::new();
    for i in 0..m.frames {
        let hz = f64::from(m.f0[i]);
        if !hz.is_nan() && hz > 0.0 {
            pitches.push(hz_to_midi(hz));
        }
    }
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
        for i in 0..m.frames {
            let hz = f64::from(m.f0[i]);
            let h = f64::from(m.h1h2[i]);
            if hz.is_nan() || hz <= 0.0 || h.is_nan() {
                continue;
            }
            let mr = round_to_i64(hz_to_midi(hz));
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
    pub fn has_data(&self) -> bool {
        self.frame_count > 0 && !self.db.is_empty()
    }
}

/// Averages a take's [`Spectrogram`] over its voiced frames (gated by
/// [m].active, falling back to all frames if too few are voiced) into an [`Ltas`].
/// Averaging is done in linear power (10^(dB/10)) then converted back to dB.
pub fn compute_ltas(s: &Spectrogram, m: Option<&VoiceMetrics>) -> Ltas {
    let bins = s.bins;
    let frames = match m {
        None => s.frames,
        Some(m) => s.frames.min(m.frames),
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
        Some(m) => accumulate(&|fr| m.active[fr] == 1),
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
        return no_vibrato();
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
    pub fn has_data(&self) -> bool {
        self.voiced_frames > 0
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
        if s < 0.4 {
            chest += 1;
        } else if s < 0.6 {
            mix += 1;
        } else {
            head += 1;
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
