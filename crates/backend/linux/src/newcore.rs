//! Rendering: the `runtime_scene::Host` + capability-trait surface, the
//! boot entry, and the flush driver.
//!
//! [`LinuxBackend`] implements [`runtime_scene::Host`] plus every
//! capability trait (`runtime_vocabulary::caps`). Methods this backend
//! does not override are served by the caps-trait DEFAULT bodies — and
//! most of those defaults are silent no-ops, so a forgotten override
//! compiles, renders, and quietly does nothing (several notes below name
//! the symptom each override prevents).
//!
//! # Two layers in one file: mechanism + flush policy
//!
//! Capability methods that take an author callback wrap it before running
//! the mechanism (`flushing0`/`flushing1`/`flushing_key` + the inline
//! wrappers below) so a staged write commits after the callback returns.
//! That dispatch-site policy is why the mechanism lives here rather than
//! in an inherent impl: the wrap and the body are one method.
//!
//! # Boot sequence ([`start`])
//!
//! The host shell — `host-gtk` in this repo — realizes + presents its
//! `gtk::Window`, wraps it in [`LinuxBackend::new`], and installs its
//! `runtime_shared::scheduling::Scheduler` BEFORE calling [`start`]:
//!
//! 1. Monotonic time source (idempotent, first install wins).
//! 2. Registry: [`runtime_vocabulary::register_builtins`] + the app's
//!    `register` seam.
//! 3. Fresh [`World`]; build + [`realize`] inside `world.enter`.
//! 4. Entered buffered-microtask drain (no-op under a real scheduler;
//!    load-bearing under a buffering test scheduler).
//! 5. Single root → `caps::LifecycleOps::finish`; `world.flush()` commits
//!    anything staged during mount before the first paint.
//! 6. Install the flush driver and retain
//!    `{Realized, backend, registry, world}` in [`NewCoreApp`].
//!
//! # Flush driver — dispatch-model analysis
//!
//! The kernel stages signal writes; nothing observes them until the
//! driver calls [`World::flush`]. GTK dispatches author callbacks
//! exclusively through signal closures the mechanism bodies connect, and
//! every one captures the closure handed in at creation. The closures
//! handed in ARE the caps-layer wrapped ones (wrapped BEFORE delegating
//! to the inherent body), so every GTK signal dispatch schedules a flush
//! with zero host changes.
//!
//! **Every author callback this backend accepts must be wrapped.** The
//! full list, because an unwrapped one is invisible — it compiles, the
//! widget still reacts to input, the reactive graph really does update,
//! and only the commit is missing, so the sole symptom is a UI that
//! quietly ignores the user:
//!
//! - `connect_clicked` (Button `Action::fire`), `GestureClick::
//!   connect_released` (Pressable **and** Link) and `connect_pressed`
//!   (press-down Pressable) — `flushing0`.
//! - `connect_state_notify` (Toggle's `gtk::Switch`),
//!   `connect_value_changed` (Slider's `gtk::Scale`), text input /
//!   text area `on_change` — `flushing1`; `on_key_down` —
//!   `flushing_key`.
//! - ScrolledWindow h/v `Adjustment` `value-changed` (`on_scroll`) —
//!   hand-written (two args). This is the scroll-spy path: a table of
//!   contents writes its active-section signal from here.
//! - `install_touch_handler` / `install_file_drop_handler` —
//!   hand-written, because they RETURN a `TouchResponse` the backend
//!   acts on, so the wrapper must forward the value rather than swallow
//!   it.
//! - `attach_states` (hover / press / focus → style variants) and
//!   `install_hover_handler` — hand-written. See `states.rs`.
//!
//! **Scheduler contract.** `host-gtk` installs a
//! `runtime_shared::scheduling::Scheduler` (and a `raf_loop` driver) on
//! the GLib main loop. Two regimes:
//!
//! - *No scheduler installed* (a bare embedder, and most tests):
//!   `schedule_microtask` falls back to SYNCHRONOUS execution off-Web
//!   (the `runtime-shared::scheduling` contract), so the deduped flush
//!   runs inline before the wrapped author callback returns. That is
//!   borrow-safe here: GTK signal closures run from the GTK main loop
//!   with NO backend borrow held (they capture only the handler `Rc`,
//!   never the backend), so the flush may re-enter the backend
//!   mutably through its `Rc<RefCell<…>>`.
//! - *Scheduler installed* (a host bridging `glib::timeout_add` /
//!   `idle_add` / the frame clock): the host MUST fire
//!   [`crate::dispatch_hook::fire_dispatch_hook`] after every
//!   scheduler-driven author callback (`after_ms` timers,
//!   `after_animation_frame` one-shots, `raf_loop` iterations) and
//!   drain microtasks once per main-loop iteration so the flush
//!   commits before the next paint. Microtasks themselves never fire the hook (the
//!   flush rides one; see [`crate::dispatch_hook`]).
//!
//! # Viewport
//!
//! `run_layout` publishes the window size to BOTH sinks whenever it
//! changes: `runtime_shared::set_viewport_size` (the process-wide
//! signal) and `forward_viewport`, which feeds the per-world
//! `runtime_vocabulary::viewport` ctx that breakpoint resolution
//! actually reads. The two must never diverge — the terminal backend's
//! `set_viewport` + `forward_viewport` pairing is the model.
//! `host-gtk` additionally seeds the viewport from its `RunOptions`
//! before the first realize, because a component body may resolve a
//! `__bp_*` overlay while constructing, and the window is not allocated
//! yet at that point.
//!
//! # Residual seams (named, none silent)
//!
//! - Third-party payloads mounted through the scene `Registry`: author
//!   callbacks such a leaf wires to its own GTK signals must call
//!   [`schedule_flush`] themselves. Nothing in the caps layer can wrap
//!   them, because the caps layer never sees them.
//! - `trap_focus` on a portal is best-effort (focusable + grab on map).
//!   Real modal focus confinement needs a `gtk::Window`-hosted popup.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use runtime_shared::animation::AnimProp;
use runtime_shared::assets::{AssetId, AssetSource, AssetTag, SystemFallback, TypefaceFace, TypefaceId};
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives;
#[cfg(feature = "robot")]
use runtime_shared::introspect::NativeNode;
use runtime_shared::primitives::portal::ViewportRect;
#[cfg(feature = "robot")]
use runtime_shared::Screenshot;
use runtime_shared::{
    Action, Color, ColorScheme, Platform, StyleRules,
    VirtualizerCallbacks,
};
use runtime_scene::{realize, Element, Host, Realized, Registry};
use runtime_vocabulary::caps;
use runtime_world::World;
// The GTK widget mechanism leans on gtk4's trait-based API surface.
use gtk4::prelude::*;

use crate::{LinuxBackend, LinuxNode};

// Re-exported so a host shell and app wrappers can name the boot-path
// types without a direct runtime-scene dependency — mirrors
// `backend_terminal::newcore`.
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
    /// ([`with_backend`]).
    static BACKEND: RefCell<Option<Weak<RefCell<LinuxBackend>>>> = const { RefCell::new(None) };
}

/// Everything the boot path must keep alive. Field order is drop order:
/// the realized tree unmounts before the world (its slots' owner) dies.
/// The host shell holds this value for the whole session and calls
/// [`NewCoreApp::stop`] on teardown.
pub struct NewCoreApp {
    realized: Realized<LinuxNode>,
    _backend: Rc<RefCell<LinuxBackend>>,
    _registry: Rc<Registry<LinuxBackend>>,
    world: World,
}

impl NewCoreApp {
    /// Borrow the live tree (tests, diagnostics).
    pub fn with_realized<R>(&self, f: impl FnOnce(&Realized<LinuxNode>) -> R) -> R {
        f(&self.realized)
    }

    /// The mounted world (tests can flush it explicitly).
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Unmount: drops the `Realized` (cleanups fire), uninstalls the
    /// flush driver, and drops the world. Must run on the GTK main
    /// thread while its TLS is intact — the reactive teardown runs
    /// scope cleanups.
    pub fn stop(self) {
        // Native observers first: release a held pointer lock / hidden
        // cursor and disconnect the app-situation observers, so nothing
        // reports into a world that is going away.
        if let Ok(mut b) = self._backend.try_borrow_mut() {
            if let Some(situation) = b.app_situation.take() {
                situation.uninstall();
            }
            if let Some(activity) = b.user_activity.take() {
                activity.uninstall();
            }
            b.set_pointer_sink_impl(None);
        }
        crate::dispatch_hook::clear_dispatch_hook();
        set_flush_world(None);
        set_viewport_sink(None);
        set_scale_sink(None);
        BACKEND.with(|b| *b.borrow_mut() = None);
        drop(self);
    }
}

