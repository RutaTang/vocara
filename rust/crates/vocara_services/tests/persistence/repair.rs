//! Port of `client/test/repair_library_saves_test.dart`, and the
//! service-level assertion of `settings_screen_test.dart`'s Repair-library
//! flow (a clean store: nothing found, nothing swept). The rest of that
//! widget test — the confirm dialog, its copy, the report toast — is the
//! Settings screen's.

use std::fs;
use std::path::Path;
use std::sync::{mpsc, Arc};
use std::time::Duration;

use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::song_practice::SongPractice;
use vocara_model::models::technique::Technique;
use vocara_model::models::technique_media::{TechniqueMedia, TechniqueMediaKind};
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::new_id;
use vocara_services::persistence::{FilesIn, FilesOf, RepairReport};
use vocara_store::repositories::{SongPracticeRepository, TechniqueRepository};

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

/// A file of its own content for a track or an example.
fn audio(m: &Memory, n: usize) -> String {
    let file = m.root.join(format!("{n}.wav"));
    write(&file, &mono_wav(100 + n));
    text(&file)
}

fn track(m: &Memory, kind: AudioTrackKind, name: &str, n: usize) -> Arc<AudioTrack> {
    let track = AudioTrack::new(new_id(), kind, name, DateTime::now());
    Arc::new(track.with_audio(audio(m, n), 0, 100, Vec::new()))
}

/// A song with a backing track and a take, saved and read again.
fn song_of(m: &Memory, title: &str, n: usize) -> SongPractice {
    let song = m.song_repo().create_practice(title).unwrap();
    let song = SongPractice {
        accompaniment: Some(track(m, AudioTrackKind::Accompaniment, "Piano", n)),
        vocal_tracks: vec![track(m, AudioTrackKind::Vocal, "Take 1", n + 1)],
        ..song
    };
    m.song_repo().save_practice(&song).unwrap();
    reload(m, &song.id)
}

/// A technique with [examples], saved and read again.
fn technique_of(m: &Memory, name: &str, examples: &[(TechniqueMediaKind, usize)]) -> Technique {
    let now = DateTime::now();
    let example = |(kind, n): &(TechniqueMediaKind, usize)| TechniqueMedia {
        id: new_id(),
        path: audio(m, *n),
        kind: *kind,
        label: "Example".into(),
        added_at: DateTime::now(),
    };
    let technique = Technique {
        media: examples.iter().map(example).collect(),
        ..Technique::new(new_id(), name, now, now)
    };
    m.tech_repo().save_technique(&technique).unwrap();
    m.tech_repo().get_technique(&technique.id).unwrap()
}

fn file_of(track: &AudioTrack) -> &Path {
    Path::new(&track.primary_clip().unwrap().audio_file_path)
}

/// What is of [owner], for [`FilesOf`].
fn files_in(owner: &str, named: &[&str]) -> FilesIn {
    FilesIn {
        owner: owner.into(),
        named: named.iter().map(|what| what.to_string()).collect(),
    }
}

// It said "Everything looks consistent."
#[test]
fn what_in_use_has_no_audio_file_is_named_and_left_as_it_is() {
    let m = Memory::new();
    let song = song_of(&m, "Song", 0);
    let deleted = song_of(&m, "Deleted", 10);
    let video = TechniqueMediaKind::Video;
    let twang = technique_of(&m, "Twang", &[(TechniqueMediaKind::Audio, 20), (video, 21)]);
    let (backing, take) = (song.accompaniment.as_ref().unwrap(), &song.vocal_tracks[0]);
    // Of what is deleted, nobody misses it.
    fs::remove_file(file_of(&deleted.vocal_tracks[0])).unwrap();
    m.song_repo().delete_practice(&deleted.id).unwrap();
    assert_eq!(repair(&m).missing, FilesOf::default());

    fs::remove_file(file_of(take)).unwrap();
    let missing = repair(&m).missing;
    let expected = FilesOf {
        files: 1,
        of: vec![files_in(
            "\u{201c}Song\u{201d}",
            &["the take \u{201c}Take 1\u{201d}"],
        )],
        ..FilesOf::default()
    };
    assert_eq!(missing, expected);

    fs::remove_file(file_of(backing)).unwrap();
    for example in &twang.media {
        fs::remove_file(&example.path).unwrap();
    }
    let ops = "SELECT COUNT(*) FROM oplog";
    let before = count(&m, ops, &[]);
    let report = repair(&m);
    let expected = FilesOf {
        files: 4,
        of: vec![
            files_in(
                "\u{201c}Song\u{201d}",
                &[
                    "the backing track \u{201c}Piano\u{201d}",
                    "the take \u{201c}Take 1\u{201d}",
                ],
            ),
            files_in("the technique \u{201c}Twang\u{201d}", &["2 examples"]),
        ],
        video: true,
    };
    assert_eq!(report.missing, expected);
    // It is all it says, and it changed nothing.
    let nothing_else = RepairReport {
        missing: expected,
        ..RepairReport::default()
    };
    assert_eq!(report, nothing_else);
    assert_eq!(count(&m, ops, &[]), before);
    let now = reload(&m, &song.id);
    assert_eq!(now.vocal_tracks[0].clips.len(), 1);
    assert!(now.accompaniment.as_ref().unwrap().has_clip());
    let now = m.tech_repo().get_technique(&twang.id).unwrap();
    assert_eq!(now.media.len(), 2);
}

