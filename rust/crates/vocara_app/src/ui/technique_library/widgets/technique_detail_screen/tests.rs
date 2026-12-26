//! The technique page on screen, headless: the screen cases the view
//! model's port left (each listed in its test module's doc) —
//! `technique_detail_layout_test`, `technique_example_identity_test`,
//! `technique_example_player_test`, `technique_media_pool_guard_test`,
//! `technique_pending_start_test` and `technique_practice_take_test`.
//!
//! The page runs over the view model tests' fakes (a repository, a media
//! service, an analysis, a recorder; `tests::support`) and fake media
//! players. Its jobs run here, on the test thread, in order, when a test
//! says so; a kind can be held back where the Dart test parked its fake on
//! a completer.

use std::borrow::Cow;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use iced::{mouse, window, Event as IcedEvent, Point, Rectangle, Size, Vector};
use iced_test::selector::{Candidate, Target};
use iced_test::Simulator;
use vocara_model::config::environment::AppEnvironment;
use vocara_model::util::id::new_id;
use vocara_services::audio_exporter::AudioExporter;
use vocara_services::audio_file_service::AudioFileService;
use vocara_services::local_storage_service::LocalStorageService;
use vocara_services::media_player::{FakeMediaPlayers, FakePlayerHandle};
use vocara_services::mic_recording_controller::MicRecordingStart;

use super::*;
use crate::app::library::Library;
use crate::ui::core::widgets::animated::testing::Frames;
use crate::ui::core::widgets::confirm_dialog::{self, Dialog, DialogResult};
use crate::ui::core::widgets::held_modifiers::track;
use crate::ui::core::widgets::last_press;
use crate::ui::core::widgets::pan_zoom::testing::handled_at;
use crate::ui::redrawn::Picture;
use crate::ui::technique_library::view_model::technique_detail_view_model::tests::support::{
    example, remote, twang, write_file, write_take, FakeMedia, Outcome, Setup, StartMode, ID,
};
use crate::ui::technique_library::view_model::technique_detail_view_model::JobKind;
use crate::ui::technique_library::widgets::media::example_players;
use crate::ui::technique_library::widgets::media::technique_audio_player::Unplayable;
use crate::ui::technique_library::widgets::media::technique_media_section::{ADD_FIRST, STARTING};
use crate::ui::technique_library::widgets::media::technique_video_player as video;
use crate::ui::technique_library::widgets::media::video_controls::Shortcut;
use crate::ui::DialogRequest;

/// Tall enough for the whole edit form, the examples block included.
const TALL: Size = Size::new(1200.0, 2600.0);

/// The app's fonts (Inter, and the Lucide icons), so text measures as it
/// does in the app.
fn settings() -> iced::Settings {
    let mut settings = crate::app::settings();
    settings.fonts = font::FACES
        .iter()
        .copied()
        .chain([crate::ui::core::icons::FONT_BYTES])
        .map(Cow::Borrowed)
        .collect();
    settings
}

fn glyph(icon: Icon) -> String {
    char::from(icon).to_string()
}

/// The `n`-th text reading `label` (0 first), in tree order.
fn nth(label: &str, n: usize) -> impl FnMut(Candidate<'_>) -> Option<Target> + Send {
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

/// A technique with a body (the Dart tests' `_technique()`): aliases, tags,
/// prose, and `media`.
fn full(media: Vec<TechniqueMedia>) -> Technique {
    Technique {
        aliases: vec!["Edge".into()],
        tags: vec!["EVT".into(), "Voice quality".into()],
        summary: "Bright carrying quality.".into(),
        description: "A long description. ".repeat(20),
        cues: "Quack like a duck.".into(),
        ..twang(ID, media)
    }
}

/// The page, its fakes, and what it asked for.
struct Harness {
    screen: TechniqueDetailScreen,
    services: Services,
    setup: Setup,
    players: Arc<FakeMediaPlayers>,
    size: Size,
    /// Jobs started and not yet run, in order.
    jobs: VecDeque<Job>,
    /// Spectrogram renders asked for, not yet run.
    renders: VecDeque<RenderRequest>,
    held: HashSet<JobKind>,
    navigations: Vec<Navigation>,
    dialog: Option<DialogRequest<Message>>,
}

impl Harness {
    /// The page over `setup`'s fakes (its first load queued, not run).
    fn new(setup: Setup) -> Self {
        let deps = setup.deps();
        Self::with_deps(setup, deps)
    }

    fn with_deps(setup: Setup, deps: TechniqueDetailDeps) -> Self {
        let services = Services::detached(Arc::new(Library::in_memory()), AppEnvironment::Dev);
        let players = Arc::new(FakeMediaPlayers::new());
        let (screen, step) = TechniqueDetailScreen::open(deps, &services, players.clone());
        let mut h = Self {
            screen,
            services,
            setup,
            players,
            size: TALL,
            jobs: VecDeque::new(),
            renders: VecDeque::new(),
            held: HashSet::new(),
            navigations: Vec::new(),
            dialog: None,
        };
        h.absorb(step);
        h
    }

    /// The page over `setup`'s fakes, loaded.
    fn loaded(setup: Setup) -> Self {
        let mut h = Self::new(setup);
        h.settle();
        assert!(h.vm().technique().is_some(), "loaded");
        h
    }

    fn vm(&self) -> &TechniqueDetailViewModel {
        self.screen.view_model()
    }

    fn send(&mut self, message: Message) {
        let step = self.screen.handle(message);
        self.absorb(step);
    }

    fn absorb(&mut self, step: Step) {
        self.jobs.extend(step.jobs);
        self.renders.extend(step.renders);
        if let Some(navigation) = step.update.navigation {
            self.navigations.push(navigation);
        }
        if let Some(dialog) = step.update.dialog {
            self.dialog = Some(dialog);
        }
    }

    /// Runs and lands every job not held (and the renders), until none is
    /// left.
    fn settle(&mut self) {
        loop {
            if let Some(i) = self
                .jobs
                .iter()
                .position(|j| !self.held.contains(&j.kind()))
            {
                let job = self.jobs.remove(i).expect("queued");
                let done = job.run();
                self.send(Message::Landed(done));
                continue;
            }
            let Some(render) = self.renders.pop_front() else {
                return;
            };
            self.send(rendered(render.run()));
        }
    }

    /// Jobs of `kind` wait.
    fn hold(&mut self, kind: JobKind) {
        self.held.insert(kind);
    }

    /// Lets `kind` run again, and settles.
    fn release(&mut self, kind: JobKind) {
        self.held.remove(&kind);
        self.settle();
    }

    /// The open dialog.
    fn dialog(&self) -> &Dialog {
        &self.dialog.as_ref().expect("a dialog is open").dialog
    }

    /// Answers the open dialog.
    fn answer(&mut self, result: DialogResult) {
        let dialog = self.dialog.take().expect("a dialog is open");
        self.send((dialog.on_result)(result));
    }

    fn ui(&self) -> Simulator<'_, Message> {
        Simulator::with_size(settings(), self.size, self.screen.view())
    }

    /// What clicking the `n`-th `label` reports, not fed back.
    fn press_nth(&self, label: &str, n: usize) -> Vec<Message> {
        let mut ui = self.ui();
        ui.click(nth(label, n))
            .unwrap_or_else(|e| panic!("{label} #{n}: {e:?}"));
        ui.into_messages().collect()
    }

    /// What clicking `label` reports, not fed back, the pointer's
    /// entering a card (its hover) left out: whether the click tapped
    /// anything.
    fn press(&self, label: &str) -> Vec<Message> {
        let mut messages = self.press_nth(label, 0);
        messages.retain(|m| !matches!(m, Message::Media(media_section::Message::Hover(..))));
        messages
    }

    fn feed(&mut self, messages: Vec<Message>) {
        for m in messages {
            self.send(m);
        }
    }

    fn click_nth(&mut self, label: &str, n: usize) {
        let messages = self.press_nth(label, n);
        assert!(!messages.is_empty(), "{label} #{n} took the click");
        self.feed(messages);
    }

    fn click(&mut self, label: &str) {
        self.click_nth(label, 0);
    }

    fn find(&self, label: &str) -> Option<Rectangle> {
        self.ui().find(nth(label, 0)).ok().map(|t| t.bounds())
    }

    fn shows(&self, label: &str) -> bool {
        self.find(label).is_some()
    }

    fn count(&self, label: &str) -> usize {
        let mut ui = self.ui();
        (0..)
            .take_while(|&n| ui.find(nth(label, n)).is_ok())
            .count()
    }

    /// Opens the editor, as a tap on Edit does.
    fn edit(&mut self) {
        self.click("Edit");
        self.settle();
        assert!(self.screen.editing(), "the editor opened");
    }

    /// What typing `text` into the field `id` reports (nothing when the
    /// field is frozen).
    fn typing(&self, id: widget::Id, text: &str) -> Vec<Message> {
        let mut ui = self.ui();
        ui.click(id).expect("the field");
        let _ = ui.typewrite(text);
        ui.into_messages().collect()
    }

    /// Drops `paths` at `at`, as the OS does: one event per file, each
    /// after a move to the pointer (macOS's event loop reads it there, see
    /// `visible_drop_target`).
    fn drop_at(&mut self, at: Point, paths: &[&str]) {
        let messages: Vec<Message> = {
            let mut ui = self.ui();
            ui.point_at(at);
            let moved = || IcedEvent::Mouse(iced::mouse::Event::CursorMoved { position: at });
            let mut events = Vec::new();
            for p in paths {
                events.push(moved());
                events.push(IcedEvent::Window(window::Event::FileHovered(
                    PathBuf::from(p),
                )));
            }
            for p in paths {
                events.push(moved());
                events.push(IcedEvent::Window(window::Event::FileDropped(
                    PathBuf::from(p),
                )));
            }
            events.push(IcedEvent::Window(window::Event::RedrawRequested(
                iced::time::Instant::now(),
            )));
            let _ = ui.simulate(events);
            ui.into_messages().collect()
        };
        self.feed(messages);
    }

    fn built(&self) -> Vec<FakePlayerHandle> {
        self.players.built()
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        // The page leaves: its clean-up runs.
        if !std::thread::panicking() {
            self.screen.dispose(&self.services);
        }
    }
}

// ------------------------------------------------------------ the layout

