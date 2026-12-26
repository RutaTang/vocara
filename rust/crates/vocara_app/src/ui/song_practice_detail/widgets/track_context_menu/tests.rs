//! The menus' tests: `track_context_menu_test.dart`, the tints (against
//! values Flutter's own `HSLColor` produced), and the host's placement and
//! dismissal.

use crate::ui::core::text;
use iced::keyboard::key::Named;
use iced::widget::{column, container};
use iced::{keyboard, Settings};
use iced_test::simulator;
use std::sync::Arc;
use vocara_model::models::audio_fx::{TrackFx, TrackSend};
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::util::dart_date_time::DateTime;

use super::*;

fn at() -> DateTime {
    DateTime::utc_ymd(2026, 1, 1)
}
use crate::ui::song_practice_detail::widgets::live_ui::{
    self, move_to, press, release, right_click, LiveUi,
};

fn vocal() -> TrackMenu {
    TrackMenu {
        is_vocal: true,
        can_split: true,
        ..TrackMenu::default()
    }
}

/// Whether `menu` shows `label`.
fn shows<M: Clone + 'static>(menu: Element<'static, M>, label: &str) -> bool {
    let mut ui = simulator(menu);
    ui.find(label).is_ok()
}

// ---------------------------------------------- track_context_menu_test

#[test]
fn hides_extract_backing_when_the_engine_is_unavailable() {
    // The screen passes canSeparate: track.isReference &&
    // vm.separationAvailable, so an unavailable engine reaches the menu as
    // can_separate: false.
    let menu = TrackMenu::default();
    assert!(!shows(track_context_menu(&menu), EXTRACT_BACKING));
    assert!(!shows(track_context_menu(&menu), REEXTRACT_BACKING));
}

#[test]
fn shows_extract_backing_when_the_engine_is_available() {
    let menu = TrackMenu {
        can_separate: true,
        ..TrackMenu::default()
    };
    assert!(shows(track_context_menu(&menu), EXTRACT_BACKING));
    let again = TrackMenu {
        reseparate: true,
        ..menu
    };
    assert!(shows(track_context_menu(&again), REEXTRACT_BACKING));
}

#[test]
fn offers_export_take_for_a_vocal_lane_with_audio() {
    let menu = TrackMenu {
        can_export: true,
        ..vocal()
    };
    assert!(shows(track_context_menu(&menu), "Export take…"));
}

#[test]
fn offers_export_track_for_a_backing_lane_with_audio() {
    let menu = TrackMenu {
        can_export: true,
        ..TrackMenu::default()
    };
    assert!(shows(track_context_menu(&menu), EXPORT_BACKING));
}

#[test]
fn hides_export_for_a_lane_with_no_audio() {
    assert!(!shows(track_context_menu(&vocal()), "Export take…"));
    assert!(!shows(track_context_menu(&vocal()), EXPORT_BACKING));
}

#[test]
fn offers_add_audio_clip_at_playhead_on_a_vocal_lane() {
    // The click-to-upload twin of dropping audio onto the lane.
    let mut ui = simulator(track_context_menu(&vocal()));
    ui.click("Add audio clip at playhead…").expect("the row");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![TrackAction::AddClip]
    );
}

#[test]
fn hides_add_audio_clip_on_a_backing_lane() {
    // Clips are a takes feature.
    assert!(!shows(
        track_context_menu(&TrackMenu::default()),
        "Add audio clip at playhead…"
    ));
}

#[test]
fn offers_export_clip_and_runs_the_action() {
    let mut ui = simulator(clip_context_menu());
    ui.click(EXPORT_CLIP).expect("the row");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![ClipAction::Export]
    );
}

// "Export audio…" stood over "Delete track…", and neither said which of the
// two backings: each names what it acts on.
#[test]
fn a_lane_menus_export_and_delete_name_the_same_thing() {
    let menu = |is_vocal, is_original| TrackMenu {
        is_vocal,
        is_original,
        can_export: true,
        ..TrackMenu::default()
    };
    for (is_vocal, is_original, export, delete, of) in [
        (true, false, EXPORT_TAKE, DELETE_TAKE, "take\u{2026}"),
        (
            false,
            false,
            EXPORT_BACKING,
            DELETE_BACKING,
            "backing track\u{2026}",
        ),
        (
            false,
            true,
            EXPORT_ORIGINAL,
            DELETE_ORIGINAL,
            "original\u{2026}",
        ),
    ] {
        let menu = menu(is_vocal, is_original);
        assert!(shows(track_context_menu(&menu), export));
        assert!(shows(track_context_menu(&menu), delete));
        assert!(shows(strip_track_menu(&menu), delete));
        assert!(export.ends_with(of) && delete.ends_with(of));
    }
    assert!(shows(clip_context_menu(), EXPORT_CLIP) && shows(clip_context_menu(), DELETE_CLIP));
}

// A right-click on a note opened its editor, a dialog, where one on a
// technique marker opened a menu. It opens one like it: what it is on as a
// header, then its rows.
#[test]
fn a_notes_menu_edits_or_asks_to_delete_it() {
    for (label, action) in [
        (EDIT_NOTE, MarkerAction::EditNote("n1".into())),
        (DELETE_NOTE, MarkerAction::DeleteNote("n1".into())),
    ] {
        let mut ui = simulator(note_menu("Breathe low", "0:12", "n1"));
        assert!(ui.find("Breathe low").is_ok() && ui.find("0:12").is_ok());
        ui.click(label).expect(label);
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), vec![action]);
    }
    // Headed as a marker's menu is.
    let mut note = simulator(note_menu("Belt", "0:12", "n1"));
    let mut marker = simulator(technique_marker_menu("Belt", "0:12", "m1", Some("t1")));
    for text in ["Belt", "0:12"] {
        assert_eq!(
            note.find(text).expect(text).bounds(),
            marker.find(text).expect(text).bounds(),
            "{text}"
        );
    }
}

// ------------------------------------------------------- the rows

#[test]
fn vocal_only_rows_follow_the_lane_kind() {
    let rows = [
        ADD_NOTE_AT_PLAYHEAD,
        ADD_TECHNIQUE_AT_PLAYHEAD,
        "Add audio clip at playhead…",
        "Duplicate",
        "Split at playhead",
    ];
    for row in rows {
        assert!(shows(track_context_menu(&vocal()), row), "{row}");
        assert!(
            !shows(track_context_menu(&TrackMenu::default()), row),
            "{row}"
        );
    }
    // Merge needs a lane below, and a vocal lane.
    let below = TrackMenu {
        can_merge_down: true,
        ..vocal()
    };
    assert!(shows(track_context_menu(&below), "Merge with take below"));
    assert!(!shows(
        track_context_menu(&vocal()),
        "Merge with take below"
    ));
    let backing_below = TrackMenu {
        can_merge_down: true,
        ..TrackMenu::default()
    };
    assert!(!shows(
        track_context_menu(&backing_below),
        "Merge with take below"
    ));
    // The delete row names what goes.
    assert!(shows(track_context_menu(&vocal()), DELETE_TAKE));
    assert!(shows(
        track_context_menu(&TrackMenu::default()),
        DELETE_BACKING
    ));
    assert!(!shows(
        track_context_menu(&TrackMenu::default()),
        DELETE_TAKE
    ));
    // Always: the color caption, rename and re-analyze.
    for row in ["Color", RENAME, "Re-analyze waveform"] {
        assert!(shows(track_context_menu(&vocal()), row), "{row}");
    }
}

