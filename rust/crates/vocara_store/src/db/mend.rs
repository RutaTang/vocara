//! Mending a library whose indexes are damaged, or whose tables that Vocara
//! can make again are.
//!
//! What the user made is in the other tables. An index only finds it, and can
//! be made again from its table, but until then a row missing from it is gone
//! for whatever looks through it: a song shows no takes, and a repair takes
//! every clip for one whose take was deleted. The other way round, an index
//! that tells of a row its table doesn't have is all that is left of it.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, ErrorCode, TransactionBehavior};

use super::asset_store::AssetStore;
use super::backup::{as_before, back_up, copy_pages, let_old_ones_go, CopyOf};
use super::disagreement::{disagreement, lost_writes, said_of, Changed, Disagreement};
use super::hold::{self, Mended};
use super::library_check::look_through;
use super::rows::{value, Column};
use super::schema::SYNCED_TABLES;
use crate::error::{Error, Result};
use crate::sync::sync_state_store::SyncStateStore;
use crate::sync::sync_writer::op;

/// The file a library is put together in again, beside it.
const REBUILT_NAME: &str = "vocara.rebuilding.db";

/// The tables with nothing the user made in them, which Vocara goes on
/// without and fills again: the peaks of the waveforms, from the audio; and
/// what it keeps for a sync, which the log of changes is made again for from
/// the rows, and which a new pull brings again. Nothing writes
/// `recordings_inflight`, and `sqlite_sequence` numbers the log.
const MADE_AGAIN: [&str; 7] = [
    "waveform_cache",
    "recordings_inflight",
    "oplog",
    "sync_state",
    "sync_quarantine",
    "asset_sync",
    "sqlite_sequence",
];

/// Makes the indexes of the library at [library] again from its tables, after
/// a copy of it, and tells what that came to. Of the tables in [`MADE_AGAIN`]
/// it keeps what can be read. Fails, with the library as it was and no copy,
/// when another table can't be read, and with [`Error::Disagrees`] when a row
/// is not what an index has, unless the user [agreed]: then it puts back what
/// is clearly right.
pub(super) fn mend(library: &Path, agreed: bool) -> Result<Mended> {
    let folder = library.parent().unwrap_or(Path::new(""));
    let mut conn = Connection::open(library)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    // A row may name one that is gone.
    conn.execute_batch("PRAGMA fullfsync = ON; PRAGMA foreign_keys = OFF")?;
    let astray = tables_can_be_read(&conn)?;
    let Disagreement { may_lack, changed } = disagreement(&conn)?;
    if !changed.is_empty() && !agreed {
        return Err(Error::Disagrees(changed));
    }
    let older = older_versions(&conn)?;
    let made = back_up(&conn, folder, CopyOf::Damaged)?;
    at_step("copied");
    let (copy, is_new) = match as_before(&made) {
        Some(before) => (before, false),
        None => (made, true),
    };
    let name = copy.file_name().map(|name| name.to_string_lossy());
    let put_back = changed.iter().filter(|row| row.can_be_put_back());
    let said = older.iter().filter_map(|row| row.said.clone());
    let mended = Mended {
        // Where every page is in one file, whatever the library's -wal has.
        may_lack: may_lack || changed.iter().any(Changed::lacks_letters) || astray.held_rows(&copy),
        older_versions: said.collect(),
        put_back: put_back.map(|row| row.said.clone()).collect(),
        copy: name.map(|name| name.into_owned()),
    };
    // Before it is mended, as it tells of nothing after, if Vocara ends then.
    let told = hold::tell(folder, &mended).and_then(|before| {
        at_step("told");
        let done = make_whole(&mut conn, library, &older, &changed);
        if done.is_err() {
            let _ = hold::tell_as_before(folder, before);
        }
        done
    });
    // The next launch clears what is left.
    clear_half(folder);
    let is_anew = match told {
        Ok(is_anew) => is_anew,
        Err(e) => {
            if is_new {
                let _ = fs::remove_file(copy);
            }
            return Err(e);
        }
    };
    if is_anew {
        // It was written over by now: whatever this finds, the copy stays.
        look_through(&conn)?;
    }
    let untold = hold::untold(folder).and_then(|untold| untold.copy);
    let_old_ones_go(&copy, untold.as_deref());
    Ok(mended)
}

