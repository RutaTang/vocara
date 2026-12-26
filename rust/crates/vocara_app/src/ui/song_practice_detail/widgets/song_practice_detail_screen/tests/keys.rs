//! The page's keyboard shortcuts (`shortcuts`): Space plays and pauses as
//! the play button does, Delete and Backspace ask to delete the selected
//! clip as its menu does, Escape lets go of it; and none of them acts while
//! a field, a menu or an editor holds the keyboard. (The app's dialogs
//! take every key before the page sees one: `app`'s tests.)

use iced::keyboard::{self, key::Named};

use super::super::shortcuts::{shortcut, Shortcut};
use super::*;
use crate::ui::core::widgets::animated::testing::redraw;
use crate::ui::core::widgets::focus_ring::{self, testing as keys};
use crate::ui::core::widgets::focus_traversal::page_scope;
use crate::ui::core::widgets::focus_traversal::testing::{ring, stop_at, stops, toward};
use crate::ui::core::widgets::pan_zoom::testing::handled_at;
use crate::ui::song_practice_detail::view_model::playback_controller::{
    PlaybackController, PlaybackHost,
};
use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::RightTab;

fn key_with(named: Named, modifiers: keyboard::Modifiers) -> keyboard::Event {
    let key = keyboard::Key::Named(named);
    keyboard::Event::KeyPressed {
        key: key.clone(),
        modified_key: key,
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers,
        // What a field types for it, as the platform hands it.
        text: (named == Named::Space).then(|| " ".into()),
        repeat: false,
    }
}

/// `named` pressed on the page as it is now: what the page published.
fn press(h: &Harness, ui: &mut LiveUi, named: Named) -> Vec<Message> {
    let event = IcedEvent::Keyboard(key_with(named, keyboard::Modifiers::empty()));
    ui.run(h.screen.view(), [event])
}

/// `named` pressed, and what it published fed back to the page.
fn tap(h: &mut Harness, ui: &mut LiveUi, named: Named) -> Vec<Message> {
    let messages = press(h, ui, named);
    h.feed(messages.clone());
    messages
}

fn plays(messages: &[Message]) -> bool {
    messages.iter().any(|m| {
        matches!(
            m,
            Message::Transport(detail_transport_bar::Message::TogglePlay)
        )
    })
}

/// The page with Take 1's clip selected.
fn clip_selected() -> (Harness, String) {
    let mut h = Harness::open(Setup::default());
    let clip = h.track("t1").clips[0].id.clone();
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::SelectClip(clip.clone()),
    });
    assert_eq!(h.vm().selected_clip_id(), Some(clip.as_str()));
    (h, clip)
}

#[test]
fn a_plain_first_press_is_a_shortcut_and_a_modified_or_repeated_one_is_not() {
    let none = keyboard::Modifiers::empty();
    assert_eq!(
        shortcut(&key_with(Named::Space, none)),
        Some(Shortcut::PlayPause)
    );
    assert_eq!(
        shortcut(&key_with(Named::Backspace, none)),
        Some(Shortcut::DeleteClip)
    );
    assert_eq!(
        shortcut(&key_with(Named::Delete, none)),
        Some(Shortcut::DeleteClip)
    );
    assert_eq!(
        shortcut(&key_with(Named::Escape, none)),
        Some(Shortcut::Deselect)
    );
    for modifiers in [
        keyboard::Modifiers::LOGO,
        keyboard::Modifiers::CTRL,
        keyboard::Modifiers::ALT,
        keyboard::Modifiers::SHIFT,
    ] {
        assert_eq!(shortcut(&key_with(Named::Backspace, modifiers)), None);
    }
    let mut held = key_with(Named::Space, none);
    if let keyboard::Event::KeyPressed { repeat, .. } = &mut held {
        *repeat = true;
    }
    assert_eq!(shortcut(&held), None);
    assert_eq!(shortcut(&key_with(Named::Enter, none)), None);
}

// Space did nothing on the page: Play was the transport button alone.
#[test]
fn space_plays_and_pauses_as_the_play_button_does() {
    let mut h = Harness::open(Setup::default());
    let mut ui = LiveUi::new(h.size);
    assert!(plays(&tap(&mut h, &mut ui, Named::Space)));
    assert!(h.vm().playback().is_playing());
    assert!(h.shows("Pause"));
    assert!(plays(&tap(&mut h, &mut ui, Named::Space)));
    assert!(!h.vm().playback().is_playing());
    assert!(h.shows("Play"));
}

