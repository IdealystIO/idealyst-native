//! A page file to a checked [`Page`].
//!
//! The page is lowered exactly as `#[component(declarative)]` lowers it, so a
//! page this reader accepts is one the macro accepts. The lowered form is data
//! with no positions in it; [`Calls`] pairs each placed component with the line
//! it is written on, so a problem can name one.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use proc_macro2::{Delimiter, TokenStream, TokenTree};
use serde_json::Value as Json;

use crate::api::{ApiEntry, Source};
use crate::manifest::{Kind, Manifest, PageEntry};
use crate::markdown::{self, Link};
use crate::Problem;

/// The platforms a page's `Platforms` can name: its prop, and the name a
/// reader sees.
pub const PLATFORMS: [(&str, &str); 6] = [
    ("web", "Web"),
    ("ios", "iOS"),
    ("android", "Android"),
    ("macos", "macOS"),
    ("windows", "Windows"),
    ("linux", "Linux"),
];

/// Fence languages that are Rust to a reader. An example file is the only
/// place Rust may come from, so these fail the build (an unnamed fence too: it
/// can't be told apart from Rust that nobody compiled).
const RUST_FENCES: [&str; 3] = ["rust", "rs", ""];

/// A page, read and checked.
#[derive(Clone, Debug)]
pub struct Page {
    pub entry: PageEntry,
    pub route: String,
    pub title: String,
    pub summary: String,
    pub blocks: Vec<Block>,
    /// `(section id, title)`, in order.
    pub headings: Vec<(String, String)>,
    /// The page's words, for search.
    pub search: String,
    /// `(file stem, absolute path)` of every example the page shows.
    pub sources: Vec<(String, PathBuf)>,
    pub api: Vec<ApiEntry>,
    /// The platforms `Platforms` gives a mechanism for. `None` without one.
    pub platforms: Option<Vec<&'static str>>,
    /// Links to other pages of the site.
    pub links: Vec<Link>,
}

/// One part of a page. The markdown export writes these; the site draws the
/// component they came from.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Section { id: String, title: String, blocks: Vec<Block> },
    Prose(String),
    Example { file: String },
    Code { file: String },
    Figure { alt: String },
    /// In [`PLATFORMS`]' order.
    Platforms(Vec<Option<String>>),
    Install { register: Option<String> },
    Api(Vec<String>),
    Note { kind: String, blocks: Vec<Block> },
    /// A component that isn't the kit's, placed straight in the page.
    Other(String),
}

/// Where each component is placed: name → the line of every placement, in
/// the order they are written, with the line of each prop.
#[derive(Default)]
struct Calls {
    by_name: HashMap<String, Vec<Call>>,
    next: HashMap<String, usize>,
}

struct Call {
    line: usize,
    props: HashMap<String, usize>,
}

impl Calls {
    fn read(tokens: TokenStream) -> Self {
        let mut calls = Self::default();
        calls.walk(tokens);
        calls
    }

    fn walk(&mut self, tokens: TokenStream) {
        let tokens: Vec<TokenTree> = tokens.into_iter().collect();
        for (i, token) in tokens.iter().enumerate() {
            let TokenTree::Group(group) = token else { continue };
            if group.delimiter() == Delimiter::Parenthesis {
                if let Some(TokenTree::Ident(name)) = i.checked_sub(1).and_then(|p| tokens.get(p)) {
                    let props = prop_lines(group.stream());
                    let call = Call { line: name.span().start().line, props };
                    self.by_name.entry(name.to_string()).or_default().push(call);
                }
            }
            self.walk(group.stream());
        }
    }

    /// The next placement of `name`, in document order.
    fn take(&mut self, name: &str) -> Option<&Call> {
        let at = self.next.entry(name.to_string()).or_default();
        *at += 1;
        self.by_name.get(name)?.get(*at - 1)
    }
}

/// `name = value` pairs of an argument list: each name to the line its value
/// starts on.
fn prop_lines(args: TokenStream) -> HashMap<String, usize> {
    let tokens: Vec<TokenTree> = args.into_iter().collect();
    let mut out = HashMap::new();
    for w in tokens.windows(3) {
        if let [TokenTree::Ident(name), TokenTree::Punct(eq), value] = w {
            if eq.as_char() == '=' {
                out.insert(name.to_string(), value.span().start().line);
            }
        }
    }
    out
}

/// `pages::overview::StoragePage` to its file and its name.
fn locate(dir: &Path, component: &str) -> Option<(PathBuf, String)> {
    let mut parts: Vec<&str> = component.split("::").collect();
    let name = parts.pop()?.to_string();
    let base = parts.iter().fold(dir.join("src"), |p, part| p.join(part));
    let flat = base.with_extension("rs");
    let nested = base.join("mod.rs");
    [flat, nested].into_iter().find(|f| f.is_file()).map(|f| (f, name))
}

