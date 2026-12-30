//! The macOS backend's scene front: boot path, flush driver, and the
//! [`runtime_scene::Host`] + capability-trait (`runtime_vocabulary::caps`)
//! impls on [`MacosBackend`].
//!
//! Every trait method delegates to an inherent `*_impl` method in `imp/`,
//! where the AppKit mechanism lives (NSView creation, Taffy layout, style
//! translation, transitions, virtualizer cells). This module adds only the
//! dispatch-site flush glue on top. `backend-web/src/newcore.rs` and
//! `backend-ios-mobile/src/newcore.rs` are the same shape; keep them in sync.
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
//! | `VirtualizerOps` | mount / release / measured-size wrapped; mount/release also enter the world |
//! | `NavigatorOps` | host callbacks deliberately NOT wrapped — see impl |
//! | `DocumentOps` | web-flavored methods (`create_element`, `attach_html_*`, `register_raw_css`) take the trait-default no-ops |
//! | `StyleOps` | class minting returns the trait-default `None`, so the vocabulary's `attach_style` takes the `apply_styled_variants` path; `attach_states` setter wrapped. See *Styling* below. |
//! | `WireBindingOps` | wire-recorder no-ops on this backend |
//!
//! # Styling note
//!
//! On this backend `mint_style_class` / `mint_class_for_app` /
//! `supports_js_class_bindings` all take the trait-default path (`None` /
//! `false`): macOS styles are applied per-node via
//! `apply_style`/`apply_styled_variants` and re-fired through the
//! theme-cohort driver on token updates
//! (`token_updates_propagate_via_cascade` is `false`, so cohort fan-out —
//! not CSS cascade — is the token-update mechanism). Any style engine
//! must keep driving the cohort re-apply path on native.
//!
//! # Boot path — [`start`]
//!
//! Client-render-only mount of a `runtime_scene::Element` tree against
//! live AppKit through the registry. Unlike web (where the browser is the
//! host and `backend_web::newcore::start` owns the whole boot), macOS
//! splits host duties: `host-appkit` owns NSApplication/NSWindow and the
//! content-view handoff (`create_host_root` → `setContentView` →
//! `set_host_root`), and THIS function owns everything from "backend is
//! wired to a window" onward. `host_appkit::run` is the all-in-one entry
//! apps call; it constructs the backend and then calls [`start`].
//!
//! Sequence:
//!
//! 1. Install the default monotonic time source (the macOS analogue of
//!    web `start_in`'s `install_time_source` — without it the animation
//!    clock and `PhaseTimer` read 0), then
//!    `runtime_vocabulary::backend::install_env_services` for the
//!    ambient environment reads (current platform, color scheme, URL
//!    opener, full-screen setter, AX announcer). Both precede the
//!    build — a component body may read `platform()` while constructing.
//! 2. `Registry` (`register_builtins` + the `register` seam) + `World` +
//!    `world.enter(realize)`.
//! 3. `runtime_shared::scheduling::drain_buffered_microtasks()` — the host
//!    opened a mount-buffering window (`begin_mount_buffering`) before
//!    calling in, so microtasks scheduled during the build (deferred
//!    chrome, follow-up layout passes) run HERE, synchronously, before
//!    `finish` — landing in the first layout/paint instead of a run-loop
//!    turn after it (see `backend_apple_core::scheduler::MOUNT_BUFFER`).
//!    A [`schedule_flush`] issued during the window also buffers and
//!    therefore commits inside this drain — staged writes cannot leak
//!    past the first paint.
//! 4. `finish(root)` — parents the single root NSView into the host root
//!    (`addSubview`) and runs the first Taffy layout pass. `finish` is
//!    called with the backend `RefCell` borrowed and defers its
//!    viewport-signal mirror to a microtask for that reason — do not
//!    drain microtasks while the borrow is held.
//! 5. `world.flush()` — commit anything staged during mount (ref-fill
//!    callbacks, handler setup) before the first paint.
//! 6. Install the flush driver (the `backend-apple-core` post-dispatch
//!    hook), retain `{Realized, backend, registry, world}` in the
//!    returned [`NewCoreApp`]. The host closes the buffering window
//!    (`end_mount_buffering`) after this returns — leftover microtasks
//!    (e.g. `finish`'s viewport mirror) dispatch normally onto the main
//!    queue.
//!
//! **Hydration is NOT in scope** (native never hydrates).
//!
//! # Flush driver — dispatch-site glue, no polling
//!
//! The kernel stages writes; nothing is observable until the host
//! driver calls [`World::flush`]. Two entry points cover every place
//! author code runs:
//!
//! 1. **Author-callback wrapping (this module).** Every callback-taking
//!    capability impl below wraps the author callback before delegating
//!    to the backend machinery: press/click, input/change, toggle,
//!    slider, scroll, hover, wheel, touch, key, blur/focus, file-drop,
//!    image load/error, link activation, portal dismiss, graphics
//!    lifecycle, virtualizer row mount/release/measure, state setters,
//!    and the app-level key handler. The wrapper calls the author fn,
//!    then [`schedule_flush`] — one deduped
//!    `runtime_shared::scheduling::schedule_microtask`, which on this
//!    platform is `dispatch_async(main_queue)` (see
//!    `backend_apple_core::scheduler`) and drains on a LATER run-loop
//!    iteration — strictly AFTER the current event's synchronous
//!    dispatch (responder chain, target-action, author `on_press`
//!    closures) completes. Net effect: stage during dispatch, commit at
//!    the run-loop turn boundary right after.
//! 2. **Post-dispatch hook (`backend_apple_core::dispatch_hook`).**
//!    Author code also runs from non-event surfaces: `after_ms` timers,
//!    `after_animation_frame` one-shots, `raf_loop` iterations (the
//!    animation clock: on macOS a common-modes `CADisplayLink` from the
//!    host root view, with an NSTimer backstop), and async-executor future
//!    polls. The apple-core scheduler and executor fire a thread-local hook
//!    after such callbacks (the macOS frame clock once per frame, after all
//!    of that frame's subscribers); [`start`] installs [`schedule_flush`]
//!    into that slot.
//!
//! **Why no NSEvent monitor / frame-tick timer — the tracking-loop
//! question.** AppKit control **tracking loops** (NSButton/NSSlider
//! press-drags, scroller-knob drags, menu tracking — nested run-loop
//! turns in `NSEventTrackingRunLoopMode` that pull events via
//! `nextEventMatchingMask:`) bypass `sendEvent:` and therefore local
//! NSEvent monitors. Dispatch-site wrapping does not need them: an
//! author callback invoked DURING a tracking loop still comes through
//! the wrapped caps closure, so the flush is scheduled regardless of
//! which run-loop turn is active. The scheduled flush also *fires* while
//! the nested tracking loop is still running (a default-mode source
//! would stall until tracking ends — the classic frozen-slider-label
//! bug): `schedule_microtask` is `dispatch_async(main_queue)`, and the
//! main GCD queue is a **common-modes** run-loop source — CF drains it
//! whenever the main run loop runs in any common mode, and
//! `NSEventTrackingRunLoopMode` is a common mode. The
//! `newcore-macos-smoke` self-test pins this live: it stages a write via
//! `schedule_flush`, then spins a nested
//! `CFRunLoopRunInMode(NSEventTrackingRunLoopMode)` turn (the exact
//! run-loop state a control tracking loop creates) and observes the
//! commit effect fire *inside* that nested turn, with
//! `CFRunLoopCopyCurrentMode` reporting the tracking mode at commit
//! time — including for a write staged by a scroll-view `on_scroll`
//! author callback. If libdispatch ever stopped draining the main queue
//! in tracking mode, that self-test is the regression tripwire; the fix
//! would be scheduling the flush like apple-core schedules common-modes
//! timers, NOT adding an event monitor.
//!
//! Everything funnels through [`schedule_flush`]/`flush_now`, which
//! skips re-entrant flushes (`world.is_flushing()`) — belt and braces;
//! a main-queue microtask can't actually preempt a synchronous flush.
//!
//! Residual surface NOT covered: callbacks installed by third-party
//! scene-`Registry` mount handlers — those must call [`schedule_flush`]
//! after author callbacks themselves.

