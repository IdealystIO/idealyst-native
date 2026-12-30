//! The iOS backend's scene front: boot path, flush driver, and the
//! [`runtime_scene::Host`] + capability-trait (`runtime_vocabulary::caps`)
//! impls on `IosBackend`.
//!
//! Every trait method delegates to an inherent `*_impl` method in `imp/`,
//! where the UIKit mechanism lives (UIView creation, Taffy layout, style
//! translation, transitions, UICollectionView virtualizer cells — and the
//! comments on the ScrollView bounds/origin and clear_children/Taffy-sync
//! quirks). This module adds only the dispatch-site flush glue on top.
//! `backend-web/src/newcore.rs` and `backend-macos/src/newcore.rs` are the
//! same shape for the DOM and AppKit; keep the three in sync.
//!
//! # Delegation notes
//!
//! Every capability delegates directly. The ones with extra glue:
//!
//! | Trait | Note |
//! |---|---|
//! | `runtime_scene::Host` | `create_anchor` → `create_anchor_impl`, `supports_splice` → `supports_child_splice_impl` |
//! | `AppEnvOps` | keyboard / pointer sinks wrapped (dispatch-site glue) |
//! | `LifecycleOps` | `is_hydrating` is always `false` — native never hydrates |
//! | `InputOps` | touch / wheel / hover / file-drop handlers wrapped |
//! | `PressableOps`, `ButtonOps`, `LinkOps`, `ToggleOps`, `SliderOps`, `ScrollOps`, `PortalOps`, `GraphicsOps`, `ImageOps`, `TextInputOps` | author callbacks wrapped |
//! | `TextOps` | js-binding methods take the trait-default no-ops (`supports_js_text_bindings` is `false`) |
//! | `VirtualizerOps` | mount / release / measured-size wrapped; mount/release also enter the world (see [`enter_mounted_world`]) |
//! | `NavigatorOps` | host callbacks deliberately NOT wrapped — see impl |
//! | `DocumentOps` | web-flavored methods (`create_element`, `attach_html_*`, `register_raw_css`) take the trait-default no-ops |
//! | `StyleOps` | class minting returns the trait-default `None`, so the vocabulary's `attach_style` takes the `apply_styled_variants` path; `attach_states` setter wrapped |
//! | `WireBindingOps` | wire-recorder no-ops on this backend |
//!
//! # Styling note
//!
//! On this backend `mint_style_class` / `mint_class_for_app` /
//! `supports_js_class_bindings` all take the trait-default path
//! (`None` / `false`): iOS styles are applied per-node via
//! `apply_style`/`apply_styled_variants` and re-fired through the
//! theme-cohort driver on token updates
//! (`token_updates_propagate_via_cascade` is `false`, so cohort
//! fan-out — not CSS cascade — is the token-update mechanism). Any
//! style engine must keep driving the cohort re-apply path on native.
//!
//! # Boot path — [`start`] / [`run_in_view`]
//!
//! iOS has no Rust app-host crate (`host-ios-mobile` is the wgpu *embed*
//! host). The UIKit host is the CLI-generated Swift shell
//! (`crates/tools/run/ios/templates`) plus a generated wrapper staticlib
//! (`crates/tools/build/ios`) whose `ios_main(root_view)` calls
//! [`run_in_view`] — the iOS counterpart of `host_appkit::run`. [`start`]
//! owns everything from "backend is wired to a root view" onward, step for
//! step with `backend_macos::newcore::start`:
//!
//! 1. Install the default monotonic time source, then
//!    `runtime_vocabulary::backend::install_env_services` for the
//!    ambient environment reads (current platform, color scheme, URL
//!    opener, full-screen setter, AX announcer). Both precede the
//!    build — a component body may read `platform()` while constructing.
//! 2. `Registry` (`register_builtins` + the `register` seam) + `World`
//!    + `world.enter(realize)`.
//! 3. `runtime_shared::scheduling::drain_buffered_microtasks()` — the
//!    boot opened a mount-buffering window (`begin_mount_buffering`)
//!    before realizing, so microtasks scheduled during the build
//!    (deferred chrome, follow-up layout passes) run HERE,
//!    synchronously, before `finish` — landing in the first
//!    layout/paint. Without the window a `dispatch_async` microtask
//!    lands a run-loop turn AFTER the first paint. A [`schedule_flush`]
//!    issued during the window also buffers and therefore commits
//!    inside this drain — staged writes cannot leak past the first
//!    paint.
//! 4. `finish(root)` — parents the single root UIView into the host root
//!    and runs the first Taffy layout pass.
//! 5. `world.flush()` — commit anything staged during mount (ref-fill
//!    callbacks, handler setup) before the first paint.
//! 6. Install the flush driver (the `backend-apple-core`
//!    post-dispatch hook), retain `{Realized, backend, registry,
//!    world}` in the returned [`NewCoreApp`]. The Swift-shell wrapper
//!    stashes the value for the process lifetime.
//!
//! **Hydration is NOT in scope** (native never hydrates).
//!
//! # Flush driver — dispatch-site glue, no polling
//!
//! The kernel stages writes; nothing is observable until the host
//! driver calls [`World::flush`]. Two entry points cover every place
//! author code runs:
//!
//! 1. **Author-callback wrapping (this module).** Every
//!    callback-taking capability impl below wraps the author callback
//!    before delegating to the backend machinery: press/click,
//!    input/change, toggle, slider, scroll, hover, wheel, touch, key,
//!    blur/focus, file-drop, image load/error, link activation, portal
//!    dismiss, graphics lifecycle, virtualizer row mount/release,
//!    state setters, and the app-level key handler. The wrapper calls
//!    the author fn, then [`schedule_flush`] — one deduped
//!    `runtime_shared::scheduling::schedule_microtask`, which on this
//!    platform is `dispatch_async(main_queue)` (see
//!    `backend_apple_core::scheduler`) and drains on a LATER run-loop
//!    iteration — strictly AFTER the current UIKit event's synchronous
//!    dispatch (gesture recognizers, target-action, delegate
//!    callbacks) completes. Net effect: stage during dispatch, commit
//!    at the run-loop turn boundary right after.
//! 2. **Post-dispatch hook (`backend_apple_core::dispatch_hook`).**
//!    Author code also runs from non-event surfaces: `after_ms`
//!    timers, `after_animation_frame` one-shots, `raf_loop` iterations
//!    (the animation clock), and async-executor future polls. The
//!    apple-core scheduler and executor fire a thread-local hook after
//!    each such callback; [`start`] installs [`schedule_flush`] into
//!    that slot (`backend_macos::newcore` installs the same hook).
//!
//! **Why no event-monitor / frame-tick safety net:** UIKit has no
//! `NSEvent addLocalMonitor…` equivalent — there is no app-level
//! "observe every event before dispatch" seam — and none is needed:
//! unlike AppKit, UIKit controls do NOT run nested
//! `nextEventMatchingMask:` tracking loops that bypass wrapped
//! callbacks (UIControl/UIGestureRecognizer deliver through
//! target-action and delegate callbacks, all of which the backend
//! installs and this module wraps). Every author-code entry point on
//! this backend is either a wrapped callback (list above) or a hooked
//! scheduler/executor surface, so a CADisplayLink poll would only add
//! idle wakeups. Residual surface NOT covered: callbacks installed by
//! third-party scene-`Registry` mount handlers — those must call
//! [`schedule_flush`] after author callbacks themselves.
//!
//! Everything funnels through [`schedule_flush`]/`flush_now`, which
//! skips re-entrant flushes (`world.is_flushing()`) — belt and braces;
//! a main-queue microtask can't actually preempt a synchronous flush.
//!
//! # Module layout / gating
//!
//! Unlike `backend-macos` (whole module `cfg(target_os = "macos")`),
//! the flush-driver glue here is host-compilable and host-TESTED:
//! this crate's UIKit half only builds under `target_os = "ios"`, so
//! `cargo test -p backend-ios-mobile` on a mac host is the closest
//! reachable unit-test gate (same posture as the un-gated
//! `splice_policy` / `portal_policy` modules). The Host/caps impls and
//! the boot path are inside the `cfg(target_os = "ios")` section below;
//! they are exercised by the `--target aarch64-apple-ios-sim` build and
//! the `newcore-ios-smoke` app.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_shared::primitives;
use runtime_world::World;

// Re-exported so the Swift-shell wrapper crates (and the smoke app)
// can name the boot-path types without a direct runtime-scene
// dependency — mirrors `backend_macos::newcore`.
pub use runtime_scene::Element as SceneElement;
pub use runtime_scene::Registry as SceneRegistry;

// ===========================================================================
// Flush driver (host-compilable glue — see module docs on gating)
// ===========================================================================

thread_local! {
    /// The world the flush driver commits. Kept out of [`NewCoreApp`]'s
    /// custody so [`schedule_flush`] never touches app state (a flush
    /// can run while the app value is mid-construction inside `start`).
    static FLUSH_WORLD: RefCell<Option<World>> = const { RefCell::new(None) };
    /// Dedup flag: one queued flush microtask at a time.
    static FLUSH_QUEUED: Cell<bool> = const { Cell::new(false) };
}

fn set_flush_world(world: Option<World>) {
    FLUSH_WORLD.with(|w| *w.borrow_mut() = world);
}

/// Queue one flush of the mounted world on the framework microtask
/// queue (deduped). Safe to call any time; a no-op before [`start`].
/// The dispatch-site wrappers and the apple-core post-dispatch hook
/// call this right after author-visible dispatch. During a
/// mount-buffering window the microtask buffers and commits inside the
/// boot's synchronous drain (module docs, step 3).
pub fn schedule_flush() {
    if FLUSH_QUEUED.with(|q| q.replace(true)) {
        return;
    }
    runtime_shared::scheduling::schedule_microtask(|| {
        FLUSH_QUEUED.with(|q| q.set(false));
        flush_now();
    });
}

/// A link (deep link / universal link) arrived while the app is running:
/// hand it to the framework's inbound-link ingress — observers, then
/// interceptors, then the navigators — and flush, because the host calls
/// this from a raw UIKit app-delegate callback outside every framework-wrapped
/// handler, so nothing else would commit the staged navigation. Returns
/// whether the link landed. Main thread only.
pub fn deliver_inbound_link(url: &str) -> bool {
    let landed = runtime_shared::inbound_link::deliver(url);
    schedule_flush();
    landed
}

/// Flush the mounted world immediately (skipped while it is already
/// mid-flush).
pub(crate) fn flush_now() {
    let world = FLUSH_WORLD.with(|w| w.borrow().clone());
    if let Some(world) = world {
        if !world.is_flushing() {
            world.flush();
        }
    }
}

