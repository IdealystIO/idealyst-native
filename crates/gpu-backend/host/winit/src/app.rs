//! winit `ApplicationHandler` shim + the public [`run`] / [`run_with`]
//! entries.
//!
//! - Spins up the winit event loop + window + wgpu surface.
//! - Installs `render_wgpu::install_redraw_hook` so the
//!   core can wake the event loop when an animation or signal
//!   change needs another paint.
//! - Translates `winit::event::WindowEvent` values into the
//!   normalized `render_wgpu::input` event types and
//!   forwards them to the core's `Host`.
//! - Drives `RedrawRequested` through the core's `Renderer`.
//! - App-level pointer + app situation: mouse events already flow
//!   through `Host` (which routes MOUSE events to the app pointer sink);
//!   raw `DeviceEvent::MouseMotion` feeds locked movement;
//!   `Focused` / `Occluded` report `AppState::focused` / `visible`;
//!   pointer-lock and cursor-hiding requests come back out of the engine
//!   through [`Host::set_pointer_control_hook`] as
//!   [`AppEvent::Pointer`] and are applied to the window here (see
//!   [`App::apply_pointer_control`]). `AppState::reduce_motion` is not
//!   reported: winit has no API for the OS accessibility setting, so it
//!   keeps the framework default (`false`).

use std::rc::Rc;
use std::sync::Arc;

use render_api::{
    DeviceProfile, GestureEvent, GestureKind, Key, KeyEvent, KeyModifiers, PointerButton,
    PointerEvent, PointerId, ScrollEvent, ScrollPhase,
};
use render_wgpu::newcore::SceneElement;
use render_wgpu::{install_redraw_hook, Host, Painter, Renderer};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize};

// macOS-only: OS-level aspect-locked drag via a custom
// `NSWindowDelegate`. Its `windowWillResize:toSize:` callback
// fires for every proposed resize (interactive or programmatic)
// and returns an aspect-corrected size — AppKit then enforces
// it before painting the next frame, so drags track smoothly
// in both axes with no snap-back. All obj-c lives in this
// module, gated behind `cfg(target_os = "macos")`.
#[cfg(target_os = "macos")]
mod mac {
    use std::cell::Cell;

    use objc2::declare_class;
    use objc2::msg_send;
    use objc2::msg_send_id;
    use objc2::mutability;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2::ClassType;
    use objc2::DeclaredClass;
    use objc2_app_kit::{NSWindow, NSWindowDelegate};
    use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol, NSSize};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use winit::window::Window;

    /// Conservative title-bar height for a standard macOS window
    /// with traffic-light controls. AppKit's actual chrome can
    /// vary by 1–2 pt across versions, but the content aspect
    /// stays within a fraction of a percent of the target —
    /// invisible at typical window sizes.
    const TITLE_BAR_HEIGHT: f64 = 28.0;

    pub struct AspectLockIvars {
        /// Target ratio (content width / content height).
        aspect: Cell<f64>,
    }

    declare_class!(
        /// `NSWindowDelegate` subclass that constrains
        /// `windowWillResize:toSize:` to the device's aspect.
        pub struct AspectLock;

        unsafe impl ClassType for AspectLock {
            type Super = NSObject;
            type Mutability = mutability::MainThreadOnly;
            const NAME: &'static str = "IdealystAspectLock";
        }

        impl DeclaredClass for AspectLock {
            type Ivars = AspectLockIvars;
        }

        unsafe impl NSObjectProtocol for AspectLock {}

        unsafe impl NSWindowDelegate for AspectLock {
            #[method(windowWillResize:toSize:)]
            unsafe fn window_will_resize(
                &self,
                _sender: &NSWindow,
                proposed_frame: NSSize,
            ) -> NSSize {
                let aspect = self.ivars().aspect.get();

                // `proposed_frame` is the *frame* size AppKit
                // wants us to take, including title bar. Work in
                // content coords; the title bar is fixed-height
                // chrome that doesn't participate in the lock.
                let pw = proposed_frame.width;
                let ph = (proposed_frame.height - TITLE_BAR_HEIGHT).max(1.0);

                // Project `(pw, ph)` onto the aspect line
                // `h = w / aspect`. The closest point on that
                // line is what gives a smooth, anchor-agnostic
                // resize — both axes shift together along the
                // line, so corner drags don't ping-pong between
                // "lock width" and "lock height" decisions.
                //
                // Line direction (un-normalized): (aspect, 1).
                // t = ((aspect, 1) · (pw, ph)) / ((aspect, 1) · (aspect, 1))
                //   = (aspect * pw + ph) / (aspect² + 1)
                // Closest point: (t * aspect, t).
                let denom = aspect * aspect + 1.0;
                let t = (aspect * pw + ph) / denom.max(f64::EPSILON);
                let content_w = (t * aspect).max(1.0);
                let content_h = t.max(1.0);

                NSSize::new(content_w, content_h + TITLE_BAR_HEIGHT)
            }

            // We override NSWindow's delegate to install the
            // aspect lock above, which means winit's own
            // delegate — the one that normally translates
            // `windowWillClose:` into `WindowEvent::CloseRequested`
            // — is no longer attached. Without an explicit close
            // handler here, clicking the red traffic-light only
            // hides the window and leaves the process running.
            // Forwarding to winit's delegate is the "proper" fix but would
            // require holding its `Retained` and `super`-style
            // chaining; for the single-window simulator this
            // direct hook is simpler and correct.
            #[method(windowWillClose:)]
            unsafe fn window_will_close(&self, _notification: &objc2_foundation::NSNotification) {
                // OS reclaims every thread (owner park) so no
                // manual cleanup is strictly required. Multi-window will need to
                // skip the exit and instead post a Rust-side
                // notification that decrements an active-window
                // counter, calling exit only on the last close.
                //
                // `_exit` rather than `std::process::exit`:
                // the latter runs Rust's thread-local destructors
                // before exiting, and one of them ends up
                // accessing a TLS slot that's already been torn
                // down, panicking with "cannot access a Thread
                // Local Storage value during or after
                // destruction". `_exit(2)` is the raw POSIX
                // syscall — it terminates the process
                // immediately, skipping every destructor and
                // atexit hook. The OS still reclaims threads,
                // memory, and file descriptors.
                extern "C" {
                    fn _exit(code: i32) -> !;
                }
                _exit(0);
            }
        }
    );

    impl AspectLock {
        fn new(mtm: MainThreadMarker, aspect: f64) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(AspectLockIvars {
                aspect: Cell::new(aspect),
            });
            // SAFETY: `init` is the no-arg designated initializer
            // of `NSObject`; our subclass uses the same.
            unsafe { msg_send_id![super(this), init] }
        }
    }

    /// The `NSView` the GPU surface draws in: what platform views
    /// (`render_api::native_view`) attach under.
    pub fn surface_view(window: &Window) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else {
            return None;
        };
        Some(h.ns_view.cast())
    }

    /// The `NSWindow` behind `window`, for `runtime_shared`'s main-window
    /// seam (chrome SDKs: the menu bar, the toolbar, the dock icon).
    pub fn ns_window(window: &Window) -> Option<std::ptr::NonNull<std::ffi::c_void>> {
        ns_window_ptr(window).and_then(|w| std::ptr::NonNull::new(w.cast()))
    }

    /// The mouse in `window`'s content view, in points from its top left.
    /// For a file drag: winit 0.30 reports one with no position, and AppKit
    /// sends a view no mouse moves during a drag session.
    pub fn mouse_in_view(window: &Window) -> Option<(f64, f64)> {
        use objc2_foundation::NSPoint;
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else {
            return None;
        };
        let view = h.ns_view.as_ptr() as *mut AnyObject;
        if view.is_null() {
            return None;
        }
        // SAFETY: `view` is the live content NSView for the duration of the
        // `Window` borrow, and `-[NSView window]` a borrowed live NSWindow.
        // `+[NSEvent mouseLocation]` is screen coordinates;
        // `convertPointFromScreen:` (10.12+) and `convertPoint:fromView:nil`
        // take it to the view's own, whose y runs up unless it is flipped.
        unsafe {
            let win: *mut AnyObject = msg_send![view, window];
            if win.is_null() {
                return None;
            }
            let screen: NSPoint = msg_send![objc2::class!(NSEvent), mouseLocation];
            let in_window: NSPoint = msg_send![win, convertPointFromScreen: screen];
            Some(view_point(view, in_window))
        }
    }

    /// `in_window` (window coordinates) in `view`'s, from its top left.
    ///
    /// # Safety
    /// `view` is a live `NSView`.
    unsafe fn view_point(view: *mut AnyObject, in_window: objc2_foundation::NSPoint) -> (f64, f64) {
        use objc2_foundation::{NSPoint, NSRect};
        let in_view: NSPoint = msg_send![view, convertPoint: in_window, fromView: None::<&AnyObject>];
        let flipped: bool = msg_send![view, isFlipped];
        let bounds: NSRect = msg_send![view, bounds];
        let y = if flipped { in_view.y } else { bounds.size.height - in_view.y };
        (in_view.x, y)
    }

    /// The AppKit messages `mouse_in_view` sends, checked for their type
    /// encodings (objc2 verifies them in debug) on a bare `NSView`: no
    /// window is made or shown. `convertPointFromScreen:` needs a window
    /// and is the one left to a desktop run.
    #[cfg(test)]
    #[test]
    fn mouse_in_view_messages_match_appkit() {
        use objc2_foundation::NSPoint;
        // SAFETY: a fresh view, released at the end; class messages only.
        unsafe {
            let at: NSPoint = msg_send![objc2::class!(NSEvent), mouseLocation];
            assert!(at.x.is_finite() && at.y.is_finite());
            let view: *mut AnyObject = msg_send![objc2::class!(NSView), new];
            assert!(!view.is_null());
            let flipped: bool = msg_send![view, isFlipped];
            assert!(!flipped, "a plain NSView's y runs up");
            // A zero-size, windowless view: window coordinates are its own,
            // and y flips about its zero height.
            assert_eq!(view_point(view, NSPoint::new(5.0, 7.0)), (5.0, -7.0));
            let _: () = msg_send![view, release];
        }
    }

    fn ns_window_ptr(window: &Window) -> Option<*mut AnyObject> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(h) = handle.as_raw() else {
            return None;
        };
        let ns_view = h.ns_view.as_ptr() as *mut AnyObject;
        if ns_view.is_null() {
            return None;
        }
        // SAFETY: ns_view is a live NSView for the duration of
        // the surrounding Window borrow; `-[NSView window]`
        // returns a borrowed NSWindow pointer that's also alive.
        let win: *mut AnyObject = unsafe { msg_send![ns_view, window] };
        if win.is_null() { None } else { Some(win) }
    }

    /// Install an aspect-lock delegate on `window`. The returned
    /// `Retained<AspectLock>` must be held by the caller for the
    /// lifetime of the window — NSWindow only weak-references
    /// its delegate, so dropping this would unhook the lock.
    pub fn install_aspect_lock(
        window: &Window,
        content_w: f64,
        content_h: f64,
    ) -> Option<Retained<AspectLock>> {
        let mtm = MainThreadMarker::new()?;
        let aspect = content_w / content_h.max(1.0);
        let delegate = AspectLock::new(mtm, aspect);

        let ns_window = ns_window_ptr(window)?;
        let proto: &ProtocolObject<dyn NSWindowDelegate> =
            ProtocolObject::from_ref(&*delegate);
        // SAFETY: `ns_window` is a live NSWindow; the protocol
        // object is a valid `id<NSWindowDelegate>` whose lifetime
        // is at least as long as the `Retained` we return.
        unsafe {
            let _: () = msg_send![ns_window, setDelegate: proto];
        }
        Some(delegate)
    }

    /// Cap the window's content area (in points = logical px) so
    /// it can't exceed the screen's visible work area. Works
    /// alongside the delegate — `setContentMaxSize:` bounds the
    /// rect, the delegate keeps it aspect-correct within those
    /// bounds.
    pub fn set_content_max(window: &Window, max_w: f64, max_h: f64) {
        let Some(ns_window) = ns_window_ptr(window) else { return };
        let size = NSSize::new(max_w, max_h);
        // SAFETY: see `install_aspect_lock`.
        unsafe {
            let _: () = msg_send![ns_window, setContentMaxSize: size];
        }
    }

    /// Aspect-correct content minimum, set alongside the
    /// delegate so the user can't drag a single axis below what
    /// the aspect lock can honor.
    pub fn set_content_min(window: &Window, min_w: f64, min_h: f64) {
        let Some(ns_window) = ns_window_ptr(window) else { return };
        let size = NSSize::new(min_w, min_h);
        // SAFETY: see `install_aspect_lock`.
        unsafe {
            let _: () = msg_send![ns_window, setContentMinSize: size];
        }
    }
}
use render_wgpu::PointerControl;
use winit::event::{
    DeviceEvent, DeviceId, ElementState, Ime, MouseButton, MouseScrollDelta, TouchPhase, WindowEvent,
};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::CursorGrabMode;
use winit::keyboard::{Key as WKey, KeyCode, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::gpu::{Gpu, GpuParts};
use crate::pacing::{Ask, FramePacer};

/// The toolkit window behind `window`, for chrome SDKs
/// (`runtime_shared::host::main_window`): the `NSWindow` on macOS, the
/// `HWND` on Windows. `None` elsewhere: X11 and Wayland windows are not
/// toolkit windows an SDK could add a menu bar or toolbar to.
fn native_window(window: &Window) -> Option<runtime_shared::backend::NativeWindow> {
    #[cfg(target_os = "macos")]
    {
        mac::ns_window(window).map(runtime_shared::backend::NativeWindow::AppKit)
    }
    #[cfg(target_os = "windows")]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = window.window_handle().ok()?;
        match handle.as_raw() {
            RawWindowHandle::Win32(h) => Some(runtime_shared::backend::NativeWindow::Win32(h.hwnd.get())),
            _ => None,
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = window;
        None
    }
}

#[derive(Debug)]
pub enum RunError {
    EventLoop(String),
    Render(String),
}

impl std::fmt::Display for RunError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunError::EventLoop(s) => write!(f, "event loop: {s}"),
            RunError::Render(s) => write!(f, "render: {s}"),
        }
    }
}

