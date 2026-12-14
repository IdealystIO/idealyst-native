//! `handle(…)`: a handler that creates reactive state, owned by the
//! component that made it (idealyst#35).

use std::cell::RefCell;
use std::rc::Rc;

use runtime_vocabulary::glue::handle;
use runtime_world::{collect_owned, signal, Signal, World};

/// The #35 shape: a handler that creates a signal per item and stores
/// them in a list signal. Without `handle` it panics (no world, no
/// owner); with it, the item signals work and belong to the component.
#[test]
fn regression_a_handle_creates_item_signals_owned_by_its_component() {
    let world = World::new();
    let ((options, add), component) = world.enter(|| {
        collect_owned(|| {
            let options: Signal<Vec<Signal<String>>> = signal(Vec::new());
            let add = handle(move || {
                let label = signal(String::from("blank"));
                options.update(|l| {
                    let mut l = l.clone();
                    l.push(label);
                    l
                });
            });
            (options, add)
        })
    });

    // Fired by the platform: no world entered.
    add();
    add();
    world.flush();

    let labels = world.enter(|| options.get());
    assert_eq!(labels.len(), 2);
    labels[0].set("Red".into());
    world.flush();
    assert_eq!(labels[0].get(), "Red", "each item's signal updates on its own");
    assert_eq!(labels[1].get(), "blank");

    // The component unmounts: what its handler created goes with it.
    drop(component);
    assert!(!labels[0].is_alive(), "freed with the component");
    assert!(!labels[1].is_alive());
}

/// Arguments flow through, typed or inferred from the body.
#[test]
fn handlers_take_arguments() {
    let world = World::new();
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let (on_change, _c) = world.enter(|| {
        collect_owned(|| {
            let seen = seen.clone();
            let last: Signal<String> = signal(String::new());
            let on_change: Rc<dyn Fn(String)> = handle(move |v: String| {
                let copy = signal(v.clone());
                last.set(copy.get());
                seen.borrow_mut().push(v);
            });
            on_change
        })
    });
    on_change("a".into());
    assert_eq!(*seen.borrow(), ["a"]);
}

/// Outside a build `handle` captures nothing: the closure runs as is.
#[test]
fn handle_outside_a_build_is_a_plain_closure() {
    let hits = Rc::new(std::cell::Cell::new(0));
    let h = hits.clone();
    let f = handle(move || h.set(h.get() + 1));
    f();
    assert_eq!(hits.get(), 1);
}

/// An untyped argument infers when the body pins its type (`last.set(v)`).
/// One the body only calls a method on (`v.len()`) needs `|v: String|`:
/// the expected handler type does not reach a closure through `handle`.
#[test]
fn an_untyped_argument_infers_from_the_body() {
    let world = World::new();
    let (on_change, _c) = world.enter(|| {
        collect_owned(|| {
            let last: Signal<String> = signal(String::new());
            let on_change: Rc<dyn Fn(String)> = handle(move |v| last.set(v));
            on_change
        })
    });
    on_change("a".into());
}


/// The handlers of one build share one owner list: five `handle` calls add
/// one slot to the component's scope, not five. A second build gets its
/// own, and each frees what its handlers made.
///
/// A bridged engine (`loopback-engine`, a remote guest) can't see the
/// host's collector stack, so `collector_id()` is `None` there and each
/// `handle` keeps a list of its own: one slot per handler, and the same
/// freeing. The test holds each engine to its half.
#[test]
fn handlers_of_one_build_share_one_owner() {
    let world = World::new();
    let ((hs, base), owned) = world.enter(|| {
        collect_owned(|| {
            let count: Signal<u32> = signal(0);
            let base = runtime_world::collector_id();
            let hs: Vec<Rc<dyn Fn()>> = (0..5).map(|_| handle(move || count.set(count.peek() + 1))).collect();
            (hs, base)
        })
    });
    if bridged_engine() {
        assert_eq!(base, None, "a guest sees no collector ids");
        assert_eq!(owned.len(), 6, "the component's signal plus one list per handler");
    } else {
        assert!(base.is_some());
        assert_eq!(owned.len(), 2, "the component's signal plus one shared owner list");
    }

    let (made, other) = world.enter(|| {
        collect_owned(|| {
            let made: Signal<Vec<Signal<u8>>> = signal(Vec::new());
            let h = handle(move || made.update(|v| { let mut v = v.clone(); v.push(signal(1)); v }));
            (made, h)
        })
    });
    let (made, h) = made;
    h();
    world.flush();
    let item = world.enter(|| made.get())[0];
    assert!(item.is_alive());
    for h in &hs { h(); }
    drop(other);
    assert!(!item.is_alive(), "the second build's list freed its handler's signal");
    drop(owned);
}

/// Whether the kernel runs on the bridged engine: `remote-loopback` (or
/// `--features runtime-world/loopback-engine`) swaps it in, and an
/// integration test can't see a dependency's features.
fn bridged_engine() -> bool {
    let world = World::new();
    world.enter(|| collect_owned(runtime_world::collector_id).0.is_none())
}

/// A `Handler` is accepted where a primitive takes a closure action
/// (`button(on_click = …)`), and firing it runs the handler.
#[test]
fn a_handler_is_an_action() {
    use runtime_shared::IntoAction;
    let hits = Rc::new(std::cell::Cell::new(0));
    let h = hits.clone();
    let handler: runtime_vocabulary::glue::Handler = handle(move || h.set(h.get() + 1));
    let action = handler.into_action();
    (action.fire)();
    assert_eq!(hits.get(), 1);
}
