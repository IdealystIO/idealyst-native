//! The per-process connection the `#[idea_test]` macro drives.
//!
//! All tests in a binary share **one** [`App`] connection, serialized behind a
//! mutex so the default parallel libtest harness can't interleave two tests
//! against the same live app. The connection is established lazily on the first
//! test and cached, as is the reason there is none:
//!
//! - `IDEALYST_ROBOT_BRIDGE=host:port` set (by `idealyst test`, or by hand)
//!   → connect there. This is the one way to name another app.
//! - else find a running app under `~/.idealyst/apps` whose `project_root` is
//!   this suite's own project: this crate's `CARGO_MANIFEST_DIR` (the case
//!   where you ran `idealyst dev` in another terminal) — or, for a suite in
//!   a package of its own, the app its manifest names ([`suite_app_dir`]). An
//!   app an `idealyst test` run launched is never picked: that run drives it
//!   alone ([`discover`]).
//! - else **fail**, naming the project looked for. A suite never drives
//!   whatever else happens to be running, and never reports a pass for a test
//!   it could not run.

use crate::app::App;
use crate::client::{default_apps_dirs, discover, RobotClient};
use std::ffi::OsStr;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// How long to wait for the app to answer a ping once we've found a bridge.
/// `idealyst test` already waited for readiness before launching the tests, so
/// this is mostly a safety margin for the bare-`cargo test` path.
const READY_TIMEOUT: Duration = Duration::from_secs(20);

/// The cached connection decision, made once per test binary.
enum Conn {
    Ready(Mutex<App>),
    /// Why there is no app; every test of the binary fails with it.
    Failed(String),
}

static CONN: OnceLock<Conn> = OnceLock::new();

/// What the macro-generated `#[test]` gets back from [`__acquire`].
pub enum Acquire {
    /// The app is connected; the guard derefs to [`App`] and serializes access.
    Ready(AppGuard),
    /// The test does not apply to the app (another platform) — it should
    /// print a note and return.
    Skip(String),
}

/// A locked handle to the shared [`App`]. Held for the duration of one test.
pub struct AppGuard(MutexGuard<'static, App>);

impl std::ops::Deref for AppGuard {
    type Target = App;
    fn deref(&self) -> &App {
        &self.0
    }
}
/// After a test that passed, the screen it resized or turned is put back
/// and what it held of the app's appearance or situation is released
/// here, and a failure to is that test's failure. After one that panicked
/// both are left for the next [`__acquire`].
impl Drop for AppGuard {
    fn drop(&mut self) {
        let panicking = std::thread::panicking();
        if !panicking {
            self.0.restore_screen();
            self.0.release_held();
        }
        crate::trace::end(if panicking { "failed" } else { "passed" });
    }
}

impl std::ops::DerefMut for AppGuard {
    fn deref_mut(&mut self) -> &mut App {
        &mut self.0
    }
}

/// Acquire the shared app for one test. Called by the `#[idea_test]` expansion;
/// not part of the public authoring surface.
#[doc(hidden)]
pub fn __acquire(test: &str) -> Acquire {
    ready(acquire(test))
}

/// Before a test that runs: the app records the external URLs it opens
/// instead of leaving for them ([`App::opened_urls`]), starting empty.
fn ready(acquired: Acquire) -> Acquire {
    match acquired {
        Acquire::Ready(mut app) => {
            app.capture_opened_urls();
            Acquire::Ready(app)
        }
        skip => skip,
    }
}

fn acquire(_test: &str) -> Acquire {
    match CONN.get_or_init(establish) {
        Conn::Ready(m) => {
            // A panicking test poisons the mutex; recover the inner app so the
            // next test still runs rather than cascading false failures.
            let mut app = m.lock().unwrap_or_else(|p| p.into_inner());
            // From here every call is this test's, the previous test's
            // cleanup below included.
            crate::trace::begin(&trace_name(_test));
            // A test that failed with the screen resized or turned left it
            // that way: its guard can't restore while unwinding (a second
            // panic there aborts the run). Put it back before this test.
            if app.screen_start.is_some() {
                let restored = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.restore_screen()));
                if restored.is_err() {
                    eprintln!("[idea_test] {_test}: the previous test's screen could not be put back (see above)");
                }
            }
            if app.held {
                let released = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| app.release_held()));
                if released.is_err() {
                    eprintln!("[idea_test] {_test}: what the previous test held could not be released (see above)");
                }
            }
            Acquire::Ready(AppGuard(app))
        }
        Conn::Failed(why) => panic!("{_test}: {why}"),
    }
}

