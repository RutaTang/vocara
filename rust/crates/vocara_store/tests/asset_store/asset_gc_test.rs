//! Port of `client/test/asset_gc_test.dart`.
//!
//! Two cases ran through code not ported yet, and are ported here at the
//! asset-store level with their rows written directly: the wire-arrived
//! asset row (the SyncApplier's record-synced stamp is written as the
//! applier writes it) and the referenced asset (the repository's practice,
//! track and clip rows are written as its save writes them).

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::json;
use vocara_model::util::id::new_id;
use vocara_store::db::library_check::LibraryCheck;
use vocara_store::db::rows::{AssetRow, ClipRow, OplogRow, PracticeRow, TrackRow};
use vocara_store::db::schema::ALL_TABLES;
use vocara_store::db::{AssetStore, PoolCheck};
use vocara_store::sync::hlc::Hlc;
use vocara_store::sync::quarantine_store::{QuarantineEntry, QuarantineStore};
use vocara_store::sync::sync_state_store::SyncStateStore;

use super::{names_in, pad_id, set_mtime_from_now, shared, Fixture};

const ZERO: std::time::Duration = std::time::Duration::ZERO;

/// Settles the durability ledger, exactly as a push ack would
/// (`OplogDrain::ack` hard-DELETES the covered entries). The sweep holds
/// back any asset whose journal entry is still pending — a pushed-but-unacked
/// row may already be server-side — so tests exercising the sweep's OTHER
/// mechanics drain the ledger first; the pending-journal guard has its own
/// test below.
fn ack_journal(f: &Fixture) {
    // Which a push has marked by then.
    SyncStateStore::new(f.db.clone())
        .mark_transport_seen()
        .unwrap();
    f.db.execute("DELETE FROM oplog", []).unwrap();
}

fn tombstones_journaled(f: &Fixture) -> usize {
    f.db.query(
        "SELECT 1 AS x FROM oplog WHERE op = 'tombstone'",
        [],
        |_| Ok(()),
    )
    .unwrap()
    .len()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// A clock once set a year ahead keeps the HLC ahead on every boot after
/// it (for LWW). An asset imported then is stamped by the real clock, so it
/// ages as any other and is swept once unreferenced past the grace window;
/// a row stamped by that clock before (more than a day ahead) is not taken
/// for one in flight either.
#[test]
fn a_clock_once_set_ahead_does_not_keep_unreferenced_assets_forever() {
    use std::sync::Arc;
    use vocara_store::sync::hlc::HlcClock;
    use vocara_store::sync::sync_writer::SyncWriter;
    let _g = shared();
    let f = Fixture::new();
    let year_ahead = now_ms() + 365 * 24 * 60 * 60 * 1000;
    let clock = HlcClock::new(super::node()).with_initial(Hlc::new(year_ahead, 0, super::node()));
    let writer = Arc::new(SyncWriter::new(f.db.clone(), Arc::new(clock)));
    let store = AssetStore::new(f.db.clone(), f.root().to_path_buf(), writer);
    let id = store
        .import_file(
            &f.make_src("ahead.wav", &[4, 5, 6]),
            AssetStore::DEFAULT_KIND,
        )
        .unwrap();
    let row = f.asset(&id);
    assert!(row.hlc_wall >= year_ahead, "the HLC stays ahead, for LWW");
    assert!(
        (row.created_at - now_ms()).abs() < 60_000,
        "created by the real clock: {}",
        row.created_at
    );
    // A row the clock set ahead stamped before this fix.
    f.db.insert(&AssetRow {
        id: pad_id("LEGACY"),
        content_hash: "HASH_LEGACY".to_string(),
        byte_size: 3,
        ext: "wav".to_string(),
        kind: "audio".to_string(),
        local_rel_path: Some("legacy.wav".to_string()),
        created_at: year_ahead,
        updated_at: year_ahead,
        hlc_wall: year_ahead,
        hlc_ctr: 0,
        hlc_node: super::node(),
        hlc_packed: Hlc::new(year_ahead, 0, super::node()).packed(),
        ..Default::default()
    })
    .unwrap();
    f.let_go(&id);
    f.let_go(&pad_id("LEGACY"));
    ack_journal(&f);
    // A grace window of a minute: the fresh import is in flight, the row
    // stamped a year ahead is not.
    let swept = store
        .sweep_unreferenced(std::time::Duration::from_secs(60))
        .unwrap();
    assert_eq!(swept, 1);
    assert!(f.asset(&pad_id("LEGACY")).deleted_at.is_some());
    assert!(f.asset(&id).deleted_at.is_none());
    // Past the window, the import goes too.
    assert_eq!(store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert!(f.asset(&id).deleted_at.is_some());
}

#[test]
fn sweep_tombstones_and_deletes_a_wholly_unreferenced_asset() {
    let _g = shared();
    let f = Fixture::new();
    let id = f.import_let_go(&f.make_src("lone.wav", &[1, 2, 3]));
    let path = f.resolve(&id).unwrap();
    assert!(Path::new(&path).exists());
    ack_journal(&f);

    // minAge zero: these mechanics tests exercise the reclaim itself; the
    // default age grace window has its own test below.
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert_eq!(f.resolve(&id), None); // tombstoned
    assert!(!Path::new(&path).exists()); // file reclaimed
}

#[test]
fn sweep_skips_assets_younger_than_the_age_grace_window() {
    let _g = shared();
    // A transiently-unreferenced row is in flight, not garbage.
    let f = Fixture::new();
    let id = f.import_let_go(&f.make_src("young.wav", &[1, 2]));
    ack_journal(&f);
    // Default grace: a brand-new unreferenced row survives the sweep (its
    // referencing clip/media rows may simply not have committed yet, and a
    // journaled tombstone would propagate fleet-wide once sync ships).
    assert_eq!(
        f.store
            .sweep_unreferenced(AssetStore::DEFAULT_SWEEP_MIN_AGE)
            .unwrap(),
        0
    );
    assert!(f.resolve(&id).is_some());
    // Aged past the window it is ordinary garbage again.
    f.age(&id);
    assert_eq!(
        f.store
            .sweep_unreferenced(AssetStore::DEFAULT_SWEEP_MIN_AGE)
            .unwrap(),
        1
    );
    assert_eq!(f.resolve(&id), None);
}

const PARKED_CLIP: &str = "CLIPCLIPCLIPCLIPCLIPCLIP01";

/// Parks a clip of the asset [id], as a sync does with a row it can't apply.
fn park_a_clip_of(f: &Fixture, id: &str) {
    let payload = json!({
        "table": "clips",
        "id": PARKED_CLIP,
        "schemaV": 1,
        "hlcPacked": "z",
        "fields": {"id": PARKED_CLIP, "asset_id": id},
        "fieldClocks": null,
    })
    .to_string();
    QuarantineStore::new(f.db.clone())
        .put(&QuarantineEntry {
            table: "clips",
            id: PARKED_CLIP,
            hlc_packed: "z",
            schema_v: 1,
            payload: &payload,
            reason: "apply-failed",
            quarantined_at: now_ms(),
        })
        .unwrap();
}

#[test]
fn sweep_treats_assets_referenced_by_quarantined_payloads_as_reachable() {
    let _g = shared();
    // A parked page must not become a tombstone.
    let f = Fixture::new();
    let id = f.import_let_go(&f.make_src("parked.wav", &[3, 4, 5]));
    ack_journal(&f);
    // A rejected remote clip referencing the asset, parked for review: until
    // an upgrade or manual review re-applies it, the parked payload may hold
    // the ONLY pointer at these bytes.
    park_a_clip_of(&f, &id);
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 0);
    assert!(f.resolve(&id).is_some());

    // Unparked (re-applied or discarded): the asset is sweepable again.
    QuarantineStore::new(f.db.clone())
        .delete("clips", PARKED_CLIP)
        .unwrap();
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert_eq!(f.resolve(&id), None);
}

#[test]
fn sweep_never_touches_an_asset_that_has_ever_been_synced() {
    let _g = shared();
    // Local reachability is not knowledge for a synced asset; a future
    // server-side refcount owns that lifecycle. Three unreferenced assets:
    // one whose RECORD crossed the wire, one whose BYTES did, one fully
    // local.
    let f = Fixture::new();
    let synced_record = f.import_let_go(&f.make_src("synced_record.wav", &[1, 1]));
    let synced_bytes = f.import_let_go(&f.make_src("synced_bytes.wav", &[2, 2]));
    let local_only = f.import_let_go(&f.make_src("local_only.wav", &[3, 3]));
    f.db.execute(
        "UPDATE assets SET record_sync_state = 'synced' WHERE id = ?",
        [&synced_record],
    )
    .unwrap();
    f.db.execute(
        "UPDATE assets SET bytes_sync_state = 'uploaded' WHERE id = ?",
        [&synced_bytes],
    )
    .unwrap();
    ack_journal(&f);

    // Only the never-synced asset is swept: a device behind on pull cannot
    // tell a remotely-referenced synced asset from garbage, and the
    // journaled tombstone would propagate as a fleet-wide delete.
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert_eq!(f.resolve(&local_only), None); // tombstoned
    assert!(f.resolve(&synced_record).is_some()); // left alone
    assert!(f.resolve(&synced_bytes).is_some()); // left alone
}

#[test]
fn sweep_holds_back_an_asset_whose_journal_entry_is_still_pending() {
    let _g = shared();
    // A pushed-but-unacked row may already be server-side; once the entry is
    // acked it is sweepable again. The pending-journal guard engages only
    // once a transport has ever existed (the durable marker the engine
    // writes before its first wire call): before that, no server can hold
    // anything.
    let f = Fixture::new();
    SyncStateStore::new(f.db.clone())
        .mark_transport_seen()
        .unwrap();
    let id = f.import_let_go(&f.make_src("inflight.wav", &[8, 8]));
    // Aged past the grace window, unreferenced, both sync states
    // 'localOnly' — sweepable on every other guard. But the import's journal
    // entry is still pending, and a crash between the server durably
    // persisting a push and the ack landing looks EXACTLY like this:
    // record_sync_state never advanced, yet peers may already have pulled the
    // row. Sweeping it would journal a tombstone that broadcasts a
    // fleet-wide delete.
    f.age(&id);
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 0);
    assert!(f.resolve(&id).is_some(), "fate not decidable");

    // The ack deletes the journal entry (simulated as the bare delete — on
    // the happy path the same round also marks the record synced, but the
    // crash-window row this guard protects is exactly the one that marking
    // missed). With the ledger settled the row is ordinary garbage again.
    ack_journal(&f);
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert_eq!(f.resolve(&id), None);
}

