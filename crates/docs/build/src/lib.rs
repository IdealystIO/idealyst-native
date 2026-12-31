//! Reads a docs crate from source: its `docs.toml`, its declarative pages, its
//! examples, and the SDK it documents. Nothing in the crate is compiled first.
//!
//! ```text
//! docs.toml ─┐
//! pages/*.rs ├─ read() ─▶ Docs ─ check ─▶ emit() ─▶ OUT_DIR/docs.rs
//! examples/  │
//! ../src     ┘
//! ```
//!
//! A docs crate's `build.rs` is one line, [`generate`]. The site, its sidebar,
//! contents list and search are drawn from what it writes, so a page author
//! writes none of them. Every rule a page must follow is checked here, and a
//! broken page fails the build with its file and line.
//!
//! [`export`] writes the same pages as the guides an MCP client reads.

mod api;
mod dedent;
mod emit;
pub mod export;
mod manifest;
mod markdown;
mod page;

use std::path::{Path, PathBuf};

pub use api::{ApiEntry, ApiMember};
pub use manifest::{Kind, Manifest, PageEntry};
pub use markdown::{plain_text, Link};
pub use page::{Block, Page, PLATFORMS};

/// One thing wrong with a docs crate, at a place in its source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub file: PathBuf,
    /// 1-based.
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.file.display(), self.line, self.message)
    }
}

/// The SDK a docs crate documents, as `Install` names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sdk {
    pub name: String,
    /// The version requirement a reader writes: the major, or `0.minor`.
    pub version: String,
}

/// A docs crate, read and checked.
#[derive(Clone, Debug)]
pub struct Docs {
    pub manifest: Manifest,
    pub sdk: Option<Sdk>,
    pub pages: Vec<Page>,
    /// Every file that was read: a change to one means reading again.
    pub files: Vec<PathBuf>,
}

/// Reads and checks the docs crate at `dir`. The error holds every problem
/// found, not only the first.
pub fn read(dir: &Path) -> Result<Docs, Vec<Problem>> {
    let mut problems = Vec::new();
    let mut files = Vec::new();
    let Some(manifest) = manifest::read(dir, &mut files, &mut problems) else { return Err(problems) };
    let source = manifest.sdk.as_ref().and_then(|sdk| {
        let parts: Vec<PathBuf> = manifest.sdk_parts.iter().map(|part| dir.join(part)).collect();
        let read = api::Source::read(&dir.join(sdk), &parts, &mut files);
        if let Err(message) = &read {
            problems.push(Problem { file: dir.join("docs.toml"), line: 1, message: message.clone() });
        }
        read.ok()
    });
    let pages = page::read_all(dir, &manifest, source.as_ref(), &mut files, &mut problems);
    if !problems.is_empty() {
        return Err(problems);
    }
    files.sort();
    files.dedup();
    Ok(Docs { sdk: source.map(|s| s.sdk), manifest, pages, files })
}

/// The whole of a docs crate's `build.rs`: reads the crate and writes
/// `OUT_DIR/docs.rs`, which `docs_kit::include_docs!()` includes.
///
/// # Panics
///
/// With every problem found, one `file:line: message` per line, which fails
/// the build.
pub fn generate() {
    let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("generate() runs in a build.rs"));
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("generate() runs in a build.rs"));
    // Before the read, so that fixing a broken page runs the build again.
    println!("cargo:rerun-if-changed=docs.toml");
    println!("cargo:rerun-if-changed=src");
    let docs = read(&dir).unwrap_or_else(|problems| {
        let list: Vec<String> = problems.iter().map(Problem::to_string).collect();
        panic!("the docs have {} problem(s):\n{}", list.len(), list.join("\n"));
    });
    for file in &docs.files {
        println!("cargo:rerun-if-changed={}", file.display());
    }
    std::fs::write(out.join("docs.rs"), emit::docs_rs(&docs)).expect("OUT_DIR is writable");
}
