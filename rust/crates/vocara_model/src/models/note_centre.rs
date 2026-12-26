//! The pitch a sung note turns round: a take's F0 with its vibrato taken out.
//!
//! A vibrato carries the voice over the semitones beside the note's own, four
//! to eight times a second, so asking one frame which note is sung gives
//! several answers a cycle: a note held three seconds with ±80 cents read as
//! a dozen short ones, or, each being too short to count, as none. A tuner
//! that listens to a whole cycle hears one note all along. [`CentreLine`] is
//! what it hears, frame by frame, and what asks for the note sung asks that:
//! the pitch lane's notes and a take's range. ([`LiveCentre`] is the same for
//! the tuner on Live, which can't wait to see how a note goes on.)
//!
//! How it is made, for each stretch of voiced frames:
//! 1. the pitch's turning points ([`TurnFinder`]), and the cycles between
//!    them;
//! 2. a cycle counts when its rate, its size and its evenness are a vibrato's
//!    ([`half_swing`]), and two or more in a row are one, or one that is all of
//!    a short note ([`LEAST_CYCLES`]);
//! 3. the turns of a trill look the same but for its shape: it stays on each
//!    of its notes where a vibrato swings through ([`ROUND`]). One no
//!    quicker than a run of notes may stay on them for less, and is told by
//!    the notes it goes between as well ([`round_for_sure`]);
//! 4. each frame of a vibrato is given the mean of the cycle round it, and a
//!    change of note is looked for by comparing the cycle after a frame with
//!    the one before ([`STEP`]), so that no mean takes in two notes.
//!
//! Every other frame keeps its own pitch, untouched: what is sung straight
//! reads as it always did, and a note's edges are the voice's.

use std::collections::VecDeque;
use std::f64::consts::TAU;

use super::spectrogram::AnalysisFraming;
use super::voice_metrics::{hz_to_midi, VoiceMetrics};

/// The longest dropout a note bridges, in frames.
pub const MAX_NOTE_GAP: usize = 3;

/// How far the pitch comes back before it has turned, in semitones. The
/// tracker wavers by less; a vibrato of ±10 cents comes back by this much,
/// and one that light can still cut a note in two that is sung half-way
/// between two semitones.
const TURN: f64 = 0.2;

/// The slowest and the fastest vibrato, in cycles a second: 4 to 8, and room
/// for a cycle that is longer or shorter than its neighbours.
const SLOWEST_HZ: f64 = 3.4;
const FASTEST_HZ: f64 = 9.5;

/// The widest swing, from turn to turn, in semitones: ±150 cents, and room for
/// a swing wider than its neighbours. (Up to 4.5 does no better.)
const WIDEST: f64 = 3.6;

/// How many times longer, or wider, one half of a cycle may be than the
/// other. Past it the pitch is going somewhere rather than swinging.
const UNEVEN: f64 = 2.5;

/// The fewest cycles in a row that are a vibrato. One alone is as often a
/// passing note and back, but not when it is all there is between two silences:
/// then it is a short note, which had no time for more.
const LEAST_CYCLES: usize = 2;

/// The largest [`Cycle::shape`] of a vibrato. A sine's is 0.64 and a square's
/// 1; measured frame by frame it is 0.66 at 4 Hz and 0.71 at 7, as few frames
/// see the ends of a quick swing. The vibratos that VocalSet's singers hold
/// measure up to 0.72 below 5.5 Hz and up to 0.77 above, but for one of ±20
/// cents at 0.78. A trill that is on the move between its two notes for two
/// fifths of the time measures 0.81 and more, for three fifths 0.75, for four
/// fifths 0.71. So one that rests on each of its notes for some two fifths of
/// their length or longer stays two notes in turn, however quick, and one that
/// swings through them is a vibrato.
const ROUND: f64 = 0.76;

/// The fewest frames a second for which that holds, those of a take at 44.1
/// kHz; see [`depth_seen`].
const FULL_FRAMES_PER_SECOND: f64 = 44_100.0 / 512.0;

/// How much of the depth of a swing of `hz` its frames show. The pitch is a
/// median over five frames, so a turn is no further out than the frames
/// beside it are: with eight frames to a cycle, as at 24 kHz, a sine measures
/// a [`Cycle::shape`] of 0.9.
fn depth_seen(hz: f64, frames_per_second: f64) -> f64 {
    (TAU * hz / frames_per_second).cos().max(0.1)
}