/// Makes the library [conn] has open, the one at [library], whole again: with
/// new indexes, without the [older] rows, and with what is to be put back of
/// the [changed] ones. Whether it was put together anew for that. A failure
/// leaves it as it was.
fn make_whole(
    conn: &mut Connection,
    library: &Path,
    older: &[OlderVersion],
    changed: &[Changed],
) -> Result<bool> {
    // SQLite gives up on an index with a page it can't read, as it can't tell
    // which pages to free, and on an id two rows have. A library put together
    // anew has neither.
    match older.is_empty().then(|| reindex(conn, changed)) {
        Some(Ok(())) => Ok(false),
        Some(Err(e)) if e.in_use() || e.unwritable().is_some() => Err(e),
        _ => {
            let rebuilt = library.with_file_name(REBUILT_NAME);
            rebuild(conn, library, &rebuilt, older, changed)?;
            Ok(true)
        }
    }
}

/// Gives the rows in [changed] back what they had, where that is clear.
fn put_back(conn: &Connection, changed: &[Changed]) -> Result<()> {
    // The ids last, as each row is found by the one it has.
    let (ids, others): (Vec<&Changed>, Vec<&Changed>) =
        changed.iter().partition(|row| row.column == "id");
    for row in others.into_iter().chain(ids) {
        if let Some(was) = &row.was {
            let Changed { table, column, .. } = row;
            // Its id may be what can't be read as it is.
            let mut ids = conn.prepare(&format!(
                "SELECT rowid, id FROM main.\"{table}\" NOT INDEXED"
            ))?;
            let ids = ids.query_map([], |r| Ok((r.get(0)?, String::read(r, "id")?)))?;
            let ids = ids.collect::<rusqlite::Result<Vec<(i64, String)>>>()?;
            let mut rows = ids.iter().filter(|(_, id)| *id == row.id);
            let (Some((rowid, _)), None) = (rows.next(), rows.next()) else {
                return Err(Error::Damaged(format!("{table}: no one row to put back")));
            };
            let sql = format!("UPDATE main.\"{table}\" SET \"{column}\" = ? WHERE rowid = ?");
            conn.execute(&sql, (was, rowid))?;
        }
    }
    Ok(())
}

thread_local! {
    static AT_STEP: RefCell<Option<StepHook>> = const { RefCell::new(None) };
}

/// See [`set_debug_at_step`].
pub type StepHook = Box<dyn Fn(&str)>;

/// Test-only: runs [hook] after each step of a mend made by this thread, with
/// the step's name.
pub fn set_debug_at_step(hook: Option<StepHook>) {
    AT_STEP.set(hook);
}

pub(super) fn at_step(name: &str) {
    AT_STEP.with_borrow(|hook| {
        if let Some(hook) = hook {
            hook(name);
        }
    });
}

/// The pages of the library's file that are in no table or index, and are not
/// listed as free either.
#[derive(Default)]
struct Astray {
    pages: Vec<u64>,
    /// Whether the list of the free ones is wrong.
    free_list: bool,
    /// Whether an index is damaged, or lacks what its table has: its own
    /// pages can be astray.
    of_an_index: bool,
    /// Whether a table that is made again is damaged, and its can.
    of_a_table_made_again: bool,
}

