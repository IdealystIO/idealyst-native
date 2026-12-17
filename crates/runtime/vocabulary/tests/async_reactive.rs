//! `glue::{resource, mutation}` — the world-kernel async-reactive
//! primitives (`src/async_reactive.rs`).
//!
//! Own integration test (own process) because it installs a buffering
//! test executor through the global first-install-wins
//! `runtime_shared::driver::install_async_executor` slot — the same
//! isolation rationale as `tests/scoped_scheduling.rs` and its
//! scheduler slot. The executor queues spawned futures in a
//! thread-local and only makes progress when a test pumps it, which is
//! what lets these tests pin the event-boundary contract: an async
//! completion STAGES its writes (nothing observable) until the owning
//! world flushes — in production the host's post-dispatch hook fires
//! that flush after every future poll (`backend-web/src/dispatch_hook.rs`);
//! here the tests flush explicitly so the boundary is visible.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use runtime_shared::driver::{install_async_executor, AsyncExecutor};
use runtime_vocabulary::glue::{self, NetworkState};
use runtime_world::{collect_owned, effect, signal, World};

// ===========================================================================
// Test executor — buffering, thread-local, manually pumped.
// ===========================================================================

thread_local! {
    static TASKS: RefCell<Vec<Pin<Box<dyn Future<Output = ()> + 'static>>>> =
        const { RefCell::new(Vec::new()) };
}

struct TestExecutor;

// SAFETY: zero-sized; all live state is thread-local (each test thread
// pumps only its own queue) — the TestScheduler precedent in
// tests/scoped_scheduling.rs.
unsafe impl Send for TestExecutor {}
unsafe impl Sync for TestExecutor {}

impl AsyncExecutor for TestExecutor {
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + 'static>>) {
        TASKS.with(|t| t.borrow_mut().push(future));
    }
}

fn ensure_test_executor() {
    install_async_executor(Box::new(TestExecutor));
}

/// Poll every queued future once (with a noop waker — gate futures are
/// re-polled by the next pump, not by wakeups). Completed futures are
/// dropped; pending ones are retained. Returns how many completed.
fn pump() -> usize {
    let mut tasks = TASKS.with(|t| std::mem::take(&mut *t.borrow_mut()));
    let waker = std::task::Waker::noop();
    let mut cx = Context::from_waker(waker);
    let mut completed = 0;
    tasks.retain_mut(|f| match f.as_mut().poll(&mut cx) {
        Poll::Ready(()) => {
            completed += 1;
            false
        }
        Poll::Pending => true,
    });
    // Put survivors back, keeping anything spawned during the polls.
    TASKS.with(|t| {
        let mut q = t.borrow_mut();
        tasks.append(&mut q);
        *q = tasks;
    });
    completed
}

// ===========================================================================
// Gate — a future completed manually by the test.
// ===========================================================================

struct Gate<T, E> {
    cell: Rc<RefCell<Option<Result<T, E>>>>,
}

impl<T, E> Clone for Gate<T, E> {
    fn clone(&self) -> Self {
        Gate { cell: self.cell.clone() }
    }
}

impl<T, E> Gate<T, E> {
    fn new() -> Self {
        Gate { cell: Rc::new(RefCell::new(None)) }
    }
    fn complete(&self, r: Result<T, E>) {
        *self.cell.borrow_mut() = Some(r);
    }
    fn fut(&self) -> GateFut<T, E> {
        GateFut(self.cell.clone())
    }
}

struct GateFut<T, E>(Rc<RefCell<Option<Result<T, E>>>>);

impl<T: Unpin, E: Unpin> Future for GateFut<T, E> {
    type Output = Result<T, E>;
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.0.borrow_mut().take() {
            Some(r) => Poll::Ready(r),
            None => Poll::Pending,
        }
    }
}

// ===========================================================================
// resource
// ===========================================================================

/// The event-boundary contract: the async completion's write STAGES
/// (reads keep the committed value) and becomes observable only at the
/// owning world's flush — in production, the post-dispatch hook's job.
#[test]
fn resource_completion_stages_until_flush_then_commits() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let gate: Gate<i32, &'static str> = Gate::new();
        let g = gate.clone();
        let dep = signal(0u32);
        let r = glue::resource(dep, move |_, _cancel| g.fut());

        world.flush(); // commit the initial loading state
        assert!(r.loading(), "eager fetch in flight");
        assert_eq!(r.data(), None);
        assert_eq!(r.network_state(), NetworkState::Loading);

        gate.complete(Ok(42));
        assert_eq!(pump(), 1, "completion future settled");

        // Staged, not committed: the boundary under test.
        assert_eq!(r.data(), None, "completion write must stage until flush");
        assert!(r.loading(), "loading flip is staged too");

        world.flush();
        assert_eq!(r.data(), Some(42));
        assert!(!r.loading());
        assert_eq!(r.error(), None);
        assert_eq!(r.network_state(), NetworkState::Success(42));
    });
}

