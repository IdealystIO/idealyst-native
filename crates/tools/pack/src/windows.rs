//! The `windows` step: put what a Windows app needs beside the `.exe` the
//! app crate built with plain cargo, as `idealyst build --windows` does
//! (`build_windows::ship_beside_exe`): the app's `assets/`, every runtime
//! file its dependencies declare (the webview SDK's
//! `WebView2Loader.dll`), and every SDK-built artifact (a COM server).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// Ship next to `exe`, the app at `project_dir`'s build for `triple`
/// (`None`: this host). Returns the runtime files shipped.
pub fn ship(project_dir: &Path, exe: &Path, triple: Option<&str>, release: bool) -> Result<Vec<PathBuf>> {
    let exe = std::fs::canonicalize(exe).with_context(|| format!("no exe at {}", exe.display()))?;
    let work_dir = exe.parent().context("the exe sits in a directory")?.join("idealyst-pack").join("windows");
    build_windows::ship_beside_exe(&build_windows::ShipSite {
        graph_manifest: &project_dir.join("Cargo.toml"),
        project_dir,
        exe: &exe,
        triple,
        release,
        work_dir: &work_dir,
        target_dir: &work_dir.join("target"),
    })
}
