/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2026 51 Degrees Mobile Experts Limited, Davidson House,
 * Forbury Square, Reading, Berkshire, United Kingdom RG1 3EU.
 *
 * This Original Work is licensed under the European Union Public Licence
 * (EUPL) v.1.2 and is subject to its terms as set out below.
 *
 * If a copy of the EUPL was not distributed with this file, You can obtain
 * one at https://opensource.org/licenses/EUPL-1.2.
 *
 * The 'Compatible Licences' set out in the Appendix to the EUPL (as may be
 * amended by the European Commission) shall be deemed incompatible for
 * the purposes of the Work and the provisions of the compatibility
 * clause in Article 5 of the EUPL shall not apply.
 *
 * If using the Work as, or as part of, a network application, by
 * including the attribution notice(s) required under Article 5 of the EUPL
 * in the end user terms of the application under an appropriate heading,
 * such notice(s) shall fulfill the requirements of that article.
 * ********************************************************************* */

//! A result worked out on a thread of its own, which any number of requests
//! can wait on for a limited time, the count that bounds such threads, and what
//! ends such work early.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// A result that is being worked out, or has been.
pub(crate) struct Pending<T: Clone> {
    result: Mutex<Option<T>>,
    finished: Condvar,
}

impl<T: Clone> Default for Pending<T> {
    fn default() -> Self {
        Pending {
            result: Mutex::new(None),
            finished: Condvar::new(),
        }
    }
}

impl<T: Clone> Pending<T> {
    /// Record the result and wake every waiter. Only the first result is
    /// kept, and this says whether it was this one.
    pub(crate) fn complete(&self, value: T) -> bool {
        let mut result = lock(&self.result);
        let first = result.is_none();
        if first {
            *result = Some(value);
        }
        drop(result);
        self.finished.notify_all();
        first
    }

    /// The result, where it has been worked out.
    pub(crate) fn get(&self) -> Option<T> {
        lock(&self.result).clone()
    }

    /// Wait for the result for at most `budget`, and return `None` where it
    /// is still being worked out after that. The work carries on either way.
    pub(crate) fn wait(&self, budget: Duration) -> Option<T> {
        let deadline = Instant::now().checked_add(budget);
        let mut result = lock(&self.result);
        loop {
            if let Some(value) = result.as_ref() {
                return Some(value.clone());
            }
            let remaining = match deadline {
                Some(deadline) => deadline.saturating_duration_since(Instant::now()),
                None => budget,
            };
            if remaining.is_zero() {
                return None;
            }
            result = match self.finished.wait_timeout(result, remaining) {
                Ok((guard, _)) => guard,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
    }
}

/// One of the places among the threads of one kind allowed to run at once,
/// given back when it is dropped, which is when the thread ends or could not
/// be started.
pub(crate) struct Place(Arc<AtomicUsize>);

impl Place {
    /// Take a place, or `None` where `limit` places are taken.
    pub(crate) fn claim(running: &Arc<AtomicUsize>, limit: usize) -> Option<Self> {
        let mut count = running.load(Ordering::SeqCst);
        loop {
            if count >= limit {
                return None;
            }
            match running.compare_exchange_weak(
                count,
                count + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(Place(Arc::clone(running))),
                Err(actual) => count = actual,
            }
        }
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Tells a fetch that is running to end early.
pub struct Ended(Mutex<EndedState>);

#[derive(Default)]
struct EndedState {
    ended: bool,
    /// Stops what the fetch is waiting on now.
    stop: Option<Box<dyn FnOnce() + Send>>,
}

impl Ended {
    pub(crate) fn new() -> Self {
        Ended(Mutex::default())
    }

    /// End the fetch.
    pub(crate) fn end(&self) {
        let stop = {
            let mut state = lock(&self.0);
            state.ended = true;
            state.stop.take()
        };
        if let Some(stop) = stop {
            stop();
        }
    }

    pub(crate) fn is_ended(&self) -> bool {
        lock(&self.0).ended
    }

    /// Call `stop` when the fetch is ended, or now where it has been, in place
    /// of what was given before.
    #[cfg_attr(not(feature = "reqwest-client"), allow(dead_code))]
    pub(crate) fn when_ended(&self, stop: impl FnOnce() + Send + 'static) {
        let mut state = lock(&self.0);
        if state.ended {
            drop(state);
            stop();
        } else {
            state.stop = Some(Box::new(stop));
        }
    }
}

/// Lock a mutex, carrying on with what it holds where a holder panicked,
/// because everything this crate keeps behind a lock is a complete value at
/// every point it can be seen.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    #[test]
    fn a_waiter_gives_up_at_the_budget_and_the_result_arrives_later() {
        let pending = Arc::new(Pending::<u32>::default());
        let started = Instant::now();
        assert_eq!(pending.wait(Duration::from_millis(50)), None);
        assert!(started.elapsed() >= Duration::from_millis(50));
        let worker = Arc::clone(&pending);
        thread::spawn(move || worker.complete(7)).join().unwrap();
        assert_eq!(pending.get(), Some(7));
        assert_eq!(pending.wait(Duration::ZERO), Some(7));
    }

    #[test]
    fn a_waiter_is_woken_by_the_result() {
        let pending = Arc::new(Pending::<u32>::default());
        let worker = Arc::clone(&pending);
        let handle = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            worker.complete(3);
        });
        assert_eq!(pending.wait(Duration::from_secs(30)), Some(3));
        handle.join().unwrap();
    }
}
