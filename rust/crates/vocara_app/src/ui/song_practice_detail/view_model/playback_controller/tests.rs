//! Port of `test/playback_controller_test.dart`: the transport counter, the
//! viewport follow (playing and recording clocks), the loop region and its
//! growth with the content, and the transport during a take.
//!
//! Where Dart awaited `pumpEventQueue()` for the engine's stream events to
//! reach the controller, the port calls
//! [`PlaybackController::drain_engine_events`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use vocara_model::models::audio_fx::{ReverbSettings, TrackFx};
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::song_practice::SongPractice;
use vocara_model::util::dart_date_time::DateTime;
use vocara_services::playback_engine::{
    Broadcast, BusPlayback, PlaybackEngine, Subscription, TrackPlayback,
};

use super::*;

/// Transport fake: the position/playing streams are driven by the test, and
/// every engine call is recorded so the controller's pushes are assertable.
#[derive(Default)]
struct FakeEngine {
    position: Broadcast<Duration>,
    playing: Broadcast<bool>,
    /// Whether the engine runs: set by play, cleared by pause.
    running: AtomicBool,
    calls: Mutex<Vec<String>>,
}

impl FakeEngine {
    fn calls(&self) -> MutexGuard<'_, Vec<String>> {
        self.calls.lock().unwrap()
    }

    fn emit_position(&self, d: Duration) {
        self.position.add(d);
    }
}

impl PlaybackEngine for FakeEngine {
    fn position(&self) -> Subscription<Duration> {
        self.position.subscribe()
    }

    fn playing(&self) -> Subscription<bool> {
        self.playing.subscribe()
    }

    fn current_position(&self) -> Duration {
        Duration::ZERO
    }

    fn is_playing(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    fn set_loop(&self, enabled: bool, start_ms: i64, end_ms: i64) {
        self.calls()
            .push(format!("loop:{enabled}:{start_ms}:{end_ms}"));
    }

    fn sync(&self, _tracks: Vec<TrackPlayback>, _buses: Vec<BusPlayback>) {}

    fn play(&self) {
        self.running.store(true, Ordering::SeqCst);
        self.calls().push("play".into());
    }

    fn pause(&self) {
        self.running.store(false, Ordering::SeqCst);
        self.calls().push("pause".into());
    }

    fn seek(&self, position: Duration) {
        self.calls().push(format!("seek:{}", position.as_millis()));
    }

    fn set_volume(&self, _id: &str, _volume: f64, _muted: bool) {}

    fn set_track_pan(&self, _id: &str, _pan: f64) {}

    fn set_master_volume(&self, _gain: f64) {}

    fn supports_effects(&self) -> bool {
        false
    }

    fn set_track_fx(&self, _track_id: &str, _fx: &TrackFx) {}

    fn set_bus_fx(&self, _bus_id: &str, _fx: &TrackFx) {}

    fn set_bus_volume(&self, _bus_id: &str, _volume: f64, _muted: bool) {}

    fn set_bus_pan(&self, _bus_id: &str, _pan: f64) {}

    fn bus_gain_reduction_db(&self, _bus_id: &str) -> f64 {
        0.0
    }

    fn set_track_send_level(&self, _track_id: &str, _slot: usize, _level_db: f64) {}

    fn set_bus_send_level(&self, _bus_id: &str, _slot: usize, _level_db: f64) {}

    fn set_reverb(&self, _reverb: &ReverbSettings) {}

    fn track_gain_reduction_db(&self, _track_id: &str) -> f64 {
        0.0
    }

    fn dispose(&self) {}
}

/// A practice whose timeline is `ms` long, with one take so the content end
/// is real (the loop clamps to content, not to the padded timeline).
fn practice(ms: i64) -> SongPractice {
    let at = DateTime::local_ymd(2026, 1, 1);
    SongPractice {
        timeline_duration_ms: ms,
        vocal_tracks: vec![Arc::new(
            AudioTrack::new("t1", AudioTrackKind::Vocal, "Take", at).with_audio(
                "/pool/a.wav",
                0,
                ms,
                Vec::new(),
            ),
        )],
        ..SongPractice::new("p1", "Song", at, at)
    }
}

/// The view model's side: the live practice and the take's state.
struct Host {
    practice: SongPractice,
    recording: bool,
    starting: bool,
    available: bool,
    original: bool,
    toasts: Vec<String>,
}

impl Host {
    fn new(practice: SongPractice) -> Host {
        Host {
            practice,
            recording: false,
            starting: false,
            available: true,
            original: false,
            toasts: Vec::new(),
        }
    }
}

impl PlaybackHost for Host {
    fn practice(&self) -> Option<&SongPractice> {
        Some(&self.practice)
    }

    fn is_recording(&self) -> bool {
        self.recording
    }

    fn take_holds_start(&self) -> bool {
        self.starting
    }

    fn plays_original(&self) -> bool {
        self.original
    }

    fn engine_available(&self) -> bool {
        self.available
    }

