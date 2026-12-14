//! Windows implementation of the WebView SDK — Microsoft Edge WebView2.
//!
//! A real embedded browser (the Edge/Chromium engine Windows 10/11 ship as the
//! WebView2 runtime), the analogue of the Linux WebKitGTK view and the
//! web `<iframe>`.
//!
//! # Hosting
//!
//! The Windows backend paints the scene itself, so the WebView2 controller
//! is parented to a child window of its own — `IdealystWebViewHost` —
//! which the backend frames like its native controls
//! (`register_external_view`: laid out by the flex tree, moved with
//! `SetWindowPos`). The host window's `WM_SIZE` resizes the controller.
//!
//! Over the GPU host (host-winit), the same host window is a child of the
//! GPU window (`NativeParent::Win32`), built through
//! `render_api::native_view` ([`install`]) and placed after every frame:
//! the host window stands at the part of the node its scrollers leave
//! visible, the controller at the node's whole frame inside it, and what
//! the engine painted over the page (a panel, a menu) is cut out of the
//! host's window region, so the surface shows and takes clicks there.
//! Logical px become physical px by `native_scale` and the window's DPI.
//!
//! # The loader
//!
//! WebView2 starts through Microsoft's loader. Its static form links only
//! with the MSVC toolchain and Windows apps here are built with the GNU one,
//! so it is `WebView2Loader.dll`, which this crate declares as a runtime
//! file (`[package.metadata.idealyst.windows] runtime-files`) and the
//! Windows build copies next to the `.exe`. It is loaded at runtime with
//! `LoadLibraryW`, never imported: an app whose loader is missing still
//! starts, and the webview reports `on_error` (and logs why).
//!
//! # Lifecycle
//!
//! Environment and controller creation are asynchronous (COM completion
//! handlers on this thread, delivered through the message pump). Until the
//! controller is ready the latest URL is held and navigated to when it is.
//! Profile data lives under `%LOCALAPPDATA%\<app id>\WebView2` — the
//! default, beside the `.exe`, is unwritable once the app is installed under
//! Program Files.
//!
//! # Callbacks (parity with the other leaves)
//!
//! * `on_load` / `on_error` — `NavigationCompleted`, by `IsSuccess`.
//! * `on_message` — page → native. WebView2's channel is
//!   `window.chrome.webview.postMessage`; a script injected at document
//!   creation routes the page's `window.postMessage` through it, the same
//!   page-side contract as the Linux shim.
//! * `post_message` (native → page) arrives as a `message` event on
//!   `window`, as on the web leaf.
//! * `execute_js` stays the trait-default error: `ExecuteScript` is
//!   asynchronous, and the synchronous signature would mean blocking the UI
//!   thread (the Linux leaf makes the same call).
//!
//! Author callbacks run from WebView2's events — outside the framework's
//! dispatch sites — so each is followed by `newcore::schedule_flush()` to
//! commit the signal writes it made.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::{Rc, Weak};

use backend_windows::{WindowsBackend, WindowsNode};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2Controller, ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler,
    ICoreWebView2Environment, ICoreWebView2Environment2, ICoreWebView2_2,
};
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    NavigationCompletedEventHandler, WebMessageReceivedEventHandler,
};
use windows::core::{Interface, BOOL, HRESULT, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, RegisterClassW, CS_HREDRAW,
    CS_VREDRAW, WINDOW_EX_STYLE, WM_SIZE, WNDCLASSW, WS_CHILD, WS_CLIPCHILDREN, WS_VISIBLE,
};

use crate::{WebViewOps, WebViewProps};

pub(crate) static OPS: &dyn WebViewOps = &WindowsWebViewOps;

const HOST_CLASS: PCWSTR = windows::core::w!("IdealystWebViewHost");
const LOADER_DLL: &str = "WebView2Loader.dll";

/// Routes the page's `window.postMessage` to WebView2's channel (so
/// `on_message` fires) and replays native → page messages as `message`
/// events on `window` (the web leaf's contract). Installed at document
/// creation, before page scripts run.
const SHIM_JS: &str = r#"
(function () {
  if (window.__idealyst_pm_shim_installed || !window.chrome || !window.chrome.webview) return;
  window.__idealyst_pm_shim_installed = true;
  var original = window.postMessage;
  window.postMessage = function (msg, targetOrigin, transfer) {
    try {
      window.chrome.webview.postMessage(typeof msg === 'string' ? msg : JSON.stringify(msg));
    } catch (e) {}
    if (original) { try { return original.apply(window, arguments); } catch (e) {} }
  };
  window.chrome.webview.addEventListener('message', function (e) {
    window.dispatchEvent(new MessageEvent('message', { data: e.data }));
  });
})();
"#;

