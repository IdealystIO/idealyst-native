//! Linux: reading a selection this process's own GTK owns (#3112).
//!
//! A GTK app's user copies from one of its fields, so GTK owns the
//! selection and serves it from its main loop. A read made on that loop
//! (a paste handler, `text().await` polled there) went through arboard's
//! own display connection and waited for GTK to answer: 24 s under Xvfb,
//! then `None`. The SDK now reads GTK's in-process copy there.
//!
//! Needs an X server (`xvfb-run`, the `idealyst-linux-gtk-test:xtst`
//! image); without a display the test prints SKIP and passes.
//!
//! ONE GTK `#[test]` in this binary: GTK may only be driven from the thread
//! that ran `gtk::init`, and cargo gives every `#[test]` its own thread.

#![cfg(target_os = "linux")]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::gdk;
use gtk4::glib;
use gtk4::prelude::*;

/// Iterate GLib's default context until `done` or `ms` pass.
fn pump_until(mut done: impl FnMut() -> bool, ms: u64) -> bool {
    let ctx = glib::MainContext::default();
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        while ctx.pending() {
            ctx.iteration(false);
        }
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    done()
}

/// Run `f` inside a dispatch of GTK's main loop (as a paste handler runs)
/// and return what it returned.
fn on_gtk_loop<T: 'static>(f: impl FnOnce() -> T + 'static) -> T {
    let out: Rc<RefCell<Option<T>>> = Rc::default();
    let o = out.clone();
    glib::idle_add_local_once(move || *o.borrow_mut() = Some(f()));
    assert!(pump_until(|| out.borrow().is_some(), 60_000), "the idle callback never ran");
    out.take().unwrap()
}

fn now<F: std::future::Future>(f: F) -> F::Output {
    let mut f = std::pin::pin!(f);
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    match f.as_mut().poll(&mut cx) {
        std::task::Poll::Ready(v) => v,
        std::task::Poll::Pending => panic!("the native clipboard read finishes in its first poll"),
    }
}

#[test]
fn regression_gtk_owned_selection_reads_without_waiting() {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("SKIP: no display (run under xvfb-run)");
        return;
    }
    if let Err(e) = gtk4::init() {
        eprintln!("SKIP: gtk init failed ({e})");
        return;
    }
    let display = gdk::Display::default().expect("a display after gtk::init");
    let clipboard = display.clipboard();

    // 1. GTK owns the selection; a read on GTK's loop is GTK's text, at once.
    clipboard.set_text("gtk-owned");
    pump_until(|| clipboard.is_local(), 1000);
    assert!(clipboard.is_local(), "GTK owns the selection after set_text");
    let (text, elapsed) = on_gtk_loop(|| {
        let t0 = Instant::now();
        (clipboard::text_now(), t0.elapsed())
    });
    assert_eq!(text.as_deref(), Some("gtk-owned"), "text_now on GTK's loop");
    assert!(elapsed < Duration::from_secs(2), "no wait on our own selection: {elapsed:?}");

    let (text, has) = on_gtk_loop(|| (now(clipboard::text()), clipboard::has_text()));
    assert_eq!(text, Ok(Some("gtk-owned".to_string())), "text().await on GTK's loop");
    assert!(has, "has_text on GTK's loop");

    // 2. Off GTK's thread, the read goes through arboard; GTK's loop, still
    //    running here, answers it with the same text.
    let reader = std::thread::spawn(clipboard::text_now);
    pump_until(|| reader.is_finished(), 10_000);
    assert_eq!(reader.join().unwrap().as_deref(), Some("gtk-owned"), "a read off GTK's thread");

    // 3. Another client owns the selection: GTK's thread reads it through
    //    arboard, which serves its own selection from a thread of its own.
    match arboard::Clipboard::new().and_then(|mut c| c.set_text("arboard-owned").map(|_| c)) {
        Ok(_owner) => {
            pump_until(|| !clipboard.is_local(), 2000);
            assert!(!clipboard.is_local(), "GTK let go of the selection");
            let text = on_gtk_loop(clipboard::text_now);
            assert_eq!(text.as_deref(), Some("arboard-owned"), "another owner's text on GTK's loop");
        }
        Err(e) => eprintln!("SKIP part 3: no arboard clipboard ({e})"),
    }
}
