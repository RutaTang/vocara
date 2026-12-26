//! The app shell: boot, the fatal-open flow, routing end to end, the quit
//! guard, and dialogs over the window. (`widget_test.dart`'s boot check,
//! `deep_link_back_test.dart`'s routing, `main.dart`'s guards.)

use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use iced::keyboard;
use vocara_services::persistence::OpenTrouble;

use super::*;
use crate::app::library::Library;
use crate::ui::core::motion::Curve;
use crate::ui::core::widgets::confirm_dialog::{ConfirmDialog, DialogState};

mod by_keyboard;
mod click_runs;
mod key_hints;
mod keyboard_back;
mod ring_stays;

fn boot(start: Option<&str>) -> App {
    let mut b = Boot::new(AppEnvironment::Dev);
    b.start = start.map(str::to_string);
    let (mut app, _open) = App::new(b);
    let _ = app.update(Message::Library(LibraryEvent::Finished(
        LibraryOpen::Opened(Arc::new(Library::stub())),
    )));
    app
}

/// Clicks `label` on the app's current view, on screen (a dialog takes no
/// press before: its fade in, then its first frames), and feeds the
/// messages back.
fn click(app: &mut App, label: &str) {
    app.on_screen();
    let messages: Vec<Message> = {
        let mut ui = iced_test::simulator(app.view());
        confirm_dialog::testing::show(&mut ui);
        ui.click(label).unwrap_or_else(|e| panic!("{label}: {e:?}"));
        ui.into_messages().collect()
    };
    for m in messages {
        let _ = app.update(m);
    }
}

/// Clicks the page's back button (the toolbar's, labelled "Back"; the
/// placeholders' Back buttons read the same).
fn back(app: &mut App) {
    let chevron = "Back";
    click(app, chevron);
}

fn shows(app: &App, label: &str) -> bool {
    let mut ui = iced_test::simulator(app.view());
    ui.find(label).is_ok()
}

#[test]
fn the_app_boots_to_the_home_screen() {
    let (app, _task) = App::new(Boot::new(AppEnvironment::Dev));
    assert!(app.routes().is_empty(), "nothing until the library is open");
    let app = boot(None);
    assert_eq!(app.routes(), vec![Some(Route::Home)]);
    // The home header title, in its toolbar with the badge.
    assert!(shows(&app, "Vocara"));
    assert!(shows(&app, "DEV"));
    assert_eq!(app.title(), "Vocara — DEV");
}

#[test]
fn navigates_home_to_settings_and_back() {
    let mut app = boot(None);
    let (home, _) = app.top().expect("running");
    // The toolbar's settings button (an icon labelled by its tooltip).
    let settings = "Settings";
    click(&mut app, settings);
    assert_eq!(app.routes(), vec![Some(Route::Home), Some(Route::Settings)]);
    assert!(shows(&app, "Settings"));
    assert!(!shows(&app, "New practice"), "Home is covered");

    back(&mut app);
    assert_eq!(app.routes(), vec![Some(Route::Home)]);
    assert!(shows(&app, "New practice"));
    // Popped, not replaced: the same Home page.
    assert_eq!(app.top().map(|(id, _)| id), Some(home));
}

#[test]
fn a_late_message_for_a_page_that_is_gone_is_dropped() {
    let mut app = boot(None);
    click(&mut app, "Techniques");
    let (gone, _) = app.top().unwrap();
    back(&mut app);
    assert_eq!(app.routes(), vec![Some(Route::Home)]);
    // A result for the library arriving after it closed changes nothing.
    let _ = app.update(Message::Techniques(gone, technique_library::Message::Back));
    assert_eq!(app.routes(), vec![Some(Route::Home)]);
}

// deep_link_back_test: a deep-linked page is the ROOT of the stack; its back
// affordance goes to its parent instead of popping into nothing.
#[test]
fn a_deep_linked_technique_goes_back_to_the_library() {
    let mut app = boot(Some("/techniques/T1000000000000000000000000"));
    assert_eq!(
        app.routes(),
        vec![Some(Route::Technique {
            id: "T1000000000000000000000000".into()
        })]
    );
    back(&mut app);
    assert_eq!(app.routes(), vec![Some(Route::Techniques)]);
}

// One app per test: the window's last press is the thread's, so a second
// app booted in the same test took its Back for the second click of a
// double click on the first app's Back, at the same spot an instant
// before, and its new page kept it.
fn a_deep_linked_page_goes_back_home(start: &str) {
    let mut app = boot(Some(start));
    back(&mut app);
    assert_eq!(app.routes(), vec![Some(Route::Home)], "{start}");
}

#[test]
fn the_deep_linked_library_goes_back_home() {
    a_deep_linked_page_goes_back_home("/techniques");
}

#[test]
fn the_deep_linked_settings_go_back_home() {
    a_deep_linked_page_goes_back_home("/settings");
}

#[test]
fn a_deep_link_to_nowhere_shows_the_error_page_with_a_way_home() {
    let mut app = boot(Some("/nope"));
    assert_eq!(app.routes(), vec![None]);
    assert!(shows(&app, "Page not found"));
    assert!(shows(&app, "GoException: no routes for location: /nope"));
    click(&mut app, "Home");
    assert_eq!(app.routes(), vec![Some(Route::Home)]);
}

#[test]
fn a_refused_or_failed_open_shows_its_fatal_window() {
    let cases = [
        (
            LibraryOpen::NewerLibrary("newer".into()),
            FatalOpenScreen::newer_library(),
        ),
        (
            LibraryOpen::LibraryInUse {
                log: "in use".into(),
                by: Some(41),
            },
            FatalOpenScreen::library_in_use(Some(41)),
        ),
        (
            LibraryOpen::Failed {
                detail: "SqliteException(11)".into(),
                log: "SqliteException(11)\n<stack>".into(),
                trouble: None,
            },
            FatalOpenScreen::open_failed("SqliteException(11)", None),
        ),
        (
            LibraryOpen::Failed {
                detail: "SqliteException(11)".into(),
                log: "SqliteException(11)\n<stack>".into(),
                trouble: Some(OpenTrouble::Damaged),
            },
            FatalOpenScreen::open_failed("SqliteException(11)", Some(OpenTrouble::Damaged)),
        ),
    ];
    for (outcome, screen) in cases {
        let (mut app, _) = App::new(Boot::new(AppEnvironment::Prod));
        let _ = app.update(Message::Library(LibraryEvent::Finished(outcome)));
        assert_eq!(app.fatal(), Some(&screen));
        assert!(app.routes().is_empty());
        assert!(shows(&app, &screen.title));
    }
}

fn refused(by: Option<u32>) -> Message {
    Message::Library(LibraryEvent::Finished(LibraryOpen::LibraryInUse {
        log: "in use".into(),
        by,
    }))
}

/// The window said "already open" until it was quit, though the other copy
/// had been: opening Vocara again only brought that window back.
#[test]
fn a_refused_copy_opens_the_library_by_itself_once_it_is_free() {
    let (mut app, _) = App::new(Boot::new(AppEnvironment::Dev));
    let _ = app.update(refused(Some(41)));
    // The copy that had it quit, but another was faster.
    let asking = app.update(refused(Some(42)));
    let in_use = FatalOpenScreen::library_in_use(Some(42));
    assert_eq!(app.fatal(), Some(&in_use));
    let asked = crate::ui::home::testing::run_task(asking);
    assert_eq!(asked.len(), 1, "{asked:?}");
    for message in asked {
        let _ = app.update(message);
    }
    assert_eq!(app.fatal(), None);
    assert_eq!(app.routes(), vec![Some(Route::Home)]);
}

#[test]
fn a_refused_copy_that_is_quitting_opens_nothing_any_more() {
    let (mut app, _) = App::new(Boot::new(AppEnvironment::Dev));
    let _ = app.update(refused(None));
    let _ = app.update(Message::QuitRequested);
    let _ = app.update(Message::Library(LibraryEvent::Finished(
        LibraryOpen::Opened(Arc::new(Library::stub())),
    )));
    assert!(app.closing && app.routes().is_empty());
    assert_eq!(
        crate::ui::home::testing::run_task(app.update(refused(None))).len(),
        0,
        "nor asks for it again"
    );
}

