//! The song practice page headless: the screen cases the earlier ports left
//! (each listed in its module's test doc) —
//!
//! - `takes_header_test.dart`: the VOCAL TAKES header at the smallest window;
//! - `playhead_repaint_test.dart`'s screen cases that still apply (iced has
//!   no repaint boundaries to pin; what those tests checked beside them is
//!   ported): the dock's and a folded-out lane's heals, the clip and backing
//!   deletes asking first, a lane's menu acting on the take as it is now, a
//!   clip dragged on a folded-out take analyzed where it lands, a dock
//!   taller than the window, a resize counting every move, and a reopen
//!   behind a landing save (the dock's tab strip keeping its scroll is
//!   `bottom_dock`'s);
//! - `song_practice_placement_test.dart`'s screen cases: a drop laid out end
//!   to end from the drop's playhead, a drop on a set backing said once its
//!   takes landed, a clip picked from the take menu at the tap's playhead;
//! - `song_practice_take_flow_test.dart`'s screen cases with the back arrow
//!   (Back in REC's arm window cancels the take before the page leaves; two
//!   Backs there, or while the take lands, leave once);
//! - `kept_subtree_fresh_build_test.dart`'s screen half: a timeline fader
//!   keeps its own drag when a lane above it goes;
//! - `detail_arrange_journey_test.dart`'s transport, dock, interpretation,
//!   New take and note cases on the page;
//! - `fx_panel_test.dart`'s and `mixer_strip_test.dart`'s unmounted
//!   mid-gesture cases, which those panels leave to the screen (a slider or
//!   EQ band left mid-drag, a wheel Q edit inside its debounce, a mixer
//!   fader left mid-drag: each still commits);
//! - the drop handlers (a drop with no audio, a drop on the catch-up guard)
//!   and the leave guards (a page left mid-save lingers, a drag left
//!   mid-gesture is committed, a quit's request is served).
//!
//! Not ported, with why:
//!
//! - `playhead_repaint_test.dart`'s repaint and rebuild cases (a playhead,
//!   fader, pan, recording or clock tick repaints only its own layer; every
//!   playhead on its own layer; a view change or a save's re-read rebuilds
//!   only what changed; the inspector keeps its FX panel through another
//!   lane's edit): iced rebuilds the view and caches each canvas by its
//!   inputs, which the painters' and widgets' own tests pin; the FX panel
//!   keys its state by its target (`fx_panel`'s tests).
//! - `kept_subtree_fresh_build_test.dart`'s 'kept subtrees equal a fresh
//!   build' and 'callbacks of kept rows and strips act on the current
//!   objects', and `kept_subtree_recording_test.dart`: nothing is kept
//!   (`stable_subtree` is a no-op), so every view is a fresh build; the
//!   callbacks' half is `track_row`'s, and the lane menu's is here.
//! - The take flow's system-Back variants: the app has no system Back.
//!   Its 'on the real stack' variants (the opener's push completing once):
//!   the page-level cases pin the single leave, and the app's tests the pop.
//!   (`through_the_app` hosts this take-flow page in the app, through
//!   [`take_flow_page`], for the toast its finalize shows at Back.)
//!
//! The page runs over fakes (an in-memory repository, file and edit fakes, a
//! fake engine and recorder, a gated analysis). Its work runs here, each job
//! on a thread of its own, and lands through the page's messages, as the
//! runtime runs its tasks; the dialogs it asks for are answered by the test.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::Instant;

use iced::{window, Event as IcedEvent, Point, Size, Vector};
use iced_test::selector::{Candidate, Target};
use iced_test::Simulator;
use indexmap::IndexMap;
use vocara_model::config::environment::AppEnvironment;
use vocara_model::models::audio_fx::{ReverbSettings, TrackFx};
use vocara_model::models::audio_track::{AudioClip, AudioTrackKind};
use vocara_model::models::fx_bus::FxBus;
use vocara_model::models::practice_summary::PracticeSummary;
use vocara_model::models::spectrogram::Spectrogram;
use vocara_model::models::take_version::TakeVersion;
use vocara_model::models::technique::Technique;
use vocara_model::models::voice_metrics::VoiceMetrics;
use vocara_model::util::dart_date_time::DateTime;
use vocara_services::audio_dsp::AnalysisParams;
use vocara_services::audio_edit_service::{AudioEditError, AudioEdits, SplitPaths};
use vocara_services::audio_file_service::{AudioFileError, AudioFiles};
use vocara_services::engine::{EngineBindings, EngineError};
use vocara_services::graph_audio_playback_service::{GraphAudioPlaybackService, StagingDecode};
use vocara_services::mic_recording_controller::{
    DestinationError, MicEvent, MicRecorder, MicRecordingStart, MicRecordingStop, PendingStart,
    QuitFinalize, RecordingPathStrategy, StopFinalizeGate, StopFinalizeHold, AEC_BYPASSED_NOTICE,
    INPUT_FELL_BACK_NOTICE,
};
use vocara_services::playback_engine::{
    Broadcast, BusPlayback, Subscription as EngineSubscription, TrackPlayback,
};
use vocara_services::recording_finalizer::{Finalizer, RecordingFinalizer};
use vocara_services::source_separation_service::FakeSourceSeparationService;
use vocara_services::spectrogram_service::{NoAnalysis, SpectrogramAnalyses, TakeAnalysisBundle};
use vocara_services::waveform_service::WaveformResult;
use vocara_store::repositories::{SongPracticeRepository, TechniqueName, TechniqueRepository};
use vocara_store::sync::sync_hashes::Loaded;

use super::*;
use crate::app::library::Library;
use crate::router::{Navigation, Route};
use crate::ui::core::icons;
use crate::ui::core::theme::font;
use crate::ui::core::widgets::confirm_dialog::{ConfirmDialog, Dialog, DialogResult};
use crate::ui::song_practice_detail::lane_names::{slot_noun, BACKING_TRACK};
use crate::ui::song_practice_detail::view_model::analysis_cache::AnalysisLane;
use crate::ui::song_practice_detail::view_model::analysis_source::AnalysisSource;
use crate::ui::song_practice_detail::view_model::mixer_controller::EngineHandle;
use crate::ui::song_practice_detail::view_model::recording_controller::TakeAnalyzer;
use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::DockTab;
use crate::ui::song_practice_detail::widgets::live_ui::{self, LiveUi};
use crate::ui::song_practice_detail::widgets::mixer_strip;
use crate::ui::song_practice_detail::widgets::track_context_menu::{DELETE_CLIP, RENAME};
use crate::ui::song_practice_detail::widgets::track_row::TRACK_ROW_HEIGHT;
use crate::ui::song_practice_detail::widgets::voiceprint_view;
use crate::ui::DialogRequest;

mod an_hour;
mod arrange;
mod at_rest;
mod keys;
mod leaving;

/// Whether a question whose loss is final ends by saying so, as every
/// delete's does (`removes_counted`).
fn says_no_undo(confirm: &ConfirmDialog) -> bool {
    confirm.destructive
        && confirm
            .body
            .as_deref()
            .is_some_and(|body| body.ends_with(" This cannot be undone."))
}

fn guard<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn at() -> DateTime {
    DateTime::local_ymd(2026, 6, 20)
}

// ----------------------------------------------------------------- fakes

