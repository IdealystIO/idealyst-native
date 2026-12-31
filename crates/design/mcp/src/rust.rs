//! Components read from Rust source, as a project's designs use them
//! (docs/specs/3868-design-primitives.md §9.6). `design-source` reads them;
//! [`Catalogued`] holds them; here is what a design's check, drawing and
//! generated code need beside that:
//! - [`reach`]: every definition some roots draw, through design files and
//!   Rust alike;
//! - [`settle`]: the Rust ones as this design draws them, with the library
//!   tokens they read;
//! - [`findings`]: what the check says of the Rust a design file places;
//! - [`open`], [`check`] and [`root`]: a Rust component opened by itself
//!   (D-83);
//! - [`by_namespace`], [`declarative`], [`describe`] and [`crates`]: what the
//!   tools and the studio list.
//!
//! When a design file and a Rust component are both `app::Badge`, the
//! design file's is used everywhere (D-82).

use std::collections::{BTreeMap, BTreeSet};

use design_codegen::v3::RustComponent;
use design_model::v3::{
    self, settle_tokens, DefKind, DefaultMode, Definition, LibraryTokens, NodeKind, PropType, ResolvedTheme, Scope, Sheet, TokenUses, ToneGroup, FORMAT_3,
};
use design_model::vocab::{SourceComponent, Vocabulary, PROJECT_CRATE};
use design_model::Severity;
use serde_json::{json, Value as Json};

use crate::format3::{manifest, Catalogued, Checked, Problem, Project, ProjectScope, ThemeView, PROJECT_PREFIX};

/// Something drawn: a definition of a design file, or a Rust component by
/// its path.
#[derive(Clone, Debug)]
pub enum Start<'a> {
    File(&'a str, &'a Definition),
    Rust(&'a str),
}

/// Everything some roots draw.
#[derive(Clone, Debug, Default)]
pub struct Reached<'a> {
    /// The design files' definitions, each with its file, by the key a node
    /// names it by; a screen by its file.
    pub files: BTreeMap<String, (&'a str, &'a Definition)>,
    /// The declarative Rust components, by path.
    pub rust: BTreeSet<String>,
    /// The components placed as Rust, by path, with every prop a caller may
    /// give or gives.
    pub natives: BTreeMap<String, Vec<String>>,
}

/// The key of a design file's definition: `app::<Name>`, or a screen's file.
pub fn key(file: &str, def: &Definition) -> String {
    match def.kind {
        DefKind::Screen => file.to_owned(),
        DefKind::Component => format!("{PROJECT_PREFIX}{}", def.name),
    }
}

/// Follow what `starts` place to the last definition.
pub fn reach<'a>(project: &'a Project, catalogued: &Catalogued, starts: impl IntoIterator<Item = Start<'a>>) -> Reached<'a> {
    let named: BTreeMap<String, (&str, &Definition)> = project.definitions().map(|(file, d)| (format!("{PROJECT_PREFIX}{}", d.name), (file, d))).collect();
    let mut out = Reached::default();
    let mut paths: Vec<String> = Vec::new();
    let mut files: Vec<(&'a str, &'a Definition)> = Vec::new();
    for start in starts {
        match start {
            Start::File(file, def) => files.push((file, def)),
            Start::Rust(path) => paths.push(path.to_owned()),
        }
    }
    loop {
        let def: &Definition = if let Some((file, def)) = files.pop() {
            if out.files.insert(key(file, def), (file, def)).is_some() {
                continue;
            }
            def
        } else if let Some(path) = paths.pop() {
            let Some(def) = catalogued.source.component(&path).and_then(|c| c.definition.as_ref()) else { continue };
            if !out.rust.insert(path) {
                continue;
            }
            def
        } else {
            return out;
        };
        for node in def.nodes() {
            let (path, native) = match node.kind() {
                Some(NodeKind::Component(path)) => (path, false),
                Some(NodeKind::Native(path)) => (path, true),
                _ => continue,
            };
            if !native {
                if let Some(found) = named.get(path) {
                    files.push(*found);
                    continue;
                }
                if catalogued.source.component(path).is_some_and(|c| c.definition.is_some()) {
                    paths.push(path.to_owned());
                    continue;
                }
            }
            let known = || catalogued.source.component(path).map(SourceComponent::prop_names).or_else(|| catalogued.natives.get(path).cloned());
            let props = out.natives.entry(path.to_owned()).or_insert_with(|| known().unwrap_or_default());
            for name in node.props.keys().chain(node.slots.keys()) {
                if !props.contains(name) {
                    props.push(name.clone());
                }
            }
        }
    }
}