    fn toast(&mut self, message: &str) {
        self.toasts.push(message.to_string());
    }
}

/// A controller over a fresh fake, on a practice `timeline_ms` long.
fn controller(timeline_ms: i64) -> (PlaybackController, Arc<FakeEngine>, Host) {
    let engine = Arc::new(FakeEngine::default());
    let c = PlaybackController::new(Arc::clone(&engine) as Arc<dyn PlaybackEngine>);
    (c, engine, Host::new(practice(timeline_ms)))
}

fn ms(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

fn span_of(c: &PlaybackController, h: &Host) -> u64 {
    u64::try_from(c.view_span_ms(h)).unwrap()
}

// An engine that failed to open played nothing, with no word why.
#[test]
fn play_on_an_engine_that_failed_to_open_says_so_and_plays_nothing() {
    let (mut c, engine, mut h) = controller(300_000);
    h.available = false;

    c.toggle_play(&mut h);

    assert!(!engine.calls().contains(&"play".to_string()));
    assert_eq!(h.toasts, [PlaybackController::NO_DEVICE_MESSAGE]);
    // In the app's own word for what is open.
    assert_eq!(
        PlaybackController::NO_DEVICE_MESSAGE,
        "No audio device is available. Connect one, then reopen this practice."
    );
}

#[test]
fn play_pause_a_seek_and_stop_count_as_transport_presses() {
    // What a switch of interpretation checks before playing on: the playhead
    // was no test of them (a render under way at a pause still moves it).
    let (mut c, _engine, mut h) = controller(300_000);
    assert_eq!(c.transport_moves(), 0);
    c.toggle_play(&mut h);
    c.seek(&h, Duration::from_secs(3));
    c.stop(&h);
    assert_eq!(c.transport_moves(), 3);
    // Ignored mid-take, so not counted either.
    h.recording = true;
    c.seek(&h, Duration::from_secs(1));
    c.stop(&h);
    assert_eq!(c.transport_moves(), 3);
}

// --- viewport follow ---------------------------------------------------------

#[test]
fn a_playing_cursor_pages_the_view_forward_once_it_nears_the_edge() {
    let (mut c, engine, h) = controller(300_000);
    c.zoom_timeline(&h, 0.1); // a 30 s window
    let span = span_of(&c, &h);
    assert_eq!(c.view_start_ms(&h), 0);

    // Comfortably inside the window: the view stays put (no stutter).
    engine.emit_position(ms(span / 2));
    assert!(c.drain_engine_events(&h));
    assert_eq!(c.view_start_ms(&h), 0);

    // Past the trigger band: page forward.
    engine.emit_position(ms(span - 1));
    c.drain_engine_events(&h);
    assert!(c.view_start_ms(&h) > 0);
}

#[test]
fn a_manual_pan_turns_follow_off_and_the_view_stops_tracking() {
    let (mut c, engine, h) = controller(300_000);
    c.zoom_timeline(&h, 0.1);
    let span = span_of(&c, &h);

    c.pan_view(&h, 1000);
    assert!(!c.follow_cursor());
    let parked = c.view_start_ms(&h);

    engine.emit_position(ms(span * 3));
    c.drain_engine_events(&h);
    assert_eq!(c.view_start_ms(&h), parked);
}

// Regression guard: while a take is armed the engine's position stream is
// ignored (the record tick owns the playhead), and the record tick wrote the
// notifier directly — so auto-scroll silently stopped for the whole take and
// the record head ran off the right edge of the window.
#[test]
fn the_recording_clock_follows_the_cursor_too() {
    let (mut c, engine, mut h) = controller(300_000);
    c.zoom_timeline(&h, 0.1);
    let span = span_of(&c, &h);
    h.recording = true;

    // The engine keeps streaming during a take; the controller ignores it.
    engine.emit_position(ms(span * 2));
    c.drain_engine_events(&h);
    assert_eq!(c.view_start_ms(&h), 0, "the record clock owns the playhead");

    c.set_recording_position(&h, ms(span - 1));
    assert!(
        c.view_start_ms(&h) > 0,
        "the view must track the record head"
    );
    assert_eq!(c.position(), ms(span - 1));
}

// What is held on the timeline stays under the pointer, so a view that paged
// on took a clip held still a page along, and its release saved it there.
#[test]
fn the_view_waits_while_the_timeline_is_held_and_then_catches_up_once() {
    let (mut c, engine, h) = controller(300_000);
    c.zoom_timeline(&h, 0.1);
    let span = span_of(&c, &h);
    c.hold_view(&h, true);
    engine.emit_position(ms(span - 1));
    c.drain_engine_events(&h);
    engine.emit_position(ms(span * 2));
    c.drain_engine_events(&h);
    assert_eq!(c.view_start_ms(&h), 0, "held");
    assert_eq!(c.position(), ms(span * 2), "the playhead plays on");
    let layouts = c.viewport_revision();
    c.hold_view(&h, false);
    let page = i64::try_from(span * 2 - span / 10).unwrap();
    assert_eq!(c.view_start_ms(&h), page, "caught up");
    assert_eq!(c.viewport_revision(), layouts + 1);

    // The user's own scroll moves it, and no page is owed for that.
    c.hold_view(&h, true);
    c.pan_view(&h, -5_000);
    let panned = c.view_start_ms(&h);
    assert_eq!(panned, page - 5_000);
    c.hold_view(&h, false);
    assert_eq!(c.view_start_ms(&h), panned);
}

// A fit-all view steps out ahead of a take that runs past the timeline's end,
// which moves what is held under the pointer as a page does.
#[test]
fn a_take_running_past_the_timeline_end_waits_for_what_is_held_too() {
    let (mut c, _engine, mut h) = controller(20_000);
    h.recording = true;
    c.set_recording_position(&h, ms(19_000));
    c.hold_view(&h, true);
    c.set_recording_position(&h, ms(26_000));
    assert_eq!(c.view_span_ms(&h), 20_000, "held");
    let layouts = c.viewport_revision();
    c.hold_view(&h, false);
    assert_eq!(c.view_span_ms(&h), 30_000);
    assert_eq!(c.viewport_revision(), layouts + 1);
}

#[test]
fn a_recording_that_stays_inside_the_window_does_not_scroll_it() {
    let (mut c, _engine, mut h) = controller(300_000);
    c.zoom_timeline(&h, 0.1);
    h.recording = true;

    c.set_recording_position(&h, ms(span_of(&c, &h) / 2));
    assert_eq!(c.view_start_ms(&h), 0);
}

// Regression guard: the timeline only grows when a save sees the take, and
// nothing saves mid-take. A take running past the timeline's end (an a
// cappella first take on the default 20 s timeline, singing on past the
// backing) ran the record head and its forming waveform off the window, and
// the view had nowhere to scroll after them.
#[test]
fn a_take_running_past_the_timeline_end_stays_in_view() {
    let (mut c, _engine, mut h) = controller(20_000);
    let layouts = c.viewport_revision();
    h.recording = true;

    c.set_recording_position(&h, ms(26_000));
    assert!(
        c.view_start_ms(&h) + c.view_span_ms(&h) > 26_000,
        "the fit-all view must reach the record head"
    );
    assert!(
        c.viewport_revision() > layouts,
        "the timeline must relayout"
    );
    assert!(
        c.extent_ms(&h) > 26_000,
        "the scrollbar pans over the same extent as the view"
    );

    // Zoomed in, follow pages on past the old end.
    c.zoom_timeline(&h, 0.25);
    c.set_recording_position(&h, ms(40_000));
    assert!(c.view_start_ms(&h) < 40_000);
    assert!(c.view_start_ms(&h) + c.view_span_ms(&h) > 40_000);
}

#[test]
fn the_record_head_stretches_the_extent_only_while_recording() {
    let (mut c, _engine, mut h) = controller(20_000);
    h.recording = true;
    c.set_recording_position(&h, ms(26_000));
    h.recording = false;
    assert_eq!(c.view_span_ms(&h), 20_000, "the saved timeline takes over");
    assert_eq!(c.extent_ms(&h), 20_000);
}

// --- during a take -----------------------------------------------------------
//
// A take plays the backing freely from its start and disables the engine's
// loop wrap. Every controller push used to re-send the remembered loop, so
// any save during the take (a fader release → ensure_loop_range), a loop
// toggle or handle drag re-armed the wrap, and the backing jumped back at
// loop end under a mic that kept recording straight on: everything sung
// after the jump landed against the wrong part of the song.

fn looping() -> (PlaybackController, Arc<FakeEngine>, Host) {
    let (mut c, engine, mut h) = controller(60_000);
    c.ensure_loop_range(&h);
    c.set_loop_start(&h, 10_000);
    c.set_loop_end(&h, 20_000);
    c.toggle_loop(&h);
    // REC: the recording controller disables the wrap directly.
    h.recording = true;
    c.engine().set_loop(false, 0, 0);
    c.set_recording_position(&h, ms(30_000));
    engine.calls().clear();
    (c, engine, h)
}

#[test]
fn a_saves_ensure_loop_range_keeps_the_engine_wrap_off() {
    let (mut c, engine, h) = looping();
    c.ensure_loop_range(&h);
    assert_eq!(*engine.calls(), ["loop:false:10000:20000"]);
    assert!(c.loop_enabled(), "the region itself is kept");
}

#[test]
fn loop_toggles_and_handle_drags_neither_re_arm_the_wrap_nor_seek() {
    let (mut c, engine, h) = looping();
    c.toggle_loop(&h);
    c.toggle_loop(&h);
    c.set_loop_start(&h, 12_000);
    c.set_loop_end(&h, 18_000);
    assert!(engine
        .calls()
        .iter()
        .all(|x| !x.starts_with("seek") && !x.starts_with("loop:true")));
    assert_eq!((c.loop_start_ms(), c.loop_end_ms()), (12_000, 18_000));
    assert_eq!(c.position(), ms(30_000));
}

#[test]
fn seek_and_stop_leave_the_backing_alone() {
    let (mut c, engine, h) = looping();
    c.seek(&h, ms(5000));
    c.stop(&h);
    assert!(engine.calls().is_empty());
}

#[test]
fn the_wrap_re_arms_once_the_take_has_stopped() {
    let (mut c, engine, mut h) = looping();
    h.recording = false;
    c.ensure_loop_range(&h);
    assert_eq!(*engine.calls(), ["loop:true:10000:20000"]);
}

#[test]
fn a_seek_or_stop_once_an_arming_take_has_its_start_position_does_nothing() {
    // REC takes the start position first and seeks the backing back to it
    // once the mic is ready: a ruler click in between moved the playhead,
    // then was undone, and the take landed where REC was pressed.
    let (mut c, engine, mut h) = controller(300_000);
    h.starting = true;
    c.seek(&h, Duration::from_secs(3));
    c.stop(&h);
    assert!(engine.calls().is_empty());
    assert_eq!(c.transport_moves(), 0);

    h.starting = false; // the take ran and stopped, or never started
    c.seek(&h, Duration::from_secs(3));
    assert_eq!(*engine.calls(), ["seek:3000"]);
}

// --- loop region -------------------------------------------------------------

#[test]
fn ensure_loop_range_defaults_the_region_to_the_content_length() {
    let (mut c, engine, h) = controller(60_000);
    c.ensure_loop_range(&h);
    assert_eq!(c.loop_start_ms(), 0);
    assert_eq!(c.loop_end_ms(), 60_000);
    assert!(engine.calls().contains(&"loop:false:0:60000".to_string()));
}

#[test]
fn the_loop_edges_keep_a_minimum_span_in_both_directions() {
    let (mut c, _engine, h) = controller(60_000);
    c.ensure_loop_range(&h);

    c.set_loop_start(&h, 59_990);
    assert_eq!(c.loop_start_ms(), 60_000 - PlaybackController::MIN_LOOP_MS);

    c.set_loop_end(&h, 10);
    assert_eq!(
        c.loop_end_ms(),
        c.loop_start_ms() + PlaybackController::MIN_LOOP_MS
    );
}

// Regression guard: ensure_loop_range only ever pulled the end BACK. A new
// practice opens on the 20 s placeholder timeline, so the first import (or a
// first take) left the region — and every pass of the loop — on the first 20
// seconds of a three-minute song.

#[test]
fn a_default_end_follows_the_content_end_upward() {
    let (mut c, engine, mut h) = controller(20_000);
    c.ensure_loop_range(&h);
    assert_eq!(c.loop_end_ms(), 20_000);

    h.practice = practice(180_000); // a 3-minute backing lands
    c.ensure_loop_range(&h);

    assert_eq!(c.loop_end_ms(), 180_000);
    assert_eq!(
        engine.calls().last().map(String::as_str),
        Some("loop:false:0:180000")
    );
}

#[test]
fn an_empty_practices_placeholder_end_gives_way_to_the_first_content() {
    let at = DateTime::local_ymd(2026, 1, 1);
    let (mut c, _engine, mut h) = controller(20_000);
    h.practice = SongPractice {
        timeline_duration_ms: 20_000,
        ..SongPractice::new("p1", "Song", at, at)
    };
    c.ensure_loop_range(&h);
    assert_eq!(c.loop_end_ms(), 20_000, "no content: the timeline");

    h.practice = practice(180_000);
    c.ensure_loop_range(&h);
    assert_eq!(c.loop_end_ms(), 180_000);
}

#[test]
fn an_end_the_user_dragged_is_never_moved_by_growth() {
    let (mut c, _engine, mut h) = controller(60_000);
    c.ensure_loop_range(&h);
    c.set_loop_end(&h, 45_000);

    h.practice = practice(180_000);
    c.ensure_loop_range(&h);
    assert_eq!(c.loop_end_ms(), 45_000);

    // Dragged back all the way to the end is the default end again: it
    // follows the content from there instead of pinning it.
    c.set_loop_end(&h, 1 << 30);
    assert_eq!(c.loop_end_ms(), 180_000);
    h.practice = practice(240_000);
    c.ensure_loop_range(&h);
    assert_eq!(c.loop_end_ms(), 240_000);
}

#[test]
fn a_dragged_start_leaves_the_default_end_following() {
    let (mut c, _engine, mut h) = controller(60_000);
    c.ensure_loop_range(&h);
    c.set_loop_start(&h, 30_000);

    h.practice = practice(180_000);
    c.ensure_loop_range(&h);
    assert_eq!((c.loop_start_ms(), c.loop_end_ms()), (30_000, 180_000));
}

#[test]
fn shrinking_content_still_pulls_the_end_back_dragged_or_not() {
    let (mut c, _engine, mut h) = controller(180_000);
    c.ensure_loop_range(&h);
    c.set_loop_end(&h, 150_000);

    h.practice = practice(100_000); // the longest take was deleted
    c.ensure_loop_range(&h);
    assert_eq!(c.loop_end_ms(), 100_000);
}

// The loop at 19.7–24 s, then the backing deleted and the content 16 s
// long: pulled back by its end alone, the loop became 15.85–16 s, a 0.15 s
// sliver, and the playhead stayed at 19.7 s outside it.
#[test]
fn a_loop_the_content_shrinks_under_is_trimmed_or_goes_back_to_the_whole_content() {
    // Wholly past the audio's new end: the whole content, its end following
    // it again, the playhead taken into it.
    let (mut c, _engine, mut h) = controller(24_000);
    c.ensure_loop_range(&h);
    c.set_loop_start(&h, 19_700);
    c.toggle_loop(&h);
    assert_eq!(c.position(), ms(19_700));
    h.practice = practice(16_000);
    c.ensure_loop_range(&h);
    assert_eq!((c.loop_start_ms(), c.loop_end_ms()), (0, 16_000));
    assert_eq!(c.position(), ms(0), "the playhead inside the loop");
    h.practice = practice(30_000);
    c.ensure_loop_range(&h);
    assert_eq!(c.loop_end_ms(), 30_000, "following the content again");
    // Partly past it: its start kept, its end at the audio's.
    let (mut c, _engine, mut h) = controller(24_000);
    c.ensure_loop_range(&h);
    c.set_loop_start(&h, 10_000);
    h.practice = practice(16_000);
    c.ensure_loop_range(&h);
    assert_eq!((c.loop_start_ms(), c.loop_end_ms()), (10_000, 16_000));
    // An opening's kept loop is held to the same rule.
    let (mut c, _engine, h) = controller(16_000);
    c.restore_loop(&h, true, 19_700, 24_000, false);
    assert_eq!(c.loop_state(), (true, 0, 16_000, true));
}

// The loop on over the whole content, a take recorded on past its end and
// stopped at 26 s: the take's save moved the loop's end out to the new
// content, and the playhead, past the old end, jumped back to the loop's
// start a moment after the stop. A take landing from another device did
// the same mid-play.
#[test]
fn a_loop_end_that_follows_growing_content_leaves_the_playhead_where_it_was() {
    let (mut c, engine, mut h) = controller(24_000);
    c.ensure_loop_range(&h);
    c.toggle_loop(&h);
    c.set_recording_position(&h, ms(26_000));
    engine.calls().clear();
    h.practice = practice(25_800);
    c.ensure_loop_range(&h);
    assert_eq!(c.loop_end_ms(), 25_800, "the end followed the content");
    assert_eq!(c.position(), ms(26_000), "the playhead where it was");
    assert!(!engine.calls().iter().any(|c| c.starts_with("seek")));
}

#[test]
fn stop_goes_back_to_the_loop_start_while_looping_and_to_the_start_otherwise() {
    let (mut c, engine, h) = controller(60_000);
    c.ensure_loop_range(&h);
    c.set_loop_start(&h, 20_000);
    c.toggle_loop(&h);
    engine.calls().clear();
    c.stop(&h);
    assert_eq!(*engine.calls(), ["pause", "seek:20000"]);

    // Loop off, its region still set: the song's start, not the old loop's.
    c.toggle_loop(&h);
    engine.calls().clear();
    c.stop(&h);
    assert_eq!(*engine.calls(), ["pause", "seek:0"]);
}

#[test]
fn enabling_the_loop_snaps_a_playhead_sitting_outside_it_inside() {
    let (mut c, engine, h) = controller(60_000);
    c.ensure_loop_range(&h);
    c.set_loop_start(&h, 20_000);
    engine.calls().clear();

    c.toggle_loop(&h);

    assert_eq!(c.position(), ms(20_000));
    assert!(engine.calls().contains(&"seek:20000".to_string()));
}

// --- The Rust side: the notification channels and the streams ---------------

#[test]
fn the_playing_stream_notifies_and_the_view_changes_bump_only_the_viewport() {
    let (mut c, engine, h) = controller(300_000);
    let (rev, view) = (c.revision(), c.viewport_revision());
    engine.playing.add(true);
    assert!(c.drain_engine_events(&h));
    assert!(c.is_playing());
    assert!(c.revision() > rev);

    // Zoom, pan and loop-edge drags are the timeline view's alone.
    let rev = c.revision();
    c.set_timeline_zoom_live(&h, 0.5);
    c.pan_view(&h, 2000);
    c.ensure_loop_range(&h);
    c.set_loop_end(&h, 100_000);
    assert_eq!(c.revision(), rev);
    assert!(c.viewport_revision() > view);

    // The loop toggle is the controller's own.
    c.toggle_loop(&h);
    assert!(c.revision() > rev);
}

#[test]
fn nothing_is_delivered_or_notified_after_dispose() {
    let (mut c, engine, h) = controller(300_000);
    c.dispose();
    let (rev, view) = (c.revision(), c.viewport_revision());
    engine.emit_position(ms(5000));
    engine.playing.add(true);
    assert!(!c.drain_engine_events(&h));
    assert_eq!(c.position(), Duration::ZERO);
    c.toggle_loop(&h);
    c.pan_view(&h, 1000);
    assert_eq!((c.revision(), c.viewport_revision()), (rev, view));
}

// Cmd+wheel zooms about the time under the pointer, through the zoom the
// slider reads.
#[test]
fn a_zoom_at_an_anchor_keeps_the_time_there_in_place() {
    let (mut c, _engine, h) = controller(300_000);
    c.set_timeline_zoom_live(&h, 0.5);
    let span = c.view_span_ms(&h);
    c.pan_view(&h, 100_000);
    let start = c.view_start_ms(&h);
    let zoom = c.timeline_zoom(&h);
    // A quarter across the window.
    let at = start as f64 + 0.25 * span as f64;
    c.zoom_timeline_at(&h, 0.5, 0.25);
    let (next_span, next_start) = (c.view_span_ms(&h), c.view_start_ms(&h));
    assert_eq!(next_span, (span as f64 * 0.5).round() as i64);
    let kept = next_start as f64 + 0.25 * next_span as f64;
    assert!((kept - at).abs() <= 1.0, "{kept} for {at}");
    assert!(c.timeline_zoom(&h) > zoom, "the slider follows");
    assert!(!c.follow_cursor(), "placed by hand");
    // Out past fit-all: the whole extent, from its start.
    c.zoom_timeline_at(&h, 100.0, 0.9);
    assert_eq!((c.view_span_ms(&h), c.view_start_ms(&h)), (300_000, 0));
}

#[test]
fn the_zoom_slider_round_trips_between_fit_all_and_a_one_second_window() {
    let (mut c, _engine, h) = controller(300_000);
    assert_eq!(c.timeline_zoom(&h), 0.0);
    assert_eq!(c.view_span_ms(&h), 300_000);
    c.set_timeline_zoom_live(&h, 1.0);
    assert_eq!(c.view_span_ms(&h), 1000);
    assert_eq!(c.timeline_zoom(&h), 1.0);
    c.set_timeline_zoom_live(&h, 0.0);
    assert_eq!(c.view_span_ms(&h), 300_000);
}

// A double click on the zoom slider (its 0) kept the span the timeline had
// then: once a take recorded past the end, or a longer import, grew the
// timeline, the view showed only that much of it and the slider read above
// 0. Showing the whole timeline is the fit a page opens with, which keeps
// fitting, however the view got there.
#[test]
fn the_whole_timeline_stays_in_view_as_it_grows() {
    type Fit = fn(&mut PlaybackController, &Host);
    let fits: [(&str, Fit); 3] = [
        ("the slider's double click", |c, h| {
            c.set_timeline_zoom_live(h, 0.0);
        }),
        ("zoom out to the end", |c, h| c.zoom_timeline(h, 100.0)),
        ("the wheel out past it", |c, h| {
            c.zoom_timeline_at(h, 100.0, 0.5)
        }),
    ];
    for (how, fit) in fits {
        let (mut c, _engine, mut h) = controller(60_000);
        c.set_timeline_zoom_live(&h, 0.5);
        assert!(c.view_span_ms(&h) < 60_000, "{how}");
        fit(&mut c, &h);
        assert_eq!(c.view_span_ms(&h), 60_000, "{how}");
        // A take running past the end: the timeline reaches past its head.
        h.recording = true;
        c.set_recording_position(&h, ms(65_000));
        assert_eq!(c.view_span_ms(&h), 70_000, "{how}: while recording");
        assert_eq!(c.timeline_zoom(&h), 0.0, "{how}: while recording");
        // Saved, the timeline is the take's.
        h.recording = false;
        h.practice.timeline_duration_ms = 75_000;
        assert_eq!(c.view_span_ms(&h), 75_000, "{how}: saved");
        assert_eq!(c.view_start_ms(&h), 0, "{how}: saved");
        assert_eq!(c.timeline_zoom(&h), 0.0, "{how}: saved");
    }
}

// ------------------------------------------------------------ the song's end

/// The engine's clock at `at`, delivered.
fn runs_to(c: &mut PlaybackController, engine: &FakeEngine, h: &Host, at: u64) {
    engine.emit_position(ms(at));
    c.drain_engine_events(h);
}

/// A 60 s song playing from its start, its take through `fx`.
fn playing(fx: Option<TrackFx>) -> (PlaybackController, Arc<FakeEngine>, Host) {
    let (mut c, engine, mut h) = controller(60_000);
    h.practice.timeline_duration_ms = 69_000;
    let mut take = (*h.practice.vocal_tracks[0]).clone();
    take.fx = fx;
    h.practice.vocal_tracks = vec![Arc::new(take)];
    c.toggle_play(&mut h);
    engine.calls().clear();
    (c, engine, h)
}

// Nothing stopped playback at the song's end: the clock ran on over silence,
// the time display reading "01:05.0 / 01:00.0".
#[test]
fn playback_ends_at_the_songs_end() {
    let (mut c, engine, mut h) = playing(None);
    runs_to(&mut c, &engine, &h, 59_990);
    assert_eq!(c.position(), ms(59_990));
    // Past the end the playhead rests there, and nothing rings on for long.
    runs_to(&mut c, &engine, &h, 60_100);
    assert_eq!(c.position(), ms(60_000));
    assert!(engine.calls().is_empty(), "a file may run on a little");
    runs_to(&mut c, &engine, &h, 61_000);
    assert_eq!(c.position(), ms(60_000));
    assert_eq!(*engine.calls(), ["pause", "seek:60000"]);
    // The engine reports the seek back, and stays paused.
    runs_to(&mut c, &engine, &h, 60_000);
    runs_to(&mut c, &engine, &h, 60_000);
    assert_eq!(*engine.calls(), ["pause", "seek:60000"]);
    assert_eq!(c.position(), ms(60_000));

    // Play from there, a moment later, plays the song over.
    c.set_ended_until(Instant::now());
    engine.calls().clear();
    c.toggle_play(&mut h);
    assert_eq!(*engine.calls(), ["seek:0", "play"]);
    runs_to(&mut c, &engine, &h, 0);
    assert_eq!(c.position(), Duration::ZERO);
    // From anywhere before the end it plays on from where it is.
    c.toggle_play(&mut h);
    runs_to(&mut c, &engine, &h, 30_000);
    engine.calls().clear();
    c.toggle_play(&mut h);
    assert_eq!(*engine.calls(), ["play"]);
}

// A press meant to pause at the last note comes a moment late as often as
// early, and started the song over.
#[test]
fn a_press_just_after_playback_ended_by_itself_does_not_play_the_song_over() {
    let (mut c, engine, mut h) = playing(None);
    let ends = |c: &mut PlaybackController| {
        let before = Instant::now();
        runs_to(c, &engine, &h, 60_100);
        assert_eq!(c.ended_until(), None, "not yet");
        runs_to(c, &engine, &h, 60_300);
        runs_to(c, &engine, &h, 60_000);
        let until = c.ended_until().expect("ended");
        assert!(until >= before + PRESS_AFTER_THE_END);
        assert!(until <= Instant::now() + PRESS_AFTER_THE_END);
        // However long the test takes.
        c.set_ended_until(Instant::now() + Duration::from_secs(3600));
        engine.calls().clear();
    };
    ends(&mut c);
    c.toggle_play(&mut h);
    c.toggle_play(&mut h);
    assert!(engine.calls().is_empty(), "{:?}", engine.calls());
    // Moved meanwhile, it plays from there.
    c.seek(&h, ms(30_000));
    runs_to(&mut c, &engine, &h, 30_000);
    c.toggle_play(&mut h);
    assert_eq!(*engine.calls(), ["seek:30000", "play"]);

    // The user's own pause at the end is no end by itself.
    runs_to(&mut c, &engine, &h, 60_100);
    c.toggle_play(&mut h);
    runs_to(&mut c, &engine, &h, 60_000);
    engine.calls().clear();
    c.toggle_play(&mut h);
    assert_eq!(*engine.calls(), ["seek:0", "play"]);
}

// A lyric line is timed by the playhead: where that marks no place in the
// song, each tap there put 0:00 over another line's time.
#[test]
fn the_playhead_marks_the_song_while_it_runs_or_rests_inside_it() {
    let (mut c, engine, mut h) = playing(None);
    runs_to(&mut c, &engine, &h, 0);
    let at = |c: &mut PlaybackController, h: &Host, to: u64| {
        c.set_position(ms(to));
        c.marks_the_song(h)
    };
    assert_eq!(
        [0, 1, 30_000, 59_999, 60_000, 65_000].map(|to| at(&mut c, &h, to)),
        [false, true, true, true, false, false],
        "paused"
    );
    engine.playing.add(true);
    runs_to(&mut c, &engine, &h, 0);
    assert!(c.marks_the_song(&h), "it plays from its start");
    // Just come to its end by itself, it still marks the last line there.
    runs_to(&mut c, &engine, &h, 60_100);
    engine.playing.add(false);
    runs_to(&mut c, &engine, &h, 60_300);
    runs_to(&mut c, &engine, &h, 60_000);
    c.set_ended_until(Instant::now() + Duration::from_secs(3600));
    assert!(c.marks_the_song(&h));
    c.set_ended_until(Instant::now());
    assert!(!c.marks_the_song(&h));
    // A clip of unknown length may run on past what is known of it.
    let known = Arc::clone(&h.practice.vocal_tracks[0]);
    let mut unknown = (*known).clone();
    unknown.clips[0].duration_ms = 0;
    h.practice.vocal_tracks = vec![Arc::new(unknown)];
    assert!(c.marks_the_song(&h));

    // Nothing to play: no place in it, but for a take recording.
    h.practice.vocal_tracks.clear();
    assert!(!at(&mut c, &h, 30_000));
    h.recording = true;
    assert!(at(&mut c, &h, 0));
}

// A second is most of a short exercise: its Play was dead for as long after
// each end.
#[test]
fn a_short_song_can_be_played_again_sooner() {
    let (mut c, engine, mut h) = controller(800);
    h.practice.timeline_duration_ms = 10_000;
    c.toggle_play(&mut h);
    runs_to(&mut c, &engine, &h, 810);
    let before = Instant::now();
    runs_to(&mut c, &engine, &h, 1_100);
    let until = c.ended_until().expect("ended");
    assert!(until >= before + ms(160) && until <= Instant::now() + ms(160));
}

// Paused while the effects ring, the engine stayed where it had run on to,
// and Play went on from there: over the start of a clip added at the song's
// end meanwhile.
#[test]
fn a_pause_while_the_effects_ring_takes_the_engine_back_to_the_playhead() {
    let mut fx = TrackFx::flat();
    fx.reverb_on = true;
    let (mut c, engine, mut h) = playing(Some(fx));
    runs_to(&mut c, &engine, &h, 61_000);
    assert!(engine.calls().is_empty(), "it rings");
    c.toggle_play(&mut h);
    assert_eq!(*engine.calls(), ["pause", "seek:60000"]);
    runs_to(&mut c, &engine, &h, 60_000);
    assert_eq!(c.position(), ms(60_000));
    // Before the end a pause leaves it where it is.
    c.toggle_play(&mut h);
    runs_to(&mut c, &engine, &h, 0);
    runs_to(&mut c, &engine, &h, 30_000);
    engine.calls().clear();
    c.toggle_play(&mut h);
    assert_eq!(*engine.calls(), ["pause"]);
}

// A position read before the user's click had moved the engine, and handled
// after it, ended playback and took the playhead back to the song's end.
#[test]
fn a_position_from_before_a_click_does_not_end_playback() {
    let (mut c, engine, h) = playing(None);
    runs_to(&mut c, &engine, &h, 60_200);
    engine.emit_position(ms(60_300));
    c.seek(&h, ms(10_000));
    runs_to(&mut c, &engine, &h, 10_000);
    assert_eq!(*engine.calls(), ["seek:10000"]);
    assert_eq!(c.position(), ms(10_000));
    runs_to(&mut c, &engine, &h, 10_016);
    assert_eq!(c.position(), ms(10_016), "and plays on");
}

#[test]
fn the_effects_ring_out_before_playback_ends() {
    let mut fx = TrackFx::flat();
    fx.reverb_on = true;
    fx.reverb.room_size = 0.5;
    let tail = u64::try_from(fx.reverb.tail_ms() as i64).unwrap();
    assert!(tail > 1000, "a medium room: {tail} ms");
    let (mut c, engine, h) = playing(Some(fx.clone()));
    runs_to(&mut c, &engine, &h, 60_000 + tail);
    assert_eq!(c.position(), ms(60_000), "it rests at the end meanwhile");
    assert!(engine.calls().is_empty(), "the room still rings");
    runs_to(&mut c, &engine, &h, 60_000 + tail + 300);
    assert_eq!(*engine.calls(), ["pause", "seek:60000"]);

    // A room made larger while it rings is not cut at what it was.
    let (mut c, engine, mut h) = playing(Some(fx.clone()));
    runs_to(&mut c, &engine, &h, 60_100);
    fx.reverb.room_size = 0.8;
    let larger = u64::try_from(fx.reverb.tail_ms() as i64).unwrap();
    assert!(larger > tail + 1000, "{larger} ms");
    let mut take = (*h.practice.vocal_tracks[0]).clone();
    take.fx = Some(fx);
    h.practice.vocal_tracks = vec![Arc::new(take)];
    runs_to(&mut c, &engine, &h, 60_000 + tail + 300);
    assert!(engine.calls().is_empty(), "the larger room still rings");
    runs_to(&mut c, &engine, &h, 60_000 + larger + 300);
    assert_eq!(*engine.calls(), ["pause", "seek:60000"]);
}

// A delay at its limits kept the playhead still and the button on Pause for
// 204 s after the song's end.
#[test]
fn playback_waits_only_so_long_for_the_effects() {
    let mut fx = TrackFx::flat();
    fx.delay_on = true;
    fx.delay.time_ms = 1500.0;
    fx.delay.feedback = 0.95;
    fx.delay.mix = 0.5;
    assert!(fx.delay.tail_ms() > 200_000.0);
    let (mut c, engine, h) = playing(Some(fx));
    runs_to(&mut c, &engine, &h, 69_900);
    assert!(engine.calls().is_empty(), "its first echoes are heard");
    runs_to(&mut c, &engine, &h, 70_000);
    assert_eq!(*engine.calls(), ["pause", "seek:60000"]);
}

#[test]
fn the_songs_end_is_that_of_what_the_page_plays() {
    let at = DateTime::local_ymd(2026, 1, 1);
    let backing = |kind, ms| {
        Some(Arc::new(
            AudioTrack::new("b", kind, "Backing", at).with_audio("/pool/b.wav", 0, ms, Vec::new()),
        ))
    };
    let (mut c, engine, mut h) = playing(None);
    h.practice.accompaniment = backing(AudioTrackKind::Accompaniment, 90_000);
    h.practice.reference = backing(AudioTrackKind::Reference, 120_000);
    runs_to(&mut c, &engine, &h, 80_000);
    assert_eq!(c.position(), ms(80_000), "the Accompaniment plays on");
    // The Original in use: it plays on past the Accompaniment.
    h.original = true;
    runs_to(&mut c, &engine, &h, 100_000);
    assert_eq!(c.position(), ms(100_000));
    // Back to the Accompaniment, over by now: the playhead stays, and
    // playback ends.
    h.original = false;
    runs_to(&mut c, &engine, &h, 100_020);
    runs_to(&mut c, &engine, &h, 100_400);
    assert_eq!(*engine.calls(), ["pause", "seek:100000"]);
    assert_eq!(c.position(), ms(100_000));
}

#[test]
fn a_loop_a_take_and_a_clip_of_unknown_length_do_not_end_at_the_songs_end() {
    // The loop: the engine goes round it.
    let (mut c, engine, mut h) = playing(None);
    c.ensure_loop_range(&h);
    c.toggle_loop(&h);
    engine.calls().clear();
    runs_to(&mut c, &engine, &h, 62_000);
    assert_eq!(c.position(), ms(62_000));
    assert!(engine.calls().is_empty());
    c.toggle_loop(&h);
    // A take: the mic runs on, and its clock has the playhead.
    engine.calls().clear();
    h.recording = true;
    c.set_recording_position(&h, ms(75_000));
    runs_to(&mut c, &engine, &h, 75_000);
    assert_eq!(c.position(), ms(75_000));
    h.recording = false;
    h.starting = true;
    runs_to(&mut c, &engine, &h, 75_000);
    assert!(engine.calls().is_empty(), "nor one arming");
    h.starting = false;
    // A clip whose length was never recorded plays to its file's end.
    let take = (*h.practice.vocal_tracks[0]).clone();
    h.practice.vocal_tracks = vec![Arc::new(take.with_audio("/pool/a.wav", 0, 0, Vec::new()))];
    runs_to(&mut c, &engine, &h, 80_000);
    assert_eq!(c.position(), ms(80_000));
    assert!(engine.calls().is_empty());
    // And Play goes on from a pause in it, past the end of the other clips:
    // it played the song over.
    let at = DateTime::local_ymd(2026, 1, 1);
    h.practice.vocal_tracks.push(Arc::new(
        AudioTrack::new("t2", AudioTrackKind::Vocal, "Take 2", at).with_audio(
            "/pool/b.wav",
            0,
            10_000,
            Vec::new(),
        ),
    ));
    c.toggle_play(&mut h);
    engine.calls().clear();
    c.toggle_play(&mut h);
    assert_eq!(*engine.calls(), ["play"]);
}

// A playhead put past the end goes there: a take is recorded from it, and
// audio pasted at it.
#[test]
fn a_playhead_put_past_the_songs_end_goes_there() {
    let (mut c, engine, mut h) = playing(None);
    c.toggle_play(&mut h);
    c.seek(&h, ms(65_000));
    runs_to(&mut c, &engine, &h, 65_000);
    assert_eq!(c.position(), ms(65_000));
    // Put there while it plays, with nothing to hear (a seek empties the
    // effects): it stops there, whatever could ring.
    let mut take = (*h.practice.vocal_tracks[0]).clone();
    let mut fx = TrackFx::flat();
    fx.reverb_on = true;
    take.fx = Some(fx);
    h.practice.vocal_tracks = vec![Arc::new(take)];
    c.seek(&h, ms(30_000));
    runs_to(&mut c, &engine, &h, 30_000);
    c.toggle_play(&mut h);
    c.seek(&h, ms(65_000));
    engine.calls().clear();
    runs_to(&mut c, &engine, &h, 65_000);
    runs_to(&mut c, &engine, &h, 65_000);
    assert_eq!(*engine.calls(), ["pause", "seek:65000"]);
    assert_eq!(c.position(), ms(65_000));
}

// The default loop ran on over another interpretation's longer take, silent
// here.
#[test]
fn the_default_loop_ends_with_what_plays_and_a_loop_past_it_stays() {
    use vocara_model::models::take_version::TakeVersion;

    let (mut c, _engine, mut h) = controller(60_000);
    let at = DateTime::local_ymd(2026, 1, 1);
    h.practice.versions = vec![
        Arc::new(TakeVersion::new("v1", "One", at)),
        Arc::new(TakeVersion::new("v2", "Two", at)),
    ];
    let take = |id: &str, version: &str, ms: i64| {
        let mut t = AudioTrack::new(id, AudioTrackKind::Vocal, id, at).with_audio(
            "/pool/a.wav",
            0,
            ms,
            Vec::new(),
        );
        t.version_id = Some(version.into());
        Arc::new(t)
    };
    h.practice.vocal_tracks = vec![take("t1", "v1", 60_000), take("t2", "v2", 90_000)];
    h.practice.active_version_id = Some("v1".into());
    c.ensure_loop_range(&h);
    assert_eq!((c.loop_start_ms(), c.loop_end_ms()), (0, 60_000));
    h.practice.active_version_id = Some("v2".into());
    c.ensure_loop_range(&h);
    assert_eq!((c.loop_start_ms(), c.loop_end_ms()), (0, 90_000));
    // One dragged into the longer take's last part is there still after a
    // look at the other interpretation.
    c.set_loop_start(&h, 70_000);
    c.set_loop_end(&h, 80_000);
    h.practice.active_version_id = Some("v1".into());
    c.ensure_loop_range(&h);
    h.practice.active_version_id = Some("v2".into());
    c.ensure_loop_range(&h);
    assert_eq!((c.loop_start_ms(), c.loop_end_ms()), (70_000, 80_000));
}