pub(crate) mod field_keys;

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTree, LiveRegionPriority, Role};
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

use crate::imp::{MacosBackend, MacosNode};

// Re-exported so the host shell (`host-appkit`) and app wrappers can
// name the boot-path types without a direct runtime-scene dependency.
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
}

/// Everything the boot path must keep alive. Field order is drop order:
/// the realized tree unmounts before the world (its slots' owner) dies.
/// The host typically `std::mem::forget`s this before entering the run
/// loop (the process exits with the run loop).
pub struct NewCoreApp {
    realized: Realized<MacosNode>,
    _backend: Rc<RefCell<MacosBackend>>,
    _registry: Rc<Registry<MacosBackend>>,
    world: World,
}

impl NewCoreApp {
    /// Borrow the live tree (tests, diagnostics).
    pub fn with_realized<R>(&self, f: impl FnOnce(&Realized<MacosNode>) -> R) -> R {
        f(&self.realized)
    }

    /// The mounted world (tests can flush it explicitly).
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Unmount: unhooks the flush driver (dispatch hook + world
    /// reference) and the viewport sink, then drops the `Realized`
    /// (cleanups fire, views detach from the live tree's point of view)
    /// and the world. A windowed app has [`stop_at_quit`](Self::stop_at_quit)
    /// call it.
    pub fn stop(self) {
        // Never leave the user's cursor frozen or hidden past the app: drop
        // the pointer source (releases a held lock, shows the cursor).
        if let Ok(mut b) = self._backend.try_borrow_mut() {
            MacosBackend::set_pointer_sink_impl(&mut b, None);
        }
        backend_apple_core::dispatch_hook::clear_dispatch_hook();
        set_viewport_sink(None);
        set_scale_sink(None);
        set_flush_world(None);
        drop(self);
    }

    /// Keep the app mounted until it is told to terminate, then [`stop`]
    /// it: at `NSApplicationWillTerminateNotification`, the last point
    /// before `exit` where everything the teardown reaches is alive. `exit`
    /// destroys the main thread's thread-locals one at a time, and cleanups
    /// run from there abort on the first one already gone.
    ///
    /// A quit asked for from inside a flush (an effect calling it) can't
    /// tear down the world that is running it; that one ends without
    /// cleanups, as a process killed by the system does.
    ///
    /// [`stop`]: Self::stop
    pub fn stop_at_quit(self) {
        use objc2::rc::Retained;
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send, msg_send_id};
        use objc2_foundation::{NSNotification, NSString};
        use std::ptr::NonNull;

        runtime_world::leave_worlds_at_thread_end();
        let app = RefCell::new(Some(self));
        let block = block2::RcBlock::new(move |_: NonNull<NSNotification>| {
            let busy = app.borrow().as_ref().is_some_and(|a| {
                runtime_world::is_flushing() || a._backend.try_borrow_mut().is_err()
            });
            if busy {
                return;
            }
            let Some(app) = app.borrow_mut().take() else { return };
            backend_apple_core::crash::abort_on_panic("app teardown at quit", || app.stop());
        });
        let name = NSString::from_str("NSApplicationWillTerminateNotification");
        // The center retains the token, and the token the block, for as long
        // as the observation stands, which is the process's life.
        unsafe {
            let center: Retained<AnyObject> =
                msg_send_id![class!(NSNotificationCenter), defaultCenter];
            let _token: Option<Retained<AnyObject>> = msg_send_id![
                &center,
                addObserverForName: &*name,
                object: std::ptr::null::<AnyObject>(),
                queue: std::ptr::null::<AnyObject>(),
                usingBlock: &*block
            ];
        }
    }
}

/// Mount an element tree into an already-window-wired backend.
///
/// The host must have: constructed the backend, parented its host root
/// into an NSWindow (`create_host_root` → `setContentView` →
/// `set_host_root`), installed the scheduler + global self-handle, and
/// opened a mount-buffering window. See the module docs for the exact
/// sequence and `host_appkit::run` for the canonical caller.
///
/// `register` runs after [`runtime_vocabulary::register_builtins`], so
/// apps/SDKs can register their own payload handlers on the same
/// registry before the tree realizes. The build closure runs inside
/// `world.enter`, so free `signal()`/`effect()` calls work; top-level
/// creations are world-root-owned (they live until app teardown).
#[inline]
pub fn start(
    backend: Rc<RefCell<MacosBackend>>,
    register: impl FnOnce(&mut Registry<MacosBackend>),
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
    backend: Rc<RefCell<MacosBackend>>,
    register: R,
    build: B,
) -> NewCoreApp where
    S: runtime_vocabulary::BuiltinSet,
    R: FnOnce(&mut Registry<MacosBackend>),
    B: FnOnce() -> Element,
{
    // Monotonic clock (step 1 in the module docs) — the macOS analogue
    // of web `start_in`'s `install_time_source`. Idempotent, first
    // install wins. The other ambient installs (current platform,
    // color scheme, URL opener, full-screen setter, AX announcer) ride
    // `install_env_services` below.
    let platform = backend.borrow().platform_impl();
    // Also installs the wall clock: the shared native
    // `SystemWallClockSource` (OS zone database via `zone-offset`), the
    // same source every native backend gets — no macOS-specific one.
    runtime_shared::time::install_default_time_source(platform);

    // Ambient environment services (platform identity, color scheme, URL
    // opener, full-screen setter, AX announcer) -> the thread-locals
    // `platform()` / `open_url()` / `announce()` etc. read. MUST precede
    // the build: a component body may read `platform()` while
    // constructing. See `runtime_vocabulary::backend`.
    runtime_vocabulary::backend::install_env_services(&backend);
    // App situation (focus / visibility / reduce motion / fine pointer):
    // reported now, before the build, so `app_focused()` etc. seed with the
    // real values; live changes then flush like any other platform event.
    // See `imp/app_state.rs`.
    backend.borrow_mut().install_app_state_observers(Rc::new(schedule_flush));
    // App-wide user activity (`user_activity()`): one passive NSEvent
    // monitor, always on — it has no side effects, unlike the key / pointer
    // sources that install only while a listener is live. A tick flushes
    // like any other platform event. See `imp/user_activity.rs`.
    backend.borrow_mut().install_user_activity_source(Rc::new(schedule_flush));
    let mut registry: Registry<MacosBackend> = Registry::new();
    runtime_vocabulary::register_builtins_with::<_, S>(&mut registry);
    register(&mut registry);
    let registry = Rc::new(registry);

    // Display scale before the build, so the world viewport ctx seeds with
    // it (image `srcset` picks read it): the main screen's, until the host
    // view lands in its window and `viewDidChangeBackingProperties` reports
    // the window's own (imp/callbacks.rs).
    runtime_shared::set_display_scale(crate::imp::main_screen_scale());
    let world = World::new();
    let (vp_sig, scale_sig, realized) = world.enter(|| {
        let element = build();
        let realized = realize(&backend, &registry, element);
        // Capture the per-world viewport ctx AFTER the build, never
        // before: the ctx's derived-bucket memo pins the breakpoint
        // TABLE at creation, and apps `install_breakpoints` inside
        // their root component — eager pre-build capture would pin the
        // default table (see backend-web's identical ordering comment
        // and the viewport-source section below).
        let vp = runtime_vocabulary::viewport::viewport_ctx();
        (vp.size_signal(), vp.scale_signal(), realized)
    });

    // Pre-`finish` buffered drain (step 3) — deferred chrome and any
    // build-time `schedule_flush` land before the first layout. Must run
    // with NO backend borrow held (drained tasks re-borrow the backend).
    runtime_shared::scheduling::drain_buffered_microtasks();

    // Single-root contract: `finish`
    // parents the root view into the host root and runs the first
    // layout pass.
    let mut roots = realized.collect_nodes();
    let root = match roots.len() {
        1 => roots.pop().expect("len checked"),
        n => panic!(
            "backend_macos::newcore::start: the app root must contribute exactly one \
             top-level node (got {n}) — wrap fragment/multi-root trees in a view"
        ),
    };
    MacosBackend::finish_impl(&mut *backend.borrow_mut(), root);

    // Commit anything staged during mount before the first paint.
    world.flush();

    // Install the flush driver: schedule_flush becomes reachable from
    // (a) the author-callback wrappers in the caps impls below and
    // (b) the apple-core scheduler/executor post-dispatch hook.
    backend_apple_core::dispatch_hook::install_dispatch_hook(schedule_flush);
    // (c) SDKs whose native callbacks this backend never sees (a menu
    // item, a toolbar button), through `runtime_shared::host::request_flush`.
    runtime_shared::backend::install_flush_request(Some(schedule_flush));
    set_flush_world(Some(world.clone()));
    // The boot pass in `finish_impl` queued every `virtual_grid`'s first
    // fill but, unlike a scheduled pass, nothing drains after it: the grid
    // stayed EMPTY until some unrelated later pass happened to (on some
    // launches, never). The backend borrow is released here, and the flush
    // world is installed for the cells' mounts. See `virtual_grid::PENDING`.
    crate::imp::virtual_grid::drain_pending();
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
    // Live viewport source: the AppKit resize seams now reach the
    // world's ctx through [`forward_viewport`]. `finish`'s deferred
    // first mirror (a mount-buffered microtask that drains after the
    // host closes the buffering window) lands the REAL window size in
    // the ctx right after boot; window resizes follow from
    // `LayoutObserverView`. See the viewport-source section below.
    set_viewport_sink(Some(vp_sig));
    set_scale_sink(Some(scale_sig));
    NewCoreApp {
        realized,
        _backend: backend,
        _registry: registry,
        world,
    }
}