#[test]
fn space_does_nothing_while_the_play_button_is_dead() {
    // Nothing to play.
    let mut h = Harness::open(Setup {
        practice: practice(Vec::new()),
        ..Setup::default()
    });
    let mut ui = LiveUi::new(h.size);
    assert!(!plays(&tap(&mut h, &mut ui, Named::Space)));
    assert!(!h.vm().playback().is_playing());

    // REC's arm window: the backing it started jumped back to the take's
    // start the moment the mic armed.
    let ready = Gate::new();
    let (mut h, _mic) = take_flow(Some(&ready), ok_analyze());
    h.send(Message::Transport(
        detail_transport_bar::Message::StartRecording,
    ));
    h.pump_until(|h| h.repo.stored().vocal_tracks.len() == 2);
    assert!(h.vm().recording().is_starting_take());
    let mut ui = LiveUi::new(h.size);
    assert!(!plays(&press(&h, &mut ui, Named::Space)));
    ready.open();
    h.settle();
}

#[test]
fn delete_and_backspace_ask_to_delete_the_selected_clip_as_its_menu_does() {
    let (mut h, clip) = clip_selected();
    // The menu's question, to compare with.
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ClipContextMenu(clip.clone()),
    });
    h.click(DELETE_CLIP);
    let Dialog::Confirm(by_menu) = h.dialog().clone() else {
        panic!("a confirmation");
    };
    h.answer(DialogResult::Confirmed(false));

    let mut ui = LiveUi::new(h.size);
    for key in [Named::Delete, Named::Backspace] {
        let messages = tap(&mut h, &mut ui, key);
        assert!(
            messages
                .iter()
                .any(|m| matches!(m, Message::DeleteSelectedClip)),
            "{key:?}: {messages:?}"
        );
        let Dialog::Confirm(by_key) = h.dialog().clone() else {
            panic!("a confirmation");
        };
        assert_eq!(
            (&by_key.title, &by_key.body, &by_key.confirm_label),
            (&by_menu.title, &by_menu.body, &by_menu.confirm_label),
            "{key:?}"
        );
        h.answer(DialogResult::Confirmed(false));
    }
    assert!(h.track("t1").clip_by_id(&clip).is_some(), "asked, not done");

    // Confirmed, it goes.
    tap(&mut h, &mut ui, Named::Backspace);
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(h
        .vm()
        .track_by_id("t1")
        .is_none_or(|t| t.clip_by_id(&clip).is_none()));
}

// It is about the clip or the note that has the ring, as the cards' is about the
// card: it asked about the clip selected, on another take.
#[test]
fn delete_asks_about_what_has_the_ring() {
    let mut second = take("t2", "Take 2");
    second.notes = vec![PracticeNote {
        id: "n1".into(),
        position_ms: 5000,
        end_ms: None,
        content: "Breath".into(),
        created_at: at(),
        updated_at: at(),
    }];
    let mut h = Harness::open(Setup {
        practice: practice(vec![take("t1", "Take 1"), second]),
        ..Setup::default()
    });
    let clip = |h: &Harness, take: &str| h.track(take).clips[0].id.clone();
    let select = |h: &mut Harness| {
        let message = track_row::Message::SelectClip(clip(h, "t1"));
        h.send(Message::Row {
            track_id: "t1".into(),
            message,
        });
    };
    select(&mut h);
    let mut ui = LiveUi::new(h.size);
    let _ = key(&mut h, &mut ui, keys::key(Named::Tab));

    for delete in [Named::Delete, Named::Backspace] {
        focus_ring::give(format!("clip {}", clip(&h, "t2")));
        let _ = ui.run(page_scope(h.screen.view()), [redraw(Instant::now())]);
        let _ = key(&mut h, &mut ui, keys::key(delete));
        let Dialog::Confirm(asked) = h.dialog().clone() else {
            panic!("a confirmation");
        };
        let about = asked.body.expect("what goes");
        assert!(
            about.contains("Take 2") && !about.contains("Take 1"),
            "{about}"
        );
        let selected = clip(&h, "t2");
        assert_eq!(h.vm().selected_clip_id(), Some(selected.as_str()));
        h.answer(DialogResult::Confirmed(false));

        select(&mut h);
        focus_ring::give("note n1");
        let _ = ui.run(page_scope(h.screen.view()), [redraw(Instant::now())]);
        let _ = key(&mut h, &mut ui, keys::key(delete));
        let Dialog::Confirm(asked) = h.dialog().clone() else {
            panic!("a confirmation");
        };
        assert_eq!(asked.title, "Delete this note?");
        h.answer(DialogResult::Confirmed(false));
    }
}

#[test]
fn delete_with_no_clip_selected_does_nothing() {
    let mut h = Harness::open(Setup::default());
    let mut ui = LiveUi::new(h.size);
    assert!(h.vm().selected_clip_id().is_none());
    assert!(tap(&mut h, &mut ui, Named::Delete).is_empty());
    assert!(h.dialog.is_none());
}

#[test]
fn escape_lets_go_of_the_clip_and_keeps_its_take() {
    let (mut h, _) = clip_selected();
    let mut ui = LiveUi::new(h.size);
    tap(&mut h, &mut ui, Named::Escape);
    assert_eq!(h.vm().selected_clip_id(), None);
    assert_eq!(h.vm().selected_track_id(), Some("t1"));
}

