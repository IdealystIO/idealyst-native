//! `design-studio`: the live design preview, as an idea-ui web app.
//!
//! `design-mcp` serves it on 127.0.0.1 (`design-mcp serve`, or started by
//! the first model tool call) with the project's design files behind it
//! (crates/design/README.md, Live preview; docs/specs/3868-design-primitives.md
//! 5.15). The file side lists the project's apps, screens, components and
//! themes; the stage draws the open one with the stock kit, follows what an
//! agent writes unless told not to, and says why a save isn't drawn; the
//! settings pane holds the props harness. Each change on disk arrives as a
//! revision and is drawn in place; a revision that fails its check leaves
//! the last good drawing up under its errors. The studio never edits a
//! design.
//!
//! Each width is its own `<iframe>` of design-preview's renderer
//! (`render.html`), never design-live's `DefinitionView` in this page:
//! - breakpoints follow the window's viewport, one per world, so a phone
//!   render only sees 390 pixels from inside its own window;
//! - a design installs its own theme (its brand tokens), which would
//!   recolour the studio;
//! - on web a panic in a component ends the app it runs in; a broken
//!   design must not take the studio with it.
//!
//! The renders are still design-live's (the interpreter's
//! `DefinitionView`), so every node carries its model id as its test id:
//! what a later node picker reads.

mod assets;
mod bridge;
mod copy;
mod design3;
mod files;
mod footer;
mod labels;
pub mod logic;
mod project_renderer;
mod settings;
mod shell;
mod stage;
mod theme_data;
mod theme_page;

pub use assets::AssetsLabels;
pub use design3::PropsLabels;
pub use labels::DesignLabels;
pub use project_renderer::ProjectLabels;
pub use shell::app;
pub use theme_page::ThemeLabels;

/// The scene handlers the studio needs: the web view its renders sit in.
pub fn register_scene_extensions<H>(registry: &mut runtime_scene::Registry<H>)
where
    H: runtime_vocabulary::caps::ExternalOps + runtime_vocabulary::style_attach::StyleServices + 'static,
{
    webview::register(registry);
}

/// The entry the generated wrappers call on platforms other than web.
pub fn scene_app() -> runtime_core::Element {
    app()
}
