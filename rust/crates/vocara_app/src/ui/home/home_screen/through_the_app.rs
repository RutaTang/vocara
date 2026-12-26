//! Home through the whole app — the router, the page stack and the dialog
//! stack: the integration journeys (`home_settings_journey_test.dart`,
//! `ui_journey_test.dart`) and `home_reopen_test.dart`. The practice page's
//! way back is its transport bar's chevron. And Home's toast, which stays up
//! over the page Home opens (Dart's `ScaffoldMessenger` sat above the
//! pages).

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Instant;

use vocara_model::config::environment::AppEnvironment;
use vocara_services::update_check_service::UpdateCheckService;

use super::*;
use crate::app::library::{Library, LibraryOpen};
use crate::app::{self, App, Boot, LibraryEvent, Page};
use crate::router::PageId;
use crate::services::ServicesFactory;
use crate::ui::core::widgets::confirm_dialog;
use crate::ui::home::testing::{run_task, FakePractices};

fn boot(library: Arc<Library>, services: ServicesFactory) -> App {
    let mut boot = Boot::new(AppEnvironment::Dev);
    boot.services = services;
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

/// What clicking `label` reports, on screen (a dialog takes no press
/// before).
fn clicked(app: &mut App, label: &str) -> Vec<app::Message> {
    // On screen: a dialog takes no press before, its fade in and its first
    // frames drawn.
    app.on_screen();
    let mut ui = iced_test::simulator(app.view());
    confirm_dialog::testing::show(&mut ui);
    ui.click(label).unwrap_or_else(|e| panic!("{label}: {e:?}"));
    ui.into_messages().collect()
}

fn click(app: &mut App, label: &str) {
    for message in clicked(app, label) {
        let task = app.update(message);
        settle(app, task);
    }
}

/// The page's back button: a toolbar's, labelled "Back", or the practice
/// page's chevron (its transport bar's).
fn back(app: &mut App) {
    let label = if shows(app, "Back") {
        "Back".to_string()
    } else {
        char::from(Icon::ChevronLeft).to_string()
    };
    click(app, &label);
}

fn shows(app: &App, label: &str) -> bool {
    let mut ui = iced_test::simulator(app.view());
    ui.find(label).is_ok()
}

fn home(app: &App) -> (PageId, &HomeScreen) {
    match app.top() {
        Some((id, Page::Home(home))) => (id, &**home),
        other => panic!("Home on top, not {other:?}"),
    }
}

/// Fires Home's running timer that `pick` selects.
fn fire(app: &mut App, pick: fn(&Timer) -> bool) {
    let (id, timer) = {
        let (id, home) = home(app);
        let timer = home.timers().into_iter().find(pick).expect("a timer");
        (id, timer)
    };
    let task = app.update(app::Message::Home(id, timer.message()));
    settle(app, task);
}

fn opening(timer: &Timer) -> bool {
    matches!(timer, Timer::Opening(_))
}

fn song_route(app: &App) -> String {
    match app.routes().last() {
        Some(Some(Route::Song { id })) => id.clone(),
        other => panic!("a practice on top, not {other:?}"),
    }
}

// home_reopen_test, and the journey's "seeded practices render as cards;
// tapping one opens detail then the back chevron returns Home".
#[test]
fn a_card_opens_its_practice_and_back_returns_home_ready_for_the_next() {
    let library = Arc::new(Library::in_memory());
    let repo = library.song_repo.clone();
    let first = repo.create_practice("First").expect("create");
    let second = repo.create_practice("Second").expect("create");
    let mut app = boot(library, Services::detached);
    assert!(shows(&app, "First") && shows(&app, "Second"));

    click(&mut app, "First");
    // The opening dialog holds for ~1.5 s before the push.
    assert!(shows(&app, "Loading practice"));
    assert_eq!(app.routes(), [Some(Route::Home)]);
    fire(&mut app, opening);
    assert_eq!(song_route(&app), first.id);
    assert!(!shows(&app, "Second"), "Home is covered");

    // Renamed while the practice is open; the way back reloads the list.
    let mut renamed = second.clone();
    renamed.title = "Second, renamed".into();
    repo.save_practice(&renamed).expect("save");
    back(&mut app);
    assert_eq!(app.routes(), [Some(Route::Home)]);
    assert!(shows(&app, "Second, renamed"));

    // The same or another practice opens again.
    click(&mut app, "Second, renamed");
    fire(&mut app, opening);
    assert_eq!(song_route(&app), second.id);
    back(&mut app);
    click(&mut app, "First");
    fire(&mut app, opening);
    assert_eq!(song_route(&app), first.id);
}

// ui_journey_test: New practice → the prompt → Create → the new practice's
// page → back to its card on Home.
#[test]
fn a_new_practice_opens_and_its_card_waits_at_home() {
    let library = Arc::new(Library::in_memory());
    let mut app = boot(library.clone(), Services::detached);
    assert!(shows(&app, "No practices yet"));

    click(&mut app, "New practice");
    assert_eq!(app.dialogs(), 1, "the prompt covers the window");
    // Titled as the button on Home beneath it, so told by its field's label.
    assert!(shows(&app, "Title"));
    assert!(shows(&app, "Create"));
    let task = app.update(app::Message::Dialog(confirm_dialog::Message::Input(
        "Bohemian Rhapsody".into(),
    )));
    settle(&mut app, task);
    click(&mut app, "Create");
    assert_eq!(app.dialogs(), 0);
    assert!(shows(&app, "Loading practice"));
    fire(&mut app, opening);
    let id = song_route(&app);
    let created = library.song_repo.get_practice(&id).expect("created");
    assert_eq!(created.title, "Bohemian Rhapsody");

    back(&mut app);
    assert_eq!(app.routes(), [Some(Route::Home)]);
    assert!(shows(&app, "Bohemian Rhapsody"));
    assert!(!shows(&app, "No practices yet"));
}

// The journey's "hovering a card reveals its delete affordance; confirming
// removes it and the empty state returns".
#[test]
fn delete_confirms_over_the_window_and_the_empty_state_returns() {
    let library = Arc::new(Library::in_memory());
    library
        .song_repo
        .create_practice("Doomed practice")
        .expect("create");
    let mut app = boot(library, Services::detached);
    click(&mut app, &char::from(Icon::Trash2).to_string());
    assert_eq!(app.dialogs(), 1);
    assert!(shows(&app, "Delete \u{201c}Doomed practice\u{201d}?"));
    click(&mut app, "Delete");
    assert_eq!(app.dialogs(), 0);
    assert!(!shows(&app, "Doomed practice"));
    assert!(shows(&app, "No practices yet"));
}

/// A newer release on offer (before the self-update: no image), the user
/// not yet asked whether Vocara may check by itself.
fn unanswered_release(library: Arc<Library>, environment: AppEnvironment) -> Services {
    let mut services = Services::detached(library, environment);
    services.update_check = Arc::new(UpdateCheckService::with_fetcher(
        Box::new(|_| {
            Ok(r#"{"latest": "9.9.9", "url": "https://example.com/download", "notes": "New voiceprint views."}"#.to_string())
        }),
        "1.0.0",
    ));
    services
}

/// The same, the user having agreed to automatic checks.
fn newer_release(library: Arc<Library>, environment: AppEnvironment) -> Services {
    let services = unanswered_release(library, environment);
    services.update_check.set_auto_check(true);
    services
}

// The first-launch question goes through the app's dialog stack, over the
// whole window; its yes is kept and checks at once, raising the banner.
#[test]
fn the_question_whether_to_check_comes_once_and_a_yes_checks() {
    let mut app = boot(Arc::new(Library::in_memory()), unanswered_release);
    fire(&mut app, |t| *t == Timer::UpdateCheck);
    assert_eq!(app.dialogs(), 0);
    assert!(
        !shows(&app, "Vocara 9.9.9 is available."),
        "nothing fetched"
    );
    fire(&mut app, |t| *t == Timer::Consent);
    assert_eq!(app.dialogs(), 1);
    assert!(shows(&app, CONSENT_TITLE));
    assert!(shows(&app, CONSENT_BODY));
    click(&mut app, CONSENT_YES);
    assert_eq!(app.dialogs(), 0);
    assert!(shows(&app, "Vocara 9.9.9 is available."));
    assert_eq!(
        app.services().update_check.auto_check_preference(),
        Some(true)
    );
    assert!(home(&app).1.timers().is_empty(), "asked once");
}

// Escape on the question closes it with no answer: nothing is kept (the
// next launch asks again) and nothing is fetched. Only its buttons answer.
#[test]
fn escape_on_the_question_answers_nothing() {
    let mut app = boot(Arc::new(Library::in_memory()), unanswered_release);
    fire(&mut app, |t| *t == Timer::UpdateCheck);
    fire(&mut app, |t| *t == Timer::Consent);
    let escape: Vec<app::Message> = {
        let mut ui = iced_test::simulator(app.view());
        let _ = ui.tap_key(iced::keyboard::Key::Named(
            iced::keyboard::key::Named::Escape,
        ));
        ui.into_messages().collect()
    };
    for message in escape {
        let task = app.update(message);
        settle(&mut app, task);
    }
    assert_eq!(app.dialogs(), 0);
    assert_eq!(app.services().update_check.auto_check_preference(), None);
    assert!(!shows(&app, "Vocara 9.9.9 is available."));
}

// The update dialog goes through the app's dialog stack: it covers the drag
// bar, holds the keyboard, and Open download page keeps it up.
#[test]
fn the_update_dialog_covers_the_window() {
    let mut app = boot(Arc::new(Library::in_memory()), newer_release);
    fire(&mut app, |t| *t == Timer::UpdateCheck);
    assert!(shows(&app, "Vocara 9.9.9 is available."));

    click(&mut app, "Download");
    assert_eq!(app.dialogs(), 1);
    assert!(shows(&app, "Vocara 9.9.9 is available"));
    assert!(shows(&app, "New voiceprint views."));
    click(&mut app, "Later");
    assert_eq!(app.dialogs(), 0);

    click(&mut app, "Download");
    // Its task would open the browser: not run here.
    for message in clicked(&mut app, "Open download page") {
        let _ = app.update(message);
    }
    assert_eq!(app.dialogs(), 1, "it stays open: its URL is the fallback");
    let escape: Vec<app::Message> = {
        let mut ui = iced_test::simulator(app.view());
        let _ = ui.tap_key(iced::keyboard::Key::Named(
            iced::keyboard::key::Named::Escape,
        ));
        ui.into_messages().collect()
    };
    for message in escape {
        let task = app.update(message);
        settle(&mut app, task);
    }
    assert_eq!(app.dialogs(), 0);
    assert_eq!(app.routes(), [Some(Route::Home)]);
}

/// Home's practices refuse to be created.
fn refusing_creates(library: Arc<Library>, environment: AppEnvironment) -> Services {
    let mut services = Services::detached(library, environment);
    let practices = FakePractices::with(Vec::new());
    practices.state().uncreatable = true;
    services.song_repo = practices;
    services
}

// Home's toast went through the app-wide `ScaffoldMessenger`: a page Home
// opened while it was up showed it for the rest of its time.
#[test]
fn a_toast_up_as_home_opens_a_page_stays_up_over_it_until_its_time_is_up() {
    let mut app = boot(Arc::new(Library::in_memory()), refusing_creates);
    click(&mut app, "New practice");
    let task = app.update(app::Message::Dialog(confirm_dialog::Message::Input(
        "Encore".into(),
    )));
    settle(&mut app, task);
    click(&mut app, "Create");
    let said = format!("{CREATE_FAILED} {TRY_AGAIN}");
    assert_eq!(home(&app).1.snack(), Some(&*said));

    let up_until = snack::now() + snack::TRANSITION + SNACK_DURATION;
    snack::testing::pass(Duration::from_secs(1));

    click(&mut app, "Techniques");
    assert_eq!(app.routes(), [Some(Route::Home), Some(Route::Techniques)]);
    assert!(shows(&app, &said), "over the page Home opened");
    let timer = app.snack_timer().expect("its timer runs");
    assert_eq!(timer.deadline, up_until, "for the time it had left");

    snack::testing::pass(up_until - snack::now());
    let task = app.update(app::Message::SnackBarExpired(timer.seq));
    settle(&mut app, task);
    assert!(app.snack_bar().is_none(), "its time is up");
    assert!(shows(&app, &said), "leaving");
    snack::testing::pass(snack::TRANSITION);
    let task = app.update(app::Message::SnackBarFrame(snack::now()));
    settle(&mut app, task);
    assert!(!shows(&app, &said), "gone once it has left");
    back(&mut app);
    assert_eq!(app.routes(), [Some(Route::Home)]);
    assert!(!shows(&app, &said), "Home does not show it again");
}

/// Where `label`'s button reads in the delete dialog, against the window's
/// centre (the dialog is centred in it, so this holds at any size): the
/// dialog opened on the first card's trash and closed again.
fn dialog_label_from_centre(app: &mut App, label: &str) -> iced::Rectangle {
    let size = iced::Size::new(1280.0, 800.0);
    click(app, &char::from(Icon::Trash2).to_string());
    assert_eq!(app.dialogs(), 1);
    let bounds = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view())
        .find(label)
        .expect("the dialog's button")
        .bounds();
    let task = app.update(app::Message::Dialog(confirm_dialog::Message::Cancel));
    settle(app, task);
    // Gone, not fading over the page.
    let task = app.update(app::Message::Frame(
        Instant::now() + 2 * confirm_dialog::TRANSITION,
    ));
    settle(app, task);
    assert_eq!(app.dialogs(), 0);
    iced::Rectangle {
        x: bounds.x - size.width / 2.0,
        y: bounds.y - size.height / 2.0,
        ..bounds
    }
}

/// A window, of a size a Mac's might be, in which some card's trash lies
/// under the delete dialog's `label` button, and a point on both: within 8
/// px of the trash's middle (its button is 24 px square) and within 10 px
/// of the label across (its button's padding is 12) and 12 down (it is 28
/// tall).
fn a_window_with_a_trash_under(app: &mut App, label: &str) -> (iced::Size, iced::Point) {
    use iced_test::selector::Candidate;
    let text = dialog_label_from_centre(app, label);
    let glyph = char::from(Icon::Trash2).to_string();
    for width in (1024..=1920).step_by(8).map(|w| w as f32) {
        let mut trashes = Vec::new();
        let size = iced::Size::new(width, 900.0);
        let _ = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view()).find(
            |candidate: Candidate<'_>| {
                if let Candidate::Text {
                    content,
                    visible_bounds: Some(shown),
                    ..
                } = candidate
                {
                    if content == glyph {
                        trashes.push(shown.center());
                    }
                }
                None::<()>
            },
        );
        let (left, right) = (
            width / 2.0 + text.x - 10.0,
            width / 2.0 + text.x + text.width + 10.0,
        );
        for trash in trashes {
            // The dialog's buttons at the trash's height: the window
            // twice as tall as the trash is below their middle.
            let height = (2.0 * (trash.y - text.center_y())).round();
            let (from, to) = ((trash.x - 8.0).max(left), (trash.x + 8.0).min(right));
            if to - from >= 2.0 && (640.0..=1200.0).contains(&height) {
                let at = iced::Point::new((from + to) / 2.0, trash.y);
                return (iced::Size::new(width, height), at);
            }
        }
    }
    panic!("no window lines a trash up under {label}");
}

