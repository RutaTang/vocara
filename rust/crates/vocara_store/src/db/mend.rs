//! Mending a library whose indexes are damaged and whose tables are whole.
//!
//! What the user made is in the tables. An index only finds it, and can be
//! made again from its table, but until then a row missing from it is gone
//! for whatever looks through it: a song shows no takes, and a repair takes
//! every clip for one whose take was deleted.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, TransactionBehavior};

use super::backup::{back_up, copy_pages};
use super::library_check::look_through;
use crate::error::{Error, Result};

/// The file a library is put together in again, beside it.
const REBUILT_NAME: &str = "vocara.rebuilding.db";

/// Makes the indexes of the library at [library] again from its tables, after
/// a copy of it, whose path it returns. Fails, with the library as it was,
/// when a table is damaged too, or may be.
pub(super) fn mend(library: &Path) -> Result<PathBuf> {
    let folder = library.parent().unwrap_or(Path::new(""));
    let mut conn = Connection::open(library)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch("PRAGMA fullfsync = ON")?;
    tables_are_whole(&conn)?;
    let backup = back_up(&conn, folder)?;
    // SQLite gives up on an index with a page it can't read, as it can't tell
    // which pages to free. A library put together anew has no such page.
    if reindex(&mut conn).is_err() {
        let rebuilt = folder.join(REBUILT_NAME);
        let done = rebuild(&mut conn, library, &rebuilt);
        let _ = remove(&rebuilt);
        done?;
    }
    Ok(backup)
}

/// Fails when a table is damaged, or has fewer rows than one of its indexes
/// names, or not the row that others name: the entries are then all that tells
/// of what it lost, and an index made again from the table would not.
fn tables_are_whole(conn: &Connection) -> Result<()> {
    // Each index by its root page, with its table, and whether it has only
    // some of the table's rows.
    let mut indexes: HashMap<i64, (String, String, bool)> = HashMap::new();
    let mut found = conn.prepare(
        "SELECT rootpage, name, tbl_name, sql IS NOT NULL AND sql LIKE '% WHERE %' \
         FROM sqlite_schema WHERE type = 'index'",
    )?;
    let mut rows = found.query([])?;
    while let Some(r) = rows.next()? {
        indexes.insert(r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?));
    }

    // Its findings on the pages come first, each under the root page of the
    // table or index it is in ("Tree 11 page 92: …"). Only an index that
    // can't be read ends the list with an error.
    let mut findings = conn.prepare("PRAGMA integrity_check(1000000)")?;
    let mut rows = findings.query([])?;
    while let Ok(Some(row)) = rows.next() {
        let found: String = row.get(0)?;
        for line in found.lines() {
            let Some(tree) = line.strip_prefix("Tree ") else {
                continue;
            };
            let root = tree.split(' ').next().and_then(|n| n.parse().ok());
            if !root.is_some_and(|root| indexes.contains_key(&root)) {
                return Err(Error::Damaged(line.to_string()));
            }
        }
    }

    for (index, table, _) in indexes.values().filter(|(.., partial)| !partial) {
        // COUNT(*) would count whichever index is the smallest.
        let count = |by: &str| {
            let sql = format!("SELECT COUNT(rowid) FROM \"{table}\" {by}");
            conn.query_row(&sql, [], |r| r.get::<_, i64>(0))
        };
        let held = count("NOT INDEXED")?;
        if count(&format!("INDEXED BY \"{index}\"")).is_ok_and(|named| named > held) {
            return Err(Error::Damaged(format!("{table}: rows are lost")));
        }
    }

    let mut names = conn.prepare(
        "SELECT t.name, f.\"from\", f.\"table\", i.name FROM sqlite_schema t \
         JOIN pragma_foreign_key_list(t.name) f \
         JOIN sqlite_schema i ON i.tbl_name = f.\"table\" AND i.type = 'index' AND i.sql IS NULL \
         WHERE t.type = 'table'",
    )?;
    let mut names = names.query([])?;
    while let Some(r) = names.next()? {
        let (table, column, named): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let index: String = r.get(3)?;
        // By the index alone, which has the ids, and by the table's rows: an
        // `IN` over a bare column looks in the index, whatever it is told.
        let lost = format!(
            "SELECT 1 FROM \"{table}\" t NOT INDEXED WHERE t.\"{column}\" IS NOT NULL \
             AND t.\"{column}\" NOT IN (SELECT +id FROM \"{named}\" NOT INDEXED) \
             AND EXISTS (SELECT 1 FROM \"{named}\" n INDEXED BY \"{index}\" \
             WHERE n.id = t.\"{column}\")"
        );
        if conn.prepare(&lost)?.exists([]).is_ok_and(|lost| lost) {
            return Err(Error::Damaged(format!("{named}: a row's id has changed")));
        }
    }
    Ok(())
}

