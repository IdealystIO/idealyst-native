//! The Android glue: the JNI natives of `io.idealyst.gpu.RustGpuView`,
//! the wgpu device and surface, and the frame loop.
//!
//! Everything runs on the main thread except [`request_frame`], the
//! engine's redraw hook, which may run anywhere: it marks the scene
//! dirty and asks the view for a `Choreographer` frame through JNI.

use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use host_phone_policy::device_request_policy::{self, Pending};
use host_phone_policy::edit_menu_policy::{EditMenuSync, MenuAction};
use host_phone_policy::frame_policy::{FramePacer, Tick};
use host_phone_policy::ime_raise_policy::{ImeRaise, KeyboardAction};
use host_phone_policy::key_input_policy;
use host_phone_policy::keyboard_policy::{self, KeyboardMailbox};
use host_phone_policy::keyboard_traits_policy::{KeyboardTraitsSync, TraitsAction};
use host_phone_policy::touch_ids_policy::TouchIds;
use host_phone_policy::viewport_policy::{self, Viewport};
use jni::objects::{GlobalRef, JFloatArray, JIntArray, JObject, JString, JValue};
use jni::sys::{jboolean, jfloat, jint, jlong, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;
use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use render_api::{KeyEvent, PointerButton, PointerEvent};
use render_wgpu::newcore::{NewCoreApp, SceneElement, SceneRegistry};
use render_wgpu::{install_redraw_hook, EditMenu, Host, Painter, Renderer, SoftKeyboard, WgpuBackend};
use runtime_layout::LayoutNode;
use runtime_shared::app_state::{report, AppStateChange, PointerKind};
use runtime_shared::primitives::text_input::ContentSensitivity;

use crate::motion_policy::{self, Phase};
use crate::{ime_policy, insets_policy, menu_policy};

const VIEW_CLASS: &str = "io/idealyst/gpu/RustGpuView";

/// The scene asked for a paint since the last drawn frame.
static DIRTY: AtomicBool = AtomicBool::new(true);
/// A `Choreographer` frame is posted, or the loop is about to post one.
/// Lets the redraw hook skip the JNI call while frames are running.
static FRAMES_RUNNING: AtomicBool = AtomicBool::new(false);
/// The view, for [`request_frame`] on any thread.
static VIEW: Mutex<Option<GlobalRef>> = Mutex::new(None);

/// The activity's context, published at `attach`: where the OS text size is
/// re-read on a configuration change.
static CONTEXT: Mutex<Option<GlobalRef>> = Mutex::new(None);

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
    /// Keyboard reports not yet given to the engine. Outside the shell's
    /// cell: an inset can arrive while the shell is borrowed.
    static KEYBOARD: RefCell<KeyboardMailbox> = RefCell::new(KeyboardMailbox::default());
    /// Which IME inset reports move the engine (see `ImeReports`).
    static IME_REPORTS: RefCell<insets_policy::ImeReports> = RefCell::new(insets_policy::ImeReports::default());
    /// The edit menu the view is showing. Outside the shell's cell:
    /// finishing the `ActionMode` calls back into `nativeEditMenuClosed`
    /// while the shell syncs it.
    static MENU: RefCell<EditMenuSync<EditMenu>> = RefCell::new(EditMenuSync::default());
}

type MountFn = Box<dyn FnOnce(Rc<RefCell<WgpuBackend>>) -> NewCoreApp>;

/// What the worker thread hands back: everything here is `Send`.
struct Device {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
}

/// What outlives a surface: Android destroys the surface whenever the
/// app leaves the screen, and the device, its renderer (glyph atlas,
/// pipelines) and the app keep going. Built from the [`Device`] and the
/// first surface after it arrives (the renderer's format comes from the
/// surface).
struct Gpu {
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    format: wgpu::TextureFormat,
}

/// One `Surface` from `surfaceChanged` until `surfaceDestroyed`.
struct Target {
    surface: ManuallyDrop<wgpu::Surface<'static>>,
    /// `None` until the device has arrived and the surface is sized.
    config: Option<wgpu::SurfaceConfiguration>,
    window: NonNull<ndk_sys::ANativeWindow>,
}

impl Drop for Target {
    fn drop(&mut self) {
        // The wgpu surface draws into the window: drop it before giving
        // back the reference `ANativeWindow_fromSurface` took.
        unsafe {
            ManuallyDrop::drop(&mut self.surface);
            ndk_sys::ANativeWindow_release(self.window.as_ptr());
        }
    }
}

