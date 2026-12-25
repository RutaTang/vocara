//! The self-update: one click on "Update now" downloads the release's disk
//! image, checks it, swaps it in for the running app and relaunches Vocara.
//! A port of the owner's Clew updater (`crates/clew-core/src/update.rs`,
//! `src/backend/updater.rs`, `src/app/updater.rs`, `src/macos/install.rs`),
//! as one service the screens share, the way they share the update check.
//!
//! What happens, in order, on a thread of its own ([`SelfUpdate::start`]):
//!
//! 1. **Can this copy replace itself?** ([`Installer::blocker`]) Not from a
//!    development build, from the disk image, from App Translocation's
//!    read-only copy, from a folder this account cannot write, or from a
//!    build with no Developer ID team to anchor an update to. Asked BEFORE
//!    the download, so the answer is a line on screen and the release page,
//!    not a whole image fetched for nothing (or worse, a Vocara that quit for
//!    a swap that cannot happen).
//! 2. **The download** ([`download`]): HTTPS only, from this repository's
//!    release assets only, into a private directory of its own under the
//!    app's data root ([`files`]), at most the size the manifest names, and
//!    its SHA-256 checked against the manifest's. That is integrity, not
//!    trust: the manifest is a file on a web server.
//! 3. **The install** ([`Installer::install`]; macOS: [`install`]): the app on
//!    the image must satisfy a code requirement pinned to the RUNNING app's
//!    own signing identifier and Team ID, with Developer ID certificates and
//!    an Apple anchor — that is what establishes provenance — the image must
//!    carry Apple's notarization ticket, and the bundle must declare exactly
//!    the version offered, newer than the running one. The verified app is
//!    copied into a private staging directory and from there in beside the
//!    installed one, each copy verified again, and a detached helper is
//!    started that waits for Vocara to exit, has the installed app's binary
//!    verify that copy once more and swap the two, and relaunches. The
//!    previous version goes once the new one has started
//!    ([`SelfUpdate::startup`]).
//! 4. **The quit** ([`Phase::Relaunching`]): the app quits through its normal
//!    quit path (the quit guard: the separation sidecars stopped, the
//!    recordings finalized), which is what the helper waits for. Asked about
//!    something then, the user may stay, which calls the update off
//!    ([`SelfUpdate::stay`]).
//!
//! The quit cuts short whatever is still under way — a take is stopped
//! where it is, a separation killed, an import dropped — so the install
//! waits while any of it is ([`Phase::WaitingForWork`]): before it starts,
//! and again right before the helper is started, the last moment it can
//! still step back (the install takes seconds, and work started meanwhile
//! is waited for too). While it installs, REC is not started at all
//! ([`SelfUpdate::unless_installing`]). Text typed and not saved holds it
//! the same way ([`SelfUpdate::set_unsaved_edits`]), and there the app asks
//! the user ([`SelfUpdate::waits_for_edits`]): before the helper starts, so
//! that keeping the text can still call the update off.
//!
//! A swap that fails after Vocara quit leaves the previous version in place,
//! or puts it back, relaunches it, and leaves the reason in a marker file,
//! which the relaunched Vocara reports once ([`SelfUpdate::startup`]).
//!
//! The service holds the one update an app run can have under way: its
//! [`Phase`], which the Home banner, the update dialog and Settings all draw,
//! and listeners the app redraws (and quits) on. The work itself never runs
//! on the UI thread; nothing here contacts the network but the download the
//! user asked for.

pub mod download;
pub mod files;
pub mod install;
pub mod version;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use vocara_model::diagnostics::DiagnosticsLog;
use vocara_store::db::durable_fs::SystemDurableFs;

use crate::local_storage_service::LocalStorageService;
use crate::recording_finalizer::RecordingFinalizer;
use crate::source_separation_service::SeparationQuitGuard;
use crate::update_check_service::{is_release_asset_url, UpdateCheckService, UpdateInfo};

pub use download::{HttpsTransport, Transport};
pub use version::{check_candidate_version, ensure_upgrade};

