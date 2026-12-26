//! The song practice screen's coordinator (port of
//! `ui/song_practice_detail/view_model/song_practice_detail_view_model.dart`):
//! the composition root of the screen's five controllers and the single
//! owner of the practice model, the selection, persistence and the audio
//! engine / monitor lifecycle.
//!
//! The feature areas live in the five controllers this view model
//! constructs: [`PlaybackController`] (transport, loop, zoom, playhead),
//! [`RecordingController`] (take capture, input monitoring, device watch),
//! [`MixerController`] (everything the engine hears),
//! [`InterpretationsController`] (`versions`) and [`AnalysisCache`]
//! (compute caches, dock, live view). What remains here besides composition:
//! load and save, the remote-applied refresh, audio imports, source
//! separation, export, track/clip STRUCTURE edits, notes, technique markers,
//! lyrics, toasts, and the shared [`BusyGate`].
//!
//! # How the screen drives it
//!
//! The view model is plain state with no iced types (see `rust/PORTING.md`,
//! "View models"). Every Dart `notifyListeners` — its own and each
//! controller's, which Dart chained into its own — moves
//! [`SongPracticeDetailViewModel::revision`]; the views compare it between
//! builds.
//!
//! Every action returns the work it starts as [`Effect`]s, in order
//! (`#[must_use]`). The screen runs each:
//!
//! | Effect | Run it | Hand the result to |
//! |---|---|---|
//! | [`Effect::Run`] | [`Job::run`] on a blocking worker | [`SongPracticeDetailViewModel::job_done`] |
//! | [`Effect::Analysis`] | [`AnalysisJob::run`] on a worker | [`SongPracticeDetailViewModel::analysis_job_done`] |
//! | [`Effect::AnalysisMicPermission`] | `mic_permission::request` on a worker | [`SongPracticeDetailViewModel::analysis_mic_permission_answered`] |
//! | [`Effect::LaneHealRetry`] | a timer | [`SongPracticeDetailViewModel::lane_heal_retry_due`] |
//! | [`Effect::StartRecording`] | [`StartJob::run`] on a worker, handing its [`TakeSetupRequest`] to [`SongPracticeDetailViewModel::take_setup`] on the UI thread | [`SongPracticeDetailViewModel::start_done`] |
//! | [`Effect::RecordingWork`] | [`RecordingJob::run`] on a worker | [`SongPracticeDetailViewModel::recording_job_done`] |
//! | [`Effect::FinalizeTake`] | [`BusyRun::into_task`] | [`SongPracticeDetailViewModel::finalize_ran`] |
//! | [`Effect::FinalizeRetry`] | a timer | [`SongPracticeDetailViewModel::finalize_retry_due`] |
//! | [`Effect::SaveRetry`] | a timer | [`SongPracticeDetailViewModel::save_retry_due`] |
//! | [`Effect::LookAtFiles`] | a timer | [`SongPracticeDetailViewModel::look_at_files`] |
//! | [`Effect::MonitorMicPermission`] | `mic_permission::request` on a worker | [`SongPracticeDetailViewModel::monitor_permission_answered`] |
//! | [`Effect::InterpretationsCleanUp`] | [`BusyRun::into_task`] | [`SongPracticeDetailViewModel::interpretations_cleaned_up`] |
//! | [`Effect::TakeAdded`] | scroll to it | — |
//! | [`Effect::Toast`] | show it (Dart's `toasts` stream) | — |
//! | [`Effect::ToastAfter`] | show it once those up have had their time | — |
//! | [`Effect::Failed`] | show it, on whichever page is open by now | — |
//! | [`Effect::Leave`] | pop the page (the answer to [`SongPracticeDetailViewModel::stop_before_leaving`]) | — |
//! | [`Effect::Reply`] | the answer to a call the screen awaits (see [`Reply`]) | — |
//!
//! Each answer method returns the next effects. A Dart `await` on a
//! repository, file, edit or engine call is a [`Job`]; the code after it runs
//! in [`SongPracticeDetailViewModel::job_done`], with every generation,
//! identity and `_disposed` guard Dart had at that point. Dart's save chain
//! (`_enqueueSave`) is a queue: one save runs at a time, the next starts
//! (its synchronous start, as Dart's `then` ran it) before the finished
//! one's caller resumes, and each holds the quit and is listed as landing on
//! the practice from the moment it is queued. A save queued with none
//! running starts as the call that queued it ends (Dart chained it on a
//! completed tail: a microtask), so it sends the model that call left.
//!
//! # The API
//!
//! Construction: [`SongPracticeDetailViewModel::new`]`(`[`Deps`]`,
//! practice_id, `[`Options`]`) -> (Self, Vec<Effect>)` — the load and the
//! separation probe start at once.
//!
//! State (Dart's getters, snake_cased): `revision`, `practice_id`,
//! `practice`, `app_settings`, `monitor`, `load_running`, `load_error`,
//! `busy`, `error_message`, `catching_up`, `separation_progress`,
//! `is_separating`, `separation_available`, `can_cancel_separation`,
//! `can_reseparate`, `selected_track_id`, `picked_track_id`,
//! `selected_clip_id`, `selected_bus_id`, `selected_bus`, `selected_track`,
//! `track_by_id`,
//! `selected_track_notes`, `selected_track_techniques`, `all_notes`,
//! `all_techniques`,
//! `active_backing`, `lyrics_open`, `inspector_open`, `right_tab`, `lyrics`,
//! `has_lyrics`, `lyrics_mode`, `lyrics_edit_session`, `lyrics_draft`,
//! `lyrics_focus`, `sync_index`, `current_lyric_index(position_ms)`,
//! `lyrics_as_text`, `position`, `is_recording`, `take_in_flight`,
//! `take_holds_screen`, `is_moving_live(track_id)`, `record_target_id`,
//! `has_work_in_flight`, `is_disposed`; the controllers (`playback`,
//! `mixer`, `analysis`, `recording`, `versions`) and their host-bound reads
//! (`with_playback`, `with_mixer`, `with_analysis`); and the view model is
//! the dock's [`AnalysisSource`].
//!
//! Actions returning `Vec<Effect>`: `select_track`, `select_clip`,
//! `set_play_reference`, `toggle_inspector_panel`, `stamp_next_lyric`,
//! `stamp_lyric_at`, `clear_lyric_times`, `separate_backing`,
//! `export_track_audio`, `export_clip_audio`, `new_take`, `delete_track`,
//! `delete_clip`, `commit_track_move`, `move_vocal_track_to_lane_of`,
//! `rename_track`, `set_track_color`, `duplicate_track`,
//! `split_track_at_playhead`, `merge_track_down`, `merge_asked` (after what
//! `merge_question` had to ask), `reanalyze_track`,
//! `delete_note`, `add_technique`, `delete_technique_marker`, `stop_recording`,
//! `stop_before_leaving`, `commit_fx`, `on_remote_applied`,
//! `refuse_structural_edit` (`(refused, effects)`), `toggle_play`, and the
//! controller actions `playback_do`, `mixer_do`, `analysis_do`, `recording_do`,
//! `versions_do`. Returning a [`Started`]: `add_accompaniment`,
//! `add_reference`, `add_vocal_take`, `add_clip_to_take`,
//! `read_lyrics_file`, `import_lyric_lines` (Dart's
//! `importLyricsFromFile`), `set_lyrics_text`, `import_lyrics`,
//! `apply_edited_lyrics`, `add_note`, `add_note_at_playhead`,
//! `update_note_content`, `available_techniques`. Plain: `select_bus`,
//! `toggle_lyrics_panel`, `set_right_tab`, `set_lyrics_mode`,
//! `set_lyrics_draft`, `set_lyrics_focus`, `seek`, `seek_to_lyric`,
//! `move_clip_start_live`, `cancel_separation`, `dispose`.
//!
//! A call whose Dart future the screen awaits for its value returns a
//! [`Started`]: its [`Call`] comes back in a [`Reply`] when it is done (the
//! imports, so a multi-file drop runs one file after the other; the lyrics
//! and the notes' writes, whose editors stay open unless they landed; the
//! technique list).
//!
//! # The controllers
//!
//! The controllers are reached through the view model, which is their host
//! (Dart's constructor closures): [`SongPracticeDetailViewModel::playback`]
//! and its siblings for host-free reads, `with_*` for the reads that take
//! a host, and `*_do` for every action, which routes the controller's
//! effects (a [`SaveRequest`] becomes a save, a recording's sibling calls
//! run in place). The backing A/B switch is
//! [`SongPracticeDetailViewModel::set_play_reference`] (it keeps the
//! selection on the backing shown), never the mixer's own.
//!
//! # Ticks
//!
//! While each is active the screen calls: [`SongPracticeDetailViewModel::drain_engine_events`]
//! on every frame (the engine's position and playing streams),
//! [`SongPracticeDetailViewModel::pump_capture`] every 30 ms while
//! [`AnalysisCache::capture_pump_active`], [`SongPracticeDetailViewModel::mic_tick`]
//! while [`RecordingController::next_mic_tick_due`] is `Some`,
//! [`SongPracticeDetailViewModel::monitor_meter_tick`] and
//! [`SongPracticeDetailViewModel::device_watch_tick`] at the recording
//! controller's periods, [`SongPracticeDetailViewModel::separation_progress_tick`]
//! while [`SongPracticeDetailViewModel::is_separating`], and
//! [`SongPracticeDetailViewModel::serve_quit_requests`] when the waker set
//! with [`SongPracticeDetailViewModel::set_quit_waker`] fires.
//!
//! # Leaving
//!
//! [`SongPracticeDetailViewModel::dispose`] tears the screen down as Dart's
//! did (recording first, an in-flight separation cancelled, the engine
//! detached and disposed). What is in flight then outlives the page, as
//! Dart's futures did: keep the view model and keep answering its effects
//! until [`SongPracticeDetailViewModel::has_work_in_flight`] reads false
//! (a stopped take landing, a queued save, a guarded edit). Toasts after
//! dispose are dropped.

mod edits;
pub use edits::MergeQuestion;
mod files;
mod hosts;
mod jobs;
mod lyrics;
pub use lyrics::{
    lines_after_edit, lyric_index_at, lyrics_file_extension, DROP_A_LYRICS_FILE,
    LYRICS_FILE_EXTENSIONS,
};
mod persist;

#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::Value;
use vocara_model::models::audio_track::{
    lane_visible_spans, AudioClip, AudioTrack, AudioTrackKind,
};
use vocara_model::models::fx_bus::FxBus;
use vocara_model::models::lyric_line::LyricLine;
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::song_practice::{timeline_for, SongPractice};
use vocara_model::models::spectrogram::Spectrogram;
use vocara_model::models::technique::Technique;
use vocara_model::models::technique_marker::TechniqueMarker;
use vocara_model::models::voice_metrics::{Ltas, RegisterMap, VoiceMetrics, VoiceProfile};
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::new_id;
use vocara_services::app_settings_service::AppSettingsService;
use vocara_services::audio_edit_service::{AudioEditService, AudioEdits};
use vocara_services::audio_exporter::{AudioExporter, PickError};
use vocara_services::audio_file_service::AudioFiles;
use vocara_services::engine::media::{probe_media_duration, MediaError};
use vocara_services::mic_recording_controller::MicRecorder;
use vocara_services::monitor_service::MonitorService;
use vocara_services::playback_engine_factory::create_playback_engine;
use vocara_services::recording_finalizer::{Hold, Importing, Landing, RecordingFinalizer};
use vocara_services::source_separation_service::SourceSeparationService;
use vocara_services::spectrogram_service::{NoAnalysis, SpectrogramAnalyses};
use vocara_services::vocal_tract::VocalTractTrack;
use vocara_services::waveform_service::{self, WaveformResult, DEFAULT_TARGET_BUCKETS};
use vocara_store::repositories::{SongPracticeRepository, TechniqueName, TechniqueRepository};
use vocara_store::sync::sync_engine::RemoteApplied;

use super::analysis_cache::{
    self, AnalysisCache, AnalysisCacheOptions, AnalysisEffect, AnalysisHost, AnalysisJob,
};
use super::analysis_source::AnalysisSource;
use super::interpretations_controller::{
    InterpretationsController, InterpretationsEffect, InterpretationsHost, VersionsOp,
};
use super::mixer_controller::{EngineHandle, MixerController, MixerHost, SaveRequest};
use super::note_owners::NoteOwnerStore;
use super::playback_controller::{PlaybackController, PlaybackHost};
use super::recording_controller::{
    self, RecordingController, RecordingControllerOptions, RecordingEffect, RecordingHost,
    RecordingJob, RecordingOp, RecordingSettings, StartDone, StartJob, TakeAnalyzer,
    TakeSetupRequest,
};
use crate::ui::settings::repair_words::{files_named, first_few};
use crate::util::busy_gate::{BusyGate, BusyOutcome, BusyRun};
use crate::util::ActionError;

pub use super::analysis_cache::{AnalysisLane, DockTab};
pub use jobs::{Job, JobDone, JobKind};

use hosts::{AnalysisView, MixerView, PlaybackView, RecordingView, VersionsView};
use jobs::{Failure, ProgressCell};
use persist::{CatchUp, QueuedSave, RunningSave, SaveThen};

// --- Public types ---------------------------------------------------------------

/// The tabs of the right-side panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RightTab {
    Lyrics,
    Notes,
    Techniques,
}

/// The lyrics panel's interaction mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LyricsMode {
    Read,
    Edit,
    Sync,
}

/// A note's or technique's range shorter than this (ms) collapses to a point:
/// it would be too short to see or to aim at. It does not tell a click from a
/// drag (on a long song a pixel is more than this): the marker lanes do, by
/// how far the pointer went.
pub const MIN_MARKER_RANGE_MS: i64 = 120;

/// Orders `start_ms`/`end_ms` and drops a `None` or too-short span to a point
/// marker (end `None`). Returns the normalized (start, end), with start never
/// negative. Pure — unit-tested. The editors title a marker by it too, so a
/// drag too short to keep as a range is not announced as one.
pub fn normalize_marker_range(start_ms: i64, end_ms: Option<i64>) -> (i64, Option<i64>) {
    let Some(end_ms) = end_ms else {
        return (start_ms.max(0), None);
    };
    let mut s = start_ms.min(end_ms);
    let e = if start_ms < end_ms { end_ms } else { start_ms };
    if s < 0 {
        s = 0;
    }
    if e - s < MIN_MARKER_RANGE_MS {
        return (s, None);
    }
    (s, Some(e))
}

/// The techniques (their ids) of `markers` that sit exactly at
/// `start_ms`/`end_ms` (normalized as by [`normalize_marker_range`]): the
/// picker shows them as added, and a second one is not added.
pub fn techniques_marked_at(
    markers: &[TechniqueMarker],
    start_ms: i64,
    end_ms: Option<i64>,
) -> Vec<String> {
    markers
        .iter()
        .filter(|m| (m.position_ms, m.end_ms) == (start_ms, end_ms))
        .map(|m| m.technique_id.clone())
        .collect()
}

/// Clamps a note's range so its span doesn't extend past `boundary_ms` (e.g.
/// a split point or a deleted clip's edge), collapsing to a point when the
/// clamped span is shorter than the minimum. A point note is returned
/// unchanged.
pub fn clamp_note_end(n: &PracticeNote, boundary_ms: i64) -> PracticeNote {
    match n.end_ms {
        Some(end) if end > boundary_ms => PracticeNote {
            end_ms: if boundary_ms - n.position_ms < MIN_MARKER_RANGE_MS {
                None
            } else {
                Some(boundary_ms)
            },
            ..n.clone()
        },
        _ => n.clone(),
    }
}