#[test]
fn re_verification_a_first_push_between_scan_and_tombstone_aborts_the_tombstone() {
    let _g = shared();
    // The transport marker + a pending journal entry appear between the
    // candidate scan and the tombstone: nothing journaled, bytes kept.
    let f = Fixture::new();
    let id = f.import_let_go(&f.make_src("race.wav", &[6, 6]));
    ack_journal(&f); // scan-time state: clean and sweepable
    f.age(&id);
    let path = f.resolve(&id).unwrap();

    let mut fired = 0;
    let db = f.db.clone();
    let expected = id.clone();
    let mut hook = |asset_id: &str| {
        fired += 1;
        assert_eq!(asset_id, expected);
        // The first-ever push races the sweep: the engine durably marks the
        // transport BEFORE its first wire call, and the asset's row is
        // journaled for the wire — the exact crash-window shape the
        // pending-journal guard exists for, appearing AFTER the candidate
        // scan already read clean state. The conditional tombstone must
        // re-see both atomically and stand down.
        SyncStateStore::new(db.clone())
            .mark_transport_seen()
            .unwrap();
        let stamp = "SELECT hlc_packed FROM assets WHERE id = ?";
        let stamp: String = db.query_row(stamp, [asset_id], |r| r.get(0)).unwrap();
        db.with_conn(|c| {
            OplogRow {
                entity_table: "assets".to_string(),
                entity_id: asset_id.to_string(),
                op: "insert".to_string(),
                hlc_packed: stamp,
                payload_hash: String::new(),
                created_at: 1,
                ..Default::default()
            }
            .insert_new(c)
        })
        .unwrap();
    };
    let removed = f
        .store
        .sweep_unreferenced_with(ZERO, Some(&mut hook))
        .unwrap();

    assert_eq!(fired, 1);
    assert_eq!(removed, 0, "the conditional tombstone matched 0 rows");
    assert!(f.resolve(&id).is_some(), "row still live");
    assert!(Path::new(&path).exists(), "bytes untouched");
    assert_eq!(
        tombstones_journaled(&f),
        0,
        "no fleet-wide delete journaled"
    );
}

#[test]
fn re_verification_record_sync_state_advancing_after_the_scan_aborts_the_tombstone() {
    let _g = shared();
    // A concurrent push ack marking the record synced.
    let f = Fixture::new();
    let id = f.import_let_go(&f.make_src("marked.wav", &[4, 2]));
    ack_journal(&f);
    f.age(&id);

    let db = f.db.clone();
    let mut hook = |asset_id: &str| {
        db.execute(
            "UPDATE assets SET record_sync_state = 'synced' WHERE id = ?",
            [asset_id],
        )
        .unwrap();
    };
    let removed = f
        .store
        .sweep_unreferenced_with(ZERO, Some(&mut hook))
        .unwrap();
    assert_eq!(removed, 0);
    assert!(f.resolve(&id).is_some());
    assert!(
        f.oplog().is_empty(),
        "no tombstone journaled for a row the UPDATE refused"
    );
}