#[test]
fn each_row_reports_its_action() {
    let menu = TrackMenu {
        can_merge_down: true,
        can_export: true,
        ..vocal()
    };
    for (label, action) in [
        (RENAME, TrackAction::Rename),
        (ADD_NOTE_AT_PLAYHEAD, TrackAction::AddNote),
        (ADD_TECHNIQUE_AT_PLAYHEAD, TrackAction::AddTechnique),
        ("Duplicate", TrackAction::Duplicate),
        ("Split at playhead", TrackAction::Split),
        ("Merge with take below", TrackAction::MergeDown),
        (EXPORT_TAKE, TrackAction::Export),
        ("Re-analyze waveform", TrackAction::Reanalyze),
        (DELETE_TAKE, TrackAction::Delete),
    ] {
        let mut ui = simulator(track_context_menu(&menu));
        ui.click(label).expect(label);
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), vec![action]);
    }
    let mut ui = simulator(track_context_menu(&TrackMenu {
        can_separate: true,
        ..TrackMenu::default()
    }));
    ui.click(EXTRACT_BACKING).expect("the row");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![TrackAction::Separate]
    );
}

// At a take's edge "Split at playhead" was offered as any other row, then
// refused in a toast.
#[test]
fn a_row_that_cannot_act_is_greyed_and_takes_no_press() {
    let menu = TrackMenu {
        can_split: false,
        ..vocal()
    };
    let mut ui = simulator(track_context_menu(&menu));
    ui.click("Split at playhead").expect("still listed");
    assert_eq!(ui.into_messages().count(), 0);
    let row = MenuRow::new("x", ()).enabled(false);
    assert_eq!(row.color(), Studio::TEXT_DISABLED);
    assert_eq!(row.icon_color(), Studio::TEXT_DISABLED);
    assert_eq!(row.danger(true).color(), Studio::TEXT_DISABLED);
}

#[test]
fn the_bus_menu_offers_color_rename_duplicate_and_delete() {
    for (label, action) in [
        (RENAME, BusAction::Rename),
        ("Duplicate", BusAction::Duplicate),
        (DELETE_BUS, BusAction::Delete),
    ] {
        let mut ui = simulator(bus_context_menu(&BusMenu::default()));
        assert!(ui.find("Color").is_ok());
        ui.click(label).expect(label);
        assert_eq!(ui.into_messages().collect::<Vec<_>>(), vec![action]);
    }
    for absent in [
        "Split at playhead",
        "Re-analyze waveform",
        ADD_NOTE_AT_PLAYHEAD,
    ] {
        assert!(!shows(bus_context_menu(&BusMenu::default()), absent));
    }
}

/// The track menu in a 1000 × 800 window, at its top-left.
fn menu_ui(menu: &TrackMenu) -> iced_test::Simulator<'static, TrackAction> {
    iced_test::Simulator::with_size(
        Settings::default(),
        Size::new(1000.0, 800.0),
        column![track_context_menu(menu)],
    )
}

/// A backing's menu, its automatic colour the backing's grey.
fn backing() -> TrackMenu {
    TrackMenu {
        auto_color: Some(Studio::TRACK_BACKING),
        ..TrackMenu::default()
    }
}

#[test]
fn the_color_grid_is_auto_then_the_palette_and_a_swatch_picks_its_tint() {
    // A backing's first swatch, the automatic pill, sits under the caption,
    // the menu's padding and the grid's own in; each palette swatch after
    // it a swatch and its gap on. A take's grid is the palette alone.
    for (menu, first) in [(backing(), AUTO_SWATCH_WIDTH + SWATCH_GAP), (vocal(), 0.0)] {
        let mut ui = menu_ui(&menu);
        let caption = ui.find("Color").expect("the caption").bounds();
        let top = caption.y + caption.height + 8.0;
        let left = MENU_PADDING + COLOR_GRID_PADDING.left;
        let row = top + SWATCH / 2.0;
        if menu.auto_color.is_some() {
            let auto = ui.find(AUTO).expect("the automatic swatch").bounds();
            assert!((auto.center_x() - (left + AUTO_SWATCH_WIDTH / 2.0)).abs() < 1.0);
            assert!((auto.center_y() - row).abs() < 1.0);
        } else {
            assert!(ui.find(AUTO).is_err(), "a take offers no Auto");
        }
        let swatch = |i: usize| {
            let x = left + first + i as f32 * (SWATCH + SWATCH_GAP);
            Point::new(x + SWATCH / 2.0, row)
        };
        for (i, &value) in TRACK_COLOR_PALETTE.iter().enumerate() {
            let mut ui = menu_ui(&menu);
            // Probe the swatch's centre.
            ui.point_at(swatch(i));
            let _ = ui.simulate(iced_test::simulator::click());
            assert_eq!(
                ui.into_messages().collect::<Vec<_>>(),
                vec![TrackAction::PickColor(Some(value))],
                "swatch {i}"
            );
        }
    }
    // The automatic swatch clears the tint.
    let mut ui = menu_ui(&TrackMenu {
        current_color_value: Some(TRACK_COLOR_PALETTE[2]),
        ..backing()
    });
    ui.click(AUTO).expect("the automatic swatch");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![TrackAction::PickColor(None)]
    );
    let mut ui = simulator(bus_context_menu(&BusMenu::default()));
    ui.click(AUTO).expect("the bus's automatic swatch");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![BusAction::PickColor(None)]
    );
}

#[test]
fn the_palette_is_the_designs_track_colours() {
    let palette: Vec<Color> = TRACK_COLOR_PALETTE.iter().map(|&v| argb(v)).collect();
    assert_eq!(palette, Studio::TRACK_COLORS);
}