/// The parts of `deleted`'s span that no clip in `remaining` still covers:
/// where the lane falls silent once it goes, in timeline order. A range
/// note the delete keeps is clamped at the first of them after its start,
/// so it doesn't run on into silence.
pub fn uncovered_spans(deleted: &AudioClip, remaining: &[AudioClip]) -> Vec<(i64, i64)> {
    let mut spans = vec![(deleted.start_ms, deleted.end_ms())];
    for c in remaining {
        let mut next = Vec::new();
        for (s, e) in spans {
            if c.end_ms() <= s || c.start_ms >= e {
                next.push((s, e));
            } else {
                if c.start_ms > s {
                    next.push((s, c.start_ms));
                }
                if c.end_ms() < e {
                    next.push((c.end_ms(), e));
                }
            }
        }
        spans = next;
    }
    spans.sort_by_key(|span| span.0);
    spans
}

/// The clip of `clips` (a lane's, in its order) heard at `ms`: the topmost
/// one covering it ([`lane_visible_spans`]), `None` where the lane is
/// silent. A note or technique marker lies on the audio of the clip heard
/// at its start, so a range that runs on over the next clip goes with the
/// one it starts on.
pub fn clip_heard_at(clips: &[AudioClip], ms: i64) -> Option<usize> {
    let spans: Vec<(i64, i64)> = clips.iter().map(|c| (c.start_ms, c.end_ms())).collect();
    lane_visible_spans(&spans)
        .into_iter()
        .find(|v| ms >= v.start_ms && ms < v.end_ms)
        .map(|v| v.clip)
}

/// Where a clip of `a` and one of `b` first lie at the same time, `None`
/// where none do (one that starts as another ends only touches it).
pub fn clips_overlap_at(a: &[AudioClip], b: &[AudioClip]) -> Option<i64> {
    a.iter()
        .flat_map(|x| b.iter().map(move |y| (x, y)))
        .map(|(x, y)| (x.start_ms.max(y.start_ms), x.end_ms().min(y.end_ms())))
        .filter(|(start, end)| start < end)
        .map(|(start, _)| start)
        .min()
}

/// A note's or technique marker's take and id.
type MarkKey = (String, String);

/// Which clip a note or technique marker belongs to, as [`ClipOwners`]
/// decided it.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Owner {
    /// It lies on this clip's audio.
    Clip(String),
    /// It lay in silence, on a lane whose clips (their ids, sorted) were all
    /// away from it.
    Silence(Vec<String>),
}

impl Owner {
    /// The positional rule: the clip heard at `ms` on `track`
    /// ([`clip_heard_at`]), or silence.
    fn at(track: &AudioTrack, ms: i64) -> Owner {
        match clip_heard_at(&track.clips, ms) {
            Some(i) => Owner::Clip(track.clips[i].id.clone()),
            None => Owner::Silence(Vec::new()).confirmed(track, ms),
        }
    }

    /// Whether the decision still stands for a mark starting at `ms` on
    /// `track`.
    /// - On a clip: the clip is still on the lane and the mark starts
    ///   inside it. Audio recorded over it later (a punch-in) leaves it the
    ///   clip's, as it was written on that clip's audio. A split or merge
    ///   (new clip ids) or a reload that moved the clip puts it back to the
    ///   positional rule, which finds the part made from the clip.
    /// - In silence: no clip new to the lane since is heard at it. Only new
    ///   audio over it (a punch-in, a clip synced in) gives it a clip. A
    ///   clip of the lane dragged over it, or a clip deleted or added
    ///   elsewhere on the lane, leaves it where it was: checked against the
    ///   lane's whole set of clips, any other clip's delete handed it to a
    ///   clip dropped over it, which then took it on its next drag or
    ///   delete.
    fn holds(&self, track: &AudioTrack, ms: i64) -> bool {
        match self {
            Owner::Clip(id) => track
                .clips
                .iter()
                .any(|c| c.id == *id && ms >= c.start_ms && ms < c.end_ms()),
            Owner::Silence(ids) => clip_heard_at(&track.clips, ms)
                .is_none_or(|i| ids.binary_search(&track.clips[i].id).is_ok()),
        }
    }

    /// The decision once it holds again on `track`: a mark in silence also
    /// knows the lane's clips away from it now (a take recorded elsewhere
    /// on the lane, say), so none of them adopts it by being dragged over
    /// it later.
    fn confirmed(self, track: &AudioTrack, ms: i64) -> Owner {
        match self {
            Owner::Silence(mut ids) => {
                for c in &track.clips {
                    let away = ms < c.start_ms || ms >= c.end_ms();
                    if away && ids.binary_search(&c.id).is_err() {
                        ids.push(c.id.clone());
                        ids.sort();
                    }
                }
                Owner::Silence(ids)
            }
            clip => clip,
        }
    }
}

/// Which clip each note and technique marker belongs to: what a dragged
/// clip carries and what a deleted clip takes. The synced store keeps no
/// owner, so a mark is first decided by where it lies (the positional rule,
/// [`Owner::at`]): the first time this device loads it, and when the page
/// creates it. A decision then stands as long as [`Owner::holds`], and is
/// kept on this device between openings ([`NoteOwnerStore`]). Decided again
/// at each drag's start, by position, a clip dropped over another clip's
/// notes, or over notes in silence, took them along on its next drag, and a
/// drag away and back moved notes that were never on it; decided again at
/// each opening, it did so after a reopen.
#[derive(Default)]
struct ClipOwners {
    notes: HashMap<(String, String), Owner>,
    markers: HashMap<(String, String), Owner>,
}

const K_NOTES: &str = "notes";
const K_MARKERS: &str = "markers";
const K_TRACK: &str = "track";
const K_MARK: &str = "mark";
const K_CLIP: &str = "clip";
const K_SILENCE: &str = "silence";

impl ClipOwners {
    /// The document [`NoteOwnerStore`] keeps (its module doc has the
    /// format), entries in key order.
    fn to_json(&self) -> serde_json::Map<String, Value> {
        let entries = |map: &HashMap<(String, String), Owner>| {
            let mut keys: Vec<&(String, String)> = map.keys().collect();
            keys.sort();
            let list = keys.into_iter().map(|key| {
                let mut entry = serde_json::Map::new();
                entry.insert(K_TRACK.into(), Value::String(key.0.clone()));
                entry.insert(K_MARK.into(), Value::String(key.1.clone()));
                match &map[key] {
                    Owner::Clip(id) => {
                        entry.insert(K_CLIP.into(), Value::String(id.clone()));
                    }
                    Owner::Silence(ids) => {
                        let ids = ids.iter().cloned().map(Value::String).collect();
                        entry.insert(K_SILENCE.into(), Value::Array(ids));
                    }
                }
                Value::Object(entry)
            });
            Value::Array(list.collect())
        };
        let mut doc = serde_json::Map::new();
        doc.insert(K_NOTES.into(), entries(&self.notes));
        doc.insert(K_MARKERS.into(), entries(&self.markers));
        doc
    }

    /// Takes the decisions `doc` keeps ([`ClipOwners::to_json`]), each entry
    /// read on its own: one this build cannot read is left out, and its mark
    /// goes by where it lies. The next settle checks each against the
    /// practice.
    fn restore(&mut self, doc: &serde_json::Map<String, Value>) {
        let read = |kind: &str| -> HashMap<(String, String), Owner> {
            let Some(list) = doc.get(kind).and_then(Value::as_array) else {
                return HashMap::new();
            };
            list.iter()
                .filter_map(|entry| {
                    let text = |k: &str| entry.get(k).and_then(Value::as_str).map(str::to_string);
                    let key = (text(K_TRACK)?, text(K_MARK)?);
                    let owner = match (text(K_CLIP), entry.get(K_SILENCE)) {
                        (Some(id), None) => Owner::Clip(id),
                        (None, Some(Value::Array(ids))) => {
                            let mut ids: Vec<String> = ids
                                .iter()
                                .map(|v| v.as_str().map(str::to_string))
                                .collect::<Option<_>>()?;
                            ids.sort();
                            ids.dedup();
                            Owner::Silence(ids)
                        }
                        _ => return None,
                    };
                    Some((key, owner))
                })
                .collect()
        };
        self.notes = read(K_NOTES);
        self.markers = read(K_MARKERS);
    }

    /// Decides the marks of `tracks` not decided yet, or whose decision no
    /// longer holds, by the positional rule, and forgets the marks gone.
    /// Returns whether any decision changed.
    fn settle<'a>(&mut self, tracks: impl IntoIterator<Item = &'a AudioTrack>) -> bool {
        let mut notes = HashMap::new();
        let mut markers = HashMap::new();
        let decide = |old: Option<&Owner>, t: &AudioTrack, ms: i64| match old {
            Some(o) if o.holds(t, ms) => o.clone().confirmed(t, ms),
            _ => Owner::at(t, ms),
        };
        for t in tracks {
            for n in &t.notes {
                let key = (t.id.clone(), n.id.clone());
                let owner = decide(self.notes.get(&key), t, n.position_ms);
                notes.insert(key, owner);
            }
            for m in &t.technique_markers {
                let key = (t.id.clone(), m.id.clone());
                let owner = decide(self.markers.get(&key), t, m.position_ms);
                markers.insert(key, owner);
            }
        }
        let changed = notes != self.notes || markers != self.markers;
        self.notes = notes;
        self.markers = markers;
        changed
    }

    /// Carries the decisions over a split or a merge, which make new clips
    /// of audio already on the lanes and give the marks they move to
    /// another take new ids: `moved` maps each such mark's old (take, id)
    /// to its new one, and `made` lists each new clip as (its take, the
    /// clip it was made from, its id). Nothing new is heard over a mark,
    /// so a mark in silence stays in silence: decided again, a clip dragged
    /// over it and then split adopted it, as the part made from the clip
    /// was new to the lane. A mark that moved with its clip is the part's
    /// made from it there; any other on a clip that is gone is decided again
    /// by where it lies. The old entries stay until
    /// the marks are gone, so a failed save's revert finds them again.
    fn carry(&mut self, moved: &[(MarkKey, MarkKey)], made: &[(String, String, String)]) {
        for map in [&mut self.notes, &mut self.markers] {
            for (old, new) in moved {
                let owner = match map.get(old) {
                    // The part made from its clip on the mark's new take. A
                    // merge moves clips as they are, one laid over another
                    // included, and by where it lies the mark would go to
                    // the one on top.
                    Some(Owner::Clip(id)) => {
                        let part = made.iter().find(|(on, from, _)| *on == new.0 && from == id);
                        Owner::Clip(part.map_or(id, |(_, _, to)| to).clone())
                    }
                    Some(silence) => silence.clone(),
                    None => continue,
                };
                map.insert(new.clone(), owner);
            }
            for ((take, _), owner) in map.iter_mut() {
                let Owner::Silence(ids) = owner else {
                    continue;
                };
                for (on, from, to) in made {
                    let known = |id: &String| ids.binary_search(id).is_ok();
                    if on == take && known(from) && !known(to) {
                        ids.push(to.clone());
                        ids.sort();
                    }
                }
            }
        }
    }

    /// Whether `clip_id` owns note `id` of `track` (settled).
    fn owns_note(&self, track: &AudioTrack, id: &str, clip_id: &str) -> bool {
        let key = (track.id.clone(), id.to_string());
        matches!(self.notes.get(&key), Some(Owner::Clip(c)) if c == clip_id)
    }

    /// Like [`ClipOwners::owns_note`], for a technique marker.
    fn owns_marker(&self, track: &AudioTrack, id: &str, clip_id: &str) -> bool {
        let key = (track.id.clone(), id.to_string());
        matches!(self.markers.get(&key), Some(Owner::Clip(c)) if c == clip_id)
    }
}

/// What rides a clip being dragged: the notes and technique markers it owns
/// ([`ClipOwners`]) when the drag begins, as they were then, and the clip's
/// start then. Each live move puts them where they were, moved by the
/// clip's travel since: a note the clip passes over is not swept along, and
/// a drag back returns everything where it was. The notes stayed at their
/// times while the clip moved away, so its delete, which takes "the notes
/// inside it", took other audio's notes and left its own.
struct ClipRiders {
    track_id: String,
    clip_id: String,
    start_ms: i64,
    notes: Vec<PracticeNote>,
    markers: Vec<TechniqueMarker>,
}

impl ClipRiders {
    /// What `clip_id` owns on `track` as it is now (`owners` settled).
    fn of(track: &AudioTrack, clip_id: &str, owners: &ClipOwners) -> Option<ClipRiders> {
        let clip = track.clip_by_id(clip_id)?;
        Some(ClipRiders {
            track_id: track.id.clone(),
            clip_id: clip_id.to_string(),
            start_ms: clip.start_ms,
            notes: track
                .notes
                .iter()
                .filter(|n| owners.owns_note(track, &n.id, clip_id))
                .cloned()
                .collect(),
            markers: track
                .technique_markers
                .iter()
                .filter(|m| owners.owns_marker(track, &m.id, clip_id))
                .cloned()
                .collect(),
        })
    }

    /// `notes` with the riders moved `delta` from where they were, a range
    /// held inside `timeline_ms`.
    fn moved_notes(
        &self,
        notes: &[PracticeNote],
        delta: i64,
        timeline_ms: i64,
    ) -> Vec<PracticeNote> {
        notes
            .iter()
            .map(|n| match self.notes.iter().find(|r| r.id == n.id) {
                Some(r) => clamp_note_end(
                    &PracticeNote {
                        position_ms: r.position_ms + delta,
                        end_ms: r.end_ms.map(|e| e + delta),
                        ..n.clone()
                    },
                    timeline_ms,
                ),
                None => n.clone(),
            })
            .collect()
    }

    /// Like [`ClipRiders::moved_notes`], for technique markers.
    fn moved_markers(
        &self,
        markers: &[TechniqueMarker],
        delta: i64,
        timeline_ms: i64,
    ) -> Vec<TechniqueMarker> {
        markers
            .iter()
            .map(|m| match self.markers.iter().find(|r| r.id == m.id) {
                Some(r) => clamp_marker_end(
                    &TechniqueMarker {
                        position_ms: r.position_ms + delta,
                        end_ms: r.end_ms.map(|e| e + delta),
                        ..m.clone()
                    },
                    timeline_ms,
                ),
                None => m.clone(),
            })
            .collect()
    }
}

/// Like [`clamp_note_end`], for a technique marker.
pub fn clamp_marker_end(m: &TechniqueMarker, boundary_ms: i64) -> TechniqueMarker {
    match m.end_ms {
        Some(end) if end > boundary_ms => TechniqueMarker {
            end_ms: if boundary_ms - m.position_ms < MIN_MARKER_RANGE_MS {
                None
            } else {
                Some(boundary_ms)
            },
            ..m.clone()
        },
        _ => m.clone(),
    }
}

/// Said when a practice opens without its lyrics, as damage to the library's
/// file left them unreadable. Once: the next opening knows
/// (`SongPracticeDetailViewModel::view_state`).
const LYRICS_UNREAD: &str =
    "This song’s lyrics are damaged and can’t be read. Paste them again to replace them.";

/// Over a load that failed because something in a row of the practice can't be
/// read, a reverb or a chain of effects, say. A repair finds those.
pub const SETTINGS_UNREAD: &str =
    "This song can’t be opened, as some of its settings are damaged. Run Repair library in \
     Settings. It asks you before it clears any.";

/// What a technique marker whose technique was deleted from the library
/// says under the pointer.
pub const DELETED_TECHNIQUE: &str =
    "This technique was deleted from the library. The marker keeps its name.";

/// The technique library's names by id, the deleted techniques' included,
/// as last read ([`TechniqueRepository::technique_names`]): what a
/// technique marker reads. A marker keeps the name its technique had when
/// it was made (`technique_name`), which a rename in the library left
/// behind, and a technique made later under a deleted one's name would
/// have looked like it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TechniqueNames(Option<HashMap<String, TechniqueName>>);

/// How a technique marker reads ([`TechniqueNames::of`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MarkerName<'a> {
    /// Its technique's name now, or the last it had when it was deleted;
    /// for a technique this device has no row for (one whose marker synced
    /// in before it), the name the marker was made with.
    pub name: &'a str,
    /// Its technique was deleted from the library, or this device has no
    /// row for it: there is nothing to open in the library.
    pub deleted: bool,
}

