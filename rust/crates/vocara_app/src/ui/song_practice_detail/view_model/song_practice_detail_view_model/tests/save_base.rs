//! The view model's cases of `song_practice_save_base_test.dart`, plus
//! `song_practice_dispose_save_test.dart` and
//! `song_practice_quit_save_test.dart`, end to end on the real store (an
//! in-memory database).
//!
//! The base a queued save merges against: when a second edit lands while a
//! save is in flight, the view model keeps its newer model rather than
//! adopting the re-read aggregate, and the queued save merges against what
//! the first one SENT — never the re-read's fresh base, which knows about
//! rows a concurrent writer added that the newer model has never seen.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use vocara_model::models::audio_track::{AudioTrack, AudioTrackKind};
use vocara_model::models::practice_note::PracticeNote;
use vocara_model::models::song_practice::SongPractice;
use vocara_model::util::id::new_id;
use vocara_store::db::{AppDatabase, AssetStore};
use vocara_store::repositories::SongPracticeRepositoryDrift;
use vocara_store::sync::hlc::HlcClock;
use vocara_store::sync::sync_writer::SyncWriter;

use super::*;

/// One test's library: the store, and a screen's collaborators over it.
pub(super) struct Library {
    _tmp: tempfile::TempDir,
    db: Arc<AppDatabase>,
    pub root: std::path::PathBuf,
    pub repo: Arc<SongPracticeRepositoryDrift>,
}

impl Library {
    pub(super) fn new() -> Library {
        let tmp = tempfile::tempdir().expect("a temp dir");
        let db = Arc::new(AppDatabase::open_in_memory().expect("a database"));
        let root = tmp.path().to_path_buf();
        let repo = Arc::new(Library::songs(&db, &root));
        Library {
            _tmp: tmp,
            db,
            root,
            repo,
        }
    }

    fn songs(db: &Arc<AppDatabase>, root: &std::path::Path) -> SongPracticeRepositoryDrift {
        let writer = Arc::new(SyncWriter::new(
            Arc::clone(db),
            Arc::new(HlcClock::new(format!("{:0<26}", "NODE"))),
        ));
        let assets = Arc::new(AssetStore::new(
            Arc::clone(db),
            root.to_path_buf(),
            Arc::clone(&writer),
        ));
        SongPracticeRepositoryDrift::new(Arc::clone(db), writer, assets)
    }

    /// Another repository over the same store whose next read can be made
    /// to fail (Dart's `_FlakyReread`): a save's re-read after its commit.
    fn flaky(&self) -> (Arc<SongPracticeRepositoryDrift>, Arc<AtomicBool>) {
        let repo = Arc::new(Library::songs(&self.db, &self.root));
        let fail = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&fail);
        repo.set_debug_load_hook(Some(Arc::new(move |_: &str| {
            if flag.swap(false, Ordering::SeqCst) {
                return Err(vocara_store::Error::State("re-read failed".into()));
            }
            Ok(())
        })));
        (repo, fail)
    }

    /// Has the store take no write from now on.
    pub(super) fn refuse_writes(&self) {
        let refused = self.db.execute_batch("PRAGMA query_only = ON");
        refused.expect("refused");
    }

    pub(super) fn load(&self, id: &str) -> Loaded<SongPractice> {
        self.repo.load_practice(id).expect("a practice")
    }

    /// A practice with one take carrying `notes`, persisted.
    fn seed(&self, notes: Vec<PracticeNote>) -> SongPractice {
        let created = self.repo.create_practice("Song").expect("created");
        let mut take = AudioTrack::new(new_id(), AudioTrackKind::Vocal, "Take 1", at());
        take.version_id = created.active_version_id.clone();
        take.notes = notes;
        self.repo
            .save_practice(&SongPractice {
                vocal_tracks: vec![Arc::new(take)],
                ..created.clone()
            })
            .expect("saved");
        self.load(&created.id).aggregate
    }

    /// Another writer (the sync applier, another editor) changes the take's
    /// notes while the screen holds the aggregate.
    fn concurrently(&self, id: &str, edit: impl Fn(&[PracticeNote]) -> Vec<PracticeNote>) {
        let other = self.load(id);
        let take = Arc::clone(&other.aggregate.vocal_tracks[0]);
        let next = SongPractice {
            vocal_tracks: vec![Arc::new(AudioTrack {
                notes: edit(&take.notes),
                ..(*take).clone()
            })],
            ..other.aggregate.clone()
        };
        self.repo
            .save_practice_with_base(&next, &other.base_hashes)
            .expect("another writer saved");
    }

    /// A practice with a take of `take_ms` under a backing of `backing_ms`,
    /// each over a file of its own, persisted.
    pub(super) fn seed_with_backing(&self, take_ms: i64, backing_ms: i64) -> SongPractice {
        self.seed_of_files(
            ("take", take_ms, Vec::new()),
            ("backing", backing_ms, Vec::new()),
        )
    }

    /// The same, of files that hold these words, as long and with the
    /// waveforms as given.
    pub(super) fn seed_of_files(
        &self,
        take: (&str, i64, Vec<f64>),
        backing: (&str, i64, Vec<f64>),
    ) -> SongPractice {
        let created = self.repo.create_practice("Song").expect("created");
        let dir = self.root.join("sources");
        std::fs::create_dir_all(&dir).expect("a source folder");
        let track = |kind, name, (holds, ms, peaks): (&str, i64, Vec<f64>)| {
            let path = dir.join(format!("{holds}.wav"));
            std::fs::write(&path, holds.as_bytes()).expect("a source file");
            let path = path.to_string_lossy().into_owned();
            AudioTrack::new(new_id(), kind, name, at()).with_audio(path, 0, ms, peaks)
        };
        let mut take = track(AudioTrackKind::Vocal, "Take 1", take);
        take.version_id = created.active_version_id.clone();
        let backing = track(AudioTrackKind::Accompaniment, "Backing", backing);
        self.repo
            .save_practice(&SongPractice {
                vocal_tracks: vec![Arc::new(take)],
                accompaniment: Some(Arc::new(backing)),
                ..created.clone()
            })
            .expect("saved");
        self.load(&created.id).aggregate
    }

    /// A practice with two interpretations: "Main" (active) with a take of
    /// `main_ms`, "Alt" with one of `alt_ms`, each over a file of its own,
    /// persisted. Returns it and Alt's id.
    pub(super) fn seed_two_interpretations(
        &self,
        main_ms: i64,
        alt_ms: i64,
    ) -> (SongPractice, String) {
        let created = self.repo.create_practice("Song").expect("created");
        let dir = self.root.join("sources");
        std::fs::create_dir_all(&dir).expect("a source folder");
        let alt = vocara_model::models::take_version::TakeVersion::new(new_id(), "Alt", at());
        let take =
            |name: &str, ms: i64, version: &str| {
                let path = dir.join(format!("{name}.wav"));
                std::fs::write(&path, name.as_bytes()).expect("a source file");
                let mut take = AudioTrack::new(new_id(), AudioTrackKind::Vocal, name, at())
                    .with_audio(path.to_string_lossy().into_owned(), 0, ms, Vec::new());
                take.version_id = Some(version.to_string());
                Arc::new(take)
            };
        let main = created.active_version_id.clone().expect("its first");
        let mut versions = created.versions.clone();
        versions.push(Arc::new(alt.clone()));
        self.repo
            .save_practice(&SongPractice {
                versions,
                vocal_tracks: vec![take("Main", main_ms, &main), take("Alt", alt_ms, &alt.id)],
                ..created.clone()
            })
            .expect("saved");
        (self.load(&created.id).aggregate, alt.id)
    }

    /// The practice's own row as stored: its HLC and its timeline.
    fn practice_row(&self, id: &str) -> (String, i64) {
        let row = self
            .db
            .find::<vocara_store::db::rows::PracticeRow>(id)
            .expect("read")
            .expect("the practice's row");
        (row.hlc_packed, row.timeline_duration_ms)
    }

    /// The length Home's card shows for practice `id`.
    fn home_length(&self, id: &str) -> i64 {
        self.repo
            .list_practice_previews()
            .expect("the previews")
            .into_iter()
            .find(|p| p.id == id)
            .expect("its preview")
            .length_ms
    }

    /// Another device's lyrics land behind the screen's back.
    fn lyrics_elsewhere(&self, id: &str, text: &str) {
        let other = self.load(id);
        let next = SongPractice {
            lyrics: vec![vocara_model::models::lyric_line::LyricLine::new(text, None)],
            ..other.aggregate.clone()
        };
        self.repo
            .save_practice_with_base(&next, &other.base_hashes)
            .expect("another writer saved");
    }

    /// Mutes the take behind the screen's back.
    fn mute_elsewhere(&self, id: &str) {
        let other = self.load(id);
        let take = Arc::clone(&other.aggregate.vocal_tracks[0]);
        let next = SongPractice {
            vocal_tracks: vec![Arc::new(AudioTrack {
                muted: true,
                ..(*take).clone()
            })],
            ..other.aggregate.clone()
        };
        self.repo
            .save_practice_with_base(&next, &other.base_hashes)
            .expect("another writer saved");
    }

    /// Another device's title lands behind the screen's back.
    fn title_elsewhere(&self, id: &str, title: &str) {
        let other = self.load(id);
        let next = SongPractice {
            title: title.into(),
            ..other.aggregate.clone()
        };
        self.repo
            .save_practice_with_base(&next, &other.base_hashes)
            .expect("another writer saved");
    }

    fn open(
        &self,
        id: &str,
        repo: Option<Arc<dyn SongPracticeRepository>>,
        finalizer: &Arc<RecordingFinalizer>,
    ) -> (Arc<FakeEngine>, Screen) {
        self.open_on(id, repo, finalizer, None)
    }

    /// [`Library::open`], keeping the arrange's view in `owners` (default:
    /// a store of the screen's own).
    fn open_on(
        &self,
        id: &str,
        repo: Option<Arc<dyn SongPracticeRepository>>,
        finalizer: &Arc<RecordingFinalizer>,
        owners: Option<&Arc<NoteOwnerStore>>,
    ) -> (Arc<FakeEngine>, Screen) {
        let engine = Arc::new(FakeEngine::default());
        let events = Arc::new(Mutex::new(Vec::new()));
        let deps = Deps {
            repository: repo
                .unwrap_or_else(|| Arc::clone(&self.repo) as Arc<dyn SongPracticeRepository>),
            technique_repository: Arc::new(FakeTechRepo::default()),
            audio_files: FakeFiles::new(events),
            spectrograms: Arc::new(NoSpectrograms),
            separation: Arc::new(FakeSourceSeparationService { available: false }),
            app_settings: settings(),
        };
        let options = Options {
            engine: Some(EngineHandle::Other(
                Arc::clone(&engine) as Arc<dyn PlaybackEngine>
            )),
            edits: Some(Arc::new(FakeEdits::default())),
            finalizer: Some(Arc::clone(finalizer)),
            probe_duration: Some(Arc::new(|_: &str| Ok(None))),
            analyze: Some(ok_analyze()),
            note_owners: owners.cloned(),
            ..Options::default()
        };
        let mut screen = Screen::open(deps, id, options);
        screen.settle();
        assert!(screen.vm.practice().is_some());
        (engine, screen)
    }
}

