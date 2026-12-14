//! The WebView SDK on Android: `android.webkit.WebView`, on the native
//! backend and over the GPU shell (`host-android-gpu`).
//!
//! One web view for both ([`attach`]): `io.idealyst.webview.RustWebView`
//! (this crate's `runtime/kotlin`, staged into the APK through
//! `[package.metadata.idealyst.android]`) reports its page events by the
//! id it was made with, and the natives below find the payload's props by
//! that id.
//!
//! * `on_load` / `on_error` — the client's `onPageFinished` and a
//!   main-frame `onReceivedError`.
//! * `on_message` — page → native: [`SHIM_JS`] routes the page's
//!   `window.postMessage` to the `__idealystBridge` JavaScript interface,
//!   the page-side contract of the other leaves. Shown markup carries it
//!   as its first script ([`crate::script::with_shim`]); a URL load gets it
//!   as the page starts (Android has no document-start script without
//!   AndroidX WebKit), so a page that posts from an inline script before
//!   that is missed.
//! * `post_message` (native → page) arrives as a `message` event on
//!   `window`, as on the web leaf.
//! * A URL load carries the app's headers for its origin
//!   (`origin_headers::set`): `loadUrl(url, headers)`, the top-level load
//!   only.
//! * `execute_js` stays the trait-default error: `evaluateJavascript` is
//!   asynchronous.
//!
//! Hosting:
//!
//! * The native backend lays the web view out like any view ([`build`]);
//!   its node is the view's `GlobalRef`.
//! * The GPU shell draws every pixel and cannot draw a page, so the view
//!   goes through `render_api::native_view`: [`install`] registers a
//!   factory, and once the shell has set a parent (a `FrameLayout` above
//!   its `SurfaceView`) the engine builds the view as the payload mounts
//!   and places it after every frame ([`GpuLeaf`]). It sits in an
//!   `io.idealyst.webview.RustNativeClip` at the part of the node its
//!   scrolling ancestors leave visible ([`crate::placement`]); what the
//!   engine painted over the page are holes the clip neither draws nor
//!   takes touches in.
//!
//! Author callbacks run from the view's client, outside the framework's
//! dispatch, so each is followed by the host's flush.

use std::any::{Any, TypeId};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use backend_android::{with_jni_env, AndroidBackend};
use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
use jni::sys::jlong;
use jni::JNIEnv;
use render_api::native_view::{
    native_scale, register_native_view, NativeParent, NativePlacement, NativeRect, NativeView, NativeViewCx,
};

use crate::placement::{self, Layout};
use crate::script::{dispatch_message_script, is_markup, with_shim};
use crate::{native_leaf, WebViewOps, WebViewProps};

pub(crate) static OPS: &dyn WebViewOps = &AndroidWebViewOps;

const WEB_VIEW_CLASS: &str = "io/idealyst/webview/RustWebView";
const CLIP_CLASS: &str = "io/idealyst/webview/RustNativeClip";

/// Routes the page's `window.postMessage` to the bridge (so `on_message`
/// fires), as a string: a non-string message is `JSON.stringify`'d, the
/// payload the other leaves hand over. Idempotent: run at the page's start
/// and again when it finishes.
const SHIM_JS: &str = r#"(function () {
  if (window.__idealyst_pm_shim_installed || !window.__idealystBridge) return;
  window.__idealyst_pm_shim_installed = true;
  var original = window.postMessage;
  window.postMessage = function (msg, targetOrigin, transfer) {
    try {
      window.__idealystBridge.postMessage(typeof msg === 'string' ? msg : JSON.stringify(msg));
    } catch (e) {}
    if (original) { try { return original.apply(window, arguments); } catch (e) {} }
  };
})();"#;

/// One mounted web view's author callbacks and the host's flush.
struct Entry {
    props: Rc<WebViewProps>,
    flush: Rc<dyn Fn()>,
}

runtime_tls::thread_local! {
    static ENTRIES: RefCell<HashMap<i64, Entry>> = RefCell::new(HashMap::new());
    static NEXT_ID: std::cell::Cell<i64> = const { std::cell::Cell::new(1) };
}

