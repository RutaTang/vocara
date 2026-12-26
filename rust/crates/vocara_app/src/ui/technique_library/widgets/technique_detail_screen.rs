//! Port of `ui/technique_library/widgets/technique_detail_screen.dart`: a
//! single technique's page — view or edit its fields and manage its
//! audio/video example clips, each paired with its analysis (and, in the
//! read view, a practice recorder to compare against it).
//!
//! The edit form's state is the screen's (not a child widget's) so the
//! Save/Cancel actions live in the top header. Media is managed in both
//! modes through the view model; while editing, its changes are staged in
//! the view model's draft and persisted with the text on Save.
//!
//! # What the screen owns, and how it drives the view model
//!
//! - The [`TechniqueDetailViewModel`]. Each [`Job`] it asks for runs on a
//!   blocking worker ([`job_task`]) and comes back as [`Message::Landed`],
//!   which [`TechniqueDetailViewModel::land`] continues; the view model's
//!   [`Answer`]s are the Dart screen's `await`s resuming (a save that
//!   persisted closes the editor, a delete that persisted goes back to the
//!   library, a failed start or save says so).
//! - The examples' players ([`ExamplePlayers`], over a
//!   [`MediaPlayerFactory`]) and the examples section's state
//!   ([`MediaSectionState`]). The view model's `micArmed` and
//!   `analysisScrub` signals ([`Effect::PauseExamples`],
//!   [`Effect::SeekAnalyzed`]) are applied to the players as they come.
//! - The analysis card's Spectrogram image ([`VoiceprintState`]).
//!
//! After every message the screen does what Dart's rebuild did: it syncs the
//! players with the examples it shows, asks
//! [`TechniqueDetailViewModel::ensure_reference_analysis`] while the
//! analysis panel is built (the panel's post-frame call), syncs the
//! Spectrogram image, and toasts a pending recording notice once.
//!
//! Its subscription carries the recorder's ticks while
//! [`TechniqueDetailViewModel::next_tick_due`] asks for them (the capture
//! pump, the level and device watch, and a quit's `quitFinalize` handed
//! over from the finalizer thread — the app's quit guard waits on it), the
//! players' poll, the library's remote-applied events, and the showing snack
//! bar's time. The dialogs —
//! delete, unsaved changes, an example's removal and rename — go through the
//! app's dialog stack ([`Update::dialog`]).
//!
//! # Differences from Flutter
//!
//! The page draws its snack bars itself, over its bottom edge, while it is
//! on top; once it leaves (or is covered) the app keeps them up over the page
//! on top (`app::messenger`), as Dart's `ScaffoldMessenger`, above every
//! page, did. A new one waits behind the ones up, as `showSnackBar` queued
//! it; each slides up and back down as Material's fixed snack bar did, its
//! time counted from the end of its entrance (`ui::snack`); the timer is a
//! subscription. The
//! header's buttons trade places as it switches modes (the read view's
//! trash where Save was), and each, newly in place, takes no click that
//! would be the second of the double click that switched it
//! (`widgets::just_placed`), where Dart's `IgnorePointer` ignored every
//! press for a double tap's span. The prose fields are iced text editors that grow from their minimum to their
//! maximum lines, then scroll, as Flutter's did.
//!
//! # The look
//!
//! Drawn in the design system (`DESIGN.md`) as the library and the
//! workspace are: the unified toolbar with Back, the name, then Edit (a
//! secondary button) and Delete (a trash icon button; while editing, Cancel
//! and the one primary action, Save); the content in a readable column at
//! most [`CONTENT_WIDTH`] wide, centred. The read view puts the aliases and
//! tags as neutral tags, then the examples card, then the prose under
//! sentence-case headings at 13 px on 20 px lines ("Not written yet" in
//! `TEXT_DISABLED` where a prose field is empty, "None" beside empty
//! aliases or tags). The edit form labels every field above it, sentence
//! case, the prose editors included.

/// The page's message for what its snack bars report.
fn snack_message(event: SnackEvent) -> Message {
    match event {
        SnackEvent::Expired(seq) => Message::SnackExpired(seq),
        SnackEvent::Frame(at) => Message::SnackFrame(at),
        SnackEvent::Swiped(seq) => Message::SnackSwiped(seq),
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod through_the_app;

use std::sync::Arc;
use std::time::{Duration, Instant};

use iced::alignment::{Horizontal, Vertical};
use iced::widget::{center, column, container, row, stack, Column, Row, Space};
use iced::{widget, Element, Length, Padding, Pixels, Subscription, Task};
use vocara_model::models::technique::Technique;
use vocara_model::models::technique_media::TechniqueMedia;
use vocara_model::util::dart_string;
use vocara_services::audio_exporter::PickError;
use vocara_services::media_player::{MediaPlayerFactory, SystemMediaPlayers};
use vocara_services::mic_recording_controller::MicRecordingController;
use vocara_services::self_update::SelfUpdate;
use vocara_store::sync::sync_engine::RemoteApplied;

use super::media::example_players::ExamplePlayers;
use super::media::technique_media_section::{
    self as media_section, rename_dialog, sync_players, AnalysisBuilder, Event as MediaEvent,
    MediaSectionState, TechniqueMediaSection,
};
use super::media::technique_video_player::window_task;
use super::studio_field::{
    parse_comma_list, studio_field, studio_prose_field, PROSE_LINE, PROSE_SIZE,
};
use super::technique_analysis_section as analysis;
use crate::app::library::{Library, RemoteAppliedBroadcast};
use crate::router::{Navigation, Route};
use crate::services::Services;
use crate::ui::core::icons::Icon;
use crate::ui::core::theme::{self, boxed, font, radius, type_scale, Studio};
use crate::ui::core::widgets::confirm_dialog::{ConfirmDialog, DialogResult};
use crate::ui::core::widgets::controls::{icon_button, primary_button, secondary_button};
use crate::ui::core::widgets::fading_scrollbar::{scrollable, Fading};
use crate::ui::core::widgets::focus_ring::control;
use crate::ui::core::widgets::focus_traversal::gives_back;
use crate::ui::core::widgets::just_placed::{just_placed, just_placed_to_destroy};
use crate::ui::core::widgets::keyboard_back;
use crate::ui::core::widgets::keyed::keyed_in_place;
use crate::ui::core::widgets::on_escape::{on_escape, on_escape_back};
use crate::ui::core::widgets::spectrogram_painter::{release_spectrogram_images, RenderRequest};
use crate::ui::core::widgets::studio_hint::spinner;
use crate::ui::core::widgets::studio_text::studio_text;
use crate::ui::core::widgets::text_field::editor as text_editor;
use crate::ui::core::widgets::toolbar;
use crate::ui::core::widgets::visible_drop_target::unclaimed_drop;
use crate::ui::snack::{self, fixed_bar, SnackEvent, SnackQueue, SnackStyle};
use crate::ui::song_practice_detail::widgets::song_practice_detail_screen::RECORD_AFTER_THE_UPDATE;
use crate::ui::song_practice_detail::widgets::voiceprint_view::{
    self as voiceprint, VoiceprintState,
};
use crate::ui::technique_library::technique_library_screen::{with_whole_tag, DELETE_TIP};
use crate::ui::technique_library::view_model::technique_detail_view_model::{
    Answer, Done, Effect, Job, JobKind, Next, TechniqueDetailDeps, TechniqueDetailViewModel,
    DETAILS_UNREAD,
};
use crate::ui::technique_library::view_model::technique_library_view_model::{
    delete_body, name_taken_message,
};
use crate::ui::{Screen, SnackBar, Unsaved, Update};
use crate::util::finder::{show_in_finder, SHOW_IN_FINDER};

/// The header's title while editing.
pub const EDIT_TITLE: &str = "Edit technique";
/// The header's title before the technique has loaded.
pub const TITLE: &str = "Technique";
/// Over a load that failed.
pub const NOT_LOADED: &str = "This technique couldn\u{2019}t be loaded.";
/// The snack bar for a Save with the name cleared.
pub const NAME_REQUIRED: &str = "Give the technique a name.";
/// The snack bar after a save that did not persist.
/// With why, or [`SAVE_AGAIN`] (`Library::not_saved`).
pub const SAVE_FAILED: &str = "Couldn\u{2019}t save.";
pub const SAVE_AGAIN: &str = "Please try again.";
/// The dialog after a save that did not persist an example recorded in the
/// edit, which a full disk is the likely reason for.
pub const RECORDING_UNSAVED_TITLE: &str = "Couldn\u{2019}t save this technique";
/// Its confirm button.
pub const TRY_AGAIN: &str = "Try again";
/// The dialog after a take the disk failed under, kept but not staged.
pub const RECORDING_KEPT_TITLE: &str = "The example couldn\u{2019}t be read";
pub const RECORDING_KEPT_BODY: &str = "The disk failed while it was recorded, so it isn\u{2019}t \
     among the examples. The recording is kept in Vocara\u{2019}s library folder, and Vocara \
     will try to recover it the next time it opens.";
/// Its other button.
pub const CLOSE: &str = "Close";
/// The snack bar after a delete that did not happen.
pub const DELETE_FAILED: &str = "Couldn\u{2019}t delete the technique.";
/// The snack bar for a drop in the editor beside the examples' zone: where
/// clips go.
pub const DROP_ON_EXAMPLES: &str = "Drop audio or video clips on Examples.";
/// The unsaved-changes dialog's title.
pub const DISCARD_TITLE: &str = "Discard unsaved changes?";

/// The acoustic signature's placeholder in the editor: the readings by the
/// names the app gives them everywhere else ("Ring", not "RING"; "Tilt", as
/// the Timbre tab writes it).
pub const ACOUSTIC_HINT: &str = "How it reads in Ring, Tilt, CPP, formants";
/// The editor's labels for the fields that take a list.
pub const ALIASES_LABEL: &str = "Aliases (comma-separated)";
pub const TAGS_LABEL: &str = "Tags (comma-separated)";
/// The read view's placeholder for a prose field with nothing in it.
pub const EMPTY_CONTENT: &str = "Not written yet";
/// The read view's placeholder beside aliases or tags when there are none.
pub const NO_ITEMS: &str = "None";

/// The readable column's widest (`DESIGN.md`: prose at a readable line
/// length), centred in the page.
pub const CONTENT_WIDTH: f32 = 760.0;
/// The page's padding around the column.
pub const PAGE_PADDING: Padding = Padding {
    top: 28.0,
    right: 32.0,
    bottom: 40.0,
    left: 32.0,
};
/// The space between the page's blocks (the properties, the examples, the
/// prose).
pub const SECTION_GAP: f32 = 28.0;
/// The space between two prose sections of the read view.
pub const PROSE_GAP: f32 = 24.0;
/// The space between two fields of the edit form.
pub const FIELD_GAP: f32 = 16.0;
/// The space under the Name field's line for why its name is refused, which
/// is part of the space between the two fields: less, as in a prompt.
const NAME_GAP: f32 = FIELD_GAP - 8.0;
/// The aliases' and tags' label column.
pub const PROPERTY_LABEL_WIDTH: f32 = 88.0;
/// A tag's height (an alias or a tag).
pub const TAG_HEIGHT: f32 = 20.0;

/// The widest an alias or a tag on the page is.
pub const TAG_MAX_WIDTH: f32 = 240.0;

/// How long a snack bar shows (Material's default, 4 s).
pub const SNACK_DURATION: Duration = Duration::from_millis(4000);

/// The edit form's Name field (autofocused when the form opens).
pub const NAME_FIELD: widget::Id = LineField::Name.id();

/// A single-line field of the edit form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineField {
    Name,
    Aliases,
    Tags,
}

impl LineField {
    /// The field's widget id.
    pub const fn id(self) -> widget::Id {
        widget::Id::new(match self {
            LineField::Name => "technique-detail-name",
            LineField::Aliases => "technique-detail-aliases",
            LineField::Tags => "technique-detail-tags",
        })
    }
}

/// A prose field of the edit form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProseField {
    Summary,
    Description,
    Cues,
    Exercises,
    Acoustic,
}

