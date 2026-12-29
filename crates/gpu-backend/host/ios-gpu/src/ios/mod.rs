//! The iOS half of the shell: boot, the per-app state, and the UIKit
//! callbacks [`view::GpuView`] forwards.
//!
//! All state lives in one main-thread [`SHELL`] slot. UIKit callbacks
//! borrow it for the length of one handler and release it before calling
//! back into UIKit (`becomeFirstResponder` can post keyboard notifications
//! synchronously, and the mount runs the app's build, which may do
//! anything), so no handler re-enters a held borrow.

mod view;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{msg_send, msg_send_id, sel};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSNotification, NSSet, NSString};
use objc2_ui_kit::{UITouch, UIView, UIViewAutoresizing};
use raw_window_handle::{RawDisplayHandle, RawWindowHandle, UiKitDisplayHandle, UiKitWindowHandle};
use render_api::{PointerButton, PointerEvent};
use render_wgpu::newcore::{NewCoreApp, SceneElement, SceneRegistry};
use render_wgpu::{install_redraw_hook, EditCommand, EditMenu, Host, Painter, Renderer, SoftKeyboard, WgpuBackend};
use runtime_layout::LayoutNode;
use runtime_shared::app_state::{report, AppStateChange, PointerKind};
use runtime_vocabulary::caps::ScreenOrientation;

use host_phone_policy::device_request_policy::{self, Pending};
use host_phone_policy::edit_menu_policy::{EditMenuSync, MenuAction};
use host_phone_policy::frame_policy::{FramePacer, Tick};
use host_phone_policy::ime_raise_policy::{ImeRaise, KeyboardAction};
use host_phone_policy::key_input_policy::{self, HeldPresses};
use host_phone_policy::keyboard_policy::{self, KeyboardMailbox};
use host_phone_policy::keyboard_traits_policy::{KeyboardTraitsSync, TraitsAction};
use host_phone_policy::touch_ids_policy::TouchIds;
use host_phone_policy::viewport_policy::{self, Viewport};

use view::GpuView;

/// The scene asked for a paint since the last drawn frame. Set from the
/// engine's redraw hook, which may run on any thread.
static DIRTY: AtomicBool = AtomicBool::new(true);
/// The display link is paused; a redraw request must wake it.
static LINK_PAUSED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
    /// Keyboard reports not yet given to the engine. Outside the shell's
    /// cell: UIKit can post one while the shell is borrowed.
    static KEYBOARD: RefCell<KeyboardMailbox> = RefCell::new(KeyboardMailbox::default());
    /// The edit menu the platform is showing. Outside the shell's cell:
    /// UIKit asks about it (`canPerformAction:`, the target rect) while
    /// the shell presents it.
    static MENU: RefCell<MenuState> = RefCell::new(MenuState::default());
    /// The keyboard's look the view answers UIKit's `UITextInputTraits`
    /// questions with (`keyboardType`, `returnKeyType`…). Outside the
    /// shell's cell: UIKit asks while the shell makes the view first
    /// responder.
    static TRAITS: Cell<SoftKeyboard> = Cell::new(SoftKeyboard::default());
    /// Hardware keys held down: an edit made while one is held is the
    /// hardware key's, any other the on-screen keyboard's.
    static PRESSES: RefCell<HeldPresses> = RefCell::new(HeldPresses::default());
}

/// The platform's edit menu, kept in step with `Host::edit_menu`.
#[derive(Default)]
struct MenuState {
    sync: EditMenuSync<EditMenu>,
    /// The view's `UIEditMenuInteraction`, made at the first menu.
    interaction: Option<Retained<AnyObject>>,
    /// Counts presentations: each configuration is named by it, so the
    /// closing of a menu a newer one replaced is told apart.
    presented: u64,
    /// The view is first responder only to show the menu (no field is
    /// focused): its input view is empty, so no keyboard comes up.
    menu_only: bool,
}

type MountFn = Box<dyn FnOnce(Rc<RefCell<WgpuBackend>>) -> NewCoreApp>;

