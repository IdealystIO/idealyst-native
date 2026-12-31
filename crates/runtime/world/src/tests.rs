//! The kernel's semantics suite: signals/effects on worlds + Copy handles,
//! derivation-class flush (diamond glitch-freedom), multi-world routing,
//! generational staleness, ownership collectors, and the guarded-set
//! decomposition (set / set_always / touch / set_untracked).
//!
//! Notes:
//! - Effect handles are `Copy` and non-owning; every "drop the guard" test
//!   holds the effect in an `Owned` from `collect_owned` and drops that.
//! - Arena signals die with their world: writes to a dead world are silent
//!   no-ops while reads panic (`reads_from_a_dead_world_panic`).
//! - The "scene-lifecycle analogues" section hand-rolls the scene's
//!   Dyn/Keyed driver shapes on `collect_owned` to pin their lifecycle
//!   semantics at the kernel level; the scene-layer tests themselves live
//!   in `runtime-scene/src/tests.rs`.

use super::*;
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};

fn counter() -> Rc<Cell<usize>> {
    Rc::new(Cell::new(0))
}

fn bump(c: &Rc<Cell<usize>>) {
    c.set(c.get() + 1);
}

/// An effect (root-owned by `world`) that reads `sig` and counts its runs.
fn watch<T: PartialEq + Clone + 'static>(world: &World, sig: Signal<T>) -> Rc<Cell<usize>> {
    let runs = counter();
    let r = Rc::clone(&runs);
    world.enter(|| {
        effect(move || {
            let _ = sig.get();
            bump(&r);
        })
    });
    runs
}

// ============================================================================
// Signals: staged writes, batch commits
// ============================================================================

#[test]
fn set_stages_until_flush() {
    let world = World::new();
    let s = world.enter(|| signal(1));
    s.set(2);
    assert_eq!(s.get(), 1, "writes stay staged until the batch boundary");
    world.flush();
    assert_eq!(s.get(), 2);
}

#[test]
fn writes_collapse_into_one_commit() {
    let world = World::new();
    let s = world.enter(|| signal(0));
    let runs = watch(&world, s);
    assert_eq!(runs.get(), 1, "effects run once at creation");
    s.set(1);
    s.set(2);
    world.flush();
    assert_eq!(s.get(), 2, "last write wins");
    assert_eq!(runs.get(), 2, "N sets in one batch notify once");
}

#[test]
fn redundant_writes_are_net_noops() {
    let world = World::new();
    let s = world.enter(|| signal(5));
    let runs = watch(&world, s);
    s.set(9);
    s.set(5); // back to the committed value
    world.flush();
    assert_eq!(runs.get(), 1, "a set that lands on the committed value notifies nobody");
}

#[test]
fn update_composes_on_the_staged_value() {
    let world = World::new();
    let s = world.enter(|| signal(0));
    s.update(|n| n + 1);
    s.update(|n| n + 1);
    world.flush();
    assert_eq!(s.get(), 2, "two updates in one batch must not lose an increment");

    s.set(10);
    s.update(|n| n + 1); // composes on the staged 10, not the committed 2
    world.flush();
    assert_eq!(s.get(), 11);
}

#[test]
fn capability_halves_share_the_signal() {
    let world = World::new();
    let (read, write) = world.enter(|| signal(0).split());
    write.update(|n| n + 1);
    write.update(|n| n + 1);
    world.flush();
    assert_eq!(read.get(), 2);
    write.set(7);
    world.flush();
    assert_eq!((read.get(), read.peek()), (7, 7));
}

#[test]
fn writes_to_a_dead_world_are_noops() {
    let world = World::new();
    let s = world.enter(|| signal(1));
    drop(world);
    // Every write shape must be a silent no-op — nothing can ever commit
    // without a world (in-flight async writes racing a teardown are
    // expected). The read side is covered by
    // `reads_from_a_dead_world_panic`.
    s.set(2);
    s.set_always(3);
    s.set_untracked(4);
    s.touch();
    s.update(|n| n + 1);
}

#[test]
#[should_panic(expected = "idealyst[dead-world-read]")]
fn reads_from_a_dead_world_panic() {
    let world = World::new();
    let s = world.enter(|| signal(1));
    drop(world);
    let _ = s.get();
}

// ============================================================================
// Effects: exact tracking, dedup, ownership
// ============================================================================

#[test]
fn dependencies_recollect_each_run() {
    let world = World::new();
    let runs = counter();
    let (cond, a, b) = world.enter(|| {
        let cond = signal(true);
        let a = signal(0);
        let b = signal(0);
        let runs = Rc::clone(&runs);
        effect(move || {
            if cond.get() {
                a.get();
            } else {
                b.get();
            }
            bump(&runs);
        });
        (cond, a, b)
    });
    assert_eq!(runs.get(), 1);

    b.set(5);
    world.flush();
    assert_eq!(runs.get(), 1, "the untaken branch's signal is not a dependency");

    a.set(5);
    world.flush();
    assert_eq!(runs.get(), 2);

    cond.set(false);
    world.flush();
    assert_eq!(runs.get(), 3);

    a.set(9);
    world.flush();
    assert_eq!(runs.get(), 3, "a was dropped from the deps when the branch flipped");

    b.set(9);
    world.flush();
    assert_eq!(runs.get(), 4);
}

#[test]
fn an_effect_runs_once_per_flush_even_with_two_changed_deps() {
    let world = World::new();
    let runs = counter();
    let (x, y) = world.enter(|| {
        let x = signal(0);
        let y = signal(0);
        let runs = Rc::clone(&runs);
        effect(move || {
            x.get();
            y.get();
            bump(&runs);
        });
        (x, y)
    });
    x.set(1);
    y.set(1);
    world.flush();
    assert_eq!(runs.get(), 2, "one run sees the whole round's snapshot");
}

#[test]
fn dropping_the_owned_scope_retires_the_effect() {
    // Handles are Copy and non-owning, so lifecycle rides on the Owned
    // collector.
    let world = World::new();
    let runs = counter();
    let s = world.enter(|| signal(0));
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            let runs = Rc::clone(&runs);
            effect(move || {
                s.get();
                bump(&runs);
            });
        })
    });
    drop(owned);
    s.set(1);
    world.flush();
    assert_eq!(runs.get(), 1, "a dropped effect stops being notified");
}

#[test]
fn peek_never_subscribes() {
    let world = World::new();
    let runs = counter();
    let s = world.enter(|| {
        let s = signal(0);
        let runs = Rc::clone(&runs);
        effect(move || {
            s.peek();
            bump(&runs);
        });
        s
    });
    s.set(1);
    world.flush();
    assert_eq!(runs.get(), 1);
}

#[test]
fn untrack_suspends_and_restores_tracking() {
    let world = World::new();
    let runs = counter();
    let (a, b) = world.enter(|| {
        let a = signal(0);
        let b = signal(0);
        let runs = Rc::clone(&runs);
        effect(move || {
            untrack(|| a.get());
            b.get(); // tracking must be restored after untrack
            bump(&runs);
        });
        (a, b)
    });
    a.set(1);
    world.flush();
    assert_eq!(runs.get(), 1, "untracked read is not a dependency");
    b.set(1);
    world.flush();
    assert_eq!(runs.get(), 2, "tracking resumed after the untrack scope");
}

#[test]
fn effect_writes_settle_within_one_flush() {
    let world = World::new();
    let seen = Rc::new(Cell::new(0));
    let (a, b) = world.enter(|| {
        let a = signal(1);
        let b = signal(0);
        effect(move || b.set(a.get() * 2));
        let seen = Rc::clone(&seen);
        effect(move || seen.set(b.get()));
        (a, b)
    });
    assert_eq!(seen.get(), 0, "e1's write is staged, not visible at creation");
    world.flush();
    assert_eq!((b.get(), seen.get()), (2, 2));
    a.set(5);
    world.flush();
    assert_eq!((b.get(), seen.get()), (10, 10), "chained rounds settle in one flush call");
}

#[test]
#[should_panic(expected = "did not settle")]
fn cyclic_updates_panic_instead_of_hanging() {
    let world = World::new();
    world.enter(|| {
        let a = signal(0);
        let b = signal(0);
        effect(move || a.set(b.get() + 1));
        effect(move || b.set(a.get() + 1));
    });
    world.flush();
}

#[test]
#[should_panic(expected = "outside World::enter")]
fn ambient_api_requires_a_world() {
    let _ = signal(0);
}

/// The panic an app author sees when an event handler creates state
/// (idealyst#35: a `MenuItem`'s `on_select` creating option signals). It
/// names the function that was called and says where the state belongs,
/// rather than only that no world was entered.
fn outside_world_panic(f: impl FnOnce() + std::panic::UnwindSafe) -> String {
    let err = std::panic::catch_unwind(f).expect_err("no world is entered, so this panics");
    err.downcast_ref::<String>().cloned().expect("a formatted panic message")
}

#[test]
fn regression_creating_state_outside_a_build_names_the_call_and_the_fix() {
    for (what, call) in [
        ("signal()", Box::new(|| drop(signal(0))) as Box<dyn FnOnce() + std::panic::UnwindSafe>),
        ("effect()", Box::new(|| drop(effect(|| {})))),
        ("provide()", Box::new(|| provide(1u8))),
        ("inject()", Box::new(|| drop(inject::<u8>()))),
    ] {
        let msg = outside_world_panic(call);
        assert!(
            msg.starts_with(&format!("idealyst[created-outside-build] {what} called outside World::enter")),
            "{what}: {msg}"
        );
        assert!(msg.contains("event handler"), "{what}: names the usual cause: {msg}");
        assert!(msg.contains("handle(move ||"), "{what}: names the fix: {msg}");
    }
}

// ============================================================================
// Cleanups: both styles, ordering, drop
// ============================================================================

#[test]
fn on_cleanup_runs_before_rerun_and_on_drop() {
    let world = World::new();
    let cleaned = counter();
    let s = world.enter(|| signal(0));
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            let cleaned = Rc::clone(&cleaned);
            effect(move || {
                s.get();
                let cleaned = Rc::clone(&cleaned);
                on_cleanup(move || bump(&cleaned));
            });
        })
    });
    assert_eq!(cleaned.get(), 0);
    s.set(1);
    world.flush(); // re-run: previous run's cleanup fires first
    assert_eq!(cleaned.get(), 1);
    drop(owned);
    assert_eq!(cleaned.get(), 2);
}

/// The panic that a component-body `on_cleanup` hits must name the fix:
/// authors land here from a `#[component]` body, and the legal hook for
/// that position is `on_scope_drop`.
#[test]
#[should_panic(expected = "use `on_scope_drop(f)` instead")]
fn on_cleanup_outside_an_effect_panic_points_at_on_scope_drop() {
    let world = World::new();
    world.enter(|| {
        let ((), _owned) = collect_owned(|| on_cleanup(|| {}));
    });
}

/// Regression: `on_cleanup` outside an effect is a PANIC, and the shapes
/// that hit it are the everyday ones — a `#[component]` body, a registry
/// mount handler, the initial `realize`. idea-ui's measured `Collapsible`
/// and the video SDK's `build_video` both called it from exactly there, so
/// deep-linking to the Collapsible page aborted the app (found by the
/// premint dump's route crawl, which mounts every route directly instead of
/// swapping to it). `on_scope_drop` is the legal hook for that position.
#[test]
fn on_scope_drop_anchors_to_the_scope_when_no_effect_is_running() {
    let world = World::new();
    let cleaned = counter();
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            // No enclosing effect — the position that panics through
            // `on_cleanup`.
            assert!(!in_effect(), "this test is only meaningful outside an effect");
            let cleaned = Rc::clone(&cleaned);
            on_scope_drop(move || bump(&cleaned));
        })
    });
    assert_eq!(cleaned.get(), 0, "must not fire at registration");
    drop(owned);
    assert_eq!(cleaned.get(), 1, "fires when the owning scope drops");
}

/// The keepalive effect reads nothing, so it must never re-run — a
/// scope-drop teardown that fired on every flush would tear down a live
/// resource (the `Collapsible` case: its ResizeObserver and its pending
/// setup task).
#[test]
fn on_scope_drop_does_not_fire_on_unrelated_flushes() {
    let world = World::new();
    let cleaned = counter();
    let s = world.enter(|| signal(0));
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            let cleaned = Rc::clone(&cleaned);
            on_scope_drop(move || bump(&cleaned));
        })
    });
    for i in 1..4 {
        s.set(i);
        world.flush();
    }
    assert_eq!(cleaned.get(), 0, "no dependency was read; nothing should re-run");
    drop(owned);
    assert_eq!(cleaned.get(), 1);
}

/// Inside a running effect it defers to `on_cleanup`, so a resource
/// acquired during a run also dies on that run's re-run — the rule
/// `scoped_scheduling::current_anchor` already follows.
#[test]
fn on_scope_drop_inside_an_effect_behaves_like_on_cleanup() {
    let world = World::new();
    let cleaned = counter();
    let s = world.enter(|| signal(0));
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            let cleaned = Rc::clone(&cleaned);
            effect(move || {
                s.get();
                let cleaned = Rc::clone(&cleaned);
                on_scope_drop(move || bump(&cleaned));
            });
        })
    });
    assert_eq!(cleaned.get(), 0);
    s.set(1);
    world.flush();
    assert_eq!(cleaned.get(), 1, "fires before the re-run, like on_cleanup");
    drop(owned);
    assert_eq!(cleaned.get(), 2);
}

/// Outside any world there is no scope to anchor to, so the registration is
/// inert rather than a panic — `f` is dropped (releasing its captures) and
/// never runs. Mirrors `after_ms_scoped`'s documented no-world posture.
#[test]
fn on_scope_drop_outside_a_world_is_inert() {
    let cleaned = counter();
    let held = Rc::new(());
    let weak = Rc::downgrade(&held);
    {
        let cleaned = Rc::clone(&cleaned);
        on_scope_drop(move || {
            let _ = &held;
            bump(&cleaned);
        });
    }
    assert_eq!(cleaned.get(), 0, "nothing owns it; it must not run");
    assert!(weak.upgrade().is_none(), "the closure's captures must be released");
}

/// `on_owned_drop` is `on_scope_drop` without the in-effect shortcut: it
/// fires ONLY when the owning scope drops, never on an enclosing effect's
/// re-run.
///
/// This is the distinction the callback guard needs. A keyed list's
/// structural driver is one effect that re-runs on every list edit, while
/// reconcile preserves the surviving rows — so a row-lifetime teardown
/// registered through `on_scope_drop` fires on the first unrelated edit and
/// kills state for a row that is still on screen. Contrast with
/// `on_scope_drop_inside_an_effect_behaves_like_on_cleanup`, which pins the
/// opposite (and, for a per-run resource, correct) behavior.
#[test]
fn on_owned_drop_ignores_the_enclosing_effects_rerun() {
    let world = World::new();
    let cleaned = counter();
    let s = world.enter(|| signal(0));
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            let cleaned = Rc::clone(&cleaned);
            effect(move || {
                s.get();
                let cleaned = Rc::clone(&cleaned);
                on_owned_drop(move || bump(&cleaned));
            });
        })
    });
    assert_eq!(cleaned.get(), 0);

    for i in 1..4 {
        s.set(i);
        world.flush();
    }
    assert_eq!(
        cleaned.get(),
        0,
        "re-running the enclosing effect must NOT fire an ownership-scope teardown",
    );

    drop(owned);
    assert!(cleaned.get() > 0, "fires when the owning scope really drops");
}

/// Same no-world posture as `on_scope_drop`: nothing owns the scope, so the
/// registration is inert and `f` is dropped without running.
#[test]
fn on_owned_drop_outside_a_world_is_inert() {
    let cleaned = counter();
    let held = Rc::new(());
    let weak = Rc::downgrade(&held);
    {
        let cleaned = Rc::clone(&cleaned);
        on_owned_drop(move || {
            let _ = &held;
            bump(&cleaned);
        });
    }
    assert_eq!(cleaned.get(), 0, "nothing owns it; it must not run");
    assert!(weak.upgrade().is_none(), "the closure's captures must be released");
}

#[test]
fn returned_closures_are_cleanups() {
    let world = World::new();
    let cleaned = counter();
    let s = world.enter(|| signal(0));
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            let cleaned = Rc::clone(&cleaned);
            effect(move || {
                s.get();
                let cleaned = Rc::clone(&cleaned);
                move || bump(&cleaned)
            });
        })
    });
    s.set(1);
    world.flush();
    assert_eq!(cleaned.get(), 1);
    drop(owned);
    assert_eq!(cleaned.get(), 2);
}

#[test]
fn optional_cleanups_only_register_when_some() {
    let world = World::new();
    let cleaned = counter();
    let s = world.enter(|| signal(0));
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            let cleaned = Rc::clone(&cleaned);
            effect(move || {
                let v = s.get();
                let cleaned = Rc::clone(&cleaned);
                if v == 0 { Some(move || bump(&cleaned)) } else { None }
            });
        })
    });
    s.set(1);
    world.flush(); // first run's Some(cleanup) fires; second run registers None
    assert_eq!(cleaned.get(), 1);
    drop(owned);
    assert_eq!(cleaned.get(), 1, "no cleanup was registered by the last run");
}

#[test]
fn cleanups_run_in_registration_order() {
    let world = World::new();
    let order = Rc::new(RefCell::new(Vec::new()));
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            let order = Rc::clone(&order);
            effect(move || {
                let (a, b) = (Rc::clone(&order), Rc::clone(&order));
                on_cleanup(move || a.borrow_mut().push("first"));
                on_cleanup(move || b.borrow_mut().push("second"));
            });
        })
    });
    drop(owned);
    assert_eq!(*order.borrow(), ["first", "second"]);
}

// ============================================================================
// Worlds: isolation
// ============================================================================

#[test]
fn worlds_are_discrete() {
    let w1 = World::new();
    let w2 = World::new();
    let s = w1.enter(|| signal(0));
    let runs = watch(&w1, s);
    s.set(1);
    w2.flush();
    assert_eq!((s.get(), runs.get()), (0, 1), "another world's flush commits nothing here");
    w1.flush();
    assert_eq!((s.get(), runs.get()), (1, 2));
}