/// The app's window at `size`, the pointer at `at`.
fn over(app: &App, size: iced::Size, at: iced::Point) -> iced_test::Simulator<'_, app::Message> {
    let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
    ui.point_at(at);
    ui
}

// A double click on a card's trash: its first click opened the delete
// dialog, and its second came down on the dialog where the trash had been.
// At some window sizes that is the dialog's Cancel, which closed the dialog
// at once, or its Delete, which deleted the practice unasked.
#[test]
fn a_double_click_on_a_cards_trash_neither_answers_nor_closes_its_delete_dialog() {
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse::{Button, Event as Mouse};
    use iced::{window, Event};
    let frame = |at: Instant| Event::Window(window::Event::RedrawRequested(at));
    let click_at = [
        Event::Mouse(Mouse::ButtonPressed(Button::Left)),
        Event::Mouse(Mouse::ButtonReleased(Button::Left)),
    ];
    // As long as the system's double click may take (0.5 s by default,
    // 0.3 to 1.5 s as set).
    let interval = confirm_dialog::settle();
    let just_before = interval - std::time::Duration::from_millis(1);
    for (label, deletes) in [("Delete", true), ("Cancel", false)] {
        let library = Arc::new(Library::in_memory());
        for n in 1..=16 {
            library
                .song_repo
                .create_practice(&format!("Practice {n}"))
                .expect("create");
        }
        let practices = || library.song_repo.list_practice_summaries().unwrap().len();
        let mut app = boot(library.clone(), Services::detached);
        let (size, at) = a_window_with_a_trash_under(&mut app, label);
        let feed = |app: &mut App, messages: Vec<app::Message>| {
            for message in messages {
                let task = app.update(message);
                settle(app, task);
            }
        };
        // The first click, on the trash.
        let t0 = Instant::now();
        let mut ui = over(&app, size, at);
        let _ = handled_at(t0, || ui.simulate(click_at.clone()));
        let messages = ui.into_messages().collect();
        feed(&mut app, messages);
        assert_eq!(app.dialogs(), 1, "{label}: the dialog is up");
        // The window draws it, and the second click comes down on it:
        // before it is on screen (handed in after its first frame), at
        // once, and as late as a double click's may, or at the frame at
        // which it settles, which it may have come before. Each in a window
        // of its own: a double click has one second.
        app.on_screen();
        let shown = confirm_dialog::testing::shown(t0);
        let [.., on_screen] = confirm_dialog::testing::first_frames(t0);
        for (frames, second) in [
            (vec![frame(t0)], t0),
            (shown.to_vec(), on_screen),
            (vec![frame(t0 + just_before)], t0 + just_before),
            (vec![frame(t0 + interval)], t0 + interval),
        ] {
            last_press::forget();
            confirm_dialog::testing::opened_by_a_click(at, t0);
            let mut ui = over(&app, size, at);
            if second > on_screen {
                let _ = ui.simulate(shown.clone());
            }
            let _ = ui.simulate(frames);
            let _ = handled_at(second, || ui.simulate(click_at.clone()));
            let messages: Vec<app::Message> = ui.into_messages().collect();
            assert!(
                messages.is_empty(),
                "{label}, {:?} after: {messages:?}",
                second - t0
            );
        }
        // Nor is any of a run of quick clicks, nothing seeming to happen:
        // the fourth deleted the practice.
        last_press::forget();
        confirm_dialog::testing::opened_by_a_click(at, t0);
        let mut ui = over(&app, size, at);
        let ms = std::time::Duration::from_millis;
        for k in 0..125u32 {
            let now = t0 + k * ms(16);
            let _ = ui.simulate([frame(now)]);
            if k % 12 == 11 {
                let _ = handled_at(now, || ui.simulate(click_at.clone()));
            }
        }
        let messages: Vec<app::Message> = ui.into_messages().collect();
        assert!(messages.is_empty(), "{label}, a run: {messages:?}");
        // At the frame after, it has settled, and a click is its answer,
        // the only one: Delete's once a slower run would be over too.
        last_press::forget();
        confirm_dialog::testing::opened_by_a_click(at, t0);
        let mut ui = over(&app, size, at);
        let _ = ui.simulate(shown);
        let settled = if deletes {
            last_press::RUN_PAUSE
        } else {
            interval
        };
        let _ = ui.simulate([frame(t0 + settled)]);
        let next = t0 + settled + std::time::Duration::from_millis(16);
        let _ = ui.simulate([frame(next)]);
        let _ = handled_at(next, || ui.simulate(click_at.clone()));
        let messages: Vec<app::Message> = ui.into_messages().collect();
        assert!(
            matches!(messages[..], [app::Message::Dialog(_)]),
            "{label}: {messages:?}"
        );
        feed(&mut app, messages);
        assert_eq!(app.dialogs(), 0, "{label}: answered");
        assert_eq!(practices(), if deletes { 15 } else { 16 }, "{label}");
    }
}

