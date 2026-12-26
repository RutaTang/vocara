//! The model's structure: audio imports, source separation, export, the
//! track and clip edits under the busy gate, empty takes, notes and
//! technique markers.
//!
//! A guarded edit takes the busy gate as Dart's `_busyGate.run` did, runs
//! its steps (each file or engine wait a job, each `await _save()` a save on
//! the chain) and hands the gate back at its end, its failure said as the
//! gate's `onError` said it. Its state moves along with it from step to step
//! ([`EditStep`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use vocara_model::models::audio_fx::TrackFx;
use vocara_model::models::audio_track::{
    lane_visible_spans, AudioClip, AudioTrack, AudioTrackKind,
};
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::song_practice::SongPractice;
use vocara_model::models::technique_marker::TechniqueMarker;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::dart_path;
use vocara_model::util::format::format_clock_ms;
use vocara_model::util::id::new_id;
use vocara_model::util::name;
use vocara_services::audio_exporter::{AudioExporter, Exported};
use vocara_services::engine::media::MAX_PLAYBACK_DURATION;
use vocara_services::lane_export::LaneClip;
use vocara_services::recording_finalizer::Imports;
use vocara_services::source_separation_service::SeparationError;
use vocara_services::waveform_service::WaveformResult;

use crate::ui::core::widgets::waveform_painter::mark_time_phrase;

use super::super::analysis_cache::{file_at, AnalysisLane};
use super::super::playback_controller::PlaybackController;
use super::super::recording_controller::RecordingOp;
use super::files::Measured;
use super::jobs::{self, Failure, JoinedFile, Output, ProgressCell};
use super::persist::{Pending, SaveKind, SaveThen};
use super::{
    clamp_marker_end, clamp_note_end, clips_overlap_at, normalize_marker_range,
    techniques_marked_at, uncovered_spans, Call, ClipRiders, Effect, JobKind, Reply, RightTab,
    SelectionBefore, SongPracticeDetailViewModel, Started,
};

/// Said over the note editor when there is nothing left to save its text to.
const NOTE_GONE: &str = "This note\u{2019}s take, or the note itself, has been deleted.";

/// How much shorter than its audio a clip measured by an earlier build can
/// be stored (`waveform_service::exact_duration_ms`).
const LENGTH_SLACK_MS: i64 = 20;

/// How far a split's cut keeps from where any clip of the lane starts or
/// ends: twice the 3 ms a clip fades over where another cuts in, for the
/// fade is shorter in a stretch shorter than that, and one for a length that
/// is stored rounded.
const CUT_CLEAR_MS: i64 = 7;

/// How far from the playhead a split cuts at most, to keep that clear.
const CUT_SHIFT_MS: i64 = 20;

// --- Step state -------------------------------------------------------------------

/// Who asked for an empty take.
pub(super) enum EmptyTakeFor {
    /// REC's take setup, which awaits the take's id.
    Recording(RecordingOp),
    /// The "+ New take" button, which gives the selection back on a failed
    /// save only with no REC arming.
    NewTake,
}

/// An empty take waiting for its save.
pub(super) struct EmptyTake {
    asked: EmptyTakeFor,
    track_id: String,
    before: SelectionBefore,
}

/// Where an import lands.
pub(super) enum ImportKind {
    Accompaniment,
    Reference,
    /// A new take, filed under the interpretation it was dropped into.
    Vocal {
        version_id: Option<String>,
    },
    /// A clip on take `target_id` at `start_ms`.
    Clip {
        target_id: String,
        start_ms: i64,
    },
}

/// An import in flight (`_withImportedAudio` and its body).
pub(super) struct Import {
    kind: ImportKind,
    source: String,
    call: Call,
    imported: String,
    dest: String,
    /// The analysis's duration (a clip's end is its start plus it).
    duration_ms: i64,
    end_ms: Option<i64>,
    /// A replaced backing's files and the kept original it drops.
    replaced: Vec<String>,
}

/// What a failed separation save takes back of what it did, and only where
/// the model still holds it: putting back the whole model from before it
/// dropped what was edited while the save ran, the Original lane's own name,
/// notes and mix included.
pub(super) struct TakeBack {
    instrumental_id: String,
    live_original: Arc<AudioTrack>,
    cur_accompaniment: Option<Arc<AudioTrack>>,
    cur_reference: Option<Arc<AudioTrack>>,
    cur_separation_source: Option<String>,
}

impl TakeBack {
    /// The live model with the separation taken back; `None` when the model
    /// no longer holds it (it is left as it is).
    pub(super) fn apply(&self, live: &SongPractice) -> Option<SongPractice> {
        if live.accompaniment.as_ref().map(|a| a.id.as_str()) != Some(self.instrumental_id.as_str())
        {
            return None;
        }
        let kept = live.reference.clone();
        let (backing, reference) = if self.live_original.is_reference() {
            // The Original stays where it was.
            (self.cur_accompaniment.clone(), kept)
        } else {
            // The Original goes back to the backing slot it came from.
            let backing = match &kept {
                Some(k) if k.id == self.live_original.id => {
                    Arc::new(rekinded(k, AudioTrackKind::Accompaniment))
                }
                _ => Arc::clone(&self.live_original),
            };
            (Some(backing), self.cur_reference.clone())
        };
        Some(SongPractice {
            accompaniment: backing,
            reference,
            separation_source: self.cur_separation_source.clone(),
            ..live.clone()
        })
    }
}

/// `t` as a lane of `kind`: the same lane, every field carried over (Dart's
/// `copyWith` could not change kind, so the constructor was spelled out —
/// which is how pan, mute, solo and the insert chain once came to be dropped
/// while volume and the colour tint were kept).
fn rekinded(t: &AudioTrack, kind: AudioTrackKind) -> AudioTrack {
    AudioTrack { kind, ..t.clone() }
}

/// A separation in flight.
pub(super) struct Separation {
    original_id: String,
    original_path: String,
    imported: String,
    dest: String,
    old_accompaniment: Option<Arc<AudioTrack>>,
    old_reference: Option<Arc<AudioTrack>>,
    prev_play_reference: bool,
    prev_selection: (Option<String>, bool, Option<String>, Option<String>, u64),
}

/// A split in flight.
pub(super) struct Split {
    /// The take as it was when the split was asked for, and the playhead.
    src: Arc<AudioTrack>,
    at_ms: i64,
    /// The clips under the playhead.
    cuts: Vec<CutClip>,
    /// The take the split made.
    second_id: String,
    /// The lane and clip selected before, with the user's choices so far.
    selected: (Option<String>, bool, Option<String>, u64),
    moved_keys: Vec<(String, String)>,
}

/// A clip a split cuts in two, and the files of its two parts, once written.
struct CutClip {
    clip: AudioClip,
    first: String,
    second: String,
}

/// A merge in flight.
pub(super) struct Merge {
    top_id: String,
    bottom_id: String,
    /// The pairs of clips still to be joined, the earlier of each first.
    halves: VecDeque<(AudioClip, AudioClip)>,
    joins: Vec<Join>,
    /// The lower take was selected.
    moved_track: bool,
    /// The clip selected before, and the one selected in its place where the
    /// merge gave it a new id.
    moved_clip: Option<(String, String)>,
    moved_keys: Vec<(String, String)>,
}

/// Two clips a merge joined into one file.
struct Join {
    first: AudioClip,
    second: AudioClip,
    /// The clip of that file.
    clip: AudioClip,
    /// It is on the merged lane, in place of the two.
    used: bool,
}

/// What merging a take with the one below it asks first, the two takes'
/// mixer settings differing (see
/// [`SongPracticeDetailViewModel::merge_question`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeQuestion {
    pub top_id: String,
    pub top_name: String,
    pub bottom_id: String,
    pub bottom_name: String,
}

/// How a run of deletes treats a failure.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DeleteMode {
    /// It throws out of the edit (Dart's bare `await deleteAudio`).
    Propagate,
    /// It ends the run, swallowed (one `try` around the run).
    StopQuietly,
    /// It is skipped (a `try` per file: best-effort).
    Continue,
}

/// One delete of a run, with the checks Dart made right before it.
pub(super) struct Doomed {
    path: String,
    /// Not while the model still plays it.
    skip_if_held: bool,
    /// Drop its analysis first, once no lane plays it.
    evict_unused: bool,
}

impl Doomed {
    fn plain(path: impl Into<String>) -> Doomed {
        Doomed {
            path: path.into(),
            skip_if_held: false,
            evict_unused: false,
        }
    }

    fn unless_held(path: impl Into<String>) -> Doomed {
        Doomed {
            skip_if_held: true,
            ..Doomed::plain(path)
        }
    }

    fn evicting(path: impl Into<String>) -> Doomed {
        Doomed {
            evict_unused: true,
            ..Doomed::plain(path)
        }
    }
}

/// Where an edit waits.
pub(super) enum EditStep {
    // Imports.
    ImportPrepared(Box<Import>),
    ImportSaved(Box<Import>),
    ImportReplacedDeleted(Box<Import>),
    ImportCleanedUp(Box<Import>, Result<(), Failure>),
    // Separation.
    Separated(Box<Separation>),
    SeparationImported(Box<Separation>),
    SeparationSaved(Box<Separation>),
    SeparationRevertResynced(Box<Separation>),
    SeparationOldDeleted,
    SeparationCleanedUp(Result<(), Failure>),
    // Structural edits.
    DeleteTrackSaved {
        track_id: String,
        doomed: Vec<String>,
        stale: Option<String>,
    },
    DeleteTrackFilesDeleted,
    DeleteClipSaved {
        track_id: String,
        path: String,
    },
    DeleteClipFileDeleted {
        track_id: String,
    },
    DuplicateCopied {
        track_id: String,
        clips: Vec<AudioClip>,
        picks: u64,
    },
    DuplicateSaved {
        copies: Vec<String>,
        copy_id: String,
        picks: u64,
    },
    DuplicateDiscarded(Result<(), Failure>),
    SplitCut(Box<Split>),
    SplitAnalyzed(Box<Split>),
    SplitSaved(Box<Split>),
    SplitOriginalDeleted(Box<Split>),
    SplitDiscarded(Box<Split>, Result<(), Failure>),
    MergeJoined(Box<Merge>),
    MergeSaved(Box<Merge>),
    MergeSourcesDeleted(Box<Merge>),
    MergeDiscarded(Box<Merge>, Result<(), Failure>),
    ReanalyzeAnalyzed {
        track_id: String,
        clip_id: String,
        path: String,
        queue: VecDeque<(String, String)>,
        analyzed: HashMap<String, Measured>,
    },
    ReanalyzeSaved {
        track_id: String,
    },
    DiscardEmptySaved {
        op: RecordingOp,
        track_id: String,
        before: Option<SelectionBefore>,
    },
    /// A run of deletes, then `after` resumes with its outcome.
    Deleting {
        queue: VecDeque<Doomed>,
        mode: DeleteMode,
        after: Box<EditStep>,
    },
}

/// Whether a take is listed beside `t` in `p` ([`SongPractice::listed_with`]):
/// under the active interpretation when `t` is listed there, else in `t`'s
/// own. Those of the active interpretation include a take whose own
/// interpretation is gone ([`SongPractice::lists_take`]), which shows among
/// them.
fn listed_beside<'a>(p: &'a SongPractice, t: &'a AudioTrack) -> impl Fn(&AudioTrack) -> bool + 'a {
    p.listed_with(t.version_id.as_deref())
}

/// Whether `t` holds the audio `source` does, as a copy of it does until
/// its clips are edited: each clip where the source's is and as long, of
/// the same file (a saved copy pools to its source's) or drawn with the
/// same waveform (a copy's is its source's; no two recordings draw alike).
/// No lane records the take it was copied from; this is what tells a
/// renamed copy.
fn same_audio(source: &AudioTrack, t: &AudioTrack) -> bool {
    !source.clips.is_empty()
        && source.clips.len() == t.clips.len()
        && source.clips.iter().zip(&t.clips).all(|(a, b)| {
            a.start_ms == b.start_ms
                && a.duration_ms == b.duration_ms
                && (a.audio_file_path == b.audio_file_path
                    || (!a.waveform_peaks.is_empty() && a.waveform_peaks == b.waveform_peaks))
        })
}

/// Whether `b`'s audio would sound different through `a`'s mixer settings:
/// its volume, pan, mute, solo, effects, output or sends are not `a`'s. A
/// take with no chain is one with a flat chain, and an output or send to a
/// bus that is gone is none.
fn mix_differs(p: &SongPractice, a: &AudioTrack, b: &AudioTrack) -> bool {
    let live = |id: &str| p.bus_by_id(Some(id)).is_some();
    let output = |t: &AudioTrack| t.bus_id.clone().filter(|id| live(id));
    let chain = |t: &AudioTrack| t.fx.clone().unwrap_or_else(TrackFx::flat);
    let sends = |t: &AudioTrack| {
        let mut sends = t.sends.clone();
        sends.retain(|s| live(&s.bus_id));
        sends.sort_by(|x, y| x.bus_id.cmp(&y.bus_id));
        sends
    };
    (a.volume, a.pan, a.muted, a.soloed) != (b.volume, b.pan, b.muted, b.soloed)
        || output(a) != output(b)
        || chain(a) != chain(b)
        || sends(a) != sends(b)
}

/// Why the clips of `top` and `bottom` cannot go on one lane as they lie, if
/// they cannot.
fn merge_refusal(top: &AudioTrack, bottom: &AudioTrack) -> Option<String> {
    if top.clips.is_empty() || bottom.clips.is_empty() {
        return Some("An empty take has no audio to merge.".into());
    }
    let at = clips_overlap_at(&top.clips, &bottom.clips)?;
    Some(format!(
        "These takes overlap at {}, and a lane plays only one clip at a time. Move or delete a \
         clip so that they no longer overlap, then merge them.",
        format_clock_ms(at)
    ))
}

/// Where a lane of `clips` is split with the playhead at `playhead`, and the
/// clips cut there; `None` where nothing lies on one side, or where the clip
/// heard is cut nearer to an end of it than the shortest stretch that is any
/// use. A clip hidden under it can be cut anywhere.
///
/// A clip's halves meet as they were, with no fade. So where a clip on top
/// starts or ends, which fades the one below, the lane is not cut: the lower
/// clip's end, no longer under the other, clicked. A few milliseconds away
/// the halves and the fade are as before. That also leaves each half alone at
/// the cut, for a merge to tell which two were one clip.
fn split_at(clips: &[AudioClip], playhead: i64) -> Option<(i64, Vec<AudioClip>)> {
    let is_cut = |c: &AudioClip, at: i64| c.start_ms < at && c.end_ms() > at;
    let spans: Vec<(i64, i64)> = clips.iter().map(|c| (c.start_ms, c.end_ms())).collect();
    let heard = lane_visible_spans(&spans);
    // The stretches up to or over `at` of the clips cut there.
    let there = |at: i64| {
        let near = heard
            .iter()
            .filter(move |v| v.start_ms <= at && at <= v.end_ms);
        near.filter(move |v| is_cut(&clips[v.clip], at))
    };
    let long = |at: i64, least: i64| {
        there(at)
            .map(|v| &clips[v.clip])
            .all(|c| at - c.start_ms > least && c.end_ms() - at > least)
    };
    let shortest = PlaybackController::MIN_LOOP_MS;
    let sides =
        |at: i64| clips.iter().any(|c| c.start_ms < at) && clips.iter().any(|c| c.end_ms() > at);
    if !sides(playhead) || !long(playhead, shortest) {
        return None;
    }
    let clear = |at: i64, from: i64, to: i64| {
        (from - at).abs() >= CUT_CLEAR_MS && (to - at).abs() >= CUT_CLEAR_MS
    };
    // A half below a millisecond is no clip: its length reads as 0.
    let whole = |c: &AudioClip, at: i64| at - c.start_ms > 1 && c.end_ms() - at > 1;
    let as_it_sounded = |at: &i64| {
        sides(*at)
            && clips
                .iter()
                .filter(|c| is_cut(c, *at))
                .all(|c| whole(c, *at))
            && long(*at, shortest - CUT_SHIFT_MS)
            && there(*at).all(|v| clear(*at, v.start_ms, v.end_ms))
    };
    let clear_of_all = |at: &i64| {
        !clips.iter().any(|c| is_cut(c, *at))
            || clips.iter().all(|c| clear(*at, c.start_ms, c.end_ms()))
    };
    let near = (0..=CUT_SHIFT_MS).flat_map(|by| [playhead - by, playhead + by]);
    let near: Vec<i64> = near.filter(as_it_sounded).collect();
    // Where two clips meet over a third, that one is not heard: it is cut
    // there.
    let at = near.iter().copied().find(clear_of_all);
    let at = at.or_else(|| near.first().copied())?;
    let cuts = clips.iter().filter(|c| is_cut(c, at)).cloned().collect();
    Some((at, cuts))
}

