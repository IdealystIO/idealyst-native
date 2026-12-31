use idealyst::{component, handle, signal, ui, Element, Signal};

use crate::examples::look::LookStyles;

/// One answer. Its text is a signal of its own, so typing in one row updates
/// that row alone.
#[derive(Clone, Copy, PartialEq)]
struct Answer {
    id: usize,
    text: Signal<String>,
}

/// A list whose rows are made by a press.
#[component]
pub fn Answers() -> Element {
    let answers = signal(Vec::<Answer>::new());

    // `handle` gives what the handler makes an owner: this component.
    let add = handle(move || {
        let text = signal(String::new());
        answers.update(|now| {
            let mut now = now.clone();
            now.push(Answer { id: now.len(), text });
            now
        });
    });

    ui! {
        view(style = LookStyles::column()) {
            for answer in answers, key = answer.id {
                text_input(
                    value = answer.text,
                    on_change = move |typed: String| answer.text.set(typed),
                    a11y_label = "Answer",
                    style = LookStyles::field(),
                )
            }
            button(
                label = "Add an answer",
                on_click = add,
                style = LookStyles::button(),
            )
        }
    }
}
