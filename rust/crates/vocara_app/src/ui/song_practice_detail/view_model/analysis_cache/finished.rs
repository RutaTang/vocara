//! The finished analyses, for as long as the app runs.
//!
//! They were the song page's own and went with it: a long take, analyzed for
//! a minute, was analyzed again each time the song was opened. One store,
//! which the services hold, keeps what every page finishes, within the byte
//! budget the app has for analyses. Whatever was used longest ago goes first,
//! so a song that was left makes room for the one that is open.
//!
//! A clip's analysis is kept by the path of its file, and a lane's by the
//! starts and paths of its clips. Neither means anything else in another
//! song: a file is named by its contents or by an id of its own, never one
//! written over another. But one can still change under its name while no page
//! is open to say so (a repair, or a sync that brings back what was damaged).
//! So each is known by its length and time too. They are asked again by the
//! workers that read it ([`FinishedAnalyses::analyzing`]) and as a page first
//! looks at its files ([`AnalysisCache::file_is_now`]), never on the UI
//! thread: a disk that sleeps answers after seconds, one that hangs not at
//! all.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use vocara_model::models::spectrogram::Spectrogram;
use vocara_model::models::voice_metrics::VoiceMetrics;
use vocara_model::util::lru_bytes_cache::{LruBytesBudget, LruBytesCache};

use vocara_services::spectrogram_service::TakeAnalysisBundle;

use super::left_behind::Running;
use super::{agg_bytes, lock, metrics_bytes, spec_bytes, AnalysisCache, Derived, TakeAnalysis};

/// What tells that a file is another than before: its length and when it was
/// written. `None` with no file there.
pub(in super::super) type FileStamp = Option<(u64, SystemTime)>;

/// A file that was analyzed.
struct Analyzed {
    /// The practices whose pages analyzed it, or merged it into a lane.
    practices: Vec<String>,
    /// What the file was then.
    file: FileStamp,
    /// Whether it gave less than an analysis: its lanes have a hole for it.
    failed: bool,
}

/// How soon a file that was written to as it was read is read again: one that
/// is copied there goes on changing until it is all there.
pub(in super::super) const STILL_WRITTEN: Duration = Duration::from_secs(1);

/// The [`FileStamp`] of the file at `path`. For a worker to ask: it waits for
/// the disk.
pub(in super::super) fn file_at(path: &str) -> FileStamp {
    let of = std::fs::metadata(path).ok().filter(|of| of.is_file())?;
    Some((of.len(), of.modified().ok()?))
}

/// How long ago a file must have been written to for it to be as it stays: one
/// that is on its way to its place looks damaged until enough of it is there.
const AS_IT_STAYS: Duration = Duration::from_secs(3);

/// The [`FileStamp`] of the file at `path`, which was `file`, once it has been
/// let alone for [`AS_IT_STAYS`], or as soon as it is another. `wait` waits
/// for [`STILL_WRITTEN`], and gives false if there is no need to.
pub(super) fn as_it_stays(path: &str, file: FileStamp, wait: impl Fn() -> bool) -> FileStamp {
    let is_new = |(_, at): (u64, SystemTime)| at.elapsed().is_ok_and(|ago| ago < AS_IT_STAYS);
    for _ in 0..AS_IT_STAYS.as_secs() / STILL_WRITTEN.as_secs() {
        if !file.is_some_and(is_new) || !wait() {
            break;
        }
        let now = file_at(path);
        if now != file {
            return now;
        }
    }
    file
}

/// See the module docs.
pub struct FinishedAnalyses {
    pub(super) spectrograms: LruBytesCache<Arc<Spectrogram>>,
    pub(super) metrics: LruBytesCache<Arc<VoiceMetrics>>,
    /// Of whole takes of several clips ([`AnalysisCache::aggregate_key_for`]).
    pub(super) lanes: LruBytesCache<TakeAnalysis>,
    /// Up to 18 kHz, for the EQ's display.
    pub(super) eq_spectrograms: LruBytesCache<Arc<Spectrogram>>,
    pub(super) derived: Arc<Mutex<Derived>>,
    /// The files the analyses are of, by path.
    files: Mutex<HashMap<String, Analyzed>>,
    /// The clips' analyses that run, for a page or left behind by one.
    pub(super) running: Running,
}

impl FinishedAnalyses {
    /// A store that charges what it holds to `budget`.
    pub fn new(budget: &LruBytesBudget) -> Self {
        let lanes = LruBytesCache::shared(budget, agg_bytes);
        let spectrograms = LruBytesCache::shared(budget, |s: &Arc<Spectrogram>| spec_bytes(s));
        let metrics = LruBytesCache::shared(budget, |m: &Arc<VoiceMetrics>| metrics_bytes(m));
        let eq_spectrograms = LruBytesCache::shared(budget, |s: &Arc<Spectrogram>| spec_bytes(s));
        let derived = Arc::new(Mutex::new(Derived::default()));
        // Derived results are memoized under the SAME key as the entry they
        // came from, so the budget dropping a source leaves them with no
        // owner: the hooks drop them with it.
        {
            let d = Arc::clone(&derived);
            spectrograms.set_on_evict(Some(move |key: &str| lock(&d).drop_derived(key)));
        }
        {
            let d = Arc::clone(&derived);
            metrics.set_on_evict(Some(move |key: &str| {
                let mut d = lock(&d);
                d.drop_derived(key);
                d.drop_tract(key);
            }));
        }
        // A clip's two halves are one analysis: neither insert evicts the
        // other. Not the EQ display: it follows the clip under the playhead,
        // not the selected one, and pinned with a selected clip's halves it
        // outlived the display on screen.
        metrics.partner_with(&spectrograms);
        {
            let d = Arc::clone(&derived);
            lanes.set_on_evict(Some(move |key: &str| lock(&d).drop_agg_derived(key)));
        }
        FinishedAnalyses {
            spectrograms,
            metrics,
            lanes,
            eq_spectrograms,
            derived,
            files: Mutex::default(),
            running: Running::default(),
        }
    }