/// Make the `RustWebView` for one `WebView` payload with `context`:
/// navigating as `props.url` says (a world effect), its page events routed
/// to the author's callbacks with `flush` after each, all torn down with
/// the mount. The caller hosts the returned view.
fn attach(env: &mut JNIEnv, context: &JObject, props: &Rc<WebViewProps>, flush: Rc<dyn Fn()>) -> GlobalRef {
    let id = NEXT_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    ENTRIES.with(|e| e.borrow_mut().insert(id, Entry { props: props.clone(), flush }));
    let shim = env.new_string(SHIM_JS).expect("webview: the shim as a Java string");
    let view = env
        .new_object(
            WEB_VIEW_CLASS,
            "(Landroid/content/Context;JLjava/lang/String;)V",
            &[JValue::Object(context), JValue::Long(id), JValue::Object(&shim)],
        )
        .expect("webview: construct io.idealyst.webview.RustWebView (is the crate's runtime/kotlin in the APK?)");
    let view = env.new_global_ref(view).expect("webview: global ref to the view");

    let props_for_effect = props.clone();
    let view_for_effect = view.clone();
    runtime_world::effect(move || {
        let source = (props_for_effect.url)();
        show(&view_for_effect, &source);
    });

    let view_for_teardown = view.clone();
    runtime_vocabulary::style_attach::on_teardown(move || {
        ENTRIES.with(|e| e.borrow_mut().remove(&id));
        with_jni_env(|env| {
            let _ = env.call_method(view_for_teardown.as_obj(), "stopLoading", "()V", &[]);
            clear_exception(env);
        });
    });
    view
}

/// Navigate to `source`, or show it as a document when it is markup.
fn show(view: &GlobalRef, source: &str) {
    if source.is_empty() {
        return;
    }
    with_jni_env(|env| {
        let result = if is_markup(source) {
            show_markup(env, view, source)
        } else {
            load_url(env, view, source)
        };
        if result.is_err() {
            clear_exception(env);
        }
    });
}

fn show_markup(env: &mut JNIEnv, view: &GlobalRef, markup: &str) -> jni::errors::Result<()> {
    let html = env.new_string(with_shim(markup, SHIM_JS))?;
    let mime = env.new_string("text/html")?;
    let encoding = env.new_string("utf-8")?;
    let null = JObject::null();
    env.call_method(
        view.as_obj(),
        "loadDataWithBaseURL",
        "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
        &[
            JValue::Object(&null),
            JValue::Object(&html),
            JValue::Object(&mime),
            JValue::Object(&encoding),
            JValue::Object(&null),
        ],
    )?;
    Ok(())
}

/// Load `url`, carrying the app's headers for its origin
/// (`origin_headers::set`, e.g. an API's `Authorization`). WebView sends
/// them with the top-level load only.
fn load_url(env: &mut JNIEnv, view: &GlobalRef, url: &str) -> jni::errors::Result<()> {
    let headers = env.new_object("java/util/HashMap", "()V", &[])?;
    for (name, value) in origin_headers::for_url(url) {
        let (name, value) = (env.new_string(name)?, env.new_string(value)?);
        env.call_method(
            &headers,
            "put",
            "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
            &[JValue::Object(&name), JValue::Object(&value)],
        )?;
    }
    let url = env.new_string(url)?;
    env.call_method(
        view.as_obj(),
        "loadUrl",
        "(Ljava/lang/String;Ljava/util/Map;)V",
        &[JValue::Object(&url), JValue::Object(&headers)],
    )?;
    Ok(())
}

fn clear_exception(env: &mut JNIEnv) {
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }
}

// ---------------------------------------------------------------------------
// The native backend
// ---------------------------------------------------------------------------

/// Build the web view for one `WebView` payload on the native backend,
/// laid out like any view. Author callbacks are committed with the
/// backend's `newcore::schedule_flush`.
pub(crate) fn build(props: &Rc<WebViewProps>, backend: &mut AndroidBackend) -> GlobalRef {
    backend.with_jni(|env, context| {
        let view = attach(env, context.as_obj(), props, Rc::new(backend_android::newcore::schedule_flush));
        backend_android_core::helpers::apply_default_layout_params(env, view.as_obj());
        view
    })
}

// ---------------------------------------------------------------------------
// The GPU shell
// ---------------------------------------------------------------------------

/// Register the native-view factory for `WebView` payloads. Safe to call
/// more than once: a later registration replaces the earlier one.
pub(crate) fn install() {
    register_native_view(TypeId::of::<WebViewProps>(), Rc::new(build_gpu));
}

