//! A `ui!` `if` whose branch reads the state its condition guards. When the
//! condition turns false, the branch's bindings are freed before they can
//! run on the state that closed it: a round runs the branch's driver before
//! the effects the driver built (`runtime-world`, `EffectData::depth`).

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
