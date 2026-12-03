//! A text area's caret and selection on a real `GtkTextView`: UTF-16
//! offsets in and out (a `TextBuffer` counts characters), `insert_text`
//! leaving the caret after the text, the selection listener hearing typed
//! and programmatic moves (`mark-set`), and a caret rect that moves right
//! along a line and down past a line break.
//!
//! One GTK `#[test]` per binary — GTK initialises on one thread only.

#![cfg(target_os = "linux")]

use backend_linux::gtk4;
use gtk4::prelude::*;
use runtime_scene::Host;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_vocabulary::caps::{LifecycleOps, TextInputOps, ViewOps};
use std::cell::RefCell;
use std::rc::Rc;

#[test]
fn text_area_selection_and_caret_rect() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let window = gtk4::Window::new();
    window.set_default_size(400, 300);
    let backend = Rc::new(RefCell::new(backend_linux::LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));
    let a11y = AccessibilityProps::default();
    let mut root = backend.borrow_mut().create_view(&a11y);
    let area = backend.borrow_mut().create_text_area("ab😀cd\nnext", None, true, None, None, Rc::new(|_| {}), None, &a11y);
    let heard: Rc<RefCell<Vec<(usize, usize)>>> = Rc::default();
    let h = heard.clone();
    backend.borrow_mut().set_text_area_selection_listener(&area, Rc::new(move |a, b| h.borrow_mut().push((a, b))));
    backend.borrow_mut().insert(&mut root, area.clone());
    backend.borrow_mut().finish(root.clone());
    window.set_child(Some(root.widget()));
    window.present();

    let ctx = gtk4::glib::MainContext::default();
    let pump = |until: &dyn Fn() -> bool| {
        for _ in 0..10_000 {
            if until() {
                return true;
            }
            ctx.iteration(false);
        }
        until()
    };
    if !pump(&|| area.widget().is_mapped()) {
        eprintln!("SKIP: window never mapped in this environment");
        return;
    }
    let handle = backend.borrow().make_text_area_handle(&area);

    handle.set_selection(2..6);
    assert_eq!(handle.selection(), Some(2..6), "bytes 2..6 are the emoji");
    assert_eq!(heard.borrow().last(), Some(&(2, 4)), "a programmatic move is reported, in UTF-16");

    handle.insert_text("{x}");
    assert_eq!(handle.value(), "ab{x}cd\nnext");
    assert_eq!(handle.selection(), Some(5..5), "the caret lands after the inserted text");
    assert_eq!(heard.borrow().last(), Some(&(5, 5)));

    pump(&|| false);
    handle.set_selection(1..1);
    let a = handle.caret_rect().expect("laid out: measurable");
    handle.set_selection(4..4);
    let b = handle.caret_rect().expect("measurable");
    assert!(b.x > a.x && (b.y - a.y).abs() < 0.5, "same line, further right: {a:?} then {b:?}");
    assert!(a.height > 0.0, "one line tall: {a:?}");
    handle.set_selection(9..9);
    let c = handle.caret_rect().expect("measurable");
    assert!(c.y > a.y, "past the line break, a line lower: {a:?} then {c:?}");
    eprintln!("RAN: text_area_selection_and_caret_rect");
}