// The hand drifts between the two clicks: a double click on a card's trash
// opened the delete dialog, and closed it, its second click 10 to 18 px on
// from the first and on the barrier beside the dialog. The dialog stays up,
// asking; a click on the barrier well away from the trash closes it.
#[test]
fn a_double_click_on_a_cards_trash_that_drifts_leaves_its_delete_dialog_up() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse::{Button, Event as Mouse};
    use iced::Event;
    let click = [
        Event::Mouse(Mouse::ButtonPressed(Button::Left)),
        Event::Mouse(Mouse::ButtonReleased(Button::Left)),
    ];
    let library = Arc::new(Library::in_memory());
    library.song_repo.create_practice("Song").expect("create");
    let mut app = boot(library, Services::detached);
    let size = iced::Size::new(1280.0, 800.0);
    let trash = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view())
        .find(char::from(Icon::Trash2).to_string().as_str())
        .expect("the card's trash")
        .bounds()
        .center();
    let interval = confirm_dialog::settle();
    let feed = |app: &mut App, messages: Vec<app::Message>| {
        for message in messages {
            let task = app.update(message);
            settle(app, task);
        }
    };
    // Whether a second click `drift` from the first leaves the dialog up.
    let mut asking = |drift: iced::Vector| {
        crate::ui::core::widgets::last_press::forget();
        let mut window = Frames::new(size);
        window.point_at(trash);
        let t0 = Instant::now();
        let _ = window.frame(app.view(), &[], t0 - 100 * MS);
        let (_, messages) = handled_at(t0, || window.frame_messages(app.view(), &click, t0));
        feed(&mut app, messages);
        assert_eq!(app.dialogs(), 1, "the dialog is up");
        app.on_screen();
        let second = t0 + interval * 4 / 5;
        let _ = window.drawn(|| app.view(), t0 + 16 * MS, second - MS);
        window.point_at(trash + drift);
        let (_, messages) =
            handled_at(second, || window.frame_messages(app.view(), &click, second));
        feed(&mut app, messages);
        let up = app.dialogs() == 1;
        if up {
            let task = app.update(app::Message::Dialog(confirm_dialog::Message::Cancel));
            settle(&mut app, task);
        }
        app.on_screen();
        up
    };
    for drift in [[10.0, 0.0], [0.0, 13.0], [-13.0, 13.0]] {
        assert!(asking(drift.into()), "{drift:?} on");
    }
    assert!(!asking(iced::Vector::new(0.0, 200.0)), "well away");
}

