//! Port of `song_practice_structural_edit_test.dart` (the view model on the
//! in-memory store): imports, the structural-edit mutex, persist before
//! delete, split and merge, duplicates, separation, the remote-applied
//! reload, take numbering, the save chain and its failures. (Its separation
//! cases are `separation`'s; its sync-cursor cases, `lyrics_cursor`'s.)

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use vocara_model::models::audio_fx::TrackSend;
use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::fx_bus::FxBus;
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::song_practice::{timeline_for, SongPractice};
use vocara_model::models::technique_marker::TechniqueMarker;
use vocara_services::audio_dsp::write_wav_mono;
use vocara_services::engine::media::MAX_PLAYBACK_DURATION;
use vocara_store::sync::sync_engine::RemoteApplied;

use super::*;

fn reference(id: &str, path: &str) -> AudioTrack {
    AudioTrack::new(id, AudioTrackKind::Reference, "Original", at()).with_audio(
        path,
        0,
        1000,
        Vec::new(),
    )
}

fn with_reference(path: &str, separation_source: Option<&str>) -> SongPractice {
    let mut p = seed_practice(None);
    p.reference = Some(Arc::new(reference("ref", path)));
    p.separation_source = separation_source.map(str::to_string);
    p
}

fn set_position(s: &mut Screen, ms: u64) {
    s.at_ms(ms);
}

fn note(id: &str, at_ms: i64, end: Option<i64>) -> PracticeNote {
    PracticeNote {
        id: id.into(),
        position_ms: at_ms,
        end_ms: end,
        content: id.into(),
        created_at: at(),
        updated_at: at(),
    }
}

fn marker(id: &str, at_ms: i64) -> TechniqueMarker {
    TechniqueMarker {
        id: id.into(),
        position_ms: at_ms,
        end_ms: None,
        technique_id: "t1".into(),
        technique_name: "Twang".into(),
        created_at: at(),
        updated_at: at(),
    }
}

fn paths(p: &SongPractice) -> Vec<String> {
    p.vocal_tracks
        .iter()
        .flat_map(|t| t.clips.iter().map(|c| c.audio_file_path.clone()))
        .collect()
}

// --- Imports kept consistent ---------------------------------------------------------

// Back during a drop of several files left the ones still to come out
// without a word. A page reopened on the song waits for them now, as for any
// save.
#[test]
fn a_screen_already_gone_still_imports_what_it_was_given() {
    let (f, mut s) = Fixture::open(Setup::default());
    let before = f.repo.stored().vocal_tracks.len();
    s.vm.dispose();
    let take = s.call(|vm| vm.add_vocal_take("/src/late.wav"));
    s.settle();
    let backing = s.call(|vm| vm.add_accompaniment("/src/late.wav"));
    s.settle();
    let original = s.call(|vm| vm.add_reference("/src/late.wav"));
    s.settle();
    for call in [take, backing, original] {
        assert_eq!(s.reply(call), Some(&Reply::Imported { call, landed: true }));
    }
    let clip = s.call(|vm| vm.add_clip_to_take("single", "/src/late.wav", Some(4000)));
    s.settle();
    assert_eq!(
        s.reply(clip),
        Some(&Reply::ClipAdded {
            call: clip,
            end_ms: Some(5000)
        })
    );
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks.len(), before + 1);
    assert_eq!(stored.vocal_tracks[0].clips.len(), 2);
    assert!(stored.accompaniment.is_some() && stored.reference.is_some());
    assert!(!f.finalizer.has_active());
}

// The song deleted on Home while the page it was closed on still imports: no
// more files go into it, and nobody is told of a loss they asked for.
#[test]
fn a_closed_page_of_a_deleted_song_stops_without_a_word() {
    let (f, mut s) = Fixture::open(Setup::default());
    s.vm.dispose();
    f.repo.s().deleted = true;
    let first = s.call(|vm| vm.add_vocal_take("/src/a.wav"));
    s.settle();
    assert_eq!(
        s.reply(first),
        Some(&Reply::Imported {
            call: first,
            landed: false
        })
    );
    assert!(s.vm.deleted());
    assert_eq!(f.repo.s().saves_started, 1, "not tried again");
    let _ = s.call(|vm| vm.add_vocal_take("/src/b.wav"));
    s.settle();
    assert_eq!(f.files.imports.load(Ordering::SeqCst), 1);
    assert_eq!(s.failures, Vec::<String>::new());
    assert!(!s.vm.has_work_in_flight());
}

// A quit waited for an import's save alone: in the seconds before it, while
// the file was copied, converted and analyzed, the app exited and the file
// was not in the song.
#[test]
fn a_quit_waits_for_an_import_from_its_start() {
    let gate = Gate::new();
    let (f, mut s) = Fixture::open(Setup {
        analyze: gated_analyze(&gate),
        ..Setup::default()
    });
    assert!(!f.finalizer.has_active());
    let call = s.call(|vm| vm.add_vocal_take("/src/guide.wav"));
    assert!(f.finalizer.has_active());
    gate.open();
    s.await_reply(call);
    s.settle();
    assert!(!f.finalizer.has_active());
}

#[test]
fn an_imported_take_leaves_the_selection_recs_target_alone() {
    // Selected, a guide vocal imported to sing along with became the take
    // the next recording landed on, muted for the whole of it.
    let (_f, mut s) = Fixture::open(Setup::default());
    let before = s.vm.selected_track_id().map(str::to_string);
    let target = s.vm.record_target_id();
    let call = s.call(|vm| vm.add_vocal_take("/src/guide.wav"));
    s.await_reply(call);
    s.settle();
    assert_eq!(s.vm.selected_track_id().map(str::to_string), before);
    assert_eq!(s.vm.record_target_id(), target);
}

#[cfg(unix)]
#[test]
fn a_lyrics_file_that_is_a_pipe_or_a_device_is_refused_at_once() {
    // Their length reads 0, so the size cap passed and the read went on
    // without end: a pipe held the import open, /dev/zero ate memory.
    let dir = tempfile::tempdir().expect("a temp dir");
    let pipe = dir.path().join("pipe.lrc");
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .expect("mkfifo runs");
    assert!(made.success());
    let zero = dir.path().join("zero.lrc");
    std::os::unix::fs::symlink("/dev/zero", &zero).expect("a link");
    let (_f, mut s) = Fixture::open(Setup::default());
    let before = s.vm.lyrics().to_vec();
    for path in [&pipe, &zero] {
        assert_eq!(s.import_lyrics_file(path), None);
    }
    assert_eq!(s.toasts.len(), 2);
    assert_eq!(s.vm.lyrics(), before.as_slice());
}

#[test]
fn lyrics_that_repeat_their_lines_past_reason_are_refused_not_expanded() {
    let (_f, mut s) = Fixture::open(Setup::default());
    let crafted = format!("{}{}", "[0:00]".repeat(40000), "x".repeat(100000));
    let call = s.call(|vm| vm.apply_edited_lyrics(&crafted));
    assert!(!s.landed(call));
    assert_eq!(s.toasts.len(), 1);
    assert!(s.toasts[0].contains("too many times"), "{:?}", s.toasts);
}

#[test]
fn a_file_just_over_the_length_limit_says_so() {
    // Rounded down, a file just over the limit read as exactly it.
    let (_f, mut s) = Fixture::open(Setup {
        probe: Some(Arc::new(|_: &str| {
            Ok(Some(MAX_PLAYBACK_DURATION + Duration::from_millis(400)))
        })),
        ..Setup::default()
    });
    let call = s.call(|vm| vm.add_vocal_take("/src/long.wav"));
    s.await_reply(call);
    let over = MAX_PLAYBACK_DURATION.as_secs() / 60 + 1;
    assert_eq!(s.toasts.len(), 1);
    assert!(s.toasts[0].starts_with(&format!("That file is {over} minutes long.")));
}

/// The length check reads the file (an iCloud placeholder blocks until it
/// downloads): it runs on the import's worker, so the call that starts the
/// import returns at once.
#[test]
fn the_length_check_runs_off_the_ui_thread() {
    // The probe holds until the test lets it go, which it only does once the
    // call is back. A call that ran the probe itself can only come back once
    // the probe gave up waiting, so the flag says which it was without
    // timing the call.
    let (release, wait) = std::sync::mpsc::channel::<()>();
    let wait = Mutex::new(wait);
    let probe_done = Arc::new(AtomicBool::new(false));
    let done = Arc::clone(&probe_done);
    let (_f, mut s) = Fixture::open(Setup {
        probe: Some(Arc::new(move |_: &str| {
            let _ = guard(&wait).recv_timeout(Duration::from_secs(20));
            done.store(true, Ordering::SeqCst);
            Ok(Some(MAX_PLAYBACK_DURATION + Duration::from_secs(60)))
        })),
        ..Setup::default()
    });
    let call = s.call(|vm| vm.add_vocal_take("/src/placeholder.wav"));
    assert!(
        !probe_done.load(Ordering::SeqCst),
        "the call waited on the probe"
    );
    release.send(()).expect("the probe waits");
    s.await_reply(call);
    assert_eq!(s.toasts.len(), 1);
    assert!(s.toasts[0].contains("minutes long"), "{:?}", s.toasts);
}

#[test]
fn a_file_that_cannot_be_read_says_so() {
    let (f, mut s) = Fixture::open(Setup::default());
    *guard(&f.files.fail_next_import) = Some(std::io::ErrorKind::NotFound);
    let call = s.call(|vm| vm.add_vocal_take("/src/gone.wav"));
    s.await_reply(call);
    assert_eq!(s.toasts, ["The file couldn\u{2019}t be read."]);
}

#[test]
fn a_failed_write_does_not_blame_the_file() {
    // Every file-system error read as the source's: a full disk too.
    let dir = tempfile::tempdir().expect("a temp dir");
    let source = dir.path().join("take.wav");
    std::fs::write(&source, [1u8, 2]).expect("a source");
    let (f, mut s) = Fixture::open(Setup::default());
    *guard(&f.files.fail_next_import) = Some(std::io::ErrorKind::StorageFull);
    let call = s.call(|vm| vm.add_vocal_take(&source.to_string_lossy()));
    s.await_reply(call);
    assert_eq!(
        s.toasts,
        ["The disk is full. Make some room on the disk, then try again."]
    );
}

// --- Parallel paths kept consistent --------------------------------------------------

#[test]
fn a_failed_lyric_write_takes_the_engine_back_with_the_model() {
    // An import's save failed while a lyric stamp had moved the model on, so
    // it was not reverted; the stamp's failure then reverted the model to the
    // disk's, without the import's lane, but the engine kept playing it.
    let (f, mut s) = Fixture::open_in_song();
    let gate = Gate::new();
    f.repo.s().save_gate = Some(Arc::clone(&gate));
    let importing = s.call(|vm| vm.add_vocal_take("/src/new.wav"));
    s.pump_until(|_| f.repo.s().in_flight > 0);
    s.act(|vm| vm.stamp_next_lyric());
    {
        let mut r = f.repo.s();
        r.fail_saves = true;
        r.save_gate = None;
    }
    gate.open();
    s.await_reply(importing);
    s.settle();
    assert!(!paths(s.practice()).contains(&"/import/0.wav".to_string()));
    assert!(!guard(&f.engine.last_paths).contains(&"/import/0.wav".to_string()));
}

#[test]
fn deleting_the_originals_clip_removes_the_original() {
    // It left an empty backing lane nothing could fill, its kept original
    // still set.
    let (_f, mut s) = Fixture::open(Setup {
        practice: with_reference("/pool/orig.wav", Some("/pool/orig.wav")),
        ..Setup::default()
    });
    let clip_id = s.track("ref").clips[0].id.clone();
    s.act(|vm| vm.delete_clip("ref", &clip_id));
    s.settle();
    assert!(s.practice().reference.is_none());
    assert!(s.practice().separation_source.is_none());
}

#[test]
fn a_new_backing_keeps_the_file_the_original_still_plays() {
    // The kept original IS the Original lane's file: deleted with the
    // replaced backing, only the pool's own refusal had saved it.
    let (f, mut s) = Fixture::open(Setup {
        practice: with_reference("/work/orig.wav", Some("/work/orig.wav")),
        ..Setup::default()
    });
    let call = s.call(|vm| vm.add_accompaniment("/src/backing.wav"));
    s.await_reply(call);
    s.settle();
    assert_eq!(
        s.practice().reference.as_ref().expect("the original").clips[0].audio_file_path,
        "/work/orig.wav"
    );
    assert!(!f.events().contains(&"delete:/work/orig.wav".to_string()));
}

#[test]
fn a_failed_empty_take_gives_the_selection_back() {
    // It fell to the first lane, losing the selected bus, unlike a REC start
    // that drops its empty take.
    let (f, mut s) = Fixture::open(Setup::default());
    s.act(|vm| vm.mixer_do(|m, h| m.create_bus(h, "")));
    s.settle();
    let bus = s.vm.selected_bus_id().map(str::to_string);
    assert!(bus.is_some());
    f.repo.s().fail_next_save = true;
    let takes = s.practice().vocal_tracks.len();
    s.vm.create_empty_vocal_take(super::super::edits::EmptyTakeFor::NewTake);
    let fx = s.vm.finish();
    s.run(fx);
    s.settle();
    assert_eq!(s.practice().vocal_tracks.len(), takes, "reverted");
    assert_eq!(s.vm.selected_bus_id().map(str::to_string), bus);
}

#[test]
fn lyrics_dropped_during_an_edit_are_taken_as_pasted_ones_are() {
    let (f, mut s) = Fixture::open(Setup::default());
    let gate = Gate::new();
    *guard(&f.edits.duplicate_gate) = Some(Arc::clone(&gate));
    s.act(|vm| vm.duplicate_track("single"));
    assert!(s.vm.busy());
    let dir = tempfile::tempdir().expect("a temp dir");
    let file = dir.path().join("song.txt");
    std::fs::write(&file, "first line\nsecond line").expect("lyrics");
    s.import_lyrics_file(&file).expect("lyrics");
    let words: Vec<&str> = s.vm.lyrics().iter().map(|l| l.text.as_str()).collect();
    assert_eq!(words, ["first line", "second line"]);
    gate.open();
    s.settle();
}

// --- Import transcode ----------------------------------------------------------------

#[test]
fn a_compressed_import_is_transcoded_once_and_the_compressed_copy_deleted() {
    let (f, mut s) = Fixture::open(Setup::default());
    *guard(&f.edits.transcode_to) = Some("/edit/transcoded.wav".into());
    let call = s.call(|vm| vm.add_vocal_take("/src/song.mp3"));
    s.await_reply(call);
    assert_eq!(*guard(&f.edits.streamable_calls), ["/import/0.wav"]);
    // The compressed copy is redundant once the WAV is the track.
    assert!(f.events().contains(&"delete:/import/0.wav".to_string()));
    let added = s.practice().vocal_tracks.last().cloned().expect("a take");
    assert_eq!(added.clips[0].audio_file_path, "/edit/transcoded.wav");
}

#[test]
fn an_already_wav_import_passes_through_untouched() {
    let (f, mut s) = Fixture::open(Setup::default());
    let call = s.call(|vm| vm.add_vocal_take("/src/take.wav"));
    s.await_reply(call);
    assert_eq!(*guard(&f.edits.streamable_calls), ["/import/0.wav"]);
    assert!(!f.events().iter().any(|e| e.starts_with("delete:")));
    let added = s.practice().vocal_tracks.last().cloned().expect("a take");
    assert_eq!(added.clips[0].audio_file_path, "/import/0.wav");
}

#[test]
fn a_failed_transcode_rolls_the_import_back_like_any_failed_step() {
    let (f, mut s) = Fixture::open(Setup::default());
    *guard(&f.edits.fail_transcode) = true;
    let before = s.practice().vocal_tracks.len();
    let call = s.call(|vm| vm.add_vocal_take("/src/song.mp3"));
    s.await_reply(call);
    assert!(f.events().contains(&"delete:/import/0.wav".to_string()));
    assert_eq!(s.practice().vocal_tracks.len(), before);
    assert!(s.vm.error_message().is_some());
}

#[test]
fn a_failed_step_after_the_import_deletes_the_sandbox_copy() {
    // The import succeeded, the waveform analysis throws: the copy used to
    // stay while nothing referenced it.
    let (f, mut s) = Fixture::open(Setup {
        analyze: throwing_analyze(),
        ..Setup::default()
    });
    let before = s.practice().vocal_tracks.len();
    let call = s.call(|vm| vm.add_vocal_take("/src/a.wav"));
    s.await_reply(call);
    assert!(f.events().contains(&"delete:/import/0.wav".to_string()));
    assert_eq!(s.practice().vocal_tracks.len(), before, "nothing lands");
    assert!(s.vm.error_message().is_some(), "the failure is surfaced");
    assert_eq!(s.toasts, ["Something went wrong."]);
}

// --- The structural-edit mutex -------------------------------------------------------

#[test]
fn an_import_over_the_playback_cap_is_refused_before_anything_is_copied() {
    let (f, mut s) = Fixture::open(Setup {
        probe: Some(Arc::new(|_: &str| Ok(Some(Duration::from_secs(2 * 3600))))),
        ..Setup::default()
    });
    let before = s.practice().vocal_tracks.len();
    let first = s.practice().vocal_tracks[0].id.clone();
    // One after another, as a drop of several files imports them (the
    // check runs on the import's worker, under the edit gate).
    let a = s.call(|vm| vm.add_vocal_take("/src/very_long.mp3"));
    s.await_reply(a);
    let b = s.call(|vm| vm.add_accompaniment("/src/very_long.mp3"));
    s.await_reply(b);
    let c = s.call(|vm| vm.add_clip_to_take(&first, "/src/x.mp3", None));
    s.await_reply(c);
    // Refused at the admission gate: no copy, no analysis, no save.
    assert!(f.events().is_empty());
    assert_eq!(s.practice().vocal_tracks.len(), before);
    assert!(s.practice().accompaniment.is_none());
    assert_eq!(s.toasts.len(), 3);
    assert!(s.toasts[0].contains("limit is 60 minutes"));
}

#[test]
fn a_probe_that_cannot_run_admits_the_import() {
    let (_f, mut s) = Fixture::open(Setup {
        probe: Some(Arc::new(|_: &str| panic!("no ffi"))),
        ..Setup::default()
    });
    let before = s.practice().vocal_tracks.len();
    let call = s.call(|vm| vm.add_vocal_take("/src/a.wav"));
    s.await_reply(call);
    assert_eq!(s.practice().vocal_tracks.len(), before + 1);
}

