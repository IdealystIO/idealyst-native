//! The web backend's boot path ([`start`] / [`hydrate`]), its flush
//! driver, and its [`runtime_scene::Host`] + capability-trait
//! (`runtime_vocabulary::caps`) impls.
//!
//! [`WebBackend`] implements `Host` and every `*Ops` trait directly.
//! Each trait method forwards to an inherent `WebBackend::*_impl` method
//! in `lib.rs`, which owns the DOM mechanism (node creation, style
//! minting, hydration bookkeeping, event closures); the impls here add
//! only the flush-driver wrapping described below. The `AllCaps` bound
//! on `register_builtins` is the compile gate that every trait is
//! implemented. `LifecycleOps::is_hydrating` is `false` under the
//! [`start`] boot and `true` inside the [`hydrate`] adoption window.
//! `NavigatorOps` and `WireBindingOps` keep the trait defaults — see the
//! notes on those impls.
//!
//! # Boot path — [`start`] / [`start_in`]
//!
//! Client-render-only mount of a `runtime_scene::Element` tree against
//! the real DOM through the registry: create the backend + `Registry`
//! (`register_builtins` + an app-registration seam) + a [`World`],
//! `world.enter(realize)`, hand the single root node to
//! `WebBackend::finish_impl` (which clears `#app` and appends), then
//! install the flush driver and retain everything
//! in a thread-local for the page's lifetime (the same
//! `OWNER`-thread-local convention the CLI-generated wrappers use).
//!
//! **Hydration lives in its own boot path** ([`hydrate`] / [`hydrate_in`],
//! `newcore_hydrate.rs`): `start` always constructs via `WebBackend::new`,
//! so `is_hydrating()` stays on the false path and SSR DOM (if any) is
//! replaced, not adopted. `hydrate` constructs via `WebBackend::hydrate`
//! and adopts the server DOM node-for-node.
//!
//! # Flush driver (web: one microtask after event dispatch)
//!
//! The kernel stages writes; nothing is observable until the host
//! driver calls [`World::flush`]. The driver is **precise dispatch-site
//! glue** — every place the backend invokes author code triggers one
//! deduped flush microtask AFTER the author callback returns. There is
//! no window-level event listener and no per-frame rAF poll.
//!
//! 1. **Author-callback wrapping (this module).** Every callback-taking
//!    capability impl below wraps the author callback before delegating
//!    to the `WebBackend` machinery: press/click, input/change, toggle,
//!    slider, scroll, hover, wheel, touch, key, blur/focus, file-drop,
//!    image load/error, link activation, portal dismiss, graphics
//!    lifecycle, virtualizer row mount/release, state setters, and the
//!    app-level key handler. The wrapper calls the author fn, then
//!    [`schedule_flush`] — one deduped
//!    `runtime_shared::scheduling::schedule_microtask` → `world.flush()`.
//!    Net effect: stage during dispatch, commit in the microtask
//!    checkpoint right after.
//! 2. **Post-dispatch hook ([`crate::dispatch_hook`]).** Author code
//!    also runs from non-DOM surfaces: `after_ms` timers,
//!    `after_animation_frame` one-shots, `raf_loop` iterations, and
//!    executor-spawned future polls. The scheduler and async executor
//!    fire a thread-local hook after each such callback; [`start_in`]
//!    installs [`schedule_flush`] into that slot (its default is a
//!    no-op). There is no per-frame poll, so an idle page never wakes.
//!
//! Browser-back / popstate is covered by the navigator URL sync
//! (`newcore_url_sync`, installed by [`start_in`]), which fires
//! [`schedule_flush`] after staging reconciled nav commands.
//!
//! Residual surfaces NOT covered (documented, not silent): DOM listeners
//! a third-party scene-`Registry` extension installs itself — its
//! handler must call [`schedule_flush`] after the author callback — and
//! raw `web_glue::task::spawn_local` calls that bypass
//! `runtime_shared::driver::spawn`, which are the app's own
//! responsibility.
//!
//! Everything funnels through [`schedule_flush`]/`flush_now`, which
//! skips re-entrant flushes (`world.is_flushing()`) — belt and braces;
//! microtasks can't actually preempt a synchronous flush.

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_shared::accessibility::{AccessibilityProps, LiveRegionPriority, Role};
use runtime_shared::animation::AnimProp;
use runtime_shared::assets::{
    AssetId, AssetSource, AssetTag, SystemFallback, TypefaceFace, TypefaceId,
};
use runtime_shared::breakpoint::Breakpoint;
#[cfg(feature = "robot")]
use runtime_shared::introspect::NativeNode;
use runtime_shared::primitives;
use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::styled_text::TextRun;
use runtime_shared::{
    Action, BackendBatch, Color, ColorScheme, Easing, FileDropHandler, FontFamily,
    HoverHandler, ImageErrorHandler, ImageLoadHandler, PageMetadata, Platform,
    StateBits, StyleApplication, StyleRules, TokenEntry, Tokenized, TouchHandler,
    VirtualizerCallbacks, WheelHandler,
};
use runtime_scene::{realize, Element, Host, Realized, Registry};
use runtime_vocabulary::caps;
use runtime_world::World;

use crate::WebBackend;

// Hydration (adopt-mode) boot — `newcore::hydrate` / `newcore::hydrate_in`.
// Child module so it can share this module's private boot plumbing
// (`App`, `APP`, `FLUSH_WORLD`, `schedule_flush`); `#[path]` keeps the
// file flat in `src/` alongside this one.
#[path = "newcore_hydrate.rs"]
mod newcore_hydrate;
pub use newcore_hydrate::{hydrate, hydrate_in, hydrate_in_with};

// ===========================================================================
// Boot path
// ===========================================================================

thread_local! {
    /// The mounted app: dropping this tears everything down
    /// (Realized first — unmount — then the World). Page-lifetime, same
    /// retention convention as the CLI wrapper's `OWNER` slot.
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// The installed window-`resize` listener (viewport source), kept so
    /// [`stop`] can remove it — repeated boot/stop cycles (tests) must
    /// not pile up listeners. The closure captures the mounted world's viewport
    /// signal HANDLE only; after `stop` a straggler event would stage
    /// into a dead world (silent kernel no-op), so removal is hygiene,
    /// not correctness.
    static VIEWPORT_SOURCE: RefCell<Option<web_glue::dom::Listener>> =
        const { RefCell::new(None) };
    /// The world the flush driver commits. Separate from `APP` so
    /// [`schedule_flush`] never touches the app slot (a flush can run
    /// while `APP` is being written during `start_in`).
    static FLUSH_WORLD: RefCell<Option<World>> = const { RefCell::new(None) };
    /// Dedup flag: one queued flush microtask at a time.
    static FLUSH_QUEUED: Cell<bool> = const { Cell::new(false) };
}

/// Everything the boot path must keep alive. Field order is drop order:
/// the realized tree unmounts before the world (its slots' owner) dies.
struct App {
    realized: Realized<web_glue::dom::Node>,
    _backend: Rc<RefCell<WebBackend>>,
    _registry: Rc<Registry<WebBackend>>,
    world: World,
}

/// Publish the overlay-patch entry point as
/// `window.__idealyst_overlay_patch`.
///
/// It goes on `window`, not on the wasm module's exports: the
/// livereload script is plain inline JS in the page that never imports
/// the module, so a module export is invisible to it (it then logs "this
/// bundle has no overlay" on a bundle that has one).
///
/// `window` owns the function — and so the closure — for the life of the
/// page (`web_glue::Closure::into_js_value`).
#[cfg(feature = "ui-overlay")]
fn install_overlay_patch_entry() {
    let Some(window) = web_glue::dom::window() else { return };
    // Returns `{applied, refused}` — or `{error}` — so the page's reload
    // script can report the outcome to the dev session (see
    // `dev_http::ACK_URL`). A failure is still logged and swallowed, not
    // thrown: the next rebuild carries the edit, and throwing would make
    // the script reload a page that is otherwise fine.
    let apply = web_glue::Closure::new_with_args(|args| {
        let json = args.first().and_then(web_glue::JsValue::as_string).unwrap_or_default();
        let report = web_glue::js::Object::new();
        match overlay_patch_counts(&json) {
            Ok((applied, refused)) => {
                let _ = web_glue::js::Reflect::set(&report, &"applied".into(), &(applied as f64).into());
                let _ = web_glue::js::Reflect::set(&report, &"refused".into(), &(refused as f64).into());
            }
            Err(e) => {
                web_glue::dom::console::error_2(
                    &web_glue::JsValue::from_str("[idealyst] overlay patch failed"),
                    &e,
                );
                let _ = web_glue::js::Reflect::set(&report, &"error".into(), &e);
            }
        }
        report.into()
    });
    let _ = web_glue::js::Reflect::set(
        &window,
        &web_glue::JsValue::from_str("__idealyst_overlay_patch"),
        &apply.into_js_value(),
    );
}

/// Apply a dev-time overlay patch to the mounted app, returning how many
/// nodes the patch updated in place and how many wait for their site's
/// next render.
///
/// The page's livereload script calls this (through
/// `window.__idealyst_overlay_patch`) when the dev loop decided a save
/// needs no rebuild. `json` is `{ "site": u64, "edits": [...] }` —
/// `wire::WireOverlayPatch`, the same shape the runtime-server path puts
/// on the socket, so one payload format serves both dev shapes.
///
/// Both halves are applied, and both are needed: `stage_key` so every
/// future build of the site carries the edit (a signal firing must not
/// revert it), and `apply_live_to` for what is already on screen. See
/// `runtime_vocabulary::overlay::live`.
///
/// Returns an error rather than panicking. A failed patch is a dev-loop
/// event; the page's handler logs it and reloads, which is the correct
/// fallback and a much better outcome than a wasm trap taking the app
/// down mid-edit.
#[cfg(feature = "ui-overlay")]
fn overlay_patch_counts(json: &str) -> Result<(usize, usize), web_glue::JsValue> {
    let patch: wire::WireOverlayPatch = serde_json::from_str(json)
        .map_err(|e| web_glue::JsValue::from_str(&format!("bad overlay patch: {e}")))?;
    let edits = patch.to_edits();

    let applied = APP.with(|slot| {
        let mut slot = slot.borrow_mut();
        let Some(app) = slot.as_mut() else { return None };
        runtime_vocabulary::overlay::stage_key(patch.site, edits.clone());
        let outcome = app.world.enter(|| {
            runtime_vocabulary::overlay::apply_live_to(
                &app._backend,
                &app._registry,
                patch.site,
                &edits,
            )
        });
        app.world.flush();
        Some(outcome)
    });

    match applied {
        Some(outcome) => {
            web_glue::dom::console::info_1(&web_glue::JsValue::from_str(&format!(
                "[idealyst] overlay patch: {} applied, {} waiting for the next render",
                outcome.applied, outcome.refused
            )));
            Ok((outcome.applied, outcome.refused))
        }
        None => Err(web_glue::JsValue::from_str(
            "no mounted app to patch",
        )),
    }
}

/// Mount an element tree into `#app`. Client-render-only (no
/// hydration — see the module docs). The build closure runs inside
/// `world.enter`, so free `signal()`/`effect()` calls work; top-level
/// creations are world-root-owned (they live until page teardown).
// `#[inline]` is load-bearing, not a perf hint: as a plain `pub` non-generic
// fn this is codegen'd into backend-web's rlib and survives to the final
// link (the pipeline passes `--keep-lld-exports`, and the wrapper builds
// with `lto = "off"`), which instantiates `register_builtins_with::<_,
// AllBuiltins>` and re-anchors the WHOLE builtin vocabulary even for an app
// that selected a smaller set through the `_with` entry. Measured: a
// `--primitives core` build stayed at 560,997 bytes instead of 357,581.
// `#[inline]` makes it available for cross-crate inlining without emitting a
// standalone symbol, so an unused default set is never instantiated.
#[inline]
pub fn start(build: impl Fn() -> Element + 'static) {
    start_in("#app", |_| {}, build)
}

/// [`start`] with an explicit mount selector and a registration seam:
/// `register` runs after [`runtime_vocabulary::register_builtins`], so
/// apps/SDKs can register their own payload handlers on the same
/// registry before the tree realizes.
// `#[inline]` is load-bearing, not a perf hint: as a plain `pub` non-generic
// fn this is codegen'd into backend-web's rlib and survives to the final
// link (the pipeline passes `--keep-lld-exports`, and the wrapper builds
// with `lto = "off"`), which instantiates `register_builtins_with::<_,
// AllBuiltins>` and re-anchors the WHOLE builtin vocabulary even for an app
// that selected a smaller set through the `_with` entry. Measured: a
// `--primitives core` build stayed at 560,997 bytes instead of 357,581.
// `#[inline]` makes it available for cross-crate inlining without emitting a
// standalone symbol, so an unused default set is never instantiated.
#[inline]
pub fn start_in(
    selector: &str,
    register: impl FnOnce(&mut Registry<WebBackend>),
    build: impl Fn() -> Element + 'static,
) {
    start_in_with::<runtime_vocabulary::AllBuiltins>(selector, register, build)
}

/// [`start_in`], booting only the builtin primitive families `S` selects.
///
/// The selector is a type parameter so the choice is made at compile time:
/// an unselected family's `register_*` call folds away, nothing names its
/// handlers, and LLVM drops them along with the web-sys imports and JS glue
/// they reached. A runtime flag could not do this — it would still link
/// every handler. See [`runtime_vocabulary::BuiltinSet`].
///
/// Realizing a payload from a family that was not selected panics at mount,
/// the same loud failure an unregistered third-party payload gets.
///
/// `build` is `Fn`, not `FnOnce`, because a hot patch has to run the app
/// root a second time against the patched code. Every call site already
/// satisfies it — an `entry!`-generated `main` passes a fn item — and the
/// stronger bound is what lets `mount_tree` be shared between the boot
/// and the rebuild.
pub fn start_in_with<S: runtime_vocabulary::BuiltinSet>(
    selector: &str,
    register: impl FnOnce(&mut Registry<WebBackend>),
    build: impl Fn() -> Element + 'static,
) {
    // The clock/scheduling services this function itself depends on —
    // the flush driver below rides the scheduler, so it must exist
    // first. Idempotent, so an embedder that already installed them
    // pays nothing.
    //
    // This is NOT the full host bootstrap. `install_logger`, `install_async_executor`
    // and `install_render_loop` are the embedder's job
    // (`idealyst::boot::web::run` does it) and are deliberately absent:
    // nothing below reaches them, and calling them unconditionally
    // would anchor executor and render-loop code in bundles that
    // trimmed their vocabulary. An embedder that skips them gets a
    // clean first render followed by "no AsyncExecutor installed" at
    // the first server-fn call or resource fetch.
    crate::install_scheduler();
    crate::install_time_source();
    crate::install_wall_clock_source();
    // Premint builds: arm the minted-class guard BEFORE any style
    // attaches, so a sheet whose class has no CSS in the shipped asset
    // (constructed on a path the dump's crawl never reached) resolves
    // through the engine instead of stamping a class nothing matches.
    // cfg'd rather than feature'd: only premint builds carry classes to
    // verify, and a non-premint bundle must not pay for the scan.
    #[cfg(idealyst_premint)]
    crate::premint_guard::install_minted_class_guard();
    // URL sync service for the vocabulary navigator handlers (before the
    // build, so every navigator registers) — see newcore_url_sync.
    //
    // Routed through the set rather than called directly: this reaches
    // `runtime_shared::primitives::navigator`, so an unconditional call
    // re-anchored 16,153 bytes of navigator code in bundles that had
    // dropped the nav prims entirely. A set without `nav` never invokes the
    // closure, so its body — and `newcore_url_sync` with it — is never
    // codegen'd.
    //
    // `install_url_provider` rides the same gate for the same reason: its
    // popstate listener calls `nav::handle_popstate`, which anchors
    // `NavigatorControl::dispatch` + drop glue. It seeds the cold-start
    // deep-link path that the navigator handlers read during
    // `resolve_initial`, so it must run BEFORE the build below.
    S::nav_services(|| {
        crate::url_provider::install_url_provider();
        crate::newcore_url_sync::install();
    });
    // Route `runtime_shared::driver::spawn` futures through the hooked
    // executor so future polls fire the post-dispatch flush hook.
    #[cfg(feature = "async-driver")]
    crate::install_async_executor();

    let backend = Rc::new(RefCell::new(WebBackend::new(selector)));
    // Animation writes + batched-text microtasks need the global weak
    // self-handle.
    crate::install_global_self(&backend);

    // Ambient environment services (platform identity, color scheme, URL
    // opener, full-screen setter, AX announcer) -> the thread-locals
    // `platform()` / `open_url()` / `announce()` etc. read. MUST precede
    // the build: a component body may read `platform()` while
    // constructing. See `runtime_vocabulary::backend`.
    runtime_vocabulary::backend::install_env_services(&backend);
    let mut registry: Registry<WebBackend> = Registry::new();
    runtime_vocabulary::register_builtins_with::<WebBackend, S>(&mut registry);
    register(&mut registry);
    let registry = Rc::new(registry);

    // Seed the shared `runtime_shared` viewport value from the real window
    // BEFORE the build — the world's per-world `ViewportCtx` (created
    // below) seeds from it, so the first build classifies the correct
    // breakpoint instead of 0-width `Xs`. (Hydrate boots deliberately
    // seed the SSR viewport instead — see `newcore_hydrate`.)
    if let Some(size) = current_window_viewport() {
        runtime_shared::set_viewport_size(size);
    }

    // One `Rc` so the boot and any later rebuild run the same closure.
    let build: std::rc::Rc<dyn Fn() -> Element> = std::rc::Rc::new(build);
    let mount = move || mount_and_install(backend, registry, build);
    // A dev build mounts once the hot patch the session replays to a
    // fresh page is in place, so the tree is built against it rather than
    // rebuilt 50-100 ms later under the user's typing. See
    // `hot_patch::before_first_mount`.
    #[cfg(feature = "hot-reload")]
    crate::hot_patch::before_first_mount(mount);
    #[cfg(not(feature = "hot-reload"))]
    mount();
}

/// The boot's mount, and the page services that need a mounted app.
fn mount_and_install(
    backend: Rc<RefCell<WebBackend>>,
    registry: Rc<Registry<WebBackend>>,
    build: std::rc::Rc<dyn Fn() -> Element>,
) {
    #[cfg(feature = "hot-reload")]
    let root_for_rebuild = build.clone();
    let vp_sig = mount_tree(&backend, &registry, &*build, None);
    // Robot driver env: vocabulary Robot queries enter this world,
    // actions settle via flush_sync (see robot_transport).
    #[cfg(feature = "robot")]
    crate::robot_transport::install_newcore_driver_env();

    // The overlay's page entry point, published on `window` so the
    // livereload script — plain inline JS that never imports this
    // module — can reach it. After the mount, because it patches a
    // mounted app.
    #[cfg(feature = "ui-overlay")]
    install_overlay_patch_entry();

    // The hot-patch entry point, published the same way and for the same
    // reason. It keeps the root closure so a patch can rebuild the tree
    // against the code it just swapped in.
    #[cfg(feature = "hot-reload")]
    crate::hot_patch::install(root_for_rebuild);

    // Live viewport source: window resizes re-fire breakpoint-dependent
    // author reactivity (the idea-ui-docs hamburger bug).
    install_viewport_source(vp_sig);
    // `font_metrics` signals follow web fonts as they load.
    crate::font_metrics::install_fonts_listener();
    // Soft-keyboard avoidance (mobile browsers) — see `keyboard_source`.
    crate::keyboard_source::install_keyboard_source();
    // Focus / visibility / reduce-motion / pointer kind / activation.
    crate::app_state_source::install();
}

/// Build the app root, realize it, put it on screen, and take ownership
/// of the resulting world. Returns the world's viewport signal, which
/// the caller wires the window `resize` listener to.
///
/// Split out of the boot path because a hot patch has to do exactly this
/// and nothing else a second time: the backend, the scene registry and
/// every installed host service outlive the tree, and rebuilding them
/// would detach the mount point and re-register every handler.
///
/// `world` is `None` at boot, which creates the page's world. A hot-patch
/// rebuild passes the world it kept from [`take_tree`]: see there for why
/// the world must outlive the tree.
pub(crate) fn mount_tree(
    backend: &Rc<RefCell<WebBackend>>,
    registry: &Rc<Registry<WebBackend>>,
    build: &dyn Fn() -> Element,
    world: Option<World>,
) -> runtime_world::Signal<runtime_shared::ViewportSize> {
    // Open the kernel's build window for the duration of the mount
    // walk. Everything `signal()`-shaped created inside it is recorded
    // by position, which is what a later hot patch's `harvest` reads.
    // Closed immediately after: creations from event handlers and from
    // reactive regions that mount later are deliberately not preserved
    // — see `runtime_world::hot_state`. Without this pair a patch
    // rebuilds the tree with every signal back at its initial value,
    // which looks exactly like a page reload and is the one outcome the
    // tier exists to avoid.
    #[cfg(feature = "hot-reload")]
    runtime_world::hot_state::arm();
    let world = world.unwrap_or_else(World::new);
    let (vp_sig, realized) = world.enter(|| {
        let element = build();
        let realized = realize(backend, registry, element);
        // Capture the per-world viewport ctx AFTER the build, never
        // before: a build that reads a breakpoint creates the ctx
        // itself mid-build, AFTER the app's `install_breakpoints` runs
        // (the docs app installs its custom Lg=900 table inside its
        // root component) — the ctx's derived-bucket memo captures the
        // threshold table at creation, so an eager pre-build creation
        // would pin the DEFAULT table and misclassify every width the
        // two tables disagree on. Post-build this either fetches the
        // build's ctx or creates one for apps that never read
        // breakpoints.
        let vp_sig = runtime_vocabulary::viewport::viewport_ctx().size_signal();
        (vp_sig, realized)
    });

    // Single-root contract: `finish` clears
    // any prior `#app` contents and appends the live root.
    let mut roots = realized.collect_nodes();
    let root = match roots.len() {
        1 => roots.pop().expect("len checked"),
        n => panic!(
            "backend_web::newcore::start: the app root must contribute exactly one \
             top-level node (got {n}) — wrap fragment/multi-root trees in a view"
        ),
    };
    WebBackend::finish_impl(&mut *backend.borrow_mut(), root);
    #[cfg(feature = "hot-reload")]
    runtime_world::hot_state::disarm();

    // Commit anything staged during mount (ref-fill callbacks, handler
    // setup) before the first paint.
    world.flush();

    // Install the flush driver: schedule_flush becomes reachable from
    // (a) the author-callback wrappers in the caps impls below and
    // (b) the scheduler/executor post-dispatch hook.
    crate::dispatch_hook::install_dispatch_hook(schedule_flush);
    // (c) SDKs whose native callbacks this backend never sees (a menu
    // item, a toolbar button), through `runtime_shared::host::request_flush`.
    runtime_shared::backend::install_flush_request(Some(schedule_flush));
    FLUSH_WORLD.with(|w| *w.borrow_mut() = Some(world.clone()));
    APP.with(|slot| {
        *slot.borrow_mut() = Some(App {
            realized,
            _backend: backend.clone(),
            _registry: registry.clone(),
            world,
        })
    });
    vp_sig
}