// technique_detail_layout_test: 'viewer with body + media lays out without
// overflow', and 'view mode with clips: Examples shown but play-only'.
#[test]
fn the_viewer_shows_the_fields_and_play_only_examples() {
    let media = vec![
        TechniqueMedia {
            kind: vocara_model::models::technique_media::TechniqueMediaKind::Audio,
            ..example("m1", "/tmp/a.m4a")
        },
        TechniqueMedia {
            kind: vocara_model::models::technique_media::TechniqueMediaKind::Video,
            ..example("m2", "/tmp/b.mp4")
        },
    ];
    let mut h = Harness::loaded(Setup::new(full(media)));
    h.size = Size::new(1200.0, 900.0);
    assert!(h.shows("Twang"), "the header names it");
    assert!(h.shows("Examples"));
    assert!(h.shows("a.m4a") && h.shows("b.mp4"));
    assert!(h.shows("Edge") && h.shows("EVT") && h.shows("Voice quality"));
    assert!(h.shows("Bright carrying quality."));
    assert!(h.shows("Acoustic signature in Vocara"));
    // The block shows, but with no add/drop zone (read-only).
    assert!(!h.shows(ADD_FIRST));
    assert_eq!(h.count(&glyph(Icon::Pencil)), 0, "no rename");
    // The audio example's player opens now; the video's waits for its play.
    assert_eq!(h.built().len(), 1);
}

// technique_detail_layout_test: 'empty technique: view shows every field
// with placeholders'.
#[test]
fn an_empty_technique_shows_every_field_with_a_placeholder() {
    let h = Harness::loaded(Setup::new(twang(ID, vec![])));
    // Read view: Edit/Delete in the header, no Cancel/Save.
    assert!(h.shows("Edit"));
    assert!(h.shows(DELETE_TIP));
    assert!(!h.shows("Cancel"));
    assert!(!h.shows("Save"));
    // Every field stays visible, with a placeholder a user reads, not
    // "Empty content". The Examples label shows too, but with no add/drop
    // zone.
    assert!(h.shows("Examples"));
    assert!(!h.shows(ADD_FIRST));
    assert_eq!(h.count("Empty content"), 0);
    // Summary, description, cues, exercises, and the acoustic signature.
    assert_eq!(h.count("Not written yet"), 5);
    // Aliases and tags.
    assert_eq!(h.count("None"), 2);
    assert_eq!(h.count("No examples yet"), 1);
}

// The acoustic signature's placeholder read "RING" and "tilt", where the
// app writes "Ring" and "Tilt" (the Timbre tab, the technique's own
// analysis).
#[test]
fn the_acoustic_signature_placeholder_names_ring_as_the_app_does() {
    assert_eq!(ACOUSTIC_HINT, "How it reads in Ring, Tilt, CPP, formants");
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    let form = h.screen.form.as_deref().expect("the form");
    assert!(form.acoustic.text().is_empty(), "the placeholder shows");
}

// The list fields' labels read "comma separated": a compound modifier,
// written hyphenated (as Apple's style guide writes it).
#[test]
fn the_list_fields_say_comma_separated_with_a_hyphen() {
    assert_eq!(ALIASES_LABEL, "Aliases (comma-separated)");
    assert_eq!(TAGS_LABEL, "Tags (comma-separated)");
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    assert!(h.shows(ALIASES_LABEL) && h.shows(TAGS_LABEL));
}

// technique_detail_layout_test: 'a failed load shows the error state, not
// an endless spinner'. Regression: the screen watches only the view model,
// and the load's failure path notified nothing but the (unwatched) command —
// the spinner, keyed on load.running, was never rebuilt away.
#[test]
fn a_failed_load_shows_the_error_state_not_an_endless_spinner() {
    let setup = Setup::new(twang(ID, vec![]));
    setup.repo.st().unreadable = true;
    let mut h = Harness::new(setup);
    h.hold(JobKind::Load);
    h.settle();
    assert!(h.vm().load().running(), "the spinner shows");
    assert!(!h.shows(NOT_LOADED));
    assert!(!h.shows("Edit"));
    assert!(h.shows(TITLE));

    // The read fails only once the screen is up and showing the spinner.
    h.release(JobKind::Load);
    assert!(h.vm().load().error());
    assert!(h.shows(NOT_LOADED));
    assert!(!h.shows("Edit") && !h.shows(DELETE_TIP), "nothing to edit");
}

// technique_detail_layout_test: 'tapping Edit opens the form with
// Cancel/Save in header'.
#[test]
fn edit_opens_the_form_with_cancel_and_save_in_the_header() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    assert!(h.shows("Back"));
    h.edit();
    // Edit mode shows the "Edit technique" title and drops the back chevron
    // — Cancel/Save are the exits.
    assert!(h.shows(EDIT_TITLE));
    assert!(!h.shows("Back"));
    assert!(h.shows("Cancel"));
    assert!(h.shows("Save"));
    assert!(!h.shows(DELETE_TIP));
    // Media is addable while editing too.
    assert!(h.shows("Examples"));
    assert!(h.shows(ADD_FIRST));
    assert!(h.shows("Name"));
    assert_eq!(h.screen.form().map(EditForm::name), Some("Twang"));
}

// The header's buttons trade places as it switches modes (the read view's
// trash where Save was), and each takes no click that would be the second
// of the double click that switched it: a double click on Save, its clicks
// 400 or 450 ms apart, asked to delete the technique it had just saved.
// Once a run of clicks would be over (`last_press::RUN_PAUSE` from the first,
// the frame after the one at which it is drawn), a click there is meant.
#[test]
fn a_double_click_on_save_does_not_reach_the_trash_that_takes_its_place() {
    let settle = confirm_dialog::settle();
    let ms = Duration::from_millis;
    // What the second click, `after` the first, left.
    let double_click = |after: Duration| {
        let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
        h.edit();
        let save = h.find("Save").expect("Save").center();
        let mut clicks = PressedAt::new(&h, save);
        let saved = clicks.click(&h, Duration::ZERO);
        assert!(matches!(saved[..], [Message::Save]), "{saved:?}");
        h.feed(saved);
        h.settle();
        assert!(!h.screen.editing(), "saved, back in the read view");
        let trash = h.find(DELETE_TIP).expect("the trash");
        assert!(
            trash.x <= save.x && save.x <= trash.x + trash.width,
            "the trash under the pointer: {trash:?}, {save:?}"
        );
        clicks.drawn(&h, ms(40), after);
        let second = clicks.click(&h, after);
        h.feed(second);
        h.settle();
        h
    };
    for after in [ms(80), settle * 4 / 5, settle - ms(1), settle + ms(40)] {
        let h = double_click(after);
        assert!(h.dialog.is_none(), "no Delete dialog {after:?} after");
        assert!(!h.screen.editing());
    }
    let h = double_click(last_press::RUN_PAUSE + ms(17));
    assert!(
        matches!(h.dialog(), Dialog::Confirm(d) if d.title == "Delete \u{201c}Twang\u{201d}?"),
        "a click after a pause is meant"
    );
}

// Clicks on Save one after another, however many, only save: the third,
// 300 ms or more after the second, asked to delete the technique, and so did
// the third of slower ones, 0.4 s apart or more. Those a second apart are
// clicks on what is there: the second is the trash's, which asks.
#[test]
fn a_run_of_clicks_on_save_does_not_reach_the_trash_that_takes_its_place() {
    let ms = Duration::from_millis;
    // Which of clicks on Save, `apart`, asked to delete.
    let asked = |apart: Duration| {
        let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
        h.edit();
        let save = h.find("Save").expect("Save").center();
        let mut clicks = PressedAt::new(&h, save);
        (1..=5).find(|n| {
            let at = apart * (n - 1);
            if *n > 1 {
                clicks.drawn(&h, at - apart + ms(40), at);
            }
            let sent = clicks.click(&h, at);
            h.feed(sent);
            h.settle();
            h.dialog.is_some()
        })
    };
    for apart in [300, 330, 360, 400, 450, 500, 700, 950].map(ms) {
        assert_eq!(asked(apart), None, "{apart:?} apart");
    }
    let paused = last_press::RUN_PAUSE + ms(40);
    assert_eq!(asked(paused), Some(2), "{paused:?} apart");
}

// The hand drifts on a trackpad: a double click on Save whose second click
// came down 13 to 18 px from the first, still on the trash, asked to delete
// what it had just saved every time. A click on the button beside, however
// soon, is meant.
#[test]
fn a_double_click_on_save_that_drifts_does_not_reach_the_trash_either() {
    let ms = Duration::from_millis;
    let trash = Harness::loaded(Setup::new(twang(ID, vec![])))
        .find(DELETE_TIP)
        .expect("the trash");
    // Saves by a click on Save over the trash's left edge, then clicks
    // `drift` to the right 250 ms later.
    let first = Point::new(trash.x + 4.0, trash.center_y());
    let double_click = |drift: f32| {
        let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
        h.edit();
        let mut clicks = PressedAt::new(&h, first);
        let saved = clicks.click(&h, Duration::ZERO);
        assert!(matches!(saved[..], [Message::Save]), "{saved:?}");
        h.feed(saved);
        h.settle();
        clicks.drawn(&h, ms(40), ms(250));
        clicks.window.point_at(first + Vector::new(drift, 0.0));
        let second = clicks.click(&h, ms(250));
        h.feed(second);
        h.settle();
        h
    };
    for drift in [13.0, 15.0, 18.0] {
        assert!(trash.contains(first + Vector::new(drift, 0.0)));
        let h = double_click(drift);
        assert!(h.dialog.is_none(), "no Delete dialog, {drift} px on");
        assert!(!h.screen.editing(), "{drift} px on");
    }
    let edit = Harness::loaded(Setup::new(twang(ID, vec![])))
        .find("Edit")
        .expect("Edit");
    assert!(
        double_click(edit.center_x() - first.x).screen.editing(),
        "Edit is meant"
    );
}

