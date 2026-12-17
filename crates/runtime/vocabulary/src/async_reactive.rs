//! `resource()` / `mutation()` / `async_reducer()` on the world kernel.
//!
//! # Why these are reimplementations, not re-exports
//!
//! `runtime_shared::{resource, mutation, async_reducer}` are built on the
//! legacy `runtime_shared::reactive` arena: their state lives in
//! legacy-arena `Signal`s, their lifetime anchoring rides that arena's
//! `Effect::new` + scope adoption (`persist`), and their async
//! completions re-enter the graph through `cycle()`. A crate calling them
//! under a world would create state no world effect can subscribe to (the
//! same silent inertness as `runtime_shared`'s `AnimatedValue::bind` and
//! scoped timers; see `glue::animation` / `scoped_scheduling`). These are
//! semantics-faithful counterparts on the world kernel.
//!
//! # Anchoring
//!
//! - **Creation requires a reactive context.** State slots live in a
//!   [`World`](runtime_world::World); `resource()`/`mutation()` panic
//!   outside `World::enter` — the same posture as every other glue
//!   creation API (worlds are transient, so there is no thread-lifetime
//!   home for the state).
//! - **Lifetime = the registering scope.** Inside a component build the
//!   ambient collector (`component_scope` / boot `collect_owned`) owns
//!   the slots — the resource dies when the subtree unrealizes. That
//!   holds even when a driver effect is what triggered the build: a
//!   build runs `runtime_world::unanchored`, so a resource created by a
//!   navigator screen's body belongs to the screen, not to the
//!   navigator's command effect (which would free its slots on the next
//!   navigation and leave the still-mounted screen writing through stale
//!   handles). Inside an effect BODY (`runtime_world::in_effect()`) the
//!   slots are collected into a private `Owned` dropped by that effect's
//!   `on_cleanup` — disposed on the surrounding effect's re-run (the
//!   `scoped_scheduling` anchoring precedent). With no collector the
//!   slots are world-root-owned: they persist for the world's lifetime.
//! - **Async completion is event-boundary work.** The spawned future's
//!   continuation runs OUTSIDE `World::enter`; its `state.update(..)`
//!   *stages* into the signal's own world (handles route by world id)
//!   and commits when the host's post-dispatch flush hook fires
//!   (`backend_web::dispatch_hook` — the executor fires it after every
//!   future poll). No `cycle()` wrap: staging IS the batch on this
//!   kernel. Tests flush explicitly to pin the boundary.
//! - **Teardown drops pending completions safely.** The kernel panics
//!   on writes through a stale handle (live world, freed slot) — a
//!   use-after-unmount diagnostic — so a completion that lands after
//!   the owning scope dropped MUST NOT touch the state signal. The
//!   resource guards with its cancel token (fired by the inner effect's
//!   cleanup at re-run/teardown — load-bearing here, not just an
//!   optimization), and the same token makes the spawned task drop the
//!   fetch future at its next poll, so a superseded or orphaned request
//!   aborts instead of running to completion; the mutation's run core
//!   (`crate::async_runs`) carries a liveness flag flipped by a
//!   dependency-free effect's cleanup at scope teardown, and that same
//!   teardown drops a `Latest` run and the `Queue` runs not yet started. Completions after the whole `World` died are
//!   additionally covered by the kernel's "writes to a dead world are
//!   silent no-ops" rule.
//!
//! # Semantics to know (kernel policy, not accidents)
//!
//! - `refetch()` / `trigger()` / `reset()` **through an unmounted
//!   handle** panic with the kernel's stale-handle diagnostic. The
//!   kernel deliberately surfaces use-after-unmount; only *in-flight
//!   completions* get the silent-drop treatment, because they are not a
//!   logic error.
//! - **N `refetch()` calls in one event turn coalesce into one fetch**
//!   (staged counter writes compose; the effect re-runs once per flush).
//!   Observable state is the same as N fetches whose first N−1 results
//!   the stale-guard discards.
//! - `ResourceState`/`MutationState` implement `PartialEq` as
//!   **always-`false`** (see the impl comment) — value comparison of
//!   state snapshots is not supported, and the kernel's guarded `set`
//!   needs the bound.
//! - There is no `From<&ResourceState<T,E>> for NetworkState<T,E>`
//!   (`NetworkState` is the runtime-shared enum; the impl would be an
//!   orphan here). Use [`Resource::network_state`] /
//!   [`Mutation::network_state`].
//!
//! Gated behind the crate's `async-driver` feature (forwards
//! `runtime-shared/async-driver`) because both primitives depend on
//! `runtime_shared::driver::spawn_detached`.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::rc::Rc;

