//! The design preview host.
//!
//! A host is a small native binary per project that links the project's
//! component crates with `previews` on and runs the app's theme install.
//! It speaks JSON lines on stdin and stdout ([`serve`]), so `design-mcp`
//! pays one cargo build per change to the project's Rust and milliseconds
//! per design edit:
//!
//! - `vocabulary`: the project's components, functions and icons
//!   ([`vocabulary::build`]), from the catalog of the same build the
//!   previews run.
//! - `render`: a format-3 design (design-mcp's upload, with the stock
//!   renderer's mode, theme and prop controls) drawn with design-live's
//!   interpreter in still mode over SSR ([`v3::render`]): the HTML, a whole
//!   document for a screenshot, the visible text and an outline of which
//!   node's text reached the page.
//!
//! [`site::export_site_v3`] renders every route of a format-3 app to a
//! folder of static HTML. No protocol op calls it yet.
//!
//! A host's `main` is one call: `design_host::serve(HostConfig { project:
//! "my_app", install_theme: my_app::brand::install, root: "/path/to/my_app" })`.

// Link the kit, so its components and previews register into the
// vocabulary (and into a project's host, which may not name them).
use idea_ui as _;
use idea_ui_layout as _;

mod css;
pub mod exports;
// Shared with the docs app, which uses the rest of it.
#[allow(dead_code)]
mod source_extract;
pub mod protocol;
pub mod render;
pub mod site;
pub mod v3;
pub mod vocabulary;

pub use protocol::serve;
pub use design_live::v3::rename_crates;
pub use render::{RenderRequest, Rendered};

/// What a project's host is built from.
#[derive(Clone, Copy)]
pub struct HostConfig {
    /// The app crate's name (`my_app`): its components are the `project`
    /// tier and import through `crate::`.
    pub project: &'static str,
    /// The app's theme install (its `brand.rs`), run at the start of every
    /// render so previews show the real brand.
    pub install_theme: fn(),
    /// The project's directory: where its crates' sources are read to find
    /// their public names ([`exports`]).
    pub root: &'static str,
}