#[test]
fn re_verification_changes_nothing_when_no_race_occurs() {
    let _g = shared();
    // A clean candidate still tombstones, journals and reclaims.
    let f = Fixture::new();
    let id = f.import_let_go(&f.make_src("clean.wav", &[5, 5]));
    ack_journal(&f);
    f.age(&id);
    let path = f.resolve(&id).unwrap();

    let mut hook = |_: &str| {}; // seam armed, state untouched
    let removed = f
        .store
        .sweep_unreferenced_with(ZERO, Some(&mut hook))
        .unwrap();
    assert_eq!(removed, 1);
    assert_eq!(f.resolve(&id), None);
    assert!(!Path::new(&path).exists());
    assert_eq!(tombstones_journaled(&f), 1, "the delete still propagates");
}

#[test]
fn with_no_transport_ever_seen_the_pending_journal_guard_stands_down() {
    let _g = shared();
    // A journaled local asset still reclaims (production has no transport
    // and nothing ever acks, so the guard would otherwise hold everything
    // forever).
    let f = Fixture::new();
    let id = f.import_let_go(&f.make_src("offline.wav", &[7, 7]));
    f.age(&id);
    // The journal entry is deliberately NOT acked — today's production
    // shape.
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert_eq!(f.resolve(&id), None, "local reclaim survives");
}

#[test]
fn a_wire_arrived_asset_row_marked_record_synced_is_skipped_by_the_sweep() {
    let _g = shared();
    // A never-synced local asset stays sweepable. (Dart applied the remote
    // row through the SyncApplier, which stamps record_sync_state 'synced';
    // the row is written here as the applier leaves it.)
    let f = Fixture::new();
    // Local, never-synced garbage for contrast — aged past the grace window.
    let local_id = f.import_let_go(&f.make_src("local.wav", &[9]));
    f.age(&local_id);
    ack_journal(&f);

    // A remote asset record (no local bytes at all): unreferenced and
    // ancient, i.e. exactly what the sweep would eat if the applier left the
    // row on the 'localOnly' default. Another device may reference it —
    // local reachability is not knowledge here.
    let remote_id = "ASSETASSETASSETASSETASSET1";
    let h = Hlc::new(1, 0, pad_id("REMOTE"));
    f.db.insert(&AssetRow {
        id: remote_id.to_string(),
        content_hash: "HASH_REMOTE".to_string(),
        byte_size: 8,
        ext: "wav".to_string(),
        kind: "audio".to_string(),
        created_at: h.wall_ms,
        updated_at: h.wall_ms,
        hlc_wall: h.wall_ms,
        hlc_ctr: h.counter,
        hlc_node: h.node.clone(),
        hlc_packed: h.packed(),
        record_sync_state: "synced".to_string(),
        ..Default::default()
    })
    .unwrap();

    f.let_go(remote_id);

    // Only the local never-synced asset is swept; the wire-arrived row is
    // protected by its record_sync_state.
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert_eq!(f.resolve(&local_id), None, "still sweepable");
    let remote = f.asset(remote_id);
    assert_eq!(remote.record_sync_state, "synced");
    assert_eq!(remote.deleted_at, None, "never tombstoned");
}

#[test]
fn sweep_orphan_pool_files_reclaims_a_file_left_after_a_tombstone() {
    let _g = shared();
    // A crash between the tombstone commit and the file reclaim.
    let f = Fixture::new();
    // A second, LIVE asset must exist: with zero live rows the sweep's
    // lost-database fuse (deliberately) protects the whole pool instead.
    f.import(&f.make_src("live.wav", &[1]));
    let id = f.import(&f.make_src("crash.wav", &[5, 6, 7]));
    let path = PathBuf::from(f.resolve(&id).unwrap());
    // The row is tombstoned but the pooled file is still on disk. The
    // unreferenced sweep never revisits it (it iterates only live rows), so
    // the orphan sweep — trusting only LIVE hashes — must reclaim it.
    f.tombstone(&id);
    assert!(path.exists());
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 1);
    assert!(!path.exists()); // gone from the pool...
                             // ...but parked in the trash, not unlinked.
    let base = path.file_name().unwrap().to_string_lossy().into_owned();
    let trashed: Vec<String> = names_in(&f.store.trash_dir())
        .into_iter()
        .filter(|n| n.ends_with(&base))
        .collect();
    assert_eq!(trashed.len(), 1);
}

fn hash_file(f: &Fixture, c: char, ext: &str) -> PathBuf {
    let hash: String = std::iter::repeat_n(c, 64).collect();
    let pair: String = std::iter::repeat_n(c, 2).collect();
    let path = f
        .root()
        .join("assets")
        .join(&pair)
        .join(&pair)
        .join(format!("{hash}.{ext}"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    path
}

#[test]
fn orphan_sweep_fuse_an_empty_database_with_a_populated_pool_touches_nothing() {
    let _g = shared();
    // Database lost, protect the bytes. Zero asset rows at all (a
    // wiped/replaced DB file) while the pool still holds content-addressed
    // bytes — the only legitimate zero-live-rows state is a fresh install
    // with NO pool, so the sweep must skip.
    let f = Fixture::new();
    let orphan = hash_file(&f, 'a', "wav");
    fs::write(&orphan, [9, 9, 9]).unwrap();

    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 0);
    assert!(orphan.exists()); // bytes protected
    assert!(!f.store.trash_dir().exists()); // nothing trashed
}

// A file no row names, live or deleted, went to the trash at the next launch.
// That is what every take looks like that was made after the library was
// copied which was put back in this one's place, and what one looks like
// whose row is lost.
#[test]
fn a_file_that_no_row_names_is_reclaimed_by_a_repair_alone() {
    let _g = shared();
    let f = Fixture::new();
    f.import(&f.make_src("live.wav", &[1]));
    let unnamed = hash_file(&f, 'c', "wav");
    fs::write(&unnamed, [2, 2]).unwrap();
    // An asset that nothing names, or ever did, whatever became of its clip.
    let unused = f.import(&f.make_src("unused.wav", &[3, 3, 3]));
    let unused = PathBuf::from(f.resolve(&unused).unwrap());
    let done_with = f.import_let_go(&f.make_src("deleted.wav", &[4]));
    let done_with = PathBuf::from(f.resolve(&done_with).unwrap());
    f.db.execute("UPDATE assets SET created_at = 1, updated_at = 1", [])
        .unwrap();
    let live = f.import(&f.make_src("young.wav", &[5]));
    let day = AssetStore::DEFAULT_SWEEP_MIN_AGE;

    let folder = f.root().to_path_buf();
    let repair = LibraryCheck::for_a_repair(&f.db, &folder);
    let mut asked_about = [
        unnamed.clone(),
        unused.clone(),
        // The first one, which is as unused.
        PathBuf::from(f.resolve(&f.live_assets()[0].id).unwrap()),
    ];
    asked_about.sort();
    let loose = f.store.loose_files(&repair, day).unwrap();
    assert_eq!((&loose.files[..], loose.bytes), (&asked_about[..], 6));

    assert_eq!(f.store.sweep_unreferenced(day).unwrap(), 1);
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 0);
    assert!(!done_with.exists());
    assert!(asked_about.iter().all(|file| file.exists()));

    assert_eq!(
        f.store.sweep_unreferenced_in(&repair, day, None).unwrap(),
        2
    );
    assert_eq!(f.store.sweep_orphan_pool_files_in(&repair).unwrap(), 1);
    assert!(!asked_about.iter().any(|file| file.exists()));
    assert!(f.resolve(&live).is_some());
}

