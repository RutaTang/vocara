//! The analysis cache's off-UI-thread work: the per-clip computes (Dart's
//! `computeFromFile` / `computeMetricsFromFile` / `computeBothFromFile` calls,
//! each its own isolate inside the service), the lane merge (Dart's
//! `_mergeLaneInGate`: `Isolate.run` inside an analysis-gate slot), and (not
//! Dart's) a subject's vocal-tract track, from its metrics, in a gate slot
//! too.
//!
//! An [`AnalysisJob`] carries everything its worker needs and nothing of the
//! cache: the service, the path, and a [`WantedProbe`] — shared state the
//! cache changes on the UI thread (its dispose, what the screen shows, a
//! path's generation, a lane merge disowned by an eviction) and the worker
//! reads once the gate admits the job, and as it works. That is Dart's rule that the `wanted` predicate must not ride
//! into the isolate, in Rust's terms: the job is `Send`, the cache is not
//! reachable from it.

use std::cell::Cell;
use std::collections::HashSet;
use std::fmt;
use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use vocara_model::models::spectrogram::{
    lane_is_too_long, merge_frame_of, merge_spectrograms, AnalysisFraming, PartFrames, Spectrogram,
    SpectrogramPart,
};
use vocara_model::models::voice_metrics::{
    analyze_voice_profile, compute_ltas, merge_voice_metrics, Ltas, VoiceMetrics, VoiceMetricsPart,
    VoiceProfile, VoiceProfileOptions,
};
use vocara_model::util::analysis_gate::AnalysisGate;
use vocara_services::audio_dsp::AnalysisParams;
use vocara_services::spectrogram_service::{NoAnalysis, SpectrogramAnalyses, TakeAnalysisBundle};
use vocara_services::vocal_tract::VocalTractTrack;
use vocara_tract::anatomy::BodyMix;

use super::finished::{as_it_stays, file_at, FileStamp, FinishedAnalyses};
use super::left_behind::Asked;
use crate::util::panic_message;

/// What an [`AnalysisJob`] computes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JobKind {
    /// A clip's analysis spectrogram alone (5 kHz).
    Spectrogram,
    /// A clip's voice metrics alone.
    Metrics,
    /// A clip's spectrogram and metrics from one decode, with the pair's LTAS
    /// and voice profile.
    Both,
    /// A clip's wide-range (18 kHz) display spectrogram for the FX EQ.
    EqSpectrogram,
    /// A multi-clip lane's merged analysis, in an analysis-gate slot.
    MergeLane,
    /// The analysis subject's vocal-tract track (from its metrics), in an
    /// analysis-gate slot.
    VocalTract,
}

/// What the screen shows, by which the jobs tell whether anyone still waits
/// for them (see `AnalysisCache::follow`).
#[derive(Debug, Default)]
pub(super) struct OnScreen {
    /// The clip files whose analysis is shown: the selected clip's, those of
    /// a take selected or folded out.
    pub clips: HashSet<String>,
    /// The takes shown as a whole, by id.
    pub takes: HashSet<String>,
    /// The key of the analysis subject.
    pub subject: Option<String>,
    /// The clip files of the selected take, which its EQ shows as it plays.
    pub selected: HashSet<String>,
}

/// Where a job's result is shown.
#[derive(Clone, Debug)]
pub(super) enum ShownIn {
    /// As the analysis of a clip's file.
    Clip(String),
    /// As the analysis of a whole take.
    Take(String),
    /// As a view of the subject.
    Subject(String),
    /// In the EQ of a take that plays a file.
    Eq(String),
}

impl OnScreen {
    pub(super) fn shows(&self, what: &ShownIn) -> bool {
        match what {
            ShownIn::Clip(path) => self.clips.contains(path),
            ShownIn::Take(id) => self.takes.contains(id),
            ShownIn::Subject(key) => self.subject.as_ref() == Some(key),
            ShownIn::Eq(path) => self.selected.contains(path),
        }
    }
}

/// Whether a job is still wanted once the gate admits it (Dart's `wanted`
/// closures), and again as it works: the cache is still open, the screen
/// still shows what it is for and, for a clip compute, its file is unchanged;
/// for a lane merge, no eviction disowned it. Cheap to clone and `Send`: what
/// it asks, the cache shares with its jobs.
///
/// A take left for another used to be analyzed to its end. An hour's works
/// for the best part of a minute, and two of them held both of the app's
/// analysis slots from the take on screen.
#[derive(Clone)]
pub struct WantedProbe {
    disposed: Arc<AtomicBool>,
    on_screen: Arc<Mutex<OnScreen>>,
    shown_in: ShownIn,
    test: WantedTest,
}

