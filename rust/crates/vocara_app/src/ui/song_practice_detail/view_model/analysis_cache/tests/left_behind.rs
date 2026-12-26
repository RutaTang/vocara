//! The analyses that run on when their song is left ([`left_behind`]): on
//! threads, and on a service that reads a piece of a file each time the test
//! has it do so.
//!
//! [`left_behind`]: super::super::left_behind

use super::super::left_behind::Running;
use super::*;

/// Reads a take in pieces, in a slot of its gate as the real service does,
/// and asks before each whether to go on.
struct Reader {
    gate: &'static AnalysisGate,
    s: Mutex<ReaderState>,
}

#[derive(Default)]
struct ReaderState {
    /// The files read from their beginning, in order.
    begun: Vec<String>,
    /// How many pieces were read of each, and after how many it is held: the
    /// first, unless told otherwise.
    read: HashMap<String, usize>,
    held_after: HashMap<String, usize>,
}

const PIECES: usize = 3;

impl Reader {
    fn s(&self) -> MutexGuard<'_, ReaderState> {
        self.s.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read_of(&self, path: &str) -> usize {
        self.s().read.get(path).copied().unwrap_or(0)
    }

    /// Whether the read of `path` is held after its first `pieces`.
    fn is_held(&self, path: &str, pieces: usize) -> bool {
        self.s().held_after.get(path).copied().unwrap_or(1) == pieces
    }

    fn hold_after(&self, path: &str, pieces: usize) {
        self.s().held_after.insert(path.to_string(), pieces);
    }

    /// Lets `path` be read to its end.
    fn allow(&self, path: &str) {
        self.hold_after(path, PIECES + 1);
    }
}

impl SpectrogramAnalyses for Reader {
    fn compute_from_file(
        &self,
        _path: &str,
        _params: AnalysisParams,
        _wanted: Option<&dyn Fn() -> bool>,
    ) -> io::Result<Option<Arc<Spectrogram>>> {
        unreachable!("the pairs alone are asked for")
    }

    fn compute_metrics_from_file(
        &self,
        _path: &str,
        _params: AnalysisParams,
        _wanted: Option<&dyn Fn() -> bool>,
    ) -> io::Result<Option<Arc<VoiceMetrics>>> {
        unreachable!("the pairs alone are asked for")
    }

    fn compute_both_from_file(
        &self,
        path: &str,
        _params: AnalysisParams,
        wanted: Option<&dyn Fn() -> bool>,
    ) -> io::Result<Option<TakeAnalysisBundle>> {
        self.gate.run(|| {
            self.s().begun.push(path.to_string());
            for piece in 1..=PIECES {
                if !wanted.expect("asked")() {
                    return Ok(None);
                }
                self.s().read.insert(path.to_string(), piece);
                until("the read goes on", || !self.is_held(path, piece));
            }
            Ok(Some(TakeAnalysisBundle {
                spectrogram: Some(spec(10, 2)),
                metrics: Some(metrics(10)),
                ..TakeAnalysisBundle::default()
            }))
        })
    }

    fn why_none(&self, _path: &str) -> NoAnalysis {
        NoAnalysis::Unsupported
    }
}

fn until(what: &str, done: impl Fn() -> bool) {
    wait_for(&done);
    assert!(done(), "never: {what}");
}

/// What `job` returns. One that waits for good fails its test, and does not
/// hang it.
fn ended<T>(job: thread::JoinHandle<T>) -> T {
    until("the job ends", || job.is_finished());
    job.join().expect("no panic")
}

/// The app's analyses, a gate of their own, and three takes on the disk.
struct World {
    gate: &'static AnalysisGate,
    reader: Arc<Reader>,
    store: Arc<FinishedAnalyses>,
    takes: [String; 3],
    dir: tempfile::TempDir,
}

/// A page with its take's analysis running.
struct Visit {
    cache: AnalysisCache,
    host: Host,
    job: thread::JoinHandle<JobDone>,
}

impl World {
    fn new() -> World {
        World::with_budget(1 << 30)
    }

    fn with_budget(bytes: usize) -> World {
        let gate: &'static AnalysisGate = Box::leak(Box::new(AnalysisGate::new(2)));
        let mut store = FinishedAnalyses::new(&LruBytesBudget::new(bytes));
        store.running = Running::through(gate);
        let dir = tempfile::tempdir().expect("a folder");
        let takes = ["a", "b", "c"].map(|name| {
            let path = dir.path().join(name);
            std::fs::write(&path, name).expect("written");
            path.to_string_lossy().into_owned()
        });
        let s = Mutex::default();
        World {
            gate,
            reader: Arc::new(Reader { gate, s }),
            store: Arc::new(store),
            takes,
            dir,
        }
    }

