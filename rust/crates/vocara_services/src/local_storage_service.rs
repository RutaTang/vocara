//! JSON documents and asset directories under the app support directory
//! (port of `lib/data/services/local_storage_service.dart`).
//!
//! Persists JSON documents as one file per record, and hands out
//! per-collection directories for binary assets (e.g. imported/recorded
//! audio). Stateless apart from a cached root directory and the per-document
//! write locks.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Map, Value};
use vocara_model::config::app_support;
use vocara_model::diagnostics::DiagnosticsLog;
use vocara_model::util::{dart_json, id::new_id};

/// The application support directory for [bundle_id], where every store of
/// that environment lives: [`default_application_support_dir`], unless this
/// launch rooted the app at the App Sandbox container a sandboxed release
/// left its library in, because it could not move it out
/// ([`crate::sandbox_migration`]; [`app_support::rooted_at`]).
pub fn application_support_dir(bundle_id: &str) -> io::Result<PathBuf> {
    if let Some(rooted) = app_support::rooted_at(bundle_id) {
        return rooted;
    }
    default_application_support_dir(bundle_id)
}

/// The application support directory for [bundle_id] when nothing roots it
/// elsewhere: on macOS `~/Library/Application Support/<bundle id>`, which is
/// what Flutter's `getApplicationSupportDirectory` returned (in the App
/// Sandbox container while releases were sandboxed, up to 0.3.0; see
/// [`crate::sandbox_migration`]). Elsewhere, the platform's data directory
/// plus the bundle id.
pub fn default_application_support_dir(bundle_id: &str) -> io::Result<PathBuf> {
    let base = dirs::data_dir()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no data directory"))?;
    Ok(base.join(bundle_id))
}

/// How the service finds its root the first time it needs it.
enum Root {
    Fixed(PathBuf),
    Lazy {
        resolve: Box<dyn Fn() -> io::Result<PathBuf> + Send + Sync>,
        cell: OnceLock<PathBuf>,
    },
}

/// Files under the app support directory (see the module doc).
pub struct LocalStorageService {
    root: Root,
    /// Per-file write locks: writes to the same document are serialized, so
    /// a burst (e.g. a settings slider firing a persist on every drag tick)
    /// can never interleave two truncating writes into a torn, invalid-JSON
    /// file. One failure does not poison the lock: each caller observes its
    /// own write's result.
    write_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// Where the damaged documents found are kept now, by `collection/id`.
    damaged: Mutex<HashMap<String, PathBuf>>,
}

impl LocalStorageService {
    /// A service rooted at the application support directory of
    /// [bundle_id], resolved (and created) on first use.
    pub fn new(bundle_id: &str) -> Self {
        let bundle_id = bundle_id.to_string();
        Self::with_resolver(Box::new(move || {
            let dir = application_support_dir(&bundle_id)?;
            fs::create_dir_all(&dir)?;
            Ok(dir)
        }))
    }

    /// A service rooted at [root] (tests, and callers that already resolved it).
    pub fn with_root(root: impl Into<PathBuf>) -> Self {
        Self::over(Root::Fixed(root.into()))
    }

    /// A service whose root comes from [resolve], called once on first use.
    pub fn with_resolver(resolve: Box<dyn Fn() -> io::Result<PathBuf> + Send + Sync>) -> Self {
        Self::over(Root::Lazy {
            resolve,
            cell: OnceLock::new(),
        })
    }

    fn over(root: Root) -> Self {
        LocalStorageService {
            root,
            write_locks: Mutex::new(HashMap::new()),
            damaged: Mutex::new(HashMap::new()),
        }
    }

    fn root(&self) -> io::Result<PathBuf> {
        match &self.root {
            Root::Fixed(p) => Ok(p.clone()),
            Root::Lazy { resolve, cell } => {
                if let Some(p) = cell.get() {
                    return Ok(p.clone());
                }
                let p = resolve()?;
                Ok(cell.get_or_init(|| p).clone())
            }
        }
    }

    fn collection_dir(&self, collection: &str) -> io::Result<PathBuf> {
        let dir = self.root()?.join(collection);
        if !dir.exists() {
            fs::create_dir_all(&dir)?;
        }
        Ok(dir)
    }

