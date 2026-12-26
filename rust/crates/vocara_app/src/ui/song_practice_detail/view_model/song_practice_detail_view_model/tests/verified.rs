//! Splits and merges of takes, as the Lean model does them
//! (`verification/vectors/split*.json`, theorems in
//! `verification/VocaraVerify/Split.lean`), by the screen's own commands on
//! real WAV files. So the proofs (a split changes nothing that is heard and
//! loses no frame, note or marker; a merge plays what both takes did, and
//! undoes a split) are about this code.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;
use vocara_model::models::audio_track::lane_pieces;
use vocara_services::audio_edit_service::AudioEditService;
use vocara_services::waveform_service::exact_duration_ms;

use super::*;

/// Frames a millisecond of the model's files.
const Q: usize = 4;

fn vectors(name: &str) -> Vec<Value> {
    let path = format!(
        "{}/../../verification/vectors/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn rows(v: &Value) -> Vec<Vec<i64>> {
    let row = |r: &Value| -> Vec<i64> {
        let numbers = r.as_array().unwrap().iter();
        numbers.map(|n| n.as_i64().unwrap()).collect()
    };
    v.as_array().unwrap().iter().map(row).collect()
}

/// Sample `i` of the model's file `file`: near ones differ, in a file and
/// from another's.
fn sample(file: i64, i: i64) -> i16 {
    ((file * 7919 + i * 31) % 32749) as i16
}

/// A mono 16-bit WAV of `rate` frames a second.
fn write_wav(path: &Path, rate: u32, samples: &[i16]) {
    let len = samples.len() as u32 * 2;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + len).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(rate.to_le_bytes());
    out.extend((rate * 2).to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend(len.to_le_bytes());
    out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    std::fs::write(path, out).unwrap();
}

/// The samples of a WAV with the plain header the app writes, too.
fn read_wav(path: &str) -> Vec<i16> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let len = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
    assert_eq!((&bytes[36..40], len), (&b"data"[..], bytes.len() - 44));
    let samples = bytes[44..].as_chunks().0.iter();
    samples.map(|b| i16::from_le_bytes(*b)).collect()
}

/// A take of the model's clips `[start_ms, frames]`, of files numbered from
/// `file` on, written to `dir`.
fn lane(id: &str, dir: &Path, file: i64, clips: &Value) -> AudioTrack {
    let clips = rows(clips).into_iter().zip(file..).map(|(c, file)| {
        let path = dir.join(format!("{file}.wav"));
        let samples: Vec<i16> = (0..c[1]).map(|i| sample(file, i)).collect();
        write_wav(&path, Q as u32 * 1000, &samples);
        let path = path.to_str().unwrap();
        clip(&format!("c{file}"), path, c[0], measured(path))
    });
    AudioTrack {
        clips: clips.collect(),
        ..AudioTrack::new(id, AudioTrackKind::Vocal, id, at())
    }
}

/// A file's length as an analysis of it says, whose waveform counts whole
/// 10 ms.
fn measured(path: &str) -> i64 {
    let bytes = std::fs::read(path).unwrap();
    let rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap()) as usize;
    let ms = read_wav(path).len() * 1000 / rate;
    exact_duration_ms(path, (ms / 10 * 10) as i64)
}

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

/// A screen on `takes` that splits and joins their files for real.
fn screen(dir: &Path, takes: Vec<AudioTrack>) -> (Fixture, Screen) {
    let (f, s) = Fixture::open(Setup {
        practice: seed_practice(Some(takes)),
        analyze: Arc::new(|path: &str| {
            Ok(WaveformResult {
                peaks: Vec::new(),
                duration_ms: measured(path),
            })
        }),
        ..Setup::default()
    });
    let files = Arc::new(Named {
        dir: dir.to_path_buf(),
        made: AtomicUsize::new(0),
    });
    *guard(&f.edits.wavs) = Some(Arc::new(AudioEditService::new(files)));
    (f, s)
}

/// A clip as the model tells it: its start, its length and its samples.
type Told = (i64, i64, Vec<i16>);

fn told(clips: &Value) -> Vec<Told> {
    let clips = clips.as_array().unwrap().iter();
    clips
        .map(|c| {
            let runs = rows(&c[2]).into_iter();
            let samples = runs.flat_map(|r| (r[1]..r[1] + r[2]).map(move |i| sample(r[0], i)));
            let samples = samples.collect();
            (c[0].as_i64().unwrap(), c[1].as_i64().unwrap(), samples)
        })
        .collect()
}