/// True while an app is mounted. Probe for shared transports (robot
/// relay), mirroring `backend_web::newcore`.
pub fn is_booted() -> bool {
    FLUSH_WORLD.with(|w| w.borrow().is_some())
}

/// The world mounted by the boot path (a cheap handle clone; `None`
/// before boot / after stop).
///
/// Host-integration seam: an embedded renderer mounted INSIDE this
/// app's tree — the wgpu simulator preview
/// (`host_ios_mobile::mount`) — realizes its scene into this
/// SAME world, so the app's existing flush driver (dispatch-site
/// wrappers + the apple-core scheduler/executor post-dispatch hook)
/// commits the embedded app's staged writes with no second driver:
/// one thread, one world, one logical update stream. Mirrors
/// `backend_web::newcore::mounted_world`.
pub fn mounted_world() -> Option<World> {
    FLUSH_WORLD.with(|w| w.borrow().clone())
}

/// Synchronously commit staged writes (skipped mid-flush; no-op before
/// boot). Interop seam for callers that stage writes and must return
/// with the tree updated (robot verbs, in-app self-tests) — they
/// cannot ride the async microtask the dispatch-site glue queues.
pub fn flush_sync() {
    flush_now();
}

// ===========================================================================
// Viewport source (the iOS resize/rotation seam —
// host-compilable half, regression-tested below)
// ===========================================================================
//
// The vocabulary's per-world viewport/breakpoint ctx
// (`runtime_vocabulary::viewport`) is SEED-ONLY unless the platform
// pushes live sizes (its module docs). This backend's resize seam is
// `LayoutObserverView::layoutSubviews` (imp/callbacks.rs — UIKit calls
// it on every host bounds change: rotation, split-view, first
// measurement); it writes the shared TLS value
// (`runtime_shared::set_viewport_size`) — the world ctx SEEDS from it —
// and additionally calls
// [`forward_viewport`] so breakpoint-dependent author reactivity
// re-fires on rotation instead of freezing at its seed.
//
// Discipline (mirrors `backend_web::newcore`'s resize listener and
// `backend_macos::newcore` mechanically): the seam runs OUTSIDE
// `World::enter` (a UIKit layout callback), so the boot CAPTURES the
// world's signal handle — capture, don't inject — and the push stages
// through the handle (routes to its own world, equality-guarded,
// dead-world writes are silent no-ops) then rides one deduped
// [`schedule_flush`]: the same event-boundary glue as every
// dispatch-site wrapper.

thread_local! {
    /// The mounted world's viewport signal (`Copy` handle). `None`
    /// before boot / after teardown, so the seam then costs one TLS
    /// read and nothing else.
    static VIEWPORT_SINK: Cell<Option<runtime_world::Signal<runtime_shared::ViewportSize>>> =
        const { Cell::new(None) };
}

fn set_viewport_sink(sig: Option<runtime_world::Signal<runtime_shared::ViewportSize>>) {
    VIEWPORT_SINK.with(|s| s.set(sig));
}

/// Forward one platform viewport mirror into the mounted world's
/// viewport ctx (no-op before boot / after teardown). Called by the
/// same iOS seam that writes `runtime_shared::set_viewport_size`, with
/// the same value — the two sinks never diverge.
pub(crate) fn forward_viewport(size: runtime_shared::ViewportSize) {
    let Some(sig) = VIEWPORT_SINK.with(|s| s.get()) else {
        return;
    };
    // Staged write outside `enter` + one deduped flush — commits at
    // the next run-loop turn boundary, like every wrapped callback.
    sig.set(size);
    schedule_flush();
}

thread_local! {
    /// The mounted world's display-scale signal; same lifetime as the
    /// viewport sink.
    static SCALE_SINK: std::cell::Cell<Option<runtime_world::Signal<f32>>> =
        const { std::cell::Cell::new(None) };
}

fn set_scale_sink(sig: Option<runtime_world::Signal<f32>>) {
    SCALE_SINK.with(|s| s.set(sig));
}

/// Report the display scale (device pixels per point): writes the shared
/// value a world's viewport ctx seeds from and, once mounted, the world's
/// scale signal, then flushes, so an image with a `srcset` re-picks
/// (`runtime_vocabulary::viewport`, "Display scale"). Called by `LayoutObserverView::layoutSubviews` (imp/callbacks.rs) with the view's `traitCollection.displayScale`, which UIKit re-lays-out on a change of screen (an external display).
/// A repeat of the current scale stages nothing; nonsense (non-finite,
/// zero, negative) is ignored.
pub(crate) fn forward_display_scale(scale: f32) {
    if !(scale.is_finite() && scale > 0.0) {
        return;
    }
    runtime_shared::set_display_scale(scale);
    let Some(sig) = SCALE_SINK.with(|s| s.get()) else {
        return;
    };
    if sig.peek() != scale {
        sig.set(scale);
        schedule_flush();
    }
}

/// Report a soft-keyboard move to author code (`keyboard_inset()`).
/// Called by the keyboard seam (`IosBackend::keyboard_moved`,
/// fed by `UIKeyboardWillChangeFrameNotification`) with the inset the
/// keyboard is animating to. Same discipline as [`forward_viewport`]: the
/// seam runs outside `World::enter`, so the push stages through the
/// vocabulary's captured handle and rides one deduped [`schedule_flush`].
/// Before any world reads `keyboard_inset()` the value is kept as the seed.
pub(crate) fn forward_keyboard_inset(inset: runtime_shared::KeyboardInset) {
    runtime_vocabulary::keyboard::push(inset);
    schedule_flush();
}

/// Report new safe-area insets to the mounted world
/// (`runtime_vocabulary::safe_area`): author `safe_area_insets()` readers
/// and every `safe_area` container's re-apply effect. Called by the
/// observer's `safeAreaInsetsDidChange` with the same value it writes to
/// `runtime_shared::set_safe_area_insets` (the dev client's source). Same
/// discipline as [`forward_keyboard_inset`]: the push stages through the
/// vocabulary's captured handle and rides one deduped [`schedule_flush`];
/// before any world reads the insets the value is kept as the seed.
pub(crate) fn forward_safe_area(insets: runtime_shared::EdgeInsets) {
    runtime_vocabulary::safe_area::push(insets);
    schedule_flush();
}

/// Run a platform-invoked vocabulary callback with the mounted world
/// ambient (`World::enter`).
///
/// WHY (bug: flat_list rendered ZERO rows): virtualizer `mount_item` REALIZES a row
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
/// Host-compilable (like the flushing* wrappers) so the glue tests can
/// pin it without UIKit.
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
/// Wrap a two-value author callback (a selection's `(start, end)`).
fn flushing2<A: 'static, B: 'static>(f: Rc<dyn Fn(A, B)>) -> Rc<dyn Fn(A, B)> {
    Rc::new(move |a, b| {
        f(a, b);
        schedule_flush();
    })
}

fn flushing1<A: 'static>(f: Rc<dyn Fn(A)>) -> Rc<dyn Fn(A)> {
    Rc::new(move |a| {
        f(a);
        schedule_flush();
    })
}

/// Wrap a key handler (`&KeyEvent -> KeyOutcome`; outcome passes
/// through so the backend's suppress-default decision is unchanged).
fn flushing_key(f: primitives::key::KeyDownHandler) -> primitives::key::KeyDownHandler {
    Rc::new(move |ev| {
        let outcome = f(ev);
        schedule_flush();
        outcome
    })
}

/// Wrap the app-level keyboard sink: both entry points (key, focus loss)
/// run author listeners, so each queues the flush after it returns. The
/// key outcome passes through unchanged.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
fn flushing_keyboard_sink(sink: primitives::key::KeyboardSink) -> primitives::key::KeyboardSink {
    let on_lost = sink.clone();
    primitives::key::KeyboardSink::new(
        move |ev| {
            let outcome = sink.key(ev);
            schedule_flush();
            outcome
        },
        move || {
            on_lost.focus_lost();
            schedule_flush();
        },
    )
}

/// Wrap the app-level pointer sink: every entry point (event, lock
/// change, focus loss) runs author listeners or publishes app state, so
/// each queues the flush after it returns.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
fn flushing_pointer_sink(
    sink: runtime_shared::pointer_input::PointerSink,
) -> runtime_shared::pointer_input::PointerSink {
    let on_lock = sink.clone();
    let on_lost = sink.clone();
    runtime_shared::pointer_input::PointerSink::new(
        move |ev| {
            let outcome = sink.event(ev);
            schedule_flush();
            outcome
        },
        move |locked| {
            on_lock.lock_changed(locked);
            schedule_flush();
        },
        move || {
            on_lost.focus_lost();
            schedule_flush();
        },
    )
}

// ===========================================================================
// iOS-only half: boot path + Host + capability-trait delegation
// ===========================================================================

#[cfg(target_os = "ios")]
pub use ios_impl::{run_in_view, start, NewCoreApp};

#[cfg(target_os = "ios")]
mod ios_impl {
    use std::any::{Any, TypeId};
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::rc::Rc;

    use objc2::rc::Retained;
    use objc2_foundation::MainThreadMarker;
    use objc2_ui_kit::UIView;
    use runtime_shared::accessibility::{
        AccessibilityProps, AccessibilityTree, LiveRegionPriority, Role,
    };
    use runtime_shared::animation::AnimProp;
    use runtime_shared::assets::{
        AssetId, AssetSource, AssetTag, SystemFallback, TypefaceFace, TypefaceId,
    };
    use runtime_shared::breakpoint::Breakpoint;
    use runtime_shared::introspect::NativeNode;
    use runtime_shared::primitives;
    use runtime_shared::primitives::portal::ViewportRect;
    use runtime_shared::styled_text::TextRun;
    use runtime_shared::{
        Action, BackendBatch, Color, ColorScheme, Easing, FileDropHandler, FontFamily,
        HoverHandler, ImageErrorHandler, ImageLoadHandler, PageMetadata, Platform, SafeAreaSides,
        Screenshot, StateBits, StyleApplication, StyleRules, TokenEntry, Tokenized, TouchHandler,
        TouchId, VirtualizerCallbacks, WheelHandler,
    };
    use runtime_scene::{realize, Element, Host, Realized, Registry};
    use runtime_vocabulary::caps;
    use runtime_world::World;

    use super::{
        flushing0, flushing1, flushing2, flushing_key, flushing_keyboard_sink, flushing_pointer_sink, schedule_flush,
        forward_display_scale, set_flush_world, set_scale_sink, set_viewport_sink,
    };
    use crate::imp::{IosBackend, IosNode};

