//! The home screen, driven as the Dart widget tests drove it
//! (`home_update_check_test.dart`, `home_delete_queue_test.dart`,
//! `home_landing_refresh_test.dart`, the Home cases of
//! `home_reopen_test.dart`, `list_remote_refresh_test.dart` and the
//! integration journeys): the screen alone over the app's services, its
//! tasks run to completion and their messages fed back; its timers fired by
//! hand, as flutter_test's fake clock pumped them.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use vocara_model::config::environment::AppEnvironment;
use vocara_model::util::id::new_id;
use vocara_services::persistence::{OpenOptions, Persistence};
use vocara_services::self_update::Phase;
use vocara_services::update_check_service::{FetchError, UpdateCheckService, UpdateStatus};
use vocara_store::repositories::SongPracticeRepository;

use super::*;
use crate::app::library::Library;
use crate::router::Navigation;
use crate::ui::core::widgets::confirm_dialog::{Dialog, DialogResult};
use crate::ui::core::widgets::trouble_notice::OPEN_SETTINGS;
use crate::ui::home::testing::{remote_applied, run_task, spawn_task, summary, FakePractices};
use crate::ui::home::widgets::update_notice::testing as update_testing;
use crate::ui::technique_library::view_model::technique_detail_view_model::tests::support::write_take;
use crate::ui::DialogRequest;
use crate::util::finder::SHOW_IN_FINDER;

fn services_over(repo: Arc<dyn SongPracticeRepository>) -> Services {
    let mut services = Services::detached(Arc::new(Library::in_memory()), AppEnvironment::Dev);
    services.song_repo = repo;
    services
}

/// The screen and what it asked of the app.
struct Home {
    screen: HomeScreen,
    services: Services,
    /// Where it navigated, in order.
    navigations: Vec<Navigation>,
    /// The dialog it asked for, while open.
    dialog: Option<DialogRequest<Message>>,
    /// What it said was lost, for a quit to say.
    failed: Vec<String>,
}

impl Home {
    /// Mounts the screen and lets its first read land.
    fn mount(services: Services) -> Self {
        let (screen, first) = HomeScreen::new(&services);
        let mut home = Home {
            screen,
            services,
            navigations: Vec::new(),
            dialog: None,
            failed: Vec::new(),
        };
        home.drive(first);
        home
    }

    fn over(repo: Arc<dyn SongPracticeRepository>) -> Self {
        Self::mount(services_over(repo))
    }

    /// Runs `task` to completion, feeding back what it reports.
    fn drive(&mut self, task: Task<Message>) {
        for message in run_task(task) {
            self.send(message);
        }
    }

    /// Handles `message`; its work is run to completion.
    fn send(&mut self, message: Message) {
        let task = self.send_held(message);
        self.drive(task);
    }

    /// Handles `message`, handing back its work unrun.
    fn send_held(&mut self, message: Message) -> Task<Message> {
        let update = self.screen.update(message, &self.services);
        self.take(update)
    }

    fn take(&mut self, update: Update<Message>) -> Task<Message> {
        if let Some(navigation) = update.navigation {
            self.navigations.push(navigation);
        }
        if let Some(dialog) = update.dialog {
            assert!(self.dialog.is_none(), "one dialog at a time");
            self.dialog = Some(dialog);
        }
        self.failed.extend(update.failed);
        update.task
    }

    /// Closes the open dialog with `result`.
    fn answer(&mut self, result: DialogResult) {
        let dialog = self.dialog.take().expect("a dialog is open");
        self.send((dialog.on_result)(result));
    }

    /// Whether the prompt for a new practice is open, over `typed`.
    fn asks_for_a_title(&self, typed: Option<&str>) -> bool {
        let prompt = new_practice_dialog();
        let prompt = match typed {
            Some(typed) => prompt.initial(typed),
            None => prompt,
        };
        self.dialog
            .as_ref()
            .is_some_and(|d| d.dialog.asks_the_same_as(&Dialog::Prompt(prompt)))
    }

    /// Fires `timer`, which must be running.
    fn fire(&mut self, timer: Timer) {
        assert!(
            self.screen.timers().contains(&timer),
            "{timer:?} runs: {:?}",
            self.screen.timers()
        );
        self.send(timer.message());
    }

    /// The pushed page was popped.
    fn pop_back(&mut self) {
        let update = self.screen.returned(&self.services);
        let task = self.take(update);
        self.drive(task);
    }

    /// Clicks `label` on the screen and handles what it reports.
    fn click(&mut self, label: &str) {
        let messages: Vec<Message> = {
            let mut ui = iced_test::simulator(self.screen.view());
            ui.click(label).unwrap_or_else(|e| panic!("{label}: {e:?}"));
            ui.into_messages().collect()
        };
        for message in messages {
            self.send(message);
        }
    }

    fn shows(&self, label: &str) -> bool {
        let mut ui = iced_test::simulator(self.screen.view());
        ui.find(label).is_ok()
    }

    fn titles(&self) -> Vec<String> {
        self.screen
            .vm()
            .projects()
            .iter()
            .map(|p| p.title.clone())
            .collect()
    }

    /// The open timer running now.
    fn opening_timer(&self) -> Timer {
        self.screen
            .timers()
            .into_iter()
            .find(|t| matches!(t, Timer::Opening(_)))
            .expect("an open in flight")
    }

    fn snack_timer(&self) -> crate::ui::snack::SnackTimer {
        self.screen.snack_timer().expect("a toast up")
    }
}

/// What is said of a failure whose reason isn't known.
fn try_again(said: &str) -> String {
    format!("{said} {TRY_AGAIN}")
}

fn glyph(icon: Icon) -> String {
    char::from(icon).to_string()
}

fn song(id: &str) -> Navigation {
    Navigation::Push(Route::Song { id: id.to_string() })
}

/// The `n`-th text reading `label` (0 first), in tree order.
fn nth(
    label: &str,
    n: usize,
) -> impl FnMut(iced_test::selector::Candidate<'_>) -> Option<iced_test::selector::Target> + Send {
    use iced_test::selector::{Candidate, Target};
    let label = label.to_string();
    let mut seen = 0;
    move |candidate: Candidate<'_>| {
        let Candidate::Text { content, .. } = &candidate else {
            return None;
        };
        if *content != label {
            return None;
        }
        seen += 1;
        (seen == n + 1).then(|| Target::from(candidate))
    }
}

// ----------------------------------------------------------- the page

#[test]
fn an_empty_library_shows_the_empty_state_and_the_header() {
    let home = Home::over(FakePractices::with(Vec::new()));
    assert!(home.shows("Vocara"));
    assert!(home.shows("No practices yet"));
    assert!(home.shows("Create your first song practice to start recording and taking notes."));
    // The three header affordances are always present on Home.
    assert!(home.shows("New practice"));
    assert!(home.shows("Techniques"));
    assert!(home.shows("Settings"));
}

// The toolbar's small + was the only way to create a practice from an empty
// page; the technique library's empty page has a button of its own.
#[test]
fn an_empty_library_offers_a_new_practice_button_under_its_line() {
    let mut home = Home::over(FakePractices::with(Vec::new()));
    let (line, button) = {
        let mut ui = iced_test::simulator(home.screen.view());
        let line = ui.find("No practices yet").expect("the line").bounds();
        // (The first "New practice" is the toolbar's + tooltip.)
        let button = ui
            .find(nth(NEW_PRACTICE, 1))
            .expect("the empty page's button")
            .bounds();
        (line, button)
    };
    assert!(button.y > line.y, "{button:?} under {line:?}");
    let messages: Vec<Message> = {
        let mut ui = iced_test::simulator(home.screen.view());
        ui.click(nth(NEW_PRACTICE, 1)).expect("the button");
        ui.into_messages().collect()
    };
    assert!(
        matches!(messages[..], [Message::NewPractice]),
        "{messages:?}"
    );
    home.send(Message::NewPractice);
    let Some(DialogRequest {
        dialog: Dialog::Prompt(prompt),
        ..
    }) = &home.dialog
    else {
        panic!("the new practice prompt")
    };
    assert_eq!(prompt.title, NEW_PRACTICE);
}

