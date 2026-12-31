//! `idealyst test` — prepare the environment for the project's Rust E2E tests
//! and run them on any platform.
//!
//! The tests are ordinary `#[idea_test]` functions (in `tests/robot.rs` by
//! default) that drive the app over the Robot bridge. `cargo test` can run them
//! directly, but only `idealyst test` sets up what they need: it builds the
//! test target, runs the `--before` hooks, launches the app on the chosen
//! platform (`--web`/`--macos`/`--ios`/`--android`/`--linux`/`--windows`) from
//! a fresh build (`IDEALYST_DEV_NO_RESUME`) and marked as test-driven
//! (`IDEALYST_TEST_DRIVER`, so an in-app self-test stands down), stands up the
//! relay, waits for the app to come up, then runs the suite with
//! `IDEALYST_ROBOT_BRIDGE` pointed at it — once per requested size, device or
//! simulator — and finally the `--after` hooks. Without that prep the tests
//! skip; with it they run for real. The run fails if any size fails.
//! A `#[idea_test(platforms = …)]` test runs only where the app reports a
//! platform it names ([`select_tests`]); elsewhere it is filtered out or
//! stays ignored, never passed. `--suite smoke,checkout` runs only the tests
//! of those `#[idea_test(suites = …)]` suites; `--list-suites` builds the
//! test target, prints its suites and their tests, and exits.
//!
//! # Workers
//!
//! `--gpu` builds a native wrapper and connects to its bridge directly.
//! It shares the worker queue and reporting with the web runner.
//!
//! `--workers N` (web) runs the suite on N copies of the app at once: the
//! app builds once, each worker has its own port, relay, page and (for a
//! full-stack project) server, and every test runs in its own process on
//! whichever worker is free — see [`workers`]. Each worker's environment is
//! the run's with `{worker}` replaced by its number (also
//! `IDEALYST_TEST_WORKER`), and the `--before`/`--after` hooks run once per
//! worker.
//!
//! # Device matrix
//!
//! A project that declares `[package.metadata.idealyst.test.devices]`
//! (class → platform → device, see [`matrix`]) is run across it: every
//! class on every platform this machine can run, narrowed by `--devices`
//! and `--platforms` (or the platform flags). The plan is printed before
//! anything builds; a class × platform this machine can't run is a `SKIP`
//! row with the reason (not built for it, wrong host, not installed, wrong
//! architecture), never dropped. A missing simulator or AVD is made from
//! what's installed before its row runs, and a device the run booted is
//! shut down after it ([`provision`]; `--no-create`, `--keep-devices`).
//! `--plan` prints the plan and exits. Each run
//! tells the suite its class (`IDEALYST_TEST_CLASS`) and where to record
//! tests that don't apply to its device (`robot_test::RESULTS_ENV`); those
//! are listed under the run as `n/a` with why. The one-off device flags
//! replace the matrix for a run.
//!
//! # The panel, rounds and stopping
//!
//! A run is decided once ([`Prepared`]) and made of rounds ([`run_round`]):
//! build the suite, `--before`, the jobs, `--after`. A plain run is one.
//! `--interactive` shows rounds in `dev_tui::test_run`'s panel
//! ([`interactive`]) and runs one more for each rerun asked for, of the
//! picked tests alone ([`rounds`]). Every child's output is then captured.
//! Ctrl-C, SIGTERM or quitting the panel mid-run stops the run ([`stop`]):
//! it unwinds, tearing down what it started, and exits 130.

/// A progress line on stderr: `[test] …`, or `[test ios] …` from a
/// `--jobs` worker, whose lines interleave with the other platforms'. A
/// `Log` event, so whatever else reads the run's events has it too.
macro_rules! note {
    ($($arg:tt)*) => {
        dev_events::global().log($crate::cmd::test::note_tag(), format!($($arg)*))
    };
}

mod browser;
mod engines;
mod gpu;
mod matrix;
mod ports;
mod provision;
mod report;
mod interactive;
mod rotation;
mod rounds;
mod stop;
mod suite_output;
pub(crate) mod workers;

use anyhow::{Context, Result};
use browser::{device_preset, Emulation, HeadlessBrowser};
use matrix::ProjectTest;
use ports::free_port;
use report::Report;
use stop::{Stop, STOPPED};
use clap::Parser;
use dev_events::sessions::{self, SessionEntry};
use dev_tui::test_run::Pick;
use dev_events::test_run::{CaseOutcome, CaseSkip, PlannedCase, TestColumn, TestEvent, TestStage, WorkerState};
use robot_test::{default_apps_dirs, discover_all, RobotClient};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

#[derive(Parser, Debug, Clone)]
pub struct Args {
    /// Project directory.
    #[arg(default_value = ".")]
    pub dir: PathBuf,
    /// Cargo test target to run (the file `tests/<name>.rs` of the suite's
    /// package). Default: `[package.metadata.idealyst.test] test`, else
    /// `robot` (`parity` for `--parity`).
    #[arg(long)]
    pub test: Option<String>,
    /// The workspace package whose test target is the suite, when it isn't
    /// the app's own — a crate holding only the robot tests, so the suite
    /// doesn't build the app's library for the host. Default:
    /// `[package.metadata.idealyst.test] package`, else the app.
    #[arg(long, value_name = "PACKAGE")]
    pub test_package: Option<String>,
    /// Only run tests whose name contains this filter (passed to the test binary).
    #[arg(long, value_name = "FILTER")]
    pub filter: Option<String>,
    /// Only run the tests of these suites (`#[idea_test(suites = …)]`) — a
    /// comma list or repeated; a test in any of them runs. Combines with
    /// `--filter` and the platform rules. A name no test declares is an
    /// error, listing the suites there are.
    #[arg(long = "suite", value_name = "NAME", value_delimiter = ',')]
    pub suites: Vec<String>,
    /// Build the test target, print its suites with their tests (and the
    /// tests in none), and exit, launching nothing.
    #[arg(long, conflicts_with_all = ["parity", "plan"])]
    pub list_suites: bool,
    /// Test against web (the default).
    #[arg(long)]
    pub web: bool,
    /// Run the app headlessly on the GPU host (Linux or macOS). Uses web
    /// matrix dimensions without a browser. Phone and tablet use touch.
    /// Only screenshots need an adapter (Mesa lavapipe works on Linux).
    #[arg(long, conflicts_with_all = ["web", "ios", "android", "macos", "linux", "windows", "attach", "parity", "platforms", "simulator", "emulator"])]
    pub gpu: bool,
    /// Test against the macOS app.
    #[arg(long)]
    pub macos: bool,
    /// Test against the iOS simulator.
    #[arg(long)]
    pub ios: bool,
    /// Test against the Android emulator.
    #[arg(long)]
    pub android: bool,
    /// Test against the Linux (GTK) app — on a Linux host.
    #[arg(long)]
    pub linux: bool,
    /// Test against the Windows app — on a Windows host, or on a remote
    /// Windows machine via `IDEALYST_WINDOWS_REMOTE` (see docs/windows.md).
    #[arg(long)]
    pub windows: bool,
    /// Attach to an already-running app (started with `idealyst dev`) instead of
    /// launching one.
    #[arg(long)]
    pub attach: bool,
    /// Port the test session's web server binds — on a full-stack project,
    /// the project's own server, which every platform's app talks to (it is
    /// the `IDEALYST_SERVER_URL` native apps get). Passed to `idealyst dev
    /// --port` on every platform. Default: a free port picked per run below
    /// the OS's ephemeral range, so no listener bound to port 0 can take it
    /// before the session binds it; never
    /// `[package.metadata.idealyst.app].server_port` — that one belongs to
    /// the developer's own `idealyst dev`, and a suite pointed at it would
    /// read and reset the developer's data. Tests and hooks see it as
    /// `IDEALYST_TEST_PORT`.
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,
    /// Run a cross-platform **render-parity** check across these platforms
    /// (comma list, e.g. `web,macos`). Launches each app, then runs the parity
    /// test target with `IDEALYST_<PLATFORM>_BRIDGE` pointed at each — the test
    /// captures every element's platform-native render state and diffs them.
    /// Defaults the test target to `parity` (override with `--test`). `--port`
    /// goes to the first platform; the others get free ports.
    #[arg(long, value_name = "PLATFORMS", value_delimiter = ',')]
    pub parity: Vec<String>,
    /// Viewport size(s) `WxH` to run the suite at — a comma list or repeated
    /// (`--viewport 390x844,820x1180,1440x900`) runs the whole suite once per
    /// size. Web builds and launches once and resizes the page between sizes
    /// (exactly: a DevTools metrics override, so 390 px is 390 px even though
    /// headless Chrome's window can't go below 500); desktop apps
    /// (`--macos`/`--linux`/`--windows`) relaunch at each size via
    /// `IDEALYST_WINDOW_SIZE`. iOS and Android take the device's own screen
    /// (pick devices with `--simulator`). Tests see the run's size as
    /// `IDEALYST_TEST_VIEWPORT`. Default `1280x800` when no `--device` is given.
    /// A test can also resize mid-run with robot-test's `set_viewport`: on web
    /// the runner resizes the page in place, keeping the run's pixel ratio,
    /// touch and user agent.
    #[arg(long, value_name = "WxH", value_delimiter = ',')]
    pub viewport: Vec<String>,
    /// Web only: emulate a named device in the headless browser — its
    /// viewport, device pixel ratio, touch input and user agent (comma list
    /// or repeated; one suite run per device, after the `--viewport` sizes).
    /// Presets: iphone-se, iphone-14, iphone-14-pro-max, iphone-15, pixel-7,
    /// galaxy-s23, ipad-mini, ipad-air, ipad-pro-12. Tests see the name as
    /// `IDEALYST_TEST_DEVICE`.
    #[arg(long, value_name = "NAME", value_delimiter = ',')]
    pub device: Vec<String>,
    /// Web only: emulate a phone at each `--viewport` size — mobile layout
    /// viewport, touch input, a 3x pixel ratio and a phone user agent.
    #[arg(long)]
    pub mobile: bool,
    /// `--ios` only: the simulator(s) to run on, by name or UDID (as
    /// `idealyst dev --simulator` takes them). A comma list or repeated flag
    /// runs the suite once per simulator, one after the other: launch, run,
    /// stop, next. Tests see the name as `IDEALYST_TEST_DEVICE`.
    #[arg(long, value_name = "NAME|UDID", value_delimiter = ',')]
    pub simulator: Vec<String>,
    /// `--android` only: the device(s) to run on, by AVD name or adb serial
    /// (as `idealyst dev --emulator` takes them). A comma list or repeated
    /// flag runs the suite once per device, one after the other. Tests see
    /// the name as `IDEALYST_TEST_DEVICE`.
    #[arg(long, value_name = "AVD|SERIAL", value_delimiter = ',')]
    pub emulator: Vec<String>,
    /// The `idealyst dev --isolated` key the test session runs under, so it
    /// runs beside the developer's own `idealyst dev` of the project instead
    /// of sharing (or being refused by) its build dirs, log, lock and relay
    /// files. Default `test`, a stable key so the session's build cache is
    /// warm from the second run on. One session runs per key: while a live
    /// session holds the key (another `idealyst test` of the project, or an
    /// `idealyst dev --isolated <KEY>`), the run is refused before anything
    /// builds. `auto` takes the first free key of `test`, `test-2`,
    /// `test-3`, … — for runs in parallel (a CI matrix, several agents);
    /// each key keeps its own build cache. Not available for `--web` on a
    /// project without a server (that shape stages into the project's own
    /// `pkg/`), which runs unisolated unless this flag is given explicitly.
    #[arg(long, value_name = "KEY", conflicts_with = "no_isolated")]
    pub isolated: Option<String>,
    /// Run the test session unisolated: in the project's own target dirs and
    /// `.idealyst/`, like a plain `idealyst dev`.
    #[arg(long)]
    pub no_isolated: bool,
    /// Device classes from the project's matrix
    /// (`[package.metadata.idealyst.test.devices]`) to run, comma list or
    /// repeated (`--devices phone,tablet`). Default: every class. See
    /// "Device matrix" in the module docs.
    #[arg(long, value_name = "CLASS", value_delimiter = ',')]
    pub devices: Vec<String>,
    /// Platforms to run the matrix on, comma list (`--platforms ios,web`);
    /// the `--web` / `--ios` / … flags add to it. Default: every platform
    /// the matrix names, each run only where this machine can.
    #[arg(long, value_name = "PLATFORMS", value_delimiter = ',')]
    pub platforms: Vec<String>,
    /// Print the device matrix's plan (what runs here, and why the rest
    /// can't) and exit, building nothing.
    #[arg(long)]
    pub plan: bool,
    /// Don't create a matrix simulator or AVD that doesn't exist yet;
    /// report it as a skip instead.
    #[arg(long)]
    pub no_create: bool,
    /// Leave the simulators and emulators this run booted running after
    /// their rows (default: shut down what the run started).
    #[arg(long)]
    pub keep_devices: bool,
    /// Write a JUnit XML report of the whole run to this file: a suite per
    /// run (class × platform, or size), a case per test. A test that didn't
    /// apply to the run's device, and a run this machine couldn't make, are
    /// `skipped` with the reason.
    #[arg(long, value_name = "PATH")]
    pub junit: Option<PathBuf>,
    /// Write each step of the run (the plan, every test starting and ending,
    /// stages, the exit code) to this file as JSON lines: `dev-events`
    /// objects with `"type": "test"`, and the lines the run prints as `log`
    /// and `output` objects. The run then captures its children's output:
    /// each test's goes to a file in a log folder, named in its events and
    /// kept when the run fails. Ignored by `--plan`, `--list-suites` and
    /// `--parity`.
    #[arg(long, value_name = "PATH")]
    pub events_file: Option<PathBuf>,
    /// Watch the run in an interactive panel: every test in every column, the
    /// workers, a failed test's log, filters, and `r` to rerun what failed.
    /// It stays open when the run ends, until `q`. `IDEALYST_TEST_UI=panel`
    /// or `plain` overrides this flag either way; a run whose stdin and stdout
    /// aren't both terminals, or with `TERM=dumb`, stays plain and says so.
    /// `NO_COLOR` draws it without colour.
    #[arg(long, conflicts_with_all = ["parity", "plan", "list_suites"])]
    pub interactive: bool,
    /// How many platforms of the device matrix run at once (default 1).
    /// Native rows on one platform run in sequence. Web sizes can overlap
    /// with `--workers`. Each platform gets its own port and isolation key
    /// (`test-<platform>`), and its suites' output goes to a log file the
    /// run names instead of the terminal. Builds and emulators are heavy:
    /// raise it only on a machine with room.
    #[arg(long, value_name = "N", default_value_t = 1)]
    pub jobs: usize,
    /// `KEY=VALUE` set for the app (passed as `idealyst dev --app-env`, which
    /// delivers it on every platform), the dev session (so a full-stack
    /// project's server inherits it), the tests, and the `--before`/`--after`
    /// hooks. Repeatable.
    #[arg(long = "env", value_name = "KEY=VALUE")]
    pub env: Vec<String>,
    /// Shell command run in the project directory before the app is
    /// launched — start a database, seed fixtures. Must exit: a service it
    /// starts has to detach (`docker compose up -d`). A non-zero exit fails
    /// the run before anything launches. Repeatable; run in order.
    #[arg(long, value_name = "CMD")]
    pub before: Vec<String>,
    /// Shell command run in the project directory after the suite, whether
    /// it passed or not — tear down what `--before` started. A non-zero exit
    /// fails the run. Repeatable; run in order.
    #[arg(long, value_name = "CMD")]
    pub after: Vec<String>,
    /// Web or --gpu: run the suite on N copies of the app at once, each test on
    /// whichever copy is free. Matrix sizes run concurrently in the same
    /// pool, with results grouped by size in one report. The app
    /// builds once. A GPU worker owns a headless app with a direct Robot
    /// bridge. A web worker gets its own port, robot relay, page and
    /// (full-stack) server. On Chromium the workers share one headless
    /// browser, each page in a browser context of its own (its own
    /// cookies, storage and renderer). Tests and hooks see the worker's number,
    /// from 0, as `IDEALYST_TEST_WORKER`, and `{worker}` in an `--env`
    /// value becomes it (`--env DATABASE_URL=postgres://…/app_{worker}`
    /// gives each worker's server its own database). The `--before` /
    /// `--after` hooks run once per worker. Each test runs in its own
    /// process, so tests must not share state through the test binary.
    #[arg(long, value_name = "N", default_value_t = 1)]
    pub workers: usize,
    /// Web: build the app as a plain `idealyst dev` does (hot-patch tier,
    /// line-table debug info, the `name` section) instead of the lean test
    /// build (`idealyst dev --lean`). The lean build is the default because
    /// every test loads the app, and with `--workers` each browser context
    /// fetches and compiles the wasm again; pass this for readable browser
    /// stack frames, or on a web-only project to reuse the warm build dir
    /// of the developer's own unisolated `idealyst dev`.
    #[arg(long)]
    pub dev_build: bool,

    /// Build the app optimized for running the suite: the project's
    /// dependencies at `opt-level = 3` (compiled once) and its own crates
    /// at LEVEL (0–3, default 1), for the web wasm and a full-stack
    /// project's server (`idealyst dev --optimized`). Debug assertions and
    /// overflow checks stay on as in the dev build. Costs a longer first
    /// build and a little more per edit; buys CPU per test, so more
    /// `--workers` pay off on one machine. `--optimized` or
    /// `--optimized=2`; `[package.metadata.idealyst.test] optimized = true`
    /// (or a level) makes it the project's default. See "Optimized test
    /// builds" in docs/robot.md for where the builds live.
    #[arg(
        long,
        value_name = "LEVEL",
        num_args = 0..=1,
        default_missing_value = "1",
        require_equals = true,
        value_parser = clap::value_parser!(u8).range(0..=3)
    )]
    pub optimized: Option<u8>,
}

/// Parse a `WxH` viewport string into `(width, height)`.
fn parse_viewport(s: &str) -> Result<(u32, u32)> {
    let (w, h) = s
        .split_once(['x', 'X'])
        .with_context(|| format!("--viewport must be WxH (e.g. 1280x800), got {s:?}"))?;
    Ok((
        w.trim().parse().with_context(|| format!("--viewport width in {s:?}"))?,
        h.trim().parse().with_context(|| format!("--viewport height in {s:?}"))?,
    ))
}

/// The viewport when none is asked for.
const DEFAULT_VIEWPORT: (u32, u32) = (1280, 800);

/// Parse `--env KEY=VALUE` pairs.
fn parse_env(pairs: &[String]) -> Result<Vec<(String, String)>> {
    pairs
        .iter()
        .map(|p| {
            let (k, v) = p
                .split_once('=')
                .with_context(|| format!("--env must be KEY=VALUE, got {p:?}"))?;
            anyhow::ensure!(!k.trim().is_empty(), "--env {p:?} has an empty key");
            Ok((k.trim().to_string(), v.to_string()))
        })
        .collect()
}

/// Kill `c` and, on unix, its whole process group — so what `idealyst dev`
/// started (cargo, an emulator install, the SSH session that keeps a remote
/// Windows app and its registration alive) or a browser's helper processes go
/// with it. Killing only the `dev` process left that SSH session running, and
/// the next run found its stale registration and drove the wrong app.
fn kill_tree(c: &mut Child) {
    #[cfg(unix)]
    unsafe {
        // Children are spawned as process-group leaders (`own_group`).
        libc::killpg(c.id() as libc::pid_t, libc::SIGTERM);
    }
    let _ = c.kill();
    let _ = c.wait();
    stop::global().forget(c.id());
}

/// Outlives Kill so every child releases its lease before we check its
/// marker. Reuse one wrapper across a job's viewport launches.
#[derive(Default)]
struct TestBuilds(Vec<(PathBuf, u32)>);

impl TestBuilds {
    fn launch(&mut self, cmd: &mut Command, dir: &Path, key: Option<&str>) -> Result<Child> {
        let keep = build_ios::retention::Session::keep_build();
        if keep {
            cmd.arg("--keep-build");
        }
        stop::global().isolate(cmd);
        let child = own_group(cmd).spawn().context("spawning `idealyst dev`")?;
        stop::global().hold(child.id());
        if !keep {
            if let (Ok(source), Ok(app)) = (crate::framework_source::resolve(dir), build_ios::parse_manifest(dir)) {
                let root = build_ios::isolated_target(source.cargo_target_dir(dir), key);
                self.0.push((root.join("idealyst").join(app.name), child.id()));
            }
        }
        Ok(child)
    }
}

impl Drop for TestBuilds {
    fn drop(&mut self) {
        for (app, pid) in &self.0 {
            build_ios::retention::reap_test(app, &[*pid]);
        }
    }
}

/// Kills its child processes (dev sessions) on drop, see [`kill_tree`].
struct Kill(Vec<Child>);
impl Drop for Kill {
    fn drop(&mut self) {
        for c in &mut self.0 {
            kill_tree(c);
        }
    }
}

