//! Replays the sweep vectors the Lean model computed
//! (`verification/vectors/sweep.json`, theorems in
//! `verification/VocaraVerify/Sweep.lean`) through the real sweeps of the
//! asset store, so the proofs are about this code: no audio leaves the pool
//! while something wants it, whatever another writer does between the sweep's
//! look and its deletion, and the next sweep finishes one cut short.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::params;
use serde_json::{json, Value};
use vocara_store::db::library_check::LibraryCheck;
use vocara_store::db::{AppDatabase, AssetStore};
use vocara_store::error::Result;
use vocara_store::sync::hlc::{Hlc, HlcClock};
use vocara_store::sync::quarantine_store::{QuarantineEntry, QuarantineStore};
use vocara_store::sync::sync_state_store::SyncStateStore;
use vocara_store::sync::sync_writer::SyncWriter;

fn vectors() -> Vec<Value> {
    let path = format!(
        "{}/../../verification/vectors/sweep.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).expect("sweep.json")
}

fn node() -> String {
    format!("{:0<26}", "NODE")
}

fn id(n: &Value) -> String {
    format!("{:0>26}", n.as_i64().unwrap())
}

/// The content hash that stands for the model's content [n].
fn hash(n: i64) -> String {
    n.to_string().repeat(64)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct Case {
    root: tempfile::TempDir,
    db: Arc<AppDatabase>,
    store: AssetStore,
    /// The model's 0.
    now: i64,
}

impl Case {
    fn new() -> Case {
        let root = tempfile::tempdir().unwrap();
        let db = Arc::new(AppDatabase::open_in_memory().unwrap());
        let writer = Arc::new(SyncWriter::new(db.clone(), Arc::new(HlcClock::new(node()))));
        let store = AssetStore::new(db.clone(), root.path().to_path_buf(), writer);
        // As damage leaves it, a row can name an asset there isn't.
        db.execute_batch(
            "PRAGMA foreign_keys = OFF; \
             INSERT INTO practices (id, created_at, updated_at, hlc_wall, hlc_ctr, hlc_node, \
             hlc_packed) VALUES ('song', 1, 1, 1, 0, '', ''); \
             INSERT INTO tracks (id, practice_id, kind, created_at, updated_at, hlc_wall, hlc_ctr, \
             hlc_node, hlc_packed) VALUES ('take', 'song', 'vocal', 1, 1, 1, 0, '', ''); \
             INSERT INTO techniques (id, created_at, updated_at, hlc_wall, hlc_ctr, hlc_node, \
             hlc_packed) VALUES ('technique', 1, 1, 1, 0, '', '');",
        )
        .unwrap();
        Case {
            root,
            db,
            store,
            now: now_ms(),
        }
    }

    fn at(&self, t: &Value) -> Option<i64> {
        t.as_i64().map(|t| self.now + t)
    }

    /// Makes the library [lib], whatever it was.
    fn write(&self, lib: &Value) {
        self.db
            .execute_batch(
                "DELETE FROM clips; DELETE FROM technique_media; DELETE FROM assets; \
                 DELETE FROM practices WHERE id <> 'song'; DELETE FROM oplog; \
                 DELETE FROM sync_state; DELETE FROM sync_quarantine;",
            )
            .unwrap();
        for a in lib["assets"].as_array().unwrap() {
            let (id, wall) = (id(&a[0]), self.at(&a[8]).unwrap());
            let stamp = Hlc::new(wall, 0, node()).packed();
            let state = |synced: &Value| match synced.as_bool().unwrap() {
                true => "synced",
                false => "localOnly",
            };
            self.db
                .execute(
                    "INSERT INTO assets (id, content_hash, byte_size, ext, kind, local_rel_path, \
                     created_at, updated_at, deleted_at, record_sync_state, bytes_sync_state, \
                     hlc_wall, hlc_ctr, hlc_node, hlc_packed) \
                     VALUES (?, ?, 1, 'wav', 'audio', ?, ?, ?, ?, ?, ?, ?, 0, ?, ?)",
                    params![
                        id,
                        hash(a[1].as_i64().unwrap()),
                        "a.wav",
                        self.at(&a[2]),
                        self.at(&a[3]),
                        self.at(&a[4]),
                        state(&a[5]),
                        state(&a[6]),
                        wall,
                        node(),
                        stamp
                    ],
                )
                .unwrap();
            if a[7].as_bool().unwrap() {
                self.db
                    .execute(
                        "INSERT INTO oplog (entity_table, entity_id, op, hlc_packed, \
                         payload_hash, created_at) VALUES ('assets', ?, 'insert', ?, '', 1)",
                        params![id, stamp],
                    )
                    .unwrap();
            }
        }
        for (n, row) in lib["rows"].as_array().unwrap().iter().enumerate() {
            // Each of the three kinds of row that name an asset.
            let into = [
                "practices (separation_asset_id, id, created_at, updated_at, deleted_at, \
                 hlc_wall, hlc_ctr, hlc_node, hlc_packed) \
                 VALUES (?1, ?2, ?3, ?3, ?4, 1, 0, '', '')",
                "clips (track_id, asset_id, id, created_at, updated_at, deleted_at, \
                 hlc_wall, hlc_ctr, hlc_node, hlc_packed) \
                 VALUES ('take', ?1, ?2, ?3, ?3, ?4, 1, 0, '', '')",
                "technique_media (technique_id, asset_id, id, created_at, updated_at, deleted_at, \
                 hlc_wall, hlc_ctr, hlc_node, hlc_packed) \
                 VALUES ('technique', ?1, ?2, ?3, ?3, ?4, 1, 0, '', '')",
            ][n % 3];
            let values = params![
                id(&row[0]),
                format!("row {n}"),
                self.at(&row[1]),
                self.at(&row[2])
            ];
            self.db
                .execute(&format!("INSERT INTO {into}"), values)
                .unwrap();
        }
        for (n, asset) in lib["parked"].as_array().unwrap().iter().enumerate() {
            let clip = format!("parked {n}");
            let payload = json!({"fields": {"id": clip, "asset_id": id(asset)}}).to_string();
            QuarantineStore::new(self.db.clone())
                .put(&QuarantineEntry {
                    table: "clips",
                    id: &clip,
                    hlc_packed: "z",
                    schema_v: 1,
                    payload: &payload,
                    reason: "apply-failed",
                    quarantined_at: self.now,
                })
                .unwrap();
        }
        if lib["transport"].as_bool().unwrap() {
            let state = SyncStateStore::new(self.db.clone());
            state.mark_transport_seen().unwrap();
        }
    }

    /// Where the model's file [name] is in the pool.
    fn path(&self, name: i64) -> PathBuf {
        let pool = self.root.path().join("assets");
        let audio = |name: i64| {
            let ext = ["wav", "mp3"][(name % 10) as usize];
            format!("{}.{ext}", hash(name / 10))
        };
        match name {
            2000.. => pool.join(".staging/cut-off.part"),
            1000.. => pool.join(format!(".staging/importing-{}", audio(name - 1000))),
            _ => {
                let of = hash(name / 10);
                pool.join(&of[..2]).join(&of[2..4]).join(audio(name))
            }
        }
    }

    /// Those of [files] that are in the pool.
    fn pool(&self, files: &[i64]) -> Vec<i64> {
        let there = files.iter().filter(|name| self.path(**name).exists());
        there.copied().collect()
    }

    /// How many entries the trash has.
    fn trash(&self) -> usize {
        fs::read_dir(self.store.trash_dir()).map_or(0, Iterator::count)
    }
}

fn put(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, []).unwrap();
}

fn numbers(v: &Value) -> Vec<i64> {
    let all = v.as_array().unwrap().iter();
    all.map(|n| n.as_i64().unwrap()).collect()
}

/// A sweep's outcome, `None` when it refused.
fn count(swept: Result<usize>) -> Option<u64> {
    swept.ok().map(|n| n as u64)
}

#[test]
fn the_sweeps_match_the_verified_model() {
    let cases = vectors();
    assert!(cases.len() >= 300);
    let mut reached = BTreeSet::new();
    for case in cases {
        let library = Case::new();
        library.write(&case["scan"]);
        let files: Vec<i64> = case["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f[0].as_i64().unwrap())
            .collect();
        for name in &files {
            put(&library.path(*name));
        }
        let folder = library.root.path().to_path_buf();
        let check = || match case["asked"].as_bool().unwrap() {
            true => LibraryCheck::for_a_repair(&library.db, &folder),
            false => LibraryCheck::new(&library.db),
        };

        // The other writer comes between the look and the deletion.
        let mut written = false;
        let mut meanwhile = |_: &str| {
            if !std::mem::replace(&mut written, true) && !case["meanwhile"].is_null() {
                library.write(&case["meanwhile"]);
            }
        };
        let min_age = Duration::from_millis(case["min_age"].as_u64().unwrap());
        let swept = library
            .store
            .sweep_unreferenced_in(&check(), min_age, Some(&mut meanwhile));
        assert_eq!(count(swept), case["swept"].as_u64(), "{case}");
        // Nothing to delete: it came after the look all the same.
        meanwhile("");
        let deleted = library.db.query(
            "SELECT id FROM assets WHERE deleted_at IS NOT NULL ORDER BY id",
            [],
            |r| r.get::<_, String>(0),
        );
        let expected: Vec<String> = case["deleted"].as_array().unwrap().iter().map(id).collect();
        assert_eq!(deleted.unwrap(), expected, "{case}");
        let pool = library.pool(&files);
        assert_eq!(pool, numbers(&case["pool"]), "{case}");
        // Whatever is not there is in the trash.
        assert_eq!(library.trash(), files.len() - pool.len(), "{case}");

        // Cut short before it moved them all: the others are still there.
        let moved: Vec<i64> = files
            .iter()
            .filter(|f| !pool.contains(f))
            .copied()
            .collect();
        for name in numbers(&case["cut"]) {
            if moved.contains(&name) {
                put(&library.path(name));
                reached.insert("cut short");
            }
        }
        assert_eq!(library.pool(&files), numbers(&case["cut"]), "{case}");
        let orphans = library.store.sweep_orphan_pool_files_in(&check());
        assert_eq!(orphans.is_err(), case["orphans"].is_null(), "{case}");
        assert_eq!(library.pool(&files), numbers(&case["after_cut"]), "{case}");

        // And after the whole sweep.
        for name in &files {
            let _ = fs::remove_file(library.path(*name));
        }
        pool.iter().for_each(|name| put(&library.path(*name)));
        let trash = library.trash();
        let orphans = count(library.store.sweep_orphan_pool_files_in(&check()));
        assert_eq!(orphans, case["orphans"].as_u64(), "{case}");
        assert_eq!(library.pool(&files), numbers(&case["last"]), "{case}");
        assert_eq!(
            library.trash() - trash,
            orphans.unwrap_or(0) as usize,
            "{case}"
        );

        // The vectors reach every rule.
        for (rule, met) in [
            ("refused", case["swept"].is_null()),
            ("swept", case["swept"].as_u64() > Some(0)),
            ("a write in between", !case["meanwhile"].is_null()),
            ("a repair", case["asked"].as_bool().unwrap()),
            (
                "audio kept",
                case["swept"].as_u64() > Some(0) && moved.is_empty(),
            ),
            ("leftovers", orphans > Some(0)),
        ] {
            if met {
                reached.insert(rule);
            }
        }
    }
    assert_eq!(reached.len(), 7, "{reached:?}");
}