// The other way: a double click on Edit opened the editor, and its second
// click came down on Cancel, which took Edit's place, and left it.
#[test]
fn a_double_click_on_edit_does_not_reach_the_cancel_that_takes_its_place() {
    let settle = confirm_dialog::settle();
    let ms = Duration::from_millis;
    // Between Cancel's label and Edit's: on both buttons.
    let cancel = {
        let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
        h.edit();
        h.find("Cancel").expect("Cancel")
    };
    // What the second click, `after` the first, left.
    let double_click = |after: Duration| {
        let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
        let label = h.find("Edit").expect("Edit");
        let at = (cancel.x + cancel.width + label.x) / 2.0;
        assert!(label.x - at < 8.0, "{cancel:?} {label:?}");
        let edit = Point::new(at, label.center_y());
        let mut clicks = PressedAt::new(&h, edit);
        let opened = clicks.click(&h, Duration::ZERO);
        assert!(!opened.is_empty(), "Edit took the click");
        h.feed(opened);
        h.settle();
        assert!(h.screen.editing(), "the editor opened");
        clicks.drawn(&h, ms(40), after);
        let second = clicks.click(&h, after);
        h.feed(second);
        h.settle();
        h
    };
    for after in [ms(80), settle * 4 / 5, settle - ms(1)] {
        assert!(double_click(after).screen.editing(), "{after:?} after");
    }
    // Once it has settled, a click there is meant.
    assert!(
        !double_click(ms(40) + settle + ms(17)).screen.editing(),
        "a click once it has settled is meant"
    );
}

// Re-record comes up where Stop was: clicks on Stop one after another recorded
// over the take they had just ended, by the second or the third. One after a
// pause is meant.
#[test]
fn a_run_of_clicks_on_stop_does_not_record_over_the_take() {
    let ms = Duration::from_millis;
    // Recording, the page scrolled by `down`, the first click coming down on
    // Stop: which of four `apart` began a take again.
    let recorded = |apart: Duration, down: f32| {
        let technique = Technique {
            description: "A line of cues.\n".repeat(60),
            ..two_examples()
        };
        let mut h = Harness::loaded(Setup::new(technique).analysis(Outcome::Fresh));
        h.click(analysis::RECORD_PRACTICE);
        h.settle();
        let stop = h.find(analysis::STOP).expect("Stop").center();
        let mut clicks = PressedAt::scrolled(&h, stop, down);
        (1..=4).find(|n| {
            let at = apart * (n - 1);
            if *n > 1 {
                clicks.drawn(&h, at - apart + ms(40), at);
            }
            let sent = clicks.click(&h, at);
            assert!(!sent.is_empty() || *n > 1, "on Stop");
            h.feed(sent);
            h.settle();
            if *n == 1 {
                let again = h.find(analysis::RE_RECORD).expect("Re-record");
                assert!(again.expand(8.0).contains(stop), "{again:?}, {stop:?}");
            }
            assert!(h.vm().practice_analysis().is_some(), "the take is kept");
            h.vm().is_recording_practice()
        })
    };
    for down in [0.0, 150.0] {
        for apart in [100, 400, 950].map(ms) {
            let again = recorded(apart, down);
            assert_eq!(again, None, "{apart:?} apart, scrolled by {down}");
        }
        let paused = last_press::RUN_PAUSE + ms(40);
        assert_eq!(recorded(paused, down), Some(2), "{paused:?}, {down}");
    }
}

// The page scrolled down, a double click on an example folded its analysis
// away and out again. A later click does.
#[test]
fn a_double_click_on_an_example_leaves_its_analysis_folded_however_scrolled() {
    let ms = Duration::from_millis;
    let technique = Technique {
        description: "A line of cues.\n".repeat(60),
        ..two_examples()
    };
    // Which example's analysis is open after two clicks on the first's name,
    // `after` one another, the page scrolled by `down`.
    let open = |after: Duration, down: f32| {
        let mut h = Harness::loaded(Setup::new(technique.clone()).analysis(Outcome::Fresh));
        assert_eq!(h.vm().expanded_example_id().as_deref(), Some("M0"));
        let name = h.find("Example 0").expect("the first").center();
        let mut clicks = PressedAt::scrolled(&h, name, down);
        let sent = clicks.click(&h, Duration::ZERO);
        h.feed(sent);
        h.settle();
        assert_eq!(h.vm().expanded_example_id(), None);
        clicks.drawn(&h, ms(40), after);
        let sent = clicks.click(&h, after);
        h.feed(sent);
        h.settle();
        h.vm().expanded_example_id()
    };
    for down in [0.0, 30.0, 110.0] {
        for after in [80, 300].map(ms) {
            assert_eq!(open(after, down), None, "{after:?}, scrolled by {down}");
        }
        let later = open(ms(1000), down);
        assert_eq!(later.as_deref(), Some("M0"), "scrolled by {down}");
    }
}

/// Clicks on the page at one point, on a window that keeps the page's
/// widget state from frame to frame as the app's does, timed from when the
/// first came: each press taken in by the app's root (`last_press`).
struct PressedAt {
    window: Frames,
    t0: iced::time::Instant,
}

impl PressedAt {
    fn new(h: &Harness, at: Point) -> Self {
        Self::scrolled(h, at, 0.0)
    }

    /// [`PressedAt::new`], the page scrolled by `down`: at what lies at `at`
    /// before.
    fn scrolled(h: &Harness, at: Point, down: f32) -> Self {
        // None of an earlier test's clicks on this thread.
        last_press::forget();
        let t0 = iced::time::Instant::now();
        let mut window = Frames::new(Size::new(TALL.width, 900.0));
        window.point_at(at - Vector::new(0.0, down));
        let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -down };
        let wheel = IcedEvent::Mouse(mouse::Event::WheelScrolled { delta });
        // Drawn long before.
        let _ = window.frame(
            track(h.screen.view()),
            &[wheel],
            t0 - Duration::from_secs(5),
        );
        Self { window, t0 }
    }

    /// The page drawn from `from` after the first click, each frame it
    /// asks for as the window would draw it, until just before `until`.
    fn drawn(&mut self, h: &Harness, from: Duration, until: Duration) {
        let until = self.t0 + until - Duration::from_millis(1);
        let _ = self
            .window
            .drawn(|| track(h.screen.view()), self.t0 + from, until);
    }

    /// A click `after` the first: what it published.
    fn click(&mut self, h: &Harness, after: Duration) -> Vec<Message> {
        use iced::mouse::{Button, Event as Mouse};
        let at = self.t0 + after;
        let click = [
            IcedEvent::Mouse(Mouse::ButtonPressed(Button::Left)),
            IcedEvent::Mouse(Mouse::ButtonReleased(Button::Left)),
        ];
        let (_, messages) = handled_at(at, || {
            self.window
                .frame_messages(track(h.screen.view()), &click, at)
        });
        messages
            .into_iter()
            .filter(|m| !matches!(m, Message::Media(media_section::Message::Hover(..))))
            .collect()
    }
}

/// How far the page has scrolled.
#[derive(Default)]
struct Scrolled(f32);

impl iced::advanced::widget::Operation for Scrolled {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _: Option<&widget::Id>,
        _: Rectangle,
        _: Rectangle,
        translation: Vector,
        _: &mut dyn iced::advanced::widget::operation::Scrollable,
    ) {
        self.0 = self.0.max(translation.y);
    }
}

// With three lines in the two-line Summary, the wheel over it moved nothing
// any more once they had scrolled, and a scroll of the page stopped at it as
// it slid under the pointer.
#[test]
fn the_wheel_scrolls_the_page_over_and_past_the_prose_fields() {
    let mut technique = twang(ID, vec![]);
    technique.summary = "one\ntwo\nthree".into();
    technique.description = ["a line"; 12].join("\n");
    let mut h = Harness::loaded(Setup::new(technique));
    h.size = Size::new(1200.0, 640.0);
    h.edit();
    let summary = h.find("Summary").expect("its caption");
    let over = Point::new(summary.x + 40.0, summary.y + summary.height + 20.0);
    let t0 = iced::time::Instant::now();
    let mut window = Frames::new(h.size);
    window.point_at(over);
    window.frame(h.screen.view(), &[], t0);
    // One notch of a wheel down: whether a field took it, and how far the
    // page has scrolled since.
    let mut notch = |window: &mut Frames, at: iced::time::Instant| {
        let wheel = IcedEvent::Mouse(mouse::Event::WheelScrolled {
            delta: mouse::ScrollDelta::Lines { x: 0.0, y: -1.0 },
        });
        let (_, messages) = handled_at(at, || window.frame_messages(h.screen.view(), &[wheel], at));
        let taken = messages
            .iter()
            .any(|m| matches!(m, Message::Prose(_, text_editor::Action::Scroll { .. })));
        h.feed(messages);
        let mut page = Scrolled::default();
        window.operate(h.screen.view(), &mut page);
        (taken, page.0)
    };
    let ms = Duration::from_millis;
    // Its third line first, then the page, field after field: Description,
    // whose text overflows too, comes under the pointer.
    assert_eq!(notch(&mut window, t0), (true, 0.0));
    for n in 1..=8u8 {
        let to = 40.0 * f32::from(n);
        let at = t0 + ms(100) * u32::from(n);
        assert_eq!(notch(&mut window, at), (false, to));
    }
}

/// The page read to its end, Edit opened the form scrolled as far, "Name"
/// half under the title bar, and Cancel led back to a page near its top. The
/// form opens at its top, every time, and Cancel and Save lead back to where
/// the page was read.
#[test]
fn edit_opens_at_the_top_and_leads_back_to_where_the_page_was_read() {
    let mut technique = twang(ID, vec![]);
    technique.description = ["a line"; 90].join("\n");
    let mut h = Harness::loaded(Setup::new(technique));
    h.size = Size::new(1200.0, 640.0);
    let t0 = iced::time::Instant::now();
    let mut window = Frames::new(h.size);
    window.point_at(Point::new(20.0, 400.0));
    let down = |window: &mut Frames, h: &Harness, by: f32| {
        let delta = mouse::ScrollDelta::Pixels { x: 0.0, y: -by };
        let wheel = IcedEvent::Mouse(mouse::Event::WheelScrolled { delta });
        window.frame(h.screen.view(), &[wheel], t0);
    };
    let at = |window: &mut Frames, h: &Harness| {
        window.frame(h.screen.view(), &[], t0);
        let mut page = Scrolled::default();
        window.operate(h.screen.view(), &mut page);
        page.0
    };
    down(&mut window, &h, 1100.0);
    assert_eq!(at(&mut window, &h), 1100.0);
    for leave in [Message::Cancel, Message::Save] {
        h.edit();
        assert_eq!(at(&mut window, &h), 0.0, "the form, before {leave:?}");
        down(&mut window, &h, 200.0);
        assert!(at(&mut window, &h) > 0.0, "the form scrolls");
        h.send(leave.clone());
        h.settle();
        assert!(!h.screen.editing(), "{leave:?}");
        assert_eq!(at(&mut window, &h), 1100.0, "after {leave:?}");
    }
}