impl std::error::Error for RunError {}

/// Custom event the redraw hook posts to wake the winit loop.
#[derive(Debug, Clone, Copy)]
pub(crate) enum AppEvent {
    Redraw,
    /// Posted by the scheduler worker thread whenever a registered
    /// `after_ms` deadline has expired. The `user_event` handler calls
    /// [`crate::scheduler::drain_due`] to fire the matching closures on
    /// the main thread.
    SchedTick,
    /// A `raf_loop` pulse is due: drain due timers, then run every raf
    /// client once ([`crate::scheduler::tick_rafs`]).
    RafPulse,
    /// A pointer-lock / cursor-visibility request from the engine
    /// (`Host::set_pointer_control_hook`). Posted instead of applied
    /// in the hook because the hook runs while the backend is borrowed
    /// and the answer (`pointer_lock_changed`) re-enters it.
    Pointer(PointerControl),
    /// `set_fullscreen` from the app (`Host::set_fullscreen_hook`): enter
    /// (`true`) or leave borderless full-screen on the window's monitor.
    /// Posted so the window changes between author callbacks, not inside
    /// one.
    Fullscreen(bool),
    /// A spawned future's waker fired (from any thread): re-poll task
    /// `id` on the main thread. See [`crate::async_executor`].
    Poll(u64),
    /// The Robot asked for a screenshot. Posted instead of captured in
    /// the verb because the verb runs in the bridge's poll, away from
    /// the window's device and renderer; the waiting replies sit in
    /// `PENDING_SCREENSHOTS`.
    #[cfg(feature = "robot")]
    Screenshot,
    /// The worker requesting the adapter and device finished; its result
    /// is in `App::gpu_ready`. See [`crate::gpu::GpuRequest`].
    GpuReady,
    /// A check run's frame request: its window is hidden and gets no
    /// redraws, so the frame is run from here ([`crate::check_run`]).
    CheckFrame,
    /// A check run's delay is up: take its screenshot and exit.
    CheckShot,
}

/// Run `f` on the main thread once the window is up and the app is
/// mounted: the scheduler is installed and the event loop is turning.
/// For work that needs both, such as starting the Robot bridge, whose
/// poll is scheduler-driven and binds a socket nothing polls if started
/// before. Call before [`run`] / [`run_with`].
pub fn on_main_loop_start(f: impl FnOnce() + 'static) {
    MAIN_LOOP_START.with(|q| q.borrow_mut().push(Box::new(f)));
}

thread_local! {
    static MAIN_LOOP_START: std::cell::RefCell<Vec<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(feature = "robot")]
type ScreenshotReply = Box<dyn FnOnce(Result<runtime_shared::Screenshot, String>)>;

