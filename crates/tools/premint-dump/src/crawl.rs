//! The route crawl that feeds [`dump_all_css`](crate::dump_all_css): mount
//! the app at every literal route on `host-mock`, resolve lazy boundaries,
//! and collect the CSS for every sheet that registered along the way.
//!
//! The CLI's generated dump crate and an app's own
//! `src/bin/premint-dump.rs` both call [`run`]; the crate is built with
//! `RUSTFLAGS="--cfg idealyst_premint_dump"` so every `stylesheet!` in the
//! app's graph registers into the premint registry.

use std::collections::{HashSet, VecDeque};
use std::path::Path;

use host_mock::HostMock;
use runtime_scene::{Element, Registry};
use runtime_shared::primitives::navigator::{
    enable_route_collector, set_initial_path, take_route_collector,
};

/// The app's scene-extension seam, against the mock host the crawl mounts
/// on: `my_app::register_scene_extensions` coerces to it.
pub type Register = fn(&mut Registry<HostMock>);

/// Lazy generations one route may take to settle before the crawl moves on.
const MAX_PUMP_ROUNDS: usize = 32;

/// The viewport each route mounts at: the one SSR's first paint uses, so
/// responsive branches fold the same way here as on the server.
const VIEWPORT: (f32, f32) = (1280.0, 800.0);

/// What a crawl produced.
#[derive(Debug, Clone, PartialEq)]
pub struct Crawl {
    /// Every registered sheet's preminted CSS ([`dump_all_css`](crate::dump_all_css)).
    pub css: String,
    /// How many routes were mounted.
    pub routes_mounted: usize,
    /// Parameterized route patterns (`/user/:id`) found and not mounted:
    /// the crawl cannot invent their parameter values, so styles only they
    /// reach are not preminted.
    pub skipped_parameterized: Vec<&'static str>,
}

/// Mount `app` at `/` and every literal route its navigators publish, and
/// return the CSS for every sheet that registered.
///
/// MOUNT, don't just build. Building alone reaches only the sheets
/// constructed during `app()`; a sheet created at mount (inside a
/// component body, or behind a style closure that runs when a node
/// attaches) would get no CSS, and the shipped bundle would then stamp a
/// class with nothing behind it: a silently unstyled node. AppShell's
/// scrim, panel and content, Tooltip and Spinner each shipped that way
/// before the dump mounted.
///
/// EVERY literal route, not just `/`: a component that first appears on a
/// later page registers no sheet otherwise. Routes are found the way SSG
/// finds them, through the navigator route collector, so nested
/// navigators fall out of the loop.
///
/// Install an executor first ([`host_mock::pump::install_executor`], which
/// [`run`] does): lazy bodies resolve through `spawn_detached`, and with no
/// executor that falls back to `block_on`, which deadlocks on any
/// mount-time future that never completes.
///
/// Call it on a thread that never exits and never calls `exit()` itself:
/// the crawl leaks each route's mounted tree, whose thread-local
/// destructors abort the process if they run (see [`run`]).
pub fn crawl(register: Register, app: fn() -> Element) -> Crawl {
    let mut queue: VecDeque<String> = VecDeque::from(["/".to_string()]);
    let mut seen: HashSet<String> = HashSet::from(["/".to_string()]);
    let mut skipped: Vec<&'static str> = Vec::new();
    let mut routes_mounted = 0usize;

    while let Some(path) = queue.pop_front() {
        routes_mounted += 1;
        for p in visit(&path, register, app) {
            if p.contains(':') {
                if !skipped.contains(&p) {
                    skipped.push(p);
                }
                continue;
            }
            if seen.insert(p.to_string()) {
                queue.push_back(p.to_string());
            }
        }
    }

    Crawl { css: crate::dump_all_css(), routes_mounted, skipped_parameterized: skipped }
}

