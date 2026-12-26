//! The library page on screen: its states, the header, the tag menu, the
//! cards, and the create / delete / open flows (`technique_library_layout_test.dart`,
//! `technique_dialogs_test.dart`'s flow through the page).
//!
//! The page runs headless over the real repositories (an in-memory library)
//! or, where the Dart tests faked the repository, over a fake. Its view
//! model's effects run here, in order, when a test says so — a delete's
//! media cleanup can be held, as the Dart test parked it on a completer.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use iced::keyboard::{self, key::Named};
use iced::{mouse, Color, Point, Rectangle, Size};
use iced_test::selector::{Candidate, Target};
use iced_test::Simulator;
use vocara_model::config::environment::AppEnvironment;
use vocara_model::util::id::new_id;

use super::*;
use crate::app::library::Library;
use crate::ui::core::widgets::confirm_dialog::{Dialog, DialogResult};
use crate::ui::core::widgets::fatal_open_screen::LIBRARY_UNREADABLE;
use crate::ui::technique_library::view_model::technique_library_view_model::tests::{
    remote, technique, FakeMedia, FakeRepo,
};
use crate::ui::technique_library::view_model::technique_library_view_model::MediaCleanup;
use crate::ui::DialogRequest;

const WIDE: Size = Size::new(1440.0, 900.0);

/// The app's fonts (Inter, and the Lucide icons), so text measures as it
/// does in the app.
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

fn glyph(icon: Icon) -> String {
    char::from(icon).to_string()
}

/// The `n`-th text reading `label` (0 first), in tree order: the page
/// first, then an open menu.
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

/// The page, its services, and what it asked for.
struct Harness {
    screen: TechniqueLibraryScreen,
    services: Services,
    size: Size,
    /// Effects started and not yet run, in order.
    pending: VecDeque<Effect>,
    /// Media cleanups whose rows are gone, not yet run.
    cleanups: VecDeque<MediaCleanup>,
    navigations: Vec<Navigation>,
    dialog: Option<DialogRequest<Message>>,
}

impl Harness {
    fn new(services: Services) -> Self {
        let (screen, load) = TechniqueLibraryScreen::open(&services);
        Self {
            screen,
            services,
            size: WIDE,
            pending: load.into_iter().collect(),
            cleanups: VecDeque::new(),
            navigations: Vec::new(),
            dialog: None,
        }
    }

    /// Over the in-memory library holding `techniques`.
    fn library(techniques: Vec<Technique>) -> Self {
        let services = Services::detached(Arc::new(Library::in_memory()), AppEnvironment::Dev);
        for t in &techniques {
            services.technique_repo.save_technique(t).expect("saved");
        }
        Self::new(services)
    }

    /// Over a fake repository (and fake media files).
    fn fake(repo: &Arc<FakeRepo>) -> Self {
        let mut services = Services::detached(Arc::new(Library::in_memory()), AppEnvironment::Dev);
        services.technique_repo = repo.clone();
        services.technique_media = Arc::new(FakeMedia::default());
        Self::new(services)
    }

    fn send(&mut self, message: Message) {
        let step = self.screen.handle(message);
        self.absorb(step);
    }

    fn absorb(&mut self, step: Step) {
        self.pending.extend(step.effects);
        if let Some(navigation) = step.update.navigation {
            self.navigations.push(navigation);
        }
        if let Some(dialog) = step.update.dialog {
            self.dialog = Some(dialog);
        }
    }

    /// Runs the pending effects (not the cleanups they lead to), landing
    /// what each reports, until none is pending.
    fn run_effects(&mut self) {
        while let Some(effect) = self.pending.pop_front() {
            let (done, cleanup) = effect.run();
            self.cleanups.extend(cleanup);
            self.send(Message::Landed(done));
        }
    }

    /// Runs everything, cleanups included, until nothing is left.
    fn settle(&mut self) {
        loop {
            self.run_effects();
            let Some(cleanup) = self.cleanups.pop_front() else {
                return;
            };
            self.send(Message::Landed(cleanup.run()));
        }
    }

    /// Answers the open dialog.
    fn answer(&mut self, result: DialogResult) {
        let dialog = self.dialog.take().expect("a dialog is open");
        self.send((dialog.on_result)(result));
    }

    fn ui(&self) -> Simulator<'_, Message> {
        Simulator::with_size(settings(), self.size, self.screen.view())
    }

    /// Drives the page's view once and feeds back what it reported.
    fn drive(&mut self, steps: impl FnOnce(&mut Simulator<'_, Message>)) -> Vec<Message> {
        let messages: Vec<Message> = {
            let mut ui = self.ui();
            steps(&mut ui);
            ui.into_messages().collect()
        };
        for m in messages.clone() {
            self.send(m);
        }
        messages
    }

    fn click(&mut self, label: &str) -> Vec<Message> {
        self.click_nth(label, 0)
    }

    fn click_nth(&mut self, label: &str, n: usize) -> Vec<Message> {
        self.drive(|ui| {
            ui.click(nth(label, n))
                .unwrap_or_else(|e| panic!("{label} #{n}: {e:?}"));
        })
    }

    fn find(&self, label: &str) -> Option<Rectangle> {
        self.ui().find(nth(label, 0)).ok().map(|t| t.bounds())
    }

    fn shows(&self, label: &str) -> bool {
        self.find(label).is_some()
    }

    /// How many texts read `label` (a card shows its texts twice: at rest,
    /// and the face it shows while hovered).
    fn count(&self, label: &str) -> usize {
        let mut ui = self.ui();
        (0..)
            .take_while(|&n| ui.find(nth(label, n)).is_ok())
            .count()
    }

    fn names(&self) -> Vec<String> {
        self.screen
            .vm
            .filtered()
            .iter()
            .map(|t| t.name.clone())
            .collect()
    }

    fn id_of(&self, name: &str) -> String {
        let all = self.screen.vm.all();
        all.iter()
            .find(|t| t.name == name)
            .map(|t| t.id.clone())
            .unwrap_or_else(|| panic!("{name} is listed"))
    }

    /// The trash of the card for `name` (shown on the hovered face).
    fn delete_card(&mut self, name: &str) {
        let index = self
            .screen
            .vm
            .filtered()
            .iter()
            .position(|t| t.name == name)
            .unwrap_or_else(|| panic!("{name} is on the grid"));
        let messages = self.click_nth(&glyph(Icon::Trash2), index);
        assert_eq!(
            messages,
            vec![Message::Delete {
                id: self.id_of(name),
                name: name.to_string()
            }]
        );
        // The markers that use it counted: the question is asked.
        self.run_effects();
    }
}

/// A technique with a ULID, for the real repositories.
fn stored(name: &str, tags: &[&str]) -> Technique {
    technique(&new_id(), name, tags)
}

/// The messages `task` produces, run on the runtime.
async fn messages_of(task: Task<Message>) -> Vec<Message> {
    use iced::futures::StreamExt;
    use iced_test::runtime::{task::into_stream, Action};
    let Some(stream) = into_stream(task) else {
        return Vec::new();
    };
    stream
        .filter_map(|action| async move {
            match action {
                Action::Output(message) => Some(message),
                _ => None,
            }
        })
        .collect()
        .await
}

#[tokio::test]
async fn an_effect_runs_off_the_ui_thread_a_delete_reporting_its_rows_then_its_media() {
    let repo = FakeRepo::with(vec![technique("a", "A", &[])]);
    let media = Arc::new(FakeMedia::default());
    let (mut vm, _) = TechniqueLibraryViewModel::new(repo.clone(), media.clone());
    let delete = vm.execute_delete("a").expect("a delete");
    assert_eq!(
        messages_of(task(delete)).await,
        vec![
            Message::Landed(Done::Deleted {
                id: "a".into(),
                outcome: Ok(())
            }),
            Message::Landed(Done::MediaCleaned { id: "a".into() }),
        ]
    );
    assert!(repo.ids().is_empty());
    assert_eq!(*media.cleanups.lock().unwrap(), ["a"]);

    // A failed delete reports its rows only.
    repo.set(vec![technique("b", "B", &[])]);
    repo.refuse_writes.store(true, Ordering::SeqCst);
    let mut vm = TechniqueLibraryViewModel::new(repo.clone(), media.clone()).0;
    let delete = vm.execute_delete("b").expect("a delete");
    let messages = messages_of(task(delete)).await;
    assert!(matches!(
        messages.as_slice(),
        [Message::Landed(Done::Deleted {
            outcome: Err(_),
            ..
        })]
    ));
}

#[tokio::test]
async fn the_page_opens_with_its_first_load_running() {
    let repo = FakeRepo::with(vec![technique("a", "Twang", &[])]);
    let h = Harness::fake(&repo);
    let (mut screen, opening) = TechniqueLibraryScreen::new(&h.services);
    let messages = messages_of(opening).await;
    assert!(matches!(
        messages.as_slice(),
        [Message::Landed(Done::Loaded { outcome: Ok(_), .. })]
    ));
    for m in messages {
        let _ = screen.update(m, &h.services);
    }
    assert_eq!(screen.view_model().all().len(), 1);
}