/// The live backend and scene registry, for a rebuild that reuses them.
#[cfg(feature = "hot-reload")]
pub(crate) fn live_host() -> Option<(Rc<RefCell<WebBackend>>, Rc<Registry<WebBackend>>)> {
    APP.with(|slot| {
        slot.borrow()
            .as_ref()
            .map(|app| (app._backend.clone(), app._registry.clone()))
    })
}

/// Unmount the current tree and hand back its world, leaving the backend,
/// the registry and the world itself installed.
///
/// Separate from [`stop`] on purpose: `stop` takes the page back to
/// having no app at all, listeners and all. This is the first half of a
/// hot-patch rebuild.
///
/// # Why the world is kept
///
/// On a page the world lives as long as the page, and apps rely on that:
/// a `thread_local` cache holding a `Signal`, a framework service
/// published world-wide, the viewport signal the `resize` listener
/// writes. A rebuild that dropped the world killed every such handle at
/// once — on CrewForge the first render after a patch panicked with
/// "signal read after its World was dropped" — and the app had never
/// had to survive that, because nothing else ever replaces the world.
/// So the rebuild replaces the TREE only: its scopes free everything
/// they own, `hot_state::harvest_owned` carries those values, and the
/// world (with whatever outlives the tree) carries on.
#[cfg(feature = "hot-reload")]
pub(crate) fn take_tree() -> Option<World> {
    let app = APP.with(|slot| slot.borrow_mut().take())?;
    let App { realized, world, .. } = app;
    // The tree's scopes free their signals and effects here, into the
    // world that is still alive.
    drop(realized);
    Some(world)
}

/// True while an app is mounted (`start`/`hydrate` ran, `stop` hasn't).
/// Probe for shared transports (robot relay).
pub fn is_booted() -> bool {
    FLUSH_WORLD.with(|w| w.borrow().is_some())
}

/// Borrow the mounted app's live tree (tests, diagnostics).
pub fn with_realized<R>(f: impl FnOnce(&Realized<web_glue::dom::Node>) -> R) -> Option<R> {
    APP.with(|slot| slot.borrow().as_ref().map(|app| f(&app.realized)))
}

/// The world mounted by [`start`]/[`start_in`]/[`hydrate`] (a cheap
/// handle clone; `None` before boot / after [`stop`]).
///
/// Host-integration seam: an embedded renderer mounted INSIDE this
/// page's app — the wgpu simulator preview (`host_web::mount_newcore`)
/// — realizes its scene into this SAME world, so the page's existing
/// flush driver (dispatch-site glue + the scheduler/executor
/// post-dispatch hook) commits the embedded app's staged writes with
/// no second driver: one thread, one world, one logical update stream.
pub fn mounted_world() -> Option<World> {
    FLUSH_WORLD.with(|w| w.borrow().clone())
}

/// Run `f` with the mounted app's world ambient (`World::enter`).
/// JS-interop seam: JS-facing exports that must CREATE reactive
/// state (`signal()`, `memo()`) run outside any handler/effect, where
/// no world is ambient — creation would panic. Reads and writes on
/// existing handles do NOT need this (handles route to their own
/// world). `None` before [`start`].
pub fn with_world_entered<R>(f: impl FnOnce() -> R) -> Option<R> {
    let world = FLUSH_WORLD.with(|w| w.borrow().clone());
    world.map(|w| w.enter(f))
}

/// Synchronously commit staged writes (skipped mid-flush; no-op before
/// [`start`]). JS-interop seam: a JS-facing export that staged
/// writes and must return with the tree updated (bench drivers, robot
/// verbs) cannot ride the async microtask the dispatch-site glue
/// queues — it flushes before returning instead.
pub fn flush_sync() {
    flush_now();
}

/// Unmount the app started by [`start`]/[`start_in`]: drops the
/// `Realized` (cleanups fire, DOM detaches from the live tree's point of
/// view), uninstalls the flush hook, and drops the world. Primarily for
/// tests.
pub fn stop() {
    #[cfg(feature = "robot")]
    crate::robot_transport::clear_newcore_driver_env();
    crate::newcore_url_sync::reset();
    remove_viewport_source();
    crate::keyboard_source::remove_keyboard_source();
    crate::app_state_source::remove();
    crate::dispatch_hook::clear_dispatch_hook();
    FLUSH_WORLD.with(|w| *w.borrow_mut() = None);
    APP.with(|slot| {
        if let Some(app) = slot.borrow_mut().take() {
            // Explicit for readability; struct field order guarantees
            // the same sequence.
            let App { realized, _backend, _registry, world } = app;
            drop(realized);
            drop(world);
        }
    });
}

// ===========================================================================
// JS sid namespace fold
// ===========================================================================

/// Fold a world signal's `raw_id` into the JS-side sid namespace: keep
/// the slot (low 31 bits — the per-live-world uniqueness the JS tables
/// need) and set the high bit.
///
/// The JS binding tables (`__idealystSignalValues` /
/// `__idealystSignalSubscribers`, keyed u32) are PAGE-global. EVERY path
/// that hands a sid to the JS layer must fold through here —
/// registration (`register_reactive_text_binding` /
/// `register_reactive_class_binding`) and delivery
/// (`notify_signal_text_js` / `notify_signal_value_js`) alike — or
/// commits ship to a key nothing subscribed.
///
/// Two live worlds sharing a slot alias each other (one interactive
/// world per page); the generation bits are dropped.
fn js_sid(raw_id: u64) -> u64 {
    (raw_id & 0x7FFF_FFFF) | 0x8000_0000
}

// ===========================================================================
// Viewport source (the web resize seam)
// ===========================================================================
//
// The vocabulary's per-world viewport/breakpoint signal
// (`runtime_vocabulary::viewport`) is SEED-ONLY unless the platform
// pushes live sizes. This is web's push: a window-`resize` listener that
// writes BOTH sinks —
//
// - the world's `ViewportCtx` signal (handler-safe staged write through
//   the boot-captured Copy handle; the listener is a raw DOM callback,
//   OUTSIDE `World::enter` — capture, don't inject) so breakpoint-
//   dependent author reactivity (`when(!sidebar_pinned(Lg))`) re-fires
//   on the flush it schedules;
// - the shared TLS value (`runtime_shared::set_viewport_size`) so
//   every value-read seam (the vocabulary's native breakpoint-overlay
//   merge, `Tokenized` apply paths, a later hydrate's seed) stays
//   coherent with what author reactivity sees.
//
// Removable: `stop()` uninstalls it, so boot/stop cycles in the browser
// test battery don't accumulate listeners. (`viewport_observer.rs` is the
// TLS-only push for boots that mount no world, e.g. runtime-server mode.)

/// `window.inner{Width,Height}` as a logical-pixel [`ViewportSize`].
/// `None` outside a browser context (workers).
fn current_window_viewport() -> Option<runtime_shared::ViewportSize> {
    let win = web_glue::dom::window()?;
    let w = win.inner_width().ok().and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    let h = win.inner_height().ok().and_then(|v| v.as_f64()).unwrap_or(0.0) as f32;
    Some(runtime_shared::ViewportSize::new(w, h))
}

/// One resize push: both sinks + a scheduled flush (the staged write
/// commits like any handler-staged write).
fn push_viewport(sig: runtime_world::Signal<runtime_shared::ViewportSize>) {
    if let Some(size) = current_window_viewport() {
        runtime_shared::set_viewport_size(size);
        // Equality-guarded staged write on the world handle; dead-world
        // writes (a straggler event after `stop`) are silent no-ops.
        sig.set(size);
        schedule_flush();
    }
}

/// Install the `resize` listener for the mounted world. Called at the
/// end of every boot path (`start_in` AND `newcore_hydrate`); replaces
/// any previous listener (idempotent across re-boots).
pub(crate) fn install_viewport_source(
    sig: runtime_world::Signal<runtime_shared::ViewportSize>,
) {
    remove_viewport_source();
    let Some(win) = web_glue::dom::window() else { return };
    let listener = crate::glue_dom::listen(&win, "resize", web_glue::dom::ListenerOptions::default(), move |_| push_viewport(sig));
    VIEWPORT_SOURCE.with(|s| *s.borrow_mut() = Some(listener));
}

/// Push the REAL window size through the source once — the hydrate
/// boot's post-adoption reconcile (its build seeded the SSR viewport;
/// the real one lands after the server DOM is adopted).
pub(crate) fn push_current_viewport_now(
    sig: runtime_world::Signal<runtime_shared::ViewportSize>,
) {
    push_viewport(sig);
}

fn remove_viewport_source() {
    // The `Listener` detaches as it drops.
    let old = VIEWPORT_SOURCE.with(|s| s.borrow_mut().take());
    drop(old);
}

// ===========================================================================
// Flush driver
// ===========================================================================

/// Queue one flush of the mounted world on the framework microtask
/// queue (deduped). Safe to call any time; a no-op before [`start`].
/// Event glue calls this right after author-visible dispatch.
pub fn schedule_flush() {
    if FLUSH_QUEUED.with(|q| q.replace(true)) {
        return;
    }
    runtime_shared::scheduling::schedule_microtask(|| {
        FLUSH_QUEUED.with(|q| q.set(false));
        flush_now();
    });
}

/// Flush the mounted world immediately (skipped while it is already
/// mid-flush).
fn flush_now() {
    let world = FLUSH_WORLD.with(|w| w.borrow().clone());
    if let Some(world) = world {
        if !world.is_flushing() {
            let _t = crate::phase_timer::PhaseTimer::start("nc_flush_total");
            world.flush();
        }
    }
}

/// Run a platform-invoked vocabulary callback with the mounted world
/// ambient (`World::enter`).
///
/// WHY (bug: flat_list rendered ZERO rows on web): the
/// virtualizer inverts control — the backend's own scroll/window
/// machinery calls the handler's `mount_item` to REALIZE a row, and
/// realization is creation-side (`signal()`/`effect()`/`inject` for
/// `ThemeCtx`), which panics outside `World::enter`. Ordinary author
/// callbacks (`on_press`, …) only stage writes through captured
/// handles, so the dispatch-site glue never needed entry — `mount_item`
/// / `release_item` are the one callback family that BUILDS, and the
/// vocabulary contract (handlers/virtualizer.rs) assigns the entry to
/// the backend. Pre-boot (`FLUSH_WORLD` empty — the initial mount's
/// realize) the boot's own `enter` is still ambient, so a bare call is
/// already entered; nesting `enter` is a legal stack, so the ambient
/// fallback never double-books.
/// Make `world` the mounted world for a test that realizes without the
/// boot path, so callbacks that build later (a virtual grid's cells, from
/// the shim's microtask) enter it as they do in an app.
#[cfg(test)]
pub(crate) fn set_mounted_world_for_tests(world: Option<World>) {
    FLUSH_WORLD.with(|w| *w.borrow_mut() = world);
}

fn enter_mounted_world<R>(f: impl FnOnce() -> R) -> R {
    match FLUSH_WORLD.with(|w| w.borrow().clone()) {
        Some(world) => world.enter(f),
        None => f(),
    }
}

// ---------------------------------------------------------------------------
// Dispatch-site glue: author-callback wrappers
// ---------------------------------------------------------------------------
//
// Each helper wraps an author callback so that, AFTER the author code
// returns, one deduped flush microtask is queued. These are used by the
// callback-taking caps impls below — the precise dispatch-site glue the
// flush driver is built on (module docs, "Flush driver").

/// Wrap a zero-arg author callback (`on_press`, `on_dismiss`,
/// `on_activate`, image error, …).
fn flushing0(f: Rc<dyn Fn()>) -> Rc<dyn Fn()> {
    Rc::new(move || {
        f();
        schedule_flush();
    })
}

/// Wrap a one-value author callback (`on_change(String/bool/f32)`,
/// hover, focus …).
fn flushing1<A: 'static>(f: Rc<dyn Fn(A)>) -> Rc<dyn Fn(A)> {
    Rc::new(move |a| {
        f(a);
        schedule_flush();
    })
}

/// Wrap a key handler (`&KeyEvent -> KeyOutcome`; outcome passes
/// through so the backend's preventDefault decision is unchanged).
fn flushing_key(f: primitives::key::KeyDownHandler) -> primitives::key::KeyDownHandler {
    Rc::new(move |ev| {
        let outcome = f(ev);
        schedule_flush();
        outcome
    })
}

// ===========================================================================
// Host + capability-trait impls (the AllCaps bound on register_builtins is
// the compile gate)
// ===========================================================================

// ---------------------------------------------------------------------------
// Host — the structural seam
// ---------------------------------------------------------------------------

impl Host for WebBackend {
    type Node = web_glue::dom::Node;

    fn insert(&mut self, parent: &mut Self::Node, child: Self::Node) {
        let _t = crate::phase_timer::PhaseTimer::start("nc_insert");
        // An insert of a node already in the document moves it, which
        // drops its scrollers' offsets (`scroll_keep`).
        crate::scroll_keep::before_detach(&child);
        WebBackend::insert_impl(self, parent, child);
        crate::scroll_keep::after_attach();
        // A field whose `focus()` arrived before it was in the document
        // focuses once this attach lands (`pending_focus`).
        crate::pending_focus::node_attached();
    }

    fn insert_many(&mut self, parent: &mut Self::Node, children: Vec<Self::Node>) {
        let _t = crate::phase_timer::PhaseTimer::start("nc_insert_many");
        for child in &children {
            crate::scroll_keep::before_detach(child);
        }
        WebBackend::insert_many_impl(self, parent, children);
        crate::scroll_keep::after_attach();
        crate::pending_focus::node_attached();
    }

    fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, index: usize) {
        crate::scroll_keep::before_detach(&child);
        WebBackend::insert_at_impl(self, parent, child, index);
        crate::scroll_keep::after_attach();
        crate::pending_focus::node_attached();
    }

    /// Drop the closures of every listener the subtree's elements own.
    ///
    /// The DOM does not free a discarded subtree by itself: a listener
    /// registered for its element's lifetime usually holds a handle to that
    /// element (a press takes pointer capture on it, a scroll reads its
    /// offset), and a handle is a slot in the JS handle table, which is a
    /// GC root. Element, listener and closure then keep each other alive,
    /// and with them the whole detached subtree — every screen ever left,
    /// every virtual grid cell ever scrolled away.
    ///
    /// Tracked listeners go too: a styled node's teardown already drops
    /// them, an unstyled input's has nothing to run it.
    fn release_subtree(&mut self, node: &Self::Node) {
        crate::primitives::image::release_bytes_under(node);
        crate::drop_deferral::drop_released(web_glue::release_owned(node.as_ref()));
        self.release_tracked_listeners_under(node);
        crate::scroll_keep::released(node);
    }

    fn remove_child(&mut self, parent: &Self::Node, child: &Self::Node) {
        let _t = crate::phase_timer::PhaseTimer::start("nc_remove_child");
        crate::scroll_keep::before_detach(child);
        WebBackend::remove_child_impl(self, parent, child)
    }

    fn clear_children(&mut self, node: &Self::Node) {
        let _t = crate::phase_timer::PhaseTimer::start("nc_clear_children");
        crate::scroll_keep::before_detach_children(node);
        WebBackend::clear_children_impl(self, node)
    }

    fn create_anchor(&mut self) -> Self::Node {
        WebBackend::create_reactive_anchor_impl(self)
    }

    fn supports_splice(&self) -> bool {
        // Hydration gate: SSR renders with
        // `supports_child_splice() == false`, so the server DOM nests
        // every reactive region under a `display:contents` anchor.
        // Splicing during adoption would consume the SSR *anchor* as the
        // region's first content node — off by one tree level — and every
        // following sibling would mismatch (the `[hydrate] diverge`
        // remount cascade). Queried per region mount, so regions first
        // built after `finish` (which clears `is_hydrating`) splice as
        // usual. See `newcore_hydrate.rs`.
        !WebBackend::is_hydrating_impl(self)
            && WebBackend::supports_child_splice_impl(self)
    }
}

// ---------------------------------------------------------------------------
// App environment + lifecycle
// ---------------------------------------------------------------------------

impl caps::AppEnvOps for WebBackend {
    fn color_scheme(&self) -> ColorScheme {
        WebBackend::color_scheme_impl(self)
    }

    fn platform(&self) -> Platform {
        WebBackend::platform_impl(self)
    }

    fn url_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
        WebBackend::url_opener_impl(self)
    }

    fn url_in_place_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
        WebBackend::url_in_place_opener_impl(self)
    }

    fn fullscreen_setter(&self) -> Option<Rc<dyn Fn(bool)>> {
        WebBackend::fullscreen_setter_impl(self)
    }

    fn set_page_metadata(&mut self, meta: &PageMetadata) {
        crate::page_meta::apply(&self.doc, meta)
    }

    fn set_app_background(&mut self, color: &Tokenized<Color>) {
        WebBackend::set_app_background_impl(self, color)
    }

    fn set_scrollbar_theme(&mut self, thumb: &Tokenized<Color>, track: &Tokenized<Color>) {
        WebBackend::set_scrollbar_theme_impl(self, thumb, track)
    }

    fn set_keyboard_sink(&mut self, sink: Option<primitives::key::KeyboardSink>) {
        // Dispatch-site glue: app-level key listeners run author code, so
        // flush staged writes after each delivery (same as every other
        // native event entry).
        let sink = sink.map(|s| {
            let blur = s.clone();
            primitives::key::KeyboardSink::new(
                move |ev| {
                    let outcome = s.key(ev);
                    schedule_flush();
                    outcome
                },
                move || {
                    blur.focus_lost();
                    schedule_flush();
                },
            )
        });
        WebBackend::set_keyboard_sink_impl(self, sink)
    }

    fn set_pointer_sink(&mut self, sink: Option<runtime_shared::pointer_input::PointerSink>) {
        // Same dispatch-site glue as the keyboard: every delivery runs
        // author code (or flips `pointer_locked`), so flush after each.
        let sink = sink.map(|s| {
            let (lock, blur) = (s.clone(), s.clone());
            runtime_shared::pointer_input::PointerSink::new(
                move |ev| {
                    let outcome = s.event(ev);
                    schedule_flush();
                    outcome
                },
                move |locked| {
                    lock.lock_changed(locked);
                    schedule_flush();
                },
                move || {
                    blur.focus_lost();
                    schedule_flush();
                },
            )
        });
        WebBackend::set_pointer_sink_impl(self, sink)
    }

    fn set_pointer_lock(&mut self, locked: bool) {
        WebBackend::set_pointer_lock_impl(self, locked)
    }

    fn set_cursor_hidden(&mut self, hidden: bool) {
        WebBackend::set_cursor_hidden_impl(self, hidden)
    }
}

impl caps::LifecycleOps for WebBackend {
    fn finish(&mut self, root: Self::Node) {
        WebBackend::finish_impl(self, root)
    }

    fn is_hydrating(&self) -> bool {
        WebBackend::is_hydrating_impl(self)
    }

    fn hydrate_nav_outlet_reserve(&mut self, root: &Self::Node, base: &str) {
        #[cfg(feature = "hydrate")]
        WebBackend::hydrate_nav_outlet_reserve_impl(self, root, base);
        #[cfg(not(feature = "hydrate"))]
        let _ = (root, base);
    }

    fn hydrate_nav_screen_begin(&mut self, root: &Self::Node, base: &str) {
        #[cfg(feature = "hydrate")]
        WebBackend::hydrate_nav_screen_begin_impl(self, root, base);
        #[cfg(not(feature = "hydrate"))]
        let _ = (root, base);
    }

    fn hydrate_nav_screen_end(&mut self) {
        #[cfg(feature = "hydrate")]
        WebBackend::hydrate_nav_screen_end_impl(self);
    }
}

// ---------------------------------------------------------------------------
// View + input + pressable
// ---------------------------------------------------------------------------

impl caps::ViewOps for WebBackend {
    fn create_view(&mut self, a11y: &AccessibilityProps) -> Self::Node {
        let _t = crate::phase_timer::PhaseTimer::start("nc_create_view");
        WebBackend::create_view_impl(self, a11y)
    }

    fn make_view_handle(&self, node: &Self::Node) -> runtime_shared::ViewHandle {
        WebBackend::make_view_handle_impl(self, node)
    }

    /// The anchor's `id` (the same attribute SSR writes, so an adopted
    /// node keeps it): the browser's own `#name` handling — a fragment
    /// typed in the address bar, `:target` — finds the element.
    fn set_anchor(&mut self, node: &Self::Node, name: &str) {
        if let Some(el) = web_glue::JsCast::dyn_ref::<web_glue::dom::Element>(node) {
            let _ = el.set_attribute("id", name);
        }
    }

    /// CSS `scroll-margin-top`, so the browser's own jump to `#name` stops
    /// where the framework's does.
    fn set_scroll_margin_top(&mut self, node: &Self::Node, px: f32) {
        if let Some(el) = web_glue::JsCast::dyn_ref::<web_glue::dom::HtmlElement>(node) {
            let _ = el.style().set_property("scroll-margin-top", &format!("{px}px"));
        }
    }
}

impl caps::InputOps for WebBackend {
    fn install_touch_handler(&mut self, node: &Self::Node, handler: TouchHandler) {
        // Dispatch-site glue (module docs): flush after author code.
        let handler: TouchHandler = {
            let f = handler;
            Rc::new(move |ev| {
                let response = f(ev);
                schedule_flush();
                response
            })
        };
        WebBackend::install_touch_handler_impl(self, node, handler)
    }

    fn install_wheel_handler(&mut self, node: &Self::Node, handler: WheelHandler) {
        let handler: WheelHandler = {
            let f = handler;
            Rc::new(move |ev| {
                let response = f(ev);
                schedule_flush();
                response
            })
        };
        WebBackend::install_wheel_handler_impl(self, node, handler)
    }

    fn install_hover_handler(&mut self, node: &Self::Node, handler: HoverHandler) {
        WebBackend::install_hover_handler_impl(self, node, flushing1(handler))
    }

