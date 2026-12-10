//! Await blocking work done on its own thread.
//!
//! wgpu's native `request_adapter` / `request_device` futures do all
//! their work inside the first poll: awaited on the main thread they
//! block it, freezing the embedding app's message pump for the whole of
//! the driver's device discovery. `mount` runs the request through
//! [`off_thread`], so the UI thread keeps pumping until the device is
//! ready. The same helper as `host-macos-desktop`'s.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

struct Slot<T> {
    value: Option<T>,
    waker: Option<Waker>,
}

/// A future resolving to `work()`'s result, which runs on a new thread
/// named `name`. The task awaiting it is woken from that thread, so the
/// executor's waker must be thread-safe (the Win32 host's is: it posts
/// the scheduler's wake message and re-polls on the UI thread).
pub(crate) fn off_thread<T: Send + 'static>(
    name: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> impl Future<Output = T> {
    let slot = Arc::new(Mutex::new(Slot { value: None, waker: None }));
    let worker = slot.clone();
    std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let value = work();
            let waker = {
                let mut s = worker.lock().unwrap_or_else(|e| e.into_inner());
                s.value = Some(value);
                s.waker.take()
            };
            if let Some(w) = waker {
                w.wake();
            }
        })
        .expect("spawn an off-thread worker");
    OffThread { slot }
}

struct OffThread<T> {
    slot: Arc<Mutex<Slot<T>>>,
}

impl<T> Future for OffThread<T> {
    type Output = T;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<T> {
        let mut s = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        match s.value.take() {
            Some(v) => Poll::Ready(v),
            None => {
                s.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The work runs on another thread, and the awaiting task is woken
    /// when it finishes (a lost wake would hang `block_on`).
    #[test]
    fn work_runs_off_the_awaiting_thread_and_wakes_it() {
        let here = std::thread::current().id();
        let there = pollster::block_on(off_thread("test-worker", || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            std::thread::current().id()
        }));
        assert_ne!(here, there);
    }
}
