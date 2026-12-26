//! The transport bar's tests: `detail_transport_bar_test.dart` (the gating
//! of go to start / play / stop / loop / follow / Record, the play icon,
//! the zoom icons, the counts, a long title, the busy spinner), the time
//! display's format and fixed width, the zoom slider, and the bar's layout
//! through its pure functions.
//!
//! What is worth pinning is the GATING, because every gate here protects a
//! state the engine cannot recover from on its own: play and stop are dead
//! with nothing loaded, play is dead WHILE RECORDING (starting playback into
//! a live take is how you get the backing bleeding into the capture), and
//! the loop toggle is dead until a loop region exists. A gate that silently
//! opens is not visible anywhere below this widget.
//!
//! The icon-only controls are found and clicked by their tooltips, which
//! are their labels (`controls::labelled`).

use std::sync::Arc;

use iced::{mouse, Event, Settings};
use iced_test::Simulator;
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::util::dart_date_time::DateTime;

use super::*;
use crate::ui::core::widgets::controls::{thin_slider_value, GROUP_BUTTON_WIDTH};
use crate::ui::core::widgets::studio_text::{testing, Spec};

/// A real window, not a small default: the transport is centred and the
/// title and zoom control get the room either side of it.
const WINDOW: Size = Size {
    width: 1440.0,
    height: 900.0,
};

fn take(id: &str) -> Arc<AudioTrack> {
    Arc::new(
        AudioTrack::new(id, AudioTrackKind::Vocal, id, DateTime::utc_ymd(2026, 1, 1)).with_audio(
            format!("/{id}.wav"),
            0,
            4000,
            Vec::new(),
        ),
    )
}

fn practice(takes: &[&str], title: &str) -> SongPractice {
    let mut p = SongPractice::new(
        "p1",
        title,
        DateTime::utc_ymd(2026, 1, 1),
        DateTime::utc_ymd(2026, 1, 1),
    );
    p.vocal_tracks = takes.iter().map(|id| take(id)).collect();
    p.timeline_duration_ms = 30_000;
    p
}

fn bar(practice: &SongPractice) -> TransportBar<'_> {
    TransportBar {
        practice,
        visible_note_count: 0,
        original: false,
        is_playing: false,
        is_recording: false,
        is_starting_take: false,
        loop_enabled: false,
        has_loop: true,
        follow_cursor: true,
        timeline_zoom: 0.5,
        position: Duration::ZERO,
        input_monitor_enabled: false,
        busy: false,
    }
}

