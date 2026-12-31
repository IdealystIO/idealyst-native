use idealyst::{component, signal, ui, Easing, Element, PresenceAnim, PresenceState};

use crate::examples::look::LookStyles;

/// A notice that fades and slides in, and out again.
#[component]
pub fn Notice() -> Element {
    let open = signal(true);
    let below = PresenceState::rest().opacity(0.0).translate_y(8.0);

    ui! {
        view(style = LookStyles::column()) {
            button(
                label = move || if open.get() { "Dismiss" } else { "Save" },
                on_click = move || open.update(|o| !o),
                style = LookStyles::button(),
            )
            presence(
                present = open,
                enter = PresenceAnim::new(below, 200, Easing::EaseOut),
                exit = PresenceAnim::new(below, 150, Easing::EaseIn),
            ) {
                view(style = LookStyles::panel()) { text { "Saved" } }
            }
        }
    }
}