fn clips_of(t: &AudioTrack) -> Vec<Told> {
    let clips = t.clips.iter();
    clips
        .map(|c| (c.start_ms, c.duration_ms, read_wav(&c.audio_file_path)))
        .collect()
}

/// What is heard of takes that never sound together: the samples played in
/// each millisecond, and where a clip fades in and out.
fn heard(takes: &[&AudioTrack]) -> (BTreeMap<i64, Vec<i16>>, Vec<i64>, Vec<i64>) {
    let (mut sound, mut ins, mut outs) = (BTreeMap::new(), Vec::new(), Vec::new());
    for t in takes {
        let times: Vec<(i64, i64)> = t
            .clips
            .iter()
            .map(|c| (c.start_ms, c.duration_ms))
            .collect();
        for p in lane_pieces(&times) {
            let samples = read_wav(&t.clips[p.clip].audio_file_path);
            for ms in 0..p.duration_ms {
                let from = (p.src_offset_ms + ms) as usize * Q;
                let to = samples.len().min(from + Q);
                let twice = sound.insert(p.start_ms + ms, samples[from..to].to_vec());
                assert!(twice.is_none(), "two clips at once");
            }
            ins.extend(p.fade_in.then_some(p.start_ms));
            outs.extend(p.fade_out.then_some(p.start_ms + p.duration_ms));
        }
    }
    ins.sort_unstable();
    outs.sort_unstable();
    (sound, ins, outs)
}

/// The marks `[id, position, end]` of a take: its notes', and the same of
/// its technique markers.
fn marks_of(t: &AudioTrack) -> Vec<Vec<i64>> {
    let notes = t.notes.iter();
    let notes: Vec<Vec<i64>> = notes
        .map(|n| {
            vec![
                n.content.parse().unwrap(),
                n.position_ms,
                n.end_ms.unwrap_or(-1),
            ]
        })
        .collect();
    let markers = t.technique_markers.iter();
    let markers: Vec<Vec<i64>> = markers
        .map(|m| {
            let id = m.technique_name.parse().unwrap();
            vec![id, m.position_ms, m.end_ms.unwrap_or(-1)]
        })
        .collect();
    assert_eq!(notes, markers);
    notes
}

fn with_marks(t: AudioTrack, marks: &Value) -> AudioTrack {
    let marks = rows(marks);
    let end = |m: &[i64]| (m[2] >= 0).then_some(m[2]);
    let note = |m: &Vec<i64>| PracticeNote {
        id: format!("n{}", m[0]),
        position_ms: m[1],
        end_ms: end(m),
        content: m[0].to_string(),
        created_at: at(),
        updated_at: at(),
    };
    let marker = |m: &Vec<i64>| TechniqueMarker {
        id: format!("m{}", m[0]),
        position_ms: m[1],
        end_ms: end(m),
        technique_id: "t".into(),
        technique_name: m[0].to_string(),
        created_at: at(),
        updated_at: at(),
    };
    AudioTrack {
        notes: marks.iter().map(note).collect(),
        technique_markers: marks.iter().map(marker).collect(),
        ..t
    }
}

#[test]
fn a_split_and_its_merge_do_what_the_verified_model_does() {
    let cases = vectors("split.json");
    assert!(cases.len() > 200);
    let mut split = 0;
    for case in &cases {
        let dir = tempfile::tempdir().unwrap();
        let whole = with_marks(lane("lane", dir.path(), 0, &case["clips"]), &case["marks"]);
        let (_f, mut s) = screen(dir.path(), vec![whole.clone()]);
        s.at_ms(case["playhead"].as_u64().unwrap());
        s.act(|vm| vm.split_track_at_playhead("lane"));
        s.settle();
        let practice = s.practice().clone();
        if case["at"].is_null() {
            assert_eq!(practice.vocal_tracks.len(), 1, "{case}");
            assert_eq!(s.toasts.len(), 1, "{case}");
            continue;
        }
        split += 1;
        assert_eq!(s.toasts, ["Take split."], "{case}");
        let [first, second] = &practice.vocal_tracks[..] else {
            panic!("two takes of {case}");
        };
        assert_eq!(clips_of(first), told(&case["first"]), "{case}");
        assert_eq!(clips_of(second), told(&case["second"]), "{case}");
        assert_eq!(marks_of(first), rows(&case["first_marks"]), "{case}");
        assert_eq!(marks_of(second), rows(&case["second_marks"]), "{case}");
        // The theorems, of what the app made.
        assert!(heard(&[&whole]) == heard(&[first, second]), "{case}");

        s.act(|vm| vm.merge_track_down("lane"));
        s.settle();
        let practice = s.practice().clone();
        let [merged] = &practice.vocal_tracks[..] else {
            panic!("one take of {case}: {:?}", s.toasts);
        };
        assert_eq!(clips_of(merged), told(&case["merged"]), "{case}");
        assert_eq!(marks_of(merged), rows(&case["merged_marks"]), "{case}");
        assert!(heard(&[&whole]).0 == heard(&[merged]).0, "{case}");
    }
    assert!(split > 80, "{split} split");
}

