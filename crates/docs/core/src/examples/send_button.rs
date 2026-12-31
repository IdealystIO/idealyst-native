use idealyst::{component, signal, ui, Element, Handler};

use crate::examples::look::LookStyles;

/// Off while there is nothing to send, or while something is on its way.
#[component]
fn SendButton(
    message: String,
    sending: bool,
    #[prop(required)] on_send: Handler,
) -> Element {
    let off = message.is_empty().or(sending);

    ui! {
        button(
            label = sending.select("Sending…", "Send"),
            disabled = off,
            on_click = on_send,
            style = LookStyles::button(),
        )
    }
}

/// A message and its button.
#[component]
pub fn Message() -> Element {
    let message = signal(String::new());
    let sending = signal(false);

    ui! {
        view(style = LookStyles::column()) {
            text_input(
                value = message,
                on_change = move |typed: String| message.set(typed),
                placeholder = "Message",
                a11y_label = "Message",
                style = LookStyles::field(),
            )
            SendButton(
                message = message,
                sending = sending,
                on_send = move || sending.set(true),
            )
            if sending {
                button(
                    label = "Stop",
                    on_click = move || sending.set(false),
                    style = LookStyles::button(),
                )
            }
        }
    }
}
