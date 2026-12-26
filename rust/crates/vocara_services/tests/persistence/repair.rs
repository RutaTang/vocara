//! Port of `client/test/repair_library_saves_test.dart`, and the
//! service-level assertion of `settings_screen_test.dart`'s Repair-library
//! flow (a clean store: nothing found, nothing swept). The rest of that
//! widget test — the confirm dialog, its copy, the report toast — is the
//! Settings screen's.

use std::fs;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::song_practice::SongPractice;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::new_id;
use vocara_services::persistence::RepairReport;
use vocara_store::repositories::SongPracticeRepository;

use crate::support::*;

#[test]
fn a_save_made_while_repair_library_re_hashes_the_pool_does_not_wait_for_the_re_hash() {
    // The re-hash only reads, yet it ran inside the write gate's exclusive
    // side: every save — an edit, a technique, the save that arms REC — sat
    // behind a pass over the whole pool, minutes long for a large library.
    let m = Memory::new();
    let song = create_practice(&m);
    let src = m.root.join("take.wav");
    write(&src, &mono_wav(100));
    let take = AudioTrack::new(new_id(), AudioTrackKind::Vocal, "Take", DateTime::now());
    let take = take.with_audio(text(&src), 0, 100, Vec::new());
    let song = SongPractice {
        vocal_tracks: vec![Arc::new(take)],
        ..song
    };
    m.song_repo().save_practice(&song).unwrap();
    // A take in use, as a repair asks about a file that nothing uses, whose
    // pooled file is so long now (and nearly none of it on the disk) that no
    // machine hashes it before the save is through, however slow at that.
    let take = &reload(&m, &song.id).vocal_tracks[0];
    let pooled = take.primary_clip().unwrap().audio_file_path.clone();
    let pooled = fs::File::options().write(true).open(pooled).unwrap();
    pooled.set_len(1 << 40).unwrap();

    std::thread::scope(|scope| {
        let repairing = scope.spawn(|| repair(&m));
        // Past the integrity pass and the sweeps: the re-hash is under way.
        std::thread::sleep(Duration::from_millis(200));
        let (save, landed) = mpsc::channel();
        let songs = m.song_repo();
        scope.spawn(move || {
            let _ = save.send(songs.create_practice("Edited meanwhile"));
        });
        let saved = landed.recv_timeout(Duration::from_secs(20));
        let still_repairing = !repairing.is_finished();
        // Its end now: the re-hash is through at once.
        pooled.set_len(1).unwrap();
        let report = repairing.join().unwrap();

        assert!(still_repairing, "the re-hash was not under way");
        let saved = saved.expect("the save waited for the whole re-hash");
        assert!(saved.is_ok(), "{saved:?}");
        assert_eq!(report.corrupt_pool_files, 1, "the re-hash still reports");
    });
}

#[test]
fn repair_on_a_clean_store_finds_and_sweeps_nothing() {
    let m = Memory::new();
    let report = repair(&m);
    assert_eq!(report, RepairReport::default());
}