/// The clips of `top` that touch one of `bottom`, each with it, the earlier
/// first: a split's halves. Where several end at one time and as many start
/// there (one stacked over the other when both were cut), the pairs are in
/// the lanes' order, and no two pairs cross: joined, the clips stay stacked
/// as they were. Clips it can't pair that way stay two.
fn split_halves(top: &[AudioClip], bottom: &[AudioClip]) -> VecDeque<(AudioClip, AudioClip)> {
    // As long as the player takes.
    let limit = i64::try_from(MAX_PLAYBACK_DURATION.as_millis()).unwrap_or(i64::MAX);
    // Each pair by its places, and whether the upper take's is the earlier.
    let mut pairs: Vec<(usize, usize, bool)> = Vec::new();
    // Then those as far apart as an earlier build stored a clip short: looked
    // for along with the ones that touch, they were in the way of a clip cut
    // just after another's end.
    for apart in [0..=0, 1..=LENGTH_SLACK_MS] {
        for (i, t) in top.iter().enumerate() {
            for top_first in [true, false] {
                let free = |n: usize, of: fn(&(usize, usize, bool)) -> usize| {
                    pairs.iter().all(|p| of(p) != n)
                };
                if !free(i, |p| p.0) {
                    break;
                }
                let meets = |t: &AudioClip, b: &AudioClip| {
                    let (first, second) = if top_first { (t, b) } else { (b, t) };
                    apart.contains(&(second.start_ms - first.end_ms()))
                };
                let lower: Vec<usize> = (0..bottom.len())
                    .filter(|n| free(*n, |p| p.1) && meets(t, &bottom[*n]))
                    .collect();
                let Some(&met) = lower.first() else {
                    continue;
                };
                let upper: Vec<usize> = (0..top.len())
                    .filter(|n| free(*n, |p| p.0) && meets(&top[*n], &bottom[met]))
                    .collect();
                let nth = upper.iter().position(|n| *n == i).unwrap_or(0);
                if upper.len() != lower.len() {
                    continue;
                }
                let b = lower[nth];
                let crosses = pairs.iter().any(|p| (p.0 < i) != (p.1 < b));
                if crosses || t.duration_ms + bottom[b].duration_ms > limit {
                    continue;
                }
                pairs.push((i, b, top_first));
                break;
            }
        }
    }
    pairs.sort_unstable();
    pairs
        .into_iter()
        .map(|(i, b, top_first)| {
            let (t, b) = (top[i].clone(), bottom[b].clone());
            if top_first {
                (t, b)
            } else {
                (b, t)
            }
        })
        .collect()
}

fn failure_of(output: &Output) -> Option<Failure> {
    match output {
        Output::Panicked(m) => Some(Failure::Other(m.clone())),
        _ => None,
    }
}

impl SongPracticeDetailViewModel {
    // --- Deletes -----------------------------------------------------------------------

    /// Runs `queue`'s deletes one after another (each with its checks made
    /// as its turn comes, as Dart's loop made them between its awaits), then
    /// resumes `after` with the run's outcome.
    fn run_deletes(&mut self, mut queue: VecDeque<Doomed>, mode: DeleteMode, after: EditStep) {
        while let Some(item) = queue.pop_front() {
            if item.skip_if_held && self.c.holds_audio(&item.path) {
                continue;
            }
            if item.evict_unused {
                self.evict_unused(&item.path);
            }
            let files = Arc::clone(&self.c.audio_files);
            let path = item.path;
            self.c.job(
                JobKind::Delete,
                Pending::Edit(Box::new(EditStep::Deleting {
                    queue,
                    mode,
                    after: Box::new(after),
                })),
                move || Output::Deleted(jobs::delete(&files, &path)),
            );
            return;
        }
        self.edit_resume(after, Ok(()));
    }

    /// Deletes working files an abandoned edit left behind; a lingering one
    /// is harmless (the boot sweep reclaims `edits/`), so failures are
    /// swallowed. Never a file the model still plays: a failed save does not
    /// revert a model an edit moved on since, so a split's halves or a
    /// merge's output can stay in it — deleted, the lane pointed at nothing
    /// and the next save failed on it too (as an import is kept).
    fn discard_quietly(&mut self, paths: Vec<String>, after: EditStep) {
        let queue = paths.into_iter().map(Doomed::unless_held).collect();
        self.run_deletes(queue, DeleteMode::Continue, after);
    }

    // --- Dispatch ----------------------------------------------------------------------

    pub(super) fn edit_job_done(&mut self, step: EditStep, output: Output) {
        match step {
            EditStep::Deleting { queue, mode, after } => {
                let result = match output {
                    Output::Deleted(r) => r,
                    other => Err(failure_of(&other)
                        .unwrap_or_else(|| Failure::Other("unexpected job output".into()))),
                };
                match result {
                    Err(f) if mode == DeleteMode::Propagate => self.edit_resume(*after, Err(f)),
                    Err(_) if mode == DeleteMode::StopQuietly => self.edit_resume(*after, Ok(())),
                    _ => self.run_deletes(queue, mode, *after),
                }
            }
            EditStep::ImportPrepared(import) => self.import_prepared(*import, output),
            EditStep::Separated(sep) => self.separated(*sep, output),
            EditStep::SeparationImported(sep) => self.separation_imported(*sep, output),
            EditStep::DuplicateCopied {
                track_id,
                clips,
                picks,
            } => {
                self.duplicate_copied(&track_id, &clips, picks, output);
            }
            EditStep::SplitCut(split) => self.split_cut(*split, output),
            EditStep::SplitAnalyzed(split) => self.split_analyzed(*split, output),
            EditStep::MergeJoined(merge) => self.merge_joined(*merge, output),
            EditStep::ReanalyzeAnalyzed {
                track_id,
                clip_id,
                path,
                queue,
                mut analyzed,
            } => match output {
                Output::Analyzed(Ok(measured)) => {
                    analyzed.insert(clip_id, measured);
                    // Same path, possibly new bytes: redo a compute still in
                    // flight.
                    self.analysis.evict_analysis(&path, true);
                    self.reanalyze_next(track_id, queue, analyzed);
                }
                Output::Analyzed(Err(f)) => self.reanalyze_finished(&track_id, Err(f)),
                other => {
                    let f = failure_of(&other)
                        .unwrap_or_else(|| Failure::Other("unexpected job output".into()));
                    self.reanalyze_finished(&track_id, Err(f));
                }
            },
            // Steps resumed by a save, a resync or deletes: not by a job.
            other => self.edit_resume(other, Err(Failure::Other("unexpected job".into()))),
        }
    }

    pub(super) fn edit_saved(&mut self, step: EditStep, result: Result<bool, Failure>) {
        match step {
            EditStep::ImportSaved(import) => self.import_saved(*import, result),
            EditStep::SeparationSaved(sep) => self.separation_saved(*sep, result),
            EditStep::DeleteTrackSaved {
                track_id,
                doomed,
                stale,
            } => match result {
                Ok(true) => {
                    self.analysis.drop_lane_state(&track_id);
                    let mut queue: VecDeque<Doomed> =
                        doomed.into_iter().map(Doomed::evicting).collect();
                    if let Some(stale) = stale {
                        queue.push_back(Doomed::unless_held(stale));
                    }
                    self.run_deletes(
                        queue,
                        DeleteMode::Propagate,
                        EditStep::DeleteTrackFilesDeleted,
                    );
                }
                Ok(false) => self.c.finish_gate(Ok(())),
                Err(f) => self.c.finish_gate(Err(f)),
            },
            EditStep::DeleteClipSaved { track_id, path } => match result {
                Ok(true) => self.run_deletes(
                    VecDeque::from([Doomed::evicting(path)]),
                    DeleteMode::Propagate,
                    EditStep::DeleteClipFileDeleted { track_id },
                ),
                Ok(false) => {
                    self.analysis_call(|a, h| a.on_track_audio_changed(&track_id, h));
                    self.c.finish_gate(Ok(()));
                }
                Err(f) => self.c.finish_gate(Err(f)),
            },
            EditStep::DuplicateSaved {
                copies,
                copy_id,
                picks,
            } => match result {
                Ok(true) => {
                    self.select_copy(&copy_id, picks);
                    self.c.toast("Take duplicated.");
                    self.c.finish_gate(Ok(()));
                }
                Ok(false) => {
                    // The save reverted the model; the copied files would sit
                    // orphaned in edits/ until the boot sweep otherwise.
                    let queue = copies.into_iter().map(Doomed::unless_held).collect();
                    self.run_deletes(
                        queue,
                        DeleteMode::Propagate,
                        EditStep::DuplicateDiscarded(Ok(())),
                    );
                }
                Err(f) => self.c.finish_gate(Err(f)),
            },
            EditStep::SplitSaved(split) => self.split_saved(*split, result),
            EditStep::MergeSaved(merge) => self.merge_saved(*merge, result),
            EditStep::ReanalyzeSaved { track_id } => {
                self.reanalyze_finished(&track_id, result.map(|_| ()));
            }
            EditStep::DiscardEmptySaved {
                op,
                track_id,
                before,
            } => {
                let outcome = match result {
                    Ok(saved) => {
                        if saved {
                            self.analysis.drop_lane_state(&track_id);
                        }
                        Ok(())
                    }
                    Err(f) => Err(f),
                };
                self.c.finish_gate(outcome);
                self.empty_take_discard_done(op, &track_id, before);
            }
            other => self.edit_resume(other, Err(Failure::Other("unexpected save".into()))),
        }
    }

    pub(super) fn edit_resynced(&mut self, step: EditStep, result: Result<(), Failure>) {
        match step {
            EditStep::SeparationRevertResynced(sep) => {
                self.separation_revert_resynced(*sep, result)
            }
            other => self.edit_resume(other, result),
        }
    }

    /// A run of deletes (or another wait) ended: the step after it.
    fn edit_resume(&mut self, step: EditStep, result: Result<(), Failure>) {
        match step {
            EditStep::ImportReplacedDeleted(import) => match result {
                // Committed: nothing to clean up.
                Ok(()) => self.import_finished(*import, Ok(())),
                Err(f) => self.import_clean_up(*import, Err(f)),
            },
            EditStep::ImportCleanedUp(import, outcome) => self.import_finished(*import, outcome),
            EditStep::SeparationOldDeleted => self.separation_finished(Ok(())),
            EditStep::SeparationCleanedUp(outcome) => self.separation_finished(outcome),
            EditStep::DeleteTrackFilesDeleted | EditStep::DuplicateDiscarded(Ok(())) => {
                self.c.finish_gate(result);
            }
            EditStep::DuplicateDiscarded(Err(f)) => self.c.finish_gate(Err(f)),
            EditStep::DeleteClipFileDeleted { track_id } => match result {
                Ok(()) => {
                    self.analysis_call(|a, h| a.on_track_audio_changed(&track_id, h));
                    self.c.finish_gate(Ok(()));
                }
                Err(f) => self.c.finish_gate(Err(f)),
            },
            EditStep::SplitOriginalDeleted(split) => match result {
                Ok(()) => {
                    self.c.toast("Take split.");
                    self.split_finished(&split.src.id, Ok(()));
                }
                Err(f) => self.split_finished(&split.src.id, Err(f)),
            },
            EditStep::SplitDiscarded(split, outcome) => self.split_finished(&split.src.id, outcome),
            EditStep::MergeSourcesDeleted(merge) => match result {
                Ok(()) => {
                    self.c.toast("Takes merged.");
                    self.merge_finished(&merge.top_id, Ok(()));
                }
                Err(f) => self.merge_finished(&merge.top_id, Err(f)),
            },
            EditStep::MergeDiscarded(merge, outcome) => self.merge_finished(&merge.top_id, outcome),
            // Anything else ends the edit with what it got.
            _ => self.c.finish_gate(result),
        }
    }

    // --- Importing audio ---------------------------------------------------------------

    /// The pre-guard every import shares. No concurrent structural edit: a
    /// take in flight is part of EVERY structural pre-guard: the gate must be
    /// free when the stop finalize needs it, or the finalize waits behind the
    /// edit — and the edit may delete or move the very lane the take is
    /// landing on.
    fn import_refused(&self) -> bool {
        self.c.practice.is_none()
            || self.c.deleted
            || self.busy()
            || self.is_separating()
            || self.take_in_flight()
    }

    /// Whether the practice was deleted under this page, which has closed:
    /// nothing it does is saved, or missed, any more.
    pub fn deleted(&self) -> bool {
        self.c.deleted
    }

    /// Holds the quit, and lists the practice as landing, for a run of
    /// `files` imports: from the first to the last, whether the page is still
    /// open or not.
    pub fn begin_imports(&self, files: usize) -> Imports {
        self.c.finalizer.begin_imports(&self.c.practice_id, files)
    }

    /// Imports `source_path` as the accompaniment (replacing any existing
    /// one).
    pub fn add_accompaniment(&mut self, source_path: &str) -> Started {
        self.import(ImportKind::Accompaniment, source_path)
    }

    /// Imports `source_path` as the reference track / original song
    /// (replacing any existing one).
    pub fn add_reference(&mut self, source_path: &str) -> Started {
        self.import(ImportKind::Reference, source_path)
    }

    /// Imports `source_path` as a new vocal take.
    pub fn add_vocal_take(&mut self, source_path: &str) -> Started {
        // The interpretation it was dropped into: a switch to another (or a
        // new one) while it imports must not carry the take along.
        let version_id = self
            .c
            .practice
            .as_deref()
            .and_then(|p| p.active_version().map(|v| v.id.clone()));
        self.import(ImportKind::Vocal { version_id }, source_path)
    }

    /// Imports `source_path` and adds it as a new CLIP on the existing vocal
    /// take `track_id` at the playhead — the drag-drop equivalent of
    /// punching a recording onto an armed take. Existing clips are left
    /// untouched (Logic / Cubase: clips never auto-merge).
    ///
    /// `at_ms` is where the clip goes when the caller took the playhead
    /// earlier than this call: at the tap that opened a file picker (the
    /// picker can stay up for seconds while playback runs on), or for the
    /// next file of a drop of several (each one's import waits for the one
    /// before). Answers where the placed clip ENDS, or `None` when nothing
    /// was added — so a multi-file drop can lay its files end to end.
    pub fn add_clip_to_take(
        &mut self,
        track_id: &str,
        source_path: &str,
        at_ms: Option<i64>,
    ) -> Started {
        let call = self.next_call();
        let target = self.c.track_by_id(track_id);
        let refused = self.import_refused()
            || target
                .as_ref()
                .is_none_or(|t| t.kind != AudioTrackKind::Vocal);
        if refused {
            self.c.reply(Reply::ClipAdded { call, end_ms: None });
            return self.started(call);
        }
        // The playhead at the DROP: copying, transcoding and analyzing take
        // seconds, and during playback (or a scrub meanwhile) a read after
        // them placed the clip wherever the playhead had moved on to.
        let start_ms = at_ms
            .unwrap_or_else(|| i64::try_from(self.position().as_millis()).unwrap_or(i64::MAX))
            .max(0);
        let target_id = target.map(|t| t.id.clone()).unwrap_or_default();
        self.start_import(
            ImportKind::Clip {
                target_id,
                start_ms,
            },
            source_path,
            call,
        );
        self.started(call)
    }

