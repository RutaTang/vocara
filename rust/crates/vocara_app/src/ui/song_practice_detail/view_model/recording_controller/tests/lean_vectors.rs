//! Replays the courses that the Lean model computed
//! (`verification/vectors/recording.json`, theorems in
//! `verification/VocaraVerify/Recording.lean`) through the real controller, so
//! the proofs are about this code: every press and every answer, in the
//! model's order, leaves it in the model's state, with the takes where the
//! model has them, on real files. What the controller asked the screen for has
//! to be what the model says it waits for: an answer that nobody was asked
//! for never comes.
//!
//! The recorder is a double that takes one step at a time and gives up where
//! the real one does (`MicRecordingController::start`).

use std::fs;
use std::path::Path;

use serde_json::Value;
use vocara_services::mic_recording_controller::DestinationError;

use super::*;

/// The recorder: its start goes on to the next step when told to.
struct StepMic {
    s: Arc<Mutex<StepState>>,
    stop_gate: StopFinalizeGate,
}

#[derive(Default)]
struct StepState {
    recording: Option<String>,
    starting: bool,
    generation: u64,
    /// The worker's next step, and whether it goes well.
    go: Option<mpsc::Sender<bool>>,
    clean: bool,
}

impl MicRecorder for StepMic {
    fn level(&self) -> f64 {
        0.0
    }

    fn revision(&self) -> u64 {
        0
    }

    fn is_recording(&self) -> bool {
        guard(&self.s).recording.is_some()
    }

    fn is_starting(&self) -> bool {
        guard(&self.s).starting
    }

    fn feeding_monitor(&self) -> bool {
        false
    }

    fn invalidate_pending_start(&self) {
        let mut s = guard(&self.s);
        s.generation += 1;
        s.starting = false;
    }

    fn begin_start(&self, destination: RecordingPathStrategy) -> PendingStart {
        let (go, steps) = mpsc::channel();
        let generation = {
            let mut s = guard(&self.s);
            s.go = Some(go);
            s.starting = true;
            s.generation
        };
        let s = Arc::clone(&self.s);
        PendingStart::from_fn(move || {
            let goes_well = || steps.recv().unwrap_or(false);
            let abandoned = || guard(&s).generation != generation;
            let start = || {
                if !goes_well() {
                    return Ok(MicRecordingStart::Failed(
                        MicRecordingFailure::PermissionDenied,
                    ));
                }
                if abandoned() {
                    return Ok(MicRecordingStart::Invalidated);
                }
                let path = destination.create()?;
                let delivers = goes_well();
                if abandoned() || !delivers {
                    destination.discard(&path)?;
                    return Ok(if abandoned() {
                        MicRecordingStart::Invalidated
                    } else {
                        MicRecordingStart::Failed(MicRecordingFailure::InputNotDelivering)
                    });
                }
                fs::write(&path, recorded()).unwrap();
                guard(&s).recording = Some(path.clone());
                Ok(MicRecordingStart::Started(path))
            };
            let outcome = start();
            if !abandoned() {
                guard(&s).starting = false;
            }
            outcome
        })
    }

    fn tick(&self, _on_event: &mut dyn FnMut(MicEvent)) {}

    fn next_tick_due(&self) -> Option<Instant> {
        None
    }

    fn stop(&self) -> Option<MicRecordingStop> {
        let mut s = guard(&self.s);
        let path = s.recording.take()?;
        Some(MicRecordingStop {
            path,
            clean: s.clean,
            dropped_frames: 0,
        })
    }

    fn abort(&self) -> Result<(), DestinationError> {
        Ok(())
    }

    fn begin_stop_finalize(&self) -> StopFinalizeHold {
        self.stop_gate.begin()
    }

    fn dispose(&self) {
        let mut s = guard(&self.s);
        s.recording = None;
        s.generation += 1;
        s.starting = false;
    }
}