/// What the worker thread hands back: everything here is `Send`.
struct Device {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

/// The surface, created on the main thread at startup, and the device
/// request it waits for ([`device_request_policy`]).
struct Awaiting {
    surface: wgpu::Surface<'static>,
    device: Pending<Result<Device, String>>,
}

struct Gpu {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    renderer: Renderer,
}

struct Shell {
    /// Declared first so the app unmounts while the host and GPU it
    /// draws through are still alive.
    app: Option<NewCoreApp>,
    view: Retained<GpuView>,
    host: Host,
    /// Set once the device has arrived; until then frames draw nothing.
    gpu: Option<Gpu>,
    /// The surface and the device request while the device is on its way;
    /// `None` once adopted, or when the request failed.
    awaiting: Option<Awaiting>,
    viewport: Option<Viewport>,
    /// The app's build, run at the first layout with real bounds.
    mount: Option<MountFn>,
    touches: TouchIds,
    pacer: FramePacer,
    /// False while the app is in the background.
    active: bool,
    /// When to raise and lower the keyboard: input focus, and presses on
    /// the focused input.
    ime: ImeRaise<LayoutNode>,
    /// The keyboard traits last handed to [`TRAITS`].
    traits: KeyboardTraitsSync<SoftKeyboard>,
    link: Option<Retained<NSObject>>,
}

/// The running GPU app. Keep it for the app's lifetime; [`GpuApp::stop`]
/// unmounts the app and removes the view (the wrapper's `ios_teardown`).
pub struct GpuApp {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl GpuApp {
    /// Unmount the app, stop the display link, and remove the view.
    pub fn stop(self) {
        let shell = SHELL.with(|s| s.borrow_mut().take());
        let Some(mut shell) = shell else { return };
        if let Some(link) = shell.link.take() {
            let _: () = unsafe { msg_send![&link, invalidate] };
        }
        unsafe {
            let center: *mut AnyObject = msg_send![objc2::class!(NSNotificationCenter), defaultCenter];
            let _: () = msg_send![center, removeObserver: &*shell.view];
        }
        if shell.ime.wanted() {
            let _: bool = unsafe { msg_send![&shell.view, resignFirstResponder] };
        }
        render_api::native_view::set_native_parent(None);
        unsafe { shell.view.removeFromSuperview() };
        // The menu interaction belongs to the view going away.
        MENU.with(|m| *m.borrow_mut() = MenuState::default());
        if let Some(app) = shell.app.take() {
            app.stop();
        }
    }
}

/// Run `build`'s app full screen in `root_view`, drawn by `render-wgpu`
/// with `skin` (normally `NativeSkin::new(Platform::Ios)`).
///
/// `register` runs after the builtin primitives are registered, the seam
/// for apps and SDKs to add scene payload handlers. The app mounts at
/// the view's first layout with real bounds, so its first build sees the
/// real viewport and safe area. The GPU device is requested on a worker
/// thread from here on and is not waited for: the app mounts and takes
/// input meanwhile, and the first frame draws when the device arrives.
///
/// # Safety
/// - Main thread only.
/// - `root_view` must be a valid `UIView *` (the Swift host's root view
///   controller's view) that outlives the returned app.
pub unsafe fn run_in_view<R, B>(
    root_view: *mut c_void,
    skin: Rc<dyn Painter>,
    register: R,
    build: B,
) -> GpuApp
where
    R: FnOnce(&mut SceneRegistry<WgpuBackend>) + 'static,
    B: FnOnce() -> SceneElement + 'static,
{
    let mtm = MainThreadMarker::new().expect("host_ios_gpu::run_in_view: main thread only");
    // Idempotent installs: the flush driver rides `schedule_microtask`,
    // so the scheduler exists before anything mounts; the logger routes
    // `log` to NSLog.
    backend_apple_core::scheduler::install_scheduler();
    backend_apple_core::log::install_logger();
    install_redraw_hook(Box::new(request_frame));
    // The OS text size (Dynamic Type), before the first build reads it.
    // The one reader on iOS, shared with the native backend.
    backend_apple_core::text_size::install();

    let root: &UIView = unsafe { &*(root_view as *const UIView) };
    let bounds = root.bounds();
    let view = GpuView::new(mtm, bounds);
    view.setAutoresizingMask(
        UIViewAutoresizing::FlexibleWidth | UIViewAutoresizing::FlexibleHeight,
    );
    view.setMultipleTouchEnabled(true);
    let scale: f64 = unsafe {
        let screen: Retained<NSObject> = msg_send_id![objc2::class!(UIScreen), mainScreen];
        msg_send![&screen, nativeScale]
    };
    unsafe {
        let _: () = msg_send![&view, setContentScaleFactor: scale];
        let layer: Retained<NSObject> = msg_send_id![&view, layer];
        let _: () = msg_send![&layer, setContentsScale: scale];
        let _: () = msg_send![&layer, setOpaque: true];
    }
    root.addSubview(&view);
    // Platform views an SDK places over the surface (a web view,
    // `render_api::native_view`) go in the surface view, above its layer,
    // and hit-test before it. Logical px are UIKit points: no scale.
    render_api::native_view::set_native_parent(Some(render_api::native_view::NativeParent::UiKit {
        ui_view: NonNull::from(&*view).cast(),
    }));
    observe_lifecycle(&view);
    let awaiting = match request_device(&view) {
        Ok(a) => Some(a),
        Err(e) => {
            log::error!("host-ios-gpu: wgpu init failed: {e}");
            None
        }
    };

    let color_scheme = runtime_shared::ColorScheme::Light;
    let host = Host::new(skin, color_scheme);
    // Copy, cut and paste reach the OS clipboard (the `clipboard` SDK),
    // not only the app's own.
    host.set_clipboard(Rc::new(render_wgpu::SystemClipboard));
    // `open_url` reaches the system browser or the scheme's handler.
    host.set_url_opener(url_opener::open);
    // The Robot's `set_orientation` turns the window scene, through the
    // request the UIKit backend makes. Held weakly: the shell owns the view.
    let turned = objc2::rc::Weak::from_retained(&view);
    host.set_orientation_hook(move |orientation| {
        let view = turned.load()?;
        backend_apple_core::scene_orientation::request(&view, orientation == ScreenOrientation::Landscape)
    });
    let mount: MountFn = Box::new(move |backend| {
        // The process ends with the app: leave the worlds in the
        // thread-locals rather than tearing them down in TLS destructors,
        // where a cleanup can abort.
        runtime_world::leave_worlds_at_thread_end();
        // Mount-buffering brackets: microtasks queued during the build
        // drain before the first paint (as on the UIKit boot).
        backend_apple_core::scheduler::begin_mount_buffering();
        let app = render_wgpu::newcore::start(backend, register, build);
        backend_apple_core::scheduler::end_mount_buffering();
        app
    });

    SHELL.with(|s| {
        *s.borrow_mut() = Some(Shell {
            app: None,
            view: view.clone(),
            host,
            gpu: None,
            awaiting,
            viewport: None,
            mount: Some(mount),
            touches: TouchIds::new(),
            pacer: FramePacer::default(),
            active: true,
            ime: ImeRaise::default(),
            traits: KeyboardTraitsSync::default(),
            link: None,
        })
    });
    #[cfg(feature = "robot")]
    register_screenshot();
    // The view may already have its bounds; lay out now so a host that
    // never triggers another layout pass still mounts.
    view.setNeedsLayout();
    view.layoutIfNeeded();
    GpuApp { _not_send: std::marker::PhantomData }
}

// ---------------------------------------------------------------------------
// UIKit callbacks (forwarded by `GpuView`)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TouchPhase {
    Began,
    Moved,
    Ended,
    Cancelled,
}

fn on_layout(view: &GpuView) {
    let bounds = view.bounds();
    let scale = view.contentScaleFactor();
    let Some(next) = viewport_policy::viewport((bounds.size.width, bounds.size.height), scale) else {
        return;
    };
    // First real bounds: seed the environment and mount, with or without
    // the GPU device (it is requested off the main thread and may still
    // be on its way; `adopt_device` sizes the surface when it arrives).
    let mount = SHELL.with(|s| {
        let mut slot = s.borrow_mut();
        let shell = slot.as_mut()?;
        if !viewport_policy::changed(shell.viewport, next) {
            return None;
        }
        shell.viewport = Some(next);
        if let Some(gpu) = shell.gpu.as_mut() {
            gpu.config.width = next.physical.0;
            gpu.config.height = next.physical.1;
            gpu.surface.configure(&gpu.device, &gpu.config);
        }
        // The first build classifies its breakpoint from this TLS seed
        // (the live viewport sink is installed by `start`); later
        // changes reach the app through `Host::set_viewport`.
        runtime_shared::set_viewport_size(runtime_shared::ViewportSize {
            width: next.logical.0,
            height: next.logical.1,
        });
        shell.host.set_viewport(next.logical.0, next.logical.1);
        // Display scale for `srcset` image picks: the TLS seed the first
        // build reads, then the live push (same split as the viewport).
        runtime_shared::set_display_scale(next.scale);
        shell.host.set_display_scale(next.scale);
        let mount = shell.mount.take()?;
        Some((mount, shell.host.backend().clone()))
    });
    if let Some((mount, backend)) = mount {
        push_safe_area(view);
        let app = mount(backend);
        report(AppStateChange::PrimaryPointer(PointerKind::Coarse));
        report(AppStateChange::Focused(true));
        render_wgpu::newcore::schedule_flush();
        SHELL.with(|s| {
            if let Some(shell) = s.borrow_mut().as_mut() {
                shell.app = Some(app);
            }
        });
        start_display_link(view);
    }
    // Draw the new size inside this layout pass, so the frame and the
    // view's new bounds reach the screen in the same Core Animation
    // transaction (a rotation never shows the old frame stretched).
    DIRTY.store(true, Ordering::SeqCst);
    draw_now();
}

fn on_safe_area(view: &GpuView) {
    push_safe_area(view);
    request_frame();
}

/// Report the view's safe-area insets. The view is not in a window
/// when the app mounts (the Swift host mounts from `viewDidLoad`), so
/// the first report is zero and the real insets arrive later through
/// `safeAreaInsetsDidChange`. They go to the mounted world's source
/// (`runtime_vocabulary::safe_area`), which every `safe_area` container
/// re-applies from, and to `runtime_shared`'s signal, which the wgpu
/// backend's padding reads; the push runs outside `World::enter`, so a
/// flush commits it.
fn push_safe_area(view: &GpuView) {
    let i = view.safeAreaInsets();
    let insets = runtime_shared::EdgeInsets {
        top: i.top as f32,
        right: i.right as f32,
        bottom: i.bottom as f32,
        left: i.left as f32,
    };
    runtime_shared::set_safe_area_insets(insets);
    runtime_vocabulary::safe_area::push(insets);
    render_wgpu::newcore::schedule_flush();
}

fn on_touches(view: &GpuView, touches: &NSSet<UITouch>, phase: TouchPhase) {
    with_shell(|shell| {
        for touch in touches.iter() {
            let key = touch as *const UITouch as usize;
            let p = touch.locationInView(Some(view));
            let position = (p.x as f32, p.y as f32);
            let id = match phase {
                TouchPhase::Began => Some(shell.touches.begin(key)),
                TouchPhase::Moved => shell.touches.get(key),
                TouchPhase::Ended | TouchPhase::Cancelled => shell.touches.end(key),
            };
            let Some(id) = id else { continue };
            let ev = PointerEvent { id, button: PointerButton::Primary, position };
            match phase {
                TouchPhase::Began => shell.host.pointer_down(ev),
                TouchPhase::Moved => shell.host.pointer_move(ev),
                TouchPhase::Ended => shell.host.pointer_up(ev),
                TouchPhase::Cancelled => shell.host.pointer_cancel(),
            }
        }
    });
    request_frame();
    // A tap may have focused or blurred a text input.
    sync_keyboard();
}

/// `insertText:`: the on-screen keyboard's text, or a hardware key's
/// (UIKit types it through here while the key is held, [`HeldPresses`]).
fn on_insert_text(text: &str) {
    let soft = PRESSES.with(|p| p.borrow().edit_is_soft());
    with_shell(|shell| {
        for ev in key_input_policy::insert_text(text) {
            send_key(&mut shell.host, &ev, soft);
        }
    });
    request_frame();
    sync_keyboard();
}

/// A hardware keyboard press `UIKeyInput` can't carry, by its HID usage
/// and `UIKeyModifierFlags`: delivered with its modifiers. Whether the
/// shell took it (`false` leaves it to UIKit's text path).
fn on_hardware_key(usage: u32, flags: i64) -> bool {
    let Some(events) = key_input_policy::hid_usage_key(usage, key_input_policy::uikit_modifiers(flags)) else {
        return false;
    };
    with_shell(|shell| {
        for ev in &events {
            shell.host.key(ev);
        }
    });
    request_frame();
    sync_keyboard();
    true
}

fn on_delete_backward() {
    let soft = PRESSES.with(|p| p.borrow().edit_is_soft());
    with_shell(|shell| {
        for ev in key_input_policy::delete_backward() {
            send_key(&mut shell.host, &ev, soft);
        }
    });
    request_frame();
}

/// A key from the text path, as the on-screen keyboard's (`soft`) or a
/// hardware key's: the field hears which (`KeySource`), as on the iOS
/// backend, so a text area's soft return key types a line break unless it
/// is labelled while a hardware Return submits.
fn send_key(host: &mut Host, ev: &render_api::KeyEvent, soft: bool) {
    if soft {
        host.soft_key(ev);
    } else {
        host.key(ev);
    }
}

/// A hardware key went down (`pressesBegan:`); `id` names its `UIPress`.
fn on_press_began(id: usize) {
    PRESSES.with(|p| p.borrow_mut().press(id));
}

/// A hardware key came up or its press was cancelled.
fn on_press_ended(id: usize) {
    PRESSES.with(|p| p.borrow_mut().release(id));
}

/// The keyboard's look for UIKit's `UITextInputTraits` questions.
fn keyboard_traits() -> SoftKeyboard {
    TRAITS.with(Cell::get)
}

/// `UIKeyboardWillChangeFrameNotification`: how much of the view the
/// system keyboard will cover, and how it gets there. A hardware,
/// hidden or floating keyboard covers nothing
/// ([`keyboard_policy::overlap`]).
fn on_keyboard_frame(view: &GpuView, note: &NSNotification) {
    let Some((frame, duration_s)) = (unsafe { keyboard_frame_end(note) }) else { return };
    // The frame is in the screen's coordinates; `fromView: nil` maps
    // from the window's, which match for the full-screen window.
    let nil_view: Option<&UIView> = None;
    let in_view: CGRect = unsafe { msg_send![view, convertRect: frame, fromView: nil_view] };
    let bounds = view.bounds();
    let height = keyboard_policy::overlap(
        (bounds.size.width, bounds.size.height),
        (in_view.origin.x, in_view.origin.y, in_view.size.width, in_view.size.height),
    );
    KEYBOARD.with(|k| k.borrow_mut().post(height, keyboard_policy::ios_transition(duration_s)));
    apply_keyboard();
    request_frame();
}

/// Give the newest keyboard report to the engine, if the shell is free;
/// otherwise it waits for the next frame.
fn apply_keyboard() {
    let pending = KEYBOARD.with(|k| k.borrow_mut().take());
    let Some((height, transition)) = pending else { return };
    let applied = with_shell(|shell| shell.host.set_system_keyboard_height(height, transition));
    if applied.is_none() {
        KEYBOARD.with(|k| k.borrow_mut().restore(height, transition));
        return;
    }
    // `set_system_keyboard_height` publishes `keyboard_inset()` through a
    // staged write, outside `World::enter`; it commits at the next flush.
    // Without one here the value waits for whatever flushes next (a key,
    // a tap), so author code reads the keyboard one move late, or never.
    render_wgpu::newcore::schedule_flush();
}

/// The keyboard's end frame (screen coordinates) and animation
/// duration (seconds) from a keyboard notification's `userInfo`.
///
/// # Safety
/// `note` must be a valid `NSNotification`.
unsafe fn keyboard_frame_end(note: &NSNotification) -> Option<(CGRect, f64)> {
    let user_info: *mut NSObject = msg_send![note, userInfo];
    if user_info.is_null() {
        return None;
    }
    let lookup = |name: &str| -> *mut NSObject {
        let key = NSString::from_str(name);
        msg_send![user_info, objectForKey: &*key]
    };
    let value = lookup("UIKeyboardFrameEndUserInfoKey");
    if value.is_null() {
        return None;
    }
    let frame: CGRect = msg_send![value, CGRectValue];
    let duration = lookup("UIKeyboardAnimationDurationUserInfoKey");
    let duration_s: f64 = if duration.is_null() { 0.0 } else { msg_send![duration, doubleValue] };
    Some((frame, duration_s))
}

/// The reader changed the OS text size: re-read it on the next turn (UIKit
/// has the new category by then), then flush, so every text restyles at
/// the new size (`runtime_vocabulary::text_scaling`) and a frame draws it.
fn on_text_size_changed() {
    runtime_shared::schedule_microtask(|| {
        backend_apple_core::text_size::report_current();
        render_wgpu::newcore::schedule_flush();
        request_frame();
    });
}

fn on_display_link() {
    draw_now();
    sync_keyboard();
    sync_edit_menu();
}

fn on_active(active: bool) {
    with_shell(|shell| {
        shell.active = active;
        if !active {
            // UIKit cancels in-flight touches on backgrounding without
            // always delivering `touchesCancelled`.
            if !shell.touches.clear().is_empty() {
                shell.host.pointer_cancel();
            }
            shell.host.app_visibility(false);
        } else {
            shell.pacer.reset();
            shell.host.app_visibility(true);
        }
    });
    report(AppStateChange::Visible(active));
    if active {
        request_frame();
    } else {
        set_link_paused(true);
    }
}

fn on_focus(focused: bool) {
    with_shell(|shell| {
        if focused {
            shell.host.focus_gained();
        } else {
            shell.host.pointer_cancel();
            shell.host.focus_lost();
        }
    });
    report(AppStateChange::Focused(focused));
}

// ---------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------

/// The engine's redraw hook (any thread): mark dirty and wake a paused
/// display link on the main thread.
fn request_frame() {
    DIRTY.store(true, Ordering::SeqCst);
    if LINK_PAUSED.swap(false, Ordering::SeqCst) {
        unsafe { dispatch_async_f(&_dispatch_main_q as *const _ as *mut c_void, std::ptr::null_mut(), wake_link) };
    }
}

extern "C" fn wake_link(_ctx: *mut c_void) {
    let active = SHELL.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().map(|s| s.active)));
    if active == Some(true) {
        set_link_paused(false);
    }
}