    /// The document, or `None` when there is none: no file, or one that is
    /// not a JSON object (a crash, an edit by hand), which is moved aside
    /// ([`take_damaged`](Self::take_damaged)): the next write replaced it,
    /// and what could still be made out in it was gone. Fails when the file
    /// is there but could not be read, or moved aside: its values still
    /// exist, and a caller that took that as "no document" wrote its defaults
    /// over them.
    pub fn read(&self, collection: &str, id: &str) -> io::Result<Option<Map<String, Value>>> {
        let dir = self.collection_dir(collection)?;
        let file = dir.join(format!("{id}.json"));
        if !file.exists() {
            return Ok(None);
        }
        // Read, then decode: bytes that are not UTF-8 are a corrupt document,
        // not an unreadable one (taken as unreadable, they blocked every
        // write of a document that is only corrupt).
        if let Some(document) = decode(&fs::read(&file)?) {
            return Ok(Some(document));
        }
        // Again with its writes held off: one landing since would be what
        // got moved.
        let key = format!("{collection}/{id}");
        let lock = self.write_lock(&key);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(document) = decode(&fs::read(&file)?) {
            return Ok(Some(document));
        }
        let kept = (1..)
            .map(|n| match n {
                1 => dir.join(format!("{id} (damaged).json")),
                n => dir.join(format!("{id} (damaged {n}).json")),
            })
            .find(|kept| fs::symlink_metadata(kept).is_err());
        if let Some(kept) = kept {
            fs::rename(&file, &kept)?;
            DiagnosticsLog::instance().log("storage", &format!("{key} damaged; moved aside"));
            let mut damaged = self.damaged.lock().unwrap_or_else(|e| e.into_inner());
            damaged.insert(key, kept);
        }
        Ok(None)
    }

    /// Where the damaged document that [`read`](Self::read) found is kept
    /// now, once: for the app to tell the user.
    pub fn take_damaged(&self, collection: &str, id: &str) -> Option<PathBuf> {
        let mut damaged = self.damaged.lock().unwrap_or_else(|e| e.into_inner());
        damaged.remove(&format!("{collection}/{id}"))
    }

    /// The lock the writes of the document [key] (`collection/id`) take.
    fn write_lock(&self, key: &str) -> Arc<Mutex<()>> {
        let mut locks = self.write_locks.lock().unwrap_or_else(|e| e.into_inner());
        locks.entry(key.to_string()).or_default().clone()
    }

    /// Writes [json] as the document `<collection>/<id>.json`, serialized
    /// after any in-flight write of the same document, as Dart's `jsonEncode`
    /// would write it (so the Flutter app reads it back unchanged).
    pub fn write(&self, collection: &str, id: &str, json: &Map<String, Value>) -> io::Result<()> {
        let lock = self.write_lock(&format!("{collection}/{id}"));
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        self.write_atomic(collection, id, json)
    }

    /// Removes the document `<collection>/<id>.json`, serialized with the
    /// writes of it; nothing to do when there is none. Never creates the
    /// collection's directory.
    pub fn remove(&self, collection: &str, id: &str) -> io::Result<()> {
        let lock = self.write_lock(&format!("{collection}/{id}"));
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let file = self.root()?.join(collection).join(format!("{id}.json"));
        match fs::remove_file(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    }

    /// Writes to a unique temp file then atomically renames over the target,
    /// so a reader (or a crash) never observes a half-written document.
    /// Unique across processes too: a second running instance shares this
    /// folder, and a per-instance counter gave both the same temp name, so
    /// two writes of one document tore it.
    fn write_atomic(
        &self,
        collection: &str,
        id: &str,
        json: &Map<String, Value>,
    ) -> io::Result<()> {
        let dir = self.collection_dir(collection)?;
        let file = dir.join(format!("{id}.json"));
        let tmp = PathBuf::from(format!("{}.{}.tmp", file.display(), new_id()));
        let text = dart_json::encode(&Value::Object(json.clone()))
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let result = (|| {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(text.as_bytes())?;
            f.sync_all()?;
            fs::rename(&tmp, &file)
        })();
        if result.is_err() && tmp.exists() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Returns (creating if needed) a directory for storing binary assets
    /// that belong to [collection], e.g. `audio/`. Callers join their own
    /// file names.
    pub fn asset_dir(&self, collection: &str) -> io::Result<PathBuf> {
        self.collection_dir(collection)
    }

    /// Where [collection]'s assets live, without creating the COLLECTION
    /// directory. Guard checks and delete paths must use this instead of
    /// [`asset_dir`]: a delete must never mkdir the collection as a side
    /// effect, and resolving a path guard must still succeed while the
    /// storage tree is being torn down. Caveat, stated honestly: the FIRST
    /// call on a cold instance resolves the app-support ROOT, which may
    /// create that root directory — everything after (and every warmed
    /// instance) is pure path math.
    ///
    /// [`asset_dir`]: LocalStorageService::asset_dir
    pub fn asset_path(&self, collection: &str) -> io::Result<PathBuf> {
        Ok(self.root()?.join(collection))
    }

    /// The root directory (the app support directory), resolving it if needed.
    pub fn root_dir(&self) -> io::Result<PathBuf> {
        self.root()
    }
}

/// The document in [bytes]; `None` when they are not a JSON object.
fn decode(bytes: &[u8]) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(std::str::from_utf8(bytes).ok()?) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// Lists the entries of [dir] by file name (tests and sweeps).
pub fn file_names(dir: &Path) -> io::Result<Vec<String>> {
    let mut names: Vec<String> = fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn map(v: Value) -> Map<String, Value> {
        match v {
            Value::Object(m) => m,
            _ => unreachable!(),
        }
    }

    fn write_raw(root: &Path, bytes: &[u8]) {
        let dir = root.join("settings");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("app.json"), bytes).unwrap();
    }

    #[test]
    fn two_instances_sharing_the_folder_never_tear_a_document() {
        // A second running app shares the library. Each instance numbered its
        // temp files from 0, so both wrote the same temp file: one rename
        // failed and the document was left as torn JSON.
        let tmp = tempfile::tempdir().unwrap();
        let storage = Arc::new(LocalStorageService::with_root(tmp.path()));
        let other = Arc::new(LocalStorageService::with_root(tmp.path()));
        let big = map(json!({"blob": "x".repeat(200_000)}));
        for i in 0..5 {
            let s = storage.clone();
            let b = big.clone();
            let a = std::thread::spawn(move || s.write("settings", "app", &b).unwrap());
            let o = other.clone();
            let small = map(json!({"a": i}));
            let c = std::thread::spawn(move || o.write("settings", "app", &small).unwrap());
            a.join().unwrap();
            c.join().unwrap();
            let read = storage.read("settings", "app").unwrap().unwrap();
            assert!(read == big || read == map(json!({"a": i})));
        }
        assert_eq!(
            file_names(&tmp.path().join("settings")).unwrap(),
            ["app.json"]
        );
    }

    #[test]
    fn a_document_reads_back_as_written() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = LocalStorageService::with_root(tmp.path());
        storage
            .write("settings", "app", &map(json!({"a": 1})))
            .unwrap();
        assert_eq!(
            storage.read("settings", "app").unwrap(),
            Some(map(json!({"a": 1})))
        );
    }

