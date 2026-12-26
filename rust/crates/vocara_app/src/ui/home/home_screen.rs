//! Port of `ui/home/widgets/home_screen.dart`: the library of song
//! practices, drawn as `DESIGN.md`'s library (the approved `Home.dc.html`):
//! the page's unified toolbar (the app's name, then the New practice,
//! Techniques and Settings icon buttons), the update banner, and under a
//! "Practices" heading with its count, the grid of practice cards with
//! their loading, empty and error states.
//!
//! The cards' waveforms and lengths ([`PracticePreview`]) come from the
//! library's waveform cache, read off the UI thread after every list read
//! (`SongPracticeRepository::list_practice_previews`); until they have come,
//! a card draws its band empty, so the library never waits on them.
//!
//! The view model ([`HomeViewModel`]) holds the list and its commands; this
//! screen runs their effects off the UI thread and lands their outcomes, and
//! owns what Dart's `_HomeScreenState` owned: the open flow and its
//! double-tap guard, the delete queue, the failure toast, and the update
//! auto-check timer.
//!
//! The update auto-check runs only with the user's consent: unanswered, the
//! question "Check for Vocara updates automatically?" is asked instead,
//! once per run, and only once Home is on top with nothing opening (put while
//! a practice was open, it would land over a take being recorded). The
//! answer is kept (`UpdateCheckService::save_auto_check`), and Settings
//! changes it. What stays local runs at mount whatever the answer: a swap
//! that failed after the last run quit for it is reported, and stale
//! downloads are swept (`SelfUpdate::startup`). The banner is the
//! self-update's face (`widgets::update_notice`): "Update now", its
//! download, its install, its failure.
//!
//! Dart's timers (`Timer`, `Future.delayed`) are [`Timer`]s here: the screen
//! lists the delays it is waiting out and [`Screen::subscription`] runs each
//! as a one-shot subscription, so the page leaving the stack cancels them,
//! as `dispose` cancelled the Dart timer (and as `mounted` dropped a delayed
//! continuation). Remote-applied events arrive the same way, from the
//! library's broadcast, for as long as the page is on the stack (covered or
//! not, as the Dart view model listened).
//!
//! Two Flutter overlays draw inside the page here, under its toolbar: the
//! "Loading practice" dialog (a non-dismissible `showDialog` with
//! no result to give, which the app's dialog stack cannot close on a timer)
//! and the SnackBar. The dialog comes in and goes as its `DialogRoute` did
//! (`confirm_dialog::DialogMotion`): it fades out over the library as the
//! practice slides in, taking no input. The studio dialogs (new practice, delete confirmation,
//! update download) go through the app's dialog stack and cover the whole
//! window, as Flutter's dialog routes did.
//!
//! The toast is the page's own while Home is on top and the app shows none;
//! a page Home pushes takes it over (the app keeps it up over that page,
//! `app::messenger`), and a toast Home shows while the app shows one
//! replaces that one (`clearSnackBars`), as under Dart's app-wide
//! `ScaffoldMessenger`. It fades in and out as Material's floating snack bar
//! did, its 2.8 s counted from the end of its entrance (`ui::snack`).

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::ui::core::text;
use iced::alignment::{Horizontal, Vertical};
use iced::futures::{stream, Stream, StreamExt};
use iced::widget::{center, column, container, opaque, responsive, row, stack, Space};
use iced::{Color, Element, Length, Padding, Subscription, Task, Theme};
use vocara_model::models::practice_summary::{PracticePreview, PracticeSummary};
use vocara_model::util::dart_date_time::DateTime;
use vocara_services::app_settings_service::AppSettingsService;
use vocara_services::clock::uses_24_hours;
use vocara_services::persistence::LibraryTrouble;
use vocara_services::recording_finalizer::RecordingFinalizer;
use vocara_services::self_update::SelfUpdate;
use vocara_services::set_aside::SetAside;
use vocara_services::update_check_service::{AutoCheck, UpdateCheckService};
use vocara_store::repositories::SongPracticeRepository;
use vocara_store::sync::sync_engine::RemoteApplied;

use super::view_model::{Effect, HomeViewModel, Landing};
use super::widgets::new_practice_dialog::{new_practice_dialog, rename_practice_dialog};
use super::widgets::practice_project_card::{card_id, practice_project_card};
use super::widgets::recovered_notice::{recovered_notice, CLOSE};
use super::widgets::update_notice::{self, shows_banner, update_notice_banner};
use crate::app::library::{Library, RemoteAppliedBroadcast};
use crate::router::Route;
use crate::services::Services;
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::motion;
use crate::ui::core::theme::{self, alpha, boxed, font, type_scale, Studio};
use crate::ui::core::widgets::confirm_dialog::{
    barrier, ConfirmDialog, DialogMotion, DialogResult, Fade,
};
use crate::ui::core::widgets::controls::icon_button;
use crate::ui::core::widgets::fading_scrollbar::{scrollable, Fading};
use crate::ui::core::widgets::fatal_open_screen::{list_unread, REVEAL_LIBRARY};
use crate::ui::core::widgets::focus_ring::{opened_by_key, Opener};
use crate::ui::core::widgets::focus_traversal::card_grid;
use crate::ui::core::widgets::holds_keyboard::holds_keyboard;
use crate::ui::core::widgets::just_placed::just_placed;
use crate::ui::core::widgets::keyed::keyed;
use crate::ui::core::widgets::line_icon::glyphs;
use crate::ui::core::widgets::slide::inert;
use crate::ui::core::widgets::studio_button::studio_button;
use crate::ui::core::widgets::studio_hint::spinner;
use crate::ui::core::widgets::studio_text::studio_text;
use crate::ui::core::widgets::toolbar;
use crate::ui::core::widgets::trouble_notice::{repair_ends, trouble_notice};
use crate::ui::settings::settings_screen::{settings_changes, SettingsFeed};
use crate::ui::snack::{self, SnackEvent, SnackQueue, SnackStyle, SnackTimer};
use crate::ui::song_practice_detail::view_model::analysis_cache::FinishedAnalyses;
use crate::ui::song_practice_detail::view_model::note_owners::NoteOwnerStore;
use crate::ui::{Screen, SnackBar, Update};
use crate::util::finder::{open_folder, open_in_finder, show_in_finder, SHOW_IN_FINDER};

/// How long after home mounts the once-per-run update auto-check fires: a
/// beat later, so it never competes with first paint.
pub const UPDATE_CHECK_DELAY: Duration = Duration::from_secs(5);

/// The toolbar's + tooltip and the empty page's button.
pub const NEW_PRACTICE: &str = "New practice";