#[cfg(feature = "robot")]
thread_local! {
    static PENDING_SCREENSHOTS: std::cell::RefCell<Vec<ScreenshotReply>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Run the preview window until the user closes it. `skin`
/// drives every per-frame widget + keyboard paint call.
/// Runtime-server variant of [`run`]. Sets up the winit event
/// loop + wgpu surface + Host the same way, but instead of
/// mounting a local `app()` it spawns a
/// `RuntimeServerShell<WgpuBackend>` against `host.backend()`
/// (shared `Rc<RefCell<>>`) so the shell's `apply_batch` writes
/// and the renderer's per-frame reads land on the same backend.
///
/// Wired into [`RedrawRequested`] so the shell ticks once per
/// frame — pulling inbound commands, sending `RequestFrame` to
/// drive the sidecar's animation clock, reporting the viewport
/// so the sidecar's `page_ref.frame()` reads track the actual
/// window size.
///
/// `url` is the dev-server WebSocket URL the CLI bakes into the
/// wrapper at `idealyst dev` time via `IDEALYST_DEV_ENDPOINT`.
#[cfg(feature = "runtime-server")]
pub fn run_runtime_server(
    profile: DeviceProfile,
    skin: Rc<dyn Painter>,
    url: String,
) -> Result<(), RunError> {
    let event_loop: EventLoop<AppEvent> = EventLoop::with_user_event()
        .build()
        .map_err(|e| RunError::EventLoop(e.to_string()))?;
    let proxy = event_loop.create_proxy();
    install_redraw_hook(Box::new({
        let proxy = proxy.clone();
        move || {
            let _ = proxy.send_event(AppEvent::Redraw);
        }
    }));
    crate::scheduler::install(proxy.clone());
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App::new_runtime_server(profile, skin, url);
    app.proxy = Some(proxy);
    event_loop
        .run_app(&mut app)
        .map_err(|e| RunError::EventLoop(e.to_string()))
}

/// A deferred mount step, run inside `resumed` once the window + wgpu
/// surface + renderer exist — [`run_with`] calls
/// `render_wgpu::newcore::start` against the backend from inside it.
/// Boxed because [`App`] stores it until the event loop hands it a
/// surface.
type MountFn = Box<dyn FnOnce(&mut Host)>;

/// Boot the winit event loop, open the host window + wgpu surface,
/// mount `build()`'s tree, and run until the user closes the window.
/// Returns only on event-loop failure (window close exits the process).
///
/// Equivalent to [`run_with`] with a no-op registry seam.
pub fn run<F>(
    profile: DeviceProfile,
    skin: Rc<dyn Painter>,
    build: F,
) -> Result<(), RunError>
where
    F: FnOnce() -> SceneElement + 'static,
{
    run_with(profile, skin, |_| {}, build)
}

/// Like [`run`], but invokes `register` with the scene registry after
/// `register_builtins`, so apps/SDKs can add their own payload handlers
/// before the tree realizes.
///
/// Mount buffering: this host has NO buffering window (the winit
/// scheduler defers microtasks to its next drain on the event loop), so
/// `start`'s pre-`finish` drain is a no-op here; deferred build
/// microtasks land on the first event-loop turns after `resumed`.
/// Compare `host_appkit::run`, whose AppKit scheduler does buffer.
pub fn run_with<R, F>(
    profile: DeviceProfile,
    skin: Rc<dyn Painter>,
    register: R,
    build: F,
) -> Result<(), RunError>
where
    R: FnOnce(&mut render_wgpu::newcore::SceneRegistry<render_wgpu::WgpuBackend>) + 'static,
    F: FnOnce() -> SceneElement + 'static,
{
    // The profile's logical size is the author-visible viewport the
    // window opens at (a fixed device keeps it; a reflowing window
    // follows its resizes — `DeviceProfile::logical_size`). Captured
    // here for the pre-mount seed below.
    let logical = (
        profile.logical_size.0 as f32,
        profile.logical_size.1 as f32,
    );
    let mount: MountFn = Box::new(move |host: &mut Host| {
        // Seed the shared viewport TLS value BEFORE the build: the
        // world's `ViewportCtx` seeds from it at first breakpoint read,
        // so the first build classifies the real profile size instead
        // of 0-width `Xs` (the seam every other boot seeds — web reads
        // the window, macOS/iOS/Android sample their host views). This
        // windowed host owns the thread, so the TLS write is safe here
        // — the engine's `Host::set_viewport` deliberately doesn't
        // write it (embedded-simulator clobber; see
        // render_wgpu::newcore, "Viewport source"). LIVE pushes then
        // ride `Host::set_viewport` → `forward_viewport` — `resumed`'s
        // pre-mount `set_viewport` call lands before the sink is
        // installed (a no-op), so this seed is what the first build
        // classifies against.
        runtime_shared::set_viewport_size(runtime_shared::ViewportSize {
            width: logical.0,
            height: logical.1,
        });
        // `start` installs the flush driver (dispatch hook +
        // FLUSH_WORLD) + the viewport sink and returns the retained
        // app, which lives until the process exits with the event loop
        // (window close calls `process::exit`), so nothing is torn down from
        // the thread-locals' destructors, where a cleanup can abort.
        runtime_world::leave_worlds_at_thread_end();
        let app = render_wgpu::newcore::start(host.backend().clone(), register, build);
        std::mem::forget(app);
    });

    let check = crate::check_run::CheckRun::from_env();
    let mut builder = EventLoop::<AppEvent>::with_user_event();
    // A check run never activates the app: no Dock icon or menu bar, and
    // the user's focus stays where it is.
    #[cfg(target_os = "macos")]
    if check.is_some() {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder.with_activation_policy(ActivationPolicy::Prohibited).with_activate_ignoring_other_apps(false);
    }
    let event_loop: EventLoop<AppEvent> = builder.build().map_err(|e| RunError::EventLoop(e.to_string()))?;
    // Install the core's redraw hook to point at our event loop.
    // Any `render_wgpu::request_redraw()` call from inside
    // `apply_style`, the animator, etc. now wakes us up.
    let proxy = event_loop.create_proxy();
    install_redraw_hook(Box::new({
        let proxy = proxy.clone();
        move || {
            let _ = proxy.send_event(AppEvent::Redraw);
        }
    }));
    // Install the native scheduler BEFORE we start running the
    // event loop (and therefore before `resumed` mounts the user
    // tree). The welcome page — and most non-trivial apps — fire
    // `runtime_shared::after_ms` / `raf_loop` during their
    // `effect!` block; if the scheduler isn't installed by then,
    // those calls fall into the inert / synchronous fallbacks and
    // every author-driven animation freezes. (The flush driver
    // ALSO rides this scheduler — `schedule_microtask` + the
    // post-dispatch hook — so the install is load-bearing.)
    crate::scheduler::install(proxy.clone());
    event_loop.set_control_flow(ControlFlow::Wait);

    let mut app = App::new(profile, skin, mount);
    app.proxy = Some(proxy);
    app.check = check;
    event_loop
        .run_app(&mut app)
        .map_err(|e| RunError::EventLoop(e.to_string()))
}

/// Why the Robot's `set_viewport` can't size this window, or `None` when it
/// can. A fixed device screen (a phone or tablet profile) keeps its
/// device's viewport and only scales with the window, and a full-screen or
/// maximized window keeps the screen's size: either would leave the caller
/// waiting for a size that never comes. The messages are the desktop
/// backends' (macOS, Windows, Linux).
fn window_resize_refusal(reflow: bool, full_screen: bool, maximized: bool, width: f32, height: f32) -> Option<String> {
    if !(width.is_finite() && height.is_finite() && width >= 1.0 && height >= 1.0) {
        return Some(format!("set_viewport needs a width and height of at least 1, got {width} × {height}"));
    }
    if !reflow {
        return Some(
            "the window shows a fixed device screen, whose viewport is the device's: \
             run without a device profile to resize it"
                .into(),
        );
    }
    if full_screen {
        return Some("the window is full screen".into());
    }
    if maximized {
        return Some("the window is maximized".into());
    }
    None
}

/// The client size to lay out at: `current`, unless the window reports no
/// area (minimized on Windows), then the last size it had (`last`), and
/// 1×1 only before it ever had one.
fn usable_size(current: (u32, u32), last: Option<(u32, u32)>) -> (u32, u32) {
    match (current, last) {
        ((w, h), _) if w > 0 && h > 0 => (w, h),
        (_, Some((w, h))) if w > 0 && h > 0 => (w, h),
        ((w, h), _) => (w.max(1), h.max(1)),
    }
}

/// The logical viewport for a window: a reflowing one's live surface
/// (`(physical size, scale factor)`, once it exists) in logical px, else
/// the profile's fixed size.
fn logical_viewport(reflow: bool, profile: (u32, u32), surface: Option<((u32, u32), f64)>) -> (f32, f32) {
    match (reflow, surface) {
        (true, Some(((w, h), scale))) => {
            let scale = scale.max(0.001) as f32;
            (w as f32 / scale, h as f32 / scale)
        }
        _ => (profile.0 as f32, profile.1 as f32),
    }
}

/// Per-axis scale from physical surface px to content-logical
/// px. For a reflowing window both axes are the scale factor.
/// For a fixed device the macOS host pins the window's aspect
/// ratio via the NSWindowDelegate, so this is effectively a
/// uniform scale (with a sub-percent skew from the title-bar
/// approximation); on other platforms the axes can diverge and
/// the device canvas stretches non-uniformly.
#[derive(Clone, Copy)]
struct ViewportScale {
    /// Content's logical (CSS-px) size: the device profile's, or
    /// the live window's for a reflowing skin.
    logical: (f32, f32),
    /// Most recent physical surface size, in pixels.
    phys: (f32, f32),
}

impl ViewportScale {
    fn new(phys_surface: (u32, u32), logical: (f32, f32)) -> Self {
        Self {
            logical,
            phys: (phys_surface.0.max(1) as f32, phys_surface.1.max(1) as f32),
        }
    }

    /// Map physical pixel coords (winit's `PhysicalPosition`)
    /// directly to content-logical px. No bezel offset because
    /// content fills the full surface.
    fn physical_to_logical(&self, phys: (f32, f32)) -> (f32, f32) {
        (
            phys.0 * self.logical.0 / self.phys.0,
            phys.1 * self.logical.1 / self.phys.1,
        )
    }

    /// Full-surface viewport rect. Returned as
    /// `(x, y, w, h)` in physical px so it can be handed to
    /// `RenderPass::set_viewport` unchanged.
    fn surface_rect(&self) -> (f32, f32, f32, f32) {
        (0.0, 0.0, self.phys.0, self.phys.1)
    }

    /// Content-logical px per physical px, per axis.
    fn logical_per_phys(&self) -> (f32, f32) {
        (
            self.logical.0 / self.phys.0.max(1.0),
            self.logical.1 / self.phys.1.max(1.0),
        )
    }
}

struct App {
    profile: DeviceProfile,
    /// Deferred mount step (`render_wgpu::newcore::start` — see
    /// [`MountFn`]). Consumed on first
    /// `resumed`. None afterward. Mutually exclusive with
    /// `runtime_server_url`: local-mount mode supplies a mount
    /// closure, runtime-server mode supplies an app id and the shell
    /// is wired up post-resume.
    mount: Option<MountFn>,
    /// Set in runtime-server mode. On `resumed()` we spawn a
    /// `RuntimeServerShell<WgpuBackend>` against `host.backend()`
    /// (the same `Rc<RefCell<>>` the renderer reads from) so the
    /// shell's `apply_batch` and the renderer's per-frame reads
    /// stay in sync. The shell tick is driven from
    /// `RedrawRequested` further down. None in local-mount mode.
    #[cfg(feature = "runtime-server")]
    runtime_server_url: Option<String>,
    #[cfg(feature = "runtime-server")]
    runtime_server_shell: Option<std::rc::Rc<runtime_server_shell_native::RuntimeServerShell<render_wgpu::WgpuBackend>>>,
    /// The window, from `resumed` on. Up and taking events while the
    /// device is still being requested, before `gpu` exists.
    window: Option<Arc<Window>>,
    /// Where the device-request worker leaves its result before posting
    /// [`AppEvent::GpuReady`].
    gpu_ready: Arc<std::sync::Mutex<Option<Result<GpuParts, String>>>>,
    gpu: Option<Gpu>,
    renderer: Option<Renderer>,
    host: Host,
    /// Most recent physical→logical mapping for the surface.
    /// Refreshed on every `Resized` so the renderer's viewport
    /// and pointer translation always reflect the live window.
    viewport: ViewportScale,
    /// Cached modifier state. winit 0.30 delivers modifiers via a
    /// separate `ModifiersChanged` event, so we track them
    /// alongside the keyboard handler.
    modifiers: KeyModifiers,
    /// winit reports the pointer position via `CursorMoved` and
    /// the button state via `MouseInput` (positionless). Cache
    /// the last move so every `PointerEvent` we hand to the host
    /// has an authoritative position.
    last_pointer: (f32, f32),
    /// Files winit reported dropped (`WindowEvent::DroppedFile`, one event
    /// per file), handed to the host together in `about_to_wait`.
    pending_drop: Vec<std::path::PathBuf>,
    /// The cursor last set on the window, so it is set only on a change.
    shown_cursor: runtime_shared::Cursor,
    /// Most recent physical size we accepted, used to detect
    /// which dimension the user is dragging during a resize so
    /// the aspect-lock snaps along the *other* axis instead of
    /// fighting the drag.
    last_size: Option<PhysicalSize<u32>>,
    /// The skin's window is the app's own (`!Painter::fixed_logical_size`):
    /// the logical viewport follows the window and a resize reflows the
    /// app. Otherwise the profile's size is a device screen, scaled to fit.
    reflow: bool,
    /// Event-loop proxy the engine's pointer-control hook posts
    /// [`AppEvent::Pointer`] through. Set by `run_with` /
    /// `run_runtime_server` before the loop starts.
    proxy: Option<EventLoopProxy<AppEvent>>,
    /// Active pointer lock, if any, and how it is held: `Locked` where
    /// the OS pins the cursor (macOS), `Confined` + re-centering where it
    /// can only keep it inside the window (Windows, X11).
    lock: Option<CursorGrabMode>,
    /// The app asked to hide the cursor (independent of the lock, which
    /// always hides it).
    cursor_hidden: bool,
    /// macOS-only: retained `NSWindowDelegate` that enforces
    /// the device-aspect ratio on every interactive resize. The
    /// retain has to live as long as the window — NSWindow holds
    /// its delegate weakly.
    #[cfg(target_os = "macos")]
    _aspect_lock: Option<objc2::rc::Retained<mac::AspectLock>>,
    /// Optional AccessKit bridge — only present when the `a11y`
    /// feature is enabled. Constructed inside `resumed` once the
    /// window exists (AccessKit's adapter needs the window's
    /// platform handles + a live `&ActiveEventLoop`). Synced after
    /// every frame so the platform AX layer sees the wgpu
    /// backend's parallel semantics tree.
    #[cfg(feature = "a11y")]
    a11y_bridge: Option<host_wgpu_accesskit::WgpuAccessKitBridge>,
    /// Decides when a frame request becomes a redraw: at once, or held
    /// back while the window is behind another app's (see
    /// [`crate::pacing`]).
    pacer: FramePacer,
    /// Set for a check run (`IDEALYST_SCREENSHOT`, [`crate::check_run`]).
    check: Option<crate::check_run::CheckRun>,
    /// What the window's input method was last told: whether it is on,
    /// and the caret area (physical px) its candidate window sits by.
    ime: ImeSync,
}

/// The window's input method state as last sent to winit, so a frame only
/// calls `set_ime_allowed` / `set_ime_cursor_area` when it changed.
#[derive(Default, PartialEq)]
struct ImeSync {
    allowed: bool,
    area: Option<(i32, i32, u32, u32)>,
}

impl App {
    fn new(profile: DeviceProfile, skin: Rc<dyn Painter>, mount: MountFn) -> Self {
        // `Host::new` constructs the `WgpuBackend` eagerly (no GPU
        // device needed); the mount closure runs against it inside
        // `resumed`, once the window + renderer exist.
        let reflow = !skin.fixed_logical_size();
        let host = Host::new(skin, profile.color_scheme);
        let logical = (profile.logical_size.0 as f32, profile.logical_size.1 as f32);
        // Seeded with the profile's logical size at 1×; the
        // actual surface size is plugged in inside `resumed`.
        let viewport = ViewportScale::new(profile.logical_size, logical);
        Self {
            profile,
            mount: Some(mount),
            window: None,
            gpu_ready: Default::default(),
            gpu: None,
            renderer: None,
            host,
            viewport,
            modifiers: KeyModifiers::default(),
            last_pointer: (0.0, 0.0),
            pending_drop: Vec::new(),
            shown_cursor: runtime_shared::Cursor::Default,
            last_size: None,
            reflow,
            proxy: None,
            lock: None,
            cursor_hidden: false,
            #[cfg(feature = "runtime-server")]
            runtime_server_url: None,
            #[cfg(feature = "runtime-server")]
            runtime_server_shell: None,
            #[cfg(target_os = "macos")]
            _aspect_lock: None,
            #[cfg(feature = "a11y")]
            a11y_bridge: None,
            pacer: FramePacer::default(),
            check: None,
            ime: ImeSync::default(),
        }
    }

    /// Runtime-server variant of [`Self::new`]. The host wraps a
    /// fresh `WgpuBackend`; we'll spawn a
    /// `RuntimeServerShell<WgpuBackend>` against `host.backend()`
    /// (shared `Rc<RefCell<>>`) inside `resumed()` so the shell's
    /// `apply_batch` writes and the renderer's per-frame reads
    /// land on the same backend instance.
    #[cfg(feature = "runtime-server")]
    fn new_runtime_server(
        profile: DeviceProfile,
        skin: Rc<dyn Painter>,
        url: String,
    ) -> Self {
        let reflow = !skin.fixed_logical_size();
        let host = Host::new(skin, profile.color_scheme);
        let logical = (profile.logical_size.0 as f32, profile.logical_size.1 as f32);
        let viewport = ViewportScale::new(profile.logical_size, logical);
        Self {
            profile,
            mount: None,
            window: None,
            gpu_ready: Default::default(),
            gpu: None,
            renderer: None,
            host,
            viewport,
            modifiers: KeyModifiers::default(),
            last_pointer: (0.0, 0.0),
            pending_drop: Vec::new(),
            shown_cursor: runtime_shared::Cursor::Default,
            last_size: None,
            reflow,
            proxy: None,
            lock: None,
            cursor_hidden: false,
            runtime_server_url: Some(url),
            runtime_server_shell: None,
            #[cfg(target_os = "macos")]
            _aspect_lock: None,
            #[cfg(feature = "a11y")]
            a11y_bridge: None,
            pacer: FramePacer::default(),
            check: None,
            ime: ImeSync::default(),
        }
    }

    /// Aspect-lock the window: when winit reports a resize that
    /// doesn't match the device profile's aspect, request the
    /// nearest correct size along whichever axis the user wasn't
    /// dragging. Returns `true` if a correction was issued (the
    /// caller should then wait for the following `Resized` event
    /// rather than treating the off-aspect size as the new
    /// truth).
    ///
    /// On macOS this is a no-op — NSWindow.contentAspectRatio
    /// already constrains the drag at the OS level, so no
    /// post-hoc correction is needed (and fighting it would
    /// cause exactly the jank this method tries to fix).
    #[cfg_attr(target_os = "macos", allow(unused_variables))]
    fn enforce_aspect(&mut self, size: PhysicalSize<u32>) -> bool {
        if self.reflow {
            return false;
        }
        #[cfg(target_os = "macos")]
        {
            return false;
        }
        #[cfg(not(target_os = "macos"))]
        {
        const ASPECT_TOLERANCE: f32 = 0.005;
        let logical = (
            self.profile.logical_size.0 as f32,
            self.profile.logical_size.1 as f32,
        );
        let target_aspect = logical.0 / logical.1.max(1.0);
        let actual_aspect = size.width as f32 / size.height.max(1) as f32;
        if (actual_aspect - target_aspect).abs() <= ASPECT_TOLERANCE {
            return false;
        }
        // Pick the axis to preserve. If we have a previous size,
        // preserve the dimension the user changed the most — i.e.
        // the axis they were actively dragging. Otherwise default
        // to preserving width.
        let primary_is_width = match self.last_size {
            Some(prev) => {
                let dw = (size.width as i32 - prev.width as i32).abs();
                let dh = (size.height as i32 - prev.height as i32).abs();
                dw >= dh
            }
            None => true,
        };
        let (new_w, new_h) = if primary_is_width {
            let h = ((size.width as f32) / target_aspect).round() as u32;
            (size.width, h.max(1))
        } else {
            let w = ((size.height as f32) * target_aspect).round() as u32;
            (w.max(1), size.height)
        };
        if let Some(window) = self.window.as_ref() {
            let _ = window.request_inner_size(PhysicalSize::new(new_w, new_h));
        }
        true
        }
    }

    /// The device-request worker finished: configure the surface for the
    /// window's current size, make the renderer and draw the first frame.
    fn gpu_arrived(&mut self, event_loop: &ActiveEventLoop) {
        let Some(result) = self.gpu_ready.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        let Some(window) = self.window.clone() else { return };
        match result {
            Ok(parts) => {
                let gpu = Gpu::finish(parts, window.clone());
                self.renderer = Some(Renderer::new(&gpu.device, &gpu.queue, gpu.config.format));
                self.gpu = Some(gpu);
                self.refresh_viewport();
                self.ask_redraw();
                #[cfg(feature = "robot")]
                self.answer_screenshots();
            }
            Err(e) => {
                log::error!("gpu init failed: {e}");
                event_loop.exit();
            }
        }
    }

    /// The logical viewport: the profile's size, or for a reflowing
    /// window its live size (surface px over the scale factor).
    /// The window's client size, which the surface is configured to;
    /// known before the device is. A minimized window reports 0×0 on
    /// Windows, so it answers the last size the window had instead
    /// ([`usable_size`]).
    fn window_size(&self) -> Option<(u32, u32)> {
        let window = self.window.as_ref()?;
        let size = window.inner_size();
        Some(usable_size((size.width, size.height), self.last_size.map(|s| (s.width, s.height))))
    }

    fn logical_size(&self) -> (f32, f32) {
        let surface = self.window_size().zip(self.window.as_ref().map(|w| w.scale_factor()));
        logical_viewport(self.reflow, self.profile.logical_size, surface)
    }

    fn refresh_viewport(&mut self) {
        let logical = self.logical_size();
        if let (Some((width, height)), Some(window)) = (self.window_size(), self.window.as_ref()) {
            self.viewport = ViewportScale::new((width, height), logical);
            // Window points per logical px, for platform views placed in
            // the window's coordinates: 1 unless a fixed device size is
            // scaled into the window.
            let points = PhysicalSize::new(width, height).to_logical::<f32>(window.scale_factor());
            render_api::native_view::set_native_scale((
                points.width / logical.0.max(1.0),
                points.height / logical.1.max(1.0),
            ));
            // Display scale for `srcset` picks: surface pixels per logical
            // pixel, the larger axis (a letterboxed profile may differ by a
            // rounding pixel; sharper wins). Runs at window creation and on
            // every resize, which a scale change always brings. This host
            // owns the thread, so it seeds the shared value the world's
            // ctx starts from too (the engine's `Host` doesn't; see
            // `Host::set_display_scale`).
            let scale = (width as f32 / logical.0.max(1.0)).max(height as f32 / logical.1.max(1.0));
            runtime_shared::set_display_scale(scale);
            self.host.set_display_scale(scale);
        }
    }

    /// Apply an engine pointer request to the window and answer lock
    /// requests through `pointer_lock_changed`.
    ///
    /// Lock: winit `CursorGrabMode::Locked` first (macOS — the OS pins
    /// the cursor), else `Confined` (Windows / X11 support only that):
    /// the cursor is then kept at the window centre by
    /// [`Self::recenter_confined_cursor`] so it can never reach an edge.
    /// Either way movement is read from raw `DeviceEvent::MouseMotion`
    /// and cursor moves are not forwarded while locked. A refused grab
    /// answers `false`.
    fn apply_pointer_control(&mut self, control: PointerControl) {
        let Some(window) = self.window.clone() else {
            if matches!(control, PointerControl::Lock(true)) {
                self.host.pointer_lock_changed(false);
            }
            return;
        };
        match control {
            PointerControl::Lock(true) => {
                if self.lock.is_none() {
                    self.lock = GRAB_ATTEMPTS
                        .into_iter()
                        .find(|mode| window.set_cursor_grab(*mode).is_ok());
                    if self.lock == Some(CursorGrabMode::Confined) {
                        self.recenter_confined_cursor(&window);
                    }
                }
                window.set_cursor_visible(cursor_visible(self.cursor_hidden, self.lock.is_some()));
                self.host.pointer_lock_changed(self.lock.is_some());
            }
            PointerControl::Lock(false) => {
                self.release_pointer_lock(&window);
                self.host.pointer_lock_changed(false);
            }
            PointerControl::HideCursor(hidden) => {
                self.cursor_hidden = hidden;
                window.set_cursor_visible(cursor_visible(hidden, self.lock.is_some()));
            }
        }
    }

    /// Drop the OS grab (idempotent) and restore cursor visibility.
    fn release_pointer_lock(&mut self, window: &Window) {
        if self.lock.take().is_some() {
            let _ = window.set_cursor_grab(CursorGrabMode::None);
        }
        window.set_cursor_visible(cursor_visible(self.cursor_hidden, false));
    }

    /// `Confined` lock: park the cursor at the window centre so raw
    /// motion never stalls against an edge.
    fn recenter_confined_cursor(&self, window: &Window) {
        let size = window.inner_size();
        let _ = window.set_cursor_position(winit::dpi::PhysicalPosition::new(
            size.width as f64 / 2.0,
            size.height as f64 / 2.0,
        ));
    }

    /// Ask for a frame. Every frame request but the first and a resize's
    /// goes through here, so [`FramePacer`] can hold it back while the
    /// window is in the background.
    fn want_frame(&mut self) -> Ask {
        let ask = self.pacer.ask(std::time::Instant::now());
        if ask == Ask::Now {
            self.ask_redraw();
        }
        ask
    }

    /// Ask for a frame: the window's redraw, or in a check run (hidden
    /// window, no redraws) a [`AppEvent::CheckFrame`].
    fn ask_redraw(&self) {
        if self.check.is_some() {
            if let Some(proxy) = self.proxy.as_ref() {
                let _ = proxy.send_event(AppEvent::CheckFrame);
            }
        } else if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }

    /// A check run's delay is up: draw the tree offscreen at the window's
    /// size, write the PNG and exit (0 written, 1 not). Before the device
    /// has arrived it asks again shortly.
    fn take_check_shot(&mut self) {
        let Some(check) = self.check.clone() else { return };
        let (Some(gpu), Some(renderer)) = (self.gpu.as_ref(), self.renderer.as_mut()) else {
            if let Some(proxy) = self.proxy.clone() {
                post_after(proxy, std::time::Duration::from_millis(100), AppEvent::CheckShot);
            }
            return;
        };
        let size = (gpu.config.width, gpu.config.height);
        let rgba = render_wgpu::capture::render_rgba(
            renderer,
            &self.host,
            &gpu.device,
            &gpu.queue,
            gpu.config.format,
            self.viewport.logical,
            size,
        );
        let saved = render_wgpu::capture::encode_png(rgba, size.0, size.1).and_then(|png| check.save(&png));
        match saved {
            Ok(()) => {
                eprintln!("[host-winit] screenshot {}x{} written to {}", size.0, size.1, check.path.display());
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("[host-winit] screenshot failed: {e}");
                std::process::exit(1);
            }
        }
    }

    /// Show the cursor the host worked out for what the mouse is over
    /// (`Host::cursor`), when it changed.
    /// Where a file drag is, in content-logical px. winit 0.30 gives a file
    /// hover or drop no position, and a window gets no cursor moves during
    /// a system drag, so on macOS the host asks AppKit for the mouse
    /// (`mac::mouse_in_view`); elsewhere it is the last cursor position
    /// winit reported.
    fn file_drag_position(&self) -> (f32, f32) {
        #[cfg(target_os = "macos")]
        if let Some(window) = &self.window {
            if let Some((x, y)) = mac::mouse_in_view(window) {
                let scale = window.scale_factor();
                return self.viewport.physical_to_logical(((x * scale) as f32, (y * scale) as f32));
            }
        }
        self.last_pointer
    }

    fn sync_cursor(&mut self) {
        let cursor = self.host.cursor();
        if cursor == self.shown_cursor {
            return;
        }
        self.shown_cursor = cursor;
        if let Some(window) = self.window.as_ref() {
            window.set_cursor(cursor_icon(cursor));
        }
    }

    /// Point the `raf_loop` pulse at the pacer's current rate.
    fn apply_pacing(&self) {
        crate::scheduler::set_raf_period(self.pacer.raf_period());
        #[cfg(target_os = "macos")]
        crate::display_link::set_foreground(self.pacer.in_front());
    }

    /// Read the refresh rate of the monitor the window is on, which pulses
    /// it where no display link does.
    fn sync_refresh(&mut self) {
        if self.pacer.has_display_link() {
            return;
        }
        let Some(window) = self.window.as_ref() else {
            return;
        };
        let rate = window.current_monitor().and_then(|m| m.refresh_rate_millihertz());
        if self.pacer.set_refresh(rate) {
            self.apply_pacing();
        }
    }

    /// The window moved to or from the front, or was covered or shown:
    /// pace frames and the `raf_loop` pulse for its new state.
    /// A frame the surface skipped while the window was covered or still
    /// opening is drawn here, as is one the background pacing held back
    /// once the window is in front.
    ///
    /// Returns whether it asked for a frame.
    fn window_state_changed(&mut self) -> bool {
        self.sync_refresh();
        self.apply_pacing();
        let draw = self.pacer.take_owed(std::time::Instant::now());
        if draw {
            self.ask_redraw();
        }
        draw
    }

    /// A `SchedTick`: run the due `after_ms` closures. Asks for no frame
    /// itself: work that changed the scene asked through the backend's
    /// redraw hook, and an idle timer (an app's polling pump) must not
    /// redraw the window.
    fn sched_tick(&mut self) {
        crate::scheduler::drain_due();
    }

    /// A raf pulse: [`Self::sched_tick`]'s timers, then the `raf_loop`
    /// clients. Like it, asks for no frame itself.
    fn raf_pulse(&mut self) {
        crate::scheduler::drain_due();
        crate::scheduler::tick_rafs();
    }

    /// Draw and present one frame: what `RedrawRequested` does, and
    /// what a resize does at once.
    fn redraw(&mut self) {
        self.pacer.drew(std::time::Instant::now());
        // Wayland reports no `Moved`: a drawn frame is where a change of
        // monitor shows.
        self.sync_refresh();
        // Runtime-server tick: pulls inbound commands +
        // applies them through the shared backend the
        // renderer is about to read, sends RequestFrame so
        // the sidecar advances its animation clock, and
        // reports the viewport so welcome's planet-orbit
        // math (and anything reading `page_ref.frame()`)
        // tracks window resizes. Has to happen BEFORE
        // `render_frame` so this frame paints the post-
        // apply scene. No-op in local-mount mode.
        #[cfg(feature = "runtime-server")]
        if let Some(shell) = &self.runtime_server_shell {
            let (width, height) = self.logical_size();
            let viewport = Some(runtime_server_shell_native::WireViewport { width, height });
            shell.tick(viewport);
            // The shell may have applied new SetAnimated
            // values; keep the redraw loop alive so the
            // animator's next frame paints too.
            self.want_frame();
        }
        let outcome = self.render_frame();
        self.frame_done(outcome);
        self.sync_ime();
        // The frame's layout re-checked the hover: content that moved
        // under a still mouse may want another cursor.
        self.sync_cursor();
    }

    /// Turn the window's input method on while a field that takes one is
    /// focused (`Host::ime_wanted`), and keep its candidate window by the
    /// caret. With IME off, winit hands a dead key or a CJK input method's
    /// keys over as plain key presses, so neither can compose. Run after
    /// each frame: that is when focus and the caret's drawn place settle.
    fn sync_ime(&mut self) {
        let Some(window) = self.window.as_ref() else { return };
        let allowed = self.host.ime_wanted();
        let area = if allowed {
            self.host.ime_cursor_area().map(|(x, y, w, h)| {
                let to_phys = |p: (f32, f32)| (p.0 * self.viewport.phys.0 / self.viewport.logical.0.max(1.0), p.1 * self.viewport.phys.1 / self.viewport.logical.1.max(1.0));
                let (px, py) = to_phys((x, y));
                let (pw, ph) = to_phys((w, h));
                (px.round() as i32, py.round() as i32, pw.ceil().max(1.0) as u32, ph.ceil().max(1.0) as u32)
            })
        } else {
            None
        };
        let next = ImeSync { allowed, area };
        if next == self.ime {
            return;
        }
        if next.allowed != self.ime.allowed {
            window.set_ime_allowed(next.allowed);
        }
        if let Some((x, y, w, h)) = next.area.filter(|_| next.area != self.ime.area) {
            window.set_ime_cursor_area(PhysicalPosition::new(x, y), PhysicalSize::new(w, h));
        }
        self.ime = next;
    }

    /// Act on how a frame went. A frame that never reached the screen
    /// stays owed (see `FramePacer::skipped`): an idle scene asks for no
    /// other frame, so dropping it left a window launched in front gray.
    fn frame_done(&mut self, outcome: FrameOutcome) {
        match outcome {
            FrameOutcome::Ok => {}
            FrameOutcome::Reconfigure => {
                if let Some(gpu) = self.gpu.as_mut() {
                    let w = gpu.config.width;
                    let h = gpu.config.height;
                    gpu.resize(w, h);
                }
                self.pacer.skipped(std::time::Instant::now());
            }
            FrameOutcome::Skip => self.pacer.skipped(std::time::Instant::now()),
        }
    }

    /// Answer every waiting Robot `screenshot`: draw the current tree
    /// offscreen at the window's physical size and hand back the PNG.
    #[cfg(feature = "robot")]
    fn answer_screenshots(&mut self) {
        // Before the device arrives the replies stay queued;
        // `gpu_arrived` answers them.
        if self.gpu.is_none() {
            return;
        }
        let pending = PENDING_SCREENSHOTS.with(|q| std::mem::take(&mut *q.borrow_mut()));
        if pending.is_empty() {
            return;
        }
        let shot = match (self.gpu.as_ref(), self.renderer.as_mut()) {
            (Some(gpu), Some(renderer)) => {
                let size = (gpu.config.width, gpu.config.height);
                let rgba = render_wgpu::capture::render_rgba(
                    renderer,
                    &self.host,
                    &gpu.device,
                    &gpu.queue,
                    gpu.config.format,
                    self.viewport.logical,
                    size,
                );
                render_wgpu::capture::encode_png(rgba, size.0, size.1).map(|png| (png, size))
            }
            _ => Err("the window has no GPU surface yet".to_string()),
        };
        for done in pending {
            done(shot.clone().map(|(png, (width, height))| runtime_shared::Screenshot { png, width, height }));
        }
    }

    fn render_frame(&mut self) -> FrameOutcome {
        // A check run's hidden window has no surface to show: run the
        // frame's layout (its virtualizers, `on_layout` callbacks) and
        // animation tick, and let the screenshot draw it.
        if self.check.is_some() {
            render_wgpu::lay_out(self.host.backend(), [self.viewport.logical.0, self.viewport.logical.1]);
            if self.host.tick() {
                render_wgpu::request_redraw();
            }
            return FrameOutcome::Ok;
        }
        let Some(gpu) = self.gpu.as_mut() else { return FrameOutcome::Ok };
        let Some(renderer) = self.renderer.as_mut() else { return FrameOutcome::Ok };
        // A backdrop asked for a see-through window since the last frame.
        gpu.sync_transparency();

        // Map every non-Success `CurrentSurfaceTexture` variant we care
        // about to our own outcome so the caller's match doesn't need to
        // know wgpu internals.
        let surface_tex = match gpu.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated
            | wgpu::CurrentSurfaceTexture::Lost => return FrameOutcome::Reconfigure,
            wgpu::CurrentSurfaceTexture::Timeout
            | wgpu::CurrentSurfaceTexture::Occluded
            | wgpu::CurrentSurfaceTexture::Validation => return FrameOutcome::Skip,
        };
        let view = surface_tex
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let logical = self.viewport.logical;
        renderer.render(
            &self.host,
            &gpu.device,
            &gpu.queue,
            &view,
            logical,
            self.viewport.surface_rect(),
        );
        gpu.queue.present(surface_tex);

        // Project the wgpu backend's parallel a11y tree into the
        // platform AX layer. Cheap on no-change frames (the bridge
        // hashes the tree and skips identical pushes). Also drains
        // any pending live-region announcements (`announce_for_
        // accessibility` calls from the framework's effect handlers)
        // so screen readers speak them right after the visual frame
        // they correspond to.
        //
        // The bridge's `drain_announcements` API takes `&mut S` +
        // `&B` so the source and backend can be different objects.
        // When they're the same WgpuBackend instance, we'd need
        // simultaneous `&mut` and `&` to the same RefCell borrow,
        // which Rust rejects. Workaround: pre-drain into a local
        // `Vec`, wrap it in a tiny `AnnouncementSource` that emits
        // the pre-drained payload, then call the bridge with a
        // disjoint borrow.
        #[cfg(feature = "a11y")]
        if let Some(bridge) = self.a11y_bridge.as_mut() {
            use host_wgpu_accesskit::AnnouncementSource;
            use runtime_shared::accessibility::LiveRegionPriority;

            struct PreDrained(Vec<(String, LiveRegionPriority)>);
            impl AnnouncementSource for PreDrained {
                fn drain(&mut self) -> Vec<(String, LiveRegionPriority)> {
                    std::mem::take(&mut self.0)
                }
            }

            let backend_rc = self.host.backend();
            // Mut-borrow: drain announcements into a local Vec.
            let pending = {
                let mut be = backend_rc.borrow_mut();
                be.drain_pending_announcements()
            };
            // Re-borrow as `&` for the tree dump + adapter push.
            let backend = backend_rc.borrow();
            bridge.sync(&*backend);
            if !pending.is_empty() {
                let mut source = PreDrained(pending);
                bridge.drain_announcements(&mut source, &*backend);
            }
        }

        // If any tween / drawer needs another frame, route the
        // wake-up through the event-loop proxy
        // (`render_wgpu::request_redraw()` → `AppEvent::Redraw`
        // → `user_event` → `window.request_redraw`). Calling
        // `gpu.window.request_redraw()` directly from inside
        // the `RedrawRequested` handler is silently coalesced
        // on macOS — a slow animation source would break the
        // chain and stall the redraw loop.
        if self.host.tick() {
            render_wgpu::request_redraw();
        }
        FrameOutcome::Ok
    }
}