/// Mount a scene element tree into an already-constructed backend.
///
/// The host must have constructed the backend around its realized
/// window ([`LinuxBackend::new`]) and, if it uses one, installed its
/// scheduler first — see the module docs' scheduler contract.
///
/// `register` runs after [`runtime_vocabulary::register_builtins`], so
/// apps/SDKs can register their own payload handlers on the same
/// registry before the tree realizes. The build closure runs inside
/// `world.enter`, so free `signal()`/`effect()` calls work; top-level
/// creations are world-root-owned (they live until [`NewCoreApp::stop`]).
#[inline]
pub fn start(
    backend: Rc<RefCell<LinuxBackend>>,
    register: impl FnOnce(&mut Registry<LinuxBackend>),
    build: impl FnOnce() -> Element,
) -> NewCoreApp {
    // `#[inline]` is load-bearing, not a perf hint: as a plain
    // non-generic `pub` fn this is codegen'd into the rlib and can
    // survive to the final link, instantiating
    // `register_builtins_with::<_, AllBuiltins>` and re-anchoring the
    // WHOLE builtin vocabulary even for an app that selected a
    // smaller set through `start_with`.
    start_with::<runtime_vocabulary::AllBuiltins, _, _>(backend, register, build)
}

/// [`start`], booting only the builtin primitives `S` selects.
///
/// The selector is a type parameter so the choice is made at compile time:
/// an unselected primitive's registration folds away, nothing names its
/// handler, and the linker drops it along with the backend code it alone
/// reached. A runtime flag could not do this — it would still link every
/// handler. See [`runtime_vocabulary::BuiltinSet`].
///
/// Realizing a payload this set omits panics at mount, the same loud
/// failure an unregistered third-party payload gets.
pub fn start_with<S, R, B>(
    backend: Rc<RefCell<LinuxBackend>>,
    register: R,
    build: B,
) -> NewCoreApp where
    S: runtime_vocabulary::BuiltinSet,
    R: FnOnce(&mut Registry<LinuxBackend>),
    B: FnOnce() -> Element,
{
    // Monotonic clock (idempotent, first install wins) — animation and
    // presence timing read it. Installed explicitly like macOS/wgpu.
    let platform = caps::AppEnvOps::platform(&*backend.borrow());
    runtime_shared::time::install_default_time_source(platform);

    // Ambient environment services (platform identity, color scheme, URL
    // opener, full-screen setter, AX announcer) -> the thread-locals
    // `platform()` / `open_url()` / `announce()` etc. read. MUST precede
    // the build: a component body may read `platform()` while
    // constructing. See `runtime_vocabulary::backend`.
    runtime_vocabulary::backend::install_env_services(&backend);
    // `user_activity()` observer, before the build so an app key / pointer
    // source the build installs finds it and raises it above itself (a
    // source `Stop`s claimed input, hiding it from OLDER controllers). See
    // `user_activity.rs`.
    {
        let mut b = backend.borrow_mut();
        let source = crate::user_activity::UserActivitySource::install(b.host_window());
        b.user_activity = Some(source);
    }
    let mut registry: Registry<LinuxBackend> = Registry::new();
    runtime_vocabulary::register_builtins_with::<_, S>(&mut registry);
    register(&mut registry);
    let registry = Rc::new(registry);

    // Display scale (GTK's integer `scale_factor`) before the build, so the
    // world viewport ctx seeds with it (image `srcset` picks read it), and
    // again whenever the window's scale changes (moved to a monitor of
    // another scale). The handler only reaches the TLS value and the sink,
    // so it is inert after `stop`.
    {
        use gtk4::prelude::WidgetExt;
        let b = backend.borrow();
        let window = b.host_window();
        forward_display_scale(window.scale_factor() as f32);
        window.connect_scale_factor_notify(|w| forward_display_scale(w.scale_factor() as f32));
    }
    let world = World::new();
    let (vp_sig, scale_sig, realized) = world.enter(|| {
        let element = build();
        let realized = realize(&backend, &registry, element);
        // Captured POST-BUILD on purpose: the ctx's derived-bucket memo
        // snapshots the breakpoint threshold table at creation, and an app
        // may install a custom table inside its root component (the docs
        // app does). Creating the ctx eagerly would pin the DEFAULT table
        // and misclassify every width the two disagree on — same ordering
        // backend-web documents.
        let vp = runtime_vocabulary::viewport::viewport_ctx();
        (vp.size_signal(), vp.scale_signal(), realized)
    });

    // Buffered-microtask drain — a no-op under a real host scheduler
    // (and under the no-scheduler synchronous fallback), load-bearing
    // under a buffering test scheduler. Must run with NO backend
    // borrow held (drained tasks re-borrow); ENTERED because a
    // buffered task may do creation-side work.
    world.enter(runtime_shared::scheduling::drain_buffered_microtasks);

    // Single-root contract (`find_root` wants exactly one application
    // root — id 1).
    let mut roots = realized.collect_nodes();
    let root = match roots.len() {
        1 => roots.pop().expect("len checked"),
        n => panic!(
            "backend_linux::newcore::start: the app root must contribute exactly one \
             top-level node (got {n}) — wrap fragment/multi-root trees in a view"
        ),
    };
    caps::LifecycleOps::finish(&mut *backend.borrow_mut(), root);

    // Commit anything staged during mount before the first paint.
    world.flush();

    // Install the flush driver: schedule_flush becomes reachable from
    // (a) the author-callback wrappers in the caps impls below and
    // (b) the host shell's post-dispatch hook fires.
    crate::dispatch_hook::install_dispatch_hook(schedule_flush);
    // (c) SDKs whose native callbacks this backend never sees (a menu
    // item, a toolbar button), through `runtime_shared::host::request_flush`.
    runtime_shared::backend::install_flush_request(Some(schedule_flush));
    set_flush_world(Some(world.clone()));
    // Live viewport source: `LinuxBackend::run_layout` reaches the
    // world's ctx through `forward_viewport`, so breakpoint-dependent
    // author reactivity re-fires on resize instead of freezing at its seed.
    set_viewport_sink(Some(vp_sig));
    set_scale_sink(Some(scale_sig));
    BACKEND.with(|b| *b.borrow_mut() = Some(Rc::downgrade(&backend)));
    // App situation (focus / visibility / reduce motion / pointer kind):
    // observers on the window, boot facts reported with NO backend borrow
    // held — a report runs world observers. See `app_situation.rs`.
    let (situation, boot_facts) = {
        let b = backend.borrow();
        crate::app_situation::AppSituation::install(b.host_window())
    };
    backend.borrow_mut().app_situation = Some(situation);
    for fact in boot_facts {
        runtime_shared::app_state::report(fact);
    }
    schedule_flush();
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

/// Point the Robot bridge at the vocabulary registry and give it a way to enter
/// the mounted world.
///
/// # Why this is needed, and what its absence looks like
///
/// There are TWO robot registries: the shared substrate's and
/// `runtime_vocabulary`'s, which is the one realize registers every
/// mounted primitive into. `runtime_shared`'s bridge dispatches to its own by
/// default, so a native app that merely starts the bridge answers every verb
/// from an EMPTY registry: `find_element` → `null`, `get_snapshot` → `[]`,
/// `list_navigators` → `[]`, on a perfectly healthy app. Well-formed answers,
/// all of them wrong — a silently blinded driver, which is worse than an error.
///
/// `install_verb_router` redirects to the vocabulary dispatch, falling back to
/// the shared one on the precise `unknown command:` marker so verbs the
/// vocabulary does not own (`get_logs`, host-registered commands like
/// `screenshot`) still resolve, and a REAL verb error is never masked.
/// `install_async_verb_router` takes the actions that wait until the app has
/// settled (`route_settling`), which answer later.
///
/// `install_driver_env` supplies the two things vocabulary verbs need from the
/// host: queries run INSIDE the mounted world (a reactive `label_fn` reads world
/// signals, and reading outside a world panics), and actions settle through a
/// flush so an author callback's staged writes are committed before the verb
/// returns — otherwise `click` reports success and the caller reads the state
/// from before the click.
///
/// The sidecar does the same for runtime-server sessions and `backend-web` for
/// the browser.
#[cfg(feature = "robot")]
fn install_robot_env() {
    runtime_vocabulary::robot::install_driver_env(
        |f| match mounted_world() {
            Some(world) => world.enter(|| f()),
            // Pre-boot / post-stop there is no world; run plainly so a query
            // still resolves static labels instead of panicking.
            None => f(),
        },
        || {
            if let Some(world) = mounted_world() {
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

fn set_flush_world(world: Option<World>) {
    FLUSH_WORLD.with(|w| *w.borrow_mut() = world);
}

thread_local! {
    /// The mounted world's viewport signal (`Copy` handle). `None`
    /// outside a boot, so `forward_viewport` costs one TLS read and
    /// nothing else when no app is mounted.
    static VIEWPORT_SINK: std::cell::Cell<
        Option<runtime_world::Signal<runtime_shared::ViewportSize>>,
    > = const { std::cell::Cell::new(None) };
}

fn set_viewport_sink(sig: Option<runtime_world::Signal<runtime_shared::ViewportSize>>) {
    VIEWPORT_SINK.with(|s| s.set(sig));
}

/// Forward one viewport report into the mounted world's viewport ctx.
/// No-op before [`start`] / after teardown.
///
/// `runtime_shared::set_viewport_size` alone is NOT enough: that writes the
/// process-wide thread-local signal, which a `runtime_world` effect cannot
/// subscribe to. Author reactivity (`current_breakpoint()`, and everything
/// idea-ui-nav's `AppShell` derives from it) reads the PER-WORLD ctx, so a
/// backend that only writes the shared TLS value leaves every breakpoint
/// reader frozen at the ctx's seed (e.g. a sidebar that never re-pins on
/// resize).
///
/// Capture, don't inject: the caller runs outside `World::enter` (a GLib
/// idle), so the handle is captured at boot and the write stages through
/// it (equality-guarded, routed to its own world) then rides one deduped
/// [`schedule_flush`] — the backend-web resize-listener discipline.
pub(crate) fn forward_viewport(size: runtime_shared::ViewportSize) {
    let Some(sig) = VIEWPORT_SINK.with(|s| s.get()) else {
        return;
    };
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
/// (`runtime_vocabulary::viewport`, "Display scale"). Called at boot and on the host window's `scale-factor` notify (GTK's integer scale).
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

/// True while an app is mounted (`start` ran, `stop` hasn't).
/// Host-integration seam: an embedded renderer mounted INSIDE this app's
/// tree — the wgpu GPU preview (`host_linux_desktop::mount`) — realizes its
/// scene into this SAME world, so the app's existing flush driver commits
/// the embedded app's staged writes with no second driver: one thread, one
/// world, one logical update stream. Mirrors
/// `backend_macos::newcore::mounted_world`.
pub fn mounted_world() -> Option<World> {
    FLUSH_WORLD.with(|w| w.borrow().clone())
}

pub fn is_booted() -> bool {
    FLUSH_WORLD.with(|w| w.borrow().is_some())
}

/// Run `f` with the mounted backend (diagnostics). `None` before
/// [`start`] or after the backend dropped.
pub fn with_backend<R>(f: impl FnOnce(&Rc<RefCell<LinuxBackend>>) -> R) -> Option<R> {
    let rc = BACKEND.with(|b| b.borrow().as_ref().and_then(Weak::upgrade));
    rc.map(|rc| f(&rc))
}

// ===========================================================================
// Flush driver
// ===========================================================================

/// Queue one flush of the mounted world on the framework microtask
/// queue (deduped). Safe to call any time; a no-op before [`start`].
/// With no scheduler installed this runs synchronously (see the module
/// docs' scheduler contract); under a host scheduler it defers to the
/// next microtask drain.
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
/// observe the committed tree before returning cannot ride the async
/// microtask — it flushes before returning instead.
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

/// Run a platform-invoked vocabulary callback with the mounted world
/// ambient (`World::enter`). Same rationale as the wgpu/web glue:
/// virtualizer `mount_item`/`release_item` REALIZE/tear down a row —
/// creation-side work that needs the ambient world. Pre-boot the boot's
/// own `enter` is still ambient, so the bare-call fallback never
/// double-books.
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
// returns, one deduped flush microtask is queued.

/// Wrap a zero-arg author callback (`on_press`, link `on_activate`, …).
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

/// Wrap the app-level keyboard sink: flush after every key delivery and
/// after a focus-loss release burst (both run author listeners). The key
/// outcome passes through untouched.
fn flushing_sink(sink: primitives::key::KeyboardSink) -> primitives::key::KeyboardSink {
    let on_focus_lost = sink.clone();
    primitives::key::KeyboardSink::new(
        move |ev| {
            let outcome = sink.key(ev);
            schedule_flush();
            outcome
        },
        move || {
            on_focus_lost.focus_lost();
            schedule_flush();
        },
    )
}

/// Wrap the app-level pointer sink: flush after every event, lock change
/// and focus-loss release burst (all run author listeners). The outcome
/// passes through untouched.
fn flushing_pointer_sink(
    sink: runtime_shared::pointer_input::PointerSink,
) -> runtime_shared::pointer_input::PointerSink {
    let on_lock = sink.clone();
    let on_focus_lost = sink.clone();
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
            on_focus_lost.focus_lost();
            schedule_flush();
        },
    )
}

// ===========================================================================
// Host + capability-trait impls (the AllCaps bound on register_builtins
// is the compile gate)
// ===========================================================================

// ---------------------------------------------------------------------------
// Host — the structural seam
// ---------------------------------------------------------------------------

impl Host for LinuxBackend {
    type Node = LinuxNode;

    fn insert(&mut self, parent: &mut Self::Node, child: Self::Node) {
        // Our node model tracks children/parent_of for z-order and sticky;
        // the inherent body keeps those tables in sync.
        LinuxBackend::insert(self, parent, child)
    }

    // `insert_many` is deliberately NOT implemented: `Host`'s default
    // N-x-`insert` loop gives the right child order.

    /// Append, ignoring the index. Never reached in practice:
    /// [`supports_splice`](Self::supports_splice) is `false`, so reactive
    /// regions rebuild wholesale under their own anchor and no positional
    /// splice is ever emitted.
    fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, _index: usize) {
        self.insert(parent, child)
    }

    /// A no-op. Only meaningful for splice-capable hosts; this one is
    /// anchored, so the framework never calls it.
    fn remove_child(&mut self, _parent: &Self::Node, _child: &Self::Node) {
        // default: no-op
    }

    fn clear_children(&mut self, node: &Self::Node) {
        // Must also drop our `children` / `parent_of` / sticky entries, not
        // just detach GTK widgets — the inherent body does both.
        LinuxBackend::clear_children(self, node)
    }

    /// The subtree is DISCARDED: free every per-node table entry and Taffy
    /// node it holds. Detach-only `clear_children` cannot do this (a
    /// `LazyPersistent` screen is re-inserted on the same nodes). See
    /// [`LinuxBackend::release_subtree_impl`].
    fn release_subtree(&mut self, node: &Self::Node) {
        LinuxBackend::release_subtree_impl(self, node)
    }

    /// A layout-transparent, click-transparent anchor — see
    /// [`LinuxBackend::create_anchor_impl`]. Also what the default
    /// `create_presence_placeholder` builds, so a presence wrapper is
    /// box-less too.
    fn create_anchor(&mut self) -> Self::Node {
        LinuxBackend::create_anchor_impl(self)
    }

    /// `false` — ANCHORED mode: reactive regions rebuild wholesale under
    /// their own anchor. Flipping it to `true` needs a real positional
    /// `insert_at` / `remove_child` (both are stubs above).
    fn supports_splice(&self) -> bool {
        false
    }
}

// ---------------------------------------------------------------------------
// App environment + lifecycle
// ---------------------------------------------------------------------------

impl caps::AppEnvOps for LinuxBackend {
    fn color_scheme(&self) -> ColorScheme {
        LinuxBackend::color_scheme(self)
    }

    fn platform(&self) -> Platform {
        LinuxBackend::platform(self)
    }

    fn set_app_background(&mut self, color: &runtime_shared::Tokenized<runtime_shared::Color>) {
        LinuxBackend::set_app_background_impl(self, color)
    }

    fn set_keyboard_sink(&mut self, sink: Option<primitives::key::KeyboardSink>) {
        // Dispatch-site glue: the sink runs author listeners, so flush
        // after each delivery (see `flushing_sink`). The native source is
        // a capture-phase key controller on the host window — `app_keys.rs`.
        LinuxBackend::set_keyboard_sink_impl(self, sink.map(flushing_sink))
    }

    fn set_pointer_sink(&mut self, sink: Option<runtime_shared::pointer_input::PointerSink>) {
        // Same dispatch-site glue as the keyboard: every sink call runs
        // author listeners. Native source: `app_pointer.rs`.
        LinuxBackend::set_pointer_sink_impl(self, sink.map(flushing_pointer_sink))
    }

    fn set_pointer_lock(&mut self, locked: bool) {
        // X11 grab + warp; refused (reported `false`) on Wayland — see
        // `x11_lock.rs`. The result arrives from a GLib idle.
        LinuxBackend::set_pointer_lock_impl(self, locked)
    }

    fn set_cursor_hidden(&mut self, hidden: bool) {
        LinuxBackend::set_cursor_hidden_impl(self, hidden)
    }

    /// `open_url`: the desktop's default handler (`xdg-open`, through the
    /// `url-opener` SDK the GPU shell on Linux uses too).
    fn url_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
        Some(Rc::new(url_opener::open))
    }

    /// `set_fullscreen`: `gtk_window_fullscreen` on the host window. GTK
    /// asks the window manager and keeps the request for a window not
    /// shown yet.
    fn fullscreen_setter(&self) -> Option<Rc<dyn Fn(bool)>> {
        let window = self.host_window().clone();
        Some(Rc::new(move |on: bool| {
            if on {
                window.fullscreen();
            } else {
                window.unfullscreen();
            }
        }))
    }
}

impl caps::LifecycleOps for LinuxBackend {
    /// Synchronous layout pass (runtime-server shells). The trait method
    /// takes no size; our inherent pass needs one, so read the host
    /// window's current allocation — the same source `finish` uses. A
    /// degenerate (pre-realize) size is skipped there, so this is safe to
    /// call before the window is mapped.
    fn run_layout(&mut self) {
        let (w, h) = {
            let win = self.host_window();
            (win.width() as f32, win.height() as f32)
        };
        LinuxBackend::run_layout(self, w, h)
    }

    fn finish(&mut self, root: Self::Node) {
        // The inherent pass runs Taffy over our node map, then applies
        // sticky + transforms and publishes the viewport size.
        LinuxBackend::finish(self, root)
    }
}

// ---------------------------------------------------------------------------
// View + input + pressable
// ---------------------------------------------------------------------------

impl caps::ViewOps for LinuxBackend {
    fn create_view(&mut self, _a11y: &AccessibilityProps) -> Self::Node {
        LinuxBackend::create_view(self, _a11y)
    }

    /// Real node handle, NOT the trait's defaulted no-op. `AnimatedValue::
    /// bind` drives every per-frame write through this handle, so leaving
    /// the default in place means the animation clock ticks and nothing
    /// ever paints — the value lands in a handle wired to nowhere.
    fn make_view_handle(&self, node: &Self::Node) -> runtime_shared::ViewHandle {
        LinuxBackend::make_view_handle(self, node)
    }
}

impl caps::InputOps for LinuxBackend {
    fn mark_preserves_focus(&mut self, node: &Self::Node) {
        LinuxBackend::set_preserves_focus(self, node, true)
    }

    fn set_preserves_focus(&mut self, node: &Self::Node, preserve: bool) {
        LinuxBackend::set_preserves_focus(self, node, preserve)
    }

    fn install_touch_handler(&mut self, node: &Self::Node, handler: runtime_shared::TouchHandler) {
        // Dispatch-site glue, same as every other author callback here.
        // These two can't use `flushing0`/`flushing1`: they RETURN a
        // `TouchResponse` the backend acts on, so the wrapper has to
        // forward the value rather than swallow it. Mirrors
        // `MacosBackend::install_touch_handler`.
        let handler: runtime_shared::TouchHandler = {
            let f = handler;
            Rc::new(move |ev| {
                let response = f(ev);
                schedule_flush();
                response
            })
        };
        LinuxBackend::install_touch_handler(self, node, handler)
    }

    fn install_file_drop_handler(
        &mut self,
        node: &Self::Node,
        handler: runtime_shared::FileDropHandler,
    ) {
        let handler: runtime_shared::FileDropHandler = {
            let f = handler;
            Rc::new(move |ev| {
                let response = f(ev);
                schedule_flush();
                response
            })
        };
        LinuxBackend::install_file_drop_handler(self, node, handler)
    }

    /// Author-facing `.on_hover(…)`. The trait default is a NO-OP, so
    /// leaving it unimplemented is invisible: the node renders fine and
    /// the callback simply never fires. See `states.rs`.
    fn install_hover_handler(&mut self, node: &Self::Node, handler: runtime_shared::HoverHandler) {
        let handler: runtime_shared::HoverHandler = {
            let f = handler;
            Rc::new(move |entered| {
                f(entered);
                schedule_flush();
            })
        };
        crate::states::install_hover(&node.widget(), handler)
    }

    /// Author-facing `.on_focus(…)` — keyboard focus-within. See
    /// `states::install_focus_within`.
    fn install_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        let handler: runtime_shared::FocusWithinHandler = {
            let f = handler;
            Rc::new(move |focused| {
                f(focused);
                schedule_flush();
            })
        };
        crate::states::install_focus_within(&node.widget(), handler)
    }

    fn set_focusable(&mut self, node: &Self::Node, focusable: bool) {
        crate::focus_view::set_focusable(node.widget(), focusable)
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
        crate::focus_view::set_key_handlers(node.widget(), down.map(flushing), up.map(flushing))
    }

    fn install_text_handler(&mut self, node: &Self::Node, handler: runtime_shared::TextHandler) {
        let handler: runtime_shared::TextHandler = Rc::new(move |ev: &runtime_shared::TextEvent| {
            handler(ev);
            schedule_flush();
        });
        crate::focus_view::set_text_handler(node.widget(), handler)
    }

    fn install_own_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        let handler: runtime_shared::FocusWithinHandler = Rc::new(move |focused| {
            handler(focused);
            schedule_flush();
        });
        crate::focus_view::set_own_focus_handler(node.widget(), handler)
    }
}