    fn import(&mut self, kind: ImportKind, source_path: &str) -> Started {
        let call = self.next_call();
        if self.import_refused() {
            self.import_reply(&kind, call, None);
            return self.started(call);
        }
        self.start_import(kind, source_path, call);
        self.started(call)
    }

    /// Imports `source` into the sandbox, TRANSCODES compressed media to an
    /// engine-streamable WAV once (decode at import, never in full at every
    /// open), and runs the body with the playable copy. The body says
    /// whether the import was COMMITTED (its save landed): on false — a
    /// failed save reports through the save's revert+toast, not an error —
    /// and on any failure, every file this import created is deleted before
    /// the edit ends, rather than left for the next boot's staging sweep.
    /// (Imports stage under `imports/`, which boot recovery never adopts, so
    /// not even an interrupted one can come back as a phantom take.)
    fn start_import(&mut self, kind: ImportKind, source: &str, call: Call) {
        if !self.c.take_gate() {
            return self.import_reply(&kind, call, None);
        }
        let import = Import {
            kind,
            source: source.to_string(),
            call,
            imported: String::new(),
            dest: String::new(),
            duration_ms: 0,
            end_ms: None,
            replaced: Vec::new(),
        };
        self.import_job(
            source.to_string(),
            EditStep::ImportPrepared(Box::new(import)),
        );
    }

    fn import_job(&mut self, source: String, step: EditStep) {
        let files = Arc::clone(&self.c.audio_files);
        let edits = Arc::clone(&self.c.edits);
        let analyze = Arc::clone(&self.c.analyze);
        let probe = Arc::clone(&self.c.probe_duration);
        let practice_id = self.c.practice_id.clone();
        self.c
            .job(JobKind::Import, Pending::Edit(Box::new(step)), move || {
                Output::Imported(jobs::import_prepared(
                    &*files,
                    &*edits,
                    &*analyze,
                    &*probe,
                    &practice_id,
                    &source,
                ))
            });
    }

    fn import_reply(&mut self, kind: &ImportKind, call: Call, end_ms: Option<i64>) {
        match kind {
            ImportKind::Clip { .. } => self.c.reply(Reply::ClipAdded { call, end_ms }),
            _ => self.c.reply(Reply::Imported {
                call,
                landed: end_ms.is_some(),
            }),
        }
    }

    fn import_prepared(&mut self, mut import: Import, output: Output) {
        let prepared = match output {
            Output::Imported(Ok(prepared)) => prepared,
            Output::Imported(Err(f)) => return self.import_finished(import, Err(f)),
            other => {
                let f = failure_of(&other)
                    .unwrap_or_else(|| Failure::Other("unexpected job output".into()));
                return self.import_finished(import, Err(f));
            }
        };
        import.imported = prepared.imported;
        import.dest = prepared.dest;
        let analysis = match prepared.analysis {
            Ok(w) => w,
            Err(f) => return self.import_clean_up(import, Err(f)),
        };
        import.duration_ms = analysis.duration_ms;
        // A take named after its file, on one line (a file name may hold a
        // line break).
        let base_name =
            name::without_breaks(&dart_path::basename_without_extension(&import.source))
                .into_owned();
        match &import.kind {
            ImportKind::Accompaniment | ImportKind::Reference => {
                let accompaniment = matches!(import.kind, ImportKind::Accompaniment);
                let track = AudioTrack::new(
                    new_id(),
                    if accompaniment {
                        AudioTrackKind::Accompaniment
                    } else {
                        AudioTrackKind::Reference
                    },
                    base_name,
                    DateTime::now(),
                )
                .with_audio(
                    import.dest.clone(),
                    0,
                    analysis.duration_ms,
                    analysis.peaks.clone(),
                );
                // Re-read the LIVE practice after the import/analyze awaits: a
                // take recorded/imported during them must survive, so rebuild
                // from the current model rather than a stale pre-await
                // snapshot (lost-update). The backing slot is single-writer
                // (guarded above), so the replaced backing + kept original
                // are read from the fresh model too.
                let Some(cur) = self.c.practice.clone() else {
                    return self.import_clean_up(import, Ok(()));
                };
                let old = if accompaniment {
                    cur.accompaniment.clone()
                } else {
                    cur.reference.clone()
                };
                import.replaced = old
                    .iter()
                    .flat_map(|t| t.clips.iter().map(|c| c.audio_file_path.clone()))
                    .chain(cur.separation_source.clone())
                    .collect();
                // A manual import replaces any separation-derived backing —
                // drop the kept original so "Re-separate" can't later target
                // a stale source.
                let mut next = (*cur).clone();
                if accompaniment {
                    next.accompaniment = Some(Arc::new(track));
                } else {
                    next.reference = Some(Arc::new(track));
                }
                next.separation_source = None;
                self.c.set_practice(next);
                // Persist-before-delete: the replaced files fall only after
                // the save landed. Deleting them first meant a failed save
                // reverted the model to rows whose audio was already gone.
                self.save(SaveThen::Edit(Box::new(EditStep::ImportSaved(Box::new(
                    import,
                )))));
            }
            ImportKind::Vocal { version_id } => {
                // Not selected, unlike a recorded take: the selection is
                // REC's target, and a guide vocal imported to sing along with
                // became the take the next recording landed on, muted for the
                // whole of it.
                let version_id = version_id.clone();
                let dest = import.dest.clone();
                let id =
                    self.c
                        .append_vocal(&dest, &base_name, &analysis, 0, version_id.as_deref());
                self.c.out.push(Effect::TakeAdded { id, imported: true });
                self.save(SaveThen::Edit(Box::new(EditStep::ImportSaved(Box::new(
                    import,
                )))));
            }
            ImportKind::Clip {
                target_id,
                start_ms,
            } => {
                let clip = AudioClip {
                    id: new_id(),
                    audio_file_path: import.dest.clone(),
                    duration_ms: analysis.duration_ms,
                    start_ms: *start_ms,
                    waveform_peaks: analysis.peaks.clone(),
                };
                let clip_id = clip.id.clone();
                let target_id = target_id.clone();
                self.c.update_track(&target_id, &|t| {
                    let mut clips = t.clips.clone();
                    clips.push(clip.clone());
                    AudioTrack { clips, ..t.clone() }
                });
                self.c.selected_track_id = Some(target_id);
                self.c.selection_fell = false;
                self.c.selected_clip_id = Some(clip_id);
                self.c.selected_bus_id = None; // track and bus selection are exclusive
                self.save(SaveThen::Edit(Box::new(EditStep::ImportSaved(Box::new(
                    import,
                )))));
            }
        }
    }

    fn import_saved(&mut self, mut import: Import, result: Result<bool, Failure>) {
        let saved = match result {
            Ok(saved) => saved,
            Err(f) => return self.import_clean_up(import, Err(f)),
        };
        let start_ms = match import.kind {
            ImportKind::Clip { start_ms, .. } => start_ms,
            _ => 0,
        };
        import.end_ms = saved.then_some(start_ms + import.duration_ms);
        match &import.kind {
            ImportKind::Accompaniment | ImportKind::Reference => {
                if !saved {
                    return self.import_clean_up(import, Ok(()));
                }
                // The audio a replaced backing left — unless the model still
                // holds it: the kept original is the very file the Original
                // lane plays, and a take can share pooled bytes with the old
                // backing.
                let queue = std::mem::take(&mut import.replaced)
                    .into_iter()
                    .map(|path| Doomed {
                        path,
                        skip_if_held: true,
                        evict_unused: true,
                    })
                    .collect();
                self.run_deletes(
                    queue,
                    DeleteMode::Propagate,
                    EditStep::ImportReplacedDeleted(Box::new(import)),
                );
            }
            ImportKind::Vocal { .. } => {
                if saved {
                    self.import_finished(import, Ok(()));
                } else {
                    self.import_clean_up(import, Ok(()));
                }
            }
            ImportKind::Clip { target_id, .. } => {
                // After the save, which re-reads the clip at its pooled path —
                // the key the analysis caches use (see the recording's
                // finalize).
                let target_id = target_id.clone();
                self.analysis_call(|a, h| a.on_track_audio_changed(&target_id, h));
                if saved {
                    self.import_finished(import, Ok(()));
                } else {
                    self.import_clean_up(import, Ok(()));
                }
            }
        }
    }

    /// `_withImportedAudio`'s `finally` for an import that did not commit:
    /// kept while the model on screen still points at it (a failed save that
    /// could not revert leaves the lane there for the next save to retry,
    /// which deleted from under it stored a lane whose audio was gone; the
    /// boot sweep reclaims it should no save ever take it).
    fn import_clean_up(&mut self, import: Import, outcome: Result<(), Failure>) {
        if import.dest.is_empty() || self.c.holds_audio(&import.dest) {
            return self.import_finished(import, outcome);
        }
        let mut queue = VecDeque::from([Doomed::plain(import.dest.clone())]);
        if import.dest != import.imported {
            queue.push_back(Doomed::plain(import.imported.clone()));
        }
        // Best-effort: the orphan sweep remains the backstop.
        self.run_deletes(
            queue,
            DeleteMode::StopQuietly,
            EditStep::ImportCleanedUp(Box::new(import), outcome),
        );
    }

    fn import_finished(&mut self, import: Import, outcome: Result<(), Failure>) {
        self.c.finish_gate(outcome);
        self.import_reply(&import.kind, import.call, import.end_ms);
    }

    // --- Source separation -------------------------------------------------------------

    /// Whether there's already a separated backing present (so the action
    /// reads as "re-extract"). False once the produced accompaniment is
    /// deleted — then it's a fresh extraction again.
    pub fn can_reseparate(&self) -> bool {
        self.c
            .practice
            .as_deref()
            .is_some_and(|p| p.separation_source.is_some() && p.accompaniment.is_some())
    }

    /// Separates the original song and puts the **instrumental** in the
    /// Accompaniment slot (to sing over). The **Original is kept** in the
    /// Reference slot untouched; the isolated vocal is discarded for now.
    /// The active backing switches to the instrumental.
    #[must_use]
    pub fn separate_backing(&mut self, track_id: &str) -> Vec<Effect> {
        let practice = self.c.practice.clone();
        let source = self.c.track_by_id(track_id);
        let (Some(practice), Some(source)) = (practice, source) else {
            return self.finish();
        };
        if !source.is_backing() {
            return self.finish();
        }
        if self.refuses_structural_edit() {
            return self.finish(); // no concurrent / re-entrant runs
        }
        // Residual race only: the menu item is hidden while unavailable (the
        // availability probe resolves before any menu can be shown), so this
        // guard fires only if a click slipped in before the probe landed.
        if !self.c.separation_available {
            self.c
                .toast("Source separation is not available in this version.");
            return self.finish();
        }
        // The original to separate + keep: prefer the Reference slot (where
        // the original lives), else the right-clicked track. Backings are
        // single-clip lanes, so the primary clip's file IS the original
        // recording.
        let original = practice.reference.clone().unwrap_or(source);
        let original_path = original
            .primary_clip()
            .map(|c| c.audio_file_path.clone())
            .unwrap_or_default();
        // A lane with no clip (one an older build emptied) has nothing to
        // split.
        if original_path.is_empty() {
            self.c.toast("There is no audio to separate.");
            return self.finish();
        }
        self.c.separation_progress = Some(0.0);
        self.c.separation_cancelled = false;
        self.c.notify();
        if !self.c.take_gate() {
            return self.finish();
        }
        // It runs for minutes, and a quit kills it rather than wait.
        self.c.gate_hold = None;
        let cell = Arc::new(ProgressCell::default());
        self.c.separation_cell = Some(Arc::clone(&cell));
        let separation = Arc::clone(&self.c.separation);
        // Registered on this thread, so a cancel right after reaches it.
        let ticket = separation.begin();
        let path = original_path.clone();
        let sep = Separation {
            original_id: original.id.clone(),
            original_path,
            imported: String::new(),
            dest: String::new(),
            old_accompaniment: None,
            old_reference: None,
            prev_play_reference: false,
            prev_selection: (None, false, None, None, 0),
        };
        self.c.job(
            JobKind::Separate,
            Pending::Edit(Box::new(EditStep::Separated(Box::new(sep)))),
            move || {
                let progress = move |v: f64| cell.set(v);
                Output::Separated(separation.separate_with(
                    ticket,
                    std::path::Path::new(&path),
                    Some(&progress),
                ))
            },
        );
        self.finish()
    }

    fn separated(&mut self, sep: Separation, output: Output) {
        let stems = match output {
            Output::Separated(Ok(stems)) => stems,
            // User aborted before any file work — nothing to undo.
            Output::Separated(Err(SeparationError::Cancelled)) => {
                return self.separation_finished(Ok(()))
            }
            Output::Separated(Err(e)) => {
                return self.separation_finished(Err(Failure::from_separation(&e)))
            }
            other => {
                let f = failure_of(&other)
                    .unwrap_or_else(|| Failure::Other("unexpected job output".into()));
                return self.separation_finished(Err(f));
            }
        };
        // Cancel stays on screen until the backing is in (seconds of import
        // and analysis after the stems, the whole visible run on a cached
        // song), but the service has nothing left to cancel by then.
        if self.c.separation_cancelled {
            return self.separation_finished(Ok(()));
        }
        // Only the instrumental is used; the vocal stem is ignored for now.
        // Same import discipline as every other lane import: the sidecar
        // writes a 44.1 kHz PCM16 WAV, so the import transcodes it ONCE to an
        // engine-streamable WAV — otherwise the separated backing would
        // bypass the disk-streaming feeder and be fully re-decoded into RAM
        // at every project open.
        let source = stems.instrumental_path.to_string_lossy().into_owned();
        self.import_job(source, EditStep::SeparationImported(Box::new(sep)));
    }

