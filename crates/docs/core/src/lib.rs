//! The docs for `idealyst` itself. `docs.toml` lists the pages, and
//! `idealyst dev` in this folder shows them alone.

use idealyst::{AllCaps, Element, Registry};

pub mod examples;
pub mod figures;
pub mod pages;

docs_kit::include_docs!();

/// These pages alone.
pub fn app() -> Element {
    docs_kit::site(vec![docs()], None)
}

pub fn register_scene_extensions<H: AllCaps + 'static>(registry: &mut Registry<H>) {
    docs_kit::register(registry);
}
