//! The arrange on the page: where the interpretation menu opens, the rows
//! keeping their places as the backing switches, the takes keeping their
//! colours, and what a lane's menu calls the take.

use super::*;
use crate::ui::song_practice_detail::view_model::analysis_cache::AnalysisLane;
use crate::ui::song_practice_detail::widgets::left_panel;
use crate::ui::song_practice_detail::widgets::track_context_menu::{
    DELETE_NOTE, EDIT_NOTE, OPEN_IN_LIBRARY, REMOVE_MARKER,
};

/// The colour of `name`'s header stripe, as drawn.
fn stripe(h: &Harness, name: &str) -> [u8; 4] {
    let label = header_label(h, name);
    let section = h.find("Vocal takes").expect("the takes header").bounds();
    // The stripe runs down the header's left edge, where the section row's
    // 14 px inset starts.
    let x = section.x - 14.0 + 1.0;
    let mut ui = LiveUi::new(h.size);
    ui.snapshot(h.screen.view())
        .pixel(x as usize, label.center_y() as usize)
}

// The ruler's line at the song's end stood at the end of the timeline, its
// tail and all (so off the view): it stands where the last clip ends, the end
// the time display reads.
#[test]
fn the_rulers_song_end_is_where_the_last_clip_ends() {
    let h = Harness::open(Setup {
        practice: practice(vec![take("t1", "Take 1")]),
        ..Setup::default()
    });
    let p = h.practice();
    let end = p.vocal_tracks[0].clips[0].duration_ms;
    let timeline = p.timeline_duration_ms;
    assert!(end > 0 && timeline > end, "{end} ms on {timeline}");
    let ruler = h.screen.ruler(p, timeline, 0);
    assert_eq!(
        (ruler.song_end_ms, ruler.timeline_duration_ms),
        (end, timeline)
    );
}

// Duplicating Take 1 turned Take 2 from ochre to sage, and a reorder
// recoloured the takes the same way: a take's colour was its place.
#[test]
fn a_take_keeps_its_colour_as_takes_are_duplicated_or_reordered() {
    let mut h = Harness::open(Setup {
        practice: practice(vec![take("t1", "Take 1"), take("t2", "Take 2")]),
        ..Setup::default()
    });
    let (one, two) = (stripe(&h, "Take 1"), stripe(&h, "Take 2"));
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ContextMenu,
    });
    h.send(Message::TrackMenu(TrackAction::Duplicate));
    h.settle();
    assert_eq!(h.practice().vocal_tracks.len(), 3, "Take 1 copy");
    assert_eq!(stripe(&h, "Take 2"), two, "Take 2, a lane further down");
    // Take 2 dropped on Take 1's lane: above it now.
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::CrossLaneMove("t2".into()),
    });
    h.settle();
    let at = |id: &str| h.practice().vocal_tracks.iter().position(|t| t.id == id);
    assert!(at("t2") < at("t1"), "reordered");
    assert_eq!(stripe(&h, "Take 2"), two);
    assert_eq!(stripe(&h, "Take 1"), one);
}

// A take's colour menu offered "Auto", a colour hashed from its id: a new
// take stores the next colour of the sequence, so Auto could turn it the
// colour of the take before it. A take has no Auto; the menu rings the
// colour it shows, stored or derived, by the one rule
// (`track_row::take_color`) the lane, the strip, the inspector and Home's
// card draw it by. A backing keeps its Auto, its own grey.
#[test]
fn a_takes_colour_menu_rings_its_colour_and_offers_no_auto() {
    let mut tinted = take("t2", "Take 2");
    tinted.color_value = Some(0xFF8FA3D9);
    let mut p = practice(vec![take("t1", "Take 1"), tinted]);
    p.accompaniment = Some(Arc::new(backing()));
    let h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let menu = |id: &str| h.screen.track_menu(&h.track(id), h.practice());
    let t1 = menu("t1");
    assert_eq!(t1.auto_color, None);
    let ringed = t1.current_color_value.expect("a take's colour");
    assert_eq!(
        crate::ui::song_practice_detail::widgets::track_context_menu::argb(ringed),
        track_row::take_color(&h.track("t1")),
        "the colour its id derives"
    );
    assert_eq!(menu("t2").current_color_value, Some(0xFF8FA3D9));
    assert_eq!(menu("t2").auto_color, None);
    let acc = menu("acc");
    assert_eq!(acc.current_color_value, None);
    assert_eq!(
        acc.auto_color,
        Some(crate::ui::core::theme::Studio::TRACK_BACKING)
    );
}

// The track menu's split follows the playhead, open or not.
#[test]
fn a_takes_menu_offers_the_split_while_the_playhead_is_inside_it() {
    let mut h = Harness::open(Setup {
        practice: practice(vec![take("t1", "Take 1")]),
        ..Setup::default()
    });
    let offered = |h: &Harness| h.screen.track_menu(&h.track("t1"), h.practice()).can_split;
    let end = h.track("t1").end_ms().unsigned_abs();
    h.at_ms(end / 2);
    assert!(offered(&h));
    for at in [0, end] {
        h.at_ms(at);
        assert!(!offered(&h), "at {at}");
    }

    // The open menu's row, in the one tree the running page draws: what a
    // click on it sends as the playhead leaves the take and comes back.
    h.at_ms(end / 2);
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ContextMenu,
    });
    let row = h
        .find("Split at playhead")
        .expect("the menu's row")
        .bounds();
    let mut ui = LiveUi::new(h.size);
    let mut splits = |h: &Harness| {
        let sent = ui.run(
            h.screen.view(),
            [
                live_ui::redraw(),
                live_ui::move_to(row.center_x(), row.center_y()),
                live_ui::press(),
                live_ui::release(),
            ],
        );
        sent.iter()
            .filter(|m| matches!(m, Message::TrackMenu(TrackAction::Split)))
            .count()
    };
    assert_eq!(splits(&h), 1, "inside the take");
    h.at_ms(end);
    assert_eq!(splits(&h), 0, "past it, the menu still open");
    h.at_ms(end / 2);
    assert_eq!(splits(&h), 1, "and back inside");
}

// The question read the clip's start to the second: a clip dragged to
// 0:00.9 read "0:00", and two clips starting in one second read alike.
#[test]
fn the_delete_clip_question_reads_tenths_where_the_second_is_not_enough() {
    let mut t1 = take("t1", "Take 1");
    t1.clips = vec![
        AudioClip {
            start_ms: 900,
            ..AudioClip::new("c1", "/pool/c1.wav", 5_000)
        },
        AudioClip {
            start_ms: 12_000,
            ..AudioClip::new("c2", "/pool/c2.wav", 5_000)
        },
        AudioClip {
            start_ms: 12_400,
            ..AudioClip::new("c3", "/pool/c3.wav", 5_000)
        },
        AudioClip {
            start_ms: 20_000,
            ..AudioClip::new("c4", "/pool/c4.wav", 2_000)
        },
    ];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t1]),
        ..Setup::default()
    });
    for (clip, said) in [
        (
            "c1",
            "This removes the clip at 0:00.9 on \u{201c}Take 1\u{201d}",
        ),
        (
            "c2",
            "This removes the clip at 0:12.0 on \u{201c}Take 1\u{201d}",
        ),
        (
            "c3",
            "This removes the clip at 0:12.4 on \u{201c}Take 1\u{201d}",
        ),
        (
            "c4",
            "This removes the clip at 0:20 on \u{201c}Take 1\u{201d}",
        ),
    ] {
        h.send(Message::Row {
            track_id: "t1".into(),
            message: track_row::Message::ClipContextMenu(clip.into()),
        });
        h.click(DELETE_CLIP);
        let Dialog::Confirm(confirm) = h.dialog() else {
            panic!("a confirmation");
        };
        let body = confirm.body.clone().unwrap_or_default();
        assert!(body.starts_with(said), "{clip}: {body}");
        h.answer(DialogResult::Confirmed(false));
    }
}

/// The dialog `action` on `track`'s lane menu asks.
fn asked(h: &mut Harness, track: &str, action: TrackAction) -> Dialog {
    h.send(Message::Row {
        track_id: track.into(),
        message: track_row::Message::ContextMenu,
    });
    h.send(Message::TrackMenu(action));
    h.dialog.take().expect("a dialog").dialog
}

// A take's lane menu spoke of a "track" where the rest of the page says
// take ("Rename track", "This removes the track…"), and the backing track's
// and the original's of a "track", which did not say which.
#[test]
fn a_lanes_rename_and_delete_call_it_what_it_is() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.accompaniment = Some(Arc::new(backing()));
    p.reference = Some(Arc::new(AudioTrack {
        id: "ref".into(),
        kind: AudioTrackKind::Reference,
        ..backing()
    }));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    // A backing has no notes to lose.
    for (id, title, hint, goes) in [
        ("t1", "Rename take", "Take name", "the take and its audio"),
        (
            "acc",
            "Rename backing track",
            "Name",
            "the backing track and its audio file",
        ),
        (
            "ref",
            "Rename original",
            "Name",
            "the original and its audio file",
        ),
    ] {
        let Dialog::Prompt(rename) = asked(&mut h, id, TrackAction::Rename) else {
            panic!("a prompt");
        };
        assert_eq!((rename.title.as_str(), rename.hint.as_str()), (title, hint));
        let Dialog::Confirm(delete) = asked(&mut h, id, TrackAction::Delete) else {
            panic!("a confirmation");
        };
        let body = format!("This removes {goes}. This cannot be undone.");
        assert_eq!(delete.body, Some(body));
    }
}

// Extracting over an imported backing deletes it, and extracting again
// drops what the instrumental's lane was set to: the question names what
// goes (no notes, which a backing has none of) and says that this cannot be
// undone, as a delete's does. A first extraction, which replaces nothing,
// says no such thing.
#[test]
fn extracting_over_a_backing_says_what_goes_and_that_it_cannot_be_undone() {
    const SET: &str = "name, color, level and pan go with it.";
    for (imported, extracted) in [(false, false), (true, false), (true, true)] {
        let mut p = practice(vec![]);
        p.reference = Some(Arc::new(AudioTrack {
            id: "ref".into(),
            kind: AudioTrackKind::Reference,
            ..backing()
        }));
        p.accompaniment = imported.then(|| Arc::new(backing()));
        p.separation_source = extracted.then(|| "/song.wav".into());
        let mut h = Harness::open(Setup {
            practice: p,
            ..Setup::default()
        });
        let Dialog::Confirm(extract) = asked(&mut h, "ref", TrackAction::Separate) else {
            panic!("a confirmation");
        };
        let title = if extracted {
            "Re-extract the backing track?"
        } else {
            "Extract the backing track?"
        };
        assert_eq!(extract.title, title);
        assert_eq!(super::says_no_undo(&extract), imported, "{title}");
        let body = extract.body.expect("a body");
        assert_eq!(body.contains(SET), imported, "{body}");
        assert!(!body.contains("notes"), "{body}");
    }
}

// The interpretation pop-up opened at the press: clicked at the button's
// right end, its left edge sat there, over the button, running toward the
// right panel.
#[test]
fn the_interpretation_menu_opens_under_its_button_wherever_it_is_pressed() {
    let mut h = Harness::open(Setup::default());
    let label = h.find("Interpretation 1").expect("the pop-up").bounds();
    let mut ui = LiveUi::new(h.size);
    // On the chevron, at the button's right end.
    ui.point_at(Point::new(label.x + label.width + 12.0, label.center_y()));
    let messages = ui.run(h.screen.view(), [live_ui::press(), live_ui::release()]);
    h.feed(messages);
    assert_eq!(h.screen.open_menu(), Some(&OpenMenu::Interpretations));
    let row = ui
        .find(h.screen.view(), nth(NEW_INTERPRETATION, 0))
        .expect("the menu")
        .bounds();
    assert!(
        row.y > label.y + label.height,
        "below the button: {row:?}, {label:?}"
    );
    assert!(
        row.x < label.x + label.width / 2.0,
        "from the button's left edge, not the press: {row:?}, {label:?}"
    );
}