    fn separation_imported(&mut self, mut sep: Separation, output: Output) {
        let prepared = match output {
            Output::Imported(Ok(prepared)) => prepared,
            Output::Imported(Err(f)) => return self.separation_finished(Err(f)),
            other => {
                let f = failure_of(&other)
                    .unwrap_or_else(|| Failure::Other("unexpected job output".into()));
                return self.separation_finished(Err(f));
            }
        };
        sep.imported = prepared.imported;
        sep.dest = prepared.dest;
        let analysis = match prepared.analysis {
            Ok(w) => w,
            Err(f) => return self.separation_clean_up(sep, Err(f)),
        };
        // Cancelled while it imported: the import is undone (see above).
        if self.c.separation_cancelled {
            return self.separation_clean_up(sep, Ok(()));
        }
        // Re-read the LIVE practice: notes / lyrics / interpretations may
        // have been edited (and persisted) during the minutes-long
        // separation. Build on the current state so those edits are not
        // clobbered by the pre-await snapshot.
        let Some(cur) = self.c.practice.clone() else {
            return self.separation_clean_up(sep, Ok(()));
        };
        // The ORIGINAL lane is re-read too, not just the practice around it.
        // Renames and note/marker edits are NOT busy-gated, and separation
        // is the longest operation in the app — folding the pre-await
        // snapshot back in would overwrite everything the user added to that
        // lane while it ran (and the save tombstones the notes).
        let live_original =
            if cur.reference.as_ref().map(|r| r.id.as_str()) == Some(sep.original_id.as_str()) {
                cur.reference.clone()
            } else if cur.accompaniment.as_ref().map(|a| a.id.as_str())
                == Some(sep.original_id.as_str())
            {
                cur.accompaniment.clone()
            } else {
                None
            };
        let Some(live_original) = live_original.filter(|o| {
            o.primary_clip().map(|c| c.audio_file_path.as_str()) == Some(sep.original_path.as_str())
        }) else {
            // The lane was replaced or removed while separating: the stems
            // describe audio this project no longer has.
            self.c.toast(
                "The original changed while the backing track was being extracted. Try again.",
            );
            return self.separation_clean_up(sep, Ok(()));
        };
        let base_name = strip_instrumental(&live_original.display_name);
        let instrumental = AudioTrack::new(
            new_id(),
            AudioTrackKind::Accompaniment,
            format!("{base_name} (Instrumental)"),
            DateTime::now(),
        )
        // Where the audio it was separated from sits: at 0, under an
        // Original dragged right, it played early against it.
        .with_audio(
            sep.dest.clone(),
            live_original.primary_clip().map_or(0, |c| c.start_ms),
            analysis.duration_ms,
            analysis.peaks.clone(),
        );
        // Keep the original as the Reference track. If it isn't already the
        // reference (e.g. it was dropped into the accompaniment slot — the
        // ordinary first separation), recreate it with the reference kind so
        // the Original stays available. Only the KIND changes: this is the
        // same lane, so it carries every field over (see rekinded).
        let reference_track = if live_original.is_reference() {
            Arc::clone(&live_original)
        } else {
            Arc::new(rekinded(&live_original, AudioTrackKind::Reference))
        };
        sep.old_accompaniment = cur.accompaniment.clone();
        sep.old_reference = cur.reference.clone();
        sep.prev_play_reference = self.mixer.play_reference();
        // The selection goes back with the flag on a failed save: that
        // save's check ran with the flag flipped, judging the backing lane by
        // the instrumental's slot, and moved a selection off the Original on
        // screen.
        sep.prev_selection = (
            self.c.selected_track_id.clone(),
            self.c.selection_fell,
            self.c.selected_clip_id.clone(),
            self.c.selected_bus_id.clone(),
            self.c.user_selections,
        );
        self.mixer.set_play_reference_silently(false); // sing over the instrumental
        let take_back = TakeBack {
            instrumental_id: instrumental.id.clone(),
            live_original: Arc::clone(&live_original),
            cur_accompaniment: cur.accompaniment.clone(),
            cur_reference: cur.reference.clone(),
            cur_separation_source: cur.separation_source.clone(),
        };
        let next = SongPractice {
            accompaniment: Some(Arc::new(instrumental)),
            reference: Some(reference_track),
            separation_source: Some(sep.original_path.clone()),
            ..(*cur).clone()
        };
        self.c.set_practice(next);
        // Past here nothing reads Cancel: it is taken off the overlay, or
        // pressed during the save it was ignored and the backing replaced.
        self.c.separation_committing = true;
        self.c.notify();
        // Persist BEFORE deleting any old audio, so a failed save can't leave
        // the JSON pointing at files already gone. On failure the import is
        // rolled back.
        self.enqueue_save(
            SaveKind::Separation(Box::new(take_back)),
            SaveThen::Edit(Box::new(EditStep::SeparationSaved(Box::new(sep)))),
        );
    }

    fn separation_saved(&mut self, sep: Separation, result: Result<bool, Failure>) {
        match result {
            Err(f) => self.separation_clean_up(sep, Err(f)),
            Ok(false) => {
                // Restore the pre-separation backing flag AND push it: the
                // failed save already resynced the engine under the flipped
                // flag, so a silent restore left the toggle and the audible
                // backing apart. The take-back changed the lanes after that
                // resync, too.
                self.mixer
                    .set_play_reference_silently(sep.prev_play_reference);
                self.resync(super::persist::ResyncThen::Edit(Box::new(
                    EditStep::SeparationRevertResynced(Box::new(sep)),
                )));
            }
            Ok(true) => {
                // The instrumental is live + persisted. Delete any prior
                // backing files that are no longer referenced — never the kept
                // original or new instrumental. Errors here must NOT roll back
                // the live track (which is why this runs after the import, not
                // inside it).
                let mut queue = VecDeque::new();
                for old in [&sep.old_accompaniment, &sep.old_reference]
                    .into_iter()
                    .flatten()
                {
                    for c in &old.clips {
                        if c.audio_file_path == sep.original_path || c.audio_file_path == sep.dest {
                            continue;
                        }
                        queue.push_back(Doomed::evicting(c.audio_file_path.clone()));
                    }
                }
                // Best-effort: a lingering old file is harmless.
                self.run_deletes(queue, DeleteMode::Continue, EditStep::SeparationOldDeleted);
            }
        }
    }

    fn separation_revert_resynced(&mut self, sep: Separation, result: Result<(), Failure>) {
        if let Err(f) = result {
            return self.separation_clean_up(sep, Err(f));
        }
        // Unless the user picked a lane while the save ran.
        let (track, fell, clip, bus, picks) = sep.prev_selection.clone();
        if self.c.user_selections == picks {
            self.c.selected_track_id = track;
            self.c.selection_fell = fell;
            self.c.selected_clip_id = clip;
            self.c.selected_bus_id = bus;
        }
        self.ensure_selection_analyzed();
        self.c.notify();
        self.c
            .failed("Couldn\u{2019}t save the extracted backing track.");
        self.separation_clean_up(sep, Ok(()));
    }

    /// The separation's import that did not commit is undone (see
    /// `import_clean_up`).
    fn separation_clean_up(&mut self, sep: Separation, outcome: Result<(), Failure>) {
        if sep.dest.is_empty() || self.c.holds_audio(&sep.dest) {
            return self.separation_finished(outcome);
        }
        let mut queue = VecDeque::from([Doomed::plain(sep.dest.clone())]);
        if sep.dest != sep.imported {
            queue.push_back(Doomed::plain(sep.imported.clone()));
        }
        self.run_deletes(
            queue,
            DeleteMode::StopQuietly,
            EditStep::SeparationCleanedUp(outcome),
        );
    }

    fn separation_finished(&mut self, outcome: Result<(), Failure>) {
        self.c.separation_progress = None;
        self.c.separation_cell = None;
        self.c.separation_committing = false;
        self.c.notify();
        // A toast, not a failure that outlives the page: closing the page (or
        // the app) is what stops a separation, and was asked about first
        // (`separation_to_lose`).
        if let Some(f) = self.c.end_gate(outcome) {
            self.c.toast(&f.friendly());
        }
    }

    /// Aborts an in-flight separation (best-effort).
    pub fn cancel_separation(&mut self) {
        if !self.can_cancel_separation() {
            return;
        }
        self.c.separation_cancelled = true;
        self.c.separation.cancel();
    }

    // --- Exporting audio ---------------------------------------------------------------
    // The escape hatch that guarantees audio is never trapped in the app's
    // private container: any track's audio can be copied out to a
    // user-chosen location, sample for sample.

    /// Exports a track's audio to a user-chosen location: a single clip's
    /// file, which IS the lane, byte for byte; several clips as one WAV of
    /// what they play (see `vocara_services::lane_export`).
    #[must_use]
    pub fn export_track_audio(&mut self, track_id: &str) -> Vec<Effect> {
        let practice = self.c.practice.clone();
        let track = self.c.track_by_id(track_id);
        let (Some(practice), Some(track)) = (practice, track) else {
            return self.finish();
        };
        if track.clips.is_empty() {
            self.c.toast("This take has no audio to export yet.");
            return self.finish();
        }
        let noun = crate::ui::song_practice_detail::lane_names::noun(&track);
        let name = |source: &str| {
            AudioExporter::file_name(&practice.title, &track.display_name, source, "")
        };
        if let [clip] = &track.clips[..] {
            let source = &clip.audio_file_path;
            self.export_file(source, &name(source), noun);
            return self.finish();
        }
        let clips: Vec<LaneClip> = track
            .clips
            .iter()
            .map(|c| LaneClip {
                path: c.audio_file_path.clone(),
                start_ms: c.start_ms,
                duration_ms: c.duration_ms,
            })
            .collect();
        // Made of them all, whatever each is.
        let name = name("lane.wav");
        self.export_job(move |exporter| exporter.export_lane(&clips, &name, noun));
        self.finish()
    }

    /// Exports one clip's audio file — the per-clip path for multi-clip
    /// lanes.
    #[must_use]
    pub fn export_clip_audio(&mut self, track_id: &str, clip_id: &str) -> Vec<Effect> {
        let practice = self.c.practice.clone();
        let track = self.c.track_by_id(track_id);
        let (Some(practice), Some(track)) = (practice, track) else {
            return self.finish();
        };
        let Some(clip) = track.clip_by_id(clip_id) else {
            return self.finish();
        };
        // Number the clip when the lane holds several, so exporting two clips
        // of the same take doesn't suggest the same file name twice — by
        // where it sits on the timeline, as the user sees them (by storage
        // order, a clip dropped before the first was "clip 2").
        let mut by_start: Vec<&AudioClip> = track.clips.iter().collect();
        by_start.sort_by_key(|c| c.start_ms);
        let index = by_start.iter().position(|c| c.id == clip_id).unwrap_or(0);
        let suffix = if track.clips.len() > 1 {
            format!(" (clip {})", index + 1)
        } else {
            String::new()
        };
        let name = AudioExporter::file_name(
            &practice.title,
            &track.display_name,
            &clip.audio_file_path,
            &suffix,
        );
        self.export_file(&clip.audio_file_path, &name, "clip");
        self.finish()
    }

    /// Exports `source` (see [`AudioExporter`]).
    fn export_file(&mut self, source: &str, suggested_name: &str, noun: &'static str) {
        let source = source.to_string();
        let suggested_name = suggested_name.to_string();
        self.export_job(move |e| e.export(&source, &suggested_name, noun, "audio"));
    }

    /// Runs `export`; a cancelled save panel is silent, every other outcome
    /// is said.
    fn export_job(&mut self, export: impl FnOnce(&AudioExporter) -> Exported + Send + 'static) {
        let exporter = Arc::clone(&self.c.exporter);
        self.c.job(JobKind::Export, Pending::Export, move || {
            Output::Exported(export(&exporter))
        });
    }

    // --- Takes -------------------------------------------------------------------------

    /// Creates an empty vocal take (a lane with no clip yet) in the active
    /// interpretation and selects it, so the next REC records into it. Its
    /// id goes to whoever asked once its save landed, `None` otherwise (REC
    /// then records nothing).
    pub(super) fn create_empty_vocal_take(&mut self, asked: EmptyTakeFor) {
        let Some(practice) = self.c.practice.clone() else {
            return self.empty_take_answer(asked, None);
        };
        let mut track = AudioTrack::new(
            new_id(),
            AudioTrackKind::Vocal,
            format!("Take {}", self.c.next_take_number()),
            DateTime::now(),
        );
        // The RESOLVED interpretation (what the lanes show), not the raw
        // field: a missing or dangling active id — the integrity repair
        // clears one whose interpretation was deleted on another device —
        // still shows the first interpretation, and a take stamped with the
        // raw value would be filed under no interpretation at all and never
        // appear.
        track.version_id = practice.active_version().map(|v| v.id.clone());
        // The next colour, as a DAW gives each new track, never that of the
        // lane it lands under.
        track.color_value = Some(practice.next_take_color_at(
            practice.vocal_tracks.len(),
            track.version_id.as_deref(),
            None,
        ));
        let track_id = track.id.clone();
        let mut next = (*practice).clone();
        next.vocal_tracks.push(Arc::new(track));
        self.c.set_practice(next);
        self.c.out.push(Effect::TakeAdded {
            id: track_id.clone(),
            imported: false,
        });
        let before = SelectionBefore {
            token: self.c.id(),
            // Not one the selection fell to, which it falls to again.
            track: self.c.picked_track_id().map(str::to_string),
            bus: self.c.selected_bus_id.clone(),
            picks: self.c.user_selections,
        };
        self.c.selection_before_empty_take = Some(before.clone());
        self.c.selected_track_id = Some(track_id.clone());
        self.c.selection_fell = false;
        self.c.selected_bus_id = None; // track and bus selection are exclusive
        self.save(SaveThen::EmptyTake(Box::new(EmptyTake {
            asked,
            track_id,
            before,
        })));
    }

    pub(super) fn empty_take_saved(&mut self, empty: EmptyTake, saved: bool) {
        if saved {
            return self.empty_take_answer(empty.asked, Some(empty.track_id));
        }
        // Not saved, so reverted out of the model: as when a REC drops its
        // empty take, the selection goes back (it had fallen to the first
        // lane).
        if self
            .c
            .selection_before_empty_take
            .as_ref()
            .is_some_and(|b| b.token == empty.before.token)
        {
            self.c.selection_before_empty_take = None;
        }
        // Its failure gives the selection back only with no REC arming (for
        // the "+ New take" button): that start reads the selection as the
        // take to record into, and given back, a take the user meant to be
        // new went into the one selected before.
        let give_back = match empty.asked {
            EmptyTakeFor::Recording(_) => true,
            EmptyTakeFor::NewTake => !self.recording.is_starting_take(),
        };
        if give_back {
            self.restore_selection(&empty.before, &empty.track_id);
        }
        self.empty_take_answer(empty.asked, None);
    }

    fn empty_take_answer(&mut self, asked: EmptyTakeFor, created: Option<String>) {
        match asked {
            EmptyTakeFor::Recording(op) => {
                self.recording_call(|r, h| r.empty_take_created(op, created, h));
            }
            EmptyTakeFor::NewTake => {}
        }
    }

    /// The "+ New take" button: an empty take, selected — the user's own
    /// pick, which a REC start dropping its empty take must not restore over.
    #[must_use]
    pub fn new_take(&mut self) -> Vec<Effect> {
        self.user_selected();
        self.create_empty_vocal_take(EmptyTakeFor::NewTake);
        self.finish()
    }

    /// Drops the empty take a REC created for itself when the start never
    /// armed (cancelled by Stop, or failing), and gives back the selection
    /// it took: the selection otherwise fell back to the first lane, losing
    /// a selected bus or the Original lane the user was on.
    pub(super) fn discard_empty_take(&mut self, op: RecordingOp, track_id: String) {
        let before = self.c.selection_before_empty_take.take();
        // Not delete_track: it refuses while a take is in flight, which the
        // recorder reports this drop as (a REC meanwhile would be refused by
        // the gate). An empty take has no audio to delete.
        if !self.c.take_gate() {
            return self.empty_take_discard_done(op, &track_id, before);
        }
        let Some(cur) = self.c.practice.clone() else {
            self.c.finish_gate(Ok(()));
            return self.empty_take_discard_done(op, &track_id, before);
        };
        let take = cur.vocal_tracks.iter().find(|t| t.id == track_id);
        if take.is_none_or(|t| !t.clips.is_empty()) {
            self.c.finish_gate(Ok(()));
            return self.empty_take_discard_done(op, &track_id, before);
        }
        let next = SongPractice {
            vocal_tracks: cur
                .vocal_tracks
                .iter()
                .filter(|t| t.id != track_id)
                .cloned()
                .collect(),
            ..(*cur).clone()
        };
        self.c.set_practice(next);
        self.save(SaveThen::Edit(Box::new(EditStep::DiscardEmptySaved {
            op,
            track_id,
            before,
        })));
    }

    fn empty_take_discard_done(
        &mut self,
        op: RecordingOp,
        track_id: &str,
        before: Option<SelectionBefore>,
    ) {
        if let Some(before) = before {
            self.restore_selection(&before, track_id);
        }
        let effects = self.recording.empty_take_discarded(op);
        self.apply_recording(effects);
    }