impl TechniqueNames {
    /// The names as read: `None` when they could not be, and the markers
    /// read as they were made.
    pub fn new(names: Option<HashMap<String, TechniqueName>>) -> Self {
        Self(names)
    }

    /// How `marker` reads. Before the names are read (or with a marker
    /// that names no technique), the name it was made with.
    pub fn of<'a>(&'a self, marker: &'a TechniqueMarker) -> MarkerName<'a> {
        let made = MarkerName {
            name: &marker.technique_name,
            deleted: false,
        };
        let Some(names) = self.0.as_ref().filter(|_| !marker.technique_id.is_empty()) else {
            return made;
        };
        // A deleted technique's row stays, with its last name. With none
        // here, the name the marker was made with, and nothing to open.
        match names.get(&marker.technique_id) {
            Some(technique) => MarkerName {
                name: &technique.name,
                deleted: technique.deleted,
            },
            None => MarkerName {
                deleted: true,
                ..made
            },
        }
    }
}

/// A call whose completion the screen awaits (see [`Reply`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Call(u64);

/// A started call: its [`Call`] and the work it starts.
#[must_use = "run the effects; the call's Reply comes back among them or later ones"]
#[derive(Debug)]
pub struct Started {
    pub call: Call,
    pub effects: Vec<Effect>,
}

/// The answer to a call the screen awaits (Dart's future completing).
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// [`SongPracticeDetailViewModel::read_lyrics_file`]: the file's lines,
    /// or `None` when it holds no lyrics (which was said).
    LyricsRead {
        call: Call,
        lines: Option<Vec<LyricLine>>,
    },
    /// An import ([`SongPracticeDetailViewModel::add_accompaniment`],
    /// [`SongPracticeDetailViewModel::add_reference`],
    /// [`SongPracticeDetailViewModel::add_vocal_take`]) is done: whether the
    /// file is in the practice, and saved.
    Imported { call: Call, landed: bool },
    /// [`SongPracticeDetailViewModel::add_clip_to_take`] is done: where the
    /// placed clip ends, `None` when nothing was added.
    ClipAdded { call: Call, end_ms: Option<i64> },
    /// A lyrics write ([`SongPracticeDetailViewModel::set_lyrics_text`],
    /// [`SongPracticeDetailViewModel::import_lyrics`],
    /// [`SongPracticeDetailViewModel::import_lyric_lines`],
    /// [`SongPracticeDetailViewModel::apply_edited_lyrics`]) is done:
    /// whether it landed (the editor keeps its draft if not).
    LyricsSaved { call: Call, landed: bool },
    /// A note's write ([`SongPracticeDetailViewModel::add_note`],
    /// [`SongPracticeDetailViewModel::update_note_content`]) is done: whether
    /// it landed (the editor stays open if not). `kept` is the take and the
    /// note where the page still shows it all the same.
    NoteSaved {
        call: Call,
        landed: bool,
        kept: Option<(String, String)>,
    },
    /// [`SongPracticeDetailViewModel::available_techniques`]: the library,
    /// or `None` when it could not be read.
    Techniques {
        call: Call,
        techniques: Option<Vec<Technique>>,
    },
    /// [`SongPracticeDetailViewModel::technique_names`]: the names the
    /// markers read, or `None` when they could not be read.
    TechniqueNames {
        call: Call,
        names: Option<HashMap<String, TechniqueName>>,
    },
}

/// Work the screen does for the view model (see the module doc).
pub enum Effect {
    Run(Job),
    Analysis(AnalysisJob),
    AnalysisMicPermission,
    LaneHealRetry {
        after: Duration,
    },
    StartRecording(StartJob),
    RecordingWork(RecordingJob),
    FinalizeTake(RecordingOp, BusyRun<String>),
    FinalizeRetry {
        op: RecordingOp,
        after: Duration,
    },
    SaveRetry {
        after: Duration,
    },
    /// Something may be writing to the song's audio files.
    LookAtFiles {
        after: Duration,
    },
    MonitorMicPermission,
    InterpretationsCleanUp(VersionsOp, BusyRun<String>),
    /// A take, by its id, that was not there before: the user's own, a copy
    /// or a half of one, REC's, or a file's (`imported`).
    TakeAdded {
        id: String,
        imported: bool,
    },
    Toast(String),
    /// A toast that hides no other: it waits for the ones up to have had
    /// their time, and those that come while it waits.
    ToastAfter(String),
    /// Work the user asked for was lost, or part of it. Unlike a toast it
    /// also comes once the page is closed, where nothing else would tell
    /// them.
    Failed(String),
    Leave,
    Reply(Reply),
}

impl fmt::Debug for Effect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Effect::Run(job) => f.debug_tuple("Run").field(job).finish(),
            Effect::Analysis(job) => f.debug_tuple("Analysis").field(job).finish(),
            Effect::AnalysisMicPermission => f.write_str("AnalysisMicPermission"),
            Effect::LaneHealRetry { after } => f
                .debug_struct("LaneHealRetry")
                .field("after", after)
                .finish(),
            Effect::StartRecording(job) => f.debug_tuple("StartRecording").field(job).finish(),
            Effect::RecordingWork(_) => f.write_str("RecordingWork"),
            Effect::FinalizeTake(op, _) => f.debug_tuple("FinalizeTake").field(op).finish(),
            Effect::FinalizeRetry { op, after } => f
                .debug_struct("FinalizeRetry")
                .field("op", op)
                .field("after", after)
                .finish(),
            Effect::SaveRetry { after } => {
                f.debug_struct("SaveRetry").field("after", after).finish()
            }
            Effect::LookAtFiles { after } => {
                f.debug_struct("LookAtFiles").field("after", after).finish()
            }
            Effect::MonitorMicPermission => f.write_str("MonitorMicPermission"),
            Effect::InterpretationsCleanUp(op, _) => {
                f.debug_tuple("InterpretationsCleanUp").field(op).finish()
            }
            Effect::TakeAdded { id, imported } => f
                .debug_struct("TakeAdded")
                .field("id", id)
                .field("imported", imported)
                .finish(),
            Effect::Toast(m) => f.debug_tuple("Toast").field(m).finish(),
            Effect::ToastAfter(m) => f.debug_tuple("ToastAfter").field(m).finish(),
            Effect::Failed(m) => f.debug_tuple("Failed").field(m).finish(),
            Effect::Leave => f.write_str("Leave"),
            Effect::Reply(r) => f.debug_tuple("Reply").field(r).finish(),
        }
    }
}

/// Resolves where an export is written, given the suggested file name (the
/// platform save panel in the app).
pub type SaveLocationPicker = Arc<dyn Fn(&str) -> Result<Option<String>, PickError> + Send + Sync>;

/// Probes a media file's declared duration (the import admission gate).
pub type ProbeDuration = Arc<dyn Fn(&str) -> Result<Option<Duration>, MediaError> + Send + Sync>;

/// The view model's collaborators (Dart's required constructor parameters).
#[derive(Clone)]
pub struct Deps {
    pub repository: Arc<dyn SongPracticeRepository>,
    pub technique_repository: Arc<dyn TechniqueRepository>,
    pub audio_files: Arc<dyn AudioFiles>,
    pub spectrograms: Arc<dyn SpectrogramAnalyses>,
    pub separation: Arc<dyn SourceSeparationService>,
    pub app_settings: Arc<AppSettingsService>,
}

/// The view model's optional parts (Dart's optional and test-only
/// constructor parameters).
#[derive(Default)]
pub struct Options {
    /// The playback engine (default: a new native graph engine). Owned here:
    /// created, attached to the settings, disposed.
    pub engine: Option<EngineHandle>,
    pub monitor: Option<Arc<MonitorService>>,
    /// The clip edits (default: an [`AudioEditService`] over the files).
    pub edits: Option<Arc<dyn AudioEdits>>,
    /// The quit's registry (default: the app-wide instance).
    pub finalizer: Option<Arc<RecordingFinalizer>>,
    /// The export's save panel (default: `file_panels`' save panel).
    pub save_location_picker: Option<SaveLocationPicker>,
    /// The import admission gate's probe. Injectable because the real probe
    /// is a direct call into the engine, which plain unit tests cannot make.
    pub probe_duration: Option<ProbeDuration>,
    /// The waveform analysis (Dart's `WaveformService.analyze`; default
    /// [`waveform_service::analyze`]). Its error is the user-presentable
    /// message.
    pub analyze: Option<TakeAnalyzer>,
    /// A recorder to drive instead of the real one (Dart's `mic`).
    pub mic: Option<Arc<dyn MicRecorder>>,
    /// The recording controller's other seams (its `mic` and `analyze` are
    /// the two above).
    pub recording: RecordingControllerOptions,
    /// The analysis cache's seams.
    pub analysis: AnalysisCacheOptions,
    /// The recording controller's settings (default: the app settings).
    pub recording_settings: Option<Arc<dyn RecordingSettings>>,
    /// Where which clip each note belongs to is kept (default: in memory
    /// only; the screen passes the app's).
    pub note_owners: Option<Arc<NoteOwnerStore>>,
}

/// What [`SongPracticeDetailViewModel::all_notes`] lists: a note with its
/// owning lane.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteEntry {
    pub track_id: String,
    pub track_name: String,
    pub note: PracticeNote,
}

/// What [`SongPracticeDetailViewModel::all_techniques`] lists: a technique
/// marker with its owning lane.
#[derive(Clone, Debug, PartialEq)]
pub struct TechniqueEntry {
    pub track_id: String,
    pub track_name: String,
    pub marker: TechniqueMarker,
}

/// What was selected before an empty take selected itself (Dart's
/// `({String? track, String? bus, int picks})` record, compared by
/// identity: `token`).
#[derive(Clone, Debug)]
struct SelectionBefore {
    token: u64,
    track: Option<String>,
    bus: Option<String>,
    picks: u64,
}

// --- Core state -------------------------------------------------------------------

/// The view model's own state: everything but the controllers, so a host
/// can borrow it beside them.
pub(super) struct Core {
    repository: Arc<dyn SongPracticeRepository>,
    technique_repository: Arc<dyn TechniqueRepository>,
    audio_files: Arc<dyn AudioFiles>,
    edits: Arc<dyn AudioEdits>,
    separation: Arc<dyn SourceSeparationService>,
    app_settings: Arc<AppSettingsService>,
    /// Exports takes, clips and backings (its save panel is injectable so
    /// tests can drive an export without the platform panel).
    exporter: Arc<AudioExporter>,
    probe_duration: ProbeDuration,
    analyze: TakeAnalyzer,
    finalizer: Arc<RecordingFinalizer>,
    /// The playback engine — owned here (created, attached to settings,
    /// disposed); controllers only borrow it.
    engine: EngineHandle,
    monitor: Arc<MonitorService>,
    /// Where [`Core::clip_owners`] is kept between openings.
    note_owners: Arc<NoteOwnerStore>,
    practice_id: String,

    revision: u64,
    /// Set in dispose. Guards the work that resumes after the view model is
    /// gone (a save finishing while the route is popped mid-record) from
    /// touching what the page owned.
    disposed: bool,
    out: Vec<Effect>,
    next_id: u64,

    /// The one busy/error latch (spinner + structural-edit mutex).
    gate: BusyGate,
    /// What the gate's holder is listed under as landing on the practice
    /// (Dart's `around`): every guarded edit (an import, a split, a merge, a
    /// take's finalize) outlives this screen if the user leaves mid-way, and
    /// writes when it ends: listed from its start, a screen reopened
    /// meanwhile catches up on it. Listed only at its closing save, the
    /// reopen missed it and later saved over it.
    gate_landing: Option<Landing>,
    /// Holds the quit for the guarded edit holding the gate, from its start:
    /// an import copies, converts and analyzes its file for seconds before
    /// its save, which alone held the quit, and a quit in those seconds
    /// dropped it without a word.
    gate_hold: Option<Hold>,
    /// Whether a save of this page, closed by then, found its practice
    /// deleted.
    deleted: bool,
    /// The gate is the catch-up's, which is not listed: it waits for
    /// everything landing on this practice, itself included if it were.
    gate_unlisted: bool,

    practice: Option<Arc<SongPractice>>,
    /// The model as last read from or written to the store (a load, a
    /// save's re-read, a revert), carried along by a change of the view's
    /// own timeline ([`Core::set_timeline`]). The page is unchanged (holds
    /// nothing a save has yet to write) iff `practice` is `persisted`: every
    /// other change installs a new practice, and only an adoption of the
    /// store re-points this. A remote reload stands aside for a changed page
    /// (`reload_if_unchanged`), whose own save then merges the remote change.
    persisted: Option<Arc<SongPractice>>,
    /// The practice's own row as [`Core::base_hashes`] has it: as last read
    /// from the store, or as the save the base came from sent it. What a
    /// save's timeline goes out as is judged against it
    /// ([`Core::to_send`]).
    row_base: Option<Arc<SongPractice>>,
    /// The waveforms of the files that hold something else than was imported,
    /// by path: `practice` has them, for what is drawn, and no save sends
    /// them ([`Core::to_send`]). The store's own are the original's.
    drawn: HashMap<String, WaveformResult>,
    /// Per-row content hashes of the persisted practice as THIS view model
    /// last loaded or saved it — the BASE side of the repository's three-way
    /// save. Captured by the load, handed to every save, and replaced by the
    /// fresh map each successful save (and the failed-save reload) returns,
    /// so a stale in-memory aggregate can never revert or tombstone rows
    /// that changed underneath it (e.g. applied by sync).
    base_hashes: IndexMap<String, String>,

    load_running: bool,
    load_error: Option<String>,
    /// Whether the practice was opened without its lyrics, as they can't be
    /// read (`Loaded::lyrics_unread`).
    lyrics_unread: bool,
    /// A remote change a reload skipped because the load was still reading;
    /// replayed once the load is done.
    missed_remote: bool,
    /// True while a save is writing/re-reading; a remote-applied reload must
    /// not interleave its own load with it (the save already returns the
    /// fresh aggregate + base).
    saving: bool,
    /// Bumped whenever a save or a newer remote reload starts, so an older
    /// in-flight reload's result is discarded instead of clobbering fresher
    /// state (the classic stale-read-completes-last race).
    reload_epoch: u64,
    /// True while this screen shows the practice but waits for a save of an
    /// earlier screen on it to land (see `catch_up`).
    catching_up: bool,
    catch_up: Option<CatchUp>,

    /// 0..1 while a stem separation runs; `None` when idle.
    separation_progress: Option<f64>,
    separation_cell: Option<Arc<ProgressCell>>,
    /// Whether the separation engine is usable; gates "Separate".
    separation_available: bool,
    /// Set once the separated backing is being saved: too late to cancel.
    separation_committing: bool,
    /// Cancel was pressed during the current separation.
    separation_cancelled: bool,

    selected_track_id: Option<String>,
    /// Whether the selection only fell to its lane
    /// ([`Core::ensure_selection`]): the one it was on is gone, or none was
    /// picked yet. REC records into the selected take, but not into one it
    /// fell to ([`Core::picked_track_id`]).
    selection_fell: bool,
    /// The selected clip within the selected lane (for per-clip actions
    /// like delete). `None` when the lane is selected via its header.
    selected_clip_id: Option<String>,
    /// The bus whose strip is selected for FX editing in the inspector.
    selected_bus_id: Option<String>,
    /// Bumped by every selection the user makes (even one re-picking what is
    /// selected): a restore of a selection taken before an await stands down
    /// once the user picked something since.
    user_selections: u64,
    /// Set when switching the backing lane to an empty slot moved a
    /// selection on it to `movedTo` (the slot has no lane to select):
    /// switching straight back puts it on the backing again, rather than
    /// losing it to a glance.
    backing_detour: Option<Option<String>>,
    /// What was selected before `create_empty_vocal_take` selected its take.
    selection_before_empty_take: Option<SelectionBefore>,