    #[test]
    fn no_file_or_one_that_is_not_a_json_object_is_no_document() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = LocalStorageService::with_root(tmp.path());
        assert_eq!(storage.read("settings", "app").unwrap(), None);
        assert_eq!(storage.take_damaged("settings", "app"), None);
        write_raw(tmp.path(), b"[1, 2]");
        assert_eq!(storage.read("settings", "app").unwrap(), None);
        write_raw(tmp.path(), b"{\"a\": ");
        assert_eq!(storage.read("settings", "app").unwrap(), None);
    }

    #[test]
    fn a_damaged_document_is_kept_under_another_name_and_told_of_once() {
        // The next write replaced it, and nobody heard of it.
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("settings");
        for (bytes, kept) in [
            (&b"{\"volume\": 0.5, \"na"[..], "app (damaged).json"),
            (&b"[1]"[..], "app (damaged 2).json"),
        ] {
            let storage = LocalStorageService::with_root(tmp.path());
            write_raw(tmp.path(), bytes);
            assert_eq!(storage.read("settings", "app").unwrap(), None);
            storage
                .write("settings", "app", &map(json!({"a": 1})))
                .unwrap();
            assert_eq!(fs::read(dir.join(kept)).unwrap(), bytes);
            let told = storage.take_damaged("settings", "app");
            assert_eq!(told, Some(dir.join(kept)));
            assert_eq!(storage.take_damaged("settings", "app"), None);
            let read = storage.read("settings", "app").unwrap();
            assert_eq!(read, Some(map(json!({"a": 1}))));
        }
    }

    #[test]
    fn bytes_that_are_not_utf8_are_a_corrupt_document_not_an_unreadable_one() {
        // Taken as unreadable, the settings it held were never written again.
        let tmp = tempfile::tempdir().unwrap();
        let storage = LocalStorageService::with_root(tmp.path());
        let mut bytes = b"{\"outputDeviceName\":\"Ren".to_vec();
        bytes.push(0xE9); // é in Latin-1, as an editor might save it
        bytes.extend_from_slice(b"\"}");
        write_raw(tmp.path(), &bytes);
        assert_eq!(storage.read("settings", "app").unwrap(), None);
    }

    #[test]
    fn documents_are_written_as_dart_writes_them() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = LocalStorageService::with_root(tmp.path());
        storage
            .write(
                "settings",
                "app",
                &map(json!({"volume": 1.0, "name": "x", "n": 3})),
            )
            .unwrap();
        let text = fs::read_to_string(tmp.path().join("settings/app.json")).unwrap();
        assert_eq!(text, r#"{"volume":1.0,"name":"x","n":3}"#);
    }

    #[test]
    fn a_removed_document_is_gone_and_removing_none_is_no_error() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = LocalStorageService::with_root(tmp.path());
        storage.remove("note_owners", "p1").unwrap();
        assert!(!tmp.path().join("note_owners").exists(), "not created");
        storage
            .write("note_owners", "p1", &map(json!({"a": 1})))
            .unwrap();
        storage.remove("note_owners", "p1").unwrap();
        assert_eq!(storage.read("note_owners", "p1").unwrap(), None);
        assert!(file_names(&tmp.path().join("note_owners"))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn asset_path_does_not_create_the_collection_but_asset_dir_does() {
        let tmp = tempfile::tempdir().unwrap();
        let storage = LocalStorageService::with_root(tmp.path());
        let p = storage.asset_path("audio").unwrap();
        assert_eq!(p, tmp.path().join("audio"));
        assert!(!p.exists());
        let d = storage.asset_dir("audio").unwrap();
        assert!(d.is_dir());
    }
}