    // =======================================================================
    // Boot path
    // =======================================================================

    /// Everything the boot path must keep alive. Field order is drop
    /// order: the realized tree unmounts before the world (its slots'
    /// owner) dies. The Swift-shell wrapper stashes this for the
    /// process lifetime; [`NewCoreApp::stop`] is the test/teardown
    /// path.
    pub struct NewCoreApp {
        realized: Realized<IosNode>,
        _backend: Rc<RefCell<IosBackend>>,
        _registry: Rc<Registry<IosBackend>>,
        world: World,
    }

    impl NewCoreApp {
        /// Borrow the live tree (tests, diagnostics).
        pub fn with_realized<R>(&self, f: impl FnOnce(&Realized<IosNode>) -> R) -> R {
            f(&self.realized)
        }

        /// The mounted world (tests can flush it explicitly).
        pub fn world(&self) -> &World {
            &self.world
        }

        /// Unmount: unhooks the flush driver (dispatch hook + world
        /// reference), then drops the `Realized` (cleanups fire, views
        /// detach from the live tree's point of view) and the world.
        /// The wrapper's `ios_teardown` calls this.
        pub fn stop(self) {
            // Drop the pointer source: releases a lock preference and shows
            // the pointer again.
            if let Ok(mut b) = self._backend.try_borrow_mut() {
                IosBackend::set_pointer_sink_impl(&mut b, None);
            }
            backend_apple_core::dispatch_hook::clear_dispatch_hook();
            set_viewport_sink(None);
            set_scale_sink(None);
            set_flush_world(None);
            drop(self);
        }
    }

    /// The iOS counterpart of `host_appkit::run` — the body of the CLI
    /// wrapper's `ios_main` (see module docs, "Boot path": iOS host
    /// duties live in the generated Swift shell, so this function IS the
    /// host boot). Performs the idempotent installs (scheduler, logger,
    /// global self-handle), opens the mount-buffering window around
    /// [`start`], and hands the retained view to the backend as host
    /// root.
    ///
    /// # Safety
    /// - Must be invoked on the main thread.
    /// - `root_view` must be a non-null, valid `UIView *` (the Swift
    ///   host's view-controller root view), retained by the caller for
    ///   at least the duration of this call.
    pub unsafe fn run_in_view(
        root_view: *mut c_void,
        register: impl FnOnce(&mut Registry<IosBackend>),
        build: impl FnOnce() -> Element,
    ) -> NewCoreApp {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view: Retained<UIView> = unsafe {
            Retained::retain(root_view as *mut UIView)
                .expect("newcore::run_in_view: root_view must be non-null")
        };

        // Idempotent installs — the flush
        // driver rides schedule_microtask, so the scheduler must exist
        // before anything schedules. Logger keeps `log_*` (and the
        // smoke self-test's output) visible in the simulator's system
        // log.
        backend_apple_core::scheduler::install_scheduler();
        backend_apple_core::log::install_logger();

        let mut backend = IosBackend::new(mtm);
        backend.set_host_root(view);
        let backend = Rc::new(RefCell::new(backend));
        // Global weak self-handle: animation writes, deferred syncs,
        // and navigator closures reach the backend through this.
        crate::imp::install_global_self(Rc::downgrade(&backend));

        // Mount-buffering brackets (module docs, step 3): `start`
        // drains synchronously before `finish`, so deferred build
        // microtasks land in the first paint.
        backend_apple_core::scheduler::begin_mount_buffering();
        let app = start(backend, register, build);
        backend_apple_core::scheduler::end_mount_buffering();
        app
    }

    /// Mount an element tree into an already-view-wired
    /// backend. The caller must have constructed the backend, set its
    /// host root, installed the scheduler + global self-handle, and
    /// opened a mount-buffering window — [`run_in_view`] is the
    /// canonical caller. Mirrors `backend_macos::newcore::start` step
    /// for step (see module docs for the sequence).
    ///
    /// `register` runs after [`runtime_vocabulary::register_builtins`],
    /// so apps/SDKs can register their own payload handlers on the same
    /// registry before the tree realizes. The build closure runs inside
    /// `world.enter`, so free `signal()`/`effect()` calls work;
    /// top-level creations are world-root-owned (they live until app
    /// teardown).
    #[inline]
    pub fn start(
        backend: Rc<RefCell<IosBackend>>,
        register: impl FnOnce(&mut Registry<IosBackend>),
        build: impl FnOnce() -> Element,
    ) -> NewCoreApp {
        // `#[inline]` is load-bearing, not a perf hint: as a plain
        // non-generic `pub` fn this is codegen'd into the rlib and can
        // survive to the final link, instantiating
        // `register_builtins_with::<_, AllBuiltins>` and re-anchoring
        // the WHOLE builtin vocabulary even for an app that selected a
        // smaller set through `start_with`.
        start_with::<runtime_vocabulary::AllBuiltins, _, _>(backend, register, build)
    }

    /// [`start`], booting only the builtin primitives `S` selects.
    ///
    /// Compile-time selection: an unselected primitive's registration
    /// folds away, nothing names its handler, and the linker drops it
    /// along with the backend code it alone reached. See
    /// [`runtime_vocabulary::BuiltinSet`]. Realizing a payload this set
    /// omits panics at mount.
    pub fn start_with<S, R, B>(
        backend: Rc<RefCell<IosBackend>>,
        register: R,
        build: B,
    ) -> NewCoreApp where
        S: runtime_vocabulary::BuiltinSet,
        R: FnOnce(&mut Registry<IosBackend>),
        B: FnOnce() -> Element,
    {
        // Monotonic clock (step 1) — idempotent, first install wins.
        // The other ambient installs ride `install_env_services` below,
        // same as web/macOS.
        let platform = backend.borrow().platform_impl();
        // Also installs the wall clock: the shared native
        // `SystemWallClockSource` (OS zone database via `zone-offset`), the
        // same source every native backend gets — no iOS-specific one.
        runtime_shared::time::install_default_time_source(platform);

        // Ambient environment services (platform identity, color scheme, URL
        // opener, full-screen setter, AX announcer) -> the thread-locals
        // `platform()` / `open_url()` / `announce()` etc. read. MUST precede
        // the build: a component body may read `platform()` while
        // constructing. See `runtime_vocabulary::backend`.
        runtime_vocabulary::backend::install_env_services(&backend);
        // App situation (focus / visibility / reduce motion / primary
        // pointer): reported now, before the build, so `app_focused()` etc.
        // seed with real values; live changes flush like any other platform
        // event. See `imp/app_state.rs`.
        backend.borrow_mut().install_app_state_observers(Rc::new(schedule_flush));
        // `user_activity()` source: a passive recognizer on every app window
        // plus text-change observation. See `imp/activity.rs`.
        crate::imp::activity::install(unsafe { objc2_foundation::MainThreadMarker::new_unchecked() });
        let mut registry: Registry<IosBackend> = Registry::new();
        runtime_vocabulary::register_builtins_with::<_, S>(&mut registry);
        register(&mut registry);
        let registry = Rc::new(registry);

        // Display scale before the build, so the world viewport ctx seeds
        // with it (image `srcset` picks read it): the main screen's, until
        // the root view's first `layoutSubviews` reports its own.
        forward_display_scale(crate::imp::main_screen_scale());
        let world = World::new();
        let (vp_sig, scale_sig, realized) = world.enter(|| {
            let element = build();
            let realized = realize(&backend, &registry, element);
            // Capture the per-world viewport ctx AFTER the build,
            // never before: the ctx's bucket memo pins the breakpoint
            // TABLE at creation and apps `install_breakpoints` inside
            // their root component (see the viewport-source section
            // and backend-web's identical ordering comment).
            let vp = runtime_vocabulary::viewport::viewport_ctx();
            (vp.size_signal(), vp.scale_signal(), realized)
        });

        // Pre-`finish` buffered drain (step 3) — deferred chrome and
        // any build-time `schedule_flush` land before the first
        // layout. Must run with NO backend borrow held (drained tasks
        // re-borrow the backend).
        runtime_shared::scheduling::drain_buffered_microtasks();

        // Single-root contract: `finish`
        // parents the root view into the host root and runs the first
        // layout pass.
        let mut roots = realized.collect_nodes();
        let root = match roots.len() {
            1 => roots.pop().expect("len checked"),
            n => panic!(
                "backend_ios::newcore::start: the app root must contribute exactly one \
                 top-level node (got {n}) — wrap fragment/multi-root trees in a view"
            ),
        };
        IosBackend::finish_impl(&mut *backend.borrow_mut(), root);

        // Commit anything staged during mount before the first paint.
        world.flush();

        // Install the flush driver: schedule_flush becomes reachable
        // from (a) the author-callback wrappers in the caps impls below
        // and (b) the apple-core scheduler/executor post-dispatch hook.
        backend_apple_core::dispatch_hook::install_dispatch_hook(schedule_flush);
        // (c) SDKs whose native callbacks this backend never sees (a menu
        // item, a toolbar button), through `runtime_shared::host::request_flush`.
        runtime_shared::backend::install_flush_request(Some(schedule_flush));
        set_flush_world(Some(world.clone()));
        // Live viewport source: `LayoutObserverView::layoutSubviews`
        // (the UIKit resize/rotation seam) now reaches the world's ctx
        // through `forward_viewport`. Its first post-mount measurement
        // pushes the REAL bounds — the ctx seeded from the pre-build
        // TLS value, which is 0×0 on a cold boot because UIKit lays
        // out after `run_in_view` returns. See the viewport-source
        // section (host-compilable half).
        set_viewport_sink(Some(vp_sig));
        set_scale_sink(Some(scale_sig));
        // Point the Robot bridge at the registry this boot actually fills.
        #[cfg(feature = "robot")]
        install_robot_env();
        // The live `screenshot` verb, answered by this backend's real capture.
        // Without it local-mount native apps answered `unknown command:
        // screenshot` — only the dev-server sidecar registered one, so an
        // `idealyst dev --local` app could be driven but never seen.
        #[cfg(feature = "robot")]
        {
            let weak = std::rc::Rc::downgrade(&backend);
            runtime_shared::robot::screenshot::register_native_screenshot(move |done| match weak.upgrade() {
                Some(b) => caps::IntrospectionOps::capture_screenshot(&*b.borrow(), done),
                None => done(Err("the app has been torn down".into())),
            });
        }
        NewCoreApp {
            realized,
            _backend: backend,
            _registry: registry,
            world,
        }
    }

