//! Loading, saving and freshness: the load (with its landing grace and the
//! catch-up behind a stuck save), the save chain, the remote-applied reload,
//! and the adoption rules every read and write goes through.

use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use vocara_model::models::audio_track::AudioClip;
use vocara_model::models::song_practice::SongPractice;
use vocara_services::graph_audio_playback_service::SyncError;
use vocara_services::recording_finalizer::{Hold, Importing, Landing};
use vocara_store::error::Unwritable;
use vocara_store::sync::sync_hashes::Loaded;

use super::super::interpretations_controller::VersionsOp;
use super::super::recording_controller::RecordingOp;
use super::edits::{EditStep, EmptyTake, TakeBack};
use super::jobs::{Failure, Output};
use super::lyrics::LyricsThen;
use super::{Call, Effect, JobKind, SongPracticeDetailViewModel, SETTINGS_UNREAD};
use crate::ui::core::widgets::trouble_notice::reason;

/// How long a reopen waits for what the last screen on this practice left
/// landing before it opens on the store as it is (see `start_load`).
const LANDING_GRACE: Duration = Duration::from_millis(300);

/// What the page says of a save that failed.
const NOT_SAVED: &str = "Couldn\u{2019}t save your changes.";

/// What a job's result resumes.
pub(in super::super) enum Pending {
    Probe,
    LoadGrace,
    LoadRead,
    CatchUpSettled,
    CatchUpRead,
    Reload {
        epoch: u64,
        before: Arc<SongPractice>,
        then: ReloadThen,
    },
    /// The running save's current stage.
    Save,
    Resync(ResyncThen),
    Edit(Box<EditStep>),
    Export,
    Techniques(Call),
    TechniqueNames(Call),
    LyricsFile {
        call: Call,
        lrc: bool,
    },
    /// A look at the song's files.
    Files,
    /// The waveforms of files that changed.
    FileWaveforms,
}

/// What a remote-applied reload's end resumes.
pub(in super::super) enum ReloadThen {
    Nothing,
    /// The catch-up that fell back to it (the gate was taken) is done.
    CatchUpDone,
    /// Of the song's files, these are gone, or some that were are back.
    Files(Vec<String>),
}

/// What a resync's end resumes (Dart's `await mixer.resyncPlayback()`).
pub(in super::super) enum ResyncThen {
    Recording(RecordingOp),
    Versions(VersionsOp),
    Load,
    CatchUp,
    Reload(ReloadThen),
    Edit(Box<EditStep>),
}

/// The catch-up behind a stuck save (see `start_catch_up`).
pub(in super::super) struct CatchUp {
    /// Whether it holds the busy gate (unlisted).
    guarded: bool,
    settled: bool,
    adopted: bool,
    /// How far the imports it waits for were when last looked at.
    pub(super) imports: Option<Importing>,
}

/// What a save persists and how (the three bodies Dart queued).
pub(in super::super) enum SaveKind {
    /// `_doSave`.
    Practice,
    /// `_writeLyrics()`.
    Lyrics,
    /// The separation's `_doSave`, taken back inside the save when it did
    /// not land.
    Separation(Box<TakeBack>),
}

/// What a save's caller does with its answer (the code after Dart's
/// `await _save()`).
pub(in super::super) enum SaveThen {
    Nothing,
    Recording(RecordingOp),
    Versions(VersionsOp),
    Lyrics(LyricsThen),
    EmptyTake(Box<EmptyTake>),
    /// A note's text was written: the call to answer, the take and the note.
    Note(Call, (String, String)),
    Edit(Box<EditStep>),
    CommitMove,
}

/// A save queued behind the one running, holding the quit and listed as
/// landing from the moment it was queued: an edit already made in the UI
/// must not be lost to a Cmd+Q that exits between the edit and its commit,
/// and a screen reopened on the practice meanwhile must wait for it.
pub(in super::super) struct QueuedSave {
    kind: SaveKind,
    then: SaveThen,
    /// The edits whose own save failed ahead of this one, which sends them
    /// too: what they hear is what becomes of this one.
    handed: Vec<EditStep>,
    /// See [`RunningSave::fate`].
    fate: Option<bool>,
    landing: Landing,
    hold: Hold,
}

/// Where the running save waits.
enum Stage {
    Writing,
    /// `_catchUpOnStore`'s read, for the model as adopted.
    CatchingUp {
        adopted: Option<Arc<SongPractice>>,
        sent_hashes: Option<IndexMap<String, String>>,
    },
    /// The failed write's re-read of the disk.
    Reverting,
    /// `_doSave`'s closing resync.
    Tail,
    /// `_writeLyrics`'s resync after a merge, before its end.
    LyricsResync,
    /// `_writeLyrics`'s resync after a revert, before its toast and end.
    LyricsRevertResync,
}

/// The save in flight.
pub(in super::super) struct RunningSave {
    kind: SaveKind,
    then: SaveThen,
    handed: Vec<EditStep>,
    /// What a save ahead of it made of the change it was asked to store,
    /// whatever becomes of its own write: `true`, stored; `false`, reverted.
    /// A save sends the model as it is when it runs, so with it the changes
    /// of the saves then queued. Failing, its revert throws those away, and
    /// the next one stores a model without them, which is no success to its
    /// caller. (Dart asked only for the lyrics: `await _writeLyrics() &&
    /// _reverts == reverts`.) Landing, it has them in the store, where the
    /// revert of a later one leaves them: told that it failed, an extracted
    /// backing track was taken off the page and stayed in the library.
    fate: Option<bool>,
    /// How many of the queued saves have their change in what it sends.
    ahead: usize,
    /// It failed, and the save queued behind it holds the same model.
    carried: bool,
    landing: Landing,
    hold: Hold,
    sent: Arc<SongPractice>,
    /// What went to the store of `sent` (`Core::to_send`): the base of a
    /// save queued behind this one, when the model moved on meanwhile.
    wire: Arc<SongPractice>,
    stage: Stage,
    ok: bool,
    /// Why its write failed, when nothing can be written to the library.
    unwritable: Option<Unwritable>,
    /// How often its write was made again (see [`SAVE_RETRIES`]).
    retries: usize,
}

impl RunningSave {
    /// Whether its caller, an edit, is to hear of the save queued behind it
    /// instead. Not a separation, which is taken back out of the model the
    /// next save sends, and not one whose fate is known.
    fn hands_on(&self) -> bool {
        self.carried
            && self.fate.is_none()
            && matches!(self.kind, SaveKind::Practice)
            && matches!(self.then, SaveThen::Edit(_))
    }
}