/// Point the Robot bridge at the vocabulary registry and give it a way
/// to enter the mounted world.
///
/// The bridge transport (`runtime_shared::robot::bridge`) dispatches to
/// the shared substrate's LEGACY registry unless a host redirects it, and
/// the v2 realize path registers every primitive and component in
/// `runtime_vocabulary`'s. Without this a `--local` macOS dev build
/// answers every verb well-formed and empty — the Inspector connects and
/// shows no components. `backend_linux::newcore::install_robot_env` is
/// the reference and documents both halves:
///
/// - `install_driver_env`: queries run inside the mounted world (a
///   reactive label reads world signals) and actions settle through a
///   flush, so a `click`'s staged writes are committed before it returns.
/// - `install_verb_router`: forward to the vocabulary's command table,
///   falling back on the exact `unknown command:` marker so verbs it
///   does not own (`get_logs`, `screenshot`) still resolve.
/// - `install_async_verb_router`: the actions that wait until the app has
///   settled (`route_settling`) answer later.
#[cfg(feature = "robot")]
pub(crate) fn install_robot_env() {
    runtime_vocabulary::robot::install_driver_env(
        |f| match mounted_world() {
            Some(world) => world.enter(|| f()),
            // Pre-boot / post-stop there is no world; run plainly so a
            // query still resolves static labels instead of panicking.
            None => f(),
        },
        || {
            if let Some(world) = mounted_world() {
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

fn set_flush_world(world: Option<World>) {
    FLUSH_WORLD.with(|w| *w.borrow_mut() = world);
}

// ===========================================================================
// Flush driver
// ===========================================================================

/// Queue one flush of the mounted world on the framework microtask
/// queue (deduped). Safe to call any time; a no-op before [`start`].
/// The dispatch-site wrappers and the apple-core post-dispatch hook
/// call this right after author-visible dispatch. During a
/// mount-buffering window the microtask buffers and commits inside the
/// host's synchronous drain (module docs, step 3).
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
/// this from a raw AppKit Apple-Event callback outside every framework-wrapped
/// handler, so nothing else would commit the staged navigation. Returns
/// whether the link landed. Main thread only.
pub fn deliver_inbound_link(url: &str) -> bool {
    let landed = runtime_shared::inbound_link::deliver(url);
    schedule_flush();
    landed
}

/// The URL that LAUNCHED the app, delivered after the first mount — AppKit
/// hands it to the delegate from inside `NSApp.run()`, after the host has
/// already mounted (see host-appkit's `app_delegate`). Records it as the
/// launch link and routes it, skipping observers and interceptors exactly
/// as a launch link that seeds the launch slot does on the other targets;
/// then flushes. Returns whether it landed. Main thread only.
pub fn deliver_launch_link(url: &str) -> bool {
    runtime_shared::inbound_link::record_launch(url);
    let landed = runtime_shared::inbound_link::route(url);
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

/// The world mounted by [`start`] (a cheap handle clone; `None` before
/// boot / after [`NewCoreApp::stop`]).
///
/// Host-integration seam: an embedded renderer mounted INSIDE this
/// app's tree — the wgpu simulator preview
/// (`host_macos_desktop::mount`) — realizes its scene into this
/// SAME world, so the app's existing flush driver (dispatch-site
/// wrappers + the apple-core scheduler/executor post-dispatch hook)
/// commits the embedded app's staged writes with no second driver:
/// one thread, one world, one logical update stream. Mirrors
/// `backend_web::newcore::mounted_world`.
pub fn mounted_world() -> Option<World> {
    FLUSH_WORLD.with(|w| w.borrow().clone())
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
fn enter_mounted_world<R>(f: impl FnOnce() -> R) -> R {
    match FLUSH_WORLD.with(|w| w.borrow().clone()) {
        Some(world) => world.enter(f),
        None => f(),
    }
}

// ===========================================================================
// Viewport source (the macOS resize seam)
// ===========================================================================
//
// The vocabulary's per-world viewport/breakpoint ctx
// (`runtime_vocabulary::viewport`) is SEED-ONLY unless the platform
// pushes live sizes (its module docs). This backend's resize seams are
// the `LayoutObserverView` `setFrameSize:` override (imp/callbacks.rs)
// and `finish`'s deferred first mirror (imp/mod.rs); both write the
// shared TLS value (`runtime_shared::set_viewport_size`) — the world ctx
// SEEDS from it — and additionally call [`forward_viewport`] so breakpoint-dependent author
// reactivity (`when(!sidebar_pinned(Lg))` — the idea-ui-docs hamburger
// class of bug) re-fires on window resize instead of freezing at its
// seed.
//
// Discipline (mirrors `backend_web::newcore`'s resize listener): the
// seams run OUTSIDE `World::enter` (AppKit callbacks / main-queue
// microtasks), so the boot CAPTURES the world's signal handle — capture,
// don't inject — and the push stages through the handle (routes to its
// own world, equality-guarded, dead-world writes are silent no-ops)
// then rides one deduped [`schedule_flush`]: the same event-boundary
// glue as every dispatch-site wrapper above.

thread_local! {
    /// The mounted world's viewport signal (`Copy` handle). `None`
    /// before boot / after teardown, so the seams then cost one TLS
    /// read and nothing else.
    static VIEWPORT_SINK: Cell<Option<runtime_world::Signal<runtime_shared::ViewportSize>>> =
        const { Cell::new(None) };
}

fn set_viewport_sink(sig: Option<runtime_world::Signal<runtime_shared::ViewportSize>>) {
    VIEWPORT_SINK.with(|s| s.set(sig));
}

/// Forward one platform viewport mirror into the mounted world's
/// viewport ctx (no-op before [`start`] / after teardown). Called by
/// the same macOS seams that write `runtime_shared::set_viewport_size`,
/// with the same value — the two sinks never diverge.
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
    /// The mounted world's display-scale signal; same lifetime as
    /// [`VIEWPORT_SINK`].
    static SCALE_SINK: Cell<Option<runtime_world::Signal<f32>>> = const { Cell::new(None) };
}

fn set_scale_sink(sig: Option<runtime_world::Signal<f32>>) {
    SCALE_SINK.with(|s| s.set(sig));
}

/// Report the host window's backing scale (`backingScaleFactor`): writes
/// the shared value (what a world's viewport ctx seeds from) and, once
/// mounted, the world's scale signal, then flushes — so an image with a
/// `srcset` re-picks when the window moves to a screen of another
/// density. Called by `LayoutObserverView::viewDidChangeBackingProperties`
/// (imp/callbacks.rs). A repeat of the current scale stages nothing.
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

// ---------------------------------------------------------------------------
// Dispatch-site glue: author-callback wrappers
// ---------------------------------------------------------------------------
//
// Each helper wraps an author callback so that, AFTER the author code
// returns, one deduped flush microtask is queued. These are used by the
// callback-taking caps impls below — the precise dispatch-site glue the
// flush driver is built on (module docs, "Flush driver"). Mirrors
// `backend_ios::newcore`.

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
/// each queues the flush after it returns. The event outcome passes
/// through unchanged.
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
// Host + capability-trait delegation (the scene-parity goldens + the
// AllCaps bound on register_builtins are the compile gates)
// ===========================================================================

// ---------------------------------------------------------------------------
// Host — the structural seam
// ---------------------------------------------------------------------------

impl Host for MacosBackend {
    type Node = MacosNode;

    fn insert(&mut self, parent: &mut Self::Node, child: Self::Node) {
        MacosBackend::insert_impl(self, parent, child)
    }

    fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, index: usize) {
        MacosBackend::insert_at_impl(self, parent, child, index)
    }

    fn remove_child(&mut self, parent: &Self::Node, child: &Self::Node) {
        MacosBackend::remove_child_impl(self, parent, child)
    }

    fn clear_children(&mut self, node: &Self::Node) {
        MacosBackend::clear_children_impl(self, node)
    }

    fn release_subtree(&mut self, node: &Self::Node) {
        MacosBackend::release_subtree_impl(self, node)
    }

    fn create_anchor(&mut self) -> Self::Node {
        // A layout- and hit-transparent view over a `display: contents`
        // layout node — this backend's `display: contents`. A plain view
        // here is a flex item the author never wrote; see
        // `create_anchor_impl`.
        MacosBackend::create_anchor_impl(self)
    }

    fn supports_splice(&self) -> bool {
        MacosBackend::supports_child_splice_impl(self)
    }
}

// ---------------------------------------------------------------------------
// App environment + lifecycle
// ---------------------------------------------------------------------------

impl caps::AppEnvOps for MacosBackend {
    fn color_scheme(&self) -> ColorScheme {
        MacosBackend::color_scheme_impl(self)
    }

    fn platform(&self) -> Platform {
        MacosBackend::platform_impl(self)
    }

    fn url_opener(&self) -> Option<Rc<dyn Fn(&str)>> {
        MacosBackend::url_opener_impl(self)
    }

    fn fullscreen_setter(&self) -> Option<Rc<dyn Fn(bool)>> {
        MacosBackend::fullscreen_setter_impl(self)
    }

    fn set_app_background(&mut self, color: &Tokenized<Color>) {
        MacosBackend::set_app_background_impl(self, color)
    }

    fn set_keyboard_sink(&mut self, sink: Option<primitives::key::KeyboardSink>) {
        // Dispatch-site glue: the sink runs author listeners (the
        // imp/keyboard.rs NSEvent monitor + focus-loss observers dispatch
        // into it), so both entry points queue the flush afterwards.
        let sink = sink.map(flushing_keyboard_sink);
        MacosBackend::set_keyboard_sink_impl(self, sink)
    }

    fn set_pointer_sink(&mut self, sink: Option<runtime_shared::pointer_input::PointerSink>) {
        // Same dispatch-site glue as the keyboard sink (imp/pointer.rs).
        let sink = sink.map(flushing_pointer_sink);
        MacosBackend::set_pointer_sink_impl(self, sink)
    }

    fn set_pointer_lock(&mut self, locked: bool) {
        MacosBackend::set_pointer_lock_impl(self, locked)
    }

    fn set_cursor_hidden(&mut self, hidden: bool) {
        MacosBackend::set_cursor_hidden_impl(self, hidden)
    }
}

impl caps::LifecycleOps for MacosBackend {
    fn finish(&mut self, root: Self::Node) {
        MacosBackend::finish_impl(self, root)
    }

    fn schedule_layout_pass() {
        MacosBackend::schedule_layout_pass_impl()
    }

    /// Layout runs in a queued pass (`imp::run_pending_layout_pass`),
    /// which drains this after applying its frames.
    fn after_next_layout_pass(f: Box<dyn FnOnce()>) {
        runtime_shared::after_layout::queue(f);
    }
}

// ---------------------------------------------------------------------------
// View + input + pressable
// ---------------------------------------------------------------------------

impl caps::ViewOps for MacosBackend {
    fn create_view(&mut self, a11y: &AccessibilityProps) -> Self::Node {
        MacosBackend::create_view_impl(self, a11y)
    }

    fn make_view_handle(&self, node: &Self::Node) -> runtime_shared::ViewHandle {
        MacosBackend::make_view_handle_impl(self, node)
    }
}

/// A `view` node's `IdealystFlippedView`, the one a focusable view's state
/// lives on.
fn focusable_view(node: &MacosNode) -> Option<&crate::imp::view::FlippedView> {
    match node {
        MacosNode::View(view) => crate::imp::focus_view::flipped(view),
        _ => None,
    }
}

impl caps::InputOps for MacosBackend {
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
        MacosBackend::install_touch_handler_impl(self, node, handler)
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
        MacosBackend::install_wheel_handler_impl(self, node, handler)
    }

    fn install_hover_handler(&mut self, node: &Self::Node, handler: HoverHandler) {
        MacosBackend::install_hover_handler_impl(self, node, flushing1(handler))
    }

    fn install_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        MacosBackend::install_focus_handler_impl(self, node, flushing1(handler))
    }

    fn mark_preserves_focus(&mut self, node: &Self::Node) {
        MacosBackend::mark_preserves_focus_impl(self, node)
    }

    fn set_preserves_focus(&mut self, node: &Self::Node, preserve: bool) {
        MacosBackend::set_preserves_focus_impl(self, node, preserve)
    }

    fn set_focusable(&mut self, node: &Self::Node, focusable: bool) {
        if let Some(view) = focusable_view(node) {
            crate::imp::focus_view::set_focusable(view, focusable);
        }
    }

    fn install_key_handlers(
        &mut self,
        node: &Self::Node,
        down: Option<primitives::key::KeyDownHandler>,
        up: Option<runtime_shared::KeyUpHandler>,
    ) {
        if let Some(view) = focusable_view(node) {
            crate::imp::focus_view::set_key_handlers(view, down.map(flushing_key), up.map(flushing_key));
        }
    }

    fn install_text_handler(&mut self, node: &Self::Node, handler: runtime_shared::TextHandler) {
        if let Some(view) = focusable_view(node) {
            let handler: runtime_shared::TextHandler = Rc::new(move |ev: &runtime_shared::TextEvent| {
                handler(ev);
                schedule_flush();
            });
            crate::imp::focus_view::set_text_handler(view, handler);
        }
    }

    fn install_own_focus_handler(&mut self, node: &Self::Node, handler: runtime_shared::FocusWithinHandler) {
        if let Some(view) = focusable_view(node) {
            crate::imp::focus_view::set_own_focus_handler(view, flushing1(handler));
        }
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
        MacosBackend::install_file_drop_handler_impl(self, node, handler)
    }
}

impl caps::PressableOps for MacosBackend {
    fn create_pressable(&mut self, on_click: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        MacosBackend::create_pressable_impl(self, flushing0(on_click), a11y)
    }

    fn create_pressable_on_down(&mut self, on_press: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        MacosBackend::create_pressable_on_down_impl(self, flushing0(on_press), a11y)
    }

    fn set_pressable_activation(
        &mut self,
        node: &Self::Node,
        on_press: Rc<dyn Fn()>,
        activation: runtime_shared::PressActivation,
    ) {
        MacosBackend::set_pressable_activation_impl(self, node, flushing0(on_press), activation)
    }

    fn make_pressable_handle(&self, node: &Self::Node) -> runtime_shared::PressableHandle {
        MacosBackend::make_pressable_handle_impl(self, node)
    }
}

// ---------------------------------------------------------------------------
// Text + button
// ---------------------------------------------------------------------------

impl caps::TextOps for MacosBackend {
    fn font_metrics(&self, spec: &runtime_shared::FontSpec) -> Option<runtime_shared::FontMetrics> {
        // The font a `text` with this family, weight, style and size gets.
        let font = crate::imp::text_style::styled_nsfont(
            &self.font_registry,
            Some(&spec.family),
            spec.weight,
            spec.style,
            f64::from(spec.size),
        );
        Some(backend_apple_core::font::font_metrics_of(&font))
    }

    fn create_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        MacosBackend::create_text_impl(self, content, a11y)
    }

    fn create_styled_text(&mut self, runs: &[TextRun], a11y: &AccessibilityProps) -> Self::Node {
        MacosBackend::create_styled_text_impl(self, runs, a11y)
    }

    fn update_styled_text(&mut self, node: &Self::Node, runs: &[TextRun]) {
        MacosBackend::update_styled_text_impl(self, node, runs)
    }

    fn set_text_link_handler(&mut self, node: &Self::Node, on_activate: Rc<dyn Fn(&str)>) {
        MacosBackend::set_text_link_handler_impl(self, node, on_activate)
    }

    fn update_text(&mut self, node: &Self::Node, content: &str) {
        MacosBackend::update_text_impl(self, node, content)
    }

    fn make_text_handle(&self, node: &Self::Node) -> runtime_shared::TextHandle {
        MacosBackend::make_text_handle_impl(self, node)
    }

    /// Nothing to switch: a macOS `text` is never selectable, at creation
    /// either (`IdealystLabel` declines hit tests), so a live `selectable`
    /// changes nothing.
    fn set_text_selectable(&mut self, _node: &Self::Node, _selectable: bool) {}
}

impl caps::ButtonOps for MacosBackend {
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
        MacosBackend::create_button_impl(
            self,
            label,
            &on_click,
            leading_icon,
            trailing_icon,
            a11y,
        )
    }

    fn update_button_label(&mut self, node: &Self::Node, label: &str) {
        MacosBackend::update_button_label_impl(self, node, label)
    }

    fn make_button_handle(&self, node: &Self::Node) -> runtime_shared::ButtonHandle {
        MacosBackend::make_button_handle_impl(self, node)
    }

    fn update_button_icons(
        &mut self,
        node: &Self::Node,
        leading_icon: Option<&primitives::icon::IconData>,
        trailing_icon: Option<&primitives::icon::IconData>,
    ) {
        MacosBackend::update_button_icons_impl(self, node, leading_icon, trailing_icon)
    }
}

