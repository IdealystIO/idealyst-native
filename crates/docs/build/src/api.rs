//! The documented crate's public items, read from its source for `Api`.

use std::path::{Path, PathBuf};

use syn::spanned::Spanned;
use syn::{Item, Visibility};

use crate::markdown::doc_summary;
use crate::Sdk;

/// A public item as `Api` shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiEntry {
    pub name: String,
    /// As written in the source, without its body.
    pub signature: String,
    /// The first paragraph of its doc comment, as markdown.
    pub doc: String,
    /// A trait's methods, a struct's fields, an enum's variants, a
    /// component's props.
    pub members: Vec<ApiMember>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiMember {
    pub name: String,
    pub signature: String,
    pub doc: String,
}

/// A crate's source, module by module.
pub(crate) struct Source {
    pub sdk: Sdk,
    modules: Vec<Module>,
    /// The crates it re-exports items from.
    parts: Vec<Source>,
}

struct Module {
    /// Reachable from outside by `pub mod`.
    public: bool,
    text: String,
    items: Vec<Item>,
}

impl Source {
    pub fn read(dir: &Path, parts: &[PathBuf], files: &mut Vec<PathBuf>) -> Result<Self, String> {
        let toml_file = dir.join("Cargo.toml");
        let text = std::fs::read_to_string(&toml_file).map_err(|e| format!("{}: {e}", toml_file.display()))?;
        files.push(toml_file.clone());
        let toml: toml::Table = text.parse().map_err(|e| format!("{}: {e}", toml_file.display()))?;
        let field = |name: &str| {
            let value = toml.get("package").and_then(|p| p.get(name)).and_then(|v| v.as_str());
            value.map(str::to_string).ok_or(format!("{} has no package.{name}", toml_file.display()))
        };
        let sdk = Sdk { name: field("name")?, version: requirement(&field("version")?) };
        let mut modules = Vec::new();
        read_module(&dir.join("src/lib.rs"), true, true, &mut modules, files)?;
        let parts = parts.iter().map(|part| Self::read(part, &[], files)).collect::<Result<_, _>>()?;
        Ok(Self { sdk, modules, parts })
    }

    /// The public item called `name`.
    pub fn item(&self, name: &str) -> Result<ApiEntry, String> {
        let found = self.modules.iter().find_map(|m| m.items.iter().find(|i| defines(i, name)).map(|i| (m, i)));
        let Some((module, item)) = found else {
            if self.reexports(name) {
                if let Some(entry) = self.parts.iter().find_map(|part| part.item(name).ok()) {
                    return Ok(entry);
                }
            }
            return Err(format!("{} has no item called {name}", self.sdk.name));
        };
        if !(is_pub(item) && (module.public || self.reexports(name))) {
            return Err(format!("{name} isn't public in {}", self.sdk.name));
        }
        Ok(self.entry(module, item, name))
    }

    /// Some public module names `name` in a `pub use`, or globs a module.
    /// A glob is taken as naming it: following the path would need the whole
    /// of name resolution, and a wrong answer only shows an item.
    fn reexports(&self, name: &str) -> bool {
        self.modules.iter().filter(|m| m.public).flat_map(|m| &m.items).any(|item| match item {
            Item::Use(u) if matches!(u.vis, Visibility::Public(_)) => use_names(&u.tree, name),
            _ => false,
        })
    }

