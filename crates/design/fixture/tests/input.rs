//! The generated screen takes input: a `bind` on a controlled kit
//! component writes its state.
//!
//! REGRESSION (design-mcp arena, 2026-12-14): idea-ui's `Field` and
//! `Switch` read `value` and report each edit through `on_change`, whose
//! default does nothing. Generated code passed `value = state` alone, so a
//! bound field ignored typing and a bound switch never flipped; the arena
//! agent wrote a setter slot per control to get around it. The SSR proof
//! (`proof.rs`) only compares rendered text, so it never saw input.

use host_mock::Harness;
use runtime_shared::accessibility::AccessibilityTraits;

fn mount() -> (Harness, impl Sized) {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let realized = h.mount(h.world.enter(|| {
        design_fixture::brand::install();
        runtime_core::ui! { design_fixture::design::settings_screen::SettingsScreen() }
    }));
    h.flush();
    (h, realized)
}

/// Whether the switch labelled `label` reads as on.
fn checked(h: &Harness, label: &str) -> bool {
    let props = h.a11y_by_label(label).unwrap_or_else(|| panic!("no control labelled {label:?}"));
    props.traits.contains(AccessibilityTraits::CHECKED)
}

/// Press the control labelled `label`, as a tap would.
fn press(h: &Harness, label: &str) {
    let node = *h
        .shared
        .a11y
        .borrow()
        .iter()
        .find(|(_, (props, _))| props.label.as_deref() == Some(label))
        .unwrap_or_else(|| panic!("no control labelled {label:?}"))
        .0;
    let on_press = h.shared.press_by_node.borrow()[&node].clone();
    h.world.enter(|| on_press());
    h.flush();
}

#[test]
fn regression_typing_into_a_bound_field_writes_its_state() {
    let (h, _realized) = mount();
    const ERROR: &str = "Enter a display name.";
    assert!(!h.ops().iter().any(|op| op.contains(ERROR)), "the name starts filled in");
    h.clear_ops();
    // The first text input is the display name. Clearing it makes the
    // derived `name_error` (a slot reading `display_name`) show: the edit
    // reached the state.
    let type_name = h.text_input_change(0);
    h.world.enter(|| type_name(String::new()));
    h.flush();
    assert!(h.ops().iter().any(|op| op.contains(ERROR)), "clearing the name shows its error: {:#?}", h.ops());
}

#[test]
fn regression_pressing_a_bound_switch_writes_its_state() {
    let (h, _realized) = mount();
    assert!(checked(&h, "Product updates") && !checked(&h, "Weekly digest"), "the model's initial values");
    press(&h, "Product updates");
    assert!(!checked(&h, "Product updates"), "the switch turned its state off");
}

#[test]
fn a_bound_switchs_own_handler_runs_after_the_write() {
    let (h, _realized) = mount();
    press(&h, "Product updates");
    // `digest_changed` (the model's `on_change` handler) turns product
    // updates back on when the digest goes on; the bind still writes the
    // digest itself.
    press(&h, "Weekly digest");
    assert!(checked(&h, "Weekly digest"), "the bind wrote the digest's state");
    assert!(checked(&h, "Product updates"), "the model's handler ran with the new value");
}
#[test]
fn stack_actions_push_and_return() {
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(|| {
            host_mock::pump::install_scheduler();
            let h = Harness::new();
            let _root = h.mount(h.world.enter(|| {
                design_fixture::brand::install();
                runtime_core::ui! { design_fixture::design::portfolio::Portfolio() }
            }));
            h.flush();
            let active = || {
                h.world.enter(|| {
                    runtime_core::inject::<runtime_vocabulary::prims::StackNav>()
                        .unwrap()
                        .active_route
                        .get()
                })
            };
            assert_eq!(active(), "index");
            h.world.enter(|| h.press_labelled("Open project"));
            h.flush();
            assert_eq!(active(), "project");
            h.world.enter(|| h.press_labelled("Return to projects"));
            h.flush();
            assert_eq!(active(), "index");
        })
        .unwrap()
        .join()
        .unwrap();
}