/// The name a test is traced under: libtest's name for it (the thread it
/// runs on is named after it: `flows::sign_in`), so two tests named alike
/// in different modules get their own files; the fn name when run off a
/// libtest thread.
fn trace_name(test: &str) -> String {
    match std::thread::current().name() {
        Some(name) if name != "main" => name.to_string(),
        _ => test.to_string(),
    }
}

/// The platform names `#[idea_test(platforms = …)]` takes — the
/// spellings of `idealyst test --<platform>` and of the app's
/// `get_platform`.
pub const PLATFORMS: [&str; 6] = ["web", "ios", "android", "macos", "linux", "windows"];

/// The last path segment `#[idea_test(platforms = …)]` gives a test:
/// `robot_only_` and the platforms, in [`PLATFORMS`] order, joined by
/// `_` — `robot_only_ios_android`. The test's libtest name is
/// `<fn>::robot_only_ios_android`, which is how a runner that only has
/// the test binary's `--list` learns where it runs.
pub fn platform_marker(platforms: &[&str]) -> String {
    let mut ordered: Vec<&str> = PLATFORMS.iter().copied().filter(|p| platforms.contains(p)).collect();
    ordered.dedup();
    format!("robot_only_{}", ordered.join("_"))
}

/// The platforms a test declared, from its libtest name; `None` for a
/// test that runs everywhere. Strict: only a last segment made exactly
/// of `robot_only_` and known platform names counts.
pub fn platforms_of_test(name: &str) -> Option<Vec<&'static str>> {
    let leaf = name.rsplit("::").next()?;
    let rest = leaf.strip_prefix("robot_only_")?;
    let mut out = Vec::new();
    for part in rest.split('_') {
        out.push(*PLATFORMS.iter().find(|p| **p == part)?);
    }
    (!out.is_empty()).then_some(out)
}

/// The prefix of the path segment `#[idea_test(suites = …)]` gives a test.
const SUITES_PREFIX: &str = "idea_suites_";

/// The path segment `#[idea_test(suites = …)]` gives a test:
/// `idea_suites_` and the suite names, sorted and deduplicated, joined by
/// `__` — `idea_suites_checkout__smoke`. It is the test's last segment
/// (`<fn>::idea_suites_smoke`), or the one before its platform marker
/// (`<fn>::idea_suites_smoke::robot_only_ios`).
pub fn suite_marker(suites: &[&str]) -> String {
    let mut sorted = suites.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    format!("{SUITES_PREFIX}{}", sorted.join("__"))
}