#[test]
fn the_header_pushes_the_technique_library_and_settings() {
    let mut home = Home::over(FakePractices::with(Vec::new()));
    home.click("Techniques");
    home.click("Settings");
    assert_eq!(
        home.navigations,
        [
            Navigation::Push(Route::Techniques),
            Navigation::Push(Route::Settings)
        ]
    );
    // Neither push is awaited: their return leaves the list alone.
    let reads = home.screen.vm().load().result().map(|r| r.is_ok());
    home.pop_back();
    assert_eq!(home.screen.vm().load().result().map(|r| r.is_ok()), reads);
    assert!(!home.screen.vm().load().running());
}

#[test]
fn the_list_shows_a_spinner_while_it_loads_then_the_cards() {
    let repo = FakePractices::with(vec![
        summary("a", "Bohemian Rhapsody"),
        summary("b", "Hai Kuo Tian Kong"),
    ]);
    let services = services_over(repo);
    let (screen, first) = HomeScreen::new(&services);
    assert!(screen.vm().load().running());
    {
        let mut ui = iced_test::simulator(screen.view());
        assert!(ui.find("No practices yet").is_err(), "loading, not empty");
        assert!(ui.find("Couldn\u{2019}t load your practices").is_err());
    }
    let mut home = Home {
        screen,
        services,
        navigations: Vec::new(),
        dialog: None,
        failed: Vec::new(),
    };
    home.drive(first);
    assert!(home.shows("Bohemian Rhapsody"));
    assert!(home.shows("Hai Kuo Tian Kong"));
    assert!(!home.shows("No practices yet"));
}

// A failed list read must read as an error (with Retry), never collapse into
// the empty state.
#[test]
fn a_failed_read_shows_the_error_with_a_retry_never_the_empty_state() {
    let repo = FakePractices::with(vec![summary("a", "Kept")]);
    repo.state().unreadable = true;
    let mut home = Home::over(repo.clone());
    assert!(home.shows("Couldn\u{2019}t load your practices"));
    // What is known, not that the data is safe, and where the library is.
    assert!(home.shows(LIBRARY_UNREADABLE));
    assert!(
        LIBRARY_UNREADABLE.contains("Nothing was changed.") && !LIBRARY_UNREADABLE.contains("safe")
    );
    let asked: Vec<Message> = {
        let mut ui = iced_test::simulator(home.screen.view());
        ui.click(REVEAL_LIBRARY).expect("the way to the folder");
        ui.into_messages().collect()
    };
    assert!(
        matches!(asked.as_slice(), [Message::RevealLibrary]),
        "{asked:?}"
    );
    assert_eq!(home.send_held(Message::RevealLibrary).units(), 1);
    assert!(!home.shows("No practices yet"));
    repo.state().unreadable = false;
    home.click("Retry");
    assert!(home.shows("Kept"));
    assert!(!home.shows("Couldn\u{2019}t load your practices"));
}

#[test]
fn the_grid_fits_cards_at_most_280_wide() {
    // Flutter's `(width / (280 + 16)).ceil()`, at least one.
    assert_eq!(grid_columns(0.0), 1);
    assert_eq!(grid_columns(280.0), 1);
    assert_eq!(grid_columns(296.0), 1);
    assert_eq!(grid_columns(297.0), 2);
    assert_eq!(grid_columns(592.0), 2);
    assert_eq!(grid_columns(976.0), 4);
}

// ------------------------------------------------------------- rename

// A practice could not be renamed anywhere: a typo in a title was fixed
// only by deleting the practice and its recordings.
#[test]
fn a_cards_rename_retitles_the_practice_in_the_store() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let typo = repo.create_practice("Bohemian Rapsody").expect("create");
    repo.create_practice("Later").expect("create");
    let mut home = Home::over(repo.clone());
    assert_eq!(home.titles(), ["Later", "Bohemian Rapsody"]);
    home.send(Message::Rename {
        id: typo.id.clone(),
        title: typo.title.clone(),
    });
    let Some(DialogRequest {
        dialog: Dialog::Prompt(prompt),
        ..
    }) = &home.dialog
    else {
        panic!("the rename prompt")
    };
    assert_eq!(prompt.title, "Rename practice");
    assert_eq!(prompt.initial.as_deref(), Some("Bohemian Rapsody"));
    assert_eq!(prompt.confirm_label, "Rename");
    home.answer(DialogResult::Text(Some("  Bohemian Rhapsody ".into())));
    assert_eq!(
        repo.get_practice(&typo.id).expect("kept").title,
        "Bohemian Rhapsody"
    );
    assert!(home.shows("Bohemian Rhapsody"));
    assert_eq!(
        home.titles(),
        ["Later", "Bohemian Rhapsody"],
        "where it was, until Home is shown again"
    );
    // Cancelled, or blank, nothing changes.
    home.send(Message::Rename {
        id: typo.id.clone(),
        title: "Bohemian Rhapsody".into(),
    });
    home.answer(DialogResult::Text(None));
    assert_eq!(
        repo.get_practice(&typo.id).expect("kept").title,
        "Bohemian Rhapsody"
    );
}

// Renaming a practice moved its card to the front, "Most recent first" (the
// rename is its latest change), from under the pointer: a right-click
// there then opened the next practice's menu. It stays where it was, a
// list read meanwhile (a sync's) too, until Home is shown again, when it
// goes where the store lists it.
#[test]
fn a_renamed_card_stays_under_the_pointer_until_home_is_shown_again() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let typo = repo.create_practice("Bohemian Rapsody").expect("create");
    repo.create_practice("Later").expect("create");
    let mut home = Home::over(repo.clone());
    let at = |home: &Home, title: &str| {
        iced_test::simulator(home.screen.view())
            .find(title)
            .unwrap_or_else(|e| panic!("{title}: {e:?}"))
            .bounds()
    };
    let before = at(&home, "Bohemian Rapsody");
    home.send(Message::Rename {
        id: typo.id.clone(),
        title: typo.title.clone(),
    });
    home.answer(DialogResult::Text(Some("Bohemian Rhapsody".into())));
    assert_eq!(
        home.titles(),
        ["Later", "Bohemian Rhapsody"],
        "the read after the rename"
    );
    assert_eq!(
        at(&home, "Bohemian Rhapsody").position(),
        before.position(),
        "under the pointer still"
    );
    home.send(Message::RemoteApplied(remote_applied(
        &[],
        &[typo.id.as_str()],
        &[],
    )));
    assert_eq!(
        home.titles(),
        ["Later", "Bohemian Rhapsody"],
        "a sync's read"
    );
    // Shown again (a page pushed over Home popped): the most recently
    // changed first.
    home.pop_back();
    assert_eq!(home.titles(), ["Bohemian Rhapsody", "Later"]);
}

// A rename on Home did not wait for a save of the practice still landing (a
// take stopped on its page, then Back): that save, read before the rename,
// landed after it and wrote the practice's row back with the old title.
#[test]
fn a_rename_while_a_save_lands_keeps_the_title_and_the_save() {
    use vocara_model::models::song_practice::SongPractice;
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let practice = repo.create_practice("Frist").expect("create");
    let mut home = Home::over(repo.clone());
    // The page read the practice, then stopped a take whose save lands
    // later.
    let read = repo.load_practice(&practice.id).expect("load");
    let landing = RecordingFinalizer::instance().begin_landing(&practice.id);
    let rename = home.send_held(Message::Renamed {
        id: practice.id.clone(),
        title: Some("First".into()),
    });
    let renamed = spawn_task(rename);
    assert!(
        renamed.recv_timeout(Duration::from_millis(300)).is_err(),
        "the rename waits for the save"
    );
    // It lands: the take, sung past the timeline's end, lengthened it.
    let longer = SongPractice {
        timeline_duration_ms: read.aggregate.timeline_duration_ms + 60_000,
        ..read.aggregate.clone()
    };
    repo.save_practice_with_base(&longer, &read.base_hashes)
        .expect("the landing save");
    drop(landing);
    let landed = renamed.recv().expect("the rename lands");
    home.send(landed);
    let stored = repo.get_practice(&practice.id).expect("kept");
    assert_eq!(stored.title, "First");
    assert_eq!(stored.timeline_duration_ms, longer.timeline_duration_ms);
    assert!(home.shows("First"));
}