#[test]
fn the_page_loads_then_shows_the_grid() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"])]);
    assert!(h.screen.vm.load().running());
    assert!(!h.shows("Twang"), "a spinner while the first load runs");
    h.settle();
    assert!(h.shows("Twang"));
    assert!(h.shows("EVT"));
    assert!(h.shows("A summary for Twang that is reasonably long to fill the card."));
}

#[test]
fn a_card_lifts_over_120_ms_under_the_pointer() {
    use crate::ui::core::motion::Lerp;
    use crate::ui::core::widgets::animated::testing::{near, Frames, MS};
    use crate::ui::home::widgets::practice_project_card::{FILL, FILL_HOVERED, OUTLINE_HOVERED};
    use iced::time::Instant;

    let twang = stored("Twang", &[]);
    let vm = Harness::library(vec![twang.clone()]).screen.vm;
    let mut window = Frames::new(Size::new(280.0, 150.0));
    let view =
        || -> Element<'_, Message> { container(card(&twang, &vm)).width(280).height(150).into() };
    // The left outline, halfway down, and the fill in the card's padding
    // at its bottom right.
    let (edge, inside) = (Point::new(0.0, 75.0), Point::new(270.0, 144.0));
    let shows = |w: &Frames, outline: Color, fill: Color| {
        near(w.pixel(edge), outline) && near(w.pixel(inside), fill)
    };
    let t0 = Instant::now();
    window.frame(view(), &[], t0);
    assert!(shows(&window, Studio::BORDER, FILL));
    window.point_at(Point::new(140.0, 75.0));
    assert!(window.frame(view(), &[], t0));
    assert!(shows(&window, Studio::BORDER, FILL), "start");
    window.frame(view(), &[], t0 + 60 * MS);
    assert!(
        shows(
            &window,
            Studio::BORDER.lerp(OUTLINE_HOVERED, 0.5),
            FILL.lerp(FILL_HOVERED, 0.5)
        ),
        "middle: {:?} {:?}",
        window.pixel(edge),
        window.pixel(inside)
    );
    assert!(!window.frame(view(), &[], t0 + 120 * MS));
    assert!(shows(&window, OUTLINE_HOVERED, FILL_HOVERED), "end");
}

#[test]
fn the_grid_keeps_cards_at_most_280_wide() {
    // 1376 px of content inside the 32 px sides: five columns of 262.4.
    let (columns, width) = grid_columns(1440.0);
    assert_eq!(columns, 5);
    assert!((width - 262.4).abs() < 1e-3);
    // 1136 px: four of 272.
    assert_eq!(grid_columns(1200.0), (4, 272.0));
    // Narrower than one card still gets one column.
    assert_eq!(grid_columns(100.0), (1, 36.0));
}

/// As in the field it was written in, and as a wrapped one stood already.
#[test]
fn a_short_summary_read_from_the_right_stands_at_the_right_of_its_card() {
    use crate::ui::core::widgets::animated::testing::Frames;
    let mut window = Frames::new(Size::new(280.0, 150.0));
    let mut ink = |summary: &str| {
        let mut technique = stored("Twang", &[]);
        technique.summary = summary.into();
        let vm = Harness::library(vec![technique.clone()]).screen.vm;
        let view = container(card(&technique, &vm)).width(280).height(150);
        window.frame(view, &[], iced::time::Instant::now());
        // The rows of the summary, under the name, at both sides.
        let rows = |from: f32, to: f32| window.ink(Point::new(from, 36.0), Point::new(to, 72.0));
        (rows(10.0, 60.0) > 0x60, rows(220.0, 270.0) > 0x60)
    };
    assert_eq!(ink("Bright"), (true, false));
    assert_eq!(ink("צליל בהיר"), (false, true));
}

// The card's tags sit on one row, but a tag too long for it wrapped inside
// its chip, and the fixed-height card past its cell. Such a tag is cut to
// the row, and the rest are counted.
#[test]
fn long_tags_stay_on_one_line_inside_their_card() {
    for size in [Size::new(1200.0, 800.0), WIDE] {
        let long: Vec<String> = (0..3)
            .map(|i| format!("a tag long enough to wrap onto a second line in its chip {i}"))
            .collect();
        let tags: Vec<&str> = long.iter().map(String::as_str).collect();
        let mut h = Harness::library(vec![stored("Twang", &tags), stored("Belt", &tags)]);
        h.size = size;
        h.settle();
        // The first row of cards: under the toolbar, the library's top
        // padding, the heading and its gap.
        let card_top = toolbar::HEIGHT + LIBRARY_PADDING.top + HEADING_HEIGHT + HEADING_GAP;
        let card_bottom = card_top + CARD_HEIGHT;
        let (_, card_width) = grid_columns(size.width);
        for tag in [long[0].as_str(), "+2"] {
            let bounds = h.find(tag).unwrap_or_else(|| panic!("{tag} shown"));
            assert!(bounds.height <= type_scale::LINE + 0.5, "{tag}: one line");
            assert!(
                bounds.y + bounds.height <= card_bottom - 1.0,
                "{tag} at {bounds:?} stays inside its card ({size:?})"
            );
            assert!(
                bounds.x + bounds.width <= LIBRARY_PADDING.left + card_width,
                "{tag} at {bounds:?} stays inside its card ({size:?})"
            );
        }
        assert!(!h.shows(&long[1]), "counted, not cut to a sliver");
    }
}

/// Every text on the card of `tags`, laid out `width` wide, and where:
/// what a text its ellipsis cut shows comes after the whole of it.
fn card_texts(tags: &[&str], width: f32) -> Vec<(String, Rectangle)> {
    use std::sync::Mutex;
    let mut h = Harness::library(vec![stored("A technique", tags)]);
    h.settle();
    let t = &h.screen.vm.all()[0];
    let card = container(card(t, &h.screen.vm))
        .width(width)
        .height(CARD_HEIGHT);
    let mut ui = Simulator::with_size(settings(), Size::new(width, CARD_HEIGHT), card);
    let texts = Arc::new(Mutex::new(Vec::new()));
    let seen = texts.clone();
    let _ = ui.find(move |candidate: Candidate<'_>| -> Option<Target> {
        if let Candidate::Text {
            content, bounds, ..
        } = &candidate
        {
            seen.lock().unwrap().push((content.to_string(), *bounds));
        }
        None
    });
    let texts = texts.lock().unwrap().clone();
    texts
}

// Five long tags: at some widths the "+2" wrapped onto two lines, at others
// it was missing and the third chip an empty sliver or a lone "…". At every
// width a card gets, the chips are whole (the first may be cut, between its
// words), and the count is of all the others, on one line, in the card.
#[test]
fn a_card_shows_whole_tags_and_counts_the_rest_at_every_width() {
    let seeded = [
        "Estill Voice Training",
        "Contemporary commercial music",
        "Speech-level singing",
        "Power",
        "Range",
    ];
    let long_first = [
        "Contemporary commercial music and theatre",
        "Belt",
        "Estill Voice Training",
        "Twang",
    ];
    let mixed = ["Twang", "Estill Voice Training", "Theatre", "Belt"];
    let short = ["EVT", "Belt", "Twang"];
    let mut counts = std::collections::BTreeSet::new();
    // The narrowest and the widest card in a window of any size.
    let (narrowest, widest) = (960..=2560)
        .map(|window| grid_columns(window as f32).1)
        .fold((f32::MAX, 0.0_f32), |(least, most), width| {
            (least.min(width), most.max(width))
        });
    assert!(
        narrowest > 200.0 && widest < 300.0,
        "{narrowest} to {widest}"
    );
    for tags in [&seeded[..], &long_first, &mixed, &short] {
        for width in narrowest.floor() as u32..=widest.ceil() as u32 {
            let texts = card_texts(tags, width as f32);
            let at = |label: &str| texts.iter().find(|(text, _)| text == label).map(|t| t.1);
            let shown: Vec<&str> = tags.iter().copied().filter(|t| at(t).is_some()).collect();
            assert_eq!(shown, tags[..shown.len()], "the first tags, at {width}");
            assert!(!shown.is_empty(), "at {width}");
            let cut: Vec<&String> = texts
                .iter()
                .map(|(text, _)| text)
                .filter(|text| text.contains('\u{2026}'))
                .collect();
            if tags == long_first && shown.len() == 1 {
                assert!(
                    cut.iter().all(|c| c.contains(" \u{2026} ")),
                    "cut between words at {width}: {cut:?}"
                );
            } else {
                assert!(cut.is_empty(), "whole at {width}: {cut:?}");
            }
            let hidden = tags.len() - shown.len();
            let count = at(&format!("+{hidden}"));
            assert_eq!(count.is_some(), hidden > 0, "the rest counted at {width}");
            let end = count.or_else(|| at(shown[shown.len() - 1])).unwrap();
            assert!(end.height <= type_scale::LINE + 0.5, "one line at {width}");
            assert!(
                end.x + end.width <= width as f32 - 12.0 + 0.01,
                "{end:?} in the card's padding at {width}"
            );
            counts.insert(shown.len());
        }
    }
    assert_eq!(counts.into_iter().collect::<Vec<_>>(), [1, 2, 3]);
}