struct Shell {
    /// Declared first so the app unmounts while the host and GPU it
    /// draws through are still alive.
    app: Option<NewCoreApp>,
    view: GlobalRef,
    /// The `FrameLayout` over the view that SDKs' platform views (a web
    /// view, `render_api::native_view`) are placed in.
    native_layer: GlobalRef,
    host: Host,
    instance: wgpu::Instance,
    /// The device request while the device is on its way
    /// ([`device_request_policy`]); `None` once it has arrived or failed.
    awaiting: Option<Pending<Result<Device, String>>>,
    /// An arrived device waiting for a surface to build [`Gpu`] with.
    device: Option<Device>,
    target: Option<Target>,
    /// Set once the device and a surface are both there; until then
    /// frames draw nothing.
    gpu: Option<Gpu>,
    viewport: Option<Viewport>,
    /// The app's build, run when the surface first has a size.
    mount: Option<MountFn>,
    touches: TouchIds,
    pacer: FramePacer,
    /// False while the window is not visible.
    visible: bool,
    /// When to raise and lower the soft keyboard: input focus, and
    /// presses on the focused input.
    ime: ImeRaise<LayoutNode>,
    /// The keyboard traits (`EditorInfo`) last handed to the view.
    traits: KeyboardTraitsSync<SoftKeyboard>,
    /// The app-wide content sensitivity from the manifest, read once.
    app_sensitivity: ContentSensitivity,
    /// The view is marked sensitive (`View.setContentSensitivity`); it
    /// starts unmarked (`Auto`, and a `SurfaceView` has no password hint).
    marked_sensitive: bool,
    /// The last safe area pushed, logical px (left, top, right, bottom).
    safe_area: insets_policy::Edges<f32>,
    /// The Activity's system Back, routed to the app's back handlers
    /// (`attach`). The engine's hook holds it weakly; dropping this at
    /// [`GpuApp::stop`] takes the callback off the Activity.
    system_back: Option<Rc<backend_android::SystemBack>>,
}

/// The running GPU app. Keep it for the activity's lifetime;
/// [`GpuApp::stop`] unmounts the app and removes the view (the wrapper's
/// `detach`).
pub struct GpuApp {
    _not_send: std::marker::PhantomData<*const ()>,
}

impl GpuApp {
    /// Unmount the app, drop the surface and remove the view.
    pub fn stop(self, env: &mut JNIEnv) {
        let shell = SHELL.with(|s| s.borrow_mut().take());
        let Some(mut shell) = shell else { return };
        // Off the Activity's dispatcher first: left registered it would
        // keep swallowing Back for an app that is gone.
        shell.system_back = None;
        *VIEW.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if shell.ime.wanted() {
            let _ = env.call_method(shell.view.as_obj(), "setKeyboardShown", "(Z)V", &[JValue::Bool(JNI_FALSE)]);
        }
        let _ = env.call_method(shell.view.as_obj(), "hideEditMenu", "()V", &[]);
        clear_exception(env);
        MENU.with(|m| *m.borrow_mut() = EditMenuSync::default());
        if let Some(app) = shell.app.take() {
            app.stop();
        }
        render_api::native_view::set_native_parent(None);
        remove_from_parent(env, &shell.native_layer);
        shell.target = None;
        let parent = env
            .call_method(shell.view.as_obj(), "getParent", "()Landroid/view/ViewParent;", &[])
            .and_then(|p| p.l());
        if let Ok(parent) = parent {
            if !parent.is_null() {
                let _ = env.call_method(
                    &parent,
                    "removeView",
                    "(Landroid/view/View;)V",
                    &[JValue::Object(shell.view.as_obj())],
                );
            }
        }
        clear_exception(env);
    }
}