/// How long Home must have been on top, with nothing opening, before it
/// asks whether to check for updates automatically (the question is due
/// once the auto-check found it unanswered).
pub const CONSENT_DELAY: Duration = Duration::from_secs(1);

/// The question, its explanation and its answers.
pub const CONSENT_TITLE: &str = "Check for Vocara updates automatically?";
pub const CONSENT_BODY: &str = "Vocara can ask GitHub for a newer release each time it starts. \
     Nothing about your practices is sent. You can change this, and check for updates yourself, \
     in Settings at any time.";
pub const CONSENT_YES: &str = "Check automatically";
pub const CONSENT_NO: &str = "Don\u{2019}t check";

/// The notice after a launch on default audio settings, their file damaged.
pub const SETTINGS_RESET_TITLE: &str = "Your audio settings were reset";
pub const SETTINGS_RESET_BODY: &str = "Their file was damaged, so your devices, levels and other \
     audio settings are back to their defaults. The damaged file is kept in Vocara\u{2019}s \
     library folder.";

/// The notice when the launch left a library in an older Vocara's sandbox
/// folder (`Services::left_behind`).
pub const LEFT_BEHIND_TITLE: &str = "Another library was found";
pub const LEFT_BEHIND_BODY: &str = "An older version of Vocara kept a separate library in its \
     old folder after this one moved yours. Its recordings are not in the library you see \
     here. Vocara has left it untouched: open the folder to copy anything you need.";
pub const LEFT_BEHIND_SHOW: &str = "Show in Finder";
pub const LEFT_BEHIND_LATER: &str = "Not now";

/// The toast when the answer could not be kept, with why, and
/// [`ASKED_AGAIN`] after it.
const CONSENT_NOT_SAVED: &str = "Your update choice couldn\u{2019}t be saved.";
const ASKED_AGAIN: &str = "Vocara will ask again next time.";

/// How long the "Loading practice" dialog holds before the push (so it
/// never just flashes).
pub const OPENING_HOLD: Duration = Duration::from_millis(1500);

/// The widest the line under an empty or unread list's heading runs.
const STATE_LINE_WIDTH: f32 = 460.0;

/// How long a failure toast stays up.
pub const SNACK_DURATION: Duration = Duration::from_millis(2800);

/// The practice grid's geometry (`SliverGridDelegateWithMaxCrossAxisExtent`,
/// as the Flutter grid: cards at most 280 wide, 16 apart; five across a
/// 1440 px window) and the library's padding (28 above the heading, 32 at
/// the sides and the bottom).
const GRID_MAX_CARD_WIDTH: f32 = 280.0;
const GRID_CARD_HEIGHT: f32 = super::widgets::practice_project_card::HEIGHT;
const GRID_SPACING: f32 = 16.0;
const LIBRARY_PADDING: Padding = Padding {
    top: 28.0,
    right: 32.0,
    bottom: 32.0,
    left: 32.0,
};

/// The toasts.
/// What deleting a practice takes with it: its takes and their audio
/// first (it said "all of its notes", as if the recordings stayed).
pub const DELETE_PRACTICE_BODY: &str =
    "This removes the practice with its takes, recordings and notes. This cannot be undone.";

/// Each with why, or [`TRY_AGAIN`] (`Library::not_saved`).
const CREATE_FAILED: &str = "Couldn\u{2019}t create the practice.";
const DELETE_FAILED: &str = "Couldn\u{2019}t delete the practice.";
const RENAME_FAILED: &str = "Couldn\u{2019}t rename the practice.";
const TRY_AGAIN: &str = "Please try again.";

/// A delay the screen is waiting out (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Timer {
    /// The update auto-check, [`UPDATE_CHECK_DELAY`] after mount.
    UpdateCheck,
    /// The question whether to check automatically, [`CONSENT_DELAY`] after
    /// it became due — run only while Home is on top with nothing opening.
    Consent,
    /// The opening dialog's hold before open `n` pushes its practice.
    Opening(u64),
}

impl Timer {
    /// How long it waits.
    pub fn delay(self) -> Duration {
        match self {
            Timer::UpdateCheck => UPDATE_CHECK_DELAY,
            Timer::Consent => CONSENT_DELAY,
            Timer::Opening(_) => OPENING_HOLD,
        }
    }

    /// What it sends when it fires.
    pub fn message(self) -> Message {
        match self {
            Timer::UpdateCheck => Message::UpdateCheckDue,
            Timer::Consent => Message::ConsentDue,
            Timer::Opening(n) => Message::OpeningElapsed(n),
        }
    }
}

/// Where the notice of what is wrong with the library leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FromTrouble {
    Settings,
    /// The library folder, in Finder.
    Folder,
}

/// What the home screen reacts to.
#[derive(Debug, Clone)]
pub enum Message {
    /// The header's "New practice": ask for a title.
    NewPractice,
    /// The new-practice prompt closed: the trimmed title, or nothing.
    Titled(Option<String>),
    /// The header's "Techniques".
    OpenTechniques,
    /// The header's settings button.
    OpenSettings,
    /// A card's tap: open practice `id`.
    Open(String),
    /// The opening dialog's hold for open `n` is over: push the practice.
    OpeningElapsed(u64),
    /// A card's trash: confirm deleting it.
    Delete {
        id: String,
        title: String,
    },
    /// The delete confirmation closed.
    DeleteConfirmed {
        id: String,
        confirmed: bool,
    },
    /// A card menu's Rename…: ask for the practice's new title.
    Rename {
        id: String,
        title: String,
    },
    /// The rename prompt closed: the trimmed title, or nothing.
    Renamed {
        id: String,
        title: Option<String>,
    },
    /// The error state's Retry.
    Retry,
    /// The error state's way to the library folder.
    RevealLibrary,
    /// A command's outcome came back.
    Landed(Landing),
    /// The cards' previews came back (after a list read).
    Previews(Vec<PracticePreview>),
    /// Nothing of practice `id` is landing any more (a save that outlived
    /// its screen has settled).
    Settled(String),
    /// Sync applied remote rows.
    RemoteApplied(RemoteApplied),
    /// The left-behind library's notice is due, and its answer (show the
    /// folder, or not).
    LeftBehindDue,
    LeftBehindAnswered(bool),
    /// The settings changed, their load at the start of a run included.
    SettingsChanged,
    /// The notice over the settings file that turned out damaged closed:
    /// whether to show it.
    SettingsResetAnswered {
        file: PathBuf,
        show: bool,
    },
    /// Recordings the launch could not put back are due to be told of.
    SetAsideDue,
    /// What is wrong with the library, which is said once a run.
    Trouble(Option<LibraryTrouble>),
    /// That notice closed: whether it was the one kept until it is heard, and
    /// where to go from it, if anywhere.
    TroubleTold {
        kept: bool,
        to: Option<FromTrouble>,
    },
    /// Their notice closed: whether to show the files.
    SetAsideAnswered(bool),
    /// The folder was handed to Finder.
    LeftBehindShown,
    /// The practice list scrolled to this offset (kept, to put the list
    /// back where it was when a page pushed over Home is popped).
    ListScrolled(f32),
    /// Time for the update auto-check.
    UpdateCheckDue,
    /// The auto-check finished (or found no answer to whether it may run):
    /// the banner reads its outcome.
    UpdateChecked(AutoCheck),
    /// Time to ask whether to check for updates automatically.
    ConsentDue,
    /// The question was answered: whether to check automatically.
    ConsentAnswered(bool),
    /// The question was closed unanswered (a barrier tap, Escape): nothing
    /// is kept.
    ConsentDismissed,
    /// The answer was written, or why it could not be.
    ConsentSaved(Result<(), String>),
    /// The self-update's start-up work is done (a failed swap reported,
    /// stale downloads swept).
    UpdaterStarted,
    /// The update banner's buttons.
    Banner(update_notice::Message),
    /// The update download dialog closed.
    DownloadDialogClosed,
    /// Toast `n` has been up long enough.
    SnackExpired(u64),
    /// A frame while a toast enters or leaves.
    SnackFrame(Instant),
    /// Toast `n` was swiped away.
    SnackSwiped(u64),
    /// A frame while the opening dialog comes in or goes.
    DialogFrame(Instant),
}

