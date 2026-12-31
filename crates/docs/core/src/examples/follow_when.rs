use idealyst::{component, effect, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Counts how often an effect runs.
#[component]
pub fn FollowWhen() -> Element {
    let count = signal(0);
    let follow = signal(false);
    let runs = signal(0);

    effect!({
        // `count` is read only while `follow` is true.
        if follow.get() {
            count.get();
        }
        runs.update(|n| n + 1);
    });

    ui! {
        view(style = LookStyles::column()) {
            view(style = LookStyles::row()) {
                button(
                    label = "Add one",
                    on_click = move || count.update(|n| n + 1),
                    style = LookStyles::button(),
                )
                button(
                    label = move || if follow.get() { "Stop following" } else { "Follow" },
                    on_click = move || follow.update(|f| !f),
                    style = LookStyles::button(),
                )
            }
            text { "count: {count}, runs of the effect: {runs}" }
        }
    }
}