fn pump(bar: TransportBar<'_>) -> Simulator<'_, Message> {
    Simulator::with_size(Settings::default(), WINDOW, detail_transport_bar(bar))
}

/// What a click on the control labelled `label` reports.
fn tap(bar: TransportBar<'_>, label: &str) -> Vec<Message> {
    let mut ui = pump(bar);
    ui.click(label).expect("the control is on the bar");
    ui.into_messages().collect()
}

fn bounds_of(ui: &mut Simulator<'_, Message>, label: &str) -> Rectangle {
    ui.find(label).expect("on the bar").bounds()
}

// ------------------------------------------------ detail_transport_bar_test

#[test]
fn an_empty_practice_has_play_stop_and_go_to_start_dead() {
    let p = practice(&[], "Hai Kuo");
    assert!(tap(bar(&p), "Play").is_empty());
    assert!(tap(bar(&p), "Stop").is_empty());
    assert!(tap(bar(&p), "Go to start").is_empty());
    // Follow-playhead is a view preference, not a transport action.
    assert_eq!(
        tap(bar(&p), "Follow playhead"),
        vec![Message::ToggleFollowCursor]
    );
}

#[test]
fn a_practice_with_a_take_can_play_stop_and_go_to_start() {
    let p = practice(&["t1"], "Hai Kuo");
    assert_eq!(tap(bar(&p), "Play"), vec![Message::TogglePlay]);
    assert_eq!(tap(bar(&p), "Stop"), vec![Message::Stop]);
    assert_eq!(tap(bar(&p), "Go to start"), vec![Message::GoToStart]);
}

#[test]
fn play_and_go_to_start_are_dead_while_recording_even_with_takes_loaded() {
    let p = practice(&["t1"], "Hai Kuo");
    let recording = TransportBar {
        is_recording: true,
        ..bar(&p)
    };
    // Starting playback into a live take bleeds the backing into it;
    // jumping the backing misaligns the rest of the take.
    assert!(tap(recording, "Play").is_empty());
    assert!(tap(recording, "Go to start").is_empty());
}

#[test]
fn play_is_dead_while_record_is_still_arming() {
    // isRecording flips only once the mic delivers: Play in that window
    // started the backing, which the take then jumped back to its start.
    let p = practice(&["t1"], "Hai Kuo");
    let arming = TransportBar {
        is_starting_take: true,
        ..bar(&p)
    };
    assert!(tap(arming, "Play").is_empty());
}

#[test]
fn stop_while_recording_ends_the_take_not_the_transport() {
    // The transport stop paused and rewound the backing under a mic that
    // kept recording, misaligning everything sung after it.
    let p = practice(&["t1"], "Hai Kuo");
    let recording = TransportBar {
        is_recording: true,
        ..bar(&p)
    };
    assert_eq!(tap(recording, "Stop"), vec![Message::StopRecording]);
}

#[test]
fn the_loop_toggle_is_dead_until_a_loop_region_exists() {
    let p = practice(&["t1"], "Hai Kuo");
    let no_region = TransportBar {
        has_loop: false,
        ..bar(&p)
    };
    assert!(tap(no_region, "Loop").is_empty());
    assert_eq!(tap(bar(&p), "Loop"), vec![Message::ToggleLoop]);
}

#[test]
fn input_monitoring_toggles() {
    let p = practice(&[], "Hai Kuo");
    assert_eq!(
        tap(bar(&p), "Input monitoring"),
        vec![Message::ToggleInputMonitor]
    );
}

#[test]
fn the_play_icon_follows_the_transport_state() {
    let p = practice(&["t1"], "Hai Kuo");
    let mut ui = pump(bar(&p));
    assert!(ui.find("Play").is_ok());
    assert!(ui.find("Pause").is_err());

    let playing = TransportBar {
        is_playing: true,
        ..bar(&p)
    };
    let mut ui = pump(playing);
    assert!(ui.find("Pause").is_ok());
    assert!(ui.find("Play").is_err());
}

#[test]
fn record_starts_a_take_and_stops_the_one_in_flight() {
    let p = practice(&["t1"], "Hai Kuo");
    assert_eq!(tap(bar(&p), RECORD_LABEL), vec![Message::StartRecording]);
    let live = TransportBar {
        is_recording: true,
        ..bar(&p)
    };
    // A live take never restarts.
    assert_eq!(tap(live, RECORD_LABEL), vec![Message::StopRecording]);
}

#[test]
fn stop_and_record_while_the_take_is_still_arming_cancel_it() {
    // isRecording flips only once the mic delivers (permission, take setup
    // and the ready handshake come first), so a Stop there only stopped the
    // transport and the take rolled moments later.
    let p = practice(&["t1"], "Hai Kuo");
    let arming = TransportBar {
        is_starting_take: true,
        ..bar(&p)
    };
    assert_eq!(tap(arming, "Stop"), vec![Message::StopRecording]);
    assert_eq!(tap(arming, RECORD_LABEL), vec![Message::StopRecording]);
}

/// What a click on the control labelled `label` on `before` reports, then
/// what one 100 ms after it reports on `after`, what the first made of the
/// bar, drawn between as the app draws it.
fn double_click<'a>(
    before: impl Fn() -> TransportBar<'a>,
    after: impl Fn() -> TransportBar<'a>,
    label: &str,
) -> [Vec<Message>; 2] {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::confirm_dialog::settle;
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::time::Instant;
    let click = [
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    let before = || track(detail_transport_bar(before()));
    let after = || track(detail_transport_bar(after()));
    let mut ui = Simulator::with_size(Settings::default(), WINDOW, before());
    let at = bounds_of(&mut ui, label).center();
    drop(ui);
    last_press::forget();
    let mut window = Frames::new(Size::new(WINDOW.width, BAR_HEIGHT));
    window.point_at(at);
    let first = Instant::now() + settle() * 2;
    let _ = window.drawn(before, first - settle(), first - MS);
    let (_, one) = handled_at(first, || window.frame_messages(before(), &click, first));
    let second = first + 100 * MS;
    let _ = window.drawn(after, first + 16 * MS, second - MS);
    let (_, two) = handled_at(second, || window.frame_messages(after(), &click, second));
    [one, two]
}

/// Double clicked, Stop recording ended the take and, where it had landed
/// by the second click, started another. A Record clicked by mistake is
/// still stopped by the click after it.
#[test]
fn a_double_click_on_stop_recording_starts_no_new_take() {
    let p = practice(&["t1"], "Hai Kuo");
    let idle = || bar(&p);
    let recording = || TransportBar {
        is_recording: true,
        ..bar(&p)
    };
    assert_eq!(
        double_click(recording, idle, RECORD_LABEL),
        [vec![Message::StopRecording], vec![]]
    );
    let arming = || TransportBar {
        is_starting_take: true,
        ..bar(&p)
    };
    assert_eq!(
        double_click(idle, arming, RECORD_LABEL),
        [vec![Message::StartRecording], vec![Message::StopRecording]]
    );
}

/// Pause and Play answer every click: the second of a double click on Pause
/// plays on from there, which costs nothing, unlike a take that starts.
#[test]
fn a_double_click_on_pause_plays_on() {
    let p = practice(&["t1"], "Hai Kuo");
    let playing = || TransportBar {
        is_playing: true,
        ..bar(&p)
    };
    assert_eq!(
        double_click(playing, || bar(&p), "Pause"),
        [vec![Message::TogglePlay], vec![Message::TogglePlay]]
    );
}

/// So does Loop: the second of two quick clicks turns it back. (Reported as
/// lost on a busy machine, where it only showed late.)
#[test]
fn a_double_click_on_loop_turns_it_there_and_back() {
    let p = practice(&["t1"], "Hai Kuo");
    let looping = || TransportBar {
        loop_enabled: true,
        ..bar(&p)
    };
    assert_eq!(
        double_click(|| bar(&p), looping, "Loop"),
        [vec![Message::ToggleLoop], vec![Message::ToggleLoop]]
    );
}

#[test]
fn the_zoom_icons_step_the_timeline_out_and_in() {
    let p = practice(&["t1"], "Hai Kuo");
    assert_eq!(tap(bar(&p), "Zoom out"), vec![Message::ZoomTimeline(1.25)]);
    assert_eq!(tap(bar(&p), "Zoom in"), vec![Message::ZoomTimeline(0.8)]);
}

// At the widest zoom, − looked and hovered as + did and did nothing; at the
// closest, + did. Each is dead at its limit.
#[test]
fn the_zoom_icons_are_dead_at_their_limits() {
    let p = practice(&["t1"], "Hai Kuo");
    let at = |zoom: f64| TransportBar {
        timeline_zoom: zoom,
        ..bar(&p)
    };
    assert!(tap(at(0.0), "Zoom out").is_empty(), "the whole timeline");
    assert_eq!(tap(at(0.0), "Zoom in"), vec![Message::ZoomTimeline(0.8)]);
    assert!(tap(at(1.0), "Zoom in").is_empty(), "a 1 s window");
    assert_eq!(tap(at(1.0), "Zoom out"), vec![Message::ZoomTimeline(1.25)]);
    let c = controls(&at(0.0));
    assert_eq!((c.zoom_out, c.zoom_in.is_some()), (None, true));
}

#[test]
fn back_goes_back() {
    let p = practice(&["t1"], "Hai Kuo");
    assert_eq!(tap(bar(&p), "Back"), vec![Message::Back]);
}

// The app panicked as the pointer went from Stop's tooltip onto Loop, and
// from Play to Loop, Stop to Follow playhead and Back to Go to start: the
// next tip was drawn with the layout of the one fading out.
#[test]
fn the_pointer_goes_from_one_control_s_tooltip_to_the_next() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use iced::time::Instant;

    let p = practice(&["t1"], "Hai Kuo");
    let moves = [
        ("Stop", "Loop"),
        ("Play", "Loop"),
        ("Stop", "Follow playhead"),
        ("Back", "Go to start"),
    ];
    for (from, to) in moves {
        let mut ui = pump(bar(&p));
        let (from_at, to_at) = (
            bounds_of(&mut ui, from).center(),
            bounds_of(&mut ui, to).center(),
        );
        let mut window = Frames::new(Size::new(WINDOW.width, 120.0));
        let t0 = Instant::now();
        // The first tip up, then onto the next control and through both
        // fades.
        window.point_at(from_at);
        for k in 0..20 {
            window.frame(detail_transport_bar(bar(&p)), &[], t0 + 16 * k * MS);
        }
        window.point_at(to_at);
        for k in 20..60 {
            window.frame(detail_transport_bar(bar(&p)), &[], t0 + 16 * k * MS);
        }
    }
}