/// What a definition read from Rust is checked against: the components,
/// functions and tokens its own crate has, whatever the design has.
pub struct RustScope<'a> {
    catalogued: &'a Catalogued,
    design: &'a ProjectScope<'a>,
    theme: ResolvedTheme,
}

impl<'a> RustScope<'a> {
    /// `library` is what the definitions read of their libraries' tokens.
    pub fn new(design: &'a ProjectScope<'a>, catalogued: &'a Catalogued, library: &LibraryTokens) -> RustScope<'a> {
        RustScope { catalogued, design, theme: design.view.theme().with_library(library) }
    }
}

impl Scope for RustScope<'_> {
    fn token_kind(&self, name: &str) -> Option<String> {
        self.theme.token_kind(name)
    }

    fn tone_group(&self, group: &str) -> Option<ToneGroup> {
        self.theme.tone_group(group)
    }

    fn definition(&self, path: &str) -> Option<&Definition> {
        self.design.file(path).or_else(|| self.catalogued.source.component(path)?.definition.as_ref())
    }

    fn native(&self, path: &str) -> Option<Vec<String>> {
        self.catalogued.source.component(path).map(SourceComponent::prop_names).or_else(|| self.catalogued.natives.get(path).cloned())
    }

    fn exported_sheet(&self, path: &str) -> Option<&Sheet> {
        let (component, sheet) = path.rsplit_once('.')?;
        self.definition(component)?.sheets.get(sheet)
    }

    fn action(&self, name: &str) -> Option<Vec<PropType>> {
        let read = self.catalogued.source.functions.iter().find(|f| f.action == name);
        read.map(|f| f.args.iter().map(|(_, ty)| ty.clone()).collect()).or_else(|| self.design.action(name))
    }

    fn function(&self, path: &str) -> Option<Vec<PropType>> {
        let read = self.catalogued.source.functions.iter().find(|f| f.path == path);
        read.map(|f| f.args.iter().map(|(_, ty)| ty.clone()).collect()).or_else(|| self.design.function(path))
    }

    fn route(&self, id: &str) -> Option<bool> {
        self.design.route(id)
    }
}

/// Rust definitions as one design draws them.
#[derive(Clone, Debug, Default)]
pub struct Settled {
    /// By path.
    pub definitions: BTreeMap<String, Definition>,
    /// The tokens they read, with their libraries' values.
    pub tokens: LibraryTokens,
}

/// The Rust definitions at `paths` with the tokens each reads. A token the
/// design has under another kind is renamed, and one placing a component
/// whose definition can't be read places it as Rust.
pub fn settle(paths: &BTreeSet<String>, design: &ProjectScope, catalogued: &Catalogued) -> Settled {
    let mut out = Settled::default();
    for path in paths {
        if let Some((c, def)) = catalogued.source.component(path).and_then(|c| Some((c, c.definition.clone()?))) {
            out.add(c, def, design, catalogued);
        }
    }
    out
}

impl Settled {
    /// Add `def`, a definition of `c`'s crate, at `c`'s path.
    pub fn add(&mut self, c: &SourceComponent, mut def: Definition, design: &ProjectScope, catalogued: &Catalogued) {
        let scope = RustScope::new(design, catalogued, &LibraryTokens::default());
        let uses = TokenUses::of(&def, manifest(), &scope);
        let uses = settle_tokens(&mut def, &uses, design);
        let none = LibraryTokens::default();
        self.tokens.extend(catalogued.source.krate(&c.krate).map_or(&none, |k| &k.tokens).pick(&uses));
        for node in &mut def.body {
            node.visit_mut(&mut |n| {
                let unread = matches!(n.kind(), Some(NodeKind::Component(p)) if scope.definition(p).is_none());
                n.native |= unread;
            });
        }
        self.definitions.insert(c.path.clone(), def);
    }
}

