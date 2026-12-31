//! A project's COMPILED TEXT: what a build would see of its source, without
//! what the design tools draw from data.
//!
//! A tool that draws declarative components with the interpreter needs a
//! compiler only for the rest of the project. Two saves with the same
//! compiled text need no build between them, so [`compiled_text`] is what
//! the design preview compares before it starts one
//! (docs/specs/3868-design-primitives.md §8.7, API-1).
//!
//! The text is the tokens of every file, minus:
//!
//! 1. `#[component(declarative)]` and `#[theme]` fns, whole;
//! 2. a `component_styles!`, a `stylesheet!`, or a type deriving
//!    `PropControl`, `IdealystSchema` or `Tokens`, while nothing that
//!    remains mentions a name it declares;
//! 3. comments and doc attributes;
//! 4. a `mod x;` line with no attributes (the module's own text counts
//!    instead), and the `use` lines of a file with no remaining items.
//!
//! `#[cfg(test)]` items are no part of a build and are left out too.
//!
//! # A mistake costs a build, never a stale drawing
//!
//! A mention is an identifier match, inside macros too, across every crate.
//! Names are never resolved, so two items that share a name count as one.
//! Three things follow, each on the side of building:
//!
//! - `use` lines are no mention: importing or re-exporting a name uses
//!   nothing by itself, and an item that does use it says the name again. A
//!   renaming one (`use a::Tone as T`) makes a mention of `T` one of `Tone`.
//! - `mod` lines are given whatever their `cfg`, and those a macro holds
//!   (`cfg_if!`) too, so a file only the web build has is in the text of a
//!   tool that runs natively.
//! - A sheet whose expansion fails counts as ordinary code.
//!
//! A `component_styles! { pub Badge … }` declares `BadgeStyles` and the axis
//! types, never `Badge`: code that says `Badge` names the component beside
//! it, whose compiled copy [`CompiledText::placed_by`] reports instead.
//!
//! # What a caller keeps
//!
//! [`SourceFile`] is one file, read; it holds no tokens and can be sent, so
//! a caller that follows edits reads the changed files alone. A file that
//! doesn't parse is its caller's to replace with the last [`SourceFile`]
//! that did. It keeps hashes of the items' text and the names they say, so
//! putting a few thousand files together again after one changed is quick.

use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};
use quote::ToTokens;

use crate::additive::{collect_idents, item_binding, item_label, macro_name};

/// What [`compiled_text`] gives.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompiledText {
    /// The hash of the text and the manifests.
    pub digest: String,
    /// Each left-out item's name with a hash of its text and of every
    /// left-out item it reaches: a component's hash moves with its sheet's.
    pub data: BTreeMap<String, String>,
    /// The identifiers the text mentions, `use` lines apart.
    pub mentions: BTreeSet<String>,
    /// Each declarative component that hand-written components place, with
    /// those components: they hold its compiled copy. One counts when its
    /// body, or a function it calls in the same file, has the name before
    /// `(` or `{`, or after `<`. As elsewhere, the name alone decides.
    pub placed_by: BTreeMap<String, BTreeSet<String>>,
}

/// One source file's items, read for [`compiled_text`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceFile {
    /// Inner attributes and `use` lines, which count when an item does.
    preamble: Vec<String>,
    /// `use … as alias`: the alias and the name it stands for.
    renames: Vec<(String, String)>,
    items: Vec<Item>,
    /// The files its `mod` lines name.
    pub mods: Vec<ModLine>,
}

/// A `mod name;` line, for a caller that follows them to the next file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModLine {
    pub name: String,
    /// The inline modules it is written in, outermost first.
    pub inside: Vec<String>,
    /// Its `#[path = "…"]`.
    pub path: Option<String>,
    /// The paths a `cfg_attr` gives it on some targets.
    pub cfg_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    kind: ItemKind,
    form: Form,
    /// What messages call it, and its key in [`CompiledText::data`].
    label: String,
    /// The names other code can mention it by.
    names: Vec<String>,
    /// Its text's hash.
    text: u64,
    mentions: BTreeSet<String>,
    /// What a fn calls or places.
    places: BTreeSet<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// A `#[component]` fn.
    Component,
    /// Another fn.
    Fn,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    /// Always in the text.
    Compiled,
    /// Never in the text: rule 1.
    Data,
    /// In the text while something there mentions it: rule 2.
    Shared,
}