/// How long after a failed write of a closed page the next one is made, for
/// as many as there are: nobody is left to make the edit again, and the
/// store may be busy only for a moment. Short enough together for a quit to
/// wait for them.
const SAVE_RETRIES: [Duration; 2] = [Duration::from_millis(500), Duration::from_millis(1500)];

fn loaded_of(output: Output) -> Result<Loaded<SongPractice>, String> {
    match output {
        Output::Loaded(r) | Output::Saved(r) | Output::Opened(r, _, _) => r,
        Output::Panicked(m) => Err(m),
        _ => Err("unexpected job output".into()),
    }
}

fn synced_of(output: Output) -> Result<(), SyncError> {
    match output {
        Output::Synced(r) => r,
        Output::Panicked(m) => Err(SyncError::Panicked(m)),
        _ => Err(SyncError::Panicked("unexpected job output".into())),
    }
}

/// Every clip of `p`: its backings' and its takes'.
fn clips_of(p: &SongPractice) -> Vec<&AudioClip> {
    let mut out = Vec::new();
    if let Some(a) = &p.accompaniment {
        out.extend(a.clips.iter());
    }
    if let Some(r) = &p.reference {
        out.extend(r.clips.iter());
    }
    for t in &p.vocal_tracks {
        out.extend(t.clips.iter());
    }
    out
}

/// Whether a clip `from` holds sits at another path in `to` — a re-read
/// re-keying its lane's analysis (see `adopt_loaded`). Only then are the
/// folded-out lanes refreshed: refreshing on every save recomputed lanes the
/// analysis budget had evicted, a full decode per fader release.
fn clip_paths_moved(from: Option<&SongPractice>, to: &SongPractice) -> bool {
    let Some(from) = from else {
        return false;
    };
    let paths: std::collections::HashMap<&str, &str> = clips_of(from)
        .into_iter()
        .map(|c| (c.id.as_str(), c.audio_file_path.as_str()))
        .collect();
    clips_of(to).into_iter().any(|c| {
        paths
            .get(c.id.as_str())
            .is_some_and(|was| *was != c.audio_file_path)
    })
}

/// Whether a re-read `to` lost content `from` held, as a delete on another
/// device does: what the practice holds reaches less far
/// ([`SongPractice::timeline_extent_ms`]), and a clip went, what came in its
/// place (if anything) holding other audio, or a note, a technique marker
/// or a timed lyric line that reached past the new end went. Only then is
/// the timeline fitted as a delete here fits it. A split or a merge there
/// replaces the clips it takes with new ones over the same audio, measured
/// again from their files (a split's halves can end a millisecond short,
/// and a merge closes the gap between its two takes); a move keeps every
/// clip, note and marker, and a lyric line tapped earlier is the same line.
/// None of them is a delete, and counted as one, the room a move here left
/// past the content was gone, where a move never shrinks the timeline. A
/// delete and a new take there that one reload brings are still a delete:
/// the take holds other audio. Marks deleted there past the audio left the
/// page over nothing, where the same delete here fits it.
fn lost_content(from: &SongPractice, to: &SongPractice) -> bool {
    fn ids(p: &SongPractice) -> std::collections::HashSet<&str> {
        clips_of(p).into_iter().map(|c| c.id.as_str()).collect()
    }
    /// The clips of `p` that `other` lacks: how many, and how long in all.
    fn only_in(p: &SongPractice, other: &std::collections::HashSet<&str>) -> (i64, i64) {
        clips_of(p)
            .into_iter()
            .filter(|c| !other.contains(c.id.as_str()))
            .fold((0, 0), |(n, ms), c| (n + 1, ms + c.duration_ms))
    }
    let end = to.timeline_extent_ms();
    if end >= from.timeline_extent_ms() {
        return false;
    }
    let (had, has) = (ids(from), ids(to));
    let (went, went_ms) = only_in(from, &has);
    let (came, came_ms) = only_in(to, &had);
    // Each clip measured again from its file can be a millisecond off. A
    // clip an earlier build measured (every Dart-era clip) holds its length
    // on the waveform's 10 ms grid, short of its audio by as much as
    // `exact_duration_ms` accepts (20 ms), and nothing measures it again:
    // the clips a split or a merge makes from it, measured exactly, hold
    // that much more, and those an earlier build's split or merge makes,
    // measured on the grid, that much less. A split takes one clip into
    // more, a merge more into one: a clip replaced by as many new ones
    // holding as much audio is a delete and a duplicate there (of a take as
    // long as the one deleted), which counted as the same audio was never
    // fitted.
    let grown = came_ms - went_ms;
    let same_audio = went != came && -(20 * came + went) <= grown && grown <= 20 * went + came;
    (went > 0 && !same_audio) || marks_went_past(from, to, end)
}

/// Whether a note, a technique marker or a timed lyric line `from` holds
/// that reached past `end` is gone from `to`: the note or marker (by its
/// id), the lyric line or its time. A line keeps its place and its words
/// when it is tapped to another time, which is a move.
fn marks_went_past(from: &SongPractice, to: &SongPractice, end: i64) -> bool {
    /// Each note's and technique marker's id and where it ends.
    fn marks(p: &SongPractice) -> impl Iterator<Item = (&str, i64)> {
        p.accompaniment
            .iter()
            .chain(p.reference.iter())
            .chain(p.vocal_tracks.iter())
            .flat_map(|t| {
                let notes = t
                    .notes
                    .iter()
                    .map(|n| (n.id.as_str(), n.position_ms, n.end_ms));
                let markers = t
                    .technique_markers
                    .iter()
                    .map(|m| (m.id.as_str(), m.position_ms, m.end_ms));
                notes.chain(markers)
            })
            .map(|(id, at, until)| (id, until.map_or(at, |e| e.max(at))))
    }
    let kept: std::collections::HashSet<&str> = marks(to).map(|(id, _)| id).collect();
    let mark_went = marks(from).any(|(id, until)| until > end && !kept.contains(id));
    let line_went = from.lyrics.iter().enumerate().any(|(i, line)| {
        line.time_ms.is_some_and(|t| t > end)
            && !to
                .lyrics
                .get(i)
                .is_some_and(|l| l.text == line.text && l.time_ms.is_some())
    });
    mark_went || line_went
}

impl SongPracticeDetailViewModel {
    // --- Jobs ------------------------------------------------------------------------

