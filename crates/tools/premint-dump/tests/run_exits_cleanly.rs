//! `premint_dump::run` must end the process with status 0 once the CSS is
//! written.
//!
//! Regression: `run` crawled on the calling thread and then called
//! `exit(0)`. On macOS `exit()` runs the calling thread's thread-local
//! destructors, and the crawl's leaked trees reference reactive
//! thread-locals, so the dump aborted ("cannot access a Thread Local
//! Storage value during or after destruction") after writing a complete
//! file, and the CLI, which checks the dump's status, failed the build.
//!
//! `run` ends the process, so the test re-runs this test binary as a child
//! that calls it.

use std::process::Command;

use runtime_core::{signal, IntoElement as _};
use runtime_vocabulary::builders::text;
use swap_navigator::{Route, Screen, SwapBuilder as _, SwapNavigator};

const CHILD_ENV: &str = "PREMINT_DUMP_RUN_CHILD_OUT";
const HOME: Route<()> = Route::<()>::new("home", "/");
const ABOUT: Route<()> = Route::<()>::new("about", "/about");

/// Screens that create signals, so the leaked trees hold reactive state.
fn app() -> runtime_scene::Element {
    let screen = |label: &'static str| {
        let count = signal(0);
        Screen::new(text().content(move || format!("{label} {}", count.get())).build())
    };
    SwapNavigator::new(&HOME)
        .screen(HOME, move |_| screen("home"))
        .screen(ABOUT, move |_| screen("about"))
        .into_element()
}

#[test]
fn child_runs_the_dump() {
    if let Some(out) = std::env::var_os(CHILD_ENV) {
        premint_dump::run(|_| {}, app, out);
    }
}

#[test]
fn regression_run_exits_zero_after_writing_the_css() {
    let dir = tempfile_dir();
    let out = dir.join("premint.css");
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_runs_the_dump", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, &out)
        .output()
        .expect("spawn the child");
    let stderr = String::from_utf8_lossy(&child.stderr);
    assert!(child.status.success(), "the dump must exit 0; got {:?}:\n{stderr}", child.status);
    assert!(stderr.contains("mounted 2 route(s)"), "both routes crawled:\n{stderr}");
    assert!(out.is_file(), "the CSS was written");
    let _ = std::fs::remove_dir_all(&dir);
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("premint-run-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
