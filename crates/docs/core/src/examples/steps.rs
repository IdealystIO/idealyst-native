use idealyst::{component, signal, ui, Element};

use crate::examples::look::LookStyles;

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Address,
    Payment,
    Done,
}

/// Shows one step at a time.
#[component]
pub fn Steps() -> Element {
    let step = signal(Step::Address);

    ui! {
        view(style = LookStyles::column()) {
            match step.get() {
                Step::Address => {
                    text { "Where should it go?" }
                    button(
                        label = "Next",
                        on_click = move || step.set(Step::Payment),
                        style = LookStyles::button(),
                    )
                }
                Step::Payment => {
                    text { "How will you pay?" }
                    button(
                        label = "Pay",
                        on_click = move || step.set(Step::Done),
                        style = LookStyles::button(),
                    )
                }
                Step::Done => {
                    text { "Thank you" }
                    button(
                        label = "Start again",
                        on_click = move || step.set(Step::Address),
                        style = LookStyles::button(),
                    )
                }
            }
        }
    }
}
