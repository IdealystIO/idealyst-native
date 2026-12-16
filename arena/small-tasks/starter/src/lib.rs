use runtime_core::prelude::*;
use runtime_core::{component, text, ui};

mod labels;
pub mod store;

use labels::tab_title;
pub use labels::{StatusBadge, StatusBadgeProps, panel_width};
use store::{Todo, initial_todos};

#[component]
pub fn TodoList(#[prop(required)] rows: Vec<Todo>) -> Element {
    ui! {
        view() {
            for row in rows {
                text(row.title)
            }
        }
    }
}

#[component]
pub fn CopyPanel() -> Element {
    ui! { button(label = "Copy") }
}

#[component]
pub fn Counter() -> Element {
    let count = signal(0);
    ui! { text(move || count.get().to_string()) }
}

#[component]
pub fn Signup() -> Element {
    let email = signal(String::new());
    ui! {
        view() {
            text_input(value = email, on_change = move |value| email.set(value), placeholder = "Email")
            button(label = "Submit")
        }
    }
}

#[component]
pub fn App() -> Element {
    ui! {
        view() {
            text(tab_title(0))
            text(workspace_title("en"))
            StatusBadge(label = "Ready")
            TodoList(rows = initial_todos())
            CopyPanel()
            Counter()
            Signup()
        }
    }
}

pub fn workspace_title(locale: &str) -> &'static str {
    match locale {
        "en" => "Workspace",
        _ => "Workspace",
    }
}