/// A file as the recorder writes it: mono, 32-bit float, a few samples.
fn recorded() -> Vec<u8> {
    let data = 64u32;
    let mut f = Vec::new();
    f.extend(b"RIFF");
    f.extend((36 + data).to_le_bytes());
    f.extend(b"WAVEfmt ");
    f.extend(16u32.to_le_bytes());
    f.extend(3u16.to_le_bytes());
    f.extend(1u16.to_le_bytes());
    f.extend(48_000u32.to_le_bytes());
    f.extend(192_000u32.to_le_bytes());
    f.extend(4u16.to_le_bytes());
    f.extend(32u16.to_le_bytes());
    f.extend(b"data");
    f.extend(data.to_le_bytes());
    f.resize(44 + data as usize, 0);
    f
}

/// What the start's worker tells the screen.
enum Told {
    Setup(TakeSetupRequest),
    Done(StartDone),
}

/// Where the start's worker is.
enum Worker {
    Idle,
    AtThePrompt,
    Asks(TakeSetupRequest),
    /// Its setup waits for the new lane.
    AwaitsLane,
    Opens,
    Back(StartDone),
}

/// What the controller asked the screen for, unanswered.
enum Asked {
    Lane(RecordingOp),
    Discard(RecordingOp, String),
    Sync(RecordingOp),
    Place(RecordingOp, RecordingJob),
    Retry(RecordingOp),
    Read(RecordingOp, crate::util::busy_gate::BusyRun<String>),
    Save(RecordingOp),
}

impl Asked {
    fn text(&self) -> String {
        match self {
            Asked::Lane(op) => format!("lane {}", op.0),
            Asked::Discard(op, _) => format!("discard {}", op.0),
            Asked::Sync(op) => format!("sync {}", op.0),
            Asked::Place(op, _) => format!("place {}", op.0),
            Asked::Retry(op) => format!("retry {}", op.0),
            Asked::Read(op, _) => format!("read {}", op.0),
            Asked::Save(op) => format!("save {}", op.0),
        }
    }
}

struct Course {
    c: RecordingController,
    host: Host,
    mic: Arc<StepMic>,
    graph: Arc<Graph>,
    files: Arc<Files>,
    /// Whether the next analysis of a take works.
    reads: Arc<AtomicBool>,
    worker: Worker,
    told: (mpsc::Sender<Told>, mpsc::Receiver<Told>),
    asked: Vec<Asked>,
    editing: bool,
    leaves: usize,
    discarded: Vec<String>,
    /// The takes that recorded: their start's number and their file.
    takes: Vec<(u64, String)>,
    /// The files of those whose stop has noted their place.
    noted: Vec<String>,
    quits: usize,
    released: Arc<AtomicUsize>,
    _dir: tempfile::TempDir,
}

fn sign(text: &str) -> bool {
    match text {
        "+" => true,
        "-" => false,
        other => panic!("a sign: {other}"),
    }
}

impl Course {
    fn new() -> Course {
        let dir = tempfile::tempdir().unwrap();
        let finalizer = finalizer();
        let mic = Arc::new(StepMic {
            s: Arc::default(),
            stop_gate: StopFinalizeGate::new(Arc::clone(&finalizer)),
        });
        let files = Arc::new(Files::default());
        guard(&files.s).dir = Some(dir.path().to_path_buf());
        let graph = Graph::new();
        let reads = Arc::new(AtomicBool::new(true));
        let analysis = Arc::clone(&reads);
        let c = RecordingController::with_options(
            Arc::new(LogEngine::default()),
            Some(graph.service()),
            Arc::clone(&files) as Arc<dyn AudioFiles>,
            Arc::new(Settings::default()),
            "p1",
            finalizer,
            RecordingControllerOptions {
                mic: Some(Arc::clone(&mic) as Arc<dyn MicRecorder>),
                analyze: Some(Arc::new(move |_: &str| {
                    if analysis.load(Ordering::SeqCst) {
                        Ok(WaveformResult {
                            peaks: Vec::new(),
                            duration_ms: 100,
                        })
                    } else {
                        Err("unreadable".to_string())
                    }
                })),
                request_permission: None,
                now: None,
            },
        );
        let mut song = practice();
        song.vocal_tracks.push(Arc::new(take("t2", "Take 2")));
        song.accompaniment = flow_practice(true).accompaniment;
        let mut host = Host::new(song);
        host.append_lane = None;
        host.position = ms(2500);
        Course {
            c,
            host,
            mic,
            graph,
            files,
            reads,
            worker: Worker::Idle,
            told: mpsc::channel(),
            asked: Vec::new(),
            editing: false,
            leaves: 0,
            discarded: Vec::new(),
            takes: Vec::new(),
            noted: Vec::new(),
            quits: 0,
            released: Arc::default(),
            _dir: dir,
        }
    }