impl ProseField {
    /// The field's widget id.
    pub const fn id(self) -> widget::Id {
        widget::Id::new(match self {
            ProseField::Summary => "technique-detail-summary",
            ProseField::Description => "technique-detail-description",
            ProseField::Cues => "technique-detail-cues",
            ProseField::Exercises => "technique-detail-exercises",
            ProseField::Acoustic => "technique-detail-acoustic",
        })
    }
}

/// What the technique page reacts to.
#[derive(Debug, Clone)]
pub enum Message {
    /// The header's back chevron.
    Back,
    /// The header's Edit.
    Edit,
    /// The header's Cancel (editing), or Escape outside a field.
    Cancel,
    /// The unsaved-changes dialog Cancel asked closed.
    CancelConfirmed(bool),
    /// The header's Save (editing).
    Save,
    /// The dialog over a save that failed with an example recorded in the
    /// edit closed: try again, show the recordings, or neither (`None`).
    SaveFailed(Option<bool>),
    /// The dialog over a take kept but not staged closed: whether to show
    /// its file.
    RecordingKept { path: String, show: bool },
    /// The header's Delete.
    Delete,
    /// The delete confirmation closed.
    DeleteConfirmed(bool),
    /// A single-line field of the edit form changed.
    Field(LineField, String),
    /// A prose field of the edit form was edited.
    Prose(ProseField, text_editor::Action),
    /// The examples section.
    Media(media_section::Message),
    /// An example's removal confirmation closed.
    RemoveConfirmed { id: String, confirmed: bool },
    /// The analysis panel.
    Analysis(analysis::Message),
    /// A view model job reported.
    Landed(Done),
    /// The recorder's timers.
    Tick,
    /// Sync applied remote changes (`Persistence.remoteApplied`).
    RemoteApplied(RemoteApplied),
    /// The showing snack bar's time is up.
    SnackExpired(u64),
    /// A frame while a snack bar enters or leaves.
    SnackFrame(Instant),
    /// Snack bar `n` was swiped away.
    SnackSwiped(u64),
    /// A drop in the editor that the examples' zone did not take.
    DropMissed,
}

/// The edit form: the text as typed, and the technique it was seeded from
/// (for the dirty comparison). It lives from Edit to the editor's teardown,
/// exactly as long as the view model's edit session.
pub struct EditForm {
    /// The technique the form was seeded from (`_editBase`).
    base: Technique,
    name: String,
    aliases: String,
    tags: String,
    summary: text_editor::Content,
    description: text_editor::Content,
    cues: text_editor::Content,
    exercises: text_editor::Content,
    acoustic: text_editor::Content,
    dirty: bool,
    /// The field last typed in (the Name field, which takes the keyboard as
    /// the form opens, until then): the one "Keep editing" gives the
    /// keyboard to where the window has drawn the form anew since the user
    /// was in it (a quit asked from Settings, over it).
    last_field: widget::Id,
    /// Why Save refused the name (none, another technique's), until it is
    /// edited: the Name field is marked with it.
    name_error: Option<String>,
}

impl std::fmt::Debug for EditForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EditForm")
            .field("name", &self.name)
            .field("dirty", &self.dirty)
            .finish_non_exhaustive()
    }
}

impl EditForm {
    /// `_seedForm(t)`.
    fn seed(t: &Technique) -> Self {
        Self {
            base: t.clone(),
            name: t.name.clone(),
            aliases: t.aliases.join(", "),
            tags: t.tags.join(", "),
            summary: text_editor::Content::with_text(&t.summary),
            description: text_editor::Content::with_text(&t.description),
            cues: text_editor::Content::with_text(&t.cues),
            exercises: text_editor::Content::with_text(&t.exercises),
            acoustic: text_editor::Content::with_text(&t.acoustic_signature),
            dirty: false,
            name_error: None,
            last_field: NAME_FIELD,
        }
    }

    /// The name as typed.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Whether the text differs from what it was seeded with.
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    fn prose(&mut self, field: ProseField) -> &mut text_editor::Content {
        match field {
            ProseField::Summary => &mut self.summary,
            ProseField::Description => &mut self.description,
            ProseField::Cues => &mut self.cues,
            ProseField::Exercises => &mut self.exercises,
            ProseField::Acoustic => &mut self.acoustic,
        }
    }

