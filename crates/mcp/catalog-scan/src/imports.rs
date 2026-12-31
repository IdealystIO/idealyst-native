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

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use proc_macro2::{Delimiter, TokenTree};

use crate::cfg::Cfg;
use crate::items::{self, Kind, TokItem};

/// How many imports a path may go through (imports can form a cycle).
const MAX_HOPS: usize = 16;

#[derive(Debug, Default, Clone)]
struct Names {
    /// Free functions declared here.
    fns: HashSet<String>,
    /// Consts, statics and types declared here, a macro's aside.
    items: HashSet<String>,
    /// Child modules.
    mods: HashSet<String>,
    /// Name an import gives → the path it names, as written.
    uses: HashMap<String, Vec<String>>,
    /// The paths of `use …::*`, without the `*`.
    globs: Vec<Vec<String>>,
    /// The names among these that are `pub`: functions, modules and imports.
    public: HashSet<String>,
    /// How many of the first [`globs`](Self::globs) are `pub`, which are
    /// kept in front.
    public_globs: usize,
}

/// What a path may name.
#[derive(Debug, Clone, Copy, Default)]
struct Want {
    /// Something out of the scanned crates.
    external: bool,
    /// A const or a type, beside a function.
    items: bool,
}

/// Every scanned module's names, by module path.
#[derive(Debug, Default, Clone)]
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
                    if is_public(item) {
                        self.modules.entry(path.clone()).or_default().public.insert(name.clone());
                    }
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
                    let mut keyword = words.find(|w| !matches!(w.as_str(), "pub" | "async" | "unsafe" | "extern"));
                    if keyword.as_deref() == Some("const") {
                        match words.find(|w| !matches!(w.as_str(), "async" | "unsafe" | "extern" | "mut")) {
                            Some(w) if w == "fn" => keyword = Some(w),
                            Some(name) => {
                                names.items.insert(name);
                            }
                            None => {}
                        }
                    }
                    match keyword.as_deref() {
                        Some("static" | "struct" | "enum" | "union" | "type") => {
                            names.items.extend(words.find(|w| w != "mut"));
                        }
                        Some("fn") => {
                            if let Some(name) = words.next() {
                                if is_public(item) {
                                    names.public.insert(name.clone());
                                }
                                names.fns.insert(name);
                            }
                        }
                        Some("use") => {
                            if let Ok(u) = syn::parse2::<syn::ItemUse>(item.tokens()) {
                                let root = if u.leading_colon.is_some() { vec![String::new()] } else { Vec::new() };
                                names.import(&u.tree, root, is_public(item));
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

    /// Add what `other` read: another file or crate.
    pub fn merge(&mut self, other: &Imports) {
        for (path, names) in &other.modules {
            let to = self.modules.entry(path.clone()).or_default();
            to.fns.extend(names.fns.iter().cloned());
            to.items.extend(names.items.iter().cloned());
            to.mods.extend(names.mods.iter().cloned());
            to.uses.extend(names.uses.iter().map(|(k, v)| (k.clone(), v.clone())));
            to.public.extend(names.public.iter().cloned());
            let (public, private) = names.globs.split_at(names.public_globs);
            to.globs.splice(0..0, public.iter().cloned());
            to.public_globs += public.len();
            to.globs.extend(private.iter().cloned());
        }
        self.crates.extend(other.crates.iter().cloned());
        for (krate, renames) in &other.renames {
            self.renames.entry(krate.clone()).or_default().extend(renames.clone());
        }
    }

    /// The functions another crate can name in `krate`, components included:
    /// the path each is declared at → the shortest path that names it.
    pub fn public(&self, krate: &str) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        self.each_public(krate, &mut |spelled, at, names| {
            let mut public: Vec<&String> = names.public.iter().collect();
            public.sort();
            for name in public {
                if let Some(item) = self.walk(at.to_vec(), std::slice::from_ref(name), 0, Want::default()) {
                    out.entry(item.join("::")).or_insert_with(|| format!("{}::{name}", spelled.join("::")));
                }
            }
        });
        out
    }

    /// The shortest path another crate can name the type `name` by, declared
    /// in the module `declared` of `krate`. Types aren't read (a macro makes
    /// many of them), so one in a public module is taken to be public.
    pub fn public_type(&self, krate: &str, declared: &str, name: &str) -> Option<String> {
        let declared: Vec<String> = declared.split("::").map(str::to_string).collect();
        let mut out = None;
        self.each_public(krate, &mut |spelled, at, names| {
            if out.is_some() {
                return;
            }
            let imported = names.public.contains(name).then(|| names.uses.get(name)).flatten().is_some_and(|path| {
                path.split_last().is_some_and(|(last, module)| last == name && self.module_at(at, module, 0).as_ref() == Some(&declared))
            });
            if at == declared.as_slice() || imported {
                out = Some(format!("{}::{name}", spelled.join("::")));
            }
        });
        out
    }

    /// Visit every module of `krate` another crate can name: how it is
    /// spelled, and the module it is.
    fn each_public(&self, krate: &str, visit: &mut dyn FnMut(&[String], &[String], &Names)) {
        let root = vec![krate.to_string()];
        let mut seen: HashSet<Vec<String>> = HashSet::new();
        // The path as spelled, and the module it is. Shorter spellings come
        // first, and what a glob brings in is spelled as the glob's module.
        let mut queue = VecDeque::from([(root.clone(), root)]);
        while let Some((spelled, at)) = queue.pop_front() {
            if !seen.insert(at.clone()) {
                continue;
            }
            let Some(names) = self.modules.get(&at) else { continue };
            for glob in names.globs[..names.public_globs].iter().rev() {
                if let Some(m) = self.module_at(&at, glob, 0) {
                    queue.push_front((spelled.clone(), m));
                }
            }
            visit(&spelled, &at, names);
            let mut public: Vec<&String> = names.public.iter().collect();
            public.sort();
            for name in public {
                let one = std::slice::from_ref(name);
                if self.walk(at.clone(), one, 0, Want::default()).is_none() {
                    if let Some(m) = self.module_at(&at, one, 0) {
                        let mut as_named = spelled.clone();
                        as_named.push(name.clone());
                        queue.push_back((as_named, m));
                    }
                }
            }
        }
    }

    /// Every function read, by the path it is declared at.
    pub fn functions(&self) -> HashSet<String> {
        self.modules.iter().flat_map(|(at, n)| n.fns.iter().map(move |f| format!("{}::{f}", at.join("::")))).collect()
    }

    /// The module `path`, written in the module `at`, names.
    fn module_at(&self, at: &[String], path: &[String], hops: usize) -> Option<Vec<String>> {
        if hops > MAX_HOPS {
            return None;
        }
        let Some((first, rest)) = path.split_first() else { return Some(at.to_vec()) };
        let known = |m: Vec<String>| self.modules.contains_key(&m).then_some(m);
        match first.as_str() {
            "crate" => return self.module_at(&at[..1], rest, hops + 1),
            "self" => return self.module_at(at, rest, hops + 1),
            "super" => return self.module_at(at.split_last().map(|(_, up)| up).filter(|up| !up.is_empty())?, rest, hops + 1),
            "" => {
                let (name, rest) = rest.split_first()?;
                return self.module_at(&known(vec![self.crate_named(at, name).to_string()])?, rest, hops + 1);
            }
            _ => {}
        }
        let names = self.modules.get(at)?;
        if names.mods.contains(first) {
            let mut child = at.to_vec();
            child.push(first.clone());
            return self.module_at(&known(child)?, rest, hops);
        }
        if let Some(target) = names.uses.get(first) {
            let m = self.module_at(at, target, hops + 1)?;
            return self.module_at(&m, rest, hops + 1);
        }
        self.module_at(&known(vec![self.crate_named(at, first).to_string()])?, rest, hops + 1)
    }

    /// The component `tag`, written in the module `near`, names: its full
    /// path, in the crates' own names. A path into a crate the scan didn't
    /// read is followed as far as the `use` item naming it (a glob of such
    /// a crate says nothing about which crate has the name).
    pub fn component(&self, tag: &str, near: &str) -> Option<String> {
        let near: Vec<String> = near.split("::").map(str::to_string).collect();
        self.path(&near, &[tag.to_string()], 0, Want { external: true, items: false }).map(|p| p.join("::"))
    }

    /// The function `call`, written in the module `near`, names: its full
    /// path. `None` when the scanned source doesn't say.
    pub fn resolve(&self, call: &str, near: &str) -> Option<String> {
        let near: Vec<String> = near.split("::").map(str::to_string).collect();
        let path: Vec<String> = call.split("::").map(str::to_string).collect();
        self.path(&near, &path, 0, Want::default()).map(|p| p.join("::"))
    }

    /// The const, type or function `path`, written in the module `near`,
    /// names, or the associated one of a type: its full path. `None` when
    /// the scanned source doesn't say.
    pub fn item(&self, path: &str, near: &str) -> Option<String> {
        let near: Vec<String> = near.split("::").map(str::to_string).collect();
        let path: Vec<String> = path.split("::").map(str::to_string).collect();
        let want = Want { external: false, items: true };
        let found = self.path(&near, &path, 0, want).or_else(|| {
            let (last, of) = path.split_last()?;
            let mut of = self.path(&near, of, 0, want)?;
            of.push(last.clone());
            Some(of)
        });
        found.map(|p| p.join("::"))
    }

    /// The crate `name` in code of the crate `at` is in.
    fn crate_named<'a>(&'a self, at: &[String], name: &'a str) -> &'a str {
        self.renames.get(&at[0]).and_then(|r| r.get(name)).map_or(name, String::as_str)
    }

    /// `path` as written in the module `at`.
    fn path(&self, at: &[String], path: &[String], hops: usize, want: Want) -> Option<Vec<String>> {
        if hops > MAX_HOPS {
            return None;
        }
        let (first, rest) = path.split_first()?;
        match first.as_str() {
            "crate" => self.walk(at[..1].to_vec(), rest, hops, want),
            "self" => self.walk(at.to_vec(), rest, hops, want),
            "super" => {
                let supers = path.iter().take_while(|s| *s == "super").count();
                let up = at.len().checked_sub(supers).filter(|n| *n > 0)?;
                self.walk(at[..up].to_vec(), &path[supers..], hops, want)
            }
            // A leading `::`: a crate by name.
            "" => {
                let (name, rest) = rest.split_first()?;
                self.in_crate(self.crate_named(at, name), rest, hops, want)
            }
            _ => self.walk(at.to_vec(), path, hops, want).or_else(|| {
                // A name declared here is not a crate's.
                let here = self.modules.get(at);
                if rest.is_empty() || here.is_some_and(|n| n.mods.contains(first) || n.uses.contains_key(first)) {
                    return None;
                }
                self.in_crate(self.crate_named(at, first), rest, hops, want)
            }),
        }
    }

    /// `rest` from the root of the crate `name`.
    fn in_crate(&self, name: &str, rest: &[String], hops: usize, want: Want) -> Option<Vec<String>> {
        if self.crates.contains(name) {
            return self.walk(vec![name.to_string()], rest, hops, want);
        }
        (want.external && !rest.is_empty()).then(|| std::iter::once(name.to_string()).chain(rest.iter().cloned()).collect())
    }

    /// `rest` from inside the module `at`.
    fn walk(&self, mut at: Vec<String>, rest: &[String], hops: usize, want: Want) -> Option<Vec<String>> {
        let (seg, more) = rest.split_first()?;
        let names = self.modules.get(&at)?;
        if more.is_empty() && (names.fns.contains(seg) || (want.items && names.items.contains(seg))) {
            at.push(seg.clone());
            return Some(at);
        }
        if !more.is_empty() && names.mods.contains(seg) {
            at.push(seg.clone());
            return self.walk(at, more, hops, want);
        }
        if let Some(target) = names.uses.get(seg) {
            let full: Vec<String> = target.iter().chain(more).cloned().collect();
            return self.path(&at, &full, hops + 1, want);
        }
        names.globs.iter().find_map(|glob| {
            let full: Vec<String> = glob.iter().chain(rest).cloned().collect();
            self.path(&at, &full, hops + 1, Want { external: false, ..want })
        })
    }
}

impl Names {
    fn import(&mut self, tree: &syn::UseTree, mut prefix: Vec<String>, public: bool) {
        let ident = |i: &syn::Ident| {
            let s = i.to_string();
            s.strip_prefix("r#").map(str::to_string).unwrap_or(s)
        };
        let mut name = |alias: String, target: Vec<String>| {
            // `use toolkit;` names the crate itself, which resolves as one.
            if alias != "_" && target != [alias.clone()] {
                if public {
                    self.public.insert(alias.clone());
                }
                self.uses.insert(alias, target);
            }
        };
        match tree {
            syn::UseTree::Path(p) => {
                prefix.push(ident(&p.ident));
                self.import(&p.tree, prefix, public);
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
            syn::UseTree::Glob(_) if public => {
                self.globs.insert(0, prefix);
                self.public_globs += 1;
            }
            syn::UseTree::Glob(_) => self.globs.push(prefix),
            syn::UseTree::Group(g) => g.items.iter().for_each(|t| self.import(t, prefix.clone(), public)),
        }
    }
}

/// Whether `item` is `pub` to every crate (`pub(crate)` isn't).
fn is_public(item: &TokItem) -> bool {
    matches!(item.rest.first(), Some(TokenTree::Ident(i)) if i == "pub")
        && !matches!(item.rest.get(1), Some(TokenTree::Group(g)) if g.delimiter() == Delimiter::Parenthesis)
}