/// An open in flight: the opening dialog, then the pushed practice until it
/// is popped.
#[derive(Debug, Clone)]
struct Opening {
    /// Which open it is (its timer's key).
    seq: u64,
    /// The practice it opens.
    id: String,
    /// Whether the opening dialog still shows (the push has not happened).
    dialog: bool,
}

/// The home page (see the module docs).
pub struct HomeScreen {
    vm: HomeViewModel,
    /// The library, for the cards' previews.
    repository: Arc<dyn SongPracticeRepository>,
    /// The cards' previews, by practice id (none until the first read of
    /// them lands).
    previews: HashMap<String, PracticePreview>,
    updates: Arc<UpdateCheckService>,
    updater: Arc<SelfUpdate>,
    remote_applied: Arc<RemoteAppliedBroadcast>,
    finalizer: Arc<RecordingFinalizer>,
    /// Which clip each note belongs to, per practice: a deleted practice's
    /// document goes with it.
    note_owners: Arc<NoteOwnerStore>,
    /// As are its analyses.
    finished_analyses: Arc<FinishedAnalyses>,

    /// Guards the open flow against a double-tap: without it a second tap
    /// shows a second dialog and the stale pop lands on the just-pushed
    /// detail route, bouncing the user straight back to Home. Held from the
    /// tap until the pushed practice is popped (Dart's awaited push).
    opening: Option<Opening>,
    opens: u64,
    /// The card a key opened last, which has the ring again once its
    /// practice is left.
    opener: Option<Opener>,

    /// The once-per-app-run update auto-check, deferred a beat after home
    /// mounts so it never competes with first paint. The service itself
    /// makes repeat mounts a no-op; this timer only spaces out the first
    /// one.
    update_check_pending: bool,

    /// The question whether to check for updates automatically is due (the
    /// auto-check found it unanswered): asked once Home is on top with
    /// nothing opening ([`Timer::Consent`]).
    consent_pending: bool,

    /// The practice list's scrollable, and how far down it was last
    /// scrolled: a page pushed over Home takes Home's widgets with it (the
    /// pages beneath are not drawn), so its pop puts the offset back.
    list_id: iced::widget::Id,
    list_scroll: f32,

    /// A library left in an older Vocara's sandbox folder, to tell the user
    /// about once a run.
    left_behind: Option<Arc<crate::services::LeftBehind>>,

    /// Asked whether its file turned out damaged as it loaded.
    settings: Arc<AppSettingsService>,

    /// The recordings this launch could not put back, until their notice
    /// closes (this mount's to tell: `Persistence::take_set_aside`).
    set_aside: Vec<SetAside>,
    library: Arc<Library>,
    /// The title typed for a new practice, until there is one.
    typed: Option<String>,

    /// The failure toasts (one at a time: each replaces the one up).
    snacks: SnackQueue,

    /// The opening dialog's route animation, from its open until it has
    /// gone.
    loading: Option<DialogMotion>,
    /// The last frame's time, what the dialog's drawing reads.
    now: Instant,

    /// Deletes confirmed while another one still ran, in the order they were
    /// confirmed: each runs once the one before it is done.
    queued_deletes: VecDeque<String>,
}

impl std::fmt::Debug for HomeScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HomeScreen")
            .field("vm", &self.vm)
            .field("opening", &self.opening)
            .field("snacks", &self.snacks)
            .finish_non_exhaustive()
    }
}

/// Runs a view-model effect on a blocking thread; its outcome comes back as
/// [`Message::Landed`].
fn run(effect: Effect) -> Task<Message> {
    match effect {
        Effect::Load(run) => run.into_task(|o| Message::Landed(Landing::Loaded(o))),
        Effect::Create(run) => run.into_task(|o| Message::Landed(Landing::Created(Box::new(o)))),
        Effect::Delete { id, run } => {
            run.into_task(move |outcome| Message::Landed(Landing::Deleted { id, outcome }))
        }
        Effect::Rename { id, run } => run.into_task(move |outcome| {
            Message::Landed(Landing::Renamed {
                id,
                outcome: Box::new(outcome),
            })
        }),
    }
}

fn run_all(effects: impl IntoIterator<Item = Option<Effect>>) -> Task<Message> {
    Task::batch(effects.into_iter().flatten().map(run))
}

