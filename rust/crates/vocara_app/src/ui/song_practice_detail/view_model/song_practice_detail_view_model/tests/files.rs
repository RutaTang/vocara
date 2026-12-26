//! The song's audio files changing, going and coming back while it is open,
//! end to end on the real store. What a file "holds" is a number: its
//! analysis is that many frames long, and its waveform that high.

use std::sync::atomic::AtomicBool;

use vocara_model::util::lru_bytes_cache::LruBytesBudget;
use vocara_services::audio_file_service::AudioFileService;

use super::super::super::analysis_cache::tests::{metrics, spec};
use super::super::super::analysis_cache::{file_at, DockTab, FinishedAnalyses, STILL_WRITTEN};
use super::super::files::FileWaveform;
use super::super::jobs::Output;
use super::save_base::{remote, Library, Parking};
use super::*;

fn held(path: &str) -> Option<usize> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn put(path: &str, n: usize) {
    std::fs::write(path, n.to_string()).expect("written");
}

/// Makes the file at `path` one written `secs` from now.
fn written_in(path: &str, secs: u64) {
    let file = std::fs::File::options().write(true).open(path);
    let at = std::time::SystemTime::now() + Duration::from_secs(secs);
    file.expect("the file").set_modified(at).expect("its time");
}

/// The waveform of a file that holds `n`.
fn wave(n: usize) -> Vec<f64> {
    vec![n as f64 / 1000.0; 4]
}

/// Analyses of what the file held as it was read.
#[derive(Default)]
struct ReadsFiles {
    /// When set, an analysis parks on it once it has read its file.
    read: Mutex<Option<Arc<Gate>>>,
    /// How long one takes once it has read its file.
    takes: Mutex<Duration>,
    computes: AtomicUsize,
    /// No file can be read.
    denied: AtomicBool,
}