/// Outcome of a single render-frame pump: the subset of wgpu's
/// `CurrentSurfaceTexture` the redraw loop needs to act on, without
/// leaking wgpu types up to the event-handler arm.
enum FrameOutcome {
    /// Frame rendered (or no-op because gpu / renderer not initialized yet).
    Ok,
    /// Surface needs reconfigure (outdated / lost).
    Reconfigure,
    /// Frame skipped (timeout / occluded / validation); it stays owed.
    Skip,
}

// ---------------------------------------------------------------------------
// winit → normalized event translation
// ---------------------------------------------------------------------------

/// Grab modes tried, in order, for a pointer lock (see
/// [`App::apply_pointer_control`]).
const GRAB_ATTEMPTS: [CursorGrabMode; 2] = [CursorGrabMode::Locked, CursorGrabMode::Confined];

/// winit's shape for a style `cursor`. Every `Cursor` has a winit icon of
/// the same name; `Auto` resolves (in `Host::cursor`) before it gets here
/// and shows the arrow if it does.
fn cursor_icon(cursor: runtime_shared::Cursor) -> winit::window::CursorIcon {
    use runtime_shared::Cursor;
    use winit::window::CursorIcon;
    match cursor {
        Cursor::Auto | Cursor::Default => CursorIcon::Default,
        Cursor::Pointer => CursorIcon::Pointer,
        Cursor::Text => CursorIcon::Text,
        Cursor::Wait => CursorIcon::Wait,
        Cursor::Progress => CursorIcon::Progress,
        Cursor::Help => CursorIcon::Help,
        Cursor::NotAllowed => CursorIcon::NotAllowed,
        Cursor::Move => CursorIcon::Move,
        Cursor::Grab => CursorIcon::Grab,
        Cursor::Grabbing => CursorIcon::Grabbing,
        Cursor::Crosshair => CursorIcon::Crosshair,
        Cursor::ColResize => CursorIcon::ColResize,
        Cursor::RowResize => CursorIcon::RowResize,
        Cursor::EwResize => CursorIcon::EwResize,
        Cursor::NsResize => CursorIcon::NsResize,
    }
}