#[test]
fn a_tapped_chip_filters_the_grid_and_a_hovered_card_offers_its_trash() {
    // A large window like the real app, where cards are full width.
    let mut techniques = vec![
        stored("Twang", &["EVT"]),
        stored("Curbing", &["CVT"]),
        stored("Mixed voice", &[]),
    ];
    for i in 4..24 {
        techniques.push(stored(
            &format!("Technique number {i} with a long name"),
            &["EVT"],
        ));
    }
    let mut h = Harness::library(techniques);
    h.settle();
    assert_eq!(h.screen.vm.filtered().len(), 23);

    let messages = h.click("EVT");
    assert_eq!(messages, vec![Message::TapTag("EVT".into())]);
    assert_eq!(h.screen.vm.active_tag(), Some("EVT"));
    assert!(!h.shows("Curbing") && !h.shows("Mixed voice"));
    // 'Twang' carries the EVT tag, so it survives the filter.
    assert!(h.shows("Twang"));
    // Its tag shows as the active one, and in the filter button: 21 cards
    // carry it, and the filter button names it.
    assert_eq!(h.count("EVT"), 21 + 1);

    // A tap on the card opens it; its trash (on the hovered face) deletes.
    h.delete_card("Twang");
    let messages = h.click("Twang");
    assert_eq!(messages, vec![Message::Open(h.id_of("Twang"))]);
}

// A hovered card's trash covered the end of a long name, its "…" with it,
// and cut through a letter. The name stops short of the trash, so its "…"
// shows beside it.
#[test]
fn a_long_name_stops_short_of_the_hovered_cards_trash() {
    let name = "Technique with a name far longer than any card is wide";
    let mut h = Harness::library(vec![stored(name, &[])]);
    h.settle();
    let mut ui = h.ui();
    let at_rest = ui.find(nth(name, 0)).expect("the name").bounds();
    let trash = ui
        .find(nth(&glyph(Icon::Trash2), 0))
        .expect("the trash")
        .bounds();
    assert!(
        at_rest.x + at_rest.width + 4.0 <= trash.x,
        "{at_rest:?} runs under {trash:?}"
    );
}

#[test]
fn an_empty_library_pitches_building_one_with_no_filter() {
    let mut h = Harness::library(Vec::new());
    h.settle();
    assert!(h.shows("Build your technique library"));
    assert!(h.shows(
        "Collect the techniques you train, in your own words. Add a technique, tag it however \
         your method does, and attach audio or video examples."
    ));
    // Search + tag filter only appear once there's something to filter.
    assert!(!h.shows("All tags"));
    assert!(!h.shows(&glyph(Icon::Search)));
    // Its own New technique button, under the pitch.
    let pitch = h.find("Build your technique library").expect("the pitch");
    // (The first "New technique" is the toolbar's + tooltip.)
    let button = h
        .ui()
        .find(nth(NEW_TECHNIQUE, 1))
        .expect("the empty state's button")
        .bounds();
    assert!(button.y > pitch.y, "{button:?} under {pitch:?}");
    assert_eq!(h.click_nth(NEW_TECHNIQUE, 1), vec![Message::NewTechnique]);
}

// A failed list read used to fall through to the empty state,
// indistinguishable from a genuinely empty library and with no way to retry.
#[test]
fn a_load_failure_shows_the_error_state_and_retry_reloads() {
    let repo = FakeRepo::with(vec![technique("1", "Twang", &["EVT"])]);
    repo.fail_reads.store(1, Ordering::SeqCst);
    let mut h = Harness::fake(&repo);
    h.settle();

    // The error state — never the empty-library pitch — with a Retry
    // button.
    assert!(h.shows("Couldn\u{2019}t load your techniques"));
    assert!(h.shows(LIBRARY_UNREADABLE));
    assert!(h.shows("Retry"));
    assert!(!h.shows("Build your technique library"));

    // And the way to the library folder.
    assert_eq!(h.click(REVEAL_LIBRARY), vec![Message::RevealLibrary]);
    let update = h.screen.update(Message::RevealLibrary, &h.services);
    assert_eq!(update.task.units(), 1);

    // Retry re-runs the load; the repo now succeeds and the grid appears.
    assert_eq!(h.click("Retry"), vec![Message::Retry]);
    h.settle();
    assert!(h.shows("Twang"));
    assert!(!h.shows("Couldn\u{2019}t load your techniques"));
}

#[test]
fn the_header_cluster_right_anchors_and_new_technique_hugs_the_edge() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"]), stored("Curbing", &["CVT"])]);
    h.settle();
    // The tag filter is a compact dropdown button (default label "All
    // tags").
    assert!(h.shows("All tags"));
    // New technique sits flush against the right edge.
    let new = h.find("New technique").expect("New technique");
    assert!(
        new.x + new.width > WIDE.width - 40.0,
        "New technique should hug the right edge: {new:?}"
    );
    // The whole cluster is right-anchored: the search box sits in the right
    // half (not parked next to the title on the left).
    let search = h.find(&glyph(Icon::Search)).expect("the search glyph");
    assert!(search.center_x() > WIDE.width * 0.45, "{search:?}");
    let title = h.find("Technique library").expect("the title");
    // Just past the back chevron, which starts the toolbar's content
    // (past the traffic lights on macOS).
    assert!(
        title.x < crate::ui::core::widgets::toolbar::LEADING_INSET + 44.0,
        "the title sits by the back chevron: {title:?}"
    );
}

#[test]
fn the_back_chevron_leaves_for_home() {
    let mut h = Harness::library(Vec::new());
    assert_eq!(h.click("Back"), vec![Message::Back]);
    assert_eq!(h.navigations, vec![Navigation::PopOrGo(Route::Home)]);
}

/// Escape is the back chevron's, as on every page with one: it did
/// nothing. The search field and the tag menu have it first (the tests
/// below): in the field, the first gives up the focus, the next leaves.
#[test]
fn escape_leaves_for_home_as_the_back_chevron_does() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"])]);
    h.settle();
    let messages = h.drive(|ui| {
        let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
    });
    assert_eq!(messages, vec![Message::Back]);
    assert_eq!(h.navigations, vec![Navigation::PopOrGo(Route::Home)]);

    let messages = h.drive(|ui| {
        ui.click(SEARCH).expect("the search field");
        let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
    });
    assert!(messages.is_empty(), "the field's: {messages:?}");
    let messages = h.drive(|ui| {
        ui.click(SEARCH).expect("the search field");
        let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
        let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
    });
    assert_eq!(messages, vec![Message::Back]);
}

#[test]
fn the_tag_menu_lists_tags_and_filters_on_select() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"]), stored("Curbing", &["CVT"])]);
    h.settle();

    // Open the dropdown.
    assert_eq!(h.click("All tags"), vec![Message::OpenTagMenu]);
    assert!(h.screen.tag_menu_open());
    // The menu lists the tags with their counts, after "All tags" (the
    // card shows CVT too: the menu's entry is the last).
    assert_eq!(h.count("CVT"), 2);
    assert_eq!(
        h.count("All tags"),
        2,
        "the button and the menu's first entry"
    );
    assert!(!h.shows("Untagged"), "every technique has a tag");

    // Selecting a tag filters the grid and closes the menu.
    assert_eq!(
        h.click_nth("CVT", 1),
        vec![Message::PickTag(Some("CVT".into()))]
    );
    assert!(!h.screen.tag_menu_open());
    assert_eq!(h.names(), ["Curbing"]);
    assert!(h.shows("Curbing"));
    assert!(!h.shows("Twang"));
    // The button names the filter.
    assert!(!h.shows("All tags"));

    // "All tags" brings everything back.
    h.click("CVT");
    h.send(Message::PickTag(None));
    assert_eq!(h.names().len(), 2);
}

#[test]
fn the_tag_menu_offers_untagged_when_a_technique_has_no_tag() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"]), stored("Mixed voice", &[])]);
    h.settle();
    h.click("All tags");
    assert!(h.shows("Untagged"));
    h.click("Untagged");
    assert_eq!(h.screen.vm.active_tag(), Some(UNTAGGED_FILTER));
    assert_eq!(h.names(), ["Mixed voice"]);
    // The button reads "Untagged" for the sentinel.
    assert!(h.shows("Untagged"));
}

