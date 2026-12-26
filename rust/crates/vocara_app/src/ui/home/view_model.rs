//! Port of `ui/home/view_model/home_view_model.dart`: the home screen's view
//! model, the collection of song practices.
//!
//! Dart's three `Command`s are [`Command0`] / [`Command1`] here. Starting one
//! hands back an [`Effect`] (the repository call, not yet run) which the
//! screen runs off the UI thread ([`Effect::run`]); its outcome comes back as
//! a [`Landing`] the view model lands ([`HomeViewModel::land`]) — the part of
//! each Dart action after its `await`, then the command's `finally`. Dart's
//! listeners on the commands (`_replayMissed`, run as each command notifies)
//! are the [`Effect`] a landing may hand back: the load a finished command
//! owes.
//!
//! Dart's async actions ran their synchronous start at `execute` (a load
//! snapshots the list epoch there); the rest ran when the repository
//! answered. The same split holds here: the epoch is taken when a load
//! starts, the landing compares it when the load lands.

use std::collections::HashMap;
use std::sync::Arc;

use vocara_model::models::practice_summary::PracticeSummary;
use vocara_model::models::song_practice::SongPractice;
use vocara_model::util::dart_date_time::DateTime;
use vocara_services::recording_finalizer::{Hold, RecordingFinalizer};
use vocara_store::repositories::SongPracticeRepository;
use vocara_store::sync::sync_engine::RemoteApplied;

use crate::ui::core::widgets::fatal_open_screen::list_failure;
use crate::util::command::{Command, Command0, Command1, Outcome, Run};

/// Work the view model asks the screen to run off the UI thread: a started
/// command's repository call.
pub enum Effect {
    /// The list read (`load`).
    Load(Run<Vec<PracticeSummary>, String>),
    /// The create (`createProject`).
    Create(Run<SongPractice, String>),
    /// The delete of practice `id` (`deleteProject`).
    Delete { id: String, run: Run<(), String> },
    /// The retitle of practice `id`.
    Rename {
        id: String,
        run: Run<Retitled, String>,
    },
}

impl std::fmt::Debug for Effect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Effect::Load(_) => f.write_str("Effect::Load"),
            Effect::Create(_) => f.write_str("Effect::Create"),
            Effect::Delete { id, .. } => write!(f, "Effect::Delete({id})"),
            Effect::Rename { id, .. } => write!(f, "Effect::Rename({id})"),
        }
    }
}

impl Effect {
    /// Runs the repository call on the current thread (blocking: the screen
    /// runs it on a worker thread) and returns its outcome to land.
    pub fn run(self) -> Landing {
        match self {
            Effect::Load(run) => Landing::Loaded(run.run()),
            Effect::Create(run) => Landing::Created(Box::new(run.run())),
            Effect::Delete { id, run } => Landing::Deleted {
                id,
                outcome: run.run(),
            },
            Effect::Rename { id, run } => Landing::Renamed {
                id,
                outcome: Box::new(run.run()),
            },
        }
    }
}

/// A command's outcome, back from the worker thread.
#[derive(Debug, Clone)]
pub enum Landing {
    Loaded(Outcome<Vec<PracticeSummary>, String>),
    /// Boxed: a whole practice, where the others carry a list or nothing.
    Created(Box<Outcome<SongPractice, String>>),
    Deleted {
        id: String,
        outcome: Outcome<(), String>,
    },
    /// Practice `id`'s retitle; boxed, as a create's.
    Renamed {
        id: String,
        outcome: Box<Outcome<Retitled, String>>,
    },
}

/// A retitle, saved: the practice as saved, and when it had last changed
/// before (the save bumps `updated_at`, by which Home lists the practices).
#[derive(Debug, Clone)]
pub struct Retitled {
    pub practice: SongPractice,
    pub changed_before: DateTime,
}

/// A practice's retitle under way: the title it saves, the one asked for
/// while it runs (saved after it), what its card showed before either, and
/// whether it put its card's place in `held` (given up if it fails).
#[derive(Debug)]
struct Retitle {
    title: String,
    next: Option<String>,
    before: Option<String>,
    holds: bool,
    /// The quit waits for it, its wait for the practice's landings included:
    /// a rename, then Cmd+Q, showed the new title on the card and the old one
    /// at the next launch.
    _quit: Hold,
}

impl Retitle {
    /// What its card shows meanwhile: the title last asked for.
    fn shown(&self) -> &str {
        self.next.as_deref().unwrap_or(&self.title)
    }
}