/// Dep change cancels the in-flight fetch (token + on_cancel callback)
/// and the superseded fetch's late completion is discarded by the
/// sequence guard.
#[test]
fn resource_dep_change_cancels_and_discards_stale_result() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let dep = signal(1u32);
        let gates: Rc<RefCell<Vec<Gate<u32, &'static str>>>> = Rc::new(RefCell::new(Vec::new()));
        let tokens: Rc<RefCell<Vec<glue::ResourceCancel>>> = Rc::new(RefCell::new(Vec::new()));
        let cancel_hits = Rc::new(Cell::new(0u32));

        let (ga, to, ch) = (gates.clone(), tokens.clone(), cancel_hits.clone());
        let r = glue::resource(dep, move |_k, cancel| {
            let gate = Gate::new();
            ga.borrow_mut().push(gate.clone());
            let hits = ch.clone();
            cancel.on_cancel(move || hits.set(hits.get() + 1));
            to.borrow_mut().push(cancel);
            gate.fut()
        });
        world.flush();
        assert_eq!(gates.borrow().len(), 1);
        assert!(!tokens.borrow()[0].is_cancelled());

        dep.set(2);
        world.flush(); // effect re-run: cancel fetch 1, issue fetch 2
        assert_eq!(gates.borrow().len(), 2, "dep change issued a fresh fetch");
        assert!(tokens.borrow()[0].is_cancelled(), "previous fetch's token cancelled");
        assert_eq!(cancel_hits.get(), 1, "on_cancel callback fired once");
        assert!(!tokens.borrow()[1].is_cancelled());

        // The OLD fetch settles late: sequence guard discards it.
        gates.borrow()[0].complete(Ok(111));
        pump();
        world.flush();
        assert_eq!(r.data(), None, "stale result discarded");
        assert!(r.loading(), "fetch 2 still in flight");

        gates.borrow()[1].complete(Ok(222));
        pump();
        world.flush();
        assert_eq!(r.data(), Some(222), "newest fetch wins");
        assert!(!r.loading());
    });
}

/// A failed refetch keeps the previous data (no empty-flash) and
/// surfaces the error (stale-data retention).
#[test]
fn resource_error_keeps_data_from_prior_success() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let dep = signal(0u32);
        let gates: Rc<RefCell<Vec<Gate<i32, &'static str>>>> = Rc::new(RefCell::new(Vec::new()));
        let ga = gates.clone();
        let r = glue::resource(dep, move |_k, _c| {
            let gate = Gate::new();
            ga.borrow_mut().push(gate.clone());
            gate.fut()
        });
        world.flush();
        gates.borrow()[0].complete(Ok(10));
        pump();
        world.flush();
        assert_eq!(r.data(), Some(10));

        dep.set(1);
        world.flush();
        // Error clears at fetch start, data retained while loading.
        let mid = r.state();
        assert!(mid.loading && mid.error.is_none() && mid.data == Some(10));

        gates.borrow()[1].complete(Err("boom"));
        pump();
        world.flush();
        assert_eq!(r.data(), Some(10), "data retained across a failed refetch");
        assert_eq!(r.error(), Some("boom"));
        assert!(!r.loading());
        assert_eq!(
            r.network_state(),
            NetworkState::Error("boom"),
            "error beats stale success in the collapsed projection"
        );
    });
}

/// `refetch()` re-runs the fetcher without a dep change; multiple
/// refetches in one turn COALESCE into one fetch (staged counter writes
/// compose; module docs).
#[test]
fn resource_refetch_reruns_fetcher_and_coalesces_per_flush() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let dep = signal(0u32);
        let calls = Rc::new(Cell::new(0u32));
        let ca = calls.clone();
        let r: glue::Resource<u32, &'static str> = glue::resource(dep, move |_k, _c| {
            let n = ca.get() + 1;
            ca.set(n);
            let gate = Gate::new();
            gate.complete(Ok(n)); // settle on first poll
            gate.fut()
        });
        world.flush();
        pump();
        world.flush();
        assert_eq!(r.data(), Some(1));

        r.refetch();
        r.refetch(); // same turn: composes into ONE re-run
        world.flush();
        assert_eq!(calls.get(), 2, "two same-turn refetches coalesced into one fetch");
        pump();
        world.flush();
        assert_eq!(r.data(), Some(2));

        r.refetch();
        world.flush();
        pump();
        world.flush();
        assert_eq!(r.data(), Some(3), "later refetch fetches again");
        assert_eq!(calls.get(), 3);
    });
}