// It read the library once: a reload landing while it was open left it
// offering the tags and counts from before.
#[test]
fn the_open_tag_menu_follows_a_reload() {
    let repo = FakeRepo::with(vec![technique("1", "Twang", &["EVT"])]);
    let mut h = Harness::fake(&repo);
    h.settle();
    h.click("All tags");
    assert_eq!(h.count("CVT"), 0);

    repo.set(vec![
        technique("1", "Twang", &["EVT"]),
        technique("2", "Curbing", &["CVT"]),
    ]);
    let reload = h.screen.vm.refresh();
    h.pending.extend(reload);
    h.settle();
    assert!(h.screen.tag_menu_open());
    // The card's tag and the menu's entry.
    assert_eq!(h.count("CVT"), 2);
}

#[test]
fn escape_or_a_tap_outside_closes_the_tag_menu_and_nothing_beneath_sees_it() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"])]);
    h.settle();
    h.click("All tags");
    let messages = h.drive(|ui| {
        let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
    });
    assert_eq!(messages, vec![Message::DismissTagMenu]);
    assert!(!h.screen.tag_menu_open());

    h.click("All tags");
    // The barrier dismisses on a tap's release (`ModalBarrier`), not its
    // press: a press alone leaves the menu open.
    let messages = h.drive(|ui| {
        let card = ui.find("Twang").expect("the card").bounds();
        ui.point_at(card.center());
        let _ = ui.simulate([iced::Event::Mouse(mouse::Event::ButtonPressed(
            mouse::Button::Left,
        ))]);
    });
    assert!(messages.is_empty(), "{messages:?}");
    // A tap on a card beneath the open menu only closes the menu.
    assert_eq!(h.click("Twang"), vec![Message::DismissTagMenu]);
    assert!(h.navigations.is_empty());
}

/// The tag menu stayed open as another app came to the front, where a Mac's
/// pop-up menu closes.
#[test]
fn the_tag_menu_closes_as_the_window_loses_the_focus() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"])]);
    h.settle();
    let away = |h: &mut Harness| {
        h.drive(|ui| {
            let _ = ui.simulate([iced::Event::Window(iced::window::Event::Unfocused)]);
        })
    };
    h.click("All tags");
    assert_eq!(away(&mut h), [Message::DismissTagMenu]);
    assert!(!h.screen.tag_menu_open());
    assert_eq!(away(&mut h), []);
}

#[test]
fn typing_in_the_search_box_filters_the_cards() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"]), stored("Curbing", &["CVT"])]);
    h.settle();
    // `enterText`: the field's whole text at once.
    h.send(Message::Query("Twan".into()));
    let messages = h.drive(|ui| {
        ui.click(SEARCH).expect("the search field");
        let _ = ui.tap_key(keyboard::Key::Named(Named::End));
        let _ = ui.typewrite("g");
    });
    assert_eq!(messages, vec![Message::Query("Twang".into())]);
    assert_eq!(h.names(), ["Twang"]);

    // Nothing found: said of the search, the filter, or both.
    h.send(Message::Query("nothing like it".into()));
    assert!(h.shows("No techniques match your search."));
    h.send(Message::PickTag(Some("EVT".into())));
    assert!(h.shows("No techniques match your search and filter."));
    h.send(Message::Query(String::new()));
    h.send(Message::PickTag(Some(UNTAGGED_FILTER.into())));
    assert!(h.shows("No techniques match this filter."));
}

// The empty result offered no way out: the search field's x or the tag
// menu had to be found. A Clear under it, named for what it clears, gives
// every technique back.
#[test]
fn the_empty_result_clears_the_search_and_the_filter() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"]), stored("Curbing", &["CVT"])]);
    h.settle();
    h.send(Message::Query("zzz".into()));
    assert!(h.shows("Clear search"));
    h.send(Message::PickTag(Some("EVT".into())));
    assert!(h.shows("Clear search and filter"));
    assert_eq!(h.click("Clear search and filter"), [Message::ClearFilters]);
    assert_eq!(h.screen.view_model().query(), "");
    assert_eq!(h.screen.view_model().active_tag(), None);
    assert_eq!(h.names().len(), 2, "every technique back");
    assert!(!h.shows("Clear search"));

    h.send(Message::PickTag(Some(UNTAGGED_FILTER.into())));
    assert_eq!(h.click("Clear filter"), [Message::ClearFilters]);
    assert_eq!(h.names().len(), 2);
}

/// Escape in the search field clears it, and so does the clear button
/// that shows inside the field while it holds a search, as in a macOS
/// search field.
#[test]
fn escape_and_the_clear_button_clear_the_search() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"]), stored("Curbing", &["CVT"])]);
    h.settle();
    assert!(!h.shows(&glyph(Icon::X)), "nothing to clear");
    h.send(Message::Query("Twang".into()));
    let messages = h.drive(|ui| {
        ui.click(SEARCH).expect("the search field");
        let _ = ui.tap_key(keyboard::Key::Named(Named::Escape));
    });
    assert_eq!(messages, vec![Message::Query(String::new())]);
    assert_eq!(h.names(), ["Curbing", "Twang"]);
    h.send(Message::Query("Curb".into()));
    assert_eq!(
        h.click(&glyph(Icon::X)),
        vec![Message::Query(String::new())]
    );
    assert_eq!(h.names(), ["Curbing", "Twang"]);
    assert!(!h.shows(&glyph(Icon::X)));
}

// technique_dialogs_test, through the page: the dialog's name (trimmed by
// the dialog itself, tested with it) creates the technique, which then
// opens.
#[test]
fn new_technique_asks_for_a_name_creates_it_and_opens_it() {
    let mut h = Harness::library(vec![stored("Twang", &[])]);
    h.settle();
    assert_eq!(h.click("New technique"), vec![Message::NewTechnique]);
    assert!(
        matches!(
            h.dialog,
            Some(DialogRequest {
                dialog: Dialog::NewTechnique(_),
                ..
            })
        ),
        "the app's dialog stack shows the new-technique dialog"
    );

    h.answer(DialogResult::Text(Some("Belt".into())));
    assert!(h.dialog.is_none(), "the dialog answered");
    assert!(h.screen.vm.create_technique().running());
    h.settle();

    let id = h.id_of("Belt");
    assert_eq!(h.screen.vm.all()[0].name, "Belt", "first in the list");
    assert_eq!(
        h.navigations,
        vec![Navigation::Push(Route::Technique { id: id.clone() })]
    );
    assert!(h
        .services
        .technique_repo
        .get_technique(&id)
        .is_ok_and(|t| t.name == "Belt"));
}

// The library's names go to the dialog, which refuses them (its own tests):
// a new "twang" beside "Twang" made two cards of one name.
#[test]
fn the_new_technique_dialog_refuses_a_name_the_library_has() {
    use crate::ui::core::widgets::confirm_dialog::Message as DialogMessage;
    let mut h = Harness::library(vec![stored("Twang", &[])]);
    h.settle();
    h.send(Message::NewTechnique);
    let Some(DialogRequest {
        dialog: Dialog::NewTechnique(mut d),
        ..
    }) = h.dialog.take()
    else {
        panic!("the new-technique dialog");
    };
    d.update(DialogMessage::Input("twang".into()));
    assert_eq!(d.update(DialogMessage::Confirm), None, "refused");
    assert_eq!(
        d.error().as_deref(),
        Some("A technique named \u{201c}Twang\u{201d} already exists.")
    );
}

// The names' one rule (`util::name::same_name`), not lower case alone: a
// decomposed "é", as a file's name gives it, is the composed one typed.
#[test]
fn a_new_technique_refuses_a_name_that_only_is_typed_another_way() {
    use crate::ui::core::widgets::confirm_dialog::Message as DialogMessage;
    let mut h = Harness::library(vec![stored("Caf\u{E9} chantant", &[])]);
    h.settle();
    h.send(Message::NewTechnique);
    let Some(DialogRequest {
        dialog: Dialog::NewTechnique(mut d),
        ..
    }) = h.dialog.take()
    else {
        panic!("the new-technique dialog");
    };
    d.update(DialogMessage::Input("Cafe\u{301}  Chantant".into()));
    assert_eq!(d.update(DialogMessage::Confirm), None, "refused");
    assert!(d.error().is_some());
}