/// Largest update image accepted. A Vocara DMG is tens of MB; the manifest
/// names the exact size, and the download is capped at it.
pub const MAX_UPDATE_BYTES: u64 = 512 * 1024 * 1024;

/// How often the download reports its progress at most: the app redraws on
/// each report.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// Why the update dialog offers the release page when a release names no
/// image Vocara can install (a manifest from before the self-update, or one
/// whose image entry is unusable).
pub const NO_IMAGE: &str = "this release offers no download Vocara can install by itself";

/// The running app's version: the `CFBundleShortVersionString` of the app
/// bundle Vocara runs from, else — outside a bundle (a `cargo run` build,
/// the tests) — the version it was built as
/// ([`UpdateCheckService::APP_VERSION`]). Read once per process.
///
/// The bundle's version is the one that matters for updates: the release
/// stamps it from the tag, and it is the very field an update's own bundle is
/// judged by ([`check_candidate_version`], whose no-downgrade rule compares
/// against this), so comparing with the crate constant would make that rule
/// silently depend on the two agreeing.
pub fn current_version() -> &'static str {
    static RUNNING: OnceLock<String> = OnceLock::new();
    RUNNING.get_or_init(|| {
        version::running_version(
            running_bundle_version().as_deref(),
            UpdateCheckService::APP_VERSION,
        )
    })
}

/// The `CFBundleShortVersionString` of the bundle Vocara runs from, if it
/// runs from one.
#[cfg(target_os = "macos")]
fn running_bundle_version() -> Option<String> {
    install::macos::running_bundle_version()
}

#[cfg(not(target_os = "macos"))]
fn running_bundle_version() -> Option<String> {
    None
}

/// Where an update stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    /// Nothing under way.
    Idle,
    /// The image is downloading: `done` of `total` bytes (the size the
    /// manifest names).
    Downloading { done: u64, total: u64 },
    /// Downloaded and its checksum matched, waiting for work the
    /// relaunch's quit would cut short to finish: a take being recorded or
    /// saved, an import, a separation (see [`work_in_flight`]), or text
    /// typed and not saved yet ([`SelfUpdate::set_unsaved_edits`]). Before
    /// the install, and again before the swap helper starts if work began
    /// while it installed. Cancellable.
    WaitingForWork,
    /// Downloaded and its checksum matched: the installer verifies the app
    /// on it and stages the swap.
    Installing,
    /// The swap helper is waiting for Vocara to exit: the app quits now,
    /// through its normal quit path, and the helper relaunches the new
    /// version.
    Relaunching,
    /// The update stopped, and why. Also how a swap that failed after the
    /// last quit is reported, once the relaunched Vocara is up.
    Failed(String),
}

impl Phase {
    /// Whether an update is under way (nothing else may start one).
    pub fn busy(&self) -> bool {
        matches!(
            self,
            Phase::Downloading { .. }
                | Phase::WaitingForWork
                | Phase::Installing
                | Phase::Relaunching
        )
    }
}

/// Whether Vocara can replace itself with a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelfInstall {
    /// It can: "Update now".
    Ready,
    /// Not known yet (the check runs off the UI thread, [`SelfUpdate::prepare`]):
    /// "Update now" is offered, and the attempt itself says if it cannot.
    Unknown,
    /// It cannot, and why: the release page is the way.
    Blocked(String),
}

/// What installs a downloaded, checksum-verified image: on macOS,
/// [`install::macos::MacInstaller`]; a test's fake elsewhere.
pub trait Installer: Send + Sync {
    /// Why this copy of Vocara cannot replace itself, or `None` when it can.
    /// Blocking (it may run `codesign`): never on the UI thread.
    fn blocker(&self) -> Option<String>;

