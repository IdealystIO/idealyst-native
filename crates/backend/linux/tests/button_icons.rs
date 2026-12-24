//! `button`'s `leading_icon` / `trailing_icon` on real GTK (#3982): web's
//! row inside the `GtkButton` — leading icon, label, trailing icon, 1em
//! icons with a 0.4em gap — and a live change swaps the glyph in place.
//!
//! One GTK `#[test]` per binary — GTK initialises on one thread only.

#![cfg(target_os = "linux")]

use backend_linux::{gtk4, LinuxBackend, LinuxNode};
use gtk4::prelude::*;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::icon::{FillRule, IconData};
use runtime_vocabulary::caps::{ButtonOps, InputOps, StyleOps};

const SQUARE: IconData = IconData {
    view_box: (24, 24),
    paths: &["M0 0L24 0L24 24L0 24Z"],
    fill_rule: FillRule::NonZero,
    filled: true,
};
const LINE: IconData = IconData {
    view_box: (24, 24),
    paths: &["M2 2 L22 22"],
    fill_rule: FillRule::NonZero,
    filled: false,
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

fn children(widget: &gtk4::Widget) -> Vec<gtk4::Widget> {
    let mut out = Vec::new();
    let mut child = widget.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        out.push(c);
    }
    out
}

/// The button's row: `(type name, width, x)` of each child, in order.
fn row(node: &LinuxNode) -> Vec<gtk4::Widget> {
    let button: gtk4::Button = node.widget().clone().downcast().expect("a GtkButton");
    children(&button.child().expect("a child"))
}

fn kinds(node: &LinuxNode) -> Vec<String> {
    row(node).iter().map(|w| w.type_().name().to_string()).collect()
}

fn width(node: &LinuxNode) -> i32 {
    node.widget().measure(gtk4::Orientation::Horizontal, -1).1
}

fn label_of(node: &LinuxNode) -> String {
    row(node)
        .into_iter()
        .find_map(|w| w.downcast::<gtk4::Label>().ok())
        .expect("a label")
        .text()
        .to_string()
}

#[test]
fn regression_button_icons_drawn_3982() {
    gtk4::init().expect("a display");
    let window = gtk4::Window::new();
    let mut backend = LinuxBackend::new(window.clone());
    let a11y = AccessibilityProps::default();
    let click = || runtime_shared::IntoAction::into_action(|| {});
    // GTK's own CSS: this backend applies no author `font_size` to a
    // `GtkButton`, its label included, so set the button's font directly.
    let font = gtk4::CssProvider::new();
    font.load_from_data("button { font-size: 20px; }");
    gtk4::style_context_add_provider_for_display(
        &WidgetExt::display(&window),
        &font,
        gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );

    let plain = ButtonOps::create_button(&mut backend, "Save", &click(), None, None, &a11y);
    let both = ButtonOps::create_button(&mut backend, "Save", &click(), Some(&SQUARE), Some(&LINE), &a11y);
    let stack = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    for node in [&plain, &both] {
        stack.append(node.widget());
    }
    window.set_child(Some(&stack));
    window.present();
    settle();

    assert_eq!(kinds(&both), ["IdealystIcon", "GtkLabel", "IdealystIcon"]);
    assert_eq!(label_of(&both), "Save");
    let parts = row(&both);
    let (lead, label, trail) = (&parts[0], &parts[1], &parts[2]);
    assert_eq!((lead.width(), trail.width()), (20, 20), "1em of the button's font");
    let inside = |w: &gtk4::Widget| w.compute_bounds(&parts[0].parent().unwrap()).expect("laid out");
    let gap = inside(label).x() - (inside(lead).x() + inside(lead).width());
    assert!((gap - 8.0).abs() <= 1.0, "a 0.4em gap, got {gap}");
    assert!(width(&both) >= width(&plain) + 50, "the icons take room");

    backend.set_disabled(&both, true);
    settle();
    assert!(!row(&both)[0].is_sensitive(), "the icons are inside the disabled button");

    // A live label keeps the icons, and a live icon swaps in place.
    backend.set_disabled(&both, false);
    ButtonOps::update_button_label(&mut backend, &both, "Done");
    assert_eq!((label_of(&both).as_str(), kinds(&both).len()), ("Done", 3));
    let before = row(&both)[0].clone();
    ButtonOps::update_button_icons(&mut backend, &both, Some(&LINE), None);
    settle();
    assert_eq!(kinds(&both), ["IdealystIcon", "GtkLabel"]);
    assert_eq!(row(&both)[0], before, "swapped in place");
    ButtonOps::update_button_icons(&mut backend, &both, None, None);
    settle();
    let button: gtk4::Button = both.widget().clone().downcast().unwrap();
    assert_eq!(button.label().as_deref(), Some("Done"));
}