/// Going to the Vocara that has the library open ends this one.
#[test]
fn a_refused_copy_quits_once_it_has_shown_the_open_one() {
    let (mut app, _) = App::new(Boot::new(AppEnvironment::Dev));
    let _ = app.update(Message::Library(LibraryEvent::Finished(
        LibraryOpen::LibraryInUse {
            log: "in use".into(),
            by: Some(u32::MAX), // no process: nothing comes to the front
        },
    )));
    click(&mut app, fatal_open_screen::SHOW_OTHER);
    assert!(app.closing);
}

#[test]
fn the_waiting_window_gives_way_to_the_app_once_the_library_opens() {
    let (mut app, _) = App::new(Boot::new(AppEnvironment::Dev));
    let _ = app.update(Message::Library(LibraryEvent::Waiting));
    assert_eq!(app.fatal(), Some(&FatalOpenScreen::waiting_for_library()));
    let _ = app.update(Message::Library(LibraryEvent::Finished(
        LibraryOpen::Opened(Arc::new(Library::stub())),
    )));
    assert_eq!(app.fatal(), None);
    assert_eq!(app.routes(), vec![Some(Route::Home)]);
}

#[derive(Default)]
struct CountingHooks {
    kills: AtomicUsize,
}

impl QuitHooks for CountingHooks {
    fn kill_separation_sidecars(&self) {
        self.kills.fetch_add(1, Ordering::SeqCst);
    }
    fn finalize_recordings(&self) {}
}

#[test]
fn the_quit_guard_runs_once_however_many_close_requests_arrive() {
    let hooks = Arc::new(CountingHooks::default());
    let mut b = Boot::new(AppEnvironment::Dev);
    b.quit_hooks = hooks.clone();
    let (mut app, _) = App::new(b);
    let id = window::Id::unique();
    let _ = app.update(Message::CloseRequested(id));
    let _ = app.update(Message::CloseRequested(id));
    // The fatal window's Quit goes through the same guard.
    let _ = app.update(Message::Fatal(fatal_open_screen::Message::Quit));
    assert_eq!(hooks.kills.load(Ordering::SeqCst), 1);
    assert!(app.closing);
}

/// A guard whose work lands when the test says so.
#[derive(Default)]
struct Waiting {
    cut_off: AtomicBool,
    pending: AtomicBool,
}

impl QuitHooks for Waiting {
    fn kill_separation_sidecars(&self) {}
    fn finalize_recordings(&self) {}
    fn cut_off(&self) -> bool {
        self.cut_off.load(Ordering::SeqCst)
    }
    fn pending(&self) -> bool {
        self.pending.load(Ordering::SeqCst)
    }
}

// After "Don't quit", the next quit went on looking whether what the first had
// waited for had landed, used up its guard's runs on that within a second,
// and exited under an import with nothing said.
#[test]
fn a_quit_after_one_taken_back_waits_as_the_first_did() {
    let _ours = QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let hooks = Arc::new(Waiting::default());
    let mut b = Boot::new(AppEnvironment::Dev);
    b.quit_hooks = hooks.clone();
    let (mut app, _) = App::new(b);
    let _ = app.update(Message::Library(LibraryEvent::Finished(
        LibraryOpen::Opened(Arc::new(Library::stub())),
    )));
    let still_saving = |app: &App| match &app.state {
        State::Running(running) => (running.still_saving, running.dialogs.len()),
        _ => panic!("the app is not running"),
    };
    hooks.pending.store(true, Ordering::SeqCst);
    hooks.cut_off.store(true, Ordering::SeqCst);
    let _ = app.update(Message::QuitRequested);
    let _ = app.update(Message::QuitGuardDone);
    assert_eq!(still_saving(&app), (true, 1), "asked");
    app.on_screen();
    let _ = app.update(Message::Dialog(confirm_dialog::Message::Cancel));
    assert!(!app.closing);

    // What the first waited for has landed; something else is under way.
    hooks.cut_off.store(false, Ordering::SeqCst);
    let _ = app.update(Message::QuitRequested);
    assert_eq!(still_saving(&app), (false, 0));
    for _ in 0..=GUARD_RUNS {
        let _ = app.update(Message::StillSavingTick);
    }
    assert_eq!((app.closing, app.guard_runs), (true, 1), "its guard waits");
    hooks.cut_off.store(true, Ordering::SeqCst);
    let _ = app.update(Message::QuitGuardDone);
    assert_eq!(still_saving(&app), (true, 1), "asked again");
}

/// An installed update quits the app through the quit guard — as Cmd+Q
/// does, so the recordings are finalized before the process goes — once the
/// self-update waits for it (the helper that swaps the bundle waits for this
/// process to exit); any other change of the self-update only redraws.
#[test]
fn an_installed_update_quits_through_the_quit_guard() {
    use crate::ui::home::widgets::update_notice::testing::{image, release, updates};
    let hooks = Arc::new(CountingHooks::default());
    let mut b = Boot::new(AppEnvironment::Dev);
    b.quit_hooks = hooks.clone();
    let (mut app, _) = App::new(b);
    let _ = app.update(Message::Library(LibraryEvent::Finished(
        LibraryOpen::Opened(Arc::new(Library::stub())),
    )));
    let fake = updates(true);
    let State::Running(running) = &mut app.state else {
        panic!("running")
    };
    running.services.self_update = fake.updater.clone();

    fake.updater.start(&release(Some(&image())));
    let _ = app.update(Message::UpdaterChanged);
    assert_eq!(
        hooks.kills.load(Ordering::SeqCst),
        0,
        "downloading: no quit"
    );
    assert!(!app.closing);
    fake.let_through(4);
    fake.settle();
    assert!(fake.updater.wants_quit());
    let _ = app.update(Message::UpdaterChanged);
    assert_eq!(hooks.kills.load(Ordering::SeqCst), 1, "the quit guard ran");
    assert!(app.closing);
    // Once.
    let _ = app.update(Message::UpdaterChanged);
    assert_eq!(hooks.kills.load(Ordering::SeqCst), 1);
}

/// The app hears every change of the self-update, for as long as it runs.
#[test]
fn the_app_hears_the_self_update_change() {
    use iced::futures::StreamExt;
    let updater = Arc::new(vocara_services::self_update::SelfUpdate::unavailable("x"));
    let mut changes = Box::pin(updater_changes(&UpdaterFeed(Arc::clone(&updater))));
    updater.prepare();
    let heard = iced::futures::executor::block_on(changes.next());
    assert_eq!(heard, Some(()));
    drop(changes);
    // Nobody left to hear it: the listener went with the stream.
    updater.dismiss_failure();
    updater.startup();
}

/// Opens a confirm dialog for the page on top, as a screen's `Update::dialog`
/// does; a confirmed result navigates to Settings.
fn open_dialog(app: &mut App) {
    open_confirm(app, "Delete “Take 3”?");
}

/// Opens a confirm dialog asking `title` for the page on top.
fn open_confirm(app: &mut App, title: &str) {
    let State::Running(running) = &mut app.state else {
        panic!("running")
    };
    let page = running.router.top().0;
    let _ = apply(
        running,
        PageUpdate {
            task: Task::none(),
            navigation: None,
            failed: Vec::new(),
            dialog: Some(PendingDialog {
                page,
                dialog: ConfirmDialog::new(title).into(),
                on_result: Box::new(move |r| {
                    if r.confirmed() {
                        Message::Navigate(Navigation::Push(Route::Settings))
                    } else {
                        Message::Done
                    }
                }),
            }),
        },
    );
}

