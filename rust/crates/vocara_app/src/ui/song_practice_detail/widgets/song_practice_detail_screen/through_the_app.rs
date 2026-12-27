//! The song practice page through the whole app — the router, the page
//! stack and the dialog stack, over an in-memory library with the app's own
//! services: Home → a practice → back (`home_reopen_test.dart`: the page
//! loaded, popped back to the same Home), a practice that cannot be loaded
//! still having a way back, a deep link to `/song/<id>` (its back chevron
//! goes Home, where nothing lies beneath), and the page cases of
//! `detail_arrange_journey_test.dart` that need no audio device: the deep
//! link booting into the seeded takes, the dock, the interpretation
//! switcher, New take and a note added from a take's header, each
//! round-tripping through the store. (`ui_journey_test.dart` runs through
//! this page from Home's own journeys.) And the toast a take's finalize
//! shows as Back leaves, which stays up on Home (Dart's `ScaffoldMessenger`
//! sat above the pages) until its time is up or Home toasts over it. And
//! the lyrics and the note typed and not saved yet, which a Back, a quit
//! and an update's relaunch ask about first (`app::leaving`). And what a
//! closed page, or a quit, could not save. And the question a backing still
//! being extracted asks before leaving stops it.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Condvar;

use iced::Size;
use iced_test::selector::{Candidate, Target};
use iced_test::Simulator;
use vocara_model::config::environment::AppEnvironment;
use vocara_model::models::audio_track::AudioTrackKind;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::new_id;
use vocara_services::audio_dsp::write_wav_mono;
use vocara_services::persistence::RepairOutcome;
use vocara_services::source_separation_service::{
    FakeSourceSeparationService, Progress, SeparationError, SeparationResult, SeparationTicket,
    SourceSeparationService,
};

use super::*;
use crate::app::library::{Library, LibraryOpen};
use crate::app::quit::{NoQuitHooks, QuitHooks};
use crate::app::{self, App, Boot, LibraryEvent, Page};
use crate::router::{Navigation, PageId, Route};
use crate::services::ServicesFactory;
use crate::ui::core::icons::{self, Icon};
use crate::ui::core::theme::font;
use crate::ui::core::widgets::confirm_dialog;
use crate::ui::home::testing::{run_task, spawn_task, FakePractices};
use crate::ui::redrawn::Picture;
use crate::ui::song_practice_detail::view_model::analysis_cache::DockTab;
use crate::ui::song_practice_detail::view_model::analysis_source::AnalysisSource;
use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::SETTINGS_UNREAD;

const SIZE: Size = Size::new(1440.0, 1000.0);

fn settings() -> iced::Settings {
    let mut settings = crate::app::settings();
    settings.fonts = font::FACES
        .iter()
        .copied()
        .chain([icons::FONT_BYTES])
        .map(Cow::Borrowed)
        .collect();
    settings
}

/// The first text reading `label`, in tree order.
fn text_of(label: &str) -> impl FnMut(Candidate<'_>) -> Option<Target> + Send {
    let label = label.to_string();
    move |candidate: Candidate<'_>| match &candidate {
        Candidate::Text { content, .. } if *content == label => Some(Target::from(candidate)),
        _ => None,
    }
}

/// A library holding a practice with `takes` vocal takes over real WAVs
/// (Dart's `seedPracticeWithTakes`), and its id; the files' folder lives as
/// long as the test.
fn seeded(takes: usize) -> (Arc<Library>, String, tempfile::TempDir) {
    let library = Arc::new(Library::in_memory());
    let dir = tempfile::tempdir().expect("a temp dir");
    let created = library
        .song_repo
        .create_practice("Seeded song")
        .expect("created");
    let samples: Vec<f32> = (0..44100).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
    let now = DateTime::local_ymd(2026, 6, 20);
    let tracks = (1..=takes)
        .map(|n| {
            let path = dir.path().join(format!("take{n}.wav"));
            std::fs::write(&path, write_wav_mono(&samples, 44100)).expect("a wav");
            Arc::new(AudioTrack {
                version_id: created.active_version_id.clone(),
                ..AudioTrack::new(new_id(), AudioTrackKind::Vocal, format!("Take {n}"), now)
                    .with_audio(path.to_string_lossy(), 0, 1000, Vec::new())
            })
        })
        .collect();
    library
        .song_repo
        .save_practice(&SongPractice {
            vocal_tracks: tracks,
            ..created.clone()
        })
        .expect("seeded");
    (library, created.id, dir)
}

/// The app at `start` (Home when `None`), over `library`, every task run.
fn boot(library: Arc<Library>, start: Option<&str>) -> App {
    boot_over(library, start, Services::detached)
}

/// [`boot`], over the services `services` makes.
fn boot_over(library: Arc<Library>, start: Option<&str>, services: ServicesFactory) -> App {
    boot_hooked(library, start, services, Arc::new(NoQuitHooks))
}

/// [`boot_over`], a quit running `hooks`.
fn boot_hooked(
    library: Arc<Library>,
    start: Option<&str>,
    services: ServicesFactory,
    hooks: Arc<dyn QuitHooks>,
) -> App {
    let mut boot = Boot::new(AppEnvironment::Dev);
    boot.start = start.map(str::to_string);
    boot.services = services;
    boot.quit_hooks = hooks;
    let (mut app, _open) = App::new(boot);
    let task = app.update(app::Message::Library(LibraryEvent::Finished(
        LibraryOpen::Opened(library),
    )));
    settle(&mut app, task);
    app
}

/// Runs `task` and everything it leads to.
fn settle(app: &mut App, task: Task<app::Message>) {
    let mut queue: VecDeque<app::Message> = run_task(task).into();
    while let Some(message) = queue.pop_front() {
        let task = app.update(message);
        queue.extend(run_task(task));
    }
}

/// Runs `task`, handing the app each message as it comes (and settling
/// what that leads to): for a task that waits on the app meanwhile.
fn pump(app: &mut App, task: Task<app::Message>) {
    for message in spawn_task(task) {
        let task = app.update(message);
        settle(app, task);
    }
}

fn ui(app: &App) -> Simulator<'_, app::Message> {
    Simulator::with_size(settings(), SIZE, app.view())
}

fn click(app: &mut App, label: &str) {
    // On screen: a dialog takes no press before, its fade in and its first
    // frames drawn.
    app.on_screen();
    let messages: Vec<app::Message> = {
        let mut ui = ui(app);
        crate::ui::core::widgets::confirm_dialog::testing::show(&mut ui);
        ui.click(text_of(label))
            .unwrap_or_else(|e| panic!("{label}: {e:?}"));
        ui.into_messages().collect()
    };
    for message in messages {
        let task = app.update(message);
        settle(app, task);
    }
}

fn shows(app: &App, label: &str) -> bool {
    ui(app).find(text_of(label)).is_ok()
}

/// The song page on top.
fn song(app: &App) -> (PageId, &SongPracticeDetailScreen) {
    match app.top() {
        Some((id, Page::Song(screen))) => (id, &**screen),
        other => panic!("a song page on top, not {other:?}"),
    }
}

/// Sends the song page on top `message`.
fn send(app: &mut App, message: Message) {
    let (id, _) = song(app);
    let task = app.update(app::Message::Song(id, message));
    settle(app, task);
}

fn back(app: &mut App) {
    // No double click's second: a song opened again soon after has its Back,
    // once it is all the way in, where the last was clicked.
    crate::ui::core::widgets::last_press::forget();
    click(app, "Back");
}

// home_reopen_test: 'the transport back chevron returns Home ready to open
// the next practice' — the page between: it loads, and its chevron pops back
// to the very Home that pushed it (whose open guard the pop releases).
#[test]
fn home_opens_a_practice_whose_page_loads_and_its_chevron_pops_back() {
    let (library, id, _dir) = seeded(1);
    let mut app = boot(library, None);
    let (home, _) = app.top().expect("running");
    // Pushed as Home pushes a card's practice.
    let task = app.update(app::Message::Navigate(Navigation::Push(Route::Song {
        id: id.clone(),
    })));
    settle(&mut app, task);
    assert_eq!(
        app.routes(),
        [Some(Route::Home), Some(Route::Song { id: id.clone() })]
    );
    assert!(song(&app).1.view_model().practice().is_some(), "loaded");
    assert!(shows(&app, "Seeded song"), "the transport's title");
    assert!(shows(&app, "Vocal takes"));
    assert!(shows(&app, "Take 1"));

    back(&mut app);
    assert_eq!(app.routes(), [Some(Route::Home)]);
    assert_eq!(
        app.top().map(|(id, _)| id),
        Some(home),
        "popped, not replaced"
    );
    assert_eq!(app.lingering(), 0, "nothing left landing");
}

// home_reopen_test: 'a practice that cannot be loaded still has a way back'.
// Loading and load failure showed no transport bar, so no back control: the
// user was stuck, and the opener's awaited push never completed.
#[test]
fn a_practice_that_cannot_be_loaded_still_has_a_way_back() {
    let mut app = boot(Arc::new(Library::in_memory()), None);
    let (home, _) = app.top().expect("running");
    let task = app.update(app::Message::Navigate(Navigation::Push(Route::Song {
        id: "missing".into(),
    })));
    settle(&mut app, task);
    assert!(shows(&app, NOT_LOADED));
    // The bar shown with no workspace: the toolbar's back button.
    click(&mut app, "Back");
    assert_eq!(app.routes(), [Some(Route::Home)]);
    assert_eq!(
        app.top().map(|(id, _)| id),
        Some(home),
        "the push completed"
    );
}