/// What the check says of the Rust components the design file `def` at
/// `file` places, each at the first node placing it: a source file that is
/// broken now, and the tokens that draw with a library's value or none
/// (D-84). A token is named once per file.
pub fn findings(project: &Project, file: &str, def: &Definition, design: &ProjectScope, catalogued: &Catalogued) -> Vec<Problem> {
    let mut out: Vec<Problem> = Vec::new();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut told: BTreeSet<String> = BTreeSet::new();
    let theme = design.view.theme();
    for node in def.nodes() {
        let Some(NodeKind::Component(path)) = node.kind() else { continue };
        if design.file(path).is_some() || !seen.insert(path) {
            continue;
        }
        let Some(c) = catalogued.placeable(path) else { continue };
        if c.declarative && c.definition.is_none() {
            out.push(Problem { node: Some(node.id.clone()), ..Problem::file_error("rust-source", file, unread(c)) });
            continue;
        }
        let reached = reach(project, catalogued, [Start::Rust(path)]);
        broken(&reached.rust, catalogued, &mut out);
        let lacking = settle(&reached.rust, design, catalogued).tokens.lacking(Some(&theme));
        let mut warn = |rule: &str, tokens: Vec<String>, why: &str| {
            let new: Vec<String> = tokens.into_iter().filter(|t| told.insert(t.clone())).map(|t| format!("`{t}`")).collect();
            if !new.is_empty() {
                let message = format!("`{path}` reads tokens this design's theme doesn't have, so {why}: {}", new.join(", "));
                out.push(Problem { severity: "warning", node: Some(node.id.clone()), ..Problem::file_error(rule, file, message) });
            }
        };
        warn("library-token", lacking.library, "they draw with its library's starting value in every mode. Declare them in the token set and theme to choose their values");
        warn("unread-token", lacking.unread, "they draw as nothing: no value for them can be read. Declare them in the token set and theme");
    }
    out
}

/// Why a declarative component has no definition.
fn unread(c: &SourceComponent) -> String {
    match c.errors.is_empty() {
        true => format!("`{}` can't be read from {}", c.path, place(c)),
        false => format!("`{}` can't be read: {}", c.path, c.errors.join("; ")),
    }
}

/// Add each source problem in a file that holds one of `paths`.
fn broken(paths: &BTreeSet<String>, catalogued: &Catalogued, out: &mut Vec<Problem>) {
    let files: BTreeSet<&str> = paths.iter().filter_map(|p| catalogued.source.component(p)).map(|c| c.file.as_str()).collect();
    for p in source_problems(catalogued).into_iter().filter(|p| files.contains(p.file.as_str())) {
        if !out.contains(&p) {
            out.push(p);
        }
    }
}

/// Every problem of the project's source now, as the check reports it.
pub fn source_problems(catalogued: &Catalogued) -> Vec<Problem> {
    let record = |p: &design_source::Problem| Problem { line: (p.line > 0).then_some(p.line), ..Problem::file_error("rust-source", &p.file, p.message.clone()) };
    catalogued.problems.iter().map(record).collect()
}

/// `src/ui/badge.rs:12`.
pub fn place(c: &SourceComponent) -> String {
    format!("{}:{}", c.file, c.line)
}

/// What a path given to a tool opens.
#[derive(Clone, Debug)]
pub enum Opened<'a> {
    /// A design file, by its path in the project.
    File(String),
    Rust(&'a SourceComponent),
}

/// What `path` opens (D-83). A Rust component is named as a design places
/// it, `idea_ui::Divider`, or by its file, `src/ui/badge.rs::Badge`; one the
/// design can't place opens too. `app::Badge` is the design file's when one
/// has it. The error says why nothing answers to it.
pub fn open<'a>(project: &Project, catalogued: &'a Catalogued, path: &str) -> Result<Opened<'a>, String> {
    if !names_rust(path) {
        return Ok(Opened::File(path.to_owned()));
    }
    let own = path.strip_prefix(PROJECT_PREFIX).and_then(|name| project.definitions().find(|(_, d)| d.name == name));
    if let Some((file, _)) = own {
        return Ok(Opened::File(file.to_owned()));
    }
    let found = match by_file(path) {
        Some((file, name)) => catalogued.source.components.iter().find(|c| c.file == file && c.name == name),
        None => catalogued.source.component(path),
    };
    found.map(Opened::Rust).ok_or_else(|| {
        let mut why = match by_file(path) {
            Some((file, name)) => format!("{file} has no component `{name}`"),
            None => format!("no component `{path}`; vocabulary with kind component lists them"),
        };
        for note in &catalogued.notes {
            why += &format!("\n{note}");
        }
        for p in &catalogued.problems {
            why += &format!("\n{}:{}: {}", p.file, p.line, p.message);
        }
        why
    })
}