/// A Dart completer the test completes: [`Gate::wait`] returns once opened.
#[derive(Default)]
pub(super) struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    fn new() -> Arc<Gate> {
        Arc::new(Gate::default())
    }

    pub(super) fn open(&self) {
        *guard(&self.open) = true;
        self.changed.notify_all();
    }

    fn wait(&self) {
        let mut open = guard(&self.open);
        while !*open {
            open = self.changed.wait(open).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// The in-memory store: `stored` plays the on-disk aggregate.
#[derive(Default)]
pub(super) struct MemRepo {
    s: Mutex<RepoState>,
}

#[derive(Default)]
struct RepoState {
    stored: Option<SongPractice>,
    saves: usize,
    loads: usize,
    /// When set, saves park on it.
    save_gate: Option<Arc<Gate>>,
    /// Every save fails.
    fail_saves: bool,
    /// Every load fails.
    unreadable: bool,
}

impl MemRepo {
    fn with(practice: SongPractice) -> Arc<MemRepo> {
        let repo = MemRepo::default();
        guard(&repo.s).stored = Some(practice);
        Arc::new(repo)
    }

    fn s(&self) -> MutexGuard<'_, RepoState> {
        guard(&self.s)
    }

    pub(super) fn stored(&self) -> SongPractice {
        self.s().stored.clone().expect("stored")
    }

    /// Whether every save fails from now on.
    pub(super) fn fail_saves(&self, fail: bool) {
        self.s().fail_saves = fail;
    }

    /// Parks every save on the gate it returns.
    pub(super) fn hold_saves(&self) -> Arc<Gate> {
        let gate = Gate::new();
        self.s().save_gate = Some(Arc::clone(&gate));
        gate
    }
}

fn store_error(m: &str) -> vocara_store::Error {
    vocara_store::Error::State(m.to_string())
}

impl SongPracticeRepository for MemRepo {
    fn list_practices(&self) -> vocara_store::Result<Vec<SongPractice>> {
        Ok(self.s().stored.clone().into_iter().collect())
    }

    fn list_practice_summaries(&self) -> vocara_store::Result<Vec<PracticeSummary>> {
        Ok(Vec::new())
    }

    fn get_practice(&self, _id: &str) -> vocara_store::Result<SongPractice> {
        self.s().stored.clone().ok_or_else(|| store_error("gone"))
    }

    fn load_practice(&self, _id: &str) -> vocara_store::Result<Loaded<SongPractice>> {
        let mut s = self.s();
        s.loads += 1;
        if s.unreadable {
            return Err(store_error("unreadable"));
        }
        Ok(Loaded::new(
            s.stored.clone().ok_or_else(|| store_error("gone"))?,
            IndexMap::new(),
        ))
    }

    fn create_practice(&self, _title: &str) -> vocara_store::Result<SongPractice> {
        Err(store_error("not faked"))
    }

    fn save_practice(&self, practice: &SongPractice) -> vocara_store::Result<SongPractice> {
        self.s().stored = Some(practice.clone());
        Ok(practice.clone())
    }

    fn save_practice_with_base(
        &self,
        practice: &SongPractice,
        _base_hashes: &IndexMap<String, String>,
    ) -> vocara_store::Result<Loaded<SongPractice>> {
        let gate = self.s().save_gate.clone();
        if let Some(gate) = gate {
            gate.wait();
        }
        let mut s = self.s();
        s.saves += 1;
        if s.fail_saves {
            return Err(store_error("disk full"));
        }
        s.stored = Some(practice.clone());
        Ok(Loaded::new(practice.clone(), IndexMap::new()))
    }

    fn delete_practice(&self, _id: &str) -> vocara_store::Result<()> {
        Ok(())
    }
}

/// The technique library. A delete keeps the technique, as the store
/// keeps its row.
#[derive(Default)]
struct MemTechniques(Mutex<Vec<(Technique, bool)>>);

impl TechniqueRepository for MemTechniques {
    fn list_techniques(&self) -> vocara_store::Result<Vec<Technique>> {
        Ok(guard(&self.0)
            .iter()
            .filter(|(_, deleted)| !deleted)
            .map(|(t, _)| t.clone())
            .collect())
    }

    fn technique_names(
        &self,
    ) -> vocara_store::Result<std::collections::HashMap<String, TechniqueName>> {
        Ok(guard(&self.0)
            .iter()
            .map(|(t, deleted)| {
                let name = TechniqueName {
                    name: t.name.clone(),
                    deleted: *deleted,
                };
                (t.id.clone(), name)
            })
            .collect())
    }

    fn get_technique(&self, _id: &str) -> vocara_store::Result<Technique> {
        Err(store_error("not faked"))
    }

    fn load_technique(&self, _id: &str) -> vocara_store::Result<Loaded<Technique>> {
        Err(store_error("not faked"))
    }

    fn save_technique(&self, technique: &Technique) -> vocara_store::Result<Technique> {
        let mut list = guard(&self.0);
        match list.iter_mut().find(|(t, _)| t.id == technique.id) {
            Some((kept, _)) => *kept = technique.clone(),
            None => list.push((technique.clone(), false)),
        }
        Ok(technique.clone())
    }

    fn save_technique_with_base(
        &self,
        _technique: &Technique,
        _base_hashes: &IndexMap<String, String>,
    ) -> vocara_store::Result<Loaded<Technique>> {
        Err(store_error("not faked"))
    }

    fn delete_technique(&self, id: &str) -> vocara_store::Result<()> {
        for (t, deleted) in guard(&self.0).iter_mut() {
            *deleted |= t.id == id;
        }
        Ok(())
    }
}

/// File fake: imports land as `/import/N.wav`.
#[derive(Default)]
struct FakeFiles {
    imports: AtomicUsize,
    deleted: Mutex<Vec<String>>,
}

impl AudioFiles for FakeFiles {
    fn import_audio(&self, _practice_id: &str, _source: &str) -> Result<String, AudioFileError> {
        Ok(format!(
            "/import/{}.wav",
            self.imports.fetch_add(1, Ordering::SeqCst)
        ))
    }

    fn new_recording_path(
        &self,
        _practice_id: &str,
        _extension: &str,
        _take_id: Option<&str>,
        _start_ms: Option<i64>,
    ) -> Result<String, AudioFileError> {
        Ok("/rec/take.wav".into())
    }

    fn write_aligned_start(&self, _path: &str, _start_ms: i64) -> bool {
        true
    }

    fn is_app_storage(&self, _path: &str) -> bool {
        false
    }

    fn delete_audio(&self, path: &str) -> Result<(), AudioFileError> {
        guard(&self.deleted).push(path.to_string());
        Ok(())
    }
}

/// Edits fake: every file is already streamable.
struct FakeEdits;

impl AudioEdits for FakeEdits {
    fn split_wav(&self, _: &str, _: &str, _: i64) -> Result<SplitPaths, AudioEditError> {
        Ok(SplitPaths {
            first_path: "/edit/first.wav".into(),
            second_path: "/edit/second.wav".into(),
        })
    }

    fn splices(&self, _: &str, _: &str, _: i64) -> bool {
        true
    }

    fn concat_wav(&self, _: &str, _: &str, _: &str) -> Result<String, AudioEditError> {
        Ok("/edit/merged.wav".into())
    }

    fn ensure_streamable_wav(&self, _: &str, path: &str) -> Result<String, AudioEditError> {
        Ok(path.to_string())
    }

    fn punch_in(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: i64,
    ) -> Result<Option<String>, AudioEditError> {
        Ok(None)
    }

    fn duplicate(&self, _: &str, _: &str) -> Result<String, AudioEditError> {
        Ok("/edit/dup.wav".into())
    }
}

/// Analyses nothing, for the reason given.
struct NoSpectrograms(NoAnalysis);

impl SpectrogramAnalyses for NoSpectrograms {
    fn compute_from_file(
        &self,
        _: &str,
        _: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<Spectrogram>>> {
        Ok(None)
    }

    fn compute_metrics_from_file(
        &self,
        _: &str,
        _: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<VoiceMetrics>>> {
        Ok(None)
    }

    fn compute_both_from_file(
        &self,
        _: &str,
        _: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<TakeAnalysisBundle>> {
        Ok(None)
    }

    fn why_none(&self, _: &str) -> NoAnalysis {
        self.0
    }
}

/// Analyses every file as a short voiced take: a small spectrogram and
/// metrics, so the cache holds something it can let go.
struct SmallAnalyses;

fn small_metrics() -> Arc<VoiceMetrics> {
    let frames = 8;
    let flat = |v: f32| vec![v; frames];
    Arc::new(VoiceMetrics {
        frames,
        hop: 512,
        fft_size: 2048,
        sample_rate: 44100,
        ring: flat(0.0),
        tilt: flat(0.0),
        cpp: flat(0.0),
        loudness: flat(-20.0),
        f0: flat(220.0),
        f1: flat(f32::NAN),
        f2: flat(f32::NAN),
        f3: flat(f32::NAN),
        h1h2: flat(f32::NAN),
        steady: None,
        active: vec![1; frames],
        h1h2_avg: f64::NAN,
        ring_avg: 0.0,
        tilt_avg: 0.0,
        cpp_avg: 0.0,
        peak_dbfs: f64::NAN,
        clipped_fraction: 0.0,
        snr_db: f64::NAN,
    })
}

fn small_spectrogram() -> Arc<Spectrogram> {
    let (frames, bins) = (8, 16);
    Arc::new(Spectrogram {
        frames,
        bins,
        max_hz: 5000.0,
        sample_rate: 44100,
        fft_size: 2048,
        hop: 512,
        db: vec![-30.0; frames * bins],
        loudest: Vec::new(),
        min_db: -60.0,
        max_db: 0.0,
    })
}

impl SpectrogramAnalyses for SmallAnalyses {
    fn compute_from_file(
        &self,
        _: &str,
        _: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<Spectrogram>>> {
        Ok(Some(small_spectrogram()))
    }

    fn compute_metrics_from_file(
        &self,
        _: &str,
        _: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<VoiceMetrics>>> {
        Ok(Some(small_metrics()))
    }

    fn compute_both_from_file(
        &self,
        _: &str,
        _: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<TakeAnalysisBundle>> {
        Ok(Some(TakeAnalysisBundle {
            spectrogram: Some(small_spectrogram()),
            metrics: Some(small_metrics()),
            ltas: None,
            profile: None,
        }))
    }
}

/// Reads "/pool/t2.wav" without end, until it isn't wanted any more; every
/// other file as [`SmallAnalyses`].
#[derive(Default)]
struct EndlessSecondTake {
    reading: AtomicBool,
    stopped: AtomicUsize,
}

impl SpectrogramAnalyses for EndlessSecondTake {
    fn compute_from_file(
        &self,
        path: &str,
        params: AnalysisParams,
        wanted: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<Spectrogram>>> {
        SmallAnalyses.compute_from_file(path, params, wanted)
    }

    fn compute_metrics_from_file(
        &self,
        path: &str,
        params: AnalysisParams,
        wanted: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<VoiceMetrics>>> {
        SmallAnalyses.compute_metrics_from_file(path, params, wanted)
    }

    fn compute_both_from_file(
        &self,
        path: &str,
        params: AnalysisParams,
        wanted: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<TakeAnalysisBundle>> {
        if path != "/pool/t2.wav" {
            return SmallAnalyses.compute_both_from_file(path, params, wanted);
        }
        while wanted.is_some_and(|wanted| wanted()) {
            self.reading.store(true, Ordering::SeqCst);
            thread::sleep(Duration::from_millis(1));
        }
        self.stopped.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    }
}

/// An engine whose transport answers as the real one does: play and pause
/// report the playing flag, a seek reports the position.
#[derive(Default)]
struct FakeEngine {
    position: Broadcast<Duration>,
    playing_events: Broadcast<bool>,
    playing: Mutex<bool>,
}

impl PlaybackEngine for FakeEngine {
    fn position(&self) -> EngineSubscription<Duration> {
        self.position.subscribe()
    }

    fn playing(&self) -> EngineSubscription<bool> {
        self.playing_events.subscribe()
    }

    fn current_position(&self) -> Duration {
        Duration::ZERO
    }

    fn is_playing(&self) -> bool {
        *guard(&self.playing)
    }

    fn set_loop(&self, _enabled: bool, _start_ms: i64, _end_ms: i64) {}

    fn sync(&self, _tracks: Vec<TrackPlayback>, _buses: Vec<BusPlayback>) {}

    fn play(&self) {
        *guard(&self.playing) = true;
        self.playing_events.add(true);
    }

    fn pause(&self) {
        *guard(&self.playing) = false;
        self.playing_events.add(false);
    }

    fn seek(&self, position: Duration) {
        self.position.add(position);
    }

    fn set_volume(&self, _id: &str, _volume: f64, _muted: bool) {}

    fn set_track_pan(&self, _id: &str, _pan: f64) {}

    fn set_master_volume(&self, _gain: f64) {}

    fn supports_effects(&self) -> bool {
        true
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

/// The native engine as far as the page touches it around a take (the
/// take-flow test's `_FakeGraphEngine`): the settings' attach and pushes,
/// the transport, the mixer's syncs (every one commits, each track staged
/// from the engine's cache) and a take's record counters. Anything else is
/// the trait's default: a loud failure.
#[derive(Default)]
struct GraphBindings {
    s: Mutex<GraphState>,
}

#[derive(Default)]
struct GraphState {
    buses: i32,
    staging: usize,
    syncs: usize,
    /// The device events waiting to be claimed.
    events: u32,
    /// What the takes' compressors are said to take off (dB).
    reduction: f32,
}

impl GraphBindings {
    /// A page's engine over these bindings.
    fn service(self: &Arc<Self>) -> Arc<GraphAudioPlaybackService> {
        let decode: StagingDecode =
            Arc::new(|path: &str, _: u32| panic!("{path} is staged from the cache, never decoded"));
        Arc::new(GraphAudioPlaybackService::with_bindings(
            Arc::clone(self) as Arc<dyn EngineBindings>,
            Some(decode),
        ))
    }
}

/// Engine calls that take what they are given and do nothing with it.
macro_rules! takes {
    ($(fn $call:ident($($arg:ident: $ty:ty),*);)*) => {
        $(fn $call(&self, $($arg: $ty),*) -> Result<(), EngineError> {
            let _ = ($($arg,)*);
            Ok(())
        })*
    };
}

impl EngineBindings for GraphBindings {
    fn sample_rate(&self) -> f64 {
        48_000.0
    }

    fn destroy(&self) {}

    fn actual_output_device(&self) -> String {
        String::new()
    }

    fn set_monitor_gain(&self, _gain: f32) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_input_gain(&self, _gain: f32) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_echo_free(&self, _uid: &str) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_input_channel(&self, _mode: u32) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_monitor_reverb(&self, _room: f32, _damping: f32, _wet: f32) -> Result<(), EngineError> {
        Ok(())
    }

    fn start_monitor(&self) -> Result<(), EngineError> {
        Ok(())
    }

    fn stop_monitor(&self) -> Result<(), EngineError> {
        Ok(())
    }

    fn input_stream_state(&self) -> u64 {
        0
    }

    fn record_latency_frames(&self) -> u32 {
        0
    }

    fn record_written_frames(&self) -> u64 {
        0
    }

    fn record_dropped_frames(&self) -> u64 {
        0
    }

    fn play(&self) -> Result<(), EngineError> {
        Ok(())
    }

    fn pause(&self) -> Result<(), EngineError> {
        Ok(())
    }

    fn seek(&self, _frame: i64) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_loop(&self, _enabled: bool, _start: i64, _end: i64) -> Result<(), EngineError> {
        Ok(())
    }

    fn frame_pos(&self) -> i64 {
        0
    }

    fn buses_begin(&self) -> Result<(), EngineError> {
        guard(&self.s).buses = 0;
        Ok(())
    }

    fn buses_add(&self, _gain: f32, _muted: bool, _output: i32) -> Result<i32, EngineError> {
        let mut s = guard(&self.s);
        s.buses += 1;
        Ok(s.buses - 1)
    }

    fn bus_chain(&self, _bus: i32, _tags: &[u8]) -> Result<(), EngineError> {
        Ok(())
    }

    fn tracks_begin(&self) -> Result<(), EngineError> {
        let mut s = guard(&self.s);
        s.staging = 0;
        s.syncs += 1;
        Ok(())
    }

    /// Always a cache hit.
    fn tracks_add(
        &self,
        _path: &str,
        _start_ms: i64,
        _gain: f32,
        _muted: bool,
        _is_vocal: bool,
        _bus: i32,
    ) -> Result<i32, EngineError> {
        let mut s = guard(&self.s);
        s.staging += 1;
        Ok(s.staging as i32 - 1)
    }

    fn tracks_commit_staged(&self) -> Result<(), EngineError> {
        Ok(())
    }

    fn tracks_publish(&self) -> Result<(), EngineError> {
        Ok(())
    }

    fn commit_degraded_mask(&self) -> u64 {
        0
    }

    fn set_track_volume(&self, _index: i32, _gain: f32, _muted: bool) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_pan(&self, _index: i32, _pan: f32) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_master(&self, _gain: f32) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_reverb(
        &self,
        _room: f32,
        _damping: f32,
        _wet: f32,
        _dry: f32,
        _width: f32,
    ) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_bus_volume(&self, _bus: i32, _gain: f32, _muted: bool) -> Result<(), EngineError> {
        Ok(())
    }

    fn set_bus_pan(&self, _bus: i32, _pan: f32) -> Result<(), EngineError> {
        Ok(())
    }

    fn current_output_device(&self) -> String {
        String::new()
    }

    // The effects: taken, and lost.
    takes! {
        fn set_output_device(uid: &str);
        fn track_chain(track: i32, tags: &[u8]);
        fn set_param(node: u32, param: u16, value: f32);
        fn set_eq_band(track: i32, band: i32, freq: f32, q: f32, gain: f32, on: bool);
        fn set_comp(track: i32, a: f32, b: f32, c: f32, d: f32, e: f32, f: f32, off: bool);
        fn set_deesser(track: i32, freq: f32, threshold: f32, range: f32, off: bool);
        fn set_gate(track: i32, a: f32, b: f32, c: f32, d: f32, off: bool);
        fn set_delay(track: i32, time: f32, feedback: f32, mix: f32, off: bool);
        fn set_saturation(track: i32, drive: f32, mix: f32, off: bool);
        fn set_doubler(track: i32, delay: f32, depth: f32, rate: f32, mix: f32, off: bool);
        fn set_limiter(track: i32, ceiling: f32, release: f32, off: bool);
        fn set_reverb_insert(track: i32, room: f32, damping: f32, wet: f32, width: f32);
        fn set_send(track: i32, db: f32);
        fn set_send_level(track: i32, slot: i32, db: f32);
        fn set_bus_eq_band(bus: i32, band: i32, freq: f32, q: f32, gain: f32, on: bool);
        fn set_bus_comp(bus: i32, a: f32, b: f32, c: f32, d: f32, e: f32, f: f32, off: bool);
        fn set_bus_deesser(bus: i32, freq: f32, threshold: f32, range: f32, off: bool);
        fn set_bus_gate(bus: i32, a: f32, b: f32, c: f32, d: f32, off: bool);
        fn set_bus_delay(bus: i32, time: f32, feedback: f32, mix: f32, off: bool);
        fn set_bus_saturation(bus: i32, drive: f32, mix: f32, off: bool);
        fn set_bus_doubler(bus: i32, delay: f32, depth: f32, rate: f32, mix: f32, off: bool);
        fn set_bus_limiter(bus: i32, ceiling: f32, release: f32, off: bool);
        fn set_bus_reverb_insert(bus: i32, room: f32, damping: f32, wet: f32, width: f32);
        fn set_bus_send(bus: i32, db: f32);
        fn set_bus_send_level(bus: i32, slot: i32, db: f32);
    }

    fn poll_device_event(&self, mask: u32) -> u32 {
        let mut s = guard(&self.s);
        let claimed = s.events & mask;
        s.events &= !mask;
        claimed
    }

    fn pending_device_events(&self) -> u32 {
        guard(&self.s).events
    }

    fn stream_xruns(&self) -> u64 {
        0
    }

    fn input_frames_received(&self) -> u64 {
        0
    }

    fn track_gr(&self, _track: i32) -> f32 {
        guard(&self.s).reduction
    }

    fn bus_gr(&self, _bus: i32) -> f32 {
        0.0
    }
}

/// The take-flow test's recorder (`_FakeMic`, and with a `ready` gate
/// `_ArmingMic`): its start runs the destination's create (the take setup),
/// then parks on `ready` while it is shut; starting until its start returns,
/// arming nothing once `invalidate_pending_start` landed meanwhile. Wired to
/// its controller's quit hook (`wire_quit`), it lists the take's quit work
/// for exactly its armed window, as the app's `MicRecordingController` does:
/// registered as it arms, under the same lock that flips `recording`.
struct FakeMic {
    s: Arc<Mutex<MicState>>,
    ready: Option<Arc<Gate>>,
    stop_gate: StopFinalizeGate,
    finalizer: Arc<RecordingFinalizer>,
}

#[derive(Default)]
struct MicState {
    recording: bool,
    starting: bool,
    generation: u64,
    last_path: Option<String>,
    /// The frames the take's ring dropped (a busy disk), said at its stop.
    dropped_frames: u64,
    /// The armed take's quit work (`finalize_on_quit`), once wired.
    on_quit: Option<Finalizer>,
}

impl FakeMic {
    fn new(finalizer: &Arc<RecordingFinalizer>, ready: Option<&Arc<Gate>>) -> Arc<FakeMic> {
        Arc::new(FakeMic {
            s: Arc::new(Mutex::new(MicState::default())),
            ready: ready.cloned(),
            stop_gate: StopFinalizeGate::new(Arc::clone(finalizer)),
            finalizer: Arc::clone(finalizer),
        })
    }

    /// Hands the recorder its controller's `on_quit_finalize`.
    fn wire_quit(&self, hook: QuitFinalize) {
        guard(&self.s).on_quit = Some(Finalizer::new(move || hook()));
    }
}

impl MicRecorder for FakeMic {
    fn level(&self) -> f64 {
        0.0
    }

    fn revision(&self) -> u64 {
        0
    }

    fn is_recording(&self) -> bool {
        guard(&self.s).recording
    }

    fn is_starting(&self) -> bool {
        guard(&self.s).starting
    }

    fn feeding_monitor(&self) -> bool {
        false
    }

    fn invalidate_pending_start(&self) {
        let mut s = guard(&self.s);
        s.generation += 1;
        s.starting = false;
    }

    fn begin_start(&self, destination: RecordingPathStrategy) -> PendingStart {
        let generation = {
            let mut s = guard(&self.s);
            s.starting = true;
            s.generation
        };
        let s = Arc::clone(&self.s);
        let ready = self.ready.clone();
        let finalizer = Arc::clone(&self.finalizer);
        PendingStart::from_fn(move || {
            let outcome = (|| {
                let path = destination.create()?;
                if let Some(r) = &ready {
                    r.wait();
                }
                let mut st = guard(&s);
                if st.generation != generation {
                    return Ok(MicRecordingStart::Invalidated);
                }
                st.starting = false;
                st.last_path = Some(path.clone());
                st.recording = true;
                if let Some(on_quit) = &st.on_quit {
                    finalizer.register(on_quit, true);
                }
                Ok(MicRecordingStart::Started(path))
            })();
            guard(&s).starting = false;
            outcome
        })
    }

    fn tick(&self, _on_event: &mut dyn FnMut(MicEvent)) {}

    fn next_tick_due(&self) -> Option<Instant> {
        None
    }

    fn stop(&self) -> Option<MicRecordingStop> {
        let mut s = guard(&self.s);
        if !s.recording {
            return None;
        }
        s.recording = false;
        if let Some(on_quit) = &s.on_quit {
            self.finalizer.unregister(on_quit);
        }
        Some(MicRecordingStop {
            path: s.last_path.clone().unwrap_or_default(),
            clean: true,
            dropped_frames: s.dropped_frames,
        })
    }

    fn abort(&self) -> Result<(), DestinationError> {
        Ok(())
    }

    fn begin_stop_finalize(&self) -> StopFinalizeHold {
        self.stop_gate.begin()
    }

    fn dispose(&self) {}
}

/// A waveform analysis answering one second of silence.
fn ok_analyze() -> TakeAnalyzer {
    Arc::new(|_: &str| {
        Ok(WaveformResult {
            peaks: Vec::new(),
            duration_ms: 1000,
        })
    })
}

/// `_GatedWaveforms`: each analysis parks until the test releases it (the
/// seconds a real one takes, during which playback runs on).
#[derive(Default)]
struct GatedAnalyze {
    gates: Mutex<Vec<Arc<Gate>>>,
    gated: std::sync::atomic::AtomicBool,
}

impl GatedAnalyze {
    fn new() -> Arc<GatedAnalyze> {
        let g = GatedAnalyze::default();
        g.gated.store(true, Ordering::SeqCst);
        Arc::new(g)
    }

    fn analyzer(self: &Arc<Self>) -> TakeAnalyzer {
        let me = Arc::clone(self);
        Arc::new(move |_: &str| {
            if me.gated.load(Ordering::SeqCst) {
                let gate = Gate::new();
                guard(&me.gates).push(Arc::clone(&gate));
                gate.wait();
            }
            Ok(WaveformResult {
                peaks: Vec::new(),
                duration_ms: 1000,
            })
        })
    }

    fn parked(&self) -> usize {
        guard(&self.gates).len()
    }

    fn release_last(&self) {
        guard(&self.gates)
            .last()
            .expect("an analysis parked")
            .open();
    }
}

// --------------------------------------------------------------- fixtures

fn take(id: &str, name: &str) -> AudioTrack {
    AudioTrack {
        version_id: Some("v1".into()),
        ..AudioTrack::new(id, AudioTrackKind::Vocal, name, at()).with_audio(
            format!("/pool/{id}.wav"),
            0,
            1000,
            Vec::new(),
        )
    }
}

fn backing() -> AudioTrack {
    AudioTrack::new("acc", AudioTrackKind::Accompaniment, "Backing", at()).with_audio(
        "/pool/acc.wav",
        0,
        60000,
        Vec::new(),
    )
}

/// The engine played on to `ms`, and what the page does about it.
fn plays_to(h: &mut Harness, ms: u64) {
    h.vm().playback().engine().seek(Duration::from_millis(ms));
    let fx = h.screen.vm.playback_do(|p, host| {
        p.drain_engine_events(host);
    });
    let mut step = Step::new();
    h.screen.absorb(fx, &mut step);
    h.absorb(step);
}

/// A practice of `tracks` in one interpretation, "Interpretation 1".
fn practice(tracks: Vec<AudioTrack>) -> SongPractice {
    SongPractice {
        active_version_id: Some("v1".into()),
        versions: vec![Arc::new(TakeVersion::new("v1", "Interpretation 1", at()))],
        vocal_tracks: tracks.into_iter().map(Arc::new).collect(),
        timeline_duration_ms: 60000,
        ..SongPractice::new("p1", "Song", at(), at())
    }
}

/// How a page is put together.
struct Setup {
    practice: SongPractice,
    repo: Option<Arc<MemRepo>>,
    analyze: TakeAnalyzer,
    mic: Option<Arc<dyn MicRecorder>>,
    finalizer: Option<Arc<RecordingFinalizer>>,
    techniques: Vec<Technique>,
    /// The native engine (over [`GraphBindings`]) instead of the transport
    /// fake: what recording needs.
    graph: bool,
    /// Analyses with something in them (else nothing analyses).
    analyses: bool,
    /// What analyses the takes, over either.
    analyzer: Option<Arc<dyn SpectrogramAnalyses>>,
    /// Why nothing analyses, where nothing does.
    no_analysis: NoAnalysis,
    /// Whether the backing can be extracted from the original.
    separation: bool,
    /// Whether the first load runs before the page is handed over.
    settle: bool,
}

impl Default for Setup {
    fn default() -> Self {
        Setup {
            practice: practice(vec![take("t1", "Take 1")]),
            repo: None,
            analyze: ok_analyze(),
            mic: None,
            finalizer: None,
            techniques: Vec::new(),
            graph: false,
            analyses: false,
            analyzer: None,
            no_analysis: NoAnalysis::Unsupported,
            separation: false,
            settle: true,
        }
    }
}

// ----------------------------------------------------------- the harness

/// A page's fakes, and its view model's dependencies and options over them.
struct Fakes {
    repo: Arc<MemRepo>,
    files: Arc<FakeFiles>,
    engine: Arc<FakeEngine>,
    graph: Arc<GraphBindings>,
    finalizer: Arc<RecordingFinalizer>,
    save_panels: Arc<AtomicUsize>,
    deps: Deps,
    options: Options,
}

impl Fakes {
    /// The fakes `setup` asks for, over the app's `services`.
    fn new(setup: Setup, services: &Services) -> Self {
        let repo = setup
            .repo
            .unwrap_or_else(|| MemRepo::with(setup.practice.clone()));
        let files = Arc::new(FakeFiles::default());
        let engine = Arc::new(FakeEngine::default());
        let graph = Arc::new(GraphBindings::default());
        let finalizer = setup
            .finalizer
            .unwrap_or_else(|| Arc::new(RecordingFinalizer::for_testing()));
        let deps = Deps {
            repository: Arc::clone(&repo) as Arc<dyn SongPracticeRepository>,
            technique_repository: Arc::new(MemTechniques(Mutex::new(
                setup.techniques.into_iter().map(|t| (t, false)).collect(),
            ))),
            audio_files: Arc::clone(&files) as Arc<dyn AudioFiles>,
            spectrograms: setup.analyzer.unwrap_or_else(|| {
                if setup.analyses {
                    Arc::new(SmallAnalyses)
                } else {
                    Arc::new(NoSpectrograms(setup.no_analysis))
                }
            }),
            separation: Arc::new(FakeSourceSeparationService {
                available: setup.separation,
            }),
            app_settings: Arc::clone(&services.app_settings),
        };
        let save_panels = Arc::new(AtomicUsize::new(0));
        let options = Options {
            engine: Some(if setup.graph {
                EngineHandle::Graph(graph.service())
            } else {
                EngineHandle::Other(Arc::clone(&engine) as Arc<dyn PlaybackEngine>)
            }),
            edits: Some(Arc::new(FakeEdits)),
            finalizer: Some(Arc::clone(&finalizer)),
            probe_duration: Some(Arc::new(|_: &str| Ok(None))),
            save_location_picker: Some(Arc::new({
                let save_panels = Arc::clone(&save_panels);
                move |_: &str| {
                    save_panels.fetch_add(1, Ordering::SeqCst);
                    Ok(None)
                }
            })),
            analyze: Some(setup.analyze),
            mic: setup.mic,
            ..Options::default()
        };
        Fakes {
            repo,
            files,
            engine,
            graph,
            finalizer,
            save_panels,
            deps,
            options,
        }
    }
}

/// A finished piece of work, coming back to the UI thread; `counted` when
/// it ends work in flight (a take setup arrives while its start still runs).
struct Landing {
    counted: bool,
    message: Message,
}

/// How long work in flight has to land: only what never does takes this long,
/// on a machine that runs the whole suite at once too.
const LANDS_WITHIN: Duration = Duration::from_secs(60);

/// The page, its fakes, and what it asked for.
struct Harness {
    screen: SongPracticeDetailScreen,
    services: Services,
    repo: Arc<MemRepo>,
    files: Arc<FakeFiles>,
    engine: Arc<FakeEngine>,
    graph: Arc<GraphBindings>,
    finalizer: Arc<RecordingFinalizer>,
    /// How many save panels an export opened (each cancelled).
    save_panels: Arc<AtomicUsize>,
    tx: mpsc::Sender<Landing>,
    rx: mpsc::Receiver<Landing>,
    in_flight: usize,
    renders: VecDeque<(Render, RenderRequest)>,
    picks: Vec<(DropZone, Option<i64>)>,
    navigations: Vec<Navigation>,
    /// What was lost, for the app to say where the page cannot.
    failures: Vec<String>,
    dialog: Option<DialogRequest<Message>>,
    size: Size,
    /// The technique library the page reads.
    techniques: Arc<dyn TechniqueRepository>,
}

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

impl Harness {
    fn open(setup: Setup) -> Self {
        let services = Services::detached(Arc::new(Library::in_memory()), AppEnvironment::Dev);
        Self::open_on(setup, services)
    }

    /// [`Harness::open`] over `services` (another page's: the app's).
    fn open_on(setup: Setup, services: Services) -> Self {
        let settle = setup.settle;
        let Fakes {
            repo,
            files,
            engine,
            graph,
            finalizer,
            save_panels,
            deps,
            options,
        } = Fakes::new(setup, &services);
        let techniques = Arc::clone(&deps.technique_repository);
        let (screen, step) = SongPracticeDetailScreen::open("p1".into(), &services, deps, options);
        let (tx, rx) = mpsc::channel();
        let mut h = Harness {
            screen,
            services,
            repo,
            files,
            engine,
            graph,
            finalizer,
            save_panels,
            tx,
            rx,
            in_flight: 0,
            renders: VecDeque::new(),
            picks: Vec::new(),
            navigations: Vec::new(),
            failures: Vec::new(),
            dialog: None,
            size: Size::new(1440.0, 1000.0),
            techniques,
        };
        h.absorb(step);
        if settle {
            h.settle();
            assert!(h.vm().practice().is_some(), "loaded");
        }
        h
    }

    fn vm(&self) -> &SongPracticeDetailViewModel {
        self.screen.view_model()
    }

    fn practice(&self) -> &SongPractice {
        self.vm().practice().expect("loaded")
    }

    fn track(&self, id: &str) -> Arc<AudioTrack> {
        self.vm().track_by_id(id).expect("the track")
    }

    fn send(&mut self, message: Message) {
        let step = self.screen.handle(message);
        self.absorb(step);
    }

    fn spawn(&mut self, work: impl FnOnce() -> Message + Send + 'static) {
        self.in_flight += 1;
        let tx = self.tx.clone();
        thread::spawn(move || {
            let _ = tx.send(Landing {
                counted: true,
                message: work(),
            });
        });
    }

    /// Runs the page's work as the runtime would, keeps its renders, open
    /// panels, navigation and dialog (its timers and widget operations are
    /// not run).
    fn absorb(&mut self, step: Step) {
        for effect in step.work {
            self.run(effect);
        }
        self.renders.extend(step.renders);
        self.picks.extend(step.picks);
        self.failures.extend(step.update.failed);
        if let Some(navigation) = step.update.navigation {
            self.navigations.push(navigation);
        }
        if let Some(dialog) = step.update.dialog {
            self.dialog = Some(dialog);
        }
    }

    fn run(&mut self, effect: Effect) {
        match effect {
            Effect::Run(job) => self.spawn(move || Message::Job(Landed::new(job.run()))),
            Effect::Analysis(job) => self.spawn(move || Message::AnalysisJob(job.run())),
            Effect::AnalysisMicPermission => {
                self.spawn(|| Message::AnalysisMicPermission(true));
            }
            Effect::LaneHealRetry { .. } => {}
            Effect::StartRecording(job) => {
                let tx = self.tx.clone();
                self.spawn(move || {
                    Message::StartDone(job.run(move |request| {
                        let _ = tx.send(Landing {
                            counted: false,
                            message: Message::TakeSetup(request),
                        });
                    }))
                });
            }
            Effect::RecordingWork(job) => self.spawn(move || Message::RecordingJob(job.run())),
            Effect::FinalizeTake(op, run) => self.spawn(move || Message::Finalized(op, run.run())),
            Effect::FinalizeRetry { op, after } => self.spawn(move || {
                thread::sleep(after);
                Message::FinalizeRetry(op)
            }),
            // No wait: the timing is the screen's timer's.
            Effect::SaveRetry { .. } => self.spawn(|| Message::SaveRetry),
            Effect::LookAtFiles { .. } => self.spawn(|| Message::LookAtFiles),
            Effect::MonitorMicPermission => self.spawn(|| Message::MonitorPermission(true)),
            Effect::InterpretationsCleanUp(op, run) => {
                self.spawn(move || Message::CleanedUp(op, run.run()));
            }
            other => panic!("the page handles {other:?} itself"),
        }
    }

    fn land(&mut self, landing: Landing) {
        if landing.counted {
            self.in_flight -= 1;
        }
        self.send(landing.message);
    }

    /// Lands everything in flight, and the renders it asked for.
    fn settle(&mut self) {
        loop {
            while self.in_flight > 0 {
                let landing = self
                    .rx
                    .recv_timeout(LANDS_WITHIN)
                    .expect("work in flight never landed (a gate left shut?)");
                self.land(landing);
            }
            let Some((target, render)) = self.renders.pop_front() else {
                return;
            };
            self.send(rendered(&target, render.run()));
        }
    }

    /// Lands work until `cond` holds (work parked on a gate stays parked).
    fn pump_until(&mut self, cond: impl Fn(&Harness) -> bool) {
        let deadline = Instant::now() + LANDS_WITHIN;
        while !cond(self) {
            assert!(Instant::now() < deadline, "the condition never held");
            if let Ok(landing) = self.rx.recv_timeout(Duration::from_millis(2)) {
                self.land(landing);
            }
        }
    }

    /// Puts the playhead at `ms` (Dart's `position.value = ...`).
    fn at_ms(&mut self, ms: u64) {
        let step = {
            let fx = self
                .screen
                .vm
                .playback_do(|p, _| p.set_position(Duration::from_millis(ms)));
            let mut step = Step::new();
            self.screen.absorb(fx, &mut step);
            step
        };
        self.absorb(step);
    }

    /// The dialog the page asked for.
    fn dialog(&self) -> &Dialog {
        &self.dialog.as_ref().expect("a dialog is open").dialog
    }

    /// Closes the open dialog with `result`.
    fn answer(&mut self, result: DialogResult) {
        let request = self.dialog.take().expect("a dialog is open");
        self.send((request.on_result)(result));
    }

    /// Closes the open dialog with `result`, then runs the widget operations
    /// the page asks for on it as drawn (fresh: nothing holds the keyboard
    /// there, as nothing did under the dialog): the widget that then holds
    /// the keyboard, if any.
    fn answer_focusing(&mut self, result: DialogResult) -> Option<iced::widget::Id> {
        let request = self.dialog.take().expect("a dialog is open");
        let mut step = self.screen.handle((request.on_result)(result));
        let task = std::mem::replace(&mut step.update.task, Task::none());
        self.absorb(step);
        crate::ui::home::testing::focused_after(self.screen.view(), self.size, task)
    }

    fn ui(&self) -> Simulator<'_, Message> {
        Simulator::with_size(settings(), self.size, self.screen.view())
    }

    fn feed(&mut self, messages: Vec<Message>) {
        for m in messages {
            self.send(m);
        }
    }

    fn click_nth(&mut self, label: &str, n: usize) {
        // On screen: a dialog takes no press before.
        let shown = shown_now(self);
        let messages: Vec<Message> = {
            let mut ui = self.ui();
            let _ = ui.simulate(shown);
            ui.click(nth(label, n))
                .unwrap_or_else(|e| panic!("{label} #{n}: {e:?}"));
            ui.into_messages().collect()
        };
        self.feed(messages);
    }

    fn click(&mut self, label: &str) {
        self.click_nth(label, 0);
    }

    fn find(&self, label: &str) -> Option<Target> {
        self.ui().find(nth(label, 0)).ok()
    }

    fn shows(&self, label: &str) -> bool {
        self.find(label).is_some()
    }

    fn count(&self, label: &str) -> usize {
        (0..)
            .take_while(|&n| self.ui().find(nth(label, n)).is_ok())
            .count()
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
            events.push(live_ui::redraw());
            let _ = ui.simulate(events);
            ui.into_messages().collect()
        };
        self.feed(messages);
    }

    /// How many times the page left (popped, or went Home).
    fn leaves(&self) -> usize {
        self.navigations
            .iter()
            .filter(|n| matches!(n, Navigation::PopOrGo(Route::Home)))
            .count()
    }
}

/// The frames that put the page's dialog on screen, now, once its fade is
/// in (the page has handled a frame past its end): it takes no press
/// before.
fn shown_now(h: &mut Harness) -> Vec<IcedEvent> {
    use crate::ui::core::widgets::confirm_dialog::{testing, TRANSITION};
    h.send(Message::DialogFrame(Instant::now() + TRANSITION));
    testing::shown(Instant::now()).to_vec()
}

impl Drop for Harness {
    fn drop(&mut self) {
        if !thread::panicking() {
            self.screen.dispose(&self.services);
        }
    }
}

// ------------------------------------------------------- the pure parts

#[test]
fn only_what_the_engine_decodes_counts_as_audio() {
    for ok in ["a.wav", "/x/B.MP3", "c.m4a", "d.aiff", "e.caf", "f.oga"] {
        assert!(is_audio_path(ok), "{ok}");
    }
    // Opus and WMA had no decoder: each drop failed later, unconverted.
    for no in ["a.opus", "b.wma", "lyrics.txt", "noext", "dir.wav/"] {
        assert!(!is_audio_path(no), "{no}");
    }
}

#[test]
fn a_horizontal_swipe_or_shift_wheel_pans_the_view() {
    // iced's positive x scrolls the content right: Flutter's delta is its
    // negation.
    assert_eq!(
        view::wheel_pan_ms(-60.0, 0.0, false, 600.0, 60000),
        Some(6000)
    );
    assert_eq!(
        view::wheel_pan_ms(0.0, 30.0, true, 600.0, 60000),
        Some(-3000)
    );
    // Plain vertical scroll falls through to the list.
    assert_eq!(view::wheel_pan_ms(0.0, 30.0, false, 600.0, 60000), None);
    assert_eq!(view::wheel_pan_ms(-60.0, 0.0, false, 0.0, 60000), None);
}

// A muted bus's lane kept the full-strength waveform of what fed it while
// the master went silent; a muted take's clips dim.
#[test]
fn a_muted_or_solo_silenced_bus_lane_dims_as_a_muted_take() {
    use crate::ui::song_practice_detail::view_model::mixer_controller::resolve_solo;
    use vocara_model::models::audio_fx::TrackFx;
    use vocara_model::models::fx_bus::FxBus;
    let bus = |id: &str, muted: bool, soloed: bool| FxBus {
        muted,
        soloed,
        ..FxBus::new(id, id, TrackFx::flat())
    };
    let none: [AudioTrack; 0] = [];
    let buses = [bus("a", true, false), bus("b", false, false)];
    let solo = resolve_solo(&none, &buses);
    assert!(view::bus_unheard(&buses[0], &solo), "muted");
    assert!(!view::bus_unheard(&buses[1], &solo));
    // Another bus soloed silences it, as a solo silences the other takes.
    let buses = [bus("a", false, false), bus("b", false, true)];
    let solo = resolve_solo(&none, &buses);
    assert!(view::bus_unheard(&buses[0], &solo), "silenced by b's solo");
    assert!(!view::bus_unheard(&buses[1], &solo));
    // Dimmed by as much as a muted take's waveform.
    use crate::ui::core::theme::clip;
    let take = (clip::WAVEFORM_MUTED * clip::MUTED_OPACITY) / clip::WAVEFORM;
    let lane = view::envelope_opacity(true) / view::envelope_opacity(false);
    assert!((lane - take).abs() < 1e-6, "{lane} vs {take}");
    assert_eq!(view::envelope_opacity(false), view::ENVELOPE_OPACITY);
}

// The loop's edges ran through a folded-out take's lane tabs ("Tec|hniques")
// and its lanes' "No audio in this take yet.": a row's edges now break
// around its text.
#[test]
fn a_rows_loop_edges_break_around_its_text() {
    use crate::ui::core::widgets::studio_text::studio_text;
    use crate::ui::song_practice_detail::widgets::live_ui::LiveUi;
    use crate::ui::song_practice_detail::widgets::track_row::TIMELINE_H_MARGIN;
    use iced::widget::{column, row, Space};
    use iced::Length;
    crate::ui::core::theme::font::install();
    let x0 = TIMELINE_H_MARGIN + track_row::TRACK_HEADER_W;
    let size = Size::new(x0 + 1000.0, 60.0);
    // A label from 400 px into the timeline part, 20 px down, under a loop
    // starting at `start_ms` (1 px a 10 ms).
    let view = |start_ms: i64| -> Element<'static, Message> {
        let label = row![
            Space::new().width(x0 + 400.0),
            studio_text("Techniques").size(11.0)
        ];
        view::banded(
            column![Space::new().height(20), label]
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            view::SectionPlayhead {
                position_ms: -1,
                span_ms: 10_000,
                view_start_ms: 0,
                loop_range: Some((start_ms, 9_000)),
            },
        )
    };
    // Its start edge 410 px in, through the label; and one 400 px in, which
    // tints that column all the same but draws no edge down it.
    let through = LiveUi::new(size).snapshot(view(4_100));
    let beside = LiveUi::new(size).snapshot(view(4_000));
    let edge = (x0 + 410.0) as usize;
    let drawn = |y: usize| through.pixel(edge, y) != beside.pixel(edge, y);
    assert!(drawn(5) && drawn(55), "the edge above and below the label");
    assert!((19..32).all(|y| !drawn(y)), "no edge across the label");
}

// Over a take's lane tabs scrolled sideways (a narrow window), the loop's
// edge broke where a tab's label was before the tabs scrolled and ran
// through it where it is drawn: "Tec|hniques" again.
#[test]
fn a_rows_loop_edges_break_around_its_text_where_a_scroll_moved_it() {
    use crate::ui::core::widgets::fading_scrollbar::scrollable;
    use crate::ui::core::widgets::studio_text::studio_text;
    use crate::ui::song_practice_detail::widgets::live_ui::{self, LiveUi};
    use crate::ui::song_practice_detail::widgets::track_row::TIMELINE_H_MARGIN;
    use iced::widget::{column, row, Space};
    use iced::Length;
    crate::ui::core::theme::font::install();
    let x0 = TIMELINE_H_MARGIN + track_row::TRACK_HEADER_W;
    let size = Size::new(x0 + 1000.0, 60.0);
    // A label 600 px into the timeline part of a strip that scrolls
    // sideways, 20 px down, under a loop starting at `start_ms` (1 px a
    // 10 ms).
    let view = |start_ms: i64| -> Element<'static, Message> {
        let tabs = row![
            Space::new().width(x0 + 600.0),
            studio_text("Techniques").size(11.0),
            Space::new().width(1000),
        ];
        let strip = scrollable(tabs).horizontal().width(Length::Fill).height(20);
        view::banded(
            column![Space::new().height(20), strip]
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            view::SectionPlayhead {
                position_ms: -1,
                span_ms: 10_000,
                view_start_ms: 0,
                loop_range: Some((start_ms, 9_900)),
            },
        )
    };
    // The strip scrolled 200 px on: the label is drawn 400 px in. A scroll
    // lays nothing out again.
    let scrolled = |start_ms: i64| {
        LiveUi::new(size).snapshot_after(
            view(start_ms),
            [
                live_ui::move_to(x0 + 500.0, 30.0),
                live_ui::scroll(-200.0, 0.0),
            ],
        )
    };
    // An edge at `x` px in, against one 10 px before it, which tints that
    // column all the same but draws no edge down it.
    let drawn_at = |x: f32| {
        let (through, beside) = (
            scrolled((x * 10.0) as i64),
            scrolled((x * 10.0) as i64 - 100),
        );
        let column = (x0 + x) as usize;
        move |y: usize| through.pixel(column, y) != beside.pixel(column, y)
    };
    let at_the_label = drawn_at(410.0);
    assert!(at_the_label(5) && at_the_label(55), "above and below it");
    assert!(
        (19..32).all(|y| !at_the_label(y)),
        "no edge across the label where it is drawn"
    );
    let where_it_was = drawn_at(610.0);
    assert!(
        (5..56).all(where_it_was),
        "an edge down the whole row where the label was"
    );
}

// The loop's tint and edges went under a take's clips, its spectrogram and
// its lanes' canvases, each drawn in a layer of its own over the row's: they
// showed only between the clips.
#[test]
fn a_rows_loop_band_draws_over_what_the_row_draws_in_layers() {
    use crate::ui::core::theme::fill;
    use crate::ui::song_practice_detail::widgets::live_ui::LiveUi;
    use crate::ui::song_practice_detail::widgets::track_row::TIMELINE_H_MARGIN;
    use iced::widget::{container, stack, Space};
    use iced::{Color, Length};
    let x0 = TIMELINE_H_MARGIN + track_row::TRACK_HEADER_W;
    let size = Size::new(x0 + 1000.0, 60.0);
    // An opaque box over the whole row, in a stack's layer as a clip is,
    // under a loop from 400 px into the timeline part (1 px a 10 ms).
    let view = |looping: bool| -> Element<'static, Message> {
        let clip = container(Space::new())
            .width(Length::Fill)
            .height(Length::Fill)
            .style(fill(Color::from_rgb8(0x40, 0x48, 0x50)));
        view::banded(
            stack![Space::new().width(Length::Fill).height(Length::Fill), clip].into(),
            view::SectionPlayhead {
                position_ms: -1,
                span_ms: 10_000,
                view_start_ms: 0,
                loop_range: looping.then_some((4_000, 9_000)),
            },
        )
    };
    let plain = LiveUi::new(size).snapshot(view(false));
    let looped = LiveUi::new(size).snapshot(view(true));
    let (edge, inside, outside) = (
        (x0 + 400.0) as usize,
        (x0 + 600.0) as usize,
        (x0 + 200.0) as usize,
    );
    assert_ne!(
        looped.pixel(inside, 30),
        plain.pixel(inside, 30),
        "the tint over the box"
    );
    assert_ne!(
        looped.pixel(edge, 30),
        looped.pixel(inside, 30),
        "the edge over the box"
    );
    assert_eq!(looped.pixel(outside, 30), plain.pixel(outside, 30));
}

// The timeline's scrollbar lies over the last 12 px of the lanes: it covered
// the end of "New bus", and took a press there.
#[test]
fn a_section_rows_controls_end_before_the_scrollbar() {
    use crate::ui::song_practice_detail::widgets::analysis_lanes::SCROLLBAR_ROOM;
    crate::ui::core::theme::font::install();
    let width = 600.0;
    let playhead = view::SectionPlayhead {
        position_ms: 0,
        span_ms: 10_000,
        view_start_ms: 0,
        loop_range: None,
    };
    for header in [view::buses_header, |at| view::backing_header(false, at)] {
        let mut ui = LiveUi::new(Size::new(width, view::SECTION_ROW_HEIGHT));
        let frame = ui.snapshot(header(playhead));
        // Above the line under the row.
        let drawn = |x: &usize| (0..28).any(|y| frame.pixel(*x, y) != frame.pixel(599, 0));
        let end = (0..600).rev().find(drawn).expect("the controls");
        assert!(end as f32 <= width - SCROLLBAR_ROOM, "they end at {end}");
        assert!(end as f32 > width - 30.0, "they end at {end}");
    }
}

// The playhead and the loop's edges ran through a section row's controls
// ("Backing track | Original", "New take", the interpretation pop-up):
// they now pass under the row, clear of its controls.
#[test]
fn a_section_rows_lines_stay_clear_of_its_controls() {
    use crate::ui::core::theme::Studio;
    use iced::{Color, Rectangle};
    let lines = |position_ms: i64| view::SectionPlayhead {
        position_ms,
        span_ms: 10_000,
        view_start_ms: 0,
        loop_range: Some((2000, 9000)),
    };
    // The timeline part from x 100, 1000 px wide; the controls at 580..640.
    let part = Rectangle::new(Point::new(100.0, 0.0), Size::new(1000.0, 30.0));
    let controls = Some(Rectangle::new(
        Point::new(580.0, 4.0),
        Size::new(60.0, 22.0),
    ));
    let playheads = |marks: &[(Rectangle, Color)]| {
        marks
            .iter()
            .filter(|m| m.1 == Studio::PLAYHEAD)
            .map(|m| m.0.x)
            .collect::<Vec<_>>()
    };
    // Under the controls (x 600): not drawn; clear of them (x 200): drawn.
    let under = view::section_marks(lines(5000), part, controls, view::Tint::Clear);
    assert!(playheads(&under).is_empty(), "{under:?}");
    let clear = view::section_marks(lines(1000), part, controls, view::Tint::Clear);
    assert_eq!(playheads(&clear), [200.0]);
    // The loop's edges (x 300 and 1000) and its tint, clear of them too.
    let edges: Vec<f32> = clear
        .iter()
        .filter(|m| m.0.width == 1.0 && m.1 != Studio::PLAYHEAD)
        .map(|m| m.0.x)
        .collect();
    assert_eq!(edges, [300.0, 1000.0]);
    let looped = view::SectionPlayhead {
        loop_range: Some((2000, 5000)),
        ..lines(1000)
    };
    let marks = view::section_marks(looped, part, controls, view::Tint::Clear);
    assert!(
        !marks.iter().any(|m| m.0.width == 1.0 && m.0.x == 600.0),
        "the edge under the controls: {marks:?}"
    );
    // A row with no controls (Master's) draws every line.
    let marks = view::section_marks(lines(5000), part, None, view::Tint::Clear);
    assert_eq!(playheads(&marks), [600.0]);
    // The loop's tint showed through a ghost button ("New bus"), its edge
    // splitting it: it stops either side of the controls as the lines do.
    let tint = crate::ui::core::theme::alpha(Studio::ACCENT, 0.05);
    let tints: Vec<(f32, f32)> =
        view::section_marks(lines(5000), part, controls, view::Tint::Clear)
            .iter()
            .filter(|m| m.1 == tint)
            .map(|m| (m.0.x, m.0.width))
            .collect();
    assert_eq!(tints, [(300.0, 276.0), (644.0, 356.0)]);
}

// The loop's tint drew over a take's lane tabs, its edge splitting a tab in
// two as it split "New bus": it keeps off the tabs' faces, over the rest of
// the row.
#[test]
fn a_rows_loop_tint_keeps_off_its_lane_tabs() {
    use crate::ui::core::widgets::fading_scrollbar::scrollable;
    use crate::ui::core::widgets::studio_text::studio_text;
    use crate::ui::song_practice_detail::widgets::live_ui::LiveUi;
    use crate::ui::song_practice_detail::widgets::track_row::TIMELINE_H_MARGIN;
    use iced::widget::{column, row, Space};
    use iced::Length;
    crate::ui::core::theme::font::install();
    let x0 = TIMELINE_H_MARGIN + track_row::TRACK_HEADER_W;
    let size = Size::new(x0 + 1000.0, 60.0);
    // A tab's label 600 px into the timeline part, in a 20 px strip that
    // scrolls sideways, 20 px down; the loop over the whole part, or none.
    let view = |looping: bool| -> Element<'static, Message> {
        let tabs = row![
            Space::new().width(x0 + 600.0),
            studio_text("Techniques").size(11.0),
            Space::new().width(1000),
        ];
        let strip = scrollable(tabs).horizontal().width(Length::Fill).height(20);
        view::banded(
            column![Space::new().height(20), strip]
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
            view::SectionPlayhead {
                position_ms: -1,
                span_ms: 10_000,
                view_start_ms: 0,
                loop_range: looping.then_some((0, 9_900)),
            },
        )
    };
    let plain = LiveUi::new(size).snapshot(view(false));
    let looped = LiveUi::new(size).snapshot(view(true));
    let at = |x: f32, y: usize| {
        (
            looped.pixel((x0 + x) as usize, y),
            plain.pixel((x0 + x) as usize, y),
        )
    };
    // The tab's face (its padding left of the label): untinted.
    let (tinted, bare) = at(596.0, 30);
    assert_eq!(tinted, bare, "the tab's face");
    // Beside the tab, and above it: tinted.
    let (tinted, bare) = at(300.0, 30);
    assert_ne!(tinted, bare, "beside the tab");
    let (tinted, bare) = at(600.0, 5);
    assert_ne!(tinted, bare, "above the tab");
}

// With Loop on over a practice with no take yet, the loop's tint left an
// untinted dark box round "Record a take, drag in vocal audio, or click to
// browse", as it did round the backing's hint. The page draws both hints
// alike: the tint runs on under this one too.
#[test]
fn the_loops_tint_runs_under_the_empty_takes_hint_on_the_page() {
    const HINT: &str = "Record a take, drag in vocal audio, or click to browse";
    let mut p = practice(Vec::new());
    p.accompaniment = Some(Arc::new(backing()));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let line = h.find(HINT).expect("the takes' hint").bounds();
    let under = (line.center_x() as usize, line.y as usize - 1);
    let beside = ((line.x + line.width + 40.0) as usize, line.y as usize - 1);
    let plain = LiveUi::new(h.size).snapshot(h.screen.view());
    h.send(Message::Transport(
        detail_transport_bar::Message::ToggleLoop,
    ));
    assert!(h.vm().playback().loop_state().0, "Loop on");
    let looped = LiveUi::new(h.size).snapshot(h.screen.view());
    assert_ne!(
        looped.pixel(beside.0, beside.1),
        plain.pixel(beside.0, beside.1),
        "beside it, tinted"
    );
    assert_eq!(
        looped.pixel(under.0, under.1),
        looped.pixel(beside.0, beside.1),
        "under it, as beside it"
    );
}

#[test]
fn a_band_less_its_holes_is_covered_by_the_rest() {
    use iced::Rectangle;
    let band = Rectangle::new(Point::new(0.0, 0.0), Size::new(100.0, 40.0));
    let hole = Rectangle::new(Point::new(40.0, 10.0), Size::new(20.0, 10.0));
    let pieces = view::band_pieces(band, &[hole]);
    let area: f32 = pieces.iter().map(|p| p.width * p.height).sum();
    assert_eq!(area, 100.0 * 40.0 - 20.0 * 10.0);
    assert!(pieces.iter().all(|p| p
        .intersection(&hole)
        .is_none_or(|i| i.width * i.height == 0.0)));
    // No hole: the band whole.
    assert_eq!(view::band_pieces(band, &[]), [band]);
}

// ------------------------------------------------- loading and its errors

// home_reopen_test: 'a practice that cannot be loaded still has a way back'
// (the page side; the app's is in `through_the_app`). Loading and load
// failure showed no transport bar, so no back control.
#[test]
fn a_practice_that_cannot_be_loaded_says_so_and_has_a_way_back() {
    let repo = Arc::new(MemRepo::default());
    repo.s().unreadable = true;
    let mut h = Harness::open(Setup {
        repo: Some(repo),
        settle: false,
        ..Setup::default()
    });
    // Loading: a spinner under the toolbar with its back button.
    assert!(h.vm().load_running());
    assert!(h.shows("Back"));
    h.settle();
    assert!(h.shows(NOT_LOADED));
    h.click("Back");
    assert_eq!(h.leaves(), 1);
}

// ------------------------------------------------------- the takes header

/// The page at the 960 px minimum window: with both side panels open the
/// centre pane is 388 px wide.
fn narrow(name: &str) -> Harness {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.versions = vec![Arc::new(TakeVersion::new("v1", name, at()))];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.size = Size::new(960.0, 700.0);
    h
}

/// The centre pane's right edge in a narrow page.
const CENTRE_RIGHT: f32 =
    960.0 - crate::ui::song_practice_detail::widgets::lyrics_panel::PANEL_WIDTH;

/// The interpretation pop-up's chevron's right edge (the pop-up reading
/// `name`): its label, the 8 px gap and the 10 px chevron on from it.
fn dropdown_chevron_right(h: &Harness, name: &str) -> f32 {
    let row = h.find("Vocal takes").expect("the takes header").bounds();
    let label = (0..)
        .map_while(|n| h.ui().find(nth(name, n)).ok())
        .map(|t| t.bounds())
        .find(|b| (b.center_y() - row.center_y()).abs() < 12.0)
        .expect("the pop-up's label");
    label.x + label.width + 8.0 + 10.0
}

// takes_header_test: at the smallest window a user-named interpretation of a
// little over a dozen characters overflowed the row and clipped the
// dropdown's chevron off its right edge.
#[test]
fn a_long_interpretation_name_gives_way_instead_of_overflowing() {
    let h = narrow("Powerful belt, second verse");
    assert!(h.shows("Powerful belt, second verse"));
    let chevron = dropdown_chevron_right(&h, "Powerful belt, second verse");
    assert!(
        chevron <= CENTRE_RIGHT - 10.0 - 6.0 + 0.5,
        "the chevron stays inside the row: {chevron}"
    );
}

#[test]
fn the_dropdown_stays_flush_right() {
    let h = narrow("Tender");
    let chevron = dropdown_chevron_right(&h, "Tender");
    assert!(CENTRE_RIGHT - chevron < 40.0, "{chevron}");
}

// -------------------------------------------------------- the transport

// detail_arrange_journey: 'the transport toggles play ↔ pause' and 'the stop
// button halts playback and resets the icon to play'.
#[test]
fn the_transport_toggles_play_and_pause_and_stop_resets_it() {
    let mut h = Harness::open(Setup::default());
    assert!(h.shows("Play"), "starts paused");
    h.click("Play");
    assert!(h.vm().playback().is_playing(), "the engine's event drained");
    assert!(h.shows("Pause"));
    h.click("Pause");
    assert!(h.shows("Play"));

    h.click("Play");
    assert!(h.shows("Pause"));
    h.click("Stop");
    assert!(!h.vm().playback().is_playing());
    assert!(h.shows("Play"));
    assert!(!*guard(&h.engine.playing));
}

// --------------------------------------------------------------- the dock

// detail_arrange_journey: 'the bottom analysis dock opens'.
#[test]
fn the_bottom_dock_opens_and_closes() {
    let mut h = Harness::open(Setup::default());
    assert!(
        h.shows(bottom_dock::toggle_label(false, DockTab::AnalysisSummary)),
        "starts closed"
    );
    h.click(bottom_dock::toggle_label(false, DockTab::AnalysisSummary));
    assert!(h.vm().analysis().dock_open());
    assert!(h.shows(bottom_dock::toggle_label(true, DockTab::AnalysisSummary)));
    // A tab opens the dock on it.
    h.click(bottom_dock::toggle_label(true, DockTab::AnalysisSummary));
    assert!(!h.vm().analysis().dock_open());
    h.click("Mixer");
    assert!(h.vm().analysis().dock_open());
    assert_eq!(h.vm().analysis().dock_tab(), DockTab::Mixer);
    assert!(h.shows("Stereo Out"), "the mixer desk's master strip");
    // Over the mixer the chevron hides the mixer, not an analysis panel.
    assert!(h.shows("Hide mixer"));
    assert!(!h.shows("Hide analysis panel"));
    h.click("Hide mixer");
    assert!(!h.vm().analysis().dock_open());
    assert!(h.shows("Show mixer"));
}

// The Vocal tract tab: its strip tab opens it on the take, which its header
// names; the screen feeds it a pose (the seam's), and frames run only while
// the figure moves.
#[test]
fn the_vocal_tract_tab_shows_the_selected_take_and_its_shape() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::Select,
    });
    h.click("Vocal tract");
    assert!(h.vm().analysis().dock_open());
    assert_eq!(h.vm().analysis().dock_tab(), DockTab::VocalTract);
    assert!(h.vm().analysis().active_tab_supports_live());
    for shown in ["Take 1", "2D", "3D", "Jaw", "Tongue height", "Vocal folds"] {
        assert!(h.shows(shown), "{shown}");
    }
    // The tab's own Take / Live control; none in the strip.
    assert!(h.find("Live").is_some());
    // The tab asked for the take's track (its metrics, then the track, on
    // workers). This harness's take has no audio to analyze: the panel says
    // there is nothing to read rather than waiting on it.
    h.settle();
    h.send(Message::Dock(bottom_dock::Message::VocalTract(
        vocal_tract_view::Message::SetView(vocal_tract_view::TractView::TwoD),
    )));
    assert_eq!(
        h.screen.vocal_tract.readouts().status,
        vocal_tract_view::readouts::Status::Unavailable(Some(NoAnalysis::Unsupported))
    );
    assert!(h.shows("No analysis for this take, so no shape to show."));
    assert!(!h.screen.vocal_tract.shown().voiced);
    assert!(!h.screen.vocal_tract.animating(), "settled: no frames");
    h.send(Message::Dock(bottom_dock::Message::VocalTract(
        vocal_tract_view::Message::SetView(vocal_tract_view::TractView::ThreeD),
    )));
    assert_eq!(
        h.screen.vocal_tract.view(),
        vocal_tract_view::TractView::ThreeD
    );
    assert!(h.shows("Drag to turn \u{b7} scroll to zoom"));
}

/// The backing selected with the tab on Take: there is no take to read, so
/// the tab says so (it waited on "Reading this take" forever once: the
/// analysis has no subject for a backing).
#[test]
fn the_vocal_tract_tab_reads_no_take_from_the_backing() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.accompaniment = Some(Arc::new(backing()));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "acc".into(),
        message: track_row::Message::Select,
    });
    h.click("Vocal tract");
    h.settle();
    h.send(Message::Dock(bottom_dock::Message::VocalTract(
        vocal_tract_view::Message::SetView(vocal_tract_view::TractView::TwoD),
    )));
    assert_eq!(
        h.screen.vocal_tract.readouts().status,
        vocal_tract_view::readouts::Status::Backing
    );
    // As every Live tab says it.
    assert!(
        h.shows(&crate::ui::song_practice_detail::widgets::voiceprint_view::backing_selected(true))
    );
    // Its header names the backing: it read "No take selected" over that,
    // as if no track were.
    assert!(!h.shows("No take selected"));
}

