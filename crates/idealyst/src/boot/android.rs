//! Android boot: the app in the `ViewGroup` an Activity hands over.
//!
//! Android does not start from `main`. The process belongs to the
//! Activity, and the app arrives as a `cdylib` it loads with
//! `System.loadLibrary`; the Activity then calls static natives on
//! `io.idealyst.runtime.NativeBridge`. [`android_entry!`](crate::android_entry)
//! emits those natives over the functions here. The bridge class lives in
//! the framework's Kotlin runtime under one fixed package, so no export
//! carries the app's package name.
//!
//! `io.idealyst.runtime.IdealystActivity` (same runtime) is the Activity
//! that makes the calls: the launch link before [`attach`], `onNewIntent`
//! links, configuration changes, and [`detach`] from `onDestroy`. Its
//! manifest entry must list `configChanges` (orientation, screen size,
//! `uiMode`, `fontScale`, …): the backend assumes its Activity is never
//! recreated, and hears about those changes through
//! [`notify_config_changed`] instead.
//!
//! The renderer follows the `gpu` feature: Android views
//! (`backend_android::newcore::start`) without it, the GPU renderer
//! (`host_android_gpu::attach`, Android native skin) with it.

use runtime_scene::Element;

use super::SceneExtensions;

#[cfg(feature = "gpu")]
std::thread_local! {
    /// The running GPU app and the Activity it was attached for. The views
    /// backend keeps its own (`backend_android::newcore`).
    static GPU_APP: std::cell::RefCell<Option<(jni::objects::GlobalRef, host_android_gpu::GpuApp)>> =
        const { std::cell::RefCell::new(None) };
}

/// Mount `app` in `root`, the Activity's content `ViewGroup`, after the
/// builtins and `E`'s scene extensions are registered. Re-attaching (a new
/// Activity) replaces the running app.
///
/// A panic is caught and logged to logcat (tag `idealyst`): unwinding
/// across the JNI boundary is undefined behaviour, and a silent panic
/// here is an app that launches to a blank screen with no log line.
pub fn attach<E: SceneExtensions>(
    mut env: jni::JNIEnv<'_>,
    context: jni::objects::JObject<'_>,
    root: jni::objects::JObject<'_>,
    app: fn() -> Element,
) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        mount::<E>(&mut env, &context, &root, app);
        log::info!("idealyst: attach complete");
    }));
    if let Err(payload) = result {
        log::error!("idealyst: attach PANICKED, nothing was mounted: {}", panic_message(&*payload));
    }
}

#[cfg(not(feature = "gpu"))]
fn mount<E: SceneExtensions>(
    env: &mut jni::JNIEnv<'_>,
    context: &jni::objects::JObject<'_>,
    root: &jni::objects::JObject<'_>,
    app: fn() -> Element,
) {
    use std::cell::RefCell;
    use std::rc::Rc;

    let context = env.new_global_ref(context).expect("new_global_ref context");
    let root = env.new_global_ref(root).expect("new_global_ref root");
    let backend = Rc::new(RefCell::new(backend_android::AndroidBackend::new(context, root)));
    // Before the mount: `app()` subscribes animated values synchronously,
    // and the animation drivers reach the backend through this handle.
    backend_android::install_global_self(Rc::downgrade(&backend));
    // The main-Looper scheduler: without it `after_ms` fires its callback
    // at call time (long press and every timer break), and the flush
    // driver has nothing to ride.
    backend_android::install_scheduler();
    // Choreographer-driven `render_loop` callbacks, once per vsync.
    backend_android::install_render_loop();
    backend_android::newcore::start(backend, E::register, app);
}

#[cfg(feature = "gpu")]
fn mount<E: SceneExtensions>(
    env: &mut jni::JNIEnv<'_>,
    context: &jni::objects::JObject<'_>,
    root: &jni::objects::JObject<'_>,
    app: fn() -> Element,
) {
    if let Some((_, running)) = GPU_APP.with(|slot| slot.borrow_mut().take()) {
        running.stop(env);
    }
    let activity = env.new_global_ref(context).expect("new_global_ref context");
    // The skin names the platform, so `runtime_shared::platform()`
    // answers `Android` as it does with views.
    let skin = std::rc::Rc::new(host_android_gpu::NativeSkin::new(runtime_shared::Platform::Android));
    let mounted = host_android_gpu::attach(env, context, root, skin, super::registration::<E, _>(), app);
    GPU_APP.with(|slot| *slot.borrow_mut() = Some((activity, mounted)));
}

/// Stop the app if `activity` is the one it was attached for. Android may
/// create the next Activity before destroying the last, and the old one's
/// late `onDestroy` must not stop the new app.
pub fn detach(env: &mut jni::JNIEnv<'_>, activity: &jni::objects::JObject<'_>) {
    #[cfg(not(feature = "gpu"))]
    backend_android::newcore::detach_activity(env, activity);
    #[cfg(feature = "gpu")]
    {
        let current = GPU_APP.with(|slot| {
            slot.borrow()
                .as_ref()
                .map(|(owner, _)| env.is_same_object(owner.as_obj(), activity).unwrap_or(false))
        });
        if current == Some(true) {
            if let Some((_, running)) = GPU_APP.with(|slot| slot.borrow_mut().take()) {
                running.stop(env);
            }
        }
    }
}

/// The Activity's configuration changed (rotation, a multi-window resize,
/// the dark theme, the font scale). The views backend re-lays out and
/// re-reads the color scheme and text size; the GPU host resizes from its
/// surface's own callback and needs nothing.
pub fn notify_config_changed() {
    #[cfg(not(feature = "gpu"))]
    backend_android::notify_config_changed();
}

/// The link that launched the app (an `ACTION_VIEW` intent's data URI),
/// before [`attach`]: recorded, and the navigators open its screen on
/// their first mount.
pub fn set_launch_url(url: &str) {
    if !url.is_empty() {
        runtime_shared::inbound_link::launch(url);
    }
}

/// A link that arrived while the app runs (`onNewIntent`): routed through
/// the live navigators, then flushed.
pub fn deliver_link(url: &str) {
    if url.is_empty() {
        return;
    }
    #[cfg(not(feature = "gpu"))]
    backend_android::newcore::deliver_inbound_link(url);
    #[cfg(feature = "gpu")]
    {
        runtime_shared::inbound_link::deliver(url);
        render_wgpu::newcore::schedule_flush();
    }
}

/// Read a Java string argument, or `None` for null or invalid.
#[doc(hidden)]
pub fn java_string(env: &mut jni::JNIEnv<'_>, s: &jni::objects::JString<'_>) -> Option<String> {
    if s.is_null() {
        return None;
    }
    env.get_string(s).ok().map(|js| js.into())
}

/// Run a link entry, aborting with a logged message on a panic: a link
/// that half-applied leaves the navigators in a state no later call can
/// trust, and unwinding into the JVM is undefined behaviour.
#[doc(hidden)]
pub fn guard_link(what: &str, f: impl FnOnce()) {
    if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        log::error!("idealyst: {what} PANICKED: {}", panic_message(&*payload));
        std::process::abort();
    }
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&'static str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "<panic payload not a string>".to_string())
}