// One rename ran at a time on Home: renaming another practice while one
// waited on its practice's landing closed the dialog and kept the title,
// with no word said, and the first card kept its old title until the
// landing was done.
#[test]
fn a_rename_runs_while_anothers_waits_on_its_landing_and_a_failed_one_says_so() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let a = repo.create_practice("Frist").expect("create");
    let b = repo.create_practice("Secnod").expect("create");
    let mut home = Home::over(repo.clone());
    let landing = RecordingFinalizer::instance().begin_landing(&a.id);
    let waiting = spawn_task(home.send_held(Message::Renamed {
        id: a.id.clone(),
        title: Some("First".into()),
    }));
    assert!(home.shows("First"), "shown at once");
    home.send(Message::Renamed {
        id: b.id.clone(),
        title: Some("Second".into()),
    });
    assert_eq!(repo.get_practice(&b.id).expect("kept").title, "Second");
    assert!(home.shows("Second") && home.shows("First"));
    assert_eq!(repo.get_practice(&a.id).expect("kept").title, "Frist");
    drop(landing);
    let landed = waiting.recv().expect("A's rename lands");
    home.send(landed);
    assert_eq!(repo.get_practice(&a.id).expect("kept").title, "First");
    assert_eq!(home.screen.snack(), None);
    assert!(home.failed.is_empty());
    // A practice deleted meanwhile (on another device) is not renamed: a
    // toast says so, and the app, if it is quitting.
    repo.delete_practice(&b.id).expect("delete");
    home.send(Message::Renamed {
        id: b.id.clone(),
        title: Some("Third".into()),
    });
    assert_eq!(home.screen.snack(), Some(&*try_again(RENAME_FAILED)));
    assert_eq!(home.failed, [try_again(RENAME_FAILED)]);
}

// ------------------------------------------------------------- create

#[test]
fn a_created_practice_opens_after_the_loading_dialog() {
    let library = Library::in_memory();
    let mut home = Home::over(library.song_repo.clone());
    home.click("New practice");
    let Some(DialogRequest {
        dialog: Dialog::Prompt(prompt),
        ..
    }) = &home.dialog
    else {
        panic!("the new practice prompt")
    };
    assert_eq!(prompt.title, NEW_PRACTICE);
    home.answer(DialogResult::Text(Some("Bohemian Rhapsody".into())));

    // The card is on the list at once, and the open begins.
    assert_eq!(home.titles(), ["Bohemian Rhapsody"]);
    let id = home.screen.vm().projects()[0].id.clone();
    assert_eq!(home.screen.opening(), Some(id.as_str()));
    assert!(home.shows("Loading practice"));
    assert!(home.navigations.is_empty(), "the dialog holds for a beat");
    let timer = home.opening_timer();
    assert_eq!(timer.delay(), Duration::from_millis(1500));
    home.fire(timer);
    assert!(!home.shows("Loading practice"));
    assert_eq!(home.navigations, [song(&id)]);
}

#[test]
fn the_loading_card_pads_its_content_inside_its_border() {
    // 20 by 16 inside the dialog card (its outline inset, taking no room):
    // the 40 disc, 12, then the label (13 px on an 18 px line), the card
    // centred in the 1024 × 768 window.
    let mut ui = iced_test::simulator(opening_dialog(Fade::SHOWN));
    let label = ui.find("Loading practice").expect("the label").bounds();
    assert_eq!(label.height, 18.0, "{label:?}");
    let height = 2.0 * 20.0 + 40.0 + 12.0 + 18.0;
    let card_top = (768.0 - height) / 2.0;
    assert!(
        (label.y - (card_top + 20.0 + 40.0 + 12.0)).abs() < 1e-3,
        "{label:?}"
    );
}

#[test]
fn the_loading_cards_disc_and_label_sit_in_its_middle() {
    // Shrunk to the label, the column sat at the card's left padding: three
    // times the room on the right. The card is centred in the 1024 window.
    let mut ui = iced_test::simulator(opening_dialog(Fade::SHOWN));
    let label = ui.find("Loading practice").expect("the label").bounds();
    let middle = label.x + label.width / 2.0;
    assert!((middle - 512.0).abs() < 1.0, "{label:?}");
}

#[test]
fn a_loading_dialog_whose_last_frame_came_late_still_goes() {
    // Its last frame handled just before the end (the practice being built
    // meanwhile), the clock past it when the frames are asked for again:
    // they go on until one at the end lets the dialog go. Judged by the
    // clock alone they stopped, and the faded card stayed over Home.
    use crate::ui::core::widgets::confirm_dialog::TRANSITION;
    let mut home = Home::over(FakePractices::with(vec![summary("a", "Song")]));
    home.send(Message::Open("a".into()));
    home.screen.loading = Some(crate::ui::core::widgets::confirm_dialog::DialogMotion::shown());
    let timer = home.opening_timer();
    // The motion starts between `before` and `after`: a frame 5 ms short of
    // `before`'s end is short of its end, and 30 ms past `after`'s is past.
    let before = Instant::now();
    home.fire(timer);
    let after = Instant::now();
    home.send(Message::DialogFrame(
        before + TRANSITION - Duration::from_millis(5),
    ));
    let late = after + TRANSITION + Duration::from_millis(30);
    assert!(!home.screen.is_animating(late), "the clock is past the end");
    assert!(home.screen.loading.is_some(), "still drawn");
    assert!(home.screen.wants_frames(late), "so the frames go on");
    home.send(Message::DialogFrame(late));
    assert!(home.screen.loading.is_none(), "gone");
    assert!(!home.screen.wants_frames(late), "and the frames stop");
}

#[test]
fn the_loading_dialog_comes_in_and_goes_over_150_ms_with_frames_only_meanwhile() {
    use crate::ui::core::motion;
    use crate::ui::core::widgets::confirm_dialog::testing::{assert_comes_in, assert_goes};
    use crate::ui::core::widgets::confirm_dialog::{DialogMotion, TRANSITION};
    use iced::advanced::subscription::into_recipes;
    use std::time::Instant;

    let t = TRANSITION;
    let frames =
        |home: &Home, at: Instant| into_recipes(motion::frames(home.screen.is_animating(at))).len();
    let mut home = Home::over(FakePractices::with(vec![summary("a", "Song")]));
    assert_eq!(frames(&home, Instant::now()), 0, "idle");

    let before = Instant::now();
    home.send(Message::Open("a".into()));
    let after = Instant::now();
    assert_comes_in(home.screen.loading.as_ref().expect("drawn"), before, after);
    assert_eq!(frames(&home, after), 1, "frames while it comes in");
    assert_eq!(frames(&home, after + t), 0, "none once it is in");

    // Say it got all the way in. The hold over, it goes as the practice is
    // pushed, out of reach.
    home.screen.loading = Some(DialogMotion::shown());
    let timer = home.opening_timer();
    let before = Instant::now();
    home.fire(timer);
    let after = Instant::now();
    assert_eq!(home.navigations, [song("a")]);
    assert_goes(home.screen.loading.as_ref().expect("drawn"), before, after);
    assert!(!home.shows("Loading practice"), "out of reach");
    assert_eq!(frames(&home, after), 1, "frames while it goes");
    home.send(Message::DialogFrame(after + t));
    assert!(home.screen.loading_fade(after + t).is_none(), "gone");
    assert_eq!(frames(&home, after + t), 0, "and the frames stop");
}

#[test]
fn a_cancelled_prompt_creates_nothing() {
    let repo = FakePractices::with(Vec::new());
    let mut home = Home::over(repo.clone());
    home.click("New practice");
    home.answer(DialogResult::Text(None));
    assert_eq!(repo.state().creates, 0);
    assert!(home.screen.opening().is_none());
}

