//! Delivering a platform's change reports on the UI thread.
//!
//! Apple's `NWPathMonitor` and Windows' `NetworkStatusChanged` report on a
//! thread of their own (a dispatch queue, the WinRT thread pool). The
//! [`crate::watch`] callback's documented use writes a signal, and signals
//! belong to the UI thread's world: read from the platform's thread they
//! panic (`dead-world-read`). So the platform handler only sends the
//! snapshot over a channel, and a task on the host's async executor (polled
//! on the UI thread, with a flush after every poll) runs the callback.

use crate::{Connectivity, WatchCallback};

/// A sender usable from any thread whose snapshots reach `callback` on the
/// executor's thread (the UI thread), changes only. `last` is the state the
/// caller already knows; `None` takes the first snapshot sent as that state
/// without delivering it (a platform that reports the current state once
/// when it starts, as `NWPathMonitor` does: [`crate::watch`] does not call
/// back with the current state). The task ends when every sender is dropped.
pub(crate) fn ui_thread_sink(
    callback: WatchCallback,
    mut last: Option<Connectivity>,
) -> async_channel::Sender<Connectivity> {
    let (tx, rx) = async_channel::unbounded::<Connectivity>();
    runtime_core::driver::spawn_detached(async move {
        while let Ok(net) = rx.recv().await {
            if last.replace(net).is_some_and(|prev| prev != net) {
                callback(net);
            }
        }
    });
    tx
}

#[cfg(test)]
pub(crate) mod test_executor {
    //! A hand-polled executor standing in for the host's: tasks wait on the
    //! spawning thread until [`poll_all`] runs them there.

    use std::cell::RefCell;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::task::{Context, Wake, Waker};

    type Task = Pin<Box<dyn Future<Output = ()>>>;

    runtime_tls::thread_local! {
        static TASKS: RefCell<Vec<Task>> = RefCell::new(Vec::new());
    }

    struct TestExecutor;
    impl runtime_core::driver::AsyncExecutor for TestExecutor {
        fn spawn(&self, future: Task) {
            TASKS.with(|t| t.borrow_mut().push(future));
            poll_all();
        }
    }

    struct Noop;
    impl Wake for Noop {
        fn wake(self: Arc<Self>) {}
    }

    /// Install the test executor (first install wins, process-wide).
    pub(crate) fn install() {
        runtime_core::driver::install_async_executor(Box::new(TestExecutor));
    }

    /// Poll every task spawned on this thread once.
    pub(crate) fn poll_all() {
        let waker = Waker::from(Arc::new(Noop));
        let mut tasks = TASKS.with(|t| std::mem::take(&mut *t.borrow_mut()));
        tasks.retain_mut(|t| t.as_mut().poll(&mut Context::from_waker(&waker)).is_pending());
        TASKS.with(|t| t.borrow_mut().extend(tasks));
    }

    /// Tasks spawned on this thread that have not finished.
    pub(crate) fn pending() -> usize {
        TASKS.with(|t| t.borrow().len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    type Seen = Rc<RefCell<Vec<(Connectivity, std::thread::ThreadId)>>>;

    fn recorder() -> (Seen, WatchCallback) {
        let seen: Seen = Rc::default();
        let s = seen.clone();
        (seen, Box::new(move |net| s.borrow_mut().push((net, std::thread::current().id()))))
    }

    /// The platform handlers ran the callback on their own thread (a
    /// dispatch queue on Apple, the thread pool on Windows), where a signal
    /// write panics. A snapshot sent from another thread reaches the
    /// callback on the executor's (UI) thread, and only when it changed.
    #[test]
    fn regression_watch_delivers_on_the_executor_thread() {
        test_executor::install();
        let (seen, cb) = recorder();
        let tx = ui_thread_sink(cb, Some(Connectivity::ASSUME_ONLINE));
        let pool = std::thread::spawn(move || {
            tx.try_send(Connectivity::ASSUME_ONLINE).unwrap(); // unchanged: not delivered
            tx.try_send(Connectivity::OFFLINE).unwrap();
        });
        pool.join().unwrap();
        assert!(seen.borrow().is_empty(), "nothing runs off the executor's thread");
        test_executor::poll_all();
        assert_eq!(*seen.borrow(), [(Connectivity::OFFLINE, std::thread::current().id())]);
        assert_eq!(test_executor::pending(), 0, "the task ends once the sender is gone");
    }

    /// With no known state, the first snapshot (a monitor's report of the
    /// current state on start) seeds it and is not delivered.
    #[test]
    fn first_snapshot_seeds_without_delivering() {
        test_executor::install();
        let (seen, cb) = recorder();
        let tx = ui_thread_sink(cb, None);
        tx.try_send(Connectivity::ASSUME_ONLINE).unwrap();
        tx.try_send(Connectivity::ASSUME_ONLINE).unwrap();
        tx.try_send(Connectivity::OFFLINE).unwrap();
        drop(tx);
        test_executor::poll_all();
        assert_eq!(*seen.borrow(), [(Connectivity::OFFLINE, std::thread::current().id())]);
    }
}
