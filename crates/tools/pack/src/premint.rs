//! The `premint` step: the app's preminted stylesheet, from its own
//! `premint-dump` bin.
//!
//! The bin is the app's, three lines on the published `premint-dump`
//! crate:
//!
//! ```ignore
//! // src/bin/premint-dump.rs
//! fn main() {
//!     premint_dump::run(my_app::register_scene_extensions, my_app::app, std::env::args().nth(1).unwrap())
//! }
//! ```
//!
//! [`run`] builds it natively with `--cfg idealyst_premint_dump` (which
//! makes every `stylesheet!` register into the dump's registry), in a
//! target dir of its own so that cfg never invalidates the app's other
//! builds, runs it, and returns the CSS it wrote. The web bundle that
//! links the CSS must be built with `--cfg idealyst_premint` so it stamps
//! the same classes (see `docs/styling.md`, "Preminted styles").

use std::path::Path;
use std::process::Command;

use anyhow::{bail, Context, Result};

/// Build and run bin `bin` of the app at `project_dir` and return the
/// stylesheet it writes.
pub fn run(project_dir: &Path, bin: &str) -> Result<String> {
    let target_dir = target_dir(project_dir)?;
    let status = Command::new("cargo")
        .args(["build", "--release", "--bin", bin, "--target-dir"])
        .arg(&target_dir)
        .current_dir(project_dir)
        .env("CARGO_ENCODED_RUSTFLAGS", rustflags())
        .status()
        .with_context(|| format!("run cargo build --bin {bin}"))?;
    if !status.success() {
        bail!(
            "building the `{bin}` bin failed. It is the app's premint dump: a bin whose main calls \
             `premint_dump::run(register_scene_extensions, app, path)` (see docs/styling.md)"
        );
    }
    let exe = target_dir.join("release").join(format!("{bin}{}", std::env::consts::EXE_SUFFIX));
    let out = target_dir.join("premint.css");
    let status = Command::new(&exe)
        .arg(&out)
        .current_dir(project_dir)
        .status()
        .with_context(|| format!("run {}", exe.display()))?;
    if !status.success() {
        bail!("{} failed", exe.display());
    }
    std::fs::read_to_string(&out).with_context(|| format!("read {}", out.display()))
}

/// `--cfg idealyst_premint_dump`, after whatever RUSTFLAGS the caller set
/// (as cargo's 0x1f-separated encoding).
pub fn rustflags() -> String {
    let mut flags: Vec<String> = std::env::var("CARGO_ENCODED_RUSTFLAGS")
        .ok()
        .filter(|s| !s.is_empty())
        .map(|s| s.split('\x1f').map(str::to_string).collect())
        .or_else(|| {
            std::env::var("RUSTFLAGS")
                .ok()
                .map(|s| s.split_whitespace().map(str::to_string).collect())
        })
        .unwrap_or_default();
    flags.extend(["--cfg".to_string(), "idealyst_premint_dump".to_string()]);
    flags.join("\x1f")
}

/// `<cargo target dir>/idealyst-pack-premint`: its own dir, because the
/// dump cfg changes every crate's fingerprint.
fn target_dir(project_dir: &Path) -> Result<std::path::PathBuf> {
    let out = Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(project_dir)
        .stdin(std::process::Stdio::null())
        .output()
        .context("run cargo metadata")?;
    if !out.status.success() {
        bail!("cargo metadata failed: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let meta: serde_json::Value = serde_json::from_slice(&out.stdout).context("parse cargo metadata")?;
    let target = meta["target_directory"].as_str().context("cargo metadata names no target directory")?;
    Ok(Path::new(target).join("idealyst-pack-premint"))
}