/// Spawn `cmd` as the leader of a new process group, so [`kill_tree`] can
/// stop everything it starts.
fn own_group(cmd: &mut Command) -> &mut Command {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

/// One run of the suite: the app at one size, on one device.
#[derive(Debug, Clone, PartialEq)]
struct Size {
    /// The run's number among the plan's ([`number_columns`]).
    column: u32,
    /// How the summary names this run.
    label: String,
    /// `IDEALYST_TEST_VIEWPORT`; `None` on iOS/Android, where the device decides.
    viewport: Option<(u32, u32)>,
    /// `IDEALYST_TEST_DEVICE`: the `--device` preset, `--simulator` or `--emulator`.
    device: Option<String>,
    /// Web: what the page is told about its screen.
    emulation: Option<Emulation>,
    /// The matrix class this run is (`IDEALYST_TEST_CLASS`).
    class: Option<String>,
    /// Web: the engine the page runs in (`IDEALYST_TEST_ENGINE`).
    engine: engines::Engine,
    /// A rerun: the only tests of this column to run.
    picked: Option<Vec<String>>,
}

/// One app launch, and the suite runs made against it.
#[derive(Debug, Clone, PartialEq)]
struct Launch {
    /// `idealyst dev --simulator` (iOS) / `--emulator` (Android).
    target_device: Option<String>,
    /// `IDEALYST_WINDOW_SIZE` for the native window.
    window: (u32, u32),
    sizes: Vec<Size>,
}

/// Turn the size/device/simulator flags into launches. Web launches once and
/// switches sizes in the browser; a desktop app launches once per size (its
/// window size is a launch setting); iOS / Android launch once per
/// simulator / emulator.
fn plan_launches(args: &Args, platform: &str) -> Result<Vec<Launch>> {
    let viewports = args
        .viewport
        .iter()
        .map(|v| parse_viewport(v))
        .collect::<Result<Vec<_>>>()?;
    let devices = args
        .device
        .iter()
        .map(|d| device_preset(d))
        .collect::<Result<Vec<_>>>()?;
    if platform != "web" {
        anyhow::ensure!(
            devices.is_empty() && !args.mobile,
            "--device / --mobile emulate a phone in the headless browser, so they need --web \
             (on iOS pick a simulator with --simulator)"
        );
    }
    if platform != "ios" {
        anyhow::ensure!(args.simulator.is_empty(), "--simulator picks an iOS simulator, so it needs --ios");
    }
    if platform != "android" {
        anyhow::ensure!(args.emulator.is_empty(), "--emulator picks an Android device, so it needs --android");
    }
    let one_launch = |what: &str| -> Result<()> {
        anyhow::ensure!(!args.attach, "--attach drives the one app already running; it can't {what}");
        Ok(())
    };

    let launches = match platform {
        "web" => {
            let mut sizes: Vec<Size> = viewports
                .iter()
                .map(|&(w, h)| {
                    let e = if args.mobile { Emulation::mobile(w, h) } else { Emulation::desktop(w, h) };
                    Size { column: 0, label: e.describe(), viewport: Some((w, h)), device: None, emulation: Some(e), class: None, engine: engines::Engine::Chromium, picked: None }
                })
                .collect();
            sizes.extend(devices.iter().map(|d| {
                let e = d.emulation();
                Size {
                    column: 0,
                    label: format!("{} ({})", d.name, e.describe()),
                    viewport: Some((d.width, d.height)),
                    device: Some(d.name.to_string()),
                    emulation: Some(e),
                    class: None,
                    engine: engines::Engine::Chromium,
                    picked: None,
                }
            }));
            if sizes.is_empty() {
                let (w, h) = DEFAULT_VIEWPORT;
                let e = if args.mobile { Emulation::mobile(w, h) } else { Emulation::desktop(w, h) };
                sizes.push(Size { column: 0, label: e.describe(), viewport: Some((w, h)), device: None, emulation: Some(e), class: None, engine: engines::Engine::Chromium, picked: None });
            }
            if args.attach && (sizes.len() > 1 || !devices.is_empty() || args.mobile) {
                one_launch("resize or emulate a browser it didn't start")?;
            }
            let window = sizes[0].viewport.unwrap_or(DEFAULT_VIEWPORT);
            vec![Launch { target_device: None, window, sizes }]
        }
        "ios" | "android" => {
            anyhow::ensure!(
                viewports.len() <= 1,
                "--{platform} runs at the device's own screen size; to cover several sizes run on \
                 several devices{}",
                if platform == "ios" {
                    " (--simulator \"iPhone 15,iPad Air 11-inch (M2)\")"
                } else {
                    " (--emulator Pixel_8_API_35,Pixel_Tablet_API_35)"
                }
            );
            let window = viewports.first().copied().unwrap_or(DEFAULT_VIEWPORT);
            let picked = if platform == "ios" { &args.simulator } else { &args.emulator };
            let sims: Vec<Option<String>> = if picked.is_empty() {
                vec![None]
            } else {
                if picked.len() > 1 {
                    one_launch("move between devices")?;
                }
                picked.iter().map(|s| Some(s.trim().to_string())).collect()
            };
            sims.into_iter()
                .map(|sim| Launch {
                    window,
                    sizes: vec![Size {
                        column: 0,
                        label: sim.clone().unwrap_or_else(|| platform.to_string()),
                        viewport: None,
                        device: sim.clone(),
                        emulation: None,
                        class: None,
                        engine: engines::Engine::Chromium,
                        picked: None,
                    }],
                    target_device: sim,
                })
                .collect()
        }
        // Desktop: the window size is fixed at launch (`IDEALYST_WINDOW_SIZE`),
        // so each size is its own launch.
        _ => {
            let viewports = if viewports.is_empty() { vec![DEFAULT_VIEWPORT] } else { viewports };
            if viewports.len() > 1 {
                one_launch("relaunch at another window size")?;
            }
            viewports
                .into_iter()
                .map(|(w, h)| Launch {
                    target_device: None,
                    window: (w, h),
                    sizes: vec![Size {
                        column: 0,
                        label: format!("{w}x{h}"),
                        viewport: Some((w, h)),
                        device: None,
                        emulation: None,
                        class: None,
                        engine: engines::Engine::Chromium,
                        picked: None,
                    }],
                })
                .collect()
        }
    };
    Ok(launches)
}

/// The environment one suite run gets, besides `IDEALYST_ROBOT_BRIDGE`: the
/// user's `--env`, then what the run is testing.
fn suite_env(size: &Size, port: u16, user_env: &[(String, String)]) -> Vec<(String, String)> {
    let mut env = user_env.to_vec();
    if let Some((w, h)) = size.viewport {
        env.push(("IDEALYST_TEST_VIEWPORT".into(), format!("{w}x{h}")));
    }
    if let Some(d) = &size.device {
        env.push(("IDEALYST_TEST_DEVICE".into(), d.clone()));
    }
    if let Some(c) = &size.class {
        env.push(("IDEALYST_TEST_CLASS".into(), c.clone()));
    }
    env.push(("IDEALYST_TEST_PORT".into(), port.to_string()));
    env
}

/// What a suite run is told about the runner: its control socket (a web
/// row's browser, a device row's screen), the platform it runs on
/// (`IDEALYST_TEST_PLATFORM`), and on a web row the browser engine. Not the
/// engine on a device row: its control socket is the screen's, and a suite
/// that read `chromium` there took an iOS run for a web one.
fn runner_env(control: Option<SocketAddr>, web: bool, engine: engines::Engine, platform: &str) -> Vec<(String, String)> {
    let mut env = vec![(PLATFORM_ENV.to_string(), platform.to_string())];
    if let Some(control) = control {
        env.push((robot_test::browser_control::ENV.into(), control.to_string()));
    }
    if web {
        env.push((robot_test::browser_control::ENGINE_ENV.into(), engine.name().into()));
    }
    env
}

/// Tell the run's robot relay at `bridge` where the runner's control
/// socket is, on a web row which engine the page runs in, and on a
/// Chromium row the browser and context its page is in (`devtools`:
/// the port and context id, [`engines::Browser::devtools`]), so the relay
/// forwards to it what the app cannot do itself (`robot_relay::runner`):
/// a suite through robot-test and an agent through the MCP then reach the
/// same answerer. Sent before each size's suite, since a size in another
/// engine swaps the browser behind the same socket.
pub(super) fn tell_relay_runner_control(
    bridge: SocketAddr,
    control: SocketAddr,
    engine: Option<engines::Engine>,
    devtools: Option<(u16, String)>,
) -> Result<()> {
    let mut client = RobotClient::connect(bridge).with_context(|| format!("connecting to the relay at {bridge}"))?;
    let mut args = serde_json::json!({ "addr": control.to_string() });
    if let Some(engine) = engine {
        args["engine"] = serde_json::json!(engine.name());
    }
    if let Some((port, context)) = devtools {
        args["devtools"] = serde_json::json!({ "port": port, "context": context });
    }
    client.call("runner_control", args)?;
    Ok(())
}

/// The platform a suite run is on: `web`, `ios`, `android`, `macos`, …
const PLATFORM_ENV: &str = "IDEALYST_TEST_PLATFORM";

/// How one suite run ended.
#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    Passed,
    /// The suite ran and failed, with the test binary's exit code.
    Failed(Option<i32>),
    /// The suite never ran (the app didn't come up, the page didn't load).
    Error(String),
    /// The run was planned but this machine can't make it, and why (a
    /// runtime not installed, the wrong host, an image for another
    /// architecture): from the device matrix's plan.
    Skipped(String),
}

/// One test of a suite run, as libtest logged it (`--logfile`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TestStatus {
    Ok,
    Failed,
    Ignored,
}

/// One suite run: what it ran on, how it ended, each test's result, and the
/// tests that didn't apply to its device (`#[idea_test(form = …)]`), with
/// why.
#[derive(Debug, Clone, PartialEq)]
struct RunResult {
    /// The [`Size::column`] it is the result of.
    column: u32,
    label: String,
    outcome: Outcome,
    tests: Vec<(String, TestStatus)>,
    not_applicable: Vec<(String, String)>,
    /// Where the run's per-call traces went, with `IDEALYST_ROBOT_TRACE`
    /// set ([`trace_dir`]).
    trace: Option<PathBuf>,
    /// The tests this column plans to run, where they could be listed.
    planned: Vec<String>,
    /// Tests that failed and then passed on a rerun ([`rounds::merge`]).
    reran: Vec<String>,
}

impl RunResult {
    fn new(label: impl Into<String>, outcome: Outcome) -> Self {
        Self {
            column: 0,
            label: label.into(),
            outcome,
            tests: Vec::new(),
            not_applicable: Vec::new(),
            trace: None,
            planned: Vec::new(),
            reran: Vec::new(),
        }
    }

    fn at(mut self, column: u32) -> Self {
        self.column = column;
        self
    }
}

/// Where one run's per-call traces go, when `IDEALYST_ROBOT_TRACE=<dir>` is
/// set for `idealyst test`: `<dir>/<run label>`, absolute (the suite runs in
/// its own package's directory, where a relative path would land), so the
/// sizes and platforms of one run don't overwrite each other's files.
fn trace_dir(label: &str) -> Option<PathBuf> {
    trace_dir_in(std::env::var_os(robot_test::trace::TRACE_ENV)?, label)
}

fn trace_dir_in(root: std::ffi::OsString, label: &str) -> Option<PathBuf> {
    if root.is_empty() {
        return None;
    }
    let dir = std::path::absolute(PathBuf::from(root)).ok()?;
    let leaf: String =
        label.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    Some(dir.join(leaf))
}

/// Each traced run's per-test summary, for the tests it ran: a directory
/// used before keeps the files of tests this run didn't, and they are left
/// out.
fn trace_report(results: &[RunResult]) -> String {
    let mut out = String::new();
    for r in results {
        let Some(dir) = &r.trace else { continue };
        let ran: std::collections::HashSet<&str> = r.tests.iter().map(|(n, _)| n.as_str()).collect();
        let rows: Vec<_> =
            robot_test::trace::read_summaries(dir).into_iter().filter(|s| ran.contains(s.test.as_str())).collect();
        if rows.is_empty() {
            continue;
        }
        out.push_str(&format!("\ntrace: {} ({})\n", r.label, dir.display()));
        out.push_str(&robot_test::trace::format_summaries(&rows));
    }
    out
}

/// libtest's `--logfile`: `ok <name>` / `failed <name>` / `ignored <name>`.
fn read_test_log(path: &Path) -> Vec<(String, TestStatus)> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    text.lines()
        .filter_map(|l| {
            let (status, name) = l.split_once(' ')?;
            let status = match status {
                "ok" => TestStatus::Ok,
                "failed" => TestStatus::Failed,
                "ignored" => TestStatus::Ignored,
                _ => return None,
            };
            Some((name.trim().to_string(), status))
        })
        .collect()
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The run as JUnit XML: a `testsuite` per run, a `testcase` per test. A
/// test that didn't apply, and an ignored one, are `skipped`; a run that
/// couldn't be made here is one skipped case with the reason; a run that
/// never got to its tests is one case with an `error`.
fn junit(results: &[RunResult]) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"idealyst test\">\n");
    for r in results {
        let suite = xml_escape(&r.label);
        let mut cases = String::new();
        let (mut failures, mut errors, mut skipped) = (0, 0, 0);
        match &r.outcome {
            Outcome::Skipped(why) => {
                skipped += 1;
                cases.push_str(&format!(
                    "    <testcase name=\"(run)\" classname=\"{suite}\"><skipped message=\"{}\"/></testcase>\n",
                    xml_escape(why)
                ));
            }
            Outcome::Error(e) => {
                errors += 1;
                cases.push_str(&format!(
                    "    <testcase name=\"(run)\" classname=\"{suite}\"><error message=\"{}\"/></testcase>\n",
                    xml_escape(e)
                ));
            }
            Outcome::Passed | Outcome::Failed(_) => {
                for (name, status) in &r.tests {
                    let na = r.not_applicable.iter().find(|(t, _)| name == t || name.starts_with(&format!("{t}::")));
                    let body = match (status, na) {
                        (_, Some((_, why))) => {
                            skipped += 1;
                            format!("<skipped message=\"not applicable: {}\"/>", xml_escape(why))
                        }
                        (TestStatus::Failed, None) => {
                            failures += 1;
                            "<failure message=\"failed\"/>".to_string()
                        }
                        (TestStatus::Ignored, None) => {
                            skipped += 1;
                            "<skipped/>".to_string()
                        }
                        (TestStatus::Ok, None) => String::new(),
                    };
                    cases.push_str(&format!(
                        "    <testcase name=\"{}\" classname=\"{suite}\">{body}</testcase>\n",
                        xml_escape(name)
                    ));
                }
                // The suite failed without naming a test (it crashed): say so.
                if matches!(r.outcome, Outcome::Failed(_)) && failures == 0 {
                    errors += 1;
                    cases.push_str(&format!(
                        "    <testcase name=\"(run)\" classname=\"{suite}\"><error message=\"the suite failed\"/></testcase>\n"
                    ));
                }
            }
        }
        let count = cases.lines().count();
        out.push_str(&format!(
            "  <testsuite name=\"{suite}\" tests=\"{count}\" failures=\"{failures}\" errors=\"{errors}\" skipped=\"{skipped}\">\n{cases}  </testsuite>\n"
        ));
    }
    out.push_str("</testsuites>\n");
    out
}

/// The summary and the process exit code: 0 when every run that ran passed
/// (a skip is reported, not failed); a single run's own failure code; 1
/// otherwise, or when nothing could run at all.
fn summarize(results: &[RunResult]) -> (String, i32) {
    let mut out = String::from("[test] results:\n");
    for r in results {
        let label = &r.label;
        let line = match &r.outcome {
            Outcome::Passed => format!("  PASS   {label}\n"),
            Outcome::Failed(_) => {
                let failed: Vec<&str> =
                    r.tests.iter().filter(|(_, s)| *s == TestStatus::Failed).map(|(n, _)| n.as_str()).collect();
                let mut line = format!("  FAIL   {label}\n");
                for name in failed {
                    line.push_str(&format!("           failed {name}\n"));
                }
                line
            }
            Outcome::Error(e) => format!("  ERROR  {label}: {e}\n"),
            Outcome::Skipped(why) => format!("  SKIP   {label}: {why}\n"),
        };
        out.push_str(&line);
        for test in &r.reran {
            out.push_str(&format!("           reran {test}: passed\n"));
        }
        for (test, why) in &r.not_applicable {
            out.push_str(&format!("           n/a {test}: {why}\n"));
        }
    }
    let ran: Vec<&RunResult> = results.iter().filter(|r| !matches!(r.outcome, Outcome::Skipped(_))).collect();
    let code = match ran.as_slice() {
        [] => {
            out.push_str("  nothing could run on this machine\n");
            1
        }
        _ if ran.iter().all(|r| r.outcome == Outcome::Passed) => 0,
        [r] if matches!(r.outcome, Outcome::Failed(Some(c)) if c != 0) => match r.outcome {
            Outcome::Failed(Some(c)) => c,
            _ => 1,
        },
        _ => 1,
    };
    (out, code)
}

/// The not-applicable tests one suite run recorded in its results file
/// (`robot_test::RESULTS_ENV`).
fn read_not_applicable(path: &Path) -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    text.lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter(|v| v["outcome"] == "na")
        .map(|v| (v["test"].as_str().unwrap_or_default().to_string(), v["reason"].as_str().unwrap_or_default().to_string()))
        .collect()
}

/// A `--before` / `--after` hook: `sh -c CMD` (`cmd /C` on Windows).
fn hook_command(cmd: &str) -> Command {
    #[cfg(windows)]
    let mut c = {
        let mut c = Command::new("cmd");
        c.arg("/C").arg(cmd);
        c
    };
    #[cfg(not(windows))]
    let mut c = {
        let mut c = Command::new("sh");
        c.arg("-c").arg(cmd);
        c
    };
    c.stdin(Stdio::null());
    c
}

/// Run each hook in order; the first non-zero exit fails. With `stop`, a
/// request ends the hook in progress and runs no more.
fn run_hooks(
    report: &Report,
    flag: &str,
    hooks: &[String],
    dir: &Path,
    env: &[(String, String)],
    stop: Option<&Stop>,
) -> Result<()> {
    for hook in hooks {
        if let Some(stop) = stop {
            stop.check()?;
        }
        note!("{flag}: {hook}");
        let mut cmd = hook_command(hook);
        cmd.current_dir(dir).envs(env.iter().map(|(k, v)| (k, v)));
        let status = match stop {
            Some(stop) => report.status_watched(&mut cmd, "hook", stop),
            None => report.status(&mut cmd, "hook"),
        }
        .with_context(|| format!("running {flag} {hook:?}"))?;
        anyhow::ensure!(status.success(), "{flag} {hook:?} failed ({status})");
    }
    Ok(())
}

/// Number the plan's columns, in the order their results come back, and
/// describe each as `run_started` carries it.
fn number_columns(jobs: &mut [Job]) -> Vec<TestColumn> {
    let mut columns = Vec::new();
    for job in jobs {
        match job {
            Job::Skip { label, why, platform, class, column } => {
                *column = columns.len() as u32;
                columns.push(TestColumn {
                    id: *column,
                    label: label.clone(),
                    platform: platform.clone(),
                    class: class.clone(),
                    size: None,
                    device: None,
                    engine: None,
                    skip: Some(why.clone()),
                });
            }
            Job::Run { platform, launches, .. } => {
                for size in launches.iter_mut().flat_map(|l| &mut l.sizes) {
                    size.column = columns.len() as u32;
                    columns.push(TestColumn {
                        id: size.column,
                        label: size.label.clone(),
                        platform: platform.clone(),
                        class: size.class.clone(),
                        size: size.viewport.map(|(w, h)| format!("{w}×{h}")),
                        device: size.device.clone(),
                        engine: matches!(platform.as_str(), "web" | "gpu").then(|| size.engine.name().to_string()),
                        skip: None,
                    });
                }
            }
        }
    }
    columns
}

/// The tests of a column on `platform`, as `column_planned` carries them:
/// what runs, and what is planned as ignored or not applicable. In the test
/// binary's order; tests outside `--filter` and `--suite` are left out.
fn plan_cases(tests: &TestList, platform: &str, filter: Option<&str>, suites: &[String]) -> Vec<PlannedCase> {
    let (planned, elsewhere) = planned_tests(tests, platform, filter, suites);
    let planned: HashSet<&str> = planned.iter().map(|(n, _)| n.as_str()).collect();
    let elsewhere: std::collections::HashMap<&str, &Vec<&'static str>> =
        elsewhere.iter().map(|(n, on)| (n.as_str(), on)).collect();
    tests
        .all
        .iter()
        .filter_map(|name| {
            let skip = if planned.contains(name.as_str()) {
                None
            } else if let Some(on) = elsewhere.get(name.as_str()) {
                Some(CaseSkip::NotApplicable { reason: format!("runs on {}", on.join(", ")) })
            } else {
                // Neither: outside the filter or suites, or `#[ignore]`d by
                // its author.
                let wanted = filter.is_none_or(|f| name.contains(f))
                    && (suites.is_empty()
                        || robot_test::suites_of_test(name).iter().any(|s| suites.iter().any(|w| w == s)));
                if !wanted || !tests.ignored.contains(name) {
                    return None;
                }
                Some(CaseSkip::Ignored { reason: "#[ignore]".into() })
            };
            Some(PlannedCase {
                id: name.clone(),
                name: robot_test::display_name(name).to_string(),
                groups: robot_test::suites_of_test(name).into_iter().map(str::to_string).collect(),
                skip,
            })
        })
        .collect()
}

/// Report `column`'s tests on `platform`. Nothing when the tests couldn't be
/// listed.
fn column_planned(report: &Report, size: &Size, tests: &TestList, platform: &str, args: &Args) {
    let tests = rounds::narrowed(tests, size.picked.as_deref());
    let cases = plan_cases(&tests, platform, args.filter.as_deref(), &args.suites);
    if !tests.all.is_empty() {
        report.emit(TestEvent::ColumnPlanned { column: size.column, cases });
    }
}

/// A round that ended before any column ran: reported, then `e` is the run's
/// error. A capturing run prints it itself, so that its log folder is the
/// last thing it names.
fn failed_round(report: &Report, started: Instant, e: anyhow::Error) -> anyhow::Error {
    report.emit(TestEvent::RunFinished {
        round: report.round(),
        code: 1,
        ms: started.elapsed().as_millis() as u64,
        error: Some(format!("{e:#}")),
    });
    if report.capture() {
        eprintln!("Error: {e:?}");
        report.finish(1);
        build_ios::retention::Session::finish();
        std::process::exit(1);
    }
    e
}