    lyrics_open: bool,
    inspector_open: bool,
    right_tab: RightTab,
    lyrics_mode: LyricsMode,
    lyrics_edit_session: u64,
    lyrics_draft: Option<String>,
    lyrics_focus: bool,
    /// The tap-to-time cursor and the lyrics it was placed on (see
    /// `lyrics.rs`). Read through a getter that re-seeds it, as Dart's did:
    /// interior mutability keeps that getter `&self`.
    sync_index: Cell<usize>,
    sync_words: RefCell<Option<Vec<LyricLine>>>,
    /// The earliest line stamped (or 0 for a cleared or new text) since the
    /// lyrics were last saved with nothing newer behind them; `None` when
    /// nothing is pending.
    unsaved_from: Option<usize>,
    /// Bumped by every revert to the disk's model.
    reverts: u64,

    /// Takes with a clip moved live and not yet committed.
    moving_live: HashSet<String>,
    /// What rides the clip dragged now, from its first live move to the
    /// commit.
    clip_riders: Option<ClipRiders>,
    /// Which clip each note and technique marker belongs to.
    clip_owners: ClipOwners,
    /// Where a split or merge moved a note or technique marker, by its old
    /// (take, id): both give what they move to another take a fresh id. A
    /// note editor or marker menu opened before such an edit landed still
    /// names the old pair, and its edit found nothing there and was lost
    /// without a word. An edit whose save fails drops its entries again.
    moved_marks: HashMap<(String, String), (String, String)>,
    /// The take each take a merge took in went to, by its old id: a note or a
    /// technique added from an editor opened before the merge goes there.
    moved_takes: HashMap<String, String>,

    save_queue: VecDeque<QueuedSave>,
    running_save: Option<RunningSave>,
    /// A save was queued with none running: it starts as the call ends.
    save_kick: bool,
    pending: HashMap<u64, persist::Pending>,
}

impl Core {
    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn notify(&mut self) {
        if !self.disposed {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    /// One-shot user feedback (errors, guards, confirmations), shown by the
    /// view as a transient toast. Dropped once the screen is gone.
    fn toast(&mut self, message: &str) {
        if !self.disposed {
            self.out.push(Effect::Toast(message.to_string()));
        }
    }

    /// Says that work the user asked for was lost, or part of it (see
    /// [`Effect::Failed`]). Of a practice they have deleted since, nothing is
    /// missed.
    fn failed(&mut self, message: &str) {
        if !self.deleted {
            self.out.push(Effect::Failed(message.to_string()));
        }
    }

    fn reply(&mut self, reply: Reply) {
        self.out.push(Effect::Reply(reply));
    }

    fn job(
        &mut self,
        kind: JobKind,
        pending: persist::Pending,
        work: impl FnOnce() -> jobs::Output + Send + 'static,
    ) {
        let id = self.id();
        self.pending.insert(id, pending);
        self.out.push(Effect::Run(Job::new(id, kind, work)));
    }

    fn push_analysis(&mut self, effects: Vec<AnalysisEffect>) {
        for e in effects {
            match e {
                AnalysisEffect::Run(job) => self.out.push(Effect::Analysis(job)),
                AnalysisEffect::RequestMicPermission => {
                    self.out.push(Effect::AnalysisMicPermission)
                }
                AnalysisEffect::Toast(m) => self.toast(&m),
                AnalysisEffect::LaneHealRetry { after } => {
                    self.out.push(Effect::LaneHealRetry { after })
                }
            }
        }
    }

    /// `_practice = next`: a new identity, as every Dart assignment was.
    fn set_practice(&mut self, practice: SongPractice) {
        self.practice = Some(Arc::new(practice));
    }

    fn is_current(&self, sent: &Arc<SongPractice>) -> bool {
        self.practice.as_ref().is_some_and(|p| Arc::ptr_eq(p, sent))
    }

    /// Settles [`ClipOwners`] on the model as it is now: every lane's marks,
    /// in every interpretation.
    fn settle_clip_owners(&mut self) {
        let Some(p) = self.practice.as_deref() else {
            return;
        };
        let tracks = p
            .accompaniment
            .iter()
            .chain(p.reference.iter())
            .chain(p.vocal_tracks.iter());
        if self.clip_owners.settle(tracks.map(|t| &**t)) {
            self.keep_clip_owners();
        }
    }

    /// Carries [`ClipOwners`] over a split or a merge (see
    /// [`ClipOwners::carry`]).
    fn carry_clip_owners(
        &mut self,
        moved: &[(MarkKey, MarkKey)],
        made: &[(String, String, String)],
    ) {
        self.clip_owners.carry(moved, made);
        self.keep_clip_owners();
    }

    /// Has [`ClipOwners`] as it is now kept for the next opening.
    fn keep_clip_owners(&self) {
        if !self.disposed {
            self.note_owners
                .keep(&self.practice_id, self.clip_owners.to_json());
        }
    }

    /// Each of `keys` (an old (take, id) a split or merge moved) with where
    /// it moved to ([`Core::moved_marks`]).
    fn moved_pairs(&self, keys: &[(String, String)]) -> Vec<(MarkKey, MarkKey)> {
        keys.iter()
            .filter_map(|k| self.moved_marks.get(k).map(|to| (k.clone(), to.clone())))
            .collect()
    }

    fn track_by_id(&self, track_id: &str) -> Option<Arc<AudioTrack>> {
        let p = self.practice.as_deref()?;
        if let Some(a) = p.accompaniment.as_ref().filter(|a| a.id == track_id) {
            return Some(Arc::clone(a));
        }
        if let Some(r) = p.reference.as_ref().filter(|r| r.id == track_id) {
            return Some(Arc::clone(r));
        }
        p.vocal_tracks.iter().find(|t| t.id == track_id).cloned()
    }

    fn update_track(&mut self, track_id: &str, update: &dyn Fn(&AudioTrack) -> AudioTrack) {
        let Some(p) = self.practice.as_deref() else {
            return;
        };
        let mut next = p.clone();
        if let Some(a) = p.accompaniment.as_ref().filter(|a| a.id == track_id) {
            next.accompaniment = Some(Arc::new(update(a)));
        } else if let Some(r) = p.reference.as_ref().filter(|r| r.id == track_id) {
            next.reference = Some(Arc::new(update(r)));
        } else {
            next.vocal_tracks = p
                .vocal_tracks
                .iter()
                .map(|t| {
                    if t.id == track_id {
                        Arc::new(update(t))
                    } else {
                        Arc::clone(t)
                    }
                })
                .collect();
        }
        self.set_practice(next);
    }

    /// Whether any lane of the model on screen, in any interpretation,
    /// plays `path`.
    fn holds_audio(&self, path: &str) -> bool {
        self.practice
            .as_deref()
            .is_some_and(|p| p.references_audio(path))
    }

    fn all_tracks(&self) -> Vec<Arc<AudioTrack>> {
        let Some(p) = self.practice.as_deref() else {
            return Vec::new();
        };
        let mut out: Vec<Arc<AudioTrack>> = Vec::new();
        out.extend(p.accompaniment.iter().cloned());
        out.extend(p.reference.iter().cloned());
        // Only the active interpretation's takes are loaded into
        // playback/mixing.
        out.extend(p.active_vocal_tracks());
        out
    }

    fn selected_track(&self) -> Option<Arc<AudioTrack>> {
        self.track_by_id(self.selected_track_id.as_deref()?)
    }

    /// `SongPractice::next_take_number` — the numbering shared with boot
    /// recovery, so a "Take N (recovered)" counts here and vice versa.
    fn next_take_number(&self) -> i64 {
        self.practice.as_deref().map_or(1, |p| p.next_take_number())
    }

    /// Appends a vocal take of `path` to `version_id`, or to the
    /// interpretation on screen when that is `None` or no longer exists.
    fn append_vocal(
        &mut self,
        path: &str,
        display_name: &str,
        analysis: &WaveformResult,
        start_ms: i64,
        version_id: Option<&str>,
    ) -> String {
        let Some(practice) = self.practice.as_deref() else {
            return String::new();
        };
        let target = match version_id {
            Some(v) if practice.versions.iter().any(|x| x.id == v) => Some(v.to_string()),
            _ => practice.active_version().map(|v| v.id.clone()),
        };
        let mut track = AudioTrack::new(
            new_id(),
            AudioTrackKind::Vocal,
            display_name,
            DateTime::now(),
        )
        .with_audio(path, start_ms, analysis.duration_ms, analysis.peaks.clone());
        // Resolved, like create_empty_vocal_take: a recording or import must
        // land in an interpretation that is shown.
        track.version_id = target;
        // The next colour, never that of the lane it lands under.
        track.color_value = Some(practice.next_take_color_at(
            practice.vocal_tracks.len(),
            track.version_id.as_deref(),
            None,
        ));
        let id = track.id.clone();
        let mut next = practice.clone();
        next.vocal_tracks.push(Arc::new(track));
        self.set_practice(next);
        id
    }

    /// Selects the lane a finished recording landed on and, when `clip_id`
    /// is `Some`, the punched-in clip itself. A `None` clip (new-take case)
    /// leaves the clip selection untouched, matching the pre-controller flow.
    fn select_recorded_clip(&mut self, track_id: &str, clip_id: Option<&str>) {
        self.selected_track_id = Some(track_id.to_string());
        self.selection_fell = false;
        if let Some(clip) = clip_id {
            self.selected_clip_id = Some(clip.to_string());
        }
        // Mutually exclusive with a bus (see select_bus): a bus still
        // selected from before the take kept owning the inspector, beside a
        // second highlighted lane.
        self.selected_bus_id = None;
    }

    /// The selected lane, unless the selection only fell to it: a poor take
    /// thrown out and sung again went into the first take of a song without
    /// a backing, over what that one held.
    fn picked_track_id(&self) -> Option<&str> {
        self.selected_track_id
            .as_deref()
            .filter(|_| !self.selection_fell)
    }

    /// Selects a just-created/duplicated bus. Bus and track selection are
    /// mutually exclusive (the inspector owns one or the other) — the
    /// track/clip selection is cleared so two lanes never highlight at once.
    fn select_bus_after_mutation(&mut self, bus_id: &str) {
        self.selected_bus_id = Some(bus_id.to_string());
        self.selected_track_id = None;
        self.selected_clip_id = None;
    }

    /// The timeline is the view's: an opening lays the practice out on
    /// what it holds ([`Core::open_timeline`]), and this grows it to that
    /// again, tail included, whenever the content reaches into the tail, but
    /// never shrinks it, so moving a clip can't rescale the timeline; a
    /// delete fits it to what is left ([`Core::fit_timeline_to_content`]).
    /// Grown to the content alone, a new practice (opened on the 20 s
    /// placeholder) ended exactly where its first import did, and no clip
    /// could be dragged to end past the backing. Grown only once the content
    /// passed its end, notes added at its very end got no tail, where the
    /// next opening gave them one.
    ///
    /// The practice's row keeps a length too, but a save writes it only
    /// along with a change to the rest of that row ([`Core::to_send`]), so
    /// nothing goes by it: an opening works the length out from what the
    /// practice holds ([`SongPractice::opening_timeline_ms`]), and so do
    /// Home's card and the time display, which show the song's own, without
    /// the tail ([`SongPractice::played_end_ms`]).
    fn ensure_timeline(&mut self) {
        let Some(practice) = self.practice.as_deref() else {
            return;
        };
        let fitted = practice.opening_timeline_ms();
        let dur = practice.timeline_duration_ms;
        if dur <= 0 || dur < fitted {
            self.set_timeline(fitted);
        }
    }

    /// An opening's timeline: what it lays the practice out on, whatever
    /// length the practice's row kept (one a move or another device left
    /// longer, a delete's that was never written there), and whatever
    /// length the page was left with. The room a move left past the content
    /// is not kept between openings; a clip dragged on into the tail grows
    /// the timeline again ([`Core::ensure_timeline`]).
    fn open_timeline(&mut self) {
        if let Some(practice) = self.practice.as_deref() {
            let fitted = practice.opening_timeline_ms();
            self.set_timeline(fitted);
        }
    }

    /// After a delete: a timeline longer than what an opening would lay the
    /// practice out on goes back to that. Deleting the backing left a 24 s
    /// ruler and time display over 16 s of audio, whose last 8 s no loop
    /// could reach (a loop keeps to the audio). A move never shrinks it (see
    /// [`Core::ensure_timeline`]). Emptied, it is a new practice's, longer
    /// or shorter: deleting the last clip (0–16 s) kept its 18.4 s, where an
    /// empty practice opens on 20 s.
    fn fit_timeline_to_content(&mut self) {
        let Some(practice) = self.practice.as_deref() else {
            return;
        };
        let extent = practice.timeline_extent_ms();
        let fitted = timeline_for(extent);
        if practice.timeline_duration_ms > fitted || extent <= 0 {
            self.set_timeline(fitted);
        }
    }

    /// Puts this screen's timeline, `ms`, back on a model just read from
    /// the store, which carries the length the practice's row kept: grown
    /// if what was read outgrew it.
    fn keep_timeline(&mut self, ms: i64) {
        self.set_timeline(ms);
        self.ensure_timeline();
    }

    /// Every change of the timeline goes through here. The timeline is the
    /// view's, and alone it is nothing a save writes ([`Core::to_send`]),
    /// so a page unchanged before it is unchanged after it: `persisted`
    /// follows (see [`Core::persisted`]). Left behind, any fit or growth on
    /// a page with nothing unsaved held the page as changed: every remote
    /// reload was skipped
    /// from then on, and the next save here wrote the practice's row over
    /// the lyrics, title or mix another device had changed meanwhile.
    fn set_timeline(&mut self, ms: i64) {
        let Some(practice) = self.practice.as_ref() else {
            return;
        };
        if practice.timeline_duration_ms != ms {
            let unchanged = self
                .persisted
                .as_ref()
                .is_some_and(|p| Arc::ptr_eq(p, practice));
            let next = SongPractice {
                timeline_duration_ms: ms,
                ..(**practice).clone()
            };
            self.set_practice(next);
            if unchanged {
                self.persisted = self.practice.clone();
            }
        }
    }

    /// What a save sends of `live`: no waveform of a file that holds
    /// something else than was imported ([`Core::drawn`]), and its timeline
    /// as [`Core::as_the_row_has_it`].
    fn to_send(&self, live: &Arc<SongPractice>) -> Arc<SongPractice> {
        let sent = self.as_the_row_has_it(live);
        self.without_drawn(&sent).map_or(sent, Arc::new)
    }

    /// `live`, with the timeline a save sends: it goes with a change to the
    /// rest of the practice's own row, but alone it is no reason to write
    /// that row, so it goes out with the row's own length while the rest of
    /// the row is as the base has it. Written alone, a delete's shorter
    /// timeline (or a take's longer one) rewrote the whole row under a
    /// fresh HLC, and the sync's last-write-wins on the row then dropped a
    /// lyric, title or mix edit made meanwhile on another device.
    fn as_the_row_has_it(&self, live: &Arc<SongPractice>) -> Arc<SongPractice> {
        match self.row_base.as_deref() {
            Some(base)
                if live.timeline_duration_ms != base.timeline_duration_ms
                    && same_row_but_timeline(live, base) =>
            {
                Arc::new(SongPractice {
                    timeline_duration_ms: base.timeline_duration_ms,
                    ..(**live).clone()
                })
            }
            _ => Arc::clone(live),
        }
    }

    /// Keeps the selection on a lane that exists and is on screen. Returns
    /// whether it moved the selected take, so a caller can fetch the
    /// analysis the dock and inspector show for it (they only compute when
    /// asked).
    fn ensure_selection(&mut self, play_reference: bool) -> bool {
        let Some(practice) = self.practice.clone() else {
            return false;
        };
        // A selected bus that is gone (a failed create reverted, another
        // device deleted it) selected nothing at all, for good: an empty
        // inspector and no lane highlighted.
        if self.selected_bus_id.is_some()
            && practice
                .bus_by_id(self.selected_bus_id.as_deref())
                .is_none()
        {
            self.selected_bus_id = None;
        }
        // A selected bus owns the inspector; track and bus selection are
        // mutually exclusive, so don't force a track back in (that would
        // highlight two lanes at once after creating/duplicating a bus).
        if self.selected_bus_id.is_some() {
            return false;
        }
        // The backing lane shows one backing at a time: the hidden one was a
        // candidate too, and a practice holding only the original reopened
        // with its (silent, hidden) lane selected under the inspector.
        let backing = if play_reference {
            practice.reference.as_ref()
        } else {
            practice.accompaniment.as_ref()
        };
        let mut ids: Vec<String> = Vec::new();
        if let Some(b) = backing {
            ids.push(b.id.clone());
        }
        ids.extend(practice.active_vocal_tracks().iter().map(|t| t.id.clone()));
        if let Some(sel) = self.selected_track_id.clone() {
            if ids.contains(&sel) {
                if let Some(clip) = self.selected_clip_id.clone() {
                    if self
                        .track_by_id(&sel)
                        .and_then(|t| t.clip_by_id(&clip).cloned())
                        .is_none()
                    {
                        self.selected_clip_id = None;
                    }
                }
                return false;
            }
        }
        // The backing, or the first take of a song without one, which REC
        // then doesn't record into.
        let next = ids.first().cloned();
        let moved = next != self.selected_track_id;
        self.selected_track_id = next;
        self.selection_fell = true;
        self.selected_clip_id = None;
        moved
    }

    /// Keeps the busy gate's landing listing in step with whoever holds the
    /// gate (see `gate_landing`).
    fn sync_gate_landing(&mut self) {
        if self.gate.busy() {
            if self.gate_landing.is_none() && !self.gate_unlisted {
                self.gate_landing = Some(self.finalizer.begin_landing(&self.practice_id));
            }
        } else {
            self.gate_landing = None;
            self.gate_hold = None;
            self.gate_unlisted = false;
        }
    }

    /// Takes the busy gate for a guarded edit of the view model's own (Dart's
    /// `_busyGate.run`): `false` when an action already holds it.
    fn take_gate(&mut self) -> bool {
        let taken = self.gate.run(|| Ok(())).is_some();
        if taken {
            self.gate_hold = Some(self.finalizer.begin_hold());
            self.sync_gate_landing();
            self.notify();
        }
        taken
    }

    /// Hands the gate back as a guarded edit ends: a failure is kept as the
    /// gate's error and said (Dart's `onError`).
    fn finish_gate(&mut self, outcome: Result<(), Failure>) {
        let Some(f) = self.end_gate(outcome) else {
            return;
        };
        match (&f, self.practice.as_ref().filter(|_| self.disposed)) {
            // Said on another page, where "Something went wrong." would be
            // about anything.
            (Failure::Other(_), Some(practice)) => {
                let title = &practice.title;
                self.failed(&format!(
                    "Couldn\u{2019}t make your last change to \u{201C}{title}\u{201D}."
                ));
            }
            _ => self.failed(&f.friendly()),
        }
    }

    /// [`Core::finish_gate`], the failure left to the caller to say.
    fn end_gate(&mut self, outcome: Result<(), Failure>) -> Option<Failure> {
        let error = self.gate.finish(
            outcome
                .as_ref()
                .map(|_| ())
                .map_err(|f| ActionError::Failed(f.raw())),
        );
        self.sync_gate_landing();
        self.notify();
        error.and(outcome.err())
    }
}

/// Whether `a` and `b` agree on every field of the practice's own row but
/// its timeline: those the store's practice hash covers.
fn same_row_but_timeline(a: &SongPractice, b: &SongPractice) -> bool {
    a.title == b.title
        && a.master_volume == b.master_volume
        && a.active_version_id == b.active_version_id
        && a.separation_source == b.separation_source
        && a.reverb == b.reverb
        && a.lyrics == b.lyrics
}

/// `recording.isRecording || isStartingTake || isStopping`.
fn take_in_flight(recording: &RecordingController) -> bool {
    recording.is_recording() || recording.is_starting_take() || recording.is_stopping()
}

/// What a take in flight the user has nothing left to stop makes them wait
/// for; `None` while there is a take to stop. Stop pressed while REC still
/// armed (or a start that failed, dropping its empty take) read "Stop
/// recording first", and pressing Stop again did nothing.
fn take_wait(recording: &RecordingController) -> Option<&'static str> {
    if recording.is_recording() {
        return None;
    }
    if recording.is_stopping() {
        return Some("Wait for the take to finish saving.");
    }
    if recording.is_cancelling_start() {
        return Some("Wait for the recording to stop.");
    }
    None
}

/// Something a mixer action returns: nothing, or the save it asks for.
pub trait MixerOutcome {
    fn save_request(self) -> Option<SaveRequest>;
}

impl MixerOutcome for () {
    fn save_request(self) -> Option<SaveRequest> {
        None
    }
}

impl MixerOutcome for SaveRequest {
    fn save_request(self) -> Option<SaveRequest> {
        Some(self)
    }
}

impl MixerOutcome for Option<SaveRequest> {
    fn save_request(self) -> Option<SaveRequest> {
        self
    }
}

/// `create_bus` / `duplicate_bus`: the new bus (selected by the mixer) and
/// its save.
impl MixerOutcome for Option<(String, SaveRequest)> {
    fn save_request(self) -> Option<SaveRequest> {
        self.map(|(_, save)| save)
    }
}

/// Something an analysis action returns: nothing, or its effects.
pub trait AnalysisOutcome {
    fn effects(self) -> Vec<AnalysisEffect>;
}

impl AnalysisOutcome for () {
    fn effects(self) -> Vec<AnalysisEffect> {
        Vec::new()
    }
}

impl AnalysisOutcome for Vec<AnalysisEffect> {
    fn effects(self) -> Vec<AnalysisEffect> {
        self
    }
}

// --- The view model -------------------------------------------------------------

/// ViewModel for the multi-track detail view (see the module docs).
pub struct SongPracticeDetailViewModel {
    c: Core,
    playback: PlaybackController,
    mixer: MixerController,
    analysis: AnalysisCache,
    recording: RecordingController,
    /// Interpretations. (Named `versions` — `interpretations` is the list.)
    versions: InterpretationsController,
    /// The arrange's view as last kept for the next opening; `None` until
    /// the opening restored it (kept before, the defaults would have
    /// replaced what was kept).
    view_kept: Option<serde_json::Map<String, serde_json::Value>>,
    /// The lanes whose audio file was said to be missing
    /// ([`SongPracticeDetailViewModel::tell_missing_audio`]).
    missing_told: HashSet<String>,
    /// What is known of the song's audio files.
    files: files::SongFiles,
}

impl fmt::Debug for SongPracticeDetailViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SongPracticeDetailViewModel")
            .field("practice_id", &self.c.practice_id)
            .field("loaded", &self.c.practice.is_some())
            .field("busy", &self.c.gate.busy())
            .finish_non_exhaustive()
    }
}

