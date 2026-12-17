//! `spawn_then` — the scope-safe imperative spawn.
//!
//! Own integration test (own process) because it installs a buffering
//! test executor through the global first-install-wins
//! `runtime_shared::driver::install_async_executor` slot — the same
//! isolation rationale as `tests/async_reactive.rs` and
//! `tests/scoped_scheduling.rs`.
//!
//! What these pin, and why the mid-life teardown matters: the bug is a
//! continuation resuming into a scope that died WHILE the world stayed
//! alive (a route change, a host rebuild, a `switch` re-key). Tearing the
//! whole world down instead does not reproduce it — everything goes at
//! once and the write short-circuits for unrelated reasons. So every test
//! here mounts behind a structural hole and collapses only that hole.

use std::cell::RefCell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use host_mock::Harness;
use runtime_shared::driver::{install_async_executor, AsyncExecutor};
use runtime_vocabulary::builders::view;
use runtime_vocabulary::callback_guard::ScopeAlive;
use runtime_vocabulary::scoped_spawn::{spawn_scoped, spawn_then, spawn_then_in};
use runtime_world::{signal, Signal};

// ---------------------------------------------------------------------
// Test executor — buffering, thread-local, manually pumped.
// ---------------------------------------------------------------------

thread_local! {
    static TASKS: RefCell<Vec<Pin<Box<dyn Future<Output = ()> + 'static>>>> =
        const { RefCell::new(Vec::new()) };
}

struct TestExecutor;
// SAFETY: zero-sized; all live state is thread-local (each test thread
// pumps only its own queue) — the precedent in tests/async_reactive.rs.
unsafe impl Send for TestExecutor {}
unsafe impl Sync for TestExecutor {}

impl AsyncExecutor for TestExecutor {
    fn spawn(&self, future: Pin<Box<dyn Future<Output = ()> + 'static>>) {
        TASKS.with(|t| t.borrow_mut().push(future));
    }
}

fn ensure_executor() {
    install_async_executor(Box::new(TestExecutor));
}

/// Poll every queued future once. Completed futures drop; pending ones
/// are retained.
fn pump() {
    let mut tasks = TASKS.with(|t| std::mem::take(&mut *t.borrow_mut()));
    let waker = std::task::Waker::noop();
    let mut cx = Context::from_waker(waker);
    tasks.retain_mut(|f| f.as_mut().poll(&mut cx).is_pending());
    TASKS.with(|t| {
        let mut q = t.borrow_mut();
        tasks.append(&mut q);
        *q = tasks;
    });
}

/// A future the test completes by hand, so "in flight" is a real state.
#[derive(Clone)]
struct Gate(Rc<RefCell<bool>>);
impl Gate {
    fn new() -> Self {
        Gate(Rc::new(RefCell::new(false)))
    }
    fn complete(&self) {
        *self.0.borrow_mut() = true;
    }
}
impl Future for Gate {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if *self.0.borrow() { Poll::Ready(()) } else { Poll::Pending }
    }
}

// ---------------------------------------------------------------------
// Harness — a screen behind a structural hole.
// ---------------------------------------------------------------------

struct Screen {
    _realized: runtime_scene::Realized<host_mock::Node>,
    /// Collapsing the hole unmounts the screen; the world survives.
    shown: Signal<bool>,
    /// A signal owned by the SCREEN's scope — freed on unmount.
    scoped: Rc<RefCell<Option<Signal<i32>>>>,
}

/// Mount a screen owning one signal, and run `on_build` inside its scope
/// so a `spawn_then` registered there anchors to the screen.
fn mount_screen(h: &Harness, on_build: impl Fn(Signal<i32>) + 'static) -> Screen {
    let hole: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let scoped: Rc<RefCell<Option<Signal<i32>>>> = Rc::new(RefCell::new(None));
    let hole_b = hole.clone();
    let scoped_b = scoped.clone();
    let realized = h.mount(h.world.enter(|| {
        let shown = signal(true);
        *hole_b.borrow_mut() = Some(shown);
        view()
            .child(move || {
                if shown.get() {
                    let s = signal(0i32);
                    *scoped_b.borrow_mut() = Some(s);
                    on_build(s);
                    view().build()
                } else {
                    view().build()
                }
            })
            .build()
    }));
    let shown = hole.borrow().expect("hole built");
    Screen { _realized: realized, shown, scoped }
}

