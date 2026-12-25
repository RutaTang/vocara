//! Transport, seek, loop/cycle region, the master-clock playhead, and
//! timeline zoom / viewport pan / follow-cursor for the song detail screen
//! (port of `ui/song_practice_detail/view_model/playback_controller.dart`).
//!
//! # How the view model drives it
//!
//! Dart's controller held closures onto the view model: the live practice,
//! whether a take is recording or holds its start, whether the engine opened,
//! and the toast. Here they are a [`PlaybackHost`] the view model hands each
//! call; it is read at the moment of the call, as the closures were.
//!
//! Dart's three notification channels become what the widgets compare
//! between builds:
//!
//! - [`PlaybackController::revision`]: the controller's own
//!   `notifyListeners` (the playing flag, the loop toggle);
//! - [`PlaybackController::viewport_revision`]: the `viewport` listenable,
//!   for changes to the timeline VIEW alone (pan, zoom, follow on/off and
//!   page-flips, loop-edge drags, the extent stepping on under a take),
//!   which do not bump `revision`: they arrive at trackpad, drag or playhead
//!   rate, and only the timeline and the transport's zoom, follow and loop
//!   controls read that state;
//! - [`PlaybackController::position`]: the `position` notifier, the
//!   playhead.
//!
//! Every method returns at once: the engine's transport calls do (only its
//! `sync` blocks, and that is the mixer's).
//!
//! # The engine's streams
//!
//! The engine's position and playing streams are subscribed at construction,
//! as Dart listened in its constructor, so no event added after it is lost.
//! Dart's listeners ran from the event loop after the engine added an event;
//! here [`PlaybackController::drain_engine_events`] runs them, in order. The
//! screen calls it on each frame tick while the page is open and after any
//! message that moved the transport; a test calls it where Dart pumped the
//! event queue.

#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc::error::TryRecvError;
use vocara_model::models::song_practice::SongPractice;
use vocara_model::util::dart_num::{clamp_f64, clamp_i64, pow_f64, round_to_i64};
use vocara_services::playback_engine::{PlaybackEngine, Subscription};

/// What the transport reads from the view model that owns it (Dart's
/// constructor closures).
pub trait PlaybackHost {
    /// The live practice model (timeline/content extents for clamping).
    fn practice(&self) -> Option<&SongPractice>;

    /// Whether a take is being recorded: the position stream must yield to
    /// the recording clock then, or the playhead fights the record tick.
    fn is_recording(&self) -> bool;

    /// Whether a take arming has taken its start position: the mic, once
    /// ready, seeks the backing back there, so a transport move then was
    /// accepted and silently undone, the take landing where it began.
    /// Earlier in REC (the permission prompt, the empty take's save) a move
    /// still sets where the take starts. Only the transport moves check it:
    /// the position stream and the loop wrap follow the engine until the take
    /// runs. Never, by default.
    fn take_holds_start(&self) -> bool {
        false
    }

    /// Whether the Original is the backing in use, not the Accompaniment
    /// (the mixer's `play_reference`): which of them the song's end goes by.
    /// Not by default.
    fn plays_original(&self) -> bool {
        false
    }

    /// Whether the native engine opened. One that failed (no output device
    /// when the song opened) plays nothing and never opens by itself. Always,
    /// by default.
    fn engine_available(&self) -> bool {
        true
    }

    /// Shows a toast. Dart's was optional; none by default.
    fn toast(&mut self, _message: &str) {}
}

/// Most zoomed in: a 1-second window.
const VIEW_MIN_MS: i64 = 1000;

/// How far past the record head the extent reaches while a take runs on
/// beyond the timeline's end — a page at a time, so a fit-all view rescales
/// every few seconds rather than on every record tick.
const RECORD_REACH_STEP_MS: i64 = 10_000;

/// The longest playback waits past the song's end for the effects to ring
/// out: a delay at its limits echoes on for minutes, long too faint to hear,
/// the playhead still and the button on Pause.
const LONGEST_RING_MS: i64 = 10_000;

/// How long after playback ended by itself a press of Play or Space is still
/// taken for the one it was meant as, aimed at the song's last moment; at
/// most a fifth of the song, so that a short one can be played again at once.
const PRESS_AFTER_THE_END: Duration = Duration::from_secs(1);

/// A whole-millisecond `Duration` (`Duration(milliseconds: ms)`); the loop
/// edges it is made from are never negative.
fn millis(ms: i64) -> Duration {
    Duration::from_millis(u64::try_from(ms).unwrap_or(0))
}