#[test]
fn the_counts_read_from_the_mixer_singular_at_one_take() {
    let p = practice(&["t1"], "Hai Kuo");
    let mut ui = pump(TransportBar {
        visible_note_count: 3,
        ..bar(&p)
    });
    assert!(ui.find("1 take · 3 notes").is_ok());

    let p = practice(&["t1", "t2"], "Hai Kuo");
    let mut ui = pump(bar(&p));
    assert!(ui.find("2 takes · 0 notes").is_ok());
}

// The title had no width of its own: a song title longer than the room
// beside the centred transport ran under the play and stop buttons, and a
// very long one overflowed the bar.
const LONG: &str = "A Considerably Longer Song Title Than Most";

/// The transport group's left edge: the go-to-start button's.
fn transport_left(ui: &mut Simulator<'_, Message>) -> f32 {
    let start = bounds_of(ui, "Go to start");
    start.center_x() - GROUP_BUTTON_WIDTH / 2.0
}

#[test]
fn a_long_title_ends_before_the_transport() {
    let p = practice(&[], LONG);
    let mut ui = pump(bar(&p));
    let title = bounds_of(&mut ui, LONG);
    let left = transport_left(&mut ui);
    assert!(title.x + title.width <= left, "{title:?} vs {left}");
}

#[test]
fn a_long_title_never_overflows_the_bar() {
    let long = LONG.repeat(8);
    let p = practice(&[], &long);
    let mut ui = pump(bar(&p));
    let left = transport_left(&mut ui);
    // The counts gave way to it, then it to the transport.
    assert_eq!(bounds_of(&mut ui, "0 takes · 0 notes").width, 0.0);
    let title = bounds_of(&mut ui, &long);
    assert!(title.x + title.width <= left, "{title:?} vs {left}");
    // The transport stays centred on the bar.
    let time = bounds_of(&mut ui, "0:00.0");
    assert!(time.x > WINDOW.width / 2.0 - 200.0 && time.x < WINDOW.width / 2.0 + 100.0);
}