// ---------------------------------------------------------------------

#[test]
fn callback_applies_its_writes_while_the_scope_is_alive() {
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let screen = mount_screen(&h, move |scoped| {
        let g = g.clone();
        spawn_then(
            async move {
                g.await;
                7i32
            },
            move |v| scoped.set(v),
        );
    });
    h.world.flush();
    let scoped = screen.scoped.borrow().expect("mounted");

    pump(); // in flight
    assert_eq!(scoped.get(), 0, "nothing applied until the IO resolves");

    gate.complete();
    pump();
    h.world.flush();
    assert_eq!(scoped.get(), 7, "the callback ran and its write committed");
}

#[test]
fn regression_a_write_made_in_the_future_is_what_the_callback_reads() {
    // CrewForge's kiosk: the future loaded a board and `set` it, and the
    // callback `peek`ed it to match a worker — and got the old `None`,
    // because the write was still staged (the host flushes after the
    // poll, and the callback runs inside that same poll).
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let seen: Rc<RefCell<Option<i32>>> = Rc::new(RefCell::new(None));
    let seen_c = seen.clone();
    let _screen = mount_screen(&h, move |scoped| {
        let g = g.clone();
        let seen = seen_c.clone();
        spawn_then(
            async move {
                g.await;
                scoped.set(5);
            },
            move |()| *seen.borrow_mut() = Some(scoped.peek()),
        );
    });
    h.world.flush();

    gate.complete();
    pump(); // no host flush between the future's write and the callback
    assert_eq!(*seen.borrow(), Some(5), "the callback reads the future's write");
}

#[test]
fn a_teardown_caused_by_the_future_s_own_write_skips_the_callback() {
    // Committing the future's writes before the liveness check means a
    // write that closes the screen is seen by the check: the callback
    // never runs into the scope it just tore down.
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let hole: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let hole_c = hole.clone();
    let ran: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let ran_c = ran.clone();
    let screen = mount_screen(&h, move |scoped| {
        let g = g.clone();
        let hole = hole_c.clone();
        let ran = ran_c.clone();
        spawn_then(
            async move {
                g.await;
                let shown = hole.borrow().expect("hole published");
                shown.set(false); // the IO's result closes the screen
            },
            move |()| {
                *ran.borrow_mut() = true;
                scoped.set(1); // would abort: the slot is freed
            },
        );
    });
    *hole.borrow_mut() = Some(screen.shown);
    h.world.flush();

    gate.complete();
    pump();
    assert!(!*ran.borrow(), "the callback must not run into the scope its future closed");
}

#[test]
fn regression_callback_is_skipped_when_the_scope_died_during_the_io() {
    // Under a raw `spawn_detached` the tail writes a
    // freed slot and the app aborts with `stale-signal-handle`.
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let ran: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let ran_c = ran.clone();
    let screen = mount_screen(&h, move |scoped| {
        let g = g.clone();
        let ran = ran_c.clone();
        spawn_then(
            async move {
                g.await;
                7i32
            },
            move |v| {
                *ran.borrow_mut() = true;
                scoped.set(v); // would abort if this ran
            },
        );
    });
    h.world.flush();
    pump(); // request in flight

    screen.shown.set(false); // navigate away — screen scope freed
    h.world.flush();

    gate.complete();
    pump(); // continuation resumes into a dead scope
    h.world.flush();

    assert!(!*ran.borrow(), "the callback must not run after its scope was torn down");
}

#[test]
fn the_io_still_completes_when_the_scope_dies() {
    // Liveness is checked AFTER the future resolves, so a save already in
    // flight is never abandoned — only its result is discarded. Cancelling
    // instead would lose user data (storage write-through, sync uploads).
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let io_finished: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let io_c = io_finished.clone();
    let screen = mount_screen(&h, move |scoped| {
        let g = g.clone();
        let io = io_c.clone();
        spawn_then(
            async move {
                g.await;
                *io.borrow_mut() = true; // the "write reached the server"
                1i32
            },
            move |v| scoped.set(v),
        );
    });
    h.world.flush();
    pump();

    screen.shown.set(false);
    h.world.flush();

    gate.complete();
    pump();
    assert!(*io_finished.borrow(), "the in-flight IO must still run to completion");
}