/// Run `build`'s app full screen in `root`, drawn by `render-wgpu` with
/// `skin` (normally `NativeSkin::new(Platform::Android)`).
///
/// `context` is the activity, `root` the `ViewGroup` the wrapper's
/// activity set as its content. `register` runs after the builtin
/// primitives are registered, the seam for apps and SDKs to add scene
/// payload handlers. The app mounts when the view's surface first has a
/// size, so its first build sees the real viewport and safe area. The
/// GPU device is requested on a worker thread from here on and is not
/// waited for: the app mounts and takes input meanwhile, and the first
/// frame draws when the device arrives.
///
/// Call on the main thread, from the JNI `attach` the activity calls
/// (the `RustGpuView` class is found through that call's class loader).
pub fn attach<R, B>(
    env: &mut JNIEnv,
    context: &JObject,
    root: &JObject,
    skin: Rc<dyn Painter>,
    register: R,
    build: B,
) -> GpuApp
where
    R: FnOnce(&mut SceneRegistry<WgpuBackend>) + 'static,
    B: FnOnce() -> SceneElement + 'static,
{
    // The flush driver rides `schedule_microtask`, so the scheduler
    // exists before anything mounts. Idempotent.
    backend_android::install_scheduler();
    install_redraw_hook(Box::new(request_frame));
    // SDKs reach the platform through `ndk_context` (the clipboard,
    // camera, storage…). The native backend publishes the activity when it
    // is created; this shell has none, so it publishes it here, before the
    // app mounts. Without it the first such SDK call panics.
    let published = env.new_global_ref(context).expect("host-android-gpu: global ref to the context");
    backend_android::publish_context(&published);
    // The OS text size (Configuration.fontScale), before the first build
    // reads it. The one reader on Android, shared with the native backend.
    backend_android::install_text_scale(&published);
    *CONTEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some(published.clone());

    let view = env
        .new_object(VIEW_CLASS, "(Landroid/content/Context;)V", &[JValue::Object(context)])
        .expect("host-android-gpu: construct io.idealyst.gpu.RustGpuView (is the crate's runtime/kotlin in the APK?)");
    // `ViewGroup.addView(child, width, height)` with MATCH_PARENT (-1).
    env.call_method(
        root,
        "addView",
        "(Landroid/view/View;II)V",
        &[JValue::Object(&view), JValue::Int(-1), JValue::Int(-1)],
    )
    .expect("host-android-gpu: add the GPU view to the root");
    let view = env.new_global_ref(&view).expect("host-android-gpu: global ref to the view");
    let native_layer = add_native_layer(env, context, root);
    // Fixed for the installed app, so read before the app mounts.
    let app_sensitivity = backend_android::app_content_sensitivity(&view);
    *VIEW.lock().unwrap_or_else(|e| e.into_inner()) = Some(view.clone());

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::VULKAN,
        flags: wgpu::InstanceFlags::empty(),
        memory_budget_thresholds: Default::default(),
        backend_options: wgpu::BackendOptions::default(),
        display: None,
    });
    let awaiting = match request_device(&instance) {
        Ok(p) => Some(p),
        Err(e) => {
            log::error!("host-android-gpu: wgpu init failed: {e}");
            None
        }
    };

    let host = Host::new(skin, runtime_shared::ColorScheme::Light);
    // Copy, cut and paste reach the OS clipboard (the `clipboard` SDK),
    // not only the app's own.
    host.set_clipboard(Rc::new(render_wgpu::SystemClipboard));
    // `open_url` reaches the system browser or the scheme's handler.
    host.set_url_opener(url_opener::open);
    // System Back (button and gesture) reaches the app's back handlers:
    // the stack navigators' pops and `on_back`. The Android backend's
    // `RustSystemBack`, the one implementation on Android (§7a). Installed
    // before the app mounts, so a handler the first build registers can
    // turn it on, and so any `OnBackPressedCallback` added later (an SDK's
    // platform view) takes Back ahead of it, as on the native backend.
    let system_back =
        backend_android::SystemBack::install(&published, render_wgpu::newcore::dispatch_system_back).map(Rc::new);
    if let Some(back) = &system_back {
        let back = Rc::downgrade(back);
        host.set_system_back_hook(move |wanted| {
            if let Some(back) = back.upgrade() {
                back.set_wanted(wanted);
            }
        });
    }
    let mount: MountFn = Box::new(move |backend| {
        // The process ends with the app: leave the worlds in the
        // thread-locals rather than tearing them down in TLS
        // destructors, where a cleanup can abort.
        runtime_world::leave_worlds_at_thread_end();
        render_wgpu::newcore::start(backend, register, build)
    });

    SHELL.with(|s| {
        *s.borrow_mut() = Some(Shell {
            app: None,
            view,
            native_layer,
            host,
            instance,
            awaiting,
            device: None,
            target: None,
            gpu: None,
            viewport: None,
            mount: Some(mount),
            touches: TouchIds::new(),
            pacer: FramePacer::default(),
            visible: true,
            ime: ImeRaise::default(),
            traits: KeyboardTraitsSync::default(),
            app_sensitivity,
            marked_sensitive: false,
            safe_area: (0.0, 0.0, 0.0, 0.0),
            system_back,
        })
    });
    #[cfg(feature = "robot")]
    register_screenshot();
    GpuApp { _not_send: std::marker::PhantomData }
}

/// Add the layer SDKs place platform views in (`render_api::native_view`):
/// a `FrameLayout` filling `root`, above the GPU view, so a child placed by
/// its margins draws over the surface (a `SurfaceView` draws behind its
/// window). Touches that land on no child fall through to the GPU view: a
/// `FrameLayout` takes none itself. Set as the native parent.
fn add_native_layer(env: &mut JNIEnv, context: &JObject, root: &JObject) -> GlobalRef {
    let layer = env
        .new_object("android/widget/FrameLayout", "(Landroid/content/Context;)V", &[JValue::Object(context)])
        .expect("host-android-gpu: construct the native-view layer");
    env.call_method(
        root,
        "addView",
        "(Landroid/view/View;II)V",
        &[JValue::Object(&layer), JValue::Int(-1), JValue::Int(-1)],
    )
    .expect("host-android-gpu: add the native-view layer to the root");
    let layer = env.new_global_ref(&layer).expect("host-android-gpu: global ref to the native-view layer");
    let raw = NonNull::new(layer.as_obj().as_raw().cast::<std::ffi::c_void>()).expect("a live global ref");
    render_api::native_view::set_native_parent(Some(render_api::native_view::NativeParent::Android {
        view_group: raw,
    }));
    layer
}

/// Take `view` out of its parent, if it has one.
fn remove_from_parent(env: &mut JNIEnv, view: &GlobalRef) {
    let parent = env.call_method(view.as_obj(), "getParent", "()Landroid/view/ViewParent;", &[]).and_then(|p| p.l());
    if let Ok(parent) = parent {
        if !parent.is_null() {
            let _ = env.call_method(&parent, "removeView", "(Landroid/view/View;)V", &[JValue::Object(view.as_obj())]);
        }
    }
    clear_exception(env);
}

