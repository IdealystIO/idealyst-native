//! The wgpu backend's runtime front: [`runtime_scene::Host`] plus every
//! `runtime_vocabulary::caps` capability trait implemented on
//! [`WgpuBackend`], the [`start`] / [`start_in_world`] mount paths, and
//! the flush driver.
//!
//! Each trait method is a thin adapter onto the backend's inherent
//! `*_impl` methods (`backend_impl.rs`), which own the GPU mechanism —
//! node/Taffy tree building, text, the animator, style→render
//! projection. The only logic added here is the author-callback
//! wrapping described under *Flush driver*. Parallels
//! `backend-macos/src/newcore.rs` and `backend-web/src/newcore.rs`.
//!
//! Capability notes:
//! - `LifecycleOps::is_hydrating` is always `false` (no hydration on native).
//! - `TextOps`' js-binding methods and the web-flavored `DocumentOps`
//!   methods resolve to the trait-default no-ops
//!   (`supports_js_text_bindings` is `false`).
//! - `StyleOps` class-minting returns the trait-default `None`, so the
//!   vocabulary's `attach_style` takes the `apply_styled_variants` path;
//!   token updates re-fire through the theme-cohort driver
//!   (`token_updates_propagate_via_cascade` is `false`).
//! - `NavigatorOps` and `WireBindingOps` are all trait defaults.
//!
//! # Boot path — [`start`]
//!
//! Client-render-only mount of a `runtime_scene::Element` tree against
//! the live GPU node tree through the registry. The windowed shell
//! (`host-winit`) owns the winit event loop / window / wgpu surface and
//! constructs the interaction [`crate::Host`] (which builds the
//! `WgpuBackend` and installs the global self-handle); THIS function
//! owns everything from "backend exists" onward. `host_winit::run` is
//! the all-in-one windowed entry apps call; the `headless::Screenshotter`
//! path drives the same `start` against its own backend for offscreen
//! captures.
//!
//! Sequence:
//!
//! 1. Install the default monotonic time source (without it the
//!    animation clock and `PhaseTimer` read 0), then
//!    `runtime_vocabulary::backend::install_env_services` for the
//!    ambient environment reads (current platform, color scheme, URL
//!    opener, full-screen setter, AX announcer). Both precede the
//!    build — a component body may read `platform()` while constructing.
//! 2. `Registry` (`register_builtins` + the `register` seam) + `World` +
//!    `world.enter(realize)`.
//! 3. `runtime_shared::scheduling::drain_buffered_microtasks()` — a no-op
//!    under the winit scheduler (which has no buffering window; deferred
//!    build microtasks arrive as 0 ms timers on the event loop), but
//!    load-bearing under the **headless buffering scheduler**
//!    (`headless.rs`), where every microtask queued during the build —
//!    including a buffered [`schedule_flush`] — buffers and must commit
//!    here, before `finish`, so a one-shot capture renders the settled
//!    tree. Must run with NO backend borrow held (drained tasks
//!    re-borrow the backend).
//! 4. `finish(root)` — records the single root in `backend.roots` (the
//!    renderer's frame walk starts there) and requests a redraw.
//! 5. `world.flush()` — commit anything staged during mount (ref-fill
//!    callbacks, handler setup) before the first paint.
//! 6. Install the flush driver ([`crate::dispatch_hook`] +
//!    `FLUSH_WORLD`), retain `{Realized, backend, registry, world}` in
//!    the returned [`NewCoreApp`]. The windowed host `std::mem::forget`s
//!    it (the process exits with the event loop).
//!
//! **Hydration is NOT in scope** (native never hydrates).
//!
//! # Flush driver
//!
//! The kernel stages writes; nothing is observable until the driver
//! calls [`World::flush`]. There is no event monitor and no per-frame
//! safety net — coverage is exact:
//!
//! 1. **Author-callback wrapping (this module).** Every callback-taking
//!    capability impl below wraps the author callback before handing it
//!    to the backend: press/click, input/change, toggle, slider, scroll,
//!    hover, wheel, touch, key, blur/focus, file-drop, image load/error,
//!    link activation, portal dismiss, graphics lifecycle, virtualizer
//!    row mount/release/measure, state setters, and the app-level key
//!    handler. The wrapper calls the author fn, then [`schedule_flush`]
//!    — one deduped `runtime_shared::scheduling::schedule_microtask` →
//!    `world.flush()`. The interaction `Host` (`host.rs`) dispatches
//!    *these wrapped closures* from whatever surface invokes them —
//!    winit `WindowEvent`s, the on-screen keyboard router,
//!    momentum-scroll ticks inside `Host::tick` — so every author entry
//!    through the interaction layer is covered without `host.rs` knowing
//!    about the world.
//! 2. **Post-dispatch hook ([`crate::dispatch_hook`]).** Author code
//!    also runs from the scheduler: `after_ms` timers,
//!    `after_animation_frame` one-shots, and `raf_loop` iterations. The
//!    `host-winit` scheduler fires the thread-local hook after each such
//!    callback ([`start`] installs [`schedule_flush`] into the slot).
//!    Scheduled *microtasks* deliberately do NOT fire the hook — on this
//!    host a microtask IS a 0 ms timer, and the flush itself rides one,
//!    so hooking microtasks would re-arm the flush forever (see
//!    `dispatch_hook`'s module docs).
//!
//! **No frame-tick safety net** — the winit host has no AppKit-style
//! control tracking loop that bypasses installed callbacks (every input
//! reaches author code through the wrapped closures above), so there is
//! nothing left for a per-frame poll to catch. Same as iOS/Android.
//!
//! Residual surfaces NOT covered:
//! - Registry-mounted third-party primitives (`ExternalOps`) that
//!   install their own callbacks must call [`schedule_flush`] after
//!   author code themselves.
//! - Native navigator header chrome: the vocabulary navigator handlers
//!   never reach a backend navigator cap here (see the `NavigatorOps`
//!   impl), so the skin-painted back button is never mounted.
//! - Futures: no async executor is installed on this host
//!   (`runtime_shared::driver::install_async_executor` is never called
//!   for wgpu); when one is added it must fire the dispatch hook per
//!   poll like web's.
//!
//! Everything funnels through [`schedule_flush`]/`flush_now`, which
//! skips re-entrant flushes (`world.is_flushing()`) — belt and braces;
//! a queued microtask can't actually preempt a synchronous flush.

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use runtime_scene::{realize, Element, Host, Realized, Registry};
use runtime_shared::accessibility::{
    AccessibilityProps, AccessibilityTree, LiveRegionPriority, Role,
};
use runtime_shared::animation::AnimProp;
use runtime_shared::assets::{AssetId, AssetSource, AssetTag};
use runtime_shared::primitives;
use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::styled_text::TextRun;
use runtime_shared::{
    Action, Color, ColorScheme, Easing, Platform, SafeAreaSides, StateBits, StyleRules,
    TouchHandler, VirtualizerCallbacks,
};
use runtime_vocabulary::caps;
use runtime_world::World;

use crate::node::WgpuNode;
use crate::WgpuBackend;

// Re-exported so the host shell (`host-winit`) and app wrappers can
// name the boot-path types without a direct runtime-scene dependency —
// mirrors `backend_macos::newcore`.
pub use runtime_scene::Element as SceneElement;
pub use runtime_scene::Registry as SceneRegistry;

// ===========================================================================
// Boot path
// ===========================================================================

thread_local! {
    /// The world the flush driver commits. Kept out of [`NewCoreApp`]'s
    /// custody so [`schedule_flush`] never touches app state (a flush can
    /// run while the app value is mid-construction inside [`start`]).
    static FLUSH_WORLD: RefCell<Option<World>> = const { RefCell::new(None) };
    /// Dedup flag: one queued flush microtask at a time.
    static FLUSH_QUEUED: Cell<bool> = const { Cell::new(false) };
    /// Weak handle to the mounted backend, for diagnostics
    /// ([`with_backend`]) — the GPU analogue of the macOS smoke's
    /// NSApplication window walk (this backend has no global window to
    /// count views under, so the boot path exposes its own seam).
    static BACKEND: RefCell<Option<Weak<RefCell<WgpuBackend>>>> = const { RefCell::new(None) };
}

/// Everything the boot path must keep alive. Field order is drop order:
/// the realized tree unmounts before the collected top-level state
/// (embedded boots) and the world (its slots' owner) die.
/// The windowed host typically `std::mem::forget`s this before entering
/// the event loop (the process exits with the event loop).
pub struct NewCoreApp {
    realized: Realized<WgpuNode>,
    /// Embedded boots only ([`start_in_world`]): the `collect_owned`
    /// harvest of the build — top-level effects (AV bind keepalives,
    /// scoped-scheduling anchors) that would otherwise be owned by the
    /// EMBEDDING world's root and leak past this app's unmount. `None`
    /// on the windowed [`start`] path, where the world is app-lifetime
    /// and root ownership is exactly right.
    owned: Option<runtime_world::Owned>,
    _backend: Rc<RefCell<WgpuBackend>>,
    _registry: Rc<Registry<WgpuBackend>>,
    world: World,
    /// True for [`start_in_world`] boots — [`stop`] then leaves the
    /// host-lifetime driver state alone (see `stop`'s comments).
    embedded: bool,
}

impl NewCoreApp {
    /// Borrow the live tree (tests, diagnostics).
    pub fn with_realized<R>(&self, f: impl FnOnce(&Realized<WgpuNode>) -> R) -> R {
        f(&self.realized)
    }