#[test]
fn an_overlapping_structural_action_is_rejected_while_the_gate_is_held() {
    let (f, mut s) = Fixture::open(Setup::default());
    let before = s.practice().vocal_tracks.len();
    let a = s.call(|vm| vm.add_vocal_take("/src/a.wav")); // holds the gate
    let b = s.call(|vm| vm.add_vocal_take("/src/b.wav")); // sees busy → no-op
    s.await_reply(a);
    s.await_reply(b);
    s.settle();
    assert_eq!(s.practice().vocal_tracks.len(), before + 1);
    assert_eq!(f.events().iter().filter(|e| *e == "save").count(), 1);
}

#[test]
fn a_split_whose_save_fails_keeps_the_halves_the_model_still_plays() {
    // A failed save does not revert a model an edit moved on since: the
    // split halves stayed in it, their files were deleted anyway, and the
    // rename's own save then failed on them.
    let (f, mut s) = Fixture::open(Setup::default());
    set_position(&mut s, 500);
    let gate = Gate::new();
    {
        let mut r = f.repo.s();
        r.save_gate = Some(Arc::clone(&gate));
        r.fail_next_save = true;
    }
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.pump_until(|_| f.repo.s().in_flight > 0);
    s.act(|vm| vm.rename_track("multi", "Renamed")); // moves the model on
    f.repo.s().save_gate = None;
    gate.open();
    s.settle();
    assert!(
        !f.events().iter().any(|e| e.starts_with("delete:/edit/")),
        "the halves are still in the model"
    );
    let stored = paths(&f.repo.stored());
    assert!(stored.contains(&"/edit/first.wav".to_string()));
    assert!(stored.contains(&"/edit/second.wav".to_string()));
}

#[test]
fn deleting_the_original_lets_go_of_the_original_kept_for_re_extraction() {
    let mut p = seed_practice(None);
    p.reference = Some(Arc::new(reference("orig", "/pool/orig.wav")));
    p.separation_source = Some("/audio/p1/source.wav".into());
    let (f, mut s) = Fixture::open(Setup {
        practice: p,
        ..Setup::default()
    });
    s.act(|vm| vm.delete_track("orig"));
    s.settle();
    assert!(f.repo.stored().reference.is_none());
    assert!(f.repo.stored().separation_source.is_none());
    assert!(f
        .events()
        .contains(&"delete:/audio/p1/source.wav".to_string()));
}

#[test]
fn rec_pressed_while_an_edit_runs_says_why_it_does_nothing() {
    // Every structural edit refused in that window said so; REC alone was
    // silent, and read as a broken button.
    let gate = Gate::new();
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(mergeable_takes())),
        analyze: gated_analyze(&gate),
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("top"));
    assert!(s.vm.busy(), "the merge holds the busy gate");
    s.act(|vm| vm.recording_do(|r, h| r.start_recording(h)));
    assert_eq!(s.toasts, ["Wait for the current edit to finish."]);
    assert!(!s.vm.recording().is_starting_take());
    gate.open();
    s.settle();
}

// --- An editor opened before a split or merge --------------------------------------

#[test]
fn an_editor_still_edits_and_deletes_the_moved_note_after_a_merge() {
    let mut takes = mergeable_takes();
    takes[1].notes = vec![note("n1", 100, None), note("n2", 300, None)];
    takes[1].technique_markers = vec![marker("m1", 200)];
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(takes)),
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    s.call(|vm| vm.update_note_content("bottom", "n1", "sharp here"));
    s.act(|vm| vm.delete_note("bottom", "n2"));
    s.act(|vm| vm.delete_technique_marker("bottom", "m1"));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks.len(), 1);
    let merged = &stored.vocal_tracks[0];
    let contents: Vec<&str> = merged.notes.iter().map(|n| n.content.as_str()).collect();
    assert_eq!(contents, ["sharp here"]);
    assert!(merged.technique_markers.is_empty());
}

// The note editor or the technique picker opened on the lower take, which was
// then merged into the one above: what they added went to a take that was
// gone, and so nowhere, without a word.
#[test]
fn what_an_editor_adds_after_a_merge_goes_to_the_merged_take() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(mergeable_takes())),
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    s.call(|vm| vm.add_note("bottom", 1200, None, "breathe"));
    s.act(|vm| vm.add_technique("bottom", "tq1", "Vibrato", 1300, None));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks.len(), 1);
    let top = &stored.vocal_tracks[0];
    assert_eq!(top.id, "top");
    let notes: Vec<_> = top
        .notes
        .iter()
        .map(|n| (n.position_ms, n.content.as_str()))
        .collect();
    assert_eq!(notes, [(1200, "breathe")]);
    assert_eq!(top.technique_markers.len(), 1);
    assert_eq!(top.technique_markers[0].position_ms, 1300);
}

// A merge whose save failed gives the lower take back: what is added to it
// stays with it.
#[test]
fn what_an_editor_adds_after_a_failed_merge_stays_on_its_take() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(mergeable_takes())),
        ..Setup::default()
    });
    f.repo.s().fail_saves = true;
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    f.repo.s().fail_saves = false;
    s.call(|vm| vm.add_note("bottom", 1200, None, "breathe"));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks.len(), 2);
    assert!(stored.vocal_tracks[0].notes.is_empty());
    assert_eq!(stored.vocal_tracks[1].notes[0].content, "breathe");
}

/// Runs `edit`, whose save fails with that of a rename queued behind it. That
/// one sends the edit too, and lands if `carried`.
fn fail_ahead_of_a_rename(
    f: &Fixture,
    s: &mut Screen,
    carried: bool,
    closed: bool,
    edit: impl FnOnce(&mut SongPracticeDetailViewModel) -> Vec<Effect>,
) {
    let gate = Gate::new();
    let saves = f.repo.s().saves_started;
    f.repo.s().save_gate = Some(Arc::clone(&gate));
    s.act(edit);
    s.pump_until(|_| f.repo.s().saves_started > saves);
    s.act(|vm| vm.rename_track("last", "Renamed"));
    if closed {
        s.vm.dispose();
    }
    {
        let mut r = f.repo.s();
        r.fail_saves = !carried;
        r.fail_next_save = true;
        r.save_gate = None;
    }
    gate.open();
    s.settle();
    f.repo.s().fail_saves = false;
}

const NOT_SAVED: &str = "Couldn\u{2019}t save your changes.";

// The save behind a failed one stores what that one held. Told of its own
// alone, a drop said that the file was not imported and the page that nothing
// was saved: imported again, it was in the song twice.
#[test]
fn an_import_carried_by_the_save_behind_its_own_is_answered_by_that_one() {
    let lane = || take("last", "Take 1", "/pool/take1.wav");
    for (carried, closed) in [(true, false), (false, false), (true, true), (false, true)] {
        let (f, mut s) = Fixture::open(Setup {
            practice: seed_practice(Some(vec![lane()])),
            ..Setup::default()
        });
        let mut call = None;
        fail_ahead_of_a_rename(&f, &mut s, carried, closed, |vm| {
            let started = vm.add_vocal_take("/src/guide.wav");
            call = Some(started.call);
            started.effects
        });
        let what = format!("carried: {carried}, closed: {closed}");
        let call = call.expect("started");
        assert_eq!(
            s.reply(call),
            Some(&Reply::Imported {
                call,
                landed: carried
            }),
            "{what}"
        );
        let stored = f.repo.stored().vocal_tracks.len();
        assert_eq!(stored, 1 + usize::from(carried), "{what}");
        let said = s.toasts.iter().filter(|t| t.contains("t save your"));
        assert_eq!(said.count(), usize::from(!carried), "{what}");
        assert!(!s.vm.busy(), "{what}");
    }
}

// The same for a merge: it forgot where the lower take went, and a technique
// from a picker opened before it went nowhere.
#[test]
fn a_merge_carried_by_the_save_behind_its_own_keeps_where_the_take_went() {
    let mut takes = mergeable_takes();
    takes.push(take("last", "Take 3", "/pool/take3.wav"));
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(takes)),
        ..Setup::default()
    });
    fail_ahead_of_a_rename(&f, &mut s, true, false, |vm| vm.merge_track_down("top"));
    assert_eq!(s.toasts, ["Takes merged."]);
    s.act(|vm| vm.add_technique("bottom", "tq1", "Vibrato", 1300, None));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks.len(), 2);
    assert_eq!(stored.vocal_tracks[0].technique_markers.len(), 1);
}

// Nor with a store that could not be read to go back to: the merge, or the
// split, stays on screen for the next save.
#[test]
fn an_edit_that_could_not_be_taken_back_keeps_where_its_marks_went() {
    let mut takes = mergeable_takes();
    takes[0].notes = vec![note("n1", 100, None), note("n2", 800, None)];
    for merges in [true, false] {
        let (f, mut s) = Fixture::open(Setup {
            practice: seed_practice(Some(takes.clone())),
            ..Setup::default()
        });
        f.repo.s().fail_next_save = true;
        f.repo.s().fail_next_load = true;
        set_position(&mut s, 500);
        s.act(|vm| match merges {
            true => vm.merge_track_down("top"),
            false => vm.split_track_at_playhead("top"),
        });
        s.settle();
        assert_eq!(s.toasts, [NOT_SAVED]);
        assert_eq!(s.practice().vocal_tracks.len(), if merges { 1 } else { 3 });
        s.act(|vm| match merges {
            true => vm.add_technique("bottom", "tq1", "Vibrato", 1300, None),
            false => vm.update_note_content("top", "n2", "sharp here").effects,
        });
        s.settle();
        let stored = f.repo.stored();
        if merges {
            assert_eq!(stored.vocal_tracks[0].technique_markers.len(), 1);
        } else {
            assert_eq!(stored.vocal_tracks[1].notes[0].content, "sharp here");
        }
    }
}

// A take deleted on another device with its picker open: the technique went
// nowhere, without a word.
#[test]
fn a_technique_for_a_take_that_is_gone_says_so() {
    let (f, mut s) = Fixture::open(Setup::default());
    s.act(|vm| vm.add_technique("gone", "tq1", "Vibrato", 1300, None));
    s.settle();
    assert_eq!(
        s.toasts,
        ["This take has been deleted, so the technique wasn\u{2019}t added."]
    );
    assert_eq!(f.repo.s().saves_started, 0);
}

#[test]
fn an_editor_still_edits_the_moved_note_after_a_split() {
    let mut single = take("single", "Take 1", "/pool/take1.wav");
    single.notes = vec![note("n1", 100, None), note("n2", 800, None)];
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![single])),
        ..Setup::default()
    });
    set_position(&mut s, 500);
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    s.call(|vm| vm.update_note_content("single", "n2", "sharp here"));
    s.call(|vm| vm.update_note_content("single", "n1", "held"));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks.len(), 2);
    assert_eq!(stored.vocal_tracks[0].notes[0].content, "held");
    assert_eq!(stored.vocal_tracks[1].notes[0].content, "sharp here");
}

#[test]
fn deleting_a_clip_takes_the_notes_it_owns_and_keeps_the_others() {
    // The dialog says the delete takes "the notes inside it". It kept every
    // note another clip still covered, though the drag carries them: the
    // punch-in's notes stayed on the original's audio.
    let lane = AudioTrack {
        clips: vec![
            clip("orig", "/pool/o.wav", 0, 3000),
            clip("punch", "/pool/p.wav", 1000, 3000),
        ],
        notes: vec![
            // The original's, running on past its end into the punch-in.
            note("orig-range", 500, Some(3800)),
            // Heard here is the punch-in, on top.
            note("under-both", 1500, None),
            note("punch-only", 3500, None),
            note("punch-range", 2000, Some(3800)),
        ],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 1", at())
    };
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lane])),
        ..Setup::default()
    });
    s.act(|vm| vm.delete_clip("lane", "punch"));
    s.settle();
    let lane = s.track("lane");
    let ids: Vec<&str> = lane.notes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, ["orig-range"]);
    // 3000..4000 falls silent.
    assert_eq!(lane.notes[0].end_ms, Some(3000), "clamped at the gap");
}

/// Take 2 of the tester's: clip `a` at 0..3000 and `b` at 3000..6000, `b`
/// on top, with a note and a marker on each.
fn two_clip_lane() -> AudioTrack {
    AudioTrack {
        clips: vec![
            clip("a", "/pool/a.wav", 0, 3000),
            clip("b", "/pool/b.wav", 3000, 3000),
        ],
        notes: vec![note("a-note", 1000, None), note("b-note", 4000, None)],
        technique_markers: vec![marker("a-mark", 1500), marker("b-mark", 4500)],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 2", at())
    }
}

fn drag(s: &mut Screen, track_id: &str, clip_id: &str, to_ms: i64) {
    s.vm.move_clip_start_live(track_id, clip_id, to_ms);
    s.act(|vm| vm.commit_track_move());
    s.settle();
}

fn note_times(track: &AudioTrack) -> Vec<(&str, i64)> {
    track
        .notes
        .iter()
        .map(|n| (n.id.as_str(), n.position_ms))
        .collect()
}

fn marker_times(track: &AudioTrack) -> Vec<(&str, i64)> {
    track
        .technique_markers
        .iter()
        .map(|m| (m.id.as_str(), m.position_ms))
        .collect()
}

#[test]
fn a_note_in_silence_a_clip_was_dropped_over_stays_when_the_clip_goes_back() {
    // The clip covered the note after the first drag, so the second took it
    // along: the note written in silence at 2 s ended up on the clip.
    let lane = AudioTrack {
        clips: vec![clip("c", "/pool/c.wav", 0, 1000)],
        notes: vec![note("on", 500, None)],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 1", at())
    };
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lane])),
        ..Setup::default()
    });
    s.call(|vm| vm.add_note("lane", 2000, None, "after"));
    s.settle();
    let after_id = s.track("lane").notes[1].id.clone();
    drag(&mut s, "lane", "c", 1500);
    let lane = s.track("lane");
    assert_eq!(note_times(&lane), [("on", 2000), (after_id.as_str(), 2000)]);
    drag(&mut s, "lane", "c", 0);
    let stored = f.repo.stored();
    let lane = &stored.vocal_tracks[0];
    let mut times = note_times(lane);
    times.sort();
    let mut expected = vec![("on", 500), (after_id.as_str(), 2000)];
    expected.sort();
    assert_eq!(times, expected, "everything back where it started");
}

#[test]
fn a_clip_dropped_over_another_clips_notes_leaves_them_when_dragged_back() {
    // Clip b dropped over a's note and marker, then dragged back, took them
    // along: a was left with none.
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![two_clip_lane()])),
        ..Setup::default()
    });
    drag(&mut s, "lane", "b", 500);
    let lane = s.track("lane");
    assert_eq!(note_times(&lane), [("a-note", 1000), ("b-note", 1500)]);
    assert_eq!(marker_times(&lane), [("a-mark", 1500), ("b-mark", 2000)]);
    drag(&mut s, "lane", "b", 3000);
    let stored = f.repo.stored();
    let lane = &stored.vocal_tracks[0];
    assert_eq!(note_times(lane), [("a-note", 1000), ("b-note", 4000)]);
    assert_eq!(marker_times(lane), [("a-mark", 1500), ("b-mark", 4500)]);
}

#[test]
fn deleting_a_clip_dropped_over_another_takes_only_its_own_notes() {
    // Kept by where the lane falls silent, b's note over a's audio stayed
    // and a's own were at risk wherever b had been dropped.
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![two_clip_lane()])),
        ..Setup::default()
    });
    drag(&mut s, "lane", "b", 500);
    s.act(|vm| vm.delete_clip("lane", "b"));
    s.settle();
    let stored = f.repo.stored();
    let lane = &stored.vocal_tracks[0];
    assert_eq!(note_times(lane), [("a-note", 1000)]);
    assert_eq!(marker_times(lane), [("a-mark", 1500)]);
}

/// Clips a (0–2 s) and b (6–8 s), and note n in the silence between them at
/// 3 s; a then dragged to 2.5 s, over n, and b deleted.
fn a_dropped_over_silence_and_b_gone() -> (Fixture, Screen) {
    let lane = AudioTrack {
        clips: vec![
            clip("a", "/pool/a.wav", 0, 2000),
            clip("b", "/pool/b.wav", 6000, 2000),
        ],
        notes: vec![note("n", 3000, None)],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 1", at())
    };
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lane])),
        ..Setup::default()
    });
    drag(&mut s, "lane", "a", 2500);
    assert_eq!(note_times(&s.track("lane")), [("n", 3000)], "it stays put");
    s.act(|vm| vm.delete_clip("lane", "b"));
    s.settle();
    assert_eq!(note_times(&s.track("lane")), [("n", 3000)], "not b's");
    (f, s)
}

#[test]
fn a_note_in_silence_is_not_lost_with_a_clip_dropped_over_it_once_another_clip_goes() {
    // Held while the lane kept the same clips, the silence went with b's
    // delete: n became a's, and a's delete took it.
    let (f, mut s) = a_dropped_over_silence_and_b_gone();
    s.act(|vm| vm.delete_clip("lane", "a"));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(note_times(&stored.vocal_tracks[0]), [("n", 3000)]);
}

#[test]
fn a_note_in_silence_stays_put_when_a_clip_dropped_over_it_goes_back_once_another_clip_goes() {
    let (f, mut s) = a_dropped_over_silence_and_b_gone();
    drag(&mut s, "lane", "a", 0);
    let stored = f.repo.stored();
    assert_eq!(note_times(&stored.vocal_tracks[0]), [("n", 3000)]);
}

#[test]
fn a_note_in_silence_is_taken_only_by_audio_recorded_over_it() {
    // New audio over a note in silence is what it annotates from then on,
    // and a take added elsewhere on the lane leaves it alone even when
    // dragged over it later.
    let lane = AudioTrack {
        clips: vec![clip("a", "/pool/a.wav", 0, 1000)],
        notes: vec![note("n", 3000, None), note("m", 6000, None)],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 1", at())
    };
    let mut p = seed_practice(Some(vec![lane]));
    p.timeline_duration_ms = 10_000;
    let (f, mut s) = Fixture::open(Setup {
        practice: p.clone(),
        ..Setup::default()
    });
    // A punch-in over n (and away from m), as a reload brings one in.
    let mut lane = (*p.vocal_tracks[0]).clone();
    lane.clips.push(clip("p", "/pool/p.wav", 2500, 1000));
    p.vocal_tracks = vec![Arc::new(lane)];
    f.repo.s().stored = Some(p);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    drag(&mut s, "lane", "p", 5500);
    drag(&mut s, "lane", "p", 7000);
    let stored = f.repo.stored();
    assert_eq!(
        note_times(&stored.vocal_tracks[0]),
        [("n", 7500), ("m", 6000)],
        "n rode the punch-in, m stayed where it was"
    );
}