fn set_link_paused(paused: bool) {
    let link = SHELL.with(|s| s.try_borrow().ok().and_then(|s| s.as_ref().and_then(|s| s.link.clone())));
    if let Some(link) = link {
        LINK_PAUSED.store(paused, Ordering::SeqCst);
        let _: () = unsafe { msg_send![&link, setPaused: paused] };
    }
}

fn draw_now() {
    with_shell(adopt_device);
    apply_keyboard();
    // Every frame, not only after a touch: focus set from code or by the
    // Robot comes with no input event, and requests a frame instead.
    sync_keyboard();
    #[cfg(feature = "robot")]
    answer_screenshots();
    let tick = with_shell(|shell| {
        let tick = shell.pacer.tick(shell.active, DIRTY.swap(false, Ordering::SeqCst));
        if tick == Tick::Draw {
            let animating = draw_frame(shell);
            shell.pacer.drew(animating);
        }
        tick
    });
    if tick == Some(Tick::Pause) {
        set_link_paused(true);
        // A request that raced the pause saw the link still running and
        // did not wake it; pick it up here.
        if DIRTY.load(Ordering::SeqCst) {
            request_frame_after_pause();
        }
    }
}

fn request_frame_after_pause() {
    if LINK_PAUSED.swap(false, Ordering::SeqCst) {
        wake_link(std::ptr::null_mut());
    }
}

