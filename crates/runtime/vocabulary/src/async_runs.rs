//! The trigger machinery [`mutation`](crate::async_reactive::mutation) and
//! [`async_reducer`](crate::async_reactive::async_reducer) share: when a
//! trigger starts a run, which runs a newer trigger or an unmount drops, and
//! the robot guard a named one holds.
//!
//! # The policies
//!
//! [`Concurrency`] is chosen once, when the mutation is made:
//!
//! | Policy | A trigger while a run is in flight | At unmount |
//! | --- | --- | --- |
//! | `All` (default) | starts another run | runs finish; their results are not written |
//! | `Latest` | drops the run in flight, starts a new one | the run in flight is dropped |
//! | `IgnoreWhileBusy` | is ignored | the run finishes; its result is not written |
//! | `Queue` | waits its turn | the run in flight finishes; queued runs never start |
//!
//! The rule behind the last column: a policy that may drop work for a newer
//! trigger may also drop it when nobody is left to see it. A policy that
//! never drops (`All`, `IgnoreWhileBusy`) never does, so a save is never cut
//! off halfway. `Queue` finishes the run that is on the network and drops
//! the ones that have not started, because a save queued from a screen that
//! is gone has no UI left to report its failure.
//!
//! "Dropping a run" means dropping its future, so a `net` request or
//! `#[server]` call inside it aborts (on every target, the same way a
//! `resource` fetch does) and the run's [`ResourceCancel`] fires for work
//! the future does not own.
//!
//! # Which run writes state
//!
//! A run claims a sequence number when it STARTS (for `Queue`, when its
//! turn comes, not when it was triggered). When it settles it writes the
//! state only if it is still the latest started run and the owning scope is
//! alive. So under `All` an older run settling after a newer one is
//! discarded (today's behaviour), and under `Queue` each run writes in turn,
//! with `loading` staying on while more are queued.
//!
//! # Inline callers
//!
//! `trigger` / `try_trigger` spawn the run. `run` / `try_run` drive it in
//! the caller's own future, as before, so a thread-local scope the caller
//! set up (`server::with_cancel`) still applies to the handler's calls.
//! `try_run` resolves `None` when its run was ignored, dropped, or never got
//! its turn; `run` keeps its old signature and never resolves in those
//! cases (see `Mutation::run`).
//!
//! # Teardown bookkeeping survives a dropped caller
//!
//! Every started run carries a guard ([`RunGuard`]) that releases the
//! run's place (the in-flight count, the queue's turn, the robot guard)
//! whether the run settles or its future is dropped — by the policy, or by
//! a `run` caller dropping its own future. Without it, an abandoned `run`
//! would leave `IgnoreWhileBusy` ignoring every later trigger and stall a
//! queue forever.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::async_reactive::ResourceCancel;

/// How a [`Mutation`](crate::async_reactive::Mutation) (or
/// [`AsyncReducer`](crate::async_reactive::AsyncReducer)) treats a trigger
/// that arrives while an earlier run is still in flight. Chosen once with
/// `.concurrency(…)`. See the module table for what each does at unmount.
///
/// | Request | Policy |
/// | --- | --- |
/// | A save, delete, upload: must never be cut off | `All` (the default) |
/// | Saves that must reach the server in order (toggle twice, reorder) | `Queue` |
/// | An earlier run is now useless (apply a filter, preview, go to page N) | `Latest` |
/// | Must not run twice (submit, load more, refresh, send) | `IgnoreWhileBusy` |
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Concurrency {
    /// Every trigger runs to completion; only the latest started run writes
    /// state. Never drops a run, on a newer trigger or at unmount. The
    /// default, and the policy for saves.
    #[default]
    All,
    /// A new trigger drops the run in flight (its future, so its request
    /// aborts) and starts a new one. Unmount drops it too.
    Latest,
    /// A trigger while a run is in flight is ignored: `try_trigger` returns
    /// `false` and state does not change. The run in flight is never
    /// dropped. Holds even when a keyboard shortcut, a second button or a
    /// robot call reaches the action while its button is disabled.
    IgnoreWhileBusy,
    /// Triggers run one at a time, in the order they came. Each run writes
    /// its result as it settles. At unmount the run in flight finishes and
    /// the ones that haven't started are dropped.
    Queue,
}

