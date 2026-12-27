//! Port of `client/integration_test/audio_pipeline_test.dart`: import →
//! waveform analysis → multi-track playback → a note, through the song
//! screen's view model over a real (in-memory) store and the real file,
//! waveform and spectrogram services.
//!
//! The view model hands its I/O back as effects (see its module doc); the
//! rig here runs each job on the test thread and answers it, as the screen
//! does on a worker.
//!
//! The import transcodes the 44.1 kHz tone to an engine-rate WAV, the
//! waveform decodes through the engine bridge and the transport plays on the
//! native engine, all of which exist only with the `device` feature (the
//! macOS CI run, as Dart's integration test ran on the Mac). A build without
//! it has no engine: there the tone is written at the engine's rate, so the
//! import keeps the file as it is (no transcode is due), its waveform comes
//! from the same waveform analysis over the WAV reader's decode, and the
//! transport drives the engine-less graph service (silent, never failing).

use std::collections::VecDeque;
use std::f64::consts::PI;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use vocara_app::ui::song_practice_detail::view_model::song_practice_detail_view_model::{
    Deps, Effect, Options, Reply, SongPracticeDetailViewModel,
};
use vocara_model::models::audio_track::AudioTrack;
use vocara_services::app_settings_service::AppSettingsService;
use vocara_services::audio_exporter::AudioExporter;
use vocara_services::audio_file_service::AudioFileService;
use vocara_services::lane_export::LaneClip;
use vocara_services::local_storage_service::LocalStorageService;
use vocara_services::persistence::Persistence;
use vocara_services::recording_finalizer::RecordingFinalizer;
use vocara_services::source_separation_service::FakeSourceSeparationService;
use vocara_services::spectrogram_service::SpectrogramService;
use vocara_store::repositories::SongPracticeRepository;

use vocara_services::engine::ENGINE_RATE;

/// The tone's rate: Dart's 44.1 kHz where the engine can transcode it, the
/// engine's own where there is no engine (see the module doc).
#[cfg(feature = "device")]
const SAMPLE_RATE: u32 = 44100;
#[cfg(not(feature = "device"))]
const SAMPLE_RATE: u32 = vocara_services::engine::ENGINE_RATE;

/// Writes a mono 16-bit PCM WAV sine tone and returns its path.
fn write_sine_wav(path: &Path, seconds: u32) -> PathBuf {
    let samples = SAMPLE_RATE * seconds;
    let data_size = samples * 2;
    let mut bytes = Vec::with_capacity(44 + data_size as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_size).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes()); // PCM
    bytes.extend_from_slice(&1u16.to_le_bytes()); // mono
    bytes.extend_from_slice(&SAMPLE_RATE.to_le_bytes());
    bytes.extend_from_slice(&(SAMPLE_RATE * 2).to_le_bytes()); // byte rate
    bytes.extend_from_slice(&2u16.to_le_bytes()); // block align
    bytes.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_size.to_le_bytes());
    for i in 0..samples {
        let value =
            ((2.0 * PI * 440.0 * f64::from(i) / f64::from(SAMPLE_RATE)).sin() * 0.5 * 32767.0)
                .round() as i16;
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}

/// What the lane of `track` plays, as the bytes of the file it is exported
/// as.
fn heard(track: &AudioTrack, root: &Path) -> Vec<u8> {
    let clips: Vec<LaneClip> = track
        .clips
        .iter()
        .map(|c| LaneClip {
            path: c.audio_file_path.clone(),
            start_ms: c.start_ms,
            duration_ms: c.duration_ms,
        })
        .collect();
    let dest = root.join("heard.wav").to_string_lossy().into_owned();
    let app = Arc::new(LocalStorageService::with_root(root.join("app")));
    let pick = dest.clone();
    let exporter = AudioExporter::new(Arc::new(AudioFileService::new(app)), move |_| {
        Ok(Some(pick.clone()))
    })
    .with_finalizer(Arc::new(RecordingFinalizer::for_testing()));
    let said = exporter.export_lane(&clips, "Heard.wav", "take");
    assert_eq!(said, Ok(Some(format!("Exported to {dest}"))));
    std::fs::read(&dest).unwrap()
}