/// Draw one frame; returns whether animations are still in flight.
fn draw_frame(shell: &mut Shell) -> bool {
    let (Some(gpu), Some(vp)) = (shell.gpu.as_mut(), shell.viewport) else { return false };
    let tex = match gpu.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            gpu.surface.configure(&gpu.device, &gpu.config);
            DIRTY.store(true, Ordering::SeqCst);
            return true;
        }
        wgpu::CurrentSurfaceTexture::Timeout
        | wgpu::CurrentSurfaceTexture::Occluded
        | wgpu::CurrentSurfaceTexture::Validation => return false,
    };
    let target = tex.texture.create_view(&wgpu::TextureViewDescriptor::default());
    gpu.renderer.render(
        &shell.host,
        &gpu.device,
        &gpu.queue,
        &target,
        vp.logical,
        (0.0, 0.0, vp.physical.0 as f32, vp.physical.1 as f32),
    );
    gpu.queue.present(tex);
    shell.host.tick()
}

/// Bring the software keyboard up when a text input gains focus or the
/// focused input is pressed, and down when no input has focus
/// ([`ImeRaise`]). A press matters after the user closed the keyboard
/// (the iPad's hide key resigns the view while the input keeps its focus):
/// becoming first responder again brings it back, and is a no-op while the
/// view still is. Runs outside the shell borrow: becoming or resigning
/// first responder posts keyboard notifications synchronously.
///
/// The keyboard's look follows the focused field ([`KeyboardTraitsSync`]):
/// the view answers UIKit's trait questions from [`TRAITS`] with the iOS
/// backend's own table (`backend_apple_core::keyboard_traits`). UIKit asks
/// as the view becomes first responder, so new traits are in place before
/// it does; a view that already is (focus moved to another field, or a
/// live kind changed mid-edit) reloads its input views to be asked again.
fn sync_keyboard() {
    let change = with_shell(|shell| {
        let active = shell.active;
        let focused = shell.host.focused_input_layout().filter(|_| active);
        let action = shell.ime.sync(focused, shell.host.input_press_count());
        let traits = shell.traits.sync(shell.host.focused_soft_keyboard().filter(|_| active), action);
        (action != KeyboardAction::None || traits != TraitsAction::None).then(|| (shell.view.clone(), action, traits))
    })
    .flatten();
    let Some((view, action, traits)) = change else { return };
    if let TraitsAction::Apply(k) | TraitsAction::Restart(k) = traits {
        TRAITS.with(|t| t.set(k));
        let first: bool = unsafe { msg_send![&view, isFirstResponder] };
        if first {
            let _: () = unsafe { msg_send![&view, reloadInputViews] };
        }
    }
    if action != KeyboardAction::None {
        // The view may be first responder for the edit menu alone, with
        // an empty input view: the keyboard takes it back.
        let menu_only = MENU.with(|m| std::mem::take(&mut m.borrow_mut().menu_only));
        let _: bool = unsafe {
            match action {
                KeyboardAction::Hide => msg_send![&view, resignFirstResponder],
                _ => {
                    if menu_only {
                        let _: () = msg_send![&view, reloadInputViews];
                    }
                    msg_send![&view, becomeFirstResponder]
                }
            }
        };
    }
}

