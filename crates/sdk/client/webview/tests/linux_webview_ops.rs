//! The Linux (WebKitGTK) `WebView`'s imperative ops reach the page.
//!
//! ## The bug this pins
//!
//! The crate picks one `WebViewOps` per target, and that choice had no
//! Linux arm: a handle bound on Linux got `UnsupportedOps`, so
//! `post_message` and `reload` did nothing while the leaf's own WebKit ops
//! sat unused.
//!
//! Checked on a real `webkit6::WebView`: `post_message("ping")` reaches the
//! page's `message` listener, whose reply comes back through `on_message`,
//! and `reload` loads the page again (a second `on_load`).
//!
//! Needs the `linux-webkit` feature (the WebKitGTK 6 dev package) and a
//! display (`xvfb-run`). In Docker WebKit's bubblewrap sandbox cannot start;
//! run with `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1`. Without a display
//! the test prints SKIP and passes: grep the output.
//!
//! ONE GTK `#[test]` in this binary: GTK may only be driven from the thread
//! that ran `gtk::init`, and cargo gives every `#[test]` its own thread.

#![cfg(all(target_os = "linux", feature = "linux-webkit"))]

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use backend_linux::{newcore, LinuxBackend};
use gtk4::prelude::*;
use runtime_shared::Ref;
use runtime_vocabulary::glue::{self, IntoElement};
use webview::{WebViewBind, WebViewHandle};

/// Answers `ping` on the native channel the leaf listens on.
const PAGE: &str = "<html><body><script>\
window.addEventListener('message', function (e) {\
  if (e.data === 'ping') window.webkit.messageHandlers.idealyst.postMessage('pong');\
});\
</script></body></html>";

/// Pump the GTK main loop until `done` holds, or fail naming `what`.
fn pump_until(what: &str, done: impl Fn() -> bool) {
    let ctx = gtk4::glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        ctx.iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn regression_linux_webview_post_message_and_reload_reach_the_page() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }

    let window = gtk4::Window::new();
    window.set_default_size(400, 300);
    let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));

    let loads = Rc::new(Cell::new(0u32));
    let messages = Rc::new(RefCell::new(Vec::<String>::new()));
    let r: Ref<WebViewHandle> = Ref::new();
    let (l, m, bound) = (loads.clone(), messages.clone(), r.clone());
    let app = newcore::start(backend.clone(), webview::register, move || {
        glue::view(vec![newcore::SceneElement::from(
            webview::WebView(webview::WebViewProps {
                url: webview::url(PAGE),
                on_load: Some(Rc::new(move || l.set(l.get() + 1))),
                on_message: Some(Rc::new(move |msg| m.borrow_mut().push(msg))),
                ..Default::default()
            })
            .bind(bound),
        )])
        .into_element()
    });
    window.present();

    pump_until("the first load", || loads.get() >= 1);

    r.with(|h| h.post_message("ping")).expect("the ref is filled at mount");
    pump_until("the page's reply to post_message", || {
        messages.borrow().iter().any(|m| m.contains("pong"))
    });

    r.with(|h| h.reload()).expect("the ref is filled at mount");
    pump_until("the reload's load", || loads.get() >= 2);

    app.stop();
}
