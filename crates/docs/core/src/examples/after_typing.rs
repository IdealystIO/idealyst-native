use idealyst::{after_ms, component, effect, signal, ui, Element};

use crate::examples::look::LookStyles;

/// Repeats what was typed, half a second after the last key.
#[component]
pub fn AfterTyping() -> Element {
    let typed = signal(String::new());
    let settled = signal(String::new());

    effect!({
        let text = typed.get();
        let timer = after_ms(500, move || settled.set(text));
        // Runs before the effect runs again, and when the component goes.
        // Dropping the timer cancels it.
        idealyst::on_cleanup(move || drop(timer));
    });

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = typed,
                on_change = move |text: String| typed.set(text),
                placeholder = "Type quickly",
                a11y_label = "Text",
                style = LookStyles::field(),
            )
            text { "Settled on: {settled}" }
        }
    }
}