/// Reactive consumers of the accessors re-fire when the state commits —
/// the "resource is a signal" half of the contract.
#[test]
fn resource_reads_subscribe_reactive_consumers() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let dep = signal(0u32);
        let gate: Gate<i32, &'static str> = Gate::new();
        let g = gate.clone();
        let r = glue::resource(dep, move |_k, _c| g.fut());

        let observed = Rc::new(Cell::new(-1i32));
        let o = observed.clone();
        let _e = effect(move || {
            o.set(r.data().unwrap_or(0));
        });
        world.flush();
        assert_eq!(observed.get(), 0, "no data yet");

        gate.complete(Ok(7));
        pump();
        world.flush();
        assert_eq!(observed.get(), 7, "consumer effect re-fired on commit");
    });
}

/// THE hazard this module exists to guard (module docs): the
/// owning scope unmounts while a fetch is in flight; the completion
/// lands afterwards. The kernel panics on stale-handle writes, so the
/// completion must consult the cancel token and drop itself silently.
#[test]
fn regression_teardown_drops_pending_completion_safely() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let gate: Gate<i32, &'static str> = Gate::new();
        let tokens: Rc<RefCell<Vec<glue::ResourceCancel>>> = Rc::new(RefCell::new(Vec::new()));
        let (g, to) = (gate.clone(), tokens.clone());
        let (_r, owned) = collect_owned(|| {
            let dep = signal(0u32);
            glue::resource(dep, move |_k, cancel| {
                to.borrow_mut().push(cancel);
                g.fut()
            })
        });
        world.flush();
        assert!(!tokens.borrow()[0].is_cancelled());

        // Component unmount: slots freed, cancel fired via the inner
        // effect's cleanup.
        drop(owned);
        assert!(
            tokens.borrow()[0].is_cancelled(),
            "scope teardown must fire the fetch's cancel token"
        );

        // The gate completes AFTER teardown. The cancelled task drops the
        // fetch at its next poll, before it could write; un-guarded, the
        // write would hit a freed slot and abort with the kernel's
        // stale-handle panic — surviving the pump IS the assertion.
        gate.complete(Ok(1));
        assert_eq!(pump(), 1, "the task ended without touching freed state");
        world.flush();
    });
}

// ---------------------------------------------------------------------------
// D1: a cancelled fetch is DROPPED, not left running
// ---------------------------------------------------------------------------

/// A fetch future that records when it is dropped: the stand-in for a
/// `net` request, whose drop aborts the exchange.
struct DropFlag<F> {
    inner: F,
    dropped: Rc<Cell<bool>>,
}

impl<F: Future + Unpin> Future for DropFlag<F> {
    type Output = F::Output;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<F::Output> {
        Pin::new(&mut self.inner).poll(cx)
    }
}

impl<F> Drop for DropFlag<F> {
    fn drop(&mut self) {
        self.dropped.set(true);
    }
}

/// Before: a dep change fired the token but the superseded fetch future
/// ran until its IO answered, so its request stayed on the network.
/// Now the task drops it at its next poll, before the gate completes.
#[test]
fn regression_cancelled_fetch_future_is_dropped_on_dep_change() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let dep = signal(1u32);
        let drops: Rc<RefCell<Vec<Rc<Cell<bool>>>>> = Rc::new(RefCell::new(Vec::new()));
        let d = drops.clone();
        let r = glue::resource(dep, move |_k, _cancel| {
            let dropped = Rc::new(Cell::new(false));
            d.borrow_mut().push(dropped.clone());
            DropFlag { inner: Gate::<u32, &'static str>::new().fut(), dropped }
        });
        world.flush();
        pump();
        assert!(!drops.borrow()[0].get(), "a live fetch is not dropped");

        dep.set(2);
        world.flush(); // re-run: cancel fetch 1, issue fetch 2
        pump();
        assert!(drops.borrow()[0].get(), "the superseded fetch future was dropped");
        assert!(!drops.borrow()[1].get(), "the current fetch keeps running");
        assert!(r.loading(), "the current fetch is still in flight");
    });
}

/// Same, on unmount: leaving the screen mid-load drops the fetch.
#[test]
fn regression_cancelled_fetch_future_is_dropped_on_unmount() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let dropped = Rc::new(Cell::new(false));
        let d = dropped.clone();
        let (_r, owned) = collect_owned(|| {
            let dep = signal(0u32);
            glue::resource(dep, move |_k, _cancel| DropFlag {
                inner: Gate::<u32, &'static str>::new().fut(),
                dropped: d.clone(),
            })
        });
        world.flush();
        pump();
        assert!(!dropped.get());

        drop(owned);
        assert_eq!(pump(), 1, "the cancelled task ends");
        assert!(dropped.get(), "unmount dropped the in-flight fetch");
    });
}