impl Astray {
    /// Whether one may have held rows of what the user made: all that tells of
    /// a write whose other pages were lost. [copy] is the library's.
    fn held_rows(&self, copy: &Path) -> bool {
        if self.of_a_table_made_again {
            return false;
        }
        let of_an_index = |page: &u64| {
            let kind = File::open(copy).and_then(|mut file| {
                let mut header = [0; 18];
                file.read_exact(&mut header)?;
                let size = u64::from(u16::from_be_bytes([header[16], header[17]]));
                file.seek(SeekFrom::Start((page - 1) * size))?;
                file.read_exact(&mut header[..1])?;
                Ok(header[0])
            });
            // How a page of an index starts, one between others or a leaf.
            matches!(kind, Ok(0x02 | 0x0A))
        };
        match self.of_an_index {
            true => !self.pages.iter().all(of_an_index),
            false => self.free_list || !self.pages.is_empty(),
        }
    }
}

/// Fails when a table that Vocara can't make again is damaged. Returns what
/// else is wrong with the pages.
fn tables_can_be_read(conn: &Connection) -> Result<Astray> {
    // By root page: whether it is of what the user made.
    let mut btrees: HashMap<i64, (String, bool)> = HashMap::new();
    let mut found =
        conn.prepare("SELECT rootpage, type, name FROM sqlite_schema WHERE rootpage")?;
    let mut rows = found.query([])?;
    while let Some(r) = rows.next()? {
        let name: String = r.get(2)?;
        let made_again = MADE_AGAIN.contains(&name.as_str());
        btrees.insert(r.get(0)?, (r.get(1)?, made_again));
    }

    // Its findings on the pages come first, each under the root page of the
    // table or index it is in ("Tree 11 page 92: …"), or of none ("Page 7:
    // never used", "Freelist: …"); then what each index lacks ("row 3 missing
    // from index …"). Only a table or index that can't be read ends the list
    // with an error.
    let mut findings = conn.prepare("PRAGMA integrity_check(1000000)")?;
    let mut rows = findings.query([])?;
    let mut astray = Astray::default();
    loop {
        let row = match rows.next().map_err(Error::from) {
            Err(e) if e.in_use() => return Err(e),
            Ok(None) => break,
            Err(_) => {
                astray.of_an_index = true;
                break;
            }
            Ok(Some(row)) => row.get::<_, String>(0)?,
        };
        for line in row.lines() {
            if let Some(tree) = line.strip_prefix("Tree ") {
                let root = tree.split(' ').next().and_then(|n| n.parse().ok());
                match root.and_then(|root: i64| btrees.get(&root)) {
                    Some((kind, _)) if kind == "index" => astray.of_an_index = true,
                    Some((_, true)) => astray.of_a_table_made_again = true,
                    _ => return Err(Error::Damaged(line.to_string())),
                }
            } else if let Some(page) = line.strip_prefix("Page ") {
                let page = page.split(':').next().and_then(|n| n.parse::<u64>().ok());
                astray.pages.extend(page);
            } else if line.starts_with("Freelist") {
                astray.free_list = true;
            } else if line.contains(" missing from index ") {
                astray.of_an_index = true;
            }
        }
    }
    Ok(astray)
}

/// A row left out of the library, as the same table has a newer version of
/// it.
struct OlderVersion {
    table: &'static str,
    rowid: i64,
    /// What it is, for the user, unless the one kept is the same.
    said: Option<String>,
}

