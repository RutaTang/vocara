//! The page at rest is not drawn (`ui::at_rest`): over the native engine, a
//! song with one of everything, every effect on, every lane and tab shown.

use iced::keyboard::{self, key::Named};
use vocara_model::models::lyric_line::LyricLine;
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::technique_marker::TechniqueMarker;

use super::*;
use crate::ui::at_rest::{heard, Rest, Shown, Window};
use crate::ui::song_practice_detail::view_model::analysis_cache::AnalysisLane;

impl Shown for Harness {
    type Message = Message;

    fn view(&self) -> Element<'_, Message> {
        match self.screen.overlay() {
            Some(over) => iced::widget::stack![self.screen.view(), over].into(),
            None => self.screen.view(),
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        self.screen.subscription(true)
    }

    fn take_in(&mut self, message: Message) {
        self.send(message);
        self.settle();
    }
}

/// A chain with every effect on.
fn every_effect() -> TrackFx {
    TrackFx {
        eq_on: true,
        comp_on: true,
        de_esser_on: true,
        gate_on: true,
        delay_on: true,
        saturation_on: true,
        doubler_on: true,
        limiter_on: true,
        reverb_on: true,
        send_db: -12.0,
        ..TrackFx::flat()
    }
}

/// A song with one of everything: a take and a bus with every effect on,
/// the take with a note and a technique, a backing, the original, and
/// lyrics.
fn one_of_everything() -> SongPractice {
    let mut t1 = take("t1", "Take 1");
    t1.fx = Some(every_effect());
    t1.notes.push(PracticeNote {
        id: "n1".into(),
        position_ms: 100,
        end_ms: Some(400),
        content: "Lift".into(),
        created_at: at(),
        updated_at: at(),
    });
    t1.technique_markers.push(TechniqueMarker {
        id: "m1".into(),
        position_ms: 500,
        end_ms: None,
        technique_id: "twang".into(),
        technique_name: "Twang".into(),
        created_at: at(),
        updated_at: at(),
    });
    let original = AudioTrack::new("ref", AudioTrackKind::Reference, "Original", at()).with_audio(
        "/pool/ref.wav",
        0,
        60000,
        vec![0.5; 400],
    );
    SongPractice {
        accompaniment: Some(Arc::new(backing())),
        reference: Some(Arc::new(original)),
        fx_buses: vec![Arc::new(FxBus::new("b1", "Room", every_effect()))],
        lyrics: vec![
            LyricLine::new("First", Some(0)),
            LyricLine::new("Second", Some(500)),
        ],
        ..practice(vec![t1])
    }
}

fn row(message: track_row::Message) -> Message {
    Message::Row {
        track_id: "t1".into(),
        message,
    }
}

/// A selected take with its compressor on had the page drawn nine times a
/// second for as long as it was open: the gain reduction's bar asked for ten
/// frames after any other, and the device watch drew one each second.
#[test]
fn the_page_rests_with_every_effect_lane_and_tab_shown() {
    let mut window = Window::over(Harness::open(Setup {
        practice: one_of_everything(),
        graph: true,
        analyses: true,
        ..Setup::default()
    }));
    assert!(
        window.shown.vm().recording().device_watch_active(),
        "the devices are watched all the while"
    );
    assert_eq!(window.settle("opened"), Rest::Still);
    // The inspector on the bus, then on the take: their compressors' meters,
    // their equalizers.
    window.shown.take_in(Message::SelectBus("b1".into()));
    assert!(window.shown.shows("Compressor"));
    assert_eq!(window.settle("a bus selected"), Rest::Still);
    window.shown.take_in(row(track_row::Message::Select));
    assert!(window.shown.shows("Compressor"));
    assert_eq!(window.settle("a take selected"), Rest::Still);

    // Its analysis lanes, every one, and each tab of the dock.
    window.shown.take_in(row(track_row::Message::ToggleExpand));
    for lane in AnalysisLane::ALL {
        if !window.shown.vm().analysis().lanes_for("t1").contains(&lane) {
            window.shown.take_in(Message::Lanes {
                track_id: "t1".into(),
                message: analysis_lanes::Message::ToggleLane {
                    track_id: "t1".into(),
                    lane,
                },
            });
        }
    }
    assert_eq!(window.settle("its lanes"), Rest::Still);
    for tab in DockTab::ALL {
        window
            .shown
            .take_in(Message::Dock(bottom_dock::Message::ShowDockTab(tab)));
        assert_eq!(window.settle(&format!("{tab:?}")), Rest::Still, "{tab:?}");
    }

    // A field with the keyboard: its caret blinks, and nothing else moves.
    window.shown.take_in(row(track_row::Message::AddNote));
    assert_eq!(window.settle("a note's editor"), Rest::Still);
    let tab = keyboard::Key::Named(Named::Tab);
    window.hand(&[IcedEvent::Keyboard(keyboard::Event::KeyPressed {
        key: tab.clone(),
        modified_key: tab,
        physical_key: keyboard::key::Physical::Unidentified(
            keyboard::key::NativeCode::Unidentified,
        ),
        location: keyboard::Location::Standard,
        modifiers: keyboard::Modifiers::empty(),
        text: None,
        repeat: false,
    })]);
    assert_eq!(window.settle("its field focused"), Rest::Blinking);
}

/// What the watch finds at rest still reaches the page, once.
#[test]
fn a_device_lost_at_rest_has_the_page_tick_once() {
    let mut h = Harness::open(Setup {
        graph: true,
        ..Setup::default()
    });
    let a_minute = |h: &Harness| {
        heard(
            h.screen.subscription(true),
            Instant::now(),
            Duration::from_secs(60),
        )
    };
    assert!(a_minute(&h).is_empty());
    guard(&h.graph.s).events = GraphAudioPlaybackService::EVENT_OUTPUT_LOST;
    let told = heard(
        h.screen.subscription(true),
        Instant::now(),
        RecordingController::DEVICE_WATCH_PERIOD * 3 / 2,
    );
    assert!(
        matches!(told[..], [Message::DeviceWatchTick]),
        "one tick, not {told:?}"
    );
    h.send(Message::DeviceWatchTick);
    assert_eq!(guard(&h.graph.s).events, 0, "claimed");
    assert!(a_minute(&h).is_empty());
}

/// Nothing is reduced while nothing plays: with the page not drawn any more,
/// the reading it was paused on would have stayed.
#[test]
fn the_gain_reduction_reads_zero_unless_playing() {
    let mut h = Harness::open(Setup {
        practice: one_of_everything(),
        graph: true,
        ..Setup::default()
    });
    h.send(row(track_row::Message::Select));
    guard(&h.graph.s).reduction = 6.0;
    let play = || Message::Transport(detail_transport_bar::Message::TogglePlay);
    h.send(play());
    h.settle();
    h.send(Message::Done);
    assert!(h.vm().playback().is_playing());
    assert!(h.shows(&fx_panel::gr_badge(6.0)));
    h.send(play());
    h.settle();
    assert!(!h.vm().playback().is_playing());
    assert!(h.shows(&fx_panel::gr_badge(0.0)));
}
