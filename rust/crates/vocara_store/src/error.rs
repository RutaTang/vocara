//! The store's one error type (see PORTING.md, Conventions).
//!
//! Each variant stands for the Dart exception the ported code threw in the
//! same place, so callers can still tell the cases apart.

use crate::db::disagreement::Changed;
use crate::sync::hlc::HlcDriftError;

/// Everything the store can fail with.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A SQLite failure (Dart: `SqliteException`).
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),

    /// A file system failure (Dart: `FileSystemException`).
    #[error(transparent)]
    Io(#[from] std::io::Error),

    /// A row a table refuses before it reaches SQLite: the checks drift ran
    /// in code, such as the 26..=36 character id (Dart:
    /// `InvalidDataException`).
    #[error("invalid data: {0}")]
    InvalidData(String),

    /// A caller passed a value the API refuses (Dart: `ArgumentError`).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    /// An operation ran in a state that forbids it (Dart: `StateError`).
    #[error("bad state: {0}")]
    State(String),

    /// A save of something that has been deleted meanwhile (Dart:
    /// `StateError`).
    #[error("bad state: {0}")]
    Deleted(String),

    /// The library's database is damaged, or could not be checked for it.
    #[error("the library is damaged: {0}")]
    Damaged(String),

    /// Damage changed some of the library's rows: their indexes have other
    /// values, or they have one that can't be. The user says what to do.
    #[error("damage changed {} rows", .0.len())]
    Disagrees(Vec<Changed>),

    /// The library was not changed, because there was no room for a copy of
    /// it first, or none could be written.
    #[error("no copy of the library could be made ({bytes} bytes are needed): {cause}")]
    NotBackedUp {
        /// How much room it takes.
        bytes: u64,
        /// Why it could not be written, when that is known.
        why: Option<Unwritable>,
        /// The failure as text.
        cause: String,
    },

    /// Nothing is deleted or moved in the library unasked, as it was damaged
    /// or put back from a copy (see [`crate::db::hold`]).
    #[error("the library is held until a repair")]
    Held,

    /// Another program has the library locked.
    #[error("another program is using the library")]
    InUse,

    /// Text that does not parse (Dart: `FormatException`).
    #[error("format error: {0}")]
    Format(String),

    /// A schema migration failed; the original database is untouched (Dart:
    /// `MigrationException`).
    #[error("MigrationException: {message}{}", cause.as_ref().map(|c| format!(" ({c})")).unwrap_or_default())]
    Migration {
        /// What failed.
        message: String,
        /// The underlying failure, when there was one.
        cause: Option<Box<Error>>,
    },

    /// A remote HLC implausibly far in the future (Dart:
    /// `HlcDriftException`).
    #[error(transparent)]
    HlcDrift(#[from] HlcDriftError),
}

/// Why the library can't be written to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unwritable {
    /// Its folder, a file in it or the disk it is on lets nothing be written.
    ReadOnly,
    /// The disk is full.
    NoRoom,
}

impl Error {
    /// Why the library could not be written to, when that is what failed.
    pub fn unwritable(&self) -> Option<Unwritable> {
        use rusqlite::ErrorCode;
        use std::io::ErrorKind;
        match self {
            Error::Sqlite(e) => match e.sqlite_error_code()? {
                ErrorCode::ReadOnly => Some(Unwritable::ReadOnly),
                ErrorCode::DiskFull => Some(Unwritable::NoRoom),
                _ => None,
            },
            Error::Io(e) => match e.kind() {
                ErrorKind::ReadOnlyFilesystem | ErrorKind::PermissionDenied => {
                    Some(Unwritable::ReadOnly)
                }
                ErrorKind::StorageFull | ErrorKind::QuotaExceeded => Some(Unwritable::NoRoom),
                _ => None,
            },
            Error::NotBackedUp { why, .. } => *why,
            Error::Migration { cause, .. } => cause.as_ref()?.unwritable(),
            _ => None,
        }
    }

    /// Whether the library is damaged: a part of its file can't be read, or
    /// is not what it should be.
    pub fn damaged(&self) -> bool {
        use rusqlite::ErrorCode;
        match self {
            Error::Sqlite(e) => matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
            ),
            Error::Damaged(_) => true,
            Error::Migration { cause, .. } => cause.as_ref().is_some_and(|c| c.damaged()),
            _ => false,
        }
    }

    /// Whether something in a row can't be read as what it should be, which a
    /// repair looks for. A value that is missing isn't, as nothing can tell it.
    pub fn unread(&self) -> bool {
        use rusqlite::types::Type;
        match self {
            Error::Format(_) => true,
            Error::Sqlite(rusqlite::Error::InvalidColumnType(_, _, found)) => *found != Type::Null,
            _ => false,
        }
    }

    /// Whether another program has the library locked.
    pub fn in_use(&self) -> bool {
        use rusqlite::ErrorCode;
        match self {
            Error::Sqlite(e) => matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
            ),
            Error::InUse => true,
            Error::Migration { cause, .. } => cause.as_ref().is_some_and(|c| c.in_use()),
            _ => false,
        }
    }

    /// A [`Error::Migration`] with no underlying cause.
    pub fn migration(message: impl Into<String>) -> Self {
        Error::Migration {
            message: message.into(),
            cause: None,
        }
    }
}

/// The store's result type.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_write_says_whether_there_is_no_room_or_no_leave() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let write = |conn: &rusqlite::Connection| {
            let failed = conn.execute("INSERT INTO t VALUES (zeroblob(100000))", []);
            Error::from(failed.unwrap_err())
        };
        let full = rusqlite::Connection::open(&path).unwrap();
        full.execute_batch("CREATE TABLE t (b); PRAGMA max_page_count = 3")
            .unwrap();
        assert_eq!(write(&full).unwritable(), Some(Unwritable::NoRoom));
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY;
        let read_only = rusqlite::Connection::open_with_flags(&path, flags).unwrap();
        assert_eq!(write(&read_only).unwritable(), Some(Unwritable::ReadOnly));

        let io = |kind: std::io::ErrorKind| Error::from(std::io::Error::from(kind)).unwritable();
        use std::io::ErrorKind::{NotFound, PermissionDenied, StorageFull};
        assert_eq!(io(StorageFull), Some(Unwritable::NoRoom));
        assert_eq!(io(PermissionDenied), Some(Unwritable::ReadOnly));
        assert_eq!(io(NotFound), None);
        let query = full.execute("INSERT INTO nowhere VALUES (1)", []);
        assert_eq!(Error::from(query.unwrap_err()).unwritable(), None);
    }
}
