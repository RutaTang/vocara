//! The STFT framing every analysis shares, and the spectrogram (port of
//! `lib/domain/models/spectrogram.dart`).
//!
//! The data-heavy analysis types have no value equality (as in Dart, where
//! they compare by identity): they travel behind [`Arc`]s, and identity is
//! [`Arc::ptr_eq`].

use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use crate::util::dart_num::{ceil_to_i64, clamp_i64, round_to_i64};

/// The STFT framing every per-frame analysis is laid out on, and the ONE
/// frame↔time mapping all of them share. Frame f analyses the [fft_size]-sample
/// window that STARTS at sample f·[hop] — the spectrogram column and every
/// voice metric of that frame (YIN and LPC run on windows centred on the same
/// point) describe the audio around the window's CENTRE, f·hop + fftSize/2.
///
/// So a frame is placed at its centre, never at its start: a start-anchored
/// frame reads every onset half a window (~21 ms at 2048/48 kHz) EARLY, so the
/// pitch, loudness and spectrogram views led the waveform and the playhead
/// read a frame two hops ahead of the audio under it. Everything that turns a
/// frame into a time, or a time into a frame — painters, readouts, seeks —
/// goes through here so drawing and reading cannot disagree.
pub trait AnalysisFraming {
    fn frames(&self) -> usize;
    fn hop(&self) -> i64;
    fn fft_size(&self) -> i64;
    fn sample_rate(&self) -> i64;

    /// Seconds from the analysed audio's start to the centre of [frame]'s
    /// analysis window — the moment that frame describes.
    fn time_of_frame(&self, frame: i64) -> f64 {
        ((frame * self.hop()) as f64 + self.fft_size() as f64 / 2.0) / self.sample_rate() as f64
    }

    /// The fractional, unclamped frame index whose window centre sits at
    /// [seconds] — the exact inverse of [`AnalysisFraming::time_of_frame`].
    /// For callers that need a floor or ceiling (a visible frame window)
    /// rather than the nearest frame.
    fn frame_position(&self, seconds: f64) -> f64 {
        (seconds * self.sample_rate() as f64 - self.fft_size() as f64 / 2.0) / self.hop() as f64
    }

    /// The frame whose window centre is nearest [seconds], clamped to the frame
    /// range (0 when there are no frames).
    fn frame_at_time(&self, seconds: f64) -> usize {
        let frames = self.frames();
        if frames == 0 {
            return 0;
        }
        clamp_i64(
            round_to_i64(self.frame_position(seconds)),
            0,
            frames as i64 - 1,
        ) as usize
    }

    /// Where [frame]'s cell begins (seconds) when frames are drawn as
    /// contiguous hop-wide columns: centred on [`AnalysisFraming::time_of_frame`], so a column's
    /// middle is the moment it describes, and [`AnalysisFraming::frame_at_time`] of any time inside
    /// the cell answers [frame]. The spectrogram image spans
    /// `cell_start(0)..cell_end(frames - 1)` — NOT the take's whole length, which
    /// would stretch the columns and drift them along the time axis.
    fn cell_start(&self, frame: i64) -> f64 {
        self.time_of_frame(frame) - self.hop() as f64 / 2.0 / self.sample_rate() as f64
    }

    /// Where [frame]'s cell ends (see [`AnalysisFraming::cell_start`]).
    fn cell_end(&self, frame: i64) -> f64 {
        self.time_of_frame(frame) + self.hop() as f64 / 2.0 / self.sample_rate() as f64
    }
}

/// A computed spectrogram: a [frames] × [bins] grid of magnitudes in dB,
/// covering 0..[max_hz]. Row-major: `db[frame * bins + bin]`. Frequency is
/// linear in bin index (bin b ≈ b * sample_rate / fft_size Hz). Frame times
/// follow [`AnalysisFraming`].
#[derive(Clone, Debug)]
pub struct Spectrogram {
    pub frames: usize,
    pub bins: usize,
    pub max_hz: f64,
    pub sample_rate: i64,
    pub fft_size: i64,
    pub hop: i64,
    /// Magnitudes in dB, row-major (`frame * bins + bin`).
    pub db: Vec<f32>,
    /// Of a long take, whose columns are every second, third… frame of the
    /// analysis ([`column_stride`]): the loudest each bin gets over all the
    /// frames of a column's cell, laid out as [`Self::db`] and coded
    /// ([`level_code`]). It is what a picture shows: from every fifth frame on
    /// the windows of the columns leave gaps between them, and a consonant or
    /// a click that falls into one is in none. Averages are of the columns,
    /// which are single frames. Empty where every frame has its column, and
    /// where no picture is drawn.
    pub loudest: Vec<u8>,
    pub min_db: f64,
    pub max_db: f64,
}

