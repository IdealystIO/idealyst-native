use idealyst::{component, resource, signal, ui, Element};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Asks the server again whenever the text changes.
#[component]
pub fn FindPeople() -> Element {
    let query = signal("a".to_string());
    let people = resource(query, |query, _| server::find_people(query));

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = query,
                on_change = move |typed: String| query.set(typed),
                a11y_label = "Name",
                style = LookStyles::field(),
            )
            if people.loading() {
                text { "Looking…" }
            } else if let Some(error) = people.error() {
                text { error }
            } else {
                text { move || people.data().unwrap_or_default().join(", ") }
            }
        }
    }
}