use cancel::{CancelHandle, CancelToken, Cancelled};
use runtime_shared::driver::spawn_detached;
use runtime_shared::NetworkState;
// `AsyncStatus<E>` is pure DATA (a 3-variant enum) and is reused as-is
// — only the reducer's machinery around it is world-kernel specific.
pub use runtime_shared::AsyncStatus;
use runtime_world::{collect_owned, in_effect, on_cleanup, signal, Signal};

pub use crate::async_runs::Concurrency;
use crate::async_runs::{drive, Hooks, RunFuture, Runs, Settle};
use crate::glue::Trackable;

// =============================================================================
// Scope anchoring (shared by resource + mutation)
// =============================================================================

/// Run `make` so the slots it creates die with the registering scope,
/// per the module-doc rules. Inside an effect run the creations are
/// collected into a private `Owned` dropped by that effect's cleanup
/// (disposed on re-run); everywhere else the
/// ambient collector (or the world root) owns them naturally.
fn anchor_to_scope<R>(make: impl FnOnce() -> R) -> R {
    if in_effect() {
        let (r, owned) = collect_owned(make);
        on_cleanup(move || drop(owned));
        r
    } else {
        make()
    }
}

// =============================================================================
// ResourceState / MutationState
// =============================================================================

/// Snapshot of a [`Resource`]'s current state — field-for-field mirror
/// of `runtime_shared::ResourceState` (see that type's docs for the five
/// meaningful field combinations: data is retained across refetches so
/// the UI doesn't flash empty, error clears when a new fetch starts).
#[derive(Clone, Debug)]
pub struct ResourceState<T, E> {
    /// The last successful payload (retained during refetch).
    pub data: Option<T>,
    /// The most recent fetch's error (cleared when a new fetch starts).
    pub error: Option<E>,
    /// Whether a fetch is in flight.
    pub loading: bool,
}

impl<T, E> Default for ResourceState<T, E> {
    fn default() -> Self {
        Self { data: None, error: None, loading: true }
    }
}

/// Snapshot of a [`Mutation`]'s current state — mirror of
/// `runtime_shared::MutationState`. Differs from [`ResourceState`] only
/// in its default: a fresh mutation is `loading: false` (nothing has
/// been triggered), a fresh resource `loading: true` (fetches eagerly).
#[derive(Clone, Debug)]
pub struct MutationState<T, E> {
    /// The most recent successful payload, retained across subsequent
    /// triggers (optimistic-UI affordance).
    pub data: Option<T>,
    /// The most recent failure, cleared at the start of every trigger.
    pub error: Option<E>,
    /// Whether a triggered run is in flight.
    pub loading: bool,
}

impl<T, E> Default for MutationState<T, E> {
    fn default() -> Self {
        Self { data: None, error: None, loading: false }
    }
}

// The world kernel requires `T: PartialEq` on every signal (guarded
// `set`). The state structs carry unbounded `T`/`E` (a GraphQL
// `ResponseData` is `Clone` but rarely `PartialEq`), and every state
// transition must notify. An always-`false` eq gives both at once: no
// bounds leak onto `T`/`E`, and every committed transition notifies.
// This is a notification identity, NOT
// value equality; do not compare state snapshots with `==`.
impl<T, E> PartialEq for ResourceState<T, E> {
    fn eq(&self, _other: &Self) -> bool {
        false
    }
}
impl<T, E> PartialEq for MutationState<T, E> {
    fn eq(&self, _other: &Self) -> bool {
        false
    }
}

/// Shared projection rules for [`Resource::network_state`] /
/// [`Mutation::network_state`] — the same `runtime_shared::network_state`
/// precedence: `Loading > Error > Success > `(fallback). The fallback
/// (`data`/`error` both `None`, not loading) is the caller's
/// never-settled/never-triggered state.
fn project<T: Clone, E: Clone>(
    data: &Option<T>,
    error: &Option<E>,
    loading: bool,
    fallback: NetworkState<T, E>,
) -> NetworkState<T, E> {
    if loading {
        return NetworkState::Loading;
    }
    if let Some(e) = error {
        return NetworkState::Error(e.clone());
    }
    if let Some(d) = data {
        return NetworkState::Success(d.clone());
    }
    fallback
}

// =============================================================================
// ResourceCancel
// =============================================================================