#[test]
fn a_note_in_silence_a_clip_was_dropped_over_stays_out_of_its_halves_after_a_split() {
    // The halves are new clips: decided again, the first half, heard over
    // the note, took it along on its next drag.
    let mut single = take("single", "Take 1", "/pool/take1.wav");
    single.notes = vec![note("n", 2000, None)];
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![single])),
        ..Setup::default()
    });
    let whole = s.track("single").clips[0].id.clone();
    drag(&mut s, "single", &whole, 1500);
    set_position(&mut s, 2200);
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    assert_eq!(s.practice().vocal_tracks.len(), 2, "split");
    let first_clip = s.track("single").clips[0].id.clone();
    drag(&mut s, "single", &first_clip, 3000);
    let stored = f.repo.stored();
    assert_eq!(note_times(&stored.vocal_tracks[0]), [("n", 2000)]);
}

/// Closes `s` and opens the practice again, as a relaunch does: the
/// arrange's view kept first, as the screen keeps it after each message.
fn reopen(f: &Fixture, mut s: Screen) -> Screen {
    s.vm.keep_view_state();
    drop(s);
    let mut s = f.screen(Parts::default());
    s.settle();
    s
}

#[test]
fn after_a_reopen_deleting_a_clip_dropped_over_another_still_takes_only_its_own_notes() {
    // Decided again by where they lay, a's note and marker were b's once
    // the practice was opened again, and b's delete took them.
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![two_clip_lane()])),
        ..Setup::default()
    });
    drag(&mut s, "lane", "b", 500);
    let mut s = reopen(&f, s);
    s.act(|vm| vm.delete_clip("lane", "b"));
    s.settle();
    let stored = f.repo.stored();
    let lane = &stored.vocal_tracks[0];
    assert_eq!(note_times(lane), [("a-note", 1000)]);
    assert_eq!(marker_times(lane), [("a-mark", 1500)]);
}

#[test]
fn after_a_reopen_a_clip_dropped_over_another_leaves_its_notes_when_dragged_back() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![two_clip_lane()])),
        ..Setup::default()
    });
    drag(&mut s, "lane", "b", 500);
    let mut s = reopen(&f, s);
    // The first drag stops at the reopened timeline's tail, which then
    // grows (see `a_move_never_shrinks_the_timeline_and_a_reopen_lays_it_out_afresh`).
    drag(&mut s, "lane", "b", 3000);
    drag(&mut s, "lane", "b", 3000);
    let stored = f.repo.stored();
    let lane = &stored.vocal_tracks[0];
    assert_eq!(note_times(lane), [("a-note", 1000), ("b-note", 4000)]);
    assert_eq!(marker_times(lane), [("a-mark", 1500), ("b-mark", 4500)]);
}

#[test]
fn after_a_reopen_a_clip_dropped_over_a_note_in_silence_leaves_it_when_dragged_back() {
    // A note on the clip and one written in the silence past it; the clip
    // dropped over the second, the practice reopened, the clip dragged
    // back. Decided again by where it lay, the silence's note was the
    // clip's after the reopen and rode back with it.
    let lane = AudioTrack {
        clips: vec![clip("a", "/pool/a.wav", 0, 10_000)],
        notes: vec![note("own", 5000, None), note("after", 20_000, None)],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 1", at())
    };
    // Laid out on the note's 20 s and its 3 s tail: the clip goes to its end.
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lane])),
        ..Setup::default()
    });
    drag(&mut s, "lane", "a", 13_000);
    assert_eq!(
        note_times(&s.track("lane")),
        [("own", 18_000), ("after", 20_000)],
        "the clip now lies over the silence's note"
    );
    let mut s = reopen(&f, s);
    drag(&mut s, "lane", "a", 0);
    let stored = f.repo.stored();
    assert_eq!(
        note_times(&stored.vocal_tracks[0]),
        [("own", 5000), ("after", 20_000)]
    );
}

/// A 16 s take under a 24 s backing: laid out on 24 s and its 3.6 s tail.
fn backing_over_take() -> SongPractice {
    let mut p = seed_practice(Some(vec![AudioTrack::new(
        "t1",
        AudioTrackKind::Vocal,
        "Take 1",
        at(),
    )
    .with_audio("/pool/t1.wav", 0, 16_000, Vec::new())]));
    p.accompaniment = Some(Arc::new(
        AudioTrack::new("acc", AudioTrackKind::Accompaniment, "Backing", at()).with_audio(
            "/pool/acc.wav",
            0,
            24_000,
            Vec::new(),
        ),
    ));
    p
}

/// The engine's last seek, in ms.
fn last_seek(f: &Fixture) -> Option<u64> {
    guard(&f.engine.calls)
        .iter()
        .rev()
        .find_map(|c| c.strip_prefix("seek:").and_then(|ms| ms.parse().ok()))
}

// A 24 s backing over a 16 s take, the loop at 19.7–24 s: deleting the
// backing left a 0.15 s loop at 15.85 s, the playhead outside it, under a
// ruler and a time display still as long as the backing.
#[test]
fn deleting_the_backing_fits_the_timeline_to_what_is_left_and_the_loop_with_it() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: backing_over_take(),
        ..Setup::default()
    });
    assert_eq!(s.practice().timeline_duration_ms, 24_000 + 3600);
    s.act(|vm| vm.playback_do(|p, h| p.set_loop_start(h, 19_700)));
    s.act(|vm| vm.playback_do(|p, h| p.toggle_loop(h)));
    s.act(|vm| vm.delete_track("acc"));
    s.settle();
    // As an opening lays 16 s out: the content and its tail.
    assert_eq!(s.practice().timeline_duration_ms, 16_000 + 2400);
    let (on, start, end, _) = s.vm.playback().loop_state();
    assert_eq!((on, start, end), (true, 0, 16_000), "the whole content");
    assert!(s.vm.playback().position() < Duration::from_millis(16_000));
}

// Zoomed in a little (to 22 s of 27.6 s), then the backing deleted: the
// timeline fitted to 18.4 s, under the zoom's span, and the whole of it
// showed with the slider at 0. The span was kept all the same: the take
// dragged on into the tail twice grew the timeline to 24.3 s, of which
// only 22 s showed, the slider off 0 though nobody had zoomed since.
#[test]
fn a_zoom_the_timeline_shrank_under_is_fit_all_again() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: backing_over_take(),
        ..Setup::default()
    });
    s.act(|vm| vm.playback_do(|p, h| p.zoom_timeline(h, 0.8)));
    assert!(
        s.vm.with_playback(|p, h| p.timeline_zoom(h)) > 0.0,
        "zoomed"
    );
    s.act(|vm| vm.delete_track("acc"));
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 16_000 + 2400);
    let clip = s.track("t1").clips[0].id.clone();
    // A drag reaches as far as the timeline's end, growing it by its tail.
    drag(&mut s, "t1", &clip, 10_000);
    drag(&mut s, "t1", &clip, 10_000);
    assert!(
        s.practice().timeline_duration_ms > 22_080,
        "grown past the zoom"
    );
    let (zoom, span, extent) =
        s.vm.with_playback(|p, h| (p.timeline_zoom(h), p.view_span_ms(h), p.extent_ms(h)));
    assert_eq!((zoom, span), (0.0, extent), "the whole timeline");
}

// One clip left (0–16 s) under a loop at 6.1–16 s: deleting it ran the
// loop's end on to the timeline's, 18.4 s, over silence, and kept that
// timeline, where an empty practice opens on 20 s. Emptied, the practice
// is laid out as a new one: its 20 s, and its loop the whole of it, as a
// loop with no audio left in it goes back to the whole.
#[test]
fn deleting_the_last_clip_lays_the_practice_out_as_a_new_empty_one() {
    let one_clip = AudioTrack::new("t1", AudioTrackKind::Vocal, "Take 1", at()).with_audio(
        "/pool/t1.wav",
        0,
        16_000,
        Vec::new(),
    );
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![one_clip])),
        ..Setup::default()
    });
    assert_eq!(s.practice().timeline_duration_ms, 18_400);
    s.act(|vm| vm.playback_do(|p, h| p.set_loop_start(h, 6_100)));
    s.act(|vm| vm.playback_do(|p, h| p.toggle_loop(h)));
    let (on, start, end, _) = s.vm.playback().loop_state();
    assert_eq!((on, start, end), (true, 6_100, 16_000));
    let clip = s.track("t1").clips[0].id.clone();
    s.act(|vm| vm.delete_clip("t1", &clip));
    s.settle();
    assert_eq!(s.practice().content_end_ms(), 0, "nothing left");
    // A new empty practice, for the comparison.
    let (_g, new) = Fixture::open(Setup {
        practice: seed_practice(Some(Vec::new())),
        ..Setup::default()
    });
    let empty = new.practice().timeline_duration_ms;
    assert_eq!(empty, 20_000);
    assert_eq!(s.practice().timeline_duration_ms, empty, "a new one's");
    let (on, start, end, follows) = s.vm.playback().loop_state();
    assert_eq!(
        (on, start, end, follows),
        (true, 0, empty, true),
        "the whole of it, as a new one's"
    );
    // So it opens again.
    let s = reopen(&f, s);
    assert_eq!(s.practice().timeline_duration_ms, empty);
}

// The fitted timeline went to the store with the delete's save: the
// practice's whole row rewritten under a fresh HLC for it alone, which on
// sync beat a lyric, title or mix edit made meanwhile on another device.
#[test]
fn a_timeline_a_delete_fits_rides_only_with_a_change_to_the_practices_own_row() {
    let mut p = backing_over_take();
    p.timeline_duration_ms = 30_000;
    let (f, mut s) = Fixture::open(Setup {
        practice: p,
        ..Setup::default()
    });
    s.act(|vm| vm.delete_track("acc"));
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 18_400, "fitted here");
    let stored = f.repo.stored();
    assert!(stored.accompaniment.is_none(), "the delete saved");
    assert_eq!(stored.timeline_duration_ms, 30_000, "the row's own length");
    // A change of the row's own: the length goes with it.
    let call = s.call(|vm| vm.set_lyrics_text("first line"));
    assert!(s.landed(call));
    s.settle();
    assert_eq!(f.repo.stored().timeline_duration_ms, 18_400);
}

// The same for a timeline grown past its end: a take from another device
// grew it, and the next save of a take's rename wrote the practice's row
// for that alone.
#[test]
fn a_timeline_grown_past_its_end_is_no_reason_to_write_the_practices_row() {
    let (f, mut s) = Fixture::open(Setup::default());
    let mut stored = f.repo.stored();
    let mut far = take("far", "Far", "/pool/far.wav");
    far.clips[0].start_ms = 60_000;
    stored.vocal_tracks.push(Arc::new(far));
    stored.timeline_duration_ms = 20_000;
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert_eq!(
        s.practice().timeline_duration_ms,
        61_000 + 9150,
        "grown here"
    );
    s.act(|vm| vm.rename_track("single", "renamed"));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks[0].display_name, "renamed");
    assert_eq!(stored.timeline_duration_ms, 20_000, "the row's own length");
}

// Its length unwritten, a reopen lays the timeline out on what the practice
// holds: the ruler and the loop keep to what is left.
#[test]
fn after_a_delete_a_reopen_fits_the_timeline_and_the_ruler_and_the_loop_agree() {
    // The row's own length as a save made before the delete left it.
    let saved = || {
        let mut p = backing_over_take();
        p.timeline_duration_ms = 24_000 + 3600;
        p
    };
    let (f, mut s) = Fixture::open(Setup {
        practice: saved(),
        ..Setup::default()
    });
    s.act(|vm| vm.playback_do(|p, h| p.toggle_loop(h)));
    s.act(|vm| vm.delete_track("acc"));
    s.settle();
    assert_eq!(f.repo.stored().timeline_duration_ms, 27_600, "unwritten");
    // Opened again: on what it holds, not the row's.
    let mut fresh = f.screen(Parts::default());
    fresh.settle();
    assert_eq!(fresh.practice().timeline_duration_ms, 18_400);
    assert_eq!(
        fresh.vm.with_playback(|p, h| p.view_span_ms(h)),
        18_400,
        "the ruler"
    );
    drop(fresh);
    // Opened again where the view was kept: the loop keeps to the audio.
    let s = reopen(&f, s);
    assert_eq!(s.practice().timeline_duration_ms, 18_400);
    assert_eq!(s.vm.with_playback(|p, h| p.view_span_ms(h)), 18_400);
    let (on, start, end, _) = s.vm.playback().loop_state();
    assert_eq!((on, start, end), (true, 0, 16_000), "the loop");
    // And deleted on another device while the practice was closed: the
    // opening lays out what it holds now.
    let (f, mut s) = Fixture::open(Setup {
        practice: saved(),
        ..Setup::default()
    });
    s.vm.keep_view_state();
    drop(s);
    let mut stored = f.repo.stored();
    stored.accompaniment = None;
    f.repo.s().stored = Some(stored);
    let mut s = f.screen(Parts::default());
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 18_400);
}

// The timeline only ever grows under a move, so that a move cannot rescale
// it under the drag. A reopen lays it out on what the practice holds: the
// room a move left past the content is gone, but every drop into the tail
// grows the timeline by a tail again, so a clip dragged left is dragged back
// a tail at a time.
#[test]
fn a_move_never_shrinks_the_timeline_and_a_reopen_lays_it_out_afresh() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![two_clip_lane()])),
        ..Setup::default()
    });
    // 6 s and its 2 s tail.
    assert_eq!(s.practice().timeline_duration_ms, 8000);
    drag(&mut s, "lane", "b", 500);
    assert_eq!(s.practice().content_end_ms(), 3500);
    assert_eq!(s.practice().timeline_duration_ms, 8000, "the move kept it");
    let mut s = reopen(&f, s);
    assert_eq!(s.practice().timeline_duration_ms, 3500 + 2000, "the reopen");
    let start = |s: &Screen| {
        let lane = s.track("lane");
        lane.clips.iter().find(|c| c.id == "b").expect("b").start_ms
    };
    drag(&mut s, "lane", "b", 4000);
    assert_eq!(start(&s), 2500, "to the end of the tail");
    assert_eq!(s.practice().timeline_duration_ms, 5500 + 2000, "grown");
    drag(&mut s, "lane", "b", 4000);
    assert_eq!(start(&s), 4000, "and on past where it was");
}

// What the practice holds reached into the tail without passing the end
// (notes added at the very end), and the timeline grew only once it did:
// the page gave the content no tail, where the next opening did.
#[test]
fn content_reaching_into_the_tail_grows_the_timeline_by_a_tail() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![two_clip_lane()])),
        ..Setup::default()
    });
    assert_eq!(s.practice().timeline_duration_ms, 8000);
    s.call(|vm| vm.add_note("lane", 7900, None, "at the end"));
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 7900 + 2000);
    assert_eq!(
        s.practice().timeline_duration_ms,
        s.practice().opening_timeline_ms(),
        "what an opening lays it out on"
    );
    // A note deleted short of the end leaves the timeline as it is.
    s.act(|vm| vm.delete_note("lane", "a-note"));
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 7900 + 2000);
}

/// Another device's lyrics (`lyrics`) or title (`title`), stored behind the
/// screen's back.
fn changed_elsewhere(f: &Fixture, lyrics: Option<&str>, title: Option<&str>) {
    let mut stored = f.repo.stored();
    if let Some(text) = lyrics {
        stored.lyrics = vec![LyricLine::new(text, None)];
    }
    if let Some(title) = title {
        stored.title = title.into();
    }
    f.repo.s().stored = Some(stored);
}

// A reopen put back the timeline a move had left longer than what the
// practice holds (as it then did), and the page, changed in nothing a save
// writes, counted as holding an unsaved change: another device's lyrics or
// title never showed, and the next save here wrote the practice's row over
// them. A reopen still lays out a timeline the row lacks.
#[test]
fn after_a_reopen_on_a_timeline_its_row_lacks_another_devices_lyrics_and_title_show() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![two_clip_lane()])),
        ..Setup::default()
    });
    drag(&mut s, "lane", "b", 500);
    let mut s = reopen(&f, s);
    assert_eq!(s.practice().timeline_duration_ms, 5500);
    assert_ne!(f.repo.stored().timeline_duration_ms, 5500, "not the row's");
    changed_elsewhere(&f, Some("from the other device"), None);
    let loads = f.repo.s().loads;
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert_eq!(f.repo.s().loads, loads + 1, "read again");
    assert_eq!(s.practice().lyrics[0].text, "from the other device");
    changed_elsewhere(&f, None, Some("Renamed elsewhere"));
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert_eq!(s.practice().title, "Renamed elsewhere");
    assert_eq!(s.practice().timeline_duration_ms, 5500, "still the page's");
    // And this page's own next save carries both.
    s.act(|vm| vm.rename_track("lane", "Lead"));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.lyrics[0].text, "from the other device");
    assert_eq!(stored.title, "Renamed elsewhere");
}

// The same for a change that landed while the page was still reading: the
// reload owed once the load is done was skipped as well. A timeline an
// earlier build kept with the view is passed over.
#[test]
fn a_remote_change_during_a_load_shows_once_it_is_done() {
    let owners = Arc::new(NoteOwnerStore::new(Arc::new(MemoryStorage::default())));
    let serde_json::Value::Object(doc) = serde_json::json!({
        "timeline": {"ms": 5000, "reach": 1000},
    }) else {
        unreachable!()
    };
    owners.keep_view("p1", doc);
    let gate = Gate::new();
    let (f, mut s) = Fixture::open(Setup {
        first_load: Some(Arc::clone(&gate)),
        note_owners: Some(owners),
        ..Setup::default()
    });
    // Read, not yet landed.
    s.pump_until(|_| f.repo.s().stale_load_gate.is_none());
    changed_elsewhere(&f, Some("from the other device"), Some("Renamed elsewhere"));
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    gate.open();
    s.settle();
    assert_eq!(
        s.practice().timeline_duration_ms,
        s.practice().opening_timeline_ms(),
        "the opening's, not the kept one"
    );
    assert_ne!(s.practice().timeline_duration_ms, 5000);
    assert_eq!(s.practice().lyrics[0].text, "from the other device");
    assert_eq!(s.practice().title, "Renamed elsewhere");
}