impl caps::PressableOps for LinuxBackend {
    /// `on_press` is the callback the node already holds.
    fn set_pressable_activation(
        &mut self,
        node: &Self::Node,
        _on_press: Rc<dyn Fn()>,
        activation: runtime_shared::PressActivation,
    ) {
        LinuxBackend::set_pressable_activation(self, node, activation)
    }

    /// Real handle, so a `Pressable` can be an overlay's anchor target.
    /// The default returns a NO-OP handle whose `rect()` is the zero rect —
    /// silently pinning every popover anchored to it at the window origin.
    fn make_pressable_handle(&self, node: &Self::Node) -> runtime_shared::PressableHandle {
        crate::handles::make_pressable_handle(self, node)
    }

    fn create_pressable(&mut self, on_click: Rc<dyn Fn()>, _a11y: &AccessibilityProps) -> Self::Node {
        // Wrap the author callback so ONE deduped flush microtask is queued
        // after it returns. Without this the handler mutates its signal and
        // nothing re-renders — the flush is not implicit.
        LinuxBackend::create_pressable(self, flushing0(on_click), _a11y)
    }

    fn create_pressable_on_down(&mut self, on_press: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        // Same flush wrapping as `create_pressable`.
        LinuxBackend::create_pressable_on_down(self, flushing0(on_press), a11y)
    }
}