/// `refetch()` supersedes the in-flight fetch the same way.
#[test]
fn refetch_drops_the_in_flight_fetch() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let drops: Rc<RefCell<Vec<Rc<Cell<bool>>>>> = Rc::new(RefCell::new(Vec::new()));
        let d = drops.clone();
        let dep = signal(0u32);
        let r = glue::resource(dep, move |_k, _cancel| {
            let dropped = Rc::new(Cell::new(false));
            d.borrow_mut().push(dropped.clone());
            DropFlag { inner: Gate::<u32, &'static str>::new().fut(), dropped }
        });
        world.flush();
        r.refetch();
        world.flush();
        pump();
        assert!(drops.borrow()[0].get());
        assert!(!drops.borrow()[1].get());
    });
}

/// The robot counts a request while it is on the network (`test_net`'s
/// in-flight list, which `net` fills while a request future is alive).
/// Before: a superseded search kept counting until the server answered,
/// so `wait_settled` sat out requests whose answers were thrown away.
/// Now the drop releases it at once, without the test releasing anything.
#[test]
fn regression_superseded_fetch_leaves_robot_in_flight() {
    ensure_test_executor();
    test_net::track_in_flight();
    let world = World::new();
    world.enter(|| {
        let query = signal("a".to_string());
        let _r = glue::resource(query, move |q, _cancel| {
            // What `net` holds for the life of a request.
            let in_flight = test_net::begin("GET", &format!("/regression-superseded/search?q={q}"));
            let gate = Gate::<u32, &'static str>::new();
            async move {
                let _in_flight = in_flight;
                gate.fut().await
            }
        });
        world.flush();
        pump();
        let mine = || {
            test_net::in_flight()
                .into_iter()
                .filter(|r| r.contains("/regression-superseded/"))
                .collect::<Vec<_>>()
        };
        assert_eq!(mine(), vec!["GET /regression-superseded/search?q=a".to_string()]);

        query.set("ab".to_string());
        world.flush();
        pump();
        assert_eq!(
            mine(),
            vec!["GET /regression-superseded/search?q=ab".to_string()],
            "only the current search is on the network"
        );
    });
}

/// `ResourceCancel` holds the same `cancel::CancelToken` `net` takes, so a
/// fetcher passes it on in one argument, and its `cancelled()` future
/// resolves when the resource cancels.
#[test]
fn resource_cancel_converts_into_the_shared_token() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let tokens: Rc<RefCell<Vec<cancel::CancelToken>>> = Rc::new(RefCell::new(Vec::new()));
        let waits: Rc<RefCell<Vec<Pin<Box<cancel::Cancelled>>>>> = Rc::new(RefCell::new(Vec::new()));
        let (to, wa) = (tokens.clone(), waits.clone());
        let dep = signal(0u32);
        let _r = glue::resource(dep, move |_k, cancel| {
            let by_ref: cancel::CancelToken = (&cancel).into();
            assert!(by_ref == cancel.token(), "one signal, however it is reached");
            to.borrow_mut().push(by_ref);
            wa.borrow_mut().push(Box::pin(cancel.cancelled()));
            Gate::<u32, &'static str>::new().fut()
        });
        world.flush();
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(!tokens.borrow()[0].is_cancelled());
        assert!(waits.borrow_mut()[0].as_mut().poll(&mut cx).is_pending());

        dep.set(1);
        world.flush();
        assert!(tokens.borrow()[0].is_cancelled(), "the shared token fired with the resource");
        assert!(waits.borrow_mut()[0].as_mut().poll(&mut cx).is_ready());
        assert!(!tokens.borrow()[1].is_cancelled());
    });
}

/// The dead-world half of the same hazard class: the whole `World`
/// (an unmounted app, a finished SSR request) is gone before the
/// completion lands. World teardown runs effect cleanups (cancel
/// fires), and kernel writes to a dead world are silent no-ops.
#[test]
fn regression_dead_world_after_async_completion_is_noop() {
    ensure_test_executor();
    let gate: Gate<i32, &'static str> = Gate::new();
    {
        let world = World::new();
        world.enter(|| {
            let g = gate.clone();
            let dep = signal(0u32);
            let _r = glue::resource(dep, move |_k, _c| g.fut());
            world.flush();
        });
    } // world drops with the fetch pending

    gate.complete(Ok(9));
    assert_eq!(pump(), 1, "completion settled against a dead world without panicking");
}

