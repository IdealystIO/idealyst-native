//! `spawn_then` — run IO detached, apply its result inside a turn.
//!
//! # The shape this replaces
//!
//! ```ignore
//! spawn_detached(async move {
//!     let saved = save_report(id).await;   // ← scope can die here
//!     nav.push(Route::Report(saved.id));
//!     busy.set(false);                     // ← writes a freed slot: abort
//! });
//! ```
//!
//! `spawn_detached` is fully detached, and every `.await` is a flush
//! boundary — the host's post-dispatch hook flushes after each future
//! poll, so the world commits, structural drivers run, and scopes are torn
//! down *between two adjacent lines of one async block*. A `Signal<T>` is
//! `Copy` and carries no ownership, so it rides into an `async move` with
//! nothing in the types objecting, and the resumed continuation writes a
//! slot its scope already freed.
//!
//! [`spawn_then`] splits the two halves so the mistake has no place to
//! live:
//!
//! ```ignore
//! spawn_then(
//!     async move { save_report(id).await },   // IO only — captures no signals
//!     move |saved| {                          // sync — runs in a turn, or not at all
//!         nav.push(Route::Report(saved.id));
//!         busy.set(false);
//!     },
//! );
//! ```
//!
//! # The guarantee
//!
//! **The callback runs inside a turn, or not at all.**
//!
//! `then` is `FnOnce`, not a future, so it cannot suspend: it runs to
//! completion inside a single poll segment, and the liveness check sits
//! immediately before it with no await in between. Nothing can tear the
//! scope down partway through. That makes the state update **atomic** —
//! every write lands or none does — which is the one property a per-write
//! guard cannot provide. A guarded continuation writing a global toast and
//! a component-scoped `busy` lands the toast and silently drops the
//! `busy`; this cannot.
//!
//! Reads are covered by the same guarantee, and that matters more than it
//! sounds: a stale *read* can never be made benign (there is no `T` to
//! synthesize), so `let snapshot = data.get();` after an await is fatal
//! under every write policy. Inside `then` it is valid by construction.
//!
//! **`then` reads what the future wrote.** Writes stage until a flush,
//! and the host flushes only after the poll that ran `then` returns, so
//! a `set` in the future would otherwise still be staged when `then`
//! reads it. `spawn_then` records the worlds the future staged into and
//! flushes them before the liveness check, so the order is the one
//! sequential code promises: the future's writes commit (their effects
//! run, and a teardown they cause is seen), then the check, then `then`.
//! Regression: `regression_a_write_made_in_the_future_is_what_the_callback_reads`.
//!
//! # The IO still completes
//!
//! Liveness is checked **after** the future resolves, so the request has
//! already gone out and come back — skipping the callback discards a
//! result, never an in-flight write. This is deliberate and not
//! negotiable: cancelling the future instead would abort saves mid-flight
//! and lose user data (`sdk/client/storage`'s write-through and the sync
//! SDK's uploads are the live examples). If work genuinely must be
//! abandoned on teardown, that is a cancellation token inside the future,
//! not this seam.
//!
//! # Anchoring
//!
//! The liveness token comes from [`ScopeAlive::current`] — the same
//! mechanism that guards every author callback crossing the backend seam,
//! so there is one teardown flag in the framework rather than two. Which
//! scope it binds to depends on where the spawn happens, and BOTH cases
//! matter:
//!
//! - **Spawned during a build** (component body, mount walk, any
//!   `collect_owned` region): anchors to the subtree being built, via
//!   `on_owned_drop`. Deliberately not `on_scope_drop`, which degrades to
//!   `on_cleanup` inside a running effect and would flip on that effect's
//!   next re-run, killing tasks belonging to a still-mounted subtree (the
//!   keyed-list case `callbacks_survive_a_keyed_reconcile` pins).
//! - **Spawned from an event handler** (`on_press`, `on_change`, …):
//!   inherits the *handler's own* token. This is the load-bearing case and
//!   the one that is easy to get wrong. A handler runs long after the
//!   build, invoked by the backend as a bare `Rc<dyn Fn()>` with no
//!   ownership collector and outside `World::enter` — so asking for a
//!   fresh anchor there yields a token bound to nothing, permanently
//!   `true`, guarding nothing at all. `ScopeAlive`'s wrappers publish
//!   their token for the duration of the call precisely so a spawn reached
//!   from inside one binds to the node that mounted the handler.
//!   Regression: `handler_spawned_task_dies_with_its_node`.
//! - **Spawned from an effect body** (the standard data-loading shape: an
//!   effect reads a reload counter and fetches): anchors to that effect's
//!   own slot, which its owning `Owned` frees on teardown. The effect's
//!   FIRST run is a build and takes the case above; every RE-RUN is
//!   neither a build (`run_effect` pushes no collector) nor — when the
//!   flush comes from the host's post-dispatch hook — inside any guarded
//!   callback, so before this case existed a re-run's spawn anchored to
//!   nothing at all and its callback ran into a disposed component,
//!   aborting on the first write with `idealyst[stale-signal-handle]`.
//!   Note this is the effect's OWNER's lifetime, not the run's: an
//!   in-flight task survives its own effect re-running, matching "the IO
//!   still completes" below.
//!   Regression: `effect_rerun_spawned_task_dies_with_its_owner`.
//!
//! The build case is checked FIRST, so a handler that realizes a subtree
//! (a navigator push) gives that subtree its own lifetime rather than the
//! button's; between the other two the innermost dynamic scope wins. See
//! `ScopeAlive::current` for the full rung order.
//!
//! # The trap: a handler whose own write tears its node down
//!
//! Handler anchoring guards a task against the row it was pressed on
//! being dismissed. It also means the task dies if the handler's own
//! FIRST write destroys the node that mounted it — which is what a
//! control reporting its own progress does:
//!
//! ```ignore
//! busy.set(true);                    // ← rebuilds the pressable this handler is on
//! spawn_then(save(text), move |r| {
//!     busy.set(false);               // ← never runs
//!     draft.set(String::new());      // ← never runs
//! });
//! ```
//!
//! The app sees nothing: the request goes out, the reply is discarded, the
//! spinner spins forever, and the user files the same thing twice. A debug
//! build logs one warning per call site that drops a result this way
//! ([`crate::dropped_work`]); release builds stay silent. There
//! is no spelling of that UI which avoids the collision — a `switch`
//! keyed on the busy flag tears down the branch, and a live
//! `disabled`/`loading` prop rebuilds the pressable in place.
//!
//! **The remedy is to anchor the spawn to the scope the author means by
//! "while this screen is open" — the enclosing component.** Take the
//! token in the component body, where `current()` sees the component's
//! own ownership scope, and name it at the spawn with [`spawn_then_in`]:
//!
//! ```ignore
//! let alive = ScopeAlive::current();       // the component's scope
//! let on_press = Rc::new(move || {
//!     busy.set(true);
//!     spawn_then_in(&alive, save(text), move |r| { busy.set(false); … });
//! });
//! ```
//!
//! The task is then alive across the control's own rebuilds and dead
//! when the component actually unmounts. Wrapping the whole handler is
//! the equivalent spelling when it spawns more than once —
//! `alive.wrap0(handler)` gates the call on that scope AND publishes its
//! token for the duration, so every plain `spawn_then` reached from
//! inside inherits it. `idea-ui`'s `Button` wraps its `on_click` this way,
//! which is why the busy-button shape works there
//! (`idea-ui/tests/loading_button_spawn.rs`); a control built out of
//! primitives has to do it itself. The `spawn-then-handler-anchor` lint
//! flags the unanchored shape: a handler that writes a component signal
//! and then calls a bare `spawn_then`.
//!
//! Regression: `handler_spawn_reanchored_to_the_component_survives_its_own_rebuild`,
//! `spawn_then_in_survives_the_handler_s_own_rebuild`,
//! `spawn_then_in_dies_with_the_scope_it_names` (and the negative,
//! `handler_spawned_task_dies_with_its_node`, which pins the default that
//! makes the re-anchor necessary).
//!
//! # A press that closes its own overlay
//!
//! The same collision, one level out: a dialog's "Hand in" that closes the
//! dialog, a menu row that closes the menu. The control and everything
//! around it go with the overlay, so no re-anchor inside the overlay can
//! save the reply. An overlay component calls
//! [`mark_overlay`](crate::callback_guard::mark_overlay) in its body
//! (idea-ui's `Modal`, `Menu` and `Popover` do), and then:
//!
//! - when an `if` / `match` or a `presence` removes the overlay, a reply
//!   owed to a control that went with it still runs, as long as whatever
//!   opened the overlay is mounted when the reply lands;
//! - the removed scopes' signals stay allocated until that reply has run
//!   (`runtime_world::retain_teardown`), so a reply that writes the
//!   overlay's own state — an error line on a dialog the reader closed —
//!   writes harmlessly and unseen instead of aborting on a freed slot;
//! - when the opener has gone too, or the overlay left some other way (its
//!   screen popped, its parent dropped), the reply is dropped as above.
//!
//! Regression: idea-ui's `tests/overlay_press_spawn.rs`, and
//! `examples/spawn-anchor-repro` to watch it.
//!
//! Outside any world the token is permanently live, so a task spawned from
//! a test or a boot path still applies its result.
//!
//! # `spawn_scoped`: the read-side sibling, for loops and streams
//!
//! [`spawn_scoped`] runs a future while the spawning scope lives and
//! **drops it** when that scope ends (or when [`ScopedTask::abort`] is
//! called). It is for work that has nothing to finish and must stop with
//! its screen: a raw `EventSource` / `WebSocket` read loop, a long poll, a
//! polling loop with a sleep. Dropping the future closes what it owns (a
//! `net` request aborts, an `EventSource` / `WebSocket` closes on drop).
//!
//! Because the future is never polled again once its scope has ended, it
//! may read and write that scope's signals after an `.await`, which
//! `spawn_then` and `spawn_detached` forbid: it can never resume into
//! freed state. The `signal-across-await` lint does not scan it.
//!
//! It anchors like `spawn_then` (build, handler), with one deliberate
//! difference: spawned from an effect body it ends at that effect's next
//! re-run, because a loop keyed on what the effect read is replaced by the
//! new run's loop (the rule `resource` follows). See
//! `ScopeAlive::for_scoped_task`.
//! Each poll runs with the scope published, so a `spawn_then` /
//! `spawn_scoped` started inside the loop anchors to the same scope.
//!
//! Never use it for a save: a write cut off at teardown loses data. That is
//! `spawn_then` (above) or a `mutation`.
//!
//! Regression: `regression_spawn_scoped_drops_its_future_when_the_scope_ends`,
//! `spawn_scoped_from_a_handler_dies_with_its_node`,
//! `spawn_scoped_from_an_effect_ends_at_the_effect_s_rerun`,
//! `spawn_scoped_abort_drops_the_future`.

