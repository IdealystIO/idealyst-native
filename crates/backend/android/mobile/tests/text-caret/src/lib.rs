//! On-device regression app for where an Android text field's caret lands
//! after the app writes its value (#467); `run.sh` drives it.
//!
//! - "Edit" mounts a `text_input` with `autofocus` on the existing value
//!   "team-payments", the shape of a table cell's inline editor. `run.sh`
//!   types "billing" and expects "team-paymentsbilling": the caret starts
//!   at the end of the text, as on the web and iOS.
//! - "Reset" writes "ops" into the focused field from the app (the
//!   backend's programmatic `update_value` path) and focuses it again.
//!   Typing "X" must give "opsX".
//!
//! Bug it guards: `EditText.setText` leaves the selection at 0, so an
//! editor opened on existing text typed in front of it.

use runtime_core::{signal, ui, Element, Ref, TextInputHandle};

pub fn app() -> Element {
    let value = signal("team-payments".to_string());
    let editing = signal(false);
    let field: Ref<TextInputHandle> = Ref::new();
    ui! {
        view {
            text { "value: {value}" }
            button(label = "Edit".to_string(), on_click = move || editing.set(true))
            button(label = "Reset".to_string(), on_click = move || {
                value.set("ops".to_string());
                field.with(|h| h.focus());
            })
            if editing.get() {
                text_input(
                    value = value,
                    on_change = move |s| value.set(s),
                    autofocus = true,
                    bind = field,
                )
            }
        }
    }
}

pub fn register_scene_extensions<H: runtime_scene::Host>(_registry: &mut runtime_scene::Registry<H>) {}

pub fn scene_app() -> Element {
    app()
}