#[test]
fn the_lanes_colour_is_ringed_whether_stored_or_the_default() {
    let selected = |s: &[Swatch]| -> Vec<usize> {
        s.iter()
            .enumerate()
            .filter(|(_, s)| s.selected)
            .map(|(i, _)| i)
            .collect()
    };
    let auto = Some(Studio::TRACK_BACKING);
    // No tint: the automatic swatch, in the lane's default colour.
    let s = swatches(None, auto);
    assert_eq!(selected(&s), [0]);
    assert_eq!((s[0].color, s[0].value), (Studio::TRACK_BACKING, None));
    assert_eq!(s.len(), 1 + TRACK_COLOR_PALETTE.len());
    // A palette tint: its swatch.
    let s = swatches(Some(TRACK_COLOR_PALETTE[3]), auto);
    assert_eq!(selected(&s), [4]);
    // A tint an earlier palette stored: shown, ringed, after the palette.
    let s = swatches(Some(0xFF5B8DEF), auto);
    assert_eq!(selected(&s), [1 + TRACK_COLOR_PALETTE.len()]);
    assert_eq!(s.last().map(|s| s.value), Some(Some(0xFF5B8DEF)));
    // A take: no automatic swatch, its colour ringed on the palette.
    let s = swatches(Some(TRACK_COLOR_PALETTE[1]), None);
    assert_eq!(s.len(), TRACK_COLOR_PALETTE.len());
    assert!(s.iter().all(|s| s.value.is_some()));
    assert_eq!(selected(&s), [1]);
}

#[test]
fn a_swatch_answers_the_pointer() {
    let rest = swatch_outline(false, false);
    let hover = swatch_outline(false, true);
    let ring = swatch_outline(true, false);
    assert_ne!(hover, rest, "a hovered swatch shows it");
    assert_ne!(hover, ring, "and is not taken for the current one");
    assert_eq!(swatch_outline(true, true), ring);
}

#[test]
fn the_menu_is_its_fixed_width() {
    let mut ui = menu_ui(&vocal());
    let rename = ui.find(RENAME).expect("the row").bounds();
    // The row's label starts after the menu's padding, the row's 8 px
    // inset, a 14 px icon and an 8 px gap; the row is 26 px tall, its label
    // centred in it.
    assert!(
        (rename.x - (MENU_PADDING + 8.0 + MENU_ICON + 8.0)).abs() < 0.5,
        "{rename:?}"
    );
    assert_eq!(rename.height, 16.0, "{rename:?}");
    assert_eq!(MENU_WIDTH, 268.0);
    assert_eq!(MENU_ROW_HEIGHT, 26.0);
}

// ------------------------------------------------------- the studio menu

#[derive(Debug, Clone, PartialEq)]
enum Pick {
    A,
    B,
    New,
}

#[test]
fn the_studio_menu_marks_the_selected_item_and_reports_taps() {
    let items = || {
        vec![
            StudioMenuItem::new("Tender", Pick::A).selected(true),
            StudioMenuItem::new("Powerful", Pick::B).subtitle("Belted"),
            StudioMenuItem::new("New interpretation", Pick::New)
                .icon(Icon::Plus)
                .divider(true),
        ]
    };
    let mut ui = simulator(studio_menu(items(), 224.0));
    assert!(ui.find("Belted").is_ok());
    ui.click("Powerful").expect("the row");
    ui.click("New interpretation").expect("the row");
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![Pick::B, Pick::New]
    );
    // The selected row carries a check (its label stays primary); a danger
    // row reads in the record text colour, its icon too.
    assert_eq!(
        MenuRow::new("x", ()).selected(true).color(),
        Studio::TEXT_PRIMARY
    );
    assert_eq!(
        MenuRow::new("x", ()).selected(true).danger(true).color(),
        Studio::RECORD_TEXT
    );
    assert_eq!(
        MenuRow::new("x", ()).danger(true).icon_color(),
        Studio::RECORD_TEXT
    );
    assert_eq!(MenuRow::new("x", ()).color(), Studio::TEXT_PRIMARY);
    assert_eq!(MenuRow::new("x", ()).icon_color(), Studio::TEXT_SECONDARY);
    let mut ui = simulator(studio_menu(items(), 224.0));
    assert!(ui
        .find(char::from(Icon::Check).to_string().as_str())
        .is_ok());
}

// The inspector's Output and Send menus list the buses by name, grown to
// the longest up to a cap, past which a name was cut in the middle with no
// tooltip: it could be read whole nowhere in the menu. Cut, a row shows it
// whole in a tip; whole, it has none.
#[test]
fn a_studio_menus_row_cut_short_shows_its_name_whole_in_a_tooltip() {
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in;
    use iced::{Point, Size};
    use iced_test::selector::{Candidate, Target};
    let long = "An Extremely Long Reverb Hall Bus Name That Goes On Past The Widest Menu";
    let items = || {
        vec![
            StudioMenuItem::new("Master", Pick::A).selected(true),
            StudioMenuItem::new(long, Pick::B),
        ]
    };
    let width = studio_menu_width(&items(), 224.0);
    assert_eq!(width, STUDIO_MENU_MAX_WIDTH, "capped");
    let view = || studio_menu(items(), width);
    let mut ui = simulator(view());
    let cut = ui
        .find(|candidate: Candidate<'_>| match &candidate {
            Candidate::Text { content, .. }
                if content.contains('\u{2026}') && content.ends_with("Menu") =>
            {
                Some(Target::from(candidate))
            }
            _ => None,
        })
        .expect("the long name, cut in the middle")
        .bounds();
    let master = ui.find("Master").expect("Master").bounds();
    let size = Size::new(800.0, 400.0);
    assert!(tip_fades_in(size, cut.center(), view), "cut: its tip");
    assert!(
        !tip_fades_in(size, Point::new(cut.center_x(), master.center_y()), view),
        "whole: none"
    );
}

// The interpretation menu's current row, cut, showed no tooltip, where the
// same name showed one once another row was current: the mark that opens
// the menu scrolled to the current row (`current_row`) kept the row's
// tooltip from the window.
#[test]
fn a_studio_menus_current_row_cut_short_shows_its_name_whole_too() {
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in;
    use iced::Size;
    use iced_test::selector::{Candidate, Target};
    let long = "A Very Long Interpretation Name That Runs On Past The Menu's Right Edge";
    let items = || {
        vec![
            StudioMenuItem::new("Interpretation 1", Pick::A),
            StudioMenuItem::new(long, Pick::B).selected(true),
        ]
    };
    let width = studio_menu_width(&items(), 224.0);
    let view = || studio_menu(items(), width);
    let mut ui = simulator(view());
    let cut = ui
        .find(|candidate: Candidate<'_>| match &candidate {
            Candidate::Text { content, .. }
                if content.contains('\u{2026}') && content.starts_with("A Very") =>
            {
                Some(Target::from(candidate))
            }
            _ => None,
        })
        .expect("the current row's name, cut in the middle")
        .bounds();
    assert!(tip_fades_in(Size::new(800.0, 400.0), cut.center(), view));
}

// ------------------------------------------------------------ the prompts