    /// Verifies the image, stages its app and starts the helper that swaps
    /// it in once Vocara exits, asking [`InstallRequest::clear_to_swap`]
    /// right before it starts the helper. Returns once the helper is
    /// running, with what calls it off; the app must then quit, or call it
    /// off. Blocking.
    fn install(&self, request: &InstallRequest<'_>) -> Result<CallOff, String>;
}

/// Ends the swap helper that waits for Vocara to exit, and deletes what it
/// was to put in place: the app stays after all. Blocking.
pub type CallOff = Box<dyn FnOnce() + Send>;

/// How often an install waiting for work asks again (see
/// [`Phase::WaitingForWork`]).
const WORK_POLL: Duration = Duration::from_millis(250);

/// What [`Installer::install`] is asked to install.
#[derive(Clone, Copy)]
pub struct InstallRequest<'a> {
    /// The downloaded image, its size and checksum verified.
    pub dmg: &'a Path,
    /// The version the user was offered: the image must hold exactly it.
    pub expected: &'a str,
    /// The running version: the image must be newer.
    pub running: &'a str,
    /// The private directory updates live in (staging, the helper's log, the
    /// failure marker).
    pub updates_dir: &'a Path,
    /// Asked right before the swap helper is started, the last moment the
    /// update can step back: once the helper runs, its wait for Vocara to
    /// quit has begun. Blocks while work the quit would cut short is in
    /// flight (started while the install verified and staged), then says
    /// whether to go on: `false` when the update was cancelled meanwhile,
    /// and then nothing may be started.
    pub clear_to_swap: &'a dyn Fn() -> bool,
}

/// The installer off macOS, where Vocara does not update itself.
#[derive(Debug, Default, Clone, Copy)]
pub struct Unsupported;

impl Installer for Unsupported {
    fn blocker(&self) -> Option<String> {
        Some("Vocara can update itself only on macOS".to_string())
    }

    fn install(&self, _request: &InstallRequest<'_>) -> Result<CallOff, String> {
        Err("Vocara can update itself only on macOS".to_string())
    }
}

/// The installer for this platform.
pub fn platform_installer() -> Arc<dyn Installer> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(install::macos::MacInstaller)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Arc::new(Unsupported)
    }
}

type Listener = Arc<dyn Fn() + Send + Sync>;

/// A registered listener, to remove it with [`SelfUpdate::remove_listener`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ListenerId(u64);

/// The self-update (see the module docs). Cheap to share: clone the `Arc`
/// the app's services hold.
pub struct SelfUpdate {
    inner: Arc<Inner>,
}

struct Inner {
    /// The private directory updates live in (`<data root>/updates`), made
    /// on first use.
    updates_dir: Box<dyn Fn() -> io::Result<PathBuf> + Send + Sync>,
    transport: Arc<dyn Transport>,
    installer: Arc<dyn Installer>,
    /// The version releases are compared with (the bundle's).
    running: String,
    state: Mutex<State>,
    listeners: Mutex<Vec<(ListenerId, Listener)>>,
    next_listener: AtomicU64,
    /// The update threads still running, and the signal each sends as it
    /// ends ([`SelfUpdate::wait_for_workers`]).
    workers: Mutex<usize>,
    workers_done: Condvar,
    /// Whether [`SelfUpdate::startup`] ran.
    started_up: AtomicBool,
    /// Whether work the relaunch's quit would cut short is in flight now
    /// (the install waits for it: see [`Phase::WaitingForWork`]).
    work_in_flight: Box<dyn Fn() -> bool + Send + Sync>,
}

struct State {
    phase: Phase,
    /// The version the attempt under way (or the last one) installs.
    version: Option<String>,
    /// Which attempt the phase belongs to: a cancelled or superseded one's
    /// late reports are dropped.
    generation: u64,
    /// The attempt under way's cancel flag.
    cancel: Option<Arc<AtomicBool>>,
    /// While [`Phase::Relaunching`], what calls the swap off.
    call_off: Option<CallOff>,
    /// Whether this copy can replace itself: `None` until asked, then the
    /// reason it cannot, if any.
    blocker: Option<Option<String>>,
    /// Whether the app holds text typed and not saved yet
    /// ([`SelfUpdate::set_unsaved_edits`]).
    unsaved_edits: bool,
    /// Whether nothing but that text holds the install waiting
    /// ([`SelfUpdate::waits_for_edits`]).
    held_by_edits: bool,
}