    /// `_recomputeDirty`.
    fn recompute_dirty(&mut self) {
        let t = &self.base;
        self.dirty = self.name != t.name
            || self.aliases != t.aliases.join(", ")
            || self.tags != t.tags.join(", ")
            || self.summary.text() != t.summary
            || self.description.text() != t.description
            || self.cues.text() != t.cues
            || self.exercises.text() != t.exercises
            || self.acoustic.text() != t.acoustic_signature;
    }

    /// The technique Save sends: `base` with the form's fields, trimmed
    /// (the aliases and tags parsed), and `name` (already trimmed).
    fn build(&self, base: &Technique, name: String) -> Technique {
        let trimmed = |c: &text_editor::Content| dart_string::trim(&c.text()).to_string();
        Technique {
            name,
            aliases: parse_comma_list(&self.aliases),
            tags: parse_comma_list(&self.tags),
            summary: trimmed(&self.summary),
            description: trimmed(&self.description),
            cues: trimmed(&self.cues),
            exercises: trimmed(&self.exercises),
            acoustic_signature: trimmed(&self.acoustic),
            ..base.clone()
        }
    }
}

/// What the page shows of the examples, as of its last update: the section
/// and the cards borrow it.
#[derive(Debug, Default)]
struct Shown {
    media: Vec<TechniqueMedia>,
    analyzed_id: Option<String>,
    expanded_id: Option<String>,
}

impl Shown {
    /// The edit view shows the staged draft (added/removed/renamed examples
    /// not yet saved); the read view the technique's own.
    fn of(vm: &TechniqueDetailViewModel, editing: bool) -> Self {
        let media = if editing {
            vm.effective_media()
        } else {
            vm.technique().map(|t| t.media.clone()).unwrap_or_default()
        };
        Self {
            media,
            analyzed_id: vm.reference_media().map(|m| m.id),
            expanded_id: vm.expanded_example_id(),
        }
    }
}

/// The examples section as the page shows it: editable (add/drop zone,
/// record, per-clip controls, frozen while the save commits) while editing;
/// play-only in the read view (export still offered: it changes nothing).
fn section_of<'a>(
    vm: &TechniqueDetailViewModel,
    shown: &'a Shown,
    editing: bool,
) -> TechniqueMediaSection<'a> {
    let mut s = TechniqueMediaSection::new(&shown.media);
    s.analyzed_id = shown.analyzed_id.as_deref();
    s.expanded_id = shown.expanded_id.as_deref();
    s.expandable = true;
    s.live_monitor = vm.live_monitor();
    s.mic_live = vm.mic_live();
    s.exportable = true;
    if editing {
        s.importing = vm.importing_media();
        s.enabled = !vm.saving();
        s.recordable = true;
        s.is_recording = vm.is_recording_example();
        s.saving_recording = vm.saving_example();
        s.starting_recording = vm.starting();
        s.can_record = vm.can_record_example();
        s.record_level = vm.record_level() as f32;
    } else {
        s.editable = false;
    }
    s
}

/// What handling one message asked for: the view model's jobs and the
/// Spectrogram renders, to run off the UI thread, and the rest of the
/// update.
struct Step {
    jobs: Vec<Job>,
    renders: Vec<RenderRequest>,
    update: Update<Message>,
}

impl Step {
    fn new() -> Self {
        Self {
            jobs: Vec::new(),
            renders: Vec::new(),
            update: Update::none(),
        }
    }

    fn task(&mut self, task: Task<Message>) {
        let update = std::mem::replace(&mut self.update, Update::none());
        self.update = update.and_task(task);
    }

    fn into_update(self) -> Update<Message> {
        let mut update = self.update;
        for job in self.jobs {
            update = update.and_task(job_task(job));
        }
        for render in self.renders {
            update = update.and_task(render.into_task(rendered));
        }
        update
    }
}

/// A finished Spectrogram render, as the page's message.
fn rendered(done: crate::ui::core::widgets::spectrogram_painter::Rendered) -> Message {
    Message::Analysis(analysis::Message::Voiceprint(
        voiceprint::Message::ImageRendered(done),
    ))
}

/// Runs a view model job on a blocking thread; what it reports comes back as
/// [`Message::Landed`] (its failure, if the worker was lost).
pub fn job_task(job: Job) -> Task<Message> {
    let lost = job.lost("the worker was lost");
    Task::perform(crate::util::blocking(move || job.run()), move |joined| {
        Message::Landed(joined.unwrap_or(lost))
    })
}

/// The platform save panel an example's export asks (`file_panels`, on the
/// export's worker; on macOS it runs on the main thread for it): the
/// destination, or `None` on cancel. Blocking.
fn save_panel(suggested_name: &str) -> Result<Option<String>, PickError> {
    Ok(vocara_services::file_panels::FileDialog::new()
        .set_file_name(suggested_name)
        .save_file()
        .map(|path| path.to_string_lossy().into_owned()))
}

/// The technique page.
pub struct TechniqueDetailScreen {
    /// The technique it shows (the route's id).
    pub technique_id: String,
    /// The view model (boxed: every page sits in one enum).
    vm: Box<TechniqueDetailViewModel>,
    /// Builds the examples' players.
    player_factory: Arc<dyn MediaPlayerFactory>,
    /// The examples' players, kept by example.
    players: ExamplePlayers,
    /// The examples section's hover and drag.
    media: MediaSectionState,
    /// The analysis card's Spectrogram image.
    voiceprint: VoiceprintState,
    /// What the sync engine announces after applying remote rows.
    remote_applied: Arc<RemoteAppliedBroadcast>,
    library: Arc<Library>,
    /// Whether the page shows the edit form (`_editing`).
    editing: bool,
    /// Opened to edit ([`Self::edit_once_loaded`]), its technique still
    /// loading.
    edit_awaits_load: bool,
    /// A Delete's marker count is in flight, or a confirmed delete runs.
    /// The question waits for the count, so it no longer covered the trash
    /// button at once: a second press stacked a second question, and both
    /// confirmed popped two pages.
    counting: bool,
    deleting: bool,
    /// The edit form, while editing (boxed: every page sits in one enum).
    form: Option<Box<EditForm>>,
    /// The examples as last shown.
    shown: Shown,
    /// The snack bars: the first shows, the rest wait their turn.
    snacks: SnackQueue,
    /// What one of them says is wrong with the name in the edit form
    /// ([`Self::refuse_name`]).
    name_said: Option<String>,
    /// The app's self-update: Record is refused while it installs (see
    /// `RECORD_AFTER_THE_UPDATE`).
    self_update: Arc<SelfUpdate>,
}

impl std::fmt::Debug for TechniqueDetailScreen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TechniqueDetailScreen")
            .field("technique_id", &self.technique_id)
            .field("vm", &self.vm)
            .field("editing", &self.editing)
            .field("form", &self.form)
            .finish_non_exhaustive()
    }
}

impl TechniqueDetailScreen {
    /// The page for technique `technique_id` over the app's services, its
    /// first load started: exports write where the platform save panel
    /// answers, the examples play on this build's players.
    pub fn new(technique_id: String, services: &Services) -> (Self, Task<Message>) {
        let deps = TechniqueDetailDeps::from_services(technique_id, services, save_panel);
        Self::with_deps(deps, services, Arc::new(SystemMediaPlayers))
    }

    /// The page over the given view model dependencies and players (a
    /// test's fakes), its first load started.
    pub fn with_deps(
        deps: TechniqueDetailDeps,
        services: &Services,
        players: Arc<dyn MediaPlayerFactory>,
    ) -> (Self, Task<Message>) {
        let (screen, step) = Self::open(deps, services, players);
        (screen, step.into_update().task)
    }