/// One mounted webview.
struct Leaf {
    host: HWND,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
    /// The source to show once the controller is ready.
    pending: Option<String>,
    /// Commits what an author callback wrote: the backend's or the GPU
    /// engine's flush.
    flush: fn(),
    /// Where the page stands in the host window, when that is not the
    /// host's whole client area (over the GPU surface, a page cut by its
    /// scroller is offset inside its clip).
    page: Option<RECT>,
}

runtime_tls::thread_local! {
    /// node id → leaf, for the imperative ops.
    static LEAVES: RefCell<HashMap<u64, Rc<RefCell<Leaf>>>> = RefCell::new(HashMap::new());
    /// host window → leaf, for `WM_SIZE`.
    static HOSTS: RefCell<HashMap<isize, Weak<RefCell<Leaf>>>> = RefCell::new(HashMap::new());
}

/// Build the host window + WebView2 for one `WebView` payload.
pub(crate) fn build(props: &Rc<WebViewProps>, backend: &Rc<RefCell<WindowsBackend>>) -> WindowsNode {
    // WebView2 runs on a single-threaded apartment. Already initialized
    // (S_FALSE, or the STA OLE drag-drop set up) is fine.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let parent = backend.borrow().host_hwnd();
    let host = create_host(parent, true);
    let node = backend.borrow_mut().register_external_view(host);
    let id = node.id();
    let leaf = Rc::new(RefCell::new(Leaf {
        host,
        controller: None,
        webview: None,
        pending: None,
        flush: backend_windows::newcore::schedule_flush,
        page: None,
    }));
    LEAVES.with(|m| m.borrow_mut().insert(id, leaf.clone()));
    HOSTS.with(|m| m.borrow_mut().insert(host.0 as isize, Rc::downgrade(&leaf)));

    start(&leaf, props);

    let props_for_effect = props.clone();
    let leaf_for_effect = leaf.clone();
    runtime_world::effect(move || {
        let url = (props_for_effect.url)();
        navigate(&leaf_for_effect, url);
    });

    runtime_vocabulary::style_attach::on_teardown(move || {
        LEAVES.with(|m| m.borrow_mut().remove(&id));
        HOSTS.with(|m| m.borrow_mut().remove(&(host.0 as isize)));
        let controller = leaf.borrow_mut().controller.take();
        if let Some(c) = controller {
            let _ = unsafe { c.Close() };
        }
        let _ = unsafe { DestroyWindow(host) };
    });
    node
}