#[test]
fn escape_with_a_menu_open_closes_the_menu_alone() {
    let (mut h, _) = clip_selected();
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ContextMenu,
    });
    assert!(h.screen.open_menu().is_some());
    let mut ui = LiveUi::new(h.size);
    // The menu holds the keyboard: Space and Delete do nothing either.
    assert!(!plays(&tap(&mut h, &mut ui, Named::Space)));
    assert!(h.dialog.is_none());
    tap(&mut h, &mut ui, Named::Escape);
    assert!(h.screen.open_menu().is_none());
    assert!(
        h.vm().selected_clip_id().is_some(),
        "the clip stays selected"
    );
}

#[test]
fn the_note_editor_holds_the_keyboard() {
    let (mut h, _) = clip_selected();
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::AddNote,
    });
    assert!(h.screen.note_editor().is_some());
    let mut ui = LiveUi::new(h.size);
    assert!(!plays(&tap(&mut h, &mut ui, Named::Space)));
    assert!(!h.vm().playback().is_playing());
    tap(&mut h, &mut ui, Named::Backspace);
    assert!(h.dialog.is_none(), "no delete asked");
}

/// A key on the page as the app lays it out (`focus_traversal::page_scope`):
/// what it published, fed back to the page. The next frame comes after it.
fn key(h: &mut Harness, ui: &mut LiveUi, event: IcedEvent) -> Vec<Message> {
    let frame = redraw(std::time::Instant::now());
    let messages = ui.run(page_scope(h.screen.view()), [event, frame]);
    h.feed(messages.clone());
    messages
}

/// Whether the keyboard's ring goes round `label`.
fn rings(h: &Harness, ui: &mut LiveUi, label: &'static str) -> bool {
    let ring = ring(|operation| ui.operate(page_scope(h.screen.view()), operation));
    let shown = ui.find(page_scope(h.screen.view()), label).expect(label);
    ring.is_some_and(|ring| ring.contains(shown.bounds().center()))
}

// A control that has the keyboard's ring has Space, and a second press of it
// too, though the first chose the tab it is; and a value typed over its
// number may have a space in it.
#[test]
fn space_is_the_rings_while_one_shows_and_a_fields_while_a_value_is_typed() {
    let mut h = Harness::open(Setup::default());
    let mut ui = LiveUi::new(h.size);
    for _ in 0..200 {
        if rings(&h, &mut ui, "Techniques") {
            break;
        }
        assert!(!plays(&key(&mut h, &mut ui, keys::key(Named::Tab))));
    }
    for _ in 0..2 {
        let pressed = key(&mut h, &mut ui, keys::key(Named::Space));
        assert!(!plays(&pressed), "{pressed:?}");
        assert_eq!(h.vm().right_tab(), RightTab::Techniques);
        assert!(rings(&h, &mut ui, "Techniques"));
    }
    let _ = key(&mut h, &mut ui, keys::key(Named::Escape));
    assert!(plays(&key(&mut h, &mut ui, keys::key(Named::Space))));
    assert!(plays(&key(&mut h, &mut ui, keys::key(Named::Space))));

    let number = ui
        .find(page_scope(h.screen.view()), "0.0 dB")
        .expect("the take's level in the inspector")
        .bounds();
    double_click(&mut h, &mut ui, number.center());
    let typed = types(&mut h, &mut ui, "-6 dB");
    assert!(!plays(&typed), "{typed:?}");
    let volume = h.track("t1").volume;
    assert!((volume - 0.5012).abs() < 1e-3, "{volume}");
}

fn double_click(h: &mut Harness, ui: &mut LiveUi, at: Point) {
    ui.point_at(at);
    let now = std::time::Instant::now();
    for (event, after) in [
        (live_ui::press(), 0),
        (live_ui::release(), 40),
        (live_ui::press(), 150),
        (live_ui::release(), 190),
    ] {
        let at = now + std::time::Duration::from_millis(after);
        handled_at(at, || key(h, ui, event));
    }
}

/// Types `text` and Return: what that published.
fn types(h: &mut Harness, ui: &mut LiveUi, text: &str) -> Vec<Message> {
    let mut published = Vec::new();
    for event in keys::typed(text) {
        published.extend(key(h, ui, event));
    }
    published.extend(key(h, ui, keys::key(Named::Enter)));
    published
}