/// The app menu's Settings… (⌘,) opens Settings, as Home's gear does:
/// not under a dialog, and once.
#[test]
fn preferences_opens_settings_unless_a_dialog_is_up() {
    let mut app = boot(None);
    open_dialog(&mut app);
    let _ = app.update(Message::PreferencesRequested);
    assert_eq!(app.routes(), vec![Some(Route::Home)], "not under a dialog");
    let _ = app.update(Message::Dialog(confirm_dialog::Message::Cancel));
    assert_eq!(app.dialogs(), 0);
    let _ = app.update(Message::PreferencesRequested);
    assert_eq!(app.routes(), vec![Some(Route::Home), Some(Route::Settings)]);
    let _ = app.update(Message::PreferencesRequested);
    assert_eq!(
        app.routes(),
        vec![Some(Route::Home), Some(Route::Settings)],
        "not a second Settings"
    );
}

#[test]
fn a_dialog_covers_the_window_and_its_result_reaches_its_page() {
    let mut app = boot(None);
    open_dialog(&mut app);
    assert_eq!(app.dialogs(), 1);
    assert!(shows(&app, "Delete “Take 3”?"));

    // Escape cancels; nothing beneath sees the key.
    let messages: Vec<Message> = {
        let mut ui = iced_test::simulator(app.view());
        let _ = ui.tap_key(keyboard::Key::Named(keyboard::key::Named::Escape));
        ui.into_messages().collect()
    };
    assert!(matches!(
        messages.as_slice(),
        [Message::Dialog(confirm_dialog::Message::Cancel)]
    ));
    for m in messages {
        let _ = app.update(m);
    }
    assert_eq!(app.dialogs(), 0);
    assert_eq!(app.routes(), vec![Some(Route::Home)]);

    // Confirming hands the result to the page's continuation.
    open_dialog(&mut app);
    click(&mut app, "Delete");
    assert_eq!(app.dialogs(), 0);
    assert_eq!(app.routes(), vec![Some(Route::Home), Some(Route::Settings)]);
}

#[test]
fn a_dialog_fades_in_and_out_over_150_ms_on_frames_while_it_does() {
    use crate::ui::core::widgets::confirm_dialog::testing::{assert_comes_in, assert_goes};
    use iced::advanced::subscription::into_recipes;
    fn running(app: &App) -> &Running {
        let State::Running(running) = &app.state else {
            panic!("running")
        };
        running
    }
    let frames =
        |app: &App, at: Instant| into_recipes(motion::frames(running(app).is_animating(at))).len();
    let t = confirm_dialog::TRANSITION;
    let mut app = boot(None);
    assert_eq!(
        frames(&app, Instant::now()),
        0,
        "an idle app asks for no frames"
    );

    let before = Instant::now();
    open_dialog(&mut app);
    let after = Instant::now();
    assert_comes_in(&running(&app).dialogs[0].motion, before, after);
    assert_eq!(frames(&app, before), 1, "frames while it comes in");
    assert_eq!(frames(&app, after + t), 0, "none once it is in");

    // Say it got all the way in.
    let State::Running(r) = &mut app.state else {
        panic!("running")
    };
    r.dialogs[0].motion = DialogMotion::shown();
    let before = Instant::now();
    let _ = app.update(Message::Dialog(confirm_dialog::Message::Cancel));
    let after = Instant::now();
    assert_eq!(app.dialogs(), 0, "closed at once");
    let going = &running(&app)
        .closing
        .first()
        .expect("drawn as it goes")
        .motion;
    assert_goes(going, before, after);
    assert_eq!(frames(&app, before), 1, "frames while it goes");
    // Drawn as it goes, it is out of reach.
    assert!(!shows(&app, "Delete “Take 3”?"), "out of reach");
    let _ = app.update(Message::Frame(after + t));
    assert!(running(&app).closing.is_empty(), "dropped once gone");
    assert_eq!(frames(&app, after + t), 0, "and the frames stop");
}

fn running_mut(app: &mut App) -> &mut Running {
    let State::Running(running) = &mut app.state else {
        panic!("running")
    };
    running
}

/// The app draws a frame at the time of the frame before the last (its
/// clock is the frames it has handled, and it handles one once the next is
/// drawn), so a dialog's first two frames drew it at nothing and its third
/// barely. On a slow machine a click a second after the menu that asked for
/// it went, with nothing of the dialog yet drawn where it landed, was taken
/// by it (on Delete, it deleted). It takes a press once three frames have
/// shown it, its card at least half in, and, where they come quickly, once
/// it has shown for long enough to be taken in: however faintly, if a click
/// has just asked for it; one that came up on its own, once it is clearly
/// in, and for longer.
#[test]
fn a_dialog_takes_no_press_until_frames_have_shown_it_long_enough_to_read() {
    // On a slow machine its first two frames drew nothing of it, and the
    // third was on screen by the fourth, `READ_TIME` or longer after which
    // the fifth began; a 60th of a second apart, the third drew it barely,
    // and `READ_TIME` is 13 frames on from the fourth.
    assert_eq!(first_click_taken_after(400, true), 6);
    assert_eq!(first_click_taken_after(16, true), 18);
    // The sixth drew it more than half in, and `UNASKED_READ_TIME` is 19
    // frames on from the seventh.
    assert_eq!(first_click_taken_after(400, false), 6);
    assert_eq!(first_click_taken_after(16, false), 27);
}

/// After which of a dialog's frames, `apart` milliseconds one from the
/// next, the first click it takes is handed in: no sooner than it has shown
/// for as long as it must, whether a click has just `asked` for it or it
/// came up on its own.
fn first_click_taken_after(apart: u32, asked: bool) -> u32 {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use iced::{mouse, Event, Point};
    let mut app = boot(None);
    open_dialog(&mut app);
    // Its fade from `t0`.
    let t0 = Instant::now();
    running_mut(&mut app).dialogs[0].motion = DialogMotion::opening(t0);
    let frame = |k: u32| t0 + apart * k * MS;
    // No click opened it near where it is clicked.
    let before = Duration::from_millis(if asked { 30 } else { 10_000 });
    confirm_dialog::testing::opened_by_a_click(Point::new(5.0, 5.0), t0 - before);
    let (least, read_time) = if asked {
        (0.0, confirm_dialog::READ_TIME)
    } else {
        (
            confirm_dialog::SHOWN_FROM,
            confirm_dialog::UNASKED_READ_TIME,
        )
    };
    // Each click on the other button than the one before: none is a double
    // click's second.
    let buttons = ["Cancel", "Delete"].map(|label| {
        let mut ui = iced_test::simulator(app.view());
        ui.find(label).expect(label).bounds().center()
    });
    let mut window = Frames::new(Size::new(1024.0, 768.0));
    let click = [
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    // The frames that have shown it, and when the first from which its time
    // counts was on screen: as the next began.
    let mut shown = Vec::new();
    let mut noticed = None;
    for k in 1..=40 {
        // Frame `k` drawn at the time of frame `k - 2`.
        if k > 2 {
            let _ = app.update(Message::Frame(frame(k - 2)));
        }
        let card = {
            let running = running_mut(&mut app);
            running.dialogs[0].motion.fade(running.now).card
        };
        // A click handed in after the frame before.
        let events: &[Event] = if k > 1 { &click } else { &[] };
        window.point_at(buttons[k as usize % 2]);
        let (_, messages) = window.frame_messages(app.view(), events, frame(k));
        let answered = messages.iter().any(|m| matches!(m, Message::Dialog(_)));
        // It came after the frame before the last began.
        let read = noticed.is_some_and(|from| frame(k) - apart * 2 * MS >= from + read_time);
        assert_eq!(
            answered,
            shown.len() >= 3 && read,
            "a click after frame {}, {} of them showing it",
            k - 1,
            shown.len()
        );
        if answered {
            return k - 1;
        }
        if card >= confirm_dialog::SHOWN_FROM {
            shown.push(frame(k));
        }
        if card > 0.0 && card >= least {
            noticed.get_or_insert(frame(k + 1));
        }
    }
    panic!("no click taken");
}

/// Somebody who knows what a dialog will ask answers it as soon as they see
/// it: a click on a card's trash, then one on Cancel, elsewhere, less than
/// half a second on, was lost, and the next went astray. A third of a
/// second on, it answers, at 60 frames a second. Before it has been on
/// screen for `READ_TIME`, as nobody could have reacted to it within, it
/// does not, however slow its frames: at ten a second a click took it a
/// tenth of a second after it showed.
#[test]
fn a_dialog_takes_a_quick_answer_away_from_the_click_that_opened_it() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::{mouse, Event, Point};
    // Whether a click on Cancel answers, `after` milliseconds from the press
    // (held 60 ms) of the one that opened the dialog, away from there, where
    // each frame takes `draw` milliseconds to draw.
    let answers = |after: u32, draw: u32| {
        let mut app = boot(None);
        let t0 = Instant::now();
        let opened = t0 + 60 * MS;
        confirm_dialog::testing::pressed(Point::new(5.0, 100.0), t0);
        confirm_dialog::testing::released(opened);
        open_dialog(&mut app);
        running_mut(&mut app).dialogs[0].motion = DialogMotion::opening(opened);
        let cancel = {
            let mut ui = iced_test::simulator(app.view());
            ui.find("Cancel").expect("Cancel").bounds().center()
        };
        let mut window = Frames::new(Size::new(1024.0, 768.0));
        window.point_at(cancel);
        let click = [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ];
        let frame = |k: u32| opened + k * draw.max(16) * MS;
        let clicked = t0 + after * MS;
        for k in 1.. {
            // Frame `k` drawn at the time of frame `k - 2`.
            if k > 2 {
                let _ = app.update(Message::Frame(frame(k - 2)));
            }
            // What comes while a frame is drawn is handed in after the next.
            let since = if draw == 0 { frame(k) } else { frame(k - 1) };
            let events: &[Event] = if clicked < since + draw.max(16) * MS {
                &click
            } else {
                &[]
            };
            let at = clicked.max(frame(k) + draw * MS);
            let (messages, _) = handled_at(at, || window.pass(app.view(), events, frame(k)));
            if !events.is_empty() {
                return messages.iter().any(|m| matches!(m, Message::Dialog(_)));
            }
        }
        unreachable!()
    };
    // At 60 frames a second, and at ten. Its third frame is the first to
    // show any of it, and is on screen as the fourth begins.
    for (draw, from) in [(0, 350), (100, 660)] {
        let on_screen = 60 + 4 * draw.max(16);
        for after in (from..from + 300).step_by(5) {
            assert!(answers(after, draw), "{after} ms on, {draw} ms a frame");
        }
        for after in (60..on_screen + 200).step_by(5) {
            assert!(!answers(after, draw), "{after} ms on, {draw} ms a frame");
        }
    }
}