// The double click on a card's trash under the dialog's Delete, on a slow
// machine: a slow frame held back its second press with its release and
// the hand's move after them, well on and still over Delete. Handed in
// with the pointer where it ended up, away from the first click, the press
// was no double click's, and Delete deleted the practice unasked. Each
// press is judged where it came down.
#[test]
fn a_double_clicks_second_press_batched_with_a_move_on_leaves_the_dialog_asking() {
    use crate::ui::core::widgets::animated::testing::{move_to, Frames, MS};
    use crate::ui::core::widgets::gesture::DRIFT_SLOP;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse::{Button, Event as Mouse};
    use iced::Event;
    let click = [
        Event::Mouse(Mouse::ButtonPressed(Button::Left)),
        Event::Mouse(Mouse::ButtonReleased(Button::Left)),
    ];
    let library = Arc::new(Library::in_memory());
    for n in 1..=16 {
        library
            .song_repo
            .create_practice(&format!("Practice {n}"))
            .expect("create");
    }
    let practices = || library.song_repo.list_practice_summaries().unwrap().len();
    let mut app = boot(library.clone(), Services::detached);
    let (size, at) = a_window_with_a_trash_under(&mut app, "Delete");
    let feed = |app: &mut App, messages: Vec<app::Message>| {
        for message in messages {
            let task = app.update(message);
            settle(app, task);
        }
    };
    let mut window = Frames::new(size);
    window.point_at(at);
    // The first click, on the trash.
    let t0 = Instant::now();
    let _ = window.frame(app.view(), &[], t0 - 100 * MS);
    let (_, messages) = handled_at(t0, || window.frame_messages(app.view(), &click, t0));
    feed(&mut app, messages);
    assert_eq!(app.dialogs(), 1, "the dialog is up");
    // The hand moves on toward the middle of Delete's label, further than a
    // double click drifts: still over Delete (its button reaches 12 px past
    // the label).
    app.on_screen();
    let label = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view())
        .find("Delete")
        .expect("the dialog's Delete")
        .bounds();
    let moved = DRIFT_SLOP + 2.0;
    let on = iced::Point::new(
        if at.x <= label.center_x() {
            at.x + moved
        } else {
            at.x - moved
        },
        at.y,
    );
    assert!((label.x - 12.0..label.x + label.width + 12.0).contains(&on.x));
    // The dialog on screen, and the second click with the move after it,
    // in one batch.
    for frame in confirm_dialog::testing::first_frames(t0 + 16 * MS) {
        let _ = window.frame(app.view(), &[], frame);
    }
    let second = t0 + confirm_dialog::settle() * 4 / 5;
    let _ = window.drawn(|| app.view(), t0 + 64 * MS, second - MS);
    let mut batch = click.to_vec();
    batch.push(move_to(on));
    let (_, messages) = handled_at(second, || window.frame_batch(app.view(), &batch, second));
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!((app.dialogs(), practices()), (1, 16), "still asking");
}

