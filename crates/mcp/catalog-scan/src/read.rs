//! A crate's declarative components, read again and again.
//!
//! [`crate::scan`] is for a catalog: it reads a workspace once and refuses a
//! crate it can't reproduce entry by entry. A tool that shows declarative
//! components while their source is edited (design-source) needs something
//! else: every crate of a dependency graph, one bad item costing only
//! itself, and a save reading only the file it changed.
//!
//! - [`read`] reads one crate. It keeps what each file gave by the hash of
//!   its text, so a second read expands the changed files alone. A file that
//!   doesn't parse, or whose component the macro refuses, keeps what it last
//!   gave and reports a [`Problem`] with its line.
//! - [`link`] puts the crates together: one [`CatalogParts`] with the calls
//!   and component tags resolved across them, and the crates' module trees
//!   to ask for public names ([`Linked::public`]).
//!
//! What it leaves out, beside what `scan` does: recipes, doc scopes, tools
//! and `stylesheet!`s, which no definition holds. A `#[derive(Tokens)]`
//! theme, which `scan` refuses, gives one marker row that says how its
//! tokens are prefixed ([`theme_marker`]).
//!
//! Token spans remember every text parsed on a thread, for as long as the
//! thread lives, so a caller that reads repeatedly should run each read on a
//! thread of its own. What comes back holds no tokens and can be sent.

use std::cell::OnceCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;

use mcp_catalog::{CatalogParts, StyleTokenEntry, TokenDefault};
use proc_macro2::{TokenStream, TokenTree};

use crate::imports::Imports;
use crate::items::{self, TokItem};
use crate::{child_mods, collect_macro_defs, ChildMod, Ctx, Lenient, MacroCrate, MacroTable, ScanCrate, ScanError, Scanner};

/// What one crate's source gave.
#[derive(Debug, Clone, Default)]
pub struct CrateRead {
    files: Vec<Arc<FileRead>>,
    /// How many files this read expanded, rather than kept.
    pub expanded: usize,
}

/// One source file as one module.
#[derive(Debug)]
struct FileRead {
    file: PathBuf,
    module_path: String,
    hash: u64,
    /// The macros the entries depend on, when the file calls any.
    macros: Option<u64>,
    good: Arc<Good>,
    problems: Vec<Problem>,
    skipped: Vec<ScanError>,
}

/// What a file gave the last time it read without a problem (or the first
/// time, whatever it gave).
#[derive(Debug, Default, Clone)]
struct Good {
    parts: CatalogParts,
    names: Imports,
    macros: Vec<MacroText>,
    children: Vec<ChildMod>,
}

/// A `macro_rules!` as text: tokens can't leave the thread they were made on.
#[derive(Debug, Hash, Clone)]
struct MacroText {
    name: String,
    body: String,
    exported: bool,
}

/// Something wrong with a source file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Problem {
    pub file: PathBuf,
    /// 1-based; 0 when it is about the file as a whole.
    pub line: usize,
    pub message: String,
}

impl CrateRead {
    /// Every file read, a module's own files only.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        self.files.iter().map(|f| f.file.as_path())
    }

    /// What is wrong with the source now.
    pub fn problems(&self) -> impl Iterator<Item = &Problem> {
        self.files.iter().flat_map(|f| &f.problems)
    }

    /// Items that can't be read from source and have a right to be there: an
    /// entry registered by hand.
    pub fn skipped(&self) -> impl Iterator<Item = &ScanError> {
        self.files.iter().flat_map(|f| &f.skipped)
    }
}

