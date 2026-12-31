//! One queued poll per async task, however many times it is woken.
//!
//! A task's waker may fire many times before the main looper gets to poll
//! it: a stream callback per chunk, several image fetches finishing at
//! once. Each wake used to post its own `RustAsyncPoll` runnable, and every
//! one after the first polled a task that had nothing new. A wake claims
//! the task's slot here and posts only when the slot was free. The poll
//! releases it before it runs, so a wake that lands during the poll posts
//! the next one and none is lost.
//!
//! Un-gated so its tests run on the host; `imp/async_executor.rs` holds the
//! process-wide queue.

use std::collections::BTreeSet;
use std::sync::Mutex;

/// The tasks with a poll posted and not yet started.
pub(crate) struct WakeQueue(Mutex<BTreeSet<u64>>);

impl WakeQueue {
    pub(crate) const fn new() -> Self {
        WakeQueue(Mutex::new(BTreeSet::new()))
    }

    /// Whether this wake of task `id` should post a poll: `true` for the
    /// first wake since the task's last poll started.
    pub(crate) fn claim(&self, id: u64) -> bool {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).insert(id)
    }

    /// The poll for task `id` is starting (or was never posted): the next
    /// wake posts again.
    pub(crate) fn release(&self, id: u64) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
    }
}

#[cfg(test)]
mod tests {
    use super::WakeQueue;

    /// Every wake posted its own poll: a task woken per stream chunk queued
    /// a runnable per chunk on the main looper, each one a JNI object and a
    /// poll with nothing to do.
    #[test]
    fn regression_repeated_wakes_post_one_poll_per_task() {
        let q = WakeQueue::new();
        assert!(q.claim(7), "the first wake posts");
        assert!(!q.claim(7), "a second wake before the poll does not");
        assert!(!q.claim(7));
        assert!(q.claim(8), "another task posts its own");
    }

    /// The poll releases its task before it runs, so a wake during or after
    /// it posts the next poll.
    #[test]
    fn a_wake_after_the_poll_starts_posts_again() {
        let q = WakeQueue::new();
        assert!(q.claim(3));
        q.release(3);
        assert!(q.claim(3), "woken again during the poll: one more poll");
        q.release(3);
        q.release(3);
        assert!(q.claim(3), "releasing twice is harmless");
    }
}