impl SongPracticeDetailViewModel {
    /// The screen's view model over `deps`, and the work it starts at once:
    /// the load (Dart's `load = Command0(_load)..execute()`) and the
    /// separation engine's availability probe. Remote-applied events reach it
    /// through [`SongPracticeDetailViewModel::on_remote_applied`].
    pub fn new(
        deps: Deps,
        practice_id: impl Into<String>,
        options: Options,
    ) -> (Self, Vec<Effect>) {
        let practice_id = practice_id.into();
        let Options {
            engine,
            monitor,
            edits,
            finalizer,
            save_location_picker,
            probe_duration,
            analyze,
            mic,
            recording: mut recording_options,
            analysis: analysis_options,
            recording_settings,
            note_owners,
        } = options;
        let note_owners = note_owners.unwrap_or_else(|| Arc::new(NoteOwnerStore::in_memory()));
        let engine = engine.unwrap_or_else(|| EngineHandle::Graph(create_playback_engine()));
        let finalizer = finalizer.unwrap_or_else(RecordingFinalizer::instance);
        let monitor = monitor.unwrap_or_else(|| Arc::new(MonitorService::default()));
        let edits: Arc<dyn AudioEdits> =
            edits.unwrap_or_else(|| Arc::new(AudioEditService::new(Arc::clone(&deps.audio_files))));
        let analyze: TakeAnalyzer = analyze.unwrap_or_else(|| {
            Arc::new(|path: &str| {
                waveform_service::analyze(path, DEFAULT_TARGET_BUCKETS).map_err(|e| e.0)
            })
        });
        let picker: SaveLocationPicker = save_location_picker.unwrap_or_else(|| {
            Arc::new(|suggested: &str| {
                Ok(vocara_services::file_panels::FileDialog::new()
                    .set_file_name(suggested)
                    .save_file()
                    .map(|path| path.to_string_lossy().into_owned()))
            })
        });
        let exporter = Arc::new(
            AudioExporter::new(Arc::clone(&deps.audio_files), move |name: &str| {
                picker(name)
            })
            .with_finalizer(Arc::clone(&finalizer)),
        );
        let probe_duration: ProbeDuration =
            probe_duration.unwrap_or_else(|| Arc::new(probe_media_duration));
        // Adopt the persisted output-device choice and let the global
        // settings panel drive this engine live. The native engine is the
        // only one with device support.
        if let Some(g) = engine.graph() {
            deps.app_settings.attach_engine(Arc::clone(g));
        }
        let transport = engine.shared();
        let graph = engine.graph().cloned();
        let playback = PlaybackController::new(Arc::clone(&transport));
        let mixer = MixerController::new(engine.clone());
        let analysis = AnalysisCache::with_options(
            Arc::clone(&deps.spectrograms),
            Arc::clone(&monitor),
            graph.clone(),
            AnalysisCacheOptions {
                practice_id: practice_id.clone(),
                ..analysis_options
            },
        );
        recording_options.mic = mic.or(recording_options.mic);
        recording_options.analyze = Some(Arc::clone(&analyze));
        let settings: Arc<dyn RecordingSettings> = recording_settings
            .unwrap_or_else(|| Arc::clone(&deps.app_settings) as Arc<dyn RecordingSettings>);
        let recording = RecordingController::with_options(
            Arc::clone(&transport),
            graph,
            Arc::clone(&deps.audio_files),
            settings,
            practice_id.clone(),
            Arc::clone(&finalizer),
            recording_options,
        );
        let versions = InterpretationsController::new(transport, Arc::clone(&deps.audio_files));
        let c = Core {
            repository: deps.repository,
            technique_repository: deps.technique_repository,
            audio_files: deps.audio_files,
            edits,
            separation: deps.separation,
            app_settings: deps.app_settings,
            exporter,
            probe_duration,
            analyze,
            finalizer,
            engine,
            monitor,
            note_owners,
            practice_id,
            revision: 0,
            disposed: false,
            out: Vec::new(),
            next_id: 0,
            gate: BusyGate::new(),
            gate_landing: None,
            gate_hold: None,
            deleted: false,
            gate_unlisted: false,
            practice: None,
            persisted: None,
            row_base: None,
            drawn: HashMap::new(),
            base_hashes: IndexMap::new(),
            load_running: false,
            load_error: None,
            lyrics_unread: false,
            missed_remote: false,
            saving: false,
            reload_epoch: 0,
            catching_up: false,
            catch_up: None,
            separation_progress: None,
            separation_cell: None,
            separation_available: false,
            separation_committing: false,
            separation_cancelled: false,
            selected_track_id: None,
            selection_fell: false,
            selected_clip_id: None,
            selected_bus_id: None,
            user_selections: 0,
            backing_detour: None,
            selection_before_empty_take: None,
            lyrics_open: true,
            inspector_open: true,
            right_tab: RightTab::Lyrics,
            lyrics_mode: LyricsMode::Read,
            lyrics_edit_session: 0,
            lyrics_draft: None,
            lyrics_focus: false,
            sync_index: Cell::new(0),
            sync_words: RefCell::new(None),
            unsaved_from: None,
            reverts: 0,
            moving_live: HashSet::new(),
            clip_riders: None,
            clip_owners: ClipOwners::default(),
            moved_marks: HashMap::new(),
            moved_takes: HashMap::new(),
            save_queue: VecDeque::new(),
            running_save: None,
            save_kick: false,
            pending: HashMap::new(),
        };
        let mut vm = SongPracticeDetailViewModel {
            c,
            playback,
            mixer,
            analysis,
            recording,
            versions,
            view_kept: None,
            missing_told: HashSet::new(),
            files: files::SongFiles::default(),
        };
        vm.start_load();
        // Probe the separation engine once so the UI can hide "Separate"
        // when no engine is present (e.g. the dev sidecar isn't installed).
        let separation = Arc::clone(&vm.c.separation);
        vm.c.job(JobKind::Probe, persist::Pending::Probe, move || {
            jobs::Output::Available(separation.is_available())
        });
        let effects = vm.finish();
        (vm, effects)
    }

    // --- The arrange's view, kept between openings -----------------------------

    /// The arrange's view as it is: which takes are folded out (in order)
    /// and the lanes each shows, the loop with its region, the track or bus
    /// selected and the right panel's tab. Not the timeline's length: an
    /// opening lays the practice out on what it holds
    /// ([`Core::open_timeline`]). The kept document
    /// (`NoteOwnerStore::keep_view`): `{"expanded": [<take id>], "lanes":
    /// {<take id>: [<lane>]}, "loop": {"on", "start", "end", "follows"},
    /// "selected": <track or bus id, or null>, "tab": "lyrics" | "notes" |
    /// "techniques", "lyricsUnread": <said that they can't be read>}`. A
    /// "timeline" an earlier build kept is passed over.
    fn view_state(&self) -> serde_json::Map<String, serde_json::Value> {
        use serde_json::{json, Map, Value};
        let (expanded, lanes) = self.analysis.fold_out();
        let mut by_take = Map::new();
        for (id, set) in lanes {
            let names: Vec<Value> = set.iter().map(|l| Value::from(lane_key(*l))).collect();
            by_take.insert(id.clone(), Value::Array(names));
        }
        let (on, start, end, follows) = self.playback.loop_state();
        let Value::Object(doc) = json!({
            "expanded": expanded,
            "lanes": by_take,
            "loop": {"on": on, "start": start, "end": end, "follows": follows},
            // A bus selected is kept as a take or the backing is: it
            // reopened on the backing. A lane the selection fell to is not:
            // the opening's falls again, and REC still makes a take.
            "selected": self.c.selected_bus_id.as_deref().or(self.c.picked_track_id()),
            // The right panel's tab: it reopened on Lyrics.
            "tab": right_tab_key(self.c.right_tab),
            // So that it is said at one opening, not at each.
            "lyricsUnread": self.c.lyrics_unread,
        }) else {
            unreachable!("an object")
        };
        doc
    }

    /// Restores the arrange's view from `doc`, as kept when the practice was
    /// last left, against the practice as read: takes no longer there, a
    /// lane this build does not know, a loop past the audio and a selected
    /// track the arrange no longer shows are left out or held to it, and
    /// anything unreadable keeps the defaults.
    pub(super) fn restore_view_state(
        &mut self,
        doc: Option<&serde_json::Map<String, serde_json::Value>>,
    ) {
        if self.c.disposed || self.c.practice.is_none() {
            return;
        }
        if let Some(doc) = doc {
            let ids = |v: Option<&serde_json::Value>| -> Vec<String> {
                v.and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|id| id.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default()
            };
            let expanded = ids(doc.get("expanded"));
            let lanes: HashMap<String, BTreeSet<AnalysisLane>> = doc
                .get("lanes")
                .and_then(|v| v.as_object())
                .map(|by_take| {
                    by_take
                        .iter()
                        .map(|(id, names)| {
                            let set = ids(Some(names))
                                .iter()
                                .filter_map(|n| lane_of_key(n))
                                .collect();
                            (id.clone(), set)
                        })
                        .collect()
                })
                .unwrap_or_default();
            self.analysis_call(|a, h| a.restore_fold_out(expanded, lanes, h));
            if let Some(l) = doc.get("loop").and_then(|v| v.as_object()) {
                let flag = |k: &str| l.get(k).and_then(|v| v.as_bool());
                let ms = |k: &str| l.get(k).and_then(|v| v.as_i64());
                if let (Some(on), Some(start), Some(end), Some(follows)) =
                    (flag("on"), ms("start"), ms("end"), flag("follows"))
                {
                    let host = PlaybackView {
                        c: &mut self.c,
                        recording: &self.recording,
                        original: self.mixer.play_reference(),
                    };
                    self.playback.restore_loop(&host, on, start, end, follows);
                }
            }
            if let Some(id) = doc.get("selected").and_then(|v| v.as_str()) {
                self.restore_kept_selection(id);
            }
            if let Some(tab) = doc
                .get("tab")
                .and_then(|v| v.as_str())
                .and_then(right_tab_of_key)
            {
                self.set_right_tab(tab);
            }
        }
        let now = self.view_state();
        let told = doc.and_then(|d| d.get("lyricsUnread")?.as_bool()) == Some(true);
        if told != self.c.lyrics_unread {
            if self.c.lyrics_unread {
                self.c.toast(LYRICS_UNREAD);
            }
            self.c
                .note_owners
                .keep_view(&self.c.practice_id, now.clone());
        }
        self.view_kept = Some(now);
    }