/// Read `krate`, taking the text of each file from `text`. `previous` is the
/// last read of the same crate with the same configuration. `macro_deps` are
/// the crates whose macros it may call; they are opened only when a changed
/// file calls an item macro the crate doesn't define.
pub fn read(krate: &ScanCrate, macro_deps: &[MacroCrate], previous: Option<&CrateRead>, text: &dyn Fn(&Path) -> std::io::Result<String>) -> CrateRead {
    let before: HashMap<(&Path, &str), &Arc<FileRead>> =
        previous.into_iter().flat_map(|p| &p.files).map(|f| ((f.file.as_path(), f.module_path.as_str()), f)).collect();
    // A changed file's items wait here until every macro is known.
    let mut fresh: Vec<(usize, Vec<TokItem>)> = Vec::new();
    let mut files: Vec<FileRead> = Vec::new();
    let root_dir = krate.root.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut todo = vec![(krate.root.clone(), krate.name.clone(), root_dir)];
    while let Some((file, module_path, dir)) = todo.pop() {
        let old = before.get(&(file.as_path(), module_path.as_str())).copied();
        let kept = |hash, problem| FileRead {
            file: file.clone(),
            module_path: module_path.clone(),
            hash,
            macros: old.and_then(|o| o.macros),
            good: old.map(|o| o.good.clone()).unwrap_or_default(),
            problems: vec![problem],
            skipped: Vec::new(),
        };
        let read = match text(&file) {
            Err(e) => kept(0, Problem { file: file.clone(), line: 0, message: format!("can't be read: {e}") }),
            Ok(source) => {
                let hash = hash_of(&source);
                let same = old.filter(|o| o.hash == hash);
                match same.map_or_else(|| Err(TokenStream::from_str(&source)), Ok) {
                    Ok(o) => FileRead {
                        file: file.clone(),
                        module_path: module_path.clone(),
                        hash,
                        macros: o.macros,
                        good: o.good.clone(),
                        problems: o.problems.clone(),
                        skipped: o.skipped.clone(),
                    },
                    Err(Err(e)) => {
                        let at = e.span().start().line;
                        let mut read = kept(hash, Problem { file: file.clone(), line: at, message: format!("doesn't parse: {e}") });
                        if old.is_none() {
                            // Its `mod` lines still say where its children are.
                            let decls: Vec<TokItem> = crate::mod_decls_by_line(&source)
                                .iter()
                                .flat_map(|m| items::split(quote::ToTokens::to_token_stream(m)))
                                .collect();
                            let children = child_mods(krate, &decls, &module_path, &dir, &path_dir(&file));
                            read.good = Arc::new(Good { children, ..Good::default() });
                        }
                        read
                    }
                    Err(Ok(tokens)) => {
                        let list = items::split(tokens);
                        let mut names = Imports::default();
                        names.add(&module_path, &list, &krate.cfg);
                        let mut found = Vec::new();
                        collect_macro_defs(&list, Some(&krate.cfg), &mut found);
                        let macros = found.into_iter().map(|(name, body, exported)| MacroText { name, body: body.to_string(), exported }).collect();
                        let children = child_mods(krate, &list, &module_path, &dir, &path_dir(&file));
                        fresh.push((files.len(), list));
                        FileRead {
                            file: file.clone(),
                            module_path: module_path.clone(),
                            hash,
                            macros: None,
                            good: Arc::new(Good { parts: CatalogParts::default(), names, macros, children }),
                            problems: Vec::new(),
                            skipped: Vec::new(),
                        }
                    }
                }
            }
        };
        // Children in reverse: the stack gives them back in order.
        for child in read.good.children.iter().rev() {
            let (file, dir) = child.locate();
            todo.push((file, child.module_path.clone(), dir));
        }
        files.push(read);
    }

    let mut hasher = DefaultHasher::new();
    files.iter().for_each(|f| f.good.macros.hash(&mut hasher));
    let macros = hasher.finish();
    // A file whose own text is as before is read again when a macro it may
    // call isn't.
    let already: Vec<usize> = fresh.iter().map(|(i, _)| *i).collect();
    for (i, f) in files.iter().enumerate() {
        if f.macros.is_some_and(|m| m != macros) && !already.contains(&i) {
            if let Some(tokens) = text(&f.file).ok().and_then(|t| TokenStream::from_str(&t).ok()) {
                fresh.push((i, items::split(tokens)));
            }
        }
    }
    let expanded = fresh.len();
    let results: Vec<(usize, CatalogParts, Lenient)> = {
        let build = || {
            let mut t = MacroTable::new(1);
            for m in files.iter().flat_map(|f| &f.good.macros) {
                if let Ok(body) = TokenStream::from_str(&m.body) {
                    t.define(0, &krate.name, m.name.clone(), body, m.exported);
                }
            }
            t.add_deps(macro_deps);
            t.compute_triggers();
            t
        };
        let crates = std::slice::from_ref(krate);
        let mut scanner = Scanner { crates, table: OnceCell::new(), macros: &build, parts: CatalogParts::default(), lenient: None };
        fresh
            .into_iter()
            .map(|(i, list)| {
                scanner.lenient = Some(Lenient::default());
                let ctx = Ctx { krate: 0, module_path: files[i].module_path.clone(), file: files[i].file.clone(), line: None, depth: 0 };
                let failed = scanner.items(list, &ctx).err();
                let mut lenient = scanner.lenient.take().unwrap_or_default();
                lenient.skipped.extend(failed);
                (i, std::mem::take(&mut scanner.parts), lenient)
            })
            .collect()
    };
    for (i, parts, lenient) in results {
        let read = &mut files[i];
        read.macros = lenient.used_table.then_some(macros);
        read.problems = lenient.problems.into_iter().map(|e| Problem { file: e.file, line: e.line, message: e.message }).collect();
        read.skipped = lenient.skipped;
        // Broken now: its components stay as they last were.
        let parts = match before.get(&(read.file.as_path(), read.module_path.as_str())) {
            Some(old) if !read.problems.is_empty() => old.good.parts.clone(),
            _ => parts,
        };
        match Arc::get_mut(&mut read.good) {
            Some(good) => good.parts = parts,
            // Its text is as before, so only the entries are new.
            None => read.good = Arc::new(Good { parts, ..(*read.good).clone() }),
        }
    }
    CrateRead { files: files.into_iter().map(Arc::new).collect(), expanded }
}

