//! Copies of the library, made before Vocara mends or repairs it.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::Connection;
use vocara_model::util::dart_date_time::DateTime;

use super::durable_fs::fsync_dir;
use crate::error::{Error, Result};

/// The folder in the library's own that the copies are kept in.
pub const DIR_NAME: &str = "backups";

/// How many copies are kept: the newest ones.
pub const KEPT: usize = 3;

/// Copies the library [conn] has open into a new file in the backups folder
/// of the library folder [folder], and lets the oldest copies go. Page for
/// page, so that what is damaged in it can still be looked into.
///
/// Fails with [`Error::NotBackedUp`], leaving no half copy.
pub fn back_up(conn: &Connection, folder: &Path) -> Result<PathBuf> {
    let size = |pragma| conn.pragma_query_value(None, pragma, |r| r.get::<_, i64>(0));
    let bytes = size("page_count").and_then(|pages| Ok(pages * size("page_size")?));
    copy(conn, &folder.join(DIR_NAME)).map_err(|e| Error::NotBackedUp {
        bytes: bytes.map_or(0, i64::unsigned_abs),
        why: e.unwritable(),
        cause: e.to_string(),
    })
}

fn copy(conn: &Connection, dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let t = DateTime::now().parts();
    let name = format!(
        "vocara-{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    );
    let mut path = dir.join(format!("{name}.db"));
    for n in 2.. {
        if !path.exists() {
            break;
        }
        path = dir.join(format!("{name}_{n}.db"));
    }
    let part = path.with_extension("part");
    let copied = Connection::open(&part)
        .map_err(Error::from)
        .and_then(|mut to| {
            to.execute_batch("PRAGMA fullfsync = ON")?;
            copy_pages(conn, &mut to)
        })
        .and_then(|()| Ok(fs::rename(&part, &path)?));
    if let Err(e) = copied {
        let _ = fs::remove_file(&part);
        let _ = fs::remove_file(path.with_extension("part-journal"));
        return Err(e);
    }
    fsync_dir(dir);
    let _ = let_go_of_old_ones(dir, &path);
    Ok(path)
}

/// Puts the content of [from] in the place of that of [to], in one
/// transaction.
pub(super) fn copy_pages(from: &Connection, to: &mut Connection) -> Result<()> {
    match Backup::new(from, to)?.step(-1)? {
        StepResult::Done => Ok(()),
        _ => Err(Error::State("the library is in use".to_string())),
    }
}

/// Keeps [made], and the newest of the others that are whole.
fn let_go_of_old_ones(dir: &Path, made: &Path) -> Result<()> {
    let mut others: Vec<(SystemTime, PathBuf)> = Vec::new();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("vocara-") && name.ends_with(".db") && e.path() != made {
            others.push((e.metadata()?.modified()?, e.path()));
        } else if name.starts_with("vocara-") && name.ends_with(".part") {
            // Left by a Vocara that ended in the middle of it.
            fs::remove_file(e.path())?;
        }
    }
    others.sort();
    for (_, old) in others.iter().rev().skip(KEPT - 1) {
        fs::remove_file(old)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A library in [folder] of the number [n].
    fn library(folder: &Path, n: i64) -> Connection {
        let conn = Connection::open(folder.join("vocara.db")).unwrap();
        conn.execute_batch("PRAGMA journal_mode = WAL; CREATE TABLE IF NOT EXISTS t (n)")
            .unwrap();
        conn.execute("INSERT INTO t VALUES (?)", [n]).unwrap();
        conn
    }

    fn held(copy: &Path) -> i64 {
        let copy = Connection::open(copy).unwrap();
        copy.query_row("SELECT MAX(n) FROM t", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn the_newest_copies_are_kept_with_what_each_library_held() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().join(DIR_NAME);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("vocara-2026-01-01-000000.part"), b"half").unwrap();
        fs::write(dir.join("my own.db"), b"not Vocara's").unwrap();
        for n in 1..=5 {
            let copy = back_up(&library(folder.path(), n), folder.path()).unwrap();
            assert_eq!(held(&copy), n);
            // In that order, however fast they were made.
            let at = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(n as u64);
            let file = fs::File::options().write(true).open(&copy).unwrap();
            file.set_modified(at).unwrap();
        }
        fs::remove_file(dir.join("my own.db")).unwrap();
        let kept = fs::read_dir(&dir).unwrap();
        let mut kept: Vec<i64> = kept.map(|e| held(&e.unwrap().path())).collect();
        kept.sort();
        assert_eq!(kept, [3, 4, 5]);
    }

    #[test]
    fn a_copy_that_fails_leaves_no_half_and_says_how_large_it_is() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join(DIR_NAME), b"in the way").unwrap();
        let library = library(folder.path(), 1);
        let failed = back_up(&library, folder.path());
        let Err(Error::NotBackedUp { bytes, why, .. }) = failed else {
            panic!("{failed:?}");
        };
        assert_eq!((bytes, why), (8192, None));
    }
}