/// A resource created inside an EFFECT body anchors to that effect: the
/// re-run tears the previous instance down (its fetch cancels, its
/// slots free) before a fresh one is built — "disposed on re-run" via
/// `anchor_to_scope`.
#[test]
fn resource_created_inside_effect_dies_with_the_rerun() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let dep = signal(0u32);
        let tokens: Rc<RefCell<Vec<glue::ResourceCancel>>> = Rc::new(RefCell::new(Vec::new()));
        let gates: Rc<RefCell<Vec<Gate<i32, &'static str>>>> = Rc::new(RefCell::new(Vec::new()));
        let (to, ga) = (tokens.clone(), gates.clone());
        let (_, _owned) = collect_owned(|| {
            let _ = effect(move || {
                let _ = dep.get();
                let (to2, ga2) = (to.clone(), ga.clone());
                let _r: glue::Resource<i32, &'static str> =
                    glue::resource(dep, move |_k, cancel| {
                        let gate = Gate::new();
                        ga2.borrow_mut().push(gate.clone());
                        to2.borrow_mut().push(cancel);
                        gate.fut()
                    });
            });
        });
        world.flush();
        assert_eq!(tokens.borrow().len(), 1);

        dep.set(1);
        world.flush(); // outer effect re-runs → previous resource torn down
        assert!(
            tokens.borrow()[0].is_cancelled(),
            "previous run's resource cancelled by the outer effect's re-run"
        );

        // Its late completion must be inert (freed slots).
        gates.borrow()[0].complete(Ok(5));
        pump();
        world.flush();
    });
}

/// Creation outside any `World::enter` panics — the glue-wide posture
/// (worlds are transient; there is no thread-lifetime home — module
/// docs).
#[test]
#[should_panic(expected = "outside World::enter")]
fn resource_outside_world_panics() {
    ensure_test_executor();
    let world = World::new();
    let dep = world.enter(|| signal(0u32));
    // `world` alive (the dep handle must not be dead) but NOT entered.
    let _r: glue::Resource<i32, &'static str> =
        glue::resource(dep, |_k, _c| GateFut::<i32, &'static str>(Rc::new(RefCell::new(None))));
}

// ===========================================================================
// mutation
// ===========================================================================

/// Fresh mutation is Idle (not loading); `trigger` drives
/// loading → success through the staged-commit boundary; triggering
/// from OUTSIDE `World::enter` (the event-handler surface) works —
/// writes route to the signal's own world.
#[test]
fn mutation_trigger_success_commits_on_flush() {
    ensure_test_executor();
    let world = World::new();
    let gate: Gate<i32, &'static str> = Gate::new();
    let m: glue::Mutation<i32, i32, &'static str> = world.enter(|| {
        let g = gate.clone();
        glue::mutation(move |x: i32| {
            let g2 = g.clone();
            async move {
                let base = g2.fut().await?;
                Ok(base + x)
            }
        })
    });
    world.flush();
    assert!(!m.loading(), "fresh mutation must not report loading");
    assert_eq!(m.network_state(), NetworkState::Idle, "never-triggered projects to Idle");

    // Event boundary: trigger outside enter, exactly like a handler.
    m.trigger(2);
    world.flush();
    assert!(m.loading());
    assert_eq!(m.data(), None);

    gate.complete(Ok(40));
    assert_eq!(pump(), 1);
    assert_eq!(m.data(), None, "completion write must stage until flush");
    world.flush();
    assert_eq!(m.data(), Some(42));
    assert_eq!(m.error(), None);
    assert!(!m.loading());
    assert_eq!(m.network_state(), NetworkState::Success(42));
}

/// A failed trigger keeps the prior success's data (optimistic-UI
/// affordance) and populates the error.
#[test]
fn mutation_error_keeps_prior_data() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let gates: Rc<RefCell<Vec<Gate<i32, &'static str>>>> = Rc::new(RefCell::new(Vec::new()));
        let ga = gates.clone();
        let m: glue::Mutation<i32, i32, &'static str> = glue::mutation(move |_x: i32| {
            let gate = Gate::new();
            ga.borrow_mut().push(gate.clone());
            gate.fut()
        });
        m.trigger(1);
        gates.borrow()[0].complete(Ok(10));
        pump();
        world.flush();
        assert_eq!(m.data(), Some(10));

        m.trigger(2);
        gates.borrow()[1].complete(Err("boom"));
        pump();
        world.flush();
        assert_eq!(m.data(), Some(10), "data retained across a failed trigger");
        assert_eq!(m.error(), Some("boom"));
        assert!(!m.loading());
    });
}

/// Back-to-back triggers: the superseded first trigger's completion is
/// discarded even when it settles LAST (sequence guard).
#[test]
fn mutation_stale_trigger_result_discarded() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let gates: Rc<RefCell<Vec<Gate<i32, &'static str>>>> = Rc::new(RefCell::new(Vec::new()));
        let ga = gates.clone();
        let m: glue::Mutation<i32, i32, &'static str> = glue::mutation(move |_x: i32| {
            let gate = Gate::new();
            ga.borrow_mut().push(gate.clone());
            gate.fut()
        });
        m.trigger(1);
        m.trigger(2);
        // Slow first trigger settles after the fast second one.
        gates.borrow()[1].complete(Ok(222));
        pump();
        gates.borrow()[0].complete(Ok(111));
        pump();
        world.flush();
        assert_eq!(m.data(), Some(222), "only the newest trigger's result applies");
    });
}