// It said "Couldn't load this practice.", and Repair "Everything looks
// consistent."
#[test]
fn a_song_with_a_setting_that_cant_be_read_opens_again_after_a_repair() {
    for damage in ["fx_json = '{\"a\"2}'", "volume = ''"] {
        let (library, id, _dir) = seeded(1);
        let damage = format!("UPDATE tracks SET {damage}");
        let db = library.persistence().db();
        db.execute(&damage, []).expect("damaged");
        let mut app = boot(Arc::clone(&library), None);
        let open = |app: &mut App| {
            let song = Route::Song { id: id.clone() };
            let task = app.update(app::Message::Navigate(Navigation::Push(song)));
            settle(app, task);
        };
        open(&mut app);
        assert!(shows(&app, SETTINGS_UNREAD) && !shows(&app, NOT_LOADED));

        let repair = |agreed| library.persistence().repair_library(agreed).expect("run");
        if let RepairOutcome::Asks { repairs, .. } = repair(None) {
            repair(Some(&repairs));
        }
        click(&mut app, "Back");
        open(&mut app);
        assert!(shows(&app, "Take 1") && !shows(&app, SETTINGS_UNREAD));
    }
}

// detail_arrange_journey: 'deep-link boots into the seeded practice with
// both takes'; and a deep-linked page is the ROOT of the stack, so its back
// chevron goes Home rather than popping into nothing (deep_link_back_test).
#[test]
fn a_deep_linked_practice_boots_with_its_takes_and_its_chevron_goes_home() {
    let (library, id, _dir) = seeded(2);
    let mut app = boot(library, Some(&crate::router::song_practice(&id)));
    assert_eq!(app.routes(), [Some(Route::Song { id: id.clone() })]);
    assert!(shows(&app, "Take 1") && shows(&app, "Take 2"));
    assert!(
        shows(&app, "Play"),
        "transport play is available once the practice has tracks"
    );

    back(&mut app);
    assert_eq!(app.routes(), [Some(Route::Home)]);
    assert!(shows(&app, "Seeded song"), "Home lists it");
}

// detail_arrange_journey: 'the bottom analysis dock opens'.
#[test]
fn the_bottom_analysis_dock_opens() {
    let (library, id, _dir) = seeded(2);
    let mut app = boot(library, Some(&crate::router::song_practice(&id)));
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::DockTab;
    use crate::ui::song_practice_detail::widgets::bottom_dock::toggle_label;
    assert!(
        shows(&app, toggle_label(false, DockTab::AnalysisSummary)),
        "starts closed"
    );
    click(&mut app, toggle_label(false, DockTab::AnalysisSummary));
    assert!(shows(&app, toggle_label(true, DockTab::AnalysisSummary)));
}

// detail_arrange_journey: 'the interpretation switcher opens its menu'.
#[test]
fn the_interpretation_switcher_opens_its_menu() {
    let (library, id, _dir) = seeded(2);
    let mut app = boot(library, Some(&crate::router::song_practice(&id)));
    let active = song(&app)
        .1
        .view_model()
        .practice()
        .and_then(|p| p.active_version().map(|v| v.name.clone()))
        .expect("an interpretation");
    // The pop-up reads the active interpretation.
    click(&mut app, &active);
    assert!(shows(&app, NEW_INTERPRETATION));
    assert!(shows(&app, &active), "the seeded interpretation is listed");
}

// detail_arrange_journey: 'the "New take" button adds an empty vocal lane'.
#[test]
fn the_new_take_button_adds_an_empty_vocal_lane() {
    let (library, id, _dir) = seeded(2);
    let mut app = boot(library.clone(), Some(&crate::router::song_practice(&id)));
    click(&mut app, "New take");
    assert!(shows(&app, "Take 3"));
    let stored = library.song_repo.get_practice(&id).expect("stored");
    assert_eq!(stored.vocal_tracks.len(), 3, "saved");
}

// detail_arrange_journey: 'adding a note via the take header persists it on
// the take'.
#[test]
fn adding_a_note_via_the_take_header_persists_it_on_the_take() {
    let (library, id, _dir) = seeded(2);
    let mut app = boot(library.clone(), Some(&crate::router::song_practice(&id)));
    click(&mut app, track_row::ADD_NOTE);
    assert!(song(&app).1.note_editor().is_some(), "the editor opened");
    assert!(shows(&app, "Add"));
    send(
        &mut app,
        Message::NoteEditor(note_editor::Message::Edit(
            iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Paste(
                Arc::new("breath runs out here".into()),
            )),
        )),
    );
    click(&mut app, "Add");
    assert!(song(&app).1.note_editor().is_none(), "confirming closes it");
    let stored = library.song_repo.get_practice(&id).expect("stored");
    let notes: Vec<String> = stored
        .vocal_tracks
        .iter()
        .flat_map(|t| t.notes.iter().map(|n| n.content.clone()))
        .collect();
    assert_eq!(notes, ["breath runs out here"]);
}

/// Escape pressed in the app as it is now, and what it led to.
fn escape(app: &mut App) {
    app.on_screen();
    let messages: Vec<app::Message> = {
        let mut ui = ui(app);
        confirm_dialog::testing::show(&mut ui);
        let _ = ui.tap_key(iced::keyboard::Key::Named(
            iced::keyboard::key::Named::Escape,
        ));
        ui.into_messages().collect()
    };
    for message in messages {
        let task = app.update(message);
        settle(app, task);
    }
}

// Escape in the note editor threw what was typed away without a word. Over
// typed text it asks first, as the lyrics editor does; the question's own
// Escape closes the question alone, the editor kept with its text; its
// Discard closes both.
#[test]
fn escape_over_a_typed_note_asks_and_the_questions_escape_keeps_editing() {
    let (library, id, _dir) = seeded(1);
    let mut app = boot(library.clone(), Some(&crate::router::song_practice(&id)));
    click(&mut app, track_row::ADD_NOTE);
    send(
        &mut app,
        Message::NoteEditor(note_editor::Message::Edit(
            iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Paste(
                Arc::new("breath runs out".into()),
            )),
        )),
    );
    escape(&mut app);
    assert_eq!(app.dialogs(), 1, "asked");
    assert!(shows(&app, note_editor::DISCARD_NEW_TITLE));
    escape(&mut app);
    assert_eq!(app.dialogs(), 0, "the question closed");
    let editor = song(&app).1.note_editor().expect("the editor kept");
    assert_eq!(editor.text(), "breath runs out");
    escape(&mut app);
    click(&mut app, "Discard");
    assert_eq!(app.dialogs(), 0);
    assert!(song(&app).1.note_editor().is_none(), "discarded");
    let stored = library.song_repo.get_practice(&id).expect("stored");
    assert!(stored.vocal_tracks.iter().all(|t| t.notes.is_empty()));
}

/// The `n`th text reading `label`, in tree order (from 0).
fn nth_text(label: &str, n: usize) -> impl FnMut(Candidate<'_>) -> Option<Target> + Send {
    let label = label.to_string();
    let mut seen = 0;
    move |candidate: Candidate<'_>| match &candidate {
        Candidate::Text { content, .. } if *content == label => {
            seen += 1;
            (seen == n + 1).then(|| Target::from(candidate))
        }
        _ => None,
    }
}

// A double click on the note editor's Delete whose two clicks came in one
// update (a slow frame): it asked "Delete this note?" twice, and two
// dialogs stacked up. Their Delete deleted the note, and the other stayed
// up, its Delete doing nothing, for a note no longer there.
#[test]
fn a_double_click_on_a_notes_delete_asks_once_and_leaves_nothing_behind() {
    use iced::mouse::{Button, Event as Mouse};
    use iced::Event;
    let (library, id, _dir) = seeded(1);
    let mut app = boot(library.clone(), Some(&crate::router::song_practice(&id)));
    click(&mut app, track_row::ADD_NOTE);
    send(
        &mut app,
        Message::NoteEditor(note_editor::Message::Edit(
            iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Paste(
                Arc::new("flat here".into()),
            )),
        )),
    );
    click(&mut app, "Add");
    let notes = || {
        let stored = library.song_repo.get_practice(&id).expect("stored");
        let track = stored.vocal_tracks[0].clone();
        (
            track.id.clone(),
            track.notes.iter().map(|n| n.id.clone()).collect::<Vec<_>>(),
        )
    };
    let (track_id, ids) = notes();
    assert_eq!(ids.len(), 1, "a note to delete");
    send(
        &mut app,
        Message::Lyrics(lyrics_panel::Message::EditNote {
            track_id,
            note_id: ids[0].clone(),
        }),
    );
    assert!(song(&app).1.note_editor().is_some(), "the editor opened");
    let click = [
        Event::Mouse(Mouse::ButtonPressed(Button::Left)),
        Event::Mouse(Mouse::ButtonReleased(Button::Left)),
    ];
    app.on_screen();
    let messages: Vec<app::Message> = {
        let mut ui = ui(&app);
        confirm_dialog::testing::show(&mut ui);
        let delete = ui.find(text_of("Delete")).expect("its Delete").bounds();
        ui.point_at(delete.center());
        let _ = ui.simulate([click.clone(), click].concat());
        ui.into_messages().collect()
    };
    assert_eq!(messages.len(), 2, "its Delete asked twice: {messages:?}");
    for message in messages {
        let task = app.update(message);
        settle(&mut app, task);
    }
    assert_eq!(app.dialogs(), 1, "one dialog");
    // The dialog's Delete, over the editor's.
    app.on_screen();
    let answer: Vec<app::Message> = {
        let mut ui = ui(&app);
        confirm_dialog::testing::show(&mut ui);
        ui.click(nth_text("Delete", 1))
            .expect("the dialog's Delete");
        ui.into_messages().collect()
    };
    for message in answer {
        let task = app.update(message);
        settle(&mut app, task);
    }
    assert_eq!(app.dialogs(), 0, "nothing left asking");
    assert!(
        song(&app).1.note_editor().is_none(),
        "the editor went with it"
    );
    assert_eq!(notes().1, Vec::<String>::new(), "deleted");
    assert!(!shows(&app, "Delete this note?"));
}

