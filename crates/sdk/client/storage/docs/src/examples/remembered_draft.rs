use idea_ui::Field;
use idealyst::{component, ui, Element};
use storage::persisted_signal;

/// A field that keeps what you typed.
#[component]
pub fn RememberedDraft() -> Element {
    let draft = persisted_signal("docs", "draft", String::new());
    ui! {
        Field(
            label = "Draft",
            help = "Type something, then reload the page.",
            value = draft,
            on_change = move |text| draft.set(text),
        )
    }
}