/// `reset` clears to Idle and invalidates the in-flight trigger — its
/// eventual completion must not resurrect state.
#[test]
fn mutation_reset_clears_and_invalidates_inflight() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let gate: Gate<i32, &'static str> = Gate::new();
        let g = gate.clone();
        let m: glue::Mutation<i32, i32, &'static str> = glue::mutation(move |_x: i32| g.fut());
        m.trigger(1);
        world.flush();
        assert!(m.loading());

        m.reset();
        world.flush();
        assert!(!m.loading());
        assert_eq!(m.data(), None);

        gate.complete(Ok(5));
        pump();
        world.flush();
        assert_eq!(m.data(), None, "invalidated trigger's completion stays discarded");
        assert_eq!(m.network_state(), NetworkState::Idle);
    });
}

/// The mutation half of the teardown hazard: scope unmounts mid-flight;
/// the completion must consult the liveness sentinel instead of writing
/// through the freed state slot (which would panic).
#[test]
fn regression_mutation_completion_after_unmount_is_dropped() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let gate: Gate<i32, &'static str> = Gate::new();
        let g = gate.clone();
        let (m, owned) = collect_owned(|| {
            let m: glue::Mutation<i32, i32, &'static str> = glue::mutation(move |_x: i32| g.fut());
            m.trigger(1);
            m
        });
        world.flush();

        drop(owned); // unmount: state slot freed, sentinel flips

        gate.complete(Ok(1));
        assert_eq!(pump(), 1, "completion settled without touching freed state");
        world.flush();
        drop(m); // handle outlives the slot harmlessly (no reads)
    });
}

/// `run` returns the result inline while updating the state signal the
/// same way `trigger` does.
#[test]
fn mutation_run_returns_result_inline() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let gate: Gate<i32, &'static str> = Gate::new();
        let g = gate.clone();
        let m: glue::Mutation<i32, i32, &'static str> = glue::mutation(move |x: i32| {
            let g2 = g.clone();
            async move {
                let base = g2.fut().await?;
                Ok(base + x)
            }
        });

        let mut fut = Box::pin(m.run(1));
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(fut.as_mut().poll(&mut cx).is_pending(), "gated handler still in flight");
        world.flush();
        assert!(m.loading(), "run marks loading like trigger");

        gate.complete(Ok(41));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(r) => assert_eq!(r, Ok(42), "inline result returned"),
            Poll::Pending => panic!("gate completed; run must settle"),
        }
        world.flush();
        assert_eq!(m.data(), Some(42), "state signal updated too");
    });
}

// ===========================================================================
// mutation concurrency policies (`Concurrency`)
// ===========================================================================

/// The runs a test mutation started: one gate and one drop flag each, in
/// start order, with the input each run got.
#[derive(Clone, Default)]
struct Started {
    gates: Rc<RefCell<Vec<Gate<i32, &'static str>>>>,
    drops: Rc<RefCell<Vec<Rc<Cell<bool>>>>>,
    inputs: Rc<RefCell<Vec<i32>>>,
    cancels: Rc<RefCell<Vec<glue::ResourceCancel>>>,
}

impl Started {
    /// A handler whose run `i` resolves to `gate_i + input` once the test
    /// completes gate `i`, and records its drop.
    fn mutation(&self, policy: glue::Concurrency) -> glue::Mutation<i32, i32, &'static str> {
        let me = self.clone();
        glue::mutation_with_cancel(move |x: i32, cancel| {
            let gate = Gate::new();
            let dropped = Rc::new(Cell::new(false));
            me.gates.borrow_mut().push(gate.clone());
            me.drops.borrow_mut().push(dropped.clone());
            me.inputs.borrow_mut().push(x);
            me.cancels.borrow_mut().push(cancel);
            let fut = DropFlag { inner: gate.fut(), dropped };
            async move { fut.await.map(|base| base + x) }
        })
        .concurrency(policy)
    }
    fn complete(&self, i: usize, r: Result<i32, &'static str>) {
        self.gates.borrow()[i].complete(r);
    }
    fn dropped(&self, i: usize) -> bool {
        self.drops.borrow()[i].get()
    }
    fn runs(&self) -> usize {
        self.gates.borrow().len()
    }
}

/// `All` (the default): every trigger runs, none is dropped, only the
/// latest started run writes.
#[test]
fn mutation_all_runs_every_trigger_and_only_the_latest_writes() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let m = s.mutation(glue::Concurrency::All);
        assert!(m.try_trigger(1));
        assert!(m.try_trigger(2));
        world.flush();
        pump();
        assert_eq!(s.runs(), 2, "both triggers started a run");
        assert!(!s.dropped(0), "a newer trigger never drops an All run");

        s.complete(0, Ok(10));
        pump();
        world.flush();
        assert_eq!(m.data(), None, "the superseded run's result is discarded");
        assert!(m.loading());

        s.complete(1, Ok(20));
        pump();
        world.flush();
        assert_eq!(m.data(), Some(22));
        assert!(!m.loading());
    });
}