// ---------------------------------------------------------------------------
// Image + icon + link
// ---------------------------------------------------------------------------

impl caps::ImageOps for MacosBackend {
    fn create_image(&mut self, src: &str, alt: Option<&str>, a11y: &AccessibilityProps) -> Self::Node {
        MacosBackend::create_image_impl(self, src, alt, a11y)
    }

    fn update_image_src(&mut self, node: &Self::Node, src: &str) {
        MacosBackend::update_image_src_impl(self, node, src)
    }

    /// The author's intrinsic size lays the image out before it decodes
    /// (`LayoutTree::set_image_size_hint`); the other hints are web-only.
    fn update_image_hints(&mut self, node: &Self::Node, hints: &runtime_shared::ImageHints) {
        if let MacosNode::View(view) = node {
            let layout = self.layout_for_view(view);
            self.layout.set_image_size_hint(layout, hints.size.map(|s| (s.width, s.height)));
        }
    }

    fn install_image_load_handler(&mut self, node: &Self::Node, handler: ImageLoadHandler) {
        // Dispatch-site glue: async image completion runs author code.
        let handler: ImageLoadHandler = {
            let f = handler;
            Rc::new(move |ev| {
                f(ev);
                schedule_flush();
            })
        };
        MacosBackend::install_image_load_handler_impl(self, node, handler)
    }