/// Whether `path` is spelled as a Rust component is, not as a file.
pub fn names_rust(path: &str) -> bool {
    path.contains("::") && !path.ends_with(".json")
}

fn by_file(path: &str) -> Option<(String, &str)> {
    let (file, name) = path.rsplit_once(".rs::")?;
    Some((format!("{file}.rs"), name))
}

/// Why a tool that writes or reads design files won't take a Rust one.
pub fn read_only(path: &str) -> String {
    format!("`{path}` is Rust, which is read only here: edit its source file, and the preview draws the save. design_check and design_preview take it, and vocabulary with kind component gives its props")
}

/// The native node catalog of the renderer `vocab` lists (§8.7, D-91): each
/// component it can build, by the path a placement uses (D-63), with the
/// spelling through its module, which names it too.
pub fn native_catalog(vocab: &Vocabulary, catalogued: &Catalogued) -> BTreeMap<String, String> {
    let spelled = speller(catalogued);
    vocab.components.iter().map(|c| (spelled(c.path.clone()), spelled(format!("{}::{}", c.module_path, c.name)))).collect()
}

/// A crate's own path as the project's placements spell it: the project's
/// with `app::`, a renamed crate's with the project's name for it.
fn speller(catalogued: &Catalogued) -> impl Fn(String) -> String + '_ {
    let renamed = renamed(catalogued);
    move |path| {
        let through_a_rename = || {
            let (krate, rest) = path.split_once("::")?;
            let (app, _) = renamed.iter().find(|(_, lib)| *lib == krate)?;
            Some(format!("{app}::{rest}"))
        };
        catalogued.own_path(&path).or_else(through_a_rename).unwrap_or(path)
    }
}

/// The native node catalog of a renderer that has `previews`
/// (`module::path::Name`), by the path a placement uses, sorted. As
/// design-live lists its own: two components of one name in one crate are
/// listed by their module paths.
pub fn previews_catalog(previews: &[String], catalogued: &Catalogued) -> Vec<String> {
    let short = |path: &str| Some(format!("{}::{}", path.split_once("::")?.0, path.rsplit_once("::")?.1));
    let mut named: BTreeMap<String, usize> = BTreeMap::new();
    for path in previews.iter().filter_map(|p| short(p)) {
        *named.entry(path).or_default() += 1;
    }
    let spelled = speller(catalogued);
    let own = |path: &String| short(path).filter(|s| named[s] == 1).unwrap_or_else(|| path.clone());
    let found: BTreeSet<String> = previews.iter().map(|p| spelled(own(p))).collect();
    found.into_iter().collect()
}

/// `vocabulary`'s mark for a native component: whether the preview's
/// renderer draws it or the native node box.
pub fn preview_mark(catalog: &BTreeMap<String, String>, path: &str) -> &'static str {
    match catalog.contains_key(path) || catalog.values().any(|module| module == path) {
        true => "draws",
        false => BOXED,
    }
}

/// [`preview_mark`] of a component the renderer can't build.
pub const BOXED: &str = "box";