/// `All` never drops a run at unmount: a save outlives its screen.
#[test]
fn mutation_all_never_drops_a_run_at_unmount() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let (_m, owned) = collect_owned(|| {
            let m = s.mutation(glue::Concurrency::All);
            m.trigger(1);
            m
        });
        world.flush();
        pump();
        drop(owned);
        pump();
        assert!(!s.dropped(0), "the save keeps running after unmount");
        assert!(!s.cancels.borrow()[0].is_cancelled());
        s.complete(0, Ok(1));
        assert_eq!(pump(), 1, "it finishes without writing freed state");
        world.flush();
    });
}

/// `Latest`: a newer trigger drops the run in flight (its future, so its
/// request aborts) and fires its cancel; the new run writes.
#[test]
fn mutation_latest_drops_the_run_in_flight_on_a_newer_trigger() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let m = s.mutation(glue::Concurrency::Latest);
        m.trigger(1);
        m.trigger(2);
        world.flush();
        pump();
        assert_eq!(s.runs(), 2);
        assert!(s.dropped(0), "the superseded run's future was dropped");
        assert!(s.cancels.borrow()[0].is_cancelled(), "and its cancel fired");
        assert!(!s.dropped(1));

        s.complete(1, Ok(20));
        pump();
        world.flush();
        assert_eq!(m.data(), Some(22));
        assert!(!m.loading());
    });
}

/// `Latest` drops its run at unmount too: nobody is left to see it.
#[test]
fn mutation_latest_drops_the_run_in_flight_at_unmount() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let (_m, owned) = collect_owned(|| {
            let m = s.mutation(glue::Concurrency::Latest);
            m.trigger(1);
            m
        });
        world.flush();
        pump();
        drop(owned);
        assert_eq!(pump(), 1, "the dropped run's task ends");
        assert!(s.dropped(0));
    });
}

/// `IgnoreWhileBusy`: a trigger while a run is in flight is ignored (no
/// handler call, no state change); once it settles, triggers run again.
#[test]
fn mutation_ignore_while_busy_ignores_a_second_trigger() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let m = s.mutation(glue::Concurrency::IgnoreWhileBusy);
        assert!(m.try_trigger(1));
        assert!(!m.try_trigger(2), "busy: ignored");
        m.trigger(3); // ignored as well
        world.flush();
        pump();
        assert_eq!(s.runs(), 1, "the handler ran once");
        assert!(!s.dropped(0));

        s.complete(0, Ok(10));
        pump();
        world.flush();
        assert_eq!(m.data(), Some(11), "the first press's result");
        assert!(m.try_trigger(4), "idle again: accepted");
        assert_eq!(s.runs(), 2);
    });
}

/// `IgnoreWhileBusy` never drops its run at unmount (a submit finishes).
#[test]
fn mutation_ignore_while_busy_never_drops_at_unmount() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let (_m, owned) = collect_owned(|| {
            let m = s.mutation(glue::Concurrency::IgnoreWhileBusy);
            m.trigger(1);
            m
        });
        world.flush();
        pump();
        drop(owned);
        pump();
        assert!(!s.dropped(0));
        s.complete(0, Ok(1));
        assert_eq!(pump(), 1);
        world.flush();
    });
}

/// `Queue`: one run at a time, in order; each writes as it settles, with
/// `loading` on while more wait.
#[test]
fn mutation_queue_runs_triggers_one_at_a_time_in_order() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let m = s.mutation(glue::Concurrency::Queue);
        assert!(m.try_trigger(1));
        assert!(m.try_trigger(2), "queued counts as accepted");
        m.trigger(3);
        world.flush();
        pump();
        assert_eq!(*s.inputs.borrow(), vec![1], "only the first has started");
        assert!(!s.dropped(0), "queued triggers do not disturb the run in flight");

        s.complete(0, Ok(10));
        pump();
        world.flush();
        assert_eq!(*s.inputs.borrow(), vec![1, 2], "the next starts when the first settles");
        assert_eq!(m.data(), Some(11), "each run writes in turn");
        assert!(m.loading(), "more are queued");

        s.complete(1, Ok(20));
        pump();
        world.flush();
        assert_eq!(*s.inputs.borrow(), vec![1, 2, 3]);
        assert_eq!(m.data(), Some(22));

        s.complete(2, Ok(30));
        pump();
        world.flush();
        assert_eq!(m.data(), Some(33));
        assert!(!m.loading(), "the queue drained");
    });
}