/// The header names the track the tab reads, the backing as a take.
#[test]
fn the_vocal_tract_header_names_the_selected_backing() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    let mut acc = backing();
    acc.display_name = "Band mix".into();
    p.accompaniment = Some(Arc::new(acc));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "acc".into(),
        message: track_row::Message::Select,
    });
    h.click("Vocal tract");
    h.settle();
    let with_the_tab = h.count("Band mix");
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
        DockTab::AnalysisSummary,
    )));
    assert_eq!(with_the_tab, h.count("Band mix") + 1, "the header's");
}

/// The backing kept its waveform, and Play ran along it without a sound or a
/// word.
#[test]
fn play_says_that_the_backings_audio_file_is_missing() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    let mut acc = backing();
    acc.clips[0].audio_file_path = "asset://a".into();
    p.accompaniment = Some(Arc::new(acc));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    assert_eq!(h.screen.snack(), None);
    h.click("Play");
    h.settle();
    assert!(h.vm().playback().is_playing(), "the take is heard");
    let said = "The audio file of the backing track is missing.";
    assert_eq!(h.screen.snack(), Some(said));
}

/// A take whose audio file is gone, or one too long to analyze, read
/// "Analysis is available for recorded takes (WAV)." in every tab and "Pitch
/// is available for recorded WAV takes." in its lane, though it is a recorded
/// WAV take, and so did one of a high sample rate, one whose file broke off in
/// the reading and one with nothing in it. Each says why there is none.
#[test]
fn a_take_with_no_analysis_says_why_in_every_tab_and_lane() {
    for (why, said) in [
        (
            NoAnalysis::Missing,
            "This take\u{2019}s audio file is missing.",
        ),
        (
            NoAnalysis::TooLong,
            "Takes longer than 1 hour are not analyzed.",
        ),
        (
            NoAnalysis::SampleRate,
            "Only takes of 8 to 384 kHz are analyzed.",
        ),
        (
            NoAnalysis::Unreadable,
            "This take\u{2019}s audio file can\u{2019}t be read.",
        ),
        (
            NoAnalysis::Damaged,
            "This take\u{2019}s audio file is damaged.",
        ),
        (NoAnalysis::Failed, "This take couldn\u{2019}t be analyzed."),
    ] {
        let mut h = Harness::open(Setup {
            no_analysis: why,
            ..Setup::default()
        });
        let row = |message| Message::Row {
            track_id: "t1".into(),
            message,
        };
        h.send(row(track_row::Message::Select));
        for tab in DockTab::ALL {
            if tab == DockTab::Mixer {
                continue;
            }
            h.send(Message::Dock(bottom_dock::Message::ShowDockTab(tab)));
            h.settle();
            let live = format!("{said}\n{}", voiceprint_view::LIVE_HINT);
            assert!(h.shows(said) || h.shows(&live), "{why:?} in {tab:?}");
        }
        // The lanes, with the dock shut.
        h.send(Message::Dock(bottom_dock::Message::ToggleDock));
        assert_eq!(h.count(said), 0, "{why:?}, before the lanes");
        h.send(row(track_row::Message::ToggleExpand));
        for lane in [
            AnalysisLane::Loudness,
            AnalysisLane::Spectrogram,
            AnalysisLane::Power,
        ] {
            h.send(Message::Lanes {
                track_id: "t1".into(),
                message: analysis_lanes::Message::ToggleLane {
                    track_id: "t1".into(),
                    lane,
                },
            });
        }
        h.settle();
        assert_eq!(h.count(said), 4, "{why:?} in the lanes");
    }
}

/// An empty take selected: the Vocal tract tab said "No take selected" of
/// it. It names the take and says it has no audio yet, as every tab does.
#[test]
fn the_vocal_tract_tab_says_an_empty_take_has_no_audio_yet() {
    let mut empty = take("t2", "Take 2");
    empty.clips.clear();
    let mut h = Harness::open(Setup {
        practice: practice(vec![take("t1", "Take 1"), empty]),
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "t2".into(),
        message: track_row::Message::Select,
    });
    h.click("Vocal tract");
    h.settle();
    h.send(Message::Dock(bottom_dock::Message::VocalTract(
        vocal_tract_view::Message::SetView(vocal_tract_view::TractView::TwoD),
    )));
    assert_eq!(
        h.screen.vocal_tract.readouts().status,
        vocal_tract_view::readouts::Status::NoAudio
    );
    // As every Live tab says it, in the middle of the tab, under its header
    // (it sat low in the readouts' column, out of view on a short dock).
    assert!(h.shows(&voiceprint_view::nothing_to_show(
        &h.track("t2"),
        None,
        true
    )));
    assert!(!h.shows("No take selected"));
    assert!(!h.shows("No audio"), "nothing in the readouts' column");
}

/// Every file as [`SmallAnalyses`], but for these metrics.
struct Measured(Arc<VoiceMetrics>);

impl SpectrogramAnalyses for Measured {
    fn compute_from_file(
        &self,
        path: &str,
        params: AnalysisParams,
        wanted: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<Spectrogram>>> {
        SmallAnalyses.compute_from_file(path, params, wanted)
    }

    fn compute_metrics_from_file(
        &self,
        _: &str,
        _: AnalysisParams,
        _: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<VoiceMetrics>>> {
        Ok(Some(Arc::clone(&self.0)))
    }

    fn compute_both_from_file(
        &self,
        path: &str,
        params: AnalysisParams,
        wanted: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<TakeAnalysisBundle>> {
        let both = SmallAnalyses.compute_both_from_file(path, params, wanted)?;
        Ok(both.map(|both| TakeAnalysisBundle {
            metrics: Some(Arc::clone(&self.0)),
            ..both
        }))
    }
}

/// Of a silent take the Vocal tract tab said "Resting. No voice at the
/// playhead.", as if there were one elsewhere in it; the others that it is
/// silent.
#[test]
fn the_vocal_tract_tab_says_what_the_others_say_of_a_take_with_no_voice() {
    let quiet = |loudness: f32| {
        let mut m = (*small_metrics()).clone();
        m.f0.fill(f32::NAN);
        m.active.fill(0);
        m.loudness.fill(loudness);
        m
    };
    // One frame of it sung, which is not at the playhead.
    let mut sung = quiet(-20.0);
    (sung.f0[7], sung.active[7]) = (220.0, 1);
    for (metrics, said) in [
        (quiet(-180.0), Some("This recording is silent.")),
        (quiet(-20.0), Some("No singing found in this recording.")),
        (sung, None),
    ] {
        let mut h = Harness::open(Setup {
            analyzer: Some(Arc::new(Measured(Arc::new(metrics)))),
            ..Setup::default()
        });
        h.send(Message::Row {
            track_id: "t1".into(),
            message: track_row::Message::Select,
        });
        h.click("Vocal tract");
        h.settle();
        h.send(Message::Dock(bottom_dock::Message::VocalTract(
            vocal_tract_view::Message::SetView(vocal_tract_view::TractView::TwoD),
        )));
        let elsewhere = "No voice at the playhead.";
        assert_eq!(h.shows(elsewhere), said.is_none(), "{said:?}");
        let Some(said) = said else { continue };
        let said = format!("{said}\n{}", voiceprint_view::LIVE_HINT);
        for tab in [DockTab::VocalTract, DockTab::Vibrato] {
            h.send(Message::Dock(bottom_dock::Message::ShowDockTab(tab)));
            h.settle();
            assert!(h.shows(&said), "{said} in {tab:?}");
        }
    }
}

// playhead_repaint_test: 'a dock taller than the window leaves the timeline
// whole'. The dragged height is clamped to a fixed range, not to the window:
// on a short window a tall dock collapsed the timeline.
#[test]
fn a_dock_taller_than_the_window_leaves_the_timeline_whole() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
        DockTab::Mixer,
    )));
    // As tall as a drag lets it get.
    h.send(Message::Dock(bottom_dock::Message::Resize(10_000.0)));
    h.size = Size::new(1440.0, 560.0);
    let transport = h
        .find("Back")
        .expect("the transport's back chevron")
        .bounds();
    let tabs = h.find("Mixer").expect("the dock's tab strip").bounds();
    // The timeline keeps its least height between the transport and the
    // dock's tab strip (under the grabber), and the dock's bottom shows.
    let transport_bottom = transport.y + transport.height;
    assert!(
        tabs.y - transport_bottom >= MIN_TIMELINE_HEIGHT,
        "{transport:?} {tabs:?}"
    );
    assert!(
        tabs.y + bottom_dock::TAB_BAR_HEIGHT <= h.size.height,
        "the dock's bottom shows: {tabs:?}"
    );
}

// playhead_repaint_test: 'a dock resize counts every move, even several in
// one frame' — each move takes the edge to where the pointer is.
#[test]
fn a_dock_resize_counts_every_move_even_several_in_one_frame() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
        DockTab::Mixer,
    )));
    let before = h.vm().analysis().dock_height();
    let edge = |h: &mut Harness| {
        let tabs = h.find("Mixer").expect("the dock's tab strip").bounds();
        tabs.center_y() - (bottom_dock::TAB_BAR_HEIGHT + bottom_dock::HANDLE_HEIGHT) / 2.0
    };
    let from = edge(&mut h);
    // All of one batch, built from the same view.
    let moves = [-10.0, -25.0].map(|dy| live_ui::move_to(700.0, from + dy));
    let mut ui = LiveUi::new(h.size);
    let mut events = vec![live_ui::move_to(700.0, from), live_ui::press()];
    events.extend(moves);
    events.push(live_ui::release());
    let sent = ui.run(h.screen.view(), events);
    h.feed(sent);
    assert_eq!(h.vm().analysis().dock_height(), before + 25.0);
    assert_eq!(edge(&mut h), from - 25.0, "under the pointer");
}

// The dock came back closed on every practice opened and after every
// relaunch, its height and tab lost. A DAW keeps its layout: the dock is
// kept for the app (`settings/dock.json`), and each practice opens on it.
#[test]
fn a_practice_opens_on_the_dock_as_the_last_one_left_it() {
    use crate::ui::song_practice_detail::view_model::dock_layout::DockLayout;
    let mut h = Harness::open(Setup::default());
    assert!(!h.vm().analysis().dock_open(), "nothing kept yet: closed");
    assert_eq!(h.services.dock_layout.layout(), None);
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
        DockTab::Mixer,
    )));
    let taller = h.vm().analysis().dock_height() + 60.0;
    h.send(Message::Dock(bottom_dock::Message::Resize(taller)));
    let left = h.vm().analysis().dock_layout();
    assert!(left.open && left.tab == DockTab::Mixer && left.height > 300.0);
    assert_eq!(h.services.dock_layout.layout(), Some(left), "kept");

    // The next practice (or the next run, reading the file) opens on it.
    let next = Harness::open_on(Setup::default(), h.services.clone());
    assert_eq!(next.vm().analysis().dock_layout(), left);
    // Closed there, it is kept closed, tab and height and all.
    let mut next = next;
    next.send(Message::Dock(bottom_dock::Message::ToggleDock));
    assert_eq!(
        h.services.dock_layout.layout(),
        Some(DockLayout {
            open: false,
            ..left
        })
    );

    // A height no window fits: held to the drag's range, and on a short
    // window to the room the workspace has, the timeline whole.
    h.services.dock_layout.set(DockLayout {
        open: true,
        tab: DockTab::Pitch,
        height: 5000.0,
    });
    let mut tall = Harness::open_on(Setup::default(), h.services.clone());
    assert_eq!(tall.vm().analysis().dock_height(), 760.0);
    assert_eq!(tall.vm().analysis().dock_tab(), DockTab::Pitch);
    tall.size = Size::new(1100.0, 720.0);
    let transport = tall.find("Back").expect("the transport").bounds();
    let tabs = tall.find("Mixer").expect("the dock's tab strip").bounds();
    assert!(
        tabs.y - (transport.y + transport.height) >= MIN_TIMELINE_HEIGHT,
        "{transport:?} {tabs:?}"
    );
}

#[test]
fn the_dock_content_keeps_to_the_room_the_workspace_has() {
    assert_eq!(bottom_dock::content_height(300.0, 1000.0), 300.0);
    assert_eq!(
        bottom_dock::content_height(300.0, 200.0),
        200.0 - bottom_dock::CHROME_HEIGHT
    );
    assert_eq!(bottom_dock::content_height(300.0, 10.0), 0.0);
}

// playhead_repaint_test: 'the dock asks again for a spectrogram the cache
// let go' — the dock's post-frame heal.
#[test]
fn the_dock_asks_again_for_analysis_the_cache_let_go() {
    let mut h = Harness::open(Setup {
        analyses: true,
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::Select,
    });
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
        DockTab::Spectrogram,
    )));
    h.settle();
    // The cache's budget drops the spectrogram.
    let _ = h
        .screen
        .vm
        .analysis_do(|a, _| a.debug_drop_half("/pool/t1.wav", false));
    let lacking = h
        .vm()
        .with_analysis(|a, host| a.selected_analysis_incomplete(host));
    assert!(lacking, "the cache let the spectrogram go");
    // The next update (any message) asks again.
    h.send(Message::Done);
    assert!(h.in_flight > 0, "a compute was started");
    h.settle();
    assert!(!h
        .vm()
        .with_analysis(|a, host| a.selected_analysis_incomplete(host)));
}

// A take left was analyzed to its end, an hour's for a minute, in one of the
// two places the take on screen waited for.
#[test]
fn whatever_is_clicked_next_stops_the_analysis_of_the_take_left() {
    let bus = Message::SelectBus("b1".into());
    let row = |message| Message::Row {
        track_id: "t1".into(),
        message,
    };
    for next in [bus, row(track_row::Message::Select)] {
        let what = format!("{next:?}");
        let endless = Arc::new(EndlessSecondTake::default());
        let mut song = practice(vec![take("t1", "Take 1"), take("t2", "Take 2")]);
        song.fx_buses = vec![Arc::new(FxBus::new("b1", "Bus 1", TrackFx::flat()))];
        let mut h = Harness::open(Setup {
            practice: song,
            analyzer: Some(Arc::clone(&endless) as Arc<dyn SpectrogramAnalyses>),
            ..Setup::default()
        });
        let left = |h: &Harness| h.vm().with_analysis(|a, host| a.metrics_loading(host));
        h.send(Message::Row {
            track_id: "t2".into(),
            message: track_row::Message::Select,
        });
        h.pump_until(|_| endless.reading.load(Ordering::SeqCst));
        assert!(left(&h));
        h.send(next);
        h.settle();
        assert_eq!(endless.stopped.load(Ordering::SeqCst), 1, "{what}");
    }
}

// ------------------------------------------------------- folded-out lanes

// playhead_repaint_test: 'a folded-out lane asks again for metrics the cache
// let go' — after the frame that shows the lanes lacking data.
#[test]
fn a_folded_out_lane_asks_again_for_metrics_the_cache_let_go() {
    let mut h = Harness::open(Setup {
        analyses: true,
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ToggleExpand,
    });
    h.settle();
    let _ = h
        .screen
        .vm
        .analysis_do(|a, _| a.debug_drop_half("/pool/t1.wav", true));
    assert!(h
        .vm()
        .with_analysis(|a, host| a.lane_lacks_data("t1", host)));
    let messages = {
        let mut ui = LiveUi::new(h.size);
        ui.run(h.screen.view(), [live_ui::redraw()])
    };
    assert!(
        messages.iter().any(|m| matches!(
            m,
            Message::Lanes {
                message: analysis_lanes::Message::HealLane(id),
                ..
            } if id == "t1"
        )),
        "{messages:?}"
    );
    h.feed(messages);
    h.settle();
    assert!(!h
        .vm()
        .with_analysis(|a, host| a.lane_lacks_data("t1", host)));
}

// playhead_repaint_test: 'a clip dragged on a folded-out multi-clip take is
// analyzed where it lands, not at every position it passes' — each tick
// re-keys the lane's merge, so a lane asking for what it lacks merged (and
// cached) every in-between position; and read as settled meanwhile, the dock
// and the lanes said the take could not be analyzed for the whole drag.
#[test]
fn a_clip_dragged_on_a_folded_out_take_is_analyzed_where_it_lands() {
    let mut t0 = take("t0", "Take 1");
    t0.clips = vec![
        AudioClip {
            id: "c0".into(),
            audio_file_path: "/pool/t0.wav".into(),
            duration_ms: 10000,
            start_ms: 0,
            waveform_peaks: Vec::new(),
        },
        AudioClip {
            id: "c1".into(),
            audio_file_path: "/pool/t0b.wav".into(),
            duration_ms: 10000,
            start_ms: 20000,
            waveform_peaks: Vec::new(),
        },
    ];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t0]),
        analyses: true,
        ..Setup::default()
    });
    let row = |message| Message::Row {
        track_id: "t0".into(),
        message,
    };
    h.send(row(track_row::Message::ToggleExpand)); // the pitch lane
                                                   // Selected with no clip: the inspector and the dock show the lane's
                                                   // merge too, and ask for it on their own.
    h.send(row(track_row::Message::Select));
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
        DockTab::Spectrogram,
    )));
    h.settle();
    assert!(h
        .vm()
        .with_analysis(|a, host| a.metrics_for("t0", host))
        .is_some());

    for at in (20100..=20500).step_by(100) {
        h.send(row(track_row::Message::ClipMoveLive {
            clip_id: "c1".into(),
            start_ms: at,
        }));
        h.settle();
    }
    let vm = h.vm();
    assert!(
        vm.with_analysis(|a, host| a.metrics_for("t0", host))
            .is_none(),
        "nothing merged"
    );
    // The lanes, the dock and the inspector wait for the merge where it
    // lands rather than say the take cannot be analyzed.
    assert!(vm.with_analysis(|a, host| a.metrics_loading_for("t0", host)));
    assert!(vm.with_analysis(|a, host| a.spectrogram_loading_for("t0", host)));
    assert!(vm.spectrogram_loading() && vm.metrics_loading());
    assert!(!h.shows(analysis_lanes::NO_LOUDNESS_HINT));
    assert!(!h.shows(voiceprint_view::NO_ANALYSIS_HINT));

    h.send(row(track_row::Message::MoveCommit));
    h.settle();
    let vm = h.vm();
    assert!(
        vm.with_analysis(|a, host| a.metrics_for("t0", host))
            .is_some(),
        "where it landed"
    );
    assert!(!vm.spectrogram_loading());
}