/// The suites a test belongs to, from its libtest name; empty for a test
/// in none. Reads the last segment, or the one before a `robot_only_…`
/// last segment (an author-ignored platform test's included).
pub fn suites_of_test(name: &str) -> Vec<&str> {
    let mut segments = name.rsplit("::");
    let Some(last) = segments.next() else { return Vec::new() };
    let segment = if last.starts_with("robot_only_") { segments.next() } else { Some(last) };
    segment
        .and_then(|s| s.strip_prefix(SUITES_PREFIX))
        .map(|rest| rest.split("__").filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

/// What people call a test: its libtest name without the segments
/// `#[idea_test]` adds for its suites (`idea_suites_…`) and platforms
/// (`robot_only_…`). `pays::idea_suites_smoke::robot_only_ios` is `pays`.
/// Only trailing segments are cut, so an author's own module of such a name
/// stays.
pub fn display_name(name: &str) -> &str {
    let mut shown = name;
    while let Some((head, last)) = shown.rsplit_once("::") {
        if !last.starts_with(SUITES_PREFIX) && !last.starts_with("robot_only_") {
            break;
        }
        shown = head;
    }
    shown
}

/// The deprecated `#[robot_test]` expands to a use of this, which is what
/// puts the deprecation warning on the caller's attribute.
#[doc(hidden)]
#[deprecated(note = "`#[robot_test]` is renamed `#[idea_test]` (same arguments): import `robot_test::idea_test`")]
pub const fn __robot_test_is_now_idea_test() {}

/// [`__acquire`] for a test that declared its platforms: on any other
/// platform it is skipped. `idealyst test` never runs it there (it is
/// `#[ignore]`d and only included where it belongs); this check covers
/// `cargo test -- --include-ignored` against whatever app is up.
#[doc(hidden)]
pub fn __acquire_on(test: &str, platforms: &[&str]) -> Acquire {
    match acquire(test) {
        Acquire::Ready(mut app) => match app.try_platform() {
            Ok(Some(p)) if !platforms.contains(&p.as_str()) => {
                Acquire::Skip(format!("it runs on {} only, and the app is {p}", platforms.join(", ")))
            }
            Ok(_) => ready(Acquire::Ready(app)),
            // Up but not answering: a failure, never a quiet pass.
            Err(e) => panic!("{test}: the app did not say which platform it is: {e}"),
        },
        skip => skip,
    }
}

fn establish() -> Conn {
    let addr = match locate_bridge() {
        Ok(a) => a,
        Err(why) => return Conn::Failed(why),
    };
    match RobotClient::connect(addr) {
        Ok(mut client) => match client.wait_ready(READY_TIMEOUT) {
            Ok(()) => Conn::Ready(Mutex::new(App::from_client(client))),
            Err(e) => Conn::Failed(format!("app at {addr} never became ready: {e}")),
        },
        Err(e) => Conn::Failed(format!("could not connect to the bridge at {addr}: {e}")),
    }
}

/// Find the bridge address: explicit env var first, then discovery.
fn locate_bridge() -> Result<SocketAddr, String> {
    // Cargo sets CARGO_MANIFEST_DIR for the test binary's package.
    locate_bridge_in(
        std::env::var_os("IDEALYST_ROBOT_BRIDGE").as_deref(),
        std::env::var_os("CARGO_MANIFEST_DIR").as_deref().map(Path::new),
        test_target_name().as_deref(),
        &default_apps_dirs(),
    )
}

/// [`locate_bridge`] over what it reads from the process: the explicit
/// bridge, the suite's package directory, its test target and the app
/// registries.
fn locate_bridge_in(
    explicit: Option<&OsStr>,
    manifest_dir: Option<&Path>,
    target: Option<&str>,
    apps_dirs: &[PathBuf],
) -> Result<SocketAddr, String> {
    if let Some(raw) = explicit {
        let raw = raw.to_string_lossy();
        return raw
            .parse::<SocketAddr>()
            .map_err(|e| format!("IDEALYST_ROBOT_BRIDGE={raw:?} is not a host:port: {e}"));
    }
    let Some(manifest_dir) = manifest_dir else {
        return Err("CARGO_MANIFEST_DIR is unset, so there is no telling which project's app this \
                    suite drives (run it with `cargo test` or `idealyst test`, or name the app's \
                    bridge in IDEALYST_ROBOT_BRIDGE=host:port)"
            .into());
    };
    if apps_dirs.is_empty() {
        return Err("no HOME, so no ~/.idealyst/apps to search".into());
    }
    let project = suite_app_dir(manifest_dir, target);
    let project = std::fs::canonicalize(&project).unwrap_or(project);
    discover_in(&project, apps_dirs).ok_or_else(|| {
        format!(
            "no running app of {project} was found. A suite drives only its own project's app, \
             never another one that happens to be running. Start it (`idealyst dev {project}`) or \
             run the suite with `idealyst test`. A suite in a package of its own names its app in \
             `[package.metadata.idealyst.test] app`; IDEALYST_ROBOT_BRIDGE=host:port names a \
             bridge outright",
            project = project.display()
        )
    })
}

/// The app a bare `cargo test` of the suite at `manifest_dir` drives: the
/// suite package's own directory, unless its manifest names an app in
/// `[package.metadata.idealyst.test] app` — one path for every target
/// (`app = "../app-main"`), or a table by test target when one package
/// holds the suites of several apps (`app = { main = "../app-main",
/// checkin = "../app-checkin" }`). Paths are relative to `manifest_dir`.
/// Without it a suite in its own package matches no app's `project_root`
/// and finds none.
fn suite_app_dir(manifest_dir: &Path, target: Option<&str>) -> PathBuf {
    std::fs::read_to_string(manifest_dir.join("Cargo.toml"))
        .ok()
        .and_then(|manifest| named_app(&manifest, target))
        .map(|rel| manifest_dir.join(rel))
        .unwrap_or_else(|| manifest_dir.to_path_buf())
}

/// `[package.metadata.idealyst.test] app` from a manifest, for `target`.
fn named_app(manifest: &str, target: Option<&str>) -> Option<String> {
    let doc: toml::Table = manifest.parse().ok()?;
    let app = doc.get("package")?.get("metadata")?.get("idealyst")?.get("test")?.get("app")?;
    match app {
        toml::Value::String(path) => Some(path.clone()),
        toml::Value::Table(by_target) => by_target.get(target?)?.as_str().map(str::to_string),
        _ => None,
    }
}

/// This test binary's target name: cargo names it `<target>-<hash>`.
fn test_target_name() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    target_of_exe(exe.file_stem()?.to_str()?)
}

fn target_of_exe(stem: &str) -> Option<String> {
    let (name, hash) = stem.rsplit_once('-')?;
    (hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit())).then(|| name.to_string())
}

