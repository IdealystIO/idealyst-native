//! The Android backend's scene front: [`runtime_scene::Host`] plus every
//! capability trait (`runtime_vocabulary::caps`) implemented on
//! `AndroidBackend`, the boot path ([`start`] / [`stop`]) and the flush
//! driver.
//!
//! Each trait method delegates to an inherent `*_impl` method on
//! `AndroidBackend` (the JNI mechanism code in `imp/`: View creation via
//! the Kotlin runtime, Taffy layout, GradientDrawable styling, animators,
//! the RecyclerView virtualizer). Callback-taking methods additionally
//! wrap the author callback in the dispatch-site flush glue (below).
//! Methods this backend does not override — the DOM-only `DocumentOps`
//! family, class-minting `StyleOps`, wire-binding no-ops, the JS text
//! bindings (`supports_js_text_bindings` is `false`) — resolve to the
//! caps traits' defaults. `is_hydrating` is always `false`: native never
//! hydrates. The delegated bodies keep their documented invariants,
//! notably the clear-children/Taffy sync and "scroll writes route via the
//! scroll-handle ops, never a held `borrow_mut`".
//!
//! # Boot path — [`start`]
//!
//! Client-render-only mount of a `runtime_scene::Element` tree against
//! the live Android View hierarchy through the registry. Host duties are
//! split: the CLI-generated JNI wrapper (`Java_<pkg>_NativeBridge_attach`)
//! owns the Activity handoff — constructing `AndroidBackend::new(context,
//! root)`, then `install_global_self` + `install_scheduler` (+
//! `install_render_loop` under `async-driver`) + `register_extensions` —
//! and THIS function owns everything from "backend is wired to a host
//! `ViewGroup`" onward. `crates/tools/build/android`'s generated wrapper
//! is the canonical caller; `crates/dev/newcore-android-smoke` is a full
//! app.
//!
//! Sequence:
//!
//! 1. Install the default monotonic time source (without it the
//!    animation clock and `PhaseTimer` read 0), then
//!    `runtime_vocabulary::backend::install_env_services` for the
//!    ambient environment reads (current platform, color scheme, URL
//!    opener, full-screen setter, AX announcer). Both precede the
//!    build — a component body may read `platform()` while constructing.
//! 2. `Registry` (`register_builtins` + the `register` seam) + `World`
//!    + `world.enter(realize)`.
//! 3. `runtime_shared::scheduling::drain_buffered_microtasks()` — a
//!    no-op on this backend (the Android scheduler posts microtasks
//!    straight to the main looper and never buffers), kept so the boot
//!    sequence matches web/macOS. Build-time microtasks run on later
//!    looper messages, after `attach` returns.
//! 4. `finish(root)` — appends the single root View into the host
//!    `ViewGroup` and schedules the retrying Taffy layout pass (the host
//!    reads back 0×0 until Android's first measure; the retry loop in
//!    `imp::scheduler` handles it).
//! 5. `world.flush()` — commit anything staged during mount (ref-fill
//!    callbacks, handler setup) before the first paint.
//! 6. Install the flush driver (dispatch hook → [`schedule_flush`]) and
//!    retain `{Realized, backend, registry, world}` in the module's
//!    thread-local `APP` slot (process-lifetime, same retention
//!    convention as `backend-web`'s `APP`). The JNI wrapper's `detach`
//!    calls [`stop`].
//!
//! # Flush driver
//!
//! The kernel stages writes; nothing is observable until the host driver
//! calls [`World::flush`]. Android needs **no event-monitor or per-frame
//! safety net**: unlike AppKit (whose control tracking loops pull events
//! around `sendEvent:`), every author-visible event on Android arrives as
//! a JNI callback into a Rust closure the backend itself installed
//! (`RustClickListener` → `on_click`, `RustTextWatcher` → `on_change`,
//! `RustTouchListener` → the touch handler, …). Two hooks cover
//! everything:
//!
//! 1. **Author-callback wrapping (this module).** Every callback-taking
//!    capability impl below wraps the author callback before delegating:
//!    press/click, input/change, toggle, slider, scroll, hover, wheel,
//!    touch, key, blur/focus, file-drop, image load/error, link
//!    activation, portal dismiss, graphics lifecycle, virtualizer row
//!    mount/release, state setters, and the app-level key handler. The
//!    wrapper calls the author fn, then [`schedule_flush`] — one deduped
//!    `runtime_shared::scheduling::schedule_microtask`, which on this
//!    platform is `Handler.post` to the main looper: it runs on a LATER
//!    looper message, strictly after the current JNI event dispatch
//!    returns to Java. Net effect: stage during dispatch, commit at the
//!    looper-turn boundary right after.
//! 2. **Post-dispatch hook ([`crate::dispatch_hook`]).** Author code also
//!    runs from non-event surfaces: `after_ms` timers,
//!    `after_animation_frame` one-shots, `raf_loop` iterations
//!    (`imp/scheduler.rs`), and async-executor future polls
//!    (`imp/async_executor.rs`). Those sites fire the thread-local hook
//!    after each such callback; [`start`] installs [`schedule_flush`]
//!    into the slot. Scheduled *microtasks* deliberately do NOT fire the
//!    hook — the flush itself rides the microtask queue and would re-arm
//!    itself forever (see `dispatch_hook`'s module docs; on Android
//!    microtasks and timers share one JNI trampoline, so the hook is
//!    fired by wrapping at the `Scheduler` impl, never in the
//!    trampoline).
//!
//! JNI listeners installed outside these wrappers (SDK-owned Kotlin
//! callbacks such as `RustActivityResult` dispatch) must call
//! [`schedule_flush`] themselves after running author code. Viewport
//! resizes reach the world through [`forward_viewport`] (see the
//! "Viewport source" section).
//!
//! Everything funnels through [`schedule_flush`]/`flush_now`, which skips
//! re-entrant flushes (`world.is_flushing()`) — belt and braces; a posted
//! looper message can't actually preempt a synchronous flush.
//!
//! # Thread-locals (bionic's 128 pthread-key limit)
//!
//! Rust's Android target has no native thread-locals, so std gives every
//! `thread_local!` static its own pthread key, and bionic aborts the
//! process past 128 — `const` and destructor-free ones included. Every
//! thread-local here (and in the framework crates an app links) is
//! declared with `runtime_tls::thread_local!`, which on Android is a slot
//! in one per-thread table: two pthread keys for the whole process,
//! however many statics there are.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_shared::primitives;
use runtime_world::World;

// ===========================================================================
// Flush driver (host-compilable half — regression-tested from any
// platform via `cargo test -p backend-android-mobile`)
// ===========================================================================

/// The flush driver's per-thread state: world handle + dedup flag, which
/// are only ever touched together.
struct FlushSlot {
    /// The world the flush driver commits. Kept out of the `APP`
    /// slot's custody so [`schedule_flush`] never touches app state (a
    /// flush can run while the app value is mid-construction inside
    /// [`start`]).
    world: RefCell<Option<World>>,
    /// Dedup flag: one queued flush microtask at a time.
    queued: Cell<bool>,
}

runtime_tls::thread_local! {
    static FLUSH: FlushSlot = const {
        FlushSlot {
            world: RefCell::new(None),
            queued: Cell::new(false),
        }
    };
}

/// Queue one flush of the mounted world on the framework microtask
/// queue (deduped). Safe to call any time; a no-op before [`start`].
/// The author-callback wrappers below and the scheduler/executor
/// post-dispatch hook call this right after author-visible dispatch.
/// On Android the microtask is a `Handler.post` to the main looper, so
/// the commit lands on the next looper turn — after the current JNI
/// event dispatch has returned to Java.
pub fn schedule_flush() {
    if FLUSH.with(|f| f.queued.replace(true)) {
        return;
    }
    runtime_shared::scheduling::schedule_microtask(|| {
        FLUSH.with(|f| f.queued.set(false));
        flush_now();
    });
}

/// A link (deep link / universal link) arrived while the app is running:
/// hand it to the framework's inbound-link ingress — observers, then
/// interceptors, then the navigators — and flush, because the host calls
/// this from a raw Activity (`onNewIntent`) callback outside every framework-wrapped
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
    let world = FLUSH.with(|f| f.world.borrow().clone());
    if let Some(world) = world {
        if !world.is_flushing() {
            world.flush();
        }
    }
}

/// Synchronously commit staged writes (skipped mid-flush; no-op before
/// [`start`]). JNI-interop seam, mirroring `backend_web::newcore::
/// flush_sync`: an export that staged writes and must return to Java
/// with the tree updated (robot verbs, diagnostics) cannot ride the
/// posted looper message the dispatch-site glue queues — it flushes
/// before returning instead.
pub fn flush_sync() {
    flush_now();
}

// ===========================================================================
// Viewport source (the Android resize seam — host-compilable half,
// regression-tested below)
// ===========================================================================
//
// The vocabulary's per-world viewport/breakpoint ctx
// (`runtime_vocabulary::viewport`) is SEED-ONLY unless the platform
// pushes live sizes (its module docs). This backend's resize seam is
// the deferred viewport mirror inside `viewport_size()` (imp/mod.rs —
// every layout pass samples the host `ViewGroup`, and a CHANGED size
// schedules one mirror microtask; configuration changes and rotations
// route through it because they re-measure the host). The seam writes
// the process-wide `runtime_shared::set_viewport_size` signal — the
// world ctx SEEDS from it — and additionally calls
// [`forward_viewport`] so breakpoint-dependent author reactivity
// re-fires on rotation/resize instead of freezing at its seed.
//
// Activity recreation: `start` idempotently re-runs (stop → fresh
// world) and re-installs the sink for the NEW world's ctx, exactly like
// [`FLUSH`]; a mirror microtask that races teardown either hits a
// cleared sink (no-op) or a dead world (silent kernel no-op).
//
// Discipline (mirrors `backend_web::newcore`'s resize listener): the
// seam runs OUTSIDE `World::enter` (a posted looper microtask), so the
// boot CAPTURES the world's signal handle — capture, don't inject —
// and the push stages through the handle (routes to its own world,
// equality-guarded) then rides one deduped [`schedule_flush`].


runtime_tls::thread_local! {
    /// The mounted world's viewport signal (`Copy` handle). `None`
    /// before [`start`] / after [`stop`], so the resize seam costs one
    /// TLS read and nothing else when no app is mounted.
    static VIEWPORT_SINK: Cell<Option<runtime_world::Signal<runtime_shared::ViewportSize>>> =
        const { Cell::new(None) };
}

fn set_viewport_sink(sig: Option<runtime_world::Signal<runtime_shared::ViewportSize>>) {
    VIEWPORT_SINK.with(|s| s.set(sig));
}

/// Forward one platform viewport mirror into the mounted world's
/// viewport ctx (no-op before [`start`] / after [`stop`]). Called by
/// the same Android seams that write `runtime_shared::set_viewport_size`,
/// with the same dp values — the two sinks never diverge.
pub(crate) fn forward_viewport(size: runtime_shared::ViewportSize) {
    let Some(sig) = VIEWPORT_SINK.with(|s| s.get()) else {
        return;
    };
    // Staged write outside `enter` + one deduped flush — commits on
    // the next looper turn, like every wrapped callback.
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
/// (`runtime_vocabulary::viewport`, "Display scale"). Called at boot with the Activity's `DisplayMetrics.density` and by the layout pass's viewport mirror (`imp::viewport_size`) when the density changes.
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
/// Called from the IME seam (`imp::soft_keyboard::on_target`, fed by
/// `RustKeyboardInsets`) with the inset the IME is animating to. Same
/// discipline as [`forward_viewport`]: the seam runs outside
/// `World::enter`, so the push stages through the vocabulary's captured
/// handle and rides one deduped [`schedule_flush`].
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn forward_keyboard_inset(inset: runtime_shared::KeyboardInset) {
    runtime_vocabulary::keyboard::push(inset);
    schedule_flush();
}

/// A system Back no native navigator consumed (the `RustSystemBack`
/// callback): offer it to the app's `on_back` handlers and queue the flush
/// that commits what they staged. Returns whether one consumed it; `false`
/// tells the Kotlin side to let the platform do its default.
///
/// Runs inside the mounted world: a handler may navigate (a stack without
/// a presenter pops on Back), and a pop that rebuilds the revealed screen
/// creates reactive state, which panics outside `World::enter`. A raw
/// Activity callback, outside every framework-wrapped handler, so nothing
/// else would flush.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn dispatch_system_back() -> bool {
    let consumed = enter_mounted_world(runtime_shared::system_back::dispatch);
    schedule_flush();
    consumed
}