// ------------------------------------------------- a toast as the page goes

/// What a take whose recorder dropped a second of audio (48 000 frames)
/// says as it lands.
const DROPPED: &str = "Recording dropped about 1000 ms of audio while the disk was busy. \
                       The take has small gaps.";

/// Home's toast for a practice that could not be created.
const CREATE_FAILED: &str = "Couldn\u{2019}t create the practice. Please try again.";

/// The app at Home over `services`, with the take-flow page (a backing and
/// a take, over the page tests' fakes) pushed over it as Home pushes a
/// practice, recording a take its recorder will have dropped a second of.
fn recording_over_home(services: ServicesFactory) -> App {
    let mut app = boot_over(Arc::new(Library::in_memory()), None, services);
    let (screen, opening) = super::tests::take_flow_page(app.services(), 48_000);
    let task = app.push_page(Page::Song(Box::new(screen)), move |id| {
        opening.map(move |m| app::Message::Song(id, m))
    });
    settle(&mut app, task);
    assert!(song(&app).1.view_model().practice().is_some(), "loaded");
    // REC. The start hands its take setup to the page and waits for the
    // answer: its messages land as they come.
    let (id, _) = song(&app);
    let task = app.update(app::Message::Song(
        id,
        Message::Transport(detail_transport_bar::Message::StartRecording),
    ));
    pump(&mut app, task);
    assert!(song(&app).1.view_model().is_recording());
    app
}

/// Home's practices refuse to be created.
fn refusing_creates(library: Arc<Library>, environment: AppEnvironment) -> Services {
    let mut services = Services::detached(library, environment);
    let practices = FakePractices::with(Vec::new());
    practices.state().uncreatable = true;
    services.song_repo = practices;
    services
}

/// Takes down the snack bar the app shows, its time up, and lets it leave.
fn time_up(app: &mut App) {
    let timer = app.snack_timer().expect("a snack bar's timer runs");
    snack::testing::pass(timer.deadline - snack::now());
    let task = app.update(app::Message::SnackBarExpired(timer.seq));
    settle(app, task);
    snack::testing::pass(snack::TRANSITION);
    let task = app.update(app::Message::SnackBarFrame(snack::now()));
    settle(app, task);
}

// song_practice_detail_screen.dart: Back during a take awaits
// `stopBeforeLeaving`, whose finalize toasts just before the page pops; the
// app-wide `ScaffoldMessenger` kept that snack bar up on Home for the rest of
// its 2.8 s. The page's own snack bar went with the page: the message was
// never seen.
#[test]
fn a_takes_finalize_toast_at_back_stays_up_on_home_until_its_time_is_up() {
    let mut app = recording_over_home(Services::detached);
    back(&mut app);
    let up_until = snack::now() + snack::TRANSITION + SNACK_DURATION;
    assert_eq!(app.routes(), [Some(Route::Home)], "the page left");
    assert_eq!(app.lingering(), 0, "its take landed");
    assert!(shows(&app, DROPPED), "Home shows the take's toast");
    assert!(shows(&app, "New practice"), "over Home");

    let bar = app.snack_bar().expect("the app shows it");
    assert_eq!(bar.text, DROPPED);
    let timer = app.snack_timer().expect("its timer runs");
    assert_eq!(timer.deadline, up_until, "for the time it had left");

    time_up(&mut app);
    assert!(!shows(&app, DROPPED), "gone once its time is up");
    assert!(app.snack_timer().is_none(), "and no timer runs on");
}

// Home's toast cleared the snack bars up first (`clearSnackBars()`, then
// `showSnackBar`): a failed create's says so in place of the take's.
#[test]
fn a_home_toast_replaces_the_takes_toast() {
    let mut app = recording_over_home(refusing_creates);
    back(&mut app);
    assert!(shows(&app, DROPPED));
    snack::testing::pass(snack::TRANSITION);

    click(&mut app, "New practice");
    let task = app.update(app::Message::Dialog(confirm_dialog::Message::Input(
        "Encore".into(),
    )));
    settle(&mut app, task);
    click(&mut app, "Create");
    // The take's leaves first.
    assert!(shows(&app, DROPPED), "leaving");
    snack::testing::pass(snack::TRANSITION);
    let task = app.update(app::Message::SnackBarFrame(snack::now()));
    settle(&mut app, task);
    assert!(shows(&app, CREATE_FAILED), "Home's toast shows");
    assert!(!shows(&app, DROPPED), "in place of the take's");

    time_up(&mut app);
    assert!(!shows(&app, CREATE_FAILED), "then goes in its own time");
    assert!(!shows(&app, DROPPED), "with nothing left behind it");
}

// ------------------------------------------- text typed and not saved yet

use crate::ui::home::testing::focused_after;
use crate::ui::home::widgets::update_notice::testing::{image, release, updates_waiting_on};
use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::{
    LyricsMode, RightTab,
};
use crate::ui::technique_library::widgets::technique_detail_screen::DISCARD_TITLE;
use iced::widget::text_editor::{Action, Edit};
use vocara_services::self_update::Phase;

const LYRICS_BODY: &str =
    "Your edits to the lyrics have not been saved yet. This cannot be undone.";

fn lyrics(app: &mut App, message: lyrics_panel::Message) {
    send(app, Message::Lyrics(message));
}

/// Opens the lyrics editor and types `text` into it.
fn type_lyrics(app: &mut App, text: &str) {
    lyrics(
        app,
        lyrics_panel::Message::SetLyricsMode(lyrics_panel::LyricsMode::Edit),
    );
    paste_lyrics(app, text);
}

fn paste_lyrics(app: &mut App, text: &str) {
    lyrics(
        app,
        lyrics_panel::Message::EditorAction(Action::Edit(Edit::Paste(Arc::new(text.into())))),
    );
}

fn type_note(app: &mut App, text: &str) {
    send(
        app,
        Message::NoteEditor(note_editor::Message::Edit(Action::Edit(Edit::Paste(
            Arc::new(text.into()),
        )))),
    );
}

/// The song at `id`, pushed over Home as a card's click pushes it.
fn over_home(library: Arc<Library>, id: &str) -> App {
    let mut app = boot(library, None);
    let task = app.update(app::Message::Navigate(Navigation::Push(Route::Song {
        id: id.into(),
    })));
    settle(&mut app, task);
    app
}

/// Answers the dialog on top as its button `label` does: the field that
/// then holds the keyboard, if the answer gives it to one.
fn answer(app: &mut App, message: confirm_dialog::Message) -> Option<iced::widget::Id> {
    app.on_screen();
    let task = app.update(app::Message::Dialog(message));
    focused_after(app.view(), SIZE, task)
}

/// Counts the quits that went through the quit guard.
#[derive(Default)]
struct CountedQuits(AtomicUsize);

