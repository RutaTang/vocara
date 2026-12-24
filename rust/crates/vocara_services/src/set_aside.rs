//! Recordings a crash left behind with nowhere to go back to: boot recovery
//! ([`crate::persistence`]) moves each into the library's `recovered` folder,
//! under a name that says what it is, and the app tells the user, who can get
//! at the file.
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

/// A recording kept in [`RECOVERED_DIR`] that the user has not been told of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetAside {
    /// Where the file is.
    pub path: PathBuf,
    /// The technique it was recorded for; `None` when the library holds none.
    pub title: Option<String>,
    /// When its recording started.
    pub recorded_at: DateTime,
}

/// Moves the staged recording [file] of [title] into [root]'s
/// [`RECOVERED_DIR`]. On an error it is where it was.
pub(crate) fn set_aside(root: &Path, file: &Path, title: Option<&str>) -> io::Result<SetAside> {
    let dir = root.join(RECOVERED_DIR);
    fs::create_dir_all(&dir)?;
    let recorded_at = recorded_at(file);
    let kept = SetAside {
        path: free_name(&dir, file, title, &recorded_at),
        title: title.map(str::to_string),
        recorded_at,
    };
    let note = note_of(&kept.path);
    let moved = write_note(&note, &kept).and_then(|()| fs::rename(file, &kept.path));
    if let Err(e) = moved {
        let _ = fs::remove_file(&note);
        return Err(e);
    }
    durable_fs::fsync_dir(&dir);
    Ok(kept)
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
        "title": kept.title,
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
    SetAside {
        title: body["title"].as_str().map(str::to_string),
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
fn free_name(dir: &Path, file: &Path, title: Option<&str>, at: &DateTime) -> PathBuf {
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
        let name = AudioExporter::file_name(title.unwrap_or("Technique"), &item, &source, &suffix);
        let path = dir.join(name);
        if fs::symlink_metadata(&path).is_err() {
            return path;
        }
        n += 1;
        suffix = format!(" ({n})");
    }
}