    fn install_image_error_handler(&mut self, node: &Self::Node, handler: ImageErrorHandler) {
        MacosBackend::install_image_error_handler_impl(self, node, flushing0(handler))
    }
}

impl caps::IconOps for MacosBackend {
    fn create_icon(
        &mut self,
        data: &primitives::icon::IconData,
        color: Option<&Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        MacosBackend::create_icon_impl(self, data, color, a11y)
    }

    fn update_icon_color(&mut self, node: &Self::Node, color: &Color) {
        MacosBackend::update_icon_color_impl(self, node, color)
    }

    fn update_icon_data(&mut self, node: &Self::Node, data: &primitives::icon::IconData) {
        crate::imp::icon::update_icon_data(node, data)
    }
}

impl caps::LinkOps for MacosBackend {
    fn create_link(
        &mut self,
        config: primitives::link::LinkConfig,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: link activation dispatches navigation
        // (stages nav-queue tick signals).
        let mut config = config;
        config.on_activate = flushing0(config.on_activate.clone());
        MacosBackend::create_link_impl(self, config, a11y)
    }

    /// There are no tabs to open one in: activation hands an external URL
    /// to the OS whatever the target, as at creation.
    fn update_link_new_tab(&mut self, _node: &Self::Node, _new_tab: bool) {}
}

// ---------------------------------------------------------------------------
// Form widgets
// ---------------------------------------------------------------------------

impl caps::TextInputOps for MacosBackend {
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
        // The field's key-downs reach `on_key_down` through the backend's
        // key monitor (`field_keys`), registered on the node below.
        let node = MacosBackend::create_text_input_impl(
            self,
            initial_value,
            placeholder,
            flushing1(on_change),
            None,
            on_blur.map(|f| -> primitives::text_input::BlurHandler {
                Rc::new(move || {
                    let outcome = f();
                    schedule_flush();
                    outcome
                })
            }),
            secure,
            a11y,
        );
        if let Some(handler) = on_key_down {
            field_keys::register_field(&node, flushing_key(handler));
        }
        node
    }

    fn update_text_input_value(&mut self, node: &Self::Node, value: &str) {
        MacosBackend::update_text_input_value_impl(self, node, value)
    }

    fn update_text_input_secure(&mut self, node: &Self::Node, secure: bool) {
        MacosBackend::update_text_input_secure_impl(self, node, secure)
    }

    fn set_text_input_focus_handler(&mut self, node: &Self::Node, handler: Rc<dyn Fn(bool)>) {
        MacosBackend::set_text_input_focus_handler_impl(self, node, flushing1(handler))
    }

    fn update_text_input_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        MacosBackend::update_text_input_placeholder_impl(self, node, placeholder)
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
        // Key-downs reach `on_key_down` through `field_keys`, as for
        // `create_text_input`.
        let node = MacosBackend::create_text_area_impl(
            self,
            initial_value,
            placeholder,
            wrap,
            min_rows,
            max_rows,
            flushing1(on_change),
            None,
            a11y,
        );
        if let Some(handler) = on_key_down {
            field_keys::register_field(&node, flushing_key(handler));
        }
        node
    }

    fn update_text_area_value(&mut self, node: &Self::Node, value: &str) {
        MacosBackend::update_text_area_value_impl(self, node, value)
    }

    fn set_text_area_selection_listener(&mut self, node: &Self::Node, listener: Rc<dyn Fn(usize, usize)>) {
        let listener: Rc<dyn Fn(usize, usize)> = Rc::new(move |a, b| {
            listener(a, b);
            schedule_flush();
        });
        MacosBackend::set_text_area_selection_listener_impl(self, node, listener)
    }

    fn update_text_input_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        MacosBackend::update_text_input_placeholder_color_impl(self, node, color)
    }

    fn update_text_area_placeholder_color(&mut self, node: &Self::Node, color: Option<&runtime_shared::Color>) {
        MacosBackend::update_text_area_placeholder_color_impl(self, node, color)
    }

    fn update_text_area_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        MacosBackend::update_text_area_placeholder_impl(self, node, placeholder)
    }

    fn update_text_area_layout(
        &mut self,
        node: &Self::Node,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
    ) {
        MacosBackend::update_text_area_layout_impl(self, node, wrap, min_rows, max_rows)
    }

    fn make_text_input_handle(&self, node: &Self::Node) -> primitives::text_input::TextInputHandle {
        MacosBackend::make_text_input_handle_impl(self, node)
    }

    fn make_text_area_handle(&self, node: &Self::Node) -> primitives::text_area::TextAreaHandle {
        MacosBackend::make_text_area_handle_impl(self, node)
    }
}