    /// Gives back the selection `before` an empty take `track_id` took, once
    /// that take is gone.
    fn restore_selection(&mut self, before: &SelectionBefore, track_id: &str) {
        if self.c.track_by_id(track_id).is_some() {
            return;
        }
        // Unless the user picked a lane during the arm window: restored over
        // it, their choice was undone (the separation's restore stands down
        // too).
        if self.c.user_selections != before.picks {
            return;
        }
        let bus_exists = before.bus.as_deref().is_some_and(|bus| {
            self.c
                .practice
                .as_deref()
                .is_some_and(|p| p.fx_buses.iter().any(|b| b.id == bus))
        });
        if bus_exists {
            let bus = before.bus.clone();
            self.select_bus(bus.as_deref());
        } else if let Some(track) = before
            .track
            .as_deref()
            .filter(|t| self.c.track_by_id(t).is_some())
        {
            let track = track.to_string();
            self.select_track_inner(&track);
        }
    }

    // --- Track mutations ---------------------------------------------------------------

    #[must_use]
    pub fn delete_track(&mut self, track_id: &str) -> Vec<Effect> {
        self.delete_track_inner(track_id);
        self.finish()
    }

    fn delete_track_inner(&mut self, track_id: &str) {
        if self.c.practice.is_none() {
            return;
        }
        if self.refuses_structural_edit() {
            return; // no concurrent structural edit
        }
        if !self.c.take_gate() {
            return;
        }
        // No awaits happened since the guard, so the model is still live
        // here.
        let Some(cur) = self.c.practice.clone() else {
            return self.c.finish_gate(Ok(()));
        };
        let mut stale = None;
        let mut next = (*cur).clone();
        let doomed: Vec<String> =
            if let Some(acc) = cur.accompaniment.as_ref().filter(|a| a.id == track_id) {
                next.accompaniment = None;
                acc.clips
                    .iter()
                    .map(|c| c.audio_file_path.clone())
                    .collect()
            } else if let Some(r) = cur.reference.as_ref().filter(|r| r.id == track_id) {
                // The original kept for re-extracting the backing goes with
                // it: only the Original lane offers that, so left set it held
                // that audio for good, though the dialog said the audio file is
                // removed.
                stale = cur.separation_source.clone();
                next.reference = None;
                next.separation_source = None;
                r.clips.iter().map(|c| c.audio_file_path.clone()).collect()
            } else {
                // Delete EVERY clip's file — a multi-clip take would otherwise
                // orphan its trailing clips' audio.
                next.vocal_tracks = cur
                    .vocal_tracks
                    .iter()
                    .filter(|t| t.id != track_id)
                    .cloned()
                    .collect();
                cur.vocal_tracks
                    .iter()
                    .filter(|t| t.id == track_id)
                    .flat_map(|t| t.clips.iter().map(|c| c.audio_file_path.clone()))
                    .collect()
            };
        self.c.set_practice(next);
        self.fit_timeline_after_delete();
        // Persist BEFORE deleting any audio, and ONLY delete when the save
        // succeeded — a failed save reverts the model back to referencing
        // these clips, so their files must survive.
        self.save(SaveThen::Edit(Box::new(EditStep::DeleteTrackSaved {
            track_id: track_id.to_string(),
            doomed,
            stale,
        })));
    }

    /// How many of take `track_id`'s notes and technique markers deleting
    /// its clip `clip_id` takes with it: those the clip owns (see
    /// `ClipOwners`), as [`SongPracticeDetailViewModel::delete_clip`] drops
    /// them. What its question counts.
    pub fn clip_marks(&mut self, track_id: &str, clip_id: &str) -> (usize, usize) {
        let Some(track) = self.c.track_by_id(track_id) else {
            return (0, 0);
        };
        self.c.settle_clip_owners();
        let owners = &self.c.clip_owners;
        let notes = track
            .notes
            .iter()
            .filter(|n| owners.owns_note(&track, &n.id, clip_id))
            .count();
        let markers = track
            .technique_markers
            .iter()
            .filter(|m| owners.owns_marker(&track, &m.id, clip_id))
            .count();
        (notes, markers)
    }

    /// Deletes a single clip from a lane (Logic / Cubase style), keeping the
    /// lane and its other clips. The notes and technique markers it owns
    /// (see `ClipOwners`) go with it, as the dialog says. Use
    /// [`SongPracticeDetailViewModel::delete_track`] to remove a whole lane.
    #[must_use]
    pub fn delete_clip(&mut self, track_id: &str, clip_id: &str) -> Vec<Effect> {
        let Some(track) = self.c.track_by_id(track_id) else {
            return self.finish();
        };
        let Some(clip) = track.clip_by_id(clip_id).cloned() else {
            return self.finish();
        };
        // No concurrent structural edit; said, not silently ignored (the menu
        // offers it either way).
        if self.refuses_structural_edit() {
            return self.finish();
        }
        // A backing lane is its one clip: its only clip gone, it stayed as an
        // empty lane nothing could fill (a dropped file went to the takes, as
        // the slot read as taken), with its kept original still set.
        if track.is_backing() {
            self.delete_track_inner(track_id);
            return self.finish();
        }
        if !self.c.take_gate() {
            return self.finish();
        }
        let remaining: Vec<AudioClip> = track
            .clips
            .iter()
            .filter(|c| c.id != clip_id)
            .cloned()
            .collect();
        // Drop the marks the clip owns, wherever another clip of the lane
        // still sounds over them: a clip dropped over another's notes takes
        // its own and leaves those. Kept by where the lane falls silent, a
        // clip's notes over another clip's audio stayed, annotating audio
        // they were never written for. For a kept range that starts before
        // such a gap, clamp its end to the gap's edge so it doesn't overhang
        // it.
        self.c.settle_clip_owners();
        let owners = &self.c.clip_owners;
        let gaps = uncovered_spans(&clip, &remaining);
        let next_gap = |ms: i64| gaps.iter().find(|g| g.0 > ms).map(|g| g.0);
        let kept_notes: Vec<PracticeNote> = track
            .notes
            .iter()
            .filter(|n| !owners.owns_note(&track, &n.id, clip_id))
            .map(|n| match next_gap(n.position_ms) {
                Some(edge) => clamp_note_end(n, edge),
                None => n.clone(),
            })
            .collect();
        let kept_markers: Vec<TechniqueMarker> = track
            .technique_markers
            .iter()
            .filter(|m| !owners.owns_marker(&track, &m.id, clip_id))
            .map(|m| match next_gap(m.position_ms) {
                Some(edge) => clamp_marker_end(m, edge),
                None => m.clone(),
            })
            .collect();
        self.c.update_track(track_id, &|t| AudioTrack {
            clips: remaining.clone(),
            notes: kept_notes.clone(),
            technique_markers: kept_markers.clone(),
            ..t.clone()
        });
        if self.c.selected_clip_id.as_deref() == Some(clip_id) {
            self.c.selected_clip_id = None;
        }
        self.fit_timeline_after_delete();
        // Persist BEFORE deleting the audio, and ONLY delete when the save
        // succeeded — a failed save reverts the model back to referencing
        // this clip, so its file must survive.
        self.save(SaveThen::Edit(Box::new(EditStep::DeleteClipSaved {
            track_id: track_id.to_string(),
            path: clip.audio_file_path,
        })));
        self.finish()
    }

    // --- Clip editing (drag-move, reorder, split, merge, …) --------------------------

    /// Persists a finished drag-move and re-aligns offset-aware playback. A
    /// move changes the lane-relative offsets baked into a multi-clip take's
    /// aggregate analysis (its cache key embeds clip positions, so the old
    /// entry is simply stale) — recompute whatever analysis is on screen for
    /// the new layout. The ensure calls are cheap no-ops for single-clip
    /// takes and cached subjects.
    #[must_use]
    pub fn commit_track_move(&mut self) -> Vec<Effect> {
        self.c.moving_live.clear();
        self.c.clip_riders = None;
        self.save(SaveThen::CommitMove);
        self.finish()
    }

    /// Moves a single clip along the timeline live (model only) while
    /// dragging, and with it the notes and technique markers it owns (see
    /// `ClipRiders` and `ClipOwners`). Persist once on release with
    /// [`SongPracticeDetailViewModel::commit_track_move`], which saves the
    /// clip and its notes together, as the lane shows them all along.
    pub fn move_clip_start_live(&mut self, track_id: &str, clip_id: &str, start_ms: i64) {
        let Some(track) = self.c.track_by_id(track_id) else {
            return;
        };
        let Some(clip) = track.clip_by_id(clip_id) else {
            return;
        };
        self.c.moving_live.insert(track_id.to_string());
        let timeline = self
            .c
            .practice
            .as_deref()
            .map_or(0, |p| p.timeline_duration_ms);
        let max_start =
            vocara_model::util::dart_num::clamp_i64(timeline - clip.duration_ms, 0, timeline);
        let clamped = vocara_model::util::dart_num::clamp_i64(start_ms, 0, max_start);
        if clip.start_ms == clamped {
            return;
        }
        // Taken on the drag's first move, while the clip is still where the
        // drag found it.
        let riders = match self.c.clip_riders.take() {
            Some(r) if r.track_id == track_id && r.clip_id == clip_id => r,
            _ => {
                self.c.settle_clip_owners();
                match ClipRiders::of(&track, clip_id, &self.c.clip_owners) {
                    Some(r) => r,
                    None => return,
                }
            }
        };
        let delta = clamped - riders.start_ms;
        let clip_id = clip_id.to_string();
        self.c.update_track(track_id, &|t| AudioTrack {
            clips: t
                .clips
                .iter()
                .map(|c| {
                    if c.id == clip_id {
                        AudioClip {
                            start_ms: clamped,
                            ..c.clone()
                        }
                    } else {
                        c.clone()
                    }
                })
                .collect(),
            notes: riders.moved_notes(&t.notes, delta, timeline),
            technique_markers: riders.moved_markers(&t.technique_markers, delta, timeline),
            ..t.clone()
        });
        self.c.clip_riders = Some(riders);
        self.c.notify();
    }

    /// Moves the dragged vocal take into the lane currently held by
    /// `target_id` (drag-and-drop reorder) — "move to a different track" in
    /// our one-clip-per-lane model.
    #[must_use]
    pub fn move_vocal_track_to_lane_of(
        &mut self,
        dragged_id: &str,
        target_id: &str,
    ) -> Vec<Effect> {
        let Some(practice) = self.c.practice.clone() else {
            return self.finish();
        };
        if dragged_id == target_id {
            return self.finish();
        }
        let mut list = practice.vocal_tracks.clone();
        let from = list.iter().position(|t| t.id == dragged_id);
        let to = list.iter().position(|t| t.id == target_id);
        let (Some(from), Some(to)) = (from, to) else {
            return self.finish();
        };
        let moved = list.remove(from);
        list.insert(to, moved);
        self.c.set_practice(SongPractice {
            vocal_tracks: list,
            ..(*practice).clone()
        });
        self.save(SaveThen::Nothing);
        self.finish()
    }

    /// Retitles the practice (the toolbar title's double click), saved as
    /// every edit is; a blank or unchanged title changes nothing.
    #[must_use]
    pub fn rename_practice(&mut self, title: &str) -> Vec<Effect> {
        let trimmed = name::one_line(title);
        let Some(practice) = self.c.practice.clone() else {
            return self.finish();
        };
        if trimmed.is_empty() || trimmed == practice.title {
            return self.finish();
        }
        self.c.set_practice(SongPractice {
            title: trimmed,
            ..(*practice).clone()
        });
        self.save(SaveThen::Nothing);
        self.finish()
    }

    #[must_use]
    pub fn rename_track(&mut self, track_id: &str, new_name: &str) -> Vec<Effect> {
        let trimmed = name::one_line(new_name);
        if trimmed.is_empty() {
            return self.finish();
        }
        self.c.update_track(track_id, &|t| AudioTrack {
            display_name: trimmed.clone(),
            ..t.clone()
        });
        self.save(SaveThen::Nothing);
        self.finish()
    }

    /// Sets a track's custom lane tint (ARGB). `None` resets to the default.
    #[must_use]
    pub fn set_track_color(&mut self, track_id: &str, color_value: Option<i64>) -> Vec<Effect> {
        self.c.update_track(track_id, &|t| AudioTrack {
            color_value,
            ..t.clone()
        });
        self.save(SaveThen::Nothing);
        self.finish()
    }

    /// Copies a vocal take (audio + notes) into a new lane below it, after
    /// its earlier copies.
    #[must_use]
    pub fn duplicate_track(&mut self, track_id: &str) -> Vec<Effect> {
        let src = self.c.track_by_id(track_id);
        let Some(src) = src.filter(|s| self.c.practice.is_some() && !s.is_backing()) else {
            return self.finish();
        };
        // No concurrent structural edit; said, not silently ignored (the menu
        // offers it either way).
        if self.refuses_structural_edit() {
            return self.finish();
        }
        if !self.c.take_gate() {
            return self.finish();
        }
        // Copy EVERY clip's file (not just the primary) to a fresh path and
        // give it a fresh id, so the duplicate is fully independent: a later
        // delete of the source (or the copy) must never touch the other's
        // audio, and reused clip PKs would collide on insert and roll the
        // whole save back.
        let clips: Vec<AudioClip> = src.clips.clone();
        let pairs: Vec<(String, String)> = clips
            .iter()
            .map(|c| (c.id.clone(), c.audio_file_path.clone()))
            .collect();
        let edits = Arc::clone(&self.c.edits);
        let analyze = Arc::clone(&self.c.analyze);
        let repo = Arc::clone(&self.c.repository);
        let practice_id = self.c.practice_id.clone();
        let paths: Vec<String> = clips.iter().map(|c| c.audio_file_path.clone()).collect();
        let is_drawn = |path: &&String| self.c.drawn.contains_key(*path);
        let mut altered: HashSet<String> = paths.iter().filter(is_drawn).cloned().collect();
        self.c.job(
            JobKind::Duplicate,
            Pending::Edit(Box::new(EditStep::DuplicateCopied {
                track_id: track_id.to_string(),
                clips,
                picks: self.c.user_selections,
            })),
            move || {
                altered.extend(repo.perhaps_altered(&paths).unwrap_or_default());
                let copied =
                    jobs::duplicate_clips(&*edits, &*analyze, &practice_id, &pairs, &altered);
                Output::Duplicated(copied)
            },
        );
        self.finish()
    }

    /// Selects a take's saved copy, as a bus's is: the source stayed
    /// selected, so what was done next went to it. Unless the user picked
    /// something since they asked (at `picks` selections), or shows another
    /// interpretation now.
    fn select_copy(&mut self, copy_id: &str, picks: u64) {
        let listed = self.c.practice.as_deref().is_some_and(|p| {
            p.active_vocal_tracks()
                .iter()
                .any(|t| t.id.as_str() == copy_id)
        });
        if listed && self.c.user_selections == picks {
            self.select_track_inner(copy_id);
            // It can be below what the lanes show, as the last take's is.
            self.c.out.push(Effect::TakeAdded {
                id: copy_id.to_string(),
                imported: false,
            });
        }
    }