impl SpectrogramAnalyses for ReadsFiles {
    fn compute_from_file(
        &self,
        path: &str,
        params: AnalysisParams,
        wanted: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<Spectrogram>>> {
        let both = self.compute_both_from_file(path, params, wanted)?;
        Ok(both.and_then(|b| b.spectrogram))
    }

    fn compute_metrics_from_file(
        &self,
        path: &str,
        params: AnalysisParams,
        wanted: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<Arc<VoiceMetrics>>> {
        let both = self.compute_both_from_file(path, params, wanted)?;
        Ok(both.and_then(|b| b.metrics))
    }

    fn compute_both_from_file(
        &self,
        path: &str,
        _params: AnalysisParams,
        _wanted: Option<&dyn Fn() -> bool>,
    ) -> std::io::Result<Option<TakeAnalysisBundle>> {
        self.computes.fetch_add(1, Ordering::SeqCst);
        if self.denied.load(Ordering::SeqCst) {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let read = held(path);
        let gate = guard(&self.read).clone();
        if let Some(gate) = gate {
            gate.wait();
        }
        let takes = *guard(&self.takes);
        std::thread::sleep(takes);
        Ok(read.map(|frames| TakeAnalysisBundle {
            spectrogram: Some(spec(frames, 2)),
            metrics: Some(metrics(frames)),
            ..TakeAnalysisBundle::default()
        }))
    }

    fn why_none(&self, path: &str) -> NoAnalysis {
        match held(path) {
            None if std::fs::metadata(path).is_ok_and(|file| file.len() == 0) => {
                NoAnalysis::Damaged
            }
            None => NoAnalysis::Missing,
            Some(_) if self.denied.load(Ordering::SeqCst) => NoAnalysis::Unreadable,
            Some(_) => NoAnalysis::Failed,
        }
    }

    fn can_be_read(&self, path: &str) -> bool {
        !self.denied.load(Ordering::SeqCst) && held(path).is_some()
    }
}

/// A song with a take and a backing, open with the take in the dock's Pitch
/// tab and folded out.
struct Open {
    lib: Library,
    id: String,
    take: String,
    /// The take's file and the backing's.
    voice: String,
    backing: String,
    spectro: Arc<ReadsFiles>,
    engine: Arc<FakeEngine>,
    finalizer: Arc<RecordingFinalizer>,
    /// The app's analyses, which outlive the page.
    finished: Arc<FinishedAnalyses>,
    /// The waveforms measured, and when set, what each parks on once it has
    /// read its file.
    measures: Arc<AtomicUsize>,
    measured: Arc<Mutex<Option<Arc<Gate>>>>,
}

impl Open {
    fn new() -> (Open, Screen) {
        let (o, mut s) = Open::unread();
        s.settle();
        (o, s)
    }

    /// The same, its analysis still to land.
    fn unread() -> (Open, Screen) {
        let lib = Library::new();
        let p = lib.seed_of_files(("20", 1000, wave(20)), ("10", 1000, wave(10)));
        let path = |t: &AudioTrack| t.clips[0].audio_file_path.clone();
        let voice = path(&p.vocal_tracks[0]);
        let backing = path(p.accompaniment.as_ref().expect("the backing"));
        let o = Open {
            id: p.id.clone(),
            take: p.vocal_tracks[0].id.clone(),
            voice,
            backing,
            spectro: Arc::default(),
            engine: Arc::default(),
            finalizer: Arc::new(RecordingFinalizer::for_testing()),
            finished: Arc::new(FinishedAnalyses::new(&LruBytesBudget::new(1 << 30))),
            measures: Arc::default(),
            measured: Arc::default(),
            lib,
        };
        let mut s = o.open(Arc::clone(&o.lib.repo) as Arc<dyn SongPracticeRepository>);
        o.show(&mut s);
        (o, s)
    }

    /// Selects the take, with the dock and its lanes open.
    fn show(&self, s: &mut Screen) {
        let take = &self.take;
        s.act(|vm| vm.select_track(take));
        s.act(|vm| vm.analysis_do(|a, h| a.show_dock_tab(DockTab::Pitch, h)));
        s.act(|vm| vm.analysis_do(|a, h| a.toggle_track_expanded(take, h)));
    }

    /// The song, or another over the same library, opened anew.
    fn opened(&self, id: &str) -> Screen {
        self.open_song(
            id,
            Arc::clone(&self.lib.repo) as Arc<dyn SongPracticeRepository>,
        )
    }

    fn open(&self, repository: Arc<dyn SongPracticeRepository>) -> Screen {
        self.open_song(&self.id, repository)
    }

    fn open_song(&self, id: &str, repository: Arc<dyn SongPracticeRepository>) -> Screen {
        let mut s = self.opening(id, repository);
        s.settle();
        s
    }

    fn opening(&self, id: &str, repository: Arc<dyn SongPracticeRepository>) -> Screen {
        let storage = LocalStorageService::with_root(&self.lib.root);
        let files = Arc::new(AudioFileService::new(Arc::new(storage)));
        let (measures, measured) = (Arc::clone(&self.measures), Arc::clone(&self.measured));
        let spectro = Arc::clone(&self.spectro);
        let deps = Deps {
            repository,
            technique_repository: Arc::new(FakeTechRepo::default()),
            audio_files: FakeFiles::new(Arc::default()),
            spectrograms: Arc::clone(&self.spectro) as Arc<dyn SpectrogramAnalyses>,
            separation: Arc::new(FakeSourceSeparationService { available: false }),
            app_settings: settings(),
        };
        let options = Options {
            engine: Some(EngineHandle::Other(
                Arc::clone(&self.engine) as Arc<dyn PlaybackEngine>
            )),
            edits: Some(Arc::new(AudioEditService::new(files))),
            finalizer: Some(Arc::clone(&self.finalizer)),
            analysis: AnalysisCacheOptions {
                finished: Some(Arc::clone(&self.finished)),
                ..AnalysisCacheOptions::default()
            },
            probe_duration: Some(Arc::new(|_: &str| Ok(None))),
            analyze: Some(Arc::new(move |path: &str| {
                let denied = spectro.denied.load(Ordering::SeqCst);
                let n = held(path).filter(|_| !denied).ok_or("unreadable")?;
                measures.fetch_add(1, Ordering::SeqCst);
                let gate = guard(&measured).clone();
                if let Some(gate) = gate {
                    gate.wait();
                }
                Ok(WaveformResult {
                    peaks: wave(n),
                    duration_ms: 1000,
                })
            })),
            ..Options::default()
        };
        Screen::open(deps, id, options)
    }

    /// What the dock and the take's folded-out lanes show the analysis of.
    fn shown(&self, s: &Screen) -> Option<usize> {
        let dock = s.vm.with_analysis(|a, h| {
            let metrics = a.selected_metrics(h).map(|m| m.frames);
            assert_eq!(metrics, a.selected_spectrogram(h).map(|s| s.frames));
            metrics
        });
        let lane =
            s.vm.with_analysis(|a, h| a.metrics_for(&self.take, h).map(|m| m.frames));
        assert_eq!(dock, lane);
        dock
    }

    fn says(&self, s: &Screen) -> Option<NoAnalysis> {
        s.vm.with_analysis(|a, h| a.no_analysis(h))
    }

    /// The peaks of the take's waveform, as the page holds them.
    fn drawn(&self, s: &Screen) -> Vec<f64> {
        s.track(&self.take).clips[0].waveform_peaks.clone()
    }

    /// And as the store keeps them, for every song with that audio and for
    /// Home, whose card shows as much.
    fn kept(&self) -> Vec<f64> {
        let p = self.lib.load(&self.id).aggregate;
        let kept = p.vocal_tracks[0].clips[0].waveform_peaks.clone();
        let previews = self.lib.repo.list_practice_previews().expect("read");
        let card = previews.iter().find(|p| p.id == self.id).expect("its card");
        let highest = card.peaks.iter().copied().fold(0.0, f32::max);
        assert_eq!(f64::from(highest), kept.iter().copied().fold(0.0, f64::max));
        // Kept as 32-bit floats.
        kept.iter().map(|p| (p * 1e6).round() / 1e6).collect()
    }

    fn path(&self, s: &Screen) -> String {
        s.track(&self.take).clips[0].audio_file_path.clone()
    }
}

// Another voice was put in the file's place while its analysis ran, and the
// old voice's curves stood over it until the song was opened again.
#[test]
fn a_file_replaced_as_it_is_analyzed_is_shown_as_it_is_now() {
    let (o, mut s) = {
        let gate = Gate::new();
        let (o, mut s) = Open::unread();
        s.settle();
        // Read anew from here on, with each analysis held once it has read.
        *guard(&o.spectro.read) = Some(Arc::clone(&gate));
        s.act(|vm| {
            vm.analysis_do(|a, h| {
                a.evict_analysis(&o.voice, false);
                a.ensure_selected_spectrogram(h)
            })
        });
        let before = 1 + o.spectro.computes.load(Ordering::SeqCst);
        s.pump_until(|_| o.spectro.computes.load(Ordering::SeqCst) >= before);
        put(&o.voice, 250);
        *guard(&o.spectro.read) = None;
        gate.open();
        (o, s)
    };
    s.settle();
    assert_eq!(o.shown(&s), Some(250));
    // Nobody looked but the analysis.
    assert_eq!(o.drawn(&s), wave(250), "nor is its waveform the old one's");
    assert_eq!(o.kept(), wave(20), "but that is kept, of what was imported");
}

#[test]
fn a_file_replaced_under_an_open_song_is_shown_as_it_is_once_looked_at() {
    let (o, mut s) = Open::new();
    assert_eq!(o.shown(&s), Some(20));
    let computes = || o.spectro.computes.load(Ordering::SeqCst);
    let syncs = o.engine.syncs();
    // Nothing happened to it: nothing is read again.
    let before = computes();
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!((computes(), o.engine.syncs()), (before, syncs));

    put(&o.voice, 250);
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(o.shown(&s), Some(250));
    assert_eq!(o.drawn(&s), wave(250));
    assert_eq!(o.kept(), wave(20));
    assert_eq!(computes(), before + 1, "once");
    assert!(o.engine.syncs() > syncs, "and played as it is");
    assert_eq!(s.toasts, Vec::<String>::new());
}

// The page looked at every file analyzed since the app started before it
// opened, on the UI thread: it opens now, and its own files are looked at.
#[test]
fn what_was_analyzed_of_a_file_that_changed_while_its_song_was_closed_goes_as_it_opens() {
    let (o, s) = Open::new();
    let computes = || o.spectro.computes.load(Ordering::SeqCst);
    let before = computes();
    drop(s);
    let open_and_show = || {
        let mut s = o.opening(
            &o.id,
            Arc::clone(&o.lib.repo) as Arc<dyn SongPracticeRepository>,
        );
        s.pump_until(|s| s.vm.practice().is_some());
        o.show(&mut s);
        assert_eq!(o.shown(&s), Some(20), "kept, and not looked at yet");
        s.settle();
        s
    };
    let s = open_and_show();
    assert_eq!((o.shown(&s), computes()), (Some(20), before));
    drop(s);
    put(&o.voice, 250);
    let s = open_and_show();
    assert_eq!((o.shown(&s), computes()), (Some(250), before + 1));
}

#[test]
fn a_file_gone_from_an_open_song_is_missing_and_back_when_it_is() {
    let (o, mut s) = Open::new();
    let aside = format!("{}.aside", o.voice);
    std::fs::rename(&o.voice, &aside).expect("moved away");
    s.act(|vm| vm.look_at_files());
    s.settle();
    // As the song opens without it.
    assert_eq!(
        o.path(&s),
        o.lib.load(&o.id).aggregate.vocal_tracks[0].clips[0].audio_file_path
    );
    assert_ne!(o.path(&s), o.voice);
    assert_eq!(o.shown(&s), None);
    assert_eq!(o.says(&s), Some(NoAnalysis::Missing));
    assert!(!guard(&o.engine.last_paths).contains(&o.voice));

    std::fs::rename(&aside, &o.voice).expect("put back");
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(o.path(&s), o.voice);
    assert_eq!(o.shown(&s), Some(20));
    assert_eq!(o.says(&s), None);
    assert!(guard(&o.engine.last_paths).contains(&o.voice));

    // Another in its place is not taken for the one that went.
    std::fs::remove_file(&o.voice).expect("removed");
    s.act(|vm| vm.look_at_files());
    s.settle();
    put(&o.voice, 250);
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(o.shown(&s), Some(250));
    assert_eq!(o.drawn(&s), wave(250));
}

// Its clip looked as it did with its file, on its own lane and in the
// master's envelope.
#[test]
fn a_clip_knows_that_its_file_is_gone_until_it_is_back() {
    let (o, mut s) = Open::new();
    let loudest = |s: &Screen| {
        let master = s.vm.with_mixer(|m, h| m.master_waveform_peaks(h));
        master.iter().copied().fold(0.0, f64::max) as f32
    };
    let missing = |s: &Screen| s.vm.is_missing(&s.track(&o.take).clips[0]);
    let (whole, backing) = (wave(20)[0] as f32, wave(10)[0] as f32);
    assert_eq!((missing(&s), loudest(&s)), (false, whole));
    let aside = format!("{}.aside", o.voice);
    for round in 0..2 {
        std::fs::rename(&o.voice, &aside).expect("moved away");
        s.act(|vm| vm.look_at_files());
        s.settle();
        assert_eq!((missing(&s), loudest(&s)), (true, backing), "{round}");
        std::fs::rename(&aside, &o.voice).expect("put back");
        s.act(|vm| vm.look_at_files());
        s.settle();
        assert_eq!((missing(&s), loudest(&s)), (false, whole), "{round}");
    }
}

// Gone before its analysis read it: the tabs said so, and went on saying it
// once the file was back.
#[test]
fn a_file_an_analysis_did_not_find_is_looked_for_from_then_on() {
    let (o, mut s) = Open::new();
    let aside = format!("{}.aside", o.voice);
    std::fs::rename(&o.voice, &aside).expect("moved away");
    s.act(|vm| {
        vm.analysis_do(|a, h| {
            a.evict_analysis(&o.voice, false);
            a.ensure_selected_spectrogram(h)
        })
    });
    s.settle();
    assert_ne!(o.path(&s), o.voice);
    assert_eq!(o.says(&s), Some(NoAnalysis::Missing));
    std::fs::rename(&aside, &o.voice).expect("put back");
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(o.shown(&s), Some(20));
}

#[test]
fn play_looks_at_the_files_and_says_which_is_gone() {
    let (o, mut s) = Open::new();
    let gone = "The audio file of the backing track is missing.";
    for round in 0..2 {
        std::fs::remove_file(&o.backing).expect("removed");
        s.act(|vm| vm.toggle_play());
        s.settle();
        assert_eq!(s.toasts, [gone], "round {round}: as it plays");
        s.act(|vm| vm.toggle_play());
        s.act(|vm| vm.toggle_play());
        s.settle();
        assert_eq!(s.toasts, [gone], "round {round}: once");
        s.act(|vm| vm.toggle_play());
        // Back, and gone again: that is said again.
        put(&o.backing, 10);
        s.act(|vm| vm.look_at_files());
        s.settle();
        s.toasts.clear();
    }
}

// It went as the song was opened, between its read and the first look: it was
// taken for one that never was there, and nothing told.
#[test]
fn a_file_gone_before_it_is_first_looked_at_is_missing() {
    let (o, s) = Open::new();
    drop(s);
    let (voice, backing) = (o.voice.clone(), o.backing.clone());
    let repo = Parking::over(&o.lib).after_load(move || {
        for file in [voice, backing] {
            std::fs::remove_file(file).expect("removed");
        }
    });
    let mut s = o.open(Arc::new(repo));
    assert_ne!(o.path(&s), o.voice, "as the song opens without it");
    s.act(|vm| vm.toggle_play());
    s.settle();
    let gone =
        "The audio files of the backing track and the take \u{201c}Take 1\u{201d} are missing.";
    assert_eq!(s.toasts, [gone]);
}

// The song read again for something else had it back already, and it was not
// told the second time.
#[test]
fn a_file_back_with_a_sync_or_a_save_is_said_to_be_gone_again() {
    let (o, mut s) = Open::new();
    let gone = "The audio file of the backing track is missing.";
    let play = |s: &mut Screen| {
        s.toasts.clear();
        s.act(|vm| vm.toggle_play());
        s.settle();
        s.act(|vm| vm.toggle_play());
        std::mem::take(&mut s.toasts)
    };
    let take = o.take.clone();
    type Read<'a> = Box<dyn FnOnce(&mut Screen) + 'a>;
    let sync: Read = Box::new(|s| s.act(|vm| vm.on_remote_applied(&remote(&o.id))));
    let save: Read = Box::new(|s| s.act(|vm| vm.rename_track(&take, "Renamed")));
    let failed_save: Read = Box::new(|s| {
        o.lib.refuse_writes();
        s.act(|vm| vm.rename_track(&take, "Not saved"));
    });
    for read_again in [sync, save, failed_save] {
        std::fs::remove_file(&o.backing).expect("removed");
        assert_eq!(play(&mut s), [gone]);
        assert!(play(&mut s).is_empty(), "once");
        put(&o.backing, 10);
        read_again(&mut s);
        s.settle();
        let named = s.practice().accompaniment.as_ref().expect("the backing");
        assert_eq!(named.clips[0].audio_file_path, o.backing, "it is back");
    }
    std::fs::remove_file(&o.backing).expect("removed");
    assert_eq!(play(&mut s), [gone]);
}

// The change waits for what the user is doing, and is not forgotten.
#[test]
fn a_change_found_during_an_edit_is_taken_in_after_it() {
    let (o, mut s) = Open::new();
    let take = o.take.clone();
    // A fader held.
    s.act(|vm| vm.mixer_do(|m, h| m.set_track_volume_live(h, &take, 0.5)));
    put(&o.voice, 250);
    std::fs::remove_file(&o.backing).expect("removed");
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(s.track(&take).volume, 0.5, "it stays where it is held");
    assert_eq!(o.drawn(&s).len(), 4);
    s.act(|vm| vm.mixer_do(|m, _| m.commit_track_volume()));
    s.settle();
    assert_eq!(s.track(&take).volume, 0.5);
    assert_eq!(o.shown(&s), Some(250));
    assert_eq!(o.drawn(&s), wave(250));
    s.act(|vm| vm.toggle_play());
    assert_eq!(
        s.toasts,
        ["The audio file of the backing track is missing."]
    );
}

// It was forgotten that it had been gone, and as the very file it was before
// is back, nothing had it read again.
#[test]
fn a_file_back_during_an_edit_is_taken_in_after_it() {
    let (o, mut s) = Open::new();
    let take = o.take.clone();
    let aside = format!("{}.aside", o.voice);
    std::fs::rename(&o.voice, &aside).expect("moved away");
    // The song can't be read for it, and goes on naming it.
    let failing = |_: &str| Err(store_error("unreadable"));
    o.lib.repo.set_debug_load_hook(Some(Arc::new(failing)));
    s.act(|vm| {
        vm.analysis_do(|a, h| {
            a.evict_analysis(&o.voice, false);
            a.ensure_selected_spectrogram(h)
        })
    });
    s.settle();
    assert_eq!(
        (o.path(&s), o.says(&s)),
        (o.voice.clone(), Some(NoAnalysis::Missing))
    );
    o.lib.repo.set_debug_load_hook(None);

    s.act(|vm| vm.mixer_do(|m, h| m.set_track_volume_live(h, &take, 0.5)));
    std::fs::rename(&aside, &o.voice).expect("put back");
    s.act(|vm| vm.look_at_files());
    s.settle();
    s.act(|vm| vm.mixer_do(|m, _| m.commit_track_volume()));
    s.settle();
    assert_eq!(o.shown(&s), Some(20));
}

// It was said once the fader was let go.
#[test]
fn a_file_gone_during_an_edit_is_said_to_be_as_it_plays() {
    let (o, mut s) = Open::new();
    let take = o.take.clone();
    s.act(|vm| vm.toggle_play());
    s.act(|vm| vm.mixer_do(|m, h| m.set_track_volume_live(h, &take, 0.5)));
    // Just after the look as it began to play, which still found it.
    let found = s.rx.recv_timeout(LANDS_WITHIN).expect("the look");
    std::fs::remove_file(&o.backing).expect("removed");
    s.act(|vm| vm.look_at_files());
    s.handle(found);
    s.settle();
    let gone = ["The audio file of the backing track is missing."];
    assert_eq!(s.toasts, gone);
    s.act(|vm| vm.mixer_do(|m, _| m.commit_track_volume()));
    s.settle();
    s.act(|vm| vm.toggle_play());
    s.act(|vm| vm.toggle_play());
    assert_eq!(s.toasts, gone, "once");
}

// The song deleted on another device meanwhile can't be read for its files:
// it is not asked for again and again.
#[test]
fn a_song_that_can_not_be_read_again_is_left_as_it_is() {
    let (o, mut s) = Open::new();
    o.lib.repo.delete_practice(&o.id).expect("deleted");
    std::fs::remove_file(&o.voice).expect("removed");
    for _ in 0..2 {
        s.act(|vm| vm.look_at_files());
        s.settle();
    }
    assert!(!s.vm.has_work_in_flight());
    assert_eq!(o.path(&s), o.voice);
}

// Its waveform was kept as that of the audio that belongs there, and nothing
// measured that again: it stood in the song, in every other with the same
// audio and on Home's card.
#[test]
fn a_file_put_right_while_its_song_is_closed_is_drawn_as_it_is() {
    let (o, mut s) = Open::new();
    let other = o
        .lib
        .seed_of_files(("20", 1000, wave(20)), ("10", 1000, wave(10)));
    let take_of = |s: &Screen| s.practice().vocal_tracks[0].clips[0].clone();
    let aside = format!("{}.aside", o.voice);
    std::fs::rename(&o.voice, &aside).expect("moved away");
    put(&o.voice, 250);
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(o.drawn(&s), wave(250), "as it is, while it is that one");
    // Nor does a later save keep it.
    let take = o.take.clone();
    s.act(|vm| vm.rename_track(&take, "Renamed"));
    s.settle();
    assert_eq!(s.track(&take).display_name, "Renamed");
    assert_eq!(o.drawn(&s), wave(250));
    assert_eq!(o.kept(), wave(20));
    drop(s);

    // The other song with that audio shows what lies there, too.
    let s = o.opened(&other.id);
    assert_eq!(take_of(&s).audio_file_path, o.voice, "one file for both");
    assert_eq!(take_of(&s).waveform_peaks, wave(250));
    drop(s);

    std::fs::rename(&aside, &o.voice).expect("put right");
    for id in [&o.id, &other.id] {
        let s = o.opened(id);
        assert_eq!(
            o.lib.load(id).aggregate.vocal_tracks,
            s.practice().vocal_tracks
        );
        assert!((take_of(&s).waveform_peaks[0] - 0.02).abs() < 1e-6);
    }
}

// The store has another waveform for it, which each of them brings.
#[test]
fn what_a_file_shows_stays_as_the_song_is_read_again_and_as_a_save_fails() {
    let (o, mut s) = Open::new();
    put(&o.voice, 250);
    s.act(|vm| vm.look_at_files());
    s.settle();
    s.act(|vm| vm.on_remote_applied(&remote(&o.id)));
    s.settle();
    assert_eq!(o.drawn(&s), wave(250));

    o.lib.refuse_writes();
    let take = o.take.clone();
    s.act(|vm| vm.rename_track(&take, "Renamed"));
    s.settle();
    assert_eq!(s.track(&take).display_name, "Take 1", "taken back");
    assert_eq!(o.drawn(&s), wave(250));
}

// Its waveform was saved, and where nothing can be written the page said that
// it couldn't save the user's changes, who had made none.
#[test]
fn a_file_that_changed_is_no_change_of_the_users() {
    let (o, mut s) = Open::new();
    o.lib.refuse_writes();
    put(&o.voice, 250);
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(o.drawn(&s), wave(250));
    assert_eq!(s.toasts, Vec::<String>::new());
}

// Nothing of it is kept, so it is told as the song is opened: by its length,
// or by its time if it is as long.
#[test]
fn a_file_replaced_for_good_is_drawn_as_it_is_each_time_its_song_is_opened() {
    for n in [250, 30] {
        let (o, mut s) = Open::new();
        put(&o.voice, n);
        written_in(&o.voice, 60);
        s.act(|vm| vm.look_at_files());
        s.settle();
        assert_eq!(o.drawn(&s), wave(n), "{n}: at once");
        drop(s);
        for _ in 0..2 {
            let mut s = o.opened(&o.id);
            assert_eq!(o.drawn(&s), wave(n), "{n}: opened again");
            assert!(!s.vm.has_work_in_flight());
            s.act(|vm| vm.look_at_files());
            s.settle();
            assert_eq!(s.toasts, Vec::<String>::new());
            assert_eq!(o.kept(), wave(20), "{n}");
        }
    }
}

// A library copied to another disk can have new times throughout.
#[test]
fn a_file_that_holds_what_was_imported_is_not_measured_again() {
    let (o, s) = Open::new();
    drop(s);
    written_in(&o.voice, 60);
    let s = o.opened(&o.id);
    assert_eq!(
        s.track(&o.take).clips,
        o.lib.load(&o.id).aggregate.vocal_tracks[0].clips
    );
    assert_eq!(o.measures.load(Ordering::SeqCst), 0);
}

// It is asked for by the user, and shows what lies there. What it keeps is
// still of the audio that belongs there.
#[test]
fn reanalyzing_a_take_keeps_its_waveform_only_if_its_file_is_its_own() {
    let (o, mut s) = Open::new();
    let take = o.take.clone();
    let aside = format!("{}.aside", o.voice);
    std::fs::rename(&o.voice, &aside).expect("moved away");
    put(&o.voice, 250);
    s.act(|vm| vm.reanalyze_track(&take));
    s.settle();
    assert_eq!(o.drawn(&s), wave(250));
    assert_eq!(o.kept(), wave(20));

    // A wrong one an earlier version kept.
    let mut wrong = o.lib.load(&o.id).aggregate;
    let mut of = (*wrong.vocal_tracks[0]).clone();
    of.clips[0].waveform_peaks = wave(250);
    wrong.vocal_tracks = vec![Arc::new(of)];
    o.lib.repo.save_practice(&wrong).expect("saved");
    assert_eq!(o.kept(), wave(250));
    std::fs::rename(&aside, &o.voice).expect("put right");
    s.act(|vm| vm.reanalyze_track(&take));
    s.settle();
    assert_eq!((o.drawn(&s), o.kept()), (o.drawn(&s), wave(20)));
    assert!((o.drawn(&s)[0] - 0.02).abs() < 1e-6);
}

// A copy is a file of its own, of what lay there: with the source's waveform
// it kept one that was not of it.
#[test]
fn a_copy_of_a_take_has_the_waveform_of_what_was_copied() {
    for looked in [true, false] {
        let (o, mut s) = Open::new();
        let take = o.take.clone();
        put(&o.voice, 250);
        if looked {
            s.act(|vm| vm.look_at_files());
            s.settle();
        }
        s.act(|vm| vm.duplicate_track(&take));
        s.settle();
        let copy = Arc::clone(&s.practice().vocal_tracks[1]);
        assert_eq!(held(&copy.clips[0].audio_file_path), Some(250));
        assert!((copy.clips[0].waveform_peaks[0] - 0.25).abs() < 1e-6);
        let kept = o.lib.load(&o.id).aggregate;
        assert_eq!(kept.vocal_tracks[1].clips, copy.clips, "looked: {looked}");
        assert_eq!(o.kept(), wave(20));
    }
}

// What was read is dropped if the page shows another practice by then: a
// sync's change was not shown until something else had the song read again.
#[test]
fn a_song_being_read_again_for_a_sync_takes_no_waveform_in_meanwhile() {
    let (o, mut s) = Open::new();
    let mut elsewhere = o.lib.load(&o.id).aggregate;
    elsewhere.title = "Renamed elsewhere".into();
    o.lib.repo.save_practice(&elsewhere).expect("saved");
    let gate = Gate::new();
    let parks = Arc::clone(&gate);
    o.lib
        .repo
        .set_debug_load_hook(Some(Arc::new(move |_: &str| {
            parks.wait();
            Ok(())
        })));
    s.act(|vm| vm.on_remote_applied(&remote(&o.id)));
    put(&o.voice, 250);
    s.act(|vm| vm.look_at_files());
    s.pump_until(|s| s.vm.files_were_looked_at() || o.drawn(s) == wave(250));
    gate.open();
    s.settle();
    assert_eq!(s.practice().title, "Renamed elsewhere");
    assert_eq!(o.drawn(&s), wave(250), "and the waveform once it was read");
}

impl Open {
    /// Has `n` lie in the backing's place as `act` has it measured, and
    /// `then` once that has read it. No analysis of the backing is shown,
    /// which would have seen that it changed.
    fn replace_as_it_is_measured(
        &self,
        s: &mut Screen,
        n: usize,
        act: impl FnOnce(&mut SongPracticeDetailViewModel) -> Vec<Effect>,
        then: impl FnOnce(&mut Screen),
    ) {
        let gate = Gate::new();
        *guard(&self.measured) = Some(Arc::clone(&gate));
        let before = self.measures.load(Ordering::SeqCst);
        put(&self.backing, n);
        s.act(act);
        s.pump_until(|_| self.measures.load(Ordering::SeqCst) > before);
        *guard(&self.measured) = None;
        then(s);
        gate.open();
        s.settle();
    }

    fn backing_drawn(&self, s: &Screen) -> Vec<f64> {
        let practice = s.practice();
        let backing = practice.accompaniment.as_ref().expect("the backing");
        backing.clips[0].waveform_peaks.clone()
    }
}

// Copied there still as it was measured, it was drawn as the part that was
// there until something else had it looked at.
#[test]
fn a_file_that_changes_while_its_waveform_is_measured_is_measured_again() {
    // While the song is open, as it is opened, and as the user asks for it.
    let (o, mut s) = Open::new();
    let look = |vm: &mut SongPracticeDetailViewModel| vm.look_at_files();
    let grow = |_: &mut Screen| put(&o.backing, 250);
    o.replace_as_it_is_measured(&mut s, 5, look, grow);
    assert_eq!(o.backing_drawn(&s), wave(250));

    let id = s.practice().accompaniment.as_ref().expect("it").id.clone();
    let grow = |_: &mut Screen| put(&o.backing, 6000);
    o.replace_as_it_is_measured(&mut s, 70, |vm| vm.reanalyze_track(&id), grow);
    assert_eq!(o.backing_drawn(&s), wave(6000));
    drop(s);

    let gate = Gate::new();
    *guard(&o.measured) = Some(Arc::clone(&gate));
    let before = o.measures.load(Ordering::SeqCst);
    let mut s = o.opening(
        &o.id,
        Arc::clone(&o.lib.repo) as Arc<dyn SongPracticeRepository>,
    );
    s.pump_until(|_| o.measures.load(Ordering::SeqCst) > before);
    put(&o.backing, 80000);
    *guard(&o.measured) = None;
    gate.open();
    s.settle();
    assert_eq!(o.backing_drawn(&s), wave(80000));
}

// It was all there again by the time it was told to be the take's own, but
// not as it was measured.
#[test]
fn a_waveform_of_a_part_of_a_takes_own_file_is_not_kept() {
    let (o, mut s) = Open::new();
    let take = o.take.clone();
    let gate = Gate::new();
    *guard(&o.measured) = Some(Arc::clone(&gate));
    put(&o.voice, 2);
    s.act(|vm| vm.reanalyze_track(&take));
    s.pump_until(|_| o.measures.load(Ordering::SeqCst) > 0);
    put(&o.voice, 20);
    *guard(&o.measured) = None;
    gate.open();
    s.settle();
    assert_eq!((o.drawn(&s), o.kept()), (wave(20), wave(20)));
}

// Two are measured at once, the one there first the longer.
#[test]
fn of_two_waveforms_of_one_file_the_one_of_what_was_there_last_is_drawn() {
    let (o, mut s) = Open::new();
    let first = file_at(&o.backing);
    let look = |vm: &mut SongPracticeDetailViewModel| vm.look_at_files();
    o.replace_as_it_is_measured(&mut s, 5, look, |s| {
        put(&o.backing, 250);
        s.act(|vm| vm.look_at_files());
        s.pump_until(|s| o.backing_drawn(s) == wave(250));
    });
    assert_eq!(o.backing_drawn(&s), wave(250));
    // Measured to its end before the other came, and told of after it.
    s.vm.file_waveforms_made(Output::FileWaveforms(vec![FileWaveform {
        path: o.backing.clone(),
        file: first,
        waveform: Some(WaveformResult {
            peaks: wave(10),
            duration_ms: 1000,
        }),
        written_to: false,
    }]));
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(o.backing_drawn(&s), wave(250));
}

// The answer that a file can't be read stood until the song was opened again:
// that it can be again shows in neither its length nor its time.
#[test]
fn a_file_that_can_be_read_again_is_shown_with_the_next_look() {
    let (o, mut s) = Open::new();
    let deny = |on: bool| o.spectro.denied.store(on, Ordering::SeqCst);
    let computes = || o.spectro.computes.load(Ordering::SeqCst);
    let another_take_and_back = |s: &mut Screen| {
        let backing = s.vm.practice().and_then(|p| p.accompaniment.clone());
        let backing = backing.expect("the backing").id.clone();
        s.act(|vm| vm.select_track(&backing));
        s.act(|vm| vm.select_track(&o.take));
    };
    for (n, look) in [(250, true), (300, false)] {
        deny(true);
        put(&o.voice, n);
        s.act(|vm| vm.look_at_files());
        s.settle();
        assert_eq!(o.says(&s), Some(NoAnalysis::Unreadable));
        let shown_again = |s: &mut Screen| match look {
            true => s.act(|vm| vm.look_at_files()),
            false => another_take_and_back(s),
        };
        // As long as it can't, that is all that is ever said, and nothing is
        // begun to say it again.
        let before = (computes(), o.engine.syncs());
        for _ in 0..3 {
            shown_again(&mut s);
            while s.in_flight > 0 {
                assert_eq!(o.says(&s), Some(NoAnalysis::Unreadable));
                let msg = s.rx.recv_timeout(LANDS_WITHIN).expect("the look");
                s.handle(msg);
            }
            assert_eq!(o.says(&s), Some(NoAnalysis::Unreadable));
        }
        assert_eq!((computes(), o.engine.syncs()), before);
        deny(false);
        shown_again(&mut s);
        s.settle();
        assert_eq!((o.shown(&s), o.says(&s)), (Some(n), None));
        assert_eq!(o.drawn(&s), wave(n));
        assert_eq!(computes(), before.0 + 1, "read once");
    }
}

// Each analysis found its file changed and began again at once, and each had
// what plays built anew: a file still being copied to its place was read
// without a pause for as long as that took.
#[test]
fn a_file_that_is_written_to_all_the_time_is_read_again_at_a_pace() {
    let (o, mut s) = Open::new();
    let computes = || o.spectro.computes.load(Ordering::SeqCst);
    let before = (computes(), o.engine.syncs());
    *guard(&o.spectro.takes) = Duration::from_millis(50);
    // Longer with each write, and holding the same.
    let path = o.voice.clone();
    let grow = move || {
        let file = std::fs::File::options().append(true).open(&path);
        std::io::Write::write_all(&mut file.expect("the file"), b"\n").expect("written");
    };
    grow();
    let writer = thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(3);
        while Instant::now() < until {
            thread::sleep(Duration::from_millis(10));
            grow();
        }
    });
    s.act(|vm| vm.look_at_files());
    s.settle();
    writer.join().expect("written to its end");
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(o.shown(&s), Some(20), "as it is in the end");
    let rounds = (computes() - before.0, o.engine.syncs() - before.1);
    // Once a second, and as it began and ended.
    assert!(rounds.0 <= 8 && rounds.1 <= 8, "{rounds:?} in 3 s");
}

// One whose first bytes weren't there yet would be told to be damaged.
#[test]
fn a_file_written_a_moment_ago_is_given_time_before_it_is_called_damaged() {
    let (o, mut s) = Open::new();
    let begun = Instant::now();
    std::fs::write(&o.voice, "").expect("emptied");
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!(o.says(&s), Some(NoAnalysis::Damaged));
    assert!(begun.elapsed() >= STILL_WRITTEN, "it can be on its way");

    // And once enough of it is there, it is read.
    put(&o.voice, 250);
    s.act(|vm| vm.look_at_files());
    s.settle();
    assert_eq!((o.shown(&s), o.says(&s)), (Some(250), None));
}

// The files of a song that was left went on being read, each as a whole.
#[test]
fn no_more_files_are_read_for_a_page_that_was_left() {
    let (o, mut s) = Open::new();
    let gate = Gate::new();
    *guard(&o.measured) = Some(Arc::clone(&gate));
    let before = o.measures.load(Ordering::SeqCst);
    put(&o.voice, 30);
    put(&o.backing, 40);
    s.act(|vm| vm.look_at_files());
    s.pump_until(|_| o.measures.load(Ordering::SeqCst) > before);
    s.vm.dispose();
    gate.open();
    s.settle();
    assert_eq!(o.measures.load(Ordering::SeqCst), before + 1);
}