pub fn run(mut args: Args) -> Result<()> {
    let dir = std::fs::canonicalize(&args.dir)
        .with_context(|| format!("cannot resolve project dir {}", args.dir.display()))?;
    let user_env = parse_env(&args.env)?;

    anyhow::ensure!(args.workers >= 1, "--workers is at least 1");
    if !args.parity.is_empty() {
        anyhow::ensure!(args.workers == 1, "--parity compares one app per platform; --workers is for a suite run");
        anyhow::ensure!(
            args.suites.is_empty(),
            "--suite picks `#[idea_test]` tests; a --parity target is plain `#[test]`s (narrow it with --filter)"
        );
        return run_parity(&args, &dir, &user_env);
    }

    // `--plan`, `--list-suites` and `--parity` run no suite to report.
    let reports = !(args.plan || args.list_suites || !args.parity.is_empty());
    let (ui, refused) = if reports {
        let env = std::env::var(interactive::UI_ENV).ok();
        crate::dev_log::resolve_ui(args.interactive, env.as_deref(), interactive::why_not())
    } else {
        (crate::dev_log::Ui::Plain, None)
    };
    if let Some(why) = refused {
        note!("plain output: {why}");
    }
    let panel = ui == crate::dev_log::Ui::Panel;
    let report = if reports { Report::new(args.events_file.as_deref(), panel)? } else { Report::plain() };

    // The device matrix, when the project declares one and no one-off
    // device flag overrides it (see "Device matrix" in the module docs).
    let project = matrix::load(&dir)?;
    // `--optimized` over the manifest's `optimized`.
    args.optimized = args.optimized.or(project.optimized);
    // The suite's test target, checked before anything builds; `--plan`
    // builds nothing and does without one.
    let suite = SuiteTarget::resolve(&report, &args, &project, &dir, "robot")?;
    if !args.plan {
        suite.ensure_exists("write `#[idea_test]` functions there")?;
    }

    if args.list_suites {
        let test_bin = build_test_binary(&report, &suite)?;
        let tests = list_tests(&test_bin, &suite.dir)?;
        print!("{}", describe_suites(&tests));
        return Ok(());
    }

    let one_off = !args.viewport.is_empty()
        || !args.device.is_empty()
        || args.mobile
        || !args.simulator.is_empty()
        || !args.emulator.is_empty()
        || args.attach;
    let flagged: Vec<&str> = [
        (args.web, "web"),
        (args.ios, "ios"),
        (args.android, "android"),
        (args.macos, "macos"),
        (args.linux, "linux"),
        (args.windows, "windows"),
    ]
    .into_iter()
    .filter_map(|(on, p)| on.then_some(p))
    .collect();
    let mut jobs = match (&project.matrix, one_off) {
        _ if args.gpu => {
            let sizes = gpu::sizes(&args, project.matrix.as_ref(), one_off)?;
            for size in &sizes {
                note!("{}", size.label);
            }
            if args.plan { return Ok(()); }
            vec![Job::Run {
                platform: "gpu".into(),
                launches: vec![Launch { target_device: None, window: sizes[0].viewport.unwrap(), sizes }],
                create: None, device: None,
            }]
        }
        (Some(m), false) => {
            let mut platforms: Vec<String> =
                args.platforms.iter().map(|p| normalize_platform(p)).collect::<Result<_>>()?;
            platforms.extend(flagged.iter().map(|p| p.to_string()));
            let filter = matrix::Filter { classes: args.devices.clone(), platforms, no_create: args.no_create };
            let rows = matrix::plan(m, project.targets.as_deref(), &filter, &matrix::ThisHost)?;
            anyhow::ensure!(!rows.is_empty(), "the device matrix names nothing for the classes and platforms asked for");
            report.line(matrix::describe(&rows));
            if args.plan {
                return Ok(());
            }
            merge_web(rows.iter().map(|row| job_for_row(&args, row)).collect::<Result<Vec<_>>>()?)
        }
        _ => {
            anyhow::ensure!(
                args.devices.is_empty() && args.platforms.is_empty(),
                "--devices / --platforms pick from the project's device matrix{}",
                if project.matrix.is_none() {
                    " ([package.metadata.idealyst.test.devices]), which it doesn't declare"
                } else {
                    ", which one-off device flags (--viewport, --device, --simulator, --emulator, --mobile, \
                     --attach) replace"
                }
            );
            anyhow::ensure!(!args.plan, "--plan prints the device matrix's plan; the project declares no matrix");
            anyhow::ensure!(flagged.len() <= 1, "pick one platform flag (or declare a device matrix to run several)");
            let platform = flagged.first().copied().unwrap_or("web");
            vec![Job::Run {
                platform: platform.to_string(),
                launches: plan_launches(&args, platform)?,
                create: None,
                device: None,
            }]
        }
    };
    if args.workers > 1 && !args.gpu {
        check_workers(&args, &jobs)?;
    }

    // Decided, and checked against the live sessions, before anything
    // builds: a key another session holds is refused here, not after a
    // launch `idealyst dev` would refuse.
    let has_server = project_has_server(&dir);
    anyhow::ensure!(args.jobs >= 1, "--jobs is at least 1");
    let parallel = args.jobs > 1 && jobs.iter().filter(|j| matches!(j, Job::Run { .. })).count() > 1;
    let mut isolated: std::collections::BTreeMap<String, Option<String>> = Default::default();
    for job in &jobs {
        let Job::Run { platform, .. } = job else { continue };
        if args.gpu || isolated.contains_key(platform) {
            continue;
        }
        let key = if args.attach {
            None
        } else {
            let wanted = isolation_key(&args, platform, has_server)?;
            // Platforms running at once need a session key each.
            let per_platform = (parallel).then_some(platform.as_str());
            session_key(wanted.as_deref(), per_platform, &dir, &registered_sessions(), &session_is_live)?
        };
        if let Some(key) = &key {
            note!("{platform} dev session isolated as `{key}` (beside any `idealyst dev` of this project)");
        }
        isolated.insert(platform.clone(), key);
    }
    let port = match args.port {
        Some(p) => p,
        None => free_port()?,
    };
    // Workers 1…: a port each, decided now so their hooks know it.
    let worker_ports: Vec<u16> = (1..args.workers).map(|_| free_port()).collect::<Result<_>>()?;
    let columns = number_columns(&mut jobs);
    let platforms = platform_groups(&jobs).len();
    let title = build_ios::parse_manifest(&dir)
        .map(|m| m.app.name)
        .unwrap_or_else(|_| dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let prepared = Prepared {
        workers: if args.workers > 1 || args.gpu { args.workers } else { args.jobs.min(platforms) } as u32,
        args,
        dir,
        user_env,
        suite,
        jobs,
        columns,
        title,
        isolated,
        port,
        worker_ports,
        parallel,
        created: Mutex::new(Default::default()),
    };
    stop::install()?;

    let code = if panel {
        interactive::run(&prepared, &report)?
    } else {
        let started = Instant::now();
        let round =
            run_round(&prepared, &report, None, None).map_err(|e| failed_round(&report, started, e))?;
        finish_round(&prepared, &report, started, &round.results, round.after, true)
    };
    report.finish(code);
    if code == 0 {
        Ok(())
    } else {
        build_ios::retention::Session::finish();
        std::process::exit(code);
    }
}

/// What is decided once, before the first round: every round runs from it.
struct Prepared {
    args: Args,
    dir: PathBuf,
    user_env: Vec<(String, String)>,
    suite: SuiteTarget,
    jobs: Vec<Job>,
    columns: Vec<TestColumn>,
    title: String,
    /// How many tests run at once.
    workers: u32,
    isolated: std::collections::BTreeMap<String, Option<String>>,
    port: u16,
    worker_ports: Vec<u16>,
    parallel: bool,
    /// The devices made so far, by what asked for them: a rerun uses them.
    created: Mutex<std::collections::HashMap<String, String>>,
}

/// What a round ran.
struct Round {
    results: Vec<RunResult>,
    /// The `--after` hooks' result.
    after: Result<()>,
}

/// One pass of the run: build the suite, run `--before`, run the jobs, run
/// `--after`. With `picks`, a rerun of those tests. An error is a round that
/// ran no column.
fn run_round(
    p: &Prepared,
    report: &Report,
    picks: Option<&[Pick]>,
    builds: Option<&Mutex<TestBuilds>>,
) -> Result<Round> {
    let (args, dir, suite) = (&p.args, &p.dir, &p.suite);
    let stop = stop::global();
    let jobs = match picks {
        Some(picks) => rounds::picked_jobs(&p.jobs, picks),
        None => p.jobs.clone(),
    };
    let worker_ports = rounds::worker_ports(&p.worker_ports, report.round())?;
    // Every worker's environment: the user's with `{worker}` filled in,
    // and `IDEALYST_TEST_WORKER` (worker 0 is the whole of a plain run).
    let worker_env = |i: usize| workers::for_worker(&p.user_env, i);
    let hook_env = |i: usize| {
        let mut env = worker_env(i);
        let port = if i == 0 { p.port } else { worker_ports[i - 1] };
        env.push(("IDEALYST_TEST_PORT".into(), port.to_string()));
        env
    };
    let env0 = worker_env(0);
    report.emit(TestEvent::RunStarted {
        round: report.round(),
        runner: "idealyst test".into(),
        title: p.title.clone(),
        workers: p.workers,
        columns: p
            .columns
            .iter()
            .filter(|c| picks.is_none() || column_sizes(&jobs).any(|(_, s)| s.column == c.id))
            .cloned()
            .collect(),
        log_file: report.run_log().map(|p| p.display().to_string()),
    });

    let runs_anything = jobs.iter().any(|j| matches!(j, Job::Run { .. }));
    // Compile the suite before launching anything: a compile error fails fast,
    // and the suite binary is then run directly per size (see
    // `build_test_binary` for why it must not be built after the app).
    let (test_bin, tests) = if runs_anything {
        let build = || -> Result<(PathBuf, TestList)> {
            let stage = report.stage(TestStage::BuildTests, None, None);
            let test_bin = build_test_binary(report, suite)?;
            // The suite's test names, which carry the platforms a
            // `#[idea_test(platforms = …)]` test declared.
            let tests = if args.suites.is_empty() && !args.gpu {
                list_tests(&test_bin, &suite.dir).unwrap_or_else(|e| {
                    note!("could not list the suite's tests ({e:#}); platform-bound tests stay ignored");
                    TestList::default()
                })
            } else {
                // `--suite` selects by name from the list: without it there is
                // nothing to select, so it fails the run.
                let tests = list_tests(&test_bin, &suite.dir).context("listing the tests to pick --suite from")?;
                check_suites(&tests, &args.suites)?;
                tests
            };
            stage.done();
            Ok((test_bin, tests))
        };
        match build() {
            Ok(built) => built,
            Err(_) if stop.requested() => {
                return Ok(Round { results: stopped(report, &jobs), after: Ok(()) });
            }
            Err(e) => return Err(e),
        }
    } else {
        (PathBuf::new(), TestList::default())
    };
    for (platform, size) in column_sizes(&jobs) {
        let on = if args.gpu { gpu::platform(size) } else { platform };
        column_planned(report, size, &tests, on, args);
        for name in rounds::vanished(&tests, size.picked.as_deref()) {
            report.emit(TestEvent::CaseFinished {
                column: size.column,
                case: name.clone(),
                worker: on.to_string(),
                outcome: CaseOutcome::Error { message: "no longer in the suite".into() },
                ms: 0,
            });
        }
    }

    let outcome = (|| -> Result<Vec<RunResult>> {
        if runs_anything && !args.before.is_empty() {
            let stage = report.stage(TestStage::Before, None, None);
            for i in 0..args.workers {
                run_hooks(report, "--before", &args.before, dir, &hook_env(i), Some(stop))?;
            }
            stage.done();
        }
        let shared = JobCtx {
            args,
            dir,
            isolated: &p.isolated,
            user_env: &env0,
            env_template: &p.user_env,
            worker_ports: &worker_ports,
            suite,
            test_bin: &test_bin,
            tests: &tests,
            report,
            builds,
            created: &p.created,
        };
        if args.gpu {
            let Some(Job::Run { launches, .. }) = jobs.first() else { return Ok(Vec::new()) };
            return gpu::run(&shared, &launches[0].sizes, p.port);
        }
        let results = if p.parallel {
            run_parallel(&shared, &jobs, p.port)?
        } else {
            jobs.iter().enumerate().flat_map(|(i, job)| run_job(&shared, job, p.port, i * 100, None)).collect()
        };
        Ok(results)
    })();
    // Teardown runs whatever happened above.
    let after = if runs_anything && !args.after.is_empty() {
        let stage = report.stage(TestStage::After, None, None);
        // Every worker's teardown runs, whichever fails.
        let after = (0..args.workers)
            .map(|i| run_hooks(report, "--after", &args.after, dir, &hook_env(i), None))
            .fold(Ok(()), Result::and);
        if after.is_ok() {
            stage.done();
        }
        after
    } else {
        Ok(())
    };

    let mut results = match outcome {
        Ok(results) => results,
        Err(_) if stop.requested() => stopped(report, &jobs),
        Err(e) => return Err(e),
    };
    for (platform, size) in column_sizes(&jobs) {
        let Some(result) = results.iter_mut().find(|r| r.column == size.column) else { continue };
        let on = if args.gpu { gpu::platform(size) } else { platform };
        result.planned = plan_cases(&tests, on, args.filter.as_deref(), &args.suites)
            .into_iter()
            .filter(|c| c.skip.is_none())
            .map(|c| c.id)
            .collect();
        for name in rounds::vanished(&tests, size.picked.as_deref()) {
            result.tests.push((name.clone(), TestStatus::Failed));
            if result.outcome == Outcome::Passed {
                result.outcome = Outcome::Failed(Some(101));
            }
        }
    }
    Ok(Round { results, after })
}

/// Every size the jobs run, with its platform.
fn column_sizes(jobs: &[Job]) -> impl Iterator<Item = (&str, &Size)> {
    jobs.iter().flat_map(|job| {
        let (platform, launches) = match job {
            Job::Run { platform, launches, .. } => (platform.as_str(), launches.as_slice()),
            Job::Skip { platform, .. } => (platform.as_str(), &[][..]),
        };
        launches.iter().flat_map(|l| &l.sizes).map(move |size| (platform, size))
    })
}

/// The results of jobs a stop ended before they ran.
fn stopped(report: &Report, jobs: &[Job]) -> Vec<RunResult> {
    let mut results = Vec::new();
    for job in jobs {
        match job {
            Job::Skip { label, why, column, .. } => {
                results.push(RunResult::new(label.clone(), Outcome::Skipped(why.clone())).at(*column));
            }
            Job::Run { launches, .. } => results.extend(
                launches
                    .iter()
                    .flat_map(|l| &l.sizes)
                    .map(|s| RunResult::new(s.label.clone(), Outcome::Error(STOPPED.into())).at(s.column)),
            ),
        }
    }
    results.iter().for_each(|r| report.column_finished(r));
    results
}

/// Report a round's end from the run's results so far, and return the exit
/// code they make. `print` writes the summary here; the panel's run prints it
/// once it closes.
fn finish_round(
    p: &Prepared,
    report: &Report,
    started: Instant,
    results: &[RunResult],
    after: Result<()>,
    print: bool,
) -> i32 {
    if let Some(path) = &p.args.junit {
        match std::fs::write(path, junit(results)) {
            Ok(()) => note!("JUnit report: {}", path.display()),
            Err(e) => note!("could not write the JUnit report {}: {e}", path.display()),
        }
    }
    let (summary, mut code) = summarize(results);
    if print {
        let traces = trace_report(results);
        if !traces.is_empty() {
            report.line(traces);
        }
        report.line(format!("\n{summary}"));
    }
    if let Err(e) = after {
        note!("{e:#}");
        if code == 0 {
            code = 1;
        }
    }
    if stop::global().requested() {
        code = stop::EXIT_CODE;
    }
    report.emit(TestEvent::RunFinished {
        round: report.round(),
        code,
        ms: started.elapsed().as_millis() as u64,
        error: None,
    });
    code
}

/// What every job of one run shares.
struct JobCtx<'a> {
    args: &'a Args,
    dir: &'a Path,
    isolated: &'a std::collections::BTreeMap<String, Option<String>>,
    /// Worker 0's environment (the user's `--env`, `{worker}` filled in).
    user_env: &'a [(String, String)],
    /// The user's `--env` as given, `{worker}` and all: each extra worker's
    /// own is made from it.
    env_template: &'a [(String, String)],
    /// The ports of workers 1… (`--workers`).
    worker_ports: &'a [u16],
    /// The suite's test target (its package and name).
    suite: &'a SuiteTarget,
    test_bin: &'a Path,
    tests: &'a TestList,
    report: &'a Report,
    /// Where a job leaves its builds for the run to remove; `None` removes
    /// them when the job ends.
    builds: Option<&'a Mutex<TestBuilds>>,
    /// [`Prepared::created`].
    created: &'a Mutex<std::collections::HashMap<String, String>>,
}

/// `--workers` runs N browser pages of one web app: refuse what it can't
/// mean. A native app is one per device (the device matrix and `--jobs`
/// run several devices); Safari drives one window; `--attach` has one app.
fn check_workers(args: &Args, jobs: &[Job]) -> Result<()> {
    anyhow::ensure!(!args.attach, "--workers launches its own copies of the app; --attach drives one already running");
    for job in jobs {
        let Job::Run { platform, launches, .. } = job else { continue };
        anyhow::ensure!(
            platform == "web",
            "--workers runs several browser pages of a web app; {platform} runs one app per device \
             (run several devices with the device matrix and --jobs)"
        );
        anyhow::ensure!(
            launches.iter().flat_map(|l| &l.sizes).all(|s| s.engine != engines::Engine::Webkit),
            "--workers can't run on webkit: it drives Safari, which has one automation window"
        );
    }
    Ok(())
}

/// Run one job: make its device if the plan said to, run its launches, and
/// stop a device the run booted. `index` numbers its launches' files apart
/// from other jobs'; `suite_log` sends the suites' output to a file (a
/// parallel run) instead of the terminal.
fn run_job(cx: &JobCtx, job: &Job, port: u16, index: usize, suite_log: Option<&Path>) -> Vec<RunResult> {
    let mut results = Vec::new();
    let report = cx.report;
    let (platform, launches, create, device) = match job {
        Job::Skip { label, why, column, .. } => {
            let result = RunResult::new(label.clone(), Outcome::Skipped(why.clone())).at(*column);
            report.column_finished(&result);
            return vec![result];
        }
        Job::Run { platform, launches, create, device } => (platform.as_str(), launches.clone(), create, device.clone()),
    };
    let stop = stop::global();
    if stop.requested() {
        return stopped(report, std::slice::from_ref(job));
    }
    // A device the plan said to make: made now, and the launches pointed
    // at it.
    let (launches, device) = match create {
        None => (launches, device),
        Some(c) => match {
            let asked = format!("{c:?}");
            let made = cx.created.lock().unwrap().get(&asked).cloned();
            match made {
                Some(id) => Ok(id),
                None => {
                    let stage = report.stage(TestStage::CreateDevice, Some(platform), None);
                    provision::create(c).inspect(|id| {
                        cx.created.lock().unwrap().insert(asked, id.clone());
                        stage.done();
                    })
                }
            }
        } {
            Ok(id) => {
                let mut launches = launches;
                for launch in &mut launches {
                    launch.target_device = Some(id.clone());
                    for size in &mut launch.sizes {
                        size.device = Some(id.clone());
                    }
                }
                let device = match c {
                    matrix::Create::Simulator { .. } => provision::Device::Simulator(id),
                    matrix::Create::Avd { .. } => provision::Device::Avd(id),
                };
                (launches, Some(device))
            }
            Err(e) => {
                note!("{e:#}");
                return launches
                    .iter()
                    .flat_map(|l| &l.sizes)
                    .map(|size| {
                        let result = RunResult::new(size.label.clone(), Outcome::Error(format!("{e:#}"))).at(size.column);
                        report.column_finished(&result);
                        result
                    })
                    .collect();
            }
        },
    };
    // Stopped afterwards only if this run is what boots it.
    let was_running = device.as_ref().is_some_and(provision::Device::running);
    let mut builds = TestBuilds::default();
    for (n, launch) in launches.iter().enumerate() {
        let ctx = LaunchCtx {
            args: cx.args,
            dir: cx.dir,
            platform,
            port,
            isolated: cx.isolated.get(platform).and_then(|k| k.as_deref()),
            user_env: cx.user_env,
            env_template: cx.env_template,
            worker_ports: cx.worker_ports,
            suite: cx.suite,
            test_bin: cx.test_bin,
            tests: cx.tests,
            index: index + n,
            suite_log,
            report,
        };
        let before = results.len();
        if let Err(e) = run_launch(&ctx, launch, &mut results, &mut builds) {
            let why = if stop.requested() { STOPPED.to_string() } else { format!("{e:#}") };
            note!("{why}");
            // Every size this launch didn't reach is reported, not dropped.
            for size in &launch.sizes[results.len() - before..] {
                let result = RunResult::new(size.label.clone(), Outcome::Error(why.clone())).at(size.column);
                report.column_finished(&result);
                results.push(result);
            }
        }
    }
    if let Some(device) = &device {
        if !cx.args.keep_devices && !was_running && device.running() {
            device.stop(report);
        }
    }
    if let Some(kept) = cx.builds {
        kept.lock().unwrap().0.append(&mut builds.0);
    }
    results
}

/// The jobs to run, grouped by platform in the order each platform first
/// appears: a group runs on one worker, one device at a time.
fn platform_groups(jobs: &[Job]) -> Vec<(String, Vec<usize>)> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, job) in jobs.iter().enumerate() {
        let Job::Run { platform, .. } = job else { continue };
        match groups.iter_mut().find(|(p, _)| p == platform) {
            Some((_, idx)) => idx.push(i),
            None => groups.push((platform.clone(), vec![i])),
        }
    }
    groups
}

/// `--jobs N`: up to N platforms at once, each platform's jobs in order on
/// one worker, each with its own port and suite log. Results come back in
/// the plan's order.
thread_local! {
    /// The platform a `--jobs` worker thread runs; empty on the main thread.
    static NOTE_PLATFORM: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// What [`note!`] lines start with: `test`, or `test <platform>` on a
/// `--jobs` worker.
pub(crate) fn note_tag() -> String {
    NOTE_PLATFORM.with(|p| match p.borrow().as_str() {
        "" => "test".to_string(),
        platform => format!("test {platform}"),
    })
}

fn run_parallel(cx: &JobCtx, jobs: &[Job], first_port: u16) -> Result<Vec<RunResult>> {
    use std::collections::VecDeque;
    let groups = platform_groups(jobs);
    let mut ports = vec![first_port];
    while ports.len() < groups.len() {
        ports.push(free_port()?);
    }
    let queue: Mutex<VecDeque<((String, Vec<usize>), u16)>> = Mutex::new(groups.into_iter().zip(ports).collect());
    let slots: Mutex<Vec<Option<Vec<RunResult>>>> = Mutex::new(vec![None; jobs.len()]);
    for (i, job) in jobs.iter().enumerate() {
        if let Job::Skip { .. } = job {
            slots.lock().unwrap()[i] = Some(run_job(cx, job, 0, 0, None));
        }
    }
    let workers = cx.args.jobs.min(queue.lock().unwrap().len()).max(1);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let Some(((platform, idx), port)) = queue.lock().unwrap().pop_front() else { return };
                let log = std::env::temp_dir().join(format!("idealyst-test-{platform}-{}-suites.log", std::process::id()));
                let _ = std::fs::remove_file(&log);
                NOTE_PLATFORM.with(|p| *p.borrow_mut() = platform.clone());
                note!("running on port {port}; its suites' output is in {}", log.display());
                for i in idx {
                    let out = run_job(cx, &jobs[i], port, i * 100, Some(&log));
                    slots.lock().unwrap()[i] = Some(out);
                }
            });
        }
    });
    Ok(slots.into_inner().unwrap().into_iter().flatten().flatten().collect())
}

/// One platform's share of a run: its launches, or the reason the matrix
/// plan couldn't make it here.
#[derive(Clone)]
enum Job {
    Run {
        platform: String,
        launches: Vec<Launch>,
        /// A device to make before the launches (they are pointed at it).
        create: Option<matrix::Create>,
        /// The simulator / emulator the row runs on, to stop afterwards if
        /// the run booted it. `None` for a physical device and the desktop
        /// and web platforms.
        device: Option<provision::Device>,
    },
    Skip { label: String, why: String, platform: String, class: Option<String>, column: u32 },
}

/// Group web sizes at the first web row so they share a build and worker pool.
fn merge_web(jobs: Vec<Job>) -> Vec<Job> {
    let mut out: Vec<Job> = Vec::with_capacity(jobs.len());
    let mut web_at: Option<usize> = None;
    for job in jobs {
        match (job, web_at) {
            (Job::Run { platform, launches, .. }, Some(at)) if platform == "web" => {
                if let Job::Run { launches: first, .. } = &mut out[at] {
                    first[0].sizes.extend(launches.into_iter().flat_map(|l| l.sizes));
                }
            }
            (job @ Job::Run { .. }, None) if matches!(&job, Job::Run { platform, .. } if platform == "web") => {
                web_at = Some(out.len());
                out.push(job);
            }
            (job, _) => out.push(job),
        }
    }
    out
}

/// The job for one matrix row: the one-off flags it stands for, through the
/// same launch planning as `--simulator` / `--device` / …, labelled by its
/// class.
fn job_for_row(args: &Args, row: &matrix::Row) -> Result<Job> {
    let target = match &row.plan {
        Ok(t) => t,
        Err(why) => {
            return Ok(Job::Skip {
                label: row.label(),
                why: why.clone(),
                platform: row.platform.clone(),
                class: Some(row.class.clone()),
                column: 0,
            })
        }
    };
    let mut one = args.clone();
    one.viewport = target.viewport.map(|(w, h)| format!("{w}x{h}")).into_iter().collect();
    one.device = target.device.clone().into_iter().collect();
    // A device still to make is planned under its name; the run points the
    // launches at what `create` returns.
    let (simulator, emulator) = match &target.create {
        Some(matrix::Create::Simulator { name, .. }) => (Some(name.clone()), None),
        Some(matrix::Create::Avd { name, .. }) => (None, Some(name.clone())),
        None => (target.simulator.clone(), target.emulator.clone()),
    };
    one.simulator = simulator.clone().into_iter().collect();
    one.emulator = emulator.clone().into_iter().collect();
    one.mobile = false;
    let mut launches = plan_launches(&one, &row.platform)?;
    for launch in &mut launches {
        for size in &mut launch.sizes {
            size.label = row.label();
            size.class = Some(row.class.clone());
            size.engine = target.engine.unwrap_or(engines::Engine::Chromium);
        }
    }
    let device = match (target.create.is_some(), row.platform.as_str()) {
        (true, _) => None,
        (false, "ios") => simulator.map(provision::Device::Simulator),
        // An attached device (`serial:`) is never stopped.
        (false, "android") if !row.spec.trim_start().starts_with("serial:") => emulator.map(provision::Device::Avd),
        _ => None,
    };
    Ok(Job::Run {
        platform: row.platform.clone(),
        launches,
        create: target.create.clone(),
        device,
    })
}

/// What every launch of one run shares.
struct LaunchCtx<'a> {
    args: &'a Args,
    dir: &'a Path,
    platform: &'a str,
    port: u16,
    isolated: Option<&'a str>,
    user_env: &'a [(String, String)],
    env_template: &'a [(String, String)],
    worker_ports: &'a [u16],
    suite: &'a SuiteTarget,
    test_bin: &'a Path,
    tests: &'a TestList,
    index: usize,
    /// Where the suites' output goes, when not the terminal (`--jobs`).
    suite_log: Option<&'a Path>,
    report: &'a Report,
}