    /// A job's result: the rest of the Dart function that awaited it.
    #[must_use]
    pub fn job_done(&mut self, done: super::JobDone) -> Vec<super::Effect> {
        let Some(pending) = self.c.pending.remove(&done.id) else {
            return self.finish();
        };
        let output = done.output;
        match pending {
            Pending::Probe => {
                if let Output::Available(available) = output {
                    self.c.separation_available = available;
                }
                self.c.notify();
            }
            Pending::LoadGrace => {
                let settled = matches!(output, Output::Settled(true));
                if !settled {
                    self.start_catch_up();
                }
                self.load_read();
            }
            Pending::LoadRead => {
                if let Output::Opened(_, Some(kept), _) = &output {
                    // Before the load settles the marks, which checks each
                    // kept decision against the practice as read.
                    self.c.clip_owners.restore(kept);
                }
                let view = match &output {
                    Output::Opened(_, _, view) => view.clone(),
                    _ => None,
                };
                self.load_landed(loaded_of(output));
                // Against the practice as read: what is gone is left out.
                self.restore_view_state(view.as_ref());
            }
            // The files it waits for have moved on: said, and waited for on.
            Pending::CatchUpSettled
                if matches!(output, Output::Settled(false)) && !self.c.disposed =>
            {
                self.c.notify();
                self.await_landing();
            }
            Pending::CatchUpSettled => {
                if let Some(cu) = self.c.catch_up.as_mut() {
                    cu.settled = true;
                }
                self.catch_up_ready();
            }
            Pending::CatchUpRead => match loaded_of(output) {
                Ok(loaded) if !self.c.disposed => {
                    self.adopt_loaded(loaded);
                    self.resync(ResyncThen::CatchUp);
                }
                _ => self.end_catch_up(Ok(())),
            },
            Pending::Reload {
                epoch,
                before,
                then,
            } => self.reload_landed(epoch, &before, loaded_of(output), then),
            Pending::Save => self.save_step(output),
            Pending::Resync(then) => self.resynced(then, synced_of(output)),
            Pending::Edit(step) => self.edit_job_done(*step, output),
            Pending::Export => {
                match output {
                    Output::Exported(Ok(Some(said))) => self.c.toast(&said),
                    // A copy to a slow drive can fail once the page is closed.
                    Output::Exported(Err(why)) => self.c.failed(&why),
                    _ => {}
                }
            }
            Pending::Techniques(call) => {
                let techniques = match output {
                    Output::Techniques(list) => list,
                    _ => None,
                };
                self.c.reply(super::Reply::Techniques { call, techniques });
            }
            Pending::TechniqueNames(call) => {
                let names = match output {
                    Output::TechniqueNames(names) => names,
                    _ => None,
                };
                self.c.reply(super::Reply::TechniqueNames { call, names });
            }
            Pending::LyricsFile { call, lrc } => self.lyrics_file_read(call, lrc, output),
            Pending::Files => self.looked(output),
            Pending::FileWaveforms => self.file_waveforms_made(output),
        }
        self.finish()
    }

    /// Queues the engine sync to the model now (`mixer.resyncPlayback()`)
    /// and waits for it off the UI thread.
    pub(super) fn resync(&mut self, then: ResyncThen) {
        let pending = self.mixer_call(|m, h| m.resync_playback(h));
        self.c.job(JobKind::Sync, Pending::Resync(then), move || {
            Output::Synced(pending.wait())
        });
    }

    fn resynced(&mut self, then: ResyncThen, result: Result<(), SyncError>) {
        match then {
            ResyncThen::Recording(op) => {
                self.recording_call(|r, h| r.resynced(op, result, h));
            }
            ResyncThen::Versions(op) => {
                // A failed sync threw out of Dart's await; the controller
                // carries on as its continuation would not have: it is told
                // the resync is done either way.
                self.versions_apply(|v, _| v.resynced(op));
            }
            ResyncThen::Load => {
                self.c.notify();
                self.load_finished(result.map_err(|e| e.to_string()));
            }
            ResyncThen::CatchUp => self.end_catch_up(result.map_err(|e| Failure::from_sync(&e))),
            ResyncThen::Reload(then) => {
                self.c.notify();
                self.reload_done(then);
            }
            ResyncThen::Edit(step) => {
                self.edit_resynced(*step, result.map_err(|e| Failure::from_sync(&e)));
            }
        }
    }

    // --- Loading ---------------------------------------------------------------------

    /// Dart's `_load`. A take stopped, or an edit made, just before the last
    /// screen on this practice closed may still be landing (its finalize or
    /// save outlives that screen). A short grace covers an ordinary save;
    /// past it the screen opens on what the store holds now, but catches up
    /// before it takes an edit (see `start_catch_up`) — waiting it all out
    /// held every reopen behind a slow save on a loading spinner.
    pub(super) fn start_load(&mut self) {
        self.c.load_running = true;
        self.c.load_error = None;
        if self.c.finalizer.is_landing(&self.c.practice_id) {
            let finalizer = Arc::clone(&self.c.finalizer);
            let id = self.c.practice_id.clone();
            self.c.job(JobKind::Landing, Pending::LoadGrace, move || {
                Output::Settled(finalizer.settled_within(&id, LANDING_GRACE))
            });
        } else {
            self.load_read();
        }
    }

    /// Load through the base-hash path: the hashes captured here are what
    /// every later save three-way merges against. Which clip each note
    /// belongs to, as this device last left it, is read with it.
    fn load_read(&mut self) {
        let repo = Arc::clone(&self.c.repository);
        let owners = Arc::clone(&self.c.note_owners);
        let id = self.c.practice_id.clone();
        self.c.job(JobKind::Load, Pending::LoadRead, move || {
            let loaded = repo.load_practice(&id).map_err(|e| match e.unread() {
                true => SETTINGS_UNREAD.to_string(),
                false => e.to_string(),
            });
            Output::Opened(loaded, owners.read(&id), owners.read_view(&id))
        });
    }

    fn load_landed(&mut self, loaded: Result<Loaded<SongPractice>, String>) {
        let loaded = match loaded {
            Ok(loaded) => loaded,
            Err(e) => {
                self.catch_up_adopted();
                self.load_finished(Err(e));
                return;
            }
        };
        let vocal_tracks = loaded.aggregate.vocal_tracks.clone();
        self.c.lyrics_unread = loaded.lyrics_unread;
        self.adopt_loaded(loaded);
        self.catch_up_adopted();
        // Render the workspace as soon as the project DATA is ready (tracks +
        // cached waveforms), so there is no blank loading screen; the audio
        // engine sync below continues in the background.
        self.c.notify();
        // Compile-time demo/screenshot hooks (see AppConfig).
        self.analysis_call(|a, h| a.apply_demo_hooks(&vocal_tracks, h));
        self.resync(ResyncThen::Load);
    }

    /// The load command's end: a remote change that landed while it read is
    /// owed now (the command notified as it finished, its running flag
    /// already clear).
    fn load_finished(&mut self, outcome: Result<(), String>) {
        self.c.load_running = false;
        self.c.load_error = outcome.err();
        self.c.notify();
        if self.c.missed_remote {
            self.c.missed_remote = false;
            self.reload_if_unchanged(ReloadThen::Nothing);
        }
    }