// ---------------------------------------------------------------------------
// Natives of io.idealyst.gpu.RustGpuView
// ---------------------------------------------------------------------------

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeSurfaceChanged<'l>(
    env: JNIEnv<'l>,
    _this: JObject<'l>,
    surface: JObject<'l>,
    width: jint,
    height: jint,
    density: jfloat,
) {
    let scale = if density.is_finite() && density > 0.0 { density as f64 } else { 1.0 };
    // Platform views are placed in the layer's pixels.
    render_api::native_view::set_native_scale((scale as f32, scale as f32));
    let bounds = (width as f64 / scale, height as f64 / scale);
    let Some(next) = viewport_policy::viewport(bounds, scale) else { return };
    // SAFETY: `surface` is the live `android.view.Surface` the callback
    // was given; the window reference this takes is released by
    // `Target::drop`.
    let window = unsafe { ndk_sys::ANativeWindow_fromSurface(env.get_raw().cast(), surface.as_raw().cast()) };
    let Some(window) = NonNull::new(window) else {
        log::error!("host-android-gpu: ANativeWindow_fromSurface returned null");
        return;
    };

    let mount = SHELL.with(|s| {
        let mut slot = s.borrow_mut();
        let shell = slot.as_mut()?;
        let same_window = shell.target.as_ref().is_some_and(|t| t.window == window);
        if same_window {
            // A resize of the surface we already draw to: give back the
            // extra reference and reconfigure.
            unsafe { ndk_sys::ANativeWindow_release(window.as_ptr()) };
        } else {
            shell.target = None;
            match create_target(&shell.instance, window) {
                Ok(target) => shell.target = Some(target),
                Err(e) => {
                    log::error!("host-android-gpu: wgpu init failed: {e}");
                    return None;
                }
            }
        }
        let resized = viewport_policy::changed(shell.viewport, next);
        if resized {
            shell.viewport = Some(next);
            // The first build classifies its breakpoint from this TLS
            // seed (the live viewport sink is installed by `start`);
            // later changes reach the app through `Host::set_viewport`.
            runtime_shared::set_viewport_size(runtime_shared::ViewportSize {
                width: next.logical.0,
                height: next.logical.1,
            });
            shell.host.set_viewport(next.logical.0, next.logical.1);
            // Display scale for `srcset` image picks: the TLS seed the first
            // build reads, then the live push (same split as the viewport).
            runtime_shared::set_display_scale(next.scale);
            shell.host.set_display_scale(next.scale);
        }
        // Sizes the surface if the device is here; if not, the app
        // mounts anyway and the surface is sized when it arrives.
        fit_surface(shell);
        let mount = shell.mount.take()?;
        Some((mount, shell.host.backend().clone(), shell.safe_area))
    });
    if let Some((mount, backend, safe_area)) = mount {
        push_safe_area(safe_area);
        let app = mount(backend);
        report(AppStateChange::PrimaryPointer(PointerKind::Coarse));
        report(AppStateChange::Focused(true));
        render_wgpu::newcore::schedule_flush();
        with_shell(|shell| shell.app = Some(app));
    }
    // Draw the new size now, inside the surface callback, so the first
    // frame after a resize or a return to the screen is never stale.
    DIRTY.store(true, Ordering::SeqCst);
    draw_now();
    request_frame();
}

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeSurfaceDestroyed<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
) {
    // The window goes away when this returns: stop drawing into it.
    with_shell(|shell| shell.target = None);
}

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeFrame<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
) -> jboolean {
    let keep_going = draw_now();
    sync_keyboard();
    sync_edit_menu();
    if keep_going {
        return JNI_TRUE;
    }
    FRAMES_RUNNING.store(false, Ordering::SeqCst);
    // A request that raced the stop saw frames still running and did
    // not post; keep going for it.
    if DIRTY.load(Ordering::SeqCst) && !FRAMES_RUNNING.swap(true, Ordering::SeqCst) {
        return JNI_TRUE;
    }
    JNI_FALSE
}

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeTouch<'l>(
    env: JNIEnv<'l>,
    _this: JObject<'l>,
    action: jint,
    action_index: jint,
    ids: JIntArray<'l>,
    xs: JFloatArray<'l>,
    ys: JFloatArray<'l>,
    density: jfloat,
) {
    let Some(pointers) = read_pointers(&env, &ids, &xs, &ys) else { return };
    let changes = motion_policy::changes(action, action_index, &pointers, density);
    with_shell(|shell| {
        for c in changes {
            let key = c.pointer as usize;
            let id = match c.phase {
                Phase::Began => Some(shell.touches.begin(key)),
                Phase::Moved => shell.touches.get(key),
                Phase::Ended | Phase::Cancelled => shell.touches.end(key),
            };
            let Some(id) = id else { continue };
            let ev = PointerEvent { id, button: PointerButton::Primary, position: c.position };
            match c.phase {
                Phase::Began => shell.host.pointer_down(ev),
                Phase::Moved => shell.host.pointer_move(ev),
                Phase::Ended => shell.host.pointer_up(ev),
                Phase::Cancelled => shell.host.pointer_cancel(),
            }
        }
    });
    request_frame();
    // A tap may have focused or blurred a text input.
    sync_keyboard();
}

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeCommitText<'l>(
    mut env: JNIEnv<'l>,
    _this: JObject<'l>,
    text: JString<'l>,
    soft: jboolean,
) -> jboolean {
    let Ok(text) = env.get_string(&text).map(String::from) else { return JNI_FALSE };
    to_jboolean(send_keys(key_input_policy::insert_text(&text), soft == JNI_TRUE))
}

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeDeleteSurrounding<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
    before: jint,
    after: jint,
) {
    send_keys(ime_policy::delete_surrounding(before, after), true);
}

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeKeyCode<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
    key_code: jint,
    meta_state: jint,
    soft: jboolean,
) -> jboolean {
    match ime_policy::key_code(key_code, ime_policy::modifiers(meta_state)) {
        Some(events) => to_jboolean(send_keys(events, soft == JNI_TRUE)),
        None => JNI_FALSE,
    }
}