impl QuitHooks for CountedQuits {
    fn kill_separation_sidecars(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
    fn finalize_recordings(&self) {}
}

/// The song at `id` in an app that counts its quits.
fn counting_quits(library: Arc<Library>, id: &str) -> (App, Arc<CountedQuits>) {
    let hooks = Arc::new(CountedQuits::default());
    let app = boot_hooked(
        library,
        Some(&crate::router::song_practice(id)),
        Services::detached,
        hooks.clone(),
    );
    (app, hooks)
}

fn close_window(app: &mut App) {
    let task = app.update(app::Message::CloseRequested(iced::window::Id::unique()));
    settle(app, task);
}

fn cmd_q(app: &mut App) {
    let task = app.update(app::Message::QuitRequested);
    settle(app, task);
}

// Back threw the lyrics being typed away: Home opened at once, and the text
// was gone. It asks first, as the editor's own Cancel does.
#[test]
fn back_over_typed_lyrics_asks_before_it_drops_them() {
    let (library, id, _dir) = seeded(1);
    let mut app = over_home(library.clone(), &id);
    type_lyrics(&mut app, "First line");
    back(&mut app);
    assert_eq!(app.dialogs(), 1, "asked");
    assert!(shows(&app, DISCARD_TITLE) && shows(&app, LYRICS_BODY));
    assert_eq!(app.routes().len(), 2, "still on the song");

    let editor = song(&app).1.lyrics.editor_id();
    assert_eq!(
        answer(&mut app, confirm_dialog::Message::Cancel),
        Some(editor),
        "kept, the editor has the keyboard again"
    );
    assert_eq!(app.dialogs(), 0);
    assert_eq!(
        song(&app).1.lyrics.editor_text().as_deref(),
        Some("First line")
    );

    // (Not clicked: so soon, there, it is the first click's double click.)
    send(
        &mut app,
        Message::Transport(detail_transport_bar::Message::Back),
    );
    click(&mut app, "Discard");
    assert_eq!(app.routes(), [Some(Route::Home)], "discarded, it goes");
    assert_eq!(app.dialogs(), 0);
    let stored = library.song_repo.get_practice(&id).expect("stored");
    assert!(stored.lyrics.is_empty());
}

// A deep link's Back replaces the whole stack, and a menu or a key may ask
// for any other page: whatever drops the song asks. One Back of two handled
// in one update is enough to ask.
#[test]
fn whatever_drops_the_song_asks_once_about_its_lyrics() {
    let (library, id, _dir) = seeded(1);
    let song_page = [Some(Route::Song { id: id.clone() })];
    for navigation in [
        Navigation::PopOrGo(Route::Home),
        Navigation::Go(Route::Techniques),
        Navigation::Go(Route::Song { id: id.clone() }),
    ] {
        let mut app = boot(library.clone(), Some(&crate::router::song_practice(&id)));
        type_lyrics(&mut app, "First line");
        for _ in 0..2 {
            let task = app.update(app::Message::Navigate(navigation.clone()));
            settle(&mut app, task);
        }
        assert_eq!(app.dialogs(), 1, "{navigation:?}");
        assert_eq!(app.routes(), song_page);
        answer(&mut app, confirm_dialog::Message::Cancel);
        assert_eq!(app.dialogs(), 0);
        assert_eq!(app.routes(), song_page, "{navigation:?}");
        assert_eq!(
            song(&app).1.view_model().lyrics_draft(),
            Some("First line"),
            "{navigation:?}"
        );
    }
}

// Lyrics not changed, or saved, have nothing to lose.
#[test]
fn back_over_lyrics_unchanged_or_saved_asks_nothing() {
    let (library, id, _dir) = seeded(1);
    let mut app = over_home(library.clone(), &id);
    lyrics(
        &mut app,
        lyrics_panel::Message::SetLyricsMode(lyrics_panel::LyricsMode::Edit),
    );
    back(&mut app);
    assert_eq!(app.routes(), [Some(Route::Home)], "an empty editor");

    let mut app = over_home(library.clone(), &id);
    type_lyrics(&mut app, "First line");
    lyrics(&mut app, lyrics_panel::Message::ApplyEditedLyrics);
    back(&mut app);
    assert_eq!(app.routes(), [Some(Route::Home)], "saved");
    let stored = library.song_repo.get_practice(&id).expect("stored");
    assert_eq!(stored.lyrics.len(), 1);

    // Opened again, unchanged.
    let (mut app, quits) = counting_quits(library, &id);
    lyrics(
        &mut app,
        lyrics_panel::Message::SetLyricsMode(lyrics_panel::LyricsMode::Edit),
    );
    close_window(&mut app);
    assert_eq!(app.dialogs(), 0);
    assert_eq!(quits.0.load(Ordering::SeqCst), 1);
}

// A Save still landing as Back is pressed: the text is on its way to the
// library, which the page that left (or the quit) waits for.
#[test]
fn back_while_the_lyrics_are_being_saved_asks_nothing() {
    let (library, id, _dir) = seeded(1);
    let mut app = over_home(library.clone(), &id);
    // Pasted with times, which the lyrics then read without: they differ from
    // the text from the moment they are set.
    type_lyrics(&mut app, "[00:01.00]First line");
    let (page, _) = song(&app);
    let saving = app.update(app::Message::Song(
        page,
        Message::Lyrics(lyrics_panel::Message::ApplyEditedLyrics),
    ));
    let task = app.update(app::Message::Navigate(Navigation::PopOrGo(Route::Home)));
    assert_eq!(app.dialogs(), 0);
    assert_eq!(app.routes(), [Some(Route::Home)]);
    settle(&mut app, Task::batch([saving, task]));
    let stored = library.song_repo.get_practice(&id).expect("stored");
    assert_eq!(stored.lyrics.len(), 1, "saved");
}

// The lyrics wait as a draft while another tab shows, and under a page
// pushed over the song: neither asks, and a Back from the other tab does.
// Kept, the editor comes out from behind the tab, or the closed panel.
#[test]
fn a_draft_behind_another_tab_is_asked_about_and_brought_out() {
    let (library, id, _dir) = seeded(1);
    let mut app = over_home(library, &id);
    type_lyrics(&mut app, "First line");
    lyrics(
        &mut app,
        lyrics_panel::Message::SetRightTab(lyrics_panel::RightTab::Notes),
    );
    let task = app.update(app::Message::PreferencesRequested);
    settle(&mut app, task);
    assert_eq!(app.routes().last(), Some(&Some(Route::Settings)));
    assert_eq!(app.dialogs(), 0, "a page over it loses nothing");
    let task = app.update(app::Message::Navigate(Navigation::Pop));
    settle(&mut app, task);
    assert_eq!(app.dialogs(), 0, "nor does closing that page");
    assert_eq!(song(&app).1.view_model().lyrics_draft(), Some("First line"));

    lyrics(&mut app, lyrics_panel::Message::ToggleLyricsPanel);
    assert!(!song(&app).1.view_model().lyrics_open());
    back(&mut app);
    assert!(shows(&app, LYRICS_BODY));
    let focused = answer(&mut app, confirm_dialog::Message::Cancel);
    let screen = song(&app).1;
    assert!(screen.view_model().lyrics_open());
    assert_eq!(screen.view_model().right_tab(), RightTab::Lyrics);
    assert_eq!(screen.lyrics.editor_text().as_deref(), Some("First line"));
    assert_eq!(focused, Some(screen.lyrics.editor_id()));
}

// The note editor leaves the page's toolbar in reach: its Back threw the
// typed note away too.
#[test]
fn back_over_a_typed_note_asks_before_it_drops_it() {
    let (library, id, _dir) = seeded(1);
    let mut app = over_home(library, &id);
    click(&mut app, track_row::ADD_NOTE);
    type_note(&mut app, "breath runs out");
    let leave = |app: &mut App| {
        let task = app.update(app::Message::Navigate(Navigation::PopOrGo(Route::Home)));
        settle(app, task);
    };
    leave(&mut app);
    assert_eq!(app.dialogs(), 1);
    assert!(shows(&app, note_editor::DISCARD_NEW_TITLE));
    assert!(
        answer(&mut app, confirm_dialog::Message::Cancel).is_some(),
        "kept, its field has the keyboard again"
    );
    let editor = song(&app).1.note_editor().expect("kept");
    assert_eq!(editor.text(), "breath runs out");

    // Over unsaved lyrics as well, both are named.
    lyrics(
        &mut app,
        lyrics_panel::Message::SetLyricsMode(lyrics_panel::LyricsMode::Edit),
    );
    paste_lyrics(&mut app, "First line");
    leave(&mut app);
    assert_eq!(app.dialogs(), 1, "one question");
    assert!(shows(
        &app,
        "Your edits to the lyrics and this note have not been saved yet. This cannot be undone."
    ));
    click(&mut app, "Discard");
    assert_eq!(app.routes(), [Some(Route::Home)]);
}

// Closing the window and quitting lost the text without a word. The quit
// asks, once however often it is asked for; kept, nothing is quit, and the
// next quit asks again; discarded, the quit guard runs, once.
#[test]
fn a_quit_over_unsaved_lyrics_asks_once_and_goes_only_when_discarded() {
    let (library, id, _dir) = seeded(1);
    let (mut app, quits) = counting_quits(library, &id);
    type_lyrics(&mut app, "First line");
    for ask in [close_window, cmd_q] {
        ask(&mut app);
        close_window(&mut app);
        cmd_q(&mut app);
        assert_eq!(app.dialogs(), 1, "one question");
        assert!(shows(&app, LYRICS_BODY));
        let editor = song(&app).1.lyrics.editor_id();
        assert_eq!(
            answer(&mut app, confirm_dialog::Message::Cancel),
            Some(editor)
        );
        assert_eq!(app.dialogs(), 0, "no second question under it");
        assert!(!app.quitting());
    }
    assert_eq!(quits.0.load(Ordering::SeqCst), 0);
    cmd_q(&mut app);
    click(&mut app, "Discard");
    assert!(app.quitting(), "discarded, it quits");
    assert_eq!(app.dialogs(), 0);
    close_window(&mut app);
    assert_eq!(quits.0.load(Ordering::SeqCst), 1);
}

// macOS's quit is one the app is asked for, a repeat of it ignored while it
// is under way. Over the question it is not: the next Cmd+Q did nothing for
// a minute, then ended the process with the text unsaved.
#[test]
fn a_quit_kept_back_leaves_the_next_cmd_q_to_ask_again() {
    use vocara_services::quit_request::{QuitRequests, Verdict};
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let (library, id, _dir) = seeded(1);
    let (mut app, _quits) = counting_quits(library, &id);
    type_lyrics(&mut app, "First line");
    let now = std::time::Instant::now();
    for _ in 0..2 {
        assert_eq!(QuitRequests::global().terminate(now), Verdict::Asked);
        cmd_q(&mut app);
        answer(&mut app, confirm_dialog::Message::Cancel);
    }
    assert!(!app.quitting());
}

// The song may lie under another page as the app quits: its lyrics are as
// unsaved there. Kept, the pages over it go, and its editor shows.
#[test]
fn a_quit_from_settings_asks_about_the_song_under_it() {
    let (library, id, _dir) = seeded(1);
    let (mut app, quits) = counting_quits(library, &id);
    type_lyrics(&mut app, "First line");
    lyrics(
        &mut app,
        lyrics_panel::Message::SetRightTab(lyrics_panel::RightTab::Notes),
    );
    let task = app.update(app::Message::PreferencesRequested);
    settle(&mut app, task);
    cmd_q(&mut app);
    assert!(shows(&app, LYRICS_BODY));
    click(&mut app, "Keep editing");
    assert_eq!(app.routes(), [Some(Route::Song { id })], "back on the song");
    assert_eq!(
        song(&app).1.lyrics.editor_text().as_deref(),
        Some("First line")
    );
    assert_eq!(quits.0.load(Ordering::SeqCst), 0);
}

// A quit over a question already up about the text (the editor's own from
// its Cancel, or a Back's) takes its place: kept, the same question was
// still there under it.
#[test]
fn a_quit_takes_the_place_of_the_question_already_up() {
    let (library, id, _dir) = seeded(1);
    let (mut app, quits) = counting_quits(library, &id);
    type_lyrics(&mut app, "First line");
    let cancel: fn(&mut App) = |app| {
        lyrics(
            app,
            lyrics_panel::Message::SetLyricsMode(lyrics_panel::LyricsMode::Read),
        );
    };
    for first in [cancel, back] {
        first(&mut app);
        assert_eq!(app.dialogs(), 1);
        cmd_q(&mut app);
        assert_eq!(app.dialogs(), 1, "one question");
        answer(&mut app, confirm_dialog::Message::Cancel);
        assert_eq!(app.dialogs(), 0, "nothing left asking");
        assert_eq!(
            song(&app).1.lyrics.editor_text().as_deref(),
            Some("First line")
        );
    }
    // The page counts none of its own questions as still open: the editor's
    // Cancel asks, and is answered, as before.
    cancel(&mut app);
    click(&mut app, "Discard");
    assert_eq!(song(&app).1.view_model().lyrics_mode(), LyricsMode::Read);
    cmd_q(&mut app);
    assert_eq!(quits.0.load(Ordering::SeqCst), 1, "nothing left to ask");
}

// A dialog asking something else stays under the quit's question, to be
// answered once the text is kept.
#[test]
fn a_quit_kept_back_leaves_another_dialog_up() {
    let (library, id, _dir) = seeded(1);
    let (mut app, _quits) = counting_quits(library, &id);
    type_lyrics(&mut app, "First line");
    lyrics(&mut app, lyrics_panel::Message::ApplyEditedLyrics);
    lyrics(
        &mut app,
        lyrics_panel::Message::SetLyricsMode(lyrics_panel::LyricsMode::Edit),
    );
    lyrics(
        &mut app,
        lyrics_panel::Message::EditorAction(Action::SelectAll),
    );
    lyrics(
        &mut app,
        lyrics_panel::Message::EditorAction(Action::Edit(Edit::Delete)),
    );
    lyrics(&mut app, lyrics_panel::Message::ApplyEditedLyrics);
    assert!(shows(&app, "Delete the lyrics?"));
    cmd_q(&mut app);
    assert!(shows(&app, LYRICS_BODY));
    answer(&mut app, confirm_dialog::Message::Cancel);
    assert_eq!(app.dialogs(), 1);
    assert!(shows(&app, "Delete the lyrics?"));
}

/// Waits (up to ten seconds) for the self-update to hold for the text, and
/// has the app hear it, as its subscription does.
fn until_the_update_waits(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let update = app.services().self_update.clone();
    while !update.waits_for_edits() {
        assert!(std::time::Instant::now() < deadline, "{:?}", update.phase());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let task = app.update(app::Message::UpdaterChanged);
    settle(app, task);
}

// "Update now" relaunches the app when it is ready, over whatever was typed
// meanwhile. It asks before it installs, while keeping the text can still
// call it off; discarded, it installs and quits, asking nothing more.
#[test]
fn an_update_ready_to_relaunch_asks_about_unsaved_lyrics_first() {
    let (library, id, _dir) = seeded(1);
    let (mut app, quits) = counting_quits(library, &id);
    let fake = updates_waiting_on(false, Default::default());
    app.set_self_update(fake.updater.clone());
    type_lyrics(&mut app, "First line");
    for keep in [true, false] {
        assert!(fake.updater.start(&release(Some(&image()))));
        until_the_update_waits(&mut app);
        assert_eq!(app.dialogs(), 1, "asked, by itself");
        assert!(shows(
            &app,
            "Vocara relaunches to install the update. Your edits to the lyrics have not been \
             saved yet. Discarding them cannot be undone."
        ));
        let task = app.update(app::Message::UpdaterChanged);
        settle(&mut app, task);
        assert_eq!(app.dialogs(), 1, "once");
        assert_eq!(fake.installer.installs.load(Ordering::SeqCst), 0);
        if keep {
            answer(&mut app, confirm_dialog::Message::Cancel);
            fake.settle();
            assert_eq!(fake.updater.phase(), Phase::Idle, "called off");
            assert_eq!(
                song(&app).1.lyrics.editor_text().as_deref(),
                Some("First line")
            );
            let task = app.update(app::Message::UpdaterChanged);
            settle(&mut app, task);
            assert_eq!(app.dialogs(), 0);
        } else {
            click(&mut app, "Discard");
            fake.settle();
        }
    }
    assert_eq!(fake.updater.phase(), Phase::Relaunching);
    assert!(!app.quitting(), "until it hears that it installed");
    let task = app.update(app::Message::UpdaterChanged);
    settle(&mut app, task);
    assert_eq!(app.dialogs(), 0, "not asked again");
    assert_eq!(quits.0.load(Ordering::SeqCst), 1);
}

// The update's question comes up in the middle of the window by itself, as
// the user clicks about: a click meant for what was there, a quarter of a
// second later, came down on its Discard, and the lyrics being typed were
// gone. It takes one once it has been clearly there for long enough to be
// noticed, and read.
#[test]
fn a_click_on_its_way_as_the_updates_question_comes_up_discards_nothing() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse::{Button, Event as Mouse};
    use iced::Event;
    let (library, id, _dir) = seeded(1);
    let (mut app, _quits) = counting_quits(library, &id);
    let fake = updates_waiting_on(false, Default::default());
    app.set_self_update(fake.updater.clone());
    type_lyrics(&mut app, "First line");
    assert!(fake.updater.start(&release(Some(&image()))));
    until_the_update_waits(&mut app);
    assert_eq!(app.dialogs(), 1, "asked, by itself");
    let discard = ui(&app).find("Discard").expect("its Discard").bounds();
    let click = [
        Event::Mouse(Mouse::ButtonPressed(Button::Left)),
        Event::Mouse(Mouse::ButtonReleased(Button::Left)),
    ];
    // Whether a click on Discard is taken, `after` milliseconds from when a
    // frame that drew the card clearly was first on screen (as the next
    // began), its frames a 60th of a second apart; the last click long ago.
    let t0 = std::time::Instant::now();
    let mut discards = |after: u32| {
        confirm_dialog::testing::opened_by_a_click(
            iced::Point::new(5.0, 100.0),
            t0 - std::time::Duration::from_secs(10),
        );
        let mut window = Frames::new(SIZE);
        window.point_at(discard.center());
        let frame = |k: u32| t0 + 16 * k * MS;
        let mut noticed = None;
        for k in 1..80 {
            // Frame `k` drawn at the time of frame `k - 2`.
            let _ = app.update(app::Message::Frame(frame(k.max(2) - 2)));
            let card = app.dialog_fade().expect("a dialog").card;
            if card >= confirm_dialog::SHOWN_FROM {
                noticed.get_or_insert(frame(k + 1));
            }
            let clicked = noticed.map(|noticed| noticed + after * MS);
            // It comes before the next frame begins.
            let due = clicked.filter(|clicked| *clicked < frame(k + 1));
            let events: &[Event] = if due.is_some() { &click } else { &[] };
            let (messages, _) = handled_at(due.unwrap_or(frame(k)), || {
                window.pass(app.view(), events, frame(k))
            });
            if due.is_some() {
                return !messages.is_empty();
            }
        }
        unreachable!()
    };
    for after in [0, 50, 100, 150, 200, 250, 299] {
        assert!(!discards(after), "{after} ms after it was clearly there");
    }
    // Two frames on, as any press waits for those from before a frame.
    assert!(discards(340), "once it was read");
    fake.updater.cancel();
    fake.settle();
}

// Typed in the moment between the install and the quit it asks for: the
// quit asks, and the text kept, the update is called off with it.
#[test]
fn text_kept_as_the_update_relaunches_calls_it_off() {
    let (library, id, _dir) = seeded(1);
    let (mut app, quits) = counting_quits(library, &id);
    let fake = updates_waiting_on(false, Default::default());
    app.set_self_update(fake.updater.clone());
    assert!(fake.updater.start(&release(Some(&image()))));
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Relaunching);
    type_lyrics(&mut app, "First line");
    let task = app.update(app::Message::UpdaterChanged);
    settle(&mut app, task);
    assert!(shows(&app, LYRICS_BODY));
    answer(&mut app, confirm_dialog::Message::Cancel);
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Idle);
    assert_eq!(fake.installer.called_off.load(Ordering::SeqCst), 1);
    let task = app.update(app::Message::UpdaterChanged);
    settle(&mut app, task);
    assert_eq!((app.dialogs(), quits.0.load(Ordering::SeqCst)), (0, 0));
}

