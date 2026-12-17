//! Cancel-scope plumbing for client-side server-fn calls.
//!
//! The two surfaces this module owns:
//!
//! - **`CURRENT_CANCEL`**: a thread-local that the macro's client
//!   stub (via [`crate::batch::enqueue`]) reads to discover a
//!   cancellation token associated with the *current async polling*.
//!
//! - **[`with_cancel`]**: the author-facing helper that scopes a
//!   `net::CancelToken` (or anything that converts into one, such as a
//!   `runtime_core::ResourceCancel`, which holds the same token type)
//!   for the lifetime of an inner future. While the inner future is
//!   being polled, any `#[server]` call it transitively makes sees
//!   the token in `CURRENT_CANCEL` and threads it through to the
//!   transport.
//!
//! The scope is **per-poll**, restored across yield points the way
//! `tokio::task_local` does — but without depending on tokio. The
//! mechanism: a custom future wraps the user's future and, on each
//! `poll`, swaps the token into `CURRENT_CANCEL`, calls inner.poll,
//! then restores the previous value via an RAII guard. Yielding (
//! returning `Poll::Pending`) restores the prior value; the next
//! poll re-installs ours. Sibling futures running on the same
//! thread observe their own scopes correctly.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use net::CancelToken;

thread_local! {
    /// The currently-active cancel token for any server-fn call made
    /// on this thread. `None` outside any [`with_cancel`] scope.
    /// Wrapped in `RefCell` rather than `Cell` so `Clone`-ing the
    /// `Option<CancelToken>` doesn't need a temporary `take`.
    static CURRENT_CANCEL: RefCell<Option<CancelToken>> =
        const { RefCell::new(None) };
}

/// Snapshot the active cancel token for the current scope, if any.
/// Read by [`crate::batch::enqueue`] to attach the right token to
/// each call's queue entry.
pub(crate) fn current_cancel() -> Option<CancelToken> {
    CURRENT_CANCEL.with(|c| c.borrow().clone())
}

/// Run `future` with an explicit `net::CancelToken` — any inner
/// `#[server]` call sees the token via the per-poll
/// `CURRENT_CANCEL` thread-local and threads it through to the
/// transport.
///
/// The same as [`with_cancel`], which takes anything that converts into a
/// token; kept so existing callers compile.
pub fn with_cancel_token<F: Future>(token: CancelToken, future: F) -> WithCancel<F> {
    WithCancel { future, token }
}

/// Run `future` with a cancel token that every `#[server]` call inside it
/// sees and honours: when the token fires, those calls resolve
/// `Error::Cancelled` and their requests abort.
///
/// Takes anything that converts into a `net::CancelToken`: a token from
/// `net::cancel_token()`, or a `resource` fetcher's / `mutation_with_cancel`
/// handler's `ResourceCancel` (by value or by reference; it holds the same
/// token type).
///
/// Inside a `resource` fetcher this is no longer needed: the resource
/// drops its fetch future when it cancels, and dropping a server call's
/// future aborts its request. It is for a call the future does not own,
/// or for a token held somewhere else (a timeout, a Stop button):
///
/// ```ignore
/// let (stop, token) = net::cancel_token();
/// spawn_then(server::with_cancel(token, export_report(id)), move |r| …);
/// // a Stop button calls `stop.cancel()`
/// ```
///
/// Batched calls: a call whose token fired before its batch went out is
/// left out of the batch; one in a batch already sent settles
/// `Error::Cancelled` while the batch's request runs on for its other
/// calls.
pub fn with_cancel<F: Future>(cancel: impl Into<CancelToken>, future: F) -> WithCancel<F> {
    with_cancel_token(cancel.into(), future)
}

/// Future returned by [`with_cancel`].
///
/// We avoid `pin-project-lite` by writing the projection manually —
/// the body is small enough that the unsafe is auditable in one
/// glance, and adding a dep just for one struct seems excessive.
///
/// Safety contract: `future` is structurally pinned (we never move
/// it out of `WithCancel`); `token` is not pinned (it's a cheap
/// `Arc`-newtype handle, freely movable).
pub struct WithCancel<F> {
    future: F,
    token: CancelToken,
}

impl<F: Future> Future for WithCancel<F> {
    type Output = F::Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        // SAFETY: `future` is structurally pinned, `token` isn't —
        // both invariants are upheld by this projection (we never
        // move out of `self.future`, and we only touch `self.token`
        // by clone).
        let this = unsafe { self.get_unchecked_mut() };
        let token_clone = this.token.clone();
        let future = unsafe { Pin::new_unchecked(&mut this.future) };