pub(crate) type RunFuture<O> = Pin<Box<dyn Future<Output = O>>>;

/// How a settling run may treat state.
pub(crate) struct Settle {
    /// The run is the latest started and its scope is alive: write.
    pub write: bool,
    /// More runs are queued behind it (`Queue`): keep `loading` on.
    pub more: bool,
    /// An inline caller waits for the value: return it.
    pub want: bool,
}

/// What the owner (a mutation or an async reducer) does around a run.
pub(crate) struct Hooks<I, O, P> {
    /// Build a run's future.
    pub handler: Box<dyn Fn(I, ResourceCancel) -> RunFuture<O>>,
    /// A run is starting: loading on, error cleared.
    pub on_start: Box<dyn Fn()>,
    /// A run finished with `O`. Returns what an inline caller gets (`None`
    /// when [`Settle::want`] is false).
    pub on_settle: Box<dyn Fn(O, Settle) -> Option<P>>,
}

/// The shared core: one per mutation, shared by its clones.
pub(crate) struct Runs<I: 'static, O: 'static, P: 'static> {
    hooks: Hooks<I, O, P>,
    policy: Cell<Concurrency>,
    name: RefCell<Option<String>>,
    /// The last sequence number a run claimed at start.
    sequence: Cell<u64>,
    /// False once the owning scope tore down.
    live: Cell<bool>,
    /// Runs started and not yet settled or dropped.
    running: Cell<usize>,
    /// `Latest`: the cancel of the run in flight.
    current: RefCell<Option<ResourceCancel>>,
    /// `Queue`: triggers waiting their turn, each with the channel its run
    /// is handed to once started.
    queue: RefCell<VecDeque<(I, Reply<Started<I, O, P>>)>>,
    /// Held while anything runs or waits, when the mutation is named.
    busy: RefCell<Option<crate::robot::Busy>>,
}

/// A run that has started: its future, and the guard that releases its
/// place however it ends.
pub(crate) struct Started<I: 'static, O: 'static, P: 'static> {
    guard: RunGuard<I, O, P>,
    fut: RunFuture<O>,
    droppable: bool,
}

/// What a trigger was admitted as.
pub(crate) enum Ticket<I: 'static, O: 'static, P: 'static> {
    Started(Started<I, O, P>),
    /// `Queue`: started when its turn comes; `None` if it never comes.
    Queued(Receive<Started<I, O, P>>),
}