/// `vocabulary`'s component list, grouped by namespace (§5.5): `app`, the
/// project's design files (`own`, a line each) and its Rust, and after it
/// each crate it can place from. Each native component is marked with what
/// the preview does with it ([`preview_mark`]), when its renderer's
/// `catalog` is known.
pub fn by_namespace(
    project: &Project,
    own: Vec<String>,
    catalogued: &Catalogued,
    catalog: Option<&BTreeMap<String, String>>,
    keep: impl Fn(&str) -> bool,
) -> Vec<String> {
    let files: BTreeSet<String> = project.definitions().map(|(_, d)| format!("{PROJECT_PREFIX}{}", d.name)).collect();
    let mut crates: BTreeMap<&str, (Vec<&str>, Vec<&str>)> = BTreeMap::new();
    for path in catalogued.natives.keys().map(String::as_str).filter(|p| keep(p) && !files.contains(*p)) {
        let (declarative, native) = crates.entry(path.split("::").next().unwrap_or(path)).or_default();
        let read = catalogued.source.component(path).is_some_and(|c| c.declarative);
        if read { declarative } else { native }.push(path);
    }
    const NATIVE: &str = "native (Rust, placed with \"native\": true)";
    let mut lines = Vec::new();
    let app = crates.remove(PROJECT_CRATE).unwrap_or_default();
    if !own.is_empty() || !app.0.is_empty() || !app.1.is_empty() {
        lines.push("app (this project):".to_string());
        lines.extend(own.into_iter().map(|l| format!("  {l}")));
        crates.insert(PROJECT_CRATE, app);
    }
    let group = |(declarative, native): &(Vec<&str>, Vec<&str>)| {
        let line = |what: &str, paths: Vec<String>| (!paths.is_empty()).then(|| format!("  {what}: {}", paths.join(", ")));
        let marked = |path: &&str| match catalog {
            Some(catalog) => format!("{path} ({})", preview_mark(catalog, path)),
            None => path.to_string(),
        };
        let declarative = declarative.iter().map(|p| p.to_string()).collect();
        [line("declarative", declarative), line(NATIVE, native.iter().map(marked).collect())].into_iter().flatten().collect::<Vec<_>>()
    };
    lines.extend(crates.remove(PROJECT_CRATE).iter().flat_map(group));
    for (krate, paths) in &crates {
        lines.push(format!("{krate}:"));
        lines.extend(group(paths));
    }
    lines
}

/// `vocabulary` with kind `declarative`: every declarative component there
/// is, those of crates the project reaches only through another included,
/// by crate.
pub fn declarative(project: &Project, own: Vec<String>, catalogued: &Catalogued, keep: impl Fn(&str) -> bool) -> Vec<String> {
    let files: BTreeSet<String> = project.definitions().map(|(_, d)| format!("{PROJECT_PREFIX}{}", d.name)).collect();
    let source = &catalogued.source;
    let line = |c: &SourceComponent| {
        let doc = c.doc.lines().next().unwrap_or("");
        let mut out = format!("  {} ({})", c.path, place(c));
        if c.private {
            out += ", private to its crate";
        }
        if c.definition.is_none() {
            out += &format!(", {}", unread(c));
        }
        match doc.is_empty() {
            true => out,
            false => format!("{out}: {doc}"),
        }
    };
    let of = |krate: &str| -> Vec<String> {
        source.components.iter().filter(|c| c.krate == krate && c.declarative && keep(&c.path) && !files.contains(&c.path)).map(line).collect()
    };
    let mut lines = Vec::new();
    let mut app: Vec<String> = own.into_iter().map(|l| format!("  {l}")).collect();
    app.extend(of(PROJECT_CRATE));
    if !app.is_empty() {
        lines.push("app (this project):".to_string());
        lines.extend(app);
    }
    for krate in source.crates.iter().filter(|k| k.name != PROJECT_CRATE) {
        let found = of(&krate.name);
        if !found.is_empty() {
            let add = if krate.direct { String::new() } else { format!(", add `{}` to Cargo.toml to place it", krate.package) };
            lines.push(format!("{} ({} {}{add}):", krate.name, krate.package, krate.version));
            lines.extend(found);
        }
    }
    lines
}

