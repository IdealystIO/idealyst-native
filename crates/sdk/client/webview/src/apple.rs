//! The WebView SDK on Apple platforms — `WKWebView`, shared by the iOS and
//! macOS leaves.
//!
//! A real embedded browser (WebKit, the engine Safari uses), the analogue of
//! the web `<iframe>`, the Linux WebKitGTK view and the Windows WebView2.
//! Everything here is the same on both platforms: the view, its delegate,
//! the page-side shim, navigation and the ops. What differs is hosting, which
//! each platform's module does: wrapping the view as the backend's node
//! (`ios.rs`), and the backend's flush, which [`attach`] takes as a `fn()`
//! so this module names no backend.
//!
//! WebKit is reached through the Obj-C runtime (`class!` + `msg_send!`)
//! rather than `objc2-web-kit`: that crate's 0.2 line gates `WKWebView`
//! to macOS, and 0.3 needs the objc2 0.6 the Apple backends do not use.
//! The framework is linked here (`#[link]` below) since nothing else in
//! an app pulls it in. The view has no intrinsic size; the author's style
//! sizes it, as on the other native leaves.
//!
//! # Callbacks (parity with the other leaves)
//!
//! * `on_load` / `on_error` — the navigation delegate's
//!   `webView:didFinishNavigation:` and the two failure callbacks
//!   (`didFailNavigation`, `didFailProvisionalNavigation`: the second is a
//!   failure before the page started, such as no network).
//! * `on_message` — page → native. WebKit's channel is
//!   `window.webkit.messageHandlers.<name>.postMessage`; a user script
//!   injected at document start routes the page's `window.postMessage`
//!   through it, the page-side contract of the Linux and Windows shims.
//! * `post_message` (native → page) arrives as a `message` event on
//!   `window`, as on the web leaf.
//! * `execute_js` stays the trait-default error: `evaluateJavaScript:` is
//!   asynchronous, and answering the synchronous signature would mean
//!   blocking the main thread WebKit needs to run the script (the Linux
//!   and Windows leaves make the same call).
//!
//! Author callbacks run from WebKit's delegate calls — outside the
//! framework's dispatch sites — so each is followed by the backend's flush
//! (`newcore::schedule_flush`) to commit the signal writes it made.
//!
//! # Lifetimes
//!
//! `navigationDelegate` is a weak property, so the delegate is kept alive
//! by the mount (moved into its teardown). The user content controller
//! retains its script message handler, so teardown removes the handler
//! by name as well, which also drops the props it holds.

use std::rc::Rc;

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol};
use objc2::{class, declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSObject, NSString};

use crate::script::{dispatch_message_script, is_markup};
use crate::WebViewProps;

#[link(name = "WebKit", kind = "framework")]
extern "C" {}

/// The name the page posts to: `window.webkit.messageHandlers.idealyst`.
const HANDLER_NAME: &str = "idealyst";

/// Routes the page's `window.postMessage` to WebKit's message handler (so
/// `on_message` fires), as a string: a non-string message is
/// `JSON.stringify`'d, the payload the other leaves hand over. Installed at
/// document start, before page scripts run, in the main frame only.
const SHIM_JS: &str = r#"
(function () {
  if (window.__idealyst_pm_shim_installed || !window.webkit || !window.webkit.messageHandlers
      || !window.webkit.messageHandlers.idealyst) return;
  window.__idealyst_pm_shim_installed = true;
  var original = window.postMessage;
  window.postMessage = function (msg, targetOrigin, transfer) {
    try {
      window.webkit.messageHandlers.idealyst.postMessage(typeof msg === 'string' ? msg : JSON.stringify(msg));
    } catch (e) {}
    if (original) { try { return original.apply(window, arguments); } catch (e) {} }
  };
})();
"#;

/// `WKUserScriptInjectionTimeAtDocumentStart`.
const AT_DOCUMENT_START: isize = 0;

pub(crate) struct DelegateIvars {
    props: Rc<WebViewProps>,
    /// The backend's flush, run after each author callback.
    flush: fn(),
}

