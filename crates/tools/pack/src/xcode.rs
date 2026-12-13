//! The `xcode` step: what an Xcode target needs to link and ship the app,
//! built with plain cargo (`run_ios::xcode`).
//!
//! - [`build`] generates the app's iOS shim (a staticlib whose one line is
//!   `idealyst::ios_entry!(<app>)`) under the app's target dir, builds it
//!   for Xcode's platform and archs, and writes `idealyst.xcconfig`,
//!   `Info.plist`, entitlements, the asset catalog, `assets/` and the SDK
//!   Swift files into one directory. An Xcode Run Script phase calls it.
//! - [`new_project`] writes a ready Xcode project around that directory:
//!   the Swift host and a target whose first phase runs
//!   `idealyst-pack xcode build`.
//!
//! `docs/ios-without-cli.md` is the walkthrough.

use std::path::Path;

use anyhow::Result;

pub use run_ios::xcode::{Metadata, NewProject, Platform, XcodeOptions, XcodeReport};

/// Build the app at `project_dir` for Xcode and write every output into
/// `out_dir`.
pub fn build(project_dir: &Path, out_dir: &Path, opts: &XcodeOptions) -> Result<XcodeReport> {
    run_ios::xcode::build(project_dir, out_dir, opts)
}

/// Write `<ios_dir>/<Name>.xcodeproj`, its Swift host in `host/` (kept
/// where it exists) and a first `idealyst/` (everything but the
/// staticlib, which the project's first build makes).
pub fn new_project(project_dir: &Path, ios_dir: &Path, gpu: bool) -> Result<NewProject> {
    run_ios::xcode::new_project(project_dir, ios_dir, gpu)
}