/// `Duration.inMilliseconds`: whole milliseconds, truncated.
fn in_milliseconds(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

/// The song played to its end, its last effects still ringing on: the
/// playhead rests while they do, and playback ends once they have
/// ([`PlaybackController::run_out`]).
#[derive(Debug, Clone, Copy)]
struct Ending {
    /// Where the playhead rests: the song's end, or where it was put past it.
    at: Duration,
    /// Whether playback ran there, so the effects still hold some of it. A
    /// seek empties them: put past the end, there is nothing to wait for.
    ran: bool,
}

/// The pointer holds something of the timeline (a clip, a note's range, a
/// loop edge), and the view with it ([`PlaybackController::hold_view`]).
#[derive(Debug, Clone, Copy)]
struct ViewHold {
    /// Where the playhead was when it took hold: how far the extent reaches
    /// while a take runs past the timeline's end.
    head: Duration,
    /// Whether the view would have paged on since.
    owed: bool,
}

/// Transport, seek, loop/cycle region, the master-clock playhead, and
/// timeline zoom / viewport pan / follow-cursor for the song detail screen.
/// Owns the engine's position/playing stream subscriptions; does NOT own the
/// engine itself (the view model creates, attaches and disposes it).
pub struct PlaybackController {
    engine: Arc<dyn PlaybackEngine>,
    position_events: Option<Subscription<Duration>>,
    playing_events: Option<Subscription<bool>>,

    /// Master-clock playhead position. Drives the playhead overlay only.
    position: Duration,

    is_playing: bool,

    /// Set once playback has run past the song's end, until it is back
    /// before it.
    ending: Option<Ending>,

    /// Where a seek of this controller's last put the engine, until the
    /// engine reports it: a playhead put past the song's end goes there,
    /// where one that runs there stops at the end.
    put: Option<Duration>,

    /// Set when playback ends by itself, until it plays or is moved: until
    /// when a press is still meant for the end
    /// ([`PlaybackController::ended_until`]).
    ended_until: Option<Instant>,

    /// Set in [`PlaybackController::dispose`]. Guards the notifications and
    /// stream deliveries that can race the tear-down.
    disposed: bool,

    revision: u64,
    viewport_revision: u64,

    /// Counts the user's own transport presses (see
    /// [`PlaybackController::transport_moves`]).
    transport_moves: u64,

    loop_enabled: bool,
    loop_start_ms: i64,
    loop_end_ms: i64,

    /// Whether the loop's end is still the default — the end of the content —
    /// rather than an edge the user dragged. A default end follows the content
    /// as it grows: a new practice opens on the 20 s placeholder timeline, and
    /// the first import or take left the region (and every loop pass) stuck on
    /// those 20 seconds of a three-minute song. Cleared when the user drags the
    /// end handle short of the content's end, set again when they drag it back
    /// to it; a dragged start leaves the end the default. Transient, like the
    /// region itself (neither is saved), so a reopen starts from the default.
    loop_end_follows_content: bool,

    /// Whether the practice had audio at the loop's last fit
    /// ([`PlaybackController::ensure_loop_range`]): the last of it deleted,
    /// the loop has nothing left to loop.
    loop_had_audio: bool,

    // The timeline extent (the full arrangement, persisted) is the "fit all"
    // view. The zoom narrows the *visible* span — anchored at the start —
    // down to a 1-second window, so the grid can refine to one line per
    // second. The view span is transient (not persisted); it resets to
    // fit-all on reopen.
    /// 0 = fit all (the whole extent).
    view_span_ms: i64,

    /// Left edge of the visible window (ms).
    view_start_ms: i64,

    follow_cursor: bool,

    /// Set while the pointer holds something of the timeline.
    view_hold: Option<ViewHold>,
}

impl fmt::Debug for PlaybackController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlaybackController")
            .field("position", &self.position)
            .field("is_playing", &self.is_playing)
            .field("loop_enabled", &self.loop_enabled)
            .field("loop_start_ms", &self.loop_start_ms)
            .field("loop_end_ms", &self.loop_end_ms)
            .field("view_span_ms", &self.view_span_ms)
            .field("view_start_ms", &self.view_start_ms)
            .field("follow_cursor", &self.follow_cursor)
            .finish_non_exhaustive()
    }
}

impl PlaybackController {
    /// What Play and Monitor say on an engine that failed to open: both did
    /// nothing at all, and Monitor even showed itself on. The app calls
    /// what is open a practice (it said "reopen this song").
    pub const NO_DEVICE_MESSAGE: &'static str =
        "No audio device is available. Connect one, then reopen this practice.";

    /// Shortest allowed loop span — also the "too close to a clip edge" guard
    /// the view model's split action reuses.
    pub const MIN_LOOP_MS: i64 = 150;

    /// The transport over `engine`, listening to its playing and position
    /// streams from now on.
    pub fn new(engine: Arc<dyn PlaybackEngine>) -> PlaybackController {
        let playing_events = Some(engine.playing());
        let position_events = Some(engine.position());
        PlaybackController {
            engine,
            position_events,
            playing_events,
            position: Duration::ZERO,
            is_playing: false,
            ending: None,
            put: None,
            ended_until: None,
            disposed: false,
            revision: 0,
            viewport_revision: 0,
            transport_moves: 0,
            loop_enabled: false,
            loop_start_ms: 0,
            loop_end_ms: 0,
            loop_end_follows_content: true,
            loop_had_audio: false,
            view_span_ms: 0,
            view_start_ms: 0,
            follow_cursor: true,
            view_hold: None,
        }
    }

