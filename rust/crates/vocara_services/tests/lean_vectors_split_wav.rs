//! Replays the cuts of WAV files the Lean model computed
//! (`verification/vectors/split_wav.json`, theorems in
//! `verification/VocaraVerify/Split.lean`) through the real `split_wav`,
//! `concat_wav`, `trim_wav_head_in_place` and `splices`, on files. So the
//! proofs (a split loses no frame and doubles none, joined again the halves
//! are the file, and a trim takes off just the head it is told to) are about
//! this code.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use vocara_services::audio_edit_service::{trim_wav_head_in_place, AudioEditService};
use vocara_services::audio_file_service::{AudioFileError, AudioFiles};

/// Names files in a directory of the test's.
struct Named {
    dir: PathBuf,
    made: AtomicUsize,
}

impl AudioFiles for Named {
    fn new_recording_path(
        &self,
        _practice_id: &str,
        extension: &str,
        _take_id: Option<&str>,
        _start_ms: Option<i64>,
    ) -> Result<String, AudioFileError> {
        let n = self.made.fetch_add(1, Ordering::SeqCst);
        let path = self.dir.join(format!("made{n}.{extension}"));
        Ok(path.to_str().unwrap().to_string())
    }

    fn import_audio(&self, _practice_id: &str, _path: &str) -> Result<String, AudioFileError> {
        panic!("unexpected call: import_audio")
    }

    fn write_aligned_start(&self, _path: &str, _start_ms: i64) -> bool {
        panic!("unexpected call: write_aligned_start")
    }

    fn is_app_storage(&self, _path: &str) -> bool {
        panic!("unexpected call: is_app_storage")
    }

    fn delete_audio(&self, _path: &str) -> Result<(), AudioFileError> {
        panic!("unexpected call: delete_audio")
    }
}

/// Stereo, 16 bits: four bytes a frame.
fn write_wav(path: &Path, rate: u32, frames: &[[u8; 4]]) {
    let len = frames.len() as u32 * 4;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + len).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x02\0");
    out.extend(rate.to_le_bytes());
    out.extend((rate * 4).to_le_bytes());
    out.extend(b"\x04\0\x10\0data");
    out.extend(len.to_le_bytes());
    out.extend(frames.iter().flatten());
    std::fs::write(path, out).unwrap();
}

fn read_wav(path: &str) -> Vec<[u8; 4]> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let len = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
    assert_eq!((&bytes[36..40], len), (&b"data"[..], bytes.len() - 44));
    let frames = bytes[44..].chunks_exact(4);
    frames.map(|f| f.try_into().unwrap()).collect()
}

#[test]
fn wavs_are_cut_and_joined_as_the_verified_model_does_it() {
    let path = format!(
        "{}/../../verification/vectors/split_wav.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let rows: Vec<[i64; 7]> = serde_json::from_str(&text).expect("split_wav.json");
    assert!(rows.len() > 300);
    let dir = tempfile::tempdir().unwrap();
    let service = AudioEditService::new(Arc::new(Named {
        dir: dir.path().to_path_buf(),
        made: AtomicUsize::new(0),
    }));
    let source = dir.path().join("source.wav");
    let whole = source.to_str().unwrap();
    for row in rows {
        let [per_ms, count, ms, first, second, trimmed, splices] = row;
        let frames: Vec<[u8; 4]> = (0..count as u32).map(u32::to_le_bytes).collect();
        write_wav(&source, per_ms as u32 * 1000, &frames);
        assert_eq!(
            AudioEditService::splices(whole, whole, ms),
            splices == 1,
            "{row:?}"
        );
        match service.split_wav("p", whole, ms) {
            Err(e) => assert_eq!((first, second), (-1, -1), "{row:?}: {e}"),
            Ok(halves) => {
                let (a, b) = (read_wav(&halves.first_path), read_wav(&halves.second_path));
                assert_eq!((a.len() as i64, b.len() as i64), (first, second), "{row:?}");
                assert!([a, b].concat() == frames, "{row:?}");
                let joined = service
                    .concat_wav("p", &halves.first_path, &halves.second_path)
                    .unwrap();
                assert!(read_wav(&joined) == frames, "{row:?}");
            }
        }
        trim_wav_head_in_place(whole, ms).unwrap();
        let left = read_wav(whole);
        assert_eq!(left.len() as i64, trimmed, "{row:?}");
        assert!(left == frames[frames.len() - left.len()..], "{row:?}");
    }
}
