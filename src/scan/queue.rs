use std::ops::Deref;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

/// Work queue that ends by itself: once it is empty and no worker holds a job,
/// nothing can add more work. Last in, first out, which keeps it short.
pub struct Queue<T> {
    state: Mutex<State<T>>,
    changed: Condvar,
}

struct State<T> {
    jobs: Vec<T>,
    active: usize,
    waiting: usize,
    closed: bool,
}

/// A job in progress. Dropping it, even during a panic, marks the job as done.
pub struct Active<'a, T> {
    queue: &'a Queue<T>,
    job: T,
}

impl<T> Queue<T> {
    pub fn new(first: T) -> Self {
        Queue {
            state: Mutex::new(State {
                jobs: vec![first],
                active: 0,
                waiting: 0,
                closed: false,
            }),
            changed: Condvar::new(),
        }
    }

    /// Waits for a job. Returns `None` when all work is done or the queue is closed.
    pub fn next(&self) -> Option<Active<'_, T>> {
        let mut state = self.lock();
        loop {
            if state.closed {
                return None;
            }
            if let Some(job) = state.jobs.pop() {
                state.active += 1;
                return Some(Active { queue: self, job });
            }
            if state.active == 0 {
                return None;
            }
            state.waiting += 1;
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            state.waiting -= 1;
        }
    }

    /// Moves all of `jobs` into the queue.
    pub fn extend(&self, jobs: &mut Vec<T>) {
        if jobs.is_empty() {
            return;
        }
        let mut state = self.lock();
        // Wake only as many workers as there is work for. Waking all of them for
        // every directory costs more than reading a small directory.
        let wake = state.waiting.min(jobs.len());
        state.jobs.append(jobs);
        drop(state);
        for _ in 0..wake {
            self.changed.notify_one();
        }
    }

    pub fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<T> Deref for Active<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.job
    }
}

impl<T> Drop for Active<'_, T> {
    fn drop(&mut self) {
        let mut state = self.queue.lock();
        state.active -= 1;
        if state.active == 0 && state.jobs.is_empty() {
            self.queue.changed.notify_all();
        }
    }
}
