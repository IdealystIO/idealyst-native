//! The hero's counter. The home page renders this component AND shows
//! this file's source from `#[component]` down, so the sample is
//! exactly the code that drew the counter beside it.

use idealyst::{component, signal, ui, Element};

use crate::styles::{CountText, CounterCard, PrimaryButton};

#[component]
pub fn Counter() -> Element {
    let count = signal(0);
    ui! {
        view(style = CounterCard()) {
            text(style = CountText()) { "Count: {count}" }
            button(
                label = "+1",
                on_click = move || count.update(|n| n + 1),
                style = PrimaryButton(),
            )
        }
    }
}
