//! The `gradle` step: what a Gradle build needs to package the app, built
//! with plain cargo (`run_android::gradle`).
//!
//! - [`build`] generates the app's Android shim (a cdylib whose one line
//!   is `idealyst::android_entry!(<app>)`) under the app's target dir,
//!   builds it per ABI with the NDK, and writes one Gradle library module:
//!   the framework's Kotlin runtime and the SDKs' Kotlin and Java sources,
//!   their manifest fragments and resources, the AndroidX dependencies,
//!   and the native libraries in `jniLibs/`.
//! - [`new_project`] writes a Gradle project around that module, whose app
//!   module launches `io.idealyst.runtime.IdealystActivity` and runs
//!   `idealyst-pack gradle build` before every build.
//!
//! `docs/android-without-cli.md` is the walkthrough.

use std::path::Path;

use anyhow::Result;

pub use run_android::gradle::{GradleOptions, GradleReport, NewProject};

/// Build the app at `project_dir` and write the library module into
/// `module_dir`.
pub fn build(project_dir: &Path, module_dir: &Path, opts: &GradleOptions) -> Result<GradleReport> {
    run_android::gradle::build(project_dir, module_dir, opts)
}

/// Write a Gradle project into `out` (the `app` module kept where it
/// exists) with a first `idealyst` module.
pub fn new_project(project_dir: &Path, out: &Path, gpu: bool) -> Result<NewProject> {
    run_android::gradle::new_project(project_dir, out, gpu)
}