    /// The mounted world (tests can flush it explicitly).
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Unmount: drops the `Realized` (cleanups fire, nodes detach from
    /// the live tree's point of view), uninstalls the flush driver, and
    /// drops the world. Primarily for tests; a windowed app forgets the
    /// value instead.
    ///
    /// Embedded boots ([`start_in_world`]) deliberately do NOT clear
    /// `FLUSH_WORLD` or the dispatch hook: the world belongs to the
    /// embedding host and outlives this app, and a REPLACEMENT embedded
    /// app may already have mounted before this one drops (the
    /// swap-remount ordering isn't guaranteed) — clearing here would
    /// sever the replacement's author-callback flush path. A stray
    /// `schedule_flush` against the host world is a benign no-op-shaped
    /// flush. The `BACKEND` diagnostic weak IS cleared when it still
    /// points at this app's backend (pointer-compared, so a
    /// replacement's install survives).
    pub fn stop(self) {
        if !self.embedded {
            crate::dispatch_hook::clear_dispatch_hook();
            set_viewport_sink(None);
            set_scale_sink(None);
            set_flush_world(None);
            BACKEND.with(|b| *b.borrow_mut() = None);
        } else {
            BACKEND.with(|b| {
                let mut slot = b.borrow_mut();
                let is_this = slot
                    .as_ref()
                    .and_then(Weak::upgrade)
                    .is_some_and(|rc| Rc::ptr_eq(&rc, &self._backend));
                if is_this {
                    *slot = None;
                }
            });
        }
        drop(self);
    }
}

/// Mount an element tree into an already-constructed backend.
///
/// The host must have: constructed the backend (typically via
/// [`crate::Host::new`], which also installs the global self-handle the
/// animation writers use) and installed a scheduler (the flush driver
/// rides `schedule_microtask`; the winit host installs its scheduler
/// before the event loop runs, the headless path installs the buffering
/// scheduler). See the module docs for the exact sequence and
/// `host_winit::run` for the canonical windowed caller.
///
/// `register` runs after [`runtime_vocabulary::register_builtins`], so
/// apps/SDKs can register their own payload handlers on the same
/// registry before the tree realizes. The build closure runs inside
/// `world.enter`, so free `signal()`/`effect()` calls work; top-level
/// creations are world-root-owned (they live until app teardown).
#[inline]
pub fn start(
    backend: Rc<RefCell<WgpuBackend>>,
    register: impl FnOnce(&mut Registry<WgpuBackend>),
    build: impl FnOnce() -> Element,
) -> NewCoreApp {
    // `#[inline]` is load-bearing: a plain non-generic `pub` fn is
    // codegen'd into the rlib and can survive to the final link,
    // instantiating `register_builtins_with::<_, AllBuiltins>` and
    // re-anchoring the WHOLE builtin vocabulary even for an app that
    // selected a smaller set through `start_with`.
    start_with::<runtime_vocabulary::AllBuiltins, _, _>(backend, register, build)
}

/// [`start`], booting only the builtin primitives `S` selects.
///
/// Compile-time selection: an unselected primitive's registration folds
/// away, nothing names its handler, and the linker drops it along with
/// the backend code it alone reached. See
/// [`runtime_vocabulary::BuiltinSet`]. Realizing a payload this set
/// omits panics at mount.
pub fn start_with<S, R, B>(
    backend: Rc<RefCell<WgpuBackend>>,
    register: R,
    build: B,
) -> NewCoreApp where
    S: runtime_vocabulary::BuiltinSet,
    R: FnOnce(&mut Registry<WgpuBackend>),
    B: FnOnce() -> Element,
{
    // Monotonic clock (step 1 in the module docs). Idempotent, first
    // install wins. The platform identity comes from the active skin
    // (`NativeSkin` reports the real host OS; sim skins report their
    // pretend platform).
    let platform = backend.borrow().platform_impl();
    runtime_shared::time::install_default_time_source(platform);

    // Ambient environment services (platform identity, color scheme, URL
    // opener, full-screen setter, AX announcer) -> the thread-locals
    // `platform()` / `open_url()` / `announce()` etc. read. MUST precede
    // the build: a component body may read `platform()` while
    // constructing. See `runtime_vocabulary::backend`.
    runtime_vocabulary::backend::install_env_services(&backend);
    let mut registry: Registry<WgpuBackend> = Registry::new();
    runtime_vocabulary::register_builtins_with::<_, S>(&mut registry);
    register(&mut registry);
    let registry = Rc::new(registry);

    let world = World::new();
    let (vp_sig, scale_sig, realized) = world.enter(|| {
        let element = build();
        let realized = realize(&backend, &registry, element);
        // Capture the per-world viewport ctx AFTER the build, never
        // before: the ctx's bucket memo pins the breakpoint TABLE at
        // creation and apps `install_breakpoints` inside their root
        // component (see the viewport-source section and backend-web's
        // identical ordering comment).
        let vp = runtime_vocabulary::viewport::viewport_ctx();
        (vp.size_signal(), vp.scale_signal(), realized)
    });

    // Buffered-microtask drain (step 3) — a no-op on the winit
    // scheduler, load-bearing on the headless buffering scheduler.
    // Must run with NO backend borrow held (drained tasks re-borrow).
    // ENTERED (the web hydrate boot's pattern): a task buffered during
    // mount may do creation-side work — the deferred virtualizer fill
    // realizes rows — and `FLUSH_WORLD` isn't stored yet at this point,
    // so `enter_mounted_world`'s stored-world route can't cover it; the
    // ambient enter does. On the winit scheduler the same fill runs
    // post-`start` (0 ms timer), where the stored world covers it.
    world.enter(runtime_shared::scheduling::drain_buffered_microtasks);

    // Single-root contract: `finish`
    // records the root for the renderer's frame walk and requests a
    // redraw.
    let mut roots = realized.collect_nodes();
    let root = match roots.len() {
        1 => roots.pop().expect("len checked"),
        n => panic!(
            "render_wgpu::newcore::start: the app root must contribute exactly one \
             top-level node (got {n}) — wrap fragment/multi-root trees in a view"
        ),
    };
    WgpuBackend::finish_impl(&mut *backend.borrow_mut(), root);

    // Commit anything staged during mount before the first paint.
    world.flush();

    // Install the flush driver: schedule_flush becomes reachable from
    // (a) the author-callback wrappers in the caps impls below and
    // (b) the host scheduler's post-dispatch hook.
    crate::dispatch_hook::install_dispatch_hook(schedule_flush);
    // (c) SDKs whose native callbacks this backend never sees (a menu
    // item, a toolbar button), through `runtime_shared::host::request_flush`.
    runtime_shared::backend::install_flush_request(Some(schedule_flush));
    set_flush_world(Some(world.clone()));
    // Live viewport source: `Host::set_viewport` now reaches the
    // world's ctx through `forward_viewport` (windowed boots only —
    // see the viewport-source section for the embed rationale).
    set_viewport_sink(Some(vp_sig));
    set_scale_sink(Some(scale_sig));
    BACKEND.with(|b| *b.borrow_mut() = Some(Rc::downgrade(&backend)));
    // Point the Robot bridge at the registry this boot fills. Windowed
    // boots only: an embedded app shares its host page's world and
    // bridge, which the page's own backend set up.
    #[cfg(feature = "robot")]
    install_robot_env();
    NewCoreApp {
        realized,
        owned: None,
        _backend: backend,
        _registry: registry,
        world,
        embedded: false,
    }
}

/// Mount an element tree into an already-constructed backend,
/// realizing it into an EXISTING world owned by an embedding host —
/// the embedded-preview seam (the marketing website's wgpu Simulator
/// running the `welcome` app inside a `backend-web` page is the
/// consumer, via `host_web::mount`).
///
/// Differences from [`start`], each load-bearing:
///
/// - **No `World::new()`** — the tree realizes into `world` (for the
///   web embed: the page's own mounted world). One thread, one world,
///   one logical update stream: the embedding host's existing flush
///   driver (backend-web's dispatch-site glue + scheduler/executor
///   post-dispatch hook) commits writes staged by the embedded app's
///   timers, raf loops, and future polls with no second driver. This
///   backend's own author-callback wrappers still call
///   [`schedule_flush`], which now flushes the same shared world
///   (`FLUSH_WORLD` is set below), covering input dispatched through
///   the wgpu interaction `Host` (canvas pointer/wheel listeners) that
///   never crosses the embedding backend's glue.
/// - **`collect_owned` around the build** — top-level creations
///   (`AnimatedValue::bind` keepalives, scoped-scheduling anchors,
///   free effects in the app's root fn) must die when THIS app
///   unmounts, not when the page-lifetime world does. The harvest
///   rides in [`NewCoreApp::owned`]; drop order (realized first)
///   preserves the unmount-before-owner contract.
/// - **No dispatch-hook install** — the hook slot belongs to whichever
///   host scheduler drives the thread. On web that's backend-web's
///   (already installed by its boot); this crate's own slot is only
///   fired by `host-winit`, which is not present in an embed.
/// - **No viewport-sink install** — the shared world's `ViewportCtx`
///   belongs to the embedding page, whose own resize listener
///   (backend-web's viewport source) is its live source; forwarding
///   `Host::set_viewport` here would stamp the sim profile's fixed
///   logical size over the page's real viewport (see the
///   viewport-source section).
///
/// The host must have constructed the backend (via [`crate::Host::new`],
/// which installs the global self-handle) and a scheduler + time source
/// must be installed (the embedding page host's boot did both).
#[inline]
pub fn start_in_world(
    backend: Rc<RefCell<WgpuBackend>>,
    register: impl FnOnce(&mut Registry<WgpuBackend>),
    build: impl FnOnce() -> Element,
    world: World,
) -> NewCoreApp {
    // `#[inline]` is load-bearing: a plain non-generic `pub` fn is
    // codegen'd into the rlib and can survive to the final link,
    // instantiating `register_builtins_with::<_, AllBuiltins>` and
    // re-anchoring the WHOLE builtin vocabulary even for an app that
    // selected a smaller set through `start_in_world_with`.
    start_in_world_with::<runtime_vocabulary::AllBuiltins, _, _>(backend, register, build, world)
}

/// [`start_in_world`], booting only the builtin primitives `S` selects.
///
/// Compile-time selection: an unselected primitive's registration folds
/// away, nothing names its handler, and the linker drops it along with
/// the backend code it alone reached. See
/// [`runtime_vocabulary::BuiltinSet`]. Realizing a payload this set
/// omits panics at mount.
pub fn start_in_world_with<S, R, B>(
    backend: Rc<RefCell<WgpuBackend>>,
    register: R,
    build: B,
    world: World,
) -> NewCoreApp where
    S: runtime_vocabulary::BuiltinSet,
    R: FnOnce(&mut Registry<WgpuBackend>),
    B: FnOnce() -> Element,
{
    // Ambient environment services (platform identity, color scheme, URL
    // opener, full-screen setter, AX announcer) -> the thread-locals
    // `platform()` / `open_url()` / `announce()` etc. read. MUST precede
    // the build: a component body may read `platform()` while
    // constructing. See `runtime_vocabulary::backend`.
    runtime_vocabulary::backend::install_env_services(&backend);
    let mut registry: Registry<WgpuBackend> = Registry::new();
    runtime_vocabulary::register_builtins_with::<_, S>(&mut registry);
    register(&mut registry);
    let registry = Rc::new(registry);

    let (realized, owned) = world.enter(|| {
        runtime_world::collect_owned(|| {
            let element = build();
            realize(&backend, &registry, element)
        })
    });

    // Buffered-microtask drain — same contract as `start` (a no-op on
    // real-microtask schedulers like the web's; load-bearing under a
    // buffering test/headless scheduler). Entered for the same
    // creation-side reasons.
    world.enter(runtime_shared::scheduling::drain_buffered_microtasks);

    let mut roots = realized.collect_nodes();
    let root = match roots.len() {
        1 => roots.pop().expect("len checked"),
        n => panic!(
            "render_wgpu::newcore::start_in_world: the app root must contribute exactly \
             one top-level node (got {n}) — wrap fragment/multi-root trees in a view"
        ),
    };
    WgpuBackend::finish_impl(&mut *backend.borrow_mut(), root);

    // Commit anything staged during mount before the first paint. The
    // shared world can't be mid-flush here: embeds mount from async
    // host init (executor callback), never from inside an effect.
    world.flush();

    set_flush_world(Some(world.clone()));
    BACKEND.with(|b| *b.borrow_mut() = Some(Rc::downgrade(&backend)));
    NewCoreApp {
        realized,
        owned: Some(owned),
        _backend: backend,
        _registry: registry,
        world,
        embedded: true,
    }
}

fn set_flush_world(world: Option<World>) {
    FLUSH_WORLD.with(|w| *w.borrow_mut() = world);
}

/// Point the Robot bridge at the vocabulary registry and give it a way
/// into the mounted world.
///
/// There are two robot registries: the shared substrate's and
/// `runtime_vocabulary`'s, which realize registers every mounted
/// primitive into. The shared bridge dispatches to its own by default,
/// so a GPU app that only starts the bridge answers every verb from an
/// empty registry: `find_element` is `null`, `get_snapshot` is `[]`.
/// `install_verb_router` sends verbs to the vocabulary's dispatch,
/// falling back on the precise `unknown command:` marker so verbs it
/// does not own (`get_logs`, the host's `screenshot`) still resolve.
/// `install_async_verb_router` takes the actions that wait until the app
/// has settled (`route_settling`), which answer later.
///
/// Before either router dispatches, a tree changed since the last layout
/// is laid out (`lay_out_if_stale`): a windowed shell lays out only when
/// it draws, and a covered window draws nothing.
///
/// `install_driver_env` lets queries run inside the mounted world (a
/// reactive label reads world signals) and settles actions with a flush,
/// so a `click` returns after the callback's writes are committed.
#[cfg(feature = "robot")]
fn install_robot_env() {
    runtime_vocabulary::robot::install_driver_env(
        |f| match FLUSH_WORLD.with(|w| w.borrow().clone()) {
            Some(world) => world.enter(|| f()),
            // Before boot or after teardown there is no world; run plainly
            // so a query still resolves static labels.
            None => f(),
        },
        || {
            if let Some(world) = FLUSH_WORLD.with(|w| w.borrow().clone()) {
                if !world.is_flushing() {
                    world.flush();
                }
            }
        },
    );
    // Every verb answers from the current tree: a change since the last
    // frame's layout is laid out first (`lay_out_if_stale`, #3510).
    runtime_shared::robot::bridge::install_verb_router(|cmd, args| {
        with_backend(crate::renderer::lay_out_if_stale);
        match runtime_vocabulary::robot::bridge::invoke_command(cmd, args) {
            Err(e) if e.starts_with("unknown command:") => None,
            other => Some(other),
        }
    });
    // The actions that wait until the app has settled answer later.
    runtime_shared::robot::bridge::install_async_verb_router(|cmd, args, reply| {
        with_backend(crate::renderer::lay_out_if_stale);
        runtime_vocabulary::robot::bridge::route_settling(
            cmd,
            args,
            reply,
            runtime_shared::robot::bridge::CommandReply::send,
        )
    });
}

/// True while an app is mounted (`start` ran, `stop` hasn't).
pub fn is_booted() -> bool {
    FLUSH_WORLD.with(|w| w.borrow().is_some())
}

/// Run `f` with the mounted backend (diagnostics: the smoke app's
/// self-test counts live nodes through this). `None` before [`start`]
/// or after the backend dropped.
pub fn with_backend<R>(f: impl FnOnce(&Rc<RefCell<WgpuBackend>>) -> R) -> Option<R> {
    let rc = BACKEND.with(|b| b.borrow().as_ref().and_then(Weak::upgrade));
    rc.map(|rc| f(&rc))
}

// ===========================================================================
// Flush driver
// ===========================================================================

/// Queue one flush of the mounted world on the framework microtask
/// queue (deduped). Safe to call any time; a no-op before [`start`].
/// The author-callback wrappers and the scheduler's dispatch hook call
/// this right after author-visible dispatch. Under the headless
/// buffering scheduler the microtask buffers and commits inside
/// [`start`]'s synchronous drain (module docs, step 3).
pub fn schedule_flush() {
    if FLUSH_QUEUED.with(|q| q.replace(true)) {
        return;
    }
    runtime_shared::scheduling::schedule_microtask(|| {
        FLUSH_QUEUED.with(|q| q.set(false));
        flush_now();
    });
}

/// Synchronously commit staged writes (skipped mid-flush; no-op before
/// [`start`]). Harness seam: a driver that staged writes and must
/// observe the committed tree before returning (tests, a future robot
/// transport) cannot ride the async microtask — it flushes before
/// returning instead.
pub fn flush_sync() {
    flush_now();
}

/// Flush the mounted world immediately (skipped while it is already
/// mid-flush).
fn flush_now() {
    let world = FLUSH_WORLD.with(|w| w.borrow().clone());
    if let Some(world) = world {
        if !world.is_flushing() {
            world.flush();
        }
    }
}

/// A system Back the shell received while back handlers are registered
/// (`Host::set_system_back_hook`): offer it to them inside the mounted
/// world and queue the flush that commits what they staged. Returns
/// whether one consumed it; on `false` the shell performs the platform's
/// default (Android: finish the Activity or move its task back).
///
/// In the world because a handler may navigate: a stack navigator pops on
/// Back through its navigator handler (the GPU engine has no native stack
/// presenter), and the screen it reveals builds reactive state, which
/// panics outside `World::enter`. The shell calls this from a raw platform
/// callback, outside every framework-wrapped handler, so nothing else
/// would flush.
pub fn dispatch_system_back() -> bool {
    let consumed = enter_mounted_world(runtime_shared::system_back::dispatch);
    schedule_flush();
    consumed
}

/// Run a platform-invoked vocabulary callback with the mounted world
/// ambient (`World::enter`).
///
/// WHY (bug: flat_list rendered ZERO rows — every backend shared the
/// gap): virtualizer `mount_item` REALIZES a row
/// from the backend's own scroll/window machinery, and realization is
/// creation-side (`signal()`/`effect()`/`inject` for `ThemeCtx`), which
/// panics outside `World::enter`. Ordinary author callbacks only stage
/// writes through captured handles, so the dispatch-site glue never
/// needed entry — mount/release are the one callback family that
/// BUILDS, and the vocabulary contract (handlers/virtualizer.rs)
/// assigns the entry to the backend. Pre-boot (`FLUSH_WORLD` empty —
/// the initial mount's realize) the boot's own `enter` is still
/// ambient, so a bare call is already entered; nesting `enter` is a
/// legal stack, so the ambient fallback never double-books.
fn enter_mounted_world<R>(f: impl FnOnce() -> R) -> R {
    match FLUSH_WORLD.with(|w| w.borrow().clone()) {
        Some(world) => world.enter(f),
        None => f(),
    }
}

// ===========================================================================
// Viewport source
// ===========================================================================
//
// The vocabulary's per-world viewport/breakpoint ctx
// (`runtime_vocabulary::viewport`) is SEED-ONLY unless the platform
// pushes live sizes (its module docs). On this backend the LOGICAL
// viewport is what author layout/breakpoints run against, and its one
// source of truth is [`crate::Host::set_viewport`] — the shell calls it
// with the profile's logical size at window creation (and would on any
// future logical change; a WINDOW resize deliberately does NOT change
// the logical size — the winit host letterboxes, see `DeviceProfile::
// logical_size`). That seam forwards here so the mounted world's ctx
// tracks the logical viewport exactly like the other backends track
// their windows: same values, same bucket transitions, no
// backend-specific thresholds — the mechanism differs (fixed logical
// size vs live window), the observable contract converges.
//
// Global-signal seeding split: `Host::set_viewport` must NOT write the
// thread-global `runtime_shared::set_viewport_size` signal itself — an
// EMBEDDED simulator (`host_web::mount`, the website's in-page wgpu
// preview) shares its thread's TLS with the embedding page, and
// stamping the sim profile over the page's real viewport would collapse
// the page to phone breakpoints. The WINDOWED host (`host_winit::run_with`)
// seeds the global pre-mount instead, where the window owns the thread.
// The sink is equally embed-safe: only the windowed [`start`] installs
// it ([`start_in_world`] leaves the page backend's own resize listener
// as the ctx's source).
//
// Discipline (mirrors `backend_web::newcore`'s resize listener): the
// seam runs OUTSIDE `World::enter`, so the boot CAPTURES the world's
// signal handle — capture, don't inject — and the push stages through
// the handle (routes to its own world, equality-guarded, dead-world
// writes are silent no-ops) then rides one deduped [`schedule_flush`].

thread_local! {
    /// The mounted world's viewport signal (`Copy` handle). `None`
    /// outside a windowed boot, so `Host::set_viewport` costs one TLS
    /// read and nothing else on embedded and unmounted paths.
    static VIEWPORT_SINK: Cell<Option<runtime_world::Signal<runtime_shared::ViewportSize>>> =
        const { Cell::new(None) };
}

fn set_viewport_sink(sig: Option<runtime_world::Signal<runtime_shared::ViewportSize>>) {
    VIEWPORT_SINK.with(|s| s.set(sig));
}

/// Forward one logical-viewport report into the mounted world's
/// viewport ctx (no-op before [`start`] / after teardown / on embedded
/// boots). Called by [`crate::Host::set_viewport`].
pub(crate) fn forward_viewport(size: runtime_shared::ViewportSize) {
    let Some(sig) = VIEWPORT_SINK.with(|s| s.get()) else {
        return;
    };
    // Staged write outside `enter` + one deduped flush — commits on
    // the next scheduler turn, like every wrapped callback.
    sig.set(size);
    schedule_flush();
}

thread_local! {
    /// The mounted world's display-scale signal; same lifetime (and the
    /// same windowed-only install) as the viewport sink.
    static SCALE_SINK: std::cell::Cell<Option<runtime_world::Signal<f32>>> =
        const { std::cell::Cell::new(None) };
}

fn set_scale_sink(sig: Option<runtime_world::Signal<f32>>) {
    SCALE_SINK.with(|s| s.set(sig));
}

/// Forward the display scale (physical px per logical px) into the
/// mounted world's viewport ctx, so an image with a `srcset` re-picks
/// (`runtime_vocabulary::viewport`, "Display scale"). Called by
/// `Host::set_display_scale`. Like [`forward_viewport`] it never writes
/// the shared `runtime_shared::set_display_scale` value (the embedded-
/// simulator clobber rationale above); the windowed host seeds that
/// itself. A repeat stages nothing; nonsense is ignored.
pub(crate) fn forward_display_scale(scale: f32) {
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    let Some(sig) = SCALE_SINK.with(|s| s.get()) else {
        return;
    };
    if sig.peek() != scale {
        sig.set(scale);
        schedule_flush();
    }
}

// ---------------------------------------------------------------------------
// Dispatch-site glue: author-callback wrappers
// ---------------------------------------------------------------------------
//
// Each helper wraps an author callback so that, AFTER the author code
// returns, one deduped flush microtask is queued. These are used by the
// callback-taking caps impls below — the precise dispatch-site glue the
// flush driver is built on (module docs, "Flush driver"). Wrapping here,
// at the caps boundary, covers every surface that later invokes the
// closure without the interaction `Host` knowing about the world.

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
/// through so the backend's consume/propagate decision is unchanged).
fn flushing_key(f: primitives::key::KeyDownHandler) -> primitives::key::KeyDownHandler {
    Rc::new(move |ev| {
        let outcome = f(ev);
        schedule_flush();
        outcome
    })
}

/// Wrap the app-level keyboard sink: both entry points run author
/// listeners, so each queues one flush (outcome passes through).
fn flushing_keyboard_sink(sink: primitives::key::KeyboardSink) -> primitives::key::KeyboardSink {
    let on_key = sink.clone();
    primitives::key::KeyboardSink::new(
        move |ev| {
            let outcome = on_key.key(ev);
            schedule_flush();
            outcome
        },
        move || {
            sink.focus_lost();
            schedule_flush();
        },
    )
}

/// Wrap the app-level pointer sink: `event` and `focus_lost` run author
/// listeners and `lock_changed` publishes `pointer_locked`, so each
/// queues one flush (the event outcome passes through).
fn flushing_pointer_sink(
    sink: runtime_shared::pointer_input::PointerSink,
) -> runtime_shared::pointer_input::PointerSink {
    let (on_event, on_lock) = (sink.clone(), sink.clone());
    runtime_shared::pointer_input::PointerSink::new(
        move |ev| {
            let outcome = on_event.event(ev);
            schedule_flush();
            outcome
        },
        move |locked| {
            on_lock.lock_changed(locked);
            schedule_flush();
        },
        move || {
            sink.focus_lost();
            schedule_flush();
        },
    )
}

// ===========================================================================
// Host + capability-trait delegation (the `AllCaps` bound on
// `register_builtins` is the compile gate)
// ===========================================================================

// ---------------------------------------------------------------------------
// Host — the structural seam
// ---------------------------------------------------------------------------

impl Host for WgpuBackend {
    type Node = WgpuNode;