#[derive(Clone, PartialEq, Debug)]
struct Theme(&'static str);

#[test]
fn context_is_typed_and_per_world() {
    let w1 = World::new();
    let w2 = World::new();
    w1.enter(|| provide(Theme("dark")));
    w1.enter(|| provide(42u32));
    assert_eq!(w1.enter(inject::<Theme>), Some(Theme("dark")));
    assert_eq!(w1.enter(inject::<u32>), Some(42));
    assert_eq!(w2.enter(inject::<Theme>), None);
    // The direct World methods hit the same map as the ambient fns.
    assert_eq!(w1.inject::<Theme>(), Some(Theme("dark")));
    w2.provide(Theme("light"));
    assert_eq!(w2.enter(inject::<Theme>), Some(Theme("light")));
}

// ============================================================================
// Context ownership — the `mount_portal` stale-`ScreenNav` class.
//
// A `provide`d value routinely CONTAINS scope-owned `Copy` handles (a
// navigator publishing its `active_route`). While context entries were an
// unowned world-level `TypeId -> value` map, the providing scope's drop
// freed those slots and left the entry behind, so the next `inject` handed
// out handles onto freed slots and the first read aborted with
// `stale-signal-handle` — reachable on ordinary navigation, unrecoverable.
// Entries are now owned exactly like the signals inside them.
// ============================================================================

#[derive(Clone)]
struct NavCtx(ReadSignal<u32>);

#[test]
fn regression_context_entry_is_retracted_when_its_scope_drops() {
    let w = World::new();
    let (route, owned) = w.enter(|| {
        collect_owned(|| {
            let route = signal(0u32);
            provide(NavCtx(route.read_only()));
            route
        })
    });
    assert!(w.enter(inject::<NavCtx>).is_some(), "visible while its scope lives");

    drop(owned);

    // The signal died with the scope; the entry must not have survived it.
    assert!(!route.is_alive(), "the scope's drop freed the signal slot");
    assert!(
        w.enter(inject::<NavCtx>).is_none(),
        "a provision must not outlive the scope that made it — injecting one \
         hands out handles onto freed slots, and reading those aborts"
    );
}

#[test]
fn regression_injected_handle_from_a_dead_scope_is_never_live() {
    // The end-to-end consumer shape (`mount_portal`): inject, then read.
    // Both halves of the fix are asserted, because either alone would
    // carry this test: the provider stops publishing the entry, AND the
    // consumer's `is_alive` probe would have caught it if it hadn't.
    let w = World::new();
    let owned = w.enter(|| {
        let ((), owned) = collect_owned(|| {
            let route = signal(7u32);
            provide(NavCtx(route.read_only()));
        });
        owned
    });
    drop(owned);

    let injected = w.enter(inject::<NavCtx>);
    assert!(injected.is_none(), "provider side: the dead scope's entry is gone");
    assert!(
        injected.is_none_or(|c| !c.0.is_alive()),
        "consumer side: anything still injectable must fail the liveness probe \
         rather than reach `.get()` — that read is what aborts the app"
    );
}

#[test]
fn retracting_a_provision_re_exposes_the_one_it_shadowed() {
    // Nested navigators: an inner screen shadows the outer's ScreenNav and
    // must hand it back on teardown — what the old
    // `let prev = inject(); …; provide(prev)` idiom approximated by
    // re-publishing a possibly-dead snapshot.
    let w = World::new();
    let outer = w.enter(|| {
        let ((), outer) = collect_owned(|| provide(Theme("outer")));
        outer
    });
    let inner = w.enter(|| {
        let ((), inner) = collect_owned(|| provide(Theme("inner")));
        inner
    });
    assert_eq!(w.enter(inject::<Theme>), Some(Theme("inner")), "innermost wins");
    drop(inner);
    assert_eq!(w.enter(inject::<Theme>), Some(Theme("outer")), "shadowed entry returns");
    drop(outer);
    assert_eq!(w.enter(inject::<Theme>), None);
}

#[test]
fn retracting_a_shadowed_provision_leaves_its_shadower_in_place() {
    // Teardown order is not stack order — an outer scope can die first
    // (an auth gate swapping out a navigator whose screen is still
    // mounted). Retraction is by entry identity, not by popping.
    let w = World::new();
    let outer = w.enter(|| {
        let ((), o) = collect_owned(|| provide(Theme("outer")));
        o
    });
    let inner = w.enter(|| {
        let ((), i) = collect_owned(|| provide(Theme("inner")));
        i
    });
    drop(outer);
    assert_eq!(w.enter(inject::<Theme>), Some(Theme("inner")));
    drop(inner);
    assert_eq!(w.enter(inject::<Theme>), None);
}

#[test]
fn unscoped_provide_is_world_lifetime() {
    // The escape hatch `theme_ctx` / `viewport_ctx` / the signal-notifier
    // registry rely on: a world-lifetime service first touched inside some
    // subtree's mount must not be retracted when that subtree unmounts.
    let w = World::new();
    let owned = w.enter(|| {
        let ((), owned) = collect_owned(|| {
            let version = unscoped(|| signal(0u32));
            unscoped(|| provide(NavCtx(version.read_only())));
        });
        owned
    });
    drop(owned);
    let ctx = w.enter(inject::<NavCtx>);
    assert!(ctx.is_some(), "an unscoped provision survives the scope that made it");
    assert_eq!(w.enter(|| ctx.unwrap().0.get()), 0, "and its signal is still live");
}

#[test]
fn a_provision_can_be_bounded_to_a_region_with_its_own_collector() {
    // The build-window shape, for a `provide` with no ambient collector
    // of its own to belong to (a navigator screen realized from a driver
    // effect). This is what replaces the old
    // `let prev = inject(); provide(x); …; provide(prev)` idiom.
    let w = World::new();
    w.enter(|| {
        let ((), region) = collect_owned(|| provide(Theme("build-window")));
        assert_eq!(inject::<Theme>(), Some(Theme("build-window")));
        drop(region);
        assert_eq!(inject::<Theme>(), None, "the region bounds the provision");
    });
}

// ============================================================================
// Context follows the tree. A provision made while a tree builds is visible
// to what is built inside its provider, wherever and whenever that part is
// realized — not to whichever code happens to inject after it. While
// context was a per-type stack, a portal mounted at the app root after a
// deep link injected the hidden nested screen's `ScreenNav` and hid itself.
// ============================================================================

/// A component body, as `#[component]` runs one, returning the frame its
/// elements would be realized in.
fn body(f: impl FnOnce()) -> (ContextFrame, Owned) {
    let ((), mut owned) = component_scope(f);
    let frame = owned.take_attachment::<ContextFrame>().unwrap_or_default();
    (frame, owned)
}

#[test]
fn regression_a_sibling_built_after_a_provider_does_not_see_its_provision() {
    let w = World::new();
    w.enter(|| {
        let ((), _app) = component_scope(|| {
            let (_, _screen) = body(|| provide(Theme("schedule")));
            assert_eq!(
                inject::<Theme>(),
                None,
                "the provider returned: a sibling built after it is outside it"
            );
        });
    });
}

#[test]
fn a_provision_reaches_what_its_provider_builds() {
    let w = World::new();
    w.enter(|| {
        let ((), _app) = component_scope(|| {
            provide(Theme("app"));
            let ((), _child) = component_scope(|| {
                assert_eq!(inject::<Theme>(), Some(Theme("app")));
                provide(Theme("child"));
                let ((), _grandchild) =
                    component_scope(|| assert_eq!(inject::<Theme>(), Some(Theme("child")), "innermost wins"));
            });
            assert_eq!(inject::<Theme>(), Some(Theme("app")), "the child's provision ended with it");
        });
    });
}

#[test]
fn regression_a_part_realized_later_sees_its_own_providers_not_the_newest() {
    // Two screens kept alive at once; the one built FIRST is realized (or
    // rebuilds a region) after the second provided. It must still see its
    // own value — the stack handed it the newest.
    let w = World::new();
    w.enter(|| {
        let (first, _a) = body(|| provide(Theme("first")));
        let (second, _b) = body(|| provide(Theme("second")));
        assert_eq!(first.enter(inject::<Theme>), Some(Theme("first")));
        assert_eq!(second.enter(inject::<Theme>), Some(Theme("second")));
        assert_eq!(ContextFrame::tree().enter(inject::<Theme>), None, "the root sees neither");
    });
}

#[test]
fn an_effect_injects_from_where_it_was_created() {
    let w = World::new();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let bump = w.enter(|| {
        let bump = signal(0u32);
        let seen = seen.clone();
        let (_, a) = body(|| {
            provide(Theme("first"));
            effect(move || {
                bump.get();
                seen.borrow_mut().push(inject::<Theme>());
            });
        });
        let (_, b) = body(|| provide(Theme("second")));
        (bump, a, b)
    });
    let (bump, a, b) = bump;
    w.enter(|| bump.set(1));
    w.flush();
    assert_eq!(*seen.borrow(), vec![Some(Theme("first")), Some(Theme("first"))]);
    drop((a, b));
}

#[test]
fn a_retracted_provision_on_the_chain_shows_what_it_shadowed() {
    let w = World::new();
    w.enter(|| {
        let ((), _app) = component_scope(|| {
            provide(Theme("app"));
            let ((), inner) = collect_owned(|| provide(Theme("inner")));
            assert_eq!(inject::<Theme>(), Some(Theme("inner")));
            drop(inner);
            assert_eq!(inject::<Theme>(), Some(Theme("app")));
        });
    });
}

#[test]
fn world_wide_provisions_are_seen_below_any_tree_provision() {
    let w = World::new();
    w.provide(Theme("world"));
    w.enter(|| {
        let (_, _service) = body(|| unscoped(|| provide(NavCtx(unscoped(|| signal(3u32)).read_only()))));
        let (_, _other) = body(|| {
            assert_eq!(inject::<Theme>(), Some(Theme("world")), "World::provide is world-wide");
            assert!(inject::<NavCtx>().is_some(), "an unscoped provision is world-wide");
            provide(Theme("tree"));
            assert_eq!(inject::<Theme>(), Some(Theme("tree")), "a tree provision wins inside it");
        });
    });
}

#[test]
fn outside_any_tree_the_newest_live_provision_wins() {
    // App setup, tests, event handlers: no tree to follow.
    let w = World::new();
    w.enter(|| {
        let ((), _a) = collect_owned(|| provide(Theme("a")));
        let ((), _b) = collect_owned(|| provide(Theme("b")));
        assert_eq!(inject::<Theme>(), Some(Theme("b")));
        let ((), _app) = component_scope(|| {
            assert_eq!(inject::<Theme>(), Some(Theme("b")), "made outside a tree: world-wide");
        });
    });
}

#[test]
fn context_scope_bounds_what_it_provides() {
    let w = World::new();
    w.enter(|| {
        ContextFrame::tree().enter(|| {
            let screen = context_scope(|| {
                let ((), screen) = collect_owned(|| provide(Theme("screen")));
                assert_eq!(inject::<Theme>(), Some(Theme("screen")));
                screen
            });
            assert_eq!(inject::<Theme>(), None, "the provision stayed inside the scope");
            drop(screen);
        });
    });
}

// ============================================================================
// Liveness probes
// ============================================================================

#[test]
fn is_alive_tracks_scope_teardown_and_world_death() {
    let w = World::new();
    let (s, owned) = w.enter(|| collect_owned(|| signal(1u32)));
    assert!(s.is_alive());
    assert!(s.read_only().is_alive() && s.write_only().is_alive());
    drop(owned);
    assert!(!s.is_alive(), "a freed slot is dead through every handle half");
    assert!(!s.read_only().is_alive() && !s.write_only().is_alive());

    let w2 = World::new();
    let s2 = w2.enter(|| signal(1u32));
    assert!(s2.is_alive());
    drop(w2);
    assert!(!s2.is_alive(), "a handle into a dropped world is dead, not a panic");
}

#[test]
fn is_alive_reports_a_recycled_slot_as_dead() {
    // The generation check, not just bounds: slot indices are recycled, so
    // a stale handle can point at a LIVE slot owned by someone else.
    let w = World::new();
    let (first, owned) = w.enter(|| collect_owned(|| signal(1u32)));
    drop(owned);
    let _second = w.enter(|| signal(2u32)); // reuses the freed index
    assert!(!first.is_alive(), "same slot, new generation — the old handle is dead");
}

#[test]
fn is_alive_does_not_subscribe_the_running_effect() {
    // A probe must not create a dependency, or a portal's guard would
    // resurrect the very re-run it is trying to avoid.
    let w = World::new();
    let s = w.enter(|| signal(0u32));
    let runs = Rc::new(Cell::new(0));
    let r = runs.clone();
    let _e = w.enter(|| {
        collect_owned(|| {
            effect(move || {
                r.set(r.get() + 1);
                let _ = s.is_alive();
            })
        })
    });
    assert_eq!(runs.get(), 1);
    s.set(1);
    w.flush();
    assert_eq!(runs.get(), 1, "is_alive is not a tracked read");
}

// ============================================================================
// The stale-handle panic must not poison the arena.
//
// `with_signal_data` used to call `stale_signal_panic` while still holding
// `arena.signals.borrow_mut()`. On wasm (`panic = "abort"`) there is no
// unwinding to run the guard's `Drop`, so the borrow flag stayed set and
// every later signal operation died with "already borrowed" from unrelated
// entry points — burying the one diagnostic that described the bug. Native
// tests unwind, which lets us assert the borrow is released.
// ============================================================================

#[test]
fn regression_stale_handle_panic_releases_the_arena_borrow_before_panicking() {
    // Asserting from a PANIC HOOK, not after `catch_unwind`, is the whole
    // point: hooks run while the panic is being raised and before any
    // unwinding. Checking afterwards would only prove that unwinding ran
    // the `BorrowMut` guard's `Drop` — which is exactly what the crashing
    // target (wasm, `panic = "abort"`) never does, so an after-the-fact
    // assertion passes against the buggy code and proves nothing.
    let w = World::new();
    let arena = arena_of(w.id()).expect("live world");
    let (dead, owned) = w.enter(|| collect_owned(|| signal(1u32)));
    let live = w.enter(|| signal(100u32));
    drop(owned);

    // A panic hook must be `Send + Sync`, and worlds are thread-local, so
    // the hook carries no captures: it re-resolves the arena through the
    // crate's own TLS lookup, which answers `None` on any other thread —
    // making this safe against the suite's concurrently-panicking tests.
    runtime_tls::thread_local! {
        static BORROW_WAS_FREE: Cell<Option<bool>> = const { Cell::new(None) };
    }
    static PROBE_WORLD: AtomicU32 = AtomicU32::new(0);
    PROBE_WORLD.store(arena.id, Ordering::SeqCst);

    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {
        if let Some(a) = arena_of(PROBE_WORLD.load(Ordering::SeqCst)) {
            BORROW_WAS_FREE.with(|c| c.set(Some(a.signals.try_borrow_mut().is_ok())));
        }
    }));
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| dead.get()));
    std::panic::set_hook(previous);

    assert!(panicked.is_err(), "reading through a stale handle still aborts");
    assert_eq!(
        BORROW_WAS_FREE.with(|c| c.get()),
        Some(true),
        "the stale-handle panic fired while `arena.signals` was still borrowed — on an \
         abort target nothing releases it, so every later signal op dies with \
         'already borrowed' and buries the real diagnostic"
    );

    // And the world stays usable on unwinding targets.
    assert_eq!(w.enter(|| live.get()), 100);
}

// ============================================================================
// Memos
// ============================================================================

#[test]
fn memos_compute_once_and_share() {
    let world = World::new();
    let computations = counter();
    let runs_a = counter();
    let runs_b = counter();
    let (s, m) = world.enter(|| {
        let s = signal(1);
        let computations = Rc::clone(&computations);
        let m = memo(move || {
            bump(&computations);
            s.get() * 10
        });
        let runs = Rc::clone(&runs_a);
        effect(move || {
            m.get();
            bump(&runs);
        });
        let runs = Rc::clone(&runs_b);
        effect(move || {
            m.get();
            bump(&runs);
        });
        (s, m)
    });
    let baseline = computations.get();
    assert_eq!(m.get(), 10);
    s.set(2);
    world.flush();
    assert_eq!(m.get(), 20);
    assert_eq!(computations.get(), baseline + 1, "one recompute serves both consumers");
    assert_eq!((runs_a.get(), runs_b.get()), (2, 2));
}

#[test]
fn memo_equality_cut_stops_propagation() {
    let world = World::new();
    let runs = counter();
    let src = world.enter(|| {
        let src = signal(vec![1]);
        let m = memo(move || src.with(|v| v.len()));
        let runs = Rc::clone(&runs);
        effect(move || {
            m.get();
            bump(&runs);
        });
        src
    });
    assert_eq!(runs.get(), 1);
    src.set(vec![2]); // different list, same length
    world.flush();
    assert_eq!(runs.get(), 1, "unchanged derived value must not wake consumers");
    src.set(vec![2, 3]);
    world.flush();
    assert_eq!(runs.get(), 2);
}

// ============================================================================
// Value<T> props
// ============================================================================

#[test]
fn const_values_bind_once_with_no_effect() {
    let world = World::new();
    world.enter(|| {
        let applied = Rc::new(Cell::new(0));
        let binding = 5.into_value().bind({
            let applied = Rc::clone(&applied);
            move |n| applied.set(*n)
        });
        assert!(binding.is_none(), "Const needs no reactive machinery");
        assert_eq!(applied.get(), 5);
    });
}

#[test]
fn dyn_values_bind_reactively_until_dropped() {
    let world = World::new();
    let applied = Rc::new(Cell::new(0));
    let s = world.enter(|| signal(1));
    let (binding, owned) = world.enter(|| {
        collect_owned(|| {
            s.into_value().bind({
                let applied = Rc::clone(&applied);
                move |n| applied.set(*n)
            })
        })
    });
    assert!(binding.is_some(), "a signal prop is Dyn");
    assert_eq!(applied.get(), 1);
    s.set(2);
    world.flush();
    assert_eq!(applied.get(), 2);
    drop(owned); // the binding effect lives in the collected scope
    s.set(3);
    world.flush();
    assert_eq!(applied.get(), 2, "dropping the binding's scope stops updates");
}

#[test]
fn closures_are_derived_dyn_values() {
    let world = World::new();
    let applied = Rc::new(Cell::new(0));
    let s = world.enter(|| {
        let s = signal(2);
        let binding = (move || s.get() * 10).into_value().bind({
            let applied = Rc::clone(&applied);
            move |n| applied.set(*n)
        });
        assert!(binding.is_some(), "a closure prop is Dyn");
        s
    });
    assert_eq!(applied.get(), 20);
    s.set(3);
    world.flush();
    assert_eq!(applied.get(), 30);
}

// ============================================================================
// Component scope
// ============================================================================

#[test]
fn component_scope_collects_effects_into_owned() {
    let world = World::new();
    world.enter(|| {
        let (_, owned) = component_scope(|| "x");
        assert!(owned.is_empty(), "no creations → empty scope, dropping it is a no-op");

        let (_, owned) = component_scope(|| {
            effect(|| {}); // fire-and-forget: the scope must co-own it
            "x"
        });
        assert_eq!(owned.len(), 1, "the body's effect is co-owned by the scope");
    });
}

#[test]
fn component_bodies_run_untracked() {
    let world = World::new();
    let runs = counter();
    let s = world.enter(|| {
        let s = signal(0);
        let runs = Rc::clone(&runs);
        effect(move || {
            bump(&runs);
            // A component mounted inside this effect: its body-level read
            // must NOT subscribe this effect.
            let (_, _scope) = component_scope(|| {
                s.get();
                "x"
            });
        });
        s
    });
    s.set(1);
    world.flush();
    assert_eq!(runs.get(), 1, "a body-level get() is a snapshot, not a subscription");
}

// ============================================================================
// Scene-lifecycle analogues — realize/Dyn/Keyed lifecycle against the
// kernel's ownership primitives. These hand-roll the scope shapes the
// scene's structural drivers use, so the lifecycle
// semantics (swap = drop old scope, unmount = drop, keyed identity keeps
// row scopes alive) are pinned at the kernel level.
// ============================================================================

/// A scope owning one effect whose cleanup bumps `drops` — makes teardown
/// observable, the way component effects are in real apps.
fn scope_with_drop_probe(label: &str, drops: &Rc<Cell<usize>>) -> (String, Owned) {
    let drops = Rc::clone(drops);
    collect_owned(move || {
        let drops = Rc::clone(&drops);
        effect(move || {
            let drops = Rc::clone(&drops);
            move || bump(&drops)
        });
        label.to_string()
    })
}

#[test]
fn nested_scopes_compose_results() {
    // Structure comes back through the collector transparently, and ownership PARTITIONS — the inner scope's
    // creations belong to the inner Owned only.
    let world = World::new();
    let ((tree, inner_owned, s_outer, s_inner), outer_owned) = world.enter(|| {
        collect_owned(|| {
            let s_outer = signal(1);
            let ((label, s_inner), inner_owned) = collect_owned(|| (String::from("b"), signal(2)));
            (format!("root/a/{label}"), inner_owned, s_outer, s_inner)
        })
    });
    assert_eq!(tree, "root/a/b");
    assert_eq!(outer_owned.len(), 1, "outer owns only its own signal");
    assert_eq!(inner_owned.len(), 1, "inner owns only its own signal");
    drop(outer_owned);
    assert_eq!(s_inner.get(), 2, "inner scope survives the outer Owned's drop");
    let _ = s_outer; // its slot is now stale — covered by the staleness tests
    drop(inner_owned);
}

#[test]
fn dyn_slot_swap_tears_down_previous_scope() {
    // The scene Dyn driver's shape — an effect that rebuilds a scope on each run and stores it in a slot,
    // where the assignment drops the previous Realized/Owned.
    let world = World::new();
    let drops = counter();
    let slot: Rc<RefCell<Option<(String, Owned)>>> = Rc::new(RefCell::new(None));
    let s = world.enter(|| signal(true));
    world.enter(|| {
        let slot = Rc::clone(&slot);
        let drops = Rc::clone(&drops);
        effect(move || {
            let built = if s.get() {
                scope_with_drop_probe("on", &drops)
            } else {
                collect_owned(|| String::from("off"))
            };
            *slot.borrow_mut() = Some(built); // drops the previous scope
        });
    });
    assert_eq!(slot.borrow().as_ref().unwrap().0, "on");
    assert_eq!(drops.get(), 0);

    s.set(false);
    world.flush();
    assert_eq!(slot.borrow().as_ref().unwrap().0, "off");
    assert_eq!(drops.get(), 1, "the replaced scope's effects were dropped");
}

#[test]
fn dropping_the_root_scope_retires_owned_effects() {
    // Unmounting is dropping.
    let world = World::new();
    let runs = counter();
    let s = world.enter(|| signal(0));
    let (_label, owned) = world.enter(|| {
        collect_owned(|| {
            let runs = Rc::clone(&runs);
            effect(move || {
                s.get();
                bump(&runs);
            });
            "x"
        })
    });
    s.set(1);
    world.flush();
    assert_eq!(runs.get(), 2);
    drop(owned);
    s.set(2);
    world.flush();
    assert_eq!(runs.get(), 2, "unmounting is dropping");
}

/// The live state of a keyed list: one scope per key, plus presentation
/// order. The scene Keyed driver's core, hand-rolled.
struct KeyedScopes {
    order: Vec<i64>,
    entries: HashMap<i64, (String, Owned)>,
}

/// One reconcile pass: kept keys carry their scope over untouched (`render` NOT called), new
/// keys render fresh, duplicates panic. Returns the vanished scopes so the
/// caller can drop them AFTER releasing any borrows (their cleanups run at
/// that drop — "release the borrow before the vanished subtrees drop").
fn reconcile_keyed(
    list: &mut KeyedScopes,
    items: &[i64],
    render: &mut dyn FnMut(i64) -> (String, Owned),
) -> HashMap<i64, (String, Owned)> {
    let mut previous = std::mem::take(&mut list.entries);
    list.order.clear();
    for &key in items {
        let scope = previous.remove(&key).unwrap_or_else(|| render(key));
        if list.entries.insert(key, scope).is_some() {
            panic!("keyed list: duplicate key {key:?} — every item needs a unique key");
        }
        list.order.push(key);
    }
    previous
}