/// `vocabulary`'s entry for one Rust component.
pub fn describe(c: &SourceComponent, catalogued: &Catalogued) -> Json {
    let mut out = json!({
        "component": c.path,
        "declarative": c.declarative,
        "file": place(c),
        "doc": c.doc,
    });
    if let Some(krate) = catalogued.source.krate(&c.krate).filter(|k| k.name != PROJECT_CRATE) {
        out["crate"] = json!(format!("{} {}", krate.package, krate.version));
    }
    out["placement"] = match catalogued.unplaceable(&c.path) {
        Some(why) => json!(why),
        None if c.definition.is_some() => json!("{\"c\": path, \"props\": …}"),
        None => json!("native: {\"c\": path, \"native\": true, \"props\": …}"),
    };
    match &c.definition {
        Some(def) => {
            out["props"] = json!(def.props);
            out["restyle_slots"] = json!(def.sheets.keys().collect::<Vec<_>>());
        }
        None => {
            out["props"] = json!(c.props);
            if !c.rust_props.is_empty() {
                out["set_in_rust"] = json!(c.rust_props);
            }
        }
    }
    if !c.errors.is_empty() {
        out["errors"] = json!(c.errors);
    }
    out
}

/// The check of a Rust component by itself. One that isn't declarative has
/// nothing for it to read: the compiler checked it.
pub fn check(project: &Project, c: &SourceComponent, catalogued: &Catalogued) -> Checked {
    let (def, at) = match (&c.definition, c.declarative) {
        (Some(def), _) => (def, place(c)),
        (None, true) => {
            let mut problems: Vec<Problem> = Vec::new();
            broken(&BTreeSet::from([c.path.clone()]), catalogued, &mut problems);
            if problems.is_empty() {
                problems.push(Problem { line: Some(c.line as usize), ..Problem::file_error("rust-source", &c.file, unread(c)) });
            }
            return Checked::of(&c.file, problems, &[]);
        }
        (None, false) => {
            let note = format!("`{}` is written in Rust ({}), so the compiler is its check. Its props set here: {}.", c.path, place(c), names(c.props.iter().map(|p| p.name.as_str())));
            return Checked::of(&c.file, Vec::new(), &[note]);
        }
    };
    let design = project.scope(&c.file, catalogued);
    let reached = reach(project, catalogued, [Start::Rust(&c.path)]);
    let settled = settle(&reached.rust, &design, catalogued);
    let mut problems = Vec::new();
    broken(&reached.rust, catalogued, &mut problems);
    problems.extend(refusals(&BTreeMap::from([(c.path.clone(), def.clone())]), &design, catalogued, &settled.tokens));
    let lacking = settled.tokens.lacking(Some(&design.view.theme()));
    let mut notes = vec![format!("`{}` is read from {at}: edit it there.", c.path)];
    let mut note = |tokens: Vec<String>, how: &str| {
        if !tokens.is_empty() {
            notes.push(format!("Tokens it reads that this design's theme doesn't have, {how}: {}.", names(tokens.iter().map(String::as_str))));
        }
    };
    note(lacking.library, "drawn with its library's starting value in every mode");
    note(lacking.unread, "drawn as nothing");
    Checked::of(&c.file, problems, &notes)
}

fn names<'a>(list: impl Iterator<Item = &'a str>) -> String {
    let list: Vec<String> = list.map(|n| format!("`{n}`")).collect();
    if list.is_empty() {
        "none".into()
    } else {
        list.join(", ")
    }
}

/// The errors of Rust definitions about to be drawn. The compiler checked
/// what they name, so one means the source was misread.
pub fn refusals(definitions: &BTreeMap<String, Definition>, design: &ProjectScope, catalogued: &Catalogued, library: &LibraryTokens) -> Vec<Problem> {
    let scope = RustScope::new(design, catalogued, library);
    let mut out = Vec::new();
    for (path, def) in definitions {
        let Some(c) = catalogued.source.component(path) else { continue };
        for d in v3::check_rust(def, manifest(), &scope).into_iter().filter(|d| d.severity == Severity::Error) {
            let message = format!("`{path}`: {}", d.message);
            out.push(Problem { line: Some(c.line as usize), node: d.node, at: d.at, ..Problem::file_error(&d.code, &c.file, message) });
        }
    }
    out
}