/// A practice's retitle: `(id, title)`, the saved practice.
type RetitleWork = dyn Fn(&str, &str) -> Result<Retitled, String> + Send + Sync;

/// The home screen's view model (see the module docs).
pub struct HomeViewModel {
    /// Loads the practice list (started once on creation).
    load: Command0<Vec<PracticeSummary>>,

    /// Creates a new practice from a title; the result carries the created
    /// practice.
    create_project: Command1<SongPractice, String>,

    /// Deletes a practice by id.
    delete_project: Command1<(), String>,

    /// Retitles a practice, once what is landing on it has landed.
    retitle: Arc<RetitleWork>,

    /// What a quit waits on for the retitles under way.
    finalizer: Arc<RecordingFinalizer>,

    /// Each practice's retitle under way, run on its own. One retitle ran
    /// at a time: one asked for while another waited on a long landing (a
    /// stopped take's, an import's), of any practice, was dropped with no
    /// word said, its title kept.
    renames: HashMap<String, Retitle>,

    /// A retitle failed, which the screen has not said yet.
    rename_failed: bool,

    projects: Vec<PracticeSummary>,

    /// The practices renamed on Home since it was last shown, each at when
    /// it had last changed before (as its card read when its first rename
    /// started, else that rename's [`Retitled::changed_before`]), by which
    /// their cards stay ordered from the rename's start (one that fails
    /// gives its place up) until Home is shown again
    /// ([`HomeViewModel::release_order`]). A
    /// rename saves the practice, which makes it the most recently changed
    /// (the save's `updated_at` is what sync settles on, so it is bumped as
    /// for any edit) and "Most recent first" put its card first: it moved
    /// from under the pointer, which then opened the next card's menu.
    held: HashMap<String, DateTime>,

    /// Set in [`HomeViewModel::dispose`]. Every command lands AFTER its
    /// repository call, so the page can be gone by then (leaving home while
    /// the first list read — or a remote-applied reload — is still in
    /// flight). Same guard every other view model in the app carries. (The
    /// router already drops a late result for a page that has left the
    /// stack; this keeps the view model's own word on it.)
    disposed: bool,

    /// A remote change, a return from a practice, or a list read overtaken
    /// by a create or delete, that a fresh load still owes the cards.
    missed_remote: bool,

    /// Bumped by a create or delete changing the list: a load that read it
    /// before them would land over theirs (a deleted card back on the list).
    list_epoch: u64,

    /// The [`list_epoch`](Self::list_epoch) the running load started at.
    load_epoch: u64,

    /// Whether a read of the list has ever succeeded. Until one has, a
    /// create leaves the list alone: added to a list never read, the new
    /// card alone replaced the read error, and the rest of the library
    /// looked lost (the error shows only over an empty list). Not even while
    /// a read is still running, which may fail yet; the read the create owes
    /// brings the card.
    listed: bool,
}

impl std::fmt::Debug for HomeViewModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HomeViewModel")
            .field("projects", &self.projects.len())
            .field("loading", &self.load.running())
            .field("missed_remote", &self.missed_remote)
            .field("list_epoch", &self.list_epoch)
            .field("listed", &self.listed)
            .finish_non_exhaustive()
    }
}