    fn install_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        WebBackend::install_focus_handler_impl(self, node, flushing1(handler))
    }

    fn mark_preserves_focus(&mut self, node: &Self::Node) {
        WebBackend::mark_preserves_focus_impl(self, node)
    }

    fn set_preserves_focus(&mut self, node: &Self::Node, preserve: bool) {
        crate::primitives::focus_retention::set(self, node, preserve)
    }

    fn set_focusable(&mut self, node: &Self::Node, focusable: bool) {
        crate::primitives::focusable::set_focusable(node, focusable)
    }

    fn install_key_handlers(
        &mut self,
        node: &Self::Node,
        down: Option<primitives::key::KeyDownHandler>,
        up: Option<runtime_shared::KeyUpHandler>,
    ) {
        crate::primitives::focusable::install_key_handlers(node, down.map(flushing_key), up.map(flushing_key))
    }

    fn install_text_handler(&mut self, node: &Self::Node, handler: runtime_shared::TextHandler) {
        let handler: runtime_shared::TextHandler = Rc::new(move |ev| {
            handler(ev);
            schedule_flush();
        });
        crate::primitives::focusable::install_text_handler(&self.doc, node, handler)
    }

    fn install_own_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        crate::primitives::focusable::install_own_focus_handler(node, flushing1(handler))
    }

    fn install_file_drop_handler(&mut self, node: &Self::Node, handler: FileDropHandler) {
        let handler: FileDropHandler = {
            let f = handler;
            Rc::new(move |ev| {
                let response = f(ev);
                schedule_flush();
                response
            })
        };
        WebBackend::install_file_drop_handler_impl(self, node, handler)
    }
}

impl caps::PressableOps for WebBackend {
    fn create_pressable(&mut self, on_click: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        WebBackend::create_pressable_impl(self, flushing0(on_click), a11y)
    }

    fn create_pressable_on_down(&mut self, on_press: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        WebBackend::create_pressable_on_down_impl(self, flushing0(on_press), a11y)
    }

    fn set_pressable_activation(
        &mut self,
        node: &Self::Node,
        on_press: Rc<dyn Fn()>,
        activation: runtime_shared::PressActivation,
    ) {
        crate::primitives::pressable::set_activation(node, flushing0(on_press), activation)
    }

    fn make_pressable_handle(&self, node: &Self::Node) -> runtime_shared::PressableHandle {
        WebBackend::make_pressable_handle_impl(self, node)
    }
}

// ---------------------------------------------------------------------------
// Text + button
// ---------------------------------------------------------------------------

impl caps::TextOps for WebBackend {
    fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
        crate::font_metrics::font_metrics(spec)
    }

    fn create_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        let _t = crate::phase_timer::PhaseTimer::start("nc_create_text");
        WebBackend::create_text_impl(self, content, a11y)
    }

    fn create_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
        WebBackend::create_styled_text_impl(self, runs, a11y)
    }

    // Web text is selectable by default; the inline `user-select: text`
    // keeps it selectable inside a `user-select: none` ancestor too.
    fn create_selectable_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        let node = WebBackend::create_text_impl(self, content, a11y);
        crate::primitives::text::mark_selectable(&node);
        node
    }

    fn create_selectable_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
        let node = WebBackend::create_styled_text_impl(self, runs, a11y);
        crate::primitives::text::mark_selectable(&node);
        node
    }

    fn set_text_selectable(&mut self, node: &Self::Node, selectable: bool) {
        if selectable {
            crate::primitives::text::mark_selectable(node)
        } else {
            crate::primitives::text::unmark_selectable(node)
        }
    }

    fn update_styled_text(&mut self, node: &Self::Node, runs: &[TextRun]) {
        WebBackend::update_styled_text_impl(self, node, runs)
    }

    fn set_text_link_handler(&mut self, node: &Self::Node, on_activate: Rc<dyn Fn(&str)>) {
        crate::primitives::text::set_link_handler(node, on_activate)
    }

    fn update_text(&mut self, node: &Self::Node, content: &str) {
        WebBackend::update_text_impl(self, node, content)
    }

    fn create_text_with_id(
        &mut self,
        content: &str,
        a11y: &AccessibilityProps,
    ) -> Option<(Self::Node, u32)> {
        WebBackend::create_text_with_id_impl(self, content, a11y)
    }

    fn update_text_by_id(&mut self, id: u32, content: String) {
        WebBackend::update_text_by_id_impl(self, id, content)
    }

    fn release_text_id(&mut self, id: u32) {
        WebBackend::release_text_id_impl(self, id)
    }

    fn supports_js_text_bindings(&self) -> bool {
        WebBackend::supports_js_text_bindings_impl(self)
    }

    fn register_reactive_text_binding(
        &mut self,
        text_id: u32,
        signal_ids: &[u64],
        template_parts: &[&str],
        initial_values: &[&str],
        stringifiers: &[Rc<dyn Fn() -> String>],
    ) {
        // Fold into the JS sid namespace — see
        // [`js_sid`]; must match the `notify_signal_text_js` delivery
        // fold or commits go to a key no binding subscribed.
        let folded: Vec<u64> = signal_ids.iter().map(|id| js_sid(*id)).collect();
        WebBackend::register_reactive_text_binding_impl(
            self,
            text_id,
            &folded,
            template_parts,
            initial_values,
            stringifiers,
        )
    }

    fn release_reactive_text_binding(&mut self, text_id: u32) {
        WebBackend::release_reactive_text_binding_impl(self, text_id)
    }

    /// String sibling of `StyleOps::notify_signal_value_js`: the
    /// vocabulary's per-signal TEXT notifier effect ships committed values
    /// here. World signals have no `Signal::set` hook to fire the
    /// `runtime_shared` notifier closure `register_reactive_text_binding`
    /// auto-installs, so this is the delivery path that keeps JS text
    /// bindings live.
    fn notify_signal_text_js(&mut self, signal_id: u64, value: &str) {
        // Ensure the dispatcher exists FIRST: the notifier's seeding
        // first-run happens BEFORE the first
        // `register_reactive_text_binding` (which is what normally
        // injects `text_bindings.js`), and shipping into a missing
        // `__idealystOnSignalChanged` panics (same rationale as
        // `notify_signal_value_js`'s ensure_class_bindings_shim).
        self.ensure_text_bindings_shim();
        self.ship_signal_change_to_js(js_sid(signal_id), value);
    }

    fn make_text_handle(&self, node: &Self::Node) -> runtime_shared::TextHandle {
        WebBackend::make_text_handle_impl(self, node)
    }
}

impl caps::ButtonOps for WebBackend {
    fn create_button(
        &mut self,
        label: &str,
        on_click: &Action,
        leading_icon: Option<&primitives::icon::IconData>,
        trailing_icon: Option<&primitives::icon::IconData>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: wrap the Action's runtime evaluator; the
        // serialization metadata passes through untouched.
        let on_click = Action {
            method: on_click.method,
            inputs: on_click.inputs.clone(),
            initial: on_click.initial.clone(),
            output: on_click.output,
            fire: flushing0(on_click.fire.clone()),
        };
        WebBackend::create_button_impl(self, label, &on_click, leading_icon, trailing_icon, a11y)
    }

    fn update_button_label(&mut self, node: &Self::Node, label: &str) {
        crate::primitives::button::update_label(node, label)
    }

    fn update_button_icons(
        &mut self,
        node: &Self::Node,
        leading_icon: Option<&primitives::icon::IconData>,
        trailing_icon: Option<&primitives::icon::IconData>,
    ) {
        crate::primitives::button::update_icons(self, node, leading_icon, trailing_icon)
    }

    fn make_button_handle(&self, node: &Self::Node) -> runtime_shared::ButtonHandle {
        WebBackend::make_button_handle_impl(self, node)
    }
}

// ---------------------------------------------------------------------------
// Image + icon + link
// ---------------------------------------------------------------------------

impl caps::ImageOps for WebBackend {
    fn create_image(&mut self, src: &str, alt: Option<&str>, a11y: &AccessibilityProps) -> Self::Node {
        WebBackend::create_image_impl(self, src, alt, a11y)
    }

    fn update_image_src(&mut self, node: &Self::Node, src: &str) {
        WebBackend::update_image_src_impl(self, node, src)
    }

    fn create_image_hinted(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
        hints: &runtime_shared::ImageHints,
    ) -> Self::Node {
        let node = crate::primitives::image::create_hinted(self, src, alt, hints);
        // As `create_image_impl`: `<img>` carries an implicit `role="img"`.
        crate::a11y::apply(&node, a11y, None);
        node
    }

    fn update_image_hints(&mut self, node: &Self::Node, hints: &runtime_shared::ImageHints) {
        crate::primitives::image::update_hints(self, node, hints)
    }

    /// The browser picks among `srcset` candidates itself (and knows the
    /// image's laid-out width, which the shared picker can only estimate).
    fn picks_image_candidates(&self) -> bool {
        true
    }

    fn create_image_bytes(
        &mut self,
        bytes: &runtime_shared::ImageBytes,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let node = crate::primitives::image::create_bytes(self, bytes, alt);
        // As `create_image_impl`: `<img>` carries an implicit `role="img"`.
        crate::a11y::apply(&node, a11y, None);
        node
    }

    fn update_image_bytes(&mut self, node: &Self::Node, bytes: &runtime_shared::ImageBytes) {
        crate::primitives::image::update_bytes(node, bytes)
    }

    fn update_image_alt(&mut self, node: &Self::Node, alt: Option<&str>) {
        WebBackend::update_image_alt_impl(self, node, alt)
    }

    fn install_image_load_handler(&mut self, node: &Self::Node, handler: ImageLoadHandler) {
        let handler: ImageLoadHandler = {
            let f = handler;
            Rc::new(move |ev| {
                f(ev);
                schedule_flush();
            })
        };
        WebBackend::install_image_load_handler_impl(self, node, handler)
    }

    fn install_image_error_handler(&mut self, node: &Self::Node, handler: ImageErrorHandler) {
        WebBackend::install_image_error_handler_impl(self, node, flushing0(handler))
    }
}

impl caps::IconOps for WebBackend {
    fn create_icon(
        &mut self,
        data: &primitives::icon::IconData,
        color: Option<&Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WebBackend::create_icon_impl(self, data, color, a11y)
    }

    fn update_icon_color(&mut self, node: &Self::Node, color: &Color) {
        WebBackend::update_icon_color_impl(self, node, color)
    }

    fn update_icon_data(&mut self, node: &Self::Node, data: &primitives::icon::IconData) {
        WebBackend::update_icon_data_impl(self, node, data)
    }

    fn update_icon_stroke(&mut self, node: &Self::Node, progress: f32) {
        WebBackend::update_icon_stroke_impl(self, node, progress)
    }

    fn animate_icon_stroke(
        &mut self,
        node: &Self::Node,
        from: f32,
        to: f32,
        duration_ms: u32,
        easing: Easing,
        infinite: bool,
        autoreverses: bool,
    ) {
        WebBackend::animate_icon_stroke_impl(
            self,
            node,
            from,
            to,
            duration_ms,
            easing,
            infinite,
            autoreverses,
        )
    }
}

impl caps::LinkOps for WebBackend {
    fn create_link(
        &mut self,
        config: primitives::link::LinkConfig,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: link activation dispatches navigation
        // (stages nav-queue tick signals).
        let mut config = config;
        config.on_activate = flushing0(config.on_activate.clone());
        WebBackend::create_link_impl(self, config, a11y)
    }

    fn update_link_url(&mut self, node: &Self::Node, url: &str) {
        WebBackend::update_link_url_impl(self, node, url)
    }

    fn update_link_new_tab(&mut self, node: &Self::Node, new_tab: bool) {
        crate::primitives::link::update_new_tab(node, new_tab)
    }

    fn make_link_handle(&self, node: &Self::Node) -> primitives::link::LinkHandle {
        WebBackend::make_link_handle_impl(self, node)
    }
}

// ---------------------------------------------------------------------------
// Form widgets
// ---------------------------------------------------------------------------

impl caps::TextInputOps for WebBackend {
    fn create_text_input(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        on_blur: Option<primitives::text_input::BlurHandler>,
        secure: bool,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WebBackend::create_text_input_impl(
            self,
            initial_value,
            placeholder,
            flushing1(on_change),
            on_key_down.map(flushing_key),
            on_blur.map(|f| -> primitives::text_input::BlurHandler {
                Rc::new(move || {
                    let outcome = f();
                    schedule_flush();
                    outcome
                })
            }),
            secure,
            a11y,
        )
    }

    fn update_text_input_value(&mut self, node: &Self::Node, value: &str) {
        WebBackend::update_text_input_value_impl(self, node, value)
    }

    fn update_text_input_secure(&mut self, node: &Self::Node, secure: bool) {
        WebBackend::update_text_input_secure_impl(self, node, secure)
    }

    fn update_text_input_keyboard(
        &mut self,
        node: &Self::Node,
        keyboard: primitives::text_input::KeyboardKind,
    ) {
        WebBackend::update_text_input_keyboard_impl(self, node, keyboard)
    }

    fn update_text_input_return_key(&mut self, node: &Self::Node, key: primitives::text_input::ReturnKey) {
        WebBackend::update_text_input_return_key_impl(self, node, key)
    }

    fn set_text_input_focus_handler(&mut self, node: &Self::Node, handler: Rc<dyn Fn(bool)>) {
        WebBackend::set_text_input_focus_handler_impl(self, node, flushing1(handler))
    }

    fn update_text_input_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        WebBackend::update_placeholder_color_impl(self, node, color)
    }

    fn update_text_area_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        WebBackend::update_placeholder_color_impl(self, node, color)
    }

    fn update_text_input_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        WebBackend::update_text_input_placeholder_impl(self, node, placeholder)
    }

    fn create_text_area(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WebBackend::create_text_area_impl(
            self,
            initial_value,
            placeholder,
            wrap,
            min_rows,
            max_rows,
            flushing1(on_change),
            on_key_down.map(flushing_key),
            a11y,
        )
    }

    fn update_text_area_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        crate::primitives::text_area::update_placeholder(node, placeholder)
    }

    fn update_text_area_layout(&mut self, node: &Self::Node, wrap: bool, min_rows: Option<u32>, max_rows: Option<u32>) {
        crate::primitives::text_area::update_layout(node, wrap, min_rows, max_rows)
    }

    fn update_text_area_value(&mut self, node: &Self::Node, value: &str) {
        WebBackend::update_text_area_value_impl(self, node, value)
    }

    fn set_text_input_paste_handler(&mut self, node: &Self::Node, handler: runtime_shared::PasteHandler) {
        let handler: runtime_shared::PasteHandler = Rc::new(move |e| {
            handler(e);
            schedule_flush();
        });
        crate::primitives::paste::install(self, node, handler);
    }

    fn set_text_area_selection_listener(&mut self, node: &Self::Node, listener: Rc<dyn Fn(usize, usize)>) {
        let listener: Rc<dyn Fn(usize, usize)> = Rc::new(move |a, b| {
            listener(a, b);
            schedule_flush();
        });
        crate::primitives::text_area::set_selection_listener(self, node, listener);
    }

    fn make_text_input_handle(&self, node: &Self::Node) -> primitives::text_input::TextInputHandle {
        WebBackend::make_text_input_handle_impl(self, node)
    }

    fn make_text_area_handle(&self, node: &Self::Node) -> primitives::text_area::TextAreaHandle {
        WebBackend::make_text_area_handle_impl(self, node)
    }
}

impl caps::ToggleOps for WebBackend {
    fn create_toggle(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WebBackend::create_toggle_impl(self, initial_value, flushing1(on_change), a11y)
    }

    fn update_toggle_value(&mut self, node: &Self::Node, value: bool) {
        WebBackend::update_toggle_value_impl(self, node, value)
    }
}

impl caps::SliderOps for WebBackend {
    fn create_slider(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WebBackend::create_slider_impl(
            self,
            initial_value,
            min,
            max,
            step,
            flushing1(on_change),
            a11y,
        )
    }

    fn update_slider_range(&mut self, node: &Self::Node, min: f32, max: f32, step: Option<f32>) {
        crate::primitives::slider::update_range(node, min, max, step)
    }

    fn update_slider_value(&mut self, node: &Self::Node, value: f32) {
        WebBackend::update_slider_value_impl(self, node, value)
    }
}

impl caps::ActivityIndicatorOps for WebBackend {
    fn create_activity_indicator(
        &mut self,
        size: primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<&Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WebBackend::create_activity_indicator_impl(self, size, color, a11y)
    }

    fn update_activity_indicator_color(&mut self, node: &Self::Node, color: Option<&Color>) {
        crate::primitives::activity_indicator::update_color(node, color)
    }

    fn update_activity_indicator_size(
        &mut self,
        node: &Self::Node,
        size: primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        WebBackend::update_activity_indicator_size_impl(self, node, size)
    }
}

// ---------------------------------------------------------------------------
// Scroll + safe area + virtualizer
// ---------------------------------------------------------------------------

impl caps::ScrollOps for WebBackend {
    fn create_scroll_view(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: on_scroll fires per scroll event; the
        // flush microtask is deduped so a burst costs one commit.
        let on_scroll = on_scroll.map(|f| -> Rc<dyn Fn(f32, f32)> {
            Rc::new(move |x, y| {
                f(x, y);
                schedule_flush();
            })
        });
        WebBackend::create_scroll_view_impl(self, axis, on_scroll, a11y)
    }

    fn observe_scroll_end(
        &mut self,
        node: &Self::Node,
        horizontal: bool,
        threshold: f32,
        on_end: Rc<dyn Fn()>,
    ) {
        WebBackend::observe_scroll_end_impl(self, node, horizontal, threshold, on_end)
    }

    fn update_scroll_end_threshold(&mut self, node: &Self::Node, px: f32) {
        crate::primitives::scroll_view::set_end_threshold(node, px)
    }

    fn node_scroll(&self, node: &Self::Node) -> (f32, f32) {
        WebBackend::node_scroll_impl(self, node)
    }

    fn set_node_scroll(&mut self, node: &Self::Node, x: f32, y: f32) {
        WebBackend::set_node_scroll_impl(self, node, x, y)
    }

    fn make_scroll_view_handle(&self, node: &Self::Node) -> primitives::scroll_view::ScrollViewHandle {
        WebBackend::make_scroll_view_handle_impl(self, node)
    }

    fn apply_scroll_view_bounces(&mut self, node: &Self::Node, bounces: bool) {
        WebBackend::apply_scroll_view_bounces_impl(self, node, bounces)
    }

    /// CSS `scroll-padding-top` (the sticky-header band), so the
    /// browser's own jump to `#name` agrees with the framework's.
    fn set_scroll_padding_top(&mut self, node: &Self::Node, px: f32) {
        if let Some(el) = web_glue::JsCast::dyn_ref::<web_glue::dom::HtmlElement>(node) {
            let _ = el.style().set_property("scroll-padding-top", &format!("{px}px"));
        }
    }
}

impl caps::SafeAreaOps for WebBackend {
    fn mark_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
        crate::keyboard_source::register(node.as_ref(), avoid);
    }

    fn update_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
        crate::keyboard_source::update(node.as_ref(), avoid);
    }
}

impl caps::GridOps for WebBackend {
    fn create_virtual_grid(
        &mut self,
        callbacks: primitives::virtual_grid::GridCallbacks<Self::Node>,
        overscan: runtime_shared::primitives::virtual_grid::GridOverscan,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue, same shape as `create_virtualizer`:
        // mount/release run author render closures and scope cleanups
        // (which may stage writes) from the backend's own scroll
        // handling, and additionally run WORLD-ENTERED — `mount_cell`
        // realizes, which is creation-side work that aborts outside
        // `World::enter`. The size/count/key closures are pure reads
        // and stay unwrapped.
        let primitives::virtual_grid::GridCallbacks {
            col_count,
            row_count,
            col_width,
            row_height,
            cell_key,
            mount_cell,
            release_cell,
            on_scroll,
        } = callbacks;
        let callbacks = primitives::virtual_grid::GridCallbacks {
            col_count,
            row_count,
            col_width,
            row_height,
            cell_key,
            mount_cell: {
                let f = mount_cell;
                Rc::new(move |c, r| {
                    let mounted = enter_mounted_world(|| f(c, r));
                    schedule_flush();
                    mounted
                })
            },
            release_cell: {
                let f = release_cell;
                Rc::new(move |scope_id| {
                    enter_mounted_world(|| f(scope_id));
                    schedule_flush();
                })
            },
            on_scroll: on_scroll.map(|f| -> Rc<dyn Fn(f32, f32)> {
                Rc::new(move |x, y| {
                    f(x, y);
                    schedule_flush();
                })
            }),
        };
        let node = crate::primitives::virtual_grid::create(self, callbacks, overscan);
        crate::a11y::apply(&node, a11y, Some(runtime_shared::accessibility::Role::List));
        // A grid that is a table gives its rows and cells their roles too.
        if a11y.role == Some(runtime_shared::accessibility::Role::Table) {
            crate::primitives::virtual_grid::set_table(self, &node);
        }
        node
    }

    fn set_virtual_grid_frozen(
        &mut self,
        node: &Self::Node,
        frozen: primitives::virtual_grid::FrozenPanes,
    ) {
        crate::primitives::virtual_grid::set_frozen(self, node, frozen)
    }

    fn set_virtual_grid_recycling(
        &mut self,
        node: &Self::Node,
        recycling: primitives::virtual_grid::GridRecycling,
    ) {
        // A rebind writes a signal (mounted world ambient); the flush it
        // schedules is a microtask, which runs after the shim's scroll task
        // and before the browser paints — so a reused cell never draws its
        // old row in its new place.
        let f = recycling.rebind_cell;
        let recycling = primitives::virtual_grid::GridRecycling {
            reuse_class: recycling.reuse_class,
            rebind_cell: Rc::new(move |scope, c, r| {
                enter_mounted_world(|| f(scope, c, r));
                schedule_flush();
            }),
        };
        crate::primitives::virtual_grid::set_recycling(self, node, recycling)
    }

    fn virtual_grid_data_changed(&mut self, node: &Self::Node) {
        crate::primitives::virtual_grid::data_changed(self, node)
    }

    fn release_virtual_grid(&mut self, node: &Self::Node) {
        crate::primitives::virtual_grid::release(self, node)
    }

    fn make_virtual_grid_handle(
        &self,
        node: &Self::Node,
    ) -> primitives::virtual_grid::VirtualGridHandle {
        crate::primitives::virtual_grid::make_handle(node)
    }
}