/// The view model's options: the app's defaults (the native engine, the
/// engine's waveform decode), and a quit registry of the test's own.
#[cfg(feature = "device")]
fn options() -> Options {
    Options {
        finalizer: Some(Arc::new(RecordingFinalizer::for_testing())),
        ..Options::default()
    }
}

/// No engine in this build (see the module doc): the waveform analysis over
/// the WAV reader's decode of the imported file.
#[cfg(not(feature = "device"))]
fn options() -> Options {
    use vocara_services::audio_dsp::read_wav_mono;
    use vocara_services::engine::media::MediaError;
    use vocara_services::engine::Pcm;
    use vocara_services::waveform_service::{analyze_with, DEFAULT_TARGET_BUCKETS};
    Options {
        finalizer: Some(Arc::new(RecordingFinalizer::for_testing())),
        analyze: Some(Arc::new(|path: &str| {
            analyze_with(path, DEFAULT_TARGET_BUCKETS, |p| {
                let bytes = std::fs::read(p).map_err(|_| MediaError::Read)?;
                Ok(read_wav_mono(&bytes)
                    .map(|pcm| Pcm::mono(pcm.samples, u32::try_from(pcm.sample_rate).unwrap_or(0))))
            })
            .map_err(|e| e.0)
        })),
        ..Options::default()
    }
}

/// Runs the view model's effects on the test thread, in order, answering
/// each as the screen will.
struct Rig {
    vm: SongPracticeDetailViewModel,
    queue: VecDeque<Effect>,
    toasts: Vec<String>,
    replies: Vec<Reply>,
}

impl Rig {
    fn take(&mut self, effects: Vec<Effect>) {
        self.queue.extend(effects);
    }

    fn settle(&mut self) {
        while let Some(effect) = self.queue.pop_front() {
            let next = match effect {
                Effect::Run(job) => self.vm.job_done(job.run()),
                Effect::Analysis(job) => self.vm.analysis_job_done(job.run()),
                Effect::AnalysisMicPermission => self.vm.analysis_mic_permission_answered(false),
                Effect::MonitorMicPermission => self.vm.monitor_permission_answered(false),
                Effect::LaneHealRetry { .. } => Vec::new(),
                Effect::LookAtFiles { .. } => self.vm.look_at_files(),
                Effect::Toast(message) | Effect::ToastAfter(message) | Effect::Failed(message) => {
                    self.toasts.push(message);
                    Vec::new()
                }
                Effect::Reply(reply) => {
                    self.replies.push(reply);
                    Vec::new()
                }
                // Both the screen's to see to.
                Effect::TakeAdded { .. } | Effect::Leave => Vec::new(),
                Effect::StartRecording(_)
                | Effect::RecordingWork(_)
                | Effect::FinalizeTake(..)
                | Effect::FinalizeRetry { .. }
                | Effect::SaveRetry { .. }
                | Effect::InterpretationsCleanUp(..) => {
                    panic!(
                        "the pipeline records nothing, edits no interpretation and leaves no page"
                    )
                }
            };
            self.queue.extend(next);
        }
    }

    fn call(&mut self, f: impl FnOnce(&mut SongPracticeDetailViewModel) -> Vec<Effect>) {
        let effects = f(&mut self.vm);
        self.take(effects);
        self.settle();
    }
}