impl HomeViewModel {
    /// The view model over `repository`, and the first list read it starts
    /// at once (Dart's `load = Command0(_load)..execute()`). Remote-applied
    /// events reach it through [`HomeViewModel::on_remote_applied`]. A
    /// retitle waits for what `finalizer` lists as landing on its practice
    /// ([`HomeViewModel::execute_rename`]).
    pub fn new(
        repository: Arc<dyn SongPracticeRepository>,
        finalizer: Arc<RecordingFinalizer>,
    ) -> (Self, Effect) {
        let list = Arc::clone(&repository);
        let create = Arc::clone(&repository);
        let delete = Arc::clone(&repository);
        let rename = repository;
        let landings = Arc::clone(&finalizer);
        let mut vm = HomeViewModel {
            load: Command0::new(move || {
                list.list_practice_summaries().map_err(|e| list_failure(&e))
            }),
            create_project: Command1::new(move |title: String| {
                create.create_practice(&title).map_err(|e| e.to_string())
            }),
            delete_project: Command1::new(move |id: String| {
                delete.delete_practice(&id).map_err(|e| e.to_string())
            }),
            retitle: Arc::new(move |id: &str, title: &str| {
                // A save of the practice still landing (a take stopped on
                // its page, then Back) read it before this retitle, and the
                // store settles a practice row both changed wholesale: landing
                // after the retitle, it wrote the old title back (landing
                // between its read and its write, the retitle wrote the
                // save's change away). So the retitle reads once it has
                // landed, however long that takes, as the practice's page
                // holds its edits until then, and is listed as landing
                // itself, so the practice opened meanwhile catches up after
                // it. Nothing waits on it meanwhile: the card shows the
                // title, and other practices' retitles run on their own
                // (`execute_rename`).
                landings.settled(id);
                landings
                    .landing(id, || rename_practice(rename.as_ref(), id, title))
                    .map_err(|e| e.to_string())
            }),
            finalizer,
            renames: HashMap::new(),
            rename_failed: false,
            projects: Vec::new(),
            held: HashMap::new(),
            disposed: false,
            missed_remote: false,
            list_epoch: 0,
            load_epoch: 0,
            listed: false,
        };
        let first = vm
            .execute_load()
            .expect("nothing runs before the first load");
        (vm, first)
    }

    /// The practices the cards show, newest first.
    pub fn projects(&self) -> &[PracticeSummary] {
        &self.projects
    }

    /// The list read's state (`vm.load`).
    pub fn load(&self) -> &Command<Vec<PracticeSummary>> {
        &self.load
    }

    /// The create's state (`vm.createProject`).
    pub fn create_project(&self) -> &Command<SongPractice> {
        &self.create_project
    }

    /// The delete's state (`vm.deleteProject`).
    pub fn delete_project(&self) -> &Command<()> {
        &self.delete_project
    }

    /// Whether practice `id` has a retitle under way.
    pub fn renaming(&self, id: &str) -> bool {
        self.renames.contains_key(id)
    }

    /// Whether a retitle failed since the screen last said so
    /// ([`HomeViewModel::clear_rename_result`]).
    pub fn rename_failed(&self) -> bool {
        self.rename_failed
    }

    /// `load.execute()`: starts a list read (Retry, and every reload); `None`
    /// while one runs (the command drops a call made while it runs).
    pub fn execute_load(&mut self) -> Option<Effect> {
        let run = self.load.execute()?;
        self.load_epoch = self.list_epoch;
        Some(Effect::Load(run))
    }

    /// `createProject.execute(title)`; `None` while a create runs.
    pub fn execute_create(&mut self, title: String) -> Option<Effect> {
        self.create_project.execute(title).map(Effect::Create)
    }

    /// `deleteProject.execute(id)`; `None` while a delete runs.
    pub fn execute_delete(&mut self, id: String) -> Option<Effect> {
        let run = self.delete_project.execute(id.clone())?;
        Some(Effect::Delete { id, run })
    }

    /// Retitles practice `id` to `title` (on one line, trimmed): its card
    /// shows the title at once, and the store takes it once what is landing
    /// on the practice has landed. Each practice's retitle runs on its own,
    /// so one waiting on a long landing holds up no other; one asked for
    /// while the practice's own still runs is saved after it (the last one
    /// asked for), and is `None` here. `None` for a blank title too.
    pub fn execute_rename(&mut self, id: String, title: String) -> Option<Effect> {
        let title = vocara_model::util::name::one_line(&title);
        if title.is_empty() {
            return None;
        }
        let card = self.projects.iter_mut().find(|p| p.id == id);
        let changed = card.as_ref().map(|card| card.updated_at);
        let before = card.map(|card| std::mem::replace(&mut card.title, title.clone()));
        if let Some(running) = self.renames.get_mut(&id) {
            running.next = Some(title);
            return None;
        }
        // Held where it is from now on, not only once the save lands: a
        // list read landing first (a remote change while it saves) moved
        // the card to the top, and the landing moved it back.
        let holds = match changed {
            Some(changed) if !self.held.contains_key(&id) => {
                self.held.insert(id.clone(), changed);
                true
            }
            _ => false,
        };
        self.renames.insert(
            id.clone(),
            Retitle {
                title: title.clone(),
                next: None,
                before,
                holds,
                _quit: self.finalizer.begin_hold(),
            },
        );
        Some(self.retitle_effect(id, title))
    }

