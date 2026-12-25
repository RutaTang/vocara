//! Recordings a crash left behind that boot recovery ([`crate::persistence`])
//! cannot bring back: a take or an example whose song or technique the
//! library never held, and one that cannot be read, or failed to come back
//! launch after launch. It moves each into
//! the library's `recovered` folder, under a name that says what it is, and
//! the app tells the user, who can get at the file.
//!
//! Nothing in Vocara clears that folder: what is in it is the only copy of a
//! recording. A note beside each file (`.<file name>.json`) says that the user
//! has not been told of it yet. It is written before the file moves and goes
//! once they have ([`acknowledge`]), so a launch that ends first tells them at
//! the next one.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use vocara_model::util::dart_date_time::DateTime;
use vocara_model::util::id::minted_at_ms;
use vocara_store::db::durable_fs;

use crate::audio_exporter::AudioExporter;

/// The folder's name inside the library directory.
pub const RECOVERED_DIR: &str = "recovered";

/// What a recording was made as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// A take of a song.
    Take,
    /// An example of a technique.
    Example,
}

/// A recording kept in [`RECOVERED_DIR`] that the user has not been told of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetAside {
    /// Where the file is.
    pub path: PathBuf,
    pub made_as: Recorded,
    /// The song or the technique it was recorded for; `None` when the library
    /// never held it.
    pub title: Option<String>,
    /// Whether the library never held that, rather than the recording having
    /// failed to come back.
    pub homeless: bool,
    /// When its recording started.
    pub recorded_at: DateTime,
}

/// Moves the staged recording [file] into [root]'s [`RECOVERED_DIR`];
/// [made_as] and [title] are as in [`SetAside`]. On an error it is where it
/// was.
pub(crate) fn set_aside(
    root: &Path,
    file: &Path,
    made_as: Recorded,
    title: Option<&str>,
) -> io::Result<()> {
    let dir = root.join(RECOVERED_DIR);
    fs::create_dir_all(&dir)?;
    let recorded_at = recorded_at(file);
    let kept = SetAside {
        path: free_name(&dir, file, title.unwrap_or(made_as.unnamed()), &recorded_at),
        made_as,
        title: title.map(str::to_string),
        homeless: title.is_none(),
        recorded_at,
    };
    let note = note_of(&kept.path);
    let moved = write_note(&note, &kept).and_then(|()| fs::rename(file, &kept.path));
    if let Err(e) = moved {
        let _ = fs::remove_file(&note);
        return Err(e);
    }
    durable_fs::fsync_dir(&dir);
    Ok(())
}

impl Recorded {
    /// How a file is named whose song or technique has no name to give.
    fn unnamed(self) -> &'static str {
        match self {
            Recorded::Take => "Song",
            Recorded::Example => "Technique",
        }
    }
}

/// The recordings in [root]'s [`RECOVERED_DIR`] the user has not been told
/// of, oldest first. A note whose file is gone (moved or deleted by the user,
/// or never moved here: the launch ended between the two) goes.
pub(crate) fn untold(root: &Path) -> Vec<SetAside> {
    let Ok(entries) = fs::read_dir(root.join(RECOVERED_DIR)) else {
        return Vec::new();
    };
    let mut kept: Vec<SetAside> = entries
        .flatten()
        .filter_map(|entry| {
            let note = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let file = name.strip_prefix('.')?.strip_suffix(".json")?;
            let path = note.with_file_name(file);
            if !path.is_file() {
                let _ = fs::remove_file(&note);
                return None;
            }
            Some(read_note(&note, path))
        })
        .collect();
    kept.sort_by(|a, b| {
        let at = |k: &SetAside| k.recorded_at.micros_since_epoch();
        at(a).cmp(&at(b)).then_with(|| a.path.cmp(&b.path))
    });
    kept
}

/// The user has been told of [kept]: no later launch says it again.
pub fn acknowledge(kept: &[SetAside]) {
    for one in kept {
        let _ = fs::remove_file(note_of(&one.path));
    }
}

/// The note beside [path].
fn note_of(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.json"))
}

fn write_note(note: &Path, kept: &SetAside) -> io::Result<()> {
    let body = json!({
        "take": kept.made_as == Recorded::Take,
        "title": kept.title,
        "homeless": kept.homeless,
        "recordedAt": kept.recorded_at.to_utc().to_iso8601_string(),
    });
    let mut out = File::create(note)?;
    out.write_all(body.to_string().as_bytes())?;
    out.sync_all()
}

/// What [note] says of [path]. One that cannot be read still stands for a
/// recording nobody was told of: it is told without its name.
fn read_note(note: &Path, path: PathBuf) -> SetAside {
    let body: Value = fs::read(note)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let recorded_at = body["recordedAt"].as_str().and_then(DateTime::try_parse);
    let is = |key: &str| body[key].as_bool().unwrap_or_default();
    SetAside {
        made_as: if is("take") {
            Recorded::Take
        } else {
            Recorded::Example
        },
        title: body["title"].as_str().map(str::to_string),
        homeless: is("homeless"),
        recorded_at: recorded_at.map_or_else(|| modified_at(&path), |at| at.to_local()),
        path,
    }
}

/// When the recording [file] started: a recorder names its file by a ULID
/// minted then. Any other file, by its last change.
fn recorded_at(file: &Path) -> DateTime {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    name.get(..26)
        .and_then(minted_at_ms)
        .and_then(|ms| DateTime::from_millis_since_epoch(ms, false))
        .unwrap_or_else(|| modified_at(file))
}

fn modified_at(file: &Path) -> DateTime {
    fs::metadata(file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| DateTime::from_millis_since_epoch(d.as_millis() as i64, false))
        .unwrap_or_else(DateTime::now)
}

/// "Twang - Recording 2026-12-24 10.42.wav", or the first of "... (2)",
/// "... (3)" that is free.
fn free_name(dir: &Path, file: &Path, title: &str, at: &DateTime) -> PathBuf {
    let item = format!(
        "Recording {:04}-{:02}-{:02} {:02}.{:02}",
        at.year(),
        at.month(),
        at.day(),
        at.hour(),
        at.minute()
    );
    let source = file.to_string_lossy();
    let mut suffix = String::new();
    let mut n = 1;
    loop {
        let name = AudioExporter::file_name(title, &item, &source, &suffix);
        let path = dir.join(name);
        if fs::symlink_metadata(&path).is_err() {
            return path;
        }
        n += 1;
        suffix = format!(" ({n})");
    }
}