/// The song screen's view model on a new practice in `persistence`'s store,
/// its files under `root`, loaded.
fn open(persistence: &Persistence, root: &Path) -> (Rig, String) {
    let storage = Arc::new(LocalStorageService::with_root(root.join("app")));
    let repo = persistence.song_repo().clone();
    let practice_id = repo.create_practice("Pipeline test").unwrap().id;

    // Fire-and-forget load, matching the production wiring (the view model
    // tolerates attach-before-load).
    let app_settings = Arc::new(AppSettingsService::new(storage.clone()));
    app_settings.load();

    let deps = Deps {
        repository: repo as Arc<dyn SongPracticeRepository>,
        technique_repository: persistence.tech_repo().clone(),
        audio_files: Arc::new(AudioFileService::new(storage.clone())),
        spectrograms: Arc::new(SpectrogramService::new()),
        separation: Arc::new(FakeSourceSeparationService::default()),
        app_settings,
    };
    let (vm, effects) = SongPracticeDetailViewModel::new(deps, practice_id.clone(), options());
    let mut rig = Rig {
        vm,
        queue: VecDeque::new(),
        toasts: Vec::new(),
        replies: Vec::new(),
    };
    rig.take(effects);

    // Let the initial load settle.
    rig.settle();
    assert!(rig.vm.practice().is_some());
    (rig, practice_id)
}

#[test]
fn import_waveform_analysis_and_multi_track_playback_pipeline() {
    let tmp = tempfile::tempdir().unwrap();
    let wav_path = write_sine_wav(&tmp.path().join("tone.wav"), 1);
    let persistence = Persistence::memory().unwrap();
    let repo = persistence.song_repo().clone();
    let (mut rig, practice_id) = open(&persistence, tmp.path());

    // Import the generated tone as the accompaniment.
    let started = rig.vm.add_accompaniment(&wav_path.to_string_lossy());
    rig.take(started.effects);
    rig.settle();
    assert!(!rig.vm.busy());
    assert!(
        rig.replies.contains(&Reply::Imported {
            call: started.call,
            landed: true
        }),
        "the import answered its caller"
    );

    let accompaniment = rig
        .vm
        .practice()
        .unwrap()
        .accompaniment
        .clone()
        .unwrap_or_else(|| {
            panic!(
                "accompaniment should be set ({:?}, toasts {:?})",
                rig.vm.error_message(),
                rig.toasts
            )
        });
    assert!(
        !accompaniment
            .primary_clip()
            .expect("a clip")
            .waveform_peaks
            .is_empty(),
        "the waveform analysis should produce peaks"
    );
    assert!(
        accompaniment.duration_ms() > 500,
        "a ~1s tone should report a real duration"
    );
    assert_eq!(rig.vm.error_message(), None, "toasts: {:?}", rig.toasts);

    // Exercise the engine's transport: play, then pause.
    rig.call(|vm| vm.playback_do(|p, host| p.toggle_play(host)));
    std::thread::sleep(std::time::Duration::from_millis(400));
    rig.vm.drain_engine_events();
    rig.call(|vm| vm.playback_do(|p, host| p.toggle_play(host)));
    std::thread::sleep(std::time::Duration::from_millis(100));
    rig.vm.drain_engine_events();

    // Pin a note at the playhead on the accompaniment track.
    rig.call(|vm| {
        vm.add_note_at_playhead(&accompaniment.id, "test note")
            .effects
    });
    let notes = &rig
        .vm
        .practice()
        .unwrap()
        .accompaniment
        .as_ref()
        .unwrap()
        .notes;
    assert_eq!(notes.len(), 1);
    // ... and it landed in the store.
    let stored = repo.get_practice(&practice_id).unwrap();
    assert_eq!(stored.accompaniment.as_ref().unwrap().notes.len(), 1);

    rig.vm.dispose();
    rig.settle();
    assert!(!rig.vm.has_work_in_flight());
    let _ = std::fs::remove_dir_all(persistence.assets().root());
}

/// The samples of a WAV in the canonical layout ([`write_sine_wav`]'s, and
/// the app's own).
fn samples(path: &str) -> Vec<u8> {
    let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let data = bytes
        .windows(4)
        .position(|w| w == b"data")
        .expect("a data chunk");
    bytes[data + 8..].to_vec()
}

