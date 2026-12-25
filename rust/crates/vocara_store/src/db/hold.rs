//! The hold on a library that was damaged, or put back from a copy.
//!
//! Such a library can be whole and still not know all of its audio. Once its
//! indexes are made again, nothing in it tells of the rows a table has lost;
//! and one put back from a copy never knew of the takes made since. Their
//! files look unused, and the launch moved them to the trash. So nothing is
//! deleted or moved in it unasked until the user has answered a repair.
//!
//! The hold is a file beside the library, not in it: a damaged library may
//! not be written to, and the hold has to outlast it when another file is put
//! in its place. A copy, which is put in a place that has no such file, has a
//! number in its header instead, which SQLite keeps for the application and
//! no damage to a table reaches.

use std::fs::{self, File};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{json, Value};

use super::durable_fs::{fsync_dir, fsync_file};
use crate::error::Result;

/// The hold's name in the library folder.
pub const FILE_NAME: &str = "vocara.held";

/// The `application_id` of a copy: "VocH".
const OF_A_COPY: i32 = 0x566F_6348;

/// What a damaged library was mended to, for the user to be told.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Mended {
    /// Whether it may have lost something.
    pub may_lack: bool,
    /// What it held twice: the older version of each was left out.
    pub older_versions: Vec<String>,
    /// What damage had changed: each has back what the index still had.
    pub put_back: Vec<String>,
    /// The name of the copy, among the others, from before it was mended.
    pub copy: Option<String>,
}

/// The folder of the library [conn] has open, if it is in one.
pub(super) fn folder_of(conn: &Connection) -> Option<PathBuf> {
    let library = conn.path().filter(|p| !p.is_empty())?;
    Some(Path::new(library).with_file_name(""))
}

/// Puts the hold on the library [conn] has open, on the drive before this
/// returns.
pub(super) fn hold(conn: &Connection) -> Result<()> {
    let Some(folder) = folder_of(conn) else {
        return Ok(());
    };
    let file = folder.join(FILE_NAME);
    match File::create_new(&file) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => return Ok(()),
        made => write(made?, &Mended::default(), true)?,
    }
    fsync_file(&file)?;
    fsync_dir(&folder);
    Ok(())
}

/// Writes what is known of a library on hold, and whether the user knows it.
fn write(mut file: File, known: &Mended, told: bool) -> Result<()> {
    let said = json!({
        "about": "Vocara found damage in this library, or lost rows. It deletes and moves \
                  nothing in it until Settings > Repair library has been run.",
        "mayLack": known.may_lack,
        "olderVersions": known.older_versions,
        "putBack": known.put_back,
        "copy": known.copy,
        "told": told,
    });
    Ok(file.write_all(format!("{said:#}\n").as_bytes())?)
}

/// Whether the library [conn] has open is held. One that can't be read to
/// tell is.
pub(super) fn held(conn: &Connection) -> bool {
    let number = conn.pragma_query_value(None, "application_id", |r| r.get::<_, i32>(0));
    let file = folder_of(conn).map(|f| f.join(FILE_NAME).try_exists());
    !matches!(number, Ok(number) if number != OF_A_COPY) || !matches!(file, None | Some(Ok(false)))
}

/// Ends the hold on the library [conn] has open.
pub(super) fn lift(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "application_id", 0)?;
    let Some(folder) = folder_of(conn) else {
        return Ok(());
    };
    match fs::remove_file(folder.join(FILE_NAME)) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e.into()),
        _ => fsync_dir(&folder),
    }
    Ok(())
}

/// Has the library in the copy [conn] has open held wherever it is put.
pub(super) fn hold_copy(conn: &Connection) -> Result<()> {
    Ok(conn.pragma_update(None, "application_id", OF_A_COPY)?)
}

/// What is known of a library on hold, and whether the user knows it.
type Known = (Mended, bool);

/// Keeps [mended] for the user to be told of, with what they haven't been
/// told of the library on hold in [folder] before. Returns what was kept
/// until then, for [`tell_as_before`].
pub(super) fn tell(folder: &Path, mended: &Mended) -> Result<Option<Known>> {
    let before = known(folder);
    let (mut all, told) = before.clone().unwrap_or_default();
    if told {
        all.older_versions.clear();
        all.put_back.clear();
        all.copy = None;
    }
    all.may_lack |= mended.may_lack;
    for (all, new) in [
        (&mut all.older_versions, &mended.older_versions),
        (&mut all.put_back, &mended.put_back),
    ] {
        let new: Vec<String> = new.iter().filter(|n| !all.contains(n)).cloned().collect();
        all.extend(new);
    }
    // The first, which has the most.
    all.copy = all.copy.or_else(|| mended.copy.clone());
    replace(folder, &all, false)?;
    Ok(before)
}

/// Takes back the last [`tell`], which returned [before].
pub(super) fn tell_as_before(folder: &Path, before: Option<Known>) -> Result<()> {
    let (known, told) = before.unwrap_or((Mended::default(), true));
    replace(folder, &known, told)
}

/// What the user is still to be told about the library in [folder].
pub fn untold(folder: &Path) -> Option<Mended> {
    known(folder).and_then(|(known, told)| (!told).then_some(known))
}

/// Whether the library in [folder] is on hold and nothing tells why: a crash,
/// or something else, has left the hold's file empty, or one that can't be
/// read. It says so until the user knows.
pub fn unexplained(folder: &Path) -> bool {
    let there = folder.join(FILE_NAME).try_exists();
    !matches!(there, Ok(false)) && known(folder).is_none()
}

/// The user knows what [`untold`] says of the library in [folder], or that it
/// is on hold where that is [`unexplained`].
pub fn set_told(folder: &Path) -> Result<()> {
    match known(folder) {
        Some((known, false)) => replace(folder, &known, true),
        None if unexplained(folder) => replace(folder, &Mended::default(), true),
        _ => Ok(()),
    }
}