/// The numbers of the buses and of Master in the timeline took no double
/// click, as the same ones do in the mixer; and Return on the fader beside
/// them did nothing.
#[test]
fn the_levels_in_the_timelines_headers_can_be_typed() {
    let mut h = with_buses(&["b1"]);
    let mut ui = LiveUi::new(h.size);
    let levels = |h: &Harness| {
        let practice = h.vm().practice().expect("loaded").clone();
        (practice.fx_buses[0].volume, practice.master_volume)
    };
    let close = |(bus, master): (f64, f64), to: (f64, f64)| {
        (bus - to.0).abs() < 1e-3 && (master - to.1).abs() < 1e-3
    };
    let number = |at: Point| at + iced::Vector::new(75.0, 0.0);
    let bus = fader_at(&h, "Bus b1", BUS_FADER);
    let master = fader_at(&h, "Master", BUS_FADER);
    double_click(&mut h, &mut ui, number(bus));
    types(&mut h, &mut ui, "-6");
    double_click(&mut h, &mut ui, number(master));
    types(&mut h, &mut ui, "-12");
    assert!(close(levels(&h), (0.5012, 0.2512)), "{:?}", levels(&h));

    for (on, text) in [(bus, "-12"), (master, "-6")] {
        focus_ring::forget();
        reaches(&mut h, &mut ui, on);
        key(&mut h, &mut ui, keys::key(Named::Enter));
        types(&mut h, &mut ui, text);
    }
    assert!(close(levels(&h), (0.2512, 0.5012)), "{:?}", levels(&h));
}

/// Tab and the arrow keys, until what is at `on` has the ring.
fn reaches(h: &mut Harness, ui: &mut LiveUi, on: Point) {
    loop {
        let all = stops(|operation| ui.operate(page_scope(h.screen.view()), operation));
        let target = stop_at(&all, on);
        if all[target].focused {
            return;
        }
        key(h, ui, keys::key(toward(&all, target)));
    }
}

/// A fader is moved with the arrow keys while the song plays, and Space, which
/// has nothing to press on it, still plays and pauses.
#[test]
fn space_plays_while_a_fader_has_the_ring() {
    let mut h = Harness::open(Setup::default());
    let mut ui = LiveUi::new(h.size);
    let fader = fader_at(&h, "Take 1", TAKE_FADER);
    reaches(&mut h, &mut ui, fader);
    let _ = key(&mut h, &mut ui, keys::key(Named::ArrowDown));
    let volume = h.track("t1").volume;
    assert!(volume < 1.0, "the take's fader has the ring");
    assert!(plays(&key(&mut h, &mut ui, keys::key(Named::Space))));
    assert_eq!(h.track("t1").volume, volume);
}

/// Escape takes the ring away first; the page's is the next.
#[test]
fn escape_is_the_rings_before_it_is_the_clips() {
    let (mut h, clip) = clip_selected();
    let mut ui = LiveUi::new(h.size);
    let _ = key(&mut h, &mut ui, keys::key(Named::Tab));
    let _ = key(&mut h, &mut ui, keys::key(Named::Escape));
    assert_eq!(h.vm().selected_clip_id(), Some(clip.as_str()));
    let _ = key(&mut h, &mut ui, keys::key(Named::Escape));
    assert_eq!(h.vm().selected_clip_id(), None);
}

// The bar under the timeline took the pointer alone.
#[test]
fn the_keys_scroll_the_timeline_on_its_bar() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::ZoomView {
        factor: 0.25,
        anchor: 0.0,
    });
    let mut ui = LiveUi::new(h.size);
    let view = |h: &Harness| {
        let at = |p: &PlaybackController, h: &dyn PlaybackHost| {
            (p.view_start_ms(h), p.view_span_ms(h), p.extent_ms(h))
        };
        h.screen.vm.with_playback(at)
    };
    let (start, span, extent) = view(&h);
    assert!(start == 0 && extent > 2 * span, "{start} {span} {extent}");
    for _ in 0..200 {
        let _ = key(&mut h, &mut ui, keys::key(Named::Tab));
        let ring = ring(|operation| ui.operate(page_scope(h.screen.view()), operation));
        if ring.is_some_and(|ring| ring.height < 20.0 && ring.width > 300.0) {
            break;
        }
    }
    for (named, to) in [
        (Named::ArrowRight, span / 10),
        (Named::PageUp, span / 10 + span),
        (Named::ArrowLeft, span),
        (Named::End, extent - span),
        (Named::Home, 0),
    ] {
        let _ = key(&mut h, &mut ui, keys::key(named));
        assert!((view(&h).0 - to).abs() <= 1, "{named:?}: {:?}", view(&h));
    }
}

// A focused field's keys are its own: Space types, and Escape, the
// editor's Cancel there, does not also let go of the clip.
#[test]
fn the_lyrics_editor_keeps_its_keys() {
    let (mut h, _) = clip_selected();
    h.click("Paste lyrics");
    // The editor opens once the clipboard answers (here: empty).
    h.send(Message::Lyrics(lyrics_panel::Message::PastedLyrics(None)));
    let mut ui = LiveUi::new(h.size);
    let field = ui
        .find(h.screen.view(), h.screen.lyrics.editor_id())
        .expect("the lyrics editor")
        .bounds();
    ui.point_at(field.center());
    let focused = ui.run(h.screen.view(), [live_ui::press(), live_ui::release()]);
    h.feed(focused);
    let typed = tap(&mut h, &mut ui, Named::Space);
    assert!(!plays(&typed), "{typed:?}");
    assert!(!h.vm().playback().is_playing());
    assert!(
        typed
            .iter()
            .any(|m| matches!(m, Message::Lyrics(lyrics_panel::Message::EditorAction(_)))),
        "typed into the editor: {typed:?}"
    );
    tap(&mut h, &mut ui, Named::Backspace);
    assert!(h.dialog.is_none(), "no delete asked");
    tap(&mut h, &mut ui, Named::Escape);
    assert!(
        h.vm().selected_clip_id().is_some(),
        "the clip stays selected"
    );
    assert_eq!(
        h.vm().lyrics_mode(),
        crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::LyricsMode::Read,
        "nothing typed to lose: the editor closed"
    );
}