// The interpretation menu cut a long name short, and it could be read
// whole nowhere in it. Cut, its row shows it whole in a tip, on the page,
// in the menu's own scrolling list.
#[test]
fn a_long_interpretation_name_cut_in_its_menu_shows_whole_in_a_tooltip() {
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in;
    let long = "A Very Long Interpretation Name That Runs On Past The Menu's Right Edge";
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.versions
        .push(Arc::new(TakeVersion::new("v2", long, at())));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.click("Interpretation 1");
    assert_eq!(h.screen.open_menu(), Some(&OpenMenu::Interpretations));
    let cut = h
        .ui()
        .find(|candidate: Candidate<'_>| match &candidate {
            Candidate::Text { content, .. }
                if content.contains('\u{2026}') && content.starts_with("A Very") =>
            {
                Some(Target::from(candidate))
            }
            _ => None,
        })
        .expect("the long name, cut")
        .bounds();
    assert!(tip_fades_in(h.size, cut.center(), || h.screen.view()));
}

// Switching an Accompaniment to an empty Original moved every row below the
// backing by 4 px: its drop zone was taller than the lane it stood in for.
#[test]
fn the_rows_below_the_backing_stay_put_as_the_backing_switches() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.accompaniment = Some(Arc::new(backing()));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let takes = |h: &Harness| h.find("Vocal takes").expect("the takes header").bounds();
    let before = takes(&h);
    h.send(Message::SetPlayReference(true));
    h.settle();
    assert!(h.shows("Drag the original song here, or click to browse"));
    assert_eq!(takes(&h), before);
}

/// The colour of `clip`'s header band near its right end (past its name),
/// as drawn.
fn clip_band(h: &Harness, clip: &str) -> [u8; 4] {
    let mut ui = LiveUi::new(h.size);
    let at = ui
        .find(h.screen.view(), track_row::clip_widget_id(clip))
        .expect("the clip")
        .bounds();
    ui.snapshot(h.screen.view())
        .pixel((at.x + at.width - 8.0) as usize, (at.y + 4.0) as usize)
}

// Soloing Take 2 dropped Take 1 from the mix, but Take 1's lane still
// looked as live as the soloed one.
#[test]
fn a_solo_dims_the_lanes_it_silences_as_a_mute_does() {
    let long = |id: &str, name: &str| {
        let mut t = take(id, name);
        t.clips[0].duration_ms = 20_000;
        t
    };
    let mut h = Harness::open(Setup {
        practice: practice(vec![long("t1", "Take 1"), long("t2", "Take 2")]),
        ..Setup::default()
    });
    let c1 = h.track("t1").clips[0].id.clone();
    let c2 = h.track("t2").clips[0].id.clone();
    let (live1, live2) = (clip_band(&h, &c1), clip_band(&h, &c2));
    let toggle = |h: &mut Harness, id: &str, message: track_row::Message| {
        h.send(Message::Row {
            track_id: id.into(),
            message,
        });
        h.settle();
    };
    toggle(&mut h, "t1", track_row::Message::ToggleMute);
    let muted1 = clip_band(&h, &c1);
    assert_ne!(muted1, live1, "a muted take's clips dim");
    toggle(&mut h, "t1", track_row::Message::ToggleMute);
    assert_eq!(clip_band(&h, &c1), live1);

    toggle(&mut h, "t2", track_row::Message::ToggleSolo);
    assert_eq!(clip_band(&h, &c1), muted1, "Take 1, silenced by the solo");
    assert_eq!(clip_band(&h, &c2), live2, "Take 2, soloed, heard");
    toggle(&mut h, "t2", track_row::Message::ToggleSolo);
    assert_eq!(clip_band(&h, &c1), live1, "heard again");
}

/// Take 1 with a clip at 0:00 and one at 0:12, overlapping it; Take 2 with
/// one clip.
fn two_takes() -> Harness {
    let mut t1 = take("t1", "Take 1");
    t1.clips = vec![
        AudioClip {
            start_ms: 0,
            ..AudioClip::new("c1", "/pool/c1.wav", 15_000)
        },
        AudioClip {
            start_ms: 12_000,
            ..AudioClip::new("c2", "/pool/c2.wav", 10_000)
        },
    ];
    let mut t2 = take("t2", "Take 2");
    t2.clips[0].id = "d1".into();
    Harness::open(Setup {
        practice: practice(vec![t1, t2]),
        ..Setup::default()
    })
}

// A right press opened its menu with the selection left where it was: Take
// 2's clip menu over Take 1 selected.
#[test]
fn a_right_press_selects_the_clip_or_take_before_its_menu_opens() {
    let mut h = two_takes();
    assert_eq!(h.vm().selected_track_id(), Some("t1"));
    let mut ui = LiveUi::new(h.size);
    let clip = ui
        .find(h.screen.view(), track_row::clip_widget_id("d1"))
        .expect("Take 2's clip")
        .bounds();
    ui.point_at(clip.center());
    let messages = ui.run(h.screen.view(), live_ui::right_click());
    h.feed(messages);
    assert_eq!(
        h.screen.open_menu(),
        Some(&OpenMenu::Clip {
            track_id: "t2".into(),
            clip_id: "d1".into()
        })
    );
    assert_eq!(h.vm().selected_track_id(), Some("t2"));
    assert_eq!(h.vm().selected_clip_id(), Some("d1"));
    h.send(Message::DismissMenu);

    // Take 1's header: the take.
    let header = header_label(&h, "Take 1");
    ui.point_at(header.center());
    let messages = ui.run(h.screen.view(), live_ui::right_click());
    h.feed(messages);
    assert_eq!(h.screen.open_menu(), Some(&OpenMenu::Track("t1".into())));
    assert_eq!(h.vm().selected_track_id(), Some("t1"));
    assert_eq!(h.vm().selected_clip_id(), None);
    h.send(Message::DismissMenu);

    // On the take already selected, its selected clip stays so.
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::SelectClip("c2".into()),
    });
    ui.point_at(header.center());
    let messages = ui.run(h.screen.view(), live_ui::right_click());
    h.feed(messages);
    assert_eq!(h.vm().selected_clip_id(), Some("c2"));
}

// The first take of a song without a backing is selected as the page opens,
// or as the selected one is deleted: REC makes a take of its own then, and
// no lane shows the dot. A click or a right press on that take picks it.
#[test]
fn a_press_on_the_take_the_selection_fell_to_lights_its_record_dot() {
    let row = |message| Message::Row {
        track_id: "t1".into(),
        message,
    };
    let strip = mixer_strip::Message::SelectTrackForMenu { id: "t1".into() };
    for press in [
        row(track_row::Message::Select),
        row(track_row::Message::ContextMenu),
        Message::Dock(bottom_dock::Message::Mixer(strip)),
    ] {
        let mut h = two_takes();
        assert_eq!(h.vm().selected_track_id(), Some("t1"));
        assert!(!h.shows(track_row::ARMED));
        h.send(press.clone());
        h.send(Message::DismissMenu);
        assert!(h.shows(track_row::ARMED), "{press:?}");
        assert_eq!(h.vm().record_target_id().as_deref(), Some("t1"));
    }
}

// A bus's lane ignored clicks: only its header answered, where a take's
// empty lane selects the take and opens its menu.
#[test]
fn a_click_on_a_buss_lane_selects_it_and_a_right_click_opens_its_menu() {
    let mut h = with_buses(&["a"]);
    assert_eq!(h.vm().selected_bus_id(), None);
    let mut ui = LiveUi::new(h.size);
    let label = header_label(&h, "Bus a");
    let lane = Point::new(
        label.x + track_row::TRACK_HEADER_W + 200.0,
        label.center_y(),
    );
    ui.point_at(lane);
    let messages = ui.run(h.screen.view(), [live_ui::press(), live_ui::release()]);
    h.feed(messages);
    assert_eq!(h.vm().selected_bus_id(), Some("a"));
    assert_eq!(h.vm().selected_track_id(), None);
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::Select,
    });
    let messages = ui.run(h.screen.view(), live_ui::right_click());
    h.feed(messages);
    assert_eq!(h.screen.open_menu(), Some(&OpenMenu::Bus("a".into())));
    assert_eq!(h.vm().selected_bus_id(), Some("a"));
    // At the click, not at the header.
    let menu = ui
        .find(h.screen.view(), RENAME)
        .expect("the bus menu")
        .bounds();
    assert!(menu.x > label.x + track_row::TRACK_HEADER_W, "{menu:?}");
}

// The mixer's strips: a right click opened the menu of one take while the
// inspector stayed on another.
#[test]
fn a_right_press_on_a_mixer_strip_selects_its_take_as_the_arrange_does() {
    let mut h = two_takes();
    let menu_of = |id: &str| {
        Message::Dock(bottom_dock::Message::Mixer(
            mixer_strip::Message::SelectTrackForMenu { id: id.into() },
        ))
    };
    assert_eq!(h.vm().selected_track_id(), Some("t1"));
    h.send(menu_of("t2"));
    assert_eq!(h.vm().selected_track_id(), Some("t2"));
    // On the take already selected, its selected clip stays so.
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::SelectClip("c2".into()),
    });
    h.send(menu_of("t1"));
    assert_eq!(h.vm().selected_track_id(), Some("t1"));
    assert_eq!(h.vm().selected_clip_id(), Some("c2"));
}

// A take strip's menu offered Delete alone, a bus strip's Rename and
// Delete: they now run their lane menu's actions, on the strip's channel.
#[test]
fn a_mixer_strips_menu_runs_its_lanes_actions() {
    let mut h = two_takes();
    let strip = |m: mixer_strip::Message| Message::Dock(bottom_dock::Message::Mixer(m));
    h.send(strip(mixer_strip::Message::TrackMenu {
        id: "t2".into(),
        action: TrackAction::Rename,
    }));
    let Dialog::Prompt(rename) = h.dialog.take().expect("a dialog").dialog else {
        panic!("a prompt");
    };
    assert_eq!(rename.title, "Rename take");
    assert_eq!(rename.initial.as_deref(), Some("Take 2"));
    h.send(strip(mixer_strip::Message::TrackMenu {
        id: "t2".into(),
        action: TrackAction::PickColor(Some(0xFF8FA3D9)),
    }));
    h.settle();
    assert_eq!(h.track("t2").color_value, Some(0xFF8FA3D9));
    let before = h.practice().fx_buses.len();
    h.send(Message::NewBus);
    h.settle();
    let bus = h.practice().fx_buses.last().expect("a bus").id.clone();
    h.send(strip(mixer_strip::Message::BusMenu {
        id: bus.clone(),
        action: BusAction::Duplicate,
    }));
    h.settle();
    assert_eq!(h.practice().fx_buses.len(), before + 2, "duplicated");
    h.send(strip(mixer_strip::Message::BusMenu {
        id: bus,
        action: BusAction::PickColor(Some(0xFFB48FD0)),
    }));
    h.settle();
    assert!(h
        .practice()
        .fx_buses
        .iter()
        .any(|b| b.color_value == Some(0xFFB48FD0)));
}

// An interpretation could be renamed to another's name, and its menu then
// read two rows alike; a bus's output and send menus too. Their name
// dialogs refuse another's name, its case and spaces aside, but not their
// own; a take may share a name, as a DAW's tracks may.
#[test]
fn a_name_dialog_refuses_another_interpretations_or_buss_name() {
    let mut p = practice(vec![take("t1", "Take 1"), take("t2", "Take 2")]);
    p.versions = vec![
        Arc::new(TakeVersion::new("v1", "Belted", at())),
        Arc::new(TakeVersion::new("v2", "Soft", at())),
    ];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.click("Belted");
    h.send(Message::InterpretationMenu(InterpretationAction::Rename));
    let Dialog::Prompt(rename) = h.dialog.take().expect("a dialog").dialog else {
        panic!("a prompt");
    };
    assert!(rename.refusal(" soft ").is_some());
    assert!(rename.refusal("Ｓoft").is_none(), "another name to the eye");
    assert!(rename
        .clone()
        .taken([("Straße".into(), "taken".into())])
        .refusal("STRASSE")
        .is_some());
    assert_eq!(rename.refusal("BELTED"), None, "its own name");
    h.click("Belted");
    h.send(Message::InterpretationMenu(InterpretationAction::Create));
    let Dialog::Prompt(create) = h.dialog.take().expect("a dialog").dialog else {
        panic!("a prompt");
    };
    assert!(create.refusal("belted").is_some() && create.refusal("Soft").is_some());

    h.send(Message::NewBus);
    h.settle();
    h.send(Message::NewBus);
    h.settle();
    let buses: Vec<(String, String)> = h
        .practice()
        .fx_buses
        .iter()
        .map(|b| (b.id.clone(), b.name.clone()))
        .collect();
    let strip = |m: mixer_strip::Message| Message::Dock(bottom_dock::Message::Mixer(m));
    h.send(strip(mixer_strip::Message::BusMenu {
        id: buses[1].0.clone(),
        action: BusAction::Rename,
    }));
    let Dialog::Prompt(rename) = h.dialog.take().expect("a dialog").dialog else {
        panic!("a prompt");
    };
    assert!(rename.refusal(&buses[0].1.to_uppercase()).is_some());
    assert_eq!(rename.refusal(&buses[1].1), None, "its own name");

    h.send(strip(mixer_strip::Message::TrackMenu {
        id: "t2".into(),
        action: TrackAction::Rename,
    }));
    let Dialog::Prompt(rename) = h.dialog.take().expect("a dialog").dialog else {
        panic!("a prompt");
    };
    assert_eq!(rename.refusal("Take 1"), None, "takes may share a name");
}