    fn open(
        deps: TechniqueDetailDeps,
        services: &Services,
        player_factory: Arc<dyn MediaPlayerFactory>,
    ) -> (Self, Step) {
        let technique_id = deps.technique_id.clone();
        let (vm, next) = TechniqueDetailViewModel::new(deps);
        let mut screen = Self {
            technique_id,
            vm: Box::new(vm),
            player_factory,
            players: ExamplePlayers::new(),
            media: MediaSectionState::new(),
            voiceprint: VoiceprintState::new(),
            remote_applied: services.library.remote_applied.clone(),
            library: Arc::clone(&services.library),
            editing: false,
            edit_awaits_load: false,
            counting: false,
            deleting: false,
            form: None,
            shown: Shown::default(),
            snacks: SnackQueue::new(),
            name_said: None,
            self_update: Arc::clone(&services.self_update),
        };
        let mut step = Step::new();
        screen.absorb(next, &mut step);
        screen.refresh(&mut step);
        (screen, step)
    }

    /// The page opened on its edit form (a card's Edit…), as soon as its
    /// technique has loaded, as its Edit button opens it.
    pub fn edit_once_loaded(mut self) -> Self {
        self.edit_awaits_load = true;
        self
    }

    /// The view model.
    pub fn view_model(&self) -> &TechniqueDetailViewModel {
        &self.vm
    }

    /// Whether the page shows the edit form.
    pub fn editing(&self) -> bool {
        self.editing
    }

    /// The edit form, while editing.
    pub fn form(&self) -> Option<&EditForm> {
        self.form.as_deref()
    }

    /// The snack bar showing, if any.
    pub fn snack(&self) -> Option<&str> {
        self.snacks.current().map(|s| s.text.as_str())
    }

    /// The examples' players.
    pub fn players(&self) -> &ExamplePlayers {
        &self.players
    }

    /// Whether the edit form is what the page shows (`_editing && _name !=
    /// null`).
    fn edit_view(&self) -> bool {
        self.editing && self.form.is_some()
    }

    /// Whether the edit holds changes that go with it, which Cancel, a Back,
    /// a close and a quit all ask about first: typed text, a staged change to
    /// the examples (one added, removed or renamed), an example recording or
    /// about to, or a clip on its way into them, whose import has not landed
    /// yet. Not while its Save commits them.
    ///
    /// `saving_example` matters because a stop on a disk error clears
    /// `is_recording_example` and only adds the clip to the media draft AFTER
    /// it could be read — so during that window all the other flags read
    /// false and Cancel would skip the discard confirm, tear down the
    /// session, then lose the recording. Prompting keeps the session alive
    /// until the read lands (so `discard_media_draft` can clean it up) or the
    /// user keeps editing. A drag-drop/browse import in flight is the same:
    /// `add_media` only folds the copied files into the draft AFTER its
    /// copies.
    fn unsaved_edit(&self) -> bool {
        let vm = &self.vm;
        self.edit_view()
            && !vm.saving()
            && (self.form.as_deref().is_some_and(EditForm::dirty)
                || vm.has_media_draft()
                || vm.is_recording_example()
                || vm.saving_example()
                || vm.importing_media())
    }

    /// While true Save is disabled: a media import is mid-flight (a just-
    /// stopped example still importing, OR a drag-drop/browse import
    /// copying) — the clip isn't in the draft yet, so saving now would
    /// persist the technique without it and orphan the copied file — OR the
    /// technique save itself is in flight (a double-click would run two
    /// commits against the same stale base hashes).
    fn save_blocked(&self) -> bool {
        self.vm.saving() || self.vm.saving_example() || self.vm.importing_media()
    }

    /// While true Cancel is disabled: the save is committing (or still
    /// staging the example take it finalizes), and Cancel → Discard would
    /// delete the staged media files the airborne commit is persisting rows
    /// for (committed rows pointing at deleted files). It also keeps the
    /// edit form alive until the save resolves either way.
    fn cancel_blocked(&self) -> bool {
        self.vm.saving()
    }

    /// Whether the analysis panel is built: inside the expanded example's
    /// card (not while editing with the mic live), or — recording an example
    /// in the editor, where the new clip has no card yet — under the record
    /// control.
    fn analysis_shown(&self) -> bool {
        let live = self.vm.live_monitor();
        let editing = self.edit_view();
        let in_card = self
            .shown
            .expanded_id
            .as_ref()
            .is_some_and(|id| self.shown.media.iter().any(|m| &m.id == id))
            && (!live || !editing);
        in_card || (editing && live)
    }

    // ------------------------------------------------------------ update

    fn handle(&mut self, message: Message) -> Step {
        let mut step = Step::new();
        if let Message::SnackFrame(at) = message {
            // Only the snack bar's drawing moves.
            self.snacks.frame(at);
            return step;
        }
        match message {
            // `_handleBack`. Over an unsaved edit the app asks first, as over
            // whatever else drops the page ([`Screen::unsaved`]).
            Message::Back => {
                step.update.navigation = Some(Navigation::PopOrGo(Route::Techniques));
            }
            Message::Edit => self.enter_edit(&mut step),
            Message::Cancel => self.cancel_edit(&mut step),
            Message::CancelConfirmed(confirmed) => {
                if confirmed {
                    self.discard(&mut step);
                } else {
                    self.give_keyboard_back(&mut step);
                }
            }
            Message::Save => self.save(&mut step),
            Message::SaveFailed(Some(true)) => self.save(&mut step),
            Message::SaveFailed(Some(false)) => {
                let files = self.vm.unsaved_recordings();
                step.task(show_in_finder(files.into_iter().map(Into::into).collect()));
                self.give_keyboard_back(&mut step);
            }
            Message::SaveFailed(None) => self.give_keyboard_back(&mut step),
            Message::RecordingKept { path, show } => {
                if show {
                    step.task(show_in_finder(vec![path.into()]));
                }
            }
            Message::Delete => self.delete(&mut step),
            Message::DeleteConfirmed(confirmed) => {
                if confirmed && !self.deleting {
                    self.deleting = true;
                    let next = self.vm.delete();
                    self.absorb(next, &mut step);
                }
            }
            Message::Field(field, value) => {
                // Frozen while the save commits (the fields take no input
                // then; a late edit is dropped too).
                if let Some(form) = self.form.as_mut().filter(|_| !self.vm.saving()) {
                    form.last_field = field.id();
                    match field {
                        LineField::Name => {
                            form.name = value;
                            form.name_error = None;
                        }
                        LineField::Aliases => form.aliases = value,
                        LineField::Tags => form.tags = value,
                    }
                    form.recompute_dirty();
                }
            }
            Message::Prose(field, action) => {
                if let Some(form) = self.form.as_mut().filter(|_| !self.vm.saving()) {
                    // A wheel over a field scrolls it without taking the
                    // keyboard.
                    if !matches!(action, text_editor::Action::Scroll { .. }) {
                        form.last_field = field.id();
                    }
                    form.prose(field).perform(action);
                    form.recompute_dirty();
                }
            }
            Message::Media(m) => self.media_message(m, &mut step),
            Message::RemoveConfirmed { id, confirmed } => {
                if confirmed {
                    let next = self.vm.remove_media(&id);
                    self.absorb(next, &mut step);
                }
            }
            Message::Analysis(m) => {
                let allow_practice = !self.edit_view();
                // Record, not once an update installs: it relaunches Vocara
                // in seconds, and the quit would stop the take where it is
                // (a take started earlier is waited for, and holds the
                // update). Asked under the update's lock, so the install's
                // last look before its swap sees this start, or this sees
                // the install.
                let record = matches!(m, analysis::Message::Record);
                let (vm, voiceprint) = (&mut self.vm, &mut self.voiceprint);
                let update = || analysis::update(vm, voiceprint, m, allow_practice);
                let next = if record {
                    self.self_update.unless_installing(update)
                } else {
                    Some(update())
                };
                match next {
                    Some(next) => self.absorb(next, &mut step),
                    None => self.snack_into(RECORD_AFTER_THE_UPDATE),
                }
            }
            Message::Landed(done) => {
                let next = self.vm.land(done);
                self.absorb(next, &mut step);
                // One that could not be read has nothing to edit.
                if self.edit_awaits_load && !self.vm.load().running() {
                    self.edit_awaits_load = false;
                    self.enter_edit(&mut step);
                }
            }
            Message::Tick => {
                let next = self.vm.tick();
                self.absorb(next, &mut step);
            }
            Message::RemoteApplied(event) => {
                let next = self.vm.on_remote_applied(&event);
                self.absorb(next, &mut step);
            }
            Message::SnackExpired(seq) => self.snacks.expired(seq, snack::now()),
            Message::SnackFrame(at) => self.snacks.frame(at),
            Message::SnackSwiped(seq) => self.snacks.swiped(seq, snack::now()),
            // The read view takes no drop.
            Message::DropMissed => {
                if self.editing {
                    self.snack_into(DROP_ON_EXAMPLES);
                }
            }
        }
        self.refresh(&mut step);
        step
    }

