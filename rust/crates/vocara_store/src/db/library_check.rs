//! Whether the library can be trusted to say what is in use.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use vocara_model::diagnostics::DiagnosticsLog;

use super::backup::back_up;
use super::mend::mend;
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
/// mended first where only its indexes are damaged. (Every table with its
/// indexes: 20 ms for 4,000 takes, and 1 s for 150,000 in 250 MB, 3 s from a
/// disk that hadn't read it yet.)
#[derive(Debug)]
pub struct LibraryCheck<'a> {
    db: &'a AppDatabase,
    /// Where a copy goes before the pass changes a row, if one is wanted.
    copies_to: Option<&'a Path>,
    /// Why it is damaged, once looked at.
    damage: OnceCell<Option<Error>>,
    /// The table with a row that names one the library doesn't have.
    bereft: OnceCell<Option<String>>,
    mended: Cell<bool>,
    backup: RefCell<Option<PathBuf>>,
}

impl<'a> LibraryCheck<'a> {
    /// A look at [db] for one pass.
    pub fn new(db: &'a AppDatabase) -> Self {
        LibraryCheck {
            db,
            copies_to: None,
            damage: OnceCell::new(),
            bereft: OnceCell::new(),
            mended: Cell::new(false),
            backup: RefCell::new(None),
        }
    }

    /// [`LibraryCheck::new`] for a pass that keeps a copy of the library, in
    /// the library folder [folder], from before the first row it changes.
    pub fn with_a_copy_in(db: &'a AppDatabase, folder: &'a Path) -> Self {
        LibraryCheck {
            copies_to: Some(folder),
            ..Self::new(db)
        }
    }

    /// Fails when the library is damaged, or can't be read: then nothing may
    /// be deleted or moved. With [`Error::Damaged`], or [`Error::NotBackedUp`]
    /// when it could have been mended with a copy of it made first. Logged
    /// the first time.
    pub fn undamaged(&self) -> Result<()> {
        let damage = self
            .damage
            .get_or_init(|| self.db.with_conn(|c| self.look(c)).err());
        match damage {
            None => Ok(()),
            Some(Error::NotBackedUp { bytes, why, cause }) => Err(Error::NotBackedUp {
                bytes: *bytes,
                why: *why,
                cause: cause.clone(),
            }),
            Some(Error::Damaged(found)) => Err(Error::Damaged(found.clone())),
            Some(unread) => Err(Error::Damaged(unread.to_string())),
        }
    }

    /// [`LibraryCheck::undamaged`] for a pass that deletes or moves unasked:
    /// fails too when a row in use names one that the library doesn't have.
    /// It lost that one, or the name changed, and what the lost one names is
    /// not unused. A repair asks what to do about it.
    pub fn passed(&self) -> Result<()> {
        self.undamaged()?;
        let bereft = self.bereft.get_or_init(|| {
            let found = self.db.with_conn(first_bereft);
            let bereft = found.unwrap_or_else(|e| Some(e.to_string()));
            if let Some(table) = &bereft {
                log(&format!(
                    "{table}: a row it names is gone; nothing is deleted or moved until a repair"
                ));
            }
            bereft
        });
        match bereft {
            None => Ok(()),
            Some(table) => Err(Error::Damaged(format!("{table}: a row it names is gone"))),
        }
    }

    /// [`LibraryCheck::undamaged`] for a pass about to change a row: makes
    /// the copy it wants, unless there is one from this pass already.
    pub fn before_a_change(&self) -> Result<()> {
        self.undamaged()?;
        let mut backup = self.backup.borrow_mut();
        if let (Some(folder), None) = (self.copies_to, backup.as_ref()) {
            *backup = Some(self.db.with_conn(|c| back_up(c, folder))?);
        }
        Ok(())
    }

    /// Whether the library's indexes were damaged, and are whole again.
    pub fn mended(&self) -> bool {
        self.mended.get()
    }

    /// The copy of the library from before this pass changed it, if it did.
    pub fn backup(&self) -> Option<PathBuf> {
        self.backup.borrow().clone()
    }

    fn look(&self, conn: &Connection) -> Result<()> {
        if let Some(backup) = look_and_mend(conn)? {
            self.mended.set(true);
            self.backup.replace(Some(backup));
        }
        check_origin(conn).inspect_err(|e| {
            log(&format!(
                "as it was before its migration, {e}; nothing is deleted or moved by it"
            ))
        })
    }
}

/// Mends the library at [library] when only its indexes are damaged, for the
/// migration of it that comes next: that refuses any damage.
pub fn mend_before_migration(library: &Path) {
    // The migration says what it can't do, and the damage is in the log.
    let _ = Connection::open(library)
        .map_err(Error::from)
        .and_then(|conn| look_and_mend(&conn));
}

/// Fails when the library [conn] has open is damaged and can't be mended.
/// Returns the copy from before it was, if it was.
fn look_and_mend(conn: &Connection) -> Result<Option<PathBuf>> {
    let damaged = match look_through(conn) {
        Ok(()) => return Ok(None),
        Err(Error::Damaged(found)) => found,
        Err(unread) => unread.to_string(),
    };
    let mended = match conn.path().filter(|p| !p.is_empty()) {
        Some(library) => mend(Path::new(library)),
        None => Err(Error::State("it is in no file".to_string())),
    };
    match mended {
        Ok(backup) => {
            log(&format!(
                "the library's indexes were damaged ({damaged}); made again from its tables, \
                 after a copy to {}",
                backup.file_name().unwrap_or_default().to_string_lossy()
            ));
            Ok(Some(backup))
        }
        Err(e) => {
            log(&format!(
                "the library is damaged ({damaged}) and can't be mended ({e}); nothing is \
                 deleted or moved by it"
            ));
            Err(match e {
                Error::NotBackedUp { .. } => e,
                _ => Error::Damaged(damaged),
            })
        }
    }
}

fn log(line: &str) {
    DiagnosticsLog::instance().log("persistence", line);
}

/// Fails when the library was migrated from a damaged file. A migration works
/// on a copy of what can be read: where a damaged table reads as empty, the
/// copy is sound and without its rows. The file as it was is still there to
/// tell, as the boot discards it only once this has passed.
fn check_origin(conn: &Connection) -> Result<()> {
    let origin = conn.path().map(Path::new);
    let origin = origin.map(|library| library.with_file_name(SafeMigrator::BAK_NAME));
    let Some(origin) = origin.filter(|origin| origin.is_file()) else {
        return Ok(());
    };
    // Not read-only, which leaves SQLite's two files beside it.
    look_through(&Connection::open(origin)?)
}

/// Fails with [`Error::Damaged`] when any part of the library [conn] has open
/// is, saying what SQLite found first.
///
/// `integrity_check`, not `quick_check`: only the former holds each row
/// against its index entries. Of 99 single flipped bits that hid a take in use
/// from the sweeps, the latter reported 6 and the former 75; the foreign keys
/// ([`first_bereft`]), which every connection enforces, the other 24, a clip
/// whose asset's id changed. Nothing reported holds what the user wrote.
pub(super) fn look_through(conn: &Connection) -> Result<()> {
    let found: String = conn.query_row("PRAGMA integrity_check(1)", [], |r| r.get(0))?;
    if found == "ok" {
        return Ok(());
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
