//! A spinner's tint follows every change, before and after its window is
//! first presented (`LinuxBackend::set_spinner_tint`).
//!
//! REGRESSION (#3931): the tint lived in one fixed class whose provider was
//! reloaded on each change. GTK keeps a node's cached style while its class
//! set is unchanged, until the window's frame clock runs a full restyle.
//! Before the first present there is no frame clock, and the reload was lost
//! even after presenting, so a spinner whose tint changed during mount kept
//! its first colour and never got the theme's colour back. Hosts style nodes
//! before they present, so this is the mount path, not a test artifact. The
//! second half checks the same changes in a presented window.
//!
//! One GTK `#[test]` per binary — GTK initialises on one thread only.

#![cfg(target_os = "linux")]

use backend_linux::gtk4;
use gtk4::prelude::*;
use runtime_scene::Host;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_shared::{Color, StyleRules, Tokenized};
use runtime_vocabulary::caps::{ActivityIndicatorOps, LifecycleOps, StyleOps, ViewOps};
use std::cell::RefCell;
use std::rc::Rc;

const RED: [f32; 3] = [1.0, 0.0, 0.0];
const GREEN: [f32; 3] = [0.0, 1.0, 0.0];

fn sheet(color: Option<&str>) -> Rc<StyleRules> {
    Rc::new(StyleRules { color: color.map(|c| Tokenized::Literal(Color(c.into()))), ..Default::default() })
}

/// The widget's computed CSS `color`, after the main loop has drained.
fn css(w: &gtk4::Widget) -> [f32; 3] {
    let ctx = gtk4::glib::MainContext::default();
    for _ in 0..100 {
        ctx.iteration(false);
    }
    let c = w.color();
    [c.red(), c.green(), c.blue()]
}

#[test]
fn regression_linux_spinner_kept_its_first_tint() {
    if gtk4::init().is_err() {
        eprintln!("SKIP: no display / GTK init failed");
        return;
    }
    let window = gtk4::Window::new();
    let backend = Rc::new(RefCell::new(backend_linux::LinuxBackend::new(window.clone())));
    backend.borrow_mut().set_self_ref(Rc::downgrade(&backend));
    let a11y = AccessibilityProps::default();
    let mut root = backend.borrow_mut().create_view(&a11y);
    let spinner = backend.borrow_mut().create_activity_indicator(ActivityIndicatorSize::Small, None, &a11y);
    backend.borrow_mut().insert(&mut root, spinner.clone());
    backend.borrow_mut().finish(root.clone());
    window.set_child(Some(root.widget()));
    let tint = |c: Option<&str>| {
        backend.borrow_mut().apply_style(&spinner, &sheet(c));
        css(spinner.widget())
    };

    // Not presented yet: the mount path.
    let default = css(spinner.widget());
    assert!(default != RED && default != GREEN, "the theme's colour is neither test colour");
    assert_eq!(tint(Some("#ff0000")), RED, "first tint, unpresented");
    assert_eq!(tint(Some("#00ff00")), GREEN, "second tint, unpresented");
    assert_eq!(tint(Some("#ff0000")), RED, "back to the first, unpresented");
    assert_eq!(tint(None), default, "cleared, unpresented");
    assert_eq!(tint(Some("#00ff00")), GREEN, "tinted again, unpresented");

    // Presented: the last unpresented tint holds, and changes keep landing.
    window.present();
    assert_eq!(css(spinner.widget()), GREEN, "the last tint survives the present");
    assert_eq!(tint(Some("#ff0000")), RED, "retint, presented");
    assert_eq!(tint(None), default, "cleared, presented");
    assert_eq!(tint(Some("#00ff00")), GREEN, "tinted again, presented");
}
