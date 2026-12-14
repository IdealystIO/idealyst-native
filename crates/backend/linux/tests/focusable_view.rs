//! A focusable `view` on GTK4 (`src/focus_view.rs`, #3034), driven by REAL
//! X input: XTest clicks and key presses go X → GDK → GTK's capture
//! propagation → the view's controllers and its input method, the path a
//! user's keyboard takes.
//!
//! Checks: a click focuses the view and `on_focus_change` reports it; typed
//! keys run `on_key_down` / `on_key_up` and arrive as `Typed` text through
//! the input method; Enter is a key, never text; a key the view prevents is
//! no text but the app's `on_key` still hears it, once; Tab moves focus on
//! to a keys-only view, whose keys are no one's text; `ViewHandle::focus`
//! and `blur`; Ctrl+V pastes the clipboard as `Paste`, from another owner
//! and from this process's own GTK selection; a dead key's accented
//! letter and an input method's commit outside a key press are `Ime`;
//! turning `focusable` off drops focus.
//!
//! Needs `xvfb-run` and `libXtst.so.6` (the `idealyst-linux-gtk-test:xtst`
//! image); without either the test prints SKIP and passes — grep the
//! output.
//!
//! ONE GTK `#[test]` in this binary: GTK may only be driven from the thread
//! that ran `gtk::init`, and cargo gives every `#[test]` its own thread.

#![cfg(target_os = "linux")]

use std::cell::RefCell;
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};
use std::rc::Rc;
use std::time::{Duration, Instant};

use backend_linux::{gtk4, newcore, LinuxBackend};
use gtk4::prelude::*;
use runtime_shared::primitives::key::{KeyEvent, KeyOutcome, KeyPhase};
use runtime_shared::{TextEvent, TextEventSource, ViewHandle};
use runtime_vocabulary::builders::{text, view};

// `X11/keysymdef.h`.
const XK_A: c_ulong = 0x0061;
const XK_B: c_ulong = 0x0062;
const XK_E: c_ulong = 0x0065;
const XK_K: c_ulong = 0x006b;
const XK_V: c_ulong = 0x0076;
const XK_X: c_ulong = 0x0078;
const XK_RETURN: c_ulong = 0xff0d;
const XK_TAB: c_ulong = 0xff09;
const XK_CONTROL_L: c_ulong = 0xffe3;
const XK_DEAD_ACUTE: c_ulong = 0xfe51;

/// Minimal Xlib + XTest, resolved at runtime (libX11 is already mapped by
/// GDK; libXtst is loaded here).
struct X {
    dpy: *mut c_void,
    warp: unsafe extern "C" fn(*mut c_void, c_ulong, c_ulong, c_int, c_int, c_uint, c_uint, c_int, c_int) -> c_int,
    sync: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    button: unsafe extern "C" fn(*mut c_void, c_uint, c_int, c_ulong) -> c_int,
    key: unsafe extern "C" fn(*mut c_void, c_uint, c_int, c_ulong) -> c_int,
    keysym_to_keycode: unsafe extern "C" fn(*mut c_void, c_ulong) -> u8,
    display_keycodes: unsafe extern "C" fn(*mut c_void, *mut c_int, *mut c_int) -> c_int,
    change_mapping: unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_ulong, c_int) -> c_int,
}