    fn duplicate_copied(
        &mut self,
        track_id: &str,
        clips: &[AudioClip],
        picks: u64,
        output: Output,
    ) {
        let duplicated = match output {
            Output::Duplicated(d) => d,
            other => {
                let f = failure_of(&other)
                    .unwrap_or_else(|| Failure::Other("unexpected job output".into()));
                return self.c.finish_gate(Err(f));
            }
        };
        // Each copy by the source clip it was made from.
        let mut copy_of: HashMap<String, AudioClip> = HashMap::new();
        let mut copies = Vec::new();
        for (clip_id, dest) in &duplicated.copies {
            if let Some(c) = clips.iter().find(|c| &c.id == clip_id) {
                let (duration_ms, waveform_peaks) = match duplicated.measured.get(clip_id) {
                    Some(Some(w)) => (w.duration_ms, w.peaks.clone()),
                    Some(None) => (c.duration_ms, Vec::new()),
                    None => (c.duration_ms, c.waveform_peaks.clone()),
                };
                copy_of.insert(
                    clip_id.clone(),
                    AudioClip {
                        id: new_id(),
                        audio_file_path: dest.clone(),
                        duration_ms,
                        start_ms: c.start_ms,
                        waveform_peaks,
                    },
                );
            }
            copies.push(dest.clone());
        }
        // A multi-clip lane can fail part way through (disk full on the
        // second file), and the copies that already landed are then
        // orphaned in edits/ with nothing referencing them. Undo them on the
        // way out instead of leaving them for the next healthy boot's sweep.
        // Never let a cleanup failure replace the failure that caused it: the
        // copy error is what the user needs to see (disk full), a delete that
        // also failed only leaks a file the boot sweep collects.
        if let Some(f) = duplicated.failure {
            let queue = copies.into_iter().map(Doomed::unless_held).collect();
            return self.run_deletes(
                queue,
                DeleteMode::StopQuietly,
                EditStep::DuplicateDiscarded(Err(f)),
            );
        }
        let discard = |vm: &mut Self, copies: Vec<String>| {
            let queue = copies.into_iter().map(Doomed::unless_held).collect();
            vm.run_deletes(
                queue,
                DeleteMode::Propagate,
                EditStep::DuplicateDiscarded(Ok(())),
            );
        };
        // Re-read the LIVE practice after the file copies so a take
        // recorded/imported meanwhile isn't dropped by a stale-snapshot
        // rebuild.
        let Some(cur) = self.c.practice.clone() else {
            return discard(self, copies);
        };
        let mut list = cur.vocal_tracks.clone();
        let Some(idx) = list.iter().position(|t| t.id == track_id) else {
            return discard(self, copies); // source removed during the copy
        };
        // The copy is of the lane as it is now, as split and merge rebuild
        // theirs: built from the pre-copy snapshot, it missed a rename, a
        // note or a clip drag made while the files copied, and kept the bus
        // and sends of a bus deleted meanwhile.
        let live = Arc::clone(&list[idx]);
        // Numbered past the names of the takes listed with it, as a bus's
        // copy is: a second duplicate was "Take 1 copy" again. Those of the
        // active interpretation include a take whose own interpretation is
        // gone ([`SongPractice::lists_take`]), which shows among them.
        let beside = listed_beside(&cur, &live);
        let display_name = name::copy_name(
            &live.display_name,
            list.iter()
                .filter(|t| beside(t))
                .map(|t| t.display_name.as_str()),
        );
        // After the source's copies listed right under it, so they read in
        // the order they were made: each went right under the source, the
        // second copy above the first. A lane is one of them by its name,
        // or, renamed since ("Harmony"), by holding the source's audio:
        // stopping at a renamed copy put the next copy above the older ones
        // under it. Only the lanes right under the source: a copy dragged
        // away to the bottom took the next copy far from its source.
        let mut at = idx + 1;
        for (i, t) in list.iter().enumerate().skip(idx + 1) {
            if !beside(t) {
                continue;
            }
            if !name::is_copy_name(&live.display_name, &t.display_name) && !same_audio(&live, t) {
                break;
            }
            at = i + 1;
        }
        let copy = AudioTrack {
            id: new_id(),
            display_name,
            created_at: DateTime::now(),
            // A new take: the next colour, never its source's nor that of a
            // lane beside it, so the copy tells apart from them. The next
            // colour alone came round to the source's for a second copy.
            color_value: Some(cur.next_take_color_at(at, live.version_id.as_deref(), Some(&live))),
            clips: live
                .clips
                .iter()
                .filter_map(|c| {
                    copy_of.get(&c.id).map(|copied| AudioClip {
                        start_ms: c.start_ms,
                        ..copied.clone()
                    })
                })
                .collect(),
            // Fresh note/marker ids too: unlike split/merge the SOURCE take
            // survives, so its child rows stay LIVE holding these ids —
            // copying them verbatim onto the new track id would collide on
            // the notes/markers primary key and roll the whole save back.
            notes: live
                .notes
                .iter()
                .map(|n| PracticeNote {
                    id: new_id(),
                    ..n.clone()
                })
                .collect(),
            technique_markers: live
                .technique_markers
                .iter()
                .map(|m| TechniqueMarker {
                    id: new_id(),
                    ..m.clone()
                })
                .collect(),
            ..(*live).clone()
        };
        let copy_id = copy.id.clone();
        list.insert(at, Arc::new(copy));
        self.c.set_practice(SongPractice {
            vocal_tracks: list,
            ..(*cur).clone()
        });
        self.save(SaveThen::Edit(Box::new(EditStep::DuplicateSaved {
            copies,
            copy_id,
            picks,
        })));
    }

    /// Where `track` is split with the playhead where it is, and the clips cut
    /// there (see [`split_at`]).
    fn split_point(&self, track: &AudioTrack) -> Option<(i64, Vec<AudioClip>)> {
        let playhead = i64::try_from(self.position().as_millis()).unwrap_or(i64::MAX);
        split_at(&track.clips, playhead)
    }

    /// Whether [`Self::split_track_at_playhead`] is worth offering for
    /// `track` now: not with the playhead before or after its audio, or at
    /// an edge of a clip of it, nor for an empty take.
    pub fn offers_split(&self, track: &AudioTrack) -> bool {
        self.split_point(track).is_some()
    }

    /// Splits a vocal take at the playhead into two takes: the clips before
    /// it stay, the ones after it go to the second, and one under it is cut
    /// in two. Each clip stays at its time; notes follow whichever side they
    /// fall on.
    #[must_use]
    pub fn split_track_at_playhead(&mut self, track_id: &str) -> Vec<Effect> {
        let src = self.c.track_by_id(track_id);
        let Some(src) = src.filter(|s| self.c.practice.is_some() && !s.is_backing()) else {
            return self.finish();
        };
        // No concurrent structural edit; said, not silently ignored (the menu
        // offers it either way).
        if self.refuses_structural_edit() {
            return self.finish();
        }
        if src.clips.is_empty() {
            // Told to move the playhead onto a region the empty take does not
            // have.
            self.c.toast("An empty take has no audio to split.");
            return self.finish();
        }
        let Some((at_ms, cuts)) = self.split_point(&src) else {
            self.c.toast(if src.clips.len() > 1 {
                "Move the playhead between two clips of the take, or inside one of them, away \
                 from its ends, to split it."
            } else {
                "Move the playhead inside the take, away from its ends, to split it."
            });
            return self.finish();
        };
        if !self.c.take_gate() {
            return self.finish();
        }
        let sources: Vec<(String, i64)> = cuts
            .iter()
            .map(|c| (c.audio_file_path.clone(), at_ms - c.start_ms))
            .collect();
        let split = Split {
            src,
            at_ms,
            cuts: cuts
                .into_iter()
                .map(|clip| CutClip {
                    clip,
                    first: String::new(),
                    second: String::new(),
                })
                .collect(),
            second_id: new_id(),
            selected: (None, false, None, 0),
            moved_keys: Vec::new(),
        };
        if sources.is_empty() {
            // In a gap: no audio is cut.
            self.split_placed(split, Vec::new());
            return self.finish();
        }
        let edits = Arc::clone(&self.c.edits);
        let practice_id = self.c.practice_id.clone();
        self.c.job(
            JobKind::Split,
            Pending::Edit(Box::new(EditStep::SplitCut(Box::new(split)))),
            move || {
                let mut parts = Vec::new();
                for (source, split_file_ms) in &sources {
                    match edits.split_wav(&practice_id, source, *split_file_ms) {
                        Ok(p) => parts.push((p.first_path, p.second_path)),
                        Err(e) => return Output::Split(parts, Some(Failure::from_edit(&e))),
                    }
                }
                Output::Split(parts, None)
            },
        );
        self.finish()
    }

    fn split_cut(&mut self, mut split: Split, output: Output) {
        let (parts, failed) = match output {
            Output::Split(parts, failed) => (parts, failed),
            other => {
                let f = failure_of(&other)
                    .unwrap_or_else(|| Failure::Other("unexpected job output".into()));
                return self.split_finished(&split.src.id, Err(f));
            }
        };
        // Until the model takes the new files, every way out (an analysis
        // that throws, the practice or take gone meanwhile) discards them
        // rather than leave them in edits/ until the next boot's sweep.
        for (cut, (first, second)) in split.cuts.iter_mut().zip(&parts) {
            cut.first.clone_from(first);
            cut.second.clone_from(second);
        }
        if let Some(f) = failed {
            return self.split_discard(split, Err(f));
        }
        let analyze = Arc::clone(&self.c.analyze);
        self.c.job(
            JobKind::Analyze,
            Pending::Edit(Box::new(EditStep::SplitAnalyzed(Box::new(split)))),
            move || {
                let halves = parts.iter().map(|(first, second)| {
                    let first = jobs::analyze_said(&*analyze, first)?;
                    Ok((first, jobs::analyze_said(&*analyze, second)?))
                });
                Output::Halves(halves.collect())
            },
        );
    }

    fn split_discard(&mut self, split: Split, outcome: Result<(), Failure>) {
        let made = split.cuts.iter().flat_map(|c| [&c.first, &c.second]);
        let paths = made.filter(|p| !p.is_empty()).cloned().collect();
        self.discard_quietly(paths, EditStep::SplitDiscarded(Box::new(split), outcome));
    }

    fn split_analyzed(&mut self, split: Split, output: Output) {
        match output {
            Output::Halves(Ok(halves)) => self.split_placed(split, halves),
            Output::Halves(Err(f)) => self.split_discard(split, Err(f)),
            other => {
                let f = failure_of(&other)
                    .unwrap_or_else(|| Failure::Other("unexpected job output".into()));
                self.split_discard(split, Err(f));
            }
        }
    }

    /// Puts what lies after the cut on a lane of its own, in the LIVE model:
    /// `halves` has the waveforms of each cut clip's two parts.
    fn split_placed(&mut self, mut split: Split, halves: Vec<(WaveformResult, WaveformResult)>) {
        // Re-read the LIVE practice after the split/analyze awaits so a take
        // recorded/imported meanwhile isn't dropped by a stale-snapshot
        // rebuild.
        let Some(cur) = self.c.practice.clone() else {
            return self.split_discard(split, Ok(()));
        };
        let track_id = split.src.id.clone();
        let mut list = cur.vocal_tracks.clone();
        let Some(idx) = list.iter().position(|t| t.id == track_id) else {
            return self.split_discard(split, Ok(())); // source removed during the split
        };
        // Rebuild both halves from the LIVE take, not the pre-await snapshot:
        // renames and note/marker edits are NOT busy-gated, so one landing
        // during those awaits would be overwritten here — and a note added
        // meanwhile would be missing from the desired list, which the save
        // tombstones.
        let live = Arc::clone(&list[idx]);
        // The CLIPS are re-read live too: a drag is not busy-gated either,
        // and it moves a clip without touching its file. A file was cut at
        // an offset INTO its clip, so both parts (and the cut) follow the
        // clip to where it sits now — rebuilding from the snapshot snapped it
        // back.
        let mut cut_ms = split.at_ms;
        for cut in &split.cuts {
            match live.clip_by_id(&cut.clip.id) {
                Some(c) if c.audio_file_path == cut.clip.audio_file_path => {
                    cut_ms = split.at_ms + c.start_ms - cut.clip.start_ms;
                }
                // The lane's audio changed underneath (no gated path does
                // this today): abandon the split rather than write halves cut
                // from a stale file.
                _ => return self.split_discard(split, Ok(())),
            }
        }
        let second_id = split.second_id.clone();
        let (mut first_clips, mut second_clips) = (Vec::new(), Vec::new());
        // The new clips: (their take, the clip each was made from, its id).
        let mut made: Vec<(String, String, String)> = Vec::new();
        for c in &live.clips {
            let cut = split.cuts.iter().zip(&halves);
            let cut = cut.into_iter().find(|(cut, _)| cut.clip.id == c.id);
            if let Some((cut, (first, second))) = cut {
                // The surviving take keeps its lane, but its clip is a NEW
                // row. Never re-point a clip id at a different file: the
                // reconcile would overwrite the row's asset in place, leaving
                // nothing that references the original recording, and the next
                // boot's recovery would adopt its staging WAV as a whole
                // "(recovered)" take beside the two halves. A fresh id
                // tombstones the old row, which keeps its asset referenced.
                let id = new_id();
                made.push((track_id.clone(), c.id.clone(), id.clone()));
                first_clips.push(AudioClip {
                    id,
                    audio_file_path: cut.first.clone(),
                    duration_ms: first.duration_ms,
                    start_ms: c.start_ms,
                    waveform_peaks: first.peaks.clone(),
                });
                let id = new_id();
                made.push((second_id.clone(), c.id.clone(), id.clone()));
                // It ends where the clip did. At 44.1 kHz a cut is not on a
                // whole millisecond, and measured anew the rest came out one
                // longer or shorter here and there: over the clip that
                // follows, or short of it.
                let left = c.duration_ms - (split.at_ms - cut.clip.start_ms);
                let rounded = (second.duration_ms - left).abs() == 1;
                second_clips.push(AudioClip {
                    id,
                    audio_file_path: cut.second.clone(),
                    duration_ms: if rounded { left } else { second.duration_ms },
                    start_ms: c.start_ms + split.at_ms - cut.clip.start_ms,
                    waveform_peaks: second.peaks.clone(),
                });
                continue;
            }
            // By where it lay when the split was asked for, dragged over the
            // cut since or not.
            let asked = split.src.clip_by_id(&c.id).unwrap_or(c);
            if asked.start_ms < split.at_ms {
                first_clips.push(c.clone());
            } else {
                // A FRESH clip id, as every row that changes takes gets:
                // the first take's rows keep theirs, and a clip id of both
                // would roll the save transaction back on the duplicate
                // INSERT, silently losing the split.
                let id = new_id();
                made.push((second_id.clone(), c.id.clone(), id.clone()));
                second_clips.push(AudioClip { id, ..c.clone() });
            }
        }
        let first = AudioTrack {
            clips: first_clips,
            // Markers stay with the half their start falls in; a range
            // straddling the cut is clamped so it doesn't dangle past the
            // shortened take.
            notes: live
                .notes
                .iter()
                .filter(|n| n.position_ms < cut_ms)
                .map(|n| clamp_note_end(n, cut_ms))
                .collect(),
            technique_markers: live
                .technique_markers
                .iter()
                .filter(|m| m.position_ms < cut_ms)
                .map(|m| clamp_marker_end(m, cut_ms))
                .collect(),
            ..(*live).clone()
        };
        let mut moved_keys = Vec::new();
        let mut move_to = |vm: &mut Self, old_id: &str| -> String {
            let fresh = new_id();
            moved_keys.push((track_id.clone(), old_id.to_string()));
            vm.c.moved_marks.insert(
                (track_id.clone(), old_id.to_string()),
                (second_id.clone(), fresh.clone()),
            );
            fresh
        };
        // Relocating notes/markers onto a NEW track id needs fresh ids: the
        // source track is tombstoned (its child rows soft-deleted) but still
        // holds these ids, so reusing them would collide on insert and roll
        // the whole save back.
        let mut second_notes = Vec::new();
        for n in live.notes.iter().filter(|n| n.position_ms >= cut_ms) {
            let id = move_to(self, &n.id);
            second_notes.push(PracticeNote { id, ..n.clone() });
        }
        let mut second_markers = Vec::new();
        for m in live
            .technique_markers
            .iter()
            .filter(|m| m.position_ms >= cut_ms)
        {
            let id = move_to(self, &m.id);
            second_markers.push(TechniqueMarker { id, ..m.clone() });
        }
        let beside = listed_beside(&cur, &live);
        let taken = list.iter().filter(|t| beside(t));
        let second_name =
            name::second_half_name(&live.display_name, taken.map(|t| t.display_name.as_str()));
        let second = AudioTrack {
            id: second_id.clone(),
            clips: second_clips,
            notes: second_notes,
            technique_markers: second_markers,
            display_name: second_name,
            created_at: DateTime::now(),
            // A new take: the next colour, as every new take gets, never
            // the first half's (its source's) under which it lands, nor
            // that of the lane it lands above.
            color_value: Some(cur.next_take_color_at(
                idx + 1,
                live.version_id.as_deref(),
                Some(&live),
            )),
            ..(*live).clone()
        };
        list[idx] = Arc::new(first);
        list.insert(idx + 1, Arc::new(second));
        self.c.set_practice(SongPractice {
            vocal_tracks: list,
            ..(*cur).clone()
        });
        // Out of view, its audio seemed to be gone from the take that is not.
        self.c.out.push(Effect::TakeAdded {
            id: second_id.clone(),
            imported: false,
        });
        // A selected clip stays selected: a cut one as its first part, one
        // that went to the new take there.
        split.selected = (
            self.c.selected_track_id.clone(),
            self.c.selection_fell,
            self.c.selected_clip_id.clone(),
            self.c.user_selections,
        );
        let selected = split.selected.2.as_deref();
        let now = made
            .iter()
            .find(|(_, from, _)| Some(from.as_str()) == selected);
        if let Some((on, _, to)) = now {
            self.c.selected_track_id = Some(on.clone());
            self.c.selected_clip_id = Some(to.clone());
        }
        // Every part is the clip's audio, where it was.
        let moved = self.c.moved_pairs(&moved_keys);
        self.c.carry_clip_owners(&moved, &made);
        split.moved_keys = moved_keys;
        // Persist BEFORE deleting any old audio, so a failed save can't leave
        // the model pointing at a file that's already gone.
        self.save(SaveThen::Edit(Box::new(EditStep::SplitSaved(Box::new(
            split,
        )))));
    }