// Escape did nothing in the lyrics editor but take the focus out of its
// field. As in the technique editor it is the editor's Cancel, asking
// first over changed text: in its field at once, and outside it once
// nothing else on the page takes it (a selected clip is let go of first).
// The discard prompt's own Escape keeps editing (the app's dialogs take
// every key: `app`'s tests).
#[test]
fn escape_is_the_lyrics_editors_cancel() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::LyricsMode;
    use crate::ui::technique_library::widgets::technique_detail_screen::DISCARD_TITLE;
    let (mut h, _) = clip_selected();
    h.click("Paste lyrics");
    h.send(Message::Lyrics(lyrics_panel::Message::PastedLyrics(Some(
        "First line".into(),
    ))));
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Edit);
    let asks = |h: &Harness| matches!(h.dialog(), Dialog::Confirm(d) if d.title == DISCARD_TITLE);

    // In the field: the first Escape asks.
    let mut ui = LiveUi::new(h.size);
    let field = ui
        .find(h.screen.view(), h.screen.lyrics.editor_id())
        .expect("the lyrics editor")
        .bounds();
    ui.point_at(field.center());
    let focused = ui.run(h.screen.view(), [live_ui::press(), live_ui::release()]);
    h.feed(focused);
    tap(&mut h, &mut ui, Named::Escape);
    assert!(asks(&h), "the pasted text is unsaved");
    h.answer(DialogResult::Confirmed(false));
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Edit, "kept editing");
    assert!(h.vm().selected_clip_id().is_some());

    // Outside it, the selected clip first, then the editor.
    let mut ui = LiveUi::new(h.size);
    tap(&mut h, &mut ui, Named::Escape);
    assert!(h.dialog.is_none());
    assert_eq!(h.vm().selected_clip_id(), None, "let go of the clip");
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Edit);
    tap(&mut h, &mut ui, Named::Escape);
    assert!(asks(&h));
    h.answer(DialogResult::Confirmed(true));
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Read, "discarded");
    assert!(!h.vm().has_lyrics(), "nothing saved");
    // The reader has no Cancel: Escape there does nothing.
    assert!(tap(&mut h, &mut ui, Named::Escape).is_empty());
}

// In Sync, Space stamped the lines whether the song played or not: stopped,
// line after line got 0:00. Stopped, it plays, as anywhere on the page (Sync
// has no transport of its own to click first); running, it marks the line the
// playhead reached.
#[test]
fn space_in_sync_plays_the_stopped_song_and_marks_the_lines_as_it_runs() {
    use vocara_model::models::lyric_line::LyricLine;
    let lines = || {
        vec![
            LyricLine::new("First line", None),
            LyricLine::new("Second line", None),
        ]
    };
    let to_sync = || {
        Message::Lyrics(lyrics_panel::Message::SetLyricsMode(
            lyrics_panel::LyricsMode::Sync,
        ))
    };
    let stamps = |messages: &[Message]| {
        let stamp =
            |m: &&Message| matches!(m, Message::Lyrics(lyrics_panel::Message::StampNextLyric));
        messages.iter().filter(stamp).count()
    };
    let times = |h: &Harness| -> Vec<Option<i64>> {
        h.practice().lyrics.iter().map(|l| l.time_ms).collect()
    };
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = lines();
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.send(to_sync());
    let mut ui = LiveUi::new(h.size);

    let stopped = tap(&mut h, &mut ui, Named::Space);
    assert!(plays(&stopped) && stamps(&stopped) == 0, "{stopped:?}");
    assert!(h.vm().playback().is_playing());
    assert_eq!(times(&h), [None, None], "nothing stamped at 0:00");

    let playing = tap(&mut h, &mut ui, Named::Space);
    assert!(!plays(&playing) && stamps(&playing) == 1, "{playing:?}");
    assert!(h.vm().playback().is_playing(), "and it plays on");
    assert!(matches!(times(&h)[..], [Some(_), None]), "{:?}", times(&h));

    // Paused again, Space plays again.
    h.send(Message::Transport(
        detail_transport_bar::Message::TogglePlay,
    ));
    let paused = tap(&mut h, &mut ui, Named::Space);
    assert!(plays(&paused) && stamps(&paused) == 0, "{paused:?}");

    // A take recording runs the playhead too, with no backing playing.
    let (mut setup, mic) = take_flow_setup(None, ok_analyze());
    setup.practice.accompaniment = None;
    setup.practice.lyrics = lines();
    let mut h = Harness::open(setup);
    mic.wire_quit(h.vm().recording().quit_hook());
    h.send(to_sync());
    h.send(Message::Transport(
        detail_transport_bar::Message::StartRecording,
    ));
    h.pump_until(|h| h.vm().is_recording());
    let mut ui = LiveUi::new(h.size);
    assert_eq!(stamps(&press(&h, &mut ui, Named::Space)), 1);
    h.send(Message::Transport(
        detail_transport_bar::Message::StopRecording,
    ));
    h.settle();
}