impl Spectrogram {
    /// `frames` columns of silence, laid out as those of `like`, that say
    /// nothing of a lane's levels.
    pub fn of_nothing(frames: usize, like: &Spectrogram) -> Spectrogram {
        Spectrogram {
            frames,
            bins: like.bins,
            max_hz: like.max_hz,
            sample_rate: like.sample_rate,
            fft_size: like.fft_size,
            hop: like.hop,
            db: vec![SILENCE_DB as f32; frames * like.bins],
            loudest: Vec::new(),
            min_db: f64::INFINITY,
            max_db: f64::NEG_INFINITY,
        }
    }
}

/// What the analysis makes of silence, in every bin (dB): the least it gives
/// (`20·log10(0 + 1e-9)`).
pub const SILENCE_DB: f64 = -180.0;

/// The level (dB) a spectrum has to rise over for anything to be in it. The
/// noise a 16-bit file is dithered with stays under it (some -57 dB at its
/// peaks), and what the quietest room and microphone give is over it.
const HEARD_DB: f64 = -50.0;

/// Whether there is nothing in `spectrum` (dB per bin). One drawn up to its
/// own peak has to ask: silence, every bin of it as loud as the next, filled
/// the plot to the top, as if every frequency were at full level.
pub fn is_silent(spectrum: &[f32]) -> bool {
    !spectrum.iter().any(|&db| f64::from(db) > HEARD_DB)
}

/// A level of [`Spectrogram::loudest`] in a byte: two thirds of a dB to a
/// step, from -40 dB. A picture's darkest colour is -24 dB at the least, its
/// brightest some 54 dB for a full-scale tone; so an hour's levels take a
/// quarter of its columns' memory. Not a number is the lowest.
pub fn level_code(db: f32) -> u8 {
    ((db + 40.0) * 1.5 + 0.5) as u8
}

/// The dB [`level_code`] stands for.
pub fn code_level(code: u8) -> f64 {
    f64::from(code) / 1.5 - 40.0
}

impl AnalysisFraming for Spectrogram {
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

impl Spectrogram {
    pub fn freq_of_bin(&self, bin: usize) -> f64 {
        (bin as i64 * self.sample_rate) as f64 / self.fft_size as f64
    }

    pub fn bin_hz(&self) -> f64 {
        self.sample_rate as f64 / self.fft_size as f64
    }

    /// What it takes in memory, all but its own few fields.
    pub fn bytes(&self) -> usize {
        self.db.len() * size_of::<f32>() + self.loudest.len()
    }

    /// dB value at a frame/bin.
    pub fn value_at(&self, frame: usize, bin: usize) -> f64 {
        f64::from(self.db[frame * self.bins + bin])
    }

    /// The column (dB per bin) whose window is centred nearest [seconds]; empty
    /// if no frames.
    pub fn column_at_time(&self, seconds: f64) -> &[f32] {
        if self.frames == 0 {
            return &[];
        }
        let frame = self.frame_at_time(seconds);
        &self.db[frame * self.bins..frame * self.bins + self.bins]
    }
}

/// The frame a part starting [offset_ms] after the lane's span start occupies
/// on the merged grid, for a [sample_rate]/[hop] framing. An OFFSET, so no
/// half-window term: every frame of the part keeps its own window-centre
/// placement, shifted whole by the part's start. The spectrogram and
/// voice-metrics merges of one take must round this identically: their outputs
/// are read against a single lane axis, so a one-frame disagreement slides the
/// pitch/formant overlays off the columns they annotate.
pub fn merge_frame_of(offset_ms: i64, sample_rate: i64, hop: i64) -> i64 {
    round_to_i64(offset_ms as f64 / 1000.0 * sample_rate as f64 / hop as f64)
}

/// Where a part's frames lie on a merged lane's grid, which is another
/// clip's framing: a lane can hold clips of different sample rates (v0.1.0
/// kept imports as they came), whose frames are as many samples apart but not
/// as long, and past the first few of them the same frame of each describes
/// another moment. Both merges place by this, so their outputs stay on one
/// axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PartFrames {
    /// The lane frames the part covers: from the first to just past the last.
    pub from: i64,
    pub to: i64,
    /// The part's start on the lane, in seconds, where its frames are matched
    /// by time; `None` where its framing is the lane's own and they follow
    /// one another.
    by_time: Option<f64>,
}

