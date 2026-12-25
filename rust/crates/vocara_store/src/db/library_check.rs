//! Whether the library can be trusted to say what is in use.

use std::cell::{OnceCell, RefCell};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use vocara_model::diagnostics::DiagnosticsLog;

use super::backup::{
    as_before, back_up, clear_halves, let_old_ones_go, put_among_the_copies, size_of, CopyOf,
};
use super::disagreement::look_at_the_rows;
use super::hold::{self, folder_of, Mended};
use super::mend::{at_step, clear_half, mend};
pub use super::mend::{set_debug_at_step, StepHook};
use super::safe_migrator::SafeMigrator;
use super::schema::AppDatabase;
use crate::error::{Error, Result};

/// One pass's look at the library before it deletes a row, or moves or deletes
/// a file, because of what the library doesn't name. A damaged database can
/// answer every query and have lost rows, or changed them: the audio of the
/// takes they named read as unused, and went to the trash, which is emptied
/// after 30 days. With entries lost from an index alone, every clip of the
/// library read as one whose take was deleted.
///
/// The library is read once for the pass, when it is first asked about, and
/// mended first where that loses nothing that can still be read. (Every table
/// with its indexes: 20 ms for 4,000 takes, and 1 s for 150,000 in 250 MB, 3 s
/// from a disk that hadn't read it yet.) Any damage puts the library on hold,
/// before it is mended: once it is whole, nothing in it tells of what it lost.
#[derive(Debug)]
pub struct LibraryCheck<'a> {
    db: &'a AppDatabase,
    /// For a repair, which asks the user: where a copy goes before it changes
    /// a row.
    repair_in: Option<&'a Path>,
    /// What keeps it from being whole, once looked at.
    damage: OnceCell<Option<Error>>,
    /// The table with a row that names one the library doesn't have.
    bereft: OnceCell<Option<String>>,
    mended: RefCell<Option<Mended>>,
    backup: RefCell<Option<PathBuf>>,
}

impl<'a> LibraryCheck<'a> {
    /// A look at [db] for one pass.
    pub fn new(db: &'a AppDatabase) -> Self {
        LibraryCheck {
            db,
            repair_in: None,
            damage: OnceCell::new(),
            bereft: OnceCell::new(),
            mended: RefCell::new(None),
            backup: RefCell::new(None),
        }
    }

    /// [`LibraryCheck::new`] for a repair, which asks the user before it
    /// deletes or moves what the library lost, or may have: no hold stops it.
    /// It keeps a copy of the library, in the library folder [folder], from
    /// before the first row it changes.
    pub fn for_a_repair(db: &'a AppDatabase, folder: &'a Path) -> Self {
        LibraryCheck {
            repair_in: Some(folder),
            ..Self::new(db)
        }
    }

    /// Whether the user has been asked about what the pass deletes and moves.
    pub fn asked(&self) -> bool {
        self.repair_in.is_some()
    }

    /// Fails when the library is damaged, or can't be read: with
    /// [`Error::Damaged`], [`Error::Disagrees`] when the user has to say
    /// what is right, [`Error::NotBackedUp`] when it could have been mended
    /// with a copy of it made first, or [`Error::InUse`]. Logged the first
    /// time.
    pub fn undamaged(&self) -> Result<()> {
        self.undamaged_or_agreed(false)
    }

    /// [`LibraryCheck::undamaged`] once more, with the user's leave to mend
    /// what [`Error::Disagrees`] told.
    pub fn mend_as_agreed(&mut self) -> Result<()> {
        self.damage.take();
        self.undamaged_or_agreed(true)
    }

    fn undamaged_or_agreed(&self, agreed: bool) -> Result<()> {
        let damage = self
            .damage
            .get_or_init(|| self.db.with_conn(|c| self.look(c, agreed)).err());
        match damage {
            None => Ok(()),
            Some(Error::NotBackedUp { bytes, why, cause }) => Err(Error::NotBackedUp {
                bytes: *bytes,
                why: *why,
                cause: cause.clone(),
            }),
            Some(Error::Damaged(found)) => Err(Error::Damaged(found.clone())),
            Some(Error::Disagrees(changed)) => Err(Error::Disagrees(changed.clone())),
            Some(busy) if busy.in_use() => Err(Error::InUse),
            Some(unread) => Err(Error::Damaged(unread.to_string())),
        }
    }

    /// [`LibraryCheck::undamaged`] for a pass that deletes or moves unasked:
    /// fails too when a row in use names one that the library doesn't have,
    /// as it lost that one, or the name changed; and with [`Error::Held`]
    /// when the library was ever found so, until a repair asks what to do.
    pub fn passed(&self) -> Result<()> {
        self.undamaged()?;
        let bereft = self
            .bereft
            .get_or_init(|| self.db.with_conn(|c| self.look_for_bereft(c)));
        if let Some(table) = bereft {
            return Err(Error::Damaged(format!("{table}: a row it names is gone")));
        }
        match self.repair_in {
            None if self.held() => Err(Error::Held),
            _ => Ok(()),
        }
    }

