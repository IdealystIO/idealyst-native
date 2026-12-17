//! A cancel signal for in-flight work: a request, a fetch, a run.
//!
//! [`cancel_token`] returns a paired `(CancelHandle, CancelToken)`:
//!
//! - The **handle** is held by whoever decides to cancel. Cheap to clone,
//!   `Send + Sync`, so it can be stored on a component, shipped to another
//!   thread, or called from another cancel system's callback.
//! - The **token** is handed to the work that should stop. `net`'s
//!   `RequestBuilder::cancel_on(token)` aborts the exchange with
//!   `Error::Cancelled`; [`CancelToken::cancelled`] is a future that
//!   resolves once the handle fires, for racing any other future against
//!   it.
//!
//! [`CancelHandle::cancel`] is idempotent and fires every token that shares
//! its `Arc`.
//!
//! # Who uses it
//!
//! This crate is the leaf both sides reach: the `net` SDK (which must stay
//! free of the framework, because servers use it) and the runtime (which
//! must not depend on `net`). `net` re-exports everything here, so
//! `net::cancel_token()` and `net::CancelToken` are these types. The
//! runtime's `ResourceCancel` holds a pair and converts into a
//! [`CancelToken`], so a `resource` fetcher passes its cancel to a request
//! as one argument: `client.get(url).cancel_on(&cancel)`.
//!
//! Dropping a `net` request future also aborts the exchange, on every
//! target. A token is for the work a future does not own: a task it
//! spawned, a request started elsewhere, a callback-based platform API.


use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

/// Internal state shared by a `CancelHandle` and every `CancelToken`
/// it was paired with. `Arc`-shared so cloning either side just bumps
/// a refcount.
struct Inner {
    cancelled: AtomicBool,
    /// Wakers registered by polling `CancelToken::cancelled()` futures
    /// that haven't yet seen the cancel flag flip. Drained + woken on
    /// the first `cancel()` call.
    wakers: Mutex<Vec<Waker>>,
}

impl Inner {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            cancelled: AtomicBool::new(false),
            wakers: Mutex::new(Vec::new()),
        })
    }
}

/// Construct a paired `(handle, token)`.
///
/// The handle is the cancel button; the token is what an in-flight
/// request listens on. Tokens can be cloned and attached to multiple
/// requests so a single handle aborts a whole fan-out.
pub fn cancel_token() -> (CancelHandle, CancelToken) {
    let inner = Inner::new();
    (
        CancelHandle {
            inner: inner.clone(),
        },
        CancelToken { inner },
    )
}

/// Sender side of a cancel signal. Calling [`Self::cancel`] fires
/// every paired token's listeners. Cheap to clone; can be stored
/// anywhere the cancel decision lives (a parent component, an
/// `on_cancel` callback on some other cancellation system, a button's
/// press handler).
#[derive(Clone)]
pub struct CancelHandle {
    inner: Arc<Inner>,
}

/// Pointer identity — a `CancelHandle` is the sender end of ONE cancel
/// signal, so clones of it are equal and handles from two separate
/// [`cancel_token`] calls never are.
///
/// Identity is the question a guarded `set` asks ("is this the same
/// instance?"), and it is the only one with an answer here: the payload is
/// an `AtomicBool` plus a waker list, and comparing those would make two
/// unrelated not-yet-fired handles look interchangeable — so replacing the
/// handle for request A with the one for request B would silently fail to
/// notify. `Signal<T>` is bounded on `T: PartialEq` at creation and `get`,
/// and an app parking the in-flight request's cancel button in state is the
/// motivating case; the orphan rule means only this crate can supply the
/// impl. Mirrors `MediaStream`.
impl PartialEq for CancelHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for CancelHandle {}

impl CancelHandle {
    /// Mark the paired tokens as cancelled and wake any task waiting
    /// on a `token.cancelled()` future. Idempotent — subsequent calls
    /// are no-ops.
    pub fn cancel(&self) {
        // `swap` returns the previous value; if it was already true
        // we've already done the wake pass.
        if self.inner.cancelled.swap(true, Ordering::AcqRel) {
            return;
        }
        let wakers = std::mem::take(&mut *self.inner.wakers.lock().unwrap());
        for w in wakers {
            w.wake();
        }
    }

    /// True if [`Self::cancel`] has been called (on this handle or
    /// any clone).
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// A token paired with this handle: it fires when this handle (or any
    /// clone) does. One `Arc` clone, no allocation, so a holder of the
    /// handle can mint tokens on demand instead of storing one.
    pub fn token(&self) -> CancelToken {
        CancelToken { inner: self.inner.clone() }
    }
}

