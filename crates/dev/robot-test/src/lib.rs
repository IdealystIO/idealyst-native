//! Cross-platform end-to-end tests, authored in Rust.
//!
//! Write a test as a normal function tagged [`#[idea_test]`](idea_test); it
//! drives a relay-connected [`App`] with a Playwright-flavoured
//! `locate → act → assert` vocabulary, and assertions panic on failure so the
//! body reads like an ordinary Rust test:
//!
//! ```ignore
//! use robot_test::{idea_test, App};
//!
//! #[idea_test]
//! fn increment_updates_count(app: &mut App) {
//!     app.test_id("counter").assert_text("Counter: 0");
//!     app.test_id("inc").click();
//!     app.test_id("inc").click();
//!     app.test_id("counter").assert_text("Counter: 2");
//!     app.signal("count").assert_eq(2);
//! }
//! ```
//!
//! Actions and assertions **auto-wait**, as in Playwright: an action waits
//! for its element to exist and accept it (a disabled control refuses), an
//! assertion retries until it holds, both up to [`App::set_timeout`]
//! ([`DEFAULT_TIMEOUT`]). Elements report their own state — a field's text,
//! a toggle's checked state, disabled, focused — so most assertions need
//! nothing from the app. See `docs/robot.md` for the verbs underneath.
//!
//! Narrow a locator with filters — `app.role("TextInput").with_label("Email")
//! .within(Selector::test_id("login"))` — which reach the app as one query.
//! Per-test setup is a [`Fixture`] the test names as a parameter
//! (`fn t(app: &mut App, user: &SignedIn)`), set up before and torn down
//! after the body. A test that only applies on some platforms declares them
//! (`#[idea_test(platforms = [ios, android])]`) and is reported ignored or
//! filtered out elsewhere, never passed; [`App::platform`] tells a test which
//! platform it is on. Tests can be grouped into named suites
//! (`#[idea_test(suites = [smoke, checkout])]`) that `idealyst test --suite`
//! runs alone and `idealyst test --list-suites` lists.
//!
//! `click` and `tap_native` scroll an element that is out of view into it
//! first, through every scroll view it sits in ([`Locator::scroll_into_view`]),
//! unless the locator says [`Locator::no_scroll`].
//!
//! Because `#[idea_test]` expands to a real `#[test]`, `cargo test` discovers
//! and runs these. But they need a live app + relay, which `cargo test` can't
//! set up: a bare run drives the running app of the suite's **own project**
//! (never another project's), and each test **fails**, naming the project it
//! looked for, when there is none. `idealyst test` is what prepares the
//! environment: it launches the app on the chosen platform (`--web`, `--macos`,
//! `--ios`, `--android`, `--linux`, `--windows`), stands up the relay, points the tests at it via
//! `IDEALYST_ROBOT_BRIDGE`, and runs the very same `cargo test`. One suite,
//! every platform — the relay makes them all reachable as the same bridge.
//!
//! Set `IDEALYST_ROBOT_TRACE=<dir>` to see where a test's time goes: every
//! bridge call, poll and hold is written to a file per test ([`trace`]).

mod app;
mod camera;
mod clock;
mod device;
mod multi;
mod file_picker;
mod net;
pub mod browser_control;
mod client;
pub mod fixture;
mod harness;
pub mod parity;
pub mod trace;

pub use app::{
    parse_key, App, AppState, ColorScheme, Component, Cookie, ElementState, FunctionArg, FunctionInfo, LinkOutcome, Locator, NavigatorInfo, Orientation, Platform, ScrollOffset,
    Selector, SignalAssert, Style, TextDecoration, Viewport, DEFAULT_TIMEOUT, LOAD_URL_TIMEOUT, LONG_PRESS,
};
pub use client::{
    default_apps_dir, default_apps_dirs, discover, discover_all, discover_project, is_transient, CallError,
    RobotClient, DEFAULT_IO_TIMEOUT, WINE_APPS_DIR_NAME,
};
pub use parity::{capture_native, diff as diff_native, report as report_parity, Capture, Mismatch, Tolerance};

pub use camera::Camera;
pub use clock::Clock;
pub use device::{not_applicable, DeviceClass, Form, Input, RESULTS_ENV, __not_applicable};
pub use multi::RelayApp;
pub use file_picker::FilePicker;
pub use net::{HeldRequest, Net, NetRule};
pub use fixture::Fixture;
#[doc(hidden)]
pub use fixture::__with_fixture;

// The attribute macro that turns a function into a `#[test]`, and its
// deprecated former name.
pub use robot_test_macros::{idea_test, robot_test};
/// For building robot-function and verb arguments: `json!({ "value": 5 })`.
pub use serde_json::{json, Value};

// Called by the `#[idea_test]` expansion — public for the macro, hidden from
// the authoring surface.
#[doc(hidden)]
#[allow(deprecated)]
pub use harness::{__acquire, __acquire_on, __robot_test_is_now_idea_test, Acquire, AppGuard};
/// How `idealyst test` reads which platforms and suites a test declared.
pub use harness::{display_name, platform_marker, platforms_of_test, suite_marker, suites_of_test};