/// The cursor is shown unless the app hid it or the pointer is locked.
fn cursor_visible(hidden: bool, locked: bool) -> bool {
    !hidden && !locked
}

/// Logical px one wheel "line" (winit `LineDelta`, a mouse-wheel notch)
/// scrolls — the framework-wide notch distance, shared with every native
/// backend so a wheel turn moves the same everywhere.
const LINE_HEIGHT_PX: f32 = runtime_shared::pointer_input::WHEEL_NOTCH_PX;

/// winit wheel delta → content-logical px in the web `deltaY` sign
/// (positive = wheel toward the user = content scrolls down). winit's
/// own sign is the opposite ("positive y = wheel up"), so both units are
/// negated. `logical_per_phys` scales `PixelDelta` (physical px).
fn wheel_delta(delta: MouseScrollDelta, logical_per_phys: (f32, f32)) -> (f32, f32) {
    match delta {
        MouseScrollDelta::LineDelta(x, y) => (-x * LINE_HEIGHT_PX, -y * LINE_HEIGHT_PX),
        MouseScrollDelta::PixelDelta(p) => (
            -(p.x as f32) * logical_per_phys.0,
            -(p.y as f32) * logical_per_phys.1,
        ),
    }
}

/// Post `event` to the loop after `delay`, from a short-lived thread.
fn post_after(proxy: EventLoopProxy<AppEvent>, delay: std::time::Duration, event: AppEvent) {
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let _ = proxy.send_event(event);
    });
}

/// The scheme to report for the window's OS appearance `theme`, when the
/// profile follows the system (`ColorScheme::Auto`). A profile that pins
/// `Light` or `Dark` (a simulator skin, an app's own choice) keeps it
/// whatever the OS says. `None` too when the platform can't tell
/// (`Window::theme` is `None` on some Linux desktops).
fn followed_scheme(profile: runtime_shared::ColorScheme, theme: Option<winit::window::Theme>) -> Option<runtime_shared::ColorScheme> {
    use runtime_shared::ColorScheme;
    if profile != ColorScheme::Auto {
        return None;
    }
    theme.map(|t| match t {
        winit::window::Theme::Light => ColorScheme::Light,
        winit::window::Theme::Dark => ColorScheme::Dark,
    })
}

/// A winit trackpad pinch / rotation → the render side's gesture, in
/// the framework's `WheelEvent` units, converted exactly as the native
/// AppKit backend converts `magnify:` / `rotateWithEvent:` (winit hands
/// over the same `NSEvent` values): `magnification` is the fraction to
/// add, so `scale = 1 + delta`; `rotation` is degrees,
/// counter-clockwise positive, and the framework's is radians,
/// clockwise positive. `None` for any other event, and for a non-finite
/// delta (winit documents that a pinch's may be NaN).
fn trackpad_gesture(event: &WindowEvent, position: (f32, f32)) -> Option<GestureEvent> {
    let kind = match *event {
        WindowEvent::PinchGesture { delta, .. } if delta.is_finite() => {
            GestureKind::Zoom { scale: 1.0 + delta as f32 }
        }
        WindowEvent::RotationGesture { delta, .. } if delta.is_finite() => {
            GestureKind::Rotate { radians: -delta.to_radians() }
        }
        _ => return None,
    };
    Some(GestureEvent { position, kind })
}

fn winit_button_to_pointer(b: MouseButton) -> Option<PointerButton> {
    match b {
        MouseButton::Left => Some(PointerButton::Primary),
        MouseButton::Right => Some(PointerButton::Secondary),
        MouseButton::Middle => Some(PointerButton::Middle),
        MouseButton::Back => Some(PointerButton::Other(3)),
        MouseButton::Forward => Some(PointerButton::Other(4)),
        MouseButton::Other(n) => Some(PointerButton::Other(n)),
    }
}

fn winit_key(event: &winit::event::KeyEvent, modifiers: KeyModifiers) -> KeyEvent {
    translate_key(
        &event.logical_key,
        event.physical_key,
        event.text.as_deref(),
        event.state.is_pressed(),
        event.repeat,
        modifiers,
    )
}

/// Pure half of [`winit_key`] (winit's `KeyEvent` has a private
/// platform field, so tests can't build one).
fn translate_key(
    logical: &WKey,
    physical: PhysicalKey,
    text: Option<&str>,
    pressed: bool,
    repeat: bool,
    modifiers: KeyModifiers,
) -> KeyEvent {
    let key = match logical {
        WKey::Named(NamedKey::Backspace) => Key::Backspace,
        WKey::Named(NamedKey::Delete) => Key::Delete,
        WKey::Named(NamedKey::Enter) => Key::Enter,
        WKey::Named(NamedKey::Escape) => Key::Escape,
        WKey::Named(NamedKey::Tab) => Key::Tab,
        WKey::Named(NamedKey::ArrowLeft) => Key::ArrowLeft,
        WKey::Named(NamedKey::ArrowRight) => Key::ArrowRight,
        WKey::Named(NamedKey::ArrowUp) => Key::ArrowUp,
        WKey::Named(NamedKey::ArrowDown) => Key::ArrowDown,
        WKey::Named(NamedKey::Home) => Key::Home,
        WKey::Named(NamedKey::End) => Key::End,
        WKey::Named(NamedKey::PageUp) => Key::PageUp,
        WKey::Named(NamedKey::PageDown) => Key::PageDown,
        WKey::Named(NamedKey::Insert) => Key::Insert,
        WKey::Named(NamedKey::Shift) => Key::Shift,
        WKey::Named(NamedKey::Control) => Key::Control,
        WKey::Named(NamedKey::Alt | NamedKey::AltGraph) => Key::Alt,
        // winit's `Super` is the Web spec's `Meta` (winit keyboard docs).
        WKey::Named(NamedKey::Super | NamedKey::Meta) => Key::Meta,
        WKey::Named(NamedKey::CapsLock) => Key::CapsLock,
        WKey::Named(named) => match function_key_number(*named) {
            Some(n) => Key::F(n),
            // Space is a character key: its text (" ") is what a text
            // input types and what the Web `key` is.
            None if *named == NamedKey::Space => Key::Character,
            None => Key::Unknown,
        },
        WKey::Character(_) => Key::Character,
        _ => Key::Unknown,
    };
    // winit only attaches `text` to presses. A release still needs its
    // character for the app-level `key` ("w" up, not "" up), so fall
    // back to the logical key there; the focused-input path ignores
    // releases, so this never types anything.
    let text = match (text, pressed, logical) {
        (Some(t), _, _) => Some(t.to_string()),
        (None, false, WKey::Character(c)) => Some(c.to_string()),
        (None, false, WKey::Named(NamedKey::Space)) => Some(" ".to_string()),
        _ => None,
    };
    KeyEvent {
        key,
        text,
        modifiers,
        pressed,
        code: web_code(physical),
        repeat: pressed && repeat,
    }
}

fn function_key_number(named: NamedKey) -> Option<u8> {
    use NamedKey::*;
    Some(match named {
        F1 => 1, F2 => 2, F3 => 3, F4 => 4, F5 => 5, F6 => 6, F7 => 7, F8 => 8,
        F9 => 9, F10 => 10, F11 => 11, F12 => 12, F13 => 13, F14 => 14, F15 => 15,
        F16 => 16, F17 => 17, F18 => 18, F19 => 19, F20 => 20, F21 => 21, F22 => 22,
        F23 => 23, F24 => 24,
        _ => return None,
    })
}

/// Web `KeyboardEvent.code` for a winit physical key; empty when winit
/// couldn't identify it.
///
/// winit's `KeyCode` variants are named after the W3C `code` values
/// ("KeyA", "Digit1", "ArrowUp", "Space", "ShiftLeft", "NumpadEnter",
/// "F5", …), so the variant name IS the code — with the one documented
/// exception (winit `keyboard.rs` docs on `KeyCode`): the spec's
/// "MetaLeft"/"MetaRight" are winit's `SuperLeft`/`SuperRight`. Going
/// through the derived `Debug` name keeps this table from drifting as
/// winit adds variants; the unit tests pin the names games rely on.
fn web_code(physical: PhysicalKey) -> String {
    match physical {
        PhysicalKey::Code(KeyCode::SuperLeft) => "MetaLeft".to_string(),
        PhysicalKey::Code(KeyCode::SuperRight) => "MetaRight".to_string(),
        PhysicalKey::Code(code) => format!("{code:?}"),
        PhysicalKey::Unidentified(_) => String::new(),
    }
}

// ---------------------------------------------------------------------------
// ApplicationHandler
// ---------------------------------------------------------------------------