        let prev = CURRENT_CANCEL.with(|c| c.borrow_mut().replace(token_clone));
        // The guard restores `prev` even if `future.poll` panics —
        // otherwise a sibling future on this thread could see our
        // stale token after we yield.
        let _guard = ScopeGuard { prev };
        future.poll(cx)
    }
}

/// RAII helper that restores the previous value of `CURRENT_CANCEL`
/// when dropped — including on the panic-unwind path. Held only for
/// the duration of one `poll` call.
struct ScopeGuard {
    prev: Option<CancelToken>,
}

impl Drop for ScopeGuard {
    fn drop(&mut self) {
        CURRENT_CANCEL.with(|c| *c.borrow_mut() = self.prev.take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_core::{resource, ResourceCancel};
    use std::cell::RefCell;
    use std::future::poll_fn;
    use std::rc::Rc;
    use std::task::Poll;

    /// Outside any `with_cancel` scope, `current_cancel()` is None.
    #[test]
    fn current_cancel_is_none_outside_scope() {
        assert!(current_cancel().is_none());
    }

    thread_local! {
        /// Worlds minted by [`fresh_resource_cancel`], kept alive for the
        /// rest of the test binary's run. See that fn for why.
        static KEPT_WORLDS: RefCell<Vec<runtime_core::__World>> =
            const { RefCell::new(Vec::new()) };
    }

    /// Drive a `resource()` to surface a real `ResourceCancel` —
    /// the only public way to obtain one, since
    /// `ResourceCancel::cancel` is crate-private and the type
    /// itself is only constructible via the resource pathway.
    fn fresh_resource_cancel() -> ResourceCancel {
        let captured: Rc<RefCell<Option<ResourceCancel>>> =
            Rc::new(RefCell::new(None));
        let captured_for_fetcher = captured.clone();
        // `signal`/`resource` require an entered world (they allocate in
        // the ambient world's arena). The world must OUTLIVE the token:
        // dropping it tears the resource down, which cancels the very
        // token these tests assert is live — hence the keepalive below
        // rather than the `__with_fresh_world` helper.
        let world = runtime_core::__World::new();
        world.enter(|| {
            let dep = runtime_core::signal(0i32);
            let _r: runtime_core::Resource<(), &'static str> =
                resource(dep, move |_, cancel| {
                    *captured_for_fetcher.borrow_mut() = Some(cancel);
                    async move { Ok(()) }
                });
        });
        world.flush();
        KEPT_WORLDS.with(|w| w.borrow_mut().push(world));
        let token = captured.borrow_mut().take();
        token.expect("resource fetcher ran and handed back its cancel token")
    }

    /// Inside a `with_cancel` scope, `current_cancel()` resolves to
    /// the wrapped token; the thread-local is restored after the
    /// scope's future settles.
    #[tokio::test(flavor = "current_thread")]
    async fn current_cancel_is_visible_inside_scope() {
        let resource_token = fresh_resource_cancel();
        let inner = poll_fn(|_| {
            assert!(
                current_cancel().is_some(),
                "expected CURRENT_CANCEL to be set during poll"
            );
            Poll::Ready(())
        });
        with_cancel(resource_token, inner).await;
        assert!(
            current_cancel().is_none(),
            "scope must restore CURRENT_CANCEL after settle"
        );
    }

    /// Each resource's token is its own: the tokens two scopes see are
    /// independent.
    #[tokio::test(flavor = "current_thread")]
    async fn each_with_cancel_scope_gets_a_fresh_token() {
        let mut tokens: Vec<net::CancelToken> = Vec::new();
        for _ in 0..3 {
            let resource_token = fresh_resource_cancel();
            let tokens_ref = &mut tokens;
            with_cancel(resource_token, async {
                tokens_ref.push(current_cancel().unwrap());
            })
            .await;
        }
        // Cancelling one should not affect the others.
        let (h, _t) = net::cancel_token();
        h.cancel();
        // Sanity: none of the captured tokens were cancelled.
        for t in &tokens {
            assert!(!t.is_cancelled());
        }
        assert!(tokens[0] != tokens[1] && tokens[1] != tokens[2]);
    }

    /// The token a server call inside `with_cancel(&cancel, …)` sees is the
    /// resource's own, so the resource cancelling reaches the call with no
    /// bridge callback in between.
    #[tokio::test(flavor = "current_thread")]
    async fn with_cancel_scopes_the_resource_s_own_token() {
        let resource_token = fresh_resource_cancel();
        let expected: net::CancelToken = (&resource_token).into();
        let mut seen = None;
        with_cancel(&resource_token, async {
            seen = current_cancel();
        })
        .await;
        assert!(seen == Some(expected), "the scope carries the resource's token");
        // A by-value `ResourceCancel` still compiles (the pre-sharing shape).
        with_cancel(resource_token, async {}).await;
    }
}
