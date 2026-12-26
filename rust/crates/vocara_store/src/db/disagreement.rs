//! Holding a damaged library's tables against their indexes, which have each
//! row's id and what it belongs to a second time.
//!
//! An index with an entry for a row that isn't there tells of one that is
//! lost, and one with another value of a row that a bit of either changed. An
//! index made again from its table tells of neither any more: a song whose
//! row read as deleted was still listed, until the launch mended the index.
//!
//! What no index has, a row can tell itself: one flipped bit has SQLite read
//! "none" as 0, where Vocara never writes one, or a text as bytes, or makes it
//! no UTF-8. A clip deleted at 0 was gone, and its take silent.
//!
//! The log of changes has what neither does: each row's last write. Four takes
//! were deleted, that was undone, and the drive lost the page their clips were
//! written to last: they read as deleted, and their audio was swept.
//!
//! And the index that gives a song one backing track can have a deleted one,
//! for which SQLite's check says nothing: no other could be saved.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OptionalExtension};

use super::rows::{text, text_in, value, Column};
use super::schema::{ALL_TABLES, SYNCED_TABLES};
use crate::error::{Error, Result};
use crate::sync::sync_state_store::SyncStateStore;
use crate::sync::sync_writer::op;

/// A row that has another value in one of its table's indexes, or one that it
/// can't have.
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    pub(super) table: String,
    /// The row's id, as its table has it.
    pub(super) id: String,
    pub(super) column: String,
    /// What it was, the index's value for one, where that is clear.
    pub(super) was: Option<Value>,
    /// What the row is, for the user.
    pub said: String,
}

impl Changed {
    /// Whether a repair puts back what was there.
    pub fn can_be_put_back(&self) -> bool {
        self.was.is_some() && !self.lacks_letters()
    }

    /// Whether it puts back a text of which not every letter can be read.
    pub fn lacks_letters(&self) -> bool {
        matches!(&self.was, Some(Value::Text(text)) if text.contains(char::REPLACEMENT_CHARACTER))
    }
}

/// What the indexes and the log of changes have that the tables don't, and
/// what of the tables can't be.
#[derive(Debug, Default)]
pub(super) struct Disagreement {
    /// Whether a row is gone, or its last change is.
    pub(super) may_lack: bool,
    pub(super) changed: Vec<Changed>,
}

impl Disagreement {
    fn tells_of(&self, table: &str, id: &str, column: &str) -> bool {
        let mut changed = self.changed.iter();
        changed.any(|c| (&*c.table, &*c.id, &*c.column) == (table, id, column))
    }
}

type Row = Vec<Value>;

/// Holds the tables of what the user made against their indexes, as far as
/// those can be read. An index whose own value is clearly the wrong one says
/// nothing about its table.
pub(super) fn disagreement(conn: &Connection) -> Result<Disagreement> {
    // One of only some rows has nothing in it that another doesn't have.
    let mut found = conn.prepare(
        "SELECT name, tbl_name FROM sqlite_schema WHERE type = 'index' \
         AND (sql IS NULL OR sql NOT LIKE '% WHERE %')",
    )?;
    let found = found.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let indexes = found.collect::<rusqlite::Result<Vec<(String, String)>>>()?;
    let mut judge = Judge::new(conn);
    let lost = lost_writes(conn)?;
    // Of these it is clear what they were, whatever an index has.
    let mut found = Disagreement {
        changed: misread(conn)?,
        ..Disagreement::default()
    };
    for row in deleted_since(conn, &lost.rows)? {
        if !found.tells_of(&row.table, &row.id, &row.column) {
            found.changed.push(row);
        }
    }
    for (index, table) in indexes {
        if !SYNCED_TABLES.contains(&table.as_str()) {
            continue;
        }
        let mut columns = conn.prepare("SELECT name FROM pragma_index_info(?) ORDER BY seqno")?;
        let columns = columns.query_map([&index], |r| r.get(0))?;
        let columns = columns.collect::<rusqlite::Result<Vec<String>>>()?;
        let rows = all_of(conn, &table, &columns)?;
        let mut told = HashSet::new();
        for (rowid, entry) in entries(conn, &table, &index, &columns)? {
            let Some(row) = rows.get(&rowid) else {
                found.may_lack = true;
                continue;
            };
            if *row == entry || !told.insert(rowid) {
                continue;
            }
            for (column, (row, entry)) in columns.iter().zip(row.iter().zip(&entry)) {
                if row == entry {
                    continue;
                }
                let id = id_of(conn, &table, rowid)?;
                if found.tells_of(&table, &id, column) {
                    continue;
                }
                let right = judge.right(&table, rowid, column, row, entry)?;
                if right != Some(Right::Row) {
                    found.changed.push(Changed {
                        id,
                        column: column.clone(),
                        was: (right == Some(Right::Index)).then(|| entry.clone()),
                        said: said_of(conn, &table, rowid)?,
                        table: table.clone(),
                    });
                }
            }
        }
    }
    // One whose id changed isn't gone.
    let has_another_id = |lost: &LostWrite| {
        let mut ids = found.changed.iter().filter(|c| c.column == "id");
        ids.any(|c| c.table == lost.table && c.was == Some(Value::Text(lost.id.clone())))
    };
    found.may_lack |= lost.entries || !lost.rows.iter().all(has_another_id);
    // Where that index can't be read, it is made again all the same.
    let in_slots = deleted_in_a_slot(conn).unwrap_or_default();
    let put_back = |id: &String| found.tells_of("tracks", id, "deleted_at");
    found.may_lack |= !in_slots.iter().all(put_back);
    Ok(found)
}