    /// Takes in what a view model call asked: its jobs to run, its signals
    /// to the players, and its answers (the Dart screen's awaits resuming).
    fn absorb(&mut self, next: Next, step: &mut Step) {
        for effect in next.effects {
            match effect {
                Effect::Run(job) => step.jobs.push(job),
                Effect::PauseExamples => self.players.pause_all(),
                Effect::SeekAnalyzed(to) => {
                    if let Some(analyzed) = self.vm.reference_media() {
                        self.players.seek_analyzed(&analyzed.id, to);
                    }
                }
            }
        }
        for answer in next.answers {
            self.answer(answer, step);
        }
    }

    fn answer(&mut self, answer: Answer, step: &mut Step) {
        match answer {
            // `_record` / `_RecordRow._start`: an error from the start is
            // said.
            Answer::PracticeStart(Some(error)) | Answer::ExampleStart(Some(error)) => {
                self.snack_into(&error);
            }
            Answer::PracticeStart(None) | Answer::ExampleStart(None) | Answer::ExampleStop(_) => {}
            Answer::Saved(ok) => {
                if !ok {
                    // Stay in edit so the staged draft (and the files copied
                    // for it) isn't stranded; the user can retry. Leaving now
                    // would orphan those files.
                    match self.vm.take_refused_name() {
                        Some(name) => self.refuse_name(name_taken_message(&name), step),
                        None => self.save_failed(step),
                    }
                    return;
                }
                self.close_editor(step);
            }
            // Held off by a save that began while the dialog was open (a
            // quit committing the example): the edit stays open on the
            // draft, as Cancel is not offered during a save.
            Answer::DraftDiscarded(ran) => {
                if ran {
                    self.close_editor(step);
                }
            }
            Answer::Deleted(ok) => {
                if ok {
                    // Still deleting: the page is leaving.
                    step.update.navigation = Some(Navigation::PopOrGo(Route::Techniques));
                } else {
                    self.deleting = false;
                    let said = self.library.not_saved(DELETE_FAILED, "");
                    self.snack_into(&said);
                }
            }
            Answer::MarkersCounted(markers) => {
                self.counting = false;
                self.confirm_delete(markers, step);
            }
        }
    }

    /// After every message, what Dart's rebuild did: the examples shown and
    /// their players, the analysis panel's post-frame analysis and its
    /// Spectrogram image, and the one-shot recording notice.
    fn refresh(&mut self, step: &mut Step) {
        // Its snack bar goes with the mark on the field.
        let wrong = self.form.as_deref().and_then(|f| f.name_error.as_ref());
        if self.name_said.as_ref() != wrong {
            self.name_said_no_more();
        }
        self.shown = Shown::of(&self.vm, self.edit_view());
        sync_players(&mut self.players, &self.shown.media, &*self.player_factory);
        self.players.set_play_blocked(self.vm.mic_live());
        if self.analysis_shown() {
            // Compute the reference analysis lazily once the example clip is
            // known.
            let next = self.vm.ensure_reference_analysis();
            self.absorb(next, step);
            if self.vm.analysis_dim() == 0 {
                step.renders.extend(self.voiceprint.sync_request(&*self.vm));
            } else {
                self.voiceprint.clear();
            }
        } else {
            self.voiceprint.clear();
        }
        // Surface a one-shot async recording notice (e.g. the input device
        // was lost), then clear it so it shows exactly once.
        if let Some(notice) = self.vm.recording_notice().map(str::to_string) {
            self.vm.clear_recording_notice();
            self.snack_into(&notice);
        }
        step.update.failed.extend(self.vm.take_export_failed());
        if let Some(path) = self.vm.take_kept_recording() {
            let dialog = ConfirmDialog::new(RECORDING_KEPT_TITLE)
                .body(RECORDING_KEPT_BODY)
                .confirm_label(SHOW_IN_FINDER)
                .cancel_label(CLOSE)
                .harmless();
            step.update.dialog = Update::dialog(dialog, move |r| Message::RecordingKept {
                path,
                show: r.confirmed(),
            })
            .dialog;
        }
    }

    /// A save did not persist. A toast, or, over an example recorded in the
    /// edit, a dialog: it says that the recording is kept, and where.
    fn save_failed(&mut self, step: &mut Step) {
        let recordings = self.vm.unsaved_recordings().len();
        if recordings == 0 {
            let said = self.library.not_saved(SAVE_FAILED, SAVE_AGAIN);
            self.snack_into(&said);
            return;
        }
        let kept = if recordings == 1 {
            "The example you recorded is".to_string()
        } else {
            format!("The {recordings} examples you recorded are")
        };
        let dialog = ConfirmDialog::new(RECORDING_UNSAVED_TITLE)
            .body(format!(
                "Your disk may be full. {kept} kept in Vocara\u{2019}s library folder: free up \
                 some space, then try again."
            ))
            .confirm_label(TRY_AGAIN)
            .cancel_label(SHOW_IN_FINDER)
            .harmless()
            .answered_by_buttons();
        step.update.dialog = Update::dialog(dialog, |r| {
            Message::SaveFailed(match r {
                DialogResult::Confirmed(again) => Some(again),
                _ => None,
            })
        })
        .dialog;
    }

    /// Whether the page, gone from the stack, must be kept: an export it
    /// started has yet to end.
    pub fn lingers(&self) -> bool {
        self.vm.lingers()
    }

    /// What reaches the page once it is closed: only an export's end is
    /// still of use, for the app to say what it failed of.
    fn after_closing(&mut self, message: Message) -> Update<Message> {
        let mut update = Update::none();
        if let Message::Landed(done) = message {
            if done.kind() == JobKind::Export {
                // A job after it has no page to come back to.
                for job in self.vm.land(done).jobs() {
                    job.detach();
                }
                update.failed.extend(self.vm.take_export_failed());
            }
        }
        update
    }

    /// `_setEditing`: switches the mode. The header's buttons, newly in
    /// place, settle themselves (see [`Self::header`]).
    fn set_editing(&mut self, editing: bool) {
        self.editing = editing;
    }

    /// `_disposeForm`: the single point BOTH exits funnel through (cancel,
    /// successful save) and also the screen's own dispose — so the view
    /// model's edit flag has exactly the form's lifetime, which is the
    /// invariant it protects.
    fn dispose_form(&mut self) -> Next {
        if self.form.take().is_none() {
            return Next::default();
        }
        self.vm.end_edit()
    }

    /// The editor's exit: the form torn down, back to the read view.
    fn close_editor(&mut self, step: &mut Step) {
        let next = self.dispose_form();
        self.absorb(next, step);
        self.set_editing(false);
    }

    /// `_enterEdit`.
    fn enter_edit(&mut self, step: &mut Step) {
        // A practice take recording (or still starting) would be stranded in
        // the editor, which has no practice Stop. See
        // `TechniqueDetailViewModel::can_edit`.
        if !self.vm.can_edit() || self.editing {
            return;
        }
        // Seed from the technique as of THIS tap, not the one the header was
        // last built with: a click landing after a remote reload but before
        // the next frame used to seed the pre-reload text while the base
        // hashes already described the remote row, and a Save with nothing
        // typed then wrote the old text back over the remote change.
        let Some(t) = self.vm.technique().cloned() else {
            return;
        };
        self.vm.begin_media_draft();
        // Tell the view model the form is open BEFORE seeding it: from here
        // until the form's teardown, the base hashes must stay pinned to this
        // snapshot, or a remote change landing mid-edit disarms the save's
        // keep-theirs branch.
        self.vm.begin_edit();
        self.form = Some(Box::new(EditForm::seed(&t)));
        self.set_editing(true);
        // `autofocus: true` on the Name field.
        step.task(widget::operation::focus(NAME_FIELD));
    }