    fn run(&mut self, effects: Vec<RecordingEffect>) {
        for effect in effects {
            match effect {
                RecordingEffect::Start(job) => {
                    let (tell, ask) = (self.told.0.clone(), self.told.0.clone());
                    thread::spawn(move || {
                        let done = job.run(move |request| {
                            let _ = ask.send(Told::Setup(request));
                        });
                        let _ = tell.send(Told::Done(done));
                    });
                    self.worker = Worker::AtThePrompt;
                }
                RecordingEffect::CreateEmptyTake(op) => self.asked.push(Asked::Lane(op)),
                RecordingEffect::DiscardEmptyTake(op, lane) => {
                    self.discarded.push(lane.clone());
                    self.asked.push(Asked::Discard(op, lane));
                }
                RecordingEffect::Resync(op) => self.asked.push(Asked::Sync(op)),
                RecordingEffect::Run(job) => match job.op {
                    Some(op) => self.asked.push(Asked::Place(op, job)),
                    None => {
                        let done = job.run();
                        let effects = self.c.job_done(done, &mut self.host);
                        self.run(effects);
                    }
                },
                RecordingEffect::Finalize(op, run) => self.asked.push(Asked::Read(op, run)),
                RecordingEffect::RetryFinalize { op, .. } => self.asked.push(Asked::Retry(op)),
                RecordingEffect::Save(op) => self.asked.push(Asked::Save(op)),
                RecordingEffect::Leave => self.leaves += 1,
                RecordingEffect::StopLiveView
                | RecordingEffect::SetRecordingPosition(_)
                | RecordingEffect::EnsureLoopRange
                | RecordingEffect::TrackAudioChanged(_)
                | RecordingEffect::GateError(_)
                | RecordingEffect::RequestMicPermission => {}
            }
        }
    }

    /// The question that `which` answers, taken.
    fn take_asked(&mut self, which: impl Fn(&Asked) -> bool) -> Option<Asked> {
        let at = self.asked.iter().position(which)?;
        Some(self.asked.remove(at))
    }

    /// The worker's next word.
    fn listen(&mut self) {
        let word = self.told.1.recv_timeout(Duration::from_secs(20));
        self.worker = match word.expect("the start's worker went silent") {
            Told::Setup(request) => Worker::Asks(request),
            Told::Done(done) => {
                if let StartOutcome::Settled(MicRecordingStart::Started(path)) = &done.outcome {
                    self.takes.push((done.op.0, path.clone()));
                }
                Worker::Back(done)
            }
        };
    }

    fn step_worker(&self, well: bool) {
        let go = guard(&self.mic.s).go.clone();
        go.expect("a start").send(well).expect("a worker");
    }

    /// The start or stop made last, whom an answer that nobody waits for is
    /// for.
    fn latest(&self) -> RecordingOp {
        RecordingOp(self.c.next_op)
    }

    fn quit(&mut self, kind: QuitKind) {
        let (quit, released) = (Arc::clone(&self.c.quit), Arc::clone(&self.released));
        thread::spawn(move || {
            quit.ask(kind);
            released.fetch_add(1, Ordering::SeqCst);
        });
        self.quits += 1;
        wait_for(|| self.c.has_quit_requests());
        let effects = self.c.serve_quit_requests();
        self.run(effects);
    }