// A quit asked over the update's question is what the answer is about: the
// app goes, the update with it.
#[test]
fn a_quit_while_the_update_asks_quits_once_discarded() {
    let (library, id, _dir) = seeded(1);
    let (mut app, quits) = counting_quits(library, &id);
    let fake = updates_waiting_on(false, Default::default());
    app.set_self_update(fake.updater.clone());
    type_lyrics(&mut app, "First line");
    assert!(fake.updater.start(&release(Some(&image()))));
    until_the_update_waits(&mut app);
    cmd_q(&mut app);
    assert_eq!(app.dialogs(), 1, "the quit's, in the update's place");
    assert!(shows(&app, LYRICS_BODY));
    click(&mut app, "Discard");
    assert_eq!(quits.0.load(Ordering::SeqCst), 1);
    fake.updater.cancel();
    fake.settle();
}

// A lyrics file imported over text typed and not saved yet replaced it
// without asking when the song had no saved lyrics.
#[test]
fn importing_lyrics_over_typed_ones_asks_first() {
    let (library, id, dir) = seeded(1);
    let file = dir.path().join("song.txt");
    std::fs::write(&file, "imported one\nimported two").expect("lyrics");
    let mut app = boot(library, Some(&crate::router::song_practice(&id)));
    type_lyrics(&mut app, "First line");
    lyrics(
        &mut app,
        lyrics_panel::Message::ImportLyricsFromFile(file, lyrics_panel::LyricsFileVia::Dropped),
    );
    assert_eq!(app.dialogs(), 1);
    assert!(shows(&app, "Replace the current lyrics?"));
    answer(&mut app, confirm_dialog::Message::Cancel);
    assert_eq!(
        song(&app).1.lyrics.editor_text().as_deref(),
        Some("First line")
    );
}