    /// `_cancelEdit`.
    fn cancel_edit(&mut self, step: &mut Step) {
        if !self.edit_view() || self.cancel_blocked() {
            return;
        }
        if self.unsaved_edit() {
            step.update.dialog = Update::dialog(discard_dialog(), |r| {
                Message::CancelConfirmed(r.confirmed())
            })
            .dialog;
            return;
        }
        self.discard(step);
    }

    /// "Keep editing" in the unsaved-changes dialog, or the form kept as a
    /// save failed: the field that had the keyboard last has it again, its
    /// caret where it was (`keyboard_back`). The field last typed in took
    /// it, and what was typed next, from the one the user had gone on to.
    fn give_keyboard_back(&self, step: &mut Step) {
        if let Some(form) = self.form.as_deref().filter(|_| self.edit_view()) {
            step.task(keyboard_back::to_the_last(form.last_field.clone()));
        }
    }

    /// The rest of `_cancelEdit` once the user chose to discard.
    fn discard(&mut self, step: &mut Step) {
        if !self.edit_view() {
            return;
        }
        let next = self.vm.discard_media_draft();
        self.absorb(next, step);
    }

    /// `_save`.
    fn save(&mut self, step: &mut Step) {
        if !self.edit_view() || self.save_blocked() {
            return;
        }
        let (Some(base), Some(form)) = (self.vm.technique(), self.form.as_deref()) else {
            return;
        };
        let name = vocara_model::util::name::one_line(&form.name);
        // Said, not quietly put back: Save kept the old name and closed the
        // editor as if the cleared one had been saved.
        if name.is_empty() {
            self.refuse_name(NAME_REQUIRED.to_string(), step);
            return;
        }
        // Built from the form BEFORE the save runs: an in-flight example
        // recording is finalized by the view model's save itself (stopped,
        // imported and committed under the quit gate, with Cancel and the
        // form frozen throughout). The media comes from the view model's
        // draft at commit time, so a clip staged by that stop is still saved.
        let built = form.build(base, name);
        let next = self.vm.save(built);
        self.absorb(next, step);
    }

    /// Save refused the name, saying `why`: in a snack bar, and on the Name
    /// field, marked, which takes the keyboard (Save's press took it, and
    /// nothing showed which field was wrong).
    fn refuse_name(&mut self, why: String, step: &mut Step) {
        if let Some(form) = self.form.as_deref_mut().filter(|_| self.editing) {
            form.name_error = Some(why.clone());
            form.last_field = NAME_FIELD;
            step.task(widget::operation::focus(NAME_FIELD));
        }
        self.name_said_no_more();
        self.snack_into(&why);
        self.name_said = Some(why);
    }

    /// Takes down what the last refused save said: with the name typed since,
    /// it was still up, and the next refusal's waited for its time to end.
    fn name_said_no_more(&mut self) {
        if let Some(said) = self.name_said.take() {
            self.snacks.withdraw(&said, snack::now());
        }
    }

    /// `_delete`: the markers on takes that use the technique counted, then
    /// confirm ([`Self::confirm_delete`]), then delete.
    fn delete(&mut self, step: &mut Step) {
        if self.editing || self.counting || self.deleting || self.vm.technique().is_none() {
            return;
        }
        self.counting = true;
        let next = self.vm.count_markers();
        self.absorb(next, step);
    }

    /// The delete's question, saying what goes with the technique and how
    /// many markers use it.
    fn confirm_delete(&mut self, markers: usize, step: &mut Step) {
        if self.editing {
            return;
        }
        let Some(t) = self.vm.technique() else {
            return;
        };
        let dialog = ConfirmDialog::new(format!("Delete \u{201c}{}\u{201d}?", t.name))
            .body(delete_body(t.media.len(), markers));
        step.update.dialog =
            Update::dialog(dialog, |r| Message::DeleteConfirmed(r.confirmed())).dialog;
    }

    /// A message of the examples section: the callback it stands for.
    fn media_message(&mut self, message: media_section::Message, step: &mut Step) {
        let editing = self.edit_view();
        let section = section_of(&self.vm, &self.shown, editing);
        let Some(event) =
            self.media
                .update(message, &section, &mut self.players, &*self.player_factory)
        else {
            return;
        };
        let next = match event {
            MediaEvent::AddPaths(paths) => self.vm.add_media(paths),
            MediaEvent::Browse => {
                step.task(media_section::browse().map(Message::Media));
                return;
            }
            MediaEvent::Remove(id) => {
                // `_removeMedia`. One added in this edit goes at once: Cancel
                // would not bring it back (and discards it anyway).
                let body = if self.vm.is_unsaved_media(&id) {
                    "This removes the example, which hasn\u{2019}t been saved yet. This cannot be \
                     undone."
                } else {
                    "It\u{2019}s removed from this technique when you save. Cancel the edit to keep it."
                };
                let dialog = ConfirmDialog::new("Remove this example?")
                    .body(body)
                    .confirm_label("Remove");
                step.update.dialog = Update::dialog(dialog, move |r| Message::RemoveConfirmed {
                    id,
                    confirmed: r.confirmed(),
                })
                .dialog;
                return;
            }
            MediaEvent::Rename { id, current } => {
                let (dialog, on_result) = rename_dialog(id, &current);
                step.update.dialog =
                    Update::dialog(dialog, move |r| Message::Media(on_result(r))).dialog;
                return;
            }
            MediaEvent::Renamed { id, label } => {
                self.vm.rename_media(&id, &label);
                return;
            }
            MediaEvent::Export(id) => self.vm.export_media(&id),
            MediaEvent::ToggleExpand(id) => self.vm.toggle_example_expanded(&id),
            // As the practice take's Record (see `handle`).
            MediaEvent::StartRecord => {
                let vm = &mut self.vm;
                match self
                    .self_update
                    .unless_installing(|| vm.start_example_recording())
                {
                    Some(next) => next,
                    None => {
                        self.snack_into(RECORD_AFTER_THE_UPDATE);
                        return;
                    }
                }
            }
            MediaEvent::StopRecord => self.vm.stop_example_recording(),
            MediaEvent::Position(at) => {
                self.vm.set_playhead_from_playback(at);
                return;
            }
            MediaEvent::Window(request) => {
                step.task(window_task(request));
                return;
            }
        };
        self.absorb(next, step);
    }

    /// Shows `text` in a snack bar (now, or after the ones before it).
    fn snack_into(&mut self, text: &str) {
        let bar = SnackBar::new(text, SNACK_DURATION, false, SnackStyle::Fixed, fixed_bar);
        self.snacks.show(bar, snack::now());
    }

    // -------------------------------------------------------------- view