/// The rows of what the user made whose id a newer row of the same table has
/// too: a save that didn't find a row in a damaged index left it, and wrote
/// the row anew. Of two alike, one. Fails when neither of two that differ is
/// the newer.
fn older_versions(conn: &Connection) -> Result<Vec<OlderVersion>> {
    let mut older = Vec::new();
    for &table in SYNCED_TABLES {
        // The table alone, whatever its indexes have: a `+` keeps SQLite from
        // looking the id up in one.
        let twice = format!(
            "SELECT +id AS id FROM \"{table}\" NOT INDEXED GROUP BY +id HAVING COUNT(*) > 1"
        );
        let mut twice = conn.prepare(&twice)?;
        let ids = twice.query_map([], |r| Column::read(r, "id"))?;
        for id in ids.collect::<rusqlite::Result<Vec<String>>>()? {
            let versions = format!(
                "SELECT rowid, hlc_packed, * FROM \"{table}\" NOT INDEXED WHERE +id = ? \
                 ORDER BY +hlc_packed DESC, rowid"
            );
            let mut versions = conn.prepare(&versions)?;
            let columns = 2..versions.column_count();
            let versions = versions.query_map([&id], |r| {
                let all = columns.clone().map(|i| value(r, i));
                let all = all.collect::<rusqlite::Result<_>>()?;
                Ok((r.get(0)?, Column::read(r, "hlc_packed")?, all))
            })?;
            let versions =
                versions.collect::<rusqlite::Result<Vec<(i64, String, Vec<Value>)>>>()?;
            let Some(((_, newest, kept), rest)) = versions.split_first() else {
                continue;
            };
            for (rowid, stamp, held) in rest {
                if stamp == newest && held != kept {
                    return Err(Error::Damaged(format!("{table}: two rows of the id {id}")));
                }
                let said = (held != kept).then(|| said_of(conn, table, *rowid));
                older.push(OlderVersion {
                    table,
                    rowid: *rowid,
                    said: said.transpose()?,
                });
            }
        }
    }
    Ok(older)
}

fn reindex(conn: &mut Connection, changed: &[Changed]) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    tx.execute_batch("REINDEX")?;
    put_back(&tx, changed)?;
    log_as_it_is(&tx)?;
    look_through(&tx)?;
    tx.commit()?;
    at_step("written back");
    Ok(())
}

/// Copies every row of the library at [library], which [conn] has open, but
/// those in [left_out], into a new file at [rebuilt], and puts that in its
/// place once it is whole.
fn rebuild(
    conn: &mut Connection,
    library: &Path,
    rebuilt: &Path,
    left_out: &[OlderVersion],
    changed: &[Changed],
) -> Result<()> {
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
    let mut cut_short = Vec::new();
    for (name, _) in in_order.chain(tables.iter().filter(last)) {
        new.execute(&format!("DELETE FROM main.\"{name}\""), [])?;
        if MADE_AGAIN.contains(&name.as_str()) {
            if !copy_what_can_be_read(conn, &new, name)? {
                cut_short.push(name.as_str());
            }
            continue;
        }
        let without = left_out.iter().filter(|row| row.table == name);
        let without: Vec<String> = without.map(|row| row.rowid.to_string()).collect();
        let rows = format!(
            "FROM damaged.\"{name}\" NOT INDEXED WHERE +rowid NOT IN ({})",
            without.join(", ")
        );
        // In order and past the indexes, or SQLite copies those as they are.
        let all = format!("INSERT INTO main.\"{name}\" SELECT * {rows} ORDER BY rowid");
        new.execute(&all, [])?;
    }
    put_back(&new, changed)?;
    for (_, sql) in &indexes {
        new.execute_batch(sql)?;
    }
    log_as_it_is(&new)?;
    if cut_short.contains(&"oplog") {
        log_changes_again(&new)?;
    }
    if cut_short.contains(&"sync_quarantine") {
        // From the start, as only the server has what was parked.
        let token = "DELETE FROM main.sync_state WHERE \"key\" = ?";
        new.execute(token, [SyncStateStore::CHANGE_TOKEN_KEY])?;
    }
    new.pragma_update(None, "user_version", number(conn, "user_version")?)?;
    new.execute_batch("COMMIT; DETACH damaged")?;
    look_through(&new)?;
    at_step("rebuilt");
    if number(conn, "data_version")? != version {
        return Err(Error::InUse);
    }
    copy_pages(&new, conn)?;
    at_step("written back");
    Ok(())
}