impl HomeScreen {
    /// The home page over the app's services: its view model starts the
    /// first list read at once, the self-update's start-up work runs (once
    /// per run, off the UI thread), and the update auto-check timer starts.
    pub fn new(services: &Services) -> (Self, Task<Message>) {
        let finalizer = RecordingFinalizer::instance();
        let (vm, first) = HomeViewModel::new(services.song_repo.clone(), Arc::clone(&finalizer));
        let screen = HomeScreen {
            vm,
            repository: services.song_repo.clone(),
            previews: HashMap::new(),
            updates: services.update_check.clone(),
            updater: services.self_update.clone(),
            remote_applied: services.library.remote_applied.clone(),
            finalizer,
            note_owners: Arc::clone(&services.note_owners),
            finished_analyses: Arc::clone(&services.finished_analyses),
            opening: None,
            opens: 0,
            opener: None,
            update_check_pending: true,
            consent_pending: false,
            list_id: iced::widget::Id::unique(),
            list_scroll: 0.0,
            left_behind: services.left_behind.clone(),
            settings: services.app_settings.clone(),
            set_aside: services.library.persistence().take_set_aside(),
            library: Arc::clone(&services.library),
            typed: None,
            snacks: SnackQueue::new(),
            loading: None,
            now: Instant::now(),
            queued_deletes: VecDeque::new(),
        };
        let updater = Arc::clone(&screen.updater);
        let startup = Task::perform(crate::util::blocking(move || updater.startup()), |_| {
            Message::UpdaterStarted
        });
        let notice = match &screen.left_behind {
            Some(left) if left.claim_notice() => Task::done(Message::LeftBehindDue),
            _ => Task::none(),
        };
        let recovered = if screen.set_aside.is_empty() {
            Task::none()
        } else {
            Task::done(Message::SetAsideDue)
        };
        let library = Arc::clone(&services.library);
        let trouble = Task::perform(
            crate::util::blocking(move || library.persistence().take_trouble()),
            |trouble| Message::Trouble(trouble.ok().flatten()),
        );
        (
            screen,
            Task::batch([run(first), startup, notice, recovered, trouble]),
        )
    }

    /// The view model.
    pub fn vm(&self) -> &HomeViewModel {
        &self.vm
    }

    /// The delays the screen is waiting out now.
    pub fn timers(&self) -> Vec<Timer> {
        let mut timers = Vec::new();
        if self.update_check_pending {
            timers.push(Timer::UpdateCheck);
        }
        if self.consent_pending && self.opening.is_none() {
            timers.push(Timer::Consent);
        }
        if let Some(o) = self.opening.as_ref().filter(|o| o.dialog) {
            timers.push(Timer::Opening(o.seq));
        }
        timers
    }

    /// The practice being opened (the open guard), if any.
    pub fn opening(&self) -> Option<&str> {
        self.opening.as_ref().map(|o| o.id.as_str())
    }

    /// The toast on screen, if any.
    pub fn snack(&self) -> Option<&str> {
        self.snacks.current().map(|s| s.text.as_str())
    }

    /// The toast's timer, while one is up.
    pub fn snack_timer(&self) -> Option<SnackTimer> {
        self.snacks.timer()
    }

    /// Opens practice `id`: the "Loading practice" dialog over the library
    /// for a beat ([`OPENING_HOLD`]), then the push. A rapid second tap
    /// while one open is in flight is ignored.
    fn open_detail(&mut self, id: String) {
        if self.opening.is_some() {
            return; // ignore a rapid second tap while one open is in flight
        }
        self.opener = opened_by_key(card_id(&id));
        self.opens += 1;
        self.opening = Some(Opening {
            seq: self.opens,
            id,
            dialog: true,
        });
        self.loading = Some(DialogMotion::opening(Instant::now()));
        // The practice's audio engine is built while the dialog holds, off
        // the UI thread: built as the page is pushed, opening the output
        // (longer for Bluetooth headphones waking up) stalled its transition.
        vocara_services::playback_engine_factory::prewarm_playback_engine();
    }

    /// The opening dialog's fade, while it is drawn.
    pub fn loading_fade(&self, now: Instant) -> Option<Fade> {
        self.loading.as_ref().map(|m| m.fade(now))
    }

    /// Whether the opening dialog comes in or goes at `now`.
    pub fn is_animating(&self, now: Instant) -> bool {
        self.loading.as_ref().is_some_and(|m| m.is_animating(now))
    }

    /// Whether the screen wants frames at `now`: until a frame at or past
    /// the dialog's end has been handled, which is what lets a dialog that
    /// went go (see `Message::DialogFrame`). Judged by `now` alone, the
    /// frames stopped whenever the clock passed the end before the last
    /// frame was handled (likely while the practice it opens is built): the
    /// dialog stayed drawn, faded to a ghost, over Home for good.
    pub fn wants_frames(&self, now: Instant) -> bool {
        self.is_animating(now) || self.is_animating(self.now)
    }

    /// Surfaces create/delete failures as a transient toast the moment the
    /// command settles (mirrors the detail screen's SnackBar pattern).
    /// Without this, a failed mutation is silently dropped and the UI
    /// diverges from SQLite.
    ///
    /// A rename that failed is the user's edit lost: it is also `failed`, for
    /// the app to say before it quits.
    fn on_mutation_result(&mut self, failed: &mut Vec<String>) -> Vec<Option<Effect>> {
        let mut effects = Vec::new();
        if self.vm.create_project().error() {
            self.show_not_saved(CREATE_FAILED);
            effects.push(self.vm.clear_create_result());
        }
        if self.vm.delete_project().error() {
            self.show_not_saved(DELETE_FAILED);
            effects.push(self.vm.clear_delete_result());
        }
        if self.vm.rename_failed() {
            failed.push(self.show_not_saved(RENAME_FAILED));
            effects.push(self.vm.clear_rename_result());
        }
        effects
    }

    /// The update check, off the UI thread: the automatic one (`auto`: only
    /// with the user's consent, once per run) or the one a yes to the
    /// question just asked for. When it finds a release, whether this copy
    /// can replace itself is found out too (`SelfUpdate::prepare`, which on
    /// a Mac runs `codesign`), so the banner offers "Update now" or the
    /// release page from the start.
    fn check(&self, auto: bool) -> Task<Message> {
        let updates = Arc::clone(&self.updates);
        let updater = Arc::clone(&self.updater);
        Task::perform(
            crate::util::blocking(move || {
                let outcome = if auto {
                    updates.auto_check()
                } else {
                    updates.check();
                    AutoCheck::Checked
                };
                if updates.available().is_some() {
                    updater.prepare();
                }
                outcome
            }),
            // A panic in the check said nothing either.
            |outcome| Message::UpdateChecked(outcome.unwrap_or(AutoCheck::Checked)),
        )
    }

    /// Shows [said], what wasn't saved, with why, and returns it.
    fn show_not_saved(&mut self, said: &str) -> String {
        let message = self.library.not_saved(said, TRY_AGAIN);
        self.show_error(&message);
        message
    }

    /// Replaces any toast on screen with `message` (`clearSnackBars`, then
    /// `showSnackBar`).
    fn show_error(&mut self, message: &str) {
        let bar = SnackBar::new(
            message,
            SNACK_DURATION,
            true,
            SnackStyle::Floating,
            snack_bar,
        );
        self.snacks.show(bar, snack::now());
    }

