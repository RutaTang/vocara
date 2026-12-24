//! The threads the analyses may share their work out over, for the whole
//! app.
//!
//! An analysis runs on its caller's own worker thread, and the
//! [`analysis_gate`] admits two at once. The part of one that splits (a long
//! take's note-change fits, seconds of work) used to start a thread for
//! every core of the machine: two analyses ran two threads a core, at the
//! priority of the rest of the app, and left the UI and playback no core of
//! their own. The cores left over are counted here once, for every analysis
//! together, and lent out: an analysis that finds none spare does all its
//! work on its own thread, and never waits for another's.

use std::panic::resume_unwind;
use std::sync::{Mutex, MutexGuard, OnceLock};

use super::analysis_gate::analysis_gate;

/// How many threads may be started beside their callers' own, over every
/// caller at once.
pub struct SpareCores {
    limit: usize,
    lent: Mutex<usize>,
}

impl SpareCores {
    /// Lends up to `limit` cores at once; 0 leaves every caller to its own
    /// thread.
    pub const fn new(limit: usize) -> SpareCores {
        SpareCores {
            limit,
            lent: Mutex::new(0),
        }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    /// How many cores are lent now (for tests/diagnostics).
    pub fn lent(&self) -> usize {
        *self.lock()
    }

    fn lock(&self) -> MutexGuard<'_, usize> {
        self.lent.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Fills `out`, `run` items at a time: `fill` gets where a run starts in
    /// `out` and the run itself. The runs are shared out between the calling
    /// thread and up to `helpers` threads called `name`, as many as there
    /// are cores to lend: each takes the next run left until none is, so a
    /// slow or starved helper holds its caller up by one run at most. A
    /// helper runs at a lower priority than its caller
    /// ([`lower_priority`]).
    ///
    /// The runs are the same whoever fills them, so what is filled in does
    /// not hang on how many cores there were. A panic in `fill` comes back
    /// to the caller as it was raised, once every thread has stopped: left
    /// to the scope, a helper's said only that a thread panicked.
    pub fn fill_in_runs<T: Send>(
        &self,
        name: &str,
        out: &mut [T],
        run: usize,
        helpers: usize,
        fill: impl Fn(usize, &mut [T]) + Sync,
    ) {
        let run = run.max(1);
        let runs = Mutex::new(out.chunks_mut(run).enumerate());
        let next = || runs.lock().unwrap_or_else(|e| e.into_inner()).next();
        let work = || {
            while let Some((i, items)) = next() {
                fill(i * run, items);
            }
        };
        let loan = self.borrow(helpers);
        std::thread::scope(|scope| {
            let helpers: Vec<_> = (0..loan.cores)
                .filter_map(|_| {
                    // A helper that cannot start leaves its runs to the
                    // others.
                    std::thread::Builder::new()
                        .name(name.to_string())
                        .spawn_scoped(scope, || {
                            lower_priority();
                            work();
                        })
                        .ok()
                })
                .collect();
            work();
            for helper in helpers {
                if let Err(panic) = helper.join() {
                    resume_unwind(panic);
                }
            }
        });
    }

    /// As many of the `wanted` cores as are not lent already, at once: a
    /// caller that waited for more while holding its own could be waited
    /// for in turn.
    fn borrow(&self, wanted: usize) -> Loan<'_> {
        let mut lent = self.lock();
        let cores = wanted.min(self.limit.saturating_sub(*lent));
        *lent += cores;
        Loan { from: self, cores }
    }
}

/// Cores borrowed, given back on drop: a job that panics does not keep them.
struct Loan<'a> {
    from: &'a SpareCores,
    cores: usize,
}

impl Drop for Loan<'_> {
    fn drop(&mut self) {
        *self.from.lock() -= self.cores;
    }
}

/// The cores of this machine every analysis borrows from.
pub fn spare_cores() -> &'static SpareCores {
    static CORES: OnceLock<SpareCores> = OnceLock::new();
    CORES.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        SpareCores::new(spare_of(cores, analysis_gate().limit()))
    })
}

/// How many of `cores` are spare: one is left to the UI and playback, and
/// one to each of the `analyses` that may run at once, whose own threads
/// need it.
fn spare_of(cores: usize, analyses: usize) -> usize {
    cores.saturating_sub(1 + analyses)
}

/// Puts the calling thread in macOS's utility class, the one for work a
/// person waits on without watching: the UI, the analyses' own threads and
/// the rest of the app (the default class or above) get the cores first. The
/// audio callback runs in real time, above every class. Other systems leave
/// a new thread's priority alone.
#[cfg(target_os = "macos")]
fn lower_priority() {
    // SAFETY: the call reads its two plain values and changes the calling
    // thread's own class, nothing else. It fails only for a thread whose
    // scheduling was set by hand, which then keeps its priority.
    let _ = unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0) };
}