// detail_arrange_journey: 'expanding a take flips its disclosure chevron and
// reveals lanes'.
#[test]
fn expanding_a_take_flips_its_chevron_and_reveals_its_lanes() {
    let mut h = Harness::open(Setup::default());
    assert!(h.shows(track_row::SHOW_LANES));
    let pitch = h.count("Pitch");
    h.click(track_row::SHOW_LANES);
    h.settle();
    assert!(h.vm().analysis().is_track_expanded("t1"));
    assert!(h.shows(track_row::HIDE_LANES), "the chevron turns down");
    // The lane tab and the pitch lane's header.
    assert_eq!(h.count("Pitch"), pitch + 2, "the pitch lane folds out");
}

// ------------------------------------------------------------------ drops

/// The name `name` in the arrange's header column (a take's, the
/// backing's, a bus's or the master's), not a namesake elsewhere (the
/// inspector's title, a clip's header band, a section row's label): the last
/// match within the column, which starts where the section labels do, 14 px
/// to their left.
fn header_label(h: &Harness, name: &str) -> iced::Rectangle {
    let section = h
        .find("Vocal takes")
        .expect("the takes section row")
        .bounds();
    let column = section.x - 14.0..section.x - 14.0 + track_row::TRACK_HEADER_W;
    (0..)
        .map_while(|n| h.ui().find(nth(name, n)).ok())
        .map(|t| t.bounds())
        .filter(|b| column.contains(&b.x))
        .last()
        .unwrap_or_else(|| panic!("{name} in the header column"))
}

/// Where the lane of `name` (its header label) is, to drop on.
fn lane_at(h: &Harness, name: &str) -> Point {
    let label = header_label(h, name);
    // Over the lane's timeline, right of its header.
    Point::new(label.x + 400.0, label.y + 20.0)
}

fn added_starts(h: &Harness, track: &str) -> Vec<i64> {
    h.track(track)
        .clips
        .iter()
        .filter(|c| c.audio_file_path.starts_with("/import/"))
        .map(|c| c.start_ms)
        .collect()
}

// song_practice_placement_test: 'a drop lays its files end to end from the
// drop playhead'. Each file's import read the playhead when it began — after
// the file before it had been copied, analyzed and saved — so a drop during
// playback spread its clips across the song.
#[test]
fn a_drop_lays_its_files_end_to_end_from_the_drop_playhead() {
    let analyze = GatedAnalyze::new();
    let mut h = Harness::open(Setup {
        analyze: analyze.analyzer(),
        ..Setup::default()
    });
    h.at_ms(5000);
    let lane = lane_at(&h, "Take 1");
    h.drop_at(lane, &["/src/a.wav", "/src/b.wav"]);
    h.pump_until(|_| analyze.parked() == 1);
    // Playback runs on while the first file imports.
    h.at_ms(11000);
    analyze.release_last();
    h.pump_until(|_| analyze.parked() == 2);
    analyze.release_last();
    h.settle();
    assert_eq!(added_starts(&h, "t1"), [5000, 6000]);
}

// song_practice_placement_test: 'a drop on a set backing says it became
// takes once they have landed'. Said as the drop began, the notice was
// replaced by the first import's own toast, and stood untrue when an import
// then failed.
#[test]
fn a_drop_on_a_set_backing_says_it_became_takes_once_they_have_landed() {
    let analyze = GatedAnalyze::new();
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.accompaniment = Some(Arc::new(backing()));
    let mut h = Harness::open(Setup {
        practice: p,
        analyze: analyze.analyzer(),
        ..Setup::default()
    });
    let lane = lane_at(&h, "Backing");
    h.drop_at(lane, &["/src/a.wav", "/src/b.wav"]);
    h.pump_until(|_| analyze.parked() == 1);
    let notice = backing_set_toast(slot_noun(false), 2);
    assert_ne!(h.screen.snack(), Some(notice.as_str()));
    analyze.release_last();
    h.pump_until(|_| analyze.parked() == 2);
    analyze.release_last();
    h.settle();
    assert_eq!(h.practice().vocal_tracks.len(), 3);
    assert_eq!(h.screen.snack(), Some(notice.as_str()));
    assert!(h.shows(&notice), "the snack bar shows it");
}

/// A practice of Take 1 and the Original alone, "The song".
fn original() -> SongPractice {
    SongPractice {
        reference: Some(Arc::new(
            AudioTrack::new("ref", AudioTrackKind::Reference, "The song", at()).with_audio(
                "/pool/ref.wav",
                0,
                60000,
                Vec::new(),
            ),
        )),
        ..practice(vec![take("t1", "Take 1")])
    }
}

// The page of a practice with only the Original opens on it, so an
// instrumental dropped on the lane found its slot taken, and became a vocal
// take with the Accompaniment's slot empty.
#[test]
fn a_drop_beside_the_original_alone_becomes_the_accompaniment() {
    let dropped = |practice, analyze, files: &[&str]| {
        let mut h = Harness::open(Setup {
            practice,
            analyze,
            ..Setup::default()
        });
        h.send(Message::SetPlayReference(true));
        let lane = lane_at(&h, "The song");
        h.drop_at(lane, files);
        h.settle();
        h
    };
    let h = dropped(original(), ok_analyze(), &["/src/a.wav", "/src/b.wav"]);
    let filled = h.practice().accompaniment.clone().expect("filled");
    assert!(h.practice().reference.is_some());
    assert_eq!(h.practice().vocal_tracks.len(), 2, "the rest are takes");
    assert!(!h.vm().mixer().play_reference(), "the lane shows it");
    assert!(h.shows(&filled.display_name) && !h.shows("The song"));
    assert_ne!(
        h.screen.snack(),
        Some(backing_set_toast("original", 2).as_str())
    );

    // Not imported, the lane stays on the Original.
    let h = dropped(original(), unreadable(&["/0.wav"]), &["/src/a.wav"]);
    assert!(h.practice().accompaniment.is_none());
    assert!(h.vm().mixer().play_reference() && h.shows("The song"));

    // Both there, there is no slot to fill.
    let both = SongPractice {
        accompaniment: Some(Arc::new(backing())),
        ..original()
    };
    let h = dropped(both, ok_analyze(), &["/src/a.wav"]);
    assert_eq!(h.practice().vocal_tracks.len(), 2);
    assert!(h.vm().mixer().play_reference());
    assert_eq!(
        h.screen.snack(),
        Some(backing_set_toast("original", 1).as_str())
    );
}

// Landed, the Accompaniment took the lane, though the user had picked the
// Original again since the drop, and with the song playing what was heard
// changed in the middle of it.
#[test]
fn an_accompaniment_dropped_beside_the_original_leaves_a_picked_or_playing_lane_alone() {
    let landed = |files: &[&str], meanwhile: fn(&mut Harness)| {
        let analyze = GatedAnalyze::new();
        let mut h = Harness::open(Setup {
            practice: original(),
            analyze: analyze.analyzer(),
            ..Setup::default()
        });
        h.send(Message::SetPlayReference(true));
        let lane = lane_at(&h, "The song");
        h.drop_at(lane, files);
        for file in 1..=files.len() {
            h.pump_until(|_| analyze.parked() == file);
            if file == 1 {
                meanwhile(&mut h);
            }
            analyze.release_last();
        }
        h.settle();
        assert!(h.practice().accompaniment.is_some());
        h
    };
    let one = ["/src/a.wav"];
    let on_original = |h: &Harness| h.vm().mixer().play_reference() && h.shows("The song");
    let said = beside_original_toast(1);
    // Nothing touched: the lane shows it.
    let h = landed(&one, |_| {});
    assert!(!on_original(&h));
    assert_ne!(h.screen.snack(), Some(said));
    // Picked since: the Original again, or the other, which shows it.
    let h = landed(&one, |h| {
        h.click(BACKING_TRACK);
        h.click("Original");
    });
    assert!(on_original(&h));
    assert_eq!(h.screen.snack(), Some(said));
    let h = landed(&one, |h| h.click(BACKING_TRACK));
    assert!(!on_original(&h));
    assert_ne!(h.screen.snack(), Some(said));
    // Playing: what is heard stays, and it says where the files went.
    let play = |h: &mut Harness| {
        h.send(Message::Transport(
            detail_transport_bar::Message::TogglePlay,
        ));
        assert!(h.vm().playback().is_playing());
    };
    let h = landed(&["/src/a.wav", "/src/b.wav"], play);
    assert!(on_original(&h));
    assert_eq!(h.practice().vocal_tracks.len(), 2);
    assert_eq!(h.screen.snack(), Some(beside_original_toast(2)));
}

/// An analysis that cannot read the files `bad` names.
fn unreadable(bad: &'static [&'static str]) -> TakeAnalyzer {
    Arc::new(move |path: &str| {
        if bad.iter().any(|b| path.contains(b)) {
            return Err("This audio file couldn\u{2019}t be read.".into());
        }
        Ok(WaveformResult {
            peaks: Vec::new(),
            duration_ms: 1000,
        })
    })
}

const FIVE: [&str; 5] = [
    "/src/a.wav",
    "/src/b.wav",
    "/src/c.wav",
    "/src/d.wav",
    "/src/e.wav",
];

// Five files dropped, then Back: the one being imported was the last, and
// nothing said that four were missing.
#[test]
fn a_drop_goes_on_after_back_until_its_last_file() {
    let analyze = GatedAnalyze::new();
    let mut h = Harness::open(Setup {
        analyze: analyze.analyzer(),
        ..Setup::default()
    });
    h.at_ms(5000);
    let lane = lane_at(&h, "Take 1");
    h.drop_at(lane, &FIVE);
    h.pump_until(|_| analyze.parked() == 1);
    h.screen.dispose(&h.services);
    for file in 2..=5 {
        assert!(h.finalizer.has_active(), "a quit waits for the rest");
        assert!(h.finalizer.is_landing("p1"), "and so does a reopened page");
        assert!(h.screen.lingers());
        analyze.release_last();
        h.pump_until(|_| analyze.parked() == file);
    }
    analyze.release_last();
    h.settle();
    let stored = h.repo.stored();
    let starts: Vec<i64> = stored.vocal_tracks[0].clips[1..]
        .iter()
        .map(|c| c.start_ms)
        .collect();
    assert_eq!(starts, [5000, 6000, 7000, 8000, 9000]);
    assert_eq!(h.failures, Vec::<String>::new());
    assert!(!h.screen.lingers());
    assert!(!h.finalizer.has_active());
}

// The song opened again meanwhile: it was dimmed until the last file, said
// that it was finishing a save, and nothing could stop the import.
#[test]
fn a_page_reopened_on_a_drop_says_which_file_it_waits_for_and_can_stop_the_rest() {
    let analyze = GatedAnalyze::new();
    let mut first = Harness::open(Setup {
        analyze: analyze.analyzer(),
        ..Setup::default()
    });
    let lane = lane_at(&first, "Take 1");
    first.drop_at(lane, &FIVE);
    first.pump_until(|_| analyze.parked() == 1);
    first.screen.dispose(&first.services);

    let mut second = Harness::open(Setup {
        repo: Some(Arc::clone(&first.repo)),
        finalizer: Some(Arc::clone(&first.finalizer)),
        settle: false,
        ..Setup::default()
    });
    second.pump_until(|h| h.vm().practice().is_some());
    assert!(second.shows("Importing file 1 of 5\u{2026}"));
    assert!(!second.shows(FINISHING_SAVE));
    second.drop_at(lane, &["/src/f.wav"]);
    assert_eq!(second.screen.snack(), Some(WAIT_FOR_IMPORT));
    analyze.release_last();
    first.pump_until(|_| analyze.parked() == 2);
    second.pump_until(|h| h.shows("Importing file 2 of 5\u{2026}"));

    second.click(STOP_IMPORTING);
    assert!(second.shows("Finishing file 2 of 5\u{2026}"));
    assert!(!second.shows(STOP_IMPORTING));
    analyze.release_last();
    first.settle();
    second.pump_until(|h| !h.vm().catching_up());
    second.settle();
    assert_eq!(analyze.parked(), 2, "no third file");
    assert_eq!(
        first.failures,
        ["Imported 2 of 5 files into \u{201C}Song\u{201D}."]
    );
    assert!(!first.screen.lingers());
    assert!(!first.finalizer.has_active());
    // Both files, and the page takes edits again.
    assert_eq!(second.track("t1").clips.len(), 1 + 2);
    second.click("New take");
    second.settle();
    assert_eq!(second.repo.stored().vocal_tracks.len(), 2);
    assert_eq!(second.repo.stored().vocal_tracks[0].clips.len(), 1 + 2);
}

// The page can come up with Stop importing under the clicks that opened it
// (on its card): the second or the third stopped the rest of the files, which
// nothing imports later. One after a pause is meant.
#[test]
fn a_run_of_clicks_that_opens_the_page_does_not_stop_its_import() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::last_press::{self, RUN_PAUSE};
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse;
    let analyze = GatedAnalyze::new();
    let mut first = Harness::open(Setup {
        analyze: analyze.analyzer(),
        ..Setup::default()
    });
    let lane = lane_at(&first, "Take 1");
    first.drop_at(lane, &FIVE);
    first.pump_until(|_| analyze.parked() == 1);
    first.screen.dispose(&first.services);
    let mut page = Harness::open(Setup {
        repo: Some(Arc::clone(&first.repo)),
        finalizer: Some(Arc::clone(&first.finalizer)),
        settle: false,
        ..Setup::default()
    });
    page.pump_until(|h| h.vm().practice().is_some());
    let stop = page.find(STOP_IMPORTING).expect("Stop importing");
    let click = [
        IcedEvent::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        IcedEvent::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    // Which of three clicks `apart` stopped it, the first on the card.
    let stopped = |apart: Duration| {
        last_press::forget();
        let t0 = Instant::now();
        let mut window = Frames::new(page.size);
        window.point_at(stop.bounds().center());
        let card = || track::<Message>(iced::widget::Space::new());
        let _ = handled_at(t0, || window.frame(card(), &click, t0));
        (2..=3).find(|n| {
            let at = t0 + (n - 1) * apart;
            // The frames that put it on screen, and the last before the
            // click: its spinner asks for every one between.
            let ago = [
                apart - 16 * MS,
                apart - 32 * MS,
                apart - 48 * MS,
                32 * MS,
                16 * MS,
            ];
            for frame in ago.map(|ago| at - ago) {
                let _ = window.frame(track(page.screen.view()), &[], frame);
            }
            let (_, sent) = handled_at(at, || {
                window.frame_messages(track(page.screen.view()), &click, at)
            });
            sent.iter().any(|m| matches!(m, Message::StopImports))
        })
    };
    for apart in [400, 950] {
        assert_eq!(stopped(apart * MS), None, "{apart} ms apart");
    }
    assert_eq!(stopped(RUN_PAUSE + 40 * MS), Some(2), "a pause");
    page.send(Message::StopImports);
    analyze.release_last();
    first.settle();
}

// One file, or the last: nothing is left to stop.
#[test]
fn a_page_reopened_on_the_last_file_of_a_drop_has_nothing_to_stop() {
    let analyze = GatedAnalyze::new();
    let mut first = Harness::open(Setup {
        analyze: analyze.analyzer(),
        ..Setup::default()
    });
    let lane = lane_at(&first, "Take 1");
    first.drop_at(lane, &["/src/a.wav"]);
    first.pump_until(|_| analyze.parked() == 1);
    first.screen.dispose(&first.services);
    let mut second = Harness::open(Setup {
        repo: Some(Arc::clone(&first.repo)),
        finalizer: Some(Arc::clone(&first.finalizer)),
        settle: false,
        ..Setup::default()
    });
    second.pump_until(|h| h.vm().practice().is_some());
    assert!(second.shows("Importing a file\u{2026}"));
    assert!(!second.shows(STOP_IMPORTING));
    analyze.release_last();
    first.settle();
    second.pump_until(|h| !h.vm().catching_up());
    second.settle();
    assert_eq!(first.failures, Vec::<String>::new());
    assert_eq!(second.track("t1").clips.len(), 2);
}

// Each file's own failure was all there was, and the next import's toast
// replaced it.
#[test]
fn a_drop_that_could_not_import_every_file_says_how_many_it_did() {
    // The fake names its imports by number.
    let two_bad = || Setup {
        analyze: unreadable(&["/1.wav", "/3.wav"]),
        ..Setup::default()
    };
    let why = "This audio file couldn\u{2019}t be read.";
    let mut h = Harness::open(two_bad());
    let lane = lane_at(&h, "Take 1");
    h.drop_at(lane, &FIVE);
    h.settle();
    assert_eq!(h.track("t1").clips.len(), 1 + 3);
    let said = format!("Imported 3 of 5 files. {why}");
    assert_eq!(h.screen.snack(), Some(said.as_str()));
    assert_eq!(h.failures, [said], "for a quit to say, once");

    // The page closed, the app says it of the song.
    let mut h = Harness::open(two_bad());
    h.drop_at(lane, &FIVE);
    h.screen.dispose(&h.services);
    h.settle();
    assert_eq!(
        h.failures,
        [format!(
            "Imported 3 of 5 files into \u{201C}Song\u{201D}. {why}"
        )]
    );
    assert!(!h.screen.lingers());

    // Files of another kind among them count too.
    let mut h = Harness::open(Setup::default());
    h.drop_at(lane, &["/src/a.wav", "/src/cover.png"]);
    h.settle();
    assert_eq!(
        h.screen.snack(),
        Some("Imported 1 of 2 files. Only supported audio files can be imported.")
    );

    // One file alone has said all there is.
    let mut h = Harness::open(Setup {
        analyze: unreadable(&["/0.wav"]),
        ..Setup::default()
    });
    h.drop_at(lane, &["/src/a.wav"]);
    h.settle();
    assert_eq!(h.screen.snack(), Some(why));
    assert_eq!(h.failures, [why]);
}

// song_practice_placement_test: 'a clip picked from the take menu lands where
// the playhead was at the tap' — "Add audio clip at playhead…" read the
// playhead only once the open panel closed, seconds of playback later.
#[test]
fn a_clip_picked_from_the_take_menu_lands_where_the_playhead_was_at_the_tap() {
    let mut h = Harness::open(Setup::default());
    h.at_ms(5000);
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ContextMenu,
    });
    assert!(
        h.shows("Add audio clip at playhead…"),
        "the lane menu is open"
    );
    h.click("Add audio clip at playhead…");
    let (zone, at_ms) = h.picks.pop().expect("the open panel");
    assert_eq!(zone, DropZone::Take("t1".into()));
    // The user browses while the song plays on.
    h.at_ms(12000);
    h.send(Message::Picked {
        zone,
        paths: vec![PathBuf::from("/src/picked.wav")],
        at_ms,
    });
    h.settle();
    assert_eq!(added_starts(&h, "t1"), [5000]);
}

// detail_arrange_journey: 'dropping an audio file imports the backing
// track' — the hint gives way to the backing's lane.
#[test]
fn dropping_an_audio_file_imports_the_backing_track() {
    let mut h = Harness::open(Setup::default());
    let hint = "Drag a backing track here, or click to browse";
    let at = h.find(hint).expect("the backing hint").bounds().center();
    h.drop_at(at, &["/src/backing.wav"]);
    h.settle();
    assert!(h.practice().accompaniment.is_some());
    assert!(!h.shows(hint));
}

#[test]
fn a_drop_with_no_supported_audio_says_so() {
    let mut h = Harness::open(Setup::default());
    let lane = lane_at(&h, "Take 1");
    h.drop_at(lane, &["/src/lyrics.txt", "/src/voice.opus"]);
    assert_eq!(h.screen.snack(), Some(NO_AUDIO_IN_DROP));
    assert_eq!(h.files.imports.load(Ordering::SeqCst), 0);
}

// The takes lit up for a .pdf, a .lrc and, while the song took no import,
// for audio too, which they then refused.
#[test]
fn a_lane_lights_up_only_for_a_drag_it_takes() {
    let analyze = GatedAnalyze::new();
    let mut h = Harness::open(Setup {
        analyze: analyze.analyzer(),
        ..Setup::default()
    });
    let lane = lane_at(&h, "Take 1");
    let hint = "Drag a backing track here, or click to browse";
    let backing = h.find(hint).expect("the hint").bounds().center();
    // The zone lit by a drag of `path` at `at`.
    let lit = |h: &mut Harness, at: Point, path: &str| {
        let messages: Vec<Message> = {
            let mut ui = h.ui();
            ui.point_at(at);
            let _ = ui.simulate([IcedEvent::Window(window::Event::FileHovered(path.into()))]);
            ui.into_messages().collect()
        };
        h.feed(messages);
        h.screen.drop_hover.take()
    };
    let take = Some(DropZone::Take("t1".into()));
    assert_eq!(lit(&mut h, lane, "/src/a.wav"), take);
    assert_eq!(lit(&mut h, backing, "/src/a.MP3"), Some(DropZone::Backing));
    for path in ["/src/a.pdf", "/src/a.lrc", "/src/a.opus"] {
        assert_eq!(lit(&mut h, lane, path), None, "{path}");
        assert_eq!(lit(&mut h, backing, path), None, "{path}");
    }
    // One import at a time.
    h.drop_at(lane, &["/src/a.wav"]);
    h.pump_until(|_| analyze.parked() == 1);
    assert_eq!(lit(&mut h, lane, "/src/b.wav"), None);
    analyze.release_last();
    h.settle();
    assert_eq!(lit(&mut h, lane, "/src/b.wav"), take);
}

// The lyrics Focus view covers the page's toolbar as one opaque layer: with
// the content view no longer moving the window by itself, the window could
// not be moved while it showed.
#[test]
fn the_window_moves_from_the_band_over_the_lyrics_focus_view() {
    use crate::ui::core::widgets::gesture::testing::hand_in;
    use crate::ui::core::widgets::toolbar;
    use crate::ui::song_practice_detail::widgets::lyrics_panel;
    use iced::mouse::{Button, Event as Mouse};

    #[derive(Debug, Clone)]
    enum Window {
        Page(Box<Message>),
        Drag,
    }
    let mut h = Harness::open(Setup::default());
    h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsFocus(true)));
    let window = || {
        let page = h.screen.view().map(|m| Window::Page(Box::new(m)));
        let window = toolbar::drag_region(page, Window::Drag, Window::Drag);
        Simulator::with_size(settings(), h.size, window)
    };
    let pan = |ui: &mut Simulator<'_, Window>, at: Point| {
        ui.point_at(at);
        let to = Point::new(at.x - 40.0, at.y);
        let _ = hand_in(
            ui,
            [
                IcedEvent::Mouse(Mouse::ButtonPressed(Button::Left)),
                IcedEvent::Mouse(Mouse::CursorMoved { position: to }),
                IcedEvent::Mouse(Mouse::ButtonReleased(Button::Left)),
            ],
        );
    };
    let mut ui = window();
    pan(&mut ui, Point::new(420.0, 20.0));
    let messages: Vec<Window> = ui.into_messages().collect();
    assert!(
        matches!(messages.as_slice(), [Window::Drag]),
        "{messages:?}"
    );
    // Its Exit button keeps its press (released on it: it exits).
    let mut ui = window();
    let exit = ui
        .find(lyrics_panel::EXIT_FOCUS_TIP)
        .expect("the button")
        .bounds()
        .center();
    ui.point_at(exit);
    let _ = hand_in(
        &mut ui,
        [
            IcedEvent::Mouse(Mouse::ButtonPressed(Button::Left)),
            IcedEvent::Mouse(Mouse::CursorMoved {
                position: Point::new(exit.x - 2.0, exit.y),
            }),
            IcedEvent::Mouse(Mouse::ButtonReleased(Button::Left)),
        ],
    );
    let messages: Vec<Window> = ui.into_messages().collect();
    assert!(
        matches!(
            messages.as_slice(),
            [Window::Page(m)] if matches!(
                **m,
                Message::Lyrics(lyrics_panel::Message::SetLyricsFocus(false))
            )
        ),
        "{messages:?}"
    );
}

// A drop beside every zone (here on the transport bar, which Finder showed
// a copy badge over all the same) went nowhere, without a word.
#[test]
fn a_drop_beside_every_zone_says_where_audio_goes() {
    let mut h = Harness::open(Setup::default());
    let record = h
        .find("Record")
        .expect("the Record button")
        .bounds()
        .center();
    h.drop_at(record, &["/src/a.wav"]);
    assert_eq!(h.screen.snack(), Some(DROP_ON_A_LANE));
    assert_eq!(h.files.imports.load(Ordering::SeqCst), 0);
    // On a lane: no word, the drop is the lane's.
    let mut h = Harness::open(Setup::default());
    h.drop_at(lane_at(&h, "Take 1"), &["/src/a.wav"]);
    assert_ne!(h.screen.snack(), Some(DROP_ON_A_LANE));
}

#[test]
fn a_drop_hint_clicked_browses_for_its_zone() {
    let mut h = Harness::open(Setup::default());
    h.click("Drag a backing track here, or click to browse");
    assert_eq!(h.picks, [(DropZone::Backing, None)]);
}

// --------------------------------------------------------------- the editors

// A note's time read three ways: three notes at 0:00 read "0:00" in the
// Notes tab, "0:00.0" in the lane's stack menu and "Note at 0:00.0" in the
// editor, which added a tenth for a neighbour in the same second though it
// told them no further apart. A note reads by its own time everywhere, to
// the tenth only off the whole second (to the second alone, a note at
// 23.96 s read "Note at 0:23").
#[test]
fn a_notes_time_reads_the_same_in_the_stack_menu_and_the_editor() {
    let pinned = |id: &str, position_ms: i64| PracticeNote {
        id: id.into(),
        position_ms,
        end_ms: None,
        content: id.into(),
        created_at: at(),
        updated_at: at(),
    };
    let mut t = take("t1", "Take 1");
    t.notes = vec![
        pinned("a", 0),
        pinned("b", 0),
        pinned("c", 0),
        pinned("sharp", 23_000),
        pinned("breath", 23_960),
    ];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t]),
        ..Setup::default()
    });
    let (whole, tenth) = (h.count("0:00"), h.count("0:00.0"));
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::NoteCluster(vec!["a".into(), "b".into(), "c".into()]),
    });
    assert_eq!(h.count("0:00") - whole, 3, "the stack menu's three");
    assert_eq!(h.count("0:00.0"), tenth, "none to the tenth");
    h.send(Message::DismissMenu);
    for (note, title) in [
        ("a", "Note at 0:00"),
        ("sharp", "Note at 0:23"),
        ("breath", "Note at 0:23.9"),
    ] {
        h.send(Message::Lyrics(lyrics_panel::Message::EditNote {
            track_id: "t1".into(),
            note_id: note.into(),
        }));
        let editor = h.screen.note_editor().expect("the note editor opened");
        assert_eq!(editor.title(), title);
        h.send(Message::NoteEditor(note_editor::Message::Cancel));
        h.settle();
    }
}

// detail_arrange_journey: 'adding a note via the take header persists it on
// the take'.
#[test]
fn adding_a_note_via_the_take_header_saves_it_on_the_take() {
    let mut h = Harness::open(Setup::default());
    h.click(track_row::ADD_NOTE);
    let editor = h.screen.note_editor().expect("the note editor opened");
    assert_eq!(editor.title(), "Note at 0:00");
    h.send(Message::NoteEditor(note_editor::Message::Edit(
        iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Paste(Arc::new(
            "breath runs out here".into(),
        ))),
    )));
    h.click("Add");
    h.settle();
    assert!(h.screen.note_editor().is_none(), "confirming closes it");
    let notes: Vec<String> = h
        .repo
        .stored()
        .vocal_tracks
        .iter()
        .flat_map(|t| t.notes.iter().map(|n| n.content.clone()))
        .collect();
    assert_eq!(notes, ["breath runs out here"]);
}

// A note's Delete removed it at once, with no undo, where removing a
// technique marker asks first.
#[test]
fn deleting_a_note_asks_first() {
    let mut t = take("t1", "Take 1");
    t.notes = vec![PracticeNote {
        id: "n1".into(),
        position_ms: 3_000,
        end_ms: None,
        content: "flat here".into(),
        created_at: at(),
        updated_at: at(),
    }];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t]),
        ..Setup::default()
    });
    let notes = |h: &Harness| h.repo.stored().vocal_tracks[0].notes.len();
    let delete = |h: &mut Harness| {
        h.send(Message::Lyrics(lyrics_panel::Message::EditNote {
            track_id: "t1".into(),
            note_id: "n1".into(),
        }));
        assert!(h.screen.note_editor().is_some(), "the note editor opened");
        h.send(Message::NoteEditor(note_editor::Message::Delete));
    };
    delete(&mut h);
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Delete this note?");
    // Destructive: Return does not confirm it, so a stray one loses nothing.
    assert!(confirm.destructive);
    h.answer(DialogResult::Confirmed(false));
    h.settle();
    assert_eq!(notes(&h), 1, "cancelled");

    delete(&mut h);
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert_eq!(notes(&h), 0);
    assert!(h.screen.note_editor().is_none(), "it goes with the note");
}