#[test]
fn a_failed_create_says_so_and_opens_nothing() {
    let repo = FakePractices::with(vec![summary("a", "Kept")]);
    repo.state().uncreatable = true;
    let mut home = Home::over(repo);
    home.click("New practice");
    let before = std::time::Instant::now();
    home.answer(DialogResult::Text(Some("New".into())));
    let said = try_again(CREATE_FAILED);
    assert_eq!(home.screen.snack(), Some(&*said));
    assert!(home.shows(&said));
    assert!(home.screen.opening().is_none());
    assert_eq!(home.titles(), ["Kept"]);
    assert!(home.dialog.is_none(), "nothing over what it says");
    // The result is cleared once shown.
    assert!(home.screen.vm().create_project().result().is_none());
    // Up 2.8 s from the end of its entrance.
    let timer = home.snack_timer();
    let up = crate::ui::snack::TRANSITION + Duration::from_millis(2800);
    assert!(timer.deadline >= before + up);
    assert!(timer.deadline <= std::time::Instant::now() + up);
    home.send(Message::SnackExpired(timer.seq));
    assert!(home.screen.snack().is_none());
    assert!(home.shows(&said), "leaving");
    home.send(Message::SnackFrame(
        std::time::Instant::now() + crate::ui::snack::TRANSITION,
    ));
    assert!(!home.shows(&said), "gone");

    // The title is not to be typed again, unless the user is done with it.
    home.click("New practice");
    assert!(home.asks_for_a_title(Some("New")));
    home.answer(DialogResult::Text(None));
    home.click("New practice");
    assert!(home.asks_for_a_title(None));
}

// Nothing was said at launch, and of a change that it couldn't be saved, not
// why; the typed title was gone, and so was the answer about updates.
#[test]
fn a_library_that_can_not_be_written_to_is_said_to_be_at_launch_and_with_what_fails() {
    let library = Arc::new(Library::in_memory());
    let kept = library.song_repo.create_practice("Kept").expect("create");
    let read_only = |on: bool| {
        let set = format!("PRAGMA query_only = {on}");
        library.persistence().db().execute_batch(&set).expect("set");
    };
    read_only(true);
    let services = Services::detached(Arc::clone(&library), AppEnvironment::Dev);
    let mut home = Home::mount(services.clone());
    let notice = home.dialog.as_ref().expect("a notice");
    let why = "Vocara isn\u{2019}t allowed to write to its library folder.";
    match &notice.dialog {
        Dialog::Confirm(said) => {
            assert_eq!(said.title, "Vocara can\u{2019}t save anything");
            assert!(said.body.as_ref().is_some_and(|body| body.starts_with(why)));
        }
        other => panic!("{other:?}"),
    }
    home.answer(DialogResult::Confirmed(false));

    home.click("New practice");
    home.answer(DialogResult::Text(Some("New".into())));
    assert_eq!(
        home.screen.snack(),
        Some(&*format!("{CREATE_FAILED} {why}"))
    );
    home.send(Message::Renamed {
        id: kept.id,
        title: Some("Changed".into()),
    });
    assert_eq!(home.failed, [format!("{RENAME_FAILED} {why}")]);
    home.send(Message::ConsentSaved(Err("read-only".into())));
    let said = home.screen.snack().expect("said");
    assert_eq!(said, format!("{CONSENT_NOT_SAVED} {why} {ASKED_AGAIN}"));

    assert!(Home::mount(services.clone()).dialog.is_none(), "said once");
    read_only(false);
    home.click("New practice");
    assert!(home.asks_for_a_title(Some("New")));
    home.answer(DialogResult::Text(Some("New".into())));
    assert!(home.titles().contains(&"New".to_string()));
    home.send(Message::NewPractice);
    assert!(home.asks_for_a_title(None), "there is one of that title");
}

// The notice that told the user to run Repair library in Settings had them
// find the way, and led to the library folder.
#[test]
fn the_notice_of_what_a_repair_ends_leads_to_settings_and_any_other_to_the_folder() {
    let changed = LibraryTrouble::Changed(vec!["the song \u{201c}A\u{201d}".into()]);
    for (trouble, to, went, opened) in [
        (changed, OPEN_SETTINGS, Some(Route::Settings), 0),
        (LibraryTrouble::Damaged, REVEAL_LIBRARY, None, 1),
    ] {
        let mut home = Home::over(FakePractices::with(Vec::new()));
        for agreed in [false, true] {
            home.send(Message::Trouble(Some(trouble.clone())));
            let notice = home.dialog.take().expect("a notice");
            match &notice.dialog {
                Dialog::Confirm(said) => assert_eq!(said.confirm_label, to),
                other => panic!("{other:?}"),
            }
            assert!(home.navigations.is_empty());
            let answer = (notice.on_result)(DialogResult::Confirmed(agreed));
            let units = home.send_held(answer).units();
            assert_eq!(units, if agreed { opened } else { 0 }, "{trouble:?}");
        }
        let went: Vec<_> = went.into_iter().map(Navigation::Push).collect();
        assert_eq!(home.navigations, went, "{trouble:?}");
    }
}

// -------------------------------------------------------------- open

#[test]
fn a_rapid_second_tap_opens_once() {
    let mut home = Home::over(FakePractices::with(vec![
        summary("a", "First"),
        summary("b", "Second"),
    ]));
    home.click("First");
    home.click("Second");
    assert_eq!(home.screen.opening(), Some("a"));
    assert_eq!(
        home.screen
            .timers()
            .iter()
            .filter(|t| matches!(t, Timer::Opening(_)))
            .count(),
        1
    );
    let timer = home.opening_timer();
    home.fire(timer);
    // A stale timer message changes nothing.
    home.send(timer.message());
    assert_eq!(home.navigations, [song("a")]);
}

// home_reopen_test: Home → a practice → back → Home → the SAME or another
// practice must open again. The awaited push's completion is what reloads
// the list and releases the double-tap guard.
#[test]
fn the_return_from_a_practice_reloads_and_leaves_home_ready_to_open_the_next() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    repo.create_practice("First").expect("create");
    repo.create_practice("Second").expect("create");
    let mut home = Home::over(repo.clone());
    assert_eq!(home.titles(), ["Second", "First"]);

    let open_and_come_back = |home: &mut Home, title: &str, while_open: &dyn Fn()| {
        home.click(title);
        let timer = home.opening_timer();
        home.fire(timer);
        let Some(Navigation::Push(Route::Song { id })) = home.navigations.last().cloned() else {
            panic!("tapping {title} opens its detail")
        };
        let summary = home
            .screen
            .vm()
            .projects()
            .iter()
            .find(|p| p.id == id)
            .cloned();
        assert_eq!(summary.map(|p| p.title), Some(title.to_string()));
        while_open();
        home.pop_back();
        assert!(home.screen.opening().is_none(), "the guard is released");
    };

    open_and_come_back(&mut home, "First", &|| {});
    // The same awaited push is what refreshes the list on the way back.
    open_and_come_back(&mut home, "Second", &|| {
        let all = repo.list_practices().expect("list");
        let mut second = all
            .into_iter()
            .find(|p| p.title == "Second")
            .expect("second");
        second.title = "Second, renamed".into();
        repo.save_practice(&second).expect("save");
    });
    assert!(
        home.shows("Second, renamed"),
        "returning from a practice reloads the Home list"
    );
    open_and_come_back(&mut home, "First", &|| {});
    assert_eq!(home.navigations.len(), 3);
}

// home_landing_refresh_test: a save started on a practice's screen can
// outlive it: a stopped take lands after Back. Home reloaded its list as the
// screen popped and never again, so the card kept the practice as it was
// before the save.
#[test]
fn a_save_still_landing_after_back_reaches_the_card_once_it_lands() {
    let library = Library::in_memory();
    let repo = library.song_repo.clone();
    let practice = repo.create_practice("First").expect("create");
    let mut home = Home::over(repo.clone());
    home.click("First");
    let timer = home.opening_timer();
    home.fire(timer);
    assert_eq!(home.navigations, [song(&practice.id)]);

    // The practice screen starts a save that lands later, then goes Back.
    let landing = RecordingFinalizer::instance().begin_landing(&practice.id);
    let update = home.screen.returned(&home.services);
    let returned = spawn_task(home.take(update));
    let first = returned.recv().expect("the reload on return");
    assert!(matches!(first, Message::Landed(Landing::Loaded(_))));
    home.send(first);
    assert!(home.shows("First"));
    assert!(home.screen.opening().is_none(), "not held while it lands");

    // It lands.
    let mut landed = practice.clone();
    landed.title = "First, landed".into();
    repo.save_practice(&landed).expect("save");
    drop(landing);
    let settled = returned.recv().expect("the landing settles");
    assert!(matches!(&settled, Message::Settled(id) if *id == practice.id));
    home.send(settled);
    assert!(home.shows("First, landed"));
}