/// Several crates' reads as one catalog's worth of entries.
#[derive(Debug, Default)]
pub struct Linked {
    /// Every crate's entries, calls and component tags resolved.
    pub parts: CatalogParts,
    /// Each crate's public functions, components included: the path it is
    /// declared at → the shortest path another crate can name it by.
    public: HashMap<String, BTreeMap<String, String>>,
    /// Every function the source writes out, by the path it is declared at.
    declared: HashSet<String>,
    names: Imports,
}

impl Linked {
    /// The shortest path code outside `krate` can name the function declared
    /// at `path` by; `None` for one private to its crate.
    pub fn public(&self, krate: &str, path: &str) -> Option<&str> {
        self.public.get(krate)?.get(path).map(String::as_str)
    }

    /// Whether the function declared at `path` is written out in the source
    /// of `krate` and no other crate can name it. One a `macro_rules!` makes
    /// isn't known to be private.
    pub fn is_private(&self, krate: &str, path: &str) -> bool {
        self.declared.contains(path) && self.public(krate, path).is_none()
    }

    /// The shortest path code outside its crate can name the type declared
    /// at `path` by.
    pub fn public_type(&self, path: &str) -> Option<String> {
        let (module, name) = path.rsplit_once("::")?;
        self.names.public_type(module.split("::").next()?, module, name)
    }
}

/// Put `crates` together.
pub fn link(crates: &[(&ScanCrate, &CrateRead)]) -> Linked {
    let mut parts = CatalogParts::default();
    let mut imports = Imports::default();
    for (krate, read) in crates {
        for f in &read.files {
            parts.extend(f.good.parts.clone());
            imports.merge(&f.good.names);
        }
        imports.rename(&krate.name, &krate.renames);
    }
    crate::resolve_calls(&mut parts, &imports);
    crate::resolve_components(&mut parts, &imports);
    let public = crates.iter().map(|(k, _)| (k.name.clone(), imports.public(&k.name))).collect();
    Linked { parts, public, declared: imports.functions(), names: imports }
}

fn path_dir(file: &Path) -> PathBuf {
    file.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// The hash a file's text is known by.
pub fn hash_of(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

/// The first `compile_error!` in a macro's output: its line (0 when it is
/// about the whole invocation) and message.
pub(crate) fn compile_error(tokens: &TokenStream) -> Option<(usize, String)> {
    let tts: Vec<TokenTree> = tokens.clone().into_iter().collect();
    for (i, tt) in tts.iter().enumerate() {
        match tt {
            TokenTree::Ident(id) if id == "compile_error" => {
                let Some(TokenTree::Group(g)) = tts.get(i + 2) else { continue };
                let message = syn::parse2::<syn::LitStr>(g.stream()).map(|l| l.value()).unwrap_or_else(|_| g.stream().to_string());
                return Some((id.span().start().line, message));
            }
            TokenTree::Group(g) => {
                if let Some(found) = compile_error(&g.stream()) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

/// A `#[derive(Tokens)]` theme as one token row that carries its vocabulary
/// and prefix: what [`mcp_catalog::ResolvedCatalog::declarative_sheet_json`]
/// reads a sheet's token names from. The token itself, `t`, is no token of
/// the theme.
pub(crate) fn theme_marker(item: &TokItem) -> Option<&'static StyleTokenEntry> {
    const MARKER: &str = "t";
    let words: Vec<String> = item.rest.iter().map_while(|t| match t {
        TokenTree::Ident(i) => Some(Some(i.to_string())),
        TokenTree::Group(_) => Some(None),
        _ => None,
    }).flatten().collect();
    let name = words.iter().position(|w| w == "struct").and_then(|i| words.get(i + 1))?;
    let (mut vocabulary, mut prefix) = (name.clone(), None);
    for a in item.attrs.iter().filter(|a| a.path().is_ident("tokens")) {
        let _ = a.parse_nested_meta(|meta| {
            if meta.path.is_ident("vocabulary") {
                vocabulary = meta.value()?.parse::<syn::LitStr>()?.value();
            } else if meta.path.is_ident("prefix") {
                prefix = Some(meta.value()?.parse::<syn::LitStr>()?.value());
            } else if meta.input.peek(syn::Token![=]) {
                meta.value()?.parse::<syn::Expr>()?;
            } else if meta.input.peek(syn::token::Paren) {
                let inner;
                syn::parenthesized!(inner in meta.input);
                inner.parse::<TokenStream>()?;
            }
            Ok(())
        });
    }
    let name = match prefix {
        Some(p) => format!("{p}-{MARKER}"),
        None => MARKER.to_string(),
    };
    Some(crate::entries::leak(StyleTokenEntry {
        name: crate::entries::leak_str(name),
        path: MARKER,
        namespace: MARKER,
        value_type: "",
        default_value: TokenDefault::Value(""),
        vocabulary: crate::entries::leak_str(vocabulary),
    }))
}