// The clock can have been set back since, but nothing says that it was.
#[test]
fn a_row_deleted_before_it_was_made_gives_up_no_audio() {
    let _g = shared();
    let f = Fixture::new();
    let by_a_row = f.import_let_go(&f.make_src("row.wav", &[1]));
    f.db.execute("UPDATE practices SET deleted_at = 1", [])
        .unwrap();
    // Whatever another row that named it says, which was deleted in order.
    f.let_go(&by_a_row);
    let by_itself = f.import(&f.make_src("asset.wav", &[2]));
    let path = |id: &str| PathBuf::from(f.resolve(id).unwrap());
    let kept = [path(&by_a_row), path(&by_itself)];
    f.db.execute_batch(&format!(
        "UPDATE assets SET created_at = 2, updated_at = 2; \
         UPDATE assets SET deleted_at = 1 WHERE id = '{by_itself}'"
    ))
    .unwrap();
    // Nor does it count as damage.
    LibraryCheck::new(&f.db).passed().unwrap();
    let day = AssetStore::DEFAULT_SWEEP_MIN_AGE;
    assert_eq!(f.store.sweep_unreferenced(day).unwrap(), 0);
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 0);
    assert!(kept.iter().all(|file| file.exists()));
    let folder = f.root().to_path_buf();
    let repair = LibraryCheck::for_a_repair(&f.db, &folder);
    let asked_about = f.store.loose_files(&repair, day).unwrap();
    assert_eq!(asked_about.files.len(), 2);
}

// Two copies of an older Vocara had a clock each, so the last write can have
// the lower stamp. A sync writes newer rows, and logs none.
#[test]
fn a_row_written_by_two_clocks_or_by_a_sync_is_no_damage() {
    let _g = shared();
    let f = Fixture::new();
    f.import(&f.make_src("take.wav", &[1]));
    let log = |stamp: &str| {
        let sql = "INSERT INTO oplog (entity_table, entity_id, op, hlc_packed, payload_hash, \
                   created_at) SELECT 'assets', id, 'update', ?, '', 1 FROM assets";
        f.db.execute(sql, [stamp]).unwrap();
    };
    let look = || LibraryCheck::new(&f.db).passed();
    log("0000000000005-000000-A");
    log("0000000000003-000000-B");
    f.db.execute(
        "UPDATE assets SET hlc_packed = '0000000000003-000000-B'",
        [],
    )
    .unwrap();
    look().unwrap();
    f.db.execute(
        "UPDATE assets SET hlc_packed = '0000000000007-000000-C'",
        [],
    )
    .unwrap();
    assert!(look().is_err());
    SyncStateStore::new(f.db.clone())
        .mark_transport_seen()
        .unwrap();
    look().unwrap();
}

// One bit of an asset's row read as deleted, and the audio of a take that is
// there went to the trash.
#[test]
fn the_audio_of_a_live_row_stays_whatever_says_that_its_asset_is_deleted() {
    let _g = shared();
    let f = Fixture::new();
    f.import(&f.make_src("other.wav", &[1]));
    let id = f.import_let_go(&f.make_src("song.wav", &[2]));
    let path = PathBuf::from(f.resolve(&id).unwrap());
    f.db.execute("UPDATE practices SET deleted_at = NULL", [])
        .unwrap();
    f.tombstone(&id);
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 0);
    assert!(path.exists());

    // And it comes back from the trash, but over no file that is there.
    let entry = |days: i64| {
        let name = path.file_name().unwrap().to_string_lossy();
        f.store
            .trash_dir()
            .join(format!("{}-{name}", now_ms() - days * DAY))
    };
    fs::create_dir_all(f.store.trash_dir()).unwrap();
    fs::rename(&path, entry(40)).unwrap();
    prune(&f);
    assert_eq!(fs::read(&path).unwrap(), [2]);
    fs::write(entry(1), [2]).unwrap();
    fs::write(&path, [9, 9]).unwrap();
    prune(&f);
    assert_eq!(fs::read(&path).unwrap(), [9, 9]);
}

/// Two assets with the same audio, as an import makes once the first reads as
/// deleted: the second was the practice's that was deleted since.
fn two_of_the_same_audio(f: &Fixture) -> (String, String, PathBuf) {
    f.import(&f.make_src("other.wav", &[1]));
    let src = f.make_src("song.wav", &[2]);
    let first = f.import(&src);
    f.tombstone(&first);
    let second = f.import_let_go(&src);
    assert_ne!(first, second);
    let path = PathBuf::from(f.resolve(&second).unwrap());
    assert_eq!(f.resolve(&first), path.to_str().map(str::to_string));
    (first, second, path)
}

#[test]
fn the_same_audio_let_go_elsewhere_stays_for_the_live_row_that_names_a_deleted_asset() {
    let _g = shared();
    let f = Fixture::new();
    let (first, second, path) = two_of_the_same_audio(&f);
    f.let_go(&first);
    f.db.execute(
        "UPDATE practices SET deleted_at = NULL WHERE separation_asset_id = ?",
        [&first],
    )
    .unwrap();
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert!(f.asset(&second).deleted_at.is_some());
    assert!(path.exists());
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 0);
    assert!(path.exists());
}

#[test]
fn the_same_audio_let_go_elsewhere_stays_while_one_of_its_rows_is_in_doubt() {
    let _g = shared();
    let f = Fixture::new();
    let (first, _, path) = two_of_the_same_audio(&f);
    f.let_go(&first);
    f.db.execute(
        "UPDATE practices SET deleted_at = 1 WHERE separation_asset_id = ?",
        [&first],
    )
    .unwrap();
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert!(path.exists());
    // Nor does a third import of it, cut short.
    f.mark_import(&path);
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 0);
    assert!(path.exists());
    f.mark_import(&path);
    // A repair asks first, and then takes it.
    let folder = f.root().to_path_buf();
    let repair = LibraryCheck::for_a_repair(&f.db, &folder);
    let asked_about = f.store.loose_files(&repair, ZERO).unwrap();
    assert!(asked_about.files.contains(&path));
    assert_eq!(f.store.sweep_orphan_pool_files_in(&repair).unwrap(), 1);
    assert!(!path.exists());
}

#[test]
fn the_audio_that_a_parked_row_names_stays_whatever_says_that_its_asset_is_deleted() {
    let _g = shared();
    let f = Fixture::new();
    let (first, _, path) = two_of_the_same_audio(&f);
    park_a_clip_of(&f, &first);
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert!(path.exists());
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 0);
    assert!(path.exists());
    QuarantineStore::new(f.db.clone())
        .delete("clips", PARKED_CLIP)
        .unwrap();
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 1);
    assert!(!path.exists());
}

