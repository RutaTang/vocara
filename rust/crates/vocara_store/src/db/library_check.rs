//! Whether the library can be trusted to say which files are in use.

use std::cell::OnceCell;
use std::path::Path;

use rusqlite::Connection;
use vocara_model::diagnostics::DiagnosticsLog;

use super::safe_migrator::SafeMigrator;
use super::schema::{AppDatabase, SYNCED_TABLES};
use crate::error::{Error, Result};

/// The tables a sweep reads besides the synced ones.
const BOOKKEEPING_TABLES: &[&str] = &["oplog", "sync_state", "sync_quarantine"];

/// One pass's look at the library before it moves or deletes a file because
/// the library doesn't name it. A damaged database can answer every query and
/// have lost rows, or changed them: the audio of the takes they named read as
/// unused, and went to the trash, which is emptied after 30 days.
///
/// The library is read once, when the first file is about to go, so a pass
/// with nothing to move costs nothing. (Every table with its indexes: 20 ms for
/// 4,000 takes, and 1.4 s for 200,000 in 330 MB.)
#[derive(Debug)]
pub struct LibraryCheck<'a> {
    db: &'a AppDatabase,
    damage: OnceCell<Option<String>>,
}

impl<'a> LibraryCheck<'a> {
    /// A look at [db] for one pass.
    pub fn new(db: &'a AppDatabase) -> Self {
        LibraryCheck {
            db,
            damage: OnceCell::new(),
        }
    }

    /// Fails with [`Error::Damaged`] when the library is damaged, or can't be
    /// read: then no file may move or go. Logged the first time.
    pub fn passed(&self) -> Result<()> {
        let damage = self.damage.get_or_init(|| {
            let read = self.db.with_conn(|c| {
                check_tables(c, SYNCED_TABLES)?;
                check_tables(c, BOOKKEEPING_TABLES)?;
                check_origin(c)
            });
            let damage = match read.err()? {
                Error::Damaged(damage) => damage,
                unread => unread.to_string(),
            };
            DiagnosticsLog::instance().log(
                "persistence",
                &format!("the library is damaged ({damage}); no file is moved or deleted by it"),
            );
            Some(damage)
        });
        match damage {
            None => Ok(()),
            Some(damage) => Err(Error::Damaged(damage.clone())),
        }
    }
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
    let origin = Connection::open(origin)?;
    let tables: Vec<String> = origin
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table'")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    check_tables(&origin, &tables)
}

/// Fails when one of [tables] is damaged, saying what SQLite found first.
///
/// `integrity_check`, not `quick_check`: only the former holds each row
/// against its index entries. Of 99 single flipped bits that hid a take in use
/// from the sweeps, the latter reported 6 and the former 75; the foreign keys,
/// which every connection enforces, the other 24, a clip whose asset's id
/// changed. Nothing reported holds what the user wrote.
fn check_tables(conn: &Connection, tables: &[impl AsRef<str>]) -> Result<()> {
    for table in tables {
        let table = table.as_ref();
        let sql = format!("PRAGMA integrity_check(\"{table}\")");
        let found: String = conn.query_row(&sql, [], |r| r.get(0))?;
        if found != "ok" {
            // One finding to a line, under a heading in stars.
            let first = found.lines().find(|l| !l.starts_with("***"));
            let first = first.unwrap_or("damaged");
            return Err(Error::Damaged(format!("{table}: {first}")));
        }
        let sql = format!("PRAGMA foreign_key_check(\"{table}\")");
        if conn.prepare(&sql)?.exists([])? {
            return Err(Error::Damaged(format!("{table}: a row it names is gone")));
        }
    }
    Ok(())
}