    /// Wire the Robot bridge to this backend's element registry.
    ///
    /// The bridge transport (`runtime_shared::robot::bridge`) and the
    /// element registry (`runtime_vocabulary::robot`) do not know about
    /// each other; the host joins them. Without this an iOS dev build
    /// connects, answers, and reports an EMPTY tree — reachable and
    /// blind. `backend_linux::newcore::install_robot_env` is the
    /// reference, and its own comment names the same symptom.
    ///
    /// Two halves:
    /// - `install_driver_env` gives the registry a way to run a query
    ///   inside the mounted world (identity lookups read signals) and to
    ///   settle staged writes afterwards, so a `tap` is observable by the
    ///   next query rather than a frame later.
    /// - `install_verb_router` forwards a bridge verb to the vocabulary's
    ///   command table, passing `None` for commands it does not own so
    ///   the transport's own verbs still resolve.
    /// - `install_async_verb_router` takes the actions that wait until the
    ///   app has settled (`route_settling`), which answer later.
    #[cfg(feature = "robot")]
    fn install_robot_env() {
        runtime_vocabulary::robot::install_driver_env(
            |f| match crate::newcore::mounted_world() {
                Some(world) => world.enter(|| f()),
                // Pre-boot / post-stop there is no world; run plainly so a
                // query still resolves static labels instead of panicking.
                None => f(),
            },
            || {
                if let Some(world) = crate::newcore::mounted_world() {
                    // Re-entrant flush would panic; the in-flight one will
                    // commit these writes anyway.
                    if !world.is_flushing() {
                        world.flush();
                    }
                }
            },
        );
        runtime_shared::robot::bridge::install_verb_router(|cmd, args| {
            match runtime_vocabulary::robot::bridge::invoke_command(cmd, args) {
                Err(e) if e.starts_with("unknown command:") => None,
                other => Some(other),
            }
        });
        // The actions that wait until the app has settled answer later.
        runtime_shared::robot::bridge::install_async_verb_router(|cmd, args, reply| {
            runtime_vocabulary::robot::bridge::route_settling(
                cmd,
                args,
                reply,
                runtime_shared::robot::bridge::CommandReply::send,
            )
        });
    }

    // =======================================================================
    // Host + capability-trait delegation (same shape as
    // backend-macos/src/newcore.rs + backend-web's dispatch-site
    // wrapping — keep in sync; the scene-parity goldens + the AllCaps
    // bound on register_builtins are the compile gates)
    // =======================================================================

    // -----------------------------------------------------------------------
    // Host — the structural seam
    // -----------------------------------------------------------------------

    impl Host for IosBackend {
        type Node = IosNode;

        fn insert(&mut self, parent: &mut Self::Node, child: Self::Node) {
            IosBackend::insert_impl(self, parent, child)
        }

        fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, index: usize) {
            IosBackend::insert_at_impl(self, parent, child, index)
        }

        fn remove_child(&mut self, parent: &Self::Node, child: &Self::Node) {
            IosBackend::remove_child_impl(self, parent, child)
        }

        fn clear_children(&mut self, node: &Self::Node) {
            IosBackend::clear_children_impl(self, node)
        }

        fn release_subtree(&mut self, node: &Self::Node) {
            IosBackend::release_subtree_impl(self, node)
        }

        fn create_anchor(&mut self) -> Self::Node {
            // A layout- and hit-transparent view over a `display:
            // contents` layout node — this backend's `display: contents`.
            // A plain view here is a flex item the author never wrote;
            // see `create_anchor_impl`.
            IosBackend::create_anchor_impl(self)
        }