    /// Holds the busy gate from now until what is landing on this practice
    /// has settled — however long that takes — then re-reads and adopts the
    /// store, once the first read was adopted. Every save merges against
    /// what the screen read, and the merge settles a row both sides changed
    /// wholesale: an edit made on the read from before the landing save lost
    /// either itself or the landed change.
    fn start_catch_up(&mut self) {
        self.c.catching_up = true;
        // A fresh screen's gate is free; if anything held it, the guarded
        // reload stays out of that work's way. Unlisted: it waits for
        // everything landing on this practice, itself included if it were
        // listed.
        let guarded = self.c.gate.run_unwrapped(|| Ok(())).is_some();
        if guarded {
            self.c.gate_unlisted = true;
            self.c.notify();
        }
        self.c.catch_up = Some(CatchUp {
            guarded,
            settled: false,
            adopted: false,
            imports: None,
        });
        self.await_landing();
    }

    /// Waits until what is landing on this practice has settled, or the
    /// imports among it are at another file.
    fn await_landing(&mut self) {
        let finalizer = Arc::clone(&self.c.finalizer);
        let id = self.c.practice_id.clone();
        let seen = finalizer.importing(&id);
        if let Some(cu) = self.c.catch_up.as_mut() {
            cu.imports = seen;
        }
        self.c
            .job(JobKind::Landing, Pending::CatchUpSettled, move || {
                Output::Settled(finalizer.settled_or_importing(&id, seen))
            });
    }

    /// The first read was adopted (or failed): the catch-up may go on.
    fn catch_up_adopted(&mut self) {
        let Some(cu) = self.c.catch_up.as_mut() else {
            return;
        };
        cu.adopted = true;
        self.catch_up_ready();
    }

    fn catch_up_ready(&mut self) {
        let Some(cu) = self.c.catch_up.as_ref() else {
            return;
        };
        if !(cu.settled && cu.adopted) {
            return;
        }
        if cu.guarded {
            if self.c.disposed || self.c.practice.is_none() {
                self.end_catch_up(Ok(()));
                return;
            }
            let repo = Arc::clone(&self.c.repository);
            let id = self.c.practice_id.clone();
            self.c.job(JobKind::Load, Pending::CatchUpRead, move || {
                Output::Loaded(repo.load_practice(&id).map_err(|e| e.to_string()))
            });
        } else {
            self.reload_if_unchanged(ReloadThen::CatchUpDone);
        }
    }

    fn end_catch_up(&mut self, outcome: Result<(), Failure>) {
        let guarded = self.c.catch_up.as_ref().is_some_and(|cu| cu.guarded);
        if guarded {
            if let Some(f) = self.c.end_gate(outcome) {
                self.c.toast(&f.friendly());
            }
        }
        self.c.catch_up = None;
        self.c.catching_up = false;
        self.c.notify();
    }

    // --- Remote-applied reload ---------------------------------------------------------

    /// Re-reads the practice and adopts it unless anything is in flight or
    /// the model changed meanwhile — the freshness reload shared by a remote
    /// apply and a save that landed after this screen opened (see the load).
    pub(super) fn reload_if_unchanged(&mut self, then: ReloadThen) {
        if self.c.disposed {
            return self.reload_done(then);
        }
        if self.c.practice.is_none() || self.c.load_running {
            // Owed after the load (see load_finished): dropped, a change
            // landing after the first read stayed invisible until the next
            // save re-read.
            self.c.missed_remote = true;
            return self.reload_done(then);
        }
        if self.busy() || self.is_recording() || self.is_separating() || self.c.saving {
            return self.reload_done(then);
        }
        // A change not saved yet (a fader held still, a save still queued):
        // read over with the store, the control snapped back and its release
        // saved the old value. Skip — that change's own save merges the
        // remote one and re-reads. The page is unchanged iff its practice is
        // `persisted` (see `Core::persisted`): a timeline the view changed
        // alone is no change, or a fit or a growth skipped every remote
        // change until the next save here wrote over it.
        let (Some(current), Some(persisted)) = (&self.c.practice, &self.c.persisted) else {
            return self.reload_done(then);
        };
        if !Arc::ptr_eq(current, persisted) {
            return self.reload_done(then);
        }
        self.c.reload_epoch += 1;
        let epoch = self.c.reload_epoch;
        let before = Arc::clone(current);
        let repo = Arc::clone(&self.c.repository);
        let id = self.c.practice_id.clone();
        self.c.job(
            JobKind::Load,
            Pending::Reload {
                epoch,
                before,
                then,
            },
            move || Output::Loaded(repo.load_practice(&id).map_err(|e| e.to_string())),
        );
    }

    fn reload_landed(
        &mut self,
        epoch: u64,
        before: &Arc<SongPractice>,
        loaded: Result<Loaded<SongPractice>, String>,
        then: ReloadThen,
    ) {
        if self.c.disposed || epoch != self.c.reload_epoch {
            return self.reload_done(then);
        }
        if self.busy() || self.is_recording() || self.is_separating() || self.c.saving {
            return self.reload_done(then);
        }
        // The same for a live edit (fader/pan ticks, clip drags, FX knobs)
        // made during the read: it changes the model without saving or
        // bumping the epoch.
        if !self.c.is_current(before) {
            return self.reload_done(then);
        }
        let Ok(loaded) = loaded else {
            // Deleted remotely (or unreadable): keep showing the current
            // state. A later save aborts safely on the tombstoned parent;
            // navigation-on-remote-delete is deliberately out of scope here.
            return match then {
                // Nor is it read again for those files.
                ReloadThen::Files(gone) => self.files.give_up(gone),
                then => self.reload_done(then),
            };
        };
        self.adopt_loaded(loaded);
        let then = match then {
            ReloadThen::Files(gone) => {
                self.files_read_again(gone);
                ReloadThen::Nothing
            }
            then => then,
        };
        self.resync(ResyncThen::Reload(then));
    }

    fn reload_done(&mut self, then: ReloadThen) {
        match then {
            ReloadThen::Nothing => {}
            // It was not read again, for something else came first.
            ReloadThen::Files(_) => self.files.look_again(),
            ReloadThen::CatchUpDone => {
                self.c.catch_up = None;
                self.c.catching_up = false;
                self.c.notify();
            }
        }
    }

    // --- Adoption --------------------------------------------------------------------