#[test]
fn keyed_scopes_reconcile_by_identity() {
    let world = World::new();
    let renders = counter();
    let drops = counter();
    let list = world.enter(|| signal(vec![1i64, 2]));
    let scopes = Rc::new(RefCell::new(KeyedScopes { order: Vec::new(), entries: HashMap::new() }));
    let ((), root) = world.enter(|| {
        collect_owned(|| {
            let scopes = Rc::clone(&scopes);
            let renders = Rc::clone(&renders);
            let drops = Rc::clone(&drops);
            effect(move || {
                let items = list.get();
                let renders = Rc::clone(&renders);
                let drops = Rc::clone(&drops);
                let mut render = move |n: i64| {
                    bump(&renders);
                    scope_with_drop_probe(&format!("r{n}"), &drops)
                };
                let vanished = {
                    let mut s = scopes.borrow_mut();
                    reconcile_keyed(&mut s, &items, &mut render)
                };
                drop(vanished); // unmount AFTER the borrow is released
            });
        })
    });
    let rendered = |scopes: &Rc<RefCell<KeyedScopes>>| -> Vec<String> {
        let s = scopes.borrow();
        s.order.iter().map(|k| s.entries[k].0.clone()).collect()
    };
    assert_eq!(rendered(&scopes), ["r1", "r2"]);
    assert_eq!((renders.get(), drops.get()), (2, 0));

    list.set(vec![2, 1, 3]); // reorder the kept rows, insert one
    world.flush();
    assert_eq!(rendered(&scopes), ["r2", "r1", "r3"]);
    assert_eq!(
        (renders.get(), drops.get()),
        (3, 0),
        "kept keys keep their scopes: one render, zero drops"
    );

    list.set(vec![3]);
    world.flush();
    assert_eq!(rendered(&scopes), ["r3"]);
    assert_eq!((renders.get(), drops.get()), (3, 2));

    drop(root); // retire the list effect...
    scopes.borrow_mut().entries.clear(); // ...and unrealize the remaining row
    assert_eq!(drops.get(), 3, "unrealizing the list unmounts the remaining rows");
}

#[test]
#[should_panic(expected = "duplicate key")]
fn duplicate_keys_panic() {
    // Duplicate keys panic in the reconcile shape the scene uses. (No
    // world needed: collect_owned works anywhere.)
    let mut list = KeyedScopes { order: Vec::new(), entries: HashMap::new() };
    let _ = reconcile_keyed(&mut list, &[1, 1], &mut |n| collect_owned(|| format!("r{n}")));
}

// ============================================================================
// Derivation-class flush — glitch freedom
// ============================================================================

#[test]
fn diamond_effect_runs_once_with_consistent_pair() {
    // S → memo(S), one Reaction reading BOTH. The reaction must run
    // exactly once per flush and never observe (fresh S, stale memo) — a
    // naive round loop runs it twice, the first time with the stale pair.
    let world = World::new();
    let runs = counter();
    let pairs: Rc<RefCell<Vec<(i32, i32)>>> = Rc::new(RefCell::new(Vec::new()));
    let s = world.enter(|| {
        let s = signal(1);
        let m = memo(move || s.get() * 10);
        let runs = Rc::clone(&runs);
        let pairs = Rc::clone(&pairs);
        effect(move || {
            let pair = (s.get(), m.get());
            pairs.borrow_mut().push(pair);
            bump(&runs);
        });
        s
    });
    assert_eq!(runs.get(), 1);
    s.set(2);
    world.flush();
    assert_eq!(runs.get(), 2, "diamond: exactly ONE reaction run per flush");
    s.set(3);
    world.flush();
    assert_eq!(runs.get(), 3);
    for &(sv, mv) in pairs.borrow().iter() {
        assert_eq!(mv, sv * 10, "a reaction observed (fresh source, stale memo): ({sv}, {mv})");
    }
}

#[test]
fn memo_chain_settles_in_one_flush_with_one_reaction_run() {
    // Two-level derivation chain: memo of memo. Derivations settle in rank
    // order before any reaction; the reaction still runs once, seeing a
    // consistent (s, m1, m2) triple.
    let world = World::new();
    let runs = counter();
    let triples: Rc<RefCell<Vec<(i32, i32, i32)>>> = Rc::new(RefCell::new(Vec::new()));
    let s = world.enter(|| {
        let s = signal(1);
        let m1 = memo(move || s.get() * 10);
        let m2 = memo(move || m1.get() + 1);
        let runs = Rc::clone(&runs);
        let triples = Rc::clone(&triples);
        effect(move || {
            let t = (s.get(), m1.get(), m2.get());
            triples.borrow_mut().push(t);
            bump(&runs);
        });
        s
    });
    assert_eq!(runs.get(), 1);
    s.set(2);
    world.flush();
    assert_eq!(runs.get(), 2, "the whole chain settles with ONE reaction run");
    for &(sv, m1v, m2v) in triples.borrow().iter() {
        assert_eq!(m1v, sv * 10, "m1 stale relative to s");
        assert_eq!(m2v, m1v + 1, "m2 stale relative to m1");
    }
}

#[test]
fn regression_memo_diamond_never_sees_inconsistent_inputs() {
    // S → M = memo(S·10), and P = memo reading BOTH S and M. P must never
    // run with the fresh S and the old M: derivations run in rank order and
    // each one's value commits before the next one runs.
    let world = World::new();
    let seen: Rc<RefCell<Vec<(i32, i32)>>> = Rc::default();
    let s = world.enter(|| {
        let s = signal(1i32);
        let m = memo(move || s.get() * 10);
        let seen = Rc::clone(&seen);
        let p = memo(move || {
            let pair = (s.get(), m.get());
            seen.borrow_mut().push(pair);
            pair.0 * 10 == pair.1
        });
        effect(move || {
            let _ = p.get();
        });
        s
    });
    world.flush();
    seen.borrow_mut().clear();
    s.set(2);
    world.flush();
    assert_eq!(*seen.borrow(), vec![(2, 20)], "P ran once, with the settled pair");
}

#[test]
fn regression_memo_indexing_by_another_memo_never_reads_past_the_end() {
    // The diamond's real-world shape: `sel` clamps a raw index to the list,
    // `picked` indexes the list with `sel`. Shrinking the list must not run
    // `picked` with the new list and the old index.
    let world = World::new();
    let (items, picked) = world.enter(|| {
        let items = signal(vec![10, 20, 30]);
        let raw = signal(2usize);
        let sel = memo(move || raw.get().min(items.with(|v| v.len()) - 1));
        let picked = memo(move || items.with(|v| v[sel.get()]));
        (items, picked)
    });
    world.flush();
    assert_eq!(world.enter(|| picked.get()), 30);
    items.set(vec![7]);
    world.flush();
    assert_eq!(world.enter(|| picked.get()), 7);
}

#[test]
fn regression_deep_memo_chain_settles_without_cycle_panic() {
    // A chain of memos is not a cycle: its length must not count against
    // the flush's round limit (running totals over a long list build one).
    let world = World::new();
    let (s, last) = world.enter(|| {
        let s = signal(0i64);
        let mut prev: Memo<i64> = memo(move || s.get());
        for _ in 0..150 {
            let p = prev;
            prev = memo(move || p.get() + 1);
        }
        (s, prev)
    });
    world.flush();
    s.set(1);
    world.flush();
    assert_eq!(world.enter(|| last.get()), 151);
}

#[test]
fn memo_reading_a_source_and_its_memo_runs_once_per_flush() {
    let world = World::new();
    let runs = counter();
    let s = world.enter(|| {
        let s = signal(1i32);
        let m1 = memo(move || s.get() * 10);
        let runs = Rc::clone(&runs);
        let m2 = memo(move || {
            bump(&runs);
            s.get() + m1.get()
        });
        effect(move || {
            let _ = m2.get();
        });
        s
    });
    let before = runs.get();
    s.set(2);
    world.flush();
    assert_eq!(runs.get(), before + 1, "m2's body runs exactly once per flush");
}

#[test]
fn memo_that_starts_reading_an_older_memo_sees_it_settled() {
    // P reads the chain's end only once `flag` is set, and the same flush
    // changes the chain's source. The chain was created before P, so it
    // ranks below P and settles first even though P never read it before.
    let world = World::new();
    let seen: Rc<RefCell<Vec<(i32, i32)>>> = Rc::default();
    let (s, flag) = world.enter(|| {
        let s = signal(1i32);
        let flag = signal(false);
        let m1 = memo(move || s.get() + 1);
        let m2 = memo(move || m1.get() + 1);
        let m3 = memo(move || m2.get() + 1);
        let seen = Rc::clone(&seen);
        let p = memo(move || {
            let pair = if flag.get() { (s.get(), m3.get()) } else { (s.get(), s.get() + 3) };
            seen.borrow_mut().push(pair);
            pair
        });
        effect(move || {
            let _ = p.get();
        });
        (s, flag)
    });
    world.flush();
    flag.set(true);
    s.set(5);
    world.flush();
    for &(sv, end) in seen.borrow().iter() {
        assert_eq!(end, sv + 3, "P saw the chain's end out of step with its source: ({sv}, {end})");
    }
}

#[test]
fn memo_reading_a_newer_memo_runs_after_it() {
    // P is created before Q and reads it later (through a handle it is
    // given), so creation order ranks P below Q. Once P has read Q, a change
    // to their shared source must still run Q first.
    type Seen = Rc<RefCell<Vec<(i32, Option<i32>)>>>;
    let world = World::new();
    let seen: Seen = Rc::default();
    let given: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
    let (s, nudge) = world.enter(|| {
        let s = signal(1i32);
        let nudge = signal(0u32);
        let seen = Rc::clone(&seen);
        let given = Rc::clone(&given);
        let p = memo(move || {
            nudge.get();
            let pair = (s.get(), given.get().map(|q| q.get()));
            seen.borrow_mut().push(pair);
            pair
        });
        effect(move || {
            let _ = p.get();
        });
        (s, nudge)
    });
    let q = world.enter(|| memo(move || s.get() * 10));
    given.set(Some(q));
    nudge.set(1);
    world.flush();
    seen.borrow_mut().clear();
    s.set(2);
    world.flush();
    assert_eq!(*seen.borrow(), vec![(2, Some(20))], "P ran once, after Q settled");
}

#[test]
#[should_panic(expected = "did not settle")]
fn memo_that_feeds_itself_panics_instead_of_hanging() {
    // A memo body that writes a signal it reads never settles. The flush
    // must stop it the way it stops a cycle between effects.
    let world = World::new();
    let s = world.enter(|| {
        let s = signal(0i32);
        let _m = memo(move || {
            let v = s.get();
            s.set(v + 1);
            v
        });
        s
    });
    s.set(1);
    world.flush();
}

/// A parent reaction that builds a child reaction while its value is
/// `Some`, the shape of `if user.is_some() { text { user.unwrap()… } }`.
/// `build` wraps the child's creation (plain, or `unanchored` as the
/// scene's builds are). Returns the log and the signal.
fn parent_with_child(
    world: &World,
    build: fn(Box<dyn FnOnce()>),
) -> (Rc<RefCell<Vec<String>>>, Signal<Option<i32>>) {
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let user = world.enter(|| {
        let user = signal(Some(1i32));
        let slot: Rc<RefCell<Option<Owned>>> = Rc::default();
        let log_p = Rc::clone(&log);
        effect(move || {
            let v = user.get();
            drop(slot.borrow_mut().take());
            if v.is_some() {
                let log_c = Rc::clone(&log_p);
                let ((), owned) = collect_owned(|| {
                    build(Box::new(move || {
                        effect(move || {
                            let v = user.get();
                            log_c.borrow_mut().push(format!("child sees {v:?}"));
                        });
                    }))
                });
                *slot.borrow_mut() = Some(owned);
            }
            log_p.borrow_mut().push(format!("parent sees {v:?}"));
        });
        user
    });
    (log, user)
}

#[test]
fn regression_child_reaction_never_runs_before_the_parent_that_disposes_it() {
    let world = World::new();
    let (log, user) = parent_with_child(&world, |f| f());
    world.flush();
    log.borrow_mut().clear();
    user.set(None);
    world.flush();
    assert_eq!(*log.borrow(), vec!["parent sees None".to_string()], "the child ran before its parent");
}

#[test]
fn a_child_built_unanchored_still_runs_after_its_parent() {
    // The scene builds a branch inside `unanchored`, which hides the
    // running effect: the child must still count as the parent's.
    let world = World::new();
    let (log, user) = parent_with_child(&world, unanchored);
    world.flush();
    log.borrow_mut().clear();
    user.set(None);
    world.flush();
    assert_eq!(*log.borrow(), vec!["parent sees None".to_string()], "the child ran before its parent");
}

#[test]
fn a_kept_child_reaction_runs_after_its_parent_with_the_new_value() {
    let world = World::new();
    let (log, user) = parent_with_child(&world, |f| f());
    world.flush();
    log.borrow_mut().clear();
    user.set(Some(2));
    world.flush();
    // The parent rebuilt the child, whose creation run is its only run.
    assert_eq!(*log.borrow(), vec!["child sees Some(2)".to_string(), "parent sees Some(2)".to_string()]);
}

#[test]
fn reactions_at_one_depth_keep_their_order() {
    let world = World::new();
    let order: Rc<RefCell<Vec<u8>>> = Rc::default();
    let s = world.enter(|| {
        let s = signal(0);
        for id in 0..4u8 {
            let order = Rc::clone(&order);
            effect(move || {
                s.get();
                order.borrow_mut().push(id);
            });
        }
        s
    });
    order.borrow_mut().clear();
    s.set(1);
    world.flush();
    assert_eq!(*order.borrow(), vec![0, 1, 2, 3]);
}

/// A parent reaction that builds a memo while `user` is `Some`, and a
/// reaction reading the memo: `if user.is_some() { let n = memo(user.unwrap()…) }`.
/// The parent builds the branch once and keeps it while `user` stays
/// `Some`. The memo panics if it ever runs on `None`.
fn parent_with_child_memo(
    world: &World,
    build: fn(Box<dyn FnOnce()>),
) -> (Rc<RefCell<Vec<String>>>, Signal<Option<i32>>) {
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let user = world.enter(|| {
        let user = signal(Some(1i32));
        let slot: Rc<RefCell<Option<Owned>>> = Rc::default();
        let log_p = Rc::clone(&log);
        effect(move || {
            let v = user.get();
            if v.is_none() {
                drop(slot.borrow_mut().take());
            } else if slot.borrow().is_none() {
                let log_c = Rc::clone(&log_p);
                let ((), owned) = collect_owned(|| {
                    build(Box::new(move || {
                        let log_m = Rc::clone(&log_c);
                        let m = memo(move || {
                            let v = user.get().expect("the memo ran on the None that closes its branch");
                            log_m.borrow_mut().push(format!("memo sees {v}"));
                            v
                        });
                        effect(move || {
                            let v = m.get();
                            log_c.borrow_mut().push(format!("child sees {v}"));
                        });
                    }))
                });
                *slot.borrow_mut() = Some(owned);
            }
            log_p.borrow_mut().push(format!("parent sees {v:?}"));
        });
        user
    });
    (log, user)
}

#[test]
fn regression_a_branch_memo_never_runs_on_the_state_that_closes_its_branch() {
    let world = World::new();
    let (log, user) = parent_with_child_memo(&world, |f| f());
    log.borrow_mut().clear();
    user.set(None);
    world.flush();
    assert_eq!(*log.borrow(), vec!["parent sees None".to_string()]);
}

#[test]
fn a_branch_memo_built_unanchored_still_waits_for_its_parent() {
    let world = World::new();
    let (log, user) = parent_with_child_memo(&world, unanchored);
    log.borrow_mut().clear();
    user.set(None);
    world.flush();
    assert_eq!(*log.borrow(), vec!["parent sees None".to_string()]);
}

#[test]
fn a_kept_branch_memo_runs_after_its_parent_with_the_new_value() {
    let world = World::new();
    let (log, user) = parent_with_child_memo(&world, |f| f());
    log.borrow_mut().clear();
    user.set(Some(2));
    world.flush();
    assert_eq!(
        *log.borrow(),
        vec!["parent sees Some(2)".to_string(), "memo sees 2".to_string(), "child sees 2".to_string()]
    );
}

#[test]
fn a_branch_memo_waits_for_a_parent_two_levels_up() {
    // The outer driver closes the branch; the inner one, which built the
    // memo, isn't dirty at all.
    let world = World::new();
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let user = world.enter(|| {
        let user = signal(Some(1i32));
        let still = signal(());
        let slot: Rc<RefCell<Option<Owned>>> = Rc::default();
        let log_o = Rc::clone(&log);
        effect(move || {
            let v = user.get();
            drop(slot.borrow_mut().take());
            if v.is_some() {
                let log_i = Rc::clone(&log_o);
                let ((), owned) = collect_owned(|| {
                    effect(move || {
                        still.get();
                        let log_m = Rc::clone(&log_i);
                        memo(move || {
                            let v = user.get().expect("the memo ran on the None that closes its branch");
                            log_m.borrow_mut().push(format!("memo sees {v}"));
                            v
                        });
                    });
                });
                *slot.borrow_mut() = Some(owned);
            }
            log_o.borrow_mut().push(format!("outer sees {v:?}"));
        });
        user
    });
    log.borrow_mut().clear();
    user.set(None);
    world.flush();
    assert_eq!(*log.borrow(), vec!["outer sees None".to_string()]);
}

#[test]
fn a_branch_memo_waits_for_the_memo_its_parent_reads() {
    // The parent is dirtied by a memo, so whether it runs is known only once
    // that memo has settled.
    let world = World::new();
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let user = world.enter(|| {
        let user = signal(Some(1i32));
        let signed_in = memo(move || user.get().is_some());
        let slot: Rc<RefCell<Option<Owned>>> = Rc::default();
        let log_p = Rc::clone(&log);
        effect(move || {
            let shown = signed_in.get();
            drop(slot.borrow_mut().take());
            if shown {
                let log_m = Rc::clone(&log_p);
                let ((), owned) = collect_owned(|| {
                    memo(move || {
                        let v = user.get().expect("the memo ran on the None that closes its branch");
                        log_m.borrow_mut().push(format!("memo sees {v}"));
                        v
                    });
                });
                *slot.borrow_mut() = Some(owned);
            }
            log_p.borrow_mut().push(format!("parent shows {shown}"));
        });
        user
    });
    log.borrow_mut().clear();
    user.set(None);
    world.flush();
    assert_eq!(*log.borrow(), vec!["parent shows false".to_string()]);
}

#[test]
fn a_branch_memo_waits_for_a_newer_memo_its_parent_starts_reading() {
    // The parent keeps its branch while it switches from reading `user` to
    // reading `signed_in`, a memo created after the branch's memo, which so
    // ranks above it. The branch's memo has to rank past `signed_in` before
    // its parent's turn is known.
    let world = World::new();
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let via: Rc<Cell<Option<Memo<bool>>>> = Rc::default();
    let (user, switched) = world.enter(|| {
        let user = signal(Some(1i32));
        let switched = signal(false);
        let slot: Rc<RefCell<Option<Owned>>> = Rc::default();
        let log_p = Rc::clone(&log);
        let via = Rc::clone(&via);
        effect(move || {
            let shown = match (switched.get(), via.get()) {
                (true, Some(signed_in)) => signed_in.get(),
                _ => user.get().is_some(),
            };
            if !shown {
                drop(slot.borrow_mut().take());
            } else if slot.borrow().is_none() {
                let log_m = Rc::clone(&log_p);
                let ((), owned) = collect_owned(|| {
                    memo(move || {
                        let v = user.get().expect("the memo ran on the None that closes its branch");
                        log_m.borrow_mut().push(format!("memo sees {v}"));
                        v
                    });
                });
                *slot.borrow_mut() = Some(owned);
            }
            log_p.borrow_mut().push(format!("parent shows {shown}"));
        });
        (user, switched)
    });
    via.set(Some(world.enter(|| memo(move || user.get().is_some()))));
    switched.set(true);
    world.flush();
    log.borrow_mut().clear();
    user.set(None);
    world.flush();
    assert_eq!(*log.borrow(), vec!["parent shows false".to_string()]);
}

#[test]
fn a_memo_reading_a_waiting_memo_waits_with_it() {
    // A memo outside the branch reads `user` and the branch's memo of it:
    // it must see the two agree, so it waits while the branch's memo does.
    let world = World::new();
    let out: Rc<Cell<Option<Memo<i32>>>> = Rc::default();
    let user = world.enter(|| {
        let user = signal(Some(1i32));
        let slot: Rc<RefCell<Option<Owned>>> = Rc::default();
        let out = Rc::clone(&out);
        effect(move || {
            let v = user.get();
            if v.is_none() {
                drop(slot.borrow_mut().take());
            } else if slot.borrow().is_none() {
                let ((), owned) = collect_owned(|| {
                    out.set(Some(memo(move || user.get().expect("ran on None") * 10)));
                });
                *slot.borrow_mut() = Some(owned);
            }
        });
        user
    });
    let tenfold = out.get().expect("the branch is built");
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen_e = Rc::clone(&seen);
    world.enter(|| {
        memo(move || {
            let pair = (user.get(), tenfold.get());
            seen_e.borrow_mut().push(format!("{pair:?}"));
        })
    });
    seen.borrow_mut().clear();
    user.set(Some(2));
    world.flush();
    assert_eq!(*seen.borrow(), vec!["(Some(2), 20)".to_string()], "it saw the branch's memo stale");
}

// ============================================================================
// Multi-world routing
// ============================================================================

