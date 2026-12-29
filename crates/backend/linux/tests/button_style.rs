//! A `button`'s style `color` and `font_size` on real GTK (#4074): the label
//! and both icons take them, the button's size follows, and a style without
//! them gives the desktop theme's back.
//!
//! One GTK `#[test]` per binary — GTK initialises on one thread only.

#![cfg(target_os = "linux")]

use std::rc::Rc;

use backend_linux::{gtk4, LinuxBackend, LinuxNode};
use gtk4::prelude::*;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::icon::{FillRule, IconData};
use runtime_shared::{Color, Length, StyleRules};
use runtime_vocabulary::caps::{ButtonOps, StyleOps};

const SQUARE: IconData = IconData {
    view_box: (24, 24),
    paths: &["M0 0L24 0L24 24L0 24Z"],
    fill_rule: FillRule::NonZero,
    filled: true,
};

fn settle() {
    let ctx = gtk4::glib::MainContext::default();
    for _ in 0..20 {
        for _ in 0..200 {
            ctx.iteration(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// `widget` and everything under it.
fn tree(widget: &gtk4::Widget) -> Vec<gtk4::Widget> {
    let mut out = vec![widget.clone()];
    let mut child = widget.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        out.extend(tree(&c));
    }
    out
}

fn label(node: &LinuxNode) -> gtk4::Label {
    tree(node.widget())
        .into_iter()
        .find_map(|w| w.downcast::<gtk4::Label>().ok())
        .expect("a label")
}

fn icons(node: &LinuxNode) -> Vec<gtk4::Widget> {
    tree(node.widget()).into_iter().filter(|w| w.type_().name() == "IdealystIcon").collect()
}

/// The point the label's text is set at, in CSS px.
fn font_px(label: &gtk4::Label) -> i32 {
    let font = label.pango_context().font_description().expect("a font");
    let size = font.size() / gtk4::pango::SCALE;
    if font.is_size_absolute() {
        size
    } else {
        // Points at GTK's 96 dpi.
        size * 96 / 72
    }
}

fn height(node: &LinuxNode) -> i32 {
    node.widget().measure(gtk4::Orientation::Vertical, -1).1
}

#[test]
fn regression_button_style_color_and_font_size_4074() {
    gtk4::init().expect("a display");
    let window = gtk4::Window::new();
    let mut backend = LinuxBackend::new(window.clone());
    let a11y = AccessibilityProps::default();
    let click = || runtime_shared::IntoAction::into_action(|| {});
    let styled = Rc::new(StyleRules {
        color: Some(Color("#ff0000".into()).into()),
        font_size: Some(Length::Px(32.0).into()),
        ..Default::default()
    });
    let red = gtk4::gdk::RGBA::new(1.0, 0.0, 0.0, 1.0);

    let text = ButtonOps::create_button(&mut backend, "Save", &click(), None, None, &a11y);
    let both =
        ButtonOps::create_button(&mut backend, "Save", &click(), Some(&SQUARE), Some(&SQUARE), &a11y);
    let stack = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    for node in [&text, &both] {
        stack.append(node.widget());
    }
    window.set_child(Some(&stack));
    // Styled before the window is presented, as a host does at mount.
    backend.apply_style(&both, &styled);
    window.present();
    settle();
    let native = (label(&text).color(), font_px(&label(&text)), height(&text));
    assert_ne!(native.0, red);

    backend.apply_style(&text, &styled);
    settle();
    for node in [&text, &both] {
        assert_eq!(label(node).color(), red, "the label's colour");
        assert_eq!(font_px(&label(node)), 32, "the label's font size");
    }
    let parts = icons(&both);
    assert_eq!(parts.len(), 2);
    for icon in &parts {
        assert_eq!(icon.color(), red, "an icon's colour");
        assert_eq!((icon.width(), icon.height()), (32, 32), "1em of the styled font");
    }
    assert!(height(&text) > native.2, "the button grew with its font");

    backend.apply_style(&text, &Rc::new(StyleRules::default()));
    settle();
    assert_eq!(
        (label(&text).color(), font_px(&label(&text)), height(&text)),
        native,
        "the theme's are back"
    );
}