fn note(content: &str) -> PracticeNote {
    PracticeNote {
        id: new_id(),
        position_ms: 10,
        end_ms: None,
        content: content.into(),
        created_at: at(),
        updated_at: at(),
    }
}

/// Two quick local edits: the second lands while the first save is still in
/// flight, so the model moves on under it.
fn rename_twice(s: &mut Screen, take_id: &str) {
    s.act(|vm| vm.rename_track(take_id, "A"));
    s.act(|vm| vm.rename_track(take_id, "B"));
    s.settle();
}

fn finalizer() -> Arc<RecordingFinalizer> {
    Arc::new(RecordingFinalizer::for_testing())
}

#[test]
fn a_concurrent_insert_survives_the_queued_save() {
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, None, &f);
    let remote = note("from the other device");
    let remote_id = remote.id.clone();
    lib.concurrently(&p.id, |notes| {
        let mut n = notes.to_vec();
        n.push(remote.clone());
        n
    });
    rename_twice(&mut s, &p.vocal_tracks[0].id);
    let take = Arc::clone(&lib.load(&p.id).aggregate.vocal_tracks[0]);
    assert_eq!(take.display_name, "B");
    let ids: Vec<&str> = take.notes.iter().map(|n| n.id.as_str()).collect();
    assert_eq!(ids, [remote_id.as_str()]);
}

#[test]
fn a_concurrent_edit_survives_the_queued_save() {
    let lib = Library::new();
    let p = lib.seed(vec![note("as loaded")]);
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, None, &f);
    lib.concurrently(&p.id, |notes| {
        vec![PracticeNote {
            content: "edited elsewhere".into(),
            ..notes[0].clone()
        }]
    });
    rename_twice(&mut s, &p.vocal_tracks[0].id);
    let take = Arc::clone(&lib.load(&p.id).aggregate.vocal_tracks[0]);
    assert_eq!(take.display_name, "B");
    assert_eq!(take.notes[0].content, "edited elsewhere");
}

#[test]
fn a_concurrent_delete_stays_deleted_after_the_queued_save() {
    let lib = Library::new();
    let p = lib.seed(vec![note("to be deleted elsewhere")]);
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, None, &f);
    lib.concurrently(&p.id, |_| Vec::new());
    rename_twice(&mut s, &p.vocal_tracks[0].id);
    let take = Arc::clone(&lib.load(&p.id).aggregate.vocal_tracks[0]);
    assert_eq!(take.display_name, "B");
    assert!(take.notes.is_empty());
}

#[test]
fn a_lyrics_save_that_folded_in_a_concurrent_change_resyncs_the_engine() {
    // The lyrics path skips the engine resync so tap-to-time never glitches
    // playback, and remote reloads are skipped while a save is in flight —
    // so a concurrent change the lyrics save merged showed in the UI while
    // the engine kept playing the old mix.
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let f = finalizer();
    let (engine, mut s) = lib.open(&p.id, None, &f);
    let quiet = engine.syncs();
    let call = s.call(|vm| vm.set_lyrics_text("first line"));
    assert!(s.landed(call));
    s.settle();
    assert_eq!(engine.syncs(), quiet, "a plain lyric save stays quiet");
    lib.mute_elsewhere(&p.id);
    let call = s.call(|vm| vm.set_lyrics_text("second line"));
    assert!(s.landed(call));
    s.settle();
    assert!(s.practice().vocal_tracks[0].muted);
    assert!(engine.syncs() > quiet, "the mix must follow");
}