#[test]
fn cross_world_write_stages_into_the_signals_world() {
    let a = World::new();
    let b = World::new();
    let sa = a.enter(|| signal(0));
    let a_runs = watch(&a, sa);
    let tb = b.enter(|| signal(1));
    // The B-world effect writes the A-world signal: the write must route to
    // A's queue no matter that B is ambient and running.
    b.enter(|| effect(move || sa.set(tb.get())));
    // The creation run already staged sa=1 — into A, invisibly.
    assert_eq!(sa.get(), 0);
    assert_eq!(a_runs.get(), 1);

    b.flush();
    assert_eq!(sa.get(), 0, "B's flush must not commit A's staged writes");
    assert_eq!(a_runs.get(), 1, "B's flush must not run A's effects");

    a.flush();
    assert_eq!(sa.get(), 1, "A's own flush delivers the cross-world write");
    assert_eq!(a_runs.get(), 2);

    tb.set(5);
    b.flush(); // re-runs the B-effect, staging sa=5 into A
    assert_eq!(sa.get(), 1);
    a.flush();
    assert_eq!(sa.get(), 5);
}

#[test]
fn cross_world_read_creates_no_subscription() {
    let a = World::new();
    let b = World::new();
    let sa = a.enter(|| signal(0));
    let b_runs = counter();
    b.enter(|| {
        let b_runs = Rc::clone(&b_runs);
        effect(move || {
            let _ = sa.get();
            bump(&b_runs);
        });
    });
    assert_eq!(b_runs.get(), 1);
    sa.set(7);
    a.flush();
    b.flush();
    assert_eq!(b_runs.get(), 1, "a B-effect reading an A-signal subscribes nothing in A");
}

#[test]
fn parallel_worlds_flush_and_drop_independently() {
    let worlds: Vec<World> = (0..3).map(|_| World::new()).collect();
    let sigs: Vec<Signal<i32>> = worlds.iter().map(|w| w.enter(|| signal(0))).collect();
    let runs: Vec<Rc<Cell<usize>>> =
        worlds.iter().zip(&sigs).map(|(w, &s)| watch(w, s)).collect();

    for s in &sigs {
        s.set(1);
    }
    worlds[1].flush();
    assert_eq!(
        (runs[0].get(), runs[1].get(), runs[2].get()),
        (1, 2, 1),
        "only the flushed world's effects ran"
    );
    assert_eq!((sigs[0].get(), sigs[1].get(), sigs[2].get()), (0, 1, 0));

    worlds[0].flush();
    worlds[2].flush();
    assert_eq!((runs[0].get(), runs[1].get(), runs[2].get()), (2, 2, 2));

    // Dropping one world leaves the others fully functional.
    let mut it = worlds.into_iter();
    let w0 = it.next().unwrap();
    let w1 = it.next().unwrap();
    let w2 = it.next().unwrap();
    drop(w0);
    sigs[1].set(9);
    w1.flush();
    assert_eq!((sigs[1].get(), runs[1].get()), (9, 3));
    sigs[2].set(9);
    w2.flush();
    assert_eq!((sigs[2].get(), runs[2].get()), (9, 3));
    sigs[0].set(9); // dead-world write: silent no-op
}

#[test]
fn dropping_one_world_leaves_others_working() {
    let w1 = World::new();
    let w2 = World::new();
    let s1 = w1.enter(|| signal(0));
    let s2 = w2.enter(|| signal(0));
    let runs2 = watch(&w2, s2);
    drop(w1);
    let _ = s1; // dead-world handle: writes no-op (covered elsewhere)
    s2.set(9);
    w2.flush();
    assert_eq!((s2.get(), runs2.get()), (9, 2), "surviving worlds are unaffected");
}

// ============================================================================
// Generational staleness + ownership teardown
// ============================================================================

#[test]
#[should_panic(expected = "idealyst[stale-signal-handle]")]
fn stale_signal_read_panics() {
    let world = World::new();
    let (s, owned) = world.enter(|| collect_owned(|| signal(1i32)));
    drop(owned); // frees the slot, bumping its generation
    // A fresh signal reuses the freed slot (different T — the generation
    // check is what makes this ABA-safe).
    let _fresh = world.enter(|| signal(7u64));
    let _ = s.get();
}

#[test]
#[should_panic(expected = "idealyst[stale-signal-handle]")]
fn stale_signal_write_panics() {
    // Stale writes in a LIVE world panic too (unlike dead-world writes,
    // which no-op): the world is running, so a write through a freed slot is
    // a use-after-unmount logic error worth surfacing loudly.
    let world = World::new();
    let (s, owned) = world.enter(|| collect_owned(|| signal(1i32)));
    drop(owned);
    s.set(2);
}

#[test]
fn dropping_owned_runs_cleanups_and_frees_slots() {
    let world = World::new();
    let cleaned = counter();
    let (s, owned) = world.enter(|| {
        collect_owned(|| {
            let s = signal(1);
            let cleaned = Rc::clone(&cleaned);
            effect(move || {
                let cleaned = Rc::clone(&cleaned);
                move || bump(&cleaned)
            });
            s
        })
    });
    assert_eq!(owned.len(), 2, "one signal + one effect collected");
    assert_eq!(cleaned.get(), 0);
    assert_eq!(s.get(), 1, "live while the Owned lives");
    drop(owned);
    assert_eq!(cleaned.get(), 1, "effect cleanups run at scope teardown");
    // The freed slots are recycled for new creations under a new generation.
    let s2 = world.enter(|| signal(99u64));
    assert_eq!(s2.get(), 99);
}

#[test]
fn nested_collectors_own_their_scopes_independently() {
    let world = World::new();
    let c_outer = counter();
    let c_inner = counter();
    let (inner_owned, outer_owned) = world.enter(|| {
        collect_owned(|| {
            let c = Rc::clone(&c_outer);
            effect(move || {
                let c = Rc::clone(&c);
                move || bump(&c)
            });
            let ((), inner_owned) = collect_owned(|| {
                let c = Rc::clone(&c_inner);
                effect(move || {
                    let c = Rc::clone(&c);
                    move || bump(&c)
                });
            });
            inner_owned
        })
    });
    assert_eq!(outer_owned.len(), 1, "the inner scope's effect is NOT in the outer collector");
    drop(outer_owned);
    assert_eq!((c_outer.get(), c_inner.get()), (1, 0), "outer teardown leaves the inner scope live");
    drop(inner_owned);
    assert_eq!((c_outer.get(), c_inner.get()), (1, 1));
}

// ============================================================================
// Guarded-set decomposition — set / set_always / touch /
// set_untracked, staged-commit flavor (mirrors runtime-core's
// reactive/tests.rs notify-semantics section, with flush as the window).
// ============================================================================

#[test]
fn set_skips_when_value_unchanged() {
    let world = World::new();
    let s = world.enter(|| signal(7i32));
    let runs = watch(&world, s);
    assert_eq!(runs.get(), 1, "initial effect run");
    s.set(7); // same value
    world.flush();
    assert_eq!(runs.get(), 1, "no re-run on no-op set");
    s.set(8); // real change
    world.flush();
    assert_eq!(runs.get(), 2, "re-run on real change");
}

#[test]
fn set_always_notifies_when_value_unchanged() {
    let world = World::new();
    let s = world.enter(|| signal(7i32));
    let runs = watch(&world, s);
    s.set_always(7); // same value, but `set_always` always notifies
    world.flush();
    assert_eq!(runs.get(), 2);
}

#[test]
fn touch_notifies_without_writing() {
    let world = World::new();
    let s = world.enter(|| signal(7i32));
    let runs = watch(&world, s);
    s.touch();
    world.flush();
    assert_eq!(runs.get(), 2, "touch wakes subscribers");
    assert_eq!(s.peek(), 7, "touch writes nothing");
}

#[test]
fn set_untracked_writes_without_notifying() {
    let world = World::new();
    let s = world.enter(|| signal(7i32));
    let runs = watch(&world, s);
    s.set_untracked(9);
    assert_eq!(s.peek(), 9, "the silent write hits the COMMITTED value immediately (no flush)");
    world.flush();
    assert_eq!(runs.get(), 1, "silent write must not fan out");
    // A later touch delivers the silently-written value.
    s.touch();
    world.flush();
    assert_eq!(runs.get(), 2);
}

#[test]
fn set_untracked_then_equal_set_skips_fanout() {
    // The guarded set compares against the CURRENT committed value,
    // including one put there by a silent write: set_untracked(9) then
    // set(9) is a no-op fan-out-wise.
    let world = World::new();
    let s = world.enter(|| signal(7i32));
    let runs = watch(&world, s);
    s.set_untracked(9);
    s.set(9);
    world.flush();
    assert_eq!(runs.get(), 1, "equal to silently-written value → no fan-out");
}

#[test]
fn set_net_zero_flush_window_skips_fanout() {
    // A → B → A within one flush window nets to no change: last-write-wins
    // staging gives window-initial comparison for free.
    let world = World::new();
    let s = world.enter(|| signal(1i32));
    let runs = watch(&world, s);
    s.set(2);
    s.set(1); // back to the committed value
    world.flush();
    assert_eq!(runs.get(), 1, "net-zero window must not fan out");
}

#[test]
fn set_net_change_flush_fires_once() {
    let world = World::new();
    let s = world.enter(|| signal(1i32));
    let runs = watch(&world, s);
    s.set(2);
    s.set(3); // net change 1 → 3
    world.flush();
    assert_eq!(runs.get(), 2, "net change fans out exactly once");
    assert_eq!(s.get(), 3);
}

#[test]
fn set_always_taints_flush_window_forcing_notify() {
    let world = World::new();
    let s = world.enter(|| signal(1i32));
    let runs = watch(&world, s);
    s.set(1); // no-op on its own...
    s.set_always(1); // ...but a force-write taints the window
    world.flush();
    assert_eq!(runs.get(), 2, "force-write notifies despite net-zero");
}

#[test]
fn touch_taints_flush_window_forcing_notify() {
    let world = World::new();
    let s = world.enter(|| signal(1i32));
    let runs = watch(&world, s);
    s.set(1); // net-zero on its own...
    s.touch(); // ...but touch taints the window
    world.flush();
    assert_eq!(runs.get(), 2, "touch notifies despite net-zero window");
    assert_eq!(s.get(), 1);
}

#[test]
fn set_nan_always_notifies() {
    // NaN != NaN, so a NaN-valued commit is never "unchanged".
    let world = World::new();
    let s = world.enter(|| signal(0.0f64));
    let runs = watch(&world, s);
    s.set(f64::NAN);
    world.flush();
    assert_eq!(runs.get(), 2, "0.0 → NaN is a change");
    s.set(f64::NAN);
    world.flush();
    assert_eq!(runs.get(), 3, "NaN → NaN still notifies (NaN != NaN)");
}

// ============================================================================
// with() borrow-reads, untrack globality, flush introspection
// ============================================================================

/// Deliberately NOT Clone: `with`/`set` compiling against it proves the
/// borrow-read path never clones.
#[derive(PartialEq)]
struct Opaque(i32);

#[test]
fn with_reads_without_cloning_and_tracks() {
    let world = World::new();
    let s = world.enter(|| signal(Opaque(1)));
    let seen = Rc::new(Cell::new(0));
    let untracked_runs = counter();
    world.enter(|| {
        let seen = Rc::clone(&seen);
        effect(move || seen.set(s.with(|v| v.0)));
        let untracked_runs = Rc::clone(&untracked_runs);
        effect(move || {
            let _ = s.with_untracked(|v| v.0);
            bump(&untracked_runs);
        });
    });
    assert_eq!(seen.get(), 1);
    s.set(Opaque(2));
    world.flush();
    assert_eq!(seen.get(), 2, "with() is a tracked read");
    assert_eq!(untracked_runs.get(), 1, "with_untracked() subscribes nothing");
    s.update(|v| Opaque(v.0 + 1)); // update() needs no Clone either
    world.flush();
    assert_eq!(seen.get(), 3);
}

#[test]
fn untrack_suspends_tracking_globally_across_worlds() {
    // The documented untrack decision: suspension is a property of the code
    // region (a global depth counter), not of the ambient world. Entering
    // ANOTHER world changes only the creation ambient — a tracked read of
    // the running effect's own-world signal still subscribes (first effect),
    // and untrack must suppress exactly that (second effect).
    let a = World::new();
    let b = World::new();
    let sa = a.enter(|| signal(0));
    let tracked_runs = counter();
    let untracked_runs = counter();
    a.enter(|| {
        let b2 = b.clone();
        let tracked_runs = Rc::clone(&tracked_runs);
        effect(move || {
            b2.enter(|| {
                let _ = sa.get(); // A-signal read from an A-effect, via B's ambient
            });
            bump(&tracked_runs);
        });
        let b2 = b.clone();
        let untracked_runs = Rc::clone(&untracked_runs);
        effect(move || {
            b2.enter(|| untrack(|| { let _ = sa.get(); }));
            bump(&untracked_runs);
        });
    });
    sa.set(1);
    a.flush();
    assert_eq!(tracked_runs.get(), 2, "enter() must not affect tracking — the read subscribed");
    assert_eq!(untracked_runs.get(), 1, "untrack suspends tracking regardless of the ambient world");
}

#[test]
fn is_flushing_reports_active_flush() {
    let world = World::new();
    let s = world.enter(|| signal(0));
    let during = Rc::new(Cell::new(false));
    world.enter(|| {
        let during = Rc::clone(&during);
        effect(move || {
            s.get();
            during.set(is_flushing());
        });
    });
    assert!(!during.get(), "the creation run happens outside any flush");
    assert!(!is_flushing());
    assert!(!world.is_flushing());
    s.set(1);
    world.flush();
    assert!(during.get(), "effects re-run by flush see is_flushing() == true");
    assert!(!is_flushing(), "cleared once the flush returns");
    assert!(!world.is_flushing());
}

#[test]
#[should_panic(expected = "idealyst[reentrant-flush]")]
fn reentrant_flush_panics() {
    let world = World::new();
    let s = world.enter(|| signal(0));
    let w2 = world.clone();
    world.enter(|| {
        effect(move || {
            if s.get() == 1 {
                w2.flush(); // same-world flush from inside its own effect
            }
        });
    });
    s.set(1);
    world.flush();
}

#[test]
fn handles_are_copy() {
    fn assert_copy<T: Copy>() {}
    assert_copy::<Signal<String>>();
    assert_copy::<ReadSignal<Vec<u8>>>();
    assert_copy::<WriteSignal<String>>();
    assert_copy::<Effect>();
    assert_copy::<Memo<String>>();
}

// ============================================================================
// Nested-effect tracking context + Owned::merge
// ============================================================================

#[test]
fn effect_created_inside_untrack_still_tracks() {
    // Regression for the scene's structural drivers: subtree builds run
    // inside `untrack()`, and every
    // nested driver/binding effect is CREATED — and first-run — inside that
    // window. That first run is the only dependency-collection pass the
    // effect gets, so its body must be a fresh tracking context. Before
    // `run_effect` reset `untrack_depth`, this effect never re-ran.
    let world = World::new();
    let runs = counter();
    let s = world.enter(|| signal(0));
    world.enter(|| {
        untrack(|| {
            let runs = Rc::clone(&runs);
            effect(move || {
                let _ = s.get();
                bump(&runs);
            });
        });
    });
    assert_eq!(runs.get(), 1);
    s.set(1);
    world.flush();
    assert_eq!(
        runs.get(),
        2,
        "the nested effect's body is its own tracking context — it subscribed despite the enclosing untrack"
    );
}

#[test]
fn untrack_window_restored_after_nested_effect_run() {
    // The inverse guard: once the nested effect's first run returns, the
    // enclosing untrack window is back in force — reads after the nested
    // creation still subscribe nothing.
    let world = World::new();
    let outer_runs = counter();
    let s = world.enter(|| signal(0));
    world.enter(|| {
        let outer_runs = Rc::clone(&outer_runs);
        effect(move || {
            bump(&outer_runs);
            untrack(|| {
                effect(move || {}); // nested creation resets tracking for ITS body only
                let _ = s.get(); // must still be untracked out here
            });
        });
    });
    s.set(1);
    world.flush();
    assert_eq!(
        outer_runs.get(),
        1,
        "the untracked read after the nested effect's run did not subscribe the outer effect"
    );
}

#[test]
fn owned_merge_folds_scopes_into_one_drop() {
    // The scene layer folds Element::Owned component scopes into the
    // enclosing Realized's Owned. Merged slots must (a) survive the donor
    // Owned's death and (b) all be freed — cleanups first — when the
    // merged-into Owned drops.
    let world = World::new();
    let drops = counter();
    let (host_sig, mut host) = world.enter(|| collect_owned(|| signal(1)));
    let (donor_probe, donor) = world.enter(|| {
        let drops = Rc::clone(&drops);
        collect_owned(move || {
            let drops = Rc::clone(&drops);
            effect(move || {
                let drops = Rc::clone(&drops);
                move || bump(&drops)
            });
            signal(2)
        })
    });
    host.merge(donor); // donor's emptied shell drops here — must be a no-op
    assert_eq!(drops.get(), 0, "merge itself tears nothing down");
    assert_eq!(host.len(), 3, "host now owns its signal + the donor's effect and signal");
    assert_eq!(donor_probe.get(), 2, "donor slots stay live after the merge");
    drop(host);
    assert_eq!(drops.get(), 1, "dropping the merged-into Owned runs the donor's cleanups");
    let host_sig = host_sig; // both scopes' slots are gone: stale handles panic
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| host_sig.get()));
    assert!(panicked.is_err(), "the host's own slot was freed too");
}

#[test]
fn unscoped_creations_survive_the_enclosing_collector() {
    // The world-lifetime-service escape hatch (the style engine's
    // per-world theme state):
    // a signal/effect created via `unscoped` inside a `collect_owned`
    // scope must NOT be collected — it lives until the world drops.
    let world = World::new();
    let fires = counter();
    let (service_sig, owned) = world.enter(|| {
        collect_owned(|| {
            let fires = Rc::clone(&fires);
            // World-root-owned: survives the Owned drop below.
            let sig = unscoped(|| signal(1));
            unscoped(move || {
                effect(move || {
                    let _ = sig.get();
                    bump(&fires);
                })
            });
            // Collected: dies with the Owned.
            let _scoped = signal(0);
            sig
        })
    });
    assert_eq!(fires.get(), 1, "driver-style effect ran once at creation");
    drop(owned);
    // Both the signal and the effect survived the collector's death.
    world.enter(|| service_sig.set(2));
    world.flush();
    assert_eq!(fires.get(), 2, "unscoped effect still re-fires after the scope died");
    assert_eq!(service_sig.get(), 2, "unscoped signal still lives after the scope died");
}

#[test]
fn unscoped_restores_the_collector_stack() {
    // A collect_owned around an unscoped region still collects what's
    // created AFTER the region — the stack is restored verbatim.
    let world = World::new();
    world.enter(|| {
        let (sig_after, owned) = collect_owned(|| {
            unscoped(|| signal(10));
            signal(20)
        });
        assert_eq!(owned.len(), 1, "only the post-unscoped creation was collected");
        assert_eq!(sig_after.get(), 20);
    });
}

#[test]
fn raw_id_distinguishes_live_signals_and_slot_reuse() {
    // `raw_id` feeds external registries (JS binding maps, notifier
    // dedup): distinct live signals get distinct ids, the low 32 bits
    // are the slot (u32-truncating consumers stay collision-free among
    // live signals of one world), and a freed slot's next occupant gets
    // a DIFFERENT full-width id (generation bits).
    let world = World::new();
    world.enter(|| {
        let a = signal(1u32);
        let b = signal(2u32);
        assert_ne!(a.raw_id(), b.raw_id(), "distinct live signals");
        assert_ne!(
            a.raw_id() as u32,
            b.raw_id() as u32,
            "u32 truncation keeps live-signal uniqueness (slot bits)"
        );

        // Free `s`'s slot by dropping its collecting scope, then create
        // a new signal that reuses it: full ids must differ (gen bits).
        let (first_id, owned) = collect_owned(|| signal(3u32).raw_id());
        drop(owned);
        let reused = signal(4u32);
        if reused.raw_id() as u32 == first_id as u32 {
            assert_ne!(
                reused.raw_id(),
                first_id,
                "reused slot carries a bumped generation in the id"
            );
        }
    });
}

/// `raw_id` is one identity per signal SLOT, shared by every handle half
/// (read half, memo cache) — external registries (JS text bindings, the
/// notifier dedup table) rely on the halves agreeing.
#[test]
fn raw_id_agrees_across_handle_halves() {
    let world = World::new();
    world.enter(|| {
        let s = signal(1);
        assert_eq!(
            s.raw_id(),
            s.read_only().raw_id(),
            "read half aliases the signal slot"
        );
        let m = memo(move || s.get() * 2);
        assert_eq!(m.raw_id(), m.raw_id(), "memo id is stable");
        assert_ne!(
            s.raw_id(),
            m.raw_id(),
            "memo cache is its own slot, distinct id"
        );
    });
}

// ============================================================================
// Dep-reconcile (stable-deps fast path) — regression suite for the
// pending-frame + diff scheme that replaced unsubscribe-all-upfront.
// ============================================================================

