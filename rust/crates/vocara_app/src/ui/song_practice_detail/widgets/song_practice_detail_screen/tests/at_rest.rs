//! The page at rest is not drawn (`ui::at_rest`): over the native engine, a
//! song with one of everything, every effect on, every lane and tab shown.

use iced::keyboard::{self, key::Named};
use vocara_model::models::lyric_line::LyricLine;
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::technique_marker::TechniqueMarker;

use super::*;
use crate::ui::at_rest::{heard, heard_of, Rest, Shown, Window};
use crate::ui::gpu::{Kept, On};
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
pub(super) fn one_of_everything() -> SongPractice {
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

pub(super) fn row(message: track_row::Message) -> Message {
    Message::Row {
        track_id: "t1".into(),
        message,
    }
}

/// Opens [`one_of_everything`] over the native engine, and takes it through
/// all the page can show, `look`ing at each.
fn through_everything(mut look: impl FnMut(&mut Window<Harness>, &str)) -> Window<Harness> {
    let mut window = Window::over(Harness::open(Setup {
        practice: one_of_everything(),
        graph: true,
        analyses: true,
        ..Setup::default()
    }));
    look(&mut window, "opened");
    // The inspector on the bus, then on the take: their compressors' meters,
    // their equalizers.
    window.shown.take_in(Message::SelectBus("b1".into()));
    assert!(window.shown.shows("Compressor"));
    look(&mut window, "a bus selected");
    window.shown.take_in(row(track_row::Message::Select));
    assert!(window.shown.shows("Compressor"));
    look(&mut window, "a take selected");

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
    look(&mut window, "its lanes");
    for tab in DockTab::ALL {
        window
            .shown
            .take_in(Message::Dock(bottom_dock::Message::ShowDockTab(tab)));
        look(&mut window, &format!("{tab:?}"));
    }
    window
}

/// A selected take with its compressor on had the page drawn nine times a
/// second for as long as it was open: the gain reduction's bar asked for ten
/// frames after any other, and the device watch drew one each second.
#[test]
fn the_page_rests_with_every_effect_lane_and_tab_shown() {
    let mut window = through_everything(|window, what| {
        assert!(
            window.shown.vm().recording().device_watch_active(),
            "the devices are watched all the while"
        );
        assert_eq!(window.settle(what), Rest::Still, "{what}");
    });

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

/// While a take is analysed its spinner has the window drawn sixty times a
/// second, and all it shows with it. Every canvas of it was cut into
/// triangles again, each note's label shaped twice more, and without a GPU
/// the whole window painted: a processor's work for as long as it took.
#[test]
fn a_frame_of_the_same_page_draws_nothing_again() {
    through_everything(|window, what| {
        window.settle(what);
        window.draws_nothing_again(what);
    });
}

/// A Mac's renderer keeps what it prepared of each picture: what came into
/// view as the dock was dragged down or the window made larger was missing
/// its labels.
#[test]
fn a_page_that_has_grown_shows_what_a_fresh_one_does_on_a_mac() {
    let Some(mut kept) = Kept::new(Size::new(1200.0, 900.0)) else {
        return;
    };
    through_everything(|window, what| {
        window.settle(what);
        for (window_height, dock) in [(400.0, 330.0), (560.0, 200.0), (900.0, 330.0)] {
            let resize = bottom_dock::Message::Resize(dock);
            window.shown.take_in(Message::Dock(resize));
            window.settle(what);
            let what = format!("{what}, the dock {dock} tall");
            let on = On(Size::new(1200.0, window_height), 1.0);
            kept.shows_what_a_fresh_window_does(&what, on, || window.shown.view());
        }
    });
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

/// The song's files can change while the user is in another app, or on a page
/// on top of this one (Repair, in Settings). Only then are they looked at: a
/// page nobody comes back to costs nothing (see the tests above).
#[test]
fn the_files_are_looked_at_as_the_window_or_the_page_is_come_back_to() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::JobKind;
    let mut h = Harness::open(Setup::default());
    let looks = |step: Step| {
        let work = step.work.iter();
        work.filter(|w| matches!(w, Effect::Run(job) if job.kind() == JobKind::Files))
            .count()
    };
    let told = |h: &Harness, event| {
        let soon = Duration::from_millis(100);
        heard_of(h.screen.subscription(true), event, soon)
    };
    assert!(told(&h, window::Event::Unfocused).is_empty());
    let mut told = told(&h, window::Event::Focused);
    assert!(matches!(told[..], [Message::WindowFocused]), "not {told:?}");
    let step = h.screen.handle(told.remove(0));
    assert_eq!(looks(step), 1);

    let mut h = Harness::open(Setup::default());
    let step = h.screen.on_returned();
    assert_eq!(looks(step), 1);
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
