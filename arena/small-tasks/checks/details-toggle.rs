use arena_small_app::CopyPanel;
mod support;

use runtime_vocabulary::prims::{ButtonPrim, TextPrim};

#[test]
fn toggles_instruction_twice() {
    let world = runtime_core::__World::new();
    world.enter(|| {
        let app = runtime_core::ui! { CopyPanel() };
        let text = support::payloads::<TextPrim>(&app);
        let buttons = support::payloads::<ButtonPrim>(&app);
        assert!(buttons.iter().any(|button| button.label.get() == "Copy"));
        let toggle = buttons
            .iter()
            .find(|button| button.label.get() == "Toggle details")
            .unwrap();
        let details = text
            .iter()
            .find(|text| support::text_value(text).is_empty())
            .unwrap();
        (toggle.on_press.fire)();
        world.flush();
        assert_eq!(
            support::text_value(details),
            "Run this command in your terminal."
        );
        (toggle.on_press.fire)();
        world.flush();
        assert_eq!(support::text_value(details), "");
    });
}