/// The first registry in `apps_dirs` holding a live app of `project` (see
/// [`discover`]). Every registry, not only `~/.idealyst/apps`: a Windows app
/// under Wine registers in `apps-wine` beside it (`default_apps_dirs`).
fn discover_in(project: &Path, apps_dirs: &[PathBuf]) -> Option<SocketAddr> {
    apps_dirs.iter().find_map(|d| discover(Some(project), d))
}

#[cfg(test)]
mod platform_tests {
    use super::*;

    /// The macro names a platform-bound test `<fn>::robot_only_<platforms>`;
    /// the runner reads the platforms back from that name.
    #[test]
    fn a_test_name_round_trips_its_platforms() {
        assert_eq!(platform_marker(&["android", "ios"]), "robot_only_ios_android");
        assert_eq!(platforms_of_test("kb::robot_only_ios_android"), Some(vec!["ios", "android"]));
        assert_eq!(platforms_of_test("suite::kb::robot_only_web"), Some(vec!["web"]));
        assert_eq!(platforms_of_test("kb"), None);
        assert_eq!(platforms_of_test("robot_only_"), None);
        // An authored `#[ignore]` unmarks the name.
        assert_eq!(platforms_of_test("kb::robot_only_ios_ignored"), None);
        assert_eq!(platforms_of_test("robot_only_ios::helper"), None);
    }
}

#[cfg(test)]
mod suite_tests {
    use super::*;

    /// The macro names a suite member `<fn>::idea_suites_<a>__<b>` (or puts
    /// that segment before its platform marker); the runner reads the
    /// suites back from the name.
    #[test]
    fn a_test_name_round_trips_its_suites() {
        assert_eq!(suite_marker(&["smoke", "checkout", "smoke"]), "idea_suites_checkout__smoke");
        assert_eq!(suites_of_test("pay::idea_suites_checkout__smoke"), ["checkout", "smoke"]);
        assert_eq!(suites_of_test("kb::idea_suites_smoke::robot_only_ios"), ["smoke"]);
        assert_eq!(suites_of_test("kb::idea_suites_smoke::robot_only_ios_ignored"), ["smoke"]);
        assert_eq!(suites_of_test("kb::idea_suites_check_out"), ["check_out"]);
        assert!(suites_of_test("kb::robot_only_ios").is_empty());
        assert!(suites_of_test("plain").is_empty());
        // Only the test's own segment counts, not an author's module.
        assert!(suites_of_test("idea_suites_smoke::helper").is_empty());
    }

    #[test]
    fn a_display_name_drops_the_suite_and_platform_segments() {
        assert_eq!(display_name("pays"), "pays");
        assert_eq!(display_name("pays::idea_suites_smoke"), "pays");
        assert_eq!(display_name("pays::robot_only_ios"), "pays");
        assert_eq!(display_name("pays::robot_only_ios_ignored"), "pays");
        assert_eq!(display_name("pays::idea_suites_smoke::robot_only_ios"), "pays");
        assert_eq!(display_name("flows::pays::idea_suites_smoke"), "flows::pays");
        assert_eq!(display_name("idea_suites_smoke::helper"), "idea_suites_smoke::helper");
    }
}

#[cfg(test)]
mod locate_tests {
    use super::*;

