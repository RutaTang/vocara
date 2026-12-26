//! The engines being torn down, each on a thread of its own ([`Teardowns`]):
//! what a quit waits for.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// How many engines are being torn down.
pub(super) struct Teardowns {
    under_way: Mutex<usize>,
    ended: Condvar,
}

/// The teardowns of the process's engines.
static OF_THE_PROCESS: Teardowns = Teardowns::new();

/// One teardown, under way until the last copy of this is dropped.
#[derive(Clone)]
#[cfg_attr(not(feature = "device"), allow(dead_code))]
pub(super) struct UnderWay {
    _one: Arc<One>,
}

struct One(&'static Teardowns);

impl Drop for One {
    fn drop(&mut self) {
        *self.0.count() -= 1;
        self.0.ended.notify_all();
    }
}

/// A teardown begins.
#[cfg_attr(not(feature = "device"), allow(dead_code))]
pub(super) fn begin() -> UnderWay {
    OF_THE_PROCESS.begin()
}

/// Waits until every engine being torn down is, `at_most` that long, and says
/// whether they all are. A process that ends while macOS stops its audio units
/// ends them under the thread that stops them.
pub fn wait_for_teardowns(at_most: Duration) -> bool {
    OF_THE_PROCESS.wait(at_most)
}

impl Teardowns {
    const fn new() -> Self {
        Self {
            under_way: Mutex::new(0),
            ended: Condvar::new(),
        }
    }

    fn count(&self) -> MutexGuard<'_, usize> {
        self.under_way
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(&'static self) -> UnderWay {
        *self.count() += 1;
        UnderWay {
            _one: Arc::new(One(self)),
        }
    }

    fn wait(&self, at_most: Duration) -> bool {
        let (count, _) = self
            .ended
            .wait_timeout_while(self.count(), at_most, |under_way| *under_way > 0)
            .unwrap_or_else(PoisonError::into_inner);
        *count == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_quit_waits_for_the_teardowns_under_way_and_no_longer_than_it_may() {
        static TEARDOWNS: Teardowns = Teardowns::new();
        let long = Duration::from_secs(60);
        assert!(TEARDOWNS.wait(long), "with none under way there is no wait");

        let one = TEARDOWNS.begin();
        let of_its_thread = one.clone();
        assert!(!TEARDOWNS.wait(Duration::from_millis(20)));
        drop(one);
        assert!(!TEARDOWNS.wait(Duration::ZERO), "its thread is at it still");

        let another = TEARDOWNS.begin();
        let began = Instant::now();
        let threads = [of_its_thread, another].map(|teardown| {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(50));
                drop(teardown);
            })
        });
        assert!(TEARDOWNS.wait(long), "both ended");
        assert!(began.elapsed() < long);
        for thread in threads {
            thread.join().expect("a teardown");
        }
    }

    #[test]
    fn a_teardown_that_panics_has_ended() {
        static TEARDOWNS: Teardowns = Teardowns::new();
        let teardown = TEARDOWNS.begin();
        let thread = std::thread::spawn(move || {
            let _teardown = teardown;
            panic!("in the teardown");
        });
        assert!(thread.join().is_err());
        assert!(TEARDOWNS.wait(Duration::ZERO));
    }
}