use std::future::Future;

use runtime_shared::driver::spawn_detached;

use crate::callback_guard::ScopeAlive;

/// Run `task` detached, then apply `then` to its output **inside a turn**
/// — unless the spawning scope was torn down while the task was in
/// flight, in which case `then` never runs.
///
/// Put every signal read and write in `then`; keep `task` to IO. See the
/// module docs for the guarantee and why the future is not cancelled.
///
/// ```ignore
/// spawn_then(
///     async move { save_report(id).await },
///     move |saved| {
///         nav.push(Route::Report(saved.id));
///         busy.set(false);
///     },
/// );
/// ```
///
/// A debug build warns, once per call site, when the result is dropped —
/// see [`crate::dropped_work`].
#[track_caller]
pub fn spawn_then<T, F, A>(task: F, then: A)
where
    T: 'static,
    F: Future<Output = T> + 'static,
    A: FnOnce(T) + 'static,
{
    // Taken HERE, in the caller's scope — not inside the async block,
    // where there is no ambient scope to anchor to.
    spawn_guarded(&ScopeAlive::current(), task, then, Some(std::panic::Location::caller()));
}

/// [`spawn_then`] with an explicit lifetime: `then` runs only while
/// `alive`'s scope is still up, instead of the scope ambient at the call.
///
/// The ambient scope is wrong in exactly one common place — an event
/// handler whose own first write rebuilds the control it is mounted on
/// (a `busy` flag driving the button's `loading`). There `spawn_then`
/// binds to that control and drops the result. Take the component's
/// token in its body and pass it here:
///
/// ```ignore
/// let alive = ScopeAlive::current();      // in the component body
/// let save = Rc::new(move || {
///     busy.set(true);                      // rebuilds the button
///     spawn_then_in(&alive, save_report(id), move |_| busy.set(false));
/// });
/// ```
///
/// See the module docs ("The trap") for why the ambient default is the
/// node and not the component.
pub fn spawn_then_in<T, F, A>(alive: &ScopeAlive, task: F, then: A)
where
    T: 'static,
    F: Future<Output = T> + 'static,
    A: FnOnce(T) + 'static,
{
    // No warning on a drop: naming the scope makes dying with it the intent.
    spawn_guarded(alive, task, then, None);
}