/// Launch the app (unless attaching), then run the suite at each of the
/// launch's sizes, appending one result per size to `results`.
fn run_launch(
    ctx: &LaunchCtx,
    launch: &Launch,
    results: &mut Vec<RunResult>,
    builds: &mut TestBuilds,
) -> Result<()> {
    let LaunchCtx {
        args,
        dir,
        platform,
        port,
        isolated,
        user_env,
        env_template,
        worker_ports,
        suite,
        test_bin,
        tests,
        index,
        suite_log,
        report,
    } = *ctx;
    let apps_dirs = registry_dirs()?;
    // Registrations already live before the launch belong to another run
    // (an earlier launch of this one included) or to the app being attached
    // to: when launching, wait for a new one.
    let preexisting: Vec<SocketAddr> = if args.attach { Vec::new() } else { discover_all_in(dir, &apps_dirs) };
    let mut kill = Kill(Vec::new());
    let dev_log: Option<PathBuf> = (!args.attach).then(|| dev_log_path(platform, index));
    // A native session reports when its initial build finished
    // (`wait_for_initial_build`); web serves its page once built instead.
    let dev_events: Option<PathBuf> =
        (!args.attach && platform != "web").then(|| dev_log.as_ref().unwrap().with_extension("events.jsonl"));
    let see_log = |what: &str| match &dev_log {
        Some(log) => format!("{what} — the dev session's output is in {}", log.display()),
        None => what.to_string(),
    };
    // With `--workers` this app is worker 0 of several; else the platform's
    // app is the one worker.
    let pooled = platform == "web" && !args.attach && !worker_ports.is_empty();
    let name = if pooled { workers::worker_name(platform, 0) } else { platform.to_string() };
    let worker = report.worker_scope(name);
    let mut building = (!args.attach).then(|| report.stage(TestStage::BuildApp, Some(platform), dev_log.as_deref()));
    if !args.attach {
        // Launch the app by spawning a `dev` session of THIS binary. Robot is on
        // by default, so the app dials the relay; killing the child tears it down.
        let self_exe = std::env::current_exe().context("locating the idealyst binary")?;
        let on = launch.target_device.as_deref().map(|s| format!(" on {s}")).unwrap_or_default();
        note!("launching {platform} app{on} via `idealyst dev` (port {port})…");
        let mut cmd = dev_command(
            &self_exe,
            &DevOpts {
                platform,
                port,
                window: launch.window,
                target_device: launch.target_device.as_deref(),
                isolated,
                env: user_env,
                lean: !args.dev_build,
                optimized: args.optimized,
            },
        );
        // The session's build + launch output goes to a log file, named when
        // the app doesn't come up — discarding it left "did not become ready"
        // with nothing to go on.
        let log = dev_log.as_ref().expect("set when not attaching");
        let file = std::fs::File::create(log).with_context(|| format!("creating {}", log.display()))?;
        if let Some(events) = &dev_events {
            let _ = std::fs::remove_file(events);
            cmd.arg("--events-file").arg(events);
        }
        cmd.arg(dir).stdout(file.try_clone()?).stderr(file);
        note!("dev session log: {}", log.display());
        kill.0.push(builds.launch(&mut cmd, dir, isolated)?);
    }

    // Wait for the relay registration for this project (a cold build can take a
    // while), then for web open the page headlessly so the app dials.
    note!("waiting for the app to come up…");
    let launched = Launched { platform, child: kill.0.last_mut(), log: dev_log.as_deref(), stop: stop::global() };
    let addr = wait_for_registration(dir, &apps_dirs, &preexisting, launched, Duration::from_secs(300))
        .with_context(|| see_log("the app never registered with the relay"))?;

    // Declared after `kill`, so it is dropped (browser closed) first. Shared
    // with the browser-control thread, which holds it weakly. Holds the
    // browser of the size being run: a size in another engine swaps it.
    let browser: BrowserSlot = Arc::new(Mutex::new(None));
    let mut control: Option<SocketAddr> = None;
    let page_url = format!("http://127.0.0.1:{port}/");
    let web = platform == "web" && !args.attach;
    if web {
        let launched = Launched { platform, child: kill.0.last_mut(), log: dev_log.as_deref(), stop: stop::global() };
        wait_for_session_web_server(port, Duration::from_secs(600), launched)
            .with_context(|| see_log("the app's page was never served"))?;
        if let Some(stage) = building.take() {
            stage.done();
        }
        control = Some(serve_browser_control(Arc::downgrade(&browser))?);
    }
    // A phone or tablet row's screen, which the runner turns where the app
    // can't (`rotation`): an Android display, a multitasking iPad app's
    // simulator. Dropped at the end of the launch, which puts it back.
    // The app's launch clock starts when its build is done: a cold native
    // build can run far past `wait_until_ready`'s budget, which is for
    // launching and dialing in.
    if let Some(events) = &dev_events {
        note!("waiting for the {platform} build…");
        let launched = Launched { platform, child: kill.0.last_mut(), log: dev_log.as_deref(), stop: stop::global() };
        wait_for_initial_build(events, launched).with_context(|| see_log("the app did not build"))?;
        if let Some(stage) = building.take() {
            stage.done();
        }
    }
    let device_screen: Option<Arc<rotation::DeviceScreen>> = match launch.target_device.as_deref() {
        Some(device) if !args.attach => rotation::DeviceScreen::new(platform, device).map(Arc::new),
        _ => None,
    };
    if let Some(screen) = &device_screen {
        control = Some(serve_control(Arc::downgrade(screen), screen_verb)?);
    }
    if web && !worker_ports.is_empty() {
        // The run's one Chromium: every worker's page is a context in it.
        let chromium = browser::ChromiumShare::new(&session_state_dir(dir, isolated));
        let others: Vec<_> = (1..=worker_ports.len())
            .map(|i| report.worker_scope(workers::worker_name(platform, i)))
            .collect();
        let stage = report.stage(TestStage::StartWorkers, Some(platform), None);
        let mut pool = start_workers(dir, isolated, port, addr, user_env, env_template, worker_ports, browser.clone())?;
        stage.done();
        let here = app_platform(addr).unwrap_or_else(|| platform.to_string());
        let (planned, elsewhere) = planned_tests(tests, &here, args.filter.as_deref(), &args.suites);
        for (name, on) in &elsewhere {
            note!("not on {here}: {name} (runs on {})", on.join(", "));
        }
        if here != platform {
            for size in &launch.sizes {
                column_planned(report, size, tests, &here, args);
            }
        }
        let plans: Vec<workers::Planned> = launch
            .sizes
            .iter()
            .map(|size| {
                let tests = rounds::narrowed(tests, size.picked.as_deref());
                planned_tests(&tests, &here, args.filter.as_deref(), &args.suites).0
            })
            .collect();
        let ran = if planned.is_empty() {
            launch
                .sizes
                .iter()
                .map(|size| {
                    RunResult::new(size.label.clone(), Outcome::Skipped(nothing_to_run(args, &here))).at(size.column)
                })
                .collect()
        } else {
            workers::run_matrix(
                report, platform, &mut pool, &launch.sizes, &plans.iter().collect::<Vec<_>>(), test_bin,
                &suite.dir, &index.to_string(), suite_log, stop::global(), |w, size| workers::prepare(w, &chromium, size),
            )
        };
        for result in &ran {
            report.column_finished(result);
        }
        results.extend(ran);
        // Workers 1… first (their servers and browsers), then this
        // launch's own browser and dev session.
        drop(pool);
        browser.lock().unwrap().take();
        drop(others);
        drop(kill);
        drop(worker);
        return Ok(());
    }

    for (n, size) in launch.sizes.iter().enumerate() {
        stop::global().check()?;
        let na_file = std::env::temp_dir().join(format!("idealyst-test-na-{}-{index}-{n}.jsonl", std::process::id()));
        // libtest's per-test results, for the summary and the JUnit report.
        let test_log = std::env::temp_dir().join(format!("idealyst-test-log-{}-{index}-{n}.txt", std::process::id()));
        let _ = std::fs::remove_file(&test_log);
        let trace = trace_dir(&size.label);
        report.worker(worker.name(), WorkerState::Preparing, Some(size.column));
        let ran = (|| -> Result<Outcome> {
            if let (true, Some(e)) = (web, &size.emulation) {
                let mut slot = browser.lock().unwrap();
                if slot.as_ref().map(|b| b.engine()) != Some(size.engine) {
                    *slot = None; // the previous engine's browser closes first
                    if size.engine == engines::Engine::Webkit {
                        note!(
                            "webkit runs as Safari (a real window) and emulates the viewport only: \
                             no touch, user agent or pixel ratio"
                        );
                    }
                    *slot = Some(engines::launch(size.engine, &page_url, &session_state_dir(dir, isolated), None)?);
                }
                let b = slot.as_mut().expect("launched above");
                b.show(e).with_context(|| format!("see {}", b.log().display()))?;
            }
            // Confirm the app is actually answering before we hand the suite the
            // bridge. The relay registers as soon as `dev` hosts it — well before
            // a cold app build finishes, launches, and dials — so give the app a
            // generous budget and reconnect each attempt.
            wait_until_ready(addr, Duration::from_secs(240), stop::global()).with_context(|| see_log("the app did not become ready"))?;
            if starts_upright(platform) {
                turn_upright(addr, device_screen.as_deref());
            }
            note!("running `{}` on {platform} at {}…\n", suite.name, size.label);
            let mut suite_cmd = Command::new(test_bin);
            // Where the suite's not-applicable tests are recorded.
            let _ = std::fs::remove_file(&na_file);
            suite_cmd
                // Where `cargo test` runs a test, and what it sets, for
                // suites that read either at runtime: the suite's package.
                .current_dir(&suite.dir)
                .env("CARGO_MANIFEST_DIR", &suite.dir)
                .envs(suite_env(size, port, user_env))
                .env("IDEALYST_ROBOT_BRIDGE", addr.to_string())
                .env(robot_test::RESULTS_ENV, &na_file);

            // The platform the app itself reports (an attached app may not be
            // the default `--web`); an app too old to say is taken at the flag.
            let here = app_platform(addr).unwrap_or_else(|| platform.to_string());
            suite_cmd.envs(runner_env(control, web, size.engine, &here));
            // An app that self-hosts its bridge (no relay in front) answers
            // `runner_control` as an unknown verb; the run goes on, and only
            // what the app can do itself is reachable.
            if let Some(control) = control {
                let devtools = browser.lock().unwrap().as_ref().and_then(|b| b.devtools());
                if let Err(e) = tell_relay_runner_control(addr, control, web.then_some(size.engine), devtools) {
                    note!("the app's bridge did not take the runner's control socket ({e:#}); set_viewport and set_orientation reach only what the app can do itself");
                }
            }
            if here != platform {
                column_planned(report, size, tests, &here, args);
            }
            report.worker(worker.name(), WorkerState::Ready, Some(size.column));
            let narrowed = rounds::narrowed(tests, size.picked.as_deref());
            let selection = if size.picked.is_some() {
                let (planned, elsewhere) = planned_tests(&narrowed, &here, args.filter.as_deref(), &args.suites);
                exact_selection(planned, elsewhere)
            } else {
                select_tests(tests, &here, args.filter.as_deref(), &args.suites)
            };
            for (name, on) in &selection.elsewhere {
                note!("not on {here}: {name} (runs on {})", on.join(", "));
            }
            let Some(selected) = &selection.args else {
                // A rerun whose tests left the suite has nothing to run either.
                return Ok(match size.picked {
                    Some(_) => Outcome::Passed,
                    None => Outcome::Skipped(nothing_to_run(args, &here)),
                });
            };
            suite_cmd.args(selected);
            // One shared app: tests run serialized against it.
            suite_cmd.args(["--test-threads=1", "--nocapture"]);
            suite_cmd.arg("--logfile").arg(&test_log);
            if let Some(trace) = &trace {
                suite_cmd.env(robot_test::trace::TRACE_ENV, trace);
            }
            let suite_log_file = suite_log
                .map(|log| {
                    std::fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(log)
                        .with_context(|| format!("opening {}", log.display()))
                })
                .transpose()?;
            let status = if report.capture() {
                let cases = plan_cases(&narrowed, &here, args.filter.as_deref(), &args.suites);
                let mut to: Box<dyn std::io::Write + '_> = match suite_log_file {
                    Some(file) => Box::new(file),
                    None => report.stdout(),
                };
                suite_output::SuiteRun {
                    report,
                    column: size.column,
                    worker: worker.name(),
                    listed: (!tests.all.is_empty()).then(|| cases.iter().map(|c| c.id.clone()).collect()),
                    skipped: cases.iter().filter(|c| c.skip.is_some()).map(|c| c.id.clone()).collect(),
                    test_log: &test_log,
                    results_file: &na_file,
                    stop: stop::global(),
                }
                .run(&mut suite_cmd, &mut to)
            } else {
                if let Some(file) = suite_log_file {
                    suite_cmd.stdout(file.try_clone()?).stderr(file);
                }
                suite_cmd.spawn().and_then(|mut child| {
                    let _watched = stop::global().watch(&child);
                    child.wait()
                })
            }
            .with_context(|| format!("running {}", test_bin.display()))?;
            Ok(if status.success() { Outcome::Passed } else { Outcome::Failed(status.code()) })
        })();
        let mut outcome = ran.unwrap_or_else(|e| {
            note!("{}: {e:#}", size.label);
            Outcome::Error(format!("{e:#}"))
        });
        if stop::global().requested() && outcome != Outcome::Passed {
            outcome = Outcome::Error(STOPPED.into());
        }
        let not_applicable = read_not_applicable(&na_file);
        let _ = std::fs::remove_file(&na_file);
        let tests = read_test_log(&test_log);
        let _ = std::fs::remove_file(&test_log);
        let result =
            RunResult { tests, not_applicable, trace, ..RunResult::new(size.label.clone(), outcome).at(size.column) };
        report.column_finished(&result);
        results.push(result);
    }
    browser.lock().unwrap().take();
    drop(kill); // tear down the dev session
    Ok(())
}

/// The browser a web run drives, shared with the control thread.
type BrowserSlot = Arc<Mutex<Option<Box<dyn engines::Browser>>>>;

/// Serve the run's browser control (`robot_test::browser_control`): the
/// robot's `set_viewport` and `set_orientation` on web, which a page cannot
/// do for itself, and, for Firefox and WebKit, the browser verbs the relay
/// answers over DevTools for Chromium (`load_url`, cookies, `open_page`,
/// `screenshot`).
fn serve_browser_control(browser: Weak<Mutex<Option<Box<dyn engines::Browser>>>>) -> Result<SocketAddr> {
    serve_control(browser, |slot, verb, args| match slot.lock().unwrap().as_mut() {
        None => Err("the run's browser isn't open".into()),
        Some(b) => browser_verb(b.as_mut(), verb, args).map_err(|e| format!("{e:#}")),
    })
}

/// Serve a runner control socket (the protocol of
/// `robot_test::browser_control`): each request is answered by `handle`
/// against what `target` points at. On a thread for the run's length; it
/// ends once `target` is dropped.
fn serve_control<T: Send + Sync + 'static>(
    target: Weak<T>,
    handle: impl Fn(&T, &str, &serde_json::Value) -> Result<serde_json::Value, String> + Send + 'static,
) -> Result<SocketAddr> {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").context("binding the runner control socket")?;
    let addr = listener.local_addr()?;
    listener.set_nonblocking(true)?;
    std::thread::spawn(move || loop {
        if target.strong_count() == 0 {
            return;
        }
        let stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            Err(_) => return,
        };
        let _ = stream.set_nonblocking(false);
        let mut line = String::new();
        if BufReader::new(&stream).read_line(&mut line).is_err() {
            continue;
        }
        let result = match robot_test::browser_control::parse_request(line.trim()) {
            None => Err(format!("unknown runner control request {:?}", line.trim())),
            Some((verb, args)) => match target.upgrade() {
                None => Err("the run's device is gone".into()),
                Some(t) => handle(&t, &verb, &args),
            },
        };
        let _ = writeln!(&stream, "{}", robot_test::browser_control::reply_value(result));
    });
    Ok(addr)
}

/// One runner-control request on a phone or tablet row: `set_orientation`
/// turns the device's screen.
fn screen_verb(screen: &rotation::DeviceScreen, verb: &str, args: &serde_json::Value) -> Result<serde_json::Value, String> {
    match verb {
        "set_orientation" => {
            let o = orientation_arg(args).map_err(|e| format!("{e:#}"))?;
            screen.turn(o).map_err(|e| format!("{e:#}"))?;
            Ok(serde_json::json!(true))
        }
        other => Err(format!("`{other}` is a browser request; this row runs on a device")),
    }
}

fn orientation_arg(args: &serde_json::Value) -> Result<robot_test::Orientation> {
    match args["orientation"].as_str() {
        Some("portrait") => Ok(robot_test::Orientation::Portrait),
        Some("landscape") => Ok(robot_test::Orientation::Landscape),
        other => anyhow::bail!("set_orientation needs \"portrait\" or \"landscape\", got {other:?}"),
    }
}

/// One browser-control request against the run's browser.
fn browser_verb(b: &mut dyn engines::Browser, verb: &str, args: &serde_json::Value) -> Result<serde_json::Value> {
    use serde_json::json;
    let dim = |k: &str| args[k].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0);
    Ok(match verb {
        "set_viewport" => {
            let (w, h) = dim("width").zip(dim("height")).context("set_viewport needs a positive width and height")?;
            b.resize(w, h)?;
            json!(true)
        }
        // A page turned: the client sends the swapped size.
        "set_orientation" => {
            orientation_arg(args)?;
            let (w, h) = dim("width").zip(dim("height")).context("set_orientation needs the turned width and height")?;
            b.resize(w, h)?;
            json!(true)
        }
        "load_url" => json!({ "url": b.navigate(args["url"].as_str().context("load_url needs a url")?)? }),
        "set_cookie" => {
            b.set_cookie(args)?;
            json!(true)
        }
        "get_cookies" => b.get_cookies()?,
        "clear_cookies" => {
            b.clear_cookies(args["name"].as_str())?;
            json!(true)
        }
        "open_page" => {
            b.open_page(args["url"].as_str().context("open_page needs a url")?, args["isolated"].as_bool().unwrap_or(true))?;
            json!(true)
        }
        "screenshot" => {
            let png = b.screenshot()?;
            let size = |at: usize| png.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]));
            let dir = std::env::temp_dir().join("idealyst-screenshots");
            std::fs::create_dir_all(&dir)?;
            let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
            let path = dir.join(format!("{}-{millis}.png", b.engine().name()));
            std::fs::write(&path, &png)?;
            json!({ "path": path, "width": size(16), "height": size(20) })
        }
        other => anyhow::bail!("unknown browser control request `{other}`"),
    })
}

/// `idealyst test --parity web,macos`: launch every named platform of the same
/// project, then run the parity test target with each app's bridge address in
/// `IDEALYST_<PLATFORM>_BRIDGE` so the test can capture + diff their
/// platform-native render trees.
fn run_parity(args: &Args, dir: &Path, user_env: &[(String, String)]) -> Result<()> {
    anyhow::ensure!(
        args.parity.len() >= 2,
        "--parity needs at least two platforms to compare (e.g. --parity web,macos)"
    );
    anyhow::ensure!(
        !args.attach,
        "--parity launches its own apps; --attach isn't supported (it can't tell two \
         same-project apps apart by registration alone)"
    );
    anyhow::ensure!(
        args.viewport.len() <= 1
            && args.device.is_empty()
            && !args.mobile
            && args.simulator.is_empty()
            && args.emulator.is_empty(),
        "--parity renders every platform at ONE --viewport; --device, --mobile, --simulator, \
         --emulator and several viewports are for single-platform runs"
    );

    // The parity test lives in its own target by convention: `parity`
    // unless `--test` names another (the manifest's `test` is the robot
    // suite's), in the suite's package.
    let project = matrix::load(dir)?;
    let optimized = args.optimized.or(project.optimized);
    let report = Report::plain();
    let suite = SuiteTarget::resolve(&report, args, &ProjectTest { test: None, ..project }, dir, "parity")?;
    suite.ensure_exists("write a `#[test]` using `robot_test::parity` there")?;
    let test_bin = build_test_binary(&report, &suite)?;

    let viewport = match args.viewport.first() {
        Some(v) => parse_viewport(v)?,
        None => DEFAULT_VIEWPORT,
    };
    let self_exe = std::env::current_exe().context("locating the idealyst binary")?;
    let apps_dirs = registry_dirs()?;
    eprintln!("[parity] viewport pinned to {}x{} on every platform", viewport.0, viewport.1);

    let has_server = project_has_server(dir);
    // Every platform's key, checked before anything launches.
    let registered = registered_sessions();
    let keys = args
        .parity
        .iter()
        .map(|p| {
            let platform = normalize_platform(p)?;
            let wanted = isolation_key(args, &platform, has_server)?;
            session_key(wanted.as_deref(), Some(&platform), dir, &registered, &session_is_live)
        })
        .collect::<Result<Vec<_>>>()?;
    let mut builds = TestBuilds::default();
    let mut kill = Kill(Vec::new());
    let mut browsers: Vec<HeadlessBrowser> = Vec::new();
    // Apps already registered for this project before we launch anything — so a
    // dev session the user left running isn't mistaken for one of ours.
    let mut seen: Vec<SocketAddr> = discover_all_in(dir, &apps_dirs);
    let mut bridges: Vec<(String, SocketAddr)> = Vec::new();

    for (i, platform) in args.parity.iter().enumerate() {
        let platform = normalize_platform(platform)?;
        // Each platform's session runs its own server, so each needs its own
        // port; `--port` goes to the first.
        let port = match (i, args.port) {
            (0, Some(p)) => p,
            _ => free_port()?,
        };
        eprintln!("[parity] launching {platform} app via `idealyst dev` (port {port})…");
        // Every platform's session is its own isolated session (one session
        // per key per project), keyed `<key>-<platform>`.
        let isolated = keys[i].clone();
        let mut cmd = dev_command(
            &self_exe,
            &DevOpts {
                platform: &platform,
                port,
                window: viewport,
                target_device: None,
                isolated: isolated.as_deref(),
                env: user_env,
                lean: !args.dev_build,
                optimized,
            },
        );
        cmd.arg(dir).stdout(Stdio::null()).stderr(Stdio::null());
        kill.0.push(builds.launch(&mut cmd, dir, isolated.as_deref())?);

        // Wait for THIS launch's registration: new since the launch, and
        // written by this launch's `idealyst dev` (see `fresh_registration`).
        // The registration file carries no platform field, so launches are
        // sequential, not concurrent.
        let launched = Launched { platform: &platform, child: kill.0.last_mut(), log: None, stop: stop::global() };
        let addr = wait_for_registration(dir, &apps_dirs, &seen, launched, Duration::from_secs(300))
            .with_context(|| {
                format!(
                    "the {platform} app never registered (build failed? \
                     run `idealyst dev --{platform}` to see)"
                )
            })?;
        seen.push(addr);

        if platform == "web" {
            let launched = Launched { platform: &platform, child: kill.0.last_mut(), log: None, stop: stop::global() };
            wait_for_session_web_server(port, Duration::from_secs(600), launched)?;
            let mut b = HeadlessBrowser::launch(
                &format!("http://127.0.0.1:{port}/"),
                &session_state_dir(dir, isolated.as_deref()),
            )?;
            b.show(&Emulation::desktop(viewport.0, viewport.1))?;
            browsers.push(b);
        }

        wait_until_ready(addr, Duration::from_secs(240), stop::global())
            .with_context(|| format!("the {platform} app did not become ready"))?;
        eprintln!("[parity] {platform} ready at {addr}");
        bridges.push((platform, addr));

        // Absorb EVERY registration now live (not just the one we connected to)
        // into `seen`, so if this launch wrote more than one (a relay + a
        // self-host, say) the extras can't be misattributed to the next
        // platform's launch.
        seen.extend(discover_all_in(dir, &apps_dirs));
    }

    // Run the pre-built parity test with every platform's bridge in the env it
    // reads. Executing the binary rather than re-entering cargo keeps the
    // workspace build out of the picture entirely (see `build_test_binary`).
    eprintln!("\n[parity] running {}…\n", test_bin.display());
    let suite_dir = suite.dir.clone();
    let mut suite = Command::new(&test_bin);
    suite.current_dir(&suite_dir).env("CARGO_MANIFEST_DIR", &suite_dir).envs(user_env.iter().cloned());
    for (platform, addr) in &bridges {
        suite.env(
            format!("IDEALYST_{}_BRIDGE", platform.to_uppercase()),
            addr.to_string(),
        );
    }
    // First platform also fills IDEALYST_ROBOT_BRIDGE so single-app helpers work
    // inside a parity test if it wants them.
    if let Some((_, addr)) = bridges.first() {
        suite.env("IDEALYST_ROBOT_BRIDGE", addr.to_string());
    }
    suite.env(
        "IDEALYST_PARITY_PLATFORMS",
        bridges
            .iter()
            .map(|(p, _)| p.as_str())
            .collect::<Vec<_>>()
            .join(","),
    );
    suite.env("IDEALYST_TEST_VIEWPORT", format!("{}x{}", viewport.0, viewport.1));
    if let Some(filter) = &args.filter {
        suite.arg(filter);
    }
    suite.args(["--test-threads=1", "--nocapture"]);

    let status = suite
        .status()
        .with_context(|| format!("running {}", test_bin.display()))?;
    drop(browsers);
    drop(kill); // tear down every dev session
    drop(builds);
    if status.success() {
        Ok(())
    } else {
        std::process::exit(status.code().unwrap_or(1));
    }
}

/// Whether the project declares a server (`server_bin` / `server_manifest`):
/// the full-stack shape, whose dev web bundle is staged per session. An
/// unreadable manifest counts as no server; `idealyst dev` reports it.
fn project_has_server(dir: &Path) -> bool {
    build_ios::parse_manifest(dir)
        .map(|m| m.app.server_bin.is_some() || m.app.server_manifest.is_some())
        .unwrap_or(false)
}

/// The state directory of the dev session the run launches
/// (`idealyst dev`'s `project_state_dir` as that session computes it):
/// `<project>/.idealyst`, or `.idealyst/isolated/<key>` for an isolated
/// session. The runner's browser keeps its profile here so the session's
/// relay can drive the tab.
fn session_state_dir(dir: &Path, isolated: Option<&str>) -> PathBuf {
    let state = dir.join(".idealyst");
    match isolated {
        Some(key) => state.join("isolated").join(key),
        None => state,
    }
}