#[derive(Clone)]
enum WantedTest {
    /// The path's generation is still the one the compute started under.
    Generation { cell: Arc<AtomicU64>, at: u64 },
    /// The lane merge has not been disowned.
    NotDisowned(Arc<AtomicBool>),
}

impl WantedProbe {
    pub(super) fn generation(
        disposed: Arc<AtomicBool>,
        on_screen: Arc<Mutex<OnScreen>>,
        shown_in: ShownIn,
        cell: Arc<AtomicU64>,
        at: u64,
    ) -> Self {
        WantedProbe {
            disposed,
            on_screen,
            shown_in,
            test: WantedTest::Generation { cell, at },
        }
    }

    pub(super) fn not_disowned(
        disposed: Arc<AtomicBool>,
        on_screen: Arc<Mutex<OnScreen>>,
        shown_in: ShownIn,
        disowned: Arc<AtomicBool>,
    ) -> Self {
        WantedProbe {
            disposed,
            on_screen,
            shown_in,
            test: WantedTest::NotDisowned(disowned),
        }
    }

    /// The predicate itself.
    pub fn is_wanted(&self) -> bool {
        !self.disposed.load(Ordering::SeqCst) && self.is_shown()
    }

    /// Whether the job is wanted no more only as its page was left.
    pub(super) fn is_left(&self) -> bool {
        self.disposed.load(Ordering::SeqCst) && self.is_shown()
    }

    /// Whether the job is for what the screen shows, or showed as it was
    /// left, as that still is.
    fn is_shown(&self) -> bool {
        let shown = {
            let on = self.on_screen.lock();
            let on = on.unwrap_or_else(PoisonError::into_inner);
            on.shows(&self.shown_in)
        };
        shown
            && match &self.test {
                WantedTest::Generation { cell, at } => cell.load(Ordering::SeqCst) == *at,
                WantedTest::NotDisowned(disowned) => !disowned.load(Ordering::SeqCst),
            }
    }
}

impl fmt::Debug for WantedProbe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WantedProbe")
            .field("wanted", &self.is_wanted())
            .finish()
    }
}

/// A lane's merged analysis plus the LTAS and voice profile the dock derives
/// from it (Dart's `_MergedLane`): exactly what the getters would build
/// (`selected_ltas` needs the spectrogram, `selected_profile` the metrics).
#[derive(Clone, Debug, Default)]
pub struct MergedLane {
    pub metrics: Option<Arc<VoiceMetrics>>,
    pub spectrogram: Option<Arc<Spectrogram>>,
    pub ltas: Option<Arc<Ltas>>,
    pub profile: Option<Arc<VoiceProfile>>,
}

pub(super) enum Work {
    Compute {
        service: Arc<dyn SpectrogramAnalyses>,
        params: AnalysisParams,
        asked: Asked,
        /// Where it goes on if its page is left.
        finished: Arc<FinishedAnalyses>,
        /// Its file was written to as it was last read, and can be still.
        still_written: bool,
    },
    Merge {
        gate: &'static AnalysisGate,
        metrics: Vec<VoiceMetricsPart>,
        specs: Vec<SpectrogramPart>,
        /// The clips that have no part in them.
        unanalyzed: Vec<Unanalyzed>,
        /// The files of the clips.
        files: Vec<String>,
        practice: String,
        finished: Arc<FinishedAnalyses>,
        wanted: WantedProbe,
    },
    VocalTract {
        gate: &'static AnalysisGate,
        metrics: Arc<VoiceMetrics>,
        body: BodyMix,
        wanted: WantedProbe,
    },
}

/// One piece of blocking analysis work: run it on a worker thread
/// ([`crate::util::blocking`]) and hand its [`JobDone`] back to
/// `AnalysisCache::job_done`.
pub struct AnalysisJob {
    pub(super) id: u64,
    pub(super) work: Work,
}

impl AnalysisJob {
    pub fn kind(&self) -> JobKind {
        match &self.work {
            Work::Compute { asked, .. } => asked.kind,
            Work::Merge { .. } => JobKind::MergeLane,
            Work::VocalTract { .. } => JobKind::VocalTract,
        }
    }

    /// The clip file a compute reads (`None` for a lane merge).
    pub fn path(&self) -> Option<&str> {
        match &self.work {
            Work::Compute { asked, .. } => Some(&asked.path),
            Work::Merge { .. } | Work::VocalTract { .. } => None,
        }
    }