// ---------------------------------------------------------------------------
// Text + button
// ---------------------------------------------------------------------------

impl caps::TextOps for LinuxBackend {
    fn set_text_selectable(&mut self, node: &Self::Node, selectable: bool) {
        LinuxBackend::set_text_selectable(self, node, selectable)
    }

    fn create_selectable_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        let node = LinuxBackend::create_text(self, content, a11y);
        LinuxBackend::set_text_selectable(self, &node, true);
        node
    }

    fn create_selectable_styled_text(&mut self, runs: &[runtime_shared::TextRun], a11y: &AccessibilityProps) -> Self::Node {
        let node = caps::TextOps::create_styled_text(self, runs, a11y);
        LinuxBackend::set_text_selectable(self, &node, true);
        node
    }

    fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
        Some(crate::text::font_metrics(spec))
    }

    fn create_text(&mut self, content: &str, _a11y: &AccessibilityProps) -> Self::Node {
        LinuxBackend::create_text(self, content, _a11y)
    }

    /// Real text handle — same rationale as `make_view_handle`.
    fn make_text_handle(&self, node: &Self::Node) -> runtime_shared::TextHandle {
        LinuxBackend::make_text_handle(self, node)
    }

    fn update_text(&mut self, node: &Self::Node, content: &str) {
        LinuxBackend::update_text(self, node, content)
    }

    /// The plain text node (wrap, default paint, measure fn), then the
    /// runs as Pango attribute ranges over its paint (`text::set_runs`).
    /// `apply_style` re-lays the runs over each new paint.
    fn create_styled_text(&mut self, runs: &[runtime_shared::TextRun], a11y: &AccessibilityProps) -> Self::Node {
        let node = LinuxBackend::create_text(self, "", a11y);
        self.set_label_runs(&node, runs);
        node
    }

    fn update_styled_text(&mut self, node: &Self::Node, runs: &[runtime_shared::TextRun]) {
        self.set_label_runs(node, runs);
        // New runs can wrap to a different height; Taffy re-measures only a
        // dirty node.
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            self.layout.mark_dirty(layout);
        }
    }

    fn set_text_link_handler(&mut self, node: &Self::Node, on_activate: Rc<dyn Fn(&str)>) {
        if let Some(label) = node.widget.downcast_ref::<gtk4::Label>() {
            crate::text::connect_links(label, on_activate);
        }
    }
}