impl caps::ToggleOps for MacosBackend {
    fn create_toggle(
        &mut self,
        initial_value: bool,
        on_change: Rc<dyn Fn(bool)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        MacosBackend::create_toggle_impl(self, initial_value, flushing1(on_change), a11y)
    }

    fn update_toggle_value(&mut self, node: &Self::Node, value: bool) {
        MacosBackend::update_toggle_value_impl(self, node, value)
    }
}

impl caps::SliderOps for MacosBackend {
    fn create_slider(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        on_change: Rc<dyn Fn(f32)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        MacosBackend::create_slider_impl(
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
        MacosBackend::update_slider_value_impl(self, node, value)
    }

    /// `step` is not an `NSSlider` property here (as at creation); the
    /// framework snaps the reported value.
    fn update_slider_range(&mut self, node: &Self::Node, min: f32, max: f32, _step: Option<f32>) {
        MacosBackend::update_slider_range_impl(self, node, min, max)
    }
}

impl caps::ActivityIndicatorOps for MacosBackend {
    fn update_activity_indicator_color(&mut self, node: &Self::Node, color: Option<&Color>) {
        MacosBackend::update_activity_indicator_color_impl(self, node, color)
    }

    fn create_activity_indicator(
        &mut self,
        size: primitives::activity_indicator::ActivityIndicatorSize,
        color: Option<&Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        MacosBackend::create_activity_indicator_impl(self, size, color, a11y)
    }

    fn update_activity_indicator_size(
        &mut self,
        node: &Self::Node,
        size: primitives::activity_indicator::ActivityIndicatorSize,
    ) {
        MacosBackend::update_activity_indicator_size_impl(self, node, size)
    }
}

// ---------------------------------------------------------------------------
// Scroll + safe area + virtualizer
// ---------------------------------------------------------------------------

impl caps::ScrollOps for MacosBackend {
    fn create_scroll_view(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: on_scroll fires per scroll notification;
        // the flush microtask is deduped so a burst costs one commit.
        // (Apple on_scroll delivery is already microtask-deferred — see
        // the apple on_scroll async note — so the wrapper adds a flush
        // after that deferred author call, same ordering as every other
        // callback.)
        let on_scroll = on_scroll.map(|f| -> Rc<dyn Fn(f32, f32)> {
            Rc::new(move |x, y| {
                f(x, y);
                schedule_flush();
            })
        });
        MacosBackend::create_scroll_view_impl(self, axis, on_scroll, a11y)
    }

    fn observe_scroll_end(
        &mut self,
        node: &Self::Node,
        horizontal: bool,
        threshold: f32,
        on_end: Rc<dyn Fn()>,
    ) {
        // Same flush the other author callbacks get: the arrival handler
        // loads a page, and its writes have to reach a commit.
        let on_end: Rc<dyn Fn()> = Rc::new(move || {
            on_end();
            schedule_flush();
        });
        MacosBackend::observe_scroll_end_impl(self, node, horizontal, threshold, on_end)
    }

    fn update_scroll_end_threshold(&mut self, node: &Self::Node, px: f32) {
        MacosBackend::update_scroll_end_threshold_impl(self, node, px)
    }

    fn node_scroll(&self, node: &Self::Node) -> (f32, f32) {
        MacosBackend::node_scroll_impl(self, node)
    }

    fn set_node_scroll(&mut self, node: &Self::Node, x: f32, y: f32) {
        MacosBackend::set_node_scroll_impl(self, node, x, y)
    }

    fn make_scroll_view_handle(&self, node: &Self::Node) -> primitives::scroll_view::ScrollViewHandle {
        MacosBackend::make_scroll_view_handle_impl(self, node)
    }
}

impl caps::SafeAreaOps for MacosBackend {
    /// No soft keyboard to avoid: `mark_keyboard_avoiding` is not
    /// overridden either.
    fn update_keyboard_avoiding(&mut self, _node: &Self::Node, _avoid: runtime_shared::KeyboardAvoid) {}
}

impl caps::GridOps for MacosBackend {
    fn create_virtual_grid(
        &mut self,
        callbacks: primitives::virtual_grid::GridCallbacks<Self::Node>,
        overscan: runtime_shared::primitives::virtual_grid::GridOverscan,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue, same shape as `create_virtualizer`:
        // mount/release run WORLD-ENTERED (they realize / drop
        // scopes), then flush.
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
        MacosBackend::create_virtual_grid_impl(self, callbacks, overscan, a11y)
    }

    fn set_virtual_grid_frozen(
        &mut self,
        node: &Self::Node,
        frozen: primitives::virtual_grid::FrozenPanes,
    ) {
        MacosBackend::set_virtual_grid_frozen_impl(self, node, frozen)
    }

    fn set_virtual_grid_recycling(
        &mut self,
        node: &Self::Node,
        recycling: primitives::virtual_grid::GridRecycling,
    ) {
        // A rebind writes a signal, which needs the mounted world ambient.
        // It is NOT flushed here: the grid rebinds a batch, then flushes
        // once (`flush_now`) before laying the batch out — see
        // `imp::virtual_grid::sync_now`.
        let f = recycling.rebind_cell;
        let recycling = primitives::virtual_grid::GridRecycling {
            reuse_class: recycling.reuse_class,
            rebind_cell: Rc::new(move |scope, c, r| enter_mounted_world(|| f(scope, c, r))),
        };
        MacosBackend::set_virtual_grid_recycling_impl(self, node, recycling)
    }

    fn virtual_grid_data_changed(&mut self, node: &Self::Node) {
        MacosBackend::virtual_grid_data_changed_impl(self, node)
    }

    fn release_virtual_grid(&mut self, node: &Self::Node) {
        MacosBackend::release_virtual_grid_impl(self, node)
    }

    fn make_virtual_grid_handle(
        &self,
        node: &Self::Node,
    ) -> primitives::virtual_grid::VirtualGridHandle {
        MacosBackend::make_virtual_grid_handle_impl(self, node)
    }
}

impl caps::VirtualizerOps for MacosBackend {
    fn create_virtualizer(
        &mut self,
        callbacks: VirtualizerCallbacks<Self::Node>,
        overscan: f32,
        layout: primitives::virtualizer::VirtualLayout,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: mount/release run author render closures
        // and scope cleanups (which may stage writes) from the backend's
        // own scroll handling; measured-size reports feed the handler's
        // layout cache. item_count/item_key/item_size are pure reads and
        // stay unwrapped.
        //
        // mount/release additionally run WORLD-ENTERED
        // (`enter_mounted_world`): `mount_item` realizes the row —
        // creation-side work (`theme_ctx` → `inject::<ThemeCtx>`) that
        // aborts outside `World::enter` (the flat_list-renders-zero-rows
        // bug); `release_item` drops the row scope, whose cleanups get
        // the same ambient world.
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
        MacosBackend::create_virtualizer_impl(self, callbacks, overscan, layout, a11y)
    }

    fn virtualizer_data_changed(&mut self, node: &Self::Node) {
        MacosBackend::virtualizer_data_changed_impl(self, node)
    }

    fn configure_virtualizer_anchor(
        &mut self,
        node: &Self::Node,
        mut anchor: runtime_shared::VirtualizerAnchor,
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
        MacosBackend::configure_virtualizer_anchor_impl(self, node, anchor)
    }

    fn set_virtualizer_content_inset(
        &mut self,
        node: &Self::Node,
        inset: primitives::virtualizer::ContentInset,
    ) {
        MacosBackend::set_virtualizer_content_inset_impl(self, node, inset)
    }