// technique_detail_layout_test: 'dropping only unsupported files reports
// the skip'. Regression guard: the drop zone used to filter unsupported
// files out BEFORE calling the view model, so a drop of only unsupported
// files did nothing at all — no import, and the notice the view model
// already had for exactly this case was unreachable.
#[test]
fn dropping_only_unsupported_files_reports_the_skip() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    // On the zone itself: a drop is taken only where it can be seen.
    let zone = h.find(ADD_FIRST).expect("the add zone").center();
    h.drop_at(zone, &["/tmp/notes.pdf"]);
    h.settle();
    assert!(h.vm().effective_media().is_empty());
    assert_eq!(
        h.screen.snack(),
        Some("No supported audio or video files in the drop."),
        "a drop that imports nothing must say so"
    );
}

// A drop of two clips adds both. Split into a drop per file (see
// `drop_at`), the second came while the first imported, and the view model
// let it go without a word.
#[test]
fn a_drop_of_two_clips_adds_both() {
    let setup = Setup::new(twang(ID, vec![])).media(FakeMedia::sandbox());
    let mut h = Harness::loaded(setup);
    h.edit();
    let zone = h.find(ADD_FIRST).expect("the add zone").center();
    h.drop_at(zone, &["/tmp/a.wav", "/tmp/b.m4a"]);
    h.settle();
    let added: Vec<String> = h
        .vm()
        .effective_media()
        .iter()
        .map(|m| m.path.clone())
        .collect();
    assert_eq!(added, ["/sandbox/a.wav", "/sandbox/b.m4a"]);
}

// A drop in the editor beside the examples' zone went nowhere, without a
// word; the read view takes no drop at all.
#[test]
fn a_drop_beside_the_examples_zone_says_where_clips_go() {
    let setup = Setup::new(twang(ID, vec![])).media(FakeMedia::sandbox());
    let mut h = Harness::loaded(setup);
    let title = h.find("Twang").expect("the title").center();
    h.drop_at(title, &["/tmp/a.wav"]);
    assert_eq!(h.screen.snack(), None, "the read view takes no drop");
    h.edit();
    let title = h.find(EDIT_TITLE).expect("the editor's title").center();
    h.drop_at(title, &["/tmp/a.wav"]);
    assert_eq!(h.screen.snack(), Some(DROP_ON_EXAMPLES));
    h.settle();
    assert!(h.vm().effective_media().is_empty());
}

// technique_media_pool_guard_test: 'a lone clip refused for its size says
// so' — the refusal's words reach the snack bar.
#[test]
fn a_lone_clip_refused_for_its_size_says_so() {
    let mut media = FakeMedia::sandbox();
    media.refuse = Some("This file is larger than 2 GB.".into());
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])).media(media));
    h.edit();
    let zone = h.find(ADD_FIRST).expect("the add zone").center();
    h.drop_at(zone, &["/tmp/huge.wav"]);
    assert!(h.vm().importing_media());
    h.settle();
    assert!(h.vm().effective_media().is_empty());
    assert_eq!(h.screen.snack(), Some("This file is larger than 2 GB."));
}

// technique_detail_layout_test: 'view mode: header buttons hug the right
// edge'.
#[test]
fn the_header_buttons_hug_the_right_edge() {
    let mut h = Harness::loaded(Setup::new(full(vec![])));
    h.size = Size::new(1400.0, 900.0);
    assert!(h.shows("Twang"));
    assert_eq!(h.count("Edit"), 1);
    assert_eq!(h.count(DELETE_TIP), 1);
    // The action buttons sit flush right, not floating in the middle.
    let delete = h.find(DELETE_TIP).expect(DELETE_TIP);
    assert!(
        delete.x + delete.width > 1400.0 - 60.0,
        "Delete should hug the right edge: {delete:?}"
    );
}

// technique_detail_layout_test: 'an example can be exported, from the read
// view too'. A recorded example was reachable only by digging through the
// app's container, its file named by a hash.
#[test]
fn an_example_can_be_exported_from_the_read_view_too() {
    let dir = tempfile::tempdir().unwrap();
    let source = write_file(dir.path(), "take.wav", &[1, 2, 3, 4]);
    let dest = dir.path().join("out").join("exported.wav");
    std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
    let suggested = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let picked = dest.to_string_lossy().into_owned();
    let asked = suggested.clone();
    let setup = Setup::new(twang(
        ID,
        vec![TechniqueMedia {
            label: "Recording 1".into(),
            ..example("m1", &source)
        }],
    ));
    let exporter = AudioExporter::new(
        Arc::new(AudioFileService::new(Arc::new(
            LocalStorageService::with_root(dir.path().join("app")),
        ))),
        move |name| {
            asked.lock().unwrap().push(name.to_string());
            Ok(Some(picked.clone()))
        },
    )
    .with_finalizer(Arc::clone(&setup.finalizer));
    let mut h = Harness::loaded(setup.exporter(exporter));
    assert_eq!(h.count(&glyph(Icon::Download)), 1);

    h.click(&glyph(Icon::Download));
    h.settle();
    assert_eq!(*suggested.lock().unwrap(), ["Twang - Recording 1.wav"]);
    assert_eq!(std::fs::read(&dest).unwrap(), [1, 2, 3, 4]);
    assert_eq!(
        h.screen.snack(),
        Some(format!("Exported to {}", dest.display()).as_str())
    );
}

// technique_detail_layout_test: 'saving with the name cleared says so and
// keeps editing'. Save kept the old name and closed the editor as if the
// cleared one had been saved.
#[test]
fn saving_with_the_name_cleared_says_so_and_keeps_editing() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    h.send(Message::Field(LineField::Name, "  ".into()));
    h.click("Save");
    h.settle();
    assert_eq!(h.screen.snack(), Some(NAME_REQUIRED));
    assert!(h.shows(EDIT_TITLE));
    assert_eq!(h.vm().technique().unwrap().name, "Twang");
    assert_eq!(h.setup.repo.st().base_saves, 0);
}

/// Whether the Name field is marked as wrong: its reason under it (and in
/// the snack bar).
fn name_marked(h: &Harness, why: &str) -> bool {
    let form = h.screen.form().expect("the form");
    form.name_error.as_deref() == Some(why) && h.count(why) == 2
}

/// Saves, as a tap on Save does, and runs what it started until the page
/// lands the save's answer: the tasks it asked for.
fn save_and_land(h: &mut Harness) -> Task<Message> {
    let mut step = h.screen.handle(Message::Save);
    let mut task = std::mem::replace(&mut step.update.task, Task::none());
    h.absorb(step);
    while let Some(job) = h.jobs.pop_front() {
        let done = job.run();
        let mut step = h.screen.handle(Message::Landed(done));
        let landed = std::mem::replace(&mut step.update.task, Task::none());
        task = Task::batch([task, landed]);
        h.absorb(step);
    }
    task
}

/// [`save_and_land`] for a save the page refuses: where the keyboard goes.
fn refused_save(h: &mut Harness) -> Option<widget::Id> {
    let task = save_and_land(h);
    crate::ui::home::testing::focused_after(h.screen.view(), h.size, task)
}

// Saving with the Name field cleared only showed the toast: the keyboard
// left the field (Save's press took it) and nothing marked which field was
// wrong. Typing in it again clears the mark.
#[test]
fn saving_with_the_name_cleared_marks_the_name_field_and_focuses_it() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    h.send(Message::Field(LineField::Name, " ".into()));
    assert_eq!(refused_save(&mut h), Some(NAME_FIELD));
    assert_eq!(h.screen.snack(), Some(NAME_REQUIRED));
    assert!(name_marked(&h, NAME_REQUIRED));
    assert_eq!(h.setup.repo.st().base_saves, 0);
    h.send(Message::Field(LineField::Name, "Twang".into()));
    assert!(h.screen.form().expect("the form").name_error.is_none());
    assert_eq!(h.screen.snack(), None);
}

// Saved with no name, then with one that another technique has, the snack
// bar still said to give it a name, and after it had one.
#[test]
fn the_snack_bar_says_what_is_wrong_with_the_name_now() {
    let setup = Setup::new(twang(ID, vec![]));
    setup.repo.st().others = vec![Technique {
        name: "Belt".into(),
        ..twang("other", vec![])
    }];
    let mut h = Harness::loaded(setup);
    h.edit();
    let refused = |h: &mut Harness, name: &str, why: &str| {
        h.send(Message::Field(LineField::Name, name.into()));
        assert_eq!(h.screen.snack(), None, "of the last name");
        // However often it is pressed.
        for _ in 0..3 {
            let _ = refused_save(h);
            assert_eq!(h.screen.snacks.texts().collect::<Vec<_>>(), [why]);
        }
    };
    let taken = "A technique named \u{201c}Belt\u{201d} already exists.";
    refused(&mut h, " ", NAME_REQUIRED);
    refused(&mut h, "belt", taken);
    refused(&mut h, "", NAME_REQUIRED);

    // Nor does it outlast the form.
    h.click("Cancel");
    h.settle();
    h.answer(DialogResult::Confirmed(true));
    assert!(!h.screen.editing());
    assert_eq!(h.screen.snack(), None);
}

// Renamed to another technique's name ("twang voice " against "Twang
// voice": case and surrounding spaces aside), it saved, and the library
// showed two cards the picker could tell apart only by their tag line. It
// is refused as the empty name is: said, marked, focused, nothing saved.
#[test]
fn renaming_to_another_techniques_name_is_refused_and_says_why() {
    let setup = Setup::new(twang(ID, vec![]));
    setup.repo.st().others = vec![Technique {
        name: "Twang voice".into(),
        ..twang("other", vec![])
    }];
    let mut h = Harness::loaded(setup);
    h.edit();
    h.send(Message::Field(LineField::Name, " twang voice ".into()));
    assert_eq!(refused_save(&mut h), Some(NAME_FIELD));
    // Which technique it is: its own name, not what was typed.
    let why = "A technique named \u{201c}Twang voice\u{201d} already exists.";
    assert_eq!(h.screen.snack(), Some(why));
    assert!(name_marked(&h, why));
    assert!(h.screen.editing(), "kept editing");
    assert_eq!(h.setup.repo.st().base_saves, 0, "nothing saved");
    assert_eq!(h.vm().technique().unwrap().name, "Twang");

    // Another name saves.
    h.send(Message::Field(LineField::Name, "Twang, bright".into()));
    let _ = save_and_land(&mut h);
    assert!(!h.screen.editing());
    assert_eq!(h.setup.repo.technique().name, "Twang, bright");
}