impl ApplicationHandler<AppEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let mut attrs = Window::default_attributes()
            .with_title(self.profile.title.clone())
            .with_inner_size(LogicalSize::new(
                self.profile.logical_size.0 as f64,
                self.profile.logical_size.1 as f64,
            ))
            // Intentionally no `with_min_inner_size` here. winit
            // installs that min in non-aspect-correct shape and
            // macOS, when forced to honor both a free-shape min
            // and a content aspect ratio, lets one axis drift
            // off-aspect to satisfy both constraints — which
            // breaks vertical drags. The macOS branch below
            // installs an aspect-correct content-min directly.
            .with_resizable(true);
        if let Some((x, y)) = self.profile.position {
            attrs = attrs.with_position(LogicalPosition::new(x as f64, y as f64));
        }
        if self.check.is_some() {
            attrs = attrs.with_visible(false).with_active(false);
        }
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                log::error!("create_window failed: {e}");
                event_loop.exit();
                return;
            }
        };
        let request = match Gpu::start(&window) {
            Ok(r) => r,
            Err(e) => {
                log::error!("gpu init failed: {e}");
                event_loop.exit();
                return;
            }
        };
        self.window = Some(window.clone());
        // A check run's hidden window is on no display, so its link would
        // never tick.
        #[cfg(target_os = "macos")]
        if self.check.is_none() && mac::surface_view(&window).is_some_and(crate::display_link::attach) {
            self.pacer.use_display_link();
        }
        // Chrome SDKs (menu bar, toolbar, app icon) reach the window
        // through runtime-shared. Before the mount, so the root finds it.
        runtime_shared::backend::install_main_window(native_window(&window));
        // The window SDK's backdrop makes the surface see-through; the
        // next frame reconfigures it.
        runtime_shared::backend::install_window_transparency_changed(Some(render_wgpu::request_redraw));
        // Platform views an SDK places over the surface (a web view)
        // attach to the surface's view. Set before the mount below, which
        // builds them.
        #[cfg(target_os = "macos")]
        render_api::native_view::set_native_parent(
            mac::surface_view(&window).map(|ns_view| render_api::native_view::NativeParent::AppKit { ns_view }),
        );
        // Windows: child windows of the window itself, which the surface
        // fills.
        #[cfg(target_os = "windows")]
        render_api::native_view::set_native_parent(match native_window(&window) {
            Some(runtime_shared::backend::NativeWindow::Win32(hwnd)) => std::ptr::NonNull::new(hwnd as *mut std::ffi::c_void)
                .map(|hwnd| render_api::native_view::NativeParent::Win32 { hwnd }),
            _ => None,
        });
        // The adapter and device come on a worker: the first request in a
        // process can take seconds, and the window must stay live
        // meanwhile. Everything below (the mount, the a11y bridge, the
        // Robot) needs no device; the first frame waits for `GpuReady`.
        match self.proxy.clone() {
            Some(proxy) => {
                let slot = self.gpu_ready.clone();
                std::thread::Builder::new()
                    .name("wgpu-device".into())
                    .spawn(move || {
                        let result = request.run();
                        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(result);
                        let _ = proxy.send_event(AppEvent::GpuReady);
                    })
                    .expect("spawn the wgpu device thread");
            }
            // No loop to post to: finish here.
            None => {
                *self.gpu_ready.lock().unwrap_or_else(|e| e.into_inner()) = Some(request.run());
                self.gpu_arrived(event_loop);
            }
        }
        self.refresh_viewport();

        // AccessKit bridge — must be constructed before the window
        // is visible. The bridge owns its `accesskit_winit::Adapter`
        // and routes the framework's parallel a11y tree into the
        // platform AX layer (UIA / AT-SPI / NSAccessibility). The
        // activation callback fires the first time a screen reader
        // connects; we just log so the dev sees AT engagement, but
        // the next `sync` call will push the tree regardless.
        #[cfg(feature = "a11y")]
        {
            let window_ref = window.clone();
            self.a11y_bridge = Some(host_wgpu_accesskit::WgpuAccessKitBridge::new(
                event_loop,
                &window_ref,
                || {
                    log::debug!("[a11y] AccessKit activation handler fired — AT connected");
                },
            ));
        }

        // macOS: pin the window's content aspect ratio so every
        // drag tracks smoothly — the OS will constrain the
        // mouse, so we never see an off-aspect Resized event.
        // Also cap the content height to ~90% of the visible
        // screen so a phone profile can't be stretched taller
        // than the user's display.
        #[cfg(target_os = "macos")]
        if !self.reflow {
            let logical_w = self.profile.logical_size.0 as f64;
            let logical_h = self.profile.logical_size.1 as f64;
            // Install the resize-time aspect lock. The delegate
            // is retained on `self` so AppKit's weak ref stays
            // valid for the window's lifetime.
            self._aspect_lock = mac::install_aspect_lock(&window, logical_w, logical_h);
            // Aspect-correct minimum so neither axis can be
            // dragged into a shape the aspect lock can't honor.
            // Pick a sensible content-min at ~25% of the device
            // size; below that the chrome looks broken anyway.
            const MIN_RATIO: f64 = 0.25;
            mac::set_content_min(
                &window,
                (logical_w * MIN_RATIO).floor(),
                (logical_h * MIN_RATIO).floor(),
            );
            if let Some(monitor) = window.current_monitor() {
                let sf = monitor.scale_factor().max(0.001);
                let mon_logical_h = monitor.size().height as f64 / sf;
                let mon_logical_w = monitor.size().width as f64 / sf;
                // Leave room for the menu bar + dock; 88% is the
                // usual rule of thumb across macOS screen layouts.
                const SCREEN_USE_RATIO: f64 = 0.88;
                let max_h = (mon_logical_h * SCREEN_USE_RATIO).floor();
                let aspect = logical_w / logical_h.max(1.0);
                let max_w_for_h = max_h * aspect;
                let max_w = max_w_for_h.min(mon_logical_w * SCREEN_USE_RATIO).floor();
                let max_h = (max_w / aspect).floor();
                mac::set_content_max(&window, max_w, max_h);
            }
        }
        // Hand the host the logical viewport size so the
        // on-screen keyboard can lay out against the bottom edge.
        // For a fixed device it never changes on resize (only the
        // scale does); a reflowing window pushes each new size from
        // `Resized`.
        let (w, h) = self.logical_size();
        self.host.set_viewport(w, h);
        // Now that the renderer is up, build the framework tree
        // (`render_wgpu::newcore::start`, supplied as the mount
        // closure).
        // Pointer lock / cursor hiding: the engine posts requests back
        // onto this loop (see `AppEvent::Pointer`).
        if let Some(proxy) = self.proxy.clone() {
            self.host.set_pointer_control_hook(move |control| {
                let _ = proxy.send_event(AppEvent::Pointer(control));
            });
        }
        // `set_fullscreen`: likewise posted (`AppEvent::Fullscreen`). Set
        // before the mount, which hands it to `set_fullscreen`.
        if let Some(proxy) = self.proxy.clone() {
            self.host.set_fullscreen_hook(move |on| {
                let _ = proxy.send_event(AppEvent::Fullscreen(on));
            });
        }
        // The Robot's `set_viewport`: size the content area, here and now.
        // It runs on this thread with the backend released, so it can
        // answer a refusal itself; the new size comes back as `Resized`,
        // which reflows the app.
        let resize = window.clone();
        let reflow = self.reflow;
        self.host.set_window_resize_hook(move |width, height| {
            if let Some(why) =
                window_resize_refusal(reflow, resize.fullscreen().is_some(), resize.is_maximized(), width, height)
            {
                return Err(why);
            }
            let _ = resize.request_inner_size(LogicalSize::new(f64::from(width), f64::from(height)));
            Ok(())
        });
        // Text fields copy to and paste from the system clipboard.
        self.host.set_clipboard(std::rc::Rc::new(render_wgpu::SystemClipboard));
        // `open_url` reaches the system browser or the scheme's handler.
        self.host.set_url_opener(url_opener::open);
        // The OS appearance, read before the mount so the app's first
        // theme is right; `ThemeChanged` follows it from here.
        if let Some(scheme) = followed_scheme(self.profile.color_scheme, window.theme()) {
            self.host.color_scheme_changed(scheme);
        }
        if let Some(mount) = self.mount.take() {
            mount(&mut self.host);
        }
        if let (Some(check), Some(proxy)) = (self.check.as_ref(), self.proxy.clone()) {
            post_after(proxy, check.delay, AppEvent::CheckShot);
        }
        // The live `screenshot` verb: queue the reply and wake the loop,
        // which draws a fresh frame offscreen and answers.
        #[cfg(feature = "robot")]
        if let Some(proxy) = self.proxy.clone() {
            let proxy = std::sync::Mutex::new(proxy);
            runtime_shared::robot::screenshot::register_native_screenshot(move |done| {
                PENDING_SCREENSHOTS.with(|q| q.borrow_mut().push(done));
                if let Ok(proxy) = proxy.lock() {
                    let _ = proxy.send_event(AppEvent::Screenshot);
                }
            });
        }
        for f in MAIN_LOOP_START.with(|q| std::mem::take(&mut *q.borrow_mut())) {
            f();
        }
        // App situation at boot: what winit can read up front. A
        // desktop window's primary pointer is a mouse/trackpad (Fine);
        // visibility starts true (the window was just shown) and
        // follows `Occluded`; reduce-motion has no winit API (default).
        {
            use runtime_shared::app_state::{report, AppStateChange};
            let focused = self.window.as_ref().map_or(true, |w| w.has_focus());
            self.pacer.set_focused(focused);
            self.sync_refresh();
            self.apply_pacing();
            report(AppStateChange::PrimaryPointer(runtime_shared::app_state::PointerKind::Fine));
            report(AppStateChange::Focused(focused));
            render_wgpu::newcore::schedule_flush();
        }
        // Runtime-server mode: spawn the shell against the same
        // backend `Rc<RefCell<>>` the renderer reads from. The
        // worker thread starts discovering / connecting to the
        // dev-server immediately; first commands arrive a tick
        // later and are applied through `shell.tick(...)` from
        // `RedrawRequested` below. No local `app()` mount.
        #[cfg(feature = "runtime-server")]
        if let Some(url) = self.runtime_server_url.take() {
            let backend = self.host.backend().clone();
            let (width, height) = self.logical_size();
            let initial_viewport = Some(runtime_server_shell_native::WireViewport { width, height });
            let shell = std::rc::Rc::new(
                runtime_server_shell_native::RuntimeServerShell::<render_wgpu::WgpuBackend>::spawn_with_shared_backend(
                    backend,
                    url,
                    runtime_server_shell_native::RuntimeServerShellOptions {
                        platform: runtime_server_shell_native::WirePlatform::Other,
                        device_label: Some(format!(
                            "sim ({:.0}×{:.0})",
                            self.profile.logical_size.0 as f32,
                            self.profile.logical_size.1 as f32,
                        )),
                        viewport: initial_viewport,
                    },
                ),
            );
            self.runtime_server_shell = Some(shell);
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: AppEvent) {
        match event {
            AppEvent::GpuReady => self.gpu_arrived(event_loop),
            AppEvent::Redraw => {
                // Robot input: delivered now, not on the next frame, which
                // a covered window never gets.
                if self.host.pump_injected_input() {
                    self.pacer.input(std::time::Instant::now());
                }
                self.want_frame();
            }
            AppEvent::Pointer(control) => self.apply_pointer_control(control),
            AppEvent::Fullscreen(on) => {
                if let Some(window) = self.window.as_ref() {
                    window.set_fullscreen(on.then_some(winit::window::Fullscreen::Borderless(None)));
                }
            }
            #[cfg(feature = "robot")]
            AppEvent::Screenshot => self.answer_screenshots(),
            // A continuation that wrote signals reaches the scene through
            // the flush, whose writes ask for the frame.
            AppEvent::Poll(id) => crate::async_executor::poll(id),
            // Drains run on the main thread (closures aren't `Send`), so
            // this must stay inside the winit event handler.
            AppEvent::SchedTick => self.sched_tick(),
            AppEvent::RafPulse => self.raf_pulse(),
            AppEvent::CheckFrame => self.redraw(),
            AppEvent::CheckShot => self.take_check_shot(),
        }
    }

    /// Sleep until a held-back frame is due, if one is.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        // winit reports a drop one file per event; the app hears one drop.
        if !self.pending_drop.is_empty() {
            let files = std::mem::take(&mut self.pending_drop).into_iter().map(runtime_shared::file_drop::dropped_file_at).collect();
            let at = self.file_drag_position();
            self.host.file_dropped(at, files);
        }
        event_loop.set_control_flow(match self.pacer.deferred() {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, _cause: winit::event::StartCause) {
        if self.pacer.due(std::time::Instant::now()) {
            self.ask_redraw();
        }
    }

    fn device_event(
        &mut self,
        _event_loop: &ActiveEventLoop,
        _device_id: DeviceId,
        event: DeviceEvent,
    ) {
        // Raw mouse motion → locked app-level `Move` dx/dy. Only while we
        // hold a lock (raw deltas also arrive when the cursor is over
        // other windows). winit's delta is device motion in physical-px
        // scale; mapped to content-logical px like cursor positions.
        if let (Some(_), DeviceEvent::MouseMotion { delta }) = (self.lock, event) {
            let (sx, sy) = self.viewport.logical_per_phys();
            self.host.mouse_motion(delta.0 as f32 * sx, delta.1 as f32 * sy);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _id: WindowId,
        event: WindowEvent,
    ) {
        // Diag: surface every window event so we can tell what
        // actually fires when the user clicks the red X. Strip
        // once `CloseRequested` is confirmed routing.
        // Input to the window: its frames answer at once even while it
        // is behind another app's (macOS delivers hover and wheel there).
        if matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
                | WindowEvent::PinchGesture { .. }
                | WindowEvent::RotationGesture { .. }
                | WindowEvent::KeyboardInput { .. }
                | WindowEvent::Ime(_)
                | WindowEvent::Touch(_)
        ) {
            self.pacer.input(std::time::Instant::now());
        }
        if matches!(event, WindowEvent::CloseRequested | WindowEvent::Destroyed) {
            eprintln!("[diag] window_event: {:?}", event);
        }

        // Route every event through the AccessKit bridge first.
        // The bridge needs to see focus/activation events to keep
        // its window-status mirror current; today
        // `process_event` returns `()` (no event consumption), so
        // we always fall through to the app's own handling. The
        // bool return shape is reserved for future AccessKit
        // versions that may consume gesture events.
        #[cfg(feature = "a11y")]
        if let (Some(bridge), Some(window)) = (self.a11y_bridge.as_mut(), self.window.as_ref()) {
            let _ = bridge.handle_event(window, &event);
        }

        match event {
            WindowEvent::CloseRequested => {
                eprintln!("[close] CloseRequested fired — shutting down");
                runtime_shared::backend::install_main_window(None);
                event_loop.exit();
                // Force the process to exit. On macOS, NSApp
                // does NOT terminate when the last window
                // closes — `event_loop.exit()` returns control
                // from `run_app`, but reactive-scope statics
                // can keep the process alive.
                // When the run loop is single-window today, the
                // user expectation is "X button kills the app",
                // matching how virtually every macOS preview /
                // simulator behaves. Multi-window support will
                // need a window registry that calls exit only
                // on the last close — until that lands, this
                // unconditional exit is the right behavior.
                std::process::exit(0);
            }
            WindowEvent::Resized(size) => {
                // A minimized window on Windows resizes to 0×0. The app
                // keeps the size it had: laying it out at 1×1 flipped
                // every breakpoint to `xs` and zeroed what the Robot
                // measured. The restore's `Resized` brings the real size.
                if size.width == 0 || size.height == 0 {
                    return;
                }
                // First, snap back to the locked aspect ratio if
                // the user dragged us off it. `enforce_aspect`
                // schedules another `Resized` with the corrected
                // size; ignore this off-aspect frame so we don't
                // briefly distort the content.
                if self.enforce_aspect(size) {
                    return;
                }
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(size.width, size.height);
                }
                self.last_size = Some(size);
                // Refresh pointer + render-viewport scales so they
                // track the new surface size. A fixed device scales
                // its canvas (uniformly where the window is aspect-
                // locked); a reflowing window gets a new logical
                // viewport, and the app lays out again at it.
                self.refresh_viewport();
                if self.reflow {
                    let (w, h) = self.logical_size();
                    self.host.set_viewport(w, h);
                }
                // Draw the new size now, inside the resize, presented in
                // the window's own Core Animation transaction: the frame
                // and the window's new size reach the screen together.
                // A redraw requested for later arrives after the window
                // has already been shown at its new size with the old
                // frame on it.
                if let Some(gpu) = self.gpu.as_ref() {
                    gpu.present_with_transaction(true);
                }
                self.redraw();
                if let Some(gpu) = self.gpu.as_ref() {
                    gpu.present_with_transaction(false);
                }
            }
            // Another monitor may refresh at another rate.
            WindowEvent::Moved(_) => self.sync_refresh(),
            WindowEvent::ScaleFactorChanged { .. } => {
                self.sync_refresh();
                // The underlying surface gets reconfigured via the
                // following Resized event; nothing to do here. The
                // viewport is derived from physical px so it
                // adapts automatically.
            }
            WindowEvent::ModifiersChanged(m) => {
                let s = m.state();
                self.modifiers = KeyModifiers {
                    shift: s.shift_key(),
                    ctrl: s.control_key(),
                    alt: s.alt_key(),
                    meta: s.super_key(),
                };
                self.host.modifiers_changed(self.modifiers);
            }
            WindowEvent::CursorLeft { .. } => {
                // Restyles from the hover change request their own redraw.
                self.host.pointer_left();
                self.sync_cursor();
            }
            WindowEvent::CursorMoved { position, .. } => {
                // Locked: the cursor position is meaningless (movement
                // arrives as raw `DeviceEvent::MouseMotion`). Under a
                // `Confined` lock, pull a drifting cursor back to the
                // centre — the warp itself reports a move at the centre,
                // which the threshold ignores.
                if let Some(mode) = self.lock {
                    if mode == CursorGrabMode::Confined {
                        if let Some(window) = self.window.clone() {
                            let size = window.inner_size();
                            let (cx, cy) = (size.width as f64 / 2.0, size.height as f64 / 2.0);
                            if (position.x - cx).abs() > 1.0 || (position.y - cy).abs() > 1.0 {
                                self.recenter_confined_cursor(&window);
                            }
                        }
                    }
                    return;
                }
                // `position` is in physical pixels (winit 0.30).
                // Convert to content-logical px via the active
                // surface-scale; with the window aspect-locked
                // by the macOS delegate this is uniform across
                // both axes.
                let p = self
                    .viewport
                    .physical_to_logical((position.x as f32, position.y as f32));
                self.last_pointer = p;
                self.host.pointer_move(PointerEvent {
                    id: PointerId::MOUSE,
                    button: PointerButton::Primary,
                    position: p,
                });
                self.sync_cursor();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let Some(b) = winit_button_to_pointer(button) else { return };
                let pe = PointerEvent {
                    id: PointerId::MOUSE,
                    button: b,
                    position: self.last_pointer,
                };
                match state {
                    ElementState::Pressed => self.host.pointer_down(pe),
                    ElementState::Released => self.host.pointer_up(pe),
                }
            }
            WindowEvent::MouseWheel { delta, phase, .. } => {
                // Content-logical px, web sign (see `wheel_delta`). The
                // engine hands it to the app pointer sink as a `Wheel`
                // first, then (unless claimed) scrolls the scrollview
                // under the cursor.
                let (dx, dy) = wheel_delta(delta, self.viewport.logical_per_phys());
                // winit reports a mouse wheel's events as `Moved`; only a
                // trackpad (macOS) sends `Started`/`Ended`.
                let phase = match phase {
                    TouchPhase::Started => ScrollPhase::Started,
                    TouchPhase::Moved => ScrollPhase::Moved,
                    TouchPhase::Ended | TouchPhase::Cancelled => ScrollPhase::Ended,
                };
                self.host.scroll(ScrollEvent {
                    position: self.last_pointer,
                    delta: (dx, dy),
                    phase,
                });
            }
            WindowEvent::PinchGesture { .. } | WindowEvent::RotationGesture { .. } => {
                // A trackpad pinch / rotation (macOS) reaches the views'
                // `on_wheel` under the cursor as a zoom / rotate; it
                // never scrolls. winit moves the cursor to the gesture's
                // location first (`mouse_motion`), so `last_pointer` is
                // where the fingers are.
                if let Some(g) = trackpad_gesture(&event, self.last_pointer) {
                    self.host.gesture(g);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let ke = winit_key(&event, self.modifiers);
                self.host.key(&ke);
            }
            // The input method's composition and commit (on only while a
            // field that takes one is focused, `sync_ime`).
            WindowEvent::Ime(Ime::Preedit(text, cursor)) => {
                self.host.ime_preedit(&text, cursor);
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                self.host.ime_commit(&text);
            }
            WindowEvent::Ime(Ime::Enabled | Ime::Disabled) => {}
            // A check run's window is hidden and never key on purpose: the
            // app runs as if it were on screen and focused.
            WindowEvent::Focused(_) | WindowEvent::Occluded(_) if self.check.is_some() => {}
            WindowEvent::Focused(true) => {
                self.pacer.set_focused(true);
                let _ = self.window_state_changed();
                self.host.focus_gained();
            }
            WindowEvent::Occluded(occluded) => {
                self.pacer.set_visible(!occluded);
                // A window coming back on screen always draws once: the
                // compositor may have dropped its contents while covered.
                if !self.window_state_changed() && !occluded {
                    if let Some(window) = self.window.as_ref() {
                        window.request_redraw();
                    }
                }
                self.host.app_visibility(!occluded);
            }
            WindowEvent::Focused(false) => {
                self.pacer.set_focused(false);
                let _ = self.window_state_changed();
                // Drop our OS grab right away (a deactivated window must
                // not keep the cursor). `focus_lost` below then reports
                // `lock_changed(false)` + releases held buttons/keys and
                // asks us to release again — a no-op by then.
                if let Some(window) = self.window.clone() {
                    self.release_pointer_lock(&window);
                }
                self.host.pointer_cancel();
                // Releases for keys held at blur never arrive; the app
                // keyboard dispatcher synthesizes them.
                self.host.focus_lost();
            }
            WindowEvent::ThemeChanged(theme) => {
                if let Some(scheme) = followed_scheme(self.profile.color_scheme, Some(theme)) {
                    self.host.color_scheme_changed(scheme);
                }
            }
            // A file drag from outside the app (`on_file_drop`). winit 0.30
            // reports the hover once per file, with no position and no
            // moves after it; see `file_drag_position`.
            WindowEvent::HoveredFile(_) => {
                let at = self.file_drag_position();
                self.host.file_drag_over(at);
            }
            WindowEvent::HoveredFileCancelled => self.host.file_drag_left(),
            WindowEvent::DroppedFile(path) => self.pending_drop.push(path),
            WindowEvent::RedrawRequested => self.redraw(),
            _ => {}
        }
    }
}