    fn entry(&self, module: &Module, item: &Item, name: &str) -> ApiEntry {
        let slice = |from: proc_macro2::LineColumn, to: proc_macro2::LineColumn| slice(&module.text, from, to);
        let (attrs, members, signature) = match item {
            Item::Fn(f) => {
                let from = f.vis.span().start();
                let component = is_component(&f.attrs);
                let members = if component { self.props(module, f) } else { Vec::new() };
                let signature = if component { name.to_string() } else { slice(from, f.sig.span().end()) };
                (&f.attrs, members, signature)
            }
            Item::Trait(t) => {
                let members = t.items.iter().filter_map(|i| match i {
                    syn::TraitItem::Fn(f) => Some(member(&f.sig.ident, slice(f.sig.span().start(), f.sig.span().end()), &f.attrs)),
                    _ => None,
                });
                (&t.attrs, members.collect(), slice(t.vis.span().start(), t.brace_token.span.open().start()))
            }
            Item::Struct(s) => {
                let end = match &s.fields {
                    syn::Fields::Named(f) => f.brace_token.span.open().start(),
                    _ => s.span().end(),
                };
                (&s.attrs, fields(&module.text, &s.fields), slice(s.vis.span().start(), end))
            }
            Item::Enum(e) => {
                let members =
                    e.variants.iter().map(|v| member(&v.ident, slice(v.ident.span().start(), v.span().end()), &v.attrs));
                (&e.attrs, members.collect(), slice(e.vis.span().start(), e.brace_token.span.open().start()))
            }
            Item::Type(t) => (&t.attrs, Vec::new(), slice(t.vis.span().start(), t.span().end())),
            Item::Const(c) => (&c.attrs, Vec::new(), slice(c.vis.span().start(), c.ty.span().end())),
            other => return ApiEntry { name: name.into(), signature: slice(other.span().start(), other.span().end()), doc: String::new(), members: Vec::new() },
        };
        ApiEntry { name: name.into(), signature: signature.trim_end().trim_end_matches(';').to_string(), doc: doc(attrs), members }
    }

    /// A component's props: its own arguments, or the fields of the props
    /// struct it takes.
    fn props(&self, module: &Module, f: &syn::ItemFn) -> Vec<ApiMember> {
        let args: Vec<&syn::PatType> = f
            .sig
            .inputs
            .iter()
            .filter_map(|a| match a {
                syn::FnArg::Typed(t) => Some(t),
                _ => None,
            })
            .collect();
        if let [only] = args[..] {
            if let Some(name) = type_name(&only.ty).filter(|n| n.ends_with("Props")) {
                let found = self.modules.iter().flat_map(|m| m.items.iter().map(move |i| (m, i)));
                for (m, item) in found {
                    if let Item::Struct(s) = item {
                        if s.ident == name {
                            return fields(&m.text, &s.fields);
                        }
                    }
                }
            }
        }
        args.iter()
            .filter_map(|a| match &*a.pat {
                syn::Pat::Ident(p) => {
                    Some(member(&p.ident, slice(&module.text, p.ident.span().start(), a.ty.span().end()), &a.attrs))
                }
                _ => None,
            })
            .collect()
    }
}

/// `18.0.0` → `18`; `0.3.1` → `0.3`: the shortest requirement that means the
/// same to Cargo.
fn requirement(version: &str) -> String {
    let mut parts = version.split('.');
    let major = parts.next().unwrap_or("0");
    match (major, parts.next()) {
        ("0", Some(minor)) => format!("0.{minor}"),
        _ => major.to_string(),
    }
}