/// Cancellation token passed to a resource's fetcher — mirror of
/// `runtime_shared::ResourceCancel` (same fire conditions: dep change /
/// refetch starting a fresh fetch, or the owning scope tearing down).
///
/// When it fires, the resource **drops the fetch future** (see
/// [`resource`]), so a `net` request or `#[server]` call inside it aborts
/// with no wiring. The token is for the work the future does not own:
/// [`token`](Self::token) / `CancelToken::from(&cancel)` hand it to
/// `net`'s `cancel_on` or `server::with_cancel` in one argument (the same
/// `cancel::CancelToken` type), and [`on_cancel`](Self::on_cancel) runs a
/// local callback.
///
/// The completion-side `is_cancelled` check is **load-bearing**, not an
/// optimization: the token is what stops a post-teardown completion from
/// writing through a freed signal slot, which the kernel treats as a
/// panic-worthy use-after-unmount. The handle inside is `Arc`-based
/// (`Send`); the callbacks stay local (`Rc`), so the token itself is
/// `!Send`.
#[derive(Clone)]
pub struct ResourceCancel {
    inner: Rc<ResourceCancelInner>,
}

struct ResourceCancelInner {
    /// The shared signal. `token()` mints tokens from it; firing it wakes
    /// every `cancelled()` future and aborts every request it was passed to.
    handle: CancelHandle,
    callbacks: RefCell<Vec<Box<dyn FnOnce()>>>,
}

impl ResourceCancel {
    pub(crate) fn new() -> Self {
        let (handle, _) = cancel::cancel_token();
        Self {
            inner: Rc::new(ResourceCancelInner { handle, callbacks: RefCell::new(Vec::new()) }),
        }
    }

    /// Has the token been cancelled?
    pub fn is_cancelled(&self) -> bool {
        self.inner.handle.is_cancelled()
    }

    /// The token as a `cancel::CancelToken` (`net::CancelToken` is the same
    /// type): `client.get(url).cancel_on(cancel.token())`. One `Arc` clone.
    /// `cancel_on(&cancel)` does the same through `From`.
    pub fn token(&self) -> CancelToken {
        self.inner.handle.token()
    }

    /// A future that resolves once the token fires: for `select`ing work
    /// the fetch future does not own against the cancel.
    pub fn cancelled(&self) -> Cancelled {
        self.inner.handle.token().cancelled()
    }

    /// Register a callback that runs once on cancellation (already-
    /// cancelled tokens fire it immediately). For a callback-based
    /// platform API the fetch future does not own.
    pub fn on_cancel<F: FnOnce() + 'static>(&self, f: F) {
        if self.is_cancelled() {
            f();
            return;
        }
        self.inner.callbacks.borrow_mut().push(Box::new(f));
    }

    /// Whether two handles are the same token.
    pub(crate) fn same(&self, other: &ResourceCancel) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// Fire the token. Idempotent.
    pub(crate) fn cancel(&self) {
        if self.is_cancelled() {
            return;
        }
        self.inner.handle.cancel();
        let callbacks = std::mem::take(&mut *self.inner.callbacks.borrow_mut());
        for cb in callbacks {
            cb();
        }
    }
}

/// `client.get(url).cancel_on(&cancel)` and `server::with_cancel(&cancel, …)`.
impl From<&ResourceCancel> for CancelToken {
    fn from(cancel: &ResourceCancel) -> Self {
        cancel.token()
    }
}

/// By value, so `server::with_cancel(cancel, fut)` written before the
/// token was shared still compiles.
impl From<ResourceCancel> for CancelToken {
    fn from(cancel: ResourceCancel) -> Self {
        cancel.token()
    }
}

// =============================================================================
// Resource
// =============================================================================

/// Reactive container for an async-computed value — mirror of
/// `runtime_shared::Resource`. Construct via [`resource`]; the handle is
/// `Copy` (two world-signal handles), pass it freely to children.
/// Accessors subscribe the calling reactive context like `Signal::get`.
pub struct Resource<T, E> {
    state: Signal<ResourceState<T, E>>,
    refetch_counter: Signal<u64>,
}

impl<T, E> Copy for Resource<T, E> {}

impl<T, E> Clone for Resource<T, E> {
    fn clone(&self) -> Self {
        *self
    }
}