    /// `act` with the stopped take's lane there or not.
    fn with_lane(
        &mut self,
        there: bool,
        act: impl FnOnce(&mut RecordingController, &mut Host) -> Vec<RecordingEffect>,
    ) {
        let lane = self.c.stop.as_ref().and_then(|s| s.target_id.clone());
        let rename = |host: &mut Host, from: &str, to: &str| {
            for t in &mut host.practice.vocal_tracks {
                if t.id == from {
                    Arc::make_mut(t).id = to.to_string();
                }
            }
        };
        if let (false, Some(lane)) = (there, &lane) {
            rename(&mut self.host, lane, "gone");
        }
        let effects = act(&mut self.c, &mut self.host);
        if let (false, Some(lane)) = (there, &lane) {
            rename(&mut self.host, "gone", lane);
        }
        self.run(effects);
    }

    /// The staged take out of the song on the screen, as another edit's
    /// failed save takes it.
    fn revert(&mut self, staged: &(String, Option<String>)) {
        let (lane, clip) = staged;
        match clip {
            Some(clip) => self.host.update_track(lane, &|t| {
                let mut t = t.clone();
                t.clips.retain(|c| &c.id != clip);
                t
            }),
            None => self.host.practice.vocal_tracks.retain(|t| &t.id != lane),
        }
    }

    fn saved(&mut self, op: RecordingOp, ok: bool, kept: bool, there: bool) {
        let staged = self.c.stop.as_ref().and_then(|s| s.staged.as_ref());
        let staged = staged.map(|s| (s.lane.clone(), s.clip.clone()));
        let staged = staged.expect("a staged take");
        if !kept {
            self.revert(&staged);
        }
        if ok {
            self.host.stored = self.host.practice.clone();
        }
        self.with_lane(there || kept, |c, host| c.saved(op, ok, host));
        if !ok && kept && !self.asked.iter().any(|a| matches!(a, Asked::Save(_))) {
            // Nor did the edit's save that carried it land.
            self.revert(&staged);
        }
    }