#[test]
fn a_routing_edit_syncs_the_engine_once_through_its_save() {
    // The save's tail resyncs the engine with what it saved; the mixer's
    // routing edits used to run a second, identical sync after it.
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let f = finalizer();
    let (engine, mut s) = lib.open(&p.id, None, &f);
    let take = p.vocal_tracks[0].id.clone();

    let before = engine.syncs();
    s.act(|vm| vm.mixer_do(|m, h| m.create_bus(h, "Verb")));
    s.settle();
    assert_eq!(engine.syncs() - before, 1);
    let bus = s.practice().fx_buses[0].id.clone();

    let before = engine.syncs();
    s.act(|vm| vm.mixer_do(|m, h| m.set_track_bus(h, &take, Some(&bus))));
    s.settle();
    assert_eq!(engine.syncs() - before, 1);
    assert_eq!(
        s.practice().vocal_tracks[0].bus_id.as_deref(),
        Some(bus.as_str())
    );

    // A send goes to another bus: the output's own bus hears the take
    // already, and a send there is refused.
    s.act(|vm| vm.mixer_do(|m, h| m.create_bus(h, "Room")));
    s.settle();
    let room = s.practice().fx_buses[1].id.clone();
    let before = engine.syncs();
    s.act(|vm| vm.mixer_do(|m, h| m.add_track_send(h, &take, &room)));
    s.settle();
    assert_eq!(engine.syncs() - before, 1);
    assert_eq!(s.practice().vocal_tracks[0].sends.len(), 1);

    let before = engine.syncs();
    s.act(|vm| vm.mixer_do(|m, h| m.delete_bus(h, &bus)));
    s.settle();
    assert_eq!(engine.syncs() - before, 1);
    assert_eq!(s.practice().fx_buses.len(), 1);
}

#[test]
fn a_save_whose_re_read_fails_says_nothing_failed() {
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let (flaky, fail) = lib.flaky();
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, Some(flaky), &f);
    fail.store(true, Ordering::SeqCst);
    s.act(|vm| vm.rename_track(&p.vocal_tracks[0].id, "renamed"));
    s.settle();
    assert!(s.toasts.is_empty());
    assert_eq!(s.practice().vocal_tracks[0].display_name, "renamed");
}

#[test]
fn and_then_shows_what_another_writer_stored_meanwhile() {
    // The stand-in holds only what was sent: a note another writer edited,
    // kept by the merge, stayed off screen as loaded, and the next local
    // edit of it rolled the other writer's change back.
    let lib = Library::new();
    let p = lib.seed(vec![note("as loaded")]);
    let (flaky, fail) = lib.flaky();
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, Some(flaky), &f);
    lib.concurrently(&p.id, |notes| {
        vec![PracticeNote {
            content: "edited elsewhere".into(),
            ..notes[0].clone()
        }]
    });
    fail.store(true, Ordering::SeqCst);
    s.act(|vm| vm.rename_track(&p.vocal_tracks[0].id, "renamed"));
    s.settle();
    let take = Arc::clone(&s.practice().vocal_tracks[0]);
    assert_eq!(take.display_name, "renamed");
    assert_eq!(take.notes[0].content, "edited elsewhere");
}

#[test]
fn after_a_lyrics_save_too_and_resyncs_the_mix_it_changed() {
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let (flaky, fail) = lib.flaky();
    let f = finalizer();
    let (engine, mut s) = lib.open(&p.id, Some(flaky), &f);
    lib.mute_elsewhere(&p.id);
    let syncs = engine.syncs();
    fail.store(true, Ordering::SeqCst);
    let call = s.call(|vm| vm.set_lyrics_text("first line"));
    assert!(s.landed(call));
    s.settle();
    assert!(s.practice().vocal_tracks[0].muted);
    assert!(engine.syncs() > syncs, "the mix must follow");
}

#[test]
fn but_never_over_an_edit_made_while_that_save_ran() {
    // The catch-up judged "moved on" after the save, against whatever was on
    // screen by then: an edit made during the save was read over with the
    // store, and its own queued save then wrote nothing and said it landed.
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let (flaky, fail) = lib.flaky();
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, Some(flaky), &f);
    fail.store(true, Ordering::SeqCst);
    rename_twice(&mut s, &p.vocal_tracks[0].id);
    assert_eq!(s.practice().vocal_tracks[0].display_name, "B");
    assert_eq!(lib.load(&p.id).aggregate.vocal_tracks[0].display_name, "B");
}

#[test]
fn nor_over_lyrics_saved_again_while_it_ran() {
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let (flaky, fail) = lib.flaky();
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, Some(flaky), &f);
    fail.store(true, Ordering::SeqCst);
    let first = s.call(|vm| vm.set_lyrics_text("one"));
    let second = s.call(|vm| vm.set_lyrics_text("two"));
    assert!(s.landed(first));
    assert!(s.landed(second));
    s.settle();
    let words = |p: &SongPractice| {
        p.lyrics
            .iter()
            .map(|l| l.text.clone())
            .collect::<Vec<_>>()
            .join("|")
    };
    assert_eq!(words(s.practice()), "two");
    assert_eq!(words(&lib.load(&p.id).aggregate), "two");
}

#[test]
fn and_a_plain_lyrics_stand_in_leaves_the_mix_alone() {
    // Resynced only when the store differs from what was sent: a lyric stamp
    // never glitches playback.
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let (flaky, fail) = lib.flaky();
    let f = finalizer();
    let (engine, mut s) = lib.open(&p.id, Some(flaky), &f);
    let syncs = engine.syncs();
    fail.store(true, Ordering::SeqCst);
    let call = s.call(|vm| vm.set_lyrics_text("first line"));
    assert!(s.landed(call));
    s.settle();
    assert_eq!(engine.syncs(), syncs);
}

// A 24 s backing deleted over a 16 s take fitted the timeline, and the save
// wrote the practice's whole row for it under a fresh HLC: on sync that row
// won over a lyric edit another device had made meanwhile, which was lost.
#[test]
fn a_delete_that_fits_the_timeline_writes_no_practice_row() {
    let lib = Library::new();
    let p = lib.seed_with_backing(16_000, 24_000);
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, None, &f);
    lib.lyrics_elsewhere(&p.id, "from the other device");
    let row = lib.practice_row(&p.id);
    let backing = p.accompaniment.as_ref().expect("a backing").id.clone();
    s.act(|vm| vm.delete_track(&backing));
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 16_000 + 2400, "fitted");
    let stored = lib.load(&p.id).aggregate;
    assert!(stored.accompaniment.is_none(), "the delete saved");
    assert_eq!(lib.practice_row(&p.id), row, "the practice's row untouched");
    assert_eq!(stored.lyrics[0].text, "from the other device");
}

// Home's card took the practice's length from its row, which a save writes
// only along with a change to the rest of the row: after the backing went the
// card kept its length, the take's waveform squeezed into the first part of
// the card. Then it took the timeline's, tail and all: a 24 s song read 0:27.
#[test]
fn homes_length_is_where_what_the_page_plays_ends() {
    let lib = Library::new();
    // What the page's time display reads, on the backing in use.
    let on_the_page = |s: &Screen| s.practice().played_end_ms(s.vm.mixer().play_reference());
    let home = |id: &str| {
        lib.repo
            .list_practice_previews()
            .expect("the previews")
            .into_iter()
            .find(|p| p.id == id)
            .expect("its preview")
            .length_ms
    };
    // New: its row's length never set.
    let p = lib.seed_with_backing(16_000, 24_000);
    assert_eq!(p.timeline_duration_ms, 0);
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, None, &f);
    assert_eq!(home(&p.id), 24_000);
    assert_eq!(home(&p.id), on_the_page(&s));
    let backing = p.accompaniment.as_ref().expect("a backing").id.clone();
    s.act(|vm| vm.delete_track(&backing));
    s.settle();
    assert_eq!(home(&p.id), 16_000, "as on the page");
    assert_eq!(home(&p.id), on_the_page(&s));
    drop(s);
    let (_e, s) = lib.open(&p.id, None, &f);
    assert_eq!(home(&p.id), on_the_page(&s), "and reopened");
    drop(s);
    // The Original alone: the page opens on it, and the card is as long.
    let mut held = lib.load(&p.id).aggregate;
    let path = lib.root.join("sources").join("original.wav");
    std::fs::write(&path, b"original").expect("a source file");
    let original = AudioTrack::new(new_id(), AudioTrackKind::Reference, "Original", at());
    held.reference = Some(Arc::new(original.with_audio(
        path.to_string_lossy(),
        0,
        30_000,
        Vec::new(),
    )));
    held.vocal_tracks.clear();
    lib.repo.save_practice(&held).expect("saved");
    let (_e, s) = lib.open(&p.id, None, &f);
    assert!(s.vm.mixer().play_reference());
    assert_eq!(home(&p.id), 30_000);
    assert_eq!(home(&p.id), on_the_page(&s), "the Original's");
}