// Two techniques can already share a name (each made on its own device,
// then synced): an edit that keeps the name is no rename and saves.
#[test]
fn an_edit_that_keeps_a_shared_name_saves() {
    let setup = Setup::new(twang(ID, vec![]));
    setup.repo.st().others = vec![twang("synced", vec![])];
    let mut h = Harness::loaded(setup);
    h.edit();
    h.send(Message::Field(LineField::Aliases, "Edge".into()));
    let _ = save_and_land(&mut h);
    assert!(!h.screen.editing(), "saved");
    assert_eq!(h.setup.repo.st().base_saves, 1);
}

// A stored name with surrounding spaces ("belt ", synced from another
// device) comes back trimmed from the form: compared exactly, keeping it
// read as a rename to "belt", which "Belt" refused, so no edit to it could
// be saved.
#[test]
fn an_edit_that_keeps_a_name_but_its_spaces_is_no_rename_and_saves() {
    let setup = Setup::new(Technique {
        name: "belt ".into(),
        ..twang(ID, vec![])
    });
    setup.repo.st().others = vec![Technique {
        name: "Belt".into(),
        ..twang("other", vec![])
    }];
    let mut h = Harness::loaded(setup);
    h.edit();
    h.send(Message::Field(LineField::Aliases, "Edge".into()));
    let _ = save_and_land(&mut h);
    assert!(!h.screen.editing(), "saved");
    assert_eq!(h.screen.snack(), None);
    assert_eq!(h.setup.repo.st().base_saves, 1);
}

// Why Save refused the name came in under the field and moved every row
// below it 22 px down.
#[test]
fn a_refused_name_moves_no_row_of_the_edit_form() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    let rows = |h: &Harness| {
        ["Name", ALIASES_LABEL, TAGS_LABEL, "Summary"]
            .map(|label| h.ui().find(label).expect(label).bounds().y)
    };
    let before = rows(&h);
    h.send(Message::Field(LineField::Name, " ".into()));
    let _ = refused_save(&mut h);
    assert!(name_marked(&h, NAME_REQUIRED));
    assert_eq!(rows(&h), before);
}

/// Whether the edit form takes typing (its Name and Summary fields).
fn fields_enabled(h: &Harness) -> bool {
    let name = !h.typing(LineField::Name.id(), "x").is_empty();
    let summary = !h.typing(ProseField::Summary.id(), "x").is_empty();
    assert_eq!(name, summary, "the form freezes as one");
    name
}

// technique_detail_layout_test: 'Save and Cancel are disabled while the
// save is in flight'.
#[test]
fn save_and_cancel_are_disabled_while_the_save_is_in_flight() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    assert!(!h.press("Save").is_empty(), "Save is live");
    assert!(!h.press("Cancel").is_empty(), "Cancel is live");
    assert!(fields_enabled(&h));

    // Start a save; the repository write is held so it stays in flight.
    h.hold(JobKind::Commit);
    h.click("Save");
    h.settle();
    assert!(h.vm().saving());
    assert!(h.press("Save").is_empty(), "no double commit");
    assert!(
        h.press("Cancel").is_empty(),
        "Cancel -> Discard would delete files the commit references"
    );
    // The FORM freezes too: text typed during the commit would be thrown
    // away when the save lands and the screen drops out of edit mode.
    assert!(
        !fields_enabled(&h),
        "every field is frozen while it commits"
    );
    // A late Cancel (a tap already in flight) opens no discard dialog,
    // which would tear down the edit session mid-save.
    h.send(Message::Cancel);
    assert!(h.dialog.is_none());

    // Release the save: it completes, the screen leaves edit mode.
    h.release(JobKind::Commit);
    assert_eq!(h.setup.repo.st().base_saves, 1);
    assert!(!h.shows("Cancel"), "back in the read view");
    assert!(h.shows("Edit"));
}

/// The page over `setup`'s fakes, for the app to host (`through_the_app`),
/// and its first task.
pub(super) fn faked_page(
    services: &Services,
    setup: &Setup,
) -> (TechniqueDetailScreen, Task<Message>) {
    TechniqueDetailScreen::with_deps(setup.deps(), services, Arc::new(FakeMediaPlayers::new()))
}

// technique_detail_layout_test: 'Save while an example take records keeps
// Cancel and the form frozen until the take and the edits are committed'.
// Regression: Save stopped the take and awaited it with Cancel still live.
// Cancel → Discard in that window tore the form down, and the resuming Save
// then dereferenced the disposed controllers (or, with the dialog still open
// when the take landed, committed anyway). It waits now only for a take the
// disk failed under, which is read first.
#[test]
fn save_while_an_example_take_records_keeps_cancel_and_the_form_frozen() {
    let setup = Setup::new(twang(ID, vec![])).analysis(Outcome::Fresh);
    setup.recorder.st().clean = false;
    let mut h = Harness::loaded(setup);
    h.edit();
    h.send(Message::Field(LineField::Name, "Twang, revised".into()));
    h.click("Record an example");
    h.settle();
    assert!(h.vm().is_recording_example());

    let take = h.setup.recorder.st().path.clone().expect("its file");

    // Save: the take stops and its read is held.
    h.hold(JobKind::ValidateExample);
    h.click("Save");
    h.settle();
    assert!(!h.vm().is_recording_example(), "Save released the mic");
    assert!(h.vm().saving_example(), "the take is still being read");
    assert!(
        h.press("Cancel").is_empty(),
        "a Discard now would tear the form down under the save"
    );
    assert!(h.press("Save").is_empty());
    assert!(
        !fields_enabled(&h),
        "the edits were already read for this save"
    );
    h.send(Message::Cancel);
    assert!(h.dialog.is_none());

    // It is staged, then the commit: the take AND the typed edit persist,
    // and the editor closes.
    h.release(JobKind::ValidateExample);
    let stored = h.setup.repo.technique();
    assert_eq!(stored.name, "Twang, revised");
    assert_eq!(
        stored
            .media
            .iter()
            .map(|m| m.path.as_str())
            .collect::<Vec<_>>(),
        [take]
    );
    assert!(!h.shows("Cancel"), "back in the read view");
}

/// Records and stops an example in the editor: its file.
fn record_example(h: &mut Harness) -> PathBuf {
    h.click("Record an example");
    h.settle();
    let path = h.setup.recorder.st().path.clone().expect("its file");
    h.click("Stop");
    h.settle();
    path.into()
}

// A save a full disk stopped said only that it couldn't, and an example
// recorded in the edit was as good as lost: it says that the recording is
// safe and where, and tries again from there.
#[test]
fn a_save_that_fails_over_a_recorded_example_says_where_it_is_and_tries_again() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    let path = record_example(&mut h);
    let fail = |h: &mut Harness| {
        h.setup.repo.st().fail_next_save = true;
        h.click("Save");
        h.settle();
        let Dialog::Confirm(dialog) = h.dialog() else {
            panic!("told in a dialog");
        };
        assert_eq!(dialog.title, RECORDING_UNSAVED_TITLE);
        assert_eq!(
            dialog.body.as_deref(),
            Some(
                "Your disk may be full. The example you recorded is kept in Vocara’s library \
                 folder: free up some space, then try again."
            )
        );
        assert_eq!(dialog.confirm_label, TRY_AGAIN);
        assert_eq!(dialog.cancel_label, SHOW_IN_FINDER);
        assert_eq!(h.screen.snack(), None, "not both");
    };
    // Escape shows nothing and saves nothing: the editor is as it was.
    fail(&mut h);
    h.answer(DialogResult::Closed);
    assert_eq!(h.setup.repo.st().base_saves, 1);
    assert!(h.shows("Cancel") && path.exists());

    fail(&mut h);
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(!h.shows("Cancel"), "saved: back in the read view");
    let stored = h.setup.repo.technique();
    assert_eq!(PathBuf::from(&stored.media[0].path), path);

    // With no recording at stake, the toast.
    h.edit();
    h.send(Message::Field(LineField::Name, "Belt".into()));
    h.setup.repo.st().fail_next_save = true;
    h.click("Save");
    h.settle();
    let said = format!("{SAVE_FAILED} {SAVE_AGAIN}");
    assert_eq!(h.screen.snack(), Some(&*said));
    assert!(h.dialog.is_none());
}

// A take the disk failed under, which cannot be read back, was said to be in
// "a temporary folder": nobody finds that.
#[test]
fn a_recording_kept_but_not_staged_is_told_of_with_its_file_to_show() {
    let setup = Setup::new(twang(ID, vec![]));
    setup.recorder.st().clean = false;
    let mut h = Harness::loaded(setup);
    h.edit();
    h.click("Record an example");
    h.settle();
    let path = h.setup.recorder.st().path.clone().expect("its file");
    write_take(std::path::Path::new(&path));
    h.click("Stop");
    h.settle();
    let Dialog::Confirm(dialog) = h.dialog() else {
        panic!("told in a dialog");
    };
    assert_eq!(dialog.title, RECORDING_KEPT_TITLE);
    assert_eq!(dialog.body.as_deref(), Some(RECORDING_KEPT_BODY));
    assert_eq!(dialog.confirm_label, SHOW_IN_FINDER);
    assert_eq!(dialog.cancel_label, CLOSE);
    h.answer(DialogResult::Confirmed(false));
    assert!(std::path::Path::new(&path).exists());
    assert!(h.shows("Cancel"), "the editor goes on");
    h.send(Message::Field(LineField::Name, "Belt".into()));
    assert!(h.dialog.is_none(), "told once");
}

