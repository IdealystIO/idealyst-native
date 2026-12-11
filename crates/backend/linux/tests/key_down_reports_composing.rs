//! `on_key_down` reports `KeyEvent::composing` while an input method's
//! preedit is open, on a `text_area` (`GtkTextView`) and a `text_input`
//! (`GtkEntry`, whose text widget is its `GtkText` delegate).
//!
//! ## The bug this pins
//!
//! An Enter-to-send handler sent the message when Enter confirmed a
//! Japanese or Chinese conversion: the key event didn't say a composition
//! was open. The backend now follows the widget's `preedit-changed`.
//!
//! No IM module runs in a test, so the preedit is driven by emitting the
//! widget's own `preedit-changed` (what its IM context does), and Enter by
//! emitting the capture controller's `key-pressed`, as `key_down_sees_enter`
//! does.
//!
//! One `#[test]`: GTK must be driven from the thread that ran `gtk::init`.

#![cfg(target_os = "linux")]

use std::cell::RefCell;
use std::rc::Rc;

use backend_linux::{gtk4, newcore, LinuxBackend};
use gtk4::glib::translate::IntoGlib;
use gtk4::prelude::*;
use runtime_shared::primitives::key::{KeyEvent, KeyOutcome};
use runtime_vocabulary::builders::{text_area, text_input, view};

fn find<T: IsA<gtk4::Widget>>(root: &gtk4::Widget) -> Option<T> {
    if let Ok(w) = root.clone().downcast::<T>() {
        return Some(w);
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Some(f) = find::<T>(&c) {
            return Some(f);
        }
        child = c.next_sibling();
    }
    None
}

fn capture_key_controller(w: &impl IsA<gtk4::Widget>) -> gtk4::EventControllerKey {
    w.observe_controllers()
        .into_iter()
        .filter_map(|c| c.ok()?.downcast::<gtk4::EventControllerKey>().ok())
        .find(|k| k.propagation_phase() == gtk4::PropagationPhase::Capture)
        .expect("the on_key_down controller")
}

fn press_enter(c: &gtk4::EventControllerKey) {
    let _: bool =
        c.emit_by_name("key-pressed", &[&gtk4::gdk::Key::Return.into_glib(), &0u32, &gtk4::gdk::ModifierType::empty()]);
}

#[test]
fn regression_enter_confirming_a_composition_reports_composing() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let window = gtk4::Window::new();
    let backend = Rc::new(RefCell::new(LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));

    let seen: Rc<RefCell<Vec<(&'static str, bool)>>> = Rc::default();
    let s = seen.clone();
    let app = newcore::start(backend.clone(), |_r| {}, move || {
        let (a, b) = (s.clone(), s.clone());
        view()
            .child(
                text_input()
                    .on_key_down(move |e: &KeyEvent| {
                        a.borrow_mut().push(("input", e.composing));
                        KeyOutcome::Default
                    })
                    .build(),
            )
            .child(
                text_area()
                    .on_key_down(move |e: &KeyEvent| {
                        b.borrow_mut().push(("area", e.composing));
                        KeyOutcome::Default
                    })
                    .build(),
            )
            .build()
    });
    let ctx = gtk4::glib::MainContext::default();
    for _ in 0..2_000 {
        ctx.iteration(false);
    }
    let root = window.child().expect("root attached");

    let text_view: gtk4::TextView = find(&root).expect("text_area wraps a GtkTextView");
    let keys = capture_key_controller(&text_view);
    text_view.emit_by_name::<()>("preedit-changed", &[&"か"]);
    press_enter(&keys);
    text_view.emit_by_name::<()>("preedit-changed", &[&""]);
    press_enter(&keys);

    let entry: gtk4::Entry = find(&root).expect("text_input is a GtkEntry");
    let text = entry.delegate().and_then(|d| d.downcast::<gtk4::Text>().ok()).expect("the entry's GtkText");
    let keys = capture_key_controller(&entry);
    text.emit_by_name::<()>("preedit-changed", &[&"か"]);
    press_enter(&keys);
    text.emit_by_name::<()>("preedit-changed", &[&""]);
    press_enter(&keys);

    assert_eq!(*seen.borrow(), [("area", true), ("area", false), ("input", true), ("input", false)]);
    app.stop();
}