#[test]
fn writes_land_all_or_nothing_across_mixed_ownership() {
    // The atomicity property a per-write guard cannot give: a callback
    // touching BOTH a root-owned signal and a screen-owned one must not
    // apply half of it.
    ensure_executor();
    let h = Harness::new();
    let root = h.world.enter(|| signal(0i32)); // outlives the screen
    let gate = Gate::new();
    let g = gate.clone();
    let screen = mount_screen(&h, move |scoped| {
        let g = g.clone();
        spawn_then(
            async move {
                g.await;
                5i32
            },
            move |v| {
                root.set(v); // would land under a per-write guard…
                scoped.set(v); // …while this one silently vanished
            },
        );
    });
    h.world.flush();
    pump();

    screen.shown.set(false);
    h.world.flush();

    gate.complete();
    pump();
    h.world.flush();

    assert_eq!(root.get(), 0, "no half-applied update: the global write must be skipped too");
}

#[test]
fn reads_inside_the_callback_are_safe() {
    // A stale READ can never be made benign — there is no value to
    // synthesize — so `data.get()` after an await is fatal under every
    // write policy. Inside the callback it is valid by construction.
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let seen: Rc<RefCell<Option<i32>>> = Rc::new(RefCell::new(None));
    let seen_c = seen.clone();
    let screen = mount_screen(&h, move |scoped| {
        let g = g.clone();
        let seen = seen_c.clone();
        spawn_then(
            async move {
                g.await;
            },
            move |()| {
                *seen.borrow_mut() = Some(scoped.get()); // read, not write
            },
        );
    });
    h.world.flush();
    screen.scoped.borrow().expect("mounted").set(3);
    h.world.flush();

    pump();
    gate.complete();
    pump();
    h.world.flush();
    assert_eq!(*seen.borrow(), Some(3), "the callback read live state");
}

#[test]
fn outside_a_world_the_callback_still_runs() {
    // No scope to anchor to means nothing can flip the token, and a
    // backend-less unit test must still see its result applied — the same
    // posture `ScopeAlive::immortal` takes.
    ensure_executor();
    let done: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let d = done.clone();
    spawn_then(async { 1i32 }, move |_| *d.borrow_mut() = true);
    pump();
    assert!(*done.borrow(), "a task spawned outside any world still applies");
}

// ---------------------------------------------------------------------
// Handler-time spawning — the shape the build-time tests above MISS.
// ---------------------------------------------------------------------

/// Mount a pressable whose handler body runs `on_press`. The handler is
/// invoked by the backend later, with no collector on the stack — where a
/// naive `ScopeAlive::current()` would anchor to nothing.
fn mount_button(h: &Harness, on_press: impl Fn(Signal<i32>) + 'static) -> Screen {
    let hole: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let scoped: Rc<RefCell<Option<Signal<i32>>>> = Rc::new(RefCell::new(None));
    let hole_b = hole.clone();
    let scoped_b = scoped.clone();
    let on_press = Rc::new(on_press);
    let realized = h.mount(h.world.enter(|| {
        let shown = signal(true);
        *hole_b.borrow_mut() = Some(shown);
        view()
            .child(move || {
                if shown.get() {
                    let s = signal(0i32);
                    *scoped_b.borrow_mut() = Some(s);
                    let on_press = on_press.clone();
                    view()
                        .children(vec![runtime_vocabulary::builders::pressable(move || {
                            on_press(s)
                        })
                        .build()])
                        .build()
                } else {
                    view().build()
                }
            })
            .build()
    }));
    let shown = hole.borrow().expect("hole built");
    Screen { _realized: realized, shown, scoped }
}

/// The dominant real shape: a save handler spawns, the screen navigates
/// away, the continuation lands after teardown.
///
/// Regression: `ScopeAlive::current()` called at HANDLER time found no
/// ownership collector (handlers run outside `World::enter`, so
/// `on_owned_drop` was inert), handed back a token that could never flip,
/// and `spawn_then` guarded nothing. The build-time tests above all passed
/// throughout, because a build DOES have a collector. Fixed by having each
/// guarded callback publish its own (mount-time, correctly anchored) token
/// as the ambient one while it runs.
#[test]
fn handler_spawned_task_dies_with_its_node() {
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let ran: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let ran_c = ran.clone();

    let screen = mount_button(&h, move |scoped| {
        let g = g.clone();
        let ran = ran_c.clone();
        spawn_then(
            async move {
                g.await;
                7i32
            },
            move |v| {
                *ran.borrow_mut() = true;
                scoped.set(v); // would abort if this ran
            },
        );
    });
    h.world.flush();

    h.press_handler(0)(); // user taps Save
    h.world.flush();
    pump(); // request in flight

    screen.shown.set(false); // navigate away
    h.world.flush();

    gate.complete();
    pump();
    h.world.flush();

    assert!(!*ran.borrow(), "a task spawned from a handler must die with the handler's node");
}