/// Every fn a source file defines at its top level.
fn functions(file: &syn::File) -> impl Iterator<Item = &syn::ItemFn> {
    file.items.iter().filter_map(|item| match item {
        syn::Item::Fn(f) => Some(f),
        _ => None,
    })
}

fn is_declarative(f: &syn::ItemFn) -> bool {
    f.attrs.iter().any(|a| {
        a.path().segments.last().is_some_and(|s| s.ident == "component")
            && matches!(&a.meta, syn::Meta::List(l) if l.tokens.to_string().split(',').any(|t| t.trim() == "declarative"))
    })
}

pub(crate) fn read_all(
    dir: &Path,
    manifest: &Manifest,
    source: Option<&Source>,
    files: &mut Vec<PathBuf>,
    problems: &mut Vec<Problem>,
) -> Vec<Page> {
    let mut pages: Vec<(Page, PathBuf, Vec<usize>)> = Vec::new();
    for (i, entry) in manifest.pages.iter().enumerate() {
        let Some((file, name)) = locate(dir, &entry.component) else {
            problems.push(Problem {
                file: dir.join("docs.toml"),
                line: 1,
                message: format!("no file for the page {:?}: expected it under src/", entry.component),
            });
            continue;
        };
        files.push(file.clone());
        let mut reader = Reader { dir, file: file.clone(), source, files, problems, link_lines: Vec::new() };
        let page = reader.page(manifest, entry, &name, i == 0);
        let lines = reader.link_lines;
        pages.extend(page.map(|p| (p, file, lines)));
    }
    check_links(manifest, &pages, problems);
    pages.into_iter().map(|(page, ..)| page).collect()
}

/// Every link into this crate's own pages has to land. A link to another
/// crate's page can't be checked here; the site checks those, because only it
/// has every crate (`docs_kit::broken_links`).
fn check_links(manifest: &Manifest, pages: &[(Page, PathBuf, Vec<usize>)], problems: &mut Vec<Problem>) {
    let own = format!("{}/", manifest.path.trim_end_matches('/'));
    for (page, file, lines) in pages {
        for (link, line) in page.links.iter().zip(lines) {
            let (path, anchor) = link.href.split_once('#').map_or((link.href.as_str(), None), |(p, a)| (p, Some(a)));
            let path = if path.is_empty() { page.route.as_str() } else { path };
            if !format!("{path}/").starts_with(&own) {
                continue;
            }
            let target = pages.iter().map(|(p, ..)| p).find(|p| p.route == path);
            // A page that couldn't be read has its own problem already.
            let listed = manifest.pages.iter().any(|entry| manifest.route(entry) == path);
            let wrong = match (target, anchor) {
                (None, _) if listed => continue,
                (None, _) => format!("links to {path}, and there is no such page"),
                (Some(p), Some(a)) if !p.headings.iter().any(|(id, _)| id == a) => {
                    format!("links to #{a}, and {} has no section with that id", p.route)
                }
                _ => continue,
            };
            problems.push(Problem { file: file.clone(), line: *line, message: wrong });
        }
    }
}

struct Reader<'a> {
    dir: &'a Path,
    file: PathBuf,
    source: Option<&'a Source>,
    files: &'a mut Vec<PathBuf>,
    problems: &'a mut Vec<Problem>,
    /// The line of each of the page's links, beside [`Page::links`].
    link_lines: Vec<usize>,
}

/// What the walk over a page's nodes gathers.
struct Gathered {
    calls: Calls,
    headings: Vec<(String, String)>,
    search: Vec<String>,
    sources: Vec<(String, PathBuf)>,
    api: Vec<ApiEntry>,
    platforms: Option<Vec<&'static str>>,
    links: Vec<Link>,
    /// The kit components placed, for the first page's required parts.
    placed: HashSet<&'static str>,
}

