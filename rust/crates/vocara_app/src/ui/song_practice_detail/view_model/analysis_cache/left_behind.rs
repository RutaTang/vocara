//! The clips' analyses that run, for one left behind to be finished.
//!
//! An analysis still running when its song was left stopped with the page,
//! and began again at the next visit: a take of an hour, left half a minute
//! into it, for the whole of it. It goes on now, on the worker it is on, and
//! what it gives is kept for the next page ([`FinishedAnalyses`]).
//!
//! Nothing else may be the slower for it. Between two pieces of the file it
//! waits for as long as anything else is analyzed, plays or is recorded, and
//! gives its slot of the analysis gate back meanwhile. Of several left
//! behind, one goes on at a time.
//!
//! A page that asks for the same analysis while it still runs takes it up,
//! where it is ([`FinishedAnalyses::compute`]): it is that page's own from
//! then on, and stops when the page no longer shows its take.
//!
//! It stops for good as its take or its song is deleted, as its file is
//! analyzed anew, and as the app quits, which waits for the workers.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use vocara_model::util::analysis_gate::{analysis_gate, AnalysisGate};
use vocara_services::spectrogram_service::TakeAnalysisBundle;

use super::finished::{FileStamp, STILL_WRITTEN};
use super::job::{JobDone, JobKind, Outcome, WantedProbe};
use super::{lock, metrics_bytes, spec_bytes, FinishedAnalyses};

/// How many are finished behind the open page. Each holds what it has made
/// so far, up to 90 MB for an hour's take, for as long as it waits. One more
/// stops as its page is left.
const MOST: usize = 2;

/// How soon one that waits looks again whether the others are done, of whom
/// the gate says nothing. Only something else at work has it wait.
const LOOK_AGAIN: Duration = Duration::from_millis(250);

/// The clips' analyses that run. Part of the [`FinishedAnalyses`].
pub(super) struct Running {
    gate: &'static AnalysisGate,
    runs: Mutex<Runs>,
    /// A run was told something, or ended.
    changed: Condvar,
    /// Something plays or is recorded.
    sounding: AtomicBool,
}

impl Default for Running {
    fn default() -> Self {
        Running::through(analysis_gate())
    }
}

impl Running {
    pub(super) fn through(gate: &'static AnalysisGate) -> Self {
        Running {
            gate,
            runs: Mutex::default(),
            changed: Condvar::new(),
            sounding: AtomicBool::new(false),
        }
    }

    fn wait<'a>(&self, runs: MutexGuard<'a, Runs>) -> MutexGuard<'a, Runs> {
        let waited = self.changed.wait(runs);
        waited.unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Default)]
struct Runs {
    next_id: u64,
    /// The first begun first.
    all: Vec<Run>,
    quitting: bool,
}

/// What a page asks to be analyzed.
pub(super) struct Asked {
    pub(super) path: String,
    pub(super) kind: JobKind,
    pub(super) practice: String,
    pub(super) wanted: WantedProbe,
}

/// One analysis of a clip's file.
struct Run {
    id: u64,
    /// By the page that asked for it last.
    asked: Asked,
    /// The file it reads.
    file: FileStamp,
    /// When it was seen to be left behind, on the cache budget's clock.
    left: Option<u64>,
    /// It was told to end.
    stopped: bool,
    ended: Ended,
}

/// What a run gave, for the pages that took it up; `None` if it was lost.
type Ended = Arc<OnceLock<Option<JobDone>>>;

impl Runs {
    fn get(&mut self, id: u64) -> Option<&mut Run> {
        self.all.iter_mut().find(|r| r.id == id)
    }
}

/// Takes its run off the list as it ends, however it does.
struct OnTheList<'a> {
    running: &'a Running,
    id: u64,
    ended: Ended,
}

impl Drop for OnTheList<'_> {
    fn drop(&mut self) {
        let mut runs = lock(&self.running.runs);
        let _ = self.ended.set(None);
        runs.all.retain(|r| r.id != self.id);
        self.running.changed.notify_all();
    }
}

