//! Boot-time recovery of technique examples recorded in the app that no Save
//! took: one still being recorded, or stopped but not saved, when Vocara
//! quit, crashed or lost power.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vocara_model::models::technique::Technique;
use vocara_model::models::technique_media::TechniqueMediaKind;
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::dart_path;
use vocara_model::util::id::{minted_at_ms, new_id};
use vocara_services::local_storage_service::LocalStorageService;
use vocara_services::persistence::Persistence;
use vocara_services::set_aside::{self, Recorded, RECOVERED_DIR};
use vocara_services::technique_media_service::TechniqueMediaService;
use vocara_store::repositories::TechniqueRepository;

use crate::support::*;

/// The technique pages' media files over the library in [root].
fn media(root: &Path) -> TechniqueMediaService {
    TechniqueMediaService::new(Arc::new(LocalStorageService::with_root(root)))
}

fn create_technique(p: &Persistence, name: &str) -> Technique {
    let now = DateTime::now();
    p.tech_repo()
        .save_technique(&Technique::new(new_id(), name, now, now))
        .unwrap()
}

/// Leaves [bytes] where an example of [technique_id] records.
fn record_example(root: &Path, technique_id: &str, bytes: &[u8]) -> PathBuf {
    let path = PathBuf::from(media(root).new_recording_path(technique_id).unwrap());
    fs::write(&path, bytes).unwrap();
    path
}

fn recover(p: &Persistence) -> usize {
    p.recover_staged_recordings(&fake_analyze()).unwrap()
}

fn labels(p: &Persistence, id: &str) -> Vec<String> {
    let technique = p.tech_repo().get_technique(id).unwrap();
    technique.media.iter().map(|m| m.label.clone()).collect()
}

#[test]
fn an_example_no_save_took_comes_back_on_the_technique_it_was_made_for() {
    let m = Memory::new();
    let twang = create_technique(&m, "Twang");
    let belt = create_technique(&m, "Belt");
    // Killed while it recorded: samples past what the header covers.
    let whole = recorded(60_000);
    let cut_off = with_header_at(whole.clone(), 48_000);
    let recording = record_example(&m.root, &twang.id, &cut_off);
    let stopped = record_example(&m.root, &twang.id, &mono_wav(2400));

    assert_eq!(recover(&m), 2);

    assert_eq!(
        labels(&m, &twang.id),
        ["Recording 1 (recovered)", "Recording 2 (recovered)"]
    );
    assert!(labels(&m, &belt.id).is_empty());
    let after = m.tech_repo().get_technique(&twang.id).unwrap();
    assert_eq!(after.name, "Twang");
    for example in &after.media {
        assert_eq!(example.kind, TechniqueMediaKind::Audio);
        assert!(dart_path::is_within(
            &text(&m.root.join("assets")),
            &example.path
        ));
    }
    assert!(fs::read(&after.media[0].path).unwrap() == whole);
    assert!(!recording.exists());
    assert!(!stopped.exists());
}

#[test]
fn a_recovered_example_comes_back_once() {
    let m = Memory::new();
    let twang = create_technique(&m, "Twang");
    let bytes = mono_wav(4800);
    let staged = record_example(&m.root, &twang.id, &bytes);
    assert_eq!(recover(&m), 1);
    assert_eq!(recover(&m), 0);

    // Killed between the commit and the file's delete: it is still there.
    fs::write(&staged, &bytes).unwrap();
    assert_eq!(recover(&m), 0);
    assert_eq!(labels(&m, &twang.id), ["Recording 1 (recovered)"]);
}

#[test]
fn an_example_the_user_saved_then_removed_does_not_come_back() {
    // Its staging copy outlives the save, for the next boot's sweep.
    let m = Memory::new();
    let twang = create_technique(&m, "Twang");
    let staged = record_example(&m.root, &twang.id, &mono_wav(4800));
    let bytes = fs::read(&staged).unwrap();
    assert_eq!(recover(&m), 1);
    fs::write(&staged, &bytes).unwrap();
    let saved = m.tech_repo().get_technique(&twang.id).unwrap();
    m.tech_repo()
        .save_technique(&Technique {
            media: Vec::new(),
            ..saved
        })
        .unwrap();

    assert_eq!(recover(&m), 0);
    assert!(labels(&m, &twang.id).is_empty());

    // And one discarded unsaved has no file to come back from.
    let discarded = record_example(&m.root, &twang.id, &mono_wav(2400));
    media(&m.root).delete_media(&text(&discarded)).unwrap();
    assert_eq!(recover(&m), 0);
    assert!(labels(&m, &twang.id).is_empty());
}

