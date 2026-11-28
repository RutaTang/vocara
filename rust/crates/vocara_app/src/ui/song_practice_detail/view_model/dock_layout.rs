//! The bottom dock's layout as the user left it: whether it is open, its
//! height and its tab. A DAW keeps its layout, and the dock came back
//! closed on every practice opened and after every relaunch, its height
//! and tab lost. It is kept app-wide, not per practice, in
//! `settings/dock.json` beside the audio settings' `audio.json` and the
//! update answer's `updates.json` (the app's settings storage), and each
//! practice opens on it (`AnalysisCache::restore_dock`). The live mic is
//! not part of it: a practice never opens listening.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde_json::{Map, Value};
use vocara_model::diagnostics::DiagnosticsLog;
use vocara_services::app_settings_service::SettingsStorage;

use super::analysis_cache::DockTab;

/// Where the layout is kept: `settings/dock.json`.
const COLLECTION: &str = "settings";
const DOC: &str = "dock";
const K_OPEN: &str = "open";
const K_TAB: &str = "tab";
const K_HEIGHT: &str = "height";

/// How long a change waits before it is written: a resize drag's moves
/// within it share one write.
pub const SAVE_DELAY: Duration = Duration::from_millis(400);

/// The dock as the user left it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DockLayout {
    pub open: bool,
    pub tab: DockTab,
    /// The content's height as dragged (each tab holds it to its own least
    /// as it shows).
    pub height: f64,
}

impl DockLayout {
    /// A practice's dock before anything is kept (`AnalysisCache`'s own):
    /// closed, on the Summary, 300 px.
    pub const DEFAULT: DockLayout = DockLayout {
        open: false,
        tab: DockTab::AnalysisSummary,
        height: 300.0,
    };

    /// The document it is kept as.
    pub fn to_json(self) -> Map<String, Value> {
        let mut doc = Map::new();
        doc.insert(K_OPEN.to_string(), Value::Bool(self.open));
        doc.insert(
            K_TAB.to_string(),
            Value::String(self.tab.name().to_string()),
        );
        if let Some(height) = serde_json::Number::from_f64(self.height) {
            doc.insert(K_HEIGHT.to_string(), Value::Number(height));
        }
        doc
    }

    /// The layout `doc` keeps, each field read on its own: a missing or
    /// wrong-typed one is the default's, and a tab this build does not have
    /// (a later version's) is the Summary, which every practice has.
    pub fn from_json(doc: &Map<String, Value>) -> DockLayout {
        let d = DockLayout::DEFAULT;
        DockLayout {
            open: doc.get(K_OPEN).and_then(Value::as_bool).unwrap_or(d.open),
            tab: doc
                .get(K_TAB)
                .and_then(Value::as_str)
                .and_then(DockTab::from_name)
                .unwrap_or(d.tab),
            height: doc
                .get(K_HEIGHT)
                .and_then(Value::as_f64)
                .filter(|h| h.is_finite())
                .unwrap_or(d.height),
        }
    }
}

/// The layout kept for the app (one per run, shared by every practice).
pub struct DockLayoutStore {
    /// Where it is kept; `None` keeps it in memory only (a test's).
    storage: Option<Arc<dyn SettingsStorage>>,
    /// The layout as last read or kept: the outer `None` until it has been
    /// read, the inner while none ever was.
    layout: Mutex<Option<Option<DockLayout>>>,
    /// Whether a write is waiting to run.
    save_due: AtomicBool,
    /// Held by each write, so the last one written is the last one kept.
    save_order: Mutex<()>,
}

impl DockLayoutStore {
    /// The layout kept in `storage` (`settings/dock.json`), read from it the
    /// first time it is asked for.
    pub fn new(storage: Arc<dyn SettingsStorage>) -> Self {
        Self {
            storage: Some(storage),
            layout: Mutex::new(None),
            save_due: AtomicBool::new(false),
            save_order: Mutex::new(()),
        }
    }

