//! A real keyed splice with focus inside the last row. Host tests cannot
//! observe Android's EditText focus or ViewGroup attachment state.
use runtime_core::{signal, ui, Element};

pub fn app() -> Element {
    let rows = signal(vec![1, 2, 3]);
    ui! {
        view {
            // Exclude the independent outside-tap keyboard dismissal.
            view(preserves_focus = true) {
                button(label = "Reverse".to_string(), on_click = move || rows.set(vec![3, 2, 1]))
            }
            for id in rows, key = id {
                view {
                    text_input(value = signal(format!("row{id}")), autofocus = id == 3)
                }
            }
            text { "Tail" }
        }
    }
}

pub fn register_scene_extensions<H: runtime_scene::Host>(_registry: &mut runtime_scene::Registry<H>) {}

pub fn scene_app() -> Element {
    app()
}