unsafe fn sym<T>(h: *mut c_void, name: &[u8]) -> Option<T> {
    let p = unsafe { libc::dlsym(h, name.as_ptr() as *const c_char) };
    (!p.is_null()).then(|| unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
}

impl X {
    fn open() -> Option<X> {
        unsafe {
            let x11 = libc::dlopen(b"libX11.so.6\0".as_ptr() as *const c_char, libc::RTLD_NOW);
            let xtst = libc::dlopen(b"libXtst.so.6\0".as_ptr() as *const c_char, libc::RTLD_NOW);
            if x11.is_null() || xtst.is_null() {
                return None;
            }
            let open: unsafe extern "C" fn(*const c_char) -> *mut c_void = sym(x11, b"XOpenDisplay\0")?;
            let dpy = open(std::ptr::null());
            if dpy.is_null() {
                return None;
            }
            Some(X {
                dpy,
                warp: sym(x11, b"XWarpPointer\0")?,
                sync: sym(x11, b"XSync\0")?,
                button: sym(xtst, b"XTestFakeButtonEvent\0")?,
                key: sym(xtst, b"XTestFakeKeyEvent\0")?,
                keysym_to_keycode: sym(x11, b"XKeysymToKeycode\0")?,
                display_keycodes: sym(x11, b"XDisplayKeycodes\0")?,
                change_mapping: sym(x11, b"XChangeKeyboardMapping\0")?,
            })
        }
    }
    fn click_at(&self, xid: c_ulong, x: i32, y: i32) {
        unsafe {
            (self.warp)(self.dpy, 0, xid, 0, 0, 0, 0, x, y);
            (self.button)(self.dpy, 1, 1, 0);
            (self.button)(self.dpy, 1, 0, 0);
            (self.sync)(self.dpy, 0);
        }
    }
    /// Give `keysym` a keycode (the highest one) when the keymap has none.
    fn ensure_mapped(&self, keysym: c_ulong) {
        if self.code(keysym) != 0 {
            return;
        }
        unsafe {
            let (mut min, mut max) = (0, 0);
            (self.display_keycodes)(self.dpy, &mut min, &mut max);
            (self.change_mapping)(self.dpy, max, 1, &keysym, 1);
            (self.sync)(self.dpy, 0);
        }
    }
    fn code(&self, keysym: c_ulong) -> c_uint {
        unsafe { (self.keysym_to_keycode)(self.dpy, keysym) as c_uint }
    }
    fn key(&self, keysym: c_ulong, down: bool) {
        unsafe {
            (self.key)(self.dpy, self.code(keysym), down as c_int, 0);
            (self.sync)(self.dpy, 0);
        }
    }
    fn tap(&self, keysym: c_ulong) {
        self.key(keysym, true);
        self.key(keysym, false);
    }
}

fn xid_of(window: &gtk4::Window) -> c_ulong {
    unsafe {
        let get: unsafe extern "C" fn(*mut gtk4::gdk::ffi::GdkSurface) -> c_ulong =
            sym(libc::RTLD_DEFAULT, b"gdk_x11_surface_get_xid\0").expect("gdk_x11_surface_get_xid");
        get(gtk4::glib::translate::ToGlibPtr::to_glib_none(&window.surface().expect("realized")).0)
    }
}

fn pump_until(mut cond: impl FnMut() -> bool, ms: u64) -> bool {
    let ctx = gtk4::glib::MainContext::default();
    let end = Instant::now() + Duration::from_millis(ms);
    loop {
        while ctx.iteration(false) {}
        newcore::flush_sync();
        if cond() {
            return true;
        }
        if Instant::now() > end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn pump(ms: u64) {
    pump_until(|| false, ms);
}

/// The view whose label reads `label`.
fn view_labelled(root: &gtk4::Widget, label: &str) -> Option<gtk4::Widget> {
    if let Some(l) = root.downcast_ref::<gtk4::Label>() {
        if l.text() == label {
            return l.parent();
        }
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Some(f) = view_labelled(&c, label) {
            return Some(f);
        }
        child = c.next_sibling();
    }
    None
}

#[derive(Default)]
struct Seen {
    downs: Vec<String>,
    ups: Vec<String>,
    texts: Vec<(String, TextEventSource)>,
    focus: Vec<bool>,
    keys_only: Vec<String>,
    app_downs: Vec<String>,
}

#[test]
fn regression_gtk_focusable_view_takes_focus_keys_and_text() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let display = gtk4::gdk::Display::default().expect("display");
    if display.type_().name() != "GdkX11Display" {
        eprintln!("SKIP: not an X11 display (XTest needs X11)");
        return;
    }
    let Some(x) = X::open() else {
        eprintln!("SKIP: libXtst.so.6 not available");
        return;
    };

    let window = gtk4::Window::new();
    window.set_default_size(400, 300);
    let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));

    let seen: Rc<RefCell<Seen>> = Rc::default();
    let handle: Rc<RefCell<Option<ViewHandle>>> = Rc::default();
    let focusable: Rc<RefCell<Option<runtime_world::Signal<bool>>>> = Rc::default();
    let app = {
        let (seen, handle, focusable) = (seen.clone(), handle.clone(), focusable.clone());
        newcore::start(backend.clone(), |_r| {}, move || {
            let on = runtime_world::signal(true);
            *focusable.borrow_mut() = Some(on);
            let s = seen.clone();
            runtime_vocabulary::key_input::on_key(move |ev| {
                if ev.phase == KeyPhase::Down {
                    s.borrow_mut().app_downs.push(ev.key.clone());
                }
                KeyOutcome::Default
            });
            let (d, u, t, f, k) = (seen.clone(), seen.clone(), seen.clone(), seen.clone(), seen.clone());
            view()
                .child(
                    view()
                        .focusable(move || on.get())
                        .on_key_down(move |e: &KeyEvent| {
                            d.borrow_mut().downs.push(e.key.clone());
                            if e.key == "x" { KeyOutcome::PreventDefault } else { KeyOutcome::Default }
                        })
                        .on_key_up(move |e: &KeyEvent| {
                            u.borrow_mut().ups.push(e.key.clone());
                            KeyOutcome::Default
                        })
                        .on_text(move |e: &TextEvent| t.borrow_mut().texts.push((e.text.clone(), e.source)))
                        .on_focus_change(move |focused| f.borrow_mut().focus.push(focused))
                        .on_handle(move |h| *handle.borrow_mut() = Some(h))
                        .child(text().child("Term").build())
                        .build(),
                )
                .child(
                    view()
                        .focusable(true)
                        .on_key_down(move |e: &KeyEvent| {
                            k.borrow_mut().keys_only.push(e.key.clone());
                            KeyOutcome::Default
                        })
                        .child(text().child("Keys").build())
                        .build(),
                )
                .build()
        })
    };
    window.present();
    assert!(pump_until(|| window.is_mapped() && window.width() > 0, 3000), "window never mapped");
    pump(150);
    let root = window.child().expect("root attached");
    let term = view_labelled(&root, "Term").expect("the Term view");
    let keys_view = view_labelled(&root, "Keys").expect("the Keys view");
    let xid = xid_of(&window);

    // 1. A click on the view focuses it.
    let (sx, sy) = window.surface_transform();
    let p = term
        .compute_point(&window, &gtk4::graphene::Point::new(4.0, 4.0))
        .expect("Term is in the window");
    x.click_at(xid, (p.x() as f64 + sx) as i32, (p.y() as f64 + sy) as i32);
    assert!(pump_until(|| term.has_focus(), 2000), "a click focuses a focusable view");
    assert!(pump_until(|| seen.borrow().focus == [true], 1000), "on_focus_change(true): {:?}", seen.borrow().focus);

    // 2. Typed keys: on_key_down, on_key_up, and Typed text.
    x.tap(XK_A);
    x.tap(XK_B);
    assert!(pump_until(|| seen.borrow().texts.len() == 2, 2000), "typed text: {:?}", seen.borrow().texts);
    {
        let s = seen.borrow();
        assert_eq!(s.texts, [("a".into(), TextEventSource::Typed), ("b".into(), TextEventSource::Typed)]);
        assert_eq!(s.downs, ["a", "b"]);
        assert_eq!(s.app_downs, ["a", "b"], "the app's on_key hears each key once, after the view");
    }
    assert!(pump_until(|| seen.borrow().ups == ["a", "b"], 1000), "on_key_up: {:?}", seen.borrow().ups);

    // 3. Enter is a key, never text.
    x.tap(XK_RETURN);
    assert!(pump_until(|| seen.borrow().downs.last().map(String::as_str) == Some("Enter"), 1000));
    pump(50);
    assert_eq!(seen.borrow().texts.len(), 2, "Enter typed nothing");

    // 4. A prevented key is no text, and the app still hears it.
    x.tap(XK_X);
    assert!(pump_until(|| seen.borrow().app_downs.last().map(String::as_str) == Some("x"), 1000));
    pump(50);
    assert_eq!(seen.borrow().downs.last().map(String::as_str), Some("x"));
    assert_eq!(seen.borrow().texts.len(), 2, "a prevented key is never text");

    // 5. Ctrl+V pastes the clipboard as Paste. The test owns the selection
    // with a live arboard clipboard: the SDK's `set_text` lets go of it on
    // return, and Xvfb runs no clipboard manager to take it over.
    match arboard::Clipboard::new().and_then(|mut c| c.set_text("pasted").map(|_| c)) {
        Ok(_owner) => {
            pump(100);
            x.key(XK_CONTROL_L, true);
            x.tap(XK_V);
            x.key(XK_CONTROL_L, false);
            assert!(
                pump_until(|| seen.borrow().texts.last().is_some_and(|t| t.1 == TextEventSource::Paste), 3000),
                "Ctrl+V pastes: {:?} (downs {:?})",
                seen.borrow().texts,
                seen.borrow().downs
            );
            assert_eq!(seen.borrow().texts.last().unwrap().0, "pasted");
        }
        Err(e) => eprintln!("SKIP part 5: no clipboard ({e})"),
    }
    // 5b. Regression: text this app's GTK owns (copied from one of its own
    // fields) pastes too, at once. Read through the SDK's own display
    // connection it hung the main loop for 24 s and pasted nothing.
    display.clipboard().set_text("gtk-owned");
    pump(100);
    let t0 = Instant::now();
    x.key(XK_CONTROL_L, true);
    x.tap(XK_V);
    x.key(XK_CONTROL_L, false);
    assert!(
        pump_until(|| seen.borrow().texts.last().is_some_and(|t| t.0 == "gtk-owned"), 3000),
        "Ctrl+V pastes GTK's own selection: {:?}",
        seen.borrow().texts
    );
    assert_eq!(seen.borrow().texts.last().unwrap().1, TextEventSource::Paste);
    assert!(t0.elapsed() < Duration::from_secs(2), "no wait on our own selection: {:?}", t0.elapsed());

    // 6. A dead key's accented letter is Ime (the input method composed it).
    x.ensure_mapped(XK_DEAD_ACUTE);
    pump(200);
    if x.code(XK_DEAD_ACUTE) != 0 {
        let before = seen.borrow().texts.len();
        x.tap(XK_DEAD_ACUTE);
        x.tap(XK_E);
        assert!(pump_until(|| seen.borrow().texts.len() == before + 1, 2000), "dead key: {:?}", seen.borrow().texts);
        assert_eq!(seen.borrow().texts.last().unwrap(), &("é".to_string(), TextEventSource::Ime));
    } else {
        eprintln!("SKIP part 6: dead_acute has no keycode in this keymap");
    }

    // 7. An input method's commit outside a key press is Ime.
    let im = backend_linux::focus_view::im_context_of(&term).expect("a text-taking view has an input method");
    im.emit_by_name::<()>("commit", &[&"日本"]);
    newcore::flush_sync();
    assert_eq!(seen.borrow().texts.last().unwrap(), &("日本".to_string(), TextEventSource::Ime));

    // 8. Tab moves focus on to the keys-only view; its keys are no one's text.
    x.tap(XK_TAB);
    assert!(pump_until(|| keys_view.has_focus(), 2000), "Tab reaches the next focusable view");
    assert!(pump_until(|| seen.borrow().focus.last() == Some(&false), 1000), "on_focus_change(false)");
    let texts = seen.borrow().texts.len();
    x.tap(XK_K);
    assert!(pump_until(|| seen.borrow().keys_only == ["k"], 1000), "keys-only: {:?}", seen.borrow().keys_only);
    pump(50);
    assert_eq!(seen.borrow().texts.len(), texts, "a keys-only view's keys are no one's text");
    assert_eq!(seen.borrow().app_downs.last().map(String::as_str), Some("k"), "the app hears the keys-only view's keys");

    // 9. ViewHandle::focus and blur.
    let h = handle.borrow().clone().expect("on_handle");
    h.focus();
    assert!(pump_until(|| term.has_focus(), 1000), "ViewHandle::focus");
    h.blur();
    assert!(pump_until(|| !term.has_focus(), 1000), "ViewHandle::blur");

    // 10. Turning focusable off while focused drops focus.
    h.focus();
    assert!(pump_until(|| term.has_focus(), 1000));
    focusable.borrow().unwrap().set(false);
    assert!(pump_until(|| !term.has_focus() && !term.is_focusable(), 1000), "focusable = false drops focus");

    app.stop();
}