    fn make_virtualizer_handle(
        &self,
        node: &Self::Node,
    ) -> primitives::virtualizer::VirtualizerHandle {
        crate::imp::handles::make_virtualizer_handle(node)
    }

    fn release_virtualizer(&mut self, node: &Self::Node) {
        MacosBackend::release_virtualizer_impl(self, node)
    }

    /// `overscan` is ignored, as at creation: `NSCollectionView` decides
    /// what to prepare outside the visible rect.
    fn update_virtualizer_layout(
        &mut self,
        node: &Self::Node,
        _overscan: f32,
        layout: primitives::virtualizer::VirtualLayout,
    ) {
        MacosBackend::update_virtualizer_layout_impl(self, node, layout)
    }

    fn update_virtualizer_start_threshold(&mut self, node: &Self::Node, px: f32) {
        MacosBackend::update_virtualizer_start_threshold_impl(self, node, px)
    }
}

// ---------------------------------------------------------------------------
// Graphics + portal + presence + navigator
// ---------------------------------------------------------------------------

impl caps::GraphicsOps for MacosBackend {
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
        MacosBackend::create_graphics_impl(self, on_ready, on_resize, on_lost, a11y)
    }
}

impl caps::PortalOps for MacosBackend {
    fn create_portal(
        &mut self,
        target: primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        trap_focus: bool,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Dispatch-site glue: the dismissal runs the author's on_dismiss.
        // Escape reaches it through `field_keys` (topmost shown portal).
        let on_dismiss = on_dismiss.map(flushing0);
        let node = MacosBackend::create_portal_impl(self, target, on_dismiss.clone(), trap_focus, a11y);
        if let Some(dismiss) = on_dismiss {
            field_keys::register_portal(&node, dismiss);
        }
        node
    }

    fn release_portal(&mut self, node: &Self::Node) {
        field_keys::unregister_portal(node);
        MacosBackend::release_portal_impl(self, node)
    }

    fn set_portal_hidden(&mut self, node: &Self::Node, hidden: bool) {
        MacosBackend::set_portal_hidden_impl(self, node, hidden)
    }

    fn portal_focus_release(&self, node: &Self::Node) -> Option<Box<dyn FnOnce()>> {
        Some(MacosBackend::portal_focus_release_impl(self, node))
    }

    fn save_focus(&self) -> Option<Box<dyn std::any::Any>> {
        MacosBackend::save_focus_impl(self)
    }

    fn restore_focus(&self, saved: Box<dyn std::any::Any>) -> bool {
        MacosBackend::restore_focus_impl(self, saved)
    }

    fn update_portal_target(&mut self, node: &Self::Node, target: primitives::portal::PortalTarget) {
        MacosBackend::update_portal_target_impl(self, node, target)
    }

    /// Nothing to switch: the macOS portal traps no focus, at creation
    /// either.
    fn update_portal_trap_focus(&mut self, _node: &Self::Node, _trap: bool) {}
}

impl caps::PresenceOps for MacosBackend {
    fn create_presence_placeholder(&mut self, a11y: &AccessibilityProps) -> Self::Node {
        MacosBackend::create_presence_placeholder_impl(self, a11y)
    }

    fn apply_presence(
        &mut self,
        node: &Self::Node,
        state: primitives::presence::PresenceState,
        transition: Option<(u32, Easing)>,
    ) {
        MacosBackend::apply_presence_impl(self, node, state, transition)
    }
}

impl caps::NavigatorOps for MacosBackend {
    // Every method of this capability is the caps trait's default: the
    // vocabulary's navigator handler mounts navigators over
    // `ViewOps`/`LifecycleOps` and folds screen chrome itself, so it never
    // calls them. Native push / header chrome on this backend must come
    // in through the scene registry, not through this cap.
}

// ---------------------------------------------------------------------------
// External + document
// ---------------------------------------------------------------------------

impl caps::ExternalOps for MacosBackend {
    fn create_external(
        &mut self,
        type_id: TypeId,
        type_name: &'static str,
        payload: &Rc<dyn Any>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        MacosBackend::create_external_impl(self, type_id, type_name, payload, a11y)
    }

    fn release_external(&mut self, node: &Self::Node) {
        MacosBackend::release_external_impl(self, node)
    }
}

impl caps::DocumentOps for MacosBackend {
}

// ---------------------------------------------------------------------------
// Style + assets
// ---------------------------------------------------------------------------

impl caps::StyleOps for MacosBackend {
    fn apply_style(&mut self, node: &Self::Node, style: &Rc<StyleRules>) {
        MacosBackend::apply_style_impl(self, node, style)
    }

    fn attach_states(&mut self, node: &Self::Node, setter: Rc<dyn Fn(StateBits, bool)>) {
        // Dispatch-site glue: hover/press/focus state flips can stage
        // writes when the style path routes states through signals — on
        // native this IS the live state path (no CSS pseudo-classes),
        // so the wrapper matters here, unlike web.
        let setter: Rc<dyn Fn(StateBits, bool)> = {
            let f = setter;
            Rc::new(move |bits, on| {
                f(bits, on);
                schedule_flush();
            })
        };
        MacosBackend::attach_states_impl(self, node, setter)
    }

    fn set_disabled(&mut self, node: &Self::Node, disabled: bool) {
        MacosBackend::set_disabled_impl(self, node, disabled)
    }
}

impl caps::AssetOps for MacosBackend {
    fn register_asset(&mut self, id: AssetId, kind: AssetTag, source: &AssetSource) {
        MacosBackend::register_asset_impl(self, id, kind, source)
    }

    fn unregister_asset(&mut self, id: AssetId, kind: AssetTag) {
        MacosBackend::unregister_asset_impl(self, id, kind)
    }

    fn register_typeface(
        &mut self,
        id: TypefaceId,
        family_name: &str,
        faces: &[TypefaceFace],
        fallback: SystemFallback,
    ) {
        MacosBackend::register_typeface_impl(self, id, family_name, faces, fallback)
    }

    fn unregister_typeface(&mut self, id: TypefaceId) {
        MacosBackend::unregister_typeface_impl(self, id)
    }
}

// ---------------------------------------------------------------------------
// A11y + animation + introspection
// ---------------------------------------------------------------------------

impl caps::A11yOps for MacosBackend {
    fn update_accessibility(
        &mut self,
        node: &Self::Node,
        a11y: &AccessibilityProps,
        inferred_role: Option<Role>,
    ) {
        MacosBackend::update_accessibility_impl(self, node, a11y, inferred_role)
    }

    fn announce_for_accessibility(&mut self, msg: &str, priority: LiveRegionPriority) {
        MacosBackend::announce_for_accessibility_impl(self, msg, priority)
    }
}

impl caps::AnimationOps for MacosBackend {
    fn set_animated_f32(&mut self, node: &Self::Node, prop: AnimProp, value: f32) {
        MacosBackend::set_animated_f32_impl(self, node, prop, value)
    }

    fn set_animated_color(&mut self, node: &Self::Node, prop: AnimProp, value: [f32; 4]) {
        MacosBackend::set_animated_color_impl(self, node, prop, value)
    }
}

impl caps::IntrospectionOps for MacosBackend {
    #[cfg(feature = "robot")]
    fn style_transition_active(&self, node: &Self::Node) -> bool {
        self.style_transition_active_impl(node)
    }