#[test]
fn the_rename_and_delete_bus_prompts_say_what_dart_said() {
    let p = rename_dialog("Take 1");
    assert_eq!(p.title, "Rename track");
    assert_eq!(p.hint, "Track name");
    assert_eq!(p.initial.as_deref(), Some("Take 1"));
    assert_eq!(p.confirm_label, "Rename");
    assert_eq!(p.cancel_label, "Cancel");

    let verb = FxBus::new("b1", "Verb", TrackFx::flat());
    let mut p = SongPractice::new("p1", "Song", at(), at());
    p.fx_buses = vec![Arc::new(verb.clone())];
    let d = confirm_delete_bus(&p, &verb);
    assert_eq!(d.title, "Delete \u{201c}Verb\u{201d}?");
    assert_eq!(
        d.body.as_deref(),
        Some("This removes the FX bus and its effects. This cannot be undone.")
    );
    assert_eq!(d.confirm_label, "Delete");
    assert!(d.destructive);
}

// The delete-bus question said a bus "re-routes anything feeding it to
// Master", while a send into it was removed, not re-routed. It says what
// happens to each, counted.
#[test]
fn the_delete_bus_prompt_says_where_outputs_go_and_that_sends_are_removed() {
    use vocara_model::models::audio_fx::TrackSend;
    use vocara_model::models::audio_track::AudioTrackKind;
    let take = |id: &str, out: Option<&str>, send: Option<&str>| {
        Arc::new(AudioTrack {
            bus_id: out.map(str::to_string),
            sends: send.map(|b| TrackSend::new(b, 0.0)).into_iter().collect(),
            ..AudioTrack::new(id, AudioTrackKind::Vocal, id, at())
        })
    };
    let bus = |id: &str, out: Option<&str>, send: Option<&str>| FxBus {
        output_bus_id: out.map(str::to_string),
        sends: send.map(|b| TrackSend::new(b, 0.0)).into_iter().collect(),
        ..FxBus::new(id, id, TrackFx::flat())
    };
    let verb = bus("Verb", None, None);
    let body = |takes: Vec<Arc<AudioTrack>>, buses: Vec<FxBus>| {
        let mut p = SongPractice::new("p1", "Song", at(), at());
        p.vocal_tracks = takes;
        p.fx_buses = std::iter::once(verb.clone())
            .chain(buses)
            .map(Arc::new)
            .collect();
        confirm_delete_bus(&p, &verb).body.unwrap_or_default()
    };
    // An output routed to it, and a send.
    assert_eq!(
        body(
            vec![
                take("t1", Some("Verb"), None),
                take("t2", None, Some("Verb"))
            ],
            Vec::new()
        ),
        "This removes the FX bus and its effects. 1 take routed to it will go to \
         Master. 1 send to it will be removed. This cannot be undone."
    );
    // Takes and buses routed to it, sends from both, and one that feeds
    // another bus, untouched.
    assert_eq!(
        body(
            vec![
                take("t1", Some("Verb"), Some("Verb")),
                take("t2", Some("Verb"), None),
                take("t3", Some("Echo"), Some("Echo")),
            ],
            vec![
                bus("Echo", Some("Verb"), None),
                bus("Hall", None, Some("Verb")),
                bus("Room", Some("Verb"), Some("Verb")),
            ]
        ),
        "This removes the FX bus and its effects. 2 takes and 2 buses routed to it \
         will go to Master. 3 sends to it will be removed. This cannot be undone."
    );
    // Sends alone.
    assert_eq!(
        body(Vec::new(), vec![bus("Hall", None, Some("Verb"))]),
        "This removes the FX bus and its effects. 1 send to it will be removed. This cannot \
         be undone."
    );
}

// ---------------------------------------------------------------- tints

/// `0xAARRGGBB` of a color.
fn hex(c: Color) -> u32 {
    let [r, g, b, a] = c.into_rgba8();
    u32::from_be_bytes([a, r, g, b])
}

#[test]
fn argb_reads_dart_color_ints() {
    assert_eq!(hex(argb(0xFFE3604E)), 0xFFE3604E);
    assert_eq!(argb(0xFFE07A6A), Studio::ACCENT);
    // Only the low 32 bits count.
    assert_eq!(hex(argb(0x1_FFE3604E)), 0xFFE3604E);
    assert_eq!(hex(argb(0x80FF0000)), 0x80FF0000);
}

// A take's default tint is the one the lanes draw by: the palette's colour
// at a hash of its id (FNV-1a of its bytes, `Studio::default_track_color`),
// so the menu's ringed swatch, the lane, the strip, the inspector and Home's
// card agree.
#[test]
fn a_take_keeps_its_default_tint_by_a_hash_of_its_id() {
    for (id, index) in [
        ("t1", 2),
        ("take-01HZX", 0),
        ("abc", 1),
        ("", 2),
        ("é漢", 3),
    ] {
        assert_eq!(
            Studio::default_track_color(id),
            argb(TRACK_COLOR_PALETTE[index]),
            "{id}"
        );
    }
}

#[test]
fn the_selected_border_lifts_the_lane_tint_as_flutter_did() {
    // `selectedLaneColor` run by Flutter's HSLColor on these inputs.
    let cases: [(i64, u32); 21] = [
        (0xFFE3604E, 0xFFF09588),
        (0xFFE2934A, 0xFFEFB884),
        (0xFFD9B44A, 0xFFE9CE81),
        (0xFFB7C44A, 0xFFD0DA7C),
        (0xFF6FB562, 0xFF99D08F),
        (0xFF49B6A8, 0xFF77CFC4),
        (0xFF4AAEC4, 0xFF7CC9DA),
        (0xFF5B8DEF, 0xFF99B9F8),
        (0xFF6F7CE8, 0xFFAAB2F4),
        (0xFF8C7CE8, 0xFFC0B7F5),
        (0xFFB06FE0, 0xFFD1A7EF),
        (0xFFD46BA8, 0xFFE79FC9),
        (0xFFD46172, 0xFFE796A2),
        (0xFFB57C5A, 0xFFCFA287),
        (0xFF8A93A8, 0xFFB0B7CA),
        (0xFF7FB0A0, 0xFFA8CFC2),
        // The backing's accent, and greys (hue 0: the saturation lift
        // tints them red, as in Flutter).
        (0xFFE07A6A, 0xFFEFADA2),
        (0xFF000000, 0xFF252222),
        (0xFFFFFFFF, 0xFFFFFFFF),
        (0xFF808080, 0xFFA89F9F),
        (0xFFF0F0F0, 0xFFFFFFFF),
    ];
    for (base, lifted) in cases {
        assert_eq!(hex(selected_lane_color(argb(base))), lifted, "{base:#x}");
    }
}

// ------------------------------------------------------------- the host

