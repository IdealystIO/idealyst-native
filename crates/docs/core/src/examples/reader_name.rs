use idealyst::{component, inject, provide, signal, ui, Element, Signal};

use crate::examples::look::LookStyles;

/// What is provided is found by its type, so it gets a type of its own.
#[derive(Clone, Copy)]
struct ReaderName(Signal<String>);

/// Far down the tree, with nothing passed to it.
#[component]
fn Badge() -> Element {
    let name = inject::<ReaderName>().expect("Profile provides it").0;
    ui! { text { "Signed in as {name}" } }
}

/// Provides the name to everything it builds.
#[component]
pub fn Profile() -> Element {
    let name = signal("Ada".to_string());
    provide(ReaderName(name));

    ui! {
        view(style = LookStyles::column()) {
            Badge()
            button(label = "Switch", style = LookStyles::button(), on_click = move || {
                name.update(|n| if n == "Ada" { "Grace".into() } else { "Ada".into() })
            })
        }
    }
}