// The dialog checks the list as loaded: before the first read lands (or
// after it failed) it is empty, and any name passed, so a second "Twang"
// was made. The create checks the store, and the dialog comes back over the
// name, marked.
#[test]
fn a_create_refuses_a_name_the_store_has_that_the_list_did_not_yet() {
    let mut h = Harness::library(vec![stored("Twang", &[])]);
    assert!(h.screen.vm.all().is_empty(), "not read yet");
    h.send(Message::NewTechnique);
    h.answer(DialogResult::Text(Some("twang".into())));
    h.settle();
    let Some(DialogRequest {
        dialog: Dialog::NewTechnique(d),
        ..
    }) = &h.dialog
    else {
        panic!("the new-technique dialog again");
    };
    assert_eq!(d.name(), "twang");
    assert_eq!(
        d.error().as_deref(),
        Some("A technique named \u{201c}Twang\u{201d} already exists.")
    );
    assert!(h.navigations.is_empty());
    assert_eq!(h.screen.snack(), None, "said on the field");
    assert_eq!(h.names(), ["Twang"]);
    // Another name from there creates it.
    h.answer(DialogResult::Text(Some("Belt".into())));
    h.settle();
    assert_eq!(h.navigations.len(), 1);
    let mut names = h.names();
    names.sort();
    assert_eq!(names, ["Belt", "Twang"]);
}

#[test]
fn a_cancelled_new_technique_creates_nothing() {
    let mut h = Harness::library(Vec::new());
    h.settle();
    h.send(Message::NewTechnique);
    // Cancel, Escape and a blank name all answer `Text(None)` (the dialog's
    // own tests).
    h.answer(DialogResult::Text(None));
    assert!(h.pending.is_empty());
    assert!(!h.screen.vm.create_technique().running());
}

#[test]
fn a_create_that_fails_says_so_for_four_seconds() {
    let repo = FakeRepo::with(Vec::new());
    repo.refuse_writes.store(true, Ordering::SeqCst);
    let mut h = Harness::fake(&repo);
    h.settle();
    h.send(Message::NewTechniqueNamed(Some("Belt".into())));
    h.settle();
    assert!(h.navigations.is_empty());
    assert_eq!(h.screen.snack(), Some(CREATE_FAILED));
    assert!(h.shows(CREATE_FAILED));
    // The name is not to be typed again, nor said to be another's, unless
    // the user is done with it.
    assert!(h.dialog.is_none(), "nothing over what it says");
    for typed in ["Belt", ""] {
        h.send(Message::NewTechnique);
        match h.dialog.take().map(|d| d.dialog) {
            Some(Dialog::NewTechnique(again)) => {
                assert_eq!(again.name(), typed);
                assert_eq!(again.error(), None);
            }
            other => panic!("{other:?}"),
        }
    }

    // A second waits its turn behind the first.
    h.send(Message::NewTechniqueNamed(Some("Belt".into())));
    h.settle();
    assert_eq!(h.screen.snacks.len(), 2);
    let seq = h.screen.snacks.current_seq().expect("one showing");
    h.send(Message::SnackExpired(seq + 1));
    assert_eq!(h.screen.snacks.len(), 2, "a stale timer hides nothing");
    h.send(Message::SnackExpired(seq));
    assert_eq!(h.screen.snacks.len(), 1);
    let next = h.screen.snacks.timer().expect("the next");
    snack::testing::pass(next.deadline - snack::now());
    h.send(Message::SnackExpired(next.seq));
    assert_eq!(h.screen.snack(), None);
    assert!(h.shows(CREATE_FAILED), "leaving");
    snack::testing::pass(snack::TRANSITION);
    h.send(Message::SnackFrame(snack::now()));
    assert!(!h.shows(CREATE_FAILED), "gone");
}

#[test]
fn a_library_that_can_not_be_written_to_is_why_a_create_or_a_delete_fails() {
    let kept = stored("Belt", &[]);
    let id = kept.id.clone();
    let mut h = Harness::library(vec![kept]);
    h.settle();
    let db = h.services.library.persistence().db().clone();
    db.execute_batch("PRAGMA query_only = ON").expect("set");
    let why = "Vocara isn\u{2019}t allowed to write to its library folder.";
    h.send(Message::NewTechniqueNamed(Some("Twang".into())));
    h.settle();
    assert_eq!(h.screen.snack(), Some(&*format!("{CREATE_FAILED} {why}")));
    let seq = h.screen.snacks.current_seq().expect("one showing");
    h.send(Message::SnackExpired(seq));
    let confirmed = true;
    h.send(Message::DeleteConfirmed { id, confirmed });
    h.settle();
    assert_eq!(h.screen.snack(), Some(&*format!("{DELETE_FAILED} {why}")));
    assert_eq!(h.names(), ["Belt"]);
}

#[test]
fn a_create_while_another_runs_is_dropped_and_says_so() {
    let mut h = Harness::library(Vec::new());
    h.settle();
    h.send(Message::NewTechniqueNamed(Some("Belt".into())));
    h.send(Message::NewTechniqueNamed(Some("Twang".into())));
    assert_eq!(h.screen.snack(), Some(CREATE_FAILED));
    h.settle();
    assert_eq!(h.names(), ["Belt"]);
}

#[test]
fn an_open_is_guarded_until_the_technique_page_comes_back() {
    let mut h = Harness::library(vec![stored("Twang", &[]), stored("Belt", &[])]);
    h.settle();
    let twang = h.id_of("Twang");
    h.click("Twang");
    // A rapid second tap while one open is in flight is ignored.
    h.click("Belt");
    assert_eq!(
        h.navigations,
        vec![Navigation::Push(Route::Technique { id: twang })]
    );

    // Back from the page: the list reloads (its edits and deletes), and
    // card taps open again.
    let returned = {
        let services = h.services.clone();
        let reload = h.screen.vm.load().running();
        assert!(!reload);
        h.screen.returned(&services)
    };
    drop(returned);
    assert!(h.screen.vm.load().running(), "the reload started");
    h.click("Belt");
    assert_eq!(h.navigations.len(), 2);
}

const RIGHT_CLICK: [iced::Event; 2] = [
    iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
    iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Right)),
];

// A practice's card had a menu on its right click, a technique's none.
#[test]
fn a_right_click_on_a_card_opens_its_own_menu() {
    let mut h = Harness::library(vec![
        stored("Belt", &[]),
        stored("Twang", &["EVT"]),
        stored("Zest", &[]),
    ]);
    h.settle();
    let id = h.id_of("Twang");
    let name = h.find("Twang").expect("the card's name").center();
    let chip = h.find("EVT").expect("its tag").center();
    let empty = Point::new(name.x, name.y + 40.0);
    // What a row of the menu opened there reports, and where the row is.
    let pick = |h: &Harness, at: Point, row: &str| {
        let mut ui = h.ui();
        ui.point_at(at);
        let _ = ui.simulate(RIGHT_CLICK);
        assert!(ui.find(OPEN).is_ok(), "open at {at:?}");
        for key in ["\u{21A9}", "F2", "\u{232B}"] {
            assert!(ui.find(key).is_ok(), "a row names {key}");
        }
        let row = ui.click(row).expect("the row").bounds().center();
        (ui.into_messages().collect::<Vec<_>>(), row)
    };
    assert!(!h.shows(OPEN), "closed");
    let delete = Message::Delete {
        id: id.clone(),
        name: "Twang".into(),
    };
    for at in [name, chip, empty] {
        assert_eq!(pick(&h, at, OPEN).0, [Message::Open(id.clone())]);
        assert_eq!(pick(&h, at, EDIT).0, [Message::Edit(id.clone())]);
        assert_eq!(pick(&h, at, DELETE).0, std::slice::from_ref(&delete));
    }

    // Edit… opens the technique on its form, once.
    h.send(Message::Edit(id.clone()));
    h.send(Message::Open(id.clone()));
    assert_eq!(
        h.navigations,
        [Navigation::Push(Route::TechniqueEdit { id })]
    );
}

// A sync that lists another technique where an open menu's card was left
// the menu open over that one, and its Delete… asked to delete it.
#[test]
fn a_cards_menu_never_acts_on_the_card_that_took_its_place() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    let click = [
        iced::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    let (belt, twang) = (technique("b", "Belt", &[]), technique("t", "Twang", &[]));
    for swapped in [false, true] {
        let repo = FakeRepo::with(vec![belt.clone(), twang.clone()]);
        let mut h = Harness::fake(&repo);
        h.settle();
        let at = h.find("Belt").expect("the first card").center();
        let row = {
            let mut ui = h.ui();
            ui.point_at(at);
            let _ = ui.simulate(RIGHT_CLICK);
            ui.find(DELETE).expect("the row").bounds().center()
        };
        let t0 = iced::time::Instant::now();
        let mut window = Frames::new(WIDE);
        window.point_at(at);
        window.frame(h.screen.view(), &[], t0);
        window.frame(h.screen.view(), &RIGHT_CLICK, t0 + 100 * MS);
        if swapped {
            repo.set(vec![twang.clone(), belt.clone()]);
            h.send(Message::RemoteApplied(remote(&[], &[], &["b", "t"])));
            h.settle();
            assert_eq!(h.names()[0], "Twang");
        }
        window.frame(h.screen.view(), &[], t0 + 1000 * MS);
        window.point_at(row);
        window.frame(h.screen.view(), &[], t0 + 2000 * MS);
        let (_, messages) = window.frame_messages(h.screen.view(), &click, t0 + 3000 * MS);
        let deletes: Vec<&Message> = messages
            .iter()
            .filter(|m| matches!(m, Message::Delete { .. }))
            .collect();
        if swapped {
            assert!(deletes.is_empty(), "the menu went: {deletes:?}");
        } else {
            let belt = Message::Delete {
                id: "b".into(),
                name: "Belt".into(),
            };
            assert_eq!(deletes, [&belt]);
        }
    }
}

