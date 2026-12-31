use std::sync::Arc;

use idea_ui::{variant, Button, Stack, StackAxis};
use idealyst::{component, signal, ui, Element};
use storage::{platform_storage, Storage};

fn store() -> Arc<dyn Storage> {
    platform_storage("docs")
}

/// A count that is still there after a restart.
#[component]
pub fn SavedCount() -> Element {
    let saved = store().get_now("count").ok().flatten();
    let count = signal::<u32>(saved.and_then(|text| text.parse().ok()).unwrap_or(0));

    ui! {
        Stack {
            text { "Pressed {count} times" }
            Stack(axis = StackAxis::Row) {
                Button(label = "Add one", on_click = move || {
                    let next = count.get() + 1;
                    count.set(next);
                    let _ = store().set_now("count", &next.to_string());
                })
                Button(label = "Forget", variant = variant::Outlined, on_click = move || {
                    count.set(0);
                    let _ = store().remove_now("count");
                })
            }
        }
    }
}
