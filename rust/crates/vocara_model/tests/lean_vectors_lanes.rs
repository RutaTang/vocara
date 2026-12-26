//! Replays the lanes the Lean model computed (`verification/vectors/lanes*.json`,
//! theorems in `verification/VocaraVerify/Lanes.lean`) through the real
//! `lane_visible_spans` and `lane_pieces`, which playback and the export go
//! by, and through the real merges of a lane's analyses. So the proofs (one
//! clip is heard at a time, the topmost, from the part of its file that lies
//! there, faded at the cuts alone, and the merged analysis shows that clip)
//! are about this code.

use std::sync::Arc;

use serde_json::Value;
use vocara_model::models::audio_track::{lane_pieces, lane_visible_spans};
use vocara_model::models::spectrogram::{
    merge_frame_of, merge_spectrograms, Spectrogram, SpectrogramPart,
};
use vocara_model::models::voice_metrics::{merge_voice_metrics, VoiceMetrics, VoiceMetricsPart};

fn vectors(name: &str) -> Vec<Value> {
    let path = format!(
        "{}/../../verification/vectors/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A list of lists of whole numbers.
fn rows(v: &Value) -> Vec<Vec<i64>> {
    let row = |r: &Value| -> Vec<i64> {
        let numbers = r.as_array().unwrap().iter();
        numbers.map(|n| n.as_i64().unwrap()).collect()
    };
    v.as_array().unwrap().iter().map(row).collect()
}

#[test]
fn a_lane_plays_what_the_verified_model_plays() {
    let cases = vectors("lanes.json");
    assert!(cases.len() > 300);
    let (mut hidden, mut cut) = (0, 0);
    for case in &cases {
        let clips: Vec<(i64, i64)> = rows(&case["clips"]).iter().map(|c| (c[0], c[1])).collect();
        let spans: Vec<(i64, i64)> = clips.iter().map(|&(s, d)| (s, s + d)).collect();
        let visible: Vec<Vec<i64>> = lane_visible_spans(&spans)
            .iter()
            .map(|v| vec![v.clip as i64, v.start_ms, v.end_ms])
            .collect();
        assert_eq!(visible, rows(&case["visible"]), "{clips:?}");
        let pieces: Vec<Vec<i64>> = lane_pieces(&clips)
            .iter()
            .map(|p| {
                let fades = [i64::from(p.fade_in), i64::from(p.fade_out)];
                let [fade_in, fade_out] = fades;
                let (at, src) = (p.start_ms, p.src_offset_ms);
                vec![p.clip as i64, at, p.duration_ms, src, fade_in, fade_out]
            })
            .collect();
        assert_eq!(pieces, rows(&case["pieces"]), "{clips:?}");
        hidden += (0..clips.len() as i64)
            .filter(|k| !pieces.iter().any(|p| p[0] == *k))
            .count();
        cut += pieces.iter().filter(|p| p[4] + p[5] > 0).count();
    }
    assert!(hidden > 100 && cut > 300, "{hidden} hidden, {cut} cut");
}

/// What a frame of a part says of itself: its part and its number there.
fn mark(part: usize, frame: usize) -> f32 {
    (part * 1000 + frame) as f32
}

fn metrics(part: usize, frames: usize, sample_rate: i64, hop: i64) -> VoiceMetrics {
    let curve = |of: f32| -> Vec<f32> { (0..frames).map(|f| mark(part, f) + of).collect() };
    VoiceMetrics {
        frames,
        hop,
        fft_size: 2048,
        sample_rate,
        ring: curve(0.0),
        tilt: curve(0.1),
        cpp: curve(0.2),
        loudness: curve(0.3),
        f0: curve(0.4),
        f1: curve(0.5),
        f2: curve(0.6),
        f3: curve(0.7),
        h1h2: curve(0.8),
        active: (0..frames).map(|f| ((part + f) % 2) as u8).collect(),
        steady: Some((0..frames).map(|f| (part + f).is_multiple_of(3)).collect()),
        ring_avg: 0.0,
        tilt_avg: 0.0,
        cpp_avg: 0.0,
        h1h2_avg: 0.0,
        peak_dbfs: f64::NAN,
        clipped_fraction: 0.0,
        snr_db: f64::NAN,
    }
}

fn spectrogram(part: usize, frames: usize, sample_rate: i64, hop: i64) -> Spectrogram {
    let cells = (0..frames).flat_map(|f| [mark(part, f), mark(part, f) + 0.5]);
    Spectrogram {
        frames,
        bins: 2,
        max_hz: 100.0,
        sample_rate,
        fft_size: 2048,
        hop,
        db: cells.collect(),
        loudest: Vec::new(),
        min_db: 0.0,
        max_db: 0.0,
    }
}

#[test]
fn a_lanes_merged_analysis_shows_the_clips_the_verified_model_shows() {
    let cases = vectors("lanes_merged.json");
    assert!(cases.len() >= 200);
    let mut over = 0;
    for case in &cases {
        let (sample_rate, hop) = (
            case["sample_rate"].as_i64().unwrap(),
            case["hop"].as_i64().unwrap(),
        );
        let parts = rows(&case["parts"]);
        // The model's runs, a frame at a time.
        let shown: Vec<Option<(usize, usize)>> = rows(&case["shown"])
            .iter()
            .flat_map(|r| {
                let (part, from, n) = (usize::try_from(r[0]).ok(), r[1] as usize, r[2] as usize);
                (0..n).map(move |i| part.map(|p| (p, from + i)))
            })
            .collect();
        let of: Vec<VoiceMetricsPart> = parts
            .iter()
            .enumerate()
            .map(|(i, p)| VoiceMetricsPart {
                offset_ms: p[0],
                metrics: Arc::new(metrics(i, p[1] as usize, sample_rate, hop)),
            })
            .collect();
        let merged = merge_voice_metrics(&of);
        let columns: Vec<SpectrogramPart> = parts
            .iter()
            .enumerate()
            .map(|(i, p)| SpectrogramPart {
                offset_ms: p[0],
                spectrogram: Arc::new(spectrogram(i, p[1] as usize, sample_rate, hop)),
            })
            .collect();
        let picture = merge_spectrograms(&columns);
        let (Some(m), Some(s)) = (merged, picture) else {
            assert!(shown.is_empty(), "{case}");
            continue;
        };
        assert_eq!((m.frames, s.frames), (shown.len(), shown.len()), "{case}");
        let (all, seen) = (parts.iter().map(|p| p[1]).sum::<i64>(), shown.iter());
        over += usize::from(all > seen.flatten().count() as i64);
        for (f, shown) in shown.iter().enumerate() {
            let curves = [
                &m.ring,
                &m.tilt,
                &m.cpp,
                &m.loudness,
                &m.f0,
                &m.f1,
                &m.f2,
                &m.f3,
                &m.h1h2,
            ];
            let column = [s.db[f * 2], s.db[f * 2 + 1]];
            let steady = m.steady.as_ref().unwrap()[f];
            let Some((part, frame)) = *shown else {
                assert!(curves.iter().all(|c| c[f].is_nan()), "{case}, frame {f}");
                assert_eq!((m.active[f], steady), (0, false), "{case}, frame {f}");
                assert_eq!(column, [-180.0; 2], "{case}, frame {f}");
                continue;
            };
            for (i, curve) in curves.iter().enumerate() {
                let is = mark(part, frame) + i as f32 / 10.0;
                assert!((curve[f] - is).abs() < 0.01, "{case}, frame {f}, curve {i}");
            }
            let tells = (((part + frame) % 2) as u8, (part + frame) % 3 == 0);
            assert_eq!((m.active[f], steady), tells, "{case}, frame {f}");
            let mark = mark(part, frame);
            assert_eq!(column, [mark, mark + 0.5], "{case}, frame {f}");
        }
    }
    assert!(over > 50, "{over} lanes with clips over one another");
}

/// The rounding the theorems take for granted (`frameOf_nearest`): the frame
/// a clip's analysis is laid from is the nearest to the clip's start, at
/// every millisecond of the longest lane that is analyzed, and just between
/// two of them either.
#[test]
fn a_clips_analysis_is_laid_from_the_frame_nearest_its_start() {
    for sample_rate in [8000, 16000, 22050, 32000, 44100, 48000, 88200, 96000] {
        for offset_ms in 0..=3_600_000 {
            let frame = merge_frame_of(offset_ms, sample_rate, 512);
            let off = 2 * (1000 * 512 * frame - offset_ms * sample_rate);
            assert!(off.abs() <= 1000 * 512, "{offset_ms} ms at {sample_rate}");
        }
    }
}
