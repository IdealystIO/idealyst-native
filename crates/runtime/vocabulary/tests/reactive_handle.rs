//! `Reactive<T>` is a `Copy` handle into the world's arena.
//!
//! A prop used to be an enum holding its value or an `Rc` closure, so it was
//! `Clone` only and a component reaching for one prop in several closures
//! cloned it each time. It is now a `(world, slab, slot, generation)`
//! handle, `Copy` for every `T`, whose slot belongs to the scope that made
//! it. These tests pin the handle contract (copy, lifetime, stale read) and
//! that every read and conversion behaves as the enum did.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_vocabulary::glue::{effect, signal, Reactive, LiveValue};
use runtime_world::{collect_owned, IntoValue, Value, World};

/// A prop type with no `Copy` (and no `PartialEq`, which a `Signal` needs).
#[derive(Clone, Debug)]
struct Label(String);

fn assert_copy<T: Copy>(_: &T) {}

#[test]
fn a_reactive_of_a_non_copy_type_is_copy_and_usable_twice_without_clone() {
    let world = World::new();
    world.enter(|| {
        let label: Reactive<Label> = Reactive::Static(Label("ok".into()));
        assert_copy(&label);
        // Moved into two closures, no `.clone()`.
        let first = move || label.get().0;
        let second = move || label.get().0.len();
        assert_eq!(first(), "ok");
        assert_eq!(second(), 2);
        assert_eq!(label.get().0, "ok", "and still usable here");
    });
}

#[test]
fn static_reads_return_the_value() {
    let world = World::new();
    world.enter(|| {
        let r: Reactive<String> = "hi".into();
        assert!(r.is_static());
        assert!(!r.is_dynamic());
        assert_eq!(r.get(), "hi");
        assert_eq!(r.get_untracked(), "hi");
        assert_eq!(r.static_value().as_deref(), Some("hi"));
        assert!(matches!(r.live(), LiveValue::Static(s) if s == "hi"));
    });
}

#[test]
fn dynamic_reads_follow_the_signal_and_track_only_when_asked() {
    let world = World::new();
    let (s, r, tracked, untracked) = world.enter(|| {
        let s = signal(1i32);
        let r: Reactive<i32> = s.into();
        let tracked = Rc::new(Cell::new(0));
        let untracked = Rc::new(Cell::new(0));
        let (t, u) = (Rc::clone(&tracked), Rc::clone(&untracked));
        effect(move || t.set(r.get()));
        effect(move || u.set(r.get_untracked()));
        (s, r, tracked, untracked)
    });
    assert!(world.enter(|| r.is_dynamic()));
    assert_eq!(world.enter(|| r.static_value()), None);
    world.enter(|| s.set(5));
    world.flush();
    assert_eq!(tracked.get(), 5, "get() subscribed the effect");
    assert_eq!(untracked.get(), 1, "get_untracked() did not");
    assert_eq!(world.enter(|| r.get()), 5);
}

#[test]
fn map_keeps_liveness() {
    let world = World::new();
    let (s, doubled, fixed) = world.enter(|| {
        let s = signal(2i32);
        let live: Reactive<i32> = s.into();
        let fixed: Reactive<i32> = Reactive::Static(3);
        (s, live.map(|v| v * 2), fixed.map(|v| v * 2))
    });
    assert!(world.enter(|| fixed.is_static()));
    assert_eq!(world.enter(|| fixed.get()), 6);
    assert!(world.enter(|| doubled.is_dynamic()));
    world.enter(|| s.set(10));
    world.flush();
    assert_eq!(world.enter(|| doubled.get()), 20);
}

#[test]
fn bind_applies_a_static_once_and_follows_a_dynamic() {
    let world = World::new();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = world.enter(|| {
        let s = signal(1i32);
        let fixed: Reactive<i32> = Reactive::Static(7);
        let live: Reactive<i32> = s.into();
        let a = Rc::clone(&seen);
        fixed.bind(move |v| a.borrow_mut().push(("static", v)));
        let b = Rc::clone(&seen);
        live.bind(move |v| b.borrow_mut().push(("live", v)));
        s
    });
    world.enter(|| s.set(2));
    world.flush();
    assert_eq!(
        *seen.borrow(),
        vec![("static", 7), ("live", 1), ("live", 2)]
    );
}