    fn insert(&mut self, parent: &mut Self::Node, child: Self::Node) {
        WgpuBackend::insert_impl(self, parent, child)
    }

    /// A mounted `child` moves (DOM `insertBefore`): the keyed
    /// reconciler reorders rows this way.
    fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, index: usize) {
        WgpuBackend::insert_at_impl(self, parent, child, index)
    }

    /// Detach only: a spliced region removes exactly the nodes it
    /// inserted, and an exit hold, presence's retire and the overlay host
    /// detach a held subtree with it when the hold runs out.
    fn remove_child(&mut self, parent: &Self::Node, child: &Self::Node) {
        WgpuBackend::remove_child_impl(self, parent, child)
    }

    fn clear_children(&mut self, node: &Self::Node) {
        WgpuBackend::clear_children_impl(self, node)
    }

    /// Frees here, never in `clear_children`: a detached `LazyPersistent`
    /// screen comes back, and freeing it at the detach left its live
    /// style effects writing to freed layout nodes (a panic on the next
    /// viewport change after any navigation).
    fn release_subtree(&mut self, node: &Self::Node) {
        WgpuBackend::release_subtree_impl(self, node)
    }

    /// A contents node: layout-neutral, as `Host::create_anchor` requires
    /// (see `create_reactive_anchor_impl`).
    fn create_anchor(&mut self) -> Self::Node {
        WgpuBackend::create_reactive_anchor_impl(self)
    }