// The playhead paused at 25 s, the loop off: another device deleted the
// backing, and the reload took a shorter timeline with the playhead left
// past its end, undrawn, the time readout past the length.
#[test]
fn a_delete_on_another_device_fits_the_timeline_and_holds_the_playhead() {
    let (f, mut s) = Fixture::open(Setup {
        practice: backing_over_take(),
        ..Setup::default()
    });
    set_position(&mut s, 25_000);
    let mut stored = f.repo.stored();
    stored.accompaniment = None;
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert!(s.practice().accompaniment.is_none());
    assert_eq!(s.practice().timeline_duration_ms, 18_400, "fitted");
    assert_eq!(last_seek(&f), Some(16_000), "to the audio's end");
    // A remote change that deletes nothing keeps the timeline as it is.
    let mut stored = f.repo.stored();
    stored.title = "Renamed".into();
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert_eq!(s.practice().title, "Renamed");
    assert_eq!(s.practice().timeline_duration_ms, 18_400);
}

// Another device deleted the backing and recorded a short take, and one
// reload brought both: a clip had come as well as gone, so the reload was
// not read as a delete, and the page kept the backing's length where Home
// showed the takes'.
#[test]
fn a_delete_and_a_new_take_on_another_device_in_one_reload_fit_the_timeline() {
    let (f, mut s) = Fixture::open(Setup {
        practice: backing_over_take(),
        ..Setup::default()
    });
    assert_eq!(
        s.practice().timeline_duration_ms,
        timeline_for(24_000),
        "the backing's"
    );
    let mut stored = f.repo.stored();
    stored.accompaniment = None;
    let mut short = take("t2", "Take 2", "/pool/t2.wav");
    short.clips = vec![clip("c2", "/pool/t2.wav", 2000, 5000)];
    stored.vocal_tracks.push(Arc::new(short));
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert!(s.practice().accompaniment.is_none());
    assert!(s.vm.track_by_id("t2").is_some(), "the new take, taken in");
    assert_eq!(s.practice().timeline_duration_ms, 18_400, "fitted");
}

// A split or a merge gives the clips it takes new ids, so a reload read
// either as a delete there and fitted the timeline: the room a move here
// had left past the content was gone, where a move never shrinks it.
#[test]
fn a_split_or_a_merge_on_another_device_keeps_the_timeline_as_it_was() {
    // A 4 s take at 2 s, dragged to the start: 8 s over 4 s.
    let mut lead = take("lead", "Lead", "/pool/lead.wav");
    lead.clips = vec![clip("c", "/pool/lead.wav", 2000, 4000)];
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lead])),
        ..Setup::default()
    });
    drag(&mut s, "lead", "c", 0);
    assert_eq!(s.practice().timeline_duration_ms, 8000);
    // Split at 1.5 s: the second half a take of its own, measured again
    // from its file a millisecond short.
    let mut stored = f.repo.stored();
    let lead = Arc::clone(&stored.vocal_tracks[0]);
    let mut second = take("lead-2", "Lead (2)", "/pool/lead-2.wav");
    second.clips = vec![clip("c2", "/pool/lead-2.wav", 1500, 2499)];
    stored.vocal_tracks = vec![
        Arc::new(AudioTrack {
            clips: vec![clip("c1", "/pool/lead-1.wav", 0, 1500)],
            ..(*lead).clone()
        }),
        Arc::new(second),
    ];
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert!(s.vm.track_by_id("lead-2").is_some(), "the split, taken in");
    assert_eq!(s.practice().timeline_duration_ms, 8000, "after a split");
    // The second half dragged on to 5 s here (into the tail, which grows
    // the timeline), then merged there into the first, appended to it: the
    // gap between them closes, and what the practice holds ends 3.5 s
    // sooner.
    drag(&mut s, "lead-2", "c2", 5000);
    assert_eq!(s.practice().content_end_ms(), 7499);
    assert_eq!(s.practice().timeline_duration_ms, 7499 + 2000);
    let mut stored = f.repo.stored();
    let first = Arc::clone(&stored.vocal_tracks[0]);
    stored.vocal_tracks = vec![Arc::new(AudioTrack {
        clips: vec![clip("m", "/pool/merged.wav", 0, 1500 + 2499)],
        ..(*first).clone()
    })];
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert!(s.vm.track_by_id("lead-2").is_none(), "the merge, taken in");
    assert_eq!(s.practice().content_end_ms(), 3999);
    assert_eq!(s.practice().timeline_duration_ms, 9499, "after a merge");
}

// Clips an earlier build measured hold their lengths on the waveform's
// 10 ms grid, short of their audio; a merge on another device measures its
// joined file exactly, 20 ms longer than the two clips it took. The reload
// read that as other audio, so as a delete, and fitted the timeline.
#[test]
fn a_merge_on_another_device_of_clips_an_earlier_build_measured_keeps_the_timeline() {
    // 1.5 s and 2.5 s of audio, stored 10 ms short of each.
    let mut lead = take("lead", "Lead", "/pool/lead.wav");
    lead.clips = vec![clip("a", "/pool/lead.wav", 0, 1490)];
    let mut harmony = take("harmony", "Harmony", "/pool/harmony.wav");
    harmony.clips = vec![clip("b", "/pool/harmony.wav", 5000, 2490)];
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lead, harmony])),
        ..Setup::default()
    });
    let before = s.practice().timeline_duration_ms;
    assert!(before >= 7490, "{before}");
    // Harmony merged down into Lead there: the gap closes.
    let mut stored = f.repo.stored();
    let first = Arc::clone(&stored.vocal_tracks[0]);
    stored.vocal_tracks = vec![Arc::new(AudioTrack {
        clips: vec![clip("m", "/pool/merged.wav", 0, 1500 + 2500)],
        ..(*first).clone()
    })];
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert!(s.vm.track_by_id("harmony").is_none(), "the merge, taken in");
    assert_eq!(s.practice().content_end_ms(), 4000);
    assert_eq!(s.practice().timeline_duration_ms, before, "kept");
}

/// Changes the stored practice behind the screen's back, as a sync from
/// another device does, and has the screen read it again.
fn elsewhere(f: &Fixture, s: &mut Screen, edit: impl FnOnce(&mut SongPractice)) {
    let mut stored = f.repo.stored();
    edit(&mut stored);
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
}

/// Practice `p`'s take `t1`, changed by `edit`.
fn edit_take(p: &mut SongPractice, edit: impl FnOnce(&mut AudioTrack)) {
    let at = p
        .vocal_tracks
        .iter()
        .position(|t| t.id == "t1")
        .expect("take t1");
    let mut take = (*p.vocal_tracks[at]).clone();
    edit(&mut take);
    p.vocal_tracks[at] = Arc::new(take);
}

// Over a 24 s backing, a note at 27 s, a technique marker at 26 s and a lyric
// line timed at 25 s grew the page. Deleted on another device, they left it
// there over nothing (a reopen fitted it to what was left), though the same
// deletes here fit it. A line tapped earlier there is a move, which never
// shrinks the timeline.
#[test]
fn marks_deleted_on_another_device_past_the_audio_fit_the_timeline() {
    use vocara_model::models::lyric_line::LyricLine;
    let mut p = backing_over_take();
    edit_take(&mut p, |t| {
        t.notes = vec![note("early", 2000, None), note("late", 27_000, None)];
        t.technique_markers = vec![marker("far", 26_000)];
    });
    p.lyrics = vec![
        LyricLine::new("first", Some(2000)),
        LyricLine::new("past the audio", Some(25_000)),
    ];
    let (f, mut s) = Fixture::open(Setup {
        practice: p,
        ..Setup::default()
    });
    assert_eq!(s.practice().timeline_duration_ms, timeline_for(27_000));
    elsewhere(&f, &mut s, |p| {
        edit_take(p, |t| t.notes.retain(|n| n.id != "late"))
    });
    assert_eq!(s.track("t1").notes.len(), 1);
    assert_eq!(
        s.practice().timeline_duration_ms,
        timeline_for(26_000),
        "fitted to the marker"
    );
    elsewhere(&f, &mut s, |p| {
        edit_take(p, |t| t.technique_markers.clear())
    });
    assert_eq!(
        s.practice().timeline_duration_ms,
        timeline_for(25_000),
        "fitted to the lyric line"
    );
    // A note deleted short of the end keeps it.
    elsewhere(&f, &mut s, |p| edit_take(p, |t| t.notes.clear()));
    assert_eq!(s.practice().timeline_duration_ms, timeline_for(25_000));
    // Tapped earlier there: a move.
    elsewhere(&f, &mut s, |p| p.lyrics[1].time_ms = Some(5000));
    assert_eq!(s.practice().lyrics[1].time_ms, Some(5000));
    assert_eq!(
        s.practice().timeline_duration_ms,
        timeline_for(25_000),
        "kept"
    );
    // Tapped past the audio again (which grows it), then its time cleared.
    elsewhere(&f, &mut s, |p| p.lyrics[1].time_ms = Some(25_500));
    assert_eq!(s.practice().timeline_duration_ms, timeline_for(25_500));
    elsewhere(&f, &mut s, |p| p.lyrics[1].time_ms = None);
    assert_eq!(
        s.practice().timeline_duration_ms,
        timeline_for(24_000),
        "fitted to the backing"
    );
    // And a line deleted.
    elsewhere(&f, &mut s, |p| p.lyrics[1].time_ms = Some(25_500));
    elsewhere(&f, &mut s, |p| p.lyrics.truncate(1));
    assert_eq!(s.practice().timeline_duration_ms, timeline_for(24_000));
}

// Clips an earlier build splits are measured on the waveform's 10 ms grid,
// short of their audio: halves 10 ms short each read as other audio, so as
// a delete, and the room a move here had left past the content was gone.
#[test]
fn a_split_on_another_device_by_an_earlier_build_keeps_the_timeline() {
    let mut lead = take("lead", "Lead", "/pool/lead.wav");
    lead.clips = vec![clip("c", "/pool/lead.wav", 2000, 4000)];
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lead])),
        ..Setup::default()
    });
    drag(&mut s, "lead", "c", 0);
    assert_eq!(s.practice().timeline_duration_ms, 8000);
    elsewhere(&f, &mut s, |p| {
        let lead = (*p.vocal_tracks[0]).clone();
        p.vocal_tracks[0] = Arc::new(AudioTrack {
            clips: vec![
                clip("c1", "/pool/lead-1.wav", 0, 1490),
                clip("c2", "/pool/lead-2.wav", 1500, 2490),
            ],
            ..lead
        });
    });
    assert_eq!(s.practice().content_end_ms(), 3990);
    assert_eq!(s.practice().timeline_duration_ms, 8000, "kept");
}

// Another device deleted the last take and duplicated one as long as it: a
// clip went and one holding as much audio came, which read as a split, and
// the page kept the deleted take's length.
#[test]
fn a_delete_and_a_duplicate_as_long_on_another_device_fit_the_timeline() {
    let mut first = take("first", "Take 1", "/pool/first.wav");
    first.clips = vec![clip("a", "/pool/first.wav", 0, 4000)];
    let mut last = take("last", "Take 2", "/pool/last.wav");
    last.clips = vec![clip("b", "/pool/last.wav", 10_000, 4000)];
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![first, last])),
        ..Setup::default()
    });
    assert_eq!(s.practice().timeline_duration_ms, timeline_for(14_000));
    elsewhere(&f, &mut s, |p| {
        let mut copy = take("copy", "Take 1 copy", "/pool/first.wav");
        copy.clips = vec![clip("a2", "/pool/first.wav", 0, 4000)];
        p.vocal_tracks = vec![Arc::clone(&p.vocal_tracks[0]), Arc::new(copy)];
    });
    assert!(s.vm.track_by_id("last").is_none());
    assert_eq!(s.practice().timeline_duration_ms, timeline_for(4000));
}

// A note at 50 s over a 60 s backing and a 30 s take: deleting the backing
// fitted the timeline to the take's 30 s alone, and the note fell off the
// end of its lane, where nothing could reach or open it.
#[test]
fn a_note_past_the_audio_stays_on_its_lane_when_the_backing_goes() {
    use crate::ui::song_practice_detail::widgets::analysis_lanes::{
        marker_box, notes_lane, Message,
    };
    use iced::{Settings, Size};
    use iced_test::Simulator;
    use vocara_model::models::lyric_line::LyricLine;
    let mut take = AudioTrack::new("t1", AudioTrackKind::Vocal, "Take 1", at()).with_audio(
        "/pool/t1.wav",
        0,
        30_000,
        Vec::new(),
    );
    take.notes = vec![note("early", 10_000, None), note("late", 50_000, None)];
    let mut p = seed_practice(Some(vec![take]));
    p.accompaniment = Some(Arc::new(
        AudioTrack::new("acc", AudioTrackKind::Accompaniment, "Backing", at()).with_audio(
            "/pool/acc.wav",
            0,
            60_000,
            Vec::new(),
        ),
    ));
    let (_f, mut s) = Fixture::open(Setup {
        practice: p.clone(),
        ..Setup::default()
    });
    s.act(|vm| vm.delete_track("acc"));
    s.settle();
    let timeline = s.practice().timeline_duration_ms;
    assert_eq!(timeline, 50_000 + 7_500, "the note and its tail");
    assert!(
        marker_box(50_000, None, timeline, 0, 1000.0).is_some(),
        "the note on its lane"
    );
    assert!(s.track("t1").notes.iter().any(|n| n.id == "late"));
    // The notes lane as the arrange shows it, the whole timeline across:
    // every note its header counts is drawn, and each opens from there.
    let t1 = s.track("t1");
    let mut ui = Simulator::with_size(
        Settings::default(),
        Size::new(1440.0, 56.0),
        notes_lane(&t1, timeline, 0, 0),
    );
    assert!(ui.find("2 notes").is_ok(), "the lane's count");
    for label in ["early", "late"] {
        let _ = ui
            .click(label)
            .unwrap_or_else(|_| panic!("{label}: drawn on its lane"));
    }
    let opened: Vec<_> = ui.into_messages().collect();
    assert!(
        matches!(
            opened.as_slice(),
            [Message::EditNote(a), Message::EditNote(b)] if a == "early" && b == "late"
        ),
        "{opened:?}"
    );
    // A timed lyric past the audio holds the timeline open the same way.
    p.lyrics = vec![LyricLine::new("Last line", Some(54_000))];
    let (_f, mut s) = Fixture::open(Setup {
        practice: p,
        ..Setup::default()
    });
    s.act(|vm| vm.delete_track("acc"));
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 54_000 + 8_100);
}

// The arrange forgot which takes were folded out, the lanes each showed and
// the loop with its region as soon as the page was left.
#[test]
fn a_reopen_restores_the_folded_takes_their_lanes_and_the_loop() {
    use crate::ui::song_practice_detail::view_model::analysis_cache::AnalysisLane;
    use std::collections::BTreeSet;
    let (f, mut s) = Fixture::open(Setup::default());
    s.act(|vm| vm.analysis_do(|a, h| a.toggle_track_expanded("multi", h)));
    s.act(|vm| vm.analysis_do(|a, h| a.toggle_track_expanded("single", h)));
    s.act(|vm| vm.analysis_do(|a, h| a.toggle_lane("single", AnalysisLane::Notes, h)));
    s.act(|vm| vm.playback_do(|p, h| p.toggle_loop(h)));
    s.act(|vm| vm.playback_do(|p, h| p.set_loop_start(h, 200)));
    s.act(|vm| vm.playback_do(|p, h| p.set_loop_end(h, 800)));
    // What the screen does after each message.
    s.vm.keep_view_state();
    let mut s = reopen(&f, s);
    let a = s.vm.analysis();
    assert_eq!(a.fold_out().0, ["multi", "single"], "in the order folded");
    assert_eq!(
        a.lanes_for("single"),
        BTreeSet::from([AnalysisLane::Pitch, AnalysisLane::Notes])
    );
    assert_eq!(a.lanes_for("multi"), BTreeSet::from([AnalysisLane::Pitch]));
    assert_eq!(s.vm.playback().loop_state(), (true, 200, 800, false));
    // Folded again and the loop off: so the next opening finds it.
    s.act(|vm| vm.analysis_do(|a, h| a.toggle_track_expanded("multi", h)));
    s.act(|vm| vm.playback_do(|p, h| p.toggle_loop(h)));
    s.vm.keep_view_state();
    let s = reopen(&f, s);
    assert_eq!(s.vm.analysis().fold_out().0, ["single"]);
    assert!(!s.vm.playback().loop_state().0);
}

/// The default practice with a backing, which an opening selects first.
fn with_backing() -> SongPractice {
    let mut p = seed_practice(None);
    p.accompaniment = Some(Arc::new(
        AudioTrack::new("acc", AudioTrackKind::Accompaniment, "Backing", at()).with_audio(
            "/pool/acc.wav",
            0,
            2000,
            Vec::new(),
        ),
    ));
    p
}

// Reopening a practice selected the backing every time: the dock and the
// right panel opened on "The backing track has no voice analysis.", and the
// take had to be selected again on every visit.
#[test]
fn a_reopen_selects_the_track_selected_when_it_was_left() {
    let (f, mut s) = Fixture::open(Setup {
        practice: with_backing(),
        ..Setup::default()
    });
    assert_eq!(s.vm.selected_track_id(), Some("acc"), "the opening's own");
    s.act(|vm| vm.select_track("multi"));
    // What the screen does after each message.
    s.vm.keep_view_state();
    let s = reopen(&f, s);
    assert_eq!(s.vm.selected_track_id(), Some("multi"));
    assert_eq!(s.vm.selected_clip_id(), None);
}

// A bus selected when the practice was left reopened on the backing: only
// a track was kept. A bus, a take and the backing each come back.
#[test]
fn a_reopen_selects_the_bus_take_or_backing_selected_when_it_was_left() {
    let (f, mut s) = Fixture::open(Setup {
        practice: with_backing(),
        ..Setup::default()
    });
    s.act(|vm| vm.mixer_do(|m, h| m.create_bus(h, "Verb")));
    s.settle();
    let bus = s.practice().fx_buses[0].id.clone();
    s.vm.select_bus(Some(&bus));
    let mut s = reopen(&f, s);
    assert_eq!(s.vm.selected_bus_id(), Some(bus.as_str()));
    assert_eq!(s.vm.selected_track_id(), None, "a bus or a track, not both");
    s.act(|vm| vm.select_track("multi"));
    let mut s = reopen(&f, s);
    assert_eq!(s.vm.selected_track_id(), Some("multi"));
    assert_eq!(s.vm.selected_bus_id(), None);
    s.vm.select_bus(Some(&bus));
    s.act(|vm| vm.select_track("acc"));
    let s = reopen(&f, s);
    assert_eq!(s.vm.selected_track_id(), Some("acc"));
    assert_eq!(s.vm.selected_bus_id(), None);
}