// On a narrow window the title was cut ("Se…ong") beside counts that were
// whole.
#[test]
fn the_counts_give_way_to_the_title_on_a_narrow_window() {
    let p = practice(&["t1", "t2"], "Our second song");
    let at = |width: f32| {
        let size = Size::new(width, WINDOW.height);
        let mut ui = Simulator::with_size(Settings::default(), size, detail_transport_bar(bar(&p)));
        let counts = bounds_of(&mut ui, "2 takes · 0 notes");
        (bounds_of(&mut ui, "Our second song"), counts)
    };
    let (whole, counts) = at(1440.0);
    assert!(counts.width > 0.0 && counts.x >= whole.x + whole.width);
    let (title, counts) = at(960.0);
    assert_eq!(title.width, whole.width, "whole");
    assert_eq!(counts.width, 0.0);
}

#[test]
fn busy_shows_the_spinner_and_the_transport_stays_put() {
    let p = practice(&["t1"], "Hai Kuo");
    let mut idle = pump(bar(&p));
    assert!(idle.find(BUSY_LABEL).is_err());
    let idle_play = bounds_of(&mut idle, "Play");
    let mut busy = pump(TransportBar {
        busy: true,
        ..bar(&p)
    });
    let spinner = bounds_of(&mut busy, BUSY_LABEL);
    let counts = bounds_of(&mut busy, "1 take · 0 notes");
    // After the counts, on the left; the transport does not move.
    assert!(spinner.x > counts.x + counts.width, "{spinner:?}");
    assert_eq!(bounds_of(&mut busy, "Play"), idle_play);
}

