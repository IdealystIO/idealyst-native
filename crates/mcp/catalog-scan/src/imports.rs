//! What a handler's call names, read from the source's `use` items.
//!
//! A `DeclarativeCallsEntry` holds each call as the handler spells it, and
//! the spelling alone doesn't say which function that is: `keep()` may be
//! `actions::save` imported under another name, and `acts::save()` a module
//! imported so. The scan reads the whole module tree, so it follows the
//! imports and re-exports the way rustc does. Where the answer differs from
//! what the spelling says by itself, or is a function nothing marks, the
//! call is rewritten as `=` and the function's full path
//! ([`mcp_catalog::RESOLVED_CALL`]). A call the scan can't follow (into a
//! crate it didn't read, or to a function a macro writes) stays as spelled,
//! and the catalog says it can't tell which function it is unless the
//! spelling names one exactly.

use std::collections::{BTreeSet, HashMap, HashSet};

use proc_macro2::TokenTree;

use crate::cfg::Cfg;
use crate::items::{self, Kind, TokItem};

/// How many imports a path may go through (imports can form a cycle).
const MAX_HOPS: usize = 16;

#[derive(Default)]
struct Names {
    /// Free functions declared here.
    fns: HashSet<String>,
    /// Child modules.
    mods: HashSet<String>,
    /// Name an import gives → the path it names, as written.
    uses: HashMap<String, Vec<String>>,
    /// The paths of `use …::*`, without the `*`.
    globs: Vec<Vec<String>>,
}

/// Every scanned module's names, by module path.
#[derive(Default)]
pub struct Imports {
    modules: HashMap<Vec<String>, Names>,
    crates: BTreeSet<String>,
    /// Per scanned crate, the dependencies its `Cargo.toml` renames: the
    /// name its code writes → the crate's own.
    renames: HashMap<String, HashMap<String, String>>,
}

impl Imports {
    /// Read the names `list` declares in the module `path`.
    pub fn add(&mut self, path: &str, list: &[TokItem], cfg: &Cfg) {
        let path: Vec<String> = path.split("::").map(str::to_string).collect();
        self.module(path, list, cfg);
    }