    /// Keeps a clip's analysis, or the half of it that `of` has. The pair's
    /// LTAS and voice profile were derived on the analysis worker (see
    /// [`TakeAnalysisBundle`]), so the getters find them memoized instead of
    /// building them on the UI thread. Seeded only while every source is
    /// still resident — an insert here can evict — so a derived memo never
    /// outlives what it was derived from.
    pub(super) fn keep(&self, path: &str, of: TakeAnalysisBundle) {
        if let Some(spectrogram) = of.spectrogram {
            self.spectrograms.insert(path, spectrogram);
        }
        if let Some(metrics) = of.metrics {
            self.metrics.insert(path, metrics);
            // An LTAS read while these were computing was built ungated (see
            // `AnalysisCache::selected_ltas`); drop it so the next read
            // applies the voiced gate.
            lock(&self.derived).ltas.remove(path);
        }
        let spec_held = self.spectrograms.contains_key(path);
        let metrics_held = self.metrics.contains_key(path);
        let mut d = lock(&self.derived);
        if let Some(ltas) = of.ltas.filter(|_| spec_held && metrics_held) {
            d.ltas.insert(path.to_string(), ltas);
        }
        if let Some(profile) = of.profile.filter(|_| metrics_held) {
            d.profile.insert(path.to_string(), profile);
        }
    }

    /// The bytes it charges to the budget (tests/diagnostics).
    pub fn bytes(&self) -> usize {
        self.spectrograms.bytes()
            + self.metrics.bytes()
            + self.lanes.bytes()
            + self.eq_spectrograms.bytes()
    }

    /// Whether what is kept of the file at `path` is of another than `file`,
    /// which is there now.
    pub(super) fn is_of_another(&self, path: &str, file: FileStamp) -> bool {
        lock(&self.files)
            .get(path)
            .is_some_and(|of| of.file != file)
    }

    /// Notes that `practice`'s page is about to analyze the `file` at `path`,
    /// or to merge it into a lane: before it is read, so that a change of the
    /// file meanwhile shows. Gives false, and notes nothing, if what is kept
    /// or being made is of another: nothing is to be put beside that.
    pub(super) fn analyzing(&self, path: &str, file: FileStamp, practice: &str) -> bool {
        let mut files = lock(&self.files);
        let of = files.entry(path.to_string()).or_insert_with(|| Analyzed {
            practices: Vec::new(),
            file,
            failed: false,
        });
        if of.file != file {
            return false;
        }
        if !of.practices.iter().any(|p| p == practice) {
            of.practices.push(practice.to_string());
        }
        true
    }

    /// Notes that the file at `path` could not be analyzed, or not all of it:
    /// the next page tries again, as each did with nothing kept.
    pub(super) fn failed(&self, path: &str) {
        if let Some(of) = lock(&self.files).get_mut(path) {
            of.failed = true;
        }
    }

    /// Whether anything is kept of the file at `path`.
    fn holds(&self, path: &str) -> bool {
        self.spectrograms.contains_key(path)
            || self.metrics.contains_key(path)
            || self.eq_spectrograms.contains_key(path)
            || self.lanes_folding(path).next().is_some()
    }

    fn lanes_folding<'a>(&self, path: &'a str) -> impl Iterator<Item = String> + 'a {
        let keys = self.lanes.keys().into_iter();
        keys.filter(move |key| AnalysisCache::aggregate_folds(key, path))
    }

    /// Drops everything of the file at `path`, and the lanes that play it,
    /// and ends what still reads it. `remove` fires the eviction hook, which
    /// drops the derived memos.
    pub fn forget(&self, path: &str) {
        self.stop_of_file(path);
        self.spectrograms.remove(path);
        self.metrics.remove(path);
        self.eq_spectrograms.remove(path);
        self.forget_lanes(path);
        lock(&self.files).remove(path);
    }

    pub(super) fn forget_lanes(&self, path: &str) {
        for key in self.lanes_folding(path) {
            self.lanes.remove(&key);
        }
    }

    /// Drops what only `practice`'s page analyzed: it was deleted. A file
    /// that another song's page analyzed too stays, but for its lanes, which
    /// do not say whose they are and are merged again in a moment.
    pub fn forget_practice(&self, practice: &str) {
        self.stop_of_practice(practice);
        let mut its = Vec::new();
        for (path, of) in lock(&self.files).iter_mut() {
            let before = of.practices.len();
            of.practices.retain(|p| p != practice);
            if of.practices.len() < before {
                its.push((path.clone(), of.practices.is_empty()));
            }
        }
        for (path, alone) in its {
            if alone {
                self.forget(&path);
            } else {
                self.forget_lanes(&path);
            }
        }
    }

    /// Drops what is of a file that could not be analyzed.
    pub(super) fn drop_failed(&self) {
        let mut failed = Vec::new();
        // Of the others, the budget let everything go.
        lock(&self.files).retain(|path, _| self.holds(path));
        for (path, of) in lock(&self.files).iter() {
            if of.failed {
                failed.push(path.clone());
            }
        }
        for path in failed {
            self.forget(&path);
        }
    }
}