/// `Queue` at unmount: the run on the network finishes; queued runs never
/// start (no UI is left to report their failure).
#[test]
fn mutation_queue_drops_unstarted_runs_at_unmount() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let (m, owned) = collect_owned(|| {
            let m = s.mutation(glue::Concurrency::Queue);
            m.trigger(1);
            m.trigger(2);
            m
        });
        world.flush();
        pump();
        // An inline caller queued behind them learns its run never started.
        let mut queued = Box::pin(m.try_run(3));
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        assert!(queued.as_mut().poll(&mut cx).is_pending());

        drop(owned);
        assert!(matches!(queued.as_mut().poll(&mut cx), Poll::Ready(None)));
        pump();
        assert!(!s.dropped(0), "the run in flight finishes");
        s.complete(0, Ok(1));
        pump();
        world.flush();
        assert_eq!(*s.inputs.borrow(), vec![1], "the queued runs never started");
    });
}

/// Inline callers: `try_run` says `None` when the policy ignored or dropped
/// its run; `run` keeps its old signature and stays pending instead, so a
/// follow-up chained on it never runs.
#[test]
fn mutation_try_run_is_none_and_run_stays_pending_when_the_policy_drops_it() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);

        let s = Started::default();
        let busy = s.mutation(glue::Concurrency::IgnoreWhileBusy);
        busy.trigger(1);
        let mut ignored = Box::pin(busy.try_run(2));
        assert!(matches!(ignored.as_mut().poll(&mut cx), Poll::Ready(None)));

        let s = Started::default();
        let latest = s.mutation(glue::Concurrency::Latest);
        let mut first = Box::pin(latest.run(1));
        let mut first_try = Box::pin(latest.try_run(2));
        assert!(first.as_mut().poll(&mut cx).is_pending());
        assert!(first_try.as_mut().poll(&mut cx).is_pending());
        latest.trigger(3); // supersedes run 2 (run 1 was superseded by 2)
        assert!(matches!(first_try.as_mut().poll(&mut cx), Poll::Ready(None)));
        assert!(first.as_mut().poll(&mut cx).is_pending(), "`run` never resolves once dropped");
        assert!(s.dropped(0) && s.dropped(1));
    });
}

/// A `run` caller that drops its own future gives up the run's place:
/// without that, `IgnoreWhileBusy` would ignore every later trigger.
#[test]
fn regression_a_dropped_run_caller_releases_ignore_while_busy() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let m = s.mutation(glue::Concurrency::IgnoreWhileBusy);
        let waker = std::task::Waker::noop();
        let mut cx = Context::from_waker(waker);
        let mut run = Box::pin(m.run(1));
        assert!(run.as_mut().poll(&mut cx).is_pending());
        assert!(!m.try_trigger(2), "busy while the run is driven");
        drop(run);
        assert!(m.try_trigger(3), "the abandoned run no longer counts");
    });
}

/// `.named(id)` holds a robot busy guard from the trigger until every run
/// (queued ones included) has settled, so a test can wait for it by name.
#[test]
fn mutation_named_is_pending_work_until_its_runs_settle() {
    use runtime_shared::__serde_json::json;
    use runtime_vocabulary::robot::bridge::invoke_command;
    ensure_test_executor();
    let settled = || invoke_command("wait_settled", &json!({ "ids": ["note-save"] })).is_ok();
    let world = World::new();
    world.enter(|| {
        let s = Started::default();
        let m = s.mutation(glue::Concurrency::Queue).named("note-save");
        assert!(settled(), "nothing triggered yet");
        m.trigger(1);
        m.trigger(2);
        assert!(!settled(), "a run in flight is pending work");
        pump();
        s.complete(0, Ok(1));
        pump();
        world.flush();
        assert!(!settled(), "the queued run is still pending work");
        s.complete(1, Ok(2));
        pump();
        world.flush();
        assert!(settled(), "released once the queue drained");
    });
}

/// `async_reducer` takes the same policies.
#[test]
fn async_reducer_ignore_while_busy_runs_once() {
    ensure_test_executor();
    let world = World::new();
    world.enter(|| {
        let total = signal(0i32);
        let gate: Gate<i32, &'static str> = Gate::new();
        let calls = Rc::new(Cell::new(0));
        let (g, c) = (gate.clone(), calls.clone());
        let r = glue::async_reducer(
            total,
            move |x: i32| {
                c.set(c.get() + 1);
                let fut = g.fut();
                async move { fut.await.map(|b| b + x) }
            },
            |s: &mut i32, v: i32| *s += v,
        )
        .concurrency(glue::Concurrency::IgnoreWhileBusy);
        assert!(r.try_trigger(1));
        assert!(!r.try_trigger(2));
        assert_eq!(calls.get(), 1);
        gate.complete(Ok(10));
        pump();
        world.flush();
        assert_eq!(total.get(), 11);
        assert_eq!(r.status_now(), glue::AsyncStatus::Idle);
    });
}