// "Merge with take below" dropped the lower take's volume, pan, effects,
// output and sends without a word. Where they are the upper take's, there is
// nothing to say, and it merges at once.
#[test]
fn merging_takes_of_two_mixes_asks_first() {
    let takes = |volume: f64| {
        let mut below = take("t2", "Take 2");
        below.clips[0].start_ms = 5_000;
        below.volume = volume;
        practice(vec![take("t1", "Take 1"), below])
    };
    let merge = |h: &mut Harness| {
        h.screen.menu = Some(OpenMenu::Track("t1".into()));
        h.send(Message::TrackMenu(TrackAction::MergeDown));
        h.settle();
    };
    let mut h = Harness::open(Setup {
        practice: takes(0.4),
        ..Setup::default()
    });
    merge(&mut h);
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(
        confirm.title,
        "Merge \u{201c}Take 2\u{201d} into \u{201c}Take 1\u{201d}?"
    );
    assert_eq!(
        confirm.body.as_deref(),
        Some(
            "Its clips keep their place and take on the mixer settings and effects of \
             \u{201c}Take 1\u{201d}. This cannot be undone."
        )
    );
    assert_eq!(confirm.confirm_label, "Merge");
    // The default button, which Return presses: red, as a delete's, it took
    // no Return, though a merge deletes nothing.
    assert!(!confirm.destructive);
    h.answer(DialogResult::Confirmed(false));
    h.settle();
    assert_eq!(h.practice().vocal_tracks.len(), 2, "cancelled");
    merge(&mut h);
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    let stored = h.repo.stored();
    assert_eq!(stored.vocal_tracks.len(), 1);
    let starts: Vec<i64> = stored.vocal_tracks[0]
        .clips
        .iter()
        .map(|c| c.start_ms)
        .collect();
    assert_eq!(starts, [0, 5_000]);

    let mut h = Harness::open(Setup {
        practice: takes(1.0),
        ..Setup::default()
    });
    merge(&mut h);
    assert!(h.dialog.is_none(), "nothing to ask");
    assert_eq!(h.repo.stored().vocal_tracks.len(), 1);
}

// Cancelling "Delete this note?" (its button or Escape) closed the note
// editor too, the text typed into it lost: the question was asked after
// the editor closed. It is asked over the editor, which takes the keyboard
// back with its text as it was.
#[test]
fn cancelling_a_notes_delete_goes_back_to_its_editor_with_its_edits() {
    let mut t = take("t1", "Take 1");
    t.notes = vec![PracticeNote {
        id: "n1".into(),
        position_ms: 3_000,
        end_ms: None,
        content: "flat here".into(),
        created_at: at(),
        updated_at: at(),
    }];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t]),
        ..Setup::default()
    });
    h.send(Message::Lyrics(lyrics_panel::Message::EditNote {
        track_id: "t1".into(),
        note_id: "n1".into(),
    }));
    h.send(Message::NoteEditor(note_editor::Message::Edit(
        iced::widget::text_editor::Action::Move(iced::widget::text_editor::Motion::DocumentEnd),
    )));
    h.send(Message::NoteEditor(note_editor::Message::Edit(
        iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Paste(Arc::new(
            " extra".into(),
        ))),
    )));
    let field = h.screen.note_editor().expect("open").input_id();
    for cancel in [DialogResult::Confirmed(false), DialogResult::Closed] {
        h.send(Message::NoteEditor(note_editor::Message::Delete));
        assert!(h.dialog.is_some(), "Delete this note?");
        let editor = h.screen.note_editor().expect("open under the question");
        assert_eq!(editor.text(), "flat here extra");
        assert_eq!(h.answer_focusing(cancel), Some(field.clone()));
        let editor = h.screen.note_editor().expect("still open");
        assert_eq!(editor.text(), "flat here extra", "its edit kept");
    }
    // Saved, the edit is kept.
    h.click("Save");
    h.settle();
    assert_eq!(
        h.repo.stored().vocal_tracks[0].notes[0].content,
        "flat here extra"
    );
}

/// Opens the note editor on "Take 1" with `text` typed into it.
fn type_a_note(h: &mut Harness, text: &str) {
    h.click(track_row::ADD_NOTE);
    h.send(Message::NoteEditor(note_editor::Message::Edit(
        iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Paste(Arc::new(
            text.into(),
        ))),
    )));
}

// The editor closed on Add, its note not on disk yet: a save that failed
// took the note back off the page, and what was typed was gone.
#[test]
fn the_note_editor_stays_open_until_its_note_is_saved() {
    let mut h = Harness::open(Setup::default());
    type_a_note(&mut h, "breath runs out");
    assert_eq!(h.screen.unsaved().len(), 1);
    let gate = h.repo.hold_saves();
    h.click("Add");
    assert!(h.screen.note_editor().is_some(), "until it has landed");
    assert!(
        h.screen.unsaved().is_empty(),
        "a Back or a quit asks nothing"
    );
    h.click("Add");
    h.send(Message::NoteEditor(note_editor::Message::Cancel));
    assert!(h.dialog.is_none(), "nor does its Cancel");
    assert!(h.screen.note_editor().is_some());
    gate.open();
    h.settle();
    assert!(h.screen.note_editor().is_none(), "landed");
    assert_eq!(h.repo.stored().vocal_tracks[0].notes.len(), 1);
}

#[test]
fn a_note_that_could_not_be_saved_is_still_in_its_editor() {
    // Taken back off the page, and, the store unreadable too, still on it:
    // saved again, it is there once.
    for unreadable in [false, true] {
        let mut h = Harness::open(Setup::default());
        type_a_note(&mut h, "breath runs out");
        h.repo.fail_saves(true);
        h.repo.s().unreadable = unreadable;
        h.click("Add");
        h.settle();
        let editor = h.screen.note_editor().expect("still open");
        assert_eq!(editor.text(), "breath runs out");
        assert_eq!(h.screen.unsaved().len(), 1, "it counts as unsaved again");
        let said = "Couldn\u{2019}t save your changes.";
        assert_eq!(h.screen.snack(), Some(said));

        h.repo.fail_saves(false);
        h.repo.s().unreadable = false;
        h.click("Add");
        h.settle();
        assert!(h.screen.note_editor().is_none(), "unreadable: {unreadable}");
        let stored = h.repo.stored();
        let notes: Vec<&str> = stored.vocal_tracks[0]
            .notes
            .iter()
            .map(|n| n.content.as_str())
            .collect();
        assert_eq!(notes, ["breath runs out"], "unreadable: {unreadable}");
    }
}

// Escape (the note editor's Cancel) threw a note's typed text away without
// a word, where the lyrics and technique editors ask; a tap outside kept
// the card up with no word why. Both ask first, over the editor: kept
// (Keep editing, or the question's Escape), the editor takes the keyboard
// back with its text; discarded, it closes and the note is as it was.
// Unchanged, it closes at once.
#[test]
fn leaving_a_changed_note_asks_before_its_edits_go() {
    use crate::ui::technique_library::widgets::technique_detail_screen::DISCARD_TITLE;
    let mut t = take("t1", "Take 1");
    t.notes = vec![PracticeNote {
        id: "n1".into(),
        position_ms: 3_000,
        end_ms: None,
        content: "flat here".into(),
        created_at: at(),
        updated_at: at(),
    }];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t]),
        ..Setup::default()
    });
    let edit_note = |h: &mut Harness| {
        h.send(Message::Lyrics(lyrics_panel::Message::EditNote {
            track_id: "t1".into(),
            note_id: "n1".into(),
        }));
    };
    edit_note(&mut h);
    h.send(Message::NoteEditor(note_editor::Message::Edit(
        iced::widget::text_editor::Action::Move(iced::widget::text_editor::Motion::DocumentEnd),
    )));
    h.send(Message::NoteEditor(note_editor::Message::Edit(
        iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Paste(Arc::new(
            " extra".into(),
        ))),
    )));
    let field = h.screen.note_editor().expect("open").input_id();
    for leave in [note_editor::Message::Cancel, note_editor::Message::Dismiss] {
        for keep in [DialogResult::Confirmed(false), DialogResult::Closed] {
            h.send(Message::NoteEditor(leave.clone()));
            let Dialog::Confirm(confirm) = h.dialog() else {
                panic!("a confirmation");
            };
            assert_eq!(confirm.title, DISCARD_TITLE);
            assert_eq!(confirm.cancel_label, "Keep editing");
            let editor = h.screen.note_editor().expect("open under the question");
            assert_eq!(editor.text(), "flat here extra");
            assert_eq!(h.answer_focusing(keep), Some(field.clone()));
            let editor = h.screen.note_editor().expect("kept");
            assert_eq!(editor.text(), "flat here extra", "its edit kept");
        }
    }
    h.send(Message::NoteEditor(note_editor::Message::Cancel));
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(h.screen.note_editor().is_none(), "discarded");
    assert_eq!(
        h.repo.stored().vocal_tracks[0].notes[0].content,
        "flat here"
    );
    // Nothing changed: Cancel and a tap outside close it at once.
    for leave in [note_editor::Message::Cancel, note_editor::Message::Dismiss] {
        edit_note(&mut h);
        h.send(Message::NoteEditor(leave));
        assert!(h.dialog.is_none(), "nothing asked");
        assert!(h.screen.note_editor().is_none());
        h.settle();
    }
}

#[test]
fn the_note_editor_and_the_picker_come_in_and_go_over_150_ms() {
    use crate::ui::core::widgets::confirm_dialog::testing::{assert_comes_in, assert_goes};
    use crate::ui::core::widgets::confirm_dialog::{DialogMotion, TRANSITION};
    use iced::advanced::subscription::into_recipes;

    let t = TRANSITION;
    let frames = |h: &Harness, at: Instant| {
        into_recipes(motion::frames(h.screen.dialogs_animating(at))).len()
    };
    let mut h = Harness::open(Setup::default());
    assert_eq!(frames(&h, Instant::now()), 0, "idle");

    // The note editor comes in.
    let before = Instant::now();
    h.click(track_row::ADD_NOTE);
    let after = Instant::now();
    assert_comes_in(&h.screen.editor_motion, before, after);
    assert_eq!(frames(&h, after), 1, "frames while it comes in");
    assert_eq!(frames(&h, after + t), 0, "none once it is in");

    // Say it got all the way in. Cancelled, it closes at once and goes,
    // drawn but out of reach.
    h.screen.editor_motion = DialogMotion::shown();
    let before = Instant::now();
    h.click("Cancel");
    let after = Instant::now();
    assert!(h.screen.note_editor().is_none(), "closed at once");
    let going = &h
        .screen
        .closing_editor
        .as_ref()
        .expect("drawn as it goes")
        .1;
    assert_goes(going, before, after);
    assert!(!h.shows("Cancel"), "out of reach");
    assert_eq!(frames(&h, after), 1, "frames while it goes");
    h.send(Message::DialogFrame(after + t));
    assert!(h.screen.closing_editor.is_none(), "dropped once gone");
    assert_eq!(frames(&h, after + t), 0, "and the frames stop");

    // The picker the same.
    let before = Instant::now();
    h.click(track_row::ADD_TECHNIQUE);
    let after = Instant::now();
    assert_comes_in(&h.screen.picker_motion, before, after);
    h.screen.picker_motion = DialogMotion::shown();
    let before = Instant::now();
    h.send(Message::TechniquePicker(technique_picker::Message::Cancel));
    let after = Instant::now();
    assert!(h.screen.technique_picker().is_none(), "closed at once");
    let going = &h
        .screen
        .closing_picker
        .as_ref()
        .expect("drawn as it goes")
        .1;
    assert_goes(going, before, after);
    h.send(Message::DialogFrame(after + t));
    assert!(h.screen.closing_picker.is_none(), "dropped once gone");
}

/// The page draws its note editor at the time of the frame before the
/// last, as the app draws its dialogs (its clock is the frames it has
/// handled, and it handles one once the next is drawn): the editor's first
/// two frames drew it at nothing and its third barely. It takes a press
/// once it has shown, from when that one was on screen, for long enough to
/// be taken in.
#[test]
fn the_note_editor_takes_no_press_until_frames_have_shown_it_long_enough_to_read() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::confirm_dialog::{testing, DialogMotion, READ_TIME};
    use iced::mouse;
    let mut h = Harness::open(Setup::default());
    h.click(track_row::ADD_NOTE);
    // Its fade from `t0`, past the page's clock; its frames a 60th of a
    // second apart.
    let t0 = Instant::now() + std::time::Duration::from_secs(1);
    h.screen.editor_motion = DialogMotion::opening(t0);
    let frame = |k: u32| t0 + 16 * k * MS;
    // The click that opened it was not near where it is clicked.
    testing::opened_by_a_click(Point::new(5.0, 5.0), t0 - 30 * MS);
    let cancel = h.find("Cancel").expect("its Cancel").bounds().center();
    let mut window = Frames::new(h.size);
    window.point_at(cancel);
    let click = [
        IcedEvent::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        IcedEvent::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    // When the first frame that showed it was on screen: as the next began.
    let mut shown = None;
    for k in 1..=40 {
        // Frame `k` drawn at the time of frame `k - 2`.
        if k > 2 {
            h.send(Message::DialogFrame(frame(k - 2)));
        }
        let card = h.screen.editor_motion.fade(h.screen.dialog_now).card;
        // A click handed in after the frame before.
        let events: &[IcedEvent] = if k > 1 { &click } else { &[] };
        let (_, messages) = window.frame_messages(h.screen.view(), events, frame(k));
        let cancelled = messages
            .iter()
            .any(|m| matches!(m, Message::NoteEditor(note_editor::Message::Cancel)));
        // It came after the frame before the last began.
        let read = shown.is_some_and(|first| frame(k) - 32 * MS >= first + READ_TIME);
        assert_eq!(cancelled, read, "a click after frame {}", k - 1);
        if cancelled {
            // The third frame drew it barely, and `READ_TIME` is 13 frames
            // on from the fourth.
            assert_eq!(k, 19);
            return;
        }
        if card > 0.0 {
            shown.get_or_insert(frame(k + 1));
        }
    }
    panic!("no click taken");
}

/// A double click on the note editor's Add pinned the note, then pressed
/// what the card had covered (here a take's row, which it selected). What a
/// closed modal uncovers takes no second click of the click that closed it
/// (`closed`): handed in before the page is drawn again, or after.
#[test]
fn a_double_click_on_the_note_editors_add_leaves_what_it_uncovers_alone() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::confirm_dialog::{settle, DialogMotion};
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse;
    let click = [
        IcedEvent::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        IcedEvent::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    let interval = settle();
    // What the second click, `after` the first, did; the first after
    // `frames` frames of the page since (or each it asked for).
    let double_click = |frames: Option<u32>, after: Duration| -> Vec<Message> {
        last_press::forget();
        // Takes enough to lie under the editor's card.
        let mut h = Harness::open(Setup {
            practice: practice(
                (1..=12)
                    .map(|n| take(&format!("t{n}"), &format!("Take {n}")))
                    .collect(),
            ),
            ..Setup::default()
        });
        h.size = Size::new(1200.0, 800.0);
        h.click(track_row::ADD_NOTE);
        h.send(Message::NoteEditor(note_editor::Message::Edit(
            iced::widget::text_editor::Action::Edit(iced::widget::text_editor::Edit::Paste(
                Arc::new("breath runs out here".into()),
            )),
        )));
        h.screen.editor_motion = DialogMotion::shown();
        let add = h.find("Add").expect("its Add").bounds().center();
        // Drawn as the app draws it, which sees each click.
        let mut window = Frames::new(h.size);
        window.point_at(add);
        // The editor on screen a while, its Add then clicked.
        let t0 = Instant::now() + interval * 2;
        let _ = window.drawn(|| track(h.screen.view()), t0 - interval, t0 - MS);
        let (_, messages) = handled_at(t0, || {
            window.frame_messages(track(h.screen.view()), &click, t0)
        });
        h.feed(messages);
        h.settle();
        assert!(h.screen.note_editor().is_none(), "added");
        let second = t0 + after;
        match frames {
            Some(frames) => {
                for n in 0..frames {
                    let _ = window.frame(track(h.screen.view()), &[], t0 + (n + 1) * 16 * MS);
                }
            }
            None => {
                let _ = window.drawn(|| track(h.screen.view()), t0 + 16 * MS, second - MS);
            }
        }
        let (_, messages) = handled_at(second, || {
            window.frame_messages(track(h.screen.view()), &click, second)
        });
        messages
    };
    // Something of the page lies there: a click once it has settled is
    // taken.
    let settled = double_click(None, interval + 100 * MS);
    assert!(!settled.is_empty(), "a click there, settled");
    for (frames, after) in [(0, 100 * MS), (1, 100 * MS), (3, interval * 4 / 5)] {
        let messages = double_click(Some(frames), after);
        assert!(
            messages.is_empty(),
            "{frames} frames, {after:?}: {messages:?}"
        );
    }
}

/// A click at `at` on the page as the app draws it (fed to the page), then
/// one `after` it at the same place, the page drawn between as the app
/// draws it: what the first sent, and what the second did.
fn double_click_at(h: &mut Harness, at: Point, after: Duration) -> (Vec<Message>, Vec<Message>) {
    two_clicks(h, at, Vector::ZERO, after)
}

/// [`double_click_at`], the second click `on` from the first.
fn two_clicks(
    h: &mut Harness,
    at: Point,
    on: Vector,
    after: Duration,
) -> (Vec<Message>, Vec<Message>) {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::confirm_dialog::settle;
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse;
    let click = [
        IcedEvent::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
        IcedEvent::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
    ];
    last_press::forget();
    let interval = settle();
    let mut window = Frames::new(h.size);
    window.point_at(at);
    // The page on screen a while, then clicked.
    let t0 = Instant::now() + interval * 2;
    let _ = window.drawn(|| track(h.screen.view()), t0 - interval, t0 - MS);
    let (_, first) = handled_at(t0, || {
        window.frame_messages(track(h.screen.view()), &click, t0)
    });
    h.feed(first.clone());
    let second = t0 + after;
    let _ = window.drawn(|| track(h.screen.view()), t0 + 16 * MS, second - MS);
    window.point_at(at + on);
    let (_, sent) = handled_at(second, || {
        window.frame_messages(track(h.screen.view()), &click, second)
    });
    h.feed(sent.clone());
    (first, sent)
}

/// A double click on the lyrics' Edit opened the editor and closed it
/// again: its second click pressed Edit, now on, which leads back to
/// reading. A double click on the side panel's rail opened the panel and
/// closed it again, its Hide having come in under the pointer. The second
/// click goes nowhere; a click once the double click is over switches back
/// as ever.
#[test]
fn a_double_click_on_a_toggle_leaves_it_as_its_first_click_did() {
    use crate::ui::core::widgets::animated::testing::MS;
    use crate::ui::core::widgets::confirm_dialog::settle;
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::LyricsMode;
    use lyrics_panel::LyricsMode as Panel;
    use vocara_model::models::lyric_line::LyricLine;
    let interval = settle();
    let page = || {
        let mut p = practice(vec![take("t1", "Take 1")]);
        p.lyrics = vec![
            LyricLine::new("First line", Some(1200)),
            LyricLine::new("Second line", Some(4800)),
        ];
        Harness::open(Setup {
            practice: p,
            ..Setup::default()
        })
    };
    let edit = lyrics_panel::Message::SetLyricsMode;
    for (after, second) in [
        (100 * MS, vec![]),
        (interval * 4 / 5, vec![]),
        (interval + 100 * MS, vec![edit(Panel::Read)]),
    ] {
        let mut h = page();
        let at = h
            .find(lyrics_panel::EDIT_TIP)
            .expect("Edit")
            .bounds()
            .center();
        let (first, sent) = double_click_at(&mut h, at, after);
        let lyrics = |sent: Vec<Message>| -> Vec<lyrics_panel::Message> {
            sent.into_iter()
                .filter_map(|m| match m {
                    Message::Lyrics(m) => Some(m),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(lyrics(first), [edit(Panel::Edit)]);
        assert_eq!(lyrics(sent), second, "Edit, {after:?} after");
        let open = second.is_empty();
        let mode = if open {
            LyricsMode::Edit
        } else {
            LyricsMode::Read
        };
        assert_eq!(h.vm().lyrics_mode(), mode, "{after:?} after");
    }
    // The rail, where the open panel's Hide comes.
    for (after, open) in [(100 * MS, true), (interval + 100 * MS, false)] {
        let mut h = page();
        let hide = h
            .find(lyrics_panel::HIDE_TIP)
            .expect("Hide")
            .bounds()
            .center();
        h.send(Message::Lyrics(lyrics_panel::Message::ToggleLyricsPanel));
        let rail = h.find(lyrics_panel::SHOW_TIP).expect("the rail").bounds();
        assert!(rail.contains(hide), "the rail lies where Hide comes");
        let _ = double_click_at(&mut h, hide, after);
        assert_eq!(h.vm().lyrics_open(), open, "the rail, {after:?} after");
    }
}

#[test]
fn a_closed_dialog_whose_last_frame_came_late_still_goes() {
    // Its last frame handled just before the end, the clock past it when
    // the frames are asked for again: they go on until one at the end lets
    // it go. Judged by the clock alone, the faded editor stayed drawn.
    use crate::ui::core::widgets::confirm_dialog::{DialogMotion, TRANSITION};
    let mut h = Harness::open(Setup::default());
    h.click(track_row::ADD_NOTE);
    h.screen.editor_motion = DialogMotion::shown();
    // The motion starts between `before` and `after`: a frame 5 ms short of
    // `before`'s end is short of its end, and 30 ms past `after`'s is past.
    let before = Instant::now();
    h.click("Cancel");
    let after = Instant::now();
    h.send(Message::DialogFrame(
        before + TRANSITION - Duration::from_millis(5),
    ));
    let late = after + TRANSITION + Duration::from_millis(30);
    assert!(
        !h.screen.dialogs_animating(late),
        "the clock is past the end"
    );
    assert!(h.screen.closing_editor.is_some(), "still drawn");
    assert!(h.screen.wants_dialog_frames(late), "so the frames go on");
    h.send(Message::DialogFrame(late));
    assert!(h.screen.closing_editor.is_none(), "gone");
    assert!(!h.screen.wants_dialog_frames(late), "and the frames stop");
}

// The picker over an empty library had no way to it: its button opens the
// library over the page, as Home's Techniques does, Back coming back.
#[test]
fn the_technique_pickers_empty_library_opens_the_library() {
    let mut h = Harness::open(Setup::default());
    h.click(track_row::ADD_TECHNIQUE);
    h.settle();
    h.click(technique_picker::OPEN_LIBRARY);
    assert!(h.screen.technique_picker().is_none(), "closed");
    assert_eq!(h.navigations, vec![Navigation::Push(Route::Techniques)]);
}

#[test]
fn the_technique_picker_lists_the_library_and_adds_the_pick() {
    let twang = Technique::new("T1", "Twang", at(), at());
    let mut h = Harness::open(Setup {
        techniques: vec![twang],
        ..Setup::default()
    });
    h.at_ms(2000);
    h.click(track_row::ADD_TECHNIQUE);
    let picker = h.screen.technique_picker().expect("the picker opened");
    assert_eq!(picker.title(), "Add technique at 0:02");
    assert!(picker.is_loading());
    h.settle();
    assert!(!h.screen.technique_picker().expect("open").is_loading());
    h.click("Twang");
    assert!(h.screen.technique_picker().is_none());
    h.settle();
    let markers = &h.track("t1").technique_markers;
    assert_eq!(markers.len(), 1);
    assert_eq!(
        (markers[0].technique_name.as_str(), markers[0].position_ms),
        ("Twang", 2000)
    );
    // Removing it asks first.
    let marker = markers[0].id.clone();
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::EditTechnique(marker),
    });
    h.click(crate::ui::song_practice_detail::widgets::track_context_menu::REMOVE_MARKER);
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    // Its time too, as its menu reads it: a take's two Twang markers read
    // alike.
    assert_eq!(confirm.title, "Remove \u{201c}Twang\u{201d} at 0:02?");
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(h.track("t1").technique_markers.is_empty());
    // Off the second, to the tenth, as the marker's menu then reads it (the
    // picker said "at 0:15", its marker "0:15.1").
    h.at_ms(15_100);
    h.click(track_row::ADD_TECHNIQUE);
    let picker = h.screen.technique_picker().expect("the picker opened");
    assert_eq!(picker.title(), "Add technique at 0:15.1");
}

// Cry picked twice at 0:00 stacked two identical markers: two "0:00 · Cry"
// rows in the list, one marker drawn over the other. The picker shows a
// technique already there as added and does not add it again; elsewhere
// it adds as before.
#[test]
fn a_technique_already_marked_at_the_playhead_is_not_added_twice() {
    let mut h = Harness::open(Setup {
        techniques: vec![
            Technique::new("T1", "Cry", at(), at()),
            Technique::new("T2", "Twang", at(), at()),
        ],
        ..Setup::default()
    });
    h.at_ms(0);
    h.click(track_row::ADD_TECHNIQUE);
    h.settle();
    assert!(!h.shows(technique_picker::ADDED));
    h.click("Cry");
    h.settle();
    assert_eq!(h.track("t1").technique_markers.len(), 1);

    h.click(track_row::ADD_TECHNIQUE);
    h.settle();
    assert_eq!(h.count(technique_picker::ADDED), 1, "Cry, not Twang");
    // A tap on it, and Return (the highlight passes it over to Twang), do
    // not add a second Cry.
    h.click("Cry");
    assert!(h.screen.technique_picker().is_some(), "still open");
    assert_eq!(
        h.screen
            .technique_picker()
            .and_then(|p| p.highlighted())
            .map(|t| t.name.as_str()),
        Some("Twang")
    );
    h.send(Message::TechniquePicker(technique_picker::Message::Query(
        "cry".into(),
    )));
    h.send(Message::TechniquePicker(
        technique_picker::Message::PickHighlighted,
    ));
    h.send(Message::TechniquePicker(technique_picker::Message::Pick(
        "T1".into(),
    )));
    assert!(h.screen.technique_picker().is_some(), "still open");
    h.send(Message::TechniquePicker(technique_picker::Message::Cancel));
    // Nor does the view model, whatever asks it.
    drop(h.screen.vm.add_technique("t1", "T1", "Cry", 0, None));
    let markers = &h.track("t1").technique_markers;
    assert_eq!(markers.len(), 1, "{markers:?}");

    // At another time it is added as before.
    h.at_ms(2000);
    h.click(track_row::ADD_TECHNIQUE);
    h.settle();
    assert!(!h.shows(technique_picker::ADDED));
    h.click("Cry");
    h.settle();
    assert_eq!(h.track("t1").technique_markers.len(), 2);
}

// A technique added from the header of a take that was not selected changed
// nothing on the page: it looked as if it had failed. The take is selected
// now, as its menu selects it, so that the Techniques tab lists its own; and
// where neither the tab nor the take's lane shows them, a snack bar says it.
#[test]
fn adding_a_technique_from_a_header_shows_that_it_was_added() {
    let open = || {
        Harness::open(Setup {
            practice: practice(vec![take("t1", "Take 1"), take("t2", "Take 2")]),
            techniques: vec![Technique::new("T1", "Twang", at(), at())],
            ..Setup::default()
        })
    };
    let add = |h: &mut Harness| {
        h.at_ms(2000);
        h.send(Message::Row {
            track_id: "t2".into(),
            message: track_row::Message::AddTechnique,
        });
        h.settle();
        h.click("Twang");
        h.settle();
        assert_eq!(h.track("t2").technique_markers.len(), 1);
        assert_eq!(h.vm().selected_track_id(), Some("t2"));
    };
    let tab = |tab| Message::Lyrics(lyrics_panel::Message::SetRightTab(tab));

    // On another tab: said, and the tab counts it.
    let mut h = open();
    assert_ne!(h.vm().selected_track_id(), Some("t2"));
    add(&mut h);
    assert_eq!(
        h.screen.snack(),
        Some("Added \u{201c}Twang\u{201d} at 0:02.")
    );

    // Its list shows it.
    let mut h = open();
    h.send(tab(lyrics_panel::RightTab::Techniques));
    assert!(!h.shows("Twang"));
    add(&mut h);
    assert!(h.shows("Twang"));
    assert_eq!(h.screen.snack(), None);

    // That list folded away: said.
    let mut h = open();
    h.send(tab(lyrics_panel::RightTab::Techniques));
    h.send(Message::Lyrics(lyrics_panel::Message::ToggleLyricsPanel));
    add(&mut h);
    assert!(h.screen.snack().is_some());

    // Its lane shows it, folded out and not.
    for folded_out in [true, false] {
        let mut h = open();
        h.send(Message::Lanes {
            track_id: "t2".into(),
            message: analysis_lanes::Message::ToggleLane {
                track_id: "t2".into(),
                lane: AnalysisLane::Technique,
            },
        });
        if folded_out {
            h.send(Message::Row {
                track_id: "t2".into(),
                message: track_row::Message::ToggleExpand,
            });
        }
        add(&mut h);
        assert_eq!(h.screen.snack().is_none(), folded_out);
    }
}

// The note button beside it selects the take too: the Notes tab listed
// another take's notes, without the one just added.
#[test]
fn a_note_added_from_a_header_is_in_the_list_of_its_take() {
    let mut h = Harness::open(Setup {
        practice: practice(vec![take("t1", "Take 1"), take("t2", "Take 2")]),
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "t2".into(),
        message: track_row::Message::AddNote,
    });
    assert!(h.screen.note_editor().is_some());
    assert_eq!(h.vm().selected_track_id(), Some("t2"));
}

// With a bus selected Notes listed every take's notes, and Techniques told
// the singer to select a take: each lists every take's now.
#[test]
fn with_a_bus_selected_notes_and_techniques_both_list_every_takes() {
    let marked = |id: &str, name: &str, technique: &str, position_ms| AudioTrack {
        technique_markers: vec![TechniqueMarker {
            id: format!("{id}-m"),
            position_ms,
            end_ms: None,
            technique_id: String::new(),
            technique_name: technique.into(),
            created_at: at(),
            updated_at: at(),
        }],
        ..take(id, name)
    };
    let mut song = practice(vec![
        marked("t1", "Take 1", "Twang", 800),
        marked("t2", "Take 2", "Belt", 400),
    ]);
    song.fx_buses = vec![Arc::new(FxBus::new("b1", "Bus 1", TrackFx::flat()))];
    let mut h = Harness::open(Setup {
        practice: song,
        ..Setup::default()
    });
    let tab = |tab| Message::Lyrics(lyrics_panel::Message::SetRightTab(tab));
    h.send(Message::SelectBus("b1".into()));
    h.send(tab(lyrics_panel::RightTab::Notes));
    assert!(h.shows("All notes"));
    h.send(tab(lyrics_panel::RightTab::Techniques));
    assert!(h.shows("All techniques") && h.shows("Twang") && h.shows("Belt"));
    // One tapped opens its take, at its time.
    h.click("Twang");
    assert_eq!(h.vm().selected_track_id(), Some("t1"));
    assert_eq!(h.vm().position(), Duration::from_millis(800));
    assert!(!h.shows("All techniques") && !h.shows("Belt"));
}

// A technique renamed in the library left its markers on the old name, and
// one deleted left them reading like a newer technique of that name: a
// marker reads its technique's name now, and one whose technique was
// deleted its last name, faint, saying so under the pointer.
#[test]
fn a_marker_reads_its_techniques_name_now_and_says_when_it_was_deleted() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::DELETED_TECHNIQUE;
    use vocara_model::models::technique_marker::TechniqueMarker;
    let marker = |id: &str, technique_id: &str, name: &str, at_ms| TechniqueMarker {
        id: id.into(),
        position_ms: at_ms,
        end_ms: None,
        technique_id: technique_id.into(),
        technique_name: name.into(),
        created_at: at(),
        updated_at: at(),
    };
    let mut t = take("t1", "Take 1");
    t.technique_markers = vec![
        marker("m1", "T1", "Head voice", 1000),
        marker("m2", "T2", "Twang voice", 3000),
        marker("m3", "T3", "Belt", 5000),
    ];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t]),
        techniques: vec![
            Technique::new("T1", "Falsetto", at(), at()),
            Technique::new("T2", "Twang voice", at(), at()),
        ],
        ..Setup::default()
    });
    h.send(Message::Lyrics(lyrics_panel::Message::SetRightTab(
        lyrics_panel::RightTab::Techniques,
    )));
    assert!(h.shows("Falsetto"), "by its name now");
    assert!(!h.shows("Head voice"));
    assert!(h.shows("Belt"), "no row here: the name it was made with");
    let remove_title = |h: &mut Harness, marker: &str| {
        h.send(Message::Lanes {
            track_id: "t1".into(),
            message: analysis_lanes::Message::EditTechnique(marker.into()),
        });
        h.click(crate::ui::song_practice_detail::widgets::track_context_menu::REMOVE_MARKER);
        let Dialog::Confirm(confirm) = h.dialog() else {
            panic!("a confirmation");
        };
        let title = confirm.title.clone();
        h.answer(DialogResult::Confirmed(false));
        title
    };
    assert_eq!(
        remove_title(&mut h, "m1"),
        "Remove \u{201c}Falsetto\u{201d} at 0:01?"
    );

    // Renamed again in the library the picker opened, and the other one
    // renamed then deleted: back on the page, the markers read the new
    // names, the deleted one's said deleted. Before, that one went back
    // to the name its marker was made with.
    h.techniques
        .save_technique(&Technique::new("T1", "Head register", at(), at()))
        .expect("renamed");
    h.techniques
        .save_technique(&Technique::new("T2", "Twang", at(), at()))
        .expect("renamed");
    h.techniques.delete_technique("T2").expect("deleted");
    let step = h.screen.on_returned();
    h.absorb(step);
    h.settle();
    assert!(h.shows("Head register"));
    assert!(h.shows("Twang"));
    assert!(!h.shows("Twang voice"));
    assert_eq!(
        remove_title(&mut h, "m1"),
        "Remove \u{201c}Head register\u{201d} at 0:01?"
    );
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::MarkerName;
    let names = &h.screen.shown.technique_names;
    assert_eq!(
        names.of(&marker("m2", "T2", "Twang voice", 0)),
        MarkerName {
            name: "Twang",
            deleted: true,
        }
    );
    assert_eq!(
        names.of(&marker("m3", "T3", "Belt", 0)),
        MarkerName {
            name: "Belt",
            deleted: true,
        }
    );
    assert!(DELETED_TECHNIQUE.contains("deleted from the library"));
}