// `#[cfg_attr(debug_assertions, track_caller)]` on the accessors below is
// not decoration: they are one-line forwards to a `Signal` read, and the
// kernel's staged-read warning (runtime-world) reports `Location::caller()`.
// `#[track_caller]` only propagates through frames that ALSO declare it, so
// without these attributes every author call of `resource.data()` would be
// reported at this file's line — misnaming the site AND collapsing every
// call site in the app into one dedupe key, so only the first would ever be
// reported. The rule generalizes: a thin wrapper over `get`/`peek`/`with`
// should forward `#[track_caller]`. (A wrapper that reads through a boxed
// `dyn Fn` — `Reactive<T>::get` — cannot, and is a known blind spot.)
impl<T: Clone + 'static, E: Clone + 'static> Resource<T, E> {
    /// The last successful payload (retained during refetch — check
    /// [`loading`](Self::loading) for in-flight status).
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn data(&self) -> Option<T> {
        self.state.get().data
    }

    /// The most recent fetch's error (cleared when a new fetch starts).
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn error(&self) -> Option<E> {
        self.state.get().error
    }

    /// Whether a fetch is currently in flight.
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn loading(&self) -> bool {
        self.state.get().loading
    }

    /// Single-read snapshot of the full state.
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn state(&self) -> ResourceState<T, E> {
        self.state.get()
    }

    /// Collapsed [`NetworkState`] view (`Loading > Error > Success`;
    /// the never-settled fallback is `Loading` — a resource is never
    /// `Idle`).
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn network_state(&self) -> NetworkState<T, E> {
        let s = self.state.get();
        project(&s.data, &s.error, s.loading, NetworkState::Loading)
    }

    /// Re-run the fetcher with the current deps (pull-to-refresh /
    /// retry-after-error). Same cancel-previous + spawn-fresh path as a
    /// dep change. Note: multiple `refetch()` calls in one
    /// event turn coalesce into ONE fetch (staged writes compose);
    /// calling through an unmounted handle panics with the kernel's
    /// stale-handle diagnostic (module docs).
    pub fn refetch(&self) {
        // `update` composes on the staged value (update never tracks, so
        // this is effect-body-safe too).
        self.refetch_counter.update(|n| n.wrapping_add(1));
    }
}

/// Create a reactive resource — mirror of `runtime_shared::resource` (see
/// that fn's docs for the authoring contract: `deps` is a [`Trackable`]
/// re-fetched on change, `fetcher` runs eagerly and receives a
/// [`ResourceCancel`]). World-kernel specifics — creation context, lifetime
/// anchoring, completion staging, teardown safety — are in the module
/// docs. Panics outside `World::enter`.
///
/// # A fetcher is a read, and may be stopped at any `.await`
///
/// When the deps change, `refetch()` runs, or the owning scope tears down,
/// the in-flight fetch future is **dropped**. A `net` request or
/// `#[server]` call inside it aborts (dropping their futures aborts the
/// exchange on every target), and the robot stops counting it at once.
/// Nothing in the fetcher needs to read the [`ResourceCancel`] for this.
///
/// So a fetcher must not do work that has to finish: a save, a cache
/// write after the request, an upload. Put that in a
/// [`mutation`] (whose default policy never drops a run) or `spawn_then`.
///
/// ```ignore
/// let user = resource(id, move |id, _| async move {
///     client.get(format!("/users/{id}")).send().await?.json().await
/// });
/// ```
pub fn resource<D, T, E, Fut, F>(deps: D, fetcher: F) -> Resource<T, E>
where
    D: Trackable + 'static,
    D::Value: 'static,
    T: Clone + 'static,
    E: Clone + 'static,
    Fut: Future<Output = Result<T, E>> + 'static,
    F: Fn(D::Value, ResourceCancel) -> Fut + 'static,
{
    anchor_to_scope(move || {
        let state: Signal<ResourceState<T, E>> = signal(ResourceState::default());
        let refetch_counter: Signal<u64> = signal(0u64);

        // Shared bookkeeping across effect re-runs — plain `Rc`/`Cell`,
        // never signals: the completion continuation must be able to
        // consult them after the world/scope is gone.
        let sequence = Rc::new(Cell::new(0u64));
        let active_cancel: Rc<RefCell<Option<ResourceCancel>>> = Rc::new(RefCell::new(None));
        let fetcher = Rc::new(fetcher);

        let _ = runtime_world::effect(move || {
            // Subscribe to deps + the refetch trigger.
            let inputs = deps.track();
            let _ = refetch_counter.get();

            // Cancel the previously-active fetch: its future is dropped at
            // its next poll (the sequence guard below stays the backstop
            // for a fetch that finished in the same turn).
            if let Some(prev) = active_cancel.borrow_mut().take() {
                prev.cancel();
            }

            let my_seq = sequence.get().wrapping_add(1);
            sequence.set(my_seq);
            let cancel = ResourceCancel::new();
            *active_cancel.borrow_mut() = Some(cancel.clone());

            // Mark loading; clear stale error; KEEP previous data (no
            // empty-flash on refetch).
            state.update(|s| ResourceState {
                data: s.data.clone(),
                error: None,
                loading: true,
            });

            // Fires on the effect's next re-run AND at scope teardown —
            // the load-bearing completion guard (module docs).
            let cancel_for_cleanup = cancel.clone();
            on_cleanup(move || cancel_for_cleanup.cancel());

            let fut = fetcher(inputs, cancel.clone());
            let sequence_for_spawn = sequence.clone();
            let cancel_for_spawn = cancel.clone();
            let token = cancel.token();

            spawn_detached(async move {
                // A fetch is a read: when the token fires (dep change,
                // refetch, teardown) its future is DROPPED, so a `net`
                // request or server call inside it aborts, and a busy
                // guard, sleep or retry loop inside it stops. Nothing it
                // would have produced could be used: the guards below
                // discard it anyway.
                let Some(result) = token.run_until_cancelled(fut).await else {
                    return;
                };

                // Stale-result guard: only the most-recently-issued
                // fetch wins, whatever order IO completes in.
                if sequence_for_spawn.get() != my_seq {
                    return;
                }
                // Teardown guard — MANDATORY here (the kernel panics on
                // stale-handle writes; see module docs).
                if cancel_for_spawn.is_cancelled() {
                    return;
                }

                // Event-boundary write: stages into the state signal's
                // own world; the host's post-dispatch hook flushes.
                state.update(|s| match result {
                    Ok(d) => ResourceState { data: Some(d), error: None, loading: false },
                    Err(e) => ResourceState {
                        data: s.data.clone(),
                        error: Some(e),
                        loading: false,
                    },
                });
            });
        });

        Resource { state, refetch_counter }
    })
}