/// Crawl the app and write its preminted CSS to `out`, then exit 0.
///
/// The whole of a premint dump binary:
///
/// ```ignore
/// // src/bin/premint-dump.rs, built with RUSTFLAGS="--cfg idealyst_premint_dump"
/// fn main() {
///     let out = std::env::args().nth(1).expect("usage: premint-dump <out.css>");
///     premint_dump::run(my_app::register_scene_extensions, my_app::app, out)
/// }
/// ```
///
/// The crawl runs on its own thread, which never exits, and `run` ends
/// the process from the calling thread. The crawl leaks each route's
/// mounted tree, and those reference reactive thread-locals whose
/// destructors, run in an unspecified order, panic during teardown and
/// abort. Exiting from the crawling thread is not enough: on macOS
/// `exit()` still runs the calling thread's thread-local destructors.
/// A write failure exits 1.
pub fn run(register: Register, app: fn() -> Element, out: impl AsRef<Path>) -> ! {
    let out = out.as_ref();
    let Crawl { css, routes_mounted, skipped_parameterized } = crawl_on_parked_thread(register, app);
    if let Err(e) = std::fs::write(out, &css) {
        eprintln!("[premint-dump] could not write {}: {e}", out.display());
        std::process::exit(1);
    }
    eprintln!("[premint-dump] mounted {routes_mounted} route(s)");
    if !skipped_parameterized.is_empty() {
        eprintln!(
            "[premint-dump] skipped {} parameterized route(s); styles unique to them are not \
             preminted: {skipped_parameterized:?}",
            skipped_parameterized.len(),
        );
    }
    eprintln!("[premint-dump] {} bytes of preminted CSS", css.len());
    std::process::exit(0);
}

/// Stack for the crawl thread: a deep app tree builds and mounts
/// recursively, and a spawned thread's default (2 MiB) is a quarter of
/// the main thread's.
const CRAWL_STACK_BYTES: usize = 64 * 1024 * 1024;

/// [`crawl`] on a thread that installs the queue executor and then never
/// exits (see [`run`] on why its thread-locals must never be torn down).
/// Panics if the crawl itself panics, which a route's failed mount does
/// not cause.
pub(crate) fn crawl_on_parked_thread(register: Register, app: fn() -> Element) -> Crawl {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("premint-dump crawl".to_string())
        .stack_size(CRAWL_STACK_BYTES)
        .spawn(move || {
            host_mock::pump::install_executor();
            let _ = tx.send(crawl(register, app));
            loop {
                std::thread::park();
            }
        })
        .expect("spawn the crawl thread");
    rx.recv().expect("the premint crawl panicked")
}

/// Build and MOUNT the app once with `path` as the root navigator's
/// deep link; return the routes the mount published.
///
/// A failed mount is not fatal: a mount can hit anything an app does on
/// attach, and a build step must not fail because one route dislikes the
/// mock backend. What registered before the panic is kept.
fn visit(path: &str, register: Register, app: fn() -> Element) -> Vec<&'static str> {
    // Seeded outside the world, as the SSR renderer does: both are
    // thread-level state the navigator handlers read during mount.
    set_initial_path(Some(path.to_string()));
    runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(VIEWPORT.0, VIEWPORT.1));
    enable_route_collector();

    let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // A fresh harness, and so a fresh World, per route: one route's
        // reactive state must not leak into the next one's mount. The app
        // is built inside the world because `signal()` aborts outside one.
        let harness = host_mock::Harness::with_registry(register);
        let tree = harness.world.enter(app);
        let realized = harness.mount(tree);
        // Commit what mount staged: driver effects are where several
        // navigators publish their nested routes.
        harness.flush();
        settle_lazy_boundaries(&harness, path);
        // Leaked on purpose: see `run` on thread-local teardown order. The
        // sheets survive either way; the premint registry holds its own
        // `Rc<StyleSheet>`.
        std::mem::forget(realized);
        std::mem::forget(harness);
    }))
    .is_ok();

    let discovered = take_route_collector().unwrap_or_default();
    set_initial_path(None);
    if !ok {
        eprintln!(
            "[premint-dump] warning: mounting route {path:?} failed; styles reached only on \
             that route will have no CSS — check for unstyled nodes there, or build with \
             --premint-report."
        );
    }
    discovered
}