impl PartFrames {
    /// Where the frames of `part`, starting `offset_ms` after the lane, lie
    /// on a grid framed as `lane`; `None` where it has none, or a framing no
    /// frame can be placed by.
    pub fn of(
        offset_ms: i64,
        part: &impl AnalysisFraming,
        lane: &impl AnalysisFraming,
    ) -> Option<Self> {
        let framing = |f: &dyn AnalysisFraming| (f.sample_rate(), f.hop(), f.fft_size());
        let frames = part.frames() as i64;
        if frames == 0 {
            return None;
        }
        if framing(part) == framing(lane) {
            let from = merge_frame_of(offset_ms, lane.sample_rate(), lane.hop());
            return Some(PartFrames {
                from,
                to: from.saturating_add(frames),
                by_time: None,
            });
        }
        if part.sample_rate() <= 0 || part.hop() <= 0 || part.fft_size() <= 0 {
            return None;
        }
        // The lane's frames whose centres fall in the part's cells, a very
        // short part's one at least.
        let start = offset_ms as f64 / 1000.0;
        let first_at = |seconds: f64| ceil_to_i64(lane.frame_position(start + seconds)).max(0);
        let from = first_at(part.cell_start(0));
        Some(PartFrames {
            from,
            to: first_at(part.cell_end(frames - 1)).max(from.saturating_add(1)),
            by_time: Some(start),
        })
    }

    /// The frame of `part` that `frame` of the lane, one of these, shows.
    pub fn source(
        &self,
        frame: i64,
        part: &impl AnalysisFraming,
        lane: &impl AnalysisFraming,
    ) -> usize {
        match self.by_time {
            None => (frame - self.from) as usize,
            Some(start) => part.frame_at_time(lane.time_of_frame(frame) - start),
        }
    }

    /// The frames of `part` that lie in the cell of `frame` of the lane, one
    /// of these: the one it shows ([`Self::source`]) where the part's are as
    /// long or longer. The first and the last of the lane's frames take what
    /// is left of the part beside their cells.
    fn sources(
        &self,
        frame: i64,
        part: &impl AnalysisFraming,
        lane: &impl AnalysisFraming,
    ) -> Range<usize> {
        let shown = self.source(frame, part, lane);
        let Some(start) = self.by_time else {
            return shown..shown + 1;
        };
        let first_at = |seconds: f64| ceil_to_i64(part.frame_position(seconds - start)).max(0);
        let from = match frame == self.from {
            true => 0,
            false => first_at(lane.cell_start(frame)) as usize,
        };
        let to = match frame + 1 == self.to {
            true => part.frames(),
            false => part.frames().min(first_at(lane.cell_end(frame)) as usize),
        };
        from.min(shown)..to.max(shown + 1)
    }
}

/// The longest take that is analyzed: a file of it, and the lane of one made
/// of several clips. As long as the longest take that can be recorded or
/// played. A file is read a piece at a time, so its length costs time and the
/// result, not the file's own size in memory: an hour at 48 kHz is ~13 MB of
/// voice-metrics curves and, kept to [`MAX_SPECTROGRAM_COLUMNS`], ~60 MB of
/// spectrogram. A lane is sized by its SPAN, not by the audio in it, so two
/// short clips placed hours apart, or an offset that arrived corrupt, would
/// allocate the whole gap.
pub const LONGEST_ANALYZED: Duration = Duration::from_secs(60 * 60);

/// The most columns a spectrogram keeps: a little over the 56,250 of ten
/// minutes at 48 kHz with one every 512 samples. A longer take keeps every
/// second, third… one ([`column_stride`]), so an hour of it holds little more
/// than ten minutes did (~48 MB at 215 bins, a quarter more with
/// [`Spectrogram::loudest`], and ~170 MB at the 769 of the EQ's range) in the
/// caches the whole app shares.
pub const MAX_SPECTROGRAM_COLUMNS: usize = 60 * 1000;

