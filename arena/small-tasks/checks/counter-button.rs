use arena_small_app::Counter;
mod support;

use runtime_vocabulary::prims::{ButtonPrim, TextPrim};

#[test]
fn increments_live_count_twice() {
    let world = runtime_core::__World::new();
    world.enter(|| {
        let app = runtime_core::ui! { Counter() };
        let text = support::payloads::<TextPrim>(&app);
        let buttons = support::payloads::<ButtonPrim>(&app);
        let press = buttons
            .iter()
            .find(|b| b.label.get() == "Increment")
            .expect("Increment button");
        let count = text
            .iter()
            .find(|text| support::text_value(text) == "0")
            .expect("initial count");
        for expected in ["1", "2"] {
            (press.on_press.fire)();
            world.flush();
            assert_eq!(support::text_value(count), expected);
        }
    });
}