/// Stable deps across many re-runs keep delivering (the fast path must
/// not silently drop the subscription it skipped re-creating).
#[test]
fn stable_deps_rerun_keeps_delivering() {
    let world = World::new();
    world.enter(|| {
        let a = signal(0);
        let runs = std::rc::Rc::new(Cell::new(0));
        let runs_c = runs.clone();
        let _e = effect(move || {
            let _ = a.get();
            runs_c.set(runs_c.get() + 1);
        });
        for i in 1..=10 {
            a.set(i);
            world.flush();
        }
        assert_eq!(runs.get(), 11, "1 initial + 10 committed re-runs");
    });
}

/// A dep dropped between runs unsubscribes: bumps of the dropped signal
/// no longer re-run the effect (the diff's removal half).
#[test]
fn conditional_dep_switch_unsubscribes_the_dropped_signal() {
    let world = World::new();
    world.enter(|| {
        let use_a = signal(true);
        let a = signal(0);
        let b = signal(0);
        let runs = std::rc::Rc::new(Cell::new(0));
        let runs_c = runs.clone();
        let _e = effect(move || {
            if use_a.get() {
                let _ = a.get();
            } else {
                let _ = b.get();
            }
            runs_c.set(runs_c.get() + 1);
        });
        assert_eq!(runs.get(), 1);
        use_a.set(false); // switch to b
        world.flush();
        assert_eq!(runs.get(), 2);
        a.set(1); // a is no longer a dep
        world.flush();
        assert_eq!(runs.get(), 2, "dropped dep must not re-run the effect");
        b.set(1);
        world.flush();
        assert_eq!(runs.get(), 3, "the new dep delivers");
    });
}

/// Reading the same signal several times in one run subscribes ONCE
/// (same-run dedupe lives in the pending frame now).
#[test]
fn duplicate_reads_in_one_run_subscribe_once() {
    let world = World::new();
    world.enter(|| {
        let a = signal(0);
        let runs = std::rc::Rc::new(Cell::new(0));
        let runs_c = runs.clone();
        let _e = effect(move || {
            let _ = a.get() + a.get() + a.get();
            runs_c.set(runs_c.get() + 1);
        });
        a.set(1);
        world.flush();
        assert_eq!(runs.get(), 2, "one commit → one re-run, not three");
    });
}

/// A dep freed (and its slot reused) INSIDE the effect body must not
/// leave a subscription against the slot's new occupant — the gen rides
/// in the pending frame exactly for this window.
#[test]
fn dep_slot_reuse_inside_body_does_not_subscribe_new_occupant() {
    let world = World::new();
    world.enter(|| {
        // The doomed signal lives in its own Owned so the effect body can
        // free it after reading it.
        let (doomed, owned) = collect_owned(|| signal(7));
        let owned = std::cell::RefCell::new(Some(owned));
        let replacement: std::rc::Rc<Cell<Option<Signal<i32>>>> =
            std::rc::Rc::new(Cell::new(None));
        let replacement_c = replacement.clone();
        let runs = std::rc::Rc::new(Cell::new(0));
        let runs_c = runs.clone();
        let _e = effect(move || {
            runs_c.set(runs_c.get() + 1);
            if let Some(owned) = owned.borrow_mut().take() {
                let _ = doomed.get(); // read, then free within the same run
                drop(owned);
                // Reuse the freed slot immediately (world-root-owned).
                replacement_c.set(Some(untrack(|| signal(100))));
            }
        });
        assert_eq!(runs.get(), 1);
        let replacement = replacement.get().expect("created in first run");
        replacement.set(101);
        world.flush();
        assert_eq!(
            runs.get(),
            1,
            "the reused slot's new occupant must not wake the effect"
        );
    });
}

/// Growing fan-out under repeated shared-signal commits stays correct:
/// every subscriber re-runs exactly once per commit (the shape the
/// stable-deps path optimizes — N effects on one signal).
#[test]
fn shared_signal_fan_out_reruns_each_subscriber_once_per_commit() {
    let world = World::new();
    world.enter(|| {
        let shared = signal(0u32);
        let total = std::rc::Rc::new(Cell::new(0usize));
        let mut effects = Vec::new();
        for _ in 0..50 {
            let total_c = total.clone();
            effects.push(effect(move || {
                let _ = shared.get();
                total_c.set(total_c.get() + 1);
            }));
        }
        assert_eq!(total.get(), 50);
        for i in 1..=3 {
            shared.set(i);
            world.flush();
        }
        assert_eq!(total.get(), 50 + 3 * 50, "once per subscriber per commit");
    });
}

/// `is_entered` — the handler-safety probe: true only while a live world
/// is ambient. Event handlers run OUTSIDE `World::enter`, and the
/// vocabulary's handler-safe surfaces (theme swap, viewport source) fork
/// on this probe instead of letting the ambient `inject` panic — the
/// "set_theme from a button handler aborts" bug class.
#[test]
fn is_entered_tracks_ambient_world() {
    assert!(!is_entered(), "no world entered at test start");
    let world = World::new();
    world.enter(|| {
        assert!(is_entered(), "inside enter the ambient world is live");
        let inner = World::new();
        inner.enter(|| assert!(is_entered(), "nested enter stays true"));
        assert!(is_entered(), "back to the outer enter");
    });
    assert!(!is_entered(), "exiting the last enter clears the probe");
}

/// `Memo::read_only` hands out the cache signal's observe half: tracked
/// reads subscribe like any ReadSignal, and the memo's derivation-class
/// recompute still settles before reactions (the value a reaction sees
/// through the ReadSignal is never stale within a flush).
#[test]
fn memo_read_only_is_a_live_read_signal() {
    let world = World::new();
    world.enter(|| {
        let src = signal(1u32);
        let doubled = memo(move || src.get() * 2);
        let read: ReadSignal<u32> = doubled.read_only();
        assert_eq!(read.get(), 2);

        let seen = counter();
        let seen_c = seen.clone();
        let last = Rc::new(Cell::new(0u32));
        let last_c = last.clone();
        let _e = effect(move || {
            last_c.set(read.get());
            bump(&seen_c);
        });
        assert_eq!(seen.get(), 1);

        src.set(5);
        world.flush();
        assert_eq!(last.get(), 10, "reaction sees the settled memo value");
        assert_eq!(seen.get(), 2);

        // Equality cut still holds through the ReadSignal view.
        src.set_always(5);
        world.flush();
        assert_eq!(seen.get(), 2, "equal recompute must not wake the reader");
    });
}

/// `in_effect()` — the scope-anchored-scheduling probe: true exactly
/// while an effect body runs (creation-time first run AND flush
/// re-runs), false during plain build code and outside any world.
#[test]
fn in_effect_tracks_effect_bodies_only() {
    assert!(!in_effect(), "outside any world");
    let world = World::new();
    world.enter(|| {
        assert!(!in_effect(), "entered but no effect running");
        let observed_initial = Rc::new(Cell::new(false));
        let observed_rerun = Rc::new(Cell::new(false));
        let (oi, or) = (observed_initial.clone(), observed_rerun.clone());
        let src = signal(0u32);
        let _e = effect(move || {
            if src.get() == 0 {
                oi.set(in_effect());
            } else {
                or.set(in_effect());
            }
        });
        assert!(observed_initial.get(), "true during the creation-time run");
        assert!(!in_effect(), "false again after the run returns");
        src.set(1);
        world.flush();
        assert!(observed_rerun.get(), "true during a flush re-run");
    });
    assert!(!in_effect());
}

/// `unanchored` hides the running effect from the code it wraps, so a
/// teardown registered while BUILDING a subtree anchors to that subtree's
/// collector instead of to whichever driver effect triggered the build.
#[test]
fn unanchored_hides_the_running_effect_from_a_nested_build() {
    let world = World::new();
    world.enter(|| {
        let fired = Rc::new(Cell::new(0u32));
        let src = signal(0u32);
        let owned_slot: Rc<RefCell<Option<Owned>>> = Rc::new(RefCell::new(None));

        let (f, slot) = (fired.clone(), owned_slot.clone());
        let _driver = effect(move || {
            // Re-runs on every `src` write; the subtree it builds does not
            // belong to it.
            let _ = src.get();
            if slot.borrow().is_some() {
                return;
            }
            let f = f.clone();
            let ((), owned) = collect_owned(|| {
                unanchored(|| {
                    assert!(!in_effect(), "the build must not see the driver");
                    on_scope_drop(move || f.set(f.get() + 1));
                })
            });
            *slot.borrow_mut() = Some(owned);
        });

        // The driver re-runs — repeatedly — and the subtree's teardown must
        // NOT fire: nothing dropped it.
        src.set(1);
        world.flush();
        src.set(2);
        world.flush();
        assert_eq!(fired.get(), 0, "teardown anchored to the driver would fire here");

        // Dropping the subtree's own scope is what fires it.
        drop(owned_slot.borrow_mut().take());
        assert_eq!(fired.get(), 1, "the collector owns the teardown");
    });
}

/// The suspension is exact: an effect CREATED inside `unanchored` still
/// collects its own dependencies (it pushes itself onto the emptied stack),
/// and the outer effect's identity is restored on the way out — including
/// through a panic.
#[test]
fn unanchored_restores_the_stack_and_keeps_nested_effects_tracking() {
    let world = World::new();
    world.enter(|| {
        let src = signal(0u32);
        let runs = Rc::new(Cell::new(0u32));
        let r = runs.clone();
        let _nested = unanchored(|| {
            effect(move || {
                let _ = src.get();
                r.set(r.get() + 1);
            })
        });
        src.set(1);
        world.flush();
        assert_eq!(runs.get(), 2, "an effect made inside `unanchored` still subscribes");

        // A panicking body restores the outer stack, so the enclosing
        // effect keeps tracking afterwards.
        let seen = Rc::new(Cell::new(0u32));
        let s = seen.clone();
        let _outer = effect(move || {
            let _ = src.get();
            s.set(s.get() + 1);
            let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                unanchored(|| panic!("build failed"));
            }));
            assert!(panicked.is_err());
            assert!(in_effect(), "the outer effect is running again");
        });
        src.set(2);
        world.flush();
        assert_eq!(seen.get(), 2, "the outer effect still re-fires on its dep");
    });
}

// ============================================================================
// Staged-read diagnostic — the dev-build warning for the one 0.5 → 1.0 break
// that is neither a compile error nor a panic (`set(v)` then `get()` in one
// turn returns the PRE-set value).
//
// Every test drains first: `__take_staged_read_warnings` also clears the
// per-call-site dedupe table, so the suite is order-independent even under
// `--test-threads=1`, where all tests share one thread (and therefore one
// TLS `DIAG`).
// ============================================================================

#[cfg(debug_assertions)]
mod staged_read_diagnostic {
    use super::*;
    use std::cell::RefCell;

    fn drain() -> Vec<StagedReadWarning> {
        __take_staged_read_warnings()
    }

    /// The headline case: stage a write, read the same signal before the
    /// flush.
    #[test]
    fn staged_write_then_read_warns_and_names_both_sites() {
        let _ = drain();
        let world = World::new();
        world.enter(|| {
            let count = signal(0u32);
            let created_line = line!() - 1;
            count.set(count.peek() + 1);
            let read_line = line!() + 1;
            let observed = count.peek();
            // The value proves the hazard is real, not just reported.
            assert_eq!(observed, 0, "the read sees the COMMITTED value");

            let warnings = drain();
            assert_eq!(warnings.len(), 1, "one warning: {warnings:?}");
            let w = warnings[0];
            assert_eq!(w.read_site.line(), read_line, "names the read site");
            assert_eq!(w.created_at.line(), created_line, "names the creation site");
            assert!(w.read_site.file().ends_with("tests.rs"));
        });
    }

    /// After the flush the staged value IS the committed value, so the read
    /// is entirely correct — the diagnostic must be silent. This is the
    /// per-turn reset: `AnySignal::commit` takes `next`, which is the whole
    /// mechanism.
    #[test]
    fn read_after_flush_does_not_warn() {
        let _ = drain();
        let world = World::new();
        let sig = world.signal(0u32);
        sig.set(7);
        world.flush();
        assert_eq!(sig.peek(), 7);
        assert!(drain().is_empty(), "committed reads are silent");
    }

    /// The same signal read twice with a flush in between: the first read
    /// warns, the second must not — proving the flush boundary clears the
    /// PENDING state rather than the dedupe table doing the work. (The
    /// drain in the middle resets the dedupe table, so silence downstream
    /// can only come from `next` being `None`.)
    #[test]
    fn flush_boundary_clears_the_pending_state_not_just_the_dedupe() {
        let _ = drain();
        let world = World::new();
        let sig = world.signal(0u32);
        sig.set(7);
        assert_eq!(sig.peek(), 0);
        assert_eq!(drain().len(), 1, "pre-flush read warns");
        world.flush();
        assert_eq!(sig.peek(), 7);
        assert!(drain().is_empty(), "post-flush read is silent");
    }

    /// `update` is the fix the migration guide prescribes. It composes on
    /// the STAGED value and never routes through `read_signal`, so it must
    /// be silent — warning on the recommended remedy would be worse than
    /// not shipping the diagnostic at all.
    #[test]
    fn update_after_a_staged_set_does_not_warn() {
        let _ = drain();
        let world = World::new();
        let count = world.signal(0u32);
        count.update(|n| n + 1);
        count.update(|n| n + 1);
        assert!(drain().is_empty(), "update composes; it must not warn");
        world.flush();
        assert_eq!(count.peek(), 2, "and it really does compose");
    }

    /// A raf loop or animation driver hitting the same read every frame
    /// must produce ONE message, not one per frame. A firehose is worse
    /// than silence.
    #[test]
    fn the_same_call_site_warns_exactly_once() {
        let _ = drain();
        let world = World::new();
        let sig = world.signal(0u32);
        for _ in 0..64 {
            sig.set(1);
            let _ = sig.peek(); // ONE call site, 64 executions
        }
        let warnings = drain();
        assert_eq!(warnings.len(), 1, "deduped per call site: {warnings:?}");
    }

    /// Dedupe is per SITE, not global: a second offending line still gets
    /// its own message.
    #[test]
    fn two_distinct_call_sites_both_warn() {
        let _ = drain();
        let world = World::new();
        let sig = world.signal(0u32);
        sig.set(1);
        let first_line = line!() + 1;
        let _ = sig.peek();
        let second_line = line!() + 1;
        let _ = sig.peek();
        let warnings = drain();
        assert_eq!(warnings.len(), 2, "one per site: {warnings:?}");
        assert_eq!(warnings[0].read_site.line(), first_line);
        assert_eq!(warnings[1].read_site.line(), second_line);
    }

    /// Staging signal A must not implicate a read of signal B — the check
    /// is per-slot (`next.is_some()` on the slot being read), not a
    /// turn-wide "something is staged" flag.
    #[test]
    fn reading_a_different_signal_than_the_staged_one_does_not_warn() {
        let _ = drain();
        let world = World::new();
        let a = world.signal(0u32);
        let b = world.signal(0u32);
        a.set(1);
        assert_eq!(b.peek(), 0);
        assert!(drain().is_empty(), "b has nothing staged");
    }

    /// A read that SUBSCRIBED the running effect is re-delivered when the
    /// staged value commits — the effect re-runs with the fresh value, so
    /// the staleness is transient and self-correcting. Warning here would
    /// fire on the framework's own drivers (a binding effect created just
    /// after its signal was seeded) and on every memo settling against a
    /// sibling memo, which is what would make it noise rather than signal.
    #[test]
    fn a_tracked_read_inside_an_effect_does_not_warn() {
        let _ = drain();
        let world = World::new();
        let seen = counter();
        let s = seen.clone();
        world.enter(|| {
            let sig = signal(0u32);
            sig.set(1); // staged BEFORE the effect is created
            let _e = effect(move || {
                let _ = sig.get(); // tracked → subscribes → re-delivered
                bump(&s);
            });
        });
        assert!(drain().is_empty(), "subscribed reads self-correct");
        assert_eq!(seen.get(), 1);
        world.flush();
        assert_eq!(seen.get(), 2, "and the re-delivery really happens");
    }

    /// The converse of the rule above, and the `peek` decision made
    /// explicit: `peek` drops the SUBSCRIPTION, not the staging rule, so
    /// inside an effect it has no second chance and must warn.
    #[test]
    fn an_untracked_read_inside_an_effect_still_warns() {
        let _ = drain();
        let world = World::new();
        world.enter(|| {
            let sig = signal(0u32);
            sig.set(1);
            let _e = effect(move || {
                let _ = sig.peek(); // no subscription → stale value is final
            });
        });
        assert_eq!(drain().len(), 1, "peek has no re-delivery");
    }

    /// A cross-world read never subscribes (the kernel's deliberate
    /// no-cross-world-subscription rule), so it gets no re-delivery either
    /// and must warn even though it sits inside an effect.
    #[test]
    fn a_cross_world_read_inside_an_effect_still_warns() {
        let _ = drain();
        let a = World::new();
        let b = World::new();
        let shared = a.signal(0u32);
        shared.set(1); // staged into A
        b.enter(|| {
            let _e = effect(move || {
                let _ = shared.get(); // B-effect reading an A-signal
            });
        });
        assert_eq!(drain().len(), 1, "cross-world reads never subscribe");
    }

    /// `peek` and `with_untracked` return the committed value exactly like
    /// `get`/`with` do, so the staleness surprise is identical and all four
    /// reads warn. (Documented decision: `peek` means "do not subscribe
    /// me", never "I know this is pre-commit".)
    #[test]
    fn every_read_op_warns_including_peek_and_with_untracked() {
        let _ = drain();
        let world = World::new();
        let sig = world.signal(0u32);
        sig.set(1);
        let _ = sig.get();
        let _ = sig.peek();
        let _ = sig.with(|v| *v);
        let _ = sig.with_untracked(|v| *v);
        assert_eq!(drain().len(), 4, "get, peek, with, with_untracked");
    }

    /// Writes that do not stage a VALUE cannot make a read stale, so they
    /// must not arm the diagnostic: `touch` only forces a notification and
    /// `set_untracked` writes the committed value in place.
    #[test]
    fn touch_and_set_untracked_do_not_arm_the_diagnostic() {
        let _ = drain();
        let world = World::new();
        let sig = world.signal(0u32);
        sig.touch();
        assert_eq!(sig.peek(), 0);
        sig.set_untracked(5);
        assert_eq!(sig.peek(), 5, "set_untracked is immediately visible");
        assert!(drain().is_empty(), "neither stages a pending value");
    }

    /// Regression (hot-reload lab boot, `glue.rs` `From<Memo>` read site):
    /// a memo's derivation effect runs once at creation and stages `f()` on
    /// top of the `untrack(&f)` initial value, so until the first flush the
    /// cache carries a `next` EQUAL to its committed value. An untracked
    /// read in that window — a component build body reading a memo passed
    /// as a `Reactive` prop — returns exactly what the flush will commit,
    /// yet it warned. Equal staged values must not arm the diagnostic.
    #[test]
    fn a_fresh_memo_read_before_the_flush_does_not_warn() {
        let _ = drain();
        let world = World::new();
        world.enter(|| {
            let src = signal(3u32);
            let doubled = memo(move || src.get() * 2);
            assert_eq!(doubled.peek(), 6);
            assert!(drain().is_empty(), "a fresh memo's read is not stale");
        });
    }

    /// The equality exemption is about VALUES, not about which API staged
    /// them: a `set` of the committed value is silent, a `set` of a
    /// different one still warns.
    #[test]
    fn an_equal_staged_value_is_silent_and_a_different_one_warns() {
        let _ = drain();
        let world = World::new();
        let sig = world.signal(4u32);
        sig.set(4);
        assert_eq!(sig.peek(), 4);
        assert!(drain().is_empty(), "staged == committed: nothing is stale");
        sig.set(5);
        assert_eq!(sig.peek(), 4);
        assert_eq!(drain().len(), 1, "staged != committed: the read is stale");
    }

    /// A memo's cache signal must report the AUTHOR's `memo(...)` site, not
    /// runtime-world's internals — `#[track_caller]` does not propagate
    /// through the closure `World::memo` needs, so the site is threaded
    /// through `memo_at` by hand. Read straight out of the arena: a memo's
    /// cache can only be observed mid-stage from inside the flush, which is
    /// not reachable from a test body.
    #[test]
    fn a_memos_cache_signal_reports_the_authors_creation_site() {
        // Through the engine rather than the native arena, so the test
        // holds for every engine (the bridge keeps the author's site on
        // the bundle side).
        fn created_at_of<T>(m: &Memo<T>) -> SiteLoc {
            Active::signal_created_at(m.value.world, m.value.slot).expect("live signal")
        }

        let world = World::new();
        // Free `memo()` in an entered world.
        world.enter(|| {
            let src = signal(1u32);
            let ambient_line = line!() + 1;
            let m = memo(move || src.get() * 2);
            let site = created_at_of(&m);
            assert_eq!(site.line(), ambient_line, "free memo()");
            assert!(site.file().ends_with("tests.rs"));
        });
        // `World::memo`, which reaches `memo_at` through a closure.
        let src2 = world.signal(3u32);
        let method_line = line!() + 1;
        let m2 = world.memo(move || src2.get() + 1);
        let site = created_at_of(&m2);
        assert_eq!(site.line(), method_line, "World::memo");
        assert!(site.file().ends_with("tests.rs"));
    }

    /// Hosts route the message through their own log channel (web
    /// `console.warn`, NSLog, …) because runtime-world sits below
    /// runtime-shared's `Logger` and cannot call it. Without a sink the
    /// text goes to `eprintln!`.
    #[test]
    fn an_installed_sink_receives_the_message() {
        let _ = drain();
        let captured: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&captured);
        install_diagnostic_sink(Box::new(move |msg: &str| {
            sink.borrow_mut().push(msg.to_string());
        }));