#[test]
fn the_return_reloads_what_the_technique_page_changed() {
    let repo = FakeRepo::with(vec![technique("a", "A", &[]), technique("b", "B", &[])]);
    let mut h = Harness::fake(&repo);
    h.settle();
    h.send(Message::Open("a".into()));
    repo.set(vec![technique("b", "B", &[])]); // deleted on its page
    let reload = h.screen.vm.refresh();
    // What `returned` does, with the effect kept here.
    h.screen.opening = false;
    h.pending.extend(reload);
    h.settle();
    assert_eq!(h.names(), ["B"]);
}

#[test]
fn a_delete_asks_first_and_a_cancel_deletes_nothing() {
    let mut h = Harness::library(vec![stored("Twang", &[])]);
    h.settle();
    h.delete_card("Twang");
    let Some(DialogRequest {
        dialog: Dialog::Confirm(confirm),
        ..
    }) = &h.dialog
    else {
        panic!("a confirmation")
    };
    assert_eq!(confirm.title, "Delete \u{201c}Twang\u{201d}?");
    assert_eq!(
        confirm.body.as_deref(),
        Some("This removes the technique. This cannot be undone.")
    );
    assert_eq!(confirm.confirm_label, "Delete");
    assert!(confirm.destructive);

    h.answer(DialogResult::Confirmed(false));
    assert!(h.pending.is_empty());
    assert!(h.shows("Twang"));

    h.delete_card("Twang");
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(!h.shows("Twang"));
    assert!(h.shows("Build your technique library"));
    assert!(h
        .services
        .technique_repo
        .list_techniques()
        .unwrap()
        .is_empty());
    assert_eq!(h.screen.snack(), None);
}

// It said that it removes "its example clips" of a technique with none.
#[test]
fn a_delete_names_the_example_clips_there_are() {
    use vocara_model::models::technique_media::{TechniqueMedia, TechniqueMediaKind};
    use vocara_model::util::dart_date_time::DateTime;
    let clip = || TechniqueMedia {
        id: new_id(),
        path: "/pool/a.wav".into(),
        kind: TechniqueMediaKind::Audio,
        label: String::new(),
        added_at: DateTime::now(),
    };
    for (examples, said) in [
        (0, "This removes the technique. "),
        (1, "This removes the technique and its example clip. "),
        (2, "This removes the technique and its example clips. "),
    ] {
        let mut twang = technique("a", "Twang", &[]);
        twang.media = (0..examples).map(|_| clip()).collect();
        let mut h = Harness::fake(&FakeRepo::with(vec![twang]));
        h.settle();
        h.delete_card("Twang");
        let Some(DialogRequest {
            dialog: Dialog::Confirm(confirm),
            ..
        }) = &h.dialog
        else {
            panic!("a confirmation")
        };
        let body = format!("{said}This cannot be undone.");
        assert_eq!(confirm.body, Some(body));
    }
}

// Deleting a technique that markers on takes use said nothing of them, and
// they went on with a name the library no longer had: the question says
// how many, and that they keep its name.
#[test]
fn a_delete_says_how_many_markers_on_takes_use_the_technique() {
    use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
    use vocara_model::models::song_practice::SongPractice;
    use vocara_model::models::technique_marker::TechniqueMarker;
    use vocara_model::util::dart_date_time::DateTime;

    let twang = stored("Twang", &[]);
    let mut h = Harness::library(vec![twang.clone(), stored("Belting", &[])]);
    let songs = Arc::clone(&h.services.song_repo);
    let practice = songs.create_practice("Song").expect("created");
    let now = DateTime::now();
    let marker = |at| TechniqueMarker {
        id: new_id(),
        position_ms: at,
        end_ms: None,
        technique_id: twang.id.clone(),
        technique_name: "Twang".into(),
        created_at: now,
        updated_at: now,
    };
    let mut take = AudioTrack::new(new_id(), AudioTrackKind::Vocal, "Take 1", now);
    take.technique_markers = vec![marker(0), marker(1000)];
    songs
        .save_practice(&SongPractice {
            vocal_tracks: vec![Arc::new(take)],
            ..practice
        })
        .expect("saved");
    h.settle();
    let body = |h: &Harness| match &h.dialog {
        Some(DialogRequest {
            dialog: Dialog::Confirm(confirm),
            ..
        }) => confirm.body.clone(),
        _ => panic!("a confirmation"),
    };

    h.delete_card("Twang");
    assert_eq!(
        body(&h).as_deref(),
        Some(
            "This removes the technique. 2 markers on your takes use it; they keep its name, \
             shown as deleted. This cannot be undone."
        )
    );
    h.answer(DialogResult::Confirmed(false));
    // None use Belting: nothing is said of markers.
    h.delete_card("Belting");
    assert_eq!(
        body(&h).as_deref(),
        Some("This removes the technique. This cannot be undone.")
    );
    assert_eq!(
        delete_body(0, 1),
        "This removes the technique. 1 marker on your takes uses it; it keeps its name, shown as \
         deleted. This cannot be undone."
    );
}

// The question waits for the marker count, so it no longer covered the
// cards at once: each press before the count landed asked again, and a
// count that landed after the technique's page opened, or after the
// technique went, asked over that page or for nothing.
#[test]
fn delete_presses_before_the_count_lands_ask_once_and_a_stale_count_asks_nothing() {
    let repo = FakeRepo::with(vec![technique("a", "A", &[]), technique("b", "B", &[])]);
    let mut h = Harness::fake(&repo);
    h.settle();
    let delete = |id: &str| Message::Delete {
        id: id.into(),
        name: id.to_uppercase(),
    };
    // Lands each pending effect, counting the questions asked.
    let asked = |h: &mut Harness| {
        let mut asked = 0;
        while let Some(effect) = h.pending.pop_front() {
            h.dialog = None;
            let (done, _) = effect.run();
            h.send(Message::Landed(done));
            asked += usize::from(h.dialog.is_some());
        }
        asked
    };
    h.send(delete("a"));
    h.send(delete("a"));
    h.send(delete("b"));
    assert_eq!(asked(&mut h), 1);
    h.answer(DialogResult::Confirmed(false));

    // The technique's page opened meanwhile.
    h.send(delete("a"));
    h.send(Message::Open("a".into()));
    assert_eq!(asked(&mut h), 0, "not over the technique's page");
    h.screen.opening = false;

    // Deleted meanwhile, on another device.
    h.send(delete("a"));
    let count = h.pending.pop_front().expect("the count");
    repo.set(vec![technique("b", "B", &[])]);
    h.send(Message::RemoteApplied(remote(
        &[("techniques", "a")],
        &[],
        &["a"],
    )));
    h.settle();
    assert_eq!(h.names(), ["B"]);
    h.pending.push_back(count);
    assert_eq!(asked(&mut h), 0, "for a technique that is gone");
    h.send(delete("b"));
    assert_eq!(asked(&mut h), 1, "and Delete asks again");
}

// The command dropped the second as re-entry: the technique stayed and the
// page said it couldn't be deleted.
#[test]
fn a_delete_confirmed_while_another_cleans_up_runs_after_it() {
    let mut h = Harness::library(vec![stored("Twang", &[]), stored("Belting", &[])]);
    h.settle();

    h.delete_card("Twang");
    h.answer(DialogResult::Confirmed(true));
    h.run_effects(); // its media cleanup parks
    assert_eq!(h.cleanups.len(), 1);
    assert!(!h.shows("Twang"));
    assert!(h.screen.vm.delete_technique().running());

    h.delete_card("Belting");
    h.answer(DialogResult::Confirmed(true));
    assert!(h.pending.is_empty(), "it waits for the first");
    h.settle();

    assert!(!h.shows("Belting"));
    assert!(h
        .services
        .technique_repo
        .list_techniques()
        .unwrap()
        .is_empty());
    assert_eq!(h.screen.snack(), None);
    assert!(!h.shows(DELETE_FAILED));
}

#[test]
fn a_delete_that_fails_says_so_and_keeps_the_card() {
    let repo = FakeRepo::with(vec![technique("a", "Twang", &[])]);
    let mut h = Harness::fake(&repo);
    h.settle();
    repo.refuse_writes.store(true, Ordering::SeqCst);
    h.send(Message::DeleteConfirmed {
        id: "a".into(),
        confirmed: true,
    });
    h.settle();
    assert!(h.shows("Twang"));
    assert_eq!(h.screen.snack(), Some(DELETE_FAILED));
}