    /// A suite in a package of its own names the app it drives; its own
    /// directory is no app's `project_root`.
    #[test]
    fn a_suite_package_finds_the_app_its_manifest_names() {
        let one = "[package]\nname = \"e2e\"\n[package.metadata.idealyst.test]\napp = \"../app-main\"\n";
        assert_eq!(named_app(one, Some("robot")).as_deref(), Some("../app-main"));
        assert_eq!(named_app(one, None).as_deref(), Some("../app-main"), "one app for every target");
        let per_target =
            "[package.metadata.idealyst.test.app]\nmain = \"../app-main\"\ncheckin = \"../app-checkin\"\n";
        assert_eq!(named_app(per_target, Some("checkin")).as_deref(), Some("../app-checkin"));
        assert_eq!(named_app(per_target, Some("other")), None);
        assert_eq!(named_app("[package]\nname = \"app\"\n", Some("robot")), None, "an app's own suite");

        let root = std::env::temp_dir().join(format!("robot-test-suite-app-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let e2e = root.join("robot-e2e");
        std::fs::create_dir_all(&e2e).unwrap();
        std::fs::write(e2e.join("Cargo.toml"), per_target).unwrap();
        assert_eq!(suite_app_dir(&e2e, Some("main")), e2e.join("../app-main"));
        assert_eq!(suite_app_dir(&e2e, Some("other")), e2e, "unnamed: the package itself, as before");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_test_binary_names_its_target() {
        assert_eq!(target_of_exe("robot-0123456789abcdef").as_deref(), Some("robot"));
        assert_eq!(target_of_exe("app-checkin-0123456789abcdef").as_deref(), Some("app-checkin"));
        assert_eq!(target_of_exe("robot"), None);
    }

    /// Regression: `#[idea_test]` searched only `~/.idealyst/apps`, so a
    /// Windows app under Wine (registered in `apps-wine`) was never found,
    /// although `idealyst test` searched both.
    #[test]
    fn regression_harness_finds_an_app_in_the_wine_registry() {
        let home = std::env::temp_dir().join(format!("robot-test-locate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let native = home.join("apps");
        let wine = home.join(crate::client::WINE_APPS_DIR_NAME);
        std::fs::create_dir_all(&native).unwrap();
        std::fs::create_dir_all(&wine).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(
            wine.join("winapp-32.json"),
            serde_json::json!({ "port": port, "project_root": home }).to_string(),
        )
        .unwrap();
        let found = discover_in(&home, &[native, wine]);
        assert_eq!(found.map(|a| a.port()), Some(port));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Regression: with its own app not running, a bare `cargo test` of a
    /// suite attached to whatever idealyst app was — and drove another
    /// project's dev session.
    #[test]
    fn regression_bare_cargo_test_never_attaches_to_a_foreign_app() {
        let root = std::env::temp_dir().join(format!("robot-test-foreign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (apps, mine, foreign) = (root.join("apps"), root.join("mine"), root.join("foreign"));
        for dir in [&apps, &mine, &foreign] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let register = |name: &str, project: &Path| {
            let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = live.local_addr().unwrap().port();
            let reg = serde_json::json!({ "port": port, "project_root": project });
            std::fs::write(apps.join(format!("{name}.json")), reg.to_string()).unwrap();
            live
        };
        let locate = || locate_bridge_in(None, Some(&mine), Some("robot"), std::slice::from_ref(&apps));
        let refused = |why: String| {
            let looked_for = std::fs::canonicalize(&mine).unwrap();
            assert!(why.contains(&looked_for.display().to_string()), "{why}");
            assert!(why.contains("no running app"), "{why}");
        };

        // The only app running is another project's.
        let other = register("foreign", &foreign);
        refused(locate().expect_err("the only app running is not this suite's"));
        // A root relative to nothing names no project, though it would
        // canonicalize to the test's own directory.
        let _relative = register("relative", Path::new("."));
        let here = std::env::current_dir().unwrap();
        assert!(locate_bridge_in(None, Some(&here), None, std::slice::from_ref(&apps)).is_err());
        assert!(discover(None, &apps).is_none(), "no project asked for, no app");

        // Both running: its own, however the registry is ordered.
        let own = register("mine", &mine);
        assert_eq!(locate().unwrap(), own.local_addr().unwrap());

        // Another app is named only by saying so.
        let addr = other.local_addr().unwrap();
        let named = locate_bridge_in(
            Some(OsStr::new(&addr.to_string())),
            Some(&mine),
            None,
            std::slice::from_ref(&apps),
        );
        assert_eq!(named, Ok(addr));
        let _ = std::fs::remove_dir_all(&root);
    }
}