    /// Adopts a freshly-read aggregate as the live model: the base hashes
    /// the next save merges against, plus every normalization the model
    /// needs before anything reads it.
    ///
    /// Shared by the load and the remote-applied reload precisely so the two
    /// can't drift. They HAD drifted: the reload skipped the timeline (a
    /// take that arrived from another device could sit past the end of the
    /// local timeline — invisible and unplayable until the next save re-grew
    /// it) and skipped the analysis refresh (the dock is push-based, so it
    /// kept painting the previous subject's spectrogram, or nothing at all
    /// when the selection moved because the selected take was deleted
    /// remotely).
    pub(super) fn adopt_loaded(&mut self, mut loaded: Loaded<SongPractice>) {
        loaded.aggregate = self.c.as_drawn(loaded.aggregate);
        let before = self.c.practice.clone();
        let moved = clip_paths_moved(before.as_deref(), &loaded.aggregate);
        let lost = before
            .as_deref()
            .is_some_and(|held| lost_content(held, &loaded.aggregate));
        let next = match before.as_deref() {
            None => loaded.aggregate,
            Some(held) => loaded.aggregate.sharing(held),
        };
        self.c.set_practice(next);
        self.c.row_base = self.c.practice.clone();
        self.c.base_hashes = loaded.base_hashes;
        // Marks loaded for the first time belong where they lie.
        self.c.settle_clip_owners();
        if before.is_none()
            && self
                .c
                .practice
                .as_deref()
                .is_some_and(SongPractice::opens_on_original)
        {
            self.mixer.set_play_reference_silently(true);
        }
        let play_reference = self.mixer.play_reference();
        self.c.ensure_selection(play_reference);
        // The timeline is this screen's (see `Core::ensure_timeline`): an
        // opening's fits what the practice holds; a re-read keeps the one
        // on screen, fitted as a local delete fits it when a clip was
        // deleted on another device. Taken from the row as it came, a
        // delete there left the playhead past the new end, undrawn, and
        // the time readout past the length.
        match before.as_deref() {
            None => self.c.open_timeline(),
            Some(held) => {
                self.c.keep_timeline(held.timeline_duration_ms);
                if lost {
                    self.fit_timeline_after_delete();
                }
            }
        }
        self.c.persisted = self.c.practice.clone();
        self.files_named();
        self.ensure_loop_range();
        if self.shows_selected_analysis() {
            self.ensure_selected_spectrogram();
        }
        // A re-read can move a clip to another path (a synced clip's bytes
        // landed: its `asset://` ref became the pool path), which re-keys its
        // lane's analysis; folded-out lanes compute only when pushed, and sat
        // blank.
        if moved {
            self.analysis_call(|a, h| a.refresh_expanded_lanes(h));
        }
        self.look_at_new_files();
    }

    /// What a save landing after the screen closed still owes the saves
    /// queued behind it: the fresh base (and, for the model it held, the
    /// re-read). They run on — they hold the model the user left with — and
    /// against the stale base the store's skip rules read a change undone
    /// since (an unmute after a mute, a note added then deleted) as
    /// unchanged, and dropped it. Only the fields: nothing on screen is left
    /// to refresh.
    fn adopt_saved_base(&mut self, sent: &Arc<SongPractice>, saved: Loaded<SongPractice>) {
        if self.c.is_current(sent) {
            self.c.set_practice(saved.aggregate.sharing(sent));
            self.c.row_base = self.c.practice.clone();
            self.c.keep_timeline(sent.timeline_duration_ms);
            self.c.persisted = self.c.practice.clone();
            self.c.base_hashes = saved.base_hashes;
        } else {
            self.adopt_sent_base(saved);
        }
    }

    /// The base of a save queued behind the running one, whose model is
    /// newer than what the running one sent: what that one sent, its
    /// practice row as it went to the store (see `adopt_saved`).
    fn adopt_sent_base(&mut self, saved: Loaded<SongPractice>) {
        match saved.sent_hashes {
            Some(sent_hashes) => {
                self.c.row_base = self.c.running_save.as_ref().map(|r| Arc::clone(&r.wire));
                self.c.base_hashes = sent_hashes;
            }
            None => {
                self.c.row_base = Some(Arc::new(saved.aggregate));
                self.c.base_hashes = saved.base_hashes;
            }
        }
    }

    /// Takes in a successful save of `sent`. Adopts the re-read aggregate and
    /// its fresh base only if no caller mutated the model while the write was
    /// in flight. Otherwise the save queued behind this one carries the newer
    /// model — overwriting it would silently drop that edit — and its base
    /// must be the state that model derives from: what this save SENT, not
    /// the re-read store. The re-read includes rows the three-way rules kept
    /// from concurrent writers that the newer model has never seen, and
    /// merging against it would make the queued save tombstone a remote
    /// insert, revert a remote edit and resurrect a remote delete.
    fn adopt_saved(&mut self, sent: &Arc<SongPractice>, mut saved: Loaded<SongPractice>) {
        if self.c.is_current(sent) {
            saved.aggregate = self.c.as_drawn(saved.aggregate);
            let moved = clip_paths_moved(Some(sent), &saved.aggregate);
            // What the re-read reproduces keeps the objects it was sent as
            // (see SongPractice::sharing).
            let lost = lost_content(sent, &saved.aggregate);
            self.c.set_practice(saved.aggregate.sharing(sent));
            self.c.row_base = self.c.practice.clone();
            self.c.base_hashes = saved.base_hashes;
            // The re-read carries the row's timeline, and can hold content
            // past the end of this screen's (a take from another device,
            // merged in) or lack a clip deleted there (see adopt_loaded).
            self.c.keep_timeline(sent.timeline_duration_ms);
            if lost {
                self.fit_timeline_after_delete();
            }
            self.c.persisted = self.c.practice.clone();
            self.files_named();
            // The re-read may move clips to other paths (see adopt_loaded),
            // re-keying their analysis: the dock and inspector look it up by
            // path, and sat blank on a take whose clip moved after its own
            // save.
            if moved {
                if self.shows_selected_analysis() {
                    self.ensure_selected_spectrogram();
                }
                self.analysis_call(|a, h| a.refresh_expanded_lanes(h));
            }
            self.look_at_new_files();
        } else {
            self.adopt_sent_base(saved);
        }
    }