    /// One of the model's events. `clean`: what the recorder says of a take
    /// that ends now, as the read of it to come needs.
    fn event(&mut self, event: &str, clean: bool) {
        guard(&self.mic.s).clean = clean;
        let words: Vec<&str> = event.split(' ').collect();
        let effects = match words[..] {
            ["rec"] if !self.c.disposed => self.c.start_recording(&mut self.host),
            ["stop"] if !self.c.disposed => self.c.stop_recording(),
            ["back"] if !self.c.disposed => self.c.stop_before_leaving(),
            ["rec" | "stop" | "back"] => Vec::new(),
            ["lost"] => {
                // A write that failed ends a take in the same way.
                guard(&self.graph.s).pending_events |= if self.takes.len().is_multiple_of(2) {
                    GraphAudioPlaybackService::EVENT_INPUT_LOST
                } else {
                    GraphAudioPlaybackService::EVENT_RECORD_FAILED
                };
                self.c.device_watch_tick(&mut self.host)
            }
            ["gone"] => {
                self.c.dispose();
                Vec::new()
            }
            ["quit", "start"] => return self.quit(QuitKind::CancelStart),
            ["quit", "take"] => return self.quit(QuitKind::StopTake),
            ["edit", on] => {
                if sign(on) {
                    self.editing |= self.host.gate.run(|| Ok(())).is_some();
                } else if std::mem::take(&mut self.editing) {
                    let _ = self.host.gate.finish(Ok(()));
                }
                Vec::new()
            }
            ["mic", granted] => {
                if matches!(self.worker, Worker::AtThePrompt) {
                    self.step_worker(sign(granted));
                    self.listen();
                }
                Vec::new()
            }
            ["setup", lane] => match std::mem::replace(&mut self.worker, Worker::Idle) {
                Worker::Asks(request) => {
                    let lane = if lane == "-" { "acc" } else { lane };
                    self.host.selected = Some(lane.to_string());
                    let effects = self.c.take_setup(request, &mut self.host);
                    let creates = effects
                        .iter()
                        .any(|e| matches!(e, RecordingEffect::CreateEmptyTake(_)));
                    self.worker = if creates {
                        Worker::AwaitsLane
                    } else {
                        Worker::Opens
                    };
                    effects
                }
                other => {
                    // Another lane is selected, which is nothing to a take
                    // under way.
                    self.worker = other;
                    self.host.selected = Some(lane.to_string());
                    Vec::new()
                }
            },
            ["lane", made] => {
                if let Some(Asked::Lane(op)) = self.take_asked(|a| matches!(a, Asked::Lane(_))) {
                    let lane = sign(made).then(|| format!("made{}", op.0));
                    if let Some(lane) = &lane {
                        for song in [&mut self.host.practice, &mut self.host.stored] {
                            song.vocal_tracks.push(Arc::new(take(lane, "Take N")));
                        }
                        self.host.selected = Some(lane.clone());
                    }
                    let failed = lane.is_none();
                    let effects = self.c.empty_take_created(op, lane, &mut self.host);
                    if failed {
                        self.listen();
                    } else {
                        self.worker = Worker::Opens;
                    }
                    effects
                } else {
                    let lane = sign(made).then(|| "stray".to_string());
                    self.c
                        .empty_take_created(self.latest(), lane, &mut self.host)
                }
            }
            ["sound", delivers] => {
                if matches!(self.worker, Worker::Opens) {
                    self.step_worker(sign(delivers));
                    self.listen();
                }
                Vec::new()
            }
            ["started"] => match std::mem::replace(&mut self.worker, Worker::Idle) {
                Worker::Back(done) => self.c.start_done(done, &mut self.host),
                Worker::Idle => {
                    let done = StartDone {
                        op: self.latest(),
                        outcome: StartOutcome::Settled(MicRecordingStart::Invalidated),
                    };
                    self.c.start_done(done, &mut self.host)
                }
                other => {
                    self.worker = other;
                    Vec::new()
                }
            },
            ["discarded", op] => {
                let op = op.parse().unwrap();
                let asked = self.take_asked(|a| matches!(a, Asked::Discard(of, _) if of.0 == op));
                if let Some(Asked::Discard(_, lane)) = asked {
                    for song in [&mut self.host.practice, &mut self.host.stored] {
                        song.vocal_tracks
                            .retain(|t| t.id != lane || !t.clips.is_empty());
                    }
                }
                self.c.empty_take_discarded(RecordingOp(op))
            }
            ["synced", op, ok] => {
                let op = op.parse().unwrap();
                self.take_asked(|a| matches!(a, Asked::Sync(of) if of.0 == op));
                let result = if sign(ok) { Ok(()) } else { Err(sync_failed()) };
                self.c.resynced(RecordingOp(op), result, &mut self.host)
            }
            ["placed"] => {
                let done = match self.take_asked(|a| matches!(a, Asked::Place(..))) {
                    Some(Asked::Place(_, job)) => {
                        let stop = self.c.stop.as_ref().unwrap();
                        self.noted.push(stop.stopped.path.clone());
                        job.run()
                    }
                    _ => JobDone {
                        op: Some(self.latest()),
                    },
                };
                self.c.job_done(done, &mut self.host)
            }
            ["retry"] => {
                self.take_asked(|a| matches!(a, Asked::Retry(_)));
                self.c.finalize_retry_due(self.latest(), &mut self.host)
            }
            ["read", what, there] => {
                let asked = self.take_asked(|a| matches!(a, Asked::Read(..)));
                let Some(Asked::Read(op, run)) = asked else {
                    panic!("no take to read");
                };
                self.reads
                    .store(matches!(what, "clean" | "partly"), Ordering::SeqCst);
                if what == "unreadable" {
                    let stop = self.c.stop.as_ref().unwrap();
                    fs::write(&stop.stopped.path, "no recording").unwrap();
                }
                let outcome = run.run();
                self.with_lane(sign(there), |c, host| c.finalize_ran(op, outcome, host));
                return;
            }
            ["saved", signs] => {
                let [ok, kept, there] = [0, 1, 2].map(|i| sign(&signs[i..=i]));
                if let Some(Asked::Save(op)) = self.take_asked(|a| matches!(a, Asked::Save(_))) {
                    return self.saved(op, ok, kept, there);
                }
                self.c.saved(self.latest(), ok, &mut self.host)
            }
            _ => panic!("an event: {event}"),
        };
        self.run(effects);
    }