/// The key the test session runs `idealyst dev --isolated` under, decided
/// before launching: `--isolated <KEY>`, else `test`, else none with
/// `--no-isolated`. `idealyst dev` refuses `--isolated` for `--web` on a
/// project without a server (that shape stages into the project's own
/// `index.html`/`pkg/`, shared by every session), so the default falls back
/// to unisolated there, and an explicit key is refused up front instead of
/// after a launch.
fn isolation_key(args: &Args, platform: &str, has_server: bool) -> Result<Option<String>> {
    if args.no_isolated {
        return Ok(None);
    }
    let static_web = platform == "web" && !has_server;
    match &args.isolated {
        Some(key) => {
            build_ios::validate_isolation_key(key)?;
            anyhow::ensure!(
                !static_web,
                "--isolated {key} can't run --web on a project without a server: that shape serves \
                 the project's own `index.html` and `pkg/`, which every session shares (drop \
                 --isolated, or give the project a `server_bin`)"
            );
            Ok(Some(key.clone()))
        }
        None if static_web => Ok(None),
        None => Ok(Some(DEFAULT_ISOLATION_KEY.to_string())),
    }
}

/// The `idealyst dev --isolated` key a test session uses by default: stable,
/// so the session's own build cache is warm from the second run on.
const DEFAULT_ISOLATION_KEY: &str = "test";

/// How one test session's `idealyst dev` is launched.
struct DevOpts<'a> {
    platform: &'a str,
    port: u16,
    window: (u32, u32),
    /// iOS simulator / Android device.
    target_device: Option<&'a str>,
    isolated: Option<&'a str>,
    env: &'a [(String, String)],
    /// Web: `--lean`, the test build (see [`dev_command`]).
    lean: bool,
    /// `--optimized=LEVEL` (see [`dev_command`]).
    optimized: Option<u8>,
}

/// The `idealyst dev --local` session a test run launches its app with
/// (the project directory is appended by the caller).
///
/// - `--port`: on EVERY platform. A full-stack project's server binds it and
///   advertises it to native apps as `IDEALYST_SERVER_URL`; left out, that
///   server took `[app].server_port` — the developer's own dev session's
///   port — and the suite drove the developer's server and data.
/// - `--isolated`: the session's build dirs, log, lock and relay files
///   live apart from a developer's session of the same project.
/// - `--simulator` / `--emulator`: the iOS simulator / Android device.
/// - `env`: each pair as `--app-env`, which hands it to the app on every
///   platform, and in the session's own environment, which the project's
///   server inherits.
/// - `IDEALYST_TEST_DRIVER`: the app is externally driven, so an in-app
///   self-test stands down instead of racing the suite for shared state.
/// - `IDEALYST_WINDOW_SIZE`: the native window at the test viewport (the
///   headless browser's page is sized over DevTools instead).
/// - `IDEALYST_DEV_NO_RESUME`: build the sources. A web session otherwise
///   resumes the last session's base and replays its hot patches, and a
///   patch only reaches code the page calls after it lands — so the
///   suite could run code that is not the source on disk.
/// - `--no-watch`: the run tests one snapshot of the tree. Watching, a save
///   by another session in a shared checkout rebuilt and reloaded the app
///   mid-run, and every test until the rebuild landed failed at its first
///   call (the app busy past the relay's timeout). Nothing in the run asks
///   for a rebuild, so the queued saves are never applied.
/// - `--no-headless-client`, on every platform: the run's own pages are the
///   session's only clients. On a host with no display, `idealyst dev`
///   otherwise starts a headless browser of its own on the served page,
///   and it joined worker 0's relay beside the runner's page: the first
///   tests read its 800×600 window and its signed-out session (#3461).
/// - `--lean` (web, unless `--dev-build`): no hot-patch tier, no debug info,
///   no `name` section. Nothing edits the app during a run, and every test
///   loads it: CrewForge's hot-patch dev bundle served 263 MB, half of it
///   the `name` section and most of the rest functions the tier promoted
///   into the table, so the linker could drop none of them. Native
///   platforms build no wasm, so it is not passed there.
/// - `--optimized=LEVEL` (`idealyst test --optimized`), on every platform:
///   the web wasm and a full-stack server build with dependencies at
///   `opt-level = 3` and the project's crates at LEVEL. Native apps build
///   as before.
fn dev_command(self_exe: &Path, o: &DevOpts) -> Command {
    let mut cmd = Command::new(self_exe);
    cmd.arg("dev").arg("--local").arg(format!("--{}", o.platform)).arg("--no-watch");
    cmd.arg("--no-headless-client");
    cmd.args(["--port", &o.port.to_string()]);
    if o.lean && o.platform == "web" {
        cmd.arg("--lean");
    }
    if let Some(level) = o.optimized {
        cmd.arg(format!("--optimized={level}"));
    }
    if let Some(key) = o.isolated {
        cmd.args(["--isolated", key]);
    }
    if let Some(device) = o.target_device {
        let flag = if o.platform == "android" { "--emulator" } else { "--simulator" };
        cmd.args([flag, device]);
    }
    for (k, v) in o.env {
        cmd.arg("--app-env").arg(format!("{k}={v}"));
    }
    cmd.envs(o.env.iter().map(|(k, v)| (k, v)));
    cmd.env("IDEALYST_TEST_DRIVER", "1");
    // The suite drives this app alone: the session's relay marks its
    // registration `under_test`, which discovery skips.
    cmd.env(dev_events::sessions::LAUNCHED_BY_ENV, dev_events::sessions::LAUNCHED_BY_TEST);
    cmd.env("IDEALYST_WINDOW_SIZE", format!("{}x{}", o.window.0, o.window.1));
    cmd.env("IDEALYST_DEV_NO_RESUME", "1");
    cmd
}

/// Compile the test target and return its executable path. cargo's progress
/// and diagnostics stream to the terminal.
///
/// Uses `--no-run --message-format=json` and takes the `executable` from the
/// compiler-artifact line for the wanted test target, which is the only
/// non-guessy way to locate a test binary (the file name carries a metadata
/// hash).
///
/// Built BEFORE any app is launched, and the binary then run directly rather
/// than through `cargo test` — a correctness requirement, not an
/// optimization. A native wrapper build (`--linux`, `--macos`, …) shares the
/// project's `target/` but runs with its OWN workspace and cwd, so it records
/// the framework path crates under ABSOLUTE paths while a workspace build
/// records them RELATIVE. Both unit sets land in the same target dir, and a
/// workspace `cargo test` issued AFTER the wrapper build then mixes them:
///
/// ```text
/// error[E0308]: expected `Element`, found `Element`
/// note: there are multiple different versions of crate `runtime_scene`
/// ```
fn build_test_binary(report: &Report, suite: &SuiteTarget) -> Result<PathBuf> {
    let test_name = &suite.name;
    let what = match &suite.package {
        Some(p) => format!("the `{test_name}` test target of {p}"),
        None => format!("the `{test_name}` test target"),
    };
    note!("building {what}…");
    let mut cmd = Command::new("cargo");
    cmd.current_dir(&suite.dir).arg("test");
    if let Some(package) = &suite.package {
        cmd.args(["-p", package]);
    }
    cmd.args(["--test", test_name, "--no-run", "--message-format=json"]);
    let out = report.output_watched(&mut cmd, "cargo", stop::global()).context("running `cargo test --no-run` (is cargo on PATH?)")?;
    // The compiler's errors are in the JSON, not on stderr: whatever reads
    // the run's events gets them as lines.
    if report.capture() {
        for error in report::compiler_errors(&String::from_utf8_lossy(&out.stdout)) {
            error.lines().for_each(|line| report.child_line("cargo", line));
        }
    }
    anyhow::ensure!(out.status.success(), "building {what} failed (cargo's errors are above)");
    test_executable(&String::from_utf8_lossy(&out.stdout), test_name, &suite.dir.join("Cargo.toml")).ok_or_else(|| {
        anyhow::anyhow!(
            "cargo reported no executable for {what} — is `{}` a test target of that package?",
            suite.file().display()
        )
    })
}

/// The executable cargo's `--message-format=json` reports for the test
/// target `name` of the package at `manifest`. Matched on both: a
/// workspace build can report a same-named test of another package.
fn test_executable(messages: &str, name: &str, manifest: &Path) -> Option<PathBuf> {
    let manifest = std::fs::canonicalize(manifest).unwrap_or_else(|_| manifest.to_path_buf());
    let mut found = None;
    for line in messages.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if v["reason"] != "compiler-artifact" || v["target"]["name"] != name {
            continue;
        }
        let is_test = v["target"]["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == "test"));
        let theirs = v["manifest_path"]
            .as_str()
            .map(|m| std::fs::canonicalize(m).unwrap_or_else(|_| PathBuf::from(m)) == manifest)
            .unwrap_or(false);
        if let (true, true, Some(exe)) = (is_test, theirs, v["executable"].as_str()) {
            found = Some(PathBuf::from(exe));
        }
    }
    found
}

/// The suite's test target: which package holds it, its name, and that
/// package's directory (where `cargo test` runs it, and its
/// `CARGO_MANIFEST_DIR`).
#[derive(Debug, Clone, PartialEq)]
struct SuiteTarget {
    /// `None`: the app's own package.
    package: Option<String>,
    name: String,
    dir: PathBuf,
}

impl SuiteTarget {
    /// From `--test-package` / `--test`, else the app manifest's
    /// `[package.metadata.idealyst.test]` `package` / `test`, else the app
    /// and `default_name`. Another package must be in the app's cargo
    /// workspace; its directory comes from `cargo metadata`.
    fn resolve(
        report: &Report,
        args: &Args,
        project: &ProjectTest,
        app_dir: &Path,
        default_name: &str,
    ) -> Result<SuiteTarget> {
        let name = args.test.clone().or_else(|| project.test.clone()).unwrap_or_else(|| default_name.to_string());
        let Some(package) = args.test_package.clone().or_else(|| project.package.clone()) else {
            return Ok(SuiteTarget { package: None, name, dir: app_dir.to_path_buf() });
        };
        let dir = workspace_package_dir(report, app_dir, &package)?;
        Ok(SuiteTarget { package: Some(package), name, dir })
    }

    fn file(&self) -> PathBuf {
        self.dir.join("tests").join(format!("{}.rs", self.name))
    }

    /// Fail, saying where to write it, when the target's file is missing.
    fn ensure_exists(&self, write: &str) -> Result<()> {
        let file = self.file();
        anyhow::ensure!(
            file.is_file(),
            "no test target at {} — {write} (or pass --test <name>{})",
            file.display(),
            if self.package.is_none() {
                ", or point [package.metadata.idealyst.test] package / --test-package at the crate that holds the suite"
            } else {
                ""
            }
        );
        Ok(())
    }
}

/// The directory of workspace package `name`, as `cargo metadata` run in
/// `app_dir` reports it.
fn workspace_package_dir(report: &Report, app_dir: &Path, name: &str) -> Result<PathBuf> {
    let mut cmd = Command::new("cargo");
    cmd.current_dir(app_dir).args(["metadata", "--format-version", "1", "--no-deps"]);
    let out = report
        .output_watched(&mut cmd, "cargo", stop::global())
        .context("running `cargo metadata` (is cargo on PATH?)")?;
    anyhow::ensure!(out.status.success(), "`cargo metadata` failed in {}", app_dir.display());
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).context("reading `cargo metadata`")?;
    package_dir_in(&meta, name)
}

/// [`workspace_package_dir`] over `cargo metadata`'s JSON.
fn package_dir_in(meta: &serde_json::Value, name: &str) -> Result<PathBuf> {
    let packages = meta["packages"].as_array().map(Vec::as_slice).unwrap_or_default();
    let found = packages.iter().find(|p| p["name"] == name).and_then(|p| p["manifest_path"].as_str());
    match found {
        Some(manifest) => Ok(Path::new(manifest).parent().unwrap_or(Path::new(".")).to_path_buf()),
        None => {
            let names: Vec<&str> = packages.iter().filter_map(|p| p["name"].as_str()).collect();
            anyhow::bail!(
                "the test package `{name}` is not in this workspace (its packages: {})",
                names.join(", ")
            )
        }
    }
}

/// A suite binary's tests, from its own `--list`.
#[derive(Debug, Default, Clone)]
struct TestList {
    /// Every test, ignored ones included.
    all: Vec<String>,
    /// The `#[ignore]`d ones — platform-bound tests among them.
    ignored: HashSet<String>,
}

/// Run the suite binary's `--list` (all tests, then only the ignored).
fn list_tests(test_bin: &Path, dir: &Path) -> Result<TestList> {
    let list = |ignored: bool| -> Result<Vec<String>> {
        let mut cmd = Command::new(test_bin);
        cmd.current_dir(dir).env("CARGO_MANIFEST_DIR", dir).args(["--list", "--format", "terse"]);
        if ignored {
            cmd.arg("--ignored");
        }
        let out = cmd.output().with_context(|| format!("running {} --list", test_bin.display()))?;
        anyhow::ensure!(out.status.success(), "`--list` exited with {}", out.status);
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.strip_suffix(": test"))
            .map(str::to_string)
            .collect())
    };
    Ok(TestList { all: list(false)?, ignored: list(true)?.into_iter().collect() })
}

/// The app's own `get_platform` answer; `None` from an app too old to say.
fn app_platform(addr: SocketAddr) -> Option<String> {
    let mut client = RobotClient::connect(addr).ok()?;
    let v = client.call("get_platform", serde_json::json!({})).ok()?;
    v["platform"].as_str().map(str::to_string)
}

/// The test binary's arguments for one run on `platform`.
#[derive(Debug, PartialEq)]
struct Selection {
    /// libtest arguments (filters), before `--test-threads`; `None` when
    /// `--suite` leaves no test to run here (libtest given no names runs
    /// them all, so the run must not start).
    args: Option<Vec<String>>,
    /// Platform-bound tests (within the filter and suites) that don't run
    /// here, with where they do.
    elsewhere: Vec<(String, Vec<&'static str>)>,
}

/// Which tests run on `platform`. A `#[idea_test(platforms = …)]` test is
/// `#[ignore]`d under a name that says where it runs (see
/// `robot_test::platforms_of_test`); libtest can't un-ignore one test, so
/// when some belong here the run includes ignored tests and names exactly
/// the ones to run, `--exact` — everything else, other platforms' tests and
/// the author's own `#[ignore]`s, is counted "filtered out", never passed.
/// `suites` (from `--suite`) keeps only tests in one of them
/// (`robot_test::suites_of_test`); libtest can't filter by that either, so
/// a suite run always names its tests `--exact`. Otherwise, when no
/// platform-bound test belongs here, the binary runs as it always did:
/// `filter` alone, and the platform-bound tests show as `ignored`, with
/// their reason.
fn select_tests(tests: &TestList, platform: &str, filter: Option<&str>, suites: &[String]) -> Selection {
    let (planned, elsewhere) = planned_tests(tests, platform, filter, suites);
    let bound_here = planned.iter().any(|(_, ignored)| *ignored);
    if !bound_here && suites.is_empty() {
        return Selection { args: Some(filter.map(str::to_string).into_iter().collect()), elsewhere };
    }
    exact_selection(planned, elsewhere)
}

/// The binary's arguments naming exactly `planned`.
fn exact_selection(planned: workers::Planned, elsewhere: Vec<(String, Vec<&'static str>)>) -> Selection {
    let bound_here = planned.iter().any(|(_, ignored)| *ignored);
    if planned.is_empty() {
        return Selection { args: None, elsewhere };
    }
    let mut args = Vec::new();
    if bound_here {
        args.push("--include-ignored".to_string());
    }
    args.push("--exact".to_string());
    args.extend(planned.into_iter().map(|(name, _)| name));
    Selection { args: Some(args), elsewhere }
}

/// The tests a run on `platform` executes, in the binary's order, each with
/// whether it is `#[ignore]`d (a platform-bound test of this platform,
/// which needs `--include-ignored`), and the platform-bound tests within
/// the filter and suites that run elsewhere, with where. The author's own
/// `#[ignore]`s are in neither. [`select_tests`] turns it into one
/// binary's arguments; `--workers` runs it a test at a time.
fn planned_tests(
    tests: &TestList,
    platform: &str,
    filter: Option<&str>,
    suites: &[String],
) -> (workers::Planned, Vec<(String, Vec<&'static str>)>) {
    let in_suites =
        |name: &str| suites.is_empty() || robot_test::suites_of_test(name).iter().any(|s| suites.iter().any(|w| w == s));
    let wanted = |name: &str| filter.is_none_or(|f| name.contains(f)) && in_suites(name);
    let mut planned = Vec::new();
    let mut elsewhere = Vec::new();
    for name in tests.all.iter().filter(|n| wanted(n)) {
        if !tests.ignored.contains(name) {
            planned.push((name.clone(), false));
        } else if let Some(on) = robot_test::platforms_of_test(name) {
            if on.contains(&platform) {
                planned.push((name.clone(), true));
            } else {
                elsewhere.push((name.clone(), on));
            }
        }
    }
    (planned, elsewhere)
}

/// Why a run with `--suite` has nothing to execute on `platform`.
fn nothing_to_run(args: &Args, platform: &str) -> String {
    format!(
        "no test of suite {} runs on {platform}{}",
        args.suites.join(", "),
        args.filter.as_deref().map(|f| format!(" within --filter {f:?}")).unwrap_or_default()
    )
}

/// `--workers`: worker 0 is the launch's own app (its dev session at `port`,
/// its relay at `bridge`, its browser in `browser`); workers 1… are started
/// from the template that session wrote, one per `worker_ports` entry.
#[allow(clippy::too_many_arguments)]
fn start_workers(
    dir: &Path,
    isolated: Option<&str>,
    port: u16,
    bridge: SocketAddr,
    env0: &[(String, String)],
    env_template: &[(String, String)],
    worker_ports: &[u16],
    browser: BrowserSlot,
) -> Result<Vec<workers::Worker>> {
    let state = session_state_dir(dir, isolated);
    let template = workers::WorkerTemplate::read(&state, Duration::from_secs(60), stop::global())?;
    let mut pool = vec![workers::Worker {
        index: 0,
        port,
        bridge,
        env: env0.to_vec(),
        profiles: state.clone(),
        browser,
        control: None,
        _server: None,
        _relay: None,
    }];
    for (i, worker_port) in worker_ports.iter().enumerate() {
        let index = i + 1;
        note!("starting worker {index} on port {worker_port}…");
        pool.push(workers::start_extra(&template, index, *worker_port, workers::for_worker(env_template, index), &state)?);
    }
    Ok(pool)
}

/// Every suite the tests declare, sorted, each with its tests.
fn suites_in(tests: &TestList) -> std::collections::BTreeMap<&str, Vec<&str>> {
    let mut out: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for name in &tests.all {
        for suite in robot_test::suites_of_test(name) {
            out.entry(suite).or_default().push(name);
        }
    }
    out
}

/// `--suite` names must each be a suite some test declares: a typo would
/// otherwise run nothing and pass.
fn check_suites(tests: &TestList, wanted: &[String]) -> Result<()> {
    let known = suites_in(tests);
    let unknown: Vec<&str> = wanted.iter().map(String::as_str).filter(|w| !known.contains_key(w)).collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let there = if known.is_empty() {
        "no test declares a suite (`#[idea_test(suites = [smoke])]`)".to_string()
    } else {
        format!("the suites are {}", known.keys().copied().collect::<Vec<_>>().join(", "))
    };
    anyhow::bail!("no test is in suite {}: {there}", unknown.join(", "))
}

/// What `--list-suites` prints: each suite and its tests, then the tests in
/// no suite.
fn describe_suites(tests: &TestList) -> String {
    let suites = suites_in(tests);
    let mut out = String::new();
    if suites.is_empty() {
        out.push_str("no suites: no test declares one (`#[idea_test(suites = [smoke])]`)\n");
    }
    for (suite, names) in &suites {
        let n = names.len();
        out.push_str(&format!("{suite} ({n} test{})\n", if n == 1 { "" } else { "s" }));
        for name in names {
            out.push_str(&format!("  {name}\n"));
        }
    }
    let loose: Vec<&String> = tests.all.iter().filter(|n| robot_test::suites_of_test(n).is_empty()).collect();
    if !loose.is_empty() && !suites.is_empty() {
        out.push_str(&format!("in no suite ({})\n", loose.len()));
        for name in loose {
            out.push_str(&format!("  {name}\n"));
        }
    }
    out
}

/// Where a test run's `idealyst dev` output goes: the system temp dir, one
/// file per platform, run and launch.
fn dev_log_path(platform: &str, launch: usize) -> PathBuf {
    std::env::temp_dir().join(format!("idealyst-test-{platform}-{}-{launch}.log", std::process::id()))
}

fn normalize_platform(p: &str) -> Result<String> {
    match p.trim().to_lowercase().as_str() {
        "web" => Ok("web".into()),
        "macos" | "mac" => Ok("macos".into()),
        "ios" => Ok("ios".into()),
        "android" => Ok("android".into()),
        // Native desktop targets. `idealyst dev` has taken `--linux` / `--windows`
        // for a while and the launcher below just forwards `--<platform>`, so the
        // only thing that kept a Linux parity run from working was this list.
        "linux" => Ok("linux".into()),
        "windows" | "win" => Ok("windows".into()),
        other => anyhow::bail!(
            "unknown parity platform {other:?} \
             (use web, macos, ios, android, linux, or windows)"
        ),
    }
}

/// The app-registry directories to scan: `~/.idealyst/apps` plus the Wine
/// one, where a `windows` app launched under Wine registers.
fn registry_dirs() -> Result<Vec<PathBuf>> {
    let dirs = default_apps_dirs();
    anyhow::ensure!(!dirs.is_empty(), "no HOME for ~/.idealyst/apps");
    Ok(dirs)
}

/// Every live, project-matching bridge across all registry directories.
fn discover_all_in(project_dir: &Path, apps_dirs: &[PathBuf]) -> Vec<SocketAddr> {
    apps_dirs.iter().flat_map(|d| discover_all(Some(project_dir), d)).collect()
}

/// Whether a row on `platform` starts with its screen upright. A phone or
/// tablet's own default differs by device: an iPad simulator boots in
/// portrait, a `pixel_tablet` emulator in landscape (1280 dp wide, the
/// desktop breakpoint), and a quick-boot snapshot keeps whatever it was
/// saved in. So a `tablet` row would be a different class on each. Turned
/// after launch (by the app where it can, else by the runner), which no
/// boot setting or snapshot overrides; a test that wants landscape turns
/// it there.
fn starts_upright(platform: &str) -> bool {
    matches!(platform, "ios" | "android")
}

/// Turn the screen to portrait before the suite: by the app where it can
/// turn itself (an iPhone), else by the runner (`screen`: an Android
/// display, an iPad simulator). Best-effort: a screen that won't turn runs
/// as it is, and the run says so.
fn turn_upright(addr: SocketAddr, screen: Option<&rotation::DeviceScreen>) {
    use robot_test::Orientation::Portrait;
    let turned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), String> {
        let mut app = robot_test::App::connect(addr).map_err(|e| e.to_string())?;
        if let Err(by_app) = app.try_set_orientation(Portrait) {
            let screen = screen.ok_or(by_app)?;
            screen.turn(Portrait).map_err(|e| format!("{e:#}"))?;
        }
        // The app takes the turned size after the platform's rotation.
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let v = app.viewport();
            if v.width > 0.0 && v.orientation() == Portrait {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(format!("the app still reports {} × {}", v.width, v.height));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }));
    let why = match turned {
        Ok(Ok(())) => return,
        Ok(Err(e)) => e,
        Err(_) => "it never turned (see above)".to_string(),
    };
    note!("could not turn the screen upright before the suite; it runs as the device is: {why}");
}

/// Wait for the launched native session's initial build to finish, read
/// from its `--events-file`. No deadline of its own: the build ends, or
/// the session exits and says why.
fn wait_for_initial_build(events: &Path, mut launched: Launched) -> Result<()> {
    loop {
        launched.stop.check()?;
        let text = std::fs::read_to_string(events).unwrap_or_default();
        match initial_build_outcome(&text, launched.platform) {
            Some(Ok(())) => return Ok(()),
            Some(Err(error)) => anyhow::bail!("the {} build failed: {error}", launched.platform),
            None => {}
        }
        if let Some(child) = launched.child.as_mut() {
            if let Some(status) = child.try_wait().context("waiting on `idealyst dev`")? {
                let log = launched.log.and_then(|p| std::fs::read_to_string(p).ok());
                anyhow::bail!(dev_exit_message(&status.to_string(), log.as_deref(), "its build finished"));
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// How `target`'s first build ended, from a session's JSON-lines events:
/// `None` until its `build_finished` is there.
fn initial_build_outcome(events: &str, target: &str) -> Option<std::result::Result<(), String>> {
    use dev_events::{BuildOutcome, DevEvent, Envelope};
    events.lines().find_map(|line| match serde_json::from_str::<Envelope>(line).ok()?.event {
        DevEvent::BuildFinished { target: t, outcome, .. } if t == target => Some(match outcome {
            BuildOutcome::Failed { error } => Err(error),
            _ => Ok(()),
        }),
        _ => None,
    })
}

/// Poll until the app answers a ping, reconnecting each attempt — the bridge
/// isn't pingable until the app dials the relay, which can be long after the
/// relay (and thus the registration) comes up.
fn wait_until_ready(addr: SocketAddr, timeout: Duration, stop: &Stop) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        stop.check()?;
        if let Ok(mut client) = RobotClient::connect(addr) {
            if client.wait_ready(Duration::from_secs(1)).is_ok() {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            anyhow::bail!("app not ready within {timeout:?}");
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Every live registration for `project_dir` across `apps_dirs`, with the
/// pid that wrote it (the relay's registration carries the `idealyst dev`
/// process's pid; an app that self-hosts its bridge writes its own).
fn live_registrations(project_dir: &Path, apps_dirs: &[PathBuf]) -> Vec<(SocketAddr, Option<u32>, bool)> {
    let want = std::fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let mut out = Vec::new();
    for dir in apps_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(reg) = std::fs::read_to_string(&path)
                .ok()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            else {
                continue;
            };
            let Some(port) = reg["port"].as_u64().and_then(|p| u16::try_from(p).ok()) else { continue };
            let root = reg["project_root"].as_str().unwrap_or_default();
            if std::fs::canonicalize(root).unwrap_or_else(|_| PathBuf::from(root)) != want {
                continue;
            }
            let addr = SocketAddr::from(([127, 0, 0, 1], port));
            if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(400)).is_err() {
                continue; // stale registration
            }
            let pid = reg["pid"].as_u64().and_then(|p| u32::try_from(p).ok());
            out.push((addr, pid, reg["under_test"].as_bool().unwrap_or(false)));
        }
    }
    out
}

/// Which registrations a launch takes as its app's.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Accept {
    /// `--attach`: any live registration of the project, except an app
    /// another `idealyst test` run launched (`under_test`) — attaching to it
    /// would drive that run's app under its suite.
    Any,
    /// Only one written by the launched `idealyst dev` (pid) or a process
    /// it started. Under `--local` (always, for a test session) `idealyst
    /// dev` hosts the relay for web, macOS, iOS and Android, and the relay
    /// registers with the dev process's pid; a Linux app self-hosts its
    /// bridge and registers with its own pid, a descendant of the dev
    /// process.
    Owned(u32),
    /// `--windows`: [`Accept::Owned`] when one is live, else any not
    /// written by another live `idealyst dev`. A Windows app under Wine or
    /// on a remote machine (`IDEALYST_WINDOWS_REMOTE`) registers under a
    /// pid that is no process of this host, so ownership can't be told.
    OwnedOrUnclaimed(u32),
}

impl Accept {
    /// The rule for a launch of `platform` (`owner`: the launched `idealyst
    /// dev`; `None` when attaching).
    fn for_launch(platform: &str, owner: Option<u32>) -> Accept {
        match owner {
            None => Accept::Any,
            Some(pid) if platform == "windows" => Accept::OwnedOrUnclaimed(pid),
            Some(pid) => Accept::Owned(pid),
        }
    }
}

/// The registration of the app just launched: live, for THIS project, not
/// there before the launch (a registration left by an earlier run's
/// still-closing session is live too), and taken under `accept`. There is
/// no "first new one" fallback for a launch whose owner is known: another
/// `idealyst test` of the project whose session started a moment before
/// ours registers AFTER our snapshot of `preexisting`, so it looks new —
/// adopting it drove that run's app with this run's suite while that run
/// drove it too, and then tore it down. Until the owner's registration
/// appears, there is none. `foreign`: the live `idealyst dev` sessions of
/// the project other than ours ([`foreign_dev_pids`]), skipped under
/// [`Accept::OwnedOrUnclaimed`].
fn fresh_registration(
    project_dir: &Path,
    apps_dirs: &[PathBuf],
    preexisting: &[SocketAddr],
    accept: Accept,
    foreign: &[u32],
) -> Option<SocketAddr> {
    let fresh: Vec<(SocketAddr, Option<u32>)> = live_registrations(project_dir, apps_dirs)
        .into_iter()
        .filter(|(addr, _, under_test)| {
            !preexisting.contains(addr) && !(accept == Accept::Any && *under_test)
        })
        .map(|(addr, pid, _)| (addr, pid))
        .collect();
    let owned = |owner: u32| {
        fresh.iter().find(|(_, pid)| pid.is_some_and(|p| p == owner || descends_from(p, owner)))
    };
    let found = match accept {
        Accept::Any => fresh.first(),
        Accept::Owned(owner) => owned(owner),
        Accept::OwnedOrUnclaimed(owner) => owned(owner)
            .or_else(|| fresh.iter().find(|(_, pid)| !pid.is_some_and(|p| foreign.contains(&p)))),
    };
    found.map(|(addr, _)| *addr)
}

/// Whether process `pid` was started, directly or not, by `ancestor`
/// (its parent chain, read with `ps`). False where `ps` isn't available.
fn descends_from(pid: u32, ancestor: u32) -> bool {
    #[cfg(unix)]
    {
        let mut at = pid;
        // A chain deeper than this is not a dev session's app.
        for _ in 0..16 {
            let Some(parent) = Command::new("ps")
                .args(["-o", "ppid=", "-p", &at.to_string()])
                .stderr(Stdio::null())
                .output()
                .ok()
                .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().ok())
            else {
                return false;
            };
            if parent == ancestor {
                return true;
            }
            if parent <= 1 {
                return false;
            }
            at = parent;
        }
        false
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, ancestor);
        false
    }
}

/// The `idealyst dev` a launch spawned, while its registration is awaited.
struct Launched<'a> {
    /// The platform launched ([`Accept::for_launch`]).
    platform: &'a str,
    /// `None` when attaching to an app this run didn't launch.
    child: Option<&'a mut Child>,
    /// Where its output goes, read for the reason it exited.
    log: Option<&'a Path>,
    /// Ends the wait.
    stop: &'a Stop,
}