    /// Takes the disk's model back after a failed write. When that changes
    /// the lyrics, the sync cursor re-seeds on the disk's: on the first line
    /// still untimed there from `unsaved_from` on (a lost tap, or the first
    /// line a lost clear or import had made untimed).
    pub(super) fn revert_to(&mut self, mut reloaded: Loaded<SongPractice>) {
        reloaded.aggregate = self.c.as_drawn(reloaded.aggregate);
        let before = self.c.lyrics().to_vec();
        for q in &mut self.c.save_queue {
            q.fate.get_or_insert(false);
        }
        let timeline = self.c.practice.as_deref().map(|p| p.timeline_duration_ms);
        let next = match self.c.practice.as_deref() {
            None => reloaded.aggregate,
            Some(held) => reloaded.aggregate.sharing(held),
        };
        self.c.set_practice(next);
        self.c.row_base = self.c.practice.clone();
        self.c.base_hashes = reloaded.base_hashes;
        // This screen's timeline, grown to what the disk holds: the stored
        // one need not cover the content (a recovered or synced take past
        // it), and taken from the disk it shrank back on a failed save's
        // revert, the take cut off at the right edge.
        match timeline {
            Some(ms) => self.c.keep_timeline(ms),
            None => self.c.open_timeline(),
        }
        self.c.persisted = self.c.practice.clone();
        self.files_named();
        // Nothing unsaved after it, the lines unchanged or not: kept set, an
        // unchanged Save wrote again, and a failing write toasted a failure
        // over text already on disk.
        let unsaved = self.c.unsaved_from.take();
        if before == self.c.lyrics() {
            return;
        }
        self.c.place_cursor(unsaved.unwrap_or(0));
    }

    // --- The save chain ---------------------------------------------------------------

    /// Persists the model (Dart's `_save()`).
    pub(super) fn save(&mut self, then: SaveThen) {
        self.enqueue_save(SaveKind::Practice, then);
    }

    /// Serializes every persist of the model (gated or not): two in-flight
    /// `save_practice_with_base` calls would otherwise share one base-hash
    /// snapshot (two rapid interpretation clicks, a lyric stamp racing a
    /// gated save), and whichever landed second would three-way merge
    /// against a base that no longer describes the store. Each save starts
    /// only after the previous one fully completed, then reads the LIVE
    /// model and base. Independent of the busy gate: saves never wait on the
    /// gate, so a gated save chaining after an ungated one cannot deadlock.
    ///
    /// Each queued persist holds the quit until it lands (its wait in the
    /// queue included), and is listed as landing on the practice too, like a
    /// stopped take's finalize: the save outlives the screen (an edit, then
    /// Back on a slow disk), and a screen reopened on the practice meanwhile
    /// read it from before the edit.
    pub(super) fn enqueue_save(&mut self, kind: SaveKind, then: SaveThen) {
        let landing = self.c.finalizer.begin_landing(&self.c.practice_id);
        let hold = self.c.finalizer.begin_hold();
        self.c.save_queue.push_back(QueuedSave {
            kind,
            then,
            handed: Vec::new(),
            fate: None,
            landing,
            hold,
        });
        if self.c.running_save.is_none() {
            self.c.save_kick = true;
        }
    }

    pub(super) fn start_next_save(&mut self) {
        let Some(q) = self.c.save_queue.pop_front() else {
            return;
        };
        let lyrics = matches!(q.kind, SaveKind::Lyrics);
        if !lyrics {
            // `_doSave`: the timeline first.
            if self.c.practice.is_some() {
                self.c.ensure_timeline();
            }
        }
        let Some(sent) = self.c.practice.clone() else {
            // `if (_practice == null) return false;`: nothing written. Its
            // guards go, the next save starts, then its caller hears.
            drop(q.hold);
            drop(q.landing);
            self.start_next_save();
            for step in q.handed {
                self.edit_saved(step, Ok(false));
            }
            self.save_then(q.then, Ok(false), false);
            return;
        };
        // A starting save supersedes any in-flight remote-applied reload (its
        // read predates this write) and blocks new ones until the fresh base
        // is in.
        self.c.reload_epoch += 1;
        self.c.saving = true;
        let wire = self.c.to_send(&sent);
        self.c.running_save = Some(RunningSave {
            kind: q.kind,
            then: q.then,
            handed: q.handed,
            fate: q.fate,
            ahead: 0,
            carried: false,
            landing: q.landing,
            hold: q.hold,
            sent,
            wire,
            stage: Stage::Writing,
            ok: false,
            unwritable: None,
            retries: 0,
        });
        self.write_save();
    }

    /// Writes what the running save sends.
    fn write_save(&mut self) {
        let Some(running) = self.c.running_save.as_mut() else {
            return;
        };
        running.ahead = self.c.save_queue.len();
        let repo = Arc::clone(&self.c.repository);
        let practice = Arc::clone(&running.wire);
        let base = self.c.base_hashes.clone();
        // Three-way save against the base captured at load / the previous
        // save, so a stale aggregate can't revert or tombstone concurrent
        // (synced-in) changes; the returned fresh base replaces ours for the
        // next save.
        self.c.job(JobKind::Save, Pending::Save, move || {
            match repo.save_practice_with_base(&practice, &base) {
                Err(vocara_store::Error::Deleted(why)) => Output::SaveRefused(why),
                saved => match saved.as_ref().err().and_then(|e| e.unwritable()) {
                    Some(why) => Output::Unwritable(why),
                    None => Output::Saved(saved.map_err(|e| e.to_string())),
                },
            }
        });
    }

    /// The running save's write failed, and the page is closed: nobody sees
    /// a revert there, or can make the edit again. So the model keeps it, and
    /// the write is made again: by the save queued behind this one, which
    /// sends the whole model, or else by this one, a little later. Only once
    /// that is used up is the edit lost, and said to be.
    fn closed_save_failed(&mut self) {
        let queued = !self.c.save_queue.is_empty();
        let Some(running) = self.c.running_save.as_mut() else {
            return;
        };
        if !queued {
            if let Some(&after) = SAVE_RETRIES.get(running.retries) {
                running.retries += 1;
                self.c.out.push(Effect::SaveRetry { after });
                return;
            }
        }
        self.save_failed(queued);
        self.save_finished(Ok(false));
    }

    /// The wait before a closed page's write is made again is over: it sends
    /// the model as it is by now.
    #[must_use]
    pub fn save_retry_due(&mut self) -> Vec<Effect> {
        if let (Some(sent), true) = (self.c.practice.clone(), self.c.running_save.is_some()) {
            let wire = self.c.to_send(&sent);
            if let Some(running) = self.c.running_save.as_mut() {
                running.sent = sent;
                running.wire = wire;
            }
            self.write_save();
        }
        self.finish()
    }

    /// Says that the running save failed; `carried`: the save queued behind it
    /// holds the same edit, so it is not lost yet.
    fn save_failed(&mut self, carried: bool) {
        let Some(running) = self.c.running_save.as_mut() else {
            return;
        };
        running.carried = carried;
        if running.hands_on() || (carried && running.fate.is_some()) {
            return; // The save queued behind it says how it went.
        }
        // A take's save is made again by the recording, which says itself
        // when the take is lost.
        let takes = matches!(running.then, SaveThen::Recording(_));
        let why = running.unwritable.map(reason);
        let because = |said: &str| match why {
            Some(why) => format!("{said} {why}"),
            None => said.to_string(),
        };
        if carried || takes {
            return self.c.toast(&because(NOT_SAVED));
        }
        let closed = self.c.practice.as_ref().filter(|_| self.c.disposed);
        // Said on another page: of which song.
        let said = closed.map(|p| {
            format!(
                "Couldn\u{2019}t save your last changes to \u{201C}{}\u{201D}.",
                p.title
            )
        });
        self.c
            .failed(&because(said.as_deref().unwrap_or(NOT_SAVED)));
    }

