//! From what the crates' source gave to a [`SourceCatalog`]: names as the
//! project writes them, definitions, and what a caller in Rust needs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use catalog_scan::plan::Graph;
use catalog_scan::read::{link, CrateRead, Linked};
use design_manifest::Manifest;
use design_model::v3::{resolve, Definition, Library, LibraryTokens, PropDecl, PropType};
use design_model::has_errors;
use design_model::vocab::{FnSpec, SourceCatalog, SourceComponent, SourceCrate, SourceTheme, PROJECT_CRATE};
use mcp_catalog::{ComponentEntry, ResolvedCatalog};
use serde_json::Value as Json;

use crate::tokens::Themes;
use crate::{closure, Problem};

/// The crates of one read, and how the project spells what is in them.
struct Names<'a> {
    graph: &'a Graph,
    set: &'a [usize],
    linked: &'a Linked,
    /// Each component's declared path → its path in a design.
    components: HashMap<String, String>,
}

impl Names<'_> {
    /// The read crate whose own name is `krate`.
    fn krate(&self, krate: &str) -> Option<usize> {
        self.set.iter().copied().find(|&i| self.graph.crates[i].scan.name == krate)
    }

    /// What paths into crate `i` start with.
    fn namespace(&self, i: usize) -> &str {
        let k = &self.graph.crates[i];
        k.namespace.as_deref().unwrap_or(&k.scan.name)
    }

    /// `path`, in the crates' own names, as a design writes it.
    fn spelled(&self, path: &str) -> String {
        match path.split_once("::").and_then(|(krate, rest)| Some((self.krate(krate)?, rest))) {
            Some((i, rest)) => format!("{}::{rest}", self.namespace(i)),
            None => path.to_string(),
        }
    }

    /// `path`, in the crates' own names, as the project's Rust imports it.
    fn imported(&self, path: &str) -> String {
        let spelled = self.spelled(path);
        match spelled.strip_prefix(PROJECT_CRATE).filter(|rest| rest.starts_with("::")) {
            Some(rest) => format!("crate{rest}"),
            None => spelled,
        }
    }
}

pub(crate) fn build(
    graph: &Graph,
    set: &[usize],
    read: &HashMap<PathBuf, CrateRead>,
    shipped: &mut Themes,
    manifest: &Manifest,
    dir: &Path,
) -> (SourceCatalog, Vec<Problem>) {
    let reads: Vec<_> = set.iter().filter_map(|&i| Some((&graph.crates[i].scan, read.get(&graph.crates[i].dir)?))).collect();
    let linked = link(&reads);
    let shown = |file: &Path| file.strip_prefix(dir).unwrap_or(file).components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/").replacen("//", "/", 1);

    let mut problems: Vec<Problem> = Vec::new();
    for &i in set.iter().filter(|&&i| graph.crates[i].local) {
        for p in read.get(&graph.crates[i].dir).into_iter().flat_map(CrateRead::problems) {
            problems.push(Problem { file: shown(&p.file), line: p.line, message: p.message.clone() });
        }
    }

    let catalog = ResolvedCatalog::build_from_parts(linked.parts.clone());
    let mut names = Names { graph, set, linked: &linked, components: HashMap::new() };
    names.components = component_paths(&names, catalog.entries());

    let mut components: Vec<SourceComponent> = Vec::new();
    for entry in catalog.entries() {
        let Some(i) = names.krate(mcp_catalog::origin_crate(entry.module_path)) else { continue };
        components.push(component(entry, i, &names, &catalog, &problems, &shown));
    }
    components.sort_by(|a, b| (&a.krate, &a.path).cmp(&(&b.krate, &b.path)));

    let functions = catalog
        .declarative_fns()
        .iter()
        .filter_map(|f| {
            let types = catalog.declarative_fn_args(f).ok()?;
            let args = f
                .args
                .iter()
                .zip(types)
                .map(|(a, ty)| Some((a.name.to_string(), serde_json::from_value(ty).ok()?)))
                .collect::<Option<Vec<_>>>()?;
            let numbers = if f.args.iter().all(|a| a.number.is_empty()) { Vec::new() } else { f.args.iter().map(|a| a.number.to_string()).collect() };
            let path = names.spelled(&format!("{}::{}", f.module_path, f.name));
            Some(FnSpec { path, action: f.action.into(), doc: f.doc.trim().into(), args, numbers })
        })
        .collect();

    let (themes, theirs) = theme_list(&names, manifest, &shown);
    problems.extend(theirs);

    let mut crates: Vec<SourceCrate> = Vec::new();
    for &i in set {
        let krate = &graph.crates[i];
        let name = names.namespace(i).to_string();
        let mut tokens = LibraryTokens::default();
        if components.iter().any(|c| c.krate == name && c.definition.is_some()) {
            for d in closure(graph, i) {
                // The project's own theme is the design's.
                if Some(d) != graph.root {
                    tokens.extend(match starting(&themes, names.namespace(d), manifest) {
                        Some(tokens) => tokens,
                        None => shipped.of(&graph.crates[d].dir, manifest),
                    });
                }
            }
        }
        let own_name = if krate.scan.name == name { String::new() } else { krate.scan.name.clone() };
        crates.push(SourceCrate { name, own_name, package: krate.package.clone(), version: krate.version.clone(), direct: krate.namespace.is_some(), tokens });
    }
    crates.sort_by(|a, b| a.name.cmp(&b.name));
    (SourceCatalog { crates, components, functions, themes }, problems)
}