impl Reader<'_> {
    fn problem(&mut self, line: usize, message: impl Into<String>) {
        self.problems.push(Problem { file: self.file.clone(), line, message: message.into() });
    }

    fn page(&mut self, manifest: &Manifest, entry: &PageEntry, name: &str, first: bool) -> Option<Page> {
        let text = std::fs::read_to_string(&self.file).ok()?;
        let parsed = match syn::parse_file(&text) {
            Ok(f) => f,
            Err(e) => {
                self.problem(e.span().start().line, format!("doesn't parse: {e}"));
                return None;
            }
        };
        let Some(item) = functions(&parsed).find(|f| f.sig.ident == name) else {
            self.problem(1, format!("has no fn {name}, which docs.toml names"));
            return None;
        };
        let at = item.sig.ident.span().start().line;
        if !is_declarative(item) {
            self.problem(at, format!("{name} has to be #[component(declarative)]"));
            return None;
        }
        let lowered = match runtime_macros_declarative::lower_component(item, &[]) {
            Ok(l) => l.definition,
            Err(reasons) => {
                for r in reasons {
                    self.problem(r.span.start().line, format!("{}: {}", r.at, r.message));
                }
                return None;
            }
        };
        let body = lowered["body"].as_array().map(Vec::as_slice).unwrap_or_default();
        let [root] = body else {
            self.problem(at, "a page is one DocPage(…) { … }");
            return None;
        };
        if root["c"] != "DocPage" {
            self.problem(at, format!("a page's top node is DocPage, not {}", root["c"]));
            return None;
        }
        let mut g = Gathered {
            calls: Calls::read(quote_block(item)),
            headings: Vec::new(),
            search: Vec::new(),
            sources: Vec::new(),
            api: Vec::new(),
            platforms: None,
            links: Vec::new(),
            placed: HashSet::new(),
        };
        g.calls.take("DocPage");
        let title = self.required(root, "title", at, "DocPage");
        let summary = self.required(root, "summary", at, "DocPage");
        let blocks = self.blocks(root, &mut g);
        if first && manifest.kind == Kind::Sdk {
            self.required_parts(&g, at);
        }
        Some(Page {
            route: manifest.route(entry),
            entry: entry.clone(),
            title,
            summary,
            blocks,
            headings: g.headings,
            search: g.search.join(" "),
            sources: g.sources,
            api: g.api,
            platforms: g.platforms,
            links: g.links,
        })
    }

    /// The parts an SDK's first page has to have.
    fn required_parts(&mut self, g: &Gathered, line: usize) {
        for part in ["Install", "Platforms", "Api"] {
            if !g.placed.contains(part) {
                self.problem(line, format!("an SDK's first page needs {part}(…)"));
            }
        }
        if !g.placed.contains("Example") && !g.placed.contains("Code") {
            self.problem(line, "an SDK's first page needs an Example(…) or a Code(…)");
        }
        if !g.headings.iter().any(|(id, _)| id == "limits") {
            self.problem(line, "an SDK's first page needs a Section with id = \"limits\"");
        }
    }

    /// A text prop written as a literal. `None` when it isn't set.
    fn text(&mut self, node: &Json, prop: &str, line: usize) -> Option<String> {
        let value = node["props"].get(prop)?;
        let text = value["text"].as_str().map(str::to_string);
        if text.is_none() {
            self.problem(line, format!("{}: {prop} has to be written out as text", node["c"].as_str().unwrap_or("")));
        }
        text
    }

    fn required(&mut self, node: &Json, prop: &str, line: usize, component: &str) -> String {
        let text = self.text(node, prop, line).unwrap_or_default();
        if text.trim().is_empty() && (node["props"].get(prop).is_none() || node["props"][prop]["text"].is_string()) {
            self.problem(line, format!("{component} needs {prop} = \"…\""));
        }
        text
    }

    fn blocks(&mut self, parent: &Json, g: &mut Gathered) -> Vec<Block> {
        let children = parent["children"].as_array().cloned().unwrap_or_default();
        children.iter().filter_map(|node| self.block(node, g)).collect()
    }

    fn block(&mut self, node: &Json, g: &mut Gathered) -> Option<Block> {
        let Some(name) = node["c"].as_str() else {
            self.problem(1, "a page can't hold `if`, `match` or `for`: put them in a component and place that");
            return None;
        };
        let (line, props) = match g.calls.take(name) {
            Some(call) => (call.line, call.props.clone()),
            None => (1, HashMap::new()),
        };
        Some(match name {
            "Section" => {
                g.placed.insert("Section");
                let id = self.required(node, "id", line, name);
                let title = self.required(node, "title", line, name);
                if g.headings.iter().any(|(other, _)| *other == id) {
                    self.problem(line, format!("two sections have the id {id:?}"));
                }
                g.headings.push((id.clone(), title.clone()));
                g.search.push(title.clone());
                let blocks = self.blocks(node, g);
                Block::Section { id, title, blocks }
            }
            "Prose" => {
                let md = self.required(node, "md", line, name);
                self.prose(&md, props.get("md").copied().unwrap_or(line), g);
                Block::Prose(md)
            }
            "Example" => {
                g.placed.insert("Example");
                let file = self.example_file(node, line, name, g)?;
                self.placed_in_example(node, &file, line, g);
                Block::Example { file }
            }
            "Code" => {
                g.placed.insert("Code");
                Block::Code { file: self.example_file(node, line, name, g)? }
            }
            "Figure" => {
                let alt = self.required(node, "alt", line, name);
                self.skip(node, g);
                Block::Figure { alt }
            }
            "Platforms" => {
                g.placed.insert("Platforms");
                let how: Vec<Option<String>> = PLATFORMS.iter().map(|(prop, _)| self.text(node, prop, line)).collect();
                if how.iter().all(Option::is_none) {
                    self.problem(line, "Platforms names no platform");
                }
                let set = PLATFORMS.iter().zip(&how).filter(|(_, h)| h.is_some()).map(|((prop, _), _)| *prop);
                g.platforms = Some(set.collect());
                Block::Platforms(how)
            }
            "Install" => {
                g.placed.insert("Install");
                if self.source.is_none() {
                    self.problem(line, "Install needs sdk = \"…\" in docs.toml");
                }
                Block::Install { register: self.text(node, "register", line) }
            }
            "Api" => {
                g.placed.insert("Api");
                let items = self.required(node, "items", line, name);
                Block::Api(self.api(&items, line, g))
            }
            "Note" => {
                let kind = self.text(node, "kind", line).unwrap_or_else(|| "info".into());
                if !["info", "warning"].contains(&kind.as_str()) {
                    self.problem(line, format!("Note's kind is \"info\" or \"warning\", not {kind:?}"));
                }
                let blocks = self.blocks(node, g);
                Block::Note { kind, blocks }
            }
            other => {
                self.skip(node, g);
                Block::Other(other.to_string())
            }
        })
    }

    /// Pass over what is inside a node the reader doesn't look into, so the
    /// placements after it keep their own lines.
    fn skip(&mut self, node: &Json, g: &mut Gathered) {
        for child in node["children"].as_array().into_iter().flatten() {
            if let Some(name) = child["c"].as_str() {
                g.calls.take(name);
            }
            self.skip(child, g);
        }
    }

    fn prose(&mut self, md: &str, line: usize, g: &mut Gathered) {
        let scan = markdown::scan(md);
        for (at, lang) in scan.fences {
            if RUST_FENCES.contains(&lang.as_str()) {
                let what = if lang.is_empty() { "a code fence with no language" } else { "a rust fence" };
                self.problem(
                    line + at,
                    format!("{what} in Prose: Rust a reader sees comes from src/examples, with Example or Code"),
                );
            }
        }
        for link in scan.links {
            if link.href.starts_with('/') || link.href.starts_with('#') {
                self.link_lines.push(line + link.line);
                g.links.push(link);
            }
        }
        g.search.push(markdown::plain_text(md));
    }

    /// The example file a node names, read into the page's sources.
    fn example_file(&mut self, node: &Json, line: usize, component: &str, g: &mut Gathered) -> Option<String> {
        let file = self.required(node, "file", line, component);
        if file.is_empty() {
            return None;
        }
        let path = self.dir.join("src/examples").join(&file).with_extension("rs");
        if !path.is_file() {
            self.problem(line, format!("there is no src/examples/{file}.rs"));
            return None;
        }
        if !g.sources.iter().any(|(f, _)| *f == file) {
            self.files.push(path.clone());
            g.sources.push((file.clone(), path));
        }
        Some(file)
    }

    /// The source under a live example has to be the running component's own
    /// file, or a reader copies something else than what they tried.
    fn placed_in_example(&mut self, node: &Json, file: &str, line: usize, g: &mut Gathered) {
        let children = node["children"].as_array().map(Vec::as_slice).unwrap_or_default();
        let placed: Vec<&str> = children.iter().filter_map(|c| c["c"].as_str()).collect();
        self.skip(node, g);
        let [name] = placed[..] else {
            self.problem(line, "Example holds one component");
            return;
        };
        let path = self.dir.join("src/examples").join(file).with_extension("rs");
        let defined = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| syn::parse_file(&text).ok())
            .is_some_and(|f| functions(&f).any(|f| f.sig.ident == name));
        if !defined {
            self.problem(line, format!("Example shows {file}.rs, which doesn't define {name}"));
        }
    }

    fn api(&mut self, items: &str, line: usize, g: &mut Gathered) -> Vec<String> {
        let Some(source) = self.source else {
            self.problem(line, "Api needs sdk = \"…\" in docs.toml");
            return Vec::new();
        };
        let names: Vec<String> = items.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect();
        for name in &names {
            match source.item(name) {
                Ok(entry) => {
                    g.search.push(entry.name.clone());
                    g.search.extend(entry.members.iter().map(|m| m.name.clone()));
                    g.api.push(entry);
                }
                Err(message) => self.problem(line, message),
            }
        }
        names
    }
}

/// The tokens of a fn's body, spans kept.
fn quote_block(item: &syn::ItemFn) -> TokenStream {
    item.block
        .stmts
        .iter()
        .filter_map(|stmt| match stmt {
            syn::Stmt::Macro(m) => Some(m.mac.tokens.clone()),
            syn::Stmt::Expr(syn::Expr::Macro(m), _) => Some(m.mac.tokens.clone()),
            _ => None,
        })
        .collect()
}
