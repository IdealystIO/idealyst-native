//! `Reactive`'s combinators, and the `ui!` control flow that takes a
//! handle: `if`, `match`, `if let Some(x)` and `for` on a `Reactive` prop.
//!
//! A component's body runs once, so a condition read there is a snapshot.
//! A combinator derives a handle from handles instead, and these tests pin
//! that its value follows its operands and that it is fixed when they are.

use std::cell::RefCell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;

use host_mock::Harness;
use runtime_macros::ui;
use runtime_vocabulary::glue::*;
use runtime_world::World;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Input,
    Filter,
    Plain,
}

impl runtime_world::IntoValue<Kind> for Kind {
    fn into_value(self) -> runtime_world::Value<Kind> {
        runtime_world::Value::Const(self)
    }
}

fn texts(log: &[String]) -> Vec<String> {
    log.iter().filter(|l| l.contains(" text ")).cloned().collect()
}

/// Read `r` before and after `change`, in `world`.
fn before_after<T: Clone + 'static>(world: &World, r: Reactive<T>, change: impl FnOnce()) -> (T, T) {
    let before = world.enter(|| r.get());
    world.enter(change);
    world.flush();
    (before, world.enter(|| r.get()))
}

#[test]
fn a_combinator_follows_its_operands() {
    let w = World::new();
    let (on, kind, title, names) = w.enter(|| {
        (signal(false), signal(Kind::Input), signal(None::<String>), signal(Vec::<String>::new()))
    });
    let live = || Reactive::<bool>::from(on);

    let r = w.enter(|| live().not());
    assert_eq!(before_after(&w, r, || on.set(true)), (true, false));
    let r = w.enter(|| live().and(true));
    assert_eq!(before_after(&w, r, || on.set(false)), (true, false));
    let r = w.enter(|| live().or(false));
    assert_eq!(before_after(&w, r, || on.set(true)), (false, true));
    // Two live operands: either one moves the result.
    let other = w.enter(|| signal(false));
    let both = w.enter(|| live().and(Reactive::<bool>::from(other)));
    assert_eq!(before_after(&w, both, || other.set(true)), (false, true));
    let any = w.enter(|| live().or(other));
    assert_eq!(before_after(&w, any, || { on.set(false); other.set(false) }), (true, false));

    let is = w.enter(|| Reactive::<Kind>::from(kind).eq(Kind::Filter));
    let isnt = w.enter(|| Reactive::<Kind>::from(kind).ne(Kind::Filter));
    assert_eq!(before_after(&w, is, || kind.set(Kind::Filter)), (false, true));
    assert_eq!(before_after(&w, isnt, || kind.set(Kind::Plain)), (false, true));
    // A fixed handle against a live one follows the live one.
    let r = w.enter(|| Reactive::Static(Kind::Input).eq(kind));
    assert_eq!(before_after(&w, r, || kind.set(Kind::Input)), (false, true));

    let r = w.enter(|| Reactive::<Option<String>>::from(title).is_some());
    assert_eq!(before_after(&w, r, || title.set(Some("t".into()))), (false, true));
    let r = w.enter(|| Reactive::<Vec<String>>::from(names).is_empty());
    assert_eq!(before_after(&w, r, || names.set(vec!["n".into()])), (true, false));

    let r = w.enter(|| live().select(Kind::Filter, kind));
    assert_eq!(before_after(&w, r, || on.set(true)), (Kind::Input, Kind::Filter));
    let r: Reactive<String> = w.enter(|| live().select("on", "off"));
    assert_eq!(before_after(&w, r, || on.set(false)), ("on".into(), "off".into()));
}