#[test]
fn an_import_leaves_no_mark_and_one_cut_short_is_cleared_away() {
    let _g = shared();
    let f = Fixture::new();
    let id = f.import(&f.make_src("take.wav", &[1, 2]));
    let staging = f.root().join("assets").join(".staging");
    assert_eq!(names_in(&staging), Vec::<String>::new());

    // A row that can't be written: the file is in the pool by then.
    f.db.execute_batch(
        "CREATE TRIGGER full BEFORE INSERT ON assets BEGIN SELECT RAISE(ABORT, 'full'); END",
    )
    .unwrap();
    let src = f.make_src("cut.wav", &[3, 4]);
    f.store
        .import_file(&src, AssetStore::DEFAULT_KIND)
        .unwrap_err();
    let pooled = AssetStore::sha256_of_file(Path::new(&src)).unwrap();
    let pooled = AssetStore::rel_path_for(&pooled, "wav").unwrap();
    let pooled = f.root().join(pooled);
    assert!(pooled.exists() && names_in(&staging).len() == 1);
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 1);
    assert!(!pooled.exists() && names_in(&staging).is_empty());
    assert!(f.resolve(&id).is_some());
}

fn fuse_tripped_at(f: &Fixture) -> Option<String> {
    f.db.query_opt(
        "SELECT value FROM sync_state WHERE \"key\" = ?",
        ["pool_fuse_at"],
        |r| r.get(0),
    )
    .unwrap()
}

// The fuse switched off as soon as the new library had one live row: the
// first take recorded into it, and the next sweep trashed every byte of the
// lost library (gone for good 30 days later).
#[test]
fn the_fuse_holds_the_lost_librarys_bytes_after_the_new_ones_first_take() {
    let _g = shared();
    // And still reclaims the new one's own leftovers.
    let f = Fixture::new();
    let old = hash_file(&f, 'a', "wav");
    fs::write(&old, [9, 9, 9]).unwrap();
    set_mtime_from_now(&old, -3_600_000);

    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 0); // boot 1: the fuse trips
    f.import(&f.make_src("new.wav", &[1, 2, 3])); // a take

    // A crash leftover of the new library: an import that never got its row.
    let leftover = hash_file(&f, 'b', "wav");
    fs::write(&leftover, [7]).unwrap();
    f.mark_import(&leftover);

    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 1); // boot 2
    assert!(old.exists(), "the lost library is kept");
    assert!(!leftover.exists());
}

#[test]
fn a_pool_holding_only_a_finder_file_or_a_cut_off_copy_is_no_lost_library() {
    let _g = shared();
    // Remembered once tripped, a fuse set off by these kept every file older
    // than the trip for good.
    let f = Fixture::new();
    f.make_src("assets/.DS_Store", &[]);
    let part = PathBuf::from(f.make_src("assets/.staging/x.part", &[]));

    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 1); // the cut-off copy
    assert!(!part.exists());
    assert_eq!(fuse_tripped_at(&f), None);
}

#[test]
fn a_library_its_user_emptied_still_reclaims_its_own_leftovers_however_old() {
    let _g = shared();
    // Only tombstoned rows: zero live ones, as after a lost database, but
    // these rows prove the files were this library's.
    let f = Fixture::new();
    let id = f.import(&f.make_src("gone.wav", &[4, 5, 6]));
    let path = PathBuf::from(f.resolve(&id).unwrap());
    f.tombstone(&id);
    set_mtime_from_now(&path, -3 * 24 * 3_600_000);

    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 1);
    assert!(!path.exists());
    assert_eq!(fuse_tripped_at(&f), None);
}

#[test]
fn a_tripped_fuse_still_lets_this_library_reclaim_its_own_leftovers_from_before_the_trip() {
    let _g = shared();
    let f = Fixture::new();
    let lost = hash_file(&f, 'a', "wav");
    fs::write(&lost, [9, 9, 9]).unwrap();
    set_mtime_from_now(&lost, -2 * 3_600_000);
    // This library's own import, tombstoned, its reclaim cut short.
    let id = f.import(&f.make_src("own.wav", &[1, 2]));
    let own = PathBuf::from(f.resolve(&id).unwrap());
    f.tombstone(&id);
    set_mtime_from_now(&own, -3_600_000);

    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 1);
    assert!(fuse_tripped_at(&f).is_some(), "by the lost file");
    assert!(!own.exists());
    assert!(lost.exists(), "the lost library is kept");
}

#[test]
fn a_gc_reclaimed_pool_file_lands_in_the_trash_and_is_recoverable() {
    let _g = shared();
    let f = Fixture::new();
    let id = f.import_let_go(&f.make_src("gone.wav", &[1, 2, 3]));
    let path = PathBuf::from(f.resolve(&id).unwrap());
    ack_journal(&f);

    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert!(!path.exists()); // gone from the pool...

    // ...and sitting in trash under `<epochMs>-<originalName>`, bytes
    // intact.
    let trashed = names_in(&f.store.trash_dir());
    assert_eq!(trashed.len(), 1);
    let base = path.file_name().unwrap().to_string_lossy().into_owned();
    assert!(trashed[0].ends_with(&base));
    assert_eq!(
        fs::read(f.store.trash_dir().join(&trashed[0])).unwrap(),
        [1, 2, 3]
    );
}

#[test]
fn prune_trash_removes_only_entries_older_than_the_retention() {
    let _g = shared();
    let f = Fixture::new();
    let trash = f.store.trash_dir();
    fs::create_dir_all(&trash).unwrap();
    let now = now_ms();
    let day = 24 * 3600 * 1000;

    let expired = trash.join(format!("{}-old.wav", now - 31 * day));
    let fresh = trash.join(format!("{now}-fresh.wav"));
    // No parseable epoch prefix: never aged out (don't delete undatable
    // bytes).
    let undated = trash.join("nostamp.wav");
    for p in [&expired, &fresh, &undated] {
        fs::write(p, [1]).unwrap();
    }
    // A swept staging TREE ages out as one entry, recursively.
    let expired_tree = trash.join(format!("{}-audio", now - 40 * day));
    let tree_file = expired_tree.join("p1").join("take.wav");
    fs::create_dir_all(tree_file.parent().unwrap()).unwrap();
    fs::write(&tree_file, [2]).unwrap();

    assert_eq!(
        f.store
            .prune_trash(AssetStore::DEFAULT_TRASH_RETENTION)
            .unwrap(),
        2
    );
    assert!(!expired.exists());
    assert!(!expired_tree.exists());
    assert!(fresh.exists());
    assert!(undated.exists());
}

/// Moves [id]'s pool file to the trash as the entry [name]d by its own name:
/// where it was, and where it is.
fn throw_away(f: &Fixture, id: &str, name: impl Fn(&str) -> String) -> (PathBuf, PathBuf) {
    let pooled = PathBuf::from(f.resolve(id).unwrap());
    let entry = name(&pooled.file_name().unwrap().to_string_lossy());
    let entry = f.store.trash_dir().join(entry);
    fs::create_dir_all(f.store.trash_dir()).unwrap();
    fs::rename(&pooled, &entry).unwrap();
    (pooled, entry)
}