declare_class!(
    /// The navigation delegate and script message handler of one
    /// `WKWebView`: turns WebKit's callbacks into the author's `on_load`,
    /// `on_error` and `on_message`.
    pub(crate) struct IdealystWebViewDelegate;

    unsafe impl ClassType for IdealystWebViewDelegate {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystWebViewDelegate";
    }

    impl DeclaredClass for IdealystWebViewDelegate {
        type Ivars = DelegateIvars;
    }

    unsafe impl NSObjectProtocol for IdealystWebViewDelegate {}

    unsafe impl IdealystWebViewDelegate {
        #[method(webView:didFinishNavigation:)]
        fn did_finish_navigation(&self, _web_view: *mut AnyObject, _navigation: *mut AnyObject) {
            if let Some(cb) = &self.ivars().props.on_load {
                self.deliver(|| cb());
            }
        }

        #[method(webView:didFailNavigation:withError:)]
        fn did_fail_navigation(&self, _web_view: *mut AnyObject, _navigation: *mut AnyObject, error: *mut AnyObject) {
            self.failed(error);
        }

        #[method(webView:didFailProvisionalNavigation:withError:)]
        fn did_fail_provisional(&self, _web_view: *mut AnyObject, _navigation: *mut AnyObject, error: *mut AnyObject) {
            self.failed(error);
        }

        #[method(userContentController:didReceiveScriptMessage:)]
        fn did_receive_script_message(&self, _controller: *mut AnyObject, message: *mut AnyObject) {
            let Some(cb) = &self.ivars().props.on_message else { return };
            // The shim posts strings only; anything else came from page
            // script calling the handler directly and is not the contract.
            let Some(body) = (unsafe { string_body(message) }) else { return };
            self.deliver(|| cb(body));
        }
    }
);

impl IdealystWebViewDelegate {
    fn new(mtm: MainThreadMarker, props: Rc<WebViewProps>, flush: fn()) -> Retained<Self> {
        let this: Allocated<Self> = mtm.alloc();
        let this = this.set_ivars(DelegateIvars { props, flush });
        unsafe { msg_send_id![super(this), init] }
    }

    fn failed(&self, error: *mut AnyObject) {
        // NSURLErrorCancelled (-999): a navigation superseded by another
        // (a new URL before the last one loaded). Not a failure the page
        // had; the web leaf reports nothing for it either.
        const CANCELLED: isize = -999;
        if !error.is_null() {
            let code: isize = unsafe { msg_send![error, code] };
            if code == CANCELLED {
                return;
            }
        }
        if let Some(cb) = &self.ivars().props.on_error {
            self.deliver(|| cb());
        }
    }

    /// Run an author callback and commit the signal writes it made.
    fn deliver(&self, f: impl FnOnce()) {
        f();
        (self.ivars().flush)();
    }
}

/// A script message's `body`, when it is a string.
///
/// # Safety
/// `message` is a `WKScriptMessage`.
unsafe fn string_body(message: *mut AnyObject) -> Option<String> {
    if message.is_null() {
        return None;
    }
    let body: *mut AnyObject = msg_send![message, body];
    if body.is_null() {
        return None;
    }
    let is_string: bool = msg_send![body, isKindOfClass: NSString::class()];
    if !is_string {
        return None;
    }
    Some((*(body as *const NSString)).to_string())
}

fn wk_web_view_class() -> &'static AnyClass {
    class!(WKWebView)
}