    /// Reads the cards' previews off the UI thread.
    fn load_previews(&self) -> Task<Message> {
        let repository = Arc::clone(&self.repository);
        Task::perform(
            crate::util::blocking(move || repository.list_practice_previews()),
            |outcome| Message::Previews(outcome.ok().and_then(Result::ok).unwrap_or_default()),
        )
    }

    fn landed(&mut self, landing: Landing) -> Update<Message> {
        let listed = matches!(&landing, Landing::Loaded(Ok(_)));
        let created = match &landing {
            Landing::Created(outcome) => match &**outcome {
                Ok(practice) => Some(practice.id.clone()),
                Err(_) => None,
            },
            _ => None,
        };
        let mutation = !matches!(landing, Landing::Loaded(_));
        if let Landing::Deleted {
            id,
            outcome: Ok(()),
        } = &landing
        {
            self.note_owners.forget(id);
            self.finished_analyses.forget_practice(id);
        }
        let mut effects: Vec<Option<Effect>> =
            self.vm.land(landing).into_iter().map(Some).collect();
        let mut failed = Vec::new();
        if mutation {
            effects.extend(self.on_mutation_result(&mut failed));
        }
        // One delete at a time: the next one confirmed meanwhile runs once
        // this one is done.
        if !self.vm.delete_project().running() {
            if let Some(id) = self.queued_deletes.pop_front() {
                effects.push(self.vm.execute_delete(id));
            }
        }
        // A practice created from the prompt opens at once.
        if let Some(id) = created {
            self.typed = None;
            self.open_detail(id);
        }
        // Each list read brings the cards' previews after it.
        let mut task = run_all(effects);
        if listed {
            task = Task::batch([task, self.load_previews()]);
        }
        Update {
            failed,
            ..Update::task(task)
        }
    }

    /// The page's toolbar (`DESIGN.md`, the library): the app's name, then
    /// its three actions as toolbar icon buttons of one optical size, in
    /// `TEXT_SECONDARY`, each with its tooltip.
    fn header(&self) -> Element<'_, Message> {
        toolbar::page_toolbar(
            row![
                // 12 past the toolbar's inset (92 px in, past the traffic
                // lights).
                container(toolbar::title("Vocara")).padding(Padding {
                    left: 12.0,
                    ..Padding::ZERO
                }),
                Space::new().width(Length::Fill),
                icon_button(glyphs::PLUS, Message::NewPractice).tooltip(NEW_PRACTICE),
                icon_button(glyphs::TECHNIQUES, Message::OpenTechniques).tooltip("Techniques"),
                icon_button(glyphs::SETTINGS, Message::OpenSettings).tooltip("Settings"),
            ]
            .spacing(14)
            .align_y(Vertical::Center),
        )
    }

    /// Puts the practice list back at the offset it was last scrolled to.
    fn restore_list_scroll(&self) -> Task<Message> {
        iced::widget::operation::scroll_to(
            self.list_id.clone(),
            iced::widget::scrollable::AbsoluteOffset {
                x: None,
                y: Some(self.list_scroll),
            },
        )
    }

    /// The list, or what stands in for it. Each swaps in place for
    /// another as a click changes it (the list where Retry was, the empty
    /// state's New practice where the last card's Delete dialog was), and
    /// takes no second click of that click's double click (a card's open).
    /// So does the list as the update banner over it comes or goes
    /// (`banner`): dismissed, it moved the cards up under the pointer, and
    /// a quick second click on its cross opened the card or asked to
    /// delete it.
    fn body(&self, banner: bool) -> Element<'_, Message> {
        let vm = &self.vm;
        if vm.load().running() && vm.projects().is_empty() {
            return center(spinner(36.0, 4.0, Studio::TEXT_SECONDARY)).into();
        }
        // A failed list read must read as an error (with Retry), never
        // collapse into the empty state — otherwise a load failure looks
        // like "No practices yet".
        if vm.load().error() && vm.projects().is_empty() {
            let why = list_unread(vm.load().failure());
            return just_placed(("error", banner), error_state(why));
        }
        if vm.projects().is_empty() {
            return just_placed(("empty", banner), empty_state());
        }
        just_placed(
            ("list", banner),
            practice_grid(vm.projects(), &self.previews, &self.list_id),
        )
    }
}

impl Screen for HomeScreen {
    type Message = Message;