#[test]
fn into_value_and_into_closure_carry_the_value_out_of_the_slot() {
    let world = World::new();
    let ((value, closure), owned) = world.enter(|| {
        collect_owned(|| {
            let r: Reactive<i32> = Reactive::Static(4);
            (r.into_value(), r.into_closure())
        })
    });
    drop(owned);
    // Both own the value: neither reads the (now freed) slot.
    assert!(matches!(value, Value::Const(4)));
    assert_eq!(closure(), 4);
}

#[test]
fn a_dynamic_closure_may_read_other_reactives() {
    let world = World::new();
    world.enter(|| {
        let base: Reactive<i32> = Reactive::Static(20);
        let derived: Reactive<i32> = Reactive::derive(move || base.get() + 1);
        let twice: Reactive<i32> = Reactive::derive(move || derived.get() * 2);
        assert_eq!(twice.get(), 42);
    });
}

#[test]
fn disposing_the_scope_frees_the_slot() {
    let world = World::new();
    let (r, owned) = world.enter(|| collect_owned(|| Reactive::Static(Label("scoped".into()))));
    assert!(world.enter(|| r.is_alive()));
    drop(owned);
    assert!(!r.is_alive(), "the scope's drop freed the slot");
    // Debug output of a freed handle says so instead of panicking.
    assert!(format!("{r:?}").contains("<freed>"));
}

#[test]
#[should_panic(expected = "idealyst[stale-signal-handle]")]
fn a_stale_reactive_read_panics() {
    let world = World::new();
    let (r, owned) = world.enter(|| collect_owned(|| Reactive::Static(Label("gone".into()))));
    drop(owned);
    // A new value takes the freed slot; the generation tells them apart.
    let _fresh = world.enter(|| Reactive::Static(Label("reused".into())));
    let _ = world.enter(|| r.get());
}

#[test]
#[should_panic(expected = "outside World::enter")]
fn making_a_reactive_outside_a_world_panics_like_a_signal() {
    let _: Reactive<i32> = Reactive::Static(1);
}

#[test]
fn default_and_debug_read_as_before() {
    let world = World::new();
    world.enter(|| {
        let d: Reactive<Option<String>> = Reactive::default();
        assert_eq!(d.get(), None);
        assert_eq!(format!("{d:?}"), "Reactive::Static(None)");
        let live: Reactive<i32> = Reactive::derive(|| 1);
        assert_eq!(format!("{live:?}"), "Reactive::Dynamic(<closure>)");
    });
}

/// The second lifetime hazard: a prop handle copied into a signal that
/// outlives the build that made it. The signal keeps the handle, the
/// handle's slot goes with its scope, and the next read panics with the
/// stale-handle message rather than reading a freed or reused slot.
#[test]
#[should_panic(expected = "idealyst[stale-signal-handle]")]
fn regression_a_reactive_prop_stored_in_a_longer_lived_signal_goes_stale() {
    use runtime_vocabulary::glue::Signal;
    #[derive(Clone, Copy)]
    struct Held(Reactive<String>);
    impl PartialEq for Held {
        fn eq(&self, _: &Self) -> bool {
            false
        }
    }
    let world = World::new();
    let keep: Signal<Option<Held>> = world.enter(|| signal(None));
    let owned = world.enter(|| {
        collect_owned(|| {
            let prop: Reactive<String> = "built in a child scope".into();
            keep.set(Some(Held(prop)));
        })
    });
    world.flush();
    drop(owned.1);
    let _ = world.enter(|| keep.get().map(|h| h.0.get()));
}

