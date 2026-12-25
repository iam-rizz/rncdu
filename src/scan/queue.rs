use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// Work that is up for grabs. Workers keep most of their work to themselves and only put
/// some of it here when others have nothing to do.
///
/// The queue ends by itself: once it is empty and no worker is busy, nothing can add more
/// work.
pub struct Queue<T> {
    state: Mutex<State<T>>,
    /// There is a job, or the end.
    changed: Condvar,
    ended: Condvar,
    /// How many workers wait for a job that is not there yet.
    wanted: AtomicUsize,
}

struct State<T> {
    jobs: Vec<T>,
    busy: usize,
    waiting: usize,
    ended: bool,
}

/// A worker that takes part. It counts as busy until it waits or is dropped, even during
/// a panic.
pub struct Member<'a, T> {
    queue: &'a Queue<T>,
    busy: bool,
}

impl<T> Queue<T> {
    pub fn new(first: T) -> Self {
        Queue {
            state: Mutex::new(State {
                jobs: vec![first],
                busy: 0,
                waiting: 0,
                ended: false,
            }),
            changed: Condvar::new(),
            ended: Condvar::new(),
            wanted: AtomicUsize::new(0),
        }
    }

    pub fn join(&self) -> Member<'_, T> {
        self.lock().busy += 1;
        Member {
            queue: self,
            busy: true,
        }
    }

    /// Whether `share` would help another worker. Cheap enough to ask all the time.
    pub fn is_wanted(&self) -> bool {
        self.wanted.load(Ordering::Relaxed) > 0
    }

    /// Gives jobs to other workers.
    pub fn share(&self, jobs: impl Iterator<Item = T>) {
        let mut state = self.lock();
        let before = state.jobs.len();
        state.jobs.extend(jobs);
        // Wake only as many workers as there is work for.
        let wake = state.waiting.min(state.jobs.len() - before);
        self.update(&state);
        drop(state);
        for _ in 0..wake {
            self.changed.notify_one();
        }
    }

    /// Ends all work, finished or not.
    pub fn close(&self) {
        self.end(self.lock());
    }

    /// Waits for the end, but not longer than `time`. Returns whether it is reached.
    pub fn wait_for_end(&self, time: Duration) -> bool {
        let state = self.lock();
        let wait = self.ended.wait_timeout_while(state, time, |s| !s.ended);
        wait.unwrap_or_else(PoisonError::into_inner).0.ended
    }

    fn end(&self, mut state: MutexGuard<'_, State<T>>) {
        state.ended = true;
        drop(state);
        self.changed.notify_all();
        self.ended.notify_all();
    }

    fn update(&self, state: &State<T>) {
        let wanted = state.waiting.saturating_sub(state.jobs.len());
        self.wanted.store(wanted, Ordering::Relaxed);
    }

    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T> Member<'_, T> {
    /// Takes a job if there is one right now.
    pub fn take(&mut self) -> Option<T> {
        let mut state = self.queue.lock();
        if state.ended {
            return None;
        }
        let job = state.jobs.pop();
        self.queue.update(&state);
        job
    }

    /// Waits for a job. Everything this worker has found must be shared or delivered
    /// before. Returns `None` at the end.
    pub fn wait(&mut self) -> Option<T> {
        self.busy = false;
        let mut state = self.queue.lock();
        state.busy -= 1;
        if state.busy == 0 && state.jobs.is_empty() {
            self.queue.end(state);
            return None;
        }
        state.waiting += 1;
        self.queue.update(&state);
        loop {
            if state.ended {
                return None;
            }
            if let Some(job) = state.jobs.pop() {
                state.waiting -= 1;
                state.busy += 1;
                self.busy = true;
                self.queue.update(&state);
                return Some(job);
            }
            state = self
                .queue
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl<T> Drop for Member<'_, T> {
    fn drop(&mut self) {
        if !self.busy {
            return;
        }
        let mut state = self.queue.lock();
        state.busy -= 1;
        if state.busy == 0 && state.jobs.is_empty() {
            self.queue.end(state);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;
    use std::thread;

    /// Every job below `n` makes two smaller ones.
    #[test]
    fn everything_is_done_exactly_once() {
        for workers in [1, 2, 8, 32] {
            let queue = Queue::new(12_u32);
            let done = AtomicU64::new(0);
            thread::scope(|scope| {
                for _ in 0..workers {
                    scope.spawn(|| {
                        let mut member = queue.join();
                        let mut own = Vec::new();
                        while let Some(job) = member.take().or_else(|| member.wait()) {
                            own.push(job);
                            while let Some(job) = own.pop() {
                                done.fetch_add(1, Ordering::Relaxed);
                                if job > 0 {
                                    own.extend([job - 1, job - 1]);
                                }
                                if queue.is_wanted() {
                                    let half = own.len() / 2;
                                    queue.share(own.drain(..half));
                                }
                            }
                        }
                    });
                }
            });
            assert_eq!(done.into_inner(), (1 << 13) - 1, "{workers} workers");
            assert!(queue.wait_for_end(Duration::ZERO));
        }
    }

    #[test]
    fn a_worker_that_panics_does_not_block_the_end() {
        let queue = Queue::new(());
        thread::scope(|scope| {
            let panics = scope.spawn(|| {
                let mut member = queue.join();
                member.take().unwrap();
                panic!("on purpose");
            });
            assert!(panics.join().is_err());
            assert!(queue.join().wait().is_none());
        });
    }

    #[test]
    fn closing_wakes_everybody() {
        let queue = Queue::new(());
        let mut busy = queue.join();
        assert!(busy.take().is_some());
        thread::scope(|scope| {
            let waiting = scope.spawn(|| queue.join().wait());
            while !queue.is_wanted() {
                thread::yield_now();
            }
            assert!(!queue.wait_for_end(Duration::from_millis(1)));
            queue.close();
            assert_eq!(waiting.join().unwrap(), None);
        });
        assert_eq!(busy.take(), None);
    }
}