    /// Selects `track_id`, the track (or bus) selected when the practice was
    /// last left, if the arrange still shows it; else the opening's
    /// selection stays. It opened on the backing every time, the dock and
    /// the right panel saying the backing has no voice analysis, so the
    /// take had to be selected again on every visit.
    fn restore_kept_selection(&mut self, track_id: &str) {
        if self.c.selected_bus_id.is_some() || self.c.picked_track_id() == Some(track_id) {
            return;
        }
        // A bus the practice still holds is selected again, as a take is.
        let bus = self
            .c
            .practice
            .as_deref()
            .and_then(|p| p.bus_by_id(Some(track_id)));
        if bus.is_some() {
            self.c.selected_bus_id = Some(track_id.to_string());
            self.c.selected_track_id = None;
            self.c.selected_clip_id = None;
            self.c.notify();
            return;
        }
        let opening = (
            self.c.selected_track_id.replace(track_id.to_string()),
            self.c.selected_clip_id.take(),
            std::mem::take(&mut self.c.selection_fell),
        );
        // Kept only on a lane that exists and is on screen.
        let play_reference = self.mixer.play_reference();
        self.c.ensure_selection(play_reference);
        if self.c.selected_track_id.as_deref() != Some(track_id) {
            (
                self.c.selected_track_id,
                self.c.selected_clip_id,
                self.c.selection_fell,
            ) = opening;
            return;
        }
        self.c.notify();
        if self.shows_selected_analysis() {
            self.ensure_selected_spectrogram();
        }
    }

    /// Keeps the arrange's view for the next opening when it changed since
    /// it was last kept (written a moment later, off the UI thread). Nothing
    /// before the opening restored it, nor once the page is gone.
    pub fn keep_view_state(&mut self) {
        if self.c.disposed || self.view_kept.is_none() {
            return;
        }
        let now = self.view_state();
        if self.view_kept.as_ref() != Some(&now) {
            self.c
                .note_owners
                .keep_view(&self.c.practice_id, now.clone());
            self.view_kept = Some(now);
        }
    }

    /// The effects gathered so far.
    /// The effects gathered so far, once the save a call queued with none
    /// running has started: Dart chained it on a completed tail, so its body
    /// ran as a microtask — after the call that queued it, reading the model
    /// as that call left it.
    fn finish(&mut self) -> Vec<Effect> {
        self.catch_up_on_files();
        while std::mem::take(&mut self.c.save_kick) {
            if self.c.running_save.is_none() {
                self.start_next_save();
            }
        }
        // The timeline may have shrunk under a zoom's span (a delete, the
        // end of a take run past it): a span over all of it is fit-all.
        let host = PlaybackView {
            c: &self.c,
            recording: &self.recording,
            original: self.mixer.play_reference(),
        };
        self.playback.fit_if_whole(&host);
        std::mem::take(&mut self.c.out)
    }

    fn next_call(&mut self) -> Call {
        Call(self.c.id())
    }

    fn started(&mut self, call: Call) -> Started {
        Started {
            call,
            effects: self.finish(),
        }
    }

    // --- Notifications and state ------------------------------------------------

    /// Bumped on every notification of the view model and of each of its
    /// controllers (Dart chained theirs into its own); the views compare it
    /// between builds. Never moves after [`SongPracticeDetailViewModel::dispose`].
    pub fn revision(&self) -> u64 {
        self.c
            .revision
            .wrapping_add(self.playback.revision())
            .wrapping_add(self.mixer.revision())
            .wrapping_add(self.analysis.revision())
            .wrapping_add(self.recording.revision())
            .wrapping_add(self.versions.revision())
    }

    pub fn practice_id(&self) -> &str {
        &self.c.practice_id
    }

    pub fn practice(&self) -> Option<&SongPractice> {
        self.c.practice.as_deref()
    }

    /// The global audio settings (devices, record/monitor gains) — used by
    /// the mixer's mic strip.
    pub fn app_settings(&self) -> &Arc<AppSettingsService> {
        &self.c.app_settings
    }

    pub fn monitor(&self) -> &MonitorService {
        &self.c.monitor
    }

    /// Whether the load (Dart's `load.running`) is still in flight.
    pub fn load_running(&self) -> bool {
        self.c.load_running
    }

    /// Why the load failed, once it has (Dart's `load.error`):
    /// [`SETTINGS_UNREAD`], or what the store says of it.
    pub fn load_error(&self) -> Option<&str> {
        self.c.load_error.as_deref()
    }

    /// The one busy/error latch (spinner + structural-edit mutex).
    pub fn busy(&self) -> bool {
        self.c.gate.busy()
    }

    pub fn error_message(&self) -> Option<&str> {
        self.c.gate.error_message()
    }

    /// 0..1 while a stem separation runs; `None` when idle. Drives a
    /// progress bar — separation can take minutes, unlike the ~1s import
    /// busy spinner.
    pub fn separation_progress(&self) -> Option<f64> {
        self.c.separation_progress
    }

    pub fn is_separating(&self) -> bool {
        self.c.separation_progress.is_some()
    }

    /// Whether the separation engine is usable; gates the "Separate" action.
    pub fn separation_available(&self) -> bool {
        self.c.separation_available
    }

    /// Whether Cancel can still stop the separation.
    pub fn can_cancel_separation(&self) -> bool {
        self.is_separating() && !self.c.separation_committing
    }

    /// Whether closing the page would stop a separation, which is asked about
    /// first: not one the user has cancelled, nor one whose backing is being
    /// saved, which the close waits for.
    pub fn separation_to_lose(&self) -> bool {
        self.can_cancel_separation() && !self.c.separation_cancelled
    }

    /// True while this screen shows the practice but waits for a save of an
    /// earlier screen on it to land. Takes no edits meanwhile: the screen
    /// dims its workspace, and the busy gate refuses recording, imports and
    /// structural edits.
    pub fn catching_up(&self) -> bool {
        self.c.catching_up
    }

    /// How far the files are that an earlier screen on this practice is still
    /// importing, while this one waits for them.
    pub fn imports_ahead(&self) -> Option<Importing> {
        self.c.catch_up.as_ref().and_then(|cu| cu.imports)
    }

    /// Stops those imports after the file they are on, which is still saved.
    pub fn stop_imports_ahead(&mut self) {
        if let Some(cu) = self.c.catch_up.as_mut() {
            self.c.finalizer.stop_imports(&self.c.practice_id);
            cu.imports = self.c.finalizer.importing(&self.c.practice_id);
        }
    }

    /// Whether anything started here is still in flight: a job not answered
    /// yet, a save queued or running, a guarded edit, a stopped take
    /// landing. The page keeps the view model (and runs its effects) until
    /// this reads false.
    pub fn has_work_in_flight(&self) -> bool {
        !self.c.pending.is_empty()
            || self.c.running_save.is_some()
            || !self.c.save_queue.is_empty()
            || self.c.save_kick
            || self.c.gate.busy()
            || self.recording.is_stopping()
            || self.recording.is_start_in_flight()
    }

    // --- The controllers --------------------------------------------------------

    pub fn playback(&self) -> &PlaybackController {
        &self.playback
    }

    pub fn mixer(&self) -> &MixerController {
        &self.mixer
    }

    pub fn analysis(&self) -> &AnalysisCache {
        &self.analysis
    }

    pub fn recording(&self) -> &RecordingController {
        &self.recording
    }

    pub fn versions(&self) -> &InterpretationsController {
        &self.versions
    }

    fn record_target(&mut self) -> Option<String> {
        if !self.recording.is_recording() {
            return None;
        }
        let host = RecordingView {
            c: &mut self.c,
            position: self.playback.position(),
            live_monitor: self.analysis.live_monitor(),
        };
        self.recording.record_target_id(&host)
    }

    /// Reads the transport through its host.
    pub fn with_playback<R>(
        &self,
        f: impl FnOnce(&PlaybackController, &dyn PlaybackHost) -> R,
    ) -> R {
        let host = PlaybackView {
            c: &self.c,
            recording: &self.recording,
            original: self.mixer.play_reference(),
        };
        f(&self.playback, &host)
    }

    /// The Play button and Space ([`PlaybackController::toggle_play`]), which
    /// say what can't be heard as playback starts.
    #[must_use]
    pub fn toggle_play(&mut self) -> Vec<Effect> {
        let played = self.c.engine.transport().is_playing();
        let mut host = PlaybackView {
            c: &mut self.c,
            recording: &self.recording,
            original: self.mixer.play_reference(),
        };
        self.playback.toggle_play(&mut host);
        if !played && self.c.engine.transport().is_playing() {
            self.tell_missing_audio(0);
            self.look();
        }
        self.finish()
    }

    /// [`SongPracticeDetailViewModel::tell_missing_audio`] of what is heard
    /// now, if the song is playing: the mix was changed, or its files were
    /// looked at.
    fn tell_missing_as_it_plays(&mut self) {
        if !self.c.engine.transport().is_playing() {
            return;
        }
        // A take plays along from where it began, and once.
        let from_ms = match self.recording.is_recording() {
            true => self.recording.recording_start_ms(),
            false => 0,
        };
        self.tell_missing_audio(from_ms);
    }

    /// Says which of the lanes heard past [from_ms] are silent as their audio
    /// file is missing, each once: the playhead ran along their waveforms,
    /// and nothing told why there was no sound. It hides nothing else that is
    /// said as playback or a take starts.
    fn tell_missing_audio(&mut self, from_ms: i64) {
        let is_missing = |path: &str| self.files.is_missing(path);
        let mut lanes = self.with_mixer(|m, h| m.lanes_without_audio(h, from_ms, is_missing));
        lanes.retain(|(t, _)| self.missing_told.insert(t.id.clone()));
        if lanes.is_empty() {
            return;
        }
        let said = lanes.iter().map(|(t, _)| match t.kind {
            AudioTrackKind::Accompaniment => "the backing track".to_string(),
            AudioTrackKind::Reference => "the original".to_string(),
            AudioTrackKind::Vocal => format!("the take \u{201c}{}\u{201d}", t.display_name),
        });
        let said = first_few(&said.collect::<Vec<_>>(), lanes.len());
        let (files, one) = files_named(&said, lanes.iter().map(|(_, n)| n).sum(), false);
        let are = if one { "is" } else { "are" };
        let text = format!("{files} {are} missing.");
        self.c.out.push(Effect::ToastAfter(text));
    }

    /// Reads the mixer through its host.
    pub fn with_mixer<R>(&self, f: impl FnOnce(&MixerController, &dyn MixerHost) -> R) -> R {
        // The frozen record target is all the mixer reads of it, and only
        // while a take records.
        let target = if self.recording.is_recording() {
            self.recording.record_target_id(&ReadRecordingHost(&self.c))
        } else {
            None
        };
        let host = MixerView {
            c: &self.c,
            recording: &self.recording,
            target,
            position: self.playback.position(),
        };
        f(&self.mixer, &host)
    }

    /// Reads the analysis cache through its host.
    pub fn with_analysis<R>(&self, f: impl FnOnce(&AnalysisCache, &dyn AnalysisHost) -> R) -> R {
        let host = AnalysisView {
            c: &self.c,
            playback: &self.playback,
            recording: &self.recording,
        };
        f(&self.analysis, &host)
    }

    /// The take REC will record into (the recording controller's
    /// `recordTargetId`).
    pub fn record_target_id(&self) -> Option<String> {
        self.recording.record_target_id(&ReadRecordingHost(&self.c))
    }

    /// Runs a transport action.
    #[must_use]
    pub fn playback_do(
        &mut self,
        f: impl FnOnce(&mut PlaybackController, &mut dyn PlaybackHost),
    ) -> Vec<Effect> {
        let mut host = PlaybackView {
            c: &mut self.c,
            recording: &self.recording,
            original: self.mixer.play_reference(),
        };
        f(&mut self.playback, &mut host);
        self.finish()
    }

    /// Runs a mixer action; the save it asks for joins the save chain. Not
    /// for the backing A/B switch: that is
    /// [`SongPracticeDetailViewModel::set_play_reference`].
    #[must_use]
    pub fn mixer_do<O: MixerOutcome>(
        &mut self,
        f: impl FnOnce(&mut MixerController, &mut dyn MixerHost) -> O,
    ) -> Vec<Effect> {
        let save = self.mixer_call(f).save_request();
        if save.is_some() {
            self.save(SaveThen::Nothing);
        }
        // Unmuted, or soloed, a lane can be one that has no file to be heard.
        self.tell_missing_as_it_plays();
        self.finish()
    }

    fn mixer_call<R>(
        &mut self,
        f: impl FnOnce(&mut MixerController, &mut dyn MixerHost) -> R,
    ) -> R {
        let target = self.record_target();
        let mut host = MixerView {
            c: &mut self.c,
            recording: &self.recording,
            target,
            position: self.playback.position(),
        };
        f(&mut self.mixer, &mut host)
    }

    /// Runs an analysis action.
    #[must_use]
    pub fn analysis_do<O: AnalysisOutcome>(
        &mut self,
        f: impl FnOnce(&mut AnalysisCache, &dyn AnalysisHost) -> O,
    ) -> Vec<Effect> {
        self.analysis_call(|a, h| f(a, h).effects());
        self.finish()
    }

    /// The selection or the lanes folded out may have changed: the analyses
    /// no view shows any more stop.
    pub fn follow_analysis(&mut self) {
        self.analysis_call(|a, h| {
            a.follow(h);
            Vec::new()
        });
    }

    fn analysis_call(
        &mut self,
        f: impl FnOnce(&mut AnalysisCache, &dyn AnalysisHost) -> Vec<AnalysisEffect>,
    ) {
        let host = AnalysisView {
            c: &self.c,
            playback: &self.playback,
            recording: &self.recording,
        };
        let effects = f(&mut self.analysis, &host);
        self.c.push_analysis(effects);
        if self.analysis.take_file_change() {
            self.look();
        }
    }

    /// Runs a recording action (REC, the input monitor toggle, ...).
    #[must_use]
    pub fn recording_do(
        &mut self,
        f: impl FnOnce(&mut RecordingController, &mut dyn RecordingHost) -> Vec<RecordingEffect>,
    ) -> Vec<Effect> {
        let took = take_in_flight(&self.recording);
        self.recording_call(f);
        if !took && take_in_flight(&self.recording) {
            self.look();
        }
        self.finish()
    }

    fn recording_call(
        &mut self,
        f: impl FnOnce(&mut RecordingController, &mut dyn RecordingHost) -> Vec<RecordingEffect>,
    ) {
        let mut host = RecordingView {
            c: &mut self.c,
            position: self.playback.position(),
            live_monitor: self.analysis.live_monitor(),
        };
        let effects = f(&mut self.recording, &mut host);
        self.c.sync_gate_landing();
        self.apply_recording(effects);
    }