// ------------------------------------------- what could not be saved

use super::tests::{hosted_page, MemRepo};
use vocara_services::recording_finalizer::RecordingFinalizer;

/// The quit guard over the finalizer the page holds its saves with.
struct QuitsOver(Arc<RecordingFinalizer>);

impl QuitHooks for QuitsOver {
    fn kill_separation_sidecars(&self) {}
    fn finalize_recordings(&self) {
        self.0.finalize_all();
    }
    fn cut_off(&self) -> bool {
        self.0.cut_off()
    }
    fn pending(&self) -> bool {
        self.0.has_active()
    }
}

/// "Song" with its "Take 1" over Home, the store it is saved to, in an app
/// whose quit waits for its saves as `finalizer` does.
fn song_over_home(finalizer: RecordingFinalizer) -> (App, Arc<MemRepo>) {
    song_over_home_updating(finalizer, None)
}

/// [`song_over_home`], the app's self-update `updater` when given.
fn song_over_home_updating(
    finalizer: RecordingFinalizer,
    updater: Option<&Arc<SelfUpdate>>,
) -> (App, Arc<MemRepo>) {
    let finalizer = Arc::new(finalizer);
    let hooks = Arc::new(QuitsOver(Arc::clone(&finalizer)));
    let library = Arc::new(Library::in_memory());
    let mut app = boot_hooked(library, None, Services::detached, hooks);
    if let Some(updater) = updater {
        app.set_self_update(Arc::clone(updater));
    }
    let (screen, opening, repo) = hosted_page(app.services(), &finalizer);
    let task = app.push_page(Page::Song(Box::new(screen)), move |id| {
        opening.map(move |m| app::Message::Song(id, m))
    });
    settle(&mut app, task);
    assert!(song(&app).1.view_model().practice().is_some(), "loaded");
    (app, repo)
}

/// Clicks the M of "Take 1": its save, not run yet.
fn mute(app: &mut App) -> Task<app::Message> {
    let (id, _) = song(app);
    app.update(app::Message::Song(
        id,
        Message::Row {
            track_id: "t1".into(),
            message: track_row::Message::ToggleMute,
        },
    ))
}

/// Whether `task` ends the app.
fn exits(task: Task<app::Message>) -> bool {
    use iced::futures::{FutureExt, StreamExt};
    use iced_test::runtime::Action;
    let Some(mut actions) = iced_test::runtime::task::into_stream(task) else {
        return false;
    };
    // After what it asks of the widgets first (the keyboard, back to the field
    // that had it before the question).
    std::iter::from_fn(|| actions.next().now_or_never().flatten())
        .any(|action| matches!(action, Action::Exit))
}

const NOT_SAVED: &str = "Couldn\u{2019}t save your changes.";
const LOST: &str = "Quit without saving everything?";
const STILL_SAVING: &str = "Quit before everything is saved?";

// An edit, then Back at once, and the write fails: Home showed nothing, and
// the change was gone.
#[test]
fn a_closed_songs_failed_save_is_said_on_home() {
    let (mut app, repo) = song_over_home(RecordingFinalizer::for_testing());
    repo.fail_saves(true);
    let save = mute(&mut app);
    back(&mut app);
    assert_eq!(app.routes(), [Some(Route::Home)]);
    assert_eq!(app.lingering(), 1, "its save is on its way");
    settle(&mut app, save);
    let said = "Couldn\u{2019}t save your last changes to \u{201C}Song\u{201D}.";
    assert_eq!(app.snack_bar().map(|b| b.text.as_str()), Some(said));
    assert!(shows(&app, said), "over Home");
    assert_eq!(app.lingering(), 0);
}

// "Couldn't save your changes." and no more, of each change to a library in
// a folder Vocara may not write to.
#[test]
fn a_save_that_fails_as_the_library_can_not_be_written_to_says_so() {
    let (library, id, _dir) = seeded(1);
    let db = library.persistence().db().clone();
    let mut app = boot(library, Some(&crate::router::song_practice(&id)));
    db.execute_batch("PRAGMA query_only = ON").expect("set");
    let save = mute(&mut app);
    settle(&mut app, save);
    let why = "Vocara isn\u{2019}t allowed to write to its library folder.";
    assert!(shows(&app, &format!("{NOT_SAVED} {why}")));
}

/// A practice opened by itself, its take's spectrogram shown, left for Home
/// with a save on its way: the app as the slide begins, the practice's page,
/// the save, not run yet, and when it is.
fn left_with_a_save_on_its_way(
    library: Arc<Library>,
    practice: &str,
) -> (App, PageId, Task<app::Message>, Instant) {
    let mut app = boot(library, Some(&crate::router::song_practice(practice)));
    let (page, screen) = song(&app);
    let take = screen.view_model().practice().expect("loaded").vocal_tracks[0].clone();
    let row = |message| Message::Row {
        track_id: take.id.clone(),
        message,
    };
    send(&mut app, row(track_row::Message::Select));
    let tab = bottom_dock::Message::ShowDockTab(DockTab::Spectrogram);
    send(&mut app, Message::Dock(tab));
    let mute = app::Message::Song(page, row(track_row::Message::ToggleMute));
    let save = app.update(mute);
    let at = Instant::now();
    back(&mut app);
    let _ = app.update(app::Message::Frame(at));
    assert_eq!(app.routes(), [Some(Route::Home)]);
    assert_eq!(app.lingering(), 1);
    (app, page, save, at)
}

/// A frame past the end of any page's slide.
fn slid_out(at: Instant) -> app::Message {
    app::Message::Frame(at + 100 * app::ROUTE_TRANSITION)
}

// A page kept for its save alone was gone from the window as that landed,
// a few milliseconds into its slide.
#[test]
fn a_page_slides_all_the_way_out_though_its_save_lands_meanwhile() {
    let (library, id, _dir) = seeded(1);
    let (mut app, _, save, at) = left_with_a_save_on_its_way(library, &id);
    let picture = |app: &App| Picture::of(app.view(), SIZE, at);
    let sliding = picture(&app);
    settle(&mut app, save);
    assert_eq!(app.lingering(), 0, "saved");
    assert_eq!(sliding.unlike(&picture(&app)), None);
    let _ = app.update(slid_out(at));
    assert_ne!(sliding.unlike(&picture(&app)), None, "Home alone");
}

// The images of a long song's takes are most of what its page holds.
#[test]
fn a_page_lets_go_of_its_images_once_it_has_slid_out_whatever_it_waits_for() {
    let (library, id, _dir) = seeded(1);
    let (mut app, page, _save, at) = left_with_a_save_on_its_way(library, &id);
    let shows_one = |app: &App| match app.lingering_page(page) {
        Some(Page::Song(song)) => song.voiceprint.holds_an_image(),
        other => panic!("the practice, lingering, not {other:?}"),
    };
    assert!(shows_one(&app), "it is still seen");
    let _ = app.update(slid_out(at));
    assert!(!shows_one(&app));
}