// One damaged bit in a song's lyrics kept it from opening, its takes with
// it. It opens without them, and says so at one opening, not at each.
#[test]
fn a_song_whose_lyrics_cant_be_read_opens_without_them_and_says_so_once() {
    let lib = Library::new();
    let p = lib.seed_with_backing(16_000, 24_000);
    lib.lyrics_elsewhere(&p.id, "Breathe");
    let storage = Arc::new(MemoryStorage::default());
    let f = finalizer();
    // Each opening is of an app started anew.
    let open = || {
        let owners = Arc::new(NoteOwnerStore::new(storage.clone()));
        let (_e, s) = lib.open_on(&p.id, None, &f, Some(&owners));
        assert_eq!(s.practice().vocal_tracks.len(), 1);
        assert!(s.vm.load_error().is_none());
        (s, owners)
    };
    let stored = || {
        let row = lib.db.find::<vocara_store::db::rows::PracticeRow>(&p.id);
        row.unwrap().unwrap().lyrics_json.unwrap()
    };
    let damage = || {
        let damaged = stored().replace("\"text\":", "\"text\"2");
        lib.db
            .execute(
                "UPDATE practices SET lyrics_json = ? WHERE id = ?",
                [&damaged, &p.id],
            )
            .unwrap();
        assert_eq!(stored(), damaged);
        damaged
    };
    let quit = |s: Screen, owners: Arc<NoteOwnerStore>| {
        drop(s);
        owners.flush().unwrap();
    };
    let (s, owners) = open();
    assert!(s.toasts.is_empty(), "{:?}", s.toasts);
    quit(s, owners);

    let damaged = damage();
    let (mut s, owners) = open();
    assert_eq!(s.toasts, [LYRICS_UNREAD]);
    assert!(!s.vm.has_lyrics());
    s.act(|vm| vm.rename_practice("Another name"));
    s.settle();
    quit(s, owners);
    let (mut s, owners) = open();
    assert!(s.toasts.is_empty(), "said again: {:?}", s.toasts);
    assert_eq!(s.practice().title, "Another name");
    assert_eq!(stored(), damaged, "kept until there are others");

    s.call(|vm| vm.set_lyrics_text("Again"));
    s.settle();
    quit(s, owners);
    let (s, owners) = open();
    assert!(s.toasts.is_empty(), "{:?}", s.toasts);
    assert_eq!(s.vm.lyrics()[0].text, "Again");
    quit(s, owners);

    // Damaged again, it is a new thing to say.
    damage();
    let (s, _) = open();
    assert_eq!(s.toasts, [LYRICS_UNREAD]);
}

// Notes added at the timeline's very end got no tail: it grew only once
// what the practice held passed its end. They give the timeline one, and
// leave the song as long as it was: Home's card grew with them.
#[test]
fn notes_added_at_the_end_give_the_page_a_tail_and_deleted_take_it_back() {
    let lib = Library::new();
    let p = lib.seed_with_backing(16_000, 24_000);
    let owners = Arc::new(NoteOwnerStore::new(Arc::new(MemoryStorage::default())));
    let f = finalizer();
    let (_e, mut s) = lib.open_on(&p.id, None, &f, Some(&owners));
    assert_eq!(s.practice().timeline_duration_ms, 24_000 + 3600);
    let take = p.vocal_tracks[0].id.clone();
    s.call(|vm| vm.add_note(&take, 27_400, None, "near the end"));
    s.call(|vm| vm.add_note(&take, 27_600, None, "at the end"));
    s.settle();
    let page = s.practice().timeline_duration_ms;
    assert_eq!(page, 27_600 + 4140, "the tail past the last note");
    assert_eq!(lib.home_length(&p.id), 24_000, "the song's own");
    s.vm.keep_view_state();
    drop(s);
    let (_e, mut s) = lib.open_on(&p.id, None, &f, Some(&owners));
    assert_eq!(s.practice().timeline_duration_ms, page, "and reopened");
    // Deleted, the notes past the audio give their room back, as a clip's
    // delete does.
    let notes: Vec<String> = s.track(&take).notes.iter().map(|n| n.id.clone()).collect();
    for id in &notes {
        s.act(|vm| vm.delete_note(&take, id));
    }
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 24_000 + 3600, "fitted");
    assert_eq!(lib.home_length(&p.id), 24_000);
}

// Lyrics timed past the audio grew the page to 29.9 s; deleted, they left
// it there over nothing, and a reopen put the kept 29.9 s back. A delete past
// the audio fits it, as a clip's does. The song is no longer for such a line:
// one timed 1:30 over a 60 s song made its card read 1:43.
#[test]
fn lyrics_deleted_past_the_audio_fit_the_page_to_the_audio() {
    let lib = Library::new();
    let p = lib.seed_with_backing(16_000, 24_000);
    let owners = Arc::new(NoteOwnerStore::new(Arc::new(MemoryStorage::default())));
    let f = finalizer();
    let (_e, mut s) = lib.open_on(&p.id, None, &f, Some(&owners));
    let call = s.call(|vm| vm.import_lyrics("[00:02.00]first\n[00:26.00]past the audio"));
    assert!(s.landed(call));
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 26_000 + 3900, "grown");
    assert_eq!(lib.home_length(&p.id), 24_000, "the song's own");
    let call = s.call(|vm| vm.set_lyrics_text(""));
    assert!(s.landed(call));
    s.settle();
    assert!(lib.load(&p.id).aggregate.lyrics.is_empty(), "deleted");
    assert_eq!(s.practice().timeline_duration_ms, 24_000 + 3600, "fitted");
    assert_eq!(lib.home_length(&p.id), 24_000);
    s.vm.keep_view_state();
    drop(s);
    let (_e, s) = lib.open_on(&p.id, None, &f, Some(&owners));
    assert_eq!(s.practice().timeline_duration_ms, 24_000 + 3600, "reopened");
}

// Clearing the lyrics' times is a delete past the audio as well; tapping a
// line earlier is a move, and keeps the timeline (it would rescale the view
// under the playhead while the song plays).
#[test]
fn cleared_lyric_times_fit_the_timeline_but_a_line_tapped_earlier_keeps_it() {
    let lib = Library::new();
    let p = lib.seed_with_backing(16_000, 24_000);
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, None, &f);
    let call = s.call(|vm| vm.import_lyrics("[00:02.00]first\n[00:26.00]past the audio"));
    assert!(s.landed(call));
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 26_000 + 3900);
    s.at_ms(5000);
    s.act(|vm| vm.stamp_lyric_at(1));
    s.settle();
    assert_eq!(s.practice().lyrics[1].time_ms, Some(5000), "tapped");
    assert_eq!(s.practice().timeline_duration_ms, 26_000 + 3900, "kept");
    s.act(|vm| vm.clear_lyric_times());
    s.settle();
    assert_eq!(
        s.practice().timeline_duration_ms,
        26_000 + 3900,
        "nothing past"
    );
    let call = s.call(|vm| vm.import_lyrics("[00:02.00]first\n[00:26.00]past the audio"));
    assert!(s.landed(call));
    s.settle();
    s.act(|vm| vm.clear_lyric_times());
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 24_000 + 3600, "fitted");
}