    fn set_stage(&mut self, stage: Stage) {
        if let Some(r) = self.c.running_save.as_mut() {
            r.stage = stage;
        }
    }

    fn save_reread(&mut self, stage: Stage) {
        self.set_stage(stage);
        let repo = Arc::clone(&self.c.repository);
        let id = self
            .c
            .running_save
            .as_ref()
            .map(|r| r.sent.id.clone())
            .unwrap_or_default();
        self.c.job(JobKind::Load, Pending::Save, move || {
            Output::Loaded(repo.load_practice(&id).map_err(|e| e.to_string()))
        });
    }

    fn save_resync(&mut self, stage: Stage) {
        self.set_stage(stage);
        let pending = self.mixer_call(|m, h| m.resync_playback(h));
        self.c.job(JobKind::Sync, Pending::Save, move || {
            Output::Synced(pending.wait())
        });
    }

    /// The running save's job landed: the code after its await.
    fn save_step(&mut self, output: Output) {
        let Some(running) = self.c.running_save.as_mut() else {
            return;
        };
        let sent = Arc::clone(&running.sent);
        let lyrics = matches!(running.kind, SaveKind::Lyrics);
        let stage = std::mem::replace(&mut running.stage, Stage::Writing);
        if matches!(stage, Stage::Writing) {
            running.unwritable = match output {
                Output::Unwritable(why) => Some(why),
                _ => None,
            };
        }
        match stage {
            Stage::Writing => {
                let result = match output {
                    Output::Saved(r) => r,
                    // Deleted on Home once this page was closed: nothing is
                    // lost that the user did not mean to lose.
                    Output::SaveRefused(_) if self.c.disposed => {
                        self.c.deleted = true;
                        return self.save_finished(Ok(false));
                    }
                    Output::SaveRefused(why) => Err(why),
                    Output::Unwritable(why) => Err(reason(why).to_string()),
                    // The repository threw: the save throws out of its
                    // `finally`, nothing adopted, nothing reverted. With the
                    // page closed it is a write that failed like any other.
                    Output::Panicked(m) if self.c.disposed => Err(m),
                    Output::Panicked(m) => return self.save_finished(Err(Failure::Other(m))),
                    _ => Err("unexpected job output".into()),
                };
                self.save_written(&sent, result, lyrics);
            }
            Stage::CatchingUp {
                adopted,
                sent_hashes,
            } => {
                let again = loaded_of(output);
                // `_catchUpOnStore`: an edit made during this read stops it.
                let differed = match again {
                    Ok(again)
                        if !self.c.disposed
                            && adopted.as_ref().is_some_and(|a| self.c.is_current(a)) =>
                    {
                        let differed = Some(&again.base_hashes) != sent_hashes.as_ref();
                        self.adopt_loaded(again);
                        differed
                    }
                    _ => false,
                };
                let ok = self.c.running_save.as_ref().is_some_and(|r| r.ok);
                if lyrics {
                    if self.c.disposed {
                        // `return true` from inside the try: its finally ran,
                        // the notify after it did not.
                        self.c.saving = false;
                        return self.save_finished(Ok(true));
                    }
                    if differed {
                        return self.save_resync(Stage::LyricsResync);
                    }
                    self.lyrics_end();
                } else {
                    if self.c.disposed {
                        return self.save_finished(Ok(ok));
                    }
                    self.save_tail();
                }
            }
            // The page closed during the re-read.
            Stage::Reverting if self.c.disposed => self.closed_save_failed(),
            Stage::Reverting => {
                let reloaded = loaded_of(output);
                // The identity guard protects a NEWER queued model from the
                // revert: a save queued behind this one carries it, and
                // reverting over it would make that save persist pre-edit
                // state (a silent lost update). Let the queued save retry the
                // combined state; if it also fails, its own revert (then
                // current) restores disk state consistently.
                let reverted = match reloaded {
                    Ok(reloaded) if self.c.is_current(&sent) => {
                        self.revert_to(reloaded);
                        true
                    }
                    _ => false,
                };
                let carried = !reverted && !self.c.save_queue.is_empty();
                if lyrics {
                    // And the engine and selection with it, as the practice
                    // save's revert does: the disk's model can differ in more
                    // than the lyrics (an import whose own save failed ahead
                    // of this one, unreverted as the stamp had moved the
                    // model on). Left, its lane was gone from the screen and
                    // still played.
                    if reverted && !self.c.disposed {
                        self.ensure_selection_analyzed();
                        self.ensure_loop_range();
                        return self.save_resync(Stage::LyricsRevertResync);
                    }
                    self.save_failed(carried);
                    self.lyrics_end();
                } else {
                    self.save_failed(carried);
                    self.save_tail();
                }
            }
            Stage::Tail => {
                let ok = self.c.running_save.as_ref().is_some_and(|r| r.ok);
                match synced_of(output) {
                    Ok(()) => {
                        self.c.notify();
                        self.save_finished(Ok(ok));
                    }
                    Err(e) => self.save_finished(Err(Failure::from_sync(&e))),
                }
            }
            Stage::LyricsResync => match synced_of(output) {
                Ok(()) => self.lyrics_end(),
                Err(e) => self.save_finished(Err(Failure::from_sync(&e))),
            },
            Stage::LyricsRevertResync => match synced_of(output) {
                Ok(()) => {
                    self.save_failed(false);
                    self.lyrics_end();
                }
                Err(e) => self.save_finished(Err(Failure::from_sync(&e))),
            },
        }
    }