// The analyses went with the page: takes of 12 and of 60 minutes were
// analyzed from the start each time their song was opened.
#[test]
fn a_song_opened_again_has_its_analyses_until_it_is_deleted() {
    let (library, id, _dir) = seeded(1);
    let mut app = boot(library, None);
    let open = |app: &mut App| {
        let song = Route::Song { id: id.clone() };
        let task = app.update(app::Message::Navigate(Navigation::Push(song)));
        settle(app, task);
        let (_, screen) = self::song(app);
        let practice = screen.view_model().practice().expect("loaded");
        practice.vocal_tracks[0].id.clone()
    };
    let analysis = |app: &App| song(app).1.view_model().selected_spectrogram();
    let track_id = open(&mut app);
    let select = || Message::Row {
        track_id: track_id.clone(),
        message: track_row::Message::Select,
    };
    send(&mut app, select());
    let tab = || Message::Dock(bottom_dock::Message::ShowDockTab(DockTab::Spectrogram));
    send(&mut app, tab());
    let before = analysis(&app).expect("analyzed");

    back(&mut app);
    assert_eq!(open(&mut app), track_id);
    send(&mut app, select());
    let again = analysis(&app).expect("kept");
    assert!(Arc::ptr_eq(&before, &again));

    back(&mut app);
    let kept = Arc::clone(&app.services().finished_analyses);
    assert!(kept.bytes() > 0);
    click(&mut app, &char::from(Icon::Trash2).to_string());
    click(&mut app, "Delete");
    assert!(shows(&app, "No practices yet"));
    assert_eq!(kept.bytes(), 0);
}

// An analysis goes on when its song is left: not under what plays, and not
// under the exit, which waits for it.
#[test]
fn the_analyses_left_behind_are_told_what_plays_and_that_the_app_exits() {
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let (mut app, _repo) = song_over_home(RecordingFinalizer::for_testing());
    let kept = Arc::clone(&app.services().finished_analyses);
    let play = |app: &mut App| {
        let (id, _) = song(app);
        let play = Message::Transport(detail_transport_bar::Message::TogglePlay);
        let _ = app.update(app::Message::Song(id, play));
    };
    assert_eq!(kept.told_of(), (false, false));
    play(&mut app);
    assert_eq!(kept.told_of(), (true, false));
    play(&mut app);
    assert_eq!(kept.told_of(), (false, false));
    play(&mut app);
    back(&mut app);
    assert_eq!(kept.told_of(), (false, false), "it stopped with its page");

    let quit = app.update(app::Message::QuitRequested);
    settle(&mut app, quit);
    assert_eq!(kept.told_of(), (false, true));
}

// Cmd+Q with a save on its way, which fails: the app exited with the message
// on screen for no time at all.
#[test]
fn a_quit_says_what_it_could_not_save_before_the_app_exits() {
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let quit_over_a_failing_save = || {
        let (mut app, repo) = song_over_home(RecordingFinalizer::for_testing());
        repo.fail_saves(true);
        let save = mute(&mut app);
        let quit = app.update(app::Message::QuitRequested);
        pump(&mut app, Task::batch([save, quit]));
        assert!(app.quitting());
        assert_eq!(app.dialogs(), 1);
        assert!(shows(&app, LOST) && shows(&app, NOT_SAVED));
        app
    };
    // Staying, the user can make the change again.
    let mut app = quit_over_a_failing_save();
    click(&mut app, "Don\u{2019}t quit");
    assert!(!app.quitting());
    assert_eq!(app.dialogs(), 0);
    assert!(shows(&app, "Take 1"));
    // Its button quits, and so does asking again.
    for answer in [
        app::Message::Dialog(confirm_dialog::Message::Confirm),
        app::Message::QuitRequested,
        app::Message::CloseRequested(iced::window::Id::unique()),
    ] {
        let mut app = quit_over_a_failing_save();
        app.on_screen();
        assert!(exits(app.update(answer)));
    }
}

// The quit was an update's, for its relaunch: staying, the user got a Vocara
// that took no recording until it was quit, "installing an update".
#[test]
fn staying_through_an_updates_relaunch_leaves_rec_on() {
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let fake = updates_waiting_on(false, Default::default());
    let finalizer = RecordingFinalizer::for_testing();
    let (mut app, repo) = song_over_home_updating(finalizer, Some(&fake.updater));
    assert!(fake.updater.start(&release(Some(&image()))));
    fake.settle();
    repo.fail_saves(true);
    let save = mute(&mut app);
    let quit = app.update(app::Message::UpdaterChanged);
    pump(&mut app, Task::batch([save, quit]));
    assert!(app.quitting() && shows(&app, LOST));
    click(&mut app, "Don\u{2019}t quit");
    assert!(!app.quitting());
    repo.fail_saves(false);

    let (id, _) = song(&app);
    let rec = detail_transport_bar::Message::StartRecording;
    let task = app.update(app::Message::Song(id, Message::Transport(rec)));
    pump(&mut app, task);
    assert!(!shows(&app, RECORD_AFTER_THE_UPDATE));
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Idle);
    assert_eq!(fake.installer.called_off.load(Ordering::SeqCst), 1);
}

// A quit waits a few seconds for a save, then exited under it.
#[test]
fn a_quit_past_its_wait_says_so_and_goes_once_the_save_has_landed() {
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let short = std::time::Duration::from_millis(20);
    let (mut app, repo) = song_over_home(
        RecordingFinalizer::for_testing()
            .with_per_finalizer_budget(short)
            .with_total_budget(short),
    );
    let gate = repo.hold_saves();
    let save = spawn_task(mute(&mut app));
    cmd_q(&mut app);
    assert!(shows(&app, STILL_SAVING), "it says so, and waits on");
    assert!(!exits(app.update(app::Message::StillSavingTick)));
    assert_eq!(app.dialogs(), 1);
    gate.open();
    for message in save {
        let task = app.update(message);
        settle(&mut app, task);
    }
    assert!(repo.stored().vocal_tracks[0].muted);
    assert!(exits(app.update(app::Message::StillSavingTick)));
    assert_eq!(app.dialogs(), 0);
}

// With everything saved there is nothing to say.
#[test]
fn a_quit_whose_saves_land_exits_without_a_question() {
    let (mut app, repo) = song_over_home(RecordingFinalizer::for_testing());
    let save = spawn_task(mute(&mut app));
    let quit = spawn_task(app.update(app::Message::QuitRequested));
    for message in save {
        let task = app.update(message);
        settle(&mut app, task);
    }
    let mut last = Task::none();
    for message in quit {
        last = app.update(message);
    }
    assert!(exits(last));
    assert_eq!(app.dialogs(), 0);
    assert!(repo.stored().vocal_tracks[0].muted);
}

// ------------------------------------------- edits as the app quits

/// Drags the fader of "Take 1" to `level`, and does not let go of it.
fn hold_the_fader_at(app: &mut App, level: f64) {
    let (id, _) = song(app);
    let live = app.update(app::Message::Song(
        id,
        Message::Row {
            track_id: "t1".into(),
            message: track_row::Message::Volume(level),
        },
    ));
    settle(app, live);
}

/// Runs the quit guard's `task`, the saves it waits for landing meanwhile:
/// its answer, not handed to the app yet.
fn guard_answers(app: &mut App, task: Task<app::Message>) -> app::Message {
    let mut answer = None;
    for message in spawn_task(task) {
        if matches!(message, app::Message::QuitGuardDone) {
            answer = Some(message);
        } else {
            let task = app.update(message);
            settle(app, task);
        }
    }
    answer.expect("the guard runs")
}

// A fader still held as Cmd+Q was pressed was saved by its release, which
// came too late, or never.
#[test]
fn a_fader_still_held_at_a_quit_is_saved() {
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let (mut app, repo) = song_over_home(RecordingFinalizer::for_testing());
    hold_the_fader_at(&mut app, 0.25);
    assert_eq!(repo.stored().vocal_tracks[0].volume, 1.0, "not let go of");
    let quit = app.update(app::Message::QuitRequested);
    let answer = guard_answers(&mut app, quit);
    assert_eq!(repo.stored().vocal_tracks[0].volume, 0.25);
    // Dragged on while the quit waited.
    hold_the_fader_at(&mut app, 0.4);
    let again = app.update(answer);
    let answer = guard_answers(&mut app, again);
    assert_eq!(repo.stored().vocal_tracks[0].volume, 0.4);
    assert!(exits(app.update(answer)));
    assert_eq!(app.dialogs(), 0);
}

// The quit waited for the saves under way as it began, and the window takes
// edits all the while: the app exited under the save of one made meanwhile.
#[test]
fn an_edit_made_while_a_quit_waits_is_waited_for_too() {
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let (mut app, repo) = song_over_home(RecordingFinalizer::for_testing());
    let quit = app.update(app::Message::QuitRequested);
    let answer = guard_answers(&mut app, quit);
    let save = mute(&mut app);
    let again = app.update(answer);
    let answer = guard_answers(&mut app, Task::batch([save, again]));
    assert!(repo.stored().vocal_tracks[0].muted);
    assert!(exits(app.update(answer)));
    assert_eq!(app.dialogs(), 0);
}

