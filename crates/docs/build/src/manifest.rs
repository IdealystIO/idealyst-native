//! `docs.toml`: what a docs crate is about, and its pages in reading order.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::Problem;

/// What a docs crate documents. An SDK's first page has required parts
/// (`Install`, `Platforms`, `Api`, limits); a core page does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Core,
    Sdk,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub title: String,
    /// The sidebar group.
    pub group: String,
    pub kind: Kind,
    /// The documented crate's directory, relative to the docs crate.
    pub sdk: Option<PathBuf>,
    /// Other crates whose items the SDK re-exports, for `Api`. Relative like
    /// `sdk`, as in `sdk_parts = ["../core"]`.
    #[serde(default)]
    pub sdk_parts: Vec<PathBuf>,
    /// The start of every page's address.
    pub path: String,
    #[serde(rename = "page", default)]
    pub pages: Vec<PageEntry>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PageEntry {
    /// `pages::overview::StoragePage`, from the crate root.
    pub component: String,
    /// Joined to [`Manifest::path`]. Empty for the first page.
    #[serde(default)]
    pub slug: String,
    /// The MCP guide this page is written to.
    pub guide: Option<String>,
    pub guide_title: Option<String>,
    pub guide_order: Option<i64>,
    #[serde(default)]
    pub tags: Vec<String>,
}

impl Manifest {
    /// `entry`'s address on the site.
    pub fn route(&self, entry: &PageEntry) -> String {
        let base = self.path.trim_end_matches('/');
        match entry.slug.as_str() {
            "" => base.to_string(),
            slug => format!("{base}/{slug}"),
        }
    }
}

pub(crate) fn read(dir: &Path, files: &mut Vec<PathBuf>, problems: &mut Vec<Problem>) -> Option<Manifest> {
    let file = dir.join("docs.toml");
    let mut problem = |line, message: String| problems.push(Problem { file: file.clone(), line, message });
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) => {
            problem(1, format!("can't be read: {e}"));
            return None;
        }
    };
    files.push(file.clone());
    let manifest: Manifest = match toml::from_str(&text) {
        Ok(m) => m,
        Err(e) => {
            let at = e.span().map_or(0, |s| s.start);
            problem(text[..at].matches('\n').count() + 1, e.message().to_string());
            return None;
        }
    };
    if manifest.pages.is_empty() {
        problem(1, "lists no [[page]]".into());
    }
    if !manifest.path.starts_with('/') {
        problem(1, format!("path = {:?} has to start with /", manifest.path));
    }
    if manifest.kind == Kind::Sdk && manifest.sdk.is_none() {
        problem(1, "kind = \"sdk\" needs sdk = \"<path to the crate>\"".into());
    }
    let mut seen: Vec<String> = Vec::new();
    for entry in &manifest.pages {
        let route = manifest.route(entry);
        if seen.contains(&route) {
            problem(1, format!("two pages have the address {route}"));
        }
        seen.push(route);
    }
    Some(manifest)
}