    /// Runs an interpretations action (switch, create, rename, delete).
    #[must_use]
    pub fn versions_do(
        &mut self,
        f: impl FnOnce(
            &mut InterpretationsController,
            &mut dyn InterpretationsHost,
        ) -> Vec<InterpretationsEffect>,
    ) -> Vec<Effect> {
        self.versions_apply(f);
        self.finish()
    }

    fn versions_call<R>(
        &mut self,
        f: impl FnOnce(&mut InterpretationsController, &mut dyn InterpretationsHost) -> R,
    ) -> R {
        let play_reference = self.mixer.play_reference();
        let mut host = VersionsView {
            c: &mut self.c,
            analysis: &mut self.analysis,
            playback: &self.playback,
            recording: &self.recording,
            play_reference,
        };
        let r = f(&mut self.versions, &mut host);
        self.c.sync_gate_landing();
        r
    }

    fn versions_apply(
        &mut self,
        f: impl FnOnce(
            &mut InterpretationsController,
            &mut dyn InterpretationsHost,
        ) -> Vec<InterpretationsEffect>,
    ) {
        let played = self.c.engine.transport().is_playing();
        let effects = self.versions_call(f);
        self.apply_versions(effects);
        // A switch made while the song plays goes on with the takes of the
        // interpretation switched to.
        if !played && self.c.engine.transport().is_playing() {
            self.tell_missing_audio(0);
        }
    }

    /// Applies the recording controller's effects in order (see its module
    /// doc): the sibling calls in place, the rest as work.
    fn apply_recording(&mut self, effects: Vec<RecordingEffect>) {
        for effect in effects {
            match effect {
                RecordingEffect::StopLiveView => {
                    self.analysis_call(|a, h| a.set_live_monitor(false, h));
                }
                RecordingEffect::Start(job) => self.c.out.push(Effect::StartRecording(job)),
                RecordingEffect::CreateEmptyTake(op) => {
                    self.create_empty_vocal_take(edits::EmptyTakeFor::Recording(op));
                }
                RecordingEffect::DiscardEmptyTake(op, id) => self.discard_empty_take(op, id),
                RecordingEffect::Resync(op) => {
                    self.resync(persist::ResyncThen::Recording(op));
                }
                RecordingEffect::SetRecordingPosition(at) => {
                    let host = PlaybackView {
                        c: &self.c,
                        recording: &self.recording,
                        original: self.mixer.play_reference(),
                    };
                    self.playback.set_recording_position(&host, at);
                }
                RecordingEffect::EnsureLoopRange => self.ensure_loop_range(),
                RecordingEffect::Run(job) => self.c.out.push(Effect::RecordingWork(job)),
                RecordingEffect::Finalize(op, run) => {
                    self.c.out.push(Effect::FinalizeTake(op, run));
                }
                RecordingEffect::RetryFinalize { op, after } => {
                    self.c.out.push(Effect::FinalizeRetry { op, after });
                }
                RecordingEffect::Save(op) => self.save(SaveThen::Recording(op)),
                RecordingEffect::TrackAudioChanged(id) => {
                    self.analysis_call(|a, h| a.on_track_audio_changed(&id, h));
                }
                RecordingEffect::GateError(e) => {
                    let friendly = match e {
                        // The finalize's only failure is its analysis, whose
                        // message is the user's to read.
                        ActionError::Failed(message) => message,
                        ActionError::Panicked(_) => jobs::SOMETHING_WENT_WRONG.to_string(),
                    };
                    self.c.failed(&friendly);
                }
                RecordingEffect::RequestMicPermission => {
                    self.c.out.push(Effect::MonitorMicPermission);
                }
                RecordingEffect::Leave => self.c.out.push(Effect::Leave),
            }
        }
        self.c.sync_gate_landing();
    }

    /// Applies the interpretations controller's effects in order.
    fn apply_versions(&mut self, effects: Vec<InterpretationsEffect>) {
        for effect in effects {
            match effect {
                InterpretationsEffect::Resync(op) => self.resync(persist::ResyncThen::Versions(op)),
                InterpretationsEffect::Save(op) => self.save(SaveThen::Versions(op)),
                InterpretationsEffect::EnsureSelectedAnalysis => {
                    self.analysis_call(|a, h| a.ensure_selected_spectrogram(h));
                }
                InterpretationsEffect::FitTimeline => self.fit_timeline_after_delete(),
                InterpretationsEffect::CleanUp(op, run) => {
                    self.c.out.push(Effect::InterpretationsCleanUp(op, run));
                }
            }
        }
    }

    fn ensure_loop_range(&mut self) {
        let host = PlaybackView {
            c: &mut self.c,
            recording: &self.recording,
            original: self.mixer.play_reference(),
        };
        self.playback.ensure_loop_range(&host);
    }

    /// Whether the dock or the left inspector shows the selected take's
    /// analysis (they only compute when asked).
    fn shows_selected_analysis(&self) -> bool {
        (self.analysis.dock_open() && self.analysis.dock_shows_take()) || self.c.inspector_open
    }

    fn ensure_selected_spectrogram(&mut self) {
        self.analysis_call(|a, h| a.ensure_selected_spectrogram(h));
    }

    /// [`Core::ensure_selection`], fetching the newly selected take's
    /// analysis when the dock or the inspector shows it (as `select_track`
    /// does): a take deleted from under the selection left an open dock
    /// blank on its replacement.
    fn ensure_selection_analyzed(&mut self) {
        let play_reference = self.mixer.play_reference();
        if self.c.ensure_selection(play_reference) && self.shows_selected_analysis() {
            self.ensure_selected_spectrogram();
        }
    }

    /// Drops `path`'s analysis once no lane plays it any more. Two lanes over
    /// identical bytes share one pooled path, so deleting, splitting or
    /// merging one of them evicted the other's analysis too — and disowned a
    /// compute still in flight for it, leaving that lane's dock with nothing
    /// to show until it was selected again. Its bytes are unchanged, so it
    /// stays valid.
    fn evict_unused(&mut self, path: &str) {
        if self.c.holds_audio(path) {
            return;
        }
        self.analysis.evict_analysis(path, false);
    }

    // --- Answers --------------------------------------------------------------------

    /// An analysis job's result.
    #[must_use]
    pub fn analysis_job_done(&mut self, done: analysis_cache::JobDone) -> Vec<Effect> {
        self.analysis_call(|a, h| a.job_done(done, h));
        self.finish()
    }

    /// The live view's microphone permission answer.
    #[must_use]
    pub fn analysis_mic_permission_answered(&mut self, granted: bool) -> Vec<Effect> {
        self.analysis_call(|a, h| a.mic_permission_answered(granted, h));
        self.finish()
    }

    /// The lane-heal retry's timer fired.
    pub fn lane_heal_retry_due(&mut self) {
        self.analysis.lane_heal_retry_due();
    }

    /// A start reached its take setup (on the UI thread).
    #[must_use]
    pub fn take_setup(&mut self, request: TakeSetupRequest) -> Vec<Effect> {
        self.recording_call(|r, h| r.take_setup(request, h));
        self.finish()
    }

    /// The mic's start came back.
    #[must_use]
    pub fn start_done(&mut self, done: StartDone) -> Vec<Effect> {
        self.recording_call(|r, h| r.start_done(done, h));
        self.finish()
    }

    /// A recording file job ran.
    #[must_use]
    pub fn recording_job_done(&mut self, done: recording_controller::JobDone) -> Vec<Effect> {
        self.recording_call(|r, h| r.job_done(done, h));
        self.finish()
    }

    /// The finalize's guarded read of the take landed.
    #[must_use]
    pub fn finalize_ran(&mut self, op: RecordingOp, outcome: BusyOutcome<String>) -> Vec<Effect> {
        self.recording_call(|r, h| r.finalize_ran(op, outcome, h));
        self.finish()
    }

    /// The finalize's wait for the busy gate is over.
    #[must_use]
    pub fn finalize_retry_due(&mut self, op: RecordingOp) -> Vec<Effect> {
        self.recording_call(|r, h| r.finalize_retry_due(op, h));
        self.finish()
    }

    /// The input monitor's microphone permission answer.
    #[must_use]
    pub fn monitor_permission_answered(&mut self, granted: bool) -> Vec<Effect> {
        self.recording_call(|r, h| r.monitor_permission_answered(granted, h));
        self.finish()
    }

    /// An interpretation delete's guarded clean-up landed: the gate is handed
    /// back, its error said.
    #[must_use]
    pub fn interpretations_cleaned_up(
        &mut self,
        op: VersionsOp,
        outcome: BusyOutcome<String>,
    ) -> Vec<Effect> {
        let error = self.versions_call(|v, h| v.cleaned_up(op, outcome, h));
        self.c.notify();
        // The clean-up's failures are file system errors, which Dart's
        // `_friendlyError` said as "Something went wrong.".
        if error.is_some() {
            self.c.toast(jobs::SOMETHING_WENT_WRONG);
        }
        self.finish()
    }

    // --- Ticks ---------------------------------------------------------------------

    /// Delivers the engine's position and playing events (every frame).
    pub fn drain_engine_events(&mut self) -> bool {
        let host = PlaybackView {
            c: &self.c,
            recording: &self.recording,
            original: self.mixer.play_reference(),
        };
        self.playback.drain_engine_events(&host)
    }

    /// The live view's 30 ms capture pump.
    pub fn pump_capture(&mut self) {
        self.analysis.pump_capture();
    }

    /// The mic's level tick, while a take is armed.
    #[must_use]
    pub fn mic_tick(&mut self) -> Vec<Effect> {
        let effects = self.recording.mic_tick();
        self.apply_recording(effects);
        self.finish()
    }

    /// The 50 ms monitor meter.
    pub fn monitor_meter_tick(&mut self) {
        self.recording.monitor_meter_tick();
    }

    /// The 1 s device watch.
    #[must_use]
    pub fn device_watch_tick(&mut self) -> Vec<Effect> {
        self.recording_call(|r, h| r.device_watch_tick(h));
        // What a take is sung to can't be heard: said here, in its first
        // second, and not as it starts, as what this tick has to say of the
        // devices the microphone's opening changed would hide it.
        if self.recording.plays_along() {
            self.tell_missing_audio(self.recording.recording_start_ms());
        }
        self.finish()
    }

    /// Lets the screen know when a quit asks something of the recording
    /// (see [`RecordingController::set_quit_waker`]).
    pub fn set_quit_waker(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.recording.set_quit_waker(wake);
    }

    /// Serves a quit's requests (see
    /// [`RecordingController::serve_quit_requests`]).
    #[must_use]
    pub fn serve_quit_requests(&mut self) -> Vec<Effect> {
        let effects = self.recording.serve_quit_requests();
        self.apply_recording(effects);
        self.finish()
    }

    /// Takes in a running separation's progress (Dart's `onProgress`).
    pub fn separation_progress_tick(&mut self) {
        if self.c.separation_progress.is_none() {
            return;
        }
        if let Some(v) = self.c.separation_cell.as_ref().and_then(|cell| cell.take()) {
            self.c.separation_progress = Some(v);
            self.c.notify();
        }
    }

    // --- Selection ------------------------------------------------------------------

    pub fn selected_track_id(&self) -> Option<&str> {
        self.c.selected_track_id.as_deref()
    }

    /// The selected lane, where the user picked it (or it holds what they
    /// last recorded, made or imported): the one REC records into, if a take.
    pub fn picked_track_id(&self) -> Option<&str> {
        self.c.picked_track_id()
    }

    pub fn selected_clip_id(&self) -> Option<&str> {
        self.c.selected_clip_id.as_deref()
    }

    pub fn selected_bus_id(&self) -> Option<&str> {
        self.c.selected_bus_id.as_deref()
    }

    pub fn selected_bus(&self) -> Option<&Arc<FxBus>> {
        self.c
            .practice
            .as_deref()?
            .bus_by_id(self.c.selected_bus_id.as_deref())
    }

    pub fn selected_track(&self) -> Option<Arc<AudioTrack>> {
        self.c.selected_track()
    }

    pub fn track_by_id(&self, track_id: &str) -> Option<Arc<AudioTrack>> {
        self.c.track_by_id(track_id)
    }

    fn user_selected(&mut self) {
        self.c.user_selections += 1;
        // A choice of their own ends a backing-lane detour (see
        // set_play_reference).
        self.c.backing_detour = None;
    }

    #[must_use]
    pub fn select_track(&mut self, track_id: &str) -> Vec<Effect> {
        self.select_track_inner(track_id);
        self.finish()
    }

    fn select_track_inner(&mut self, track_id: &str) {
        self.user_selected();
        if self.c.picked_track_id() == Some(track_id)
            && self.c.selected_clip_id.is_none()
            && self.c.selected_bus_id.is_none()
        {
            return;
        }
        self.c.selected_track_id = Some(track_id.to_string());
        self.c.selection_fell = false;
        self.c.selected_clip_id = None;
        self.c.selected_bus_id = None;
        self.c.notify();
        // The dock and the left inspector both read the selected take's
        // analysis.
        if self.shows_selected_analysis() {
            self.ensure_selected_spectrogram();
        }
    }

    /// Selects a specific clip (and its lane), so per-clip actions target it.
    #[must_use]
    pub fn select_clip(&mut self, track_id: &str, clip_id: &str) -> Vec<Effect> {
        self.user_selected();
        if self.c.picked_track_id() == Some(track_id)
            && self.c.selected_clip_id.as_deref() == Some(clip_id)
            && self.c.selected_bus_id.is_none()
        {
            return self.finish();
        }
        self.c.selected_track_id = Some(track_id.to_string());
        self.c.selection_fell = false;
        self.c.selected_clip_id = Some(clip_id.to_string());
        self.c.selected_bus_id = None;
        self.c.notify();
        if self.shows_selected_analysis() {
            self.ensure_selected_spectrogram();
        }
        self.finish()
    }

    /// Selecting a bus takes over the inspector FX panel; selecting a track
    /// clears it.
    pub fn select_bus(&mut self, bus_id: Option<&str>) {
        self.user_selected();
        if self.c.selected_bus_id.as_deref() == bus_id {
            return;
        }
        self.c.selected_bus_id = bus_id.map(str::to_string);
        // Bus and track selection are mutually exclusive (the inspector owns
        // one or the other) — selecting a bus must clear the track/clip
        // selection, or two lanes highlight at once. create_bus/duplicate_bus
        // already do this.
        if bus_id.is_some() {
            self.c.selected_track_id = None;
            self.c.selected_clip_id = None;
        }
        self.c.notify();
    }

    /// Notes pinned to the currently selected track, sorted by time.
    pub fn selected_track_notes(&self) -> Vec<PracticeNote> {
        let Some(track) = self.selected_track() else {
            return Vec::new();
        };
        let mut notes = track.notes.clone();
        notes.sort_by_key(|n| n.position_ms);
        notes
    }

    /// The selected take's technique markers, sorted by position — for the
    /// right panel's Techniques tab.
    pub fn selected_track_techniques(&self) -> Vec<TechniqueMarker> {
        let Some(track) = self.selected_track() else {
            return Vec::new();
        };
        let mut markers = track.technique_markers.clone();
        markers.sort_by_key(|m| m.position_ms);
        markers
    }

    /// All notes across every track, with their owning track, sorted by time.
    pub fn all_notes(&self) -> Vec<NoteEntry> {
        let mut out = Vec::new();
        self.each_shown_track(|t| {
            out.extend(t.notes.iter().map(|n| NoteEntry {
                track_id: t.id.clone(),
                track_name: t.display_name.clone(),
                note: n.clone(),
            }));
        });
        out.sort_by_key(|e| e.note.position_ms);
        out
    }

    /// All technique markers across every track, as [`Self::all_notes`].
    pub fn all_techniques(&self) -> Vec<TechniqueEntry> {
        let mut out = Vec::new();
        self.each_shown_track(|t| {
            out.extend(t.technique_markers.iter().map(|m| TechniqueEntry {
                track_id: t.id.clone(),
                track_name: t.display_name.clone(),
                marker: m.clone(),
            }));
        });
        out.sort_by_key(|e| e.marker.position_ms);
        out
    }

