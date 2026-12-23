//! A text input's and a text area's text colour, placeholder colour and
//! font follow every style change, before and after their window is first
//! presented (`LinuxBackend::apply_native_widget_css`).
//!
//! REGRESSION (#3933): the CSS lived under one fixed class per node, and
//! each style change only reloaded that class's provider. GTK keeps a
//! node's cached style while its class set is unchanged, until the window's
//! frame clock runs a full restyle; before the first present there is no
//! frame clock, and the reload is lost even after presenting (the same GTK
//! behaviour as the spinner's tint, #3931, `tests/spinner_retint.rs`). Hosts
//! style nodes before they present, so this is the mount path. The second
//! half checks the same changes in a presented window.
//!
//! Read back from the widgets GTK draws: the entry and the text view's
//! computed CSS `color`, the entry's built-in `placeholder` node and the
//! text area's placeholder overlay label, and the font size of a Pango
//! context made from each widget's current style. `caret-color` is in the same rule as `color` but
//! GTK has no public getter for it, so the text colour stands in for it.
//!
//! One GTK `#[test]` per binary — GTK initialises on one thread only.

#![cfg(target_os = "linux")]

use backend_linux::{gtk4, LinuxNode};
use gtk4::prelude::*;
use runtime_scene::Host;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::{Color, Length, StyleRules, Tokenized};
use runtime_vocabulary::caps::{LifecycleOps, StyleOps, TextInputOps, ViewOps};
use std::cell::RefCell;
use std::rc::Rc;

const RED: [f32; 3] = [1.0, 0.0, 0.0];
const GREEN: [f32; 3] = [0.0, 1.0, 0.0];
const SMALL_PX: f32 = 14.0;
const LARGE_PX: f32 = 30.0;

fn sheet(color: Option<&str>, font_px: f32) -> Rc<StyleRules> {
    Rc::new(StyleRules {
        color: color.map(|c| Tokenized::Literal(Color(c.into()))),
        font_size: Some(Tokenized::Literal(Length::Px(font_px))),
        ..Default::default()
    })
}

fn drain() {
    let ctx = gtk4::glib::MainContext::default();
    for _ in 0..100 {
        ctx.iteration(false);
    }
}

fn find(root: &gtk4::Widget, hit: &dyn Fn(&gtk4::Widget) -> bool) -> Option<gtk4::Widget> {
    if hit(root) {
        return Some(root.clone());
    }
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Some(w) = find(&c, hit) {
            return Some(w);
        }
        child = c.next_sibling();
    }
    None
}

/// What one control paints: text colour, placeholder colour (alpha
/// included) and font size in Pango units.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Paint {
    fg: [f32; 3],
    ph: [f32; 4],
    font: i32,
}

/// The widgets carrying the text and the placeholder for a node: the
/// `GtkEntry` and its `placeholder` node, or the `GtkTextView` inside the
/// text area's scrolled window and its overlay label.
fn parts(node: &LinuxNode) -> (gtk4::Widget, gtk4::Widget) {
    let w = node.widget();
    let text = find(w, &|w| w.is::<gtk4::Entry>() || w.is::<gtk4::TextView>()).expect("a text widget");
    let ph = find(&text, &|w| {
        w.css_name() == "placeholder" || w.has_css_class("idealyst-text-area-placeholder")
    })
    .expect("a placeholder widget");
    (text, ph)
}

fn paint(node: &LinuxNode) -> Paint {
    drain();
    let (text, ph) = parts(node);
    let c = text.color();
    let p = ph.color();
    Paint {
        fg: [c.red(), c.green(), c.blue()],
        ph: [p.red(), p.green(), p.blue(), p.alpha()],
        // A fresh context reads the widget's current CSS font; the cached
        // `pango_context()` can lag it.
        font: text.create_pango_context().font_description().map(|fd| fd.size()).unwrap_or(0),
    }
}

#[test]
fn regression_linux_text_input_kept_its_first_colors() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let window = gtk4::Window::new();
    let backend = Rc::new(RefCell::new(backend_linux::LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));
    let a11y = AccessibilityProps::default();
    let mut root = backend.borrow_mut().create_view(&a11y);
    let input =
        backend.borrow_mut().create_text_input("", Some("hint"), Rc::new(|_| {}), None, None, false, &a11y);
    let area = backend.borrow_mut().create_text_area(
        "",
        Some("hint"),
        true,
        None,
        None,
        Rc::new(|_| {}),
        None,
        &a11y,
    );
    backend.borrow_mut().insert(&mut root, input.clone());
    backend.borrow_mut().insert(&mut root, area.clone());
    backend.borrow_mut().finish(root.clone());
    window.set_child(Some(root.widget()));

    let check = |phase: &str, color: Option<&str>, px: f32, want_fg: Option<[f32; 3]>, base: &[Paint; 2]| {
        let mut got = [base[0]; 2];
        for (i, (name, node)) in [("text_input", &input), ("text_area", &area)].into_iter().enumerate() {
            backend.borrow_mut().apply_style(node, &sheet(color, px));
            let p = paint(node);
            let fg = want_fg.unwrap_or(base[i].fg);
            assert_eq!(p.fg, fg, "{name}, {phase}: text colour");
            assert_eq!([p.ph[0], p.ph[1], p.ph[2]], fg, "{name}, {phase}: placeholder colour");
            assert!(p.ph[3] < 1.0, "{name}, {phase}: the placeholder stays dimmed, alpha {}", p.ph[3]);
            got[i] = p;
        }
        got
    };

    // Not presented yet: the mount path. The baseline is the ambient
    // (no author colour) paint at the small size.
    backend.borrow_mut().apply_style(&input, &sheet(None, SMALL_PX));
    backend.borrow_mut().apply_style(&area, &sheet(None, SMALL_PX));
    let base = [paint(&input), paint(&area)];
    for p in &base {
        assert!(p.fg != RED && p.fg != GREEN, "the ambient colour is neither test colour");
    }
    check("first colour, unpresented", Some("#ff0000"), SMALL_PX, Some(RED), &base);
    check("second colour, unpresented", Some("#00ff00"), SMALL_PX, Some(GREEN), &base);
    let large = check("font change, unpresented", Some("#00ff00"), LARGE_PX, Some(GREEN), &base);
    for (i, name) in ["text_input", "text_area"].into_iter().enumerate() {
        assert!(large[i].font > base[i].font, "{name}: the larger font reaches GTK ({} vs {})", large[i].font, base[i].font);
    }
    check("back to the first, unpresented", Some("#ff0000"), SMALL_PX, Some(RED), &base);
    let cleared = check("cleared, unpresented", None, SMALL_PX, None, &base);
    assert_eq!(cleared, base, "clearing restores the ambient paint and font");
    check("coloured again, unpresented", Some("#00ff00"), SMALL_PX, Some(GREEN), &base);

    // Presented: the last unpresented style holds, and changes keep landing.
    window.present();
    for (name, node) in [("text_input", &input), ("text_area", &area)] {
        assert_eq!(paint(node).fg, GREEN, "{name}: the last colour survives the present");
    }
    check("recolour, presented", Some("#ff0000"), SMALL_PX, Some(RED), &base);
    let large = check("font change, presented", Some("#ff0000"), LARGE_PX, Some(RED), &base);
    for (i, name) in ["text_input", "text_area"].into_iter().enumerate() {
        assert!(large[i].font > base[i].font, "{name}: the larger font reaches GTK, presented");
    }
    check("cleared, presented", None, SMALL_PX, None, &base);
    check("coloured again, presented", Some("#00ff00"), SMALL_PX, Some(GREEN), &base);
}