/// Of an analysis of `frames` frames, every how many-th the spectrogram keeps
/// as a column: 1, all of them, up to [`MAX_SPECTROGRAM_COLUMNS`].
pub fn column_stride(frames: usize) -> usize {
    frames.div_ceil(MAX_SPECTROGRAM_COLUMNS).max(1)
}

/// Whether the lane of these analyses, each with its clip's start on the
/// lane, is longer than [`LONGEST_ANALYZED`]: one of them has a frame that
/// begins later. BOTH lane merges ask before they allocate, and who runs both
/// asks of all their parts at once. In time, not in frames: of a long clip the
/// spectrogram has only every second, third… frame, and a lane a twentieth of
/// a second too long by its curves was not by its spectrogram, so it had the
/// one and not the other.
pub fn lane_is_too_long<'a>(
    parts: impl IntoIterator<Item = (i64, &'a dyn AnalysisFraming)>,
) -> bool {
    parts.into_iter().any(|(offset_ms, part)| {
        let last = part.frames() as i64 - 1;
        let begins = (last * part.hop()) as f64 / part.sample_rate() as f64;
        // A framing no frame can be placed by has no length.
        last >= 0
            && part.sample_rate() > 0
            && offset_ms as f64 / 1000.0 + begins > LONGEST_ANALYZED.as_secs_f64()
    })
}

/// Whether a merge can lay out a lane of `frames` frames of this framing. A
/// span that is not positive only arises from offsets that overflowed the
/// frame conversion, and a merge must refuse rather than index by them.
pub(super) fn can_lay_out(frames: i64, framing: &impl AnalysisFraming) -> bool {
    frames > 0 && framing.sample_rate() > 0 && framing.hop() > 0
}

/// The grid of a merged lane: a clip's framing with every `stride`-th of its
/// frames.
struct LaneGrid {
    frames: usize,
    hop: i64,
    fft_size: i64,
    sample_rate: i64,
}