/// A slow frame's batch held a double click on a dialog's Delete whole:
/// both clicks went to that Delete, the dialog still there until the app
/// had its answer, and the second answered the dialog under it. The run
/// loop holds the second back until the first has been answered, and it
/// comes down on what is there then, which keeps it.
#[test]
fn a_double_click_in_one_batch_answers_one_dialog() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::{mouse, Event};
    let mut app = boot(None);
    open_confirm(&mut app, "Delete “Take 2”?");
    open_confirm(&mut app, "Delete “Take 3”?");
    app.on_screen();
    let delete = iced_test::simulator(app.view())
        .find("Delete")
        .expect("Delete")
        .bounds()
        .center();
    let mut window = Frames::new(Size::new(1024.0, 768.0));
    window.point_at(delete);
    let mut at = Instant::now();
    for shown in confirm_dialog::testing::first_frames(at) {
        window.pass(app.view(), &[], shown);
        at = shown + 16 * MS;
    }
    let click = [
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    let mut events = [click.clone(), click].concat();
    while !events.is_empty() {
        let (messages, held) = handled_at(at, || window.pass(app.view(), &events, at));
        for message in messages {
            let _ = app.update(message);
        }
        events = held;
        at += 16 * MS;
    }
    assert_eq!(running_mut(&mut app).dialogs.len(), 1);
}

/// Clicks one after another on a dialog's Delete answer that dialog and not
/// the one beneath it, whose Delete lies in the same place, however many
/// there are: the fourth of a quick run, half a second after the first,
/// deleted what the other asked about, and so did the third of a slower one,
/// 0.4 s apart. A click after a pause does.
#[test]
fn a_run_of_clicks_answers_one_dialog() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::last_press::RUN_PAUSE;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::{mouse, Event};
    // A frame each 16 ms, a click with every so many of them.
    for every in [12, 27, 40, 59] {
        let mut app = boot(None);
        open_confirm(&mut app, "Delete “Take 2”?");
        open_confirm(&mut app, "Delete “Take 3”?");
        app.on_screen();
        let delete = iced_test::simulator(app.view())
            .find("Delete")
            .expect("Delete")
            .bounds()
            .center();
        let mut window = Frames::new(Size::new(1024.0, 768.0));
        window.point_at(delete);
        let click = [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ];
        let t0 = Instant::now();
        // From when it was read, then one after a pause.
        let mut clicks: Vec<u32> = (0..8).map(|n| 24 + n * every).collect();
        let pause = (RUN_PAUSE.as_millis() / 16) as u32 + 3;
        clicks.push(clicks[7] + pause);
        let mut left = Vec::new();
        for k in 0..=clicks[8] {
            let at = t0 + k * 16 * MS;
            let clicked = clicks.contains(&k);
            let events: &[Event] = if clicked { &click } else { &[] };
            let (messages, _) = handled_at(at, || window.pass(app.view(), events, at));
            for message in messages {
                let _ = app.update(message);
            }
            if clicked {
                left.push(running_mut(&mut app).dialogs.len());
            }
        }
        assert_eq!(left, [1, 1, 1, 1, 1, 1, 1, 1, 0], "every {every} frames");
    }
}

/// Escape, then a click, in one slow frame's batch: the click went to the
/// dialog Escape had just closed, its Delete still under the pointer, and
/// that answer to the dialog beneath. It waits for the view Escape makes,
/// and comes down on what is there: the dialog beneath, off its buttons.
#[test]
fn a_click_batched_behind_escape_answers_no_dialog_beneath() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::{keyboard, mouse, Event};
    // Two lines, so its buttons lie below the other's.
    let tall = "Delete “A take with a name long enough for its title to run on to a second line”?";
    let short = "Delete “Take 3”?";
    let [beneath, delete] = [tall, short].map(|title| {
        let state = DialogState::new(ConfirmDialog::new(title));
        let mut ui = iced_test::simulator(state.view());
        let label = ui.find("Delete").expect("Delete").bounds();
        label.center()
    });
    assert!(beneath.y - delete.y > 4.0, "{beneath:?}, {delete:?}");
    let mut app = boot(None);
    open_confirm(&mut app, tall);
    open_confirm(&mut app, short);
    app.on_screen();
    let mut window = Frames::new(Size::new(1024.0, 768.0));
    // On the button's top edge, clear of the one beneath.
    let at_top = theme::height::TOOLBAR_BUTTON / 2.0 - 3.0;
    window.point_at(Point::new(delete.x, delete.y - at_top));
    let mut at = Instant::now();
    for shown in confirm_dialog::testing::first_frames(at) {
        window.pass(app.view(), &[], shown);
        at = shown + 16 * MS;
    }
    let mut events = vec![
        iced_test::simulator::press_key(keyboard::Key::Named(keyboard::key::Named::Escape), None),
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    while !events.is_empty() {
        let (messages, held) = handled_at(at, || window.pass(app.view(), &events, at));
        for message in messages {
            let _ = app.update(message);
        }
        events = held;
        at += 16 * MS;
    }
    assert_eq!(running_mut(&mut app).dialogs.len(), 1);
}

