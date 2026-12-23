//! An icon's and a spinner's tint from their OWN style's `color` on real GTK
//! (`runtime_shared::glyph_tint`, `LinuxBackend::set_spinner_tint`).
//!
//! REGRESSION: an icon with no `color` prop followed the PARENT's text colour
//! and skipped its own style's, and a `GtkSpinner` ignored `color` from both
//! its prop and its style, so a sheet could not tint either.
//!
//! Read back from the widgets: the icon's paint colour and the spinner's
//! computed CSS `color`. One GTK `#[test]` per binary — GTK initialises on
//! one thread only.

#![cfg(target_os = "linux")]

use backend_linux::gtk4;
use backend_linux::IdealystIcon;
use gtk4::prelude::*;
use runtime_scene::Host;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_shared::primitives::icon::{FillRule, IconData};
use runtime_shared::{Color, StyleRules, Tokenized};
use runtime_vocabulary::caps::{ActivityIndicatorOps, IconOps, LifecycleOps, StyleOps, ViewOps};
use std::cell::RefCell;
use std::rc::Rc;

const ICON: IconData = IconData { view_box: (24, 24), paths: &["M2 2 L22 22"], fill_rule: FillRule::NonZero, filled: false };

fn sheet(color: Option<&str>) -> Rc<StyleRules> {
    Rc::new(StyleRules { color: color.map(|c| Tokenized::Literal(Color(c.into()))), ..Default::default() })
}

#[test]
fn regression_linux_glyph_ignored_its_own_sheet_color() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let window = gtk4::Window::new();
    let backend = Rc::new(RefCell::new(backend_linux::LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));
    let a11y = AccessibilityProps::default();
    let mut root = backend.borrow_mut().create_view(&a11y);
    backend.borrow_mut().apply_style(&root, &sheet(Some("#0000ff")));
    let icon = backend.borrow_mut().create_icon(&ICON, None, &a11y);
    let spinner = backend.borrow_mut().create_activity_indicator(ActivityIndicatorSize::Small, None, &a11y);
    backend.borrow_mut().insert(&mut root, icon.clone());
    backend.borrow_mut().insert(&mut root, spinner.clone());
    backend.borrow_mut().finish(root.clone());
    window.set_child(Some(root.widget()));

    // The icon: its own sheet beats the parent's ambient blue; without one
    // it follows the parent again.
    let paint = || icon.widget().downcast_ref::<IdealystIcon>().expect("an icon").color();
    backend.borrow_mut().apply_style(&icon, &sheet(None));
    assert_eq!(paint(), [0.0, 0.0, 1.0, 1.0], "no colour of its own: the ambient one");
    backend.borrow_mut().apply_style(&icon, &sheet(Some("#ff0000")));
    assert_eq!(paint(), [1.0, 0.0, 0.0, 1.0], "the sheet's colour tints the icon");
    backend.borrow_mut().apply_style(&icon, &sheet(None));
    assert_eq!(paint(), [0.0, 0.0, 1.0, 1.0], "dropping it restores the ambient colour");
    backend.borrow_mut().update_icon_color(&icon, &Color("#00ff00".into()));
    backend.borrow_mut().apply_style(&icon, &sheet(Some("#ff0000")));
    assert_eq!(paint(), [0.0, 1.0, 0.0, 1.0], "the prop beats the sheet");

    // The spinner: GTK recolours its symbolic icon with CSS `color`.
    let ctx = gtk4::glib::MainContext::default();
    let css = |w: &gtk4::Widget| {
        for _ in 0..100 {
            ctx.iteration(false);
        }
        let c = w.color();
        [c.red(), c.green(), c.blue()]
    };
    let default = css(spinner.widget());
    assert_ne!(default, [1.0, 0.0, 0.0]);
    backend.borrow_mut().apply_style(&spinner, &sheet(Some("#ff0000")));
    assert_eq!(css(spinner.widget()), [1.0, 0.0, 0.0], "the sheet's colour tints the spinner");
    backend.borrow_mut().apply_style(&spinner, &sheet(Some("#00ff00")));
    assert_eq!(css(spinner.widget()), [0.0, 1.0, 0.0], "a new sheet colour repaints it");
    backend.borrow_mut().apply_style(&spinner, &sheet(None));
    assert_eq!(css(spinner.widget()), default, "dropping it restores the theme's colour");
}
