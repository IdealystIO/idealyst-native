//! A `WebView` on the macOS AppKit backend is a real `WKWebView` laid out
//! by the flex tree, with the same callbacks and ops as the other leaves
//! (idealyst #3127: it used to mount the "not supported" placeholder).
//!
//! The app mounts in a host view that is never put in a window, so nothing
//! shows on screen; WebKit loads and runs the page all the same.
//!
//! `harness = false`: AppKit views are main-thread only, and WebKit's
//! callbacks arrive on the main run loop, which this binary's `main` turns.
//!
//! ```sh
//! cargo test -p webview --test macos_webview
//! ```

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    imp::run();
}

#[cfg(target_os = "macos")]
mod imp {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use backend_macos::MacosBackend;
    use objc2::rc::Retained;
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, msg_send_id};
    use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker};
    use runtime_shared::{Length, Ref, StyleRules, Tokenized};
    use runtime_vocabulary::builders::view;
    use runtime_vocabulary::glue::IntoElement;
    use webview::prelude::*;

    #[allow(non_upper_case_globals)]
    extern "C" {
        static kCFRunLoopDefaultMode: *const std::ffi::c_void;
        fn CFRunLoopRunInMode(mode: *const std::ffi::c_void, seconds: f64, return_after: u8) -> i32;
    }

    fn pump_until(mut done: impl FnMut() -> bool, secs: f64) -> bool {
        let end = Instant::now() + Duration::from_secs_f64(secs);
        while Instant::now() < end {
            if done() {
                return true;
            }
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, 1) };
        }
        done()
    }

    /// Posts `hello` as it loads, and answers `ping` with `pong`.
    const PAGE: &str = "<!doctype html><script>\
        window.addEventListener('message', function (e) { if (e.data === 'ping') window.postMessage('pong'); });\
        window.postMessage('hello');\
        </script>";

    /// Every `WKWebView` under `view`, with its frame.
    fn web_views(view: &AnyObject, out: &mut Vec<CGRect>) {
        unsafe {
            let is_web: bool = msg_send![view, isKindOfClass: class!(WKWebView)];
            if is_web {
                out.push(msg_send![view, frame]);
                return;
            }
            let subs: *mut AnyObject = msg_send![view, subviews];
            let n: usize = msg_send![subs, count];
            for i in 0..n {
                let sub: *mut AnyObject = msg_send![subs, objectAtIndex: i];
                web_views(&*sub, out);
            }
        }
    }

    fn px(v: f32) -> Option<Tokenized<Length>> {
        Some(Tokenized::Literal(Length::Px(v)))
    }

    pub fn run() {
        // SAFETY: `harness = false` — `main` IS the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        backend_macos::install_scheduler();
        let mut backend = MacosBackend::new(mtm);
        let host = backend.create_host_root().expect("host root");
        let rect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size: CGSize { width: 400.0, height: 300.0 } };
        let _: () = unsafe { msg_send![&host, setFrame: rect] };
        let host_view: Retained<AnyObject> = unsafe { Retained::cast(host.clone()) };
        backend.set_host_root(host);
        let backend = Rc::new(RefCell::new(backend));
        backend_macos::install_global_self(Rc::downgrade(&backend));

        let loads = Rc::new(RefCell::new(0usize));
        let messages = Rc::new(RefCell::new(Vec::<String>::new()));
        let handle: Ref<WebViewHandle> = Ref::new();
        let (l, m, h) = (loads.clone(), messages.clone(), handle.clone());
        let _app = backend_macos::newcore::start(backend, webview::register, move || {
            let web = WebView(WebViewProps {
                url: webview::url(PAGE),
                on_load: Some(Rc::new(move || *l.borrow_mut() += 1)),
                on_message: Some(Rc::new(move |msg| m.borrow_mut().push(msg))),
                ..Default::default()
            })
            .with_style(StyleRules { width: px(300.0), height: px(200.0), ..Default::default() })
            .bind(h);
            view().child(web.into_element()).build()
        });

        // The node is a WKWebView, sized by the author's style.
        let mut found = Vec::new();
        web_views(&host_view, &mut found);
        assert_eq!(found.len(), 1, "one WKWebView under the host, not the placeholder");
        assert_eq!((found[0].size.width, found[0].size.height), (300.0, 200.0), "laid out by the flex tree");
        println!("test appkit_webview_is_a_laid_out_wkwebview ... ok");

        // on_load, and the page's own postMessage through the shim.
        assert!(pump_until(|| *loads.borrow() >= 1, 20.0), "on_load never fired");
        assert!(pump_until(|| messages.borrow().iter().any(|m| m == "hello"), 10.0), "on_message: {:?}", messages.borrow());
        println!("test appkit_webview_loads_and_hears_the_page ... ok");

        // post_message arrives as a `message` event; the page answers.
        handle.with(|h| h.post_message("ping"));
        assert!(pump_until(|| messages.borrow().iter().any(|m| m == "pong"), 10.0), "post_message: {:?}", messages.borrow());
        println!("test appkit_webview_post_message_reaches_the_page ... ok");

        // reload shows the markup again (a second load and hello).
        let hellos = || messages.borrow().iter().filter(|m| *m == "hello").count();
        handle.with(|h| h.reload());
        assert!(pump_until(|| *loads.borrow() >= 2 && hellos() >= 2, 20.0), "reload: {} loads", loads.borrow());
        println!("test appkit_webview_reload_shows_the_markup_again ... ok");
    }
}