    /// `remove_child` and a moving `insert_at` are real, so reactive
    /// regions splice into their parent and a keyed list keeps the rows
    /// whose key survives (their render does not run again, so row state
    /// and running animations live on), as on web and the native
    /// backends.
    fn supports_splice(&self) -> bool {
        true
    }
}

// ---------------------------------------------------------------------------
// App environment + lifecycle
// ---------------------------------------------------------------------------

impl caps::AppEnvOps for WgpuBackend {
    fn color_scheme(&self) -> ColorScheme {
        WgpuBackend::color_scheme_impl(self)
    }

    fn platform(&self) -> Platform {
        WgpuBackend::platform_impl(self)
    }

    fn set_keyboard_sink(&mut self, sink: Option<primitives::key::KeyboardSink>) {
        // Dispatch-site glue: the sink runs author listeners (Host::key
        // routes here before the focused-input path; Host::focus_lost
        // synthesizes releases), so both entry points queue a flush.
        let sink = sink.map(flushing_keyboard_sink);
        WgpuBackend::set_keyboard_sink_impl(self, sink)
    }

    fn set_pointer_sink(&mut self, sink: Option<runtime_shared::pointer_input::PointerSink>) {
        // Mouse events reach it from `Host::pointer_*` / `scroll` /
        // `mouse_motion`; lock answers from `Host::pointer_lock_changed`.
        let sink = sink.map(flushing_pointer_sink);
        WgpuBackend::set_pointer_sink_impl(self, sink)
    }

