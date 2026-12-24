//! `idealyst init` — scaffold a project or library into the current
//! (existing, possibly non-empty) directory.
//!
//! Mirrors `cargo init`: useful when you've already `mkdir`'d a
//! directory and want to fill it. Files the scaffold doesn't write are
//! left alone. If any file it would write already exists it writes nothing
//! and lists them all, unless `--force`.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::scaffold_template::{self, Kind, ScaffoldFile};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Scaffold a library (External-primitive extension) instead of
    /// a project. Mirrors `cargo init --lib`.
    #[arg(long)]
    pub lib: bool,

    /// Cargo package name. Defaults to the current directory's name.
    /// Required if the dir's name isn't a valid Cargo package name.
    #[arg(long)]
    pub name: Option<String>,

    /// Reverse-DNS bundle identifier. Project-only. Defaults to
    /// `com.example.<name-with-underscores>`.
    #[arg(long)]
    pub bundle_id: Option<String>,

    /// Replace existing files that the scaffold writes (Cargo.toml,
    /// src/main.rs, ...). Without this, `init` writes nothing if any of
    /// them exists, and lists them. Other files are never touched.
    #[arg(long)]
    pub force: bool,
}

pub fn run(args: Args) -> Result<()> {
    let dir = std::env::current_dir().context("read current dir")?;
    let name = match args.name {
        Some(n) => n,
        None => derive_name_from_dir(&dir)?,
    };
    crate::cmd::new::validate_name_pub(&name)?;

    let kind = if args.lib { Kind::Library } else { Kind::Project };

    let source = crate::framework_source::resolve(&dir)?;
    let files = scaffold_template::files(&name, kind, &source, args.bundle_id.as_deref());
    // Every path is checked before the first write, so a refused run leaves
    // the directory as it found it.
    check_targets(&dir, &files, args.force)?;
    scaffold_template::write_files(&dir, &files)?;

    eprintln!(
        "[idealyst init] scaffolded {} ({}) into {}",
        name,
        crate::cmd::new::kind_label(kind),
        dir.display(),
    );
    crate::cmd::new::print_next_steps(&name, kind);
    Ok(())
}

fn derive_name_from_dir(dir: &PathBuf) -> Result<String> {
    let basename = dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow::anyhow!(
            "couldn't derive a project name from {} — pass --name explicitly",
            dir.display(),
        ))?;
    Ok(basename.to_string())
}

/// What stands in the way of writing one scaffold file.
enum Obstacle {
    /// A file is there. `--force` replaces it.
    Existing,
    /// The write would fail, or land outside the directory. `--force`
    /// doesn't help.
    Blocked { at: PathBuf, why: &'static str },
}

fn obstacle(dir: &Path, rel: &Path, force: bool) -> Result<Option<Obstacle>> {
    let blocked = |at: &Path, why| Ok(Some(Obstacle::Blocked { at: at.to_path_buf(), why }));
    let mut parents: Vec<&Path> = rel
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
        .collect();
    parents.reverse();
    for parent in parents.into_iter().chain([rel]) {
        let path = dir.join(parent);
        // `symlink_metadata` sees a dangling link, which `exists` reports as
        // absent and `fs::write` would follow.
        match std::fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).with_context(|| format!("inspect {}", path.display())),
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            return blocked(parent, "is a symlink that leads nowhere");
        };
        if parent != rel {
            if !meta.is_dir() {
                return blocked(parent, "is a file where a directory is needed");
            }
        } else if meta.is_dir() {
            return blocked(parent, "is a directory where a file is needed");
        } else if force && meta.permissions().readonly() {
            return blocked(parent, "is read-only");
        }
    }
    Ok(Some(Obstacle::Existing))
}

/// Refuse, naming every path in the way, unless all of `files` can be
/// written under `dir`.
fn check_targets(dir: &Path, files: &[ScaffoldFile], force: bool) -> Result<()> {
    let mut existing = Vec::new();
    // A set: one file standing where a directory goes blocks every path
    // under it.
    let mut blocked = BTreeSet::new();
    for file in files {
        match obstacle(dir, Path::new(file.path), force)? {
            Some(Obstacle::Existing) if !force => existing.push(format!("  {}", file.path)),
            Some(Obstacle::Blocked { at, why }) => {
                blocked.insert(format!("  {} {why}", at.display()));
            }
            _ => {}
        }
    }

    let mut problems = Vec::new();
    if !blocked.is_empty() {
        problems.push(format!(
            "these paths are in the way, with or without --force:\n{}\n\nMove them and run \
             `idealyst init` again.",
            blocked.into_iter().collect::<Vec<_>>().join("\n")
        ));
    }
    if !existing.is_empty() {
        problems.push(format!(
            "refusing to overwrite existing files:\n{}\n\nMove them out of the way, or pass \
             --force to replace them.",
            existing.join("\n")
        ));
    }
    if problems.is_empty() {
        return Ok(());
    }
    anyhow::bail!("nothing was written to {}: {}", dir.display(), problems.join("\n\n"));
}
