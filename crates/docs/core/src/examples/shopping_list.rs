use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

#[derive(Clone, PartialEq)]
struct Item {
    id: u32,
    name: String,
}

/// A list that grows and shrinks.
#[component]
pub fn ShoppingList() -> Element {
    let items = signal(vec![Item { id: 0, name: "Bread".into() }]);
    let next_id = signal(1);

    let add = move || {
        let id = next_id.get();
        next_id.set(id + 1);
        items.update(|now| {
            let mut now = now.clone();
            now.push(Item { id, name: format!("Item {id}") });
            now
        });
    };

    ui! {
        view(style = LookStyles::column()) {
            for item in items, key = item.id {
                view(style = LookStyles::row()) {
                    text { "{item.name}" }
                    button(
                        label = "Remove",
                        on_click = move || items.update(|now| {
                            now.iter().filter(|i| i.id != item.id).cloned().collect()
                        }),
                        style = LookStyles::button(),
                    )
                }
            }
            button(
                label = "Add an item",
                on_click = add,
                style = LookStyles::button(),
            )
        }
    }
}