// "Main" with a 0–20 s take and "Alt" with a 0–60 s one open on 1:09.
// Deleting "Alt" left the ruler at 1:09 over 20 s of audio, where a reopen
// gave 23 s: every other delete fitted the timeline to what was left, this
// one never did.
#[test]
fn deleting_an_interpretation_fits_the_page_to_what_is_left() {
    let lib = Library::new();
    let (p, alt) = lib.seed_two_interpretations(20_000, 60_000);
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, None, &f);
    assert_eq!(s.practice().timeline_duration_ms, 60_000 + 9000);
    // The song's length is that of the interpretation it opens on.
    assert_eq!(lib.home_length(&p.id), 20_000);
    let row = lib.practice_row(&p.id);
    s.act(|vm| vm.versions_do(|v, h| v.delete(&alt, h)));
    s.settle();
    let stored = lib.load(&p.id).aggregate;
    assert_eq!(stored.versions.len(), 1, "the delete saved");
    assert_eq!(stored.vocal_tracks.len(), 1);
    assert_eq!(s.practice().timeline_duration_ms, 20_000 + 3000, "fitted");
    assert_eq!(lib.home_length(&p.id), 20_000);
    // The fit alone writes nothing of the practice's own row, and leaves
    // the page as saved: another device's lyrics still show.
    assert_eq!(lib.practice_row(&p.id), row, "the practice's row untouched");
    lib.lyrics_elsewhere(&p.id, "from the other device");
    s.act(|vm| vm.on_remote_applied(&remote(&p.id)));
    s.settle();
    assert_eq!(lyric(s.practice()), Some("from the other device"), "shown");
    drop(s);
    let (_e, s) = lib.open(&p.id, None, &f);
    assert_eq!(s.practice().timeline_duration_ms, 20_000 + 3000, "reopened");
}

/// A practice with a 16 s take under a 24 s backing, opened, its take
/// dragged to 10 s (into the timeline's tail, which grows the timeline,
/// tail included), left and opened again: on what an opening lays the
/// practice out on, which the practice's row (written only along with a
/// change to the rest of it) lacks.
fn reopened_after_a_move(lib: &Library, f: &Arc<RecordingFinalizer>) -> (SongPractice, Screen) {
    let p = lib.seed_with_backing(16_000, 24_000);
    let owners = Arc::new(NoteOwnerStore::new(Arc::new(MemoryStorage::default())));
    let (_e, mut s) = lib.open_on(&p.id, None, f, Some(&owners));
    let take = Arc::clone(&p.vocal_tracks[0]);
    s.vm.move_clip_start_live(&take.id, &take.clips[0].id, 10_000);
    s.act(|vm| vm.commit_track_move());
    s.settle();
    assert_eq!(s.practice().timeline_duration_ms, 26_000 + 3900, "grown");
    s.vm.keep_view_state();
    drop(s);
    let (_e, s) = lib.open_on(&p.id, None, f, Some(&owners));
    assert_eq!(s.practice().timeline_duration_ms, 26_000 + 3900);
    assert_eq!(lib.home_length(&p.id), 26_000, "the moved take's end");
    assert_ne!(lib.practice_row(&p.id).1, 26_000 + 3900, "not the row's");
    (p, s)
}

pub(super) fn remote(id: &str) -> vocara_store::sync::sync_engine::RemoteApplied {
    vocara_store::sync::sync_engine::RemoteApplied {
        rows: Vec::new(),
        practice_ids: [id.to_string()].into_iter().collect(),
        technique_ids: Default::default(),
    }
}

/// `p`'s first lyric line.
fn lyric(p: &SongPractice) -> Option<&str> {
    p.lyrics.first().map(|l| l.text.as_str())
}

// The page changed nothing a save writes, but a timeline its row lacked (put
// back, as it then was, from the arrange's kept view) made it count as
// holding an unsaved change: another device's lyrics never showed, and the
// next rename here wrote the practice's whole row over them under a fresh
// HLC, which sync then spread to the other device.
#[test]
fn after_a_reopen_on_a_timeline_its_row_lacks_a_rename_keeps_another_devices_lyrics() {
    let lib = Library::new();
    let f = finalizer();
    let (p, mut s) = reopened_after_a_move(&lib, &f);
    lib.lyrics_elsewhere(&p.id, "from the other device");
    s.act(|vm| vm.on_remote_applied(&remote(&p.id)));
    s.settle();
    assert_eq!(lyric(s.practice()), Some("from the other device"), "shown");
    s.act(|vm| vm.rename_practice("Renamed here"));
    s.settle();
    let stored = lib.load(&p.id).aggregate;
    assert_eq!(stored.title, "Renamed here");
    assert_eq!(lyric(&stored), Some("from the other device"), "kept");
}

// The same for another device's title and a lyric edit here.
#[test]
fn after_a_reopen_on_a_timeline_its_row_lacks_a_lyric_edit_keeps_another_devices_title() {
    let lib = Library::new();
    let f = finalizer();
    let (p, mut s) = reopened_after_a_move(&lib, &f);
    lib.title_elsewhere(&p.id, "Renamed elsewhere");
    s.act(|vm| vm.on_remote_applied(&remote(&p.id)));
    s.settle();
    assert_eq!(s.practice().title, "Renamed elsewhere", "shown");
    let call = s.call(|vm| vm.set_lyrics_text("written here"));
    assert!(s.landed(call));
    s.settle();
    let stored = lib.load(&p.id).aggregate;
    assert_eq!(stored.lyrics[0].text, "written here");
    assert_eq!(stored.title, "Renamed elsewhere", "kept");
}

// --- song_practice_dispose_save_test.dart -------------------------------------------

/// The store, with a gate the next save parks on (Dart's `_Parking`), and
/// with what happens once the next load has read it.
pub(super) struct Parking {
    inner: Arc<SongPracticeRepositoryDrift>,
    gate: Mutex<Option<Arc<Gate>>>,
    parked: AtomicUsize,
    after_load: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

impl Parking {
    pub(super) fn over(lib: &Library) -> Parking {
        Parking {
            inner: Arc::clone(&lib.repo),
            gate: Mutex::new(None),
            parked: AtomicUsize::new(0),
            after_load: Mutex::new(None),
        }
    }

    pub(super) fn after_load(self, act: impl FnOnce() + Send + 'static) -> Parking {
        *guard(&self.after_load) = Some(Box::new(act));
        self
    }
}

impl SongPracticeRepository for Parking {
    fn list_practices(&self) -> vocara_store::Result<Vec<SongPractice>> {
        self.inner.list_practices()
    }

    fn list_practice_summaries(&self) -> vocara_store::Result<Vec<PracticeSummary>> {
        self.inner.list_practice_summaries()
    }

    fn get_practice(&self, id: &str) -> vocara_store::Result<SongPractice> {
        self.inner.get_practice(id)
    }

    fn load_practice(&self, id: &str) -> vocara_store::Result<Loaded<SongPractice>> {
        let loaded = self.inner.load_practice(id);
        if let Some(act) = guard(&self.after_load).take() {
            act();
        }
        loaded
    }

    fn any_audio_here(&self, asset_ids: &[String]) -> vocara_store::Result<bool> {
        self.inner.any_audio_here(asset_ids)
    }