#[test]
fn the_opening_timer_holds_its_beat_then_reports_once() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .expect("a runtime");
    rt.block_on(async {
        let started = std::time::Instant::now();
        let mut stream = std::pin::pin!(timer_stream(&Timer::Opening(7)));
        let message = stream.next().await;
        assert!(matches!(message, Some(Message::OpeningElapsed(7))));
        assert!(started.elapsed() >= OPENING_HOLD);
        // Then nothing more.
        let more = tokio::time::timeout(Duration::from_millis(100), stream.next()).await;
        assert!(more.is_err());
    });
}

// ------------------------------------------------------------ delete

#[test]
fn delete_asks_first_then_removes_the_card() {
    let repo = FakePractices::with(vec![summary("a", "Doomed practice")]);
    let mut home = Home::over(repo.clone());
    // The trash shows while the card is hovered; a click there hovers it.
    home.click(&glyph(Icon::Trash2));
    let Some(DialogRequest {
        dialog: Dialog::Confirm(confirm),
        ..
    }) = &home.dialog
    else {
        panic!("a delete confirmation")
    };
    assert_eq!(confirm.title, "Delete \u{201c}Doomed practice\u{201d}?");
    assert_eq!(
        confirm.body.as_deref(),
        Some("This removes the practice with its takes, recordings and notes. This cannot be undone.")
    );
    assert_eq!(confirm.confirm_label, "Delete");
    assert!(confirm.destructive);
    home.answer(DialogResult::Confirmed(false));
    assert_eq!(repo.state().deletes, 0);
    assert!(home.shows("Doomed practice"));

    home.click(&glyph(Icon::Trash2));
    home.answer(DialogResult::Confirmed(true));
    assert_eq!(repo.state().deletes, 1);
    assert!(!home.shows("Doomed practice"));
    assert!(home.shows("No practices yet"));
}

#[test]
fn a_failed_delete_says_so_and_keeps_the_card() {
    let repo = FakePractices::with(vec![summary("a", "Kept")]);
    repo.state().undeletable = true;
    let mut home = Home::over(repo);
    home.send(Message::DeleteConfirmed {
        id: "a".into(),
        confirmed: true,
    });
    assert_eq!(home.screen.snack(), Some(&*try_again(DELETE_FAILED)));
    assert!(home.shows("Kept"));
    assert!(home.screen.vm().delete_project().result().is_none());
}

#[test]
fn a_deleted_practice_takes_its_notes_clips_document_with_it() {
    // Which clip each note belongs to is kept per practice on this device;
    // a failed delete keeps the practice, and so the document.
    let repo = FakePractices::with(vec![summary("a", "Doomed"), summary("b", "Kept")]);
    let services = services_over(repo.clone());
    services.note_owners.keep("a", serde_json::Map::new());
    services.note_owners.keep("b", serde_json::Map::new());
    let mut home = Home::mount(services);
    repo.state().undeletable = true;
    home.send(Message::DeleteConfirmed {
        id: "a".into(),
        confirmed: true,
    });
    assert!(home.services.note_owners.read("a").is_some(), "kept");
    repo.state().undeletable = false;
    home.send(Message::DeleteConfirmed {
        id: "a".into(),
        confirmed: true,
    });
    assert!(!home.shows("Doomed"));
    assert_eq!(home.services.note_owners.read("a"), None);
    assert!(home.services.note_owners.read("b").is_some());
}

// home_delete_queue_test: a practice delete confirmed while another one
// still runs: the command drops a call made while it runs, so the second
// card stayed, with no word said.
#[test]
fn a_delete_confirmed_while_another_runs_waits_its_turn_instead_of_being_dropped() {
    let repo = FakePractices::with(vec![summary("1", "First"), summary("2", "Second")]);
    let mut home = Home::over(repo.clone());
    // The first parks in the repository...
    let first = home.send_held(Message::DeleteConfirmed {
        id: "1".into(),
        confirmed: true,
    });
    assert!(home.screen.vm().delete_project().running());
    // ...and the second is confirmed meanwhile.
    let second = home.send_held(Message::DeleteConfirmed {
        id: "2".into(),
        confirmed: true,
    });
    assert!(run_task(second).is_empty(), "it waits its turn");
    home.drive(first);
    assert_eq!(repo.state().deletes, 2);
    assert!(repo.state().practices.is_empty());
    assert!(!home.shows("Second"));
    assert!(home.shows("No practices yet"));
}

// ------------------------------------------------------ remote changes

#[test]
fn a_remote_change_to_a_practice_reloads_the_list_and_one_to_a_technique_does_not() {
    let repo = FakePractices::with(vec![summary("a", "Old")]);
    let mut home = Home::over(repo.clone());
    repo.state().practices = vec![summary("a", "New")];
    home.send(Message::RemoteApplied(remote_applied(&[], &[], &["T1"])));
    assert!(home.shows("Old"));
    assert_eq!(repo.state().summary_reads, 1);
    home.send(Message::RemoteApplied(remote_applied(
        &[("tracks", "TR1")],
        &["a"],
        &[],
    )));
    assert!(home.shows("New"));
    assert_eq!(repo.state().summary_reads, 2);
}

#[test]
fn the_screen_listens_to_the_librarys_remote_applied_broadcast() {
    let broadcast = Arc::new(RemoteAppliedBroadcast::default());
    // Announced with nobody listening: dropped, as a broadcast stream does.
    broadcast.publish(&remote_applied(&[], &["gone"], &[]));
    let mut events = feed_stream(&Feed(Arc::clone(&broadcast)));
    assert_eq!(broadcast.listeners(), 1);
    let sink = broadcast.sink();
    sink(&remote_applied(&[], &["P1"], &[]));
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .expect("a runtime");
    let event = rt.block_on(events.next()).expect("an event");
    assert_eq!(event.practice_ids.iter().collect::<Vec<_>>(), ["P1"]);
    drop(events);
    broadcast.publish(&remote_applied(&[], &["P2"], &[]));
    assert_eq!(broadcast.listeners(), 0, "a dropped listener is forgotten");
}

// ------------------------------------------- home_update_check_test

/// A service whose manifest advertises 9.9.9 over a running 1.0.0 (in the
/// shape before the self-update, unless `image`), counting its fetches; the
/// user agreed to automatic checks when `consented`.
fn advertising(
    fetches: &Arc<AtomicUsize>,
    image: Option<&[u8]>,
    consented: bool,
) -> Arc<UpdateCheckService> {
    let fetches = Arc::clone(fetches);
    let body = update_testing::manifest("9.9.9", "New voiceprint views.", image);
    let updates = Arc::new(UpdateCheckService::with_fetcher(
        Box::new(move |_| {
            fetches.fetch_add(1, Ordering::SeqCst);
            Ok(body.clone())
        }),
        "1.0.0",
    ));
    if consented {
        updates.set_auto_check(true);
    }
    updates
}

/// [`advertising`] with the user's consent, and no image.
fn newer_available(fetches: &Arc<AtomicUsize>) -> Arc<UpdateCheckService> {
    advertising(fetches, None, true)
}

fn home_with_updates(updates: Arc<UpdateCheckService>) -> Home {
    let mut services = services_over(FakePractices::with(Vec::new()));
    services.update_check = updates;
    Home::mount(services)
}