/// How much more than [`ROUND`] any three cycles of a vibrato may measure:
/// enough for its own waver, and not for a trill or a quick figure that
/// follows a long vibrato without a break.
const NEARBY: f64 = 0.02;

/// The [`Cycle::shape`] up to which a swing of `hz` cycles a second is a
/// vibrato whatever notes it goes between. From there to [`ROUND`] it is two
/// notes in turn if it goes between two ([`Stretch::between_notes`]): a slow
/// swing can be a trill of eight notes a second or fewer, which is heard as
/// notes though the voice glides for most of each. Below it nothing tells the
/// two apart, as a singer's slow wobble can begin on any pitch and be of any
/// size, and it is one note: a trill in one bar is a lesser harm than a note
/// in a dozen that nobody sang, each of them in tune. A slow vibrato seldom
/// measures more than 0.70, nor does a trill that never rests; a quicker one
/// can measure all that a trill does.
fn round_for_sure(hz: f64) -> f64 {
    let quick = ((hz - 4.3) / (5.6 - 4.3)).clamp(0.0, 1.0);
    0.70 + (ROUND - 0.70) * quick
}

/// The fewest cycles in a row, each half over the next, that show a swing to
/// go between two notes: two of a wobble do by chance.
const TELLING_CYCLES: usize = 4;

/// How many times wider one cycle of a trill may be than another. It goes
/// between the same two notes each time, where a wobble grows and shrinks.
const SAME_NOTES: f64 = 2.0;

/// The slowest single cycle that is a short note, in cycles a second: a slower
/// one is as long as two notes and back.
const SLOWEST_ALONE_HZ: f64 = 4.3;

/// How far from a semitone or a whole tone apart, and from a semitone of the
/// scale, the two ends of a trill may be, in semitones.
const OFF_NOTE: f64 = 0.2;

/// How long the pitch before a trill or a vibrato is held, in seconds, to tell
/// which it is: a trill begins on one of its two notes, and a vibrato in the
/// middle of its swing.
const HELD_SECONDS: f64 = 0.08;

/// The change of level between one cycle and the next, in semitones, that is
/// a change of note. (0.4 to 0.7 all do; without it a mean takes in two
/// notes, and a passing one between them appears.)
const STEP: f64 = 0.6;

/// A take's pitch with its vibrato taken out.
#[derive(Debug, Clone)]
pub struct CentreLine {
    /// Each frame's pitch in MIDI semitones: the centre it swings round
    /// within a vibrato, its own elsewhere; NaN where unvoiced.
    pub midi: Vec<f64>,
    /// Whether the frame is within a vibrato.
    pub vibrato: Vec<bool>,
}

impl CentreLine {
    /// `m`'s centre line, its vibratos followed over dropouts of up to
    /// `max_gap` frames. One pass over the frames, and a few over a
    /// vibrato's.
    pub fn of(m: &VoiceMetrics, max_gap: usize) -> CentreLine {
        let mut midi: Vec<f64> = (0..m.frames)
            .map(|fr| m.f0.get(fr).map_or(f64::NAN, |&hz| midi_of(f64::from(hz))))
            .collect();
        let mut vibrato = vec![false; midi.len()];
        let frames_per_second = m.sample_rate() as f64 / m.hop() as f64;
        let mut fr = 0;
        while fr < midi.len() {
            if midi[fr].is_nan() {
                fr += 1;
                continue;
            }
            let (from, mut last) = (fr, fr);
            while fr < midi.len() && fr - last <= max_gap + 1 {
                if !midi[fr].is_nan() {
                    last = fr;
                }
                fr += 1;
            }
            fr = last + 1;
            let stretch = &mut midi[from..=last];
            let mut finder = TurnFinder::new();
            let turns: Vec<Turn> = stretch
                .iter()
                .filter_map(|&midi| finder.add(midi))
                .collect();
            // A cycle has three turns.
            if turns.len() < 3 {
                continue;
            }
            let pitch = Stretch::new(stretch);
            for run in pitch.vibratos(&turns, frames_per_second) {
                pitch.centre(&run, stretch);
                vibrato[from + run.from..from + run.to].fill(true);
            }
        }
        CentreLine { midi, vibrato }
    }
}