    fn perhaps_altered(&self, paths: &[String]) -> vocara_store::Result<Vec<String>> {
        self.inner.perhaps_altered(paths)
    }

    fn is_altered(&self, path: &str) -> vocara_store::Result<bool> {
        self.inner.is_altered(path)
    }

    fn create_practice(&self, title: &str) -> vocara_store::Result<SongPractice> {
        self.inner.create_practice(title)
    }

    fn save_practice(&self, practice: &SongPractice) -> vocara_store::Result<SongPractice> {
        self.inner.save_practice(practice)
    }

    fn save_practice_with_base(
        &self,
        practice: &SongPractice,
        base_hashes: &IndexMap<String, String>,
    ) -> vocara_store::Result<Loaded<SongPractice>> {
        let gate = guard(&self.gate).take();
        if let Some(gate) = gate {
            self.parked.fetch_add(1, Ordering::SeqCst);
            gate.wait();
        }
        self.inner.save_practice_with_base(practice, base_hashes)
    }

    fn delete_practice(&self, id: &str) -> vocara_store::Result<()> {
        self.inner.delete_practice(id)
    }
}

fn mute_then_unmute_during_one_save(leave: bool) {
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let take = p.vocal_tracks[0].id.clone();
    let parking = Arc::new(Parking::over(&lib));
    let f = finalizer();
    let (_e, mut s) = lib.open(
        &p.id,
        Some(Arc::clone(&parking) as Arc<dyn SongPracticeRepository>),
        &f,
    );
    let release = Gate::new();
    *guard(&parking.gate) = Some(Arc::clone(&release));
    s.act(|vm| vm.mixer_do(|m, h| m.toggle_mute(h, &take))); // save A sends muted
    s.pump_until(|_| parking.parked.load(Ordering::SeqCst) == 1);
    s.act(|vm| vm.mixer_do(|m, h| m.toggle_mute(h, &take))); // queued, model unmuted
    assert!(!s.practice().vocal_tracks[0].muted);
    if leave {
        s.vm.dispose(); // Back: the screen goes while A is in flight
    }
    release.open();
    s.settle();
    f.settled(&p.id);
    // The user's last word was "unmuted".
    assert!(!lib.load(&p.id).aggregate.vocal_tracks[0].muted);
}

#[test]
fn mute_then_unmute_during_one_save_staying() {
    mute_then_unmute_during_one_save(false);
}

#[test]
fn mute_then_unmute_during_one_save_leaving() {
    mute_then_unmute_during_one_save(true);
}

// --- kept_subtree_*_test.dart (the view model's half) ------------------------------

// The kept lanes and channel strips compare their lane by identity: a save's
// re-read is all-new objects, and taking it in as such rebuilt and repainted
// every lane though one fader had moved. What the re-read reproduces keeps
// the object it was sent as.
#[test]
fn a_saves_re_read_keeps_the_objects_it_reproduces() {
    let lib = Library::new();
    let p = lib.seed(vec![note("kept")]);
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, None, &f);
    let lane = Arc::clone(&s.practice().vocal_tracks[0]);
    let call = s.call(|vm| vm.set_lyrics_text("a line"));
    assert!(s.landed(call));
    s.settle();
    assert!(
        Arc::ptr_eq(&lane, &s.practice().vocal_tracks[0]),
        "the untouched lane is the object it was"
    );
    s.act(|vm| vm.rename_track(&lane.id, "Renamed"));
    s.settle();
    assert!(!Arc::ptr_eq(&lane, &s.practice().vocal_tracks[0]));
    assert_eq!(s.practice().vocal_tracks[0].display_name, "Renamed");
}

// --- song_practice_quit_save_test.dart ----------------------------------------------

#[test]
fn a_quit_during_a_queued_practice_save_waits_for_it_to_land() {
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let take = p.vocal_tracks[0].id.clone();
    let parking = Arc::new(Parking::over(&lib));
    let f = finalizer();
    let (_e, mut s) = lib.open(
        &p.id,
        Some(Arc::clone(&parking) as Arc<dyn SongPracticeRepository>),
        &f,
    );
    assert!(!f.has_active(), "nothing in flight yet");
    let release = Gate::new();
    *guard(&parking.gate) = Some(Arc::clone(&release));
    s.act(|vm| vm.rename_track(&take, "Keeper"));
    assert!(f.has_active(), "held from the edit on");

    let quit_done = Arc::new(AtomicBool::new(false));
    let quit = {
        let f = Arc::clone(&f);
        let done = Arc::clone(&quit_done);
        thread::spawn(move || {
            f.finalize_all();
            done.store(true, Ordering::SeqCst);
        })
    };
    thread::sleep(Duration::from_millis(20));
    assert!(
        !quit_done.load(Ordering::SeqCst),
        "the quit waits for the airborne save"
    );
    release.open();
    s.settle();
    quit.join().expect("the quit ends");
    assert_eq!(
        lib.repo.get_practice(&p.id).expect("stored").vocal_tracks[0].display_name,
        "Keeper"
    );
    assert!(!f.has_active());
}

// The lyrics editor's draft outlives the editor widget (a tab switch
// disposes it), but it is the user's to apply: neither another edit's save
// nor a quit may write it, and closing the editor drops it.
#[test]
fn an_unsaved_lyrics_draft_is_never_saved_behind_the_user() {
    let lib = Library::new();
    let p = lib.seed(Vec::new());
    let take = p.vocal_tracks[0].id.clone();
    let f = finalizer();
    let (_e, mut s) = lib.open(&p.id, None, &f);
    s.vm.set_lyrics_mode(LyricsMode::Edit);
    s.vm.set_lyrics_draft(Some("never saved".into()));
    s.act(|vm| vm.rename_track(&take, "Keeper"));
    s.settle();
    f.finalize_all();
    let stored = lib.repo.get_practice(&p.id).expect("stored");
    assert_eq!(stored.vocal_tracks[0].display_name, "Keeper");
    assert!(stored.lyrics.is_empty(), "only Save applies a draft");
    assert!(s.vm.lyrics().is_empty());
    s.vm.set_lyrics_mode(LyricsMode::Read);
    assert_eq!(s.vm.lyrics_draft(), None, "closing the editor drops it");
}

// --- A save that fails once its page is closed ------------------------------------

/// A fixture closed while its take's rename is being written, until the gate
/// opens.
fn left_mid_save() -> (Fixture, Screen, Arc<Gate>) {
    let (f, mut s) = Fixture::open(Setup::default());
    let gate = Gate::new();
    f.repo.s().save_gate = Some(Arc::clone(&gate));
    s.act(|vm| vm.rename_track("single", "Keeper"));
    s.pump_until(|_| f.repo.s().saves_started == 1);
    s.vm.dispose();
    f.repo.s().save_gate = None;
    (f, s, gate)
}

// Rename, Back, and the write fails: the edit was dropped without another
// try and without a word.
#[test]
fn a_closed_pages_failed_save_is_made_again() {
    let (f, mut s, gate) = left_mid_save();
    f.repo.s().fail_at = vec![1, 2];
    assert!(f.finalizer.has_active(), "a quit waits for it");
    gate.open();
    s.settle();
    assert_eq!(f.repo.stored().vocal_tracks[0].display_name, "Keeper");
    assert_eq!(s.failures, Vec::<String>::new());
    assert!(!s.vm.has_work_in_flight());
    assert!(!f.finalizer.has_active());
}