#[test]
fn an_example_whose_staging_copy_lost_its_last_writes_to_a_power_cut_is_not_recovered_twice() {
    // The save pooled it whole; the staging copy, never flushed, came back
    // holding older, shorter bytes whose own hash matches nothing saved.
    let m = Memory::new();
    let twang = create_technique(&m, "Twang");
    let staged = record_example(&m.root, &twang.id, &mono_wav(4800));
    let mut example = twang.clone();
    example.media = vec![vocara_model::models::technique_media::TechniqueMedia {
        id: new_id(),
        path: text(&staged),
        kind: TechniqueMediaKind::Audio,
        label: "Recording 1".into(),
        added_at: DateTime::now(),
    }];
    m.tech_repo().save_technique(&example).unwrap();
    fs::write(&staged, mono_wav(2400)).unwrap();

    assert_eq!(recover(&m), 0);
    assert_eq!(labels(&m, &twang.id), ["Recording 1"]);
}

#[test]
fn an_import_no_save_took_is_not_adopted_as_a_recording() {
    // Its original is still the user's; a WAV of the recorder's own shape at
    // that.
    let m = Memory::new();
    let twang = create_technique(&m, "Twang");
    let source = m.root.join("theirs.wav");
    write(&source, &mono_wav(4800));
    let imported = media(&m.root)
        .import_media(&twang.id, &text(&source))
        .unwrap();

    assert_eq!(recover(&m), 0);
    assert!(labels(&m, &twang.id).is_empty());
    m.assets().sweep_staging(&HashSet::new(), &HashSet::new());
    assert!(!Path::new(&imported).exists());
}

#[test]
fn an_example_whose_recovery_failed_is_kept_for_the_next_boot() {
    let m = Memory::new();
    let twang = create_technique(&m, "Twang");
    let staged = record_example(&m.root, &twang.id, &mono_wav(4800));
    // No pool to import into: the save fails.
    let blocker = m.root.join("assets");
    fs::write(&blocker, "not a directory").unwrap();

    assert_eq!(recover(&m), 0);
    m.assets()
        .sweep_staging(&m.recovery_retry_paths(), &m.pooled_staging_paths());
    assert!(staged.exists());

    fs::remove_file(&blocker).unwrap();
    assert_eq!(recover(&m), 1);
    assert_eq!(labels(&m, &twang.id), ["Recording 1 (recovered)"]);
}

#[test]
fn an_example_whose_technique_is_gone_is_kept_and_told_of_until_the_user_has_heard() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let first = mono_wav(4800);
    let second = mono_wav(2400);
    let started = {
        let p = boot(root);
        let twang = create_technique(&p, "Twang");
        p.tech_repo().delete_technique(&twang.id).unwrap();
        let of_twang = record_example(root, &twang.id, &first);
        // Of a technique this library never held.
        record_example(root, &new_id(), &second);
        let id = dart_path::basename_without_extension(&text(&of_twang));
        minted_at_ms(&id).unwrap()
    };

    let p = boot(root);
    let mut kept = p.take_set_aside();
    // Both may have started in the same millisecond.
    kept.sort_by_key(|k| k.title.is_none());
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].title.as_deref(), Some("Twang"));
    assert_eq!(kept[0].recorded_at.millis_since_epoch(), started);
    assert_eq!(kept[1].title, None);
    for one in &kept {
        assert_eq!((one.made_as, one.homeless), (Recorded::Example, true));
    }
    for (one, bytes) in kept.iter().zip([&first, &second]) {
        assert_eq!(one.path.parent().unwrap(), root.join(RECOVERED_DIR));
        assert_eq!(&fs::read(&one.path).unwrap(), bytes);
    }
    let name = text(&kept[0].path);
    assert!(dart_path::basename(&name).starts_with("Twang - Recording 20"));
    assert!(p.take_set_aside().is_empty(), "once a run");
    drop(p);

    // The app went before the user heard of them: the next launch tells it.
    let p = boot(root);
    let mut again = p.take_set_aside();
    again.sort_by_key(|k| k.title.is_none());
    assert_eq!(again, kept);
    set_aside::acknowledge(&kept);
    drop(p);

    // Told: never again, and the files are still theirs.
    let p = boot(root);
    assert!(p.take_set_aside().is_empty());
    assert!(kept.iter().all(|k| k.path.is_file()));
}

#[test]
fn recordings_of_one_minute_and_name_are_kept_side_by_side() {
    let m = Memory::new();
    let twang = create_technique(&m, "A/B: twang");
    m.tech_repo().delete_technique(&twang.id).unwrap();
    // Both ids in one minute, whatever the clock says now.
    let minute = 1_766_570_400_000u128;
    let dir = media(&m.root).new_recording_path(&twang.id).unwrap();
    let dir = Path::new(&dir).parent().unwrap().to_path_buf();
    for (i, samples) in [2400, 4800].into_iter().enumerate() {
        let id = vocara_model::util::id::encode((minute + i as u128) << 80);
        fs::write(dir.join(format!("{id}.wav")), mono_wav(samples)).unwrap();
    }

    assert_eq!(recover(&m), 0);

    let mut kept: Vec<String> = fs::read_dir(m.root.join(RECOVERED_DIR))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    kept.sort();
    assert_eq!(kept.len(), 2, "{kept:?}");
    assert!(kept[0].starts_with("A-B- twang - Recording 2025-12-2"));
    assert!(kept[0].ends_with(" (2).wav"), "{kept:?}");
}