/// Fails when the library is damaged, or what its indexes said before they
/// were made again has shown a table to be: an asset whose file is not named
/// after its content has one of the two changed.
fn is_whole(conn: &Connection) -> Result<()> {
    look_through(conn)?;
    let sql = "SELECT 1 FROM assets WHERE instr(local_rel_path, content_hash) = 0";
    if conn.prepare(sql)?.exists([])? {
        return Err(Error::Damaged("assets: a file of another name".to_string()));
    }
    Ok(())
}

fn reindex(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("REINDEX")?;
    is_whole(&tx)?;
    Ok(tx.commit()?)
}

/// Copies every row of the library at [library], which [conn] has open, into
/// a new file at [rebuilt], and puts that in its place once it is whole.
fn rebuild(conn: &mut Connection, library: &Path, rebuilt: &Path) -> Result<()> {
    remove(rebuilt)?;
    let number =
        |c: &Connection, pragma| c.pragma_query_value(None, pragma, |r| r.get::<_, i64>(0));
    let version = number(conn, "data_version")?;
    let new = Connection::open(rebuilt)?;
    new.pragma_update(None, "page_size", number(conn, "page_size")?)?;
    // The tables come in no order that keeps every reference, and a row may
    // name one that is gone.
    new.execute_batch("PRAGMA foreign_keys = OFF; PRAGMA synchronous = OFF")?;
    let library = library
        .to_str()
        .ok_or_else(|| Error::InvalidArgument(format!("not a UTF-8 path: {library:?}")))?;
    new.execute("ATTACH ? AS damaged", [library])?;
    let made = |kind: &str| -> Result<Vec<(String, String)>> {
        let sql = "SELECT name, sql FROM damaged.sqlite_schema \
                   WHERE type = ? AND sql IS NOT NULL ORDER BY rowid";
        let mut found = new.prepare(sql)?;
        let found = found.query_map([kind], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(found.collect::<rusqlite::Result<_>>()?)
    };
    let tables = made("table")?;
    let indexes = made("index")?;
    new.execute_batch("BEGIN")?;
    // SQLite makes this one itself, with the first table that needs it.
    let its_own = "sqlite_sequence";
    for (_, sql) in tables.iter().filter(|(name, _)| name != its_own) {
        new.execute_batch(sql)?;
    }
    // Filled by the oplog's rows by now, with what it held cleared first.
    let last = |(name, _): &&(String, String)| name == its_own;
    let in_order = tables.iter().filter(|t| !last(t));
    for (name, _) in in_order.chain(tables.iter().filter(last)) {
        new.execute(&format!("DELETE FROM main.\"{name}\""), [])?;
        // In order and past the indexes, or SQLite copies those as they are.
        let rows = format!("SELECT * FROM damaged.\"{name}\" NOT INDEXED ORDER BY rowid");
        new.execute(&format!("INSERT INTO main.\"{name}\" {rows}"), [])?;
        let count = |of: &str| {
            let sql = format!("SELECT COUNT(rowid) FROM {of}.\"{name}\" NOT INDEXED");
            new.query_row(&sql, [], |r| r.get::<_, i64>(0))
        };
        if count("main")? != count("damaged")? {
            return Err(Error::Damaged(format!("{name}: rows are lost")));
        }
    }
    for (_, sql) in &indexes {
        new.execute_batch(sql)?;
    }
    new.pragma_update(None, "user_version", number(conn, "user_version")?)?;
    new.execute_batch("COMMIT; DETACH damaged")?;
    is_whole(&new)?;
    if number(conn, "data_version")? != version {
        return Err(Error::State("the library changed meanwhile".to_string()));
    }
    copy_pages(&new, conn)?;
    look_through(conn)
}

fn remove(file: &Path) -> Result<()> {
    match fs::remove_file(file) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
