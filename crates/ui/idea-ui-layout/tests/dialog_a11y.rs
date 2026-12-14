//! LumiTask #3114: an open `Dialog` read as a button to assistive tech,
//! with no dialog role, no name and no modal state. The Modal's surface is
//! a pressable (it swallows taps on the card), and a pressable is a button
//! unless it says otherwise; the backdrop's tap target was a second,
//! unnamed one.

use std::rc::Rc;

use host_mock::Harness;
use idea_ui::{install_idea_theme, light_theme};
use idea_ui_layout::Dialog;
use runtime_core::{signal, ui, viewport_size, Role, ViewportSize};
use runtime_vocabulary::robot::Robot;

#[test]
fn regression_an_open_dialog_is_a_named_modal_dialog_not_a_button() {
    host_mock::pump::install_scheduler();
    Robot::new().reset();
    let h = Harness::new();
    let tree = h.world.enter(|| {
        install_idea_theme(light_theme());
        viewport_size().set(ViewportSize::new(1440.0, 800.0));
        let open = signal(true);
        ui! {
            Dialog(
                open = open,
                title = "Edit check-in".to_string(),
                on_close = Rc::new(move || open.set(false)) as Rc<dyn Fn()>,
                body = || ui! { view {} },
            )
        }
    });
    h.flush();
    let _realized = h.mount(tree);
    h.flush();

    // What the backend was told: the surface is a dialog named by the
    // title, and the backdrop's tap target is hidden.
    let a11y = h.shared.a11y.borrow();
    let dialogs: Vec<_> = a11y.values().filter(|(p, _)| p.role == Some(Role::Dialog)).collect();
    assert_eq!(dialogs.len(), 1, "one dialog surface");
    assert_eq!(dialogs[0].0.label.as_deref(), Some("Edit check-in"));
    let unnamed_buttons: Vec<_> =
        a11y.values().filter(|(p, _)| p.role.is_none() && p.label.is_none() && !p.hidden).collect();
    assert!(unnamed_buttons.is_empty(), "no unnamed pressable reads as a button: {unnamed_buttons:?}");
    // And what the web writes for it.
    let attrs = dialogs[0].0.dom_attributes(Some(Role::Button));
    let attr = |name: &str| attrs.iter().find(|(n, _)| *n == name).and_then(|(_, v)| *v);
    assert_eq!(attr("role"), Some("dialog"));
    assert_eq!(attr("aria-modal"), Some("true"));
    assert_eq!(attr("aria-label"), Some("Edit check-in"));
}