    /// The work of practice `id`'s retitle to `title`.
    fn retitle_effect(&self, id: String, title: String) -> Effect {
        let retitle = Arc::clone(&self.retitle);
        let practice = id.clone();
        Effect::Rename {
            id,
            run: Run::new(move || retitle(&practice, &title)),
        }
    }

    /// Home is shown again (a page pushed over it was popped): the cards
    /// renamed since it was last shown go where the store lists them, a
    /// rename counted as the change it is.
    pub fn release_order(&mut self) {
        if !self.held.is_empty() {
            self.held.clear();
            self.sort_cards();
        }
    }

    /// Orders the cards as the store lists them (`sort_newest_first`: the
    /// most recently changed first, then by id, descending, in Dart's
    /// string order), each card renamed since Home was last shown by when
    /// it had changed before its rename (`held`): where it was.
    fn sort_cards(&mut self) {
        let held = &self.held;
        let changed = |p: &PracticeSummary| held.get(&p.id).copied().unwrap_or(p.updated_at);
        self.projects.sort_by(|a, b| {
            changed(b)
                .compare_to(&changed(a))
                .then_with(|| b.id.encode_utf16().cmp(a.id.encode_utf16()))
        });
    }

    /// Each card of a practice being retitled shows the title last asked
    /// for: a list read before the store took it holds the old one.
    fn show_renames(&mut self) {
        for card in &mut self.projects {
            if let Some(retitle) = self.renames.get(&card.id) {
                card.title = retitle.shown().to_string();
            }
        }
    }

    /// Freshness-only reload when sync applied remote changes to any
    /// practice — its own row (a new/renamed/deleted practice) or a child row
    /// the cards count (a take, a note, a backing track), which ships without
    /// touching the practices table. Held while any command runs and loaded
    /// after it (see [`HomeViewModel::replay_missed`]): dropped, a rename
    /// landing during a load kept its old title until some later reload.
    /// (The technique library's pattern.)
    pub fn on_remote_applied(&mut self, event: &RemoteApplied) -> Option<Effect> {
        if event.practice_ids.is_empty() {
            return None;
        }
        self.missed_remote = true;
        self.replay_missed()
    }

    /// Loads again on return from a practice, for what was changed there. A
    /// load already running read the list before those changes, so another
    /// is owed after it: re-run directly, the command dropped it as
    /// re-entry.
    pub fn refresh(&mut self) -> Option<Effect> {
        self.missed_remote = true;
        self.replay_missed()
    }

    /// Whether a command runs that a list read waits for. Not a retitle,
    /// which may wait long on a landing: a list read meanwhile shows its
    /// title ([`HomeViewModel::show_renames`]), and its landing owes a fresh
    /// one.
    fn busy(&self) -> bool {
        self.load.running() || self.create_project.running() || self.delete_project.running()
    }

    /// Loads again for what [`missed_remote`](Self::missed_remote) owes, once
    /// no command runs (each command asks again as it finishes).
    fn replay_missed(&mut self) -> Option<Effect> {
        if self.disposed || !self.missed_remote || self.busy() {
            return None;
        }
        self.missed_remote = false;
        self.execute_load()
    }