/// Fixed operands give a fixed handle, so a component given plain props
/// keeps its zero-effect path through any chain of combinators.
#[test]
fn a_combinator_on_fixed_operands_is_fixed() {
    World::new().enter(|| {
        let on = Reactive::Static(true);
        let title: Reactive<String> = "".into();
        let none: Reactive<Option<String>> = Reactive::Static(None);
        let list = Reactive::Static(vec![1, 2]);
        let count: Reactive<i64> = Reactive::Static(3);
        for (r, want) in [
            (on.not(), false),
            (on.and(false), false),
            (on.or(false), true),
            (count.eq(3), true),
            (count.ne(3), false),
            (title.eq("x"), false),
            (title.is_empty(), true),
            (list.is_empty(), false),
            (none.is_some().not(), true),
            (on.and(count.eq(3)).and(none.is_some().not()), true),
        ] {
            assert_eq!(r.static_value(), Some(want));
        }
        assert_eq!(on.select(1i64, 2i64).static_value(), Some(1));
        // A fixed `false` settles an `and` whatever the other side does.
        let live: Reactive<bool> = signal(true).into();
        assert_eq!(live.and(false).static_value(), Some(false));
        assert_eq!(live.or(true).static_value(), Some(true));
        // A fixed condition picks its side and follows that side only.
        assert!(on.select(live, false).is_dynamic());
    });
}

#[test]
fn an_if_on_a_combinator_follows_its_handles() {
    let h = Harness::new();
    let on = h.world.enter(|| signal(false));
    let _r = h.mount(h.world.enter(|| {
        let checked: Reactive<bool> = on.into();
        let kind: Reactive<Kind> = Reactive::Static(Kind::Input);
        ui! {
            view() {
                if checked.not().and(kind.eq(Kind::Input)) { text { "off" } } else { text { "on" } }
            }
        }
    }));
    assert_eq!(texts(&h.take_log()), ["create n2 text \"off\""]);
    h.world.enter(|| on.set(true));
    h.flush();
    assert_eq!(texts(&h.take_log()), ["create n3 text \"on\""]);
}

/// The combinators share names with ordinary methods, whose `bool` keeps
/// the lowering it had: a tracked read in it still rebuilds.
#[test]
fn an_if_on_a_plain_method_of_the_same_name_still_works() {
    let h = Harness::new();
    let names = h.world.enter(|| signal(Vec::<String>::new()));
    let fixed: Vec<i32> = vec![1];
    let _r = h.mount(h.world.enter(|| {
        ui! {
            view() {
                if names.get().is_empty() { text { "none" } } else { text { "some" } }
                if fixed.is_empty() { text { "a" } } else { text { "b" } }
            }
        }
    }));
    assert_eq!(texts(&h.take_log()).len(), 2);
    h.world.enter(|| names.set(vec!["n".into()]));
    h.flush();
    let log = texts(&h.take_log());
    assert!(log.len() == 1 && log[0].ends_with("\"some\""), "{log:?}");
}

#[test]
fn a_match_on_a_handle_switches_arms() {
    let h = Harness::new();
    let kind = h.world.enter(|| signal(Kind::Input));
    let _r = h.mount(h.world.enter(|| {
        let kind: Reactive<Kind> = kind.into();
        ui! {
            view() {
                match kind {
                    Kind::Input => { text { "input" } }
                    Kind::Filter => { text { "filter" } text { "check" } }
                    _ => {}
                }
            }
        }
    }));
    assert_eq!(texts(&h.take_log()), ["create n2 text \"input\""]);
    h.world.enter(|| kind.set(Kind::Filter));
    h.flush();
    assert_eq!(texts(&h.take_log()).len(), 2, "both nodes of the arm");
    // An equal value keeps the arm.
    h.world.enter(|| kind.set_always(Kind::Filter));
    h.flush();
    assert!(texts(&h.take_log()).is_empty());
    h.world.enter(|| kind.set(Kind::Plain));
    h.flush();
    assert!(texts(&h.take_log()).is_empty(), "the empty arm builds nothing");
}

/// A fixed handle and a plain value both build their arm once, with no
/// reactive region.
#[test]
fn a_match_on_a_fixed_scrutinee_is_static() {
    let h = Harness::new();
    let _r = h.mount(h.world.enter(|| {
        let handle = Reactive::Static(Kind::Filter);
        let plain = Kind::Plain;
        ui! {
            view() {
                match handle { Kind::Filter => { text { "h" } } _ => {} }
                match plain { Kind::Plain => { text { "p" } } _ => {} }
            }
        }
    }));
    let log = h.take_log();
    assert!(!log.iter().any(|l| l.contains("anchor")), "{log:?}");
    assert_eq!(texts(&log).len(), 2);
}