/// The crates' `#[theme]` themes as a design names them, and what is wrong
/// with those of the crates that can change.
fn theme_list(names: &Names, manifest: &Manifest, shown: &dyn Fn(&Path) -> String) -> (Vec<SourceTheme>, Vec<Problem>) {
    let (read, wrong) = crate::themes::read(names.linked);
    let local = |file: &Path| names.set.iter().any(|&i| names.graph.crates[i].local && file.starts_with(&names.graph.crates[i].dir));
    let mut problems: Vec<Problem> =
        wrong.into_iter().filter(|p| local(&p.file)).map(|p| Problem { file: shown(&p.file), line: p.line, message: p.message }).collect();
    let mut themes: Vec<(SourceTheme, std::path::PathBuf)> = read
        .into_iter()
        .filter_map(|mut t| {
            let i = names.krate(&t.krate)?;
            t.theme.name = names.spelled(&t.theme.name);
            t.theme.extends = t.theme.extends.map(|base| names.spelled(&base));
            let own = Some(i) == names.graph.root;
            let fns = t
                .fns
                .into_iter()
                .filter_map(|(mode, path)| {
                    let public = names.linked.theme_fn(&path).or_else(|| own.then(|| path.clone()))?;
                    names.graph.crates[i].namespace.is_some().then(|| (mode, names.imported(&public)))
                })
                .collect();
            let krate = names.namespace(i).to_string();
            Some((SourceTheme { krate, file: shown(&t.file), line: t.line as u32, tokens: t.set, theme: t.theme, fns }, t.file))
        })
        .collect();
    // A theme that doesn't resolve isn't one: a formula naming no token, or
    // one that isn't a colour.
    let library = library(themes.iter().map(|(t, _)| t));
    themes.retain(|(t, file)| {
        let (resolved, found) = resolve(t.path(), &library, manifest);
        let ok = resolved.is_some() && !has_errors(&found);
        if !ok && local(file) {
            let errors = found.iter().filter(|d| d.severity == design_model::Severity::Error);
            problems.extend(errors.map(|d| Problem { file: t.file.clone(), line: t.line as usize, message: d.message.clone() }));
        }
        ok
    });
    let mut themes: Vec<SourceTheme> = themes.into_iter().map(|(t, _)| t).collect();
    themes.sort_by(|a, b| (&a.krate, a.path()).cmp(&(&b.krate, b.path())));
    (themes, problems)
}