    fn set_pointer_lock(&mut self, locked: bool) {
        // Forwarded to the shell's `PointerControl` hook (see
        // `crate::app_pointer`); unsupported without one.
        WgpuBackend::set_pointer_lock_impl(self, locked)
    }

    fn set_cursor_hidden(&mut self, hidden: bool) {
        WgpuBackend::set_cursor_hidden_impl(self, hidden)
    }

    fn fullscreen_setter(&self) -> Option<Rc<dyn Fn(bool)>> {
        // The shell's window switch (`Host::set_fullscreen_hook`); read
        // once, by `install_env_services` in `start`.
        self.fullscreen.clone()
    }

    fn url_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
        // The shell's opener (`Host::set_url_opener`, the `url-opener`
        // SDK on every shell that reaches the OS); read once, like the
        // full-screen switch.
        self.url_opener.clone()
    }

    fn url_in_place_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
        // The browser host's own-tab navigation
        // (`Host::set_url_in_place_opener`); `None` on a shell with no tab,
        // where `open_url_in_place` falls back to `url_opener`.
        self.url_in_place_opener.clone()
    }

    fn set_app_background(&mut self, color: &runtime_shared::Tokenized<runtime_shared::Color>) {
        // The resolved value: a theme swap calls again with the new one.
        self.app_background = Some(crate::style_convert::srgb_rgba_to_linear(crate::style_convert::parse_color(
            color.value(),
        )));
        crate::request_redraw();
    }

    fn set_scrollbar_theme(
        &mut self,
        thumb: &runtime_shared::Tokenized<runtime_shared::Color>,
        // Overlay scrollbars draw no track.
        _track: &runtime_shared::Tokenized<runtime_shared::Color>,
    ) {
        self.scrollbar_thumb = Some(crate::style_convert::srgb_rgba_to_linear(crate::style_convert::parse_color(
            thumb.value(),
        )));
        crate::request_redraw();
    }

    fn set_system_back_wanted(&mut self, wanted: bool) {
        // The shell's switch (`Host::set_system_back_hook`); a shell with
        // no system Back has none, and handlers never run there.
        if let Some(hook) = &self.system_back {
            hook(wanted);
        }
    }
}

impl caps::LifecycleOps for WgpuBackend {
    fn finish(&mut self, root: Self::Node) {
        WgpuBackend::finish_impl(self, root)
    }

    /// A frame is this engine's layout pass (`renderer::lay_out`), so a
    /// pass is asked for by asking for a frame.
    fn schedule_layout_pass() {
        crate::scheduler::request_redraw();
    }

    /// Layout runs in the next frame (`renderer::lay_out`), which drains
    /// this once the tree has its new frames. The microtask default ran
    /// before that: a navigator's restored scroll offset was clamped to
    /// the outgoing screen's content.
    fn after_next_layout_pass(f: Box<dyn FnOnce()>) {
        runtime_shared::after_layout::queue(f);
        crate::scheduler::request_redraw();
    }
}

// ---------------------------------------------------------------------------
// View + input + pressable
// ---------------------------------------------------------------------------

impl caps::ViewOps for WgpuBackend {
    fn create_view(&mut self, a11y: &AccessibilityProps) -> Self::Node {
        WgpuBackend::create_view_impl(self, a11y)
    }

    fn make_view_handle(&self, node: &Self::Node) -> runtime_shared::ViewHandle {
        WgpuBackend::make_view_handle_impl(self, node)
    }
}

impl caps::InputOps for WgpuBackend {
    /// Read by the host when a tap would blur the focused field
    /// (`Host::pointer_up`): a press inside the subtree leaves focus alone.
    fn mark_preserves_focus(&mut self, node: &Self::Node) {
        node.borrow_mut().preserves_focus = true;
    }

    fn set_preserves_focus(&mut self, node: &Self::Node, preserve: bool) {
        node.borrow_mut().preserves_focus = preserve;
    }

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
        WgpuBackend::install_touch_handler_impl(self, node, handler)
    }

    fn install_file_drop_handler(&mut self, node: &Self::Node, handler: runtime_shared::FileDropHandler) {
        // Dispatch-site glue (module docs): flush after author code.
        let handler: runtime_shared::FileDropHandler = Rc::new(move |ev| {
            let response = handler(ev);
            schedule_flush();
            response
        });
        node.borrow_mut().file_drop_handler = Some(handler);
    }

    fn install_wheel_handler(&mut self, node: &Self::Node, handler: runtime_shared::WheelHandler) {
        // Dispatch-site glue (module docs): flush after author code.
        let handler: runtime_shared::WheelHandler = {
            let f = handler;
            Rc::new(move |ev| {
                let response = f(ev);
                schedule_flush();
                response
            })
        };
        node.borrow_mut().wheel_handler = Some(handler);
    }

    fn install_hover_handler(&mut self, node: &Self::Node, handler: runtime_shared::HoverHandler) {
        // Dispatch-site glue (module docs): flush after author code.
        let handler: runtime_shared::HoverHandler = {
            let f = handler;
            Rc::new(move |entered| {
                f(entered);
                schedule_flush();
            })
        };
        node.borrow_mut().hover_handler = Some(handler);
    }

    /// Stored on the node; `backend_impl::move_focus` calls it as focus
    /// enters or leaves the node's subtree. This engine's keyboard focus
    /// is a text field's, which always counts as keyboard focus
    /// (`:focus-visible`). Dispatch-site glue: flush after author code.
    fn install_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        node.borrow_mut().focus_within_handler = Some(Rc::new(move |focused| {
            handler(focused);
            schedule_flush();
        }));
    }

    /// A focusable view shares the text fields' focus slot; see
    /// `node::WgpuNodeData::focusable`. Turning it off while it holds
    /// focus is reconciled by the host on its next input or frame
    /// (`Host::drop_inert_focus`): this runs under the backend borrow
    /// that `move_focus` needs.
    fn set_focusable(&mut self, node: &Self::Node, focusable: bool) {
        node.borrow_mut().focusable = focusable;
        crate::scheduler::request_redraw();
    }

    fn install_key_handlers(
        &mut self,
        node: &Self::Node,
        down: Option<primitives::key::KeyDownHandler>,
        up: Option<runtime_shared::KeyUpHandler>,
    ) {
        let flushing = |f: primitives::key::KeyDownHandler| -> primitives::key::KeyDownHandler {
            Rc::new(move |ev| {
                let outcome = f(ev);
                schedule_flush();
                outcome
            })
        };
        let mut n = node.borrow_mut();
        n.view_input.down = down.map(flushing);
        n.view_input.up = up.map(flushing);
    }

    fn install_text_handler(&mut self, node: &Self::Node, handler: runtime_shared::TextHandler) {
        node.borrow_mut().view_input.text = Some(Rc::new(move |ev| {
            handler(ev);
            schedule_flush();
        }));
    }

    /// The view's own focus: `backend_impl::move_focus` calls a focused
    /// node's `focus_handler` as focus arrives and leaves.
    fn install_own_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        node.borrow_mut().focus_handler = Some(Rc::new(move |focused| {
            handler(focused);
            schedule_flush();
        }));
    }
}

impl caps::PressableOps for WgpuBackend {
    fn create_pressable(
        &mut self,
        on_click: Rc<dyn Fn()>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WgpuBackend::create_pressable_impl(self, flushing0(on_click), a11y)
    }

    fn create_pressable_on_down(
        &mut self,
        on_press: Rc<dyn Fn()>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WgpuBackend::create_pressable_with_activation_impl(
            self,
            flushing0(on_press),
            runtime_shared::PressActivation::Down,
            a11y,
        )
    }

    fn set_pressable_activation(
        &mut self,
        node: &Self::Node,
        on_press: Rc<dyn Fn()>,
        activation: runtime_shared::PressActivation,
    ) {
        WgpuBackend::set_pressable_activation_impl(self, node, flushing0(on_press), activation)
    }

    fn make_pressable_handle(&self, node: &Self::Node) -> runtime_shared::PressableHandle {
        runtime_shared::PressableHandle::new(Rc::new(node.clone()), &crate::handles::WGPU_PRESSABLE_OPS)
    }
}

// ---------------------------------------------------------------------------
// Text + button
// ---------------------------------------------------------------------------

impl caps::TextOps for WgpuBackend {
    fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
        crate::text::font_metrics(&mut self.font_system.borrow_mut(), spec)
    }

    fn create_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        WgpuBackend::create_text_impl(self, content, a11y)
    }

    fn create_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
        WgpuBackend::create_styled_text_impl(self, runs, a11y)
    }

    fn update_styled_text(&mut self, node: &Self::Node, runs: &[TextRun]) {
        WgpuBackend::update_styled_text_impl(self, node, runs)
    }

    fn create_selectable_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        let node = WgpuBackend::create_text_impl(self, content, a11y);
        node.borrow_mut().selectable = true;
        node
    }

    fn set_text_selectable(&mut self, node: &Self::Node, selectable: bool) {
        WgpuBackend::set_text_selectable_impl(self, node, selectable)
    }

    fn create_selectable_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
        let node = WgpuBackend::create_styled_text_impl(self, runs, a11y);
        node.borrow_mut().selectable = true;
        node
    }

    // The host hit-tests link runs itself (`host::link_click_at`); the
    // node only keeps the callback.
    fn set_text_link_handler(&mut self, node: &Self::Node, on_activate: Rc<dyn Fn(&str)>) {
        node.borrow_mut().link_handler = Some(on_activate);
    }

    fn update_text(&mut self, node: &Self::Node, content: &str) {
        WgpuBackend::update_text_impl(self, node, content)
    }

    fn make_text_handle(&self, node: &Self::Node) -> runtime_shared::TextHandle {
        WgpuBackend::make_text_handle_impl(self, node)
    }
}