/// Regression guard for the lowering that decides by type: a `match` or an
/// `if let` on a plain value keeps what Rust gives it. Its arms borrow and
/// move locals that a `'static` closure could not take, and a local moved
/// in one arm is still there for another. This test is that it compiles.
#[test]
fn regression_a_plain_match_still_borrows_and_moves_locals() {
    // Neither `Clone` nor `PartialEq`, like a type a `switch` couldn't take.
    enum Shape {
        #[allow(dead_code)]
        Dot,
        Line,
    }
    struct Props {
        shape: Shape,
        note: Option<String>,
    }
    fn built(content: String) -> Element {
        text(content).into_element()
    }
    fn borrowed(content: &str) -> Element {
        text(content.to_string()).into_element()
    }

    let h = Harness::new();
    let local = String::from("borrowed");
    let borrowed_local: &str = &local;
    let props = Props { shape: Shape::Line, note: Some("note".into()) };
    let title = Some(String::from("title"));
    let moved = String::from("moved");
    let _r = h.mount(h.world.enter(|| {
        let by_ref = &props;
        let looked = ui! {
            view() {
                match by_ref.shape { Shape::Dot => { text { "dot" } } _ => { { borrowed(borrowed_local) } } }
                if let Some(_) = by_ref.note { text { "noted" } }
                if let Some(note) = &props.note { { borrowed(note) } }
            }
        };
        let taken = ui! {
            view() {
                match props.shape { Shape::Dot => { { built(moved) } } Shape::Line => { { built(moved) } } }
                if let Some(title) = title { { built(title) } }
                if let Some(note) = props.note { { built(note) } } else { text { "none" } }
            }
        };
        fragment(vec![looked, taken])
    }));
    let log = texts(&h.take_log());
    let said: Vec<&str> = log.iter().filter_map(|l| l.split('"').nth(1)).collect();
    assert_eq!(said, ["borrowed", "noted", "note", "moved", "title", "note"]);
    assert_eq!(local, "borrowed", "still this test's");
}

#[test]
fn if_let_on_a_handle_keeps_its_arm_and_rebuilds_on_none() {
    let h = Harness::new();
    let title = h.world.enter(|| signal(Some(String::from("one"))));
    let _r = h.mount(h.world.enter(|| {
        let title: Reactive<Option<String>> = title.into();
        ui! {
            view() {
                if let Some(x) = title { text { x } } else { text { "none" } }
            }
        }
    }));
    let log = h.take_log();
    assert!(log.iter().any(|l| l.contains("\"one\"")), "{log:?}");
    h.world.enter(|| title.set(Some("two".into())));
    h.flush();
    let log = h.take_log();
    assert_eq!(log, ["update_text n2 \"two\""], "the arm stayed and its text followed");
    h.world.enter(|| title.set(None));
    h.flush();
    let log = texts(&h.take_log());
    assert!(log.len() == 1 && log[0].ends_with("\"none\""), "{log:?}");
    h.world.enter(|| title.set(Some("three".into())));
    h.flush();
    assert!(h.take_log().iter().any(|l| l.contains("\"three\"")));
}

/// `x` belongs to the arm. A copy kept past it is stale once there is no
/// value, and reading it says so, like any handle that outlived its scope.
#[test]
fn if_let_binding_outlives_arm_is_stale() {
    let h = Harness::new();
    let title = h.world.enter(|| signal(Some(String::from("one"))));
    let kept: Rc<RefCell<Option<Reactive<String>>>> = Rc::default();
    let _r = h.mount(h.world.enter(|| {
        let title: Reactive<Option<String>> = title.into();
        let kept = Rc::clone(&kept);
        ui! {
            view() {
                if let Some(x) = title {
                    { *kept.borrow_mut() = Some(x); text(x) }
                }
            }
        }
    }));
    let x = kept.borrow().expect("the arm ran");
    assert_eq!(h.world.enter(|| x.get()), "one");
    h.world.enter(|| title.set(Some("two".into())));
    h.flush();
    assert_eq!(h.world.enter(|| x.get()), "two");
    h.world.enter(|| title.set(None));
    h.flush();
    assert!(!x.is_alive());
    let panic = catch_unwind(AssertUnwindSafe(|| h.world.enter(|| x.get()))).unwrap_err();
    let said = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default();
    assert!(said.contains("stale-signal-handle"), "{said}");
}