/// Poll for the launched app's registration ([`fresh_registration`]). A
/// launched `idealyst dev` that exits first — refused because another
/// session holds its key, a build that failed — ends the wait with the
/// reason it gave, rather than waiting out `timeout` for an app that will
/// never come.
fn wait_for_registration(
    project_dir: &Path,
    apps_dirs: &[PathBuf],
    preexisting: &[SocketAddr],
    mut launched: Launched,
    timeout: Duration,
) -> Result<SocketAddr> {
    let owner = launched.child.as_ref().map(|c| c.id());
    let accept = Accept::for_launch(launched.platform, owner);
    let deadline = Instant::now() + timeout;
    loop {
        launched.stop.check()?;
        // Before the registrations: a session that was refused must not
        // leave a window in which another session's registration is read.
        if let Some(child) = launched.child.as_mut() {
            if let Some(status) = child.try_wait().context("waiting on `idealyst dev`")? {
                let log = launched.log.and_then(|p| std::fs::read_to_string(p).ok());
                anyhow::bail!(dev_exit_message(&status.to_string(), log.as_deref(), "its app registered"));
            }
        }
        let foreign = match accept {
            Accept::OwnedOrUnclaimed(owner) => {
                foreign_dev_pids(project_dir, owner, &registered_sessions(), &session_is_live)
            }
            Accept::Any | Accept::Owned(_) => Vec::new(),
        };
        if let Some(addr) = fresh_registration(project_dir, apps_dirs, preexisting, accept, &foreign) {
            return Ok(addr);
        }
        if Instant::now() >= deadline {
            anyhow::bail!("no registration within {timeout:?} (build failed?)");
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Why a launched `idealyst dev` ended `before` the run had what it waited
/// for: the `Error:` line it printed last (its refusal names the session
/// holding the key; a server port another process holds names that
/// process), or just its exit status.
fn dev_exit_message(status: &str, log: Option<&str>, before: &str) -> String {
    let reason = log.and_then(|l| l.lines().rev().find_map(|line| line.strip_prefix("Error: ")));
    match reason {
        Some(reason) => format!("`idealyst dev` exited ({status}) before {before}: {reason}"),
        None => format!("`idealyst dev` exited ({status}) before {before}"),
    }
}

/// [`wait_for_web_server`] for a session this run launched: the wait ends
/// as soon as the session exits, with the reason it gave. A session whose
/// server could not bind its port exits (`idealyst dev` under `idealyst
/// test` treats a held port as fatal); the run used to wait out the whole
/// timeout for a page that was never coming, then blame the wasm build
/// (#3410).
fn wait_for_session_web_server(port: u16, timeout: Duration, mut launched: Launched) -> Result<()> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(child) = launched.child.as_mut() {
            if let Some(status) = child.try_wait().context("waiting on `idealyst dev`")? {
                let log = launched.log.and_then(|p| std::fs::read_to_string(p).ok());
                let before = format!("it served http://127.0.0.1:{port}");
                anyhow::bail!(dev_exit_message(&status.to_string(), log.as_deref(), &before));
            }
        }
        launched.stop.check()?;
        if wait_for_web_server(port, Duration::from_millis(1), launched.stop) {
            return Ok(());
        }
        anyhow::ensure!(
            Instant::now() < deadline,
            "the web dev server never served http://127.0.0.1:{port} — the wasm \
             build probably failed; run `idealyst dev --web` to see it"
        );
    }
}

/// `--isolated auto`: the run takes the first free key of `test`,
/// `test-2`, `test-3`, … ([`session_key`]).
const AUTO_ISOLATION_KEY: &str = "auto";

/// The machine's registered `idealyst dev` sessions, crashed ones
/// included (see [`session_is_live`]).
fn registered_sessions() -> Vec<SessionEntry> {
    sessions::registry_dir()
        .map(|d| sessions::read_all(&d).into_iter().map(|(_, e)| e).collect())
        .unwrap_or_default()
}

/// Whether a registered session is running. A session that crashed left
/// its entry behind; its pid is gone, so its key is free. (Its `dev.lock`
/// went with its process: the OS drops the lock.)
fn session_is_live(pid: u32) -> bool {
    crate::dev_control::pid_is_live(pid)
}

/// The live session of `dir` with isolation key `key` (`None`: the
/// directory's own session), if one holds it. Matched on directory and
/// key before `is_live` runs — the registry keeps every crashed session.
fn key_holder<'a>(
    entries: &'a [SessionEntry],
    dir: &Path,
    key: Option<&str>,
    is_live: &dyn Fn(u32) -> bool,
) -> Option<&'a SessionEntry> {
    entries
        .iter()
        .filter(|e| sessions::in_dir_keyed(std::slice::from_ref(*e), dir, key).is_some())
        .find(|e| is_live(e.pid))
}

/// The pids of the live `idealyst dev` sessions of `dir`, any key, other
/// than `owner`: their relays' registrations are never this launch's
/// ([`Accept::OwnedOrUnclaimed`]).
/// Every session writes its registry entry before it starts its relay, so
/// a registration from one is never seen before its entry.
fn foreign_dev_pids(dir: &Path, owner: u32, entries: &[SessionEntry], is_live: &dyn Fn(u32) -> bool) -> Vec<u32> {
    entries
        .iter()
        .filter(|e| e.pid != owner && sessions::in_dir_keyed(std::slice::from_ref(*e), dir, e.isolated.as_deref()).is_some())
        .filter(|e| is_live(e.pid))
        .map(|e| e.pid)
        .collect()
}

/// The key this run's session takes, from the one [`isolation_key`] chose
/// (`wanted`), suffixed `-<platform>` for a `--parity` launch:
///
/// - [`AUTO_ISOLATION_KEY`]: the first of `test`, `test-2`, … that no live
///   session of `dir` holds;
/// - any other key, or none: itself, unless a live session holds it — then
///   the run is refused, naming that session. `idealyst dev` would refuse
///   the launch anyway; refusing here says why before anything builds.
fn session_key(
    wanted: Option<&str>,
    platform: Option<&str>,
    dir: &Path,
    entries: &[SessionEntry],
    is_live: &dyn Fn(u32) -> bool,
) -> Result<Option<String>> {
    let suffixed = |base: String| match platform {
        Some(p) => format!("{base}-{p}"),
        None => base,
    };
    let key = match wanted {
        Some(AUTO_ISOLATION_KEY) => {
            let free = (1..)
                .map(|n| suffixed(if n == 1 { DEFAULT_ISOLATION_KEY.to_string() } else { format!("{DEFAULT_ISOLATION_KEY}-{n}") }))
                .find(|k| key_holder(entries, dir, Some(k), is_live).is_none())
                .expect("finitely many sessions hold keys");
            return Ok(Some(free));
        }
        Some(k) => Some(suffixed(k.to_string())),
        None => None,
    };
    if let Some(holder) = key_holder(entries, dir, key.as_deref(), is_live) {
        anyhow::bail!(key_held_message(dir, key.as_deref(), holder, unix_now()));
    }
    Ok(key)
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or_default()
}

/// The refusal of a run whose session key `holder` already holds.
fn key_held_message(dir: &Path, key: Option<&str>, holder: &SessionEntry, now: u64) -> String {
    let who = format!(
        "pid {}, started by {} {}, idealyst {}",
        holder.pid,
        crate::dev_control::started_by(&holder.launched_by),
        started_ago(holder.started_at, now),
        holder.cli_version,
    );
    match key {
        Some(key) => format!(
            "an `idealyst dev --isolated {key}` session already runs for {} ({who}) — another \
             `idealyst test` of this project, or a session started with that key. One session runs \
             per key, and this run's app would be launched under the same one. Wait for it to \
             finish, stop it (`kill -INT {}`), or run beside it under a key of its own: \
             `--isolated <key>` (its own build cache; a key's first run builds cold) or \
             `--isolated auto` (the first free `test`, `test-2`, …).",
            dir.display(),
            holder.pid,
        ),
        None => format!(
            "an `idealyst dev` session of {} already runs ({who}), and this run launches the \
             directory's own session (`--no-isolated`, or `--web` on a project without a server, \
             which can't be isolated). Stop it (`kill -INT {}`), drive it instead with \
             `idealyst test --attach`, or run isolated where the project allows it.",
            dir.display(),
            holder.pid,
        ),
    }
}

/// `started_at` (unix seconds) as "12 min ago".
fn started_ago(started_at: u64, now: u64) -> String {
    if started_at == 0 {
        return "at an unknown time".to_string();
    }
    let secs = now.saturating_sub(started_at);
    match secs {
        0..60 => format!("{secs} s ago"),
        60..3600 => format!("{} min ago", secs / 60),
        _ => format!("{} h {} min ago", secs / 3600, secs % 3600 / 60),
    }
}