impl SelfUpdate {
    /// A self-update with its pieces given: where updates live, how images
    /// are fetched, what installs them, and the running version.
    pub fn new(
        updates_dir: Box<dyn Fn() -> io::Result<PathBuf> + Send + Sync>,
        transport: Arc<dyn Transport>,
        installer: Arc<dyn Installer>,
        running: &str,
    ) -> Self {
        SelfUpdate {
            inner: Arc::new(Inner {
                updates_dir,
                transport,
                installer,
                running: running.to_string(),
                state: Mutex::new(State {
                    phase: Phase::Idle,
                    version: None,
                    generation: 0,
                    cancel: None,
                    call_off: None,
                    blocker: None,
                    unsaved_edits: false,
                    held_by_edits: false,
                }),
                listeners: Mutex::new(Vec::new()),
                next_listener: AtomicU64::new(0),
                workers: Mutex::new(0),
                workers_done: Condvar::new(),
                started_up: AtomicBool::new(false),
                work_in_flight: Box::new(|| false),
            }),
        }
    }

    /// The same, its installs waiting while `work_in_flight` says work the
    /// relaunch's quit would cut short is under way
    /// ([`Phase::WaitingForWork`]). Called as it is built, before it is
    /// shared. It is asked under the update's lock: it must not call back
    /// into the update.
    pub fn waiting_on_work(
        mut self,
        work_in_flight: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.work_in_flight = Box::new(work_in_flight);
        }
        self
    }

    /// The app's: updates under `<data root>/updates` (the application
    /// support directory `storage` is rooted at — never the shared temp
    /// directory, see [`files`]), images over HTTPS, this platform's
    /// installer, the running bundle's version, its installs waiting on the
    /// app's work in flight ([`work_in_flight`]).
    pub fn production(storage: Arc<LocalStorageService>) -> Self {
        Self::new(
            Box::new(move || Ok(storage.root_dir()?.join(files::UPDATES_DIR))),
            Arc::new(HttpsTransport),
            platform_installer(),
            current_version(),
        )
        .waiting_on_work(|| {
            work_in_flight(
                &RecordingFinalizer::instance(),
                &SeparationQuitGuard::instance(),
            )
        })
    }

    /// One that cannot update this copy, for `reason` (the app's tests).
    pub fn unavailable(reason: &str) -> Self {
        struct Blocked(String);
        impl Installer for Blocked {
            fn blocker(&self) -> Option<String> {
                Some(self.0.clone())
            }
            fn install(&self, _request: &InstallRequest<'_>) -> Result<CallOff, String> {
                Err(self.0.clone())
            }
        }
        struct Offline;
        impl Transport for Offline {
            fn open(&self, _url: &str) -> Result<Box<dyn io::Read + Send>, String> {
                Err("offline".to_string())
            }
        }
        Self::new(
            Box::new(|| Err(io::Error::other("no data directory"))),
            Arc::new(Offline),
            Arc::new(Blocked(reason.to_string())),
            UpdateCheckService::APP_VERSION,
        )
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner.state()
    }

    /// Where the update stands.
    pub fn phase(&self) -> Phase {
        self.state().phase.clone()
    }

    /// The version the update under way (or the last one) installs.
    pub fn version(&self) -> Option<String> {
        self.state().version.clone()
    }

    /// Whether the app should quit now: the swap helper is waiting for it.
    pub fn wants_quit(&self) -> bool {
        self.state().phase == Phase::Relaunching
    }

    /// Says whether the app holds text typed and not saved yet, which the
    /// relaunch's quit would lose: while it does, an install waits as it
    /// does for a take ([`Phase::WaitingForWork`]).
    pub fn set_unsaved_edits(&self, unsaved: bool) {
        self.state().unsaved_edits = unsaved;
    }

    /// Whether the install waits, and for nothing but unsaved text: the app
    /// asks the user about it now. Discarded, the app says there is none
    /// ([`Self::set_unsaved_edits`]) and the install goes on; kept, it
    /// cancels the update ([`Self::cancel`]).
    pub fn waits_for_edits(&self) -> bool {
        let s = self.state();
        s.phase == Phase::WaitingForWork && s.held_by_edits
    }

    /// Runs `start` unless the update is installing or relaunching: `None`
    /// then, and nothing ran. For work that would hold the install from then
    /// on and is better started after the relaunch (REC: a take lasts as
    /// long as the user sings).
    ///
    /// `start` runs under the update's lock, so it never slips in between
    /// the install's last look at the work in flight and the swap: what
    /// `start` lists as it starts (a take registered with the recording
    /// finalizer) is seen by that look, or `start` sees the install. It
    /// must not call back into the update.
    pub fn unless_installing<T>(&self, start: impl FnOnce() -> T) -> Option<T> {
        let s = self.state();
        if matches!(s.phase, Phase::Installing | Phase::Relaunching) {
            return None;
        }
        let started = start();
        drop(s);
        Some(started)
    }

    /// Whether Vocara can replace itself with `release`, as far as is known
    /// now (never blocks).
    pub fn self_install(&self, release: &UpdateInfo) -> SelfInstall {
        if release.dmg.is_none() {
            return SelfInstall::Blocked(NO_IMAGE.to_string());
        }
        match &self.state().blocker {
            None => SelfInstall::Unknown,
            Some(None) => SelfInstall::Ready,
            Some(Some(reason)) => SelfInstall::Blocked(reason.clone()),
        }
    }

    /// Finds out whether this copy can replace itself, once
    /// ([`Installer::blocker`]), so the offer can say so before anyone
    /// clicks. Blocking (on macOS it runs `codesign`): call it off the UI
    /// thread, after a check found a release.
    pub fn prepare(&self) {
        if self.state().blocker.is_some() {
            return;
        }
        let blocker = self.inner.installer.blocker();
        self.state().blocker.get_or_insert(blocker);
        self.inner.notify();
    }

    /// The once-per-run start-up work, all local: a swap that failed after
    /// the last run quit for it is reported now (the helper relaunched the
    /// previous version and left the reason behind; this is the first moment
    /// anyone can show it), the downloads and staged installs earlier
    /// runs left behind are swept ([`files::sweep_stale_downloads`]), and what
    /// a finished swap left beside the app is cleared away
    /// ([`files::clear_finished_swaps`]). Blocking: off the UI thread.
    pub fn startup(&self) {
        if self.inner.started_up.swap(true, Ordering::SeqCst) {
            return;
        }
        let Ok(updates) = (self.inner.updates_dir)() else {
            return;
        };
        files::sweep_stale_downloads(&updates);
        files::clear_finished_swaps(&updates, &SystemDurableFs);
        let Some(reason) = files::take_install_failure(&updates) else {
            return;
        };
        DiagnosticsLog::instance().log("update", "the last update's swap failed");
        {
            let mut s = self.state();
            if s.phase.busy() {
                return;
            }
            s.phase = Phase::Failed(reason);
            s.version = None;
        }
        self.inner.notify();
    }

    /// Starts downloading and installing `release` (see the module docs), on
    /// a thread of its own; `false` when an update is already under way, or
    /// the thread could not start. Never blocks.
    pub fn start(&self, release: &UpdateInfo) -> bool {
        let cancel = Arc::new(AtomicBool::new(false));
        let generation = {
            let mut s = self.state();
            if s.phase.busy() {
                return false;
            }
            s.generation += 1;
            s.phase = Phase::Downloading {
                done: 0,
                total: release.dmg.as_ref().map_or(0, |d| d.size),
            };
            s.version = Some(release.version.clone());
            s.cancel = Some(Arc::clone(&cancel));
            s.generation
        };
        self.inner.notify();
        DiagnosticsLog::instance().log("update", &format!("start: {}", release.version));
        let release = release.clone();
        let spawned = self
            .inner
            .spawn(move |inner| inner.attempt(generation, &release, &cancel));
        if let Err(e) = spawned {
            self.inner.finish(
                generation,
                Phase::Failed(format!("couldn\u{2019}t start the update: {e}")),
            );
            return false;
        }
        true
    }

    /// The user stays in Vocara, asked about something as it quit for the
    /// relaunch: the update is called off, and the phase back to idle at once
    /// (from where "Update now" starts afresh). Left relaunching, it kept
    /// REC off for the rest of the run ([`Self::unless_installing`]), and
    /// swapped the app under a quit some minutes later that nobody asked to
    /// relaunch. Nothing when no relaunch is due. Never blocks.
    pub fn stay(&self) {
        let call_off = {
            let mut s = self.state();
            if s.phase != Phase::Relaunching {
                return;
            }
            s.phase = Phase::Idle;
            s.call_off.take()
        };
        DiagnosticsLog::instance().log("update", "called off: Vocara stays");
        self.inner.notify();
        if let Some(call_off) = call_off {
            // Off the UI thread: it deletes a whole app. Without a thread the
            // helper swaps the app at the next quit, or gives up waiting.
            let _ = self.inner.spawn(move |_| call_off());
        }
    }

    /// Cancels the download under way: the phase is back to idle at once
    /// (from where "Update now" starts afresh), and the transfer stops at its
    /// next read, taking its private directory with it. `false` when no
    /// download is under way: an install is not stopped half way.
    pub fn cancel(&self) -> bool {
        {
            let mut s = self.state();
            if !matches!(s.phase, Phase::Downloading { .. } | Phase::WaitingForWork) {
                return false;
            }
            if let Some(cancel) = s.cancel.take() {
                cancel.store(true, Ordering::SeqCst);
            }
            // The attempt's late reports — a transfer that ended just as
            // Cancel was pressed — land on an attempt that is over.
            s.generation += 1;
            s.phase = Phase::Idle;
        }
        DiagnosticsLog::instance().log("update", "download cancelled");
        self.inner.notify();
        true
    }

    /// Puts a failure away (the banner's dismiss): back to idle.
    pub fn dismiss_failure(&self) {
        {
            let mut s = self.state();
            if !matches!(s.phase, Phase::Failed(_)) {
                return;
            }
            s.phase = Phase::Idle;
        }
        self.inner.notify();
    }

    /// Registers `listener`, called (on whatever thread) after every change
    /// of the phase.
    pub fn add_listener(&self, listener: Box<dyn Fn() + Send + Sync>) -> ListenerId {
        let id = ListenerId(self.inner.next_listener.fetch_add(1, Ordering::Relaxed));
        self.inner
            .listeners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((id, Arc::from(listener)));
        id
    }

    /// Unregisters a listener.
    pub fn remove_listener(&self, id: ListenerId) {
        self.inner
            .listeners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(l, _)| *l != id);
    }

    /// Waits until no update thread runs any more — a cancelled one
    /// included, which may still be cleaning up — for at most `timeout`;
    /// whether none does. For tests, and anything that must see the files
    /// settle.
    pub fn wait_for_workers(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut workers = self.inner.workers_lock();
        while *workers > 0 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return false;
            }
            workers = self
                .inner
                .workers_done
                .wait_timeout(workers, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        true
    }
}