/// Opens a rename prompt for the page on top, as `open_dialog` opens its
/// confirm dialog: the task that focuses its field.
fn open_prompt(app: &mut App) -> Task<Message> {
    use crate::ui::core::widgets::confirm_dialog::StudioPrompt;
    let State::Running(running) = &mut app.state else {
        panic!("running")
    };
    let page = running.router.top().0;
    apply(
        running,
        PageUpdate {
            task: Task::none(),
            navigation: None,
            failed: Vec::new(),
            dialog: Some(PendingDialog {
                page,
                dialog: StudioPrompt::new("Rename take").initial("Take 3").into(),
                on_result: Box::new(|_| Message::Done),
            }),
        },
    )
}

/// Runs the widget operations of `task` (a prompt's focus as it opens) on
/// the app's view, as the window last drew it.
fn run_operations(
    window: &mut crate::ui::core::widgets::animated::testing::Frames,
    app: &App,
    task: Task<Message>,
) {
    use iced::futures::StreamExt;
    use iced_test::runtime::Action;
    let Some(actions) = iced_test::runtime::task::into_stream(task) else {
        return;
    };
    let operations: Vec<_> = iced::futures::executor::block_on(
        actions
            .filter_map(|action| async move {
                match action {
                    Action::Widget(operation) => Some(operation),
                    _ => None,
                }
            })
            .collect(),
    );
    for mut operation in operations {
        window.operate(app.view(), operation.as_mut());
    }
}

/// An X typed into the app's window, as it last drew it: what that
/// reported.
fn typed_x(
    window: &mut crate::ui::core::widgets::animated::testing::Frames,
    app: &App,
    at: Instant,
) -> Vec<Message> {
    let typed =
        iced_test::simulator::press_key(keyboard::Key::Character("X".into()), Some("X".into()));
    window.frame_messages(app.view(), &[typed], at).1
}

/// A dialog opened as one closed at its depth was still fading (Escape,
/// then ⌫ within 150 ms) sat a slot above that one's, and moved down a
/// slot when it went: built anew there, its settle started over, and its
/// field lost the focus it opened with, typing going nowhere.
#[test]
fn a_dialog_keeps_its_state_when_one_fading_under_it_goes() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    let mut app = boot(None);
    let mut window = Frames::new(Size::new(1024.0, 768.0));
    let t0 = Instant::now();
    open_dialog(&mut app);
    window.frame(app.view(), &[], t0);
    let _ = app.update(Message::Dialog(confirm_dialog::Message::Cancel));
    let focus = open_prompt(&mut app);
    window.frame(app.view(), &[], t0 + MS);
    run_operations(&mut window, &app, focus);
    let closing = |app: &App| match &app.state {
        State::Running(running) => running.closing.len(),
        _ => panic!("running"),
    };
    assert_eq!(closing(&app), 1, "the confirm dialog still fading");
    let _ = app.update(Message::Frame(Instant::now() + confirm_dialog::TRANSITION));
    assert_eq!(closing(&app), 0, "gone");
    window.frame(app.view(), &[], t0 + 2 * MS);
    let messages = typed_x(&mut window, &app, t0 + 3 * MS);
    assert!(
        matches!(
            messages.as_slice(),
            [Message::Dialog(confirm_dialog::Message::Input(typed))] if typed == "X"
        ),
        "{messages:?}"
    );
}

/// Nor does a dialog take the state of one that had its slot: one opened
/// in the update that closed the one there (a page answering a dialog with
/// another) starts afresh, its field unfocused until its own focus comes.
#[test]
fn a_dialog_opened_as_another_closes_starts_afresh() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    let mut app = boot(None);
    let mut window = Frames::new(Size::new(1024.0, 768.0));
    let t0 = Instant::now();
    let focus = open_prompt(&mut app);
    window.frame(app.view(), &[], t0);
    run_operations(&mut window, &app, focus);
    assert_eq!(typed_x(&mut window, &app, t0 + MS).len(), 1, "focused");
    let _ = app.update(Message::Dialog(confirm_dialog::Message::Cancel));
    let _ = open_prompt(&mut app);
    window.frame(app.view(), &[], t0 + 2 * MS);
    let messages = typed_x(&mut window, &app, t0 + 3 * MS);
    assert!(messages.is_empty(), "{messages:?}");
}

