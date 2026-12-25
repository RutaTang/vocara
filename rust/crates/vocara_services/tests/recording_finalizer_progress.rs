//! Port of the quit case of `client/test/asset_import_progress_test.dart`:
//! the real finalizer over the asset store's real import progress. (Its
//! store-level case, and the progress rule played inline, are in
//! `vocara_store`'s `tests/asset_store/asset_import_progress_test.rs`.)
//!
//! A test binary of its own: the import progress reading is process-wide
//! (Dart's statics), so no other import may run while this one is read.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use vocara_services::recording_finalizer::RecordingFinalizer;
use vocara_store::db::durable_fs::DurableFs;
use vocara_store::db::{AppDatabase, AssetStore};
use vocara_store::sync::hlc::HlcClock;
use vocara_store::sync::sync_writer::SyncWriter;

/// How long anything here waits for something with nothing timed in its way:
/// only a test gone wrong reaches it.
const LIVENESS: Duration = Duration::from_secs(20);

/// Flushes that each last until they are told to end (F_FULLFSYNC of a large
/// file just copied, on a busy disk), signalling the first.
struct SlowFs {
    ends: Mutex<mpsc::Receiver<()>>,
    first_flush: Mutex<Option<mpsc::Sender<()>>>,
}

impl SlowFs {
    fn flush(&self) {
        if let Some(tx) = self.first_flush.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let _ = self.ends.lock().unwrap().recv_timeout(LIVENESS);
    }
}

impl DurableFs for SlowFs {
    fn fsync_file(&self, _path: &Path) -> io::Result<()> {
        self.flush();
        Ok(())
    }

    fn fsync_dir(&self, _path: &Path) {
        self.flush();
    }
}

#[test]
fn a_quit_waits_for_a_save_still_landing_a_large_file_past_its_budget_instead_of_cutting_it_off() {
    // A flush ends as the quit reads the progress, and the reading waits for
    // what that moves: the asset store's own reading, which moves only as a
    // step of the landing is done. So the four flushes take four readings,
    // three windows of the quit on any machine, and its budget is one. (With
    // flushes and windows timed in seconds, one that woke late read as a
    // wedge.)
    let tmp = tempfile::tempdir().unwrap();
    // Pre-made, so every flush the slow store sees comes AFTER the copy: the
    // landing tail this file is about.
    std::fs::create_dir_all(tmp.path().join("assets").join(".staging")).unwrap();
    let db = Arc::new(AppDatabase::open_in_memory().unwrap());
    let writer = Arc::new(SyncWriter::new(
        db.clone(),
        Arc::new(HlcClock::new(format!("{:0<26}", "NODE"))),
    ));
    let (first_tx, first_flush) = mpsc::channel();
    let (end_flush, ends) = mpsc::channel();
    let fs = Arc::new(SlowFs {
        ends: Mutex::new(ends),
        first_flush: Mutex::new(Some(first_tx)),
    });
    let store = Arc::new(AssetStore::new(db, tmp.path(), writer).with_fs(fs));
    let landed = Arc::new(AtomicBool::new(false));
    let readings = Arc::new(AtomicUsize::new(0));
    let reading = {
        let (landed, readings) = (Arc::clone(&landed), Arc::clone(&readings));
        move || {
            readings.fetch_add(1, Ordering::SeqCst);
            let before = AssetStore::bytes_being_copied();
            let _ = end_flush.send(());
            let deadline = Instant::now() + LIVENESS;
            while AssetStore::bytes_being_copied() == before
                && !landed.load(Ordering::SeqCst)
                && Instant::now() < deadline
            {
                thread::sleep(Duration::from_millis(1));
            }
            AssetStore::bytes_being_copied()
        }
    };
    let finalizer = Arc::new(
        RecordingFinalizer::for_testing()
            .with_per_finalizer_budget(Duration::from_millis(50))
            .with_total_budget(Duration::from_millis(50))
            .with_progress_ceiling(Duration::from_secs(60))
            .with_reading_limit(Duration::from_secs(60))
            .with_progress(reading),
    );
    let src = tmp.path().join("video.mov");
    std::fs::write(&src, vec![7u8; 256 * 1024]).unwrap();
    let src = src.to_string_lossy().into_owned();
    let save = {
        let (finalizer, store, landed) = (
            Arc::clone(&finalizer),
            Arc::clone(&store),
            Arc::clone(&landed),
        );
        thread::spawn(move || {
            finalizer.hold(|| {
                store.import_file(&src, AssetStore::DEFAULT_KIND).unwrap();
                landed.store(true, Ordering::SeqCst);
            })
        })
    };

    // Quit once the copy is done and the file is landing.
    first_flush
        .recv_timeout(LIVENESS)
        .expect("the import never flushed");
    assert!(!landed.load(Ordering::SeqCst));
    finalizer.finalize_all();
    let landed_when_quit_returned = landed.load(Ordering::SeqCst);
    save.join().unwrap();

    assert!(
        landed_when_quit_returned,
        "the quit exited while the save was still landing its file"
    );
    let readings = readings.load(Ordering::SeqCst);
    assert!(readings >= 4, "{readings}: the landing fit in the budget");
}