        let world = World::new();
        let sig = world.signal(0u32);
        sig.set(1);
        let _ = sig.peek();

        let msgs = captured.borrow();
        assert_eq!(msgs.len(), 1, "{msgs:?}");
        let msg = &msgs[0];
        // The message IS the whole user experience of this feature: it must
        // carry the slug, both source sites, and the remedy.
        assert!(msg.starts_with("idealyst[staged-read]:"), "{msg}");
        assert!(msg.contains("COMMITTED value"), "{msg}");
        assert!(msg.contains("update(|v| ...)"), "names the fix: {msg}");
        assert!(msg.contains("tests.rs"), "names the source sites: {msg}");
        drop(msgs);
        let _ = drain();
    }
}

/// The gate itself. Runs in BOTH profiles and asserts the opposite thing in
/// each, so `cargo test -p runtime-world` and `cargo test -p runtime-world
/// --release` together pin "debug-only" — rather than one of them pinning
/// "present" while the other never runs.
///
/// `SiteLoc` is the diagnostic's ONLY persistent footprint: it is the type
/// of `SignalSlot::created_at` (one per live signal) and of every read-path
/// site parameter. The dedupe table, the warning log, the sink and
/// `warn_staged_read` itself live behind `#[cfg(debug_assertions)]` and do
/// not exist below it — as does `__take_staged_read_warnings`, which is why
/// the module above is `#[cfg(debug_assertions)]` too.
#[test]
fn staged_read_diagnostic_is_debug_build_only() {
    let site_bytes = std::mem::size_of::<SiteLoc>();
    if cfg!(debug_assertions) {
        assert_eq!(
            site_bytes,
            std::mem::size_of::<&'static std::panic::Location<'static>>(),
            "debug builds carry a real caller location per signal"
        );
    } else {
        assert_eq!(site_bytes, 0, "release builds must add no per-signal storage");
    }
}

// ---------------------------------------------------------------------
// `current_effect` / `effect_depth` — the seam `runtime_vocabulary`'s
// `ScopeAlive::current` anchors an effect-body spawn to.
// ---------------------------------------------------------------------

#[test]
fn current_effect_names_the_innermost_running_effect() {
    let world = World::new();
    type Sighting = (usize, Option<Effect>);
    let seen: Rc<RefCell<Vec<Sighting>>> = Rc::new(RefCell::new(Vec::new()));

    assert_eq!(effect_depth(), 0, "no effect is running out here");
    assert!(current_effect().is_none());

    let outer_handle = world.enter(|| {
        let s = seen.clone();
        effect(move || {
            let depth_outer = effect_depth();
            let outer = current_effect();
            // A nested effect runs its body immediately, one rung deeper.
            let inner_handle = effect({
                let s = s.clone();
                move || s.borrow_mut().push((effect_depth(), current_effect()))
            });
            s.borrow_mut().push((depth_outer, outer));
            let _ = inner_handle;
        })
    });

    let seen = seen.borrow();
    let (inner_depth, inner) = seen[0];
    let (outer_depth, outer) = seen[1];
    assert_eq!(outer_depth, 1);
    assert_eq!(inner_depth, 2, "depth counts nesting, which `in_effect` cannot");
    assert_eq!(outer, Some(outer_handle), "the outer body sees its own handle");
    assert_ne!(inner, outer, "the inner body sees the INNER effect, not its parent");
    assert_eq!(effect_depth(), 0, "the stack unwinds cleanly");
}

#[test]
fn current_effect_dies_with_its_owner_not_with_its_reruns() {
    // The property `spawn_then` anchors on: the handle taken during a run
    // stays alive across that effect's own re-runs (an in-flight request
    // is not cancelled by a newer one) and goes dead exactly when the
    // `Owned` that collected the effect drops.
    let world = World::new();
    let taken: Rc<RefCell<Vec<Effect>>> = Rc::new(RefCell::new(Vec::new()));
    let t = taken.clone();
    let (src, owned) = world.enter(|| {
        collect_owned(|| {
            let src = signal(0u32);
            effect(move || {
                let _ = src.get();
                t.borrow_mut().push(current_effect().expect("inside an effect"));
            });
            src
        })
    });

    world.enter(|| src.set(1));
    world.flush();
    assert_eq!(taken.borrow().len(), 2);
    assert!(taken.borrow()[0].is_alive(), "a re-run does not retire the effect");

    drop(owned);
    assert!(!taken.borrow()[0].is_alive(), "the owner's drop does");
}

#[test]
fn subscriber_count_tracks_the_readers_of_the_latest_run() {
    // The dev overlay's liveness probe: a literal component prop swapped
    // for a signal is only worth writing when something READS it in a
    // binding. The count has to follow re-runs (a branch that stops
    // reading unsubscribes) and frees (a dropped effect unlinks), or a
    // write the screen never sees would be reported as applied.
    let world = World::new();
    let (read, gate, owned) = world.enter(|| {
        let read = signal(String::from("a"));
        let gate = signal(true);
        let ((), owned) = collect_owned(|| {
            effect(move || {
                if gate.get() {
                    let _ = read.get();
                }
            });
        });
        (read, gate, owned)
    });
    assert_eq!(read.subscriber_count(), 1, "one effect read it");
    assert_eq!(read.read_only().subscriber_count(), 1, "the read half agrees");

    // A plain untracked read subscribes nothing.
    world.enter(|| untrack(|| read.get()));
    assert_eq!(read.subscriber_count(), 1);

    world.enter(|| gate.set(false));
    world.flush();
    assert_eq!(read.subscriber_count(), 0, "the re-run stopped reading it");

    world.enter(|| gate.set(true));
    world.flush();
    assert_eq!(read.subscriber_count(), 1);

    drop(owned);
    assert_eq!(read.subscriber_count(), 0, "a freed effect unlinks");
}

#[test]
fn subscriber_count_of_a_stale_handle_is_zero_not_a_panic() {
    let world = World::new();
    let (sig, owned) = world.enter(|| collect_owned(|| signal(1u8)));
    drop(owned);
    assert!(!sig.is_alive());
    assert_eq!(sig.subscriber_count(), 0);
}

// ============================================================================
// Wave-43: a freed effect's closure must die with its slot, not with the
// flush's dirty list.
// ============================================================================

/// Drop probe: counts its own drops, so a test can see exactly WHEN a
/// closure that captured it was released.
struct DropProbe(Rc<Cell<usize>>);

impl Drop for DropProbe {
    fn drop(&mut self) {
        bump(&self.0);
    }
}

/// The crash shape behind CrewForge's "pick a position, the app dies"
/// (`idealyst[stale-signal-handle]` from a menu row's style effect):
///
/// outer driver (keyed on `key`) → scope { `filtered`, `open`,
///   inner driver (keyed on `open`) → scope { row effect reads `filtered` } }
///
/// One flush dirties all three effects: the outer driver runs first and
/// drops its previous scope, which frees `filtered` and the inner driver.
/// The inner driver was ALSO queued in this flush, so the flush's held
/// `Rc<EffectData>` used to keep its closure — and through it the row's
/// `Owned` — alive. The row's slot therefore still looked live, it ran,
/// and it read the freed `filtered`: stale-handle panic. The fix drops a
/// freed effect's body inside `free_effect`, so the row's `Owned` is
/// released (and the row freed) in the outer driver's own `drop(old)`.
#[test]
fn regression_freed_effect_queued_in_same_flush_never_runs() {
    let world = World::new();
    let key = world.enter(|| signal(0u32));
    // Handles of the CURRENT inner scope's signals, so the test can dirty
    // them from outside.
    let current: Rc<Cell<Option<(Signal<bool>, Signal<u32>)>>> = Rc::new(Cell::new(None));
    let row_runs = counter();
    let outer_slot: Rc<RefCell<Option<Owned>>> = Rc::new(RefCell::new(None));
    world.enter(|| {
        let current = Rc::clone(&current);
        let row_runs = Rc::clone(&row_runs);
        let outer_slot = Rc::clone(&outer_slot);
        effect(move || {
            let _ = key.get();
            let row_runs = Rc::clone(&row_runs);
            let ((), owned) = collect_owned(|| {
                let open = signal(true);
                let filtered = signal(0u32);
                current.set(Some((open, filtered)));
                let inner_slot: Rc<RefCell<Option<Owned>>> = Rc::new(RefCell::new(None));
                effect(move || {
                    let _ = open.get();
                    let row_runs = Rc::clone(&row_runs);
                    let ((), rows) = collect_owned(|| {
                        effect(move || {
                            let _ = filtered.get(); // stale → panic pre-fix
                            bump(&row_runs);
                        });
                    });
                    let old = inner_slot.borrow_mut().replace(rows);
                    drop(old);
                });
            });
            // Take the previous scope out before dropping it, so its
            // teardown runs with no borrow of `outer_slot` held.
            let old = outer_slot.borrow_mut().replace(owned);
            drop(old);
        });
    });
    assert_eq!(row_runs.get(), 1);

    // Reactions run in dirty order, which follows staging order. The key
    // goes first (its driver runs first and frees the old scope); the row's
    // input goes BEFORE the inner driver's, so the row's turn comes while
    // the flush still holds the freed inner driver's `Rc` further down the
    // list. (With the inner driver first, the flush would drop that `Rc` at
    // the end of the driver's skipped turn and the row would be freed in
    // time by accident — the window is exactly "a nested effect queued
    // AHEAD of its freed owner".)
    let (open, filtered) = current.get().unwrap();
    key.set(1);
    filtered.set(7);
    open.set(false);
    world.flush();

    // Exactly one row run: the fresh row the rebuilt scope created. The old
    // row, queued by `filtered.set`, was freed before its turn.
    assert_eq!(row_runs.get(), 2, "the freed row never ran");
    assert!(!filtered.is_alive() && !open.is_alive());
}

/// The mechanism behind the regression above, asserted directly: an effect
/// freed while it sits queued in the running flush releases its closure
/// (and everything the closure captured) AT FREE TIME — not when the flush
/// finally lets go of its dirty-list `Rc`.
#[test]
fn regression_freed_effect_closure_drops_at_free_time_not_end_of_flush() {
    let world = World::new();
    let trigger = world.enter(|| signal(0u32));
    let drops = counter();
    let seen_at_free: Rc<Cell<Option<usize>>> = Rc::new(Cell::new(None));
    let child_slot: Rc<RefCell<Option<Owned>>> = Rc::new(RefCell::new(None));
    // The victim: reads `trigger`, captures a probe.
    let ((), owned) = world.enter(|| {
        collect_owned(|| {
            let probe = DropProbe(Rc::clone(&drops));
            effect(move || {
                let _ = trigger.get();
                let _ = &probe;
            });
        })
    });
    *child_slot.borrow_mut() = Some(owned);
    // The killer: frees the victim's scope when `kill` flips. It reads its
    // own signal so the test controls run order by staging order.
    let kill = world.enter(|| signal(false));
    world.enter(|| {
        let child_slot = Rc::clone(&child_slot);
        let drops = Rc::clone(&drops);
        let seen_at_free = Rc::clone(&seen_at_free);
        effect(move || {
            if kill.get() {
                let old = child_slot.borrow_mut().take();
                drop(old);
                seen_at_free.set(Some(drops.get()));
            }
        });
    });
    // Stage `kill` first so the killer runs before the (also dirty) victim.
    kill.set(true);
    trigger.set(1);
    world.flush();
    assert_eq!(
        seen_at_free.get(),
        Some(1),
        "the freed victim's closure was dropped inside free_effect, mid-flush"
    );
    assert_eq!(drops.get(), 1, "and exactly once");
}

/// Reentrancy guard for the fix: an effect whose own run drops the scope
/// that owns it cannot have its body dropped from inside `free_effect` (the
/// body is executing — its `RefCell` is borrowed). The body must instead be
/// released as soon as that run returns, and the effect never runs again.
#[test]
fn effect_that_frees_itself_mid_run_drops_its_body_after_the_run() {
    let world = World::new();
    let s = world.enter(|| signal(0u32));
    let drops = counter();
    let runs = counter();
    let self_slot: Rc<RefCell<Option<Owned>>> = Rc::new(RefCell::new(None));
    let ((), owned) = world.enter(|| {
        let self_slot = Rc::clone(&self_slot);
        let runs = Rc::clone(&runs);
        let probe = DropProbe(Rc::clone(&drops));
        collect_owned(move || {
            effect(move || {
                let _ = &probe;
                bump(&runs);
                if s.get() == 1 {
                    let me = self_slot.borrow_mut().take();
                    drop(me); // frees THIS effect while it runs
                }
            });
        })
    });
    *self_slot.borrow_mut() = Some(owned);
    assert_eq!(runs.get(), 1);

    s.set(1);
    world.flush();
    assert_eq!(runs.get(), 2);
    assert_eq!(drops.get(), 1, "the body was released once its run returned");

    s.set(2);
    world.flush();
    assert_eq!(runs.get(), 2, "a freed effect never runs again");
    // The body captured `self_slot`; dropping the body released that clone.
    assert_eq!(Rc::strong_count(&self_slot), 1, "no body-held cycle survives");
}

// ---------------------------------------------------------------------------
// `Owned` attachments — out-of-band values a higher layer rides on a scope
// (the scene's realize hooks), kept out of the published `Element` shape.
// ---------------------------------------------------------------------------

