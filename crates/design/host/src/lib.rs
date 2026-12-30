//! The design model's preview host (`docs/proposals/design-mcp.md` §4.1).
//!
//! A host is a small native binary per project that links the project's
//! component crates with `previews` on and runs the app's theme install.
//! It speaks JSON lines on stdin and stdout ([`serve`]), so `design-mcp`
//! pays one cargo build per change to the project's Rust and milliseconds
//! per model edit:
//!
//! - `vocabulary`: the project's components, tokens, icons and restyle
//!   slots in model terms ([`vocabulary::build`]), from the catalog of the
//!   same build the previews run.
//! - `render`: a model at one width and theme over SSR: the HTML, a whole
//!   document for a screenshot, the visible text and an outline of which
//!   node's text reached the page ([`render::render`]). A format-3 design
//!   (design-mcp's upload, with the stock renderer's mode, theme and prop
//!   controls) draws with design-live's interpreter in still mode
//!   ([`v3::render`]).
//! - `probe`: each node rendered alone under the app theme and the probe
//!   theme, and what didn't change ([`probe::compare`]).
//! - `spell`: prop values as `ui!` code with the imports they need, from
//!   the prop types themselves ([`spell::spell`]).
//! - `export_site`: every route of an app rendered to a folder of static
//!   HTML, replacing the folder only once every page is written
//!   ([`site::export_site`]).
//!
//! A host's `main` is one call: `design_host::serve(HostConfig { project:
//! "my_app", install_theme: my_app::brand::install, root: "/path/to/my_app" })`.

mod css;
mod server_fns;
pub mod exports;
pub mod probe;
pub mod protocol;
pub mod render;
pub mod site;
pub mod spell;
pub mod v3;
pub mod vocabulary;

pub use protocol::serve;
pub use design_live::v3::rename_crates;
pub use render::{render, RenderRequest, Rendered, ThemeChoice};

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