/// A child window of `parent` to hold one WebView2 controller.
fn create_host(parent: HWND, visible: bool) -> HWND {
    static REGISTER: std::sync::Once = std::sync::Once::new();
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        REGISTER.call_once(|| {
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(host_proc),
                hInstance: instance.into(),
                lpszClassName: HOST_CLASS,
                ..Default::default()
            };
            RegisterClassW(&wc);
        });
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            HOST_CLASS,
            PCWSTR::null(),
            if visible { WS_CHILD | WS_VISIBLE | WS_CLIPCHILDREN } else { WS_CHILD | WS_CLIPCHILDREN },
            0,
            0,
            0,
            0,
            Some(parent),
            None,
            Some(instance.into()),
            None,
        )
        .unwrap_or_default()
    }
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_SIZE {
        if let Some(leaf) = HOSTS.with(|m| m.borrow().get(&(hwnd.0 as isize)).and_then(Weak::upgrade)) {
            fit(&leaf.borrow());
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Size the controller to where its page stands: the host window's
/// client area, unless a placement said otherwise.
fn fit(leaf: &Leaf) {
    let Some(controller) = &leaf.controller else { return };
    let rc = leaf.page.unwrap_or_else(|| {
        let mut rc = RECT::default();
        let _ = unsafe { GetClientRect(leaf.host, &mut rc) };
        rc
    });
    let _ = unsafe { controller.SetBounds(rc) };
}

fn navigate(leaf: &Rc<RefCell<Leaf>>, source: String) {
    let webview = leaf.borrow().webview.clone();
    match webview {
        Some(w) => show(&w, &source),
        None => leaf.borrow_mut().pending = Some(source),
    }
}

/// A string that looks like markup is shown as a document; anything else
/// is navigated to as a URL (the Linux leaf's rule).
fn show(webview: &ICoreWebView2, source: &str) {
    let s = HSTRING::from(source);
    let _ = unsafe {
        if source.trim_start().starts_with('<') {
            webview.NavigateToString(&s)
        } else if navigate_with_origin_headers(webview, source).is_ok() {
            Ok(())
        } else {
            webview.Navigate(&s)
        }
    };
}

/// Navigate to `url` carrying the app's headers for its origin
/// (`origin_headers::set`, e.g. an API's `Authorization`), through
/// `NavigateWithWebResourceRequest`. They ride this top-level load only;
/// the page's own subresource loads don't get them. `Err` when there are
/// none, or the runtime predates `ICoreWebView2_2`: the caller navigates
/// plainly.
fn navigate_with_origin_headers(webview: &ICoreWebView2, url: &str) -> windows::core::Result<()> {
    let headers = origin_headers::for_url(url);
    if headers.is_empty() {
        return Err(windows::core::Error::empty());
    }
    let block: String = headers.iter().map(|(n, v)| format!("{n}: {v}\r\n")).collect();
    unsafe {
        let webview2: ICoreWebView2_2 = webview.cast()?;
        let env: ICoreWebView2Environment2 = webview2.Environment()?.cast()?;
        let request = env.CreateWebResourceRequest(
            &HSTRING::from(url),
            &HSTRING::from("GET"),
            None,
            &HSTRING::from(block),
        )?;
        webview2.NavigateWithWebResourceRequest(&request)
    }
}

/// Run an author callback and commit the signal writes it made.
fn deliver(flush: fn(), f: impl FnOnce()) {
    f();
    flush();
}

fn fail(props: &WebViewProps, flush: fn(), why: &str) {
    eprintln!("[webview] {why}");
    if let Some(cb) = &props.on_error {
        deliver(flush, || cb());
    }
}

/// `CreateCoreWebView2EnvironmentWithOptions`, resolved from the loader DLL
/// beside the executable.
type CreateEnvironment = unsafe extern "system" fn(
    browser_folder: PCWSTR,
    user_data_folder: PCWSTR,
    options: *mut core::ffi::c_void,
    handler: *mut core::ffi::c_void,
) -> HRESULT;

fn loader() -> Result<CreateEnvironment, String> {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .ok_or("cannot locate the executable's folder")?;
    let path = exe_dir.join(LOADER_DLL);
    unsafe {
        let module = LoadLibraryW(&HSTRING::from(path.as_os_str()))
            .map_err(|e| format!("{LOADER_DLL} not loaded from {} ({e}); it ships beside the .exe", exe_dir.display()))?;
        let f = GetProcAddress(module, windows::core::s!("CreateCoreWebView2EnvironmentWithOptions"))
            .ok_or_else(|| format!("{LOADER_DLL} has no CreateCoreWebView2EnvironmentWithOptions"))?;
        Ok(std::mem::transmute::<unsafe extern "system" fn() -> isize, CreateEnvironment>(f))
    }
}

/// `%LOCALAPPDATA%\<app id>\WebView2`, or `None` (WebView2's default).
fn user_data_folder() -> Option<HSTRING> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    let dir = std::path::Path::new(&base).join(backend_windows::app_identity::current()).join("WebView2");
    Some(HSTRING::from(dir.as_os_str()))
}

/// Create the environment, then the controller, then wire the events.
fn start(leaf: &Rc<RefCell<Leaf>>, props: &Rc<WebViewProps>) {
    let flush = leaf.borrow().flush;
    let create = match loader() {
        Ok(f) => f,
        Err(why) => return fail(props, flush, &why),
    };
    let weak = Rc::downgrade(leaf);
    let props_env = props.clone();
    let handler: ICoreWebView2CreateCoreWebView2EnvironmentCompletedHandler =
        CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, environment| {
            let Some(leaf) = weak.upgrade() else { return Ok(()) };
            match (result, environment) {
                (Ok(()), Some(env)) => create_controller(&leaf, env, props_env),
                (Err(e), _) => fail(&props_env, flush, &format!("WebView2 environment: {e}")),
                (Ok(()), None) => fail(&props_env, flush, "WebView2 environment: none returned"),
            }
            Ok(())
        }));
    let folder = user_data_folder();
    let hr = unsafe {
        create(
            PCWSTR::null(),
            folder.as_ref().map(|f| PCWSTR(f.as_ptr())).unwrap_or(PCWSTR::null()),
            std::ptr::null_mut(),
            handler.as_raw(),
        )
    };
    if let Err(e) = hr.ok() {
        // No WebView2 runtime installed is the common cause.
        fail(props, flush, &format!("WebView2 could not start ({e}) — is the WebView2 runtime installed?"));
    }
}