/// Make the `WKWebView` for one `WebView` payload: its delegate and shim
/// installed, navigating as `props.url` says (a world effect), and torn
/// down with the mount. `flush` is the backend's, run after each author
/// callback. The caller hosts the returned view as its backend's node.
pub(crate) fn attach(props: &Rc<WebViewProps>, mtm: MainThreadMarker, flush: fn()) -> Retained<AnyObject> {
    let delegate = IdealystWebViewDelegate::new(mtm, props.clone(), flush);
    let name = NSString::from_str(HANDLER_NAME);

    let web_view: Retained<AnyObject> = unsafe {
        let config: Retained<AnyObject> = msg_send_id![class!(WKWebViewConfiguration), new];
        let controller: Retained<AnyObject> = msg_send_id![class!(WKUserContentController), new];
        let source = NSString::from_str(SHIM_JS);
        let script: Allocated<AnyObject> = msg_send_id![class!(WKUserScript), alloc];
        let script: Retained<AnyObject> = msg_send_id![
            script,
            initWithSource: &*source,
            injectionTime: AT_DOCUMENT_START,
            forMainFrameOnly: true
        ];
        let _: () = msg_send![&controller, addUserScript: &*script];
        let _: () = msg_send![&controller, addScriptMessageHandler: &*delegate, name: &*name];
        let _: () = msg_send![&config, setUserContentController: &*controller];

        let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0));
        let view: Allocated<AnyObject> = msg_send_id![wk_web_view_class(), alloc];
        let view: Retained<AnyObject> = msg_send_id![
            view,
            initWithFrame: frame,
            configuration: &*config
        ];
        let _: () = msg_send![&view, setNavigationDelegate: &*delegate];
        view
    };

    let props_for_effect = props.clone();
    let view_for_effect = web_view.clone();
    runtime_world::effect(move || {
        let source = (props_for_effect.url)();
        show(&view_for_effect, &source);
    });

    let view_for_teardown = web_view.clone();
    runtime_vocabulary::style_attach::on_teardown(move || unsafe {
        let _: () = msg_send![&view_for_teardown, stopLoading];
        let nil: *mut AnyObject = std::ptr::null_mut();
        let _: () = msg_send![&view_for_teardown, setNavigationDelegate: nil];
        let config: *mut AnyObject = msg_send![&view_for_teardown, configuration];
        let controller: *mut AnyObject = msg_send![config, userContentController];
        let _: () = msg_send![controller, removeScriptMessageHandlerForName: &*name];
        // The delegate was kept alive for exactly this long.
        drop(delegate);
    });

    web_view
}

/// Navigate to `source`, or show it as a document when it is markup.
fn show(view: &AnyObject, source: &str) {
    if source.is_empty() {
        return;
    }
    unsafe {
        if is_markup(source) {
            let html = NSString::from_str(source);
            let nil: *mut AnyObject = std::ptr::null_mut();
            let _: *mut AnyObject = msg_send![view, loadHTMLString: &*html, baseURL: nil];
            return;
        }
        let request = url_request(source);
        if request.is_null() {
            eprintln!("[webview] not a URL: {source}");
            return;
        }
        let _: *mut AnyObject = msg_send![view, loadRequest: request];
    }
}

/// The (autoreleased) `NSMutableURLRequest` a URL load sends, carrying the
/// app's headers for `url`'s origin (`origin_headers::set`, e.g. an API's
/// `Authorization`). They ride the top-level load only: WebKit has no hook
/// to add headers to the page's own subresource loads or later navigations.
/// Null when `NSURL` can't parse `url`.
fn url_request(url: &str) -> *mut AnyObject {
    unsafe {
        let ns_url: *mut AnyObject = msg_send![class!(NSURL), URLWithString: &*NSString::from_str(url)];
        if ns_url.is_null() {
            return std::ptr::null_mut();
        }
        let request: *mut AnyObject = msg_send![class!(NSMutableURLRequest), requestWithURL: ns_url];
        for (name, value) in origin_headers::for_url(url) {
            let _: () = msg_send![
                request,
                setValue: &*NSString::from_str(&value),
                forHTTPHeaderField: &*NSString::from_str(&name)
            ];
        }
        request
    }
}

/// `CGColorRef`, encoded as `^{CGColor=}`: `setBackgroundColor:` declares
/// that, and objc2's debug encoding check aborts on a plain `^v`.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(crate) struct CGColorRef(*const std::ffi::c_void);

unsafe impl objc2::encode::Encode for CGColorRef {
    const ENCODING: objc2::encode::Encoding =
        objc2::encode::Encoding::Pointer(&objc2::encode::Encoding::Struct("CGColor", &[]));
}