/// The names the items of a macro's or a derive's expansion declare, given
/// the macro (`component_styles`, `stylesheet`, `PropControl`,
/// `IdealystSchema` or `Tokens`) and its input: a macro's arguments, or the
/// whole item for a derive. `None` when it doesn't expand. This crate can't
/// run the expansion itself, since the expansion is built on it; a caller
/// passes `runtime_macros_expand`'s output through [`declared_names`].
pub type Declares<'a> = &'a dyn Fn(&str, TokenStream) -> Option<Vec<String>>;

/// The derives whose types a design reads as data.
const DATA_DERIVES: &[&str] = &["PropControl", "IdealystSchema", "Tokens"];

impl SourceFile {
    /// Read `text`, or `None` when it doesn't parse.
    pub fn read(text: &str, declares: Declares) -> Option<SourceFile> {
        let file = syn::parse_file(text).ok()?;
        let mut out = SourceFile::default();
        for attr in &file.attrs {
            out.preamble.extend(undocumented(attr.to_token_stream()));
        }
        out.add(file.items, &mut Vec::new(), "", declares);
        Some(out)
    }

    /// A file that has never parsed: its bytes are its text.
    pub fn opaque(text: &str) -> SourceFile {
        let item = Item { kind: ItemKind::Compiled, form: Form::Other, label: String::new(), names: Vec::new(), text: hash(&text), mentions: BTreeSet::new(), places: BTreeSet::new() };
        SourceFile { items: vec![item], ..SourceFile::default() }
    }

    /// `scope` is what the items' text starts with: the inline modules they
    /// are in, as written.
    fn add(&mut self, items: Vec<syn::Item>, inside: &mut Vec<String>, scope: &str, declares: Declares) {
        for item in items {
            if attrs_of(&item).iter().any(is_cfg_test) {
                continue;
            }
            match item {
                syn::Item::Use(u) => {
                    renames(&u.tree, &mut self.renames);
                    self.preamble.extend(undocumented(u.to_token_stream()).map(|t| format!("{scope}{t}")));
                }
                syn::Item::Mod(m) if m.content.is_some() => {
                    let mut head = m.clone();
                    head.content = None;
                    let head = undocumented(head.to_token_stream()).unwrap_or_default();
                    inside.push(m.ident.to_string());
                    let (_, items) = m.content.expect("matched above");
                    self.add(items, inside, &format!("{scope}{head} "), declares);
                    inside.pop();
                }
                syn::Item::Mod(m) => {
                    self.mods.push(mod_line(&m, inside));
                    if m.attrs.iter().any(|a| !a.path().is_ident("doc")) {
                        self.push(ItemKind::Compiled, syn::Item::Mod(m), Vec::new(), scope);
                    }
                }
                syn::Item::Impl(block) => self.add_impl(block, scope),
                item => {
                    if let syn::Item::Macro(m) = &item {
                        mods_within(m.mac.tokens.clone(), inside, &mut self.mods);
                    }
                    let (kind, names) = classify(&item, declares);
                    self.push(kind, item, names, scope);
                }
            }
        }
    }

    /// An `impl` block, its `#[theme]` fns apart. One that held nothing else
    /// is gone.
    fn add_impl(&mut self, mut block: syn::ItemImpl, scope: &str) {
        let of = item_label(&syn::Item::Impl(syn::ItemImpl { items: Vec::new(), ..block.clone() }));
        let of = of.rsplit(' ').next().unwrap_or_default().to_string();
        let had = block.items.len();
        let (themes, rest): (Vec<_>, Vec<_>) =
            block.items.into_iter().partition(|i| matches!(i, syn::ImplItem::Fn(f) if f.attrs.iter().any(|a| last(a.path()) == "theme")));
        for theme in &themes {
            let syn::ImplItem::Fn(f) = theme else { continue };
            let tokens = strip_docs(theme.to_token_stream());
            self.items.push(Item {
                kind: ItemKind::Data,
                form: Form::Other,
                label: format!("{of}::{}", f.sig.ident),
                names: Vec::new(),
                mentions: idents_of(tokens.clone()),
                places: BTreeSet::new(),
                text: hash(&(scope, tokens.to_string())),
            });
        }
        if rest.is_empty() && had > 0 {
            return;
        }
        block.items = rest;
        self.push(ItemKind::Compiled, syn::Item::Impl(block), Vec::new(), scope);
    }