    /// Whether the job is still wanted (what it asks once the gate admits
    /// it).
    pub fn is_wanted(&self) -> bool {
        self.wanted_probe().is_wanted()
    }

    /// The job's `wanted` predicate, to keep asking after the job is gone to
    /// its worker.
    pub fn wanted_probe(&self) -> WantedProbe {
        match &self.work {
            Work::Compute { asked, .. } => asked.wanted.clone(),
            Work::Merge { wanted, .. } | Work::VocalTract { wanted, .. } => wanted.clone(),
        }
    }

    /// Runs the job, blocking: the clip computes queue at the app-wide
    /// analysis gate inside the service, the lane merge at the cache's gate
    /// here. Never panics: a failure (an I/O error, a panic in the compute)
    /// comes back as the [`JobDone`]'s error, Dart's thrown compute.
    ///
    /// A clip's analysis goes on when its page is left (see
    /// [`super::left_behind`]), but for the EQ's display: that is of the
    /// moment the take was at.
    ///
    /// The files are noted here before they are read, or what was read of
    /// them is merged. Nothing is made of one that is another than what is
    /// kept of it, and as good as re-analyzed: what an analysis still in
    /// flight read is the old one's, and landed as the new one's for good.
    pub fn run(self) -> JobDone {
        let id = self.id;
        let mut why_none = None;
        let panicked = Cell::new(false);
        // What the work was told, not what it would be told now: the user may
        // be back at the take it was stopped for.
        let stopped = Cell::new(false);
        let ask = |wanted: &WantedProbe| {
            let wanted = wanted.is_wanted();
            stopped.set(stopped.get() || !wanted);
            wanted
        };
        let outcome = match self.work {
            Work::Compute {
                service,
                params,
                asked,
                finished,
                still_written,
            } => {
                if still_written {
                    finished.let_settle(&asked.wanted);
                }
                let (kind, path) = (asked.kind, asked.path.clone());
                let file = file_at(&path);
                if !finished.analyzing(&path, file, &asked.practice) {
                    return JobDone::not_begun(id, kind, vec![(path, file)]);
                }
                let settling = asked.wanted.clone();
                let settle = || finished.let_settle(&settling);
                let read = |wanted: &dyn Fn() -> bool| {
                    compute(id, kind, service.as_ref(), &path, params, wanted, &settle)
                };
                return match kind {
                    JobKind::EqSpectrogram => read(&|| asked.wanted.is_wanted()),
                    _ => finished.compute(id, asked, file, read),
                };
            }
            Work::VocalTract {
                gate,
                metrics,
                body,
                wanted,
            } => Outcome::VocalTract(caught(&panicked, || {
                // A few seconds for a long take: in a gate slot like every
                // heavy compute, and dropped (between stretches of frames)
                // once no one wants it.
                Ok(gate.run(|| {
                    let predicate = || ask(&wanted);
                    if !predicate() {
                        return None;
                    }
                    VocalTractTrack::compute(&metrics, body, Some(&predicate)).map(Arc::new)
                }))
            })),
            Work::Merge {
                gate,
                metrics,
                specs,
                unanalyzed,
                files,
                practice,
                finished,
                wanted,
            } => {
                let files = files.into_iter().map(|path| {
                    let file = file_at(&path);
                    (path, file)
                });
                let changed: Vec<_> = files
                    .filter(|(path, file)| !finished.analyzing(path, *file, &practice))
                    .collect();
                if !changed.is_empty() {
                    return JobDone::not_begun(id, JobKind::MergeLane, changed);
                }
                let too_long = lane_is_too_long(framings(&metrics, &specs));
                let outcome = caught(&panicked, || {
                    // Holding one of the app-wide analysis slots like every
                    // other heavy compute: its input is every clip's
                    // analysis. Nothing, without a merge, when it is no
                    // longer wanted once a slot admits it.
                    Ok(gate.run(|| {
                        ask(&wanted).then(|| match too_long {
                            true => MergedLane::default(),
                            false => merge_lane(metrics, specs, &unanalyzed),
                        })
                    }))
                });
                why_none = match &outcome {
                    _ if too_long => Some(NoAnalysis::TooLong),
                    Err(_) => Some(NoAnalysis::Failed),
                    Ok(_) => None,
                };
                Outcome::Merge(outcome)
            }
        };
        JobDone {
            id,
            outcome,
            why_none,
            stopped: stopped.get(),
            file: None,
            changed: Vec::new(),
        }
    }
}