        fn supports_splice(&self) -> bool {
            IosBackend::supports_child_splice_impl(self)
        }
    }

    // -----------------------------------------------------------------------
    // App environment + lifecycle
    // -----------------------------------------------------------------------

    impl caps::AppEnvOps for IosBackend {
        fn color_scheme(&self) -> ColorScheme {
            IosBackend::color_scheme_impl(self)
        }

        fn platform(&self) -> Platform {
            IosBackend::platform_impl(self)
        }

        fn url_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
            IosBackend::url_opener_impl(self)
        }

        fn fullscreen_setter(&self) -> Option<Rc<dyn Fn(bool)>> {
            IosBackend::fullscreen_setter_impl(self)
        }

        fn set_keyboard_sink(&mut self, sink: Option<primitives::key::KeyboardSink>) {
            // Dispatch-site glue: the sink runs author listeners
            // (hardware-keyboard presses on iPad, simulator keyboards, and
            // the releases synthesized on focus loss).
            let sink = sink.map(flushing_keyboard_sink);
            IosBackend::set_keyboard_sink_impl(self, sink)
        }

        fn set_pointer_sink(&mut self, sink: Option<runtime_shared::pointer_input::PointerSink>) {
            // Same dispatch-site glue as the keyboard sink (imp/pointer.rs:
            // GCMouse handlers, hover/scroll recognizers, lock observer).
            let sink = sink.map(flushing_pointer_sink);
            IosBackend::set_pointer_sink_impl(self, sink)
        }

        fn set_pointer_lock(&mut self, locked: bool) {
            IosBackend::set_pointer_lock_impl(self, locked)
        }

        fn set_cursor_hidden(&mut self, hidden: bool) {
            IosBackend::set_cursor_hidden_impl(self, hidden)
        }
    }

    impl caps::LifecycleOps for IosBackend {
        fn finish(&mut self, root: Self::Node) {
            IosBackend::finish_impl(self, root)
        }

        fn run_layout(&mut self) {
            IosBackend::run_layout_impl(self)
        }

        fn schedule_layout_pass() {
            IosBackend::schedule_layout_pass_impl()
        }

        /// Layout runs in a queued pass (`imp::drain_queued_layout_pass`),
        /// which drains this after applying its frames.
        fn after_next_layout_pass(f: Box<dyn FnOnce()>) {
            runtime_shared::after_layout::queue(f);
        }
    }

    // -----------------------------------------------------------------------
    // View + input + pressable
    // -----------------------------------------------------------------------

    impl caps::ViewOps for IosBackend {
        fn create_view(&mut self, a11y: &AccessibilityProps) -> Self::Node {
            IosBackend::create_view_impl(self, a11y)
        }

        fn make_view_handle(&self, node: &Self::Node) -> runtime_shared::ViewHandle {
            IosBackend::make_view_handle_impl(self, node)
        }
    }

    impl caps::InputOps for IosBackend {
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
            IosBackend::install_touch_handler_impl(self, node, handler)
        }

        fn claim_touch(&mut self, node: &Self::Node, touch_id: TouchId) {
            IosBackend::claim_touch_impl(self, node, touch_id)
        }

        fn mark_keeps_keyboard(&mut self, node: &Self::Node) {
            IosBackend::mark_keeps_keyboard_impl(self, node)
        }

        fn mark_preserves_focus(&mut self, node: &Self::Node) {
            IosBackend::mark_preserves_focus_impl(self, node)
        }

        fn install_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
            IosBackend::install_focus_handler_impl(self, node, flushing1(handler))
        }

        fn set_preserves_focus(&mut self, node: &Self::Node, preserve: bool) {
            IosBackend::set_preserves_focus_impl(self, node, preserve)
        }

        fn set_focusable(&mut self, node: &Self::Node, focusable: bool) {
            if let Some(view) = crate::imp::touch::IdealystTouchView::of_node(node) {
                crate::imp::focus_view::set_focusable(view, focusable);
            }
        }

        fn install_key_handlers(
            &mut self,
            node: &Self::Node,
            down: Option<primitives::key::KeyDownHandler>,
            up: Option<runtime_shared::KeyUpHandler>,
        ) {
            if let Some(view) = crate::imp::touch::IdealystTouchView::of_node(node) {
                crate::imp::focus_view::set_key_handlers(view, down.map(flushing_key), up.map(flushing_key));
            }
        }

        fn install_text_handler(&mut self, node: &Self::Node, handler: runtime_shared::TextHandler) {
            if let Some(view) = crate::imp::touch::IdealystTouchView::of_node(node) {
                let handler: runtime_shared::TextHandler = Rc::new(move |ev: &runtime_shared::TextEvent| {
                    handler(ev);
                    schedule_flush();
                });
                crate::imp::focus_view::set_text_handler(view, handler);
            }
        }

        fn install_own_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
            if let Some(view) = crate::imp::touch::IdealystTouchView::of_node(node) {
                crate::imp::focus_view::set_own_focus_handler(view, flushing1(handler));
            }
        }
    }

    impl caps::PressableOps for IosBackend {
        fn create_pressable(
            &mut self,
            on_click: Rc<dyn Fn()>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            IosBackend::create_pressable_impl(self, flushing0(on_click), a11y)
        }

        fn create_pressable_on_down(
            &mut self,
            on_press: Rc<dyn Fn()>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            IosBackend::create_pressable_on_down_impl(self, flushing0(on_press), a11y)
        }

        fn set_pressable_activation(
            &mut self,
            node: &Self::Node,
            on_press: Rc<dyn Fn()>,
            activation: runtime_shared::PressActivation,
        ) {
            IosBackend::set_pressable_activation_impl(self, node, flushing0(on_press), activation)
        }

        fn make_pressable_handle(&self, node: &Self::Node) -> runtime_shared::PressableHandle {
            IosBackend::make_pressable_handle_impl(self, node)
        }
    }

    // -----------------------------------------------------------------------
    // Text + button
    // -----------------------------------------------------------------------

    impl caps::TextOps for IosBackend {
        fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
            // The font a `text` with this family, weight, style and size gets.
            let font = backend_ios_core::font::styled_uifont(
                &self.font_registry,
                Some(&spec.family),
                spec.weight,
                spec.style,
                f64::from(spec.size),
            );
            Some(backend_apple_core::font::font_metrics_of(&font))
        }

        fn create_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
            IosBackend::create_text_impl(self, content, a11y, false)
        }

        // A read-only UITextView laid out as the label (`IosNode::SelectableText`).
        fn create_selectable_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
            IosBackend::create_text_impl(self, content, a11y, true)
        }

        fn create_selectable_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
            IosBackend::create_styled_text_impl(self, runs, a11y, true)
        }

        fn create_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
            IosBackend::create_styled_text_impl(self, runs, a11y, false)
        }

        // A live `selectable` is always built on the text view, which can
        // turn selection off.
        fn create_switchable_text(&mut self, content: &str, selectable: bool, a11y: &AccessibilityProps) -> Self::Node {
            let node = IosBackend::create_text_impl(self, content, a11y, true);
            IosBackend::set_text_selectable_impl(self, &node, selectable);
            node
        }

        fn create_switchable_styled_text(&mut self, runs: &[TextRun], selectable: bool, a11y: &AccessibilityProps) -> Self::Node {
            let node = IosBackend::create_styled_text_impl(self, runs, a11y, true);
            IosBackend::set_text_selectable_impl(self, &node, selectable);
            node
        }

        fn set_text_selectable(&mut self, node: &Self::Node, selectable: bool) {
            IosBackend::set_text_selectable_impl(self, node, selectable)
        }

        fn update_styled_text(&mut self, node: &Self::Node, runs: &[TextRun]) {
            IosBackend::update_styled_text_impl(self, node, runs)
        }

        fn set_text_link_handler(&mut self, node: &Self::Node, on_activate: Rc<dyn Fn(&str)>) {
            IosBackend::set_text_link_handler_impl(self, node, on_activate)
        }

        fn update_text(&mut self, node: &Self::Node, content: &str) {
            IosBackend::update_text_impl(self, node, content)
        }

        fn make_text_handle(&self, node: &Self::Node) -> runtime_shared::TextHandle {
            IosBackend::make_text_handle_impl(self, node)
        }
    }

    impl caps::ButtonOps for IosBackend {
        fn create_button(
            &mut self,
            label: &str,
            on_click: &Action,
            leading_icon: Option<&primitives::icon::IconData>,
            trailing_icon: Option<&primitives::icon::IconData>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue: wrap the Action's runtime evaluator;
            // the serialization metadata passes through untouched.
            let on_click = Action {
                method: on_click.method,
                inputs: on_click.inputs.clone(),
                initial: on_click.initial.clone(),
                output: on_click.output,
                fire: flushing0(on_click.fire.clone()),
            };
            IosBackend::create_button_impl(
                self,
                label,
                &on_click,
                leading_icon,
                trailing_icon,
                a11y,
            )
        }

        fn update_button_label(&mut self, node: &Self::Node, label: &str) {
            IosBackend::update_button_label_impl(self, node, label)
        }

        fn update_button_icons(
            &mut self,
            node: &Self::Node,
            leading_icon: Option<&primitives::icon::IconData>,
            trailing_icon: Option<&primitives::icon::IconData>,
        ) {
            IosBackend::update_button_icons_impl(self, node, leading_icon, trailing_icon)
        }

        fn make_button_handle(&self, node: &Self::Node) -> runtime_shared::ButtonHandle {
            IosBackend::make_button_handle_impl(self, node)
        }
    }

    // -----------------------------------------------------------------------
    // Image + icon + link
    // -----------------------------------------------------------------------

    impl caps::ImageOps for IosBackend {
        fn create_image(
            &mut self,
            src: &str,
            alt: Option<&str>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            IosBackend::create_image_impl(self, src, alt, a11y)
        }

        fn update_image_src(&mut self, node: &Self::Node, src: &str) {
            IosBackend::update_image_src_impl(self, node, src)
        }

        /// The author's intrinsic size lays the image out before it decodes
        /// (`LayoutTree::set_image_size_hint`); the other hints are web-only.
        fn update_image_hints(&mut self, node: &Self::Node, hints: &runtime_shared::ImageHints) {
            if let IosNode::View(view) = node {
                let layout = self.layout_for_view(view);
                self.layout.set_image_size_hint(layout, hints.size.map(|s| (s.width, s.height)));
            }
        }

        fn install_image_load_handler(&mut self, node: &Self::Node, handler: ImageLoadHandler) {
            // Dispatch-site glue: async image completion runs author
            // code (the IdealystImageView observer path).
            let handler: ImageLoadHandler = {
                let f = handler;
                Rc::new(move |ev| {
                    f(ev);
                    schedule_flush();
                })
            };
            IosBackend::install_image_load_handler_impl(self, node, handler)
        }

        fn install_image_error_handler(&mut self, node: &Self::Node, handler: ImageErrorHandler) {
            IosBackend::install_image_error_handler_impl(self, node, flushing0(handler))
        }
    }

    impl caps::IconOps for IosBackend {
        fn create_icon(
            &mut self,
            data: &primitives::icon::IconData,
            color: Option<&Color>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            IosBackend::create_icon_impl(self, data, color, a11y)
        }

        fn update_icon_color(&mut self, node: &Self::Node, color: &Color) {
            IosBackend::update_icon_color_impl(self, node, color)
        }

        fn update_icon_data(&mut self, node: &Self::Node, data: &primitives::icon::IconData) {
            crate::imp::icon::update_icon_data(node, data)
        }

        fn update_icon_stroke(&mut self, node: &Self::Node, progress: f32) {
            IosBackend::update_icon_stroke_impl(self, node, progress)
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
            IosBackend::animate_icon_stroke_impl(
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

        fn make_icon_handle(&self, node: &Self::Node) -> primitives::icon::IconHandle {
            IosBackend::make_icon_handle_impl(self, node)
        }
    }

    impl caps::LinkOps for IosBackend {
        fn create_link(
            &mut self,
            config: primitives::link::LinkConfig,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue: link activation dispatches navigation
            // (stages nav-queue tick signals).
            let mut config = config;
            config.on_activate = flushing0(config.on_activate.clone());
            IosBackend::create_link_impl(self, config, a11y)
        }

        // iOS has no tabs: a link opens the same way either way.
        fn update_link_new_tab(&mut self, _node: &Self::Node, _new_tab: bool) {}
    }

    // -----------------------------------------------------------------------
    // Form widgets
    // -----------------------------------------------------------------------

    impl caps::TextInputOps for IosBackend {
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
            IosBackend::create_text_input_impl(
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
            IosBackend::update_text_input_value_impl(self, node, value)
        }

        fn update_text_input_secure(&mut self, node: &Self::Node, secure: bool) {
            IosBackend::update_text_input_secure_impl(self, node, secure)
        }

        /// The field's become/resignFirstResponder fire it (`text_inset`).
        /// Without it a field's `on_focus` never ran on iOS and the robot
        /// saw no field focused, so a window-level key (Backspace after
        /// typing) found no field to edit.
        fn set_text_input_focus_handler(&mut self, node: &Self::Node, handler: Rc<dyn Fn(bool)>) {
            crate::imp::text_inset::set_text_field_focus_handler(node.as_view(), flushing1(handler))
        }

        fn set_text_input_paste_handler(&mut self, node: &Self::Node, handler: runtime_shared::PasteHandler) {
            let handler: runtime_shared::PasteHandler = Rc::new(move |e| {
                handler(e);
                schedule_flush();
            });
            crate::imp::text_inset::set_paste_handler(node.as_view(), handler)
        }

        fn update_text_input_keyboard(
            &mut self,
            node: &Self::Node,
            keyboard: primitives::text_input::KeyboardKind,
        ) {
            IosBackend::update_text_input_keyboard_impl(self, node, keyboard)
        }

        fn update_text_input_return_key(&mut self, node: &Self::Node, key: primitives::text_input::ReturnKey) {
            IosBackend::update_text_input_return_key_impl(self, node, key)
        }

        fn update_text_input_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
            IosBackend::update_text_input_placeholder_impl(self, node, placeholder)
        }

        fn update_text_input_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
            IosBackend::update_text_input_placeholder_color_impl(self, node, color)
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
            IosBackend::create_text_area_impl(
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

        fn update_text_area_value(&mut self, node: &Self::Node, value: &str) {
            IosBackend::update_text_area_value_impl(self, node, value)
        }

        fn set_text_area_selection_listener(&mut self, node: &Self::Node, listener: Rc<dyn Fn(usize, usize)>) {
            if let crate::imp::IosNode::TextView(view) = node {
                if let Some(delegate) = crate::imp::callbacks::TextKeyDelegate::of_text_view(view) {
                    let listener = flushing2(listener);
                    *objc2::DeclaredClass::ivars(&*delegate).selection.borrow_mut() = Some(listener);
                }
            }
        }

        fn update_text_area_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
            IosBackend::update_text_area_placeholder_color_impl(self, node, color)
        }

        fn make_text_input_handle(
            &self,
            node: &Self::Node,
        ) -> primitives::text_input::TextInputHandle {
            IosBackend::make_text_input_handle_impl(self, node)
        }

        fn update_text_area_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
            IosBackend::update_text_area_placeholder_impl(self, node, placeholder)
        }

        fn update_text_area_layout(
            &mut self,
            node: &Self::Node,
            wrap: bool,
            min_rows: Option<u32>,
            max_rows: Option<u32>,
        ) {
            IosBackend::update_text_area_layout_impl(self, node, wrap, min_rows, max_rows)
        }

        fn make_text_area_handle(&self, node: &Self::Node) -> primitives::text_area::TextAreaHandle {
            IosBackend::make_text_area_handle_impl(self, node)
        }
    }

    impl caps::ToggleOps for IosBackend {
        fn create_toggle(
            &mut self,
            initial_value: bool,
            on_change: Rc<dyn Fn(bool)>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            IosBackend::create_toggle_impl(self, initial_value, flushing1(on_change), a11y)
        }

        fn update_toggle_value(&mut self, node: &Self::Node, value: bool) {
            IosBackend::update_toggle_value_impl(self, node, value)
        }
    }

    impl caps::SliderOps for IosBackend {
        fn create_slider(
            &mut self,
            initial_value: f32,
            min: f32,
            max: f32,
            step: Option<f32>,
            on_change: Rc<dyn Fn(f32)>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            IosBackend::create_slider_impl(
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
            IosBackend::update_slider_value_impl(self, node, value)
        }

        fn update_slider_range(&mut self, node: &Self::Node, min: f32, max: f32, _step: Option<f32>) {
            IosBackend::update_slider_range_impl(self, node, min, max)
        }
    }

    impl caps::ActivityIndicatorOps for IosBackend {
        fn create_activity_indicator(
            &mut self,
            size: primitives::activity_indicator::ActivityIndicatorSize,
            color: Option<&Color>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            IosBackend::create_activity_indicator_impl(self, size, color, a11y)
        }

        fn update_activity_indicator_size(
            &mut self,
            node: &Self::Node,
            size: primitives::activity_indicator::ActivityIndicatorSize,
        ) {
            IosBackend::update_activity_indicator_size_impl(self, node, size)
        }

        fn update_activity_indicator_color(&mut self, node: &Self::Node, color: Option<&Color>) {
            IosBackend::update_activity_indicator_color_impl(self, node, color)
        }
    }

    // -----------------------------------------------------------------------
    // Scroll + safe area + virtualizer
    // -----------------------------------------------------------------------

    impl caps::ScrollOps for IosBackend {
        fn create_scroll_view(
            &mut self,
            axis: runtime_shared::ScrollAxis,
            on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue: on_scroll fires per scroll delegate
            // callback; the flush microtask is deduped so a burst costs
            // one commit. (The iOS on_scroll delivery is already
            // microtask-deferred — see the apple on_scroll async
            // note — so the wrapper adds a flush after that deferred
            // author call, same ordering as every other callback.)
            let on_scroll = on_scroll.map(|f| -> Rc<dyn Fn(f32, f32)> {
                Rc::new(move |x, y| {
                    f(x, y);
                    schedule_flush();
                })
            });
            IosBackend::create_scroll_view_impl(self, axis, on_scroll, a11y)
        }

        fn observe_scroll_end(
            &mut self,
            node: &Self::Node,
            horizontal: bool,
            threshold: f32,
            on_end: Rc<dyn Fn()>,
        ) {
            // Same flush the other author callbacks get: the arrival
            // handler loads a page, and its writes have to reach a
            // commit.
            let on_end: Rc<dyn Fn()> = Rc::new(move || {
                on_end();
                schedule_flush();
            });
            IosBackend::observe_scroll_end_impl(self, node, horizontal, threshold, on_end)
        }

        fn update_scroll_end_threshold(&mut self, node: &Self::Node, px: f32) {
            IosBackend::update_scroll_end_threshold_impl(self, node, px)
        }

        fn node_scroll(&self, node: &Self::Node) -> (f32, f32) {
            IosBackend::node_scroll_impl(self, node)
        }

        fn set_node_scroll(&mut self, node: &Self::Node, x: f32, y: f32) {
            IosBackend::set_node_scroll_impl(self, node, x, y)
        }

        fn make_scroll_view_handle(
            &self,
            node: &Self::Node,
        ) -> primitives::scroll_view::ScrollViewHandle {
            IosBackend::make_scroll_view_handle_impl(self, node)
        }

        fn apply_scroll_view_bounces(&mut self, node: &Self::Node, bounces: bool) {
            IosBackend::apply_scroll_view_bounces_impl(self, node, bounces)
        }

        fn apply_scroll_view_always_bounce(&mut self, node: &Self::Node, always: bool) {
            IosBackend::apply_scroll_view_always_bounce_impl(self, node, always)
        }

        fn apply_virtualizer_safe_area_inset(
            &mut self,
            node: &Self::Node,
            sides: runtime_shared::SafeAreaSides,
        ) {
            IosBackend::apply_virtualizer_safe_area_inset_impl(self, node, sides)
        }
    }

    impl caps::SafeAreaOps for IosBackend {
        fn apply_safe_area_padding(&mut self, node: &Self::Node, sides: SafeAreaSides) {
            IosBackend::apply_safe_area_padding_impl(self, node, sides)
        }

        fn apply_scroll_view_safe_area_inset(&mut self, node: &Self::Node, sides: SafeAreaSides) {
            IosBackend::apply_scroll_view_safe_area_inset_impl(self, node, sides)
        }

        fn mark_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
            IosBackend::mark_keyboard_avoiding_impl(self, node, avoid)
        }

        fn update_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
            IosBackend::update_keyboard_avoiding_impl(self, node, avoid)
        }
    }

    impl caps::GridOps for IosBackend {
        fn create_virtual_grid(
            &mut self,
            callbacks: primitives::virtual_grid::GridCallbacks<Self::Node>,
            overscan: runtime_shared::primitives::virtual_grid::GridOverscan,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue, the same shape as
            // `create_virtualizer` below and as macOS's own `GridOps`:
            // mount/release run author render closures and scope
            // cleanups (which may stage writes) from the backend's own
            // scroll handling, so each is followed by a flush.
            // col/row counts, sizes and `cell_key` are pure reads and
            // stay unwrapped.
            //
            // mount/release additionally run WORLD-ENTERED
            // (`enter_mounted_world`): `mount_cell` realizes the cell —
            // creation-side work (`theme_ctx` → `inject::<ThemeCtx>`)
            // that aborts outside `World::enter`, which is the
            // flat_list-renders-zero-rows bug in its two-axis form;
            // `release_cell` drops the cell scope, whose cleanups need
            // the same ambient guarantee.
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
                        let mounted = super::enter_mounted_world(|| f(c, r));
                        schedule_flush();
                        mounted
                    })
                },
                release_cell: {
                    let f = release_cell;
                    Rc::new(move |scope_id| {
                        super::enter_mounted_world(|| f(scope_id));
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
            IosBackend::create_virtual_grid_impl(self, callbacks, overscan, a11y)
        }

        fn set_virtual_grid_frozen(
            &mut self,
            node: &Self::Node,
            frozen: primitives::virtual_grid::FrozenPanes,
        ) {
            IosBackend::set_virtual_grid_frozen_impl(self, node, frozen)
        }

        fn set_virtual_grid_recycling(
            &mut self,
            node: &Self::Node,
            recycling: primitives::virtual_grid::GridRecycling,
        ) {
            // A rebind writes a signal (mounted world ambient). Not flushed
            // here: the grid rebinds a batch and flushes once.
            let f = recycling.rebind_cell;
            let recycling = primitives::virtual_grid::GridRecycling {
                reuse_class: recycling.reuse_class,
                rebind_cell: Rc::new(move |scope, c, r| crate::newcore::enter_mounted_world(|| f(scope, c, r))),
            };
            crate::imp::virtual_grid::set_recycling(self, node, recycling)
        }

        fn virtual_grid_data_changed(&mut self, node: &Self::Node) {
            IosBackend::virtual_grid_data_changed_impl(self, node)
        }

        fn release_virtual_grid(&mut self, node: &Self::Node) {
            IosBackend::release_virtual_grid_impl(self, node)
        }

        fn make_virtual_grid_handle(
            &self,
            node: &Self::Node,
        ) -> primitives::virtual_grid::VirtualGridHandle {
            IosBackend::make_virtual_grid_handle_impl(self, node)
        }
    }

    impl caps::VirtualizerOps for IosBackend {
        fn create_virtualizer(
            &mut self,
            callbacks: VirtualizerCallbacks<Self::Node>,
            overscan: f32,
            layout: primitives::virtualizer::VirtualLayout,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue: mount/release run author render
            // closures and scope cleanups (which may stage writes) from
            // the backend's own scroll handling; measured-size reports
            // feed the handler's layout cache. item_count/item_key/
            // item_size are pure reads and stay unwrapped.
            //
            // mount/release additionally run WORLD-ENTERED
            // (`enter_mounted_world`): `mount_item` realizes the row —
            // creation-side work (`theme_ctx` → `inject::<ThemeCtx>`)
            // that aborts outside `World::enter` (the
            // flat_list-renders-zero-rows bug); `release_item` drops the
            // row scope, whose cleanups get the same ambient world.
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
                        let mounted = super::enter_mounted_world(|| f(i));
                        schedule_flush();
                        mounted
                    })
                },
                release_item: {
                    let f = release_item;
                    Rc::new(move |scope_id| {
                        super::enter_mounted_world(|| f(scope_id));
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
            IosBackend::create_virtualizer_impl(self, callbacks, overscan, layout, a11y)
        }

        fn update_virtualizer_layout(
            &mut self,
            node: &Self::Node,
            _overscan: f32,
            layout: primitives::virtualizer::VirtualLayout,
        ) {
            IosBackend::update_virtualizer_layout_impl(self, node, layout)
        }

        fn update_virtualizer_start_threshold(&mut self, node: &Self::Node, px: f32) {
            IosBackend::update_virtualizer_start_threshold_impl(self, node, px)
        }

        fn virtualizer_data_changed(&mut self, node: &Self::Node) {
            IosBackend::virtualizer_data_changed_impl(self, node)
        }

        fn configure_virtualizer_anchor(
            &mut self,
            node: &Self::Node,
            mut anchor: primitives::virtualizer_anchor::VirtualizerAnchor,
        ) {
            // Dispatch-site glue, as for `on_scroll`: the observers run
            // author code that stages writes.
            anchor.on_start_reached = anchor.on_start_reached.map(|f| -> Rc<dyn Fn()> {
                Rc::new(move || {
                    f();
                    schedule_flush();
                })
            });
            anchor.on_at_end = anchor.on_at_end.map(|f| -> Rc<dyn Fn(bool)> {
                Rc::new(move |v| {
                    f(v);
                    schedule_flush();
                })
            });
            IosBackend::configure_virtualizer_anchor_impl(self, node, anchor)
        }

        fn set_virtualizer_content_inset(
            &mut self,
            node: &Self::Node,
            inset: primitives::virtualizer::ContentInset,
        ) {
            IosBackend::set_virtualizer_content_inset_impl(self, node, inset)
        }

        fn release_virtualizer(&mut self, node: &Self::Node) {
            IosBackend::release_virtualizer_impl(self, node)
        }

        fn make_virtualizer_handle(
            &self,
            node: &Self::Node,
        ) -> primitives::virtualizer::VirtualizerHandle {
            IosBackend::make_virtualizer_handle_impl(self, node)
        }
    }

    // -----------------------------------------------------------------------
    // Graphics + portal + presence + navigator
    // -----------------------------------------------------------------------

    impl caps::GraphicsOps for IosBackend {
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
            IosBackend::create_graphics_impl(self, on_ready, on_resize, on_lost, a11y)
        }
    }

    impl caps::PortalOps for IosBackend {
        fn create_portal(
            &mut self,
            target: primitives::portal::PortalTarget,
            on_dismiss: Option<Rc<dyn Fn()>>,
            trap_focus: bool,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue: backdrop tap dismissal runs the
            // author's on_dismiss.
            let on_dismiss = on_dismiss.map(flushing0);
            IosBackend::create_portal_impl(self, target, on_dismiss, trap_focus, a11y)
        }

        fn update_portal_target(&mut self, node: &Self::Node, target: primitives::portal::PortalTarget) {
            IosBackend::update_portal_target_impl(self, node, target)
        }

        fn update_portal_trap_focus(&mut self, node: &Self::Node, trap: bool) {
            IosBackend::update_portal_trap_focus_impl(self, node, trap)
        }

        fn release_portal(&mut self, node: &Self::Node) {
            IosBackend::release_portal_impl(self, node)
        }

        fn set_portal_hidden(&mut self, node: &Self::Node, hidden: bool) {
            IosBackend::set_portal_hidden_impl(self, node, hidden)
        }

        fn portal_focus_release(&self, node: &Self::Node) -> Option<Box<dyn FnOnce()>> {
            Some(IosBackend::portal_focus_release_impl(self, node))
        }

        fn save_focus(&self) -> Option<Box<dyn std::any::Any>> {
            IosBackend::save_focus_impl(self)
        }

        fn restore_focus(&self, saved: Box<dyn std::any::Any>) -> bool {
            IosBackend::restore_focus_impl(self, saved)
        }
    }

    impl caps::PresenceOps for IosBackend {

        fn apply_presence(
            &mut self,
            node: &Self::Node,
            state: primitives::presence::PresenceState,
            transition: Option<(u32, Easing)>,
        ) {
            IosBackend::apply_presence_impl(self, node, state, transition)
        }
    }

    impl caps::NavigatorOps for IosBackend {
    // Every method of this capability is the caps trait's default: the
    // vocabulary's navigator handler mounts navigators over
    // `ViewOps`/`LifecycleOps` and folds screen chrome itself, so it never
    // calls them. Native push / header chrome on this backend must come
    // in through the scene registry, not through this cap.
}

    // -----------------------------------------------------------------------
    // External + document
    // -----------------------------------------------------------------------

    impl caps::ExternalOps for IosBackend {
        fn create_external(
            &mut self,
            type_id: TypeId,
            type_name: &'static str,
            payload: &Rc<dyn Any>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            IosBackend::create_external_impl(self, type_id, type_name, payload, a11y)
        }

        fn release_external(&mut self, node: &Self::Node) {
            IosBackend::release_external_impl(self, node)
        }
    }

    impl caps::DocumentOps for IosBackend {
    }

    // -----------------------------------------------------------------------
    // Style + assets
    // -----------------------------------------------------------------------

    impl caps::StyleOps for IosBackend {
        fn apply_style(&mut self, node: &Self::Node, style: &Rc<StyleRules>) {
            IosBackend::apply_style_impl(self, node, style)
        }

        fn attach_states(&mut self, node: &Self::Node, setter: Rc<dyn Fn(StateBits, bool)>) {
            // Dispatch-site glue: hover/press/focus state flips can
            // stage writes when the style path routes states through
            // signals — on native this IS the live state path (no CSS
            // pseudo-classes), so the wrapper matters here, unlike web.
            let setter: Rc<dyn Fn(StateBits, bool)> = {
                let f = setter;
                Rc::new(move |bits, on| {
                    f(bits, on);
                    schedule_flush();
                })
            };
            IosBackend::attach_states_impl(self, node, setter)
        }

        fn set_disabled(&mut self, node: &Self::Node, disabled: bool) {
            IosBackend::set_disabled_impl(self, node, disabled)
        }

        /// UIKit's default label size: what an unstyled label draws at, and
        /// the size the OS text size scales it from.
        fn unstyled_font_size(&self) -> f32 {
            backend_apple_core::text_scale_policy::UNSTYLED_LABEL_SIZE
        }

        /// A `UIButtonTypeSystem` title's own size, which an unstyled
        /// `button` keeps (`style_reset::restore_natural_font`).
        fn unstyled_button_font_size(&self) -> f32 {
            backend_apple_core::text_scale_policy::UNSTYLED_BUTTON_TITLE_SIZE
        }
    }

    impl caps::AssetOps for IosBackend {
        fn register_asset(&mut self, id: AssetId, kind: AssetTag, source: &AssetSource) {
            IosBackend::register_asset_impl(self, id, kind, source)
        }

        fn unregister_asset(&mut self, id: AssetId, kind: AssetTag) {
            IosBackend::unregister_asset_impl(self, id, kind)
        }

        fn register_typeface(
            &mut self,
            id: TypefaceId,
            family_name: &str,
            faces: &[TypefaceFace],
            fallback: SystemFallback,
        ) {
            IosBackend::register_typeface_impl(self, id, family_name, faces, fallback)
        }

        fn unregister_typeface(&mut self, id: TypefaceId) {
            IosBackend::unregister_typeface_impl(self, id)
        }
    }

    // -----------------------------------------------------------------------
    // A11y + animation + introspection
    // -----------------------------------------------------------------------

    impl caps::A11yOps for IosBackend {
        fn update_accessibility(
            &mut self,
            node: &Self::Node,
            a11y: &AccessibilityProps,
            inferred_role: Option<Role>,
        ) {
            IosBackend::update_accessibility_impl(self, node, a11y, inferred_role)
        }

        fn announce_for_accessibility(&mut self, msg: &str, priority: LiveRegionPriority) {
            IosBackend::announce_for_accessibility_impl(self, msg, priority)
        }
    }

    impl caps::AnimationOps for IosBackend {
        fn set_animated_f32(&mut self, node: &Self::Node, prop: AnimProp, value: f32) {
            IosBackend::set_animated_f32_impl(self, node, prop, value)
        }

        fn set_animated_color(&mut self, node: &Self::Node, prop: AnimProp, value: [f32; 4]) {
            IosBackend::set_animated_color_impl(self, node, prop, value)
        }
    }

    impl caps::IntrospectionOps for IosBackend {
        #[cfg(feature = "robot")]
        fn style_transition_active(&self, node: &Self::Node) -> bool {
            self.style_transition_active_impl(node)
        }

        fn frame(&self, node: &Self::Node) -> Option<ViewportRect> {
            IosBackend::frame_impl(self, node)
        }

        fn absolute_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
            IosBackend::absolute_frame_impl(self, node)
        }

        fn is_shown(&self, node: &Self::Node) -> Option<bool> {
            Some(IosBackend::is_shown_impl(self, node))
        }

        fn content_clip(&self, node: &Self::Node) -> Option<caps::ContentClip> {
            Some(crate::hit_reach_policy::uikit::content_clip(node.as_view()))
        }

        fn scroll_port(&self, node: &Self::Node, target: caps::ScrollTarget) -> Option<caps::ScrollPort> {
            crate::imp::scroll_port::scroll_port(node, target)
        }

        fn set_scroll_offset(
            &self,
            node: &Self::Node,
            target: caps::ScrollTarget,
            x: f32,
            y: f32,
        ) -> Option<caps::NativeInjection> {
            crate::imp::scroll_port::set_scroll_offset(node, target, x, y)
        }

        /// The field's `keyboardType`, read back.
        fn keyboard_kind(&self, node: &Self::Node) -> Option<runtime_shared::primitives::text_input::KeyboardKind> {
            match node {
                crate::imp::IosNode::TextField(field) => crate::imp::keyboard_kind::read(field),
                _ => None,
            }
        }

        /// `isFirstResponder`, read at query time.
        fn is_focused(&self, node: &Self::Node) -> Option<bool> {
            Some(unsafe { objc2::msg_send![node.as_view(), isFirstResponder] })
        }

        fn move_focus(&self, node: &Self::Node, forward: bool) -> Option<caps::NativeInjection> {
            Some(IosBackend::move_focus_impl(self, node, forward))
        }

        fn hit_contains(&self, node: &Self::Node, x: f32, y: f32) -> Option<bool> {
            IosBackend::hit_contains_impl(self, node, x, y)
        }

        fn set_orientation(&self, node: &Self::Node, orientation: caps::ScreenOrientation) -> Option<caps::NativeInjection> {
            crate::imp::orientation::set_orientation(node.as_view(), orientation)
        }

        fn supports_native_introspection(&self) -> bool {
            true
        }

        fn introspect_native(&self, node: &Self::Node) -> Option<NativeNode> {
            IosBackend::introspect_native_impl(self, node)
        }

        fn supports_screenshot(&self) -> bool {
            IosBackend::supports_screenshot_impl(self)
        }

        fn capture_screenshot(&self, done: Box<dyn FnOnce(Result<Screenshot, String>)>) {
            IosBackend::capture_screenshot_impl(self, done)
        }
    }

    // -----------------------------------------------------------------------
    // Batch + wire bindings
    // -----------------------------------------------------------------------

    impl caps::BatchOps for IosBackend {
    }

    impl caps::WireBindingOps for IosBackend {
    }
}