// =============================================================================
// Mutation
// =============================================================================

/// Reactive container for an externally-triggered async operation —
/// mirror of `runtime_shared::Mutation` (fires only on
/// [`trigger`](Self::trigger)/[`run`](Self::run); the write-side
/// sibling of [`Resource`]). `Clone`, not `Copy` — it owns the handler
/// closure via `Rc`. Clones share one state, one policy and one queue.
///
/// What a trigger does while an earlier run is in flight is its
/// [`Concurrency`] policy, chosen with [`concurrency`](Self::concurrency);
/// the default, `All`, never drops a run (see `crate::async_runs` for the
/// table).
pub struct Mutation<I: 'static, T: 'static, E: 'static> {
    state: Signal<MutationState<T, E>>,
    runs: Rc<Runs<I, Result<T, E>, Result<T, E>>>,
}

impl<I, T, E> Clone for Mutation<I, T, E> {
    fn clone(&self) -> Self {
        Self { state: self.state, runs: self.runs.clone() }
    }
}

impl<I: 'static, T: Clone + 'static, E: Clone + 'static> Mutation<I, T, E> {
    /// Set what a trigger does while a run is in flight (default
    /// [`Concurrency::All`]). Choose it once, where the mutation is made:
    ///
    /// ```ignore
    /// let submit = mutation(create_order).concurrency(Concurrency::IgnoreWhileBusy);
    /// let page = mutation(load_page).concurrency(Concurrency::Latest);
    /// let save = mutation(move |(id, done)| set_done(id, done)).concurrency(Concurrency::Queue);
    /// ```
    pub fn concurrency(self, policy: Concurrency) -> Self {
        self.runs.set_policy(policy);
        self
    }

    /// Hold a robot busy guard under `id` from a trigger until its run (and
    /// every run queued behind it) has settled, so a test can wait for "the
    /// save" by name: `app.wait_settled(&["order-submit"])`. A trigger an
    /// `IgnoreWhileBusy` mutation ignores adds no work. Does nothing in a
    /// build without the robot. Requests the run sends already count while
    /// they are on the network; the name is for waiting on this one action.
    pub fn named(self, id: impl Into<String>) -> Self {
        self.runs.set_name(id.into());
        self
    }

    /// Single-read snapshot of the full state (subscribes reactive
    /// callers).
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn state(&self) -> MutationState<T, E> {
        self.state.get()
    }

    /// The last successful payload.
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn data(&self) -> Option<T> {
        self.state.get().data
    }

    /// The most recent error.
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn error(&self) -> Option<E> {
        self.state.get().error
    }

    /// Whether a triggered run is in flight (or, under `Queue`, waiting).
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn loading(&self) -> bool {
        self.state.get().loading
    }

    /// Raw access to the backing state signal (derive memos from it,
    /// hand it to children).
    pub fn state_signal(&self) -> Signal<MutationState<T, E>> {
        self.state
    }

    /// Collapsed [`NetworkState`] view; a never-triggered mutation
    /// projects to `Idle`.
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn network_state(&self) -> NetworkState<T, E> {
        let s = self.state.get();
        project(&s.data, &s.error, s.loading, NetworkState::Idle)
    }

    /// Fire the handler with `input`; observe via the state signal. Under
    /// the default policy a newer trigger's run supersedes this one's
    /// result (it is discarded, the run is not stopped). The completion
    /// write stages and commits at the host's post-dispatch flush (module
    /// docs). [`try_trigger`](Self::try_trigger) reports whether the policy
    /// accepted it.
    pub fn trigger(&self, input: I) {
        let _ = self.try_trigger(input);
    }

    /// [`trigger`](Self::trigger), returning whether the trigger started or
    /// queued a run (`false`: an `IgnoreWhileBusy` mutation was busy).
    pub fn try_trigger(&self, input: I) -> bool {
        let Some(ticket) = self.runs.admit(input) else { return false };
        spawn_detached(async move {
            let _ = drive(ticket, false).await;
        });
        true
    }

    /// Fire the handler and return the result inline (navigate / toast
    /// after settle), driving the run in the caller's own future. State
    /// updates match [`trigger`](Self::trigger), including the stale
    /// guard — a superseded run still RETURNS its result but does not
    /// write it.
    ///
    /// Under the default `All` this always resolves. When the policy
    /// ignores the run (`IgnoreWhileBusy`), drops it (`Latest`), or it
    /// never gets its turn (`Queue` at unmount), there is no result to
    /// return, and the future **never resolves**: a follow-up awaiting it
    /// (`spawn_then(save.run(x), then)`) does not run, which is what an
    /// ignored press or a superseded page wants. Use
    /// [`try_run`](Self::try_run) to see `None` instead.
    pub async fn run(&self, input: I) -> Result<T, E> {
        match self.try_run(input).await {
            Some(result) => result,
            None => std::future::pending().await,
        }
    }

    /// [`run`](Self::run), resolving `None` when the policy ignored or
    /// dropped the run, or the run never got its turn.
    pub async fn try_run(&self, input: I) -> Option<Result<T, E>> {
        let ticket = self.runs.admit(input)?;
        drive(ticket, true).await
    }

    /// Clear back to the never-triggered default and invalidate any
    /// in-flight run (its result is not written; a `Latest` run is also
    /// dropped, the other policies' runs finish). `set_always`: a reset
    /// notifying its subscribers is the contract (and the state's
    /// `PartialEq` is a notification identity anyway).
    pub fn reset(&self) {
        self.runs.reset();
        self.state.set_always(MutationState::default());
    }

    /// The settle transition shared by `trigger`/`run`. `loading` stays on
    /// while queued runs follow.
    fn settled(prev: &MutationState<T, E>, result: Result<T, E>, more: bool) -> MutationState<T, E> {
        match result {
            Ok(d) => MutationState { data: Some(d), error: None, loading: more },
            Err(e) => MutationState {
                data: prev.data.clone(),
                error: Some(e),
                loading: more,
            },
        }
    }
}