// The editor opens with its Name field focused, and the first Escape there
// only took the focus out of the field: a second was needed. As a sheet's
// Cancel answers Escape in its field, the first is the editor's Cancel,
// asking first over a change.
#[test]
fn escape_in_a_field_of_the_editor_is_its_cancel() {
    use iced::keyboard::{key::Named, Key};
    let escape_in = |h: &Harness, field: widget::Id| -> Vec<Message> {
        let mut ui = h.ui();
        ui.click(field).expect("the field");
        let _ = ui.tap_key(Key::Named(Named::Escape));
        ui.into_messages().collect()
    };
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    let messages = escape_in(&h, NAME_FIELD);
    assert!(
        messages.iter().any(|m| matches!(m, Message::Cancel)),
        "{messages:?}"
    );
    h.feed(messages);
    assert!(!h.screen.editing(), "nothing changed: closed at once");

    h.edit();
    h.send(Message::Field(LineField::Name, "Changed".into()));
    let messages = escape_in(&h, ProseField::Summary.id());
    h.feed(messages);
    assert!(
        matches!(h.dialog(), Dialog::Confirm(d) if d.title == DISCARD_TITLE),
        "a change: asks first"
    );
    assert!(h.screen.editing());
}

// The editor's Cancel: a clean form closes at once; a dirty one asks first,
// and "Keep editing" keeps it (technique_detail_journey_test's Cancel).
#[test]
fn cancel_asks_before_discarding_typed_edits() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    h.click("Cancel");
    assert!(h.dialog.is_none(), "nothing to lose: no prompt");
    assert!(!h.screen.editing());

    h.edit();
    h.send(Message::Field(LineField::Name, "Should Not Persist".into()));
    h.click("Cancel");
    assert!(
        matches!(h.dialog(), Dialog::Confirm(d) if d.title == DISCARD_TITLE
        && d.confirm_label == "Discard" && d.cancel_label == "Keep editing")
    );
    h.answer(DialogResult::Confirmed(false));
    assert!(h.screen.editing(), "kept editing");
    h.click("Cancel");
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(!h.screen.editing());
    assert_eq!(h.vm().technique().unwrap().name, "Twang");
    assert_eq!(h.setup.repo.st().base_saves, 0);
}

// "Keep editing" gives the keyboard back to the field that had it
// (`app/tests/keyboard_back.rs`): the press on Cancel had taken it, and
// typing after the dialog went nowhere. In a window that has drawn the form
// anew since, as each here is, and as after a quit asked from Settings over
// it, to the field last typed in; before any was, to the Name field, as the
// form opened. The app's own question (a Back, a quit: `through_the_app.rs`)
// answers the same way, through `keep_editing`.
#[test]
fn keep_editing_in_a_form_drawn_anew_goes_on_in_the_field_last_typed_in() {
    use crate::ui::core::widgets::text_field::editor::{Action, Edit};
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    let keep = |h: &mut Harness| {
        let request = h.dialog.take().expect("the unsaved-changes dialog");
        let mut step = h
            .screen
            .handle((request.on_result)(DialogResult::Confirmed(false)));
        let task = std::mem::replace(&mut step.update.task, Task::none());
        h.absorb(step);
        crate::ui::home::testing::focused_after(h.screen.view(), h.size, task)
    };
    h.edit();
    h.send(Message::Prose(
        ProseField::Description,
        Action::Edit(Edit::Insert('x')),
    ));
    h.click("Cancel");
    assert_eq!(keep(&mut h), Some(ProseField::Description.id()));
    assert!(h.screen.editing(), "kept editing");
    // A line field typed in after it, then whatever would drop the page.
    h.send(Message::Field(LineField::Aliases, "Edge, Belt".into()));
    assert_eq!(h.screen.unsaved().len(), 1);
    let services = Services::detached(Arc::new(Library::in_memory()), AppEnvironment::Dev);
    let kept = h.screen.keep_editing(&services);
    assert_eq!(
        crate::ui::home::testing::focused_after(h.screen.view(), h.size, kept.task),
        Some(LineField::Aliases.id())
    );

    // A wheel over a field after typing in another takes no keyboard.
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.edit();
    h.send(Message::Field(LineField::Name, "Twang, edited".into()));
    h.send(Message::Prose(
        ProseField::Cues,
        Action::Scroll { lines: 1 },
    ));
    h.click("Cancel");
    assert_eq!(keep(&mut h), Some(NAME_FIELD));
}

// It said that it removes "its example clips" of a technique with none.
#[test]
fn delete_names_the_example_clips_there_are() {
    let clip = |id: &str| example(id, &format!("/pool/{id}.wav"));
    for (media, clips) in [
        (vec![clip("M1")], "clip"),
        (vec![clip("M1"), clip("M2")], "clips"),
    ] {
        let mut h = Harness::loaded(Setup::new(twang(ID, media)));
        h.click(DELETE_TIP);
        h.settle();
        let Dialog::Confirm(d) = h.dialog() else {
            panic!("a confirm dialog")
        };
        let body =
            format!("This removes the technique and its example {clips}. This cannot be undone.");
        assert_eq!(d.body, Some(body));
    }
}

// The read view's Delete: confirmed, it deletes and goes back to the
// library (deep_link_back_test's detail part: a deep-linked page falls back
// to the library); a failed one says so and stays.
#[test]
fn delete_confirms_then_goes_back_to_the_library() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.click(DELETE_TIP);
    // The markers that use it counted (none here), then the question.
    h.settle();
    let Dialog::Confirm(d) = h.dialog() else {
        panic!("a confirm dialog")
    };
    assert_eq!(d.title, "Delete \u{201c}Twang\u{201d}?");
    assert_eq!(
        d.body.as_deref(),
        Some("This removes the technique. This cannot be undone.")
    );
    h.answer(DialogResult::Confirmed(false));
    assert_eq!(h.setup.repo.st().deletes, 0);

    h.click(DELETE_TIP);
    h.settle();
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert_eq!(h.setup.repo.st().deletes, 1);
    assert_eq!(
        h.navigations,
        [Navigation::PopOrGo(Route::Techniques)],
        "back to the library"
    );
}

// The question waits for the marker count, so it no longer covered the
// trash button at once: a second press before the count landed asked a
// second time, and both confirmed went back two pages (the library too).
#[test]
fn delete_pressed_twice_before_the_count_lands_asks_once_and_goes_back_once() {
    let mut h = Harness::loaded(Setup::new(twang(ID, vec![])));
    h.hold(JobKind::CountMarkers);
    h.send(Message::Delete);
    h.send(Message::Delete);
    h.held.clear();
    let mut asked = 0;
    while let Some(job) = h.jobs.pop_front() {
        let done = job.run();
        h.send(Message::Landed(done));
        asked += usize::from(h.dialog.take().is_some());
    }
    assert_eq!(asked, 1);

    // Confirmed twice all the same: one delete, one way back.
    h.send(Message::DeleteConfirmed(true));
    h.send(Message::DeleteConfirmed(true));
    h.settle();
    assert_eq!(h.setup.repo.st().deletes, 1);
    assert_eq!(h.navigations, [Navigation::PopOrGo(Route::Techniques)]);
}

// --------------------------------------------------- the examples' identity

// technique_example_identity_test: 'two byte-identical examples open and
// select independently' — on the real repository, whose pool dedups the
// bytes: one file, two examples. Only the selected example's card shows
// the analysis.
#[test]
fn two_byte_identical_examples_open_and_select_independently() {
    let library = Library::in_memory();
    let repo = library.technique_repo.clone();
    let src = tempfile::tempdir().unwrap();
    let id = new_id();
    let ids = [new_id(), new_id()];
    let media = ids
        .iter()
        .enumerate()
        .map(|(i, mid)| TechniqueMedia {
            label: format!("Take {i}"),
            ..example(
                mid,
                &write_file(src.path(), &format!("take {i}.wav"), &[9, 9, 9]),
            )
        })
        .collect();
    repo.save_technique(&twang(&id, media)).unwrap();
    let setup = Setup::new(twang(&id, vec![]));
    let deps = TechniqueDetailDeps {
        repository: repo,
        ..setup.deps()
    };
    let mut h = Harness::with_deps(setup, deps);
    h.settle();
    let paths: HashSet<String> = h
        .vm()
        .technique()
        .unwrap()
        .media
        .iter()
        .map(|m| m.path.clone())
        .collect();
    assert_eq!(paths.len(), 1, "the pool dedups identical bytes");

    // Only the selected example shows its analysis (one dimension bar).
    assert_eq!(h.count("Spectrogram"), 1);
    assert_eq!(h.vm().reference_media().unwrap().id, ids[0]);

    // Expanding the second card selects IT, not the first sharing its file.
    let chevrons = h.count(&glyph(Icon::ChevronDown));
    h.click_nth(&glyph(Icon::ChevronDown), chevrons - 1);
    h.settle();
    assert_eq!(h.vm().reference_media().unwrap().id, ids[1]);
    assert_eq!(h.count("Spectrogram"), 1);
}

// ------------------------------------------------------ the example players

/// Dart's `_technique()` for the player tests: two audio examples, M0 and
/// M1, under a description long enough to scroll them far out of view.
fn two_examples() -> Technique {
    Technique {
        description: vec!["A long paragraph of cues."; 400].join("\n"),
        ..twang(
            ID,
            vec![
                TechniqueMedia {
                    label: "Example 0".into(),
                    ..example("M0", "/tmp/example-0.wav")
                },
                TechniqueMedia {
                    label: "Example 1".into(),
                    ..example("M1", "/tmp/example-1.wav")
                },
            ],
        )
    }
}

/// The placeholder `asset://` path the repository hydrates an example to
/// when its pooled bytes are missing on this device.
const MISSING: &str = "asset://01J00000000000000000000000";

// technique_example_player_test: 'scrolling the examples out of view keeps
// their players (playback does not stop or reset)'.
#[test]
fn scrolling_the_examples_out_of_view_keeps_their_players() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.size = Size::new(1200.0, 900.0);
    assert_eq!(h.built().len(), 2);
    {
        let mut ui = h.ui();
        ui.point_at(Point::new(600.0, 500.0));
        let wheel = |y| {
            IcedEvent::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Pixels { x: 0.0, y },
            })
        };
        let _ = ui.simulate([wheel(-6000.0), wheel(6000.0)]);
    }
    h.settle();
    assert_eq!(h.built().len(), 2, "no fresh player");
    assert!(!h.built().iter().any(FakePlayerHandle::disposed));
}