// A recording start waiting at the microphone prompt answers each run of the
// guard at once, and stays registered: it keeps nobody in the app.
#[test]
fn a_quit_goes_though_something_is_always_pending() {
    use vocara_services::recording_finalizer::Finalizer;
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let finalizer = RecordingFinalizer::for_testing();
    finalizer.register(&Finalizer::new(|| {}), true);
    let (mut app, _repo) = song_over_home(finalizer);
    let mut task = app.update(app::Message::QuitRequested);
    for _ in 1..app::GUARD_RUNS {
        let answer = guard_answers(&mut app, task);
        task = app.update(answer);
    }
    let answer = guard_answers(&mut app, task);
    assert!(exits(app.update(answer)));
    assert_eq!(app.dialogs(), 0);
}

// Lyrics typed while the quit waited went with the app, unasked: it had
// asked about unsaved text as it began, when there was none.
#[test]
fn text_typed_while_a_quit_waits_is_asked_about() {
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let (mut app, _repo) = song_over_home(RecordingFinalizer::for_testing());
    let quit = app.update(app::Message::QuitRequested);
    let answer = guard_answers(&mut app, quit);
    type_lyrics(&mut app, "First line");
    let asked = app.update(answer);
    settle(&mut app, asked);
    assert_eq!(app.dialogs(), 1);
    assert!(shows(&app, LYRICS_BODY));
    assert!(!app.quitting(), "not before the answer");
    // Agreed to lose, it is not asked about again.
    app.on_screen();
    let quit = app.update(app::Message::Dialog(confirm_dialog::Message::Confirm));
    let answer = guard_answers(&mut app, quit);
    assert!(exits(app.update(answer)));
}

// ------------------------------------------- a backing being extracted

/// An engine whose run lasts until it is cancelled.
#[derive(Default)]
struct UntilCancelled {
    idle: FakeSourceSeparationService,
    cancelled: (Mutex<bool>, Condvar),
}

impl SourceSeparationService for UntilCancelled {
    fn is_available(&self) -> bool {
        true
    }
    fn begin(&self) -> SeparationTicket {
        self.idle.begin()
    }
    fn separate_with(
        &self,
        _ticket: SeparationTicket,
        _source: &std::path::Path,
        _on_progress: Progress<'_>,
    ) -> Result<SeparationResult, SeparationError> {
        let (cancelled, told) = &self.cancelled;
        let held = cancelled.lock().unwrap_or_else(|e| e.into_inner());
        let _held = told
            .wait_while(held, |cancelled| !*cancelled)
            .unwrap_or_else(|e| e.into_inner());
        Err(SeparationError::Cancelled)
    }
    fn cancel(&self) {
        let (cancelled, told) = &self.cancelled;
        *cancelled.lock().unwrap_or_else(|e| e.into_inner()) = true;
        told.notify_all();
    }
}

/// A song in an app that counts its quits, its backing being extracted, and
/// what that run reports; the files' folder lives as long as the test.
fn extracting() -> (
    App,
    Arc<CountedQuits>,
    std::sync::mpsc::Receiver<app::Message>,
    tempfile::TempDir,
) {
    let (library, id, dir) = seeded(1);
    let mut practice = library.song_repo.get_practice(&id).expect("seeded");
    let original = Arc::unwrap_or_clone(practice.vocal_tracks.remove(0));
    let original_id = new_id();
    practice.reference = Some(Arc::new(AudioTrack {
        id: original_id.clone(),
        kind: AudioTrackKind::Reference,
        version_id: None,
        ..original
    }));
    library.song_repo.save_practice(&practice).expect("saved");
    let hooks = Arc::new(CountedQuits::default());
    let services = |library, environment| Services {
        separation: Arc::new(UntilCancelled::default()),
        ..Services::detached(library, environment)
    };
    let start = crate::router::song_practice(&id);
    let mut app = boot_hooked(library, Some(&start), services, hooks.clone());
    send(
        &mut app,
        Message::Row {
            track_id: original_id,
            message: track_row::Message::ContextMenu,
        },
    );
    send(&mut app, Message::TrackMenu(TrackAction::Separate));
    app.on_screen();
    let run = spawn_task(app.update(app::Message::Dialog(confirm_dialog::Message::Confirm)));
    assert!(song(&app).1.view_model().is_separating());
    (app, hooks, run, dir)
}

const STOP_TITLE: &str = "Stop extracting the backing track?";
const STOP_BODY: &str = "The backing track is still being extracted from the original. If you go \
                         on, that stops and has to start over.";

// Leaving the page, or the app, stopped a run of minutes without a word.
#[test]
fn leaving_while_a_backing_is_extracted_asks_first() {
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    for quits in [false, true] {
        let (mut app, counted, run, _dir) = extracting();
        let leave = |app: &mut App| match quits {
            true => cmd_q(app),
            false => {
                let home = Navigation::PopOrGo(Route::Home);
                let task = app.update(app::Message::Navigate(home));
                settle(app, task);
            }
        };
        leave(&mut app);
        assert_eq!(app.dialogs(), 1);
        assert!(shows(&app, STOP_TITLE) && shows(&app, STOP_BODY));
        click(&mut app, "Keep extracting");
        assert_eq!(app.dialogs(), 0);
        assert!(song(&app).1.view_model().is_separating());
        assert_eq!(counted.0.load(Ordering::SeqCst), 0);

        leave(&mut app);
        click(&mut app, "Stop extracting");
        for message in run {
            let task = app.update(message);
            settle(&mut app, task);
        }
        assert_eq!(app.dialogs(), 0, "nothing more to ask");
        assert!(app.snack_bar().is_none(), "or to say");
        if quits {
            assert_eq!(counted.0.load(Ordering::SeqCst), 1);
        } else {
            assert_eq!(app.routes(), [Some(Route::Home)]);
            assert_eq!(app.lingering(), 0);
        }
    }
}

// Cancelled, there is nothing left to lose; and with text typed too, one
// question names both.
#[test]
fn the_question_names_the_text_and_the_backing() {
    let _ours = app::QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let (mut app, _quits, run, _dir) = extracting();
    let fake = updates_waiting_on(false, Default::default());
    app.set_self_update(fake.updater.clone());
    let heard = app.update(app::Message::UpdaterChanged);
    settle(&mut app, heard);
    assert!(fake.updater.start(&release(Some(&image()))));
    until_the_update_waits(&mut app);
    let relaunch = "Vocara relaunches to install the update.";
    assert!(shows(&app, STOP_TITLE), "the update waits, and asks");
    assert!(shows(&app, &format!("{relaunch} {STOP_BODY}")));
    click(&mut app, "Keep extracting");
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Idle, "called off");

    type_lyrics(&mut app, "First line");
    cmd_q(&mut app);
    assert!(shows(&app, DISCARD_TITLE));
    assert!(shows(
        &app,
        &format!(
            "Your edits to the lyrics have not been saved yet. Discarding them cannot be \
             undone. {STOP_BODY}"
        )
    ));
    click(&mut app, "Keep editing");
    send(&mut app, Message::CancelSeparation);
    cmd_q(&mut app);
    assert!(shows(&app, LYRICS_BODY), "of the text alone");
    for message in run {
        let task = app.update(message);
        settle(&mut app, task);
    }
    assert!(!song(&app).1.view_model().is_separating());
}

// ------------------------------------------------- one button at a time

// The right button pressed as a clip was dragged opened the clip's menu,
// whose barrier took the drag's release: the clip followed the pointer with
// no button held, and the next click on the page stored it wherever that had
// taken it. A take was saved at the song's start so.
#[test]
fn a_right_click_as_a_clip_is_dragged_stores_the_clip_where_it_is_let_go() {
    use crate::ui::core::widgets::one_button;
    use crate::ui::song_practice_detail::widgets::live_ui::{move_to, press, release, LiveUi};
    use iced::mouse::{Button, Event as Mouse};
    use iced::Event;

    font::install();
    let right = [
        Event::Mouse(Mouse::ButtonPressed(Button::Right)),
        Event::Mouse(Mouse::ButtonReleased(Button::Right)),
    ];
    let escape = || {
        let key = iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape);
        iced_test::simulator::press_key(key, None)
    };
    // Where the clip dragged 60 px to the right is stored: at the drag's
    // end, and after the pointer has gone back and clicked beside it.
    let stored = |meanwhile: &[Event]| {
        one_button::let_go();
        let (library, id, _dir) = seeded(1);
        let mut app = boot(library.clone(), Some(&crate::router::song_practice(&id)));
        app.on_screen();
        let mut window = LiveUi::new(SIZE);
        // The take's name in its header, then on its clip.
        let names = window.find_all(app.view(), "Take 1");
        let at = names.last().expect("the clip's name").bounds().center();
        let start = || {
            let song = library.song_repo.get_practice(&id).expect("stored");
            song.vocal_tracks[0].clips[0].start_ms
        };
        let mut hand = |event: Event| {
            for message in window.run(app.view(), [event]) {
                let task = app.update(message);
                settle(&mut app, task);
            }
        };
        hand(move_to(at.x, at.y));
        hand(press());
        hand(move_to(at.x + 30.0, at.y));
        meanwhile.iter().cloned().for_each(&mut hand);
        hand(move_to(at.x + 60.0, at.y));
        hand(release());
        let dragged = start();
        for event in [
            escape(),
            move_to(at.x + 300.0, at.y),
            move_to(at.x + 200.0, at.y),
            press(),
            release(),
        ] {
            hand(event);
        }
        (dragged, start())
    };
    let alone = stored(&[]);
    assert!(alone.0 > 0 && alone.0 == alone.1, "{alone:?}");
    assert_eq!(stored(&right), alone);
}