/// Fails when a row of what the user made can't be as it reads, or it and the
/// log of changes aren't of the same writes: what SQLite's own check finds
/// nothing wrong with.
pub(super) fn look_at_the_rows(conn: &Connection) -> Result<()> {
    if let Some(row) = misread(conn)?.first() {
        let found = format!("{}: a row can't be as it reads", row.table);
        return Err(Error::Damaged(found));
    }
    if !deleted_in_a_slot(conn)?.is_empty() {
        let deleted = "tracks: the index of the backing tracks has a deleted one";
        return Err(Error::Damaged(deleted.to_string()));
    }
    let lost = lost_writes(conn)?;
    if let Some(LostWrite { table, .. }) = lost.rows.first() {
        return Err(Error::Damaged(format!(
            "{table}: a row's last write isn't the one logged last"
        )));
    }
    match lost.entries {
        true => Err(Error::Damaged(
            "oplog: the last entries are gone".to_string(),
        )),
        false => Ok(()),
    }
}

/// The ids of the deleted tracks that the index of the songs' backing tracks
/// and originals has. One of the two is of a lost write; no other track can be
/// saved in the place of such a one.
fn deleted_in_a_slot(conn: &Connection) -> Result<Vec<String>> {
    let has_slots = "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'ux_track_slot')";
    if !conn.query_row(has_slots, [], |r| r.get(0))? {
        return Ok(Vec::new());
    }
    // Of the index alone, which has only live ones.
    let mut slots = conn.prepare(
        "SELECT rowid FROM tracks INDEXED BY ux_track_slot \
         WHERE deleted_at IS NULL AND kind IN ('accompaniment', 'reference')",
    )?;
    let slots = slots.query_map([], |r| r.get(0))?;
    let row = "SELECT id FROM tracks WHERE rowid = ? AND deleted_at IS NOT NULL";
    let mut row = conn.prepare(row)?;
    let mut deleted = Vec::new();
    for rowid in slots.collect::<rusqlite::Result<Vec<i64>>>()? {
        deleted.extend(
            row.query_row([rowid], |r| Column::read(r, "id"))
                .optional()?,
        );
    }
    Ok(deleted)
}

/// The tables of what the user made that the library has. An older version's
/// can lack one.
fn there(conn: &Connection) -> Result<Vec<&'static str>> {
    let mut there = Vec::new();
    for &table in SYNCED_TABLES {
        if conn.table_exists(None::<&str>, table)? {
            there.push(table);
        }
    }
    Ok(there)
}