/// Show, move or hide the platform's edit menu to match
/// `Host::edit_menu` ([`EditMenuSync`]). The view must be first responder
/// for UIKit to ask it which commands apply; with no field focused it
/// takes first responder with an empty input view, and gives it back once
/// the engine wants no menu. Runs outside the shell borrow: presenting
/// calls back into the view.
fn sync_edit_menu() {
    let Some((view, wanted, field_focused)) = with_shell(|shell| {
        let wanted = shell.host.edit_menu().filter(|_| shell.active);
        (shell.view.clone(), wanted, shell.ime.wanted())
    }) else {
        return;
    };
    let release = MENU.with(|m| {
        let mut m = m.borrow_mut();
        let release = wanted.is_none() && m.menu_only && !field_focused;
        if release {
            m.menu_only = false;
        }
        release
    });
    if release {
        let _: bool = unsafe { msg_send![&view, resignFirstResponder] };
    }
    let action = MENU.with(|m| m.borrow_mut().sync.sync(wanted));
    match action {
        MenuAction::None => {}
        MenuAction::Show(menu) => present_edit_menu(&view, &menu, field_focused),
        MenuAction::Hide => dismiss_edit_menu(),
    }
}

fn present_edit_menu(view: &GpuView, menu: &EditMenu, field_focused: bool) {
    let is_first: bool = unsafe { msg_send![view, isFirstResponder] };
    if !is_first && !field_focused {
        MENU.with(|m| m.borrow_mut().menu_only = true);
        let _: () = unsafe { msg_send![view, reloadInputViews] };
        let _: bool = unsafe { msg_send![view, becomeFirstResponder] };
    }
    let (x, y, w, h) = menu.rect;
    // `UIEditMenuInteraction` is iOS 16+, the deployment target the
    // wrapper links against.
    let (interaction, identifier) = MENU.with(|m| {
        let mut m = m.borrow_mut();
        m.presented += 1;
        let interaction = m
            .interaction
            .get_or_insert_with(|| unsafe {
                let i: Retained<AnyObject> =
                    msg_send_id![msg_send_id![objc2::class!(UIEditMenuInteraction), alloc], initWithDelegate: view];
                let _: () = msg_send![view, addInteraction: &*i];
                i
            })
            .clone();
        (interaction, menu_identifier(m.presented))
    });
    let identifier = NSString::from_str(&identifier);
    let source = CGPoint::new((x + w / 2.0) as f64, y as f64);
    unsafe {
        let configuration: Retained<AnyObject> = msg_send_id![
            objc2::class!(UIEditMenuConfiguration),
            configurationWithIdentifier: &*identifier,
            sourcePoint: source
        ];
        let _: () = msg_send![&interaction, presentEditMenuWithConfiguration: &*configuration];
    }
}