#[test]
fn a_menu_opens_at_the_press_and_stays_inside_the_window() {
    let window = Size::new(1000.0, 700.0);
    let menu = Size::new(268.0, 400.0);
    assert_eq!(
        menu_position(Point::new(40.0, 40.0), menu, window),
        Point::new(40.0, 40.0)
    );
    // Past the right and bottom edges: pulled back inside the margin.
    assert_eq!(
        menu_position(Point::new(900.0, 600.0), menu, window),
        Point::new(1000.0 - 268.0 - 8.0, 700.0 - 400.0 - 8.0)
    );
    // Above or left of the margin: held at it.
    assert_eq!(
        menu_position(Point::new(2.0, -5.0), menu, window),
        Point::new(8.0, 8.0)
    );
    // Taller than the window: held at the top margin.
    assert_eq!(
        menu_position(Point::new(10.0, 10.0), Size::new(268.0, 900.0), window).y,
        8.0
    );
    // A window narrower than the margin (Dart's clamp threw).
    assert_eq!(
        menu_position(Point::new(10.0, 10.0), menu, Size::new(4.0, 4.0)),
        Point::new(8.0, 8.0)
    );
}

#[derive(Debug, Clone, PartialEq)]
enum Host {
    Open,
    Dismiss,
    Menu(TrackAction),
}

/// A 200 × 60 target at (100, 50) opening on a right-click, with the track
/// menu open when `open`.
fn host_view(open: bool) -> Element<'static, Host> {
    let target = iced::widget::mouse_area(
        container(text("target"))
            .width(200)
            .height(60)
            .style(theme::fill(Studio::PANEL)),
    )
    .on_right_press(Host::Open);
    let menu = open.then(|| track_context_menu(&vocal()).map(Host::Menu));
    container(menu_host(target, menu, Host::Dismiss))
        .padding(Padding {
            top: 50.0,
            left: 100.0,
            ..Padding::ZERO
        })
        .into()
}

/// How far a row's label sits from the menu's left edge: the menu's
/// padding, the row's inset, its icon and the gap after it.
const LABEL_IN: f32 = MENU_PADDING + 8.0 + MENU_ICON + 8.0;

#[test]
fn the_host_pops_the_menu_where_it_was_right_clicked() {
    let mut ui = LiveUi::new(Size::new(1000.0, 800.0));
    ui.point_at(Point::new(150.0, 70.0));
    assert_eq!(ui.run(host_view(false), right_click()), vec![Host::Open]);
    // The screen opens the menu: its card's top-left is at the press (the
    // first row's label [`LABEL_IN`] in from it).
    let rename = ui
        .find(host_view(true), RENAME)
        .expect("the menu is open")
        .bounds();
    assert!((rename.x - (150.0 + LABEL_IN)).abs() < 0.5, "{rename:?}");
    assert!(rename.y > 70.0 && rename.y < 70.0 + 140.0, "{rename:?}");
    // A row reports its action.
    ui.point_at(rename.center());
    assert_eq!(
        ui.run(host_view(true), iced_test::simulator::click()),
        vec![Host::Menu(TrackAction::Rename)]
    );
}

/// A row's ⋯ near the window's foot opens its menu pulled up over it, the
/// last rows beside the pointer: a double click on the ⋯ whose hand drifted
/// picked one of them (a take's Delete). What its first click opened takes no second there for
/// a double click's interval. A right click opens the menu too, and a click
/// on a row under the pointer is meant however soon: it is no double click
/// with that.
#[test]
fn a_double_click_on_a_button_its_menu_covers_picks_nothing() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::confirm_dialog::settle;
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse::{Button, Event as Mouse};
    let view = |open: bool| {
        let button = container(text("More")).width(80).height(24);
        let target = iced::widget::mouse_area(button)
            .on_press(Host::Open)
            .on_right_press(Host::Open);
        let menu = open.then(|| track_context_menu(&vocal()).map(Host::Menu));
        track(
            container(menu_host(target, menu, Host::Dismiss))
                .height(Length::Fill)
                .align_y(iced::alignment::Vertical::Bottom),
        )
    };
    // What a click of `button` there, then one of the left `after` it a
    // few pixels on, picked.
    let picked = |button: Button, after: std::time::Duration| {
        last_press::forget();
        let mut window = Frames::new(Size::new(600.0, 600.0));
        window.point_at(Point::new(40.0, 580.0));
        let t0 = iced::time::Instant::now();
        let mut sent = |open: bool, event: Mouse, at: iced::time::Instant| {
            handled_at(at, || {
                window.frame_messages(view(open), &[iced::Event::Mouse(event)], at)
            })
            .1
        };
        let opened = sent(false, Mouse::ButtonPressed(button), t0);
        assert_eq!(opened, [Host::Open]);
        assert_eq!(sent(true, Mouse::ButtonReleased(button), t0 + 60 * MS), []);
        let second = t0 + 60 * MS + after;
        let _ = window.drawn(|| view(true), t0 + 76 * MS, second - MS);
        window.point_at(Point::new(52.0, 576.0));
        let mut sent = |event: Mouse, at: iced::time::Instant| {
            handled_at(at, || {
                window.frame_messages(view(true), &[iced::Event::Mouse(event)], at)
            })
            .1
        };
        assert_eq!(sent(Mouse::ButtonPressed(Button::Left), second), []);
        sent(Mouse::ButtonReleased(Button::Left), second + 40 * MS)
    };
    assert_eq!(picked(Button::Left, 200 * MS), []);
    assert_eq!(picked(Button::Left, settle() * 4 / 5), []);
    let settled = picked(Button::Left, settle() + 100 * MS);
    assert!(matches!(settled[..], [Host::Menu(_)]), "{settled:?}");
    let meant = picked(Button::Right, 200 * MS);
    assert!(matches!(meant[..], [Host::Menu(_)]), "{meant:?}");
}