/// Receiver side of a cancel signal. Attach via `net`'s
/// `RequestBuilder::cancel_on`, or poll directly via [`Self::cancelled`].
#[derive(Clone)]
pub struct CancelToken {
    inner: Arc<Inner>,
}

/// Pointer identity, for the same reason as [`CancelHandle`] — the token
/// is the receiver end of the same shared `Inner`, is equally cloneable,
/// and is equally likely to be parked in app state next to the request it
/// guards. Note this compares the SIGNAL, so a token equals another token
/// paired with the same handle (they cancel together) — which is exactly
/// the grouping a subscriber cares about.
impl PartialEq for CancelToken {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }
}

impl Eq for CancelToken {}

impl CancelToken {
    /// Snapshot — true once any paired handle has fired.
    pub fn is_cancelled(&self) -> bool {
        self.inner.cancelled.load(Ordering::Acquire)
    }

    /// Future that resolves once cancellation fires. Resolving with
    /// `()` rather than an error keeps it composable in `select`
    /// patterns where the caller decides what an early resolution
    /// means.
    pub fn cancelled(&self) -> Cancelled {
        Cancelled {
            inner: self.inner.clone(),
            registered: false,
        }
    }

    /// Run `work` until it finishes or this token fires, whichever is
    /// first. `Some(output)` when the work finished; `None` when the token
    /// fired, and then `work` has been **dropped**, so whatever it owned
    /// stops with it (a `net` request future aborts its exchange on drop).
    ///
    /// The token is checked before `work` on every poll, so once it has
    /// fired `work` is never polled again, even when both are ready at
    /// once. That is the property callers lean on: the runtime's
    /// `resource` and `spawn_scoped` use it so a fetch or loop whose
    /// screen is gone can never resume and touch that screen's state.
    ///
    /// The drop happens on the next poll after the token fires (the
    /// cancel wakes the task), and `work` is dropped before this future
    /// returns `None`.
    pub async fn run_until_cancelled<F: Future>(self, work: F) -> Option<F::Output> {
        let mut work = std::pin::pin!(work);
        let mut cancelled = std::pin::pin!(self.cancelled());
        std::future::poll_fn(move |cx| {
            if cancelled.as_mut().poll(cx).is_ready() {
                return Poll::Ready(None);
            }
            work.as_mut().poll(cx).map(Some)
        })
        .await
    }
}

/// The future returned by [`CancelToken::cancelled`].
pub struct Cancelled {
    inner: Arc<Inner>,
    /// `false` until the future has pushed its waker into the shared
    /// list. Tracked to avoid pushing duplicate wakers on every poll.
    registered: bool,
}

impl Future for Cancelled {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        // Fast path: already cancelled.
        if self.inner.cancelled.load(Ordering::Acquire) {
            return Poll::Ready(());
        }
        if !self.registered {
            self.inner
                .wakers
                .lock()
                .unwrap()
                .push(cx.waker().clone());
            self.registered = true;
            // Race-close: cancel() could have fired between the first
            // load and pushing the waker. Re-check; if it did fire,
            // resolve immediately (and our pushed waker is a no-op).
            if self.inner.cancelled.load(Ordering::Acquire) {
                return Poll::Ready(());
            }
        }
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::task::{RawWaker, RawWakerVTable, Waker};