// The lane the selection fell to as a take was deleted reopened as if it
// had been picked, and REC recorded into it.
#[test]
fn a_reopen_arms_the_take_picked_but_not_one_the_selection_fell_to() {
    let takes = ["t1", "t2", "t3"].map(|id| take(id, id, &format!("/pool/{id}.wav")));
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(takes.to_vec())),
        ..Setup::default()
    });
    s.act(|vm| vm.select_track("t2"));
    let mut s = reopen(&f, s);
    assert_eq!(s.vm.record_target_id().as_deref(), Some("t2"));
    s.act(|vm| vm.delete_track("t2"));
    s.settle();
    let mut s = reopen(&f, s);
    assert_eq!(s.vm.selected_track_id(), Some("t1"));
    assert_eq!(s.vm.record_target_id(), None);
    s.act(|vm| vm.select_track("t1"));
    let s = reopen(&f, s);
    assert_eq!(s.vm.record_target_id().as_deref(), Some("t1"));
}

// The right panel reopened on Lyrics whatever tab it was left on.
#[test]
fn a_reopen_shows_the_right_panels_tab_it_was_left_on() {
    let (f, mut s) = Fixture::open(Setup::default());
    assert_eq!(s.vm.right_tab(), RightTab::Lyrics, "the first opening's");
    for tab in [RightTab::Techniques, RightTab::Notes, RightTab::Lyrics] {
        s.vm.set_right_tab(tab);
        s = reopen(&f, s);
        assert_eq!(s.vm.right_tab(), tab);
    }
}

#[test]
fn a_kept_selection_the_arrange_no_longer_shows_leaves_the_openings_own() {
    for kept in [serde_json::json!("gone"), serde_json::json!(7)] {
        let owners = Arc::new(NoteOwnerStore::new(Arc::new(MemoryStorage::default())));
        let serde_json::Value::Object(doc) = serde_json::json!({ "selected": kept }) else {
            unreachable!()
        };
        owners.keep_view("p1", doc);
        let (_f, s) = Fixture::open(Setup {
            practice: with_backing(),
            note_owners: Some(owners),
            ..Setup::default()
        });
        assert_eq!(s.vm.selected_track_id(), Some("acc"), "{kept}");
    }
}

// A take kept selected that the practice still holds but the arrange no
// longer lists: another device made another interpretation active while
// the page was closed, and the take belongs to the one left. Selected, it
// would put a lane nothing shows under the inspector and the dock.
#[test]
fn a_kept_take_hidden_by_the_reopen_leaves_the_openings_own() {
    let mut p = with_backing();
    p.versions = vec![
        version("v1", "Interpretation 1"),
        version("v2", "Interpretation 2"),
    ];
    p.active_version_id = Some("v1".into());
    for t in &mut p.vocal_tracks {
        if t.id == "multi" {
            Arc::make_mut(t).version_id = Some("v1".into());
        }
    }
    let (f, mut s) = Fixture::open(Setup {
        practice: p,
        ..Setup::default()
    });
    s.act(|vm| vm.select_track("multi"));
    assert_eq!(s.vm.selected_track_id(), Some("multi"));
    s.vm.keep_view_state();
    drop(s);
    let mut stored = f.repo.stored();
    stored.active_version_id = Some("v2".into());
    f.repo.s().stored = Some(stored);
    let mut s = f.screen(Parts::default());
    s.settle();
    let practice = s.practice();
    let multi = practice.vocal_tracks.iter().find(|t| t.id == "multi");
    assert!(
        multi.is_some_and(|t| !practice.lists_take(t)),
        "held, not listed"
    );
    assert_eq!(s.vm.selected_track_id(), Some("acc"), "the opening's own");
}

#[test]
fn a_kept_view_is_held_to_the_practice_as_it_is_now() {
    use crate::ui::song_practice_detail::view_model::analysis_cache::AnalysisLane;
    use std::collections::BTreeSet;
    let owners = Arc::new(NoteOwnerStore::new(Arc::new(MemoryStorage::default())));
    let doc = serde_json::json!({
        "expanded": ["gone", "single", "single", 7],
        "lanes": {"single": ["pitch", "a lane from later", "notes"], "gone": ["pitch"]},
        "loop": {"on": true, "start": 500, "end": 99_999, "follows": false},
    });
    let serde_json::Value::Object(doc) = doc else {
        unreachable!()
    };
    owners.keep_view("p1", doc);
    let (_f, s) = Fixture::open(Setup {
        note_owners: Some(owners),
        ..Setup::default()
    });
    let a = s.vm.analysis();
    assert_eq!(a.fold_out().0, ["single"], "the deleted take left out");
    assert!(!a.fold_out().1.contains_key("gone"));
    assert_eq!(
        a.lanes_for("single"),
        BTreeSet::from([AnalysisLane::Pitch, AnalysisLane::Notes])
    );
    let (on, start, end, _) = s.vm.playback().loop_state();
    assert!(on);
    assert_eq!(start, 500);
    let content = s.practice().content_end_ms();
    assert_eq!(end, content, "held to the end of the audio");
    // Unreadable: the defaults.
    let owners = Arc::new(NoteOwnerStore::new(Arc::new(MemoryStorage::default())));
    let serde_json::Value::Object(junk) = serde_json::json!({"expanded": 3, "loop": "on"}) else {
        unreachable!()
    };
    owners.keep_view("p1", junk);
    let (_f, s) = Fixture::open(Setup {
        note_owners: Some(owners),
        ..Setup::default()
    });
    assert!(s.vm.analysis().fold_out().0.is_empty());
    assert!(!s.vm.playback().loop_state().0);
}

/// Clip b (0.5–3.5 s) over clip a (0–3 s), and every mark under b, as
/// another device left them.
fn b_over_a() -> AudioTrack {
    AudioTrack {
        clips: vec![
            clip("a", "/pool/a.wav", 0, 3000),
            clip("b", "/pool/b.wav", 500, 3000),
        ],
        notes: vec![note("a-note", 1000, None), note("b-note", 2000, None)],
        technique_markers: vec![marker("a-mark", 1500)],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 2", at())
    }
}

#[test]
fn a_kept_entry_that_cannot_be_read_or_no_longer_holds_goes_by_where_its_mark_lies() {
    let lane = b_over_a();
    let owners = Arc::new(NoteOwnerStore::new(Arc::new(MemoryStorage::default())));
    let doc = serde_json::json!({
        "notes": [
            {"track": "lane", "mark": "a-note", "clip": 7},
            {"track": "lane", "mark": "b-note", "clip": "gone"},
            "junk",
        ],
        "markers": [{"track": "lane", "mark": "a-mark", "clip": "a"}],
    });
    let serde_json::Value::Object(doc) = doc else {
        unreachable!()
    };
    owners.keep("p1", doc);
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lane])),
        note_owners: Some(owners),
        ..Setup::default()
    });
    s.act(|vm| vm.delete_clip("lane", "b"));
    s.settle();
    let stored = f.repo.stored();
    let lane = &stored.vocal_tracks[0];
    assert!(
        note_times(lane).is_empty(),
        "both notes lie on b: a-note's entry is unreadable, b-note's names no clip"
    );
    assert_eq!(marker_times(lane), [("a-mark", 1500)], "a's, as kept");
}

#[test]
fn with_no_document_kept_the_marks_go_by_where_they_lie() {
    let lane = b_over_a();
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lane])),
        ..Setup::default()
    });
    s.act(|vm| vm.delete_clip("lane", "b"));
    s.settle();
    let stored = f.repo.stored();
    assert!(note_times(&stored.vocal_tracks[0]).is_empty());
    assert!(marker_times(&stored.vocal_tracks[0]).is_empty());
}

#[test]
fn after_a_split_each_half_carries_its_own_notes() {
    // The first half's notes were the old clip's, whose id is gone; the
    // second half's are new marks on a new take.
    let mut single = take("single", "Take 1", "/pool/take1.wav");
    single.notes = vec![note("n1", 100, None), note("n2", 800, None)];
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![single])),
        ..Setup::default()
    });
    set_position(&mut s, 500);
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    let second = Arc::clone(&s.practice().vocal_tracks[1]);
    drag(&mut s, &second.id, &second.clips[0].id, 1000);
    let first_clip = s.track("single").clips[0].id.clone();
    drag(&mut s, "single", &first_clip, 200);
    let stored = f.repo.stored();
    assert_eq!(note_times(&stored.vocal_tracks[0]), [("n1", 300)]);
    let moved = &stored.vocal_tracks[1];
    assert_eq!(moved.notes.len(), 1);
    assert_eq!(moved.notes[0].position_ms, 1300, "rode the second half");
}

#[test]
fn a_moved_clip_takes_the_notes_and_markers_on_its_audio_with_it() {
    // The clip moved and its notes stayed where they were, off its audio.
    let lane = AudioTrack {
        clips: vec![
            clip("orig", "/pool/o.wav", 0, 3000),
            clip("punch", "/pool/p.wav", 1000, 1000),
        ],
        notes: vec![
            note("before", 500, None),
            // Under the punch-in: heard is the punch, so it rides it.
            note("on-punch", 1500, None),
            // Starts on the punch, ends on the original's audio after it:
            // decided by its start.
            note("from-punch", 1800, Some(2600)),
            note("after", 2500, None),
        ],
        technique_markers: vec![marker("m-punch", 1200), marker("m-orig", 2200)],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 1", at())
    };
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![lane])),
        ..Setup::default()
    });
    // The drag passes over "after" on its way and back: it stays put.
    s.vm.move_clip_start_live("lane", "punch", 2000);
    s.vm.move_clip_start_live("lane", "punch", 1300);
    let live = s.track("lane");
    let at_of = |id: &str| {
        live.notes
            .iter()
            .find(|n| n.id == id)
            .map(|n| n.position_ms)
    };
    assert_eq!(
        at_of("on-punch"),
        Some(1800),
        "the live drag shows it moving"
    );
    assert_eq!(at_of("after"), Some(2500));
    s.act(|vm| vm.commit_track_move());
    s.settle();
    let stored = f.repo.stored();
    let lane = stored
        .vocal_tracks
        .iter()
        .find(|t| t.id == "lane")
        .expect("the lane");
    let notes: Vec<(&str, i64, Option<i64>)> = lane
        .notes
        .iter()
        .map(|n| (n.id.as_str(), n.position_ms, n.end_ms))
        .collect();
    assert_eq!(
        notes,
        [
            ("before", 500, None),
            ("on-punch", 1800, None),
            ("from-punch", 2100, Some(2900)),
            ("after", 2500, None),
        ]
    );
    let markers: Vec<(&str, i64)> = lane
        .technique_markers
        .iter()
        .map(|m| (m.id.as_str(), m.position_ms))
        .collect();
    assert_eq!(markers, [("m-punch", 1500), ("m-orig", 2200)]);
    // The next drag starts from where this one left everything.
    s.vm.move_clip_start_live("lane", "punch", 1400);
    s.act(|vm| vm.commit_track_move());
    s.settle();
    assert_eq!(s.track("lane").notes[1].position_ms, 1900);
}

// --- Persist before delete -----------------------------------------------------------

#[test]
fn delete_clip_saves_first_and_deletes_the_clip_audio_only_after() {
    let (f, mut s) = Fixture::open(Setup::default());
    s.act(|vm| vm.delete_clip("multi", "clip-a"));
    s.settle();
    assert_eq!(f.events(), ["save", "delete:/pool/clipA.wav"]);
}

#[test]
fn delete_clip_on_a_failed_save_deletes_nothing_and_reverts() {
    let (f, mut s) = Fixture::open(Setup::default());
    f.repo.s().fail_saves = true;
    s.act(|vm| vm.delete_clip("multi", "clip-a"));
    s.settle();
    assert_eq!(f.events(), ["save-failed"]);
    assert_eq!(s.track("multi").clips.len(), 2, "reverted to the disk");
}

#[test]
fn delete_track_saves_first_and_deletes_every_clip_file_only_after() {
    let (f, mut s) = Fixture::open(Setup::default());
    s.act(|vm| vm.delete_track("multi"));
    s.settle();
    assert_eq!(
        f.events(),
        ["save", "delete:/pool/clipA.wav", "delete:/pool/clipB.wav"]
    );
}

#[test]
fn delete_track_on_a_failed_save_keeps_every_clip_file() {
    let (f, mut s) = Fixture::open(Setup::default());
    f.repo.s().fail_saves = true;
    s.act(|vm| vm.delete_track("multi"));
    s.settle();
    assert_eq!(f.events(), ["save-failed"]);
    assert!(s.vm.track_by_id("multi").is_some());
}

// The menu offered the split at a take's edge, and past it, and a toast then
// refused it ("The take spans only its highlighted region.").
#[test]
fn a_split_is_offered_just_where_it_is_done() {
    let (f, mut s) = Fixture::open(Setup::default());
    let single = s.vm.track_by_id("single").expect("the take");
    let end = single.end_ms();
    let edge = PlaybackController::MIN_LOOP_MS;
    let outside = [0, edge, end - edge, end, end + 1000];
    for (n, at) in outside.into_iter().enumerate() {
        set_position(&mut s, at.unsigned_abs());
        assert!(!s.vm.offers_split(&single), "at {at}");
        // Reached another way, or with the playhead moved under the menu,
        // it says what to do.
        s.act(|vm| vm.split_track_at_playhead("single"));
        s.settle();
        assert_eq!(s.toasts.len(), n + 1);
        assert_eq!(
            s.toasts[n],
            "Move the playhead inside the take, away from its ends, to split it."
        );
    }
    assert!(f.events().is_empty(), "nothing was cut");
    for at in [edge + 1, end - edge - 1] {
        set_position(&mut s, at.unsigned_abs());
        assert!(s.vm.offers_split(&single), "at {at}");
    }
    // An empty take has nothing to split.
    let empty = AudioTrack {
        clips: Vec::new(),
        ..(*single).clone()
    };
    assert!(!s.vm.offers_split(&empty));
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    assert_eq!(s.toasts.last().map(String::as_str), Some("Take split."));
}

// A take of several clips was refused, wherever the playhead stood.
#[test]
fn a_split_of_a_take_of_several_clips_is_offered_between_and_inside_them() {
    // Clips at 0-400 and 500-900.
    let (_f, mut s) = Fixture::open(Setup::default());
    let multi = s.vm.track_by_id("multi").expect("the take of two clips");
    let edge = PlaybackController::MIN_LOOP_MS;
    for (at, offered) in [
        (0, false), // nothing before it
        (edge, false),
        (edge + 1, true),
        (400 - edge, false), // too little left of the first clip
        (399, false),
        (400, true), // between the two
        (450, true),
        (500, true),
        (501, false),
        (500 + edge + 1, true),
        (900 - edge, false),
        (900, false), // nothing after it
        (2000, false),
    ] {
        set_position(&mut s, at.unsigned_abs());
        assert_eq!(s.vm.offers_split(&multi), offered, "at {at}");
    }
    s.act(|vm| vm.split_track_at_playhead("multi"));
    assert_eq!(
        s.toasts,
        [
            "Move the playhead between two clips of the take, or inside one of them, away from \
          its ends, to split it."
        ]
    );
}

/// Each clip's file, start and length.
fn placed(t: &AudioTrack) -> Vec<(&str, i64, i64)> {
    let clips = t.clips.iter();
    clips
        .map(|c| (c.audio_file_path.as_str(), c.start_ms, c.duration_ms))
        .collect()
}

#[test]
fn a_split_in_a_gap_cuts_no_audio_and_a_merge_undoes_it() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![AudioTrack {
            clips: vec![
                clip("c", "/pool/c.wav", 8000, 1000), // stacked below, though last
                clip("a", "/pool/a.wav", 0, 3000),
                clip("b", "/pool/b.wav", 4000, 3000),
            ],
            notes: vec![
                note("a-note", 1000, None),
                note("silence", 3200, Some(4500)),
                note("b-note", 5000, Some(5500)),
            ],
            technique_markers: vec![marker("a-mark", 1500), marker("b-mark", 4500)],
            ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 2", at())
        }])),
        ..Setup::default()
    });
    s.act(|vm| vm.select_clip("lane", "b"));
    set_position(&mut s, 3500);
    s.act(|vm| vm.split_track_at_playhead("lane"));
    s.settle();
    assert_eq!(f.events(), ["save"], "no file made, none deleted");
    assert_eq!(s.toasts, ["Take split."]);
    assert!(!s.vm.busy());
    let stored = f.repo.stored();
    let [first, second] = &stored.vocal_tracks[..] else {
        panic!("two takes");
    };
    assert_eq!(
        (first.id.as_str(), first.clips[0].id.as_str()),
        ("lane", "a")
    );
    assert_eq!(placed(first), [("/pool/a.wav", 0, 3000)]);
    assert_eq!(note_times(first), [("a-note", 1000), ("silence", 3200)]);
    assert_eq!(first.notes[1].end_ms, Some(3500), "clamped at the cut");
    assert_eq!(marker_times(first), [("a-mark", 1500)]);
    assert_eq!(second.display_name, "Take 2 (2)");
    assert_eq!(
        placed(second),
        [("/pool/c.wav", 8000, 1000), ("/pool/b.wav", 4000, 3000)],
        "stacked as they were"
    );
    assert_eq!(second.notes.len(), 1);
    assert_eq!(
        (second.notes[0].position_ms, second.notes[0].end_ms),
        (5000, Some(5500))
    );
    assert_eq!(second.technique_markers[0].position_ms, 4500);
    // The selected clip went to the new take, and is selected there.
    assert_eq!(s.vm.selected_track_id(), Some(second.id.as_str()));
    assert_eq!(s.vm.selected_clip_id(), Some(second.clips[1].id.as_str()));
    // Its note rides it there.
    let (take, clip) = (second.id.clone(), second.clips[1].id.clone());
    drag(&mut s, &take, &clip, 4100);
    assert_eq!(s.track(&take).notes[0].position_ms, 5100);
    drag(&mut s, &take, &clip, 4000);

    s.act(|vm| vm.merge_track_down("lane"));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks.len(), 1);
    let mut whole = placed(&stored.vocal_tracks[0]);
    whole.sort_by_key(|c| c.1);
    assert_eq!(
        whole,
        [
            ("/pool/a.wav", 0, 3000),
            ("/pool/b.wav", 4000, 3000),
            ("/pool/c.wav", 8000, 1000)
        ]
    );
    assert!(!f.events().iter().any(|e| e.starts_with("delete")));
}