    fn module(&mut self, path: Vec<String>, list: &[TokItem], cfg: &Cfg) {
        self.crates.insert(path[0].clone());
        if let Some((name, parent)) = path.split_last().filter(|(_, p)| !p.is_empty()) {
            self.modules.entry(parent.to_vec()).or_default().mods.insert(name.clone());
        }
        self.modules.entry(path.clone()).or_default();
        for item in list {
            let mut attrs = item.attrs.clone();
            cfg.expand_cfg_attr(&mut attrs);
            if !cfg.enabled(&attrs) {
                continue;
            }
            match item.kind() {
                Kind::Mod { name, body } => {
                    let mut child = path.clone();
                    child.push(name);
                    match body {
                        Some(g) => self.module(child, &items::split(g.stream()), cfg),
                        // Its file is read as a module of its own.
                        None => {
                            self.modules.entry(path.clone()).or_default().mods.insert(child.pop().unwrap_or_default());
                        }
                    }
                }
                _ => {
                    let names = self.modules.entry(path.clone()).or_default();
                    let mut words = item.rest.iter().filter_map(|t| match t {
                        TokenTree::Ident(i) => Some(i.to_string()),
                        _ => None,
                    });
                    match words.find(|w| !matches!(w.as_str(), "pub" | "const" | "async" | "unsafe" | "extern")).as_deref() {
                        Some("fn") => names.fns.extend(words.next()),
                        Some("use") => {
                            if let Ok(u) = syn::parse2::<syn::ItemUse>(item.tokens()) {
                                let root = if u.leading_colon.is_some() { vec![String::new()] } else { Vec::new() };
                                names.import(&u.tree, root);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// The names `krate`'s code gives dependencies that call themselves
    /// otherwise (`cargo metadata`'s `rename`), as `(name, crate)`.
    pub fn rename(&mut self, krate: &str, renames: &[(String, String)]) {
        self.renames.entry(krate.to_string()).or_default().extend(renames.iter().cloned());
    }

    /// The component `tag`, written in the module `near`, names: its full
    /// path, in the crates' own names. A path into a crate the scan didn't
    /// read is followed as far as the `use` item naming it (a glob of such
    /// a crate says nothing about which crate has the name).
    pub fn component(&self, tag: &str, near: &str) -> Option<String> {
        let near: Vec<String> = near.split("::").map(str::to_string).collect();
        self.path(&near, &[tag.to_string()], 0, true).map(|p| p.join("::"))
    }

    /// The function `call`, written in the module `near`, names: its full
    /// path. `None` when the scanned source doesn't say.
    pub fn resolve(&self, call: &str, near: &str) -> Option<String> {
        let near: Vec<String> = near.split("::").map(str::to_string).collect();
        let path: Vec<String> = call.split("::").map(str::to_string).collect();
        self.path(&near, &path, 0, false).map(|p| p.join("::"))
    }

    /// The crate `name` in code of the crate `at` is in.
    fn crate_named<'a>(&'a self, at: &[String], name: &'a str) -> &'a str {
        self.renames.get(&at[0]).and_then(|r| r.get(name)).map_or(name, String::as_str)
    }

    /// `path` as written in the module `at`. `external`: whether a path out
    /// of the scanned crates is an answer.
    fn path(&self, at: &[String], path: &[String], hops: usize, external: bool) -> Option<Vec<String>> {
        if hops > MAX_HOPS {
            return None;
        }
        let (first, rest) = path.split_first()?;
        match first.as_str() {
            "crate" => self.walk(at[..1].to_vec(), rest, hops, external),
            "self" => self.walk(at.to_vec(), rest, hops, external),
            "super" => {
                let supers = path.iter().take_while(|s| *s == "super").count();
                let up = at.len().checked_sub(supers).filter(|n| *n > 0)?;
                self.walk(at[..up].to_vec(), &path[supers..], hops, external)
            }
            // A leading `::`: a crate by name.
            "" => {
                let (name, rest) = rest.split_first()?;
                self.in_crate(self.crate_named(at, name), rest, hops, external)
            }
            _ => self.walk(at.to_vec(), path, hops, external).or_else(|| {
                // A name declared here is not a crate's.
                let here = self.modules.get(at);
                if rest.is_empty() || here.is_some_and(|n| n.mods.contains(first) || n.uses.contains_key(first)) {
                    return None;
                }
                self.in_crate(self.crate_named(at, first), rest, hops, external)
            }),
        }
    }

    /// `rest` from the root of the crate `name`.
    fn in_crate(&self, name: &str, rest: &[String], hops: usize, external: bool) -> Option<Vec<String>> {
        if self.crates.contains(name) {
            return self.walk(vec![name.to_string()], rest, hops, external);
        }
        (external && !rest.is_empty()).then(|| std::iter::once(name.to_string()).chain(rest.iter().cloned()).collect())
    }

    /// `rest` from inside the module `at`.
    fn walk(&self, mut at: Vec<String>, rest: &[String], hops: usize, external: bool) -> Option<Vec<String>> {
        let (seg, more) = rest.split_first()?;
        let names = self.modules.get(&at)?;
        if more.is_empty() && names.fns.contains(seg) {
            at.push(seg.clone());
            return Some(at);
        }
        if !more.is_empty() && names.mods.contains(seg) {
            at.push(seg.clone());
            return self.walk(at, more, hops, external);
        }
        if let Some(target) = names.uses.get(seg) {
            let full: Vec<String> = target.iter().chain(more).cloned().collect();
            return self.path(&at, &full, hops + 1, external);
        }
        names.globs.iter().find_map(|glob| {
            let full: Vec<String> = glob.iter().chain(rest).cloned().collect();
            self.path(&at, &full, hops + 1, false)
        })
    }
}

impl Names {
    fn import(&mut self, tree: &syn::UseTree, mut prefix: Vec<String>) {
        let ident = |i: &syn::Ident| {
            let s = i.to_string();
            s.strip_prefix("r#").map(str::to_string).unwrap_or(s)
        };
        let mut name = |alias: String, target: Vec<String>| {
            // `use toolkit;` names the crate itself, which resolves as one.
            if alias != "_" && target != [alias.clone()] {
                self.uses.insert(alias, target);
            }
        };
        match tree {
            syn::UseTree::Path(p) => {
                prefix.push(ident(&p.ident));
                self.import(&p.tree, prefix);
            }
            syn::UseTree::Name(n) if n.ident == "self" => {
                if let Some(last) = prefix.last() {
                    name(last.clone(), prefix.clone());
                }
            }
            syn::UseTree::Name(n) => {
                prefix.push(ident(&n.ident));
                name(ident(&n.ident), prefix);
            }
            syn::UseTree::Rename(r) => {
                if r.ident != "self" {
                    prefix.push(ident(&r.ident));
                }
                name(ident(&r.rename), prefix);
            }
            syn::UseTree::Glob(_) => self.globs.push(prefix),
            syn::UseTree::Group(g) => g.items.iter().for_each(|t| self.import(t, prefix.clone())),
        }
    }
}
