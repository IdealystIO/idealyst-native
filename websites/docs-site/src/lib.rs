//! The idealyst docs. Each documented crate keeps its pages in its own
//! `docs/`; this lists them and draws one site.
//!
//! To add one: a dependency in `Cargo.toml`, and a line in [`crates`]. If its
//! examples draw with a renderer of their own, a line in
//! [`register_scene_extensions`] too.

use docs_kit::{DocsCrate, Hero};
use idealyst::{AllCaps, Element, Registry};

/// Every docs crate. Core first, then SDKs, in the sidebar's order.
pub fn crates() -> Vec<DocsCrate> {
    vec![core_docs::docs(), charts_docs::docs(), storage_docs::docs()]
}

/// The example on the home page.
const HERO: Hero = Hero {
    file: "counter",
    source: include_str!("../../../crates/docs/core/src/examples/counter.rs"),
    body: || {
        use core_docs::examples::counter::Counter;
        idealyst::ui! { Counter() }
    },
};

pub fn app() -> Element {
    docs_kit::site(crates(), Some(HERO))
}

pub fn register_scene_extensions<H: AllCaps + 'static>(registry: &mut Registry<H>) {
    docs_kit::register(registry);
    charts_docs::register(registry);
}