/// Whether work the relaunch's quit would cut short is in flight (what the
/// app's installs wait on, [`SelfUpdate::production`]):
///
/// - a take being armed, recorded or saved, or any save the quit holds for
///   ([`RecordingFinalizer::has_active`], its holds included): the quit
///   stops the take where it is, and waits for a save only so long;
/// - anything landing on a practice ([`RecordingFinalizer::any_landing`]):
///   an import being copied, transcoded, analyzed and saved, and every other
///   edit behind a song page's busy gate, which the quit does not wait for
///   at all;
/// - a source separation running ([`SeparationQuitGuard::has_active`]),
///   which the quit kills, its minutes of work lost.
pub fn work_in_flight(finalizer: &RecordingFinalizer, separations: &SeparationQuitGuard) -> bool {
    finalizer.has_active() || finalizer.any_landing() || separations.has_active()
}

/// Counts an update thread out however it ends.
struct WorkerDone<'a>(&'a Inner);

impl Drop for WorkerDone<'_> {
    fn drop(&mut self) {
        self.0.worker_ended();
    }
}

/// How an attempt ended, before its phase is written.
enum Outcome {
    /// Cancelled: the phase moved on already.
    Cancelled,
    /// This copy cannot replace itself, and why.
    Blocked(String),
    Failed(String),
    /// The helper waits for Vocara to exit, or to be called off.
    Installed(CallOff),
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn workers_lock(&self) -> MutexGuard<'_, usize> {
        self.workers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs `work` on a thread of its own, counted while it runs
    /// ([`SelfUpdate::wait_for_workers`]).
    fn spawn(self: &Arc<Self>, work: impl FnOnce(&Inner) + Send + 'static) -> io::Result<()> {
        *self.workers_lock() += 1;
        let inner = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("self-update".into())
            .spawn(move || {
                let _done = WorkerDone(&inner);
                work(&inner);
            });
        if spawned.is_err() {
            self.worker_ended();
        }
        spawned.map(drop)
    }