    /// The write landed: `_doSave` / `_writeLyrics` after their repository
    /// await.
    fn save_written(
        &mut self,
        sent: &Arc<SongPractice>,
        result: Result<Loaded<SongPractice>, String>,
        lyrics: bool,
    ) {
        // If the route was popped mid-save (e.g. a second back while
        // finalizing a recording), the write above still committed — the take
        // is safe — but the playback/selection resync below must not touch
        // what the page owned.
        if let (Ok(_), Some(r)) = (&result, self.c.running_save.as_mut()) {
            r.ok = true;
            for q in self.c.save_queue.iter_mut().take(r.ahead) {
                q.fate.get_or_insert(true);
            }
        }
        if self.c.disposed {
            return match result {
                Ok(saved) => {
                    self.adopt_saved_base(sent, saved);
                    self.save_finished(Ok(!lyrics));
                }
                Err(_) => self.closed_save_failed(),
            };
        }
        let Ok(saved) = result else {
            // Revert the optimistic in-memory model to what's actually on
            // disk, so the UI never keeps showing edits a failed write didn't
            // persist. The base hashes are refreshed with it (they must
            // always describe the model).
            return self.save_reread(Stage::Reverting);
        };
        // Saved with nothing newer behind it: no stamp is pending any more.
        let current = self.c.is_current(sent);
        if current {
            self.c.unsaved_from = None;
        }
        let reread = saved.reread;
        if lyrics
            && current
            && saved
                .sent_hashes
                .as_ref()
                .is_some_and(|sent_hashes| *sent_hashes != saved.base_hashes)
        {
            // The store differs from what this write sent: the merge kept
            // rows a concurrent writer changed (remote reloads are skipped
            // while a save is in flight, so during tap-to-time this is how
            // they arrive). Adopt the re-read the way a load does and resync
            // the engine — but only then, so a plain lyric stamp still never
            // touches playback.
            self.adopt_loaded(saved);
            return self.save_resync(Stage::LyricsResync);
        }
        let sent_hashes = saved.sent_hashes.clone();
        self.adopt_saved(sent, saved);
        if current && !reread {
            // After a save that committed but could not re-read the store
            // (its result stands in what it sent): read the store once more
            // and take it in as a load does. Judged against the sent state
            // alone, rows the merge kept from another writer stayed off
            // screen, and the next edit of one rolled it back. Only for a
            // model the save held as it was sent — judged BEFORE adopting the
            // save: judged after it, an edit made while the save ran was read
            // over with the store, and its own queued save then wrote nothing
            // (a moved-on model's queued save re-reads anyway). An edit made
            // during this read stops it too.
            let adopted = self.c.practice.clone();
            if adopted.is_none() {
                return self.after_catch_up_skipped(lyrics);
            }
            return self.save_reread(Stage::CatchingUp {
                adopted,
                sent_hashes,
            });
        }
        if lyrics {
            self.lyrics_end();
        } else {
            self.save_tail();
        }
    }

    fn after_catch_up_skipped(&mut self, lyrics: bool) {
        if lyrics {
            self.lyrics_end();
        } else {
            self.save_tail();
        }
    }

    /// `_doSave`'s close: the selection, the loop and the engine follow the
    /// model it leaves.
    fn save_tail(&mut self) {
        self.ensure_selection_analyzed();
        self.ensure_loop_range();
        self.save_resync(Stage::Tail);
    }

    /// `_writeLyrics`'s close: its finally, the notify, its answer.
    fn lyrics_end(&mut self) {
        self.c.saving = false;
        self.c.notify();
        let ok = self.c.running_save.as_ref().is_some_and(|r| r.ok);
        self.save_finished(Ok(ok));
    }

    /// The running save is done (Dart's future completing): its `finally`,
    /// the separation's take-back inside the save, the next queued save's
    /// start, then its caller.
    fn save_finished(&mut self, result: Result<bool, Failure>) {
        let Some(mut running) = self.c.running_save.take() else {
            return;
        };
        self.c.saving = false;
        // What the edits handed to it hear: whether it stored them, whatever
        // its own caller asked besides.
        let stored = result.clone().map(|_| running.ok);
        // Not for a take, which the recording looks for in the model itself,
        // and stages again.
        let fate = running
            .fate
            .filter(|_| !matches!(running.then, SaveThen::Recording(_)));
        let mut handed = std::mem::take(&mut running.handed);
        if running.hands_on() {
            // Told that it failed, an import was imported again, though the
            // next save stored it: twice in the song.
            if let SaveThen::Edit(step) = std::mem::replace(&mut running.then, SaveThen::Nothing) {
                handed.push(*step);
            }
        }
        if running.carried {
            if let Some(next) = self.c.save_queue.front_mut() {
                next.handed.append(&mut handed);
            }
        }
        let result = match result {
            // In the store, whatever became of the engine's sync after it.
            Err(_) if running.ok && matches!(running.then, SaveThen::Note(..)) => Ok(true),
            result => result,
        };
        let result = result.map(|ok| fate.unwrap_or(ok));
        if let (SaveKind::Separation(take_back), Ok(false)) = (&running.kind, &result) {
            // The write stored nothing (one that committed reports
            // success, its re-read failing or not). Taken back here,
            // inside this save, before any queued behind it runs: one
            // queued (an edit made while this ran) sends the model as it
            // is when it starts, and taken back after, it saved the
            // separation the files below are about to be deleted from
            // under. After a revert, nothing is left to take back.
            if let Some(next) = self.c.practice.as_ref().and_then(|p| take_back.apply(p)) {
                self.c.set_practice(next);
            }
        }
        // Not one whose fate is known: asked for again, the save of a note's
        // text that was reverted stored the note without it, and said it did.
        let carried = running.carried && running.fate.is_none();
        drop(running.hold);
        drop(running.landing);
        // The next queued save starts before this one's caller resumes, as
        // Dart's chained `then` ran it.
        self.start_next_save();
        for step in handed {
            self.edit_saved(step, stored.clone());
        }
        self.save_then(running.then, result, carried);
    }

    /// A save's caller hears of it; `carried`: it failed, and the save queued
    /// behind it holds the same edit.
    fn save_then(&mut self, then: SaveThen, result: Result<bool, Failure>, carried: bool) {
        match then {
            SaveThen::Nothing => {}
            SaveThen::Recording(op) => {
                let ok = result.unwrap_or(false);
                self.recording_call(|r, h| r.saved(op, ok, h));
            }
            SaveThen::Versions(op) => {
                let ok = result.unwrap_or(false);
                self.versions_apply(|v, h| v.saved(op, ok, h));
            }
            SaveThen::Lyrics(then) => self.lyrics_saved(then, result),
            SaveThen::EmptyTake(empty) => self.empty_take_saved(*empty, result.unwrap_or(false)),
            SaveThen::Note(call, note) => {
                self.note_saved(call, note, result.unwrap_or(false), carried);
            }
            SaveThen::Edit(step) => self.edit_saved(*step, result),
            SaveThen::CommitMove => {
                // A drag whose lane unmounted commits after the frame, which
                // may be the page closing: the move is saved, and nothing
                // else is left to refresh.
                if self.c.disposed {
                    return;
                }
                if self.shows_selected_analysis() {
                    self.ensure_selected_spectrogram();
                }
                self.analysis_call(|a, h| a.refresh_expanded_lanes(h));
            }
        }
    }
}