    fn split_saved(&mut self, split: Split, result: Result<bool, Failure>) {
        match result {
            Err(f) => self.split_finished(&split.src.id, Err(f)),
            Ok(true) => {
                let cut = split.cuts.iter().map(|c| c.clip.audio_file_path.clone());
                let queue = cut.map(Doomed::evicting).collect();
                self.run_deletes(
                    queue,
                    DeleteMode::Propagate,
                    EditStep::SplitOriginalDeleted(Box::new(split)),
                );
            }
            // Nothing could be read to revert to: the take stays split, for
            // the next save to store.
            Ok(false) if self.c.track_by_id(&split.second_id).is_some() => {
                self.split_discard(split, Ok(()));
            }
            Ok(false) => {
                // The failed save reverted the model to the original take, so
                // the parts are orphans — clean them up instead. The
                // selection goes back with it, unless the user moved it
                // meanwhile: the revert has let go of a clip or a lane only
                // the split made.
                let (track, fell, clip, picks) = split.selected.clone();
                if self.c.user_selections == picks {
                    self.c.selected_track_id = track;
                    self.c.selection_fell = fell;
                    self.c.selected_clip_id = clip;
                    self.ensure_selection_analyzed();
                }
                for key in &split.moved_keys {
                    self.c.moved_marks.remove(key);
                }
                self.split_discard(split, Ok(()));
            }
        }
    }

    fn split_finished(&mut self, track_id: &str, outcome: Result<(), Failure>) {
        self.c.finish_gate(outcome);
        // The surviving take keeps its id but now plays a new file.
        self.analysis_call(|a, h| a.on_track_audio_changed(track_id, h));
    }

    /// The take "Merge with take below" merges `track_id` with: the next one
    /// in the VISIBLE (active-interpretation) order, the list the menu's row
    /// is gated on. The next take in the FULL list could belong to a
    /// DIFFERENT interpretation.
    fn take_below(&self, track_id: &str) -> Option<Arc<AudioTrack>> {
        let visible = self.c.practice.as_deref()?.active_vocal_tracks();
        let at = visible.iter().position(|t| t.id == track_id)?;
        visible.get(at + 1).cloned()
    }

    /// What merging `track_id` with the take below it asks first: the merged
    /// lane has one mix, the upper take's, so where the lower take's differs
    /// its audio would sound different, and its settings are gone. `None`
    /// where they are the same, and where the merge is refused anyway
    /// ([`SongPracticeDetailViewModel::merge_track_down`] says why).
    pub fn merge_question(&self, track_id: &str) -> Option<MergeQuestion> {
        let practice = self.c.practice.as_deref()?;
        let top = self.c.track_by_id(track_id)?;
        let bottom = self.take_below(track_id)?;
        if merge_refusal(&top, &bottom).is_some() || !mix_differs(practice, &top, &bottom) {
            return None;
        }
        Some(MergeQuestion {
            top_id: top.id.clone(),
            top_name: top.display_name.clone(),
            bottom_id: bottom.id.clone(),
            bottom_name: bottom.display_name.clone(),
        })
    }

    /// Merges the two takes `asked` named, once the user said yes. Another
    /// take can lie below by then (a sync): not asked about, it is not
    /// merged.
    #[must_use]
    pub fn merge_asked(&mut self, asked: &MergeQuestion) -> Vec<Effect> {
        if self.take_below(&asked.top_id).map(|t| t.id.clone()) != Some(asked.bottom_id.clone()) {
            self.c
                .toast("The takes have changed since. Nothing was merged.");
            return self.finish();
        }
        self.merge_track_down(&asked.top_id)
    }

    /// Merges a vocal take with the take in the lane below it: every clip of
    /// both goes on the upper take's lane, at the time it has, with the lower
    /// take's notes and technique markers. No audio is moved or rewritten, so
    /// what plays where stays as it was. (Their two files were joined end to
    /// end whatever their places: two takes over the same backing came out
    /// one after the other, the second out of time with the song.) Clips of
    /// the two that overlap are refused: of overlapping clips a lane plays
    /// only the top one (`lane_visible_spans`), so one performance would
    /// fall silent under the other.
    ///
    /// Clips that touch across the two, a split's halves, become one clip
    /// again: the inverse of split.
    ///
    /// The merged lane has the upper take's mixer settings; where the lower
    /// take's differ, the screen asks first
    /// ([`SongPracticeDetailViewModel::merge_question`]).
    #[must_use]
    pub fn merge_track_down(&mut self, track_id: &str) -> Vec<Effect> {
        // No concurrent structural edit; said, not silently ignored (the menu
        // offers it either way).
        if self.c.practice.is_none() || self.refuses_structural_edit() {
            return self.finish();
        }
        let (Some(top), Some(bottom)) = (self.c.track_by_id(track_id), self.take_below(track_id))
        else {
            self.c.toast("No take below to merge with.");
            return self.finish();
        };
        if let Some(why) = merge_refusal(&top, &bottom) {
            self.c.toast(&why);
            return self.finish();
        }
        if !self.c.take_gate() {
            return self.finish();
        }
        let merge = Merge {
            top_id: top.id.clone(),
            bottom_id: bottom.id.clone(),
            halves: split_halves(&top.clips, &bottom.clips),
            joins: Vec::new(),
            moved_track: false,
            moved_clip: None,
            moved_keys: Vec::new(),
        };
        self.join_halves(merge);
        self.finish()
    }

    /// Joins the next two clips that touch into one file, then the ones after
    /// them, then places what there is. Only files whose bytes join as they
    /// are, the first ending just where the second starts: nothing is
    /// re-encoded, or moved. The others stay clips of their own.
    fn join_halves(&mut self, merge: Merge) {
        let Some((first, second)) = merge.halves.front() else {
            return self.merge_placed(merge);
        };
        // By the first file's real length: one measured by an earlier build is
        // stored up to 10 ms short, and its split's halves read as apart by
        // that much.
        let apart_ms = second.start_ms - first.start_ms;
        let edits = Arc::clone(&self.c.edits);
        let analyze = Arc::clone(&self.c.analyze);
        let practice_id = self.c.practice_id.clone();
        let (a, b) = (
            first.audio_file_path.clone(),
            second.audio_file_path.clone(),
        );
        self.c.job(
            JobKind::Merge,
            Pending::Edit(Box::new(EditStep::MergeJoined(Box::new(merge)))),
            move || {
                if !edits.splices(&a, &b, apart_ms) {
                    return Output::Merged(Ok(None));
                }
                Output::Merged(
                    edits
                        .concat_wav(&practice_id, &a, &b)
                        .map(|path| {
                            let analysis = jobs::analyze_said(&*analyze, &path);
                            Some(JoinedFile { path, analysis })
                        })
                        .map_err(|e| Failure::from_edit(&e)),
                )
            },
        );
    }

    /// Ends a merge, first discarding the files it made (those the model does
    /// not play).
    fn merge_discard(&mut self, merge: Merge, outcome: Result<(), Failure>) {
        let made = merge.joins.iter().map(|j| j.clip.audio_file_path.clone());
        self.discard_quietly(
            made.collect(),
            EditStep::MergeDiscarded(Box::new(merge), outcome),
        );
    }

    fn merge_joined(&mut self, mut merge: Merge, output: Output) {
        let made = match output {
            Output::Merged(Ok(made)) => made,
            Output::Merged(Err(f)) => return self.merge_discard(merge, Err(f)),
            other => {
                let f = failure_of(&other)
                    .unwrap_or_else(|| Failure::Other("unexpected job output".into()));
                return self.merge_discard(merge, Err(f));
            }
        };
        let halves = merge.halves.pop_front();
        if let (Some(JoinedFile { path, analysis }), Some((first, second))) = (made, halves) {
            // Until the model takes the new file, every way out discards it.
            let (duration_ms, waveform_peaks, failed) = match analysis {
                Ok(w) => (w.duration_ms, w.peaks, None),
                Err(f) => (0, Vec::new(), Some(f)),
            };
            merge.joins.push(Join {
                clip: AudioClip {
                    id: new_id(),
                    audio_file_path: path,
                    duration_ms,
                    start_ms: first.start_ms,
                    waveform_peaks,
                },
                first,
                second,
                used: false,
            });
            if let Some(f) = failed {
                return self.merge_discard(merge, Err(f));
            }
        }
        self.join_halves(merge);
    }

    /// Puts both takes' audio on the upper one's lane, as they are in the
    /// LIVE model: each clip as it is, or the one two of them were joined
    /// into.
    fn merge_placed(&mut self, mut merge: Merge) {
        // Re-read the LIVE practice after the join's wait, so the merge never
        // rebuilds from a stale snapshot and drops a take recorded or
        // imported meanwhile. Renames, note and marker edits and clip drags
        // are NOT busy-gated either: folding the pre-await lanes in would
        // overwrite one that landed during the wait (and a note added
        // meanwhile, absent from the desired list, is tombstoned by the
        // save).
        let Some(cur) = self.c.practice.clone() else {
            return self.merge_discard(merge, Ok(()));
        };
        let mut list = cur.vocal_tracks.clone();
        let idx = list.iter().position(|t| t.id == merge.top_id);
        let bottom_idx = list.iter().position(|t| t.id == merge.bottom_id);
        let (Some(idx), Some(bottom_idx)) = (idx, bottom_idx) else {
            return self.merge_discard(merge, Ok(()));
        };
        let (top, bottom) = (Arc::clone(&list[idx]), Arc::clone(&list[bottom_idx]));
        // A drag during the wait can have put one clip over the other.
        if let Some(why) = merge_refusal(&top, &bottom) {
            self.c.toast(&why);
            return self.merge_discard(merge, Ok(()));
        }
        // The new clips, each with the clip its audio is from. A clip that
        // changes lanes gets a fresh id, as its notes do below: the lower
        // take is tombstoned, but its rows keep their ids, so reusing them
        // would collide on insert and roll the save back. A joined clip is
        // a NEW row too, never the top clip's id re-pointed at another file
        // (see split: the original recording would lose its last reference
        // and come back at the next boot as a "(recovered)" take).
        let mut made: Vec<(String, String, String)> = Vec::new();
        let mut clips = Vec::with_capacity(top.clips.len() + bottom.clips.len());
        // The lower take's clips, each with a new id.
        let mut place = |clips: &mut Vec<AudioClip>, lower: &[AudioClip]| {
            for c in lower {
                let id = new_id();
                made.push((merge.top_id.clone(), c.id.clone(), id.clone()));
                clips.push(AudioClip { id, ..c.clone() });
            }
        };
        let mut placed = 0;
        let mut joined = Vec::new();
        for t in &top.clips {
            // One dragged off the other leaves them two clips, where they are
            // now; both files must still be the ones joined (no gated path
            // changes a lane's audio today).
            let joins = merge.joins.iter_mut();
            let join = joins.into_iter().find_map(|j| {
                let half = |c: &AudioClip| {
                    let live = top.clip_by_id(&c.id).or_else(|| bottom.clip_by_id(&c.id))?;
                    (live.audio_file_path == c.audio_file_path).then_some(live.start_ms)
                };
                let start_ms = half(&j.first)?;
                let as_joined = half(&j.second)? - start_ms == j.second.start_ms - j.first.start_ms;
                let other = match t.id == j.first.id {
                    true => &j.second.id,
                    false if t.id == j.second.id => &j.first.id,
                    false => return None,
                };
                let at = bottom.clips.iter().position(|b| b.id == *other)?;
                (as_joined && at >= placed).then_some((j, start_ms, at))
            });
            let Some((join, start_ms, at)) = join else {
                clips.push(t.clone());
                continue;
            };
            // Over the clips its lower half lay over.
            place(&mut clips, &bottom.clips[placed..at]);
            placed = at + 1;
            join.used = true;
            join.clip.start_ms = start_ms;
            for half in [&join.first, &join.second] {
                joined.push((merge.top_id.clone(), half.id.clone(), join.clip.id.clone()));
            }
            clips.push(join.clip.clone());
        }
        place(&mut clips, &bottom.clips[placed..]);
        made.extend(joined);
        let mut moved_keys = Vec::new();
        let (bottom_id, top_id) = (merge.bottom_id.clone(), merge.top_id.clone());
        let mut move_to = |vm: &mut Self, old_id: &str| -> String {
            let fresh = new_id();
            moved_keys.push((bottom_id.clone(), old_id.to_string()));
            vm.c.moved_marks.insert(
                (bottom_id.clone(), old_id.to_string()),
                (top_id.clone(), fresh.clone()),
            );
            fresh
        };
        // The audio stays at its times, so its notes and markers do.
        let mut notes = top.notes.clone();
        for n in &bottom.notes {
            let id = move_to(self, &n.id);
            notes.push(PracticeNote { id, ..n.clone() });
        }
        notes.sort_by_key(|n| n.position_ms);
        let mut markers = top.technique_markers.clone();
        for m in &bottom.technique_markers {
            let id = move_to(self, &m.id);
            markers.push(TechniqueMarker { id, ..m.clone() });
        }
        markers.sort_by_key(|m| m.position_ms);
        list[idx] = Arc::new(AudioTrack {
            clips,
            notes,
            technique_markers: markers,
            ..(*top).clone()
        });
        list.remove(bottom_idx);
        self.c.set_practice(SongPractice {
            vocal_tracks: list,
            ..(*cur).clone()
        });
        self.c.moved_takes.insert(bottom_id, top_id);
        // The selection follows the audio into the merged lane: a selected
        // bottom lane (the take armed to record into, say) is the top one
        // now. Left on the absorbed lane, it fell back to the first lane, the
        // backing, and disarmed recording.
        merge.moved_track = self.c.selected_track_id.as_deref() == Some(merge.bottom_id.as_str());
        if merge.moved_track {
            self.c.selected_track_id = Some(merge.top_id.clone());
        }
        merge.moved_clip = self.c.selected_clip_id.as_ref().and_then(|selected| {
            let (_, _, now) = made.iter().find(|(_, from, _)| from == selected)?;
            Some((selected.clone(), now.clone()))
        });
        if let Some((_, now)) = &merge.moved_clip {
            self.c.selected_clip_id = Some(now.clone());
        }
        let moved = self.c.moved_pairs(&moved_keys);
        self.c.carry_clip_owners(&moved, &made);
        merge.moved_keys = moved_keys;
        // Persist BEFORE deleting any old audio, so a failed save can't leave
        // the model pointing at files that are already gone.
        self.save(SaveThen::Edit(Box::new(EditStep::MergeSaved(Box::new(
            merge,
        )))));
    }

