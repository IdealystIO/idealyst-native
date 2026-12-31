//! design-mcp's project and preview-host machinery, as a library: the
//! `design-mcp` server uses it, and so does `idealyst design vocabulary`,
//! which writes a project's vocabulary for anything that checks designs
//! against it.
//!
//! [`format3`] is the format-3 side (docs/specs/3868-design-primitives.md):
//! a project's token set, themes, definitions and apps, and their check.
//! [`rust`] is what it has from Rust source, read with no build.
//! [`renderer`] builds the studio's renderer with the project linked.

pub mod assets;
pub mod format3;
pub mod guide;
pub mod host;
pub mod project;
pub mod renderer;
pub mod rust;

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
    // One request to a host started for it: there is no older one to tell
    // this build from.
    let mut host = host::Host::new(project);
    let (json, _) = host.request(serde_json::json!({"op": "vocabulary"}), "")?;
    let mut vocab: Vocabulary = serde_json::from_value(json).context("the host's vocabulary")?;
    vocab.surface = surface;
    vocab.rename_crates(&app_names);
    Ok(vocab)
}