    fn page(&self, practice: &str) -> AnalysisCache {
        AnalysisCache::with_options(
            Arc::clone(&self.reader) as Arc<dyn SpectrogramAnalyses>,
            Arc::new(MonitorService::default()),
            None,
            AnalysisCacheOptions {
                finished: Some(Arc::clone(&self.store)),
                practice_id: practice.to_string(),
                ..AnalysisCacheOptions::default()
            },
        )
    }

    fn host(&self, take: &str) -> Host {
        Host::selecting(&lane(vec![AudioClip::new("c", take, 1000)]))
    }

    /// Opens `practice` on `take`, whose analysis starts.
    fn visit(&self, practice: &str, take: &str) -> Visit {
        let (mut cache, host) = (self.page(practice), self.host(take));
        let mut effects = cache.ensure_selected_spectrogram(&host);
        let Some(AnalysisEffect::Run(job)) = effects.pop() else {
            panic!("an analysis was to start");
        };
        assert!(effects.is_empty());
        let job = thread::spawn(move || job.run());
        Visit { cache, host, job }
    }

    /// [`World::visit`], left with a piece of the take read. The read is held
    /// after the next.
    fn leave(&self, practice: &str, take: &str) -> thread::JoinHandle<JobDone> {
        let mut visit = self.visit(practice, take);
        until("a piece is read", || self.reader.read_of(take) == 1);
        visit.cache.dispose();
        self.reader.hold_after(take, 2);
        visit.job
    }

    /// Whether the next page of `take` has its analysis.
    fn has(&self, take: &str) -> bool {
        let (cache, host) = (self.page("song"), self.host(take));
        let has = cache.selected_metrics(&host).is_some();
        assert_eq!(cache.selected_spectrogram(&host).is_some(), has);
        has
    }

    fn begun(&self) -> usize {
        self.reader.s().begun.len()
    }

    /// Waits until `n` analyses left behind wait outside the gate.
    fn aside(&self, n: usize) {
        until("they wait outside the gate", || {
            self.store.left_behind() == n && self.gate.running() == 0
        });
    }
}

impl Visit {
    /// The analysis ends, and lands on its page.
    fn land(mut self) -> (AnalysisCache, Host) {
        let done = ended(self.job);
        let effects = self.cache.job_done(done, &self.host);
        assert!(effects.is_empty());
        (self.cache, self.host)
    }
}

// It was stopped, and the next visit began it again: an hour's, left after
// half a minute, from its first second.
#[test]
fn an_analysis_running_as_its_song_is_left_is_there_at_the_next_visit() {
    let w = World::new();
    let [a, ..] = &w.takes;
    let job = w.leave("song", a);
    w.reader.allow(a);
    ended(job);
    assert!(w.has(a));
    assert_eq!(w.begun(), 1);
    assert_eq!(w.store.left_behind(), 0);
}

#[test]
fn a_page_takes_up_the_analysis_that_still_runs() {
    let w = World::new();
    let [a, b, _] = &w.takes;
    // Where it had come to, though the first page's worker reads it on.
    let first = w.leave("song", a);
    let again = w.visit("song", a);
    w.reader.allow(a);
    let (cache, host) = again.land();
    assert!(cache.selected_metrics(&host).is_some());
    assert_eq!(w.begun(), 1);
    ended(first);

    // It is the page's own then: another take selected, it ends; and the
    // page left in its turn, it goes on.
    let first = w.leave("song", b);
    until("it goes on behind", || w.store.left_behind() == 1);
    let mut again = w.visit("song", b);
    until("it is taken up", || w.store.left_behind() == 0);
    again.host.select(&lane(vec![AudioClip::new("c", a, 1000)]));
    again.cache.follow(&again.host);
    w.reader.allow(b);
    let (cache, _) = again.land();
    ended(first);
    assert!(cache.selected_metrics(&w.host(b)).is_none());
}