    fn push(&mut self, kind: ItemKind, item: syn::Item, names: Vec<String>, scope: &str) {
        let label = match &item {
            syn::Item::Macro(m) if m.ident.is_none() => sheet_name(&m.mac.tokens).unwrap_or_else(|| item_label(&item)),
            syn::Item::Impl(_) => item_label(&item).rsplit(' ').next().unwrap_or_default().to_string(),
            _ => item_binding(&item).map_or_else(|| item_label(&item), |(ident, ..)| unraw(ident)),
        };
        let mut places = BTreeSet::new();
        let form = match &item {
            syn::Item::Fn(f) => {
                called(f.block.to_token_stream(), &mut places);
                if f.attrs.iter().any(|a| last(a.path()) == "component") { Form::Component } else { Form::Fn }
            }
            _ => Form::Other,
        };
        let tokens = strip_docs(item.to_token_stream());
        let mentions = idents_of(tokens.clone());
        self.items.push(Item { kind, form, label, names, text: hash(&(scope, tokens.to_string())), mentions, places });
    }
}

fn mod_line(m: &syn::ItemMod, inside: &[String]) -> ModLine {
    let path_of = |meta: &syn::Meta| match meta {
        syn::Meta::NameValue(syn::MetaNameValue { path, value: syn::Expr::Lit(syn::ExprLit { lit: syn::Lit::Str(s), .. }), .. }) if path.is_ident("path") => {
            Some(s.value())
        }
        _ => None,
    };
    let given = |a: &syn::Attribute| {
        let list = a.path().is_ident("cfg_attr").then(|| a.parse_args_with(syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated));
        list.and_then(Result::ok).into_iter().flatten().filter_map(|m| path_of(&m)).collect::<Vec<_>>()
    };
    ModLine {
        name: unraw(&m.ident),
        inside: inside.to_vec(),
        path: m.attrs.iter().find_map(|a| path_of(&a.meta)),
        cfg_paths: m.attrs.iter().flat_map(given).collect(),
    }
}

/// The `mod name;` lines in a macro's input.
fn mods_within(tokens: TokenStream, inside: &[String], out: &mut Vec<ModLine>) {
    let tokens: Vec<TokenTree> = tokens.into_iter().collect();
    for (i, tt) in tokens.iter().enumerate() {
        match tt {
            TokenTree::Group(g) => mods_within(g.stream(), inside, out),
            TokenTree::Ident(word) if word == "mod" => {
                let (Some(TokenTree::Ident(name)), Some(TokenTree::Punct(end))) = (tokens.get(i + 1), tokens.get(i + 2)) else { continue };
                if end.as_char() == ';' {
                    out.push(ModLine { name: unraw(name), inside: inside.to_vec(), path: None, cfg_paths: Vec::new() });
                }
            }
            _ => {}
        }
    }
}

