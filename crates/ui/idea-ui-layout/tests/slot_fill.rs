//! A `slot name { … }` block fills this kit's `Slot` and `OptionalSlot`
//! builders (spec 3868, T-21).

use idea_ui_layout::{OptionalSlot, Slot};
use runtime_core::{component, ui, Element};

#[component]
fn Shell(body: Slot, #[prop(static)] footer: OptionalSlot) -> Element {
    ui! {
        view() {
            body.build()
            footer.build()
        }
    }
}

#[test]
fn a_fill_builds_the_kits_slot_types() {
    let harness = host_mock::Harness::new();
    let tree = harness.world.enter(|| {
        runtime_core::IntoElement::into_element(ui! {
            Shell() {
                slot body { text { "body" } }
                slot footer { text { "footer" } }
            }
        })
    });
    let realized = harness.mount(tree);
    let nodes = realized.collect_nodes();
    let tree = harness.tree(nodes[0]);
    assert!(tree.contains(r#"text "body""#) && tree.contains(r#"text "footer""#), "{tree}");
}