/// `hz` in MIDI semitones, NaN for what is no pitch.
fn midi_of(hz: f64) -> f64 {
    if hz.is_finite() && hz > 0.0 {
        hz_to_midi(hz)
    } else {
        f64::NAN
    }
}

/// A frame at which the pitch turns back, and the pitch there.
#[derive(Debug, Clone, Copy)]
struct Turn {
    at: usize,
    midi: f64,
}

/// Finds the highest and lowest points of a pitch in turn as its frames come,
/// each followed (and but for the first, preceded) by a move of [`TURN`] or
/// more.
#[derive(Debug, Clone)]
struct TurnFinder {
    /// The frames so far.
    frames: usize,
    high: Turn,
    low: Turn,
    /// Which way the pitch goes, once it has gone anywhere.
    rising: Option<bool>,
}

impl TurnFinder {
    fn new() -> TurnFinder {
        let nowhere = |midi| Turn { at: 0, midi };
        TurnFinder {
            frames: 0,
            high: nowhere(f64::NEG_INFINITY),
            low: nowhere(f64::INFINITY),
            rising: None,
        }
    }

    /// The turn that the next frame, at `midi` (NaN when unvoiced), shows the
    /// pitch to have made.
    fn add(&mut self, midi: f64) -> Option<Turn> {
        let here = Turn {
            at: self.frames,
            midi,
        };
        self.frames += 1;
        if midi > self.high.midi {
            self.high = here;
        }
        if midi < self.low.midi {
            self.low = here;
        }
        let (turn, rising) = if self.rising != Some(false) && midi <= self.high.midi - TURN {
            (self.high, false)
        } else if self.rising != Some(true) && midi >= self.low.midi + TURN {
            (self.low, true)
        } else {
            return None;
        };
        // The first frame is where the pitch begins, not a turn.
        let turned = self.rising.is_some() || turn.at > 0;
        (self.rising, self.high, self.low) = (Some(rising), here, here);
        turned.then_some(turn)
    }
}

/// How far the pitch swings either way over three turns in a row, if they may
/// be a cycle of a vibrato.
fn half_swing([a, b, c]: [Turn; 3], frames_per_second: f64) -> Option<f64> {
    let uneven = |x: f64, y: f64| x.max(y) > UNEVEN * x.min(y);
    let (there, back) = ((b.at - a.at) as f64, (c.at - b.at) as f64);
    let (out, home) = ((b.midi - a.midi).abs(), (c.midi - b.midi).abs());
    let hz = frames_per_second / (there + back);
    ((SLOWEST_HZ..=FASTEST_HZ).contains(&hz)
        && out.max(home) <= WIDEST
        && !uneven(there, back)
        && !uneven(out, home))
    .then_some((out + home) / 4.0)
}

/// One swing there and back, from a turn to the next but one.
#[derive(Debug, Clone, Copy)]
struct Cycle {
    from: usize,
    middle: usize,
    to: usize,
    /// The mean pitch over it.
    centre: f64,
    /// How far it swings either way.
    half: f64,
    /// How far from its centre the pitch is on average, as a share of
    /// [`half`](Self::half): how long it stays at its ends.
    shape: f64,
}

impl Cycle {
    fn frames(&self) -> usize {
        self.to - self.from
    }

    /// Whether `midi` is no further from the centre than the cycle swings.
    fn reaches(&self, midi: f64) -> bool {
        (midi - self.centre).abs() <= 1.15 * self.half + 0.1
    }
}

/// What cycles in a row measure on average.
struct Swing {
    hz: f64,
    centre: f64,
    half: f64,
    /// As a take of [`FULL_FRAMES_PER_SECOND`] would measure, if it has fewer.
    shape: f64,
}

impl Swing {
    fn of(cycles: &[Option<Cycle>], frames_per_second: f64) -> Swing {
        let mean = |of: fn(&Cycle) -> f64| {
            let cycles = cycles.iter().flatten();
            cycles.clone().map(of).sum::<f64>() / cycles.count() as f64
        };
        let hz = frames_per_second / mean(|c| c.frames() as f64);
        let seen = depth_seen(hz, frames_per_second.min(FULL_FRAMES_PER_SECOND));
        Swing {
            hz,
            centre: mean(|c| c.centre),
            half: mean(|c| c.half),
            shape: mean(|c| c.shape) * seen / depth_seen(hz, FULL_FRAMES_PER_SECOND),
        }
    }
}