/// The activity handled a configuration change itself (`configChanges`):
/// re-read the OS text size, then flush, so every text restyles at the new
/// size and a frame draws it.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeConfigurationChanged<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
) {
    let context = CONTEXT.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(context) = context {
        backend_android::report_text_scale(&context);
        render_wgpu::newcore::schedule_flush();
        request_frame();
    }
}

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeInsets<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
    view_x: jint,
    view_y: jint,
    view_width: jint,
    view_height: jint,
    window_width: jint,
    window_height: jint,
    density: jfloat,
) {
    let next = insets_policy::safe_area(
        (left, top, right, bottom),
        (view_x, view_y, view_width, view_height),
        (window_width, window_height),
        density,
    );
    let mounted = with_shell(|shell| {
        let changed = shell.safe_area != next;
        shell.safe_area = next;
        changed && shell.app.is_some()
    });
    // Before the mount the value waits in the shell and is pushed
    // with the first build.
    if mounted == Some(true) {
        push_safe_area(next);
        request_frame();
    }
}

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeKeyboard<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
    phase: jint,
    ime_bottom: jint,
    duration_ms: jlong,
    view_x: jint,
    view_y: jint,
    view_width: jint,
    view_height: jint,
    window_width: jint,
    window_height: jint,
    density: jfloat,
) {
    let height = insets_policy::keyboard_overlap(
        ime_bottom,
        (view_x, view_y, view_width, view_height),
        (window_width, window_height),
        density,
    );
    let Some(phase) = insets_policy::ImePhase::from_code(phase) else { return };
    let report = IME_REPORTS.with(|r| r.borrow_mut().report(phase, height, duration_ms));
    let Some((height, duration_ms)) = report else { return };
    KEYBOARD.with(|k| k.borrow_mut().post(height, keyboard_policy::android_transition(duration_ms)));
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

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeVisible<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
    visible: jboolean,
) {
    let visible = visible != JNI_FALSE;
    let changed = with_shell(|shell| {
        if shell.visible == visible {
            return false;
        }
        shell.visible = visible;
        if visible {
            shell.pacer.reset();
        } else if !shell.touches.clear().is_empty() {
            // Android cancels the gesture of a window that goes away
            // without always delivering ACTION_CANCEL to it.
            shell.host.pointer_cancel();
        }
        shell.host.app_visibility(visible);
        true
    });
    if changed == Some(true) {
        report(AppStateChange::Visible(visible));
        if visible {
            request_frame();
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeFocus<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
    focused: jboolean,
) {
    let focused = focused != JNI_FALSE;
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
// Input helpers
// ---------------------------------------------------------------------------

fn read_pointers(
    env: &JNIEnv,
    ids: &JIntArray,
    xs: &JFloatArray,
    ys: &JFloatArray,
) -> Option<Vec<(i32, f32, f32)>> {
    let n = env.get_array_length(ids).ok()? as usize;
    let mut id_buf = vec![0; n];
    let mut x_buf = vec![0.0; n];
    let mut y_buf = vec![0.0; n];
    env.get_int_array_region(ids, 0, &mut id_buf).ok()?;
    env.get_float_array_region(xs, 0, &mut x_buf).ok()?;
    env.get_float_array_region(ys, 0, &mut y_buf).ok()?;
    Some((0..n).map(|i| (id_buf[i], x_buf[i], y_buf[i])).collect())
}

/// Feed key events to the host; true when the host took the press.
/// `soft`: the soft keyboard made them (`InputConnection`), so the field
/// hears `KeySource::SoftKeyboard` (`Host::soft_key`); a hardware
/// keyboard's arrive through `onKeyDown`.
fn send_keys(events: Vec<KeyEvent>, soft: bool) -> bool {
    let handled = with_shell(|shell| {
        let mut handled = false;
        for ev in &events {
            let took = if soft { shell.host.soft_key(ev) } else { shell.host.key(ev) };
            if ev.pressed {
                handled |= took;
            }
        }
        handled
    })
    .unwrap_or(false);
    request_frame();
    sync_keyboard();
    sync_edit_menu();
    handled
}

fn to_jboolean(b: bool) -> jboolean {
    if b { JNI_TRUE } else { JNI_FALSE }
}

/// Report the safe area to the mounted world's source
/// (`runtime_vocabulary::safe_area`), which every `safe_area` container
/// re-applies from, and to `runtime_shared`'s signal, which the wgpu
/// backend's padding reads; the push runs outside `World::enter`, so a
/// flush commits it.
fn push_safe_area((left, top, right, bottom): insets_policy::Edges<f32>) {
    let insets = runtime_shared::EdgeInsets { top, right, bottom, left };
    runtime_shared::set_safe_area_insets(insets);
    runtime_vocabulary::safe_area::push(insets);
    render_wgpu::newcore::schedule_flush();
}

/// Bring the soft keyboard up when a text input gains focus or the
/// focused input is pressed, and down when no input has focus
/// ([`ImeRaise`]). A press matters after the user closed the keyboard
/// with Back while the input kept its focus: `raiseKeyboard` shows it
/// again without restarting the edit session, so a composition in
/// progress survives a tap on its own field. The JNI call runs outside
/// the shell borrow: `showSoftInput` can call back into the view
/// synchronously.
///
/// The keyboard's look follows the focused field
/// ([`KeyboardTraitsSync`]): its `EditorInfo` (the layout, the mask and the
/// return key's action, from the Android backend's own table,
/// `backend_android::editor_info_policy`) is handed to the view before a
/// show, whose `restartInput` reads it, and handed over with a restart
/// when it changes while the keyboard is up.
fn sync_keyboard() {
    let change = with_shell(|shell| {
        let visible = shell.visible;
        let focused = shell.host.focused_input_layout().filter(|_| visible);
        let action = shell.ime.sync(focused, shell.host.input_press_count());
        let traits = shell.traits.sync(shell.host.focused_soft_keyboard().filter(|_| visible), action);
        (action != KeyboardAction::None || traits != TraitsAction::None).then(|| (shell.view.clone(), action, traits))
    })
    .flatten();
    if let Some((view, action, traits)) = change {
        backend_android::with_jni_env(|env| {
            if let TraitsAction::Apply(k) | TraitsAction::Restart(k) = traits {
                let info = backend_android::editor_info_policy::editor_info(k.kind, k.return_key, k.secure, k.multiline);
                let restart = matches!(traits, TraitsAction::Restart(_));
                let _ = env.call_method(
                    view.as_obj(),
                    "setEditorInfo",
                    "(IIZ)V",
                    &[JValue::Int(info.input_type), JValue::Int(info.ime_options), JValue::Bool(restart as u8)],
                );
                clear_exception(env);
            }
            let _ = match action {
                KeyboardAction::Raise => env.call_method(view.as_obj(), "raiseKeyboard", "()V", &[]),
                KeyboardAction::Show => {
                    env.call_method(view.as_obj(), "setKeyboardShown", "(Z)V", &[JValue::Bool(JNI_TRUE)])
                }
                KeyboardAction::Hide => {
                    env.call_method(view.as_obj(), "setKeyboardShown", "(Z)V", &[JValue::Bool(JNI_FALSE)])
                }
                KeyboardAction::None => return,
            };
            clear_exception(env);
        });
    }
}

/// Mark the view sensitive to a screen share (Android 15+) while a field
/// the engine counts sensitive is on screen, and unmark it once none is
/// (`Host::shows_sensitive_text`, under the app-wide setting). The engine
/// draws every field into this one view, so Android can't see a password
/// field itself, as it does an `EditText` (the native backend marks each
/// field). Runs before each frame draws, so the frame that first shows a
/// sensitive field draws into a marked view; a field the frame's own layout
/// mounts (a virtualized list's) is marked from the next frame. The JNI
/// call runs outside the shell borrow.
fn sync_content_sensitivity() {
    let change = with_shell(|shell| {
        let sensitive = shell.host.shows_sensitive_text(shell.app_sensitivity);
        (sensitive != shell.marked_sensitive).then(|| {
            shell.marked_sensitive = sensitive;
            (shell.view.clone(), sensitive)
        })
    })
    .flatten();
    if let Some((view, sensitive)) = change {
        backend_android::mark_view_sensitive(&view, sensitive);
    }
}

/// Show, move or hide the view's floating text toolbar to match
/// `Host::edit_menu` ([`EditMenuSync`]). The JNI call runs outside the
/// shell borrow and the menu's: hiding finishes the `ActionMode`, which
/// reports back through `nativeEditMenuClosed` at once.
fn sync_edit_menu() {
    let Some((view, wanted)) = with_shell(|shell| {
        let wanted = shell.host.edit_menu().filter(|_| shell.visible);
        (shell.view.clone(), wanted)
    }) else {
        return;
    };
    let action = MENU.with(|m| m.borrow_mut().sync(wanted));
    backend_android::with_jni_env(|env| {
        let _ = match action {
            MenuAction::None => return,
            MenuAction::Show(menu) => {
                let (x, y, w, h) = menu.rect;
                env.call_method(
                    view.as_obj(),
                    "showEditMenu",
                    "(FFFFI)V",
                    &[
                        JValue::Float(x),
                        JValue::Float(y),
                        JValue::Float(x + w),
                        JValue::Float(y + h),
                        JValue::Int(menu_policy::bits(&menu.commands)),
                    ],
                )
            }
            MenuAction::Hide => env.call_method(view.as_obj(), "hideEditMenu", "()V", &[]),
        };
        clear_exception(env);
    });
}

/// An item of the floating toolbar was picked; the view finishes the
/// toolbar right after.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeEditCommand<'l>(
    _env: JNIEnv<'l>,
    _this: JObject<'l>,
    bit: jint,
) {
    let Some(cmd) = menu_policy::command(bit) else { return };
    MENU.with(|m| m.borrow_mut().command_chosen());
    with_shell(|shell| shell.host.run_edit_command(cmd));
    request_frame();
}

/// The floating toolbar closed: after a command, after the shell hid it,
/// or by the user (Back, a tap outside it), which the engine hears.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_gpu_RustGpuView_nativeEditMenuClosed<'l>(_env: JNIEnv<'l>, _this: JObject<'l>) {
    if MENU.with(|m| m.borrow_mut().platform_closed()) {
        with_shell(|shell| shell.host.edit_menu_dismissed());
    }
    request_frame();
}

// ---------------------------------------------------------------------------
// Frames
// ---------------------------------------------------------------------------

/// The engine's redraw hook (any thread): mark dirty and make sure a
/// `Choreographer` frame is coming.
fn request_frame() {
    DIRTY.store(true, Ordering::SeqCst);
    if FRAMES_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    let view = VIEW.lock().unwrap_or_else(|e| e.into_inner()).clone();
    match view {
        Some(view) => backend_android::with_jni_env(|env| {
            let _ = env.call_method(view.as_obj(), "requestFrame", "()V", &[]);
            clear_exception(env);
        }),
        None => FRAMES_RUNNING.store(false, Ordering::SeqCst),
    }
}

/// Draw if the pacer says so; returns whether frames should continue.
fn draw_now() -> bool {
    with_shell(adopt_device);
    apply_keyboard();
    // Every frame, not only after a touch: focus set from code or by the
    // Robot comes with no input event, and requests a frame instead.
    sync_keyboard();
    sync_content_sensitivity();
    #[cfg(feature = "robot")]
    answer_screenshots();
    let tick = with_shell(|shell| {
        let tick = shell.pacer.tick(shell.visible, DIRTY.swap(false, Ordering::SeqCst));
        if tick == Tick::Draw {
            let animating = draw_frame(shell);
            shell.pacer.drew(animating);
        }
        tick
    });
    matches!(tick, Some(Tick::Draw | Tick::Skip))
}

/// Draw one frame; returns whether animations are still in flight.
fn draw_frame(shell: &mut Shell) -> bool {
    let (Some(target), Some(gpu), Some(vp)) = (shell.target.as_mut(), shell.gpu.as_mut(), shell.viewport)
    else {
        return false;
    };
    let Some(config) = target.config.as_ref() else { return false };
    let tex = match target.surface.get_current_texture() {
        wgpu::CurrentSurfaceTexture::Success(t) | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
        wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
            target.surface.configure(&gpu.device, config);
            DIRTY.store(true, Ordering::SeqCst);
            return true;
        }
        wgpu::CurrentSurfaceTexture::Timeout
        | wgpu::CurrentSurfaceTexture::Occluded
        | wgpu::CurrentSurfaceTexture::Validation => return false,
    };
    let view = tex.texture.create_view(&wgpu::TextureViewDescriptor::default());
    gpu.renderer.render(
        &shell.host,
        &gpu.device,
        &gpu.queue,
        &view,
        vp.logical,
        (0.0, 0.0, vp.physical.0 as f32, vp.physical.1 as f32),
    );
    gpu.queue.present(tex);
    shell.host.tick()
}

