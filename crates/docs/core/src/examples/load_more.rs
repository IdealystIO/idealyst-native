use idealyst::{async_reducer, component, signal, ui, Element};

use crate::examples::look::LookStyles;
use crate::examples::server;

/// Adds each answer to a list the component already has.
#[component]
pub fn LoadMore() -> Element {
    let people = signal(Vec::<&'static str>::new());
    let more = async_reducer(people, server::find_people, |now: &mut Vec<_>, found| {
        now.extend(found)
    });
    let status = more.clone();

    ui! {
        view(style = LookStyles::column()) {
            text { move || people.with(|p| p.join(", ")) }
            button(
                label = move || if status.is_loading() { "Loading…" } else { "Load more" },
                on_click = move || more.trigger("a".into()),
                style = LookStyles::button(),
            )
        }
    }
}