// Another device can bring an interpretation, or a bus, of a name one here
// has. Renaming either opened its dialog refusing the name it had, in red,
// before anything was typed. It opens with nothing to say, its name may
// stay, and any other's is still refused.
#[test]
fn renaming_one_of_two_named_alike_opens_with_nothing_to_say() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.versions = vec![
        Arc::new(TakeVersion::new("v1", "Soft", at())),
        Arc::new(TakeVersion::new("v2", "Belted", at())),
        Arc::new(TakeVersion::new("v3", "Soft", at())),
    ];
    let bus = |id: &str, name: &str| Arc::new(FxBus::new(id, name, TrackFx::flat()));
    p.fx_buses = vec![bus("a", "Verb"), bus("b", "Hall"), bus("c", "verb")];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let prompt = |h: &Harness| {
        let Dialog::Prompt(prompt) = h.dialog() else {
            panic!("a prompt");
        };
        prompt.clone()
    };
    h.click("Soft");
    h.send(Message::InterpretationMenu(InterpretationAction::Rename));
    assert_eq!(prompt(&h).initial.as_deref(), Some("Soft"));
    assert_eq!(prompt(&h).refusal("Soft"), None, "the name it has");
    assert!(prompt(&h).refusal("Belted").is_some());
    // Renamed to the name it has: nothing to say then either.
    h.answer(DialogResult::Text(Some("Soft".into())));
    h.settle();
    assert!(h.dialog.is_none(), "not asked again");
    assert_eq!(h.screen.snack(), None);

    h.send(Message::RenameBus("c".into()));
    assert_eq!(prompt(&h).refusal("verb"), None, "the name it has");
    assert!(prompt(&h).refusal("Hall").is_some());
}

// Closed, the button read "Soft" whichever of the two was on: its tooltip
// says which, as the menu does. One of a name of its own has no tip.
#[test]
fn the_button_of_an_interpretation_another_is_named_as_says_which_it_is() {
    use crate::ui::core::widgets::material_tooltip::testing::{shows_tip, tip_reads};
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.versions = vec![
        Arc::new(TakeVersion::new("v1", "Soft", at())),
        Arc::new(TakeVersion::new("v2", "Belted", at())),
        Arc::new(TakeVersion::new("v3", "Soft", at())),
    ];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let date =
        crate::ui::home::widgets::practice_project_card::relative_date(&at(), &DateTime::now());
    for (on, takes) in [("v1", "1 take"), ("v3", "No takes")] {
        h.click(&h.practice().active_version().expect("one").name.clone());
        h.send(Message::InterpretationMenu(
            InterpretationAction::SetActive(on.into()),
        ));
        h.settle();
        let button = h.find("Soft").expect("the button").bounds().center();
        let tip = format!("Soft \u{b7} {takes} \u{b7} {date}, 12:00 AM");
        assert!(tip_reads(h.size, button, h.screen.view(), &tip), "{tip}");
    }
    h.click("Soft");
    h.send(Message::InterpretationMenu(
        InterpretationAction::SetActive("v2".into()),
    ));
    h.settle();
    let button = h.find("Belted").expect("the button").bounds().center();
    assert!(!shows_tip(h.size, button, || h.screen.view()));
}

// A name dialog holds the names taken as it opens. One another device brings
// meanwhile was refused only once the dialog had closed, in a toast, and
// the name typed was gone: the dialog opens again over it, saying why.
#[test]
fn a_name_taken_while_its_dialog_was_open_is_asked_again_over_what_was_typed() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.versions = vec![Arc::new(TakeVersion::new("v1", "Belted", at()))];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    // The bus, the interpretation come in under the open dialog.
    let new_bus = |h: &mut Harness| {
        h.send(Message::NewBus);
        h.settle();
    };
    new_bus(&mut h);
    let bus = h.practice().fx_buses[0].id.clone();
    let again = |h: &Harness, title: &str, typed: &str| {
        let Dialog::Prompt(prompt) = h.dialog() else {
            panic!("a prompt");
        };
        assert_eq!(prompt.title, title);
        assert_eq!(prompt.initial.as_deref(), Some(typed));
        assert!(prompt.refusal(typed).is_some(), "says why");
    };
    h.send(Message::RenameBus(bus));
    let asked = h.dialog.take();
    new_bus(&mut h);
    h.dialog = asked;
    h.answer(DialogResult::Text(Some("BUS 2".into())));
    h.settle();
    again(&h, "Rename bus", "BUS 2");
    let names = |h: &Harness| -> Vec<String> {
        let buses = &h.practice().fx_buses;
        buses.iter().map(|b| b.name.clone()).collect()
    };
    assert_eq!(names(&h), ["Bus 1", "Bus 2"]);
    // Another name from there renames it.
    h.answer(DialogResult::Text(Some("Verb".into())));
    h.settle();
    assert!(h.dialog.is_none());
    assert_eq!(names(&h), ["Verb", "Bus 2"]);

    let open = |h: &mut Harness, action| {
        h.click(&h.practice().active_version().expect("one").name.clone());
        h.send(Message::InterpretationMenu(action));
        h.dialog.take()
    };
    let create = open(&mut h, InterpretationAction::Create);
    h.dialog = open(&mut h, InterpretationAction::Create);
    h.answer(DialogResult::Text(Some("Soft".into())));
    h.settle();
    h.dialog = create;
    h.answer(DialogResult::Text(Some(" soft".into())));
    h.settle();
    again(&h, "New interpretation", " soft");
    h.answer(DialogResult::Text(None));
    let rename = open(&mut h, InterpretationAction::Rename);
    h.dialog = open(&mut h, InterpretationAction::Create);
    h.answer(DialogResult::Text(Some("Bright".into())));
    h.settle();
    h.dialog = rename;
    h.answer(DialogResult::Text(Some("bright".into())));
    h.settle();
    again(&h, "Rename interpretation", "bright");
    let versions: Vec<String> = h
        .practice()
        .versions
        .iter()
        .map(|v| v.name.clone())
        .collect();
    assert_eq!(versions, ["Belted", "Soft", "Bright"]);
}

// A double click on a take's name in its header asks for its new name.
#[test]
fn a_double_click_on_a_takes_name_asks_to_rename_it() {
    let mut h = two_takes();
    h.send(Message::Row {
        track_id: "t2".into(),
        message: track_row::Message::Rename,
    });
    let Dialog::Prompt(rename) = h.dialog.take().expect("a dialog").dialog else {
        panic!("a prompt");
    };
    assert_eq!(rename.title, "Rename take");
    assert_eq!(rename.initial.as_deref(), Some("Take 2"));
}

// A double click on a bus's name in its header only selected it, and what
// was typed after it went nowhere (its spaces played), while a take's
// renames it.
#[test]
fn a_double_click_on_a_buss_name_asks_to_rename_it() {
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    use crate::ui::song_practice_detail::widgets::live_ui::{press, release};

    let mut h = with_buses(&["b1"]);
    let at = h.find("Bus b1").expect("its name").bounds().center();
    let messages: Vec<Message> = {
        let mut ui = h.ui();
        ui.point_at(at);
        // Handled at one tick of the clock the header times taps by.
        let double = [press(), release(), press(), release()];
        let _ = handled_at(tick(), || ui.simulate(double));
        ui.into_messages().collect()
    };
    assert!(
        matches!(
            messages.as_slice(),
            [Message::SelectBus(a), Message::RenameBus(b)] if a == "b1" && b == "b1"
        ),
        "{messages:?}"
    );
    h.feed(messages);
    let Dialog::Prompt(rename) = h.dialog.take().expect("a dialog").dialog else {
        panic!("a prompt");
    };
    assert_eq!(rename.title, "Rename bus");
    assert_eq!(rename.initial.as_deref(), Some("Bus b1"));
}

/// A take with notes at 8.1 s and two at 8.8 s, and a Twang marker at 5 s
/// whose technique is in the library.
fn crowded_take() -> Harness {
    use vocara_model::models::technique::Technique;
    crowded_take_with(vec![Technique::new("T1", "Twang", at(), at())])
}

/// [`crowded_take`] over a library of `techniques`.
fn crowded_take_with(techniques: Vec<vocara_model::models::technique::Technique>) -> Harness {
    use vocara_model::models::practice_note::PracticeNote;
    use vocara_model::models::technique_marker::TechniqueMarker;
    let note = |id: &str, position_ms: i64, content: &str| PracticeNote {
        id: id.into(),
        position_ms,
        end_ms: None,
        content: content.into(),
        created_at: at(),
        updated_at: at(),
    };
    let mut t1 = take("t1", "Take 1");
    t1.notes = vec![
        note("early", 8_100, "Breath before the phrase"),
        note(
            "first",
            8_800,
            "Flat on the high note again and again, as before",
        ),
        note("second", 8_800, "Jaw"),
    ];
    t1.technique_markers = vec![TechniqueMarker {
        id: "m1".into(),
        position_ms: 5_000,
        end_ms: None,
        technique_id: "T1".into(),
        technique_name: "Twang".into(),
        created_at: at(),
        updated_at: at(),
    }];
    Harness::open(Setup {
        practice: practice(vec![t1]),
        techniques,
        ..Setup::default()
    })
}

// Notes too close to draw apart are one cluster pill; its list opens each.
#[test]
fn a_cluster_of_notes_lists_them_by_time_and_first_words_and_opens_each() {
    let mut h = crowded_take();
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::NoteCluster(vec!["first".into(), "second".into()]),
    });
    assert!(h.shows("Flat on the high note again\u{2026}"));
    assert!(h.shows("0:08.8") && h.shows("Jaw"));
    h.click("Jaw");
    assert!(h.screen.open_menu().is_none(), "the list closed");
    let editor = h.screen.note_editor().expect("the note opened");
    assert_eq!(editor.text(), "Jaw");
}

// A note without spaces is one word to its menu row, cut at 32 characters:
// counted in code points, the cut fell inside an emoji of several, or left
// a letter without its mark.
#[test]
fn a_notes_first_words_are_cut_between_characters() {
    use super::super::view::first_words;
    for whole in [
        "👩\u{200D}🎤", // One emoji of three code points.
        "🇯🇵",           // A flag of two.
        "か\u{3099}",   // A letter and its voicing mark.
        "e\u{301}",
    ] {
        for before in 30..33 {
            let start = "あ".repeat(before);
            let kept = if before < 32 { whole } else { "" };
            let more = "い".repeat(31_usize.saturating_sub(before));
            assert_eq!(
                first_words(&format!("{start}{whole}{}", "い".repeat(9))),
                format!("{start}{kept}{more}\u{2026}"),
                "{whole} after {before}"
            );
        }
    }
    // Of 32 such, nothing is cut.
    let flags = "🇯🇵".repeat(32);
    assert_eq!(first_words(&flags), flags);
}

// A click on a technique marker went straight to "Remove …?": there was no
// way to see or open it without being asked to delete it.
#[test]
fn a_technique_markers_menu_names_it_opens_it_in_the_library_or_removes_it() {
    use crate::ui::song_practice_detail::widgets::track_context_menu::{
        OPEN_IN_LIBRARY, REMOVE_MARKER,
    };
    let mut h = crowded_take();
    let open = |h: &mut Harness| {
        h.send(Message::Lanes {
            track_id: "t1".into(),
            message: analysis_lanes::Message::EditTechnique("m1".into()),
        })
    };
    open(&mut h);
    assert!(h.dialog.is_none(), "asked nothing yet");
    assert!(h.shows("Twang") && h.shows("0:05"), "its name and time");
    assert!(
        !h.shows(crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::DELETED_TECHNIQUE),
        "its technique still there"
    );
    h.click(OPEN_IN_LIBRARY);
    assert_eq!(
        h.navigations,
        vec![Navigation::Push(Route::Technique { id: "T1".into() })]
    );
    assert!(h.screen.open_menu().is_none());
    open(&mut h);
    h.click(REMOVE_MARKER);
    assert!(matches!(h.dialog(), Dialog::Confirm(_)), "the confirmation");
}