// A marker kept with its end at its start (old or synced data) reads as a
// point everywhere, so its remove question says "at" with the point it
// shows: it asked "Remove “Cry” across 0:06?", going by the stored end.
#[test]
fn a_marker_whose_end_is_its_start_is_asked_about_at_its_point() {
    use vocara_model::models::technique_marker::TechniqueMarker;
    let mut t = take("t1", "Take 1");
    t.technique_markers = vec![TechniqueMarker {
        id: "m1".into(),
        position_ms: 6000,
        end_ms: Some(6000),
        technique_id: "T1".into(),
        technique_name: "Cry".into(),
        created_at: at(),
        updated_at: at(),
    }];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t]),
        techniques: vec![Technique::new("T1", "Cry", at(), at())],
        ..Setup::default()
    });
    h.send(Message::Lanes {
        track_id: "t1".into(),
        message: analysis_lanes::Message::EditTechnique("m1".into()),
    });
    h.click(crate::ui::song_practice_detail::widgets::track_context_menu::REMOVE_MARKER);
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Remove \u{201c}Cry\u{201d} at 0:06?");
    // The editor's title goes by the same test.
    assert_eq!(
        note_editor::note_editor_title(6000, Some(6000)),
        "Note at 0:06"
    );
    assert_eq!(
        note_editor::note_editor_title(6000, Some(9000)),
        "Note across 0:06 \u{2013} 0:09"
    );
}

// Every applied sync page read the names again, and the reads run side by
// side: an older read's reply landing last put its older names back. Now
// only a page that carries a technique reads them, and an older reply is
// dropped.
#[test]
fn the_names_are_read_for_a_page_with_a_technique_and_an_older_reply_loses() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::{
        Job, JobKind,
    };
    use vocara_model::models::technique_marker::TechniqueMarker;
    let mut t = take("t1", "Take 1");
    t.technique_markers = vec![TechniqueMarker {
        id: "m1".into(),
        position_ms: 1000,
        end_ms: None,
        technique_id: "T1".into(),
        technique_name: "Head voice".into(),
        created_at: at(),
        updated_at: at(),
    }];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t]),
        techniques: vec![Technique::new("T1", "Falsetto", at(), at())],
        ..Setup::default()
    });
    let page = |techniques: &[&str]| RemoteApplied {
        rows: Vec::new(),
        practice_ids: Default::default(),
        technique_ids: techniques.iter().map(|s| s.to_string()).collect(),
    };
    // The names reads a page starts, the rest of its work left unrun.
    let reads = |h: &mut Harness, event: RemoteApplied| -> Vec<Job> {
        h.screen
            .handle(Message::RemoteApplied(event))
            .work
            .into_iter()
            .filter_map(|work| match work {
                Effect::Run(job) if job.kind() == JobKind::Techniques => Some(job),
                _ => None,
            })
            .collect()
    };
    assert!(reads(&mut h, page(&[])).is_empty(), "no technique, no read");

    let older = reads(&mut h, page(&["T1"])).pop().expect("a read");
    let older = Message::Job(Landed::new(older.run()));
    h.techniques
        .save_technique(&Technique::new("T1", "Head register", at(), at()))
        .expect("renamed");
    let newer = reads(&mut h, page(&["T1"])).pop().expect("a read");
    let newer = Message::Job(Landed::new(newer.run()));
    h.send(newer);
    h.send(older);
    h.settle();
    let m1 = h.track("t1").technique_markers[0].clone();
    assert_eq!(h.screen.shown.technique_names.of(&m1).name, "Head register");
}

/// The characters the open note editor's field took.
fn typed_in_note(messages: &[Message]) -> String {
    use iced::widget::text_editor::{Action, Edit};
    messages
        .iter()
        .filter_map(|m| match m {
            Message::NoteEditor(note_editor::Message::Edit(Action::Edit(Edit::Insert(c)))) => {
                Some(*c)
            }
            _ => None,
        })
        .collect()
}

// The editors are dialogs of their own in Dart, untouched by the page's snack
// bars. iced matches a stack's layers by position: a snack bar that came or
// went under the note editor moved it, its field was made anew, and what the
// user typed next went nowhere.
#[test]
fn the_note_editor_keeps_the_keyboard_as_a_snack_bar_comes_and_goes() {
    use iced_test::simulator::typewrite;
    let mut h = Harness::open(Setup::default());
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::AddNote,
    });
    let title = h.find("Note at 0:00").expect("the editor").bounds();
    let mut ui = LiveUi::new(h.size);
    // Into the field, under the title, and typing.
    // On screen: a dialog takes no press before.
    let mut events = shown_now(&mut h);
    events.extend([
        live_ui::move_to(title.x + 60.0, title.y + 50.0),
        live_ui::press(),
        live_ui::release(),
    ]);
    events.extend(typewrite("a"));
    let messages = ui.run(h.screen.view(), events);
    assert_eq!(typed_in_note(&messages), "a");
    h.feed(messages);
    // A toast arrives meanwhile (an edit's, say).
    h.send(Message::RefusedDrop(WAIT_FOR_SAVE));
    assert!(h.screen.snack().is_some());
    let messages = ui.run(h.screen.view(), typewrite("b"));
    assert_eq!(typed_in_note(&messages), "b", "a snack bar came");
    h.feed(messages);
    // And its time runs out, and it leaves.
    let seq = h.screen.snack_seq().expect("a snack bar");
    snack::testing::pass(snack::TRANSITION + SNACK_DURATION);
    h.send(Message::SnackExpired(seq));
    snack::testing::pass(snack::TRANSITION);
    h.send(Message::SnackFrame(snack::now()));
    assert!(h.screen.snack().is_none());
    let messages = ui.run(h.screen.view(), typewrite("c"));
    assert_eq!(typed_in_note(&messages), "c", "the snack bar went");
}

// A tap on the barrier keeps a note with unsaved text open, but the press
// took the keyboard out of the field: what was typed next went nowhere. It
// asks whether to discard the text now; kept, the field has the keyboard.
#[test]
fn the_note_editor_keeps_the_keyboard_after_a_tap_on_its_barrier() {
    use iced_test::simulator::typewrite;
    let mut h = Harness::open(Setup::default());
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::AddNote,
    });
    let title = h.find("Note at 0:00").expect("the editor").bounds();
    let mut ui = LiveUi::new(h.size);
    // On screen: a dialog takes no press before.
    let mut events = shown_now(&mut h);
    events.extend([
        live_ui::move_to(title.x + 60.0, title.y + 50.0),
        live_ui::press(),
        live_ui::release(),
    ]);
    events.extend(typewrite("a"));
    let messages = ui.run(h.screen.view(), events);
    assert_eq!(typed_in_note(&messages), "a");
    h.feed(messages);
    // A tap on the barrier, far from the card.
    let messages = ui.run(
        h.screen.view(),
        [
            live_ui::move_to(300.0, 760.0),
            live_ui::press(),
            live_ui::release(),
        ],
    );
    let mut handle = |h: &mut Harness, message| {
        let mut step = h.screen.handle(message);
        let task = std::mem::replace(&mut step.update.task, Task::none());
        h.absorb(step);
        ui.perform(h.screen.view(), task);
    };
    for message in messages {
        handle(&mut h, message);
    }
    assert!(h.screen.note_editor().is_some(), "kept open");
    let request = h.dialog.take().expect("asked whether to discard");
    handle(&mut h, (request.on_result)(DialogResult::Confirmed(false)));
    let messages = ui.run(h.screen.view(), typewrite("b"));
    assert_eq!(typed_in_note(&messages), "b", "typing goes on");
}

// The picker's search, likewise.
#[test]
fn the_technique_picker_keeps_the_keyboard_as_a_snack_bar_goes() {
    use iced_test::selector::Candidate;
    use iced_test::simulator::typewrite;
    let mut h = Harness::open(Setup::default());
    // A toast showing as the picker opens.
    h.send(Message::RefusedDrop(WAIT_FOR_SAVE));
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::AddTechnique,
    });
    h.settle();
    let mut ui = LiveUi::new(h.size);
    let search = ui
        .find(h.screen.view(), |c: Candidate<'_>| match &c {
            Candidate::TextInput { .. } => Some(Target::from(c)),
            _ => None,
        })
        .expect("the search field")
        .bounds();
    let query = |messages: &[Message]| {
        messages.iter().rev().find_map(|m| match m {
            Message::TechniquePicker(technique_picker::Message::Query(q)) => Some(q.clone()),
            _ => None,
        })
    };
    // On screen: a dialog takes no press before.
    let mut events = shown_now(&mut h);
    events.extend([
        live_ui::move_to(search.center_x(), search.center_y()),
        live_ui::press(),
        live_ui::release(),
    ]);
    events.extend(typewrite("t"));
    let messages = ui.run(h.screen.view(), events);
    assert_eq!(query(&messages).as_deref(), Some("t"));
    h.feed(messages);
    let seq = h.screen.snack_seq().expect("a snack bar");
    snack::testing::pass(snack::TRANSITION + SNACK_DURATION);
    h.send(Message::SnackExpired(seq));
    snack::testing::pass(snack::TRANSITION);
    h.send(Message::SnackFrame(snack::now()));
    let messages = ui.run(h.screen.view(), typewrite("w"));
    assert_eq!(
        query(&messages).as_deref(),
        Some("tw"),
        "the snack bar went"
    );
}

// --------------------------------------------------------------- the menus

// playhead_repaint_test: 'deleting a clip asks first, as deleting a take
// does'.
#[test]
fn deleting_a_clip_asks_first_as_deleting_a_take_does() {
    let mut t = take("t1", "Take 1");
    t.clips = vec![
        AudioClip {
            id: "c1".into(),
            audio_file_path: "/pool/c1.wav".into(),
            duration_ms: 400,
            start_ms: 0,
            waveform_peaks: Vec::new(),
        },
        AudioClip {
            id: "c2".into(),
            audio_file_path: "/pool/c2.wav".into(),
            duration_ms: 400,
            start_ms: 500,
            waveform_peaks: Vec::new(),
        },
    ];
    let mut h = Harness::open(Setup {
        practice: practice(vec![t]),
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ClipContextMenu("c2".into()),
    });
    h.click(DELETE_CLIP);
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Delete this clip?");
    assert_eq!(
        h.track("t1").clips.len(),
        2,
        "nothing deleted before the answer"
    );
    h.answer(DialogResult::Confirmed(false));
    assert_eq!(h.track("t1").clips.len(), 2, "cancelled");

    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ClipContextMenu("c2".into()),
    });
    h.click(DELETE_CLIP);
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    let clips: Vec<String> = h.track("t1").clips.iter().map(|c| c.id.clone()).collect();
    assert_eq!(clips, ["c1"]);
}

// A toast covers what is under it for seconds: a press on it goes there,
// which it swallowed.
#[test]
fn a_toast_takes_no_press_meant_for_what_it_covers() {
    let mut h = Harness::open(Setup::default());
    // A window low enough for the toast to lie over the empty backing's row.
    let row = h
        .find("Drag a backing track here, or click to browse")
        .expect("the row")
        .bounds();
    h.size.height = row.center_y() + 70.0;
    let pressed = |h: &Harness, at: Point| -> Vec<String> {
        let mut ui = h.ui();
        ui.point_at(at);
        ui.simulate(iced_test::simulator::click());
        ui.into_messages().map(|m| format!("{m:?}")).collect()
    };
    h.screen
        .toast("Wait for the current edit to finish.".into());
    // In, all the way.
    h.send(Message::SnackFrame(snack::now() + Duration::from_secs(1)));
    let at = h
        .find("Wait for the current edit to finish.")
        .expect("the toast")
        .bounds()
        .center();
    let over = pressed(&h, at);
    let seq = h.screen.snack_seq().expect("up");
    h.send(Message::SnackExpired(seq));
    h.send(Message::SnackFrame(snack::now() + Duration::from_secs(9)));
    assert!(h.find("Wait for the current edit to finish.").is_none());
    let without = pressed(&h, at);
    assert!(!without.is_empty(), "something is under it");
    assert_eq!(over, without);
}

// A toast ran the window's width along its bottom: it covered the fader at
// the inspector's foot and the dock's tabs for as long as it was up. In the
// smallest window, with a text of more than a line, it is clear of both.
#[test]
fn a_toast_covers_neither_the_inspectors_foot_nor_the_docks_tabs() {
    use crate::ui::song_practice_detail::widgets::{bottom_dock, left_panel};
    let mut h = Harness::open(Setup::default());
    h.size = crate::app::MIN_WINDOW_SIZE;
    let said = "No audio device is available. Connect one, then reopen this practice, or go on \
                without sound.";
    h.screen.toast(said.into());
    h.send(Message::SnackFrame(snack::now() + Duration::from_secs(1)));
    let text = h.find(said).expect("the toast").bounds();
    // Its card, round the text.
    let card = text.expand(iced::Padding::from([14, 16]));
    assert!(card.x >= left_panel::PANEL_WIDTH, "{card:?}");
    let tabs = h.size.height - bottom_dock::TAB_BAR_HEIGHT;
    assert!(card.y + card.height <= tabs, "{card:?}");
    let tab = h.find("Summary").expect("the dock's first tab").bounds();
    assert!(tab.y >= tabs, "the tabs at the window's foot: {tab:?}");
}

// Escape leaves the lyrics Focus view on the page too, through the window
// backdrop the page lays it on.
#[test]
fn escape_leaves_the_lyrics_focus_view_on_the_page() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsFocus(true)));
    assert!(h.vm().lyrics_focus());
    let escape = iced_test::simulator::press_key(
        iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
        None,
    );
    let messages: Vec<Message> = {
        let mut ui = h.ui();
        let _ = ui.simulate([escape]);
        ui.into_messages().collect()
    };
    h.feed(messages);
    assert!(!h.vm().lyrics_focus());
}

// The Focus view has no transport and holds the keyboard: Space plays and
// pauses there, as the transport's button does.
#[test]
fn space_plays_and_pauses_in_the_lyrics_focus_view() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::Lyrics(lyrics_panel::Message::SetLyricsFocus(true)));
    let mut space = || {
        let key = iced_test::simulator::press_key(
            iced::keyboard::Key::Named(iced::keyboard::key::Named::Space),
            Some(" ".into()),
        );
        let messages: Vec<Message> = {
            let mut ui = h.ui();
            let _ = ui.simulate([key]);
            ui.into_messages().collect()
        };
        h.feed(messages);
        h.vm().playback().is_playing()
    };
    assert!(space(), "plays");
    assert!(!space(), "pauses");
    assert!(h.vm().lyrics_focus(), "still in focus");
}

// Sync's Clear asks first, as Delete clip does: one click took a whole
// song's tap timing at once, saved, with nothing to go back to.
#[test]
fn clearing_the_lyric_times_asks_first() {
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![
        LyricLine::new("First line", Some(1200)),
        LyricLine::new("Second line", Some(4800)),
    ];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let times = |h: &Harness| -> Vec<Option<i64>> {
        h.repo.stored().lyrics.iter().map(|l| l.time_ms).collect()
    };
    h.send(Message::Lyrics(lyrics_panel::Message::ClearLyricTimes));
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Clear all line times?");
    assert!(says_no_undo(confirm));
    h.answer(DialogResult::Confirmed(false));
    h.settle();
    assert_eq!(times(&h), [Some(1200), Some(4800)], "cancelled");

    h.send(Message::Lyrics(lyrics_panel::Message::ClearLyricTimes));
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert_eq!(times(&h), [None, None]);
    // With nothing timed there is nothing to ask about.
    h.send(Message::Lyrics(lyrics_panel::Message::ClearLyricTimes));
    assert!(h.dialog.is_none());
}

// A lyrics file imported over lyrics asks first, as Clear does: it replaced
// every line and its tap time at once, with nothing to go back to.
#[test]
fn importing_a_lyrics_file_over_lyrics_asks_first() {
    use iced::widget::text_editor::{Action, Edit};
    use vocara_model::models::lyric_line::LyricLine;
    let dir = tempfile::tempdir().expect("a temp dir");
    let file = dir.path().join("song.txt");
    std::fs::write(&file, "imported one\nimported two").expect("lyrics");
    let import = || {
        Message::Lyrics(lyrics_panel::Message::ImportLyricsFromFile(
            file.clone(),
            lyrics_panel::LyricsFileVia::Chosen,
        ))
    };
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![
        LyricLine::new("First line", Some(1200)),
        LyricLine::new("Second line", Some(4800)),
    ];
    let mut h = Harness::open(Setup {
        practice: p.clone(),
        ..Setup::default()
    });
    let stored = |h: &Harness| -> Vec<(String, Option<i64>)> {
        let lyrics = h.repo.stored().lyrics;
        lyrics.into_iter().map(|l| (l.text, l.time_ms)).collect()
    };
    let before = stored(&h);
    h.send(import());
    h.settle();
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Replace the current lyrics?");
    assert!(says_no_undo(confirm));
    // Destructive: Return does not confirm it, so a stray one loses nothing.
    assert!(confirm.destructive);
    h.answer(DialogResult::Confirmed(false));
    h.settle();
    assert_eq!(stored(&h), before, "cancelled");

    h.send(import());
    h.settle();
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    let words: Vec<String> = h.vm().lyrics().iter().map(|l| l.text.clone()).collect();
    assert_eq!(words, ["imported one", "imported two"]);

    // With no lyrics there is nothing to replace: it imports at once.
    let mut h = Harness::open(Setup::default());
    assert!(h.vm().lyrics().is_empty());
    h.send(import());
    h.settle();
    assert!(h.dialog.is_none());
    assert_eq!(h.vm().lyrics().len(), 2);

    // The page left while the file is read: it lands all the same, except
    // over lyrics, which nobody is left to be asked about.
    let mut h = Harness::open(Setup::default());
    h.send(import());
    h.screen.dispose(&h.services);
    h.settle();
    assert_eq!(h.repo.stored().lyrics.len(), 2);
    assert_eq!(h.failures, Vec::<String>::new());
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.send(import());
    h.screen.dispose(&h.services);
    h.settle();
    assert_eq!(stored(&h), before);
    assert!(h.dialog.is_none());
    let lost = "The lyrics file wasn\u{2019}t imported into \u{201C}Song\u{201D}";
    assert_eq!(h.failures, [format!("{lost}, which has lyrics already.")]);

    // Not over words typed there and not saved: closing the page threw them
    // away, asked first.
    let mut h = Harness::open(Setup::default());
    for m in [
        lyrics_panel::Message::SetLyricsMode(lyrics_panel::LyricsMode::Edit),
        lyrics_panel::Message::EditorAction(Action::Edit(Edit::Insert('x'))),
    ] {
        h.send(Message::Lyrics(m));
    }
    assert!(h.screen.unsaved_lyrics());
    h.send(import());
    h.screen.dispose(&h.services);
    h.settle();
    assert_eq!(h.repo.stored().lyrics.len(), 2);

    // One that cannot be read, or holds none, says so too.
    std::fs::write(&file, "\n\n").expect("no lyrics");
    let mut h = Harness::open(Setup::default());
    h.send(import());
    h.screen.dispose(&h.services);
    h.settle();
    assert_eq!(h.failures, [format!("{lost}.")]);
}

// The question names no file: of two given one after the other, only the last
// is asked about.
#[test]
fn of_two_lyrics_files_only_the_last_one_given_is_imported() {
    use vocara_model::models::lyric_line::LyricLine;
    let dir = tempfile::tempdir().expect("a temp dir");
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![LyricLine::new("First line", Some(1200))];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    for name in ["first", "last"] {
        let file = dir.path().join(format!("{name}.txt"));
        std::fs::write(&file, format!("{name} file")).expect("lyrics");
        h.send(Message::Lyrics(
            lyrics_panel::Message::ImportLyricsFromFile(file, lyrics_panel::LyricsFileVia::Dropped),
        ));
    }
    assert_eq!(h.screen.awaiting.len(), 1);
    h.settle();
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    let words: Vec<String> = h.vm().lyrics().iter().map(|l| l.text.clone()).collect();
    assert_eq!(words, ["last file"]);
}

// Two dropped at once, the first is read; the second went without a word.
// The question names it where there is one: a snack bar waited behind it.
#[test]
fn of_two_lyrics_files_dropped_together_the_one_read_is_named() {
    use lyrics_panel::LyricsFileVia;
    use vocara_model::models::lyric_line::LyricLine;
    let dir = tempfile::tempdir().expect("a temp dir");
    let file = dir.path().join("first.txt");
    std::fs::write(&file, "first file").expect("lyrics");
    let named = "Only \u{201C}first.txt\u{201D} was read. Lyrics come from one file at a time.";
    for (via, said) in [
        (LyricsFileVia::Dropped, None),
        (LyricsFileVia::DroppedWithOthers, Some(named)),
    ] {
        let mut h = Harness::open(Setup::default());
        h.send(Message::Lyrics(
            lyrics_panel::Message::ImportLyricsFromFile(file.clone(), via),
        ));
        h.settle();
        assert_eq!(h.screen.snack(), said);
        assert_eq!(h.vm().lyrics().len(), 1);

        let mut p = practice(vec![take("t1", "Take 1")]);
        p.lyrics = vec![LyricLine::new("First line", Some(1200))];
        let mut h = Harness::open(Setup {
            practice: p,
            ..Setup::default()
        });
        h.send(Message::Lyrics(
            lyrics_panel::Message::ImportLyricsFromFile(file.clone(), via),
        ));
        h.settle();
        let Dialog::Confirm(asked) = h.dialog() else {
            panic!("a confirmation");
        };
        let whose = said.map_or("The file\u{2019}s", |_| {
            "Only \u{201C}first.txt\u{201D} was read. Its"
        });
        assert_eq!(
            asked.body.as_deref(),
            Some(&*format!(
                "{whose} lyrics replace every line here, and their times. This cannot be undone."
            ))
        );
        assert_eq!(h.screen.snack(), None);
    }
}

// A file of the right type that holds no lyrics asked "Replace the current
// lyrics?" first, and said only once replaced that there were none in it.
#[test]
fn a_lyrics_file_without_lyrics_is_turned_away_before_the_question() {
    use vocara_model::models::lyric_line::LyricLine;
    let dir = tempfile::tempdir().expect("a temp dir");
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![LyricLine::new("First line", Some(1200))];
    for (name, holds, said) in [
        (
            "blank.txt",
            Some(b"\n  \n\n".to_vec()),
            "That file didn\u{2019}t contain any lyrics.",
        ),
        (
            "times.lrc",
            Some(b"[00:01.00]\n[00:02.50]\n".to_vec()),
            "That file didn\u{2019}t contain any lyrics.",
        ),
        // It was read as plain lyrics, the tags its lines.
        (
            "tags.lrc",
            Some(b"[ti:My Song]\r\n[ar:Me]\r\n[offset:+500]\r\n".to_vec()),
            "That file didn\u{2019}t contain any lyrics.",
        ),
        (
            "picture.txt",
            Some(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x01\0\0\0\x01\0\x08\x06".to_vec()),
            "Couldn\u{2019}t read that file as lyrics.",
        ),
        // TextEdit's own format under a text file's name: its codes were the
        // lyrics.
        (
            "rich.txt",
            Some(br"{\rtf1\ansi\ansicpg1252\cocoartf2822 \f0\fs24 First line\".to_vec()),
            "That file is rich text. Save it as plain text, then import it again.",
        ),
        (
            "book.txt",
            Some(vec![b'a'; 3 << 20]),
            "That file is too large to be lyrics.",
        ),
        // Lines past any song's, each laid out in the panel.
        (
            "list.txt",
            Some(b"word\n".repeat(5001)),
            "That file is too large to be lyrics.",
        ),
        (
            "gone.txt",
            None,
            "Couldn\u{2019}t read that file as lyrics.",
        ),
    ] {
        let file = dir.path().join(name);
        if let Some(bytes) = holds {
            std::fs::write(&file, bytes).expect("a file");
        }
        let mut h = Harness::open(Setup {
            practice: p.clone(),
            ..Setup::default()
        });
        h.send(Message::Lyrics(
            lyrics_panel::Message::ImportLyricsFromFile(file, lyrics_panel::LyricsFileVia::Dropped),
        ));
        h.settle();
        assert!(h.dialog.is_none(), "{name}: nothing asked");
        assert_eq!(h.screen.snack(), Some(said), "{name}");
        assert_eq!(h.vm().lyrics(), p.lyrics, "{name}: kept");
    }
}

// A song picked in the lyrics import's open panel (or dropped) over lyrics
// asked "Replace the current lyrics?", and, replaced, was refused with "Drop
// a .lrc or .txt lyrics file.", though nothing was dropped. A file of
// another type is turned away before the question, in the words of how it
// came; the lyrics are kept.
#[test]
fn a_file_that_is_no_lyrics_file_is_turned_away_before_the_question() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::DROP_A_LYRICS_FILE;
    use lyrics_panel::LyricsFileVia;
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![LyricLine::new("First line", Some(1200))];
    for (via, said) in [
        (LyricsFileVia::Chosen, "Choose a .lrc or .txt lyrics file."),
        (LyricsFileVia::Dropped, DROP_A_LYRICS_FILE),
    ] {
        let mut h = Harness::open(Setup {
            practice: p.clone(),
            ..Setup::default()
        });
        h.send(Message::Lyrics(
            lyrics_panel::Message::ImportLyricsFromFile("/songs/backing.wav".into(), via),
        ));
        assert!(h.dialog.is_none(), "nothing asked");
        assert_eq!(h.screen.snack(), Some(said));
        h.settle();
        let lines: Vec<String> = h.vm().lyrics().iter().map(|l| l.text.clone()).collect();
        assert_eq!(lines, ["First line"], "kept");
    }
    assert_eq!(DROP_A_LYRICS_FILE, "Drop a .lrc or .txt lyrics file.");
}

// Saving the lyrics editor empty deleted every line and its time with no
// word: it asks first, as Clear does.
#[test]
fn saving_the_lyrics_editor_empty_asks_before_deleting_the_lyrics() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::LyricsMode;
    use iced::widget::text_editor::{Action, Edit};
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![
        LyricLine::new("First line", Some(1200)),
        LyricLine::new("Second line", Some(4800)),
    ];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let panel = Message::Lyrics;
    h.send(panel(lyrics_panel::Message::SetLyricsMode(
        lyrics_panel::LyricsMode::Edit,
    )));
    h.send(panel(lyrics_panel::Message::EditorAction(
        Action::SelectAll,
    )));
    h.send(panel(lyrics_panel::Message::EditorAction(Action::Edit(
        Edit::Backspace,
    ))));
    assert_eq!(h.screen.lyrics.editor_text().as_deref(), Some(""));
    h.send(panel(lyrics_panel::Message::ApplyEditedLyrics));
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Delete the lyrics?");
    assert!(says_no_undo(confirm));
    // Destructive: Return does not confirm it, so a stray one loses nothing.
    assert!(confirm.destructive);
    h.answer(DialogResult::Confirmed(false));
    h.settle();
    assert_eq!(h.repo.stored().lyrics.len(), 2, "cancelled");
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Edit, "still editing");

    h.send(panel(lyrics_panel::Message::ApplyEditedLyrics));
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(h.vm().lyrics().iter().all(|l| l.is_blank()));
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Read, "saved, it closes");
}