    fn update(&mut self, message: Message, services: &Services) -> Update<Message> {
        match message {
            Message::NewPractice => {
                let mut prompt = new_practice_dialog();
                // The title of one that couldn't be created is still there.
                if !self.vm.create_project().running() {
                    if let Some(title) = self.typed.take() {
                        prompt = prompt.initial(title);
                    }
                }
                Update::dialog(prompt, |r| Message::Titled(r.text()))
            }
            Message::Titled(None) => Update::none(),
            Message::Titled(Some(title)) => {
                self.typed = Some(title.clone());
                run_all([self.vm.execute_create(title)]).into()
            }
            Message::OpenTechniques => Update::push(Route::Techniques),
            Message::OpenSettings => Update::push(Route::Settings),
            Message::Open(id) => {
                self.open_detail(id);
                Update::none()
            }
            Message::OpeningElapsed(seq) => match &mut self.opening {
                Some(o) if o.seq == seq && o.dialog => {
                    // Close the dialog, then enter.
                    o.dialog = false;
                    if let Some(loading) = &mut self.loading {
                        loading.close(Instant::now());
                    }
                    Update::push(Route::Song { id: o.id.clone() })
                }
                _ => Update::none(),
            },
            Message::Delete { id, title } => Update::dialog(
                ConfirmDialog::new(format!("Delete \u{201c}{title}\u{201d}?"))
                    .body(DELETE_PRACTICE_BODY),
                move |r| Message::DeleteConfirmed {
                    id,
                    confirmed: r.confirmed(),
                },
            ),
            Message::DeleteConfirmed {
                confirmed: false, ..
            } => Update::none(),
            Message::DeleteConfirmed {
                id,
                confirmed: true,
            } => {
                // One delete at a time, and the command drops a call made
                // while it runs: one confirmed while another still ran was
                // ignored, its card left with no word said. It runs once that
                // one is done instead (as the technique library's do).
                if self.vm.delete_project().running() {
                    self.queued_deletes.push_back(id);
                    Update::none()
                } else {
                    run_all([self.vm.execute_delete(id)]).into()
                }
            }
            Message::Rename { id, title } => {
                Update::dialog(rename_practice_dialog(&title), move |r| Message::Renamed {
                    id,
                    title: r.text(),
                })
            }
            Message::Renamed { title: None, .. } => Update::none(),
            Message::Renamed {
                id,
                title: Some(title),
            } => run_all([self.vm.execute_rename(id, title)]).into(),
            Message::Retry => run_all([self.vm.execute_load()]).into(),
            Message::RevealLibrary => {
                open_in_finder(services.library.folder().to_path_buf()).into()
            }
            Message::Landed(landing) => self.landed(landing),
            Message::Previews(previews) => {
                self.previews = previews.into_iter().map(|p| (p.id.clone(), p)).collect();
                Update::none()
            }
            // A load running now may have read before the landing: refresh
            // owes one after it.
            Message::Settled(_) => run_all([self.vm.refresh()]).into(),
            Message::RemoteApplied(event) => run_all([self.vm.on_remote_applied(&event)]).into(),
            Message::LeftBehindDue => Update::dialog(
                ConfirmDialog::new(LEFT_BEHIND_TITLE)
                    .body(LEFT_BEHIND_BODY)
                    .confirm_label(LEFT_BEHIND_SHOW)
                    .cancel_label(LEFT_BEHIND_LATER)
                    .harmless()
                    .icon(Icon::Library),
                |result| Message::LeftBehindAnswered(result.confirmed()),
            ),
            Message::LeftBehindAnswered(show) => {
                let Some(folder) = self
                    .left_behind
                    .as_ref()
                    .filter(|_| show)
                    .map(|left| left.folder.clone())
                else {
                    return Update::none();
                };
                Update::task(Task::perform(
                    crate::util::blocking(move || open_folder(&folder)),
                    |_| Message::LeftBehindShown,
                ))
            }
            Message::LeftBehindShown => Update::none(),
            Message::SettingsChanged => match self.settings.take_reset() {
                Some(file) => Update::dialog(
                    ConfirmDialog::new(SETTINGS_RESET_TITLE)
                        .body(SETTINGS_RESET_BODY)
                        .confirm_label(SHOW_IN_FINDER)
                        .cancel_label(CLOSE)
                        .harmless(),
                    |result| Message::SettingsResetAnswered {
                        file,
                        show: result.confirmed(),
                    },
                ),
                None => Update::none(),
            },
            Message::SettingsResetAnswered { file, show } => {
                let settings = Arc::clone(&self.settings);
                let heard =
                    Task::future(crate::util::blocking(move || settings.acknowledge_reset()))
                        .discard();
                let shown = if show {
                    show_in_finder(vec![file])
                } else {
                    Task::none()
                };
                Update::task(Task::batch([heard, shown]))
            }
            Message::Trouble(None) => Update::none(),
            Message::Trouble(Some(trouble)) => {
                let kept = trouble.is_told_once();
                let to = match repair_ends(&trouble) {
                    true => FromTrouble::Settings,
                    false => FromTrouble::Folder,
                };
                let notice = trouble_notice(&trouble, services.library.folder());
                Update::dialog(notice, move |result| Message::TroubleTold {
                    kept,
                    to: result.confirmed().then_some(to),
                })
            }
            Message::TroubleTold { kept, to } => {
                let library = Arc::clone(&services.library);
                let told = match kept {
                    true => Task::future(crate::util::blocking(move || {
                        library.persistence().trouble_told()
                    }))
                    .discard(),
                    false => Task::none(),
                };
                match to {
                    Some(FromTrouble::Settings) => Update::push(Route::Settings).and_task(told),
                    Some(FromTrouble::Folder) => Update::task(Task::batch([
                        told,
                        open_in_finder(services.library.folder().to_path_buf()),
                    ])),
                    None => Update::task(told),
                }
            }
            Message::SetAsideDue => Update::dialog(
                recovered_notice(
                    &self.set_aside,
                    &DateTime::now(),
                    uses_24_hours().unwrap_or(false),
                ),
                |result| Message::SetAsideAnswered(result.confirmed()),
            ),
            Message::SetAsideAnswered(show) => {
                let told = std::mem::take(&mut self.set_aside);
                let files = told.iter().map(|kept| kept.path.clone()).collect();
                let heard = Task::future(crate::util::blocking(move || {
                    vocara_services::set_aside::acknowledge(&told)
                }))
                .discard();
                let shown = if show {
                    show_in_finder(files)
                } else {
                    Task::none()
                };
                Update::task(Task::batch([heard, shown]))
            }
            Message::ListScrolled(y) => {
                self.list_scroll = y;
                Update::none()
            }
            Message::UpdateCheckDue => {
                if !self.update_check_pending {
                    return Update::none();
                }
                self.update_check_pending = false;
                // The check swallows every failure; it contacts nothing
                // unless the user agreed (`AutoCheck`).
                self.check(true).into()
            }
            Message::UpdateChecked(AutoCheck::Unanswered) => {
                // Once per run, however often Home mounts.
                self.consent_pending = self.updates.claim_consent_question();
                Update::none()
            }
            Message::UpdateChecked(_) | Message::DownloadDialogClosed | Message::UpdaterStarted => {
                Update::none()
            }
            Message::ConsentDue => {
                // Answered meanwhile (Settings' switch, while Home was
                // covered): asking now would put a "no" over that answer.
                if !std::mem::take(&mut self.consent_pending)
                    || self.updates.auto_check_preference_now().is_some()
                {
                    return Update::none();
                }
                // Only the two buttons answer: a stray click on the barrier,
                // or Escape, leaves the question for the next launch.
                Update::dialog(
                    ConfirmDialog::new(CONSENT_TITLE)
                        .body(CONSENT_BODY)
                        .confirm_label(CONSENT_YES)
                        .cancel_label(CONSENT_NO)
                        .harmless()
                        .icon(Icon::RefreshCw)
                        .answered_by_buttons(),
                    |result| match result {
                        DialogResult::Closed => Message::ConsentDismissed,
                        answer => Message::ConsentAnswered(answer.confirmed()),
                    },
                )
            }
            Message::ConsentAnswered(enabled) => {
                // Kept at once (Settings' switch reads it), written off the
                // UI thread; a yes checks now — what the user just agreed
                // to, and the check this run passed on.
                self.updates.set_auto_check(enabled);
                let updates = Arc::clone(&self.updates);
                let save = Task::perform(
                    crate::util::blocking(move || {
                        updates.save_auto_check().map_err(|e| e.to_string())
                    }),
                    |saved| Message::ConsentSaved(saved.and_then(|s| s)),
                );
                let check = if enabled {
                    self.check(false)
                } else {
                    Task::none()
                };
                Task::batch([save, check]).into()
            }
            // Nothing kept: the next launch asks again.
            Message::ConsentDismissed => Update::none(),
            Message::ConsentSaved(saved) => {
                if saved.is_err() {
                    let said = self.library.not_saved(CONSENT_NOT_SAVED, "");
                    self.show_error(&format!("{said} {ASKED_AGAIN}"));
                }
                Update::none()
            }
            Message::Banner(message) => {
                match update_notice::update(&self.updates, &self.updater, message) {
                    Some(dialog) => Update::dialog(dialog, |_| Message::DownloadDialogClosed),
                    None => Update::none(),
                }
            }
            Message::SnackExpired(seq) => {
                self.snacks.expired(seq, snack::now());
                Update::none()
            }
            Message::SnackFrame(at) => {
                self.snacks.frame(at);
                Update::none()
            }
            Message::SnackSwiped(seq) => {
                self.snacks.swiped(seq, snack::now());
                Update::none()
            }
            Message::DialogFrame(at) => {
                self.now = self.now.max(at);
                if self.loading.as_ref().is_some_and(|m| m.is_gone(self.now)) {
                    self.loading = None;
                }
                Update::none()
            }
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let page = column![
            self.header(),
            update_notice_banner(&self.updates, &self.updater).map(Message::Banner),
            container(self.body(shows_banner(&self.updates, &self.updater)))
                .width(Length::Fill)
                .height(Length::Fill),
        ];
        // The arrow keys go from card to card.
        let mut layers = stack![container(card_grid(page))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::page)];
        if let Some(snacks) = self.snacks.view() {
            layers = layers.push(snacks.map(snack_message));
        }
        if let Some(fade) = self.loading_fade(self.now) {
            let dialog = opening_dialog(fade);
            // Going, it takes no input. Up, it keeps the keyboard from the
            // cards it covers.
            let open = self.opening.as_ref().is_some_and(|o| o.dialog);
            layers = layers.push(if open {
                holds_keyboard(dialog)
            } else {
                inert(dialog)
            });
        }
        layers.into()
    }