/// Regression: a desktop window resized by the user stretched a fixed
/// 1280×832 canvas into the new shape (text stretched, breakpoints never
/// changed, the sidebar never unpinned). The decision is tested here; the
/// `Resized` handler that feeds it needs a real window, which `cargo
/// test` can't open.
#[cfg(test)]
mod viewport_tests {
    use super::*;
    use render_wgpu::NativeSkin;
    use runtime_shared::Platform;

    #[test]
    fn regression_desktop_window_resize_stretched_a_fixed_canvas() {
        let desktop = !NativeSkin::new(Platform::MacOs).fixed_logical_size();
        assert!(desktop, "a desktop skin's window is the app's own");
        let resized = Some(((1800, 1000), 2.0));
        assert_eq!(logical_viewport(desktop, (1280, 832), resized), (900.0, 500.0));
        assert_eq!(
            logical_viewport(false, (390, 844), resized),
            (390.0, 844.0),
            "a fixed device keeps its screen size and scales to fit"
        );
        assert_eq!(logical_viewport(desktop, (1280, 832), None), (1280.0, 832.0), "before the window exists");
    }
}

#[cfg(test)]
mod key_translation_tests {
    use super::*;
    use winit::keyboard::NativeKeyCode;

    fn code(k: KeyCode) -> String {
        web_code(PhysicalKey::Code(k))
    }

    #[test]
    fn physical_codes_use_web_code_vocabulary() {
        let table = [
            (KeyCode::KeyA, "KeyA"),
            (KeyCode::KeyW, "KeyW"),
            (KeyCode::Digit0, "Digit0"),
            (KeyCode::Digit9, "Digit9"),
            (KeyCode::ArrowUp, "ArrowUp"),
            (KeyCode::ArrowLeft, "ArrowLeft"),
            (KeyCode::Space, "Space"),
            (KeyCode::Enter, "Enter"),
            (KeyCode::Escape, "Escape"),
            (KeyCode::Tab, "Tab"),
            (KeyCode::Backspace, "Backspace"),
            (KeyCode::Delete, "Delete"),
            (KeyCode::ShiftLeft, "ShiftLeft"),
            (KeyCode::ShiftRight, "ShiftRight"),
            (KeyCode::ControlLeft, "ControlLeft"),
            (KeyCode::AltRight, "AltRight"),
            (KeyCode::SuperLeft, "MetaLeft"),
            (KeyCode::SuperRight, "MetaRight"),
            (KeyCode::Minus, "Minus"),
            (KeyCode::Equal, "Equal"),
            (KeyCode::BracketLeft, "BracketLeft"),
            (KeyCode::Backslash, "Backslash"),
            (KeyCode::Semicolon, "Semicolon"),
            (KeyCode::Quote, "Quote"),
            (KeyCode::Backquote, "Backquote"),
            (KeyCode::Comma, "Comma"),
            (KeyCode::Period, "Period"),
            (KeyCode::Slash, "Slash"),
            (KeyCode::CapsLock, "CapsLock"),
            (KeyCode::F1, "F1"),
            (KeyCode::F12, "F12"),
            (KeyCode::Home, "Home"),
            (KeyCode::PageDown, "PageDown"),
            (KeyCode::Insert, "Insert"),
            (KeyCode::Numpad0, "Numpad0"),
            (KeyCode::NumpadEnter, "NumpadEnter"),
            (KeyCode::NumpadAdd, "NumpadAdd"),
        ];
        for (k, want) in table {
            assert_eq!(code(k), want, "{k:?}");
        }
        assert_eq!(web_code(PhysicalKey::Unidentified(NativeKeyCode::Unidentified)), "");
    }

    #[test]
    fn release_keeps_its_key_and_never_repeats() {
        let m = KeyModifiers::default();
        let down = translate_key(
            &WKey::Character("w".into()),
            PhysicalKey::Code(KeyCode::KeyW),
            Some("w"),
            true,
            true,
            m,
        );
        assert!(down.pressed && down.repeat);
        assert_eq!((down.code.as_str(), down.text.as_deref()), ("KeyW", Some("w")));
        // winit sends releases without `text`.
        let up = translate_key(
            &WKey::Character("w".into()),
            PhysicalKey::Code(KeyCode::KeyW),
            None,
            false,
            true,
            m,
        );
        assert!(!up.pressed && !up.repeat);
        assert_eq!(up.text.as_deref(), Some("w"));
        let space_up = translate_key(
            &WKey::Named(NamedKey::Space),
            PhysicalKey::Code(KeyCode::Space),
            None,
            false,
            false,
            m,
        );
        assert_eq!(space_up.key, Key::Character);
        assert_eq!(space_up.text.as_deref(), Some(" "));
    }