fn library<'t>(themes: impl Iterator<Item = &'t SourceTheme>) -> Library {
    let mut library = Library::new();
    for t in themes {
        library.add(t.theme.clone(), t.tokens.clone());
    }
    library
}

/// Every token of the first theme of the crate `krate`, at its starting
/// mode; `None` for a crate that declares none.
fn starting(themes: &[SourceTheme], krate: &str, manifest: &Manifest) -> Option<LibraryTokens> {
    let theme = themes.iter().find(|t| t.krate == krate)?;
    let resolved = resolve(theme.path(), &library(themes.iter()), manifest).0?;
    Some(LibraryTokens::of_theme(&resolved))
}

/// Each component's path in a design: `<crate>::<Name>`, and the full module
/// path for a name its crate has twice, unless only one of the two can be
/// named from outside.
fn component_paths(names: &Names, entries: &[&'static ComponentEntry]) -> HashMap<String, String> {
    let mut by_name: BTreeMap<(usize, &str), Vec<String>> = BTreeMap::new();
    for e in entries {
        if let Some(i) = names.krate(mcp_catalog::origin_crate(e.module_path)) {
            by_name.entry((i, e.name)).or_default().push(format!("{}::{}", e.module_path, e.name));
        }
    }
    let mut out = HashMap::new();
    for ((i, name), paths) in by_name {
        let krate = &names.graph.crates[i].scan.name;
        let open: Vec<&String> = paths.iter().filter(|p| !names.linked.is_private(krate, p)).collect();
        let short = match (&paths[..], &open[..]) {
            ([one], _) => Some(one.clone()),
            (_, [one]) => Some((*one).clone()),
            _ => None,
        };
        for path in paths {
            let spelled = if short.as_ref() == Some(&path) { format!("{}::{name}", names.namespace(i)) } else { names.spelled(&path) };
            out.insert(path, spelled);
        }
    }
    out
}

fn component(
    entry: &ComponentEntry,
    i: usize,
    names: &Names,
    catalog: &ResolvedCatalog,
    problems: &[Problem],
    shown: &dyn Fn(&Path) -> String,
) -> SourceComponent {
    let krate = &names.graph.crates[i];
    let declared = format!("{}::{}", entry.module_path, entry.name);
    let file = shown(Path::new(entry.file));
    let declarative = catalog.declarative_entries().iter().any(|d| d.module_path == entry.module_path && d.name == entry.name);
    let mut errors: Vec<String> = Vec::new();
    let mut definition = None;
    if declarative {
        match catalog.declarative_definition_with_defaults(entry) {
            Some(json) => match define(json, names) {
                Ok(def) => definition = Some(def),
                Err(e) => errors.push(e),
            },
            None => errors.extend(catalog.declarative_verdict(entry).into_iter().flat_map(|v| v.reasons).map(|r| format!("{}: {}", r.at, r.message))),
        }
        errors.extend(problems.iter().filter(|p| p.file == file).map(|p| match p.line {
            0 => format!("{}: {}", p.file, p.message),
            line => format!("{}:{line}: {}", p.file, p.message),
        }));
    }

    let mut props = Vec::new();
    let mut rust_props = Vec::new();
    let mut events = BTreeMap::new();
    let mut choices = BTreeMap::new();
    let mut reactive = BTreeSet::new();
    for field in names.linked.parts.props_of(entry) {
        // `Reactive<T>`, by whatever path the macro spells it.
        let outer = field.type_str.split('<').next().unwrap_or_default();
        if outer.trim().rsplit("::").next().is_some_and(|name| name.trim() == "Reactive") {
            reactive.insert(field.name.to_string());
        }
        let read = format_prop(field.name, field.type_str, field.doc, entry.module_path, catalog);
        if let Some((PropDecl { ty: PropType::Event(_), .. }, _)) = &read {
            events.insert(field.name.to_string(), field.type_str.to_string());
        }
        if definition.is_some() {
            continue;
        }
        match read {
            Some((decl, choice)) => {
                choices.extend(choice.map(|c| (field.name.to_string(), c)));
                props.push(decl);
            }
            None => rust_props.push(field.name.to_string()),
        }
    }
    choices.extend(catalog.declarative_choices(entry));
    let choices = choices
        .into_iter()
        .filter_map(|(prop, ty)| {
            let path = catalog.choice_path(&ty, entry.module_path)?;
            // A framework type is the author surface's, whatever the project
            // calls that.
            let Some(from) = names.krate(path.split("::").next()?) else { return Some((prop, path)) };
            let own = Some(from) == names.graph.root;
            let public = names.linked.public_type(&path).or_else(|| own.then(|| path.clone()))?;
            names.graph.crates[from].namespace.is_some().then(|| (prop, names.imported(&public)))
        })
        .collect();

    let public = names.linked.public(&krate.scan.name, &declared).map(str::to_string).or_else(|| names.linked.public_type(&declared));
    SourceComponent {
        path: names.components[&declared].clone(),
        name: entry.name.to_string(),
        krate: names.namespace(i).to_string(),
        file,
        line: entry.line,
        doc: entry.docs.trim().to_string(),
        private: Some(i) != names.graph.root && names.linked.is_private(&krate.scan.name, &declared),
        declarative,
        definition,
        errors,
        import: names.imported(&public.unwrap_or(declared)),
        props,
        rust_props,
        choices,
        reactive,
        events,
    }
}

/// The catalog's definition (each prop a caller may leave out having its
/// type's default) with every component and function named as a
/// design names them.
fn define(json: Json, names: &Names) -> Result<Definition, String> {
    // As text: the model's ordered maps keep a document's order.
    let mut def = Definition::load(&json.to_string())?;
    for node in &mut def.body {
        node.visit_mut(&mut |n| {
            if let Some(c) = n.c.as_mut() {
                if let Some(path) = names.components.get(c.as_str()) {
                    *c = path.clone();
                } else if c.contains("::") {
                    // Of a crate that wasn't read, or a tag the scan can't
                    // follow (which a definition reads as the project's own):
                    // all that is known of it is this path.
                    *c = names.spelled(c);
                    n.native = true;
                }
            }
            n.props.values_mut().for_each(|v| calls(v, names));
        });
    }
    Ok(def)
}

fn calls(value: &mut Json, names: &Names) {
    match value {
        Json::Array(items) => items.iter_mut().for_each(|v| calls(v, names)),
        Json::Object(fields) => {
            if let Some(Json::String(path)) = fields.get_mut("call") {
                *path = names.spelled(path);
            }
            fields.values_mut().for_each(|v| calls(v, names));
        }
        _ => {}
    }
}

/// A Rust component's prop in the format, typed as the macro types a
/// declarative one's, with the name of its choice type if it is one. `None`
/// for a type the format doesn't have.
fn format_prop(name: &str, ty: &str, doc: &str, near: &str, catalog: &ResolvedCatalog) -> Option<(PropDecl, Option<String>)> {
    let ty: syn::Type = syn::parse_str(ty).ok()?;
    let ident: syn::Ident = syn::parse_str(name).ok()?;
    let sig: syn::Signature = syn::parse_quote!(fn Component(#ident: #ty) -> Element);
    let mut cx = runtime_macros_declarative::body::Cx::new("Component");
    let mut decl = runtime_macros_declarative::props::lower_signature(&sig, &[], &mut cx).pop().filter(|_| cx.reasons.is_empty())?;
    // The struct's field is what a caller writes already.
    decl["name"] = name.into();
    let choice = decl["type"]["choice_type"].as_str().map(str::to_string);
    decl["type"] = catalog.format_type(decl["type"].take(), near).ok()?;
    let mut decl: PropDecl = serde_json::from_value(decl).ok()?;
    decl.doc = doc.trim().to_string();
    let choice = choice.filter(|_| matches!(decl.ty, PropType::Choice(_)));
    Some((decl, choice))
}