/// Cycles in a row, over the frames `from..to`: theirs, and those before the
/// first turn and after the last that swing no further.
struct Run {
    from: usize,
    to: usize,
    cycles: Vec<Cycle>,
}

/// A stretch of voiced frames, straight over its dropouts, and the sums that
/// give the mean of any part of it at once.
struct Stretch {
    midi: Vec<f64>,
    /// The sum of the frames before each.
    sums: Vec<f64>,
}

impl Stretch {
    /// `midi` begins and ends voiced.
    fn new(midi: &[f64]) -> Stretch {
        let mut midi = midi.to_vec();
        let mut last = 0;
        for fr in 0..midi.len() {
            if midi[fr].is_nan() {
                continue;
            }
            let step = (midi[fr] - midi[last]) / (fr - last).max(1) as f64;
            for gap in last + 1..fr {
                midi[gap] = midi[last] + step * (gap - last) as f64;
            }
            last = fr;
        }
        let mut sums = Vec::with_capacity(midi.len() + 1);
        let mut sum = 0.0;
        sums.push(sum);
        for v in &midi {
            sum += v;
            sums.push(sum);
        }
        Stretch { midi, sums }
    }

    /// The mean pitch from `a` to `b`, in frames and parts of them.
    fn mean(&self, a: f64, b: f64) -> f64 {
        let sum_to = |x: f64| {
            let fr = (x as usize).min(self.midi.len());
            let part = self.midi.get(fr).map_or(0.0, |v| (x - fr as f64) * v);
            self.sums[fr] + part
        };
        (sum_to(b) - sum_to(a)) / (b - a)
    }

    /// The cycle over three turns in a row, if they may be a vibrato's.
    fn cycle(&self, turns: [Turn; 3], frames_per_second: f64) -> Option<Cycle> {
        let half = half_swing(turns, frames_per_second)?;
        let [from, middle, to] = turns.map(|turn| turn.at);
        let centre = self.mean(from as f64 + 0.5, to as f64 + 0.5);
        let away: f64 = self.midi[from + 1..=to]
            .iter()
            .map(|v| (v - centre).abs())
            .sum();
        Some(Cycle {
            from,
            middle,
            to,
            centre,
            half,
            shape: away / (to - from) as f64 / half,
        })
    }

    /// The vibratos among `turns`, in order, no two on one frame.
    fn vibratos(&self, turns: &[Turn], frames_per_second: f64) -> Vec<Run> {
        let cycles: Vec<Option<Cycle>> = turns
            .windows(3)
            .map(|w| self.cycle([w[0], w[1], w[2]], frames_per_second))
            .collect();
        let round = |i: usize| {
            let nearby = &cycles[i.saturating_sub(1)..(i + 2).min(cycles.len())];
            let swing = Swing::of(nearby, frames_per_second);
            cycles[i].is_some() && swing.shape <= ROUND + NEARBY
        };
        let mut runs: Vec<Run> = Vec::new();
        let mut next = 0;
        while next < cycles.len() {
            let first = next;
            while next < cycles.len() && round(next) {
                next += 1;
            }
            let run = &cycles[first..next];
            next = next.max(first + 1);
            if run.is_empty() {
                continue;
            }
            let swing = Swing::of(run, frames_per_second);
            let run: Vec<Cycle> = run.iter().flatten().copied().collect();
            if swing.shape > ROUND
                || swing.shape > round_for_sure(swing.hz)
                    && self.between_notes(&run, &swing, frames_per_second)
            {
                continue;
            }
            let mut run = self.widened(run);
            let whole_note = run.from == 0 && run.to == self.midi.len();
            if run.cycles.len() < LEAST_CYCLES && !(whole_note && swing.hz >= SLOWEST_ALONE_HZ) {
                continue;
            }
            if let Some(before) = runs.last_mut() {
                self.part(before, &mut run);
            }
            runs.push(run);
        }
        runs
    }