fn create_controller(leaf: &Rc<RefCell<Leaf>>, env: ICoreWebView2Environment, props: Rc<WebViewProps>) {
    let (host, flush) = (leaf.borrow().host, leaf.borrow().flush);
    let weak = Rc::downgrade(leaf);
    let props_ctl = props.clone();
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| {
        let Some(leaf) = weak.upgrade() else {
            if let Some(c) = controller {
                let _ = unsafe { c.Close() };
            }
            return Ok(());
        };
        let controller = match (result, controller) {
            (Ok(()), Some(c)) => c,
            (Err(e), _) => {
                fail(&props_ctl, flush, &format!("WebView2 controller: {e}"));
                return Ok(());
            }
            (Ok(()), None) => {
                fail(&props_ctl, flush, "WebView2 controller: none returned");
                return Ok(());
            }
        };
        let webview = unsafe { controller.CoreWebView2()? };
        wire_events(&webview, &props_ctl, flush)?;
        unsafe {
            webview.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(SHIM_JS), None)?;
            controller.SetIsVisible(true)?;
        }
        let pending = {
            let mut l = leaf.borrow_mut();
            l.controller = Some(controller);
            l.webview = Some(webview.clone());
            l.pending.take()
        };
        fit(&leaf.borrow());
        if let Some(source) = pending {
            show(&webview, &source);
        }
        Ok(())
    }));
    if let Err(e) = unsafe { env.CreateCoreWebView2Controller(host, &handler) } {
        fail(&props, flush, &format!("WebView2 controller: {e}"));
    }
}

fn wire_events(webview: &ICoreWebView2, props: &Rc<WebViewProps>, flush: fn()) -> windows::core::Result<()> {
    let mut token = 0i64;
    let p = props.clone();
    let on_nav = NavigationCompletedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut ok = BOOL(0);
        unsafe { args.IsSuccess(&mut ok)? };
        let cb = if ok.as_bool() { p.on_load.clone() } else { p.on_error.clone() };
        if let Some(cb) = cb {
            deliver(flush, || cb());
        }
        Ok(())
    }));
    unsafe { webview.add_NavigationCompleted(&on_nav, &mut token)? };

    let p = props.clone();
    let on_message = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
        let (Some(args), Some(cb)) = (args, p.on_message.clone()) else { return Ok(()) };
        let text = unsafe {
            let mut raw = PWSTR::null();
            // A string message (the shim always posts one); else its JSON.
            if args.TryGetWebMessageAsString(&mut raw).is_err() {
                args.WebMessageAsJson(&mut raw)?;
            }
            let s = raw.to_string().unwrap_or_default();
            CoTaskMemFree(Some(raw.0 as *const _));
            s
        };
        deliver(flush, || cb(text));
        Ok(())
    }));
    unsafe { webview.add_WebMessageReceived(&on_message, &mut token)? };
    Ok(())
}

// ---------------------------------------------------------------------------
// Over the GPU host's surface (host-winit), through `render_api::native_view`
// ---------------------------------------------------------------------------

/// Register the native-view factory for `WebView` payloads, for a GPU host
/// that set a `NativeParent::Win32` parent. Safe to call more than once.
pub(crate) fn install() {
    render_api::native_view::register_native_view(std::any::TypeId::of::<WebViewProps>(), Rc::new(build_over_surface));
}