impl<I: 'static, O: 'static, P: 'static> Runs<I, O, P> {
    /// A core whose state is released when the scope that is running now
    /// tears down: a dependency-free world effect's cleanup calls
    /// [`teardown`](Self::teardown) (the `liveness_sentinel` shape). Call
    /// inside the owner's `anchor_to_scope`.
    pub(crate) fn new(hooks: Hooks<I, O, P>) -> Rc<Self> {
        let runs = Rc::new(Self {
            hooks,
            policy: Cell::new(Concurrency::All),
            name: RefCell::new(None),
            sequence: Cell::new(0),
            live: Cell::new(true),
            running: Cell::new(0),
            current: RefCell::new(None),
            queue: RefCell::new(VecDeque::new()),
            busy: RefCell::new(None),
        });
        // Weak: the effect lives as long as the scope; the core may outlive
        // it in a run's task, and must not be kept alive by the effect.
        let weak = Rc::downgrade(&runs);
        let _ = runtime_world::effect(move || {
            let weak = weak.clone();
            move || {
                if let Some(runs) = weak.upgrade() {
                    runs.teardown();
                }
            }
        });
        runs
    }

    pub(crate) fn set_policy(&self, policy: Concurrency) {
        self.policy.set(policy);
    }

    pub(crate) fn set_name(&self, id: String) {
        *self.name.borrow_mut() = Some(id);
    }

    /// Decide what a trigger does under the policy. `None`: ignored. A
    /// started run has already claimed its sequence number and written
    /// `loading`, synchronously, so the next trigger in the same turn sees
    /// it.
    pub(crate) fn admit(self: &Rc<Self>, input: I) -> Option<Ticket<I, O, P>> {
        let busy = self.running.get() > 0;
        match self.policy.get() {
            Concurrency::IgnoreWhileBusy if busy => None,
            Concurrency::Queue if busy => {
                let (turn, receive) = reply_pair();
                self.queue.borrow_mut().push_back((input, turn));
                Some(Ticket::Queued(receive))
            }
            Concurrency::Latest => {
                let previous = self.current.borrow_mut().take();
                if let Some(previous) = previous {
                    previous.cancel();
                }
                Some(Ticket::Started(self.start(input)))
            }
            _ => Some(Ticket::Started(self.start(input))),
        }
    }

    fn start(self: &Rc<Self>, input: I) -> Started<I, O, P> {
        let seq = self.sequence.get().wrapping_add(1);
        self.sequence.set(seq);
        self.running.set(self.running.get() + 1);
        self.hold_busy();
        (self.hooks.on_start)();
        let cancel = ResourceCancel::new();
        let droppable = self.policy.get() == Concurrency::Latest;
        if droppable {
            *self.current.borrow_mut() = Some(cancel.clone());
        }
        let fut = (self.hooks.handler)(input, cancel.clone());
        Started {
            guard: RunGuard { runs: self.clone(), seq, cancel, done: false },
            fut,
            droppable,
        }
    }

    /// Invalidate the runs in flight (their results are not written). A
    /// `Latest` run is dropped as well, since its result could no longer be
    /// used; the other policies never drop work, so theirs finish.
    pub(crate) fn reset(&self) {
        self.sequence.set(self.sequence.get().wrapping_add(1));
        if self.policy.get() == Concurrency::Latest {
            let current = self.current.borrow_mut().take();
            if let Some(current) = current {
                current.cancel();
            }
        }
    }

    /// The owning scope tore down. Nothing writes state from now on;
    /// `Latest` drops its run, `Queue` drops the runs that haven't started.
    fn teardown(&self) {
        self.live.set(false);
        let current = self.current.borrow_mut().take();
        if let Some(current) = current {
            current.cancel();
        }
        // Dropping each turn's sender resolves its waiter with `None`.
        let queued: Vec<_> = self.queue.borrow_mut().drain(..).collect();
        drop(queued);
        self.release_busy_if_idle();
    }

    fn hold_busy(&self) {
        if self.busy.borrow().is_some() {
            return;
        }
        let name = self.name.borrow().clone();
        if let Some(id) = name {
            *self.busy.borrow_mut() = Some(crate::robot::busy(id));
        }
    }

    fn release_busy_if_idle(&self) {
        if self.running.get() == 0 && self.queue.borrow().is_empty() {
            let guard = self.busy.borrow_mut().take();
            drop(guard);
        }
    }

    /// A run ended (settled or dropped): give up its place, then start the
    /// next queued run whose waiter still wants it.
    fn after_run(self: &Rc<Self>, cancel: &ResourceCancel) {
        self.running.set(self.running.get() - 1);
        let is_current = self.current.borrow().as_ref().is_some_and(|c| c.same(cancel));
        if is_current {
            self.current.borrow_mut().take();
        }
        if self.live.get() && self.policy.get() == Concurrency::Queue && self.running.get() == 0 {
            loop {
                let next = self.queue.borrow_mut().pop_front();
                let Some((input, turn)) = next else { break };
                if !turn.is_wanted() {
                    // Its `try_run` caller dropped the future while it
                    // waited: it never starts.
                    continue;
                }
                turn.send(self.start(input));
                break;
            }
        }
        self.release_busy_if_idle();
    }
}