    /// Whether the cycles of `run`, a `swing` on average, go between two notes
    /// rather than round one: the same two each time, and for long enough to
    /// tell. What is held before them tells, when that is in the middle of the
    /// swing or at one of its ends. Otherwise two notes are a semitone or a
    /// whole tone apart, and semitones of the scale.
    fn between_notes(&self, run: &[Cycle], swing: &Swing, frames_per_second: f64) -> bool {
        let narrowest = run.iter().map(|c| c.half).fold(f64::INFINITY, f64::min);
        let widest = run.iter().map(|c| c.half).fold(0.0, f64::max);
        if run.len() < TELLING_CYCLES || widest > SAME_NOTES * narrowest {
            return false;
        }
        let first = run[0].from;
        let period = frames_per_second / swing.hz;
        let held = (HELD_SECONDS * frames_per_second).round() as usize;
        // It ends a quarter of a cycle before the first turn, or a slower one
        // earlier; what is further off is another note's.
        let earliest = held.max(first.saturating_sub((1.5 * period) as usize));
        let latest = (first + 1).saturating_sub((0.25 * period) as usize);
        let level = (earliest..latest).rev().find_map(|end| {
            let part = &self.midi[end - held..end];
            let high = part.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let low = part.iter().copied().fold(f64::INFINITY, f64::min);
            (high - low < TURN).then_some((high + low) / 2.0)
        });
        let apart = 2.0 * swing.half;
        if let Some(level) = level {
            let off = (level - swing.centre).abs() / swing.half;
            if off < 0.4 {
                return false;
            }
            if (0.75..1.25).contains(&off) && apart > 1.0 - OFF_NOTE {
                return true;
            }
        }
        let notes = apart.round();
        let low = swing.centre - notes / 2.0;
        (1.0..=2.0).contains(&notes)
            && (apart - notes).abs() <= OFF_NOTE
            && (low - low.round()).abs() <= OFF_NOTE
    }

    /// `cycles` with the frames either side that swing no further: a note
    /// begins before its first turn. Half a cycle at most, so as not to take
    /// in the note beside it; up to three quarters where the voice stops, as
    /// a last swing that is not let come back shows no turn.
    fn widened(&self, cycles: Vec<Cycle>) -> Run {
        let (first, last) = (cycles[0], cycles[cycles.len() - 1]);
        let from = (0..first.from)
            .rev()
            .take(first.frames().div_ceil(2))
            .take_while(|&fr| first.reaches(self.midi[fr]))
            .last()
            .unwrap_or(first.from);
        let left = self.midi.len() - 1 - last.to;
        let reach = if left <= last.frames() * 3 / 4 {
            left
        } else {
            last.frames() / 2
        };
        let to = (last.to + 1..self.midi.len())
            .take(reach)
            .take_while(|&fr| last.reaches(self.midi[fr]))
            .last()
            .unwrap_or(last.to);
        Run {
            from,
            to: to + 1,
            cycles,
        }
    }

    /// Parts two runs that reach over the same frames, where the pitch goes
    /// over from the level of the one to that of the other: the cut that
    /// leaves the frames nearest, in squares, to their own run's centre.
    fn part(&self, before: &mut Run, after: &mut Run) {
        if before.to <= after.from {
            return;
        }
        let (last, first) = (before.cycles[before.cycles.len() - 1], after.cycles[0]);
        let from = after.from.max(last.to.min(first.from));
        let (mut cut, mut cost, mut least) = (from, 0.0, 0.0);
        for fr in from..before.to.min(first.from + 1) {
            let midi = self.midi[fr];
            cost += (midi - last.centre).powi(2) - (midi - first.centre).powi(2);
            if cost < least {
                (least, cut) = (cost, fr + 1);
            }
        }
        (before.to, after.from) = (cut, cut);
    }