/// The inverse: a handler-spawned task whose node SURVIVES must still
/// apply. Inheriting the handler's token must not make every such task
/// inert — the failure mode a naive "always treat handler tasks as dead"
/// fix would introduce.
#[test]
fn handler_spawned_task_applies_while_its_node_lives() {
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();

    let screen = mount_button(&h, move |scoped| {
        let g = g.clone();
        spawn_then(
            async move {
                g.await;
                7i32
            },
            move |v| scoped.set(v),
        );
    });
    h.world.flush();
    let scoped = screen.scoped.borrow().expect("mounted");

    h.press_handler(0)();
    h.world.flush();
    pump();

    gate.complete();
    pump();
    h.world.flush();
    assert_eq!(scoped.get(), 7, "the node is still mounted — the result must apply");
}

/// The documented way out of the trap the test above pins: a control
/// that rebuilds itself from its own handler's write re-anchors the
/// handler to the scope that OWNS it, so the completion survives.
///
/// The shape is the busy button: press → flip a flag → the flag's
/// structural hole rebuilds the pressable → the IO lands afterwards.
/// Here the flag's hole is the inner `child`, the token is taken in the
/// enclosing build (which stands in for a component body), and the
/// handler is wrapped with `wrap0` so a `spawn_then` reached from
/// inside inherits that outer scope. `idea-ui`'s `Button` does this for
/// its `loading`/`disabled` props; `scoped_spawn`'s module docs point
/// authors of custom controls here.
#[test]
fn handler_spawn_reanchored_to_the_component_survives_its_own_rebuild() {
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let applied: Rc<RefCell<Option<i32>>> = Rc::new(RefCell::new(None));

    // Signals owned by the OUTER scope — the "component" — so the inner
    // rebuild cannot free them.
    let outer_state: Rc<RefCell<Option<Signal<i32>>>> = Rc::new(RefCell::new(None));
    let hole: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));

    let outer_b = outer_state.clone();
    let hole_b = hole.clone();
    let g = gate.clone();
    let applied_b = applied.clone();
    let _realized = h.mount(h.world.enter(|| {
        // The component's own scope: state, plus the token every handler
        // it declares should be anchored to.
        let state = signal(0i32);
        *outer_b.borrow_mut() = Some(state);
        let busy = signal(false);
        *hole_b.borrow_mut() = Some(busy);
        let alive = runtime_vocabulary::callback_guard::ScopeAlive::current();

        // The press: flips `busy` (which rebuilds the arm below, taking
        // the pressable with it) and then spawns.
        let on_press: Rc<dyn Fn()> = alive.wrap0(Rc::new(move || {
            busy.set(true);
            let g = g.clone();
            let applied = applied_b.clone();
            spawn_then(
                async move {
                    g.await;
                    7i32
                },
                move |v| {
                    state.set(v);
                    *applied.borrow_mut() = Some(v);
                },
            );
        }));

        view()
            .child(move || {
                // Reading `busy` makes this a structural hole keyed on it:
                // the flip rebuilds the arm, destroying the pressable that
                // mounted the handler.
                let _ = busy.get();
                let on_press = on_press.clone();
                view()
                    .children(vec![runtime_vocabulary::builders::pressable(move || {
                        on_press()
                    })
                    .build()])
                    .build()
            })
            .build()
    }));
    h.world.flush();

    h.press_handler(0)();
    h.world.flush();
    pump(); // IO in flight; the arm (and the pressable) has been rebuilt

    gate.complete();
    pump();
    h.world.flush();

    assert_eq!(
        *applied.borrow(),
        Some(7),
        "a handler re-anchored to its component must survive the rebuild its own write caused"
    );
    let state = outer_state.borrow().expect("component state");
    assert_eq!(state.get(), 7, "and its writes must land");
}