fn dismiss_edit_menu() {
    if let Some(interaction) = MENU.with(|m| m.borrow().interaction.clone()) {
        let _: () = unsafe { msg_send![&interaction, dismissMenu] };
    }
}

/// Whether the platform is showing the edit menu.
fn edit_menu_showing() -> bool {
    MENU.with(|m| m.borrow().sync.shown().is_some())
}

fn menu_identifier(presented: u64) -> String {
    format!("idealyst-edit-menu-{presented}")
}

/// Whether the menu showing offers `cmd` (`canPerformAction:`).
fn edit_menu_offers(cmd: EditCommand) -> bool {
    MENU.with(|m| m.borrow().sync.shown().is_some_and(|menu| menu.commands.contains(&cmd)))
}

/// Where the menu showing points, in the view's points.
fn edit_menu_rect() -> CGRect {
    let (x, y, w, h) = MENU.with(|m| m.borrow().sync.shown().map(|menu| menu.rect)).unwrap_or_default();
    CGRect::new(CGPoint::new(x as f64, y as f64), CGSize::new(w as f64, h as f64))
}

/// The input view while the view is first responder only for the menu:
/// an empty view, so no keyboard shows. `None` (the system keyboard)
/// otherwise.
fn menu_input_view(view: &GpuView) -> Option<Retained<UIView>> {
    if !MENU.with(|m| m.borrow().menu_only) {
        return None;
    }
    let mtm = MainThreadMarker::from(view);
    let empty: Retained<UIView> = unsafe { msg_send_id![mtm.alloc::<UIView>(), initWithFrame: CGRect::ZERO] };
    Some(empty)
}