    fn subscription(&self, on_top: bool) -> Subscription<Message> {
        let mut subscriptions: Vec<Subscription<Message>> = self
            .timers()
            .into_iter()
            // The question waits for Home to be on top: put over a practice,
            // it would land on a take being recorded.
            .filter(|timer| on_top || *timer != Timer::Consent)
            .map(|timer| Subscription::run_with(timer, timer_stream))
            .collect();
        subscriptions.push(self.snacks.subscription().map(snack_message));
        subscriptions
            .push(motion::frames(self.wants_frames(Instant::now())).map(Message::DialogFrame));
        if on_top {
            // For the notice over settings that were reset, which waits as
            // the question does.
            subscriptions.push(
                Subscription::run_with(SettingsFeed(Arc::clone(&self.settings)), settings_feed)
                    .map(|()| Message::SettingsChanged),
            );
        }
        // Freshness reloads when sync applies remote rows; with no sync
        // configured the stream simply never fires.
        subscriptions.push(
            Subscription::run_with(Feed(Arc::clone(&self.remote_applied)), feed_stream)
                .map(Message::RemoteApplied),
        );
        Subscription::batch(subscriptions)
    }

    /// The pushed practice was popped (Dart's awaited push completed).
    fn returned(&mut self, _services: &Services) -> Update<Message> {
        // Shown again: a card renamed on the last visit goes where the
        // store lists it (it stayed put meanwhile, under the pointer).
        self.vm.release_order();
        // Back where it was, and the card a key opened with the ring: the
        // pushed page took the list's widgets.
        let ring = self.opener.take().map_or_else(Task::none, Opener::back);
        let restore = self.restore_list_scroll().chain(ring);
        let opening = match self.opening.take() {
            Some(o) if !o.dialog => o,
            other => {
                // Not the practice this screen pushed (Techniques and
                // Settings were not awaited).
                self.opening = other;
                return Update::task(restore);
            }
        };
        // A take stopped there (or an import, a delete) can outlive the
        // screen, and the list read now may not hold it: read it again once
        // it has landed, without holding the open guard meanwhile. Asked
        // before this read: one landing while it reads may not be in it, and
        // is no longer landing after.
        let landing = self.finalizer.is_landing(&opening.id);
        let mut update = Update::task(run_all([self.vm.refresh()]));
        if landing {
            let finalizer = Arc::clone(&self.finalizer);
            let id = opening.id;
            update = update.and_task(Task::perform(
                crate::util::blocking({
                    let id = id.clone();
                    move || finalizer.settled(&id)
                }),
                move |_| Message::Settled(id),
            ));
        }
        update.and_task(restore)
    }

    fn dispose(&mut self, _services: &Services) {
        self.vm.dispose();
    }

    /// The toast, for the time it has left; it replaced the ones before it.
    fn take_snack_bars(&mut self) -> Vec<SnackBar> {
        self.snacks.take(snack::now())
    }
}

/// A timer's one-shot stream: its message after its delay, then nothing.
fn timer_stream(timer: &Timer) -> impl Stream<Item = Message> {
    let (delay, message) = (timer.delay(), timer.message());
    stream::once(async move {
        tokio::time::sleep(delay).await;
        message
    })
    .chain(stream::pending())
}

/// The library's remote-applied broadcast, as a subscription's identity
/// (the broadcast itself, by address).
#[derive(Clone)]
struct Feed(Arc<RemoteAppliedBroadcast>);

impl Hash for Feed {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.0).hash(state);
    }
}

fn feed_stream(feed: &Feed) -> impl Stream<Item = RemoteApplied> {
    feed.0.subscribe()
}

/// The settings' changes, one at the start for what changed before it: their
/// load runs on a thread of its own, and may be over by then.
fn settings_feed(feed: &SettingsFeed) -> impl Stream<Item = ()> {
    stream::once(std::future::ready(())).chain(settings_changes(feed))
}

/// How many cards fit across `width` (`SliverGridDelegateWithMax
/// CrossAxisExtent`: at most 280 wide each, at least one).
pub fn grid_columns(width: f32) -> usize {
    let count = (width / (GRID_MAX_CARD_WIDTH + GRID_SPACING)).ceil();
    if count.is_finite() && count >= 1.0 {
        count as usize
    } else {
        1
    }
}