// Over the real files and store: "Merge with take below" gives a split back
// whole, and puts two takes on one lane without touching their audio.
#[test]
fn a_take_of_several_clips_splits_and_merges_back_as_it_sounded() {
    let tmp = tempfile::tempdir().unwrap();
    let sung = write_sine_wav(&tmp.path().join("sung.wav"), 3);
    let again = write_sine_wav(&tmp.path().join("again.wav"), 2);
    let persistence = Persistence::memory().unwrap();
    let repo = persistence.song_repo().clone();
    let (mut rig, practice_id) = open(&persistence, tmp.path());
    let started = rig.vm.add_vocal_take(&sung.to_string_lossy());
    rig.take(started.effects);
    rig.settle();
    let id = repo.get_practice(&practice_id).unwrap().vocal_tracks[0]
        .id
        .clone();
    // Sung again over its middle (out of phase with it), and once more later.
    for at in [1_001, 5_000] {
        let path = again.to_string_lossy();
        rig.call(|vm| vm.add_clip_to_take(&id, &path, Some(at)).effects);
    }
    let whole = repo.get_practice(&practice_id).unwrap();
    let whole = Arc::clone(&whole.vocal_tracks[0]);
    assert_eq!(whole.clips.len(), 3, "{:?}", rig.toasts);
    let sound = heard(&whole, tmp.path());

    // Through the two that overlap, then between the clips.
    for at in [1_777, 4_000] {
        let to = std::time::Duration::from_millis(at);
        rig.call(|vm| vm.playback_do(|p, _| p.set_position(to)));
        rig.call(|vm| vm.split_track_at_playhead(&id));
        let split = repo.get_practice(&practice_id).unwrap();
        assert_eq!(split.vocal_tracks.len(), 2, "{:?}", rig.toasts);
        assert!(heard(&split.vocal_tracks[0], tmp.path()).len() < sound.len());
        rig.call(|vm| vm.merge_track_down(&id));
        let merged = repo.get_practice(&practice_id).unwrap();
        assert_eq!(merged.vocal_tracks.len(), 1, "{:?}", rig.toasts);
        let merged = &merged.vocal_tracks[0];
        let clips = |t: &AudioTrack| -> Vec<(i64, i64)> {
            let clips = t.clips.iter();
            clips.map(|c| (c.start_ms, c.duration_ms)).collect()
        };
        assert_eq!(clips(merged), clips(&whole), "split at {at}");
        assert!(heard(merged, tmp.path()) == sound, "split at {at}");
    }

    rig.vm.dispose();
    rig.settle();
    let _ = std::fs::remove_dir_all(persistence.assets().root());
}

/// Numbers below a bound, the same every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n
    }
}

/// Writes `frames` of noise as [`write_sine_wav`] writes a tone: no two
/// stretches of it are alike.
fn write_noise_wav(path: &Path, frames: u64, rng: &mut Rng) -> PathBuf {
    let len = u32::try_from(frames * 2).unwrap();
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + len).to_le_bytes());
    bytes.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend(ENGINE_RATE.to_le_bytes());
    bytes.extend((ENGINE_RATE * 2).to_le_bytes());
    bytes.extend(b"\x02\0\x10\0data");
    bytes.extend(len.to_le_bytes());
    for _ in 0..frames {
        let sample = i16::try_from(rng.below(20_001)).unwrap() - 10_000;
        bytes.extend(sample.to_le_bytes());
    }
    std::fs::write(path, bytes).unwrap();
    path.to_path_buf()
}

/// What `takes` play together, from the first of them.
fn heard_together(takes: &[Arc<AudioTrack>], root: &Path) -> Vec<i32> {
    let start = |t: &AudioTrack| t.clips.iter().map(|c| c.start_ms).min().unwrap();
    let origin = takes.iter().map(|t| start(t)).min().unwrap();
    let mut mix: Vec<i32> = Vec::new();
    for take in takes {
        let at = usize::try_from(start(take) - origin).unwrap() * ENGINE_RATE as usize / 1_000;
        let file = heard(take, root);
        let samples = file[44..].as_chunks::<2>().0;
        mix.resize(mix.len().max(at + samples.len()), 0);
        for (i, sample) in samples.iter().enumerate() {
            mix[at + i] += i32::from(i16::from_le_bytes(*sample));
        }
    }
    mix
}