#[test]
fn the_auto_check_fires_once_5s_after_mount_and_raises_the_banner() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let mut home = home_with_updates(newer_available(&fetches));

    // Nothing before the deferred check fires: on mount it only waits.
    assert_eq!(Timer::UpdateCheck.delay(), Duration::from_secs(5));
    assert!(home.screen.timers().contains(&Timer::UpdateCheck));
    assert_eq!(fetches.load(Ordering::SeqCst), 0);
    assert!(!home.shows("Vocara 9.9.9 is available."));

    // At ~5 s the check runs and the banner appears.
    home.fire(Timer::UpdateCheck);
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
    assert!(home.shows("Vocara 9.9.9 is available."));
    assert!(home.shows("Download"));
    assert!(!home.screen.timers().contains(&Timer::UpdateCheck));
    assert!(home.screen.snack().is_none());
    assert!(home.dialog.is_none(), "nothing to ask: the user agreed");

    // Never twice: not from this page, nor from Home mounted again.
    home.send(Message::UpdateCheckDue);
    let services = home.services.clone();
    let mut again = Home::mount(services);
    again.fire(Timer::UpdateCheck);
    assert_eq!(fetches.load(Ordering::SeqCst), 1);
    assert!(again.shows("Vocara 9.9.9 is available."));
}

/// Unanswered is not consent: the auto-check contacts nobody, and Home asks
/// — once Home is on top with nothing opening — whether it may. A yes is
/// kept, and checks at once.
#[test]
fn the_auto_check_asks_first_and_a_yes_checks_at_once() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let updates = advertising(&fetches, None, false);
    let mut home = home_with_updates(updates.clone());
    home.fire(Timer::UpdateCheck);
    assert_eq!(
        fetches.load(Ordering::SeqCst),
        0,
        "no network without a yes"
    );
    assert!(!home.shows("Vocara 9.9.9 is available."));
    assert_eq!(Timer::Consent.delay(), CONSENT_DELAY);
    assert!(home.screen.timers().contains(&Timer::Consent));
    assert!(home.dialog.is_none(), "not until it has been on top a beat");

    home.fire(Timer::Consent);
    let Some(DialogRequest {
        dialog: Dialog::Confirm(question),
        ..
    }) = &home.dialog
    else {
        panic!("the question, through the app's dialog stack")
    };
    assert_eq!(question.title, CONSENT_TITLE);
    assert_eq!(question.body.as_deref(), Some(CONSENT_BODY));
    assert_eq!(question.confirm_label, CONSENT_YES);
    assert_eq!(question.cancel_label, CONSENT_NO);
    assert!(!question.destructive);
    assert!(
        !home.screen.timers().contains(&Timer::Consent),
        "asked once"
    );

    home.answer(DialogResult::Confirmed(true));
    assert_eq!(updates.auto_check_preference(), Some(true));
    assert_eq!(fetches.load(Ordering::SeqCst), 1, "checked at once");
    assert!(home.shows("Vocara 9.9.9 is available."));
    assert!(home.screen.snack().is_none());
}

/// Answered in Settings while the question waited (Home covered): it is
/// not asked over that answer, which a "no" would have overwritten.
#[test]
fn an_answer_given_in_settings_meanwhile_is_not_asked_over() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let updates = advertising(&fetches, None, false);
    let mut home = home_with_updates(updates.clone());
    home.fire(Timer::UpdateCheck);
    assert!(home.screen.timers().contains(&Timer::Consent));
    // Settings' switch, turned on while Home was covered.
    updates.set_auto_check(true);
    home.fire(Timer::Consent);
    assert!(home.dialog.is_none(), "not asked again");
    assert!(!home.screen.timers().contains(&Timer::Consent));
    assert_eq!(updates.auto_check_preference_now(), Some(true));
}

/// A no (the "Don't check" button) is kept, and contacts nobody; the
/// question is not asked again this run, however often Home mounts.
#[test]
fn a_no_is_kept_and_contacts_nobody() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let updates = advertising(&fetches, None, false);
    let mut home = home_with_updates(updates.clone());
    home.fire(Timer::UpdateCheck);
    home.fire(Timer::Consent);
    home.answer(DialogResult::Confirmed(false));
    assert_eq!(updates.auto_check_preference(), Some(false));
    assert_eq!(fetches.load(Ordering::SeqCst), 0);
    assert!(!home.shows("Vocara 9.9.9 is available."));

    let mut again = Home::mount(home.services.clone());
    again.fire(Timer::UpdateCheck);
    assert!(!again.screen.timers().contains(&Timer::Consent));
    assert_eq!(fetches.load(Ordering::SeqCst), 0);
}

/// Only the buttons answer: closed by a stray click on the barrier or by
/// Escape, the question keeps nothing (it is asked again at the next
/// launch) and contacts nobody.
#[test]
fn a_dismissed_question_keeps_no_answer() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let updates = advertising(&fetches, None, false);
    let mut home = home_with_updates(updates.clone());
    home.fire(Timer::UpdateCheck);
    home.fire(Timer::Consent);
    let Some(DialogRequest {
        dialog: Dialog::Confirm(question),
        ..
    }) = &home.dialog
    else {
        panic!("the question")
    };
    assert!(question.buttons_only, "only its buttons answer it");
    home.answer(DialogResult::Closed);
    assert_eq!(updates.auto_check_preference_now(), None);
    assert_eq!(fetches.load(Ordering::SeqCst), 0);
    assert!(home.screen.snack().is_none());
}

/// The question waits while a practice opens (it would land over the take
/// about to be recorded), and asks once Home is back.
#[test]
fn the_question_waits_while_a_practice_opens() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let updates = advertising(&fetches, None, false);
    let mut services = services_over(FakePractices::with(vec![summary("P1", "Song")]));
    services.update_check = updates;
    let mut home = Home::mount(services);
    home.send(Message::Open("P1".into()));
    home.fire(Timer::UpdateCheck);
    assert!(!home.screen.timers().contains(&Timer::Consent), "opening");
    let opening = home.opening_timer();
    home.fire(opening);
    assert!(
        !home.screen.timers().contains(&Timer::Consent),
        "the practice is open"
    );
    home.pop_back();
    assert!(
        home.screen.timers().contains(&Timer::Consent),
        "Home is back"
    );
}

#[test]
fn an_up_to_date_auto_check_shows_no_banner_and_no_error() {
    let updates = Arc::new(UpdateCheckService::with_fetcher(
        Box::new(|_| Ok(r#"{"latest": "1.0.0", "url": "https://example.com"}"#.to_string())),
        "1.0.0",
    ));
    updates.set_auto_check(true);
    let mut home = home_with_updates(updates.clone());
    home.fire(Timer::UpdateCheck);
    assert_eq!(updates.status(), UpdateStatus::UpToDate);
    assert!(!home.shows("Download"));
    // The silent policy: nothing error-shaped ever shows on an auto-check.
    assert!(home.screen.snack().is_none());
}

#[test]
fn a_failed_auto_check_stays_silent() {
    let updates = Arc::new(UpdateCheckService::with_fetcher(
        Box::new(|_| Err(FetchError("offline".into()))),
        "1.0.0",
    ));
    updates.set_auto_check(true);
    let mut home = home_with_updates(updates.clone());
    home.fire(Timer::UpdateCheck);
    assert_eq!(updates.status(), UpdateStatus::Unknown);
    assert!(!home.shows("Download"));
    assert!(home.screen.snack().is_none());
}

/// A release before the self-update (no image), or a copy that cannot
/// replace itself: "Download" opens the dialog, with the release page.
#[test]
fn download_opens_the_update_dialog_over_the_window() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let mut home = home_with_updates(newer_available(&fetches));
    home.fire(Timer::UpdateCheck);
    assert!(!home.shows("Update now"));
    home.click("Download");
    let Some(DialogRequest {
        dialog: Dialog::UpdateDownload(dialog),
        ..
    }) = &home.dialog
    else {
        panic!("the update dialog, through the app's dialog stack")
    };
    assert_eq!(dialog.info().version, "9.9.9");
    assert_eq!(dialog.info().notes, "New voiceprint views.");
    assert_eq!(
        dialog.info().url,
        "https://github.com/RutaTang/vocara/releases/tag/v9.9.9"
    );
    home.answer(DialogResult::Closed);
    assert!(home.navigations.is_empty());
}

#[test]
fn dismissing_the_banner_hides_it_for_the_rest_of_the_run() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let updates = newer_available(&fetches);
    let mut home = home_with_updates(updates.clone());
    home.fire(Timer::UpdateCheck);
    assert!(home.shows("Vocara 9.9.9 is available."));
    home.click(&glyph(Icon::X));
    assert!(!home.shows("Vocara 9.9.9 is available."));
    assert!(updates.notice_dismissed());
}