/// A take sung over between 2 and 5 s, with a clip on either side: "a" from
/// 0 to 6 s below "punch".
fn punched_lane() -> AudioTrack {
    AudioTrack {
        clips: vec![
            clip("a", "/pool/a.wav", 1000, 5000),
            clip("early", "/pool/early.wav", 0, 900),
            clip("punch", "/pool/punch.wav", 2000, 3000),
            clip("late", "/pool/late.wav", 7000, 900),
        ],
        notes: vec![note("n1", 1500, None), note("n2", 4500, None)],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 2", at())
    }
}

#[test]
fn a_split_cuts_every_clip_under_the_playhead_and_a_merge_joins_them_again() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![punched_lane()])),
        ..Setup::default()
    });
    s.act(|vm| vm.select_clip("lane", "punch"));
    set_position(&mut s, 3000);
    s.act(|vm| vm.split_track_at_playhead("lane"));
    s.settle();
    assert_eq!(
        f.events(),
        ["save", "delete:/pool/a.wav", "delete:/pool/punch.wav"]
    );
    let stored = f.repo.stored();
    let (first, second) = (&stored.vocal_tracks[0], &stored.vocal_tracks[1]);
    let starts = |t: &AudioTrack| -> Vec<(String, i64)> {
        let clips = t.clips.iter();
        clips
            .map(|c| (c.audio_file_path.clone(), c.start_ms))
            .collect()
    };
    let at = |path: &str, ms: i64| (path.to_string(), ms);
    assert_eq!(
        starts(first),
        [
            at("/edit/first.wav", 1000),
            at("/pool/early.wav", 0),
            at("/edit/first1.wav", 2000)
        ]
    );
    assert_eq!(
        starts(second),
        [
            at("/edit/second.wav", 3000),
            at("/edit/second1.wav", 3000),
            at("/pool/late.wav", 7000)
        ]
    );
    assert_eq!(note_times(first), [("n1", 1500)]);
    assert_eq!(second.notes[0].position_ms, 4500);
    // The selected clip's first part.
    assert_eq!(s.vm.selected_track_id(), Some("lane"));
    assert_eq!(s.vm.selected_clip_id(), Some(first.clips[2].id.as_str()));

    // As long as they are cut (the fake analysis gives every file 1 s).
    let mut practice = (*s.practice()).clone();
    let resize = |t: &AudioTrack, lengths: &[i64]| {
        let clips = t.clips.iter().zip(lengths);
        AudioTrack {
            clips: clips
                .map(|(c, ms)| AudioClip {
                    duration_ms: *ms,
                    ..c.clone()
                })
                .collect(),
            ..t.clone()
        }
    };
    practice.vocal_tracks = vec![
        Arc::new(resize(first, &[2000, 900, 1000])),
        Arc::new(resize(second, &[3000, 2000, 900])),
    ];
    let (f, mut s) = Fixture::open(Setup {
        practice,
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("lane"));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks.len(), 1);
    assert_eq!(
        starts(&stored.vocal_tracks[0]),
        [
            at("/edit/merged.wav", 1000),
            at("/pool/early.wav", 0),
            at("/edit/merged1.wav", 2000),
            at("/pool/late.wav", 7000)
        ],
        "stacked as they were"
    );
    assert_eq!(
        f.events(),
        [
            "save",
            "delete:/edit/first.wav",
            "delete:/edit/second.wav",
            "delete:/edit/first1.wav",
            "delete:/edit/second1.wav"
        ]
    );
}

// "Add audio clip at playhead" leaves the playhead just where the new clip
// starts. Cut there, the clip below ended with no fade, a click, and lay in
// three pieces after a merge.
#[test]
fn a_split_where_a_clip_on_top_starts_or_ends_is_cut_clear_of_it() {
    let lane = || AudioTrack {
        clips: vec![
            clip("a", "/pool/a.wav", 0, 6000),
            clip("punch", "/pool/punch.wav", 1237, 1000),
        ],
        notes: vec![note("sung", 1233, None)],
        ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 2", at())
    };
    // (playhead, where it is cut, how many clips the first take has)
    for (playhead, cut, before) in [
        (1237, 1230, 1),
        (1236, 1230, 1),
        (2237, 2244, 2),
        (2240, 2244, 2),
        (1230, 1230, 1),
        (2244, 2244, 2),
    ] {
        let (f, mut s) = Fixture::open(Setup {
            practice: seed_practice(Some(vec![lane()])),
            ..Setup::default()
        });
        set_position(&mut s, playhead);
        s.act(|vm| vm.split_track_at_playhead("lane"));
        s.settle();
        assert_eq!(s.toasts, ["Take split."], "at {playhead}");
        let stored = f.repo.stored();
        let (first, second) = (&stored.vocal_tracks[0], &stored.vocal_tracks[1]);
        assert_eq!(first.clips.len(), before, "at {playhead}");
        assert_eq!(second.clips[0].start_ms, cut, "at {playhead}");
        // What lies on the timeline goes by the cut, too.
        let sung_first = usize::from(1233 < cut);
        assert_eq!(first.notes.len(), sung_first, "at {playhead}");
        assert_eq!(second.notes.len(), 1 - sung_first, "at {playhead}");
    }
}

// Near an end of a clip hidden under another, the split was refused, with
// the playhead well inside the only one heard there.
#[test]
fn a_clip_nobody_hears_does_not_stop_a_split_near_its_end() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![AudioTrack {
            clips: vec![
                clip("hidden", "/pool/hidden.wav", 1000, 1000),
                clip("sung", "/pool/sung.wav", 0, 6000),
            ],
            ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 2", at())
        }])),
        ..Setup::default()
    });
    let lane = s.vm.track_by_id("lane").expect("the take");
    for (at, offered) in [(1050, true), (1950, true), (100, false), (5900, false)] {
        set_position(&mut s, at);
        assert_eq!(s.vm.offers_split(&lane), offered, "at {at}");
    }
}

// Of a file at 44.1 kHz, a millisecond is 44 samples, which measure as none:
// a clip of no length, which the split would fail on.
#[test]
fn a_split_leaves_a_hidden_clip_no_half_too_short_to_measure() {
    // One ends every 10 ms, so that no cut is clear of them all.
    let hidden = |i: i64| {
        clip(
            &format!("h{i}"),
            &format!("/pool/h{i}.wav"),
            i,
            2960 + 9 * i,
        )
    };
    let mut clips: Vec<AudioClip> = (0..10).map(hidden).collect();
    clips.push(clip("sung", "/pool/sung.wav", 0, 6000));
    let ends: Vec<i64> = clips.iter().map(AudioClip::end_ms).collect();
    assert_eq!(ends[..3], [2960, 2970, 2980]);
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![AudioTrack {
            clips,
            ..AudioTrack::new("lane", AudioTrackKind::Vocal, "Take 2", at())
        }])),
        ..Setup::default()
    });
    set_position(&mut s, 2999);
    s.act(|vm| vm.split_track_at_playhead("lane"));
    s.settle();
    assert_eq!(s.toasts, ["Take split."]);
    let second = &f.repo.stored().vocal_tracks[1];
    assert_eq!(second.clips[0].start_ms, 2998);
}

// The halves of a clip cut 5 ms after another one's end: two of the first
// take's clips end within the 20 ms an earlier build can have stored one
// short, and only one starts there, so none was joined.
#[test]
fn the_halves_that_touch_are_joined_whatever_else_ends_near_them() {
    let take = |id: &str, name: &str, clips| AudioTrack {
        clips,
        ..AudioTrack::new(id, AudioTrackKind::Vocal, name, at())
    };
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![
            take(
                "top",
                "Take 1",
                vec![
                    clip("other", "/pool/other.wav", 0, 2000),
                    clip("a1", "/pool/a1.wav", 1000, 1005),
                ],
            ),
            take(
                "bottom",
                "Take 2",
                vec![clip("a2", "/pool/a2.wav", 2005, 3000)],
            ),
        ])),
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(paths(&stored), ["/pool/other.wav", "/edit/merged.wav"]);
    assert_eq!(stored.vocal_tracks[0].clips[1].start_ms, 1000);
}

#[test]
fn a_split_that_fails_halfway_leaves_no_file_and_the_take_whole() {
    let practice = seed_practice(Some(vec![punched_lane()]));
    let whole = practice.vocal_tracks.clone();
    let (f, mut s) = Fixture::open(Setup {
        practice,
        ..Setup::default()
    });
    *guard(&f.edits.fail_split_at) = Some(1);
    set_position(&mut s, 3000);
    s.act(|vm| vm.split_track_at_playhead("lane"));
    s.settle();
    assert_eq!(
        f.events(),
        ["delete:/edit/first.wav", "delete:/edit/second.wav"]
    );
    assert!(!s.vm.busy());
    assert_eq!(s.toasts.len(), 1);
    assert_eq!(placed(&s.practice().vocal_tracks[0]), placed(&whole[0]));

    // Nor does one whose save fails, and the selection is as it was.
    *guard(&f.edits.fail_split_at) = None;
    for (clip, at) in [("punch", 3000), ("late", 6500)] {
        s.act(|vm| vm.select_clip("lane", clip));
        f.repo.s().fail_saves = true;
        set_position(&mut s, at);
        s.act(|vm| vm.split_track_at_playhead("lane"));
        s.settle();
        f.repo.s().fail_saves = false;
        assert_eq!(s.practice().vocal_tracks.len(), 1);
        assert_eq!(placed(&s.practice().vocal_tracks[0]), placed(&whole[0]));
        assert_eq!(s.vm.selected_track_id(), Some("lane"), "{clip}");
        assert_eq!(s.vm.selected_clip_id(), Some(clip));
        assert!(!f.events().iter().any(|e| e.starts_with("delete:/pool")));
    }
}

#[test]
fn split_saves_first_then_deletes_only_the_original_file() {
    let (f, mut s) = Fixture::open(Setup::default());
    set_position(&mut s, 500);
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    assert_eq!(f.events(), ["save", "delete:/pool/take1.wav"]);
    assert_eq!(s.toasts, ["Take split."]);
}

#[test]
fn split_on_a_failed_save_keeps_the_original_and_cleans_up_the_halves() {
    let (f, mut s) = Fixture::open(Setup::default());
    set_position(&mut s, 500);
    f.repo.s().fail_saves = true;
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    assert_eq!(
        f.events(),
        [
            "save-failed",
            "delete:/edit/first.wav",
            "delete:/edit/second.wav"
        ]
    );
    assert_eq!(
        s.track("single").clips[0].audio_file_path,
        "/pool/take1.wav"
    );
}

#[test]
fn merge_saves_first_then_deletes_only_the_two_source_files() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(mergeable_takes())),
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    assert_eq!(
        f.events(),
        ["save", "delete:/pool/top.wav", "delete:/pool/bottom.wav"]
    );
    assert_eq!(s.toasts, ["Takes merged."]);
}

#[test]
fn a_selected_bottom_take_follows_its_audio_into_the_merged_lane() {
    // ... and back out of it when the save fails.
    for fail in [false, true] {
        let (f, mut s) = Fixture::open(Setup {
            practice: seed_practice(Some(mergeable_takes())),
            ..Setup::default()
        });
        let bottom_clip = s.practice().vocal_tracks[1].clips[0].id.clone();
        s.act(|vm| vm.select_clip("bottom", &bottom_clip));
        assert_eq!(s.vm.record_target_id().as_deref(), Some("bottom"));
        f.repo.s().fail_saves = fail;
        s.act(|vm| vm.merge_track_down("top"));
        s.settle();
        if fail {
            assert_eq!(s.vm.selected_track_id(), Some("bottom"));
            assert_eq!(s.vm.selected_clip_id(), Some(bottom_clip.as_str()));
        } else {
            assert_eq!(s.vm.selected_track_id(), Some("top"), "not the backing");
            let tracks = &s.practice().vocal_tracks;
            assert_eq!(tracks.len(), 1);
            assert_eq!(tracks[0].clips.len(), 1);
            let merged = tracks[0].clips[0].id.clone();
            assert_eq!(s.vm.selected_clip_id(), Some(merged.as_str()));
            assert_eq!(s.vm.record_target_id().as_deref(), Some("top"));
        }
        f.repo.s().fail_saves = false;
    }
}

#[test]
fn merge_on_a_failed_save_keeps_the_sources_and_cleans_up_the_output() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(mergeable_takes())),
        ..Setup::default()
    });
    f.repo.s().fail_saves = true;
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    assert_eq!(f.events(), ["save-failed", "delete:/edit/merged.wav"]);
    assert_eq!(s.practice().vocal_tracks.len(), 2);
}

#[test]
fn a_split_or_merge_whose_analysis_fails_deletes_the_new_files() {
    let (f, mut s) = Fixture::open(Setup {
        analyze: throwing_analyze(),
        ..Setup::default()
    });
    set_position(&mut s, 500);
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    assert_eq!(
        f.events(),
        ["delete:/edit/first.wav", "delete:/edit/second.wav"]
    );
    assert!(!s.vm.busy());
    assert_eq!(s.toasts, ["Something went wrong."]);

    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(mergeable_takes())),
        analyze: throwing_analyze(),
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    assert_eq!(f.events(), ["delete:/edit/merged.wav"]);
    assert!(!s.vm.busy());
}

#[test]
fn split_puts_the_surviving_half_in_a_new_clip_row_selection_following() {
    let (_f, mut s) = Fixture::open(Setup::default());
    let original = s.track("single").clips[0].id.clone();
    s.act(|vm| vm.select_clip("single", &original));
    set_position(&mut s, 500);
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    let first = s.track("single").clips[0].id.clone();
    assert_ne!(first, original, "a fresh clip id");
    assert_eq!(s.vm.selected_clip_id(), Some(first.as_str()));
}

#[test]
fn halves_an_earlier_build_measured_short_are_joined_with_their_notes_where_they_were() {
    // An earlier build stored a clip up to 10 ms short of its audio, so its
    // split's halves read as 4 ms apart here: still one take, cut in two.
    let dir = tempfile::tempdir().expect("a temp dir");
    let top_wav = dir.path().join("top.wav");
    let silence = vec![0.0f64; 59232]; // 1234 ms at 48 kHz
    std::fs::write(&top_wav, write_wav_mono(&silence, 48000)).expect("the top take");
    for (apart, clips) in [(1234, 1), (1235, 2)] {
        let mut takes = mergeable_takes();
        takes[0].clips[0].audio_file_path = top_wav.to_string_lossy().into_owned();
        takes[0].clips[0].duration_ms = 1230;
        takes[1].clips[0].start_ms = apart;
        takes[1].notes = vec![note("n", 1334, None)];
        let (_f, mut s) = Fixture::open(Setup {
            practice: seed_practice(Some(takes)),
            ..Setup::default()
        });
        s.act(|vm| vm.merge_track_down("top"));
        s.settle();
        let merged = &s.practice().vocal_tracks;
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].clips.len(), clips, "{apart}");
        assert_eq!(merged[0].notes.len(), 1);
        assert_eq!(merged[0].notes[0].position_ms, 1334, "{apart}");
    }
}

#[test]
fn a_merge_keeps_every_clip_and_mark_at_its_time() {
    // Two takes over the same backing, a phrase apart: their files were
    // joined end to end, so the second sounded after the first instead of
    // where it was sung, and the originals were given up.
    let mut top = take("top", "Top", "/pool/top.wav");
    top.notes = vec![note("t", 600, None)];
    let mut bottom = take("bottom", "Bottom", "/pool/bottom.wav");
    bottom.clips[0].start_ms = 5000;
    bottom.clips[0].waveform_peaks = vec![0.25, 0.5];
    bottom.notes = vec![note("b", 5200, Some(5900)), note("early", 300, None)];
    bottom.technique_markers = vec![marker("m", 5500)];
    let third = take("third", "Third", "/pool/third.wav");
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![top, bottom, third])),
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    assert_eq!(f.events(), ["save"], "no file made, none deleted");
    assert_eq!(s.toasts, ["Takes merged."]);
    assert!(!s.vm.busy());
    let stored = f.repo.stored();
    let ids: Vec<&str> = stored.vocal_tracks.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, ["top", "third"]);
    let merged = &stored.vocal_tracks[0];
    let placed: Vec<(&str, i64, i64)> = merged
        .clips
        .iter()
        .map(|c| (c.audio_file_path.as_str(), c.start_ms, c.duration_ms))
        .collect();
    assert_eq!(
        placed,
        [("/pool/top.wav", 0, 1000), ("/pool/bottom.wav", 5000, 1000)]
    );
    assert_eq!(merged.clips[1].waveform_peaks, [0.25, 0.5]);
    assert_ne!(merged.clips[1].id, "bottom-c0", "a row of its own");
    let notes: Vec<(&str, i64, Option<i64>)> = merged
        .notes
        .iter()
        .map(|n| (n.content.as_str(), n.position_ms, n.end_ms))
        .collect();
    assert_eq!(
        notes,
        [
            ("early", 300, None),
            ("t", 600, None),
            ("b", 5200, Some(5900))
        ]
    );
    assert_eq!(merged.technique_markers.len(), 1);
    assert_eq!(merged.technique_markers[0].position_ms, 5500);
    // And it plays both.
    let playing = guard(&f.engine.last_paths).clone();
    assert_eq!(
        playing,
        ["/pool/top.wav", "/pool/bottom.wav", "/pool/third.wav"]
    );
}

#[test]
fn takes_of_several_clips_merge_and_each_mark_stays_its_clips() {
    // The phrase sung again over the lower take (`punch`, over `orig`): its
    // notes and the original's stay apart in the merged lane.
    let bottom = AudioTrack {
        clips: vec![
            clip("orig", "/pool/o.wav", 2000, 3000),
            clip("punch", "/pool/p.wav", 3000, 1000),
        ],
        notes: vec![note("under", 3500, None), note("on-punch", 3700, None)],
        ..AudioTrack::new("bottom", AudioTrackKind::Vocal, "Take 2", at())
    };
    let top = AudioTrack {
        clips: vec![
            clip("a", "/pool/a.wav", 0, 900),
            clip("z", "/pool/z.wav", 6000, 900),
        ],
        ..AudioTrack::new("top", AudioTrackKind::Vocal, "Take 1", at())
    };
    let owners = Arc::new(NoteOwnerStore::new(Arc::new(MemoryStorage::default())));
    let kept = serde_json::json!({
        "notes": [{"track": "bottom", "mark": "under", "clip": "orig"}],
        "markers": [],
    });
    let serde_json::Value::Object(kept) = kept else {
        unreachable!()
    };
    owners.keep("p1", kept);
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![top, bottom])),
        note_owners: Some(owners),
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    let merged = s.track("top");
    let paths: Vec<&str> = merged
        .clips
        .iter()
        .map(|c| c.audio_file_path.as_str())
        .collect();
    assert_eq!(
        paths,
        ["/pool/a.wav", "/pool/z.wav", "/pool/o.wav", "/pool/p.wav"],
        "the phrase still over the take it was sung over"
    );
    let punch = merged.clips[3].id.clone();
    s.act(|vm| vm.delete_clip("top", &punch));
    s.settle();
    let stored = f.repo.stored();
    let left: Vec<&str> = stored.vocal_tracks[0]
        .notes
        .iter()
        .map(|n| n.content.as_str())
        .collect();
    assert_eq!(left, ["under"], "the original's note, not the phrase's");
}