    /// A layout kept in memory only, none yet (a test's services).
    pub fn in_memory() -> Self {
        Self {
            storage: None,
            layout: Mutex::new(Some(None)),
            save_due: AtomicBool::new(false),
            save_order: Mutex::new(()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<Option<DockLayout>>> {
        self.layout.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The layout to open a practice on: `None` while none was ever kept.
    /// Read from storage the first time (blocking; the app reads it as it
    /// starts, off the UI thread), from memory after. A document that is
    /// there but cannot be read is no layout, and is read again next time.
    pub fn layout(&self) -> Option<DockLayout> {
        if let Some(known) = *self.lock() {
            return known;
        }
        let Some(storage) = &self.storage else {
            return None;
        };
        let read = match storage.read(COLLECTION, DOC) {
            Ok(doc) => doc.as_ref().map(DockLayout::from_json),
            Err(e) => {
                DiagnosticsLog::instance().log("dock", &format!("layout unreadable: {}", e.kind()));
                return None;
            }
        };
        // One kept while this read ran is newer than what it read.
        *self.lock().get_or_insert(read)
    }

    /// Keeps `layout` (at once: the next practice opens on it) and has it
    /// written [`SAVE_DELAY`] later, off the UI thread, unless a write is
    /// already waiting (it will write this one).
    pub fn set(self: &Arc<Self>, layout: DockLayout) {
        *self.lock() = Some(Some(layout));
        if self.storage.is_none() || self.save_due.swap(true, Ordering::SeqCst) {
            return;
        }
        let store = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("dock-layout-save".into())
            .spawn(move || {
                std::thread::sleep(SAVE_DELAY);
                if let Err(e) = store.save() {
                    DiagnosticsLog::instance()
                        .log("dock", &format!("layout not saved: {}", e.kind()));
                }
            });
        if spawned.is_err() {
            self.save_due.store(false, Ordering::SeqCst);
        }
    }

    /// Writes the layout as it stands now. Blocking. Nothing to write while
    /// none is kept, or for a store in memory.
    pub fn save(&self) -> io::Result<()> {
        let _turn = self.save_order.lock().unwrap_or_else(|e| e.into_inner());
        // A layout kept from here on waits for a write of its own.
        self.save_due.store(false, Ordering::SeqCst);
        let Some(Some(layout)) = *self.lock() else {
            return Ok(());
        };
        let Some(storage) = &self.storage else {
            return Ok(());
        };
        storage.write(COLLECTION, DOC, &layout.to_json())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    /// A settings storage in memory, as the app's keeps it on disk.
    #[derive(Default)]
    struct Docs(Mutex<HashMap<String, Map<String, Value>>>);

    impl SettingsStorage for Docs {
        fn read(&self, collection: &str, id: &str) -> io::Result<Option<Map<String, Value>>> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(&format!("{collection}/{id}"))
                .cloned())
        }

        fn write(&self, collection: &str, id: &str, json: &Map<String, Value>) -> io::Result<()> {
            self.0
                .lock()
                .unwrap()
                .insert(format!("{collection}/{id}"), json.clone());
            Ok(())
        }
    }

    #[test]
    fn the_layout_is_kept_in_settings_dock_and_read_back_by_the_next_run() {
        let docs = Arc::new(Docs::default());
        let store = Arc::new(DockLayoutStore::new(docs.clone()));
        assert_eq!(store.layout(), None, "none kept yet");
        let layout = DockLayout {
            open: true,
            tab: DockTab::Mixer,
            height: 412.0,
        };
        store.set(layout);
        assert_eq!(store.layout(), Some(layout), "kept at once");
        store.save().expect("written");
        let doc = docs.0.lock().unwrap()["settings/dock"].clone();
        assert_eq!(doc["tab"], "mixer");
        // The next run reads it.
        let next = DockLayoutStore::new(docs);
        assert_eq!(next.layout(), Some(layout));
    }

    #[test]
    fn a_layout_this_build_cannot_read_is_read_as_far_as_it_can_be() {
        let read = |json: &str| {
            let Value::Object(doc) = serde_json::from_str(json).unwrap() else {
                panic!("an object")
            };
            DockLayout::from_json(&doc)
        };
        assert_eq!(
            read(r#"{"open": true, "tab": "vocalTract", "height": 250}"#),
            DockLayout {
                open: true,
                tab: DockTab::VocalTract,
                height: 250.0
            }
        );
        // A tab of a later version: the Summary, the rest as kept.
        assert_eq!(
            read(r#"{"open": true, "tab": "chorus", "height": 250}"#).tab,
            DockTab::AnalysisSummary
        );
        // Wrong types: each field's default.
        assert_eq!(
            read(r#"{"open": "yes", "tab": 3, "height": "tall"}"#),
            DockLayout::DEFAULT
        );
    }
}