/// The answers given, in turn: which asking each answered (its name), and
/// whether it confirmed.
type Answers = Arc<std::sync::Mutex<Vec<(&'static str, bool)>>>;

/// Asks `dialog` for the page on top, as a screen's `Update::dialog` does,
/// its answer noted in `answers` under `name` (a confirmed answer navigates
/// to Settings, any other is `Done`): what the asking handed the app.
fn ask_noted(
    app: &mut App,
    dialog: impl Into<confirm_dialog::Dialog>,
    name: &'static str,
    answers: &Answers,
) -> Vec<Message> {
    use iced::futures::StreamExt;
    use iced_test::runtime::Action;
    let State::Running(running) = &mut app.state else {
        panic!("running")
    };
    let page = running.router.top().0;
    let answers = answers.clone();
    let task = apply(
        running,
        PageUpdate {
            task: Task::none(),
            navigation: None,
            failed: Vec::new(),
            dialog: Some(PendingDialog {
                page,
                dialog: dialog.into(),
                on_result: Box::new(move |r| {
                    answers.lock().unwrap().push((name, r.confirmed()));
                    if r.confirmed() {
                        Message::Navigate(Navigation::Push(Route::Settings))
                    } else {
                        Message::Done
                    }
                }),
            }),
        },
    );
    let Some(actions) = iced_test::runtime::task::into_stream(task) else {
        return Vec::new();
    };
    iced::futures::executor::block_on(
        actions
            .filter_map(|action| async move {
                match action {
                    Action::Output(message) => Some(message),
                    _ => None,
                }
            })
            .collect(),
    )
}

/// [`ask_noted`], its answer unnoted.
fn ask(app: &mut App, dialog: impl Into<confirm_dialog::Dialog>) -> Vec<Message> {
    ask_noted(app, dialog, "", &Answers::default())
}

/// A double click on a dialog's opener whose two clicks were handled in
/// one update (a slow frame) asked for it twice, and two stacked up: once
/// the one on top was answered the other still asked, its Delete deleting
/// again. It opens once, the repeat dismissed once it is answered.
#[test]
fn a_dialog_asked_again_while_it_is_up_opens_once() {
    let mut app = boot(None);
    let answers = Answers::default();
    let title = "Delete “Take 3”?";
    assert!(ask_noted(&mut app, ConfirmDialog::new(title), "asked", &answers).is_empty());
    let repeat = ask_noted(&mut app, ConfirmDialog::new(title), "again", &answers);
    assert!(repeat.is_empty(), "{repeat:?}");
    assert_eq!(app.dialogs(), 1, "opened once");
    // Another dialog from the page goes over it.
    let other = ConfirmDialog::new("Delete “Take 4”?");
    assert!(ask_noted(&mut app, other, "other", &answers).is_empty());
    assert_eq!(app.dialogs(), 2);
    let _ = app.update(Message::Dialog(confirm_dialog::Message::Cancel));
    assert_eq!(*answers.lock().unwrap(), [("other", false)]);
    // Answered, it asks nothing more: the repeat is dismissed after it.
    click(&mut app, "Delete");
    assert_eq!(app.dialogs(), 0);
    assert_eq!(app.routes(), vec![Some(Route::Home), Some(Route::Settings)]);
    assert_eq!(
        *answers.lock().unwrap(),
        [("other", false), ("asked", true), ("again", false)]
    );
}

/// The dialogs as the app's view stacks them over the page, the lowest
/// first: a confirm dialog's title, after a "~" while it fades out.
fn stacked(app: &App) -> Vec<String> {
    let State::Running(running) = &app.state else {
        panic!("running")
    };
    let title = |state: &DialogState| match state.dialog() {
        confirm_dialog::Dialog::Confirm(dialog) => dialog.title.clone(),
        _ => String::new(),
    };
    let mut stacked = Vec::new();
    for depth in 0..=running.dialogs.len() {
        stacked.extend(
            running
                .fading(depth)
                .map(|c| format!("~{}", title(&c.state))),
        );
        stacked.extend(running.dialogs.get(depth).map(|d| title(&d.state)));
    }
    stacked
}

/// A dialog that opened another, both closed within the fade (Escape,
/// then Escape): the top one's fade stopped being drawn as the one under
/// it closed, and showed again over a dialog opened during it. Each fades
/// out where it was, under any dialog opened since.
#[test]
fn every_fading_dialog_is_drawn_under_any_opened_since() {
    let mut app = boot(None);
    let cancel = |app: &mut App| app.update(Message::Dialog(confirm_dialog::Message::Cancel));
    let _ = ask(&mut app, ConfirmDialog::new("A"));
    let _ = ask(&mut app, ConfirmDialog::new("B"));
    let _ = cancel(&mut app);
    assert_eq!(stacked(&app), ["A", "~B"]);
    let _ = cancel(&mut app);
    assert_eq!(stacked(&app), ["~A", "~B"], "B over A");
    let _ = ask(&mut app, ConfirmDialog::new("D"));
    assert_eq!(stacked(&app), ["~A", "~B", "D"], "under D");
    // Opened over one fading, and closed: over it.
    let _ = cancel(&mut app);
    assert_eq!(stacked(&app), ["~A", "~B", "~D"]);
}

#[test]
fn a_question_stays_while_the_files_it_asks_about_are_shown() {
    let mut app = boot(None);
    let files = vec!["/library/assets/a.wav".into()];
    let _ = ask(&mut app, ConfirmDialog::new("Move it?").shows(files));
    let shown = app.update(Message::Dialog(confirm_dialog::Message::Secondary));
    assert_eq!((shown.units(), app.dialogs()), (1, 1));
}

#[test]
fn a_page_that_leaves_takes_its_dialog_with_it() {
    let mut app = boot(Some("/settings"));
    open_dialog(&mut app);
    let _ = app.update(Message::Navigate(Navigation::Go(Route::Home)));
    assert_eq!(app.dialogs(), 0);
}

/// What a press in the window's title-bar band that pans, then a double
/// tap there, report on the app's view: whether it dragged the window and
/// zoomed it, and what else it did. Each handed in on the events' clock
/// 100 ms after the last (`tick`): 60 ms apart on the wall clock, a busy
/// machine could put the taps past the double tap's 300 ms.
fn moves_from_the_band(app: &App) -> (bool, bool, Vec<Message>) {
    use crate::ui::core::widgets::gesture::testing::hand_in;
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    use iced::{mouse, Event, Point};
    let at = Point::new(420.0, 20.0);
    let press = || Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
    let release = || Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
    let mut ui = iced_test::simulator(app.view());
    ui.point_at(at);
    let moved = Point::new(at.x + 10.0, at.y);
    let moved = Event::Mouse(mouse::Event::CursorMoved { position: moved });
    let _ = handled_at(tick(), || hand_in(&mut ui, [press(), moved, release()]));
    ui.point_at(at);
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let _ = handled_at(tick(), || ui.simulate([press(), release()]));
    let mut dragged = false;
    let mut zoomed = false;
    let mut rest = Vec::new();
    for m in ui.into_messages() {
        match m {
            Message::DragWindow => dragged = true,
            Message::ToggleMaximize => zoomed = true,
            m => rest.push(m),
        }
    }
    (dragged, zoomed, rest)
}

// The content view no longer moves the window by itself (272bd6f), and
// only the pages' toolbars moved it: the waiting and fatal windows could
// not be moved at all, nor the window under a dialog.
#[test]
fn the_window_moves_and_zooms_from_its_top_band_on_every_screen() {
    let (dragged, zoomed, _) = moves_from_the_band(&boot(None));
    assert!(dragged && zoomed, "the home page's toolbar");

    let (mut app, _) = App::new(Boot::new(AppEnvironment::Dev));
    let _ = app.update(Message::Library(LibraryEvent::Waiting));
    let (dragged, zoomed, _) = moves_from_the_band(&app);
    assert!(dragged && zoomed, "the waiting window");

    let (mut app, _) = App::new(Boot::new(AppEnvironment::Prod));
    let _ = app.update(Message::Library(LibraryEvent::Finished(
        LibraryOpen::LibraryInUse {
            log: "in use".into(),
            by: None,
        },
    )));
    let (dragged, zoomed, _) = moves_from_the_band(&app);
    assert!(dragged && zoomed, "the fatal window");

    let mut app = boot(None);
    open_dialog(&mut app);
    let (dragged, zoomed, rest) = moves_from_the_band(&app);
    assert!(dragged && zoomed, "under a dialog");
    assert!(
        !rest.iter().any(|m| matches!(m, Message::Dialog(_))),
        "the band's taps dismiss nothing: {rest:?}"
    );
}

#[test]
fn a_quit_from_the_menu_or_the_dock_runs_the_same_guard_once() {
    let hooks = Arc::new(CountingHooks::default());
    let mut b = Boot::new(AppEnvironment::Dev);
    b.quit_hooks = hooks.clone();
    let (mut app, _) = App::new(b);
    let _ = app.update(Message::Library(LibraryEvent::Finished(
        LibraryOpen::Opened(Arc::new(Library::stub())),
    )));
    let _ = app.update(Message::QuitRequested);
    // The red close button meanwhile, and a second Cmd+Q.
    let _ = app.update(Message::CloseRequested(window::Id::unique()));
    let _ = app.update(Message::QuitRequested);
    assert_eq!(hooks.kills.load(Ordering::SeqCst), 1);
    assert!(app.closing);
}

#[test]
fn a_quit_writes_the_dock_layout_and_the_notes_clips_still_waiting_to_be() {
    // Each is written a moment after it changes, from a thread the exit
    // does not wait for: a dock closed just before Cmd+Q opened again on
    // the next launch.
    use crate::ui::song_practice_detail::view_model::dock_layout::{DockLayout, DockLayoutStore};
    use crate::ui::song_practice_detail::view_model::kept_docs::testing::MemoryStorage;
    use crate::ui::song_practice_detail::view_model::note_owners::NoteOwnerStore;
    let mut app = boot(None);
    let disk = Arc::new(MemoryStorage::default());
    let State::Running(running) = &mut app.state else {
        panic!("running")
    };
    running.services.dock_layout = Arc::new(DockLayoutStore::new(disk.clone()));
    running.services.note_owners = Arc::new(NoteOwnerStore::new(disk.clone()));
    let layout = DockLayout {
        open: true,
        tab: crate::ui::song_practice_detail::view_model::analysis_cache::DockTab::Mixer,
        height: 420.0,
    };
    running.services.dock_layout.set(layout);
    running
        .services
        .note_owners
        .keep("p1", serde_json::Map::new());
    let done = crate::ui::home::testing::run_task(app.update(Message::QuitRequested));
    assert!(matches!(done.as_slice(), [Message::QuitGuardDone]));
    assert_eq!(
        disk.doc("settings", "dock")
            .map(|d| DockLayout::from_json(&d)),
        Some(layout)
    );
    assert_eq!(disk.doc("note_owners", "p1"), Some(serde_json::Map::new()));
}

// The app's half of `vocara_services::quit_request`: what the intercepted
// `terminate:` asks arrives as the app's quit requests.
#[test]
fn a_terminate_from_macos_reaches_the_app_as_a_quit_request() {
    use iced::futures::StreamExt;
    use vocara_services::quit_request::{QuitRequests, Verdict};

    let _ours = QUIT_REQUESTS.lock().unwrap_or_else(|e| e.into_inner());
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let mut requests = Box::pin(quit_requests());
    assert_eq!(
        QuitRequests::global().terminate(std::time::Instant::now()),
        Verdict::Asked
    );
    let asked = runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(5), requests.next()).await });
    assert_eq!(asked, Ok(Some(())));
}

/// What [`waiting_open`] waits for: another Vocara's boot to finish.
static OPEN_RELEASED: std::sync::Mutex<bool> = std::sync::Mutex::new(false);
static OPEN_RELEASE: std::sync::Condvar = std::sync::Condvar::new();

