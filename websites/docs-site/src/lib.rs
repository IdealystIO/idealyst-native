//! The idealyst docs. Each documented crate keeps its pages in its own
//! `docs/`; this lists them and draws one site.
//!
//! To add one: a dependency in `Cargo.toml`, and a line in [`crates`].

use docs_kit::{DocsCrate, Hero};
use idealyst::{AllCaps, Element, Registry};

/// Every docs crate. Core first, then SDKs, in the sidebar's order.
pub fn crates() -> Vec<DocsCrate> {
    vec![storage_docs::docs()]
}

/// The example on the home page.
const HERO: Hero = Hero {
    file: "saved_count",
    source: include_str!("../../../crates/sdk/client/storage/docs/src/examples/saved_count.rs"),
    body: || {
        use storage_docs::examples::saved_count::SavedCount;
        idealyst::ui! { SavedCount() }
    },
};

pub fn app() -> Element {
    docs_kit::site(crates(), Some(HERO))
}

pub fn register_scene_extensions<H: AllCaps + 'static>(registry: &mut Registry<H>) {
    docs_kit::register(registry);
}