    /// The engine, for sibling controllers' transport primitives (recording
    /// seeks/plays/pauses and disables the loop wrap through the SAME
    /// instance). Ownership (creation, settings attach, disposal) stays with
    /// the view model.
    pub fn engine(&self) -> &Arc<dyn PlaybackEngine> {
        &self.engine
    }

    /// Bumped on every notification of this controller (Dart's
    /// `notifyListeners`); never after [`PlaybackController::dispose`].
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Bumped on every change to the timeline view alone (Dart's `viewport`
    /// listenable); see the module doc.
    pub fn viewport_revision(&self) -> u64 {
        self.viewport_revision
    }

    fn notify(&mut self) {
        if self.disposed {
            return;
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// The viewport notifier's `changed`: guarded like the controller's own
    /// notifications, since a position event can race the tear-down.
    fn viewport_changed(&mut self) {
        if !self.disposed {
            self.viewport_revision = self.viewport_revision.wrapping_add(1);
        }
    }

    /// Master-clock playhead position. Drives the playhead overlay only.
    pub fn position(&self) -> Duration {
        self.position
    }

    /// Writes the playhead (Dart's `position.value = ...`): no follow, no
    /// engine call.
    pub fn set_position(&mut self, position: Duration) {
        self.position = position;
    }

    pub fn is_playing(&self) -> bool {
        self.is_playing
    }

    /// Delivers the engine's playing and position events added since the
    /// last call, in order (Dart's stream listeners): the playing flag
    /// notifies; a position moves the playhead and follows it — except while
    /// recording, when the playhead follows the recording clock instead (the
    /// recording controller's level tick writes it through
    /// [`PlaybackController::set_recording_position`]). A position past the
    /// song's end ends playback ([`PlaybackController::run_out`]). Returns
    /// whether any event arrived. After [`PlaybackController::dispose`] nothing is
    /// delivered.
    pub fn drain_engine_events(&mut self, host: &dyn PlaybackHost) -> bool {
        let playing = drain(&mut self.playing_events);
        let positions = drain(&mut self.position_events);
        let any = !playing.is_empty() || !positions.is_empty();
        for p in playing {
            self.is_playing = p;
            self.notify();
        }
        for d in positions {
            // Before it, the engine had not made this controller's last seek.
            let landed = self.put == Some(d);
            if landed {
                self.put = None;
            }
            if host.is_recording() {
                self.ending = None;
            } else {
                self.position = self.run_out(host, d, landed);
                self.maybe_follow_cursor(host, in_milliseconds(self.position));
            }
        }
        any
    }

    /// Where the playhead goes for the engine's position `d` (`landed`: where
    /// a seek of this controller's put it), ending playback at the song's end.
    /// The engine's clock runs on for as long as it plays: nothing stopped it
    /// there, and the time display read "01:05.0 / 01:00.0" over silence.
    ///
    /// Past the end of the last clip played ([`SongPractice::played_end_ms`])
    /// the playhead rests there while the effects ring on
    /// ([`SongPractice::played_tail_ms`], as it is now: a reverb can be raised
    /// meanwhile), at most [`LONGEST_RING_MS`]. Then playback pauses, and the
    /// engine's clock is taken back to where the playhead rests. A playhead
    /// put past the end, to record or paste there, rests where it was put.
    ///
    /// Playback does not end while the loop is on (the engine goes round it)
    /// or a take arms, nor with a clip whose length is not known; nor by a
    /// position from before a seek still to land, which took the playhead
    /// back to the end from where the user had just put it.
    fn run_out(&mut self, host: &dyn PlaybackHost, d: Duration, landed: bool) -> Duration {
        if landed || self.put.is_some() {
            self.ending = None;
        }
        let tail = Self::tail(host)
            .filter(|_| self.put.is_none() && !self.loop_enabled && !host.take_holds_start());
        let end = Self::song_end(host).filter(|end| d > *end || landed && d == *end);
        let (Some(tail), Some(end)) = (tail, end) else {
            self.ending = None;
            return d;
        };
        let at = if landed { d } else { end.max(self.position) };
        let ending = *self.ending.get_or_insert(Ending { at, ran: !landed });
        let rings = if ending.ran { tail } else { Duration::ZERO };
        if d >= ending.at + rings && self.engine.is_playing() {
            self.engine.pause();
            self.engine.seek(ending.at);
            self.ended_until = Some(Instant::now() + PRESS_AFTER_THE_END.min(end / 5));
        }
        ending.at
    }

    /// How long playback waits past the song's end for the effects; none with
    /// no practice, or while the end is not known
    /// ([`SongPractice::played_tail_ms`]).
    fn tail(host: &dyn PlaybackHost) -> Option<Duration> {
        host.practice()
            .and_then(|p| p.played_tail_ms(host.plays_original()))
            .map(|ms| millis(ms.min(LONGEST_RING_MS)))
    }

    /// Where the last clip played ends; none with no practice.
    fn song_end(host: &dyn PlaybackHost) -> Option<Duration> {
        host.practice()
            .map(|p| millis(p.played_end_ms(host.plays_original())))
    }

    // --- Transport -----------------------------------------------------------

    /// Whether a take holds the transport: in flight, or about to be.
    fn take_holds_transport(host: &dyn PlaybackHost) -> bool {
        host.is_recording() || host.take_holds_start()
    }

    /// Counts the user's own transport presses — Play/Pause, a seek, Stop —
    /// so code that paused playback for its own work can tell whether the
    /// user moved the transport meanwhile. The engine's position is no test
    /// for it: a render already under way when it paused still lands one
    /// buffer later.
    pub fn transport_moves(&self) -> u64 {
        self.transport_moves
    }

    /// Until when a press is still meant for the end playback just came to by
    /// itself, if it has: a Space for the last line, or to pause, comes a
    /// moment late as often as early.
    pub fn ended_until(&self) -> Option<Instant> {
        self.ended_until
    }

    /// Whether the playhead marks a place in the song, for a lyric line to be
    /// timed by: it runs (the song plays, or a take records), has just come
    /// to the song's end by itself ([`PlaybackController::ended_until`]), or
    /// is paused inside the song. Stopped at the start or past the last clip,
    /// or with nothing to play at all, it marks none: no line is sung there,
    /// and a tap took 0:00 for the time of one line after another.
    pub fn marks_the_song(&self, host: &dyn PlaybackHost) -> bool {
        if host.is_recording() {
            return true;
        }
        let original = host.plays_original();
        if !host.practice().is_some_and(|p| p.plays_anything(original)) {
            return false;
        }
        // The end is not known with a clip of unknown length.
        let inside = !self.position.is_zero()
            && (Self::tail(host).is_none()
                || Self::song_end(host).is_some_and(|end| self.position < end));
        inside || self.is_playing || self.ended_until.is_some_and(|until| Instant::now() < until)
    }

    /// Puts off the moment [`PlaybackController::ended_until`] gives, for a
    /// test to be before it or past it however long it takes itself.
    #[cfg(test)]
    pub(crate) fn set_ended_until(&mut self, until: Instant) {
        assert!(self.ended_until.is_some(), "playback has not ended");
        self.ended_until = Some(until);
    }

    /// Plays or pauses: the Play button and Space. A press within
    /// [`PRESS_AFTER_THE_END`] of the end playback came to by itself was
    /// meant to pause it, and does nothing: it started the song over.
    pub fn toggle_play(&mut self, host: &mut dyn PlaybackHost) {
        self.transport_moves += 1;
        if self.engine.is_playing() {
            self.engine.pause();
            // Paused while the effects ring, the engine is past where the
            // playhead rests, and Play went on from there: over the start of
            // what was put after the song's end meanwhile.
            if let Some(ending) = self.ending.take() {
                self.engine.seek(ending.at);
            }
        } else if !host.engine_available() {
            host.toast(Self::NO_DEVICE_MESSAGE);
        } else {
            // From the song's end (where the last play left it) or past it
            // there is nothing to hear: play it over, as a player does. Not
            // where the end is not known (a clip of unknown length).
            let over = !self.loop_enabled
                && !Self::take_holds_transport(host)
                && Self::tail(host).is_some()
                && Self::song_end(host).is_some_and(|end| !end.is_zero() && self.position >= end);
            if over {
                if self.ended_until.is_some_and(|until| Instant::now() < until) {
                    return;
                }
                self.put_playhead(Duration::ZERO);
            }
            self.ended_until = None;
            self.engine.play();
        }
    }

    /// Seeks the engine to `to`, which reports it back as the playhead's
    /// place.
    fn put_playhead(&mut self, to: Duration) {
        self.put = Some(to);
        self.ended_until = None;
        self.engine.seek(to);
    }

    /// Moves the backing. Ignored while a take is in flight: the take is
    /// placed on a straight timeline from where it started, so a ruler click,
    /// lyric tap or analysis scrub that jumped the backing mid-take would
    /// leave everything sung after the jump against the wrong part of the
    /// song. (The recording controller drives its own seeks through
    /// [`PlaybackController::engine`] directly.)
    pub fn seek(&mut self, host: &dyn PlaybackHost, to: Duration) {
        if Self::take_holds_transport(host) {
            return;
        }
        self.transport_moves += 1;
        self.put_playhead(to);
    }

    /// The recording clock's playhead write. While a take is armed the
    /// engine's position stream is ignored (the record tick owns the
    /// playhead), so the viewport has to be followed from here — otherwise
    /// auto-scroll silently stops exactly when it matters most, and the record
    /// head (and the live waveform being drawn under it) runs off the right
    /// edge of the window.
    pub fn set_recording_position(&mut self, host: &dyn PlaybackHost, to: Duration) {
        let extent = self.extent_ms(host);
        self.position = to;
        // Past the timeline's end the extent steps on with the head (see
        // [`PlaybackController::extent_ms`]): the timeline re-lays itself out
        // over it, follow or not.
        if self.extent_ms(host) != extent {
            self.viewport_changed();
        }
        self.maybe_follow_cursor(host, in_milliseconds(to));
    }

    /// Stops playback and returns the playhead to the start of the play
    /// range: the loop's start while it loops, else the song's. (The region
    /// stays set with Loop off, and Stop went back to its start there too,
    /// mid-song.) A no-op while a take is in flight (pausing and rewinding
    /// the backing under a still-rolling mic would misalign the take); the
    /// transport bar routes its Stop to the recording instead.
    pub fn stop(&mut self, host: &dyn PlaybackHost) {
        if Self::take_holds_transport(host) {
            return;
        }
        self.transport_moves += 1;
        self.engine.pause();
        let start = if self.loop_enabled {
            self.loop_start_ms
        } else {
            0
        };
        self.put_playhead(millis(start));
    }

    // --- Loop / cycle region ------------------------------------------------

    pub fn loop_enabled(&self) -> bool {
        self.loop_enabled
    }

    /// Pushes the loop region to the engine. A take disables the engine's
    /// wrap (the recording plays freely from its start), and every push here —
    /// a save's [`PlaybackController::ensure_loop_range`], a loop toggle or
    /// handle drag mid-take — must keep it disabled, or the backing would
    /// jump back at loop end while the mic keeps recording straight on. The
    /// region itself still updates, and `ensure_loop_range` re-arms the wrap
    /// once the take stops.
    fn push_loop(&self, host: &dyn PlaybackHost) {
        self.engine.set_loop(
            self.loop_enabled && !host.is_recording(),
            self.loop_start_ms,
            self.loop_end_ms,
        );
    }

    pub fn loop_start_ms(&self) -> i64 {
        self.loop_start_ms
    }

    pub fn loop_end_ms(&self) -> i64 {
        self.loop_end_ms
    }

    pub fn has_loop(&self) -> bool {
        self.loop_end_ms > self.loop_start_ms
    }

    /// The timeline length the view pans and zooms over: the practice's, or —
    /// while a take runs past its end — reaching past the record head.
    pub fn extent_ms(&self, host: &dyn PlaybackHost) -> i64 {
        let mut c = host.practice().map_or(0, |p| p.timeline_duration_ms);
        // The timeline only grows when a save sees the take, and nothing saves
        // mid-take: a take running past its end (an a cappella first take on
        // the default timeline, singing on past the backing) ran the record
        // head and its forming waveform off the window, with nowhere to scroll
        // after them. While recording, the position is the record head.
        if host.is_recording() {
            let head = in_milliseconds(self.view_hold.map_or(self.position, |hold| hold.head));
            if head > c {
                c = (head / RECORD_REACH_STEP_MS + 1) * RECORD_REACH_STEP_MS;
            }
        }
        if c < VIEW_MIN_MS {
            VIEW_MIN_MS
        } else {
            c
        }
    }

    /// The visible timeline span in ms — between a 1-second window and
    /// fit-all.
    pub fn view_span_ms(&self, host: &dyn PlaybackHost) -> i64 {
        let ext = self.extent_ms(host);
        let span = if self.view_span_ms <= 0 {
            ext
        } else {
            self.view_span_ms
        };
        clamp_i64(span, VIEW_MIN_MS, ext)
    }

    /// Current zoom as a slider value in [0,1]: 0 = fully zoomed out (fit
    /// all), 1 = fully zoomed in (1-second window).
    pub fn timeline_zoom(&self, host: &dyn PlaybackHost) -> f64 {
        let (lo, hi) = (VIEW_MIN_MS, self.extent_ms(host));
        if hi <= lo {
            return 0.0;
        }
        let span = self.view_span_ms(host) as f64;
        clamp_f64(
            1.0 - (span / lo as f64).ln() / (hi as f64 / lo as f64).ln(),
            0.0,
            1.0,
        )
    }

    /// Sets the zoom from the slider live (transient view state).
    pub fn set_timeline_zoom_live(&mut self, host: &dyn PlaybackHost, value: f64) {
        let (lo, hi) = (VIEW_MIN_MS, self.extent_ms(host));
        if hi <= lo {
            return;
        }
        let t = clamp_f64(value, 0.0, 1.0);
        let span = clamp_i64(
            round_to_i64(lo as f64 * pow_f64(hi as f64 / lo as f64, 1.0 - t)),
            lo,
            hi,
        );
        if !self.set_view_span(host, span) {
            return;
        }
        self.recenter_view_on_playhead(host);
        self.viewport_changed();
    }

    /// Puts the visible span at `span`: whether it changed. A span that
    /// shows the whole timeline is fit-all (0), the view every page opens
    /// in, which keeps showing the whole timeline as it grows (a take
    /// recorded past the end, a longer import). Kept as the length the
    /// timeline had, a double click on the zoom slider, a zoom out to its
    /// end or a wheel out past it showed only that much once the timeline
    /// grew, and the slider no longer read 0.
    fn set_view_span(&mut self, host: &dyn PlaybackHost, span: i64) -> bool {
        let span = if span >= self.extent_ms(host) {
            0
        } else {
            span
        };
        if span == self.view_span_ms {
            return false;
        }
        self.view_span_ms = span;
        true
    }

    /// Back to fit-all (0) when the visible span set by a zoom covers the
    /// whole timeline: the timeline shrank under it (a take deleted, a
    /// take recorded past the end and discarded). Showing the whole
    /// timeline with the slider at 0, the span was still kept, and once the
    /// timeline grew again (a take run past the end) only that much showed,
    /// with nothing to tell the user to zoom out. The view model asks after
    /// every change.
    pub fn fit_if_whole(&mut self, host: &dyn PlaybackHost) {
        if self.view_span_ms > 0 && self.view_span_ms >= self.extent_ms(host) {
            self.view_span_ms = 0;
        }
    }

    /// The slider's release: the zoom is transient, so there is nothing to
    /// persist.
    pub fn commit_timeline_zoom(&mut self) {}

    /// Nudges the zoom by `factor` (>1 zooms out / widens, <1 zooms in), for
    /// the slider's end icons.
    pub fn zoom_timeline(&mut self, host: &dyn PlaybackHost, factor: f64) {
        let span = clamp_i64(
            round_to_i64(self.view_span_ms(host) as f64 * factor),
            VIEW_MIN_MS,
            self.extent_ms(host),
        );
        if !self.set_view_span(host, span) {
            return;
        }
        self.recenter_view_on_playhead(host);
        self.viewport_changed();
    }

    /// Zooms by `factor`, as [`zoom_timeline`](Self::zoom_timeline) does,
    /// keeping the time `anchor` across the visible window (0 its left
    /// edge, 1 its right: the pointer's under Cmd+wheel) where it is. A view
    /// placed so is a manual one: follow turns off, as a pan's does.
    pub fn zoom_timeline_at(&mut self, host: &dyn PlaybackHost, factor: f64, anchor: f64) {
        let span = self.view_span_ms(host);
        let next = clamp_i64(
            round_to_i64(span as f64 * factor),
            VIEW_MIN_MS,
            self.extent_ms(host),
        );
        let anchor = clamp_f64(anchor, 0.0, 1.0);
        let at = self.view_start_ms(host) as f64 + anchor * span as f64;
        if !self.set_view_span(host, next) {
            return;
        }
        let max_start = self.max_view_start(host);
        self.view_start_ms = clamp_i64(round_to_i64(at - anchor * next as f64), 0, max_start);
        self.follow_cursor = false;
        self.viewport_changed();
    }

    // --- Viewport pan / follow -----------------------------------------------

    /// The left edge of the visible window, clamped so it never scrolls past
    /// the extent. 0 when fit-all.
    pub fn view_start_ms(&self, host: &dyn PlaybackHost) -> i64 {
        let max_start = self.max_view_start(host);
        clamp_i64(self.view_start_ms, 0, max_start)
    }

    /// `(extent - viewSpan).clamp(0, extent)`.
    fn max_view_start(&self, host: &dyn PlaybackHost) -> i64 {
        let extent = self.extent_ms(host);
        clamp_i64(extent - self.view_span_ms(host), 0, extent)
    }

    /// Whether the timeline auto-scrolls to keep the playhead in view (on by
    /// default; a manual scroll turns it off).
    pub fn follow_cursor(&self) -> bool {
        self.follow_cursor
    }

    pub fn toggle_follow_cursor(&mut self, host: &dyn PlaybackHost) {
        self.follow_cursor = !self.follow_cursor;
        if self.follow_cursor {
            self.recenter_view_on_playhead(host);
        }
        self.viewport_changed();
    }

    /// Pans the visible window by `delta_ms` (horizontal scroll / drag).
    /// Turns off follow so a manual scroll sticks.
    pub fn pan_view(&mut self, host: &dyn PlaybackHost, delta_ms: i64) {
        let max_start = self.max_view_start(host);
        if max_start <= 0 {
            return;
        }
        let next = clamp_i64(self.view_start_ms(host) + delta_ms, 0, max_start);
        if next == self.view_start_ms {
            if self.follow_cursor {
                self.follow_cursor = false;
                self.viewport_changed();
            }
            return;
        }
        self.follow_cursor = false;
        self.view_start_ms = next;
        self.viewport_changed();
    }

    fn recenter_view_on_playhead(&mut self, host: &dyn PlaybackHost) {
        let max_start = self.max_view_start(host);
        self.view_start_ms = clamp_i64(
            in_milliseconds(self.position) - self.view_span_ms(host) / 2,
            0,
            max_start,
        );
    }

    fn maybe_follow_cursor(&mut self, host: &dyn PlaybackHost, playhead_ms: i64) {
        if !self.follow_cursor {
            return;
        }
        let span = self.view_span_ms(host);
        let max_start = self.max_view_start(host);
        if max_start <= 0 {
            return;
        }
        let start = self.view_start_ms(host);
        // Page-scroll: while the playhead is comfortably inside the window it
        // moves smoothly across a *static* view (no stutter); only when it
        // nears the right edge (or falls behind the view) do we jump forward
        // by a page.
        if playhead_ms >= start && playhead_ms < start + (span * 88 / 100) {
            return;
        }
        let next = clamp_i64(playhead_ms - span / 10, 0, max_start);
        if next == self.view_start_ms {
            return;
        }
        if let Some(hold) = &mut self.view_hold {
            hold.owed = true;
            return;
        }
        self.view_start_ms = next;
        self.viewport_changed();
    }

    /// Whether the view waits for something on the timeline to be let go of
    /// ([`PlaybackController::hold_view`]).
    pub fn view_held(&self) -> bool {
        self.view_hold.is_some()
    }

    /// Keeps the view from following the playhead while the pointer holds
    /// something of the timeline, and lets it catch up once it lets go. What
    /// is held stays under the pointer, so a clip held still while the song
    /// played jumped a page on with the view, and was saved there. The
    /// user's own scroll and zoom still move the view, and what is held.
    pub fn hold_view(&mut self, host: &dyn PlaybackHost, held: bool) {
        if held {
            self.view_hold = Some(ViewHold {
                head: self.position,
                owed: false,
            });
            return;
        }
        let extent = self.extent_ms(host);
        let Some(hold) = self.view_hold.take() else {
            return;
        };
        if self.extent_ms(host) != extent {
            self.viewport_changed();
        }
        if hold.owed {
            self.maybe_follow_cursor(host, in_milliseconds(self.position));
        }
    }

    /// Defaults the play region to the song's length (the last clip played,
    /// see [`Self::loop_max_ms`]), keeps a default end on the song's end as it
    /// grows (see `loop_end_follows_content`), and keeps a dragged one within
    /// the content. Also what re-arms the loop after recording disabled the
    /// engine's wrap.
    ///
    /// When the content shrinks under the loop, as a DAW trims a cycle to
    /// what is left: a loop running past the audio's new end ends there,
    /// its start kept; a loop wholly past it (less than
    /// [`Self::MIN_LOOP_MS`] of audio left in it) has nothing left to loop
    /// and goes back to the whole content, as a new practice's loop is.
    /// Pulled back by its end alone, a loop at 19.7–24 s became a 0.15 s
    /// sliver at 15.85 s when the backing went, the playhead left outside
    /// it. So does any loop when the last of the audio goes (deleting the
    /// last clip under a loop at 6.1–16 s ran its end on to the timeline's,
    /// over silence): the emptied practice's loop is a new one's. A loop so
    /// reset or trimmed takes the playhead into it while it
    /// is on; one that only grew with the content leaves it be (stopping a
    /// take past the content's end, or a take landing from another device,
    /// jumped it back to the loop's start). An opening's kept loop is held
    /// to the same rule ([`Self::restore_loop`]).
    pub fn ensure_loop_range(&mut self, host: &dyn PlaybackHost) {
        let timeline = host.practice().map_or(0, |p| p.timeline_duration_ms);
        let was_end = self.loop_end_ms;
        // Clamp the loop to real audio (content), not the padded timeline, and
        // pull it BACK when content shrinks — e.g. deleting the longest take
        // must not leave loopEnd cycling through a now-silent tail.
        let max = Self::content_end_ms(host);
        let audio = host.practice().is_some_and(|p| p.content_end_ms() > 0);
        let emptied = std::mem::replace(&mut self.loop_had_audio, audio) && !audio;
        let mut cut = false;
        if emptied
            || (self.loop_end_ms > 0
                && self.loop_start_ms > 0
                && self.loop_start_ms > max - Self::MIN_LOOP_MS)
        {
            self.loop_start_ms = 0;
            self.loop_end_follows_content = true;
            cut = true;
        }
        if self.loop_end_follows_content || self.loop_end_ms <= 0 {
            self.loop_end_ms = self.loop_max_ms(host);
        } else if self.loop_end_ms > max {
            self.loop_end_ms = max;
        }
        if self.loop_start_ms < 0 {
            self.loop_start_ms = 0;
        }
        if self.loop_start_ms > self.loop_end_ms - Self::MIN_LOOP_MS {
            self.loop_start_ms = clamp_i64(self.loop_end_ms - Self::MIN_LOOP_MS, 0, timeline);
        }
        self.push_loop(host);
        if cut || self.loop_end_ms < was_end {
            self.snap_playhead_into_loop(host);
        }
    }

    /// When the loop is active, bring the playhead inside [loopStart,
    /// loopEnd). The native engine only WRAPS at loopEnd; it never snaps a
    /// playhead that sits BEFORE loopStart up into the window, so without
    /// this enabling a loop while the playhead is to its left plays a long
    /// out-of-region pass before wrapping.
    fn snap_playhead_into_loop(&mut self, host: &dyn PlaybackHost) {
        // Never mid-take: the record clock owns the playhead, and the seek
        // would jump the backing under the rolling take.
        if !self.loop_enabled || !self.has_loop() || Self::take_holds_transport(host) {
            return;
        }
        let pos_ms = in_milliseconds(self.position);
        if pos_ms < self.loop_start_ms || pos_ms >= self.loop_end_ms {
            self.position = millis(self.loop_start_ms);
            self.put_playhead(self.position);
        }
    }

    /// The furthest the loop's end goes, and its default: the end of what
    /// plays ([`SongPractice::played_end_ms`]), NOT the padded timeline (the
    /// ~15% silent tail) nor the end of another interpretation's longer take:
    /// looping on into either plays dead air each cycle. For a loop that
    /// starts past it, set where another interpretation plays on, the
    /// content's: the loop is there still when that one is back.
    fn loop_max_ms(&self, host: &dyn PlaybackHost) -> i64 {
        let played = host
            .practice()
            .map_or(0, |p| p.played_end_ms(host.plays_original()));
        if played >= self.loop_start_ms + Self::MIN_LOOP_MS {
            played
        } else {
            Self::content_end_ms(host)
        }
    }

    /// The end of the practice's audio, shown or not; the timeline's with
    /// none.
    fn content_end_ms(host: &dyn PlaybackHost) -> i64 {
        let content = host.practice().map_or(0, SongPractice::content_end_ms);
        if content > 0 {
            content
        } else {
            host.practice().map_or(0, |p| p.timeline_duration_ms)
        }
    }

    /// Drags the left edge of the loop region (from the ruler handle).
    pub fn set_loop_start(&mut self, host: &dyn PlaybackHost, ms: i64) {
        // Guard the upper bound: for sub-MIN_LOOP_MS content (a tiny clip)
        // the naive `loop_end_ms - MIN_LOOP_MS` goes negative, and Dart's
        // num.clamp asserted (debug) or returned a negative upper limit
        // (release) when upper < lower.
        let hi = 0.max(self.loop_end_ms - Self::MIN_LOOP_MS);
        self.loop_start_ms = clamp_i64(ms, 0, hi);
        self.push_loop(host);
        self.snap_playhead_into_loop(host);
        self.viewport_changed(); // a handle drag: the region only (see the module doc)
    }

    /// Drags the right edge of the loop region.
    pub fn set_loop_end(&mut self, host: &dyn PlaybackHost, ms: i64) {
        let max = self.loop_max_ms(host);
        // Guard the lower bound symmetrically: for sub-MIN_LOOP_MS content
        // `loop_start_ms + MIN_LOOP_MS` can exceed the loop max (lower >
        // upper).
        let lo = (self.loop_start_ms + Self::MIN_LOOP_MS).min(max);
        // The user's own end from here on, so content growth no longer moves
        // it — unless they put it back AT the content's end, which is the
        // default end again ("to the end"), not a pin there for the rest of
        // the session.
        self.loop_end_follows_content = ms >= max;
        self.loop_end_ms = clamp_i64(ms, lo, max);
        self.push_loop(host);
        self.snap_playhead_into_loop(host);
        self.viewport_changed(); // a handle drag: the region only (see the module doc)
    }

    /// Whether the loop is on, its start and end, and whether its end
    /// follows the content (what the arrange keeps between openings).
    pub fn loop_state(&self) -> (bool, i64, i64, bool) {
        (
            self.loop_enabled,
            self.loop_start_ms,
            self.loop_end_ms,
            self.loop_end_follows_content,
        )
    }

    /// The loop as an opening restores it, held to the practice as it is
    /// now ([`ensure_loop_range`](Self::ensure_loop_range)): an end past the
    /// audio comes back to its end, a start too close to the end moves off
    /// it, and an end that followed the content follows it still.
    pub fn restore_loop(
        &mut self,
        host: &dyn PlaybackHost,
        enabled: bool,
        start_ms: i64,
        end_ms: i64,
        end_follows_content: bool,
    ) {
        self.loop_enabled = enabled;
        self.loop_start_ms = start_ms;
        self.loop_end_ms = end_ms;
        self.loop_end_follows_content = end_follows_content;
        self.ensure_loop_range(host);
        self.snap_playhead_into_loop(host);
        self.notify();
    }

    pub fn toggle_loop(&mut self, host: &dyn PlaybackHost) {
        self.loop_enabled = !self.loop_enabled;
        self.push_loop(host);
        self.snap_playhead_into_loop(host);
        self.notify();
    }

    /// Stops listening to the engine and silences every later notification.
    /// The engine itself is the view model's to dispose.
    pub fn dispose(&mut self) {
        self.disposed = true;
        self.position_events = None;
        self.playing_events = None;
    }
}

/// Every event waiting on `events`, in order; a subscription the engine
/// ended (it was disposed) is dropped once read to its end.
fn drain<T>(events: &mut Option<Subscription<T>>) -> Vec<T> {
    let mut out = Vec::new();
    let mut ended = false;
    if let Some(rx) = events.as_mut() {
        loop {
            match rx.try_recv() {
                Ok(event) => out.push(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    ended = true;
                    break;
                }
            }
        }
    }
    if ended {
        *events = None;
    }
    out
}