/// A menu a left click opens at the pointer (a cluster of notes) hangs from
/// it, its first row a few pixels below: a click on that row, on purpose,
/// was taken for a double click's second that had drifted, and did nothing
/// for half a second. One that hardly moved still is. Pulled up over what
/// was clicked, near the window's foot, the menu keeps the wider berth.
#[test]
fn a_quick_pick_of_the_first_row_of_a_menu_at_the_pointer_is_taken() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    let view = |open: bool| {
        let target = iced::widget::mouse_area(
            container(text("2 notes"))
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Host::Open);
        let items = (1..=4)
            .map(|n| StudioMenuItem::new(format!("Note {n}"), TrackAction::Rename))
            .collect();
        let menu = open.then(|| studio_menu(items, STUDIO_MENU_WIDTH).map(Host::Menu));
        track(menu_host(target, menu, Host::Dismiss))
    };
    // The second click `across` and `down` from the first, which came down
    // at `at`.
    let picked = |at: Point, (across, down): (f32, f32)| {
        last_press::forget();
        let mut window = Frames::new(Size::new(600.0, 600.0));
        let click = iced_test::simulator::click().collect::<Vec<_>>();
        let t0 = iced::time::Instant::now();
        window.point_at(at);
        let _ = window.frame(view(false), &[], t0 - 16 * MS);
        let (_, first) = handled_at(t0, || window.frame_messages(view(false), &click, t0));
        assert_eq!(first, [Host::Open]);
        let second = t0 + 250 * MS;
        let _ = window.drawn(|| view(true), t0 + 16 * MS, second - MS);
        window.point_at(at + Vector::new(across, down));
        handled_at(second, || window.frame_messages(view(true), &click, second)).1
    };
    let middle = Point::new(200.0, 200.0);
    for moved in [(5.0, 6.0), (10.0, 12.0), (10.0, 20.0)] {
        let taken = picked(middle, moved);
        assert!(matches!(taken[..], [Host::Menu(_)]), "{moved:?}: {taken:?}");
    }
    // On the row, in the corner nearest the pointer (inside the card's
    // 4 px padding a press picks nothing anyway).
    let corner = MENU_PADDING + 0.2;
    assert_eq!(picked(middle, (corner, corner)), [], "a double click's");
    let foot = Point::new(200.0, 560.0);
    assert_eq!(picked(foot, (10.0, 12.0)), [], "pulled up");
    // Nobody has aimed at a row before the menu is on screen: a second
    // press as far off, held up by a slow frame, is the double click's.
    for frames in 0..3 {
        last_press::forget();
        let mut window = Frames::new(Size::new(600.0, 600.0));
        let click = iced_test::simulator::click().collect::<Vec<_>>();
        let t0 = iced::time::Instant::now();
        window.point_at(middle);
        let (_, first) = handled_at(t0, || window.frame_messages(view(false), &click, t0));
        assert_eq!(first, [Host::Open]);
        for n in 1..=frames {
            let _ = window.frame(view(true), &[], t0 + n * 16 * MS);
        }
        window.point_at(middle + Vector::new(10.0, 12.0));
        let second = t0 + 100 * MS;
        let (_, picked) = handled_at(second, || window.frame_messages(view(true), &click, second));
        assert_eq!(picked, [], "after {frames} frames of it");
    }
}

#[test]
fn a_studio_menu_opens_scrolled_to_its_current_item_each_time() {
    // Opened at its top, a current item far down a long list was checked
    // out of sight (the interpretations' menu).
    let mut ui = LiveUi::new(Size::new(1000.0, 800.0));
    let view = |open: bool| {
        let target = iced::widget::mouse_area(container(text("target")).width(200).height(60))
            .on_right_press(Host::Open);
        let items = (1..=40)
            .map(|n| {
                StudioMenuItem::new(format!("Item {n}"), TrackAction::Rename).selected(n == 33)
            })
            .collect();
        let menu = open.then(|| studio_menu(items, STUDIO_MENU_WIDTH).map(Host::Menu));
        Element::from(menu_host(target, menu, Host::Dismiss))
    };
    let shown = |ui: &mut LiveUi, open: bool, label: &str| {
        ui.find(view(open), label)
            .and_then(|t| t.visible_bounds().map(|v| (v, t.bounds())))
    };
    ui.point_at(Point::new(50.0, 30.0));
    for _ in 0..2 {
        assert_eq!(ui.run(view(false), right_click()), vec![Host::Open]);
        let (seen, whole) = shown(&mut ui, true, "Item 33").expect("the current item in view");
        assert_eq!(seen.height, whole.height, "whole");
        assert!(shown(&mut ui, true, "Item 1").is_none(), "scrolled to it");
        // Closed, and opened again: shown again.
        let _ = ui.run(view(false), [live_ui::redraw()]);
    }
}

#[test]
fn a_menu_opened_near_the_corner_is_pulled_inside_the_window() {
    let mut ui = LiveUi::new(Size::new(1000.0, 800.0));
    let view = |open: bool| {
        let target = iced::widget::mouse_area(
            container(text("target"))
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_right_press(Host::Open);
        let menu = open.then(|| track_context_menu(&vocal()).map(Host::Menu));
        Element::from(menu_host(target, menu, Host::Dismiss))
    };
    ui.point_at(Point::new(990.0, 790.0));
    assert_eq!(ui.run(view(false), right_click()), vec![Host::Open]);
    let rename = ui.find(view(true), RENAME).expect("open").bounds();
    assert!(
        (rename.x - (1000.0 - 8.0 - MENU_WIDTH + LABEL_IN)).abs() < 0.5,
        "{rename:?}"
    );
    let delete = ui.find(view(true), DELETE_TAKE).expect("open").bounds();
    assert!(delete.y + delete.height < 800.0 - 8.0, "{delete:?}");
}

#[test]
fn a_tap_outside_or_escape_dismisses_and_nothing_beneath_sees_it() {
    let mut ui = LiveUi::new(Size::new(1000.0, 800.0));
    ui.point_at(Point::new(150.0, 70.0));
    assert_eq!(ui.run(host_view(false), right_click()), vec![Host::Open]);
    // A right-click outside the open menu closes it; the target under the
    // barrier does not reopen it.
    ui.point_at(Point::new(900.0, 700.0));
    assert_eq!(ui.run(host_view(true), right_click()), vec![Host::Dismiss]);
    ui.point_at(Point::new(120.0, 60.0));
    assert_eq!(ui.run(host_view(true), right_click()), vec![Host::Dismiss]);
    ui.point_at(Point::new(900.0, 700.0));
    assert_eq!(
        ui.run(host_view(true), iced_test::simulator::click()),
        vec![Host::Dismiss]
    );
    // Escape.
    assert_eq!(
        ui.run(
            host_view(true),
            [iced_test::simulator::press_key(
                keyboard::Key::Named(Named::Escape),
                None
            )]
        ),
        vec![Host::Dismiss]
    );
    // A drag across the barrier is no tap: the menu stays.
    assert_eq!(
        ui.run(host_view(true), [press(), move_to(900.0, 640.0), release()]),
        vec![]
    );
    // With the menu closed, the target opens it again.
    ui.point_at(Point::new(150.0, 70.0));
    assert_eq!(ui.run(host_view(false), right_click()), vec![Host::Open]);
}

/// A menu stayed open as another app came to the front, and its rows worked
/// once back, where a Mac's menu closes.
#[test]
fn a_menu_closes_as_the_window_loses_the_focus() {
    let mut ui = LiveUi::new(Size::new(1000.0, 800.0));
    ui.point_at(Point::new(150.0, 70.0));
    assert_eq!(ui.run(host_view(false), right_click()), vec![Host::Open]);
    let away = || [iced::Event::Window(iced::window::Event::Unfocused)];
    assert_eq!(ui.run(host_view(true), away()), vec![Host::Dismiss]);
    assert_eq!(ui.run(host_view(false), away()), vec![]);
}

// A technique's name cut short in the marker menu's header showed no tip on
// hover: the menu over the window never handed its header's tooltip on, so
// the name could not be read whole there.
#[test]
fn a_name_the_marker_menus_header_cuts_shows_its_tip_on_hover() {
    use crate::ui::core::widgets::material_tooltip::testing::shows_tip;
    crate::ui::core::theme::font::install();
    let view = |name: &'static str| {
        move || {
            let trigger = container(text("Marker")).width(120).height(30);
            let menu = technique_marker_menu(name, "0:05", "m1", Some("t1")).map(|_| Host::Dismiss);
            Element::from(
                container(
                    menu_host(trigger, Some(menu), Host::Dismiss)
                        .anchor(MenuAnchor::Below(MENU_ANCHOR_BELOW_DY)),
                )
                .padding(Padding {
                    top: 100.0,
                    left: 300.0,
                    ..Padding::ZERO
                }),
            )
        }
    };
    let size = Size::new(1000.0, 800.0);
    // On the header's name: under the trigger's bottom-left (300, 130), 4 px
    // down, in the menu's padding and the row's inset.
    let on_name = Point::new(
        300.0 + MENU_PADDING + ROW_PADDING_X + 30.0,
        134.0 + MENU_PADDING + MENU_ROW_HEIGHT / 2.0,
    );
    let long = "Belting with a bright twang right through the passaggio";
    assert!(shows_tip(size, on_name, view(long)), "cut short");
    assert!(!shows_tip(size, on_name, view("Twang")), "shown whole");
}

