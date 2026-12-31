//! A `ui!` `if` whose branch reads the state its condition guards. When the
//! condition turns false, the branch's bindings and memos are freed before
//! they can run on the state that closed it: a round runs the branch's
//! driver before the effects the driver built (`runtime-world`,
//! `EffectData::depth`), and a memo the driver built waits for it
//! (`DerivationHold`).

use host_mock::Harness;
use runtime_macros::ui;
use runtime_vocabulary::glue::*;

fn texts(log: &[String]) -> Vec<String> {
    log.iter().filter(|l| l.contains(" text ")).cloned().collect()
}

#[test]
fn regression_a_branch_binding_never_unwraps_the_none_that_closes_it() {
    let h = Harness::new();
    let user = h.world.enter(|| runtime_world::signal(Some("ada".to_string())));
    let _r = h.mount(h.world.enter(|| {
        ui! {
            view() {
                if user.get().is_some() {
                    text { move || user.get().unwrap() }
                } else {
                    text { "signed out" }
                }
            }
        }
    }));
    let log = h.take_log();
    assert!(log.iter().any(|l| l.contains("ada")), "the branch shows the user: {log:?}");
    h.world.enter(|| user.set(None));
    h.flush();
    assert_eq!(texts(&h.take_log()), ["create n3 text \"signed out\""]);
}

#[test]
fn a_branch_binding_kept_by_its_driver_shows_the_new_value() {
    let h = Harness::new();
    let user = h.world.enter(|| runtime_world::signal(Some("ada".to_string())));
    let _r = h.mount(h.world.enter(|| {
        ui! {
            view() {
                if user.get().is_some() { text { move || user.get().unwrap() } }
            }
        }
    }));
    h.take_log();
    h.world.enter(|| user.set(Some("grace".to_string())));
    h.flush();
    let log = h.take_log();
    assert!(log.iter().any(|l| l.contains("grace")), "the binding updated: {log:?}");
}

/// A branch that computes from what it guards, through a memo.
fn name_length(user: runtime_world::Signal<Option<String>>) -> Element {
    let len = runtime_world::memo(move || user.get().unwrap().len());
    text(move || format!("{} letters", len.get())).into_element()
}

#[test]
fn regression_a_branch_memo_never_unwraps_the_none_that_closes_it() {
    let h = Harness::new();
    let user = h.world.enter(|| runtime_world::signal(Some("ada".to_string())));
    let _r = h.mount(h.world.enter(|| {
        ui! {
            view() {
                if user.get().is_some() {
                    { name_length(user) }
                } else {
                    text { "signed out" }
                }
            }
        }
    }));
    let log = h.take_log();
    assert!(log.iter().any(|l| l.contains("3 letters")), "the branch shows the length: {log:?}");
    h.world.enter(|| user.set(None));
    h.flush();
    assert!(h.take_log().iter().any(|l| l.contains("signed out")), "the other arm shows");
}

#[test]
fn a_branch_memo_kept_by_its_driver_shows_the_new_value() {
    let h = Harness::new();
    let user = h.world.enter(|| runtime_world::signal(Some("ada".to_string())));
    let _r = h.mount(h.world.enter(|| {
        ui! {
            view() {
                if user.get().is_some() { { name_length(user) } }
            }
        }
    }));
    h.take_log();
    h.world.enter(|| user.set(Some("grace".to_string())));
    h.flush();
    let log = h.take_log();
    assert!(log.iter().any(|l| l.contains("5 letters")), "the memo updated: {log:?}");
}