#[test]
fn a_closed_page_says_which_songs_changes_it_could_not_save() {
    let (f, mut s, gate) = left_mid_save();
    f.repo.s().fail_saves = true;
    gate.open();
    s.settle();
    assert_eq!(f.repo.s().save_no, 3, "tried again, but not for ever");
    assert_eq!(
        s.failures,
        ["Couldn\u{2019}t save your last changes to \u{201C}Song\u{201D}."]
    );
    assert!(!s.vm.has_work_in_flight(), "the page may go");
    assert!(!f.finalizer.has_active(), "and so may the app");
}

// The write failed with the page open, which was re-reading the store to
// revert to it when Back closed the page: the edit it had shown went.
#[test]
fn a_page_closed_before_its_failed_save_is_reverted_saves_it_after_all() {
    let (f, mut s) = Fixture::open(Setup::default());
    f.repo.s().fail_next_save = true;
    let gate = Gate::new();
    f.repo.s().load_gate = Some(Arc::clone(&gate));
    s.act(|vm| vm.rename_track("single", "Keeper"));
    s.pump_until(|_| f.repo.s().loads_parked == 1);
    s.vm.dispose();
    gate.open();
    s.settle();
    assert_eq!(f.repo.stored().vocal_tracks[0].display_name, "Keeper");
    assert_eq!(s.failures, Vec::<String>::new());
}

// An edit whose save is queued behind the failed one: that save sends the
// whole model, so nothing is lost and nothing is said.
#[test]
fn a_closed_pages_failed_save_is_carried_by_the_one_behind_it() {
    let (f, mut s) = Fixture::open(Setup::default());
    let gate = Gate::new();
    f.repo.s().save_gate = Some(Arc::clone(&gate));
    s.act(|vm| vm.rename_track("single", "Keeper"));
    s.act(|vm| vm.rename_track("multi", "Second"));
    s.pump_until(|_| f.repo.s().saves_started == 1);
    s.vm.dispose();
    f.repo.s().fail_next_save = true;
    f.repo.s().save_gate = None;
    gate.open();
    s.settle();
    let stored = f.repo.stored();
    assert_eq!(stored.vocal_tracks[0].display_name, "Keeper");
    assert_eq!(stored.vocal_tracks[1].display_name, "Second");
    assert_eq!(f.repo.s().save_no, 2);
    assert_eq!(s.failures, Vec::<String>::new());
}

// --- A note's save, answered --------------------------------------------------------

