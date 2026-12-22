//! `design-studio`: the live design preview, as an idea-ui web app.
//!
//! `design-mcp` serves it on 127.0.0.1 (`design-mcp serve`, or started by
//! the first model tool call) with the project's design files behind it
//! (crates/design/README.md, Live preview). The page lists the project's
//! screens and apps, follows the file an agent just wrote unless pinned,
//! and draws the open one with the stock kit: phone and desktop side by
//! side, or one width (phone, desktop, fit, custom). Each change on disk
//! arrives as a revision and is drawn in place; a revision that fails its
//! check leaves the last good drawing up under the reason.
//!
//! Each width is its own `<iframe>` of design-preview's renderer
//! (`render.html`), never a `DesignView` in this page:
//! - breakpoints follow the window's viewport, one per world, so a phone
//!   render only sees 390 pixels from inside its own window;
//! - a design installs its own theme (its brand tokens), which would
//!   recolour the studio;
//! - on web a panic in a component ends the app it runs in; a broken
//!   design must not take the studio with it.
//!
//! The sidebar also holds the project's images (`assets/`): drop or pick
//! one to upload it, then copy its path or a reference for the agent
//! ([`assets`]).
//!
//! A format-3 design draws through the renderer's format-3 path
//! (design-live's interpreter) and gets its controls ([`design3`]): a mode
//! switch (Light, Dark, Both side by side, System) and a theme picker in
//! the footer, and in the sidebar a props harness for the opened component
//! that holds the values its `updates` events report, and an event log.
//!
//! The renders are still design-live's (`DesignView` for format 2, the
//! interpreter's `DefinitionView` for format 3), so every node carries its
//! model id as its test id: what a later node picker reads.

mod assets;
mod bridge;
mod design3;
pub mod logic;
mod shell;

pub use assets::AssetsLabels;
pub use design3::DesignLabels;
pub use shell::app;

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