/// Which rule an item falls under, and the names it is mentioned by.
fn classify(item: &syn::Item, declares: Declares) -> (ItemKind, Vec<String>) {
    match item {
        syn::Item::Fn(f) if f.attrs.iter().any(is_data_fn) => {
            let name = unraw(&f.sig.ident);
            // `#[component]` declares the props struct beside the fn.
            let props = format!("{name}Props");
            (ItemKind::Data, vec![name, props])
        }
        syn::Item::Macro(m) if m.ident.is_none() => {
            let name = macro_name(&m.mac);
            if !matches!(name.as_str(), "component_styles" | "stylesheet") {
                return (ItemKind::Compiled, Vec::new());
            }
            match declares(&name, m.mac.tokens.clone()) {
                Some(names) => (ItemKind::Shared, names),
                None => (ItemKind::Compiled, Vec::new()),
            }
        }
        syn::Item::Struct(_) | syn::Item::Enum(_) => {
            let attrs = attrs_of(item);
            let derives: Vec<&str> = DATA_DERIVES.iter().copied().filter(|d| attrs.iter().any(|a| derives(a, d))).collect();
            if derives.is_empty() {
                return (ItemKind::Compiled, Vec::new());
            }
            let mut names: Vec<String> = item_binding(item).map(|(ident, ..)| unraw(ident)).into_iter().collect();
            for derive in derives {
                match declares(derive, item.to_token_stream()) {
                    Some(more) => names.extend(more),
                    None => return (ItemKind::Compiled, Vec::new()),
                }
            }
            (ItemKind::Shared, names)
        }
        _ => (ItemKind::Compiled, Vec::new()),
    }
}

/// The compiled text of `files`, each under a name that is its own (its
/// path), with the text of each of `manifests`: the crates' `Cargo.toml`s
/// and the `Cargo.lock`. Order means nothing.
pub fn compiled_text<'a>(files: impl IntoIterator<Item = (&'a str, &'a SourceFile)>, manifests: impl IntoIterator<Item = (&'a str, &'a str)>) -> CompiledText {
    let files: BTreeMap<&str, &SourceFile> = files.into_iter().collect();
    let manifests: BTreeMap<&str, &str> = manifests.into_iter().collect();
    let items: Vec<&Item> = files.values().flat_map(|f| &f.items).collect();
    let stands_for = renamed(files.values().flat_map(|f| &f.renames));
    // What an item says, renames followed.
    let says = |i: usize| {
        let own = items[i].mentions.iter().map(String::as_str);
        own.flat_map(|name| std::iter::once(name).chain(stands_for.get(name).into_iter().flatten().copied()))
    };

    let mut compiled: Vec<bool> = items.iter().map(|i| i.kind == ItemKind::Compiled).collect();
    let shared: Vec<usize> = (0..items.len()).filter(|&i| items[i].kind == ItemKind::Shared).collect();
    let mut mentions: HashSet<&str> = HashSet::new();
    let mut fresh: Vec<usize> = (0..items.len()).filter(|&i| compiled[i]).collect();
    while !fresh.is_empty() {
        fresh.drain(..).for_each(|i| mentions.extend(says(i)));
        for &i in &shared {
            if !compiled[i] && items[i].names.iter().any(|n| mentions.contains(n.as_str())) {
                compiled[i] = true;
                fresh.push(i);
            }
        }
    }

    let mut text = DefaultHasher::new();
    let mut at = 0;
    for (name, file) in &files {
        let own = at..at + file.items.len();
        at = own.end;
        if own.clone().any(|i| compiled[i]) {
            name.hash(&mut text);
            file.preamble.hash(&mut text);
            own.filter(|&i| compiled[i]).for_each(|i| items[i].text.hash(&mut text));
        }
    }
    manifests.hash(&mut text);

    // What a left-out item reaches through the names it says.
    let left: Vec<usize> = (0..items.len()).filter(|&i| !compiled[i]).collect();
    let mut declared: HashMap<&str, Vec<usize>> = HashMap::new();
    for &i in &left {
        items[i].names.iter().for_each(|n| declared.entry(n).or_default().push(i));
    }
    let reach = |from: usize| -> BTreeSet<u64> {
        let mut seen = BTreeSet::from([from]);
        let mut todo = vec![from];
        while let Some(i) = todo.pop() {
            for &next in says(i).filter_map(|n| declared.get(n)).flatten() {
                if seen.insert(next) {
                    todo.push(next);
                }
            }
        }
        seen.into_iter().map(|i| items[i].text).collect()
    };
    let mut texts: BTreeMap<&str, BTreeSet<u64>> = BTreeMap::new();
    for &i in &left {
        texts.entry(&items[i].label).or_default().extend(reach(i));
    }
    let data = texts.into_iter().map(|(name, texts)| (name.to_string(), hex(&texts))).collect();

    // Which hand-written components place each declarative one.
    let placed: HashSet<&str> = left.iter().map(|&i| items[i]).filter(|i| i.form == Form::Component).map(|i| i.label.as_str()).collect();
    let mut placed_by: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut at = 0;
    for file in files.values() {
        let built: Vec<&Item> = file.items.iter().zip(&compiled[at..]).filter(|(_, built)| **built).map(|(item, _)| item).collect();
        at += file.items.len();
        for holder in built.iter().filter(|i| i.form == Form::Component) {
            for name in places(holder, &built) {
                let stands = std::iter::once(name).chain(stands_for.get(name).into_iter().flatten().copied());
                for of in stands.filter(|n| placed.contains(n)) {
                    placed_by.entry(of.to_string()).or_default().insert(holder.label.clone());
                }
            }
        }
    }
    let mentions = mentions.into_iter().map(str::to_string).collect();
    CompiledText { digest: format!("{:016x}", text.finish()), data, mentions, placed_by }
}