/// Report an app-situation change (window focus, Activity visibility,
/// reduce motion, primary pointer) and queue the flush that commits the
/// world signals the report staged. Called from the
/// `RustAppStateObserver` trampolines (`imp/app_state.rs`) — raw platform
/// callbacks outside every framework-wrapped handler.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn report_app_state(change: runtime_shared::app_state::AppStateChange) {
    runtime_shared::app_state::report(change);
    schedule_flush();
}

/// The launch screen's state (`false` at boot, `true` after the root's
/// first draw) and the flush that commits what `splash_dismissed()`
/// staged. From the `RustAppStateObserver` trampoline, a raw platform
/// callback.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn report_splash_dismissed(dismissed: bool) {
    runtime_shared::app_state::report_splash_dismissed(dismissed);
    schedule_flush();
}

/// Report the font scale `context` holds now, then flush: the
/// `notify_config_changed` half of following the OS text size.
#[cfg(target_os = "android")]
pub(crate) fn report_text_scale(context: &jni::objects::GlobalRef) {
    crate::imp::text_size::report_current(context);
    schedule_flush();
}

/// The system's light / dark theme changed (or was re-read after a
/// configuration change that left it alone, which reports nothing):
/// report it and queue the flush that commits what its observers staged.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn report_color_scheme(scheme: runtime_shared::ColorScheme) {
    runtime_shared::backend::report_color_scheme(scheme);
    schedule_flush();
}

/// The person touched, typed, scrolled or wheeled: tick
/// `runtime_shared::user_activity` and, when the tick wasn't throttled,
/// queue the flush that commits what its listeners staged. Called from the
/// `RustUserActivity.nativeReport` trampoline (`imp/user_activity.rs`) — a
/// raw window-callback / `TextWatcher` callback outside every
/// framework-wrapped handler, so nothing else would commit those writes.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn report_user_activity() {
    report_user_activity_at(runtime_shared::time::now_micros());
}

/// [`report_user_activity`] with an explicit clock reading (host tests
/// drive the throttle deterministically through it). A throttled report
/// staged nothing, so it queues no flush.
fn report_user_activity_at(now: u64) {
    if runtime_shared::user_activity::report_at(now) {
        schedule_flush();
    }
}

/// Run `f` with the mounted app's world ambient (`World::enter`).
/// JNI-interop seam: exports that must CREATE reactive state
/// (`signal()`, `memo()`) run outside any handler/effect, where no
/// world is ambient — creation would panic. Reads and writes on
/// existing handles do NOT need this. `None` before [`start`].
pub fn with_world_entered<R>(f: impl FnOnce() -> R) -> Option<R> {
    let world = FLUSH.with(|fl| fl.world.borrow().clone());
    world.map(|w| w.enter(f))
}

/// True while an app is mounted (`start` ran, `stop` hasn't).
/// Core-selection probe for shared transports (robot relay).
pub fn is_booted() -> bool {
    FLUSH.with(|f| f.world.borrow().is_some())
}

/// The world mounted by [`start`] (a cheap handle clone; `None` before
/// boot / after stop).
///
/// Host-integration seam: an embedded renderer mounted INSIDE this
/// app's tree — the wgpu simulator preview
/// (`host_android_mobile::mount_newcore`) — realizes its scene into
/// this SAME world, so the app's existing flush driver (dispatch-site
/// wrappers + the scheduler/executor post-dispatch hook) commits the
/// embedded app's staged writes with no second driver: one thread, one
/// world, one logical update stream. Mirrors
/// `backend_web::newcore::mounted_world`.
pub fn mounted_world() -> Option<World> {
    FLUSH.with(|f| f.world.borrow().clone())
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
/// assigns the entry to the backend. Pre-boot (world slot empty — the
/// initial mount's realize) the boot's own `enter` is still ambient, so
/// a bare call is already entered; nesting `enter` is a legal stack, so
/// the ambient fallback never double-books. Host-compilable (like the
/// flushing* wrappers) so the glue tests can pin it without JNI.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) fn enter_mounted_world<R>(f: impl FnOnce() -> R) -> R {
    match FLUSH.with(|fl| fl.world.borrow().clone()) {
        Some(world) => world.enter(f),
        None => f(),
    }
}

fn set_flush_world(world: Option<World>) {
    FLUSH.with(|f| *f.world.borrow_mut() = world);
}

// ---------------------------------------------------------------------------
// Dispatch-site glue: author-callback wrappers
// ---------------------------------------------------------------------------
//
// Each helper wraps an author callback so that, AFTER the author code
// returns, one deduped flush microtask is queued. These are used by the
// callback-taking caps impls below — the precise dispatch-site glue the
// flush driver is built on (module docs, "Flush driver"). Host-compilable so
// the wrap-then-flush contract has regression tests that run from any
// platform (the caps impls that consume them are android-gated).

/// Wrap a zero-arg author callback (`on_press`, `on_dismiss`,
/// `on_activate`, image error, …).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn flushing0(f: Rc<dyn Fn()>) -> Rc<dyn Fn()> {
    Rc::new(move || {
        f();
        schedule_flush();
    })
}

/// Wrap a one-value author callback (`on_change(String/bool/f32)`,
/// hover, focus …).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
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

/// Wrap a styled text's link handler (`TextOps::set_text_link_handler`):
/// its `on_link` runs from a raw JNI callback, so without the flush a
/// write it stages shows only at the next unrelated event.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn flushing_link(f: Rc<dyn Fn(&str)>) -> Rc<dyn Fn(&str)> {
    Rc::new(move |target: &str| {
        f(target);
        schedule_flush();
    })
}

/// Wrap a key handler (`&KeyEvent -> KeyOutcome`; outcome passes
/// through so the backend's consume/pass-through decision is
/// unchanged).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn flushing_key(f: primitives::key::KeyDownHandler) -> primitives::key::KeyDownHandler {
    Rc::new(move |ev| {
        let outcome = f(ev);
        schedule_flush();
        outcome
    })
}

/// Wrap the app-level [`KeyboardSink`](primitives::key::KeyboardSink):
/// both entry points (key down/up and focus loss — the latter synthesizes
/// key-ups, which run listeners too) queue the flush after the listeners
/// return; the key outcome passes through unchanged.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn flushing_sink(sink: primitives::key::KeyboardSink) -> primitives::key::KeyboardSink {
    let on_focus = sink.clone();
    primitives::key::KeyboardSink::new(
        move |ev| {
            let outcome = sink.key(ev);
            schedule_flush();
            outcome
        },
        move || {
            on_focus.focus_lost();
            schedule_flush();
        },
    )
}

/// Wrap the app-level [`PointerSink`](runtime_shared::pointer_input::PointerSink):
/// all three entry points run author listeners (events directly; a lock
/// change publishes `pointer_locked`; focus loss synthesizes button-ups), so
/// each queues the flush afterwards. The event outcome passes through.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
fn flushing_pointer_sink(
    sink: runtime_shared::pointer_input::PointerSink,
) -> runtime_shared::pointer_input::PointerSink {
    let on_lock = sink.clone();
    let on_focus = sink.clone();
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
            on_focus.focus_lost();
            schedule_flush();
        },
    )
}

// ===========================================================================
// Boot path + Host + capability-trait delegation (android-gated: the
// real `AndroidBackend` only exists under `target_os = "android"`)
// ===========================================================================

#[cfg(target_os = "android")]
mod native {
    use std::any::{Any, TypeId};
    use std::cell::RefCell;
    use std::rc::Rc;

