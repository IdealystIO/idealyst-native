//! Pages to the guides an MCP client reads.
//!
//! A page that names a `guide` in its `docs.toml` is the only source of that
//! guide's text: `cargo run -p docs-build -- export` writes the file, and a
//! test fails when it no longer matches its pages.

use std::fmt::Write;
use std::path::{Path, PathBuf};

use crate::markdown;
use crate::page::PLATFORMS;
use crate::{read, Block, Docs, Page, Problem};

/// Where a guide file goes, from the repository's root.
pub const GUIDES: &str = "crates/mcp/catalog/guides";

/// One guide file, as its pages say it should be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guide {
    pub name: String,
    pub text: String,
}

impl Guide {
    /// The guide's file in the repository at `root`.
    pub fn file(&self, root: &Path) -> PathBuf {
        root.join(GUIDES).join(&self.name).with_extension("md")
    }
}

/// Every guide the docs crates of the repository at `root` write.
pub fn guides(root: &Path) -> Result<Vec<Guide>, Vec<Problem>> {
    let mut dirs = Vec::new();
    for top in ["crates", "websites"] {
        docs_crates(&root.join(top), &mut dirs);
    }
    dirs.sort();
    let mut crates = Vec::new();
    let mut problems = Vec::new();
    for dir in dirs {
        match read(&dir) {
            Ok(docs) => crates.push((dir.strip_prefix(root).unwrap_or(&dir).to_path_buf(), docs)),
            Err(found) => problems.extend(found),
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    Ok(from_crates(&crates))
}

/// The guides that differ from the files in the repository at `root`.
pub fn stale<'a>(root: &Path, guides: &'a [Guide]) -> Vec<&'a Guide> {
    guides.iter().filter(|g| std::fs::read_to_string(g.file(root)).ok().as_deref() != Some(&g.text)).collect()
}

/// The folders under `dir` that hold a `docs.toml`.
fn docs_crates(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !entry.file_type().is_ok_and(|t| t.is_dir()) || name.starts_with('.') || name == "target" {
            continue;
        }
        let path = entry.path();
        if path.join("docs.toml").is_file() {
            found.push(path);
        } else {
            docs_crates(&path, found);
        }
    }
}

/// The guides of docs crates already read, each with its folder's name. Pages
/// that name the same guide are joined in reading order.
pub fn from_crates(crates: &[(PathBuf, Docs)]) -> Vec<Guide> {
    let pages: Vec<(&PathBuf, &Docs, &Page)> =
        crates.iter().flat_map(|(dir, docs)| docs.pages.iter().map(move |p| (dir, docs, p))).collect();
    let mut names: Vec<&String> = pages.iter().filter_map(|(.., p)| p.entry.guide.as_ref()).collect();
    names.sort();
    names.dedup();
    let guide_of = |href: &str| {
        let path = href.split('#').next().unwrap_or(href);
        pages.iter().find(|(.., p)| p.route == path).and_then(|(.., p)| p.entry.guide.clone())
    };
    let guide = |name: &String| {
        let parts: Vec<_> = pages.iter().filter(|(.., p)| p.entry.guide.as_ref() == Some(name)).collect();
        let mut text = front_matter(&parts.iter().map(|(.., p)| *p).collect::<Vec<_>>(), parts[0].0);
        for (_, docs, page) in &parts {
            let writer = Writer { docs, name, guide_of: &guide_of };
            let _ = write!(text, "\n# {}\n\n{}\n", page.title, page.summary);
            writer.blocks(&page.blocks, 2, &mut text);
        }
        Guide { name: name.clone(), text }
    };
    names.into_iter().map(guide).collect()
}

/// The header `crates/mcp/catalog/build.rs` reads. It skips `#` lines, so the
/// note stays out of the guide an agent sees.
fn front_matter(pages: &[&Page], dir: &Path) -> String {
    let entry = |f: fn(&crate::PageEntry) -> bool| pages.iter().map(|p| &p.entry).find(|e| f(e));
    let title = entry(|e| e.guide_title.is_some()).and_then(|e| e.guide_title.clone());
    let mut out = format!(
        "+++\n# generated from {}/src/pages by `cargo run -p docs-build -- export`\ntitle = {:?}\n",
        dir.display(),
        title.unwrap_or_else(|| pages[0].title.clone()),
    );
    if let Some(order) = entry(|e| e.guide_order.is_some()).and_then(|e| e.guide_order) {
        let _ = writeln!(out, "order = {order}");
    }
    if let Some(e) = entry(|e| !e.tags.is_empty()) {
        // One line: the guide reader takes a list no other way.
        let _ = writeln!(out, "tags = {:?}", e.tags);
    }
    out + "+++\n"
}

