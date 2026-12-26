//! Replays how many frames the Lean model counts in an analysis
//! (`verification/vectors/lanes_frame_counts.json`) through the real
//! `stft_frame_count`: what a lane's merged analysis shows is what is heard
//! (`shown_is_heard` in `verification/VocaraVerify/Lanes.lean`) for clips of
//! that many.

use vocara_services::audio_dsp::stft_frame_count;

#[test]
fn an_analysis_has_as_many_frames_as_the_verified_model() {
    let path = format!(
        "{}/../../verification/vectors/lanes_frame_counts.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let rows: Vec<[usize; 4]> = serde_json::from_str(&text).expect("lanes_frame_counts.json");
    assert!(rows.len() > 100);
    for [samples, fft_size, hop, frames] in rows {
        let counted = stft_frame_count(samples, fft_size, hop);
        assert_eq!(counted, frames, "{samples} samples, {fft_size} by {hop}");
    }
}
