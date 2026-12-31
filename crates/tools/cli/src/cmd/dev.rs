//! `idealyst dev` — orchestrate the dev pipeline for one or more
//! platform targets.
//!
//! Two orthogonal axes:
//!
//! - **Mode**: local (default, `--local`) or runtime-server
//!   (`--runtime-server`, or `local = false` in the project's
//!   `[package.metadata.idealyst.dev]`).
//!   - `--runtime-server`: a single dev-server process runs the
//!     user's reactive runtime; every platform's client connects over a
//!     WebSocket and renders whatever wire commands arrive. Source
//!     changes only rebuild the dev-host binary, the navigator stack
//!     survives, every client stays in sync. This is the hot-reload
//!     experience — saves apply in place with state preserved.
//!   - local: each platform builds the user's `app()` for itself
//!     with a file-watcher loop. On web the page runs the app as wasm
//!     and a save lands in one of three tiers: a literal edit inside a
//!     `ui!` body is an overlay patch (no compiler), a function-body
//!     edit is a wasm hot patch (seconds, page state kept), and a shape
//!     change rebuilds the bundle and reloads the page (state reset).
//!     Native platforms rebuild and relaunch the app on every save.
//!     `docs/hot-reload.md` has the tiers.
//!
//! - **Targets**: `--web`, `--ios`, `--android`, `--macos`. If none
//!   are passed explicitly, the active set comes from `[package
//!   .metadata.idealyst.app].targets` in `Cargo.toml`. `--all`
//!   expands to every platform the host can build for (web + android
//!   anywhere, plus ios + macos on darwin); use it for a side-by-side
//!   comparison of every backend at once.
//!
//! Multiple platforms run in parallel — each in its own thread —
//! and Ctrl-C tears all of them down together. A failure in one
//! target prints a `[dev <target>] launch failed: …` line and the
//! remaining targets keep running.
//!
//! ## The UI overlay (`--web`)
//!
//! `dev --web` turns on the `ui-overlay` cargo feature and writes a
//! descriptor set beside the build. Those are the two halves of one
//! capability: addressing what a `ui!` site built, so a static edit can
//! be applied without recompiling.
//!
//! - **In the bundle**, the feature makes every node a `ui!` site builds
//!   carry a site key and a node index — two integers. That is the whole
//!   in-binary footprint; see `runtime_macros`' `ui_overlay` for the
//!   measurement that settled it.
//! - **Beside the build**, `dev_reload::overlay` writes
//!   `target/idealyst/<app>/overlay/<build>.json`: every `ui!` site of
//!   the crate, described by the same parser the macro expands with. A
//!   differ compares two of those to produce a patch.
//!
//! Both are DEV ONLY. `idealyst build --web` passes neither, so a
//! shipped bundle carries no tags and no descriptor set — and
//! `the_overlay_is_dev_only` in this module's tests reads `build.rs` to
//! keep it that way.
//!
//! Writing the descriptor set is best-effort: a failure prints
//! `[dev-reload] no descriptor set for this build: …` and the dev loop
//! starts anyway. Refusing to serve an app because an enhancement to the
//! loop could not be prepared would be the wrong trade.
//!
//! ## What a save does now
//!
//! Before starting a rebuild, the watcher asks whether the save is a
//! PATCH — a change confined to `ui!` bodies that diffs cleanly against
//! the archive. If it is, the patches go to the page and the compiler is
//! never started:
//!
//! ```text
//! [dev] patched 1 site(s) in 18 ms, no rebuild
//! ```
//!
//! If it is not, the normal rebuild runs and says why:
//!
//! ```text
//! [dev] rebuilding: src/screens/login.rs changed outside its `ui!` bodies
//! [dev] rebuilding: src/screens/auth/brand_lockup.rs: the site's compiled
//!       expressions changed (5 slots before, 6 after)
//! ```
//!
//! A rebuild regenerates the descriptor set from source, which is also
//! what drops every staged patch — the new binary has the edits compiled
//! in, so re-sending them would apply the same change twice. The full
//! decision table is `dev_reload::overlay_decide`; which edits fall on
//! which side is in `docs/ui-layer.md`.
//!
//! ## Reporting
//!
//! Every line the session prints is a typed `dev_events` event, fanned
//! out by `crate::dev_log` to the terminal (plain lines, or the panel
//! with `--interactive` / `IDEALYST_DEV_UI=panel`), the session log
//! (`target/idealyst/<package>/dev.log`), `--events json` /
//! `--events-file`, the page's status overlay, `/__idealyst/events`, and
//! `[hooks]` in `dev.toml`. `docs/hot-reload.md#watching-a-session`.
//!
//! Delivery reaches the page on the shape `dev-http` serves. A
//! FULL-STACK project's own server hands out `index.html` and never runs
//! `dev-http`: its page reaches the stream through that server when it is
//! built on `server::router()` (which proxies `/__idealyst/*`), else on
//! the stream's own port (`start_page_stream`, `--stream-port`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use build_ios::{parse_manifest, Target};

use crate::build_priority::BuildPriority;

/// Cargo features for dev-mode builds of a NATIVE wrapper (macOS, iOS,
/// Android, terminal).
///
/// Each of those wrapper templates declares its own
/// `dev = ["runtime-core/dev", "runtime-shared/robot"]`, and passing
/// the wrapper's own name is what we want: the template's
/// `#[cfg(feature = "dev")]` blocks (`--emit-catalog` mode, the
/// app-identity registration) are gated on it, so activating
/// `runtime-core/dev` across the dep boundary instead would compile
/// them out and leave the MCP catalog empty.
///
/// The two halves are both load-bearing: `runtime-core/dev` is
/// robot + catalog (the automation registry and the inventory anchor),
/// while `runtime-shared/robot` is the bridge TRANSPORT the templates
/// call into (`robot::bridge::set_app_identity`) — the vocabulary's
/// `robot` feature does not forward it.
///
/// The app's own `--features` ride along as `<app>/<feature>`: the
/// wrapper is the package cargo builds, and it depends on the app under
/// the app's package name.
fn dev_user_features_native(dir: &Path, args: &Args) -> Vec<String> {
    let mut f = vec!["dev".to_string()];
    f.extend(app_feature_specs(&project_app_name(dir), &args.features));
    f
}

/// `features` of the app package `app`, spelled for a cargo build of a
/// package that depends on it.
fn app_feature_specs(app: &str, features: &[String]) -> Vec<String> {
    features.iter().filter(|f| !f.is_empty()).map(|f| format!("{app}/{f}")).collect()
}

/// Compute the env vars the dev launcher sets on the spawned app.
///
/// - `IDEALYST_BRIDGE_PORT` (optional): pins the Robot bridge to a
///   specific port instead of letting it pick ephemeral.
/// - `IDEALYST_BRIDGE_PORT_FILE`: where the bridge writes its bound
///   port + identity JSON. Project-scoped MCP servers (cwd-anchored)
///   read this; the bridge ALSO writes `~/.idealyst/apps/<name>-<pid>.json`
///   for host-wide MCP discovery.
/// - `IDEALYST_DEV_ENDPOINT` (runtime-server mode only): the
///   `ws://host:port` URL the wrapper connects to. Set for platforms
///   whose process the CLI spawns directly (macOS / terminal / wgpu
///   sim / web-host); iOS / Android bake the URL into their build
///   manifests instead.
fn dev_env_vars(
    project_dir: &Path,
    args: &Args,
    _app_name: &str,
    _catalog_bin: Option<&Path>,
    endpoint: Option<&str>,
) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let dev_cfg = crate::dev_config::DevConfig::load(project_dir).unwrap_or_default();
    let pinned = args.bridge_port.or(dev_cfg.bridge_port);
    if let Some(p) = pinned {
        out.push(("IDEALYST_BRIDGE_PORT".to_string(), p.to_string()));
    }
    out.push((
        "IDEALYST_BRIDGE_PORT_FILE".to_string(),
        bridge_port_file(project_dir).to_string_lossy().into_owned(),
    ));
    if let Some(endpoint) = endpoint {
        out.push(("IDEALYST_DEV_ENDPOINT".to_string(), endpoint.to_string()));
    }
    // `idealyst test` marks the run as externally driven so an in-app
    // self-test stands down. A child process inherits it; an app the CLI
    // launches with an explicit environment — a remote Windows machine —
    // needs it passed along.
    if let Ok(v) = std::env::var("IDEALYST_TEST_DRIVER") {
        out.push(("IDEALYST_TEST_DRIVER".to_string(), v));
    }
    // `--app-env`: what the caller asked every app of the session to get.
    out.extend(app_env(&args.app_env, |k| std::env::var(k).ok()));
    // Advertise the dev backend's URL to native clients that read it via
    // the `server` SDK's `dev_base_url()` helper. Loopback is correct for
    // macOS / terminal / iOS-sim (they share the host's network stack);
    // run-android `adb reverse`s the port, so the device's loopback
    // reaches it too.
    // `--server-url` is an address the caller chose.
    if let Some(url) = &args.server_url {
        out.push(("IDEALYST_SERVER_URL".to_string(), url.trim_end_matches('/').to_string()));
    } else if let Ok(m) = parse_manifest(project_dir) {
        if m.app.server_bin.is_some() || m.app.server_manifest.is_some() {
            out.push((
                "IDEALYST_SERVER_URL".to_string(),
                http_url(connect_host(args.backend_host()), dev_server_port(args, &m.app)),
            ));
        }
    }
    out
}

/// The `--app-env` list as `(name, value)`: `KEY=VALUE` as given (the
/// value may itself hold `=`), a bare `KEY` from `get` (this process's
/// environment) and dropped when unset. A later entry for a name replaces
/// an earlier one.
fn app_env(specs: &[String], get: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for spec in specs {
        let pair = match spec.split_once('=') {
            Some((k, v)) => Some((k.to_string(), v.to_string())),
            None => get(spec).map(|v| (spec.clone(), v)),
        };
        if let Some((k, v)) = pair.filter(|(k, _)| !k.is_empty()) {
            out.retain(|(name, _)| *name != k);
            out.push((k, v));
        }
    }
    out
}

/// The page-global `<script>`s a browser app of this session gets, its
/// stand-in for the environment a native app inherits: the test-driver
/// flag when `idealyst test` drives the session, and the `--app-env`
/// variables. Empty when there is neither.
fn page_env_scripts(args: &Args) -> String {
    super::test::workers::page_env_html(
        std::env::var_os("IDEALYST_TEST_DRIVER").is_some(),
        &app_env(&args.app_env, |k| std::env::var(k).ok()),
    )
}

/// Whether a staged `index.html` carries page-environment `<script>`s
/// other than `expected` (this launch's [`page_env_scripts`]): it was
/// staged by a launch with a different `--app-env` or test-driver flag.
fn staged_page_env_differs(html: &str, expected: &str) -> bool {
    if !expected.is_empty() && !html.contains(expected) {
        return true;
    }
    // Set by the earlier launch, absent from this one.
    ["window.IDEALYST_APP_ENV=", "window.IDEALYST_TEST_DRIVER="]
        .iter()
        .any(|global| html.contains(global) && !expected.contains(global))
}

/// Remove a staged `index.html` whose page environment is another
/// launch's. The server starts before this session's first bundle is
/// staged and serves whatever is in `dist_web`; with the bundle's wasm
/// unchanged that page boots the app at once, on the OLD `--app-env`,
/// and `idealyst test --workers` copies it for each worker and fails to
/// find this launch's environment in it. Without the file the server
/// starts with no page and takes the one this session stages.
fn drop_staged_index_of_another_page_env(dist_web: &Path, expected: &str) {
    let index = dist_web.join("index.html");
    let Ok(html) = std::fs::read_to_string(&index) else { return };
    if staged_page_env_differs(&html, expected) {
        crate::dlog!("dev web", "the staged index.html holds another launch's page environment; removed until this build stages its own");
        let _ = std::fs::remove_file(&index);
    }
}

/// Whether `idealyst test` launched this session: it then writes the
/// [`WorkerTemplate`](super::test::workers::WorkerTemplate) a `--workers`
/// run serves its other workers from.
fn launched_by_test() -> bool {
    std::env::var(dev_events::sessions::LAUNCHED_BY_ENV).as_deref() == Ok(dev_events::sessions::LAUNCHED_BY_TEST)
}

/// What a simulator / emulator app of this session is handed: everything
/// [`dev_env_vars`] advertises, plus the robot relay URL when the session
/// hosts one (`get` reads the process environment, where `run` exported
/// it). A desktop app inherits these as a child process; a simulator or
/// device app inherits nothing, so the iOS and Android launchers deliver
/// this list explicitly (`SIMCTL_CHILD_*` plus the dev bundle's Info.plist,
/// the `io.idealyst.env` manifest meta-data), so it also survives a launch
/// from the home screen.
fn device_app_env(dir: &Path, args: &Args, get: impl Fn(&str) -> Option<String>) -> Vec<(String, String)> {
    let mut env = dev_env_vars(dir, args, "", None, None);
    if let Some(relay) = get("IDEALYST_ROBOT_RELAY_URL") {
        env.push(("IDEALYST_ROBOT_RELAY_URL".to_string(), relay));
    }
    env
}

/// Variables of [`dev_env_vars`] that name a path on the host — reachable
/// from a simulator app, which runs on the host's file system, but not from
/// an Android device.
const HOST_PATH_ENV: &[&str] = &["IDEALYST_BRIDGE_PORT_FILE"];

/// `<project>/.idealyst/bridge.port` — the per-project location the
/// running app's Robot bridge writes its bound port JSON to. Read by
/// project-scoped MCP servers (which run with cwd == project root). An
/// isolated session's is under [`project_state_dir`].
fn bridge_port_file(project_dir: &Path) -> PathBuf {
    project_state_dir(project_dir).join("bridge.port")
}

/// Resolve a stable LAN IP for this host. Used when baking
/// `IDEALYST_DEV_ENDPOINT` for builds that will run on a separate
/// device (currently only iOS, when device builds are wired up).
/// Falls back to `127.0.0.1` when no non-loopback interface is found —
/// fine for sim / emulator paths which the CLI handles separately
/// via `localhost` / `10.0.2.2`.
#[allow(dead_code)] // Wired when iOS device builds land; sim/emulator use loopback today.
fn resolve_lan_ip() -> String {
    // UDP-connect trick: bind 0.0.0.0:0, "connect" to a routable
    // address (no packets sent — UDP connect is just a routing-table
    // lookup), then read `local_addr()`. Picks whatever interface
    // the OS would route external traffic out of, which is what a
    // device on the same Wi-Fi reaches us at.
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(addr) = sock.local_addr() {
                let ip = addr.ip().to_string();
                if !ip.starts_with("127.") {
                    return ip;
                }
            }
        }
    }
    "127.0.0.1".to_string()
}

/// Project name = `[package].name` from the user's Cargo.toml. Used
/// as the `name` field on the registry's `AppEntry`. Falls back to
/// the project directory's basename if Cargo.toml parsing fails.
fn project_app_name(project_dir: &Path) -> String {
    let cargo = project_dir.join("Cargo.toml");
    if let Ok(raw) = std::fs::read_to_string(&cargo) {
        if let Ok(value) = toml::from_str::<toml::Value>(&raw) {
            if let Some(name) = value
                .get("package")
                .and_then(|p| p.get("name"))
                .and_then(|n| n.as_str())
            {
                return name.to_string();
            }
        }
    }
    project_dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "app".to_string())
}

/// Legacy registry-cleanup hook from before discovery moved to the
/// per-process `~/.idealyst/apps/<name>-<pid>.json` files (whose
/// RAII drop handles cleanup). Kept as a no-op so the call sites
/// don't all need to disappear in this diff.
fn pre_launch_clear_registry(_project_dir: &Path) {}

/// Port the CLI's own static-file dev server binds when `--port` is
/// omitted. Only reachable on projects that declare no server — a
/// full-stack session has no static-file server of its own and falls
/// back to `[package.metadata.idealyst.app].server_port` instead.
pub const DEFAULT_WEB_PORT: u16 = 8080;
const DEFAULT_SSR_PORT: u16 = 8081;
const DEFAULT_STATIC_PORT: u16 = 8082;

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Project directory. Defaults to the current directory.
    #[arg(default_value = ".")]
    pub dir: PathBuf,

    /// Build + run the user's `app()` on each platform itself, with its
    /// own file-watcher loop. The default mode; the flag names it
    /// explicitly, which overrides `local = false` in the project's
    /// `[package.metadata.idealyst.dev]`.
    ///
    /// On web the page runs the app as wasm, and each save lands in one
    /// of three tiers. A literal edit inside a `ui!` body is an overlay
    /// patch: no compiler, applied in milliseconds. A function-body edit
    /// is a wasm hot patch: applied in seconds, with page state kept. A
    /// shape change (a signature, a struct, a new item) rebuilds the
    /// bundle and reloads the page, which resets page state. Native
    /// platforms rebuild and relaunch the app on every save. See
    /// `docs/hot-reload.md`.
    //
    // Parsed, it says only whether the flag was given. `run` settles it
    // to the session's mode before anything reads it
    // (`apply_project_config` / `resolve_mode_unconfigured`): `true`
    // unless `--runtime-server` or the configuration chose the sidecar.
    #[arg(long, conflicts_with = "runtime_server")]
    pub local: bool,

    /// Run through the runtime-server sidecar instead of local mode: a
    /// single dev process holds the user's reactive tree and every
    /// platform client connects to it over WebSocket. Saves land in the
    /// same three tiers as local mode, on every platform at once.
    /// `local = false` in `[package.metadata.idealyst.dev]` makes it the
    /// project's default.
    #[arg(long)]
    pub runtime_server: bool,

    /// Accepted no-op alias: runtime v2 is the only runtime, so every
    /// dev session already runs on it. Kept so existing invocations,
    /// scripts, and CI files don't break (see `crate::core_mode`).
    ///
    /// In runtime-server mode the sidecar mounts the app
    /// through a per-session `World` + scene `realize`
    /// (`dev_server::sidecar::run_newcore`); the wire protocol is
    /// unchanged, so clients are identical. Saves apply in three tiers
    /// — literal, body, shape — see `docs/hot-reload.md`. In local
    /// mode (the default) each platform wrapper boots its own `newcore` entry; on web
    /// the same three tiers apply, a body edit landing as a wasm hot
    /// patch with page state kept.
    #[arg(long)]
    pub new_core: bool,

    /// Rejected with a pointer to `docs/migrating-to-runtime-v2.md`: there
    /// is no other runtime to select, and silently ignoring the flag would
    /// let code written for the removed semantics diverge at runtime
    /// instead (`crate::core_mode`).
    #[arg(long)]
    pub old_core: bool,

    /// Build and run the web target.
    #[arg(long)]
    pub web: bool,

    /// Web, local mode only: premint static styles on every dev rebuild —
    /// the dev loop serves the same premint bundle `idealyst build --web
    /// --premint` ships (dump-emitted `pkg/premint.css`, wasm compiled
    /// with `--cfg idealyst_premint`, the stylesheet `<link>` spliced
    /// into served HTML). Use it to exercise the premint attach paths
    /// live: the minted-class guard's once-per-class console warning
    /// fires here for any sheet the dump's crawl missed. Not with
    /// `--runtime-server` (runtime-server mode resolves styles server-side, so
    /// there is nothing to premint client-side). Each rebuild re-runs
    /// the native style dump. Composes with `dev --ssr`: the SSR wrapper
    /// is built with the same premint cfgs, stamps the same classes, and
    /// links the dump's premint.css from every served page.
    #[arg(long)]
    pub premint: bool,

    /// Web, local mode only: premint AND compile the style engine out —
    /// the strict verification loop for `--premint-only` deploys. Any
    /// style the dump's crawl missed panics in the browser on the
    /// interaction that reaches it, exactly as the shipped po bundle
    /// would. Implies `--premint`.
    #[arg(long)]
    pub premint_only: bool,

    /// Web, local mode only: premint and log every style that still
    /// falls through to the live engine (`[premint-report] …` console
    /// lines). Implies `--premint`.
    #[arg(long)]
    pub premint_report: bool,

    /// Web, local mode only: how much debug info each rebuild's wasm
    /// carries. `line-tables` (default) keeps panic traces mapping to
    /// source lines while dropping the DWARF for locals and types, which
    /// on a large app is most of the module — and every byte is
    /// re-packaged and re-compiled by the browser on each reload. `full` restores cargo's `debug = 2`; `none` drops it.
    // `Option`: telling "the flag was given" from "nobody said" is what lets a
    // project's configuration fill it and a differing flag warn
    // (`apply_project_config`). Filled before anything reads it.
    #[arg(long)]
    pub debuginfo: Option<String>,

    /// Web only, debug builds only: how much CPU each rebuild spends
    /// optimizing. `optimized` (default) keeps workspace members at the
    /// workspace's own `[profile.dev]` and dependencies at `opt-level =
    /// 3`; `fast` drops the app and every framework crate to `0` and
    /// dependencies to `1`.
    ///
    /// `fast` cuts the cargo half but produces a ~37% larger module, and
    /// the packaging passes are O(module size) and run on every
    /// rebuild — so with incremental compilation on (cargo's default) it
    /// is a net LOSS end-to-end, on framework-crate and leaf edits alike.
    /// Reach for it when incremental is off (`CARGO_INCREMENTAL=0`, or
    /// right after a `cargo clean`), where a framework-crate edit
    /// measured 7.3s under `fast` vs 14.2s under `optimized`. Release
    /// builds set their own posture and ignore this.
    #[arg(long)]
    pub dev_opt: Option<String>,

    /// Ignore `[package.metadata.idealyst.dev]`: only the flags on this
    /// command line choose the build. It warns as any flag does when that
    /// differs from the configuration. See "Configuring the build" in
    /// docs/hot-reload.md.
    #[arg(long)]
    pub no_config: bool,

    /// Web, local mode only: run the `wasm-split` pass on every rebuild,
    /// the way a release build does. OFF by default: lazy loading is a
    /// deploy-time optimization, and in dev the splitter is a fixed cost
    /// per save that scales with the whole module. `#[component(lazy)]`
    /// boundaries keep working without it — their bodies stay in the
    /// main bundle and their loaders resolve immediately, so `loading`
    /// flashes for a microtask instead of a fetch. Turn it on to
    /// exercise the real chunk boundaries before a release.
    #[arg(long, conflicts_with = "no_split")]
    pub split: bool,

    /// Hidden no-op: dev builds don't split unless `--split` is passed.
    #[arg(long, hide = true)]
    pub no_split: bool,

    /// Web, local mode only: build a lean bundle for a session nobody
    /// edits, the build `idealyst test` asks for. The hot-patch tier is
    /// off (no `hot-reload` feature, no function promoted into the table,
    /// so the linker drops dead code), the wasm carries no debug info
    /// (`--debuginfo none`) and is served without its `name` section.
    /// Panic messages keep their `file:line`; browser stack frames show
    /// `wasm-function[N]` instead of names. A save still rebuilds, in
    /// full. See "The lean test build" in docs/robot.md.
    #[arg(long, conflicts_with = "debuginfo")]
    pub lean: bool,

    /// Build the app optimized for running, not for rebuilding: the
    /// project's dependencies at `opt-level = 3` and its own workspace
    /// crates at LEVEL (0–3, default 1), for the web wasm and the
    /// full-stack server alike. Debug assertions and overflow checks stay
    /// as the dev profile has them; the server keeps line tables, so a
    /// panic still names its `file:line`. Each build goes to a target
    /// directory of its own (the server's `idealyst-dev-server-opt<LEVEL>`),
    /// so the dependencies compile optimized once and only the app's own
    /// crates rebuild after an edit. `--optimized` or `--optimized=2`;
    /// `idealyst test --optimized` passes it.
    /// Overrides `--dev-opt` and `dev_opt` in dev.toml for the web build.
    #[arg(
        long,
        value_name = "LEVEL",
        num_args = 0..=1,
        default_missing_value = "1",
        require_equals = true,
        value_parser = clap::value_parser!(u8).range(0..=3),
        conflicts_with = "dev_opt"
    )]
    pub optimized: Option<u8>,

    /// EXPERIMENTAL hot-patch tiers, off by default. Anything a tier
    /// cannot prove safe rebuilds as it does without the flag.
    ///
    /// - Web, local mode: hot patch a save that only ADDS items — a new
    ///   helper and its first call, a new `#[component]`, a type with its
    ///   impls, a name added to an import list — instead of rebuilding
    ///   every crate above the edit. Each such patch is checked from
    ///   source and again after it compiles. See "Adding items" in
    ///   docs/hot-reload.md.
    /// - Full-stack server, arm64 macOS or Linux: a body edit in a crate
    ///   the server is built from patches the running server in place
    ///   instead of rebuilding and respawning it. See "The server is
    ///   patched in place" in docs/hot-reload.md.
    ///
    /// To arm only one: `--experimental-server-patch`,
    /// `--experimental-web-additive`.
    #[arg(long)]
    pub experimental_build: bool,

    /// EXPERIMENTAL: only the full-stack server half of
    /// `--experimental-build`. A body edit patches the running server in
    /// place; a save on the web side that only adds items still rebuilds.
    #[arg(long)]
    pub experimental_server_patch: bool,

    /// EXPERIMENTAL: only the web half of `--experimental-build`. In
    /// local mode, a save that only adds items is hot patched instead of
    /// rebuilt; every server save still rebuilds and respawns the server.
    #[arg(long)]
    pub experimental_web_additive: bool,

    /// Do not act on saves as they happen. Every watcher of the session
    /// (the web bundle, a full-stack server, the runtime-server host,
    /// app icons) queues them, and a rebuild request applies the queue
    /// as one save — through the same patch-or-rebuild decision a save
    /// takes. Request one with `r` in the panel, or from an agent through
    /// the session's control endpoint (`idealyst mcp`'s `dev_session` `rebuild`).
    /// A request also applies a save the watcher has not reported yet, and
    /// with nothing to apply it forces a rebuild.
    #[arg(long)]
    pub no_watch: bool,

    /// Do not open the default browser at the web URL. The session is
    /// otherwise the same, and the URL is still logged.
    #[arg(long)]
    pub no_open: bool,

    /// Disable the Robot bridge in dev mode. By DEFAULT `idealyst dev` hosts a
    /// `robot-relay` and wires the launched app to dial it (web-local injects
    /// the URL; desktop-native apps inherit it), so the MCP server / inspector /
    /// evaluators can introspect the running app on every platform the same way.
    /// A web page dials the relay on its own origin (`/__idealyst/relay`,
    /// proxied by the dev web server or a `server::router()` app), so in a
    /// devcontainer forwarding the app's port is enough for a host browser.
    /// Pass this for a leaner dev session with no robot transport.
    #[arg(long)]
    pub no_robot: bool,

    /// Cargo features to turn on in the app crate, comma-separated
    /// (`--features vello,beta`), as `cargo build --features` would.
    /// They reach wherever the app's code is compiled: the native
    /// wrappers (as `<app>/<feature>`), the local web and SSR bundles,
    /// and the runtime-server sidecar. The browser bundle in
    /// runtime-server mode runs none of the app's code and gets none.
    #[arg(long, value_delimiter = ',')]
    pub features: Vec<String>,

    /// Open the Inspector on this app in the browser. The Inspector server
    /// (the same one `idealyst inspect` runs) is hosted in this process for
    /// the session, unless one is already running on its port, in which
    /// case that one is reused. With the robot relay active (local mode) the
    /// page opens straight on this app; otherwise it opens on the app list.
    #[arg(long)]
    pub inspect: bool,

    /// Build the project's server into the workspace's own `target/`
    /// instead of an isolated `target/idealyst-dev-server/`, so the dev
    /// server, `cargo test` and `cargo check` share one copy of every
    /// dependency and warm each other.
    ///
    /// The isolated default exists so an IDE's background `cargo check`
    /// cannot hold the dev server's rebuild on the build lock. On an
    /// unattended box that lock is a feature: it serialises the only
    /// two builds in the tree instead of letting them run concurrently
    /// into swap. Use this there; keep the default on a laptop.
    #[arg(long)]
    pub shared_target: bool,

    /// The project's server (`server_bin` / `server_manifest`) already runs
    /// elsewhere, in a container or another terminal: don't build or start
    /// it. Apps still get `IDEALYST_SERVER_URL`, at `--port` or the manifest's
    /// `server_port` on this machine; `--server-url` names another address.
    /// Not with `--web`, whose page the server serves.
    #[arg(long)]
    pub no_server: bool,

    /// The address of the project's server, for apps to call: advertised as
    /// `IDEALYST_SERVER_URL`, and no server is built or started
    /// (`--no-server`). A simulator or emulator app reaches a loopback
    /// address of this machine as is.
    #[arg(long, value_name = "URL")]
    pub server_url: Option<String>,

    /// Run beside this project's own session instead of being refused by
    /// it: everything the session writes moves under `isolated/<KEY>/` —
    /// its cargo target dirs and wrappers (`target/isolated/<KEY>/`, the
    /// server's build included), its log, lock and metrics, the staged web
    /// bundle, and its `.idealyst/isolated/<KEY>/` port, relay and event
    /// files, screenshots and headless-browser profiles —
    /// so its builds cannot race the other session's. The cost is its own
    /// build cache: the first isolated session of a key builds cold, later
    /// ones of the same key are warm.
    ///
    /// For a test runner (or an agent) beside a developer's session: give
    /// it a stable key (`--isolated test`) and its own ports (`--port`;
    /// `--ssr-port`/`--static-port` for those shapes). One session per key
    /// per project. Not with `--web` on a project without a server
    /// (`server_bin` / `server_manifest`): that shape serves the project's
    /// own `index.html` and `pkg/`, which a second session would restage.
    /// A simulator or emulator app keeps its bundle id, so run the
    /// isolated session on another platform or another simulator
    /// (`--simulator`).
    #[arg(long, value_name = "KEY")]
    pub isolated: Option<String>,

    /// Launch a headless Chromium at the served web URL so the app runs (and
    /// dials the robot relay) without any display. AUTO-enabled when the
    /// relay is active and no display is present (container/CI/SSH) — this
    /// flag forces it on even with a display. Its profile is
    /// `.idealyst/headless-client-profile-<port>` and its stderr goes to the
    /// `.log` beside it; a browser that exits on launch is reported in the
    /// session log. `IDEALYST_BROWSER` picks the browser; on Linux it runs
    /// with `--no-sandbox --disable-dev-shm-usage`; `IDEALYST_CHROME_ARGS`
    /// adds arguments (whitespace-separated, quotes keep spaces).
    #[arg(long)]
    pub headless_client: bool,

    /// Never launch the headless web client (overrides the auto behavior
    /// and `--headless-client`).
    #[arg(long)]
    pub no_headless_client: bool,

    /// Where the Robot `screenshot` verb saves PNGs (the relay writes them
    /// host-side; a browser tab / device can't). Default:
    /// `<project>/.idealyst/screenshots/`.
    #[arg(long, value_name = "PATH")]
    pub screenshot_dir: Option<PathBuf>,

    /// Build and run on the iOS simulator.
    #[arg(long)]
    pub ios: bool,

    /// `--ios` only: the simulator to run on, by name (as listed by
    /// `xcrun simctl list devices`, e.g. "iPad Pro 13-inch (M4)") or UDID.
    /// Booted if it isn't running. Defaults to the first booted iOS
    /// simulator, else the first iPhone on the newest runtime. The chosen
    /// simulator is printed before the build, along with any other booted
    /// ones it passed over.
    #[arg(long, value_name = "NAME|UDID")]
    pub simulator: Option<String>,

    /// `--android` only: the device to run on, by AVD name (as listed by
    /// `emulator -list-avds`, e.g. `Pixel_8_API_35`) or adb serial
    /// (`emulator-5556`, a USB device's serial). Used even when other
    /// devices are online; an AVD that isn't running is booted. Defaults
    /// to the first online device, else a Pixel-shaped AVD.
    #[arg(long, value_name = "AVD|SERIAL")]
    pub emulator: Option<String>,

    /// Hand the app an environment variable, on every platform:
    /// `KEY=VALUE`, or a bare `KEY` to pass this process's own value of
    /// `KEY` (skipped when unset). Repeatable. A desktop app gets it in its
    /// environment, a simulator app as `SIMCTL_CHILD_KEY`, an Android app
    /// through the APK's `io.idealyst.env` meta-data (a value containing `;`
    /// cannot be carried there), the runtime-server sidecar in its
    /// environment, and a browser page as `window.IDEALYST_APP_ENV.KEY`.
    /// The app's server and jobs worker are not affected: they inherit
    /// this process's environment as always.
    #[arg(long = "app-env", value_name = "KEY[=VALUE]")]
    pub app_env: Vec<String>,

    /// Build and run on the Android emulator.
    #[arg(long)]
    pub android: bool,

    /// Build and run as a native macOS app (AppKit-backed via
    /// `host-appkit` + `backend-macos`).
    #[arg(long)]
    pub macos: bool,

    /// Build and run as a TTY app (crossterm-backed via
    /// `host-terminal` + `backend-terminal`). Takes over the current
    /// terminal — incompatible with `--web` / `--all` in the same
    /// session because both want stdout.
    #[arg(long)]
    pub terminal: bool,

    /// Build and run as a native Linux GTK4 app (`host-gtk` +
    /// `backend-linux`). Local-mount only for now — no runtime-server
    /// hot-reload, so source edits require a rebuild + relaunch.
    #[arg(long)]
    pub linux: bool,

    /// Draw with the framework's GPU renderer (`render-wgpu`) instead of
    /// the platform's widgets. A modifier on a native target:
    /// `--macos --gpu`, `--ios --gpu`, `--android --gpu`; bare `--gpu`
    /// means the desktop you're on (macOS only for now). Other targets are
    /// refused with the reason. The app is rebuilt and restarted on each
    /// save (no hot reload), and the Robot reaches it like any native app.
    #[arg(long)]
    pub gpu: bool,

    /// Build and run as a native Windows Win32 app (`host-win32` +
    /// `backend-windows`). Local-mount only for now — no runtime-server
    /// hot-reload, so source edits require a rebuild + relaunch.
    #[arg(long)]
    pub windows: bool,

    /// Launch every platform the host can build for in parallel —
    /// web + android always; ios + macos additionally on darwin.
    /// Targets that fail to launch don't abort the others. Useful
    /// for a side-by-side comparison of every backend at once.
    #[arg(long)]
    pub all: bool,

    /// Serve the project as a server-side-rendered site with hydration
    /// at `--ssr-port` (default 8081). Builds a native SSR binary that
    /// renders `app()` per request, emitting the boot `<script>` so the
    /// live web bundle adopts the server DOM. Requires the wasm bundle
    /// to be staged (build automatically; suppressed with `--no-build`).
    /// Can stack with `--web` (static-file server on `--port`) and
    /// `--static` (no-hydration variant on `--static-port`).
    #[arg(long)]
    pub ssr: bool,

    /// Serve the project as pure server-side-rendered HTML (no
    /// hydration, no `<script>`) at `--static-port` (default 8082).
    /// Useful for SEO / unfurls / static previews — the page is exactly
    /// what the server paints, with no client takeover.
    #[arg(long = "static")]
    pub static_only: bool,

    /// HTTP port for the dev session's web server.
    ///
    /// On a project with no server declared this is the CLI's own
    /// static-file server (overrides dev.toml port, default 8080). On a full-stack project
    /// (`server_bin` / `server_manifest`) the project's own server
    /// serves the bundle and the API same-origin, and `--port`
    /// overrides `[app].server_port` for it — including the
    /// `IDEALYST_SERVER_URL` advertised to native clients and the jobs
    /// worker. Unset: the manifest's `server_port` stands (3000 when the
    /// manifest declares a server but no `server_port`; 8080 is only the
    /// default of the CLI's own static-file server).
    // `Option` rather than a clap `default_value_t`: a default erases
    // "the user picked a port" from "nobody said anything," and the
    // full-stack path needs that distinction to know whether to fall
    // back to `[app].server_port` (see [`dev_server_port`]). While this
    // was a defaulted `u16`, the ONLY reader was the CLI's static-file
    // server — which a full-stack session never starts — so `--port`
    // was silently ignored whenever a client and an API ran together.
    #[arg(long, value_name = "PORT")]
    pub port: Option<u16>,

    /// Full-stack sessions: a fixed port for the page's dev stream
    /// (livereload, patches, the build badge), bound on every interface
    /// inside a container. Overrides `stream_port` in `dev.toml`.
    ///
    /// Only needed when the project's server does not proxy
    /// `/__idealyst/*` (one built on the framework's `server::router()`
    /// does, and the page uses its own origin). Without either the stream
    /// is on a random loopback port, which a devcontainer does not
    /// forward; `idealyst configure devcontainer` forwards this one.
    #[arg(long, value_name = "PORT")]
    pub stream_port: Option<u16>,

    /// HTTP port for `--ssr`. Overrides dev.toml ssr_port (default 8081).
    #[arg(long, value_name = "PORT")]
    pub ssr_port: Option<u16>,

    /// HTTP port for `--static`. Overrides dev.toml static_port (default 8082).
    #[arg(long, value_name = "PORT")]
    pub static_port: Option<u16>,

    /// Bind host for web, SSR, static and full-stack servers. Overrides dev.toml host.
    /// Defaults to 0.0.0.0 for CLI-hosted web servers and container app servers,
    /// and 127.0.0.1 for native full-stack app servers.
    #[arg(long)]
    pub host: Option<String>,

    /// Pin the Robot bridge to a specific port on the launched app.
    /// Overrides `dev.toml` and the default (ephemeral). Use when an
    /// external tool needs a stable target; otherwise omit and let
    /// the bridge pick a free port. The app registers itself in
    /// `~/.idealyst/apps/` (and `.idealyst/robot.json`), which the MCP
    /// server scans to find it; the port is also written to
    /// `.idealyst/bridge.port` for other tools.
    #[arg(long, value_name = "PORT")]
    pub bridge_port: Option<u16>,

    /// Pin the dev session's Robot relay — the TCP bridge the MCP server
    /// and the Inspector connect to — to this port. Overrides
    /// `robot_port` in `dev.toml`; default random. Bound on every
    /// interface inside a container (forward it to drive the app from the
    /// host), loopback outside one. Also writes
    /// `<project>/.idealyst/robot.json` so an MCP server on the host finds
    /// it. Falls back to a random port, with a warning, when taken.
    #[arg(long, value_name = "PORT")]
    pub robot_port: Option<u16>,

    /// Pin the session control endpoint. Overrides dev.toml control_port.
    /// Falls back to a random loopback port if the requested port is busy.
    #[arg(long, value_name = "PORT")]
    pub control_port: Option<u16>,

    /// Pin the session event stream. Overrides dev.toml events_port.
    /// Falls back to a random loopback port if the requested port is busy.
    #[arg(long, value_name = "PORT")]
    pub events_port: Option<u16>,

    /// Web only: skip the initial build and just start the static
    /// server. Use when `pkg/` is already up to date.
    #[arg(long)]
    pub no_build: bool,

    /// Show the session as a live status panel instead of scrolling
    /// lines: one row per target (watching, deciding, building with a
    /// cargo progress bar, patched, reloaded, error), the last saves
    /// with their tier and time, and the full log a key away. Keys:
    /// `r` rebuild, `l` log pane, `e` expand the last error, `c` clear,
    /// `q` quit. The panel is an idealyst app on the framework's own
    /// terminal backend.
    ///
    /// `IDEALYST_DEV_UI=panel|plain` overrides this flag either way.
    /// Ignored (with one line saying why) when stderr is not a TTY —
    /// CI and piped runs keep plain lines — or with `--terminal`, which
    /// needs the terminal itself. Everything the panel hides is in the
    /// session log, `target/idealyst/<package>/dev.log`.
    #[arg(long)]
    pub interactive: bool,

    /// Also write every session event as one JSON object per line to
    /// stdout (`--events json`). The hook for editors and tools; see
    /// `docs/hot-reload.md#watching-a-session` for the vocabulary. Not
    /// with the interactive panel, which paints on stdout — use
    /// `--events-file` there.
    #[arg(long, value_name = "FORMAT", value_parser = ["json"])]
    pub events: Option<String>,

    /// Write every session event as JSON lines to this file (created
    /// fresh each session), in any UI mode.
    #[arg(long, value_name = "PATH")]
    pub events_file: Option<PathBuf>,

    /// Record what every save cost, for finding out why one rebuild takes
    /// seconds and the next takes minutes. Each save (and the initial
    /// build) becomes one record: the files saved and their kind, the tier
    /// the watcher chose and why, each build stage's time, and — for a
    /// rebuild — every crate cargo recompiled with its compile time and
    /// cargo's own reason it was dirty, with the root causes (a changed
    /// file, a features or flags change, a first build at a new hash) set
    /// apart from the crates rebuilt only because a dependency was.
    ///
    /// Appended, across sessions, to
    /// `target/idealyst/<package>/build-metrics.md` (to read) and
    /// `build-metrics.jsonl` (the same records as JSON). Per-crate times
    /// cover the builds the session runs through cargo itself: the web
    /// bundle, a full-stack server and the runtime-server sidecar. Native
    /// targets' records have their stages only. See "Build metrics" in
    /// docs/hot-reload.md.
    #[arg(long)]
    pub metrics: bool,

    /// `--metrics`, plus each save's diff against what the file held at
    /// the previous save (or when the session started watching it). Keeps
    /// a copy of every watched text file in memory for the session.
    #[arg(long)]
    pub metrics_diffs: bool,

    /// Print the JSON Schema of the event objects (`--events`,
    /// `--events-file`, `/__idealyst/events`, the page's `dev-state`,
    /// hook stdin) and exit. The schema is versioned: within one major
    /// version, changes are additive only.
    #[arg(long)]
    pub events_schema: bool,
}

/// Run the source linter over the project and print human findings to
/// stderr. Advisory: never fails the dev command (see call site).
fn ambient_lint_pass(dir: &Path) {
    let Ok(loaded) = lint::Config::discover(dir) else { return };
    let run = lint::lint_path(dir, &loaded.config);
    if run.diagnostics.is_empty() {
        return;
    }
    let mut out = Vec::new();
    if lint::report::human(&run, &mut out, false).is_ok() {
        crate::dlog!(
            "dev",
            "lint found {} issue(s) (advisory — `idealyst lint` for details):",
            run.diagnostics.len()
        );
        let reporter = dev_events::global();
        for line in String::from_utf8_lossy(&out).lines() {
            reporter.output("lint", line);
        }
    }
}

/// A cache-affecting flag that differs from the project's configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ConfigDifference {
    /// As typed: `--debuginfo full`.
    flag: String,
    /// What the configuration says, default included: `line-tables`.
    configured: String,
    /// The key to set: `debuginfo`.
    key: &'static str,
}

impl ConfigDifference {
    /// The warning, naming what it costs. `web`: the session builds the web
    /// bundle, whose directory is keyed on these settings.
    fn warning(&self, web: bool) -> String {
        let cost = if web {
            "This builds in a separate directory (a full dependency rebuild); the configured build's \
             directory is kept, and the next plain `idealyst dev` finds it warm."
        } else {
            "This builds with other settings than the configured build."
        };
        format!(
            "`{}` differs from this project's configuration (`{}`). {cost} Set `{}` in \
             [package.metadata.idealyst.dev] to make it permanent.",
            self.flag, self.configured, self.key,
        )
    }
}

/// Fill `args` from the project's configuration, and say which flags differ.
///
/// A flag on the command line wins, as it would in cargo: `--features` replaces
/// the configured list, and a boolean flag turns on what the configuration
/// leaves off. `--no-config` is the way to turn off what it turns on. Settings
/// nobody gave stay at the framework's defaults. Behaviour flags (platform
/// filters, ports, `--no-watch`, `--metrics`, `--interactive`) do not affect
/// the build's cache and are not compared. `experimental_build` is read but
/// not compared for the same reason.
fn apply_project_config(args: &mut Args, config: &crate::dev_config::ProjectBuildConfig) -> Result<Vec<ConfigDifference>> {
    let mut differences = Vec::new();
    let flags_only = args.no_config;

    // The configured value of each, default included, in the CLI's spelling.
    let configured_debuginfo = config.debuginfo.as_deref().unwrap_or("line-tables");
    let configured_dev_opt = config.dev_opt.as_deref().unwrap_or("optimized");
    build_web::DebugInfo::from_cli(configured_debuginfo)
        .context("`debuginfo` in [package.metadata.idealyst.dev]")?;
    build_web::DevOpt::from_cli(configured_dev_opt).context("`dev_opt` in [package.metadata.idealyst.dev]")?;

    match &args.debuginfo {
        Some(flag) => {
            if build_web::DebugInfo::from_cli(flag)? != build_web::DebugInfo::from_cli(configured_debuginfo)? {
                differences.push(ConfigDifference {
                    flag: format!("--debuginfo {flag}"),
                    configured: configured_debuginfo.to_string(),
                    key: "debuginfo",
                });
            }
        }
        None if flags_only => {
            if build_web::DebugInfo::from_cli(configured_debuginfo)? != build_web::DebugInfo::default() {
                differences.push(ConfigDifference {
                    flag: "--no-config".into(),
                    configured: format!("debuginfo = {configured_debuginfo}"),
                    key: "debuginfo",
                });
            }
        }
        None => args.debuginfo = Some(configured_debuginfo.to_string()),
    }
    match &args.dev_opt {
        Some(flag) => {
            if build_web::DevOpt::from_cli(flag)? != build_web::DevOpt::from_cli(configured_dev_opt)? {
                differences.push(ConfigDifference {
                    flag: format!("--dev-opt {flag}"),
                    configured: configured_dev_opt.to_string(),
                    key: "dev_opt",
                });
            }
        }
        None if flags_only => {
            if build_web::DevOpt::from_cli(configured_dev_opt)? != build_web::DevOpt::default() {
                differences.push(ConfigDifference {
                    flag: "--no-config".into(),
                    configured: format!("dev_opt = {configured_dev_opt}"),
                    key: "dev_opt",
                });
            }
        }
        None => args.dev_opt = Some(configured_dev_opt.to_string()),
    }

    let configured_features = config.features.clone().unwrap_or_default();
    let set = |list: &[String]| -> std::collections::BTreeSet<String> {
        list.iter().filter(|f| !f.is_empty()).cloned().collect()
    };
    if args.features.is_empty() && !flags_only {
        args.features = configured_features.clone();
    } else if set(&args.features) != set(&configured_features) {
        differences.push(ConfigDifference {
            flag: if args.features.is_empty() {
                "--no-config".to_string()
            } else {
                format!("--features {}", args.features.join(","))
            },
            configured: format!("[{}]", configured_features.join(", ")),
            key: "features",
        });
    }

    resolve_mode(args, config.local, flags_only, &mut differences);
    let mut flag = |on: &mut bool, name: &'static str, key: &'static str, configured: Option<bool>| {
        let configured = configured.unwrap_or(false);
        if *on && !configured {
            differences.push(ConfigDifference { flag: name.to_string(), configured: format!("{key} = false"), key });
        } else if !*on && configured {
            if flags_only {
                differences.push(ConfigDifference { flag: "--no-config".to_string(), configured: format!("{key} = true"), key });
            } else {
                *on = true;
            }
        }
    };
    flag(&mut args.premint, "--premint", "premint", config.premint);
    flag(&mut args.premint_only, "--premint-only", "premint_only", config.premint_only);
    flag(&mut args.premint_report, "--premint-report", "premint_report", config.premint_report);
    flag(&mut args.split, "--split", "split", config.split);
    flag(&mut args.no_robot, "--no-robot", "no_robot", config.no_robot);
    // No comparison: it decides what a save may do, and no cargo flag or
    // target dir moves with it.
    if !flags_only && config.experimental_build == Some(true) {
        args.experimental_build = true;
    }
    Ok(differences)
}

/// Settle `args.local` from the two mode flags and the configured `local`.
///
/// Local is the default, so this is not the plain `flag` rule: `--local`
/// and `--runtime-server` each name a side, and either one that disagrees
/// with the configuration (default included) warns and wins. `--no-config`
/// falls back to the default, and warns when the table chose the sidecar.
fn resolve_mode(args: &mut Args, configured: Option<bool>, flags_only: bool, differences: &mut Vec<ConfigDifference>) {
    let configured_local = configured.unwrap_or(true);
    let (local, flag) = if args.runtime_server {
        (false, Some("--runtime-server"))
    } else if args.local {
        (true, Some("--local"))
    } else if flags_only {
        (true, Some("--no-config"))
    } else {
        (configured_local, None)
    };
    if let Some(flag) = flag {
        if local != configured_local {
            differences.push(ConfigDifference {
                flag: flag.to_string(),
                configured: format!("local = {configured_local}"),
                key: "local",
            });
        }
    }
    args.local = local;
}

/// `args.local` for a project with no `[package.metadata.idealyst.dev]`:
/// local unless `--runtime-server`, with nothing to compare against.
fn resolve_mode_unconfigured(args: &mut Args) {
    args.local = !args.runtime_server;
}

/// The arguments of this session with every cache-affecting setting taken from
/// the configuration alone: what a plain `idealyst dev` of the project builds,
/// whatever flags this one was given.
fn configured_args(args: &Args, config: &crate::dev_config::ProjectBuildConfig) -> Result<Args> {
    let mut configured = args.shallow_clone();
    configured.no_config = false;
    configured.debuginfo = None;
    configured.dev_opt = None;
    configured.features = Vec::new();
    configured.local = false;
    configured.runtime_server = false;
    configured.premint = false;
    configured.premint_only = false;
    configured.premint_report = false;
    configured.split = false;
    configured.no_robot = false;
    apply_project_config(&mut configured, config)?;
    Ok(configured)
}

/// Keep the directory a plain `idealyst dev` of this project builds in from
/// being retired by this session, whose flags may have moved its build slot
/// elsewhere ([`dev_reload::protect_configured_build`]). A project with no
/// configuration only has any earlier protection dropped.
fn protect_configured_web_build(
    dir: &Path,
    args: &Args,
    source: &build_ios::FrameworkSource,
    wire: bool,
) -> Result<()> {
    let options = |a: &Args, wire: bool| {
        full_stack_bundle_options(a, source, PathBuf::new(), None, None, wire.then_some(0))
    };
    let session = options(args, wire)?;
    let configured = match crate::dev_config::ProjectBuildConfig::load(dir)? {
        Some(config) => {
            let configured = configured_args(args, &config)?;
            Some(options(&configured, !configured.local)?)
        }
        None => None,
    };
    dev_reload::protect_configured_build(dir, configured.as_ref(), &session);
    Ok(())
}

impl Args {
    fn apply_listener_config(&mut self, cfg: &crate::dev_config::DevConfig, app: &build_ios::AppMetadata) {
        if app.server_bin.is_none() && app.server_manifest.is_none() {
            self.port = self.port.or(cfg.port);
        }
        self.ssr_port = self.ssr_port.or(cfg.ssr_port);
        self.static_port = self.static_port.or(cfg.static_port);
        if self.host.is_none() {
            self.host = cfg.host.clone();
        }
    }

    fn session_ports(&self, cfg: &crate::dev_config::DevConfig) -> (Option<u16>, Option<u16>) {
        (self.control_port.or(cfg.control_port), self.events_port.or(cfg.events_port))
    }

    fn web_host(&self) -> &str {
        self.host.as_deref().unwrap_or("0.0.0.0")
    }

    fn backend_host(&self) -> &str {
        self.host.as_deref().unwrap_or_else(|| {
            if in_container() { "0.0.0.0" } else { "127.0.0.1" }
        })
    }
}

pub fn run(mut args: Args) -> Result<()> {
    if args.events_schema {
        println!("{}", serde_json::to_string_pretty(&dev_events::json_schema())?);
        return Ok(());
    }
    let dir = crate::framework_source::abs_project_dir(&args.dir)?;

    let dev_config = crate::dev_config::DevConfig::load(&dir)?;

    // Before anything reads a build setting. Absent, the flags and their
    // defaults stand, with nothing to compare them with.
    let config_differences = match crate::dev_config::ProjectBuildConfig::load(&dir)? {
        Some(config) => apply_project_config(&mut args, &config)?,
        None => {
            resolve_mode_unconfigured(&mut args);
            Vec::new()
        }
    };

    // Before anything resolves a path: every target dir, wrapper root,
    // staging dir and log below moves under `isolated/<key>/`.
    if let Some(key) = &args.isolated {
        build_ios::set_session_isolation(key)?;
    }
    // Before the server's target dir resolves: `--optimized` builds it in a
    // dir of its own.
    set_server_opt_level(args.optimized);

    // One core: `--new-core` is a no-op, `--old-core` is a hard error.
    crate::core_mode::validate_flags(args.new_core, args.old_core)?;

    // Premint dev mode renders in the browser from a locally-built wasm
    // bundle; runtime-server mode resolves styles server-side and streams
    // them over the wire, so there is nothing client-side to premint —
    // refuse the pair rather than silently ignoring the flags.
    if (args.premint || args.premint_only || args.premint_report) && !args.local {
        anyhow::bail!(
            "--premint/--premint-only/--premint-report need local mode: the runtime-server \
             dev mode resolves styles server-side, so the premint attach paths never run. \
             Retry without `--runtime-server` (or with `--local` when the project sets \
             `local = false`)."
        );
    }

    // Resolve the active target set. Explicit flags win; if none are
    // passed, fall back to the manifest's `targets`. We parse the
    // manifest either way so the user sees the same error message
    // shape ("missing targets") regardless of how they invoked.
    let manifest = parse_manifest(&dir)?;
    args.apply_listener_config(&dev_config, &manifest.app);
    let active_targets = resolve_targets(&args, &manifest.app.targets)?;
    if let Some(why) = server_flags_refused(&args, &active_targets) {
        anyhow::bail!(why);
    }
    if let Some(why) = isolation_refused(&args, &manifest, &active_targets) {
        anyhow::bail!(why);
    }
    let log_path = session_log_path(&dir, &manifest);
    // Before the session log is opened (a running session is writing it)
    // and before anything builds. Held for the rest of `run`.
    let _claim = crate::dev_control::claim_dir(
        &dir,
        &log_path.with_file_name("dev.lock"),
        dev_events::sessions::registry_dir().as_deref(),
        args.isolated.as_deref(),
    )?;
    // Before any watcher starts: each reads it (`dev_log::no_watch`).
    crate::dev_log::set_no_watch(args.no_watch);

    // The session's reporting, before anything reports. Every line from
    // here on is an event (see `crate::dev_log`); the terminal shows it
    // as plain lines or as the panel.
    let (ui, refused) = crate::dev_log::resolve_ui(
        args.interactive,
        std::env::var(crate::dev_log::UI_ENV).ok().as_deref(),
        crate::dev_log::dev_refusal(crate::dev_log::stderr_is_tty(), active_targets.contains(&Target::Terminal)),
    );
    let session = crate::dev_log::start(
        ui,
        &log_path,
        &crate::dev_log::EventsOut {
            stdout: args.events.is_some(),
            file: args.events_file.clone(),
        },
    )?;
    let interactive = ui == crate::dev_log::Ui::Panel;
    // `[hooks]` in dev.toml: shell commands on session events.
    let (control_port, events_port) = args.session_ports(&dev_config);
    let hooks = dev_config.hooks;
    if let Some(sink) = crate::dev_hooks::HookSink::new(hooks, dir.clone()) {
        session.reporter.subscribe(Box::new(sink));
    }
    // Before `session_started`, which heads the session's records.
    if args.metrics || args.metrics_diffs {
        let config = crate::dev_metrics::Config {
            project_dir: dir.clone(),
            out_dir: log_path.parent().map(Path::to_path_buf).unwrap_or_else(|| dir.clone()),
            diffs: args.metrics_diffs,
            session: std::process::id(),
            no_watch: args.no_watch,
        };
        let shown = config.markdown();
        match crate::dev_metrics::start(config, &session.reporter) {
            Ok(()) => crate::dlog!("dev", "build metrics → {}", shown.display()),
            Err(e) => crate::dlog!("dev", "--metrics: cannot record to {}: {e:#}", shown.display()),
        }
    }

    // Ambient lint pass: idiom-drift findings (including the
    // hoisted-snapshot trap, `snapshot-condition`) surface on every dev
    // start without the user ever opting into `idealyst lint`. Advisory
    // only — findings print, dev continues; `idealyst lint
    // --deny-warnings` remains the enforcing form (CI). Failures in the
    // pass itself (bad config, unreadable file) are swallowed: linting
    // must never block a dev loop.
    // Before the session line, where it has always printed.
    ambient_lint_pass(&dir);

    if let Some(why) = refused {
        // Said so the user does not think the panel silently failed.
        crate::dlog!("dev", "--interactive ignored ({why})");
    }
    // A full-stack project's server: its process output goes to its own
    // log (and is tagged apart from the dev loop's lines everywhere), and
    // when the web target runs it, it is a row of the session from the
    // first frame — see `launch_web_with_backend`.
    let backend_declared =
        manifest.app.server_bin.is_some() || manifest.app.server_manifest.is_some();
    let server_log = server_log_path(&dir, &manifest);
    if backend_declared {
        match crate::dev_log::ServerLog::create(&server_log) {
            Ok(sink) => session.reporter.add_sink(Arc::new(sink)),
            Err(e) => crate::dlog!("dev", "cannot write {}: {e}", server_log.display()),
        }
    }
    let server_owner = session_server_owner(backend_declared, server_elsewhere(&args), &active_targets);
    let session_server = (server_owner == ServerOwner::WebLauncher).then(|| {
        dev_events::SessionServer::named(server_display_name(&dir, &manifest))
            .with_log_file(server_log.display().to_string())
    });
    let session_hot_tier = hot_tier(&args, &active_targets);
    session.reporter.emit(dev_events::DevEvent::SessionStarted {
        app: manifest.app.name.clone(),
        targets: active_targets.iter().map(|t| t.as_str().to_string()).collect(),
        mode: if args.local { dev_events::Mode::Local } else { dev_events::Mode::RuntimeServer },
        hot_tier: session_hot_tier,
        log_file: Some(log_path.display().to_string()),
        server: session_server,
    });
    // Before anything builds. Not for an isolated session: it builds under
    // its own key, so no flag of its can cost the project's own build anything.
    if args.isolated.is_none() {
        for difference in &config_differences {
            session.reporter.warn("dev", difference.warning(active_targets.contains(&Target::Web)));
        }
    }
    // A web target runs the post-link passes in this process — the
    // command_export neutralize on every rebuild, wasm-split under
    // `--split`, and the hot-patch tier's base prep (~3.7 GB on CrewForge)
    // — all at or past the 4096 MB default cap. Raised here, after the
    // session line, so the raise is reported inside the session. See
    // `memory_limit`.
    if active_targets.contains(&Target::Web) {
        crate::memory_limit::prepare_web_pipeline(&session.reporter);
    }
    // After the session line: a late subscriber's snapshot starts at it.
    let events_url = crate::dev_log::serve_events(&dir, events_port, in_container());
    // In the machine's session registry, with a control endpoint, so a
    // tool (`idealyst mcp` for an agent) finds and drives this session as
    // one it started itself. Kept for the rest of `run`: dropping it
    // removes the entry; the Ctrl-C path, which exits, removes the file.
    let _registration = {
        let mut entry = dev_events::sessions::SessionEntry::new(
            std::process::id(),
            dir.display().to_string(),
            String::new(),
            String::new(),
        );
        entry.app = manifest.app.name.clone();
        entry.targets = active_targets.iter().map(|t| t.as_str().to_string()).collect();
        entry.local = args.local;
        entry.no_watch = args.no_watch;
        entry.experimental_build = args.experimental_build || args.experimental_web_additive;
        entry.started_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or_default();
        entry.cli_version = env!("CARGO_PKG_VERSION").to_string();
        entry.log_file = Some(log_path.display().to_string());
        entry.events_url = events_url;
        // This session's watchers (dev-reload) send `watcher_ready`.
        entry.reports_watcher_ready = true;
        entry.isolated = args.isolated.clone();
        entry.launched_by = launched_by(
            std::env::var(dev_events::sessions::LAUNCHED_BY_ENV).ok(),
            std::io::IsTerminal::is_terminal(&std::io::stdin()),
        );
        entry.launcher_pid =
            std::env::var(dev_events::sessions::LAUNCHER_PID_ENV).ok().and_then(|p| p.parse().ok());
        let registration = crate::dev_control::start(
            entry,
            crate::dev_control::Actions {
                status: Box::new(|| {
                    crate::dev_log::session_events()
                        .map(|b| b.subscribe().snapshot.iter().filter_map(|l| serde_json::from_str(l).ok()).collect())
                        .unwrap_or_default()
                }),
                rebuild: Box::new(crate::dev_log::request_rebuild),
                check: Box::new(crate::dev_log::request_check),
                check_state: Box::new(crate::dev_log::check_state),
                recent_checks: Box::new(crate::dev_log::recent_checks),
            },
            crate::dev_control::Endpoint::for_session(
                control_port,
                in_container(),
                project_state_dir(&dir).join(dev_events::sessions::PROJECT_ENTRY),
            ),
        );
        match &registration {
            Some(r) => remove_on_exit(r.paths().to_vec()),
            None => crate::dlog!("dev", "this session is not in the session registry: its control endpoint did not start"),
        }
        registration
    };


    // Full-stack projects declare a server (`server_bin` / `server_manifest`).
    // Declaring one does NOT suppress the runtime-server host: wire mode is
    // how a save becomes a hot patch instead of a full wasm rebuild, and an
    // app large enough for that to matter is exactly the shape that declares
    // a server. The two coexist: the project's own server serves the bundle
    // and the API, and the sidecar holds the reactive tree beside it
    // (`launch_web_with_backend`).
    let _ = backend_declared;

    // The panel's fallback for output nothing captures. The web path's
    // subprocesses don't write to the terminal: cargo, wasm-bindgen,
    // wasm-opt and the runtime-server host are all piped and their lines
    // arrive as events. The NATIVE targets' build crates (xcodebuild,
    // gradle, the app processes they launch) and a full-stack project's
    // `cargo run` server still inherit stdio, and a byte from any of
    // them on the TTY shreds the panel's cell grid. So under the panel
    // fd 2 points at the session log (append, so it interleaves with the
    // log's own sink line by line) until the panel exits. stdout stays
    // on the TTY: crossterm paints through it.
    let mut stderr_guard = if interactive {
        Some(StderrToLog::install(&log_path))
    } else {
        None
    };

    // Robot is ON by default in dev (opt out with --no-robot): host ONE
    // `robot-relay` the launched app(s) dial, so every platform reaches the MCP
    // server / inspector / evaluators the same way. Web-local injects the URL
    // into served HTML; desktop-native apps inherit IDEALYST_ROBOT_RELAY_URL
    // from our process env (run-macos / run-terminal don't clear it), so the
    // app dials the relay instead of self-hosting. The relay registers in
    // ~/.idealyst/apps, so discovery is unchanged. Held for the whole session;
    // if it can't start, native apps fall back to self-hosting a TCP bridge.
    let robot_relay = if !args.no_robot && wants_robot_relay(&args, &active_targets) {
        start_robot_relay(&dir, &args, &manifest.app.name)
    } else {
        None
    };
    if let Some(relay) = &robot_relay {
        remove_on_exit(relay.registration_files());
    }

    // `--inspect`: held for the session, like the relay it points at.
    let _inspector = if args.inspect { start_inspector(robot_relay.as_ref())? } else { None };

    // Child handles for cleanup-on-Ctrl-C. Each platform launcher
    // pushes any subprocesses it spawns here; the signal handler
    // walks the vec and kills everything.
    let children: Arc<Mutex<Vec<Child>>> = Arc::new(Mutex::new(Vec::new()));
    // The memory cap enforces itself with `process::abort()`, which runs
    // none of the teardown below — so hand the same vec to the monitor
    // thread, which kills it before aborting. Registered here rather than
    // beside each `push` so a child added later is covered for free.
    crate::memory_limit::watch_children(&children);
    // PID of the spawned macOS app, if any. The macOS launcher records it
    // here so the tail of this fn can wait on the app's lifetime: closing
    // the app window should tear the dev session down (and bring the
    // terminal back), the mirror of the launcher-watchdog that makes the
    // app die when the CLI does. See the wait loop after the worker join.
    let macos_app_pid: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
    // Interactive mode: crossterm (via host-terminal inside dev-tui)
    // captures Ctrl-C in raw mode. Installing the usual handler would
    // call `std::process::exit(0)` mid-frame, skipping host-terminal's
    // Drop-based terminal-restore and leaving the user in raw mode
    // with no echo. The TUI's quit path already kills children, so
    // skip the handler entirely.
    if !interactive {
        install_ctrlc_handler(children.clone())?;
    } else {
        // The panel holds the terminal raw, so the keyboard sends it no
        // SIGINT; one from outside (`kill -INT`, an agent stopping this
        // session through `idealyst mcp`) quits the panel as `q` does, and
        // the teardown below runs with the terminal restored.
        ctrlc::set_handler(dev_tui::request_quit).context("install the panel's SIGINT handler")?;
    }


    // In runtime-server mode, start the dev-server once
    // before launching any platform — all clients connect to the same
    // server. The host self-execs on source change so we don't need
    // to restart it.
    //
    // We point the host at a sentinel file via
    // `IDEALYST_RUNTIME_SERVER_PORT_FILE`; it writes its bound port
    // there as soon as `TcpListener::bind` succeeds. The CLI waits
    // (below) for the file to appear, then bakes
    // `IDEALYST_DEV_ENDPOINT=ws://host:port` into every platform
    // launch — no in-app discovery needed.
    // PID of the spawned dev-host child, if any. Used by the tail of
    // this fn to keep the CLI alive while the host serves — see the
    // wait loop after the worker join.
    let mut host_pid: Option<u32> = None;
    let runtime_server_port: Option<u16> = if !args.local {
        let host_binary = build_runtime_server_host(&dir, &args.features)?;
        let port_file = runtime_server_port_file(&dir);
        // Clear any stale value from a previous session before
        // letting the host overwrite it — keeps reads from picking
        // up the previous run's number during the bind window.
        let _ = std::fs::remove_file(&port_file);
        let mut cmd = Command::new(&host_binary);
        cmd.env("IDEALYST_RUNTIME_SERVER_PORT_FILE", &port_file);
        // In wire mode the app's `#[server]` calls originate in the
        // SIDECAR, not in the browser — so the sidecar is the process
        // that has to know where the API lives. The env the platform
        // launchers already get is exactly right here; the sidecar is a
        // child of this host and inherits it.
        //
        // Without this, an app whose `configure_server()` resolves the
        // base URL from `server::dev_base_url()` (the documented native
        // pattern) falls back to a hardcoded origin — or, with no
        // fallback, every RPC fails with "configure was never called".
        for (k, v) in dev_env_vars(&dir, &args, "", None, None) {
            cmd.env(k, v);
        }
        // The host's output is the session's: both pipes are read here
        // and every line becomes an event, and the host (and the sidecar
        // it runs) emit their save-path facts as marked event lines
        // (`dev_events::child`) instead of plain text. Nothing it prints
        // reaches the terminal directly, so the panel or a `--terminal`
        // app can own the TTY; its lines land in the session log.
        if args.no_watch {
            cmd.env(dev_events::child::NO_WATCH_ENV, "1");
        }
        // `--metrics`: the host's cargo builds report why they recompiled.
        if dev_events::process::explain_rebuilds() {
            cmd.env(dev_events::process::EXPLAIN_REBUILDS_ENV, "1");
        }
        // Stdin is how a rebuild request reaches the host:
        // `dev_events::child::rebuild_lines` per request (see below).
        cmd.env(dev_events::child::ENV, dev_events::child::ENV_STDERR)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd
            .spawn()
            .with_context(|| {
                format!(
                    "spawn runtime-server host {} — build succeeded but the binary won't run",
                    host_binary.display(),
                )
            })?;
        forward_child_output(&mut child, "runtime-server-host");
        // The host's change loop takes rebuild requests on its stdin: the
        // panel's `r` and the control endpoint reach the app's code this
        // way in runtime-server mode, and `--no-watch` saves are applied by
        // it.
        if let Some(stdin) = child.stdin.take() {
            let stdin = std::sync::Mutex::new(stdin);
            crate::dev_log::register_rebuilder(
                // `dev_server::EVENTS_TARGET`, the target the host reports as.
                "runtime-server",
                std::sync::Arc::new(move |n| {
                    use std::io::Write;
                    let Ok(mut stdin) = stdin.lock() else { return false };
                    stdin.write_all(dev_events::child::rebuild_lines(n).as_bytes()).and_then(|()| stdin.flush()).is_ok()
                }),
            );
        }
        crate::dlog!(
            "dev",
            "runtime-server host running ({}); port file {}",
            host_binary.display(),
            port_file.display(),
        );
        host_pid = Some(child.id());
        children.lock().unwrap().push(child);

        // Block until the host writes its bound port. Every platform
        // launcher needs this to bake `IDEALYST_DEV_ENDPOINT`.
        //
        // The host parses the sidecar binary's symbol table for the
        // hot-patch cache and scans the crate's `ui!` sites for the
        // overlay tier BEFORE it binds, and both scale with the app — on
        // a large app well past ten seconds. Sixty seconds, because the failure this guards against is a
        // host that never starts at all, and waiting a minute to say so
        // costs nothing next to killing a session that was working.
        match read_host_port_file(&port_file, std::time::Duration::from_secs(60)) {
            Some(port) => {
                crate::dlog!("dev", "runtime-server bound port = {}", port);
                Some(port)
            }
            None => {
                anyhow::bail!(
                    "runtime-server host never wrote its port to {} \
                     within 60s — the host process likely crashed at startup",
                    port_file.display(),
                );
            }
        }
    } else {
        None
    };

    // Backend server for native-only sessions: when the project declares
    // a server but web isn't an active target, the web launcher (which
    // otherwise owns the server's lifecycle, serving the bundle + API)
    // never runs — so start the server here so native clients have an API
    // to call. Tracked in `children` (Ctrl-C teardown) and registered as
    // a session anchor below (its exit ends the dev session). Web-
    // inclusive sessions skip this: the web launcher spawns + serves the
    // server, and native clients reach it via `IDEALYST_SERVER_URL`.
    let mut backend_pid: Option<u32> = None;
    let backend_port = dev_server_port(&args, &manifest.app);
    if server_owner == ServerOwner::Session {
        let server_target = session_server_target_dir(&dir, args.shared_target);
        warn_if_target_rounds_mtimes(&server_target);
        // Whether `cargo run` should find the server built: after our own
        // build it only starts it, and compiling there is worth saying.
        let prebuilt = !args.no_build
            && match build_server_recorded(&dir, &manifest, &server_target, !args.shared_target) {
                Ok(()) => true,
                Err(e) => {
                    crate::dlog!("dev backend", "server build: {e:#}");
                    false
                }
            };
        reap_leftover_server(&server_record_path(&server_log), backend_port);
        match spawn_backend(
            &dir,
            &manifest,
            None,
            &server_target,
            backend_port,
            args.backend_host(),
            None,
            &server_log,
            prebuilt,
            // Nothing here restarts a server whose run was refused: its
            // exit ends the session.
            false,
            &[],
            // A native-only session serves no page: no web workers.
            None,
        ) {
            Ok(server) => {
                let pid = server.child.id();
                crate::dlog!(
                    "dev backend", "server running (pid {pid}) on port {backend_port} for native clients",
                );
                // Its output pumps run detached for the process's life.
                children.lock().unwrap().push(server.child);
                backend_pid = Some(pid);
            }
            Err(e) => dev_events::global().error("dev backend", format!("failed to start server: {e:#}")),
        }
    }

    // Auto-spawn the jobs worker when the app declares one AND `dev.toml`
    // configures a *shared* queue backend (redis / postgres / sqs). A separate
    // worker process can only drain the same queue the server enqueues to
    // through a shared broker; with the default in-memory backend the server is
    // expected to run workers in-process (author calls `jobs::worker().spawn()`
    // before `serve`), so spawning a second process here would drain an empty,
    // unrelated queue — we skip it and say so.
    let worker_declared =
        manifest.app.worker_bin.is_some() || manifest.app.worker_manifest.is_some();
    if worker_declared {
        match dev_config.jobs.as_ref() {
            Some(jobs) if jobs.is_shared() => match spawn_worker(&dir, &manifest, jobs, args.backend_host(), backend_port) {
                Ok(child) => {
                    let pid = child.id();
                    crate::dlog!(
                        "dev worker", "jobs worker running (pid {pid}) draining `{}`",
                        jobs.backend.as_deref().unwrap_or("?"),
                    );
                    children.lock().unwrap().push(child);
                }
                Err(e) => crate::dlog!("dev worker", "failed to start worker: {e:#}"),
            },
            _ => crate::dlog!(
                "dev worker", "worker declared but no shared queue backend in dev.toml \
                 ([jobs] backend = \"redis\"|\"postgres\"|\"sqs\"); the server is expected \
                 to run workers in-process on the in-memory queue instead."
            ),
        }
    }

    // Spawn one worker thread per active target. We pre-build the
    // per-target context outside the thread so a setup error
    // surfaces synchronously.
    // Terminal target needs the foreground TTY (raw mode + alternate
    // screen), so we run it on the main thread instead of in a worker
    // and tear everything else down when it exits. Forbid combining
    // with `--web` / `--all` (web's `serve_static` would print into
    // the terminal app's alternate screen and corrupt the rendering).
    let terminal_only = active_targets.contains(&Target::Terminal);
    if terminal_only {
        let other_targets: Vec<_> = active_targets
            .iter()
            .copied()
            .filter(|t| *t != Target::Terminal)
            .collect();
        for target in &other_targets {
            let dir = dir.clone();
            let args_clone = args.shallow_clone();
            let target = *target;
            let children_for_worker = children.clone();
            let macos_pid_for_worker = macos_app_pid.clone();
            std::thread::spawn(move || {
                if let Err(e) = launch_target(target, &dir, &args_clone, children_for_worker, macos_pid_for_worker, runtime_server_port) {
                    dev_events::global().error(format!("dev {target}"), format!("launch failed: {e:#}"));
                }
            });
        }
        // Run terminal foreground on the main thread; blocks until
        // the user quits. Ctrl-C while in the terminal app falls
        // through to crossterm, not our handler — but when the app
        // exits, control returns here and we drop into the children-
        // kill loop below.
        if let Err(e) = launch_target(Target::Terminal, &dir, &args, children.clone(), macos_app_pid.clone(), runtime_server_port) {
            dev_events::global().error("dev terminal", format!("launch failed: {e:#}"));
        }
        // Clean up sibling targets.
        if let Ok(mut guard) = children.lock() {
            for mut child in guard.drain(..) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        return Ok(());
    }

    let mut workers = Vec::new();
    for target in &active_targets {
        let dir = dir.clone();
        let args_clone = args.shallow_clone();
        let target = *target;
        let children_for_worker = children.clone();
        let macos_pid_for_worker = macos_app_pid.clone();
        let worker = std::thread::spawn(move || {
            if let Err(e) = launch_target(target, &dir, &args_clone, children_for_worker, macos_pid_for_worker, runtime_server_port) {
                dev_events::global().error(format!("dev {target}"), format!("launch failed: {e:#}"));
            }
        });
        workers.push(worker);
    }

    // Spawn SSR workers — one per requested SSR variant. They live
    // alongside the per-target workers but aren't a "platform" in the
    // Target enum sense (they're independent HTTP servers, each with
    // its own port). Each calls `launch_ssr` which builds the SSR
    // wrapper binary and spawns it; the spawned process is registered
    // with `children` so the Ctrl-C handler tears it down.
    if args.ssr {
        let dir = dir.clone();
        let args_clone = args.shallow_clone();
        let children_for_worker = children.clone();
        let worker = std::thread::spawn(move || {
            if let Err(e) = launch_ssr(&dir, &args_clone, false, children_for_worker) {
                dev_events::global().error("dev ssr", format!("launch failed: {e:#}"));
            }
        });
        workers.push(worker);
    }
    if args.static_only {
        let dir = dir.clone();
        let args_clone = args.shallow_clone();
        let children_for_worker = children.clone();
        let worker = std::thread::spawn(move || {
            if let Err(e) = launch_ssr(&dir, &args_clone, true, children_for_worker) {
                dev_events::global().error("dev static", format!("launch failed: {e:#}"));
            }
        });
        workers.push(worker);
    }

    // Interactive panel takes the foreground TTY and blocks until
    // the user quits (q / Esc / Ctrl-C, handled by crossterm inside
    // host-terminal). On return we tear down spawned children and
    // drop the worker handles — they'll exit on broken pipes /
    // killed subprocesses.
    if let Some(queue) = session.panel.clone() {
        let opts = dev_tui::RunOptions {
            targets: active_targets.iter().map(|t| t.as_str().to_string()).collect(),
            on_rebuild: Some(std::sync::Arc::new(|| {
                crate::dev_log::request_rebuild();
            })),
            no_watch: args.no_watch,
        };
        // Blocks. host-terminal handles raw mode + alternate screen for
        // the duration; on quit it restores everything before returning.
        let result = dev_tui::run(queue, opts);
        // The terminal is ours again: fd 2 back on the TTY, plain lines
        // for the teardown.
        drop(stderr_guard.take());
        session.panel_closed();
        match result {
            Ok(()) => crate::dlog!("dev", "interactive panel exited cleanly"),
            Err(e) => crate::dlog!("dev", "interactive panel errored: {:?}", e),
        }

        // Clean up spawned subprocesses. Mirrors the terminal-target
        // path's drain-and-kill loop below. The full-stack server is not
        // in `children` (its launcher restarts it); it is registered by
        // pid instead.
        crate::memory_limit::kill_watched_pids();
        if let Ok(mut guard) = children.lock() {
            for mut child in guard.drain(..) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        return Ok(());
    }

    // Wait for all workers to settle. In practice a foreground worker
    // (web's `serve_static` HTTP loop) blocks forever — so this join
    // effectively waits for Ctrl-C, which terminates the process via
    // the handler installed above. We still `.join` so a
    // background-only target (iOS / Android launch + return) doesn't
    // make us exit immediately when its worker finishes.
    for w in workers {
        let _ = w.join();
    }

    // If every active target launched-and-returned (the common case
    // for an `android`- or `ios`-only run — adb/simctl install the app
    // and the worker exits) AND we're in runtime-server mode, we must
    // NOT fall off the end of `main` here. The dev-host is a CHILD of
    // this process; once the CLI exits, the host reparents to launchd
    // (pid 1) and its parent-pid watchdog (added in `b5bf102` to reap
    // orphaned hosts) SIGKILLs it within ~500ms — leaving the app we
    // just launched connected to a dead server, i.e. a blank screen.
    //
    // Keep the CLI alive (and thus the host parented to it) until the
    // user interrupts — Ctrl-C drains+kills `children` (host included)
    // and exits — or the host dies on its own (crash / self-exec gone
    // wrong), in which case we tear down and exit cleanly so the
    // terminal isn't left hanging.
    // PIDs whose exit should end the whole dev session: the runtime-server
    // host (so a host crash tears down cleanly) and the macOS app (so
    // closing its window brings the terminal back — symptom: "I close the
    // app and the terminal just keeps running"). Whichever exits first
    // triggers teardown.
    let mut watch_pids: Vec<u32> = Vec::new();
    if let Some(pid) = host_pid {
        watch_pids.push(pid);
    }
    // The desktop app is watched by its live pid, read on each poll: a
    // `--gpu` app restarts on save under a new pid ([`swap_app_process`]).
    let app_watch = macos_app_pid.lock().unwrap().is_some().then_some(&macos_app_pid);
    // Native-only backend server (web-inclusive sessions run it inside the
    // blocking web worker instead). Its exit is reported, and ends the dev
    // session only when nothing else holds it: the apps and the robot relay
    // are still worth having, and the server may run elsewhere.
    let robot_held = robot_relay.is_some();
    let server = backend_pid.filter(|_| robot_held || !watch_pids.is_empty() || app_watch.is_some());
    watch_pids.extend(backend_pid.filter(|_| server.is_none()));
    if !watch_pids.is_empty() || app_watch.is_some() || server.is_some() {
        wait_for_any_child_exit(&children, &watch_pids, app_watch, server);
        if let Ok(mut guard) = children.lock() {
            for mut child in guard.drain(..) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    } else if robot_held {
        // A local-mode iOS/Android session launches-and-returns with nothing to
        // wait on, but the dev-process-hosted robot relay must outlive the
        // launch so the sim/emulator app can dial in and stay introspectable.
        // Park until Ctrl-C (the handler drains children + exits, dropping the
        // relay and its registration).
        crate::dlog!("dev", "robot relay active — holding the session; Ctrl-C to quit");
        loop {
            std::thread::sleep(std::time::Duration::from_secs(3600));
        }
    }

    Ok(())
}

/// Which part of a session builds and runs the project's server — at most
/// one, whatever the number of platforms: every client of the session (the
/// page, a simulator app, an emulator app, a desktop app) calls the ONE
/// server on the session's port through `IDEALYST_SERVER_URL`.
///
/// Two builds of the server in one session would run two cargos over the
/// same `idealyst-dev-server` units and race the respawns on one port; no
/// native launcher (`launch_ios`, `launch_android`, …) builds or starts a
/// server for that reason — they only hand their app the URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ServerOwner {
    /// No server declared, or it runs elsewhere (`--no-server`).
    None,
    /// The web launcher ([`launch_web_with_backend`]): the server serves
    /// the page's bundle and API same-origin, and is rebuilt and restarted
    /// on a server save. Native clients of the same session use it.
    WebLauncher,
    /// `run` itself, for a session with no web target: built once and
    /// started before the platform launchers, for native clients.
    Session,
}

/// Whether the project's server runs outside this session (`--no-server`,
/// `--server-url`).
fn server_elsewhere(args: &Args) -> bool {
    args.no_server || args.server_url.is_some()
}

/// Why `--no-server` / `--server-url` cannot run this session, if they
/// cannot.
fn server_flags_refused(args: &Args, targets: &[Target]) -> Option<String> {
    if !server_elsewhere(args) {
        return None;
    }
    let flag = if args.server_url.is_some() { "--server-url" } else { "--no-server" };
    if targets.contains(&Target::Web) {
        return Some(format!(
            "`{flag}` can't run a `--web` session: the project's server serves the page, so the \
             session has to run it. Use it for native targets, beside the server you already run."
        ));
    }
    let url = args.server_url.as_deref()?;
    (!url.starts_with("http://") && !url.starts_with("https://"))
        .then(|| format!("`--server-url {url}` is not an http:// or https:// address"))
}

fn session_server_owner(backend_declared: bool, elsewhere: bool, targets: &[Target]) -> ServerOwner {
    if !backend_declared || elsewhere {
        ServerOwner::None
    } else if targets.contains(&Target::Web) {
        ServerOwner::WebLauncher
    } else {
        ServerOwner::Session
    }
}

/// Why `--isolated` cannot run this session, if it cannot: the static web
/// shape (a `--web` target of a project with no server) serves the project's own `index.html` with the bundle
/// staged into `<project>/pkg/`, which is the same directory for every
/// session of the project — an isolated session would restage the
/// developer's page under it.
fn isolation_refused(args: &Args, manifest: &build_ios::Manifest, targets: &[Target]) -> Option<String> {
    let key = args.isolated.as_deref()?;
    let full_stack = manifest.app.server_bin.is_some() || manifest.app.server_manifest.is_some();
    let static_web = targets.contains(&Target::Web) && !full_stack;
    static_web.then(|| {
        format!(
            "`--isolated {key}` can't run the static `--web` shape: it serves this project's own \
             `index.html` and stages the bundle into its `pkg/`, which every session of the \
             project shares. Run the isolated session on another platform (`--ios`, `--android`, \
             `--macos`, …), or give the project a server (`server_bin` / `server_manifest`), whose \
             dev bundle is staged per session."
        )
    })
}

/// Who started this session, for its registry entry: what the launcher
/// said (`IDEALYST_DEV_LAUNCHED_BY`, `mcp` from `idealyst mcp`), else
/// `user` when stdin is a terminal — a person typed the command — else
/// `unknown`. A script, `nohup` (which points stdin away from the
/// terminal) or an agent's shell all look alike from here, so a session
/// with neither is not claimed for a person.
pub(crate) fn launched_by(env: Option<String>, stdin_is_terminal: bool) -> String {
    match env.filter(|v| !v.is_empty()) {
        Some(v) => v,
        None if stdin_is_terminal => dev_events::sessions::LAUNCHED_BY_USER.to_string(),
        None => dev_events::sessions::LAUNCHED_BY_UNKNOWN.to_string(),
    }
}

/// The session log: `<project>/target/idealyst/<package>/dev.log`, under
/// the project's own `target/` like the dev bundle staging
/// ([`dev_web_bundle_dir`]) — never inside a watched source root, so
/// writing it cannot look like a save. Derived from the path alone: the
/// log opens before anything else runs, and resolving the framework
/// source here would print its line a second time.
fn session_log_path(dir: &Path, manifest: &build_ios::Manifest) -> PathBuf {
    project_target(dir).join("idealyst").join(&manifest.name).join("dev.log")
}

/// `<project>/target`, or `<project>/target/isolated/<key>` for an isolated
/// session (`--isolated <key>`, [`build_ios::set_session_isolation`]): the
/// root of everything this session writes under the project's `target/`.
fn project_target(dir: &Path) -> PathBuf {
    build_ios::isolated_target(dir.join("target"), build_ios::session_isolation())
}

/// `<project>/.idealyst`, or `<project>/.idealyst/isolated/<key>` for an
/// isolated session: where the session advertises its ports and relay to
/// tools that look inside the project. An isolated session writing the
/// shared files would point the developer's MCP at the wrong app.
pub(crate) fn project_state_dir(dir: &Path) -> PathBuf {
    match build_ios::session_isolation() {
        Some(key) => dir.join(".idealyst").join("isolated").join(key),
        None => dir.join(".idealyst"),
    }
}

/// Where a full-stack project's server process writes (every
/// `output{source: server}` line), beside the session log. Truncated when
/// the session starts.
fn server_log_path(dir: &Path, manifest: &build_ios::Manifest) -> PathBuf {
    project_target(dir).join("idealyst").join(&manifest.name).join("server.log")
}

/// What the session calls the project's server: the binary the app
/// names (`server_bin`), else the package `server_manifest` points at,
/// else plain `server`.
fn server_display_name(dir: &Path, manifest: &build_ios::Manifest) -> String {
    if let Some(bin) = &manifest.app.server_bin {
        return bin.clone();
    }
    manifest
        .app
        .server_manifest
        .as_ref()
        .and_then(|rel| std::fs::read_to_string(dir.join(rel)).ok())
        .and_then(|text| text.parse::<toml::Table>().ok())
        .and_then(|t| t.get("package")?.get("name")?.as_str().map(str::to_string))
        .unwrap_or_else(|| dev_events::SERVER_TARGET.to_string())
}

/// Whether this session can hot-patch a body edit, and why not.
fn hot_tier(args: &Args, targets: &[Target]) -> dev_events::HotTier {
    let off = |reason: &str| dev_events::HotTier::Off { reason: reason.to_string() };
    if !targets.contains(&Target::Web) {
        off("no web target")
    } else if !args.local {
        // The sidecar patches natively; the browser is a wire client.
        off("runtime-server mode patches in the sidecar")
    } else if !hot_patch_armed(args) {
        off("--split builds cannot be patched")
    } else {
        dev_events::HotTier::Armed
    }
}

/// Read a child's stdout and stderr on their own threads, each line
/// forwarded to the session: a marked event line (`dev_events::child`)
/// as the event it carries, anything else verbatim as output from
/// `source`.
fn forward_child_output(child: &mut Child, source: &'static str) {
    use std::io::{BufRead, BufReader, Read};
    fn pump(pipe: Option<impl Read + Send + 'static>, source: &'static str) {
        let Some(pipe) = pipe else { return };
        std::thread::spawn(move || {
            let reporter = dev_events::global();
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                dev_events::child::forward(&reporter, source, &line);
            }
        });
    }
    pump(child.stdout.take(), source);
    pump(child.stderr.take(), source);
}

/// Block until ANY of `watch_pids` is no longer running, then return.
/// Polls rather than `Child::wait()` because the `Child` handles live in
/// the shared `children` vec (the Ctrl-C handler needs them there to tear
/// everything down), and `wait` would take ownership / hold the lock
/// across a blocking call. A short poll interval keeps teardown latency
/// low without busy-spinning.
///
/// The watched pids are the long-lived "session anchors" — the
/// runtime-server host and/or the macOS app. The first to exit ends the
/// wait, and the caller then drains+kills the rest. `server` is not one: its
/// exit is reported once and the wait goes on. Returns early if a
/// watched pid is no longer tracked in `children` at all — that means the
/// Ctrl-C handler already drained the vec (the process is exiting
/// underneath us).
fn wait_for_any_child_exit(
    children: &Arc<Mutex<Vec<Child>>>,
    watch_pids: &[u32],
    app_pid: Option<&Arc<Mutex<Option<u32>>>>,
    mut server: Option<u32>,
) {
    loop {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let mut guard = match children.lock() {
            Ok(g) => g,
            // Poisoned (a launcher thread panicked while holding it) —
            // nothing more we can sensibly wait on; let `main` return.
            Err(_) => return,
        };
        if let Some(pid) = server {
            match guard.iter_mut().find(|c| c.id() == pid).map(|c| c.try_wait()) {
                Some(Ok(Some(status))) => {
                    server = None;
                    dev_events::global().error(
                        "dev backend",
                        format!(
                            "the server exited ({status}); the session goes on without it. Where it \
                             runs elsewhere, start the session with --no-server (or --server-url)."
                        ),
                    );
                }
                Some(Ok(None)) => {}
                // Drained by the Ctrl-C handler.
                Some(Err(_)) | None => return,
            }
        }
        // Read under the `children` lock, which a restart holds across its
        // whole swap: the pid is either the old process, still tracked, or
        // the new one. `None` mid-restart (a failed build left no app):
        // nothing to watch until the next one starts.
        let app = app_pid.and_then(|p| *p.lock().unwrap_or_else(|e| e.into_inner()));
        for pid in watch_pids.iter().chain(app.as_ref()) {
            match guard.iter_mut().find(|c| c.id() == *pid) {
                // Still tracked — check whether it has exited.
                Some(child) => match child.try_wait() {
                    Ok(Some(_status)) => {
                        crate::dlog!("dev", "watched process {pid} exited; stopping.");
                        return;
                    }
                    Ok(None) => { /* still running */ }
                    Err(_) => return,
                },
                // Drained by the Ctrl-C handler; the process is on its way
                // out, so stop waiting.
                None => return,
            }
        }
    }
}

/// Compute which targets to launch.
///
/// - `--all` expands to every platform the host can build for (see
///   [`all_targets_for_host`]). Combines with any explicit
///   `--web` / `--ios` / `--android` / `--macos` flags as a union.
/// - Otherwise, if any per-platform flag is set, take that union.
/// - Otherwise, if `--ssr` / `--static` is set, return no platform
///   targets — the SSR/static HTTP server is the whole intent and
///   silently launching the manifest's mobile / web targets would
///   spawn emulators the user wasn't asking for.
/// - Otherwise, fall back to the manifest's declared `targets`.
/// - If everything is empty (and SSR/static aren't set), error — the
///   user has to declare somewhere what they want.
///
/// Roku is intentionally excluded from `--all` because it has no
/// dev-mode pipeline yet (see [`launch_target`]); spawning it would
/// just emit a launch-failed line for no reason.
fn resolve_targets(args: &Args, manifest_targets: &[Target]) -> Result<Vec<Target>> {
    let targets = resolve_platform_targets(args, manifest_targets)?;
    if args.gpu {
        for t in &targets {
            crate::renderer::check_gpu_target(gpu_target(*t))?;
        }
    }
    Ok(targets)
}

/// The desktop the CLI runs on, as a dev target: what bare `--gpu` means.
fn host_desktop_target() -> Target {
    if cfg!(target_os = "macos") {
        Target::Macos
    } else if cfg!(target_os = "windows") {
        Target::Windows
    } else {
        Target::Linux
    }
}

/// `target` as `--gpu` sees it ([`crate::renderer::check_gpu_target`]).
fn gpu_target(target: Target) -> crate::renderer::GpuTarget {
    use crate::renderer::GpuTarget;
    match target {
        // A desktop target is the GPU desktop only on its own OS; on
        // another it is not something `--gpu` can run.
        t @ (Target::Macos | Target::Linux | Target::Windows) if t == host_desktop_target() => GpuTarget::Desktop,
        Target::Macos => GpuTarget::Other("macos"),
        Target::Linux => GpuTarget::Other("linux"),
        Target::Windows => GpuTarget::Other("windows"),
        Target::Ios => GpuTarget::Ios,
        Target::Android => GpuTarget::Android,
        Target::Web => GpuTarget::Other("web"),
        Target::Terminal => GpuTarget::Other("terminal"),
        Target::Roku => GpuTarget::Other("roku"),
    }
}

fn resolve_platform_targets(args: &Args, manifest_targets: &[Target]) -> Result<Vec<Target>> {
    let mut from_flags: Vec<Target> = Vec::new();
    if args.all {
        from_flags.extend(all_targets_for_host());
    }
    if args.web {
        from_flags.push(Target::Web);
    }
    if args.ios {
        from_flags.push(Target::Ios);
    }
    if args.android {
        from_flags.push(Target::Android);
    }
    if args.macos {
        from_flags.push(Target::Macos);
    }
    if args.terminal {
        from_flags.push(Target::Terminal);
    }
    if args.linux {
        from_flags.push(Target::Linux);
    }
    if args.windows {
        from_flags.push(Target::Windows);
    }

    if !from_flags.is_empty() {
        return Ok(dedup_preserve_order(from_flags));
    }
    // Bare `--gpu` names its target: the desktop the CLI runs on.
    if args.gpu {
        return Ok(vec![host_desktop_target()]);
    }
    // `--ssr` / `--static` are pseudo-targets (their own HTTP servers,
    // independent of the platform target dispatch). If the user passed
    // ONLY those flags, they want just the SSR/static server — falling
    // through to the manifest's declared targets would silently launch
    // emulators they didn't ask for.
    if args.ssr || args.static_only {
        return Ok(Vec::new());
    }
    if !manifest_targets.is_empty() {
        return Ok(dedup_preserve_order(manifest_targets.to_vec()));
    }
    anyhow::bail!(
        "no targets to run: pass `--all`, or `--web` / `--ios` / `--android` / \
         `--macos` / `--terminal` / `--linux`, or add `targets = [\"web\", ...]` to \
         `[package.metadata.idealyst.app]`"
    )
}

/// Targets `--all` expands to. iOS and macOS toolchains only exist on
/// darwin, so we filter those out on other hosts rather than queueing
/// up workers that are guaranteed to fail. Roku is excluded because
/// dev-mode isn't wired for it.
fn all_targets_for_host() -> Vec<Target> {
    let mut targets = vec![Target::Web, Target::Android];
    if cfg!(target_os = "macos") {
        targets.push(Target::Ios);
        targets.push(Target::Macos);
    }
    if cfg!(target_os = "linux") {
        targets.push(Target::Linux);
    }
    if cfg!(target_os = "windows") {
        targets.push(Target::Windows);
    }
    targets
}

fn dedup_preserve_order(xs: Vec<Target>) -> Vec<Target> {
    let mut seen: HashSet<Target> = HashSet::new();
    let mut out = Vec::new();
    for x in xs {
        if seen.insert(x) {
            out.push(x);
        }
    }
    out
}

/// Build (or rebuild) the runtime-server host binary for this project. The host
/// is what serves the wire WebSocket; runs as a child process for the
/// rest of this session.
fn build_runtime_server_host(dir: &Path, app_features: &[String]) -> Result<PathBuf> {
    crate::dlog!("dev", "building runtime-server host…");
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_runtime_server::build(
        dir,
        build_runtime_server::BuildOptions {
            release: false,
            source,
            app_features: app_features.to_vec(),
        },
    )?;
    Ok(artifact.host_binary)
}

/// Whether the subsecond hot-patch tier is armed for this session.
///
/// Off when splitting: the splitter moves functions into lazy chunks and
/// renumbers the main module's table, so a patch built against the base
/// would pair with the wrong slots or with nothing. Rather than build a
/// patch per save and watch it fail, the tier stands down and body edits
/// rebuild. Splitting is off by default in dev precisely because it is a
/// deploy-time concern, so this is armed for the ordinary session.
///
/// Off under `--lean` too: a session nobody edits has no use for the tier,
/// and arming it costs the bundle every function it promotes into the
/// table, which the linker then cannot drop.
fn hot_patch_armed(args: &Args) -> bool {
    args.local && !args.split && !args.lean
}

/// Whether the session patches its full-stack server in place
/// (`crate::server_hot`): an experimental tier, so `--experimental-build`
/// or `--experimental-server-patch` opts in, and only a server this session
/// builds can be patched.
fn server_hot_wanted(args: &Args) -> bool {
    (args.experimental_build || args.experimental_server_patch) && !args.no_build
}

/// Whether a web save that only adds items is hot patched
/// (`dev_reload::BuildOptions::experimental_build`): `--experimental-build`
/// or `--experimental-web-additive` opts in, on a session whose hot tier is
/// armed.
fn web_additive_wanted(args: &Args) -> bool {
    hot_patch_armed(args) && (args.experimental_build || args.experimental_web_additive)
}

/// Features of a `--local` web bundle: the dev set plus the app's own
/// `--features`. The web build compiles the app crate itself, so app
/// features are passed by their plain names.
fn local_web_features(args: &Args) -> Vec<String> {
    let mut f = web_dev_features_with(args.no_robot, hot_patch_armed(args));
    f.extend(args.features.iter().filter(|f| !f.is_empty()).cloned());
    f
}

/// Cargo features for a runtime-server (wire mode) web dev bundle: the
/// thin wire client. A framework feature — build-web resolves it to
/// `idealyst/runtime-server` (`FRAMEWORK_FEATURES`), so the user crate
/// needn't declare it. The scaffold's `dev-session` list must name it
/// (see `scaffold_template`'s test), or every wire-mode build re-resolves
/// the packages it pulls in from the registry.
pub(crate) fn wire_web_features() -> Vec<String> {
    vec!["runtime-server".to_string()]
}

/// Cargo features for a `--local` web dev bundle.
///
/// `hot_patch` adds the tier's EMISSION half: `#[component]` splits each
/// body into a `__<Name>_hot_impl` reached through an indirect call a
/// jump table can redirect, and the page gets the applier that redirects
/// it. Spelled as one framework feature for the same reason
/// `ui-overlay` is — the app depends on the `idealyst` facade, and
/// naming a package it does not depend on is a hard cargo error.
pub(crate) fn web_dev_features_with(no_robot: bool, hot_patch: bool) -> Vec<String> {
    let mut f = web_dev_features(no_robot);
    if hot_patch {
        f.push("hot-reload".to_string());
    }
    f
}

/// The first `idealyst` facade release that declares the `dev` feature
/// [`web_dev_features`] passes as `idealyst/dev`.
const FACADE_DEV_FEATURE_SINCE: semver::Version = semver::Version::new(6, 0, 0);

/// Refuse a `--local` web dev session up front when the project's locked
/// `idealyst` predates the `dev` feature. Without this, cargo stops the
/// first build with a bare "does not have that feature" error that names
/// neither the version gap nor the way out.
///
/// Reads the project's `Cargo.lock` rather than running `cargo metadata`:
/// the lock already holds the resolved version, and reading it costs no
/// resolution. No lock, or no `idealyst` in it, passes: the first build
/// resolves and reports for itself.
fn check_facade_has_dev_feature(dir: &Path) -> Result<()> {
    let Some(lock) = dir.ancestors().map(|a| a.join("Cargo.lock")).find(|p| p.is_file()) else {
        return Ok(());
    };
    let Ok(text) = std::fs::read_to_string(&lock) else {
        return Ok(());
    };
    match facade_without_dev_feature(&text) {
        Some(old) => anyhow::bail!(
            "this project's idealyst {old} (locked in {}) is older than this CLI supports: \
             `idealyst dev --web` builds with the facade's `dev` feature, which idealyst \
             {FACADE_DEV_FEATURE_SINCE} introduced. Bump the project's idealyst to \
             {FACADE_DEV_FEATURE_SINCE} or later, or run it with idealyst CLI 1.29 or older.",
            lock.display(),
        ),
        None => Ok(()),
    }
}

/// The locked `idealyst` version when it predates the `dev` feature, from a
/// `Cargo.lock`'s text. A lock holding several `idealyst` versions is judged
/// by its newest, which is the one an app built against it would name.
fn facade_without_dev_feature(lock: &str) -> Option<semver::Version> {
    let doc: toml::Table = lock.parse().ok()?;
    let newest = doc
        .get("package")?
        .as_array()?
        .iter()
        .filter_map(|p| p.as_table())
        .filter(|p| p.get("name").and_then(|n| n.as_str()) == Some("idealyst"))
        .filter_map(|p| semver::Version::parse(p.get("version")?.as_str()?).ok())
        .max()?;
    (newest < FACADE_DEV_FEATURE_SINCE).then_some(newest)
}

/// Cargo features every dev web bundle is built with.
///
/// `idealyst/dev` activates the Robot bridge auto-start + the MCP catalog
/// inventory, forwarded to `runtime-core/dev` by the facade because the app
/// crate is the package cargo builds here and `idealyst` is the one framework
/// package it is sure to name. Spelled out rather than listed in build-web's
/// `FRAMEWORK_FEATURES`: `dev` is a likely name for a feature of the app's
/// own, which `--features dev` must keep reaching. `robot` resolves to `idealyst/robot`
/// (`feature_spec` in build-web) and is what compiles in the relay
/// dial-out that `idealyst::boot::web` gates behind
/// `#[cfg(feature = "robot")]` — without it the browser app cannot dial
/// the relay no matter what URL it is handed.
///
/// Shared by BOTH web paths. A full-stack bundle built without them
/// still registers its relay in `~/.idealyst/apps`, so discovery looks
/// healthy while every verb fails with "no app connected".
fn web_dev_features(no_robot: bool) -> Vec<String> {
    let mut f = vec!["idealyst/dev".to_string()];
    if !no_robot {
        f.push("robot".to_string());
    }
    // The dev-time UI overlay: each node a `ui!` site builds carries a
    // site key and a node index, so the dev loop can address a site's
    // static half. The DESCRIPTOR those numbers refer to is produced
    // from source by `cmd::overlay`, not compiled in — see that module
    // for the measurement that settled it. DEV ONLY: `idealyst build
    // --web` never passes it, so a shipped bundle carries no tags.
    //
    // A cargo feature, so cargo fingerprints it and `config_key` already
    // keys the target dir on `user_features`: flipping it cannot serve a
    // half-tagged build.
    // Spelled as a FRAMEWORK feature (build-web maps it to
    // `idealyst/ui-overlay`), not as two package specs. An app depends
    // on the `idealyst` facade, not on `backend-web`, and naming a
    // package the app does not depend on is a hard cargo error. The
    // facade forwards to both halves: the emission and applier in
    // `runtime-core`, and `backend-web`'s `__idealyst_overlay_patch`,
    // the entry point the livereload script calls when the dev loop
    // decided a save needs no rebuild.
    f.push("ui-overlay".to_string());
    f
}

/// `dev --inspect`: host (or reuse) the Inspector server and open the
/// browser on this session's app. The app is named by the relay's
/// registration id, which is how the server's discovery lists it; without
/// a relay there is no id to name, so the page opens on the app list.
fn start_inspector(relay: Option<&robot_relay::RelayHandle>) -> Result<Option<inspector_server::Server>> {
    let port = inspector_protocol::DEFAULT_PORT;
    let hosted = crate::cmd::inspect::ensure_server(port)?;
    let app = relay.and_then(|r| r.app_id());
    if app.is_none() {
        crate::dlog!("dev", "--inspect: no robot relay in this mode (it runs with --local); pick the app in the Inspector");
    }
    let url = crate::cmd::inspect::page_url(&crate::cmd::inspect::base_url(port), app.as_deref());
    crate::dlog!(
        "dev",
        "Inspector {url}{}",
        if hosted.is_some() { "" } else { " (reusing the running Inspector server)" }
    );
    open_url_in_browser(&url);
    Ok(hosted)
}

/// Whether to host the dev robot relay for this target set. Only in `--local`
/// mode — that's when the framework runs IN the app, so it must dial out; in
/// runtime-server mode the framework runs in the host sidecar where robot is
/// already native. Delivery of the URL differs per platform: desktop natives
/// inherit our process env, iOS-sim gets it via `simctl`, and web-local gets
/// it injected into HTML — at serve time by `dev-http` for a static project,
/// or into the STAGED `index.html` for a full-stack one, whose own server
/// hands that file out and never runs `dev-http`. Android is handled in
/// run-android (manifest placeholder + `adb reverse`), so it's excluded from
/// the env path here.
fn wants_robot_relay(args: &Args, targets: &[Target]) -> bool {
    if !args.local {
        return false;
    }
    targets.iter().any(|t| {
        matches!(
            t,
            Target::Macos
                | Target::Terminal
                | Target::Ios
                | Target::Web
                | Target::Android
        )
    })
}

/// Per-target launcher. Each variant handles its own runtime-server-vs-local
/// branching internally, then either blocks (web's static server) or
/// returns (iOS / Android, which fire-and-forget the device launch).
///
/// `children` is the shared Vec the Ctrl-C handler walks on
/// SIGINT — launchers that produce a `Child` (currently macOS in
/// background mode) push it here so the binary gets killed when
/// the dev session ends.
///
/// `runtime_server_port` is `Some(port)` in runtime-server mode (the
/// CLI has already waited for the host's port-file to land); each
/// per-platform launcher uses it to bake `IDEALYST_DEV_ENDPOINT` into
/// the wrapper build / spawn env.
fn launch_target(
    target: Target,
    dir: &Path,
    args: &Args,
    children: Arc<Mutex<Vec<Child>>>,
    macos_app_pid: Arc<Mutex<Option<u32>>>,
    runtime_server_port: Option<u16>,
) -> Result<()> {
    match target {
        Target::Web => launch_web(dir, args, runtime_server_port, children),
        Target::Ios if args.gpu => initial_native_build("ios", || launch_phone_gpu("ios", dir, args, launch_ios_once)),
        Target::Ios => initial_native_build("ios", || launch_ios(dir, args, runtime_server_port)),
        Target::Android if args.gpu => {
            initial_native_build("android", || launch_phone_gpu("android", dir, args, launch_android_once))
        }
        Target::Android => initial_native_build("android", || launch_android(dir, args, runtime_server_port)),
        Target::Roku => anyhow::bail!(
            "Roku has no dev-mode story yet; use `idealyst build roku` for the package"
        ),
        Target::Macos if args.gpu => {
            initial_native_build("macos", || launch_macos_gpu(dir, args, children, macos_app_pid))
        }
        Target::Macos => initial_native_build("macos", || {
            launch_macos(dir, args, children, macos_app_pid, runtime_server_port)
        }),
        Target::Terminal => launch_terminal(dir, args, runtime_server_port),
        Target::Linux => initial_native_build("linux", || launch_linux(dir, args, children, macos_app_pid)),
        Target::Windows => initial_native_build("windows", || launch_windows(dir, args, children, macos_app_pid)),
    }
}

/// Windows (Win32) launcher — mirror of [`launch_linux`]. Builds the
/// local-mount wrapper via `build-windows` (with the `dev` feature so
/// the Robot bridge auto-starts), then `run-windows` spawns it detached
/// and the `Child` is tracked so Ctrl-C tears it down. The Win32 host
/// has no runtime-server (dev-host streaming) variant yet, so
/// `dev --windows` is local-mount only — no live hot-reload.
fn launch_windows(
    dir: &Path,
    args: &Args,
    children: Arc<Mutex<Vec<Child>>>,
    app_pid: Arc<Mutex<Option<u32>>>,
) -> Result<()> {
    if !args.local {
        crate::dlog!(
            "dev windows",
            "hot-reload (runtime-server) isn't wired for the Win32 host yet — running \
             local-mount (edits require a rebuild + relaunch)"
        );
    }
    crate::dlog!("dev windows", "building + launching native Win32 app…");
    let source = crate::framework_source::resolve(dir)?;
    let app_name = project_app_name(dir);
    pre_launch_clear_registry(dir);

    let mut env_vars = dev_env_vars(dir, args, &app_name, None, None);
    // Tell the app which process launched it (matches the macOS/Linux path).
    env_vars.push((
        "IDEALYST_LAUNCHER_PID".to_string(),
        std::process::id().to_string(),
    ));

    let artifact = run_windows::run(
        dir,
        run_windows::RunOptions {
            release: false,
            source,
            background: true,
            user_features: dev_user_features_native(dir, args),
            env_vars,
        },
    )
    .context("windows dev launch failed")?;
    crate::dlog!(
        "dev windows",
        "running detached ({})",
        artifact.binary.display()
    );

    if let Some(child) = artifact.child {
        *app_pid.lock().unwrap() = Some(child.id());
        children.lock().unwrap().push(child);
    }
    write_catalog_path(dir, &artifact.binary);
    track_project_root(dir);
    Ok(())
}

/// Linux (GTK) launcher — build the local-mount wrapper via
/// `build-linux` (with the `dev` feature so the Robot bridge auto-
/// starts), then `run-linux` spawns it detached and the `Child` is
/// tracked so Ctrl-C tears it down. The GTK host has no runtime-server
/// (dev-host streaming) variant yet, so `dev --linux` is local-mount
/// only — no live hot-reload. `--runtime-server` / the default
/// runtime-server mode fall back to local with a note.
fn launch_linux(
    dir: &Path,
    args: &Args,
    children: Arc<Mutex<Vec<Child>>>,
    app_pid: Arc<Mutex<Option<u32>>>,
) -> Result<()> {
    if !args.local {
        crate::dlog!(
            "dev linux",
            "hot-reload (runtime-server) isn't wired for the GTK host yet — running local-mount \
             (edits require a rebuild + relaunch)"
        );
    }
    crate::dlog!("dev linux", "building + launching native GTK app…");
    let source = crate::framework_source::resolve(dir)?;
    let app_name = project_app_name(dir);
    pre_launch_clear_registry(dir);

    let mut env_vars = dev_env_vars(dir, args, &app_name, None, None);
    // Tell the app which process launched it so its launcher-watchdog
    // exits when this CLI dies (matches the macOS path).
    env_vars.push((
        "IDEALYST_LAUNCHER_PID".to_string(),
        std::process::id().to_string(),
    ));

    let artifact = run_linux::run(
        dir,
        run_linux::RunOptions {
            release: false,
            mode: run_linux::RunMode::Local,
            source,
            background: true,
            user_features: dev_user_features_native(dir, args),
            env_vars,
        },
    )
    .context("linux dev launch failed")?;
    crate::dlog!("dev linux", "running detached ({})", artifact.binary.display());

    if let Some(child) = artifact.child {
        *app_pid.lock().unwrap() = Some(child.id());
        children.lock().unwrap().push(child);
    }
    write_catalog_path(dir, &artifact.binary);
    track_project_root(dir);
    Ok(())
}

/// Terminal launcher — build the TTY binary via `build-terminal`,
/// then `run-terminal` spawns it inheriting stdio. Blocks until the
/// user quits the terminal app (Ctrl-C, `q`, etc.).
///
/// In runtime-server mode the wrapper drops the user crate and
/// connects to the dev-host over WebSocket like the other native
/// runtime-server clients. In local mode it mounts `app()` in
/// process — same shape as the macOS local path.
fn launch_terminal(dir: &Path, args: &Args, runtime_server_port: Option<u16>) -> Result<()> {
    let mode = if args.local {
        run_terminal::RunMode::Local
    } else {
        run_terminal::RunMode::RuntimeServer
    };
    crate::dlog!(
        "dev terminal",
        "building + launching TTY app (mode: {:?})…",
        mode,
    );
    let source = crate::framework_source::resolve(dir)?;
    // Terminal runs on the host machine, so loopback is always the right
    // address. Empty when in local mode.
    let endpoint = runtime_server_port.map(|p| format!("ws://127.0.0.1:{p}"));
    let env_vars = dev_env_vars(dir, args, &project_app_name(dir), None, endpoint.as_deref());
    let artifact = run_terminal::run(
        dir,
        run_terminal::RunOptions {
            release: false,
            mode,
            source,
            user_features: dev_user_features_native(dir, args),
            env_vars,
        },
    )
    .context("terminal dev launch failed")?;
    crate::dlog!("dev terminal", "exited ({})", artifact.binary.display());
    Ok(())
}

/// Web launcher.
///
/// - runtime-server mode: build the wasm bundle with the
///   `dev-hot-reload` feature, then start `web-dev-host` which serves
///   the bundle + reads the dev-server's port-file sentinel +
///   injects `window.IDEALYST_RUNTIME_SERVER_URL` into served HTML.
///   Source changes apply as hot-patches; the page survives saves.
/// - local mode (the default): build the wasm bundle without `dev-hot-reload`,
///   then serve via `dev-http::serve_static`. A file watcher takes
///   each save through the three tiers in the module doc: an overlay
///   patch, a wasm hot patch with page state kept, or a rebuild that
///   reloads the page.
fn launch_web(
    dir: &Path,
    args: &Args,
    runtime_server_port: Option<u16>,
    children: Arc<Mutex<Vec<Child>>>,
) -> Result<()> {
    use dev_http::{serve_static, AasContext, PreloadContext, ReloadContext};

    let source = crate::framework_source::resolve(dir)?;
    protect_configured_web_build(dir, args, &source, runtime_server_port.is_some())?;
    // Wire mode builds only the thin client (`wire_web_features`), which
    // names no `idealyst/dev`.
    if runtime_server_port.is_none() {
        check_facade_has_dev_feature(dir)?;
    }

    // Full-stack projects (those declaring a `server_bin` or a
    // standalone `server_manifest`) bypass the built-in static-file dev
    // server entirely — their own server serves both the wasm bundle AND
    // the `/_srv/*` API same-origin. We build the bundle, watch + rebuild
    // on save, and run the server (see `launch_web_with_backend`).
    let manifest = parse_manifest(dir)?;
    if manifest.app.server_bin.is_some() || manifest.app.server_manifest.is_some() {
        return launch_web_with_backend(
            dir,
            args,
            &source,
            &manifest,
            children,
            runtime_server_port,
        );
    }

    // Past the full-stack branch there is no project server, so the
    // CLI's own static-file server owns the port: `--port` when given,
    // else the built-in default.
    let web_port = args.port.unwrap_or(DEFAULT_WEB_PORT);

    // `[package.metadata.idealyst.app.web].preload_fonts` from the
    // manifest. dev-http splices these into served HTML so the dev
    // loop matches what `build-web`'s `stage_bundle` ships in the
    // deployed bundle. Empty list = no preload tags, default behavior.
    let preload_ctx = (!manifest.app.web.preload_fonts.is_empty()).then(|| PreloadContext {
        font_paths: manifest.app.web.preload_fonts.clone(),
    });

    // Default index.html served when the project ships none, so
    // `idealyst dev --web` works without hand-authored boilerplate. A
    // project's own index.html still wins — dev-http only falls back to
    // this when the file is absent. Same generator `build-web` uses when
    // staging a deploy bundle, so dev and build behave identically.
    let fallback_index = build_web::default_index_html(&manifest.app.name, &manifest.lib_name);

    // Framework-managed dev assets — favicons today; other generated
    // dev-time outputs as they land. Lives under `target/idealyst/dev/web/`
    // by convention (matches what build writes to its staging dir, but
    // out of the way of the user's project tree). `dev-http` overlays
    // this on top of the project root so `/favicon.ico` resolves
    // without any committed file.
    //
    // In local mode we allocate the `ReloadSignal` up-front so the
    // icon-source watcher can bump it on SVG edits — same signal the
    // wasm rebuild watcher uses, so SSE clients reload on any change
    // regardless of origin. Runtime-server mode skips the watcher
    // (its hot-patch loop is separate; favicon updates wait for a
    // manual reload, which is a rare-edge concern).
    let local_signal = (args.local).then(dev_reload::ReloadSignal::new);
    let (overlay_ctx, mut head_ctx) = sync_dev_web_overlay(dir, local_signal.clone())?;

    if !args.local {
        // ── 1. wasm shim that connects to the runtime-server host ────────────
        if !args.no_build {
            crate::dlog!(
                "dev web",
                "building wasm shim with runtime-server…"
            );
            dev_reload::build_once(
                dir,
                &dev_reload::BuildOptions {
                    source: source.clone(),
                    // One feature flipped on for the wasm build:
                    // `runtime-server` (bare, wrapper-local) switches
                    // the generated `start()` from a local mount to a
                    // `WireBackend` + `connect_web` against the URL
                    // injected as `window.IDEALYST_RUNTIME_SERVER_URL`.
                    // Without this the browser would render locally and
                    // never open the WebSocket, so the runtime-server
                    // sidecar would log `notifying 0 session(s) to
                    // re-render` on every rebuild.
                    //
                    // Nothing hot-reload-shaped belongs on the WASM
                    // side: in runtime-server mode the browser is a thin
                    // wire client that runs none of the user's code, so
                    // every tier — overlay patch, subsecond hot patch,
                    // respawn — happens in the native sidecar and
                    // reaches this bundle as ordinary wire commands.
                    // See docs/hot-reload.md.
                    features: wire_web_features(),
                    bundle_out_dir: None,
                    robot_relay_url: None,
                    head_script: None,
                    // Not wire mode: only the full-stack dev loop stages a sidecar URL.
                    runtime_server_url: None,
                    // Unreachable with premint flags set: run() bails on
                    // premint in runtime-server mode, and this is that arm.
                    premint: false,
                    premint_only: false,
                    premint_report: false,
                    // No `--no-split` here: the wire-mode shim is a
                    // thin client the user never iterates on, so the
                    // compaction is worth more than the packaging time.
                    wasm_split: true,
                    // Set only by the --local web loop when the hot-patch tier is armed.
                    hot_patch: false,
                    experimental_build: false,
                    no_watch: args.no_watch,
                    debuginfo: build_web::DebugInfo::default(),
                    dev_opt: build_web::DevOpt::default(),
                    reporter: dev_events::global(),
                },
            )
            .context("web build failed (runtime-server)")?;
        }

        // The dev-server lives on this machine, so the browser always
        // reaches it at loopback. The CLI has the port (resolved
        // synchronously above before any platform launch); inject it
        // into the served HTML as `window.IDEALYST_RUNTIME_SERVER_URL`.
        let url = runtime_server_port.map(|p| format!("ws://127.0.0.1:{p}"));
        let aas_url = Arc::new(Mutex::new(url));

        let ctx = AasContext { aas_url };
        crate::dev_log::emit(dev_events::DevEvent::ServerReady {
            target: "web".into(),
            kind: dev_events::ServerKind::RuntimeServerBridged,
            url: format!("http://{}:{}", args.web_host(), web_port),
        });
        // Fire-and-forget browser open — matches the iOS sim
        // `open -a Simulator` UX. Spawned before `serve_static`
        // (which blocks forever) and TCP-polls until the bind lands
        // so we don't beat the server to the punch.
        spawn_browser_opener(args.web_host(), web_port, args.no_open);
        // No livereload here — the sidecar applies every save and the
        // page is a wire client — but the page still gets the session's
        // build state for its status overlay, and the event stream, over
        // a signal whose generation never moves.
        let state_signal = dev_reload::ReloadSignal::new();
        crate::dev_log::attach_signal(&state_signal);
        serve_static(
            args.web_host(),
            web_port,
            dir,
            // No relay: in runtime-server mode the app (and its robot
            // bridge) runs in the native sidecar, not the page.
            Some(ReloadContext { signal: state_signal, relay: None }),
            Some(ctx),
            preload_ctx,
            overlay_ctx.clone(),
            head_ctx.clone(),
            Some(fallback_index.clone()),
            false,
        )?;
        Ok(())
    } else {
        // ── Local-render mode: livereload-driven hot-reload. ───────
        // Signal was allocated above so the icon-source watcher could
        // attach to it; reuse it for the wasm rebuild watcher and the
        // SSE stream so all change sources fan into one reload event.
        let signal = local_signal.expect("local_signal allocated for local mode");
        // The page's acks (patch applied, reloading, …), its build-state
        // overlay, the event stream and the panel's rebuild key all go
        // through this signal.
        crate::dev_log::attach_signal(&signal);
        if !args.no_build {
            // The overlay's build-time half — the descriptor set for
            // this crate's `ui!` sites — is written by the watcher
            // itself, once the initial build has actually happened. See
            // `dev_reload::watch_loop`.
            //
            // `dev_reload::start_with` does the first build
            // synchronously and then keeps a watcher thread alive in
            // the returned handle — after a failed first build too: it
            // is reported, and the next save builds again. Forget the
            // handle: it lives as long as the HTTP serve loop below.
            //
            // `idealyst/dev` is what activates the Robot
            // bridge auto-start + the MCP catalog inventory. It's
            // part of the dev configuration — not an opt-in — so
            // the MCP server can attach without any user action.
            let handle = dev_reload::start_with(
                dir,
                signal.clone(),
                dev_reload::BuildOptions {
                    source: source.clone(),
                    // The web build has no wrapper: cargo builds the app, so
                    // the framework features go through the `idealyst` facade
                    // (see `web_dev_features`). It needs no
                    // `runtime-shared/robot`: a browser app can't host the TCP
                    // bridge, it dials a relay through `idealyst/robot`.
                    //
                    // Robot is on by default in dev → add `robot`
                    // (→ `backend-web/robot`) so the local web bundle dials
                    // the relay run() hosts. --no-robot opts out.
                    features: local_web_features(args),
                    bundle_out_dir: None,
                    // `dev-http` injects the relay URL at serve time on
                    // this path (see below) — there is no staged
                    // `index.html` to write it into.
                    robot_relay_url: None,
                    head_script: None,
                    // Not wire mode: only the full-stack dev loop stages a sidecar URL.
                    runtime_server_url: None,
                    premint: args.premint,
                    premint_only: args.premint_only,
                    premint_report: args.premint_report,
                    // `--no-split`: skip the pass on every rebuild,
                    // trading a bigger served wasm for a shorter
                    // packaging tail. Splitting stays the default.
                    wasm_split: args.split,
                    hot_patch: hot_patch_armed(args),
                    experimental_build: web_additive_wanted(args),
                    no_watch: args.no_watch,
                    debuginfo: args.debuginfo_setting()?,
                dev_opt: args.dev_opt_setting()?,
                reporter: dev_events::global(),
                },
            )?;
            std::mem::forget(handle);
        }

        // ── Premint dev: the pkg-into-project path rewrites no
        //    index.html, so splice the stylesheet <link> into served
        //    HTML here — the same tag (incl. the font-families dedup
        //    attribute) the staged deploy bundle gets. Injected once
        //    from the initial build's CSS: the filename never changes
        //    across rebuilds and dev-http serves everything no-store,
        //    so each livereload refetches the fresh bytes. (Families
        //    could in principle drift on a rebuild that adds a font;
        //    worst case is one duplicate font fetch until the dev
        //    server restarts — not worth per-reload HTML rewriting.)
        if args.premint || args.premint_only || args.premint_report {
            let css_path = dir.join("pkg").join(build_web::PREMINT_CSS_NAME);
            // A first build that failed wrote no CSS yet; the build that
            // recovers it will, under the same name, so the link goes in
            // anyway — only the font-family dedup attribute is lost.
            let css = std::fs::read_to_string(&css_path).or_else(|e| {
                if args.no_build {
                    Err(e)
                } else {
                    Ok(String::new())
                }
            });
            match css {
                Ok(css) => {
                    let tag = build_web::premint_css_link_tag(
                        build_web::PREMINT_CSS_NAME,
                        &build_web::premint_font_families(&css),
                    );
                    head_ctx = Some(match head_ctx.take() {
                        Some(mut h) => {
                            h.html.push('\n');
                            h.html.push_str(&tag);
                            h
                        }
                        None => dev_http::HeadInjectionContext { html: tag },
                    });
                    crate::dlog!(
                        "dev web",
                        "premint: linked pkg/{} into served HTML",
                        build_web::PREMINT_CSS_NAME,
                    );
                }
                // Reachable with --no-build and no prior premint build —
                // the served page would boot with zero minted classes
                // (guard disarms on an empty scan under --premint, or
                // everything panics under --premint-only), so say why.
                Err(e) => crate::dlog!(
                    "dev web",
                    "premint: cannot read {} ({e}) — with --no-build the CSS must \
                     already exist from a previous premint build",
                    css_path.display(),
                ),
            }
        }
        // With the relay this session hosts, the page also reaches it on
        // its own origin (`dev_http::ROBOT_RELAY_URL`) — see below.
        let ctx = ReloadContext {
            signal,
            relay: relay_socket_addr(std::env::var("IDEALYST_ROBOT_RELAY_URL").ok().as_deref()),
        };

        // ── Robot-on-web: run() hosts the relay and exported
        //    IDEALYST_ROBOT_RELAY_URL; inject it so the browser app dials in.
        //    The page dials its own origin's `/__idealyst/relay` first (the
        //    splice above — the one route a forwarded app port always has)
        //    and this URL second. (Default on; --no-robot leaves the env
        //    unset and skips this.)
        // The head without the relay and page-environment tags: an
        // `idealyst test --workers` worker gets its own of those.
        let worker_head_base = head_ctx.as_ref().map(|h| h.html.clone()).unwrap_or_default();
        if let Ok(url) = std::env::var("IDEALYST_ROBOT_RELAY_URL") {
            // Same tag builder the staged-bundle path uses, so both
            // web paths advertise the relay identically — and both
            // escape a URL that ultimately came from the environment.
            let script = build_web::robot_relay_script_tag(&url);
            head_ctx = Some(match head_ctx.take() {
                Some(mut h) => {
                    h.html.push('\n');
                    h.html.push_str(&script);
                    h
                }
                None => dev_http::HeadInjectionContext { html: script },
            });
            crate::dlog!("dev web", "robot relay URL injected ({url})");
        }
        // `idealyst test` drives this page, and `--app-env`: say so to the
        // app, which has no environment to read them from
        // (`robot::is_test_driven`, `window.IDEALYST_APP_ENV`).
        let script = page_env_scripts(args);
        if !script.is_empty() {
            head_ctx = Some(match head_ctx.take() {
                Some(mut h) => {
                    h.html.push('\n');
                    h.html.push_str(&script);
                    h
                }
                None => dev_http::HeadInjectionContext { html: script },
            });
        }

        crate::dev_log::emit(dev_events::DevEvent::ServerReady {
            target: "web".into(),
            kind: dev_events::ServerKind::Livereload,
            url: format!("http://{}:{}", args.web_host(), web_port),
        });
        spawn_browser_opener(args.web_host(), web_port, args.no_open);
        // Headless web client: with no display, nothing would ever load the
        // served page, so the app never dials the relay and the robot bridge
        // stays empty (MCP wait_for_app times out). Auto-launch a headless
        // browser when the relay is active and no display exists.
        let relay_active = std::env::var("IDEALYST_ROBOT_RELAY_URL").is_ok();
        if crate::headless_client::should_launch(
            args.headless_client,
            args.no_headless_client,
            relay_active,
            crate::headless_client::has_display(),
        ) {
            spawn_headless_client(args.web_host(), web_port, dir, Arc::clone(&children));
        }
        // `idealyst test --workers` serves its other workers the same way.
        if launched_by_test() {
            let template = super::test::workers::WorkerTemplate::Static {
                root: dir.to_path_buf(),
                head_base: worker_head_base,
                preload_fonts: preload_ctx.as_ref().map(|p| p.font_paths.clone()).unwrap_or_default(),
                overlay_roots: overlay_ctx.as_ref().map(|o| o.roots.clone()).unwrap_or_default(),
                fallback_index: fallback_index.clone(),
            };
            if let Err(e) = template.write(&project_state_dir(dir)) {
                crate::dlog!("dev", "cannot write the test worker template: {e:#}");
            }
        }
        serve_static(
            args.web_host(),
            web_port,
            dir,
            Some(ctx),
            None,
            preload_ctx,
            overlay_ctx,
            head_ctx,
            Some(fallback_index),
            false,
        )?;
        Ok(())
    }
}

/// Generate dev-time framework assets (favicons today) into
/// `<project>/target/idealyst/dev/web/` and produce the dev-http
/// contexts that overlay-serve them and splice the corresponding
/// `<head>` tags into served HTML. Returns `(None, None)` when the
/// project has no `[package.metadata.idealyst.app.icon]` block —
/// nothing to overlay, nothing to inject.
///
/// Also spawns an SVG-source watcher when `reload_signal` is
/// supplied: when the project's icon source files change, the
/// closure re-runs `sync_web_icons` (cache busts on content change)
/// and bumps the signal so connected browsers reload. Detached
/// thread; runs for the lifetime of the dev server.
fn sync_dev_web_overlay(
    project_dir: &Path,
    reload_signal: Option<Arc<dev_reload::ReloadSignal>>,
) -> Result<(
    Option<dev_http::OverlayContext>,
    Option<dev_http::HeadInjectionContext>,
)> {
    let overlay_dir = project_target(project_dir)
        .join("idealyst")
        .join("dev")
        .join("web");
    let mut have_overlay = false;
    let mut head: Option<dev_http::HeadInjectionContext> = None;

    // ── Icons (optional) — only when the project declares an icon block ──
    if let Some(config) = icon_gen::load_config_from_manifest(project_dir)? {
        let block = config.resolved_for(icon_gen::Target::Web);
        if icon_gen::sync_web_icons(Some(&block), &overlay_dir)?.is_some() {
            have_overlay = true;
            head = Some(dev_http::HeadInjectionContext {
                html: icon_gen::web_icon_link_tags(),
            });
            crate::dlog!(
                "dev web",
                "icon overlay → {} (favicon.ico + 192/512/180)",
                overlay_dir.display()
            );

            // Spawn the SVG watcher. The block carries already-canonical
            // paths to the source/foreground SVGs; rerun the same sync on
            // change and rebuild the resolved block fresh each time.
            if let Some(signal) = reload_signal.clone() {
                let mut watch_paths = Vec::new();
                if let Some(p) = block.source.as_ref() {
                    watch_paths.push(p.clone());
                }
                if let Some(p) = block.foreground.as_ref() {
                    watch_paths.push(p.clone());
                }
                watch_paths.push(project_dir.join("Cargo.toml"));
                let project_owned = project_dir.to_path_buf();
                let overlay_owned = overlay_dir.clone();
                let (handle, control) = dev_reload::start_watch_with(
                    watch_paths,
                    signal,
                    "icon",
                    dev_events::global(),
                    crate::dev_log::no_watch(),
                    move || {
                    let cfg = icon_gen::load_config_from_manifest(&project_owned)?;
                    let Some(cfg) = cfg else {
                        // No icon config — nothing regenerated, so nothing
                        // downstream needs waking.
                        return Ok(dev_reload::Rebuilt::Unchanged);
                    };
                    let block = cfg.resolved_for(icon_gen::Target::Web);
                    icon_gen::sync_web_icons(Some(&block), &overlay_owned)?;
                    Ok(dev_reload::Rebuilt::Changed)
                    },
                )?;
                crate::dev_log::register_rebuilder("icon", std::sync::Arc::new(move |n| control.request_rebuild_numbered(n)));
                std::mem::forget(handle);
            }
        }
    }

    // ── Service worker (optional) — what the dependency graph contributes ──
    // The same composed `idealyst-sw.js` `build-web` stages into a deployed
    // bundle, served from the overlay at the root, plus the marker that has
    // the page register it. Recomposed when a contributed handler file
    // changes, so editing one doesn't need a dev restart.
    let manifest = parse_manifest(project_dir)?;
    let registration = build_web::service_worker::Registration::parse(
        manifest.app.web.service_worker_registration.as_deref(),
    )?;
    let contributions = build_web::service_worker::discover(&project_dir.join("Cargo.toml"))?;
    std::fs::create_dir_all(&overlay_dir)
        .with_context(|| format!("create {}", overlay_dir.display()))?;
    if build_web::service_worker::stage(&overlay_dir, &contributions)? {
        have_overlay = true;
        if registration == build_web::service_worker::Registration::Auto {
            let marker = build_web::service_worker::marker_script_tag();
            head = Some(match head.take() {
                Some(mut h) => {
                    h.html.push_str(&marker);
                    h
                }
                None => dev_http::HeadInjectionContext { html: marker },
            });
        }
        crate::dlog!(
            "dev web",
            "service worker → {} ({} handler file(s))",
            overlay_dir.join(build_web::service_worker::FILE_NAME).display(),
            contributions.len()
        );
        if let Some(signal) = reload_signal.clone() {
            let mut watch_paths: Vec<PathBuf> = contributions.iter().map(|c| c.path.clone()).collect();
            watch_paths.push(project_dir.join("Cargo.toml"));
            let project_owned = project_dir.to_path_buf();
            let overlay_owned = overlay_dir.clone();
            let (handle, control) = dev_reload::start_watch_with(
                watch_paths,
                signal,
                "service-worker",
                dev_events::global(),
                crate::dev_log::no_watch(),
                move || {
                    let contributions =
                        build_web::service_worker::discover(&project_owned.join("Cargo.toml"))?;
                    build_web::service_worker::stage(&overlay_owned, &contributions)?;
                    Ok(dev_reload::Rebuilt::Changed)
                },
            )?;
            crate::dev_log::register_rebuilder(
                "service-worker",
                std::sync::Arc::new(move |n| control.request_rebuild_numbered(n)),
            );
            std::mem::forget(handle);
        }
    }

    // ── Fonts (optional) — stage `[web].font_dirs` into the overlay ──────
    // Mirrors what `build-web` stages into the deployed bundle, so a library
    // can own its typeface's font files and `idealyst dev` serves `/fonts/*`
    // without a per-app copy or symlink. Each dir → `<overlay>/<final-name>/`.
    for d in &manifest.app.web.font_dirs {
        let src = project_dir.join(d);
        if !src.is_dir() {
            anyhow::bail!(
                "[package.metadata.idealyst.app.web].font_dirs entry {:?} is not a directory \
                 (resolved to {})",
                d,
                src.display(),
            );
        }
        if let Some(name) = src.file_name() {
            let dest = overlay_dir.join(name);
            copy_dir_all(&src, &dest)?;
            have_overlay = true;
            crate::dlog!("dev web", "font overlay → {}", dest.display());
        }
    }

    if have_overlay {
        Ok((
            Some(dev_http::OverlayContext {
                roots: vec![overlay_dir],
            }),
            head,
        ))
    } else {
        Ok((None, None))
    }
}

/// Recursively copy `src` into `dst` (creating `dst`). Used to stage external
/// `font_dirs` into the dev web overlay.
fn copy_dir_all(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir_all(&from, &to)?;
        } else if entry.file_type()?.is_file() {
            std::fs::copy(&from, &to)?;
        }
    }
    Ok(())
}

/// SSR launcher — builds the wasm bundle (so the SSR server can serve
/// it for hydration / serve fonts alongside), then builds the SSR
/// wrapper binary (via `build-ssr`) and spawns it. `static_only=true`
/// passes `--static` to the spawned binary, suppressing the boot
/// `<script>`. The wrapper binary itself reads the same args the
/// website's `examples/serve.rs` does, so the CLI just translates the
/// flag set; the wrapper handles the actual SSR loop.
///
/// Stays on the local-mode wasm bundle (no `aas`/`hot-reload`
/// features). Runtime-server-bridged hydration is conceptually out of
/// scope here — `--ssr` is for "render the site server-side and let
/// the in-page wasm hydrate it"; the runtime-server sidecar is a
/// different mode that doesn't pair naturally with per-request SSR.
fn launch_ssr(
    dir: &Path,
    args: &Args,
    static_only: bool,
    children: Arc<Mutex<Vec<Child>>>,
) -> Result<()> {
    let label = if static_only { "dev static" } else { "dev ssr" };
    let port = if static_only {
        args.static_port.unwrap_or(DEFAULT_STATIC_PORT)
    } else {
        args.ssr_port.unwrap_or(DEFAULT_SSR_PORT)
    };
    let addr = http_authority(args.web_host(), port);

    let source = crate::framework_source::resolve(dir)?;

    // Stage the bundle in the dev session's scratch dir
    // (`dev_web_bundle_dir` — NEVER `<project>/dist/web`, see there).
    // SSR (hydrate) needs `/pkg/<lib>.js` so the page can boot;
    // `--static` doesn't need the JS but still needs the fonts in
    // `<bundle>/fonts/` for the first paint to use the real typeface.
    // One build covers both — same flags as `idealyst build --web`
    // (local-mode bundle, no `aas` / `hot-reload`). The SSR binary is
    // handed the dir as `--static-dir`, so it follows wherever this
    // stages.
    let bundle_dir = dev_web_bundle_dir(dir);
    if !args.no_build {
        crate::dlog!(label, "building wasm bundle (for hydration / fonts)…");
        let _ = build_web::build(
            dir,
            build_web::BuildOptions {
            // Dev/docs/run builds keep the full vocabulary: `--primitives`
            // is a release-bundle lever, and dropping one mid-session would
            // panic at mount rather than degrade.
            primitives: None,
            premint_only: false,
            premint_report: false,
                release: false,
                source: source.clone(),
                user_features: args.features.clone(),
                bundle_out_dir: Some(bundle_dir.clone()),
                robot_relay_url: None,
                head_script: None,
                // Not wire mode: only the full-stack dev loop stages a sidecar URL.
                runtime_server_url: None,
                gzip: false,
                brotli: false,
                strip_panics: false,
                // Always on in `dev --ssr` mode — the bundle is going
                // to hydrate the server's DOM.
                hydrate: true,
                // Dev builds skip data pruning — iteration speed beats
                // bundle size, and the heuristic adds a pass per
                // rebuild.
                prune_dead_data_min: None,
                premint: false,
                // Honors the same `--no-split` the local-web dev path
                // does — this rebuilds the same wasm on every save.
                wasm_split: args.split,
                // Set only by the --local web loop when the hot-patch tier is armed.
                hot_patch: false,
                debuginfo: args.debuginfo_setting()?,
                dev_opt: args.dev_opt_setting()?,
                reporter: dev_events::global(),
                },
        )
        .with_context(|| "wasm build for SSR mode failed")?;
    }

    // Build the native SSR wrapper binary.
    crate::dlog!(label, "building SSR wrapper binary…");
    let artifact = build_ssr::build(
        dir,
        build_ssr::BuildOptions {
            release: false,
            source: source.clone(),
            user_features: app_feature_specs(&project_app_name(dir), &args.features),
            // Premint posture mirrors the wasm leg above so
            // server-stamped classes match the hydrating bundle's.
            premint: args.premint || args.premint_only || args.premint_report,
            premint_only: args.premint_only,
            premint_report: args.premint_report,
        },
    )
    .with_context(|| "SSR wrapper build failed")?;

    // Spawn the binary. It blocks accepting connections; tracking it
    // in `children` ensures Ctrl-C tears it down with the rest.
    let mut cmd = Command::new(&artifact.binary);
    cmd.arg("--addr").arg(&addr);
    cmd.arg("--static-dir").arg(&bundle_dir);
    if static_only {
        cmd.arg("--static");
    }
    crate::dlog!(
        label,
        "{} HTTP at http://{}",
        if static_only { "SSR (static)" } else { "SSR + hydration" },
        addr,
    );
    let child = cmd
        .spawn()
        .with_context(|| format!("spawn SSR binary {}", artifact.binary.display()))?;
    children.lock().unwrap().push(child);

    // The worker thread blocks here until the process is killed (by
    // the Ctrl-C handler walking `children`). We wait by polling — the
    // `Child` itself is owned by `children` now and we can't take a
    // reference back out cleanly through the Mutex without a more
    // involved structure. Sleep-loop is fine; the loop exits when the
    // process dies and the dev process winds down.
    loop {
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}

/// Where the dev loop builds AND runs the project's server.
///
/// Never the workspace's own `target/`. Cargo takes an exclusive lock on
/// a build directory for the duration of a build, so sharing `target/`
/// means any concurrent `cargo check` in the tree — rust-analyzer, a CI
/// script, a second agent — blocks the dev server's rebuild, and vice
/// versa. On a busy tree that alone keeps the port down for minutes at a
/// time, which is indistinguishable from the server being broken.
///
/// Rooted at [`cli_target_root`](crate::framework_source::cli_target_root)
/// — the cargo WORKSPACE's target, not the app crate's — so every app of a
/// workspace builds its server into ONE `idealyst-dev-server/`. Apps that
/// declare the same server package (CrewForge's `app-main` and
/// `app-checkin` both run `crewforge-server`) then share one copy of its
/// units instead of each paying a cold build into its own; two sessions
/// building at once serialise on cargo's lock for that dir. Different
/// server packages or feature sets coexist there the way they do in any
/// target dir (units are keyed by package + features). `server_watch_setup`'s `cargo build` and `spawn_backend`'s
/// `cargo run` MUST both go through here — pointing them at different
/// dirs would make every respawn a fresh compile with the port closed.
///
/// EXCEPT with `--shared-target`, which puts the server build in the
/// workspace's own `target/` on purpose. The isolation above trades one
/// lock wait for a second copy of every host dependency, and on an
/// unattended cloud box that trade is backwards: nothing there runs
/// rust-analyzer, the agent's own `cargo test` is the only other cargo
/// in the tree, and serialising the two on one lock is what stops them
/// running concurrently into swap. Measured on the CrewForge fleet: the
/// isolated dir cost every box a 344-crate
/// cold build of `crewforge-api --features server` that the workspace
/// target already held, and the same artifact a third time for
/// `cargo test`. Shared, the seed's one warm build serves all three.
///
/// A laptop with an IDE open keeps the default.
fn server_target_dir(project_dir: &Path, shared: bool) -> PathBuf {
    server_target_dir_at(project_dir, shared, server_opt_level())
}

/// [`server_target_dir`] for a server built at `--optimized` `opt_level`.
fn server_target_dir_at(project_dir: &Path, shared: bool, opt_level: Option<u8>) -> PathBuf {
    use crate::framework_source::{cargo_workspace_target_dir, cli_target_root};
    // An optimized server never shares a dir with the dev one: its units
    // differ, and the final binary would overwrite the other's. Beside it,
    // under the same root, so a cache can keep it as a unit.
    if let Some(level) = opt_level {
        let dir = format!("{DEV_SERVER_TARGET_DIR}-opt{level}");
        return match (shared, crate::framework_source::resolve(project_dir)) {
            (true, _) => cargo_workspace_target_dir(project_dir)
                .map(|t| build_ios::isolated_target(t, build_ios::session_isolation()))
                .unwrap_or_else(|| project_target(project_dir))
                .join(dir),
            (false, Ok(source)) => cli_target_root(&source, project_dir, None).join(dir),
            (false, Err(_)) => project_target(project_dir).join(dir),
        };
    }
    if shared {
        // The PROJECT's workspace target, as cargo itself resolves it —
        // NOT `framework_source::cargo_target_dir`, which for a
        // registry-sourced app is `<app crate>/target`, a directory
        // nothing else in the tree builds into. Measured on a
        // CrewForge box: that path gave the dev
        // server a cold 19-minute build of the server binary into a
        // third 7 GB copy of the dependency graph, concurrent with the
        // agent's `cargo test`, which is the exact contention the flag
        // exists to remove.
        //
        // With no answer from cargo (no cargo on PATH, a manifest that
        // does not parse) the project-local dir is the closest thing
        // left.
        return cargo_workspace_target_dir(project_dir)
            .map(|t| build_ios::isolated_target(t, build_ios::session_isolation()))
            .unwrap_or_else(|| project_target(project_dir));
    }
    match crate::framework_source::resolve(project_dir) {
        Ok(source) => cli_target_root(&source, project_dir, None).join(DEV_SERVER_TARGET_DIR),
        // Resolution only fails when the framework source can't be
        // determined at all. Isolation matters more than the cross-app
        // sharing, so fall back to a project-local dir — never `target/`.
        Err(_) => project_target(project_dir).join(DEV_SERVER_TARGET_DIR),
    }
}

/// [`server_target_dir`] for a dev session that is about to build there:
/// also reclaims the per-app dir an older CLI used, and says so.
fn session_server_target_dir(project_dir: &Path, shared: bool) -> PathBuf {
    let target = server_target_dir(project_dir, shared);
    let reclaimed = remove_legacy_dev_server_dir(project_dir, &target);
    if reclaimed > 0 {
        crate::dlog!(
            "dev",
            "removed the old per-app server build {} ({} MB); the server now builds in {}",
            project_dir.join("target").join(DEV_SERVER_TARGET_DIR).display(),
            reclaimed / (1024 * 1024),
            target.display(),
        );
    }
    target
}

/// Directory name of the dev server's isolated build, under the CLI
/// target root (see [`server_target_dir`]).
const DEV_SERVER_TARGET_DIR: &str = "idealyst-dev-server";

/// Remove the per-app `<app crate>/target/idealyst-dev-server/` an older
/// CLI built into, now that the server builds under the workspace target
/// (see [`server_target_dir`]). Each one is a full, now-unused copy of the
/// server's dependency graph — 22–27 GB apiece in CrewForge. Skipped while
/// any build holds its cargo locks (a session of an older CLI may still be
/// using it), and never fatal: a dir we fail to remove costs disk, not a
/// dev session. Returns the bytes reclaimed.
fn remove_legacy_dev_server_dir(project_dir: &Path, current: &Path) -> u64 {
    let legacy = project_dir.join("target").join(DEV_SERVER_TARGET_DIR);
    if !legacy.is_dir() || same_dir(&legacy, current) {
        return 0;
    }
    let Some(locks) = build_ios::target_gc::CargoBuildLocks::try_acquire_all(&legacy) else {
        return 0;
    };
    let bytes = build_ios::target_gc::dir_size(&legacy);
    let removed = std::fs::remove_dir_all(&legacy).is_ok();
    drop(locks);
    if removed { bytes } else { 0 }
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Where `idealyst dev` stages the web bundle it serves — for the
/// full-stack (`server_bin` / `server_manifest`) and the SSR / static
/// shapes alike: `<project>/target/idealyst/dev/dist/web`.
///
/// NEVER `<project>/dist/web`. That directory is the output of
/// `idealyst build --web` (and `run server`) — the build ARTIFACT a
/// deploy script snapshots — while the dev loop restages on every save,
/// from a process that is running whenever anyone is working on the
/// tree. Sharing the directory makes the collision the normal state, not
/// a corner case: a save between `idealyst build --web --release`
/// returning and the deploy script copying replaces the release bundle
/// (or SSG output) with a debug one whose `index.html` dials the
/// dev-reload socket on `127.0.0.1` — and nothing downstream can notice.
///
/// The dev bundle is scratch and lives with the session's other scratch
/// — `target/idealyst/dev/web` already holds the static path's overlay
/// (icons, injected head) — so `dist/` is written only by `build` and
/// `run server`. Project-local `target/` rather than the framework's
/// `cargo_target_dir`: sibling apps in one workspace share the latter,
/// and two dev sessions (CrewForge runs `app-main` and `app-checkin`
/// side by side) would restage over each other.
///
/// Both server shapes learn the dir through `WEB_DIST` (`spawn_backend`
/// exports it), which every in-tree full-stack server resolves before
/// its baked fallback — `full_stack_example_servers_serve_where_the_cli_stages`
/// pins that. A server that ignores `WEB_DIST` and serves the baked
/// `dist/web` will 404 under dev; that is the server's bug to fix, not
/// a reason to stage into the artifact dir again.
fn dev_web_bundle_dir(project_dir: &Path) -> PathBuf {
    project_target(project_dir)
        .join("idealyst")
        .join("dev")
        .join("dist")
        .join("web")
}

/// The livereload + overlay `<script>` for the full-stack shape.
///
/// A full-stack project's own server hands out `index.html` and
/// `dev-http` never runs as a file server for it, so there is no
/// serve-time injection to hook — without this the page has no push
/// channel at all and gets neither livereload nor overlay patches.
///
/// The page tries the stream on its OWN origin first: a server built on
/// the framework's router proxies `/__idealyst/*` to the session
/// (`server::dev_stream`), and the page's origin is the one address that
/// is reachable wherever the page is — a devcontainer forwards the app's
/// port and nothing else, and a page pointed only at the session's
/// loopback port retried it forever with no overlay and no patches. It
/// falls back to the stream's own port (ABSOLUTE, answering with CORS —
/// see `dev_http::serve_signal_only`) when the relative URL answers with
/// something that is not the stream.
fn full_stack_reload_script(sse_port: Option<u16>) -> Option<String> {
    let port = sse_port?;
    Some(dev_http::reload_script_tag_with_fallback(
        dev_http::RELOAD_SSE_URL,
        Some(&format!("http://127.0.0.1:{port}{}", dev_http::RELOAD_SSE_URL)),
    ))
}

/// Build options for the full-stack path's web bundle.
///
/// Split out as a pure function so the robot wiring is testable: the
/// loop it feeds spawns cargo, a file watcher and a server child, and
/// the bug it guards against (see [`web_dev_features`]) was invisible
/// for exactly as long as nothing asserted on these values.
fn full_stack_bundle_options(
    args: &Args,
    source: &build_ios::FrameworkSource,
    dist_web: PathBuf,
    relay_url: Option<String>,
    sse_port: Option<u16>,
    runtime_server_port: Option<u16>,
) -> Result<dev_reload::BuildOptions> {
    // Wire mode: the browser runs none of the app's code, it replays
    // what the sidecar sends. The bundle is a THIN CLIENT, so it is
    // built with the one feature that switches `idealyst::boot::web`
    // from a local mount to `connect_web`, and with none of the
    // local-render dev features — the overlay tags, the robot dial-out
    // and the catalog inventory all belong to code that runs in the
    // sidecar now, and compiling them here would only inflate a bundle
    // nobody iterates on.
    let wire = runtime_server_port.is_some();
    let features = if wire {
        wire_web_features()
    } else {
        local_web_features(args)
    };
    Ok(dev_reload::BuildOptions {
        source: source.clone(),
        // Robot-on-web, same as the static path — see
        // `web_dev_features`.
        features,
        // Stage the full bundle into the dev staging dir for BOTH
        // shapes — it's the dir the server is told to serve (`WEB_DIST`).
        // `None` here would sync `pkg/` into
        // the project root instead, which no server reads → stale
        // browser.
        bundle_out_dir: Some(dist_web),
        // This project's own server hands out the staged `index.html` as
        // a plain file, so the relay URL has to be written INTO the
        // staged copy — there is no `dev-http` in this path to inject
        // it at serve time. Restaged (and so re-injected) every
        // rebuild.
        robot_relay_url: relay_url,
        // The push channel this shape would otherwise not have. Same
        // reasoning as the relay URL above, and restaged on every
        // rebuild for the same reason.
        //
        // Not in wire mode: the sidecar's WebSocket IS the push channel,
        // and both live tiers (overlay patch, hot patch) reach the page
        // through it as ordinary wire commands. A second channel telling
        // the page to reload would only undo them.
        //
        // The page's environment stand-ins (test driver, `--app-env`) ride
        // the same splice in either mode: the page reads them at boot.
        head_script: {
            let reload = if wire { None } else { full_stack_reload_script(sse_port) };
            let env = page_env_scripts(args);
            match (reload, env.is_empty()) {
                (reload, true) => reload,
                (Some(r), false) => Some(format!("{r}{env}")),
                (None, false) => Some(env),
            }
        },
        // Wire mode's sidecar URL, written into the staged `index.html`
        // because this project's server hands that file out verbatim —
        // there is no `dev-http` here to splice it in at serve time.
        runtime_server_url: runtime_server_port
            .map(|p| format!("ws://127.0.0.1:{p}")),
        // Full-stack premint dev: the staged-bundle path injects
        // the stylesheet <link> into the staged index.html itself,
        // so threading the flags is the whole feature here.
        premint: args.premint,
        premint_only: args.premint_only,
        premint_report: args.premint_report,
        // Same override the plain local-web path honors — the
        // full-stack loop rebuilds the same wasm on every save.
        wasm_split: args.split,
        // Wire mode's browser runs none of the app's code, so there is
        // nothing in the page for a patch to redirect.
        hot_patch: !wire && hot_patch_armed(args),
        experimental_build: !wire && web_additive_wanted(args),
        no_watch: args.no_watch,
        debuginfo: args.debuginfo_setting()?,
        dev_opt: args.dev_opt_setting()?,
        reporter: dev_events::global(),
    })
}

/// The full-stack web loop: the project's own server serves the bundle
/// and the API same-origin, and the CLI keeps both halves current.
///
/// `runtime_server_port` is `Some` in WIRE mode, and it changes the
/// shape of the loop rather than adding to it:
///
/// - the bundle is built ONCE, as a thin client (`runtime-server`), and
///   there is no wasm rebuild watcher — the sidecar holds the app, so a
///   source save is its business, not this loop's;
/// - the sidecar's URL is written into the staged `index.html`, because
///   the project's server hands that file out verbatim;
/// - the reload/overlay SSE stream is not started: the WebSocket is the
///   push channel, and a second one telling the page to reload would
///   only undo the patch that just landed.
///
/// The SERVER watcher runs either way. A `#[server]` fn's signature is
/// a contract between two binaries, and no jump table spans them.
///
/// The server is a target of the session like the bundle: its first
/// build runs beside the bundle's (they compile into different target
/// dirs, so different cargo locks — see [`builds_contend`]) and reports
/// as `target: server` events, its row exists from the session's first
/// event (`session_started.server`), and it is announced with
/// `server_ready{full_stack}` once its port accepts connections, so a
/// session compiling a server for minutes shows that it is doing so.
///
/// The page is served by that server, so a reload must never race its
/// restart: a server build holds the page's reloads
/// ([`dev_reload::ReloadSignal::hold_reloads`]) until the restarted server
/// answers. A save both sides depend on reloads the page once, after
/// both are ready.
///
/// The page reaches the dev stream same-origin when the server proxies
/// it (`server::router()` does, told where by `IDEALYST_DEV_STREAM`), else
/// on the stream's own port — `stream_port` / `--stream-port`, or a
/// random loopback port with a warning. See [`report_stream_route`].
fn launch_web_with_backend(
    dir: &Path,
    args: &Args,
    source: &build_ios::FrameworkSource,
    manifest: &build_ios::Manifest,
    children: Arc<Mutex<Vec<Child>>>,
    runtime_server_port: Option<u16>,
) -> Result<()> {
    use std::time::Duration;

    let wire = runtime_server_port.is_some();
    let standalone = manifest.app.server_manifest.is_some();
    // `--port` overrides the manifest here: this one server IS the web
    // server for the session (bundle + API, same-origin), so the flag
    // that moves the site has to move it.
    let port = dev_server_port(args, &manifest.app);
    // Both server shapes read the bundle from here: we stage into it on
    // every rebuild and hand it to the server as `WEB_DIST`. Distinct
    // from `build --web`'s `dist/web` on purpose — see
    // `dev_web_bundle_dir`.
    let dist_web = dev_web_bundle_dir(dir);
    let server_target = session_server_target_dir(dir, args.shared_target);
    let server_log = server_log_path(dir, manifest);
    // The relay `run()` already started and exported (`--no-robot`
    // leaves it unset). Read once: the port is fixed for the session,
    // and every rebuild restages the `index.html` that advertises it.
    let relay_url = std::env::var("IDEALYST_ROBOT_RELAY_URL").ok();

    let signal = dev_reload::ReloadSignal::new();
    crate::dev_log::attach_signal(&signal);

    // The page's stream (reload, overlay and hot patches, the build
    // badge), on its own port beside the app server. Bound BEFORE the
    // build so the staged `index.html` can advertise a port that is
    // already listening. Not in wire mode: the sidecar's socket is the
    // push channel there.
    let stream = if wire { None } else { start_page_stream(dir, args, signal.clone()) };
    let sse_port = stream.as_ref().map(|s| s.port);
    // The server proxies the stream same-origin when it is built on the
    // framework's router (`server::dev_stream`) and is told where it is.
    let dev_stream_env = sse_port.map(|p| format!("http://127.0.0.1:{p}"));

    // A `--no-build` session serves the bundle as it stands.
    if !args.no_build {
        drop_staged_index_of_another_page_env(&dist_web, &page_env_scripts(args));
    }
    let bundle_opts = full_stack_bundle_options(
        args,
        source,
        dist_web.clone(),
        relay_url.clone(),
        sse_port,
        runtime_server_port,
    )?;

    // The server's build, typed like the bundle's (`target: server`), and
    // its watcher. A build that relinked the binary holds the page's
    // reloads until the restarted server answers: the page is served by
    // it, and a reload onto the old one — killed a moment later — would
    // race the restart.
    let shared = ServerBuildShared {
        reload: signal.clone(),
        restart_hold: Arc::new(Mutex::new(None)),
        down: Arc::new(std::sync::atomic::AtomicBool::new(true)),
        watcher: Arc::new(Mutex::new(None)),
    };
    let server_signal = dev_reload::ReloadSignal::new();
    let reporter = dev_events::global();
    // `None` when the server is not built here (`--no-build`, or a server
    // that cannot be resolved well enough to watch): `cargo run` then
    // builds it on start, as it always did, and a crash ends the session
    // because nothing could restart it.
    // In-place patches of the running server (`crate::server_hot`): only
    // when this session builds and watches it, and `--experimental-build`
    // or `--experimental-server-patch` opts in.
    let server_hot = if !server_hot_wanted(args) {
        None
    } else {
        server_build_args(dir, manifest)
            .ok()
            .and_then(|(server_manifest, _)| crate::server_hot::ServerHot::arm(&server_manifest, &server_target))
    };
    let setup = if args.no_build {
        None
    } else {
        match server_watch_setup(dir, manifest, &server_target, !args.shared_target, shared.clone(), server_hot.clone()) {
            Ok(setup) => Some(setup),
            // A server we can't resolve well enough to watch is not a
            // reason to refuse the dev session — it still runs, it just
            // needs a manual restart.
            Err(e) => {
                crate::dlog!(
                    "dev web", "server sources will NOT be watched ({e:#}); \
                     restart the dev session by hand after a server change",
                );
                None
            }
        }
    };
    let watched = setup.is_some();

    // The two builds take different cargo locks — the bundle compiles in
    // its own keyed target dir, the server in `idealyst-dev-server` or
    // (`--shared-target`) the workspace's — so they run at once. Only a
    // layout where they would share one target dir builds them in turn:
    // two cargos on one dir serialize on its lock anyway, and the second
    // would sit "building" at 0/N the whole time the first ran.
    let web_target = dev_reload::web_target_dir(dir, &bundle_opts);
    let concurrent = !builds_contend(&web_target, &server_target);
    let mut server_build = None;
    let mut pending_setup = setup;
    let start_server_build = |setup: Option<(Vec<PathBuf>, ServerBuild, Arc<ServerCheck>)>| {
        setup.map(|(roots, build, check)| {
            spawn_server_build(
                roots,
                build,
                check,
                server_signal.clone(),
                reporter.clone(),
                server_hot.clone(),
                shared.clone(),
            )
        })
    };
    if watched {
        warn_if_target_rounds_mtimes(&server_target);
        crate::dlog!(
            "dev web",
            "full-stack: building the server {} (web target {}, server target {})",
            if concurrent { "alongside the web bundle" } else { "after the web bundle: they share a target dir" },
            web_target.display(),
            server_target.display(),
        );
    }
    if concurrent {
        server_build = start_server_build(pending_setup.take());
    }

    let launch = ServerLaunch {
        dir,
        manifest,
        dist_web: &dist_web,
        target_dir: &server_target,
        port,
        host: args.backend_host(),
        dev_stream: dev_stream_env.as_deref(),
        log: &server_log,
        prebuilt: watched,
        // The agent only, never the capture wrapper's variables: those
        // make every `idealyst` process that inherits them act as a rustc
        // wrapper, `idealyst run-linked` included.
        hot_env: server_hot.as_ref().filter(|_| watched).map(|h| h.run_env()).unwrap_or_default(),
        worker_page_env: launched_by_test().then(|| page_env_scripts(args)),
        refusals: std::cell::Cell::new(0),
    };
    let mut child: Option<ServerProc> = None;
    let mut route_reported = false;
    // Whether the server now running found a bundle when it started
    // (see `restart_for_first_bundle`). Read before the spawn: a bundle
    // landing between the two costs one needless restart, never a server
    // left without it.
    let server_found_bundle = std::cell::Cell::new(false);
    let start_server = |child: &mut Option<ServerProc>, route_reported: &mut bool| -> Result<()> {
        server_found_bundle.set(dist_web.join("index.html").is_file());
        *child = launch.start(&shared)?;
        if child.is_some() && !*route_reported {
            if let Some(stream) = &stream {
                report_stream_route(connect_host(launch.host), port, stream);
            }
            *route_reported = true;
        }
        Ok(())
    };

    // The bundle's first build, on its own thread: the server starts as
    // soon as ITS build is done (below), not when the bundle's is.
    let web_build = (!args.no_build).then(|| {
        let dir = dir.to_path_buf();
        let signal = signal.clone();
        let opts = bundle_opts.clone();
        std::thread::Builder::new()
            .name("idealyst-web-build".into())
            .spawn(move || -> Result<()> {
                if wire {
                    // Built once, not watched. The thin client does not
                    // change when the app's source does — that is the
                    // entire point of wire mode, and a watcher here would
                    // rebuild a 20-second wasm bundle to publish a page
                    // that is already correct.
                    crate::dlog!(
                        "dev web",
                        "full-stack + wire: building the thin client once (the sidecar owns saves)",
                    );
                    dev_reload::build_once(&dir, &opts)
                        .context("web bundle initial build failed (wire mode)")
                } else {
                    crate::dlog!(
                        "dev web",
                        "full-stack: starting watcher for {} (standalone = {})",
                        dir.display(),
                        standalone,
                    );
                    // The watcher thread lives as long as the session;
                    // dropping its handle detaches it.
                    dev_reload::start_with(&dir, signal, opts)
                        .map(drop)
                        .context("web bundle watcher failed to start")
                }
            })
            .expect("spawn the web build thread")
    });

    // `true` when the server's first build succeeded (or there was none
    // to run).
    let mut built = true;
    if concurrent {
        if let Some(handle) = server_build.take() {
            built = handle.join().unwrap_or(false);
        }
        // Up before the bundle is done when a bundle staged by an earlier
        // session is there to serve: servers decide at startup whether
        // they serve a bundle at all (CrewForge looks for `index.html` and
        // comes up API-only without one), and a page that loads the old
        // bundle reloads onto the new one the moment it is staged. On a
        // first-ever run the server waits for the bundle instead.
        let web_done = web_build.as_ref().map_or(true, |h| h.is_finished());
        if start_before_bundle(built && watched, web_done, dist_web.join("index.html").is_file()) {
            start_server(&mut child, &mut route_reported)?;
        }
    }
    if let Some(handle) = web_build {
        let result = handle
            .join()
            .unwrap_or_else(|_| Err(anyhow::anyhow!("the web build thread panicked")));
        if let Err(e) = result {
            // The session ends; the server must not outlive it.
            if let Some(c) = child.take() {
                stop_server(c, &server_log);
            }
            return Err(e);
        }
    }
    if !concurrent {
        if let Some(handle) = start_server_build(pending_setup.take()) {
            built = handle.join().unwrap_or(false);
        }
    }

    // The server serves the UI same-origin, so its port is the only URL
    // the user needs. Open the browser once it's accepting connections.
    spawn_browser_opener(connect_host(launch.host), port, args.no_open);
    // Headless web client, same policy as the static path: a web app's
    // robot support is dial-out, so with no display nothing ever loads
    // the page and the relay stays empty however well the bundle is
    // built. `spawn_headless_client` waits for the port and logs rather
    // than failing the session when no browser is installed.
    if crate::headless_client::should_launch(
        args.headless_client,
        args.no_headless_client,
        relay_url.is_some(),
        crate::headless_client::has_display(),
    ) {
        spawn_headless_client(connect_host(launch.host), port, dir, Arc::clone(&children));
    }

    if child.is_none() {
        if built {
            start_server(&mut child, &mut route_reported)?;
        } else {
            dev_events::global().error(
                dev_events::SERVER_TARGET,
                "the server's first build failed, so it is not running — \
                 fix it and save: the next good build starts it",
            );
        }
    }


    let mut last_gen = signal.current();
    let mut last_server_gen = server_signal.current();

    // Wait on the watchers' generation signals. dev_reload bumps the
    // bundle's after each successful build (published once no server
    // build holds it), the server watcher bumps its own when the binary
    // relinked; we block until one moves or the keepalive elapses, then
    // re-check whether the server died.
    //
    // 500ms keepalive == upper bound on how long it takes us to notice a
    // server crash. Bumps wake us immediately.
    loop {
        let cur = signal.wait_past(last_gen, Duration::from_millis(500));
        let server_gen = server_signal.current();
        let action = dev_action(cur != last_gen, server_gen != last_server_gen);
        last_gen = cur;
        last_server_gen = server_gen;

        if action.refresh_browser() {
            // The bundle was restaged into the dev staging dir. BOTH
            // server shapes serve that directory (`WEB_DIST`) through a
            // runtime `ServeDir` — they resolve the path at startup,
            // never the contents — so the process already on the port
            // serves the new files on the next request. Restarting here
            // would take the port down to publish files the running
            // server had picked up anyway.
            crate::dlog!("dev web", "bundle rebuilt → refresh the browser");
        }

        let for_bundle = restart_for_first_bundle(
            child.is_some(),
            server_found_bundle.get(),
            cur > 0,
            dist_web.join("index.html").is_file(),
        );
        if for_bundle && !action.restart_server() {
            dev_events::global().log(
                "dev web",
                "the first good web bundle is staged: restarting the server, which found none when it started",
            );
            if let Some(old) = child.take() {
                stop_server(old, &server_log);
            }
            start_server(&mut child, &mut route_reported)?;
            continue;
        }

        if action.restart_server() {
            // The watcher already BUILT this successfully and only bumps
            // when the binary actually relinked (or no server is running),
            // so the downtime here is a kill plus a rebind — not a compile.
            crate::dlog!("dev web", "server rebuilt → restarting on port {port}");
            if let Some(old) = child.take() {
                stop_server(old, &server_log);
            }
            start_server(&mut child, &mut route_reported)?;
            continue;
        }

        // Did the server exit on its own (a panic, the port in use, …)?
        let exited = match child.as_mut() {
            Some(c) => c.child.try_wait().ok().flatten(),
            None => None,
        };
        if let Some(status) = exited {
            let server = child.take().expect("checked above");
            crate::memory_limit::unwatch_pid(server.child.id());
            if !watched {
                // Nothing here can rebuild it: end the session, as a
                // crash always did before the server had a watcher.
                let cause = server.output.cause();
                anyhow::bail!(
                    "server exited with {status}{} — fix the issue and re-run `idealyst dev --web` \
                     (its output is in {})",
                    cause.map(|c| format!(": {c}")).unwrap_or_default(),
                    server_log.display()
                );
            }
            // Kept alive: the session can rebuild and restart it, and the
            // row (and the page's badge) say what happened.
            shared.down.store(true, std::sync::atomic::Ordering::SeqCst);
            server.report_exit(Some(status), &server_log);
        }
    }
}

/// Whether the server starts the moment its first build is done, before
/// the bundle's has finished: when it built (and this session builds it),
/// and there is a bundle for it to serve — the bundle is done, or one
/// staged by an earlier session is there. Servers decide at startup
/// whether they serve a bundle at all (CrewForge comes up API-only with no
/// `index.html`), so on a first-ever run it waits for the bundle. A bundle
/// that finished by failing counts as done: the API comes up while the web
/// side is broken, and [`restart_for_first_bundle`] recovers it.
fn start_before_bundle(built: bool, bundle_done: bool, staged_index: bool) -> bool {
    built && (bundle_done || staged_index)
}

/// Whether the running server must restart to serve the session's first
/// good bundle: it found no `index.html` when it started (the first web
/// build failed), and one is staged now. A server may decide once, at
/// startup, whether it serves a bundle at all, so without this `/` stays a
/// 404 for the rest of the session while the API answers.
///
/// Read from the state rather than from the bundle's signal moving, so a
/// bundle published between the server's start and the loop's first look at
/// the signal is not missed. `bundle_published` keeps a half-staged
/// `index.html` from counting. Holds once: the restart finds the bundle.
fn restart_for_first_bundle(
    server_running: bool,
    server_found_bundle: bool,
    bundle_published: bool,
    staged_index: bool,
) -> bool {
    server_running && !server_found_bundle && bundle_published && staged_index
}

/// The page's dev stream, as bound for this session.
struct PageStream {
    port: u16,
    /// `stream_port` / `--stream-port` asked for this port.
    declared: bool,
}

/// Bind the page's dev stream: the declared port (`--stream-port`, else
/// `stream_port` in `dev.toml`) on every interface inside a container —
/// where it is reached through a forwarded port — or loopback outside
/// one; with none declared, a random loopback port. `None` when nothing
/// can be bound: the app still builds and serves, livereload and patches
/// are an enhancement to the loop, not a precondition for it.
fn start_page_stream(
    dir: &Path,
    args: &Args,
    signal: Arc<dev_reload::ReloadSignal>,
) -> Option<PageStream> {
    let declared = args
        .stream_port
        .or_else(|| crate::dev_config::DevConfig::load(dir).ok().and_then(|c| c.stream_port));
    let host = if declared.is_some() && in_container() { "0.0.0.0" } else { "127.0.0.1" };
    let bound = match std::net::TcpListener::bind((host, declared.unwrap_or(0))) {
        Ok(l) => l.local_addr().ok().map(|a| (a.port(), declared.is_some())),
        Err(e) => {
            if let Some(p) = declared {
                dev_events::global().warn(
                    "dev web",
                    format!("cannot bind the page's dev stream on {host}:{p} ({e}); using a random loopback port"),
                );
            }
            std::net::TcpListener::bind("127.0.0.1:0")
                .ok()
                .and_then(|l| l.local_addr().ok())
                .map(|a| (a.port(), false))
        }
    };
    let Some((port, declared)) = bound else {
        crate::dlog!("dev web", "no reload/overlay stream: no port could be bound");
        return None;
    };
    let host = if declared { host } else { "127.0.0.1" };
    std::thread::spawn(move || {
        if let Err(e) = dev_http::serve_signal_only(host, port, signal) {
            crate::dlog!("dev web", "reload/overlay stream stopped: {e}");
        }
    });
    Some(PageStream { port, declared })
}

/// Start the session's Robot relay and say so: `robot_relay` with the
/// apps' URL and the bridge port (the panel's header), then `robot_apps`
/// each time an app connects or leaves (the panel's robot column).
///
/// The bridge port is the declared one (`--robot-port`, else `robot_port`
/// in `dev.toml`), on every interface inside a container — where the MCP
/// server reaches it through a forwarded port — or loopback outside one;
/// a declared port that cannot be bound falls back to a random loopback
/// one with a warning, like the page stream's. A pinned relay also writes
/// `<project>/.idealyst/robot.json` for an MCP server on the host.
fn start_robot_relay(dir: &Path, args: &Args, app_name: &str) -> Option<robot_relay::RelayHandle> {
    use std::net::{IpAddr, Ipv4Addr};
    let declared = args
        .robot_port
        .or_else(|| crate::dev_config::DevConfig::load(dir).ok().and_then(|c| c.robot_port));
    let loopback = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let on_apps = robot_relay::OnApps(Arc::new(|apps: &[robot_relay::AppInfo]| {
        dev_events::global().emit(dev_events::DevEvent::RobotApps {
            apps: apps
                .iter()
                .map(|a| dev_events::RobotApp {
                    id: a.id,
                    platform: a.platform.clone(),
                    label: a.label.clone(),
                    active: a.active,
                })
                .collect(),
        });
    }));
    let config = |tcp_port: u16, tcp_host: IpAddr| robot_relay::RelayConfig {
        ws_port: 0,
        tcp_port,
        tcp_host,
        register: true,
        identity: Some(robot_relay::Identity {
            name: app_name.to_string(),
            bundle_id: None,
            project_root: Some(dir.to_string_lossy().to_string()),
        }),
        // Save `screenshot` PNGs into the project by default (discoverable,
        // gitignorable), overridable with `--screenshot-dir`.
        screenshot_dir: Some(
            args.screenshot_dir.clone().unwrap_or_else(|| project_state_dir(dir).join("screenshots")),
        ),
        // Only a pinned port is worth advertising outside this machine:
        // a random one is not forwarded.
        project_registration: (tcp_port != 0).then(|| robot_registration_path(dir)),
        on_apps: Some(on_apps.clone()),
        // The headless web client's profiles live here
        // (`spawn_headless_client`); the relay screenshots its tab over CDP.
        cdp_profiles_dir: Some(project_state_dir(dir)),
        under_test: std::env::var(dev_events::sessions::LAUNCHED_BY_ENV).as_deref()
            == Ok(dev_events::sessions::LAUNCHED_BY_TEST),
        relaunch: Some(relaunch_hook()),
    };
    let started = match declared {
        Some(port) => {
            let host = robot_bind_host(in_container());
            match robot_relay::start(config(port, host)) {
                Ok(relay) => Ok((relay, true)),
                Err(e) => {
                    dev_events::global().warn(
                        "dev",
                        format!("cannot bind the robot relay on {host}:{port} ({e}); using a random loopback port"),
                    );
                    robot_relay::start(config(0, loopback)).map(|r| (r, false))
                }
            }
        }
        None => robot_relay::start(config(0, loopback)).map(|r| (r, false)),
    };
    match started {
        Ok((relay, pinned)) => {
            let url = format!("ws://127.0.0.1:{}", relay.ws_addr.port());
            std::env::set_var("IDEALYST_ROBOT_RELAY_URL", &url);
            dev_events::global().emit(dev_events::DevEvent::RobotRelay {
                state: dev_events::RelayState::Listening {
                    ws_url: url,
                    tcp_port: relay.tcp_addr.port(),
                    pinned,
                },
            });
            // The relay serves without its registration, but an MCP server
            // finds apps only through it: say so here, in the log
            // `dev_session` `log` returns, not as a `wait_for_app` timeout.
            for err in relay.registration_errors() {
                dev_events::global().warn(
                    "dev",
                    format!(
                        "robot relay registration failed: {err} — an MCP server won't discover \
                         this app (`list_apps` / `wait_for_app` won't see it)"
                    ),
                );
            }
            Some(relay)
        }
        Err(e) => {
            dev_events::global().emit(dev_events::DevEvent::RobotRelay {
                state: dev_events::RelayState::Unavailable { error: format!("{e:#}") },
            });
            None
        }
    }
}

/// The interface a PINNED relay's TCP bridge binds: every one in a
/// container, where the MCP server on the host arrives through a forwarded
/// port on the container's own address; loopback outside one, where
/// nothing else has a reason to reach it. (A random port always stays on
/// loopback: nothing forwards it.)
fn robot_bind_host(in_container: bool) -> std::net::IpAddr {
    if in_container {
        std::net::Ipv4Addr::UNSPECIFIED.into()
    } else {
        std::net::Ipv4Addr::LOCALHOST.into()
    }
}

/// Where a pinned relay advertises itself inside the project — the
/// directory a devcontainer shares with its host. An isolated session's is
/// under [`project_state_dir`].
fn robot_registration_path(dir: &Path) -> PathBuf {
    project_state_dir(dir).join("robot.json")
}

/// Whether this process runs inside a container (a devcontainer, a
/// Codespace, docker or podman): the markers each runtime leaves.
fn in_container() -> bool {
    Path::new("/.dockerenv").exists()
        || Path::new("/run/.containerenv").exists()
        || ["REMOTE_CONTAINERS", "CODESPACES", "container"]
            .iter()
            .any(|v| std::env::var_os(v).is_some())
}

/// Whether the bundle's build and the server's would share a cargo target
/// dir — and so its lock, which serializes them whatever we do.
fn builds_contend(web_target: &Path, server_target: &Path) -> bool {
    let norm = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    norm(web_target) == norm(server_target)
}

/// Ask the app server whether it proxies the dev stream
/// (`server::dev_stream`), and say which way the page reaches it: a
/// `stream_route` event, plus a warning when the page depends on a port
/// a container may not forward.
fn report_stream_route(app_host: &str, app_port: u16, stream: &PageStream) {
    let reporter = dev_events::global();
    if server_proxies_stream(app_host, app_port) {
        reporter.emit(dev_events::DevEvent::StreamRoute {
            target: "web".into(),
            route: dev_events::StreamRoute::SameOrigin,
            url: format!("{}{}", http_url(app_host, app_port), dev_http::RELOAD_SSE_URL),
        });
        return;
    }
    reporter.emit(dev_events::DevEvent::StreamRoute {
        target: "web".into(),
        route: dev_events::StreamRoute::Port,
        url: format!("http://127.0.0.1:{}{}", stream.port, dev_http::RELOAD_SSE_URL),
    });
    let message = if stream.declared {
        format!("forward port {} to reach the page's dev stream", stream.port)
    } else {
        format!(
            "the page reaches its dev stream on random loopback port {}, which a devcontainer \
             does not forward — build the server on `server::router()` (it proxies /__idealyst/*), \
             or set `stream_port` in dev.toml (or --stream-port) and forward that port",
            stream.port
        )
    };
    reporter.warn("dev web", message);
}

/// `GET /__idealyst/stream` on the app server answers `204` with the
/// proxy's header when it proxies the stream. Anything else — a 404, the
/// app's `index.html` from a catch-all, no answer — means it does not.
fn server_proxies_stream(host: &str, port: u16) -> bool {
    use std::io::{Read, Write};
    let Some(mut s) = connect_http(host, port, std::time::Duration::from_secs(2)) else {
        return false;
    };
    let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        DEV_STREAM_PROBE_PATH, http_authority(host, port)
    );
    if s.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    stream_probe_answered(&String::from_utf8_lossy(&head))
}

/// The probe path and header `server::dev_stream` answers with. Restated
/// rather than imported: the CLI does not link the server crate, and the
/// two are held together by `the_probe_matches_the_server_crates_route`.
const DEV_STREAM_PROBE_PATH: &str = "/__idealyst/stream";
const DEV_STREAM_HEADER: &str = "x-idealyst-dev-stream";
/// `server::dev_stream::RELAY_ENV`, restated for the same reason.
pub(crate) const DEV_RELAY_ENV: &str = "IDEALYST_DEV_RELAY";
/// `server::dev_parent::ENV`, restated for the same reason.
const DEV_PARENT_ENV: &str = "IDEALYST_DEV_PARENT";

/// The relay's WebSocket listener, from the `ws://127.0.0.1:<port>` this
/// session exported as `IDEALYST_ROBOT_RELAY_URL` — what the static web
/// server splices `/__idealyst/relay` to.
fn relay_socket_addr(url: Option<&str>) -> Option<std::net::SocketAddr> {
    url?.strip_prefix("ws://")?.trim_end_matches('/').parse().ok()
}

fn stream_probe_answered(head: &str) -> bool {
    let mut lines = head.split("\r\n");
    let ok = lines.next().is_some_and(|l| l.split_whitespace().nth(1) == Some("204"));
    ok && lines.any(|l| {
        l.split_once(':')
            .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(DEV_STREAM_HEADER))
    })
}

/// Everything starting the project's server needs, fixed for the session.
struct ServerLaunch<'a> {
    dir: &'a Path,
    manifest: &'a build_ios::Manifest,
    dist_web: &'a Path,
    target_dir: &'a Path,
    port: u16,
    host: &'a str,
    dev_stream: Option<&'a str>,
    log: &'a Path,
    /// The server is built by the session's watcher before every start,
    /// so `cargo run` should find it fresh (`false` under `--no-build`,
    /// where `cargo run` is the build).
    prebuilt: bool,
    /// The server hot-patch tier's agent (`crate::server_hot`), which
    /// `idealyst run-linked` loads. Empty when the tier is off.
    hot_env: Vec<(String, String)>,
    /// Under `idealyst test`: the page-environment `<script>`s the staged
    /// `index.html` holds, for the worker template the server's start
    /// writes. `None` otherwise.
    worker_page_env: Option<String>,
    /// Starts in a row whose `cargo run` refused to compile. The next
    /// start after a refusal may compile, so a tree cargo always finds
    /// stale (a filesystem that rounds file times) still gets a server.
    refusals: std::cell::Cell<u32>,
}

impl ServerLaunch<'_> {
    /// Spawn the server and wait until its port accepts connections, then
    /// announce it (`server_ready{full_stack}`) and let the page reload if
    /// a build was holding it. `None` when it did not come up — its port
    /// was taken, or it exited before answering — reported as
    /// `server_down` on its row, with the reason.
    fn start(&self, shared: &ServerBuildShared) -> Result<Option<ServerProc>> {
        reap_leftover_server(&server_record_path(self.log), self.port);
        // Something else on the port would answer `wait_listening` in our
        // server's place: the row went to "running" on a stale server's
        // word, then flipped to a bare "exited" when ours lost the bind.
        if !wait_port_free(connect_host(self.host), self.port, PORT_FREE_GRACE) {
            let holder = port_holder(self.port);
            dev_events::global().emit(dev_events::DevEvent::ServerDown {
                target: dev_events::SERVER_TARGET.into(),
                down: dev_events::ServerDown::PortInUse { port: self.port, holder: holder.clone() },
                log_file: Some(self.log.display().to_string()),
            });
            shared.down.store(true, std::sync::atomic::Ordering::SeqCst);
            shared.restart_hold.lock().unwrap().take();
            port_in_use_under_test(self.port, holder.as_deref(), launched_by_test())?;
            return Ok(None);
        }
        let mut server = match spawn_backend(
            self.dir,
            self.manifest,
            Some(self.dist_web),
            self.target_dir,
            self.port,
            self.host,
            self.dev_stream,
            self.log,
            self.prebuilt,
            refuse_compile(self.prebuilt, self.refusals.get()),
            &self.hot_env,
            self.worker_page_env.as_deref(),
        ) {
            Ok(c) => c,
            Err(e) => {
                dev_events::global().error(dev_events::SERVER_TARGET, format!("server respawn failed: {e:#}"));
                // Try again on the next good build rather than tearing
                // down the whole dev session — and do not keep the page
                // waiting on a server that is not coming. That build must
                // start one whether or not it relinks.
                shared.down.store(true, std::sync::atomic::Ordering::SeqCst);
                shared.restart_hold.lock().unwrap().take();
                return Ok(None);
            }
        };
        // This server is not in the session's shared `children` vec — it
        // is killed and respawned on every rebuild, so the handle stays
        // with the loop. Register the pid so the memory cap and the
        // session's teardown take it (and the server under `cargo run`)
        // down rather than orphaning it.
        crate::memory_limit::watch_pid(server.child.id());
        let ready = wait_listening(connect_host(self.host), self.port, &mut server.child);
        // Whatever happened, the page is not kept waiting past this.
        let hold = shared.restart_hold.lock().unwrap().take();
        if !ready {
            crate::memory_limit::unwatch_pid(server.child.id());
            let status = server.child.try_wait().ok().flatten();
            shared.down.store(true, std::sync::atomic::Ordering::SeqCst);
            if server.refused_compile && server.output.saw(cmd_refused_line) {
                // Not a server that failed: the tree moved after the
                // build. Build what is there now; that build starts it.
                self.refusals.set(self.refusals.get() + 1);
                dev_events::global().log(
                    "dev web",
                    "the server's sources changed after its build: rebuilding it before it starts",
                );
                shared.rebuild();
            } else {
                server.report_exit(status, self.log);
            }
            drop(hold);
            return Ok(None);
        }
        self.refusals.set(0);
        shared.down.store(false, std::sync::atomic::Ordering::SeqCst);
        crate::dlog!(
            "dev web",
            "full-stack: server running (pid {}) on port {}",
            server.child.id(),
            self.port,
        );
        crate::dev_log::emit(dev_events::DevEvent::ServerReady {
            target: "web".into(),
            kind: dev_events::ServerKind::FullStack,
            url: http_url(connect_host(self.host), self.port),
        });
        // After `server_ready`: a page reloading now reaches the new server.
        drop(hold);
        Ok(Some(server))
    }
}

/// Whether the server's `cargo run` may not compile
/// ([`refuse_run_compiles`]): the session built it (`prebuilt`), and the
/// last start was not refused already.
fn refuse_compile(prebuilt: bool, refusals: u32) -> bool {
    prebuilt && refusals == 0
}

/// A line of the server's output that is the refusal to compile.
fn cmd_refused_line(line: &str) -> bool {
    dev_events::plain::strip_ansi(line).contains(super::rustc_refuse::REFUSED)
}

/// How long a port has to come free before the server is started on it.
/// A restart kills the old server's process tree, and the server under
/// `cargo run` can take a moment to die and close its listener.
const PORT_FREE_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// Whether nothing listens on `host:port` — waiting up to `grace`
/// for a listener that is going away.
fn wait_port_free(host: &str, port: u16, grace: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + grace;
    loop {
        if connect_http(host, port, std::time::Duration::from_millis(250)).is_none() {
            return true;
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// A server port another process holds ends a session `idealyst test`
/// launched (`under_test`), with that holder in its `Error:` line, which
/// the runner reports. The run gave the session that port and drives the
/// page on it, so the session can't move to another, and a session left
/// running without its server served no page while the run waited out
/// its timeout (#3410). Any other session keeps running for the next
/// good build to start the server.
fn port_in_use_under_test(port: u16, holder: Option<&str>, under_test: bool) -> Result<()> {
    if !under_test {
        return Ok(());
    }
    match holder {
        Some(holder) => anyhow::bail!("the server's port {port} is already in use by {holder}"),
        None => anyhow::bail!("the server's port {port} is already in use"),
    }
}

/// Who listens on `port`: `pid 4821 (crewforge-server)`, from `lsof`.
/// `None` when it can't say (no `lsof` — a slim container — or no
/// listener it can see).
fn port_holder(port: u16) -> Option<String> {
    let out = std::process::Command::new("lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpc"])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    lsof_holder(&String::from_utf8_lossy(&out.stdout))
}

/// The first process in `lsof -F pc` output (`p<pid>` then `c<command>`).
fn lsof_holder(out: &str) -> Option<String> {
    let mut pid = None;
    for line in out.lines() {
        if let Some(p) = line.strip_prefix('p') {
            if pid.is_some() {
                break;
            }
            pid = Some(p.to_string());
        } else if let (Some(c), Some(p)) = (line.strip_prefix('c'), pid.as_ref()) {
            return Some(format!("pid {p} ({c})"));
        }
    }
    pid.map(|p| format!("pid {p}"))
}

/// Where a session records the server it started (`server.pid`, beside
/// `server.log`), so the next session can take down one this session
/// left running.
///
/// A dev process that dies without its teardown — SIGKILLed by the OOM
/// killer is the usual way — leaves its server re-parented to init and
/// holding the app's port. A server on the framework's router exits by
/// itself then (`server::dev_parent`); this covers every other server.
fn server_record_path(log: &Path) -> PathBuf {
    log.with_file_name("server.pid")
}

/// Record `pid` as this session's server: its pid and its start time,
/// which together name the process even after the pid is reused.
/// Nothing is recorded when the start time cannot be read (no `ps`):
/// a bare pid could name an unrelated process by the next session.
fn write_server_record(path: &Path, pid: u32) {
    if let Some(started) = process_started(pid) {
        let _ = std::fs::write(path, format_server_record(pid, &started));
    }
}

fn format_server_record(pid: u32, started: &str) -> String {
    format!("{pid}\n{started}\n")
}

fn parse_server_record(text: &str) -> Option<(u32, &str)> {
    let mut lines = text.lines();
    let pid = lines.next()?.trim().parse().ok()?;
    let started = lines.next()?.trim();
    (!started.is_empty()).then_some((pid, started))
}

/// Take down the server an earlier session recorded at `path`, if it is
/// still running, and wait (up to [`PORT_FREE_GRACE`]) for it to let go
/// of `port`. Returns its pid when there was one to stop.
///
/// Safe to kill without asking: the session holds the project's
/// `dev.lock`, so no other live session of this project owns that
/// server, and the start-time match means the pid was not reused.
fn reap_leftover_server(path: &Path, port: u16) -> Option<u32> {
    let text = std::fs::read_to_string(path).ok()?;
    let _ = std::fs::remove_file(path);
    let (pid, started) = parse_server_record(&text)?;
    if process_started(pid).as_deref() != Some(started) {
        return None;
    }
    crate::memory_limit::kill_tree(pid);
    wait_port_free("127.0.0.1", port, PORT_FREE_GRACE);
    crate::dlog!(
        "dev",
        "stopped the server (pid {pid}) an earlier session left running on port {port}",
    );
    Some(pid)
}

/// When `pid` started, as `ps -o lstart=` prints it — the same text for
/// the same process for its whole life (an `exec`, such as `cargo run`
/// becoming the server, keeps it). `None` when the process is gone or
/// there is no `ps`.
fn process_started(pid: u32) -> Option<String> {
    let out = std::process::Command::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    let started = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !started.is_empty()).then_some(started)
}

/// A running server: the process, and its output as read so far.
struct ServerProc {
    child: Child,
    output: ServerOutput,
    /// Its `cargo run` may not compile ([`refuse_run_compiles`]).
    refused_compile: bool,
}

impl ServerProc {
    /// The server exited with `status`: say why, from its own output.
    fn report_exit(self, status: Option<std::process::ExitStatus>, log: &Path) {
        let status = match status {
            Some(s) => match s.code() {
                Some(code) => format!("exit status: {code}"),
                None => "a signal".into(),
            },
            None => "an unknown status".into(),
        };
        dev_events::global().emit(dev_events::DevEvent::ServerDown {
            target: dev_events::SERVER_TARGET.into(),
            down: dev_events::ServerDown::Exited { status, cause: self.output.cause() },
            log_file: Some(log.display().to_string()),
        });
    }
}

/// Server output lines kept for finding why it exited.
const OUTPUT_TAIL: usize = 40;
/// How long an exited server's output pumps get to read its last lines.
const OUTPUT_DRAIN: std::time::Duration = std::time::Duration::from_secs(1);

/// The threads reading the server's stdout and stderr, and the last
/// [`OUTPUT_TAIL`] lines they read.
struct ServerOutput {
    pumps: Vec<std::thread::JoinHandle<()>>,
    tail: Arc<Mutex<std::collections::VecDeque<String>>>,
}

impl ServerOutput {
    /// Once the process has exited: the line of its output that says why.
    ///
    /// Waits (up to [`OUTPUT_DRAIN`]) for the pumps to reach the end of
    /// the pipes first. They run on their own threads, and the exit is
    /// noticed on another: without the wait the error raced the server's
    /// last lines — the very ones that name the cause (`Address already in
    /// use`) — and the panel's error pane quoted the output BEFORE them.
    /// The wait also puts the last `output` events ahead of the
    /// `server_down` in the stream.
    fn cause(self) -> Option<String> {
        self.drain();
        let tail = self.tail.lock().unwrap();
        exit_cause(tail.iter().map(String::as_str))
    }

    /// Once the process has exited: whether one of its last lines is
    /// `line`. Waits for the pumps as [`Self::cause`] does.
    fn saw(&self, line: impl Fn(&str) -> bool) -> bool {
        self.drain();
        let tail = self.tail.lock().unwrap();
        tail.iter().any(|l| line(l))
    }

    fn drain(&self) {
        let deadline = std::time::Instant::now() + OUTPUT_DRAIN;
        for pump in &self.pumps {
            while !pump.is_finished() && std::time::Instant::now() < deadline {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
    }
}

/// Longest cause shown; the rest is in server.log.
const CAUSE_MAX: usize = 240;

/// Why a server exited, from the end of its output: its panic (with the
/// panic's message), else its last line that reads as an error, else its
/// last line. `cargo run`'s own lines are skipped — its closing `error:
/// process didn't exit successfully` is the most error-like line there
/// and says nothing.
fn exit_cause<'a>(lines: impl Iterator<Item = &'a str>) -> Option<String> {
    let lines: Vec<String> = lines
        .map(|l| dev_events::plain::strip_ansi(l).trim().to_string())
        .filter(|l| !l.is_empty() && !is_cargo_run_line(l))
        .collect();
    let cause = if let Some(at) = lines.iter().rposition(|l| l.contains(" panicked at ")) {
        let head = lines[at].trim_end_matches(':');
        match lines.get(at + 1).filter(|l| !l.starts_with("note:")) {
            Some(message) => format!("{head}: {message}"),
            None => head.to_string(),
        }
    } else {
        lines.iter().rev().find(|l| reads_as_error(l)).or(lines.last())?.clone()
    };
    Some(view_truncate(&cause, CAUSE_MAX))
}

fn is_cargo_run_line(l: &str) -> bool {
    l.starts_with("error: process didn't exit successfully")
        || l.starts_with("Finished ")
        || l.starts_with("Running `")
        || l.starts_with("Compiling ")
        || l.starts_with("Blocking waiting for file lock")
        || l.starts_with("note: run with `RUST_BACKTRACE")
}

fn reads_as_error(l: &str) -> bool {
    let lower = l.to_ascii_lowercase();
    lower.starts_with("error") || lower.contains("error:") || lower.contains("fatal")
}

/// At most `w` characters, the last an ellipsis when cut.
fn view_truncate(s: &str, w: usize) -> String {
    if s.chars().count() <= w {
        return s.to_string();
    }
    let mut out: String = s.chars().take(w - 1).collect();
    out.push('…');
    out
}

/// Block until something accepts connections on `port` (`true`), or the
/// server exits first (`false`). No deadline while it lives: a server
/// that takes a minute to run its migrations is still starting, and the
/// only thing waiting on it is the page, which cannot load without it.
fn wait_listening(host: &str, port: u16, child: &mut Child) -> bool {
    let started = std::time::Instant::now();
    let mut said = false;
    loop {
        if connect_http(host, port, std::time::Duration::from_millis(250)).is_some() {
            return true;
        }
        if child.try_wait().ok().flatten().is_some() {
            return false;
        }
        if !said && started.elapsed() > std::time::Duration::from_secs(30) {
            said = true;
            crate::dlog!(
                "dev web",
                "the server has not accepted connections on port {port} after 30s; still waiting",
            );
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Take the server down: its whole tree, not only the handle — `child` is
/// `cargo run`, and the server is ITS child. Killing only cargo leaves the
/// server holding the port the restart is about to rebind, re-parented to
/// init.
fn stop_server(server: ServerProc, log: &Path) {
    let mut child = server.child;
    crate::memory_limit::unwatch_pid(child.id());
    crate::memory_limit::kill_tree(child.id());
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_file(server_record_path(log));
}

/// The server's first build, on its own thread (beside the bundle's, or
/// after it — see `builds_contend`), reported like any build; then its
/// watcher, with the same build closure. Returns whether the first build
/// succeeded.
fn spawn_server_build(
    roots: Vec<PathBuf>,
    mut build: ServerBuild,
    check: Arc<ServerCheck>,
    server_signal: Arc<dev_reload::ReloadSignal>,
    reporter: dev_events::Reporter,
    hot: Option<crate::server_hot::ServerHot>,
    shared: ServerBuildShared,
) -> std::thread::JoinHandle<bool> {
    std::thread::Builder::new()
        .name("idealyst-server-build".into())
        .spawn(move || {
            reporter.emit(dev_events::DevEvent::BuildStarted {
                target: dev_events::SERVER_TARGET.into(),
                cause: dev_events::BuildCause::Initial,
            });
            let started = std::time::Instant::now();
            let build_began = std::time::SystemTime::now();
            let outcome = match build() {
                Ok(_) => dev_events::BuildOutcome::Ready { gen: 1 },
                Err(e) => dev_events::BuildOutcome::Failed { error: format!("{e:#}") },
            };
            let ok = matches!(outcome, dev_events::BuildOutcome::Ready { .. });
            reporter.emit(dev_events::DevEvent::BuildFinished {
                target: dev_events::SERVER_TARGET.into(),
                outcome,
                ms: started.elapsed().as_millis() as u64,
            });
            // Watched from here on, failed first build or not: the next
            // save is how a broken server gets fixed.
            let watched = roots.clone();
            // A save goes to the in-place patch first when the tier is
            // armed; anything it does not apply rebuilds as before.
            let down = shared.down.clone();
            let patch = move |paths: &[PathBuf], token: &dev_reload::Supersede| {
                patch_or_build(down.load(std::sync::atomic::Ordering::SeqCst), || match &hot {
                    Some(h) => h.try_patch(paths, token),
                    None => dev_reload::Patched::Rebuild,
                })
            };
            match dev_reload::start_watch_patching(
                roots,
                server_signal,
                "server",
                reporter.clone(),
                crate::dev_log::no_watch(),
                patch,
                build,
            ) {
                // Detached for the session's lifetime; a rebuild request
                // reaches it through its control.
                Ok((handle, control)) => {
                    drop(handle);
                    *shared.watcher.lock().unwrap() = Some(control.clone());
                    // A save made while the first build ran, before the
                    // watches above existed, raised no event: build it now.
                    // Under `--no-watch` the next rebuild request builds
                    // anyway.
                    let missed = dev_reload::modified_since(&watched, build_began);
                    if !missed.is_empty() && !crate::dev_log::no_watch() {
                        reporter.log(
                            "dev-reload server",
                            format!("{} file(s) saved while the first build ran: rebuilding", missed.len()),
                        );
                        control.request_rebuild();
                    }
                    let check_control = control.clone();
                    crate::dev_log::register_checker(
                        dev_events::SERVER_TARGET,
                        std::sync::Arc::new(move |n, tests| {
                            let check = check.clone();
                            let tests = tests.map(String::from);
                            check_control.run_between_saves(std::sync::Arc::new(move || check.run(n, tests.clone())))
                        }),
                    );
                    crate::dev_log::register_rebuilder(
                        dev_events::SERVER_TARGET,
                        std::sync::Arc::new(move |n| control.request_rebuild_numbered(n)),
                    );
                }
                Err(e) => crate::dlog!("dev web", "server watcher did not start: {e:#}"),
            }
            ok
        })
        .expect("spawn the server build thread")
}

/// A save while no server runs is built, never patched: a patch applies
/// to a running process, and one that finds the save unchanged from the
/// last build applies nothing — the build is what starts the server
/// again.
fn patch_or_build(server_down: bool, patch: impl FnOnce() -> dev_reload::Patched) -> dev_reload::Patched {
    if server_down {
        dev_reload::Patched::Rebuild
    } else {
        patch()
    }
}

/// What the full-stack dev loop should do when the watcher generations
/// move. Split out as a pure function so the policy is testable without
/// spawning cargo, a server, or a file watcher — the loop it drives is an
/// infinite blocking loop over real child processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DevAction {
    /// Neither watcher moved — fall through to the child liveness check.
    Idle,
    /// Only the client bundle was restaged. Both server shapes serve
    /// the staging dir (`WEB_DIST`) through a runtime `ServeDir`, so the
    /// process on the port already serves it: tell the user to refresh,
    /// touch nothing.
    RefreshBrowser,
    /// Server sources rebuilt (successfully, and the binary relinked —
    /// the watcher only bumps on both). Restart so the new binary binds.
    RestartServer,
    /// One save moved both halves — e.g. an edit to a crate the bundle
    /// and the server share. The restart covers the bundle too.
    RestartServerAndRefresh,
}

impl DevAction {
    /// Whether the browser needs a nudge. A restart implies the bundle is
    /// served fresh too, so callers print the refresh line either way.
    fn refresh_browser(self) -> bool {
        matches!(self, Self::RefreshBrowser | Self::RestartServerAndRefresh)
    }

    /// Whether the server child must be killed and respawned.
    fn restart_server(self) -> bool {
        matches!(self, Self::RestartServer | Self::RestartServerAndRefresh)
    }
}

/// Map the two watcher signals onto the action the loop takes.
///
/// The load-bearing rule is that `bundle_moved` ALONE never restarts the
/// server ([`restart_for_first_bundle`] is the one exception, and is not a
/// rebuild). A bundle rebuild republishes static files the running server
/// reads at request time; killing the process to publish them takes the
/// port down for a compile and buys nothing — for the in-crate shape
/// too, where it would cost a full `cargo run` compile on every UI-only
/// save.
fn dev_action(bundle_moved: bool, server_moved: bool) -> DevAction {
    match (bundle_moved, server_moved) {
        (false, false) => DevAction::Idle,
        (true, false) => DevAction::RefreshBrowser,
        (false, true) => DevAction::RestartServer,
        (true, true) => DevAction::RestartServerAndRefresh,
    }
}

/// Size + mtime of a built executable — enough to tell "cargo relinked
/// it" from "cargo decided nothing changed".
///
/// Deliberately NOT a content hash. When a build is a no-op cargo does
/// not rewrite the binary at all, so the mtime is untouched and this
/// catches it for free; when cargo *does* relink, the bytes have almost
/// certainly changed anyway (for the in-crate shape the server bin links
/// the app lib, so a UI edit genuinely produces a different binary).
/// Hashing a few hundred MB of debug binary on every save would cost more
/// than the restart it might save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BinStamp {
    len: u64,
    mtime: Option<std::time::SystemTime>,
}

impl BinStamp {
    fn of(path: &Path) -> Option<Self> {
        let md = std::fs::metadata(path).ok()?;
        Some(Self {
            len: md.len(),
            mtime: md.modified().ok(),
        })
    }
}

/// The cargo arguments that select the project's server for a build —
/// the package, the manifest, the feature, the bin — WITHOUT the verb or
/// the target dir, so `build`, `check` and `run` can all agree on what
/// "the server" is.
///
/// One function because `server_watch_setup`, `spawn_backend` and
/// `idealyst check` must agree exactly — if `cargo run` selects anything
/// different from `cargo build`, it recompiles what the build just
/// produced.
///
/// Returns the manifest whose source tree owns the server (what the
/// dev loop watches) alongside the args.
pub(crate) fn server_build_args(
    dir: &Path,
    manifest: &build_ios::Manifest,
) -> Result<(PathBuf, Vec<String>)> {
    let app = &manifest.app;
    let (watched_manifest, mut base_args): (PathBuf, Vec<String>) =
        if let Some(rel) = &app.server_manifest {
            let joined = dir.join(rel);
            anyhow::ensure!(
                joined.is_file(),
                "server_manifest points at {}, which doesn't exist",
                joined.display(),
            );
            // Collapse `../..` for a clean `--manifest-path`; canonicalize
            // can't fail — we just confirmed it's a file.
            let manifest_path = std::fs::canonicalize(&joined).unwrap_or(joined);
            let args = vec![
                "--manifest-path".to_string(),
                manifest_path.display().to_string(),
            ];
            (manifest_path, args)
        } else if app.server_bin.is_some() {
            let manifest_path = dir.join("Cargo.toml");
            anyhow::ensure!(
                manifest_path.is_file(),
                "no Cargo.toml at {}",
                manifest_path.display(),
            );
            // In-crate: same package as the app, gated behind `server`.
            let args = vec![
                "-p".to_string(),
                manifest.name.clone(),
                "--features".to_string(),
                "server".to_string(),
            ];
            (manifest_path, args)
        } else {
            anyhow::bail!("no server declared (set server_bin or server_manifest)");
        };
    if let Some(b) = &app.server_bin {
        base_args.push("--bin".to_string());
        base_args.push(b.clone());
    }
    Ok((watched_manifest, base_args))
}

/// What the server's build shares with the loop that restarts it.
#[derive(Clone)]
struct ServerBuildShared {
    /// The page's reload signal: a server build holds its reloads.
    reload: Arc<dev_reload::ReloadSignal>,
    /// The hold of a build that relinked the server, for the loop to drop
    /// once the restarted server accepts connections.
    restart_hold: Arc<Mutex<Option<dev_reload::ReloadHold>>>,
    /// No server process is running (its first build failed, or it
    /// exited): the next good build must start one, relinked or not, and
    /// a save may not be hot patched instead of built.
    down: Arc<std::sync::atomic::AtomicBool>,
    /// The server watcher's control, once it runs.
    watcher: Arc<Mutex<Option<dev_reload::WatchControl>>>,
}

impl ServerBuildShared {
    /// Ask the server's watcher for a build. Before it runs (its first
    /// build is still going) there is nothing to ask: that build starts
    /// the server.
    fn rebuild(&self) {
        if let Some(watcher) = self.watcher.lock().unwrap().as_ref() {
            watcher.request_rebuild();
        }
    }
}

/// The server's build: `cargo build` of exactly what [`spawn_backend`]
/// then runs, reporting whether the binary moved.
type ServerBuild = Box<dyn FnMut() -> Result<dev_reload::Rebuilt> + Send + 'static>;

/// A check of the server: its build with nothing applied. Run on the server
/// watcher's thread, between saves.
struct ServerCheck {
    base_args: Vec<String>,
    manifest: PathBuf,
    target_dir: PathBuf,
    priority: BuildPriority,
    hot: Option<crate::server_hot::ServerHot>,
}

impl ServerCheck {
    fn run(&self, request: u64, tests: Option<String>) {
        let reporter = dev_events::global();
        let krate = tests.clone();
        dev_events::check::run(&reporter, dev_events::SERVER_TARGET, request, tests, |private| {
            let mut cmd = match &krate {
                Some(krate) => self.test_command(krate)?,
                None => self.build_command(),
            };
            let (status, _) = dev_events::process::run_cargo(&mut cmd, private, dev_events::SERVER_TARGET, None)
                .map_err(|e| format!("run cargo for the server: {e}"))?;
            if status.success() { Ok(()) } else { Err(format!("cargo exited with {status}")) }
        });
    }

    /// The very command the server's watcher builds with, so cargo finds the
    /// same units, and the next real build finds this one's work done. That
    /// build then has only to tell the binary moved: see `last` in
    /// [`server_watch_setup`], which this leaves alone. So does what follows a
    /// real build here: no `hold_reloads`, no prune, no new hot-patch base.
    fn build_command(&self) -> Command {
        let mut cmd = Command::new("cargo");
        prepare_server_build(&mut cmd, &self.base_args, &self.target_dir, self.priority);
        if let Some(hot) = &self.hot {
            // The last real build's binary is read in the background, from
            // the path this build is about to relink.
            hot.settle();
            cmd.envs(hot.build_env());
        }
        cmd
    }

    /// `cargo test --no-run` of `krate`'s test targets, beside the server
    /// (`crate::session_check`). Not through the capture wrapper: captures are
    /// keyed by crate name, and a harness's `--test` invocation would replace
    /// the capture a hot patch replays for the library. The wrapper is not in
    /// cargo's fingerprint, so the units still match the session's.
    fn test_command(&self, krate: &str) -> std::result::Result<Command, String> {
        let meta = Command::new("cargo")
            .args(["metadata", "--format-version", "1", "--manifest-path"])
            .arg(&self.manifest)
            .output()
            .map_err(|e| format!("run `cargo metadata`: {e}"))?;
        if !meta.status.success() {
            return Err(format!("`cargo metadata` failed: {}", String::from_utf8_lossy(&meta.stderr).trim()));
        }
        let meta: serde_json::Value =
            serde_json::from_slice(&meta.stdout).map_err(|e| format!("parse `cargo metadata`: {e}"))?;
        let args = crate::session_check::test_build_args(&self.base_args, &meta, &self.manifest, krate)?;
        let mut cmd = Command::new("cargo");
        cmd.args(["test", "--no-run"]).args(args).arg("--target-dir").arg(&self.target_dir);
        self.priority.apply(&mut cmd);
        Ok(cmd)
    }
}

/// Resolve what the server's watcher needs: the source roots to watch,
/// and a closure that rebuilds it and reports whether the binary moved.
///
/// Handles BOTH full-stack shapes:
///
/// - **standalone** (`server_manifest`) — a different dependency closure,
///   typically its own workspace, overlapping the app only on the crate
///   declaring the `#[server]` fns. That overlap is the interesting case:
///   one edit there has to rebuild the bundle AND the server.
/// - **in-crate** (`server_bin` alone) — the same closure the bundle
///   watcher follows, built with `--features server`. It gets a watcher
///   anyway, because a watcher is what makes "build, THEN restart"
///   possible — restarting straight off the bundle signal compiles with
///   the port closed.
///
/// The closure runs `cargo build`, not `cargo run` — the caller owns the
/// child, and building separately means a compile error leaves the
/// running server alone instead of taking the port down.
///
/// It narrows to `--bin <server_bin>` when the app declares one, which
/// also keeps the rebuild cheap: a server package commonly carries a
/// pile of sibling bins (seeders, migrations, one-off tools), and
/// linking them all on every save is slow enough to OOM a container.
/// Declaring `server_bin` alongside `server_manifest` is worth it for
/// that alone.
///
/// `--message-format=json-render-diagnostics` is what lets the closure
/// find the binary without guessing profile/target-dir layout: cargo
/// still renders rustc diagnostics to stderr (so compile errors stay
/// readable in the dev log) while stdout carries one JSON record per
/// artifact, and the `executable` field of the last `compiler-artifact`
/// names exactly what was produced.
fn server_watch_setup(
    dir: &Path,
    manifest: &build_ios::Manifest,
    target_dir: &Path,
    prune: bool,
    shared: ServerBuildShared,
    hot: Option<crate::server_hot::ServerHot>,
) -> Result<(Vec<PathBuf>, ServerBuild, Arc<ServerCheck>)> {
    // Base command + the manifest whose local closure we watch.
    let (watched_manifest, base_args) = server_build_args(dir, manifest)?;
    let variant = server_record_variant(&watched_manifest, &base_args);
    let check = Arc::new(ServerCheck {
        base_args: base_args.clone(),
        manifest: watched_manifest.clone(),
        target_dir: target_dir.to_path_buf(),
        priority: BuildPriority::server_build(),
        hot: hot.clone(),
    });

    let roots = dev_reload::watch_roots(&watched_manifest);
    let target_dir = target_dir.to_path_buf();
    // The progress bar's total: the server's dependency closure for the
    // host, with the feature the in-crate shape builds with.
    let closure = dev_events::process::Closure {
        manifest_dir: watched_manifest.parent().unwrap_or(dir).to_path_buf(),
        platform: host_triple(),
        features: if manifest.app.server_manifest.is_some() {
            Vec::new()
        } else {
            vec!["server".to_string()]
        },
    };
    let reporter = dev_events::global();
    let priority = BuildPriority::server_build();
    // The binary the session last started or will start: what is RUNNING. Only
    // this closure moves it, so a check that relinks the binary without
    // applying it leaves this behind, and the real build after it, which finds
    // nothing to compile, still sees the binary moved and restarts the server.
    let mut last: Option<BinStamp> = None;
    let build = move || -> Result<dev_reload::Rebuilt> {
        // Held from the start of the build: a bundle rebuild that
        // finishes first must not reload the page onto the server this
        // build is about to replace.
        let hold = shared.reload.hold_reloads();
        let mut cmd = Command::new("cargo");
        prepare_server_build(&mut cmd, &base_args, &target_dir, priority);
        // The sources this build compiles, read before it starts: what a
        // later in-place patch is decided against.
        let sources = hot.as_ref().map(|h| {
            cmd.envs(h.build_env());
            h.read_sources()
        });
        reporter.emit(dev_events::DevEvent::StageStarted {
            target: dev_events::SERVER_TARGET.into(),
            stage: "cargo".into(),
        });
        let started = std::time::Instant::now();
        let gc_before = build_ios::target_gc::IncrementalSnapshot::take(&target_dir);
        // Captured, not inherited: its progress and diagnostics are the
        // server row's events, and cargo's lines reach the terminal as
        // `output` events filed under the server.
        let (status, summary) = dev_events::process::run_cargo(
            &mut cmd,
            &reporter,
            dev_events::SERVER_TARGET,
            Some(closure.clone()),
        )
        .context("run `cargo build` for the server")?;
        reporter.emit(dev_events::DevEvent::StageFinished {
            target: dev_events::SERVER_TARGET.into(),
            stage: "cargo".into(),
            ms: started.elapsed().as_millis() as u64,
        });
        anyhow::ensure!(status.success(), "server build failed");
        if prune {
            prune_server_target(&target_dir, &variant, &gc_before, &summary.unit_messages);
        }
        let exe = summary.executable.context(
            "cargo reported success but emitted no executable artifact — \
             is `server_bin` the name of an actual [[bin]] target?",
        )?;
        let stamp = BinStamp::of(&exe);
        let changed = last != stamp;
        last = stamp;
        if let (Some(h), Some(sources)) = (&hot, sources) {
            if changed {
                h.rebased(exe.clone(), sources);
            }
        }
        // A server that is not running needs starting whether or not
        // this build moved the binary (a fix after a crash, or after a
        // failed first build that left an old binary in place).
        if changed || shared.down.load(std::sync::atomic::Ordering::SeqCst) {
            // The loop drops it once the (re)started server answers.
            *shared.restart_hold.lock().unwrap() = Some(hold);
            Ok(dev_reload::Rebuilt::Changed)
        } else {
            Ok(dev_reload::Rebuilt::Unchanged)
        }
    };
    Ok((roots, Box::new(build), check))
}

/// Turn `cmd` (`cargo`) into the server's `cargo build`: the verb, the
/// selecting args, the target dir, and the build's CPU priority.
///
/// The server builds at lower priority ([`BuildPriority::server_build`],
/// `IDEALYST_SERVER_BUILD_NICE`): a save in a crate the bundle and the
/// server share starts the web build or hot patch and this build in the
/// same second, and the web side is the one the user is waiting on. At
/// equal priority they split the cores and both slow down; lowered, the
/// server takes only the cores the web build leaves idle — and every core
/// when nothing competes, since `-j` stays cargo's default. Only this
/// build is lowered: `cargo run` (the server process itself) and the web
/// build keep the session's priority.
fn prepare_server_build(cmd: &mut Command, base_args: &[String], target_dir: &Path, priority: BuildPriority) {
    cmd.arg("build").args(server_profile_args()).args(base_args).arg("--target-dir").arg(target_dir);
    priority.apply(cmd);
}

/// `--optimized`'s level for this session's server, set once at start.
static SERVER_OPT_LEVEL: std::sync::OnceLock<Option<u8>> = std::sync::OnceLock::new();

fn set_server_opt_level(level: Option<u8>) {
    let _ = SERVER_OPT_LEVEL.set(level);
}

fn server_opt_level() -> Option<u8> {
    SERVER_OPT_LEVEL.get().copied().flatten()
}

/// The `--config` profile overrides every cargo command of this session's
/// server carries: [`server_profile_config`] for its `--optimized` level.
/// The build ([`prepare_server_build`]) and the run
/// ([`cargo_run_command`]) MUST carry the same ones, or `cargo run` finds
/// the build stale and compiles again (or, refusing to, fails).
fn server_profile_args() -> Vec<String> {
    server_profile_config(server_opt_level())
        .into_iter()
        .flat_map(|setting| ["--config".to_string(), setting])
        .collect()
}

/// `idealyst dev --optimized LEVEL` for the server: dependencies at
/// `opt-level = 3` (they compile once), the workspace's own crates at
/// LEVEL (they rebuild after each edit), and line tables everywhere so a
/// panic names its `file:line`. Debug assertions and overflow checks stay
/// as the project's dev profile has them. Nothing without a level.
fn server_profile_config(level: Option<u8>) -> Vec<String> {
    let Some(level) = level else { return Vec::new() };
    vec![
        "profile.dev.package.\"*\".opt-level=3".to_string(),
        format!("profile.dev.opt-level={}", level.min(3)),
        "profile.dev.debug=\"line-tables-only\"".to_string(),
        "profile.dev.package.\"*\".debug=\"line-tables-only\"".to_string(),
    ]
}

/// The record name of one server build in `idealyst-dev-server`: the
/// manifest plus the selecting args (package, features, bin). Several
/// apps' servers share that dir, each recorded under its own name.
fn server_record_variant(manifest: &Path, args: &[String]) -> String {
    build_ios::target_gc::variant_key(&format!("{} {}", manifest.display(), args.join(" ")))
}

/// How long a server's record in `idealyst-dev-server` keeps its units
/// without a rebuild — the dir outlives any app that stops using it.
const SERVER_RECORD_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 86_400);

/// Record a server build's units and prune `idealyst-dev-server` to what
/// the recorded server builds use (`build_ios::target_gc`).
///
/// Every app in the workspace builds its server into that ONE dir (see
/// [`server_target_dir`]), so each build records under its own name and
/// the prune keeps the union; a record not refreshed in
/// [`SERVER_RECORD_TTL`] stops counting. NEVER for `--shared-target`:
/// that dir is the workspace's own `target/`, where everything not
/// recorded is the user's build. A build run by `--no-build`'s `cargo
/// run` (or an older CLI) records nothing, so its units can be pruned by
/// another session's build — that costs it one rebuild, never
/// correctness. Never fatal.
fn prune_server_target(
    target_dir: &Path,
    variant: &str,
    before: &build_ios::target_gc::IncrementalSnapshot,
    messages: &[String],
) {
    let mut units = build_ios::target_gc::CargoUnits::default();
    for m in messages {
        units.absorb(m);
    }
    let spec = build_ios::target_gc::BuildSpec {
        target_dir,
        triple: None,
        release: false,
        variant: variant.to_string(),
        record_ttl: Some(SERVER_RECORD_TTL),
    };
    let report = build_ios::target_gc::record_and_prune_or_log(&spec, &units, before);
    if let Some(summary) = report.summary() {
        crate::dlog!("dev server", "{summary} in {}", target_dir.display());
    }
}

/// The native-only session's server build: the same recorded `cargo build`
/// the full-stack watcher runs, once, before [`spawn_backend`]'s `cargo
/// run` (which then finds it fresh). Without it the server's units would
/// be the one unrecorded build in `idealyst-dev-server`, and the next
/// recorded build there — another app's — would prune them. A failure is
/// returned for logging only; `cargo run` reports it again the way it
/// always did.
fn build_server_recorded(dir: &Path, manifest: &build_ios::Manifest, target_dir: &Path, prune: bool) -> Result<()> {
    let (watched_manifest, base_args) = server_build_args(dir, manifest)?;
    let mut cmd = Command::new("cargo");
    cmd.current_dir(dir);
    prepare_server_build(&mut cmd, &base_args, target_dir, BuildPriority::server_build());
    let before = build_ios::target_gc::IncrementalSnapshot::take(target_dir);
    let (status, summary) =
        dev_events::process::run_cargo(&mut cmd, &dev_events::global(), dev_events::SERVER_TARGET, None)
            .context("run `cargo build` for the server")?;
    anyhow::ensure!(status.success(), "server build failed");
    if prune {
        let variant = server_record_variant(&watched_manifest, &base_args);
        prune_server_target(target_dir, &variant, &before, &summary.unit_messages);
    }
    Ok(())
}

/// The host's target triple (`rustc -vV`), for the server's progress
/// total — its build is for the host, not wasm. `None` if rustc cannot
/// say; the bar then counts without a total.
fn host_triple() -> Option<String> {
    static HOST: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        let out = Command::new("rustc").arg("-vV").output().ok()?;
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|l| l.strip_prefix("host: ").map(|h| h.trim().to_string()))
    })
    .clone()
}

/// Spawn the project's declared server with `cargo run`, its output
/// captured as `output{source: server}` events (see
/// [`forward_server_output`]) and written to `log`. Mirrors the dispatch
/// in `idealyst run server`:
///
/// - `server_manifest` → `cargo run --manifest-path <it> [--bin <server_bin>]`
///   (the standalone workspace already enables its server deps; no
///   `--features server`).
/// - `server_bin` alone → `cargo run -p <pkg> --bin <it> --features server`.
///
/// `PORT` is always set from `port` (see [`dev_server_port`] — `--port`
/// overrides the manifest's `server_port`). `web_dist`, when given, is
/// passed as `WEB_DIST` so a standalone full-stack server serves the
/// freshly-staged bundle. Returns the child for kill-on-restart and
/// Ctrl-C bookkeeping.
///
/// `target_dir` MUST be the same directory [`server_watch_setup`]'s
/// rebuild closure used. The watcher builds and this runs; pointing them
/// at different dirs would make every respawn a fresh compile inside
/// `cargo run` — which is exactly the port-is-down-while-compiling bug
/// this pair exists to avoid.
/// The port the project's own server binds for this dev session.
///
/// `--port` wins over `[package.metadata.idealyst.app].server_port`;
/// with no flag the manifest value stands, so existing projects are
/// unaffected.
///
/// EVERY consumer of the dev server's address must resolve it here: the
/// `PORT` handed to the spawned server, the URL the browser opens, the
/// `IDEALYST_SERVER_URL` the jobs worker calls, and the same var handed
/// to native clients. They have to agree — a client pointed at 3000
/// while the server binds 9000 is a session where every API call fails
/// with a connection refusal that looks like a broken server.
fn dev_server_port(args: &Args, app: &build_ios::AppMetadata) -> u16 {
    args.port.unwrap_or(app.server_port)
}

/// `cargo run`, with `idealyst run-linked` as cargo's runner for the host,
/// so the process started is the binary the linker wrote, not the copy
/// cargo makes of it on every run — which macOS scans on first exec, 8 s
/// for a large debug server on every session start (see
/// [`super::run_linked`]). A project that configures its own runner keeps
/// it.
fn cargo_run_command() -> std::process::Command {
    let mut cmd = std::process::Command::new("cargo");
    cmd.arg("run").args(server_profile_args());
    if let Some(config) = linked_runner_config() {
        cmd.arg("--config").arg(config);
    }
    cmd
}

/// The `--config` for [`cargo_run_command`], decided once per session.
fn linked_runner_config() -> Option<&'static str> {
    static CONFIG: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let host = host_triple()?;
            let idealyst = std::env::current_exe().ok()?;
            let cwd = std::env::current_dir().ok()?;
            let cargo_home = std::env::var_os("CARGO_HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")));
            if let Some(at) = super::run_linked::configured_runner(
                &cwd,
                cargo_home.as_deref(),
                &host,
                |k| std::env::var(k).ok(),
            ) {
                crate::dlog!(
                    "dev web",
                    "the server runs through the runner configured at {at}, as `cargo run` \
                     would; on macOS each session's first start then pays a scan of the \
                     binary cargo copied",
                );
                return None;
            }
            Some(super::run_linked::runner_config(&idealyst, &host))
        })
        .as_deref()
}

fn set_backend_bind_env(cmd: &mut Command, host: &str, port: u16) {
    cmd.env("HOST", host).env("PORT", port.to_string());
}

fn spawn_backend(
    dir: &Path,
    manifest: &build_ios::Manifest,
    web_dist: Option<&Path>,
    target_dir: &Path,
    port: u16,
    host: &str,
    dev_stream: Option<&str>,
    log: &Path,
    prebuilt: bool,
    refuse_compile: bool,
    hot_env: &[(String, String)],
    worker_page_env: Option<&str>,
) -> Result<ServerProc> {
    let app = &manifest.app;
    let mut cmd = cargo_run_command();
    cmd.envs(hot_env.iter().map(|(k, v)| (k, v)));
    cmd.arg("--target-dir").arg(target_dir);
    if let Some(rel) = &app.server_manifest {
        let joined = dir.join(rel);
        if !joined.is_file() {
            anyhow::bail!(
                "server_manifest points at {}, which doesn't exist (resolved \
                 relative to the app crate dir {}). Fix \
                 `[package.metadata.idealyst.app].server_manifest`.",
                joined.display(),
                dir.display(),
            );
        }
        // Collapse `../..` for a clean `--manifest-path`; canonicalize
        // can't fail — we just confirmed it's a file.
        let manifest_path = std::fs::canonicalize(&joined).unwrap_or(joined);
        cmd.arg("--manifest-path").arg(&manifest_path);
        if let Some(bin) = &app.server_bin {
            cmd.arg("--bin").arg(bin);
        }
    } else if let Some(bin) = &app.server_bin {
        cmd.arg("-p")
            .arg(&manifest.name)
            .arg("--bin")
            .arg(bin)
            .arg("--features")
            .arg("server");
    } else {
        anyhow::bail!("no server declared (set server_bin or server_manifest)");
    }
    // Resolved by the caller through `dev_server_port` — NOT read off
    // `app.server_port` here, so a `--port` override reaches the process
    // that actually binds.
    set_backend_bind_env(&mut cmd, host, port);
    if let Some(d) = web_dist {
        cmd.env("WEB_DIST", d);
    }
    // Where the page's dev stream is: a server on the framework's router
    // proxies `/__idealyst/*` to it (`server::dev_stream`), so the page
    // reaches it on its own origin.
    if let Some(stream) = dev_stream {
        cmd.env("IDEALYST_DEV_STREAM", stream);
    }
    // And where the Robot relay is, so the same server proxies the page's
    // robot WebSocket at `/__idealyst/relay` (`server::dev_stream::RELAY_PATH`):
    // the relay's own port is a loopback port of this process, unreachable
    // from a browser outside it (a devcontainer forwards the app's port
    // only), and the page's robot client dials its own origin first.
    if let Ok(relay) = std::env::var("IDEALYST_ROBOT_RELAY_URL") {
        cmd.env(DEV_RELAY_ENV, relay);
    }
    apply_pubsub_env(&mut cmd, dir);
    // Its output is captured, never inherited: request logs, tracing and
    // panics are the app's, not the dev loop's, and on the terminal they
    // buried the session's own lines (and shredded the panel's grid).
    // Each line is an `output{source: server}` event — tagged `[server]`
    // on a plain terminal, kept out of the panel's default log view,
    // written to server.log.
    //
    // stdin is a pipe this process holds the write end of (inside the
    // `Child`, never taken) and never writes to: a server on the
    // framework's router exits when it reads EOF there
    // (`server::dev_parent`), which is the OS closing the pipe when this
    // process dies — a SIGKILL included, which runs none of our teardown.
    cmd.env(DEV_PARENT_ENV, "stdin")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    // `idealyst test --workers` starts this same command again for each
    // other worker, on its own port, relay and bundle copy.
    if let (Some(page_env), Some(web_dist)) = (worker_page_env, web_dist) {
        let template = super::test::workers::WorkerTemplate::server(
            &cmd,
            web_dist,
            std::env::var("IDEALYST_ROBOT_RELAY_URL").ok(),
            page_env.to_string(),
        );
        if let Err(e) = template.write(&project_state_dir(dir)) {
            crate::dlog!("dev", "cannot write the test worker template: {e:#}");
        }
    }
    // After the worker template: a worker's `cargo run` is not retried.
    let refused_compile = refuse_compile && refuse_run_compiles(&mut cmd);
    let mut child = cmd.spawn().context("spawn server (`cargo run`)")?;
    write_server_record(&server_record_path(log), child.id());
    let recompile = prebuilt.then(|| build_ios::target_gc::rounded_mtime_cause(target_dir));
    let output = forward_server_output(&mut child, log, recompile);
    Ok(ServerProc { child, output, refused_compile })
}

/// Make `cmd` (the server's `cargo run`) refuse to compile
/// ([`super::rustc_refuse`]): it starts the binary the session built, or
/// stops. Only under the session's own runner, `idealyst run-linked`,
/// which keeps the wrapper out of the server's environment; a project
/// runner would hand it on. Returns whether it applied.
fn refuse_run_compiles(cmd: &mut Command) -> bool {
    let Some(idealyst) = linked_runner_config().and_then(|_| std::env::current_exe().ok()) else {
        return false;
    };
    cmd.env("RUSTC_WRAPPER", idealyst).env(super::rustc_refuse::ENV, "1");
    true
}

/// Read the server's stdout and stderr on their own threads, each line an
/// `output{source: server, target: server}` event. A panic line is also an
/// `error` from the server, naming the log with the rest of its output.
/// The last lines are kept, for [`ServerOutput::cause`].
///
/// `recompile` is `Some` when a build of ours just produced the server, so
/// `cargo run` should compile nothing: its stderr is then watched for
/// cargo's lines (a [`CargoRunWatch`]), with the cause to report if it
/// compiles anyway.
fn forward_server_output(child: &mut Child, log: &Path, recompile: Option<Option<String>>) -> ServerOutput {
    use std::io::{BufRead, BufReader, Read};
    type Tail = Arc<Mutex<std::collections::VecDeque<String>>>;
    fn pump(
        pipe: Option<impl Read + Send + 'static>,
        log: String,
        tail: Tail,
        mut recompile: Option<(CargoRunWatch, Option<String>)>,
    ) -> Option<std::thread::JoinHandle<()>> {
        let pipe = pipe?;
        Some(std::thread::spawn(move || {
            let reporter = dev_events::global();
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                if let Some((watch, cause)) = &mut recompile {
                    if watch.compiles(&line) {
                        reporter.emit(dev_events::DevEvent::ServerRecompiling {
                            target: dev_events::SERVER_TARGET.into(),
                            cause: cause.take(),
                        });
                    }
                }
                {
                    let mut tail = tail.lock().unwrap();
                    tail.push_back(line.clone());
                    if tail.len() > OUTPUT_TAIL {
                        tail.pop_front();
                    }
                }
                reporter.target_output(
                    dev_events::SERVER_TARGET,
                    dev_events::SERVER_OUTPUT_SOURCE,
                    line.clone(),
                );
                if let Some(message) = server_panic(&line, &log) {
                    reporter.error(dev_events::SERVER_TARGET, message);
                }
            }
        }))
    }
    let log = log.display().to_string();
    let tail: Tail = Arc::default();
    // Cargo writes its `Compiling` lines to stderr.
    let pumps = [
        pump(child.stdout.take(), log.clone(), tail.clone(), None),
        pump(child.stderr.take(), log, tail.clone(), recompile.map(|cause| (CargoRunWatch::default(), cause))),
    ];
    ServerOutput { pumps: pumps.into_iter().flatten().collect(), tail }
}

/// Reads `cargo run`'s stderr for the first sign it is compiling. Cargo's
/// own lines come first and end at `Running \`…\``; after that the stream
/// is the server's, whose output is never read as cargo's.
#[derive(Debug, Default)]
struct CargoRunWatch {
    done: bool,
}

impl CargoRunWatch {
    /// Whether `line` is the first `Compiling` line of this `cargo run`.
    fn compiles(&mut self, line: &str) -> bool {
        if self.done {
            return false;
        }
        let plain = dev_events::plain::strip_ansi(line);
        let plain = plain.trim_start();
        if plain.starts_with("Running `") {
            self.done = true;
            return false;
        }
        if plain.starts_with("Compiling ") {
            self.done = true;
            return true;
        }
        false
    }
}

/// Say at the session's start when `dir` is on a filesystem that rounds
/// the file times cargo sets: every cargo run there recompiles most of
/// the graph, and the server's `cargo run` compiles it a second time
/// after its build (`server_recompiling`).
fn warn_if_target_rounds_mtimes(dir: &Path) {
    if let Some(cause) = build_ios::target_gc::rounded_mtime_cause(dir) {
        dev_events::global().warn("dev server", cause);
    }
}

/// The error a server output line reports, if it is a panic's first line
/// (`thread 'main' panicked at src/main.rs:9:5:`).
fn server_panic(line: &str, log: &str) -> Option<String> {
    let plain = dev_events::plain::strip_ansi(line);
    let at = plain.find(" panicked at ")?;
    if !plain[..at].trim_start().starts_with("thread ") {
        return None;
    }
    let what = plain.trim().trim_end_matches(':');
    Some(format!("{what} — its output is in {log}"))
}

/// Forward the local `[pubsub]` + `[cache]` backends from `dev.toml` /
/// `idealyst.toml` as `IDEALYST_PUBSUB_*` / `IDEALYST_CACHE_*` so a
/// server/worker `main` calling `pubsub::configure_from_env()` /
/// `cache::configure_from_env()` connects to the same shared backend across
/// instances.
fn apply_pubsub_env(cmd: &mut std::process::Command, dir: &Path) {
    if let Ok(cfg) = crate::dev_config::DevConfig::load(dir) {
        if let Some(ps) = &cfg.pubsub {
            if let Some(b) = &ps.backend {
                cmd.env("IDEALYST_PUBSUB_BACKEND", b);
            }
            if let Some(u) = &ps.url {
                cmd.env("IDEALYST_PUBSUB_URL", u);
            }
        }
        if let Some(cache) = &cfg.cache {
            if let Some(b) = &cache.backend {
                cmd.env("IDEALYST_CACHE_BACKEND", b);
            }
            if let Some(u) = &cache.url {
                cmd.env("IDEALYST_CACHE_URL", u);
            }
        }
    }
}

/// Spawn the jobs worker process (mirrors [`spawn_backend`]), pointing it at the
/// shared queue backend + the dev server. The worker's `main` is the author's,
/// and typically calls `jobs::configure_from_env().await?` to read the
/// `IDEALYST_JOBS_*` env this sets.
fn spawn_worker(
    dir: &Path,
    manifest: &build_ios::Manifest,
    jobs: &crate::dev_config::JobsConfig,
    server_host: &str,
    server_port: u16,
) -> Result<std::process::Child> {
    let app = &manifest.app;
    let mut cmd = cargo_run_command();
    if let Some(rel) = &app.worker_manifest {
        let joined = dir.join(rel);
        if !joined.is_file() {
            anyhow::bail!(
                "worker_manifest points at {}, which doesn't exist (resolved relative \
                 to the app crate dir {}). Fix `[package.metadata.idealyst.app].worker_manifest`.",
                joined.display(),
                dir.display(),
            );
        }
        let manifest_path = std::fs::canonicalize(&joined).unwrap_or(joined);
        cmd.arg("--manifest-path").arg(&manifest_path);
        if let Some(bin) = &app.worker_bin {
            cmd.arg("--bin").arg(bin);
        }
    } else if let Some(bin) = &app.worker_bin {
        cmd.arg("-p")
            .arg(&manifest.name)
            .arg("--bin")
            .arg(bin)
            .arg("--features")
            .arg("server");
    } else {
        anyhow::bail!("no worker declared (set worker_bin or worker_manifest)");
    }
    if let Some(b) = &jobs.backend {
        cmd.env("IDEALYST_JOBS_BACKEND", b);
    }
    if let Some(u) = &jobs.url {
        cmd.env("IDEALYST_JOBS_URL", u);
    }
    // Same resolved port the server was spawned on — a worker calling
    // back into the manifest's port after `--port` moved the server
    // would talk to nothing.
    cmd.env(
        "IDEALYST_SERVER_URL",
        http_url(connect_host(server_host), server_port),
    );
    cmd.env("PORT", server_port.to_string());
    apply_pubsub_env(&mut cmd, dir);
    cmd.spawn().context("spawn worker (`cargo run`)")
}

/// Launch the headless web client once the server's listener is up (same
/// TCP-poll dance as [`spawn_browser_opener`]). The browser `Child` goes into
/// `children` so Ctrl-C / MCP `dev_session` `stop` teardown kills it with the session.
fn connect_host(host: &str) -> &str {
    match host {
        "0.0.0.0" => "127.0.0.1",
        "::" | "[::]" => "::1",
        _ => host,
    }
}

fn http_authority(host: &str, port: u16) -> String {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn http_url(host: &str, port: u16) -> String {
    format!("http://{}", http_authority(host, port))
}

fn browser_url(host: &str, port: u16) -> String {
    let host = match host {
        "0.0.0.0" | "::" | "[::]" => "localhost",
        host => host,
    };
    http_url(host, port)
}

fn connect_http(host: &str, port: u16, timeout: std::time::Duration) -> Option<std::net::TcpStream> {
    use std::net::ToSocketAddrs;
    (host.trim_start_matches('[').trim_end_matches(']'), port)
        .to_socket_addrs().ok()?
        .find_map(|addr| std::net::TcpStream::connect_timeout(&addr, timeout).ok())
}

fn spawn_headless_client(host: &str, port: u16, dir: &Path, children: Arc<Mutex<Vec<Child>>>) {
    let url = browser_url(host, port);
    let host = connect_host(host).to_string();
    // Per-port profile: chromium's ProcessSingleton means a second launch on
    // the SAME user-data-dir doesn't start a browser — it hands the URL to
    // whatever instance holds the lock (possibly a stale one from a dead
    // session) and exits. Port-suffixing keeps sessions from hijacking each
    // other.
    let profile = project_state_dir(dir).join(format!("headless-client-profile-{port}"));
    std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while std::time::Instant::now() < deadline {
            if connect_http(&host, port, std::time::Duration::from_millis(250)).is_some() {
                match crate::headless_client::launch(&url, &profile) {
                    Ok(child) => children.lock().unwrap().push(child),
                    Err(e) => crate::dlog!("dev", "headless web client failed: {e:#}"),
                }
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        crate::dlog!("dev", "headless web client: server never came up on port {port}");
    });
}

/// Open the browser at the project's web URL once the server is
/// actually accepting connections. Background-threaded because
/// `serve_static` blocks the caller.
///
/// Host translation: the server may bind `0.0.0.0` / `::` to expose
/// over LAN, but the *connect* address has to be loopback —
/// `http://0.0.0.0:…` doesn't resolve in any browser. We rewrite any
/// wildcard host to `localhost`.
///
/// If `open` (macOS) / `xdg-open` (Linux) / `start` (Windows) isn't
/// available, or the TCP poll times out, we exit silently — the URL
/// is already logged above, so the user can click that.
fn spawn_browser_opener(host: &str, port: u16, no_open: bool) {
    if !opens_browser(no_open, std::env::var_os("IDEALYST_TEST_DRIVER").is_some()) {
        crate::dlog!("dev web", "not opening a browser");
        return;
    }
    let url = browser_url(host, port);
    let host = connect_host(host).to_string();
    std::thread::spawn(move || {
        // Poll until the listener is up. Short cap — the bind is
        // synchronous from the spawning thread's perspective so this
        // usually resolves in <50 ms.
        use std::time::{Duration, Instant};
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if connect_http(&host, port, Duration::from_millis(100)).is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        open_url_in_browser(&url);
    });
}

/// Whether the session opens the default browser at its URL.
///
/// Not with `--no-open`, and never when the CLI is DRIVING a browser:
/// `idealyst test` (parity / robot) sets `IDEALYST_TEST_DRIVER=1` and launches
/// its own headless client at a pinned viewport. A second client on the relay
/// means the verbs are answered by whichever dialled, in practice the visible
/// window, which lays the page out at the user's display size, so every element
/// of a parity run mismatches. It also steals focus mid-test.
fn opens_browser(no_open: bool, test_driver: bool) -> bool {
    !no_open && !test_driver
}

pub(crate) fn open_url_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let (cmd, args): (&str, Vec<&str>) = ("open", vec![url]);
    #[cfg(target_os = "linux")]
    let (cmd, args): (&str, Vec<&str>) = ("xdg-open", vec![url]);
    #[cfg(target_os = "windows")]
    let (cmd, args): (&str, Vec<&str>) = ("cmd", vec!["/C", "start", "", url]);
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    let (cmd, args): (&str, Vec<&str>) = ("", vec![url]);

    if cmd.is_empty() {
        return;
    }
    let _ = Command::new(cmd)
        .args(&args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

/// iOS launcher. Reuses the `run-ios` crate's pipeline:
/// builds the staticlib (with or without the runtime-server shell feature),
/// drops it into an Xcode bundle, and launches the simulator.
///
/// In runtime-server mode the dev-server handles reload on source
/// change and the iOS app re-renders automatically. Local mode (the
/// default) builds and runs once, then rebuilds and relaunches on a
/// rebuild request (the panel's `r`, the control endpoint, the MCP's
/// `dev_session` `rebuild`) — not on every save, which would kill the app's state
/// mid-edit ([`register_local_relauncher`]).
fn launch_ios(dir: &Path, args: &Args, runtime_server_port: Option<u16>) -> Result<()> {
    launch_ios_once(dir, args, runtime_server_port)?;
    if args.local {
        let (dir, args) = (dir.to_path_buf(), args.shallow_clone());
        register_local_relauncher("ios", move || launch_ios_once(&dir, &args, None));
    }
    Ok(())
}

/// Run a native target's first build + launch, reported as its initial
/// build. These launchers return once the app is started (web reports its
/// own builds; the terminal target blocks for the app's life). `idealyst
/// test` starts its readiness clock at this `BuildFinished`, so a cold
/// build of any length is not counted against the app's launch.
fn initial_native_build(target: &'static str, build: impl FnOnce() -> Result<()>) -> Result<()> {
    crate::dev_log::emit(dev_events::DevEvent::BuildStarted {
        target: target.into(),
        cause: dev_events::BuildCause::Initial,
    });
    let started = std::time::Instant::now();
    let result = reporting_native_build(target, build);
    let outcome = match &result {
        Ok(()) => dev_events::BuildOutcome::Ready { gen: 1 },
        Err(e) => dev_events::BuildOutcome::Failed { error: format!("{e:#}") },
    };
    crate::dev_log::emit(dev_events::DevEvent::BuildFinished {
        target: target.into(),
        outcome,
        ms: started.elapsed().as_millis() as u64,
    });
    result
}

/// Run a native target's build + launch so the cargo builds in it report
/// to the session as `target`: rustc's errors reach the log and the
/// build's `errors` list. Every dev path that compiles a native wrapper
/// goes through this; without it cargo writes to the CLI's own stderr,
/// which no session reader sees.
fn reporting_native_build<T>(target: &str, build: impl FnOnce() -> T) -> T {
    dev_events::process::in_build_scope(&dev_events::global(), target, build)
}

/// `--ios --gpu` / `--android --gpu` launcher: build the app on the
/// phone's GPU shell, install and launch it, then rebuild and relaunch on
/// each save, like `--macos --gpu`. There is no hot reload on these
/// hosts, so a save restarts the app and its state starts over. `launch`
/// is the target's one-shot local build-install-launch, which reads
/// `args.gpu` for the wrapper.
/// The log tag for `--<target> --gpu` (`dev ios`). `dlog!` takes its tag
/// as a plain string, never a format string, so it is built here.
fn phone_gpu_tag(target: &str) -> String {
    format!("dev {target}")
}

/// The GPU shell crate a `--<target> --gpu` wrapper depends on, under the
/// framework root.
fn gpu_shell_crate(target: &str) -> Option<&'static str> {
    match target {
        "ios" => Some("crates/gpu-backend/host/ios-gpu"),
        "android" => Some("crates/gpu-backend/host/android-gpu"),
        "macos" => Some("crates/gpu-backend/host/winit"),
        _ => None,
    }
}

/// The framework checkout the app builds against, when it is one (a
/// `path` source); `None` for a git or registry framework.
fn local_framework_root(dir: &Path) -> Option<PathBuf> {
    crate::framework_source::resolve(dir).ok()?.workspace_root().map(Path::to_path_buf)
}

/// What a `--gpu` session watches: the app's local crates, and, when the
/// framework is a local checkout, the GPU shell crate's. The shell is a
/// dependency of the generated wrapper, not of the app, so the app's
/// closure never reaches it, and a save to the shell or the GPU renderer
/// under it never relaunched the app. From a registry or git the shell
/// is not editable and nothing is added.
fn gpu_watch_roots(dir: &Path, target: &str, framework_root: Option<&Path>) -> Vec<PathBuf> {
    let mut roots = dev_reload::watch_roots(&dir.join("Cargo.toml"));
    if let (Some(root), Some(shell)) = (framework_root, gpu_shell_crate(target)) {
        for r in dev_reload::watch_roots(&root.join(shell).join("Cargo.toml")) {
            if !roots.contains(&r) {
                roots.push(r);
            }
        }
        roots.sort();
    }
    roots
}

fn launch_phone_gpu(
    target: &'static str,
    dir: &Path,
    args: &Args,
    launch: fn(&Path, &Args, Option<u16>) -> Result<()>,
) -> Result<()> {
    if !args.local {
        anyhow::bail!(
            "`--{target} --gpu` mounts the app in-process; the runtime-server sidecar renders \
             with the platform's widgets. Drop `--runtime-server`."
        );
    }
    crate::dlog!(&phone_gpu_tag(target), "building + launching on the GPU renderer (restarts on save)…");
    let started = std::time::SystemTime::now();
    launch(dir, args, None)?;

    let roots = gpu_watch_roots(dir, target, local_framework_root(dir).as_deref());
    let (dir_owned, args_owned) = (dir.to_path_buf(), args.shallow_clone());
    let (handle, control) = dev_reload::start_watch_with(
        roots.clone(),
        dev_reload::ReloadSignal::new(),
        target,
        dev_events::global(),
        crate::dev_log::no_watch(),
        move || {
            reporting_native_build(target, || launch(&dir_owned, &args_owned, None))?;
            Ok(dev_reload::Rebuilt::Changed)
        },
    )?;
    // A save made during the first build raised no event: catch it up.
    if !dev_reload::modified_since(&roots, started).is_empty() {
        control.request_rebuild();
    }
    crate::dev_log::register_rebuilder(target, Arc::new(move |n| control.request_rebuild_numbered(n)));
    // The watcher lives for the session.
    std::mem::forget(handle);
    Ok(())
}

fn launch_ios_once(dir: &Path, args: &Args, runtime_server_port: Option<u16>) -> Result<()> {
    let mode = if args.local {
        run_ios::RunMode::Local
    } else {
        // iOS simulator shares the host's localhost, so loopback is
        // the right address; the CLI bakes the URL into Info.plist's
        // `IdealystDevEndpoint`. (Physical device builds would use
        // `resolve_lan_ip()` here, but those aren't wired yet.)
        let endpoint = runtime_server_port
            .map(|p| format!("ws://127.0.0.1:{p}"))
            .unwrap_or_default();
        run_ios::RunMode::RuntimeServer { endpoint }
    };
    crate::dlog!("dev ios", "building + launching simulator (mode: {:?})…", mode);
    let source = crate::framework_source::resolve(dir)?;
    let artifact = run_ios::run(
        dir,
        run_ios::RunOptions {
            release: false,
            mode,
            source,
            user_features: dev_user_features_native(dir, args),
            // The dev loop relaunches on every change; the default
            // terminate-before-install (inside `run`) already keeps the
            // simulator from re-foregrounding a stale process. A full
            // uninstall would wipe app state on every reload, so keep it off.
            clean: false,
            simulator: args.simulator.clone(),
            env_vars: device_app_env(dir, args, |k| std::env::var(k).ok()),
            gpu: args.gpu,
        },
    )
    .context("iOS dev launch failed")?;
    crate::dlog!(
        "dev ios",
        "running on simulator {} ({})",
        artifact.simulator_udid,
        artifact.app_bundle.display(),
    );
    Ok(())
}

/// Take rebuild requests for a `--local` native target, whose app is a
/// one-shot build with no watcher behind it: each request runs `relaunch`
/// (build, install, launch) on its own thread, reported as a build of
/// `target` so `dev_session` `wait` sees how it ended. A request arriving
/// while one runs is folded into one more run after it, not dropped: the
/// save it was made for may have landed after the running build read the
/// source.
fn register_local_relauncher(target: &'static str, relaunch: impl Fn() -> Result<()> + Send + 'static) {
    struct State {
        running: bool,
        again: bool,
        gen: u64,
    }
    let state = Arc::new(Mutex::new(State { running: false, again: false, gen: 1 }));
    let relaunch = Arc::new(Mutex::new(relaunch));
    crate::dev_log::register_rebuilder(
        target,
        Arc::new(move |request| {
            crate::dev_log::emit(dev_events::DevEvent::RebuildTaken { target: target.into(), request });
            {
                let Ok(mut s) = state.lock() else { return false };
                if s.running {
                    s.again = true;
                    return true;
                }
                s.running = true;
            }
            let (state, relaunch) = (state.clone(), relaunch.clone());
            std::thread::spawn(move || loop {
                crate::dev_log::emit(dev_events::DevEvent::BuildStarted {
                    target: target.into(),
                    cause: dev_events::BuildCause::Forced,
                });
                let started = std::time::Instant::now();
                let result = relaunch
                    .lock()
                    .map_err(|_| anyhow::anyhow!("relaunch lock poisoned"))
                    .and_then(|f| reporting_native_build(target, || (*f)()));
                let Ok(mut s) = state.lock() else { return };
                let outcome = match result {
                    Ok(()) => {
                        s.gen += 1;
                        dev_events::BuildOutcome::Reloaded { gen: s.gen }
                    }
                    Err(e) => dev_events::BuildOutcome::Failed { error: format!("{e:#}") },
                };
                crate::dev_log::emit(dev_events::DevEvent::BuildFinished {
                    target: target.into(),
                    outcome,
                    ms: started.elapsed().as_millis() as u64,
                });
                if !std::mem::take(&mut s.again) {
                    s.running = false;
                    return;
                }
            });
            true
        }),
    );
}

/// Android launcher. Same shape as [`launch_ios`]: builds the cdylib
/// + Java glue + APK via `run-android`, installs to a connected
/// emulator (booting one if none is online), launches the app.
///
/// runtime-server mode swaps the cdylib (backend-android with
/// `runtime-server`) and the Java sources (MainActivity reads
/// `IdealystRuntimeServerUrl` from manifest meta-data and runs a
/// `Handler` tick into `drainRuntimeServer`). Local mode keeps the
/// in-process mount path.
///
/// The Android emulator's QEMU NAT can't reach the host's
/// `0.0.0.0:<port>` directly, but `adb reverse tcp:<port> tcp:<port>`
/// forwards the host port into the emulator's loopback. The CLI
/// sets that up inside `run-android` and bakes
/// `ws://127.0.0.1:<port>` into the APK manifest. Physical devices
/// over USB pick up the same tunnel for free.
fn launch_android(dir: &Path, args: &Args, runtime_server_port: Option<u16>) -> Result<()> {
    launch_android_once(dir, args, runtime_server_port)?;
    // `--local` relaunches on a rebuild request, as iOS does (`launch_ios`).
    if args.local {
        let (dir, args) = (dir.to_path_buf(), args.shallow_clone());
        register_local_relauncher("android", move || launch_android_once(&dir, &args, None));
    }
    Ok(())
}

fn launch_android_once(dir: &Path, args: &Args, runtime_server_port: Option<u16>) -> Result<()> {
    let mode = if args.local {
        run_android::RunMode::Local
    } else {
        run_android::RunMode::RuntimeServer
    };

    crate::dlog!(
        "dev android",
        "building + launching emulator (mode: {:?}{}…",
        mode,
        match runtime_server_port {
            Some(p) => format!(", port={p})"),
            None => ")".to_string(),
        }
    );
    let source = crate::framework_source::resolve(dir)?;
    let artifact = run_android::run(
        dir,
        run_android::RunOptions {
            release: false,
            avd: args.emulator.clone(),
            mode,
            runtime_server_port,
            source,
            user_features: dev_user_features_native(dir, args),
            // The dev process hosts the relay and exported its URL; pass it so
            // run-android bakes it into the manifest + sets up `adb reverse`.
            robot_relay_url: std::env::var("IDEALYST_ROBOT_RELAY_URL").ok(),
            env_vars: device_app_env(dir, args, |k| std::env::var(k).ok())
                .into_iter()
                .filter(|(k, _)| !HOST_PATH_ENV.contains(&k.as_str()))
                .collect(),
            gpu: args.gpu,
        },
    )
    .context("Android dev launch failed")?;
    crate::dlog!(
        "dev android",
        "running on {} ({})",
        artifact.serial,
        artifact.apk.display(),
    );
    *ANDROID_APP.lock().unwrap_or_else(|e| e.into_inner()) = Some(artifact.launched);
    Ok(())
}

/// The Android app this session last installed and started; the robot's
/// `load_url` relaunches it at a deep link ([`relaunch_hook`]).
static ANDROID_APP: Mutex<Option<run_android::LaunchedApp>> = Mutex::new(None);

/// The relay's native `load_url` hook. Only Android can be relaunched at a
/// link from here: `am start -S` stops the app and starts it with the link
/// while the dev session keeps running. Not iOS: no link relaunch is wired
/// for the simulator. Not desktop: the dev session ends when the app it
/// spawned quits.
fn relaunch_hook() -> robot_relay::Relaunch {
    robot_relay::Relaunch(Arc::new(|platform: &str, link: &str| {
        if platform != "android" {
            return Err(format!("this dev session cannot relaunch a {platform} app at a link"));
        }
        let app = ANDROID_APP.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let app = app.ok_or("no Android app was launched by this dev session")?;
        run_android::relaunch_with_link(&app, link).map_err(|e| format!("{e:#}"))
    }))
}

/// `--macos --gpu` launcher: build the app on the GPU desktop host
/// (`build_macos::BuildMode::Gpu`, a `host-winit` window with the macOS
/// native skin), start it, and rebuild and restart it on each save.
///
/// There is no hot reload on this host: a save rebuilds the wrapper and
/// replaces the running app, so the app's state starts over. The Robot
/// reaches it like the AppKit app: the wrapper's `dev` feature starts the
/// bridge, dialling this session's relay when it has one.
fn launch_macos_gpu(
    dir: &Path,
    args: &Args,
    children: Arc<Mutex<Vec<Child>>>,
    app_pid: Arc<Mutex<Option<u32>>>,
) -> Result<()> {
    crate::dlog!("dev macos", "building + launching on the GPU renderer (restarts on save)…");
    let started = std::time::SystemTime::now();
    build_and_swap_macos_gpu(dir, args, &children, &app_pid)?;
    track_project_root(dir);

    let roots = gpu_watch_roots(dir, "macos", local_framework_root(dir).as_deref());
    let (dir_owned, args_owned) = (dir.to_path_buf(), args.shallow_clone());
    let (handle, control) = dev_reload::start_watch_with(
        roots.clone(),
        dev_reload::ReloadSignal::new(),
        "macos",
        dev_events::global(),
        crate::dev_log::no_watch(),
        move || {
            reporting_native_build("macos", || {
                build_and_swap_macos_gpu(&dir_owned, &args_owned, &children, &app_pid)
            })?;
            Ok(dev_reload::Rebuilt::Changed)
        },
    )?;
    // A save made during the first build raised no event: catch it up.
    if !dev_reload::modified_since(&roots, started).is_empty() {
        control.request_rebuild();
    }
    crate::dev_log::register_rebuilder("macos", Arc::new(move |n| control.request_rebuild_numbered(n)));
    // The watcher lives for the session.
    std::mem::forget(handle);
    Ok(())
}

/// Build the GPU wrapper, then replace the running app with the new
/// binary. The old app keeps running through the build, so a failed
/// build leaves it up.
fn build_and_swap_macos_gpu(
    dir: &Path,
    args: &Args,
    children: &Arc<Mutex<Vec<Child>>>,
    app_pid: &Arc<Mutex<Option<u32>>>,
) -> Result<()> {
    let built = build_macos::build(
        dir,
        build_macos::BuildOptions {
            release: false,
            mode: build_macos::BuildMode::Gpu,
            source: crate::framework_source::resolve(dir)?,
            user_features: dev_user_features_native(dir, args),
            universal: false,
        },
    )
    .context("macOS GPU dev build failed")?;
    let app_name = project_app_name(dir);
    pre_launch_clear_registry(dir);
    let mut env_vars = dev_env_vars(dir, args, &app_name, Some(&built.binary), None);
    // The app's launcher-watchdog exits it when this CLI dies.
    env_vars.push(("IDEALYST_LAUNCHER_PID".to_string(), std::process::id().to_string()));
    let binary = built.binary.clone();
    swap_app_process(children, app_pid, || {
        let mut child = Command::new(&binary)
            .envs(env_vars)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .with_context(|| format!("spawn {}", binary.display()))?;
        forward_child_output(&mut child, "macos");
        Ok(child)
    })?;
    write_catalog_path(dir, &built.binary);
    crate::dlog!("dev macos", "running {}", built.binary.display());
    Ok(())
}

/// Replace the session's desktop app with the process `spawn` starts.
///
/// Holds the `children` lock across the whole swap, and the session's
/// exit wait reads the app pid under that lock
/// ([`wait_for_any_child_exit`]), so it sees the old app or the new one,
/// never the gap: killing the old app for a restart does not end the
/// session.
fn swap_app_process(
    children: &Arc<Mutex<Vec<Child>>>,
    app_pid: &Arc<Mutex<Option<u32>>>,
    spawn: impl FnOnce() -> Result<Child>,
) -> Result<()> {
    let mut kids = children.lock().map_err(|_| anyhow::anyhow!("children lock poisoned"))?;
    let old = app_pid.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(i) = old.and_then(|pid| kids.iter().position(|c| c.id() == pid)) {
        let mut old = kids.remove(i);
        let _ = old.kill();
        let _ = old.wait();
    }
    let child = spawn()?;
    *app_pid.lock().unwrap_or_else(|e| e.into_inner()) = Some(child.id());
    kids.push(child);
    Ok(())
}

/// macOS launcher — build the AppKit-backed binary via
/// `build-macos`, then `run-macos` spawns it. No simulator step
/// (we're already on macOS) and no runtime-server shell yet — the macOS
/// backend's first iteration is local-render only (see
/// `docs/macos-backend-plan.md`).
fn launch_macos(dir: &Path, args: &Args, children: Arc<Mutex<Vec<Child>>>, macos_app_pid: Arc<Mutex<Option<u32>>>, runtime_server_port: Option<u16>) -> Result<()> {
    let mode = if args.local {
        run_macos::RunMode::Local
    } else {
        run_macos::RunMode::RuntimeServer
    };
    let build_mode = if args.local {
        build_macos::BuildMode::Local
    } else {
        build_macos::BuildMode::RuntimeServer
    };
    crate::dlog!(
        "dev macos",
        "building + launching native AppKit app (mode: {:?})…",
        mode
    );
    let source = crate::framework_source::resolve(dir)?;

    // Build first so we have the wrapper binary path to pass to the
    // launcher as `IDEALYST_CATALOG_BIN`. The build crate's
    // `build` returns the artifact without running it. runtime-server mode
    // builds the runtime-server wrapper (no user-crate dep); local mode builds
    // the standard mount wrapper.
    let built = build_macos::build(
        dir,
        build_macos::BuildOptions {
            release: false,
            mode: build_mode,
            source: source.clone(),
            user_features: dev_user_features_native(dir, args),
            universal: false, // dev: fast host-arch build
        },
    )
    .context("macOS dev build failed")?;

    let app_name = project_app_name(dir);
    pre_launch_clear_registry(dir);

    // Now launch. The launcher pipes `IDEALYST_CATALOG_BIN` etc. to
    // the spawned app so its bridge auto-start can register the
    // catalog binary in the registry alongside the bridge address.
    // macOS app runs on this host; loopback always reaches the
    // dev-server. Pass the endpoint as an env var the wrapper reads
    // via `runtime_server_shell_native::endpoint_or_panic()`.
    let endpoint = runtime_server_port.map(|p| format!("ws://127.0.0.1:{p}"));
    let mut env_vars = dev_env_vars(dir, args, &app_name, Some(&built.binary), endpoint.as_deref());
    // Tell the app which process launched it, so its launcher-watchdog
    // exits the app when this CLI dies (incl. SIGKILL). Paired with the
    // app-pid wait in the tail of `run` for the reverse direction.
    env_vars.push((
        "IDEALYST_LAUNCHER_PID".to_string(),
        std::process::id().to_string(),
    ));
    let artifact = run_macos::run(
        dir,
        run_macos::RunOptions {
            release: false,
            mode,
            source,
            background: true,
            user_features: dev_user_features_native(dir, args),
            env_vars,
        },
    )
    .context("macOS dev launch failed")?;
    crate::dlog!("dev macos", "running detached ({})", artifact.binary.display());

    // Track the spawned macOS Child so the Ctrl-C handler can kill
    // it on exit; a dropped `Child` orphans the app to `init`, leaving
    // one stray `<project>-macos` process per session.
    if let Some(child) = artifact.child {
        // Record the app pid before moving the handle into `children`, so
        // the tail wait can detect window-close → app-exit and tear down.
        *macos_app_pid.lock().unwrap() = Some(child.id());
        children.lock().unwrap().push(child);
    }

    // Also write `.idealyst/catalog.path` for external tools that read
    // it; the app registry (`~/.idealyst/apps`) is the canonical source.
    write_catalog_path(dir, &artifact.binary);
    // Record so the Ctrl-C handler can deregister.
    track_project_root(dir);
    Ok(())
}

/// Write `<project>/.idealyst/catalog.path` containing the absolute
/// path to a binary that supports `--emit-catalog`. No in-tree reader
/// remains — the app registry is canonical. Best-effort — write failures
/// are logged but don't fail the dev launch.
fn write_catalog_path(project_dir: &Path, binary: &Path) {
    let target = project_state_dir(project_dir).join("catalog.path");
    if let Some(parent) = target.parent() {
        if let Err(e) = std::fs::create_dir_all(parent) {
            crate::dlog!("dev", "could not create {}: {}", parent.display(), e);
            return;
        }
    }
    // Canonicalize the binary path so the MCP server doesn't have to
    // resolve relative paths from a different cwd.
    let canon = std::fs::canonicalize(binary).unwrap_or_else(|_| binary.to_path_buf());
    if let Err(e) = std::fs::write(&target, canon.to_string_lossy().as_bytes()) {
        crate::dlog!("dev", "could not write {}: {}", target.display(), e);
    }
}

/// Path the runtime-server host writes its bound port to. Lives next to the
/// wrapper crate's Cargo.toml so it's automatically scoped per
/// project and gets wiped along with `target/idealyst/` when the
/// user runs `cargo clean`.
fn runtime_server_port_file(project_dir: &Path) -> PathBuf {
    // Mirror `build-runtime-server`'s wrapper dir layout. The wrapper itself
    // lives at `target/idealyst/<project>/runtime-server/host/`; we drop
    // the sentinel one level up so it's discoverable even if the wrapper
    // gets regenerated mid-session.
    // Resolve project name from the project dir's basename — same
    // shape `build-runtime-server::build` uses to compute the wrapper path.
    let project_name = project_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("project");
    // runtime-server dev mode requires the framework workspace anyway (the
    // hot-patch builder + sidecar templating live there). Fall back
    // to the project dir if we somehow can't find a workspace — the
    // caller is dev-only, so the worst case is the sentinel never
    // appears and we time out cleanly.
    let workspace_root = build_ios::require_workspace_root(project_dir)
        .unwrap_or_else(|_| project_dir.to_path_buf());
    // Keyed by THIS CLI's pid.
    //
    // Two dev sessions of the same project on one machine shared this
    // path. Each cleared it, each host wrote to it, and whichever read
    // first won — so the second session's browser tabs connected to the
    // FIRST session's sidecar. Nothing errored; the app simply
    // rendered someone else's tree, and a save in one window changed
    // the other. Per-pid, the two cannot see each other's.
    //
    // The sentinel is written and read within one CLI process, so the
    // pid is available to both ends by construction. (The binaries and
    // the staged bundle are still shared — see `docs/hot-reload.md`.)
    workspace_root
        .join("target/idealyst")
        .join(project_name)
        .join("runtime-server")
        .join(format!("host-port.{}", std::process::id()))
}

/// Poll the runtime-server host's port sentinel file. The host writes
/// its bound port there once `TcpListener::bind` succeeds; the CLI
/// reads it once before launching any platform and bakes the result
/// into every wrapper's `IDEALYST_DEV_ENDPOINT`.
///
/// Returns `None` on timeout — caller bails with a clear error since
/// there's no fallback discovery path.
fn read_host_port_file(path: &Path, timeout: std::time::Duration) -> Option<u16> {
    use std::time::Instant;
    crate::dlog!("dev", "reading host port from {}", path.display());
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Ok(s) = std::fs::read_to_string(path) {
            if let Ok(p) = s.trim().parse::<u16>() {
                crate::dlog!("dev", "host bound port = {p}");
                return Some(p);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    crate::dlog!(
        "dev", "no port written to {} within {:?}",
        path.display(),
        timeout
    );
    None
}

/// Install the global Ctrl-C handler. Walks the shared `children`
/// list and kills each child before exiting. Per-process app
/// registrations clean themselves up via RAII on the bridge side; no
/// extra teardown pass needed here.
/// Files the session removes when Ctrl-C ends it. The handler leaves
/// through `process::exit`, which runs no destructor, so what a `Drop`
/// would have cleaned up — the relay's registrations — is listed here:
/// a `robot.json` left behind names a dead port in the project, and a
/// stale `~/.idealyst/apps` entry waits for the MCP server's pid check.
static REMOVE_ON_EXIT: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub(crate) fn remove_on_exit(paths: Vec<PathBuf>) {
    if let Ok(mut list) = REMOVE_ON_EXIT.lock() {
        list.extend(paths);
    }
}

fn remove_exit_files() {
    if let Ok(list) = REMOVE_ON_EXIT.lock() {
        for path in list.iter() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn install_ctrlc_handler(children: Arc<Mutex<Vec<Child>>>) -> Result<()> {
    ctrlc::set_handler(move || {
        // The empty line ends the terminal's `^C` echo, as it always did.
        dev_events::global().output("dev", "");
        crate::dlog!("dev", "received Ctrl-C — stopping…");
        crate::memory_limit::kill_watched_pids();
        if let Ok(mut guard) = children.lock() {
            for mut child in guard.drain(..) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        remove_exit_files();
        build_ios::retention::Session::finish();
        std::process::exit(0);
    })
    .context("install Ctrl-C handler")?;
    Ok(())
}

fn track_project_root(_dir: &Path) {
    // No-op: bridge.rs writes `~/.idealyst/apps/<name>-<pid>.json` on
    // start and removes it via RAII on graceful shutdown, so there's
    // no separate registry for the CLI to clean up.
}

impl Args {
    /// Cheap clone of the bits each per-target worker needs. We
    /// don't `derive(Clone)` because `PathBuf` already clones cheaply
    /// and the rest is `Copy` / small `String`s — a tiny manual
    /// clone keeps it explicit which fields cross the thread
    /// boundary.
    /// `--debuginfo`, or its default. `--lean` is `none`, whatever the
    /// project configures (the flags conflict on the command line).
    fn debuginfo_setting(&self) -> Result<build_web::DebugInfo> {
        if self.lean {
            return Ok(build_web::DebugInfo::None);
        }
        self.debuginfo.as_deref().map_or(Ok(build_web::DebugInfo::default()), build_web::DebugInfo::from_cli)
    }

    /// `--dev-opt`, or its default.
    fn dev_opt_setting(&self) -> Result<build_web::DevOpt> {
        if let Some(level) = self.optimized {
            return Ok(build_web::DevOpt::App(level));
        }
        self.dev_opt.as_deref().map_or(Ok(build_web::DevOpt::default()), build_web::DevOpt::from_cli)
    }

    fn shallow_clone(&self) -> Self {
        Self {
            dir: self.dir.clone(),
            local: self.local,
            runtime_server: self.runtime_server,
            web: self.web,
            premint: self.premint,
            premint_only: self.premint_only,
            premint_report: self.premint_report,
            no_split: self.no_split,
            split: self.split,
            lean: self.lean,
            optimized: self.optimized,
            experimental_build: self.experimental_build,
            experimental_server_patch: self.experimental_server_patch,
            experimental_web_additive: self.experimental_web_additive,
            no_watch: self.no_watch,
            no_open: self.no_open,
            no_config: self.no_config,
            debuginfo: self.debuginfo.clone(),
            dev_opt: self.dev_opt.clone(),
            no_robot: self.no_robot,
            features: self.features.clone(),
            inspect: false,
            shared_target: self.shared_target,
            no_server: self.no_server,
            server_url: self.server_url.clone(),
            isolated: self.isolated.clone(),
            stream_port: self.stream_port,
            headless_client: self.headless_client,
            no_headless_client: self.no_headless_client,
            screenshot_dir: self.screenshot_dir.clone(),
            ios: self.ios,
            simulator: self.simulator.clone(),
            emulator: self.emulator.clone(),
            app_env: self.app_env.clone(),
            android: self.android,
            macos: self.macos,
            terminal: self.terminal,
            linux: self.linux,
            gpu: self.gpu,
            windows: self.windows,
            all: self.all,
            ssr: self.ssr,
            static_only: self.static_only,
            port: self.port,
            ssr_port: self.ssr_port,
            static_port: self.static_port,
            host: self.host.clone(),
            no_build: self.no_build,
            bridge_port: self.bridge_port,
            robot_port: self.robot_port,
            control_port: self.control_port,
            events_port: self.events_port,
            interactive: self.interactive,
            events: self.events.clone(),
            events_file: self.events_file.clone(),
            metrics: self.metrics,
            metrics_diffs: self.metrics_diffs,
            events_schema: self.events_schema,
            // Compatibility flags only — `run` validates them once up
            // front (`core_mode::validate_flags`) and no worker reads
            // them, but they are part of the clap struct so the clone
            // has to carry them.
            new_core: self.new_core,
            old_core: self.old_core,
        }
    }
}

/// Dup2-based fd-2 redirect onto the session log for the life of the
/// interactive panel: the fallback for subprocesses that still inherit
/// the CLI's stdio (see its install site in [`run`]). Installed before
/// any worker thread spawns, because a native build starts writing the
/// moment its worker does.
///
/// Opened for APPEND: the session log's own sink holds a second handle
/// on the same file, and append is what keeps the two writers from
/// overwriting each other's lines.
///
/// Mirrors `host_terminal::stderr_redirect::StderrRedirect`. Kept here
/// (rather than reusing that one) so the CLI doesn't need a public
/// dependency on host-terminal's internals. On drop, restores the
/// saved original fd 2 — leaving the inner host-terminal redirect's
/// own save/restore chain intact when the TUI exits.
pub(crate) struct StderrToLog {
    #[cfg(unix)]
    saved_fd: std::os::raw::c_int,
}

impl StderrToLog {
    pub(crate) fn install(log_path: &Path) -> Self {
        #[cfg(unix)]
        unsafe {
            if let Some(parent) = log_path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let saved_fd = libc::dup(libc::STDERR_FILENO);
            if saved_fd < 0 {
                return Self { saved_fd: -1 };
            }
            let c_path = match std::ffi::CString::new(log_path.to_string_lossy().as_bytes()) {
                Ok(p) => p,
                Err(_) => {
                    libc::close(saved_fd);
                    return Self { saved_fd: -1 };
                }
            };
            let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND;
            let mode: libc::mode_t = 0o644;
            let log_fd = libc::open(c_path.as_ptr(), flags, mode as std::os::raw::c_int);
            if log_fd < 0 {
                libc::close(saved_fd);
                return Self { saved_fd: -1 };
            }
            if libc::dup2(log_fd, libc::STDERR_FILENO) < 0 {
                libc::close(log_fd);
                libc::close(saved_fd);
                return Self { saved_fd: -1 };
            }
            libc::close(log_fd);
            Self { saved_fd }
        }
        #[cfg(not(unix))]
        {
            let _ = log_path;
            Self {}
        }
    }
}

impl Drop for StderrToLog {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            if self.saved_fd >= 0 {
                libc::dup2(self.saved_fd, libc::STDERR_FILENO);
                libc::close(self.saved_fd);
                self.saved_fd = -1;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::time::{Duration, Instant};

    /// Tiny path-only packages keep the app's dependency closure independent
    /// of workspace feature unification and the examples' dev dependencies.
    fn watch_package(dir: &Path, name: &str, deps: &str) {
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "").unwrap();
        std::fs::write(
            dir.join("Cargo.toml"),
            format!("[workspace]\n[package]\nname = '{name}'\nversion = '0.0.0'\nedition = '2021'\n[dependencies]\n{deps}"),
        ).unwrap();
    }

    /// A web-only dev server binds the wildcard by default, and the page it
    /// opens must keep the `localhost` origin it always had: storage,
    /// cookies and service workers are per origin, so opening
    /// `127.0.0.1` instead loses the app's saved state (e7f872f5e). The
    /// full-stack path passes `connect_host` itself and keeps `127.0.0.1`.
    #[test]
    fn regression_wildcard_web_bind_opens_the_localhost_origin() {
        assert_eq!(browser_url("0.0.0.0", 8080), "http://localhost:8080");
        assert_eq!(browser_url("::", 8080), "http://localhost:8080");
        assert_eq!(browser_url("[::]", 8080), "http://localhost:8080");
        assert_eq!(browser_url("192.168.1.5", 8080), "http://192.168.1.5:8080");
        assert_eq!(browser_url(connect_host("0.0.0.0"), 3000), "http://127.0.0.1:3000");
    }

    #[test]
    fn regression_gpu_dev_watches_the_shell_crate_from_a_checkout() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let app = root.join("app");
        watch_package(&app, "app", "");
        watch_package(&root.join("crates/gpu-backend/engine"), "engine", "");
        let alone = gpu_watch_roots(&app, "android", None);
        assert_eq!(alone, vec![app.join("Cargo.toml"), app.join("src")]);
        for (target, shell) in [
            ("android", "crates/gpu-backend/host/android-gpu"),
            ("ios", "crates/gpu-backend/host/ios-gpu"),
            ("macos", "crates/gpu-backend/host/winit"),
        ] {
            watch_package(&root.join(shell), target, "engine = { path = '../../engine' }");
            let roots = gpu_watch_roots(&app, target, Some(&root));
            assert!(roots.contains(&root.join(shell).join("src")), "{target}: {roots:?}");
            assert!(roots.contains(&root.join("crates/gpu-backend/engine/src")), "{target}: the renderer too");
            assert!(roots.contains(&app.join("src")), "{target}: and the app");
        }
    }

    #[test]
    fn a_shell_already_in_the_app_graph_is_watched_once() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let app = root.join("app");
        let shell = root.join("crates/gpu-backend/host/android-gpu");
        watch_package(&shell, "shell", "");
        watch_package(&app, "app", "shell = { path = '../crates/gpu-backend/host/android-gpu' }");
        let alone = gpu_watch_roots(&app, "android", None);
        assert!(alone.contains(&shell.join("src")));
        assert!(alone.contains(&shell.join("Cargo.toml")));
        assert_eq!(gpu_watch_roots(&app, "android", Some(&root)), alone);
    }

    /// Bug (#940): `dev --ios --gpu` logged a literal `[dev {target}]`:
    /// the tag went to `dlog!` as a string literal, which it never formats.
    #[test]
    fn regression_phone_gpu_log_tag_names_the_target() {
        assert_eq!(phone_gpu_tag("ios"), "dev ios");
        assert_eq!(phone_gpu_tag("android"), "dev android");
    }

    /// Regression (#4279, a failed iOS build reports only "cargo build
    /// exited 101"): a native target's build runs in a build scope for that
    /// target, which is what sends rustc's errors to the session.
    #[test]
    fn regression_4279_a_native_dev_build_reports_cargo_as_its_target() {
        let scoped = || dev_events::process::build_scope().map(|(_, target)| target);
        let mut during = None;
        initial_native_build("ios", || {
            during = scoped();
            Ok(())
        })
        .unwrap();
        assert_eq!(during.as_deref(), Some("ios"));
        assert_eq!(scoped(), None);
    }

    /// An iOS `--local` session had no watcher, so a rebuild request
    /// (`dev_session` `rebuild`, the panel's `r`) reached nothing and the only way to
    /// see a change was to stop the session. A registered relauncher takes
    /// the request and runs; one arriving mid-run is folded into one more
    /// run, not dropped.
    #[test]
    fn regression_local_native_session_takes_rebuild_requests() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let runs = Arc::new(AtomicUsize::new(0));
        let counted = runs.clone();
        register_local_relauncher("test-local-relaunch", move || {
            counted.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(150));
            Ok(())
        });
        let first = crate::dev_log::request_rebuild();
        assert!(first.targets.iter().any(|t| t == "test-local-relaunch"), "{:?}", first.targets);
        std::thread::sleep(std::time::Duration::from_millis(30));
        let second = crate::dev_log::request_rebuild();
        assert!(second.targets.iter().any(|t| t == "test-local-relaunch"), "{:?}", second.targets);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while runs.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 2, "the request made mid-run gets a run of its own");
    }

    /// Parse a `dev` invocation the way the real CLI does, so the tests
    /// below exercise clap's own defaulting rather than a hand-built
    /// `Args` that could disagree with the attribute macros.
    fn parse_dev(argv: &[&str]) -> Args {
        use clap::Parser;

        #[derive(Parser)]
        struct TestCli {
            #[command(subcommand)]
            cmd: TestCmd,
        }
        #[derive(clap::Subcommand)]
        enum TestCmd {
            Dev(Args),
        }
        match TestCli::parse_from(argv).cmd {
            TestCmd::Dev(a) => a,
        }
    }

    fn config(toml: &str) -> crate::dev_config::ProjectBuildConfig {
        toml::from_str(toml).unwrap()
    }

    /// The web key a session of `args` builds under, as it is computed for
    /// the real build.
    fn web_dir(args: &Args) -> PathBuf {
        // A stable path: the armed tier's key carries the project's.
        let project = std::env::temp_dir().join("idealyst-config-key-test");
        std::fs::create_dir_all(&project).unwrap();
        let opts = full_stack_bundle_options(args, &test_source(), PathBuf::from("/dist"), None, None, None).unwrap();
        dev_reload::web_target_dir(&project, &opts)
    }

    /// Criterion: a declared build is byte-identical to the flagged command,
    /// for every cache-affecting setting at once and for each alone.
    #[test]
    fn the_configured_build_is_the_flagged_builds_directory() {
        let cases: &[(&str, &[&str])] = &[
            ("local = true", &["--local"]),
            ("local = true\nfeatures = [\"beta\", \"alpha\"]", &["--local", "--features", "alpha,beta"]),
            ("local = true\ndebuginfo = \"full\"", &["--local", "--debuginfo", "full"]),
            ("local = true\ndebuginfo = \"line-tables-only\"", &["--local", "--debuginfo", "line-tables"]),
            ("local = true\ndev_opt = \"fast\"", &["--local", "--dev-opt", "fast"]),
            ("local = true\npremint = true", &["--local", "--premint"]),
            ("local = true\npremint_only = true", &["--local", "--premint-only"]),
            ("local = true\npremint_report = true", &["--local", "--premint-report"]),
            ("local = true\nsplit = true", &["--local", "--split"]),
            ("local = true\nno_robot = true", &["--local", "--no-robot"]),
            ("local = false", &["--runtime-server"]),
            ("", &[]),
        ];
        for (toml, flags) in cases {
            let mut plain = parse_dev(&["x", "dev"]);
            let differences = apply_project_config(&mut plain, &config(toml)).unwrap();
            assert_eq!(differences, [], "{toml}");
            let mut argv = vec!["x", "dev"];
            argv.extend_from_slice(flags);
            let mut flagged = parse_dev(&argv);
            resolve_mode_unconfigured(&mut flagged);
            assert_eq!(web_dir(&plain), web_dir(&flagged), "`{toml}` against {flags:?}");
        }
    }

    /// No configuration means today's flags and defaults: the session keeps
    /// the directory it had before the table existed.
    #[test]
    fn with_no_flags_and_no_configuration_the_defaults_stand() {
        let mut args = parse_dev(&["x", "dev"]);
        resolve_mode_unconfigured(&mut args);
        assert_eq!(args.debuginfo, None);
        assert_eq!(args.debuginfo_setting().unwrap(), build_web::DebugInfo::LineTables);
        assert_eq!(args.dev_opt_setting().unwrap(), build_web::DevOpt::Optimized);
        assert!(args.local, "local is the default mode");
    }

    /// Local mode is the default, and `--runtime-server` is the way out, from
    /// the command line or from `local = false` in the table. `--local` stays
    /// accepted and wins over a table that chose the sidecar.
    #[test]
    fn local_is_the_default_and_runtime_server_opts_out() {
        let unconfigured = |argv: &[&str]| {
            let mut args = parse_dev(argv);
            resolve_mode_unconfigured(&mut args);
            args.local
        };
        assert!(unconfigured(&["x", "dev"]));
        assert!(unconfigured(&["x", "dev", "--local"]), "the old opt-in spelling still parses");
        assert!(!unconfigured(&["x", "dev", "--runtime-server"]));

        let configured = |argv: &[&str], table: &str| {
            let mut args = parse_dev(argv);
            let differences = apply_project_config(&mut args, &config(table)).unwrap();
            let flags: Vec<String> = differences.iter().map(|d| d.flag.clone()).collect();
            (args.local, flags)
        };
        assert_eq!(configured(&["x", "dev"], ""), (true, vec![]), "a table without `local`");
        assert_eq!(configured(&["x", "dev"], "local = false"), (false, vec![]));
        assert_eq!(configured(&["x", "dev", "--runtime-server"], "local = false"), (false, vec![]));
        assert_eq!(configured(&["x", "dev", "--local"], "local = true"), (true, vec![]));
        assert_eq!(
            configured(&["x", "dev", "--local"], "local = false"),
            (true, vec!["--local".to_string()]),
            "--local wins over the table, and warns",
        );
        assert_eq!(
            configured(&["x", "dev", "--runtime-server"], ""),
            (false, vec!["--runtime-server".to_string()]),
            "--runtime-server against the default warns",
        );

        use clap::Parser;
        #[derive(Parser)]
        struct Both {
            #[command(flatten)]
            args: Args,
        }
        assert!(
            Both::try_parse_from(["x", "--local", "--runtime-server"]).is_err(),
            "the two modes conflict",
        );
    }

    /// Each differing cache-affecting flag warns and still wins; a flag that
    /// agrees says nothing, and neither do the behaviour flags.
    #[test]
    fn a_differing_flag_warns_and_wins_and_a_behaviour_flag_does_not_warn() {
        let table = "local = true\ndebuginfo = \"line-tables-only\"\nfeatures = [\"beta\"]";
        let mut args = parse_dev(&["x", "dev", "--debuginfo", "full", "--no-robot"]);
        let differences = apply_project_config(&mut args, &config(table)).unwrap();
        assert_eq!(args.debuginfo_setting().unwrap(), build_web::DebugInfo::Full, "the flag wins");
        assert!(args.local, "what no flag named stays configured");
        assert_eq!(args.features, ["beta"]);
        let flags: Vec<&str> = differences.iter().map(|d| d.flag.as_str()).collect();
        assert_eq!(flags, ["--debuginfo full", "--no-robot"]);
        let web = differences[0].warning(true);
        for needle in [
            "`--debuginfo full` differs from this project's configuration (`line-tables-only`)",
            "separate directory (a full dependency rebuild)",
            "directory is kept",
            "Set `debuginfo` in [package.metadata.idealyst.dev]",
        ] {
            assert!(web.contains(needle), "{web}");
        }
        assert!(!differences[0].warning(false).contains("separate directory"), "only the web bundle's dir is keyed");

        // Agreeing, in the other spelling, and in another order.
        let mut args = parse_dev(&["x", "dev", "--local", "--debuginfo", "line-tables", "--features", "beta"]);
        assert_eq!(apply_project_config(&mut args, &config(table)).unwrap(), []);

        for behaviour in [
            &["--web"][..],
            &["--ios"],
            &["--port", "9000"],
            &["--no-watch"],
            &["--no-open"],
            &["--metrics"],
            &["--interactive"],
            &["--experimental-build"],
        ] {
            let mut argv = vec!["x", "dev"];
            argv.extend_from_slice(behaviour);
            let mut args = parse_dev(&argv);
            assert_eq!(apply_project_config(&mut args, &config(table)).unwrap(), [], "{behaviour:?}");
        }
    }

    #[test]
    fn no_open_keeps_the_browser_shut() {
        assert!(!parse_dev(&["x", "dev"]).no_open, "a session opens the browser by default");
        let args = parse_dev(&["x", "dev", "--no-open"]);
        assert!(args.no_open);
        assert!(opens_browser(false, false));
        assert!(!opens_browser(args.no_open, false), "--no-open");
        assert!(!opens_browser(false, true), "a test driver has its own browser");
    }

    /// `experimental_build` reads from the table, and is no cache setting.
    #[test]
    fn experimental_build_is_configured_but_never_compared() {
        let mut args = parse_dev(&["x", "dev"]);
        apply_project_config(&mut args, &config("experimental_build = true")).unwrap();
        assert!(args.experimental_build);
        let mut args = parse_dev(&["x", "dev", "--experimental-build"]);
        assert_eq!(apply_project_config(&mut args, &config("experimental_build = false")).unwrap(), []);
    }

    /// The way to turn off what the table turns on: flags alone, and it says so.
    #[test]
    fn no_config_ignores_the_table_and_warns_what_that_turns_off() {
        let table = "local = false\nfeatures = [\"beta\"]\ndebuginfo = \"full\"";
        let mut args = parse_dev(&["x", "dev", "--no-config"]);
        let differences = apply_project_config(&mut args, &config(table)).unwrap();
        assert!(args.local, "flags alone: the default, local");
        assert!(args.features.is_empty());
        assert_eq!(args.debuginfo, None);
        let keys: Vec<&str> = differences.iter().map(|d| d.key).collect();
        assert_eq!(keys, ["debuginfo", "features", "local"]);
        assert!(differences.iter().all(|d| d.flag == "--no-config"));
    }

    /// A bad value in the table is an error at the start, naming the table.
    #[test]
    fn a_bad_configured_value_names_the_table() {
        let mut args = parse_dev(&["x", "dev"]);
        let e = apply_project_config(&mut args, &config("debuginfo = \"loud\"")).unwrap_err();
        assert!(format!("{e:#}").contains("[package.metadata.idealyst.dev]"), "{e:#}");
    }

    /// The configured view drops this session's flags: it is what a plain
    /// `idealyst dev` builds, which is the directory protected from retiring.
    #[test]
    fn the_configured_view_ignores_the_sessions_flags() {
        let table = "local = true\ndebuginfo = \"line-tables\"";
        let mut plain = parse_dev(&["x", "dev"]);
        apply_project_config(&mut plain, &config(table)).unwrap();
        let mut oneoff = parse_dev(&["x", "dev", "--debuginfo", "full", "--features", "e2e", "--no-robot"]);
        apply_project_config(&mut oneoff, &config(table)).unwrap();
        assert_ne!(web_dir(&oneoff), web_dir(&plain));
        let configured = configured_args(&oneoff, &config(table)).unwrap();
        assert_eq!(web_dir(&configured), web_dir(&plain));
    }

    /// A `FrameworkSource` for option-shaping tests. Which variant it
    /// is never matters to the fields under test — it is passed
    /// through verbatim.
    fn test_source() -> build_ios::FrameworkSource {
        build_ios::FrameworkSource::Registry {
            registry: "idealyst".to_string(),
            versions: build_ios::FrameworkVersions::default(),
        }
    }

    // ---------------------------------------------------------------
    // Full-stack + WIRE mode: a project declaring a server still gets the
    // runtime-server host. These pin the shape of that loop.
    // ---------------------------------------------------------------

    /// In wire mode the browser runs none of the app's code, so the
    /// bundle is a THIN CLIENT: the one feature that switches
    /// `idealyst::boot::web` to `connect_web`, and none of the
    /// local-render dev features. Compiling the overlay tags, the robot
    /// dial-out or the catalog inventory into it would only inflate a
    /// bundle nobody iterates on — every one of those belongs to code
    /// that runs in the sidecar now.
    #[test]
    fn a_full_stack_wire_bundle_is_a_thin_client() {
        let args = parse_dev(&["idealyst", "dev", "--web"]);
        let opts = full_stack_bundle_options(
            &args,
            &test_source(),
            PathBuf::from("/tmp/dist"),
            None,
            None,
            Some(44321),
        )
        .unwrap();
        assert_eq!(opts.features, vec!["runtime-server".to_string()]);
    }

    /// The project's own server hands out `index.html` verbatim, so
    /// there is no `dev-http` to splice the sidecar URL in at serve
    /// time — it has to be written into the STAGED copy. Without it the
    /// page mounts locally with a console error and never connects,
    /// which looks like a working app that simply never hot-reloads.
    #[test]
    fn a_full_stack_wire_bundle_stages_the_sidecar_url() {
        let args = parse_dev(&["idealyst", "dev", "--web"]);
        let opts = full_stack_bundle_options(
            &args,
            &test_source(),
            PathBuf::from("/tmp/dist"),
            None,
            None,
            Some(44321),
        )
        .unwrap();
        assert_eq!(
            opts.runtime_server_url.as_deref(),
            Some("ws://127.0.0.1:44321"),
        );
    }

    /// The WebSocket is the push channel in wire mode, and both live
    /// tiers reach the page through it. A second channel telling the
    /// page to reload would undo the patch that just landed.
    #[test]
    fn a_full_stack_wire_bundle_has_no_reload_script() {
        let args = parse_dev(&["idealyst", "dev", "--web"]);
        let opts = full_stack_bundle_options(
            &args,
            &test_source(),
            PathBuf::from("/tmp/dist"),
            None,
            Some(9999),
            Some(44321),
        )
        .unwrap();
        assert!(opts.head_script.is_none(), "{:?}", opts.head_script);
    }

    /// `idealyst dev` had no `--features`, so an app's own feature (the
    /// charts demo's `vello`) could not be turned on for a dev run —
    /// though the demo's manifest said `idealyst dev --features vello`.
    /// Native wrappers name it through their dependency on the app; the
    /// local web bundle builds the app crate and takes it as is.
    #[test]
    fn regression_dev_features_reach_the_app_crate() {
        let args = parse_dev(&["idealyst", "dev", "--windows", "--local", "--features", "vello,beta"]);
        assert_eq!(args.features, ["vello", "beta"]);
        // Each platform launches from a `shallow_clone` of the args.
        assert_eq!(args.shallow_clone().features, args.features);
        assert_eq!(app_feature_specs("charts-demo", &args.features), ["charts-demo/vello", "charts-demo/beta"]);

        let web = parse_dev(&["idealyst", "dev", "--web", "--local", "--features", "vello"]);
        let features = local_web_features(&web);
        assert_eq!(features.last().map(String::as_str), Some("vello"));
        assert!(features.starts_with(&web_dev_features_with(false, hot_patch_armed(&web))));

        let none = parse_dev(&["idealyst", "dev", "--web", "--local"]);
        assert!(none.features.is_empty());
        assert!(app_feature_specs("app", &none.features).is_empty());
    }

    /// `--local` is the escape hatch and must be untouched: the full
    /// dev feature set, the reload script, no sidecar URL.
    #[test]
    fn a_full_stack_local_bundle_is_unchanged_by_wire_mode() {
        let args = parse_dev(&["idealyst", "dev", "--web", "--local"]);
        let opts = full_stack_bundle_options(
            &args,
            &test_source(),
            PathBuf::from("/tmp/dist"),
            None,
            Some(9999),
            None,
        )
        .unwrap();
        assert_eq!(
            opts.features,
            web_dev_features_with(false, hot_patch_armed(&args)),
        );
        assert!(opts.runtime_server_url.is_none());
        assert!(opts.head_script.is_some(), "the SSE reload script still rides");
    }

    /// A full-stack project (one declaring `server_bin` /
    /// `server_manifest`) built its web bundle with NO cargo features,
    /// so `idealyst::boot::web`'s relay dial-out — gated behind
    /// `#[cfg(feature = "robot")]` — was never compiled in, and
    /// robot-on-web could not work for such a project however the
    /// session was launched.
    ///
    /// The failure was silent and looked like the opposite: `run()`
    /// still started the relay and registered it in `~/.idealyst/apps`,
    /// so `list_apps` reported a healthy app and every verb then failed
    /// with "no app connected to the relay".
    #[test]
    fn regression_full_stack_web_bundle_compiles_in_robot() {
        let args = parse_dev(&["idealyst", "dev", "--web", "--local"]);
        let opts = full_stack_bundle_options(
            &args,
            &test_source(),
            PathBuf::from("/tmp/dist/web"),
            Some("ws://127.0.0.1:44885".to_string()),
            None,
            None,
        )
        .unwrap();

        assert!(
            opts.features.iter().any(|f| f == "robot"),
            "full-stack bundle must compile in the relay dial-out; got {:?}",
            opts.features,
        );
        assert!(
            opts.features.iter().any(|f| f == "idealyst/dev"),
            "full-stack bundle must enable the dev bridge; got {:?}",
            opts.features,
        );
    }

    /// The other half of the same bug: the relay URL must reach the
    /// STAGED `index.html`. A full-stack server hands that file out
    /// directly, so unlike the static path there is no serve-time head
    /// injection to fall back on — an un-advertised relay leaves the
    /// browser app with nothing to dial even once `robot` is compiled
    /// in.
    #[test]
    fn regression_full_stack_web_bundle_advertises_the_relay() {
        let args = parse_dev(&["idealyst", "dev", "--web", "--local"]);
        let opts = full_stack_bundle_options(
            &args,
            &test_source(),
            PathBuf::from("/tmp/dist/web"),
            Some("ws://127.0.0.1:44885".to_string()),
            None,
            None,
        )
        .unwrap();

        assert_eq!(opts.robot_relay_url.as_deref(), Some("ws://127.0.0.1:44885"));
        assert_eq!(opts.bundle_out_dir.as_deref(), Some(Path::new("/tmp/dist/web")));
    }

    /// `--no-robot` still buys a leaner bundle on the full-stack path,
    /// and `run()` leaves the relay env unset there — so no URL either.
    #[test]
    fn no_robot_drops_the_feature_and_the_relay_url() {
        let args = parse_dev(&["idealyst", "dev", "--web", "--local", "--no-robot"]);
        let opts =
            full_stack_bundle_options(
                &args,
                &test_source(),
                PathBuf::from("/tmp/dist/web"),
                None,
                None,
            None,
        )
                .unwrap();

        assert_eq!(
            opts.features,
            vec![
                "idealyst/dev".to_string(),
                "ui-overlay".to_string(),
                // `--local` without `--split`: the hot-patch tier is
                // armed, and it needs its own feature compiled in.
                "hot-reload".to_string(),
            ],
        );
        assert_eq!(opts.robot_relay_url, None);
    }

    /// Both web paths take their features from one place, so the static
    /// path cannot drift back ahead of the full-stack one.
    #[test]
    fn web_dev_features_gate_only_robot_on_no_robot() {
        assert_eq!(
            web_dev_features(false),
            vec![
                "idealyst/dev".to_string(),
                "robot".to_string(),
                "ui-overlay".to_string(),
            ],
        );
        assert_eq!(
            web_dev_features(true),
            vec!["idealyst/dev".to_string(), "ui-overlay".to_string()],
        );
    }

    /// `idealyst dev --web` died before compiling anything for an app that
    /// names `idealyst` and not `runtime-core`, with cargo's "the package
    /// 'app' does not contain this feature: runtime-core/dev". Every spec a
    /// dev web bundle passes has to resolve through the facade alone, and the
    /// forward has to reach `runtime-core`, or the bundle builds with no Robot
    /// registry and no MCP catalog. Resolved by cargo itself, because a list
    /// of strings passes a string comparison either way.
    #[test]
    fn regression_dev_web_fails_for_an_app_that_only_names_idealyst() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).expect("workspace root");
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(
            dir.path().join("Cargo.toml"),
            format!(
                "[package]\nname = \"only-idealyst\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                 [workspace]\n\n\
                 [dependencies]\nidealyst = {{ path = \"{}\" }}\n",
                repo.join("crates/idealyst").display(),
            ),
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "").unwrap();
        // The framework's own lock, so this resolves nothing from the network.
        std::fs::copy(repo.join("Cargo.lock"), dir.path().join("Cargo.lock")).unwrap();

        let resolve = |features: Vec<String>| {
            let specs: Vec<String> = features.iter().map(|f| build_web::feature_spec(f)).collect();
            let out = std::process::Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
                .current_dir(dir.path())
                .env("CARGO_REGISTRIES_IDEALYST_INDEX", "sparse+https://crates.idealyst.io/index/")
                .args(["tree", "--target", "wasm32-unknown-unknown", "-e", "features", "-i", "runtime-core"])
                .args(["--depth", "1", "--features", &specs.join(",")])
                .output()
                .expect("run cargo tree");
            assert!(
                out.status.success(),
                "cargo rejected {specs:?}: {}",
                String::from_utf8_lossy(&out.stderr),
            );
            String::from_utf8_lossy(&out.stdout).into_owned()
        };

        let local = resolve(web_dev_features_with(false, true));
        assert!(local.contains("runtime-core feature \"dev\""), "the forward reaches runtime-core: {local}");
        assert!(local.contains("runtime-core feature \"hot-reload\""), "{local}");
        resolve(wire_web_features());
    }

    /// `idealyst dev --web` on a project locked to idealyst 4.0.0 died in its
    /// first build with cargo's bare "does not have that feature" for
    /// `idealyst/dev`, which only exists from 6.0.0. The CLI now names the
    /// version and the way out before building.
    #[test]
    fn regression_dev_web_on_a_pre_dev_feature_facade_names_the_version() {
        let lock = |versions: &[&str]| {
            let mut s = String::from("version = 4\n");
            for v in versions {
                s.push_str(&format!("\n[[package]]\nname = \"idealyst\"\nversion = \"{v}\"\n"));
            }
            s.push_str("\n[[package]]\nname = \"runtime-core\"\nversion = \"3.2.0\"\n");
            s
        };
        assert_eq!(facade_without_dev_feature(&lock(&["4.0.0"])), Some(semver::Version::new(4, 0, 0)));
        assert_eq!(facade_without_dev_feature(&lock(&["5.0.0"])), Some(semver::Version::new(5, 0, 0)));
        assert_eq!(facade_without_dev_feature(&lock(&["6.0.0"])), None);
        assert_eq!(facade_without_dev_feature(&lock(&["9.1.0"])), None);
        assert_eq!(facade_without_dev_feature(&lock(&[])), None, "no idealyst: the build reports for itself");
        assert_eq!(facade_without_dev_feature(&lock(&["4.0.0", "6.0.0"])), None, "judged by the newest");

        let dir = tempfile::tempdir().expect("tempdir");
        let app = dir.path().join("crates/app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(dir.path().join("Cargo.lock"), lock(&["4.0.0"])).unwrap();
        let e = check_facade_has_dev_feature(&app).expect_err("a 4.0.0 lock is refused");
        let msg = format!("{e:#}");
        assert!(msg.contains("idealyst 4.0.0"), "{msg}");
        assert!(msg.contains("6.0.0"), "{msg}");
        assert!(msg.contains("1.29"), "{msg}");

        std::fs::write(dir.path().join("Cargo.lock"), lock(&["6.0.0"])).unwrap();
        check_facade_has_dev_feature(&app).expect("a 6.0.0 lock passes");
        let bare = tempfile::tempdir().expect("tempdir");
        check_facade_has_dev_feature(bare.path()).expect("no lock passes");
    }

    /// The overlay is a DEV capability, on BOTH sides. `idealyst build
    /// --web` must neither enable the feature (which would put a tag on
    /// every node of a shipped bundle) nor write a descriptor set (which
    /// only means anything next to a tagged build).
    #[test]
    fn the_overlay_is_dev_only() {
        assert!(web_dev_features(false).iter().any(|f| f == "ui-overlay"));
        let build_rs = include_str!("build.rs");
        assert!(
            !build_rs.contains("ui-overlay"),
            "`idealyst build` must not enable the overlay"
        );
        assert!(
            !build_rs.contains("overlay::"),
            "`idealyst build` must not produce a descriptor set"
        );
        // That `dev` PRODUCES one is asserted where the code lives —
        // `dev_reload`'s `the_watcher_writes_an_archive_the_decision_can_load`.
        // Asserting it from here once meant grepping this file for a
        // string only the assertion itself contained.
    }

    /// The tier stands down when splitting, and the reason is not
    /// caution: the splitter moves functions into lazy chunks and
    /// renumbers the main module's table, so a patch built against the
    /// base pairs with the wrong slots or with nothing at all.
    #[test]
    fn splitting_stands_the_hot_patch_tier_down() {
        assert!(!hot_patch_armed(&parse_dev(&["idealyst", "dev", "--web", "--local", "--split"])));
        assert!(
            hot_patch_armed(&parse_dev(&["idealyst", "dev", "--web", "--local"])),
            "the ordinary dev session arms it"
        );
    }

    /// `idealyst test` builds with `--lean`, and the developer's own
    /// session must not lose what hot patching needs to that: the plain
    /// local session still arms the tier, compiles the `hot-reload`
    /// feature (the `#[component]` split and the page's applier) and keeps
    /// its debug level, so its base keeps the `name` section patches pair
    /// against (`build_web::strips_name_section`).
    #[test]
    fn regression_the_lean_test_build_leaves_the_dev_session_hot_patchable() {
        let dev = parse_dev(&["idealyst", "dev", "--web", "--local"]);
        assert!(hot_patch_armed(&dev));
        assert!(local_web_features(&dev).iter().any(|f| f == "hot-reload"));
        assert_eq!(dev.debuginfo_setting().unwrap(), build_web::DebugInfo::LineTables);
        assert!(!build_web::strips_name_section(false, hot_patch_armed(&dev), dev.debuginfo_setting().unwrap()));

        let lean = parse_dev(&["idealyst", "dev", "--web", "--local", "--lean"]);
        assert!(!hot_patch_armed(&lean), "nothing is edited, so no table promotion");
        assert!(!local_web_features(&lean).iter().any(|f| f == "hot-reload"));
        assert!(local_web_features(&lean).iter().any(|f| f == "robot"), "the suite still drives it");
        assert_eq!(lean.debuginfo_setting().unwrap(), build_web::DebugInfo::None);
        assert!(build_web::strips_name_section(false, hot_patch_armed(&lean), lean.debuginfo_setting().unwrap()));
    }

    /// A project's configured `debuginfo` does not reach a lean build, and
    /// an explicit `--debuginfo` beside `--lean` is refused rather than
    /// silently ignored.
    #[test]
    fn lean_overrides_configured_debuginfo_and_refuses_the_flag() {
        let mut args = parse_dev(&["x", "dev", "--local", "--lean"]);
        apply_project_config(&mut args, &config("debuginfo = \"full\"")).unwrap();
        assert_eq!(args.debuginfo_setting().unwrap(), build_web::DebugInfo::None);

        use clap::Parser;
        #[derive(Parser)]
        struct Both {
            #[command(flatten)]
            args: Args,
        }
        assert!(Both::try_parse_from(["x", "--lean", "--debuginfo", "full"]).is_err());
    }

    /// Patching the running server is experimental: a plain session
    /// rebuilds and respawns it on every server save, and only
    /// `--experimental-build` or `--experimental-server-patch` (with a
    /// server this session builds) arms it.
    #[test]
    fn the_server_is_patched_in_place_only_when_a_flag_arms_it() {
        assert!(!server_hot_wanted(&parse_dev(&["idealyst", "dev", "--web", "--local"])));
        assert!(server_hot_wanted(&parse_dev(&["idealyst", "dev", "--web", "--local", "--experimental-build"])));
        assert!(
            server_hot_wanted(&parse_dev(&["idealyst", "dev", "--web", "--experimental-build"])),
            "the server tier does not need --local"
        );
        assert!(!server_hot_wanted(&parse_dev(&["idealyst", "dev", "--web", "--experimental-build", "--no-build"])));
        assert!(server_hot_wanted(&parse_dev(&["idealyst", "dev", "--web", "--experimental-server-patch"])));
        assert!(!server_hot_wanted(&parse_dev(&["idealyst", "dev", "--web", "--experimental-server-patch", "--no-build"])));
        assert!(!server_hot_wanted(&parse_dev(&["idealyst", "dev", "--web", "--local", "--experimental-web-additive"])));
    }

    /// CrewForge A3: asking for server patching also armed additive web
    /// patches, a net loss for adding components. Each half has its own
    /// switch, and `--experimental-build` still arms both.
    #[test]
    fn regression_server_patching_does_not_arm_additive_web_patches() {
        let additive = |flags: &[&str]| {
            let mut argv = vec!["idealyst", "dev", "--web", "--local"];
            argv.extend_from_slice(flags);
            web_additive_wanted(&parse_dev(&argv))
        };
        assert!(!additive(&[]));
        assert!(!additive(&["--experimental-server-patch"]));
        assert!(additive(&["--experimental-build"]));
        assert!(additive(&["--experimental-web-additive"]));
        assert!(
            !web_additive_wanted(&parse_dev(&["idealyst", "dev", "--web", "--experimental-web-additive"])),
            "no hot tier without --local"
        );
    }

    /// There is no page running the app's code in runtime-server mode,
    /// so there is nothing for a patch to redirect.
    #[test]
    fn a_non_local_session_never_arms_the_hot_patch_tier() {
        assert!(!hot_patch_armed(&parse_dev(&["idealyst", "dev", "--web"])));
    }

    /// The tier needs BOTH halves compiled in: the `#[component]` split
    /// that gives a jump table something to redirect, and the page-side
    /// applier that redirects it. One framework feature turns on both.
    #[test]
    fn arming_the_tier_asks_for_the_hot_reload_feature() {
        assert!(web_dev_features_with(false, true)
            .iter()
            .any(|f| f == "hot-reload"));
        assert!(!web_dev_features_with(false, false)
            .iter()
            .any(|f| f == "hot-reload"));
    }

    /// A full-stack page is served by the APP's own server. It tries
    /// the stream same-origin first (a server on the framework's router
    /// proxies it — the only origin a devcontainer forwards), and keeps
    /// the absolute URL on the port the stream listens on as its
    /// fallback: a server that does not proxy answers the relative URL
    /// with a 404 or its index.html, and the page must not sit on that.
    #[test]
    fn regression_the_full_stack_page_tries_its_own_origin_then_the_stream_port() {
        let script = full_stack_reload_script(Some(44321)).expect("a port yields a script");
        let relative = script.find(r#"["/__idealyst/reload","/__idealyst/ack"]"#);
        let absolute = script.find(
            r#"["http://127.0.0.1:44321/__idealyst/reload","http://127.0.0.1:44321/__idealyst/ack"]"#,
        );
        assert!(
            matches!((relative, absolute), (Some(r), Some(a)) if r < a),
            "same-origin first, the port second: {script}"
        );
        assert!(script.contains("EventSource"), "{script}");
        // Both channels ride this one stream: a generation bump reloads,
        // a `patch` event applies without reloading.
        assert!(script.contains("__idealyst_overlay_patch"), "{script}");
    }

    /// No port, no script — and no crash. The stream is an enhancement
    /// to the loop, not a precondition for it, so a project that could
    /// not bind one still builds and serves.
    #[test]
    fn no_stream_port_means_no_injected_script() {
        assert!(full_stack_reload_script(None).is_none());
    }

    /// The staged `index.html` is where it has to land: a full-stack
    /// project's own server hands that file out, and `dev-http` never
    /// runs as a file server for it, so there is no serve-time
    /// injection to hook.
    #[test]
    fn the_full_stack_bundle_carries_the_script_into_the_staged_html() {
        let args = parse_dev(&["idealyst", "dev", "--web", "--local"]);
        let opts = full_stack_bundle_options(
            &args,
            &test_source(),
            PathBuf::from("/tmp/dist/web"),
            None,
            Some(44321),
            None,
        )
        .unwrap();
        let script = opts.head_script.expect("a port yields a script");
        assert!(script.contains("\"/__idealyst/reload\""), "{script}");
        assert!(script.contains("http://127.0.0.1:44321/__idealyst/reload"), "{script}");
    }

    /// `idealyst dev --help` told full-stack users `--port` defaulted to
    /// 8080, but a manifest with `server_bin` and no `server_port` binds 3000
    /// (8080 is the CLI's static-file server).
    #[test]
    fn regression_full_stack_default_port_is_3000_not_8080() {
        let (_, manifest) = manifest_with(
            "[package.metadata.idealyst.app]\nserver_bin = \"demo-server\"\n",
        );
        let args = parse_dev(&["idealyst", "dev", "--web"]);
        assert_eq!(dev_server_port(&args, &manifest.app), 3000);
        let args = parse_dev(&["idealyst", "dev", "--web", "--port", "9000"]);
        assert_eq!(dev_server_port(&args, &manifest.app), 9000);
    }

    /// The rendered `--help` must state the full-stack default and point
    /// Robot discovery at the registration files the MCP server scans.
    #[test]
    fn regression_dev_help_states_full_stack_port_and_robot_discovery() {
        use clap::CommandFactory;
        #[derive(clap::Parser)]
        struct TestCli {
            #[command(flatten)]
            args: Args,
        }
        let help = TestCli::command().render_long_help().to_string();
        let flat = help.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(!flat.contains("(or 8080) stands"), "{flat}");
        assert!(flat.contains("3000 when the manifest declares a server"), "{flat}");
        assert!(flat.contains("~/.idealyst/apps/"), "{flat}");
        assert!(!flat.contains("for the MCP server to read"), "{flat}");
    }

    /// A project manifest with whatever `[package.metadata.idealyst.app]`
    /// body the test needs, parsed through the real `parse_manifest`.
    fn manifest_with(metadata: &str) -> (tempfile::TempDir, build_ios::Manifest) {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(
            tmp.path().join("Cargo.toml"),
            format!("[package]\nname = \"demo-app\"\nversion = \"0.0.0\"\n{metadata}"),
        )
        .unwrap();
        let manifest = parse_manifest(tmp.path()).unwrap();
        (tmp, manifest)
    }

    /// `--port` must be `None` when unset — NOT clap-defaulted to 8080.
    ///
    /// This is the mechanism the fix rests on: with a `default_value_t`
    /// the full-stack path cannot tell "the user asked for 9000" from
    /// "nobody said anything," so it can't safely override
    /// `[app].server_port` and ended up ignoring the flag entirely.
    #[test]
    fn dev_port_flag_is_unset_by_default() {
        assert_eq!(parse_dev(&["idealyst", "dev", "--web"]).port, None);
        assert_eq!(
            parse_dev(&["idealyst", "dev", "--web", "--port", "9123"]).port,
            Some(9123),
        );
    }

    /// With no `--port`, a full-stack project keeps binding the port its
    /// manifest declares. The override must not move existing sessions.
    #[test]
    fn regression_dev_toml_web_settings_apply_and_cli_flags_override_them() {
        let (_, manifest) = manifest_with("");
        let cfg = crate::dev_config::DevConfig {
            port: Some(8050),
            ssr_port: Some(8051),
            static_port: Some(8052),
            host: Some("127.0.0.1".into()),
            ..Default::default()
        };
        let mut args = parse_dev(&["idealyst", "dev", "--web"]);
        args.apply_listener_config(&cfg, &manifest.app);
        assert_eq!((args.port, args.ssr_port, args.static_port), (Some(8050), Some(8051), Some(8052)));
        assert_eq!(args.web_host(), "127.0.0.1");
        let mut args = parse_dev(&["idealyst", "dev", "--web", "--port", "8060",
            "--ssr-port", "8061", "--static-port", "8062", "--host", "0.0.0.0"]);
        args.apply_listener_config(&cfg, &manifest.app);
        assert_eq!((args.port, args.ssr_port, args.static_port), (Some(8060), Some(8061), Some(8062)));
        assert_eq!(args.web_host(), "0.0.0.0");
    }

    #[cfg(unix)]
    #[test]
    fn regression_full_stack_server_child_receives_host_flag() {
        let mut args = parse_dev(&["idealyst", "dev", "--web", "--host", "127.0.0.2"]);
        let (_, manifest) = manifest_with(
            "[package.metadata.idealyst.app]\nserver_bin = 'server'\nserver_port = 8050\n",
        );
        let cfg = crate::dev_config::DevConfig {
            host: Some("0.0.0.0".into()),
            port: Some(8060),
            ..Default::default()
        };
        args.apply_listener_config(&cfg, &manifest.app);
        let mut child = Command::new("sh");
        child.args(["-c", "printf '%s:%s' \"$HOST\" \"$PORT\""]);
        set_backend_bind_env(&mut child, args.backend_host(), dev_server_port(&args, &manifest.app));
        let output = child.output().unwrap();
        assert!(output.status.success());
        assert_eq!(output.stdout, b"127.0.0.2:8050");
        let mut args = parse_dev(&["idealyst", "dev", "--web"]);
        args.apply_listener_config(&cfg, &manifest.app);
        assert_eq!(args.backend_host(), "0.0.0.0");
    }

    #[test]
    fn full_stack_port_defaults_to_the_manifest_value() {
        let (_tmp, manifest) = manifest_with(
            "[package.metadata.idealyst.app]\nserver_bin = \"server\"\nserver_port = 3000\n",
        );
        let args = parse_dev(&["idealyst", "dev", "--web", "--local"]);
        assert_eq!(dev_server_port(&args, &manifest.app), 3000);
    }

    /// Regression: `idealyst dev --web --local --port <N>` on a project
    /// that runs a client AND an API together used to ignore `--port`
    /// completely. The full-stack path reads
    /// `manifest.app.server_port`, and the only reader of `--port` was
    /// the CLI's static-file server — which a full-stack session never
    /// starts, because the project's own server serves the bundle and
    /// the API same-origin. The session came up on `server_port` (3000
    /// by default) with no diagnostic, on whatever port the user asked
    /// for being silently dropped.
    #[test]
    fn regression_full_stack_dev_honors_port_flag() {
        let (_tmp, manifest) = manifest_with(
            "[package.metadata.idealyst.app]\nserver_bin = \"server\"\nserver_port = 3000\n",
        );
        let args = parse_dev(&["idealyst", "dev", "--web", "--local", "--port", "9123"]);
        assert_eq!(
            dev_server_port(&args, &manifest.app),
            9123,
            "--port must override [app].server_port on a full-stack dev \
             session — that server IS the session's web server",
        );
    }

    /// The override has to reach every advertised copy of the address,
    /// not just the listener. `dev_env_vars` hands native clients
    /// `IDEALYST_SERVER_URL`; if that kept naming the manifest port
    /// while the server bound `--port`, `--port` would trade a
    /// silently-ignored flag for silently-broken API calls from every
    /// native client in the same session.
    #[test]
    fn regression_port_flag_reaches_native_clients_server_url() {
        let (tmp, _manifest) = manifest_with(
            "[package.metadata.idealyst.app]\nserver_bin = \"server\"\nserver_port = 3000\n",
        );
        let args = parse_dev(&["idealyst", "dev", "--macos", "--local", "--port", "9123"]);
        let env = dev_env_vars(tmp.path(), &args, "demo-app", None, None);
        let url = env
            .iter()
            .find(|(k, _)| k == "IDEALYST_SERVER_URL")
            .map(|(_, v)| v.as_str())
            .expect("full-stack projects advertise IDEALYST_SERVER_URL");
        assert_eq!(url, "http://127.0.0.1:9123");
    }

    /// A server that runs elsewhere is not started, and the apps get its
    /// address: the port's, or the one given.
    #[test]
    fn a_server_elsewhere_is_advertised_and_not_started() {
        use Target::*;
        let (tmp, _manifest) = manifest_with(
            "[package.metadata.idealyst.app]\nserver_bin = \"server\"\nserver_port = 3000\n",
        );
        let url_of = |args: &Args| {
            dev_env_vars(tmp.path(), args, "demo-app", None, None)
                .into_iter()
                .find(|(k, _)| k == "IDEALYST_SERVER_URL")
                .map(|(_, v)| v)
        };
        for (flags, url) in [
            (&["--no-server"][..], "http://127.0.0.1:3000"),
            (&["--no-server", "--port", "3100"], "http://127.0.0.1:3100"),
            (&["--server-url", "http://10.0.0.5:8000/"], "http://10.0.0.5:8000"),
        ] {
            let args = parse_dev(&[&["idealyst", "dev", "--ios", "--local"][..], flags].concat());
            assert_eq!(session_server_owner(true, server_elsewhere(&args), &[Ios]), ServerOwner::None);
            assert_eq!(url_of(&args).as_deref(), Some(url), "{flags:?}");
            assert_eq!(url_of(&args.shallow_clone()).as_deref(), Some(url), "each platform launches from a clone");
            assert!(server_flags_refused(&args, &[Ios]).is_none());
            assert!(server_flags_refused(&args, &[Web, Ios]).is_some(), "the server serves the page");
        }
        let bad = parse_dev(&["idealyst", "dev", "--ios", "--server-url", "localhost:3000"]);
        assert!(server_flags_refused(&bad, &[Ios]).is_some());
        let plain = parse_dev(&["idealyst", "dev", "--web"]);
        assert!(server_flags_refused(&plain, &[Web]).is_none());
    }

    /// Regression (CrewForge, CLI 1.23.0): `dev --ios --local --port 3620`
    /// advertised `IDEALYST_SERVER_URL` but the simulator launch passed only
    /// the relay URL and the test-driver flag, so the app's
    /// `server::dev_base_url()` was `None` and every server call went to
    /// its compiled-in port. Every variable the session advertises must
    /// reach the simulator app as `SIMCTL_CHILD_*` and the Android app's
    /// `io.idealyst.env`, with its loopback port reversed onto the device.
    #[test]
    fn regression_device_apps_get_every_advertised_variable() {
        let (tmp, _manifest) = manifest_with(
            "[package.metadata.idealyst.app]\nserver_bin = \"server\"\nserver_port = 3100\n",
        );
        let args = parse_dev(&["idealyst", "dev", "--ios", "--android", "--local", "--port", "3620"]);
        let relay = |k: &str| (k == "IDEALYST_ROBOT_RELAY_URL").then(|| "ws://127.0.0.1:65345".to_string());
        let env = device_app_env(tmp.path(), &args, relay);
        let advertised = dev_env_vars(tmp.path(), &args, "", None, None);
        assert!(advertised.iter().all(|kv| env.contains(kv)), "{advertised:?} ⊄ {env:?}");

        let sim = run_ios::simctl_launch_env(&env, |_| None);
        for (k, v) in &env {
            assert!(sim.contains(&(format!("SIMCTL_CHILD_{k}"), v.clone())), "{k} missing from {sim:?}");
        }
        assert!(sim.contains(&(
            "SIMCTL_CHILD_IDEALYST_SERVER_URL".to_string(),
            "http://127.0.0.1:3620".to_string()
        )));
        assert!(sim.contains(&(
            "SIMCTL_CHILD_IDEALYST_ROBOT_RELAY_URL".to_string(),
            "ws://127.0.0.1:65345".to_string()
        )));
        assert_eq!(run_android::loopback_reverse_ports(&env), vec![3620, 65345]);
    }

    /// CrewForge: `dev --web --ios --local --port 3610` was reported to
    /// compile the server into `idealyst-dev-server` twice at once (a web
    /// half and an iOS half), failing both builds. One session has ONE
    /// server, whatever its platforms: the web launcher's when the page is
    /// a target, else the session's own — and the native launchers never
    /// build or start one. Pinned two ways: the plan, and the source of
    /// the launchers (the only places that could start a second build).
    #[test]
    fn regression_one_session_builds_one_server_for_every_platform() {
        use Target::*;
        assert_eq!(session_server_owner(true, false, &[Web, Ios]), ServerOwner::WebLauncher);
        assert_eq!(session_server_owner(true, false, &[Ios, Web, Android]), ServerOwner::WebLauncher);
        assert_eq!(session_server_owner(true, false, &[Ios, Android]), ServerOwner::Session);
        assert_eq!(session_server_owner(true, false, &[Ios]), ServerOwner::Session);
        assert_eq!(session_server_owner(false, false, &[Web, Ios]), ServerOwner::None);

        let src = include_str!("dev.rs");
        let body = |name: &str| -> &str {
            let start = src
                .find(&format!("\nfn {name}("))
                .or_else(|| src.find(&format!("\npub fn {name}(")))
                .unwrap_or_else(|| panic!("fn {name}"));
            let rest = &src[start + 1..];
            &rest[..rest.find("\n}\n").expect("fn end")]
        };
        let starters = ["spawn_backend(", "build_server_recorded(", "server_watch_setup(", "spawn_server_build("];
        for launcher in ["launch_ios", "launch_android", "launch_macos", "launch_terminal", "launch_linux", "launch_windows"] {
            let b = body(launcher);
            for s in starters {
                assert!(!b.contains(s), "{launcher} starts a server build ({s}): a second one beside the session's");
            }
        }
        // `run` starts one only on the `Session` branch, the web launcher
        // only for `WebLauncher` — never both.
        let run = body("run");
        assert_eq!(run.matches("build_server_recorded(").count(), 1, "one native-only server build");
        assert!(run.contains("if server_owner == ServerOwner::Session {"), "the native-only build is gated on the plan");
        assert!(!run.contains("server_watch_setup("), "the watched build is the web launcher's");
    }

    /// `idealyst test --workers 3 --env A=1`, then the same with
    /// `--env B=1` and no source change, stopped before any test: the
    /// server served the first launch's staged `index.html` and the worker
    /// copier found no `B` in it. A page staged under another environment
    /// is removed at launch; one staged under this one is kept.
    #[test]
    fn regression_a_staged_index_of_another_app_env_is_not_served() {
        let env = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
            super::super::test::workers::page_env_html(true, &pairs)
        };
        let page = |scripts: &str| format!("<html><head>{scripts}</head><body></body></html>");
        let (a, b) = (env(&[("A", "1")]), env(&[("B", "1")]));
        assert!(!staged_page_env_differs(&page(&a), &a));
        assert!(staged_page_env_differs(&page(&a), &b), "another --env");
        assert!(staged_page_env_differs(&page(&a), ""), "an environment this launch does not set");
        assert!(staged_page_env_differs(&page(""), &a), "none where this launch sets one");
        assert!(!staged_page_env_differs(&page(""), ""));

        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.html");
        std::fs::write(&index, page(&a)).unwrap();
        drop_staged_index_of_another_page_env(dir.path(), &a);
        assert!(index.is_file(), "this launch's own page stays");
        drop_staged_index_of_another_page_env(dir.path(), &b);
        assert!(!index.is_file(), "another launch's page is not served");
    }

    /// `idealyst test --env K=V` set K on the dev process, but only
    /// `IDEALYST_TEST_DRIVER` reached a simulator, emulator or browser app.
    /// `--app-env` names what the app gets, on every platform: it is part
    /// of what the session advertises (`dev_env_vars`), so it rides the
    /// same delivery as `IDEALYST_SERVER_URL`, and the page gets it as
    /// `window.IDEALYST_APP_ENV`.
    #[test]
    fn app_env_reaches_the_app_on_every_platform() {
        let get = |k: &str| (k == "FROM_ENV").then(|| "inherited".to_string());
        let specs: Vec<String> = ["A=1", "B=x=y", "FROM_ENV", "UNSET", "A=2", "=bad"].map(String::from).to_vec();
        assert_eq!(
            app_env(&specs, get),
            vec![
                ("B".to_string(), "x=y".to_string()),
                ("FROM_ENV".to_string(), "inherited".to_string()),
                ("A".to_string(), "2".to_string()),
            ]
        );

        let (tmp, _m) = manifest_with("[package.metadata.idealyst.app]\n");
        let args = parse_dev(&[
            "idealyst", "dev", "--ios", "--android", "--local", "--app-env", "API_KEY=k1", "--app-env", "MODE=e2e",
            "--emulator", "Test_AVD",
        ]);
        assert_eq!(args.emulator.as_deref(), Some("Test_AVD"));
        assert_eq!(args.shallow_clone().emulator.as_deref(), Some("Test_AVD"), "the Android worker sees it");
        assert_eq!(args.shallow_clone().app_env, args.app_env);
        let env = device_app_env(tmp.path(), &args, |_| None);
        let sim = run_ios::simctl_launch_env(&env, |_| None);
        assert!(sim.contains(&("SIMCTL_CHILD_API_KEY".to_string(), "k1".to_string())), "{sim:?}");
        assert!(sim.contains(&("SIMCTL_CHILD_MODE".to_string(), "e2e".to_string())), "{sim:?}");
        // Desktop apps and the sidecar take `dev_env_vars` as their env.
        let desktop = dev_env_vars(tmp.path(), &args, "", None, None);
        assert!(desktop.contains(&("API_KEY".to_string(), "k1".to_string())));
        let page = page_env_scripts(&args);
        assert!(page.contains(r#"window.IDEALYST_APP_ENV={"API_KEY":"k1","MODE":"e2e"}"#), "{page}");
    }

    /// `--isolated` refuses only the shape whose staging is shared by
    /// construction: `--web` on a project with no server.
    #[test]
    fn isolation_is_refused_only_for_the_static_web_shape() {
        let (_t, full_stack) = manifest_with("[package.metadata.idealyst.app]\nserver_bin = \"server\"\n");
        let (_t2, static_app) = manifest_with("[package.metadata.idealyst.app]\n");
        let isolated = parse_dev(&["idealyst", "dev", "--web", "--isolated", "test"]);
        let plain = parse_dev(&["idealyst", "dev", "--web"]);
        assert!(isolation_refused(&isolated, &static_app, &[Target::Web]).is_some());
        assert!(isolation_refused(&isolated, &static_app, &[Target::Ios]).is_none());
        assert!(isolation_refused(&isolated, &full_stack, &[Target::Web, Target::Ios]).is_none());
        assert!(isolation_refused(&plain, &static_app, &[Target::Web]).is_none());
        assert_eq!(isolated.isolated.as_deref(), Some("test"));
        assert_eq!(isolated.shallow_clone().isolated.as_deref(), Some("test"), "workers see the key");
    }

    /// A project with no server declared has no manifest port to fall
    /// back to, so the CLI's own static-file server owns the default.
    #[test]
    fn static_dev_server_falls_back_to_the_builtin_default() {
        let args = parse_dev(&["idealyst", "dev", "--web", "--local"]);
        assert_eq!(args.port.unwrap_or(DEFAULT_WEB_PORT), DEFAULT_WEB_PORT);
        let args = parse_dev(&["idealyst", "dev", "--web", "--local", "--port", "9123"]);
        assert_eq!(args.port.unwrap_or(DEFAULT_WEB_PORT), 9123);
    }

    /// Regression guard for a silent 404: a full-stack example's server
    /// bin serving a directory the CLI does not stage into.
    ///
    /// `idealyst dev --web` stages the bundle at
    /// [`dev_web_bundle_dir`] and exports that path as `WEB_DIST`. When
    /// staging first moved off the older `<project>/pkg`, only ONE of
    /// the six in-tree full-stack examples was updated — the other five
    /// kept serving `<crate>/pkg`, so every `idealyst dev --web` session
    /// on them answered `/` with a 404 while reporting a successful build
    /// on every save. Nothing failed; the page was just never there.
    ///
    /// The fix was to resolve `WEB_DIST` first and fall back to the baked
    /// `dist/web` (for a plain `cargo run`), so the bin follows the CLI
    /// instead of duplicating a guess about it. This pins that: a server
    /// bin must not reconstruct the bundle path from the crate root, and
    /// must consult `WEB_DIST`. It is also what lets the staging dir move
    /// out of `dist/web` (see [`dev_web_bundle_dir`]) without touching a
    /// single server.
    ///
    /// Source-level rather than behavioural because the alternative is
    /// booting six servers and issuing HTTP requests; this catches the
    /// drift at the point it is introduced. Skips silently when the
    /// workspace layout isn't reachable (packaged crate, vendored build).
    /// The CLI restates `server::dev_stream`'s probe path and header (it
    /// does not link the server crate); a drift would silently read every
    /// proxying server as one that does not proxy.
    #[test]
    fn a_server_record_round_trips() {
        let text = format_server_record(4821, "Tue Nov 10 14:19:02 2026");
        assert_eq!(parse_server_record(&text), Some((4821, "Tue Nov 10 14:19:02 2026")));
        assert_eq!(parse_server_record("4821\n"), None);
        assert_eq!(parse_server_record("not a pid\nTue"), None);
    }

    /// A free loopback port, for a reap that has no listener to wait on.
    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    /// Regression: a dev session SIGKILLed by the OOM killer left its
    /// server running, re-parented to init, holding the app's port; the
    /// next session could not start its own. The next session now takes
    /// down the server the dead one recorded.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn regression_next_session_stops_the_server_a_killed_session_left() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("server.log");
        let mut leftover = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        write_server_record(&server_record_path(&log), leftover.id());
        assert!(server_record_path(&log).is_file(), "the server was recorded");

        assert_eq!(reap_leftover_server(&server_record_path(&log), free_port()), Some(leftover.id()));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut gone = false;
        while std::time::Instant::now() < deadline {
            if leftover.try_wait().unwrap().is_some() {
                gone = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if !gone {
            let _ = leftover.kill();
        }
        assert!(gone, "the leftover server is still running");
        assert!(!server_record_path(&log).exists(), "the record is consumed");
    }

    /// A recorded pid now naming some other process (pid reuse) is left
    /// alone: the start time does not match.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_reused_pid_is_not_killed() {
        let dir = tempfile::tempdir().unwrap();
        let record = server_record_path(&dir.path().join("server.log"));
        let mut other = std::process::Command::new("sleep").arg("30").spawn().unwrap();
        std::fs::write(&record, format_server_record(other.id(), "Thu Jan  1 00:00:00 1970")).unwrap();

        assert_eq!(reap_leftover_server(&record, free_port()), None);
        std::thread::sleep(std::time::Duration::from_millis(200));
        let alive = other.try_wait().unwrap().is_none();
        let _ = other.kill();
        let _ = other.wait();
        assert!(alive, "an unrelated process with the recorded pid was killed");
    }

    #[test]
    fn the_probe_matches_the_server_crates_route() {
        let Some(root) = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|a| a.join("crates/api/server/src/dev_stream.rs").is_file())
        else {
            return;
        };
        let src = std::fs::read_to_string(root.join("crates/api/server/src/dev_stream.rs")).unwrap();
        assert!(src.contains(&format!("pub const PROBE_PATH: &str = \"{DEV_STREAM_PROBE_PATH}\";")));
        assert!(src.contains(&format!("pub const HEADER: &str = \"{DEV_STREAM_HEADER}\";")));
        assert!(src.contains(&format!("pub const RELAY_ENV: &str = \"{DEV_RELAY_ENV}\";")));
        let parent = std::fs::read_to_string(root.join("crates/api/server/src/dev_parent.rs")).unwrap();
        assert!(parent.contains(&format!("pub const ENV: &str = \"{DEV_PARENT_ENV}\";")));
        assert!(stream_probe_answered(
            "HTTP/1.1 204 No Content\r\nx-idealyst-dev-stream: 1\r\ndate: now\r\n"
        ));
        // A catch-all's index.html, or a 204 from something else, is not it.
        assert!(!stream_probe_answered("HTTP/1.1 200 OK\r\ncontent-type: text/html\r\n"));
        assert!(!stream_probe_answered("HTTP/1.1 204 No Content\r\n"));
        assert!(!stream_probe_answered(""));
    }

    /// The static server splices `/__idealyst/relay` to the relay the
    /// session exported; anything that is not `ws://ip:port` means no splice.
    #[test]
    fn the_relay_url_names_the_relays_socket() {
        assert_eq!(
            relay_socket_addr(Some("ws://127.0.0.1:35109")),
            Some("127.0.0.1:35109".parse().unwrap())
        );
        assert_eq!(relay_socket_addr(Some("ws://127.0.0.1:35109/")), Some("127.0.0.1:35109".parse().unwrap()));
        assert_eq!(relay_socket_addr(Some("http://127.0.0.1:35109")), None);
        assert_eq!(relay_socket_addr(None), None);
    }

    /// A server's panic line becomes an error naming its log; request
    /// lines that merely mention a panic do not.
    #[test]
    fn a_server_panic_is_an_error_that_names_the_log() {
        assert_eq!(
            server_panic("thread 'tokio-runtime-worker' panicked at src/routes.rs:12:5:", "/p/server.log")
                .as_deref(),
            Some("thread 'tokio-runtime-worker' panicked at src/routes.rs:12:5 — its output is in /p/server.log")
        );
        assert_eq!(server_panic("GET /docs/why-it-panicked at-scale 200", "/l"), None);
        assert_eq!(server_panic("listening on http://127.0.0.1:3100", "/l"), None);
    }

    /// Only cargo's own lines count — the first `Compiling` before
    /// `Running`, once; the server's output after `Running` never does.
    #[test]
    fn cargo_run_watch_reads_cargos_lines_only() {
        let mut fresh = CargoRunWatch::default();
        assert!(!fresh.compiles("    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.4s"));
        assert!(!fresh.compiles("     Running `/t/debug/crewforge-server`"));
        assert!(!fresh.compiles("   Compiling a log line the server printed"));

        let mut stale = CargoRunWatch::default();
        assert!(stale.compiles("\u{1b}[1m\u{1b}[32m   Compiling\u{1b}[0m quote v1.0.47"), "coloured too");
        assert!(!stale.compiles("   Compiling libc v0.2.189"), "said once");
    }

    /// Regression: in a Docker Desktop devcontainer `cargo run` recompiled
    /// the whole server (5m 52s) right after the watcher's build, and the
    /// panel said only "starting · 216.7s". A `cargo run` stand-in prints
    /// cargo's lines to stderr; its first `Compiling` line becomes one
    /// `server_recompiling` carrying the cause — and none when no build of
    /// ours preceded the run.
    #[test]
    fn regression_cargo_run_compiling_after_our_build_is_reported() {
        struct Collect(Arc<Mutex<Vec<dev_events::DevEvent>>>);
        impl dev_events::Sink for Collect {
            fn emit(&self, envelope: &dev_events::Envelope) {
                if matches!(envelope.event, dev_events::DevEvent::ServerRecompiling { .. }) {
                    self.0.lock().unwrap().push(envelope.event.clone());
                }
            }
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        dev_events::global().subscribe(Box::new(Collect(seen.clone())));
        let log = std::env::temp_dir().join("idealyst-recompile-test-server.log");
        let run = |cause: &str, prebuilt: bool| {
            let script = "printf '   Compiling quote v1.0.47\\n   Compiling libc v0.2.189\\n     Running `x`\\n' >&2";
            let mut child = Command::new("sh")
                .args(["-c", script])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .expect("sh");
            let output = forward_server_output(&mut child, &log, prebuilt.then(|| Some(cause.to_string())));
            child.wait().expect("wait");
            for pump in output.pumps {
                pump.join().expect("pump");
            }
        };
        run("after-our-build", true);
        run("no-build", false);
        let seen = seen.lock().unwrap();
        let ours: Vec<_> = seen
            .iter()
            .filter(|e| {
                matches!(e, dev_events::DevEvent::ServerRecompiling { cause: Some(c), .. }
                    if c == "after-our-build" || c == "no-build")
            })
            .collect();
        assert_eq!(
            ours,
            vec![&dev_events::DevEvent::ServerRecompiling {
                target: dev_events::SERVER_TARGET.into(),
                cause: Some("after-our-build".into()),
            }]
        );
    }

    #[test]
    fn session_port_flags_override_each_dev_toml_port_independently() {
        let cfg = crate::dev_config::DevConfig {
            control_port: Some(8051),
            events_port: Some(8052),
            ..Default::default()
        };
        for (flags, expected) in [
            (&[][..], (Some(8051), Some(8052))),
            (&["--control-port", "8061"][..], (Some(8061), Some(8052))),
            (&["--events-port", "8062"][..], (Some(8051), Some(8062))),
            (&["--control-port", "8061", "--events-port", "8062"][..], (Some(8061), Some(8062))),
        ] {
            let mut command = vec!["idealyst", "dev", "--web"];
            command.extend_from_slice(flags);
            assert_eq!(parse_dev(&command).session_ports(&cfg), expected);
        }
        assert_eq!(parse_dev(&["idealyst", "dev", "--web"]).session_ports(&Default::default()), (None, None));
    }

    /// `--robot-port` pins the relay's bridge; a pinned port binds every
    /// interface in a container (the host reaches it through the forward)
    /// and only loopback outside one.
    #[test]
    fn the_robot_port_flag_parses_and_binds_by_where_the_session_runs() {
        assert_eq!(parse_dev(&["idealyst", "dev", "--web", "--robot-port", "4778"]).robot_port, Some(4778));
        assert_eq!(parse_dev(&["idealyst", "dev", "--web"]).robot_port, None);
        assert!(robot_bind_host(true).is_unspecified());
        assert!(robot_bind_host(false).is_loopback());
        assert_eq!(robot_registration_path(Path::new("/p")), Path::new("/p/.idealyst/robot.json"));
    }

    /// Regression: a full-stack server that died on `Address already in
    /// use` was reported as "exited with 1 — its output is in …" — the
    /// cause one log file away. The cause is read from the end of its
    /// output, past `cargo run`'s own closing line, which is the most
    /// error-looking line there and says nothing.
    #[test]
    fn regression_the_servers_exit_cause_is_read_from_its_output() {
        let addr_in_use = [
            "   Compiling crewforge-server v0.1.0",
            "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 41.20s",
            "     Running `target/debug/crewforge-server`",
            "crewforge-server starting on 0.0.0.0:3100",
            "Error: Os { code: 48, kind: AddrInUse, message: \"Address already in use\" }",
            "error: process didn't exit successfully: `target/debug/crewforge-server` (exit status: 1)",
        ];
        assert_eq!(
            exit_cause(addr_in_use.into_iter()).as_deref(),
            Some("Error: Os { code: 48, kind: AddrInUse, message: \"Address already in use\" }")
        );
        // A panic: its line and its message, not the backtrace note.
        let panic = [
            "thread 'main' panicked at src/main.rs:9:5:",
            "called `Result::unwrap()` on an `Err` value: Os { code: 48, kind: AddrInUse }",
            "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace",
            "error: process didn't exit successfully: `target/debug/app` (exit status: 101)",
        ];
        assert_eq!(
            exit_cause(panic.into_iter()).as_deref(),
            Some("thread 'main' panicked at src/main.rs:9:5: called `Result::unwrap()` on an `Err` value: Os { code: 48, kind: AddrInUse }")
        );
        // Nothing error-like: its last words.
        assert_eq!(exit_cause(["listening", "shutting down"].into_iter()).as_deref(), Some("shutting down"));
        assert_eq!(exit_cause(std::iter::empty()), None);
    }

    /// Regression: Ctrl-C ends the session through `process::exit`, so the
    /// relay's `Drop` never ran and its `<project>/.idealyst/robot.json`
    /// outlived the session. The handler removes the listed files.
    #[test]
    fn regression_files_listed_for_exit_are_removed() {
        let dir = std::env::temp_dir().join(format!("dev-exit-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("robot.json");
        std::fs::write(&file, "{}").unwrap();
        remove_on_exit(vec![file.clone()]);
        remove_exit_files();
        assert!(!file.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The process `lsof` names as holding a port.
    #[test]
    fn the_port_holder_is_read_from_lsof() {
        assert_eq!(lsof_holder("p4821\ncnode\nf23\n").as_deref(), Some("pid 4821 (node)"));
        assert_eq!(lsof_holder("p4821\n").as_deref(), Some("pid 4821"));
        assert_eq!(lsof_holder("p1\ncfirst\np2\ncsecond\n").as_deref(), Some("pid 1 (first)"));
        assert_eq!(lsof_holder(""), None);
    }

    /// REGRESSION #3410: a test session whose server port another idealyst
    /// process held logged `[server] not started` and kept running with no
    /// server, and the run never started its tests. Under `idealyst test`
    /// the held port ends the session with the holder named; a developer's
    /// session keeps running for the next good build.
    #[test]
    fn regression_3410_a_held_server_port_ends_a_test_session() {
        let err = port_in_use_under_test(44953, Some("pid 439286 (idealyst)"), true).unwrap_err();
        assert_eq!(err.to_string(), "the server's port 44953 is already in use by pid 439286 (idealyst)");
        assert!(port_in_use_under_test(44953, None, true).is_err());
        assert!(port_in_use_under_test(44953, Some("pid 1 (x)"), false).is_ok());
    }

    /// Regression: a stale process on the server's port answered the
    /// readiness probe in our server's place — the row said "running" —
    /// and ours died on the bind. The port is checked before the server
    /// is started; a listener that goes away within the grace (a restart's
    /// old server) does not count.
    #[test]
    fn regression_a_taken_server_port_is_seen_before_the_server_starts() {
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        assert!(!wait_port_free("127.0.0.1", port, std::time::Duration::from_millis(300)), "a held port is taken");
        let releasing = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(held);
        });
        assert!(wait_port_free("127.0.0.1", port, std::time::Duration::from_secs(3)), "one that frees within the grace is not");
        releasing.join().unwrap();
    }

    /// The server starts before the bundle is done only with a bundle to
    /// serve: on a first run it would come up API-only and stay that way.
    #[test]
    fn the_server_starts_early_only_with_a_bundle_to_serve() {
        assert!(start_before_bundle(true, false, true), "an earlier session's bundle is staged");
        assert!(start_before_bundle(true, true, false), "the bundle is done");
        assert!(!start_before_bundle(true, false, false), "first run: wait for the bundle");
        assert!(!start_before_bundle(false, true, true), "its build failed");
    }

    /// CrewForge: a first web build that failed left the server API-only for
    /// the session, with `/` a 404 after the fix landed.
    #[test]
    fn regression_only_a_server_that_found_no_bundle_restarts_for_the_first_good_one() {
        assert!(restart_for_first_bundle(true, false, true, true), "API-only, and the bundle is here");
        assert!(!restart_for_first_bundle(true, true, true, true), "it already serves one: later bundles are files");
        assert!(!restart_for_first_bundle(true, false, false, true), "still being staged, or a --no-build session");
        assert!(!restart_for_first_bundle(true, false, true, false), "nothing to find yet");
        assert!(!restart_for_first_bundle(false, false, true, true), "no server to restart");
    }

    /// The bundle and the server build at once unless they would share a
    /// cargo target dir (whose lock would serialize them anyway).
    #[test]
    fn the_builds_run_together_unless_they_share_a_target_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let web = tmp.path().join("target/idealyst-web-0123abcd");
        let server = tmp.path().join("target/idealyst-dev-server");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::create_dir_all(&server).unwrap();
        assert!(!builds_contend(&web, &server));
        assert!(builds_contend(&web, &tmp.path().join("target/./idealyst-web-0123abcd")));
        // `--shared-target`: the workspace's own target/, still not the
        // bundle's keyed dir.
        assert!(!builds_contend(&web, &tmp.path().join("target")));
    }

    /// A full-stack session's server is named after its binary, or the
    /// package its manifest declares.
    #[test]
    fn the_server_row_is_named_after_the_server() {
        let (_tmp, m) = manifest_with(
            "[package.metadata.idealyst.app]\nname = \"Demo\"\nbundle_id = \"x.y\"\nversion = \"0.0.0\"\nserver_bin = \"demo-server\"\n",
        );
        assert_eq!(server_display_name(Path::new("/nowhere"), &m), "demo-server");
        let (tmp, m) = manifest_with(
            "[package.metadata.idealyst.app]\nname = \"Demo\"\nbundle_id = \"x.y\"\nversion = \"0.0.0\"\nserver_manifest = \"srv/Cargo.toml\"\n",
        );
        std::fs::create_dir_all(tmp.path().join("srv")).unwrap();
        std::fs::write(tmp.path().join("srv/Cargo.toml"), "[package]\nname = \"api-server\"\n").unwrap();
        assert_eq!(server_display_name(tmp.path(), &m), "api-server");
        assert_eq!(
            server_log_path(tmp.path(), &m),
            tmp.path().join("target/idealyst/demo-app/server.log")
        );
    }

    #[test]
    fn full_stack_example_servers_serve_where_the_cli_stages() {
        let Some(root) = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .find(|a| a.join("crates").is_dir() && a.join("examples").is_dir())
        else {
            return;
        };
        // Every in-tree crate that declares a `server_bin` and therefore
        // gets routed through `launch_web_with_backend`.
        let bins = [
            "examples/login-demo/src/bin/server.rs",
            "crates/api/server/examples/server-fn-demo/src/bin/server.rs",
            "crates/sdk/client/sync/examples/todo-sync-demo/src/bin/server.rs",
            "crates/sdk/client/graphql/examples/graphql-demo/src/bin/server.rs",
            "crates/sdk/server/jobs/examples/jobs-demo/src/bin/server.rs",
            "crates/sdk/server/pubsub/examples/pubsub-demo/src/bin/server.rs",
        ];
        let mut checked = 0;
        for rel in bins {
            let path = root.join(rel);
            let Ok(src) = std::fs::read_to_string(&path) else {
                // The example was renamed or removed — not this test's
                // business, and failing here would just be noise.
                continue;
            };
            checked += 1;
            assert!(
                src.contains("WEB_DIST"),
                "{rel} must resolve WEB_DIST (the CLI exports it) rather than \
                 hardcoding where the bundle lives",
            );
            assert!(
                !src.contains(r#"project_dir.join("pkg")"#),
                "{rel} serves <crate>/pkg — the pre-dist/web layout the CLI \
                 stopped staging into. `/` will 404 on every dev session.",
            );
        }
        assert!(checked > 0, "no full-stack example servers found to check");
    }

    /// Regression guard for the bug that made every full-stack dev
    /// session unusable: a bundle-only rebuild used to kill the server
    /// child and respawn it through `cargo run`, so the port was CLOSED
    /// for the whole recompile — minutes, whenever a framework crate was
    /// dirty — even though nothing the server does had changed.
    ///
    /// Both shapes serve the staging dir through a runtime `ServeDir`,
    /// so a restaged bundle needs no restart at all. This pins that:
    /// bundle movement alone must never restart the server.
    #[test]
    fn regression_bundle_rebuild_alone_never_restarts_server() {
        let action = dev_action(true, false);
        assert_eq!(action, DevAction::RefreshBrowser);
        assert!(
            !action.restart_server(),
            "a bundle-only rebuild must leave the server process alone — \
             restarting it takes the port down for a compile and republishes \
             files the running server already serves",
        );
        assert!(action.refresh_browser());
    }

    /// The server's `cargo build` spawns at the lowered priority, so a
    /// web build or hot patch started by the same save keeps its cores.
    /// The probe swaps cargo for `sh -c 'exec sleep 30'`: the arguments
    /// [`prepare_server_build`] appends become the script's positional
    /// parameters, and the child's niceness is the build's.
    #[cfg(unix)]
    /// Regression (LumiTask #275): with the server patch tier on, a save
    /// made while the server was down went to the patch step, which found
    /// it the same as the last build ("unchanged") and applied nothing —
    /// so no build ran, and nothing started the server again.
    #[test]
    fn regression_a_save_while_the_server_is_down_is_built_not_patched() {
        let patched = std::cell::Cell::new(false);
        let decision = patch_or_build(true, || {
            patched.set(true);
            dev_reload::Patched::Applied
        });
        assert!(matches!(decision, dev_reload::Patched::Rebuild));
        assert!(!patched.get(), "a server that is down is never patched");
        assert!(matches!(patch_or_build(false, || dev_reload::Patched::Applied), dev_reload::Patched::Applied));
    }

    /// Regression (LumiTask #87): the server's `cargo run` compiled the
    /// tree again after the session's build. It refuses to, except on the
    /// start right after a refusal (a filesystem that rounds file times
    /// makes cargo find every build stale) and when the session did not
    /// build the server (`--no-build`, where `cargo run` is the build).
    #[test]
    fn regression_the_servers_cargo_run_compiles_only_after_a_refusal() {
        assert!(refuse_compile(true, 0));
        assert!(!refuse_compile(true, 1), "the start after a refusal may compile");
        assert!(!refuse_compile(false, 0), "--no-build: cargo run builds it");
        assert!(cmd_refused_line(&format!("\u{1b}[0m{} `server_kit`", super::super::rustc_refuse::REFUSED)));
        assert!(!cmd_refused_line("error: could not compile `server_kit` (lib)"));
    }

    #[test]
    fn server_build_spawns_at_lowered_priority() {
        use crate::build_priority::test_support::{niceness_of, spawned_niceness};
        let own = niceness_of(std::process::id());
        let args = vec!["--bin".to_string(), "srv".to_string()];
        let probe = |priority| {
            let mut cmd = Command::new("sh");
            cmd.args(["-c", "exec sleep 30"]);
            prepare_server_build(&mut cmd, &args, Path::new("/tmp/t"), priority);
            spawned_niceness(cmd)
        };
        assert_eq!(probe(BuildPriority::server_build_from(None)), (own + 10).min(19));
        // `IDEALYST_SERVER_BUILD_NICE=0`: the session's own priority.
        assert_eq!(probe(BuildPriority::server_build_from(Some("0"))), own);
    }

    #[test]
    fn server_build_args_follow_the_verb() {
        let mut cmd = Command::new("cargo");
        let args = vec!["--bin".to_string(), "srv".to_string()];
        prepare_server_build(&mut cmd, &args, Path::new("/t"), BuildPriority::Normal);
        let got: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(got, ["build", "--bin", "srv", "--target-dir", "/t"]);
    }

    /// The other half of the contract: a server rebuild DOES restart.
    /// The watcher has already built successfully at this point (and only
    /// bumps when the binary relinked), so the downtime is a rebind.
    #[test]
    fn server_rebuild_restarts_the_child() {
        let action = dev_action(false, true);
        assert_eq!(action, DevAction::RestartServer);
        assert!(action.restart_server());
        assert!(
            !action.refresh_browser(),
            "no bundle was restaged, so there is nothing new for the browser",
        );
    }

    /// One save touching a crate the bundle and the server share moves
    /// both signals. Both halves must land — the client decode is strict,
    /// so a new-DTO bundle against an old server fails outright.
    #[test]
    fn shared_crate_edit_moves_both_halves() {
        let action = dev_action(true, true);
        assert_eq!(action, DevAction::RestartServerAndRefresh);
        assert!(action.restart_server());
        assert!(action.refresh_browser());
    }

    /// The keepalive tick wakes the loop every 500ms with nothing moved;
    /// it must fall through to the liveness check, not churn the child.
    #[test]
    fn idle_tick_does_nothing() {
        let action = dev_action(false, false);
        assert_eq!(action, DevAction::Idle);
        assert!(!action.restart_server());
        assert!(!action.refresh_browser());
    }

    /// The dev server must never build into the workspace's `target/`:
    /// cargo locks a build directory exclusively, so sharing it lets any
    /// concurrent `cargo check` in the tree block the server's rebuild
    /// (and vice versa) — the multi-agent starvation case.
    #[test]
    fn server_target_dir_is_isolated_from_the_workspace_target() {
        // A path with no framework workspace above it exercises the
        // fallback arm; both arms must land somewhere that is NOT the
        // plain `target/` cargo locks for everything else in the tree.
        let dir = Path::new("/nonexistent-project-root/apps/demo");
        let target = server_target_dir(dir, false);
        assert!(
            target.ends_with("idealyst-dev-server"),
            "got {}",
            target.display(),
        );
        assert_ne!(
            target,
            dir.join("target"),
            "the dev server must not share the workspace build lock",
        );
    }

    /// #3381: `--optimized` builds the server with dependencies at
    /// `opt-level = 3`, the workspace's crates at its level and line
    /// tables, the same overrides on the build and the run, in a dir of
    /// its own beside the dev server's, never in it or in `target/`.
    #[test]
    fn an_optimized_server_builds_with_its_profile_in_a_dir_of_its_own() {
        assert!(server_profile_config(None).is_empty(), "the dev server is built as it always was");
        let config = server_profile_config(Some(1));
        for setting in [
            "profile.dev.package.\"*\".opt-level=3",
            "profile.dev.opt-level=1",
            "profile.dev.debug=\"line-tables-only\"",
        ] {
            assert!(config.iter().any(|c| c == setting), "{setting}: {config:?}");
        }
        assert!(!config.iter().any(|c| c.contains("debug-assertions") || c.contains("overflow-checks")));

        let dir = Path::new("/nonexistent-project-root/apps/demo");
        let plain = server_target_dir_at(dir, false, None);
        let opt = server_target_dir_at(dir, false, Some(1));
        assert!(opt.ends_with("idealyst-dev-server-opt1"), "{}", opt.display());
        assert_eq!(opt.parent(), plain.parent(), "beside the dev server's");
        assert_ne!(server_target_dir_at(dir, false, Some(2)), opt, "a dir per level");
        assert!(server_target_dir_at(dir, true, Some(1)).ends_with("idealyst-dev-server-opt1"), "shared too");
    }

    /// `idealyst dev --optimized`: level 1 bare, `=N` for another, 0–3, and
    /// the web build's posture follows it over `--dev-opt`'s default.
    #[test]
    fn the_optimized_flag_takes_an_optional_level() {
        assert_eq!(parse_dev(&["idealyst", "dev", "--web"]).optimized, None);
        let bare = parse_dev(&["idealyst", "dev", "--web", "--optimized", "."]);
        assert_eq!((bare.optimized, bare.dir.as_path()), (Some(1), Path::new(".")), "the dir is not its value");
        assert_eq!(bare.dev_opt_setting().unwrap(), build_web::DevOpt::App(1));
        assert_eq!(parse_dev(&["idealyst", "dev", "--web", "--optimized=3"]).optimized, Some(3));
    }

    /// `--shared-target` is the deliberate opposite: the workspace's own
    /// `target/`, so a box's seed build, dev server and `cargo test`
    /// hold one copy of every dependency. "Workspace" means the CARGO
    /// workspace the app sits in — for a member crate that is the root's
    /// `target/`, never the member's own.
    #[test]
    fn shared_target_is_the_cargo_workspace_target() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"apps/demo\"]\nresolver = \"2\"\n",
        )
        .unwrap();
        let app = root.join("apps/demo");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::fs::write(app.join("src/lib.rs"), "").unwrap();
        std::fs::write(
            app.join("Cargo.toml"),
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        assert_eq!(server_target_dir(&app, true), root.join("target"));
        // And the isolated default still keeps out of that lock.
        assert_ne!(server_target_dir(&app, false), root.join("target"));
    }

    /// Regression (CrewForge): two apps of one workspace that
    /// declare the same server package each built it into their own
    /// `<app>/target/idealyst-dev-server/` (27 + 22 GB of identical units)
    /// because the dir was rooted at the APP crate's `target/`. Both now
    /// resolve to the workspace's one dir. Registry-sourced apps, as
    /// CrewForge's are.
    #[test]
    fn regression_dev_server_dir_duplicated_per_app() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n",
        )
        .unwrap();
        for app in ["app-main", "app-checkin"] {
            let dir = root.join("crates").join(app);
            std::fs::create_dir_all(dir.join("src")).unwrap();
            std::fs::write(dir.join("src/lib.rs"), "").unwrap();
            std::fs::write(
                dir.join("Cargo.toml"),
                format!(
                    "[package]\nname = \"{app}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                     [dependencies]\nruntime-core = {{ version = \"1\", registry = \"idealyst\" }}\n"
                ),
            )
            .unwrap();
        }
        let main = server_target_dir(&root.join("crates/app-main"), false);
        let checkin = server_target_dir(&root.join("crates/app-checkin"), false);
        assert_eq!(main, checkin, "one server build dir per workspace, not per app");
        // Whatever cargo reports for the workspace (`root/target`, unless
        // the environment sets CARGO_TARGET_DIR) — never an app's own dir.
        let ws_target = crate::framework_source::cargo_workspace_target_dir(root).unwrap();
        assert_eq!(main, ws_target.join(DEV_SERVER_TARGET_DIR));
    }

    /// The old per-app dir is reclaimed once the session builds elsewhere —
    /// but never while a build holds its cargo lock.
    #[test]
    fn legacy_per_app_dev_server_dir_is_removed_unless_locked() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("crates/app-main");
        let legacy = app.join("target").join(DEV_SERVER_TARGET_DIR);
        let profile = legacy.join("debug");
        std::fs::create_dir_all(profile.join("incremental/server-1")).unwrap();
        std::fs::write(profile.join("incremental/server-1/blob"), vec![0u8; 4096]).unwrap();
        let current = tmp.path().join("target").join(DEV_SERVER_TARGET_DIR);

        let lock = std::fs::File::create(profile.join(".cargo-lock")).unwrap();
        lock.lock().unwrap();
        assert_eq!(remove_legacy_dev_server_dir(&app, &current), 0, "a running build keeps it");
        assert!(legacy.is_dir());
        drop(lock);

        // Retried: a sibling test's `fork` can hold the dropped flock for
        // the instant before its child `exec`s (see `target_gc` tests).
        let mut reclaimed = 0;
        for _ in 0..100 {
            reclaimed = remove_legacy_dev_server_dir(&app, &current);
            if reclaimed > 0 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(reclaimed >= 4096, "{reclaimed}");
        assert!(!legacy.exists());
        // When the legacy path IS the current one (no workspace above the
        // app), it is the live build dir and must stay.
        std::fs::create_dir_all(&legacy).unwrap();
        assert_eq!(remove_legacy_dev_server_dir(&app, &legacy), 0);
        assert!(legacy.is_dir());
    }

    /// With nothing for cargo to resolve, `--shared-target` still
    /// returns SOMETHING usable rather than failing the dev session.
    #[test]
    fn shared_target_falls_back_without_a_manifest() {
        let dir = Path::new("/nonexistent-project-root/apps/demo");
        assert_eq!(server_target_dir(dir, true), dir.join("target"));
    }

    /// Regression guard for the "android blank screen" bug: in
    /// runtime-server mode the CLI must keep running while the dev-host
    /// child serves. `wait_for_any_child_exit` is the kernel of that — it
    /// must block until the host process actually ends, NOT return
    /// immediately (the pre-fix behavior, which orphaned the host and
    /// let its watchdog SIGKILL it out from under a freshly-launched
    /// app). A tighter test of the full `dev --android` flow isn't
    /// reachable here (it needs adb + an emulator), so we pin the
    /// helper's contract directly.
    #[test]
    fn wait_for_host_exit_blocks_until_host_process_ends() {
        // Stand-in "host" that exits on its own after a short delay.
        let child = Command::new("sleep")
            .arg("0.4")
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        let children: Arc<Mutex<Vec<Child>>> = Arc::new(Mutex::new(vec![child]));

        let start = Instant::now();
        wait_for_any_child_exit(&children, &[pid], None, None);
        let elapsed = start.elapsed();

        assert!(
            elapsed >= Duration::from_millis(250),
            "must poll until the host exits, not return instantly (returned in {elapsed:?}) — \
             returning early is exactly the bug that orphaned the dev-host",
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "must return promptly once the host exits (took {elapsed:?})",
        );
    }

    /// If the Ctrl-C handler has already drained `children` (the
    /// process is exiting), the host pid is no longer tracked — the
    /// wait must return on the first poll rather than hang forever.
    #[test]
    fn wait_for_host_exit_returns_when_host_not_tracked() {
        let children: Arc<Mutex<Vec<Child>>> = Arc::new(Mutex::new(Vec::new()));
        let start = Instant::now();
        wait_for_any_child_exit(&children, &[999_999], None, None);
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "a missing host pid must return promptly, not hang",
        );
    }

    /// REGRESSION (Timely): a server that could not start (its database is
    /// only reachable inside a container) ended the whole session, and the
    /// robot relay with it, though the app had built and launched. The
    /// session outlives the server and ends with its anchor.
    #[test]
    fn regression_the_session_outlives_its_server() {
        let server = Command::new("sleep").arg("0.1").spawn().expect("spawn sleep");
        let anchor = Command::new("sleep").arg("1.2").spawn().expect("spawn sleep");
        let (server_pid, anchor_pid) = (server.id(), anchor.id());
        let children: Arc<Mutex<Vec<Child>>> = Arc::new(Mutex::new(vec![server, anchor]));
        let start = Instant::now();
        wait_for_any_child_exit(&children, &[anchor_pid], None, Some(server_pid));
        assert!(start.elapsed() >= Duration::from_millis(1000), "ended with the server: {:?}", start.elapsed());
    }

    /// A `--gpu` desktop app restarts on save under a new pid. The session
    /// must follow the new process, not end when the old one is killed,
    /// and still end when the app the user sees exits.
    #[test]
    fn regression_a_restarted_app_did_not_end_the_session() {
        let children: Arc<Mutex<Vec<Child>>> = Arc::new(Mutex::new(Vec::new()));
        let app_pid: Arc<Mutex<Option<u32>>> = Arc::new(Mutex::new(None));
        swap_app_process(&children, &app_pid, || Ok(Command::new("sleep").arg("5").spawn()?)).unwrap();
        let (c, a) = (children.clone(), app_pid.clone());
        let restarter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            swap_app_process(&c, &a, || Ok(Command::new("sleep").arg("1.2").spawn()?)).unwrap();
        });
        let start = Instant::now();
        wait_for_any_child_exit(&children, &[], Some(&app_pid), None);
        restarter.join().unwrap();
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(1400), "ended at the restart, not with the new app: {took:?}");
        assert!(took < Duration::from_secs(4), "outlived the new app: {took:?}");
    }

    /// Regression guard for the dev-bundle-in-production bug: `idealyst
    /// dev` staged (and restaged, on every save) into `<project>/dist/web`
    /// — the very directory `idealyst build --web --release` writes and a
    /// deploy script snapshots. A save landing between the release build
    /// returning and the upload replaced the release bundle with a debug
    /// one; CrewForge shipped an 83 MB debug wasm dialling
    /// `ws://127.0.0.1` that way. The dev bundle must live
    /// under the project's `target/`, where nothing deployable is read
    /// from. Pinning the staging-dir helper directly (the full
    /// `launch_web_with_backend` / `launch_ssr` flows need `cargo` + the
    /// framework toolchain, which isn't reachable in a unit test).
    #[test]
    fn regression_dev_web_never_stages_into_the_build_artifact_dir() {
        let project = Path::new("/tmp/some-project");
        let staged = dev_web_bundle_dir(project);

        assert!(
            staged.starts_with(project.join("target")),
            "the dev bundle is session scratch and belongs under target/, got {}",
            staged.display(),
        );
        assert!(
            !staged.starts_with(project.join("dist")),
            "dist/ is `idealyst build`'s artifact dir — a dev loop writing into \
             it races every deploy script that trusts it: {}",
            staged.display(),
        );
        // The older stale-bundle bug, still pinned: `pkg/` is the
        // `dev_reload` default on `bundle_out_dir: None`, which no
        // server reads.
        assert_ne!(staged, project.join("pkg"));
    }

    /// The dir dev stages into is the dir the server is TOLD to serve —
    /// `full_stack_bundle_options` must pass it through unchanged as
    /// `bundle_out_dir`, since `spawn_backend` exports the same value as
    /// `WEB_DIST`. A helper that staged somewhere and told the server
    /// somewhere else would be the stale-bundle bug with extra steps.
    #[test]
    fn dev_web_stages_where_it_tells_the_server_to_serve() {
        let args = parse_dev(&["idealyst", "dev", "--web", "--local"]);
        let project = Path::new("/tmp/some-project");
        let staged = dev_web_bundle_dir(project);
        let opts =
            full_stack_bundle_options(&args, &test_source(), staged.clone(), None, None, None)
                .unwrap();
        assert_eq!(opts.bundle_out_dir.as_deref(), Some(staged.as_path()));
    }

    /// Regression (CrewForge): every app in a workspace builds
    /// its server into ONE `idealyst-dev-server/`, and nothing ever removed
    /// a superseded unit there — 22–27 GB per copy. Each server build now
    /// records its units under its own name, and the prune keeps the union:
    /// a release that moves one app's server removes ITS old generation,
    /// and never the other app's live one.
    #[test]
    fn regression_dev_server_dir_keeps_every_apps_server_and_drops_superseded() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let target = root.join(DEV_SERVER_TARGET_DIR);
        let write = |p: &Path, s: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        };
        let leaf = |version: &str| {
            write(
                &root.join("leaf/Cargo.toml"),
                &format!("[package]\nname = \"leaf\"\nversion = \"{version}\"\nedition = \"2021\"\n"),
            );
        };
        leaf("0.1.0");
        write(&root.join("leaf/src/lib.rs"), "pub fn v() -> u32 { 1 }\n");
        let app = |name: &str| -> (PathBuf, build_ios::Manifest) {
            let dir = root.join(name);
            write(
                &dir.join("Cargo.toml"),
                &format!(
                    "[workspace]\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                     [dependencies]\nleaf = {{ path = \"../leaf\" }}\n\n[features]\nserver = []\n\n\
                     [[bin]]\nname = \"srv\"\npath = \"src/main.rs\"\n\n\
                     [package.metadata.idealyst.app]\nserver_bin = \"srv\"\n"
                ),
            );
            write(&dir.join("src/main.rs"), "fn main() { println!(\"{}\", leaf::v()); }\n");
            let manifest = build_ios::parse_manifest(&dir).expect("parse manifest");
            (dir, manifest)
        };
        let (a, ma) = app("app-a");
        let (b, mb) = app("app-b");
        let deps = target.join("debug/deps");
        let count = |prefix: &str| {
            std::fs::read_dir(&deps)
                .unwrap()
                .flatten()
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    n.starts_with(prefix) && if prefix.starts_with("lib") { n.ends_with(".rlib") } else { !n.contains('.') }
                })
                .count()
        };
        build_server_recorded(&a, &ma, &target, true).expect("build a");
        build_server_recorded(&b, &mb, &target, true).expect("build b");
        assert_eq!(count("srv-"), 2, "both apps' servers live");

        // A release moves app-a's graph: its old generation goes, app-b's
        // (still on the old leaf) stays.
        leaf("0.2.0");
        build_server_recorded(&a, &ma, &target, true).expect("rebuild a");
        assert_eq!(count("srv-"), 2, "a's old server pruned, b's kept");
        assert_eq!(count("libleaf-"), 2, "b still uses the old leaf");
        build_server_recorded(&b, &mb, &target, true).expect("rebuild b");
        assert_eq!(count("srv-"), 2);
        assert_eq!(count("libleaf-"), 1, "nothing uses the old leaf any more");

        // `--shared-target` never prunes: that dir is the user's own.
        leaf("0.3.0");
        build_server_recorded(&a, &ma, &target, false).expect("unpruned build");
        assert_eq!(count("srv-"), 3, "an unpruned build leaves the old generations");
    }
}