/// The shared body. `warn_at` is the `spawn_then` call site, warned about
/// when the implicit scope ends first.
fn spawn_guarded<T, F, A>(
    alive: &ScopeAlive,
    task: F,
    then: A,
    warn_at: Option<&'static std::panic::Location<'static>>,
) where
    T: 'static,
    F: Future<Output = T> + 'static,
    A: FnOnce(T) + 'static,
{
    let alive = alive.clone();
    // Owed from now until `then` has run or been dropped: if the scope
    // ends inside an overlay meanwhile, its signals are kept for `then`.
    let owed = alive.owe_reply();
    spawn_detached(async move {
        // Record every poll of the task, then commit what it staged before
        // `then` runs: a write the future made must be what `then` reads,
        // as in sequential code. Without this the write sits staged until
        // the host's post-poll flush, and `then` (same poll) reads the old
        // value. Committing first also means a teardown that write causes
        // is seen by the liveness check below.
        let mut task = std::pin::pin!(task);
        let mut written = runtime_world::StagedWorlds::default();
        let value = std::future::poll_fn(|cx| {
            let (poll, worlds) = runtime_world::record_staged(|| task.as_mut().poll(cx));
            written.merge(worlds);
            poll
        })
        .await;
        written.commit();
        if owed.may_run() {
            // Publish the token for the callback's duration, so a task
            // chained from inside `then` inherits this same lifetime
            // rather than anchoring to nothing (nothing is being built
            // here, and no guarded callback is on the stack).
            // idealyst-lint-disable-next-line signal-across-await -- this IS the guard: `alive.get()` above, no await between it and the call
            alive.clone().run_within(|| then(value));
        } else if let Some(at) = warn_at {
            // Dead scope: `then` drops unrun, releasing its captures.
            crate::dropped_work::spawn_then_dropped(at);
        }
    });
}