    /// Where take `op` is, in the model's words.
    fn whereabouts(&self, op: u64, path: &str) -> String {
        if guard(&self.mic.s).recording.as_deref() == Some(path) {
            return format!("{op}r");
        }
        if let Some(stop) = &self.c.stop {
            if stop.stopped.path == path && !matches!(stop.stage, StopStage::Resyncing) {
                return format!("{op}l");
            }
        }
        let holds = |t: &&Arc<AudioTrack>| t.clips.iter().any(|c| c.audio_file_path == path);
        let lanes: Vec<_> = self.host.stored.vocal_tracks.iter().filter(holds).collect();
        let deleted = guard(&self.files.s).deleted.iter().any(|d| d == path);
        match lanes[..] {
            [] if deleted => format!("{op}x"),
            [] => format!("{op}f"),
            [lane] => {
                assert!(!deleted, "a take in the song lost its file");
                format!("{op}@{}", lane_name(&lane.id))
            }
            _ => panic!("take {op} is in the song twice"),
        }
    }

    /// The controller's state, as the model writes its own
    /// (`RecordingVectors.digest`).
    fn digest(&self) -> String {
        let c = &self.c;
        let flags: String = [
            (c.is_starting_take(), 's'),
            (c.is_cancelling_start(), 'c'),
            (c.is_stopping(), 'p'),
            (c.is_leaving(), 'l'),
            (c.holds_start_position(), 'h'),
        ]
        .iter()
        .filter_map(|(on, letter)| on.then_some(*letter))
        .collect();
        let starts: Vec<String> = c
            .starts
            .iter()
            .map(|s| {
                let stage = match s.stage {
                    StartStage::Arming => "a",
                    StartStage::Resyncing => "y",
                    StartStage::Discarding => "d",
                };
                let mark = |on: bool, letter: &'static str| if on { letter } else { "" };
                [
                    &s.op.0.to_string(),
                    stage,
                    mark(s.awaiting_mic, "w"),
                    mark(s.setup.is_some(), "c"),
                    mark(s.set_up, "s"),
                    mark(s.created_empty_take.is_some(), "l"),
                ]
                .concat()
            })
            .collect();
        let stop = c.stop.as_ref().map_or(String::new(), |s| {
            let take = self.takes.iter().find(|t| t.1 == s.stopped.path);
            let stage = match s.stage {
                StopStage::Placing => "p",
                StopStage::AwaitingGate => "g",
                StopStage::Reading(_) => "r",
                StopStage::Saving(SaveAttempt::First) => "1",
                StopStage::Saving(SaveAttempt::Retry) => "2",
                StopStage::Saving(SaveAttempt::Last) => "3",
                StopStage::Resyncing => "y",
            };
            let staged = s.staged.as_ref().map_or("new", |s| lane_name(&s.lane));
            format!(
                "{}:{}{stage} {}/{}",
                s.op.0,
                take.expect("a take").0,
                s.target_id.as_deref().unwrap_or("-"),
                if staged == "new" { "-" } else { staged },
            )
        });
        let waiters: String = c
            .waiters
            .iter()
            .map(|w| match w {
                Waiter::Leave { .. } => 'b',
                Waiter::QuitCancel { .. } => 'c',
                Waiter::QuitStop { .. } => 'q',
            })
            .collect();
        let takes: Vec<String> = self
            .takes
            .iter()
            .map(|(op, path)| self.whereabouts(*op, path))
            .collect();
        [
            flags,
            format!(
                "{} {}",
                c.recording_target_id.as_deref().unwrap_or("-"),
                c.take_generation
            ),
            starts.join(" "),
            stop,
            format!("{waiters} {}", self.leaves),
            self.discarded.join(" "),
            takes.join(" "),
        ]
        .join("|")
    }