/// Copies the rows that can be read of the table [name], of [`MADE_AGAIN`],
/// from the library [damaged] into the one put together anew in [new].
/// Whether those are all. Read by a connection of its own: SQLite writes no
/// more in a transaction once one read in it met damage.
fn copy_what_can_be_read(damaged: &Connection, new: &Connection, name: &str) -> Result<bool> {
    let mut rows = BTreeSet::new();
    let mut all = true;
    for way in ["ASC", "DESC"] {
        let sql = format!("SELECT rowid FROM \"{name}\" NOT INDEXED ORDER BY rowid {way}");
        let mut found = damaged.prepare(&sql)?;
        for row in found.query_map([], |r| r.get::<_, i64>(0))? {
            match row {
                Ok(row) => rows.insert(row),
                Err(_) => {
                    all = false;
                    break;
                }
            };
        }
        if all {
            break;
        }
    }
    let mut read = damaged.prepare(&format!(
        "SELECT * FROM \"{name}\" NOT INDEXED WHERE rowid = ?"
    ))?;
    let columns = read.column_count();
    // The last written of two with one key.
    let mut write = new.prepare(&format!(
        "INSERT OR REPLACE INTO main.\"{name}\" VALUES ({})",
        vec!["?"; columns].join(", ")
    ))?;
    for row in rows {
        let values = read.query_row([row], |r| {
            let values = (0..columns).map(|i| value(r, i));
            values.collect::<rusqlite::Result<Vec<Value>>>()
        });
        let copied = values.and_then(|values| write.execute(params_from_iter(values)));
        match copied.map_err(|e| (e.sqlite_error_code(), e)) {
            Ok(_) => {}
            // Rows out of order are listed, and not found.
            Err((Some(ErrorCode::DatabaseCorrupt | ErrorCode::ConstraintViolation), _))
            | Err((_, rusqlite::Error::QueryReturnedNoRows)) => all = false,
            Err((_, e)) => return Err(e.into()),
        }
    }
    Ok(all)
}

/// Has the log of changes tell of each row that it has another write of as that
/// is now, or no more if it is gone. The user is told by then, and would be
/// again at every launch.
fn log_as_it_is(new: &Connection) -> Result<()> {
    let lost = lost_writes(new)?;
    for row in &lost.rows {
        let entries = "DELETE FROM main.oplog WHERE entity_table = ? AND entity_id = ?";
        new.execute(entries, [row.table, &row.id])?;
    }
    if lost.entries || !lost.rows.is_empty() {
        log_changes_again(new)?;
        // It has no entry of a row that is gone, which may have been its last.
        let numbered = "UPDATE main.sqlite_sequence SET seq = \
                        (SELECT COALESCE(MAX(seq), 0) FROM main.oplog) WHERE name = 'oplog'";
        new.execute(numbered, [])?;
    }
    Ok(())
}

/// Logs every row the log of changes has no entry for as changed, as its save
/// did: what no sync has sent yet. One that was sent is sent again, and
/// changes nothing there.
fn log_changes_again(new: &Connection) -> Result<()> {
    for &table in SYNCED_TABLES {
        let mut of_the_table = AssetStore::ASSET_REF_COLUMNS
            .iter()
            .filter(|c| c.table == table);
        let audio = of_the_table.next().map_or("NULL", |c| c.column);
        new.execute(
            &format!(
                "INSERT INTO main.oplog (entity_table, entity_id, op, hlc_packed, payload_hash, \
                 depends_on_asset_id, created_at) \
                 SELECT ?1, id, CASE WHEN deleted_at IS NULL THEN ?2 ELSE ?3 END, hlc_packed, '', \
                 CASE WHEN deleted_at IS NULL THEN {audio} END, hlc_wall FROM main.\"{table}\" r \
                 WHERE NOT EXISTS (SELECT 1 FROM main.oplog o \
                 WHERE o.entity_table = ?1 AND o.entity_id = r.id)"
            ),
            [table, op::UPDATE, op::TOMBSTONE],
        )?;
    }
    Ok(())
}

/// Removes what a Vocara that ended while it mended the library in [folder]
/// left there: as large as the library. Best-effort.
pub(super) fn clear_half(folder: &Path) {
    let _ = remove(&folder.join(REBUILT_NAME));
}

fn remove(file: &Path) -> Result<()> {
    let mut journal = file.as_os_str().to_owned();
    journal.push("-journal");
    for file in [file, Path::new(&journal)] {
        match fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}