#[test]
fn a_page_that_took_an_analysis_up_leaves_it_behind_too() {
    let w = World::new();
    let [a, ..] = &w.takes;
    w.store.set_sounding(true);
    let first = w.leave("song", a);
    w.reader.allow(a);
    w.aside(1);
    // It takes it up, and is left before it reads on.
    let slots = hold_slots(w.gate, 2);
    let mut again = w.visit("song", a);
    until("it is taken up", || w.gate.queued() == 1);
    again.cache.dispose();
    for (free, slot) in slots {
        free.send(()).expect("held");
        ended(slot);
    }
    w.aside(1);
    w.store.set_sounding(false);
    ended(first);
    ended(again.job);
    assert!(w.has(a));
    assert_eq!(w.begun(), 1);
}

#[test]
fn what_is_left_behind_waits_while_anything_sounds_or_is_analyzed() {
    let w = World::new();
    let [a, b, c] = &w.takes;
    w.store.set_sounding(true);
    let (first, second) = (w.leave("song", a), w.leave("song", b));
    for take in [a, b, c] {
        w.reader.allow(take);
    }
    w.aside(2);
    // The open page's own runs, in a slot they gave back.
    let (cache, host) = w.visit("another", c).land();
    assert!(cache.selected_metrics(&host).is_some());
    assert_eq!((w.reader.read_of(a), w.reader.read_of(b)), (1, 1));

    let slots = hold_slots(w.gate, 1);
    w.store.set_sounding(false);
    thread::sleep(Duration::from_millis(20));
    assert_eq!((w.reader.read_of(a), w.reader.read_of(b)), (1, 1));
    for (free, slot) in slots {
        free.send(()).expect("held");
        ended(slot);
    }
    ended(first);
    ended(second);
    assert!(w.has(a) && w.has(b));
    assert_eq!(w.begun(), 3);
}

#[test]
fn one_goes_on_at_a_time_and_two_at_most_wait() {
    let w = World::new();
    let [a, b, c] = &w.takes;
    w.store.set_sounding(true);
    let first = w.leave("song", a);
    w.aside(1);
    let second = w.leave("song", b);
    w.aside(2);
    let third = w.leave("song", c);
    w.reader.allow(c);
    assert!(ended(third).stopped);
    assert!(!w.has(c));

    // The second may read on, but the first is not done.
    w.reader.allow(b);
    w.store.set_sounding(false);
    until("the first goes on", || w.reader.read_of(a) == 2);
    assert_eq!(w.reader.read_of(b), 1);
    w.reader.allow(a);
    ended(first);
    ended(second);
    assert!(w.has(a) && w.has(b));
}

#[test]
fn what_is_left_behind_ends_with_its_song_its_take_and_the_app() {
    let ends: [fn(&World, &str); 3] = [
        |w, _| w.store.forget_practice("song"),
        // Deleted, or analyzed anew, on a page that shows no analysis.
        |w, take| w.page("song").evict_analysis(take, false),
        |w, _| w.store.quit(),
    ];
    for (i, end) in ends.into_iter().enumerate() {
        let w = World::new();
        let [a, b, _] = &w.takes;
        w.store.set_sounding(true);
        let job = w.leave("song", a);
        let other = w.leave("another", b);
        for take in [a, b] {
            w.reader.allow(take);
        }
        w.aside(2);
        end(&w, a);
        assert!(ended(job).stopped, "{i}");
        w.store.set_sounding(false);
        let stopped = ended(other).stopped;
        assert_eq!(stopped, i == 2, "{i}: another song's goes on");
        assert!(!w.has(a), "{i}");
    }
}

#[test]
fn a_file_changed_since_or_one_too_large_to_keep_leaves_things_as_they_are() {
    let w = World::new();
    let [a, ..] = &w.takes;
    let job = w.leave("song", a);
    std::fs::write(w.dir.path().join("a"), "another voice").expect("written");
    w.reader.allow(a);
    ended(job);
    assert_eq!(w.store.bytes(), 0);

    // There is room for one take's: that of the page that is open.
    let one = metrics_bytes(&metrics(10)) + spec_bytes(&spec(10, 2));
    let w = World::with_budget(one * 3 / 2);
    let [a, b, _] = &w.takes;
    w.reader.allow(b);
    w.store.set_sounding(true);
    let job = w.leave("song", a);
    w.aside(1);
    let (cache, host) = w.visit("another", b).land();
    w.reader.allow(a);
    w.store.set_sounding(false);
    ended(job);
    assert!(cache.selected_metrics(&host).is_some());
    assert!(cache.selected_spectrogram(&host).is_some());
    assert!(!w.has(a));
}