impl caps::ButtonOps for WgpuBackend {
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
        WgpuBackend::create_button_impl(self, label, &on_click, leading_icon, trailing_icon, a11y)
    }

    fn update_button_icons(
        &mut self,
        node: &Self::Node,
        leading_icon: Option<&primitives::icon::IconData>,
        trailing_icon: Option<&primitives::icon::IconData>,
    ) {
        WgpuBackend::update_button_icons_impl(self, node, leading_icon, trailing_icon)
    }

    fn make_button_handle(&self, node: &Self::Node) -> runtime_shared::ButtonHandle {
        runtime_shared::ButtonHandle::new(Rc::new(node.clone()), &crate::handles::WGPU_BUTTON_OPS)
    }
}

// ---------------------------------------------------------------------------
// Image + icon + link
// ---------------------------------------------------------------------------

impl caps::ImageOps for WgpuBackend {
    fn create_image(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WgpuBackend::create_image_impl(self, src, alt, a11y)
    }

    fn update_image_src(&mut self, node: &Self::Node, src: &str) {
        WgpuBackend::update_image_src_impl(self, node, src)
    }

    /// The author's intrinsic size lays the image out before it decodes
    /// (`LayoutTree::set_image_size_hint`); the other hints are web-only.
    fn update_image_hints(&mut self, node: &Self::Node, hints: &runtime_shared::ImageHints) {
        let layout = node.borrow().layout;
        self.layout.set_image_size_hint(layout, hints.size.map(|s| (s.width, s.height)));
    }

    fn create_image_bytes(
        &mut self,
        bytes: &primitives::image::ImageBytes,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WgpuBackend::create_image_bytes_impl(self, bytes, alt, a11y)
    }

    fn update_image_bytes(&mut self, node: &Self::Node, bytes: &primitives::image::ImageBytes) {
        WgpuBackend::update_image_bytes_impl(self, node, bytes)
    }

    fn update_image_alt(&mut self, node: &Self::Node, alt: Option<&str>) {
        WgpuBackend::update_image_alt_impl(self, node, alt)
    }

    fn install_image_load_handler(
        &mut self,
        node: &Self::Node,
        handler: primitives::image::ImageLoadHandler,
    ) {
        // Dispatch-site glue: the load event runs author code.
        let f = handler;
        let handler: primitives::image::ImageLoadHandler = Rc::new(move |ev| {
            f(ev);
            schedule_flush();
        });
        WgpuBackend::install_image_load_handler_impl(self, node, handler)
    }

    fn install_image_error_handler(
        &mut self,
        node: &Self::Node,
        handler: primitives::image::ImageErrorHandler,
    ) {
        WgpuBackend::install_image_error_handler_impl(self, node, flushing0(handler))
    }
}

impl caps::IconOps for WgpuBackend {
    fn create_icon(
        &mut self,
        data: &primitives::icon::IconData,
        color: Option<&Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WgpuBackend::create_icon_impl(self, data, color, a11y)
    }

    fn update_icon_color(&mut self, node: &Self::Node, color: &Color) {
        WgpuBackend::update_icon_color_impl(self, node, color)
    }

    fn update_icon_data(&mut self, node: &Self::Node, data: &primitives::icon::IconData) {
        WgpuBackend::update_icon_data_impl(self, node, data)
    }

    fn make_icon_handle(&self, node: &Self::Node) -> primitives::icon::IconHandle {
        primitives::icon::IconHandle::new(Rc::new(node.clone()), &crate::handles::WGPU_ICON_OPS)
    }

    fn update_icon_stroke(&mut self, node: &Self::Node, progress: f32) {
        WgpuBackend::update_icon_stroke_impl(self, node, progress)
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
        WgpuBackend::animate_icon_stroke_impl(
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

impl caps::LinkOps for WgpuBackend {
    // There are no tabs: a link opens the same way either way.
    fn update_link_new_tab(&mut self, _node: &Self::Node, _new_tab: bool) {}

    fn create_link(
        &mut self,
        config: primitives::link::LinkConfig,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: link activation dispatches navigation
        // (stages nav-queue tick signals).
        let mut config = config;
        config.on_activate = flushing0(config.on_activate.clone());
        WgpuBackend::create_link_impl(self, config, a11y)
    }

    fn make_link_handle(&self, node: &Self::Node) -> primitives::link::LinkHandle {
        primitives::link::LinkHandle::new(Rc::new(node.clone()), &crate::handles::WGPU_LINK_OPS)
    }
}

// ---------------------------------------------------------------------------
// Form widgets
// ---------------------------------------------------------------------------

impl caps::TextInputOps for WgpuBackend {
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
        WgpuBackend::create_text_input_impl(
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
        WgpuBackend::update_text_input_value_impl(self, node, value)
    }

    /// Stored on the node; `backend_impl::move_focus` calls it on every
    /// focus change. Dispatch-site glue: flush after author code.
    fn set_text_input_focus_handler(&mut self, node: &Self::Node, handler: Rc<dyn Fn(bool)>) {
        node.borrow_mut().focus_handler = Some(Rc::new(move |focused| {
            handler(focused);
            schedule_flush();
        }));
    }

    fn make_text_input_handle(&self, node: &Self::Node) -> primitives::text_input::TextInputHandle {
        primitives::text_input::TextInputHandle::new(Rc::new(node.clone()), &crate::handles::WGPU_TEXT_FIELD_OPS)
    }

    fn update_text_input_secure(&mut self, node: &Self::Node, secure: bool) {
        WgpuBackend::update_text_input_secure_impl(self, node, secure)
    }

    fn update_text_input_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        WgpuBackend::update_text_input_placeholder_impl(self, node, placeholder)
    }

    fn update_text_input_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        WgpuBackend::update_field_placeholder_color_impl(self, node, color)
    }

    /// Stored on the node; a phone shell raises the matching system
    /// keyboard (`Host::focused_soft_keyboard`).
    fn update_text_input_keyboard(&mut self, node: &Self::Node, keyboard: primitives::text_input::KeyboardKind) {
        WgpuBackend::update_text_input_keyboard_impl(self, node, keyboard)
    }

    /// Stored on the text input or text area; a phone shell labels the
    /// system keyboard's return key with it (`Host::focused_soft_keyboard`).
    fn update_text_input_return_key(&mut self, node: &Self::Node, key: primitives::text_input::ReturnKey) {
        WgpuBackend::update_field_return_key_impl(self, node, key)
    }

    /// Stored on the node; the Android shell marks its view sensitive while
    /// a sensitive field is shown (`Host::shows_sensitive_text`).
    fn update_text_input_content_sensitivity(
        &mut self,
        node: &Self::Node,
        sensitivity: primitives::text_input::ContentSensitivity,
    ) {
        WgpuBackend::update_text_input_content_sensitivity_impl(self, node, sensitivity)
    }

    fn update_text_area_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        WgpuBackend::update_field_placeholder_color_impl(self, node, color)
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
        WgpuBackend::create_text_area_impl(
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
        WgpuBackend::update_text_area_placeholder_impl(self, node, placeholder)
    }

    fn update_text_area_layout(
        &mut self,
        node: &Self::Node,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
    ) {
        WgpuBackend::update_text_area_layout_impl(self, node, wrap, min_rows, max_rows)
    }

    fn update_text_area_value(&mut self, node: &Self::Node, value: &str) {
        WgpuBackend::update_text_area_value_impl(self, node, value)
    }

    fn set_text_area_selection_listener(&mut self, node: &Self::Node, listener: Rc<dyn Fn(usize, usize)>) {
        // Author code: commit what it writes, as the other input sinks do.
        let listener: Rc<dyn Fn(usize, usize)> = Rc::new(move |start, end| {
            listener(start, end);
            schedule_flush();
        });
        WgpuBackend::set_text_area_selection_listener_impl(self, node, listener)
    }

    fn set_text_input_paste_handler(&mut self, node: &Self::Node, handler: runtime_shared::PasteHandler) {
        let handler: runtime_shared::PasteHandler = Rc::new(move |e| {
            handler(e);
            schedule_flush();
        });
        match &mut node.borrow_mut().kind {
            crate::node::NodeKind::TextInput { on_paste, .. } | crate::node::NodeKind::TextArea { on_paste, .. } => {
                *on_paste = Some(handler);
            }
            _ => {}
        }
    }

    fn make_text_area_handle(&self, node: &Self::Node) -> primitives::text_area::TextAreaHandle {
        primitives::text_area::TextAreaHandle::new(Rc::new(node.clone()), &crate::handles::WGPU_TEXT_FIELD_OPS)
    }
}

impl caps::ToggleOps for WgpuBackend {
    fn create_toggle(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WgpuBackend::create_toggle_impl(self, initial_value, flushing1(on_change), a11y)
    }

    fn update_toggle_value(&mut self, node: &Self::Node, value: bool) {
        WgpuBackend::update_toggle_value_impl(self, node, value)
    }
}

impl caps::SliderOps for WgpuBackend {
    fn create_slider(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WgpuBackend::create_slider_impl(
            self,
            initial_value,
            min,
            max,
            step,
            flushing1(on_change),
            a11y,
        )
    }

