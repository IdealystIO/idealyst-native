// An arm's unused binding is reported, on a plain value and on a handle.
#![deny(unused_variables)]
use runtime_macros::{component, ui};
#[allow(unused_imports)]
use runtime_vocabulary::glue::*;

#[component]
fn Titled(title: Option<String>, #[prop(static)] note: Option<String>) -> Element {
    ui! {
        view {
            if let Some(live) = title { text { "titled" } }
            if let Some(plain) = note { text { "noted" } }
        }
    }
}

fn main() {}