/// The same host window and WebView2 as [`build`], as a child of the GPU
/// window, hidden until the engine places it.
fn build_over_surface(
    payload: &Rc<dyn std::any::Any>,
    cx: &render_api::native_view::NativeViewCx,
) -> Rc<dyn render_api::native_view::NativeView> {
    let props = payload.clone().downcast::<WebViewProps>().expect("the factory is registered for WebViewProps");
    crate::native_leaf::set_flush(cx.flush.clone());
    let render_api::native_view::NativeParent::Win32 { hwnd } = cx.parent else {
        panic!("webview: a Windows host set a {:?} parent", cx.parent);
    };
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let parent = HWND(hwnd.as_ptr());
    let host = create_host(parent, false);
    let leaf = Rc::new(RefCell::new(Leaf {
        host,
        controller: None,
        webview: None,
        pending: None,
        flush: crate::native_leaf::flush,
        page: Some(RECT::default()),
    }));
    HOSTS.with(|m| m.borrow_mut().insert(host.0 as isize, Rc::downgrade(&leaf)));
    start(&leaf, &props);
    // Created while the payload mounts (world entered): dies with the node.
    let source = props.clone();
    let for_effect = leaf.clone();
    runtime_world::effect(move || navigate(&for_effect, (source.url)()));
    let gpu = Rc::new(GpuLeaf { parent, leaf, last: RefCell::new(None) });
    crate::native_leaf::built(&props, gpu.clone());
    gpu
}

/// A WebView2 host window placed over the GPU surface each frame.
struct GpuLeaf {
    parent: HWND,
    leaf: Rc<RefCell<Leaf>>,
    /// The layout last applied, in the window's physical px.
    last: RefCell<Option<Option<crate::placement::Layout>>>,
}

impl render_api::native_view::NativeView for GpuLeaf {
    fn place(&self, at: Option<render_api::native_view::NativePlacement>) {
        self.place_covered(at, &[]);
    }

    /// The host window stands at the visible part of the node, the page at
    /// its whole frame inside it; what the engine painted over the page is
    /// cut out of the host's window region, so the surface shows (and
    /// takes the clicks) there.
    fn place_covered(&self, at: Option<render_api::native_view::NativePlacement>, covered: &[render_api::native_view::NativeRect]) {
        use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, SetWindowRgn, HRGN, RGN_OR};
        use windows::Win32::UI::HiDpi::GetDpiForWindow;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowPos, ShowWindow, HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE,
        };
        // Logical px → window points (`native_scale`) → physical px.
        let dpi = unsafe { GetDpiForWindow(self.parent) }.max(96) as f32 / 96.0;
        let (sx, sy) = render_api::native_view::native_scale();
        let layout = crate::placement::layout(at, covered, (sx * dpi, sy * dpi));
        if self.last.borrow().as_ref() == Some(&layout) {
            return;
        }
        *self.last.borrow_mut() = Some(layout.clone());
        let host = self.leaf.borrow().host;
        let Some(layout) = layout else {
            let _ = unsafe { ShowWindow(host, SW_HIDE) };
            return;
        };
        let r = |v: f64| v.round() as i32;
        let c = layout.clip;
        unsafe {
            let _ = SetWindowPos(
                host,
                Some(HWND_TOP),
                r(c.x),
                r(c.y),
                r(c.width),
                r(c.height),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let region = layout.shown.as_ref().map(|pieces| {
                let region = CreateRectRgn(0, 0, 0, 0);
                for p in pieces {
                    let piece = CreateRectRgn(r(p.x), r(p.y), r(p.x + p.width), r(p.y + p.height));
                    CombineRgn(Some(region), Some(region), Some(piece), RGN_OR);
                    let _ = DeleteObject(piece.into());
                }
                region
            });
            // The system owns a region once it is set.
            SetWindowRgn(host, region.unwrap_or(HRGN::default()).into(), true);
        }
        let p = layout.page;
        self.leaf.borrow_mut().page = Some(RECT { left: r(p.x), top: r(p.y), right: r(p.x + p.width), bottom: r(p.y + p.height) });
        fit(&self.leaf.borrow());
    }

    fn release(&self) {
        let (host, controller) = {
            let mut leaf = self.leaf.borrow_mut();
            (leaf.host, leaf.controller.take())
        };
        HOSTS.with(|m| m.borrow_mut().remove(&(host.0 as isize)));
        if let Some(c) = controller {
            let _ = unsafe { c.Close() };
        }
        let _ = unsafe { DestroyWindow(host) };
    }
}

struct WindowsWebViewOps;

