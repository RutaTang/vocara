//! The bottom dock's layout as the user left it: whether it is open, its
//! height and its tab. A DAW keeps its layout, and the dock came back
//! closed on every practice opened and after every relaunch, its height
//! and tab lost. It is kept app-wide, not per practice, in
//! `settings/dock.json` beside the audio settings' `audio.json` and the
//! update answer's `updates.json` (the app's settings storage), and each
//! practice opens on it (`AnalysisCache::restore_dock`). The live mic is
//! not part of it: a practice never opens listening.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::{Map, Value};
use vocara_model::diagnostics::DiagnosticsLog;
use vocara_services::app_settings_service::SettingsStorage;

use super::analysis_cache::DockTab;
use super::kept_docs::KeptDocs;

/// Where the layout is kept: `settings/dock.json`.
const COLLECTION: &str = "settings";
const DOC: &str = "dock";
const K_OPEN: &str = "open";
const K_TAB: &str = "tab";
const K_HEIGHT: &str = "height";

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
    /// Where it is kept and written a moment after it changes (a resize
    /// drag's moves share one write).
    docs: Arc<KeptDocs>,
    /// The layout as last read or kept: the outer `None` until it has been
    /// read, the inner while none ever was.
    layout: Mutex<Option<Option<DockLayout>>>,
}

impl DockLayoutStore {
    /// The layout kept in `storage` (`settings/dock.json`), read from it the
    /// first time it is asked for.
    pub fn new(storage: Arc<dyn SettingsStorage>) -> Self {
        Self {
            docs: KeptDocs::new(storage, COLLECTION, "dock"),
            layout: Mutex::new(None),
        }
    }

    /// A layout kept in memory only, none yet (a test's services).
    pub fn in_memory() -> Self {
        Self {
            docs: KeptDocs::in_memory(COLLECTION, "dock"),
            layout: Mutex::new(Some(None)),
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
        let read = match self.docs.read(DOC) {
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
    /// written a moment later, off the UI thread ([`KeptDocs::put`]).
    pub fn set(&self, layout: DockLayout) {
        *self.lock() = Some(Some(layout));
        self.docs.put(DOC, layout.to_json());
    }

    /// Writes the layout if its write is still waiting. Blocking (the quit
    /// calls it off the UI thread). Nothing to write for a store in memory.
    pub fn save(&self) -> io::Result<()> {
        self.docs.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::super::kept_docs::testing::MemoryStorage;
    use super::*;

    #[test]
    fn the_layout_is_kept_in_settings_dock_and_read_back_by_the_next_run() {
        let docs = Arc::new(MemoryStorage::default());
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
        let doc = docs.doc("settings", "dock").expect("written");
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