/// The fix for that hazard: data holds a `LiveValue`, which owns its value
/// and needs no world, so it lives as long as whatever holds it.
#[test]
fn a_live_value_is_owned_data_that_outlives_any_scope() {
    // Built with no world at all (a fetch continuation, a handler).
    let label: LiveValue<String> = "row".into();
    let world = World::new();
    let (live, owned) = world.enter(|| {
        collect_owned(|| {
            let s = signal(1i32);
            let live: LiveValue<String> = LiveValue::<i32>::from(s).map(|n| format!("n={n}"));
            (live, s)
        })
    });
    let (live, s) = live;
    assert_eq!(label.get(), "row");
    assert_eq!(world.enter(|| live.get()), "n=1");
    world.enter(|| s.set(2));
    world.flush();
    assert_eq!(world.enter(|| live.get_untracked()), "n=2");
    drop(owned);
    // The static one needs nothing; it still reads after the scope went.
    assert_eq!(label.clone().get(), "row");
}

#[test]
fn rx_builds_a_live_value_that_converts_into_a_prop() {
    // No world needed to build it.
    let v: LiveValue<i32> = runtime_vocabulary::rx!(7);
    assert!(v.is_dynamic());
    let world = World::new();
    world.enter(|| {
        let prop: Reactive<i32> = v.clone().into();
        assert!(prop.is_dynamic());
        assert_eq!(prop.get(), 7);
        // `live()` copies the contents back out, not the handle.
        assert_eq!(prop.live().get(), 7);
    });
}

/// A `LiveValue<String>` (an i18n message, `rx!` over a `String`) in the
/// optional text props a `Reactive<String>` fits: a field's label, hint and
/// error, an option's description.
#[test]
fn regression_4177_a_live_value_fills_an_optional_prop() {
    let world = World::new();
    world.enter(|| {
        let n = signal(1i32);
        let prop: Reactive<Option<String>> = runtime_vocabulary::rx!(format!("n={}", n.get())).into();
        let data: LiveValue<Option<String>> = runtime_vocabulary::rx!(format!("n={}", n.get())).into();
        assert!(prop.is_dynamic() && data.is_dynamic());
        assert_eq!(prop.get().as_deref(), Some("n=1"));
        n.set(2);
        world.flush();
        assert_eq!(prop.get().as_deref(), Some("n=2"));
        assert_eq!(data.get().as_deref(), Some("n=2"));

        let fixed: Reactive<Option<String>> = LiveValue::Static("a".to_string()).into();
        assert_eq!(fixed.static_value(), Some(Some("a".into())));
        // An optional live value still goes in as it is, its type inferred.
        let same: Reactive<Option<String>> = runtime_vocabulary::rx!(if n.get() > 9 { Some("b".into()) } else { None }).into();
        assert_eq!(same.get(), None);
        // And `rx!` still learns what `.into()` makes from any other
        // optional prop: one more source for every `T` would leave it open.
        let other: Reactive<Option<u64>> = runtime_vocabulary::rx!(7u64.into()).into();
        assert_eq!(other.get(), Some(7));
    });
}

#[test]
fn live_value_conversions_and_reads() {
    let s: LiveValue<String> = "a".into();
    assert_eq!(s.static_value().as_deref(), Some("a"));
    let o: LiveValue<Option<String>> = "b".into();
    assert_eq!(o.get().as_deref(), Some("b"));
    let o: LiveValue<Option<String>> = String::from("c").into();
    assert_eq!(o.get().as_deref(), Some("c"));
    let n: LiveValue<u8> = 3.into();
    assert_eq!(n.map(|n| n * 2).get(), 6);
    let d: LiveValue<Option<String>> = LiveValue::default();
    assert_eq!(d.get(), None);
    assert_eq!(format!("{:?}", LiveValue::Static(1)), "LiveValue::Static(1)");
    let seen = Rc::new(RefCell::new(Vec::new()));
    let sink = Rc::clone(&seen);
    LiveValue::Static(5).bind(move |v| sink.borrow_mut().push(v));
    assert_eq!(*seen.borrow(), vec![5]);
    assert_eq!((LiveValue::Static(9).into_closure())(), 9);
    match LiveValue::Static(1i32).into_value() {
        Value::Const(v) => assert_eq!(v, 1),
        Value::Dyn(_) => panic!("a static value stays a constant"),
    }
}