// A marker whose technique was deleted from the library has nothing to open
// there: its menu offers the remove alone, under the name it was made with,
// and says why (it left Open in library out and said nothing).
#[test]
fn a_deleted_techniques_marker_menu_offers_no_open_in_library() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::DELETED_TECHNIQUE;
    use crate::ui::song_practice_detail::widgets::track_context_menu::{
        OPEN_IN_LIBRARY, REMOVE_MARKER,
    };
    let mut h = crowded_take_with(Vec::new());
    h.settle();
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::EditTechnique("m1".into()),
    });
    assert!(h.shows("Twang"), "the name it was made with");
    assert!(h.shows(REMOVE_MARKER));
    assert!(!h.shows(OPEN_IN_LIBRARY));
    assert!(h.shows(DELETED_TECHNIQUE), "why");
}

// Two techniques whose long names start alike read the same in a cluster's
// list: cut to their first words ("An Absurdly Long Technique Name…"), as
// a note's text is, with no tooltip. A technique's name is a name: cut in
// the middle, its end shows, and it shows whole in a tip while it is cut.
#[test]
fn long_technique_names_that_start_alike_read_apart_in_a_clusters_list() {
    use crate::ui::core::widgets::material_tooltip::testing::tip_fades_in;
    use iced::Rectangle;
    use vocara_model::models::technique::Technique;
    use vocara_model::models::technique_marker::TechniqueMarker;
    let name =
        |end: &str| format!("An Absurdly Long Technique Name Made For Testing How It Cuts {end}");
    let marker = |id: &str, technique: &str, end: &str| TechniqueMarker {
        id: id.into(),
        position_ms: 5_000,
        end_ms: None,
        technique_id: technique.into(),
        technique_name: name(end),
        created_at: at(),
        updated_at: at(),
    };
    let mut t1 = take("t1", "Take 1");
    t1.technique_markers = vec![marker("m1", "T1", "Alpha"), marker("m2", "T2", "Beta")];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t1]),
        techniques: vec![
            Technique::new("T1", name("Alpha"), at(), at()),
            Technique::new("T2", name("Beta"), at(), at()),
        ],
        ..Setup::default()
    });
    h.settle();
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::TechniqueCluster(vec!["m1".into(), "m2".into()]),
    });
    // Each row's name, as it shows: cut, and its end still there.
    let cut_ending = |end: &'static str| -> Option<Rectangle> {
        h.ui()
            .find(move |candidate: Candidate<'_>| match &candidate {
                Candidate::Text { content, .. }
                    if content.contains('\u{2026}')
                        && content.starts_with("An")
                        && content.ends_with(end) =>
                {
                    Some(Target::from(candidate))
                }
                _ => None,
            })
            .ok()
            .map(|t| t.bounds())
    };
    let alpha = cut_ending("Alpha").expect("Alpha's row, cut in the middle");
    let beta = cut_ending("Beta").expect("Beta's row, cut in the middle");
    assert!(
        tip_fades_in(h.size, alpha.center(), || h.screen.view()),
        "Alpha whole"
    );
    assert!(
        tip_fades_in(h.size, beta.center(), || h.screen.view()),
        "Beta whole"
    );
    // A row opens its marker still.
    h.click(&name("Beta"));
    assert!(
        matches!(h.screen.open_menu(), Some(OpenMenu::Marker { marker_id, .. }) if marker_id == "m2"),
        "{:?}",
        h.screen.open_menu()
    );
}

// A marker's menu, or a cluster's, whose marks another device deleted drew
// nothing but stayed open: it held the page as a menu does (the lyrics
// editor kept waiting for the keyboard), and popped open by itself if the
// marker came back.
#[test]
fn a_marker_or_cluster_menu_closes_when_its_marks_are_deleted_remotely() {
    use vocara_store::sync::sync_engine::RemoteApplied;
    // Another device's edit of take t1, applied by sync.
    let remote_edit = |h: &mut Harness, edit: &dyn Fn(&mut AudioTrack)| {
        let mut stored = h.repo.stored();
        let mut t1 = (*stored.vocal_tracks[0]).clone();
        edit(&mut t1);
        stored.vocal_tracks = vec![Arc::new(t1)];
        h.repo.s().stored = Some(stored);
        h.send(Message::RemoteApplied(RemoteApplied {
            rows: Vec::new(),
            practice_ids: ["p1".to_string()].into_iter().collect(),
            technique_ids: Default::default(),
        }));
        h.settle();
    };
    let mut h = crowded_take();
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::EditTechnique("m1".into()),
    });
    assert!(h.screen.open_menu().is_some());
    remote_edit(&mut h, &|t| t.technique_markers.clear());
    assert!(h.track("t1").technique_markers.is_empty(), "applied");
    assert_eq!(h.screen.open_menu(), None, "the marker's menu");
    // A cluster keeps its list while one of its notes is left.
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::NoteCluster(vec!["first".into(), "second".into()]),
    });
    remote_edit(&mut h, &|t| t.notes.retain(|n| n.id != "first"));
    assert!(h.screen.open_menu().is_some());
    assert!(h.shows("0:08.8") && h.shows("Jaw"));
    remote_edit(&mut h, &|t| t.notes.retain(|n| n.id != "second"));
    assert_eq!(h.screen.open_menu(), None, "the cluster's list");
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::NoteMenu("early".into()),
    });
    assert!(h.shows(EDIT_NOTE));
    remote_edit(&mut h, &|t| t.notes.clear());
    assert_eq!(h.screen.open_menu(), None, "the note's menu");
}

// A right-click on a note opened its editor at once, where one on a
// technique marker opens its menu.
#[test]
fn a_right_click_on_a_note_opens_its_menu_which_opens_or_deletes_it() {
    let note = |t: &AudioTrack| t.notes.iter().any(|n| n.id == "first");
    let mut h = crowded_take();
    let open = |h: &mut Harness| {
        h.send(Message::Row {
            track_id: "t1".into(),
            message: track_row::Message::NoteContextMenu("first".into()),
        });
        assert!(h.screen.note_editor().is_none(), "a menu, not the editor");
    };
    open(&mut h);
    h.click(EDIT_NOTE);
    assert!(h.screen.note_editor().is_some() && h.screen.open_menu().is_none());
    h.send(Message::NoteEditor(note_editor::Message::Cancel));
    open(&mut h);
    h.click(DELETE_NOTE);
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Delete this note?");
    h.answer(DialogResult::Confirmed(false));
    assert!(note(&h.track("t1")), "kept");
    open(&mut h);
    h.click(DELETE_NOTE);
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(!note(&h.track("t1")), "deleted");
}

// A technique marker has a menu on its lane, and its card in the right
// panel's Techniques tab took no right-click; nor did a note's in Notes.
#[test]
fn a_right_click_on_a_marks_card_opens_the_menu_it_has_on_its_lane() {
    use lyrics_panel::RightTab;
    let mut h = crowded_take();
    let mut ui = LiveUi::new(h.size);
    let tab = |h: &mut Harness, tab: RightTab| {
        h.send(Message::Lyrics(lyrics_panel::Message::SetRightTab(tab)));
    };
    // The card reading `text`, the rightmost: a marker's lane reads it too.
    let mut right_click = |h: &mut Harness, text: &str| {
        let card = (0..h.count(text))
            .filter_map(|n| h.ui().find(nth(text, n)).ok())
            .map(|t| t.bounds().center())
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .expect("a card");
        ui.point_at(card);
        let messages = ui.run(h.screen.view(), live_ui::right_click());
        h.feed(messages);
        // At the pointer, and once: not on the lane as well.
        let row = if text == "Twang" {
            REMOVE_MARKER
        } else {
            EDIT_NOTE
        };
        let rows = ui.find_all(h.screen.view(), nth(row, 0));
        assert_eq!(rows.len(), 1, "{row}");
        let at = rows[0].bounds().center();
        assert!(at.distance(card) < 240.0, "{at:?}, clicked at {card:?}");
    };

    tab(&mut h, RightTab::Techniques);
    right_click(&mut h, "Twang");
    assert_eq!(
        h.screen.open_menu(),
        Some(&OpenMenu::Marker {
            track_id: "t1".into(),
            marker_id: "m1".into(),
            listed: true,
        })
    );
    assert!(h.shows(OPEN_IN_LIBRARY));
    // It goes with its card, as the tab is left.
    tab(&mut h, RightTab::Notes);
    assert_eq!(h.screen.open_menu(), None);
    tab(&mut h, RightTab::Techniques);
    right_click(&mut h, "Twang");
    h.click(REMOVE_MARKER);
    assert!(h.screen.open_menu().is_none());
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(h.track("t1").technique_markers.is_empty(), "removed");

    tab(&mut h, RightTab::Notes);
    right_click(&mut h, "Jaw");
    h.click(DELETE_NOTE);
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(h.track("t1").notes.iter().all(|n| n.id != "second"));

    // The panel lists the card no more: no menu is left open over it.
    let note = "Breath before the phrase";
    right_click(&mut h, note);
    tab(&mut h, RightTab::Techniques);
    assert_eq!(h.screen.open_menu(), None);
    tab(&mut h, RightTab::Notes);
    right_click(&mut h, note);
    let toggle = || Message::Lyrics(lyrics_panel::Message::ToggleLyricsPanel);
    h.send(toggle());
    assert_eq!(h.screen.open_menu(), None, "the panel closed");
    h.send(toggle());
    tab(&mut h, RightTab::Techniques);
    // One on the lane stays.
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::NoteContextMenu("early".into()),
    });
    tab(&mut h, RightTab::Notes);
    assert!(h.screen.open_menu().is_some());
}

// A menu row ends in "…" exactly when a dialog follows it (a name, a
// confirmation, a file, a note's text, a technique), as a macOS menu item
// that asks for more does. Each row of each menu, picked: the test before
// compared the labels with a list of them.
#[test]
fn a_menu_row_ends_in_an_ellipsis_exactly_when_a_dialog_follows() {
    // An export asks where to save only what is there to be saved: a file,
    // which none of the picks reads.
    let on_disk = |track: AudioTrack| {
        track.with_audio(
            concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"),
            0,
            1000,
            Vec::new(),
        )
    };
    let page = || {
        let t1 = on_disk((*crowded_take().track("t1")).clone());
        let mut p = practice(vec![t1, take("t2", "Take 2")]);
        p.reference = Some(Arc::new(AudioTrack {
            kind: AudioTrackKind::Reference,
            ..on_disk(backing())
        }));
        p.fx_buses = vec![Arc::new(FxBus::new("b1", "Verb", TrackFx::flat()))];
        p.versions
            .push(Arc::new(TakeVersion::new("v2", "Soft", at())));
        let mut h = Harness::open(Setup {
            practice: p,
            separation: true,
            techniques: vec![Technique::new("T1", "Twang", at(), at())],
            ..Setup::default()
        });
        // The original's lane, not the (missing) accompaniment's.
        h.send(Message::SetPlayReference(true));
        h.settle();
        // Where the take can be split, whose row is greyed elsewhere.
        h.at_ms(h.track("t1").end_ms().unsigned_abs() / 2);
        h
    };
    let row = |track_id: &str, message: track_row::Message| Message::Row {
        track_id: track_id.into(),
        message,
    };
    let lanes = |message: analysis_lanes::Message| Message::Lanes {
        track_id: "t1".into(),
        message,
    };
    let clip = page().track("t1").clips[0].id.clone();
    let menus = [
        (row("t1", track_row::Message::ContextMenu), 10),
        // A backing's and a bus's "Auto" colour among theirs.
        (row("acc", track_row::Message::ContextMenu), 6),
        (row("t1", track_row::Message::ClipContextMenu(clip)), 2),
        (Message::OpenBusMenu("b1".into()), 4),
        (lanes(analysis_lanes::Message::NoteMenu("first".into())), 2),
        (
            lanes(analysis_lanes::Message::EditTechnique("m1".into())),
            2,
        ),
        (Message::OpenInterpretations, 5),
    ];
    for (open, expected) in menus {
        let texts = |h: &Harness| {
            let mut texts: Vec<String> = Vec::new();
            let _ = h.ui().find(|c: Candidate<'_>| {
                if let Candidate::Text { content, .. } = &c {
                    texts.push(content.to_string());
                }
                None::<Target>
            });
            texts
        };
        let opened = |h: &mut Harness| {
            h.send(open.clone());
            assert!(h.screen.open_menu().is_some(), "{open:?}");
        };
        let mut h = page();
        opened(&mut h);
        let with_menu = texts(&h);
        // The menu's texts, its icons aside: those the page does not have,
        // or has fewer of, once it is closed.
        h.send(Message::DismissMenu);
        let mut on_page = texts(&h);
        let labels: Vec<String> = with_menu
            .into_iter()
            .filter(|text| text.contains(char::is_alphanumeric))
            .filter(|text| match on_page.iter().position(|t| t == text) {
                Some(i) => {
                    on_page.swap_remove(i);
                    false
                }
                None => true,
            })
            .collect();
        let mut rows = 0;
        for label in labels {
            let mut h = page();
            opened(&mut h);
            let last = h.count(&label) - 1;
            h.click_nth(&label, last);
            if h.screen.open_menu().is_some() {
                continue; // a caption, not a row
            }
            h.settle();
            rows += 1;
            let asks = h.dialog.is_some()
                || h.screen.note_editor().is_some()
                || h.screen.technique_picker().is_some()
                || !h.picks.is_empty()
                || h.save_panels.load(Ordering::SeqCst) > 0;
            assert_eq!(label.ends_with('\u{2026}'), asks, "{label:?} in {open:?}");
        }
        assert_eq!(rows, expected, "every row of {open:?}");
    }
}