// ------------------------------------------------------- the time display

#[test]
fn the_time_display_reads_the_playhead_over_the_songs_length() {
    let p = practice(&["t1"], "Hai Kuo");
    let mut ui = pump(TransportBar {
        position: Duration::from_millis(61_560),
        ..bar(&p)
    });
    assert!(ui.find("1:01.5").is_ok());
    assert!(ui.find("0:04.0").is_ok());
    let reads = |position, total| {
        let (now, total) = time_display(Duration::from_millis(position), total);
        format!("{now} / {total}")
    };
    assert_eq!(reads(12_400, 48_000), "0:12.4 / 0:48.0");
    // The tenth is truncated, never rounded up.
    assert_eq!(reads(59_999, 180_000), "0:59.9 / 3:00.0");
    // As its card and the ruler read a song of three hours: this was
    // "180:00.0".
    assert_eq!(reads(0, 10_800_000), "0:00.0 / 3:00:00.0");
    // One of 50 ms is not one with no audio; a negative length reads as zero.
    assert_eq!(reads(0, 50), "0:00.0 / 0:00.1");
    assert_eq!(reads(0, -5), "0:00.0 / 0:00.0");
}

// The total was the timeline's length, which runs on past the audio: a 60 s
// song read 01:09.0, 01:43.5 with a lyric line timed 1:30, and an empty one
// 00:20.0.
#[test]
fn the_time_displays_total_is_where_the_audio_ends() {
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(&["t1"], "Hai Kuo");
    let mut take = (*p.vocal_tracks[0])
        .clone()
        .with_audio("/t1.wav", 0, 60_000, vec![]);
    take.version_id = p.vocal_tracks[0].version_id.clone();
    p.vocal_tracks = vec![Arc::new(take)];
    p.lyrics = vec![LyricLine::new("late", Some(90_000))];
    p.timeline_duration_ms = p.opening_timeline_ms();
    assert_eq!(p.timeline_duration_ms, 103_500);
    assert_eq!(song_length_ms(&bar(&p)), 60_000);
    assert!(pump(bar(&p)).find("1:00.0").is_ok());

    // Recording past that end, the song is as long as it has got.
    let recording = |ms, is_recording| TransportBar {
        position: Duration::from_millis(ms),
        is_recording,
        ..bar(&p)
    };
    assert_eq!(song_length_ms(&recording(70_000, true)), 70_000);
    assert_eq!(song_length_ms(&recording(30_000, true)), 60_000);
    assert_eq!(song_length_ms(&recording(70_000, false)), 60_000);

    let mut empty = practice(&[], "Hai Kuo");
    empty.timeline_duration_ms = empty.opening_timeline_ms();
    assert_eq!(song_length_ms(&bar(&empty)), 0);
}

// The total counted the takes of every interpretation and the backing not
// in use: it could stand past the last clip on screen, with nothing to hear
// between the two.
#[test]
fn the_time_displays_total_is_what_the_page_plays() {
    use vocara_model::models::take_version::TakeVersion;

    let at = DateTime::utc_ymd(2026, 1, 1);
    let audio = |id: &str, kind, version: Option<&str>, ms| {
        let mut t =
            AudioTrack::new(id, kind, id, at).with_audio(format!("/{id}.wav"), 0, ms, vec![]);
        t.version_id = version.map(Into::into);
        Arc::new(t)
    };
    let mut p = practice(&[], "Hai Kuo");
    p.versions = vec![
        Arc::new(TakeVersion::new("v1", "One", at)),
        Arc::new(TakeVersion::new("v2", "Two", at)),
    ];
    p.active_version_id = Some("v1".into());
    p.vocal_tracks = vec![
        audio("t1", AudioTrackKind::Vocal, Some("v1"), 30_000),
        audio("t2", AudioTrackKind::Vocal, Some("v2"), 90_000),
    ];
    p.reference = Some(audio("o", AudioTrackKind::Reference, None, 120_000));
    fn original(p: &SongPractice) -> TransportBar<'_> {
        TransportBar {
            original: true,
            ..bar(p)
        }
    }
    assert_eq!(song_length_ms(&bar(&p)), 30_000);
    assert_eq!(song_length_ms(&original(&p)), 120_000);
    p.active_version_id = Some("v2".into());
    assert_eq!(song_length_ms(&bar(&p)), 90_000);
    // Nothing to play on the Accompaniment: Play is dead, not a clock
    // running over silence; one playing as its backing went can be paused.
    p.vocal_tracks.clear();
    assert_eq!(song_length_ms(&bar(&p)), 0);
    assert_eq!(controls(&bar(&p)).play, None);
    assert_eq!(controls(&original(&p)).play, Some(Message::TogglePlay));
    let playing = TransportBar {
        is_playing: true,
        ..bar(&p)
    };
    assert_eq!(controls(&playing).play, Some(Message::TogglePlay));
}