// While a tip showed over a menu (a technique's name its header cuts
// short), the menu reported nothing of the pointer: iced asks only the
// innermost overlay, the tip, which takes no input. The page beneath had
// the real cursor under the menu, its hover and its pointer's shape (a
// clip's grab).
#[test]
fn while_a_tip_shows_over_a_menu_the_page_beneath_has_no_pointer() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    crate::ui::core::theme::font::install();
    let long = "Belting with a bright twang right through the passaggio";
    let view = || {
        // The page: a clip's grab all over, saying when the pointer comes
        // onto it.
        let page = iced::widget::mouse_area(
            iced::widget::Space::new()
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .interaction(mouse::Interaction::Grab)
        .on_enter(Host::Open);
        let trigger = container(text("Marker")).width(120).height(30);
        let menu = technique_marker_menu(long, "0:05", "m1", Some("t1")).map(|_| Host::Dismiss);
        let host = container(
            menu_host(trigger, Some(menu), Host::Dismiss)
                .anchor(MenuAnchor::Below(MENU_ANCHOR_BELOW_DY)),
        )
        .padding(Padding {
            top: 100.0,
            left: 300.0,
            ..Padding::ZERO
        });
        Element::from(iced::widget::stack![page, host])
    };
    // On the header's name (as in
    // `a_name_the_marker_menus_header_cuts_shows_its_tip_on_hover`).
    let on_name = Point::new(
        300.0 + MENU_PADDING + ROW_PADDING_X + 30.0,
        134.0 + MENU_PADDING + MENU_ROW_HEIGHT / 2.0,
    );
    let mut window = Frames::new(Size::new(1000.0, 800.0));
    let t0 = iced::time::Instant::now();
    window.frame(view(), &[], t0);
    window.point_at(on_name);
    let (_, mut seen) = window.frame_messages(view(), &[], t0 + 16 * MS);
    let menus = window.interaction();
    assert_ne!(menus, mouse::Interaction::Grab, "the menu's");
    let entered = window.pixels().to_vec();
    let (_, shown) = window.frame_messages(view(), &[], t0 + 400 * MS);
    seen.extend(shown);
    let tip = entered
        .chunks(4)
        .zip(window.pixels().chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(tip > 200, "the tip shows: {tip} pixels");
    assert_eq!(window.interaction(), menus, "the menu's, under its tip");
    let (_, later) = window.frame_messages(view(), &[], t0 + 500 * MS);
    seen.extend(later);
    assert_eq!(window.interaction(), menus);
    assert!(
        !seen.contains(&Host::Open),
        "the page had the pointer: {seen:?}"
    );
}

#[test]
fn a_dropdown_opens_under_its_trigger() {
    let mut ui = LiveUi::new(Size::new(1000.0, 800.0));
    let view = |open: bool| {
        let trigger = container(text("Interpretation")).width(120).height(30);
        let menu = open.then(|| {
            studio_menu(
                vec![StudioMenuItem::new("Tender", Host::Open)],
                STUDIO_MENU_WIDTH,
            )
        });
        container(
            menu_host(trigger, menu, Host::Dismiss).anchor(MenuAnchor::Below(MENU_ANCHOR_BELOW_DY)),
        )
        .padding(Padding {
            top: 100.0,
            left: 300.0,
            ..Padding::ZERO
        })
    };
    let tender = ui.find(view(true), "Tender").expect("open").bounds();
    // Below the trigger's bottom-left (300, 130), 4 px down, inside the
    // menu's padding and the row's 8 px inset, centred in its 26 px.
    assert!(
        (tender.x - (300.0 + MENU_PADDING + 8.0)).abs() < 0.5,
        "{tender:?}"
    );
    let row_top = 134.0 + MENU_PADDING;
    assert!(
        (tender.y - (row_top + (MENU_ROW_HEIGHT - tender.height) / 2.0)).abs() < 0.5,
        "{tender:?}"
    );
}

// The inspector's Output menu, 180 px whatever it held, read "Long Reverb
// Hall Bus Na…" for a bus and its copy alike: it grows to its longest row,
// up to a cap.
#[test]
fn a_studio_menu_grows_to_its_longest_row_up_to_a_cap() {
    crate::ui::core::theme::font::install();
    let short = [
        StudioMenuItem::new("Master", ()),
        StudioMenuItem::new("Bus 1", ()),
    ];
    assert_eq!(studio_menu_width(&short, 180.0), 180.0, "as it was");
    let long = [
        StudioMenuItem::new("Master", ()).selected(true),
        StudioMenuItem::new("Long Reverb Hall Bus Name copy", ()),
    ];
    let grown = studio_menu_width(&long, 180.0);
    assert!(grown > 180.0 && grown < STUDIO_MENU_MAX_WIDTH, "{grown}");
    let keyed = long.map(|item| item.key("F2"));
    let wider = studio_menu_width(&keyed, 180.0);
    assert!(wider > grown + 10.0, "room for its key: {wider}");
    let longer = [StudioMenuItem::new("Long ".repeat(40), ())];
    assert_eq!(studio_menu_width(&longer, 180.0), STUDIO_MENU_MAX_WIDTH);
}

// A cluster's list was a fixed 200 px and cut its rows in the middle: with
// fourteen notes at 0:15.8 each row read "0:15.8 Many n…some longer…",
// and a 26-note list scrolled with no cue that it went on.
#[test]
fn a_cluster_list_grows_to_its_rows_keeps_each_time_and_cuts_its_text_at_the_end() {
    use iced_test::selector::Candidate;

    crate::ui::core::theme::font::install();
    let note = |i: usize| format!("Many note {i:02} with some longer\u{2026}");
    let entries = |n: usize| -> Vec<ClusterEntry> {
        (1..=n)
            .map(|i| ClusterEntry {
                time: "0:15.8".into(),
                text: note(i),
                action: MarkerAction::EditNote(format!("n{i}")),
                name: false,
            })
            .collect()
    };
    let width = cluster_menu_width(&entries(14));
    assert!(
        width > STUDIO_MENU_WIDTH && width < STUDIO_MENU_MAX_WIDTH,
        "{width}"
    );
    // What the list shows: each text and where it is in sight.
    let shown = |entries: Vec<ClusterEntry>| -> Vec<String> {
        let mut ui = simulator(cluster_menu(entries));
        let mut found = Vec::new();
        let _ = ui.find(|candidate: Candidate<'_>| {
            if let Candidate::Text {
                content,
                visible_bounds: Some(_),
                ..
            } = candidate
            {
                found.push(content.to_string());
            }
            None::<()>
        });
        found
    };
    // Every row's time and text, whole (a cut text reports what it shows
    // after its whole text).
    let texts = shown(entries(14));
    for i in 1..=14 {
        let text = note(i);
        assert!(texts.contains(&text), "{text}: {texts:?}");
    }
    assert_eq!(texts.iter().filter(|c| *c == "0:15.8").count(), 14);
    assert_eq!(texts.len(), 28, "nothing cut: {texts:?}");
    // A text too long for the widest list is cut at its end, after its
    // whole time.
    let long = vec![ClusterEntry {
        time: "0:15.8".into(),
        text: "Many ".repeat(40),
        action: MarkerAction::EditNote("n".into()),
        name: false,
    }];
    assert_eq!(cluster_menu_width(&long), STUDIO_MENU_MAX_WIDTH);
    let texts = shown(long);
    assert_eq!(texts[0], "0:15.8", "{texts:?}");
    assert!(
        texts
            .iter()
            .any(|c| c.starts_with("Many Many") && c.ends_with('\u{2026}')),
        "{texts:?}"
    );
    // A long list scrolls, under the app's scrollbar, cut half a row into
    // its last row in sight.
    let rows = shown(entries(26)).iter().filter(|c| *c == "0:15.8").count();
    assert!(rows < 26, "it scrolls: {rows} rows in sight");
    let mut ui = simulator(cluster_menu(entries(26)));
    let mut scrolls = false;
    let _ = ui.find(|candidate: Candidate<'_>| {
        scrolls |= matches!(candidate, Candidate::Scrollable { .. });
        None::<()>
    });
    assert!(scrolls);
    let cap = scrolling_list_cap(MENU_MAX_HEIGHT - 2.0 * MENU_PADDING);
    assert_eq!((cap / MENU_ROW_HEIGHT).fract(), 0.5, "{cap}");
}