// A practice could not be renamed anywhere; its toolbar title's double click
// now asks for a new title, as Home's card menu does.
#[test]
fn a_double_click_on_the_practice_title_renames_the_practice() {
    let mut h = two_takes();
    let title = h.practice().title.clone();
    h.send(Message::Transport(
        detail_transport_bar::Message::RenamePractice,
    ));
    let Dialog::Prompt(rename) = h.dialog.take().expect("a dialog").dialog else {
        panic!("a prompt");
    };
    assert_eq!(rename.title, "Rename practice");
    assert_eq!(rename.initial.as_deref(), Some(title.as_str()));
    // Cancelled, or the same title: nothing to save.
    h.send(Message::Transport(
        detail_transport_bar::Message::RenamePractice,
    ));
    h.answer(DialogResult::Text(None));
    h.settle();
    assert_eq!(h.repo.stored().title, title);
    h.send(Message::Transport(
        detail_transport_bar::Message::RenamePractice,
    ));
    h.answer(DialogResult::Text(Some(" Hai Kuo Tian Kong ".into())));
    h.settle();
    assert_eq!(h.practice().title, "Hai Kuo Tian Kong");
    assert_eq!(h.repo.stored().title, "Hai Kuo Tian Kong", "saved");
    assert!(h.shows("Hai Kuo Tian Kong"), "the toolbar reads it");
}

/// A double click at a Mac's usual speed (350 to 450 ms between its clicks)
/// on the practice's title or a take's name opened no rename, but a hurried
/// one did.
#[test]
fn a_double_click_at_a_macs_usual_speed_renames_the_practice_and_a_take() {
    for apart in [120, 350, 450].map(Duration::from_millis) {
        let mut h = two_takes();
        let title = h.practice().title.clone();
        let at = h.find(&title).expect("the title").bounds().center();
        let (_, second) = double_click_at(&mut h, at, apart);
        let renames = |sent: &Message| {
            use detail_transport_bar::Message::RenamePractice;
            matches!(sent, Message::Transport(RenamePractice))
        };
        assert!(second.iter().any(renames), "{apart:?}: {second:?}");
        let mut h = two_takes();
        let at = {
            let mut ui = h.ui();
            // Its header's: the first is the inspector's.
            let name = ui.find(nth("Take 1", 1)).expect("the take's name");
            name.visible_bounds().expect("in sight").center()
        };
        let (_, second) = double_click_at(&mut h, at, apart);
        assert!(
            second.iter().any(|sent| matches!(
                sent,
                Message::Row {
                    message: track_row::Message::Rename,
                    ..
                }
            )),
            "{apart:?}: {second:?}"
        );
    }
}

// "Delete this clip?" did not say which, over overlapping clips.
#[test]
fn the_delete_clip_question_names_the_clip_by_its_take_and_start() {
    let mut h = two_takes();
    for (clip, said) in [
        (
            "c1",
            "This removes the clip at 0:00 on \u{201c}Take 1\u{201d}",
        ),
        (
            "c2",
            "This removes the clip at 0:12 on \u{201c}Take 1\u{201d}",
        ),
    ] {
        h.send(Message::Row {
            track_id: "t1".into(),
            message: track_row::Message::ClipContextMenu(clip.into()),
        });
        h.click(DELETE_CLIP);
        let Dialog::Confirm(confirm) = h.dialog() else {
            panic!("a confirmation");
        };
        assert_eq!(confirm.title, "Delete this clip?");
        let body = confirm.body.clone().unwrap_or_default();
        assert!(body.starts_with(said), "{body}");
        h.answer(DialogResult::Confirmed(false));
    }
}

// The clip-delete question said it removed "the notes inside it", though
// another clip's notes lying under the clip stay: it counts what goes, the
// notes and technique markers the clip owns.
#[test]
fn the_delete_clip_question_counts_the_notes_and_markers_the_clip_owns() {
    use vocara_model::models::audio_track::AudioClip;
    use vocara_model::models::practice_note::PracticeNote;
    use vocara_model::models::technique_marker::TechniqueMarker;
    let clip = |id: &str, start_ms: i64| AudioClip {
        id: id.into(),
        audio_file_path: format!("/pool/{id}.wav"),
        duration_ms: 4000,
        start_ms,
        waveform_peaks: Vec::new(),
    };
    let note = |id: &str, position_ms: i64| PracticeNote {
        id: id.into(),
        position_ms,
        end_ms: None,
        content: id.into(),
        created_at: at(),
        updated_at: at(),
    };
    let mut t1 = take("t1", "Take 1");
    t1.clips = vec![clip("a", 0), clip("b", 5000)];
    t1.notes = vec![note("on a", 1000), note("on b", 6000), note("also b", 7000)];
    t1.technique_markers = vec![TechniqueMarker {
        id: "m1".into(),
        position_ms: 2000,
        end_ms: None,
        technique_id: "T1".into(),
        technique_name: "Twang".into(),
        created_at: at(),
        updated_at: at(),
    }];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t1]),
        ..Setup::default()
    });
    let mut asked = |clip: &str| {
        h.send(Message::Row {
            track_id: "t1".into(),
            message: track_row::Message::ClipContextMenu(clip.into()),
        });
        h.click(DELETE_CLIP);
        let Dialog::Confirm(confirm) = h.dialog() else {
            panic!("a confirmation");
        };
        let body = confirm.body.clone().unwrap_or_default();
        h.answer(DialogResult::Confirmed(false));
        body
    };
    let a = asked("a");
    assert!(
        a.ends_with(", its audio file, its 1 note and 1 technique marker. This cannot be undone."),
        "{a}"
    );
    let b = asked("b");
    assert!(
        b.ends_with(", its audio file and its 2 notes. This cannot be undone."),
        "{b}"
    );
}

// A delete's question listed what goes with two "and"s: "…, its audio file
// and its 31 notes and 3 technique markers."
#[test]
fn a_delete_question_lists_what_goes_with_one_and() {
    use update::removes;
    let clip = "the clip at 0:06";
    let cases = [
        (
            Some("its audio file"),
            0,
            0,
            "the clip at 0:06 and its audio file",
        ),
        (
            Some("its audio file"),
            1,
            0,
            "the clip at 0:06, its audio file and its 1 note",
        ),
        (
            Some("its audio file"),
            31,
            0,
            "the clip at 0:06, its audio file and its 31 notes",
        ),
        (
            Some("its audio file"),
            0,
            1,
            "the clip at 0:06, its audio file and its 1 technique marker",
        ),
        (
            Some("its audio file"),
            0,
            3,
            "the clip at 0:06, its audio file and its 3 technique markers",
        ),
        (
            Some("its audio file"),
            1,
            1,
            "the clip at 0:06, its audio file, its 1 note and 1 technique marker",
        ),
        (
            Some("its audio file"),
            31,
            3,
            "the clip at 0:06, its audio file, its 31 notes and 3 technique markers",
        ),
        // No audio (a take whose clips were all deleted).
        (None, 0, 0, "the clip at 0:06"),
        (None, 2, 0, "the clip at 0:06 and its 2 notes"),
        (
            None,
            2,
            1,
            "the clip at 0:06, its 2 notes and 1 technique marker",
        ),
    ];
    for (audio, notes, markers, listed) in cases {
        assert_eq!(
            removes(clip, audio, notes, markers),
            format!("This removes {listed}. This cannot be undone."),
            "{audio:?} {notes} {markers}"
        );
    }
}

// The delete-take question read "This removes the take, its audio and its
// notes." whatever the take held: no counts, and not a word of its
// technique markers, which go too.
#[test]
fn the_delete_take_question_counts_the_notes_and_markers_that_go() {
    use vocara_model::models::practice_note::PracticeNote;
    use vocara_model::models::technique_marker::TechniqueMarker;
    let note = |id: &str| PracticeNote {
        id: id.into(),
        position_ms: 100,
        end_ms: None,
        content: id.into(),
        created_at: at(),
        updated_at: at(),
    };
    let marker = |id: &str| TechniqueMarker {
        id: id.into(),
        position_ms: 200,
        end_ms: None,
        technique_id: "T1".into(),
        technique_name: "Twang".into(),
        created_at: at(),
        updated_at: at(),
    };
    let mut t1 = take("t1", "Take 1");
    t1.notes = (0..33).map(|n| note(&format!("n{n}"))).collect();
    t1.technique_markers = (0..5).map(|n| marker(&format!("m{n}"))).collect();
    let mut t2 = take("t2", "Take 2");
    t2.clips.clear();
    t2.technique_markers = vec![marker("only")];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t1, t2]),
        ..Setup::default()
    });
    let Dialog::Confirm(delete) = asked(&mut h, "t1", TrackAction::Delete) else {
        panic!("a confirmation");
    };
    assert_eq!(
        delete.body.as_deref(),
        Some(
            "This removes the take, its audio, its 33 notes and 5 technique markers. This \
             cannot be undone."
        )
    );
    // A take with no clip has no audio to lose.
    let Dialog::Confirm(delete) = asked(&mut h, "t2", TrackAction::Delete) else {
        panic!("a confirmation");
    };
    assert_eq!(
        delete.body.as_deref(),
        Some("This removes the take and its 1 technique marker. This cannot be undone.")
    );
}

// A trackpad's pinch over the arrange did nothing. Fingers moving apart
// over a lane zoom the timeline in by the pinch's scale, keeping the time
// under the pointer in place, through the zoom the slider reads.
#[test]
fn a_pinch_over_a_lane_zooms_about_the_pointers_time_and_the_slider_follows() {
    use crate::ui::core::widgets::pan_zoom::testing::Trackpad;
    use iced_winit::gesture::Phase;

    // A minute's backing: room for two halvings of the span.
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.accompaniment = Some(Arc::new(backing()));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    // The lanes' timeline starts right of the header column, which starts
    // 14 px left of the section labels.
    let section = h.find("Vocal takes").expect("the takes header").bounds();
    let left = section.x - 14.0 + track_row::TRACK_HEADER_W;
    let y = lane_at(&h, "Take 1").y;
    let view = |h: &Harness| {
        h.vm().with_playback(|p, host| {
            (
                p.view_start_ms(host),
                p.view_span_ms(host),
                p.timeline_zoom(host),
            )
        })
    };
    let mut ui = LiveUi::new(h.size);
    let mut pad = Trackpad::new();
    let t0 = Instant::now();
    let mut anchors = Vec::new();
    // Twice: 100 px into the timeline, then 300 px.
    for (n, x) in [(0u64, left + 100.0), (1, left + 300.0)] {
        let (start, span, zoom) = view(&h);
        let at = t0 + Duration::from_millis(10 * n);
        let sent = ui.run_sent(
            h.screen.view(),
            [
                (live_ui::move_to(x, y), None),
                pad.pinch(Phase::Began, 0.0, at),
                // Apart to twice the zoom: half the span.
                pad.pinch(Phase::Changed, 1.0, at),
                pad.pinch(Phase::Ended, 0.0, at),
            ],
        );
        let [Message::ZoomView { factor, anchor }] = sent.as_slice() else {
            panic!("{sent:?}")
        };
        assert!((factor - 0.5).abs() < 1e-9, "{factor}");
        let anchor = *anchor;
        anchors.push(anchor);
        h.feed(sent);
        let (next_start, next_span, next_zoom) = view(&h);
        assert_eq!(next_span, (span as f64 * 0.5).round() as i64);
        // The time under the pointer, before and after.
        let before = start as f64 + anchor * span as f64;
        let after = next_start as f64 + anchor * next_span as f64;
        assert!((after - before).abs() <= 1.0, "{after} for {before}");
        assert!(
            next_zoom > zoom,
            "the slider follows: {next_zoom} after {zoom}"
        );
    }
    // The anchors are the pointer's places across the timeline: 300 px is
    // three times as far in as 100.
    let [first, second] = anchors[..] else {
        panic!("{anchors:?}")
    };
    assert!(
        first > 0.0 && (second / first - 3.0).abs() < 1e-3,
        "{anchors:?}"
    );
}