/// The reply to `call` once it came: whether the note landed, and whether the
/// page still shows it.
fn note_saved(s: &mut Screen, call: Call) -> (bool, bool) {
    match s.await_reply(call) {
        Reply::NoteSaved { landed, kept, .. } => (landed, kept.is_some()),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_notes_save_says_whether_the_note_is_on_disk() {
    let (f, mut s) = Fixture::open(Setup::default());
    let call = s.call(|vm| vm.add_note("single", 100, None, "flat"));
    assert_eq!(note_saved(&mut s, call), (true, true));
    s.settle();
    let id = s.track("single").notes[0].id.clone();

    f.repo.s().fail_next_save = true;
    let call = s.call(|vm| vm.update_note_content("single", &id, "sharp"));
    assert!(!note_saved(&mut s, call).0);
    s.settle();
    assert_eq!(s.track("single").notes[0].content, "flat", "taken back");

    f.repo.s().fail_next_save = true;
    let call = s.call(|vm| vm.add_note("single", 200, None, "breath"));
    assert_eq!(note_saved(&mut s, call), (false, false));

    // The store unreadable too, nothing could be taken back.
    f.repo.s().fail_next_save = true;
    f.repo.s().fail_next_load = true;
    let call = s.call(|vm| vm.add_note("single", 200, None, "breath"));
    assert_eq!(note_saved(&mut s, call), (false, true));

    // Nothing to save it to: the take was deleted on another device.
    let toasts = s.toasts.len();
    let call = s.call(|vm| vm.add_note("gone", 200, None, "breath"));
    assert_eq!(note_saved(&mut s, call), (false, false));
    assert_eq!(
        s.toasts[toasts..],
        ["This note\u{2019}s take, or the note itself, has been deleted."]
    );
}

// The save behind a failed one sends the note too: told of the first alone,
// the editor offered to add a note that was then on the page twice.
#[test]
fn a_note_carried_by_the_save_behind_its_own_is_answered_by_that_one() {
    for carried in [true, false] {
        let (f, mut s) = Fixture::open(Setup::default());
        let gate = Gate::new();
        f.repo.s().save_gate = Some(Arc::clone(&gate));
        let call = s.call(|vm| vm.add_note("single", 100, None, "flat"));
        s.act(|vm| vm.rename_track("multi", "Second"));
        s.pump_until(|_| f.repo.s().saves_started == 1);
        f.repo.s().fail_saves = !carried;
        f.repo.s().fail_next_save = true;
        f.repo.s().save_gate = None;
        gate.open();
        assert_eq!(note_saved(&mut s, call), (carried, carried));
        s.settle();
        let stored = f.repo.stored();
        assert_eq!(
            stored.vocal_tracks[0].notes.len(),
            usize::from(carried),
            "{carried}"
        );
    }
}

// --- A save behind one that failed and was reverted ---------------------------------

/// A save runs, and behind it wait the save of an edit, which will fail, and
/// those of `then`, asked for after it. The failing one sends their changes
/// too, and its revert throws them away with its own.
fn behind_a_reverted_save<R>(then: impl FnOnce(&mut Screen) -> R) -> (Fixture, Screen, R) {
    behind_a_reverted_save_of(|_| (), then)
}

/// [`behind_a_reverted_save`], on a page `before` has worked on.
fn behind_a_reverted_save_of<R>(
    before: impl FnOnce(&mut Screen),
    then: impl FnOnce(&mut Screen) -> R,
) -> (Fixture, Screen, R) {
    let (f, mut s) = Fixture::open_in_song();
    before(&mut s);
    let gate = Gate::new();
    {
        let mut repo = f.repo.s();
        repo.save_gate = Some(Arc::clone(&gate));
        repo.fail_at = vec![repo.save_no + 2];
    }
    s.act(|vm| vm.rename_practice("Renamed"));
    s.act(|vm| vm.rename_track("multi", "Other"));
    let r = then(&mut s);
    gate.open();
    s.settle();
    assert_eq!(f.repo.stored().title, "Renamed");
    assert_ne!(s.track("multi").display_name, "Other", "reverted");
    (f, s, r)
}

#[test]
fn a_note_reverted_by_the_save_ahead_of_its_own_did_not_land() {
    let (f, mut s, call) =
        behind_a_reverted_save(|s| s.call(|vm| vm.add_note("single", 100, None, "breathe")));
    assert_eq!(note_saved(&mut s, call), (false, false));
    assert!(f.repo.stored().vocal_tracks[0].notes.is_empty());

    // Nor the new text of one there already, which the page still shows.
    let id = std::cell::RefCell::new(String::new());
    let (f, mut s, call) = behind_a_reverted_save_of(
        |s| {
            s.call(|vm| vm.add_note("single", 100, None, "flat"));
            s.settle();
            id.replace(s.track("single").notes[0].id.clone());
        },
        |s| s.call(|vm| vm.update_note_content("single", &id.borrow(), "sharp")),
    );
    assert_eq!(note_saved(&mut s, call), (false, true));
    assert_eq!(f.repo.stored().vocal_tracks[0].notes[0].content, "flat");
}

#[test]
fn an_edit_reverted_by_the_save_ahead_of_its_own_is_not_said_to_be_done() {
    let takes = |s: &Screen| s.practice().vocal_tracks.len();
    let said = |s: &Screen| s.toasts.clone();
    let not_saved = vec!["Couldn\u{2019}t save your changes.".to_string()];

    let (_f, s, ()) = behind_a_reverted_save(|s| {
        s.act(|vm| vm.duplicate_track("multi"));
        s.pump_until(|s| s.practice().vocal_tracks.len() == 3);
    });
    assert_eq!((takes(&s), said(&s)), (2, not_saved.clone()));

    let (_f, s, ()) = behind_a_reverted_save(|s| {
        s.at_ms(30_000);
        s.act(|vm| vm.split_track_at_playhead("single"));
        s.pump_until(|s| s.practice().vocal_tracks.len() == 3);
    });
    assert_eq!((takes(&s), said(&s)), (2, not_saved.clone()));

    let (_f, mut s, call) = behind_a_reverted_save(|s| {
        let call = s.call(|vm| vm.add_vocal_take("/src/new.wav"));
        s.pump_until(|s| s.practice().vocal_tracks.len() == 3);
        call
    });
    let landed = matches!(s.await_reply(call), Reply::Imported { landed: true, .. });
    assert_eq!((landed, takes(&s), said(&s)), (false, 2, not_saved));
}

#[test]
fn lyrics_reverted_by_the_save_ahead_of_their_own_did_not_land() {
    const WORDS: &str = "Words of the song";
    let (f, mut s, call) = behind_a_reverted_save(|s| s.call(|vm| vm.set_lyrics_text(WORDS)));
    let landed = matches!(s.await_reply(call), Reply::LyricsSaved { landed: true, .. });
    assert!(!landed, "its editor keeps the draft");
    assert!(f.repo.stored().lyrics.iter().all(|l| l.text != WORDS));
}

// --- A save whose change the one before a failing one had stored ----------------------

/// Four saves: one running, one that lands, one that fails and is reverted,
/// and that of `then`, whose change is in the song before the second begins,
/// which so stores it.
fn stored_ahead_of_a_reverted_save<R>(
    setup: Setup,
    then: impl FnOnce(&mut Screen) -> R,
) -> (Fixture, Screen, R) {
    let (f, mut s) = Fixture::open(setup);
    let gate = Gate::new();
    {
        let mut repo = f.repo.s();
        repo.save_gate = Some(Arc::clone(&gate));
        repo.fail_at = vec![repo.save_no + 3];
    }
    s.act(|vm| vm.rename_practice("Renamed"));
    s.act(|vm| vm.rename_track("multi", "Second"));
    s.act(|vm| vm.rename_track("multi", "Third"));
    let r = then(&mut s);
    gate.open();
    s.settle();
    assert_eq!(s.toasts[0], "Couldn\u{2019}t save your changes.");
    (f, s, r)
}

#[test]
fn an_import_or_a_note_stored_ahead_of_a_reverted_save_landed() {
    let (f, mut s, call) = stored_ahead_of_a_reverted_save(Setup::default(), |s| {
        let call = s.call(|vm| vm.add_vocal_take("/src/new.wav"));
        s.pump_until(|s| s.practice().vocal_tracks.len() == 3);
        call
    });
    let landed = matches!(s.await_reply(call), Reply::Imported { landed: true, .. });
    assert!(landed, "said to have failed, it is imported twice");
    assert_eq!(s.practice().vocal_tracks.len(), 3);
    assert_eq!(f.repo.stored().vocal_tracks.len(), 3);

    let (f, mut s, call) = stored_ahead_of_a_reverted_save(Setup::default(), |s| {
        s.call(|vm| vm.add_note("single", 100, None, "breathe"))
    });
    assert_eq!(note_saved(&mut s, call), (true, true));
    assert_eq!(f.repo.stored().vocal_tracks[0].notes.len(), 1);
}

// The page took it back out and said that it could not be saved, with the
// library holding it.
#[test]
fn a_separation_stored_ahead_of_a_reverted_save_stays() {
    let stems = Gate::new();
    let mut practice = seed_practice(None);
    practice.reference = Some(Arc::new(
        AudioTrack::new("ref", AudioTrackKind::Reference, "Original", at()).with_audio(
            "/pool/original.wav",
            0,
            1000,
            Vec::new(),
        ),
    ));
    let backing = |p: &SongPractice| p.accompaniment.as_ref().map(|a| a.id.clone());
    let had = backing(&practice);
    let setup = Setup {
        practice,
        separation: Arc::new(GatedSeparation {
            gate: Arc::clone(&stems),
            cancels: AtomicUsize::new(0),
        }),
        ..Setup::default()
    };
    let (f, s, ()) = stored_ahead_of_a_reverted_save(setup, |s| {
        s.act(|vm| vm.separate_backing("ref"));
        stems.open();
        s.pump_until(|s| backing(s.practice()) != had);
    });
    assert_ne!(backing(s.practice()), had, "still on the page");
    assert_eq!(backing(s.practice()), backing(&f.repo.stored()));
    assert_eq!(s.toasts.len(), 1, "{:?}", s.toasts);
}

/// Saves by number, the first of them running: of the rest, those of `fail`
/// fail. `queued` are asked for behind the first; `later` is an edit made
/// while the third runs, `queued`'s last.
fn while_the_third_save_runs<R>(
    f: &Fixture,
    s: &mut Screen,
    fail: &[usize],
    queued: impl FnOnce(&mut Screen) -> R,
    later: impl FnOnce(&mut Screen),
) -> R {
    let gates = [Gate::new(), Gate::new(), Gate::new()];
    let started = {
        let mut repo = f.repo.s();
        repo.save_gate = Some(Arc::clone(&gates[0]));
        repo.fail_at = fail.iter().map(|n| repo.save_no + n).collect();
        repo.saves_started
    };
    s.act(|vm| vm.rename_practice("Renamed"));
    let r = queued(s);
    for n in 1..gates.len() {
        s.pump_until(|_| f.repo.s().saves_started == started + n);
        f.repo.s().save_gate = Some(Arc::clone(&gates[n]));
        gates[n - 1].open();
    }
    s.pump_until(|_| f.repo.s().saves_started == started + gates.len());
    f.repo.s().save_gate = None;
    later(s);
    gates[2].open();
    s.settle();
    r
}

// Its own save then failed too, with another edit's behind it, which was
// taken to send the text as well: a save of the note as it was before landed,
// and the editor closed on a text that was nowhere.
#[test]
fn a_notes_text_reverted_before_its_own_save_failed_did_not_land() {
    let (f, mut s) = Fixture::open_in_song();
    s.call(|vm| vm.add_note("single", 100, None, "flat"));
    s.settle();
    let id = s.track("single").notes[0].id.clone();
    let call = while_the_third_save_runs(
        &f,
        &mut s,
        &[2, 3],
        |s| {
            s.act(|vm| vm.rename_track("multi", "Second"));
            s.call(|vm| vm.update_note_content("single", &id, "sharp"))
        },
        |s| s.act(|vm| vm.rename_track("multi", "Third")),
    );
    assert_eq!(note_saved(&mut s, call), (false, true));
    assert_eq!(f.repo.stored().vocal_tracks[0].notes[0].content, "flat");
}

// The other way round: stored by the save ahead, its own failed, and so did
// the one behind, whose revert leaves it.
#[test]
fn a_note_stored_before_its_own_save_failed_landed() {
    let (f, mut s) = Fixture::open_in_song();
    let call = while_the_third_save_runs(
        &f,
        &mut s,
        &[3, 4],
        |s| {
            s.act(|vm| vm.rename_track("multi", "Second"));
            s.call(|vm| vm.add_note("single", 200, None, "breathe"))
        },
        |s| s.act(|vm| vm.rename_track("multi", "Third")),
    );
    assert_eq!(note_saved(&mut s, call), (true, true));
    assert_eq!(f.repo.stored().vocal_tracks[0].notes.len(), 1);
}