    /// Puts each voiced frame of `run` in `out` at the mean of the cycle
    /// round it, taken within the note it is of.
    fn centre(&self, run: &Run, out: &mut [f64]) {
        // Each frame's cycle is as long as the nearest one's.
        let mut near = run.cycles.iter().peekable();
        let mut cycle = run.cycles[0];
        let periods: Vec<f64> = (run.from..run.to)
            .map(|fr| {
                while let Some(c) =
                    near.next_if(|c| fr.abs_diff(c.middle) <= fr.abs_diff(cycle.middle))
                {
                    cycle = *c;
                }
                cycle.frames() as f64
            })
            .collect();
        // How far the cycle after each frame is from the one before it.
        let moves: Vec<f64> = (run.from..run.to)
            .zip(&periods)
            .map(|(fr, period)| {
                let (before, at, after) = (fr as f64 - period, fr as f64, fr as f64 + period);
                if before < run.from as f64 || after > run.to as f64 {
                    return 0.0;
                }
                (self.mean(at, after) - self.mean(before, at)).abs()
            })
            .collect();
        // A note begins where that is largest, for most of a cycle either way.
        let mut starts = vec![run.from];
        for (i, &by) in moves.iter().enumerate() {
            if by < STEP {
                continue;
            }
            let reach = (periods[i] * 0.75) as usize;
            let nearby = i.saturating_sub(reach)..(i + reach + 1).min(moves.len());
            if moves[nearby.start..i].iter().all(|&other| other < by)
                && moves[i..nearby.end].iter().all(|&other| other <= by)
            {
                starts.push(run.from + i);
            }
        }
        starts.push(run.to);
        for note in starts.windows(2) {
            let (start, end) = (note[0] as f64, note[1] as f64);
            for fr in note[0]..note[1] {
                if out[fr].is_nan() {
                    continue;
                }
                let period = periods[fr - run.from].min(end - start);
                let from = (fr as f64 + 0.5 - period / 2.0).clamp(start, end - period);
                out[fr] = self.mean(from, from + period);
            }
        }
    }
}

/// The centre a vibrato swings round as it is sung: the mean of its last
/// whole cycle. One cycle is enough here, and its shape isn't asked: a
/// reading that is smoothed anyway loses nothing by a passing note's.
#[derive(Debug, Clone)]
pub struct LiveCentre {
    frames_per_second: f64,
    finder: TurnFinder,
    /// The last three turns, oldest first.
    turns: VecDeque<Turn>,
    /// The voiced frames' pitches, oldest first, as far back as the slowest
    /// cycle goes.
    recent: VecDeque<f64>,
}

impl LiveCentre {
    pub fn new(frames_per_second: f64) -> LiveCentre {
        LiveCentre {
            frames_per_second,
            finder: TurnFinder::new(),
            turns: VecDeque::new(),
            recent: VecDeque::new(),
        }
    }

    /// Feeds the next frame's pitch in Hz, NaN when unvoiced.
    pub fn add(&mut self, hz: f64) {
        let midi = midi_of(hz);
        if let Some(turn) = self.finder.add(midi) {
            if self.turns.len() == 3 {
                self.turns.pop_front();
            }
            self.turns.push_back(turn);
        }
        if midi.is_nan() {
            return;
        }
        self.recent.push_back(midi);
        if self.recent.len() as f64 > self.frames_per_second / SLOWEST_HZ {
            self.recent.pop_front();
        }
    }

    /// The last cycle's length in frames, and how far it swung either way in
    /// semitones, while the pitch still swings: for as long again after its
    /// last turn.
    fn cycle(&self) -> Option<(usize, f64)> {
        let turns = [
            *self.turns.front()?,
            *self.turns.get(1)?,
            *self.turns.get(2)?,
        ];
        let frames = turns[2].at - turns[0].at;
        let half = half_swing(turns, self.frames_per_second)?;
        (self.finder.frames - turns[2].at <= frames + 1).then_some((frames, half))
    }

    /// How far the pitch swings either way, in semitones; 0 when it doesn't.
    pub fn half(&self) -> f64 {
        self.cycle().map_or(0.0, |(_, half)| half)
    }

    /// The pitch in Hz the last cycle swung round, once one is in; `None`
    /// when the pitch doesn't swing.
    pub fn hz(&self) -> Option<f64> {
        let (frames, _) = self.cycle()?;
        let first = self.recent.len().checked_sub(frames)?;
        let mean = self.recent.range(first..).sum::<f64>() / frames as f64;
        Some(440.0 * 2f64.powf((mean - 69.0) / 12.0))
    }

    /// Leaves out the frames before the last: another note's, in no mean of
    /// this one. (Its turns stay: a vibrato may begin wide enough to pass for
    /// other notes, and is known by them.)
    pub fn start_note(&mut self) {
        self.recent.drain(..self.recent.len().saturating_sub(1));
    }
}