/// Start the device request on a worker thread. A cold
/// `request_adapter` can take seconds on a loaded machine, so it never
/// runs on the main thread; the worker wakes the frame loop when the
/// device is ready.
fn request_device(instance: &wgpu::Instance) -> Result<Pending<Result<Device, String>>, String> {
    let instance = instance.clone();
    let (pending, deliver) = device_request_policy::request();
    std::thread::Builder::new()
        .name("host-android-gpu-device".into())
        .spawn(move || {
            // No `compatible_surface`: the request starts before the view
            // has a surface (`fit_surface` checks presentation when it
            // does).
            let device = (|| {
                let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    compatible_surface: None,
                    force_fallback_adapter: false,
                    apply_limit_buckets: false,
                }))
                .map_err(|e| format!("no Vulkan adapter: {e}"))?;
                // Exactly the adapter's limits: the emulator advertises
                // some below `downlevel_defaults`, and the renderer needs
                // nothing past what every adapter has.
                let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("host-android-gpu"),
                    required_features: wgpu::Features::empty(),
                    required_limits: adapter.limits(),
                    memory_hints: wgpu::MemoryHints::default(),
                    experimental_features: wgpu::ExperimentalFeatures::default(),
                    trace: wgpu::Trace::Off,
                }))
                .map_err(|e| format!("request_device: {e}"))?;
                Ok(Device { adapter, device, queue })
            })();
            // `request_frame` posts to the main looper from this thread.
            if deliver.send(device) {
                request_frame();
            }
        })
        .map_err(|e| format!("spawn the device thread: {e}"))?;
    Ok(pending)
}