/// Mount the busy-button shape: a component owning `state` and `busy`,
/// whose pressable sits in an arm keyed on `busy`, so the handler's own
/// `busy.set(true)` destroys the node that mounted it. The handler is
/// NOT wrapped — `spawn` decides how the task is anchored. Returns the
/// component's `state` slot and the outer hole that unmounts the whole
/// component.
fn mount_busy_button(
    h: &Harness,
    spawn: impl Fn(&ScopeAlive, Signal<i32>) + 'static,
) -> (Screen, Rc<RefCell<Option<Signal<i32>>>>) {
    let hole: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let scoped: Rc<RefCell<Option<Signal<i32>>>> = Rc::new(RefCell::new(None));
    let hole_b = hole.clone();
    let scoped_b = scoped.clone();
    let spawn = Rc::new(spawn);
    let realized = h.mount(h.world.enter(|| {
        let shown = signal(true);
        *hole_b.borrow_mut() = Some(shown);
        view()
            .child(move || {
                if !shown.get() {
                    return view().build();
                }
                // The component body: its state, and its own token.
                let state = signal(0i32);
                *scoped_b.borrow_mut() = Some(state);
                let busy = signal(false);
                let alive = ScopeAlive::current();
                let spawn = spawn.clone();
                let on_press: Rc<dyn Fn()> = Rc::new(move || {
                    busy.set(true); // rebuilds the arm below, pressable included
                    spawn(&alive, state);
                });
                view()
                    .child(move || {
                        let _ = busy.get(); // structural hole keyed on `busy`
                        let on_press = on_press.clone();
                        view()
                            .children(vec![runtime_vocabulary::builders::pressable(move || {
                                on_press()
                            })
                            .build()])
                            .build()
                    })
                    .build()
            })
            .build()
    }));
    let shown = hole.borrow().expect("hole built");
    (Screen { _realized: realized, shown, scoped: scoped.clone() }, scoped)
}

/// The trap the `spawn-then-handler-anchor` lint reports, pinned: a bare
/// `spawn_then` in an unwrapped handler whose first write rebuilds its
/// own control binds to that control and silently drops the result.
#[test]
fn unanchored_handler_spawn_is_dropped_by_its_own_rebuild() {
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let ran: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let ran_c = ran.clone();
    let (_screen, _state) = mount_busy_button(&h, move |_alive, state| {
        let g = g.clone();
        let ran = ran_c.clone();
        spawn_then(
            async move {
                g.await;
                7i32
            },
            move |v| {
                *ran.borrow_mut() = true;
                state.set(v);
            },
        );
    });
    h.world.flush();
    h.press_handler(0)();
    h.world.flush();
    pump();
    gate.complete();
    pump();
    h.world.flush();
    assert!(!*ran.borrow(), "the ambient anchor is the rebuilt control, so the result is dropped");
}

/// `spawn_then_in` with the component's token is the one-token fix for
/// the trap above: the task outlives the control's own rebuild.
#[test]
fn spawn_then_in_survives_the_handler_s_own_rebuild() {
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let (_screen, state) = mount_busy_button(&h, move |alive, state| {
        let g = g.clone();
        spawn_then_in(
            alive,
            async move {
                g.await;
                7i32
            },
            move |v| state.set(v),
        );
    });
    h.world.flush();
    h.press_handler(0)();
    h.world.flush();
    pump();
    gate.complete();
    pump();
    h.world.flush();
    let state = state.borrow().expect("component state");
    assert_eq!(state.get(), 7, "the named scope is still alive, so the write lands");
}

/// The explicit token governs in both directions: spawned from OUTSIDE
/// any world (where the ambient token is permanently live), the task
/// still dies with the scope it names.
#[test]
fn spawn_then_in_dies_with_the_scope_it_names() {
    ensure_executor();
    let h = Harness::new();
    let token: Rc<RefCell<Option<ScopeAlive>>> = Rc::new(RefCell::new(None));
    let token_b = token.clone();
    let screen = mount_screen(&h, move |_| {
        *token_b.borrow_mut() = Some(ScopeAlive::current());
    });
    h.world.flush();
    let alive = token.borrow().clone().expect("token taken in the screen body");

    let gate = Gate::new();
    let g = gate.clone();
    let ran: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let ran_c = ran.clone();
    let scoped = screen.scoped.borrow().expect("screen state");
    spawn_then_in(
        &alive,
        async move {
            g.await;
            7i32
        },
        move |v| {
            *ran_c.borrow_mut() = true;
            scoped.set(v); // would abort if this ran
        },
    );
    pump();

    screen.shown.set(false); // the named scope unmounts
    h.world.flush();
    gate.complete();
    pump();
    h.world.flush();
    assert!(!*ran.borrow(), "the callback must follow the named scope, not the ambient one");
}

