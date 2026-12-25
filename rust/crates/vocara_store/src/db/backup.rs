//! Copies of the library, made before Vocara mends or repairs it.

use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use rusqlite::backup::{Backup, StepResult};
use rusqlite::Connection;
use vocara_model::util::dart_date_time::DateTime;

use super::durable_fs::fsync_dir;
use super::hold::hold_copy;
use crate::error::{Error, Result};

/// The folder in the library's own that the copies are kept in.
pub const DIR_NAME: &str = "backups";

/// How many copies of each kind are kept: the newest ones.
pub const KEPT: usize = 3;

/// What a copy is made for. The copies of each kind count on their own, so
/// that those a launch makes of a damaged library never take the place of the
/// one that the user was told of by a repair they ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyOf {
    /// A repair that removes something from a sound library.
    Sound,
    /// The mending of a damaged one.
    Damaged,
}

/// How the name of each kind ends.
const DAMAGED: &str = "-damaged.db";
const SOUND: &str = ".db";

/// What the name of a copy ends in until it is whole, with the files that
/// SQLite has beside it.
const HALVES: [&str; 4] = ["part", "part-journal", "part-wal", "part-shm"];

/// Copies the library [conn] has open into a new file in the backups folder
/// of the library folder [folder]. Page for page, so that what is damaged in
/// it can still be looked into. Put in the library's place, it is held.
///
/// It is one too many until [`let_old_ones_go`]. Fails with
/// [`Error::NotBackedUp`], or [`Error::InUse`], leaving no half copy.
pub(super) fn back_up(conn: &Connection, folder: &Path, of: CopyOf) -> Result<PathBuf> {
    copy(conn, &folder.join(DIR_NAME), of).map_err(|e| match e.in_use() {
        true => Error::InUse,
        false => Error::NotBackedUp {
            bytes: size_of(conn),
            why: e.unwritable(),
            cause: e.to_string(),
        },
    })
}

/// How many bytes the library [conn] has open takes, or 0.
pub(super) fn size_of(conn: &Connection) -> u64 {
    let size = |pragma| conn.pragma_query_value(None, pragma, |r| r.get::<_, i64>(0));
    let bytes = size("page_count").and_then(|pages| Ok(pages * size("page_size")?));
    bytes.map_or(0, i64::unsigned_abs)
}

fn copy(conn: &Connection, dir: &Path, of: CopyOf) -> Result<PathBuf> {
    let path = name_for(dir, of)?;
    let part = path.with_extension("part");
    let copied = Connection::open(&part)
        .map_err(Error::from)
        .and_then(|mut to| {
            to.execute_batch("PRAGMA fullfsync = ON")?;
            copy_pages(conn, &mut to)?;
            hold_copy(&to)?;
            // What it wrote last is in a file of its own until then.
            to.close().map_err(|(_, e)| e.into())
        })
        .and_then(|()| Ok(fs::rename(&part, &path)?));
    if let Err(e) = copied {
        for left in HALVES {
            let _ = fs::remove_file(path.with_extension(left));
        }
        return Err(e);
    }
    fsync_dir(dir);
    Ok(path)
}

/// A name in the backups folder [dir] that no copy has yet.
fn name_for(dir: &Path, of: CopyOf) -> Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let t = DateTime::now().parts();
    let name = format!(
        "vocara-{:04}-{:02}-{:02}-{:02}{:02}{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    );
    let ending = match of {
        CopyOf::Sound => SOUND,
        CopyOf::Damaged => DAMAGED,
    };
    let mut path = dir.join(format!("{name}{ending}"));
    for n in 2.. {
        if !path.exists() {
            break;
        }
        path = dir.join(format!("{name}_{n}{ending}"));
    }
    Ok(path)
}

/// Moves the damaged library [file], beside the one in use, to the copies.
pub(super) fn put_among_the_copies(file: &Path) -> Result<()> {
    let dir = file.with_file_name(DIR_NAME);
    fs::rename(file, name_for(&dir, CopyOf::Damaged)?)?;
    fsync_dir(&dir);
    Ok(())
}

/// Removes the copy [made] when there is one of its kind with the same content
/// already, and returns that one.
pub(super) fn as_before(made: &Path) -> Option<PathBuf> {
    let others = others_of_its_kind(made).ok()?;
    let same = |other: &PathBuf| same_content(made, other).unwrap_or(false);
    let same = others.into_iter().rev().find(same)?;
    fs::remove_file(made).ok()?;
    Some(same)
}

/// Lets the oldest copies of the kind of the copy [kept] go, but not the one
/// named [untold], of which the user is still to be told.
pub(super) fn let_old_ones_go(kept: &Path, untold: Option<&str>) {
    let mut others = others_of_its_kind(kept).unwrap_or_default();
    others.retain(|copy| {
        let name = copy.file_name().map(|name| name.to_string_lossy());
        name.as_deref() != untold
    });
    for old in others.iter().rev().skip(KEPT - 1) {
        // The next time, then.
        let _ = fs::remove_file(old);
    }
}