/// Take the device if it has arrived and size the surface for it. Runs
/// at the start of every frame; a no-op once the device is here.
fn adopt_device(shell: &mut Shell) {
    let Some(arrived) = shell.awaiting.as_ref().and_then(|p| p.take()) else { return };
    shell.awaiting = None;
    match arrived {
        Ok(device) => {
            shell.device = Some(device);
            fit_surface(shell);
            DIRTY.store(true, Ordering::SeqCst);
        }
        Err(e) => log::error!("host-android-gpu: wgpu init failed: {e}"),
    }
}

/// Size the current surface to the viewport, building [`Gpu`] first if
/// the device has arrived but had no surface yet. Waits (does nothing)
/// while the device, the surface or the viewport is missing: whichever
/// comes last calls this again. A rotation or a new window while the
/// device was on its way is already in `shell.viewport` / `shell.target`.
fn fit_surface(shell: &mut Shell) {
    let (Some(target), Some(vp)) = (shell.target.as_mut(), shell.viewport) else { return };
    if shell.gpu.is_none() {
        let Some(device) = shell.device.take() else { return };
        match build_gpu(device, &target.surface) {
            Ok(gpu) => shell.gpu = Some(gpu),
            Err(e) => {
                log::error!("host-android-gpu: wgpu init failed: {e}");
                return;
            }
        }
    }
    let gpu = shell.gpu.as_ref().expect("built above");
    let size = vp.physical;
    if target.config.as_ref().is_some_and(|c| (c.width, c.height) == size) {
        return;
    }
    // The surface's own default config for this adapter: the emulator
    // is fussy about format and alpha-mode pairs. Then the renderer's
    // format and vsync.
    let Some(mut config) = target.surface.get_default_config(&gpu.adapter, size.0, size.1) else {
        log::error!("host-android-gpu: the surface is not supported by the adapter");
        return;
    };
    config.format = gpu.format;
    config.usage = wgpu::TextureUsages::RENDER_ATTACHMENT;
    config.present_mode = wgpu::PresentMode::Fifo;
    target.surface.configure(&gpu.device, &config);
    target.config = Some(config);
}