// Lanes of clips of any length, some laid end to end, split anywhere: at
// where a clip starts or ends, and near it, too. Cut just where a clip on
// top starts or ends, the one below ended or came back with a click, and
// a merge kept it, for it could not tell its halves.
#[test]
fn any_split_sounds_as_the_take_did_and_so_does_merging_it_again() {
    let mut rng = Rng(0xfeed_beef_1234);
    let (mut split_at_all, mut at_edges) = (0, 0);
    for lane in 0..10 {
        let tmp = tempfile::tempdir().unwrap();
        let persistence = Persistence::memory().unwrap();
        let repo = persistence.song_repo().clone();
        let (mut rig, practice_id) = open(&persistence, tmp.path());
        let takes = || {
            repo.get_practice(&practice_id)
                .unwrap()
                .vocal_tracks
                .clone()
        };
        let first = 20_000 + rng.below(28_000);
        let first = write_noise_wav(&tmp.path().join("0.wav"), first, &mut rng);
        let started = rig.vm.add_vocal_take(&first.to_string_lossy());
        rig.take(started.effects);
        rig.settle();
        let id = takes()[0].id.clone();
        for i in 1..2 + rng.below(4) {
            let frames = 4_000 + rng.below(16_000);
            let file = write_noise_wav(&tmp.path().join(format!("{i}.wav")), frames, &mut rng);
            let clips = &takes()[0].clips;
            let other = &clips[usize::try_from(rng.below(clips.len() as u64)).unwrap()];
            let at = match rng.below(4) {
                0 => other.end_ms(),
                1 => other.start_ms,
                _ => i64::try_from(rng.below(800)).unwrap(),
            };
            rig.call(|vm| {
                vm.add_clip_to_take(&id, &file.to_string_lossy(), Some(at))
                    .effects
            });
        }
        let whole = Arc::clone(&takes()[0]);
        let sound = heard_together(&[Arc::clone(&whole)], tmp.path());
        let edges: Vec<i64> = whole
            .clips
            .iter()
            .flat_map(|c| [c.start_ms, c.end_ms()])
            .collect();
        for _ in 0..6 {
            let edge = edges[usize::try_from(rng.below(edges.len() as u64)).unwrap()];
            let near = i64::try_from(rng.below(51)).unwrap() - 25;
            let cut = match rng.below(4) {
                0 => i64::try_from(rng.below(1_000)).unwrap(),
                1 | 2 => edge,
                _ => (edge + near).max(0),
            };
            let what = format!("lane {lane}, {edges:?} split at {cut}");
            let to = std::time::Duration::from_millis(cut.unsigned_abs());
            rig.call(|vm| vm.playback_do(|p, _| p.set_position(to)));
            let offered = rig.vm.offers_split(&takes()[0]);
            rig.call(|vm| vm.split_track_at_playhead(&id));
            let halves = takes();
            assert_eq!(halves.len(), 1 + usize::from(offered), "{what}");
            if !offered {
                continue;
            }
            split_at_all += 1;
            at_edges += usize::from(edges.contains(&cut));
            assert!(heard_together(&halves, tmp.path()) == sound, "{what}");
            rig.call(|vm| vm.merge_track_down(&id));
            let merged = takes();
            assert_eq!(merged.len(), 1, "{what}: {:?}", rig.toasts);
            // Where three others meet, a clip under them can stay in two:
            // which ones were its halves is not to be told, and not heard.
            let meet = edges.iter().filter(|e| **e == cut).count();
            assert!(
                merged[0].clips.len() <= whole.clips.len() || meet > 2,
                "{what}"
            );
            assert!(heard_together(&merged, tmp.path()) == sound, "{what}");
        }
        rig.vm.dispose();
        rig.settle();
        let _ = std::fs::remove_dir_all(persistence.assets().root());
    }
    // Enough of them were split at all, and just at an edge.
    assert!(split_at_all > 10, "{split_at_all}");
    assert!(at_edges > 5, "{at_edges}");
}