// A line clicked while the song stood at its start got no time and no answer.
#[test]
fn a_click_on_a_line_in_sync_says_why_it_times_nothing() {
    use vocara_model::models::lyric_line::LyricLine;
    for (takes, why) in [
        (vec![take("t1", "Take 1")], lyrics_panel::SYNC_PLAY_FIRST),
        (Vec::new(), lyrics_panel::SYNC_NOTHING_TO_PLAY_HINT),
    ] {
        let mut p = practice(takes);
        p.lyrics = vec![
            LyricLine::new("First line", None),
            LyricLine::new("Second line", None),
        ];
        let mut h = Harness::open(Setup {
            practice: p,
            ..Setup::default()
        });
        h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsMode(
            lyrics_panel::LyricsMode::Sync,
        )));
        h.click("First line");
        assert_eq!(h.screen.snack(), Some(why));
        let said = h.screen.snack_seq();
        h.click("Second line");
        assert_eq!(h.screen.snack_seq(), said, "once");
        assert!(h.practice().lyrics.iter().all(|l| !l.is_synced()));
    }
}

// With every line stamped, Space was still Sync's, and did nothing: the song
// could not be paused with it. It is the page's again, and the Tap button is
// dead; a line cleared takes both back.
#[test]
fn space_in_sync_with_every_line_stamped_plays_and_pauses() {
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![
        LyricLine::new("First line", None),
        // A blank line at the end is none to stamp.
        LyricLine::new("", None),
    ];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsMode(
        lyrics_panel::LyricsMode::Sync,
    )));
    let mut ui = LiveUi::new(h.size);
    let stamp = |m: &Message| matches!(m, Message::Lyrics(lyrics_panel::Message::StampNextLyric));
    assert!(plays(&tap(&mut h, &mut ui, Named::Space)));
    assert!(tap(&mut h, &mut ui, Named::Space).iter().any(stamp));
    let times = |h: &Harness| h.practice().lyrics[0].time_ms;
    let stamped = times(&h);
    assert!(stamped.is_some());

    for playing in [false, true] {
        let sent = tap(&mut h, &mut ui, Named::Space);
        assert!(plays(&sent) && !sent.iter().any(stamp), "{sent:?}");
        assert_eq!(h.vm().playback().is_playing(), playing);
    }
    assert_eq!(times(&h), stamped, "and its time stays");
    let taps = |h: &Harness| {
        let mut ui = h.ui();
        ui.click("Tap").expect("the Tap button");
        ui.into_messages().filter(stamp).count()
    };
    assert_eq!(taps(&h), 0, "nothing for Tap to do");
    h.send(Message::Lyrics(lyrics_panel::Message::ClearLyricTimes));
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert_eq!(taps(&h), 1);
}

// The Space for the last line came a moment after its last note, when playback
// had just ended: it played the song over, and the next one stamped the line
// at its start.
#[test]
fn space_just_after_the_song_ends_marks_the_last_line_there_and_plays_nothing_over() {
    use std::time::Instant;
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![
        LyricLine::new("First line", None),
        LyricLine::new("Last line", None),
    ];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsMode(
        lyrics_panel::LyricsMode::Sync,
    )));
    let mut ui = LiveUi::new(h.size);
    let end = u64::try_from(h.practice().played_end_ms(false)).unwrap();
    let times = |h: &Harness| -> Vec<Option<i64>> {
        h.practice().lyrics.iter().map(|l| l.time_ms).collect()
    };
    let ended_until = |h: &mut Harness, until: Instant| {
        let _ = h.screen.vm.playback_do(|p, _| p.set_ended_until(until));
    };
    tap(&mut h, &mut ui, Named::Space);
    plays_to(&mut h, 600);
    tap(&mut h, &mut ui, Named::Space);
    plays_to(&mut h, end + 100);
    plays_to(&mut h, end + 300);
    plays_to(&mut h, end);
    assert!(!h.vm().playback().is_playing());
    ended_until(&mut h, Instant::now() + Duration::from_secs(3600));

    tap(&mut h, &mut ui, Named::Space);
    let marked = vec![Some(600), Some(i64::try_from(end).unwrap())];
    assert_eq!(times(&h), marked, "marked at the end");
    assert!(!h.vm().playback().is_playing());
    // No line left: the key is a pause that came late, as the Play button's
    // press is.
    assert!(plays(&tap(&mut h, &mut ui, Named::Space)));
    h.click("Play");
    assert!(!h.vm().playback().is_playing());
    assert_eq!(h.vm().playback().position(), Duration::from_millis(end));

    // A moment later both are Play again, with a line left too; and at once
    // with the playhead moved.
    h.send(Message::Lyrics(lyrics_panel::Message::ClearLyricTimes));
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    let late = |h: &mut Harness| ended_until(h, Instant::now());
    let moved = |h: &mut Harness| {
        h.send(Message::Transport(detail_transport_bar::Message::GoToStart));
    };
    for then in [&late as &dyn Fn(&mut Harness), &moved] {
        then(&mut h);
        assert!(plays(&tap(&mut h, &mut ui, Named::Space)));
        assert!(h.vm().playback().is_playing());
        assert_eq!(times(&h), [None, None]);
        plays_to(&mut h, end + 100);
        plays_to(&mut h, end + 300);
        plays_to(&mut h, end);
        ended_until(&mut h, Instant::now() + Duration::from_secs(3600));
    }
}