// technique_example_player_test: 'a clip whose file arrives in a reload
// gets its player'. The player read "not on this device" once, at mount:
// the same clip handed its real file by a reload kept saying so.
#[test]
fn a_clip_whose_file_arrives_in_a_reload_gets_its_player() {
    let technique = two_examples();
    let mut missing = technique.clone();
    missing.media[1].path = MISSING.into();
    let mut h = Harness::loaded(Setup::new(missing).analysis(Outcome::Nothing));
    h.size = Size::new(1200.0, 900.0);
    assert!(h.shows(Unplayable::Missing.message()));
    assert_eq!(h.built().len(), 1);

    // Its bytes arrived.
    h.setup.repo.st().technique = Some(technique);
    h.send(Message::RemoteApplied(remote(ID)));
    h.settle();
    assert!(!h.shows(Unplayable::Missing.message()));
    assert_eq!(h.built().len(), 2);
}

// technique_example_player_test: 'removing an earlier example keeps a later
// card's player'. Regression: the cards were unkeyed, so removing one
// handed every later card's slot to the next clip and rebuilt its player —
// the example playing below the removed one stopped.
#[test]
fn removing_an_earlier_example_keeps_a_later_cards_player() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.edit();
    let built = h.built();
    assert_eq!(built.len(), 2);

    // M0's trash (the header shows none while editing), then the prompt.
    h.click(&glyph(Icon::Trash2));
    let Dialog::Confirm(d) = h.dialog() else {
        panic!("a confirm dialog")
    };
    assert_eq!(d.title, "Remove this example?");
    assert_eq!(d.confirm_label, "Remove");
    assert_eq!(
        d.body.as_deref(),
        Some("It\u{2019}s removed from this technique when you save. Cancel the edit to keep it.")
    );
    h.answer(DialogResult::Confirmed(true));
    h.settle();

    assert_eq!(h.built().len(), 2, "M1 kept its player");
    assert!(built[0].disposed(), "only M0's went");
    assert!(!built[1].disposed());
    assert!(h.shows("Example 1") && !h.shows("Example 0"));
}

// technique_example_player_test: 'starting a practice take pauses every
// example player'. Regression: the examples play through the media player,
// not the engine, so the engine's echo canceller has no reference to
// subtract — a clip left playing on speakers was recorded into the take it
// was compared with.
#[test]
fn starting_a_practice_take_pauses_every_example_player() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.size = Size::new(1200.0, 1400.0);
    let built = h.built();
    assert_eq!(built.len(), 2);

    h.click(analysis::RECORD_PRACTICE);
    h.settle();
    assert!(h.vm().is_recording_practice());
    assert!(built.iter().all(|p| p.pauses() > 0));

    // Nor can one be started again until the take ends: paused only at the
    // arm, an example played on into the take.
    assert_eq!(h.count("Play"), 2);
    let pressed = h.press("Play");
    h.feed(pressed);
    h.settle();
    assert!(built.iter().all(|p| p.plays() == 0));
}

// ------------------------------------------------------ a pending start

// technique_pending_start_test: 'Save is disabled while an example
// recording start is pending'. Regression: Save looked live through the
// permission prompt, and a tap there toasted "Couldn't save" (the save
// refuses a pending start).
#[test]
fn save_is_disabled_while_an_example_recording_start_is_pending() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.edit();
    assert!(!h.press("Save").is_empty());

    h.hold(JobKind::StartRecording);
    h.click("Record an example");
    h.settle();
    assert!(h.press("Save").is_empty(), "Save waits for the start");

    h.setup.recorder.st().mode = StartMode::Resolve(MicRecordingStart::Invalidated);
    h.release(JobKind::StartRecording);
    assert!(!h.press("Save").is_empty());
}

// technique_pending_start_test: 'a pending example start reads as
// starting, not as saving'. Regression: the record row took its busy state
// from saving_example, which also covers a pending start, so through the
// permission prompt and the mic open it said "Saving example…" before
// anything was recorded.
#[test]
fn a_pending_example_start_reads_as_starting_not_as_saving() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.edit();
    h.hold(JobKind::StartRecording);
    h.click("Record an example");
    h.settle();
    assert!(!h.shows("Saving example…"));
    assert!(h.shows(STARTING));

    h.setup.recorder.st().mode = StartMode::Resolve(MicRecordingStart::Invalidated);
    h.release(JobKind::StartRecording);
    assert!(!h.shows(STARTING));
}

// The practice recorder reads "Starting the microphone…" (and takes no
// taps) while its start pends (technique_practice_failure_test's screen
// part).
#[test]
fn a_pending_practice_start_reads_as_starting() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.size = Size::new(1200.0, 1400.0);
    h.hold(JobKind::StartRecording);
    h.click(analysis::RECORD_PRACTICE);
    h.settle();
    assert!(h.shows(analysis::STARTING));
    assert!(!h.shows(analysis::RECORD_PRACTICE));
    assert!(h.press(analysis::STARTING).is_empty(), "no taps");
    h.release(JobKind::StartRecording);
    assert!(h.vm().is_recording_practice());
    assert!(h.shows(analysis::STOP));
}

// A failed start is said (`_record` / `_RecordRow._start` toasting the
// error the start returned).
#[test]
fn a_failed_start_says_why() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.size = Size::new(1200.0, 1400.0);
    h.setup.recorder.st().mode = StartMode::Resolve(MicRecordingStart::Failed(
        vocara_services::mic_recording_controller::MicRecordingFailure::FileCreateFailed,
    ));
    h.click(analysis::RECORD_PRACTICE);
    h.settle();
    assert_eq!(
        h.screen.snack(),
        Some("Couldn\u{2019}t create the recording file. Check your free disk space.")
    );
    assert!(h.shows(analysis::RECORD_PRACTICE), "ready for another try");
}

// ------------------------------------------------------ an update

// Record once an update installs, as on the song page: the relaunch's quit
// would stop the take seconds in, so it is not started at all, and the page
// says why.
#[test]
fn record_is_refused_while_an_update_installs() {
    use crate::ui::home::widgets::update_notice::testing::{image, release, updates};
    use vocara_services::self_update::Phase;
    let fake = updates(false);
    let (installed, installing) = std::sync::mpsc::channel();
    *fake.installer.held.lock().unwrap() = Some(installing);
    fake.updater.prepare();
    assert!(fake.updater.start(&release(Some(&image()))));
    fake.wait_for(&Phase::Installing);
    let refused = |record: &dyn Fn(&mut Harness)| {
        let mut h = Harness::loaded(Setup::new(two_examples()));
        h.size = Size::new(1200.0, 1400.0);
        h.screen.self_update = Arc::clone(&fake.updater);
        record(&mut h);
        h.settle();
        assert!(!h.vm().starting() && !h.vm().mic_live(), "nothing started");
        assert!(!h.setup.finalizer.has_active());
        assert_eq!(h.screen.snack(), Some(RECORD_AFTER_THE_UPDATE));
    };
    refused(&|h| h.click(analysis::RECORD_PRACTICE));
    refused(&|h| {
        h.edit();
        h.click("Record an example");
    });
    // The install goes on.
    drop(installed);
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Relaunching);
}

// A Record start holds an update from the press, as the song page's REC
// does: the take lists itself with the quit registry only once it arms, so
// an update's last look before its swap, landing in that window, saw no
// work, and the relaunch's quit cut the take short.
#[test]
fn a_record_start_holds_an_update_from_the_press_until_it_settles() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.size = Size::new(1200.0, 1400.0);
    let finalizer = Arc::clone(&h.setup.finalizer);
    assert!(!finalizer.has_active());
    h.hold(JobKind::StartRecording);
    h.click(analysis::RECORD_PRACTICE);
    h.settle();
    assert!(finalizer.has_active(), "the start counts from the press");
    // Armed, the take is listed by the real recorder itself (this fake one
    // lists nothing).
    h.release(JobKind::StartRecording);
    assert!(h.vm().is_recording_practice());
    assert!(!finalizer.has_active(), "the start let go");
    h.click(analysis::STOP);
    h.settle();

    // An example's start that throws is let go too.
    h.edit();
    h.hold(JobKind::StartRecording);
    h.setup.recorder.st().mode = StartMode::Throw;
    h.click("Record an example");
    h.settle();
    assert!(finalizer.has_active());
    // A quit meanwhile cancels the start, and waits for nothing.
    finalizer.finalize_all();
    assert!(!h.vm().starting(), "the quit cancelled the start");
    h.release(JobKind::StartRecording);
    assert!(!finalizer.has_active(), "the start let go");
}

// ------------------------------------------------------ a practice take

// technique_practice_take_test: 'Edit is refused while a practice take is
// recording or starting'. Regression: Edit stayed live during a practice
// take. The edit view has no practice Stop control, its Save refuses while
// the mic is hot (every attempt toasted "Couldn't save"), and Cancel's
// draft discard silently aborted the take — the user's only way out threw
// the take away.
#[test]
fn edit_is_refused_while_a_practice_take_is_recording_or_starting() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.size = Size::new(1200.0, 1400.0);
    assert!(!h.press("Edit").is_empty(), "Edit is live");

    h.click(analysis::RECORD_PRACTICE);
    h.settle();
    assert!(h.vm().is_recording_practice());
    assert!(
        h.press("Edit").is_empty(),
        "stop the take first: the editor has no practice controls"
    );
    h.send(Message::Edit);
    assert!(!h.shows(EDIT_TITLE));
    assert!(h.vm().is_recording_practice(), "the take is untouched");

    h.click(analysis::STOP);
    h.settle();
    assert!(!h.press("Edit").is_empty());

    // A start still pending behind its waits: the tap itself must still be
    // refused, or the take arms inside the editor with no Stop.
    h.setup.recorder.st().starting = true;
    h.send(Message::Edit);
    assert!(!h.shows(EDIT_TITLE));

    h.setup.recorder.st().starting = false;
    h.click("Edit");
    assert!(h.shows(EDIT_TITLE));
    assert_eq!(h.setup.repo.st().base_saves, 0);
}