    /// Minimal noop waker for sync poll tests.
    fn noop_waker() -> Waker {
        fn vtable() -> &'static RawWakerVTable {
            &RawWakerVTable::new(
                |_| RawWaker::new(std::ptr::null(), vtable()),
                |_| {},
                |_| {},
                |_| {},
            )
        }
        unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), vtable())) }
    }

    #[test]
    fn cancel_handle_flips_token_is_cancelled() {
        let (h, t) = cancel_token();
        assert!(!h.is_cancelled());
        assert!(!t.is_cancelled());
        h.cancel();
        assert!(h.is_cancelled());
        assert!(t.is_cancelled());
    }

    #[test]
    fn cancel_is_idempotent_across_multiple_calls() {
        let (h, t) = cancel_token();
        h.cancel();
        h.cancel(); // must not panic, must not double-wake
        assert!(t.is_cancelled());
    }

    #[test]
    fn cancelled_future_resolves_immediately_when_already_cancelled() {
        let (h, t) = cancel_token();
        h.cancel();
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(t.cancelled());
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(()) => {}
            Poll::Pending => panic!("must resolve immediately when token already cancelled"),
        }
    }

    #[test]
    fn cancelled_future_pending_until_handle_fires() {
        let (h, t) = cancel_token();
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(t.cancelled());
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Pending));
        h.cancel();
        // Next poll observes the flip and resolves.
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Ready(())));
    }

    #[test]
    fn a_token_minted_from_the_handle_fires_with_it() {
        let (h, original) = cancel_token();
        let minted = h.token();
        assert!(minted == original, "same signal as the paired token");
        h.cancel();
        assert!(minted.is_cancelled());
    }

    #[test]
    fn token_clones_share_cancel_state() {
        let (h, t) = cancel_token();
        let t2 = t.clone();
        h.cancel();
        assert!(t.is_cancelled());
        assert!(t2.is_cancelled());
    }

    // -- run_until_cancelled -------------------------------------------------

    /// A future that is never ready and records when it is dropped.
    struct Sentinel(Arc<AtomicBool>);
    impl Future for Sentinel {
        type Output = u8;
        fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<u8> {
            Poll::Pending
        }
    }
    impl Drop for Sentinel {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[test]
    fn run_until_cancelled_returns_the_output_when_work_finishes() {
        let (_h, t) = cancel_token();
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(t.run_until_cancelled(std::future::ready(7)));
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Ready(Some(7))));
    }

    #[test]
    fn regression_run_until_cancelled_drops_the_work_when_the_token_fires() {
        let dropped = Arc::new(AtomicBool::new(false));
        let (h, t) = cancel_token();
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(t.run_until_cancelled(Sentinel(dropped.clone())));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        assert!(!dropped.load(Ordering::SeqCst));
        h.cancel();
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Ready(None)));
        assert!(
            dropped.load(Ordering::SeqCst),
            "the work is dropped before the guard resolves, not when the guard is"
        );
    }

    #[test]
    fn run_until_cancelled_never_polls_work_after_the_token_fired() {
        // Both ready at once: the token wins, so work that would touch
        // state after its owner died never runs.
        let (h, t) = cancel_token();
        h.cancel();
        let polled = Arc::new(AtomicBool::new(false));
        let p = polled.clone();
        let work = std::future::poll_fn(move |_| {
            p.store(true, Ordering::SeqCst);
            Poll::Ready(1)
        });
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);
        let mut fut = Box::pin(t.run_until_cancelled(work));
        assert!(matches!(fut.as_mut().poll(&mut cx), Poll::Ready(None)));
        assert!(!polled.load(Ordering::SeqCst));
    }

    #[test]
    fn firing_the_handle_wakes_the_waiting_task() {
        // A cancel must wake the task, or the work would only be dropped
        // whenever something else happened to poll it.
        struct Flag(AtomicBool);
        impl std::task::Wake for Flag {
            fn wake(self: Arc<Self>) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let flag = Arc::new(Flag(AtomicBool::new(false)));
        let waker = Waker::from(flag.clone());
        let mut cx = Context::from_waker(&waker);
        let (h, t) = cancel_token();
        let mut fut = Box::pin(t.run_until_cancelled(std::future::pending::<()>()));
        assert!(fut.as_mut().poll(&mut cx).is_pending());
        h.cancel();
        assert!(flag.0.load(Ordering::SeqCst));
    }

    // -- PartialEq: identity, so the handle can live in a `Signal` -----------
    //
    // `Signal<T>` is bounded on `T: PartialEq`, and only THIS crate can
    // supply the impl (the orphan rule blocks an app crate). These pin the
    // semantics, not merely the existence.

    #[test]
    fn cancel_handle_clones_compare_equal() {
        let (h, _t) = cancel_token();
        assert!(h == h.clone(), "clones address the same cancel signal");
    }

    #[test]
    fn independently_created_cancel_handles_compare_unequal() {
        let (a, _) = cancel_token();
        let (b, _) = cancel_token();
        assert!(a != b, "two separate cancel signals are never the same handle");
        // …and stay unequal once both have fired, i.e. the compare is not
        // secretly reading the cancelled flag.
        a.cancel();
        b.cancel();
        assert!(a != b, "identity does not collapse once state matches");
    }

    #[test]
    fn cancel_token_clones_compare_equal_and_pairs_are_distinct() {
        let (_ha, ta) = cancel_token();
        let (_hb, tb) = cancel_token();
        assert!(ta == ta.clone());
        assert!(ta != tb);
    }
}