impl WindowsWebViewOps {
    /// The web view behind a handle's node: a Win32 backend node, or the
    /// leaf the GPU host placed ([`GpuLeaf`]).
    fn webview(node: &dyn std::any::Any) -> Option<ICoreWebView2> {
        if let Some(gpu) = node.downcast_ref::<GpuLeaf>() {
            return gpu.leaf.borrow().webview.clone();
        }
        let id = node.downcast_ref::<WindowsNode>()?.id();
        LEAVES.with(|m| m.borrow().get(&id).and_then(|l| l.borrow().webview.clone()))
    }
}

impl WebViewOps for WindowsWebViewOps {
    fn post_message(&self, node: &dyn std::any::Any, msg: &str) {
        if let Some(w) = Self::webview(node) {
            let _ = unsafe { w.PostWebMessageAsString(&HSTRING::from(msg)) };
        }
    }

    fn reload(&self, node: &dyn std::any::Any) {
        if let Some(w) = Self::webview(node) {
            let _ = unsafe { w.Reload() };
        }
    }
}

/// The GPU-host leaf on real windows (no WebView2 runtime needed: the host
/// window is placed whether or not the controller ever arrives). Run on
/// Windows with `cargo test -p webview --lib`.
#[cfg(test)]
mod gpu_tests {
    use super::*;
    use render_api::native_view::{NativeParent, NativePlacement, NativeRect, NativeViewCx};
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{GetWindowRgnBox, MapWindowPoints};
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible, WS_OVERLAPPEDWINDOW};

    fn top_level() -> HWND {
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                windows::core::w!("STATIC"),
                PCWSTR::null(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                640,
                480,
                None,
                None,
                None,
                None,
            )
            .expect("a top-level window")
        }
    }

    /// The host window's rectangle in its parent's client coordinates.
    fn in_parent(host: HWND, parent: HWND) -> RECT {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(host, &mut rc);
            let mut pts = [POINT { x: rc.left, y: rc.top }, POINT { x: rc.right, y: rc.bottom }];
            MapWindowPoints(None, Some(parent), &mut pts);
            RECT { left: pts[0].x, top: pts[0].y, right: pts[1].x, bottom: pts[1].y }
        }
    }

    #[test]
    fn the_host_window_follows_its_placement_and_goes_at_release() {
        let parent = top_level();
        render_api::native_view::set_native_scale((1.0, 1.0));
        let props = Rc::new(WebViewProps { url: crate::url("about:blank"), ..Default::default() });
        let payload: Rc<dyn std::any::Any> = props.clone();
        let cx = NativeViewCx {
            parent: NativeParent::Win32 { hwnd: std::ptr::NonNull::new(parent.0).unwrap() },
            flush: Rc::new(|| {}),
        };
        let view = runtime_world::World::new().enter(|| build_over_surface(&payload, &cx));
        let gpu = crate::native_leaf::take_built(&props).expect("the mount gets the leaf");
        let host = gpu.downcast_ref::<GpuLeaf>().unwrap().leaf.borrow().host;
        let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(parent) }.max(96) as f32 / 96.0;
        let px = |v: f32| (v * dpi).round() as i32;

        assert!(!unsafe { IsWindowVisible(host) }.as_bool(), "hidden until placed");
        let at = NativeRect::new(10.0, 20.0, 100.0, 50.0);
        view.place_covered(Some(NativePlacement { frame: at, visible: at }), &[]);
        assert!(unsafe { IsWindowVisible(host) }.as_bool());
        assert_eq!(in_parent(host, parent), RECT { left: px(10.0), top: px(20.0), right: px(110.0), bottom: px(70.0) });

        // A panel over the right half: the window region keeps the left.
        view.place_covered(Some(NativePlacement { frame: at, visible: at }), &[NativeRect::new(60.0, 20.0, 50.0, 50.0)]);
        let mut rgn = RECT::default();
        unsafe { GetWindowRgnBox(host, &mut rgn) };
        assert_eq!(rgn, RECT { left: 0, top: 0, right: px(50.0), bottom: px(50.0) });

        view.place_covered(None, &[]);
        assert!(!unsafe { IsWindowVisible(host) }.as_bool(), "off screen: hidden");

        view.release();
        assert!(!unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(host)) }.as_bool(), "destroyed");
        let _ = unsafe { DestroyWindow(parent) };
    }
}