/// Dismissing the update banner moved the scrolled list up under the
/// pointer, and the second click of a double click on its cross came down
/// on a card, which opened the practice or asked to delete it. The list
/// takes no second click of the click that moved it: handed in before the
/// list is drawn again, or after.
#[test]
fn a_double_click_on_the_banners_cross_does_not_reach_the_card_moved_under_it() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::advanced::widget::operation::scrollable::scroll_to;
    use iced::mouse::{Button, Event as Mouse};
    use iced::widget::scrollable::AbsoluteOffset;
    use iced::Event;
    let click = [
        Event::Mouse(Mouse::ButtonPressed(Button::Left)),
        Event::Mouse(Mouse::ButtonReleased(Button::Left)),
    ];
    let practices: Vec<_> = (1..=40)
        .map(|n| summary(&format!("p{n}"), &format!("Practice {n}")))
        .collect();
    let banner = "Vocara 9.9.9 is available.";
    let size = iced::Size::new(1280.0, 800.0);
    // Home with the banner up, its list scrolled `down` in a window with
    // the pointer on the cross, drawn at `t0`.
    let mount = |down: f32, t0: Instant| {
        last_press::forget();
        let fetches = Arc::new(AtomicUsize::new(0));
        let mut services = services_over(FakePractices::with(practices.clone()));
        services.update_check = newer_available(&fetches);
        let mut home = Home::mount(services);
        home.fire(Timer::UpdateCheck);
        assert!(home.shows(banner));
        let at =
            iced_test::Simulator::with_size(iced::Settings::default(), size, home.screen.view())
                .find(glyph(Icon::X).as_str())
                .expect("the cross")
                .bounds()
                .center();
        let mut window = Frames::new(size);
        window.point_at(at);
        let _ = window.frame(track(home.screen.view()), &[], t0 - 200 * MS);
        window.operate(
            track(home.screen.view()),
            &mut scroll_to::<()>(
                home.screen.list_id.clone(),
                AbsoluteOffset {
                    x: None,
                    y: Some(down),
                },
            ),
        );
        let _ = window.frame(track(home.screen.view()), &[], t0 - 100 * MS);
        (home, window)
    };
    // What a click did, but for the list telling where it is scrolled to.
    let did = |messages: Vec<Message>| -> Vec<Message> {
        messages
            .into_iter()
            .filter(|message| !matches!(message, Message::ListScrolled(_)))
            .collect()
    };
    // Scrolled so that a card lies under the cross once the banner is
    // gone: a click there, long after, does something.
    let down = (0..40)
        .map(|n| n as f32 * 10.0)
        .find(|&down| {
            let t0 = Instant::now();
            let (mut home, mut window) = mount(down, t0);
            home.send(Message::Banner(update_notice::Message::Dismiss));
            let _ = window.drawn(|| track(home.screen.view()), t0, t0 + 100 * MS);
            let late = t0 + 200 * MS;
            let (_, messages) = handled_at(late, || {
                window.frame_messages(track(home.screen.view()), &click, late)
            });
            !did(messages).is_empty()
        })
        .expect("a card under the cross");
    let settle = crate::ui::core::widgets::confirm_dialog::settle();
    for (frames, after) in [(0, 100 * MS), (1, 100 * MS), (3, settle * 4 / 5)] {
        let t0 = Instant::now();
        let (mut home, mut window) = mount(down, t0);
        let (_, messages) = handled_at(t0, || {
            window.frame_messages(track(home.screen.view()), &click, t0)
        });
        for message in did(messages) {
            home.send(message);
        }
        assert!(!home.shows(banner), "dismissed");
        for n in 0..frames {
            let _ = window.frame(track(home.screen.view()), &[], t0 + (n + 1) * 16 * MS);
        }
        let second = t0 + after;
        let (_, messages) = handled_at(second, || {
            window.frame_messages(track(home.screen.view()), &click, second)
        });
        let messages = did(messages);
        assert!(
            messages.is_empty(),
            "{frames} frames, {after:?}: {} messages",
            messages.len()
        );
    }
}

/// A release with its image, on a copy that can replace itself: the check
/// also finds that out, so the banner offers the one click. "Update now"
/// downloads, and the banner follows the download to the install, after
/// which the app quits (`app` tests the quit itself).
#[test]
fn update_now_from_the_banner_downloads_and_installs() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let fake = update_testing::updates(true);
    let mut services = services_over(FakePractices::with(Vec::new()));
    services.update_check = advertising(&fetches, Some(&update_testing::image()), true);
    services.self_update = fake.updater.clone();
    let mut home = Home::mount(services);
    home.fire(Timer::UpdateCheck);
    assert!(home.shows("What\u{2019}s new"));
    home.click("Update now");
    fake.let_through(1);
    fake.wait_for(&Phase::Downloading {
        done: 1000,
        total: 2500,
    });
    assert!(home.shows("Downloading Vocara 9.9.9…"));
    assert!(home.shows("1 kB of 3 kB"));
    assert!(!home.shows("Update now"));
    fake.let_through(3);
    fake.settle();
    assert!(home.shows("Installing Vocara 9.9.9… Vocara will relaunch."));
    assert!(fake.updater.wants_quit());
    assert_eq!(fake.installer.installs.load(Ordering::SeqCst), 1);
}

/// "What's new" opens the dialog, from which the update starts too.
#[test]
fn whats_new_opens_the_dialog_with_update_now() {
    let fetches = Arc::new(AtomicUsize::new(0));
    let fake = update_testing::updates(false);
    let mut services = services_over(FakePractices::with(Vec::new()));
    services.update_check = advertising(&fetches, Some(&update_testing::image()), true);
    services.self_update = fake.updater.clone();
    let mut home = Home::mount(services);
    home.fire(Timer::UpdateCheck);
    home.click("What\u{2019}s new");
    let Some(DialogRequest {
        dialog: Dialog::UpdateDownload(dialog),
        ..
    }) = &mut home.dialog
    else {
        panic!("the update dialog")
    };
    assert!(dialog.info().dmg.is_some());
    assert_eq!(
        dialog.update(crate::ui::core::widgets::confirm_dialog::Message::Confirm),
        None
    );
    fake.settle();
    assert!(fake.updater.wants_quit());
}

/// A swap that failed after the last quit is reported once Home mounts in
/// the relaunched Vocara, before any check (it is local), until dismissed.
#[test]
fn a_failed_swap_is_reported_when_home_mounts() {
    use vocara_services::self_update::files::INSTALL_FAILED_MARKER;
    use vocara_services::self_update::{HttpsTransport, SelfUpdate};
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join(INSTALL_FAILED_MARKER),
        "Vocara did not quit, so the update was not applied\n",
    )
    .unwrap();
    let fake = update_testing::updates(false);
    let updates_dir = dir.path().to_path_buf();
    let mut services = services_over(FakePractices::with(Vec::new()));
    services.self_update = Arc::new(SelfUpdate::new(
        Box::new(move || Ok(updates_dir.clone())),
        Arc::new(HttpsTransport),
        fake.installer.clone(),
        "1.0.0",
    ));
    let mut home = Home::mount(services);
    let line = "Update failed: Vocara did not quit, so the update was not applied";
    assert!(home.shows(line));
    home.click(&glyph(Icon::X));
    assert!(!home.shows(line));
    assert!(
        !dir.path().join(INSTALL_FAILED_MARKER).exists(),
        "reported once"
    );
}

/// How many widget operations `task` carries (a scroll, a focus), its
/// messages dropped.
fn widget_operations(task: Task<Message>) -> usize {
    use iced::futures::StreamExt;
    use iced_test::runtime::Action;
    let Some(stream) = iced_test::runtime::task::into_stream(task) else {
        return 0;
    };
    iced::futures::executor::block_on(
        stream
            .filter(|action| std::future::ready(matches!(action, Action::Widget(_))))
            .count(),
    )
}

