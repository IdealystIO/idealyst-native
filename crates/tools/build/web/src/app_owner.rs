//! Same-named apps sharing one web target dir.
//!
//! With the framework as a path dependency, every app's web build goes to
//! the framework checkout's `target/idealyst-web-<config key>`, shared so
//! sibling apps reuse each other's dependency builds (see `config_key`).
//! Framework crates and other path dependencies outside an app's
//! workspace are hashed by their absolute path, so they share correctly.
//! The app crate is not: cargo hashes a path package by its path relative
//! to its own workspace root (`PackageId::stable_hash`), so two projects
//! that each sit at their own workspace root with the same package name
//! and version get identical unit hashes and fingerprints. Building the
//! second then finds the first one's units "fresh" and hands back the
//! first app's code (#3777).
//!
//! The fix keeps the directory shared and removes only the app's own
//! units when a different project last built that package name there.
//! Each target dir records, per package name, the canonical path of the
//! project that last built it (`.idealyst-app-owners/<name>`). Before a
//! build the record is locked for the build's duration. When it names
//! another project, or is missing (a dir from before the record, or one
//! another same-named app may already have used), `cargo clean -p <name>`
//! runs against the target dir first. Dependencies stay warm, no extra
//! directory appears, and alternating two same-named projects costs one
//! app-crate rebuild per switch.
//!
//! The lock spans the clean and the build: without it, a same-named
//! project could clean and build between this project's clean and its
//! build, and this build would again find the other project's units
//! fresh.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};

/// Directory, inside a web target dir, holding one owner record per
/// package name.
const APP_OWNERS_DIR: &str = ".idealyst-app-owners";

/// The `CACHEDIR.TAG` cargo writes into a target dir it creates (the
/// signature line is the cachedir spec's; cargo checks it).
const CACHEDIR_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n\
# This file is a cache directory tag created by cargo.\n\
# For information about cache directory tags see https://bford.info/cachedir/\n";

/// A held claim on `package`'s units in one target dir. Keep it alive
/// until the cargo build that uses them has finished.
pub(crate) struct AppClaim {
    _record: File,
}

/// What the owner record said, relative to the project claiming it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Owner {
    /// This project built the package here last.
    This,
    /// Another project did (its canonical path).
    Other(PathBuf),
    /// Nothing recorded.
    Unknown,
}

impl Owner {
    /// Whether the app's units in the dir may belong to another project.
    pub fn needs_clean(&self) -> bool {
        !matches!(self, Owner::This)
    }
}

fn record_path(target_dir: &Path, package: &str) -> PathBuf {
    target_dir.join(APP_OWNERS_DIR).join(package)
}

fn open_record(target_dir: &Path, package: &str) -> Result<File> {
    let path = record_path(target_dir, package);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .with_context(|| format!("open {}", path.display()))
}

fn read_owner(record: &mut File, project_dir: &Path) -> Result<Owner> {
    let mut text = String::new();
    record.seek(SeekFrom::Start(0))?;
    record.read_to_string(&mut text)?;
    let recorded = text.trim();
    Ok(if recorded.is_empty() {
        Owner::Unknown
    } else if Path::new(recorded) == project_dir {
        Owner::This
    } else {
        Owner::Other(PathBuf::from(recorded))
    })
}

/// Lock `package`'s owner record in `target_dir` for `project_dir` (a
/// canonical path), run `clean` when the app's units there may be another
/// project's ([`Owner::needs_clean`]), then record this project. Returns
/// the claim to hold through the build, and what the record said.
///
/// Blocks while another build holds the same record: two builds of
/// same-named projects into one dir run one after the other, as cargo's
/// own lock on the dir would make them anyway.
pub(crate) fn claim(
    target_dir: &Path,
    package: &str,
    project_dir: &Path,
    clean: impl FnOnce() -> Result<()>,
) -> Result<(AppClaim, Owner)> {
    let mut record = open_record(target_dir, package)?;
    record.lock().context("lock the app owner record")?;
    let owner = read_owner(&mut record, project_dir)?;
    if owner.needs_clean() {
        clean()?;
        record.set_len(0)?;
        record.seek(SeekFrom::Start(0))?;
        record.write_all(project_dir.to_string_lossy().as_bytes())?;
        record.flush()?;
    }
    Ok((AppClaim { _record: record }, owner))
}

/// What `package`'s owner record in `target_dir` says about `project_dir`,
/// read under the record's lock. For a restage, which must not hand out
/// a module another project built.
pub(crate) fn owner(target_dir: &Path, package: &str, project_dir: &Path) -> Result<Owner> {
    if !record_path(target_dir, package).is_file() {
        return Ok(Owner::Unknown);
    }
    let mut record = open_record(target_dir, package)?;
    record.lock_shared().context("lock the app owner record")?;
    read_owner(&mut record, project_dir)
}