// A dialog the lyrics editor's own controls asked (Save's "Delete the
// lyrics?", an import's "Replace the current lyrics?"), cancelled, gives
// the editor the keyboard back: the press on Save had taken it, so typing
// went nowhere and the page's keys took what was meant for the editor
// (Backspace asked to delete the selected clip). A dialog the user clicked
// away to (a clip's Delete) leaves the keyboard where it was.
#[test]
fn a_cancelled_dialog_from_the_lyrics_editor_gives_it_the_keyboard_back() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::LyricsMode;
    use iced::widget::text_editor::{Action, Edit};
    use vocara_model::models::lyric_line::LyricLine;
    let dir = tempfile::tempdir().expect("a temp dir");
    let file = dir.path().join("song.txt");
    std::fs::write(&file, "imported one\nimported two").expect("lyrics");
    let mut t = take("t1", "Take 1");
    t.clips = vec![
        AudioClip {
            id: "c1".into(),
            audio_file_path: "/pool/c1.wav".into(),
            duration_ms: 400,
            start_ms: 0,
            waveform_peaks: Vec::new(),
        },
        AudioClip {
            id: "c2".into(),
            audio_file_path: "/pool/c2.wav".into(),
            duration_ms: 400,
            start_ms: 500,
            waveform_peaks: Vec::new(),
        },
    ];
    let mut p = practice(vec![t]);
    p.lyrics = vec![
        LyricLine::new("First line", Some(1200)),
        LyricLine::new("Second line", Some(4800)),
    ];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let panel = Message::Lyrics;
    h.send(panel(lyrics_panel::Message::SetLyricsMode(
        lyrics_panel::LyricsMode::Edit,
    )));
    let editor = h.screen.lyrics.editor_id();
    h.send(panel(lyrics_panel::Message::EditorAction(
        Action::SelectAll,
    )));
    h.send(panel(lyrics_panel::Message::EditorAction(Action::Edit(
        Edit::Backspace,
    ))));
    h.send(panel(lyrics_panel::Message::ApplyEditedLyrics));
    assert!(h.dialog.is_some(), "Delete the lyrics?");
    assert_eq!(
        h.answer_focusing(DialogResult::Confirmed(false)),
        Some(editor.clone())
    );
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Edit, "still editing");

    h.send(panel(lyrics_panel::Message::ImportLyricsFromFile(
        file.clone(),
        lyrics_panel::LyricsFileVia::Dropped,
    )));
    h.settle();
    assert!(h.dialog.is_some(), "Replace the current lyrics?");
    assert_eq!(
        h.answer_focusing(DialogResult::Confirmed(false)),
        Some(editor)
    );

    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ClipContextMenu("c2".into()),
    });
    h.click(DELETE_CLIP);
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Delete this clip?");
    assert_eq!(h.answer_focusing(DialogResult::Confirmed(false)), None);
}

// Leaving lyrics Focus (Escape, Exit focus) with the editor open left the
// editor without the keyboard, which the press on Focus had taken out of
// it: what was typed next went nowhere. It takes the keyboard back.
#[test]
fn leaving_lyrics_focus_gives_the_open_editor_the_keyboard_back() {
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![LyricLine::new("First line", None)];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let panel = Message::Lyrics;
    h.send(panel(lyrics_panel::Message::SetLyricsMode(
        lyrics_panel::LyricsMode::Edit,
    )));
    let editor = h.screen.lyrics.editor_id();
    h.send(panel(lyrics_panel::Message::SetLyricsFocus(true)));
    let mut step = h
        .screen
        .handle(panel(lyrics_panel::Message::SetLyricsFocus(false)));
    let task = std::mem::replace(&mut step.update.task, Task::none());
    h.absorb(step);
    assert!(!h.vm().lyrics_focus());
    assert_eq!(
        crate::ui::home::testing::focused_after(h.screen.view(), h.size, task),
        Some(editor)
    );
}

// The lyrics editor's Cancel threw typed edits away without a word: over
// text that differs from the lyrics it asks first, as the technique
// editor's Cancel does, and "Keep editing" keeps the draft and gives the
// editor the keyboard back. The toolbar's toggles leave the editor too.
#[test]
fn leaving_the_lyrics_editor_over_unsaved_text_asks_first() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::LyricsMode;
    use crate::ui::technique_library::widgets::technique_detail_screen::DISCARD_TITLE;
    use iced::widget::text_editor::{Action, Edit};
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.lyrics = vec![LyricLine::new("First line", Some(1200))];
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let panel = Message::Lyrics;
    let mode = |m| panel(lyrics_panel::Message::SetLyricsMode(m));
    // Nothing typed: Cancel closes at once.
    h.send(mode(lyrics_panel::LyricsMode::Edit));
    h.send(mode(lyrics_panel::LyricsMode::Read));
    assert!(h.dialog.is_none(), "nothing to lose: no prompt");
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Read);

    h.send(mode(lyrics_panel::LyricsMode::Edit));
    let editor = h.screen.lyrics.editor_id();
    h.send(panel(lyrics_panel::Message::EditorAction(Action::Move(
        iced::widget::text_editor::Motion::DocumentEnd,
    ))));
    h.send(panel(lyrics_panel::Message::EditorAction(Action::Edit(
        Edit::Insert('!'),
    ))));
    h.send(mode(lyrics_panel::LyricsMode::Read));
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, DISCARD_TITLE);
    assert_eq!(confirm.confirm_label, "Discard");
    assert_eq!(confirm.cancel_label, "Keep editing");
    // Destructive: Return does not confirm it, so a stray one loses nothing.
    assert!(confirm.destructive);
    assert_eq!(
        h.answer_focusing(DialogResult::Confirmed(false)),
        Some(editor)
    );
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Edit, "kept editing");
    assert_eq!(h.vm().lyrics_draft(), Some("First line!"));

    // The toolbar's Sync: asked the same; Discard goes there.
    h.send(mode(lyrics_panel::LyricsMode::Sync));
    h.answer(DialogResult::Confirmed(true));
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Sync);
    assert_eq!(h.vm().lyrics_draft(), None);
    assert_eq!(h.vm().lyrics()[0].text, "First line", "nothing saved");

    // Typed back to the lyrics as they are: nothing to lose.
    h.send(mode(lyrics_panel::LyricsMode::Edit));
    h.send(panel(lyrics_panel::Message::EditorAction(Action::Move(
        iced::widget::text_editor::Motion::DocumentEnd,
    ))));
    h.send(panel(lyrics_panel::Message::EditorAction(Action::Edit(
        Edit::Insert('!'),
    ))));
    h.send(panel(lyrics_panel::Message::EditorAction(Action::Edit(
        Edit::Backspace,
    ))));
    h.send(mode(lyrics_panel::LyricsMode::Read));
    assert!(h.dialog.is_none());
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Read);
}

// "Paste lyrics" opened an empty editor: the words still had to be pasted
// by hand. It opens on the clipboard's text.
#[test]
fn paste_lyrics_opens_the_editor_on_the_clipboards_text() {
    use crate::ui::song_practice_detail::view_model::song_practice_detail_view_model::LyricsMode;
    let pasted = |text: Option<&str>| {
        Message::Lyrics(lyrics_panel::Message::PastedLyrics(text.map(String::from)))
    };
    let mut h = Harness::open(Setup::default());
    h.send(Message::Lyrics(lyrics_panel::Message::PasteLyrics));
    assert_eq!(
        h.vm().lyrics_mode(),
        LyricsMode::Read,
        "the clipboard first"
    );
    h.send(pasted(Some("第一行 first\nsecond")));
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Edit);
    assert_eq!(
        h.screen.lyrics.editor_text().as_deref(),
        Some("第一行 first\nsecond")
    );
    // A clipboard answering late leaves an editor opened meanwhile alone.
    h.send(pasted(Some("other words")));
    assert_eq!(
        h.screen.lyrics.editor_text().as_deref(),
        Some("第一行 first\nsecond")
    );
    // Nothing on the clipboard: the editor opens empty.
    let mut h = Harness::open(Setup::default());
    h.send(pasted(None));
    assert_eq!(h.vm().lyrics_mode(), LyricsMode::Edit);
    assert_eq!(h.screen.lyrics.editor_text().as_deref(), Some(""));
}

// Reported as lost within half a second of a click on M, S or another row,
// on a busy machine: the menu only showed late there. What keeps a run of
// clicks from a button that destroys (`last_press`) keeps nothing from it.
#[test]
fn a_right_click_on_a_takes_name_opens_its_menu_however_soon_after_a_click() {
    use crate::ui::core::widgets::animated::testing::{Frames, MS};
    use crate::ui::core::widgets::held_modifiers::track;
    use crate::ui::core::widgets::last_press;
    use crate::ui::core::widgets::pan_zoom::testing::handled_at;
    use iced::mouse::{Button, Event as Mouse};
    let click = |button| {
        [
            IcedEvent::Mouse(Mouse::ButtonPressed(button)),
            IcedEvent::Mouse(Mouse::ButtonReleased(button)),
        ]
    };
    let mut h = Harness::open(Setup {
        practice: practice(vec![take("t1", "Take 1"), take("t2", "Take 2")]),
        ..Setup::default()
    });
    let name = header_label(&h, "Take 2").center();
    for first in ["M", "S", "Take 1", "Take 2"] {
        let pressed = match first {
            "M" | "S" => h.find(first).expect(first).bounds().center(),
            row => header_label(&h, row).center(),
        };
        for gap in [0, 16, 60, 200, 450] {
            last_press::forget();
            let mut window = Frames::new(h.size);
            let t0 = Instant::now();
            window.point_at(pressed);
            let _ = window.frame(track(h.screen.view()), &[], t0 - 16 * MS);
            let left = click(Button::Left);
            let (_, sent) = handled_at(t0, || {
                window.frame_messages(track(h.screen.view()), &left, t0)
            });
            assert!(!sent.is_empty(), "{first} was not clicked");
            for message in sent {
                h.send(message);
            }
            let at = t0 + gap * MS;
            window.point_at(name);
            let right = click(Button::Right);
            let (_, sent) = handled_at(at, || {
                window.frame_messages(track(h.screen.view()), &right, at)
            });
            let menu = |m: &Message| {
                matches!(m, Message::Row { track_id, message: track_row::Message::ContextMenu }
                    if track_id == "t2")
            };
            assert!(sent.iter().any(menu), "{gap} ms after {first}: {sent:?}");
        }
    }
}

// playhead_repaint_test: 'deleting the backing's clip asks to delete the
// backing' — a backing lane is its one clip, which covers most of it. Its
// menu had a clip's two rows, so a right-click nearly anywhere on the lane
// offered neither its colour nor its name; it is the lane's own.
#[test]
fn a_right_click_on_the_backings_clip_opens_the_lanes_menu() {
    use crate::ui::song_practice_detail::widgets::track_context_menu::DELETE_BACKING;
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.accompaniment = Some(Arc::new(backing()));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let clip = h.track("acc").clips[0].id.clone();
    let mut ui = LiveUi::new(h.size);
    let on_clip = ui
        .find(h.screen.view(), track_row::clip_widget_id(&clip))
        .expect("the backing's clip")
        .bounds();
    ui.point_at(on_clip.center());
    let messages = ui.run(h.screen.view(), live_ui::right_click());
    h.feed(messages);
    assert_eq!(h.screen.open_menu(), Some(&OpenMenu::Track("acc".into())));
    assert_eq!(h.vm().selected_clip_id(), Some(clip.as_str()), "selected");
    assert!(!h.shows(DELETE_CLIP));
    h.click(DELETE_BACKING);
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Delete \u{201c}Backing\u{201d}?");
    h.answer(DialogResult::Confirmed(true));
    h.settle();
    assert!(h.practice().accompaniment.is_none());
}

// playhead_repaint_test: "a lane's menu offers the take as it is now, after
// a rename" — the Rename dialog offered the old name, and accepting it put
// the old name back.
#[test]
fn a_lanes_menu_offers_the_take_as_it_is_now_after_a_rename() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ContextMenu,
    });
    h.click(RENAME);
    h.answer(DialogResult::Text(Some("Lead".into())));
    h.settle();
    assert_eq!(h.track("t1").display_name, "Lead");
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ContextMenu,
    });
    h.click(RENAME);
    let Dialog::Prompt(prompt) = h.dialog() else {
        panic!("a prompt");
    };
    assert_eq!(prompt.initial.as_deref(), Some("Lead"));
}

// A paragraph separator pasted into a name (the fields' paste drops control
// characters, not U+2029) was saved with it, and the name showed in two
// lines, or crashed a strip's middle cut: a name is saved on one line.
#[test]
fn a_take_and_a_practice_are_named_on_one_line() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ContextMenu,
    });
    h.click(RENAME);
    h.answer(DialogResult::Text(Some("Lead\u{2029}vox\r\n".into())));
    h.settle();
    assert_eq!(h.track("t1").display_name, "Lead vox");
    h.send(Message::Transport(
        detail_transport_bar::Message::RenamePractice,
    ));
    h.answer(DialogResult::Text(Some("Hai Kuo\u{2028}Tian Kong".into())));
    h.settle();
    assert_eq!(h.repo.stored().title, "Hai Kuo Tian Kong");
}

// detail_arrange_journey: 'the interpretation switcher opens its menu'.
#[test]
fn the_interpretation_switcher_opens_its_menu_and_creates_one() {
    let mut h = Harness::open(Setup::default());
    h.click("Interpretation 1");
    assert_eq!(h.screen.open_menu(), Some(&OpenMenu::Interpretations));
    // Each names what it acts on ("Rename…" alone did not), and the only
    // interpretation cannot be deleted.
    let rows = |h: &Harness| {
        ["New", "Rename", "Delete"].map(|row| h.shows(&format!("{row} interpretation\u{2026}")))
    };
    assert_eq!(rows(&h), [true, true, false]);
    assert_eq!(h.count("Interpretation 1"), 2, "the chip, and its menu row");
    h.click(NEW_INTERPRETATION);
    assert!(h.screen.open_menu().is_none(), "the menu closes first");
    let Dialog::Prompt(prompt) = h.dialog() else {
        panic!("a prompt");
    };
    assert_eq!(prompt.title, "New interpretation");
    assert_eq!(prompt.initial.as_deref(), Some("Interpretation 2"));
    h.answer(DialogResult::Text(Some("Tender".into())));
    h.settle();
    let names: Vec<String> = h
        .practice()
        .versions
        .iter()
        .map(|v| v.name.clone())
        .collect();
    assert_eq!(names, ["Interpretation 1", "Tender"]);
    assert!(h.shows("Tender"), "the chip shows the new interpretation");
    h.click("Tender");
    assert_eq!(rows(&h), [true, true, true]);
}

// A create and a rename refuse another interpretation's name, but another
// device can still bring two alike: the menu then read two rows the same.
// Each of the two says under its name how many takes it has and when it
// was made, as the system writes a time; a name of its own says nothing
// more.
#[test]
fn two_interpretations_of_one_name_are_told_apart_in_their_menu() {
    let made = DateTime::local(2026, 6, 18, 21, 5, 0, 0, 0).expect("a date");
    let mut p = practice(vec![take("t1", "Take 1"), take("t2", "Take 2")]);
    p.versions = vec![
        Arc::new(TakeVersion::new("v1", "Belted", at())),
        Arc::new(TakeVersion::new("v2", "belted ", made)),
        Arc::new(TakeVersion::new("v3", "Soft", at())),
    ];
    let now = DateTime::local_ymd(2026, 6, 20);
    let subtitles = |hours24| {
        view::interpretation_subtitles(&p, &now, hours24)
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        subtitles(false),
        [
            "2 takes \u{b7} Today, 12:00 AM",
            "No takes \u{b7} Jun 18, 9:05 PM",
            ""
        ]
    );
    assert_eq!(
        subtitles(true),
        [
            "2 takes \u{b7} Today, 0:00",
            "No takes \u{b7} Jun 18, 21:05",
            ""
        ]
    );

    // The menu shows them, the time as the system says it writes it.
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.click("Belted");
    assert_eq!(h.screen.open_menu(), Some(&OpenMenu::Interpretations));
    let date = |of: DateTime| {
        crate::ui::home::widgets::practice_project_card::relative_date(&of, &DateTime::now())
    };
    let twelve = ["12:00 AM", "9:05 PM"];
    let mut menu_reads = |uses_24_hours: fn() -> Option<bool>, [first, second]: [&str; 2]| {
        h.screen.uses_24_hours = uses_24_hours;
        for subtitle in [
            format!("2 takes \u{b7} {}, {first}", date(at())),
            format!("No takes \u{b7} {}, {second}", date(made)),
        ] {
            assert!(h.shows(&subtitle), "{subtitle} under its row");
        }
    };
    menu_reads(|| Some(true), ["0:00", "21:05"]);
    menu_reads(|| Some(false), twelve);
    // A system that does not say.
    menu_reads(|| None, twelve);
}

// Two empty interpretations of one name made within a minute read the same
// under their names too, and a take whose interpretation is gone, which
// shows under the one on screen, was counted under none.
#[test]
fn interpretations_alike_in_every_way_are_told_apart_by_their_place() {
    let made = |s| DateTime::local(2026, 6, 18, 21, 5, s, 0, 0).expect("a date");
    let mut p = practice(Vec::new());
    p.versions = vec![
        Arc::new(TakeVersion::new("v1", "Belted", made(3))),
        Arc::new(TakeVersion::new("v2", "Soft", made(3))),
        Arc::new(TakeVersion::new("v3", "Belted", made(40))),
    ];
    p.active_version_id = Some("v3".into());
    let now = DateTime::local_ymd(2026, 6, 20);
    let subtitles = |p: &SongPractice| {
        view::interpretation_subtitles(p, &now, false)
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        subtitles(&p),
        [
            "No takes \u{b7} Jun 18, 9:05 PM \u{b7} 1\u{a0}of\u{a0}2",
            "",
            "No takes \u{b7} Jun 18, 9:05 PM \u{b7} 2\u{a0}of\u{a0}2"
        ]
    );
    let mut orphan = take("t1", "Take 1");
    orphan.version_id = Some("gone".into());
    p.vocal_tracks = vec![Arc::new(orphan)];
    assert_eq!(
        subtitles(&p),
        [
            "No takes \u{b7} Jun 18, 9:05 PM",
            "",
            "1 take \u{b7} Jun 18, 9:05 PM"
        ]
    );
}

// With twenty interpretations at the smallest window the menu opened at
// its top: the current one (the twentieth) was checked out of sight, and
// New, Rename and Delete lay below the fold with no sign the menu scrolled.
#[test]
fn a_long_interpretation_menu_opens_on_the_current_one_with_its_actions_in_sight() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.versions = (1..=20)
        .map(|n| {
            Arc::new(TakeVersion::new(
                format!("v{n}"),
                format!("Interpretation {n}"),
                at(),
            ))
        })
        .collect();
    p.active_version_id = Some("v20".into());
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.size = Size::new(1100.0, 720.0);
    h.click("Interpretation 20");
    assert_eq!(h.screen.open_menu(), Some(&OpenMenu::Interpretations));
    let shown = |h: &Harness, label: &str, n: usize| {
        let target = h.ui().find(nth(label, n)).ok()?;
        target.visible_bounds().map(|v| (v, target.bounds()))
    };
    // The chip reads it too: the menu's row is the second.
    let (row, whole) = shown(&h, "Interpretation 20", 1).expect("the current row in view");
    assert_eq!(row.height, whole.height, "whole, not cut at an edge");
    assert!(
        shown(&h, "Interpretation 1", 0).is_none(),
        "the list opened scrolled to it"
    );
    for action in [
        NEW_INTERPRETATION,
        RENAME_INTERPRETATION,
        DELETE_INTERPRETATION,
    ] {
        let (seen, whole) = shown(&h, action, 0).unwrap_or_else(|| panic!("{action} in sight"));
        assert_eq!(seen.height, whole.height, "{action} whole");
        assert!(seen.y > row.y, "{action} under the list");
    }
    // The list's edge cuts a row half through: it reads as one that scrolls.
    let (top, whole) = (1..20)
        .find_map(|n| shown(&h, &format!("Interpretation {n}"), 0))
        .expect("rows above the current one");
    assert!(
        top.height < whole.height,
        "the topmost row shown is cut: {top:?} of {whole:?}"
    );
}

// The interpretation's delete was the one delete dialog that did not say
// it cannot be undone.
#[test]
fn deleting_an_interpretation_says_it_cannot_be_undone() {
    let mut h = Harness::open(Setup::default());
    h.click("Interpretation 1");
    h.send(Message::InterpretationMenu(InterpretationAction::Delete));
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(confirm.title, "Delete \u{201c}Interpretation 1\u{201d}?");
    assert_eq!(
        confirm.body.as_deref(),
        Some("This removes the interpretation and its 1 take. This cannot be undone.")
    );
    assert!(confirm.destructive);
}

// The question read "the interpretation and all of its takes": not how
// many, nor that their notes and technique markers go with them. It counts
// them, as a take's delete does: the interpretation's own takes only.
#[test]
fn deleting_an_interpretation_counts_its_takes_notes_and_markers() {
    use vocara_model::models::technique_marker::TechniqueMarker;
    let note = |id: &str| PracticeNote {
        id: id.into(),
        position_ms: 100,
        end_ms: None,
        content: id.into(),
        created_at: at(),
        updated_at: at(),
    };
    let mut t1 = take("t1", "Take 1");
    t1.notes = vec![note("a"), note("b")];
    let mut t2 = take("t2", "Take 2");
    t2.notes = vec![note("c")];
    t2.technique_markers = vec![TechniqueMarker {
        id: "m1".into(),
        position_ms: 200,
        end_ms: None,
        technique_id: "T1".into(),
        technique_name: "Belt".into(),
        created_at: at(),
        updated_at: at(),
    }];
    // Another interpretation's take, and its note: they stay.
    let mut other = take("t3", "Take 3");
    other.version_id = Some("v2".into());
    other.notes = vec![note("d")];
    let mut p = practice(vec![t1, t2, other]);
    p.versions
        .push(Arc::new(TakeVersion::new("v2", "Interpretation 2", at())));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.click("Interpretation 1");
    h.send(Message::InterpretationMenu(InterpretationAction::Delete));
    let Dialog::Confirm(confirm) = h.dialog() else {
        panic!("a confirmation");
    };
    assert_eq!(
        confirm.body.as_deref(),
        Some(
            "This removes the interpretation, its 2 takes, 3 notes and 1 technique marker. \
             This cannot be undone."
        )
    );
}

// detail_arrange_journey: 'the "New take" button adds an empty vocal lane'.
#[test]
fn the_new_take_button_adds_an_empty_vocal_lane() {
    let mut h = Harness::open(Setup::default());
    h.click("New take");
    h.settle();
    assert_eq!(h.practice().vocal_tracks.len(), 2);
    assert!(h.shows("Take 2"));
}

// ----------------------------------------------------- the catch-up guard

// playhead_repaint_test: 'a reopen behind a landing save shows the workspace
// but takes no input' — and a file dropped on it is said, not taken.
#[test]
fn a_reopen_behind_a_landing_save_shows_the_workspace_but_takes_no_input() {
    let finalizer = Arc::new(RecordingFinalizer::for_testing());
    let repo = MemRepo::with(practice(vec![take("t1", "Take 1")]));
    let mut first = Harness::open(Setup {
        repo: Some(Arc::clone(&repo)),
        finalizer: Some(Arc::clone(&finalizer)),
        ..Setup::default()
    });
    // A save that is still landing when the page goes.
    let gate = Gate::new();
    repo.s().save_gate = Some(Arc::clone(&gate));
    first.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ToggleMute,
    });
    first.screen.dispose(&first.services);
    assert!(first.screen.lingers(), "the save outlives the page");

    let mut second = Harness::open(Setup {
        repo: Some(Arc::clone(&repo)),
        finalizer: Some(Arc::clone(&finalizer)),
        settle: false,
        ..Setup::default()
    });
    second.pump_until(|h| h.vm().practice().is_some());
    assert!(second.vm().catching_up());
    assert!(second.shows(FINISHING_SAVE));
    assert!(second.shows("Take 1"), "the workspace shows beneath");
    let lane = lane_at(&second, "Take 1");
    second.drop_at(lane, &["/src/a.wav"]);
    assert_eq!(second.screen.snack(), Some(WAIT_FOR_SAVE));
    assert_eq!(second.files.imports.load(Ordering::SeqCst), 0);

    gate.open();
    first.settle();
    assert!(!first.screen.lingers(), "the save landed");
    second.pump_until(|h| !h.vm().catching_up());
    second.settle();
    assert!(!second.shows(FINISHING_SAVE));
    assert!(second.track("t1").muted, "the reopen shows the landed save");
}

// --------------------------------------------------------------- leaving

// A page left with a save in flight lingers until it lands (Dart's futures
// outlived the route).
#[test]
fn a_page_left_mid_save_lingers_until_the_save_lands() {
    let mut h = Harness::open(Setup::default());
    let gate = Gate::new();
    h.repo.s().save_gate = Some(Arc::clone(&gate));
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::ToggleSolo,
    });
    h.screen.dispose(&h.services);
    assert!(h.screen.lingers());
    gate.open();
    h.settle();
    assert!(!h.screen.lingers());
    assert!(h.repo.stored().vocal_tracks[0].soloed);
}

// A fader dragged when the page goes owes its commit (Dart's fader committed
// from its `dispose`): the live level is saved.
#[test]
fn a_fader_held_when_the_page_goes_commits_its_level() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::Volume(0.25),
    });
    assert_eq!(h.repo.s().saves, 0, "a live edit saves nothing");
    h.screen.dispose(&h.services);
    let teardown = std::mem::take(&mut h.screen.teardown);
    for effect in teardown {
        h.run(effect);
    }
    h.settle();
    assert_eq!(h.repo.stored().vocal_tracks[0].volume, 0.25);
    assert!(!h.screen.lingers());
}

// A fader dragged on a lane that leaves the screen (its interpretation
// switched away) commits too.
#[test]
fn a_fader_held_on_a_lane_that_goes_commits_its_level() {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.versions
        .push(Arc::new(TakeVersion::new("v2", "Interpretation 2", at())));
    let mut h = Harness::open(Setup {
        practice: p,
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::Volume(0.4),
    });
    h.send(Message::OpenInterpretations);
    h.send(Message::InterpretationMenu(
        InterpretationAction::SetActive("v2".into()),
    ));
    h.settle();
    let t1 = h
        .repo
        .stored()
        .vocal_tracks
        .iter()
        .find(|t| t.id == "t1")
        .cloned()
        .expect("t1");
    assert_eq!(t1.volume, 0.4);
    assert!(h.screen.owed.is_empty());
}

/// The take-flow screen: a backing and `take1`, the mic armed by REC.
fn take_flow(ready: Option<&Arc<Gate>>, analyze: TakeAnalyzer) -> (Harness, Arc<FakeMic>) {
    let (setup, mic) = take_flow_setup(ready, analyze);
    let h = Harness::open(setup);
    mic.wire_quit(h.vm().recording().quit_hook());
    (h, mic)
}

fn take_flow_setup(ready: Option<&Arc<Gate>>, analyze: TakeAnalyzer) -> (Setup, Arc<FakeMic>) {
    let finalizer = Arc::new(RecordingFinalizer::for_testing());
    let mic = FakeMic::new(&finalizer, ready);
    let mut p = practice(vec![take("take1", "Take 1")]);
    p.accompaniment = Some(Arc::new(backing()));
    let setup = Setup {
        practice: p,
        mic: Some(Arc::clone(&mic) as Arc<dyn MicRecorder>),
        finalizer: Some(finalizer),
        analyze,
        graph: true,
        ..Setup::default()
    };
    (setup, mic)
}

/// The take-flow page over the app's `services`, for the app to host
/// (`through_the_app`), and its first task; its recorder drops
/// `dropped_frames` frames over the take.
pub(super) fn take_flow_page(
    services: &Services,
    dropped_frames: u64,
) -> (SongPracticeDetailScreen, Task<Message>) {
    let (setup, mic) = take_flow_setup(None, ok_analyze());
    guard(&mic.s).dropped_frames = dropped_frames;
    let fakes = Fakes::new(setup, services);
    let page =
        SongPracticeDetailScreen::with_options("p1".into(), services, fakes.deps, fakes.options);
    mic.wire_quit(page.0.vm.recording().quit_hook());
    page
}

/// A page holding "Take 1" over the app's `services`, for the app to host
/// (`through_the_app`), its first task, and the store its edits go to;
/// `finalizer` is what a quit waits on for them.
pub(super) fn hosted_page(
    services: &Services,
    finalizer: &Arc<RecordingFinalizer>,
) -> (SongPracticeDetailScreen, Task<Message>, Arc<MemRepo>) {
    let setup = Setup {
        finalizer: Some(Arc::clone(finalizer)),
        ..Setup::default()
    };
    let fakes = Fakes::new(setup, services);
    let (page, opening) =
        SongPracticeDetailScreen::with_options("p1".into(), services, fakes.deps, fakes.options);
    (page, opening, fakes.repo)
}

fn take_ids(p: &SongPractice) -> Vec<String> {
    p.vocal_tracks.iter().map(|t| t.id.clone()).collect()
}