/// The user picked a command from the menu.
fn on_edit_command(cmd: EditCommand) {
    MENU.with(|m| m.borrow_mut().sync.command_chosen());
    with_shell(|shell| shell.host.run_edit_command(cmd));
    request_frame();
}

/// The platform is closing a menu: `identifier` names the presentation.
/// A menu a newer presentation replaced
/// is ignored; the user closing the one showing is told to the engine.
fn on_edit_menu_closed(identifier: Option<String>) {
    let tell = MENU.with(|m| {
        let mut m = m.borrow_mut();
        if identifier.is_some_and(|id| id != menu_identifier(m.presented)) {
            return false;
        }
        m.sync.platform_closed()
    });
    if tell {
        with_shell(|shell| shell.host.edit_menu_dismissed());
    }
    request_frame();
}

fn start_display_link(view: &GpuView) {
    let link: Retained<NSObject> = unsafe {
        let link: Retained<NSObject> = msg_send_id![
            objc2::class!(CADisplayLink),
            displayLinkWithTarget: view,
            selector: sel!(step:)
        ];
        let run_loop: Retained<NSObject> = msg_send_id![objc2::class!(NSRunLoop), mainRunLoop];
        // Common modes: keep drawing while UIKit tracks a touch.
        let _: () = msg_send![&link, addToRunLoop: &*run_loop, forMode: NSRunLoopCommonModes];
        link
    };
    with_shell(|shell| shell.link = Some(link));
}

fn observe_lifecycle(view: &GpuView) {
    let names = [
        (sel!(appDidEnterBackground:), "UIApplicationDidEnterBackgroundNotification"),
        (sel!(appWillEnterForeground:), "UIApplicationWillEnterForegroundNotification"),
        (sel!(appWillResignActive:), "UIApplicationWillResignActiveNotification"),
        (sel!(appDidBecomeActive:), "UIApplicationDidBecomeActiveNotification"),
        (sel!(keyboardWillChangeFrame:), "UIKeyboardWillChangeFrameNotification"),
        (sel!(contentSizeCategoryChanged:), "UIContentSizeCategoryDidChangeNotification"),
    ];
    unsafe {
        let center: *mut AnyObject = msg_send![objc2::class!(NSNotificationCenter), defaultCenter];
        for (selector, name) in names {
            let name = NSString::from_str(name);
            let _: () = msg_send![
                center,
                addObserver: view,
                selector: selector,
                name: &*name,
                object: std::ptr::null::<AnyObject>()
            ];
        }
    }
}

/// Create the surface (main thread: it attaches a Metal layer to the
/// view) and start the device request on a worker thread. A cold
/// `request_adapter` can take seconds (the Simulator's Metal runs through
/// the Mac's GPU), so it never runs on the main thread; the worker wakes
/// the frame loop when the device is ready.
fn request_device(view: &GpuView) -> Result<Awaiting, String> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::METAL,
        flags: wgpu::InstanceFlags::empty(),
        memory_budget_thresholds: Default::default(),
        backend_options: wgpu::BackendOptions::default(),
        display: None,
    });
    let ptr = NonNull::new(view as *const GpuView as *mut c_void).ok_or("null view")?;
    let target = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(RawDisplayHandle::UiKit(UiKitDisplayHandle::new())),
        raw_window_handle: RawWindowHandle::UiKit(UiKitWindowHandle::new(ptr)),
    };
    // SAFETY: the view outlives the surface — the shell owns both and
    // drops the surface first (`GpuApp::stop` drops the shell while the
    // view is still retained by it).
    let surface = unsafe { instance.create_surface_unsafe(target) }
        .map_err(|e| format!("create_surface: {e}"))?;
    let (pending, deliver) = device_request_policy::request();
    std::thread::Builder::new()
        .name("host-ios-gpu-device".into())
        .spawn(move || {
            // No `compatible_surface`: the surface stays on the main
            // thread, and every Metal device presents to a Metal layer
            // (`adopt_device` still checks).
            let device = (|| {
                let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                }))
                .map_err(|e| format!("no Metal adapter: {e}"))?;
                // The Simulator's Metal reports lower limits than
                // hardware; `device_limits` asks for the WebGPU defaults
                // only when the adapter meets them.
                let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("host-ios-gpu"),
                    required_features: wgpu::Features::empty(),
                    required_limits: render_wgpu::device_limits(&adapter.limits()),
                    memory_hints: wgpu::MemoryHints::default(),
                    experimental_features: wgpu::ExperimentalFeatures::default(),
                    trace: wgpu::Trace::Off,
                }))
                .map_err(|e| format!("request_device: {e}"))?;
                Ok(Device { adapter, device, queue })
            })();
            if deliver.send(device) {
                request_frame();
            }
        })
        .map_err(|e| format!("spawn the device thread: {e}"))?;
    Ok(Awaiting { surface, device: pending })
}