    #[test]
    fn named_keys_games_use() {
        let t = |n: NamedKey| {
            translate_key(&WKey::Named(n), PhysicalKey::Unidentified(NativeKeyCode::Unidentified), None, true, false, KeyModifiers::default()).key
        };
        assert_eq!(t(NamedKey::Shift), Key::Shift);
        assert_eq!(t(NamedKey::Control), Key::Control);
        assert_eq!(t(NamedKey::Alt), Key::Alt);
        assert_eq!(t(NamedKey::Super), Key::Meta);
        assert_eq!(t(NamedKey::F5), Key::F(5));
        assert_eq!(t(NamedKey::PageUp), Key::PageUp);
        assert_eq!(t(NamedKey::CapsLock), Key::CapsLock);
    }
}

#[cfg(test)]
mod pointer_translation_tests {
    use super::*;
    use winit::dpi::PhysicalPosition;

    /// Regression for #2968: winit's macOS trackpad pinch and rotation
    /// were dropped. They become the render side's gesture in the
    /// framework's units, converted as the AppKit backend converts
    /// `magnify:` (`scale = 1 + magnification`) and `rotateWithEvent:`
    /// (degrees counter-clockwise → radians clockwise), at the pointer.
    #[test]
    fn regression_trackpad_pinch_and_rotation_become_gestures() {
        // SAFETY: a placeholder id for a synthetic event; never compared
        // with a real device.
        let device_id = unsafe { winit::event::DeviceId::dummy() };
        let at = (12.0, 34.0);
        let pinch = |delta: f64| WindowEvent::PinchGesture { device_id, delta, phase: TouchPhase::Moved };
        let g = trackpad_gesture(&pinch(0.25), at).expect("a pinch is a gesture");
        assert_eq!(g.position, at);
        assert_eq!(g.kind, GestureKind::Zoom { scale: 1.25 });
        assert_eq!(trackpad_gesture(&pinch(-0.5), at).unwrap().kind, GestureKind::Zoom { scale: 0.5 });
        assert!(trackpad_gesture(&pinch(f64::NAN), at).is_none(), "a NaN pinch is dropped");

        let rotate = WindowEvent::RotationGesture { device_id, delta: 90.0, phase: TouchPhase::Moved };
        assert_eq!(
            trackpad_gesture(&rotate, at).unwrap().kind,
            GestureKind::Rotate { radians: -std::f32::consts::FRAC_PI_2 },
        );
        assert!(trackpad_gesture(&WindowEvent::Focused(true), at).is_none());
    }

    #[test]
    fn mouse_buttons_map_to_render_api_buttons() {
        assert_eq!(winit_button_to_pointer(MouseButton::Left), Some(PointerButton::Primary));
        assert_eq!(winit_button_to_pointer(MouseButton::Right), Some(PointerButton::Secondary));
        assert_eq!(winit_button_to_pointer(MouseButton::Middle), Some(PointerButton::Middle));
        // The engine names Other(3)/Other(4) as the app-level Back/Forward.
        assert_eq!(winit_button_to_pointer(MouseButton::Back), Some(PointerButton::Other(3)));
        assert_eq!(winit_button_to_pointer(MouseButton::Forward), Some(PointerButton::Other(4)));
    }

    /// winit says "positive y = wheel up"; the render API (and the app
    /// pointer's `wheel_dy`) use the web sign: wheel toward the user =
    /// positive = content scrolls down.
    #[test]
    fn wheel_uses_web_sign_and_logical_px() {
        assert_eq!(
            wheel_delta(MouseScrollDelta::LineDelta(0.0, -1.0), (1.0, 1.0)),
            (0.0, LINE_HEIGHT_PX),
        );
        assert_eq!(
            wheel_delta(MouseScrollDelta::LineDelta(1.0, 2.0), (1.0, 1.0)),
            (-LINE_HEIGHT_PX, -2.0 * LINE_HEIGHT_PX),
        );
        // Pixel deltas are physical px: a 2x surface halves them.
        assert_eq!(
            wheel_delta(MouseScrollDelta::PixelDelta(PhysicalPosition::new(0.0, -40.0)), (0.5, 0.5)),
            (0.0, 20.0),
        );
    }

    #[test]
    fn cursor_hidden_while_locked_or_asked() {
        assert!(cursor_visible(false, false));
        assert!(!cursor_visible(true, false));
        assert!(!cursor_visible(false, true));
        assert!(!cursor_visible(true, true));
    }

    #[test]
    fn style_cursors_map_to_their_winit_icons() {
        use runtime_shared::Cursor;
        use winit::window::CursorIcon;
        assert_eq!(cursor_icon(Cursor::Pointer), CursorIcon::Pointer);
        assert_eq!(cursor_icon(Cursor::Text), CursorIcon::Text);
        assert_eq!(cursor_icon(Cursor::Auto), CursorIcon::Default);
        assert_eq!(cursor_icon(Cursor::NsResize), CursorIcon::NsResize);
    }

    /// `Locked` (macOS) first, `Confined` (Windows / X11) as the fallback.
    #[test]
    fn lock_prefers_locked_then_confined() {
        assert_eq!(GRAB_ATTEMPTS, [CursorGrabMode::Locked, CursorGrabMode::Confined]);
    }
}

/// When the window asks for frames: the decisions `App` makes on its
/// events, tested without a window (a windowless `App` records the
/// requests in its pacer and has nothing to redraw).
#[cfg(test)]
mod appearance_tests {
    use super::followed_scheme;
    use runtime_shared::ColorScheme;
    use winit::window::Theme;

    /// #2931: the window's OS appearance never reached the app. A profile
    /// that follows the system reports each theme the window sees; one
    /// that pins a scheme ignores them; an unknown theme reports nothing.
    #[test]
    fn regression_os_appearance_was_never_followed() {
        assert_eq!(followed_scheme(ColorScheme::Auto, Some(Theme::Dark)), Some(ColorScheme::Dark));
        assert_eq!(followed_scheme(ColorScheme::Auto, Some(Theme::Light)), Some(ColorScheme::Light));
        assert_eq!(followed_scheme(ColorScheme::Auto, None), None, "the platform can't tell");
        assert_eq!(followed_scheme(ColorScheme::Light, Some(Theme::Dark)), None, "a pinned scheme stays");
        assert_eq!(followed_scheme(ColorScheme::Dark, Some(Theme::Light)), None);
    }
}

#[cfg(test)]
mod frame_request_tests {
    use super::*;
    use render_wgpu::NativeSkin;
    use runtime_shared::{ColorScheme, Platform};
    use std::cell::Cell;

    fn app() -> App {
        let profile = DeviceProfile {
            logical_size: (320, 240),
            position: None,
            title: "test".to_string(),
            color_scheme: ColorScheme::Light,
        };
        App::new(profile, Rc::new(NativeSkin::new(Platform::MacOs)), Box::new(|_| {}))
    }

    thread_local! {
        static HOOK_CALLS: Cell<u32> = const { Cell::new(0) };
    }

    fn count_redraw_requests() {
        // The hook is process-wide and first-install-wins; it counts per
        // thread, so tests running side by side don't see each other's.
        install_redraw_hook(Box::new(|| HOOK_CALLS.with(|c| c.set(c.get() + 1))));
    }

    /// Regression for #2840: every `SchedTick` redrew the whole window,
    /// whether or not the timers it ran changed anything, so an app with
    /// a recurring timer (a polling pump) drew at that timer's rate.
    #[test]
    fn regression_idle_timer_tick_redraws_the_window() {
        count_redraw_requests();
        let mut app = app();
        let ran = Rc::new(Cell::new(false));
        let r = ran.clone();
        std::mem::forget(crate::scheduler::after_ms_raw(0, Box::new(move || r.set(true))));
        let hook_before = HOOK_CALLS.with(Cell::get);
        app.sched_tick();
        assert!(ran.get(), "the due timer ran");
        assert_eq!(app.pacer.asked(), 0, "an idle tick asked for a frame");
        assert_eq!(HOOK_CALLS.with(Cell::get), hook_before);
    }

    /// A timer whose work changes the scene still gets its frame: the
    /// backend's writes call `request_redraw`, which the running host
    /// turns into `AppEvent::Redraw` → `want_frame`.
    #[test]
    fn timer_that_changes_the_scene_asks_through_the_hook() {
        count_redraw_requests();
        let mut app = app();
        std::mem::forget(crate::scheduler::after_ms_raw(
            0,
            Box::new(render_wgpu::request_redraw),
        ));
        let hook_before = HOOK_CALLS.with(Cell::get);
        app.sched_tick();
        assert_eq!(HOOK_CALLS.with(Cell::get), hook_before + 1);
        assert_eq!(app.want_frame(), Ask::Now);
    }

    /// Regression for #2840: a visible window behind another app's kept
    /// drawing its animations at the display's rate.
    #[test]
    fn regression_unfocused_window_animates_at_full_rate() {
        let mut app = app();
        app.pacer.set_focused(false);
        assert_eq!(app.want_frame(), Ask::Now);
        app.redraw();
        assert!(matches!(app.want_frame(), Ask::Later(_)), "the next frame waits");
        app.pacer.set_focused(true);
        assert!(app.window_state_changed());
        assert_eq!(app.pacer.deferred(), None, "coming to the front releases it");
        assert_eq!(app.want_frame(), Ask::Now);
    }

    /// Regression for #2863: a window launched in front asked for its
    /// first drawable while still opening, the surface answered
    /// `Occluded`, and the skipped frame was dropped. Nothing else asked
    /// (the scene was idle), so the window stayed gray.
    #[test]
    fn regression_skipped_first_frame_stays_gray() {
        let mut app = app();
        // The first frame: drawn, but the surface had no drawable.
        assert_eq!(app.want_frame(), Ask::Now);
        app.pacer.drew(std::time::Instant::now());
        app.frame_done(FrameOutcome::Skip);
        assert!(app.pacer.deferred().is_some(), "a retry is booked with no window event");
        // The window reports it is on screen: the owed frame draws now.
        app.pacer.set_visible(true);
        assert!(app.window_state_changed(), "the skipped frame is drawn once visible");
        // And a frame that did reach the screen owes nothing.
        app.pacer.drew(std::time::Instant::now());
        app.frame_done(FrameOutcome::Ok);
        assert!(!app.window_state_changed());
    }

    /// A check run's window is hidden and has no surface to draw to, yet
    /// its frames still run the layout: an `on_layout` subscriber hears
    /// the viewport's size with no GPU and no window (#2985). Without the
    /// check-run branch the frame returns at the missing device, nothing
    /// is laid out, and a virtualized list or layout-sized screen is
    /// blank in the screenshot.
    #[test]
    fn check_run_frame_lays_out_without_a_surface() {
        use runtime_vocabulary::glue::{view, IntoElement, Ref, ViewHandle};
        let seen: Rc<std::cell::RefCell<Vec<(f32, f32)>>> = Rc::default();
        let r: Ref<ViewHandle> = Ref::new();
        let mut app = app();
        app.check = Some(crate::check_run::CheckRun {
            path: "unused.png".into(),
            delay: crate::check_run::DEFAULT_DELAY,
        });
        let backend = app.host.backend().clone();
        let built = render_wgpu::newcore::start(backend, |_| {}, move || view(vec![]).bind(r).into_element());
        crate::scheduler::drain_due();
        let _sub = {
            let seen = seen.clone();
            r.with(|h| h.on_layout(move |w, h| seen.borrow_mut().push((w, h))))
        }
        .expect("the ref is filled at mount");
        assert!(app.gpu.is_none(), "no device, as in a test");
        assert!(matches!(app.render_frame(), FrameOutcome::Ok));
        crate::scheduler::drain_due();
        assert_eq!(seen.borrow().last().map(|s| s.0), Some(320.0), "laid out at the profile's width");
        drop(built);
    }
}

#[cfg(test)]
mod window_resize_tests {
    use super::{logical_viewport, usable_size, window_resize_refusal};

    /// Minimizing the GPU host's window on Windows (a 0×0 `Resized`) laid
    /// the app out at a 1×1 viewport: every breakpoint went to `xs` and the
    /// Robot measured its text at 0×0 until the window came back. The
    /// window keeps its last size while it has none.
    #[test]
    fn regression_minimizing_on_windows_laid_the_app_out_at_one_pixel() {
        assert_eq!(usable_size((0, 0), Some((1400, 1000))), (1400, 1000));
        assert_eq!(usable_size((1400, 0), Some((1400, 1000))), (1400, 1000));
        assert_eq!(usable_size((800, 600), Some((1400, 1000))), (800, 600), "a real size wins");
        assert_eq!(usable_size((0, 0), None), (1, 1), "nothing known yet");
        let restored = usable_size((0, 0), Some((1400, 1000)));
        assert_eq!(logical_viewport(true, (1024, 768), Some((restored, 1.25))), (1120.0, 800.0));
    }

    /// #3509: the Robot's `set_viewport` sizes a reflowing window and
    /// refuses, with the desktop backends' words, a size the window can't
    /// take: a fixed device screen, full screen, maximized, or no size.
    #[test]
    fn set_viewport_sizes_a_reflowing_window_and_refuses_what_it_cannot_take() {
        assert_eq!(window_resize_refusal(true, false, false, 800.0, 600.0), None);
        assert_eq!(window_resize_refusal(true, true, false, 800.0, 600.0).as_deref(), Some("the window is full screen"));
        assert_eq!(window_resize_refusal(true, false, true, 800.0, 600.0).as_deref(), Some("the window is maximized"));
        assert!(window_resize_refusal(false, false, false, 800.0, 600.0).unwrap().contains("fixed device screen"));
        assert!(window_resize_refusal(true, false, false, 0.0, 600.0).unwrap().contains("at least 1"));
        assert!(window_resize_refusal(true, false, false, f32::NAN, 600.0).is_some());
    }
}