struct Writer<'a> {
    docs: &'a Docs,
    /// The guide being written.
    name: &'a str,
    /// The guide that holds the page at an address.
    guide_of: &'a dyn Fn(&str) -> Option<String>,
}

impl Writer<'_> {
    fn blocks(&self, blocks: &[Block], level: usize, out: &mut String) {
        for block in blocks {
            self.block(block, level, out);
        }
    }

    /// One block, after a blank line. `level` is the heading a section here
    /// takes.
    fn block(&self, block: &Block, level: usize, out: &mut String) {
        let text = match block {
            Block::Section { title, blocks, .. } => {
                let _ = write!(out, "\n{} {title}\n", "#".repeat(level));
                return self.blocks(blocks, level + 1, out);
            }
            Block::Prose(md) => self.prose(md),
            Block::Example { file } | Block::Code { file } => fence("rust", &self.source(file)),
            Block::Figure { alt } => alt.clone(),
            Block::Platforms(how) => {
                let mut table = String::from("| Platform | How |\n|---|---|");
                for ((_, name), how) in PLATFORMS.iter().zip(how) {
                    let how = how.as_deref().unwrap_or("Not supported").replace('|', "\\|");
                    let _ = write!(table, "\n| {name} | {how} |");
                }
                table
            }
            Block::Install { register } => self.install(register.as_deref()),
            Block::Api(names) => {
                for name in names {
                    self.api(name, level, out);
                }
                return;
            }
            Block::Note { kind, blocks } => {
                let mut inner = String::new();
                self.blocks(blocks, level, &mut inner);
                let label = if kind == "warning" { "**Warning.** " } else { "" };
                let inner = format!("{label}{}", inner.trim());
                inner.lines().map(|l| format!("> {l}").trim_end().to_string()).collect::<Vec<_>>().join("\n")
            }
            // Drawn by the site alone. A page says the same in its prose.
            Block::Other(_) => return,
        };
        let _ = write!(out, "\n{}\n", text.trim());
    }

    fn install(&self, register: Option<&str>) -> String {
        let sdk = self.docs.sdk.as_ref().expect("a page with Install has an sdk: the reader checks it");
        let line = format!("{} = {{ version = \"{}\", registry = \"idealyst\" }}", sdk.name, sdk.version);
        let toml = fence("toml", &format!("[dependencies]\n{line}"));
        match register {
            Some(register) => format!("{toml}\n\n{}", fence("rust", register)),
            None => toml,
        }
    }

    fn api(&self, name: &str, level: usize, out: &mut String) {
        let mut entries = self.docs.pages.iter().flat_map(|p| &p.api);
        let entry = entries.find(|e| e.name == name).expect("the reader found every item of the page");
        let _ = write!(out, "\n{} {name}\n\n{}\n", "#".repeat(level), fence("rust", &entry.signature));
        if !entry.doc.is_empty() {
            let _ = write!(out, "\n{}\n", entry.doc.trim());
        }
        for (i, member) in entry.members.iter().enumerate() {
            let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
            let doc = if member.doc.is_empty() { String::new() } else { format!(": {}", one_line(&member.doc)) };
            let gap = if i == 0 { "\n" } else { "" };
            let _ = write!(out, "{gap}- `{}`{doc}\n", one_line(&member.signature));
        }
    }

    fn source(&self, file: &str) -> String {
        let mut sources = self.docs.pages.iter().flat_map(|p| &p.sources);
        let (_, path) = sources.find(|(f, _)| f == file).expect("the reader found every example of the page");
        std::fs::read_to_string(path).unwrap_or_default()
    }

    /// Prose with its links to other pages turned into links to their guides.
    /// One to a page without a guide, or to this guide, keeps its words only.
    fn prose(&self, md: &str) -> String {
        markdown::map_links(md, |href, label| {
            if !href.starts_with('/') && !href.starts_with('#') {
                return None;
            }
            Some(match (self.guide_of)(href) {
                Some(guide) if guide != self.name => format!("[[{guide}]]"),
                _ => label.to_string(),
            })
        })
    }
}

/// A code fence longer than any run of backticks inside it.
fn fence(lang: &str, code: &str) -> String {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let marks = "`".repeat(longest.max(2) + 1);
    format!("{marks}{lang}\n{}\n{marks}", code.trim_end())
}