/// The other copies of the kind of [copy], the oldest first.
fn others_of_its_kind(copy: &Path) -> Result<Vec<PathBuf>> {
    let dir = copy.parent().unwrap_or(Path::new(""));
    let is_damaged = |name: &str| name.ends_with(DAMAGED);
    let kind = is_damaged(&copy.to_string_lossy());
    let mut others: Vec<(SystemTime, PathBuf)> = Vec::new();
    for e in fs::read_dir(dir)? {
        let e = e?;
        let name = e.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("vocara-") || e.path() == copy {
            continue;
        }
        if name.ends_with(SOUND) && is_damaged(&name) == kind {
            others.push((e.metadata()?.modified()?, e.path()));
        }
    }
    others.sort();
    Ok(others.into_iter().map(|(_, copy)| copy).collect())
}

/// Removes what a Vocara that ended in the middle of a copy left of it in the
/// backups folder of the library folder [folder]. Best-effort.
pub(super) fn clear_halves(folder: &Path) {
    let Ok(all) = fs::read_dir(folder.join(DIR_NAME)) else {
        return;
    };
    for e in all.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("vocara-") && HALVES.iter().any(|h| name.ends_with(&format!(".{h}"))) {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// Whether two copies hold the same, but for the header of the file, where
/// SQLite counts how often it was written.
fn same_content(a: &Path, b: &Path) -> Result<bool> {
    const HEADER: u64 = 100;
    if fs::metadata(a)?.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    let past_the_header = |path| -> Result<BufReader<File>> {
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(HEADER))?;
        Ok(BufReader::with_capacity(1 << 16, file))
    };
    let (mut a, mut b) = (past_the_header(a)?, past_the_header(b)?);
    loop {
        let (one, other) = (a.fill_buf()?, b.fill_buf()?);
        let n = one.len().min(other.len());
        if one[..n] != other[..n] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(one.len() == other.len());
        }
        a.consume(n);
        b.consume(n);
    }
}

/// Puts the content of [from] in the place of that of [to], in one
/// transaction.
pub(super) fn copy_pages(from: &Connection, to: &mut Connection) -> Result<()> {
    match Backup::new(from, to)?.step(-1)? {
        StepResult::Done => Ok(()),
        _ => Err(Error::InUse),
    }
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

    /// The library's [n], made [n] seconds into 1970.
    fn copy_of(folder: &Path, n: i64, of: CopyOf, untold: Option<&str>) -> PathBuf {
        let made = back_up(&library(folder, n), folder, of).unwrap();
        // In that order, however fast they are made.
        let at = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(n as u64);
        let file = File::options().write(true).open(&made).unwrap();
        file.set_modified(at).unwrap();
        let kept = as_before(&made).unwrap_or(made);
        let_old_ones_go(&kept, untold);
        kept
    }

    fn all_held(dir: &Path) -> Vec<i64> {
        let kept = fs::read_dir(dir).unwrap().map(|e| e.unwrap().path());
        let mut kept: Vec<i64> = kept.map(|copy| held(&copy)).collect();
        kept.sort();
        kept
    }

    #[test]
    fn the_newest_copies_of_each_kind_are_kept_with_what_each_library_held() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().join(DIR_NAME);
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("my own.db"), b"not Vocara's").unwrap();
        for n in 1..=5 {
            let copy = copy_of(folder.path(), n, CopyOf::Sound, None);
            assert_eq!(held(&copy), n);
        }
        for half in ["vocara-2026-01-01-000000.part", "vocara-1.part-journal"] {
            fs::write(dir.join(half), b"half").unwrap();
        }
        clear_halves(folder.path());
        fs::remove_file(dir.join("my own.db")).unwrap();
        assert_eq!(all_held(&dir), [3, 4, 5]);
        // However many there are of a damaged one, and the one still to be
        // told of stays with them.
        let untold = copy_of(folder.path(), 6, CopyOf::Damaged, None);
        let untold = untold.file_name().unwrap().to_string_lossy();
        for n in 7..=11 {
            copy_of(folder.path(), n, CopyOf::Damaged, Some(&untold));
        }
        assert_eq!(all_held(&dir), [3, 4, 5, 6, 9, 10, 11]);
    }

    #[test]
    fn a_library_that_has_not_changed_since_a_copy_gets_no_second_one() {
        let folder = tempfile::tempdir().unwrap();
        let conn = library(folder.path(), 1);
        let made = |of| {
            let made = back_up(&conn, folder.path(), of).unwrap();
            as_before(&made).unwrap_or(made)
        };
        let first = made(CopyOf::Damaged);
        assert_eq!(made(CopyOf::Damaged), first);
        // Nor once that one was put in its place.
        let restored = Connection::open(&first).unwrap();
        let again = back_up(&restored, folder.path(), CopyOf::Damaged).unwrap();
        assert_eq!(as_before(&again).as_ref(), Some(&first));
        drop(restored);
        assert_ne!(made(CopyOf::Sound), first);
        assert_eq!(all_held(&folder.path().join(DIR_NAME)), [1, 1]);
        conn.execute("UPDATE t SET n = 2", []).unwrap();
        assert_ne!(made(CopyOf::Damaged), first);
    }

    #[test]
    fn a_copy_that_fails_leaves_no_half_and_says_how_large_it_is() {
        let folder = tempfile::tempdir().unwrap();
        fs::write(folder.path().join(DIR_NAME), b"in the way").unwrap();
        let library = library(folder.path(), 1);
        let failed = back_up(&library, folder.path(), CopyOf::Sound);
        let Err(Error::NotBackedUp { bytes, why, .. }) = failed else {
            panic!("{failed:?}");
        };
        assert_eq!((bytes, why), (8192, None));
    }
}