    fn worker_ended(&self) {
        let mut workers = self.workers_lock();
        *workers = workers.saturating_sub(1);
        self.workers_done.notify_all();
    }

    /// Calls every listener, with no lock held (a listener may read the
    /// phase).
    fn notify(&self) {
        let listeners: Vec<Listener> = self
            .listeners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(_, l)| Arc::clone(l))
            .collect();
        for listener in listeners {
            listener();
        }
    }

    /// Sets the phase of attempt `generation`, unless it is over (cancelled,
    /// superseded): then its result is dropped.
    fn finish(&self, generation: u64, phase: Phase) {
        {
            let mut s = self.state();
            if s.generation != generation {
                return;
            }
            s.cancel = None;
            s.phase = phase;
        }
        self.notify();
    }

    /// Whether attempt `generation` is still the one under way.
    fn current(&self, generation: u64) -> bool {
        self.state().generation == generation
    }

    /// One attempt, on its own thread: see the module docs.
    fn attempt(&self, generation: u64, release: &UpdateInfo, cancel: &AtomicBool) {
        let outcome = self.run(generation, release, cancel);
        let log = DiagnosticsLog::instance();
        match outcome {
            Outcome::Cancelled => {}
            Outcome::Blocked(reason) => {
                log.log("update", "this copy cannot update itself");
                {
                    let mut s = self.state();
                    s.blocker.get_or_insert(Some(reason));
                }
                self.finish(generation, Phase::Idle);
            }
            Outcome::Failed(reason) => {
                log.log("update", "not installed");
                self.finish(generation, Phase::Failed(reason));
            }
            Outcome::Installed(call_off) => {
                log.log(
                    "update",
                    &format!("staged {}; relaunching", release.version),
                );
                self.state().call_off = Some(call_off);
                self.finish(generation, Phase::Relaunching);
            }
        }
    }

    fn run(&self, generation: u64, release: &UpdateInfo, cancel: &AtomicBool) -> Outcome {
        // Asked again rather than taken on an earlier answer's word: the
        // install re-checks all of it too, but an attempt that cannot
        // complete must stop before the download, not after it.
        let blocker = self.installer.blocker();
        self.state().blocker = Some(blocker.clone());
        if let Some(reason) = blocker {
            return Outcome::Blocked(reason);
        }
        let Some(dmg) = &release.dmg else {
            return Outcome::Blocked(NO_IMAGE.to_string());
        };
        // The manifest's parser refused any other address already; checked
        // again where it is fetched.
        if !is_release_asset_url(&dmg.url) {
            return Outcome::Failed(format!(
                "a download from outside Vocara\u{2019}s releases was blocked: {}",
                dmg.url
            ));
        }
        let updates = match (self.updates_dir)() {
            Ok(dir) => dir,
            Err(e) => {
                return Outcome::Failed(format!(
                    "no data directory to download the update into ({e})"
                ))
            }
        };
        let dest = match files::create_download_dest(&updates, &release.version) {
            Ok(dest) => dest,
            Err(e) => return Outcome::Failed(e),
        };
        // The first bytes are reported at once (the bar starts moving), the
        // last ones too, and in between at most every PROGRESS_INTERVAL.
        let mut last: Option<Instant> = None;
        let downloaded =
            download::download_to(&*self.transport, &dmg.url, &dest, dmg, cancel, |done| {
                if done == dmg.size || last.is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL) {
                    last = Some(Instant::now());
                    self.progress(generation, done, dmg.size);
                }
            });
        if let Err(e) = downloaded {
            files::discard_download(&dest);
            if cancel.load(Ordering::SeqCst) || !self.current(generation) {
                return Outcome::Cancelled;
            }
            return Outcome::Failed(e);
        }
        // Cancelled as the last byte landed: nothing will install it.
        if !self.current(generation) {
            files::discard_download(&dest);
            return Outcome::Cancelled;
        }
        // Not while work the quit would cut short is under way: the
        // install ends with Vocara quitting for the relaunch, and the swap
        // helper waits for that quit only so long.
        if !self.wait_for_work(generation, cancel) {
            files::discard_download(&dest);
            return Outcome::Cancelled;
        }
        // And again right before the helper starts: verifying and staging
        // take seconds, and a take or an import started meanwhile would be
        // cut short all the same.
        let clear_to_swap = || self.wait_for_work(generation, cancel);
        let installed = self.installer.install(&InstallRequest {
            dmg: &dest,
            expected: &release.version,
            running: &self.running,
            updates_dir: &updates,
            clear_to_swap: &clear_to_swap,
        });
        // The image has done its job either way: a success copied the
        // verified app out of it, and a retry downloads afresh.
        files::discard_download(&dest);
        match installed {
            Ok(call_off) => Outcome::Installed(call_off),
            // Cancelled while it waited before the swap: nothing started.
            Err(_) if !self.current(generation) => Outcome::Cancelled,
            Err(e) => Outcome::Failed(e),
        }
    }

    /// Waits while work the relaunch's quit would cut short is in flight, or
    /// text it would lose is unsaved ([`Phase::WaitingForWork`], still
    /// cancellable), then moves attempt
    /// `generation` on to [`Phase::Installing`]; `false`, with nothing
    /// moved on, once it was cancelled.
    ///
    /// The look that lets it go on is taken under the state's lock, in the
    /// same step that moves the phase on: work started only unless the
    /// update is installing ([`SelfUpdate::unless_installing`]) has listed
    /// itself by then, or sees the install and does not start.
    fn wait_for_work(&self, generation: u64, cancel: &AtomicBool) -> bool {
        let mut waiting = false;
        loop {
            let told;
            {
                let mut s = self.state();
                if s.generation != generation || cancel.load(Ordering::SeqCst) {
                    return false;
                }
                let working = (self.work_in_flight)();
                if !working && !s.unsaved_edits {
                    let moved = s.phase != Phase::Installing;
                    s.phase = Phase::Installing;
                    drop(s);
                    if moved {
                        self.notify();
                    }
                    return true;
                }
                s.phase = Phase::WaitingForWork;
                // Said again when the last take is saved and the text alone
                // holds it: the app asks about the text then.
                let by_edits = !working;
                told = waiting && s.held_by_edits == by_edits;
                s.held_by_edits = by_edits;
            }
            if !told {
                if !waiting {
                    DiagnosticsLog::instance().log("update", "waiting for the work under way");
                }
                waiting = true;
                self.notify();
            }
            std::thread::sleep(WORK_POLL);
        }
    }

    /// The download's progress, for the attempt still under way.
    fn progress(&self, generation: u64, done: u64, total: u64) {
        {
            let mut s = self.state();
            if s.generation != generation || !matches!(s.phase, Phase::Downloading { .. }) {
                return;
            }
            s.phase = Phase::Downloading { done, total };
        }
        self.notify();
    }
}

#[cfg(test)]
mod tests;