/// Create a callback-driven async primitive — mirror of
/// `runtime_shared::mutation` (see that fn's docs for the authoring
/// contract). World-kernel specifics: panics outside `World::enter` (its
/// state signal needs a world), and its lifetime anchors to the
/// registering scope like [`resource`] — clones share the one state
/// slot, so a `Mutation` captured by a longer-lived closure must not be
/// triggered after its creating component unmounts (module docs).
///
/// The default policy, [`Concurrency::All`], runs every trigger to
/// completion and never drops one, at a newer trigger or at unmount: the
/// policy for saves. Pick another with
/// [`.concurrency(…)`](Mutation::concurrency).
pub fn mutation<I, T, E, Fut, F>(handler: F) -> Mutation<I, T, E>
where
    I: 'static,
    T: Clone + 'static,
    E: Clone + 'static,
    Fut: Future<Output = Result<T, E>> + 'static,
    F: Fn(I) -> Fut + 'static,
{
    mutation_with_cancel(move |input, _cancel| handler(input))
}

/// [`mutation`] whose handler also gets the run's [`ResourceCancel`]. It
/// fires when the policy drops the run (`Latest`: a newer trigger, unmount,
/// `reset`), for work the run's future does not own: a task it spawned, a
/// callback-based platform API, a request started elsewhere. Work the
/// future owns (a `net` request, a server call) stops with the drop and
/// needs no token.
///
/// ```ignore
/// let preview = mutation_with_cancel(move |doc: DocId, cancel| async move {
///     render_preview(doc).cancel_on(&cancel).send().await
/// })
/// .concurrency(Concurrency::Latest);
/// ```
pub fn mutation_with_cancel<I, T, E, Fut, F>(handler: F) -> Mutation<I, T, E>
where
    I: 'static,
    T: Clone + 'static,
    E: Clone + 'static,
    Fut: Future<Output = Result<T, E>> + 'static,
    F: Fn(I, ResourceCancel) -> Fut + 'static,
{
    anchor_to_scope(move || {
        let state: Signal<MutationState<T, E>> = signal(MutationState::default());
        let runs = Runs::new(Hooks {
            handler: Box::new(move |input, cancel| Box::pin(handler(input, cancel)) as RunFuture<Result<T, E>>),
            // Loading on, stale error cleared, data kept (optimistic-UI).
            on_start: Box::new(move || {
                state.update(|s| MutationState { data: s.data.clone(), error: None, loading: true });
            }),
            on_settle: Box::new(move |result: Result<T, E>, settle: Settle| {
                let value = settle.want.then(|| result.clone());
                if settle.write {
                    // Event-boundary write: stages; the host's
                    // post-dispatch hook flushes (module docs).
                    let more = settle.more;
                    state.update(move |s| Mutation::<I, T, E>::settled(s, result, more));
                }
                value
            }),
        });
        Mutation { state, runs }
    })
}