/// Each name a `use … as` gives, with every name it stands for, through
/// further renames.
fn renamed<'a>(renames: impl Iterator<Item = &'a (String, String)>) -> HashMap<&'a str, Vec<&'a str>> {
    let mut direct: HashMap<&str, Vec<&str>> = HashMap::new();
    renames.for_each(|(alias, name)| direct.entry(alias).or_default().push(name));
    let all = |alias: &'a str| {
        let mut out: Vec<&str> = Vec::new();
        let mut todo = vec![alias];
        while let Some(name) = todo.pop() {
            for &of in direct.get(name).into_iter().flatten() {
                if of != alias && !out.contains(&of) {
                    out.push(of);
                    todo.push(of);
                }
            }
        }
        out
    };
    direct.keys().map(|&alias| (alias, all(alias))).collect()
}

/// The names the items of an `expansion` declare. `None` when it isn't a
/// list of items, or is an error.
pub fn declared_names(expansion: TokenStream) -> Option<Vec<String>> {
    let file: syn::File = syn::parse2(expansion).ok()?;
    let mut out = Vec::new();
    for item in &file.items {
        match item {
            syn::Item::Macro(m) if macro_name(&m.mac) == "compile_error" => return None,
            syn::Item::Macro(syn::ItemMacro { ident: Some(name), .. }) => out.push(unraw(name)),
            syn::Item::Mod(m) => out.push(unraw(&m.ident)),
            item => out.extend(item_binding(item).map(|(ident, ..)| unraw(ident))),
        }
    }
    Some(out)
}

fn hash(of: &impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    of.hash(&mut h);
    h.finish()
}

fn hex(of: &impl Hash) -> String {
    format!("{:016x}", hash(of))
}

fn unraw(ident: &syn::Ident) -> String {
    let s = ident.to_string();
    s.strip_prefix("r#").map(str::to_string).unwrap_or(s)
}

fn last(path: &syn::Path) -> String {
    path.segments.last().map(|s| s.ident.to_string()).unwrap_or_default()
}

fn attrs_of(item: &syn::Item) -> &[syn::Attribute] {
    match item {
        syn::Item::Use(i) => &i.attrs,
        syn::Item::Mod(i) => &i.attrs,
        syn::Item::Impl(i) => &i.attrs,
        syn::Item::Macro(i) => &i.attrs,
        syn::Item::ForeignMod(i) => &i.attrs,
        syn::Item::ExternCrate(i) => &i.attrs,
        item => item_binding(item).map_or(&[], |(_, attrs, _)| attrs),
    }
}

/// `#[cfg(test)]`, exactly.
fn is_cfg_test(attr: &syn::Attribute) -> bool {
    attr.path().is_ident("cfg") && matches!(&attr.meta, syn::Meta::List(l) if l.tokens.to_string() == "test")
}

/// `#[component(declarative)]` or `#[theme]`.
fn is_data_fn(attr: &syn::Attribute) -> bool {
    match last(attr.path()).as_str() {
        "theme" => true,
        "component" => matches!(&attr.meta, syn::Meta::List(l) if idents_of(l.tokens.clone()).contains("declarative")),
        _ => false,
    }
}