#[test]
fn takes_that_overlap_are_not_merged_and_it_says_why() {
    // At once, or by a millisecond on either side.
    for start in [1000, 1999, 1] {
        let mut takes = mergeable_takes();
        takes[0].clips[0].start_ms = 1000;
        takes[1].clips[0].start_ms = start;
        let (f, mut s) = Fixture::open(Setup {
            practice: seed_practice(Some(takes)),
            ..Setup::default()
        });
        let before = f.repo.stored();
        s.act(|vm| vm.merge_track_down("top"));
        s.settle();
        assert_eq!(
            s.toasts,
            [
                "These takes overlap at 0:01, and a lane plays only one clip at a time. Move or \
                 delete a clip so that they no longer overlap, then merge them."
            ]
        );
        assert!(f.events().is_empty(), "nothing saved, nothing deleted");
        assert_eq!(s.practice().vocal_tracks, before.vocal_tracks);
        assert!(!s.vm.busy());
    }
}

#[test]
fn touching_takes_of_two_formats_stay_two_clips_not_re_encoded() {
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(mergeable_takes())),
        ..Setup::default()
    });
    *guard(&f.edits.formats_differ) = true;
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    assert_eq!(f.events(), ["save"]);
    assert_eq!(
        paths(&f.repo.stored()),
        ["/pool/top.wav", "/pool/bottom.wav"]
    );
    assert_eq!(s.practice().vocal_tracks.len(), 1);
}

#[test]
fn a_merge_whose_save_fails_leaves_both_takes_and_the_selection_as_they_were() {
    let mut takes = mergeable_takes();
    takes[1].clips[0].start_ms = 3000;
    takes[1].notes = vec![note("n", 3100, None)];
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(takes)),
        ..Setup::default()
    });
    s.act(|vm| vm.select_clip("bottom", "bottom-c0"));
    f.repo.s().fail_saves = true;
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    f.repo.s().fail_saves = false;
    assert_eq!(f.events(), ["save-failed"], "no file goes");
    assert_eq!(s.practice().vocal_tracks.len(), 2);
    assert_eq!(s.vm.selected_track_id(), Some("bottom"));
    assert_eq!(s.vm.selected_clip_id(), Some("bottom-c0"));
    // The note is found where it is again.
    s.call(|vm| vm.update_note_content("bottom", "n", "sharp here"));
    s.settle();
    assert_eq!(
        f.repo.stored().vocal_tracks[1].notes[0].content,
        "sharp here"
    );
}

#[test]
fn a_merge_asks_first_only_where_the_lower_takes_mix_would_go() {
    let open = |change: &dyn Fn(&mut AudioTrack)| {
        let mut takes = mergeable_takes();
        change(&mut takes[1]);
        let practice = SongPractice {
            fx_buses: vec![Arc::new(FxBus::new("verb", "Verb", TrackFx::flat()))],
            ..seed_practice(Some(takes))
        };
        Fixture::open(Setup {
            practice,
            ..Setup::default()
        })
        .1
    };
    let tuned = TrackFx {
        comp_on: true,
        ..TrackFx::flat()
    };
    // The same mix, however it is written: a flat chain is no chain, and an
    // output or a send to a bus that is gone is none.
    let same: [&dyn Fn(&mut AudioTrack); 4] = [
        &|_| {},
        &|t| t.fx = Some(TrackFx::flat()),
        &|t| t.bus_id = Some("gone".into()),
        &|t| t.sends = vec![TrackSend::new("gone", -3.0)],
    ];
    for change in same {
        assert_eq!(open(change).vm.merge_question("top"), None);
    }
    let differs: [&dyn Fn(&mut AudioTrack); 7] = [
        &|t| t.volume = 0.5,
        &|t| t.pan = -0.2,
        &|t| t.muted = true,
        &|t| t.soloed = true,
        &|t| t.fx = Some(tuned.clone()),
        &|t| t.bus_id = Some("verb".into()),
        &|t| t.sends = vec![TrackSend::new("verb", -3.0)],
    ];
    for change in differs {
        let question = open(change).vm.merge_question("top").expect("asked");
        assert_eq!(
            (question.bottom_name.as_str(), question.top_name.as_str()),
            ("Bottom", "Top")
        );
    }
    // Refused anyway, it is not asked.
    let s = open(&|t| {
        t.volume = 0.5;
        t.clips[0].start_ms = 500;
    });
    assert_eq!(s.vm.merge_question("top"), None);
}

#[test]
fn a_merge_asked_about_two_takes_does_not_take_a_third() {
    let mut takes = mergeable_takes();
    takes[1].volume = 0.5;
    let mut third = take("third", "Third", "/pool/third.wav");
    third.clips[0].start_ms = 4000;
    takes.push(third);
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(takes)),
        ..Setup::default()
    });
    let asked = s.vm.merge_question("top").expect("asked");
    s.act(|vm| vm.delete_track("bottom"));
    s.settle();
    s.act(|vm| vm.merge_asked(&asked));
    s.settle();
    assert_eq!(
        s.toasts,
        ["The takes have changed since. Nothing was merged."]
    );
    assert_eq!(f.repo.stored().vocal_tracks.len(), 2);
}

#[test]
fn merge_puts_the_merged_audio_in_a_new_clip_row_selection_following() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(mergeable_takes())),
        ..Setup::default()
    });
    let top_clip = s.track("top").clips[0].id.clone();
    s.act(|vm| vm.select_clip("top", &top_clip));
    s.act(|vm| vm.merge_track_down("top"));
    s.settle();
    let merged = s.track("top").clips[0].clone();
    assert_ne!(merged.id, top_clip);
    assert_eq!(merged.audio_file_path, "/edit/merged.wav");
    assert_eq!(s.vm.selected_clip_id(), Some(merged.id.as_str()));
}

#[test]
fn a_rename_and_a_note_landing_during_a_split_survive_it() {
    let gate = Gate::new();
    let (f, mut s) = Fixture::open(Setup {
        analyze: gated_analyze(&gate),
        ..Setup::default()
    });
    set_position(&mut s, 500);
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.act(|vm| vm.rename_track("single", "Renamed"));
    s.call(|vm| vm.add_note("single", 100, None, "mid-split"));
    s.pump_until(|_| f.repo.s().save_no >= 2);
    gate.open();
    s.settle();
    let first = s.track("single");
    assert_eq!(first.display_name, "Renamed");
    assert_eq!(first.notes.len(), 1);
    assert_eq!(first.notes[0].content, "mid-split");
}

#[test]
fn a_notes_text_saved_from_the_copy_its_editor_opened_with_keeps_the_clamp_a_split_gave_it() {
    let (_f, mut s) = Fixture::open(Setup::default());
    s.call(|vm| vm.add_note("single", 100, Some(900), "range"));
    s.settle();
    let opened = s.track("single").notes[0].clone(); // what the editor holds
    set_position(&mut s, 500);
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    let notes = s.track("single").notes.clone();
    assert_eq!(notes.len(), 1);
    let clamped = notes[0].clone();
    assert_ne!(clamped.end_ms, Some(900), "precondition: split clamped");

    s.call(|vm| vm.update_note_content("single", &opened.id, "edited"));
    s.settle();
    let notes = s.track("single").notes.clone();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].content, "edited");
    assert_eq!(notes[0].end_ms, clamped.end_ms);
    assert_eq!(notes[0].position_ms, clamped.position_ms);
}

#[test]
fn a_rename_and_a_note_landing_during_a_merge_survive_it() {
    let gate = Gate::new();
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(mergeable_takes())),
        analyze: gated_analyze(&gate),
        ..Setup::default()
    });
    s.act(|vm| vm.merge_track_down("top"));
    s.act(|vm| vm.rename_track("top", "Renamed"));
    s.call(|vm| vm.add_note("bottom", 1100, None, "on the bottom"));
    s.pump_until(|_| f.repo.s().save_no >= 2);
    gate.open();
    s.settle();
    let merged = s.track("top");
    assert_eq!(merged.display_name, "Renamed");
    assert_eq!(merged.notes.len(), 1);
    assert_eq!(merged.notes[0].content, "on the bottom");
    assert_eq!(merged.notes[0].position_ms, 1100, "at its time");
}

// --- Duplicates and imports on failed saves -----------------------------------------

#[test]
fn add_vocal_take_on_a_failed_save_deletes_the_imported_file() {
    let (f, mut s) = Fixture::open(Setup::default());
    f.repo.s().fail_saves = true;
    let call = s.call(|vm| vm.add_vocal_take("/src/a.wav"));
    s.await_reply(call);
    s.settle();
    assert_eq!(f.events(), ["save-failed", "delete:/import/0.wav"]);
}

#[test]
fn add_accompaniment_deletes_the_replaced_backing_only_after_the_save() {
    let mut p = seed_practice(None);
    p.accompaniment = Some(Arc::new(
        AudioTrack::new("acc", AudioTrackKind::Accompaniment, "Old", at()).with_audio(
            "/pool/old.wav",
            0,
            1000,
            Vec::new(),
        ),
    ));
    let (f, mut s) = Fixture::open(Setup {
        practice: p,
        ..Setup::default()
    });
    let call = s.call(|vm| vm.add_accompaniment("/src/new.wav"));
    s.await_reply(call);
    assert_eq!(f.events(), ["save", "delete:/pool/old.wav"]);

    f.clear_events();
    f.repo.s().fail_saves = true;
    let call = s.call(|vm| vm.add_accompaniment("/src/newer.wav"));
    s.await_reply(call);
    assert_eq!(f.events(), ["save-failed", "delete:/import/1.wav"]);
}

#[test]
fn duplicate_track_on_a_failed_save_deletes_the_copied_files() {
    let (f, mut s) = Fixture::open(Setup::default());
    f.repo.s().fail_saves = true;
    s.act(|vm| vm.duplicate_track("single"));
    s.settle();
    assert!(f.events().contains(&"delete:/edit/dup0.wav".to_string()));
    let ids: Vec<&str> = s
        .practice()
        .vocal_tracks
        .iter()
        .map(|t| t.id.as_str())
        .collect();
    assert_eq!(ids, ["single", "multi"]);
}

#[test]
fn duplicate_track_gives_the_copy_fresh_clip_note_and_marker_ids() {
    let mut single = take("single", "Take 1", "/pool/take1.wav");
    single.notes = vec![note("n1", 100, None)];
    single.technique_markers = vec![marker("m1", 200)];
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![single])),
        ..Setup::default()
    });
    s.act(|vm| vm.duplicate_track("single"));
    s.settle();
    assert_eq!(s.toasts, ["Take duplicated."]);
    let tracks = s.practice().vocal_tracks.clone();
    assert_eq!(tracks.len(), 2);
    let copy = &tracks[1];
    assert_eq!(copy.display_name, "Take 1 copy");
    assert_ne!(copy.clips[0].id, tracks[0].clips[0].id);
    assert_eq!(copy.clips[0].audio_file_path, "/edit/dup0.wav");
    assert_ne!(copy.notes[0].id, "n1");
    assert_ne!(copy.technique_markers[0].id, "m1");
}

// A bus's copy was selected and a take's was not: the gain set, or the note
// added, right after a duplicate went to the source.
#[test]
fn a_takes_copy_is_selected_unless_something_else_was_picked_meanwhile() {
    let (f, mut s) = Fixture::open(Setup::default());
    s.act(|vm| vm.select_clip("multi", "clip-b"));
    s.act(|vm| vm.duplicate_track("multi"));
    s.settle();
    let copy = s.practice().vocal_tracks.last().cloned().expect("the copy");
    assert_eq!(copy.display_name, "Take 2 copy");
    assert_eq!(s.vm.selected_track_id(), Some(copy.id.as_str()));
    assert_eq!(s.vm.selected_clip_id(), None);

    // A take picked while the files copied stays selected.
    let gate = Gate::new();
    *guard(&f.edits.duplicate_gate) = Some(Arc::clone(&gate));
    s.act(|vm| vm.duplicate_track("multi"));
    s.act(|vm| vm.select_track("single"));
    gate.open();
    s.settle();
    assert_eq!(s.practice().vocal_tracks.len(), 4);
    assert_eq!(s.vm.selected_track_id(), Some("single"));

    // One that is not saved takes nothing: the selection stays.
    s.act(|vm| vm.select_track("multi"));
    f.repo.s().fail_saves = true;
    s.act(|vm| vm.duplicate_track("multi"));
    s.settle();
    assert_eq!(s.practice().vocal_tracks.len(), 4);
    assert_eq!(s.vm.selected_track_id(), Some("multi"));
}

// Another interpretation shown while the files copied has no lane for the
// copy: selected there, it was a selection nothing on screen wore.
#[test]
fn a_copy_that_lands_in_another_interpretation_is_not_selected() {
    let mut practice = seed_practice(None);
    practice.versions = vec![version("v1", "First"), version("v2", "Second")];
    practice.active_version_id = Some("v1".into());
    for (i, t) in practice.vocal_tracks.iter_mut().enumerate() {
        Arc::make_mut(t).version_id = Some(if i == 0 { "v1" } else { "v2" }.into());
    }
    let (f, mut s) = Fixture::open(Setup {
        practice,
        ..Setup::default()
    });
    let gate = Gate::new();
    *guard(&f.edits.duplicate_gate) = Some(Arc::clone(&gate));
    s.act(|vm| vm.duplicate_track("single"));
    s.act(|vm| vm.versions_do(|v, h| v.set_active("v2", h)));
    // The switch is saved, the copy alone still to come: a save behind it
    // would mend the selection.
    s.pump_until(|s| s.in_flight == 1);
    gate.open();
    s.settle();
    let listed: Vec<String> = s
        .practice()
        .active_vocal_tracks()
        .iter()
        .map(|t| t.id.clone())
        .collect();
    assert_eq!(listed, ["multi"], "the second's");
    assert_eq!(s.practice().vocal_tracks.len(), 3, "and the copy");
    assert_eq!(s.vm.selected_track_id(), Some("multi"));
}

// Duplicated twice, a take gave two takes named "Take 1 copy": two headers
// and two mixer strips that could not be told apart. Its copies are
// numbered as a bus's are, and listed in the order they were made (each
// went right under the source, above the copies before it).
#[test]
fn a_take_duplicated_twice_numbers_its_second_copy() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![take("single", "Take 1", "/pool/take1.wav")])),
        ..Setup::default()
    });
    for _ in 0..3 {
        s.act(|vm| vm.duplicate_track("single"));
        s.settle();
    }
    let names: Vec<String> = s
        .practice()
        .vocal_tracks
        .iter()
        .map(|t| t.display_name.clone())
        .collect();
    assert_eq!(
        names,
        ["Take 1", "Take 1 copy", "Take 1 copy 2", "Take 1 copy 3"]
    );
}

// Each duplicated from the last one made, as a take worked on is, the third
// was "Take 1 copy copy copy".
#[test]
fn a_copy_of_a_copy_is_the_next_copy_and_goes_right_under_it() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![
            take("single", "Take 1", "/pool/take1.wav"),
            take("two", "Take 2", "/pool/take2.wav"),
        ])),
        ..Setup::default()
    });
    s.act(|vm| vm.duplicate_track("single"));
    s.settle();
    for _ in 0..2 {
        let last = s.vm.selected_track_id().expect("the copy").to_string();
        s.act(|vm| vm.duplicate_track(&last));
        s.settle();
    }
    assert_eq!(
        lane_names(&s),
        [
            "Take 1",
            "Take 1 copy",
            "Take 1 copy 2",
            "Take 1 copy 3",
            "Take 2"
        ]
    );
}

// Duplicated twice, Take 1 (sage) gave "Take 1 copy 2" in sage right under
// it, above "Take 1 copy": the next colour after the first copy's came
// round to the source's. The second copy goes after the first and wears
// neither its source's colour nor a neighbour's.
#[test]
fn a_second_copy_goes_after_the_first_and_wears_its_own_colour() {
    use vocara_model::models::audio_track::TAKE_COLORS;
    let [coral, ochre, sage, periwinkle, _] = TAKE_COLORS;
    let coloured = |t: AudioTrack, c: i64| AudioTrack {
        color_value: Some(c),
        ..t
    };
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![
            coloured(take("single", "Take 1", "/pool/take1.wav"), sage),
            coloured(take("two", "Take 2", "/pool/take2.wav"), coral),
        ])),
        ..Setup::default()
    });
    for _ in 0..2 {
        s.act(|vm| vm.duplicate_track("single"));
        s.settle();
    }
    let lanes: Vec<(String, Option<i64>)> = s
        .practice()
        .vocal_tracks
        .iter()
        .map(|t| (t.display_name.clone(), t.color_value))
        .collect();
    let lane = |name: &str, c: i64| (name.to_string(), Some(c));
    assert_eq!(
        lanes,
        [
            lane("Take 1", sage),
            lane("Take 1 copy", ochre),
            lane("Take 1 copy 2", periwinkle),
            lane("Take 2", coral),
        ]
    );
}

// A take whose interpretation is gone (deleted on another device) shows
// among the active interpretation's takes, but its name was not counted: a
// copy of "Take 1" beside such a "Take 1 copy" was "Take 1 copy" again.
#[test]
fn a_copy_is_numbered_past_every_take_shown_beside_it() {
    use vocara_model::models::take_version::TakeVersion;
    let mut own = take("single", "Take 1", "/pool/take1.wav");
    own.version_id = Some("v1".into());
    let mut orphan = take("orphan", "Take 1 copy", "/pool/orphan.wav");
    orphan.version_id = Some("gone".into());
    let mut p = seed_practice(Some(vec![own, orphan]));
    p.versions = vec![Arc::new(TakeVersion::new("v1", "Interpretation 1", at()))];
    p.active_version_id = Some("v1".into());
    let (_f, mut s) = Fixture::open(Setup {
        practice: p,
        ..Setup::default()
    });
    assert!(s
        .vm
        .track_by_id("orphan")
        .is_some_and(|t| s.practice().lists_take(&t)));
    s.act(|vm| vm.duplicate_track("single"));
    s.settle();
    let names: Vec<String> = s
        .practice()
        .vocal_tracks
        .iter()
        .map(|t| t.display_name.clone())
        .collect();
    assert_eq!(names, ["Take 1", "Take 1 copy", "Take 1 copy 2"]);
}

