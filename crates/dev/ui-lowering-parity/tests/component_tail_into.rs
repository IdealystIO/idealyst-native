//! LumiTask #80: `#[component]` wraps the body's tail in
//! `IntoElement::into_element(…)`, which left a trailing bare `.into()`
//! with no target type (E0283), while the same body in a plain fn returning
//! `Element` compiled. A bare `.into()` tail is now pinned to `Element`.

use runtime_macros::component;
use runtime_vocabulary::glue::*;
use ui_lowering_parity::mount_scene;

/// Ends in a bare `.into()` on a primitive builder.
#[component]
pub fn TailInto(label: String) -> Element {
    view(vec![text(move || label.get()).into()]).into()
}

/// Ends in a primitive builder with no `.into()`: the generic coercion
/// still applies.
#[component]
pub fn TailBuilder(label: String) -> Element {
    view(vec![text(move || label.get()).into()])
}

#[test]
fn regression_a_component_body_ending_in_into_infers_element() {
    let scene = mount_scene(|| {
        runtime_macros::ui! {
            view {
                TailInto(label = "via into")
                TailBuilder(label = "via builder")
            }
        }
    });
    assert!(scene.contains("via into"), "{scene}");
    assert!(scene.contains("via builder"), "{scene}");
}