/// The rows of what the user made with a value that one flipped bit made of
/// another. Bytes, and what is no UTF-8, were a text. A 0 was "none", for a
/// text and for the end of a note, where SQLite's own check finds it, and for
/// the time of a deletion: no Vocara wrote a 0 there, whatever the clock was.
/// (It wrote times before the row was made, as the clock can have been set
/// back since.)
fn misread(conn: &Connection) -> Result<Vec<Changed>> {
    let mut changed = Vec::new();
    for table in there(conn)? {
        let mut columns = conn.prepare(
            "SELECT name, type = 'TEXT', \"notnull\" = 0 FROM pragma_table_info(?) \
             WHERE type = 'TEXT' OR name IN ('deleted_at', 'end_ms')",
        )?;
        let columns = columns.query_map([table], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let columns = columns.collect::<rusqlite::Result<Vec<(String, bool, bool)>>>()?;
        let names: Vec<&str> = columns.iter().map(|(name, ..)| &**name).collect();
        let mut rows = conn.prepare(&format!(
            "SELECT rowid, \"{}\" FROM \"{table}\" NOT INDEXED",
            names.join("\", \"")
        ))?;
        let mut rows = rows.query([])?;
        while let Some(row) = rows.next()? {
            for (i, (column, is_text, can_be_none)) in columns.iter().enumerate() {
                let was = match row.get_ref(i + 1)? {
                    ValueRef::Integer(0) if *can_be_none => Value::Null,
                    ValueRef::Text(text) if std::str::from_utf8(text).is_ok() => continue,
                    ValueRef::Text(text) | ValueRef::Blob(text) if *is_text => {
                        Value::Text(text_in(column, text).into_owned())
                    }
                    _ => continue,
                };
                let rowid = row.get(0)?;
                changed.push(Changed {
                    table: table.to_string(),
                    id: id_of(conn, table, rowid)?,
                    column: column.clone(),
                    was: Some(was),
                    said: said_of(conn, table, rowid)?,
                });
            }
        }
    }
    Ok(changed)
}

/// What the drive lost of the library, as its log of changes tells.
#[derive(Default)]
pub(super) struct Lost {
    pub(super) rows: Vec<LostWrite>,
    /// Whether the last entries of the log are gone.
    pub(super) entries: bool,
}

/// A row whose last write isn't the one that the log of changes has last.
pub(super) struct LostWrite {
    pub(super) table: &'static str,
    pub(super) id: String,
    /// The number of a row that reads as deleted, where the log has a later
    /// write that was no deletion.
    reads_deleted: Option<i64>,
}

/// Holds the rows of what the user made against the log of changes, as far as
/// that can be read. A save writes a row and its entry at once, with the same
/// stamp, and the log keeps each row's last one. Only a sync writes rows
/// without an entry and clears entries away, so where there ever was one,
/// this tells nothing.
pub(super) fn lost_writes(conn: &Connection) -> Result<Lost> {
    /// The last entry of a row: its number, stamp and kind.
    type Last = (i64, String, String);
    let mut last: HashMap<String, HashMap<String, Last>> = HashMap::new();
    if !conn.table_exists(None::<&str>, "oplog")? {
        return Ok(Lost::default());
    }
    let synced = "SELECT EXISTS (SELECT 1 FROM sync_state NOT INDEXED WHERE +\"key\" = ?)";
    let synced = conn.query_row(synced, [SyncStateStore::TRANSPORT_SEEN_KEY], |r| r.get(0));
    if synced.unwrap_or(false) {
        return Ok(Lost::default());
    }
    let mut last_seq = 0;
    let mut is_whole = false;
    for way in ["ASC", "DESC"] {
        let mut log = conn.prepare(&format!(
            "SELECT seq, entity_table, entity_id, hlc_packed, op FROM oplog NOT INDEXED \
             ORDER BY seq {way}"
        ))?;
        let mut log = log.query([])?;
        is_whole = loop {
            let entry = match log.next() {
                Ok(Some(entry)) => entry,
                Ok(None) => break true,
                Err(_) => break false,
            };
            let seq = entry.get(0)?;
            last_seq = last_seq.max(seq);
            let (Some(table), Some(id), Some(stamp), Some(op)) = (
                text(entry, "entity_table")?,
                text(entry, "entity_id")?,
                text(entry, "hlc_packed")?,
                text(entry, "op")?,
            ) else {
                continue;
            };
            if !last.contains_key(&*table) {
                last.insert(table.to_string(), HashMap::new());
            }
            let of_the_table = last.get_mut(&*table).expect("just inserted");
            if of_the_table.get(&*id).is_none_or(|(held, ..)| *held < seq) {
                let is_last = (seq, stamp.to_string(), op.to_string());
                of_the_table.insert(id.to_string(), is_last);
            }
        };
        if is_whole {
            break;
        }
    }
    // SQLite keeps the number of the last one in a table of its own.
    let numbered = "SELECT seq FROM sqlite_sequence WHERE name = 'oplog'";
    let numbered = conn.query_row(numbered, [], |r| r.get::<_, i64>(0));
    let mut lost = Lost {
        rows: Vec::new(),
        entries: is_whole && numbered.is_ok_and(|numbered| numbered > last_seq),
    };

    for table in there(conn)? {
        let Some(mut last) = last.remove(table) else {
            continue;
        };
        let mut rows = conn.prepare(&format!(
            "SELECT id, hlc_packed, rowid, deleted_at IS NOT NULL FROM \"{table}\" NOT INDEXED"
        ))?;
        let mut rows = rows.query([])?;
        // Those there that their last entry isn't of, with the number of one
        // that is behind it and reads as deleted.
        let mut others = HashMap::new();
        while let Some(row) = rows.next()? {
            let id = text(row, "id")?.unwrap_or_default();
            let Some((_, stamp, _)) = last.get(&*id) else {
                continue;
            };
            let of_the_row = text(row, "hlc_packed")?.unwrap_or_default();
            match (*of_the_row).cmp(&**stamp) {
                // Its entry may be among those that can't be read.
                Ordering::Greater if is_whole => {
                    others.insert(id.to_string(), None);
                }
                Ordering::Greater | Ordering::Equal => {
                    last.remove(&*id);
                }
                Ordering::Less => {
                    let deleted: bool = row.get(3)?;
                    let number = deleted.then(|| row.get(2)).transpose()?;
                    others.insert(id.to_string(), number);
                }
            }
        }
        let mut last: Vec<(String, Last)> = last.into_iter().collect();
        last.sort_by_key(|(_, (seq, ..))| *seq);
        lost.rows.extend(last.into_iter().map(|(id, (_, _, last))| {
            let number = others.remove(&id).unwrap_or_default();
            LostWrite {
                table,
                id,
                reads_deleted: number.filter(|_| last != op::TOMBSTONE),
            }
        }));
    }
    Ok(lost)
}

/// Those of the [lost] writes that brought a deleted row back.
fn deleted_since(conn: &Connection, lost: &[LostWrite]) -> Result<Vec<Changed>> {
    let mut changed = Vec::new();
    for LostWrite {
        table,
        id,
        reads_deleted,
        ..
    } in lost
    {
        let Some(rowid) = *reads_deleted else {
            continue;
        };
        // A song has one backing track and one original.
        let taken = "SELECT EXISTS (SELECT 1 FROM tracks r NOT INDEXED JOIN tracks o NOT INDEXED \
                     ON +o.practice_id = r.practice_id AND +o.kind = r.kind \
                     WHERE r.rowid = ? AND r.kind IN ('accompaniment', 'reference') \
                     AND +o.deleted_at IS NULL)";
        if *table == "tracks" && conn.query_row(taken, [rowid], |r| r.get(0))? {
            continue;
        }
        changed.push(Changed {
            table: table.to_string(),
            id: id.clone(),
            column: "deleted_at".to_string(),
            was: Some(Value::Null),
            said: said_of(conn, table, rowid)?,
        });
    }
    Ok(changed)
}

/// The [columns] of all rows of [table], by rowid, read past its indexes.
fn all_of(conn: &Connection, table: &str, columns: &[String]) -> Result<HashMap<i64, Row>> {
    let of = columns.join("\", \"");
    let mut rows = conn.prepare(&format!(
        "SELECT rowid, \"{of}\" FROM \"{table}\" NOT INDEXED"
    ))?;
    let rows = rows.query_map([], |r| read(r, columns.len()))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// What [index] has of the [columns] of [table], as far as it can be read
/// from either end.
fn entries(
    conn: &Connection,
    table: &str,
    index: &str,
    columns: &[String],
) -> Result<Vec<(i64, Row)>> {
    let mut all = Vec::new();
    // Of no more columns than the index has, or the table would be read.
    let of = columns.join("\", \"");
    for way in ["ASC", "DESC"] {
        let order = columns.join(&format!("\" {way}, \""));
        let mut told = conn.prepare(&format!(
            "SELECT rowid, \"{of}\" FROM \"{table}\" INDEXED BY \"{index}\" \
             ORDER BY \"{order}\" {way}, rowid {way}"
        ))?;
        let mut told = told.query([])?;
        let whole = loop {
            match told.next() {
                Ok(Some(entry)) => all.extend(read(entry, columns.len())),
                Ok(None) => break true,
                Err(_) => break false,
            }
        };
        if whole {
            break;
        }
    }
    Ok(all)
}

fn read(r: &rusqlite::Row<'_>, columns: usize) -> rusqlite::Result<(i64, Row)> {
    let values = (1..=columns).map(|i| value(r, i));
    Ok((r.get(0)?, values.collect::<rusqlite::Result<_>>()?))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Right {
    Row,
    Index,
}

/// Tells which of two values of a row is right, from what else the library
/// has.
struct Judge<'a> {
    conn: &'a Connection,
    /// The ids each table has, and those that others name in it, once asked.
    ids: HashMap<String, HashSet<String>>,
    named: HashMap<String, HashSet<String>>,
}

impl<'a> Judge<'a> {
    fn new(conn: &'a Connection) -> Self {
        Judge {
            conn,
            ids: HashMap::new(),
            named: HashMap::new(),
        }
    }

    /// Which of two values of the [column] in the row [rowid] of [table] is
    /// right, if only one of them can be.
    fn right(
        &mut self,
        table: &str,
        rowid: i64,
        column: &str,
        row: &Value,
        index: &Value,
    ) -> Result<Option<Right>> {
        let (row, index) = match column {
            "id" => {
                // The index's can be another row's by now.
                let taken = is_in(self.ids_of(table)?, index);
                let named = self.named_in(table)?;
                (is_in(named, row), is_in(named, index) && !taken)
            }
            "deleted_at" | "updated_at" => (is_a_time(row), is_a_time(index)),
            // A file is named after its content.
            "content_hash" | "local_rel_path" => {
                let other = match column {
                    "content_hash" => "local_rel_path",
                    _ => "content_hash",
                };
                let sql = format!("SELECT \"{other}\" FROM \"{table}\" WHERE rowid = ?");
                let other: Option<String> = self
                    .conn
                    .query_row(&sql, [rowid], |r| Column::read(r, other))?;
                let fits = |value: &Value| match (value, &other) {
                    (Value::Text(value), Some(other)) => {
                        value.contains(other.as_str()) || other.contains(value.as_str())
                    }
                    _ => false,
                };
                (fits(row), fits(index))
            }
            _ => match parent_of(self.conn, table, column)? {
                Some(parent) => {
                    let ids = self.ids_of(&parent)?;
                    (is_in(ids, row), is_in(ids, index))
                }
                None => return Ok(None),
            },
        };
        Ok(match (row, index) {
            (true, false) => Some(Right::Row),
            (false, true) => Some(Right::Index),
            _ => None,
        })
    }

    fn ids_of(&mut self, table: &str) -> Result<&HashSet<String>> {
        if !self.ids.contains_key(table) {
            let ids = texts(self.conn, table, "id")?;
            self.ids.insert(table.to_string(), ids);
        }
        Ok(&self.ids[table])
    }

    /// The ids that the rows of other tables name in [table], and the log of
    /// its changes.
    fn named_in(&mut self, table: &str) -> Result<&HashSet<String>> {
        if !self.named.contains_key(table) {
            let logged = "SELECT entity_id FROM oplog NOT INDEXED WHERE +entity_table = ?";
            let mut logged = self.conn.prepare(logged)?;
            // As far as it can be read: it is made again if it can't.
            let logged = logged.query_map([table], |r| Column::read(r, "entity_id"))?;
            let mut named: HashSet<String> = logged.map_while(|id| id.ok()).collect();
            for child in ALL_TABLES {
                for (column, parent) in references(self.conn, child)? {
                    if parent == table {
                        named.extend(texts(self.conn, child, &column)?);
                    }
                }
            }
            self.named.insert(table.to_string(), named);
        }
        Ok(&self.named[table])
    }
}

/// Whether [value] is no time, or one that Vocara can have written: between
/// 2001 and 2200.
fn is_a_time(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Integer(ms) => (978_307_200_000..7_258_118_400_000).contains(ms),
        _ => false,
    }
}

fn is_in(all: &HashSet<String>, value: &Value) -> bool {
    matches!(value, Value::Text(value) if all.contains(value))
}

/// Every text in the [column] of [table], read past its indexes.
fn texts(conn: &Connection, table: &str, column: &str) -> Result<HashSet<String>> {
    let mut all = conn.prepare(&format!(
        "SELECT +\"{column}\" AS \"{column}\" FROM \"{table}\" NOT INDEXED \
         WHERE typeof(+\"{column}\") = 'text'"
    ))?;
    let all = all.query_map([], |r| Column::read(r, column))?;
    Ok(all.collect::<rusqlite::Result<_>>()?)
}

/// The columns of [table] that name a row of another, with that one.
fn references(conn: &Connection, table: &str) -> Result<Vec<(String, String)>> {
    let mut all = conn.prepare("SELECT \"from\", \"table\" FROM pragma_foreign_key_list(?)")?;
    let all = all.query_map([table], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(all.collect::<rusqlite::Result<_>>()?)
}

fn parent_of(conn: &Connection, table: &str, column: &str) -> Result<Option<String>> {
    let mut all = references(conn, table)?.into_iter();
    Ok(all
        .find(|(from, _)| from == column)
        .map(|(_, parent)| parent))
}

fn id_of(conn: &Connection, table: &str, rowid: i64) -> Result<String> {
    let sql = format!("SELECT id FROM \"{table}\" WHERE rowid = ?");
    Ok(conn.query_row(&sql, [rowid], |r| Column::read(r, "id"))?)
}

/// What the row [id] of [table] is, and of what, for the user: "a clip of
/// “Take 2” of “Song”".
pub fn describe(conn: &Connection, table: &str, id: &str) -> Result<String> {
    let sql = format!("SELECT rowid FROM \"{table}\" WHERE id = ?");
    said_of(conn, table, conn.query_row(&sql, [id], |r| r.get(0))?)
}

/// What the row [id] of [table] is, for the user, apart from what it is of:
/// "the take “Take 2”", "“Song”".
pub fn describe_apart(
    conn: &Connection,
    table: &str,
    id: &str,
) -> Result<(String, Option<String>)> {
    let sql = format!("SELECT rowid FROM \"{table}\" WHERE id = ?");
    said_apart(conn, table, conn.query_row(&sql, [id], |r| r.get(0))?)
}

/// What the row [rowid] of [table] is, and of what, for the user: "the take
/// “Take 2” of “Song”".
pub(super) fn said_of(conn: &Connection, table: &str, rowid: i64) -> Result<String> {
    Ok(match said_apart(conn, table, rowid)? {
        (what, Some(of)) => format!("{what} of {of}"),
        (what, None) => what,
    })
}

fn said_apart(conn: &Connection, table: &str, rowid: i64) -> Result<(String, Option<String>)> {
    let song = "SELECT title FROM practices NOT INDEXED WHERE +id = r.practice_id";
    let take = "SELECT t.display_name, p.title FROM tracks t NOT INDEXED LEFT JOIN \
                practices p NOT INDEXED ON +p.id = +t.practice_id WHERE +t.id = r.track_id";
    let take_name = take.replace(", p.title", "");
    let take_song = take.replace("t.display_name, ", "");
    let technique = "SELECT name FROM techniques NOT INDEXED WHERE +id = r.technique_id";
    let none = "NULL";
    let (what, name, owner, its_owner) = match table {
        "practices" => ("the song", "title", none, none),
        "techniques" => ("the technique", "name", none, none),
        "tracks" => ("the take", "display_name", song, none),
        "interpretations" => ("the interpretation", "name", song, none),
        "fx_buses" => ("the bus", "name", song, none),
        "clips" => ("a clip", none, take_name.as_str(), take_song.as_str()),
        "practice_notes" => ("a note", none, take_name.as_str(), take_song.as_str()),
        "technique_markers" => ("a marker", none, take_name.as_str(), take_song.as_str()),
        "technique_media" => ("an example", none, technique, none),
        _ => return Ok(("an audio file".to_string(), None)),
    };
    let names = format!(
        "SELECT {name} AS name, ({owner}) AS owner, ({its_owner}) AS its_owner \
         FROM \"{table}\" r NOT INDEXED WHERE rowid = ?"
    );
    let names = conn.query_row(&names, [rowid], |r| {
        let name = |column| <Option<String>>::read(r, column);
        Ok([name("name")?, name("owner")?, name("its_owner")?])
    });
    let [name, owner, its_owner] = names.optional()?.unwrap_or_default();
    let kind = match table {
        "tracks" => conn
            .query_row(
                "SELECT kind FROM tracks NOT INDEXED WHERE rowid = ?",
                [rowid],
                |r| Column::read(r, "kind"),
            )
            .optional()?,
        _ => None::<String>,
    };
    let mut said = match kind.as_deref() {
        Some("accompaniment") => "the backing track",
        Some("reference") => "the original",
        _ => what,
    }
    .to_string();
    if let Some(name) = name {
        said.push_str(&format!(" \u{201c}{name}\u{201d}"));
    }
    let owners = [owner, its_owner].into_iter().flatten();
    let owners: Vec<String> = owners.map(|o| format!("\u{201c}{o}\u{201d}")).collect();
    Ok((said, (!owners.is_empty()).then(|| owners.join(" of "))))
}
