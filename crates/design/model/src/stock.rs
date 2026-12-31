//! The limits and the kit release the stock preview and the design server
//! share.

/// The idea-ui release the stock kit is: the version design-mcp's packaged
/// vocabulary and renderer are built from. It is written by hand because
/// this crate is data only and published on its own, so it can neither
/// depend on idea-ui nor read its manifest at build time. design-preview's
/// `tests/stock.rs` holds it to idea-ui's version, and the release skill
/// moves it when idea-ui is released.
pub const KIT: &str = "35.0.1";
/// What a renderer and the page around it say to each other: a frame's
/// request, its `design_ready` metadata, `control` and `revise`, and the
/// page scripts the renderer calls (`mcp/page/frame.js`). A project renderer
/// comes from the project's framework release and the studio from
/// design-mcp's, so a frame says which it speaks. Goes up with a change an
/// older side can't take.
pub const PROTOCOL: u32 = 1;
/// The most bytes a design file, or an upload, may hold.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
/// The most nodes one definition may have.
pub const MAX_NODES: usize = 2000;
/// The deepest a definition's tree may nest.
pub const MAX_DEPTH: usize = 64;