/// The time display's playhead reading's width for `content`.
fn time_width(content: &str) -> f32 {
    let spec = Spec {
        line_height: 18.0,
        letter_spacing: 0.2,
        tabular: true,
        ..testing::spec(content, type_scale::TIME, font::MEDIUM)
    };
    testing::laid(&spec, f32::INFINITY).min_bounds.width
}

#[test]
fn the_time_display_keeps_its_width_as_the_clock_runs() {
    // Tabular figures: the transport would shift a pixel every tenth
    // otherwise.
    let widths: Vec<f32> = ["10:00.0", "11:11.1", "48:59.4"]
        .iter()
        .map(|s| time_width(s))
        .collect();
    assert!(widths[0] > 0.0);
    // Inter kerns its tabular 4 by about a hundredth of a pixel: the
    // display moves by less than a twentieth of a pixel, never the pixel a
    // tenth proportional figures would.
    assert!(
        widths.iter().all(|w| (w - widths[0]).abs() < 0.05),
        "{widths:?}"
    );
}

// The minutes were padded to two digits, which kept the display's width up to
// a hundred of them and read as no other length in the app.
#[test]
fn the_transport_stays_where_it_is_as_the_minutes_get_another_digit() {
    let mut p = practice(&["t1"], "Hai Kuo");
    Arc::make_mut(&mut p.vocal_tracks[0]).clips[0].duration_ms = 5_400_000;
    let at = |position: u64, reads: &str| {
        let mut ui = pump(TransportBar {
            position: Duration::from_millis(position),
            ..bar(&p)
        });
        let time = bounds_of(&mut ui, reads);
        (bounds_of(&mut ui, "Play").x, time.x + time.width)
    };
    let (play, end) = at(0, "0:00.0");
    for (position, reads) in [(600_000, "10:00.0"), (3_600_000, "1:00:00.0")] {
        let (p, e) = at(position, reads);
        assert!((p - play).abs() < 0.05, "Play at {position}: {p}, {play}");
        assert!(
            (e - end).abs() < 0.5,
            "the time's end at {position}: {e}, {end}"
        );
    }
}

// ----------------------------------------------------------- the zoom slider

#[test]
fn the_zoom_slider_sets_the_zoom_live_and_commits_on_release() {
    use crate::ui::core::widgets::gesture::testing::hand_in;
    let p = practice(&["t1"], "Hai Kuo");
    let mut ui = pump(bar(&p));
    let zoom_in = bounds_of(&mut ui, "Zoom in");
    // The slider ends 6 px before the zoom-in button.
    let right = zoom_in.x - 6.0;
    let left = right - ZOOM_SLIDER_WIDTH;
    let y = zoom_in.center_y();
    // The knob's centre runs from its radius in at either end.
    let at = |v: f32| left + ZOOM_KNOB / 2.0 + v * (ZOOM_SLIDER_WIDTH - ZOOM_KNOB);
    ui.point_at(Point::new(at(0.25), y));
    let _ = hand_in(
        &mut ui,
        [
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            // A click's 4 px do not count.
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(at(0.75) + 4.0, y),
            }),
            Event::Mouse(mouse::Event::CursorMoved {
                position: Point::new(left + 500.0, y),
            }),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ],
    );
    let messages: Vec<Message> = ui.into_messages().collect();
    let live: Vec<f64> = messages
        .iter()
        .filter_map(|m| match m {
            Message::SetTimelineZoomLive(v) => Some(*v),
            _ => None,
        })
        .collect();
    assert_eq!(live.len(), 3, "{messages:?}");
    assert!((live[0] - 0.25).abs() < 0.01);
    assert!((live[1] - 0.75).abs() < 0.01);
    assert_eq!(live[2], 1.0, "clamped");
    assert_eq!(messages.last(), Some(&Message::CommitTimelineZoom));
}