#[cfg(not(target_os = "macos"))]
fn lower_priority() {}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::{mpsc, Arc, Condvar};
    use std::thread::{self, ThreadId};
    use std::time::Duration;

    use super::*;

    /// Where the threads of one call meet: each comes in once, and waits
    /// for the rest. Bounded: too few of them fail the test instead of
    /// hanging it.
    #[derive(Default)]
    struct Meeting {
        here: Mutex<HashSet<ThreadId>>,
        came: Condvar,
    }

    impl Meeting {
        fn wait_for(&self, threads: usize) {
            let mut here = self.here.lock().unwrap_or_else(|e| e.into_inner());
            here.insert(thread::current().id());
            self.came.notify_all();
            let (_here, waited) = self
                .came
                .wait_timeout_while(here, Duration::from_secs(20), |here| here.len() < threads)
                .unwrap_or_else(|e| e.into_inner());
            assert!(!waited.timed_out(), "{threads} threads never met");
        }

        fn threads(&self) -> usize {
            self.here.lock().unwrap_or_else(|e| e.into_inner()).len()
        }
    }

    // On however many cores the machine has, one included: each thread
    // lent takes a run while all the others are in theirs.
    #[test]
    fn the_runs_are_shared_out_over_every_core_lent() {
        for (limit, helpers, threads) in [(0, 3, 1), (3, 0, 1), (3, 2, 3), (3, 3, 4), (3, 9, 4)] {
            let cores = SpareCores::new(limit);
            let met = Meeting::default();
            let mut out = vec![0; 47];
            cores.fill_in_runs("test-fill", &mut out, 5, helpers, |from, run| {
                met.wait_for(threads);
                for (i, item) in run.iter_mut().enumerate() {
                    *item = from + i + 1;
                }
            });
            assert_eq!(met.threads(), threads, "{helpers} asked of {limit}");
            assert_eq!(out, (1..=47).collect::<Vec<_>>());
            assert_eq!(cores.lent(), 0, "all given back");
        }
    }

    // Two analyses at once started a thread a core each. The second finds
    // the cores lent: it does its work on its own thread, while the first
    // is still at its own.
    #[test]
    fn a_second_caller_neither_waits_nor_starts_more_threads_than_are_spare() {
        let cores = Arc::new(SpareCores::new(3));
        let (all_in, first_is_in) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let first = {
            let cores = cores.clone();
            thread::spawn(move || {
                let (met, released) = (Meeting::default(), Mutex::new(released));
                cores.fill_in_runs("test-first", &mut [0; 8], 1, 9, |_, _| {
                    met.wait_for(4);
                    let _ = all_in.send(());
                    // Held until the sender goes.
                    let _ = released.lock().unwrap().recv();
                });
                met.threads()
            })
        };
        first_is_in.recv().unwrap();
        assert_eq!(cores.lent(), 3);
        let met = Meeting::default();
        let mut out = [0; 8];
        cores.fill_in_runs("test-second", &mut out, 1, 9, |from, run| {
            met.wait_for(1);
            // Counted while its own cores, had it any, are lent.
            assert_eq!(cores.lent(), 3, "the second starts none");
            run[0] = from;
        });
        assert_eq!(out, [0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(met.threads(), 1, "the second on its own thread alone");
        assert_eq!(cores.lent(), 3, "the first is still at it");
        drop(release);
        assert_eq!(first.join().unwrap(), 4);
        assert_eq!(cores.lent(), 0);
    }

    #[test]
    fn a_helpers_panic_reaches_the_caller_as_raised_and_gives_the_cores_back() {
        let cores = SpareCores::new(2);
        let met = Meeting::default();
        let caller = thread::current().id();
        let filled = catch_unwind(AssertUnwindSafe(|| {
            cores.fill_in_runs("test-panic", &mut [0; 6], 1, 2, |_, _| {
                met.wait_for(3);
                assert!(thread::current().id() == caller, "a helper's panic");
            });
        }));
        let panic = filled.unwrap_err();
        assert_eq!(panic.downcast_ref(), Some(&"a helper's panic"));
        assert_eq!(cores.lent(), 0);
    }

    // The analyses the gate admits, their helpers and a core to spare fit
    // the machine, wherever the analyses themselves do.
    #[test]
    fn every_analysis_together_leaves_a_core_free() {
        let analyses = analysis_gate().limit();
        for cores in 1..=64 {
            let helpers = spare_of(cores, analyses);
            assert!(
                analyses + helpers < cores.max(analyses + 1),
                "{cores} cores"
            );
        }
        assert_eq!(spare_of(8, 2), 5);
        let here = thread::available_parallelism().map_or(1, |n| n.get());
        assert_eq!(spare_cores().limit(), spare_of(here, analyses));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_helper_runs_in_the_utility_class_and_its_caller_does_not() {
        fn class() -> u32 {
            let (mut class, mut priority) = (libc::qos_class_t::QOS_CLASS_UNSPECIFIED, 0);
            // SAFETY: the thread is the calling one, and both pointers are
            // to live locals.
            let read = unsafe {
                libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut priority)
            };
            assert_eq!(read, 0);
            class as u32
        }
        let utility = libc::qos_class_t::QOS_CLASS_UTILITY as u32;
        let (met, mine) = (Meeting::default(), class());
        let caller = thread::current().id();
        SpareCores::new(2).fill_in_runs("test-class", &mut [0; 6], 1, 2, |_, _| {
            met.wait_for(3);
            let helper = thread::current().id() != caller;
            assert_eq!(class(), if helper { utility } else { mine });
        });
        assert_ne!(mine, utility);
        assert_eq!(class(), mine, "the caller's class is its own");
    }
}