/// Drive an admitted run to its end, in the caller's task. `want`: return
/// the inline caller's value.
pub(crate) async fn drive<I: 'static, O: 'static, P: 'static>(ticket: Ticket<I, O, P>, want: bool) -> Option<P> {
    let Started { guard, fut, droppable } = match ticket {
        Ticket::Started(started) => started,
        Ticket::Queued(turn) => turn.await?,
    };
    let out = if droppable {
        // Dropped (with `fut`) when a newer trigger or the teardown fires
        // the run's cancel.
        guard.cancel.token().run_until_cancelled(fut).await?
    } else {
        fut.await
    };
    guard.settle(out, want)
}

/// A started run's place in its core. Released exactly once: by
/// [`settle`](Self::settle), or by `Drop` when the run's future was dropped
/// first.
pub(crate) struct RunGuard<I: 'static, O: 'static, P: 'static> {
    runs: Rc<Runs<I, O, P>>,
    seq: u64,
    cancel: ResourceCancel,
    done: bool,
}

impl<I: 'static, O: 'static, P: 'static> RunGuard<I, O, P> {
    fn settle(mut self, out: O, want: bool) -> Option<P> {
        self.done = true;
        let runs = self.runs.clone();
        let live = runs.live.get();
        let settle = Settle {
            write: live && runs.sequence.get() == self.seq,
            // The run itself still counts as running here; anything queued
            // is behind it.
            more: live && !runs.queue.borrow().is_empty(),
            want,
        };
        let value = (runs.hooks.on_settle)(out, settle);
        runs.after_run(&self.cancel);
        value
    }
}

impl<I: 'static, O: 'static, P: 'static> Drop for RunGuard<I, O, P> {
    fn drop(&mut self) {
        if !self.done {
            self.done = true;
            let runs = self.runs.clone();
            runs.after_run(&self.cancel);
        }
    }
}

// ---------------------------------------------------------------------------
// A one-shot channel, single-threaded
// ---------------------------------------------------------------------------

struct Slot<T> {
    value: Option<T>,
    /// The sender is gone (sent or dropped).
    closed: bool,
    /// The receiver is gone: nobody will take a value.
    abandoned: bool,
    waker: Option<Waker>,
}

/// Sender half. Dropping it unsent resolves the receiver with `None`.
pub(crate) struct Reply<T>(Rc<RefCell<Slot<T>>>);

/// Receiver half: resolves `Some(value)` once sent, `None` once the sender
/// is dropped without sending.
pub(crate) struct Receive<T>(Rc<RefCell<Slot<T>>>);

pub(crate) fn reply_pair<T>() -> (Reply<T>, Receive<T>) {
    let slot = Rc::new(RefCell::new(Slot { value: None, closed: false, abandoned: false, waker: None }));
    (Reply(slot.clone()), Receive(slot))
}

impl<T> Reply<T> {
    /// Whether a receiver still waits.
    fn is_wanted(&self) -> bool {
        !self.0.borrow().abandoned
    }

    fn send(self, value: T) {
        self.0.borrow_mut().value = Some(value);
        // `Drop` closes and wakes.
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        let waker = {
            let mut slot = self.0.borrow_mut();
            slot.closed = true;
            slot.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Future for Receive<T> {
    type Output = Option<T>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<T>> {
        let mut slot = self.0.borrow_mut();
        if let Some(value) = slot.value.take() {
            return Poll::Ready(Some(value));
        }
        if slot.closed {
            return Poll::Ready(None);
        }
        slot.waker = Some(cx.waker().clone());
        Poll::Pending
    }
}

impl<T> Drop for Receive<T> {
    fn drop(&mut self) {
        // A value sent but never taken (a `Started` run) drops with the
        // slot, outside this borrow: its guard calls back into the core.
        let value = {
            let mut slot = self.0.borrow_mut();
            slot.abandoned = true;
            slot.value.take()
        };
        drop(value);
    }
}