/// Job `id`: analyzes the file at `path`, for as long as it is `wanted`. One
/// that looks damaged is given time to be all there, a [`STILL_WRITTEN`] with
/// each `settle`.
fn compute(
    id: u64,
    kind: JobKind,
    service: &dyn SpectrogramAnalyses,
    path: &str,
    params: AnalysisParams,
    wanted: &dyn Fn() -> bool,
    settle: &dyn Fn(),
) -> JobDone {
    let mut why_none = None;
    let panicked = Cell::new(false);
    // See `AnalysisJob::run`.
    let stopped = Cell::new(false);
    let predicate = || {
        let wanted = wanted();
        stopped.set(stopped.get() || !wanted);
        wanted
    };
    let wanted: Option<&dyn Fn() -> bool> = Some(&predicate);
    let outcome = match kind {
        JobKind::Metrics => Outcome::Metrics(caught(&panicked, || {
            service.compute_metrics_from_file(path, params, wanted)
        })),
        JobKind::Both => Outcome::Both(caught(&panicked, || {
            service.compute_both_from_file(path, params, wanted)
        })),
        _ => Outcome::Spectrogram(caught(&panicked, || {
            service.compute_from_file(path, params, wanted)
        })),
    };
    if outcome.is_none() && !stopped.get() {
        // A panic is no word on the file.
        why_none = Some(match panicked.get() {
            true => NoAnalysis::Failed,
            false => service.why_none(path),
        });
    }
    let mut file = file_at(path);
    if why_none == Some(NoAnalysis::Damaged) {
        file = as_it_stays(path, file, || {
            settle();
            predicate()
        });
    }
    JobDone {
        id,
        outcome,
        why_none,
        stopped: stopped.get(),
        file,
        changed: Vec::new(),
    }
}

impl fmt::Debug for AnalysisJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnalysisJob")
            .field("id", &self.id)
            .field("kind", &self.kind())
            .field("path", &self.path())
            .finish()
    }
}

/// What a job produced; `Err` is the message of what failed (Dart's caught
/// throw).
#[derive(Clone, Debug)]
pub(super) enum Outcome {
    Spectrogram(Result<Option<Arc<Spectrogram>>, String>),
    Metrics(Result<Option<Arc<VoiceMetrics>>, String>),
    Both(Result<Option<TakeAnalysisBundle>, String>),
    Merge(Result<Option<MergedLane>, String>),
    VocalTract(Result<Option<Arc<VocalTractTrack>>, String>),
}

impl Outcome {
    /// Whether a clip's compute gave nothing.
    fn is_none(&self) -> bool {
        match self {
            Outcome::Spectrogram(r) => !matches!(r, Ok(Some(_))),
            Outcome::Metrics(r) => !matches!(r, Ok(Some(_))),
            Outcome::Both(r) => !matches!(
                r,
                Ok(Some(b)) if b.spectrogram.is_some() || b.metrics.is_some()
            ),
            Outcome::Merge(_) | Outcome::VocalTract(_) => false,
        }
    }
}

/// A finished [`AnalysisJob`], for `AnalysisCache::job_done`.
#[derive(Clone, Debug)]
pub struct JobDone {
    pub(super) id: u64,
    pub(super) outcome: Outcome,
    /// Why a clip's compute gave nothing, or a lane's merge.
    pub(super) why_none: Option<NoAnalysis>,
    /// Whether it stopped, no longer wanted ([`WantedProbe`]): it gave
    /// nothing, and that says nothing of the audio.
    pub(super) stopped: bool,
    /// What a clip's compute left behind at its path as it ended: another
    /// file than the one it began to read, or none, if that changed under it.
    pub(super) file: FileStamp,
    /// The files, as they are now, that were others than what is kept of them
    /// is of: it did not begin, and is to be asked for again without that.
    pub(super) changed: Vec<(String, FileStamp)>,
}

impl JobDone {
    /// Of a job for `kind` that did not begin for the files `changed`.
    fn not_begun(id: u64, kind: JobKind, changed: Vec<(String, FileStamp)>) -> JobDone {
        JobDone {
            id,
            outcome: match kind {
                JobKind::Metrics => Outcome::Metrics(Ok(None)),
                JobKind::Both => Outcome::Both(Ok(None)),
                JobKind::MergeLane => Outcome::Merge(Ok(None)),
                JobKind::VocalTract => Outcome::VocalTract(Ok(None)),
                JobKind::Spectrogram | JobKind::EqSpectrogram => Outcome::Spectrogram(Ok(None)),
            },
            why_none: None,
            stopped: true,
            file: None,
            changed,
        }
    }
}