    fn merge_saved(&mut self, mut merge: Merge, result: Result<bool, Failure>) {
        match result {
            Err(f) => self.merge_finished(&merge.top_id, Err(f)),
            Ok(true) => {
                self.analysis.drop_lane_state(&merge.bottom_id); // the absorbed take is gone
                let mut queue = VecDeque::new();
                for join in std::mem::take(&mut merge.joins) {
                    if !join.used {
                        queue.push_back(Doomed::unless_held(join.clip.audio_file_path));
                        continue;
                    }
                    // Joined into one file, which the lane plays now.
                    for half in [join.first, join.second] {
                        self.evict_unused(&half.audio_file_path);
                        queue.push_back(Doomed::plain(half.audio_file_path));
                    }
                }
                self.run_deletes(
                    queue,
                    DeleteMode::Propagate,
                    EditStep::MergeSourcesDeleted(Box::new(merge)),
                );
            }
            // Nothing could be read to revert to: the takes stay merged, for
            // the next save to store.
            Ok(false) if self.c.track_by_id(&merge.bottom_id).is_none() => {
                self.merge_discard(merge, Ok(()));
            }
            Ok(false) => {
                // The failed save reverted the model to the two original
                // takes, so the joined files are orphans: clean them up instead.
                // The selection goes back with the takes, unless the user
                // moved it meanwhile. The revert's repair has already let go
                // of a clip only the merge made, which it no longer finds.
                let now = merge.moved_clip.as_ref().map(|(_, now)| now.as_str());
                let ours = self.c.selected_track_id.as_deref() == Some(merge.top_id.as_str())
                    && (self.c.selected_clip_id.is_none()
                        || self.c.selected_clip_id.as_deref() == now);
                if ours {
                    if merge.moved_track {
                        self.c.selected_track_id = Some(merge.bottom_id.clone());
                    }
                    if let Some((before, _)) = merge.moved_clip.take() {
                        self.c.selected_clip_id = Some(before);
                    }
                }
                for key in &merge.moved_keys {
                    self.c.moved_marks.remove(key);
                }
                self.c.moved_takes.remove(&merge.bottom_id);
                self.merge_discard(merge, Ok(()));
            }
        }
    }

    fn merge_finished(&mut self, track_id: &str, outcome: Result<(), Failure>) {
        self.c.finish_gate(outcome);
        // The merged take keeps the top take's id but now holds other clips.
        self.analysis_call(|a, h| a.on_track_audio_changed(track_id, h));
    }

    /// Recomputes the waveform (and invalidates the cached spectrogram) for
    /// every clip on a lane — useful after its audio files changed
    /// underneath.
    #[must_use]
    pub fn reanalyze_track(&mut self, track_id: &str) -> Vec<Effect> {
        let Some(track) = self.c.track_by_id(track_id) else {
            return self.finish();
        };
        // No concurrent structural edit; said, not silently ignored (the menu
        // offers it either way).
        if self.refuses_structural_edit() {
            return self.finish();
        }
        // Said, as Split says it: the menu closed and nothing happened.
        if track.clips.is_empty() {
            self.c.toast("An empty take has no audio to analyze.");
            return self.finish();
        }
        if !self.c.take_gate() {
            return self.finish();
        }
        // Analyze EVERY clip's file (a lane can hold several independent
        // files), then fold the results back in BY CLIP ID against the live
        // model — a clip added/removed during the analyze awaits must survive
        // untouched. Only what the analysis measured is folded in: a clip
        // dragged during the awaits keeps its new position (the pre-await
        // copy snapped it back).
        let queue: VecDeque<(String, String)> = track
            .clips
            .iter()
            .map(|c| (c.id.clone(), c.audio_file_path.clone()))
            .collect();
        self.reanalyze_next(track_id.to_string(), queue, HashMap::new());
        self.finish()
    }

    fn reanalyze_next(
        &mut self,
        track_id: String,
        mut queue: VecDeque<(String, String)>,
        mut analyzed: HashMap<String, Measured>,
    ) {
        if let Some((clip_id, path)) = queue.pop_front() {
            let analyze = Arc::clone(&self.c.analyze);
            let repo = Arc::clone(&self.c.repository);
            let target = path.clone();
            self.c.job(
                JobKind::Analyze,
                Pending::Edit(Box::new(EditStep::ReanalyzeAnalyzed {
                    track_id,
                    clip_id,
                    path,
                    queue,
                    analyzed,
                })),
                move || {
                    let file = file_at(&target);
                    let waveform = jobs::analyze_said(&*analyze, &target);
                    let altered = repo.is_altered(&target).unwrap_or(false);
                    Output::Analyzed(waveform.map(|waveform| Measured {
                        waveform,
                        // One written to meanwhile was measured in part.
                        own: !altered && file_at(&target) == file,
                    }))
                },
            );
            return;
        }
        self.c.update_track(&track_id, &|t| AudioTrack {
            clips: t
                .clips
                .iter()
                .map(|c| match analyzed.get(&c.id) {
                    Some(of) => AudioClip {
                        duration_ms: of.waveform.duration_ms,
                        ..c.clone()
                    },
                    None => c.clone(),
                })
                .collect(),
            ..t.clone()
        });
        if let Some(live) = self.c.track_by_id(&track_id) {
            let of_file = |c: &AudioClip| {
                let of = analyzed.remove(&c.id)?;
                Some((c.audio_file_path.clone(), of))
            };
            let measured = live.clips.iter().filter_map(of_file).collect();
            self.redraw_waveforms(measured);
        }
        // It can be another file than was last looked at, or be written to
        // still: found then, it is played and drawn as it is.
        self.files.look_again();
        self.save(SaveThen::Edit(Box::new(EditStep::ReanalyzeSaved {
            track_id,
        })));
    }

    fn reanalyze_finished(&mut self, track_id: &str, outcome: Result<(), Failure>) {
        self.c.finish_gate(outcome);
        self.analysis_call(|a, h| a.on_track_audio_changed(track_id, h));
    }

    // --- Notes -------------------------------------------------------------------------

    /// Adds a note at `start_ms` (a point), or across `start_ms..end_ms` when
    /// `end_ms` is given and the span is long enough.
    pub fn add_note(
        &mut self,
        track_id: &str,
        start_ms: i64,
        end_ms: Option<i64>,
        content: &str,
    ) -> Started {
        let now = DateTime::now();
        let (s, e) = normalize_marker_range(start_ms, end_ms);
        let note = PracticeNote {
            id: new_id(),
            position_ms: s,
            end_ms: e,
            content: content.to_string(),
            created_at: now,
            updated_at: now,
        };
        let track_id = self.take_now(track_id);
        self.c.update_track(&track_id, &|t| {
            let mut notes = t.notes.clone();
            notes.push(note.clone());
            notes.sort_by_key(|n| n.position_ms);
            AudioTrack { notes, ..t.clone() }
        });
        // It belongs to the clip heard where it starts, from now on.
        self.c.settle_clip_owners();
        self.save_note((track_id, note.id))
    }

    pub fn add_note_at_playhead(&mut self, track_id: &str, content: &str) -> Started {
        let at = i64::try_from(self.position().as_millis()).unwrap_or(i64::MAX);
        self.add_note(track_id, at, None, content)
    }

    /// Sets a note's text. The rest of the note is taken as it stands now,
    /// not from the copy the editor opened with: a split landing while the
    /// editor was up (or a sync) can have clamped its end since, and writing
    /// the copy back undid that.
    pub fn update_note_content(&mut self, track_id: &str, note_id: &str, content: &str) -> Started {
        let (track_id, note_id) = self.mark_now(track_id, note_id);
        let now = DateTime::now();
        self.c.update_track(&track_id, &|t| AudioTrack {
            notes: t
                .notes
                .iter()
                .map(|n| {
                    if n.id == note_id {
                        PracticeNote {
                            content: content.to_string(),
                            updated_at: now,
                            ..n.clone()
                        }
                    } else {
                        n.clone()
                    }
                })
                .collect(),
            ..t.clone()
        });
        self.save_note((track_id, note_id))
    }

    /// Saves the text just given to `note` (its take and itself), for the
    /// editor to wait on. Not of one another device has deleted meanwhile
    /// (or its take): that would have closed the editor on text kept nowhere.
    fn save_note(&mut self, note: (String, String)) -> Started {
        let call = self.next_call();
        if self.holds_mark(&note) {
            self.save(SaveThen::Note(call, note));
        } else {
            self.c.toast(NOTE_GONE);
            self.note_reply(call, note, false);
        }
        self.started(call)
    }

    /// A note's save is done. `carried`: one that failed ahead of another
    /// queued behind it has not lost the text yet, as that one sends it too.
    /// Another then tells.
    pub(super) fn note_saved(
        &mut self,
        call: Call,
        note: (String, String),
        landed: bool,
        carried: bool,
    ) {
        if carried && self.holds_mark(&self.mark_now(&note.0, &note.1)) {
            return self.save(SaveThen::Note(call, note));
        }
        self.note_reply(call, note, landed);
    }

    fn note_reply(&mut self, call: Call, note: (String, String), landed: bool) {
        let now = self.mark_now(&note.0, &note.1);
        let kept = self.holds_mark(&now).then_some(now);
        self.c.reply(Reply::NoteSaved { call, landed, kept });
    }

    #[must_use]
    pub fn delete_note(&mut self, track_id: &str, note_id: &str) -> Vec<Effect> {
        let (track_id, note_id) = self.mark_now(track_id, note_id);
        let reach = self.timeline_reach();
        self.c.update_track(&track_id, &|t| AudioTrack {
            notes: t
                .notes
                .iter()
                .filter(|n| n.id != note_id)
                .cloned()
                .collect(),
            ..t.clone()
        });
        self.fit_timeline_after_mark_delete(reach);
        self.save(SaveThen::Nothing);
        self.finish()
    }

    // --- Technique markers -------------------------------------------------------------

    /// The technique library, or `None` when it could not be read: taken as
    /// an empty list, the picker told the user to add techniques they had.
    pub fn available_techniques(&mut self) -> Started {
        let call = self.next_call();
        let repo = Arc::clone(&self.c.technique_repository);
        self.c
            .job(JobKind::Techniques, Pending::Techniques(call), move || {
                Output::Techniques(repo.list_techniques().ok())
            });
        self.started(call)
    }

    /// The names the technique markers read, the deleted techniques'
    /// included (see [`TechniqueNames`](super::TechniqueNames)), or `None`
    /// when they could not be read.
    pub fn technique_names(&mut self) -> Started {
        let call = self.next_call();
        let repo = Arc::clone(&self.c.technique_repository);
        self.c.job(
            JobKind::Techniques,
            Pending::TechniqueNames(call),
            move || Output::TechniqueNames(repo.technique_names().ok()),
        );
        self.started(call)
    }

    /// Adds a technique marker at `start_ms` (a point), or across
    /// `start_ms..end_ms` when `end_ms` is given and the span is long enough.
    #[must_use]
    pub fn add_technique(
        &mut self,
        track_id: &str,
        technique_id: &str,
        technique_name: &str,
        start_ms: i64,
        end_ms: Option<i64>,
    ) -> Vec<Effect> {
        let track_id = self.take_now(track_id);
        if self.c.track_by_id(&track_id).is_none() {
            // Deleted on another device, its picker still open.
            self.c
                .toast("This take has been deleted, so the technique wasn\u{2019}t added.");
            return self.finish();
        }
        let now = DateTime::now();
        let (s, e) = normalize_marker_range(start_ms, end_ms);
        // The same technique twice at the same time stacked two markers
        // that drew as one and listed twice: the second is not added (the
        // picker shows it as added).
        let marked = self.c.track_by_id(&track_id).is_some_and(|t| {
            techniques_marked_at(&t.technique_markers, s, e)
                .iter()
                .any(|id| id == technique_id)
        });
        if marked {
            return self.finish();
        }
        let marker = TechniqueMarker {
            id: new_id(),
            position_ms: s,
            end_ms: e,
            technique_id: technique_id.to_string(),
            technique_name: technique_name.to_string(),
            created_at: now,
            updated_at: now,
        };
        self.c.update_track(&track_id, &|t| {
            let mut markers = t.technique_markers.clone();
            markers.push(marker.clone());
            markers.sort_by_key(|m| m.position_ms);
            AudioTrack {
                technique_markers: markers,
                ..t.clone()
            }
        });
        // As a note's (see add_note).
        self.c.settle_clip_owners();
        self.save(SaveThen::Nothing);
        // A note shows on its clip at once; a technique only where the
        // take's techniques are listed. Where none are, adding one looked
        // as if it had failed, and was done again.
        if !self.lists_techniques_of(&track_id) {
            let at = mark_time_phrase(s, e);
            self.c
                .toast(&format!("Added \u{201c}{technique_name}\u{201d} {at}."));
        }
        self.finish()
    }

    /// Whether the page lists the techniques of `track_id`: in the right
    /// panel's Techniques tab, or in the take's own lane.
    fn lists_techniques_of(&self, track_id: &str) -> bool {
        let in_tab = self.c.lyrics_open
            && self.c.right_tab == RightTab::Techniques
            && self.selected_track_id() == Some(track_id);
        let in_lane = self.analysis.is_track_expanded(track_id)
            && self
                .analysis
                .lanes_for(track_id)
                .contains(&AnalysisLane::Technique);
        in_tab || in_lane
    }

    #[must_use]
    pub fn delete_technique_marker(&mut self, track_id: &str, marker_id: &str) -> Vec<Effect> {
        let (track_id, marker_id) = self.mark_now(track_id, marker_id);
        let reach = self.timeline_reach();
        self.c.update_track(&track_id, &|t| AudioTrack {
            technique_markers: t
                .technique_markers
                .iter()
                .filter(|m| m.id != marker_id)
                .cloned()
                .collect(),
            ..t.clone()
        });
        self.fit_timeline_after_mark_delete(reach);
        self.save(SaveThen::Nothing);
        self.finish()
    }

    /// The take to add a note or marker to: the one given while it is still
    /// there, else the one it was merged into. Added to one that was gone,
    /// the note went nowhere, without a word.
    fn take_now(&self, track_id: &str) -> String {
        let mut at = track_id;
        while self.c.track_by_id(at).is_none() {
            match self.c.moved_takes.get(at) {
                Some(next) => at = next,
                None => break,
            }
        }
        at.to_string()
    }

    /// The (take, id) of a note or marker as the model holds it now: the pair
    /// given while it is still there, else wherever splits and merges moved
    /// it.
    fn mark_now(&self, track_id: &str, id: &str) -> (String, String) {
        let mut at = (track_id.to_string(), id.to_string());
        for _ in 0..16 {
            if self.holds_mark(&at) {
                break;
            }
            match self.c.moved_marks.get(&at) {
                Some(next) => at = next.clone(),
                None => break,
            }
        }
        at
    }

    fn holds_mark(&self, at: &(String, String)) -> bool {
        self.c.track_by_id(&at.0).is_some_and(|t| {
            t.notes.iter().any(|n| n.id == at.1) || t.technique_markers.iter().any(|m| m.id == at.1)
        })
    }
}

/// The display name without a trailing " (Instrumental)" (Dart's
/// `replaceAll(RegExp(r'\s*\(Instrumental\)$'), '')`).
fn strip_instrumental(name: &str) -> String {
    match name.strip_suffix("(Instrumental)") {
        Some(rest) => rest
            .trim_end_matches(vocara_model::util::dart_string::is_whitespace)
            .to_string(),
        None => name.to_string(),
    }
}