/// Handle to a [`spawn_scoped`] task. Dropping the handle does nothing (the
/// task keeps running until its scope ends); [`abort`](Self::abort) stops it
/// early. Cheap to clone.
#[derive(Clone)]
pub struct ScopedTask {
    stop: cancel::CancelHandle,
}

impl ScopedTask {
    /// Drop the task's future now (at its task's next poll, which the
    /// abort wakes). Idempotent.
    pub fn abort(&self) {
        self.stop.cancel();
    }

    /// Whether the task was aborted or its scope ended.
    pub fn is_stopped(&self) -> bool {
        self.stop.is_cancelled()
    }
}

impl std::fmt::Debug for ScopedTask {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScopedTask").field("stopped", &self.is_stopped()).finish()
    }
}

/// Run `task` while the spawning scope lives, and **drop it** when that
/// scope ends: for a read loop, a stream, a long poll or a polling task.
/// The future may touch the scope's signals after an `.await`, because it
/// is never polled again once the scope has ended. Its output is dropped.
///
/// ```ignore
/// spawn_scoped(async move {
///     let mut events = EventSource::connect(&url).await?;
///     while let Some(msg) = events.recv().await {
///         feed.update(|f| f.push(msg?));
///     }
///     Ok::<_, net::Error>(())
/// });
/// ```
///
/// Never for a save (see the module docs): a write in flight is cut off.
pub fn spawn_scoped<T, F>(task: F) -> ScopedTask
where
    T: 'static,
    F: Future<Output = T> + 'static,
{
    let (stop, stopped) = cancel::cancel_token();
    let on_end = stop.clone();
    // Taken HERE, in the caller's scope, like `spawn_then`'s token.
    let alive = ScopeAlive::for_scoped_task(Box::new(move || on_end.cancel()));
    spawn_detached(async move {
        let mut task = std::pin::pin!(task);
        let mut stopped = std::pin::pin!(stopped.cancelled());
        std::future::poll_fn(|cx| {
            // The scope check comes first on every poll, so the task is
            // never resumed after its scope ended, even when that scope has
            // no end event to fire `stopped` (an effect-anchored token).
            if stopped.as_mut().poll(cx).is_ready() || !alive.get() {
                return std::task::Poll::Ready(());
            }
            alive.run_within(|| task.as_mut().poll(cx)).map(drop)
        })
        .await;
        // `task` drops here, closing whatever it owns.
    });
    ScopedTask { stop }
}
