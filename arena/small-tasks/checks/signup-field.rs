use arena_small_app::Signup;
mod support;

use runtime_vocabulary::prims::{ButtonPrim, TextInputPrim};

#[test]
fn display_name_controls_submit() {
    let world = runtime_core::__World::new();
    world.enter(|| {
        let app = runtime_core::ui! { Signup() };
        let inputs = support::payloads::<TextInputPrim>(&app);
        let buttons = support::payloads::<ButtonPrim>(&app);
        assert!(
            inputs
                .iter()
                .any(|input| input.placeholder.get().as_deref() == Some("Email"))
        );
        let name = inputs
            .iter()
            .find(|input| input.placeholder.get().as_deref() == Some("Display name"))
            .unwrap();
        let submit = buttons
            .iter()
            .find(|button| button.label.get() == "Submit")
            .unwrap();
        let disabled = submit.disabled.as_ref().expect("controlled disabled state");
        assert!(disabled.get());
        for (value, expected) in [(" x ", true), (" Å李 ", false), ("  ", true)] {
            (name.on_change)(value.into());
            world.flush();
            assert_eq!(name.value.get(), value);
            assert_eq!(disabled.get(), expected);
        }
    });
}