/// The text `label` drawn on the row of the lane header reading `header`
/// (a lane's chip, not a namesake elsewhere on the page).
fn on_lane_row(h: &Harness, header: &str, label: &str) -> Option<iced::Rectangle> {
    let row = h.find(header)?.bounds();
    (0..)
        .map_while(|n| h.ui().find(nth(label, n)).ok())
        .map(|t| t.bounds())
        .find(|b| b.x > row.x + row.width && (b.center_y() - row.center_y()).abs() < 16.0)
}

/// Clicks the middle of `at`.
fn click_at(h: &mut Harness, at: iced::Rectangle) {
    let messages = LiveUi::new(h.size).run(
        h.screen.view(),
        [
            live_ui::move_to(at.center_x(), at.center_y()),
            live_ui::press(),
            live_ui::release(),
        ],
    );
    h.feed(messages);
}

// The tester's case for the timeline's fit: two notes and a marker at
// 23.7 s on Take 1, past every clip but the backing and Take 2's later
// one. Deleting the backing, then that clip, shrank the timeline to 18.4 s:
// the notes and the marker were drawn nowhere, while the lanes read
// "2 notes" and "1 marker" and the Notes panel opened "Note at 0:23.7".
#[test]
fn notes_and_markers_past_the_audio_stay_on_their_lanes_as_deletes_fit_the_timeline() {
    use crate::ui::song_practice_detail::view_model::analysis_cache::AnalysisLane;
    use vocara_model::models::practice_note::PracticeNote;
    use vocara_model::models::technique_marker::TechniqueMarker;
    let clip = |id: &str, start_ms: i64, duration_ms: i64| AudioClip {
        id: id.into(),
        audio_file_path: format!("/pool/{id}.wav"),
        duration_ms,
        start_ms,
        waveform_peaks: Vec::new(),
    };
    let note = |id: &str, position_ms: i64, content: &str| PracticeNote {
        id: id.into(),
        position_ms,
        end_ms: None,
        content: content.into(),
        created_at: at(),
        updated_at: at(),
    };
    let mut t1 = take("t1", "Take 1");
    t1.clips = vec![clip("t1a", 0, 16_000)];
    t1.notes = vec![
        note("a", 23_700, "End note A"),
        note("b", 23_900, "End note B"),
    ];
    t1.technique_markers = vec![TechniqueMarker {
        id: "m1".into(),
        position_ms: 23_700,
        end_ms: None,
        technique_id: "T1".into(),
        technique_name: "Twang".into(),
        created_at: at(),
        updated_at: at(),
    }];
    let mut t2 = take("t2", "Take 2");
    t2.clips = vec![clip("early", 0, 6000), clip("late", 14_000, 7000)];
    let mut p = practice(vec![t1, t2]);
    p.accompaniment = Some(Arc::new(
        AudioTrack::new("acc", AudioTrackKind::Accompaniment, "Backing", at()).with_audio(
            "/pool/acc.wav",
            0,
            26_000,
            Vec::new(),
        ),
    ));
    let techniques = vec![Technique::new("T1", "Twang", at(), at())];
    let mut h = Harness::open(Setup {
        practice: p,
        techniques: techniques.clone(),
        ..Setup::default()
    });
    // Take 1's Notes and Techniques lanes, folded out.
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ToggleExpand,
    });
    for lane in [AnalysisLane::Notes, AnalysisLane::Technique] {
        h.send(Message::Lanes {
            track_id: "t1".into(),
            message: analysis_lanes::Message::ToggleLane {
                track_id: "t1".into(),
                lane,
            },
        });
    }
    h.settle();
    // The backing, then Take 2's later clip.
    h.send(Message::Row {
        track_id: "acc".into(),
        message: track_row::Message::ContextMenu,
    });
    h.send(Message::TrackMenu(TrackAction::Delete));
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(h.practice().accompaniment.is_none(), "the backing went");
    h.send(Message::Row {
        track_id: "t2".into(),
        message: track_row::Message::ClipContextMenu("late".into()),
    });
    h.click(DELETE_CLIP);
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert_eq!(h.track("t2").clips.len(), 1, "the later clip went");

    let check = |h: &mut Harness, when: &str| {
        // Fitted to the later note and its tail, not to the audio's 16 s.
        assert_eq!(
            h.practice().timeline_duration_ms,
            23_900 + 3585,
            "{when}: the timeline"
        );
        // Each lane draws what its header counts: the two notes as one
        // cluster of 2, the marker as its pill.
        let cluster = on_lane_row(h, "2 notes", "2")
            .unwrap_or_else(|| panic!("{when}: the notes' cluster on their lane"));
        let pill = on_lane_row(h, "1 marker", "Twang")
            .unwrap_or_else(|| panic!("{when}: the marker's pill on its lane"));
        // And each opens: the cluster lists both notes, each note its
        // editor; the marker its menu.
        click_at(h, cluster);
        assert!(
            matches!(h.screen.open_menu(), Some(OpenMenu::NoteCluster { ids, .. }) if ids == &["a", "b"]),
            "{when}: {:?}",
            h.screen.open_menu()
        );
        h.click("End note B");
        let editor = h.screen.note_editor().expect("the note opened");
        assert_eq!(editor.title(), "Note at 0:23.9", "{when}");
        h.send(Message::NoteEditor(note_editor::Message::Cancel));
        h.settle();
        click_at(h, pill);
        assert!(
            matches!(h.screen.open_menu(), Some(OpenMenu::Marker { marker_id, .. }) if marker_id == "m1"),
            "{when}: {:?}",
            h.screen.open_menu()
        );
        assert!(h.shows("0:23.7"), "{when}: the marker's menu says when");
        h.send(Message::DismissMenu);
    };
    check(&mut h, "after the deletes");

    // And after the practice is left and opened again.
    let (repo, services) = (Arc::clone(&h.repo), h.services.clone());
    drop(h);
    let mut h = Harness::open_on(
        Setup {
            repo: Some(repo),
            techniques,
            ..Setup::default()
        },
        services,
    );
    assert!(h.vm().analysis().is_track_expanded("t1"), "kept folded out");
    check(&mut h, "after a reopen");
}

// Two devices each added a first bus offline: two lanes read "Bus 1", in
// one colour. Each says in a tooltip on its name which it is, as the output
// menus do.
#[test]
fn a_bus_lane_of_a_name_two_buses_have_says_which_it_is_in_its_tooltip() {
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    let mut routed = take("t1", "Take 1");
    routed.bus_id = Some("b2".into());
    let mut p = practice(vec![routed]);
    p.fx_buses = ["b1", "b2"]
        .map(|id| Arc::new(FxBus::new(id, "Bus 1", TrackFx::flat())))
        .to_vec();
    let h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    // The output of the take, in the inspector, then the two lanes.
    let said = ["1 take", "Nothing routed to it", "1 take"];
    for (n, about) in said.into_iter().enumerate() {
        let name = h.ui().find(nth("Bus 1", n)).expect("the bus's name");
        let at = name.visible_bounds().expect("in sight").center();
        let tip = format!("Bus 1 \u{b7} {about}");
        assert!(tip_reads(h.size, at, h.screen.view(), &tip), "{n}: {tip}");
    }
}

/// Three technique markers of one take, drawn as a cluster, and their names.
fn a_marker_cluster() -> (Harness, [&'static str; 3]) {
    let names = ["Belt", "Growl", "Twang"];
    let mut t1 = take("t1", "Take 1");
    t1.technique_markers = names
        .iter()
        .zip(1i64..)
        .map(|(name, n)| TechniqueMarker {
            id: format!("m{n}"),
            position_ms: 1000 + n,
            end_ms: None,
            technique_id: format!("T{n}"),
            technique_name: name.to_string(),
            created_at: at(),
            updated_at: at(),
        })
        .collect();
    let techniques = names
        .iter()
        .zip(1..)
        .map(|(name, n)| Technique::new(format!("T{n}"), *name, at(), at()))
        .collect();
    let h = Harness::open(Setup {
        practice: practice(vec![t1]),
        techniques,
        ..Setup::default()
    });
    (h, names)
}

/// The list of [`a_marker_cluster`]'s markers, opened.
fn open_the_cluster(h: &mut Harness) {
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::TechniqueCluster(
            (1..=3).map(|n| format!("m{n}")).collect(),
        ),
    });
}

/// A technique marker picked from its cluster's list has its own menu come
/// up in the list's place, under the pointer: a double click on the second
/// of three opened the library, and one on the third asked to remove it.
#[test]
fn a_double_click_on_a_clusters_marker_picks_nothing_in_its_menu() {
    let (mut h, names) = a_marker_cluster();
    for (name, n) in names.iter().zip(1..) {
        open_the_cluster(&mut h);
        let entry = h.find(name).expect("listed").bounds().center();
        let (first, second) = double_click_at(&mut h, entry, Duration::from_millis(200));
        assert!(
            matches!(&first[..], [Message::MarkerMenu(MarkerAction::ShowMarker(id))]
                if *id == format!("m{n}")),
            "{first:?}"
        );
        assert!(second.is_empty(), "{name}: {second:?}");
        assert!(
            matches!(h.screen.open_menu(), Some(OpenMenu::Marker { .. })),
            "its menu is still up"
        );
        h.send(Message::DismissMenu);
    }
}

/// A pick in a marker's menu less than 24 px from the pick in its cluster's
/// list, 0.4 s after it, was taken for a double click's second that had
/// drifted, and did nothing. Sooner than anyone could have aimed, it still
/// is, and so is one right there.
#[test]
fn a_quick_pick_beside_the_last_in_the_menu_that_took_its_place_is_taken() {
    let (mut h, names) = a_marker_cluster();
    // What a click `down` from one on the second marker listed, `after` it,
    // sent.
    let mut picked = |down: f32, after: u64| {
        open_the_cluster(&mut h);
        let entry = h.find(names[1]).expect("listed").bounds().center();
        let on = Vector::new(0.0, down);
        let (_, second) = two_clicks(&mut h, entry, on, Duration::from_millis(after));
        h.send(Message::DismissMenu);
        second
    };
    for (down, after) in [(10.0, 400), (20.0, 300)] {
        let sent = picked(down, after);
        assert!(
            matches!(sent[..], [Message::MarkerMenu(_)]),
            "{down} px on, {after} ms on: {sent:?}"
        );
    }
    for (down, after) in [(20.0, 200), (4.0, 400)] {
        let sent = picked(down, after);
        assert!(sent.is_empty(), "{down} px on, {after} ms on: {sent:?}");
    }
}

// ------------------------------------------ the inspector's scroll bars

