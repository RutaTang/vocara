//! The song's audio files changing, going and coming back while it is open,
//! end to end on the real store. What a file "holds" is a number: its
//! analysis is that many frames long, and its waveform that high.

use super::super::super::analysis_cache::tests::{metrics, spec};
use super::super::super::analysis_cache::DockTab;
use super::save_base::Library;
use super::*;

fn held(path: &str) -> Option<usize> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn put(path: &str, n: usize) {
    std::fs::write(path, n.to_string()).expect("written");
}

/// Analyses of what the file held as it was read.
#[derive(Default)]
struct ReadsFiles {
    /// When set, an analysis parks on it once it has read its file.
    read: Mutex<Option<Arc<Gate>>>,
    computes: AtomicUsize,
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
        let read = held(path);
        self.computes.fetch_add(1, Ordering::SeqCst);
        let gate = guard(&self.read).clone();
        if let Some(gate) = gate {
            gate.wait();
        }
        Ok(read.map(|frames| TakeAnalysisBundle {
            spectrogram: Some(spec(frames, 2)),
            metrics: Some(metrics(frames)),
            ..TakeAnalysisBundle::default()
        }))
    }

    fn why_none(&self, path: &str) -> NoAnalysis {
        match held(path) {
            None => NoAnalysis::Missing,
            Some(_) => NoAnalysis::Failed,
        }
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
        let p = lib.seed_with_backing(1000, 1000);
        let path = |t: &AudioTrack| t.clips[0].audio_file_path.clone();
        let voice = path(&p.vocal_tracks[0]);
        let backing = path(p.accompaniment.as_ref().expect("the backing"));
        put(&voice, 20);
        put(&backing, 10);
        let o = Open {
            id: p.id.clone(),
            take: p.vocal_tracks[0].id.clone(),
            voice,
            backing,
            spectro: Arc::default(),
            engine: Arc::default(),
            finalizer: Arc::new(RecordingFinalizer::for_testing()),
            lib,
        };
        let mut s = o.open(Arc::clone(&o.lib.repo) as Arc<dyn SongPracticeRepository>);
        let take = o.take.clone();
        s.act(|vm| vm.select_track(&take));
        s.act(|vm| vm.analysis_do(|a, h| a.show_dock_tab(DockTab::Pitch, h)));
        s.act(|vm| vm.analysis_do(|a, h| a.toggle_track_expanded(&take, h)));
        (o, s)
    }

    fn open(&self, repository: Arc<dyn SongPracticeRepository>) -> Screen {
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
            edits: Some(Arc::new(FakeEdits::default())),
            finalizer: Some(Arc::clone(&self.finalizer)),
            probe_duration: Some(Arc::new(|_: &str| Ok(None))),
            analyze: Some(Arc::new(|path: &str| {
                let n = held(path).ok_or("unreadable")?;
                Ok(WaveformResult {
                    peaks: vec![n as f64 / 1000.0; 4],
                    duration_ms: 1000,
                })
            })),
            ..Options::default()
        };
        let mut s = Screen::open(deps, &self.id, options);
        s.settle();
        s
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

    /// And as the next opening draws them.
    fn kept(&self) -> Vec<f64> {
        let p = self.lib.load(&self.id).aggregate;
        p.vocal_tracks[0].clips[0].waveform_peaks.clone()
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
    assert_eq!(o.drawn(&s), [0.25; 4], "nor is its waveform the old one's");
    assert_eq!(o.kept(), [0.25; 4], "nor as the song is opened again");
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
    assert_eq!(o.drawn(&s), [0.25; 4]);
    assert_eq!(o.kept(), [0.25; 4]);
    assert_eq!(computes(), before + 1, "once");
    assert!(o.engine.syncs() > syncs, "and played as it is");
    assert_eq!(s.toasts, Vec::<String>::new());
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
    assert_eq!(o.drawn(&s), [0.25; 4]);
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
    assert_eq!(o.kept(), Vec::<f64>::new(), "nothing is saved of it");
    s.act(|vm| vm.mixer_do(|m, _| m.commit_track_volume()));
    s.settle();
    assert_eq!(s.track(&take).volume, 0.5);
    assert_eq!(o.shown(&s), Some(250));
    assert_eq!(o.kept(), [0.25; 4]);
    s.act(|vm| vm.toggle_play());
    assert_eq!(
        s.toasts,
        ["The audio file of the backing track is missing."]
    );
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
