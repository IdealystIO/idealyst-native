//! The wait every GTK test here goes through (`support::pump_until`). No
//! display needed: it only drives the default `MainContext`.

#![cfg(target_os = "linux")]

mod support;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use backend_linux::gtk4;

/// REGRESSION: tests waited a fixed number of loop turns
/// (`for _ in 0..20_000 { ctx.iteration(false) }`), which an idle loop finishes
/// before a source due a few hundred milliseconds out ever fires. That is how
/// `activity_indicator_size` failed under load.
#[test]
fn regression_linux_fixed_turn_wait_gave_up_before_a_late_condition() {
    let fired = Rc::new(Cell::new(false));
    let flag = fired.clone();
    gtk4::glib::timeout_add_local_once(Duration::from_millis(300), move || flag.set(true));
    assert!(support::pump_until(|| fired.get()), "the wait outlasts a late condition");
}