impl AnalysisFraming for LaneGrid {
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

/// One clip's spectrogram and its start relative to the lane's span start
/// (Dart's `({int offsetMs, Spectrogram spectrogram})`).
#[derive(Clone, Debug)]
pub struct SpectrogramPart {
    pub offset_ms: i64,
    pub spectrogram: Arc<Spectrogram>,
}

/// Merges several clips' [`Spectrogram`]s into one lane-spanning analysis for a
/// multi-clip take. Each part carries [offset_ms] — the clip's start relative to
/// the LANE's span start (clip.start_ms − track.start_ms, so ≥ 0) — and its
/// frames are placed at that offset, so frame f of the result's window always
/// starts f·hop/sample_rate seconds after the lane start — its time_of_frame
/// is lane-relative exactly as each part's is clip-relative. Gaps between
/// clips become the columns of a silence ([`SILENCE_DB`]); where clips
/// overlap, the clip stacked above wins (the lane's later one, see
/// `audio_track::lane_stack_order`).
///
/// The result is framed as the first part that has frames. A part framed
/// otherwise (a file of another sample rate) is laid on that grid by time
/// ([`PartFrames`]) and by frequency: skipped, its clip read as silence.
/// Frameless parts are skipped. Returns
/// `None` when nothing survives or when two or more parts span past
/// [`LONGEST_ANALYZED`], and a lone survivor starting at the lane origin
/// unchanged (the very same [`Arc`]). A lane of more frames than
/// [`MAX_SPECTROGRAM_COLUMNS`] keeps every [`column_stride`]-th, and the
/// loudest of them all, as one long clip does. Pure.
pub fn merge_spectrograms(parts: &[SpectrogramPart]) -> Option<Arc<Spectrogram>> {
    debug_assert!(
        parts.iter().all(|p| p.offset_ms >= 0),
        "offsets are lane-relative and must be >= 0"
    );
    // Skip frameless parts: they carry nothing to place, and must not
    // stretch the output span with pure gap.
    let first = &parts.iter().find(|p| p.spectrogram.frames > 0)?.spectrogram;
    let placed = |grid: &LaneGrid| -> Vec<(PartFrames, &Arc<Spectrogram>)> {
        parts
            .iter()
            .filter_map(|p| {
                let s = &p.spectrogram;
                Some((PartFrames::of(p.offset_ms, s.as_ref(), grid)?, s))
            })
            .collect()
    };
    let mut grid = LaneGrid {
        frames: first.frames,
        hop: first.hop,
        fft_size: first.fft_size,
        sample_rate: first.sample_rate,
    };
    let mut kept = placed(&grid);
    // A lone part at the lane origin IS the whole lane's analysis — unchanged.
    if let [(at, lone)] = kept.as_slice() {
        if at.from == 0 {
            return Some(Arc::clone(lone));
        }
    }

    // The merged array is sized by the lane SPAN, not the audio in it: two
    // short clips hours apart would allocate gigabytes of gap columns. The
    // shared limit fails soft (no merged view rather than an OOM), as it does
    // in the voice-metrics merge of the same lane.
    let span = |kept: &[(PartFrames, &Arc<Spectrogram>)]| {
        kept.iter().map(|(at, _)| at.to).max().unwrap_or(0)
    };
    let mut total = span(&kept);
    let framed = parts
        .iter()
        .map(|p| (p.offset_ms, p.spectrogram.as_ref() as _));
    if !can_lay_out(total, &grid) || lane_is_too_long(framed) {
        return None;
    }
    let stride = column_stride(total as usize);
    if stride > 1 {
        grid.hop *= stride as i64;
        kept = placed(&grid);
        total = span(&kept);
    }

    // Place parts as the lane stacks its clips, so a clip stacked above another
    // overwrites its frames where they overlap: what plays is what is shown.
    let order = crate::models::audio_track::lane_stack_order(kept.len());

    let bins = first.bins;
    let mut min_db = f64::INFINITY;
    let mut max_db = f64::NEG_INFINITY;
    for (_, p) in &kept {
        if p.min_db < min_db {
            min_db = p.min_db;
        }
        if p.max_db > max_db {
            max_db = p.max_db;
        }
    }
    // The gaps are silence, whatever the least level of the clips: a noisy
    // one's was drawn as a sound of every frequency by what scales a column to
    // its own peak.
    let floor_db = SILENCE_DB;
    let cells = total as usize * bins;
    let mut db = vec![floor_db as f32; cells];
    let thinned = stride > 1 || kept.iter().any(|(_, p)| !p.loudest.is_empty());
    let mut loudest = vec![level_code(floor_db as f32); if thinned { cells } else { 0 }];
    for i in order {
        let (at, p) = &kept[i];
        // The part's bin at each of the lane's: its own, or the nearest by
        // frequency.
        let same_bins = p.bins == bins && p.bin_hz() == first.bin_hz();
        let bin_at = |b: usize| round_to_i64(first.freq_of_bin(b) / p.bin_hz()) as usize;
        // Of the lane's column, the loudest of the part's that lie in it.
        let level = |cell: usize| match p.loudest.get(cell) {
            Some(&code) => code,
            None => p.db.get(cell).map_or(0, |&db| level_code(db)),
        };
        for frame in at.from..if thinned { at.to } else { at.from } {
            let to = frame as usize * bins;
            let sources = at.sources(frame, p.as_ref(), &grid);
            for (b, cell) in loudest[to..to + bins].iter_mut().enumerate() {
                let from = if same_bins { b } else { bin_at(b) };
                if from >= p.bins {
                    *cell = level_code(floor_db as f32);
                    continue;
                }
                let levels = sources.clone().map(|source| level(source * p.bins + from));
                *cell = levels.max().unwrap_or(0);
            }
        }
        for frame in at.from..at.to {
            let source = at.source(frame, p.as_ref(), &grid) * p.bins;
            let Some(column) = p.db.get(source..source + p.bins) else {
                continue;
            };
            let to = frame as usize * bins;
            let to = &mut db[to..to + bins];
            if same_bins {
                to.copy_from_slice(column);
                continue;
            }
            // Past the top of a file of a low rate nothing was measured: a
            // clip under this one, unheard, must not show there.
            for (b, cell) in to.iter_mut().enumerate() {
                *cell = column.get(bin_at(b)).copied().unwrap_or(floor_db as f32);
            }
        }
    }
    Some(Arc::new(Spectrogram {
        frames: total as usize,
        bins,
        max_hz: first.max_hz,
        sample_rate: first.sample_rate,
        fft_size: first.fft_size,
        hop: grid.hop,
        db,
        loudest,
        min_db: if min_db.is_finite() { min_db } else { 0.0 },
        max_db: if max_db.is_finite() { max_db } else { 0.0 },
    }))
}