/// `cargo clean -p <package>` for one target dir, triple and profile: the
/// app's own units (lib, bin, build script, incremental cache), nothing
/// else. Its output is captured and only shown when it fails. `toolchain` is the rustup `+toolchain` the build itself uses, if
/// any, so the clean reads the same layout.
pub(crate) fn clean_app_units(
    project_dir: &Path,
    target_dir: &Path,
    package: &str,
    triple: &str,
    release: bool,
    toolchain: Option<&str>,
) -> Result<()> {
    // Nothing built for this triple yet: no units to clean.
    if !target_dir.join(triple).is_dir() {
        return Ok(());
    }
    // Cargo refuses to clean a dir without a valid `CACHEDIR.TAG`, and
    // writes one only into a target dir it creates itself. A web target
    // dir exists before its first build (its lease, this record), so it
    // never gets one; write cargo's own.
    let tag = target_dir.join("CACHEDIR.TAG");
    if !tag.is_file() {
        fs::write(&tag, CACHEDIR_TAG).with_context(|| format!("write {}", tag.display()))?;
    }
    let mut cmd = Command::new("cargo");
    if let Some(t) = toolchain {
        cmd.arg(format!("+{t}"));
    }
    cmd.current_dir(project_dir)
        .args(["clean", "-p", package, "--target", triple])
        .arg("--target-dir")
        .arg(target_dir)
        .stdin(std::process::Stdio::null());
    if release {
        cmd.arg("--release");
    }
    let out = cmd.output().context("run cargo clean")?;
    if !out.status.success() {
        bail!(
            "`cargo clean -p {package}` in {} failed ({}): {}",
            target_dir.display(),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claim_cleans_when_the_owner_is_unknown_or_another_project() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        let mut cleans = 0;
        let mut step = |project: &Path| {
            let (_claim, owner) = claim(&target, "app", project, || {
                cleans += 1;
                Ok(())
            })
            .unwrap();
            owner
        };
        assert_eq!(step(&a), Owner::Unknown);
        assert_eq!(step(&a), Owner::This);
        assert_eq!(step(&b), Owner::Other(a.clone()));
        assert_eq!(step(&a), Owner::Other(b.clone()));
        assert_eq!(cleans, 3, "unknown, then each switch");
        assert_eq!(owner(&target, "app", &a).unwrap(), Owner::This);
        assert_eq!(owner(&target, "other", &a).unwrap(), Owner::Unknown);
    }

    /// A project whose package `dup-app` prints `marker`.
    fn same_named_app(dir: &Path, marker: &str) {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("Cargo.toml"), "[package]\nname = \"dup-app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\n").unwrap();
        fs::write(dir.join("src/main.rs"), format!("fn main() {{ println!(\"{marker}\"); }}\n")).unwrap();
    }

    fn cargo_build(project: &Path, target: &Path) {
        let status = Command::new("cargo")
            .current_dir(project)
            .args(["build", "-q", "--target", "wasm32-unknown-unknown", "--bin", "dup-app"])
            .arg("--target-dir")
            .arg(target)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn built_marker(target: &Path) -> &'static str {
        let wasm = fs::read(target.join("wasm32-unknown-unknown/debug/dup-app.wasm")).unwrap();
        let has = |m: &str| wasm.windows(m.len()).any(|w| w == m.as_bytes());
        match (has("MARKER_PROJECT_A"), has("MARKER_PROJECT_B")) {
            (true, false) => "A",
            (false, true) => "B",
            other => panic!("expected one marker, found {other:?}"),
        }
    }

    /// #3777: two projects with the same package name, each its own
    /// workspace root, built into one shared target dir (as path-dep apps
    /// share `idealyst-web-<key>`). Without the claim the second build
    /// reuses the first one's units; with it each gets its own code.
    #[test]
    fn regression_same_named_apps_shared_a_web_build_3777() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
        same_named_app(&a, "MARKER_PROJECT_A");
        same_named_app(&b, "MARKER_PROJECT_B");

        // The collision itself: cargo hashes each root package by its path
        // relative to its workspace root, so B's build finds A's units
        // fresh. If this stops holding, cargo no longer collides and the
        // owner record is a cost with no benefit.
        let control = tmp.path().join("control-target");
        cargo_build(&a, &control);
        cargo_build(&b, &control);
        assert_eq!(built_marker(&control), "A", "cargo reused project A's units for project B");

        let target = tmp.path().join("target");
        for (project, want) in [(&a, "A"), (&b, "B"), (&a, "A")] {
            let project = project.canonicalize().unwrap();
            let (_claim, _) = claim(&target, "dup-app", &project, || {
                clean_app_units(&project, &target, "dup-app", "wasm32-unknown-unknown", false, None)
            })
            .unwrap();
            cargo_build(&project, &target);
            assert_eq!(built_marker(&target), want, "built {}", project.display());
        }
    }

    #[test]
    fn a_failed_clean_records_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("target");
        let a = tmp.path().join("a");
        assert!(claim(&target, "app", &a, || bail!("no")).is_err());
        assert_eq!(owner(&target, "app", &a).unwrap(), Owner::Unknown);
    }
}
