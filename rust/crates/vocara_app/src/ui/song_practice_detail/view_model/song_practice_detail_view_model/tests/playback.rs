//! What the page says as playback starts, of what can't be heard.

use super::*;

/// The path of a clip whose audio file isn't there.
fn missing(id: &str) -> String {
    format!("asset://{id}")
}

fn open(practice: SongPractice) -> (Fixture, Screen) {
    Fixture::open(Setup {
        practice,
        ..Setup::default()
    })
}

fn backing(id: &str, kind: AudioTrackKind, path: &str) -> Option<Arc<AudioTrack>> {
    Some(Arc::new(AudioTrack {
        clips: vec![clip(&format!("{id}-clip"), path, 0, 1000)],
        ..AudioTrack::new(id, kind, "Piano", at())
    }))
}

/// What pressing Play says, and then Pause.
fn play(s: &mut Screen) -> Vec<String> {
    s.toasts.clear();
    s.act(|vm| vm.toggle_play());
    let said = std::mem::take(&mut s.toasts);
    s.act(|vm| vm.toggle_play());
    assert!(s.toasts.is_empty(), "Pause says nothing");
    said
}

// The playhead ran along the backing's waveform, and nothing told why there
// was no sound.
#[test]
fn play_says_once_that_the_backings_audio_file_is_missing() {
    let mut p = seed_practice(None);
    p.accompaniment = backing("acc", AudioTrackKind::Accompaniment, &missing("a"));
    p.reference = backing("ref", AudioTrackKind::Reference, &missing("b"));
    let (f, mut s) = open(p);
    s.act(|vm| vm.toggle_play());
    assert!(*guard(&f.engine.playing), "the takes are heard");
    s.act(|vm| vm.toggle_play());
    let backing = "The audio file of the backing track is missing.";
    assert_eq!(s.toasts, [backing]);
    assert!(play(&mut s).is_empty(), "once");
    // The other one, once it is what plays.
    s.act(|vm| vm.set_play_reference(true));
    let original = "The audio file of the original is missing.";
    assert_eq!(play(&mut s), [original]);
    s.act(|vm| vm.set_play_reference(false));
    assert!(play(&mut s).is_empty());
}

#[test]
fn play_names_the_takes_whose_audio_files_are_missing() {
    let mut both = take("both", "Take 2", &missing("b"));
    both.clips.push(clip("second", &missing("c"), 1000, 500));
    let mut muted = take("muted", "Take 3", &missing("d"));
    muted.muted = true;
    let takes = vec![
        take("one", "Take 1", &missing("a")),
        take("there", "Take 4", "/pool/there.wav"),
        muted,
    ];
    let (_f, mut s) = open(seed_practice(Some(takes)));
    let one = "The audio file of the take \u{201c}Take 1\u{201d} is missing.";
    assert_eq!(play(&mut s), [one]);
    // It is to be heard now.
    s.act(|vm| vm.mixer_do(|m, h| m.toggle_mute(h, "muted")));
    s.settle();
    let three = "The audio file of the take \u{201c}Take 3\u{201d} is missing.";
    assert_eq!(play(&mut s), [three]);

    let mut p = seed_practice(Some(vec![both]));
    p.accompaniment = backing("acc", AudioTrackKind::Accompaniment, &missing("a"));
    let (_f, mut s) = open(p);
    let more =
        "The audio files of the backing track and the take \u{201c}Take 2\u{201d} are missing.";
    assert_eq!(play(&mut s), [more]);
}

// A switch of interpretation pauses the song and plays on with its takes.
#[test]
fn an_interpretation_switched_to_while_playing_says_what_is_missing_of_it() {
    let mut there = take("one", "Take 1", "/pool/one.wav");
    there.version_id = Some("v1".into());
    let mut gone = take("two", "Take 2", &missing("a"));
    gone.version_id = Some("v2".into());
    let mut p = seed_practice(Some(vec![there, gone]));
    p.versions = vec![
        version("v1", "Interpretation 1"),
        version("v2", "Interpretation 2"),
    ];
    p.active_version_id = Some("v1".into());
    let (f, mut s) = open(p);
    s.act(|vm| vm.toggle_play());
    assert!(s.toasts.is_empty(), "it is not of this one");
    s.act(|vm| vm.versions_do(|v, h| v.set_active("v2", h)));
    s.settle();
    assert!(*guard(&f.engine.playing), "it plays on");
    let two = "The audio file of the take \u{201c}Take 2\u{201d} is missing.";
    assert_eq!(s.toasts, [two]);
}

// It was said at the next Play, and the user looked for the fault in the mix.
#[test]
fn what_is_missing_of_a_lane_brought_in_while_playing_is_said_then() {
    let mut muted = take("muted", "Take 1", &missing("a"));
    muted.muted = true;
    let mut p = seed_practice(Some(vec![
        muted,
        take("there", "Take 2", "/pool/there.wav"),
    ]));
    p.accompaniment = backing("acc", AudioTrackKind::Accompaniment, "/pool/acc.wav");
    p.reference = backing("ref", AudioTrackKind::Reference, &missing("b"));
    let one = "The audio file of the take \u{201c}Take 1\u{201d} is missing.";
    let original = "The audio file of the original is missing.";
    type Change = fn(&mut SongPracticeDetailViewModel) -> Vec<Effect>;
    let changes: [(Change, &str); 3] = [
        (|vm| vm.mixer_do(|m, h| m.toggle_mute(h, "muted")), one),
        (|vm| vm.set_play_reference(true), original),
        (
            |vm| {
                let mut fx = vm.mixer_do(|m, h| m.toggle_solo(h, "there"));
                fx.extend(vm.mixer_do(|m, h| m.toggle_mute(h, "muted")));
                fx.extend(vm.mixer_do(|m, h| m.toggle_solo(h, "muted")));
                fx
            },
            one,
        ),
    ];
    for (i, (change, said)) in changes.into_iter().enumerate() {
        let (_f, mut s) = open(p.clone());
        // Stopped, nothing is.
        s.act(change);
        s.settle();
        assert!(s.toasts.is_empty(), "{i}: {:?}", s.toasts);

        let (_f, mut s) = open(p.clone());
        s.act(|vm| vm.toggle_play());
        assert!(s.toasts.is_empty(), "{i}: it isn\u{2019}t heard yet");
        s.act(change);
        s.settle();
        assert_eq!(s.toasts, [said], "{i}");
        s.act(|vm| vm.toggle_play());
        s.act(|vm| vm.toggle_play());
        assert_eq!(s.toasts, [said], "{i}: once");
    }
}

// Soloed over by another lane, a take without its file isn't heard, unmuted
// or not.
#[test]
fn a_lane_the_mix_keeps_quiet_is_not_said_to_be_missing_its_file() {
    let mut muted = take("muted", "Take 1", &missing("a"));
    muted.muted = true;
    let (_f, mut s) = open(seed_practice(Some(vec![
        muted,
        take("there", "Take 2", "/pool/there.wav"),
    ])));
    s.act(|vm| vm.toggle_play());
    s.act(|vm| vm.mixer_do(|m, h| m.toggle_solo(h, "there")));
    s.act(|vm| vm.mixer_do(|m, h| m.toggle_mute(h, "muted")));
    s.settle();
    assert_eq!(s.toasts, Vec::<String>::new());
}

#[test]
fn play_says_nothing_of_a_song_whose_audio_files_are_there() {
    let mut p = seed_practice(None);
    p.accompaniment = backing("acc", AudioTrackKind::Accompaniment, "/pool/acc.wav");
    let (_f, mut s) = open(p);
    assert!(play(&mut s).is_empty());
}