#[test]
fn a_merge_does_what_the_verified_model_does() {
    let cases = vectors("split_merge.json");
    assert!(cases.len() > 250);
    let mut joined = 0;
    for case in &cases {
        let dir = tempfile::tempdir().unwrap();
        let upper = lane("upper", dir.path(), 0, &case["upper"]);
        let lower = lane("lower", dir.path(), 10, &case["lower"]);
        let (_f, mut s) = screen(dir.path(), vec![upper.clone(), lower.clone()]);
        s.act(|vm| vm.merge_track_down("upper"));
        s.settle();
        let practice = s.practice().clone();
        if case["merged"].is_null() {
            assert_eq!(practice.vocal_tracks.len(), 2, "{case}");
            assert_eq!(s.toasts.len(), 1, "{case}");
            continue;
        }
        let [merged] = &practice.vocal_tracks[..] else {
            panic!("one take of {case}: {:?}", s.toasts);
        };
        assert_eq!(clips_of(merged), told(&case["merged"]), "{case}");
        assert!(heard(&[&upper, &lower]).0 == heard(&[merged]).0, "{case}");
        joined += usize::from(merged.clips.len() < upper.clips.len() + lower.clips.len());
    }
    assert!(joined > 40, "{joined} with clips joined");
}

// `end_within_a_millisecond`: the rest of a file at 44.1 kHz measures up to a
// millisecond more or less than what is left of its clip. It lay over the clip
// that follows, or ended short of it.
#[test]
fn a_split_of_a_file_at_44100_hz_ends_where_its_clip_did() {
    for (frames, at_ms, cut, late) in [(13693, 151, 6659, 1), (13649, 155, 6836, -1)] {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, frames: i64| {
            let path = dir.path().join(name);
            let samples: Vec<i16> = (0..frames).map(|i| sample(0, i)).collect();
            write_wav(&path, 44_100, &samples);
            path.to_str().unwrap().to_string()
        };
        let whole = file("whole.wav", frames);
        let end = measured(&whole);
        let rest = file("rest.wav", frames - cut);
        assert_eq!(at_ms + measured(&rest), end + late);

        let next = file("next.wav", 44_100);
        let take = AudioTrack {
            clips: vec![clip("a", &whole, 0, end), clip("b", &next, end, 1000)],
            ..AudioTrack::new("lane", AudioTrackKind::Vocal, "lane", at())
        };
        let (_f, mut s) = screen(dir.path(), vec![take]);
        s.at_ms(at_ms as u64);
        s.act(|vm| vm.split_track_at_playhead("lane"));
        s.settle();
        let practice = s.practice().clone();
        let [first, second] = &practice.vocal_tracks[..] else {
            panic!("two takes: {:?}", s.toasts);
        };
        let times = |t: &AudioTrack| -> Vec<(i64, i64)> {
            let clips = t.clips.iter();
            clips.map(|c| (c.start_ms, c.end_ms())).collect()
        };
        assert_eq!(times(first), [(0, at_ms)]);
        assert_eq!(times(second), [(at_ms, end), (end, end + 1000)]);
        s.act(|vm| vm.merge_track_down("lane"));
        s.settle();
        let merged = &s.practice().vocal_tracks;
        assert_eq!(merged.len(), 1, "{:?}", s.toasts);
        assert_eq!(times(&merged[0]), [(0, end), (end, end + 1000)]);
    }
}
