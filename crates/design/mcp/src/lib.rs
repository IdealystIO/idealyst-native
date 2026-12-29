//! design-mcp's project and preview-host machinery, as a library: the
//! `design-mcp` server uses it, and so does `idealyst design vocabulary`,
//! which writes a project's vocabulary for a live design palette
//! (`design-live`) and for anything that checks models against it.
//!
//! [`format3`] is the format-3 side (docs/specs/3868-design-primitives.md):
//! a project's token set, themes, definitions and apps, and their check.
//! [`starters`] builds format-2 recipe copies; the server no longer offers
//! them (format 2 is retired, D-5) and it goes with the format-2 fixture.

pub mod assets;
pub mod format3;
pub mod starters;
pub mod guide;
pub mod host;
pub mod project;

use std::path::Path;

use anyhow::{Context, Result};
use design_model::Vocabulary;

/// The vocabulary of the project at or above `dir`: its preview host is
/// built (or reused) and asked, exactly as the `vocabulary` tool does, with
/// the project's author surface filled in. Every component the project
/// links is in it; an app's `ComponentSet` narrows it to its palette.
///
/// This call requires a project. The stdio server defers discovery until
/// a tool needs one.
pub fn vocabulary(dir: &Path) -> Result<Vocabulary> {
    let project = project::Project::discover(dir)?;
    let surface = project.surface.clone();
    let app_names = project.app_names();
    let mut host = host::Host::new(project);
    let (json, _) = host.request(serde_json::json!({"op": "vocabulary"}))?;
    let mut vocab: Vocabulary = serde_json::from_value(json).context("the host's vocabulary")?;
    vocab.surface = surface;
    vocab.rename_crates(&app_names);
    Ok(vocab)
}