// In a song with no audio Sync said to press Space to play, and Space did
// nothing. It says what to do first instead.
#[test]
fn sync_asks_for_no_space_where_nothing_can_play() {
    use vocara_model::models::lyric_line::LyricLine;
    let hints = |takes: Vec<AudioTrack>| {
        let mut p = practice(takes);
        p.accompaniment = None;
        p.lyrics = vec![LyricLine::new("First line", None)];
        let mut h = Harness::open(Setup {
            practice: p,
            ..Setup::default()
        });
        h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsMode(
            lyrics_panel::LyricsMode::Sync,
        )));
        let mut ui = LiveUi::new(h.size);
        let plays = plays(&press(&h, &mut ui, Named::Space));
        (
            plays,
            h.shows(lyrics_panel::SYNC_HINT),
            h.shows(lyrics_panel::SYNC_NOTHING_TO_PLAY_HINT),
        )
    };
    assert_eq!(hints(vec![]), (false, false, true));
    assert_eq!(hints(vec![take("t1", "Take 1")]), (true, true, false));
}

// It said so, and its Tap stamped the lines all the same, 0:00 over the time
// each came with in the file they were imported from. So did a click on a
// line, and in a song not playing yet Tap did it line after line.
#[test]
fn neither_tap_nor_a_click_takes_a_lines_time_while_no_song_runs() {
    use vocara_model::models::lyric_line::LyricLine;
    let to_sync = || {
        Message::Lyrics(lyrics_panel::Message::SetLyricsMode(
            lyrics_panel::LyricsMode::Sync,
        ))
    };
    let lines = vec![
        LyricLine::new("First line", Some(4000)),
        LyricLine::new("Second line", None),
        LyricLine::new("Third line", Some(9000)),
    ];
    for takes in [vec![], vec![take("t1", "Take 1")]] {
        let plays = !takes.is_empty();
        let mut p = practice(takes);
        p.accompaniment = None;
        p.lyrics = lines.clone();
        let mut h = Harness::open(Setup {
            practice: p,
            ..Setup::default()
        });
        h.send(to_sync());
        for label in ["Tap", "First line", "Second line", "Tap"] {
            h.click(label);
        }
        h.settle();
        assert_eq!(h.practice().lyrics, lines, "plays: {plays}");
        assert_eq!(h.repo.stored().lyrics, lines, "plays: {plays}");
    }
}

// Sync opened on lines all timed (an import's) stood on the first one, and a
// Space meant to pause the song took its time. It says how to re-time a line
// instead, and leaves Space to the song.
#[test]
fn sync_opened_on_lines_all_timed_leaves_them_so_and_says_how_to_re_time_one() {
    use vocara_model::models::lyric_line::LyricLine;
    let lines = vec![
        LyricLine::new("First line", Some(100)),
        LyricLine::new("Second line", Some(200)),
    ];
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = lines.clone();
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsMode(
        lyrics_panel::LyricsMode::Sync,
    )));
    assert!(h.shows(lyrics_panel::SYNC_ALL_TIMED_HINT));
    assert!(!h.shows(lyrics_panel::SYNC_HINT));
    let mut ui = LiveUi::new(h.size);
    for playing in [true, false, true] {
        assert!(plays(&tap(&mut h, &mut ui, Named::Space)));
        assert_eq!(h.vm().playback().is_playing(), playing);
    }
    h.click("Tap");
    assert_eq!(h.practice().lyrics, lines);
    // A click on the line re-times it, and it alone.
    plays_to(&mut h, 300);
    h.click("Second line");
    assert!(plays(&tap(&mut h, &mut ui, Named::Space)));
    let times: Vec<_> = h.practice().lyrics.iter().map(|l| l.time_ms).collect();
    assert_eq!(times, [Some(100), Some(300)]);
}

