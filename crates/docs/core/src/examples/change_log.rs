use idealyst::{component, effect, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Writes a line each time the count changes.
#[component]
pub fn ChangeLog() -> Element {
    let count = signal(0);
    let log = signal(String::new());

    effect!({
        let line = format!("count is {}", count.get());
        log.update(|earlier| match earlier.as_str() {
            "" => line,
            _ => format!("{earlier}, {line}"),
        });
    });

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = "Add one",
                on_click = move || count.update(|n| n + 1),
                style = LookStyles::button(),
            )
            text { "{log}" }
        }
    }
}