// =============================================================================
// async_reducer — the caller-owned-state async primitive
// =============================================================================
//
// Mirror of `runtime_shared::async_reducer` on the world kernel, for the
// same reason as `resource` / `mutation`: the shared original's status
// signal is a legacy-arena `Signal`, so calling it under a world would
// create state no world effect can subscribe to.
//
// Differences from the shared original, all forced by the kernel and all
// shared with `mutation` (see the module docs):
//
// - creation requires `World::enter`; lifetime is the registering scope;
// - no `cycle(..)` wrap around the apply. On this kernel `state.update`
//   STAGES and the flush commits, so the state+status writes coalesce
//   into one fan-out by construction, and there is no moved-out arena
//   box for an apply writing a sibling signal to re-enter;
// - `E: PartialEq` is additionally required, because `AsyncStatus<E>`
//   lives in a world signal and world storage is `PartialEq`-bounded.
//   `set_always` keeps the always-notify contract.

/// Handle for an [`async_reducer`]. `Clone` so it can be captured into
/// multiple event handlers; cheap (one `Rc` clone per call). Takes the same
/// [`Concurrency`] policies as [`Mutation`].
pub struct AsyncReducer<I: 'static, E: 'static> {
    status: Signal<AsyncStatus<E>>,
    /// A run's output is the success's apply step, type-erased so `R` and
    /// `S` stay out of the public handle type; it runs only when the run
    /// may write.
    runs: Rc<Runs<I, Result<Box<dyn FnOnce()>, E>, Result<(), E>>>,
}

impl<I, E> Clone for AsyncReducer<I, E> {
    fn clone(&self) -> Self {
        Self { status: self.status, runs: self.runs.clone() }
    }
}

impl<I: 'static, E: Clone + PartialEq + 'static> AsyncReducer<I, E> {
    /// Set what a trigger does while a run is in flight (default
    /// [`Concurrency::All`]); see [`Mutation::concurrency`].
    pub fn concurrency(self, policy: Concurrency) -> Self {
        self.runs.set_policy(policy);
        self
    }

    /// Hold a robot busy guard under `id` while runs are in flight or
    /// queued; see [`Mutation::named`].
    pub fn named(self, id: impl Into<String>) -> Self {
        self.runs.set_name(id.into());
        self
    }

    /// Fire the action and forget the future. Status flips to `Loading`
    /// immediately; the result (success applied to state, error stored
    /// in status) lands when the future settles.
    pub fn trigger(&self, input: I) {
        let _ = self.try_trigger(input);
    }

