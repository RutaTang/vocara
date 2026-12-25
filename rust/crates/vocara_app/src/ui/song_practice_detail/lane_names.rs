//! What a lane is called wherever the app names one by its kind (in its
//! section's header, its menu, the dialogs and toasts that follow, the
//! inspector, Home's card): a take is a take, the lane sung over is the
//! backing track, and the song it was extracted from is the original. Each
//! had several names: the backing track was "Accompaniment", "the backing"
//! and "track", the original "Reference · original".

use vocara_model::models::audio_track::AudioTrack;

/// The backing track, as a label.
pub const BACKING_TRACK: &str = "Backing track";

/// The original, as a label.
pub const ORIGINAL: &str = "Original";

/// The lane of `track`, as a label; none for a take, whose name says it.
pub fn backing_label(track: &AudioTrack) -> Option<&'static str> {
    track.is_backing().then(|| slot_label(track.is_reference()))
}

/// The label of the lane the switch over the two chooses, the original's
/// if `original`.
pub fn slot_label(original: bool) -> &'static str {
    if original {
        ORIGINAL
    } else {
        BACKING_TRACK
    }
}

/// [`slot_label`] inside a sentence ("The backing track is already set").
pub fn slot_noun(original: bool) -> &'static str {
    if original {
        "original"
    } else {
        "backing track"
    }
}

/// The lane of `track` inside a sentence ("This removes the take").
pub fn noun(track: &AudioTrack) -> &'static str {
    if track.is_backing() {
        slot_noun(track.is_reference())
    } else {
        "take"
    }
}
