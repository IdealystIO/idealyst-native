use idealyst::{component, signal, spawn_then, ui, Element};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Asks once, and shows the answer.
#[component]
pub fn CheckStock() -> Element {
    let answer = signal("Not checked".to_string());

    let check = move || {
        answer.set("Checking…".into());
        spawn_then(
            // The waiting. It touches no signal.
            async { server::find_people("a".into()).await },
            // The answer. It runs only if this component is still there.
            move |found| {
                answer.set(match found {
                    Ok(people) => format!("{} people", people.len()),
                    Err(error) => error,
                })
            },
        );
    };

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = "Count people",
                on_click = check,
                style = LookStyles::button(),
            )
            text { "{answer}" }
        }
    }
}
