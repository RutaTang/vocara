//! Replays the vectors of the library's upgrade that the Lean model computed
//! (`verification/vectors/replace_library.json`, theorems in
//! `verification/VocaraVerify/Replace.lean`) through the real `SafeMigrator`,
//! so the proofs are about this code: its steps come in the model's order,
//! and a launch that is ended at any of its calls to the file system is
//! followed by one that has a whole library. Every folder is a real one, and
//! every library in it a real database.

use std::collections::BTreeMap;
use std::fs;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use serde_json::Value;
use vocara_store::db::durable_fs::DurableFs;
use vocara_store::db::safe_migrator::{MigrationStep, SafeMigrator};
use vocara_store::error::{Error, Result};

const LIVE: &str = "vocara.db";

fn vectors(what: &str) -> Vec<Value> {
    let path = format!(
        "{}/../../verification/vectors/replace_library.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let all: Value = serde_json::from_str(&text).expect("replace_library.json");
    all[what].as_array().unwrap().clone()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn texts(v: &Value) -> Vec<&str> {
    v.as_array().unwrap().iter().map(text).collect()
}

/// A library of [version] with one song in it.
fn library(version: i64) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("made.db");
    let db = Connection::open(&path).unwrap();
    db.execute_batch(&format!(
        "CREATE TABLE songs (title TEXT); INSERT INTO songs VALUES ('keep me'); \
         PRAGMA user_version = {version}"
    ))
    .unwrap();
    drop(db);
    fs::read(path).unwrap()
}

struct Bodies {
    old: Vec<u8>,
    new: Vec<u8>,
}

impl Bodies {
    fn make() -> Bodies {
        Bodies {
            old: library(1),
            new: library(2),
        }
    }

    /// Puts the folder that the model writes as [code] into [dir].
    fn lay(&self, dir: &Path, code: &str) {
        let c: Vec<char> = code.chars().collect();
        for (body, name) in c
            .iter()
            .zip([LIVE, SafeMigrator::COPY_NAME, SafeMigrator::BAK_NAME])
        {
            let bytes = match body {
                '-' => continue,
                'o' => &self.old,
                'n' => &self.new,
                'p' => &b"from an earlier upgrade".to_vec(),
                't' => &self.new[..self.new.len() / 2].to_vec(),
                other => panic!("{other}"),
            };
            fs::write(dir.join(name), bytes).unwrap();
        }
        let state = match c[3] {
            '-' => return,
            'c' => "copying",
            'm' => "migrating",
            'f' => "failed",
            's' => "swapping",
            'd' => "done",
            't' => "",
            other => panic!("{other}"),
        };
        let marker = if state.is_empty() {
            String::new()
        } else {
            format!("{{\"state\":\"{state}\",\"to\":2}}")
        };
        fs::write(dir.join(SafeMigrator::MARKER_NAME), marker).unwrap();
    }
}

/// The version of a whole library, `None` of anything else.
fn version(path: &Path) -> Option<i64> {
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let songs: i64 = db
        .query_row("SELECT count(*) FROM songs", [], |r| r.get(0))
        .ok()?;
    let whole: String = db
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .ok()?;
    if songs != 1 || whole != "ok" {
        return None;
    }
    db.pragma_query_value(None, "user_version", |r| r.get(0))
        .ok()
}

/// How the model writes the folder [dir].
fn code(dir: &Path) -> String {
    let body = |name: &str| {
        let path = dir.join(name);
        if !path.is_file() {
            return '-';
        }
        match version(&path) {
            // The copy before its upgrade is of no use yet.
            Some(1) if name != SafeMigrator::COPY_NAME => 'o',
            Some(2) => 'n',
            _ if fs::read(&path)
                .unwrap()
                .starts_with(b"from an earlier upgrade") =>
            {
                'p'
            }
            _ => 't',
        }
    };
    let marker = match fs::read_to_string(dir.join(SafeMigrator::MARKER_NAME)) {
        Err(_) => '-',
        Ok(text) => {
            let state = text
                .strip_prefix("{\"state\":\"")
                .and_then(|t| t.strip_suffix("\",\"to\":2}"));
            match state {
                Some("copying") => 'c',
                Some("migrating") => 'm',
                Some("failed") => 'f',
                Some("swapping") => 's',
                Some("done") => 'd',
                _ => 't',
            }
        }
    };
    [
        body(LIVE),
        body(SafeMigrator::COPY_NAME),
        body(SafeMigrator::BAK_NAME),
        marker,
    ]
    .iter()
    .collect()
}

/// A drive that notes each call with the folder as it is then, and ends the
/// program at the call [stop].
struct Drive {
    dir: PathBuf,
    flushes: bool,
    stop: Option<usize>,
    calls: Mutex<Vec<String>>,
}

struct Killed;

impl Drive {
    fn note(&self, call: &str) {
        let mut calls = self.calls.lock().unwrap();
        calls.push(format!("{call} {}", code(&self.dir)));
        let kill = self.stop == Some(calls.len() - 1);
        drop(calls);
        if kill {
            resume_unwind(Box::new(Killed));
        }
    }
}

impl DurableFs for Drive {
    fn fsync_file(&self, path: &Path) -> std::io::Result<()> {
        let marker = path.ends_with(SafeMigrator::MARKER_NAME);
        assert!(marker || path.ends_with(SafeMigrator::COPY_NAME));
        self.note(if marker { "marker" } else { "copy" });
        Ok(())
    }

    fn fsync_dir(&self, path: &Path) {
        assert_eq!(path, self.dir);
        self.note("folder");
    }

    fn try_fsync_dir(&self, path: &Path) -> std::io::Result<()> {
        assert_eq!(path, self.dir);
        self.note("try");
        if self.flushes {
            Ok(())
        } else {
            Err(std::io::Error::other("the drive failed"))
        }
    }

    fn atomic_rename(&self, src: &Path, dest: &Path) -> std::io::Result<()> {
        self.note("rename");
        fs::rename(src, dest)
    }
}

/// Runs [program] on [dir] with a drive that [flushes] or not, and ends it at
/// the call [stop], if any. The calls it made.
fn run(
    dir: &Path,
    flushes: bool,
    stop: Option<usize>,
    program: impl FnOnce(&SafeMigrator, &Path),
) -> Vec<String> {
    let drive = Arc::new(Drive {
        dir: dir.to_path_buf(),
        flushes,
        stop,
        calls: Mutex::new(Vec::new()),
    });
    let migrator = SafeMigrator::with_fs(drive.clone());
    let ran = catch_unwind(AssertUnwindSafe(|| program(&migrator, &dir.join(LIVE))));
    match ran {
        Ok(()) => assert!(stop.is_none(), "it made fewer calls than that"),
        Err(payload) if payload.is::<Killed>() => {}
        Err(payload) => resume_unwind(payload),
    }
    let calls = drive.calls.lock().unwrap().clone();
    calls
}

fn good(_: &Connection) -> Result<()> {
    Ok(())
}

fn bad(_: &Connection) -> Result<()> {
    Err(Error::Damaged("no".to_string()))
}

/// A launch, as `Persistence::open` calls the migrator.
fn launch(works: bool) -> impl Fn(&SafeMigrator, &Path) {
    let step: MigrationStep = if works { good } else { bad };
    move |migrator, live| {
        migrator.recover_if_needed(live).unwrap();
        let steps = BTreeMap::from([(1, step)]);
        if migrator.upgrade_if_needed(live, 2, Some(&steps)).is_ok() {
            migrator.discard_backup(live).unwrap();
        }
    }
}

#[test]
fn every_folder_is_recovered_as_the_model_says() {
    let bodies = Bodies::make();
    let cases = vectors("recoveries");
    assert_eq!(cases.len(), 3 * 3 * 3 * 7 * 2);
    for case in cases {
        let flushes = case["flushes"].as_bool().unwrap();
        let recover = |m: &SafeMigrator, live: &Path| m.recover_if_needed(live).unwrap();
        let start = |code: &str| {
            let dir = tempfile::tempdir().unwrap();
            bodies.lay(dir.path(), code);
            dir
        };

        let dir = start(text(&case["folder"]));
        assert_eq!(code(dir.path()), case["folder"], "what the test lays");
        let calls = run(dir.path(), flushes, None, recover);
        assert_eq!(calls, texts(&case["calls"]), "{case}");
        assert_eq!(code(dir.path()), case["recovered"], "{case}");
        SafeMigrator::new()
            .discard_backup(&dir.path().join(LIVE))
            .unwrap();
        assert_eq!(code(dir.path()), case["discarded"], "{case}");

        for (stop, after) in texts(&case["again"]).into_iter().enumerate() {
            let dir = start(text(&case["folder"]));
            run(dir.path(), flushes, Some(stop), recover);
            run(dir.path(), true, None, recover);
            assert_eq!(code(dir.path()), after, "ended at {stop}: {case}");
        }
    }
}

#[test]
fn every_launch_upgrades_as_the_model_says_and_one_cut_short_is_made_good() {
    let bodies = Bodies::make();
    let cases = vectors("launches");
    assert!(cases.len() > 200);
    for (i, case) in cases.iter().enumerate() {
        let flushes = case["flushes"].as_bool().unwrap();
        let works = case["works"].as_bool().unwrap();
        let start = || {
            let dir = tempfile::tempdir().unwrap();
            bodies.lay(dir.path(), text(&case["folder"]));
            dir
        };

        let dir = start();
        let calls = run(dir.path(), flushes, None, launch(works));
        assert_eq!(calls, texts(&case["calls"]), "{case}");
        assert_eq!(code(dir.path()), case["end"], "{case}");

        // Ended at every call of the first ones, and at one of the others.
        let next = texts(&case["next"]);
        for (stop, after) in next.iter().enumerate() {
            if i >= 4 && stop != i % next.len() {
                continue;
            }
            let dir = start();
            run(dir.path(), flushes, Some(stop), launch(works));
            run(dir.path(), true, None, launch(true));
            assert_eq!(code(dir.path()), *after, "ended at {stop}: {case}");
        }
    }
}
