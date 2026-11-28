//! Which clip each note and technique marker of a practice belongs to, kept
//! on this device between openings (`note_owners/<practice id>.json` in the
//! app's settings storage): what a dragged clip carries and what a deleted
//! clip takes (the detail view model's `ClipOwners`). Kept only in memory,
//! each opening decided it again by where the marks lay, so a clip left over
//! another clip's notes took them on its next drag or delete after a
//! relaunch.
//!
//! It is local on purpose. The store syncs notes and markers between
//! devices, and a new synced field would bump the record's schema, which
//! older peers quarantine. Another device, with no document of its own,
//! decides by where the marks lie, as this one does for a practice it never
//! opened: accepted.
//!
//! The document holds, per kind ("notes", "markers"), one entry per mark:
//! `{"track": <take id>, "mark": <mark id>, "clip": <clip id>}` for a mark on
//! a clip, `{"track", "mark", "silence": [<clip ids>]}` for one in silence.
//! Every entry is checked again as the practice loads, so a stale or wrong
//! one only falls back to where the mark lies.
//!
//! The store keeps a second document per practice the same way, local for
//! the same reason (`view_state/<practice id>.json`): the arrange as the
//! user left it, which takes are folded out and the lanes each shows, and
//! the loop with its region (`SongPracticeDetailViewModel::view_state`).
//! Forgotten as the app quit or the page was left, the user found every
//! take folded and the loop off each time they came back to a practice.

use std::io;
use std::sync::Arc;

use serde_json::{Map, Value};
use vocara_model::diagnostics::DiagnosticsLog;
use vocara_services::app_settings_service::SettingsStorage;

use super::kept_docs::KeptDocs;

const COLLECTION: &str = "note_owners";

/// The arrange's view of each practice (see the module docs).
const VIEW_COLLECTION: &str = "view_state";

/// The documents of every practice opened on this device.
pub struct NoteOwnerStore {
    docs: Arc<KeptDocs>,
    views: Arc<KeptDocs>,
}

impl NoteOwnerStore {
    /// The documents kept in `storage`.
    pub fn new(storage: Arc<dyn SettingsStorage>) -> Self {
        Self {
            docs: KeptDocs::new(Arc::clone(&storage), COLLECTION, "note-owners"),
            views: KeptDocs::new(storage, VIEW_COLLECTION, "view-state"),
        }
    }

    /// Documents kept in memory only (a test's services).
    pub fn in_memory() -> Self {
        Self {
            docs: KeptDocs::in_memory(COLLECTION, "note-owners"),
            views: KeptDocs::in_memory(VIEW_COLLECTION, "view-state"),
        }
    }

    /// The arrange's view kept for `practice_id`, as [`read`](Self::read)
    /// reads the owners.
    pub fn read_view(&self, practice_id: &str) -> Option<Map<String, Value>> {
        if !usable(practice_id) {
            return None;
        }
        match self.views.read(practice_id) {
            Ok(doc) => doc,
            Err(e) => {
                DiagnosticsLog::instance().log("view-state", &format!("unreadable: {}", e.kind()));
                None
            }
        }
    }

    /// Keeps the arrange's view of `practice_id`, as [`keep`](Self::keep)
    /// keeps the owners.
    pub fn keep_view(&self, practice_id: &str, doc: Map<String, Value>) {
        if usable(practice_id) {
            self.views.put(practice_id, doc);
        }
    }

    /// The document kept for `practice_id`; `None` when there is none, or it
    /// cannot be read (the marks then go by where they lie). Blocking: the
    /// practice's load reads it off the UI thread.
    pub fn read(&self, practice_id: &str) -> Option<Map<String, Value>> {
        if !usable(practice_id) {
            return None;
        }
        match self.docs.read(practice_id) {
            Ok(doc) => doc,
            Err(e) => {
                DiagnosticsLog::instance().log("note-owners", &format!("unreadable: {}", e.kind()));
                None
            }
        }
    }

    /// Keeps `doc` for `practice_id`, written a moment later off the UI
    /// thread.
    pub fn keep(&self, practice_id: &str, doc: Map<String, Value>) {
        if usable(practice_id) {
            self.docs.put(practice_id, doc);
        }
    }

    /// Removes the document of `practice_id` (a deleted practice), the same
    /// way.
    pub fn forget(&self, practice_id: &str) {
        if usable(practice_id) {
            self.docs.remove(practice_id);
            self.views.remove(practice_id);
        }
    }

    /// Writes what is still waiting. Blocking (the quit calls it off the UI
    /// thread).
    pub fn flush(&self) -> io::Result<()> {
        let views = self.views.flush();
        self.docs.flush().and(views)
    }
}

/// Whether `practice_id` can name a file of its own: the store's ids are
/// UUIDs, and anything else (a separator, a dot) could reach outside the
/// collection's folder.
fn usable(practice_id: &str) -> bool {
    !practice_id.is_empty()
        && practice_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(test)]
mod tests {
    use super::super::kept_docs::testing::MemoryStorage;
    use super::*;

    #[test]
    fn a_kept_document_is_read_back_written_and_forgotten() {
        let storage = Arc::new(MemoryStorage::default());
        let store = NoteOwnerStore::new(storage.clone());
        assert_eq!(store.read("p1"), None);
        let mut doc = Map::new();
        doc.insert("notes".into(), Value::Array(Vec::new()));
        store.keep("p1", doc.clone());
        assert_eq!(store.read("p1"), Some(doc.clone()));
        store.flush().unwrap();
        assert_eq!(storage.doc("note_owners", "p1"), Some(doc));
        store.forget("p1");
        assert_eq!(store.read("p1"), None);
        store.flush().unwrap();
        assert_eq!(storage.doc("note_owners", "p1"), None);
    }

    #[test]
    fn an_id_that_cannot_name_a_file_keeps_nothing() {
        let storage = Arc::new(MemoryStorage::default());
        let store = NoteOwnerStore::new(storage.clone());
        for id in ["", "../settings/dock", "a/b", "a.b"] {
            store.keep(id, Map::new());
            assert_eq!(store.read(id), None, "{id}");
        }
        store.flush().unwrap();
        assert!(storage.0.lock().unwrap().is_empty());
    }
}