impl LinuxBackend {
    /// Show `runs` in a text node's label over the node's current paint.
    fn set_label_runs(&mut self, node: &LinuxNode, runs: &[runtime_shared::TextRun]) {
        let Some(label) = node.widget.downcast_ref::<gtk4::Label>() else { return };
        let paint = self.nodes.get(&node.id).map(|s| s.text.clone()).unwrap_or_default();
        crate::text::set_runs(label, runs, &paint);
    }
}

impl caps::ButtonOps for LinuxBackend {
    fn update_button_icons(
        &mut self,
        node: &Self::Node,
        leading: Option<&runtime_shared::primitives::icon::IconData>,
        trailing: Option<&runtime_shared::primitives::icon::IconData>,
    ) {
        LinuxBackend::update_button_icons(self, node, leading, trailing)
    }

    /// Real handle, so a `Button` can be an overlay's anchor target — the
    /// `bind_to` in `Popover(target = AnchorTarget::from(trigger))`. Without
    /// this the default no-op handle reports a zero rect and the popover
    /// renders in the top-left corner instead of at its trigger.
    fn make_button_handle(&self, node: &Self::Node) -> runtime_shared::ButtonHandle {
        crate::handles::make_button_handle(self, node)
    }

    fn create_button(
        &mut self,
        label: &str,
        on_click: &Action,
        leading_icon: Option<&primitives::icon::IconData>,
        trailing_icon: Option<&primitives::icon::IconData>,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Wrap the author callback so ONE deduped flush microtask is queued
        // after it returns. Without this the handler mutates its signal and
        // nothing re-renders — the flush is not implicit.
        let on_click = Action { fire: flushing0(on_click.fire.clone()), ..on_click.clone() };
        LinuxBackend::create_button(self, label, &on_click, leading_icon, trailing_icon, _a11y)
    }

    fn update_button_label(&mut self, node: &Self::Node, label: &str) {
        LinuxBackend::update_button_label(self, node, label)
    }
}

// ---------------------------------------------------------------------------
// Image + icon + link
// ---------------------------------------------------------------------------

impl caps::ImageOps for LinuxBackend {
    fn update_image_src(&mut self, node: &Self::Node, src: &str) {
        // Real GTK body; the caps default here is a silent no-op.
        LinuxBackend::update_image_src(self, node, src)
    }

    /// The author's intrinsic size lays the image out before it decodes
    /// (`LayoutTree::set_image_size_hint`); the other hints are web-only.
    fn update_image_hints(&mut self, node: &Self::Node, hints: &runtime_shared::ImageHints) {
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            self.layout.set_image_size_hint(layout, hints.size.map(|s| (s.width, s.height)));
        }
    }

    fn update_image_alt(&mut self, node: &Self::Node, alt: Option<&str>) {
        // Real GTK body; the caps default here is a silent no-op.
        LinuxBackend::update_image_alt(self, node, alt)
    }
    fn create_image(
        &mut self,
        _src: &str,
        _alt: Option<&str>,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        LinuxBackend::create_image(self, _src, _alt, _a11y)
    }

    // Both of these are DEFAULTED no-ops on the trait; without these
    // overrides an author's `Image(on_load = …, on_error = …)` never fires
    // and an app's "couldn't load" fallback never renders. See `crate::image`.
    fn install_image_load_handler(
        &mut self,
        node: &Self::Node,
        handler: runtime_shared::primitives::image::ImageLoadHandler,
    ) {
        // Dispatch-site glue: the completion runs author code, which must
        // be followed by one deduped flush.
        let handler: runtime_shared::primitives::image::ImageLoadHandler = {
            let f = handler;
            Rc::new(move |ev| {
                f(ev);
                schedule_flush();
            })
        };
        LinuxBackend::install_image_load_handler(self, node, handler)
    }

    fn install_image_error_handler(
        &mut self,
        node: &Self::Node,
        handler: runtime_shared::primitives::image::ImageErrorHandler,
    ) {
        LinuxBackend::install_image_error_handler(self, node, flushing0(handler))
    }
}

impl caps::IconOps for LinuxBackend {
    fn update_icon_color(&mut self, node: &Self::Node, color: &Color) {
        // Real GTK body; the caps default here is a silent no-op.
        LinuxBackend::update_icon_color(self, node, color)
    }

    fn update_icon_data(&mut self, node: &Self::Node, data: &primitives::icon::IconData) {
        // Real GTK body; the caps default here is a silent no-op.
        LinuxBackend::update_icon_data(self, node, data)
    }
    fn create_icon(
        &mut self,
        _data: &runtime_shared::primitives::icon::IconData,
        _color: Option<&Color>,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        LinuxBackend::create_icon(self, _data, _color, _a11y)
    }
}

impl caps::LinkOps for LinuxBackend {
    /// A desktop window has no new tab, as at creation.
    fn update_link_new_tab(&mut self, _node: &Self::Node, _new_tab: bool) {}

    fn create_link(
        &mut self,
        config: runtime_shared::primitives::link::LinkConfig,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Wrap `on_activate` so ONE deduped flush microtask is queued after
        // it returns — the same treatment every other interactive cap here
        // gives its callback (pressable, button, text_input, toggle, slider,
        // portal on_dismiss).
        //
        // Bug this prevents ("links do nothing"): for an in-app link the
        // framework wraps navigator push/replace dispatch in `on_activate`,
        // so a raw delegation STAGES the route write and nothing commits it
        // — the click lands, the route signal changes, the screen never
        // re-renders.
        let config = runtime_shared::primitives::link::LinkConfig {
            on_activate: flushing0(config.on_activate.clone()),
            ..config
        };
        LinuxBackend::create_link(self, config, a11y)
    }
}

// ---------------------------------------------------------------------------
// Form widgets
// ---------------------------------------------------------------------------

