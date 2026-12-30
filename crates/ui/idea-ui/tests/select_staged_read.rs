//! `regression_select_live_options_log_a_staged_read_warning` (LumiTask
//! #4196): a `Select` given live `options` logged `idealyst[staged-read]` as it
//! mounted. `live_options` seeded its signal with the current rows and then
//! published the same rows again from its effect's first run, so the trigger
//! label's build-time read landed on a staged write.
//!
//! The build-time read is the robot registry's (dev builds, on here through the
//! `runtime-vocabulary/robot` dev-dependency), so the test sees what a debug
//! web build sees.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Once;

use host_mock::Harness;
use idea_ui::{install_idea_theme, light_theme, Select, SelectOption};
use runtime_core::{rx, signal, ui, Signal};
use runtime_shared::logging::{install_logger, LogLevel, Logger};

thread_local! {
    static STAGED_READS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// The kernel emits on the reading thread, so each test sees only its own.
struct Capture;

impl Logger for Capture {
    fn log(&self, _level: LogLevel, msg: &str) {
        if msg.contains("staged-read") {
            STAGED_READS.with(|w| w.borrow_mut().push(msg.to_string()));
        }
    }
}

fn staged_reads() -> Vec<String> {
    STAGED_READS.with(|w| w.borrow().clone())
}

fn capture() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| install_logger(Box::new(Capture)));
}

fn rows(names: &[String]) -> Vec<SelectOption> {
    names.iter().map(|n| SelectOption::new(n.clone(), format!("{n} team"))).collect()
}

/// The text the trigger's label was last told to show.
fn shows(log: &[String], label: &str) -> bool {
    log.iter()
        .rfind(|l| l.starts_with("update_text"))
        .is_some_and(|l| l.ends_with(&format!("{label:?}")))
}

/// Mounts a `Select` whose options follow `teams`, as a workspace switcher
/// does, with `blue` chosen.
fn mount(h: &Harness, initial: &[&str]) -> (Signal<Vec<String>>, runtime_scene::Realized<u32>) {
    let initial: Vec<String> = initial.iter().map(|s| s.to_string()).collect();
    let out: Rc<RefCell<Option<Signal<Vec<String>>>>> = Rc::default();
    let slot = out.clone();
    // The theme lands in a turn of its own, so the only staged writes at
    // mount are the ones the Select makes.
    h.world.enter(|| install_idea_theme(light_theme()));
    h.flush();
    let tree = h.world.enter(|| {
        let teams = signal(initial);
        *slot.borrow_mut() = Some(teams);
        let options = rx!(rows(&teams.get()));
        let value = signal(String::from("blue"));
        let on_change: Rc<dyn Fn(String)> = Rc::new(|_| {});
        ui! { Select(value = value, on_change = on_change, options = options, placeholder = Some("Workspace".to_string())) }
    });
    let realized = h.mount(tree);
    h.flush();
    let teams = out.borrow().expect("built");
    (teams, realized)
}

#[test]
fn regression_select_live_options_log_a_staged_read_warning() {
    capture();
    let h = Harness::new();
    let (_teams, _r) = mount(&h, &["blue"]);
    assert_eq!(staged_reads(), Vec::<String>::new());
    let log = h.take_log();
    assert!(shows(&log, "blue team"), "{log:?}");
}

#[test]
fn regression_select_options_arriving_after_mount_log_a_staged_read_warning() {
    capture();
    let h = Harness::new();
    let (teams, _r) = mount(&h, &[]);
    let log = h.take_log();
    assert!(shows(&log, "Workspace"), "{log:?}");

    h.world.enter(|| teams.set(vec!["blue".to_string()]));
    h.flush();

    assert_eq!(staged_reads(), Vec::<String>::new());
    let log = h.take_log();
    assert!(shows(&log, "blue team"), "{log:?}");
}