fn derives(attr: &syn::Attribute, name: &str) -> bool {
    attr.path().is_ident("derive") && matches!(&attr.meta, syn::Meta::List(l) if idents_of(l.tokens.clone()).contains(name))
}

/// The name a sheet macro's input starts with: `pub Badge<Theme> { … }`.
fn sheet_name(tokens: &TokenStream) -> Option<String> {
    let mut hash = false;
    for tt in tokens.clone() {
        match tt {
            TokenTree::Ident(i) if i != "pub" => return Some(i.to_string()),
            // The visibility's own parentheses, or an attribute's brackets.
            TokenTree::Group(g) if g.delimiter() != Delimiter::Parenthesis && !hash => return None,
            tt => hash = matches!(&tt, TokenTree::Punct(p) if p.as_char() == '#'),
        }
    }
    None
}

fn idents_of(tokens: TokenStream) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    collect_idents(tokens, &mut out);
    out
}

/// The names in `tokens` that are called or placed: before a `(` or a `{`,
/// or after a `<`.
fn called(tokens: TokenStream, out: &mut BTreeSet<String>) {
    let mut before: Option<TokenTree> = None;
    for tt in tokens {
        match (&before, &tt) {
            (Some(TokenTree::Ident(name)), TokenTree::Group(g)) if g.delimiter() != Delimiter::Bracket => {
                out.insert(unraw(name));
            }
            (Some(TokenTree::Punct(p)), TokenTree::Ident(name)) if p.as_char() == '<' => {
                out.insert(unraw(name));
            }
            _ => {}
        }
        if let TokenTree::Group(g) = &tt {
            called(g.stream(), out);
        }
        before = Some(tt);
    }
}

/// What `holder` places, in its body and in the fns of its file (`beside`)
/// that it calls.
fn places<'a>(holder: &'a Item, beside: &[&'a Item]) -> BTreeSet<&'a str> {
    let mut out: BTreeSet<&str> = BTreeSet::new();
    let mut todo = vec![holder];
    while let Some(item) = todo.pop() {
        for name in &item.places {
            if out.insert(name) {
                todo.extend(beside.iter().filter(|i| i.form == Form::Fn && i.label == *name));
            }
        }
    }
    out
}

/// `tokens` without doc comments and `#[doc …]`, at any depth.
fn strip_docs(tokens: TokenStream) -> TokenStream {
    let mut out: Vec<TokenTree> = Vec::new();
    for tt in tokens {
        let TokenTree::Group(g) = tt else {
            out.push(tt);
            continue;
        };
        if g.delimiter() == Delimiter::Bracket && matches!(g.stream().into_iter().next(), Some(TokenTree::Ident(i)) if i == "doc") {
            let bang = matches!(out.last(), Some(TokenTree::Punct(p)) if p.as_char() == '!');
            let hash = out.len().checked_sub(if bang { 2 } else { 1 });
            if let Some(at) = hash.filter(|&at| matches!(&out[at], TokenTree::Punct(p) if p.as_char() == '#')) {
                out.truncate(at);
                continue;
            }
        }
        out.push(TokenTree::Group(Group::new(g.delimiter(), strip_docs(g.stream()))));
    }
    out.into_iter().collect()
}

/// `tokens` as text without its docs; `None` when it was nothing else.
fn undocumented(tokens: TokenStream) -> Option<String> {
    let tokens = strip_docs(tokens);
    (!tokens.is_empty()).then(|| tokens.to_string())
}

fn renames(tree: &syn::UseTree, out: &mut Vec<(String, String)>) {
    match tree {
        syn::UseTree::Path(p) => renames(&p.tree, out),
        syn::UseTree::Group(g) => g.items.iter().for_each(|t| renames(t, out)),
        syn::UseTree::Rename(r) if r.rename != "_" => out.push((unraw(&r.rename), unraw(&r.ident))),
        _ => {}
    }
}

#[cfg(test)]
mod tests;