/// The renderer for `device`, in the format `surface` takes.
fn build_gpu(device: Device, surface: &wgpu::Surface<'static>) -> Result<Gpu, String> {
    let Device { adapter, device, queue } = device;
    if !adapter.is_surface_supported(surface) {
        return Err("the Vulkan device cannot present to the view".into());
    }
    let caps = surface.get_capabilities(&adapter);
    // Non-sRGB: the renderer writes sRGB numbers as-is.
    let format = render_wgpu::target_format(&caps.formats)
        .or_else(|| caps.formats.first().copied())
        .ok_or("the surface supports no format")?;
    let renderer = Renderer::new(&device, &queue, format);
    Ok(Gpu { adapter, device, queue, renderer, format })
}

/// A surface for `window`, sized later by [`fit_surface`].
fn create_target(instance: &wgpu::Instance, window: NonNull<ndk_sys::ANativeWindow>) -> Result<Target, String> {
    let handle = wgpu::SurfaceTargetUnsafe::RawHandle {
        raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
        raw_window_handle: RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(window.cast())),
    };
    // SAFETY: `Target` holds a reference on the window and drops the
    // surface before releasing it.
    match unsafe { instance.create_surface_unsafe(handle) } {
        Ok(surface) => Ok(Target { surface: ManuallyDrop::new(surface), config: None, window }),
        Err(e) => {
            unsafe { ndk_sys::ANativeWindow_release(window.as_ptr()) };
            Err(format!("create_surface: {e}"))
        }
    }
}

/// A Java exception left pending makes every later JNI call fail; log
/// and clear it.
fn clear_exception(env: &mut JNIEnv) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
}

/// Run `f` on the shell, if one is attached and not already borrowed.
/// The Robot's live `screenshot` verb: draw the current tree offscreen
/// at the surface's physical size and reply with the PNG. The verb runs
/// in the bridge's poll on the main thread; if that poll ever lands while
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
                gpu.format,
                vp.logical,
                vp.physical,
            );
            Some(render_wgpu::capture::encode_png(rgba, vp.physical.0, vp.physical.1).map(|png| (png, vp.physical)))
        }
        // The device is still on its way: answer once it draws.
        _ if shell.awaiting.is_some() || shell.device.is_some() => None,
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