/// An effect in the arm may run before the arm is taken down, in the very
/// flush that ends it. It reads the last value rather than panicking.
#[test]
fn an_effect_in_the_arm_survives_the_flush_that_ends_it() {
    let h = Harness::new();
    let title = h.world.enter(|| signal(Some(1i32)));
    let seen: Rc<RefCell<Vec<i32>>> = Rc::default();
    let _r = h.mount(h.world.enter(|| {
        let title: Reactive<Option<i32>> = title.into();
        let seen = Rc::clone(&seen);
        ui! {
            view() {
                if let Some(x) = title {
                    { let seen = Rc::clone(&seen); effect(move || seen.borrow_mut().push(x.get())); text("t") }
                }
            }
        }
    }));
    h.world.enter(|| title.set(Some(2)));
    h.flush();
    h.world.enter(|| title.set(None));
    h.flush();
    assert_eq!(seen.borrow()[..2], [1, 2]);
    assert!(seen.borrow()[2..].iter().all(|v| *v == 2), "{:?}", seen.borrow());
}

#[test]
fn a_for_on_a_list_handle_follows_the_list() {
    let h = Harness::new();
    let names = h.world.enter(|| signal(vec!["a".to_string(), "b".to_string()]));
    let _r = h.mount(h.world.enter(|| {
        let names: Reactive<Vec<String>> = names.into();
        let fixed: Reactive<Vec<String>> = Reactive::Static(vec!["f".into()]);
        ui! {
            view() {
                for name in names, key = name.clone() { text { name } }
                for name in fixed, key = name.clone() { text { name } }
            }
        }
    }));
    assert_eq!(texts(&h.take_log()).len(), 3);
    h.world.enter(|| names.set(vec!["b".into(), "c".into(), "a".into()]));
    h.flush();
    // This host has no splicing, so it rebuilds the live list; the fixed
    // one is not a region and stays as built.
    let log = texts(&h.take_log());
    let said: Vec<&str> = log.iter().filter_map(|l| l.split('"').nth(1)).collect();
    assert_eq!(said, ["b", "c", "a"]);
}

/// A handle on a `T` passed to an optional prop is a set value that
/// follows the handle.
#[test]
fn a_handle_fills_an_optional_prop() {
    let w = World::new();
    let name = w.enter(|| signal("a".to_string()));
    let r = w.enter(|| Reactive::<Option<String>>::from(Reactive::<String>::from(name)));
    assert_eq!(before_after(&w, r, || name.set("b".into())), (Some("a".into()), Some("b".into())));
    let fixed = w.enter(|| Reactive::<Option<bool>>::from(Reactive::Static(true)));
    assert_eq!(w.enter(|| fixed.get()), Some(true));
}

/// A combinator's call as the scrutinee: its value picks the arm.
#[test]
fn a_match_on_a_combinator_follows_its_value() {
    let h = Harness::new();
    let on = h.world.enter(|| signal(false));
    let compact = h.world.enter(|| Reactive::<bool>::from(on));
    let _r = h.mount(h.world.enter(|| {
        ui! {
            view {
                match compact.select(Kind::Input, Kind::Filter) {
                    Kind::Input => { text { "input" } }
                    _ => { text { "other" } }
                }
            }
        }
    }));
    h.flush();
    assert!(texts(&h.take_log())[0].contains("other"));
    h.world.enter(|| on.set(true));
    h.flush();
    assert!(texts(&h.take_log())[0].contains("input"));
}
