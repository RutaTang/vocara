//! Documents the song screen keeps in the app's settings storage between
//! runs (the dock's layout, `settings/dock.json`; which clip each note
//! belongs to, `note_owners/<practice>.json`), written a moment after they
//! change and off the UI thread: a burst of changes (a resize drag, the
//! settles of a few edits in a row) shares one write. The quit writes what
//! is still waiting ([`KeptDocs::flush`]), so a change made just before it
//! is not lost.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value};
use vocara_model::diagnostics::DiagnosticsLog;
use vocara_services::app_settings_service::SettingsStorage;

/// How long a change waits before it is written.
pub const SAVE_DELAY: Duration = Duration::from_millis(400);

/// A document waiting to be written.
enum Due {
    Write(Map<String, Value>),
    Remove,
}

/// The documents of one collection of the settings storage.
pub struct KeptDocs {
    /// Where they are kept; `None` keeps them in memory only (a test's).
    storage: Option<Arc<dyn SettingsStorage>>,
    collection: &'static str,
    /// What the diagnostics log calls them.
    tag: &'static str,
    /// The documents not written yet, the newest of each.
    due: Mutex<HashMap<String, Due>>,
    /// Whether a write is waiting to run.
    scheduled: AtomicBool,
    /// Held by each write and each read, so the last one written is the
    /// last one kept, and a read never finds the storage from before a
    /// write under way.
    order: Mutex<()>,
}

impl KeptDocs {
    /// The documents of `collection` in `storage`.
    pub fn new(
        storage: Arc<dyn SettingsStorage>,
        collection: &'static str,
        tag: &'static str,
    ) -> Arc<Self> {
        Arc::new(Self::with(Some(storage), collection, tag))
    }

    /// Documents kept in memory only, none yet: what is kept is read back
    /// but never written.
    pub fn in_memory(collection: &'static str, tag: &'static str) -> Arc<Self> {
        Arc::new(Self::with(None, collection, tag))
    }

    fn with(
        storage: Option<Arc<dyn SettingsStorage>>,
        collection: &'static str,
        tag: &'static str,
    ) -> Self {
        Self {
            storage,
            collection,
            tag,
            due: Mutex::new(HashMap::new()),
            scheduled: AtomicBool::new(false),
            order: Mutex::new(()),
        }
    }

    fn lock_due(&self) -> MutexGuard<'_, HashMap<String, Due>> {
        self.due.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Document `id` as kept: the one waiting to be written, else the
    /// storage's. Blocking. An error when it is there but cannot be read.
    pub fn read(&self, id: &str) -> io::Result<Option<Map<String, Value>>> {
        let _turn = self.order.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(due) = self.lock_due().get(id) {
            return Ok(match due {
                Due::Write(doc) => Some(doc.clone()),
                Due::Remove => None,
            });
        }
        match &self.storage {
            Some(storage) => storage.read(self.collection, id),
            None => Ok(None),
        }
    }

    /// Keeps `doc` as document `id` (at once: the next read finds it) and
    /// has it written [`SAVE_DELAY`] later.
    pub fn put(self: &Arc<Self>, id: &str, doc: Map<String, Value>) {
        self.schedule(id, Due::Write(doc));
    }

    /// Removes document `id`, the same way.
    pub fn remove(self: &Arc<Self>, id: &str) {
        self.schedule(id, Due::Remove);
    }

    /// Has the documents waiting written [`SAVE_DELAY`] later, off the UI
    /// thread, unless a write is already waiting (it will write this one).
    fn schedule(self: &Arc<Self>, id: &str, due: Due) {
        self.lock_due().insert(id.to_string(), due);
        if self.storage.is_none() || self.scheduled.swap(true, Ordering::SeqCst) {
            return;
        }
        let docs = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name(format!("{}-save", self.tag))
            .spawn(move || {
                std::thread::sleep(SAVE_DELAY);
                if let Err(e) = docs.flush() {
                    DiagnosticsLog::instance().log(docs.tag, &format!("not saved: {}", e.kind()));
                }
            });
        if spawned.is_err() {
            self.scheduled.store(false, Ordering::SeqCst);
        }
    }