// A double click on the delete dialog's Delete: its first click answered
// the dialog, which closed, and its second came down on Home beneath it,
// where a card's trash lay at some window sizes, and asked to delete
// another practice. What a dialog uncovers takes no second click of the
// click that closed it: handed in before Home is drawn again, or after,
// timed from the frame before.
#[test]
fn a_double_click_on_a_dialogs_delete_leaves_what_lies_beneath_alone() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse::{Button, Event as Mouse};
    use iced::Event;
    let click_at = [
        Event::Mouse(Mouse::ButtonPressed(Button::Left)),
        Event::Mouse(Mouse::ButtonReleased(Button::Left)),
    ];
    let interval = confirm_dialog::settle();
    // What the second click, `after` the first, did; the first after
    // `frames` frames of Home since.
    let double_click = |frames: u32, after: std::time::Duration| {
        let library = Arc::new(Library::in_memory());
        for n in 1..=16 {
            library
                .song_repo
                .create_practice(&format!("Practice {n}"))
                .expect("create");
        }
        let practices = || library.song_repo.list_practice_summaries().unwrap().len();
        let mut app = boot(library.clone(), Services::detached);
        let (size, at) = a_window_with_a_trash_under(&mut app, "Delete");
        let feed = |app: &mut App, messages: Vec<app::Message>| {
            for message in messages {
                let task = app.update(message);
                settle(app, task);
            }
        };
        let mut window = Frames::new(size);
        window.point_at(at);
        // The trash's click opens the dialog.
        let t0 = Instant::now();
        let _ = window.frame(app.view(), &[], t0 - 100 * MS);
        let (_, messages) = handled_at(t0, || window.frame_messages(app.view(), &click_at, t0));
        feed(&mut app, messages);
        assert_eq!(app.dialogs(), 1, "the dialog is up");
        // After a pause, its Delete takes the first click of a double click.
        app.on_screen();
        let t1 = t0 + last_press::RUN_PAUSE + 100 * MS;
        let _ = window.drawn(|| app.view(), t0 + 16 * MS, t1 - MS);
        let (_, messages) = handled_at(t1, || window.frame_messages(app.view(), &click_at, t1));
        feed(&mut app, messages);
        assert_eq!((app.dialogs(), practices()), (0, 15), "answered");
        // Home, drawn again.
        for n in 0..frames {
            let _ = window.frame(app.view(), &[], t1 + (n + 1) * 16 * MS);
        }
        let second = t1 + after;
        let (_, messages) = handled_at(second, || {
            window.frame_messages(app.view(), &click_at, second)
        });
        messages
    };
    for (frames, after) in [(0, 100 * MS), (1, 100 * MS), (3, interval * 4 / 5)] {
        let messages = double_click(frames, after);
        assert!(
            messages.is_empty(),
            "{frames} frames, {after:?}: {messages:?}"
        );
    }
}