    /// Lands a command's outcome — the rest of its Dart action, then the
    /// command's `finally` — and returns what the finished command starts:
    /// the load it owes, if any (Dart's `_replayMissed`, run as the command
    /// notified), and a practice's retitle asked for while its last ran.
    pub fn land(&mut self, landing: Landing) -> Vec<Effect> {
        let mut effects = Vec::new();
        match landing {
            Landing::Loaded(outcome) => {
                if self.load_epoch != self.list_epoch {
                    // Read before a create or delete landed: owe a fresh one
                    // instead.
                    self.missed_remote = true;
                } else if let Ok(projects) = &outcome {
                    self.listed = true;
                    self.projects = projects.clone();
                    self.show_renames();
                    if !self.held.is_empty() {
                        self.sort_cards();
                    }
                }
                self.load.finish(outcome);
            }
            Landing::Created(outcome) => {
                let outcome = *outcome;
                if let Ok(practice) = &outcome {
                    self.list_epoch += 1;
                    if self.listed {
                        self.projects.insert(0, PracticeSummary::of(practice));
                    }
                }
                self.create_project.finish(outcome);
            }
            Landing::Deleted { id, outcome } => {
                if outcome.is_ok() {
                    self.list_epoch += 1;
                    self.projects.retain(|p| p.id != id);
                }
                self.delete_project.finish(outcome);
            }
            Landing::Renamed { id, outcome } => {
                let retitle = self.renames.remove(&id);
                let next = retitle.as_ref().and_then(|r| r.next.clone());
                let mut holds = retitle.as_ref().is_some_and(|r| r.holds);
                let card = self.projects.iter_mut().find(|p| p.id == id);
                // A load then brings the list as stored, in its order (but
                // for the retitled card, held where it was: `held`), a failed
                // one's title as it is. One that read before this is stale.
                self.list_epoch += 1;
                self.missed_remote = true;
                let saved = match &*outcome {
                    Ok(Retitled {
                        practice,
                        changed_before,
                    }) => {
                        // Saved: held until Home is shown again, whatever
                        // the next one asked for does, by when the practice
                        // last changed before it as the save read it (a
                        // take landing meanwhile is a change of its own).
                        if holds {
                            self.held.insert(id.clone(), *changed_before);
                        } else {
                            self.held.entry(id.clone()).or_insert(*changed_before);
                        }
                        holds = false;
                        if let Some(card) = card {
                            card.updated_at = practice.updated_at;
                            if next.is_none() {
                                card.title = practice.title.clone();
                            }
                        }
                        Some(practice.title.clone())
                    }
                    Err(_) => {
                        self.rename_failed = true;
                        // Nothing changed: the card goes where the store
                        // lists it again, unless a rename saved before holds
                        // it (or the next one asked for still may).
                        if holds && next.is_none() {
                            self.held.remove(&id);
                            holds = false;
                        }
                        let before = retitle.as_ref().and_then(|r| r.before.clone());
                        if let (Some(card), None, Some(before)) = (card, &next, &before) {
                            card.title = before.clone();
                        }
                        before
                    }
                };
                if let Some(next) = next {
                    self.renames.insert(
                        id.clone(),
                        Retitle {
                            title: next.clone(),
                            next: None,
                            before: saved,
                            holds,
                            _quit: self.finalizer.begin_hold(),
                        },
                    );
                    effects.push(self.retitle_effect(id, next));
                }
            }
        }
        effects.extend(self.replay_missed());
        effects
    }

    /// `createProject.clearResult()` (after the screen surfaced its error);
    /// like every command notification, it may start the load owed.
    pub fn clear_create_result(&mut self) -> Option<Effect> {
        self.create_project.clear_result();
        self.replay_missed()
    }

    /// `deleteProject.clearResult()`; see
    /// [`HomeViewModel::clear_create_result`].
    pub fn clear_delete_result(&mut self) -> Option<Effect> {
        self.delete_project.clear_result();
        self.replay_missed()
    }

    /// Forgets that a retitle failed (after the screen said so); see
    /// [`HomeViewModel::clear_create_result`].
    pub fn clear_rename_result(&mut self) -> Option<Effect> {
        self.rename_failed = false;
        self.replay_missed()
    }

    /// The screen is gone: nothing more is started (the remote-applied
    /// subscription ends with the page).
    pub fn dispose(&mut self) {
        self.disposed = true;
    }
}

/// Retitles practice `id` through the store's save: read for editing, the
/// title set, saved as a three-way merge against what was read, so only the
/// practice's own row changes (`practices.title` syncs as it is).
///
/// The row's timeline goes along, raised to what the practice opens on
/// when it falls short of what the practice holds: this build writes it
/// only with a change to the rest of the row, so it lags behind audio
/// added since, and an older build that opens the practice grows it and
/// writes the whole row for that alone, over whatever another device
/// changed in it meanwhile. Written with the title, it costs no write of
/// its own.
fn rename_practice(
    repository: &dyn SongPracticeRepository,
    id: &str,
    title: &str,
) -> vocara_store::Result<Retitled> {
    let loaded = repository.load_practice(id)?;
    let changed_before = loaded.aggregate.updated_at;
    let stored = &loaded.aggregate;
    let timeline = match stored.timeline_duration_ms {
        ms if ms <= 0 || ms < stored.timeline_extent_ms() => stored.opening_timeline_ms(),
        ms => ms,
    };
    let practice = SongPractice {
        title: title.to_string(),
        timeline_duration_ms: timeline,
        ..loaded.aggregate
    };
    let saved = repository.save_practice_with_base(&practice, &loaded.base_hashes)?;
    Ok(Retitled {
        practice: saved.aggregate,
        changed_before,
    })
}

#[cfg(test)]
mod tests;