fn read_module(
    file: &Path,
    owns_dir: bool,
    public: bool,
    modules: &mut Vec<Module>,
    files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    files.push(file.to_path_buf());
    let parsed = syn::parse_file(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    // `mod x;` in `lib.rs` or `mod.rs` lives beside it; in `a.rs`, under `a/`.
    let dir = if owns_dir { file.parent().unwrap_or(file).to_path_buf() } else { file.with_extension("") };
    collect(parsed.items, &text, &dir, public, modules, files)
}

fn collect(
    items: Vec<Item>,
    text: &str,
    dir: &Path,
    public: bool,
    modules: &mut Vec<Module>,
    files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    for item in &items {
        let Item::Mod(m) = item else { continue };
        let child_public = public && matches!(m.vis, Visibility::Public(_));
        let child = dir.join(m.ident.to_string());
        if let Some((_, inner)) = &m.content {
            collect(inner.clone(), text, &child, child_public, modules, files)?;
        } else {
            // A module with neither file has a `#[path]` or a cfg'd name; its
            // items are left out, and `Api` says so if one is asked for.
            let (flat, nested) = (child.with_extension("rs"), child.join("mod.rs"));
            if flat.is_file() {
                read_module(&flat, false, child_public, modules, files)?;
            } else if nested.is_file() {
                read_module(&nested, true, child_public, modules, files)?;
            }
        }
    }
    modules.push(Module { public, text: text.to_string(), items });
    Ok(())
}

fn defines(item: &Item, name: &str) -> bool {
    match item {
        Item::Fn(i) => i.sig.ident == name,
        Item::Struct(i) => i.ident == name,
        Item::Enum(i) => i.ident == name,
        Item::Trait(i) => i.ident == name,
        Item::Type(i) => i.ident == name,
        Item::Const(i) => i.ident == name,
        _ => false,
    }
}

fn is_pub(item: &Item) -> bool {
    let vis = match item {
        Item::Fn(i) => &i.vis,
        Item::Struct(i) => &i.vis,
        Item::Enum(i) => &i.vis,
        Item::Trait(i) => &i.vis,
        Item::Type(i) => &i.vis,
        Item::Const(i) => &i.vis,
        _ => return false,
    };
    matches!(vis, Visibility::Public(_))
}

fn use_names(tree: &syn::UseTree, name: &str) -> bool {
    match tree {
        syn::UseTree::Path(p) => use_names(&p.tree, name),
        syn::UseTree::Name(n) => n.ident == name,
        syn::UseTree::Rename(r) => r.rename == name,
        syn::UseTree::Glob(_) => true,
        syn::UseTree::Group(g) => g.items.iter().any(|t| use_names(t, name)),
    }
}

fn is_component(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| a.path().segments.last().is_some_and(|s| s.ident == "component"))
}

fn type_name(ty: &syn::Type) -> Option<String> {
    match ty {
        syn::Type::Path(p) => p.path.segments.last().map(|s| s.ident.to_string()),
        syn::Type::Reference(r) => type_name(&r.elem),
        _ => None,
    }
}

fn doc(attrs: &[syn::Attribute]) -> String {
    doc_summary(&runtime_macros_declarative::doc_text(attrs))
}

fn member(name: &syn::Ident, signature: String, attrs: &[syn::Attribute]) -> ApiMember {
    ApiMember { name: name.to_string(), signature, doc: doc(attrs) }
}

fn fields(text: &str, fields: &syn::Fields) -> Vec<ApiMember> {
    let public = fields.iter().filter(|f| matches!(f.vis, Visibility::Public(_)));
    public
        .filter_map(|f| {
            let ident = f.ident.as_ref()?;
            Some(member(ident, slice(text, ident.span().start(), f.ty.span().end()), &f.attrs))
        })
        .collect()
}

/// The source between two places. A signature over several lines keeps them,
/// less the indentation its closing line has.
fn slice(text: &str, from: proc_macro2::LineColumn, to: proc_macro2::LineColumn) -> String {
    let mut out: Vec<String> = Vec::new();
    for (i, line) in text.lines().enumerate().skip(from.line - 1).take(to.line + 1 - from.line) {
        // Columns count characters.
        let start = if i + 1 == from.line { from.column } else { 0 };
        let end = if i + 1 == to.line { to.column } else { usize::MAX };
        out.push(line.chars().take(end).skip(start).collect());
    }
    let indent = out.iter().skip(1).filter(|l| !l.trim().is_empty()).map(|l| l.len() - l.trim_start().len()).min().unwrap_or(0);
    for line in out.iter_mut().skip(1) {
        *line = line.get(indent..).unwrap_or("").to_string();
    }
    out.join("\n").trim_end().to_string()
}