// ---------------------------------------------------------------------
// Effect-body spawns — the data-loading shape.
// ---------------------------------------------------------------------

/// Mount a screen whose scope owns an effect reading `tick`, and run
/// `on_run` from inside that effect's body on every run. This is the
/// standard reload-counter data-loading shape: `effect!({ let _ =
/// tick.get(); spawn_then(fetch(), move |r| rows.set(r)); })`.
fn mount_effect_screen(
    h: &Harness,
    tick: Signal<i32>,
    on_run: impl Fn(Signal<i32>, i32) + 'static,
) -> Screen {
    let hole: Rc<RefCell<Option<Signal<bool>>>> = Rc::new(RefCell::new(None));
    let scoped: Rc<RefCell<Option<Signal<i32>>>> = Rc::new(RefCell::new(None));
    let hole_b = hole.clone();
    let scoped_b = scoped.clone();
    let on_run = Rc::new(on_run);
    let realized = h.mount(h.world.enter(|| {
        let shown = signal(true);
        *hole_b.borrow_mut() = Some(shown);
        view()
            .child(move || {
                if shown.get() {
                    let s = signal(0i32);
                    *scoped_b.borrow_mut() = Some(s);
                    let on_run = on_run.clone();
                    // Owned by the SCREEN's scope, so unmounting the screen
                    // frees this effect's slot.
                    runtime_world::effect(move || on_run(s, tick.get()));
                    view().build()
                } else {
                    view().build()
                }
            })
            .build()
    }));
    let shown = hole.borrow().expect("hole built");
    Screen { _realized: realized, shown, scoped }
}

/// The reported shape: a reload counter is bumped and the app navigates
/// away in the same window. The effect re-runs during the flush, its
/// `spawn_then` goes out, the screen is disposed, and the response lands
/// into a scope that is gone.
///
/// Regression: an effect RE-RUN is neither a build (`run_effect` pushes no
/// collector) nor — under a host-driven flush — inside any guarded
/// callback, so `ScopeAlive::current()` fell through to a fresh
/// `on_owned_drop` anchor. With no ambient collector that keepalive is
/// WORLD-ROOT-owned, so the token never flipped and `spawn_then` guarded
/// nothing: the callback ran and its first `Signal::set` aborted with
/// `idealyst[stale-signal-handle]`. The effect's FIRST run was always
/// guarded correctly (a build has a collector), which is why this only
/// ever bit reloads.
#[test]
fn effect_rerun_spawned_task_dies_with_its_owner() {
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let ran: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let ran_c = ran.clone();
    let tick = h.world.enter(|| signal(0i32));

    let screen = mount_effect_screen(&h, tick, move |scoped, n| {
        if n == 0 {
            return; // first run is a build — the case under test is the re-run
        }
        let g = g.clone();
        let ran = ran_c.clone();
        spawn_then(
            async move {
                g.await;
                7i32
            },
            move |v| {
                *ran.borrow_mut() = true;
                scoped.set(v); // would abort if this ran
            },
        );
    });
    h.world.flush();

    h.world.enter(|| tick.set(1)); // reload
    h.world.flush(); // the effect re-runs and spawns
    pump(); // request in flight

    screen.shown.set(false); // navigate away — the screen's scope is freed
    h.world.flush();

    gate.complete();
    pump(); // the response lands into a disposed scope
    h.world.flush();

    assert!(
        !*ran.borrow(),
        "a task spawned from an effect RE-RUN must die with the scope that \
         owns the effect",
    );
}