/// An open that waits on another Vocara's boot until
/// [`release_waiting_open`].
fn waiting_open(on_waiting: &mut dyn FnMut()) -> LibraryOpen {
    on_waiting();
    let mut released = OPEN_RELEASED.lock().unwrap();
    while !*released {
        released = OPEN_RELEASE.wait(released).unwrap();
    }
    LibraryOpen::LibraryInUse {
        log: "released".into(),
        by: None,
    }
}

fn release_waiting_open() {
    *OPEN_RELEASED.lock().unwrap() = true;
    OPEN_RELEASE.notify_all();
}

// The waiting window's Quit: iced exits, and its runtime is torn down while
// the open still waits on the other Vocara. The teardown must not wait for
// the open (Dart's quit ended the process at once).
#[test]
fn a_library_open_still_waiting_does_not_hold_the_exit() {
    use iced::futures::StreamExt;

    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let (waiting, mut events) = iced::futures::channel::mpsc::channel(4);
    let open = runtime.spawn(open_on_own_thread(Duration::ZERO, waiting_open, waiting));
    let first = runtime.block_on(events.next());
    assert!(matches!(first, Some(LibraryEvent::Waiting)), "{first:?}");

    let (dropped, teardown) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        drop(open);
        drop(runtime);
        let _ = dropped.send(());
    });
    // Generous for a loaded machine: a teardown that waited on the open would
    // wait until it is released below.
    let done = teardown.recv_timeout(Duration::from_secs(20));
    // Let the open finish either way, so a failure here cannot hang the run.
    release_waiting_open();
    assert!(done.is_ok(), "the runtime's teardown waited on the open");
}

// ------------------------------------------------------- page transitions

/// The page transition running: its progress at `at` (the moving page's
/// offset, the covered page's, the shadow), or `None`.
fn route_at(app: &App, at: Instant) -> Option<(f32, f32, f32)> {
    let State::Running(running) = &app.state else {
        panic!("running")
    };
    running.route.as_ref().map(|r| r.progress(at))
}

/// Whether the app asks for frames at `at`.
fn frames_running(app: &App, at: Instant) -> bool {
    use iced::advanced::subscription::into_recipes;
    let State::Running(running) = &app.state else {
        panic!("running")
    };
    !into_recipes(motion::frames(running.is_animating(at))).is_empty()
}

/// Between which offsets the moving page and the covered one are halfway in
/// time through the transition that started between `before` and `after`.
fn halfway(
    app: &App,
    before: Instant,
    after: Instant,
) -> (RangeInclusive<f32>, RangeInclusive<f32>) {
    let half = ROUTE_TRANSITION / 2;
    let one = route_at(app, before + half).expect("a transition");
    let other = route_at(app, after + half).expect("a transition");
    let between = |a: f32, b: f32| a.min(b) - 1e-3..=a.max(b) + 1e-3;
    (between(one.0, other.0), between(one.1, other.1))
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-3
}

#[test]
fn a_pushed_page_slides_in_over_500_ms_and_the_one_beneath_a_third_out() {
    let mut app = boot(None);
    let t0 = Instant::now();
    assert!(!frames_running(&app, t0), "an idle app asks for no frames");
    let _ = app.update(Message::Navigate(Navigation::Push(Route::Settings)));
    let after = Instant::now();
    assert_eq!(
        app.routes(),
        vec![Some(Route::Home), Some(Route::Settings)],
        "at once"
    );
    assert!(frames_running(&app, t0), "frames while it slides");
    // At its start: all the way right, Home where it was.
    let (primary, secondary, shadow) = route_at(&app, t0).expect("a transition");
    assert!(close(primary, 1.0) && close(secondary, 0.0) && close(shadow, 0.0));
    let along = |curve: Curve| curve.transform(0.5);
    let (primary, secondary) = halfway(&app, t0, after);
    assert!(primary.contains(&(1.0 - along(Curve::FastEaseInToSlowEaseOut))));
    assert!(secondary.contains(&(-along(Curve::LinearToEaseOut) / 3.0)));
    // At its end: in, and Home a third of the way out.
    let (primary, secondary, shadow) =
        route_at(&app, after + ROUTE_TRANSITION).expect("a transition");
    assert!(close(primary, 0.0) && close(secondary, -1.0 / 3.0) && close(shadow, 1.0));
    // A frame past its end lets it go, and the frames stop.
    let _ = app.update(Message::Frame(Instant::now() + ROUTE_TRANSITION));
    assert!(route_at(&app, t0).is_none());
    assert!(!frames_running(&app, t0));
}

#[test]
fn a_popped_page_slides_back_out_and_the_one_beneath_back_in() {
    let mut app = boot(None);
    let _ = app.update(Message::Navigate(Navigation::Push(Route::Settings)));
    let _ = app.update(Message::Frame(Instant::now() + ROUTE_TRANSITION));
    let t0 = Instant::now();
    let _ = app.update(Message::Navigate(Navigation::Pop));
    let after = Instant::now();
    assert_eq!(app.routes(), vec![Some(Route::Home)], "at once");
    assert!(
        !shows(&app, "Repair library…"),
        "the page going takes no part"
    );
    assert!(shows(&app, "New practice"), "Home is on top again");
    let (primary, secondary, _) = route_at(&app, t0).expect("a transition");
    assert!(close(primary, 0.0) && close(secondary, -1.0 / 3.0), "start");
    // Back along the flipped curve, Home on `Curves.easeInToLinear`.
    let (primary, secondary) = halfway(&app, t0, after);
    let flipped = 1.0 - Curve::FastEaseInToSlowEaseOutFlipped.transform(0.5);
    assert!(primary.contains(&flipped), "{primary:?}");
    let eased = -Curve::EaseInToLinear.transform(0.5) / 3.0;
    assert!(secondary.contains(&eased), "{secondary:?}");
    let (primary, secondary, _) = route_at(&app, after + ROUTE_TRANSITION).expect("a transition");
    assert!(close(primary, 1.0) && close(secondary, 0.0), "end");
}

#[test]
fn a_page_popped_as_it_comes_in_goes_back_from_where_it_got() {
    let mut app = boot(None);
    let t0 = Instant::now();
    let _ = app.update(Message::Navigate(Navigation::Push(Route::Settings)));
    let _ = app.update(Message::Navigate(Navigation::Pop));
    let after = Instant::now();
    let State::Running(running) = &app.state else {
        panic!("running")
    };
    let route = running.route.as_ref().expect("a transition");
    // It had barely started: it is back out within the time it took in, the
    // way back of a whole one only on a machine that let it come in whole.
    let back = route.controller.ends_at(after) - after;
    let took = after - t0 + Duration::from_millis(1);
    assert!(back <= took, "{back:?} for {took:?}");
}

// ------------------------------------------------------------ the window

/// How many window actions `task` carries (a resize).
fn window_actions(task: Task<Message>) -> usize {
    use iced::futures::StreamExt;
    use iced_test::runtime::Action;
    let Some(stream) = iced_test::runtime::task::into_stream(task) else {
        return 0;
    };
    iced::futures::executor::block_on(
        stream
            .filter(|action| std::future::ready(matches!(action, Action::Window(_))))
            .count(),
    )
}