// A double click on Home's Techniques: its first click pushed the library,
// and its second pressed whatever of the library had come in under the
// pointer: its search field, which took the keys typed next. A page a click
// pushed takes no second click of that click (`Page::view`): handed in
// before the page is drawn, or after.
#[test]
fn a_double_click_on_homes_techniques_leaves_the_library_alone() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use crate::ui::core::widgets::slide::PAGE_TRANSITION;
    use iced::keyboard::{self, key, Key, Location, Modifiers};
    use iced::mouse::{Button, Event as Mouse};
    use iced::Event;
    use vocara_model::models::technique::Technique;
    use vocara_model::util::dart_date_time::DateTime;
    let typed = Key::Character("g".into());
    // A click, then a key typed.
    let click_and_type = [
        Event::Mouse(Mouse::ButtonPressed(Button::Left)),
        Event::Mouse(Mouse::ButtonReleased(Button::Left)),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key: typed.clone(),
            modified_key: typed,
            physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
            location: Location::Standard,
            modifiers: Modifiers::empty(),
            text: Some("g".into()),
            repeat: false,
        }),
    ];
    let size = iced::Size::new(1280.0, 800.0);
    // What the second click, `after` the first, and the key typed after it
    // did; the first after `frames` frames of the library since (or each
    // it asked for).
    let double_click = |frames: Option<u32>, after: std::time::Duration| {
        let library = Arc::new(Library::in_memory());
        let day = DateTime::local_ymd(2026, 6, 20);
        library
            .technique_repo
            .save_technique(&Technique::new(
                "01J0000000000000000000TWNG",
                "Twang",
                day,
                day,
            ))
            .expect("saved");
        let mut app = boot(library, Services::detached);
        let at = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view())
            .find("Techniques")
            .expect("Home's Techniques")
            .bounds()
            .center();
        let mut window = Frames::new(size);
        window.point_at(at);
        let t0 = Instant::now();
        let _ = window.frame(app.view(), &[], t0 - 100 * MS);
        let (_, messages) = handled_at(t0, || {
            window.frame_messages(app.view(), &click_and_type[..2], t0)
        });
        for message in messages {
            let task = app.update(message);
            settle(&mut app, task);
        }
        assert_eq!(app.routes(), [Some(Route::Home), Some(Route::Techniques)]);
        // Its first frame late, as on a slow machine: the library has slid
        // all the way in by then, under the pointer (the slide runs on the
        // wall clock from the push).
        let _ = app.update(app::Message::Frame(Instant::now() + PAGE_TRANSITION));
        let second = t0 + after;
        match frames {
            Some(frames) => {
                for n in 0..frames {
                    let _ = window.frame(app.view(), &[], t0 + (n + 1) * 16 * MS);
                }
            }
            None => {
                let _ = window.drawn(|| app.view(), t0 + 16 * MS, second - MS);
            }
        }
        let (_, messages) = handled_at(second, || {
            window.frame_messages(app.view(), &click_and_type, second)
        });
        messages
    };
    let interval = confirm_dialog::settle();
    // The library's search field lies there: a click once it has settled
    // takes the keys.
    assert!(
        !double_click(None, interval + 100 * MS).is_empty(),
        "a click there, settled"
    );
    for (frames, after) in [(0, 100 * MS), (1, 100 * MS), (3, interval * 4 / 5)] {
        let messages = double_click(Some(frames), after);
        assert!(
            messages.is_empty(),
            "{frames} frames, {after:?}: {messages:?}"
        );
    }
}