// ===========================================================================
// Host-runnable tests — flush-driver glue only. The Host/caps
// delegation and the boot path compile only for `target_os = "ios"`
// (UIKit objects), so they are exercised by the `--target
// aarch64-apple-ios-sim` build and by launching `newcore-ios-smoke` on
// the simulator (see that crate). The macOS newcore test module covers
// the same seam for AppKit.
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_world::{effect, signal};

    /// `schedule_flush` queues exactly one deduped microtask; during a
    /// mount-buffering window it buffers (instead of dispatching to the
    /// main queue, which no test run loop would ever drain) and commits
    /// synchronously inside `drain_buffered_microtasks` — the exact
    /// interplay the boot path relies on (module docs, step 3).
    #[test]
    fn schedule_flush_dedups_and_commits_on_buffered_drain() {
        // Idempotent global install (first wins); the buffering window
        // below keeps every microtask on THIS thread. (On a non-Apple
        // host the apple-core scheduler isn't compiled; this test runs
        // on macOS hosts, where it is — same posture as apple-core's
        // own scheduler tests.)
        backend_apple_core::scheduler::install_scheduler();
        backend_apple_core::scheduler::end_mount_buffering(); // clean slate
        backend_apple_core::scheduler::begin_mount_buffering();

        let world = World::new();
        set_flush_world(Some(world.clone()));

        let log: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(Vec::new()));
        let count = world.enter(|| {
            let count = signal(0i32);
            let log = log.clone();
            effect(move || log.borrow_mut().push(count.get()));
            count
        });
        assert_eq!(*log.borrow(), vec![0], "effect ran once at creation");

        // Stage twice, schedule twice: the second schedule_flush must
        // dedup (flag already set), and nothing commits until the drain.
        count.set(1);
        count.set(2);
        schedule_flush();
        assert!(FLUSH_QUEUED.with(|q| q.get()), "first call arms the flag");
        schedule_flush();
        assert_eq!(*log.borrow(), vec![0], "staged, not committed");

        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(
            *log.borrow(),
            vec![0, 2],
            "ONE flush committed the latest staged value"
        );
        assert!(
            !FLUSH_QUEUED.with(|q| q.get()),
            "drain disarms the dedup flag"
        );

        // The flag re-arms for the next write→flush cycle.
        count.set(3);
        schedule_flush();
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(*log.borrow(), vec![0, 2, 3]);

        set_flush_world(None);
        backend_apple_core::scheduler::end_mount_buffering();
    }

    /// `flush_now` with no mounted world is a no-op (the apple-core
    /// hook can fire before `start` finishes wiring on a cold boot),
    /// and a re-entrant flush is skipped via `world.is_flushing()`.
    #[test]
    fn flush_now_tolerates_no_world_and_reentry() {
        set_flush_world(None);
        flush_now(); // must not panic

        let world = World::new();
        set_flush_world(Some(world.clone()));
        let observed: Rc<Cell<bool>> = Rc::new(Cell::new(false));
        let (sig, obs) = world.enter(|| {
            let sig = signal(0i32);
            let obs = observed.clone();
            effect(move || {
                let v = sig.get();
                if v == 1 {
                    // Re-entrant flush attempt from inside a flush:
                    // world.is_flushing() short-circuits it.
                    flush_now();
                    obs.set(true);
                }
            });
            (sig, observed.clone())
        });
        sig.set(1);
        flush_now();
        assert!(obs.get(), "effect ran; re-entrant flush_now didn't recurse/panic");
        set_flush_world(None);
    }

    /// The apple-core post-dispatch hook wired to `schedule_flush` is
    /// THE driver for timer/frame/future-poll surfaces on iOS (no
    /// NSEvent monitor, no frame poll — module docs). Regression:
    /// installing the hook and firing it after a staged write must
    /// commit the write on the next microtask drain, and clearing the
    /// hook must sever the path (a torn-down app's timers can't flush
    /// a dead world).
    #[test]
    fn dispatch_hook_route_commits_staged_writes() {
        backend_apple_core::scheduler::install_scheduler();
        backend_apple_core::scheduler::end_mount_buffering(); // clean slate
        backend_apple_core::scheduler::begin_mount_buffering();

        let world = World::new();
        set_flush_world(Some(world.clone()));
        // What `start` does (step 6) — the glue under test.
        backend_apple_core::dispatch_hook::install_dispatch_hook(schedule_flush);

        let log: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(Vec::new()));
        let count = world.enter(|| {
            let count = signal(0i32);
            let log = log.clone();
            effect(move || log.borrow_mut().push(count.get()));
            count
        });

        // Simulate an `after_ms` body: author code stages a write, then
        // the scheduler fires the hook (see apple-core scheduler's
        // `after_ms_inner` wrapping).
        count.set(7);
        backend_apple_core::dispatch_hook::fire_dispatch_hook();
        assert_eq!(*log.borrow(), vec![0], "staged, commits at the turn boundary");
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(*log.borrow(), vec![0, 7], "hook → schedule_flush → commit");

        // Teardown severs the route: a late timer fires the hook into a
        // no-op slot, nothing is scheduled.
        backend_apple_core::dispatch_hook::clear_dispatch_hook();
        set_flush_world(None);
        count.set(8);
        backend_apple_core::dispatch_hook::fire_dispatch_hook();
        assert!(
            !FLUSH_QUEUED.with(|q| q.get()),
            "cleared hook schedules nothing"
        );
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(*log.borrow(), vec![0, 7], "no commit after teardown");
        backend_apple_core::scheduler::end_mount_buffering();
    }

    /// The dispatch-site wrappers: author callback runs FIRST, then one
    /// deduped flush is queued — for all three shapes (zero-arg,
    /// one-value, key-outcome pass-through).
    #[test]
    fn flushing_wrappers_run_author_code_then_queue_one_flush() {
        backend_apple_core::scheduler::install_scheduler();
        backend_apple_core::scheduler::end_mount_buffering(); // clean slate
        backend_apple_core::scheduler::begin_mount_buffering();

        let world = World::new();
        set_flush_world(Some(world.clone()));

        let log: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(Vec::new()));
        let count = world.enter(|| {
            let count = signal(0i32);
            let log = log.clone();
            effect(move || log.borrow_mut().push(count.get()));
            count
        });

        // flushing0 — the on_press shape.
        let wrapped = flushing0(Rc::new(move || count.set(1)));
        wrapped();
        assert!(FLUSH_QUEUED.with(|q| q.get()), "flush queued after author fn");
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(*log.borrow(), vec![0, 1], "on_press write committed");

        // flushing1 — the on_change shape (value passes through).
        let seen: Rc<Cell<f32>> = Rc::new(Cell::new(0.0));
        let seen2 = seen.clone();
        let wrapped = flushing1::<f32>(Rc::new(move |v| {
            seen2.set(v);
            count.set(2);
        }));
        wrapped(0.5);
        assert_eq!(seen.get(), 0.5, "value reached the author fn unchanged");
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(*log.borrow(), vec![0, 1, 2], "on_change write committed");

        // flushing_key — outcome passes through so the backend's
        // suppress-default decision is unchanged.
        let wrapped = flushing_key(Rc::new(move |_ev| {
            count.set(3);
            runtime_shared::primitives::key::KeyOutcome::PreventDefault
        }));
        let ev = runtime_shared::primitives::key::KeyEvent {
            key: "a".into(),
            shift: false,
            ctrl: false,
            alt: false,
            meta: false,
            selection_start: 0,
            selection_end: 0,
            ..Default::default()
        };
        let outcome = wrapped(&ev);
        assert!(matches!(
            outcome,
            runtime_shared::primitives::key::KeyOutcome::PreventDefault
        ));
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(*log.borrow(), vec![0, 1, 2, 3], "key write committed");

        set_flush_world(None);
        backend_apple_core::scheduler::end_mount_buffering();
    }

    /// Regression (native breakpoints frozen at their seed —
    /// rotation/resize never re-fired breakpoint-dependent `when`s):
    /// the iOS resize seam ([`forward_viewport`], called by
    /// `LayoutObserverView::layoutSubviews` right after its
    /// `set_viewport_size` write) must stage the size into the mounted
    /// world's viewport ctx from OUTSIDE `World::enter` and commit it
    /// through the flush driver, re-firing a breakpoint-reading effect
    /// exactly when the BUCKET changes — and must go inert once the
    /// sink is cleared (teardown). The UIKit `layoutSubviews` delivery
    /// itself needs a live simulator (`newcore-ios-smoke`); this
    /// host-side test is the reachable unit gate for everything from
    /// the seam fn down — module docs, gating.
    #[test]
    fn regression_resize_seam_recomputes_breakpoint_via_viewport_sink() {
        backend_apple_core::scheduler::install_scheduler();
        backend_apple_core::scheduler::end_mount_buffering(); // clean slate
        backend_apple_core::scheduler::begin_mount_buffering();

        let world = World::new();
        set_flush_world(Some(world.clone()));

        // What `start` does: capture the world's ctx (inside enter,
        // post-build position) and install the sink.
        let (vp_sig, runs, last) = world.enter(|| {
            let ctx = runtime_vocabulary::viewport::viewport_ctx();
            let bp = ctx.breakpoint();
            let runs = Rc::new(Cell::new(0usize));
            let last = Rc::new(Cell::new(runtime_shared::Breakpoint::Xs));
            let runs_c = runs.clone();
            let last_c = last.clone();
            // Stand-in for the shell's `when(!sidebar_pinned(Lg))`.
            let _e = effect(move || {
                last_c.set(bp.get());
                runs_c.set(runs_c.get() + 1);
            });
            (ctx.size_signal(), runs, last)
        });
        world.flush();
        assert_eq!(runs.get(), 1);
        set_viewport_sink(Some(vp_sig));

        // The seam: fires outside `enter` (a UIKit layout callback),
        // stages, flush commits.
        forward_viewport(runtime_shared::ViewportSize {
            width: 1280.0,
            height: 800.0,
        });
        assert_eq!(runs.get(), 1, "staged — commits at the turn boundary");
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(
            last.get(),
            runtime_shared::Breakpoint::Xl,
            "bucket followed the resize"
        );
        assert_eq!(runs.get(), 2);

        // Same-bucket resize: per-pixel change, no bucket flip, no
        // re-fire (memo equality cut).
        forward_viewport(runtime_shared::ViewportSize {
            width: 1290.0,
            height: 800.0,
        });
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(runs.get(), 2, "per-pixel resizes inside a bucket stay silent");

        // Rotation-shaped crossing below the threshold.
        forward_viewport(runtime_shared::ViewportSize {
            width: 700.0,
            height: 800.0,
        });
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(last.get(), runtime_shared::Breakpoint::Sm);
        assert_eq!(runs.get(), 3);

        // Teardown severs the route (what `stop` does): a late UIKit
        // layout callback forwards into a cleared sink.
        set_viewport_sink(None);
        set_scale_sink(None);
        forward_viewport(runtime_shared::ViewportSize {
            width: 1280.0,
            height: 800.0,
        });
        assert!(
            !FLUSH_QUEUED.with(|q| q.get()),
            "cleared sink schedules nothing"
        );
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(runs.get(), 3, "no re-fire after teardown");

        set_flush_world(None);
        backend_apple_core::scheduler::end_mount_buffering();
    }

    /// Regression (flat_list rendered ZERO rows): `enter_mounted_world`, the virtualizer
    /// mount/release dispatch-site wrapper, runs its callback with the
    /// boot-stored world ambient so creation-side row work
    /// (`signal()`/`effect()`/`inject`) is legal; without a stored
    /// world it falls back to a bare call, which an ambient boot-time
    /// `enter` still covers. (The UIKit caps impl consuming this is
    /// `cfg(target_os = "ios")`; this host-side test is the reachable
    /// unit gate — module docs, gating.)
    #[test]
    fn enter_mounted_world_enters_stored_world_and_falls_back_bare() {
        let world = World::new();
        set_flush_world(Some(world.clone()));
        // Creation-side work inside the wrapper — the class that
        // aborted when mount_item ran outside `World::enter`.
        let sig = enter_mounted_world(|| runtime_world::signal(41i32));
        assert_eq!(world.enter(|| sig.get()), 41, "created in the stored world");
        set_flush_world(None);
        // No stored world: bare invocation…
        assert_eq!(enter_mounted_world(|| 7), 7);
        // …which an ambient enter (the pre-`FLUSH_WORLD` mount window)
        // still covers for creation-side work.
        let sig2 = world.enter(|| enter_mounted_world(|| runtime_world::signal(8i32)));
        assert_eq!(world.enter(|| sig2.get()), 8);
    }

    /// `mounted_world` hands an embedded mount
    /// (`host_ios_mobile::mount`) the SAME world the boot
    /// stored — creations made through the clone land in the boot
    /// world — and reports `None` once the slot clears, so a
    /// mis-sequenced embed fails fast (`MountError::NoHostWorld`)
    /// instead of realizing into a dead world.
    #[test]
    fn mounted_world_clones_boot_world_for_embedded_mounts() {
        let world = World::new();
        set_flush_world(Some(world.clone()));
        let mounted = mounted_world().expect("boot stored a world");
        let sig = mounted.enter(|| runtime_world::signal(9i32));
        assert_eq!(world.enter(|| sig.get()), 9, "clone is the boot world");
        set_flush_world(None);
        assert!(mounted_world().is_none(), "cleared after stop");
    }
}