#[test]
fn a_split_merges_back_whole_and_takes_merge_where_they_lie() {
    let tmp = tempfile::tempdir().unwrap();
    let sung = write_sine_wav(&tmp.path().join("sung.wav"), 3);
    let again = write_sine_wav(&tmp.path().join("again.wav"), 2);
    let persistence = Persistence::memory().unwrap();
    let repo = persistence.song_repo().clone();
    let (mut rig, practice_id) = open(&persistence, tmp.path());
    for path in [&sung, &again] {
        let started = rig.vm.add_vocal_take(&path.to_string_lossy());
        rig.take(started.effects);
        rig.settle();
    }
    let practice = repo.get_practice(&practice_id).unwrap();
    let [first, second] = &practice.vocal_tracks[..] else {
        panic!("two takes ({:?})", rig.toasts);
    };
    let (first, second) = (Arc::clone(first), Arc::clone(second));
    let whole = first.clips[0].clone();
    rig.call(|vm| vm.add_note(&first.id, 2_000, None, "after the cut").effects);

    // Split at 1.234 s, then merged: the take as it was, sample for sample.
    rig.call(|vm| vm.playback_do(|p, _| p.set_position(std::time::Duration::from_millis(1234))));
    rig.call(|vm| vm.split_track_at_playhead(&first.id));
    assert_eq!(rig.vm.practice().unwrap().vocal_tracks.len(), 3);
    rig.call(|vm| vm.merge_track_down(&first.id));
    let practice = repo.get_practice(&practice_id).unwrap();
    assert_eq!(practice.vocal_tracks.len(), 2, "{:?}", rig.toasts);
    let merged = &practice.vocal_tracks[0];
    assert_eq!(merged.clips.len(), 1);
    assert_eq!(merged.clips[0].start_ms, whole.start_ms);
    assert_eq!(merged.clips[0].duration_ms, whole.duration_ms);
    assert_eq!(merged.clips[0].waveform_peaks, whole.waveform_peaks);
    assert_eq!(
        samples(&merged.clips[0].audio_file_path),
        samples(&whole.audio_file_path)
    );
    assert_eq!(merged.notes[0].position_ms, 2_000);

    // The second take, moved to 10 s, merged into the first: both clips
    // where they were, playing the files they played.
    let second_clip = second.clips[0].clone();
    // The app's copy of it, at the engine's rate where it could make one.
    let second_sung = samples(&second_clip.audio_file_path);
    rig.vm
        .move_clip_start_live(&second.id, &second_clip.id, 10_000);
    rig.call(|vm| vm.commit_track_move());
    rig.call(|vm| vm.merge_track_down(&first.id));
    let practice = repo.get_practice(&practice_id).unwrap();
    assert_eq!(practice.vocal_tracks.len(), 1, "{:?}", rig.toasts);
    let lane = &practice.vocal_tracks[0];
    assert_eq!(lane.clips.len(), 2);
    assert_eq!(lane.clips[1].start_ms, 10_000);
    assert_eq!(lane.clips[1].audio_file_path, second_clip.audio_file_path);
    assert_eq!(lane.clips[1].waveform_peaks, second_clip.waveform_peaks);
    assert_eq!(samples(&lane.clips[1].audio_file_path), second_sung);
    // Home's card draws the lane as the page does: sound at both, nothing
    // between them.
    let previews = repo.list_practice_previews().unwrap();
    let card = previews.iter().find(|p| p.id == practice_id).unwrap();
    assert_eq!(card.length_ms, practice.content_end_ms());
    let at = |ms: i64| {
        let i = ms * i64::try_from(card.peaks.len()).unwrap() / card.length_ms;
        card.peaks[usize::try_from(i).unwrap()]
    };
    assert!(at(1_500) > 0.0 && at(11_000) > 0.0, "both clips drawn");
    assert_eq!(at(6_500), 0.0, "silent between them");

    rig.vm.dispose();
    rig.settle();
    let _ = std::fs::remove_dir_all(persistence.assets().root());
}
