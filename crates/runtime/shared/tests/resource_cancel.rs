//! The legacy-arena `resource` drops a cancelled fetch instead of letting
//! it run to completion (the world-kernel mirror's twin:
//! `runtime-vocabulary/tests/async_reactive.rs`).
//!
//! Own test binary because it installs a buffering executor through the
//! process-wide, first-install-wins `install_async_executor` slot; the
//! other resource tests rely on the no-executor `block_on` fallback.
//! Run with `--features async-driver`.
#![cfg(all(feature = "async-driver", not(target_arch = "wasm32")))]

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use runtime_shared::driver::{install_async_executor, AsyncExecutor};
use runtime_shared::{resource, signal, Resource, ResourceCancel, Signal};

thread_local! {
    static TASKS: RefCell<Vec<Pin<Box<dyn Future<Output = ()> + 'static>>>> =
        const { RefCell::new(Vec::new()) };
}

struct Buffering;

// SAFETY: zero-sized; the queue is thread-local and each test thread pumps
// only its own.
unsafe impl Send for Buffering {}
unsafe impl Sync for Buffering {}

impl AsyncExecutor for Buffering {
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + 'static>>) {
        TASKS.with(|t| t.borrow_mut().push(future));
    }
}

/// Poll every queued task once; completed ones are dropped.
fn pump() {
    let mut tasks = TASKS.with(|t| std::mem::take(&mut *t.borrow_mut()));
    let mut cx = Context::from_waker(std::task::Waker::noop());
    tasks.retain_mut(|f| f.as_mut().poll(&mut cx).is_pending());
    TASKS.with(|t| {
        let mut q = t.borrow_mut();
        tasks.append(&mut q);
        *q = tasks;
    });
}

/// Never ready; records its drop (the stand-in for a `net` request,
/// whose drop aborts the exchange).
struct Pending(Rc<Cell<bool>>);

impl Future for Pending {
    type Output = Result<i32, &'static str>;
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        Poll::Pending
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

/// Before: a dep change fired the token but the superseded fetch ran on
/// until its IO answered. Now the task drops it at its next poll.
#[test]
fn regression_cancelled_fetch_future_is_dropped_legacy_kernel() {
    install_async_executor(Box::new(Buffering));
    let key: Signal<i32> = signal(0);
    let drops: Rc<RefCell<Vec<Rc<Cell<bool>>>>> = Rc::new(RefCell::new(Vec::new()));
    let tokens: Rc<RefCell<Vec<ResourceCancel>>> = Rc::new(RefCell::new(Vec::new()));
    let (d, t) = (drops.clone(), tokens.clone());
    let r: Resource<i32, &'static str> = resource(key, move |_k, cancel| {
        let flag = Rc::new(Cell::new(false));
        d.borrow_mut().push(flag.clone());
        t.borrow_mut().push(cancel);
        Pending(flag)
    });
    pump();
    assert!(!drops.borrow()[0].get());

    key.set(1);
    let shared: cancel::CancelToken = (&tokens.borrow()[0]).into();
    assert!(shared.is_cancelled(), "the shared token fired with the resource");
    pump();
    assert!(drops.borrow()[0].get(), "the superseded fetch was dropped");
    assert!(!drops.borrow()[1].get(), "the current fetch keeps running");
    assert!(r.loading());
}