    /// The toolbar. The editor's Cancel and Save leave the keyboard's ring on
    /// the Edit that comes back, not on the trash beside it.
    fn header(&self) -> Element<'_, Message> {
        const EDIT: &str = "edit technique";
        let vm = &self.vm;
        let technique = vm.technique();
        let title = if self.editing {
            EDIT_TITLE
        } else {
            technique.map_or(TITLE, |t| t.name.as_str())
        };
        let mut bar = Row::new().height(Length::Fill).align_y(Vertical::Center);
        // The back chevron only exists in view mode; editing is exited
        // through Cancel/Save, so there's no "back" affordance to confuse it.
        if !self.editing {
            bar = bar
                .push(toolbar::back_button(Message::Back))
                .push(Space::new().width(4));
        }
        // Filling (not shrinking with a spacer) so the title takes the
        // middle and the action buttons sit flush against the right edge.
        bar = bar
            .push(container(toolbar::title(title)).width(Length::Fill))
            .push(Space::new().width(12));
        // The two modes' buttons trade places as the mode switches (the
        // read view's trash where Save was, Cancel where Edit was), so each
        // takes no click that would be the second of the double click that
        // switched it: a double click on Save asked to delete what it had
        // just saved, one on Edit cancelled the edit it opened, and one on
        // Cancel opened the editor again. The trash takes none of a slower
        // run of clicks on Save either.
        if self.editing {
            // The form's commit: Cancel, then the one primary action.
            bar = bar
                .push(just_placed(
                    "cancel",
                    control(secondary_button(
                        "Cancel",
                        (!self.cancel_blocked()).then_some(Message::Cancel),
                    ))
                    .or(EDIT),
                ))
                .push(Space::new().width(8))
                .push(just_placed(
                    "save",
                    control(primary_button(
                        "Save",
                        (!self.save_blocked()).then_some(Message::Save),
                    ))
                    .or(EDIT),
                ));
        } else if technique.is_some() {
            // Edit is shown but disabled while a practice take is recording
            // (or starting): the editor has no practice Stop to end it.
            bar = bar
                .push(just_placed(
                    "edit",
                    control(secondary_button(
                        "Edit",
                        vm.can_edit().then_some(Message::Edit),
                    ))
                    .named(EDIT),
                ))
                .push(Space::new().width(6))
                .push(just_placed_to_destroy(
                    "delete",
                    icon_button(Icon::Trash2, Message::Delete).tooltip(DELETE_TIP),
                ));
        }
        // The page's toolbar (`widgets::toolbar`).
        toolbar::page_toolbar(bar)
    }

    fn content(&self) -> Element<'_, Message> {
        let vm = &self.vm;
        if vm.load().running() && vm.technique().is_none() {
            return center(spinner(36.0, 4.0, Studio::TEXT_SECONDARY)).into();
        }
        let Some(t) = vm.technique() else {
            let why = match vm.load().failure() {
                Some(why) if why == DETAILS_UNREAD => DETAILS_UNREAD,
                _ => NOT_LOADED,
            };
            return center(
                container(
                    studio_text(why)
                        .size(type_scale::BODY)
                        .line_height(Pixels(18.0))
                        .color(Studio::TEXT_SECONDARY)
                        .align_x(Horizontal::Center),
                )
                .max_width(460),
            )
            .into();
        };
        // Each scrolls for itself: the form opens at its top, where Name has
        // the keyboard, and Cancel and Save lead back to where the page was
        // read. They had one scroll position between them, and neither is as
        // long as the other.
        match self.form.as_deref().filter(|_| self.editing) {
            // Left with Escape, it gives the ring back to Edit.
            Some(form) => keyed_in_place("edit", false, gives_back(self.edit_form(form))),
            None => keyed_in_place("read", true, self.viewer(t)),
        }
    }

    /// The examples block: each example card pairs its player with a
    /// collapsible analysis (and, in the read view, a practice recorder).
    fn media_section(&self) -> Element<'_, Message> {
        let editing = self.edit_view();
        let section = section_of(&self.vm, &self.shown, editing);
        let vm: &TechniqueDetailViewModel = &self.vm;
        let image = &self.voiceprint;
        // Editing builds the examples — analysis shown, no practice recorder.
        let builder: AnalysisBuilder<'_, Message> =
            Box::new(move || analysis::view(vm, image, !editing).map(Message::Analysis));
        section.view(&self.media, &self.players, Some(builder), Message::Media)
    }

    /// The read-only view: the same fields as the edit form, in the same
    /// order, display only, in the readable column. The aliases and tags as
    /// neutral tags, the examples, then the prose under sentence-case
    /// headings; empty fields read [`EMPTY_CONTENT`] (or [`NO_ITEMS`]).
    fn viewer<'a>(&'a self, t: &'a Technique) -> Element<'a, Message> {
        let page = column![
            properties(&t.aliases, &t.tags),
            Space::new().height(SECTION_GAP),
            self.media_section(),
            Space::new().height(SECTION_GAP),
            prose_section("Summary", &t.summary),
            Space::new().height(PROSE_GAP),
            prose_section("Description", &t.description),
            Space::new().height(PROSE_GAP),
            prose_section("How to produce it", &t.cues),
            Space::new().height(PROSE_GAP),
            prose_section("Exercises", &t.exercises),
            Space::new().height(PROSE_GAP),
            prose_section("Acoustic signature in Vocara", &t.acoustic_signature),
        ];
        reading_column(page)
    }

    /// The edit form, in the readable column: the labelled fields, then the
    /// examples block, then the prose, each under its sentence-case label.
    /// Frozen while the save commits: the commit snapshotted the form and the
    /// media draft when it started, so text or media edits made during it
    /// would be silently thrown away when the save lands and the screen drops
    /// out of edit mode.
    fn edit_form<'a>(&'a self, form: &'a EditForm) -> Element<'a, Message> {
        let enabled = !self.vm.saving();
        let line = |label: &str, value: &'a str, hint: &str, field: LineField| {
            let input = studio_field(label, value)
                .hint(hint)
                .on_input(move |v| Message::Field(field, v))
                .id(field.id())
                .enabled(enabled);
            Element::from(match field {
                LineField::Name => input.error(form.name_error.clone()),
                LineField::Aliases | LineField::Tags => input,
            })
        };
        let prose = |label: &str,
                     content: &'a text_editor::Content,
                     hint: &str,
                     lines: (u16, u16),
                     field: ProseField| {
            Element::from(
                studio_prose_field(label, content, lines.0, lines.1)
                    .hint(hint)
                    .on_action(move |a| Message::Prose(field, a))
                    .id(field.id())
                    .enabled(enabled),
            )
        };
        let page: Column<'a, Message> = column![
            line("Name", &form.name, "e.g. Twang", LineField::Name),
            Space::new().height(NAME_GAP),
            line(
                ALIASES_LABEL,
                &form.aliases,
                "e.g. Edge, Brassy quality",
                LineField::Aliases,
            ),
            Space::new().height(FIELD_GAP),
            line(
                TAGS_LABEL,
                &form.tags,
                "e.g. EVT, Voice quality, Resonance",
                LineField::Tags,
            ),
            Space::new().height(SECTION_GAP),
            // Examples sit right after the identity fields so they're
            // visible without scrolling past the long prose fields.
            self.media_section(),
            Space::new().height(SECTION_GAP),
            prose(
                "Summary",
                &form.summary,
                "One line shown on the card",
                (1, 2),
                ProseField::Summary,
            ),
            Space::new().height(FIELD_GAP),
            prose(
                "Description",
                &form.description,
                "What the technique is",
                (3, 8),
                ProseField::Description,
            ),
            Space::new().height(FIELD_GAP),
            prose(
                "How to produce it",
                &form.cues,
                "Cues, sensations, steps",
                (3, 8),
                ProseField::Cues,
            ),
            Space::new().height(FIELD_GAP),
            prose(
                "Exercises",
                &form.exercises,
                "Drills to practice it",
                (2, 6),
                ProseField::Exercises,
            ),
            Space::new().height(FIELD_GAP),
            prose(
                "Acoustic signature in Vocara",
                &form.acoustic,
                ACOUSTIC_HINT,
                (2, 6),
                ProseField::Acoustic,
            ),
        ];
        reading_column(page)
    }
}
impl Screen for TechniqueDetailScreen {
    type Message = Message;

    fn update(&mut self, message: Message, _services: &Services) -> Update<Message> {
        if self.vm.is_disposed() {
            return self.after_closing(message);
        }
        self.handle(message).into_update()
    }