fn build_gpu(payload: &Rc<dyn Any>, cx: &NativeViewCx) -> Rc<dyn NativeView> {
    let props = payload.clone().downcast::<WebViewProps>().expect("the factory is registered for WebViewProps");
    let NativeParent::Android { view_group } = cx.parent else {
        panic!("webview: an Android host set a {:?} parent", cx.parent);
    };
    let flush = cx.flush.clone();
    let (clip, web_view) = with_jni_env(|env| {
        // SAFETY: the shell keeps the global reference alive while the app
        // is attached, which outlives every node mounted in it.
        let parent = unsafe { JObject::from_raw(view_group.as_ptr().cast()) };
        let context = env
            .call_method(&parent, "getContext", "()Landroid/content/Context;", &[])
            .and_then(|c| c.l())
            .expect("webview: the parent's context");
        let web_view = attach(env, &context, &props, flush);
        let clip = env
            .new_object(CLIP_CLASS, "(Landroid/content/Context;)V", &[JValue::Object(&context)])
            .expect("webview: construct io.idealyst.webview.RustNativeClip");
        env.call_method(&clip, "addView", "(Landroid/view/View;)V", &[JValue::Object(web_view.as_obj())])
            .expect("webview: put the page in its clip");
        env.call_method(&parent, "addView", "(Landroid/view/View;)V", &[JValue::Object(&clip)])
            .expect("webview: put the clip over the surface");
        let clip = env.new_global_ref(clip).expect("webview: global ref to the clip");
        (clip, web_view)
    });
    let leaf = Rc::new(GpuLeaf { clip, web_view, last: RefCell::new(None) });
    native_leaf::built(&props, leaf.clone());
    leaf
}

/// One web view the GPU shell placed over its surface, and its clip.
pub(crate) struct GpuLeaf {
    clip: GlobalRef,
    web_view: GlobalRef,
    /// The layout [`NativeView::place_covered`] last applied (`Some(None)`:
    /// hidden).
    last: RefCell<Option<Option<Layout>>>,
}

impl NativeView for GpuLeaf {
    fn place(&self, at: Option<NativePlacement>) {
        self.place_covered(at, &[]);
    }

    fn place_covered(&self, at: Option<NativePlacement>, covered: &[NativeRect]) {
        let next = placement::layout(at, covered, native_scale());
        if self.last.borrow().as_ref() == Some(&next) {
            return;
        }
        with_jni_env(|env| {
            let result = match &next {
                None => env.call_method(self.clip.as_obj(), "hide", "()V", &[]).map(drop),
                Some(layout) => place(env, &self.clip, layout),
            };
            if result.is_err() {
                clear_exception(env);
            }
        });
        *self.last.borrow_mut() = Some(next);
    }

    fn release(&self) {
        // The page's callbacks and url effect go with the mount (`attach`);
        // this takes the views down and frees the page.
        with_jni_env(|env| {
            let parent = env
                .call_method(self.clip.as_obj(), "getParent", "()Landroid/view/ViewParent;", &[])
                .and_then(|p| p.l());
            if let Ok(parent) = parent {
                if !parent.is_null() {
                    let _ = env.call_method(&parent, "removeView", "(Landroid/view/View;)V", &[JValue::Object(self.clip.as_obj())]);
                }
            }
            let _ = env.call_method(self.clip.as_obj(), "removeAllViews", "()V", &[]);
            let _ = env.call_method(self.web_view.as_obj(), "destroy", "()V", &[]);
            clear_exception(env);
        });
    }
}