// At 1280 x 800 with the dock open, Output, pinned, cut the inspector's Send
// row in half, and at 900 the list of effects ended at the sixth of eight,
// with nothing at rest to say that either scrolls. The strip's bar is up while
// the strip scrolls, the list's while it scrolls alone (they share an edge),
// and Output and the footer stay whole under both.
#[test]
fn the_inspector_shows_a_scroll_bar_at_rest_wherever_it_cuts_its_content() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.fx_buses = vec![Arc::new(FxBus::new("b1", "Reverb", TrackFx::flat()))];
    let mut h = Harness::open(Setup {
        practice: p,
        graph: true,
        ..Setup::default()
    });
    h.send(Message::Dock(bottom_dock::Message::ToggleDock));
    assert!(h.vm().analysis().dock_open());
    // The bars at the top of the strip and of its list: a thumb is lighter
    // than the panel beside it.
    let bars = |h: &mut Harness, height: f32| {
        h.size = Size::new(1280.0, height);
        let name = h.find("Preset").expect("the FX panel").bounds();
        let list = h.find("Equalizer").expect("the first effect").bounds();
        let x = left_panel::PANEL_WIDTH as usize - 8;
        let up = |frame: &live_ui::Frame, y: f32| {
            frame.pixel(x, y as usize)[0] > frame.pixel(x - 7, y as usize)[0] + 40
        };
        let mut ui = LiveUi::new(h.size);
        let frame = ui.snapshot(h.screen.view());
        for label in ["Output", "M"] {
            let whole = h.find(label).expect(label);
            assert!(whole.bounds().x < left_panel::PANEL_WIDTH, "{label}");
            let seen = whole.visible_bounds().expect(label);
            assert_eq!(seen.height, whole.bounds().height, "{label} at {height}");
        }
        (up(&frame, name.y - 30.0), up(&frame, list.center_y()))
    };
    // The strip's thumb ends over the list's first row here: no second one is
    // under it.
    assert_eq!(bars(&mut h, 680.0), (true, false), "the strip's alone");
    // From there the list gives way, not the Send row: at 760 and 780 it was
    // out of sight, at 800 cut in half.
    for height in [740.0, 760.0, 780.0, 800.0, 900.0] {
        assert_eq!(bars(&mut h, height), (false, true), "the list's, {height}");
        let send = h.find("Send").expect("the send slot");
        let seen = send.visible_bounds().map(|seen| seen.height);
        assert_eq!(seen, Some(send.bounds().height), "Send at {height}");
    }
    assert_eq!(bars(&mut h, 1200.0), (false, false), "all of it in sight");
}

/// A page of a take `secs` long, its `lane` alone folded out under it.
fn marker_lane_of(secs: i64, lane: AnalysisLane) -> Harness {
    let mut t1 = take("t1", "Take 1");
    t1.clips[0].duration_ms = secs * 1000;
    let mut song = practice(vec![t1]);
    song.timeline_duration_ms = secs * 1000;
    let mut h = Harness::open(Setup {
        practice: song,
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ToggleExpand,
    });
    let shown = h.vm().analysis().lanes_for("t1");
    let (wanted, others): (Vec<_>, Vec<_>) = shown.iter().copied().partition(|l| *l == lane);
    for l in wanted.is_empty().then_some(lane).into_iter().chain(others) {
        h.send(Message::Lanes {
            track_id: "t1".into(),
            message: analysis_lanes::Message::ToggleLane {
                track_id: "t1".into(),
                lane: l,
            },
        });
    }
    h.settle();
    h
}

/// The middle of `lane`, a marker lane alone under its take, down the page:
/// under the tab bar, whose tab of its name stands left of the side panel's.
fn lane_y(h: &Harness, lane: AnalysisLane) -> f32 {
    use analysis_lanes::{LANE_TOOLBAR_HEIGHT, MARKER_LANE_HEIGHT};
    let label = analysis_lanes::lane_label(lane);
    let mut named: Vec<_> = (0..)
        .map_while(|n| h.ui().find(nth(label, n)).ok())
        .map(|t| t.bounds())
        .collect();
    named.sort_by(|a, b| a.x.total_cmp(&b.x));
    let tab = named.get(1).expect("the lane's header, then its tab");
    tab.center_y() + (LANE_TOOLBAR_HEIGHT + MARKER_LANE_HEIGHT) / 2.0
}

// A range starts where it was pressed, so a click whose release came 2 px
// further along was already one ("Note across 1:30.0 – 1:30.8" in four
// minutes): up to some pixels it is still a click, on either lane, however
// long the song and in however many moves the pointer went.
#[test]
fn a_click_that_wobbles_marks_a_point_and_a_drag_a_range() {
    for (lane, secs) in [
        (AnalysisLane::Notes, 60),
        (AnalysisLane::Notes, 240),
        (AnalysisLane::Technique, 60),
        (AnalysisLane::Technique, 240),
    ] {
        let title = |by: i32, step: usize| {
            let mut h = marker_lane_of(secs, lane);
            let y = lane_y(&h, lane);
            let mut events = vec![live_ui::move_to(700.0, y), live_ui::press()];
            events.extend(
                (1..=by.abs())
                    .step_by(step)
                    .chain([by.abs()])
                    .map(|i| live_ui::move_to(700.0 + (i * by.signum()) as f32, y)),
            );
            events.push(live_ui::release());
            let messages = LiveUi::new(h.size).run(h.screen.view(), events);
            h.feed(messages);
            match lane {
                AnalysisLane::Notes => h.screen.note_editor().map(|e| e.title().to_string()),
                _ => h.screen.technique_picker().map(|p| p.title().to_string()),
            }
            .expect("the lane's click asks for what to add")
        };
        for by in [2, 3, -2, -3] {
            for step in [1, 10] {
                let said = title(by, step);
                assert!(
                    said.contains(" at "),
                    "{lane:?}, {secs} s, {by} px in steps of {step}: {said}"
                );
            }
        }
        for by in [12, -12] {
            for step in [1, 20] {
                let said = title(by, step);
                assert!(
                    said.contains(" across "),
                    "{lane:?}, {secs} s, {by} px in steps of {step}: {said}"
                );
            }
        }
    }
}

/// A scroll view of the inspector: its place, what it holds and how far it
/// is scrolled.
#[derive(Debug, Clone, Copy)]
struct Scrolled {
    at: iced::Rectangle,
    content: f32,
    by: f32,
}

/// The inspector's scroll views that hold more than they show.
fn cut_scroll_views(ui: &mut LiveUi, h: &Harness) -> Vec<Scrolled> {
    let inspector = h.screen.left_panel_view(h.practice());
    ui.find_all(inspector, |candidate: Candidate<'_>| {
        let Candidate::Scrollable {
            bounds,
            visible_bounds,
            content_bounds,
            translation,
            ..
        } = candidate
        else {
            return None;
        };
        (content_bounds.height > bounds.height + 0.5).then(|| {
            assert_eq!(visible_bounds, Some(bounds), "a view cut by another");
            Scrolled {
                at: bounds,
                content: content_bounds.height,
                by: translation.y,
            }
        })
    })
}

// Between 786 and 846 px of window, the dock open, the strip fitted and gave
// its list of effects no bar, as if it scrolled itself: five of a take's nine
// effects were out of sight with nothing to say so. With a bus to send to,
// the strip's bar at its end stopped short of the last five. And four sends
// left the list 24 px. Whatever is cut has one bar now, which reaches its end.
#[test]
fn a_bar_reaches_whatever_the_inspector_cuts_at_any_height() {
    let bus = |i: usize| {
        Arc::new(FxBus::new(
            format!("b{i}"),
            format!("Room {i}"),
            TrackFx::flat(),
        ))
    };
    for (what, sends, buses, on_bus) in [
        ("a take and no bus", 0, 0, false),
        ("a take and a bus", 0, 1, false),
        ("a take with four sends", 4, 4, false),
        ("a bus", 0, 1, true),
        ("a bus with four sends", 4, 5, true),
    ] {
        let send =
            |to: usize| vocara_model::models::audio_fx::TrackSend::new(format!("b{to}"), 0.0);
        let mut t1 = take("t1", "Take 1");
        let mut buses: Vec<_> = (0..buses).map(bus).collect();
        if on_bus {
            if let Some(own) = buses.first_mut().map(Arc::make_mut) {
                own.sends = (1..=sends).map(send).collect();
            }
        } else {
            t1.sends = (0..sends).map(send).collect();
        }
        let mut p = practice(vec![t1]);
        p.fx_buses = buses;
        let mut h = Harness::open(Setup {
            practice: p,
            ..Setup::default()
        });
        if on_bus {
            h.send(Message::SelectBus("b0".into()));
        }
        // Every height the panel has in windows of 680 to 1100 px, the dock
        // open or closed, and some more.
        for height in (200..=1000).step_by(2) {
            let place = format!("{what}, {height} px");
            let mut ui = LiveUi::new(Size::new(left_panel::PANEL_WIDTH, height as f32));
            let cut = cut_scroll_views(&mut ui, &h);
            assert!(cut.len() <= 1, "{place}: {cut:?}");
            let Some(view) = cut.first() else { continue };
            // Its thumb, dragged down to its end.
            let x = view.at.x + view.at.width - 6.0;
            ui.run(
                h.screen.left_panel_view(h.practice()),
                [
                    live_ui::redraw(),
                    live_ui::move_to(x, view.at.y + 12.0),
                    live_ui::press(),
                    live_ui::move_to(x, height as f32),
                    live_ui::release(),
                ],
            );
            let end = cut_scroll_views(&mut ui, &h);
            assert_eq!(
                end.first().map(|v| v.by),
                Some((view.content - view.at.height).round()),
                "{place}: {end:?}"
            );
            // Room to work in, where the list alone scrolls.
            assert!(view.at.height > 90.0 || height < 260, "{place}: {view:?}");
        }
    }
}

// Lining a clip up by ear while the song plays: held still, it jumped a page
// on as the view followed the playhead, and letting go saved it there. The
// view waits for the release.
#[test]
fn a_clip_held_still_stays_where_it_is_while_the_song_plays_on() {
    use live_ui::{move_to, press, redraw, release};

    let mut p = practice(vec![AudioTrack {
        clips: Vec::new(),
        ..take("t1", "Take 1")
    }
    .with_audio("/pool/t1.wav", 0, 6000, Vec::new())]);
    p.accompaniment = Some(Arc::new(backing()));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    // A sixth of the timeline in view, 11.5 s, playing.
    let zoomed = h
        .screen
        .vm
        .playback_do(|p, host| p.zoom_timeline(host, 1.0 / 6.0));
    let mut step = Step::new();
    h.screen.absorb(zoomed, &mut step);
    h.absorb(step);
    h.send(Message::Transport(
        detail_transport_bar::Message::TogglePlay,
    ));
    plays_to(&mut h, 7_000);
    let start = |h: &Harness| h.track("t1").clips[0].start_ms;
    let view = |h: &Harness| h.vm().with_playback(|p, host| p.view_start_ms(host));
    assert_eq!((start(&h), view(&h)), (0, 0));
    let y = header_label(&h, "Take 1").center_y();
    let headers = h.find("Vocal takes").expect("the section").bounds().x - 14.0;
    let x = headers + track_row::TRACK_HEADER_W + 60.0;
    let mut ui = LiveUi::new(h.size);
    let run = |h: &mut Harness, ui: &mut LiveUi, events: Vec<IcedEvent>| {
        for event in events {
            let sent = ui.run(h.screen.view(), [event]);
            h.feed(sent);
        }
    };
    run(
        &mut h,
        &mut ui,
        vec![move_to(x, y), press(), move_to(x + 6.0, y)],
    );
    let nudged = start(&h);
    assert!((50..200).contains(&nudged), "6 px: {nudged} ms");
    plays_to(&mut h, 10_500);
    run(&mut h, &mut ui, vec![redraw()]);
    assert_eq!((start(&h), view(&h)), (nudged, 0), "held");
    run(&mut h, &mut ui, vec![release()]);
    assert_eq!(view(&h), 10_500 - 1_150, "the page it waited with");
    run(&mut h, &mut ui, vec![redraw()]);
    h.settle();
    assert_eq!(h.repo.stored().vocal_tracks[0].clips[0].start_ms, nudged);

    // Covered while the button is down (Cmd+comma opens Settings over the
    // page), the timeline is built anew when the page is back, and the
    // release never came to it: nothing is held any more.
    let held = |h: &Harness| h.vm().playback().view_held();
    run(&mut h, &mut ui, vec![press(), redraw()]);
    assert!(held(&h));
    plays_to(&mut h, 22_000);
    ui = LiveUi::new(h.size);
    ui.point_at(Point::new(x, y));
    run(&mut h, &mut ui, vec![redraw()]);
    assert!(!held(&h));
    assert_eq!(view(&h), 22_000 - 1_150, "it moves on");

    // A fader held in a track's header holds no part of the timeline.
    let name = header_label(&h, "Take 1");
    run(
        &mut h,
        &mut ui,
        vec![move_to(name.center_x(), name.center_y()), press()],
    );
    plays_to(&mut h, 33_000);
    assert_eq!(view(&h), 33_000 - 1_150);
    run(&mut h, &mut ui, vec![release()]);
}