// Restarted on a 1100 × 720 screen, the 1440 × 900 window opened centred
// at (−170, −90), its toolbar above the screen's top, with no way to reach
// it to move the window.
#[test]
fn a_window_too_big_for_its_monitor_opens_on_it_and_shrinks_to_fit() {
    let settings = window_settings();
    assert_eq!(settings.size, WINDOW_SIZE);
    let window::Position::SpecificWith(place) = settings.position else {
        panic!("placed by the monitor's size");
    };
    let small = Size::new(1100.0, 720.0);
    assert_eq!(place(WINDOW_SIZE, small), iced::Point::ORIGIN);
    // Centred where it fits, as before; held on the monitor on one side.
    assert_eq!(
        place(WINDOW_SIZE, Size::new(1920.0, 1080.0)),
        iced::Point::new(240.0, 90.0)
    );
    assert_eq!(
        place(WINDOW_SIZE, Size::new(1280.0, 1000.0)),
        iced::Point::new(0.0, 50.0)
    );

    assert_eq!(fitted_size(WINDOW_SIZE, small, MIN_WINDOW_SIZE), small);
    let roomy = Size::new(1920.0, 1080.0);
    assert_eq!(
        fitted_size(WINDOW_SIZE, roomy, MIN_WINDOW_SIZE),
        WINDOW_SIZE
    );
    assert_eq!(
        fitted_size(WINDOW_SIZE, Size::new(1280.0, 1000.0), MIN_WINDOW_SIZE),
        Size::new(1280.0, 900.0)
    );
    // Never under its least size.
    assert_eq!(
        fitted_size(WINDOW_SIZE, Size::new(800.0, 500.0), MIN_WINDOW_SIZE),
        MIN_WINDOW_SIZE
    );

    // Once open, the app asks for the monitor's size and resizes the
    // window to fit it, only when it does not.
    let mut app = boot(None);
    let id = window::Id::unique();
    assert_eq!(
        window_actions(app.update(Message::MonitorSize(id, Some(small)))),
        1
    );
    assert_eq!(
        window_actions(app.update(Message::MonitorSize(id, Some(roomy)))),
        0
    );
    assert_eq!(
        window_actions(app.update(Message::MonitorSize(id, None))),
        0
    );
}

/// The app over `library`, on the detached services, every task its boot
/// starts run (Home's list read).
fn boot_over(library: Arc<Library>) -> App {
    let mut b = Boot::new(AppEnvironment::Dev);
    b.services = Services::detached;
    let (mut app, _open) = App::new(b);
    let mut queue: std::collections::VecDeque<Message> =
        crate::ui::home::testing::run_task(app.update(Message::Library(LibraryEvent::Finished(
            LibraryOpen::Opened(library),
        ))))
        .into();
    while let Some(message) = queue.pop_front() {
        let task = app.update(message);
        queue.extend(crate::ui::home::testing::run_task(task));
    }
    app
}

// Home's list jumped back to its top while a practice it opened slid in
// over it: the page a push covered moved down a slot of the window's stack,
// and was built anew there.
#[test]
fn the_page_a_push_covers_keeps_its_scroll_as_the_new_page_slides_in() {
    use crate::ui::core::widgets::animated::testing::Frames;
    use iced::{mouse, Color, Event, Point};

    let library = Arc::new(Library::in_memory());
    for n in 0..40 {
        library
            .song_repo
            .create_practice(&format!("Practice {n}"))
            .expect("created");
    }
    let mut app = boot_over(library);
    assert!(shows(&app, "Practice 39"), "Home lists them");
    let mut window = Frames::new(Size::new(1440.0, 900.0));
    // What the window shows across Home's list.
    let shown = |window: &Frames| -> Vec<Color> {
        (2..26)
            .flat_map(|x| (3..18).map(move |y| Point::new(x as f32 * 50.0, y as f32 * 50.0)))
            .map(|at| window.pixel(at))
            .collect()
    };
    let t0 = Instant::now();
    window.frame(app.view(), &[], t0);
    let at_the_top = shown(&window);
    // Scrolled down the list, the pointer then let go of it.
    window.point_at(Point::new(700.0, 500.0));
    let wheel = Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -300.0 },
    });
    let (_, messages) = window.frame_messages(app.view(), &[wheel], t0);
    for m in messages {
        let _ = app.update(m);
    }
    window.point_at(Point::new(-100.0, -100.0));
    window.frame(app.view(), &[], t0 + Duration::from_secs(1));
    window.frame(app.view(), &[], t0 + Duration::from_secs(2));
    let scrolled = shown(&window);
    assert_ne!(scrolled, at_the_top, "scrolled");

    // A page pushed over Home, at its first frame: Home where it was. Read as
    // of before the push: a machine that stalls after it moves nothing on.
    let pushed = Instant::now();
    let _ = app.update(Message::Navigate(Navigation::Push(Route::Settings)));
    let (primary, secondary, _) = route_at(&app, pushed).expect("a transition");
    assert!(primary > 0.99 && secondary.abs() < 0.01, "not moved yet");
    window.frame(app.view(), &[], t0 + Duration::from_secs(3));
    assert_eq!(shown(&window), scrolled, "Home's list kept its scroll");
}

#[test]
fn a_go_slides_the_new_page_over_the_ones_it_replaced() {
    let mut app = boot(Some("/settings"));
    let t0 = Instant::now();
    let _ = app.update(Message::Navigate(Navigation::Go(Route::Home)));
    assert_eq!(app.routes(), vec![Some(Route::Home)]);
    let (primary, secondary, _) = route_at(&app, t0).expect("a transition");
    assert!(close(primary, 1.0) && close(secondary, 0.0));
}

// A library of many thousands of takes is checked for seconds at launch, over
// a window with nothing in it.
#[test]
fn an_open_that_takes_long_says_what_it_does() {
    use iced::futures::StreamExt;

    use std::sync::{Condvar, Mutex};

    static RELEASED: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
    fn slow_open(_: &mut dyn FnMut()) -> LibraryOpen {
        let released = RELEASED.0.lock().unwrap();
        drop(RELEASED.1.wait_while(released, |released| !*released));
        super::library::open_library_stub(&mut || {})
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .expect("runtime");
    let _on_it = runtime.enter();
    let mut events = Box::pin(library_events(Duration::ZERO, slow_open));
    // Its clock goes on by itself while nothing but the open is waited for.
    let limit = tokio::time::timeout(SLOW_OPEN * 2, events.next());
    let slow = runtime.block_on(limit).expect("within it");
    let slow = slow.expect("an event");
    assert!(matches!(slow, LibraryEvent::Slow), "{slow:?}");
    let (mut app, _) = App::new(Boot::new(AppEnvironment::Dev));
    let _ = app.update(Message::Library(slow));
    assert_eq!(app.fatal(), Some(&FatalOpenScreen::opening_library()));

    *RELEASED.0.lock().unwrap() = true;
    RELEASED.1.notify_all();
    let opened = runtime.block_on(events.next()).expect("an event");
    assert!(matches!(
        opened,
        LibraryEvent::Finished(LibraryOpen::Opened(_))
    ));
    let _ = app.update(Message::Library(opened));
    assert!(app.fatal().is_none() && app.top().is_some());

    // Another Vocara's boot is what it waits for, whichever is known first.
    for events in [
        [LibraryEvent::Slow, LibraryEvent::Waiting],
        [LibraryEvent::Waiting, LibraryEvent::Slow],
    ] {
        let (mut app, _) = App::new(Boot::new(AppEnvironment::Dev));
        for event in events {
            let _ = app.update(Message::Library(event));
        }
        assert_eq!(app.fatal(), Some(&FatalOpenScreen::waiting_for_library()));
    }
}

#[test]
fn a_library_open_that_panics_fails_the_boot() {
    fn panicking_open(_: &mut dyn FnMut()) -> LibraryOpen {
        panic!("the disk is on fire")
    }
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let (waiting, _events) = iced::futures::channel::mpsc::channel(4);
    let outcome = runtime.block_on(open_on_own_thread(Duration::ZERO, panicking_open, waiting));
    assert!(
        matches!(&outcome, LibraryOpen::Failed { detail, .. } if detail == "the disk is on fire"),
        "{outcome:?}"
    );
}

/// The exit watchdog is armed in the app `main` runs, never in the tests'
/// boot (a test that drives the quit would be cut short).
#[test]
fn only_the_real_boot_arms_the_exit_watchdog() {
    assert_eq!(Boot::new(AppEnvironment::Dev).exit_watchdog, None);
    let real = Boot::from_env(
        super::library::open_library_stub,
        Arc::new(super::quit::NoQuitHooks),
    );
    assert_eq!(real.exit_watchdog, Some(super::EXIT_WATCHDOG));
}