impl caps::TextInputOps for LinuxBackend {
    fn update_text_area_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        LinuxBackend::update_text_area_placeholder(self, node, placeholder)
    }

    fn update_text_area_layout(&mut self, node: &Self::Node, wrap: bool, min_rows: Option<u32>, max_rows: Option<u32>) {
        LinuxBackend::update_text_area_layout(self, node, wrap, min_rows, max_rows)
    }

    fn create_text_input(
        &mut self,
        initial_value: &str,
        _placeholder: Option<&str>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        on_blur: Option<primitives::text_input::BlurHandler>,
        secure: bool,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Flush after each author callback (see `flushing0`). `on_blur` is a
        // BlurHandler, not an Rc<dyn Fn()>, so it is left unwrapped.
        LinuxBackend::create_text_input(self, initial_value, _placeholder, flushing1(on_change), on_key_down.map(flushing_key), on_blur, secure, _a11y)
    }

    fn update_text_input_secure(&mut self, node: &Self::Node, secure: bool) {
        LinuxBackend::update_text_input_secure(self, node, secure)
    }

    // The three below are easy to forget, and forgetting them is SILENT: the
    // trait's defaults are no-ops, so a missing forward looks exactly like a
    // backend that chose not to support the capability. That is how a
    // `value`-bound input ended up never following its signal on this backend.
    /// Real handle: `focus()`, `blur()`, `select_all()`, `insert_text()`.
    /// The default is a NO-OP handle, which also silently disables the robot's
    /// focus/blur verbs on this backend.
    fn make_text_input_handle(
        &self,
        node: &Self::Node,
    ) -> runtime_shared::primitives::text_input::TextInputHandle {
        crate::handles::make_text_input_handle(self, node)
    }

    fn update_text_input_value(&mut self, node: &Self::Node, value: &str) {
        LinuxBackend::update_text_input_value(self, node, value)
    }

    fn update_text_input_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        LinuxBackend::update_text_input_placeholder(self, node, placeholder)
    }

    fn set_text_input_focus_handler(&mut self, node: &Self::Node, handler: Rc<dyn Fn(bool)>) {
        LinuxBackend::set_text_input_focus_handler(self, node, flushing1(handler))
    }

    fn create_text_area(
        &mut self,
        initial_value: &str,
        _placeholder: Option<&str>,
        _wrap: bool,
        _min_rows: Option<u32>,
        _max_rows: Option<u32>,
        on_change: Rc<dyn Fn(String)>,
        on_key_down: Option<primitives::key::KeyDownHandler>,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Flush after each author callback (see `flushing0`). `on_blur` is a
        // BlurHandler, not an Rc<dyn Fn()>, so it is left unwrapped.
        LinuxBackend::create_text_area(self, initial_value, _placeholder, _wrap, _min_rows, _max_rows, flushing1(on_change), on_key_down.map(flushing_key), _a11y)
    }

    // Both override the trait's SILENT no-op defaults (see the note above
    // `make_text_input_handle`): without them a `value`-bound text area
    // never follows its signal, and its handle / `autofocus` do nothing.
    fn update_text_area_value(&mut self, node: &Self::Node, value: &str) {
        LinuxBackend::update_text_area_value(self, node, value)
    }

    fn set_text_area_selection_listener(&mut self, node: &Self::Node, listener: Rc<dyn Fn(usize, usize)>) {
        let listener: Rc<dyn Fn(usize, usize)> = Rc::new(move |a, b| {
            listener(a, b);
            schedule_flush();
        });
        crate::handles::watch_text_area_selection(node, listener);
    }

    fn make_text_area_handle(
        &self,
        node: &Self::Node,
    ) -> runtime_shared::primitives::text_area::TextAreaHandle {
        crate::handles::make_text_area_handle(self, node)
    }
}

impl caps::ToggleOps for LinuxBackend {
    fn create_toggle(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Wrap the author callback so ONE deduped flush microtask is queued
        // after it returns. Without this the handler mutates its signal and
        // nothing re-renders — the flush is not implicit.
        LinuxBackend::create_toggle(self, initial_value, flushing1(on_change), _a11y)
    }

    /// Overrides the trait's silent no-op: without it a `value`-bound
    /// switch never follows its signal.
    fn update_toggle_value(&mut self, node: &Self::Node, value: bool) {
        LinuxBackend::update_toggle_value(self, node, value)
    }
}

impl caps::SliderOps for LinuxBackend {
    fn update_slider_range(&mut self, node: &Self::Node, min: f32, max: f32, step: Option<f32>) {
        LinuxBackend::update_slider_range(self, node, min, max, step)
    }

    fn create_slider(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        _step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Wrap the author callback so ONE deduped flush microtask is queued
        // after it returns. Without this the handler mutates its signal and
        // nothing re-renders — the flush is not implicit.
        LinuxBackend::create_slider(self, initial_value, min, max, _step, flushing1(on_change), _a11y)
    }

    /// Overrides the trait's silent no-op: without it a `value`-bound
    /// slider never follows its signal.
    fn update_slider_value(&mut self, node: &Self::Node, value: f32) {
        LinuxBackend::update_slider_value(self, node, value)
    }
}

impl caps::ActivityIndicatorOps for LinuxBackend {
    fn update_activity_indicator_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        LinuxBackend::update_activity_indicator_color(self, node, color)
    }

    fn create_activity_indicator(
        &mut self,
        _size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
        _color: Option<&Color>,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        LinuxBackend::create_activity_indicator(self, _size, _color, _a11y)
    }

    fn update_activity_indicator_size(
        &mut self,
        node: &Self::Node,
        size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        LinuxBackend::update_activity_indicator_size(self, node, size)
    }
}

// ---------------------------------------------------------------------------
// Scroll + safe area + virtualizer
// ---------------------------------------------------------------------------

impl caps::ScrollOps for LinuxBackend {
    fn update_scroll_end_threshold(&mut self, node: &Self::Node, px: f32) {
        LinuxBackend::update_scroll_end_threshold(self, node, px)
    }

    /// The `ScrolledWindow`'s adjustment values; `(0, 0)` for a node that
    /// isn't one. Read by the robot's scroll state and the navigator's
    /// scroll snapshot.
    fn node_scroll(&self, node: &Self::Node) -> (f32, f32) {
        match node.widget().downcast_ref::<gtk4::ScrolledWindow>() {
            Some(sw) => (sw.hadjustment().value() as f32, sw.vadjustment().value() as f32),
            None => (0.0, 0.0),
        }
    }

    /// Set the `ScrolledWindow`'s adjustments, clamped to their range (the
    /// navigator's scroll restore). A no-op on any other node.
    fn set_node_scroll(&mut self, node: &Self::Node, x: f32, y: f32) {
        let Some(sw) = node.widget().downcast_ref::<gtk4::ScrolledWindow>() else { return };
        for (adj, v) in [(sw.hadjustment(), x), (sw.vadjustment(), y)] {
            adj.set_value((v as f64).clamp(adj.lower(), (adj.upper() - adj.page_size()).max(adj.lower())));
        }
        // The scroller's own `value-changed` sticky hook can't run here:
        // it re-borrows the backend, which the caller holds as `&mut self`.
        // Re-pin directly so a programmatic scroll (the navigator's scroll
        // restore) moves sticky children like a user scroll does.
        self.update_sticky(Some(node.id), false);
    }

    /// Watches the axis the framework names (`horizontal` =
    /// `ScrollAxis::end_axis_is_horizontal`); `on_end` is a dispatch site.
    fn observe_scroll_end(&mut self, node: &Self::Node, horizontal: bool, threshold: f32, on_end: Rc<dyn Fn()>) {
        LinuxBackend::observe_scroll_end(self, node, horizontal, threshold, flushing0(on_end))
    }

    fn create_scroll_view(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        //
        // `on_scroll` needs the flush wrapper like every other author
        // callback: a scroll-spy (the docs/website table of contents is
        // exactly this) writes the active-section signal from here, and
        // unwrapped that write stages and never commits — the TOC would
        // track internally and never repaint. Two args, so neither
        // `flushing0` nor `flushing1` fits; the flush microtask is
        // deduped, so a scroll burst still costs one commit. Mirrors
        // `MacosBackend::create_scroll_view`.
        let on_scroll = on_scroll.map(|f| -> Rc<dyn Fn(f32, f32)> {
            Rc::new(move |x, y| {
                f(x, y);
                schedule_flush();
            })
        });
        LinuxBackend::create_scroll_view(self, axis, on_scroll, _a11y)
    }

    /// Real scroll handle — same trap as `make_view_handle`: the trait
    /// default hands back a no-op, so imperative scrolling and
    /// scroll-position reads would silently do nothing.
    fn make_scroll_view_handle(
        &self,
        node: &Self::Node,
    ) -> runtime_shared::primitives::scroll_view::ScrollViewHandle {
        LinuxBackend::make_scroll_view_handle(self, node)
    }
}

impl caps::SafeAreaOps for LinuxBackend {
    /// No soft keyboard to avoid.
    fn update_keyboard_avoiding(&mut self, _node: &Self::Node, _avoid: runtime_shared::KeyboardAvoid) {}
}

// No two-axis grid engine on this backend yet; every `GridOps`
// method defaults, so `virtual_grid` reports itself as an
// unsupported primitive instead of silently rendering nothing.
impl caps::GridOps for LinuxBackend {}

impl caps::VirtualizerOps for LinuxBackend {
    fn update_virtualizer_layout(
        &mut self,
        node: &Self::Node,
        overscan: f32,
        layout: runtime_shared::primitives::virtualizer::VirtualLayout,
    ) {
        LinuxBackend::update_virtualizer_layout(self, node, overscan, layout)
    }

    fn update_virtualizer_start_threshold(&mut self, node: &Self::Node, px: f32) {
        LinuxBackend::update_virtualizer_start_threshold(self, node, px)
    }