    use jni::objects::{GlobalRef, JObject, JValue};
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
        flushing0, flushing1, flushing2, flushing_key, flushing_link, flushing_pointer_sink, flushing_sink, schedule_flush, set_flush_world, set_viewport_sink,
        forward_display_scale, set_scale_sink,
    };
    use crate::imp::{self, AndroidBackend};

    // Re-exported so JNI wrappers and app crates can name the boot-path
    // types without a direct runtime-scene dependency.
    pub use runtime_scene::Element as SceneElement;
    pub use runtime_scene::Registry as SceneRegistry;

    // -----------------------------------------------------------------------
    // Boot path
    // -----------------------------------------------------------------------

    runtime_tls::thread_local! {
        /// The mounted app: dropping this tears everything
        /// down (Realized first — unmount — then the World). Process-
        /// lifetime unless the wrapper's `detach` calls [`stop`]; same
        /// retention convention as `backend-web`'s `APP`. Separate
        /// from [`super::FLUSH`] because a flush may run while the app
        /// value is mid-construction inside [`start`].
        static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    }

    /// Everything the boot path must keep alive. Field order is drop
    /// order: the realized tree unmounts before the world (its slots'
    /// owner) dies.
    struct App {
        realized: Realized<GlobalRef>,
        _backend: Rc<RefCell<AndroidBackend>>,
        _registry: Rc<Registry<AndroidBackend>>,
        world: World,
        /// The Context (the Activity) this app was mounted for. [`detach_activity`]
        /// unmounts only when the destroyed Activity is this one.
        context: GlobalRef,
    }

    /// Mount a scene element tree into an already-Activity-wired
    /// backend.
    ///
    /// The JNI wrapper must have: constructed the backend
    /// (`AndroidBackend::new(context, root)`), installed the global
    /// self-handle (`install_global_self`) and the main-looper
    /// scheduler (`install_scheduler` — the flush driver rides it), and
    /// optionally the render loop. See the module docs for the exact
    /// sequence and the generated `NativeBridge.attach` for the
    /// canonical caller.
    ///
    /// `register` runs after [`runtime_vocabulary::register_builtins`],
    /// so apps/SDKs can register their own payload handlers on the same
    /// registry before the tree realizes. The build closure runs inside
    /// `world.enter`, so free `signal()`/`effect()` calls work;
    /// top-level creations are world-root-owned (they live until
    /// [`stop`] / process teardown).
    #[inline]
    pub fn start(
        backend: Rc<RefCell<AndroidBackend>>,
        register: impl FnOnce(&mut Registry<AndroidBackend>),
        build: impl FnOnce() -> Element,
    ) {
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
        backend: Rc<RefCell<AndroidBackend>>,
        register: R,
        build: B,
    ) where
        S: runtime_vocabulary::BuiltinSet,
        R: FnOnce(&mut Registry<AndroidBackend>),
        B: FnOnce() -> Element,
    {
        // Idempotent: a re-attach without an intervening detach tears the previous mount down
        // FIRST — otherwise the prior `Realized`/`World` would only
        // drop on slot overwrite below, after the new tree already
        // realized, and its pending scope cleanups would fire under
        // the new mount's feet. Android may create a new Activity
        // BEFORE destroying the old one (a finish + start, a HOME
        // relaunch), so this is a normal path, not just a fallback.
        if APP.with(|slot| slot.borrow().is_some()) {
            log::info!("idealyst: attach: a new Activity replaces the app mounted in an earlier one");
        }
        stop();

        // Monotonic clock (step 1 in the module docs) — the Android
        // analogue of web `start_in`'s `install_time_source`.
        // Idempotent, first install wins. The other ambient installs
        // ride `install_env_services` below, same as web/macOS.
        let platform = backend.borrow().platform_impl();
        let context = backend.borrow().context.clone();
        runtime_shared::time::install_default_time_source(platform);

        // Ambient environment services (platform identity, color scheme, URL
        // opener, full-screen setter, AX announcer) -> the thread-locals
        // `platform()` / `open_url()` / `announce()` etc. read. MUST precede
        // the build: a component body may read `platform()` while
        // constructing. See `runtime_vocabulary::backend`.
        runtime_vocabulary::backend::install_env_services(&backend);
        // The OS text size, before the build: the first styles apply at it.
        crate::imp::text_size::install(&context);
        let mut registry: Registry<AndroidBackend> = Registry::new();
        runtime_vocabulary::register_builtins_with::<_, S>(&mut registry);
        register(&mut registry);
        let registry = Rc::new(registry);

        // Display scale (density) before the build, so the world viewport
        // ctx seeds with it (image `srcset` picks read it). A density
        // change recreates the Activity, which boots again through here;
        // the layout pass's viewport mirror also re-reports it.
        forward_display_scale(crate::imp::display_density(&context));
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

        // Step 3: no-op on this backend (the Android scheduler never
        // buffers microtasks) — kept for boot-sequence symmetry with
        // web/macOS. Must run with NO backend borrow held.
        runtime_shared::scheduling::drain_buffered_microtasks();

        // Single-root contract: `finish`
        // appends the root view into the host ViewGroup and schedules
        // the retrying first layout pass.
        let mut roots = realized.collect_nodes();
        let root = match roots.len() {
            1 => roots.pop().expect("len checked"),
            n => panic!(
                "backend_android::newcore::start: the app root must contribute exactly one \
                 top-level node (got {n}) — wrap fragment/multi-root trees in a view"
            ),
        };
        AndroidBackend::finish_impl(&mut *backend.borrow_mut(), root);

        // Commit anything staged during mount before the first paint.
        world.flush();

        // Install the flush driver: schedule_flush becomes reachable
        // from (a) the author-callback wrappers in the caps impls below
        // and (b) the scheduler/executor post-dispatch hook.
        crate::dispatch_hook::install_dispatch_hook(schedule_flush);
        // (c) SDKs whose native callbacks this backend never sees (a menu
        // item, a toolbar button), through `runtime_shared::host::request_flush`.
        runtime_shared::backend::install_flush_request(Some(schedule_flush));
        set_flush_world(Some(world.clone()));
        // Live viewport source: the deferred mirror in
        // `imp::viewport_size()` reaches the world's ctx through
        // `forward_viewport`. The first post-mount layout pass (the
        // retrying pass `finish` scheduled) pushes the REAL host size —
        // the ctx seeded from the pre-build shared value, which is stale
        // on a cold boot because Android measures after `attach`
        // returns. Survives Activity recreation: this install runs
        // again for the new world (see the viewport-source section).
        set_viewport_sink(Some(vp_sig));
        set_scale_sink(Some(scale_sig));
        // Point the Robot bridge at the registry this boot fills, and
        // answer `screenshot` with this backend's real capture — as the
        // iOS / macOS / Linux / Windows boots do. Without it the bridge
        // answered element verbs from runtime-shared's old, empty registry.
        #[cfg(feature = "robot")]
        {
            install_robot_env();
            let weak = Rc::downgrade(&backend);
            runtime_shared::robot::screenshot::register_native_screenshot(move |done| match weak.upgrade() {
                Some(b) => caps::IntrospectionOps::capture_screenshot(&*b.borrow(), done),
                None => done(Err("the app has been torn down".into())),
            });
        }
        APP.with(|slot| {
            *slot.borrow_mut() = Some(App {
                realized,
                _backend: backend,
                _registry: registry,
                world,
                context,
            })
        });
    }

    /// Wire the Robot bridge to this backend's element registry: the
    /// driver env runs queries inside the mounted world and settles
    /// (flushes) after an action; the verb router hands each bridge verb
    /// to the vocabulary's command table, `None` for the transport's own;
    /// the async router takes the actions that wait until the app has
    /// settled (`route_settling`), which answer later.
    /// Same as `backend_ios::newcore::install_robot_env`.
    #[cfg(feature = "robot")]
    fn install_robot_env() {
        runtime_vocabulary::robot::install_driver_env(
            |f| match crate::newcore::mounted_world() {
                Some(world) => world.enter(|| f()),
                None => f(),
            },
            || {
                if let Some(world) = crate::newcore::mounted_world() {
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

    /// Unmount the app started by [`start`]: drops the `Realized`
    /// (cleanups fire, views detach from the live tree's point of
    /// view), uninstalls the flush hook, and drops the world. Called by
    /// the JNI wrapper's `detach`.
    pub fn stop() {
        crate::dispatch_hook::clear_dispatch_hook();
        set_viewport_sink(None);
        set_scale_sink(None);
        set_flush_world(None);
        APP.with(|slot| {
            if let Some(app) = slot.borrow_mut().take() {
                // Explicit for readability; struct field order
                // guarantees the same sequence.
                let App { realized, _backend, _registry, world, context: _ } = app;
                // Release pointer capture, restore the cursor and unhook
                // the window callback before the app goes away (the
                // backend Rc may outlive this via the global self-handle).
                if let Ok(mut b) = _backend.try_borrow_mut() {
                    b.set_pointer_sink_impl(None);
                    // Take the Back callback off this Activity's dispatcher:
                    // left registered, it would keep swallowing Back for an
                    // app that is gone.
                    b.dispose_system_back();
                }
                drop(realized);
                drop(world);
            }
        });
    }

    /// `Activity.onDestroy`: unmount the app if `activity` is the one it
    /// was mounted for, otherwise leave it alone. Called by the JNI
    /// wrapper's `detach`.
    ///
    /// Android does not order an old Activity's `onDestroy` before a new
    /// one's `onCreate`: when a new instance starts while the old one is
    /// still finishing, the old `onDestroy` arrives AFTER the new
    /// `attach`. A plain [`stop`] there unmounted the NEW app: its views
    /// stayed on screen (or, before its first layout pass, it stayed
    /// blank), but no staged write committed and no tap was handled,
    /// until the process died. `tests/android-lifecycle` ("Restart")
    /// reproduces that ordering on a device; host tests cannot, because
    /// the check is a JNI `IsSameObject`.
    pub fn detach_activity(env: &jni::JNIEnv, activity: &JObject) {
        let owner = APP.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|app| env.is_same_object(app.context.as_obj(), activity).unwrap_or(false))
        });
        match owner {
            Some(true) => stop(),
            Some(false) => log::info!(
                "idealyst: detach: ignored a destroyed Activity; the app is mounted in a newer one"
            ),
            None => {}
        }
    }

    /// Borrow the mounted app's live tree (tests, diagnostics).
    pub fn with_realized<R>(f: impl FnOnce(&Realized<GlobalRef>) -> R) -> Option<R> {
        APP.with(|slot| slot.borrow().as_ref().map(|app| f(&app.realized)))
    }

    /// Run `f` with the mounted world (tests can flush it explicitly).
    pub fn with_world<R>(f: impl FnOnce(&World) -> R) -> Option<R> {
        APP.with(|slot| slot.borrow().as_ref().map(|app| f(&app.world)))
    }

    /// Total live `View`s under the backend's host root, counted from
    /// the REAL Android view hierarchy over JNI (`ViewGroup.getChildAt`
    /// recursion, host root inclusive) — proof that realize/finish
    /// attached real views, not just Rust-side bookkeeping. The smoke
    /// app's self-test logs this next to its committed-write check
    /// (mirrors `newcore-macos-smoke`'s NSView count). `0` when no
    /// backend is installed (or the count genuinely is empty).
    pub fn live_view_count() -> usize {
        let Some(weak) = imp::backend_self_weak() else {
            return 0;
        };
        let Some(rc) = weak.upgrade() else {
            return 0;
        };
        let root = rc.borrow().host_root().clone();
        imp::with_env(|env| count_views(env, root.as_obj()))
    }

    /// Font metrics parity on a real device (#3034): for each spec, a
    /// `text` of 20 `M`s built and styled through the backend, as the
    /// vocabulary does, must measure 20 × `advance` wide (within 1 dp:
    /// the label rounds its width up to a pixel) and `line_height` tall
    /// (within 0.5 dp). `font_metrics` measures a detached label of its
    /// own, so this holds it to the text an app actually lays out.
    ///
    /// Returns `(pass, report)`, or `None` when no backend is mounted or
    /// it is busy. The smoke app logs it as `[SMOKE-FONT-METRICS]`; a
    /// tighter host test isn't possible because the numbers come from
    /// the device's `Paint` and `StaticLayout`.
    pub fn font_metrics_parity() -> Option<(bool, String)> {
        use runtime_shared::{FontSpec, FontWeight, Length};
        let rc = imp::backend_self_weak()?.upgrade()?;
        let mut b = rc.try_borrow_mut().ok()?;
        let specs = [
            FontSpec { family: FontFamily::Monospace, size: 14.0, ..FontSpec::default() },
            FontSpec { family: FontFamily::System("serif".into()), size: 16.0, ..FontSpec::default() },
            FontSpec {
                family: FontFamily::System("system-ui, sans-serif".into()),
                size: 20.0,
                weight: FontWeight::Bold,
                ..FontSpec::default()
            },
        ];
        let mut pass = true;
        let mut report = String::new();
        for spec in specs {
            let m = caps::TextOps::font_metrics(&*b, &spec)?;
            let node = caps::TextOps::create_text(&mut *b, &"M".repeat(20), &Default::default());
            let style = Rc::new(StyleRules {
                font_family: Some(spec.family.clone()),
                font_size: Some(Tokenized::Literal(Length::Px(spec.size))),
                font_weight: Some(spec.weight),
                font_style: Some(spec.style),
                ..StyleRules::default()
            });
            caps::StyleOps::apply_style(&mut *b, &node, &style);
            let (w, h) = AndroidBackend::label_unconstrained_size_dp(&node);
            Host::release_subtree(&mut *b, &node);
            let ok = (20.0 * m.advance - w).abs() <= 1.0 && (m.line_height - h).abs() <= 0.5;
            pass &= ok;
            report.push_str(&format!(
                "[{} {}: advance={:.3} 20x={:.2} text_w={:.2} line_height={:.2} text_h={:.2} mono={} {}] ",
                m.resolved_family,
                spec.size,
                m.advance,
                20.0 * m.advance,
                w,
                m.line_height,
                h,
                m.monospace,
                if ok { "ok" } else { "MISMATCH" },
            ));
        }
        Some((pass, report))
    }

    fn count_views(env: &mut jni::JNIEnv, view: &JObject) -> usize {
        let mut total = 1usize;
        let is_group = env
            .is_instance_of(view, "android/view/ViewGroup")
            .unwrap_or(false);
        if !is_group {
            return total;
        }
        let n = env
            .call_method(view, "getChildCount", "()I", &[])
            .and_then(|v| v.i())
            .unwrap_or(0);
        for i in 0..n {
            if let Ok(child) = env
                .call_method(view, "getChildAt", "(I)Landroid/view/View;", &[JValue::Int(i)])
                .and_then(|v| v.l())
            {
                total += count_views(env, &child);
            }
        }
        total
    }

    // =======================================================================
    // Host + capability-trait delegation (the `AllCaps` bound on
    // `register_builtins` is the compile gate)
    // =======================================================================

    // -----------------------------------------------------------------------
    // Host — the structural seam
    // -----------------------------------------------------------------------

    impl Host for AndroidBackend {
        type Node = GlobalRef;

        fn insert(&mut self, parent: &mut Self::Node, child: Self::Node) {
            let _t = crate::phase_timer::PhaseTimer::start("host_insert");
            AndroidBackend::insert_impl(self, parent, child)
        }

        fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, index: usize) {
            let _t = crate::phase_timer::PhaseTimer::start("host_insert");
            AndroidBackend::insert_at_impl(self, parent, child, index)
        }

        fn remove_child(&mut self, parent: &Self::Node, child: &Self::Node) {
            AndroidBackend::remove_child_impl(self, parent, child)
        }

        fn clear_children(&mut self, node: &Self::Node) {
            AndroidBackend::clear_children_impl(self, node)
        }

        fn release_subtree(&mut self, node: &Self::Node) {
            AndroidBackend::release_subtree_impl(self, node)
        }

        fn create_anchor(&mut self) -> Self::Node {
            let _t = crate::phase_timer::PhaseTimer::start("host_create_anchor");
            // A layout-transparent `FrameLayout` over a `display:
            // contents` layout node — this backend's `display: contents`.
            // A plain view here is a flex item the author never wrote;
            // see `create_anchor_impl`.
            AndroidBackend::create_anchor_impl(self)
        }

        fn supports_splice(&self) -> bool {
            AndroidBackend::supports_child_splice_impl(self)
        }
    }

    // -----------------------------------------------------------------------
    // App environment + lifecycle
    // -----------------------------------------------------------------------

    impl caps::AppEnvOps for AndroidBackend {
        fn color_scheme(&self) -> ColorScheme {
            AndroidBackend::color_scheme_impl(self)
        }

        fn platform(&self) -> Platform {
            AndroidBackend::platform_impl(self)
        }

        fn url_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
            AndroidBackend::url_opener_impl(self)
        }

        fn fullscreen_setter(&self) -> Option<Rc<dyn Fn(bool)>> {
            AndroidBackend::fullscreen_setter_impl(self)
        }

        fn set_app_background(&mut self, color: &Tokenized<Color>) {
            AndroidBackend::set_app_background_impl(self, color)
        }

        fn set_keyboard_sink(&mut self, sink: Option<primitives::key::KeyboardSink>) {
            // Dispatch-site glue: the sink runs app-level key listeners
            // (author code) for every key down/up and on focus loss.
            let sink = sink.map(flushing_sink);
            AndroidBackend::set_keyboard_sink_impl(self, sink)
        }

        fn set_pointer_sink(&mut self, sink: Option<runtime_shared::pointer_input::PointerSink>) {
            // Same dispatch-site glue as the keyboard sink.
            let sink = sink.map(flushing_pointer_sink);
            AndroidBackend::set_pointer_sink_impl(self, sink)
        }

        fn set_pointer_lock(&mut self, locked: bool) {
            AndroidBackend::set_pointer_lock_impl(self, locked)
        }

        fn set_cursor_hidden(&mut self, hidden: bool) {
            AndroidBackend::set_cursor_hidden_impl(self, hidden)
        }

        fn set_system_back_wanted(&mut self, wanted: bool) {
            AndroidBackend::set_system_back_wanted_impl(self, wanted)
        }
    }

    impl caps::LifecycleOps for AndroidBackend {
        fn finish(&mut self, root: Self::Node) {
            AndroidBackend::finish_impl(self, root)
        }

        fn run_layout(&mut self) {
            AndroidBackend::run_layout_impl(self)
        }

        fn schedule_layout_pass() {
            AndroidBackend::schedule_layout_pass_impl()
        }

        /// Layout runs on a frame callback (`imp::scheduler`), which hands
        /// this to the looper once the frame's traversal has sized the views.
        fn after_next_layout_pass(f: Box<dyn FnOnce()>) {
            runtime_shared::after_layout::queue(f);
        }
    }

    // -----------------------------------------------------------------------
    // View + input + pressable
    // -----------------------------------------------------------------------

    impl caps::ViewOps for AndroidBackend {
        fn create_view(&mut self, a11y: &AccessibilityProps) -> Self::Node {
            let _t = crate::phase_timer::PhaseTimer::start("host_create_view");
            AndroidBackend::create_view_impl(self, a11y)
        }

        fn make_view_handle(&self, node: &Self::Node) -> runtime_shared::ViewHandle {
            AndroidBackend::make_view_handle_impl(self, node)
        }
    }

    impl caps::InputOps for AndroidBackend {
        fn set_preserves_focus(&mut self, node: &Self::Node, preserve: bool) {
            AndroidBackend::set_preserves_focus_impl(self, node, preserve)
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
            AndroidBackend::install_touch_handler_impl(self, node, handler)
        }

        fn claim_touch(&mut self, node: &Self::Node, touch_id: TouchId) {
            AndroidBackend::claim_touch_impl(self, node, touch_id)
        }

        fn mark_keeps_keyboard(&mut self, node: &Self::Node) {
            AndroidBackend::mark_keeps_keyboard_impl(self, node)
        }

        fn mark_preserves_focus(&mut self, node: &Self::Node) {
            AndroidBackend::mark_preserves_focus_impl(self, node)
        }

        fn install_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
            crate::imp::focus_within::install(node, flushing1(handler))
        }

        fn set_focusable(&mut self, node: &Self::Node, focusable: bool) {
            crate::imp::focus_view::set_focusable(node, focusable)
        }

        fn install_key_handlers(
            &mut self,
            node: &Self::Node,
            down: Option<primitives::key::KeyDownHandler>,
            up: Option<runtime_shared::KeyUpHandler>,
        ) {
            crate::imp::focus_view::set_key_handlers(node, down.map(flushing_key), up.map(flushing_key))
        }

        fn install_text_handler(&mut self, node: &Self::Node, handler: runtime_shared::TextHandler) {
            let handler: runtime_shared::TextHandler = Rc::new(move |ev: &runtime_shared::TextEvent| {
                handler(ev);
                schedule_flush();
            });
            crate::imp::focus_view::set_text_handler(node, handler)
        }

        fn install_own_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
            crate::imp::focus_view::set_own_focus_handler(node, flushing1(handler))
        }
    }

    impl caps::PressableOps for AndroidBackend {
        /// `on_press` is the callback the node already holds.
        fn set_pressable_activation(
            &mut self,
            node: &Self::Node,
            _on_press: Rc<dyn Fn()>,
            activation: runtime_shared::PressActivation,
        ) {
            AndroidBackend::set_pressable_activation_impl(self, node, activation)
        }

        fn create_pressable(
            &mut self,
            on_click: Rc<dyn Fn()>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            AndroidBackend::create_pressable_impl(self, flushing0(on_click), a11y)
        }

        fn create_pressable_on_down(
            &mut self,
            on_press: Rc<dyn Fn()>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            AndroidBackend::create_pressable_on_down_impl(self, flushing0(on_press), a11y)
        }

        fn make_pressable_handle(&self, node: &Self::Node) -> runtime_shared::PressableHandle {
            AndroidBackend::make_pressable_handle_impl(self, node)
        }
    }

    // -----------------------------------------------------------------------
    // Text + button
    // -----------------------------------------------------------------------

    impl caps::TextOps for AndroidBackend {
        /// A live `selectable` needs the `TextView`, which alone can select.
        fn create_switchable_text(&mut self, content: &str, selectable: bool, a11y: &AccessibilityProps) -> Self::Node {
            let node = AndroidBackend::create_text_impl(self, content, a11y, true);
            AndroidBackend::set_text_selectable_impl(self, &node, selectable);
            node
        }

        fn create_switchable_styled_text(&mut self, runs: &[TextRun], selectable: bool, a11y: &AccessibilityProps) -> Self::Node {
            let node = AndroidBackend::create_styled_text_impl(self, runs, a11y, true);
            AndroidBackend::set_text_selectable_impl(self, &node, selectable);
            node
        }

        fn set_text_selectable(&mut self, node: &Self::Node, selectable: bool) {
            AndroidBackend::set_text_selectable_impl(self, node, selectable)
        }

        fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
            AndroidBackend::font_metrics_impl(self, spec)
        }

        fn create_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
            let _t = crate::phase_timer::PhaseTimer::start("host_create_text");
            AndroidBackend::create_text_impl(self, content, a11y, false)
        }

        fn create_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
            AndroidBackend::create_styled_text_impl(self, runs, a11y, false)
        }

        // A `TextView` with `setTextIsSelectable(true)` instead of the
        // self-drawing label: see `primitives::text`.
        fn create_selectable_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
            AndroidBackend::create_text_impl(self, content, a11y, true)
        }

        fn create_selectable_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
            AndroidBackend::create_styled_text_impl(self, runs, a11y, true)
        }

        fn update_styled_text(&mut self, node: &Self::Node, runs: &[TextRun]) {
            AndroidBackend::update_styled_text_impl(self, node, runs)
        }

        fn set_text_link_handler(&mut self, node: &Self::Node, on_activate: Rc<dyn Fn(&str)>) {
            AndroidBackend::set_text_link_handler_impl(self, node, flushing_link(on_activate))
        }

        fn update_text(&mut self, node: &Self::Node, content: &str) {
            AndroidBackend::update_text_impl(self, node, content)
        }

        fn make_text_handle(&self, node: &Self::Node) -> runtime_shared::TextHandle {
            AndroidBackend::make_text_handle_impl(self, node)
        }
    }

    impl caps::ButtonOps for AndroidBackend {
        fn update_button_icons(
            &mut self,
            node: &Self::Node,
            leading: Option<&runtime_shared::primitives::icon::IconData>,
            trailing: Option<&runtime_shared::primitives::icon::IconData>,
        ) {
            AndroidBackend::update_button_icons_impl(self, node, leading, trailing)
        }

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
            AndroidBackend::create_button_impl(
                self,
                label,
                &on_click,
                leading_icon,
                trailing_icon,
                a11y,
            )
        }

        fn make_button_handle(&self, node: &Self::Node) -> runtime_shared::ButtonHandle {
            AndroidBackend::make_button_handle_impl(self, node)
        }
    }

    // -----------------------------------------------------------------------
    // Image + icon + link
    // -----------------------------------------------------------------------

    impl caps::ImageOps for AndroidBackend {
        fn create_image(
            &mut self,
            src: &str,
            alt: Option<&str>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            AndroidBackend::create_image_impl(self, src, alt, a11y)
        }

        fn update_image_src(&mut self, node: &Self::Node, src: &str) {
            AndroidBackend::update_image_src_impl(self, node, src)
        }

        /// The author's intrinsic size lays the image out before it decodes
        /// (`LayoutTree::set_image_size_hint`); the other hints are web-only.
        fn update_image_hints(&mut self, node: &Self::Node, hints: &runtime_shared::ImageHints) {
            let layout = self.layout_for_view(node);
            self.layout.set_image_size_hint(layout, hints.size.map(|s| (s.width, s.height)));
        }

        fn install_image_load_handler(&mut self, node: &Self::Node, handler: ImageLoadHandler) {
            // Dispatch-site glue: a load completion (async for remote URLs)
            // runs author code, so it needs the post-dispatch flush.
            let f = handler;
            let handler: ImageLoadHandler = Rc::new(move |ev| {
                f(ev);
                schedule_flush();
            });
            AndroidBackend::install_image_load_handler_impl(self, node, handler)
        }

        fn install_image_error_handler(&mut self, node: &Self::Node, handler: ImageErrorHandler) {
            AndroidBackend::install_image_error_handler_impl(self, node, flushing0(handler))
        }
    }

    impl caps::IconOps for AndroidBackend {
        fn create_icon(
            &mut self,
            data: &primitives::icon::IconData,
            color: Option<&Color>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            AndroidBackend::create_icon_impl(self, data, color, a11y)
        }

        fn update_icon_color(&mut self, node: &Self::Node, color: &Color) {
            AndroidBackend::update_icon_color_impl(self, node, color)
        }

        fn update_icon_data(&mut self, node: &Self::Node, data: &primitives::icon::IconData) {
            AndroidBackend::update_icon_data_impl(self, node, data)
        }

        fn update_icon_stroke(&mut self, node: &Self::Node, progress: f32) {
            AndroidBackend::update_icon_stroke_impl(self, node, progress)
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
            AndroidBackend::animate_icon_stroke_impl(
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

    impl caps::LinkOps for AndroidBackend {
        /// A link has no new tab here, as at creation.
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
            AndroidBackend::create_link_impl(self, config, a11y)
        }
    }

    // -----------------------------------------------------------------------
    // Form widgets
    // -----------------------------------------------------------------------

    impl caps::TextInputOps for AndroidBackend {
        fn update_text_area_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
            AndroidBackend::update_placeholder_impl(self, node, placeholder)
        }

        fn update_text_area_layout(&mut self, node: &Self::Node, wrap: bool, min_rows: Option<u32>, max_rows: Option<u32>) {
            AndroidBackend::update_text_area_layout_impl(self, node, wrap, min_rows, max_rows)
        }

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
            AndroidBackend::create_text_input_impl(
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
            AndroidBackend::update_text_input_value_impl(self, node, value)
        }

        fn update_text_input_secure(&mut self, node: &Self::Node, secure: bool) {
            AndroidBackend::update_text_input_secure_impl(self, node, secure)
        }

        /// Fired by the field's `RustFocusListener` (`imp::text_focus`).
        /// Without it a field's `on_focus` never ran on Android and the
        /// robot saw no field focused.
        fn set_text_input_focus_handler(&mut self, node: &Self::Node, handler: Rc<dyn Fn(bool)>) {
            crate::imp::text_focus::set_focus_handler(node, flushing1(handler))
        }

        fn set_text_input_paste_handler(&mut self, node: &Self::Node, handler: runtime_shared::PasteHandler) {
            let handler: runtime_shared::PasteHandler = Rc::new(move |e| {
                handler(e);
                schedule_flush();
            });
            AndroidBackend::set_text_input_paste_handler_impl(self, node, handler)
        }

        fn update_text_input_keyboard(
            &mut self,
            node: &Self::Node,
            keyboard: primitives::text_input::KeyboardKind,
        ) {
            AndroidBackend::update_text_input_keyboard_impl(self, node, keyboard)
        }

        fn update_text_input_return_key(&mut self, node: &Self::Node, key: primitives::text_input::ReturnKey) {
            AndroidBackend::update_text_input_return_key_impl(self, node, key)
        }

        fn update_text_input_content_sensitivity(
            &mut self,
            node: &Self::Node,
            sensitivity: primitives::text_input::ContentSensitivity,
        ) {
            crate::imp::content_sensitivity::apply(node, sensitivity)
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
            AndroidBackend::create_text_area_impl(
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

        fn update_text_input_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
            AndroidBackend::update_placeholder_impl(self, node, placeholder)
        }

        fn update_text_input_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
            AndroidBackend::update_placeholder_color_impl(self, node, color)
        }

        fn update_text_area_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
            AndroidBackend::update_placeholder_color_impl(self, node, color)
        }

        fn update_text_area_value(&mut self, node: &Self::Node, value: &str) {
            AndroidBackend::update_text_area_value_impl(self, node, value)
        }

        fn set_text_area_selection_listener(&mut self, node: &Self::Node, listener: Rc<dyn Fn(usize, usize)>) {
            AndroidBackend::set_text_area_selection_listener_impl(self, node, flushing2(listener));
        }

        fn make_text_input_handle(
            &self,
            node: &Self::Node,
        ) -> primitives::text_input::TextInputHandle {
            AndroidBackend::make_text_input_handle_impl(self, node)
        }

        fn make_text_area_handle(&self, node: &Self::Node) -> primitives::text_area::TextAreaHandle {
            AndroidBackend::make_text_area_handle_impl(self, node)
        }
    }

    impl caps::ToggleOps for AndroidBackend {
        fn create_toggle(
            &mut self,
            initial_value: bool,
            on_change: Rc<dyn Fn(bool)>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            AndroidBackend::create_toggle_impl(self, initial_value, flushing1(on_change), a11y)
        }

        fn update_toggle_value(&mut self, node: &Self::Node, value: bool) {
            AndroidBackend::update_toggle_value_impl(self, node, value)
        }
    }

    impl caps::SliderOps for AndroidBackend {
        fn update_slider_range(&mut self, node: &Self::Node, min: f32, max: f32, step: Option<f32>) {
            AndroidBackend::update_slider_range_impl(self, node, min, max, step)
        }

        fn create_slider(
            &mut self,
            initial_value: f32,
            min: f32,
            max: f32,
            step: Option<f32>,
            on_change: Rc<dyn Fn(f32)>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            AndroidBackend::create_slider_impl(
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
            AndroidBackend::update_slider_value_impl(self, node, value)
        }
    }

    impl caps::ActivityIndicatorOps for AndroidBackend {
        fn update_activity_indicator_color(&mut self, node: &Self::Node, color: Option<&Color>) {
            AndroidBackend::update_activity_indicator_color_impl(self, node, color)
        }

        fn create_activity_indicator(
            &mut self,
            size: primitives::activity_indicator::ActivityIndicatorSize,
            color: Option<&Color>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            AndroidBackend::create_activity_indicator_impl(self, size, color, a11y)
        }

        fn update_activity_indicator_size(
            &mut self,
            node: &Self::Node,
            size: primitives::activity_indicator::ActivityIndicatorSize,
        ) {
            AndroidBackend::update_activity_indicator_size_impl(self, node, size)
        }
    }

    // -----------------------------------------------------------------------
    // Scroll + safe area + virtualizer
    // -----------------------------------------------------------------------

    impl caps::ScrollOps for AndroidBackend {
        fn update_scroll_end_threshold(&mut self, node: &Self::Node, px: f32) {
            AndroidBackend::update_scroll_end_threshold_impl(self, node, px)
        }

        fn node_scroll(&self, node: &Self::Node) -> (f32, f32) {
            AndroidBackend::node_scroll_impl(self, node)
        }

        fn set_node_scroll(&mut self, node: &Self::Node, x: f32, y: f32) {
            AndroidBackend::set_node_scroll_impl(self, node, x, y)
        }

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
            AndroidBackend::create_scroll_view_impl(self, axis, on_scroll, a11y)
        }

        fn observe_scroll_end(
            &mut self,
            node: &Self::Node,
            horizontal: bool,
            threshold: f32,
            on_end: Rc<dyn Fn()>,
        ) {
            // Same flush the other author callbacks get: the arrival
            // handler loads a page, and its writes have to reach a commit.
            let on_end: Rc<dyn Fn()> = Rc::new(move || {
                on_end();
                schedule_flush();
            });
            AndroidBackend::observe_scroll_end_impl(self, node, horizontal, threshold, on_end)
        }

        fn make_scroll_view_handle(
            &self,
            node: &Self::Node,
        ) -> primitives::scroll_view::ScrollViewHandle {
            AndroidBackend::make_scroll_view_handle_impl(self, node)
        }
    }

    impl caps::SafeAreaOps for AndroidBackend {
        fn update_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
            AndroidBackend::update_keyboard_avoiding_impl(self, node, avoid)
        }

        fn apply_safe_area_padding(&mut self, node: &Self::Node, sides: SafeAreaSides) {
            AndroidBackend::apply_safe_area_padding_impl(self, node, sides)
        }

        fn apply_scroll_view_safe_area_inset(&mut self, node: &Self::Node, sides: SafeAreaSides) {
            AndroidBackend::apply_scroll_view_safe_area_inset_impl(self, node, sides)
        }

        fn mark_keyboard_avoiding(&mut self, node: &Self::Node, avoid: runtime_shared::KeyboardAvoid) {
            crate::imp::soft_keyboard::mark(self, node, avoid)
        }
    }

    impl caps::GridOps for AndroidBackend {
        fn create_virtual_grid(
            &mut self,
            callbacks: primitives::virtual_grid::GridCallbacks<Self::Node>,
            overscan: runtime_shared::primitives::virtual_grid::GridOverscan,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue, the same shape as `create_virtualizer`
            // below: mount/release run author render closures and scope
            // cleanups (which may stage writes) from the backend's own
            // scroll handling, so each is followed by a flush. Counts,
            // sizes and `cell_key` are pure reads and stay unwrapped.
            //
            // mount/release additionally run WORLD-ENTERED
            // (`enter_mounted_world`): `mount_cell` realizes the cell —
            // creation-side work (`theme_ctx` → `inject::<ThemeCtx>`)
            // that aborts outside `World::enter`, the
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
            AndroidBackend::create_virtual_grid_impl(self, callbacks, overscan, a11y)
        }

        fn set_virtual_grid_frozen(
            &mut self,
            node: &Self::Node,
            frozen: primitives::virtual_grid::FrozenPanes,
        ) {
            AndroidBackend::set_virtual_grid_frozen_impl(self, node, frozen)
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
            AndroidBackend::set_virtual_grid_recycling_impl(self, node, recycling)
        }

        fn virtual_grid_data_changed(&mut self, node: &Self::Node) {
            AndroidBackend::virtual_grid_data_changed_impl(self, node)
        }

        fn release_virtual_grid(&mut self, node: &Self::Node) {
            AndroidBackend::release_virtual_grid_impl(self, node)
        }

        fn make_virtual_grid_handle(
            &self,
            node: &Self::Node,
        ) -> primitives::virtual_grid::VirtualGridHandle {
            AndroidBackend::make_virtual_grid_handle_impl(self, node)
        }
    }

    impl caps::VirtualizerOps for AndroidBackend {
        fn update_virtualizer_layout(
            &mut self,
            node: &Self::Node,
            overscan: f32,
            layout: primitives::virtualizer::VirtualLayout,
        ) {
            AndroidBackend::update_virtualizer_layout_impl(self, node, overscan, layout)
        }

        fn update_virtualizer_start_threshold(&mut self, node: &Self::Node, px: f32) {
            AndroidBackend::update_virtualizer_start_threshold_impl(self, node, px)
        }

        fn create_virtualizer(
            &mut self,
            callbacks: VirtualizerCallbacks<Self::Node>,
            overscan: f32,
            layout: primitives::virtualizer::VirtualLayout,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue: mount/release run author render
            // closures and scope cleanups (which may stage writes) from
            // the backend's own scroll handling (`RustListAdapter`);
            // measured-size reports feed the handler's layout cache.
            // item_count/item_key/item_size are pure reads and stay
            // unwrapped.
            //
            // mount/release additionally run WORLD-ENTERED
            // (`enter_mounted_world`): `mount_item` realizes the row —
            // creation-side work (`theme_ctx` → `inject::<ThemeCtx>`)
            // that aborts outside `World::enter` (the
            // flat_list-renders-zero-rows bug); `release_item` drops the
            // row scope, whose cleanups get the same ambient guarantee.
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
            AndroidBackend::create_virtualizer_impl(self, callbacks, overscan, layout, a11y)
        }

        fn virtualizer_data_changed(&mut self, node: &Self::Node) {
            AndroidBackend::virtualizer_data_changed_impl(self, node)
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
            AndroidBackend::configure_virtualizer_anchor_impl(self, node, anchor);
        }

        fn set_virtualizer_content_inset(
            &mut self,
            node: &Self::Node,
            inset: primitives::virtualizer::ContentInset,
        ) {
            AndroidBackend::set_virtualizer_content_inset_impl(self, node, inset)
        }

        fn release_virtualizer(&mut self, node: &Self::Node) {
            AndroidBackend::release_virtualizer_impl(self, node)
        }

        fn make_virtualizer_handle(
            &self,
            node: &Self::Node,
        ) -> primitives::virtualizer::VirtualizerHandle {
            AndroidBackend::make_virtualizer_handle_impl(self, node)
        }
    }

    // -----------------------------------------------------------------------
    // Graphics + portal + presence + navigator
    // -----------------------------------------------------------------------

    impl caps::GraphicsOps for AndroidBackend {
        fn create_graphics(
            &mut self,
            on_ready: primitives::graphics::OnReady,
            on_resize: primitives::graphics::OnResize,
            on_lost: primitives::graphics::OnLost,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue: surface lifecycle callbacks run
            // author code (draw-scene setup that creates/sets signals).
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
            AndroidBackend::create_graphics_impl(self, on_ready, on_resize, on_lost, a11y)
        }

        fn release_graphics(&mut self, node: &Self::Node) {
            AndroidBackend::release_graphics_impl(self, node)
        }

        fn make_graphics_handle(&self, node: &Self::Node) -> primitives::graphics::GraphicsHandle {
            AndroidBackend::make_graphics_handle_impl(self, node)
        }
    }

    impl caps::PortalOps for AndroidBackend {
        fn update_portal_target(&mut self, node: &Self::Node, target: primitives::portal::PortalTarget) {
            AndroidBackend::update_portal_target_impl(self, node, target)
        }

        fn update_portal_trap_focus(&mut self, node: &Self::Node, trap: bool) {
            AndroidBackend::update_portal_trap_focus_impl(self, node, trap)
        }

        fn create_portal(
            &mut self,
            target: primitives::portal::PortalTarget,
            on_dismiss: Option<Rc<dyn Fn()>>,
            trap_focus: bool,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            // Dispatch-site glue: back-press / outside-tap dismissal
            // runs the author's on_dismiss.
            let on_dismiss = on_dismiss.map(flushing0);
            AndroidBackend::create_portal_impl(self, target, on_dismiss, trap_focus, a11y)
        }

        fn set_portal_on_back(&mut self, node: &Self::Node, on_back: Rc<dyn Fn()>) {
            AndroidBackend::set_portal_on_back_impl(self, node, flushing0(on_back))
        }

        fn save_focus(&self) -> Option<Box<dyn std::any::Any>> {
            AndroidBackend::save_focus_impl(self)
        }

        fn restore_focus(&self, saved: Box<dyn std::any::Any>) -> bool {
            AndroidBackend::restore_focus_impl(self, saved)
        }

        fn release_portal(&mut self, node: &Self::Node) {
            AndroidBackend::release_portal_impl(self, node)
        }

        fn set_portal_hidden(&mut self, node: &Self::Node, hidden: bool) {
            AndroidBackend::set_portal_hidden_impl(self, node, hidden)
        }

        fn portal_focus_release(&self, node: &Self::Node) -> Option<Box<dyn FnOnce()>> {
            Some(AndroidBackend::portal_focus_release_impl(self, node))
        }
    }

    impl caps::PresenceOps for AndroidBackend {

        fn apply_presence(
            &mut self,
            node: &Self::Node,
            state: primitives::presence::PresenceState,
            transition: Option<(u32, Easing)>,
        ) {
            AndroidBackend::apply_presence_impl(self, node, state, transition)
        }
    }

    impl caps::NavigatorOps for AndroidBackend {
    // Every method of this capability is the caps trait's default: the
    // vocabulary's navigator handler mounts navigators over
    // `ViewOps`/`LifecycleOps` and folds screen chrome itself, so it never
    // calls these. Native push / header chrome on this backend belongs on
    // the scene registry, not in this cap.
}

    // -----------------------------------------------------------------------
    // External + document
    // -----------------------------------------------------------------------

    impl caps::ExternalOps for AndroidBackend {
        fn create_external(
            &mut self,
            type_id: TypeId,
            type_name: &'static str,
            payload: &Rc<dyn Any>,
            a11y: &AccessibilityProps,
        ) -> Self::Node {
            AndroidBackend::create_external_impl(self, type_id, type_name, payload, a11y)
        }

        fn release_external(&mut self, node: &Self::Node) {
            AndroidBackend::release_external_impl(self, node)
        }
    }

    impl caps::DocumentOps for AndroidBackend {
    }

    // -----------------------------------------------------------------------
    // Style + assets
    // -----------------------------------------------------------------------

    impl caps::StyleOps for AndroidBackend {
        fn apply_style(&mut self, node: &Self::Node, style: &Rc<StyleRules>) {
            let _t = crate::phase_timer::PhaseTimer::start("host_apply_style");
            AndroidBackend::apply_style_impl(self, node, style)
        }

        fn on_node_unstyled(&mut self, node: &Self::Node) {
            AndroidBackend::on_node_unstyled_impl(self, node)
        }

        fn attach_states(&mut self, node: &Self::Node, setter: Rc<dyn Fn(StateBits, bool)>) {
            let _t = crate::phase_timer::PhaseTimer::start("host_attach_states");
            // Dispatch-site glue: hover/press/focus state flips arrive
            // via `RustStateListener` and can stage writes when the
            // style path routes states through signals (the
            // static-style divert sends state-overlay nodes through the
            // reactive path on native).
            let setter: Rc<dyn Fn(StateBits, bool)> = {
                let f = setter;
                Rc::new(move |bits, on| {
                    f(bits, on);
                    schedule_flush();
                })
            };
            AndroidBackend::attach_states_impl(self, node, setter)
        }

        fn set_disabled(&mut self, node: &Self::Node, disabled: bool) {
            AndroidBackend::set_disabled_impl(self, node, disabled)
        }

        /// What text whose style sets no size draws at, in dp
        /// (`RustViewFactory.UNSTYLED_TEXT_DP`): the size the OS text size
        /// scales it from.
        fn unstyled_font_size(&self) -> f32 {
            crate::text_scale_policy::UNSTYLED_TEXT_DP
        }

        /// A field's (`RustEditText.UNSTYLED_INPUT_DP`) size when its style
        /// sets none, in dp.
        fn unstyled_input_font_size(&self) -> f32 {
            crate::text_scale_policy::UNSTYLED_INPUT_DP
        }

        /// A `Button`'s label size when its style sets none, in dp.
        fn unstyled_button_font_size(&self) -> f32 {
            crate::text_scale_policy::UNSTYLED_BUTTON_DP
        }
    }

    impl caps::AssetOps for AndroidBackend {
        fn register_asset(&mut self, id: AssetId, kind: AssetTag, source: &AssetSource) {
            AndroidBackend::register_asset_impl(self, id, kind, source)
        }

        fn unregister_asset(&mut self, id: AssetId, kind: AssetTag) {
            AndroidBackend::unregister_asset_impl(self, id, kind)
        }

        fn register_typeface(
            &mut self,
            id: TypefaceId,
            family_name: &str,
            faces: &[TypefaceFace],
            fallback: SystemFallback,
        ) {
            AndroidBackend::register_typeface_impl(self, id, family_name, faces, fallback)
        }

        fn unregister_typeface(&mut self, id: TypefaceId) {
            AndroidBackend::unregister_typeface_impl(self, id)
        }
    }

    // -----------------------------------------------------------------------
    // A11y + animation + introspection
    // -----------------------------------------------------------------------

    impl caps::A11yOps for AndroidBackend {
        fn update_accessibility(
            &mut self,
            node: &Self::Node,
            a11y: &AccessibilityProps,
            inferred_role: Option<Role>,
        ) {
            AndroidBackend::update_accessibility_impl(self, node, a11y, inferred_role)
        }

        fn announce_for_accessibility(&mut self, msg: &str, priority: LiveRegionPriority) {
            AndroidBackend::announce_for_accessibility_impl(self, msg, priority)
        }
    }

    impl caps::AnimationOps for AndroidBackend {
        fn set_animated_f32(&mut self, node: &Self::Node, prop: AnimProp, value: f32) {
            AndroidBackend::set_animated_f32_impl(self, node, prop, value)
        }

        fn set_animated_color(&mut self, node: &Self::Node, prop: AnimProp, value: [f32; 4]) {
            AndroidBackend::set_animated_color_impl(self, node, prop, value)
        }
    }

    impl caps::IntrospectionOps for AndroidBackend {
        #[cfg(feature = "robot")]
        fn style_transition_active(&self, node: &Self::Node) -> bool {
            self.style_transition_active_impl(node)
        }

        fn frame(&self, node: &Self::Node) -> Option<ViewportRect> {
            AndroidBackend::frame_impl(self, node)
        }

        fn device_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
            AndroidBackend::device_frame_impl(self, node)
        }

        /// Window-relative rect in dp — the anchoring space (`rect()`),
        /// which the robot's synthetic touches and slider drags map onto.
        fn absolute_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
            let r = crate::imp::view_rect::view_viewport_rect(node);
            (r.width > 0.0 || r.height > 0.0).then_some(r)
        }

        fn is_shown(&self, node: &Self::Node) -> Option<bool> {
            crate::imp::view_rect::view_is_shown(node)
        }

        fn content_clip(&self, node: &Self::Node) -> Option<caps::ContentClip> {
            crate::imp::view_rect::content_clip(node)
        }

        fn scroll_port(&self, node: &Self::Node, target: caps::ScrollTarget) -> Option<caps::ScrollPort> {
            crate::imp::view_rect::scroll_port(node, target)
        }

        fn set_scroll_offset(
            &self,
            node: &Self::Node,
            target: caps::ScrollTarget,
            x: f32,
            y: f32,
        ) -> Option<caps::NativeInjection> {
            crate::imp::view_rect::set_scroll_offset(node, target, x, y)
        }

        /// The `EditText`'s `inputType`, read back.
        fn keyboard_kind(&self, node: &Self::Node) -> Option<runtime_shared::primitives::text_input::KeyboardKind> {
            crate::imp::view_rect::keyboard_kind(node)
        }

        /// `View.isFocused()`, read at query time.
        fn is_focused(&self, node: &Self::Node) -> Option<bool> {
            crate::imp::text_focus::is_focused(node)
        }

        fn supports_native_introspection(&self) -> bool {
            true
        }

        fn introspect_native(&self, node: &Self::Node) -> Option<NativeNode> {
            AndroidBackend::introspect_native_impl(self, node)
        }

        fn native_pointer(
            &self,
            _node: &Self::Node,
            steps: &[caps::PointerStep],
        ) -> Option<caps::NativeInjection> {
            crate::imp::view_rect::native_pointer(steps)
        }

        fn native_key(
            &self,
            node: &Self::Node,
            press: &caps::KeyPress,
        ) -> Option<caps::NativeInjection> {
            crate::imp::native_key::native_key(node, press)
        }

        fn supports_screenshot(&self) -> bool {
            AndroidBackend::supports_screenshot_impl(self)
        }

        fn capture_screenshot(&self, done: Box<dyn FnOnce(Result<Screenshot, String>)>) {
            AndroidBackend::capture_screenshot_impl(self, done)
        }
    }

    // -----------------------------------------------------------------------
    // Batch + wire bindings
    // -----------------------------------------------------------------------

    impl caps::BatchOps for AndroidBackend {
    }

    impl caps::WireBindingOps for AndroidBackend {
    }
}