    /// Puts the library on hold when a row in use names one that it doesn't
    /// have, for a repair, which asks about that row and then goes on.
    pub fn hold_if_bereft(&self) -> Result<()> {
        self.undamaged()?;
        self.db.with_conn(|c| self.look_for_bereft(c));
        Ok(())
    }

    /// Whether the library is on hold (see [`super::hold`]).
    pub fn held(&self) -> bool {
        self.db.with_conn(hold::held)
    }

    /// Ends the hold on the library, once the user has answered a repair.
    pub fn lift(&self) -> Result<()> {
        self.db.with_conn(hold::lift)
    }

    /// [`LibraryCheck::undamaged`] for a repair about to change a row: makes
    /// its copy, unless there is one from this pass already. Also when it was
    /// mended first, as the copy from before that is of a damaged library.
    pub fn before_a_change(&self) -> Result<()> {
        self.undamaged()?;
        let mut backup = self.backup.borrow_mut();
        if let (Some(folder), None) = (self.repair_in, backup.as_ref()) {
            let made = self.db.with_conn(|c| back_up(c, folder, CopyOf::Sound))?;
            let kept = as_before(&made).unwrap_or(made);
            let_old_ones_go(&kept, None);
            *backup = Some(kept);
        }
        Ok(())
    }

    /// What mending the library in this pass came to, if it was damaged.
    pub fn mended(&self) -> Option<Mended> {
        self.mended.borrow().clone()
    }

    /// The copy of the library from before this pass removed anything from it,
    /// if it did.
    pub fn backup(&self) -> Option<PathBuf> {
        self.backup.borrow().clone()
    }

    fn look(&self, conn: &Connection, agreed: bool) -> Result<()> {
        if let Some(mended) = look_and_mend(conn, agreed)? {
            self.mended.replace(Some(mended));
        }
        check_origin(conn)
    }

    fn look_for_bereft(&self, conn: &Connection) -> Option<String> {
        let table = first_bereft(conn).unwrap_or_else(|e| Some(e.to_string()))?;
        log(&format!(
            "{table}: a row it names is gone; nothing is deleted or moved until a repair"
        ));
        let held = hold::hold(conn);
        if let (Ok(()), Some(folder)) = (&held, folder_of(conn)) {
            // Once, not at each launch until the repair.
            if !hold::known_to_lack(&folder) {
                tell_that_it_may_lack(conn);
            }
        }
        if let Err(e) = held {
            log(&format!("the library could not be put on hold ({e})"));
        }
        Some(table)
    }
}

/// Mends the library at [library] when that loses nothing, for the migration
/// of it that comes next: that refuses any damage.
pub fn mend_before_migration(library: &Path) {
    // The migration says what it can't do, and the damage is in the log.
    let _ = Connection::open(library)
        .map_err(Error::from)
        .and_then(|conn| look_and_mend(&conn, false));
}

/// Fails when the library [conn] has open is damaged and can't be mended, or
/// only with the user's leave, unless they [agreed]. Returns what mending it
/// came to, if it was.
fn look_and_mend(conn: &Connection, agreed: bool) -> Result<Option<Mended>> {
    let damaged = match look_through(conn) {
        Ok(()) => {
            if let Some(folder) = folder_of(conn) {
                clear_half(&folder);
                clear_halves(&folder);
            }
            return Ok(None);
        }
        // Not read is not damaged.
        Err(e) if e.in_use() => return Err(locked()),
        Err(Error::Damaged(found)) => found,
        Err(unread) => unread.to_string(),
    };
    // The next look finds the damage as it is, and holds the library then.
    let lock = conn.execute_batch("BEGIN IMMEDIATE; ROLLBACK");
    if lock.is_err_and(|e| Error::from(e).in_use()) {
        return Err(locked());
    }
    // Before it is mended: what may be missing from it can't be told after.
    let mended = hold::hold(conn).and_then(|()| {
        at_step("held");
        match conn.path().filter(|p| !p.is_empty()) {
            Some(library) => mend(Path::new(library), agreed),
            None => Err(Error::State("it is in no file".to_string())),
        }
    });
    let e = match mended {
        Ok(mended) => {
            // In numbers: the names are the user's.
            log(&format!(
                "the library was damaged ({damaged}); mended after a copy to {:?}; may lack \
                 something: {}, older versions left out: {}, put back: {}",
                mended.copy,
                mended.may_lack,
                mended.older_versions.len(),
                mended.put_back.len()
            ));
            return Ok(Some(mended));
        }
        Err(e) => e,
    };
    log(&format!(
        "the library is damaged ({damaged}) and can't be mended ({e}); nothing is deleted or \
         moved by it"
    ));
    let cause = e.to_string();
    // Room for the copy, for the library put together anew, and for what is
    // written back of it.
    let bytes = 3 * size_of(conn);
    Err(match (e.unwritable(), e) {
        (_, e) if e.in_use() => Error::InUse,
        (_, e @ Error::Disagrees(_)) => e,
        (_, Error::NotBackedUp { why, cause, .. }) => Error::NotBackedUp { bytes, why, cause },
        (why @ Some(_), _) => Error::NotBackedUp { bytes, why, cause },
        _ => Error::Damaged(damaged),
    })
}