    fn virtualizer_data_changed(&mut self, node: &Self::Node) {
        // Real GTK body; the caps default here is a silent no-op.
        LinuxBackend::virtualizer_data_changed(self, node)
    }

    fn release_virtualizer(&mut self, node: &Self::Node) {
        // Real GTK body; the caps default here is a silent no-op.
        LinuxBackend::release_virtualizer(self, node)
    }

    fn configure_virtualizer_anchor(
        &mut self,
        node: &Self::Node,
        mut anchor: primitives::virtualizer_anchor::VirtualizerAnchor,
    ) {
        // Dispatch-site glue, as for `on_scroll`: the observers run author
        // code that stages writes.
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
        LinuxBackend::configure_virtualizer_anchor(self, node, anchor)
    }

    fn set_virtualizer_content_inset(
        &mut self,
        node: &Self::Node,
        inset: primitives::virtualizer::ContentInset,
    ) {
        crate::virtualizer::set_content_inset(node.id, inset)
    }

    fn make_virtualizer_handle(&self, node: &Self::Node) -> primitives::virtualizer::VirtualizerHandle {
        LinuxBackend::make_virtualizer_handle(self, node)
    }
    fn create_virtualizer(
        &mut self,
        callbacks: VirtualizerCallbacks<Self::Node>,
        _overscan: f32,
        _layout: primitives::virtualizer::VirtualLayout,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Rows are REALIZED and torn down here, which is creation-side work:
        // it needs the mounted world ambient (`World::enter`), and it must
        // queue a flush afterwards like any other author callback. The
        // wrapped callbacks are what the GTK body receives.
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
        LinuxBackend::create_virtualizer(self, callbacks, _overscan, _layout, _a11y)
    }
}

// ---------------------------------------------------------------------------
// Graphics + portal + presence + navigator
// ---------------------------------------------------------------------------

impl caps::GraphicsOps for LinuxBackend {
    fn create_graphics(
        &mut self,
        on_ready: primitives::graphics::OnReady,
        on_resize: primitives::graphics::OnResize,
        on_lost: primitives::graphics::OnLost,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        LinuxBackend::create_graphics(self, on_ready, on_resize, on_lost, _a11y)
    }
}

impl caps::PortalOps for LinuxBackend {
    fn update_portal_target(&mut self, node: &Self::Node, target: runtime_shared::primitives::portal::PortalTarget) {
        LinuxBackend::update_portal_target(self, node, target)
    }

    fn update_portal_trap_focus(&mut self, node: &Self::Node, trap: bool) {
        LinuxBackend::update_portal_trap_focus(self, node, trap)
    }

    fn release_portal(&mut self, node: &Self::Node) {
        // Real GTK body; the caps default here is a silent no-op.
        LinuxBackend::release_portal(self, node)
    }

    fn set_portal_hidden(&mut self, node: &Self::Node, hidden: bool) {
        // Real GTK body; the caps default here is a silent no-op.
        LinuxBackend::set_portal_hidden(self, node, hidden)
    }

    fn portal_focus_release(&self, node: &Self::Node) -> Option<Box<dyn FnOnce()>> {
        Some(LinuxBackend::portal_focus_release(self, node))
    }
    fn create_portal(
        &mut self,
        _target: primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        _trap_focus: bool,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Wrap the author callback so ONE deduped flush microtask is queued
        // after it returns. Without this the handler mutates its signal and
        // nothing re-renders — the flush is not implicit.
        LinuxBackend::create_portal(self, _target, on_dismiss.map(flushing0), _trap_focus, _a11y)
    }
}

impl caps::PresenceOps for LinuxBackend {}

impl caps::NavigatorOps for LinuxBackend {}

// ---------------------------------------------------------------------------
// External + document
// ---------------------------------------------------------------------------

impl caps::ExternalOps for LinuxBackend {
    fn create_external(
        &mut self,
        _type_id: std::any::TypeId,
        type_name: &'static str,
        _payload: &Rc<dyn std::any::Any>,
        _a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Third-party primitives register a scene-`Registry` handler and
        // never reach this method — `create_external` only serves
        // `missing_primitive_placeholder`, so a labeled placeholder is the
        // whole contract.
        self.placeholder(&format!(
            "External \"{type_name}\" not registered on Linux backend"
        ))
    }
}

impl caps::DocumentOps for LinuxBackend {}

// ---------------------------------------------------------------------------
// Style + assets
// ---------------------------------------------------------------------------

impl caps::StyleOps for LinuxBackend {
    fn apply_style(&mut self, _node: &Self::Node, _style: &Rc<StyleRules>) {
        LinuxBackend::apply_style(self, _node, _style)
    }

    /// Drive `hover` / `pressed` / `focused` style variants from real GTK
    /// input.
    ///
    /// `handles_states_natively()` is `false` here (the trait default,
    /// and the right answer for GTK — there are no CSS pseudo-classes to
    /// hand states off to), which selects the EVENT-DRIVEN path: the
    /// framework hands us a setter and this backend is responsible for
    /// calling it. The default body is a no-op, so leaving it
    /// unimplemented compiles, renders every base style correctly, and
    /// silently lights no variant at all — every hover highlight, press
    /// feedback and focus ring in idea-ui was dead on Linux. See
    /// `states.rs` for the event mapping.
    fn attach_states(
        &mut self,
        node: &Self::Node,
        setter: Rc<dyn Fn(runtime_shared::StateBits, bool)>,
    ) {
        // Dispatch-site glue: flipping a state bit stages the re-resolve;
        // on native this IS the live state path, so it needs the flush
        // like any other author-visible write. Mirrors macOS.
        let setter: Rc<dyn Fn(runtime_shared::StateBits, bool)> = {
            let f = setter;
            Rc::new(move |bits, on| {
                f(bits, on);
                schedule_flush();
            })
        };
        let installed = crate::states::attach(&node.widget(), setter);
        // Replacing an existing entry detaches the old controllers first,
        // so a re-attach on the same node can't stack duplicates.
        if let Some(prev) = self.state_controllers.insert(node.id(), installed) {
            prev.detach(&node.widget());
        }
    }

    /// Native inert state for the `disabled` prop. The trait's no-op
    /// default would leave a disabled field focusable and typeable. See
    /// the inherent `LinuxBackend::set_disabled`.
    fn set_disabled(&mut self, node: &Self::Node, disabled: bool) {
        LinuxBackend::set_disabled(self, node, disabled)
    }

    /// Release the state controllers when the node's style scope tears
    /// down. NOT optional: the setter writes a signal owned by that
    /// scope, and GTK emits `focus-leave` while the framework unparents a
    /// focused widget — i.e. AFTER the scope can already be gone. Writing
    /// through the freed slot panics inside a GObject signal trampoline,
    /// which cannot unwind, so it aborts the process rather than
    /// surfacing as a panic. See `states.rs`.
    fn on_node_unstyled(&mut self, node: &Self::Node) {
        if let Some(installed) = self.state_controllers.remove(&node.id()) {
            installed.detach(&node.widget());
        }
        // Same reason, for the controllers the `text_input` path attaches.
        LinuxBackend::detach_input_controllers(self, node.id(), &node.widget());
    }
}

impl caps::AssetOps for LinuxBackend {
    fn register_asset(&mut self, id: AssetId, kind: AssetTag, source: &AssetSource) {
        LinuxBackend::register_asset(self, id, kind, source)
    }

    fn register_typeface(
        &mut self,
        id: TypefaceId,
        family_name: &str,
        faces: &[TypefaceFace],
        fallback: SystemFallback,
    ) {
        LinuxBackend::register_typeface(self, id, family_name, faces, fallback)
    }
}

// ---------------------------------------------------------------------------
// A11y + animation + introspection
// ---------------------------------------------------------------------------

impl caps::A11yOps for LinuxBackend {
    fn update_accessibility(
        &mut self,
        node: &Self::Node,
        a11y: &AccessibilityProps,
        _inferred_role: Option<runtime_shared::accessibility::Role>,
    ) {
        crate::apply_pressable_a11y(&node.widget, a11y);
    }
}

impl caps::AnimationOps for LinuxBackend {
    // The trait defaults are no-ops: without these overrides every
    // per-frame animation write is silently discarded, and content that
    // animates opacity/transform in stays at its initial (invisible) state
    // on a correct layout tree.
    fn set_animated_f32(&mut self, node: &Self::Node, prop: AnimProp, value: f32) {
        LinuxBackend::set_animated_f32(self, node, prop, value)
    }

    fn set_animated_color(&mut self, node: &Self::Node, prop: AnimProp, value: [f32; 4]) {
        LinuxBackend::set_animated_color(self, node, prop, value)
    }
}