impl FinishedAnalyses {
    /// Job `id`: has `compute` analyze the `file` that is at the path `asked`
    /// names for as long as what it is handed says that it goes on, which can
    /// take its time to answer. If a page that was left has the same analysis
    /// running, that one's outcome is waited for instead.
    pub(super) fn compute(
        &self,
        id: u64,
        asked: Asked,
        file: FileStamp,
        compute: impl FnOnce(&dyn Fn() -> bool) -> JobDone,
    ) -> JobDone {
        let run = match self.begin(asked, file) {
            Ok(run) => run,
            Err(done) => return JobDone { id, ..done },
        };
        let done = compute(&|| self.goes_on(run.id));
        let mut runs = lock(&self.running.runs);
        // Under the lock, which `stop` takes before anything is dropped of
        // the file: nothing of it lands after.
        if let Some(run) = runs.get(run.id) {
            if !run.stopped && run.asked.wanted.is_left() {
                self.land(run, &done);
            }
        }
        let _ = run.ended.set(Some(done.clone()));
        drop(runs);
        done
    }

    /// Gives a file that is being written to [`STILL_WRITTEN`] to be all
    /// there, unless what is `wanted` of it is not to be made any more.
    pub(super) fn let_settle(&self, wanted: &WantedProbe) {
        let begun = Instant::now();
        let mut runs = lock(&self.running.runs);
        while !runs.quitting && (wanted.is_wanted() || wanted.is_left()) {
            let left = STILL_WRITTEN.saturating_sub(begun.elapsed());
            if left.is_zero() {
                return;
            }
            let waited = self
                .running
                .changed
                .wait_timeout(runs, left.min(LOOK_AGAIN));
            runs = waited.unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Puts a run for `asked` on the list; `Err` with what one left behind
    /// gave, or is waited for to give.
    fn begin(&self, asked: Asked, file: FileStamp) -> Result<OnTheList<'_>, JobDone> {
        let running = &self.running;
        let mut runs = lock(&running.runs);
        loop {
            // Landed since the page asked.
            if let Some(outcome) = self.held(&asked, file) {
                return Err(JobDone {
                    id: 0,
                    outcome,
                    why_none: None,
                    stopped: false,
                    file,
                    changed: Vec::new(),
                });
            }
            let left = runs.all.iter_mut().find(|r| {
                (r.asked.path == asked.path && r.asked.kind == asked.kind && r.file == file)
                    && !r.stopped
                    && r.asked.wanted.is_left()
            });
            let Some(left) = left else {
                break;
            };
            left.asked.wanted = asked.wanted.clone();
            left.asked.practice.clone_from(&asked.practice);
            left.left = None;
            let ended = Arc::clone(&left.ended);
            running.changed.notify_all();
            while ended.get().is_none() {
                runs = running.wait(runs);
            }
            if let Some(Some(done)) = ended.get() {
                return Err(done.clone());
            }
        }
        runs.next_id += 1;
        let id = runs.next_id;
        let ended = Ended::default();
        runs.all.push(Run {
            id,
            asked,
            file,
            left: None,
            stopped: false,
            ended: Arc::clone(&ended),
        });
        Ok(OnTheList { running, id, ended })
    }

    /// Whether run `id` goes on. One left behind waits here for its turn.
    fn goes_on(&self, id: u64) -> bool {
        let running = &self.running;
        let told = self.told(&mut lock(&running.runs), id);
        told.unwrap_or_else(|| {
            running.gate.step_aside(|| {
                let mut runs = lock(&running.runs);
                loop {
                    if let Some(goes_on) = self.told(&mut runs, id) {
                        return goes_on;
                    }
                    let waited = running.changed.wait_timeout(runs, LOOK_AGAIN);
                    runs = waited.unwrap_or_else(PoisonError::into_inner).0;
                }
            })
        })
    }

    /// Whether run `id` goes on; `None` while it waits for its turn.
    fn told(&self, runs: &mut Runs, id: u64) -> Option<bool> {
        let quitting = runs.quitting;
        let behind = runs.all.iter().filter(|r| r.left.is_some() && r.id != id);
        let (others, before) = behind.fold((0, 0), |(all, before), r| {
            (all + 1, before + usize::from(r.id < id))
        });
        let run = runs.get(id)?;
        if !run.stopped && !quitting && run.asked.wanted.is_wanted() {
            run.left = None;
            return Some(true);
        }
        let refused = run.left.is_none() && others >= MOST;
        if run.stopped || quitting || !run.asked.wanted.is_left() || refused {
            run.stopped = true;
            return Some(false);
        }
        run.left.get_or_insert_with(|| self.metrics.budget().now());
        let quiet = !self.running.sounding.load(Ordering::SeqCst);
        (before == 0 && quiet && !self.running.gate.has_others()).then_some(true)
    }

    /// The analysis `asked` for of `file`, if it is kept.
    fn held(&self, asked: &Asked, file: FileStamp) -> Option<Outcome> {
        let path = &asked.path;
        if self.is_of_another(path, file) {
            return None;
        }
        Some(match asked.kind {
            JobKind::Spectrogram => Outcome::Spectrogram(Ok(Some(self.spectrograms.get(path)?))),
            JobKind::Metrics => Outcome::Metrics(Ok(Some(self.metrics.get(path)?))),
            _ => {
                let (spectrogram, metrics) =
                    (self.spectrograms.get(path)?, self.metrics.get(path)?);
                let derived = lock(&self.derived);
                Outcome::Both(Ok(Some(TakeAnalysisBundle {
                    spectrogram: Some(spectrogram),
                    metrics: Some(metrics),
                    ltas: derived.ltas.get(path).cloned(),
                    profile: derived.profile.get(path).cloned(),
                })))
            }
        })
    }

    /// Keeps what a run left behind gave, unless its file has changed since,
    /// or it would take the place of anything used since its page was left:
    /// what the open page shows.
    fn land(&self, run: &Run, done: &JobDone) {
        let path = &run.asked.path;
        if done.file != run.file || run.file.is_none() || self.is_of_another(path, run.file) {
            return;
        }
        let of = match &done.outcome {
            Outcome::Both(Ok(Some(both))) => both.clone(),
            Outcome::Spectrogram(Ok(Some(spectrogram))) => TakeAnalysisBundle {
                spectrogram: Some(Arc::clone(spectrogram)),
                ..TakeAnalysisBundle::default()
            },
            Outcome::Metrics(Ok(Some(metrics))) => TakeAnalysisBundle {
                metrics: Some(Arc::clone(metrics)),
                ..TakeAnalysisBundle::default()
            },
            _ => return,
        };
        let bytes = of.spectrogram.as_deref().map_or(0, spec_bytes)
            + of.metrics.as_deref().map_or(0, metrics_bytes);
        let budget = self.metrics.budget();
        let left = run.left.unwrap_or_else(|| budget.now());
        if bytes > budget.room_since(left) {
            return;
        }
        // Noted as the page asked, but a page opened since forgot the files
        // of which nothing was kept yet.
        self.analyzing(path, run.file, &run.asked.practice);
        self.keep(path, of);
    }

    /// Ends the runs `which` names, whose files or songs are gone.
    fn stop(&self, which: impl Fn(&Asked) -> bool) {
        let mut runs = lock(&self.running.runs);
        for run in runs.all.iter_mut().filter(|r| which(&r.asked)) {
            run.stopped = true;
        }
        self.running.changed.notify_all();
    }

    pub(super) fn stop_of_file(&self, path: &str) {
        self.stop(|of| of.path == path);
    }

    pub(super) fn stop_of_practice(&self, practice: &str) {
        self.stop(|of| of.practice == practice);
    }

    /// Whether something plays or is recorded now: nothing left behind goes
    /// on under it.
    pub fn set_sounding(&self, sounding: bool) {
        if self.running.sounding.swap(sounding, Ordering::SeqCst) && !sounding {
            self.running.changed.notify_all();
        }
    }

    /// Ends every run, as the app exits: the exit waits for its workers.
    pub fn quit(&self) {
        lock(&self.running.runs).quitting = true;
        self.running.changed.notify_all();
    }

    /// Whether anything sounds, and whether the app exits, as it was told
    /// (tests).
    #[cfg(test)]
    pub(crate) fn told_of(&self) -> (bool, bool) {
        let sounding = self.running.sounding.load(Ordering::SeqCst);
        (sounding, lock(&self.running.runs).quitting)
    }

    /// How many analyses go on behind the open page, or wait to (tests).
    #[cfg(test)]
    pub(super) fn left_behind(&self) -> usize {
        let runs = lock(&self.running.runs);
        runs.all.iter().filter(|r| r.left.is_some()).count()
    }
}