    /// What it waits for is what it asked for, once each.
    fn check_asked(&self) {
        let starts = self.c.starts.iter().filter_map(|s| match s.stage {
            StartStage::Arming if s.setup.is_some() => Some(format!("lane {}", s.op.0)),
            StartStage::Arming => None,
            StartStage::Resyncing => Some(format!("sync {}", s.op.0)),
            StartStage::Discarding => Some(format!("discard {}", s.op.0)),
        });
        let stop = self.c.stop.iter().map(|s| {
            let what = match s.stage {
                StopStage::Placing => "place",
                StopStage::AwaitingGate => "retry",
                StopStage::Reading(_) => "read",
                StopStage::Saving(_) => "save",
                StopStage::Resyncing => "sync",
            };
            format!("{what} {}", s.op.0)
        });
        let mut waits: Vec<String> = starts.chain(stop).collect();
        let mut asked: Vec<String> = self.asked.iter().map(Asked::text).collect();
        waits.sort();
        asked.sort();
        assert_eq!(asked, waits);
    }

    /// A take whose file is left has what the next start of Vocara brings it
    /// back by: its lane and start in its name and, once its stop noted it,
    /// the start that it is to have.
    fn check_left(&self) {
        for (op, path) in &self.takes {
            if self.whereabouts(*op, path) != format!("{op}f") {
                continue;
            }
            assert!(Path::new(path).exists(), "take {op}");
            let files = guard(&self.files.s);
            let named: usize = Path::new(path)
                .file_stem()
                .and_then(|n| n.to_str()?.strip_prefix("take_")?.parse().ok())
                .expect("a take's file");
            let (lane, start) = &files.placements[named];
            assert!(lane.is_some() && *start == Some(2500), "take {op}");
            if self.noted.contains(path) {
                assert_eq!(files.aligned.get(path), Some(&2500), "take {op}");
            }
        }
    }

    /// The quits that were let go went on; the others wait.
    fn check_quits(&self) {
        let waiting = self
            .c
            .waiters
            .iter()
            .filter(|w| !matches!(w, Waiter::Leave { .. }))
            .count();
        wait_for(|| self.released.load(Ordering::SeqCst) == self.quits - waiting);
    }
}

fn lane_name(id: &str) -> &str {
    if id.starts_with("rec") {
        "new"
    } else {
        id
    }
}

fn wait_for(ready: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready() {
        assert!(Instant::now() < deadline, "it never came");
        thread::sleep(Duration::from_micros(50));
    }
}

#[test]
fn the_controller_goes_the_models_way_through_every_course() {
    let path = format!(
        "{}/../../verification/vectors/recording.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let all: Value = serde_json::from_str(&text).expect("recording.json");
    let all = all.as_array().unwrap();
    assert!(all.len() > 200);
    for (n, course) in all.iter().enumerate() {
        let steps: Vec<(&str, &str)> = course
            .as_array()
            .unwrap()
            .iter()
            .map(|s| (s[0].as_str().unwrap(), s[1].as_str().unwrap()))
            .collect();
        let mut real = Course::new();
        let mut expected = real.digest();
        assert_eq!(expected, "|- 0||| 0||");
        for (i, (event, after)) in steps.iter().enumerate() {
            let read = steps[i..].iter().find_map(|s| s.0.strip_prefix("read "));
            let clean = read.is_none_or(|r| r.starts_with("clean") || r.starts_with("threw"));
            real.event(event, clean);
            if !after.is_empty() {
                expected = after.to_string();
            }
            let so_far: Vec<&str> = steps[..=i].iter().map(|s| s.0).collect();
            assert_eq!(real.digest(), expected, "course {n}: {so_far:?}");
            real.check_asked();
            real.check_left();
            real.check_quits();
        }
    }
}