fn lane_names(s: &Screen) -> Vec<String> {
    s.practice()
        .vocal_tracks
        .iter()
        .map(|t| t.display_name.clone())
        .collect()
}

// A take the user named "Take 1 copy of the chorus" was taken for a copy of
// Take 1 (any "Take 1 copy …" was), so Take 1's copy went under it instead
// of right under Take 1.
#[test]
fn a_take_only_named_like_a_copy_is_not_one() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![
            take("single", "Take 1", "/pool/take1.wav"),
            take("chorus", "Take 1 copy of the chorus", "/pool/chorus.wav"),
            take("two", "Take 2", "/pool/take2.wav"),
        ])),
        ..Setup::default()
    });
    s.act(|vm| vm.duplicate_track("single"));
    s.settle();
    assert_eq!(
        lane_names(&s),
        [
            "Take 1",
            "Take 1 copy",
            "Take 1 copy of the chorus",
            "Take 2"
        ]
    );
}

/// A recorded take: one clip at 0 drawn with its own waveform, as a take's
/// analysis draws it.
fn recorded(id: &str, name: &str, path: &str, peaks: Vec<f64>) -> AudioTrack {
    AudioTrack::new(id, AudioTrackKind::Vocal, name, at()).with_audio(path, 0, 1000, peaks)
}

// Duplicated twice, then the first copy renamed "Harmony": the next copy
// (named "Take 1 copy" again, the name being free) stopped at "Harmony",
// above it and above "Take 1 copy 2", the newest copy over the older ones.
// "Harmony" still holds Take 1's audio, which tells it for a copy.
#[test]
fn a_copy_goes_after_the_older_copies_one_of_them_renamed() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![
            recorded("single", "Take 1", "/pool/take1.wav", vec![0.2, 0.7, 0.4]),
            recorded("two", "Take 2", "/pool/take2.wav", vec![0.5, 0.1, 0.3]),
        ])),
        ..Setup::default()
    });
    for _ in 0..2 {
        s.act(|vm| vm.duplicate_track("single"));
        s.settle();
    }
    let first = s.practice().vocal_tracks[1].id.clone();
    s.act(|vm| vm.rename_track(&first, "Harmony"));
    s.settle();
    s.act(|vm| vm.duplicate_track("single"));
    s.settle();
    assert_eq!(
        lane_names(&s),
        [
            "Take 1",
            "Harmony",
            "Take 1 copy 2",
            "Take 1 copy",
            "Take 2"
        ]
    );
}

// A copy dragged to the bottom (to compare with the last take) took the
// next copy of its source down there with it, several lanes from the take
// duplicated: the walk went to the last lane named as a copy wherever it
// was. A copy goes after the copies right under its source.
#[test]
fn a_copy_goes_right_under_its_source_when_an_older_copy_was_moved_away() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![
            recorded("t1", "Take 1", "/pool/take1.wav", vec![0.2, 0.7, 0.4]),
            recorded("t2", "Take 2", "/pool/take2.wav", vec![0.5, 0.1, 0.3]),
            recorded("t3", "Take 3", "/pool/take3.wav", vec![0.6, 0.6, 0.2]),
            recorded("t4", "Take 4", "/pool/take4.wav", vec![0.3, 0.8, 0.1]),
        ])),
        ..Setup::default()
    });
    s.act(|vm| vm.duplicate_track("t1"));
    s.settle();
    let copy = s.practice().vocal_tracks[1].id.clone();
    s.act(|vm| vm.move_vocal_track_to_lane_of(&copy, "t4"));
    s.settle();
    assert_eq!(
        lane_names(&s),
        ["Take 1", "Take 2", "Take 3", "Take 4", "Take 1 copy"]
    );
    s.act(|vm| vm.duplicate_track("t1"));
    s.settle();
    assert_eq!(
        lane_names(&s),
        [
            "Take 1",
            "Take 1 copy 2",
            "Take 2",
            "Take 3",
            "Take 4",
            "Take 1 copy"
        ]
    );
}

#[test]
fn a_duplicate_is_of_the_take_as_it_is_once_the_files_are_copied() {
    // Built from the snapshot taken before the copies, it missed a rename and
    // a clip drag made while they ran.
    let (f, mut s) = Fixture::open(Setup::default());
    let gate = Gate::new();
    *guard(&f.edits.duplicate_gate) = Some(Arc::clone(&gate));
    s.act(|vm| vm.duplicate_track("multi"));
    s.act(|vm| vm.rename_track("multi", "Verse"));
    s.vm.move_clip_start_live("multi", "clip-b", 700);
    s.act(|vm| vm.commit_track_move());
    // Dart awaited both saves before the copies ran.
    s.pump_until(|_| f.repo.s().save_no >= 2);
    gate.open();
    s.settle();
    let copy = s.practice().vocal_tracks.last().cloned().expect("the copy");
    assert_eq!(copy.display_name, "Verse copy");
    let starts: Vec<i64> = copy.clips.iter().map(|c| c.start_ms).collect();
    assert_eq!(starts, [0, 700]);
}

#[test]
fn duplicate_track_that_fails_part_way_discards_the_copies_that_landed() {
    let (f, mut s) = Fixture::open(Setup::default());
    *guard(&f.edits.fail_duplicate_at) = Some(1);
    s.act(|vm| vm.duplicate_track("multi"));
    s.settle();
    assert_eq!(f.events(), ["delete:/edit/dup0.wav"]);
    assert!(!s.vm.busy());
    assert_eq!(s.practice().vocal_tracks.len(), 2);
    assert_eq!(s.toasts, ["Something went wrong."]);
}

// --- The remote-applied reload -------------------------------------------------------

fn remote(id: &str) -> RemoteApplied {
    RemoteApplied {
        rows: Vec::new(),
        practice_ids: [id.to_string()].into_iter().collect(),
        technique_ids: Default::default(),
    }
}

#[test]
fn a_take_that_arrived_from_another_device_is_inside_the_timeline() {
    let (f, mut s) = Fixture::open(Setup::default());
    let mut stored = f.repo.stored();
    let mut far = take("far", "Far", "/pool/far.wav");
    far.clips[0].start_ms = 60_000;
    stored.vocal_tracks.push(Arc::new(far));
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert!(s.vm.track_by_id("far").is_some());
    assert!(s.practice().timeline_duration_ms >= 61_000);
}

#[test]
fn a_failed_save_keeps_the_timeline_over_every_lane() {
    // A failed save reverts to the stored aggregate, whose timeline need not
    // cover its takes (one recovered or synced past it): grown on load, it
    // shrank back on the revert and cut the take off at the right edge.
    let (f, mut s) = Fixture::open(Setup::default());
    let mut stored = f.repo.stored();
    let mut late = take("late", "Take 3 (recovered)", "/pool/late.wav");
    late.clips[0].start_ms = 60_000;
    late.clips[0].duration_ms = 5000;
    stored.timeline_duration_ms = 1500;
    stored.vocal_tracks.push(Arc::new(late));
    {
        let mut r = f.repo.s();
        r.stored = Some(stored);
        r.fail_saves = true;
    }
    s.act(|vm| vm.rename_track("single", "renamed"));
    s.settle();
    let p = s.practice();
    assert!(p.vocal_tracks.iter().any(|t| t.id == "late"));
    assert!(p.timeline_duration_ms >= p.content_end_ms());
}

#[test]
fn a_reload_for_another_practice_reads_nothing() {
    let (f, mut s) = Fixture::open(Setup::default());
    let loads = f.repo.s().loads;
    s.act(|vm| vm.on_remote_applied(&remote("other")));
    s.settle();
    assert_eq!(f.repo.s().loads, loads);
}

#[test]
fn a_live_fader_edit_made_while_the_reload_reads_survives_it() {
    let (f, mut s) = Fixture::open(Setup::default());
    let gate = Gate::new();
    f.repo.s().load_gate = Some(Arc::clone(&gate));
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.act(|vm| vm.mixer_do(|m, h| m.set_track_volume_live(h, "single", 0.25)));
    f.repo.s().load_gate = None;
    gate.open();
    s.settle();
    assert_eq!(s.track("single").volume, 0.25);
}

#[test]
fn a_fader_held_still_when_a_reload_arrives_keeps_its_value() {
    let (f, mut s) = Fixture::open(Setup::default());
    s.act(|vm| vm.mixer_do(|m, h| m.set_track_volume_live(h, "single", 0.4)));
    let loads = f.repo.s().loads;
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert_eq!(
        f.repo.s().loads,
        loads,
        "an unsaved change skips the reload"
    );
    assert_eq!(s.track("single").volume, 0.4);
}

#[test]
fn a_reload_after_a_failed_saves_revert_shows_the_store() {
    let (f, mut s) = Fixture::open(Setup::default());
    f.repo.s().fail_next_save = true;
    s.act(|vm| vm.rename_track("single", "Lost"));
    s.settle();
    assert_eq!(s.track("single").display_name, "Take 1");
    let mut stored = f.repo.stored();
    stored.title = "Retitled elsewhere".into();
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert_eq!(s.practice().title, "Retitled elsewhere");
}

#[test]
fn and_a_reload_after_the_release_shows_the_store() {
    let (f, mut s) = Fixture::open(Setup::default());
    s.act(|vm| vm.mixer_do(|m, h| m.set_track_volume_live(h, "single", 0.3)));
    s.act(|vm| vm.mixer_do(|m, _| m.commit_track_volume()));
    s.settle();
    let mut stored = f.repo.stored();
    stored.title = "Renamed elsewhere".into();
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert_eq!(s.practice().title, "Renamed elsewhere");
}

// --- Take numbering ------------------------------------------------------------------

#[test]
fn a_new_take_numbers_past_a_recovered_take() {
    let (_f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![
            take("t1", "Take 1", "/pool/1.wav"),
            take("t3", "Take 3 (recovered)", "/pool/3.wav"),
        ])),
        ..Setup::default()
    });
    s.act(|vm| vm.new_take());
    s.settle();
    let names: Vec<String> = s
        .practice()
        .vocal_tracks
        .iter()
        .map(|t| t.display_name.clone())
        .collect();
    assert_eq!(names.last().map(String::as_str), Some("Take 4"));
}

#[test]
fn every_new_take_is_given_the_colour_after_the_last_ones() {
    // Coloured by a hash of its id, a copy wore the colour of the take
    // right above it, one take in five; no take had a colour of its own.
    use vocara_model::models::audio_track::TAKE_COLORS;
    let [coral, ochre, sage, periwinkle, lilac] = TAKE_COLORS;
    let coloured = |t: AudioTrack, c: i64| AudioTrack {
        color_value: Some(c),
        ..t
    };
    let (f, mut s) = Fixture::open(Setup {
        practice: seed_practice(Some(vec![
            coloured(take("single", "Take 1", "/pool/take1.wav"), coral),
            coloured(take("two", "Take 2", "/pool/take2.wav"), ochre),
        ])),
        ..Setup::default()
    });
    let colour_of = |s: &Screen, name: &str| {
        s.practice()
            .vocal_tracks
            .iter()
            .find(|t| t.display_name == name)
            .and_then(|t| t.color_value)
    };
    s.act(|vm| vm.new_take());
    s.settle();
    assert_eq!(colour_of(&s, "Take 3"), Some(sage));
    s.act(|vm| vm.duplicate_track("single"));
    s.settle();
    assert_eq!(colour_of(&s, "Take 1 copy"), Some(periwinkle));
    let call = s.call(|vm| vm.add_vocal_take("/src/guide.wav"));
    s.await_reply(call);
    s.settle();
    assert_eq!(colour_of(&s, "guide"), Some(lilac));
    set_position(&mut s, 500);
    s.act(|vm| vm.split_track_at_playhead("single"));
    s.settle();
    // The next colour is coral, the first half's (the take split), under
    // which the second lands: passed over, as a copy passes over its
    // source's.
    assert_eq!(colour_of(&s, "Take 1 (2)"), Some(ochre));
    // The take split keeps its own.
    assert_eq!(colour_of(&s, "Take 1"), Some(coral));
    // Saved with it.
    let stored: Vec<Option<i64>> = f
        .repo
        .stored()
        .vocal_tracks
        .iter()
        .map(|t| t.color_value)
        .collect();
    assert_eq!(
        stored,
        [
            Some(coral),
            Some(ochre),
            Some(periwinkle),
            Some(ochre),
            Some(sage),
            Some(lilac)
        ]
    );
}

// --- Save serialization --------------------------------------------------------------

#[test]
fn two_rapid_ungated_saves_never_overlap() {
    let (f, mut s) = Fixture::open(Setup::default());
    s.act(|vm| vm.rename_track("single", "A"));
    s.act(|vm| vm.rename_track("single", "B"));
    s.settle();
    assert_eq!(f.repo.s().max_in_flight, 1);
    assert_eq!(f.repo.stored().vocal_tracks[0].display_name, "B");
}

#[test]
fn an_edit_made_while_a_save_is_failing_in_flight_survives() {
    // Edit A's save is in flight (its model already sent) when edit B
    // changes the live model and queues save B. Save A then fails; its
    // revert reloads the disk's model, and over B's model it would have
    // saved the PRE-EDIT state: edit B lost on disk with only A's failure
    // said. (When both edits land before the save sends its model, the
    // failed write held both, and the revert with its toast is the designed
    // failure: not what this pins.)
    let (f, mut s) = Fixture::open(Setup::default());
    let gate = Gate::new();
    {
        let mut r = f.repo.s();
        r.save_gate = Some(Arc::clone(&gate));
        r.fail_next_save = true;
    }
    s.act(|vm| vm.rename_track("single", "A")); // this save fails
                                                // Save A has sent its model and is inside the store's write: THEN edit B
                                                // arrives, the window the guard protects.
    s.pump_until(|_| f.repo.s().in_flight > 0);
    s.act(|vm| vm.rename_track("single", "B")); // queued behind, must survive
    f.repo.s().save_gate = None;
    gate.open();
    s.settle();

    assert_eq!(f.events(), ["save-failed", "save"]);
    let name = |p: &SongPractice| {
        p.vocal_tracks
            .iter()
            .find(|t| t.id == "single")
            .map(|t| t.display_name.clone())
    };
    assert_eq!(
        name(&f.repo.stored()).as_deref(),
        Some("B"),
        "edit B must reach the store despite edit A's failed save"
    );
    assert_eq!(
        name(s.practice()).as_deref(),
        Some("B"),
        "the screen must keep showing the surviving edit"
    );
    assert!(s
        .toasts
        .contains(&"Couldn\u{2019}t save your changes.".to_string()));
}

// --- A failed save that could not revert ---------------------------------------------
//
// With no store read to revert to, the failed change stays on screen, a
// remote reload holds off for it, and the next save writes it with its own.

fn display_name(p: &SongPractice, id: &str) -> String {
    p.vocal_tracks
        .iter()
        .find(|t| t.id == id)
        .map(|t| t.display_name.clone())
        .expect("the take")
}

#[test]
fn a_change_whose_save_could_not_revert_is_kept_through_a_reload_and_retried_by_the_next_save() {
    let (f, mut s) = Fixture::open(Setup::default());
    {
        let mut r = f.repo.s();
        r.fail_next_save = true;
        r.fail_next_load = true;
    }
    s.act(|vm| vm.rename_track("single", "kept"));
    s.settle();
    assert_eq!(
        display_name(s.practice(), "single"),
        "kept",
        "nothing to revert to"
    );
    let mut stored = f.repo.stored();
    stored.title = "Renamed elsewhere".into();
    f.repo.s().stored = Some(stored);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    assert_eq!(display_name(s.practice(), "single"), "kept");

    s.act(|vm| vm.rename_track("multi", "next"));
    s.settle();

    let stored = f.repo.stored();
    assert_eq!(display_name(&stored, "single"), "kept");
    assert_eq!(display_name(&stored, "multi"), "next");
}

#[test]
fn a_lyric_stamp_a_failed_save_could_not_revert_is_kept_for_the_next_tap() {
    // Replaced by a later reload, the failed stamp went without the sync
    // cursor moving back, and the next tap stamped the line after it.
    fn tap_at(s: &mut Screen, ms: u64) {
        set_position(s, ms);
        s.act(|vm| vm.stamp_next_lyric());
        s.settle();
    }
    let (f, mut s) = Fixture::open_in_song();
    let call = s.call(|vm| vm.set_lyrics_text("a\nb\nc\nd"));
    s.await_reply(call);
    tap_at(&mut s, 1000);
    {
        let mut r = f.repo.s();
        r.fail_at = vec![r.save_no + 1];
        r.fail_next_load = true;
    }
    tap_at(&mut s, 2000);
    s.act(|vm| vm.on_remote_applied(&remote("p1")));
    s.settle();
    tap_at(&mut s, 3000);
    let times: Vec<Option<i64>> = f.repo.stored().lyrics.iter().map(|l| l.time_ms).collect();
    assert_eq!(times, [Some(1000), Some(2000), Some(3000), None]);
}

#[test]
fn an_accompaniment_import_a_failed_save_could_not_revert_keeps_its_file() {
    // The import's rollback deleted the file the lane still on screen
    // played: the next save stored a lane whose audio was gone.
    let (f, mut s) = Fixture::open(Setup::default());
    {
        let mut r = f.repo.s();
        r.fail_next_save = true;
        r.fail_next_load = true;
    }
    let call = s.call(|vm| vm.add_accompaniment("/src/backing.wav"));
    s.await_reply(call);
    s.settle();
    let path = s
        .practice()
        .accompaniment
        .as_ref()
        .expect("kept on screen")
        .clips[0]
        .audio_file_path
        .clone();
    assert!(!f.events().contains(&format!("delete:{path}")));

    s.act(|vm| vm.rename_track("single", "next"));
    s.settle();

    assert_eq!(
        f.repo
            .stored()
            .accompaniment
            .as_ref()
            .expect("stored")
            .clips[0]
            .audio_file_path,
        path
    );
}

#[test]
fn while_an_import_a_revert_took_back_still_drops_its_file() {
    let (f, mut s) = Fixture::open(Setup::default());
    {
        let mut r = f.repo.s();
        r.fail_at = vec![r.save_no + 1];
    }
    let call = s.call(|vm| vm.add_accompaniment("/src/backing.wav"));
    s.await_reply(call);
    s.settle();
    assert!(s.practice().accompaniment.is_none());
    assert!(f.events().contains(&"delete:/import/0.wav".to_string()));
}