/// The inverse, and the reason the anchor is the effect's SLOT rather than
/// `on_cleanup`: an in-flight task must survive both its own effect
/// re-running and the ordinary case where nothing is torn down at all.
/// Anchoring via `on_cleanup` (what the scheduling helpers use for timers)
/// would silently drop the result of every superseded fetch.
#[test]
fn effect_rerun_spawned_task_applies_while_its_owner_lives() {
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let tick = h.world.enter(|| signal(0i32));

    let screen = mount_effect_screen(&h, tick, move |scoped, n| {
        if n != 1 {
            return; // exactly one task, issued by the first re-run
        }
        let g = g.clone();
        spawn_then(
            async move {
                g.await;
                7i32
            },
            move |v| scoped.set(v),
        );
    });
    h.world.flush();
    let scoped = screen.scoped.borrow().expect("mounted");

    h.world.enter(|| tick.set(1));
    h.world.flush();
    pump(); // in flight

    h.world.enter(|| tick.set(2)); // the same effect re-runs underneath it
    h.world.flush();

    gate.complete();
    pump();
    h.world.flush();

    assert_eq!(
        scoped.get(),
        7,
        "the screen is still mounted — a re-run of the spawning effect must \
         not cancel a request that already went out",
    );
}

// ---------------------------------------------------------------------
// Debug-build warnings for dropped work (`runtime_vocabulary::dropped_work`).
//
// Regression (Idea Chat): both drops below were silent — a join call whose
// button a live event rebuilt never started, and a reconnect retry
// scheduled from a `spawn_then` callback never fired, with nothing logged.
// ---------------------------------------------------------------------

#[cfg(debug_assertions)]
#[test]
fn regression_a_dropped_spawn_then_result_warns_once_naming_its_call_site() {
    use runtime_vocabulary::dropped_work::take_emitted_for_test;
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let line_slot = Rc::new(std::cell::Cell::new(0u32));
    let line_b = line_slot.clone();
    let screen = mount_screen(&h, move |scoped| {
        let g = g.clone();
        // Two spawns from ONE call site (a loop): one warning, not two.
        for _ in 0..2 {
            let g = g.clone();
            line_b.set(line!() + 1);
            spawn_then(async move { g.await; 1i32 }, move |v| scoped.set(v));
        }
    });
    h.world.flush();
    pump();
    let _ = take_emitted_for_test();

    screen.shown.set(false);
    h.world.flush();
    gate.complete();
    pump();

    let warnings = take_emitted_for_test();
    assert_eq!(warnings.len(), 1, "one warning per call site: {warnings:?}");
    let w = &warnings[0];
    assert!(w.contains(&format!("scoped_spawn.rs:{}", line_slot.get())), "names the call site: {w}");
    assert!(w.contains("spawn_then_in"), "points at the anchored alternative: {w}");
}

#[cfg(debug_assertions)]
#[test]
fn spawn_then_in_dying_with_the_scope_it_names_is_silent() {
    use runtime_vocabulary::dropped_work::take_emitted_for_test;
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let screen = mount_screen(&h, move |scoped| {
        let alive = ScopeAlive::current();
        let g = g.clone();
        spawn_then_in(&alive, async move { g.await; 1i32 }, move |v| scoped.set(v));
    });
    h.world.flush();
    pump();
    screen.shown.set(false);
    h.world.flush();
    gate.complete();
    pump();
    assert!(take_emitted_for_test().is_empty(), "naming the scope makes the drop the intent");
}

#[cfg(debug_assertions)]
#[test]
fn regression_after_ms_scoped_inside_a_spawn_then_callback_warns() {
    use runtime_vocabulary::dropped_work::take_emitted_for_test;
    ensure_executor();
    let h = Harness::new();
    let gate = Gate::new();
    let g = gate.clone();
    let _screen = mount_screen(&h, move |_scoped| {
        let g = g.clone();
        spawn_then(async move { g.await }, move |()| {
            // The reconnect-retry shape: no effect, build or scoped timer
            // is running here, so this timer is inert.
            runtime_vocabulary::scoped_scheduling::after_ms_scoped(10, || {});
        });
    });
    h.world.flush();
    pump();
    let _ = take_emitted_for_test();
    gate.complete();
    pump();
    let warnings = take_emitted_for_test();
    assert!(
        warnings.iter().any(|w| w.contains("after_ms_scoped at") && w.contains("after_ms_detached")),
        "an inert scoped timer must say so and name the alternative: {warnings:?}",
    );
}

// ---------------------------------------------------------------------
// spawn_scoped — dropped when its scope ends
// ---------------------------------------------------------------------