#[test]
fn a_remote_change_to_a_technique_reloads_the_list() {
    let repo = FakeRepo::with(vec![technique("a", "Twang", &[])]);
    let mut h = Harness::fake(&repo);
    h.settle();
    repo.set(vec![technique("a", "Twang (renamed)", &[])]);
    h.send(Message::RemoteApplied(remote(
        &[("practices", "P1")],
        &["P1"],
        &[],
    )));
    assert!(h.pending.is_empty(), "no technique touched");
    h.send(Message::RemoteApplied(remote(
        &[("techniques", "a")],
        &[],
        &["a"],
    )));
    h.settle();
    assert!(h.shows("Twang (renamed)"));
}

#[test]
fn a_card_shows_its_examples_and_at_most_three_tags() {
    use vocara_model::models::technique_media::{TechniqueMedia, TechniqueMediaKind};
    let mut t = technique("a", "Twang", &["One", "Two", "Three", "Four", "Five"]);
    let clip = |kind| TechniqueMedia {
        id: "m".into(),
        path: "p".into(),
        kind,
        label: String::new(),
        added_at: t.created_at,
    };
    t.media = vec![
        clip(TechniqueMediaKind::Audio),
        clip(TechniqueMediaKind::Video),
    ];
    let repo = FakeRepo::with(vec![t]);
    let mut h = Harness::fake(&repo);
    h.settle();
    assert!(h.shows("Three"));
    assert!(!h.shows("Four"));
    assert!(h.shows("+2"));
    // Any video shows the video glyph, with the clip count.
    assert!(h.shows(&glyph(Icon::Video)));
    assert!(!h.shows(&glyph(Icon::Music2)));
    assert!(h.shows("2"));
}

#[test]
fn hovering_a_card_draws_it_differently() {
    let mut h = Harness::library(vec![stored("Twang", &[])]);
    h.settle();
    let snapshot = |h: &Harness, cursor: Option<Point>| {
        let mut ui = h.ui();
        if let Some(at) = cursor {
            ui.point_at(at);
            let _ = ui.simulate([iced::Event::Mouse(mouse::Event::CursorMoved {
                position: at,
            })]);
        }
        ui.snapshot(&theme::app_theme()).expect("snapshot")
    };
    let card = h.find("Twang").expect("the card");
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("card.png");
    assert!(snapshot(&h, None).matches_image(&path).expect("write"));
    assert!(!snapshot(&h, Some(card.center()))
        .matches_image(&path)
        .expect("compare"));
    assert!(snapshot(&h, Some(Point::new(1400.0, 850.0)))
        .matches_image(&path)
        .expect("compare"));
}

/// A tag of about 40 characters.
const LONG_TAG: &str = "Longtag for the support of a held belt mix";

/// Whether a tooltip comes below the text centred at `at` once the pointer,
/// resting at `from` (a card it lifted), moves on there: how much of the
/// window below the text's row changes from just after the pointer got
/// there to when a tip would be all in. (A tip over the tag menu is the
/// menu's own fill, so it does not show by its fill; and the row's own
/// hover is above it.)
fn tip_comes(h: &Harness, from: Option<Point>, at: Point) -> bool {
    use crate::ui::core::widgets::animated::testing::{near, Frames, MS};
    let mut window = Frames::new(WIDE);
    let t0 = iced::time::Instant::now();
    if let Some(from) = from {
        window.point_at(from);
    }
    window.frame(h.screen.view(), &[], t0);
    window.frame(h.screen.view(), &[], t0 + 300 * MS);
    window.point_at(at);
    window.frame(h.screen.view(), &[], t0 + 316 * MS);
    // Below the row (a 24 px menu row, a 22 px button, an 18 px chip).
    let below = at.y as usize + 13;
    let points: Vec<Point> = (below..WIDE.height as usize)
        .flat_map(|y| (0..WIDE.width as usize).map(move |x| Point::new(x as f32, y as f32)))
        .collect();
    let early: Vec<Color> = points.iter().map(|&p| window.pixel(p)).collect();
    window.frame(h.screen.view(), &[], t0 + 700 * MS);
    let changed = points
        .iter()
        .zip(early)
        .filter(|(&p, before)| !near(window.pixel(p), *before))
        .count();
    changed > 40
}

// The tag filter's button sat in a 200 px container: a long tag's label ran
// into the chevron, which shrank to a dot. The button's own cap cuts the
// label with "…", keeps the chevron, and reads the tag whole in a tooltip.
#[test]
fn a_long_active_tag_is_cut_in_the_filter_button_and_reads_whole_in_its_tip() {
    use crate::ui::core::widgets::controls::POPUP_CHROME_WIDTH;
    let mut h = Harness::library(vec![stored("Twang", &[LONG_TAG]), stored("Belt", &["EVT"])]);
    h.settle();
    h.send(Message::PickTag(Some(LONG_TAG.into())));
    // The page's first: the heading's button.
    let label = h.find(LONG_TAG).expect("the button's label");
    assert!(
        label.width <= TAG_FILTER_MAX_WIDTH - POPUP_CHROME_WIDTH + 0.5,
        "{label:?} leaves the chevron its room"
    );
    assert!(tip_comes(&h, None, label.center()));
}

// The tag menu cut a long tag with "…", and nothing in it read it whole.
#[test]
fn a_cut_tag_in_the_tag_menu_reads_whole_in_a_tooltip() {
    let mut h = Harness::library(vec![stored("Twang", &[LONG_TAG]), stored("Belt", &["EVT"])]);
    h.settle();
    h.click("All tags");
    assert!(h.screen.tag_menu_open());
    // The menu's entries come after the page's texts.
    let entry = |label: &str| {
        let last = h.count(label) - 1;
        h.ui()
            .find(nth(label, last))
            .expect("the menu's entry")
            .bounds()
    };
    let long = entry(LONG_TAG);
    assert!(long.width < MENU_WIDTH, "cut: {long:?}");
    assert!(tip_comes(&h, None, long.center()), "cut");
    let short = entry("EVT");
    assert!(!tip_comes(&h, None, short.center()), "whole");
}

// Filtered by its fifth tag, a card showed its first three and "+2": the
// tag it matched by was hidden, and so was the chip that clears the filter.
// The tag it is filtered by comes first, the rest after it where they fit
// whole; and a tag is cut in the middle on a card, as in the filter's
// button, so the two read alike.
#[test]
fn a_card_filtered_by_a_late_tag_shows_that_tag_first_cut_in_the_middle() {
    let tags = ["Classical", "EVT", "Voice quality", "Twang", "Theatre"];
    let mut h = Harness::library(vec![stored("Belt", &tags)]);
    h.settle();
    h.send(Message::PickTag(Some("Theatre".into())));
    // The filter's button, then the card's chip.
    assert_eq!(h.count("Theatre"), 2);
    let first = h.ui().find(nth("Theatre", 1)).expect("the card's chip");
    let classical = h.find("Classical").expect("the next chip");
    assert!(
        first.bounds().x < classical.x,
        "first: {:?}",
        first.bounds()
    );
    assert!(h.shows("EVT"));
    assert!(!h.shows("Voice quality"), "into the overflow");
    assert!(h.shows("+2"));

    let tags = ["Classical", "EVT", "Voice quality", "Twang", LONG_TAG];
    let mut h = Harness::library(vec![stored("Belt", &tags)]);
    h.settle();
    h.send(Message::PickTag(Some(LONG_TAG.into())));
    assert_eq!(h.count(LONG_TAG), 2);
    let first = h.ui().find(nth(LONG_TAG, 1)).expect("the card's chip");
    assert!(h.shows("+4"), "no room for another chip");
    // The chip's text, cut in the middle as the button's is (the button's
    // first).
    let mut seen = 0;
    let middle = h.ui().find(move |candidate: Candidate<'_>| {
        let Candidate::Text { content, .. } = &candidate else {
            return None;
        };
        let cut = content.starts_with("Longtag")
            && content.contains('\u{2026}')
            && content.ends_with("mix");
        seen += usize::from(cut);
        (cut && seen == 2).then(|| Target::from(candidate))
    });
    let middle = middle.expect("the chip cut in the middle");
    assert_eq!(middle.bounds().x, first.bounds().x);
}