#[test]
fn every_missing_file_is_named_by_its_song() {
    let m = Memory::new();
    for n in 0..5 {
        let song = song_of(&m, &format!("Song {n}"), 10 * n);
        // The same file for two takes, as a duplicated one has.
        let mut copy = (*song.vocal_tracks[0]).clone();
        copy.id = new_id();
        copy.display_name = "Copy".into();
        copy.clips[0].id = new_id();
        let mut both = song.clone();
        both.vocal_tracks.push(Arc::new(copy));
        m.song_repo().save_practice(&both).unwrap();
        fs::remove_file(file_of(&song.vocal_tracks[0])).unwrap();
    }
    let missing = repair(&m).missing;
    assert_eq!(missing.files, 5);
    let mut songs: Vec<&str> = missing.of.iter().map(|of| of.owner.as_str()).collect();
    songs.sort_unstable();
    let expected: Vec<String> = (0..5)
        .map(|n| format!("\u{201c}Song {n}\u{201d}"))
        .collect();
    assert_eq!(songs, expected);
    for of in &missing.of {
        let takes = [
            "the take \u{201c}Take 1\u{201d}",
            "the take \u{201c}Copy\u{201d}",
        ];
        assert_eq!(of.named, takes);
    }
}

// "2 audio files look damaged" left the user to look for them.
#[test]
fn what_a_damaged_audio_file_is_of_is_named() {
    let m = Memory::new();
    let song = song_of(&m, "Song", 0);
    let backing = song.accompaniment.as_ref().unwrap();
    fs::write(file_of(backing), mono_wav(5)).unwrap();
    let report = repair(&m);
    let expected = FilesOf {
        files: 1,
        of: vec![files_in(
            "\u{201c}Song\u{201d}",
            &["the backing track \u{201c}Piano\u{201d}"],
        )],
        ..FilesOf::default()
    };
    assert_eq!((report.corrupt_pool_files, report.corrupt), (1, expected));
    assert_eq!(report.missing, FilesOf::default());
}

// It said "Not every audio file could be read" of all of them gone.
#[test]
fn the_folder_of_the_audio_files_missing_is_all_that_is_said_of_them() {
    let m = Memory::new();
    song_of(&m, "Song", 0);
    let assets = m.root.join("assets");
    fs::rename(&assets, m.root.join("elsewhere")).unwrap();
    let folder_missing = RepairReport {
        folder_missing: true,
        ..RepairReport::default()
    };
    assert_eq!(repair(&m), folder_missing);
    fs::rename(m.root.join("elsewhere"), &assets).unwrap();
    assert_eq!(repair(&m), RepairReport::default(), "put back, all is well");
}

/// [file] with the whole of its folder away, behind a link to a disk that isn't
/// there: nobody can tell whether the file is, root included.
#[cfg(unix)]
fn put_out_of_reach(file: &Path) {
    let folder = file.parent().unwrap();
    fs::remove_dir_all(folder).unwrap();
    std::os::unix::fs::symlink("/no-such-disk/vocara", folder).unwrap();
}

// It said that not every audio file could be read, and not which.
#[test]
#[cfg(unix)]
fn what_a_file_that_can_not_be_read_is_of_is_named() {
    use std::os::unix::fs::PermissionsExt;
    let m = Memory::new();
    let song = song_of(&m, "Song", 0);
    put_out_of_reach(file_of(&song.vocal_tracks[0]));
    let unreadable = FilesOf {
        files: 1,
        of: vec![files_in(
            "\u{201c}Song\u{201d}",
            &["the take \u{201c}Take 1\u{201d}"],
        )],
        ..FilesOf::default()
    };
    let expected = RepairReport {
        unreadable,
        ..RepairReport::default()
    };
    assert_eq!(repair(&m), expected);

    // Another, that nothing in use has, was not said to be left unchecked.
    let loose = m.root.join("assets/zz");
    fs::create_dir(&loose).unwrap();
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o000)).unwrap();
    // Root opens it all the same.
    let shut = fs::read_dir(&loose).is_err();
    let report = repair(&m);
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o755)).unwrap();
    let expected = RepairReport {
        unverified: shut,
        ..expected
    };
    assert_eq!(report, expected);
}

// The practice alone had it, and nothing was said.
#[test]
fn the_original_a_backing_was_extracted_from_is_named_once() {
    let m = Memory::new();
    let title = "\u{201c}Song\u{201d}";
    let original = track(&m, AudioTrackKind::Reference, "Hallelujah", 7);
    let song = song_of(&m, "Song", 0);
    let saved = |reference: Option<Arc<AudioTrack>>, source: Option<String>| {
        let song = SongPractice {
            reference,
            separation_source: source,
            ..reload(&m, &song.id)
        };
        m.song_repo().save_practice(&song).unwrap();
        reload(&m, &song.id)
    };
    let source = Some(text(file_of(&original)));
    let with_both = saved(Some(Arc::clone(&original)), source);
    let kept = with_both.separation_source.clone().expect("it is kept");
    assert_eq!(repair(&m), RepairReport::default());
    let bytes = fs::read(&kept).unwrap();
    fs::remove_file(&kept).unwrap();
    let missing = || repair(&m).missing.of;
    let hallelujah = "the original \u{201c}Hallelujah\u{201d}";
    assert_eq!(missing(), [files_in(title, &[hallelujah])]);

    // With no track of its own any more.
    fs::write(&kept, bytes).unwrap();
    let kept = saved(None, Some(kept)).separation_source.expect("kept");
    assert_eq!(repair(&m), RepairReport::default());
    fs::remove_file(&kept).unwrap();
    let extracted = "the original of the backing track";
    assert_eq!(missing(), [files_in(title, &[extracted])]);
    // With what else is gone of the song.
    fs::remove_file(file_of(&song.vocal_tracks[0])).unwrap();
    let take = "the take \u{201c}Take 1\u{201d}";
    assert_eq!(missing(), [files_in(title, &[take, extracted])]);
}