    /// [`trigger`](Self::trigger), returning whether the policy started or
    /// queued a run.
    pub fn try_trigger(&self, input: I) -> bool {
        let Some(ticket) = self.runs.admit(input) else { return false };
        spawn_detached(async move {
            let _ = drive(ticket, false).await;
        });
        true
    }

    /// Fire the action and await the result inline — for callers that
    /// navigate or commit a follow-up only on success. State and status
    /// are updated exactly as in [`trigger`](Self::trigger). Never
    /// resolves when the policy ignored or dropped the run (see
    /// [`Mutation::run`]); [`try_run`](Self::try_run) resolves `None`.
    pub async fn run(&self, input: I) -> Result<(), E> {
        match self.try_run(input).await {
            Some(result) => result,
            None => std::future::pending().await,
        }
    }

    /// [`run`](Self::run), resolving `None` when the policy ignored or
    /// dropped the run.
    pub async fn try_run(&self, input: I) -> Option<Result<(), E>> {
        let ticket = self.runs.admit(input)?;
        drive(ticket, true).await
    }

    /// Invalidate any in-flight trigger and clear status to `Idle`. The
    /// caller's state signal is untouched — `reset` is status-only.
    pub fn reset(&self) {
        self.runs.reset();
        self.status.set_always(AsyncStatus::Idle);
    }

    /// The status signal. Read it from a reactive context to bind UI to
    /// loading / error transitions.
    pub fn status(&self) -> Signal<AsyncStatus<E>> {
        self.status
    }

    /// Snapshot the current status — for non-reactive reads.
    #[cfg_attr(debug_assertions, track_caller)]
    pub fn status_now(&self) -> AsyncStatus<E> {
        self.status.get()
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn is_loading(&self) -> bool {
        matches!(self.status.get(), AsyncStatus::Loading)
    }

    #[cfg_attr(debug_assertions, track_caller)]
    pub fn error(&self) -> Option<E> {
        match self.status.get() {
            AsyncStatus::Error(e) => Some(e),
            _ => None,
        }
    }
}

/// Construct an async reducer over a caller-owned `Signal<S>` — mirror
/// of `runtime_shared::async_reducer` (see that fn's docs for the
/// authoring contract and the design rationale). World-kernel specifics
/// are in the section comment above this item.
pub fn async_reducer<S, I, R, E, F, Fut, A>(
    state: Signal<S>,
    perform: F,
    apply: A,
) -> AsyncReducer<I, E>
where
    S: Clone + PartialEq + 'static,
    I: 'static,
    R: 'static,
    E: Clone + PartialEq + 'static,
    F: Fn(I) -> Fut + 'static,
    Fut: Future<Output = Result<R, E>> + 'static,
    A: Fn(&mut S, R) + 'static,
{
    anchor_to_scope(move || {
        let status: Signal<AsyncStatus<E>> = signal(AsyncStatus::Idle);
        let apply = Rc::new(apply);
        let runs = Runs::new(Hooks {
            handler: Box::new(move |input, _cancel| {
                let fut = perform(input);
                let apply = apply.clone();
                Box::pin(async move {
                    // The success becomes a deferred apply: it runs only if
                    // the run may write (latest, scope alive).
                    fut.await.map(|r| {
                        Box::new(move || {
                            // No `cycle(..)`: staging IS the batch here.
                            // This and the status write commit together at
                            // the host's post-dispatch flush, one fan-out.
                            state.update(|s| {
                                let mut next = s.clone();
                                apply(&mut next, r);
                                next
                            });
                        }) as Box<dyn FnOnce()>
                    })
                }) as RunFuture<Result<Box<dyn FnOnce()>, E>>
            }),
            on_start: Box::new(move || status.set_always(AsyncStatus::Loading)),
            on_settle: Box::new(move |result: Result<Box<dyn FnOnce()>, E>, settle: Settle| {
                // Superseded or torn down: the newer run owns the status, or
                // a stale-handle write would panic (module docs). An inline
                // caller still gets the result: they asked, they get it.
                match result {
                    Ok(commit) => {
                        if settle.write {
                            commit();
                            status.set_always(if settle.more { AsyncStatus::Loading } else { AsyncStatus::Idle });
                        }
                        settle.want.then_some(Ok(()))
                    }
                    Err(e) => {
                        let value = settle.want.then(|| Err(e.clone()));
                        if settle.write {
                            status.set_always(AsyncStatus::Error(e));
                        }
                        value
                    }
                }
            }),
        });
        AsyncReducer { status, runs }
    })
}