impl caps::VirtualizerOps for WebBackend {
    fn create_virtualizer(
        &mut self,
        callbacks: VirtualizerCallbacks<Self::Node>,
        overscan: f32,
        layout: primitives::virtualizer::VirtualLayout,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: mount/release run author render closures
        // and scope cleanups (which may stage writes) from the
        // backend's own scroll handling; measured-size reports feed the
        // handler's layout cache. item_count/item_key/item_size are
        // pure reads and stay unwrapped.
        //
        // mount/release additionally run WORLD-ENTERED
        // (`enter_mounted_world`): `mount_item` realizes the row —
        // creation-side work (`theme_ctx` → `inject::<ThemeCtx>`) that
        // aborts outside `World::enter` (the flat_list-renders-zero-rows
        // bug); `release_item` drops the row scope, whose cleanups also
        // need the world ambient.
        let VirtualizerCallbacks {
            item_count,
            item_key,
            item_size,
            measure_sizes,
            mount_item,
            release_item,
            set_measured_size,
            on_scroll,
            item_changed,
        } = callbacks;
        let callbacks = VirtualizerCallbacks {
            item_count,
            item_key,
            item_size,
            measure_sizes,
            mount_item: {
                let f = mount_item;
                Rc::new(move |i| {
                    let mounted = enter_mounted_world(|| f(i));
                    schedule_flush();
                    mounted
                })
            },
            release_item: {
                let f = release_item;
                Rc::new(move |scope_id| {
                    enter_mounted_world(|| f(scope_id));
                    schedule_flush();
                })
            },
            set_measured_size: {
                let f = set_measured_size;
                Rc::new(move |key, size| {
                    f(key, size);
                    schedule_flush();
                })
            },
            // Author scroll observer — same dispatch-site glue as
            // `create_scroll_view`'s `on_scroll` (stage writes, then
            // flush). Stays `None` when unset so the impl can skip
            // installing scroll observation entirely.
            on_scroll: on_scroll.map(|f| -> Rc<dyn Fn(f32, f32)> {
                Rc::new(move |x, y| {
                    f(x, y);
                    schedule_flush();
                })
            }),
            // Pure read (like `item_key`): no world entry, no flush.
            item_changed,
        };
        WebBackend::create_virtualizer_impl(self, callbacks, overscan, layout, a11y)
    }

    fn update_virtualizer_layout(
        &mut self,
        node: &Self::Node,
        overscan: f32,
        layout: primitives::virtualizer::VirtualLayout,
    ) {
        crate::primitives::virtualizer::set_layout(self, node, overscan, layout)
    }

    fn update_virtualizer_start_threshold(&mut self, node: &Self::Node, px: f32) {
        crate::primitives::virtualizer::set_start_threshold(self, node, px)
    }

    fn configure_virtualizer_anchor(
        &mut self,
        node: &Self::Node,
        anchor: primitives::virtualizer_anchor::VirtualizerAnchor,
    ) {
        // Dispatch-site glue, like `on_scroll`: the observers are author
        // callbacks fired from the shim's scroll handling; stage, then
        // flush.
        let anchor = primitives::virtualizer_anchor::VirtualizerAnchor {
            on_start_reached: anchor.on_start_reached.map(|f| -> Rc<dyn Fn()> {
                Rc::new(move || {
                    f();
                    schedule_flush();
                })
            }),
            on_at_end: anchor.on_at_end.map(|f| -> Rc<dyn Fn(bool)> {
                Rc::new(move |v| {
                    f(v);
                    schedule_flush();
                })
            }),
            ..anchor
        };
        crate::primitives::virtualizer::configure_anchor(self, node, anchor)
    }

    fn set_virtualizer_content_inset(
        &mut self,
        node: &Self::Node,
        inset: primitives::virtualizer::ContentInset,
    ) {
        crate::primitives::virtualizer::set_content_inset(self, node, inset)
    }

    fn virtualizer_data_changed(&mut self, node: &Self::Node) {
        WebBackend::virtualizer_data_changed_impl(self, node)
    }

    fn release_virtualizer(&mut self, node: &Self::Node) {
        WebBackend::release_virtualizer_impl(self, node)
    }

    fn make_virtualizer_handle(
        &self,
        node: &Self::Node,
    ) -> primitives::virtualizer::VirtualizerHandle {
        crate::primitives::virtualizer::make_handle(node)
    }
}

// ---------------------------------------------------------------------------
// Graphics + portal + presence + navigator
// ---------------------------------------------------------------------------

impl caps::GraphicsOps for WebBackend {
    fn create_graphics(
        &mut self,
        on_ready: primitives::graphics::OnReady,
        on_resize: primitives::graphics::OnResize,
        on_lost: primitives::graphics::OnLost,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: surface lifecycle callbacks run author
        // code (draw-scene setup that creates/sets signals).
        let on_ready: primitives::graphics::OnReady = {
            let mut f = on_ready;
            Box::new(move |ev| {
                f(ev);
                schedule_flush();
            })
        };
        let on_resize: primitives::graphics::OnResize = {
            let mut f = on_resize;
            Box::new(move |ev| {
                f(ev);
                schedule_flush();
            })
        };
        let on_lost: primitives::graphics::OnLost = {
            let mut f = on_lost;
            Box::new(move || {
                f();
                schedule_flush();
            })
        };
        WebBackend::create_graphics_impl(self, on_ready, on_resize, on_lost, a11y)
    }

    fn release_graphics(&mut self, node: &Self::Node) {
        WebBackend::release_graphics_impl(self, node)
    }

    fn make_graphics_handle(&self, node: &Self::Node) -> primitives::graphics::GraphicsHandle {
        WebBackend::make_graphics_handle_impl(self, node)
    }
}

impl caps::PortalOps for WebBackend {
    fn create_portal(
        &mut self,
        target: primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        trap_focus: bool,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: backdrop click / Escape dismissal runs
        // the author's on_dismiss.
        let on_dismiss = on_dismiss.map(flushing0);
        WebBackend::create_portal_impl(self, target, on_dismiss, trap_focus, a11y)
    }

    fn release_portal(&mut self, node: &Self::Node) {
        WebBackend::release_portal_impl(self, node)
    }

    fn update_portal_target(&mut self, node: &Self::Node, target: primitives::portal::PortalTarget) {
        crate::primitives::portal::update_target(self, node, target)
    }

    fn update_portal_trap_focus(&mut self, node: &Self::Node, trap_focus: bool) {
        crate::primitives::portal::update_trap_focus(self, node, trap_focus)
    }

    fn set_portal_hidden(&mut self, node: &Self::Node, hidden: bool) {
        crate::primitives::portal::set_hidden(self, node, hidden)
    }

    fn portal_focus_release(&self, node: &Self::Node) -> Option<Box<dyn FnOnce()>> {
        Some(crate::primitives::portal::focus_release(node))
    }

    fn save_focus(&self) -> Option<Box<dyn std::any::Any>> {
        crate::focus_restore::save()
    }

    fn restore_focus(&self, saved: Box<dyn std::any::Any>) -> bool {
        crate::focus_restore::restore(saved)
    }

    fn make_portal_handle(&self, node: &Self::Node) -> primitives::portal::PortalHandle {
        WebBackend::make_portal_handle_impl(self, node)
    }
}

impl caps::PresenceOps for WebBackend {

    fn apply_presence(
        &mut self,
        node: &Self::Node,
        state: primitives::presence::PresenceState,
        transition: Option<(u32, Easing)>,
    ) {
        WebBackend::apply_presence_impl(self, node, state, transition)
    }
}

impl caps::NavigatorOps for WebBackend {
    // Every method keeps the caps trait default: the vocabulary's
    // navigator handler mounts navigators over `ViewOps`/`LifecycleOps`
    // and folds screen chrome itself, so nothing calls these on web.
    // Native push / header chrome, if web ever needs it, belongs in a
    // scene-`Registry` extension, not in this cap.
}

// ---------------------------------------------------------------------------
// External + document
// ---------------------------------------------------------------------------

impl caps::ExternalOps for WebBackend {
    fn create_external(
        &mut self,
        type_id: TypeId,
        type_name: &'static str,
        payload: &Rc<dyn Any>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WebBackend::create_external_impl(self, type_id, type_name, payload, a11y)
    }

    fn release_external(&mut self, node: &Self::Node) {
        WebBackend::release_external_impl(self, node)
    }
}

impl caps::DocumentOps for WebBackend {
    fn create_element(&mut self, tag: &str) -> Self::Node {
        WebBackend::create_element_impl(self, tag)
    }

    fn attach_html_id(&self, node: &Self::Node, id: &str) {
        WebBackend::attach_html_id_impl(self, node, id)
    }

    fn attach_html_class(&self, node: &Self::Node, class: &str) {
        WebBackend::attach_html_class_impl(self, node, class)
    }

    fn detach_html_class(&self, node: &Self::Node, class: &str) {
        WebBackend::detach_html_class_impl(self, node, class)
    }

    fn attach_html_style(&self, node: &Self::Node, prop: &str, value: &str) {
        WebBackend::attach_html_style_impl(self, node, prop, value)
    }

    fn attach_html_attribute(&self, node: &Self::Node, name: &str, value: &str) {
        WebBackend::attach_html_attribute_impl(self, node, name, value)
    }
}

// ---------------------------------------------------------------------------
// Style + assets
// ---------------------------------------------------------------------------

impl caps::StyleOps for WebBackend {
    fn apply_style(&mut self, node: &Self::Node, style: &Rc<StyleRules>) {
        let _t = crate::phase_timer::PhaseTimer::start("nc_apply_style");
        WebBackend::apply_style_impl(self, node, style)
    }

    fn apply_inline_style(&mut self, node: &Self::Node, style: &Rc<StyleRules>) {
        let _t = crate::phase_timer::PhaseTimer::start("nc_apply_inline_style");
        WebBackend::apply_inline_style_impl(self, node, style)
    }

    fn mint_style_class(&mut self, style: &Rc<StyleRules>) -> Option<String> {
        WebBackend::mint_style_class_impl(self, style)
    }

    fn mint_class_for_app(&mut self, app: &StyleApplication) -> Option<String> {
        let _t = crate::phase_timer::PhaseTimer::start("nc_mint_class_for_app");
        WebBackend::mint_class_for_app_impl(self, app)
    }

    fn apply_styled_states(
        &mut self,
        node: &Self::Node,
        base: &Rc<StyleRules>,
        overlays: &[(StateBits, Rc<StyleRules>)],
    ) {
        WebBackend::apply_styled_states_impl(self, node, base, overlays)
    }

    fn apply_styled_variants(
        &mut self,
        node: &Self::Node,
        base: &Rc<StyleRules>,
        state_overlays: &[(StateBits, Rc<StyleRules>)],
        breakpoint_overlays: &[(Breakpoint, Rc<StyleRules>)],
        container_overlays: &[(f32, Rc<StyleRules>)],
    ) {
        let _t = crate::phase_timer::PhaseTimer::start("nc_apply_styled_variants");
        WebBackend::apply_styled_variants_impl(
            self,
            node,
            base,
            state_overlays,
            breakpoint_overlays,
            container_overlays,
        )
    }

    fn mark_container(&mut self, node: &Self::Node) {
        WebBackend::mark_container_impl(self, node)
    }

    fn handles_states_natively(&self) -> bool {
        WebBackend::handles_states_natively_impl(self)
    }

    // CSS keeps `vw`/`vh`/… live against the window itself.
    fn resolves_viewport_units_itself(&self) -> bool {
        true
    }

    /// CSS inheritance and the document reset supply an unstyled text's
    /// colour and font.
    fn keeps_own_text_defaults(&self) -> bool {
        true
    }

    fn token_updates_propagate_via_cascade(&self) -> bool {
        WebBackend::token_updates_propagate_via_cascade_impl(self)
    }

    /// The browser draws text at the OS text size itself: each text length
    /// lowers to `calc(<px> * var(--iy-ts, 1))` (`css::TEXT_SCALE_VAR`), so
    /// styles arrive at their designed size and the factor arrives once.
    fn scales_text_itself(&self) -> bool {
        true
    }

    fn apply_text_scale(&mut self, factor: f32) {
        WebBackend::apply_text_scale_impl(self, factor)
    }

    fn register_stylesheet(&mut self, rules: &[Rc<StyleRules>]) {
        WebBackend::register_stylesheet_impl(self, rules)
    }

    fn unregister_stylesheet(&mut self, rules: &[Rc<StyleRules>]) {
        WebBackend::unregister_stylesheet_impl(self, rules)
    }

    fn install_tokens(&mut self, tokens: &[TokenEntry]) {
        WebBackend::install_tokens_impl(self, tokens)
    }

    fn update_tokens(&mut self, tokens: &[TokenEntry]) {
        WebBackend::update_tokens_impl(self, tokens)
    }

    fn on_node_unstyled(&mut self, node: &Self::Node) {
        let _t = crate::phase_timer::PhaseTimer::start("nc_on_node_unstyled");
        WebBackend::on_node_unstyled_impl(self, node)
    }

    fn attach_states(&mut self, node: &Self::Node, setter: Rc<dyn Fn(StateBits, bool)>) {
        // Dispatch-site glue: hover/press/focus state flips can stage
        // writes when the style path routes states through signals.
        // (Web resolves states via CSS pseudo-classes, so this is
        // rarely exercised — wrapped for uniformity.)
        let setter: Rc<dyn Fn(StateBits, bool)> = {
            let f = setter;
            Rc::new(move |bits, on| {
                f(bits, on);
                schedule_flush();
            })
        };
        WebBackend::attach_states_impl(self, node, setter)
    }

    fn set_disabled(&mut self, node: &Self::Node, disabled: bool) {
        WebBackend::set_disabled_impl(self, node, disabled)
    }

    fn supports_preminted_styles(&self) -> bool {
        WebBackend::supports_preminted_styles_impl(self)
    }

    fn apply_default_text_font(&mut self, font: Option<&FontFamily>) {
        WebBackend::apply_default_text_font_impl(self, font)
    }

    fn supports_js_class_bindings(&self) -> bool {
        WebBackend::supports_js_class_bindings_impl(self)
    }

    fn register_reactive_class_binding(
        &mut self,
        node: &Self::Node,
        signal_id: u64,
        values: &[u32],
        classes: &[&str],
        value_reader: Rc<dyn Fn() -> u32>,
    ) -> u32 {
        // Folded into the JS sid namespace — see [`js_sid`]; must
        // match the `notify_signal_value_js` delivery fold.
        WebBackend::register_reactive_class_binding_impl(
            self,
            node,
            js_sid(signal_id),
            values,
            classes,
            value_reader,
        )
    }

    fn release_reactive_class_binding(&mut self, binding_id: u32) {
        WebBackend::release_reactive_class_binding_impl(self, binding_id)
    }

    fn notify_signal_value_js(&mut self, signal_id: u64, value: u32) {
        // The vocabulary's per-signal notifier effect ships world-signal
        // commits here; JS fans out to every bound node
        // (`__idealystOnSignalChanged`). Ensure the shim exists — the
        // notifier's seeding first-run happens BEFORE the first
        // `register_reactive_class_binding` (which is what normally
        // injects it), and shipping into a missing dispatcher panics.
        self.ensure_class_bindings_shim();
        self.ship_signal_change_to_js(js_sid(signal_id), &value.to_string());
    }
}

impl caps::AssetOps for WebBackend {
    fn register_asset(&mut self, id: AssetId, kind: AssetTag, source: &AssetSource) {
        WebBackend::register_asset_impl(self, id, kind, source)
    }

    fn unregister_asset(&mut self, id: AssetId, kind: AssetTag) {
        WebBackend::unregister_asset_impl(self, id, kind)
    }

    fn register_typeface(
        &mut self,
        id: TypefaceId,
        family_name: &str,
        faces: &[TypefaceFace],
        fallback: SystemFallback,
    ) {
        WebBackend::register_typeface_impl(self, id, family_name, faces, fallback)
    }

    fn unregister_typeface(&mut self, id: TypefaceId) {
        WebBackend::unregister_typeface_impl(self, id)
    }
}

// ---------------------------------------------------------------------------
// A11y + animation + introspection
// ---------------------------------------------------------------------------

impl caps::A11yOps for WebBackend {
    fn update_accessibility(
        &mut self,
        node: &Self::Node,
        a11y: &AccessibilityProps,
        inferred_role: Option<Role>,
    ) {
        WebBackend::update_accessibility_impl(self, node, a11y, inferred_role)
    }

    fn announce_for_accessibility(&mut self, msg: &str, priority: LiveRegionPriority) {
        WebBackend::announce_for_accessibility_impl(self, msg, priority)
    }
}

impl caps::AnimationOps for WebBackend {
    fn set_animated_f32(&mut self, node: &Self::Node, prop: AnimProp, value: f32) {
        WebBackend::set_animated_f32_impl(self, node, prop, value)
    }

    fn set_animated_color(&mut self, node: &Self::Node, prop: AnimProp, value: [f32; 4]) {
        WebBackend::set_animated_color_impl(self, node, prop, value)
    }
}

// Gated on `robot`, like the modules backing it: this is the diagnostic surface
// the Robot bridge reads, and none of it can run in a release app (nothing dials
// the bridge). On web that weight is a WASM BUNDLE the browser downloads, so
// carrying the `getComputedStyle` reader and the boundary-marking set in a
// production build is bytes shipped to every user for a feature they cannot
// reach. With the feature off the trait's defaults apply — `supports_* -> false`
// and `None` — which is the truthful answer for such a build.
impl caps::IntrospectionOps for WebBackend {
    #[cfg(feature = "robot")]
    fn style_transition_active(&self, node: &Self::Node) -> bool {
        crate::introspect_reads::style_transition_active(node)
    }

    #[cfg(feature = "robot")]
    fn supports_native_introspection(&self) -> bool {
        WebBackend::supports_native_introspection_impl(self)
    }

    #[cfg(feature = "robot")]
    fn introspect_native(&self, node: &Self::Node) -> Option<NativeNode> {
        WebBackend::introspect_native_impl(self, node)
    }

    #[cfg(feature = "robot")]
    fn note_introspection_root(&self, node: &Self::Node) {
        WebBackend::note_introspection_root_impl(self, node)
    }

    #[cfg(feature = "robot")]
    fn is_shown(&self, node: &Self::Node) -> Option<bool> {
        crate::introspect::is_shown(node)
    }

    #[cfg(feature = "robot")]
    fn is_focused(&self, node: &Self::Node) -> Option<bool> {
        Some(crate::introspect::is_focused(&self.doc, node))
    }

    #[cfg(feature = "robot")]
    fn content_clip(&self, node: &Self::Node) -> Option<caps::ContentClip> {
        crate::introspect::content_clip(node)
    }

    #[cfg(feature = "robot")]
    fn scroll_port(&self, node: &Self::Node, target: caps::ScrollTarget) -> Option<caps::ScrollPort> {
        crate::introspect_reads::scroll_port(node, target)
    }

    #[cfg(feature = "robot")]
    fn set_scroll_offset(
        &self,
        node: &Self::Node,
        target: caps::ScrollTarget,
        x: f32,
        y: f32,
    ) -> Option<caps::NativeInjection> {
        crate::introspect_reads::set_scroll_offset(node, target, x, y)
    }

    #[cfg(feature = "robot")]
    fn keyboard_kind(&self, node: &Self::Node) -> Option<runtime_shared::primitives::text_input::KeyboardKind> {
        crate::introspect_reads::keyboard_kind(node)
    }

    #[cfg(feature = "robot")]
    fn computed_style(&self, node: &Self::Node) -> Option<caps::ResolvedStyle> {
        crate::introspect_reads::computed_style(node)
    }

    #[cfg(feature = "robot")]
    fn hit_contains(&self, node: &Self::Node, x: f32, y: f32) -> Option<bool> {
        crate::introspect::hit_contains(node, x, y)
    }

    #[cfg(feature = "robot")]
    fn native_pointer(&self, _node: &Self::Node, steps: &[caps::PointerStep]) -> Option<caps::NativeInjection> {
        Some(crate::introspect::native_pointer(steps))
    }

    #[cfg(feature = "robot")]
    fn native_key(&self, _node: &Self::Node, press: &caps::KeyPress) -> Option<caps::NativeInjection> {
        Some(crate::native_key::native_key(press))
    }

    #[cfg(feature = "robot")]
    fn shortcut_modifier_is_meta(&self) -> bool {
        crate::native_key::shortcut_modifier_is_meta()
    }

    // Geometry: the same DOM measurements a view ref's `frame()` and
    // overlay anchoring already use (`WebViewOps`). Unwired, the robot's
    // `get_frame` / `get_absolute_frame` answered `null` on web and the
    // Inspector's element highlight had nothing to draw around.
    #[cfg(feature = "robot")]
    fn frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        runtime_shared::ViewOps::frame(&crate::WebViewOps, node as &dyn Any)
    }

    // In every build, not only robot ones: in-page anchors (`nav_anchor`)
    // measure the anchor against its scroller with it, and gated it left
    // `navigate("#name")` a no-op in shipped apps
    // (`anchor_tests::anchor_writes_id_and_offsets_and_navigate_scrolls_to_it`).
    fn absolute_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        runtime_shared::ViewOps::absolute_frame(&crate::WebViewOps, node as &dyn Any)
    }
}

// ---------------------------------------------------------------------------
// Batch + wire bindings
// ---------------------------------------------------------------------------

impl caps::BatchOps for WebBackend {
    fn supports_batched_repeat(&self) -> bool {
        WebBackend::supports_batched_repeat_impl(self)
    }

    fn execute_batch(&mut self, batch: BackendBatch) -> Vec<Self::Node> {
        WebBackend::execute_batch_impl(self, batch)
    }

    fn execute_batch_with_attach(
        &mut self,
        batch: BackendBatch,
        parent: &mut Self::Node,
        attach_locals: &[u32],
    ) -> Vec<Self::Node> {
        WebBackend::execute_batch_with_attach_impl(self, batch, parent, attach_locals)
    }
}

impl caps::WireBindingOps for WebBackend {
}