/// The library: the "Practices" heading (15 px semibold, its count in
/// `TEXT_FAINT`, "Most recent first" at its right), then the grid of cards
/// at most 280 wide and [`GRID_CARD_HEIGHT`] tall, 16 apart, all in the
/// library's padding, scrolling vertically.
fn practice_grid<'a>(
    projects: &'a [PracticeSummary],
    previews: &'a HashMap<String, PracticePreview>,
    list_id: &'a iced::widget::Id,
) -> Element<'a, Message> {
    responsive(move |size| {
        let now = DateTime::now();
        let columns =
            grid_columns((size.width - LIBRARY_PADDING.left - LIBRARY_PADDING.right).max(0.0));
        let heading = row![
            studio_text("Practices")
                .size(type_scale::HEADING)
                .font(font::SEMIBOLD)
                .line_height(iced::Pixels(20.0))
                .color(Studio::TEXT_PRIMARY),
            Space::new().width(8),
            studio_text(projects.len().to_string())
                .size(type_scale::BODY)
                .line_height(iced::Pixels(type_scale::LINE))
                .tabular()
                .color(Studio::TEXT_FAINT),
            Space::new().width(Length::Fill),
            studio_text("Most recent first")
                .size(type_scale::LABEL)
                .line_height(iced::Pixels(type_scale::LINE))
                .color(Studio::TEXT_FAINT),
        ]
        .align_y(Vertical::Bottom);
        let mut rows = column![].spacing(GRID_SPACING);
        for chunk in projects.chunks(columns) {
            let mut cells = row![].spacing(GRID_SPACING).height(GRID_CARD_HEIGHT);
            for practice in chunk {
                let card = practice_project_card(
                    practice,
                    previews.get(&practice.id),
                    &now,
                    Message::Open(practice.id.clone()),
                    Message::Rename {
                        id: practice.id.clone(),
                        title: practice.title.clone(),
                    },
                    Message::Delete {
                        id: practice.id.clone(),
                        title: practice.title.clone(),
                    },
                );
                // Its own widgets for as long as it is there: with another
                // card in its place, after a sync, Return opened that one.
                cells = cells.push(
                    container(keyed(practice.id.as_str(), card))
                        .width(Length::Fill)
                        .height(Length::Fill),
                );
            }
            // A short last row keeps the cells as wide as the rest.
            for _ in chunk.len()..columns {
                cells = cells.push(Space::new().width(Length::Fill));
            }
            rows = rows.push(cells);
        }
        scrollable(
            container(column![heading, Space::new().height(16), rows])
                .padding(LIBRARY_PADDING)
                .width(Length::Fill),
        )
        .id(list_id.clone())
        .on_scroll(|viewport| Message::ListScrolled(viewport.absolute_offset().y))
        .width(Length::Fill)
        .height(Length::Fill)
        .fading()
        .into()
    })
    .into()
}

/// A centred icon, heading and line (the empty and error states).
fn state_message<'a>(
    icon: Icon,
    heading: &'a str,
    line: &'a str,
    action: Option<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut content = column![
        icons::icon(icon, 32.0, Studio::TEXT_DISABLED),
        Space::new().height(14),
        text(heading)
            .size(type_scale::HEADING)
            .line_height(iced::Pixels(20.0))
            .font(font::SEMIBOLD)
            .color(Studio::TEXT_PRIMARY),
        Space::new().height(6),
        container(
            text(line)
                .size(type_scale::BODY)
                .line_height(iced::Pixels(18.0))
                .color(Studio::TEXT_SECONDARY)
                .align_x(Horizontal::Center),
        )
        .max_width(STATE_LINE_WIDTH),
    ]
    .align_x(Horizontal::Center);
    if let Some(action) = action {
        content = content.push(Space::new().height(18)).push(action);
    }
    center(content).into()
}

/// No practices yet, with a New practice button under the line, as the
/// technique library's empty page has: the toolbar's small + was the only
/// way to create one, and easy to miss on an empty page.
fn empty_state<'a>() -> Element<'a, Message> {
    state_message(
        Icon::Music2,
        "No practices yet",
        "Create your first song practice to start recording and taking notes.",
        Some(
            studio_button(NEW_PRACTICE, Message::NewPractice)
                .icon(Icon::Plus)
                .into(),
        ),
    )
}

/// Shown when the practice list fails to load — distinct from the empty
/// state so a read error is never mistaken for a lost library. Offers a
/// Retry that re-runs the load, and the library folder, which a backup would
/// go back into.
fn error_state<'a>(why: &'static str) -> Element<'a, Message> {
    state_message(
        Icon::TriangleAlert,
        "Couldn\u{2019}t load your practices",
        why,
        Some(
            row![
                studio_button(REVEAL_LIBRARY, Message::RevealLibrary),
                studio_button("Retry", Message::Retry).icon(Icon::RefreshCw),
            ]
            .spacing(8)
            .into(),
        ),
    )
}

/// A small "loading practice" dialog shown over the library while a project
/// opens (it stays on the library, dimmed, so opening feels like a quick
/// load rather than a jump to a blank screen), at `fade`. Its barrier is not
/// dismissible: it takes every tap.
fn opening_dialog<'a>(fade: Fade) -> Element<'a, Message> {
    // The accent's spinner on a faint accent disc, on the dialog card.
    let disc = container(spinner(20.0, 2.2, Studio::ACCENT))
        .padding(10)
        .width(40)
        .height(40)
        .style(|_: &Theme| boxed(Some(alpha(Studio::ACCENT, 0.1)), 20.0, None));
    let card = container(
        column![
            disc,
            Space::new().height(12),
            studio_text("Loading practice")
                .size(type_scale::TITLE)
                .line_height(iced::Pixels(18.0))
                .font(font::SEMIBOLD)
                .color(Studio::TEXT_PRIMARY),
        ]
        // The card's width, so the disc and the label sit in its middle:
        // shrunk to the label, the column sat at the card's left padding.
        .width(Length::Fill)
        .align_x(Horizontal::Center),
    )
    .width(168)
    .padding(Padding::from([20, 16]))
    .style(theme::dialog_card);
    let barrier = barrier::<Message>(alpha(Color::BLACK, 0.28), fade.barrier, None);
    stack![barrier, center(opaque(fade.card(card)))].into()
}

/// The page's message for what its toasts report.
fn snack_message(event: SnackEvent) -> Message {
    match event {
        SnackEvent::Expired(seq) => Message::SnackExpired(seq),
        SnackEvent::Frame(at) => Message::SnackFrame(at),
        SnackEvent::Swiped(seq) => Message::SnackSwiped(seq),
    }
}

/// The failure toast: the shared floating snack bar
/// (`snack::floating_bar`, centred at the page's bottom by the queue).
/// (The app draws it too, once the page has handed it over.)
fn snack_bar(message: &str) -> Element<'_, Infallible> {
    crate::ui::snack::floating_bar(message)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod through_the_app;