/// Hand `layout` to the clip, in whole pixels.
fn place(env: &mut JNIEnv, clip: &GlobalRef, layout: &Layout) -> jni::errors::Result<()> {
    let holes: Vec<f32> = layout
        .holes
        .iter()
        .flat_map(|h| [h.x as f32, h.y as f32, (h.x + h.width) as f32, (h.y + h.height) as f32])
        .collect();
    let array = env.new_float_array(holes.len() as i32)?;
    env.set_float_array_region(&array, 0, &holes)?;
    let px = |v: f64| JValue::Int(v.round() as i32);
    let (c, p) = (layout.clip, layout.page);
    env.call_method(
        clip.as_obj(),
        "place",
        "(IIIIIIII[F)V",
        &[px(c.x), px(c.y), px(c.width), px(c.height), px(p.x), px(p.y), px(p.width), px(p.height), JValue::Object(&array)],
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Ops
// ---------------------------------------------------------------------------

/// The web view behind a handle's node: the native backend's `GlobalRef`,
/// or the GPU shell's [`GpuLeaf`] (see `native_leaf::take_built`).
fn web_view_of(node: &dyn Any) -> Option<&GlobalRef> {
    if let Some(view) = node.downcast_ref::<GlobalRef>() {
        return Some(view);
    }
    node.downcast_ref::<GpuLeaf>().map(|leaf| &leaf.web_view)
}

struct AndroidWebViewOps;

impl WebViewOps for AndroidWebViewOps {
    fn post_message(&self, node: &dyn Any, msg: &str) {
        let Some(view) = web_view_of(node) else { return };
        with_jni_env(|env| {
            let Ok(script) = env.new_string(dispatch_message_script(msg)) else {
                clear_exception(env);
                return;
            };
            let null = JObject::null();
            let _ = env.call_method(
                view.as_obj(),
                "evaluateJavascript",
                "(Ljava/lang/String;Landroid/webkit/ValueCallback;)V",
                &[JValue::Object(&script), JValue::Object(&null)],
            );
            clear_exception(env);
        });
    }

    /// Reload what the view shows: the page at its current URL, or the
    /// markup again (a `loadDataWithBaseURL` page reloads blank).
    fn reload(&self, node: &dyn Any) {
        let Some(view) = web_view_of(node) else { return };
        let markup = with_jni_env(|env| {
            let id = env.call_method(view.as_obj(), "getHandle", "()J", &[]).and_then(|v| v.j());
            clear_exception(env);
            id.ok()
        })
        .and_then(|id| ENTRIES.with(|e| e.borrow().get(&id).map(|entry| (entry.props.url)())))
        .filter(|source| is_markup(source));
        match markup {
            Some(source) => show(view, &source),
            None => with_jni_env(|env| {
                let _ = env.call_method(view.as_obj(), "reload", "()V", &[]);
                clear_exception(env);
            }),
        }
    }
}

// ---------------------------------------------------------------------------
// Natives of io.idealyst.webview.RustWebView
// ---------------------------------------------------------------------------

/// Run the author callback `pick` gives for web view `id`, then the host's
/// flush. Nothing when the view has been torn down.
fn deliver(id: jlong, pick: impl FnOnce(&WebViewProps) -> Option<Box<dyn FnOnce()>>) {
    let entry = ENTRIES.with(|e| e.borrow().get(&id).map(|e| (e.props.clone(), e.flush.clone())));
    let Some((props, flush)) = entry else { return };
    if let Some(cb) = pick(&props) {
        cb();
        flush();
    }
}

/// A panic must not cross into the JVM.
fn trampoline(name: &str, body: impl FnOnce()) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(body)).is_err() {
        eprintln!("webview: panic in {name}; aborting");
        std::process::abort();
    }
}

/// `RustWebView.nativeLoad`: the page finished loading.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_webview_RustWebView_nativeLoad(_env: JNIEnv, _class: JClass, id: jlong) {
    trampoline("nativeLoad", || {
        deliver(id, |p| p.on_load.clone().map(|cb| Box::new(move || cb()) as Box<dyn FnOnce()>))
    });
}

/// `RustWebView.nativeError`: the page failed to load.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_webview_RustWebView_nativeError(_env: JNIEnv, _class: JClass, id: jlong) {
    trampoline("nativeError", || {
        deliver(id, |p| p.on_error.clone().map(|cb| Box::new(move || cb()) as Box<dyn FnOnce()>))
    });
}

/// `RustWebView.nativeMessage`: the page posted `message`.
#[no_mangle]
pub extern "system" fn Java_io_idealyst_webview_RustWebView_nativeMessage(
    mut env: JNIEnv,
    _class: JClass,
    id: jlong,
    message: JString,
) {
    trampoline("nativeMessage", || {
        let Ok(message) = env.get_string(&message).map(String::from) else {
            clear_exception(&mut env);
            return;
        };
        deliver(id, |p| p.on_message.clone().map(|cb| Box::new(move || cb(message)) as Box<dyn FnOnce()>))
    });
}

// Pin the exports so the linker keeps them in the app `cdylib`'s dynamic
// symbol table (the JVM resolves them by `dlsym`).
#[used]
static KEEP_LOAD: extern "system" fn(JNIEnv, JClass, jlong) = Java_io_idealyst_webview_RustWebView_nativeLoad;
#[used]
static KEEP_ERROR: extern "system" fn(JNIEnv, JClass, jlong) = Java_io_idealyst_webview_RustWebView_nativeError;
#[used]
static KEEP_MESSAGE: extern "system" fn(JNIEnv, JClass, jlong, JString) =
    Java_io_idealyst_webview_RustWebView_nativeMessage;