/// A page pushed over Home takes Home's widgets with it (the pages beneath
/// are not drawn): popped, Home scrolls its list back to where it was,
/// instead of showing it from the top.
#[test]
fn the_list_is_scrolled_back_when_a_page_pushed_over_home_is_popped() {
    let mut home = Home::mount(Services::detached(
        Arc::new(Library::in_memory()),
        AppEnvironment::Dev,
    ));
    home.send(Message::ListScrolled(240.0));
    let update = home.screen.returned(&home.services);
    assert!(widget_operations(update.task) >= 1, "the scroll back");
}

/// A library left in an older Vocara's sandbox folder: Home says so once a
/// run, with the folder to show, however often it mounts.
#[test]
fn a_library_left_behind_is_told_once_a_run() {
    let mut services = Services::detached(Arc::new(Library::in_memory()), AppEnvironment::Dev);
    services.left_behind = Some(Arc::new(crate::services::LeftBehind::new(
        std::path::PathBuf::from("/Users/me/Library/Containers/com.rutatang.vocara"),
    )));
    let mut home = Home::mount(services.clone());
    let Some(DialogRequest {
        dialog: Dialog::Confirm(notice),
        ..
    }) = &home.dialog
    else {
        panic!("the notice, through the app's dialog stack")
    };
    assert_eq!(notice.title, LEFT_BEHIND_TITLE);
    assert_eq!(notice.confirm_label, LEFT_BEHIND_SHOW);
    assert_eq!(notice.cancel_label, LEFT_BEHIND_LATER);
    assert!(!notice.destructive);
    home.answer(DialogResult::Confirmed(false));
    // Mounted again this run: not told again.
    let again = Home::mount(services);
    assert!(again.dialog.is_none());
}

fn reopened(dir: &std::path::Path) -> Persistence {
    Persistence::open(OpenOptions::new(dir)).expect("the library opens")
}

/// A library on disk whose launch found a recorded example with no technique
/// to go to.
fn library_with_a_stray_example(dir: &std::path::Path) -> Persistence {
    let folder = dir.join("technique_media").join("gone").join("recordings");
    std::fs::create_dir_all(&folder).expect("the folder");
    write_take(&folder.join(format!("{}.wav", new_id())));
    reopened(dir)
}

/// A recording the launch had nowhere to put was only logged. It is told of
/// once, with its file to show, and again at the next launch if this one
/// ended with the notice still up.
#[test]
fn a_recording_the_launch_could_not_put_back_is_told_of_until_it_is_heard() {
    let dir = tempfile::tempdir().expect("a folder");
    let mount = |persistence: Persistence| {
        let library = Arc::new(Library::new(persistence));
        let services = Services::detached(library, AppEnvironment::Dev);
        (Home::mount(services.clone()), services)
    };
    let (unheard, _) = mount(library_with_a_stray_example(dir.path()));
    assert!(unheard.dialog.is_some());
    drop(unheard);

    let (mut home, services) = mount(reopened(dir.path()));
    let Some(DialogRequest {
        dialog: Dialog::Confirm(notice),
        ..
    }) = &home.dialog
    else {
        panic!("the notice, through the app's dialog stack")
    };
    assert_eq!(notice.title, "A recording couldn’t be put back");
    assert_eq!(notice.confirm_label, SHOW_IN_FINDER);
    assert!(!notice.destructive);
    home.answer(DialogResult::Confirmed(false));
    assert!(Home::mount(services).dialog.is_none(), "told once a run");

    let (next, _) = mount(reopened(dir.path()));
    assert!(next.dialog.is_none(), "heard");
    let kept = std::fs::read_dir(dir.path().join("recovered")).expect("the folder");
    let kept: Vec<_> = kept.map(|e| e.expect("an entry").path()).collect();
    assert_eq!(kept.len(), 1, "the recording stays: {kept:?}");
}

/// It was only in the log. A quit over the notice leaves it to the next
/// launch.
#[test]
fn a_library_mended_at_launch_is_told_of_until_it_was_heard() {
    let dir = tempfile::tempdir().expect("a temp dir");
    let library = reopened(dir.path());
    library.song_repo().create_practice("Song").expect("saved");
    let number = |sql: &str| -> i64 {
        let read = library.db().query_row(sql, [], |r| r.get(0));
        read.expect("read")
    };
    let index = "SELECT rootpage FROM sqlite_schema WHERE name = 'ix_tracks_practice'";
    let (page, size) = (number(index), number("PRAGMA page_size"));
    library.close().expect("closed");
    let file = dir.path().join("vocara.db");
    let mut damaged = std::fs::read(&file).expect("read");
    let at = usize::try_from((page - 1) * size).expect("an offset");
    damaged[at..at + usize::try_from(size).expect("a size")].fill(0);
    std::fs::write(&file, damaged).expect("written");

    let mount = || {
        let library = Arc::new(Library::new(reopened(dir.path())));
        Home::mount(Services::detached(library, AppEnvironment::Dev))
    };
    let title = |home: &Home| {
        let Some(DialogRequest {
            dialog: Dialog::Confirm(notice),
            ..
        }) = &home.dialog
        else {
            panic!("the notice, through the app's dialog stack")
        };
        notice.title.clone()
    };
    for _ in 1..=2 {
        assert_eq!(title(&mount()), "Your library was damaged");
    }
    // Nor did they hear it by another that a launch in between had to tell.
    let deleted_at = |at: &str| {
        let library = reopened(dir.path());
        let sql = format!("UPDATE practices SET deleted_at = {at}");
        library.db().execute(&sql, []).expect("written");
        library.close().expect("closed");
    };
    deleted_at("0");
    let mut other = mount();
    assert_ne!(title(&other), "Your library was damaged");
    other.answer(DialogResult::Confirmed(false));
    drop(other);
    deleted_at("NULL");
    assert_eq!(title(&mount()), "Your library was damaged");
    mount().answer(DialogResult::Confirmed(false));
    assert!(mount().dialog.is_none(), "heard");

    // A hold that nothing explains, the same way: nothing told of it.
    let hold = dir.path().join(vocara_store::db::hold::FILE_NAME);
    std::fs::write(hold, "").expect("emptied");
    for _ in 1..=2 {
        assert_eq!(title(&mount()), "Your library is on hold");
    }
    mount().answer(DialogResult::Confirmed(false));
    assert!(mount().dialog.is_none(), "heard");
}

/// The settings load on a thread of their own, and may be over before Home
/// listens: it asks as it starts to listen, too.
#[test]
fn settings_reset_from_a_damaged_file_are_told_of_once() {
    use iced::advanced::subscription::into_recipes;
    let services = Services::detached(Arc::new(Library::in_memory()), AppEnvironment::Dev);
    let settings = Arc::clone(&services.app_settings);
    let folder = services.local_storage.asset_dir("settings").expect("made");
    std::fs::write(folder.join("audio.json"), "{\"recordGainDb\": 3.0,").expect("written");
    let mut home = Home::mount(services);
    home.send(Message::SettingsChanged);
    assert!(home.dialog.is_none(), "not loaded yet");

    settings.load();
    let mut feed = Box::pin(settings_feed(&SettingsFeed(Arc::clone(&settings))));
    let first = iced::futures::FutureExt::now_or_never(feed.next());
    assert_eq!(first, Some(Some(())), "without another change");
    home.send(Message::SettingsChanged);
    let Some(DialogRequest {
        dialog: Dialog::Confirm(notice),
        ..
    }) = &home.dialog
    else {
        panic!("the notice, through the app's dialog stack")
    };
    assert_eq!(notice.title, SETTINGS_RESET_TITLE);
    assert_eq!(notice.confirm_label, SHOW_IN_FINDER);
    // Not before it is answered: a quit over it leaves it to the next launch.
    let untold = folder.join("audio_reset.json");
    assert!(untold.exists());
    home.answer(DialogResult::Confirmed(false));
    assert!(!untold.exists());
    home.send(Message::SettingsChanged);
    assert!(home.dialog.is_none(), "once");

    // Over a practice, where a take may be recording, Home does not listen;
    // it asks again when it is back on top.
    assert!(!home.screen.timers().contains(&Timer::Consent));
    let streams = |on_top| into_recipes(home.screen.subscription(on_top)).len();
    assert_eq!(streams(true), streams(false) + 1);
    std::fs::remove_dir_all(folder.parent().expect("the storage")).expect("removed");
}
