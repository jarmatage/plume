//! Work spread over threads, each item's result kept in the item's place.

use std::num::NonZeroUsize;
use std::panic::resume_unwind;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;

/// The stack of a worker: the main thread's usual one, so that nesting which
/// analyzes there analyzes on a worker too.
const WORKER_STACK: usize = 8 << 20;

/// How much source text is worked on at once, since analysis takes about a
/// hundred times a file's size in memory.
const AT_ONCE: usize = 16 << 20;

/// The threads a run may use: `jobs`, else one for each core.
pub fn threads(jobs: Option<NonZeroUsize>) -> usize {
    jobs.or_else(|| thread::available_parallelism().ok())
        .map_or(1, NonZeroUsize::get)
}

/// `f` of each item, `0..weights.len()`, in item order, computed on at most
/// [`threads`]`(jobs)` threads. Items are started in order, and `weights`
/// (bytes of text) of those under way never add up to more than
/// [`AT_ONCE`]; an item heavier than that runs on its own. With one thread
/// or one item, `f` runs on the calling thread.
///
/// # Panics
///
/// With the panic of an `f` that panicked.
pub fn run<T: Send>(
    jobs: Option<NonZeroUsize>,
    weights: &[usize],
    f: impl Fn(usize) -> T + Sync,
) -> Vec<T> {
    let count = weights.len();
    let workers = threads(jobs).min(count);
    if workers <= 1 {
        return (0..count).map(f).collect();
    }
    let queue = Queue {
        state: Mutex::new(State::default()),
        room: Condvar::new(),
    };
    let mut done: Vec<(usize, T)> = thread::scope(|scope| {
        let handles: Vec<_> = (0..workers)
            .filter_map(|_| {
                thread::Builder::new()
                    .stack_size(WORKER_STACK)
                    .spawn_scoped(scope, || queue.work(weights, &f))
                    .ok()
            })
            .collect();
        // No thread could be started: this one does the work.
        if handles.is_empty() {
            return queue.work(weights, &f);
        }
        let mut done = Vec::with_capacity(count);
        for handle in handles {
            match handle.join() {
                Ok(part) => done.extend(part),
                Err(panic) => resume_unwind(panic),
            }
        }
        done
    });
    done.sort_unstable_by_key(|&(at, _)| at);
    done.into_iter().map(|(_, result)| result).collect()
}

struct Queue {
    state: Mutex<State>,
    /// Signalled when an item ends.
    room: Condvar,
}

#[derive(Default)]
struct State {
    /// The first item no thread has taken.
    next: usize,
    /// The weight of the items under way.
    held: usize,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Runs items until none is left; returns each with its place.
    fn work<T>(&self, weights: &[usize], f: &impl Fn(usize) -> T) -> Vec<(usize, T)> {
        let mut done = Vec::new();
        loop {
            let mut state = self.lock();
            let taken = loop {
                let Some(&weight) = weights.get(state.next) else {
                    return done;
                };
                if state.held == 0 || state.held.saturating_add(weight) <= AT_ONCE {
                    let at = state.next;
                    state.next += 1;
                    state.held = state.held.saturating_add(weight);
                    break Taken {
                        queue: self,
                        at,
                        weight,
                    };
                }
                state = self
                    .room
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            };
            drop(state);
            done.push((taken.at, f(taken.at)));
        }
    }
}

/// An item under way: its weight is given back when it ends, also by a
/// panic, so that no thread waits for room that never comes.
struct Taken<'a> {
    queue: &'a Queue,
    at: usize,
    weight: usize,
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        let mut state = self.queue.lock();
        state.held = state.held.saturating_sub(self.weight);
        drop(state);
        self.queue.room.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use super::*;

    fn four() -> Option<NonZeroUsize> {
        NonZeroUsize::new(4)
    }

    /// Four items that wait for each other only end when they run at once.
    #[test]
    fn items_run_at_the_same_time() {
        let meet = Barrier::new(4);
        let results = run(four(), &[1; 4], |at| {
            meet.wait();
            at
        });
        assert_eq!(results, [0, 1, 2, 3]);
    }

    #[test]
    fn results_are_in_item_order() {
        // Weights over the bound, alone and together, among light ones.
        let weights = [1, AT_ONCE + 1, 1, AT_ONCE, AT_ONCE, 1, 0, 1];
        let results = run(four(), &weights, |at| at * 10);
        assert_eq!(results, [0, 10, 20, 30, 40, 50, 60, 70]);
        assert_eq!(run(four(), &[], |at| at), [] as [usize; 0]);
    }

    #[test]
    fn one_job_runs_on_the_calling_thread() {
        let caller = thread::current().id();
        let ids = run(NonZeroUsize::new(1), &[1; 3], |_| thread::current().id());
        assert_eq!(ids, [caller; 3]);
    }

    #[test]
    #[should_panic(expected = "item 1 broke")]
    fn a_panic_reaches_the_caller() {
        // The other items are heavy, so they wait for the one that panics.
        run(four(), &[AT_ONCE; 4], |at| {
            assert!(at != 1, "item {at} broke");
        });
    }
}