// song_practice_take_flow_test: 'Back while REC is still arming cancels the
// take before the page leaves'. In REC's arm window the page popped at once:
// the mic's handshake could still land during the exit and arm a take (and
// play the backing) on a page that was leaving — beside the empty "Take N"
// REC had saved to record into.
#[test]
fn back_while_rec_is_still_arming_cancels_the_take_before_the_page_leaves() {
    let ready = Gate::new();
    let (mut h, _mic) = take_flow(Some(&ready), ok_analyze());
    h.send(Message::Transport(
        detail_transport_bar::Message::StartRecording,
    ));
    h.pump_until(|h| h.repo.stored().vocal_tracks.len() == 2);
    assert!(h.vm().recording().is_starting_take(), "REC made a take");

    h.click("Back");
    assert_eq!(h.leaves(), 0, "not before the start is cancelled");
    ready.open(); // the handshake lands
    h.settle();
    assert!(!h.vm().is_recording(), "a take armed on a leaving page");
    assert_eq!(h.leaves(), 1);
    assert_eq!(take_ids(&h.repo.stored()), ["take1"]);
}

// song_practice_take_flow_test: 'two back-arrow taps in REC's arm window
// leave the page once' — each queued a pop of its own, and the page left
// one page too far.
#[test]
fn two_back_taps_in_recs_arm_window_leave_the_page_once() {
    let ready = Gate::new();
    let (mut h, _mic) = take_flow(Some(&ready), ok_analyze());
    h.send(Message::Transport(
        detail_transport_bar::Message::StartRecording,
    ));
    h.pump_until(|h| h.repo.stored().vocal_tracks.len() == 2);
    h.click("Back");
    // The page is still there (nothing visibly happened): tap Back again.
    h.click("Back");
    ready.open();
    h.settle();
    assert_eq!(h.leaves(), 1);
}

// song_practice_take_flow_test: 'a second Back while the take lands leaves
// the page once (systemBack: false)'.
#[test]
fn a_second_back_while_the_take_lands_leaves_the_page_once() {
    let analyze = GatedAnalyze::new();
    analyze.gated.store(false, Ordering::SeqCst);
    let (mut h, _mic) = take_flow(None, analyze.analyzer());
    h.send(Message::Transport(
        detail_transport_bar::Message::StartRecording,
    ));
    h.pump_until(|h| h.vm().is_recording());
    // The finalize's waveform analysis takes a while (a long take).
    analyze.gated.store(true, Ordering::SeqCst);
    h.click("Back");
    h.pump_until(|_| analyze.parked() == 1);
    assert_eq!(h.leaves(), 0, "the take is still landing");
    h.click("Back");
    analyze.release_last();
    h.settle();
    assert_eq!(h.leaves(), 1);
    assert_eq!(h.repo.stored().vocal_tracks.len(), 2, "the take landed");
}

// Stop ends the recording at once, and the take has its clip only when it was
// placed, read and saved: seconds, for a long one. For that time the lane of
// the take just sung read "No audio in this take yet.".
#[test]
fn a_take_just_sung_is_not_said_to_have_no_audio_while_it_lands() {
    use crate::ui::song_practice_detail::widgets::analysis_lanes::NO_AUDIO_HINT;
    let analyze = GatedAnalyze::new();
    analyze.gated.store(false, Ordering::SeqCst);
    let (mut h, _mic) = take_flow(None, analyze.analyzer());
    h.send(Message::Transport(
        detail_transport_bar::Message::StartRecording,
    ));
    h.pump_until(|h| h.vm().is_recording());
    // The dock's words for it, if it is open: not what this is about.
    let sung = h.count(NO_AUDIO_HINT);
    analyze.gated.store(true, Ordering::SeqCst);
    h.send(Message::Transport(
        detail_transport_bar::Message::StopRecording,
    ));
    h.pump_until(|_| analyze.parked() == 1);
    assert!(h.vm().take_in_flight() && !h.vm().is_recording());
    let landing = h.count(NO_AUDIO_HINT);
    let into = h.vm().selected_track().expect("the take");
    let of = h.vm().practice().and_then(|p| p.active_version());
    let line = left_panel::take_subtitle(&into, of.map(|v| v.name.as_str()), false, true);
    assert!(!into.has_clip() && h.shows(&line), "{line}");
    analyze.release_last();
    h.settle();
    assert_eq!(h.repo.stored().vocal_tracks.len(), 2, "the take landed");
    assert_eq!(landing, sung, "said of the take just sung");
}

// What waits for the page to be quiet: `FinishedAnalyses::set_sounding`.
#[test]
fn the_page_sounds_as_a_take_starts_and_until_it_has_landed_and_as_it_plays() {
    let ready = Gate::new();
    let (mut h, _mic) = take_flow(Some(&ready), ok_analyze());
    let press = |h: &mut Harness, button| h.send(Message::Transport(button));
    assert!(!h.screen.sounds());
    press(&mut h, detail_transport_bar::Message::StartRecording);
    h.pump_until(|h| h.vm().recording().is_starting_take());
    assert!(h.screen.sounds(), "the microphone opens");
    ready.open();
    h.pump_until(|h| h.vm().is_recording());
    assert!(h.screen.sounds());
    press(&mut h, detail_transport_bar::Message::StopRecording);
    h.settle();
    assert!(!h.screen.sounds());
    press(&mut h, detail_transport_bar::Message::TogglePlay);
    assert!(h.screen.sounds());
    press(&mut h, detail_transport_bar::Message::TogglePlay);
    assert!(!h.screen.sounds());
    // The singer hears themselves, with nothing else on.
    press(&mut h, detail_transport_bar::Message::ToggleInputMonitor);
    h.pump_until(|h| h.vm().recording().input_monitor_enabled());
    assert!(h.screen.sounds());
    press(&mut h, detail_transport_bar::Message::ToggleInputMonitor);
    assert!(!h.screen.sounds());
}

/// [t], its first clip without its audio file.
fn without_audio(mut t: AudioTrack) -> Arc<AudioTrack> {
    t.clips[0].audio_file_path = format!("asset://{}", t.id);
    Arc::new(t)
}

/// Has REC start a take, up to what it is sung to playing.
fn sing(h: &mut Harness) {
    h.send(Message::Transport(
        detail_transport_bar::Message::StartRecording,
    ));
    h.pump_until(|h| h.vm().recording().plays_along());
    h.settle();
}

/// The snack bar up has had its time.
fn next_snack(h: &mut Harness) {
    let seq = h.screen.snack_seq().expect("a snack bar");
    h.send(Message::SnackExpired(seq));
}

// REC said nothing of a backing whose audio file was missing: the singer
// stood there singing to silence.
#[test]
fn a_take_says_once_that_the_backing_it_is_sung_to_has_no_audio_file() {
    let (mut setup, mic) = take_flow_setup(None, ok_analyze());
    setup.practice.accompaniment = Some(without_audio(backing()));
    let mut h = Harness::open(setup);
    mic.wire_quit(h.vm().recording().quit_hook());
    sing(&mut h);
    // What the microphone's opening has to be told of comes first, and in
    // the place of what is up, but not of what waits.
    for (event, notice) in [
        (
            GraphAudioPlaybackService::EVENT_AEC_BYPASSED,
            AEC_BYPASSED_NOTICE,
        ),
        (
            GraphAudioPlaybackService::EVENT_INPUT_FELL_BACK,
            INPUT_FELL_BACK_NOTICE,
        ),
    ] {
        guard(&h.graph.s).events = event;
        h.send(Message::DeviceWatchTick);
        assert_eq!(h.screen.snack(), Some(notice));
    }
    next_snack(&mut h);
    let said = "The audio file of the backing track is missing.";
    assert_eq!(h.screen.snack(), Some(said));
    assert!(h.vm().is_recording(), "the take goes on");

    // Once: not at the next tick, nor by the next take, nor by Play.
    next_snack(&mut h);
    h.send(Message::DeviceWatchTick);
    assert_eq!(h.screen.snack(), None);
    let stop = detail_transport_bar::Message::StopRecording;
    h.send(Message::Transport(stop));
    h.settle();
    assert_eq!(h.screen.snack(), None);
    sing(&mut h);
    h.send(Message::DeviceWatchTick);
    assert_eq!(h.screen.snack(), None);
}

/// A page whose backing has a file, which `change` does something to just
/// before REC starts a take over it.
fn sung_to_a_file(change: impl FnOnce(&std::path::Path)) -> (Harness, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("a folder");
    let file = dir.path().join("backing.wav");
    std::fs::write(&file, "audio").expect("the backing's file");
    let mut backing = backing();
    backing.clips[0].audio_file_path = file.to_string_lossy().into_owned();
    let analyze = Arc::new(|_: &str| {
        Ok(WaveformResult {
            peaks: vec![0.5; 4],
            duration_ms: 1000,
        })
    });
    let (mut setup, mic) = take_flow_setup(None, analyze);
    setup.practice.accompaniment = Some(Arc::new(backing));
    let mut h = Harness::open(setup);
    mic.wire_quit(h.vm().recording().quit_hook());
    h.settle();
    change(&file);
    sing(&mut h);
    (h, dir)
}

/// How often the song was read, and what plays built: as often over a file
/// that nobody touched, if nothing was done to the take.
fn reads_and_syncs(h: &Harness) -> (usize, usize) {
    (h.repo.s().loads, guard(&h.graph.s).syncs)
}

// Moved away just before REC: it was said once the take had landed, sung to
// silence.
#[test]
fn a_take_says_that_the_backing_it_is_sung_to_has_gone() {
    let (mut h, _dir) = sung_to_a_file(|file| std::fs::remove_file(file).expect("removed"));
    let before = reads_and_syncs(&sung_to_a_file(|_| {}).0);
    let shown = h.vm().practice().cloned();
    h.send(Message::DeviceWatchTick);
    let said = "The audio file of the backing track is missing.";
    assert_eq!(h.screen.snack(), Some(said));
    h.send(Message::DeviceWatchTick);
    h.settle();
    // The song is read again for it after the take, and not under it.
    assert!(h.vm().is_recording(), "the take goes on");
    assert_eq!(reads_and_syncs(&h), before);
    assert_eq!(h.vm().practice().cloned(), shown);

    next_snack(&mut h);
    let stop = detail_transport_bar::Message::StopRecording;
    h.send(Message::Transport(stop));
    h.settle();
    assert_eq!(reads_and_syncs(&h).0, before.0 + 1);
    assert_eq!(h.vm().practice().expect("it").vocal_tracks.len(), 2);
    assert_eq!(h.screen.snack(), None, "and not said again");
}

// Its clip looked as it does with its file: only the take selected said so,
// in the dock.
#[test]
fn a_clip_says_that_its_file_is_missing_while_it_is() {
    let mut setup = Setup::default();
    setup.practice.vocal_tracks = vec![without_audio(take("t1", "Take 1"))];
    let h = Harness::open(setup);
    assert!(h.shows(track_row::MISSING_FILE));
    // As the inspector does.
    let of = h.vm().practice().and_then(|p| p.active_version());
    let alone = h.vm().selected_track().expect("a take");
    let says = |take, missing| {
        left_panel::take_subtitle(take, of.map(|v| v.name.as_str()), missing, false)
    };
    assert!(h.shows(&says(&alone, true)));
    // Not of a take whose other clip plays, which gave no length.
    let mut two = alone.as_ref().clone();
    let mut there = take("there", "There").clips.remove(0);
    there.start_ms = 8000;
    two.clips.push(there);
    let mut setup = Setup::default();
    setup.practice.vocal_tracks = vec![Arc::new(two.clone())];
    let h2 = Harness::open(setup);
    assert!(h2.shows(track_row::MISSING_FILE));
    assert!(h2.shows(&says(&two, false)));

    let (mut h, dir) = sung_to_a_file(|_| {});
    let (file, aside) = (dir.path().join("backing.wav"), dir.path().join("aside"));
    for round in 0..2 {
        assert!(!h.shows(track_row::MISSING_FILE), "{round}: it is there");
        // While a take records, over which the song is not read again.
        std::fs::rename(&file, &aside).expect("moved away");
        h.send(Message::LookAtFiles);
        h.settle();
        assert!(h.shows(track_row::MISSING_FILE), "{round}: it went");
        std::fs::rename(&aside, &file).expect("put back");
        h.send(Message::LookAtFiles);
        h.settle();
    }
    assert!(!h.shows(track_row::MISSING_FILE), "it is back");
}

// What a take is sung to is not built anew under it.
#[test]
fn a_backing_replaced_as_a_take_starts_is_taken_in_after_it() {
    let other = |file: &std::path::Path| std::fs::write(file, "another").expect("written");
    let (mut h, _dir) = sung_to_a_file(other);
    let before = reads_and_syncs(&sung_to_a_file(|_| {}).0);
    let drawn = |h: &Harness| {
        let backing = h.vm().practice().and_then(|p| p.accompaniment.clone());
        !backing.expect("the backing").clips[0]
            .waveform_peaks
            .is_empty()
    };
    for _ in 0..2 {
        h.send(Message::DeviceWatchTick);
        h.send(Message::LookAtFiles);
        h.settle();
    }
    assert!(h.vm().is_recording());
    assert_eq!(h.screen.snack(), None, "nothing is missing");
    assert_eq!((reads_and_syncs(&h), drawn(&h)), (before, false));
    let stop = detail_transport_bar::Message::StopRecording;
    h.send(Message::Transport(stop));
    h.settle();
    assert!(drawn(&h), "as it is now");
}

#[test]
fn a_take_names_only_what_plays_along_with_it() {
    let mut under = take("under", "Under");
    under.clips[0].duration_ms = 5000;
    let mut muted = take("muted", "Muted");
    muted.muted = true;
    let (mut setup, mic) = take_flow_setup(None, ok_analyze());
    setup.practice.vocal_tracks = [take("over", "Over"), under, muted, take("into", "Into")]
        .map(without_audio)
        .into();
    // The backing in use has its file.
    setup.practice.reference = Some(without_audio(AudioTrack {
        id: "ref".into(),
        kind: AudioTrackKind::Reference,
        ..backing()
    }));
    let mut h = Harness::open(setup);
    mic.wire_quit(h.vm().recording().quit_hook());
    h.send(Message::Row {
        track_id: "into".into(),
        message: track_row::Message::Select,
    });
    // Where the others end.
    plays_to(&mut h, 1000);
    sing(&mut h);
    assert_eq!(h.vm().record_target_id().as_deref(), Some("into"));
    h.send(Message::DeviceWatchTick);
    let said = "The audio file of the take \u{201c}Under\u{201d} is missing.";
    assert_eq!(h.screen.snack(), Some(said));
    next_snack(&mut h);
    assert_eq!(h.screen.snack(), None);
}

// REC once an update installs, or relaunches: the relaunch's quit would stop
// the take seconds in, so it is not started at all, and the page says why.
#[test]
fn rec_is_refused_once_an_update_installs() {
    use crate::ui::home::widgets::update_notice::testing::{image, release, updates};
    use vocara_services::self_update::Phase;
    let (mut h, _mic) = take_flow(None, ok_analyze());
    let fake = updates(false);
    fake.updater.prepare();
    assert!(fake.updater.start(&release(Some(&image()))));
    fake.settle();
    assert_eq!(fake.updater.phase(), Phase::Relaunching);
    h.screen.self_update = Arc::clone(&fake.updater);
    h.send(Message::Transport(
        detail_transport_bar::Message::StartRecording,
    ));
    h.settle();
    assert!(!h.vm().is_recording());
    assert!(!h.vm().recording().is_starting_take());
    assert_eq!(h.screen.snack(), Some(RECORD_AFTER_THE_UPDATE));
    assert_eq!(take_ids(&h.repo.stored()), ["take1"], "no take made");
}

// The quit hook: a quit while a take records asks the page (on the quit's
// thread, through the waker) to stop it, and returns once it has landed.
#[test]
fn a_quit_while_recording_stops_the_take_and_waits_for_it_to_land() {
    let (mut h, _mic) = take_flow(None, ok_analyze());
    let wakes = h.screen.quit_feed.subscribe();
    h.send(Message::Transport(
        detail_transport_bar::Message::StartRecording,
    ));
    h.pump_until(|h| h.vm().is_recording());
    let finalizer = Arc::clone(&h.finalizer);
    let quit = thread::spawn(move || finalizer.finalize_all());
    // The waker rings (its first ring is the subscription's own).
    let mut wakes = iced::futures::executor::block_on_stream(wakes);
    assert_eq!(wakes.next(), Some(()));
    h.pump_until(|h| h.vm().recording().has_quit_requests());
    assert_eq!(wakes.next(), Some(()), "the quit rang");
    h.send(Message::QuitRequests);
    // The page serves every ring, as its subscription does: a quit that
    // caught the start before it landed asks twice (the start's cancel and
    // the armed take's stop), on two threads.
    loop {
        h.pump_until(|h| quit.is_finished() || h.vm().recording().has_quit_requests());
        if quit.is_finished() {
            break;
        }
        h.send(Message::QuitRequests);
    }
    h.settle();
    assert!(!h.vm().is_recording());
    assert_eq!(h.repo.stored().vocal_tracks.len(), 2, "the take was saved");
}

// ------------------------- controls that leave the screen mid-gesture

/// Two takes, `t1` selected in the inspector with `fx` on its chain.
fn inspecting(fx: TrackFx) -> Harness {
    let mut t1 = take("t1", "Take 1");
    t1.fx = Some(fx);
    let mut h = Harness::open(Setup {
        practice: practice(vec![t1, take("t2", "Take 2")]),
        ..Setup::default()
    });
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::Select,
    });
    h.settle();
    h.repo.s().saves = 0;
    h
}

// At 1100 x 720 with the mixer open the inspector's strip scrolled as one
// column: its footer (M, S, pan, volume) and its Output lay under the fold,
// a fading scrollbar the only sign of them. At the smallest window too.
// They are pinned under the rest now, which scrolls, whole in sight.
#[test]
fn a_short_inspector_keeps_its_footer_and_output_in_sight() {
    for size in [Size::new(1100.0, 720.0), Size::new(960.0, 600.0)] {
        let mut h = inspecting(TrackFx::flat());
        h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
            DockTab::Mixer,
        )));
        h.settle();
        h.size = size;
        let dock = h.find("Mixer").expect("the dock's tab strip").bounds();
        // The inspector's, above the dock (the mixer's strips have an M
        // each too).
        let whole = |label: &str| {
            let mut ui = h.ui();
            (0..)
                .map_while(|n| ui.find(nth(label, n)).ok())
                .filter(|t| {
                    let b = t.bounds();
                    b.x < left_panel::PANEL_WIDTH && b.y + b.height <= dock.y
                })
                .map(|t| (t.visible_bounds(), t.bounds()))
                .collect::<Vec<_>>()
        };
        for label in ["Output", "M", "S"] {
            let found = whole(label);
            assert!(
                matches!(
                    found.as_slice(),
                    [(Some(seen), b)] if (seen.height - b.height).abs() < 0.01
                        && (seen.width - b.width).abs() < 0.01
                ),
                "{label} at {size:?}: {found:?}"
            );
        }
    }
}

/// An inspector pop-up left open while a landing selects another channel is
/// closed, not left open unseen to pop up again when its channel is shown.
#[test]
fn an_inspector_menu_for_a_channel_no_longer_shown_closes() {
    use left_panel::{Channel, InspectorMenu};
    let mut h = inspecting(TrackFx::flat());
    let output = InspectorMenu::Output(Channel::Track("t1".into()));
    h.send(Message::Inspector(left_panel::Message::OpenMenu(
        output.clone(),
    )));
    assert_eq!(
        h.screen.open_menu(),
        Some(&OpenMenu::Inspector(output.clone()))
    );
    // A landing selects another take (not an inspector message).
    let fx = h.screen.vm.select_track("t2");
    drop(fx);
    h.send(Message::Frame);
    assert_eq!(h.screen.open_menu(), None);
    // Back on t1: nothing pops open by itself.
    h.send(Message::Row {
        track_id: "t1".into(),
        message: track_row::Message::Select,
    });
    assert_eq!(h.screen.open_menu(), None);
}

/// A live FX edit on `t1`, as a slider, an EQ band or a wheel's Q makes it
/// (the panel commits on the release, or 400 ms after the wheel).
fn live_fx_edit(h: &mut Harness, fx: &TrackFx) -> TrackFx {
    let mut edited = fx.clone();
    edited.send_db = -12.0;
    h.send(Message::Fx(fx_panel::Message::SetTrackFxLive {
        id: "t1".into(),
        fx: edited.clone(),
    }));
    assert_eq!(h.repo.s().saves, 0, "a live edit writes nothing");
    edited
}

// fx_panel_test: 'a slider unmounted mid-pan still commits'. Unmounted
// mid-gesture (the selection changed), the slider's release never comes:
// the value already live in the model was never written.
#[test]
fn an_fx_slider_left_mid_drag_still_commits() {
    let fx = TrackFx {
        comp_on: true,
        ..TrackFx::flat()
    };
    let mut h = inspecting(fx.clone());
    let edited = live_fx_edit(&mut h, &fx);
    // The selection moves on: the inspector shows another take.
    h.send(Message::Row {
        track_id: "t2".into(),
        message: track_row::Message::Select,
    });
    h.settle();
    assert_eq!(h.repo.s().saves, 1);
    let stored = h.repo.stored();
    let t1 = stored
        .vocal_tracks
        .iter()
        .find(|t| t.id == "t1")
        .expect("t1");
    assert_eq!(t1.fx.as_ref(), Some(&edited));
}

// fx_panel_test: 'an EQ band unmounted mid-drag still commits' (the
// inspector collapsed under the drag).
#[test]
fn an_eq_band_left_mid_drag_still_commits() {
    let fx = TrackFx {
        eq_on: true,
        ..TrackFx::flat()
    };
    let mut h = inspecting(fx.clone());
    let edited = live_fx_edit(&mut h, &fx);
    h.send(Message::Inspector(
        left_panel::Message::ToggleInspectorPanel,
    ));
    h.settle();
    assert_eq!(h.repo.s().saves, 1);
    assert_eq!(h.repo.stored().vocal_tracks[0].fx.as_ref(), Some(&edited));
    // Committed once: nothing is owed any more.
    h.send(Message::Inspector(
        left_panel::Message::ToggleInspectorPanel,
    ));
    h.settle();
    assert_eq!(h.repo.s().saves, 1);
}

// fx_panel_test: 'a wheel Q edit still commits when the EQ goes away inside
// the debounce' — leaving within 400 ms of the last wheel tick kept the Q
// live in memory and never wrote it.
#[test]
fn a_wheel_q_edit_still_commits_when_the_page_goes_inside_the_debounce() {
    let fx = TrackFx {
        eq_on: true,
        ..TrackFx::flat()
    };
    let mut h = inspecting(fx.clone());
    let edited = live_fx_edit(&mut h, &fx);
    h.screen.dispose(&h.services);
    for effect in std::mem::take(&mut h.screen.teardown) {
        h.run(effect);
    }
    h.settle();
    assert_eq!(h.repo.s().saves, 1, "flushed, not dropped");
    assert_eq!(h.repo.stored().vocal_tracks[0].fx.as_ref(), Some(&edited));
}

// A preset took a take's own effects for good: chosen to hear it, it was
// saved over them, and there is no undo. For as long as the song is open the
// menu goes back to them, for each take and bus its own.
#[test]
fn a_preset_can_be_taken_back_while_the_song_is_open() {
    let own = TrackFx {
        comp_on: true,
        send_db: -12.0,
        ..TrackFx::flat()
    };
    let mut h = inspecting(own.clone());
    let pick = |h: &mut Harness, popup: &str, item: &str| {
        let messages: Vec<Message> = {
            let mut ui = h.ui();
            ui.click(nth(popup, 0)).expect("the preset pop-up");
            ui.click(nth(item, 0)).expect("its item");
            ui.into_messages().collect()
        };
        h.feed(messages);
        h.settle();
    };
    let stored = |h: &Harness| h.repo.stored().vocal_tracks[0].fx.clone();
    pick(&mut h, "Custom", "Flat");
    assert_eq!(stored(&h), Some(TrackFx::flat()));
    pick(&mut h, "Flat", "Custom");
    assert_eq!(stored(&h), Some(own));
    assert!(h.vm().mixer().kept_chains("acc").is_empty(), "its own only");
}

// mixer_strip_test: 'a strip fader scrolled away mid-drag still saves its
// level' — iced's desk is not lazy, so a strip leaves only with the dock or
// its tab: its level is saved then.
#[test]
fn a_mixer_fader_left_mid_drag_still_saves_its_level() {
    let mut h = Harness::open(Setup::default());
    h.send(Message::Dock(bottom_dock::Message::ShowDockTab(
        DockTab::Mixer,
    )));
    h.settle();
    h.repo.s().saves = 0;
    h.send(Message::Dock(bottom_dock::Message::Mixer(
        mixer_strip::Message::SetTrackVolumeLive {
            id: "t1".into(),
            volume: 0.3,
        },
    )));
    assert_eq!(h.repo.s().saves, 0);
    h.send(Message::Dock(bottom_dock::Message::ToggleDock));
    h.settle();
    assert_eq!(h.repo.s().saves, 1);
    assert_eq!(h.repo.stored().vocal_tracks[0].volume, 0.3);
}

// ---------------------------------------- a fader's drag as lanes change

/// The page with buses `ids` (their names `Bus <id>`).
fn with_buses(ids: &[&str]) -> Harness {
    let mut p = practice(vec![take("t1", "Take 1")]);
    p.fx_buses = ids
        .iter()
        .map(|id| Arc::new(FxBus::new(*id, format!("Bus {id}"), TrackFx::flat())))
        .collect();
    Harness::open(Setup {
        practice: p,
        ..Setup::default()
    })
}

/// Where `name`'s timeline fader sits: in its header's bottom row, right of
/// M and S, `down` px under the name's top (31 in a take's 60 px row, whose
/// bottom row holds 24 px icon buttons; 26 in a bus's 52 px row).
fn fader_at(h: &Harness, name: &str, down: f32) -> Point {
    let label = header_label(h, name);
    Point::new(label.x + 90.0, label.y + down)
}

/// A take's fader under its name.
const TAKE_FADER: f32 = 31.0;

/// A bus's fader under its name.
const BUS_FADER: f32 = 26.0;

// kept_subtree_fresh_build_test: 'a bus fader, a bus deleted above it' —
// unkeyed, a bus deleted above one whose fader was being dragged handed the
// rest of the drag to the next.
#[test]
fn a_bus_fader_keeps_its_drag_when_a_bus_above_it_is_deleted() {
    let mut h = with_buses(&["a", "b"]);
    let mut ui = LiveUi::new(h.size);
    let at = fader_at(&h, "Bus b", BUS_FADER);
    let mut messages = ui.run(
        h.screen.view(),
        [
            live_ui::move_to(at.x, at.y),
            live_ui::press(),
            live_ui::move_to(at.x + 10.0, at.y),
        ],
    );
    assert!(
        messages.iter().any(|m| matches!(
            m,
            Message::SetBusVolumeLive { bus_id, .. } if bus_id == "b"
        )),
        "{messages:?}"
    );
    h.feed(std::mem::take(&mut messages));
    // Bus a goes (sync, say) while b's fader is held.
    let fx = h.screen.vm.mixer_do(|m, host| m.delete_bus(host, "a"));
    let mut step = Step::new();
    h.screen.absorb(fx, &mut step);
    h.absorb(step);
    h.settle();
    let messages = ui.run(
        h.screen.view(),
        [live_ui::move_to(
            at.x + 20.0,
            at.y - super::view::BUS_ROW_HEIGHT,
        )],
    );
    assert!(
        messages.iter().all(|m| !matches!(
            m,
            Message::SetBusVolumeLive { bus_id, .. } if bus_id != "b"
        )),
        "the drag stays b's: {messages:?}"
    );
    assert!(
        messages.iter().any(|m| matches!(
            m,
            Message::SetBusVolumeLive { bus_id, .. } if bus_id == "b"
        )),
        "{messages:?}"
    );
}

// kept_subtree_fresh_build_test: 'a take fader, a take deleted above it'.
#[test]
fn a_take_fader_keeps_its_drag_when_a_take_above_it_is_deleted() {
    let mut h = Harness::open(Setup {
        practice: practice(vec![take("t1", "Take 1"), take("t2", "Take 2")]),
        ..Setup::default()
    });
    let mut ui = LiveUi::new(h.size);
    let at = fader_at(&h, "Take 2", TAKE_FADER);
    let messages = ui.run(
        h.screen.view(),
        [
            live_ui::move_to(at.x, at.y),
            live_ui::press(),
            live_ui::move_to(at.x + 10.0, at.y),
        ],
    );
    assert!(
        messages.iter().any(|m| matches!(
            m,
            Message::Row { track_id, message: track_row::Message::Volume(_) } if track_id == "t2"
        )),
        "{messages:?}"
    );
    h.feed(messages);
    let fx = h.screen.vm.delete_track("t1");
    let mut step = Step::new();
    h.screen.absorb(fx, &mut step);
    h.absorb(step);
    h.settle();
    let messages = ui.run(
        h.screen.view(),
        [live_ui::move_to(at.x + 20.0, at.y - TRACK_ROW_HEIGHT)],
    );
    assert!(
        messages.iter().any(|m| matches!(
            m,
            Message::Row { track_id, message: track_row::Message::Volume(_) } if track_id == "t2"
        )),
        "the drag stays Take 2's: {messages:?}"
    );
}

// kept_subtree_fresh_build_test: 'the master fader, a bus added above it'.
#[test]
fn the_master_fader_keeps_its_drag_when_a_bus_is_added_above_it() {
    let mut h = with_buses(&["a"]);
    let mut ui = LiveUi::new(h.size);
    let master = header_label(&h, "Master");
    let at = Point::new(master.x + 60.0, master.y + 27.0);
    let messages = ui.run(
        h.screen.view(),
        [
            live_ui::move_to(at.x, at.y),
            live_ui::press(),
            live_ui::move_to(at.x + 10.0, at.y),
        ],
    );
    assert!(
        messages
            .iter()
            .any(|m| matches!(m, Message::SetMasterVolumeLive(_))),
        "{messages:?}"
    );
    h.feed(messages);
    h.send(Message::NewBus);
    h.settle();
    let messages = ui.run(
        h.screen.view(),
        [live_ui::move_to(
            at.x + 20.0,
            at.y + super::view::BUS_ROW_HEIGHT,
        )],
    );
    assert!(
        messages
            .iter()
            .any(|m| matches!(m, Message::SetMasterVolumeLive(_))),
        "the drag stays the master's: {messages:?}"
    );
}