/// What draws a Rust component opened by itself: its definition, or for one
/// that isn't declarative a definition that only places it, passing on every
/// prop, slot and event the format has.
pub fn root(c: &SourceComponent, catalogued: &Catalogued) -> Result<Definition, String> {
    if let Some(def) = &c.definition {
        return Ok(def.clone());
    }
    let examples = catalogued.examples.get(&c.path);
    let mut decls = Vec::new();
    let (mut props, mut slots, mut children) = (serde_json::Map::new(), serde_json::Map::new(), Vec::new());
    for p in &c.props {
        let mut decl = p.clone();
        let name = &p.name;
        match &p.ty {
            PropType::Children => children.push(json!({"id": name, "slot": name})),
            PropType::Slot => {
                slots.insert(name.clone(), json!([{"id": name, "slot": name}]));
            }
            PropType::Event(_) => {
                props.insert(name.clone(), json!({"emit": name}));
            }
            // The check reads any `on_` prop as a handler.
            _ if name.starts_with("on_") => continue,
            ty => {
                // Its own default stands until a value is chosen, and one
                // that needs a value has its docs preview's.
                let example = examples.and_then(|e| e.get(name)).and_then(|v| serde_json::from_value::<v3::Literal>(v.clone()).ok());
                decl.default = example.filter(|v| matches!((ty, v), 
                    (PropType::Text, v3::Literal::Text(_)) | (PropType::Bool, v3::Literal::Bool(_)) | (PropType::Number, v3::Literal::Number(_)))
                    || matches!((ty, v), (PropType::Choice(keys), v3::Literal::Choice(k)) if keys.contains(k)));
                decl.optional = decl.default.is_none();
                props.insert(name.clone(), json!({"prop": name}));
            }
        }
        decls.push(decl);
    }
    let node = json!({"id": "component", "c": c.path, "native": true, "props": props, "slots": slots, "children": children});
    let def = json!({"format": FORMAT_3, "kind": "component", "name": c.name, "doc": c.doc, "props": decls, "body": [node]});
    Definition::load(&def.to_string())
}

/// What `design_generate` writes for each Rust component a design may place.
/// The project's own that a design file also defines are left to it.
pub fn imports(project: &Project, catalogued: &Catalogued) -> BTreeMap<String, RustComponent> {
    let own: BTreeSet<String> = project.definitions().map(|(_, d)| format!("{PROJECT_PREFIX}{}", d.name)).collect();
    let placed = catalogued.source.components.iter().filter(|c| !own.contains(&c.path) && catalogued.placeable(&c.path).is_some());
    placed
        .map(|c| {
            let rust = RustComponent { import: c.import.clone(), definition: c.definition.clone(), choices: c.choices.clone(), reactive: c.reactive.clone() };
            (c.path.clone(), rust)
        })
        .collect()
}

/// The dependency crates a design can place from (S-9), each with its public
/// components: `{"name", "package", "version", "components": [{"path",
/// "name", "declarative", "file", "line", "errors"}]}` by name. A crate with
/// none isn't listed, nor is the project's own.
pub fn crates(catalogued: &Catalogued) -> Vec<Json> {
    let source = &catalogued.source;
    let mut out = Vec::new();
    for krate in source.crates.iter().filter(|k| k.direct && k.name != PROJECT_CRATE) {
        let components: Vec<Json> = source
            .components
            .iter()
            .filter(|c| c.krate == krate.name && !c.private)
            .map(|c| json!({"path": c.path, "name": c.name, "declarative": c.declarative, "file": c.file, "line": c.line, "errors": c.errors}))
            .collect();
        if !components.is_empty() {
            out.push(json!({"name": krate.name, "package": krate.package, "version": krate.version, "components": components}));
        }
    }
    out
}

/// The crates the project calls by another name than their own: its name →
/// the crate's. A renderer that links the crate knows it by the second.
pub fn renamed(catalogued: &Catalogued) -> BTreeMap<String, String> {
    let direct = catalogued.source.crates.iter().filter(|k| k.direct && k.name != PROJECT_CRATE);
    direct.filter(|k| k.name != k.lib()).map(|k| (k.name.clone(), k.lib().to_owned())).collect()
}

impl ThemeView {
    /// The tokens and groups as a theme with no values, which is all that a
    /// token's kind is read from.
    pub fn theme(&self) -> ResolvedTheme {
        ResolvedTheme {
            name: String::new(),
            kinds: self.kinds.clone(),
            groups: self.groups.clone(),
            modes: Vec::new(),
            default_mode: DefaultMode::System,
        }
    }
}