/// Pump and flush until `#[component(lazy)]` boundaries reach a fixed
/// point. Each pump + flush round realizes one lazy GENERATION (nesting
/// depth): the pump polls every queued load, and the flush runs the swap
/// effect that executes the body. Without it a lazy screen contributes only
/// its placeholder, and under `--premint-only` the first navigation to it
/// panics.
///
/// The fixed point is "nothing completed during the pump, nothing spawned
/// during the flush, and the flush realized no backend ops". Not
/// `pending == 0`: a mount-time fetch may never complete, and stale tasks
/// from earlier routes linger in the process-wide queue. The ops leg
/// catches a task that completes and spawns a successor in one poll,
/// which leaves the count even.
fn settle_lazy_boundaries(harness: &host_mock::Harness, path: &str) {
    for _ in 0..MAX_PUMP_ROUNDS {
        let before = host_mock::pump::pending_tasks();
        let ops_before = harness.ops().len();
        host_mock::pump::pump_tasks();
        let after_pump = host_mock::pump::pending_tasks();
        harness.flush();
        let after_flush = host_mock::pump::pending_tasks();
        if after_pump == before && after_flush == after_pump && harness.ops().len() == ops_before {
            return;
        }
    }
    eprintln!(
        "[premint-dump] warning: route {path:?} did not settle after {MAX_PUMP_ROUNDS} pump \
         rounds; styles behind still-loading lazy boundaries may be missing from the CSS."
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_core::{Color, IntoElement as _, StyleRules, StyleSheet, Tokenized, VariantSet};
    use runtime_vocabulary::builders::text;
    use swap_navigator::{Route, Screen, SwapBuilder as _, SwapNavigator};

    const HOME: Route<()> = Route::<()>::new("home", "/");
    const SETTINGS: Route<()> = Route::<()>::new("settings", "/settings");
    const USER: Route<()> = Route::<()>::new("user", "/user/:id");
    const BROKEN: Route<()> = Route::<()>::new("broken", "/broken");

    /// A screen whose sheet is built when the screen mounts, so its CSS
    /// exists only if the crawl mounted that route.
    fn screen_with_sheet(identity: &'static str, hex: &'static str) -> Screen {
        let _sheet = StyleSheet::new(move |_vs: &VariantSet| StyleRules {
            color: Some(Tokenized::Literal(Color(format!("#{hex}").into()))),
            ..Default::default()
        })
        .premint_as(identity);
        Screen::new(text().content(identity).build())
    }

    fn app() -> Element {
        SwapNavigator::new(&HOME)
            .screen(HOME, |_| screen_with_sheet("crawltest.home", "0c0a01"))
            .screen(SETTINGS, |_| screen_with_sheet("crawltest.settings", "0c0a02"))
            .screen(USER, |_| screen_with_sheet("crawltest.user", "0c0a03"))
            .screen(BROKEN, |_| -> Screen { panic!("this screen does not mount on the mock host") })
            .into_element()
    }

    fn register(_: &mut Registry<HostMock>) {}

    /// Regression: the dump mounted only `/`, so a sheet first built on a
    /// later page got no CSS and the shipped bundle stamped a class with
    /// nothing behind it (Spinner's, until the crawl landed). Parameterized
    /// routes are reported, not mounted; a route that panics on the mock
    /// host does not end the crawl.
    #[test]
    fn regression_crawl_mounts_every_literal_route() {
        let crawl = crawl_on_parked_thread(register, app);
        assert!(crawl.css.contains("0c0a01"), "the home screen's sheet: {}", crawl.css);
        assert!(
            crawl.css.contains("0c0a02"),
            "a sheet built only on /settings must be preminted: {}",
            crawl.css
        );
        assert!(!crawl.css.contains("0c0a03"), "a parameterized route is not mounted");
        assert_eq!(crawl.skipped_parameterized, vec!["/user/:id"]);
        assert_eq!(crawl.routes_mounted, 3, "/, /settings and /broken");
    }
}