// ===========================================================================
// Browser-side tests (the crate's only test seam — they need a real DOM,
// so there is no native-Rust test path). Run them as
// tests.rs's module docs describe (`cargo test --target
// wasm32-unknown-unknown` with a matching CHROMEDRIVER; not `wasm-pack
// test`, which bypasses the repo's wasm32 test runner).
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_vocabulary::{button, text, toggle, view};
    use runtime_world::signal;
    use web_glue::{JsCast, JsValue};
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    /// Recreate a fresh `#app` mount point (same shape as tests.rs's
    /// helper — duplicated because that one is `#[cfg(test)]`-private to
    /// its module).
    fn setup_mount() -> web_glue::dom::Element {
        let document = web_glue::dom::window().unwrap().document().unwrap();
        if let Some(prior) = document.get_element_by_id("app") {
            prior.remove();
        }
        let el = document.create_element("div").unwrap();
        el.set_id("app");
        document.body().unwrap().append_child(&el).unwrap();
        el
    }

    /// Await one microtask checkpoint (lets `schedule_flush`'s queued
    /// `Promise.then` run).
    async fn microtask() {
        let promise = web_glue::js::Promise::resolve(&JsValue::UNDEFINED);
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// Await the next `requestAnimationFrame` callback.
    async fn next_frame() {
        let resolve: Rc<RefCell<Option<web_glue::js::Function>>> = Rc::new(RefCell::new(None));
        let promise = web_glue::js::Promise::new(&mut |res, _rej| {
            *resolve.borrow_mut() = Some(res);
        });
        let on_frame = web_glue::Closure::once(move |_| {
            if let Some(r) = resolve.borrow_mut().take() {
                let _ = r.call0(&JsValue::UNDEFINED);
            }
        });
        web_glue::dom::window().unwrap().request_animation_frame(&on_frame);
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// Await until every `ResizeObserver` delivery for layout changed
    /// BEFORE this call has run, plus the flush it queues.
    ///
    /// The HTML "update the rendering" step runs rAF callbacks, THEN
    /// style/layout, THEN broadcasts active resize observations — all in
    /// one frame. So once the callback of the frame AFTER the next one
    /// runs, the next frame's broadcast (which measured the change) is
    /// done, and the microtask flush its `on_layout` write queued ran
    /// before that later frame began. Counting frames instead of sleeping
    /// keeps this exact under load: the fixed 50/100 ms sleeps it
    /// replaces assume a frame lands inside them, which a renderer
    /// starved by concurrent suites does not honour (the on_layout
    /// regression failed once that way). The frame waits are no flush
    /// source of their own — each only resolves a promise.
    async fn resize_observations_delivered() {
        next_frame().await;
        next_frame().await;
    }

    /// Await a real macrotask boundary (`setTimeout(ms)`) so scheduler
    /// timer callbacks — and the flush microtask the post-dispatch hook
    /// queues after them — have run.
    async fn sleep_ms(ms: i32) {
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window()
                .unwrap()
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms)
                .unwrap();
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// Regression: the robot's geometry verbs (`get_frame`,
    /// `get_absolute_frame`) and the Inspector's element highlight read
    /// `IntrospectionOps::{frame, absolute_frame}`, which web never
    /// implemented, so they answered `null` for every element. They now
    /// report the DOM's own measurements.
    #[cfg(feature = "robot")]
    #[wasm_bindgen_test]
    fn regression_introspection_reports_element_geometry() {
        setup_mount();
        let backend = WebBackend::new("#app");
        let document = web_glue::dom::window().unwrap().document().unwrap();
        let el = document.create_element("div").unwrap();
        el.set_attribute("style", "position:fixed;left:30px;top:40px;width:50px;height:60px").unwrap();
        document.body().unwrap().append_child(&el).unwrap();
        let node: web_glue::dom::Node = el.clone().into();

        let abs = caps::IntrospectionOps::absolute_frame(&backend, &node).expect("an absolute frame");
        assert_eq!((abs.x, abs.y, abs.width, abs.height), (30.0, 40.0, 50.0, 60.0));
        let frame = caps::IntrospectionOps::frame(&backend, &node).expect("a frame");
        assert_eq!((frame.width, frame.height), (50.0, 60.0));

        el.remove();
        assert!(
            caps::IntrospectionOps::absolute_frame(&backend, &node).is_none(),
            "a detached element has no frame"
        );
    }

    /// Regression (dispatch-site glue): a REAL DOM click on a button
    /// commits its staged write with NO window-level event listener and
    /// NO rAF poll — the wrapped author callback itself schedules the
    /// flush. Fails if the caps-seam wrapping is removed (the write
    /// would stay staged forever now that the bubble-listener heuristic
    /// is gone).
    #[wasm_bindgen_test]
    async fn regression_click_flushes_via_dispatch_site_glue() {
        let mount = setup_mount();
        start(move || {
            let count = signal(0i32);
            view()
                .child(text().content(move || format!("n={}", count.get())))
                .child(
                    button()
                        .label("inc")
                        .on_press(move || count.update(|n| n + 1)),
                )
                .build()
        });
        let body_text = || mount.text_content().unwrap();
        // Initial Dyn-text content lands via the batched-text microtask.
        microtask().await;
        assert!(body_text().contains("n=0"), "boot mounted the tree");

        let btn: web_glue::dom::HtmlElement = mount
            .query_selector("button")
            .unwrap()
            .expect("button rendered")
            .unchecked_into();
        // Synchronous DOM dispatch: the author handler stages, the
        // dispatch-site wrapper queues the flush microtask.
        btn.click();
        assert!(body_text().contains("n=0"), "staged, not committed");
        microtask().await;
        microtask().await;
        assert!(
            body_text().contains("n=1"),
            "dispatch-site glue committed the click's write"
        );
        stop();
    }

    /// Regression (post-dispatch hook): a signal set from an `after_ms`
    /// timer callback commits without any event and without a per-frame
    /// poll — the scheduler fires the dispatch hook after the
    /// timer body returns. Fails if the scheduler's `after_ms` hook
    /// fire is removed.
    #[wasm_bindgen_test]
    async fn regression_after_ms_staged_write_commits() {
        let mount = setup_mount();
        let slot: Rc<Cell<Option<runtime_world::Signal<i32>>>> = Rc::new(Cell::new(None));
        let slot_for_build = slot.clone();
        start(move || {
            let count = signal(0i32);
            slot_for_build.set(Some(count));
            view()
                .child(text().content(move || format!("t={}", count.get())))
                .build()
        });
        let body_text = || mount.text_content().unwrap();
        // Initial Dyn-text content lands via the batched-text microtask.
        microtask().await;
        assert!(body_text().contains("t=0"), "boot mounted the tree");

        let count = slot.get().expect("build ran");
        runtime_shared::scheduling::after_ms_detached(0, move || count.set(9));
        assert!(body_text().contains("t=0"), "timer not fired yet");
        sleep_ms(20).await;
        assert!(
            body_text().contains("t=9"),
            "after_ms staged write committed via the post-dispatch hook"
        );
        stop();
    }

    /// Regression (FRAMEWORK-NOTES #103): a signal written from a
    /// `ViewHandle::on_layout` callback commits on its own. The web
    /// `subscribe_layout` ResizeObserver closure called the author fn
    /// without scheduling a flush — every other author-callback path
    /// (DOM events via the `flushing*` wrappers, timers/rAF via the
    /// dispatch hook) does — so the measured size sat STAGED until some
    /// unrelated event happened to flush. Fails pre-fix: after the
    /// resize the text still reads `h=0` because nothing else flushes.
    #[wasm_bindgen_test]
    async fn regression_on_layout_write_commits_without_other_event() {
        let mount = setup_mount();
        let sub_slot: Rc<RefCell<Option<runtime_shared::LayoutSubscription>>> =
            Rc::new(RefCell::new(None));
        let el_slot: Rc<RefCell<Option<web_glue::dom::HtmlElement>>> = Rc::new(RefCell::new(None));
        let (sub_for_build, el_for_build) = (sub_slot.clone(), el_slot.clone());
        start(move || {
            let height = signal(0i32);
            let (sub_for_build, el_for_build) = (sub_for_build.clone(), el_for_build.clone());
            view()
                .child(
                    view()
                        .on_handle(move |h| {
                            *el_for_build.borrow_mut() = h
                                .as_any()
                                .downcast_ref::<web_glue::dom::Node>()
                                .and_then(|n| n.clone().dyn_into::<web_glue::dom::HtmlElement>().ok());
                            *sub_for_build.borrow_mut() =
                                Some(h.on_layout(move |_w, hh| height.set(hh.round() as i32)));
                        })
                        .build(),
                )
                .child(text().content(move || format!("h={}", height.get())))
                .build()
        });
        let body_text = || mount.text_content().unwrap();
        microtask().await;
        // The observer's initial delivery (0-height box) lands a frame
        // later; let it settle so the resize below is the one under test.
        resize_observations_delivered().await;
        assert!(body_text().contains("h=0"), "boot mounted the tree: {}", body_text());

        let el = el_slot.borrow().clone().expect("view handle filled at mount");
        el.style().set_property("height", "37px").unwrap();
        // ResizeObserver delivers in the next rendering step; no DOM
        // event, timer body or other flush source runs in between.
        resize_observations_delivered().await;
        assert!(
            body_text().contains("h=37"),
            "on_layout write committed without an unrelated event: {}",
            body_text()
        );
        drop(sub_slot.borrow_mut().take());
        stop();
    }

    /// Regression (FRAMEWORK-NOTES #61): a right-click on an overlay's
    /// `Dismiss` backdrop dismisses it and swallows the native context
    /// menu. The backdrop used to be only a `pressable`, whose DOM
    /// `click` is primary-only — the secondary `pointerdown` was stopped
    /// by the pressable's ancestor swallow and nothing called
    /// `on_dismiss`, so a popover/menu stayed open under a right-click.
    /// Drives the real stack end to end: `overlay()` lowering → portal →
    /// the element the browser hit-tests at a point on the backdrop.
    /// Fails pre-fix on the `dismissed` assertion.
    #[wasm_bindgen_test]
    async fn regression_right_click_on_dismiss_backdrop_dismisses() {
        use runtime_shared::{Length, Position, StyleRules};
        use runtime_vocabulary::overlay;

        let _mount = setup_mount();
        let dismissed: Rc<Cell<u32>> = Rc::new(Cell::new(0));
        let d = dismissed.clone();
        start(move || {
            let d = d.clone();
            let fill = StyleRules {
                position: Some(Position::Absolute),
                top: Some(Length::Px(0.0).into()),
                right: Some(Length::Px(0.0).into()),
                bottom: Some(Length::Px(0.0).into()),
                left: Some(Length::Px(0.0).into()),
                ..Default::default()
            };
            view()
                .child(
                    overlay()
                        .placement(primitives::portal::ViewportPlacement::FullScreen)
                        .backdrop(primitives::overlay::BackdropMode::Dismiss)
                        .backdrop_style(fill)
                        .trap_focus(false)
                        .on_dismiss(move || d.set(d.get() + 1))
                        .build(),
                )
                .build()
        });
        microtask().await;
        sleep_ms(20).await;

        // What the browser would deliver a real press to: the topmost
        // element at a point on the (full-screen) backdrop.
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let hit = doc
            .element_from_point(5.0, 5.0)
            .expect("the full-screen backdrop is hit-testable");

        // Right button: pointerdown(button=2) then contextmenu.
        let init = web_glue::dom::PointerEventInit::new();
        init.set_bubbles(true);
        init.set_cancelable(true);
        init.set_button(2);
        init.set_pointer_type("mouse");
        let down = web_glue::dom::PointerEvent::new_with_event_init_dict("pointerdown", &init).unwrap();
        hit.dispatch_event(&down).unwrap();
        let minit = web_glue::dom::MouseEventInit::new();
        minit.set_bubbles(true);
        minit.set_cancelable(true);
        minit.set_button(2);
        let ctx = web_glue::dom::MouseEvent::new_with_mouse_event_init_dict("contextmenu", &minit).unwrap();
        hit.dispatch_event(&ctx).unwrap();

        assert_eq!(dismissed.get(), 1, "a right-click on a Dismiss backdrop dismisses (once)");
        assert!(ctx.default_prevented(), "the backdrop swallows the native context menu");

        // Primary click still dismisses through the pressable's click.
        let hit: web_glue::dom::HtmlElement = hit.unchecked_into();
        hit.click();
        assert_eq!(dismissed.get(), 2, "a primary click on the backdrop still dismisses");
        stop();
    }

    /// Host's seven ops forward to the real DOM machinery: insert /
    /// insert_at (move semantics) / remove_child / clear_children /
    /// create_anchor, and web CSR reports splice support.
    #[wasm_bindgen_test]
    fn host_ops_forward_to_dom() {
        setup_mount();
        let mut backend = WebBackend::new("#app");
        let a11y = AccessibilityProps::default();

        let mut parent = caps::ViewOps::create_view(&mut backend, &a11y);
        let child_a = caps::TextOps::create_text(&mut backend, "a", &a11y);
        let child_b = caps::TextOps::create_text(&mut backend, "b", &a11y);
        let child_c = caps::TextOps::create_text(&mut backend, "c", &a11y);

        Host::insert(&mut backend, &mut parent, child_a.clone());
        Host::insert(&mut backend, &mut parent, child_c.clone());
        // insert_at splices b between a and c.
        Host::insert_at(&mut backend, &mut parent, child_b.clone(), 1);
        assert_eq!(parent.text_content().unwrap(), "abc");
        // insert_at on an already-mounted node is a MOVE (insertBefore
        // semantics) — the keyed reconciler depends on this.
        Host::insert_at(&mut backend, &mut parent, child_a.clone(), 3);
        assert_eq!(parent.text_content().unwrap(), "bca");

        Host::remove_child(&mut backend, &parent, &child_c);
        assert_eq!(parent.text_content().unwrap(), "ba");
        Host::clear_children(&mut backend, &parent);
        assert_eq!(parent.child_nodes().length(), 0);

        // The anchor is layout-transparent (`display: contents`).
        let anchor = Host::create_anchor(&mut backend);
        let anchor_el: &web_glue::dom::Element = anchor.unchecked_ref();
        assert!(anchor_el
            .get_attribute("style")
            .unwrap_or_default()
            .contains("contents"));

        assert!(Host::supports_splice(&backend), "web CSR splices children");
    }

    /// End-to-end through the registry: realize a tree with a dynamic
    /// text binding and a keyed list against the real DOM, then commit
    /// staged writes with `world.flush()` and observe the DOM update —
    /// the registry-dispatched render path, minus the boot glue.
    #[wasm_bindgen_test]
    async fn registry_render_updates_dom_on_flush() {
        setup_mount();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        // Dyn text uses the batched `update_text_by_id` fast path, whose
        // microtask flush needs the global weak self-handle (same
        // install `start_in` performs).
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();

        let (count, rows, realized) = world.enter(|| {
            let count = signal(0i32);
            let rows = signal(vec![1u32, 2]);
            let tree = view()
                .child(text().content(move || format!("count={}", count.get())))
                .child(runtime_scene::keyed(
                    move || rows.get(),
                    |n| *n,
                    |n| text().content(format!("row{n}")).build(),
                ))
                .build();
            (count, rows, realize(&backend, &registry, tree))
        });

        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount().append_child(&root).unwrap();
        let body_text = || root.text_content().unwrap();
        // Initial Dyn-text content lands via the batched-text
        // microtask — settle it before asserting.
        microtask().await;
        assert!(body_text().contains("count=0"));
        assert!(body_text().contains("row1") && body_text().contains("row2"));

        // Staged: nothing observable until the driver flushes.
        count.set(5);
        rows.update(|r| {
            let mut r = r.clone();
            r.push(9);
            r
        });
        microtask().await;
        assert!(body_text().contains("count=0"), "writes stage until flush");
        world.flush();
        // The flush re-runs the text effect; the DOM write itself rides
        // the batched-text microtask.
        microtask().await;
        assert!(body_text().contains("count=5"));
        assert!(body_text().contains("row9"));

        // Drop-as-teardown: unmounting is dropping the Realized.
        drop(realized);
        drop(world);
    }

    /// #3350: moving a row of a keyed list must keep keyboard focus on
    /// the element inside it. The reconciler moves a mounted row with
    /// `Host::insert_at`; an `insertBefore` of a connected node removes it
    /// first, which blurs its focused descendant, so a list reordered from
    /// the keyboard left focus on `<body>`. Run on both paths: the
    /// browser's `moveBefore`, and the record-and-refocus fallback for a
    /// browser without it (which must also put a text field's selection
    /// back).
    #[wasm_bindgen_test]
    async fn regression_keyed_row_move_keeps_focus_inside_the_row() {
        for fallback in [false, true] {
            crate::focus_keep::set_move_before_disabled(fallback);
            setup_mount();
            let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
            crate::install_global_self(&backend);
            let mut registry: Registry<WebBackend> = Registry::new();
            runtime_vocabulary::register_builtins(&mut registry);
            let registry = Rc::new(registry);
            let world = World::new();

            let (rows, realized) = world.enter(|| {
                let rows = signal(vec![1u32, 2, 3, 4]);
                let tree = view()
                    .child(runtime_scene::keyed(
                        move || rows.get(),
                        |n| *n,
                        |n| {
                            view()
                                .child(runtime_vocabulary::builders::text_input().value(format!("row-{n}")).build())
                                .build()
                        },
                    ))
                    .build();
                (rows, realize(&backend, &registry, tree))
            });
            let root = realized.collect_nodes().pop().expect("one root");
            setup_mount().append_child(&root).unwrap();
            microtask().await;
            let root_el: web_glue::dom::Element = root.clone().unchecked_into();
            let input_of = |n: u32| -> web_glue::dom::HtmlInputElement {
                let list = root_el.query_selector_all("input").unwrap();
                (0..list.length())
                    .filter_map(|i| list.item(i))
                    .map(|n| n.unchecked_into::<web_glue::dom::HtmlInputElement>())
                    .find(|i| i.value() == format!("row-{n}"))
                    .expect("the row's input")
            };
            let order = || -> Vec<String> {
                let list = root_el.query_selector_all("input").unwrap();
                (0..list.length())
                    .filter_map(|i| list.item(i))
                    .map(|n| n.unchecked_into::<web_glue::dom::HtmlInputElement>().value())
                    .collect()
            };
            let doc = web_glue::dom::window().unwrap().document().unwrap();

            // Focus each row in turn and reverse the list: every row is
            // moved by at least one of the reversals.
            for focused in [1u32, 2, 3, 4] {
                let input = input_of(focused);
                input.focus().unwrap();
                input.set_selection_range(1, 3).unwrap();
                let active = doc.active_element().expect("focus landed");
                assert!(active.is_same_node(Some(input.as_ref())), "row-{focused} focused before the move");
                let before = order();

                rows.update(|r| r.iter().rev().copied().collect());
                world.flush();
                microtask().await;

                let mut expected = before.clone();
                expected.reverse();
                assert_eq!(order(), expected, "the rows moved");
                assert!(input.is_connected(), "the same input, moved, not rebuilt");
                let active = doc.active_element().expect("something focused");
                assert!(
                    active.is_same_node(Some(input.as_ref())),
                    "row-{focused} keeps focus across the move (fallback={fallback}), focus is on <{}>",
                    active.tag_name()
                );
                assert_eq!(
                    (input.selection_start().unwrap(), input.selection_end().unwrap()),
                    (Some(1), Some(3)),
                    "row-{focused} keeps its selection (fallback={fallback})"
                );
            }
            drop(realized);
            drop(world);
        }
        crate::focus_keep::set_move_before_disabled(false);
    }

    /// Regression (flat_list rendered ZERO rows on web): the
    /// JS windowing machinery invokes the vocabulary handler's
    /// `mount_item` from its own deferred fill — OUTSIDE `World::enter`
    /// — and row realization is creation-side (row signals, Dyn text
    /// effects, `theme_ctx` injects), which aborts there. The caps
    /// wrapper must enter the boot-stored world around mount/release
    /// (`enter_mounted_world`); without it every row realize dies with
    /// "signal()/effect() called outside World::enter" and the list
    /// stays empty (the website /primitives Lists cell repro).
    #[wasm_bindgen_test]
    async fn regression_flat_list_mounts_rows_on_new_core() {
        let mount = setup_mount();
        start(move || {
            // A fixed-height list surface: the JS window fill mounts
            // nothing into a zero-extent viewport.
            let sheet = Rc::new(runtime_shared::StyleSheet::r#static(runtime_shared::StyleRules {
                height: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(120.0))),
                ..Default::default()
            }));
            runtime_vocabulary::builders::virtualizer(
                || 3usize,
                |i| i as u64,
                runtime_shared::primitives::virtualizer::ItemSize::Known(Rc::new(|_| 20.0)),
                |i| {
                    // Creation-side row work — the aborting class: a
                    // row-local signal plus a Dyn text effect.
                    let n = signal(i as i32);
                    text().content(move || format!("row-{}", n.get())).build()
                },
            )
            .style(sheet)
            .build()
        });
        // The initial window fill rides the virtualizer's deferred
        // callbacks (microtask + ResizeObserver), and row text rides the
        // batched-text microtask — settle across a real macrotask
        // boundary before asserting.
        sleep_ms(50).await;
        let body_text = mount.text_content().unwrap();
        for row in ["row-0", "row-1", "row-2"] {
            assert!(
                body_text.contains(row),
                "expected {row} mounted by the world-entered mount_item, got: {body_text}"
            );
        }
        stop();
        // Drain the JS virtualizer's microtask-deferred `release()` before
        // the next test boots: left queued, it ran inside the following
        // test's single-microtask first-render window and broke its
        // "boot mounted the tree" assertion (seen as
        // `regression_click_flushes_via_dispatch_site_glue` failing only in
        // a full-suite run).
        sleep_ms(20).await;
    }

    /// Regression (FRAMEWORK-NOTES #50): a `flat_list` row whose key
    /// survives a data change but whose ITEM changed is re-rendered,
    /// while a survivor whose item is unchanged keeps its DOM node.
    /// Pre-fix, `virtualizer.js` `refresh()` kept every surviving key's
    /// row untouched, so an edited item kept showing its old content
    /// (`row:beta` after renaming it to `BETA`) until it scrolled out and
    /// back in. Driven through the real `flat_list` → handler → JS
    /// windowing path with a stable id key.
    #[wasm_bindgen_test]
    async fn regression_flat_list_changed_survivor_rerenders_unchanged_keeps_node() {
        use runtime_vocabulary::glue::primitives::flat_list::{flat_list, FlatListItemSize};

        let mount = setup_mount();
        let slot: Rc<Cell<Option<runtime_world::Signal<Vec<(u64, String)>>>>> =
            Rc::new(Cell::new(None));
        let slot_for_build = slot.clone();
        start(move || {
            let data = signal(vec![(1u64, "alpha".to_string()), (2, "beta".to_string())]);
            slot_for_build.set(Some(data));
            let sheet = Rc::new(runtime_shared::StyleSheet::r#static(runtime_shared::StyleRules {
                height: Some(runtime_shared::Tokenized::Literal(runtime_shared::Length::Px(120.0))),
                ..Default::default()
            }));
            let list = flat_list::<_, _, (), _>(
                data,
                |_, item: &(u64, String)| item.0,
                FlatListItemSize::Known(Rc::new(|_, _| 20.0)),
                |_, item: &(u64, String)| {
                    let label = item.1.clone();
                    text().content(move || format!("row:{label}")).build()
                },
            );
            // `GlueFlatList` → Element, then style the virtualizer node
            // by wrapping in a sized view (the glue has no `.style`).
            view().style(sheet).child(runtime_vocabulary::glue::IntoElement::into_element(list)).build()
        });
        sleep_ms(50).await;
        let body = || mount.text_content().unwrap();
        assert!(body().contains("row:alpha") && body().contains("row:beta"), "{}", body());

        let row_node = |label: &str| -> web_glue::dom::Element {
            let all = mount.query_selector_all("*").unwrap();
            (0..all.length())
                .filter_map(|i| all.item(i))
                .filter_map(|n| n.dyn_into::<web_glue::dom::Element>().ok())
                .filter(|e| e.text_content().as_deref() == Some(&format!("row:{label}")))
                .last()
                .expect("row element")
        };
        let alpha_before = row_node("alpha");
        let beta_before = row_node("beta");

        // 1. An unrelated insert: both survivors' items are unchanged, so
        //    their rows are kept — the very same DOM nodes.
        let data = slot.get().expect("build ran");
        data.update(|v| {
            let mut v = v.clone();
            v.insert(0, (0, "zero".to_string()));
            v
        });
        schedule_flush();
        sleep_ms(50).await;
        assert!(body().contains("row:zero"), "inserted row mounted: {}", body());
        assert!(row_node("beta").is_same_node(Some(&beta_before)), "unchanged survivor keeps its node");

        // 2. Rename item 2 under the SAME key: its row must re-render;
        //    item 1 (unchanged) keeps its node.
        data.update(|v| {
            let mut v = v.clone();
            v[2].1 = "BETA".to_string();
            v
        });
        schedule_flush();
        sleep_ms(50).await;
        assert!(body().contains("row:BETA"), "changed survivor re-rendered: {}", body());
        assert!(!body().contains("row:beta"), "stale content gone: {}", body());
        assert!(
            row_node("alpha").is_same_node(Some(&alpha_before)),
            "an unchanged survivor is not remounted by a sibling's edit"
        );
        stop();
        // The JS virtualizer's `release()` is microtask-deferred; drain it
        // (and its row releases) before the next test boots, or it lands
        // inside that test's single-microtask first-render window.
        sleep_ms(20).await;
    }

    /// The full boot path: `start` mounts into `#app`, and the flush
    /// driver's microtask hook commits an event-staged write without an
    /// explicit `flush()` call.
    #[wasm_bindgen_test]
    async fn start_boot_path_and_microtask_flush_driver() {
        let mount = setup_mount();
        let count_slot: Rc<Cell<Option<runtime_world::Signal<i32>>>> = Rc::new(Cell::new(None));
        let slot = count_slot.clone();
        start(move || {
            let count = signal(0i32);
            slot.set(Some(count));
            view()
                .child(text().content(move || format!("n={}", count.get())))
                .child(
                    button()
                        .label("inc")
                        .on_press(move || count.update(|n| n + 1)),
                )
                .child(toggle())
                .build()
        });
        let body_text = || mount.text_content().unwrap();
        // Initial Dyn-text content lands via the batched-text microtask.
        microtask().await;
        assert!(body_text().contains("n=0"), "boot mounted the tree");

        // Stage a write the way an event handler would, then ride the
        // driver's flush microtask (what the dispatch-site glue queues).
        let count = count_slot.get().expect("build ran");
        count.set(3);
        assert!(body_text().contains("n=0"), "staged, not committed");
        schedule_flush();
        microtask().await;
        microtask().await;
        assert!(body_text().contains("n=3"), "microtask flush committed");

        stop();
        assert!(
            APP.with(|s| s.borrow().is_none()),
            "stop() released the app"
        );
    }


    /// Batched repeat: a static-range repeat of styled view+text rows mounts
    /// through ONE `execute_batch_with_attach` into the real DOM, a
    /// keyed sibling AFTER the repeat bases its splice index correctly
    /// (reorders land in the right positions), and swapping the region
    /// out removes every row.
    #[wasm_bindgen_test]
    async fn repeat_batch_mounts_rows_and_keyed_sibling_stays_correct() {
        setup_mount();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();

        let sheet = {
            let rules = runtime_shared::StyleRules {
                opacity: Some(runtime_shared::Tokenized::Literal(0.9)),
                ..Default::default()
            };
            Rc::new(runtime_shared::StyleSheet::r#static(rules))
        };
        let (rows, realized) = world.enter(|| {
            let rows = signal(vec![1u32, 2, 3]);
            let sheet = sheet.clone();
            let tree = view()
                .children({
                    let mut children =
                        runtime_vocabulary::glue::__static_repeat(3, move |i| {
                            view()
                                .style(runtime_shared::StyleApplication::new(sheet.clone()))
                                .child(text().content(format!("batch{i}")))
                                .build()
                        });
                    children.push(runtime_scene::keyed(
                        move || rows.get(),
                        |n| *n,
                        |n| text().content(format!("k{n}")).build(),
                    ));
                    children
                })
                .build();
            (rows, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount().append_child(&root).unwrap();
        let txt = || root.text_content().unwrap();
        assert_eq!(
            txt(),
            "batch0batch1batch2k1k2k3",
            "3 batched rows then the keyed rows, in order"
        );
        // Keyed reorder AFTER a batched repeat: the reconciler's base
        // index must account for the repeat's rows.
        rows.set(vec![3, 1, 2]);
        world.flush();
        assert_eq!(
            txt(),
            "batch0batch1batch2k3k1k2",
            "reorder repositions ONLY the keyed rows, after the repeat"
        );
        drop(realized);
        drop(world);
        setup_mount(); // leave a clean #app for whatever test runs next
    }

    /// Fallback repeat semantics survive batching being available: a
    /// row shape with reactive text bails to per-row mounts, its
    /// bindings stay live post-mount, and teardown runs per-row
    /// cleanups (drop-as-teardown through the enclosing Realized).
    #[wasm_bindgen_test]
    async fn repeat_fallback_rows_stay_reactive_and_clean_up() {
        setup_mount();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();

        let cleanups: Rc<Cell<u32>> = Rc::new(Cell::new(0));
        let (label, realized) = world.enter(|| {
            let label = signal(String::from("a"));
            let cleanups = cleanups.clone();
            let tree = view()
                .children(runtime_vocabulary::glue::__static_repeat(2, move |_i| {
                    let cleanups = cleanups.clone();
                    // Row-scoped teardown probe (the vocabulary's
                    // on_teardown — a probe effect in the ambient
                    // collector; plain on_cleanup needs a running
                    // effect, which a mount handler is not).
                    runtime_vocabulary::style_attach::on_teardown(move || {
                        cleanups.set(cleanups.get() + 1)
                    });
                    view().child(text().content(move || label.get())).build()
                }))
                .build();
            (label, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount().append_child(&root).unwrap();
        let txt = || root.text_content().unwrap();
        microtask().await; // batched-text microtask delivers Dyn content
        assert_eq!(txt(), "aa", "per-row reactive text mounted");

        label.set("b".to_string());
        world.flush();
        microtask().await;
        assert_eq!(txt(), "bb", "fallback rows keep live bindings");

        drop(realized);
        // 3, not 2: the batch ATTEMPT builds row 0 first (running its
        // probe registration) before the reactive-text shape bails it to
        // the fallback, which rebuilds all rows — so row 0's builder ran
        // twice, double-registering any scope-level cleanups a row
        // builder creates.
        assert_eq!(cleanups.get(), 3, "per-row cleanups fire at teardown");
        drop(world);
        setup_mount();
    }

    /// The f-string JS text-binding fast path, end to end: mount
    /// registers the structured binding (initial content painted by the
    /// JS shim), a committed signal write repaints the DOM through the
    /// per-signal notifier + `__idealystOnSignalChanged` — with NO
    /// per-leaf Rust effect (nothing rides the batched-text microtask).
    #[wasm_bindgen_test]
    async fn js_text_binding_repaints_dom_via_notifier() {
        setup_mount();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();

        use runtime_vocabulary::glue::{
            ReactiveTextSlot as _, TextSlotPart, __idealyst_text_from_parts,
        };
        let (n, realized) = world.enter(|| {
            let n = signal(1u32);
            let assembled = __idealyst_text_from_parts(vec![
                TextSlotPart::Lit("n="),
                TextSlotPart::Slot(n.__idealyst_text_slot(|d| format!("{d}"))),
            ]);
            let tree = view().child(text().content(assembled)).build();
            (n, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount().append_child(&root).unwrap();
        let txt = || root.text_content().unwrap();
        assert_eq!(txt(), "n=1", "registration paints the initial value synchronously");

        n.set(7);
        world.flush();
        // The repaint happens INSIDE the flush (the notifier effect ships
        // synchronously to the JS dispatcher) — no microtask needed.
        assert_eq!(txt(), "n=7", "notifier + JS fan-out repainted the leaf");

        drop(realized);
        drop(world);
        setup_mount();
    }

    /// Regression (JS sid aliasing): world signal ids entered as their
    /// bare low-32 slot collide in the PAGE-global JS binding tables with
    /// other small-integer sids, so a live binding's cached value painted
    /// on another binding's first paint. World sids must land in the
    /// folded high-bit range (`js_sid`), on BOTH the registration and
    /// delivery paths.
    #[wasm_bindgen_test]
    async fn regression_newcore_sids_stay_out_of_oldcore_arena_range() {
        setup_mount();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();

        use runtime_vocabulary::glue::{
            ReactiveTextSlot as _, TextSlotPart, __idealyst_text_from_parts,
        };
        let (n, realized) = world.enter(|| {
            let n = signal(3u32);
            let assembled = __idealyst_text_from_parts(vec![
                TextSlotPart::Lit("k="),
                TextSlotPart::Slot(n.__idealyst_text_slot(|d| format!("{d}"))),
            ]);
            let tree = view().child(text().content(assembled)).build();
            (n, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount().append_child(&root).unwrap();

        // Delivery keeps working through the folded key.
        n.set(8);
        world.flush();
        assert!(root.text_content().unwrap().contains("k=8"));

        let folded = super::js_sid(n.raw_id()) as u32;
        assert!(folded >= 0x8000_0000, "fold must set the high bit");
        let values: web_glue::js::Map = web_glue::js::Reflect::get(
            &web_glue::dom::window().unwrap(),
            &JsValue::from_str("__idealystSignalValues"),
        )
        .unwrap()
        .unchecked_into();
        assert!(
            values.has(&JsValue::from(folded)),
            "the binding's cached value must live at the FOLDED sid"
        );
        assert!(
            !values.has(&JsValue::from(n.raw_id() as u32)),
            "the bare low-32 slot (old-core arena range) must stay untouched"
        );

        drop(realized);
        drop(world);
        setup_mount();
    }

    /// Regression: TWO text bindings against the SAME signal must both
    /// update. The second
    /// binding's per-signal auto-register loop sees
    /// `signal_has_js_notifier == true` and short-circuits, so the
    /// FIRST notifier must still be live and the JS dispatcher must fan
    /// the change out to both subscribers. The failure modes this
    /// catches are (a) the second registration clobbering the first
    /// notifier (one node goes dark) and (b) the JS shim tracking only
    /// one subscriber per sid (the later node wins).
    #[wasm_bindgen_test]
    fn regression_two_text_bindings_on_one_signal_both_update() {
        setup_mount();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();

        use runtime_vocabulary::glue::{
            ReactiveTextSlot as _, TextSlotPart, __idealyst_text_from_parts,
        };
        let (s, realized) = world.enter(|| {
            let s = signal(0u32);
            let one = __idealyst_text_from_parts(vec![
                TextSlotPart::Lit("a="),
                TextSlotPart::Slot(s.__idealyst_text_slot(|d| format!("{d}"))),
            ]);
            let two = __idealyst_text_from_parts(vec![
                TextSlotPart::Lit("b="),
                TextSlotPart::Slot(s.__idealyst_text_slot(|d| format!("{d}"))),
            ]);
            let tree = view()
                .child(text().content(one))
                .child(text().content(two))
                .build();
            (s, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount().append_child(&root).unwrap();
        assert!(root.text_content().unwrap().contains("a=0"));
        assert!(root.text_content().unwrap().contains("b=0"));

        s.set(7);
        world.flush();
        let txt = root.text_content().unwrap();
        assert!(
            txt.contains("a=7") && txt.contains("b=7"),
            "both bindings on one signal must update, got {txt:?}"
        );

        // Second fire — catches a notifier that survives one dispatch
        // and is then replaced mid-flight.
        s.set(9);
        world.flush();
        let txt = root.text_content().unwrap();
        assert!(
            txt.contains("a=9") && txt.contains("b=9"),
            "both bindings must keep updating, got {txt:?}"
        );

        drop(realized);
        drop(world);
        setup_mount();
    }

    /// Regression (found by the bench gate): a TEXT-binding notifier
    /// firing BEFORE the first class binding registers caches the
    /// pre-wrap `__idealystOnSignalChanged` handle — class bindings
    /// registered later would never hear signal changes (sclass rows
    /// froze). `ensure_class_bindings_shim` now invalidates the cached
    /// handle after wrapping.
    #[wasm_bindgen_test]
    async fn regression_class_binding_registered_after_text_binding_still_swaps() {
        setup_mount();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();

        use runtime_vocabulary::glue::{
            ReactiveTextSlot as _, TextSlotPart, __idealyst_text_from_parts,
        };
        let sheet = {
            static KEY: u8 = 0;
            runtime_shared::cached_stylesheet(&KEY as *const u8 as usize, || {
                Rc::new(runtime_shared::StyleSheet::r#static(
                    runtime_shared::StyleRules::default(),
                ))
            })
        };
        let (t, c, realized) = world.enter(|| {
            let t = signal(0u32);
            let c = signal(0u32);
            // TEXT binding first (installs text_bindings.js + caches the
            // dispatcher handle via the seeding notifier run)...
            let assembled = __idealyst_text_from_parts(vec![
                TextSlotPart::Lit("t="),
                TextSlotPart::Slot(t.__idealyst_text_slot(|d| format!("{d}"))),
            ]);
            let sheet = sheet.clone();
            let tree = view()
                .child(text().content(assembled))
                // ...then a signal-CLASS binding (class_bindings.js wraps
                // the dispatcher afterwards).
                .child(
                    view().style(runtime_vocabulary::signal_class(
                        c,
                        &[0, 1],
                        move |v| {
                            let mut rules = runtime_shared::StyleRules::default();
                            rules.opacity =
                                Some(runtime_shared::Tokenized::Literal(if v == 0 {
                                    0.25
                                } else {
                                    0.75
                                }));
                            runtime_shared::StyleApplication::new(sheet.clone())
                                .with_overrides(rules)
                        },
                    )),
                )
                .build();
            (t, c, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount().append_child(&root).unwrap();
        let row: web_glue::dom::Element = root
            .child_nodes()
            .item(1)
            .expect("styled row")
            .unchecked_into();
        let class_of = || row.get_attribute("class").unwrap_or_default();
        let initial_class = class_of();

        c.set(1);
        world.flush();
        microtask().await; // class swaps ride the class-batch microtask
        assert_ne!(
            class_of(),
            initial_class,
            "class binding registered AFTER a text binding must still hear commits"
        );

        // And the text binding keeps repainting too.
        t.set(9);
        world.flush();
        assert!(root.text_content().unwrap().contains("t=9"));

        drop(realized);
        drop(world);
        setup_mount();
    }

    /// Overrides `window.innerWidth` (headless Chrome won't actually
    /// resize) so a synthetic `resize` event exercises the viewport source
    /// end-to-end, and puts the browser's own property back on drop.
    ///
    /// Restoring is not optional. Every test in this binary shares one
    /// page, and a leaked override is a lie every later test inherits:
    /// `primitives::portal`'s right-edge measure test parks its box at
    /// `innerWidth - 60` and read 500 against a real 756px viewport, so the
    /// box had 316px of room, never squeezed, and the test failed with
    /// "got 260". It only failed in builds where this test ran first —
    /// wasm-bindgen-test runs tests in reverse wasm export order, and that
    /// order moves with codegen-unit partitioning, so the leak looked like
    /// a flake. A panic mid-test aborts the wasm instance without running
    /// `Drop`; that only matters to a test that has already failed.
    struct InnerWidthOverride {
        /// `Object.getOwnPropertyDescriptor(window, "innerWidth")` taken
        /// before the first override: the accessor Chrome installs on the
        /// window object itself, or `undefined` if the property lives on
        /// the prototype chain (then restoring means deleting ours).
        original: JsValue,
    }

    impl InnerWidthOverride {
        fn new(w: f64) -> Self {
            let win = web_glue::dom::window().unwrap();
            let original = web_glue::js::Function::new_with_args(
                "w",
                "return Object.getOwnPropertyDescriptor(w, 'innerWidth');",
            )
            .call1(&JsValue::undefined(), win.as_ref())
            .expect("read window.innerWidth descriptor");
            let guard = Self { original };
            guard.set(w);
            guard
        }

        fn set(&self, w: f64) {
            let win = web_glue::dom::window().unwrap();
            let desc = web_glue::js::Object::new();
            web_glue::js::Reflect::set(&desc, &"configurable".into(), &true.into()).unwrap();
            web_glue::js::Reflect::set(
                &desc,
                &"get".into(),
                &web_glue::js::Function::new_no_args(&format!("return {w};")),
            )
            .unwrap();
            web_glue::js::Object::define_property(
                win.unchecked_ref::<web_glue::js::Object>(),
                &"innerWidth".into(),
                &desc,
            )
            .expect("override window.innerWidth");
        }
    }

    impl Drop for InnerWidthOverride {
        fn drop(&mut self) {
            let win = web_glue::dom::window().unwrap();
            if self.original.is_undefined() {
                web_glue::js::Reflect::delete_property(win.as_ref(), &"innerWidth".into())
                    .expect("drop the window.innerWidth override");
            } else {
                web_glue::js::Object::define_property(
                    win.unchecked_ref::<web_glue::js::Object>(),
                    &"innerWidth".into(),
                    self.original.unchecked_ref::<web_glue::js::Object>(),
                )
                .expect("restore window.innerWidth");
            }
        }
    }

    /// The real `window.innerWidth`, through the same getter the backend reads.
    fn real_inner_width() -> f64 {
        web_glue::dom::window().unwrap().inner_width().unwrap().as_f64().unwrap()
    }

    /// Regression (the idea-ui-docs "hamburger visible at desktop
    /// width" bug): the per-world breakpoint signal was SEED-ONLY — no
    /// web resize source — so author reactivity
    /// reading `current_breakpoint()` (the shell's
    /// `when(!sidebar_pinned(Lg))`) never re-fired. The boot must seed
    /// the real window size, and a window `resize` must re-fire
    /// breakpoint-dependent bindings through the staged-write → flush
    /// pipeline.
    #[wasm_bindgen_test]
    async fn regression_hamburger_breakpoint_refires_on_window_resize() {
        use runtime_vocabulary::glue;

        let mount = setup_mount();
        let real_width = real_inner_width();
        // Pin a known starting bucket BEFORE boot: the boot seed reads
        // the (forced) window size.
        let inner_width = InnerWidthOverride::new(500.0); // Xs
        start(move || {
            view()
                .child(text().content(move || {
                    format!("bp={:?}", glue::current_breakpoint().get())
                }))
                .build()
        });
        microtask().await; // batched-text microtask paints the initial content
        let body_text = || mount.text_content().unwrap();
        assert!(
            body_text().contains("bp=Xs"),
            "boot seeded the real window size (got {})",
            body_text()
        );

        // Cross the Lg threshold and fire the resize source.
        inner_width.set(1280.0); // Xl
        let win = web_glue::dom::window().unwrap();
        win.dispatch_event(&web_glue::dom::Event::new("resize").unwrap())
            .unwrap();
        assert!(
            body_text().contains("bp=Xs"),
            "resize stages; nothing commits before the scheduled flush"
        );
        microtask().await; // flush microtask commits the staged viewport
        microtask().await; // batched-text microtask repaints the binding
        assert!(
            body_text().contains("bp=Xl"),
            "breakpoint-dependent binding re-fired after resize (got {})",
            body_text()
        );

        // `stop` removes the listener: further resizes are inert.
        stop();
        inner_width.set(500.0);
        win.dispatch_event(&web_glue::dom::Event::new("resize").unwrap())
            .unwrap();
        microtask().await;
        setup_mount();

        // Regression: the override leaked into every later test in the
        // page (see `InnerWidthOverride`). The real width must be back.
        drop(inner_width);
        assert_eq!(
            real_inner_width(),
            real_width,
            "window.innerWidth must report the real viewport once the test is done"
        );
    }

    // ---- CrewForge want_c5b3c05a: a breakpoint arm survives a variant flip

    /// The reporter's chip sheet: `base { min_height: 44 }`,
    /// `breakpoint sm { min_height: 0 }`, a `selected` variant and a
    /// `hovered` state, none of which but the breakpoint touch
    /// `min_height`.
    fn chip_sheet() -> Rc<runtime_shared::StyleSheet> {
        use runtime_shared::{Color, Length, StyleRules, StyleSheet, Tokenized};
        let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
        let bg = |c: &str| Some(Tokenized::Literal(Color(c.into())));
        Rc::new(
            StyleSheet::new(move |_| StyleRules { min_height: px(44.0), ..Default::default() })
                .variant("__bp_sm", "on", move |_| StyleRules { min_height: px(0.0), ..Default::default() })
                .variant("selected", "off", move |_| StyleRules { background: bg("#eeeeee"), ..Default::default() })
                .variant("selected", "on", move |_| StyleRules { background: bg("#3355ff"), ..Default::default() })
                .variant("__state_hovered", "on", move |_| StyleRules {
                    opacity: Some(Tokenized::Literal(0.8)),
                    ..Default::default()
                }),
        )
    }

    fn computed_min_height(el: &web_glue::dom::Element) -> String {
        web_glue::dom::window()
            .unwrap()
            .get_computed_style(el)
            .unwrap()
            .unwrap()
            .get_property_value("min-height")
            .unwrap()
    }

    fn assert_sm_viewport() {
        let wide = web_glue::dom::window()
            .unwrap()
            .match_media("(min-width: 640px)")
            .unwrap()
            .map(|m| m.matches())
            .unwrap_or(false);
        assert!(wide, "the test needs a viewport at or above `sm` (640px) so the breakpoint arm is active");
    }

    /// Regression (CrewForge want_c5b3c05a, reactive sheet path): at a
    /// viewport inside `sm`, a chip whose `selected` variant flips must
    /// keep its `breakpoint sm { min_height: 0 }` arm. The reporter saw
    /// the pressed chip's computed `min-height` go back to the base 44px
    /// while its siblings stayed at 0.
    #[wasm_bindgen_test]
    async fn regression_variant_flip_keeps_breakpoint_arm() {
        assert_sm_viewport();
        // Class applies flush on a real microtask, as in the browser app
        // (without a scheduler the flush runs inline, inside the
        // backend borrow).
        crate::install_scheduler();
        let sheet = chip_sheet();
        setup_mount();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();
        let (selected, realized) = world.enter(|| {
            let selected = signal(false);
            let tree = view()
                .style(move || {
                    runtime_shared::StyleApplication::new(sheet.clone())
                        .with("selected", if selected.get() { "on" } else { "off" })
                })
                .build();
            (selected, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount().append_child(&root).unwrap();
        world.flush();
        microtask().await;
        let el: web_glue::dom::Element = root.unchecked_into();
        assert_eq!(computed_min_height(&el), "0px", "first render takes the sm arm");

        for on in [true, false, true] {
            selected.set(on);
            world.flush();
            microtask().await;
            assert_eq!(
                computed_min_height(&el),
                "0px",
                "selected={on}: the variant flip must not drop the sm arm (class {:?})",
                el.get_attribute("class")
            );
        }
        drop(realized);
        drop(world);
        setup_mount();
    }

    /// Regression (CrewForge want_c5b3c05a, `signal_class` path): the JS
    /// fast path minted one class per value from the BASE resolution only,
    /// so a sheet's breakpoint (and state) layers never reached the DOM.
    /// The chip measured the base 44px at every viewport, whichever value
    /// the signal held.
    #[wasm_bindgen_test]
    async fn regression_signal_class_keeps_breakpoint_arm() {
        assert_sm_viewport();
        // Class applies flush on a real microtask, as in the browser app
        // (without a scheduler the flush runs inline, inside the
        // backend borrow).
        crate::install_scheduler();
        let sheet = chip_sheet();
        setup_mount();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        let registry = Rc::new(registry);
        let world = World::new();
        let (selected, realized) = world.enter(|| {
            let selected = signal(0u32);
            let tree = view()
                .style(runtime_vocabulary::signal_class(selected, &[0, 1], move |v| {
                    runtime_shared::StyleApplication::new(sheet.clone())
                        .with("selected", if v == 1 { "on" } else { "off" })
                }))
                .build();
            (selected, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount().append_child(&root).unwrap();
        world.flush();
        microtask().await;
        let el: web_glue::dom::Element = root.unchecked_into();
        assert_eq!(computed_min_height(&el), "0px", "first render takes the sm arm");

        for v in [1u32, 0, 1] {
            selected.set(v);
            world.flush();
            microtask().await;
            assert_eq!(
                computed_min_height(&el),
                "0px",
                "selected={v}: the class swap must keep the sm arm (class {:?})",
                el.get_attribute("class")
            );
        }
        drop(realized);
        drop(world);
        setup_mount();
    }

    // ---- attach-safe focus (`pending_focus`) + `autofocus` ----

    /// A realize harness: real `WebBackend`, builtin registry, a world.
    fn focus_harness() -> (Rc<RefCell<WebBackend>>, Rc<Registry<WebBackend>>, World) {
        setup_mount();
        crate::pending_focus::reset_for_test();
        // The boot path's scheduler (`start_in` installs it): without one,
        // a microtask the teardown schedules runs inline, inside the drop.
        crate::scheduler::install_scheduler();
        let backend = Rc::new(RefCell::new(WebBackend::new("#app")));
        crate::install_global_self(&backend);
        let mut registry: Registry<WebBackend> = Registry::new();
        runtime_vocabulary::register_builtins(&mut registry);
        (backend, Rc::new(registry), World::new())
    }

    fn active_is(node: &web_glue::dom::Node) -> bool {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        doc.active_element().is_some_and(|a| node.is_same_node(Some(a.as_ref())))
    }

    /// Settle every queued microtask (a macrotask turn runs after all of
    /// them).
    async fn settle() {
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window()
                .unwrap()
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 0)
                .unwrap();
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// REGRESSION (CrewForge command palette): `TextInputHandle::focus()`
    /// called from the ref fill, right after mount, ran `HTMLElement.focus()`
    /// on an input realize had not yet put in the document — a silent
    /// no-op, worked around with a 100 ms timer. The focus now waits for
    /// the attach.
    #[wasm_bindgen_test]
    async fn regression_focus_before_the_input_is_connected_focuses_it_once_connected() {
        let (backend, registry, world) = focus_harness();
        let realized = world.enter(|| {
            let tree = view()
                .child(runtime_vocabulary::builders::text_input().value("").on_handle(|h| h.focus()).build())
                .build();
            realize(&backend, &registry, tree)
        });
        let root = realized.collect_nodes().pop().expect("one root");
        let input = root.first_child().expect("the input");
        assert!(!input.is_connected(), "the ref fill ran before the tree was attached");
        setup_mount_append(&root);
        settle().await;
        assert!(active_is(&input), "the input is focused once it is in the document");
        drop(realized);
    }

    /// The attach-hook path: a field still disconnected when the first
    /// check runs (a portal / presence child inserted later) focuses when
    /// the backend's `insert` attaches it — and a `blur()` before then
    /// cancels it.
    #[wasm_bindgen_test]
    async fn focus_waits_for_a_later_backend_insert_and_blur_cancels_it() {
        let (backend, registry, world) = focus_harness();
        let mut parent: web_glue::dom::Node = setup_mount_child();
        let (handle, realized) = world.enter(|| {
            let slot: Rc<RefCell<Option<runtime_shared::TextInputHandle>>> = Rc::new(RefCell::new(None));
            let s = slot.clone();
            let tree = runtime_vocabulary::builders::text_input()
                .value("")
                .on_handle(move |h| *s.borrow_mut() = Some(h))
                .build();
            let r = realize(&backend, &registry, tree);
            let h = slot.borrow_mut().take().expect("ref filled");
            (h, r)
        });
        let input = realized.collect_nodes().pop().expect("the input");
        handle.focus();
        settle().await;
        assert!(!active_is(&input), "nothing to focus while detached");
        assert!(crate::pending_focus::is_pending(), "the focus waits");
        Host::insert(&mut *backend.borrow_mut(), &mut parent, input.clone());
        settle().await;
        assert!(active_is(&input), "the backend insert attached it and the pending focus ran");
        assert!(!crate::pending_focus::is_pending());

        // Blur before attach cancels.
        let _ = parent.remove_child(&input);
        handle.focus();
        handle.blur();
        Host::insert(&mut *backend.borrow_mut(), &mut parent, input.clone());
        settle().await;
        assert!(!active_is(&input), "a blur before attach cancels the pending focus");
        drop(realized);
    }

    /// `autofocus` on an input mounted after page load: it ends up the
    /// document's active element, with no timer.
    #[wasm_bindgen_test]
    async fn autofocus_input_mounted_after_load_is_the_active_element() {
        let (backend, registry, world) = focus_harness();
        let realized = world.enter(|| {
            let tree = view()
                .child(runtime_vocabulary::builders::text_input().value("").build())
                .child(runtime_vocabulary::builders::text_input().value("").autofocus(true).build())
                .child(runtime_vocabulary::builders::text_area().value("").build())
                .build();
            realize(&backend, &registry, tree)
        });
        let root = realized.collect_nodes().pop().expect("one root");
        let mut parent: web_glue::dom::Node = setup_mount_child();
        Host::insert(&mut *backend.borrow_mut(), &mut parent, root.clone());
        settle().await;
        let second = root.child_nodes().item(1).expect("the autofocus input");
        assert!(active_is(&second), "the autofocus field is focused");
        drop(realized);
    }

    /// `text_area` autofocus takes the same path.
    #[wasm_bindgen_test]
    async fn autofocus_text_area_mounted_after_load_is_the_active_element() {
        let (backend, registry, world) = focus_harness();
        let realized = world.enter(|| {
            realize(&backend, &registry, runtime_vocabulary::builders::text_area().value("").autofocus(true).build())
        });
        let area = realized.collect_nodes().pop().expect("the area");
        let mut parent: web_glue::dom::Node = setup_mount_child();
        Host::insert(&mut *backend.borrow_mut(), &mut parent, area.clone());
        settle().await;
        assert!(active_is(&area));
        drop(realized);
    }

    /// The CrewForge command palette, end to end: an idea-ui `Field` with
    /// `autofocus` inside a `ModalPresentation::Top` `Modal` (presence →
    /// portal under `<body>` → focus trap) that opens after mount. The
    /// field's input must be the active element once the open settles, and
    /// the modal's `trap_focus` must not take it back.
    #[wasm_bindgen_test]
    async fn autofocus_field_inside_a_top_modal_is_focused_when_it_opens() {
        let (backend, registry, world) = focus_harness();
        let (open, realized) = world.enter(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            let open = signal(false);
            let tree = view()
                .child(idea_ui::Modal(idea_ui::ModalProps {
                    open: open.into(),
                    presentation: idea_ui::ModalPresentation::Top.into(),
                    content: (|| {
                        idea_ui::Field(&idea_ui::FieldProps {
                            autofocus: true,
                            ..Default::default()
                        })
                    })
                    .into(),
                    ..Default::default()
                }))
                .build();
            (open, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        let mut parent: web_glue::dom::Node = setup_mount_child();
        Host::insert(&mut *backend.borrow_mut(), &mut parent, root);
        settle().await;
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        assert!(
            doc.query_selector("[data-portal-id] input").unwrap().is_none(),
            "closed: no modal content yet"
        );

        open.set(true);
        world.flush();
        settle().await;
        let input = doc
            .query_selector("[data-portal-id] input")
            .unwrap()
            .expect("the modal's field mounted into its portal");
        let input: web_glue::dom::Node = input.unchecked_into();
        assert!(active_is(&input), "the autofocus field inside the open modal is focused");
        // One more turn: nothing (trap, presence) moves it afterwards.
        settle().await;
        assert!(active_is(&input), "the focus trap leaves an inside focus alone");
        drop(realized);
    }

    /// want_9bbf5f4f: a `view` with `safe_area` kept the class it mounted with
    /// while the same reactive style on a view without it switched. Both views
    /// here read one signal; they must wear the same class at every value.
    #[wasm_bindgen_test]
    async fn regression_safe_area_view_follows_a_reactive_style_variant() {
        use runtime_shared::{Length, SafeAreaSides, StyleApplication, StyleRules, StyleSheet};

        let (backend, registry, world) = focus_harness();
        let sheet = Rc::new(
            StyleSheet::new(|_| StyleRules::default())
                .variant("stand", "landscape", |_| StyleRules {
                    width: Some(Length::Px(280.0).into()),
                    ..Default::default()
                })
                .variant("stand", "portrait", |_| StyleRules {
                    width: Some(Length::Px(0.0).into()),
                    ..Default::default()
                }),
        );
        let (portrait, realized) = world.enter(|| {
            let portrait = signal(true);
            let styled = move || {
                let sheet = sheet.clone();
                move || {
                    let arm = if portrait.get() { "portrait" } else { "landscape" };
                    StyleApplication::new(sheet.clone()).with("stand", arm)
                }
            };
            let tree = view()
                .child(
                    runtime_vocabulary::builders::view()
                        .safe_area(SafeAreaSides::ALL)
                        .style(styled())
                        .build(),
                )
                .child(runtime_vocabulary::builders::view().style(styled()).build())
                .build();
            (portrait, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        let mut parent: web_glue::dom::Node = setup_mount_child();
        Host::insert(&mut *backend.borrow_mut(), &mut parent, root.clone());
        settle().await;

        let classes = || {
            let root: web_glue::dom::Element = root.clone().unchecked_into();
            let kids = root.children();
            let class = |i| kids.item(i).expect("a child view").class_name();
            (class(0), class(1))
        };
        let width = || {
            let root: web_glue::dom::Element = root.clone().unchecked_into();
            let kid = root.children().item(0).expect("the safe_area view");
            web_glue::dom::window()
                .unwrap()
                .get_computed_style(&kid)
                .unwrap()
                .unwrap()
                .get_property_value("width")
                .unwrap()
        };

        // Mounted in portrait: the portrait rule applies from the first frame.
        let (with_safe_area, without) = classes();
        assert_eq!(with_safe_area, without, "same style, same class at mount");
        assert_eq!(width(), "0px", "mounted in portrait: the portrait arm wins");

        portrait.set(false);
        world.flush();
        settle().await;
        let (with_safe_area_l, without_l) = classes();
        assert_eq!(with_safe_area_l, without_l, "the safe_area view followed the flip");
        assert_ne!(with_safe_area_l, with_safe_area, "the class actually changed");
        assert_eq!(width(), "280px");

        portrait.set(true);
        world.flush();
        settle().await;
        assert_eq!(classes().0, with_safe_area, "and back");
        assert_eq!(width(), "0px");
        drop(realized);
    }

    /// Timely (item 12): an `EdgeRide` carrier — absolute, insets 0, a
    /// `reveal` variant of transform arms driven by a `derived(..)` source,
    /// and `breakpoint lg` insets — lost its lg insets after about three
    /// content ⇄ calendar toggles at a 1180 px window. After every toggle the
    /// node's class must keep its `@media` lg rule, physically after its
    /// base rule, and (when this window is lg-wide) the computed insets must
    /// be the lg ones.
    #[wasm_bindgen_test]
    async fn edge_ride_keeps_its_breakpoint_across_variant_toggles() {
        use runtime_shared::{
            Easing, Length, Position, StyleApplication, StyleRules, StyleSheet, Tokenized, Transform, Transition,
        };
        let (backend, registry, world) = focus_harness();
        let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
        let arm = |t: Vec<Transform>, opacity: Option<f32>| {
            move |_: &runtime_shared::VariantSet| StyleRules {
                transform: Some(t.clone()),
                opacity: opacity.map(Tokenized::Literal),
                ..Default::default()
            }
        };
        let sheet = Rc::new(
            StyleSheet::new(move |_| StyleRules {
                position: Some(Position::Absolute),
                top: px(0.0),
                right: px(0.0),
                bottom: px(0.0),
                left: px(0.0),
                z_index: Some(4),
                transform_transition: Some(Transition::new(200, Easing::EaseOut)),
                opacity_transition: Some(Transition::new(150, Easing::EaseOut)),
                ..Default::default()
            })
            .variant("reveal", "content", arm(vec![Transform::TranslateX(Length::Percent(0.0)), Transform::TranslateX(Length::Px(0.0))], None))
            .variant("reveal", "rail", arm(vec![Transform::TranslateX(Length::Percent(0.0)), Transform::TranslateX(Length::Px(248.0))], Some(0.0)))
            .variant("reveal", "calendar", arm(vec![Transform::TranslateX(Length::Percent(100.0)), Transform::TranslateX(Length::Px(-8.0))], None))
            .variant("__bp_lg", "on", move |_| StyleRules {
                top: px(8.0),
                right: px(8.0),
                bottom: px(8.0),
                left: px(248.0),
                ..Default::default()
            }),
        );
        let (calendar, realized) = world.enter(|| {
            let calendar = signal(false);
            let sheet = sheet.clone();
            let style = move || {
                let arm = if calendar.get() { "calendar" } else { "content" };
                StyleApplication::new(sheet.clone()).with("reveal", arm)
            };
            // A sibling restyled by the same toggle (Timely's knob flips
            // with `reveal`): its class mints in the same turn as the
            // carrier's.
            let knob = move || {
                let w = if calendar.get() { 31.0 } else { 33.0 };
                Rc::new(StyleRules { width: Some(Tokenized::Literal(Length::Px(w))), ..Default::default() })
            };
            let tree = view()
                .child(runtime_vocabulary::builders::view().style(style).build())
                .child(runtime_vocabulary::builders::view().style(knob).build())
                .build();
            (calendar, realize(&backend, &registry, tree))
        });
        let root = realized.collect_nodes().pop().expect("one root");
        let mut parent: web_glue::dom::Node = setup_mount_child();
        let parent_el: web_glue::dom::Element = parent.clone().unchecked_into();
        parent_el.set_attribute("style", "position:relative;width:1180px;height:600px").unwrap();
        Host::insert(&mut *backend.borrow_mut(), &mut parent, root.clone());
        settle().await;
        let ride = || -> web_glue::dom::Element {
            let root: web_glue::dom::Element = root.clone().unchecked_into();
            root.children().item(0).expect("the carrier")
        };
        let wide = web_glue::dom::window().unwrap().inner_width().unwrap().as_f64().unwrap() >= 1024.0;
        let check = |step: &str| {
            let el = ride();
            let class = el.class_name();
            let sheet = backend.borrow_mut().sheet();
            let rules = sheet.css_rules().unwrap();
            let (mut base, mut media, mut dump) = (Vec::new(), Vec::new(), String::new());
            for i in 0..rules.length() {
                let r = rules.get(i).unwrap();
                let text = r.css_text();
                for c in class.split_whitespace() {
                    if text.contains(&format!(".{c} ")) || text.contains(&format!(".{c}{{")) {
                        dump.push_str(&format!("{i}: {text}\n"));
                        if r.dyn_ref::<web_glue::dom::CssMediaRule>().is_some() {
                            media.push(i);
                        } else {
                            base.push(i);
                        }
                    }
                }
            }
            assert!(
                !base.is_empty() && !media.is_empty() && base.iter().max() < media.iter().min(),
                "{step}: class `{class}` base {base:?} media {media:?}\n{dump}"
            );
            let media_text: String = media.iter().map(|i| rules.get(*i).unwrap().css_text()).collect();
            assert!(
                media_text.contains("min-width: 1024px") && media_text.contains("248px"),
                "{step}: the lg rule lost its insets: {media_text}"
            );
            if wide {
                let cs = web_glue::dom::window().unwrap().get_computed_style(&el).unwrap().unwrap();
                let left = cs.get_property_value("left").unwrap();
                assert_eq!(left, "248px", "{step}: lg left inset; class `{class}`\n{dump}");
            }
        };
        check("mount");
        for i in 0..8 {
            calendar.set(i % 2 == 0);
            world.flush();
            settle().await;
            check(&format!("toggle {}", i + 1));
        }
        web_glue::dom::console::log_1(&format!("edge ride probe: window lg-wide = {wide}").into());
        drop(realized);
    }

    /// REGRESSION (robot-e2e demo under `idealyst test --web`): the robot's
    /// `focused` for a text input read FALSE after `focus`, though the input
    /// was `document.activeElement`. A page without OS window focus (the
    /// headless test browser's, always) gets no `focus` event for
    /// `element.focus()`, and `focused` replayed those events. It now reads
    /// `document.activeElement` (`IntrospectionOps::is_focused`). A second
    /// window opened in front takes this page's window focus to reproduce it.
    #[cfg(feature = "robot")]
    #[wasm_bindgen_test]
    async fn regression_robot_focused_is_true_on_the_first_focus_after_mount() {
        use runtime_vocabulary::robot::{Query, Robot};
        let (backend, registry, world) = focus_harness();
        let realized = world.enter(|| {
            realize(
                &backend,
                &registry,
                runtime_vocabulary::builders::text_input().value("").test_id("first-focus").build(),
            )
        });
        let input = realized.collect_nodes().pop().expect("the input");
        let mut parent: web_glue::dom::Node = setup_mount_child();
        Host::insert(&mut *backend.borrow_mut(), &mut parent, input.clone());
        settle().await;
        // Take OS focus away from this page, as a headless `idealyst test
        // --web` page never has it: another window comes to the front.
        let js = |body: &str| {
            web_glue::js::Function::new_no_args(body).call0(&web_glue::JsValue::UNDEFINED).unwrap();
        };
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        js("window.__iyFocusThief = window.open('about:blank', '_blank');");
        settle().await;
        assert!(!doc.has_focus(), "the test page lost window focus");
        let robot = Robot::new();
        let el = robot.find(Query::test_id("first-focus")).expect("the input is registered");
        robot.focus(&el).unwrap();
        settle().await;
        assert!(active_is(&input), "the input took DOM focus");
        let state = robot.state(&el).unwrap().expect("a text input reports state");
        assert_eq!(
            state.focused,
            Some(true),
            "the robot reports the focus it just gave"
        );
        robot.blur(&el).unwrap();
        settle().await;
        let state = robot.state(&el).unwrap().expect("a text input reports state");
        assert_eq!(state.focused, Some(false), "and the blur");
        js("window.__iyFocusThief.close(); window.focus();");
        drop(realized);
    }

    /// want_2aeffd67: the robot commits a text box. `key Enter` reaches the
    /// field's `on_key_down`, and `blur` (or focusing another field) runs its
    /// `on_blur`, whether or not the page holds OS window focus. A browser
    /// fires no `blur` event in a page without it, which is every page an MCP
    /// session drives without `idealyst test`'s focus emulation, so a
    /// commit-on-blur field looked typed and never saved.
    #[cfg(feature = "robot")]
    async fn robot_commits_a_text_box(steal_window_focus: bool) {
        use runtime_shared::primitives::key::KeyOutcome;
        use runtime_shared::primitives::text_input::BlurOutcome;
        use runtime_vocabulary::builders::text_input;
        use runtime_vocabulary::caps::KeyChord;
        use runtime_vocabulary::robot::{Query, Robot};

        let (backend, registry, world) = focus_harness();
        let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let (on_key, on_blur) = (log.clone(), log.clone());
        let reentrant = backend.clone();
        let within = log.clone();
        let realized = world.enter(|| {
            let tree = runtime_vocabulary::builders::view()
                .on_focus(move |entered| {
                    if !entered {
                        within.borrow_mut().push("left".into());
                    }
                })
                .child(
                    text_input()
                        .value("")
                        .test_id("commit-a")
                        .on_key_down(move |e| {
                            if e.key == "Enter" {
                                on_key.borrow_mut().push("enter".into());
                            }
                            KeyOutcome::Default
                        })
                        .on_blur(move || {
                            // An author handler may re-enter the backend (a
                            // restyle): the robot must not hold a borrow here.
                            let _not_borrowed = reentrant.borrow_mut();
                            on_blur.borrow_mut().push("blur".into());
                            BlurOutcome::Allow
                        })
                        .build(),
                )
                .child(text_input().value("").test_id("commit-b").build())
                .build();
            realize(&backend, &registry, tree)
        });
        let root = realized.collect_nodes().pop().expect("one root");
        let mut parent: web_glue::dom::Node = setup_mount_child();
        Host::insert(&mut *backend.borrow_mut(), &mut parent, root);
        settle().await;
        let js = |body: &str| {
            web_glue::js::Function::new_no_args(body).call0(&web_glue::JsValue::UNDEFINED).unwrap();
        };
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        if steal_window_focus {
            js("window.__iyFocusThief = window.open('about:blank', '_blank');");
            settle().await;
            assert!(!doc.has_focus(), "the test page lost window focus");
        }
        let robot = Robot::new();
        let a = robot.find(Query::test_id("commit-a")).expect("a");
        let b = robot.find(Query::test_id("commit-b")).expect("b");

        robot.focus(&a).unwrap();
        settle().await;
        robot.press_key(None, &KeyChord::parse("Enter").unwrap()).unwrap();
        settle().await;
        assert_eq!(*log.borrow(), ["enter"], "key Enter reaches on_key_down");

        robot.blur(&a).unwrap();
        settle().await;
        // The focus-within listener hears the same event, each element once.
        assert_eq!(log.borrow().iter().filter(|l| *l == "blur").count(), 1, "{:?}", log.borrow());
        assert!(log.borrow().iter().any(|l| l == "enter"));
        assert_eq!(robot.state(&a).unwrap().unwrap().focused, Some(false));

        robot.focus(&a).unwrap();
        settle().await;
        robot.focus(&b).unwrap();
        settle().await;
        let blurs = || log.borrow().iter().filter(|l| *l == "blur").count();
        assert_eq!(blurs(), 2, "focusing another field blurs this one: {:?}", log.borrow());

        robot.blur(&b).unwrap();
        settle().await;
        assert_eq!(blurs(), 2, "a's handler stays quiet when b blurs");
        if steal_window_focus {
            js("window.__iyFocusThief.close(); window.focus();");
        }
        drop(realized);
    }

    #[cfg(feature = "robot")]
    #[wasm_bindgen_test]
    async fn regression_robot_commits_a_text_box_in_a_focused_page() {
        robot_commits_a_text_box(false).await;
    }

    #[cfg(feature = "robot")]
    #[wasm_bindgen_test]
    async fn regression_robot_commits_a_text_box_without_window_focus() {
        robot_commits_a_text_box(true).await;
    }

    /// REGRESSION (robot-e2e demo in Firefox, whose headless window never
    /// holds OS focus): Tab into a field inside a view with `on_focus` moved
    /// focus, but the view's focus-within stayed `false`. The robot delivers
    /// the `focusin` the browser withholds from an unfocused page, and the
    /// listener reported `:focus-visible` of the target — which matches
    /// nothing in a document without focus. Chromium under `idealyst test`
    /// emulates focus, so it never showed there; a second window in front
    /// takes this page's focus to reproduce it in any browser.
    #[cfg(feature = "robot")]
    #[wasm_bindgen_test]
    async fn regression_robot_tab_into_a_view_reports_focus_within_without_window_focus() {
        use runtime_vocabulary::builders::text_input;
        use runtime_vocabulary::caps::KeyChord;
        use runtime_vocabulary::robot::{Query, Robot};

        let (backend, registry, world) = focus_harness();
        let heard: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
        let within = heard.clone();
        let realized = world.enter(|| {
            let tree = runtime_vocabulary::builders::view()
                .child(text_input().value("").test_id("fw-outer").build())
                .child(
                    runtime_vocabulary::builders::view()
                        .on_focus(move |focused| within.borrow_mut().push(focused))
                        .child(text_input().value("").test_id("fw-inner").build())
                        .build(),
                )
                .build();
            realize(&backend, &registry, tree)
        });
        let root = realized.collect_nodes().pop().expect("one root");
        let mut parent: web_glue::dom::Node = setup_mount_child();
        Host::insert(&mut *backend.borrow_mut(), &mut parent, root);
        settle().await;
        let js = |body: &str| {
            web_glue::js::Function::new_no_args(body).call0(&web_glue::JsValue::UNDEFINED).unwrap();
        };
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        js("window.__iyFocusThief = window.open('about:blank', '_blank');");
        settle().await;
        assert!(!doc.has_focus(), "the test page lost window focus");

        let robot = Robot::new();
        let outer = robot.find(Query::test_id("fw-outer")).expect("outer");
        let inner = robot.find(Query::test_id("fw-inner")).expect("inner");
        robot.focus(&outer).unwrap();
        settle().await;
        robot.press_key(None, &KeyChord::parse("Tab").unwrap()).unwrap();
        settle().await;
        assert_eq!(robot.state(&inner).unwrap().unwrap().focused, Some(true), "Tab moved focus inside");
        assert_eq!(heard.borrow().last(), Some(&true), "the view heard focus arrive: {:?}", heard.borrow());

        robot.press_key(None, &KeyChord::parse("Shift+Tab").unwrap()).unwrap();
        settle().await;
        assert_eq!(heard.borrow().last(), Some(&false), "and leave: {:?}", heard.borrow());
        js("window.__iyFocusThief.close(); window.focus();");
        drop(realized);
    }

    /// Let queued timers and microtasks run for `ms` (a timer, not an
    /// animation frame: a headless page is never painted, so it gets none).
    async fn wait_ms(ms: i32) {
        let promise = web_glue::js::Promise::new(&mut |resolve, _reject| {
            web_glue::dom::window()
                .unwrap()
                .set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms)
                .unwrap();
        });
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// One screen's worth of interactive elements: every primitive whose
    /// DOM listeners the element owns for its lifetime.
    fn interactive_screen() -> runtime_scene::Element {
        use runtime_vocabulary::builders::{pressable, scroll_view, text_input};
        view()
            .child(
                view()
                    .on_touch(Rc::new(|_| runtime_shared::TouchResponse::default()))
                    .on_hover(|_| {})
                    .on_focus(|_| {})
                    .child(text().content("touch"))
                    .build(),
            )
            .child(pressable(|| {}).child(text().content("press")).build())
            .child(button().label("button").on_press(|| {}).build())
            .child(scroll_view().on_scroll(|_, _| {}).child(text().content("scroll")).build())
            .child(text_input().value("").build())
            .build()
    }

    /// REGRESSION (CrewForge: ~3,560 DOM nodes and ~5,600 listeners kept
    /// per visit to a virtualized Table screen, the page stalling near
    /// 100k nodes): a discarded subtree's elements were never freed. A
    /// listener the element owns (press, touch, hover, focus, scroll)
    /// captures a handle to that element, so the element held its listener,
    /// the listener's Rust closure held the element's slot in the JS handle
    /// table, and no garbage collection could break the loop: the whole
    /// detached screen stayed reachable. Releasing the subtree now drops
    /// those closures, so the handle and closure counts return to where
    /// they were, with no collection needed.
    #[wasm_bindgen_test]
    async fn regression_released_subtree_frees_its_element_handles_and_listeners() {
        if crate::tests::skip_in_webkit(crate::tests::NEEDS_WINDOW_GC) {
            return;
        }
        let (backend, registry, world) = focus_harness();
        let cycle = || {
            let realized = world.enter(|| realize(&backend, &registry, interactive_screen()));
            let root = realized.collect_nodes().pop().expect("one root");
            let mut parent: web_glue::dom::Node = setup_mount_child();
            Host::insert(&mut *backend.borrow_mut(), &mut parent, root.clone());
            // What the scene does when it throws a subtree away: tell the
            // host while it is assembled, detach it, drop its scopes.
            Host::release_subtree(&mut *backend.borrow_mut(), &root);
            Host::remove_child(&mut *backend.borrow_mut(), &parent, &root);
            drop(realized);
            let _ = parent.parent_node().map(|p| p.remove_child(&parent));
        };
        // Once to load what is created on first use (shims, style rules).
        cycle();
        wait_ms(50).await;
        // Earlier tests' dropped elements are freed by GC finalizers, which
        // must not land between the two reads (`collect_earlier_garbage`).
        crate::tests::collect_earlier_garbage().await;
        let (handles, closures) = (JsValue::live_count(), web_glue::Closure::live_count());
        for _ in 0..5 {
            cycle();
        }
        wait_ms(50).await;
        assert_eq!(
            web_glue::Closure::live_count(),
            closures,
            "five discarded screens left their listener closures registered"
        );
        assert_eq!(JsValue::live_count(), handles, "five discarded screens left element handles in the table");
    }

    /// REGRESSION (dev web builds, 10.3.2: `Memory.getDOMCounters` nodes
    /// climbed a fixed amount per round trip between two routes while
    /// the live document stayed flat): under `idealyst dev` the page is a
    /// wire client, and the client's node table held a handle to every
    /// node it replayed. A left screen was detached but never forgotten,
    /// so it stayed as detached DOM, with its press listeners' closures
    /// (which this backend's `release_subtree` frees) never released.
    /// `ReleaseSubtree` now reaches the client, which releases the
    /// subtree here and drops its own handles.
    #[cfg(feature = "runtime-server")]
    #[wasm_bindgen_test]
    async fn regression_a_dev_client_frees_a_screen_the_app_left() {
        use wire::{Command, HandlerId, NodeId};
        let (backend, _registry, _world) = focus_harness();
        let (tx, _rx) = std::sync::mpsc::channel::<wire::AppToDev>();
        let mut client = dev_client::WireBackend::new_with_shared(backend.clone(), tx);
        let apply = |client: &mut dev_client::WireBackend<WebBackend>, cmds: Vec<Command>| {
            client.apply_batch(cmds).expect("every command applies");
        };
        // The navigator's outlet, mounted once.
        apply(&mut client, vec![Command::CreateView { id: NodeId(1), a11y: Default::default() }, Command::Finish { root: NodeId(1) }]);

        let mut next = 2u64;
        let mut visit = |client: &mut dev_client::WireBackend<WebBackend>| {
            let (screen, press, label) = (NodeId(next), NodeId(next + 1), NodeId(next + 2));
            next += 3;
            apply(
                client,
                vec![
                    Command::CreateView { id: screen, a11y: Default::default() },
                    Command::CreateButton {
                        id: press,
                        label: "go".into(),
                        on_click: HandlerId(1),
                        leading_icon: None,
                        trailing_icon: None,
                        a11y: Default::default(),
                    },
                    Command::CreateText { id: label, content: "screen".into(), a11y: Default::default(), selectable: false },
                    Command::Insert { parent: screen, child: press },
                    Command::Insert { parent: screen, child: label },
                    Command::Insert { parent: NodeId(1), child: screen },
                ],
            );
            // Leaving it: what the recorder sends for a disposed screen.
            apply(
                client,
                vec![
                    Command::ClearChildren { node: NodeId(1) },
                    Command::ReleaseSubtree { root: screen, nodes: vec![screen, press, label] },
                ],
            );
        };
        // Once to load what is created on first use.
        visit(&mut client);
        wait_ms(50).await;
        let (handles, closures, held) = (JsValue::live_count(), web_glue::Closure::live_count(), client.node_count());
        for _ in 0..5 {
            visit(&mut client);
        }
        wait_ms(50).await;
        assert_eq!(client.node_count(), held, "the client still holds the screens it left");
        assert_eq!(web_glue::Closure::live_count(), closures, "the left screens' listener closures are still registered");
        assert_eq!(JsValue::live_count(), handles, "the left screens' elements are still in the handle table");
    }

    fn setup_mount_append(node: &web_glue::dom::Node) {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        doc.get_element_by_id("app").unwrap().append_child(node).unwrap();
    }

    /// A fresh connected `div` under `#app` to insert into.
    fn setup_mount_child() -> web_glue::dom::Node {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let div = doc.create_element("div").unwrap();
        doc.get_element_by_id("app").unwrap().append_child(&div).unwrap();
        div.unchecked_into()
    }

    // ---- focusable view (`primitives::focusable`) ----

    /// What a focusable view's handlers saw.
    #[derive(Default)]
    struct FocusLog {
        keys: RefCell<Vec<String>>,
        texts: RefCell<Vec<(String, runtime_shared::TextEventSource)>>,
        focus: RefCell<Vec<bool>>,
    }

    /// Realize a focusable view (with `on_text` when `text`) holding one
    /// child, attach it under `#app`, and return its div, its handle and
    /// the log. The handler prevents Tab and `x`.
    #[allow(clippy::type_complexity)]
    fn focusable_view(
        text: bool,
    ) -> (web_glue::dom::Node, runtime_shared::ViewHandle, Rc<FocusLog>, (Realized<web_glue::dom::Node>, Rc<RefCell<WebBackend>>, World)) {
        let (backend, registry, world) = focus_harness();
        let log = Rc::new(FocusLog::default());
        let slot: Rc<RefCell<Option<runtime_shared::ViewHandle>>> = Rc::new(RefCell::new(None));
        let realized = world.enter(|| {
            let (l1, l2, l3, s) = (log.clone(), log.clone(), log.clone(), slot.clone());
            let mut b = view()
                .focusable(true)
                .on_key_down(move |ev| {
                    l1.keys.borrow_mut().push(ev.key.clone());
                    if ev.key == "Tab" || ev.key == "x" {
                        primitives::key::KeyOutcome::PreventDefault
                    } else {
                        primitives::key::KeyOutcome::Default
                    }
                })
                .on_focus_change(move |f| l2.focus.borrow_mut().push(f))
                .on_handle(move |h| *s.borrow_mut() = Some(h))
                .child(text_el("row"));
            if text {
                b = b.on_text(move |ev| l3.texts.borrow_mut().push((ev.text.clone(), ev.source)));
            }
            realize(&backend, &registry, b.build())
        });
        let root = realized.collect_nodes().pop().expect("one root");
        setup_mount_append(&root);
        let handle = slot.borrow_mut().take().expect("handle filled");
        (root, handle, log, (realized, backend, world))
    }

    fn text_el(s: &str) -> Element {
        text().content(s.to_string()).build()
    }

    fn el(n: &web_glue::dom::Node) -> web_glue::dom::Element {
        n.clone().unchecked_into()
    }

    /// Dispatch a cancelable, bubbling key event; `true` when not prevented.
    fn fire_key(target: &web_glue::dom::Node, ty: &str, key: &str) -> bool {
        let init = web_glue::dom::KeyboardEventInit::new();
        init.set_bubbles(true);
        init.set_cancelable(true);
        init.set_key(key);
        let ev = web_glue::dom::KeyboardEvent::new_with_keyboard_event_init_dict(ty, &init).unwrap();
        target.dispatch_event(&ev).unwrap()
    }

    /// Put `value` in the sink and fire the `input` the browser would, with
    /// its `inputType` and `isComposing`.
    fn fire_input(sink: &web_glue::dom::HtmlTextAreaElement, value: &str, input_type: &str, composing: bool) {
        sink.set_value(value);
        let init = web_glue::dom::EventInit::new();
        init.set_bubbles(true);
        let ev = web_glue::dom::Event::new_with_event_init_dict("input", &init).unwrap();
        let v: &JsValue = ev.as_ref();
        v.set("inputType", &JsValue::from_str(input_type)).unwrap();
        v.set("isComposing", &JsValue::from_bool(composing)).unwrap();
        sink.dispatch_event(&ev).unwrap();
    }

    /// REGRESSION (ade's terminal, #3034): a plain view could not take
    /// focus, so ade kept a 1×1 transparent `text_area` inside its terminal
    /// to hear keys. A focusable view is itself a tab stop, `focus()` lands
    /// on it with no extra element, and its key handler runs first and can
    /// stop Tab's default.
    #[wasm_bindgen_test]
    async fn regression_keys_only_focusable_view_takes_focus_without_an_extra_element() {
        let (root, handle, log, realized) = focusable_view(false);
        assert_eq!(el(&root).get_attribute("tabindex").as_deref(), Some("0"), "a tab stop");
        assert_eq!(root.child_nodes().length(), 1, "no sink without on_text");
        handle.focus();
        settle().await;
        assert!(active_is(&root), "the view's own div holds focus");
        assert!(!fire_key(&root, "keydown", "Tab"), "a prevented Tab is defaultPrevented");
        assert!(fire_key(&root, "keydown", "a"), "an unprevented key keeps its default");
        assert!(fire_key(&root, "keyup", "a"), "no on_key_up: the release passes through");
        assert_eq!(*log.keys.borrow(), vec!["Tab".to_string(), "a".to_string()]);
        handle.blur();
        settle().await;
        assert!(!active_is(&root));
        assert_eq!(*log.focus.borrow(), vec![true, false], "own focus, deduped");
        drop(realized);
    }

    /// A key aimed at something inside the view (a field, a nested
    /// focusable view) is not this view's.
    #[wasm_bindgen_test]
    async fn focusable_view_ignores_keys_aimed_at_a_descendant() {
        let (root, _handle, log, realized) = focusable_view(false);
        let child = root.first_child().unwrap();
        fire_key(&child, "keydown", "a");
        assert!(log.keys.borrow().is_empty());
        drop(realized);
    }

    /// With `on_text` the view holds a hidden textarea as its last child,
    /// which is what takes focus (tab stop), and a press on the div hands
    /// focus to it.
    #[wasm_bindgen_test]
    async fn text_view_focuses_its_sink_and_a_press_on_the_div_reaches_it() {
        let (root, handle, log, realized) = focusable_view(true);
        let sink = crate::primitives::focusable::text_sink(&root).expect("a sink");
        assert_eq!(el(&root).get_attribute("tabindex").as_deref(), Some("-1"));
        assert_eq!(sink.get_attribute("tabindex").as_deref(), Some("0"));
        handle.focus();
        settle().await;
        assert!(active_is(sink.as_ref()), "focus() lands on the sink");
        handle.blur();
        settle().await;
        // A press focuses the div (tabindex -1); it hands focus on.
        let _ = root.clone().unchecked_into::<web_glue::dom::HtmlElement>().focus();
        settle().await;
        assert!(active_is(sink.as_ref()), "a press on the div ends on the sink");
        assert_eq!(log.focus.borrow().first(), Some(&true));
        assert_eq!(log.focus.borrow().iter().filter(|f| **f).count(), 2, "div→sink is one focus, not two");
        drop(realized);
    }

    /// A paste and an input method's commit each reach `on_text` once, with
    /// their source, and leave the sink empty; text while composing and an
    /// empty input report nothing.
    #[wasm_bindgen_test]
    async fn text_view_reports_paste_and_ime_commit_once_and_empties_the_sink() {
        let (root, _handle, log, realized) = focusable_view(true);
        let sink = crate::primitives::focusable::text_sink(&root).unwrap();
        fire_input(&sink, "ls -la\n", "insertFromPaste", false);
        assert_eq!(sink.value(), "", "emptied after the paste");
        fire_input(&sink, "に", "insertCompositionText", true);
        fire_input(&sink, "日本", "insertCompositionText", true);
        assert_eq!(sink.value(), "日本", "kept while composing");
        let _ = sink.dispatch_event(&web_glue::dom::Event::new("compositionend").unwrap());
        // Firefox follows the commit with a non-composing input.
        fire_input(&sink, "", "insertCompositionText", false);
        fire_input(&sink, "a", "insertText", false);
        assert_eq!(sink.value(), "");
        use runtime_shared::TextEventSource::*;
        assert_eq!(
            *log.texts.borrow(),
            vec![("ls -la\n".to_string(), Paste), ("日本".to_string(), Ime), ("a".to_string(), Typed)]
        );
        drop(realized);
    }

    /// A key the view prevents is not typed: the sink's `keydown` default
    /// is stopped (the browser then fires no `input`), and Enter's line
    /// break is refused at `beforeinput`.
    #[wasm_bindgen_test]
    async fn text_view_prevents_keys_at_the_sink_and_refuses_enter_as_text() {
        let (root, _handle, log, realized) = focusable_view(true);
        let sink = crate::primitives::focusable::text_sink(&root).unwrap();
        assert!(!fire_key(sink.as_ref(), "keydown", "x"), "the view's handler hears the sink's keys");
        assert_eq!(*log.keys.borrow(), vec!["x".to_string()]);
        let init = web_glue::dom::EventInit::new();
        init.set_cancelable(true);
        let ev = web_glue::dom::Event::new_with_event_init_dict("beforeinput", &init).unwrap();
        AsRef::<JsValue>::as_ref(&ev).set("inputType", &JsValue::from_str("insertLineBreak")).unwrap();
        assert!(!sink.dispatch_event(&ev).unwrap(), "Enter's line break is refused");
        drop(realized);
    }

    /// The sink stays the view's last child through `insert`, `insert_at`
    /// at the end and `clear_children`, so the reconciler's child indices
    /// stay right.
    #[wasm_bindgen_test]
    async fn text_sink_stays_last_through_inserts_and_clears() {
        let (mut root, _handle, _log, realized) = focusable_view(true);
        let backend = realized.1.clone();
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let mk = || -> web_glue::dom::Node { doc.create_element("i").unwrap().unchecked_into() };
        let is_sink_last = |n: &web_glue::dom::Node| {
            el(&n.last_child().unwrap()).has_attribute(crate::primitives::focusable::SINK_ATTR)
        };
        Host::insert(&mut *backend.borrow_mut(), &mut root, mk());
        assert!(is_sink_last(&root), "insert");
        Host::insert_many(&mut *backend.borrow_mut(), &mut root, vec![mk(), mk()]);
        assert!(is_sink_last(&root), "insert_many");
        let n = root.child_nodes().length() as usize - 1;
        Host::insert_at(&mut *backend.borrow_mut(), &mut root, mk(), n);
        assert!(is_sink_last(&root), "insert_at the end");
        assert_eq!(root.child_nodes().length() as usize, n + 2);
        Host::clear_children(&mut *backend.borrow_mut(), &root);
        assert_eq!(root.child_nodes().length(), 1, "only the sink survives a clear");
        assert!(is_sink_last(&root));
        drop(realized);
    }

    /// Turning `focusable` off drops a held focus and takes the view out of
    /// the tab order; `focus()` then does nothing.
    #[wasm_bindgen_test]
    async fn focusable_off_blurs_and_refuses_focus() {
        let (root, handle, log, realized) = focusable_view(false);
        handle.focus();
        settle().await;
        assert!(active_is(&root));
        crate::primitives::focusable::set_focusable(&root, false);
        assert!(!active_is(&root), "turned off while focused: blurred");
        assert!(!el(&root).has_attribute("tabindex"));
        handle.focus();
        settle().await;
        assert!(!active_is(&root), "not focusable: focus() is a no-op");
        assert_eq!(*log.focus.borrow(), vec![true, false]);
        drop(realized);
    }
}