    fn frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        MacosBackend::frame_impl(self, node)
    }

    /// Top-left window coordinates: the conversion overlay anchoring
    /// already uses (`ViewOps::rect`). Unwired, `get_absolute_frame`
    /// answered `null` on macOS and the Inspector's element highlight had
    /// nothing to draw around.
    fn absolute_frame(&self, node: &Self::Node) -> Option<ViewportRect> {
        crate::imp::handles::absolute_rect_of_node(node as &dyn std::any::Any)
    }

    fn is_shown(&self, node: &Self::Node) -> Option<bool> {
        Some(crate::imp::handles::is_node_shown(node))
    }

    fn content_clip(&self, node: &Self::Node) -> Option<caps::ContentClip> {
        Some(crate::imp::handles::content_clip(node))
    }

    fn scroll_port(&self, node: &Self::Node, target: caps::ScrollTarget) -> Option<caps::ScrollPort> {
        crate::imp::handles::scroll_port(node, target)
    }

    fn set_scroll_offset(
        &self,
        node: &Self::Node,
        target: caps::ScrollTarget,
        x: f32,
        y: f32,
    ) -> Option<caps::NativeInjection> {
        crate::imp::handles::set_scroll_offset(node, target, x, y)
    }

    /// The window's first responder is the field (or the field editor
    /// editing for it); a `text_area` asks of its inner `NSTextView`.
    fn is_focused(&self, node: &Self::Node) -> Option<bool> {
        let target = crate::imp::editable_text_target(node.as_view());
        Some(crate::imp::view::holds_keyboard_focus(&target))
    }

    fn hit_contains(&self, node: &Self::Node, x: f32, y: f32) -> Option<bool> {
        crate::imp::native_input::hit_contains(node, x, y)
    }

    fn native_pointer(
        &self,
        node: &Self::Node,
        steps: &[caps::PointerStep],
    ) -> Option<caps::NativeInjection> {
        crate::imp::native_input::native_pointer(node, steps)
    }

    fn resize_window(&self, node: &Self::Node, width: f32, height: f32) -> Option<caps::NativeInjection> {
        crate::imp::native_input::resize_window(node, width, height)
    }

    fn native_key(&self, node: &Self::Node, press: &caps::KeyPress) -> Option<caps::NativeInjection> {
        crate::imp::native_input::native_key(node, press)
    }

    fn supports_native_introspection(&self) -> bool {
        MacosBackend::supports_native_introspection_impl(self)
    }

    fn introspect_native(&self, node: &Self::Node) -> Option<NativeNode> {
        MacosBackend::introspect_native_impl(self, node)
    }

    fn supports_screenshot(&self) -> bool {
        MacosBackend::supports_screenshot_impl(self)
    }

    fn capture_screenshot(&self, done: Box<dyn FnOnce(Result<Screenshot, String>)>) {
        MacosBackend::capture_screenshot_impl(self, done)
    }
}

// ---------------------------------------------------------------------------
// Batch + wire bindings
// ---------------------------------------------------------------------------

impl caps::BatchOps for MacosBackend {
}

impl caps::WireBindingOps for MacosBackend {
}

// ===========================================================================
// Native tests — the flush driver's dedup + mount-buffering interplay.
// These run on the cargo-test thread (no main-thread AppKit required):
// they exercise the scheduler-facing glue only. The Host/caps delegation
// and the boot path are exercised by building + launching
// `newcore-macos-smoke` (AppKit objects can only be constructed on the
// main thread, so there is no unit-test seam for them — same limitation
// as every other imp/ module; see the smoke crate).
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_world::{effect, signal};

    /// `idealyst dev --macos --local` connected the Inspector to a healthy
    /// app and showed an EMPTY component tree: nothing pointed the bridge
    /// transport at the vocabulary registry the v2 realize path fills, so
    /// every verb answered from the shared substrate's legacy registry.
    /// Drives `list_components` through the shared bridge's dispatch —
    /// the path the TCP bridge's `poll` takes — and requires the
    /// vocabulary's component to come back.
    #[cfg(feature = "robot")]
    #[test]
    fn regression_macos_bridge_answers_from_the_vocabulary_registry() {
        use runtime_shared::__serde_json as serde_json;
        let _reg = runtime_vocabulary::robot::register_component("MacosProbe", Vec::new());
        install_robot_env();
        let out = runtime_shared::robot::bridge::invoke_command(
            "list_components",
            &serde_json::json!({}),
        )
        .expect("list_components");
        runtime_shared::robot::bridge::clear_verb_router();
        runtime_shared::robot::bridge::clear_async_verb_router();
        assert!(
            out.contains("\"MacosProbe\""),
            "the bridge must list components from the vocabulary registry; got {out}"
        );
    }

    /// `schedule_flush` queues exactly one deduped microtask; during a
    /// mount-buffering window it buffers (instead of dispatching to the
    /// main queue, which no test run loop would ever drain) and commits
    /// synchronously inside `drain_buffered_microtasks` — the exact
    /// interplay the boot path relies on (module docs, step 3).
    #[test]
    fn schedule_flush_dedups_and_commits_on_buffered_drain() {
        // Idempotent global install (first wins); the buffering window
        // below keeps every microtask on THIS thread.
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
    /// THE driver for timer/frame/future-poll surfaces on macOS — there
    /// is no NSEvent monitor or frame-tick timer (module docs). Regression: installing the hook and firing it
    /// after a staged write must commit the write on the next
    /// microtask drain, and clearing the hook must sever the path (a
    /// torn-down app's timers can't flush a dead world).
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
    /// one-value, key-outcome pass-through). These wrappers replace the
    /// removed NSEvent local monitor: an author callback invoked from
    /// inside an AppKit tracking loop (which bypasses monitors) still
    /// schedules its own flush.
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
    /// resize/rotation never re-fired breakpoint-dependent `when`s):
    /// the macOS resize seam ([`forward_viewport`], called by
    /// `LayoutObserverView::setFrameSize:` and `finish`'s deferred
    /// mirror right after their `set_viewport_size` write) must stage
    /// the size into the mounted world's viewport ctx from OUTSIDE
    /// `World::enter` and commit it through the flush driver, re-firing
    /// a breakpoint-reading effect exactly when the BUCKET changes —
    /// and must go inert once the sink is cleared (teardown). The
    /// AppKit `setFrameSize:` delivery itself needs a live window
    /// (smoke-crate territory, resize self-test phase 4); this is the
    /// closest host-reachable seam, exercising everything from the
    /// seam fn down.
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
            let last = Rc::new(Cell::new(Breakpoint::Xs));
            let runs_c = runs.clone();
            let last_c = last.clone();
            // Stand-in for the shell's `when(!sidebar_pinned(Lg))`.
            let _e = runtime_world::effect(move || {
                last_c.set(bp.get());
                runs_c.set(runs_c.get() + 1);
            });
            (ctx.size_signal(), runs, last)
        });
        world.flush();
        assert_eq!(runs.get(), 1);
        set_viewport_sink(Some(vp_sig));

        // The seam: fires outside `enter`, stages, flush commits.
        forward_viewport(runtime_shared::ViewportSize {
            width: 1280.0,
            height: 800.0,
        });
        assert_eq!(runs.get(), 1, "staged — commits at the turn boundary");
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(last.get(), Breakpoint::Xl, "bucket followed the resize");
        assert_eq!(runs.get(), 2);

        // Same-bucket resize: per-pixel change, no bucket flip, no
        // re-fire (memo equality cut).
        forward_viewport(runtime_shared::ViewportSize {
            width: 1290.0,
            height: 800.0,
        });
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(runs.get(), 2, "per-pixel resizes inside a bucket stay silent");

        // Cross back below the threshold — the hamburger's `when` flips.
        forward_viewport(runtime_shared::ViewportSize {
            width: 700.0,
            height: 800.0,
        });
        runtime_shared::scheduling::drain_buffered_microtasks();
        assert_eq!(last.get(), Breakpoint::Sm);
        assert_eq!(runs.get(), 3);

        // Teardown severs the route (what `stop` does): a late AppKit
        // resize callback forwards into a cleared sink and nothing is
        // staged or scheduled.
        set_viewport_sink(None);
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
    /// `enter` still covers. (The NSCollectionView machinery that
    /// invokes the wrapped callbacks needs a live AppKit run loop, so
    /// this unit test is the reachable host gate — the web/GPU legs
    /// carry the full row-mounting e2e.)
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
        // …which an ambient enter (the pre-`FLUSH_WORLD` mount window)
        // still covers for creation-side work.
        let sig2 = world.enter(|| enter_mounted_world(|| signal(8i32)));
        assert_eq!(world.enter(|| sig2.get()), 8);
    }

    /// `mounted_world` hands an embedded mount
    /// (`host_macos_desktop::mount`) the SAME world the boot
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