// A long tag menu opened at its top: the checked tag, late in the list,
// was out of sight, and nothing showed that the menu scrolled. It opens
// scrolled to the checked row, and is cut half a row into a row, as the
// app's other scrolling menus are.
#[test]
fn a_long_tag_menu_opens_at_its_checked_tag_cut_half_a_row_in() {
    let techniques = (1..=30)
        .map(|i| stored(&format!("Technique {i}"), &[&format!("Tag {i:02}")]))
        .collect();
    let mut h = Harness::library(techniques);
    h.settle();
    h.send(Message::PickTag(Some("Tag 28".into())));
    h.send(Message::OpenTagMenu);
    assert!(h.screen.tag_menu_open());
    // The menu's entries come after the page's texts.
    let last = h.count("Tag 28") - 1;
    let entry = h.ui().find(nth("Tag 28", last)).expect("the menu's entry");
    let shown = entry.visible_bounds().expect("the checked tag in sight");
    assert!(
        shown.height >= entry.bounds().height - 0.5,
        "whole: {shown:?}"
    );
    let first = h
        .ui()
        .find(nth("All tags", 0))
        .expect("the menu's first entry");
    assert!(first.visible_bounds().is_none(), "scrolled past the top");

    // 4 px in, "All tags", the 9 px separator, then 24 px rows: opened at
    // its top, the 17th tag's middle is the last within 440 px (the
    // 16th's, under "Untagged" too).
    assert_eq!(
        tag_menu_cap(1, 30, 0),
        4.0 + 24.0 + 9.0 + 16.0 * 24.0 + 12.0
    );
    assert_eq!(
        tag_menu_cap(2, 30, 0),
        4.0 + 48.0 + 9.0 + 15.0 * 24.0 + 12.0
    );
    // A menu that fits keeps its whole height.
    assert_eq!(tag_menu_cap(1, 3, 3), 440.0);
}

// A long tag menu showed that it scrolled only when it opened at its top:
// opened at a checked tag at its end, it opened scrolled to its end with a
// whole row at its top, and nothing said that "All tags" lay above. Each
// end that hides more cuts a row now, wherever it opens.
#[test]
fn a_long_tag_menu_cuts_a_row_at_each_end_that_hides_more() {
    let techniques = (1..=30)
        .map(|i| stored(&format!("Technique {i}"), &[&format!("Tag {i:02}")]))
        .collect();
    let mut h = Harness::library(techniques);
    h.settle();
    let labels: Vec<String> = std::iter::once("All tags".to_string())
        .chain((1..=30).map(|i| format!("Tag {i:02}")))
        .collect();
    for (checked, top_hides, bottom_hides) in [
        (None, false, true),
        (Some("Tag 15"), true, true),
        (Some("Tag 30"), true, false),
    ] {
        h.send(Message::PickTag(checked.map(String::from)));
        h.send(Message::OpenTagMenu);
        // The menu's rows in sight, top to bottom (each label's last text
        // is the menu's), and whether each is cut.
        let shown: Vec<(&str, bool)> = labels
            .iter()
            .filter_map(|label| {
                let last = h.count(label) - 1;
                let entry = h.ui().find(nth(label, last)).expect("the menu's entry");
                let shown = entry.visible_bounds()?;
                Some((label.as_str(), shown.height < entry.bounds().height - 0.5))
            })
            .collect();
        let (first, last) = (shown[0], shown[shown.len() - 1]);
        assert_eq!(first.1, top_hides, "{checked:?}: the top, {first:?}");
        assert_eq!(last.1, bottom_hides, "{checked:?}: the bottom, {last:?}");
        assert_eq!(first.0 == "All tags", !top_hides, "{checked:?}");
        assert_eq!(last.0 == "Tag 30", !bottom_hides, "{checked:?}");
        if let Some(checked) = checked {
            let whole = shown.iter().any(|&(label, cut)| label == checked && !cut);
            assert!(whole, "{checked} in sight, whole: {shown:?}");
        }
        h.send(Message::DismissTagMenu);
    }
}

// While a cut tag's tip showed in the tag menu, the menu reported nothing
// of the pointer (iced asks only the innermost overlay, the tip, which
// takes no input): the cards under the menu had the real cursor, drew
// their hover (a card's trash under the menu) and set the pointer's shape.
#[test]
fn while_a_tags_tip_shows_in_the_tag_menu_the_cards_beneath_have_no_pointer() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    // Enough cards for some to lie under the menu.
    let techniques = (0..12)
        .map(|i| stored(&format!("Technique {i}"), &[LONG_TAG]))
        .collect();
    let mut h = Harness::library(techniques);
    h.settle();
    h.click("All tags");
    assert!(h.screen.tag_menu_open());
    let last = h.count(LONG_TAG) - 1;
    let entry = h
        .ui()
        .find(nth(LONG_TAG, last))
        .expect("the menu's entry")
        .bounds();
    let mut window = Frames::new(WIDE);
    let t0 = iced::time::Instant::now();
    window.frame(h.screen.view(), &[], t0);
    window.frame(h.screen.view(), &[], t0 + 300 * MS);
    window.point_at(entry.center());
    window.frame(h.screen.view(), &[], t0 + 316 * MS);
    let menus = window.interaction();
    let entered = window.pixels().to_vec();
    window.frame(h.screen.view(), &[], t0 + 700 * MS);
    let tip = entered
        .chunks(4)
        .zip(window.pixels().chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(tip > 40, "the tip shows: {tip} pixels");
    assert_eq!(window.interaction(), menus, "the menu's, under its tip");
    window.frame(h.screen.view(), &[], t0 + 1300 * MS);
    assert_eq!(window.interaction(), menus);
    // Beside the menu, left of it and above the tip, where the card under
    // the entry shows: nothing changed, the card drew no hover.
    let w = WIDE.width as usize;
    let (x0, x1) = (entry.x as usize - 120, entry.x as usize - 30);
    let (y0, y1) = (60, (entry.y + entry.height) as usize + 4);
    let hovered = (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (y * w + x) * 4))
        .filter(|&i| entered[i..i + 4] != window.pixels()[i..i + 4])
        .count();
    assert_eq!(hovered, 0, "the card beneath drew its hover");
}

// The highlighted chip read as a toggle, but a second tap on it did
// nothing: only the filter's menu cleared the filter. It shows every
// technique again, which its tooltip says.
#[test]
fn a_tap_on_the_active_tag_chip_shows_every_technique() {
    let mut h = Harness::library(vec![stored("Twang", &["EVT"]), stored("Curbing", &["CVT"])]);
    h.settle();
    // Over the card first: it lifts.
    let card = h.find("Twang").map(|name| name.center());
    let chip = h.find("EVT").expect("the card's chip");
    assert!(!tip_comes(&h, card, chip.center()), "no tip");
    assert_eq!(h.click("EVT"), vec![Message::TapTag("EVT".into())]);
    assert_eq!(h.screen.vm.active_tag(), Some("EVT"));
    assert!(!h.shows("Curbing"));
    // The filter button names it first; then the chip, now highlighted.
    let chip = h.ui().find(nth("EVT", 1)).expect("the chip").bounds();
    assert!(tip_comes(&h, card, chip.center()), "its tip");
    assert_eq!(h.click_nth("EVT", 1), vec![Message::TapTag("EVT".into())]);
    assert_eq!(h.screen.vm.active_tag(), None);
    assert!(h.shows("Curbing"));
}

/// Whether the tooltip that comes with the pointer resting at `at` reads
/// `tip` (no text of the page read it before).
fn tip_reads(h: &Harness, at: Point, tip: &str) -> bool {
    use crate::ui::core::widgets::animated::testing::MS;
    let frame = |at| iced::Event::Window(iced::window::Event::RedrawRequested(at));
    let moved = iced::Event::Mouse(mouse::Event::CursorMoved { position: at });
    let mut ui = h.ui();
    if ui.find(tip).is_ok() {
        return false;
    }
    let t0 = iced::time::Instant::now();
    ui.point_at(at);
    let _ = ui.simulate([moved.clone(), moved, frame(t0), frame(t0 + 300 * MS)]);
    ui.find(tip).is_ok()
}

// The active chip's tip said only "Show all techniques": a long tag the
// chip cut with "…" could not be read whole on its card, as every other
// chip's tip reads it.
#[test]
fn a_cut_active_tag_chip_s_tip_reads_the_tag_whole_and_what_a_tap_does() {
    let mut h = Harness::library(vec![stored("Twang", &[LONG_TAG]), stored("Belt", &["EVT"])]);
    // The smallest window, whose cards are too narrow for the long tag.
    h.size = crate::app::MIN_WINDOW_SIZE;
    h.settle();
    let whole = format!("{LONG_TAG}\n{SHOW_ALL_TIP}");
    for tag in [LONG_TAG, "EVT"] {
        h.send(Message::PickTag(Some(tag.into())));
        // The filter button names it first; then the chip.
        let chip = h.ui().find(nth(tag, 1)).expect("the chip").bounds();
        if tag == LONG_TAG {
            assert!(tip_reads(&h, chip.center(), &whole), "{tag}");
        } else {
            // Read whole on the chip, its tip says what a tap does alone.
            assert!(!tip_reads(
                &h,
                chip.center(),
                &format!("{tag}\n{SHOW_ALL_TIP}")
            ));
            assert!(tip_reads(&h, chip.center(), SHOW_ALL_TIP), "{tag}");
        }
    }
}
