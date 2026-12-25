//! Holding a damaged library's tables against their indexes, which have each
//! row's id and what it belongs to a second time.
//!
//! An index with an entry for a row that isn't there tells of one that is
//! lost, and one with another value of a row that a bit of either changed. An
//! index made again from its table tells of neither any more: a song whose
//! row read as deleted was still listed, until the launch mended the index.

use std::collections::{HashMap, HashSet};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension};

use super::schema::{ALL_TABLES, SYNCED_TABLES};
use crate::error::Result;

/// A row that has another value in one of its table's indexes.
#[derive(Debug, Clone, PartialEq)]
pub struct Changed {
    pub(super) table: String,
    /// The row's id, as its table has it.
    pub(super) id: String,
    pub(super) column: String,
    /// The index's value, where that is clearly the right one.
    pub(super) was: Option<Value>,
    /// What the row is, for the user.
    pub said: String,
}

impl Changed {
    /// Whether a repair puts back what the index has.
    pub fn can_be_put_back(&self) -> bool {
        self.was.is_some()
    }
}

/// What the indexes have that their tables don't.
#[derive(Debug, Default)]
pub(super) struct Disagreement {
    /// Whether one has a row that is gone.
    pub(super) rows_are_gone: bool,
    pub(super) changed: Vec<Changed>,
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
    let mut found = Disagreement::default();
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
                found.rows_are_gone = true;
                continue;
            };
            if *row == entry || !told.insert(rowid) {
                continue;
            }
            for (column, (row, entry)) in columns.iter().zip(row.iter().zip(&entry)) {
                if row == entry {
                    continue;
                }
                let right = judge.right(&table, rowid, column, row, entry)?;
                if right != Some(Right::Row) {
                    found.changed.push(Changed {
                        id: id_of(conn, &table, rowid)?,
                        column: column.clone(),
                        was: (right == Some(Right::Index)).then(|| entry.clone()),
                        said: said_of(conn, &table, rowid)?,
                        table: table.clone(),
                    });
                }
            }
        }
    }
    Ok(found)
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
    let values = (1..=columns).map(|i| r.get(i));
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
                let other: Option<String> = self.conn.query_row(&sql, [rowid], |r| r.get(0))?;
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
            let logged = logged.query_map([table], |r| r.get(0))?;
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
        "SELECT +\"{column}\" FROM \"{table}\" NOT INDEXED WHERE typeof(+\"{column}\") = 'text'"
    ))?;
    let all = all.query_map([], |r| r.get(0))?;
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
    Ok(conn.query_row(&sql, [rowid], |r| r.get(0))?)
}

/// What the row [id] of [table] is, and of what, for the user: "a clip of
/// “Take 2” of “Song”".
pub fn describe(conn: &Connection, table: &str, id: &str) -> Result<String> {
    let sql = format!("SELECT rowid FROM \"{table}\" WHERE id = ?");
    said_of(conn, table, conn.query_row(&sql, [id], |r| r.get(0))?)
}

/// What the row [rowid] of [table] is, and of what, for the user: "the take
/// “Take 2” of “Song”".
pub(super) fn said_of(conn: &Connection, table: &str, rowid: i64) -> Result<String> {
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
        _ => return Ok("an audio file".to_string()),
    };
    let sub = |sql: &str| match sql {
        "NULL" => sql.to_string(),
        select => format!("({select})"),
    };
    let names = format!(
        "SELECT {name}, {}, {} FROM \"{table}\" r NOT INDEXED WHERE rowid = ?",
        sub(owner),
        sub(its_owner)
    );
    let names = conn.query_row(&names, [rowid], |r| {
        Ok([r.get(0)?, r.get(1)?, r.get::<_, Option<String>>(2)?])
    });
    let [name, owner, its_owner] = names.optional()?.unwrap_or_default();
    let kind = match table {
        "tracks" => conn
            .query_row(
                "SELECT kind FROM tracks NOT INDEXED WHERE rowid = ?",
                [rowid],
                |r| r.get(0),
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
    if let Some(owner) = owner {
        said.push_str(&format!(" of \u{201c}{owner}\u{201d}"));
    }
    if let Some(its_owner) = its_owner {
        said.push_str(&format!(" of \u{201c}{its_owner}\u{201d}"));
    }
    Ok(said)
}
