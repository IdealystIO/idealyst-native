use idealyst::{component, on_defer, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Says what the size was before, once it has changed.
#[component]
pub fn LastChange() -> Element {
    let size = signal(10);
    let changed = signal("Not changed yet".to_string());

    on_defer(size, move |now, before| {
        if let Some(before) = before {
            changed.set(format!("Changed from {before} to {now}"));
        }
    });

    ui! {
        view(style = LookStyles::column()) {
            text { "{changed}" }
            view(style = LookStyles::row()) {
                button(
                    label = "Smaller",
                    on_click = move || size.update(|s| s - 1),
                    style = LookStyles::button(),
                )
                button(
                    label = "Larger",
                    on_click = move || size.update(|s| s + 1),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