fn prune(f: &Fixture) -> usize {
    let retention = AssetStore::DEFAULT_TRASH_RETENTION;
    f.store.prune_trash(retention).unwrap()
}

const DAY: i64 = 24 * 3600 * 1000;

// A library restored from a backup names takes thrown away since the backup:
// they were silent, and the trash was emptied of their audio all the same.
#[test]
fn a_trashed_file_that_the_library_names_again_goes_back_to_its_place() {
    let _g = shared();
    let long_ago = now_ms() - 31 * DAY;
    for (prefix, expired) in [
        (format!("{long_ago}-"), true),
        (format!("{long_ago}-1-"), true),
        (format!("{}-", now_ms()), false),
    ] {
        let f = Fixture::new();
        let id = f.import(&f.make_src("take.wav", &[1, 2, 3]));
        let (pooled, entry) = throw_away(&f, &id, |file| format!("{prefix}{file}"));
        fs::remove_dir(pooled.parent().unwrap()).unwrap();
        assert_eq!(prune(&f), 0);
        assert_eq!(fs::read(&pooled).unwrap(), [1, 2, 3], "{prefix}");
        assert!(!entry.exists());
        // A copy of what the library has ages out as ever.
        fs::copy(&pooled, &entry).unwrap();
        assert_eq!(prune(&f), usize::from(expired));
        assert_eq!(entry.exists(), !expired);
        assert!(pooled.exists());
    }
}

#[test]
fn a_trashed_file_is_kept_for_a_live_asset_that_has_no_bytes_here() {
    let _g = shared();
    let f = Fixture::new();
    let id = f.import(&f.make_src("take.wav", &[1, 2, 3]));
    let (_, entry) = throw_away(&f, &id, |file| format!("1000-{file}"));
    // As one another device imported.
    f.db.execute("UPDATE assets SET local_rel_path = NULL", [])
        .unwrap();
    assert_eq!(prune(&f), 0);
    assert!(entry.exists());
    f.tombstone(&id);
    assert_eq!(prune(&f), 1);
    assert!(!entry.exists());
}

// What a lost library threw away was deleted by the new one, which can't
// tell whether that library was right.
#[test]
fn the_trash_of_a_lost_library_is_kept() {
    let _g = shared();
    let f = Fixture::new();
    let own = f.import(&f.make_src("own.wav", &[1, 2]));
    let (_, own_entry) = throw_away(&f, &own, |file| format!("{}-{file}", now_ms() - 50 * DAY));
    f.tombstone(&own);
    let entry = |days: i64| {
        f.store
            .trash_dir()
            .join(format!("{}-take.wav", now_ms() - days * DAY))
    };
    let (before, after) = (entry(41), entry(39));
    fs::write(&before, [3]).unwrap();
    fs::write(&after, [4]).unwrap();
    let lost = hash_file(&f, 'a', "wav");
    fs::write(&lost, [9]).unwrap();
    assert_eq!(f.store.sweep_orphan_pool_files().unwrap(), 0); // the fuse trips
    let tripped = (now_ms() - 40 * DAY).to_string();
    f.db.execute(
        "UPDATE sync_state SET value = ? WHERE \"key\" = 'pool_fuse_at'",
        [tripped],
    )
    .unwrap();

    // What the end of a hold dates anew is not what stays for good.
    let copies = tempfile::tempdir().unwrap();
    for entry in [&own_entry, &after] {
        let copy = copies.path().join(entry.file_name().unwrap());
        fs::copy(entry, copy).unwrap();
    }
    f.store.keep_trash_longer().unwrap();
    assert!(before.exists());
    assert!(!after.exists() && !own_entry.exists());
    assert_eq!(prune(&f), 0);
    for copy in fs::read_dir(copies.path()).unwrap() {
        let copy = copy.unwrap();
        fs::copy(copy.path(), f.store.trash_dir().join(copy.file_name())).unwrap();
    }

    assert_eq!(prune(&f), 2);
    assert!(before.exists());
    assert!(!after.exists() && !own_entry.exists());
}

#[test]
fn asset_ref_columns_covers_every_schema_column_referencing_assets() {
    let _g = shared();
    // Derive the asset-referencing columns STRUCTURALLY from the live schema:
    // every foreign key into assets. If a new column referencing assets ever
    // ships without being added to ASSET_REF_COLUMNS, the GC would treat its
    // assets as unreferenced and reclaim their bytes — fail here instead.
    let f = Fixture::new();
    let mut from_schema = HashSet::new();
    for table in ALL_TABLES {
        let fks =
            f.db.query(&format!("PRAGMA foreign_key_list({table})"), [], |r| {
                Ok((r.get::<_, String>("table")?, r.get::<_, String>("from")?))
            })
            .unwrap();
        for (target, from) in fks {
            if target == "assets" {
                from_schema.insert(format!("{table}.{from}"));
            }
        }
    }
    assert!(!from_schema.is_empty()); // the derivation itself must keep working
    let declared: HashSet<String> = AssetStore::ASSET_REF_COLUMNS
        .iter()
        .map(|r| format!("{}.{}", r.table, r.column))
        .collect();
    assert_eq!(
        declared, from_schema,
        "ASSET_REF_COLUMNS must list exactly the schema columns that \
         reference assets: a missing one makes the GC delete live bytes; a \
         stale one breaks the sweep query."
    );
}

#[test]
fn sweep_deletes_every_pooled_file_for_a_hash() {
    let _g = shared();
    // Same bytes, two extensions.
    let f = Fixture::new();
    let id = f.import_let_go(&f.make_src("dup.wav", &[7, 7, 7]));
    let wav = f.resolve(&id).unwrap();
    // Simulate identical bytes pooled under a different extension by another
    // device (same hash, `<hash>.wav` AND `<hash>.mp3`).
    let mp3 = format!("{}.mp3", wav.strip_suffix(".wav").unwrap());
    fs::copy(&wav, &mp3).unwrap();
    assert!(Path::new(&mp3).exists());
    ack_journal(&f);
    // The asset is unreferenced -> sweep tombstones it and deletes ALL files
    // for the hash, not just the current row's `.wav`.
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert!(!Path::new(&wav).exists());
    assert!(!Path::new(&mp3).exists());
}