    /// `each` of the song's tracks whose marks the right panel lists with no
    /// take selected.
    fn each_shown_track(&self, mut each: impl FnMut(&AudioTrack)) {
        let Some(practice) = self.c.practice.as_deref() else {
            return;
        };
        if let Some(acc) = &practice.accompaniment {
            each(acc);
        }
        // The reference lane too: update_track routes note updates to it, so
        // reference notes (e.g. arriving via sync) must show up here —
        // mirroring SongPractice::note_count / active_note_count.
        if let Some(r) = &practice.reference {
            each(r);
        }
        for v in practice.active_vocal_tracks() {
            each(&v);
        }
    }

    /// Switches the backing lane between the accompaniment and the original
    /// (see [`MixerController::set_play_reference`]), keeping a selection on
    /// that lane on the backing now shown.
    #[must_use]
    pub fn set_play_reference(&mut self, value: bool) -> Vec<Effect> {
        // The segment already shown, tapped again: nothing changes (a clip
        // selected on the backing stays, a detour stays pending).
        if self.mixer.play_reference() == value {
            return self.finish();
        }
        let detour = self.c.backing_detour.take();
        let before = if self.c.selected_bus_id.is_none() {
            self.c.selected_track_id.clone()
        } else {
            None
        };
        let on_backing = before
            .as_deref()
            .and_then(|b| self.c.track_by_id(b))
            .is_some_and(|t| t.is_backing());
        self.mixer_call(|m, h| m.set_play_reference(h, value));
        // The song ends where the backing in use does, and a default loop
        // with it.
        self.ensure_loop_range();
        self.tell_missing_as_it_plays();
        let shown = self.active_backing().map(|b| b.id.clone());
        // Still where the detour left it (any pick of the user's own ends
        // it).
        let back = detour.as_ref().is_some_and(|moved_to| {
            self.c.selected_bus_id.is_none()
                && self.c.selected_clip_id.is_none()
                && self.c.selected_track_id == *moved_to
        });
        if let Some(shown) = &shown {
            if on_backing || back {
                self.select_track_inner(shown);
                return self.finish();
            }
        }
        let moved = self.c.selected_track_id.clone();
        self.ensure_selection_analyzed();
        if on_backing && shown.is_none() && self.c.selected_track_id != moved {
            self.c.backing_detour = Some(self.c.selected_track_id.clone());
        }
        self.c.notify();
        self.finish()
    }

    /// The backing track shown and played (the mixer's `activeBacking`).
    pub fn active_backing(&self) -> Option<Arc<AudioTrack>> {
        let p = self.c.practice.as_deref()?;
        if self.mixer.play_reference() {
            p.reference.clone()
        } else {
            p.accompaniment.clone()
        }
    }

    // --- Panels (left inspector / right tabs) ------------------------------------

    pub fn lyrics_open(&self) -> bool {
        self.c.lyrics_open
    }

    pub fn toggle_lyrics_panel(&mut self) {
        self.c.lyrics_open = !self.c.lyrics_open;
        self.c.notify();
    }

    pub fn inspector_open(&self) -> bool {
        self.c.inspector_open
    }

    #[must_use]
    pub fn toggle_inspector_panel(&mut self) -> Vec<Effect> {
        self.c.inspector_open = !self.c.inspector_open;
        self.c.notify();
        // The inspector shows analysis, so opening it must trigger the
        // compute the dock would otherwise be responsible for.
        if self.c.inspector_open {
            self.ensure_selected_spectrogram();
        }
        self.finish()
    }

    pub fn right_tab(&self) -> RightTab {
        self.c.right_tab
    }

    pub fn set_right_tab(&mut self, tab: RightTab) {
        if self.c.right_tab == tab {
            return;
        }
        self.c.right_tab = tab;
        self.c.notify();
    }

    // --- Cross-cutting delegates ----------------------------------------------------

    /// The shared playhead.
    pub fn position(&self) -> Duration {
        self.playback.position()
    }

    /// Moves the backing (see [`PlaybackController::seek`]).
    pub fn seek(&mut self, to: Duration) {
        let host = PlaybackView {
            c: &mut self.c,
            recording: &self.recording,
            original: self.mixer.play_reference(),
        };
        self.playback.seek(&host, to);
    }

    /// After a delete: the timeline back to its content
    /// ([`Core::fit_timeline_to_content`]), and a playhead the shorter
    /// timeline left past its end brought back to the audio's end. The loop
    /// follows at the save's close (`ensure_loop_range`).
    fn fit_timeline_after_delete(&mut self) {
        self.c.fit_timeline_to_content();
        let Some(practice) = self.c.practice.as_deref() else {
            return;
        };
        let (timeline, content) = (practice.timeline_duration_ms, practice.content_end_ms());
        if i64::try_from(self.position().as_millis()).unwrap_or(i64::MAX) > timeline {
            self.seek(Duration::from_millis(u64::try_from(content).unwrap_or(0)));
        }
    }

    /// How far what the practice holds reaches
    /// ([`SongPractice::timeline_extent_ms`]); 0 with none.
    fn timeline_reach(&self) -> i64 {
        self.c
            .practice
            .as_deref()
            .map_or(0, SongPractice::timeline_extent_ms)
    }

    /// After a note, a marker or lyrics went: fitted as a clip's delete fits
    /// it ([`Self::fit_timeline_after_delete`]) when what the practice holds
    /// now reaches less far than `reach`, what it reached before. Deleted
    /// past the audio, they left the timeline where they had grown it, over
    /// nothing, where the next opening fitted it to what was left. A delete short of the end keeps the room a move left past the
    /// content, and a re-timed lyric line is a move: tapped earlier while
    /// playing, it would rescale the view under the playhead.
    fn fit_timeline_after_mark_delete(&mut self, reach: i64) {
        if self.timeline_reach() < reach {
            self.fit_timeline_after_delete();
        }
    }

    // Cross-cutting recording guard: read by the transport bar, the screen's
    // back path and the lyrics import — a genuinely view-model-level
    // condition, not a mixer/playback one.
    pub fn is_recording(&self) -> bool {
        self.recording.is_recording()
    }

    /// A take owns the model's structure from REC's arm until its finalize
    /// has committed. [`SongPracticeDetailViewModel::is_recording`] alone
    /// misses both ends: the arm window (permission, take setup, the mic's
    /// ready handshake) and the stop window (pause, head trim, analysis —
    /// seconds for a long take), during both of which the busy gate is free.
    /// Every structural pre-guard refuses it.
    pub fn take_in_flight(&self) -> bool {
        take_in_flight(&self.recording)
    }

    /// Whether leaving the screen must first end a take: one recording, one
    /// still in REC's arm window, or one a Back is already landing.
    pub fn take_holds_screen(&self) -> bool {
        self.is_recording() || self.recording.is_starting_take() || self.recording.is_leaving()
    }

    /// Cross-cutting stop: invoked from the transport bar.
    #[must_use]
    pub fn stop_recording(&mut self) -> Vec<Effect> {
        let effects = self.recording.stop_recording();
        self.c.sync_gate_landing();
        self.apply_recording(effects);
        self.finish()
    }

    /// The screen's back path: finalize (or cancel) the take in flight before
    /// leaving the route. The page leaves on [`Effect::Leave`]; a Back
    /// pressed while an earlier one is still doing that gets none: only the
    /// first may leave.
    #[must_use]
    pub fn stop_before_leaving(&mut self) -> Vec<Effect> {
        let effects = self.recording.stop_before_leaving();
        self.apply_recording(effects);
        self.finish()
    }

    /// The one shared "persist pending live FX/level edits" commit.
    #[must_use]
    pub fn commit_fx(&mut self) -> Vec<Effect> {
        self.mixer_do(|m, _| m.commit_fx())
    }

    /// Whether a structural edit (a delete, a separation) has to wait, saying
    /// why when it does. Asked before a confirm dialog opens as well: the
    /// dialog asked the user to confirm an edit that was then refused
    /// without a word, the take still there after "Delete".
    #[must_use]
    pub fn refuse_structural_edit(&mut self) -> (bool, Vec<Effect>) {
        let refused = self.refuses_structural_edit();
        (refused, self.finish())
    }

    /// What a structural edit asked for now has to wait for, in the words
    /// [`Self::refuse_structural_edit`] says.
    pub fn structural_edit_wait(&self) -> Option<&'static str> {
        if let Some(wait) = take_wait(&self.recording) {
            Some(wait)
        } else if self.take_in_flight() {
            Some("Stop recording first.")
        } else if self.is_separating() {
            Some("Wait for the separation to finish.")
        } else if self.busy() {
            Some("Wait for the current edit to finish.")
        } else {
            None
        }
    }

    fn refuses_structural_edit(&mut self) -> bool {
        let Some(why) = self.structural_edit_wait() else {
            return false;
        };
        self.c.toast(why);
        true
    }

    /// Whether a clip of `track_id` is being moved live. Nothing asks for its
    /// analysis meanwhile (see `AnalysisHost::is_moving_live`): each tick
    /// re-keys a multi-clip lane, and its lanes, the inspector and the dock
    /// merged every position the clip passed through, caching each; the
    /// commit computes the one it lands on.
    pub fn is_moving_live(&self, track_id: &str) -> bool {
        self.c.moving_live.contains(track_id)
    }

    // --- Remote changes -------------------------------------------------------------

    /// Freshness reload when sync applied remote rows belonging to THIS
    /// practice. Heavily guarded: skipped while anything is in flight (busy
    /// gate, recording, separating, saving) — skipping is always SAFE
    /// because every save three-way merges against the base hashes; this
    /// reload only makes the remote edit visible sooner and refreshes the
    /// base so the next save resolves against it.
    #[must_use]
    pub fn on_remote_applied(&mut self, event: &RemoteApplied) -> Vec<Effect> {
        if event.practice_ids.contains(&self.c.practice_id) {
            self.reload_if_unchanged(persist::ReloadThen::Nothing);
        }
        self.finish()
    }

    // --- Dispose --------------------------------------------------------------------

    /// Tears the screen down (once). ORDER MATTERS. Recording first: it
    /// closes an in-flight take's WAV handle, unregisters the quit finalizer
    /// and stops the device-watch/meter timers that poll the engine — all
    /// before the engine goes away. Work in flight carries on (see the module
    /// doc).
    pub fn dispose(&mut self) {
        // Once: a second call disposed the controllers again.
        if self.c.disposed {
            return;
        }
        self.c.disposed = true;
        self.recording.dispose();
        // Cancel an in-flight separation so its subprocess is killed rather
        // than orphaned when the user leaves mid-separation.
        self.cancel_separation();
        self.analysis.dispose(); // stops the live-capture pump
        self.versions.dispose();
        self.mixer.dispose();
        self.playback.dispose(); // drops the position/playing subscriptions
        if let Some(g) = self.c.engine.graph() {
            self.c.app_settings.detach_engine(g);
        }
        self.c.engine.transport().dispose();
        self.c.monitor.stop();
    }

    pub fn is_disposed(&self) -> bool {
        self.c.disposed
    }
}

/// The recording host for a read: `record_target_id` reads only the model
/// and the selection.
struct ReadRecordingHost<'a>(&'a Core);

impl RecordingHost for ReadRecordingHost<'_> {
    fn practice(&self) -> Option<&SongPractice> {
        self.0.practice.as_deref()
    }

    fn picked_track_id(&self) -> Option<&str> {
        self.0.picked_track_id()
    }

    fn track_by_id(&self, id: &str) -> Option<Arc<AudioTrack>> {
        self.0.track_by_id(id)
    }

    // Never reached through the shared borrow `record_target_id` takes.
    fn update_track(&mut self, _id: &str, _update: &dyn Fn(&AudioTrack) -> AudioTrack) {}

    fn append_vocal(&mut self, _path: &str, _analysis: &WaveformResult, _start_ms: i64) -> String {
        String::new()
    }

    fn select_recorded_clip(&mut self, _track_id: &str, _clip_id: Option<&str>) {}

    fn position(&self) -> Duration {
        Duration::ZERO
    }

    fn busy_gate(&mut self) -> &mut BusyGate {
        unreachable!("a read-only recording host lends no gate")
    }

    fn live_monitor(&self) -> bool {
        false
    }

    fn toast(&mut self, _message: &str) {}

    fn friendly_error(&self, _error: &str) -> String {
        jobs::SOMETHING_WENT_WRONG.to_string()
    }
}

// AnalysisSource contract: this view model is what the dock and inspector
// analysis views read (shared with the technique screen's source). The
// compute + caches live in the analysis cache; playhead/seek in playback.
impl AnalysisSource for SongPracticeDetailViewModel {
    fn selected_track(&self) -> Option<Arc<AudioTrack>> {
        self.c.selected_track()
    }

    fn analysis_start_ms(&self) -> i64 {
        self.with_analysis(|a, h| a.analysis_start_ms(h))
    }

    fn analysis_duration_ms(&self) -> i64 {
        self.with_analysis(|a, h| a.analysis_duration_ms(h))
    }

    fn selected_metrics(&self) -> Option<Arc<VoiceMetrics>> {
        self.with_analysis(|a, h| a.selected_metrics(h))
    }

    fn selected_spectrogram(&self) -> Option<Arc<Spectrogram>> {
        self.with_analysis(|a, h| a.selected_spectrogram(h))
    }

    fn selected_profile(&self) -> Option<Arc<VoiceProfile>> {
        self.with_analysis(|a, h| a.selected_profile(h))
    }

    fn selected_ltas(&self) -> Option<Arc<Ltas>> {
        self.with_analysis(|a, h| a.selected_ltas(h))
    }

    fn selected_register(&self) -> Option<Arc<RegisterMap>> {
        self.with_analysis(|a, h| a.selected_register(h))
    }

    fn spectrogram_loading(&self) -> bool {
        self.with_analysis(|a, h| a.spectrogram_loading(h))
    }

    fn metrics_loading(&self) -> bool {
        self.with_analysis(|a, h| a.metrics_loading(h))
    }

    fn no_analysis(&self) -> Option<NoAnalysis> {
        self.with_analysis(|a, h| a.no_analysis(h))
    }

    fn live_monitor(&self) -> bool {
        self.analysis.live_monitor()
    }

    fn monitor(&self) -> &MonitorService {
        &self.c.monitor
    }

    fn position(&self) -> Duration {
        self.playback.position()
    }

    fn revision(&self) -> u64 {
        SongPracticeDetailViewModel::revision(self)
    }

    fn selected_vocal_tract(&self) -> Option<Arc<VocalTractTrack>> {
        self.with_analysis(|a, h| a.selected_vocal_tract(h))
    }

    fn vocal_tract_loading(&self) -> bool {
        self.with_analysis(|a, h| a.vocal_tract_loading(h))
    }
}

/// A lane's name in the kept view (`SongPracticeDetailViewModel::view_state`).
fn lane_key(lane: AnalysisLane) -> &'static str {
    match lane {
        AnalysisLane::Pitch => "pitch",
        AnalysisLane::Loudness => "loudness",
        AnalysisLane::Spectrogram => "spectrogram",
        AnalysisLane::Power => "power",
        AnalysisLane::Notes => "notes",
        AnalysisLane::Technique => "techniques",
    }
}

/// The lane `key` names; `None` for one this build does not know.
fn lane_of_key(key: &str) -> Option<AnalysisLane> {
    AnalysisLane::ALL.into_iter().find(|l| lane_key(*l) == key)
}

/// The right panel's tab's name in the kept view.
fn right_tab_key(tab: RightTab) -> &'static str {
    match tab {
        RightTab::Lyrics => "lyrics",
        RightTab::Notes => "notes",
        RightTab::Techniques => "techniques",
    }
}

/// The tab `key` names; `None` for one this build does not know.
fn right_tab_of_key(key: &str) -> Option<RightTab> {
    [RightTab::Lyrics, RightTab::Notes, RightTab::Techniques]
        .into_iter()
        .find(|t| right_tab_key(*t) == key)
}