#[cfg(target_os = "android")]
pub use native::{
    detach_activity, font_metrics_parity, live_view_count, start, stop, with_realized, with_world,
    SceneElement, SceneRegistry,
};

// ===========================================================================
// Host tests — the flush driver + dispatch-site glue contract. These
// run on the cargo-test thread from ANY platform (`cargo test -p
// backend-android-mobile`): they exercise the
// scheduler-facing glue only. The Host/caps delegation and the boot
// path are exercised by building + launching `newcore-android-smoke`
// (real Android Views only exist inside an Android process — same
// limitation as every `imp/` module; see the smoke crate) and by
// `cargo check --target aarch64-linux-android`,
// which type-checks the full android-gated half.
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::scheduling::{ScheduleHandle, Scheduler};
    use runtime_world::{effect, signal};
    use std::collections::VecDeque;

    // A queuing scheduler standing in for the Android main looper:
    // `schedule_microtask` queues (like `Handler.post`) instead of the
    // no-scheduler synchronous fallback, so the tests exercise the REAL
    // contract — stage during dispatch, commit on a later looper turn.
    // Unit struct + thread-local queue mirrors `AndroidScheduler`'s
    // shape (per-thread queues also keep parallel test threads
    // isolated). Installed process-wide (first install wins) — fine:
    // every test in this crate that schedules anything drains
    // explicitly via `pump`.
    runtime_tls::thread_local! {
        static QUEUE: std::cell::RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> =
            std::cell::RefCell::new(VecDeque::new());
    }

    struct LooperStandIn;
    unsafe impl Send for LooperStandIn {}
    unsafe impl Sync for LooperStandIn {}

    impl Scheduler for LooperStandIn {
        fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
            QUEUE.with(|q| q.borrow_mut().push_back(f));
        }
        fn after_animation_frame(&self, f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
            QUEUE.with(|q| q.borrow_mut().push_back(f));
            Box::new(Inert)
        }
        fn after_ms(&self, _delay_ms: i32, f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
            QUEUE.with(|q| q.borrow_mut().push_back(f));
            Box::new(Inert)
        }
        fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
            Box::new(Inert)
        }
    }

    struct Inert;
    impl ScheduleHandle for Inert {
        fn cancel(&mut self) {}
    }

    fn install_test_scheduler() {
        runtime_shared::scheduling::install_scheduler(Box::new(LooperStandIn));
    }

    /// Drain the fake looper queue (including tasks queued by drained
    /// tasks) — one "turn of the main looper".
    fn pump() {
        loop {
            let task = QUEUE.with(|q| q.borrow_mut().pop_front());
            match task {
                Some(f) => f(),
                None => break,
            }
        }
    }

    /// REGRESSION: a link delivered from `onNewIntent` is a raw platform
    /// callback — no framework wrapper flushes after it. The navigation the
    /// router stages must still commit, so `deliver_inbound_link` owes the
    /// flush itself.
    #[test]
    fn regression_deliver_inbound_link_commits_what_the_router_staged() {
        install_test_scheduler();
        let world = World::new();
        set_flush_world(Some(world.clone()));

        let log: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let path = world.enter(|| {
            let path = signal(String::from("/"));
            let log = log.clone();
            effect(move || log.borrow_mut().push(path.get()));
            path
        });
        // A stand-in for the navigators: stage the routed path the way a
        // navigator's dispatch stages its command.
        runtime_shared::inbound_link::install_router(Rc::new(move |p: &str| {
            path.set(p.to_string());
            true
        }));

        assert!(deliver_inbound_link("myapp://items/42"));
        assert_eq!(*log.borrow(), vec!["/".to_string()], "staged, not yet committed");
        pump();
        assert_eq!(
            *log.borrow(),
            vec!["/".to_string(), "/items/42".to_string()],
            "the link's navigation committed on the looper turn"
        );
        set_flush_world(None);
    }

    /// A system Back reaches the app's handlers inside the mounted world,
    /// and what a handler staged commits on the next looper turn: the
    /// Activity callback is raw, so `dispatch_system_back` owes the flush.
    /// Without the world entry a handler that creates reactive state (a
    /// stack pop rebuilding the revealed screen) panics.
    #[test]
    fn regression_system_back_runs_in_the_world_and_commits() {
        use runtime_shared::system_back::{self, BackOutcome};
        install_test_scheduler();
        system_back::reset_for_tests();
        let world = World::new();
        set_flush_world(Some(world.clone()));

        let log: Rc<RefCell<Vec<u32>>> = Rc::new(RefCell::new(Vec::new()));
        let backs = world.enter(|| {
            let backs = signal(0u32);
            let log = log.clone();
            effect(move || log.borrow_mut().push(backs.get()));
            backs
        });
        let _handler = system_back::add_handler(move || {
            // Creation needs an ambient world.
            let _fresh = signal(());
            backs.set(backs.peek() + 1);
            BackOutcome::Consume
        });

        assert!(dispatch_system_back(), "the handler consumed it");
        assert_eq!(*log.borrow(), vec![0], "staged, not yet committed");
        pump();
        assert_eq!(*log.borrow(), vec![0, 1], "committed on the looper turn");

        drop(_handler);
        assert!(!dispatch_system_back(), "no handler: the platform's default");
        set_flush_world(None);
        pump();
    }

    /// `schedule_flush` queues exactly one deduped microtask; staged
    /// writes commit when the looper turn drains it — the exact
    /// stage-during-dispatch / commit-at-the-boundary contract the
    /// dispatch-site glue relies on.
    #[test]
    fn schedule_flush_dedups_and_commits_on_looper_turn() {
        install_test_scheduler();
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
        // dedup (flag already set), and nothing commits until the
        // looper turn.
        count.set(1);
        count.set(2);
        schedule_flush();
        assert!(FLUSH.with(|f| f.queued.get()), "first call arms the flag");
        schedule_flush();
        assert_eq!(
            QUEUE.with(|q| q.borrow().len()),
            1,
            "second call deduped — ONE posted flush runnable"
        );
        assert_eq!(*log.borrow(), vec![0], "staged, not committed");

        pump();
        assert_eq!(
            *log.borrow(),
            vec![0, 2],
            "ONE flush committed the latest staged value"
        );
        assert!(!FLUSH.with(|f| f.queued.get()), "drain disarms the dedup flag");

        // The flag re-arms for the next write→flush cycle.
        count.set(3);
        schedule_flush();
        pump();
        assert_eq!(*log.borrow(), vec![0, 2, 3]);

        set_flush_world(None);
    }

    /// `flush_now` with no mounted world is a no-op (the dispatch hook
    /// can fire before `start` finishes wiring), and a re-entrant flush
    /// is skipped via `world.is_flushing()`.
    #[test]
    fn flush_now_tolerates_no_world_and_reentry() {
        install_test_scheduler();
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

    /// The author-callback wrappers call the author fn FIRST, then
    /// queue the flush — a wrapped `on_press` that stages a write is
    /// committed by the following looper turn without any other event.
    /// This is the caps-seam contract; it fails if the wrap-then-flush
    /// ordering is removed.
    #[test]
    fn flushing_wrappers_commit_staged_writes_after_author_returns() {
        install_test_scheduler();
        let world = World::new();
        set_flush_world(Some(world.clone()));

        let seen: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
        let (pressed, typed) = world.enter(|| {
            let pressed = signal(false);
            let typed = signal(String::new());
            let seen = seen.clone();
            effect(move || {
                seen.borrow_mut()
                    .push(format!("{}:{}", pressed.get(), typed.get()));
            });
            (pressed, typed)
        });
        assert_eq!(seen.borrow().len(), 1);

        // flushing0: the shape create_pressable/on_dismiss use.
        let on_press = flushing0(Rc::new(move || pressed.set(true)));
        on_press();
        assert_eq!(seen.borrow().len(), 1, "staged during dispatch, not committed");
        pump();
        assert_eq!(seen.borrow().last().unwrap(), "true:", "committed on the turn");

        // flushing1: the on_change(String) shape.
        let on_change = flushing1(Rc::new(move |v: String| typed.set(v)));
        on_change("hi".to_string());
        pump();
        assert_eq!(seen.borrow().last().unwrap(), "true:hi");

        // REGRESSION (#2900): a link's `on_link` write showed only at the
        // next unrelated event; the link handler wasn't wrapped.
        let on_link = flushing_link(Rc::new(move |target: &str| typed.set(target.to_string())));
        on_link("demo://link");
        assert_eq!(seen.borrow().last().unwrap(), "true:hi", "staged during dispatch, not committed");
        pump();
        assert_eq!(seen.borrow().last().unwrap(), "true:demo://link", "committed on the turn");

        set_flush_world(None);
    }

    /// `flushing_key` preserves the author's outcome (the backend's
    /// consume/pass-through decision must be unchanged by the glue)
    /// while still queueing the flush.
    #[test]
    fn flushing_key_passes_outcome_through() {
        install_test_scheduler();
        let world = World::new();
        set_flush_world(Some(world.clone()));
        let hits = world.enter(|| signal(0i32));

        let handler: runtime_shared::primitives::key::KeyDownHandler = {
            Rc::new(move |_ev| {
                hits.update(|n| n + 1);
                runtime_shared::primitives::key::KeyOutcome::PreventDefault
            })
        };
        let wrapped = flushing_key(handler);
        let ev = runtime_shared::primitives::key::KeyEvent {
            key: "a".to_string(),
            shift: false,
            ctrl: false,
            alt: false,
            meta: false,
            selection_start: 0,
            selection_end: 0,
            ..Default::default()
        };
        let outcome = wrapped(&ev);
        assert!(
            matches!(
                outcome,
                runtime_shared::primitives::key::KeyOutcome::PreventDefault
            ),
            "outcome must pass through the glue unchanged"
        );
        pump();
        assert_eq!(
            world.enter(|| hits.get()),
            1,
            "staged update committed by the queued flush"
        );
        set_flush_world(None);
    }

    /// `flushing_sink` (the `set_keyboard_sink` glue) passes the key
    /// outcome through, and BOTH entry points — a key down/up and focus
    /// loss (whose synthesized key-ups run listeners) — commit what the
    /// listener staged. Without the flush on `focus_lost`, a game's
    /// "stop moving" write from the synthesized release would sit staged
    /// until some unrelated event.
    #[test]
    fn flushing_sink_commits_key_and_focus_lost_writes() {
        use runtime_shared::primitives::key::{AppKeyEvent, KeyOutcome, KeyboardSink};
        install_test_scheduler();
        let world = World::new();
        set_flush_world(Some(world.clone()));
        let (keys, blurs) = world.enter(|| (signal(0i32), signal(0i32)));

        let sink = flushing_sink(KeyboardSink::new(
            move |_ev: &AppKeyEvent| {
                keys.update(|n| n + 1);
                KeyOutcome::PreventDefault
            },
            move || blurs.update(|n| n + 1),
        ));

        let outcome = sink.key(&AppKeyEvent::up("w", "KeyW"));
        assert_eq!(outcome, KeyOutcome::PreventDefault, "outcome passes through");
        pump();
        assert_eq!(world.enter(|| keys.get()), 1, "key write committed by the queued flush");

        sink.focus_lost();
        pump();
        assert_eq!(world.enter(|| blurs.get()), 1, "focus-lost write committed by the queued flush");
        set_flush_world(None);
    }

    /// `flushing_pointer_sink` (the `set_pointer_sink` glue) passes the
    /// event outcome through and commits what listeners staged from ALL
    /// three entry points. Without the flush on `lock_changed` a game's
    /// "paused because the lock was lost" write would sit staged until some
    /// unrelated event; same for the synthesized button-ups of `focus_lost`.
    #[test]
    fn flushing_pointer_sink_commits_event_lock_and_focus_writes() {
        use runtime_shared::pointer_input::{AppPointerEvent, PointerOutcome, PointerPhase, PointerSink};
        install_test_scheduler();
        let world = World::new();
        set_flush_world(Some(world.clone()));
        let (events, locks, blurs) = world.enter(|| (signal(0i32), signal(0i32), signal(0i32)));

        let sink = flushing_pointer_sink(PointerSink::new(
            move |_ev: &AppPointerEvent| {
                events.update(|n| n + 1);
                PointerOutcome::PreventDefault
            },
            move |_locked| locks.update(|n| n + 1),
            move || blurs.update(|n| n + 1),
        ));

        let outcome = sink.event(&AppPointerEvent::new(PointerPhase::Move, 1.0, 2.0));
        assert_eq!(outcome, PointerOutcome::PreventDefault, "outcome passes through");
        pump();
        assert_eq!(world.enter(|| events.get()), 1, "event write committed");

        sink.lock_changed(true);
        pump();
        assert_eq!(world.enter(|| locks.get()), 1, "lock write committed");

        sink.focus_lost();
        pump();
        assert_eq!(world.enter(|| blurs.get()), 1, "focus-lost write committed");
        set_flush_world(None);
    }

    /// App-state reports from the platform observers commit through the
    /// flush driver: a world effect reading the reported fact re-runs on
    /// the next looper turn. Regression guard for "the app paused in the
    /// background but `app_visible()` never changed" — a bare
    /// `app_state::report` from a raw Activity callback only stages.
    #[test]
    fn report_app_state_commits_through_flush() {
        use runtime_shared::app_state::{self, AppStateChange};
        install_test_scheduler();
        app_state::reset_for_tests();
        let world = World::new();
        set_flush_world(Some(world.clone()));
        let seen: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
        let visible = world.enter(|| signal(true));
        app_state::observe(move |s| visible.set(s.visible));
        world.enter(|| {
            let seen = seen.clone();
            effect(move || seen.borrow_mut().push(visible.get()));
        });

        report_app_state(AppStateChange::Visible(false));
        pump();
        assert_eq!(*seen.borrow(), vec![true, false]);
        set_flush_world(None);
        app_state::reset_for_tests();
    }

    /// `splash_dismissed()` on Android: the first-draw trampoline runs
    /// from a posted looper message, outside every framework handler, so
    /// the signal only flips if the report queues the flush itself.
    #[test]
    fn report_splash_dismissed_commits_through_flush() {
        use runtime_shared::app_state;
        install_test_scheduler();
        app_state::reset_for_tests();
        let world = World::new();
        set_flush_world(Some(world.clone()));
        report_splash_dismissed(false);
        pump();
        let seen: Rc<RefCell<Vec<bool>>> = Rc::new(RefCell::new(Vec::new()));
        let splash = world.enter(|| signal(app_state::splash_dismissed()));
        app_state::observe_splash_dismissed(move |d| splash.set(d));
        world.enter(|| {
            let seen = seen.clone();
            effect(move || seen.borrow_mut().push(splash.get()));
        });

        report_splash_dismissed(true);
        pump();
        assert_eq!(*seen.borrow(), vec![false, true]);
        set_flush_world(None);
        app_state::reset_for_tests();
    }

    /// `user_activity()` on Android: the window-callback trampoline
    /// (`RustUserActivity.nativeReport`) runs outside every framework
    /// handler, so a listener's staged write only lands if the report
    /// itself queues the flush. Regression guard for "the idle clock
    /// never resets on Android" — without `schedule_flush` the effect
    /// below never re-runs.
    #[test]
    fn report_user_activity_commits_through_flush() {
        use runtime_shared::user_activity;
        install_test_scheduler();
        user_activity::reset_for_tests();
        let world = World::new();
        set_flush_world(Some(world.clone()));
        let ticks = world.enter(|| signal(0u64));
        let _guard = user_activity::add_listener(move |n| ticks.set(n));
        let seen: Rc<RefCell<Vec<u64>>> = Rc::new(RefCell::new(Vec::new()));
        world.enter(|| {
            let seen = seen.clone();
            effect(move || seen.borrow_mut().push(ticks.get()));
        });

        report_user_activity();
        pump();
        assert_eq!(*seen.borrow(), vec![0, 1], "the report ticked and its flush committed the write");
        set_flush_world(None);
        user_activity::reset_for_tests();
    }

    /// A report inside the throttle window (a scroll burst within one
    /// frame) ticks nothing, so it must not queue a flush per event.
    #[test]
    fn throttled_user_activity_report_queues_no_flush() {
        use runtime_shared::user_activity::{self, MIN_TICK_INTERVAL_MICROS};
        const T0: u64 = 1_000_000;
        install_test_scheduler();
        user_activity::reset_for_tests();

        report_user_activity_at(T0);
        assert_eq!(QUEUE.with(|q| q.borrow().len()), 1, "first report ticks and queues the flush");
        pump();

        report_user_activity_at(T0 + MIN_TICK_INTERVAL_MICROS - 1);
        assert_eq!(user_activity::count(), 1, "inside one frame: throttled");
        assert_eq!(QUEUE.with(|q| q.borrow().len()), 0, "throttled report queues nothing");

        report_user_activity_at(T0 + MIN_TICK_INTERVAL_MICROS);
        assert_eq!(user_activity::count(), 2);
        assert_eq!(QUEUE.with(|q| q.borrow().len()), 1, "next frame ticks and flushes again");
        pump();
        user_activity::reset_for_tests();
    }

    /// The dispatch hook wired to `schedule_flush` (what `start`
    /// installs) commits writes staged from a timer-shaped callback —
    /// the scheduler fire-site contract. Regression for "my after_ms
    /// callback ran but the UI never updated".
    #[test]
    fn dispatch_hook_commits_timer_staged_writes() {
        install_test_scheduler();
        let world = World::new();
        set_flush_world(Some(world.clone()));
        crate::dispatch_hook::install_dispatch_hook(schedule_flush);

        let ticks: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(Vec::new()));
        let counter = world.enter(|| {
            let counter = signal(0i32);
            let ticks = ticks.clone();
            effect(move || ticks.borrow_mut().push(counter.get()));
            counter
        });

        // Simulate what imp/scheduler.rs does for an `after_ms`
        // callback: run the author closure, then fire the hook.
        let author_timer = move || counter.set(7);
        author_timer();
        crate::dispatch_hook::fire_dispatch_hook();
        assert_eq!(*ticks.borrow(), vec![0], "hook queues — commit is next turn");
        pump();
        assert_eq!(*ticks.borrow(), vec![0, 7], "hook-driven flush committed");

        crate::dispatch_hook::clear_dispatch_hook();
        set_flush_world(None);
    }

    /// Regression (native breakpoints frozen at their seed —
    /// rotation/configuration change never re-fired breakpoint-
    /// dependent `when`s): the Android resize seam
    /// ([`forward_viewport`], called from `imp::viewport_size()`'s
    /// deferred mirror microtask right after its `set_viewport_size`
    /// write) must stage the size into the mounted world's viewport
    /// ctx from OUTSIDE `World::enter` and commit it through the flush
    /// driver, re-firing a breakpoint-reading effect exactly when the
    /// BUCKET changes — and must go inert once the sink is cleared,
    /// so a mirror racing Activity-recreation teardown is a no-op. The JNI layout machinery that fires
    /// the mirror only exists inside an Android process (module header
    /// above — same limitation as every `imp/` surface); this
    /// host-side test is the reachable unit gate for everything from
    /// the seam fn down.
    #[test]
    fn regression_resize_seam_recomputes_breakpoint_via_viewport_sink() {
        install_test_scheduler();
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

        // The seam: fires outside `enter` (a posted looper microtask),
        // stages, flush commits on the next looper turn.
        forward_viewport(runtime_shared::ViewportSize {
            width: 1280.0,
            height: 800.0,
        });
        assert_eq!(runs.get(), 1, "staged — commits on the next looper turn");
        pump();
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
        pump();
        assert_eq!(runs.get(), 2, "per-pixel resizes inside a bucket stay silent");

        // Rotation-shaped crossing below the threshold.
        forward_viewport(runtime_shared::ViewportSize {
            width: 700.0,
            height: 800.0,
        });
        pump();
        assert_eq!(last.get(), runtime_shared::Breakpoint::Sm);
        assert_eq!(runs.get(), 3);

        // Teardown severs the route (what `stop` does — the Activity-
        // recreation race): a late mirror microtask forwards into a
        // cleared sink and nothing is staged or scheduled.
        set_viewport_sink(None);
        set_scale_sink(None);
        forward_viewport(runtime_shared::ViewportSize {
            width: 1280.0,
            height: 800.0,
        });
        assert!(
            !FLUSH.with(|f| f.queued.get()),
            "cleared sink schedules nothing"
        );
        pump();
        assert_eq!(runs.get(), 3, "no re-fire after teardown");

        set_flush_world(None);
    }

    /// `is_booted` / `flush_sync` / `with_world_entered` are safe both
    /// sides of a mount — the JNI-interop seam surface.
    #[test]
    fn interop_seams_safe_before_and_after_boot() {
        install_test_scheduler();
        set_flush_world(None);
        assert!(!is_booted());
        flush_sync(); // no-op, must not panic
        assert!(with_world_entered(|| 1).is_none());

        let world = World::new();
        set_flush_world(Some(world.clone()));
        assert!(is_booted());
        let sig = with_world_entered(|| signal(5i32)).expect("world ambient");
        sig.set(6);
        flush_sync();
        assert_eq!(world.enter(|| sig.get()), 6, "flush_sync committed synchronously");
        set_flush_world(None);
        assert!(!is_booted());
    }

    /// Regression (flat_list rendered ZERO rows): `enter_mounted_world`, the virtualizer
    /// mount/release dispatch-site wrapper, runs its callback with the
    /// boot-stored world ambient so creation-side row work
    /// (`signal()`/`effect()`/`inject`) is legal; without a stored
    /// world it falls back to a bare call, which an ambient boot-time
    /// `enter` still covers. (The JNI caps impl consuming this is
    /// `cfg(target_os = "android")`; this host-side test is the
    /// reachable unit gate.)
    #[test]
    fn enter_mounted_world_enters_stored_world_and_falls_back_bare() {
        let world = World::new();
        set_flush_world(Some(world.clone()));
        // Creation-side work inside the wrapper — the class that
        // aborted when mount_item ran outside `World::enter`.
        let sig = enter_mounted_world(|| signal(41i32));
        assert_eq!(world.enter(|| sig.get()), 41, "created in the stored world");
        set_flush_world(None);
        // No stored world: bare invocation…
        assert_eq!(enter_mounted_world(|| 7), 7);
        // …which an ambient enter (the pre-mount-store window) still
        // covers for creation-side work.
        let sig2 = world.enter(|| enter_mounted_world(|| signal(8i32)));
        assert_eq!(world.enter(|| sig2.get()), 8);
    }

    /// `mounted_world` hands an embedded mount
    /// (`host_android_mobile::mount_newcore`) the SAME world the boot
    /// stored — creations made through the clone land in the boot
    /// world — and reports `None` once the slot clears, so a
    /// mis-sequenced embed fails fast (`MountError::NoHostWorld`)
    /// instead of realizing into a dead world.
    #[test]
    fn mounted_world_clones_boot_world_for_embedded_mounts() {
        let world = World::new();
        set_flush_world(Some(world.clone()));
        let mounted = mounted_world().expect("boot stored a world");
        let sig = mounted.enter(|| signal(9i32));
        assert_eq!(world.enter(|| sig.get()), 9, "clone is the boot world");
        set_flush_world(None);
        assert!(mounted_world().is_none(), "cleared after stop");
    }
}