#[test]
fn a_referenced_asset_survives_sweep_then_is_collectable_once_unused() {
    let _g = shared();
    // Dart saved a practice with one vocal take through the repository; its
    // rows are written here as that save writes them.
    let f = Fixture::new();
    let stamp = |seed: &str| {
        let s = f.writer.stamp();
        (pad_id(seed), s)
    };
    let (practice_id, s) = stamp("P");
    f.db.insert(&PracticeRow {
        id: practice_id.clone(),
        title: "S".to_string(),
        created_at: s.at(),
        updated_at: s.at(),
        hlc_wall: s.hlc.wall_ms,
        hlc_ctr: s.hlc.counter,
        hlc_node: s.hlc.node.clone(),
        hlc_packed: s.hlc.packed(),
        ..Default::default()
    })
    .unwrap();
    let (track_id, s) = stamp("T");
    f.db.insert(&TrackRow {
        id: track_id.clone(),
        practice_id: practice_id.clone(),
        kind: "vocal".to_string(),
        display_name: "Take".to_string(),
        created_at: s.at(),
        updated_at: s.at(),
        hlc_wall: s.hlc.wall_ms,
        hlc_ctr: s.hlc.counter,
        hlc_node: s.hlc.node.clone(),
        hlc_packed: s.hlc.packed(),
        ..Default::default()
    })
    .unwrap();
    let clip_asset = f
        .store
        .resolve_or_import(
            &f.make_src("take.wav", &[9, 9, 9]),
            AssetStore::DEFAULT_KIND,
        )
        .unwrap();
    let (clip_id, s) = stamp("C");
    f.db.insert(&ClipRow {
        id: clip_id.clone(),
        track_id,
        asset_id: clip_asset.clone(),
        duration_ms: 1000,
        created_at: s.at(),
        updated_at: s.at(),
        hlc_wall: s.hlc.wall_ms,
        hlc_ctr: s.hlc.counter,
        hlc_node: s.hlc.node.clone(),
        hlc_packed: s.hlc.packed(),
        ..Default::default()
    })
    .unwrap();

    // One referenced asset + one standalone unreferenced asset.
    f.import_let_go(&f.make_src("orphan.wav", &[4, 4]));
    assert_eq!(f.assets().len(), 2);
    ack_journal(&f);

    // Sweep removes only the orphan; the clip's asset survives.
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    let live = f.live_assets();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].id, clip_asset);

    // Drop the clip (the save that removes the take tombstones its row) ->
    // its asset is now unreferenced -> a later sweep (past the age grace
    // window) reclaims it.
    let s = f.writer.stamp();
    f.db.execute(
        "UPDATE clips SET deleted_at = ?, updated_at = ?, hlc_packed = ? WHERE id = ?",
        rusqlite::params![s.at(), s.at(), s.hlc.packed(), clip_id],
    )
    .unwrap();
    ack_journal(&f);
    assert_eq!(f.store.sweep_unreferenced(ZERO).unwrap(), 1);
    assert!(f.live_assets().is_empty());
}

// Pool content verification.

/// The pooled files whose content changed.
fn corrupt(f: &Fixture) -> Vec<String> {
    f.store.verify_pool_integrity().unwrap().corrupt
}

/// A live practice that names the asset [id].
fn use_asset(f: &Fixture, id: &str) {
    let stamp = f.writer.stamp();
    let practice = PracticeRow {
        id: new_id(),
        separation_asset_id: Some(id.to_string()),
        created_at: stamp.at(),
        updated_at: stamp.at(),
        hlc_packed: stamp.hlc.packed(),
        ..Default::default()
    };
    f.db.insert(&practice).unwrap();
}

// It looked at the files there are alone: a take whose file was taken away
// was in a library that "looks consistent".
#[test]
fn an_asset_in_use_whose_file_is_not_there_is_told() {
    let _g = shared();
    let f = Fixture::new();
    let import = |name: &str, bytes: &[u8]| f.import(&f.make_src(name, bytes));
    let [kept, gone, never_here, changed] =
        [("a", 1), ("b", 2), ("c", 3), ("d", 4)].map(|(name, byte)| {
            let id = import(&format!("{name}.wav"), &[byte, byte]);
            use_asset(&f, &id);
            id
        });
    let file = |id: &str| PathBuf::from(f.resolve(id).unwrap());
    // Of nothing in use, and of something deleted.
    let unused = import("e.wav", &[5, 5]);
    fs::remove_file(file(&unused)).unwrap();
    let deleted = f.import_let_go(&f.make_src("f.wav", &[6, 6]));
    fs::remove_file(file(&deleted)).unwrap();
    let check = f.store.verify_pool_integrity().unwrap();
    assert_eq!(check, Default::default(), "all is as it should be");

    // With its folder, or without.
    fs::remove_dir_all(file(&gone).parent().unwrap()).unwrap();
    // As a row that came from another device is until its file has.
    fs::remove_file(file(&never_here)).unwrap();
    let nowhere = "UPDATE assets SET local_rel_path = NULL WHERE id = ?";
    f.db.execute(nowhere, [&never_here]).unwrap();
    fs::write(file(&changed), [4, 5]).unwrap();
    let check = f.store.verify_pool_integrity().unwrap();
    assert_eq!(check.missing, HashSet::from([gone, never_here]));
    assert_eq!(check.damaged, HashSet::from([changed]));
    assert_eq!(check.corrupt.len(), 1);
    assert_eq!(check.unread, None);
    assert!(file(&kept).exists());
}

// Nobody knows of a file on a disk that isn't there whether it is.
#[test]
#[cfg(unix)]
fn a_file_that_can_not_be_looked_at_is_not_told_as_missing() {
    use std::os::unix::fs::symlink;
    let _g = shared();
    let f = Fixture::new();
    let [away, gone, changed] = [("a", 1), ("b", 2), ("c", 3)].map(|(name, byte)| {
        let id = f.import(&f.make_src(&format!("{name}.wav"), &[byte, byte]));
        use_asset(&f, &id);
        id
    });
    let file = |id: &str| PathBuf::from(f.resolve(id).unwrap());
    let shard = file(&away).parent().unwrap().to_path_buf();
    fs::remove_dir_all(&shard).unwrap();
    symlink(f.root().join("no-such-disk"), &shard).unwrap();
    fs::remove_file(file(&gone)).unwrap();
    fs::write(file(&changed), [3, 4]).unwrap();
    let check = f.store.verify_pool_integrity().unwrap();
    assert!(check.unread.is_some());
    assert_eq!(
        check.unreadable,
        HashSet::from([away]),
        "nor is it kept back"
    );
    // What is known of the others is told all the same.
    assert_eq!(check.missing, HashSet::from([gone]));
    assert_eq!(check.damaged, HashSet::from([changed]));
}