/// Take the device if it has arrived: build the renderer and size the
/// surface from the current viewport (a rotation while it was on its way
/// is already in `shell.viewport`; before the first layout, `on_layout`
/// sizes it). Runs at the start of every frame; a no-op once adopted.
fn adopt_device(shell: &mut Shell) {
    let Some(arrived) = shell.awaiting.as_ref().and_then(|a| a.device.take()) else { return };
    let Awaiting { surface, .. } = shell.awaiting.take().expect("checked above");
    let Device { adapter, device, queue } = match arrived {
        Ok(d) => d,
        Err(e) => {
            log::error!("host-ios-gpu: wgpu init failed: {e}");
            return;
        }
    };
    if !adapter.is_surface_supported(&surface) {
        log::error!("host-ios-gpu: wgpu init failed: the Metal device cannot present to the view");
        return;
    }
    let caps = surface.get_capabilities(&adapter);
    // Non-sRGB: the renderer writes sRGB numbers as-is.
    let format = render_wgpu::target_format(&caps.formats).unwrap_or(caps.formats[0]);
    let (width, height) = shell.viewport.map_or((1, 1), |vp| vp.physical);
    let config = wgpu::SurfaceConfiguration {
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        format,
        color_space: wgpu::SurfaceColorSpace::Auto,
        width,
        height,
        present_mode: wgpu::PresentMode::Fifo,
        desired_maximum_frame_latency: 2,
        alpha_mode: caps.alpha_modes[0],
        view_formats: vec![],
    };
    if shell.viewport.is_some() {
        surface.configure(&device, &config);
    }
    let renderer = Renderer::new(&device, &queue, format);
    shell.gpu = Some(Gpu { surface, device, queue, config, renderer });
    DIRTY.store(true, Ordering::SeqCst);
}

/// Run `f` on the shell, if one is mounted and not already borrowed.
/// The Robot's live `screenshot` verb: draw the current tree offscreen
/// at the view's physical size and reply with the PNG. The verb runs in
/// the bridge's poll on the main thread; if that poll ever lands while
/// the shell is borrowed, the reply waits for the next frame.
#[cfg(feature = "robot")]
fn register_screenshot() {
    runtime_shared::robot::screenshot::register_native_screenshot(|done| {
        PENDING_SCREENSHOTS.with(|q| q.borrow_mut().push(done));
        answer_screenshots();
        request_frame();
    });
}

#[cfg(feature = "robot")]
type ScreenshotReply = Box<dyn FnOnce(Result<runtime_shared::Screenshot, String>)>;

#[cfg(feature = "robot")]
thread_local! {
    static PENDING_SCREENSHOTS: RefCell<Vec<ScreenshotReply>> = const { RefCell::new(Vec::new()) };
}

/// Answer every waiting `screenshot`, if the shell is free.
#[cfg(feature = "robot")]
fn answer_screenshots() {
    if PENDING_SCREENSHOTS.with(|q| q.borrow().is_empty()) {
        return;
    }
    let Some(shot) = with_shell(|shell| match (shell.gpu.as_mut(), shell.viewport) {
        (Some(gpu), Some(vp)) => {
            let rgba = render_wgpu::capture::render_rgba(
                &mut gpu.renderer,
                &shell.host,
                &gpu.device,
                &gpu.queue,
                gpu.config.format,
                vp.logical,
                vp.physical,
            );
            Some(render_wgpu::capture::encode_png(rgba, vp.physical.0, vp.physical.1).map(|png| (png, vp.physical)))
        }
        // The device is still on its way: answer once it draws.
        _ if shell.awaiting.is_some() => None,
        _ => Some(Err("the view has no GPU surface".to_string())),
    })
    .flatten() else {
        return;
    };
    for done in PENDING_SCREENSHOTS.with(|q| std::mem::take(&mut *q.borrow_mut())) {
        done(shot.clone().map(|(png, (width, height))| runtime_shared::Screenshot { png, width, height }));
    }
}

fn with_shell<T>(f: impl FnOnce(&mut Shell) -> T) -> Option<T> {
    SHELL.with(|s| {
        let mut slot = s.try_borrow_mut().ok()?;
        slot.as_mut().map(f)
    })
}

extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *mut c_void, context: *mut c_void, work: extern "C" fn(*mut c_void));
    static NSRunLoopCommonModes: &'static NSString;
}