    fn update_slider_value(&mut self, node: &Self::Node, value: f32) {
        WgpuBackend::update_slider_value_impl(self, node, value)
    }

    fn update_slider_range(&mut self, node: &Self::Node, min: f32, max: f32, step: Option<f32>) {
        WgpuBackend::update_slider_range_impl(self, node, min, max, step)
    }
}

impl caps::ActivityIndicatorOps for WgpuBackend {
    fn create_activity_indicator(
        &mut self,
        size: primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<&Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WgpuBackend::create_activity_indicator_impl(self, size, color, a11y)
    }

    fn update_activity_indicator_size(
        &mut self,
        node: &Self::Node,
        size: primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        WgpuBackend::update_activity_indicator_size_impl(self, node, size)
    }

    fn update_activity_indicator_color(&mut self, node: &Self::Node, color: Option<&Color>) {
        WgpuBackend::update_activity_indicator_color_impl(self, node, color)
    }
}

// ---------------------------------------------------------------------------
// Scroll + safe area + virtualizer
// ---------------------------------------------------------------------------

impl caps::ScrollOps for WgpuBackend {
    // A drag-pan rubber-bands past the edge (`Host::drive_pan`); these
    // turn that off for the author who asked.
    fn apply_scroll_view_bounces(&mut self, node: &Self::Node, bounces: bool) {
        WgpuBackend::set_scroll_bounce_impl(self, node, Some(bounces), None)
    }

    fn apply_scroll_view_always_bounce(&mut self, node: &Self::Node, always: bool) {
        WgpuBackend::set_scroll_bounce_impl(self, node, None, Some(always))
    }

    fn create_scroll_view(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: on_scroll fires per scroll event AND per
        // momentum tick inside Host::tick; the flush microtask is
        // deduped so a burst costs one commit.
        let on_scroll = on_scroll.map(|f| -> Rc<dyn Fn(f32, f32)> {
            Rc::new(move |x, y| {
                f(x, y);
                schedule_flush();
            })
        });
        WgpuBackend::create_scroll_view_impl(self, axis, on_scroll, a11y)
    }

    fn observe_scroll_end(
        &mut self,
        node: &Self::Node,
        horizontal: bool,
        threshold: f32,
        on_end: Rc<dyn Fn()>,
    ) {
        // Dispatch-site glue, as `on_scroll`'s.
        let on_end: Rc<dyn Fn()> = Rc::new(move || {
            on_end();
            schedule_flush();
        });
        crate::scroll_end::observe(self, node, horizontal, threshold, on_end);
    }

    fn update_scroll_end_threshold(&mut self, node: &Self::Node, px: f32) {
        crate::scroll_end::set_threshold(self, node, px);
    }

    fn node_scroll(&self, node: &Self::Node) -> (f32, f32) {
        match &node.borrow().kind {
            crate::node::NodeKind::ScrollView { offset_x, offset_y, .. } => (*offset_x, *offset_y),
            _ => (0.0, 0.0),
        }
    }

    fn set_node_scroll(&mut self, node: &Self::Node, x: f32, y: f32) {
        WgpuBackend::set_node_scroll_impl(self, node, x, y)
    }

    fn make_scroll_view_handle(&self, node: &Self::Node) -> primitives::scroll_view::ScrollViewHandle {
        primitives::scroll_view::ScrollViewHandle::new(Rc::new(node.clone()), &crate::handles::WGPU_SCROLL_VIEW_OPS)
    }
}

impl caps::SafeAreaOps for WgpuBackend {
    fn apply_safe_area_padding(&mut self, node: &Self::Node, sides: SafeAreaSides) {
        WgpuBackend::apply_safe_area_padding_impl(self, node, sides)
    }

    fn apply_scroll_view_safe_area_inset(&mut self, node: &Self::Node, sides: SafeAreaSides) {
        WgpuBackend::apply_scroll_view_safe_area_inset_impl(self, node, sides)
    }

    fn mark_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
        WgpuBackend::mark_keyboard_avoiding_impl(self, node, avoid)
    }

    fn update_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
        WgpuBackend::update_keyboard_avoiding_impl(self, node, avoid)
    }
}

impl caps::GridOps for WgpuBackend {
    fn create_virtual_grid(
        &mut self,
        callbacks: primitives::virtual_grid::GridCallbacks<Self::Node>,
        overscan: primitives::virtual_grid::GridOverscan,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue, as `create_virtualizer`'s: mount/release
        // build and drop cells from the frame passes, WORLD-ENTERED
        // (`mount_cell` realizes — creation-side work that aborts outside
        // `World::enter`), then flush. Counts, sizes and keys are pure
        // reads and stay unwrapped.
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
                Rc::new(move |id| {
                    enter_mounted_world(|| f(id));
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
        crate::virtual_grid::create(self, callbacks, overscan, a11y)
    }

    fn set_virtual_grid_frozen(&mut self, node: &Self::Node, frozen: primitives::virtual_grid::FrozenPanes) {
        crate::virtual_grid::set_frozen(node, frozen);
    }

    fn set_virtual_grid_recycling(
        &mut self,
        node: &Self::Node,
        recycling: primitives::virtual_grid::GridRecycling,
    ) {
        // `rebind_cell` stages a write; the frame pass flushes the batch
        // before it lays the rebound cells out.
        crate::virtual_grid::set_recycling(node, recycling);
    }

    fn virtual_grid_data_changed(&mut self, node: &Self::Node) {
        crate::virtual_grid::data_changed(node);
    }

    fn release_virtual_grid(&mut self, node: &Self::Node) {
        crate::virtual_grid::release(node);
    }

    fn make_virtual_grid_handle(&self, node: &Self::Node) -> primitives::virtual_grid::VirtualGridHandle {
        primitives::virtual_grid::VirtualGridHandle::new(
            Rc::new(node.clone()),
            &crate::virtual_grid::WGPU_VIRTUAL_GRID_OPS,
        )
    }
}

impl caps::VirtualizerOps for WgpuBackend {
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
        // bug); `release_item` drops the row scope, whose cleanups get
        // the same ambient world guarantee.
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
        WgpuBackend::create_virtualizer_impl(self, callbacks, overscan, layout, a11y)
    }

    fn update_virtualizer_layout(
        &mut self,
        node: &Self::Node,
        overscan: f32,
        layout: primitives::virtualizer::VirtualLayout,
    ) {
        crate::virtualizer::set_layout(node, layout, overscan);
    }

    fn update_virtualizer_start_threshold(&mut self, node: &Self::Node, px: f32) {
        crate::virtualizer::set_start_threshold(node, px);
    }

    fn virtualizer_data_changed(&mut self, node: &Self::Node) {
        WgpuBackend::virtualizer_data_changed_impl(self, node)
    }

    fn configure_virtualizer_anchor(
        &mut self,
        node: &Self::Node,
        anchor: primitives::virtualizer_anchor::VirtualizerAnchor,
    ) {
        // Dispatch-site glue: the edge callbacks are author code run from
        // the frame passes; stage, then flush.
        let mut anchor = anchor;
        anchor.on_start_reached = anchor.on_start_reached.map(|f| -> Rc<dyn Fn()> {
            Rc::new(move || {
                f();
                schedule_flush();
            })
        });
        anchor.on_at_end = anchor.on_at_end.map(|f| -> Rc<dyn Fn(bool)> {
            Rc::new(move |at| {
                f(at);
                schedule_flush();
            })
        });
        crate::virtualizer::configure_anchor(node, anchor);
    }

    fn set_virtualizer_content_inset(
        &mut self,
        node: &Self::Node,
        inset: primitives::virtualizer::ContentInset,
    ) {
        crate::virtualizer::set_content_inset(node, inset);
    }

    fn release_virtualizer(&mut self, node: &Self::Node) {
        crate::virtualizer::release(node);
    }

    fn make_virtualizer_handle(&self, node: &Self::Node) -> primitives::virtualizer::VirtualizerHandle {
        primitives::virtualizer::VirtualizerHandle::new(
            Rc::new(node.clone()),
            &crate::virtualizer::WGPU_VIRTUALIZER_OPS,
        )
    }
}

// ---------------------------------------------------------------------------
// Graphics + portal + presence + navigator
// ---------------------------------------------------------------------------

impl caps::GraphicsOps for WgpuBackend {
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
        WgpuBackend::create_graphics_impl(self, on_ready, on_resize, on_lost, a11y)
    }

    fn make_graphics_handle(&self, node: &Self::Node) -> primitives::graphics::GraphicsHandle {
        WgpuBackend::make_graphics_handle_impl(self, node)
    }
}

impl caps::PortalOps for WgpuBackend {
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
        WgpuBackend::create_portal_impl(self, target, on_dismiss, trap_focus, a11y)
    }

    fn update_portal_target(&mut self, node: &Self::Node, target: primitives::portal::PortalTarget) {
        WgpuBackend::update_portal_target_impl(self, node, target)
    }

    // `trap_focus` is not implemented on this backend, at creation or after.
    fn update_portal_trap_focus(&mut self, _node: &Self::Node, _trap: bool) {}

    fn set_portal_hidden(&mut self, node: &Self::Node, hidden: bool) {
        // Read by the renderer and the input walks; the next frame paints
        // the portal or leaves it out.
        if let crate::node::NodeKind::Portal { hidden: flag, .. } = &node.borrow().kind {
            if flag.replace(hidden) != hidden {
                crate::scheduler::request_redraw();
            }
        }
    }

    fn portal_focus_release(&self, node: &Self::Node) -> Option<Box<dyn FnOnce()>> {
        // Run by the caller with the backend released: the blur runs the
        // field's focus handlers, author code.
        let portal = node.clone();
        let backend = crate::backend_impl::global_self();
        Some(Box::new(move || {
            if let Some(backend) = backend.and_then(|w| w.upgrade()) {
                crate::backend_impl::release_focus_within(&backend, &portal);
            }
        }))
    }
}