/// Wait until the web dev server actually SERVES the app, not merely until it
/// has registered with the relay.
///
/// Registration happens as soon as `dev` hosts the relay — before the wasm
/// build finishes. Launching the browser at that moment races the build: on a
/// cold build the page loads with no wasm, never retries, and the app never
/// dials, so the run dies 240s later reporting "the app did not become ready"
/// with a browser log that shows a perfectly healthy start. Warm builds win the
/// race, which is what made this intermittent.
fn wait_for_web_server(port: u16, timeout: Duration, stop: &Stop) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    let addr = format!("127.0.0.1:{port}");
    while std::time::Instant::now() < deadline && !stop.requested() {
        if let Ok(mut stream) = std::net::TcpStream::connect(&addr) {
            use std::io::{Read as _, Write as _};
            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
            let req = format!("GET / HTTP/1.0\r\nHost: {addr}\r\n\r\n");
            if stream.write_all(req.as_bytes()).is_ok() {
                let mut buf = [0u8; 64];
                if let Ok(n) = stream.read(&mut buf) {
                    if n > 0 && String::from_utf8_lossy(&buf[..n]).contains(" 200") {
                        return true;
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

#[cfg(test)]
mod tests {
    /// Every test within the filter is planned, with why the ones that won't
    /// run here won't; the plan's columns are numbered in result order.
    #[test]
    fn a_column_plans_what_runs_and_why_the_rest_does_not() {
        let all = ["adds", "pays::idea_suites_smoke::robot_only_ios", "later", "swipes::robot_only_web"];
        let tests = TestList {
            all: all.iter().map(|n| n.to_string()).collect(),
            ignored: all[1..].iter().map(|n| n.to_string()).collect(),
        };
        let cases = plan_cases(&tests, "web", None, &[]);
        let seen: Vec<_> = cases.iter().map(|c| (c.name.as_str(), c.skip.clone())).collect();
        assert_eq!(
            seen,
            [
                ("adds", None),
                ("pays", Some(CaseSkip::NotApplicable { reason: "runs on ios".into() })),
                ("later", Some(CaseSkip::Ignored { reason: "#[ignore]".into() })),
                ("swipes", None),
            ]
        );
        assert_eq!(cases[1].id, all[1], "the id is the full name");
        assert_eq!(cases[1].groups, ["smoke"]);
        assert_eq!(plan_cases(&tests, "web", Some("add"), &[]).len(), 1);
        assert_eq!(plan_cases(&tests, "web", None, &["smoke".into()]).len(), 1);

        let args = Args::try_parse_from(["test", "--viewport", "390x844,390x844"]).unwrap();
        let mut jobs = vec![
            Job::Skip { label: "phone on ios".into(), why: "no Mac".into(), platform: "ios".into(), class: None, column: 9 },
            Job::Run { platform: "web".into(), launches: plan_launches(&args, "web").unwrap(), create: None, device: None },
        ];
        let columns = number_columns(&mut jobs);
        assert_eq!(columns.iter().map(|c| c.id).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(columns[0].skip.as_deref(), Some("no Mac"));
        assert_eq!(columns[1].label, columns[2].label, "labels can repeat");
        assert_eq!(columns[1].size.as_deref(), Some("390×844"));
        assert_eq!(columns[1].engine.as_deref(), Some("chromium"));
        let Job::Run { launches, .. } = &jobs[1] else { unreachable!() };
        assert_eq!(launches[0].sizes.iter().map(|s| s.column).collect::<Vec<_>>(), [1, 2]);
    }

    /// Phones and tablets start upright, whatever the device boots in;
    /// a desktop window and a web page keep the size the row gave them.
    #[test]
    fn mobile_rows_start_upright() {
        assert!(starts_upright("ios") && starts_upright("android"));
        for p in ["web", "macos", "linux", "windows"] {
            assert!(!starts_upright(p), "{p}");
        }
    }

    /// `--jobs` workers' progress lines interleave on one terminal; each
    /// says its platform, and the main thread's stay plain `[test]`.
    #[test]
    fn a_jobs_worker_s_progress_lines_name_its_platform() {
        assert_eq!(note_tag(), "test");
        let on_worker = std::thread::spawn(|| {
            NOTE_PLATFORM.with(|p| *p.borrow_mut() = "ios".into());
            note_tag()
        })
        .join()
        .unwrap();
        assert_eq!(on_worker, "test ios");
        assert_eq!(note_tag(), "test", "the main thread is untouched");
    }

    use super::*;

    /// REGRESSION (CrewForge): an iOS row serves the device screen's
    /// control socket, and the engine went out with any control socket, so
    /// every iOS suite was told `IDEALYST_TEST_ENGINE=chromium`.
    #[test]
    fn regression_a_device_row_is_not_told_a_browser_engine() {
        let control: SocketAddr = "127.0.0.1:9".parse().unwrap();
        let ios = runner_env(Some(control), false, engines::Engine::Chromium, "ios");
        assert!(!ios.iter().any(|(k, _)| k == robot_test::browser_control::ENGINE_ENV), "{ios:?}");
        assert!(ios.contains(&(PLATFORM_ENV.into(), "ios".into())), "{ios:?}");
        assert!(ios.contains(&(robot_test::browser_control::ENV.into(), control.to_string())));

        let web = runner_env(Some(control), true, engines::Engine::Firefox, "web");
        assert!(web.contains(&(robot_test::browser_control::ENGINE_ENV.into(), "firefox".into())), "{web:?}");
        assert!(web.contains(&(PLATFORM_ENV.into(), "web".into())));
    }

    /// The initial build is read from the session's events: only its own
    /// target's `build_finished` counts, a failure carries its error, and
    /// a half-written last line is no event yet.
    #[test]
    fn the_initial_build_is_read_from_the_session_events() {
        use dev_events::{BuildCause, BuildOutcome, DevEvent, Envelope};
        let line = |event| serde_json::to_string(&Envelope { v: 1, seq: 1, at_ms: 0, event }).unwrap();
        let started = line(DevEvent::BuildStarted { target: "ios".into(), cause: BuildCause::Initial });
        let server = line(DevEvent::BuildFinished {
            target: dev_events::SERVER_TARGET.into(),
            outcome: BuildOutcome::Ready { gen: 1 },
            ms: 1,
        });
        assert_eq!(initial_build_outcome(&format!("{started}\n{server}\n{{\"v\":1,"), "ios"), None);

        let ok = line(DevEvent::BuildFinished { target: "ios".into(), outcome: BuildOutcome::Ready { gen: 1 }, ms: 9 });
        assert_eq!(initial_build_outcome(&format!("{started}\n{ok}\n"), "ios"), Some(Ok(())));

        let failed = line(DevEvent::BuildFinished {
            target: "ios".into(),
            outcome: BuildOutcome::Failed { error: "linker".into() },
            ms: 9,
        });
        assert_eq!(initial_build_outcome(&failed, "ios"), Some(Err("linker".into())));
    }

    /// The runner's browser profile goes where `idealyst dev`'s
    /// `project_state_dir` puts the session's state, isolated or not.
    #[test]
    fn the_session_state_dir_matches_the_dev_sessions() {
        let dir = Path::new("/p");
        assert_eq!(session_state_dir(dir, None), Path::new("/p/.idealyst"));
        assert_eq!(session_state_dir(dir, Some("test-2")), Path::new("/p/.idealyst/isolated/test-2"));
    }

    fn args(argv: &[&str]) -> Args {
        let mut full = vec!["idealyst-test"];
        full.extend_from_slice(argv);
        Args::try_parse_from(full).expect("parses")
    }

    fn argv(cmd: &Command) -> Vec<String> {
        cmd.get_args().filter_map(|a| a.to_str().map(str::to_string)).collect()
    }

    fn opts<'a>(platform: &'a str, port: u16, device: Option<&'a str>, env: &'a [(String, String)]) -> DevOpts<'a> {
        DevOpts { platform, port, window: (1280, 800), target_device: device, isolated: None, env, lean: false, optimized: None }
    }

    /// The suite's web app is built lean (`idealyst dev --lean`) by
    /// default and as `idealyst dev` builds it under `--dev-build`; native
    /// sessions build no wasm and never get the flag.
    #[test]
    fn the_web_test_session_builds_lean_unless_dev_build() {
        let lean = |platform: &'static str| DevOpts { lean: true, ..opts(platform, 8080, None, &[]) };
        assert_eq!(
            argv(&dev_command(Path::new("idealyst"), &lean("web"))),
            ["dev", "--local", "--web", "--no-watch", "--no-headless-client", "--port", "8080", "--lean"]
        );
        for platform in ["ios", "android", "macos", "linux", "windows"] {
            let argv = argv(&dev_command(Path::new("idealyst"), &lean(platform)));
            assert!(!argv.iter().any(|a| a == "--lean"), "{platform}: {argv:?}");
        }
        assert!(!argv(&dev_command(Path::new("idealyst"), &opts("web", 8080, None, &[]))).iter().any(|a| a == "--lean"));

        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: Args,
        }
        assert!(!Cli::try_parse_from(["x"]).unwrap().args.dev_build, "lean is the default");
        assert!(Cli::try_parse_from(["x", "--dev-build"]).unwrap().args.dev_build);
    }

    fn envs(cmd: &Command) -> Vec<(String, String)> {
        cmd.get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.to_string(), v?.to_str()?.to_string())))
            .collect()
    }

    /// A test run builds the sources it tests: the launched dev session must
    /// not resume the last session's base and replay its hot patches — that
    /// ran the suite against a demo overlay that was no longer in the source.
    #[test]
    fn regression_the_test_session_builds_instead_of_resuming_a_patched_base() {
        let cmd = dev_command(Path::new("idealyst"), &opts("web", 8080, None, &[]));
        let envs = envs(&cmd);
        assert!(envs.contains(&("IDEALYST_DEV_NO_RESUME".into(), "1".into())), "{envs:?}");
        assert!(envs.contains(&("IDEALYST_TEST_DRIVER".into(), "1".into())), "{envs:?}");
        assert_eq!(argv(&cmd), ["dev", "--local", "--web", "--no-watch", "--no-headless-client", "--port", "8080"]);
    }

    /// REGRESSION #3461: on a headless Linux host (no `DISPLAY`), the test
    /// session started `idealyst dev`'s own headless browser on the served
    /// page, and it joined worker 0's relay beside the runner's page — the
    /// first tests on worker 0 read an 800×600 window and a signed-out
    /// session. The runner tells the session never to start one, on every
    /// platform, and `idealyst dev` takes that over its display check.
    #[test]
    fn regression_3461_the_test_session_never_starts_its_own_headless_client() {
        // The session's argv as `idealyst dev` parses it (the caller
        // appends the project directory).
        #[derive(Parser)]
        struct DevCli {
            #[command(flatten)]
            args: crate::cmd::dev::Args,
        }
        for platform in ["web", "ios", "android", "macos", "linux", "windows"] {
            let argv = argv(&dev_command(Path::new("idealyst"), &opts(platform, 8080, None, &[])));
            assert!(argv.iter().any(|a| a == "--no-headless-client"), "{platform}: {argv:?}");
            let dev = DevCli::try_parse_from(argv.iter().map(String::as_str).chain(["/p"]))
                .map(|c| c.args)
                .unwrap_or_else(|e| panic!("{platform}: {e}"));
            assert!(dev.no_headless_client, "{platform}");
            // What the session decides with a relay and no display.
            assert!(!crate::headless_client::should_launch(dev.headless_client, dev.no_headless_client, true, false));
        }
    }

    /// #3381: `--optimized` (level 1 bare, `=N` for another) reaches the
    /// session on every platform as `idealyst dev --optimized=N`, which
    /// parses it back; without it nothing is passed. The manifest's
    /// `optimized` is the default a flag overrides (`run`).
    #[test]
    fn the_optimized_build_reaches_the_test_session() {
        assert_eq!(args(&["--web"]).optimized, None);
        assert_eq!(args(&["--web", "--optimized"]).optimized, Some(1));
        assert_eq!(args(&["--web", "--optimized=3"]).optimized, Some(3));
        assert!(Args::try_parse_from(["idealyst-test", "--optimized=4"]).is_err());
        #[derive(Parser)]
        struct DevCli {
            #[command(flatten)]
            args: crate::cmd::dev::Args,
        }
        for platform in ["web", "ios", "android", "macos", "linux", "windows"] {
            let plain = argv(&dev_command(Path::new("idealyst"), &opts(platform, 8080, None, &[])));
            assert!(!plain.iter().any(|a| a.starts_with("--optimized")), "{platform}: {plain:?}");
            let o = DevOpts { optimized: Some(2), ..opts(platform, 8080, None, &[]) };
            let argv = argv(&dev_command(Path::new("idealyst"), &o));
            assert!(argv.iter().any(|a| a == "--optimized=2"), "{platform}: {argv:?}");
            let dev = DevCli::try_parse_from(argv.iter().map(String::as_str).chain(["/p"])).unwrap().args;
            assert_eq!((dev.optimized, dev.dir.as_path()), (Some(2), Path::new("/p")), "{platform}");
        }
    }

    /// CrewForge, shared checkout: another session's saves rebuilt and
    /// reloaded the test's own web app mid-run, and every test until the
    /// rebuild landed timed out at its first call (3 real failures became
    /// 30). The session the run launches does not act on saves, on any
    /// platform.
    #[test]
    fn regression_the_test_session_ignores_saves_made_during_the_run() {
        for platform in ["web", "ios", "android", "macos", "linux", "windows"] {
            let argv = argv(&dev_command(Path::new("idealyst"), &opts(platform, 8080, None, &[])));
            assert!(argv.iter().any(|a| a == "--no-watch"), "{platform}: {argv:?}");
        }
    }

    /// A bare `cargo test` of the suite, run while `idealyst test` had the
    /// app up, discovered that app and drove it beside the suite — on
    /// Android a tap's count was reset before the suite read it. The
    /// session says it is `idealyst test`'s, so its relay marks the
    /// registration `under_test` and discovery leaves it alone.
    #[test]
    fn regression_the_test_session_says_it_is_launched_by_idealyst_test() {
        let envs = envs(&dev_command(Path::new("idealyst"), &opts("android", 8080, None, &[])));
        let want = (dev_events::sessions::LAUNCHED_BY_ENV.to_string(), dev_events::sessions::LAUNCHED_BY_TEST.to_string());
        assert!(envs.contains(&want), "{envs:?}");
    }

    /// `--port` reaches the dev session on every platform. Passed on web
    /// only, a full-stack project's server on iOS/Android/macOS bound
    /// `[app].server_port` — the developer's own dev session's port — and
    /// `IDEALYST_SERVER_URL` pointed the test app at the developer's server
    /// and database, which a suite that resets data then wiped.
    #[test]
    fn regression_native_test_sessions_get_the_test_port_not_the_dev_one() {
        for platform in ["ios", "android", "macos", "linux", "windows"] {
            let cmd = dev_command(Path::new("idealyst"), &opts(platform, 51234, None, &[]));
            let argv = argv(&cmd);
            let at = argv.iter().position(|a| a == "--port").unwrap_or_else(|| panic!("{platform}: {argv:?}"));
            assert_eq!(argv[at + 1], "51234", "{platform}: {argv:?}");
        }
    }

    /// With no `--port`, the run picks a free port rather than inheriting
    /// a configured one.
    #[test]
    fn regression_the_default_test_port_is_free_not_the_configured_dev_port() {
        assert_eq!(args(&["--ios"]).port, None, "no clap default that could be a dev port");
        // Below the ephemeral range (see `ports`).
        let p = free_port().unwrap();
        assert!(p >= 1024 && !ports::ephemeral_ports().contains(&p), "{p}");
    }

    #[test]
    fn the_simulator_and_env_reach_the_dev_session() {
        let env = parse_env(&["DATABASE_URL=postgres://x/test?a=b".into(), "EMPTY=".into()]).unwrap();
        assert_eq!(env[0], ("DATABASE_URL".into(), "postgres://x/test?a=b".into()));
        assert_eq!(env[1], ("EMPTY".into(), "".into()));
        let cmd = dev_command(Path::new("idealyst"), &opts("ios", 9000, Some("iPhone 15"), &env));
        assert_eq!(
            argv(&cmd),
            [
                "dev", "--local", "--ios", "--no-watch", "--no-headless-client", "--port", "9000", "--simulator",
                "iPhone 15",
                "--app-env", "DATABASE_URL=postgres://x/test?a=b", "--app-env", "EMPTY=",
            ]
        );
        assert!(envs(&cmd).contains(&("DATABASE_URL".into(), "postgres://x/test?a=b".into())), "the server inherits it");
        let cmd = dev_command(Path::new("idealyst"), &opts("android", 9000, Some("Pixel_8_API_35"), &[]));
        assert_eq!(
            argv(&cmd),
            ["dev", "--local", "--android", "--no-watch", "--no-headless-client", "--port", "9000", "--emulator", "Pixel_8_API_35"]
        );
        assert!(parse_env(&["NOEQUALS".into()]).is_err());
        assert!(parse_env(&["=v".into()]).is_err());
    }

    /// Web: one launch, one suite run per viewport then per device, each with
    /// its own emulation and the env a test can branch on.
    #[test]
    fn web_runs_once_per_size_in_one_launch() {
        let a = args(&["--web", "--viewport", "390x844,1440x900", "--device", "iphone-14"]);
        let launches = plan_launches(&a, "web").unwrap();
        assert_eq!(launches.len(), 1, "build + launch once");
        let sizes = &launches[0].sizes;
        let labels: Vec<&str> = sizes.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels, ["390x844", "1440x900", "iphone-14 (390x844 @3x, touch)"]);
        assert_eq!(sizes[0].emulation, Some(Emulation::desktop(390, 844)));
        assert!(sizes[2].emulation.as_ref().unwrap().touch);
        assert_eq!(launches[0].window, (390, 844));

        let env = suite_env(&sizes[2], 4321, &[("K".into(), "V".into())]);
        assert!(env.contains(&("IDEALYST_TEST_VIEWPORT".into(), "390x844".into())));
        assert!(env.contains(&("IDEALYST_TEST_DEVICE".into(), "iphone-14".into())));
        assert!(env.contains(&("IDEALYST_TEST_PORT".into(), "4321".into())));
        assert!(env.contains(&("K".into(), "V".into())));
        assert!(!suite_env(&sizes[0], 1, &[]).iter().any(|(k, _)| k == "IDEALYST_TEST_DEVICE"));
    }

    #[test]
    fn repeated_viewport_flags_add_up_and_default_applies_only_without_devices() {
        let a = args(&["--viewport", "390x844", "--viewport", "820x1180"]);
        assert_eq!(plan_launches(&a, "web").unwrap()[0].sizes.len(), 2);
        let only_device = plan_launches(&args(&["--device", "pixel-7"]), "web").unwrap();
        assert_eq!(only_device[0].sizes.len(), 1);
        let none = plan_launches(&args(&[]), "web").unwrap();
        assert_eq!(none[0].sizes[0].viewport, Some((1280, 800)));
        let mobile = plan_launches(&args(&["--mobile", "--viewport", "390x844"]), "web").unwrap();
        assert_eq!(mobile[0].sizes[0].emulation, Some(Emulation::mobile(390, 844)));
    }

    /// Desktop apps take their window size at launch: one launch per size.
    #[test]
    fn desktop_relaunches_per_size() {
        let a = args(&["--macos", "--viewport", "390x844,1440x900"]);
        let launches = plan_launches(&a, "macos").unwrap();
        assert_eq!(launches.iter().map(|l| l.window).collect::<Vec<_>>(), [(390, 844), (1440, 900)]);
        assert!(launches.iter().all(|l| l.sizes.len() == 1 && l.sizes[0].emulation.is_none()));
    }

    /// iOS: one launch per simulator, in order, named in the env.
    #[test]
    fn ios_runs_once_per_simulator() {
        let a = args(&["--ios", "--simulator", "iPhone 15,iPad Air 11-inch (M2)"]);
        let launches = plan_launches(&a, "ios").unwrap();
        let sims: Vec<_> = launches.iter().map(|l| l.target_device.as_deref()).collect();
        assert_eq!(sims, [Some("iPhone 15"), Some("iPad Air 11-inch (M2)")]);
        assert_eq!(launches[1].sizes[0].device.as_deref(), Some("iPad Air 11-inch (M2)"));
        assert_eq!(launches[1].sizes[0].viewport, None);
        let default = plan_launches(&args(&["--ios"]), "ios").unwrap();
        assert_eq!(default.len(), 1);
        assert_eq!(default[0].target_device, None);
    }

    #[test]
    fn android_runs_once_per_emulator() {
        let a = args(&["--android", "--emulator", "Pixel_8_API_35", "--emulator", "emulator-5556"]);
        let launches = plan_launches(&a, "android").unwrap();
        let devs: Vec<_> = launches.iter().map(|l| l.target_device.as_deref()).collect();
        assert_eq!(devs, [Some("Pixel_8_API_35"), Some("emulator-5556")]);
        assert_eq!(launches[1].sizes[0].device.as_deref(), Some("emulator-5556"));
        assert!(plan_launches(&args(&["--ios", "--emulator", "x"]), "ios").is_err());
    }

    /// The test session runs isolated by default, so it builds and registers
    /// beside the developer's own `idealyst dev` of the project — except the
    /// static web shape, which `idealyst dev` refuses to isolate.
    fn suite(all: &[&str], ignored: &[&str]) -> TestList {
        TestList {
            all: all.iter().map(|s| s.to_string()).collect(),
            ignored: ignored.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// CrewForge: native-only tests gated by an early return showed as
    /// passed on web. Declared with `platforms = …`, a test runs where it
    /// belongs, and elsewhere is filtered out (or stays ignored) — never
    /// passed. The author's own `#[ignore]` is never run.
    #[test]
    fn regression_platform_bound_tests_run_only_where_they_belong() {
        let tests = suite(
            &["counts", "kb::robot_only_ios_android", "web_menu::robot_only_web", "flaky", "inset::robot_only_ios_ignored"],
            &["kb::robot_only_ios_android", "web_menu::robot_only_web", "flaky", "inset::robot_only_ios_ignored"],
        );

        let ios = select_tests(&tests, "ios", None, &[]);
        assert_eq!(ios.args.unwrap(), ["--include-ignored", "--exact", "counts", "kb::robot_only_ios_android"]);
        assert_eq!(ios.elsewhere, [("web_menu::robot_only_web".to_string(), vec!["web"])]);

        let web = select_tests(&tests, "web", None, &[]);
        assert_eq!(web.args.unwrap(), ["--include-ignored", "--exact", "counts", "web_menu::robot_only_web"]);

        // Nothing bound to macOS: the plain run, the others stay ignored.
        let macos = select_tests(&tests, "macos", None, &[]);
        assert!(macos.args.as_ref().unwrap().is_empty(), "{:?}", macos.args);
        assert_eq!(macos.elsewhere.len(), 2);
    }

    /// `--filter` keeps libtest's substring meaning: applied here before
    /// the names go out `--exact`.
    #[test]
    fn the_filter_narrows_a_platform_selection() {
        let tests = suite(&["counts", "kb::robot_only_ios", "kb_extra"], &["kb::robot_only_ios"]);
        let ios = select_tests(&tests, "ios", Some("kb"), &[]);
        assert_eq!(ios.args.unwrap(), ["--include-ignored", "--exact", "kb::robot_only_ios", "kb_extra"]);
        let none = select_tests(&tests, "ios", Some("counts"), &[]);
        assert_eq!(none.args.unwrap(), ["counts"]);
    }

    fn suites(names: &[&str]) -> Vec<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// `--suite` runs exactly the suite's tests — named `--exact`, since
    /// libtest can't filter by suite — including its platform-bound ones
    /// where they belong; an author-ignored member never runs.
    #[test]
    fn a_suite_runs_only_its_own_tests() {
        let tests = suite(
            &[
                "plain",
                "pay::idea_suites_checkout__smoke",
                "cart::idea_suites_checkout",
                "kb::idea_suites_smoke::robot_only_ios",
                "old::idea_suites_smoke::robot_only_ios_ignored",
            ],
            &["kb::idea_suites_smoke::robot_only_ios", "old::idea_suites_smoke::robot_only_ios_ignored"],
        );
        let web = select_tests(&tests, "web", None, &suites(&["smoke"]));
        assert_eq!(web.args.unwrap(), ["--exact", "pay::idea_suites_checkout__smoke"]);
        assert_eq!(web.elsewhere, [("kb::idea_suites_smoke::robot_only_ios".to_string(), vec!["ios"])]);

        let ios = select_tests(&tests, "ios", None, &suites(&["smoke"]));
        assert_eq!(
            ios.args.unwrap(),
            ["--include-ignored", "--exact", "pay::idea_suites_checkout__smoke", "kb::idea_suites_smoke::robot_only_ios"]
        );

        // Several suites: a test in any of them, once.
        let both = select_tests(&tests, "web", None, &suites(&["smoke", "checkout"]));
        assert_eq!(both.args.unwrap(), ["--exact", "pay::idea_suites_checkout__smoke", "cart::idea_suites_checkout"]);

        // With --filter: both narrow.
        let cart = select_tests(&tests, "web", Some("cart"), &suites(&["checkout"]));
        assert_eq!(cart.args.unwrap(), ["--exact", "cart::idea_suites_checkout"]);
    }

    /// Regression guard: libtest given `--exact` and no names runs every
    /// test, so a suite with nothing to run here must not start the run.
    #[test]
    fn a_suite_with_nothing_to_run_here_runs_nothing() {
        let tests = suite(&["plain", "kb::idea_suites_mobile::robot_only_ios"], &["kb::idea_suites_mobile::robot_only_ios"]);
        let web = select_tests(&tests, "web", None, &suites(&["mobile"]));
        assert_eq!(web.args, None);
        assert_eq!(web.elsewhere.len(), 1);
    }

    #[test]
    fn an_unknown_suite_is_refused_naming_the_suites_there_are() {
        let tests = suite(&["plain", "pay::idea_suites_checkout__smoke"], &[]);
        assert!(check_suites(&tests, &suites(&["smoke"])).is_ok());
        let e = check_suites(&tests, &suites(&["smoke", "smok"])).unwrap_err().to_string();
        assert!(e.contains("suite smok:") && e.contains("the suites are checkout, smoke"), "{e}");
        let e = check_suites(&suite(&["plain"], &[]), &suites(&["smoke"])).unwrap_err().to_string();
        assert!(e.contains("no test declares a suite"), "{e}");
    }

    #[test]
    fn list_suites_prints_each_suite_its_tests_and_the_rest() {
        let tests = suite(
            &["plain", "pay::idea_suites_checkout__smoke", "kb::idea_suites_smoke::robot_only_ios"],
            &["kb::idea_suites_smoke::robot_only_ios"],
        );
        assert_eq!(
            describe_suites(&tests),
            "checkout (1 test)\n  pay::idea_suites_checkout__smoke\n\
             smoke (2 tests)\n  pay::idea_suites_checkout__smoke\n  kb::idea_suites_smoke::robot_only_ios\n\
             in no suite (1)\n  plain\n"
        );
        assert!(describe_suites(&suite(&["plain"], &[])).starts_with("no suites"));
    }

    fn project(manifest: &str) -> ProjectTest {
        matrix::parse(manifest).unwrap()
    }

    /// The suite's package and target come from the flags, else the app
    /// manifest's `[package.metadata.idealyst.test]`, else the app and the
    /// default name; the app's own suite runs where the app is.
    #[test]
    fn the_suite_target_comes_from_flags_then_the_manifest_then_the_app() {
        let app = Path::new("/w/crates/app");
        let plain = project("[package]\nname = \"app\"\n");
        let own = SuiteTarget::resolve(&Report::plain(), &args(&[]), &plain, app, "robot").unwrap();
        assert_eq!(own, SuiteTarget { package: None, name: "robot".into(), dir: app.to_path_buf() });
        assert_eq!(SuiteTarget::resolve(&Report::plain(), &args(&["--test", "smoke"]), &plain, app, "robot").unwrap().name, "smoke");

        let named = project("[package]\nname = \"app\"\n[package.metadata.idealyst.test]\ntest = \"main\"\n");
        assert_eq!(SuiteTarget::resolve(&Report::plain(), &args(&[]), &named, app, "robot").unwrap().name, "main");
        assert_eq!(SuiteTarget::resolve(&Report::plain(), &args(&["--test", "x"]), &named, app, "robot").unwrap().name, "x", "the flag wins");

        let with_package = project(
            "[package]\nname = \"app\"\n[package.metadata.idealyst.test]\npackage = \"robot-e2e\"\ntest = \"main\"\n\
             [package.metadata.idealyst.test.devices]\nphone = { web = \"chromium:iphone-15\" }\n",
        );
        assert_eq!(with_package.package.as_deref(), Some("robot-e2e"));
        assert!(with_package.matrix.is_some(), "beside the device matrix");
        assert!(matrix::parse("[package.metadata.idealyst.test]\npackage = 3\n").is_err());
    }

    /// A suite package is found in the workspace by name; one that isn't
    /// there is an error listing what is.
    #[test]
    fn a_suite_package_is_found_in_the_workspace() {
        let meta = serde_json::json!({ "packages": [
            { "name": "app-main", "manifest_path": "/w/crates/app-main/Cargo.toml" },
            { "name": "robot-e2e", "manifest_path": "/w/crates/robot-e2e/Cargo.toml" },
        ]});
        assert_eq!(package_dir_in(&meta, "robot-e2e").unwrap(), Path::new("/w/crates/robot-e2e"));
        let e = package_dir_in(&meta, "robot").unwrap_err().to_string();
        assert!(e.contains("`robot` is not in this workspace") && e.contains("app-main, robot-e2e"), "{e}");
    }

    /// The executable is the test target of THAT package: a workspace
    /// build can report a same-named test of another one, and a lib of the
    /// same name is not it.
    #[test]
    fn the_built_suite_is_the_named_packages_test_target() {
        let dir = tempfile::tempdir().unwrap();
        for p in ["app", "e2e"] {
            std::fs::create_dir_all(dir.path().join(p)).unwrap();
            std::fs::write(dir.path().join(p).join("Cargo.toml"), "").unwrap();
        }
        let line = |pkg: &str, kind: &str, exe: &str| {
            serde_json::json!({
                "reason": "compiler-artifact",
                "manifest_path": dir.path().join(pkg).join("Cargo.toml"),
                "target": { "name": "robot", "kind": [kind] },
                "executable": exe,
            })
            .to_string()
        };
        let messages = [line("app", "test", "/t/app-robot"), line("e2e", "lib", "/t/lib"), line("e2e", "test", "/t/e2e-robot")].join("\n");
        assert_eq!(test_executable(&messages, "robot", &dir.path().join("e2e/Cargo.toml")), Some("/t/e2e-robot".into()));
        assert_eq!(test_executable(&messages, "robot", &dir.path().join("app/Cargo.toml")), Some("/t/app-robot".into()));
        assert_eq!(test_executable(&messages, "other", &dir.path().join("e2e/Cargo.toml")), None);
    }

    /// Regression: `--plan` prints the device matrix and builds nothing,
    /// but failed on an app with no `tests/robot.rs` (its suite elsewhere)
    /// before getting there.
    #[test]
    fn regression_plan_needs_no_test_target() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\
             [package.metadata.idealyst.test.devices]\ndesktop = { web = \"1440x900\" }\n",
        )
        .unwrap();
        let mut a = args(&["--plan"]);
        a.dir = dir.path().to_path_buf();
        run(a).expect("--plan runs without a test target");
        let mut a = args(&[]);
        a.dir = dir.path().to_path_buf();
        let e = run(a).unwrap_err().to_string();
        assert!(e.contains("no test target at") && e.contains("--test-package"), "a run still needs one: {e}");
    }

    #[test]
    fn suite_flags_parse_as_a_list() {
        let a = args(&["--suite", "smoke,checkout", "--suite", "nightly"]);
        assert_eq!(a.suites, ["smoke", "checkout", "nightly"]);
        assert!(args(&["--list-suites"]).list_suites);
    }

    #[test]
    fn the_test_session_is_isolated_by_default_except_static_web() {
        assert_eq!(isolation_key(&args(&["--ios"]), "ios", false).unwrap().as_deref(), Some("test"));
        assert_eq!(isolation_key(&args(&["--web"]), "web", true).unwrap().as_deref(), Some("test"));
        assert_eq!(isolation_key(&args(&["--web"]), "web", false).unwrap(), None, "static web falls back");
        assert!(isolation_key(&args(&["--web", "--isolated", "ci"]), "web", false).is_err(), "refused up front");
        assert_eq!(isolation_key(&args(&["--isolated", "ci"]), "macos", false).unwrap().as_deref(), Some("ci"));
        assert_eq!(isolation_key(&args(&["--no-isolated"]), "macos", true).unwrap(), None);
        assert!(isolation_key(&args(&["--isolated", "bad key"]), "macos", false).is_err());

        let o = DevOpts { isolated: Some("test"), ..opts("macos", 9000, None, &[]) };
        let argv = argv(&dev_command(Path::new("idealyst"), &o));
        let at = argv.iter().position(|a| a == "--isolated").expect("passed to dev");
        assert_eq!(argv[at + 1], "test");
    }

    /// The bridge driven is the one the launched `idealyst dev` registered,
    /// even when another session of the same project (the developer's)
    /// registers during the launch.
    #[test]
    fn regression_the_launcher_drives_its_own_session_not_a_concurrent_one() {
        use std::net::TcpListener;
        let apps = std::env::temp_dir().join(format!("idealyst-test-owner-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&apps);
        let project = apps.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let register = |name: &str, pid: u32| {
            let live = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = live.local_addr().unwrap().port();
            let reg = serde_json::json!({ "name": name, "pid": pid, "port": port, "project_root": project });
            std::fs::write(apps.join(format!("{name}.json")), reg.to_string()).unwrap();
            live
        };
        let dirs = vec![apps.clone()];
        let developers = register("a-developer", 111);
        let ours = register("b-ours", 222);
        let got = fresh_registration(&project, &dirs, &[], Accept::Owned(222), &[]).unwrap();
        assert_eq!(got.port(), ours.local_addr().unwrap().port());
        let got = fresh_registration(&project, &dirs, &[], Accept::Owned(111), &[]).unwrap();
        assert_eq!(got.port(), developers.local_addr().unwrap().port());
        let _ = std::fs::remove_dir_all(&apps);
    }

    #[test]
    fn flags_for_another_platform_are_refused() {
        assert!(plan_launches(&args(&["--ios", "--device", "iphone-14"]), "ios").is_err());
        assert!(plan_launches(&args(&["--macos", "--mobile"]), "macos").is_err());
        assert!(plan_launches(&args(&["--web", "--simulator", "iPhone 15"]), "web").is_err());
        assert!(plan_launches(&args(&["--ios", "--viewport", "390x844,820x1180"]), "ios").is_err());
        assert!(plan_launches(&args(&["--attach", "--viewport", "390x844,820x1180"]), "web").is_err());
        assert!(plan_launches(&args(&["--device", "nokia"]), "web").is_err());
        assert!(plan_launches(&args(&["--viewport", "wide"]), "web").is_err());
    }

    #[test]
    fn the_summary_fails_the_run_if_any_size_fails() {
        let r = |label: &str, o: Outcome| RunResult::new(label, o);
        let pass = r("a", Outcome::Passed);
        assert_eq!(summarize(&[pass.clone(), pass.clone()]).1, 0);
        let (text, code) = summarize(&[pass.clone(), r("b", Outcome::Failed(Some(101)))]);
        assert_eq!(code, 1);
        assert!(text.contains("PASS   a") && text.contains("FAIL   b"), "{text}");
        assert_eq!(summarize(&[r("b", Outcome::Failed(Some(101)))]).1, 101, "a single run keeps its code");
        let (text, code) = summarize(&[r("c", Outcome::Error("app never came up".into()))]);
        assert_eq!(code, 1);
        assert!(text.contains("ERROR  c: app never came up"), "{text}");
    }

    /// A planned run this machine can't make is reported with its reason
    /// and doesn't fail the run; a run where nothing could run does. Tests
    /// that didn't apply to a run's device are listed under it, with why.
    #[test]
    fn the_summary_reports_skips_and_not_applicable_tests_with_their_reasons() {
        let mut phone = RunResult::new("phone on web (chromium:iphone-15)", Outcome::Passed);
        phone.not_applicable.push(("hover_menu".into(), "needs pointer input; the app is a phone (xs, 390x844, touch)".into()));
        let skip = RunResult::new(
            "phone on ios (iPhone 15 @ iOS 17)",
            Outcome::Skipped("iOS simulators run only on a Mac; this host is linux".into()),
        );
        let (text, code) = summarize(&[phone, skip.clone()]);
        assert_eq!(code, 0, "a skip is reported, not failed: {text}");
        assert!(text.contains("SKIP   phone on ios (iPhone 15 @ iOS 17): iOS simulators run only on a Mac"), "{text}");
        assert!(text.contains("n/a hover_menu: needs pointer input"), "{text}");
        let (text, code) = summarize(&[skip]);
        assert_eq!(code, 1);
        assert!(text.contains("nothing could run on this machine"), "{text}");
    }

    #[test]
    fn not_applicable_tests_are_read_from_the_results_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("na.jsonl");
        std::fs::write(
            &file,
            "{\"test\":\"a\",\"outcome\":\"na\",\"reason\":\"needs phone\"}\nnot json\n",
        )
        .unwrap();
        assert_eq!(read_not_applicable(&file), [("a".to_string(), "needs phone".to_string())]);
        assert!(read_not_applicable(&dir.path().join("missing")).is_empty());
    }

    /// `--jobs`: a platform's jobs stay together, in order, on one worker;
    /// skipped rows are no one's.
    #[test]
    fn parallel_runs_group_jobs_by_platform() {
        let run = |p: &str| Job::Run { platform: p.into(), launches: Vec::new(), create: None, device: None };
        let skip = Job::Skip { label: "x".into(), why: "y".into(), platform: "ios".into(), class: None, column: 0 };
        let jobs = vec![run("ios"), run("android"), skip, run("ios"), run("macos")];
        assert_eq!(
            platform_groups(&jobs),
            [("ios".to_string(), vec![0, 3]), ("android".to_string(), vec![1]), ("macos".to_string(), vec![4])]
        );
    }

    /// Every web row joins one launch (the page resizes between them), each
    /// size keeping its class; other platforms' jobs stay where they were.
    #[test]
    fn web_rows_share_one_launch() {
        let row = |class: &str, platform: &str, t: matrix::Target| matrix::Row {
            class: class.into(),
            platform: platform.into(),
            spec: "s".into(),
            plan: Ok(t),
        };
        let web = |device: &str| matrix::Target {
            create: None,
            simulator: None,
            emulator: None,
            device: Some(device.into()),
            viewport: None,
            engine: None,
        };
        let ios = matrix::Target { create: None, simulator: Some("U".into()), emulator: None, device: None, viewport: None, engine: None };
        let jobs = vec![
            job_for_row(&args(&[]), &row("phone", "web", web("iphone-15"))).unwrap(),
            job_for_row(&args(&[]), &row("phone", "ios", ios)).unwrap(),
            job_for_row(&args(&[]), &row("tablet", "web", web("ipad-air"))).unwrap(),
        ];
        let merged = merge_web(jobs);
        assert_eq!(merged.len(), 2);
        let Job::Run { platform, launches, .. } = &merged[0] else { panic!() };
        assert_eq!(platform, "web");
        assert_eq!(launches.len(), 1, "one launch");
        let classes: Vec<_> = launches[0].sizes.iter().map(|s| s.class.as_deref()).collect();
        assert_eq!(classes, [Some("phone"), Some("tablet")]);
        assert!(matches!(&merged[1], Job::Run { platform, .. } if platform == "ios"));
    }

    /// A traced run's report lists the tests that run ran, slowest first,
    /// and leaves out a file an earlier run left in the same directory.
    #[test]
    fn the_trace_report_lists_only_the_tests_the_run_ran() {
        let dir = tempfile::tempdir().unwrap();
        let summary = |test: &str, total: f64| {
            serde_json::json!({ "summary": { "test": test, "outcome": "passed", "total_ms": total, "calls": 3,
                "retries": 0, "round_trip_ms": 60.0, "poll_ms": 0.0, "hold_ms": 0.0, "other_sleep_ms": 0.0,
                "host_ms": total - 60.0 } })
        };
        for (name, total) in [("flows::a", 200.0), ("flows::b", 900.0), ("old::gone", 5000.0)] {
            let file = dir.path().join(robot_test::trace::file_name(name));
            std::fs::write(file, format!("{}\n", summary(name, total))).unwrap();
        }
        let mut run = RunResult::new("web 1280x800", Outcome::Passed);
        run.tests = vec![("flows::a".into(), TestStatus::Ok), ("flows::b".into(), TestStatus::Ok)];
        run.trace = Some(dir.path().to_path_buf());
        let report = trace_report(&[run, RunResult::new("untraced", Outcome::Passed)]);
        assert!(report.contains("trace: web 1280x800"), "{report}");
        assert!(!report.contains("old::gone") && !report.contains("untraced"), "{report}");
        assert!(report.find("flows::b").unwrap() < report.find("flows::a").unwrap(), "slowest first: {report}");
    }

    #[test]
    fn a_runs_trace_dir_is_absolute_and_named_for_its_label() {
        let got = trace_dir_in("traces".into(), "phone on web (chromium:iphone-15)").unwrap();
        assert_eq!(trace_dir_in("".into(), "web"), None);
        assert!(got.is_absolute(), "{}", got.display());
        assert!(got.ends_with("traces/phone_on_web__chromium_iphone-15_"), "{}", got.display());
    }

    /// libtest's log names each test's result; the summary lists a failed
    /// run's failing tests, and the JUnit report has a case per test with
    /// n/a and skipped runs as `skipped`, a run that never ran as an `error`.
    #[test]
    fn the_report_names_tests_and_writes_junit() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("log");
        std::fs::write(&log, "ok a\nfailed b\nignored c\nok kb::phone_only\n").unwrap();
        let tests = read_test_log(&log);
        assert_eq!(tests.len(), 4);
        let run = RunResult {
            column: 0,
            label: "phone on web (chromium:iphone-15)".into(),
            outcome: Outcome::Failed(Some(101)),
            tests,
            not_applicable: vec![("kb::phone_only".into(), "needs phone; the app is a <desktop>".into())],
            trace: None,
            planned: Vec::new(),
            reran: Vec::new(),
        };
        let (text, _) = summarize(&[run.clone()]);
        assert!(text.contains("FAIL   phone on web") && text.contains("failed b"), "{text}");
        let xml = junit(&[
            run,
            RunResult::new("phone on ios (x)", Outcome::Skipped("needs a Mac".into())),
            RunResult::new("desktop on macos (x)", Outcome::Error("app never came up".into())),
        ]);
        assert!(xml.contains(r#"<testsuite name="phone on web (chromium:iphone-15)" tests="4" failures="1" errors="0" skipped="2">"#), "{xml}");
        assert!(xml.contains(r#"<testcase name="b" classname="phone on web (chromium:iphone-15)"><failure"#), "{xml}");
        assert!(xml.contains("not applicable: needs phone; the app is a &lt;desktop&gt;"), "escaped: {xml}");
        assert!(xml.contains(r#"<skipped message="needs a Mac"/>"#), "{xml}");
        assert!(xml.contains(r#"<error message="app never came up"/>"#), "{xml}");
    }

    /// A matrix row runs through the same launch planning as its one-off
    /// flags, labelled by its class; a row the plan can't make is a skip.
    #[test]
    fn a_matrix_row_becomes_a_labelled_launch_or_a_skip() {
        let row = |platform: &str, plan| matrix::Row { class: "phone".into(), platform: platform.into(), spec: "x".into(), plan };
        let target = matrix::Target { create: None, simulator: Some("U-15".into()), emulator: None, device: None, viewport: None, engine: None };
        match job_for_row(&args(&[]), &row("ios", Ok(target))).unwrap() {
            Job::Run { platform, launches, device, .. } => {
                assert_eq!(platform.as_str(), "ios");
                assert_eq!(launches[0].sizes[0].class.as_deref(), Some("phone"));
                assert_eq!(launches[0].target_device.as_deref(), Some("U-15"));
                assert_eq!(launches[0].sizes[0].label, "phone on ios (x)");
                assert_eq!(device, Some(provision::Device::Simulator("U-15".into())), "stopped after if the run booted it");
            }
            Job::Skip { .. } => panic!("runs"),
        }
        let web = matrix::Target { create: None, simulator: None, emulator: None, device: Some("iphone-15".into()), viewport: None, engine: None };
        match job_for_row(&args(&[]), &row("web", Ok(web))).unwrap() {
            Job::Run { launches, .. } => assert_eq!(launches[0].sizes[0].device.as_deref(), Some("iphone-15")),
            Job::Skip { .. } => panic!("runs"),
        }
        match job_for_row(&args(&[]), &row("ios", Err("no Mac".into()))).unwrap() {
            Job::Skip { label, why, .. } => assert_eq!((label.as_str(), why.as_str()), ("phone on ios (x)", "no Mac")),
            Job::Run { .. } => panic!("skips"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn hooks_get_the_env_and_a_failing_one_fails_the_run() {
        let dir = tempfile::tempdir().unwrap();
        let env = vec![("IDEALYST_TEST_PORT".to_string(), "4242".to_string())];
        run_hooks(&Report::plain(), "--before", &["echo $IDEALYST_TEST_PORT > port.txt".into()], dir.path(), &env, None).unwrap();
        assert_eq!(std::fs::read_to_string(dir.path().join("port.txt")).unwrap().trim(), "4242");
        let err = run_hooks(&Report::plain(), "--before", &["exit 3".into(), "touch never".into()], dir.path(), &env, None).unwrap_err();
        assert!(err.to_string().contains("exit 3"), "{err}");
        assert!(!dir.path().join("never").exists(), "hooks stop at the first failure");
    }

    /// A registration live before the launch is another run's (the run
    /// before, still closing its SSH session to a remote Windows app): the
    /// launcher must wait for the new one. It used the old one and drove the
    /// wrong app — the SDK gallery that held the remote bridge port.
    #[test]
    fn regression_the_launcher_ignores_registrations_from_before_its_launch() {
        use std::net::TcpListener;
        let apps = std::env::temp_dir().join(format!("idealyst-test-fresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&apps);
        let project = apps.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let register = |name: &str| {
            let live = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = live.local_addr().unwrap().port();
            let reg = serde_json::json!({ "name": name, "pid": 1, "port": port, "project_root": project });
            std::fs::write(apps.join(format!("{name}.json")), reg.to_string()).unwrap();
            live
        };
        let old = register("old");
        let dirs = vec![apps.clone()];
        let preexisting: Vec<SocketAddr> = discover_all(Some(&project), &apps);
        assert_eq!(preexisting.len(), 1);
        assert_eq!(fresh_registration(&project, &dirs, &preexisting, Accept::Any, &[]), None, "the old run's app is not this one");
        let new = register("new");
        let got = fresh_registration(&project, &dirs, &preexisting, Accept::Any, &[]).expect("the launched app");
        assert_eq!(got.port(), new.local_addr().unwrap().port());
        drop(old);
        let _ = std::fs::remove_dir_all(&apps);
    }

    /// A registered session of `dir` under `key` (`None`: the directory's
    /// own), as `idealyst dev` writes it.
    fn session(pid: u32, dir: &Path, key: Option<&str>) -> SessionEntry {
        let mut e = SessionEntry::new(pid, dir.display().to_string(), "http://127.0.0.1:9", "t");
        e.isolated = key.map(str::to_string);
        e.launched_by = sessions::LAUNCHED_BY_UNKNOWN.into();
        e.cli_version = "1.25.0".into();
        e.started_at = 1_000;
        e
    }

    fn project_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("idealyst-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Two `idealyst test` runs of one project both took the key `test`:
    /// the second's `idealyst dev` was refused, and the run went on to
    /// drive the first run's app. A live holder of the key now refuses the
    /// run before anything builds, naming the holder and the way to run
    /// beside it.
    #[test]
    fn regression_a_run_whose_key_a_live_session_holds_is_refused_up_front() {
        let dir = project_dir("key-held");
        let entries = vec![session(4242, &dir, Some("test")), session(77, &dir, Some("other"))];
        let live = |pid: u32| pid == 4242 || pid == 77;
        let err = session_key(Some("test"), None, &dir, &entries, &live).unwrap_err().to_string();
        for part in ["--isolated test", "pid 4242", "started by an unknown launcher", "--isolated auto", "--isolated <key>"] {
            assert!(err.contains(part), "{part:?} missing from: {err}");
        }
        // Another key, or another project, is free.
        assert_eq!(session_key(Some("ci"), None, &dir, &entries, &live).unwrap().as_deref(), Some("ci"));
        let elsewhere = project_dir("key-held-elsewhere");
        assert_eq!(session_key(Some("test"), None, &elsewhere, &entries, &live).unwrap().as_deref(), Some("test"));
        // Unisolated, the directory's own session is the holder.
        let own = vec![session(5, &dir, None)];
        let err = session_key(None, None, &dir, &own, &|_| true).unwrap_err().to_string();
        assert!(err.contains("--attach") && err.contains("pid 5"), "{err}");
        assert_eq!(session_key(None, None, &dir, &entries, &live).unwrap(), None, "isolated sessions don't hold it");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&elsewhere);
    }

    /// A run that crashed left its registry entry behind; its process is
    /// gone, so the key is free — a dead holder never blocks a run.
    #[test]
    fn a_crashed_sessions_key_is_free() {
        let dir = project_dir("key-stale");
        let entries = vec![session(4242, &dir, Some("test"))];
        assert_eq!(session_key(Some("test"), None, &dir, &entries, &|_| false).unwrap().as_deref(), Some("test"));
        // Against the real process table: a pid that cannot be running.
        let entries = vec![session(u32::MAX - 1, &dir, Some("test"))];
        assert_eq!(session_key(Some("test"), None, &dir, &entries, &session_is_live).unwrap().as_deref(), Some("test"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `--isolated auto` takes the first key no live session holds; a
    /// parity launch suffixes it with the platform.
    #[test]
    fn isolated_auto_takes_the_first_free_test_key() {
        let dir = project_dir("key-auto");
        assert_eq!(session_key(Some("auto"), None, &dir, &[], &|_| true).unwrap().as_deref(), Some("test"));
        let entries = vec![
            session(1, &dir, Some("test")),
            session(2, &dir, Some("test-2")),
            session(3, &dir, Some("test-3")),
            session(4, &dir, Some("test-macos")),
        ];
        let live = |pid: u32| pid != 3;
        assert_eq!(session_key(Some("auto"), None, &dir, &entries, &live).unwrap().as_deref(), Some("test-3"));
        assert_eq!(session_key(Some("auto"), Some("macos"), &dir, &entries, &live).unwrap().as_deref(), Some("test-2-macos"));
        assert_eq!(session_key(Some("auto"), Some("web"), &dir, &entries, &live).unwrap().as_deref(), Some("test-web"));
        // An explicit parity key is checked suffixed.
        assert!(session_key(Some("test"), Some("macos"), &dir, &entries, &live).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `--attach` takes a live app of the project, but never one another
    /// `idealyst test` run launched (its relay marks it `under_test`):
    /// attaching to it drove that run's app while its own suite drove it.
    #[test]
    fn regression_attach_never_takes_another_test_runs_app() {
        use std::net::TcpListener;
        let apps = project_dir("attach-under-test");
        let project = apps.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let register = |name: &str, under_test: bool| {
            let live = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = live.local_addr().unwrap().port();
            let reg = serde_json::json!({
                "name": name, "pid": 4242, "port": port,
                "project_root": project, "under_test": under_test,
            });
            std::fs::write(apps.join(format!("{name}.json")), reg.to_string()).unwrap();
            live
        };
        let dirs = vec![apps.clone()];
        let _test_run = register("test-run", true);
        assert_eq!(fresh_registration(&project, &dirs, &[], Accept::Any, &[]), None, "another run's app");
        let dev = register("dev-session", false);
        let got = fresh_registration(&project, &dirs, &[], Accept::Any, &[]).expect("the developer's app");
        assert_eq!(got.port(), dev.local_addr().unwrap().port());
    }

    /// The other run's session registered after this run snapshotted the
    /// project's registrations, so it looked "new"; this run's own session
    /// had been refused and never registered, and the run adopted the
    /// other's as "the first new one". A launch with a known owner takes
    /// only its owner's registration (or one a process it started wrote).
    #[test]
    fn regression_a_launch_never_adopts_another_sessions_registration() {
        use std::net::TcpListener;
        let apps = project_dir("foreign-apps");
        let project = apps.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let register = |name: &str, pid: u32| {
            let live = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = live.local_addr().unwrap().port();
            let reg = serde_json::json!({ "name": name, "pid": pid, "port": port, "project_root": project });
            std::fs::write(apps.join(format!("{name}.json")), reg.to_string()).unwrap();
            live
        };
        let _other_run = register("other-run", 4242);
        let dirs = vec![apps.clone()];
        let ours = std::process::id();

        // Our session's registration hasn't appeared: there is none yet.
        assert_eq!(fresh_registration(&project, &dirs, &[], Accept::Owned(ours), &[]), None);
        assert_eq!(Accept::for_launch("macos", Some(ours)), Accept::Owned(ours));
        assert_eq!(Accept::for_launch("linux", Some(ours)), Accept::Owned(ours));
        assert_eq!(Accept::for_launch("macos", None), Accept::Any, "--attach");
        // What the runner did before: the first new registration.
        assert!(fresh_registration(&project, &dirs, &[], Accept::Any, &[]).is_some());

        // An app our session started (a Linux app self-hosting its bridge)
        // registers under its own pid, a descendant of ours.
        #[cfg(unix)]
        {
            let mut app = Command::new("sleep").arg("30").spawn().unwrap();
            let mine = register("our-app", app.id());
            let got = fresh_registration(&project, &dirs, &[], Accept::Owned(ours), &[]).expect("our app's");
            assert_eq!(got.port(), mine.local_addr().unwrap().port());
            let _ = app.kill();
            let _ = app.wait();
            std::fs::remove_file(apps.join("our-app.json")).unwrap();
        }

        // `--windows` can't tell ownership by pid, but never takes another
        // live dev session's registration.
        let entries = vec![session(4242, &project, Some("test")), session(9, &apps, Some("test"))];
        let foreign = foreign_dev_pids(&project, ours, &entries, &|_| true);
        assert_eq!(foreign, [4242], "the other run's session of this project, not another project's");
        assert_eq!(fresh_registration(&project, &dirs, &[], Accept::OwnedOrUnclaimed(ours), &foreign), None);
        assert!(foreign_dev_pids(&project, 4242, &entries, &|_| true).is_empty(), "ours is never foreign");
        let _ = std::fs::remove_dir_all(&apps);
    }

    /// The runner waited out its 300 s for a session `idealyst dev` had
    /// refused at once — or, with another run's registration around, drove
    /// that. The launched session's exit ends the wait with its reason,
    /// even while a registration it didn't write is live.
    #[test]
    fn regression_a_refused_dev_session_ends_the_wait_with_its_reason() {
        use std::net::TcpListener;
        let apps = project_dir("refused-apps");
        let project = apps.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let live = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = live.local_addr().unwrap().port();
        let reg = serde_json::json!({ "name": "self-hosted", "pid": 333, "port": port, "project_root": project });
        std::fs::write(apps.join("self-hosted.json"), reg.to_string()).unwrap();
        let log = apps.join("dev.log");
        let refusal = "an isolated `idealyst dev --isolated test` session already runs in /p (pid 4242)";
        std::fs::write(&log, format!("[dev] lint\nError: {refusal}\n")).unwrap();

        #[cfg(unix)]
        let mut child = Command::new("sh").args(["-c", "exit 1"]).spawn().unwrap();
        #[cfg(windows)]
        let mut child = Command::new("cmd").args(["/C", "exit 1"]).spawn().unwrap();
        child.wait().unwrap();
        let launched = Launched { platform: "macos", child: Some(&mut child), log: Some(&log), stop: stop::global() };
        let err = wait_for_registration(&project, std::slice::from_ref(&apps), &[], launched, Duration::from_secs(5))
            .expect_err("the launch was refused");
        assert!(err.to_string().contains(refusal), "{err}");
        drop(live);
        let _ = std::fs::remove_dir_all(&apps);
    }

    /// REGRESSION #3410: the session's server found its port held and
    /// served no page, and the run waited 600 s for one before blaming the
    /// wasm build. A session that exits while the run waits for its page
    /// ends the wait at once, with the holder it named.
    #[cfg(unix)]
    #[test]
    fn regression_3410_the_run_stops_waiting_for_a_page_when_its_session_exits() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("dev.log");
        let file = std::fs::File::create(&log).unwrap();
        let mut child = Command::new("sh")
            .args([
                "-c",
                "echo '[server] not started'; \
                 echo \"Error: the server's port $0 is already in use by pid 9 (idealyst)\" >&2; exit 1",
            ])
            .arg("44953")
            .stdout(file.try_clone().unwrap())
            .stderr(file)
            .spawn()
            .unwrap();
        // Nothing serves this port.
        let port = free_port().unwrap();
        let started = Instant::now();
        let launched = Launched { platform: "web", child: Some(&mut child), log: Some(&log), stop: stop::global() };
        let err = wait_for_session_web_server(port, Duration::from_secs(600), launched).unwrap_err().to_string();
        assert!(started.elapsed() < Duration::from_secs(30), "waited {:?}", started.elapsed());
        assert!(err.contains("exited (exit status: 1) before it served"), "{err}");
        assert!(err.ends_with("the server's port 44953 is already in use by pid 9 (idealyst)"), "{err}");
    }

    #[test]
    fn a_dev_exit_names_its_last_error_and_the_holder_its_age() {
        assert_eq!(
            dev_exit_message("exit status: 1", None, "its app registered"),
            "`idealyst dev` exited (exit status: 1) before its app registered"
        );
        let log = "Error: first\nnoise\nError: last\ntrailing";
        assert!(dev_exit_message("exit status: 1", Some(log), "x").ends_with(": last"));
        assert_eq!(started_ago(1_000, 1_030), "30 s ago");
        assert_eq!(started_ago(1_000, 1_000 + 12 * 60 + 5), "12 min ago");
        assert_eq!(started_ago(1_000, 1_000 + 2 * 3600 + 60), "2 h 1 min ago");
        assert_eq!(started_ago(0, 5_000), "at an unknown time");
    }
}