/// Whether the library in [folder] is known to have lost something.
pub(super) fn known_to_lack(folder: &Path) -> bool {
    known(folder).is_some_and(|(known, _)| known.may_lack)
}

/// What is known of the library on hold in [folder].
fn known(folder: &Path) -> Option<Known> {
    let said = fs::read_to_string(folder.join(FILE_NAME)).ok()?;
    let said: Value = serde_json::from_str(&said).ok()?;
    let text = |v: &Value| v.as_str().map(str::to_string);
    let list = |key: &str| {
        let list = said.get(key).and_then(Value::as_array);
        list.into_iter().flatten().filter_map(text).collect()
    };
    let known = Mended {
        may_lack: said.get("mayLack")?.as_bool()?,
        older_versions: list("olderVersions"),
        put_back: list("putBack"),
        copy: said.get("copy").and_then(text),
    };
    Some((known, said.get("told")?.as_bool()?))
}

fn replace(folder: &Path, known: &Mended, told: bool) -> Result<()> {
    let file = folder.join(FILE_NAME);
    let part = folder.join(format!("{FILE_NAME}.part"));
    write(File::create(&part)?, known, told)?;
    fsync_file(&part)?;
    fs::rename(&part, &file)?;
    fsync_dir(folder);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn library(folder: &Path) -> Connection {
        let conn = Connection::open(folder.join("vocara.db")).unwrap();
        conn.execute_batch("CREATE TABLE t (n)").unwrap();
        conn
    }

    #[test]
    fn a_hold_lasts_until_it_is_lifted_and_keeps_what_is_to_be_told() {
        let dir = tempfile::tempdir().unwrap();
        let conn = library(dir.path());
        assert!(!held(&conn));
        hold(&conn).unwrap();
        assert!(held(&conn));
        assert_eq!(untold(dir.path()), None);
        let mended = |of: &str, copy: &str| Mended {
            may_lack: of.is_empty(),
            older_versions: vec![format!("the song \u{201c}A \"b\"{of}\u{201d}")],
            put_back: vec![format!("the take{of}")],
            copy: Some(copy.to_string()),
        };
        tell(dir.path(), &mended("", "1")).unwrap();
        hold(&conn).unwrap();
        assert_eq!(untold(dir.path()), Some(mended("", "1")));
        // With what is found before that is told.
        tell(dir.path(), &mended(" 2", "2")).unwrap();
        let all = untold(dir.path()).unwrap();
        assert_eq!(all.older_versions.len(), 2);
        assert_eq!((all.may_lack, all.copy.as_deref()), (true, Some("1")));
        set_told(dir.path()).unwrap();
        assert_eq!(untold(dir.path()), None);
        assert!(held(&conn) && known_to_lack(dir.path()));
        let before = tell(dir.path(), &mended(" 3", "3")).unwrap();
        tell_as_before(dir.path(), before).unwrap();
        assert_eq!(untold(dir.path()), None);
        assert!(known_to_lack(dir.path()));
        tell(dir.path(), &mended(" 3", "3")).unwrap();
        let after = untold(dir.path()).unwrap();
        assert_eq!(after.older_versions, mended(" 3", "").older_versions);
        assert_eq!(after.copy.as_deref(), Some("3"));
        lift(&conn).unwrap();
        assert!(!held(&conn) && !known_to_lack(dir.path()));
    }

    #[test]
    fn a_hold_that_says_nothing_is_told_of_once() {
        let dir = tempfile::tempdir().unwrap();
        let conn = library(dir.path());
        assert!(!unexplained(dir.path()));
        set_told(dir.path()).unwrap();
        assert!(!held(&conn), "told of none, it makes none");
        for said in ["", "{\"mayLack\": tr", "[]", "\0\0\0\0"] {
            fs::write(dir.path().join(FILE_NAME), said).unwrap();
            assert!(held(&conn) && unexplained(dir.path()), "{said:?}");
            assert_eq!(untold(dir.path()), None);
            set_told(dir.path()).unwrap();
            assert!(held(&conn) && !unexplained(dir.path()), "{said:?}");
            // What is found out later is told as ever.
            let mended = Mended {
                may_lack: true,
                ..Mended::default()
            };
            tell(dir.path(), &mended).unwrap();
            assert_eq!(untold(dir.path()), Some(mended));
        }
    }

    // The library is not the file that was held any more.
    #[test]
    fn a_hold_outlasts_the_library_and_a_copy_takes_it_along() {
        let dir = tempfile::tempdir().unwrap();
        hold(&library(dir.path())).unwrap();
        fs::remove_file(dir.path().join("vocara.db")).unwrap();
        assert!(held(&library(dir.path())));

        let elsewhere = tempfile::tempdir().unwrap();
        let copy = library(elsewhere.path());
        hold_copy(&copy).unwrap();
        assert!(held(&copy));
        lift(&copy).unwrap();
        assert!(!held(&copy));
    }

    #[test]
    fn a_hold_that_can_not_be_read_is_one() {
        let dir = tempfile::tempdir().unwrap();
        let conn = library(dir.path());
        fs::create_dir(dir.path().join(FILE_NAME)).unwrap();
        assert!(held(&conn));
        hold(&conn).unwrap();
        drop(conn);
        fs::remove_dir(dir.path().join(FILE_NAME)).unwrap();
        fs::write(dir.path().join("vocara.db"), [0xFF; 4096]).unwrap();
        let unreadable = Connection::open(dir.path().join("vocara.db")).unwrap();
        assert!(held(&unreadable));
        assert!(!held(&Connection::open_in_memory().unwrap()));
    }
}