// The analysis card in the read view: the subject switch, the recorder, and
// the gap table once a practice take has its analysis.
#[test]
fn a_practice_take_is_compared_against_the_reference() {
    let setup = Setup::new(two_examples()).analysis(Outcome::Fresh);
    let mut h = Harness::loaded(setup);
    h.size = Size::new(1200.0, 1600.0);
    assert!(h.vm().reference_analysis().is_some());
    assert!(h.press(analysis::YOUR_PRACTICE).is_empty(), "no take yet");

    h.click(analysis::RECORD_PRACTICE);
    h.settle();
    h.click(analysis::STOP);
    h.settle();
    assert!(h.vm().practice_analysis().is_some());
    assert!(h.shows(analysis::RE_RECORD));
    assert!(h.shows("You") && h.shows("Gap"));
    assert!(h.shows("Ring") && h.shows("Singer\u{2019}s formant"));

    h.click(analysis::YOUR_PRACTICE);
    assert_eq!(
        h.vm().analysis_subject(),
        crate::ui::technique_library::view_model::technique_detail_view_model::TechniqueAnalysisSubject::Practice
    );
    h.click(analysis::CLEAR);
    assert!(h.vm().practice_analysis().is_none());
    assert!(h.shows(analysis::RECORD_PRACTICE));
    assert!(!h.shows("Gap"));
}

// The page's dimension bar picks the view the box shows, and keeps it on
// the view model (it survives the panel moving between cards).
#[test]
fn the_dimension_bar_picks_the_view() {
    let setup = Setup::new(two_examples()).analysis(Outcome::Fresh);
    let mut h = Harness::loaded(setup);
    h.size = Size::new(1200.0, 1600.0);
    assert_eq!(h.vm().analysis_dim(), 0);
    h.click("LTAS");
    assert_eq!(h.vm().analysis_dim(), 5);
    h.click("Range");
    assert_eq!(h.vm().analysis_dim(), 8);
    h.click("Dynamics");
    assert_eq!(h.vm().analysis_dim(), 9);
}

// A recording notice (an input lost, a degraded device) is toasted once.
#[test]
fn a_recording_notice_is_toasted_once() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.size = Size::new(1200.0, 1400.0);
    h.click(analysis::RECORD_PRACTICE);
    h.settle();
    h.setup
        .recorder
        .st()
        .events
        .push(vocara_services::mic_recording_controller::MicEvent::InputDeviceLost);
    h.send(Message::Tick);
    h.settle();
    assert_eq!(
        h.screen.snack(),
        Some("Recording stopped: the input device was disconnected.")
    );
    assert!(h.vm().recording_notice().is_none(), "cleared once shown");
    let seq = h.screen.snacks.current_seq().expect("one showing");
    h.send(Message::SnackExpired(seq));
    assert_eq!(h.screen.snack(), None);
}

// A rename goes through the app's dialog stack and stages the caption.
#[test]
fn a_rename_stages_the_new_caption() {
    let mut h = Harness::loaded(Setup::new(two_examples()));
    h.edit();
    h.click(&glyph(Icon::Pencil));
    assert!(matches!(h.dialog(), Dialog::RenameExample(d) if d.text() == "Example 0"));
    h.answer(DialogResult::Text(Some("Belted".into())));
    assert!(h.shows("Belted"));
    assert!(h.vm().has_media_draft());
}

// ------------------------------------------------- the video's controls

/// An audio example (analyzed: a practice take can start) and a video.
fn audio_and_video() -> Technique {
    let mut technique = two_examples();
    technique.media[1] = TechniqueMedia {
        kind: vocara_model::models::technique_media::TechniqueMediaKind::Video,
        ..example("V", "/tmp/example.mp4")
    };
    technique
}

/// The video's message `m`, as the page gets it.
fn to_video(m: video::Message) -> Message {
    Message::Media(media_section::Message::Player(
        example_players::Message::Video(
            example_players::ExampleKey {
                id: "V".to_string(),
                unavailable: false,
                video: true,
            },
            m,
        ),
    ))
}

/// The video's messages among `sent` (every message must be one).
fn of_video(sent: &[Message]) -> Vec<video::Message> {
    sent.iter()
        .map(|m| match m {
            Message::Media(media_section::Message::Player(example_players::Message::Video(
                key,
                m,
            ))) if key.id == "V" => m.clone(),
            other => panic!("not the video's: {other:?}"),
        })
        .collect()
}

// What waits for the page to be quiet: `FinishedAnalyses::set_sounding`.
#[test]
fn the_page_sounds_while_an_example_plays() {
    let mut h = Harness::loaded(Setup::new(audio_and_video()));
    assert!(!h.screen.sounds());
    h.send(to_video(video::Message::Play));
    assert!(h.screen.sounds());
    h.screen.dispose(&h.services);
    assert!(!h.built().iter().any(|p| p.state().playing));
}

// The players closed as Back was pressed: the video's card shrank to its
// note, and the page under it jumped up as it slid out.
#[test]
fn the_page_slides_out_with_its_players_and_its_form_up() {
    let mut h = Harness::loaded(Setup::new(audio_and_video()));
    h.size = Size::new(1200.0, 1400.0);
    h.send(to_video(video::Message::Play));
    let at = iced::time::Instant::now();
    let picture = |h: &Harness| Picture::of(h.screen.view(), h.size, at);
    let playing = |h: &Harness| h.built().iter().any(|p| p.state().playing);
    let below = |h: &Harness| h.find("Summary").expect("under them");
    assert!(playing(&h));
    let summary = below(&h);

    h.screen.dispose(&h.services);
    assert!(!playing(&h), "its sound stops at once");
    assert!(!h.built().iter().any(FakePlayerHandle::disposed));
    assert_eq!(below(&h), summary, "nothing moves");
    h.screen.let_go();
    assert!(h.built().iter().all(FakePlayerHandle::disposed));

    // The editor, left with nothing typed: its form.
    let mut h = Harness::loaded(Setup::new(audio_and_video()));
    h.edit();
    let before = picture(&h);
    h.screen.dispose(&h.services);
    assert_eq!(before.unlike(&picture(&h)), None);
}

/// What a key none of the page's widgets takes sends.
fn tap(h: &Harness, key: iced::keyboard::Key) -> Vec<Message> {
    let mut ui = h.ui();
    let _ = ui.tap_key(key);
    ui.into_messages().collect()
}

#[test]
fn the_started_video_takes_the_pages_keys_and_its_fullscreen_covers_the_window() {
    use iced::keyboard::{key::Named, Key};
    let mut h = Harness::loaded(Setup::new(audio_and_video()));
    h.size = Size::new(1200.0, 1400.0);
    assert!(
        tap(&h, Key::Named(Named::Space)).is_empty(),
        "no controls yet"
    );
    h.send(to_video(video::Message::Play));
    let video = h.built().pop().expect("the video's player");
    assert_eq!(
        of_video(&tap(&h, Key::Named(Named::Space))),
        vec![video::Message::Key(Shortcut::PlayOrPause)]
    );
    // F: fullscreen, shown over the whole window.
    assert!(h.screen.overlay().is_none());
    let f = tap(&h, Key::Character("f".into()));
    assert_eq!(
        of_video(&f),
        vec![video::Message::Key(Shortcut::ToggleFullscreen)]
    );
    h.feed(f);
    let keys: Vec<Message> = {
        let overlay = h.screen.overlay().expect("in fullscreen");
        let mut ui = Simulator::with_size(settings(), h.size, overlay);
        let _ = ui.tap_key(Key::Named(Named::ArrowRight));
        let _ = ui.tap_key(Key::Named(Named::Escape));
        ui.into_messages().collect()
    };
    assert_eq!(
        of_video(&keys),
        vec![
            video::Message::Key(Shortcut::SeekBy(2_000)),
            video::Message::Key(Shortcut::ExitFullscreen),
        ]
    );
    h.feed(keys);
    assert_eq!(video.seeks(), vec![std::time::Duration::from_secs(2)]);
    assert!(h.screen.overlay().is_none());
    // A practice take takes the keyboard from the controls, for good.
    h.click(analysis::RECORD_PRACTICE);
    h.settle();
    assert!(h.vm().is_recording_practice());
    assert!(tap(&h, Key::Named(Named::Space)).is_empty());
}

// A description of a Hebrew line and a Latin one: each at the side it stood
// at in the form's field.
#[test]
fn each_line_of_a_description_stands_at_the_side_it_is_read_from() {
    use crate::ui::core::widgets::animated::testing::Frames;
    let mut window = Frames::new(Size::new(400.0, 100.0));
    let view: Element<'_, Message> = prose_section("Description", "צליל בהיר\nBright");
    window.frame(view, &[], std::time::Instant::now());
    let ink = |top: f32| {
        let side = |from: f32, to: f32| {
            window.ink(Point::new(from, top), Point::new(to, top + PROSE_LINE)) > 0x60
        };
        (side(0.0, 40.0), side(360.0, 400.0))
    };
    // Under the heading, 18 px, and the gap after it.
    let first = 18.0 + 6.0;
    assert_eq!(ink(first), (false, true));
    assert_eq!(ink(first + PROSE_LINE), (true, false));
}

// A tag of 120 letters wrapped inside its 20 px pill, its second line
// hanging below it into the next row. Each tag is one line now, cut short
// with "…" at the page's widest, and whole in its tooltip; a tag shown
// whole has none.
#[test]
fn a_long_tag_stays_on_one_line_in_its_pill_and_reads_whole_in_its_tooltip() {
    use crate::ui::core::widgets::animated::testing::{near, Frames, BACKGROUND};
    use crate::ui::core::widgets::material_tooltip::testing::shows_tip;
    let labels = vec!["x".repeat(120), "Breath support".to_string()];
    let view =
        || -> Element<'_, Message> { container(tag_row(&labels)).width(600).padding(10).into() };
    let size = Size::new(640.0, 200.0);
    let mut window = Frames::new(size);
    window.frame(view(), &[], std::time::Instant::now());
    // Nothing drawn under the row of pills.
    for y in 10 + TAG_HEIGHT as u32 + 1..80 {
        for x in 10..610 {
            let at = Point::new(x as f32, y as f32);
            assert!(near(window.pixel(at), BACKGROUND), "{at:?}");
        }
    }
    let long = Point::new(30.0, 10.0 + TAG_HEIGHT / 2.0);
    let short = Point::new(10.0 + TAG_MAX_WIDTH + 4.0 + 20.0, 10.0 + TAG_HEIGHT / 2.0);
    assert!(shows_tip(size, long, view), "cut short");
    assert!(!shows_tip(size, short, view), "shown whole");
}