impl caps::PresenceOps for WgpuBackend {
    fn apply_presence(
        &mut self,
        node: &Self::Node,
        state: primitives::presence::PresenceState,
        transition: Option<(u32, Easing)>,
    ) {
        WgpuBackend::apply_presence_impl(self, node, state, transition)
    }
}

impl caps::NavigatorOps for WgpuBackend {
    // Every method is the caps trait's default: the vocabulary's
    // navigator handler never calls them — it mounts navigators over
    // `ViewOps`/`LifecycleOps` and folds screen chrome itself
    // (docs/runtime-v2-deletion-baseline.md §2.3). Native push / header
    // chrome on this backend must come through the scene registry, not
    // a new backend cap.
}

// ---------------------------------------------------------------------------
// External + document
// ---------------------------------------------------------------------------

impl caps::ExternalOps for WgpuBackend {
    fn create_external(
        &mut self,
        type_id: TypeId,
        type_name: &'static str,
        payload: &Rc<dyn Any>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        WgpuBackend::create_external_impl(self, type_id, type_name, payload, a11y)
    }

    fn release_external(&mut self, node: &Self::Node) {
        WgpuBackend::release_external_impl(self, node)
    }
}

impl caps::DocumentOps for WgpuBackend {}

// ---------------------------------------------------------------------------
// Style + assets
// ---------------------------------------------------------------------------

impl caps::StyleOps for WgpuBackend {
    fn apply_style(&mut self, node: &Self::Node, style: &Rc<StyleRules>) {
        WgpuBackend::apply_style_impl(self, node, style)
    }

    /// What an unstyled text draws at, the size the OS text size scales it
    /// from (the vocabulary scales the rules this backend receives).
    fn unstyled_font_size(&self) -> f32 {
        crate::style_convert::UNSTYLED_FONT_SIZE
    }

    fn on_node_unstyled(&mut self, node: &Self::Node) {
        WgpuBackend::on_node_unstyled_impl(self, node)
    }

    fn attach_states(&mut self, node: &Self::Node, setter: Rc<dyn Fn(StateBits, bool)>) {
        // Dispatch-site glue: hover/press/focus state flips can stage
        // writes when the style path routes states through signals.
        // The interaction Host fires the setter from its press/hover
        // tracking.
        let setter: Rc<dyn Fn(StateBits, bool)> = {
            let f = setter;
            Rc::new(move |bits, on| {
                f(bits, on);
                schedule_flush();
            })
        };
        WgpuBackend::attach_states_impl(self, node, setter)
    }

    fn set_disabled(&mut self, node: &Self::Node, disabled: bool) {
        WgpuBackend::set_disabled_impl(self, node, disabled)
    }
}

impl caps::AssetOps for WgpuBackend {
    fn register_asset(&mut self, id: AssetId, kind: AssetTag, source: &AssetSource) {
        WgpuBackend::register_asset_impl(self, id, kind, source)
    }

    fn unregister_asset(&mut self, id: AssetId, kind: AssetTag) {
        WgpuBackend::unregister_asset_impl(self, id, kind)
    }

    fn register_typeface(
        &mut self,
        id: runtime_shared::assets::TypefaceId,
        family_name: &str,
        faces: &[runtime_shared::assets::TypefaceFace],
        // Read from the typeface itself where a style resolves it
        // (`typefaces::stack`).
        _fallback: runtime_shared::assets::SystemFallback,
    ) {
        WgpuBackend::register_typeface_impl(self, id, family_name, faces)
    }

    fn unregister_typeface(&mut self, id: runtime_shared::assets::TypefaceId) {
        WgpuBackend::unregister_typeface_impl(self, id)
    }
}

// ---------------------------------------------------------------------------
// A11y + animation + introspection
// ---------------------------------------------------------------------------

impl caps::A11yOps for WgpuBackend {
    fn update_accessibility(
        &mut self,
        node: &Self::Node,
        a11y: &AccessibilityProps,
        inferred_role: Option<Role>,
    ) {
        WgpuBackend::update_accessibility_impl(self, node, a11y, inferred_role)
    }

    fn announce_for_accessibility(&mut self, msg: &str, priority: LiveRegionPriority) {
        WgpuBackend::announce_for_accessibility_impl(self, msg, priority)
    }

    fn dump_accessibility_tree(&self) -> Option<AccessibilityTree> {
        WgpuBackend::dump_accessibility_tree_impl(self)
    }
}

impl caps::AnimationOps for WgpuBackend {
    fn set_animated_f32(&mut self, node: &Self::Node, prop: AnimProp, value: f32) {
        WgpuBackend::set_animated_f32_impl(self, node, prop, value)
    }

    fn set_animated_color(&mut self, node: &Self::Node, prop: AnimProp, value: [f32; 4]) {
        WgpuBackend::set_animated_color_impl(self, node, prop, value)
    }
}

impl caps::IntrospectionOps for WgpuBackend {
    fn is_released(&self, node: &Self::Node) -> bool {
        self.layout.is_dropped(node.borrow().layout)
    }

    /// The keyboard kind a text input holds, the one a phone shell raises
    /// for it (`Host::focused_soft_keyboard`). `None` under a desktop or web
    /// skin, where no shell raises a typed keyboard, and off a text input.
    fn keyboard_kind(&self, node: &Self::Node) -> Option<primitives::text_input::KeyboardKind> {
        if !self.platform_impl().is_mobile() {
            return None;
        }
        match &node.borrow().kind {
            crate::node::NodeKind::TextInput { keyboard, .. } => Some(*keyboard),
            _ => None,
        }
    }

    fn style_transition_active(&self, node: &Self::Node) -> bool {
        self.animator.style_transition_active(node.borrow().layout, crate::time::Instant::now())
    }

    fn frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        WgpuBackend::frame_impl(self, node)
    }

    fn absolute_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        WgpuBackend::absolute_frame_impl(self, node)
    }

    fn native_pointer(&self, _node: &Self::Node, steps: &[caps::PointerStep]) -> Option<caps::NativeInjection> {
        WgpuBackend::native_pointer_impl(self, steps)
    }

    fn native_key(&self, _node: &Self::Node, press: &caps::KeyPress) -> Option<caps::NativeInjection> {
        WgpuBackend::native_key_impl(self, press)
    }

    /// The Robot's `set_viewport`, through the shell's window resize
    /// (`Host::set_window_resize_hook`); unsupported without one.
    fn resize_window(&self, _node: &Self::Node, width: f32, height: f32) -> Option<caps::NativeInjection> {
        let resize = self.window_resize.clone()?;
        Some(Box::new(move || resize(width, height)))
    }

    /// The Robot's `set_orientation`, through the shell's screen turn
    /// (`Host::set_orientation_hook`); unsupported without one, or where
    /// the shell says the app can't turn.
    fn set_orientation(&self, _node: &Self::Node, orientation: caps::ScreenOrientation) -> Option<caps::NativeInjection> {
        let turn = self.orientation.clone()?;
        turn(orientation)
    }

    /// The shortcut modifier the engine's text fields read: the active
    /// skin's platform, not the machine's (a phone skin on a Mac uses
    /// iOS's Command or Android's Control).
    fn shortcut_modifier_is_meta(&self) -> bool {
        self.platform_impl().is_apple()
    }

    fn is_focused(&self, node: &Self::Node) -> Option<bool> {
        Some(self.focused_input.as_ref().is_some_and(|f| Rc::ptr_eq(f, node)))
    }

    fn supports_native_introspection(&self) -> bool {
        true
    }

    fn introspect_native(&self, node: &Self::Node) -> Option<runtime_shared::introspect::NativeNode> {
        Some(WgpuBackend::introspect_native_impl(self, node))
    }

    fn is_shown(&self, node: &Self::Node) -> Option<bool> {
        Some(WgpuBackend::is_shown_impl(self, node))
    }

    fn content_clip(&self, node: &Self::Node) -> Option<caps::ContentClip> {
        Some(WgpuBackend::content_clip_impl(self, node))
    }

    fn hit_contains(&self, node: &Self::Node, x: f32, y: f32) -> Option<bool> {
        WgpuBackend::hit_contains_impl(self, node, x, y)
    }

    fn scroll_port(&self, node: &Self::Node, target: caps::ScrollTarget) -> Option<caps::ScrollPort> {
        WgpuBackend::scroll_port_impl(self, node, target)
    }

    fn set_scroll_offset(
        &self,
        node: &Self::Node,
        target: caps::ScrollTarget,
        x: f32,
        y: f32,
    ) -> Option<caps::NativeInjection> {
        WgpuBackend::set_scroll_offset_impl(self, node, target, x, y)
    }
}

// ---------------------------------------------------------------------------
// Batch + wire bindings
// ---------------------------------------------------------------------------

impl caps::BatchOps for WgpuBackend {}

impl caps::WireBindingOps for WgpuBackend {}