#[derive(Default, Debug, PartialEq)]
struct Tagged(Vec<&'static str>);

#[derive(Default, Debug, PartialEq)]
struct Other(u32);

#[test]
fn owned_attachment_is_created_once_per_type_and_taken_whole() {
    let mut owned = Owned::default();
    owned.attachment_mut::<Tagged>().0.push("a");
    owned.attachment_mut::<Tagged>().0.push("b");
    owned.attachment_mut::<Other>().0 = 7;
    assert!(owned.is_empty(), "attachments are not collected items");
    assert_eq!(owned.len(), 0);

    assert_eq!(owned.take_attachment::<Tagged>(), Some(Tagged(vec!["a", "b"])));
    assert_eq!(owned.take_attachment::<Tagged>(), None, "taken, not copied");
    assert_eq!(owned.take_attachment::<Other>(), Some(Other(7)));
}

#[test]
fn owned_merge_moves_new_attachment_types_and_keeps_the_receivers() {
    let mut outer = Owned::default();
    outer.attachment_mut::<Tagged>().0.push("outer");
    let mut inner = Owned::default();
    inner.attachment_mut::<Tagged>().0.push("inner");
    inner.attachment_mut::<Other>().0 = 3;

    outer.merge(inner);
    assert_eq!(outer.take_attachment::<Tagged>(), Some(Tagged(vec!["outer"])));
    assert_eq!(outer.take_attachment::<Other>(), Some(Other(3)));
}

#[test]
fn owned_attachments_drop_after_the_scope_tears_down() {
    struct Probe(Rc<Cell<bool>>, Signal<u32>);
    impl Drop for Probe {
        fn drop(&mut self) {
            // The scope's signal is freed before its attachments drop.
            self.0.set(!self.1.is_alive());
        }
    }
    let world = World::new();
    world.enter(|| {
        let saw_freed = Rc::new(Cell::new(false));
        let (sig, mut owned) = component_scope(|| signal(1u32));
        owned.attachments.push(Box::new(Probe(saw_freed.clone(), sig)));
        drop(owned);
        assert!(saw_freed.get(), "attachment dropped after the scope's items were freed");
    });
}

// ---------------------------------------------------------------------------
// The native engine's one-entry world cache (`Tls::cached_id`). It sits in
// front of the world registry on every signal operation, so a cache that
// outlived its world would make a dead world look alive: reads would return
// values from freed storage instead of panicking, writes would stage into a
// queue nothing will ever flush.
// ---------------------------------------------------------------------------

/// Regression guard for the cache invariant: the world a handle was resolved
/// through LAST — i.e. the one sitting in the cache — must read as dead the
/// moment it drops.
#[test]
#[should_panic(expected = "idealyst[dead-world-read]")]
fn regression_world_cache_never_reports_a_dropped_world_alive() {
    let w = World::new();
    let s = w.signal(5u32);
    assert_eq!(s.get(), 5); // `w` is now the cached world
    drop(w);
    assert!(!s.is_alive(), "a cached world must not outlive its drop");
    s.set(6); // a dead world's writes are silent no-ops
    let _ = s.get(); // ...and its reads panic, cache or not
}

/// Interleaving worlds swaps the cache back and forth; every handle must
/// still route to its OWN world (the cache is keyed by id, never "the
/// current world").
#[test]
fn world_cache_routes_interleaved_worlds_to_their_own_arenas() {
    let a = World::new();
    let b = World::new();
    let sa = a.signal(1u32);
    let sb = b.signal(2u32);
    for i in 0..10u32 {
        sa.set(i);
        sb.set(i * 100);
        a.flush();
        b.flush();
        assert_eq!((sa.get(), sb.get()), (i, i * 100));
    }
    // A world created after another dropped gets a fresh id, so a stale
    // cache entry can never alias it.
    drop(a);
    let c = World::new();
    let sc = c.signal(3u32);
    assert_eq!((sb.get(), sc.get()), (900, 3));
    assert!(!sa.is_alive());
}

/// Regression: a `World` (with live signals and effects) dropped during
/// THREAD-LOCAL TEARDOWN — held in a thread-local of its own, destroyed after
/// the kernel's own thread-locals are gone — must tear down quietly. The
/// native engine has always guarded its teardown paths with `try_with`; the
/// bridged engine's release hooks used plain `with` and aborted with
/// "cannot access a Thread Local Storage value during or after destruction"
/// (found by runtime-vocabulary's robot-highlight suite under
/// `loopback-engine`).
///
/// The holder's thread-local is touched FIRST so its destructor is
/// registered first; destructors run in reverse registration order, so the
/// world is dropped after the kernel's state is destroyed.
///
/// It must also still run the world's effect cleanups (regression: since
/// `World` became an id, a drop after the kernel's thread-local found no
/// arena and skipped them — an effect's `on_cleanup` releasing a resource
/// silently never ran).
#[test]
fn regression_world_dropped_during_thread_teardown_is_quiet() {
    let cleaned = std::sync::Arc::new(AtomicU32::new(0));
    let c2 = cleaned.clone();
    let joined = std::thread::spawn(move || {
        runtime_tls::thread_local! {
            static HOLD: RefCell<Option<(World, Signal<u32>)>> = const { RefCell::new(None) };
        }
        HOLD.with(|_| {}); // register the holder's destructor before the kernel's
        let w = World::new();
        let s = w.signal(1u32);
        w.enter(|| {
            effect(move || {
                let _ = s.get();
                let c3 = c2.clone();
                on_cleanup(move || {
                    c3.fetch_add(1, Ordering::SeqCst);
                });
            });
            provide(7u64);
        });
        HOLD.with(|h| *h.borrow_mut() = Some((w, s)));
    })
    .join();
    assert!(joined.is_ok(), "tearing a world down during TLS destruction must not panic");
    assert_eq!(cleaned.load(Ordering::SeqCst), 1, "the effect's cleanup ran, once");
}

/// A windowed host's main thread ends with the process: nothing is run from
/// the kernel thread-local's destructor, where a cleanup that reaches a
/// thread-local already destroyed panics and aborts the quitting app.
///
/// The app's thread-local is touched after the kernel's, so it is destroyed
/// first. Natively only: the bridged engine's worlds are the host's.
#[cfg(not(feature = "loopback-engine"))]
#[test]
fn regression_worlds_left_at_thread_end_run_nothing() {
    runtime_tls::thread_local! {
        static APP: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    }
    struct Held(std::sync::Arc<AtomicU32>);
    impl Drop for Held {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let ran = std::sync::Arc::new(AtomicU32::new(0));
    let c2 = ran.clone();
    let joined = std::thread::spawn(move || {
        let w = World::new();
        w.enter(|| {
            effect(move || {
                APP.with(|a| a.borrow_mut().push(1));
                let held = Held(c2.clone());
                on_cleanup(move || {
                    c2_note(&held);
                });
            });
        });
        crate::leave_worlds_at_thread_end();
        std::mem::forget(w);
    })
    .join();
    fn c2_note(held: &Held) {
        held.0.fetch_add(1, Ordering::SeqCst);
        APP.with(|a| a.borrow_mut().push(2));
    }
    assert!(joined.is_ok());
    assert_eq!(ran.load(Ordering::SeqCst), 0, "no cleanup, no drop");
}

/// Regression: on the bridged engine a context type's `Clone` ran under the
/// bundle-side table borrow, so a `Clone` that reads a signal it holds
/// panicked "already borrowed" — on the bridge only; natively it works.
#[test]
fn regression_a_context_clone_that_reads_a_signal_works() {
    struct Probe(Signal<u32>, u32);
    impl Clone for Probe {
        fn clone(&self) -> Self {
            Probe(self.0, self.0.peek())
        }
    }
    let w = World::new();
    w.enter(|| {
        let s = signal(3u32);
        let (_, _owned) = collect_owned(|| {
            provide(Probe(s, 0));
            let probe = inject::<Probe>().expect("provided");
            assert_eq!(probe.1, 3, "the clone read the signal");
        });
    });
}

// ---------------------------------------------------------------------------
// Host-owned values crossing into a bundle, in-process.
// Only meaningful where the bridged engine is the active one: `Active` plays
// the bundle, and the host side is native slots created directly on the
// native engine — exactly what a remote-component host hands a bundle.
// ---------------------------------------------------------------------------

#[cfg(feature = "loopback-engine")]
mod host_owned_values {
    use super::*;
    use crate::engine::Engine;
    use crate::native::Native;
    use crate::remote::{export_context, export_read_signal, export_signal, Codec};
    use crate::remote_guest::{import_read_signal, import_signal, register_remote_context};

    fn enc(v: &u32, out: &mut Vec<u8>) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    fn dec(b: &[u8]) -> Option<u32> {
        Some(u32::from_le_bytes(b.try_into().ok()?))
    }
    const U32: Codec<u32> = Codec { encode: enc, decode: dec };

    /// A HOST-owned signal: a native slot holding the real value, created on
    /// the native engine directly (the bridged `Active` would make a
    /// bundle-owned one).
    fn host_signal(world: &World, v: u32) -> Signal<u32> {
        let (w, slot, gen, _) =
            Native::signal_create(Some(world.id()), Box::new(SignalData { value: v, next: None }), caller_site());
        Signal { world: w, slot, gen, _marker: PhantomData }
    }

    /// The host reading its own signal, natively.
    fn host_get(s: Signal<u32>) -> u32 {
        match Native::signal_access(s.world, s.slot, s.gen, |d| typed::<u32>(d).value) {
            Access::Done(v) => v,
            Access::DeadWorld => panic!("dead"),
        }
    }

    /// The host writing its own signal, natively (staged, like `set`).
    fn host_set(s: Signal<u32>, v: u32) {
        let _ = Native::signal_write(s.world, s.slot, s.gen, false, |d| typed::<u32>(d).next = Some(v));
    }

    #[test]
    fn an_imported_signal_reads_the_hosts_committed_value() {
        let w = World::new();
        let host = host_signal(&w, 5);
        let (h, _guard) = export_read_signal(host.read_only(), U32);
        let imported = w.enter(|| import_read_signal(h, U32));
        assert_eq!(imported.get(), 5);
        host_set(host, 6);
        assert_eq!(imported.get(), 5, "staged on the host: not visible yet");
        w.flush();
        assert_eq!(imported.get(), 6);
    }

    /// The bundle's effect subscribes on the HOST's graph: a host write +
    /// host flush re-runs it.
    #[test]
    fn a_bundle_effect_tracks_an_imported_signal() {
        let w = World::new();
        let host = host_signal(&w, 1);
        let (h, _guard) = export_read_signal(host.read_only(), U32);
        let seen = Rc::new(Cell::new(0u32));
        let s2 = seen.clone();
        w.enter(|| {
            let imported = import_read_signal(h, U32);
            effect(move || s2.set(imported.get()));
        });
        assert_eq!(seen.get(), 1);
        host_set(host, 42);
        w.flush();
        assert_eq!(seen.get(), 42);
    }

    /// Bundle writes stage into the host's signal; two `update`s in one batch
    /// compose on the host's STAGED value, like native.
    #[test]
    fn bundle_writes_stage_into_the_host_signal_and_updates_compose() {
        let w = World::new();
        let host = host_signal(&w, 10);
        let (h, _guard) = export_signal(host, U32);
        let imported = w.enter(|| import_signal(h, U32));
        imported.update(|v| v + 1);
        imported.update(|v| v + 1);
        assert_eq!(host_get(host), 10, "staged, not committed");
        w.flush();
        assert_eq!(host_get(host), 12);
        imported.set_untracked(99);
        assert_eq!(host_get(host), 99, "set_untracked commits directly");
    }

    #[test]
    #[should_panic(expected = "received read-only")]
    fn a_bundle_cannot_write_a_signal_exported_read_only() {
        let w = World::new();
        let host = host_signal(&w, 1);
        let (h, _guard) = export_read_signal(host.read_only(), U32);
        // A bundle forging a two-way import of a read-only export.
        let forged = w.enter(|| import_signal(h, U32));
        forged.set(2);
    }

    /// Regression: two remote components sharing one app signal export it
    /// twice; the first to unmount withdrew it from BOTH (exports were keyed
    /// by slot alone), so the survivor's reads went dead. Either drop order.
    #[test]
    fn regression_one_unmount_withdraws_a_signal_another_mount_shares() {
        for first_drops_first in [true, false] {
            let w = World::new();
            let host = host_signal(&w, 3);
            let (h1, g1) = export_signal(host, U32);
            let (h2, g2) = export_read_signal(host.read_only(), U32);
            assert_eq!(h1, h2, "the same slot");
            let (gone, kept) = if first_drops_first { (g1, g2) } else { (g2, g1) };
            drop(gone);
            let mut buf = Vec::new();
            assert!(Active::fetch(h1, &mut buf), "still exported for the other mount (order {first_drops_first})");
            let imported = w.enter(|| import_read_signal(h1, U32));
            assert_eq!(imported.get(), 3);
            drop(kept);
            assert!(!Active::fetch(h1, &mut buf), "withdrawn once every mount let go");
        }
    }

    /// Regression: a read-only re-export of a signal must not take away a
    /// bundle's right to write it while a writable export is still live.
    #[test]
    fn regression_a_read_only_reexport_does_not_downgrade_a_writable_one() {
        let w = World::new();
        let host = host_signal(&w, 1);
        let (h, _rw) = export_signal(host, U32);
        let (_, ro) = export_read_signal(host.read_only(), U32);
        let imported = w.enter(|| import_signal(h, U32));
        imported.set(5);
        w.flush();
        assert_eq!(host_get(host), 5);
        drop(ro);
        imported.set(6);
        w.flush();
        assert_eq!(host_get(host), 6, "the writable export outlives the read-only one");
    }

    /// Regression: two imports of one app signal (two props bound to it, a
    /// remount overlapping the old tree) each mapped the slot; releasing
    /// the later one unmapped it under the earlier, whose next read
    /// panicked "has no value on this side". Either release order.
    #[test]
    fn regression_releasing_one_import_unmaps_a_slot_another_import_uses() {
        for later_goes_first in [true, false] {
            let w = World::new();
            let host = host_signal(&w, 2);
            let (h, _guard) = export_signal(host, U32);
            let (a, owned_a) = w.enter(|| collect_owned(|| import_signal(h, U32)));
            let (b, owned_b) = w.enter(|| collect_owned(|| import_signal(h, U32)));
            let (gone, kept, survivor) = if later_goes_first { (owned_b, owned_a, a) } else { (owned_a, owned_b, b) };
            drop(gone);
            assert_eq!(survivor.get(), 2, "the other import still reads (order {later_goes_first})");
            survivor.set(3);
            w.flush();
            assert_eq!(host_get(host), 3, "and writes");
            drop(kept);
        }
    }

    /// Regression: a bundle that traps mid-call never makes its end calls
    /// (a wasm panic runs no destructors), so the frames it opened on the
    /// app's kernel stacks stayed open: the world stayed entered, tracking
    /// stayed off, the app's next creations were collected into a scope
    /// nobody owns, and an effect's suspended frames were lost. The app now
    /// unwinds them from a mark taken before the call.
    #[test]
    fn regression_a_trapped_bundle_call_leaves_the_kernel_stacks_as_it_found_them() {
        use crate::bridge::HostOps;
        type H = crate::bridge::host::Host<crate::bridge::guest::Local>;
        let w = World::new();
        let arena = crate::native::arena_of(w.id()).unwrap();
        let checked = Rc::new(Cell::new(false));
        let c2 = checked.clone();
        let w_id = w.id();
        let w2 = w.clone();
        // Inside an app effect, so `unanchored` has frames to suspend.
        let _ = crate::native::create_effect(
            &arena,
            EffectClass::Reaction,
            Box::new(move || {
                if c2.get() {
                    return;
                }
                let before = (Native::is_entered(), Native::in_collector(), Native::in_effect());
                let mark = crate::remote::bundle_frames_mark();
                // What a bundle's `enter(|| untrack(|| collect_owned(||
                // unanchored(|| unscoped(|| collect_owned(..))))))` opens,
                // abandoned by a trap at the innermost point.
                H::enter_push(w_id);
                H::untrack_push();
                H::collect_begin();
                let leaked = host_signal(&w2, 1);
                H::unanchored_begin();
                H::unscoped_begin();
                H::collect_begin();
                assert!(!Native::in_effect(), "suspended by unanchored");
                crate::remote::unwind_bundle_frames(mark);
                assert_eq!(
                    (Native::is_entered(), Native::in_collector(), Native::in_effect()),
                    before,
                    "entered / collecting / effect frames restored"
                );
                assert_eq!(crate::native::untrack_depth(), 0, "tracking back on");
                assert!(!leaked.is_alive(), "what the abandoned scope collected is freed");
                c2.set(true);
            }),
        );
        assert!(checked.get(), "the effect ran");
    }

    /// Regression: the app enters the world and calls into the bundle, which
    /// never enters one itself. The bundle's stored values (every `Reactive`
    /// prop it builds) asked only for a world the BUNDLE had entered, so they
    /// panicked with `created-outside-build` where `signal()` worked.
    #[test]
    fn regression_a_bundle_stores_values_in_the_world_the_host_entered() {
        let w = World::new();
        // `Native::world_enter` is the app's own enter: the guest half of the
        // loopback doesn't see it, as a bundle doesn't.
        let (s, owned) = Native::world_enter(w.id(), || {
            assert!(Active::ambient_world().is_none(), "the bundle entered nothing itself");
            collect_owned(|| stored(String::from("prop")))
        });
        assert_eq!(s.get(), "prop");
        drop(owned);
        assert!(!s.is_alive(), "and the app-side scope owns it");
    }

    /// Regression: an import made from no scope (in the world, but in no
    /// component or effect — an async continuation reading context)
    /// anchored a keepalive effect at the world root on EVERY call, one per
    /// read for the world's life. Such an import now registers no release;
    /// the slot's one shared entry lives on.
    #[test]
    fn regression_an_unscoped_import_anchors_nothing_per_call() {
        let w = World::new();
        let host = host_signal(&w, 4);
        let (h, _guard) = export_read_signal(host.read_only(), U32);
        let before = crate::native::live_effects(w.id());
        let reads: Vec<u32> = w.enter(|| (0..3).map(|_| import_read_signal(h, U32).get()).collect());
        assert_eq!(reads, [4, 4, 4]);
        assert_eq!(crate::native::live_effects(w.id()), before, "no keepalive per import");
    }

    /// Regression: a panic mid-operation (a write the host refused, an
    /// export gone) left the bundle's value OUT of its table, so every later
    /// access reported a misleading re-entrancy panic. It goes back on
    /// unwind now.
    #[test]
    fn regression_a_refused_write_leaves_the_value_in_place() {
        let w = World::new();
        let host = host_signal(&w, 1);
        let (h, _guard) = export_read_signal(host.read_only(), U32);
        let forged = w.enter(|| import_signal(h, U32));
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| forged.set(2)));
        assert!(refused.is_err(), "a read-only export refuses the write");
        assert_eq!(forged.get(), 1, "the value is back in place, and still the host's");
    }

    /// Regression: merging into a scope id the bundle no longer holds
    /// (claimed, dropped, never its own) REVIVED it in the scope table with
    /// the merged items — pending forever, never claimed. The items are
    /// freed and the request refused.
    #[test]
    fn regression_merging_into_an_unheld_scope_frees_the_items() {
        use crate::bridge::HostOps;
        type H = crate::bridge::host::Host<crate::bridge::guest::Local>;
        let w = World::new();
        H::collect_begin();
        let orphan = host_signal(&w, 1);
        let other = H::collect_end();
        assert_ne!(other, 0);
        let refused = std::panic::catch_unwind(|| H::scope_merge(987_654, other));
        assert!(refused.is_err(), "refused (a fault: in one process, a panic)");
        assert!(!orphan.is_alive(), "the merged items were freed");
        assert_eq!(crate::remote::pending_scopes(), 0, "nothing parked under the unknown id");
    }

    #[derive(Clone)]
    struct Theme(u32);
    #[derive(Clone)]
    struct Live(ReadSignal<u32>);

    /// Declared host context reaches the bundle's plain `inject`, and the
    /// bundle's own provision of the type shadows the host's.
    #[test]
    fn declared_host_context_reaches_inject_and_bundle_provisions_shadow_it() {
        let w = World::new();
        let _guard = export_context("Theme", |out| {
            enc(&7, out);
            true
        });
        register_remote_context::<Theme>("Theme", |b| dec(b).map(Theme));
        w.enter(|| {
            assert_eq!(inject::<Theme>().map(|t| t.0), Some(7), "host context, by declared name");
            let (_, _owned) = collect_owned(|| {
                provide(Theme(1));
                assert_eq!(inject::<Theme>().map(|t| t.0), Some(1), "the bundle's own provision wins");
            });
        });
        // Undeclared: invisible.
        w.enter(|| assert!(inject::<Live>().is_none()));
    }

    /// A context value that HOLDS a host signal arrives as an imported
    /// handle, so it stays reactive in the bundle.
    #[test]
    fn host_context_holding_a_signal_stays_reactive_in_the_bundle() {
        let w = World::new();
        let host = host_signal(&w, 3);
        let (h, _sig_guard) = export_read_signal(host.read_only(), U32);
        let _ctx_guard = export_context("Live", move |out| {
            for v in [h.0, h.1, h.2] {
                out.extend_from_slice(&v.to_le_bytes());
            }
            true
        });
        register_remote_context::<Live>("Live", |b| {
            let n = |i: usize| u32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
            Some(Live(import_read_signal((n(0), n(1), n(2)), U32)))
        });
        let seen = Rc::new(Cell::new(0u32));
        let s2 = seen.clone();
        w.enter(|| {
            let live = inject::<Live>().expect("declared").0;
            effect(move || s2.set(live.get()));
        });
        assert_eq!(seen.get(), 3);
        host_set(host, 8);
        w.flush();
        assert_eq!(seen.get(), 8);
    }

    /// A remote component's `Owned` crosses as a scope id and the host's
    /// claimed copy is the owner: nothing is freed at release, everything
    /// is freed (cleanups run, signals die) when the CLAIMED scope drops.
    #[test]
    fn released_scope_is_owned_by_whoever_claims_it() {
        use crate::remote::claim_scope;
        use crate::remote_guest::release_scope;
        let w = World::new();
        let cleaned = Rc::new(Cell::new(0));
        let c2 = cleaned.clone();
        let (sig, owned) = w.enter(|| {
            collect_owned(|| {
                let s = signal(1u32);
                effect(move || {
                    let _ = s.get();
                    let c = c2.clone();
                    on_cleanup(move || c.set(c.get() + 1));
                });
                s
            })
        });
        assert_eq!(owned.len(), 2);
        let id = release_scope(owned);
        assert_ne!(id, 0);
        assert!(sig.is_alive(), "release hands the slots over; it frees nothing");
        assert_eq!(cleaned.get(), 0);

        let claimed = claim_scope(id);
        assert_eq!(claimed.len(), 2);
        sig.set(2);
        w.flush();
        assert_eq!(cleaned.get(), 1, "the effect is still live under the claimed scope");
        drop(claimed);
        assert_eq!(cleaned.get(), 2, "dropping the claimed scope ran the cleanup");
        assert!(!sig.is_alive(), "and freed the signal");
    }

    #[test]
    fn an_empty_scope_crosses_as_zero() {
        let owned = collect_owned(|| ()).1;
        assert_eq!(crate::remote_guest::release_scope(owned), 0);
        assert!(crate::remote::claim_scope(0).is_empty());
    }

    // ---- promotion: a bundle-created signal handed to native code ----

    use crate::remote::receive_signal;
    use crate::remote_guest::{offer_read_signal, offer_signal};

    /// The bundle creates a signal, offers it, and native code takes it
    /// over: the value now lives in the native slot (a native typed read
    /// finds a `SignalData<u32>`), and the bundle reads the same value.
    #[test]
    fn a_promoted_signal_is_native_and_still_the_bundles() {
        let w = World::new();
        let s = w.enter(|| signal(5u32));
        let h = offer_signal(s, U32);
        let native = receive_signal(h, U32).expect("promotes");
        assert_eq!(host_get(native), 5, "a plain native read of the slot");
        assert_eq!(s.get(), 5, "the bundle's handle reads the same value");
        assert_eq!((native.world, native.slot, native.gen), (s.world, s.slot, s.gen), "same slot");
    }

    /// Subscriptions survive promotion: a bundle effect subscribed BEFORE it
    /// re-runs on a native write after it, and bundle writes land natively.
    #[test]
    fn promotion_keeps_subscribers_and_routes_writes_both_ways() {
        let w = World::new();
        let seen = Rc::new(Cell::new(0u32));
        let s2 = seen.clone();
        let s = w.enter(|| {
            let s = signal(1u32);
            effect(move || s2.set(s.get()));
            s
        });
        let native = receive_signal(offer_signal(s, U32), U32).unwrap();
        host_set(native, 9);
        w.flush();
        assert_eq!(seen.get(), 9, "the bundle effect saw the native write");
        s.update(|v| v + 1);
        assert_eq!(host_get(native), 9, "staged");
        w.flush();
        assert_eq!(host_get(native), 10, "the bundle write landed in the native value");
        assert_eq!(seen.get(), 10);
    }

    /// A write staged before promotion is carried over and commits.
    #[test]
    fn a_write_staged_before_promotion_survives_it() {
        let w = World::new();
        let s = w.enter(|| signal(1u32));
        s.set(7);
        let native = receive_signal(offer_signal(s, U32), U32).unwrap();
        assert_eq!(host_get(native), 1, "still staged");
        w.flush();
        assert_eq!(host_get(native), 7);
        assert_eq!(s.get(), 7);
    }

    /// A memo's output promotes too, and its derivation (bundle code) keeps
    /// writing the now-native value.
    #[test]
    fn a_promoted_memo_keeps_deriving() {
        let w = World::new();
        let (src, m) = w.enter(|| {
            let src = signal(2u32);
            (src, memo(move || src.get() * 10))
        });
        let native = receive_signal(offer_read_signal(m.value, U32), U32).unwrap();
        assert_eq!(host_get(native), 20);
        src.set(3);
        w.flush();
        assert_eq!(host_get(native), 30);
    }

    /// Dropping the owning scope frees the promoted slot, withdraws the
    /// bundle's export of it, and releases the bundle's entry.
    #[test]
    fn dropping_a_promoted_signals_scope_releases_both_sides() {
        let w = World::new();
        let (s, owned) = w.enter(|| collect_owned(|| signal(4u32)));
        let h = offer_signal(s, U32);
        receive_signal(h, U32).unwrap();
        let mut buf = Vec::new();
        assert!(Active::fetch(h, &mut buf), "exported while alive");
        drop(owned);
        assert!(!s.is_alive());
        assert!(!Active::fetch(h, &mut buf), "export withdrawn");
    }

    /// Regression: a promoted signal handed on as a prop is re-exported;
    /// that guard dropping (the prop's mount going away) withdrew the
    /// promoted slot's OWN export, so its bundle could no longer reach it.
    #[test]
    fn regression_a_reexported_promoted_signal_keeps_its_own_export() {
        let w = World::new();
        let s = w.enter(|| signal(4u32));
        let h = offer_signal(s, U32);
        let native = receive_signal(h, U32).unwrap();
        let (h2, guard) = export_read_signal(native.read_only(), U32);
        assert_eq!(h, h2);
        drop(guard);
        let mut buf = Vec::new();
        assert!(Active::fetch(h, &mut buf), "the promoted slot's own export survives");
        s.set(8);
        w.flush();
        assert_eq!(host_get(native), 8, "and its bundle still writes through it");
    }

    /// Regression: a promoted signal handed back to its own bundle as a
    /// prop is imported; releasing that import removed the bundle's OWN
    /// entry for the slot, so the bundle's original handle panicked.
    #[test]
    fn regression_releasing_a_reimport_keeps_the_bundles_own_promoted_signal() {
        let w = World::new();
        let s = w.enter(|| signal(4u32));
        let native = receive_signal(offer_signal(s, U32), U32).unwrap();
        let (h, _guard) = export_signal(native, U32);
        let (prop, owned) = w.enter(|| collect_owned(|| import_signal(h, U32)));
        assert_eq!(prop.get(), 4);
        drop(owned);
        assert_eq!(s.get(), 4, "the bundle's own handle still reads");
        s.set(5);
        w.flush();
        assert_eq!(host_get(native), 5);
    }

    /// Regression: a promoted slot freed while a guard's re-export of it
    /// was still registered — a bundle fetch through that export hit the
    /// app's stale-handle PANIC (an export doesn't keep its slot alive). A
    /// dead slot now answers "not exported".
    #[test]
    fn regression_a_freed_slot_behind_a_live_export_fetches_nothing() {
        let w = World::new();
        let (s, owned) = w.enter(|| collect_owned(|| signal(4u32)));
        let h = offer_signal(s, U32);
        let native = receive_signal(h, U32).unwrap();
        let (_, guard) = export_read_signal(native.read_only(), U32);
        drop(owned);
        assert!(!s.is_alive());
        let mut buf = Vec::new();
        assert!(!Active::fetch(h, &mut buf), "a dead slot fetches nothing");
        drop(guard);
    }

    #[test]
    fn promotion_needs_an_offer_and_a_matching_type() {
        let w = World::new();
        let s = w.enter(|| signal(4u32));
        let h = (s.world, s.slot, s.gen);
        assert!(receive_signal(h, U32).unwrap_err().contains("did not offer"));
        fn dec_str(b: &[u8]) -> Option<String> {
            (b.len() > 8).then(|| String::from_utf8_lossy(b).into_owned())
        }
        fn enc_str(v: &String, out: &mut Vec<u8>) {
            out.extend_from_slice(v.as_bytes())
        }
        offer_signal(s, U32);
        let err = receive_signal(h, Codec { encode: enc_str, decode: dec_str }).unwrap_err();
        assert!(err.contains("does not decode"), "{err}");
        // A failed promotion changes nothing: the bundle still owns the
        // value, and a correct promotion still works.
        s.set(6);
        w.flush();
        assert_eq!(s.get(), 6);
        let native = receive_signal(h, U32).unwrap();
        assert_eq!(host_get(native), 6);
    }
}

