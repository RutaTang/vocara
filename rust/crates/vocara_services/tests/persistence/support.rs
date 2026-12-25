//! Helpers shared by the Persistence suites.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vocara_engine::wav::WavStream;
use vocara_model::models::song_practice::SongPractice;
use vocara_services::audio_dsp::write_wav_mono;
use vocara_services::engine::ENGINE_RATE;
use vocara_services::persistence::{
    OpenError, OpenOptions, Persistence, RepairOutcome, RepairReport, Repairs, WavAnalyzer,
};
use vocara_services::waveform_service::WaveformResult;
use vocara_store::db::library_lock::LibraryGuard;
use vocara_store::repositories::SongPracticeRepository;

/// The analyzer a real recovery would run through the waveform service;
/// tests stand in a fixed result (the engine's decoder isn't available
/// here).
pub fn fake_analyze() -> WavAnalyzer {
    Arc::new(|_| {
        Ok(WaveformResult {
            peaks: vec![0.1, 0.2],
            duration_ms: 500,
        })
    })
}

/// An analyzer that always fails (a systemic failure: a broken decoder or
/// disk), not per-file junk.
pub fn broken_analyze() -> WavAnalyzer {
    Arc::new(|_| {
        Err(vocara_services::waveform_service::WaveformError(
            "decoder down".into(),
        ))
    })
}

/// Mono 16-bit PCM WAV bytes of [samples] ramp samples at [gain] — the exact
/// shape the recording engine of the first releases wrote (today's:
/// [`recorded`]).
pub fn mono_wav_gain(samples: usize, gain: f64) -> Vec<u8> {
    let ramp: Vec<f64> = (0..samples)
        .map(|i| gain * (i % 100) as f64 / 100.0)
        .collect();
    write_wav_mono(&ramp, 48000)
}

/// [`mono_wav_gain`] at the default gain 0.5.
pub fn mono_wav(samples: usize) -> Vec<u8> {
    mono_wav_gain(samples, 0.5)
}

/// The file the recorder leaves of a take of [samples] ramp samples it was
/// stopped at: its own writer's, header and all.
pub fn recorded(samples: usize) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.wav");
    let mut w = WavStream::create(&path, 1, ENGINE_RATE).unwrap();
    for i in 0..samples {
        assert!(w.write_sample((i % 100) as f32 / 200.0).unwrap());
    }
    w.finalize().unwrap();
    fs::read(path).unwrap()
}

/// The recording [take] with the header it had when it held [samples]
/// samples: the last one a crash or a power cut left.
pub fn with_header_at(mut take: Vec<u8>, samples: usize) -> Vec<u8> {
    take[4..8].copy_from_slice(&(36 + samples as u32 * 4).to_le_bytes());
    take[40..44].copy_from_slice(&(samples as u32 * 4).to_le_bytes());
    take
}

/// Writes [bytes] to [path], creating its directory.
pub fn write(path: &Path, bytes: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

/// A path as the text the store keeps.
pub fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Opens the on-disk library in [root] with [analyze] and, when given, a
/// fixed guard (Dart's `boot()` helpers).
pub fn boot_with(
    root: &Path,
    analyze: WavAnalyzer,
    guard: Option<Arc<dyn LibraryGuard>>,
) -> Result<Persistence, OpenError> {
    let mut options = OpenOptions::new(root).analyzer(analyze);
    if let Some(guard) = guard {
        options = options.guard(guard);
    }
    Persistence::open(options)
}

/// Opens the on-disk library in [root] with the fake analyzer.
pub fn boot(root: &Path) -> Persistence {
    boot_with(root, fake_analyze(), None).unwrap()
}

/// Creates a practice titled 'Song'.
pub fn create_practice(p: &Persistence) -> SongPractice {
    p.song_repo().create_practice("Song").unwrap()
}

/// The practice [id] as stored.
pub fn reload(p: &Persistence, id: &str) -> SongPractice {
    p.song_repo().get_practice(id).unwrap()
}

/// An in-memory Persistence whose temp root is removed when it drops
/// (Dart's `Persistence.memory()` plus its tearDown).
pub struct Memory {
    p: Option<Persistence>,
    pub root: PathBuf,
}

impl Memory {
    pub fn new() -> Memory {
        let p = Persistence::memory().unwrap();
        let root = p.assets().root().to_path_buf();
        Memory { p: Some(p), root }
    }
}

impl std::ops::Deref for Memory {
    type Target = Persistence;
    fn deref(&self) -> &Persistence {
        self.p.as_ref().unwrap()
    }
}

impl Drop for Memory {
    fn drop(&mut self) {
        drop(self.p.take());
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// What a repair that has nothing to ask did.
pub fn repair(p: &Persistence) -> RepairReport {
    match p.repair_library(None).unwrap() {
        RepairOutcome::Finished(report) => report,
        asks => panic!("{asks:?}"),
    }
}

/// What a repair that was given leave to do [agreed] did.
pub fn repair_agreed(p: &Persistence, agreed: &Repairs) -> RepairReport {
    match p.repair_library(Some(agreed)).unwrap() {
        RepairOutcome::Finished(report) => report,
        asks => panic!("{asks:?}"),
    }
}

/// A repair with leave to do whatever it asks about, and that.
pub fn repair_answered(p: &Persistence) -> (Repairs, RepairReport) {
    match p.repair_library(None).unwrap() {
        RepairOutcome::Finished(report) => (report.repairs.clone(), report),
        RepairOutcome::Asks { repairs, .. } => {
            let report = repair_agreed(p, &repairs);
            (repairs, report)
        }
    }
}

/// `SELECT COUNT(*)` of [sql] with string args.
pub fn count(p: &Persistence, sql: &str, args: &[&str]) -> i64 {
    p.db()
        .query_row(sql, rusqlite::params_from_iter(args.iter()), |r| r.get(0))
        .unwrap()
}

/// Whether this process runs as root, which reads a file whatever its
/// permission bits: a `chmod 000` makes nothing unreadable then.
pub fn runs_as_root() -> bool {
    std::process::Command::new("id")
        .arg("-u")
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "0")
}