// Two devices each made a "Bus 1" offline, and the output and send menus
// listed both by that name alone.
#[test]
fn buses_of_one_name_are_told_apart_by_what_feeds_them_then_by_their_place() {
    let bus = |id: &str, name: &str| FxBus::new(id, name, TrackFx::flat());
    let take = |id: &str, to: Option<&str>, sends: &[&str]| {
        let mut t = AudioTrack::new(id, AudioTrackKind::Vocal, id, at());
        t.bus_id = to.map(str::to_string);
        t.sends = sends.iter().map(|b| TrackSend::new(*b, 0.0)).collect();
        Arc::new(t)
    };
    let mut verb = bus("verb", "Verb");
    verb.output_bus_id = Some("a".into());
    let buses: Vec<Arc<FxBus>> = [bus("a", "Bus 1"), bus("b", "bus  1"), verb]
        .into_iter()
        .map(Arc::new)
        .collect();
    let says = |takes: &[Arc<AudioTrack>], i: usize| BusSubtitles::of(&buses, takes).get(&buses[i]);
    let takes = [take("t1", Some("a"), &[]), take("t2", None, &["a", "b"])];
    assert_eq!(says(&takes, 0).as_deref(), Some("1 take, 1 bus and 1 send"));
    assert_eq!(says(&takes, 1).as_deref(), Some("1 send"));
    // No other bus has its name.
    assert_eq!(says(&takes, 2), None);
    // Fed alike, they go by their place, as the mixer stands them.
    let buses = [bus("a", "Bus 1"), bus("b", "Bus 1")].map(Arc::new);
    let told = BusSubtitles::of(&buses, &[]);
    assert_eq!(
        told.get(&buses[0]).as_deref(),
        Some("Nothing routed to it \u{b7} 1\u{a0}of\u{a0}2")
    );
    assert_eq!(
        told.get(&buses[1]).as_deref(),
        Some("Nothing routed to it \u{b7} 2\u{a0}of\u{a0}2")
    );
    assert_eq!(told.master(), None, "no bus has its name");
}

// Two interpretations of one name, made in the same minute, read "No takes ·
// Jun 18, 9:05 PM · 2" and "of 2" under it in their menu.
#[test]
fn a_place_among_names_alike_is_never_broken_over_two_lines() {
    use crate::ui::core::widgets::studio_text::testing::{laid, spec};
    use crate::ui::core::widgets::studio_text::Spec;
    use iced::advanced::graphics::text::cosmic_text::LayoutGlyph;
    use iced::widget::text::Wrapping;
    let told = told_apart(&["Belted", "Belted"], |_| {
        "No takes \u{b7} Jun 18, 9:05 PM".into()
    });
    let place = "2\u{a0}of\u{a0}2";
    let says = told[1].as_deref().expect("its place");
    let mut broken = 0;
    for width in 60..=260 {
        let spec = Spec {
            wrapping: Wrapping::Word,
            ..spec(says, 11.0, crate::ui::core::theme::font::REGULAR)
        };
        let laid = laid(&spec, width as f32);
        let lines: Vec<String> = laid
            .buffer
            .layout_runs()
            .map(|run| {
                let at = |g: &LayoutGlyph| g.start..g.end;
                run.glyphs.iter().map(|g| &run.text[at(g)]).collect()
            })
            .collect();
        broken += usize::from(lines.len() > 1);
        assert!(
            lines.iter().any(|l| l.contains(place)),
            "{width}: {lines:?}"
        );
    }
    assert!(broken > 50, "it was to wrap: {broken}");
}

// A bus named "Master" read as the master itself in the output menus, which
// list it first.
#[test]
fn a_bus_named_master_and_the_master_are_told_apart() {
    let bus = |id: &str, name: &str| Arc::new(FxBus::new(id, name, TrackFx::flat()));
    let buses = [bus("a", "master "), bus("b", "Room")];
    let told = BusSubtitles::of(&buses, &[]);
    assert_eq!(told.master().as_deref(), Some(MAIN_OUTPUT));
    assert_eq!(told.get(&buses[0]).as_deref(), Some(UNFED_BUS));
    assert_eq!(told.get(&buses[1]), None);
}