    /// Writes every document waiting now. Blocking. One that fails stays
    /// waiting (reads still find it), unless a newer one was kept meanwhile;
    /// the first failure is returned. Nothing to write for documents in
    /// memory.
    pub fn flush(&self) -> io::Result<()> {
        let _turn = self.order.lock().unwrap_or_else(|e| e.into_inner());
        // A document kept from here on waits for a write of its own.
        self.scheduled.store(false, Ordering::SeqCst);
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        let due: Vec<(String, Due)> = self.lock_due().drain().collect();
        let mut first_error = None;
        for (id, doc) in due {
            let written = match &doc {
                Due::Write(json) => storage.write(self.collection, &id, json),
                Due::Remove => storage.remove(self.collection, &id),
            };
            if let Err(e) = written {
                self.lock_due().entry(id).or_insert(doc);
                first_error.get_or_insert(e);
            }
        }
        first_error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use std::collections::HashMap;
    use std::io;
    use std::sync::Mutex;

    use serde_json::{Map, Value};
    use vocara_services::app_settings_service::SettingsStorage;

    /// A settings storage in memory, as the app's keeps it on disk.
    #[derive(Default)]
    pub struct MemoryStorage(pub Mutex<HashMap<String, Map<String, Value>>>);

    impl MemoryStorage {
        /// Document `<collection>/<id>`, as kept.
        pub fn doc(&self, collection: &str, id: &str) -> Option<Map<String, Value>> {
            self.0
                .lock()
                .unwrap()
                .get(&format!("{collection}/{id}"))
                .cloned()
        }
    }

    impl SettingsStorage for MemoryStorage {
        fn read(&self, collection: &str, id: &str) -> io::Result<Option<Map<String, Value>>> {
            Ok(self.doc(collection, id))
        }

        fn write(&self, collection: &str, id: &str, json: &Map<String, Value>) -> io::Result<()> {
            self.0
                .lock()
                .unwrap()
                .insert(format!("{collection}/{id}"), json.clone());
            Ok(())
        }

        fn remove(&self, collection: &str, id: &str) -> io::Result<()> {
            self.0.lock().unwrap().remove(&format!("{collection}/{id}"));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::MemoryStorage;
    use super::*;

    fn doc(n: i64) -> Map<String, Value> {
        let mut doc = Map::new();
        doc.insert("n".into(), Value::from(n));
        doc
    }

    #[test]
    fn a_kept_document_is_read_back_at_once_and_written_by_the_flush() {
        let storage = Arc::new(MemoryStorage::default());
        let docs = KeptDocs::new(storage.clone(), "c", "test");
        docs.put("a", doc(1));
        docs.put("a", doc(2));
        assert_eq!(docs.read("a").unwrap(), Some(doc(2)), "before the write");
        docs.flush().unwrap();
        assert_eq!(storage.doc("c", "a"), Some(doc(2)), "the newest");
        docs.remove("a");
        assert_eq!(docs.read("a").unwrap(), None, "before the write");
        docs.flush().unwrap();
        assert_eq!(storage.doc("c", "a"), None);
    }

    #[test]
    fn a_kept_document_is_written_a_moment_later_without_a_flush() {
        let storage = Arc::new(MemoryStorage::default());
        let docs = KeptDocs::new(storage.clone(), "c", "test");
        docs.put("a", doc(1));
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while storage.doc("c", "a").is_none() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(storage.doc("c", "a"), Some(doc(1)));
    }

    #[test]
    fn a_document_that_could_not_be_removed_still_reads_as_removed() {
        struct Keeps(MemoryStorage);
        impl SettingsStorage for Keeps {
            fn read(&self, c: &str, id: &str) -> io::Result<Option<Map<String, Value>>> {
                self.0.read(c, id)
            }
            fn write(&self, c: &str, id: &str, json: &Map<String, Value>) -> io::Result<()> {
                self.0.write(c, id, json)
            }
        }
        let storage = Arc::new(Keeps(MemoryStorage::default()));
        let docs = KeptDocs::new(storage.clone(), "c", "test");
        docs.put("a", doc(1));
        docs.flush().unwrap();
        docs.remove("a");
        assert!(docs.flush().is_err());
        assert_eq!(docs.read("a").unwrap(), None);
        assert_eq!(storage.0.doc("c", "a"), Some(doc(1)));
    }
}