#[test]
fn world_local_is_one_value_per_world_created_once() {
    use std::cell::Cell;
    use std::rc::Rc;
    #[derive(Clone)]
    struct Counter(Rc<Cell<u32>>);
    let make = || Counter(Rc::new(Cell::new(0)));
    assert!(crate::world_local(make).is_none(), "outside every enter");
    let a = World::new();
    let b = World::new();
    a.enter(|| {
        crate::world_local(make).unwrap().0.set(5);
        assert_eq!(crate::world_local(make).unwrap().0.get(), 5, "the same value on the next ask");
        b.enter(|| assert_eq!(crate::world_local(make).unwrap().0.get(), 0, "the nested world has its own"));
        assert_eq!(crate::world_local(make).unwrap().0.get(), 5);
    });
    drop(a);
    let c = World::new();
    c.enter(|| assert_eq!(crate::world_local(make).unwrap().0.get(), 0, "a new world starts fresh"));
}

#[test]
fn record_staged_names_the_worlds_written_and_commit_flushes_them() {
    let a = World::new();
    let b = World::new();
    let c = World::new();
    let sa = a.enter(|| signal(0));
    let sb = b.enter(|| signal(0));
    let sc = c.enter(|| signal(0));
    let ((), inner_worlds) = {
        let ((), outer) = crate::record_staged(|| {
            sa.set(1);
            let ((), inner) = crate::record_staged(|| sb.update(|v| v + 2));
            assert!(!inner.is_empty(), "the inner recording sees its own write");
            inner.commit(); // flushes b only
            assert_eq!(sb.peek(), 2, "committed by the inner recording");
            assert_eq!(sa.peek(), 0, "a is not the inner recording's");
        });
        ((), outer)
    };
    sc.set(3); // outside any recording: not reported
    inner_worlds.commit(); // the outer recording holds a AND b (folded in)
    assert_eq!(sa.peek(), 1, "the outer recording commits a");
    assert_eq!(sc.peek(), 0, "c was written outside the recording");
}

#[test]
fn record_staged_commit_waits_while_a_world_is_entered() {
    // A flush inside an `enter` would run effects in the middle of a build.
    let w = World::new();
    let s = w.enter(|| signal(0));
    let ((), worlds) = crate::record_staged(|| s.set(4));
    w.enter(|| worlds.commit());
    assert_eq!(s.peek(), 0, "left staged for the next flush");
    w.flush();
    assert_eq!(s.peek(), 4);
}

// ---------------------------------------------------------------------------
// Teardown brackets and retention
// ---------------------------------------------------------------------------

/// Inside a `teardown`, a dropped scope's effects go at once and its
/// signals when the teardown ends; outside one, both go at once.
// The native engine's: a bridged engine grants no retention (see
// `Engine::RETIRES_SIGNALS`), which the next test pins.
#[cfg(not(feature = "loopback-engine"))]
#[test]
fn a_teardown_frees_its_signals_when_it_ends() {
    let world = World::new();
    let cleaned = counter();
    let (s, owned) = world.enter(|| {
        collect_owned(|| {
            let cleaned = Rc::clone(&cleaned);
            effect(move || {
                let cleaned = Rc::clone(&cleaned);
                on_cleanup(move || bump(&cleaned));
            });
            signal(1)
        })
    });
    world.enter(|| {
        teardown(|| {
            drop(owned);
            assert_eq!(cleaned.get(), 1, "the effect went at once");
            assert!(s.is_alive(), "the signal waits for the teardown to end");
        })
    });
    assert!(!s.is_alive(), "and goes when it ends");

    let (s, owned) = world.enter(|| collect_owned(|| signal(1)));
    drop(owned);
    assert!(!s.is_alive(), "outside a teardown a signal goes with its scope");
}

/// A retention taken while the teardown runs keeps every signal it set
/// aside — including those of scopes dropped before the retention was
/// taken — writable until the last handle drops.
// The native engine's: a bridged engine grants no retention (see
// `Engine::RETIRES_SIGNALS`), which the next test pins.
#[cfg(not(feature = "loopback-engine"))]
#[test]
fn a_retained_teardown_keeps_its_signals_until_released() {
    let world = World::new();
    let held: Rc<RefCell<Option<TeardownRetention>>> = Rc::new(RefCell::new(None));
    let (dialog_state, dialog) = world.enter(|| collect_owned(|| signal(String::new())));
    let ((), control) = world.enter(|| {
        collect_owned(|| {
            let held = Rc::clone(&held);
            // What a liveness token does when its scope ends with a reply
            // still owed.
            effect(move || {
                let held = Rc::clone(&held);
                on_cleanup(move || *held.borrow_mut() = retain_teardown());
            });
        })
    });
    world.enter(|| {
        teardown(|| {
            drop(dialog);
            drop(control);
        })
    });
    assert!(held.borrow().is_some(), "the cleanup got a retention");
    assert!(dialog_state.is_alive(), "the earlier scope's signal is kept too");
    world.enter(|| dialog_state.set("refused".to_string()));
    world.flush();
    assert_eq!(world.enter(|| dialog_state.get()), "refused", "and writable");
    let second = held.borrow().clone();
    held.borrow_mut().take();
    assert!(dialog_state.is_alive(), "every handle has to go");
    drop(second);
    assert!(!dialog_state.is_alive(), "freed when the last retention drops");
}

/// Outside a teardown there is nothing to retain: the caller is told so
/// and must drop what it owed.
#[test]
fn retaining_outside_a_teardown_grants_nothing() {
    let world = World::new();
    assert!(world.enter(retain_teardown).is_none());
}

/// An engine that cannot split a scope grants no retention, so nothing is
/// promised a signal it frees.
#[cfg(feature = "loopback-engine")]
#[test]
fn a_bridged_engine_grants_no_retention() {
    let world = World::new();
    let granted = world.enter(|| teardown(retain_teardown));
    assert!(granted.is_none());
}

/// A teardown's end callbacks run after every scope in it has dropped,
/// in one epoch, and may still keep its signals.
#[cfg(not(feature = "loopback-engine"))]
#[test]
fn a_teardown_end_callback_sees_the_whole_teardown_and_may_keep_it() {
    let world = World::new();
    let order: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let kept: Rc<RefCell<Option<TeardownRetention>>> = Rc::new(RefCell::new(None));
    let epochs: Rc<RefCell<Vec<u64>>> = Rc::new(RefCell::new(Vec::new()));
    let ((), first) = world.enter(|| {
        collect_owned(|| {
            let (order, kept, epochs) = (Rc::clone(&order), Rc::clone(&kept), Rc::clone(&epochs));
            effect(move || {
                let (order, kept, epochs) = (Rc::clone(&order), Rc::clone(&kept), Rc::clone(&epochs));
                on_cleanup(move || {
                    order.borrow_mut().push("first dropped");
                    epochs.borrow_mut().push(teardown_epoch().expect("inside the teardown"));
                    let order = Rc::clone(&order);
                    assert!(on_teardown_end(move || {
                        order.borrow_mut().push("end");
                        *kept.borrow_mut() = retain_teardown();
                    }));
                });
            });
        })
    });
    let (later, second) = world.enter(|| {
        collect_owned(|| {
            let (order, epochs) = (Rc::clone(&order), Rc::clone(&epochs));
            effect(move || {
                let (order, epochs) = (Rc::clone(&order), Rc::clone(&epochs));
                on_cleanup(move || {
                    order.borrow_mut().push("second dropped");
                    epochs.borrow_mut().push(teardown_epoch().expect("inside the teardown"));
                });
            });
            signal(0)
        })
    });
    world.enter(|| {
        teardown(|| {
            drop(first);
            teardown(|| drop(second));
        })
    });
    assert_eq!(*order.borrow(), ["first dropped", "second dropped", "end"]);
    let e = epochs.borrow();
    assert_eq!(e[0], e[1], "one teardown, nested call included");
    assert!(later.is_alive(), "the end callback kept a scope dropped after it registered");
    assert_eq!(teardown_epoch(), None);
    assert!(!on_teardown_end(|| {}), "nothing to end outside a teardown");
}

/// `collector_id` names the innermost collection: stable through one
/// build, different in a nested or later one, restored when a nested one
/// ends, absent inside `unscoped` and outside every collection. `handle`
/// relies on all of it to share one owner list per component.
#[cfg(not(feature = "loopback-engine"))]
#[test]
fn collector_id_names_the_innermost_collection() {
    let world = World::new();
    world.enter(|| {
        assert_eq!(collector_id(), None, "outside every collection");
        let ((outer, inner, outer_again, in_unscoped), _o) = collect_owned(|| {
            let outer = collector_id().expect("inside a collection");
            assert_eq!(collector_id(), Some(outer), "stable through one collection");
            let (inner, _i) = collect_owned(|| collector_id().expect("nested"));
            let outer_again = collector_id();
            let in_unscoped = unscoped(collector_id);
            (outer, inner, outer_again, in_unscoped)
        });
        assert_ne!(outer, inner, "a nested collection has its own id");
        assert_eq!(outer_again, Some(outer), "the outer id is back after it");
        assert_eq!(in_unscoped, None, "unscoped suspends the collection");
        let (later, _l) = collect_owned(|| collector_id().expect("later"));
        assert!(later != outer && later != inner, "ids are never reused");
        assert_eq!(collector_id(), None);
    });
}

/// A bridged engine can't see the host's collector stack, so it names no
/// collection anywhere; `handle` then keeps a list per handler.
#[cfg(feature = "loopback-engine")]
#[test]
fn a_bridged_engine_names_no_collection() {
    let world = World::new();
    world.enter(|| {
        let (inside, _o) = collect_owned(collector_id);
        assert_eq!(inside, None);
    });
}

// ============================================================================
// Stored values — the slab behind `Stored<T>` (and `Reactive<T>`).
// ============================================================================

/// A value with no `Clone`/`Copy`/`PartialEq` that counts its drops.
struct Counted(Rc<Cell<usize>>);
impl Drop for Counted {
    fn drop(&mut self) {
        bump(&self.0);
    }
}

#[test]
fn a_stored_handle_is_copy_for_a_non_copy_value() {
    fn copy<T: Copy>(_: T) {}
    let world = World::new();
    world.enter(|| {
        let s = stored(String::from("kept"));
        copy(s);
        let (a, b) = (s, s); // used twice, no clone
        assert_eq!(a.get(), "kept");
        assert_eq!(b.read(|v| v.len()), 4);
    });
}

#[test]
fn a_stored_value_is_freed_with_its_scope() {
    let world = World::new();
    let drops = counter();
    let (s, owned) = world.enter(|| collect_owned(|| stored(Counted(Rc::clone(&drops)))));
    assert!(s.is_alive());
    assert_eq!(drops.get(), 0);
    drop(owned);
    assert!(!s.is_alive(), "the slot is freed");
    assert_eq!(drops.get(), 1, "and its value dropped");
}

#[test]
fn a_freed_stored_slot_is_reused_under_a_new_generation() {
    let world = World::new();
    let (old, owned) = world.enter(|| collect_owned(|| stored(1u8)));
    drop(owned);
    let fresh = world.enter(|| stored(2u8));
    assert!(!old.is_alive(), "the reused slot does not revive the old handle");
    assert_eq!(world.enter(|| fresh.get()), 2);
}

#[test]
#[should_panic(expected = "idealyst[stale-signal-handle]")]
fn a_stale_stored_read_panics() {
    let world = World::new();
    let (s, owned) = world.enter(|| collect_owned(|| stored(String::from("gone"))));
    drop(owned);
    let _fresh = world.enter(|| stored(String::from("reused")));
    let _ = s.get();
}

#[test]
#[should_panic(expected = "outside World::enter")]
fn storing_outside_a_world_panics() {
    let _ = stored(0u32);
}

#[test]
#[should_panic(expected = "idealyst[dead-world-read]")]
fn a_stored_read_after_the_world_dropped_panics() {
    let world = World::new();
    let s = world.enter(|| stored(5i32));
    drop(world);
    let _ = s.get();
}

#[test]
fn a_world_root_stored_value_lives_until_the_world_drops() {
    let drops = counter();
    let world = World::new();
    let s = world.enter(|| stored(Counted(Rc::clone(&drops))));
    let ((), owned) = world.enter(|| collect_owned(|| {}));
    drop(owned);
    assert!(s.is_alive(), "no collector owned it");
    drop(world);
    assert_eq!(drops.get(), 1, "the world's drop dropped it");
}

/// A stored value's drop is author code: a `Reactive`'s closure can hold
/// an `Owned` whose drop frees more stored values (of the same type) and a
/// drop can store new ones. The slab drops parked values with no borrow
/// held, so neither re-entry panics with "already borrowed".
#[test]
fn a_stored_values_drop_may_free_and_create_stored_values() {
    struct Nested {
        _inner: Option<Owned>,
        on_drop: Option<Box<dyn FnOnce()>>,
    }
    impl Drop for Nested {
        fn drop(&mut self) {
            if let Some(f) = self.on_drop.take() {
                f();
            }
        }
    }
    let world = World::new();
    let made: Rc<Cell<Option<Stored<u32>>>> = Rc::new(Cell::new(None));
    let (inner_handle, outer) = world.enter(|| {
        collect_owned(|| {
            let (inner_handle, inner) =
                collect_owned(|| stored(Nested { _inner: None, on_drop: None }));
            let made = Rc::clone(&made);
            let w = world.clone();
            let _outer_value = stored(Nested {
                _inner: Some(inner),
                on_drop: Some(Box::new(move || made.set(Some(w.enter(|| stored(9u32)))))),
            });
            inner_handle
        })
    });
    drop(outer);
    assert!(!inner_handle.is_alive(), "the nested scope's value was freed during the outer drop");
    let made = made.get().expect("the drop stored a value");
    assert_eq!(world.enter(|| made.get()), 9);
}

/// A retained teardown keeps the scope's stored values with its signals:
/// a reply owed after teardown may still read a captured `Reactive`.
#[cfg(not(feature = "loopback-engine"))]
#[test]
fn a_retained_teardown_keeps_its_stored_values() {
    let world = World::new();
    let held: Rc<RefCell<Option<TeardownRetention>>> = Rc::new(RefCell::new(None));
    let (value, scope) = world.enter(|| {
        collect_owned(|| {
            let held = Rc::clone(&held);
            effect(move || {
                let held = Rc::clone(&held);
                on_cleanup(move || *held.borrow_mut() = retain_teardown());
            });
            stored(String::from("owed"))
        })
    });
    world.enter(|| teardown(|| drop(scope)));
    assert!(value.is_alive(), "kept while the retention lives");
    assert_eq!(world.enter(|| value.get()), "owed");
    held.borrow_mut().take();
    assert!(!value.is_alive(), "freed with the retention");
}

// Reentrancy on the read path. A read runs its closure under the world's
// stored-table guard (shared): reads may nest, but making or freeing a
// stored value inside the closure must refuse by name, before any slot is
// touched, rather than corrupt the slab or die on `RefCell`'s generic
// message.

#[test]
fn a_stored_read_inside_a_stored_read_works() {
    let world = World::new();
    world.enter(|| {
        let a = stored(String::from("outer"));
        let b = stored(7u32);
        let c = stored(String::from("same type"));
        let got = a.read(|outer| {
            // Another handle of another type, and one of the same type.
            let n = b.read(|n| *n);
            let len = c.read(|v| v.len());
            format!("{outer}:{n}:{len}")
        });
        assert_eq!(got, "outer:7:9");
    });
}

#[test]
fn a_stored_read_inside_a_read_of_another_world_works() {
    let (w1, w2) = (World::new(), World::new());
    let a = w1.enter(|| stored(1u8));
    let b = w2.enter(|| stored(2u8));
    let c = w1.enter(|| stored(3u8));
    // The inner read resolves (and caches) the other world while the outer
    // read is running; the outer read's arena stays valid throughout, as a
    // later read in the first world shows.
    let sum = w1.enter(|| a.read(|x| *x + b.read(|y| *y) + c.read(|z| *z)));
    assert_eq!(sum, 6);
}

/// The native slab reads under a shared guard, so even the handle being
/// read can be read again inside its own closure.
#[cfg(not(feature = "loopback-engine"))]
#[test]
fn a_stored_handle_read_inside_its_own_read_works() {
    let world = World::new();
    world.enter(|| {
        let a = stored(String::from("outer"));
        assert_eq!(a.read(|v| v.len() + a.read(|w| w.len())), 10);
    });
}

/// The bridged engine keeps stored values in signal slots, whose value is
/// moved out for the duration of its own access, so the same handle read
/// inside its own read is refused by name (other handles nest, above).
#[cfg(feature = "loopback-engine")]
#[test]
#[should_panic(expected = "reentrant-signal-read")]
fn a_stored_handle_read_inside_its_own_read_is_refused_on_the_bridge() {
    let world = World::new();
    world.enter(|| {
        let a = stored(String::from("outer"));
        a.read(|v| v.len() + a.read(|w| w.len()));
    });
}

#[cfg(not(feature = "loopback-engine"))]
#[test]
#[should_panic(expected = "idealyst[stored-reentrant]")]
fn making_a_stored_value_inside_a_stored_read_panics_by_name() {
    let world = World::new();
    world.enter(|| {
        let a = stored(1u8);
        a.read(|_| stored(2u8));
    });
}

#[cfg(not(feature = "loopback-engine"))]
#[test]
#[should_panic(expected = "idealyst[stored-reentrant]")]
fn freeing_a_stored_value_inside_a_stored_read_panics_by_name() {
    let world = World::new();
    world.enter(|| {
        let a = stored(1u8);
        let (_, owned) = collect_owned(|| stored(2u8));
        let owned = RefCell::new(Some(owned));
        a.read(|_| drop(owned.borrow_mut().take()));
    });
}

/// After a refused create the table is untouched: the read's value and
/// every other slot still read, and new values can be made again.
#[cfg(not(feature = "loopback-engine"))]
#[test]
fn a_refused_create_inside_a_read_leaves_the_slab_intact() {
    let world = World::new();
    world.enter(|| {
        let a = stored(String::from("kept"));
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| a.read(|_| stored(3u16))));
        assert!(caught.is_err(), "the create was refused");
        assert_eq!(a.get(), "kept");
        let b = stored(4u16);
        assert_eq!(b.get(), 4);
    });
}

// ---- a stored value made in an effect's body ----

/// 101 runs of an effect that makes a stored value leave 100 of them at the
/// world root (the first run's is the build's). The ownership is the same as
/// `signal()`'s and stays; what an author gets is one warning, naming the
/// line.
#[cfg(debug_assertions)]
#[test]
fn regression_a_stored_value_made_in_an_effect_warns_once_per_site_3990() {
    let _ = __take_effect_stored_warnings();
    let world = World::new();
    let line = Rc::new(Cell::new(0));
    let l = Rc::clone(&line);
    let (n, owned) = world.enter(|| {
        collect_owned(|| {
            let n = signal(0u32);
            effect(move || {
                let v = n.get();
                l.set(line!() + 1);
                let _ = stored(v);
            });
            n
        })
    });
    assert_eq!(world.__stored_count(), 1);
    assert!(__take_effect_stored_warnings().is_empty(), "the build owns what the first run made");
    for i in 1..=100 {
        n.set(i);
        world.flush();
    }
    assert_eq!(world.__stored_count(), 101);
    let warned = __take_effect_stored_warnings();
    assert_eq!(warned.len(), 1, "once per call site: {warned:?}");
    assert_eq!((warned[0].created_at.file(), warned[0].created_at.line()), (file!(), line.get()));
    assert_eq!(warned[0].world, world.id());
    drop(owned);
    assert_eq!(world.__stored_count(), 100, "the re-runs' values are the world root's");
}

/// Creations that something owns, or that ask for the world's lifetime, are
/// not reported: a subtree an effect's re-run builds, an `unscoped` region,
/// and code that is in no effect.
#[cfg(debug_assertions)]
#[test]
fn an_owned_or_unscoped_stored_value_does_not_warn() {
    let _ = __take_effect_stored_warnings();
    let world = World::new();
    world.enter(|| {
        let n = signal(0u32);
        let subtree = RefCell::new(None);
        effect(move || {
            let v = n.get();
            let (_, owned) = collect_owned(|| stored(v));
            *subtree.borrow_mut() = Some(owned);
            unscoped(|| stored(v));
        });
        n.set(1);
        world.flush();
        stored(7u32);
    });
    assert!(__take_effect_stored_warnings().is_empty());
}
