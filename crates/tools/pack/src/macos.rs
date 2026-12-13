//! The `macos` step: a binary the app crate built with plain cargo →
//! `<Name>.app`, assembled and signed as `idealyst run --macos` does
//! (`run_macos::bundle_app`): `Info.plist` with the usage strings the
//! dependency graph's capabilities need and the app's URL types, the
//! icon, `Contents/Resources/assets`, the SDKs' nested bundles.
//!
//! Distribution (sandboxing, hardened runtime, notarization, a `.dmg`)
//! stays with `idealyst publish --macos`.

use std::path::Path;

use anyhow::{Context, Result};

pub use run_macos::{BundledApp, Signing};

/// Bundle `binary`, the app at `project_dir`'s build. `release` picks the
/// profile the SDKs' nested bundles build with.
pub fn bundle(project_dir: &Path, binary: &Path, release: bool, signing: &Signing) -> Result<BundledApp> {
    let binary = std::fs::canonicalize(binary).with_context(|| format!("no binary at {}", binary.display()))?;
    run_macos::bundle_app(project_dir, &binary, release, signing)
}