/// A layer mask over `bounds` that shows its receiver at `pieces` only. A
/// mask shows its receiver where the mask's own content and sublayers are
/// opaque, so it is a clear layer holding one `opaque` sublayer per piece.
/// The GPU hosts mask a web view's clip view with it, cutting out what the
/// engine painted over the page.
pub(crate) fn mask_layer(bounds: CGRect, pieces: &[CGRect], opaque: CGColorRef) -> Retained<AnyObject> {
    unsafe {
        let mask: Retained<AnyObject> = msg_send_id![class!(CALayer), layer];
        let _: () = msg_send![&mask, setFrame: bounds];
        for piece in pieces {
            let sub: Retained<AnyObject> = msg_send_id![class!(CALayer), layer];
            let _: () = msg_send![&sub, setFrame: *piece];
            let _: () = msg_send![&sub, setBackgroundColor: opaque];
            let _: () = msg_send![&mask, addSublayer: &*sub];
        }
        mask
    }
}

/// `object` is a `WKWebView` (the platform's node holds one when it is a
/// mounted `WebView`).
pub(crate) fn is_web_view(object: &AnyObject) -> bool {
    unsafe { msg_send![object, isKindOfClass: wk_web_view_class()] }
}

/// Deliver `msg` to the page as a `message` event on `window`.
pub(crate) fn post_message(web_view: &AnyObject, msg: &str) {
    let script = NSString::from_str(&dispatch_message_script(msg));
    let nil: *mut AnyObject = std::ptr::null_mut();
    let _: () = unsafe { msg_send![web_view, evaluateJavaScript: &*script, completionHandler: nil] };
}

/// Reload what the view shows: the page at its current URL, or the markup
/// again. Not `-[WKWebView reload]` for markup: a `loadHTMLString:` page
/// with no base URL is `about:blank` to WebKit, so its reload is a blank
/// page (it still reports a finished navigation).
pub(crate) fn reload(web_view: &AnyObject) {
    if let Some(source) = shown_markup(web_view) {
        show(web_view, &source);
        return;
    }
    let _: *mut AnyObject = unsafe { msg_send![web_view, reload] };
}

/// The markup `web_view` shows, read from its payload's `url`; `None`
/// when it shows a URL (or is not one of ours).
fn shown_markup(web_view: &AnyObject) -> Option<String> {
    let delegate: *mut AnyObject = unsafe { msg_send![web_view, navigationDelegate] };
    if delegate.is_null() {
        return None;
    }
    let ours: bool = unsafe { msg_send![delegate, isKindOfClass: IdealystWebViewDelegate::class()] };
    if !ours {
        return None;
    }
    // SAFETY: checked above that the object is an `IdealystWebViewDelegate`,
    // and the web view holds it (weakly; the mount keeps it alive until
    // teardown clears the delegate).
    let delegate = unsafe { &*(delegate as *const IdealystWebViewDelegate) };
    let source = (delegate.ivars().props.url)();
    is_markup(&source).then_some(source)
}

#[cfg(test)]
mod origin_header_tests {
    use objc2::msg_send_id;
    use objc2::rc::Retained;
    use objc2_foundation::NSString;

    /// #3048: a webview's URL load carries the app's headers for the URL's
    /// origin (an API's `Authorization`), and only its own.
    #[test]
    fn url_request_carries_the_origins_headers() {
        let header = |req: *mut objc2::runtime::AnyObject| -> Option<String> {
            let v: Option<Retained<NSString>> = unsafe {
                msg_send_id![&*req, valueForHTTPHeaderField: &*NSString::from_str("Authorization")]
            };
            v.map(|s| s.to_string())
        };
        origin_headers::set("https://wk-view.test", "Authorization", "Bearer t");
        let mine = super::url_request("https://wk-view.test/page");
        let other = super::url_request("https://elsewhere.test/page");
        origin_headers::clear("https://wk-view.test");
        assert_eq!(header(mine).as_deref(), Some("Bearer t"));
        assert_eq!(header(other), None);
        assert!(super::url_request("http://bad host/").is_null());
    }
}
