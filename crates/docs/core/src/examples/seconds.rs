use idealyst::{component, signal, spawn_scoped, ui, Element};

use crate::examples::look::LookStyles;
use crate::examples::server::wait;

/// Counts seconds for as long as it is on the screen.
#[component]
fn Seconds() -> Element {
    let seconds = signal(0);
    spawn_scoped(async move {
        while wait(1000).await {
            seconds.update(|s| s + 1);
        }
    });
    ui! { text { "Here for {seconds} seconds" } }
}

/// Shows and hides the counter above. Hiding it ends its loop.
#[component]
pub fn SecondsShown() -> Element {
    let shown = signal(true);

    ui! {
        view(style = LookStyles::column()) {
            if shown {
                Seconds()
            }
            button(
                label = move || if shown.get() { "Hide" } else { "Show" },
                on_click = move || shown.update(|s| !s),
                style = LookStyles::button(),
            )
        }
    }
}