/// Runs `f`, turning an error or a panic into its message; `panicked` tells
/// them apart.
fn caught<T>(panicked: &Cell<bool>, f: impl FnOnce() -> io::Result<T>) -> Result<T, String> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(e.to_string()),
        Err(payload) => {
            panicked.set(true);
            Err(panic_message(payload.as_ref()))
        }
    }
}

/// The parts of a lane's two merges, for the one answer to whether it is too
/// long for either.
fn framings<'a>(
    metrics: &'a [VoiceMetricsPart],
    specs: &'a [SpectrogramPart],
) -> impl Iterator<Item = (i64, &'a dyn AnalysisFraming)> {
    let metrics = metrics
        .iter()
        .map(|p| (p.offset_ms, p.metrics.as_ref() as _));
    let specs = specs
        .iter()
        .map(|p| (p.offset_ms, p.spectrogram.as_ref() as _));
    metrics.chain(specs)
}

/// A clip of a merged lane that has no analysis.
#[derive(Clone, Copy, Debug)]
pub(super) struct Unanalyzed {
    /// How many of the merge's parts it lies on top of.
    pub above: usize,
    pub offset_ms: i64,
    pub duration_ms: i64,
}

impl Unanalyzed {
    /// How many frames, on a lane framed as `parts`' first, hide what is under
    /// this clip of them.
    fn frames_over<'a, A: AnalysisFraming + 'a>(
        &self,
        parts: impl Iterator<Item = (i64, &'a A)>,
    ) -> usize {
        let mut under = parts.take(self.above).peekable();
        let Some(&(_, lane)) = under.peek() else {
            return 0;
        };
        let frame = |ms| merge_frame_of(ms, lane.sample_rate(), lane.hop());
        let ends = under.filter_map(|(at, part)| Some(PartFrames::of(at, part, lane)?.to));
        let end = frame(self.offset_ms.saturating_add(self.duration_ms));
        let end = end.min(ends.max().unwrap_or(0));
        end.saturating_sub(frame(self.offset_ms)).max(0) as usize
    }

    /// Lays silence over the parts under this clip. They are not heard there
    /// though it has no analysis, its file missing, say; merged without it,
    /// a phrase sung over showed its pitch.
    fn silence(&self, metrics: &mut Vec<VoiceMetricsPart>, specs: &mut Vec<SpectrogramPart>) {
        let curves = metrics.iter().map(|p| (p.offset_ms, p.metrics.as_ref()));
        let frames = self.frames_over(curves);
        if frames > 0 {
            let part = VoiceMetricsPart {
                offset_ms: self.offset_ms,
                metrics: Arc::new(VoiceMetrics::of_nothing(frames, &metrics[0].metrics)),
            };
            metrics.insert(self.above, part);
        }
        let columns = specs.iter().map(|p| (p.offset_ms, p.spectrogram.as_ref()));
        let frames = self.frames_over(columns);
        if frames > 0 {
            let part = SpectrogramPart {
                offset_ms: self.offset_ms,
                spectrogram: Arc::new(Spectrogram::of_nothing(frames, &specs[0].spectrogram)),
            };
            specs.insert(self.above, part);
        }
    }
}

/// A lane's merged analysis plus the LTAS and voice profile the dock derives
/// from it, exactly as its getters would; nothing where the clips
/// `unanalyzed` hide all that was sung. Pure, so it runs on a worker.
fn merge_lane(
    mut metrics: Vec<VoiceMetricsPart>,
    mut specs: Vec<SpectrogramPart>,
    unanalyzed: &[Unanalyzed],
) -> MergedLane {
    // From the top down: what is put in moves no part that another counts.
    for clip in unanalyzed.iter().rev() {
        clip.silence(&mut metrics, &mut specs);
    }
    let m = merge_voice_metrics(&metrics);
    if !unanalyzed.is_empty() && m.as_ref().is_some_and(|m| m.loudest().is_none()) {
        return MergedLane::default();
    }
    let spec = merge_spectrograms(&specs);
    MergedLane {
        ltas: spec
            .as_ref()
            .map(|s| Arc::new(compute_ltas(s, m.as_deref()))),
        profile: m
            .as_ref()
            .map(|m| Arc::new(analyze_voice_profile(m, VoiceProfileOptions::default()))),
        metrics: m,
        spectrogram: spec,
    }
}