// The zoom slider had no tooltip, where every other slider has one, and a
// double click on it did nothing. It says what it is, and a double click
// shows the whole timeline (zoom 0), which its tooltip says.
#[test]
fn the_zoom_slider_says_what_it_is_and_a_double_click_shows_the_whole_timeline() {
    use crate::ui::core::widgets::controls::{with_keys_hint, KEYS_HINT};
    use crate::ui::core::widgets::material_tooltip::testing::tip_reads;
    use crate::ui::core::widgets::pan_zoom::testing::{handled_at, tick};
    let p = practice(&["t1"], "Hai Kuo");
    let mut ui = pump(bar(&p));
    let zoom_in = bounds_of(&mut ui, "Zoom in");
    let right = zoom_in.x - 6.0;
    let left = right - ZOOM_SLIDER_WIDTH;
    // On its knob, at 0.5: the first click alone moves nothing.
    let knob = Point::new(left + ZOOM_SLIDER_WIDTH / 2.0, zoom_in.center_y());
    assert!(tip_reads(
        WINDOW,
        knob,
        detail_transport_bar(bar(&p)),
        &with_keys_hint("Zoom\nDouble-click to show the whole timeline", KEYS_HINT)
    ));
    let mut ui = pump(bar(&p));
    ui.point_at(knob);
    let click = [
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    // At successive ticks of the clock the slider times its clicks by.
    let _ = handled_at(tick(), || ui.simulate(click.clone()));
    let _ = handled_at(tick(), || ui.simulate(click.clone()));
    assert_eq!(
        ui.into_messages().collect::<Vec<_>>(),
        vec![
            Message::SetTimelineZoomLive(0.0),
            Message::CommitTimelineZoom
        ]
    );
}

// No key moved it.
#[test]
fn the_keys_move_the_zoom_slider() {
    use crate::ui::core::widgets::focus_ring::testing::{key, up};
    use crate::ui::core::widgets::focus_ring::RUN_END;
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use iced::keyboard::key::Named;

    let p = practice(&["t1"], "Hai Kuo");
    let zoom_in = bounds_of(&mut pump(bar(&p)), "Zoom in");
    let mut window = Window::new(WINDOW, || page_scope(detail_transport_bar(bar(&p))));
    window.reach(Point::new(zoom_in.x - 6.0 - 20.0, zoom_in.center_y()));
    let mut zoomed = |named| match &window.does(key(named))[..] {
        [Message::SetTimelineZoomLive(to)] => *to,
        other => panic!("{other:?}"),
    };
    assert!((zoomed(Named::ArrowRight) - 0.52).abs() < 1e-6);
    assert!((zoomed(Named::PageDown) - 0.4).abs() < 1e-6);
    assert_eq!(zoomed(Named::Home), 0.0);
    window.does(up(Named::Home));
    assert_eq!(window.wait(RUN_END), [Message::CommitTimelineZoom]);
}

#[test]
fn the_zoom_slider_maps_its_width_onto_zero_to_one() {
    let value = |dx: f32| thin_slider_value(dx, ZOOM_SLIDER_WIDTH, ZOOM_KNOB);
    assert_eq!(value(ZOOM_KNOB / 2.0), 0.0);
    assert_eq!(value(ZOOM_SLIDER_WIDTH / 2.0), 0.5);
    assert_eq!(value(-10.0), 0.0);
    assert_eq!(value(200.0), 1.0);
}

// ---------------------------------------------------------------- the pure

#[test]
fn the_counts_label_is_singular_at_one_take_or_one_note() {
    assert_eq!(counts_label(1, 3), "1 take · 3 notes");
    // The header read "2 takes · 1 notes" once a first note was added.
    assert_eq!(counts_label(0, 1), "0 takes · 1 note");
    assert_eq!(counts_label(2, 1), "2 takes · 1 note");
    assert_eq!(counts_label(12, 0), "12 takes · 0 notes");
}

#[test]
fn a_backing_alone_can_play() {
    // The reference (Original) is playable too, where it is in use.
    let mut p = practice(&[], "Hai Kuo");
    let original = AudioTrack::new(
        "r",
        AudioTrackKind::Reference,
        "Original",
        DateTime::utc_ymd(2026, 1, 1),
    );
    p.reference = Some(Arc::new(original.with_audio("/r.wav", 0, 4000, vec![])));
    let c = controls(&TransportBar {
        original: true,
        ..bar(&p)
    });
    assert_eq!(c.play, Some(Message::TogglePlay));
    assert_eq!(c.stop, Some(Message::Stop));
    assert_eq!(c.go_to_start, Some(Message::GoToStart));
    assert_eq!(c.rec, Message::StartRecording);
    assert!(!c.taking);
}

#[test]
fn the_bar_centres_the_transport_and_bounds_the_sides() {
    let size = Size::new(1000.0, 53.0);
    let [l, c, r] = bar_layout(
        size,
        Size::new(300.0, 30.0),
        Size::new(400.0, 34.0),
        Size::new(150.0, 22.0),
    );
    assert_eq!(l, Point::new(0.0, 11.5));
    // Centred on the window: half the insets' difference left of the bar's
    // own centre.
    assert_eq!(c, Point::new(300.0 - CENTER_OFFSET, 9.5));
    assert_eq!(r, Point::new(850.0, 15.5));
    // Each side gets half of what the transport leaves, less the offset and
    // the gap...
    assert_eq!(side_room(1000.0, 400.0), 288.0 - CENTER_OFFSET);
    // ...and nothing, never less, when the transport takes it all.
    assert_eq!(side_room(300.0, 400.0), 0.0);
}

#[test]
fn the_transport_sits_centred_in_the_toolbar_as_the_mockup_draws_it() {
    let p = practice(&["t1"], "Hai Kuo");
    let mut ui = pump(bar(&p));
    let play = bounds_of(&mut ui, "Play");
    let record = bounds_of(&mut ui, RECORD_LABEL);
    let start = transport_left(&mut ui);
    let end = record.x + record.width;
    // Centred on the bar, its controls on the 51 px row's middle.
    assert!(
        ((start + end) / 2.0 - WINDOW.width / 2.0).abs() < 14.0,
        "{start} {end}"
    );
    assert!((play.center_y() - (BAR_HEIGHT - 1.0) / 2.0).abs() < 1.0);
    assert_eq!(play.height, height::TOOLBAR_GROUP);
}

// Record's button is another kind of widget while a take is in flight
// (`controls::take_toggle`), so the ring went as the take started, and the next
// Space did nothing.
#[test]
fn the_key_that_starts_a_take_stops_it_too() {
    use crate::ui::core::widgets::focus_ring::testing::key;
    use crate::ui::core::widgets::focus_traversal::page_scope;
    use crate::ui::core::widgets::focus_traversal::testing::Window;
    use iced::keyboard::key::Named;
    use std::cell::Cell;

    let p = practice(&["t1"], "Hai Kuo");
    let taking = Cell::new(false);
    let record = bounds_of(&mut pump(bar(&p)), "Record");
    let mut window = Window::new(WINDOW, || {
        page_scope(detail_transport_bar(TransportBar {
            is_recording: taking.get(),
            ..bar(&p)
        }))
    });
    window.reach(record.center());
    assert_eq!(window.does(key(Named::Space)), [Message::StartRecording]);
    taking.set(true);
    assert_eq!(window.does(key(Named::Space)), [Message::StopRecording]);
    taking.set(false);
    window.wait(Duration::from_secs(2));
    assert!(window.ring().is_some(), "and it is still on it");
}