/// The lists `name` is all in view in: the lanes over the dock, and the
/// mixer in it.
fn in_view(ui: &mut LiveUi, h: &Harness, name: &str) -> (bool, bool) {
    use iced_test::selector;
    let dock = h.find("Mixer").expect("the dock's tab").bounds().y;
    let inspector = h.find("Inspector").expect("the inspector").bounds();
    let named = ui.find_all(h.screen.view(), name.to_string());
    // Where each is, scrolled, unless its list cuts it.
    let whole = |t: &selector::Text| {
        let seen = t.visible_bounds()?;
        (seen.size() == t.bounds().size()).then_some(seen)
    };
    let at: Vec<iced::Rectangle> = named.iter().filter_map(whole).collect();
    (
        at.iter().any(|b| b.y < dock && b.x > inspector.x + 250.0),
        at.iter().any(|b| b.y > dock),
    )
}

/// `message` for the page of `ui`, and the scrolls it asks for.
fn send_in(ui: &mut LiveUi, h: &mut Harness, message: Message) {
    let mut step = h.screen.handle(message);
    let task = std::mem::replace(&mut step.update.task, Task::none());
    h.absorb(step);
    ui.perform(h.screen.view(), task);
}

/// Lands work in the page of `ui` until `done`, as [`Harness::pump_until`],
/// with the scrolls it asks for.
fn pump_in(ui: &mut LiveUi, h: &mut Harness, done: impl Fn(&Harness) -> bool) {
    while !done(h) {
        let landing = h.rx.recv_timeout(Duration::from_secs(20));
        let landing = landing.expect("work in flight");
        if landing.counted {
            h.in_flight -= 1;
        }
        send_in(ui, h, landing.message);
    }
}

/// A song of twenty takes over a backing, with the mixer open under them.
fn twenty_takes(setup: Setup) -> Harness {
    twenty_takes_over(Some(backing()), setup)
}

/// [`twenty_takes`] over `accompaniment`, or none.
fn twenty_takes_over(accompaniment: Option<AudioTrack>, setup: Setup) -> Harness {
    let takes = (1..=20).map(|n| take(&format!("t{n}"), &format!("Take {n}")));
    let mut p = practice(takes.collect());
    p.accompaniment = accompaniment.map(Arc::new);
    let mut h = Harness::open(Setup {
        practice: p,
        ..setup
    });
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
        DockTab::Mixer,
    )));
    h
}

/// The wheel over the lanes, up to their start.
fn scroll_back(ui: &mut LiveUi, h: &Harness) {
    let over = h.find("Vocal takes").expect("the header").bounds();
    let over = live_ui::move_to(over.center_x(), over.center_y());
    let _ = ui.run(h.screen.view(), vec![over, live_ui::scroll(0.0, 9_000.0)]);
}

// REC with no take picked makes one, which is below twenty others: it was
// recorded into with nothing on the page to show it.
#[test]
fn the_take_rec_makes_for_itself_scrolls_into_view() {
    let finalizer = Arc::new(RecordingFinalizer::for_testing());
    let mic = FakeMic::new(&finalizer, None);
    let mut h = twenty_takes(Setup {
        mic: Some(Arc::clone(&mic) as Arc<dyn MicRecorder>),
        finalizer: Some(finalizer),
        graph: true,
        ..Setup::default()
    });
    mic.wire_quit(h.vm().recording().quit_hook());
    let mut ui = LiveUi::new(h.size);
    assert_eq!(in_view(&mut ui, &h, "Take 1"), (true, true));
    let transport = Message::Transport;
    let rec = transport(detail_transport_bar::Message::StartRecording);
    send_in(&mut ui, &mut h, rec);
    pump_in(&mut ui, &mut h, |h| h.vm().is_recording());
    let target = h.vm().record_target_id().expect("a target");
    assert_eq!(h.track(&target).display_name, "Take 21");
    assert_eq!(in_view(&mut ui, &h, "Take 21"), (true, true));

    // Once: the lanes stay where the user scrolls them after it.
    scroll_back(&mut ui, &h);
    send_in(&mut ui, &mut h, Message::Frame);
    assert_eq!(in_view(&mut ui, &h, "Take 21"), (false, true));
    let stop = transport(detail_transport_bar::Message::StopRecording);
    send_in(&mut ui, &mut h, stop);
    pump_in(&mut ui, &mut h, |h| h.in_flight == 0);
    assert!(!h.track(&target).clips.is_empty(), "recorded");
    assert_eq!(in_view(&mut ui, &h, "Take 21"), (false, true));
}

// Nothing showed that a file dropped on the takes had become one, below the
// others.
#[test]
fn an_imported_take_scrolls_into_view() {
    let mut h = twenty_takes(Setup::default());
    let mut ui = LiveUi::new(h.size);
    let import = |files: &[&str]| Message::Drop {
        zone: DropZone::NewTake,
        paths: files.iter().map(PathBuf::from).collect(),
    };
    send_in(&mut ui, &mut h, import(&["/x/one.wav"]));
    pump_in(&mut ui, &mut h, |h| h.in_flight == 0);
    assert_eq!(in_view(&mut ui, &h, "one"), (true, true));

    // Of several, the first, which the rest come after.
    let names = ["two", "three", "four", "five", "six", "seven", "eight"];
    let files: Vec<String> = names.iter().map(|n| format!("/x/{n}.wav")).collect();
    let files: Vec<&str> = files.iter().map(String::as_str).collect();
    scroll_back(&mut ui, &h);
    send_in(&mut ui, &mut h, import(&files));
    pump_in(&mut ui, &mut h, |h| h.in_flight == 0);
    assert_eq!(h.practice().vocal_tracks.len(), 28);
    assert_eq!(in_view(&mut ui, &h, "two"), (true, true));
    assert_eq!(in_view(&mut ui, &h, "eight"), (false, false));

    // Not from under the lane in the user's hand.
    scroll_back(&mut ui, &h);
    send_in(&mut ui, &mut h, import(&["/x/nine.wav"]));
    let dragged = Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::LaneDragStart,
    };
    send_in(&mut ui, &mut h, dragged);
    pump_in(&mut ui, &mut h, |h| h.in_flight == 0);
    assert_eq!(h.practice().vocal_tracks.len(), 29);
    assert_eq!(in_view(&mut ui, &h, "Take 1"), (true, false));
}

// The takes of a drop scroll into view once for all of them, and a take the
// user added while they came in counted as one: it stayed below the others.
#[test]
fn a_take_added_while_files_are_imported_scrolls_into_view() {
    let names = ["one", "two", "three", "four", "five", "six", "seven"];
    let files = names.map(|n| PathBuf::from(format!("/x/{n}.wav")));
    let landed = |h: &Harness| h.practice().vocal_tracks.len() - 20;
    // Before the first of them is in, and after.
    for so_far in [0, 1] {
        let mut h = twenty_takes(Setup::default());
        let mut ui = LiveUi::new(h.size);
        let import = Message::Drop {
            zone: DropZone::NewTake,
            paths: files.to_vec(),
        };
        send_in(&mut ui, &mut h, import);
        pump_in(&mut ui, &mut h, |h| landed(h) == so_far);
        scroll_back(&mut ui, &h);
        send_in(&mut ui, &mut h, Message::NewTake);
        let added = h
            .vm()
            .selected_track_id()
            .expect("the new take")
            .to_string();
        let added = h.track(&added).display_name.clone();
        assert_eq!(in_view(&mut ui, &h, &added), (true, true), "{so_far}");

        // And the drop's first, if it came after.
        scroll_back(&mut ui, &h);
        pump_in(&mut ui, &mut h, |h| h.in_flight == 0);
        assert_eq!(landed(&h), 8, "{so_far}");
        let lane_in_view = |ui: &mut LiveUi, name| in_view(ui, &h, name).0;
        assert_eq!(lane_in_view(&mut ui, "one"), so_far == 0, "{so_far}");
        assert!(!lane_in_view(&mut ui, "seven"), "{so_far}");
    }
}

// A copy of the last take in view came in below what the lanes show, with
// "Take duplicated." to say so and nothing to see; a split's second half too,
// with nothing said.
#[test]
fn a_copy_and_the_second_half_of_a_take_scroll_into_view() {
    for (action, name) in [
        (TrackAction::Duplicate, "Take 20 copy"),
        (TrackAction::Split, "Take 20 (2)"),
    ] {
        let mut h = twenty_takes(Setup::default());
        let mut ui = LiveUi::new(h.size);
        h.at_ms(500);
        let of = |h: &mut Harness, id: &str| {
            h.send(Message::Row {
                track_id: id.into(),
                message: track_row::Message::ContextMenu,
            });
        };
        of(&mut h, "t20");
        send_in(&mut ui, &mut h, Message::TrackMenu(action.clone()));
        pump_in(&mut ui, &mut h, |h| h.in_flight == 0);
        assert_eq!(h.practice().vocal_tracks.len(), 21, "{name}");
        assert_eq!(in_view(&mut ui, &h, name), (true, true), "{name}");

        // In view already, the lanes stay as they are.
        scroll_back(&mut ui, &h);
        of(&mut h, "t1");
        send_in(&mut ui, &mut h, Message::TrackMenu(action));
        pump_in(&mut ui, &mut h, |h| h.in_flight == 0);
        assert_eq!(h.practice().vocal_tracks.len(), 22, "{name}");
        let name = name.replace("20", "1");
        assert!(in_view(&mut ui, &h, &name).0, "{name}");
        assert!(in_view(&mut ui, &h, "Take 1").0, "beside {name}");
    }
}

// The first file dropped on an empty backing lane is the backing, and the
// rest are takes: that they came of the same drop hid the first of them.
#[test]
fn the_first_take_of_files_dropped_on_an_empty_backing_lane_scrolls_into_view() {
    let mut h = twenty_takes_over(None, Setup::default());
    let mut ui = LiveUi::new(h.size);
    let names = ["band", "two", "three", "four", "five", "six", "seven"];
    let drop = Message::Drop {
        zone: DropZone::Backing,
        paths: names.map(|n| PathBuf::from(format!("/x/{n}.wav"))).to_vec(),
    };
    send_in(&mut ui, &mut h, drop);
    pump_in(&mut ui, &mut h, |h| h.in_flight == 0);
    assert!(h.practice().accompaniment.is_some());
    assert_eq!(h.practice().vocal_tracks.len(), 26);
    assert_eq!(in_view(&mut ui, &h, "two"), (true, true));
    assert_eq!(in_view(&mut ui, &h, "seven"), (false, false));
}

// "+ New bus" under twenty takes added its lane where the list had not
// scrolled to, and its strip where the mixer had not: nothing showed that
// there was one. So did "New take", and a bus's Duplicate.
#[test]
fn what_is_added_to_the_arrange_scrolls_into_view() {
    let takes = (1..=20).map(|n| take(&format!("t{n}"), &format!("Take {n}")));
    let mut h = Harness::open(Setup {
        practice: practice(takes.collect()),
        ..Setup::default()
    });
    let desk = |m| Message::Dock(bottom_dock::Message::Mixer(m));
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
        DockTab::Mixer,
    )));
    for (name, message) in [
        ("Bus 1", Message::NewBus),
        ("Take 21", Message::NewTake),
        ("Bus 2", desk(mixer_strip::Message::CreateBus)),
        ("Bus 1 copy", Message::BusMenu(BusAction::Duplicate)),
    ] {
        if matches!(message, Message::BusMenu(_)) {
            let first = h.practice().fx_buses[0].id.clone();
            h.send(Message::OpenBusMenu(first));
        }
        let mut step = h.screen.handle(message);
        let task = std::mem::replace(&mut step.update.task, Task::none());
        h.absorb(step);
        // Both lists at their start.
        let mut ui = LiveUi::new(h.size);
        assert_eq!(
            in_view(&mut ui, &h, name),
            (false, false),
            "{name}, as added"
        );
        ui.perform(h.screen.view(), task);
        assert_eq!(in_view(&mut ui, &h, name), (true, true), "{name}");
        h.settle();
    }
}