// The trait's bodies all default to `None` / "unsupported"; without this
// impl the Robot surface is dark (`get_frame` / `get_absolute_frame` return
// nothing, `screenshot` reports "not supported") — an agent could drive a
// GTK app but never see or measure it.
// EVERY method here is behind `robot`. This whole trait is the DIAGNOSTIC
// surface — the robot bridge's `get_frame` / `get_absolute_frame` /
// `introspect_native` / `screenshot` verbs — and a shipped app must not carry
// it. With the feature off the trait's own defaults apply (`None`,
// `supports_* -> false`), which is the honest answer for a build that cannot
// serve them.
//
// The geometry helpers themselves (`node_frame` / `node_absolute_frame`) are
// NOT gated, and must not be: `ViewHandle::absolute_frame()` is a production
// author API reached through `handles.rs`, and real apps do real layout maths
// with it — the docs app's and the website's "On this page" scroll-spy both
// compare a section's absolute frame against the scroll viewport on every
// scroll event. Gating the helpers would break a shipping feature; gating this
// trait only removes the bridge's access to them.
/// Opacity at or below which a widget counts as invisible (`is_shown`) —
/// the painted backends' hit-test bar (`effective_opacity() <= 0.003`).
#[cfg(feature = "robot")]
const TRANSPARENT_ALPHA: f64 = 0.003;

impl caps::IntrospectionOps for LinuxBackend {
    #[cfg(feature = "robot")]
    fn style_transition_active(&self, node: &Self::Node) -> bool {
        self.transform_tweens.borrow().contains(&node.id())
    }

    #[cfg(feature = "robot")]
    fn frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        self.node_frame(node.id())
            .map(|(x, y, width, height)| ViewportRect { x, y, width, height })
    }

    // In every build: in-page anchors (`nav_anchor`) measure with it.
    fn absolute_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        self.node_absolute_frame(node.id())
            .map(|(x, y, width, height)| ViewportRect { x, y, width, height })
    }

    // `device_frame` (physical screen pixels, for OS-level input
    // injection) stays at the trait default `None` DELIBERATELY. A Wayland
    // client is not told where the compositor placed its surface — there
    // is no `wl_surface` → screen-origin query — so any number here would
    // be a guess that silently misaims injected clicks. Reporting `None`
    // makes callers fall back to widget-relative injection, which this
    // backend does support.

    /// GTK shows the widget: `is_drawable` (visible and mapped — so every
    /// ancestor is too, and it is in a realized window) and not faded out
    /// (the product of `opacity` up the parent chain above ~0).
    #[cfg(feature = "robot")]
    fn is_shown(&self, node: &Self::Node) -> Option<bool> {
        let widget = node.widget();
        if !widget.is_drawable() {
            return Some(false);
        }
        let mut alpha = 1.0f64;
        let mut cur = Some(widget.clone());
        while let Some(w) = cur {
            alpha *= w.opacity();
            cur = w.parent();
        }
        Some(alpha > TRANSPARENT_ALPHA)
    }

    /// The window's focus widget is the node or inside it (a `GtkEntry`
    /// edits through its internal `GtkText`, a `text_area`'s `TextView`
    /// sits in a `ScrolledWindow`). Read from the window's own focus
    /// widget, which GTK keeps while the window is inactive — the
    /// `EventControllerFocus` notifier only fires while it is active.
    #[cfg(feature = "robot")]
    fn is_focused(&self, node: &Self::Node) -> Option<bool> {
        let widget = node.widget();
        let Some(root) = widget.root() else {
            return Some(false);
        };
        Some(gtk4::prelude::RootExt::focus(&root).is_some_and(|f| &f == widget || f.is_ancestor(widget)))
    }

    /// GTK's own Tab traversal: `move-focus` on the window, the signal the
    /// window's Tab / Shift+Tab bindings emit. GtkWindow's handler walks
    /// the focus chain (`gtk_widget_child_focus`) — exactly what a user's
    /// Tab does, including keeping focus on the last focusable widget when
    /// there is nothing further (GTK4 does not wrap). GTK4 has no
    /// public way to synthesize the key event itself, so this is the path
    /// just below it.
    #[cfg(feature = "robot")]
    fn move_focus(&self, node: &Self::Node, forward: bool) -> Option<caps::NativeInjection> {
        let window = node.widget().root()?.downcast::<gtk4::Window>().ok()?;
        let direction = if forward { gtk4::DirectionType::TabForward } else { gtk4::DirectionType::TabBackward };
        Some(Box::new(move || {
            window.emit_move_focus(direction);
            Ok(())
        }))
    }

    /// A `ScrolledWindow` (`scroll_view`, a virtualizer) scrolls its
    /// children into view; an `IdealystView` whose snapshot pushes a clip
    /// (`PaintModel::clips`) cuts them.
    #[cfg(feature = "robot")]
    fn content_clip(&self, node: &Self::Node) -> Option<caps::ContentClip> {
        let widget = node.widget();
        Some(if widget.is::<gtk4::ScrolledWindow>() {
            caps::ContentClip::Scroll
        } else if widget.downcast_ref::<crate::view::IdealystView>().is_some_and(|v| v.paint_model().clips()) {
            caps::ContentClip::Hidden
        } else {
            caps::ContentClip::Visible
        })
    }

    /// A `ScrolledWindow`'s adjustments: value, and upper less page size.
    /// Moving one goes through its `scroll_view` handle (the backend's own
    /// write needs `&mut self` to re-pin sticky children).
    #[cfg(feature = "robot")]
    fn scroll_port(&self, node: &Self::Node, target: caps::ScrollTarget) -> Option<caps::ScrollPort> {
        if target != caps::ScrollTarget::Node {
            return None;
        }
        let sw = node.widget().downcast_ref::<gtk4::ScrolledWindow>()?.clone();
        let (h, v) = (sw.hadjustment(), sw.vadjustment());
        let max = |a: &gtk4::Adjustment| (a.upper() - a.page_size() - a.lower()).max(0.0) as f32;
        Some(caps::ScrollPort { x: h.value() as f32, y: v.value() as f32, max_x: max(&h), max_y: max(&v), port: None })
    }

    /// The robot's `set_viewport`. GTK4 has no `gtk_window_resize`; a
    /// mapped window follows a new default size (the GTK4 migration
    /// guide's replacement). The default size covers the whole window —
    /// a client-side title bar included — so the part that is not the
    /// framework root (the viewport) is measured off the live window and
    /// added back. The new allocation reaches `run_layout`, which publishes
    /// the viewport as for any resize. A maximized or full-screen window
    /// ignores its default size, so that is an error rather than a wait
    /// that can never end.
    #[cfg(feature = "robot")]
    fn resize_window(&self, node: &Self::Node, width: f32, height: f32) -> Option<caps::NativeInjection> {
        let window = node.widget().root()?.downcast::<gtk4::Window>().ok()?;
        let content = window.child()?;
        Some(Box::new(move || {
            if window.is_maximized() || window.is_fullscreen() {
                return Err("the window is maximized or full screen".into());
            }
            let extra_w = (window.width() - content.width()).max(0);
            let extra_h = (window.height() - content.height()).max(0);
            window.set_default_size(width.round() as i32 + extra_w, height.round() as i32 + extra_h);
            Ok(())
        }))
    }

    #[cfg(feature = "robot")]
    fn supports_native_introspection(&self) -> bool {
        LinuxBackend::supports_native_introspection_impl(self)
    }

    #[cfg(feature = "robot")]
    fn introspect_native(&self, node: &Self::Node) -> Option<NativeNode> {
        LinuxBackend::introspect_native_impl(self, node.id())
    }

    #[cfg(feature = "robot")]
    fn note_introspection_root(&self, node: &Self::Node) {
        LinuxBackend::note_introspection_root_impl(self, node.widget())
    }

    #[cfg(feature = "robot")]
    fn supports_screenshot(&self) -> bool {
        LinuxBackend::supports_screenshot_impl(self)
    }

    #[cfg(feature = "robot")]
    fn capture_screenshot(&self, done: Box<dyn FnOnce(Result<Screenshot, String>)>) {
        LinuxBackend::capture_screenshot_impl(self, done)
    }
}

// ---------------------------------------------------------------------------
// Batch + wire bindings
// ---------------------------------------------------------------------------

impl caps::BatchOps for LinuxBackend {}

impl caps::WireBindingOps for LinuxBackend {}