// It was told as a file that could not be read, which says less than one
// missing file does.
#[test]
fn the_folder_of_all_the_files_missing_is_told_as_that() {
    let _g = shared();
    let f = Fixture::new();
    let pool = f.root().join("assets");
    let _ = fs::remove_dir_all(&pool);
    let nothing_wrong = PoolCheck::default();
    let check = || f.store.verify_pool_integrity().unwrap();
    assert_eq!(check(), nothing_wrong, "it was never there");

    let id = f.import(&f.make_src("a.wav", &[1, 2]));
    fs::remove_dir_all(&pool).unwrap();
    assert_eq!(check(), nothing_wrong, "nothing in use was in it");
    use_asset(&f, &id);
    // Nor is what never was here told beside it.
    let never_here = f.import(&f.make_src("b.wav", &[3, 4]));
    use_asset(&f, &never_here);
    let nowhere = "UPDATE assets SET local_rel_path = NULL WHERE id = ?";
    f.db.execute(nowhere, [&never_here]).unwrap();
    fs::remove_dir_all(&pool).unwrap();
    let folder_missing = PoolCheck {
        folder_missing: true,
        ..PoolCheck::default()
    };
    assert_eq!(check(), folder_missing);
    fs::write(&pool, "in its place").unwrap();
    assert_eq!(check(), folder_missing);
    #[cfg(unix)]
    {
        fs::remove_file(&pool).unwrap();
        std::os::unix::fs::symlink(f.root().join("no-such-disk"), &pool).unwrap();
        assert_eq!(check(), folder_missing, "a link to a disk that is away");
    }
    // Empty, it says of each file that it is missing.
    let _ = fs::remove_file(&pool);
    fs::create_dir(&pool).unwrap();
    let missing = HashSet::from([id, never_here]);
    let each = PoolCheck {
        missing,
        ..PoolCheck::default()
    };
    assert_eq!(check(), each);
}

// Without leave to read it, a file was passed over as if all were well.
#[test]
#[cfg(unix)]
fn a_file_or_folder_that_can_not_be_read_is_told() {
    use std::os::unix::fs::PermissionsExt;
    let _g = shared();
    let f = Fixture::new();
    let id = f.import(&f.make_src("a.wav", &[1, 2]));
    use_asset(&f, &id);
    let file = PathBuf::from(f.resolve(&id).unwrap());
    for shut in [file.as_path(), file.parent().unwrap()] {
        let before = fs::metadata(shut).unwrap().permissions();
        fs::set_permissions(shut, fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads it all the same.
        let shuts = fs::read(&file).is_err();
        let check = f.store.verify_pool_integrity().unwrap();
        fs::set_permissions(shut, before).unwrap();
        assert_eq!(check.unread.is_some(), shuts);
        assert_eq!(check.unreadable.contains(&id), shuts);
        assert_eq!(check.unreadable.len(), usize::from(shuts));
        assert!(check.missing.is_empty() && check.corrupt.is_empty());
    }
}

// One that is named had the others passed over.
#[test]
#[cfg(unix)]
fn what_else_can_not_be_read_is_told_beside_the_files_in_use() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let _g = shared();
    let f = Fixture::new();
    let [used, unused] = [("a", 1), ("b", 2)].map(|(name, byte)| {
        let id = f.import(&f.make_src(&format!("{name}.wav"), &[byte, byte]));
        (PathBuf::from(f.resolve(&id).unwrap()), id)
    });
    use_asset(&f, &used.1);
    let check = || f.store.verify_pool_integrity().unwrap();
    assert_eq!(check(), PoolCheck::default());
    let folder = |of: &(PathBuf, String)| of.0.parent().unwrap().to_path_buf();
    let named = HashSet::from([used.1.clone()]);

    // Behind a link to a disk that isn't there: the one in use, then both.
    let away = |of: &(PathBuf, String)| {
        fs::rename(folder(of), f.root().join(&of.1)).unwrap();
        symlink(f.root().join("no-such-disk"), folder(of)).unwrap();
    };
    let back = |of: &(PathBuf, String)| {
        fs::remove_file(folder(of)).unwrap();
        fs::rename(f.root().join(&of.1), folder(of)).unwrap();
    };
    away(&used);
    assert_eq!(
        (check().unreadable, check().unnamed),
        (named.clone(), false)
    );
    away(&unused);
    assert_eq!((check().unreadable, check().unnamed), (named.clone(), true));
    back(&used);
    assert_eq!(
        (check().unreadable, check().unnamed),
        (HashSet::new(), true)
    );
    back(&unused);
    assert_eq!(check(), PoolCheck::default());

    // Without leave to read them, or to open their folders. What is in one of
    // those is known by its row, or not at all.
    let shut = |paths: &[&Path], mode| {
        for path in paths {
            fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    let nobodys = f.root().join("assets/zz");
    fs::create_dir(&nobodys).unwrap();
    shut(&[&used.0], 0o000);
    let reads_all = fs::read(&used.0).is_ok();
    shut(&[&used.0], 0o644);
    if reads_all {
        return; // As root does.
    }
    let (used_in, unused_in) = (folder(&used), folder(&unused));
    for (paths, unnamed) in [
        (vec![used.0.as_path()], false),
        (vec![used.0.as_path(), unused.0.as_path()], true),
        (vec![used_in.as_path()], false),
        (vec![used_in.as_path(), unused_in.as_path()], true),
        (vec![used.0.as_path(), nobodys.as_path()], true),
        (vec![used.0.as_path(), unused_in.parent().unwrap()], true),
    ] {
        shut(&paths, 0o000);
        let found = check();
        shut(&paths, 0o755);
        assert_eq!(
            (found.unreadable, found.unnamed),
            (named.clone(), unnamed),
            "{paths:?}"
        );
        assert!(found.unread.is_some());
    }
    // It can be opened by its name, but not found by listing.
    shut(&[&used_in], 0o311);
    let found = check();
    shut(&[&used_in], 0o755);
    assert_eq!((found.unreadable, found.unnamed), (HashSet::new(), true));
}

#[test]
fn a_pooled_file_whose_bytes_changed_under_its_content_address_is_reported_and_left_alone() {
    let _g = shared();
    let f = Fixture::new();
    let id = f.import(&f.make_src("take.wav", &[1, 2, 3]));
    let pooled = f.resolve(&id).unwrap();
    assert!(corrupt(&f).is_empty());

    // Same length, different bytes: exactly what the import path's length
    // check cannot see (and what it would never create — this is rot or an
    // outside edit), so the content check has to be the one that finds it.
    fs::write(&pooled, [1, 2, 4]).unwrap();

    assert_eq!(corrupt(&f), std::slice::from_ref(&pooled));
    // Reported, never touched: it is still the user's recording.
    assert!(Path::new(&pooled).exists());
    assert_eq!(fs::read(&pooled).unwrap(), [1, 2, 4]);
}

#[test]
fn a_truncated_pool_file_is_caught_by_the_import_path_before_verification_is_needed() {
    let _g = shared();
    let f = Fixture::new();
    let src = f.make_src("take.wav", &[1, 2, 3]);
    let id = f.import(&src);
    let pooled = f.resolve(&id).unwrap();
    fs::write(&pooled, [1, 2]).unwrap(); // crash leftover

    // Re-importing the same source replaces the short file with the fresh,
    // verified bytes (the length guard's actual job).
    assert_eq!(f.import(&src), id);
    assert_eq!(fs::read(&pooled).unwrap(), [1, 2, 3]);
    assert!(corrupt(&f).is_empty());
}

#[test]
fn an_in_flight_part_copy_is_not_mistaken_for_a_damaged_pool_file() {
    let _g = shared();
    let f = Fixture::new();
    f.make_src("assets/.staging/ABC.part", &[9, 9]);
    assert!(corrupt(&f).is_empty());
}