// Escape left the lyrics editor but not Sync: there was no key out of it
// but a click on Done or on Sync again. It is Sync's Done, a clip selected
// or not: a take clicked to go back in it is selected, and Escape then only
// let go of its clip, so that leaving took two presses. It lets go of the
// clip as it leaves; Space there still stamps the next line.
#[test]
fn escape_leaves_sync() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::LyricsMode;
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![
        LyricLine::new("First line", None),
        LyricLine::new("Second line", None),
    ];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let clip = h.track("t1").clips[0].id.clone();
    let mut ui = LiveUi::new(h.size);
    for selected in [false, true] {
        h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsMode(
            lyrics_panel::LyricsMode::Sync,
        )));
        assert_eq!(h.vm().lyrics_mode(), LyricsMode::Sync);
        if selected {
            h.send(Message::Row {
                track_id: "t1".into(),
                message: track_row::Message::SelectClip(clip.clone()),
            });
        }
        assert_eq!(h.vm().selected_clip_id().is_some(), selected);
        tap(&mut h, &mut ui, Named::Escape);
        assert!(h.dialog.is_none());
        assert_eq!(
            h.vm().lyrics_mode(),
            LyricsMode::Read,
            "out of Sync, a clip selected: {selected}"
        );
        assert_eq!(h.vm().selected_clip_id(), None, "let go of the clip");
        // The reader has nothing to leave.
        assert!(tap(&mut h, &mut ui, Named::Escape).is_empty());
    }

    // Sync behind the panel's other tab is not what Escape leaves: it lets
    // go of the clip alone.
    h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsMode(
        lyrics_panel::LyricsMode::Sync,
    )));
    h.send(Message::Lyrics(lyrics_panel::Message::SetRightTab(
        lyrics_panel::RightTab::Notes,
    )));
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::SelectClip(clip),
    });
    tap(&mut h, &mut ui, Named::Escape);
    assert_eq!(h.vm().selected_clip_id(), None);
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Sync, "kept");
}

// Sync's hint says to press Space to play, then Space on each line; opened with
// a key, Sync's button had the ring still, and that Space left Sync.
#[test]
fn sync_opened_with_a_key_has_space_to_play_and_to_mark_the_lines() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::LyricsMode;
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![
        LyricLine::new("First line", None),
        LyricLine::new("Second line", None),
    ];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let mut ui = LiveUi::new(h.size);
    for _ in 0..200 {
        if rings(&h, &mut ui, lyrics_panel::SYNC_TIP) {
            break;
        }
        let _ = key(&mut h, &mut ui, keys::key(Named::Tab));
    }
    assert!(rings(&h, &mut ui, lyrics_panel::SYNC_TIP));
    let _ = key(&mut h, &mut ui, keys::key(Named::Space));
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Sync);

    let sent = key(&mut h, &mut ui, keys::key(Named::Space));
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Sync, "{sent:?}");
    assert!(plays(&sent), "{sent:?}");
    let stamps = |sent: &[Message]| {
        let stamp =
            |m: &&Message| matches!(m, Message::Lyrics(lyrics_panel::Message::StampNextLyric));
        sent.iter().filter(stamp).count()
    };
    let sent = key(&mut h, &mut ui, keys::key(Named::Space));
    assert_eq!(stamps(&sent), 1, "{sent:?}");
    // On Tap it marks the last line, and is the song's from then on, though
    // Tap has greyed under it.
    for _ in 0..200 {
        if rings(&h, &mut ui, "Tap") {
            break;
        }
        let _ = key(&mut h, &mut ui, keys::key(Named::Tab));
    }
    let sent = key(&mut h, &mut ui, keys::key(Named::Space));
    assert_eq!((stamps(&sent), plays(&sent)), (1, false), "{sent:?}");
    let sent = key(&mut h, &mut ui, keys::key(Named::Space));
    assert_eq!((stamps(&sent), plays(&sent)), (0, true), "{sent:?}");
}

// The zoom button greyed at its limit under the key that pressed it, and the
// next press of that key played the song.
#[test]
fn space_on_a_zoom_button_does_not_play_once_it_is_at_its_limit() {
    for label in ["Zoom in", "Zoom out"] {
        let mut h = Harness::open(Setup::default());
        h.send(Message::Transport(
            detail_transport_bar::Message::SetTimelineZoomLive(0.5),
        ));
        let mut ui = LiveUi::new(h.size);
        for _ in 0..200 {
            if rings(&h, &mut ui, label) {
                break;
            }
            let _ = key(&mut h, &mut ui, keys::key(Named::Tab));
        }
        assert!(rings(&h, &mut ui, label), "{label}");
        for n in 0..60 {
            let sent = key(&mut h, &mut ui, keys::key(Named::Space));
            assert!(!plays(&sent), "{label}, press {n}: {sent:?}");
        }
    }
}