// A double click on a card's trash whose two clicks came in one update (a
// slow frame): the trash asked twice, and two delete dialogs stacked up.
// Answering the one on top left the other asking, its Delete deleting
// again and its Cancel seeming not to take.
#[test]
fn a_double_click_on_a_cards_trash_in_one_update_opens_one_dialog() {
    use iced::mouse::{Button, Event as Mouse};
    use iced::Event;
    let click = [
        Event::Mouse(Mouse::ButtonPressed(Button::Left)),
        Event::Mouse(Mouse::ButtonReleased(Button::Left)),
    ];
    let library = Arc::new(Library::in_memory());
    for n in 1..=16 {
        library
            .song_repo
            .create_practice(&format!("Practice {n}"))
            .expect("create");
    }
    let mut app = boot(library.clone(), Services::detached);
    let (size, at) = a_window_with_a_trash_under(&mut app, "Delete");
    let mut ui = over(&app, size, at);
    let _ = ui.simulate([click.clone(), click].concat());
    let messages: Vec<app::Message> = ui.into_messages().collect();
    assert_eq!(messages.len(), 2, "the trash asked twice");
    for message in messages {
        let task = app.update(message);
        settle(&mut app, task);
    }
    assert_eq!(app.dialogs(), 1, "one dialog");
    app.on_screen();
    let answer: Vec<app::Message> = {
        let mut ui = iced_test::Simulator::with_size(iced::Settings::default(), size, app.view());
        confirm_dialog::testing::show(&mut ui);
        ui.click("Delete").expect("the dialog's Delete");
        ui.into_messages().collect()
    };
    for message in answer {
        let task = app.update(message);
        settle(&mut app, task);
    }
    assert_eq!(app.dialogs(), 0, "answered");
    assert_eq!(
        library.song_repo.list_practice_summaries().unwrap().len(),
        15
    );
}