    fn view(&self) -> Element<'_, Message> {
        let page = column![
            self.header(),
            container(self.content())
                .width(Length::Fill)
                .height(Length::Fill)
        ];
        // In the editor, Escape is Cancel (its discard prompt included),
        // as a sheet's Cancel answers it, in a field too (see `on_escape`);
        // it did nothing, and the editor has no Back. In the read view it
        // is the back button's, as on every page with one: it did nothing
        // there either. Handled before the video controls, whose Escape
        // leaves a fullscreen an inline video is not in.
        let page = if self.editing {
            let cancel = (self.edit_view() && !self.cancel_blocked()).then_some(Message::Cancel);
            on_escape(page, cancel)
        } else {
            on_escape_back(page, Message::Back)
        };
        // The video controls holding the keyboard get the keys nothing on
        // the page took.
        let page = self.players.shortcuts(page, self.vm.mic_live(), |m| {
            Message::Media(media_section::Message::Player(m))
        });
        // In the editor, a drop beside the examples' zone says where clips
        // go, not let go without a word. (Wrapped in the read view too, so
        // the page keeps its widgets' state as the editor opens.)
        let page = unclaimed_drop(page, |_| Message::DropMissed);
        let mut layers = stack![container(page)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(theme::page)];
        if let Some(snacks) = self.snacks.view() {
            layers = layers.push(snacks.map(snack_message));
        }
        layers.into()
    }

    /// A video's fullscreen route, over the whole window.
    fn overlay(&self) -> Option<Element<'_, Message>> {
        self.players
            .overlay()
            .map(|view| view.map(|m| Message::Media(media_section::Message::Player(m))))
    }

    /// The recorder's ticks while it asks for them, the players' poll, and
    /// the remote-applied events (with no sync configured they never fire).
    fn subscription(&self, _on_top: bool) -> Subscription<Message> {
        let mut subscriptions = vec![
            self.remote_applied
                .subscription()
                .map(Message::RemoteApplied),
            media_section::subscription(&self.players).map(Message::Media),
        ];
        if self.vm.next_tick_due().is_some() {
            subscriptions.push(
                iced::time::every(MicRecordingController::TICK_PERIOD).map(|_| Message::Tick),
            );
        }
        subscriptions.push(self.snacks.subscription().map(snack_message));
        Subscription::batch(subscriptions)
    }

    /// The edit form's text and its staged examples.
    fn unsaved(&self) -> Vec<Unsaved> {
        let edit = self.unsaved_edit().then(|| Unsaved {
            what: Some("this technique"),
            question: discard_dialog(),
        });
        edit.into_iter().collect()
    }

    fn keep_editing(&mut self, _services: &Services) -> Update<Message> {
        let mut step = Step::new();
        self.give_keyboard_back(&mut step);
        step.into_update()
    }

    /// As the editor's own Cancel discards: an example still recording is
    /// what a quit saves by itself (`TechniqueDetailViewModel::quit_finalize`),
    /// discarded or not.
    fn discard_unsaved(&mut self, _services: &Services) -> Update<Message> {
        let mut step = Step::new();
        self.discard(&mut step);
        step.into_update()
    }

    /// An example, or a take being recorded.
    fn sounds(&self) -> bool {
        self.vm.mic_live() || self.players.any_playing()
    }

    /// The page left the stack: the view model's edit session closes (as
    /// [`Self::dispose_form`] closes it, but the form stays, as the page's
    /// picture does), then the view model; the clean-up they hand over runs
    /// on threads of its own (nothing waits for it). The players stop where
    /// they are.
    fn dispose(&mut self, _services: &Services) {
        let mut next = self.vm.end_edit();
        next.extend(self.vm.dispose());
        for job in next.jobs() {
            job.detach();
        }
        self.players.pause_all();
    }

    /// The page has slid out: its players close, and its analyses and their
    /// images go. The players closed as it left the stack, and their cards
    /// and all the page below them jumped up as it slid.
    fn let_go(&mut self) {
        self.players = ExamplePlayers::new();
        self.vm.let_go();
        self.voiceprint.clear();
        release_spectrogram_images();
    }

    /// The snack bar showing, for the time it has left, then the ones
    /// waiting, for all of theirs; each queued behind the ones before it.
    fn take_snack_bars(&mut self) -> Vec<SnackBar> {
        self.snacks.take(snack::now())
    }
}

/// The unsaved-changes dialog (`_confirmDiscard`): Cancel's, and the app's
/// before anything drops the page.
fn discard_dialog() -> ConfirmDialog {
    ConfirmDialog::new(DISCARD_TITLE)
        .body("Your edits to this technique have not been saved yet. This cannot be undone.")
        .confirm_label("Discard")
        .cancel_label("Keep editing")
}

/// The page's content in its readable column: at most [`CONTENT_WIDTH`]
/// wide, centred, in the page's padding, scrolling vertically.
fn reading_column<'a>(page: Column<'a, Message>) -> Element<'a, Message> {
    scrollable(
        container(
            container(page.width(Length::Fill))
                .width(Length::Fill)
                .max_width(CONTENT_WIDTH),
        )
        .center_x(Length::Fill)
        .padding(PAGE_PADDING),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .fading()
    .into()
}

/// A section's heading in the read view and over the examples: 13 px
/// semibold `TEXT_PRIMARY`, sentence case.
pub fn section_heading<'a, M: 'a>(label: &'a str) -> Element<'a, M> {
    studio_text(label)
        .size(type_scale::TITLE)
        .font(font::SEMIBOLD)
        .line_height(Pixels(18.0))
        .color(Studio::TEXT_PRIMARY)
        .into()
}

/// `placeholder`: what a field with nothing in it reads, at `size` on
/// `line` px lines, in `TEXT_DISABLED`.
fn empty_content<'a>(placeholder: &'a str, size: f32, line: f32) -> Element<'a, Message> {
    studio_text(placeholder)
        .size(size)
        .line_height(Pixels(line))
        .color(Studio::TEXT_DISABLED)
        .into()
}

/// A prose field of the read view: its heading, then its text at 13 px on
/// 20 px lines (or [`EMPTY_CONTENT`]).
fn prose_section<'a>(label: &'a str, value: &'a str) -> Element<'a, Message> {
    let body: Element<'a, Message> = if dart_string::trim(value).is_empty() {
        empty_content(EMPTY_CONTENT, PROSE_SIZE, PROSE_LINE)
    } else {
        // Inside the reading column, never past it.
        container(
            studio_text(value)
                .size(PROSE_SIZE)
                .line_height(Pixels(PROSE_LINE))
                .color(Studio::TEXT_PRIMARY)
                .prose(),
        )
        .width(Length::Fill)
        .clip(true)
        .into()
    };
    column![section_heading(label), Space::new().height(6), body]
        .width(Length::Fill)
        .into()
}

/// The aliases and the tags: a row each, its label in a column of its own
/// (12 px `TEXT_SECONDARY`), then its items as neutral tags (or
/// [`NO_ITEMS`]).
fn properties<'a>(aliases: &'a [String], tags: &'a [String]) -> Element<'a, Message> {
    let property = |label: &'a str, items: &'a [String]| -> Element<'a, Message> {
        let value: Element<'a, Message> = if items.is_empty() {
            container(empty_content(NO_ITEMS, type_scale::BODY, TAG_HEIGHT)).into()
        } else {
            tag_row(items)
        };
        row![
            container(
                studio_text(label)
                    .size(type_scale::BODY)
                    .line_height(Pixels(TAG_HEIGHT))
                    .color(Studio::TEXT_SECONDARY),
            )
            .width(PROPERTY_LABEL_WIDTH),
            container(value).width(Length::Fill),
        ]
        .align_y(Vertical::Top)
        .into()
    };
    column![
        property("Aliases", aliases),
        Space::new().height(8),
        property("Tags", tags),
    ]
    .width(Length::Fill)
    .into()
}

/// `_ChipRow`: the aliases or the tags as neutral tags (`DESIGN.md`: no
/// chips, no coral), wrapping: 20 px, radius 4, 11 px `TEXT_SECONDARY` on
/// `CONTROL`, 4 apart. Each on one line, at most [`TAG_MAX_WIDTH`] wide, a
/// longer one cut short with "…" (in the middle, as every tag is:
/// `with_whole_tag`) and whole in its tooltip, as the cards' tags: it
/// wrapped inside its 20 px pill and ran into the next.
fn tag_row<'a>(labels: &'a [String]) -> Element<'a, Message> {
    let tags = labels.iter().map(|label| {
        let chip = container(
            studio_text(label.as_str())
                .size(type_scale::LABEL)
                .line_height(Pixels(type_scale::LINE))
                .color(Studio::TEXT_SECONDARY)
                .ellipsis_middle(),
        )
        .height(TAG_HEIGHT)
        .max_width(TAG_MAX_WIDTH)
        .padding([0, 7])
        .center_y(TAG_HEIGHT)
        .clip(true)
        .style(|_| boxed(Some(Studio::CONTROL), radius::SMALL, None));
        with_whole_tag(chip, label)
    });
    Row::with_children(tags)
        .spacing(4)
        .align_y(Vertical::Center)
        .wrap()
        .vertical_spacing(4)
        .into()
}