/// For a library that can't be looked at, or mended, now.
fn locked() -> Error {
    log("another program has the library locked; nothing is deleted or moved by it");
    Error::InUse
}

/// Has the user be told that the library [conn] has open may lack something.
fn tell_that_it_may_lack(conn: &Connection) {
    let lacking = Mended {
        may_lack: true,
        ..Mended::default()
    };
    let kept = folder_of(conn).map(|folder| hold::tell(&folder, &lacking));
    if let Some(Err(e)) = kept {
        log(&format!("what the library lost can't be told ({e})"));
    }
}

fn log(line: &str) {
    DiagnosticsLog::instance().log("persistence", line);
}

/// Holds the library when it was migrated from a damaged file. A migration
/// works on a copy of what can be read: where a damaged table reads as empty,
/// the copy is sound and without its rows. The file as it was is still there
/// to tell, as the boot discards it only from a library that isn't held; it
/// goes to the copies, and doesn't tell twice.
fn check_origin(conn: &Connection) -> Result<()> {
    let origin = conn.path().map(Path::new);
    let origin = origin.map(|library| library.with_file_name(SafeMigrator::BAK_NAME));
    let Some(origin) = origin.filter(|origin| origin.is_file()) else {
        return Ok(());
    };
    // Not read-only, which leaves SQLite's two files beside it.
    let damage = match look_through(&Connection::open(&origin)?) {
        Ok(()) => return Ok(()),
        // Another time, as the boot keeps it until then.
        Err(e) if e.in_use() => return Err(locked()),
        Err(damage) => damage,
    };
    log(&format!("as it was before its migration, {damage}"));
    hold::hold(conn)?;
    tell_that_it_may_lack(conn);
    put_among_the_copies(&origin)
}

/// Fails with [`Error::Damaged`] when any part of the library [conn] has open
/// is, saying what was found first.
///
/// `integrity_check`, not `quick_check`: only the former holds each row
/// against its index entries. Of 99 single flipped bits that hid a take in use
/// from the sweeps, the latter reported 6 and the former 75; the foreign keys
/// ([`first_bereft`]), which every connection enforces, the other 24, a clip
/// whose asset's id changed. Nothing reported holds what the user wrote.
pub(super) fn look_through(conn: &Connection) -> Result<()> {
    let found: String = conn.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    if found == "ok" {
        return look_at_the_rows(conn);
    }
    // One finding to a line, under a heading in stars.
    let first = found.lines().find(|l| !l.starts_with("***"));
    Err(Error::Damaged(first.unwrap_or("unknown").to_string()))
}

/// The table of the first row in use that names one its library doesn't have.
/// One deleted names whatever it did, for good.
fn first_bereft(conn: &Connection) -> Result<Option<String>> {
    let mut found = conn.prepare("SELECT \"table\", rowid FROM pragma_foreign_key_check")?;
    let mut found = found.query([])?;
    while let Some(row) = found.next()? {
        let (table, row): (String, i64) = (row.get(0)?, row.get(1)?);
        let in_use = format!("SELECT 1 FROM \"{table}\" WHERE rowid = ? AND deleted_at IS NULL");
        if conn.prepare_cached(&in_use)?.exists([row])? {
            return Ok(Some(table));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Of the journal that the app doesn't use, whose writer locks out readers.
    #[test]
    fn a_library_that_can_not_be_read_for_a_lock_is_neither_held_nor_copied() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("vocara.db");
        let other = Connection::open(&file).unwrap();
        other
            .execute_batch("CREATE TABLE t (n); BEGIN EXCLUSIVE")
            .unwrap();
        let conn = Connection::open(&file).unwrap();
        conn.busy_timeout(std::time::Duration::ZERO).unwrap();
        assert!(matches!(look_and_mend(&conn, false), Err(Error::InUse)));
        let left = std::fs::read_dir(folder.path()).unwrap();
        let mut left = left.map(|e| e.unwrap().file_name());
        assert!(left.all(|name| name.to_string_lossy().starts_with("vocara.db")));
        other.execute_batch("COMMIT").unwrap();
        assert!(matches!(look_and_mend(&conn, false), Ok(None)));
    }
}