/// A loop that never finishes on its own: each poll writes the scope's
/// signal (what a stream read loop does after each `.await`), and its drop
/// is recorded.
struct Loop {
    scoped: Signal<i32>,
    dropped: Rc<RefCell<bool>>,
}
impl Future for Loop {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        // A write after the await point: aborts if the scope were freed.
        self.scoped.update(|n| n + 1);
        Poll::Pending
    }
}
impl Drop for Loop {
    fn drop(&mut self) {
        *self.dropped.borrow_mut() = true;
    }
}

/// Spawned during a build: the screen unmounting drops the loop, and it is
/// never polled again (its write after an await would abort otherwise).
#[test]
fn regression_spawn_scoped_drops_its_future_when_the_scope_ends() {
    ensure_executor();
    let h = Harness::new();
    let dropped = Rc::new(RefCell::new(false));
    let d = dropped.clone();
    let screen = mount_screen(&h, move |scoped| {
        spawn_scoped(Loop { scoped, dropped: d.clone() });
    });
    h.world.flush();
    pump();
    pump();
    h.world.flush();
    let scoped = screen.scoped.borrow().expect("built");
    assert!(h.world.enter(|| scoped.get()) >= 2, "the loop runs while the screen lives");

    screen.shown.set(false);
    h.world.flush();
    pump(); // would write a freed slot if it were polled
    assert!(*dropped.borrow(), "unmount dropped the loop");
}

/// Spawned from a handler: dies with the handler's node, like `spawn_then`.
#[test]
fn spawn_scoped_from_a_handler_dies_with_its_node() {
    ensure_executor();
    let h = Harness::new();
    let dropped = Rc::new(RefCell::new(false));
    let d = dropped.clone();
    let screen = mount_button(&h, move |scoped| {
        spawn_scoped(Loop { scoped, dropped: d.clone() });
    });
    h.world.flush();
    h.press_handler(0)();
    h.world.flush();
    pump();
    assert!(!*dropped.borrow());

    screen.shown.set(false);
    h.world.flush();
    pump();
    assert!(*dropped.borrow(), "the loop died with the pressed node");
}

/// Spawned from an effect body: the effect's re-run ends the old loop (the
/// new run starts its replacement), unlike `spawn_then`, whose IO finishes.
#[test]
fn spawn_scoped_from_an_effect_ends_at_the_effect_s_rerun() {
    ensure_executor();
    let h = Harness::new();
    let tick = h.world.enter(|| signal(0i32));
    let drops: Rc<RefCell<Vec<Rc<RefCell<bool>>>>> = Rc::new(RefCell::new(Vec::new()));
    let d = drops.clone();
    let screen = mount_effect_screen(&h, tick, move |scoped, _n| {
        let dropped = Rc::new(RefCell::new(false));
        d.borrow_mut().push(dropped.clone());
        spawn_scoped(Loop { scoped, dropped });
    });
    h.world.flush();
    pump();

    h.world.enter(|| tick.set(1));
    h.world.flush();
    pump();
    assert!(*drops.borrow()[0].borrow(), "the re-run ended the first loop");
    assert!(!*drops.borrow()[1].borrow(), "the new run's loop is running");

    screen.shown.set(false);
    h.world.flush();
    pump();
    assert!(*drops.borrow()[1].borrow(), "unmount ended the second");
}

/// `abort()` drops the loop early; dropping the handle does not.
#[test]
fn spawn_scoped_abort_drops_the_future() {
    ensure_executor();
    let h = Harness::new();
    let dropped = Rc::new(RefCell::new(false));
    let d = dropped.clone();
    let task: Rc<RefCell<Option<runtime_vocabulary::scoped_spawn::ScopedTask>>> = Rc::default();
    let t = task.clone();
    let _screen = mount_screen(&h, move |scoped| {
        *t.borrow_mut() = Some(spawn_scoped(Loop { scoped, dropped: d.clone() }));
    });
    h.world.flush();
    pump();
    let handle = task.borrow_mut().take().expect("spawned");
    let clone = handle.clone();
    drop(handle);
    pump();
    assert!(!*dropped.borrow(), "dropping the handle leaves the task running");
    clone.abort();
    assert!(clone.is_stopped());
    pump();
    assert!(*dropped.borrow());
}
