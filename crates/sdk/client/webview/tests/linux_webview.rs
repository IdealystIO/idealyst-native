//! The Linux (WebKitGTK) `WebView` sends the app's per-origin headers with
//! a URL load.
//!
//! ## The bug this pins
//!
//! An app sets `origin_headers::set(origin, "Authorization", …)` so every
//! load the framework makes for its API carries the token. The Linux leaf
//! navigated with a bare `load_uri`, so the page request reached the server
//! without it, while iOS, macOS, Android and Windows sent it.
//!
//! Checked end to end: a local HTTP server records the request WebKit
//! really sends, and the test asserts the header is on it.
//!
//! Needs the `linux-webkit` feature (the WebKitGTK 6 dev package) and a
//! display (`xvfb-run`). In Docker WebKit's bubblewrap sandbox cannot start;
//! run with `WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1`. Without a display
//! the test prints SKIP and passes: grep the output.
//!
//! ONE GTK `#[test]` in this binary: GTK may only be driven from the thread
//! that ran `gtk::init`, and cargo gives every `#[test]` its own thread.

#![cfg(all(target_os = "linux", feature = "linux-webkit"))]

use std::cell::RefCell;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use backend_linux::{newcore, LinuxBackend};
use gtk4::prelude::*;
use runtime_vocabulary::glue::{self, IntoElement};

/// Serve one request on `listener`: send its head (request line and
/// headers) down `tx`, answer with a small page.
fn serve_one(listener: TcpListener, tx: mpsc::Sender<String>) {
    let Ok((mut stream, _)) = listener.accept() else { return };
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => head.extend_from_slice(&buf[..n]),
        }
    }
    let body = "<html><body>ok</body></html>";
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = tx.send(String::from_utf8_lossy(&head).into_owned());
}

#[test]
fn regression_linux_webview_url_load_sends_origin_headers() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind a local port");
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || serve_one(listener, tx));

    let origin = format!("http://127.0.0.1:{port}");
    origin_headers::set(&origin, "Authorization", "Bearer t3091");

    let window = gtk4::Window::new();
    window.set_default_size(400, 300);
    let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));
    let page = format!("{origin}/page");
    let app = newcore::start(backend.clone(), webview::register, move || {
        glue::view(vec![newcore::SceneElement::from(webview::WebView(webview::WebViewProps {
            url: webview::url(page),
            ..Default::default()
        }))])
        .into_element()
    });
    window.present();

    let ctx = gtk4::glib::MainContext::default();
    let deadline = Instant::now() + Duration::from_secs(60);
    let head = loop {
        if let Ok(head) = rx.try_recv() {
            break head;
        }
        assert!(Instant::now() < deadline, "WebKit never requested {origin}/page");
        ctx.iteration(false);
        std::thread::sleep(Duration::from_millis(5));
    };

    assert!(head.starts_with("GET /page "), "the page itself was requested:\n{head}");
    assert!(
        head.lines().any(|l| l.eq_ignore_ascii_case("authorization: Bearer t3091")),
        "the request carries the origin's Authorization header:\n{head}"
    );

    origin_headers::clear(&origin);
    app.stop();
}
