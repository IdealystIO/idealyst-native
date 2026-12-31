//! A project's format-3 design files (docs/specs/3868-design-primitives.md
//! §2, §4, §5): where they are, what kind each is, and the check each gets.
//!
//! The files live under `design/`:
//! - `design/tokens.json`: the token set (`"kind": "tokens"`), one per
//!   project;
//! - `design/themes/*.theme.json`: themes (`"kind": "theme"`);
//! - `design/**/*.component.json` and `*.screen.json`: definitions;
//! - `design/*.app.json`: apps (routes, navigator, token set, themes).
//!
//! Beside them are the themes written in Rust, the project's and its
//! dependencies' (§9.7): an app starts in one, or a theme file extends one,
//! by its path (`app::acme`, `idea_theme::idea`), and it brings its own
//! token set.
//!
//! The kind comes from the file's `kind` field, not its name, so a file
//! anywhere under `design/` is found. A file whose `format` isn't 3, or
//! that carries format 2's `kit` or `tree`, is format 2: retired (D-5),
//! refused by name with no migration.
//!
//! A definition is checked against the framework manifest and a
//! [`ProjectScope`]: the token kinds and tone groups of the theme it runs
//! under, the project's other definitions (placed as `app::<Name>`), the
//! components read from Rust, the project's and its dependencies' (a
//! declarative one placed by its path, [`crate::rust`], another with
//! `"native": true`), the functions marked `#[declarative_fn]` that a
//! handler may call, by path or by action name ([`Catalogued`]), and the
//! app's route ids. Which theme: the app's
//! starting theme when an app mounts the file (or the project has one
//! app); with no app and one theme, that theme; with several themes and no
//! app, only the tone groups and members every theme defines, so a
//! definition that passes resolves under each.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use design_manifest::Manifest;
use design_model::v3::{
    self, is_rust_theme, App, AppFiles, DefKind, Definition, Library, PropType, ResolvedTheme, Scope, Theme, TokenSet, ToneGroup, FORMAT_3,
};
use design_model::vocab::{ControlValue, FnSpec, SourceCatalog, SourceComponent, SourceTheme, Vocabulary, PROJECT_CRATE};
use design_model::{Diagnostic, Severity};
use design_source::Snapshot;
use serde_json::{json, Value as Json};

/// The folder format-3 design files live in.
pub const DESIGN_DIR: &str = "design";
/// The token set's conventional file.
pub const TOKENS_FILE: &str = "design/tokens.json";
/// The folder themes are written to.
pub const THEMES_DIR: &str = "design/themes";
/// How a definition in this project is placed: `app::<Name>`.
pub const PROJECT_PREFIX: &str = "app::";
/// What every tool says about a format-2 file.
pub const FORMAT_2_RETIRED: &str = "is a format-2 design. Format 2 and its kit tier are retired, with no migration (D-5 in docs/specs/3868-design-primitives.md); start a format-3 file with design_new";
/// How deep discovery looks under `design/`, and how many files it reads.
const MAX_DEPTH: usize = 6;
const MAX_FILES: usize = 2000;

/// The framework manifest, generated once per process from the framework
/// this binary links.
pub fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

/// What a design file is.
#[derive(Clone, Debug, PartialEq)]
pub enum File {
    Tokens(TokenSet),
    Theme(Theme),
    Definition(Definition),
    App(App),
}

impl File {
    pub fn kind(&self) -> &'static str {
        match self {
            File::Tokens(_) => "tokens",
            File::Theme(_) => "theme",
            File::Definition(d) if d.kind == DefKind::Screen => "screen",
            File::Definition(_) => "component",
            File::App(_) => "app",
        }
    }

    /// The file's text as it is saved.
    pub fn save(&self) -> String {
        match self {
            File::Tokens(t) => t.save(),
            File::Theme(t) => t.save(),
            File::Definition(d) => d.save(),
            File::App(a) => a.save(),
        }
    }
}

/// Parse a design file by its `kind`. Format 2 is refused by name.
pub fn parse(text: &str) -> Result<File, String> {
    let raw: Json = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let format = raw.get("format").and_then(Json::as_u64);
    if raw.get("kit").is_some() || raw.get("tree").is_some() || matches!(format, Some(1 | 2)) {
        return Err(FORMAT_2_RETIRED.into());
    }
    if format != Some(FORMAT_3 as u64) {
        return Err(format!("expected \"format\": {FORMAT_3}"));
    }
    match raw.get("kind").and_then(Json::as_str) {
        Some("tokens") => TokenSet::load(text).map(File::Tokens),
        Some("theme") => Theme::load(text).map(File::Theme),
        Some("component" | "screen") => Definition::load(text).map(File::Definition),
        Some("app") => App::load(text).map(File::App),
        Some(other) => Err(format!("unknown kind `{other}`: tokens, theme, component, screen or app")),
        None => Err("expected a \"kind\": tokens, theme, component, screen or app".into()),
    }
}

/// What a definition may use from Rust, by path: what a compiled catalog
/// lists (the stock kit's, or the project's own with a preview host), and
/// what the source of a Cargo project says (docs/specs/3868-design-primitives.md
/// §9.6).
///
/// The project's own components and functions are keyed `app::…` and by no
/// other path (§5.5, D-63).
#[derive(Clone, Debug, Default)]
pub struct Catalogued {
    /// The project's crate name, which is no namespace of its own: a path
    /// that starts with it is refused.
    pub project: String,
    /// Every component a design may place, with its prop names. One with no
    /// definition ([`Self::definition`]) is placed with `"native": true`.
    pub natives: BTreeMap<String, Vec<String>>,
    /// Functions marked `#[declarative_fn]`, with their argument types.
    pub functions: BTreeMap<String, Vec<PropType>>,
    /// The marked functions with an action name, by that name.
    pub actions: BTreeMap<String, Vec<PropType>>,
    /// Each argument's Rust number type, or empty, of the functions that
    /// take a number, by path and by action name.
    pub numbers: BTreeMap<String, Vec<String>>,
    /// The values each catalogued component's events carry, from its field
    /// types ([`event_values`]), by component path then prop.
    pub native_events: BTreeMap<String, BTreeMap<String, Vec<Option<PropType>>>>,
    /// Whether this is another catalog than the project's (the stock kit's),
    /// which can't list the project's functions. A call it doesn't know is
    /// then a warning: the design may be right, and the compiler checks the
    /// function's marker once the definition is generated.
    pub partial: bool,
    /// The components as their source has them, those a design can't place
    /// included: the project's and its dependencies', or the stock kit's.
    pub source: Arc<SourceCatalog>,
    /// What is wrong with the project's source now.
    pub problems: Vec<design_source::Problem>,
    /// What of the project's source couldn't be read at all.
    pub notes: Vec<String>,
    /// The value a component's docs preview starts each prop from, by
    /// component path then prop, as a model literal.
    pub examples: BTreeMap<String, BTreeMap<String, Json>>,
}

impl Catalogued {
    pub fn of(vocab: &Vocabulary) -> Catalogued {
        let mut out = Catalogued { project: vocab.project.clone(), ..Catalogued::default() };
        for c in &vocab.components {
            let path = out.own_path(&c.path).unwrap_or_else(|| c.path.clone());
            out.natives.insert(path.clone(), c.fields.iter().map(|f| f.name.clone()).collect());
            let events = c.fields.iter().filter_map(|f| Some((f.name.clone(), event_values(&f.type_name)?))).collect();
            out.native_events.insert(path.clone(), events);
            out.examples.insert(path, c.fields.iter().filter_map(|f| Some((f.name.clone(), literal(&f.initial)?))).collect());
        }
        vocab.functions.iter().for_each(|f| out.function(f));
        out.read(Arc::new(vocab.source.clone()));
        out
    }

    /// This catalog with a Cargo project's own source, which wins where both
    /// have a component. Unchanged, but for the notes, when no package could
    /// be read.
    pub fn with_source(mut self, read: &Snapshot) -> Catalogued {
        self.notes = read.notes.clone();
        let Some(own) = read.catalog.krate(PROJECT_CRATE) else { return self };
        if self.partial {
            self = self.as_named_by(&read.catalog);
        }
        if self.project.is_empty() {
            self.project = own.lib().to_owned();
        }
        self.partial = false;
        self.problems = read.problems.clone();
        self.read(Arc::new(read.catalog.clone()));
        self
    }

    /// What of the stock kit's catalog a project can place, under its names:
    /// the crates it depends on, and only components its source doesn't show
    /// (one registered by hand).
    fn as_named_by(self, source: &SourceCatalog) -> Catalogued {
        let named = |path: &str| -> Option<String> {
            let (krate, rest) = path.split_once("::")?;
            let krate = source.crates.iter().find(|k| k.direct && k.lib() == krate)?;
            let name = rest.rsplit("::").next().unwrap_or(rest);
            let read = source.components.iter().any(|c| c.krate == krate.name && c.name == name);
            (!read).then(|| format!("{}::{rest}", krate.name))
        };
        fn keep<T>(map: BTreeMap<String, T>, named: impl Fn(&str) -> Option<String>) -> BTreeMap<String, T> {
            map.into_iter().filter_map(|(path, v)| Some((named(&path)?, v))).collect()
        }
        // An example is worth having for what the source does show.
        let example = |path: &str| -> Option<String> {
            let (krate, rest) = path.split_once("::")?;
            let krate = source.crates.iter().find(|k| k.direct && k.lib() == krate)?;
            Some(format!("{}::{rest}", krate.name))
        };
        Catalogued {
            project: self.project,
            natives: keep(self.natives, named),
            native_events: keep(self.native_events, named),
            examples: keep(self.examples, example),
            notes: self.notes,
            ..Catalogued::default()
        }
    }

    /// Take the components and functions of `source`.
    fn read(&mut self, source: Arc<SourceCatalog>) {
        self.source = source.clone();
        for c in &source.components {
            if self.unplaceable(&c.path).is_some() {
                self.natives.remove(&c.path);
                continue;
            }
            let names = self.natives.entry(c.path.clone()).or_default();
            for name in c.prop_names() {
                if !names.contains(&name) {
                    names.push(name);
                }
            }
            let events = self.native_events.entry(c.path.clone()).or_default();
            events.extend(c.events.iter().filter_map(|(prop, ty)| Some((prop.clone(), event_values(ty)?))));
        }
        let placed = |path: &str| path.split_once("::").and_then(|(krate, _)| source.krate(krate)).is_some_and(|k| k.direct);
        source.functions.iter().filter(|f| placed(&f.path)).for_each(|f| self.function(f));
    }

    fn function(&mut self, f: &FnSpec) {
        let path = self.own_path(&f.path).unwrap_or_else(|| f.path.clone());
        let args: Vec<PropType> = f.args.iter().map(|(_, ty)| ty.clone()).collect();
        if !f.numbers.is_empty() {
            for callee in [&f.action, &path] {
                if !callee.is_empty() {
                    self.numbers.insert(callee.clone(), f.numbers.clone());
                }
            }
        }
        if !f.action.is_empty() {
            self.actions.insert(f.action.clone(), args.clone());
        }
        self.functions.insert(path, args);
    }

    /// Why no design can place the component at `path`, which the source has.
    pub fn unplaceable(&self, path: &str) -> Option<String> {
        let c = self.source.component(path)?;
        let krate = self.source.krate(&c.krate)?;
        if !krate.direct {
            return Some(format!("`{path}` is in a crate this project has only through another: add `{}` to Cargo.toml to place it", krate.package));
        }
        c.private.then(|| format!("`{path}` is private to `{}`, so nothing outside it can place it", krate.package))
    }

    /// The component at `path`, when a design can place it.
    pub fn placeable(&self, path: &str) -> Option<&SourceComponent> {
        self.source.component(path).filter(|_| self.unplaceable(path).is_none())
    }

    /// The definition of a declarative component a design can place.
    pub fn definition(&self, path: &str) -> Option<&Definition> {
        self.placeable(path)?.definition.as_ref()
    }

    /// The `app::` spelling of a path that starts with the project's crate
    /// name; `None` for every other path.
    pub fn own_path(&self, path: &str) -> Option<String> {
        let (namespace, rest) = path.split_once("::")?;
        (!self.project.is_empty() && namespace == self.project && namespace != "app").then(|| format!("{PROJECT_PREFIX}{rest}"))
    }

    /// The refusal of a path [`Self::own_path`] respells.
    pub fn own_path_refusal(&self, path: &str) -> Option<String> {
        let own = self.own_path(path)?;
        Some(format!("`{path}` is this project's own: use `{own}`"))
    }
}

/// A preview's value as a model literal, when it is one a prop can start
/// from.
fn literal(v: &ControlValue) -> Option<Json> {
    match v {
        ControlValue::Text(t) => Some(json!({"text": t})),
        ControlValue::Bool(b) => Some(json!({"bool": b})),
        ControlValue::Number(n) => Some(json!({"number": n})),
        ControlValue::Choice(k) => Some(json!({"choice": k})),
        ControlValue::Optional(Some(v)) => literal(v),
        _ => None,
    }
}

/// The values a handler field of the Rust type `ty` carries
/// (`Event<(f32, f32)>`, `Option<Rc<dyn Fn(String)>>`), each with its
/// format type when it has one. `None` for a type that isn't a handler
/// written out, such as an alias: what it carries isn't known.
pub fn event_values(ty: &str) -> Option<Vec<Option<PropType>>> {
    let ty: String = ty.chars().filter(|c| !c.is_whitespace()).collect();
    // The text up to the bracket that closes the one `rest` starts inside.
    let inside = |rest: &str| {
        let mut depth = 0;
        for (i, c) in rest.char_indices() {
            match c {
                '(' | '<' | '[' => depth += 1,
                ')' | '>' | ']' if depth == 0 => return Some(rest[..i].to_string()),
                ')' | '>' | ']' => depth -= 1,
                _ => {}
            }
        }
        None
    };
    let list = if let Some(i) = ty.find("Fn(") {
        inside(&ty[i + 3..])?
    } else {
        let one = inside(&ty[ty.find("Event<")? + 6..])?;
        match one.strip_prefix('(').and_then(|t| t.strip_suffix(')')) {
            Some(tuple) => tuple.to_string(),
            None => one,
        }
    };
    let mut values = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (i, c) in list.char_indices().chain([(list.len(), ',')]) {
        match c {
            '(' | '<' | '[' => depth += 1,
            ')' | '>' | ']' => depth -= 1,
            ',' if depth == 0 => {
                if i > start {
                    values.push(match &list[start..i] {
                        "String" => Some(PropType::Text),
                        "bool" => Some(PropType::Bool),
                        "f32" => Some(PropType::Number),
                        _ => None,
                    });
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    Some(values)
}

/// Every format-3 design file of one project, read once.
#[derive(Clone, Debug, Default)]
pub struct Project {
    pub root: PathBuf,
    /// Project-relative path → file, in path order.
    pub files: BTreeMap<String, File>,
    /// Files under `design/` that aren't readable format 3, with why.
    pub unreadable: BTreeMap<String, String>,
    /// The Rust read for the project, for its themes ([`Self::with_rust`]).
    pub rust: Arc<SourceCatalog>,
}

impl Project {
    /// Read every JSON file under `root/design/`.
    pub fn load(root: &Path) -> Project {
        let mut p = Project { root: root.to_owned(), ..Project::default() };
        let mut found = Vec::new();
        walk(&root.join(DESIGN_DIR), 0, &mut found);
        for file in found {
            let Ok(rel) = file.strip_prefix(root) else { continue };
            let rel = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
            match std::fs::read_to_string(&file).map_err(|e| e.to_string()).and_then(|t| parse(&t)) {
                Ok(f) => {
                    p.files.insert(rel, f);
                }
                Err(e) => {
                    p.unreadable.insert(rel, e);
                }
            }
        }
        p
    }

    /// This project with the themes written in Rust that `catalogued` read.
    pub fn with_rust(mut self, catalogued: &Catalogued) -> Project {
        self.rust = catalogued.source.clone();
        self
    }

    /// Whether a file names a theme written in Rust.
    pub fn names_rust_theme(&self) -> bool {
        self.apps().any(|(_, a)| a.themes.iter().any(|t| is_rust_theme(t))) || self.themes().any(|(_, t)| t.extends.as_deref().is_some_and(is_rust_theme))
    }

    /// Put (or replace) a file as it would be after a write, so a check
    /// sees an edit before it reaches disk.
    pub fn with(mut self, path: &str, file: File) -> Project {
        self.unreadable.remove(path);
        self.files.insert(path.to_owned(), file);
        self
    }

    /// The token set: the conventional file, else the only one.
    pub fn token_set(&self) -> Option<(&str, &TokenSet)> {
        let sets: Vec<_> = self.files.iter().filter_map(|(p, f)| if let File::Tokens(t) = f { Some((p.as_str(), t)) } else { None }).collect();
        sets.iter().find(|(p, _)| *p == TOKENS_FILE).or(sets.first()).copied()
    }

    /// The theme files.
    pub fn themes(&self) -> impl Iterator<Item = (&str, &Theme)> {
        self.files.iter().filter_map(|(p, f)| if let File::Theme(t) = f { Some((p.as_str(), t)) } else { None })
    }

    /// The theme called `name`: a file's, or the Rust one at that path.
    pub fn theme_named(&self, name: &str) -> Option<&Theme> {
        self.themes().map(|(_, t)| t).find(|t| t.name == name).or_else(|| self.rust.theme(name).map(|t| &t.theme))
    }

    /// The names of the themes a design with no app may draw in: the theme
    /// files', or with none the project's own Rust ones. Beside theme files
    /// those are what `design_generate` made of them.
    pub fn theme_names(&self) -> Vec<String> {
        let files: Vec<String> = self.themes().map(|(_, t)| t.name.clone()).collect();
        if !files.is_empty() {
            return files;
        }
        self.rust.themes.iter().filter(|t| t.krate == PROJECT_CRATE).map(|t| t.path().to_owned()).collect()
    }

    /// The Rust theme `theme` is or extends, through any files between.
    pub fn rust_base(&self, theme: &Theme) -> Option<&SourceTheme> {
        let mut at = theme;
        for _ in 0..=self.files.len() {
            if let Some(rust) = self.rust.theme(&at.name) {
                return Some(rust);
            }
            at = self.theme_named(at.extends.as_deref()?)?;
        }
        None
    }

    /// The token set of the generated module, and its file: the project's,
    /// with the tokens of the Rust themes its theme files extend, whose
    /// values the module holds too. A project that only extends Rust themes
    /// has no file of its own, and the module's set is theirs.
    fn generated_set(&self) -> Option<(Option<&str>, TokenSet)> {
        let (path, mut set) = match self.token_set() {
            Some((path, set)) => (Some(path), set.clone()),
            None => {
                self.themes().find_map(|(_, t)| self.rust_base(t))?;
                let empty = TokenSet { format: v3::FORMAT_3, kind: "tokens".into(), name: starter_tokens().name, groups: Default::default() };
                (None, empty)
            }
        };
        let mut names: BTreeSet<String> = set.tokens().into_iter().map(|(name, _)| name).collect();
        for base in self.themes().filter_map(|(_, t)| self.rust_base(t)) {
            for (group, tokens) in base.tokens.groups.iter() {
                for (token, kind) in tokens.iter() {
                    if names.insert(v3::theme::set_token(group, token)) {
                        if set.groups.get(group).is_none() {
                            set.groups.insert(group, Default::default());
                        }
                        if let Some(held) = set.groups.get_mut(group) {
                            held.insert(token, kind.clone());
                        }
                    }
                }
            }
        }
        Some((path, set))
    }

    pub fn definitions(&self) -> impl Iterator<Item = (&str, &Definition)> {
        self.files.iter().filter_map(|(p, f)| if let File::Definition(d) = f { Some((p.as_str(), d)) } else { None })
    }

    pub fn apps(&self) -> impl Iterator<Item = (&str, &App)> {
        self.files.iter().filter_map(|(p, f)| if let File::App(a) = f { Some((p.as_str(), a)) } else { None })
    }

    /// Every theme: the files', each with the project's token set (an empty
    /// one when the project has none, so the theme's tokens are reported
    /// unknown), and the Rust ones, each with its own.
    pub fn library(&self) -> Library {
        let themes: Vec<Theme> = self.themes().map(|(_, t)| t.clone()).collect();
        let mut lib = Library::of(self.token_set().map(|(_, t)| t), &themes, &BTreeMap::new());
        for t in &self.rust.themes {
            lib.add(t.theme.clone(), t.tokens.clone());
        }
        lib
    }

    /// The app a definition runs under: one whose routes mount `path`,
    /// else the project's only app.
    pub fn app_for(&self, path: &str) -> Option<&App> {
        let apps: Vec<&App> = self.apps().map(|(_, a)| a).collect();
        apps.iter().find(|a| a.routes.iter().any(|r| r.screen == path)).or((apps.len() == 1).then(|| &apps[0])).copied()
    }

    /// The token kinds and tone groups a definition at `path` is checked
    /// against, and a note on where they came from.
    pub fn theme_view(&self, path: &str) -> ThemeView {
        let lib = self.library();
        let set_kinds = || -> BTreeMap<String, String> { self.token_set().map(|(_, t)| t.tokens().into_iter().collect()).unwrap_or_default() };
        let resolve = |name: &str| v3::resolve(name, &lib, manifest()).0;
        if let Some(app) = self.app_for(path) {
            if let Some(name) = app.starting_theme(self) {
                return match resolve(&name) {
                    Some(t) => ThemeView::of(&t, format!("theme `{name}` (the app `{}` starts in it)", app.name)),
                    None => ThemeView { kinds: set_kinds(), groups: BTreeMap::new(), note: format!("theme `{name}` doesn't resolve; run design_check on it") },
                };
            }
        }
        let names = self.theme_names();
        match names.len() {
            0 => ThemeView {
                kinds: set_kinds(),
                groups: BTreeMap::new(),
                note: if self.token_set().is_some() { "no theme, so no tone groups".into() } else { "no token set (design/tokens.json) and no theme".into() },
            },
            1 => match resolve(&names[0]) {
                Some(t) => ThemeView::of(&t, format!("theme `{}`", names[0])),
                None => ThemeView { kinds: set_kinds(), groups: BTreeMap::new(), note: format!("theme `{}` doesn't resolve; run design_check on it", names[0]) },
            },
            _ => {
                let resolved: Vec<ResolvedTheme> = names.iter().filter_map(|n| resolve(n)).collect();
                let mut view = ThemeView::intersect(&resolved);
                view.note = format!(
                    "no app names a theme, so tone groups are narrowed to the groups and members every theme defines ({})",
                    names.join(", ")
                );
                if view.kinds.is_empty() {
                    view.kinds = set_kinds();
                }
                view
            }
        }
    }

    /// The scope a definition at `path` is checked in, with what it may use
    /// from the catalog.
    pub fn scope<'a>(&'a self, path: &str, catalogued: &'a Catalogued) -> ProjectScope<'a> {
        ProjectScope {
            view: self.theme_view(path),
            defs: self.definitions().map(|(_, d)| (format!("{PROJECT_PREFIX}{}", d.name), d)).collect(),
            catalogued,
            app: self.app_for(path),
        }
    }
}

impl AppFiles for Project {
    fn definition(&self, path: &str) -> Result<(DefKind, String), String> {
        match self.files.get(path) {
            Some(File::Definition(d)) => Ok((d.kind, d.name.clone())),
            Some(other) => Err(format!("is a {} file", other.kind())),
            None => Err(self.unreadable.get(path).cloned().unwrap_or_else(|| "no such design file under design/".into())),
        }
    }

    fn token_set(&self, path: &str) -> Result<(), String> {
        match self.files.get(path) {
            Some(File::Tokens(_)) => Ok(()),
            Some(other) => Err(format!("is a {} file", other.kind())),
            None => Err(self.unreadable.get(path).cloned().unwrap_or_else(|| "no such design file under design/".into())),
        }
    }

    fn brings_tokens(&self, path: &str) -> bool {
        match self.files.get(path) {
            Some(File::Theme(t)) => self.rust_base(t).is_some(),
            _ => is_rust_theme(path),
        }
    }

    fn theme(&self, path: &str) -> Result<String, String> {
        if is_rust_theme(path) {
            return match self.rust.theme(path) {
                Some(t) => Ok(t.path().to_owned()),
                None => Err("no `#[theme]` fn read from Rust gives this theme; vocabulary with kind theme lists them".into()),
            };
        }
        match self.files.get(path) {
            Some(File::Theme(t)) => Ok(t.name.clone()),
            Some(other) => Err(format!("is a {} file", other.kind())),
            None => Err(self.unreadable.get(path).cloned().unwrap_or_else(|| "no such design file under design/".into())),
        }
    }
}

/// The tokens and tone groups a check reads, from one theme or several.
#[derive(Clone, Debug, Default)]
pub struct ThemeView {
    pub kinds: BTreeMap<String, String>,
    pub groups: BTreeMap<String, ToneGroup>,
    /// Where they came from, for the report.
    pub note: String,
}

impl ThemeView {
    fn of(t: &ResolvedTheme, note: String) -> ThemeView {
        ThemeView { kinds: t.kinds.clone(), groups: t.groups.clone(), note }
    }

    /// Whether `name` is a tone's token, which [`Self::groups`] lists.
    pub fn is_tone(&self, name: &str) -> bool {
        self.groups.iter().any(|(group, g)| g.members.iter().any(|m| g.tokens.iter().any(|t| v3::derive::tone_token(group, m, t) == name)))
    }

    /// Only what every theme has: the token names with one kind in all,
    /// and the tone groups every theme defines, narrowed to the members
    /// and tokens all of them define.
    fn intersect(themes: &[ResolvedTheme]) -> ThemeView {
        let Some((first, rest)) = themes.split_first() else { return ThemeView::default() };
        let kinds = first.kinds.iter().filter(|(k, v)| rest.iter().all(|t| t.kinds.get(*k) == Some(v))).map(|(k, v)| (k.clone(), v.clone())).collect();
        let mut groups = BTreeMap::new();
        for (name, g) in &first.groups {
            let others: Vec<&ToneGroup> = rest.iter().filter_map(|t| t.groups.get(name)).collect();
            if others.len() != rest.len() {
                continue;
            }
            let keep = |list: &Vec<String>, pick: fn(&ToneGroup) -> &Vec<String>| -> Vec<String> {
                list.iter().filter(|x| others.iter().all(|o| pick(o).contains(x))).cloned().collect()
            };
            groups.insert(name.clone(), ToneGroup { members: keep(&g.members, |g| &g.members), tokens: keep(&g.tokens, |g| &g.tokens) });
        }
        ThemeView { kinds, groups, note: String::new() }
    }
}

/// What the format-3 check knows about this project.
pub struct ProjectScope<'a> {
    pub view: ThemeView,
    defs: BTreeMap<String, &'a Definition>,
    catalogued: &'a Catalogued,
    app: Option<&'a App>,
}

impl ProjectScope<'_> {
    /// The design file's definition at `path`, which wins over a Rust one
    /// (D-82).
    pub fn file(&self, path: &str) -> Option<&Definition> {
        self.defs.get(path).copied()
    }
}

impl Scope for ProjectScope<'_> {
    fn token_kind(&self, name: &str) -> Option<String> {
        self.view.kinds.get(name).cloned()
    }

    fn tone_group(&self, group: &str) -> Option<ToneGroup> {
        self.view.groups.get(group).cloned()
    }

    fn definition(&self, path: &str) -> Option<&Definition> {
        self.file(path).or_else(|| self.catalogued.definition(path))
    }

    fn definitions(&self) -> Vec<&Definition> {
        self.defs.values().copied().collect()
    }

    fn native(&self, path: &str) -> Option<Vec<String>> {
        self.catalogued.natives.get(path).cloned()
    }

    fn action(&self, name: &str) -> Option<Vec<PropType>> {
        self.catalogued.actions.get(name).cloned()
    }

    fn function(&self, path: &str) -> Option<Vec<PropType>> {
        self.catalogued.functions.get(path).cloned()
    }

    fn unplaceable(&self, path: &str) -> Option<String> {
        self.catalogued.unplaceable(path)
    }

    fn read_from_rust(&self, path: &str) -> bool {
        self.file(path).is_none() && self.catalogued.definition(path).is_some()
    }

    fn ambiguous(&self, path: &str) -> Vec<String> {
        design_model::v3::could_mean(path, self.catalogued.natives.keys().map(String::as_str))
    }

    fn native_event(&self, path: &str, prop: &str) -> Option<Vec<Option<PropType>>> {
        self.catalogued.native_events.get(path)?.get(prop).cloned()
    }

    fn number_types(&self, callee: &str) -> Vec<String> {
        self.catalogued.numbers.get(callee).cloned().unwrap_or_default()
    }

    fn route(&self, id: &str) -> Option<bool> {
        self.app.map(|a| a.has_route(id))
    }
}

/// One finding of a check as a record (S-4): what the studio lists.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Problem {
    /// `error` or `warning`.
    pub severity: &'static str,
    /// The check's stable slug (`unknown-token`); `json` or `format` for a
    /// file that doesn't read.
    pub rule: String,
    /// The project-relative file it is in.
    pub file: String,
    /// The node it is about, and the prop or entry in it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// Where the parser stopped, for a file that isn't JSON.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub col: Option<usize>,
    pub message: String,
}

impl Problem {
    pub fn is_error(&self) -> bool {
        self.severity == "error"
    }

    /// An error about `file` as a whole.
    pub fn file_error(rule: &str, file: &str, message: impl Into<String>) -> Problem {
        Problem { severity: "error", rule: rule.into(), file: file.into(), node: None, at: None, line: None, col: None, message: message.into() }
    }
}

/// Why `path` doesn't read, as a record: `why` is the loader's reason. A
/// file that isn't JSON is placed by line and column.
pub fn unreadable(root: &Path, path: &str, why: &str) -> Problem {
    let syntax = std::fs::read_to_string(root.join(path)).ok().and_then(|t| serde_json::from_str::<Json>(&t).err());
    match syntax {
        Some(e) => Problem { line: Some(e.line()), col: Some(e.column()), ..Problem::file_error("json", path, why) },
        None => Problem::file_error("format", path, why),
    }
}

/// A file's check: the text an agent reads, the same findings as records,
/// and whether any is an error.
#[derive(Clone, Debug)]
pub struct Checked {
    pub text: String,
    pub errors: bool,
    pub problems: Vec<Problem>,
}

impl Checked {
    /// The report of `path` with `problems`, then `notes`, a line each.
    pub(crate) fn of(path: &str, problems: Vec<Problem>, notes: &[String]) -> Checked {
        let errors = problems.iter().filter(|p| p.is_error()).count();
        let mut text = if problems.is_empty() {
            "No errors or warnings.".to_string()
        } else {
            format!("{errors} error(s), {} warning(s):\n{}", problems.len() - errors, lines(path, &problems))
        };
        for note in notes {
            text += &format!("\n{note}");
        }
        Checked { text, errors: errors > 0, problems }
    }
}

/// The check of one file, as text an agent reads, and whether it has
/// errors (an error blocks generation).
pub fn report(project: &Project, path: &str, catalogued: &Catalogued) -> (String, bool) {
    let c = check(project, path, catalogued);
    (c.text, c.errors)
}

/// [`report`], with each finding also as a [`Problem`].
pub fn check(project: &Project, path: &str, catalogued: &Catalogued) -> Checked {
    let mut found: Vec<(String, Diagnostic)> = Vec::new();
    // What is wrong with the Rust a definition places.
    let mut rust: Vec<Problem> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let here = |d: Diagnostic| (String::new(), d);
    match project.files.get(path) {
        None => {
            let why = project.unreadable.get(path).cloned().unwrap_or_else(|| "not a design file under design/".into());
            let problem = unreadable(&project.root, path, &why);
            return Checked { text: format!("{path}: {why}"), errors: true, problems: vec![problem] };
        }
        Some(File::Definition(def)) => {
            let scope = project.scope(path, catalogued);
            notes.push(format!("Tokens and tone groups from {}.", scope.view.note));
            found.extend(v3::check(def, manifest(), &scope).into_iter().map(here));
            rust.extend(crate::rust::findings(project, path, def, &scope, catalogued));
            let both = catalogued.source.component(&format!("{PROJECT_PREFIX}{}", def.name)).filter(|_| def.kind == DefKind::Component);
            if let Some(c) = both {
                notes.push(format!("`{}` is also in Rust, at {}: this file is the one drawn and edited here.", c.path, crate::rust::place(c)));
            }
        }
        Some(File::Tokens(set)) => {
            found.extend(set.check(manifest()).into_iter().map(here));
            // A token set change reaches every theme that fills it.
            let lib = project.library();
            for (theme_path, theme) in project.themes() {
                found.extend(v3::resolve(&theme.name, &lib, manifest()).1.into_iter().map(|d| (theme_path.to_owned(), d)));
            }
        }
        Some(File::Theme(theme)) => {
            if project.token_set().is_none() && project.rust_base(theme).is_none() {
                found.push(here(Diagnostic::error("tokens", None, None, format!("no token set: a theme fills the tokens {TOKENS_FILE} declares"))));
            }
            found.extend(v3::resolve(&theme.name, &project.library(), manifest()).1.into_iter().map(here));
        }
        Some(File::App(app)) => {
            found.extend(app.check(project).into_iter().map(here));
            if let Some(name) = app.starting_theme(project) {
                let theme_path = project.themes().find(|(_, t)| t.name == name).map(|(p, _)| p.to_owned()).unwrap_or_default();
                found.extend(v3::resolve(&name, &project.library(), manifest()).1.into_iter().map(|d| (theme_path.clone(), d)));
            }
            for r in &app.routes {
                if let Some(File::Definition(def)) = project.files.get(&r.screen) {
                    let scope = project.scope(&r.screen, catalogued);
                    found.extend(v3::check(def, manifest(), &scope).into_iter().map(|d| (r.screen.clone(), d)));
                    rust.extend(crate::rust::findings(project, &r.screen, def, &scope, catalogued));
                }
            }
        }
    }
    // A path under the project's crate name is unknown to every lookup: say
    // how it is spelled instead. Each of these messages quotes the path
    // first.
    for (_, d) in found.iter_mut().filter(|(_, d)| matches!(d.code.as_ref(), "unknown-component" | "unknown-function")) {
        if let Some(why) = d.message.split('`').nth(1).and_then(|path| catalogued.own_path_refusal(path)) {
            d.message = why;
        }
    }
    if catalogued.partial {
        for (_, d) in found.iter_mut().filter(|(_, d)| matches!(d.code.as_ref(), "unknown-function" | "unknown-action")) {
            d.severity = Severity::Warning;
            d.message += " in the stock kit's catalog, which doesn't list the project's functions (--project-host does)";
        }
    }
    // A component or a theme missing from the source may be in a file that
    // doesn't parse, or hold a value that can't be read.
    let missing = |d: &Diagnostic| match d.code.as_ref() {
        "unknown-component" => true,
        "theme" => d.at.as_deref().and_then(|at| at.strip_prefix("themes.")).is_some_and(is_rust_theme),
        "unknown-theme" => d.message.split('`').any(is_rust_theme),
        _ => false,
    };
    if found.iter().any(|(_, d)| missing(d)) {
        rust.extend(crate::rust::source_problems(catalogued));
    }
    let mut problems: Vec<Problem> = found
        .into_iter()
        .map(|(file, d)| Problem {
            severity: if d.severity == Severity::Error { "error" } else { "warning" },
            rule: d.code,
            file: if file.is_empty() { path.to_owned() } else { file },
            node: d.node,
            at: d.at,
            line: None,
            col: None,
            message: d.message,
        })
        .collect();
    for p in rust {
        if !problems.contains(&p) {
            problems.push(p);
        }
    }
    Checked::of(path, problems, &notes)
}

/// Theme `name` resolved for the studio (S-3), with where each value comes
/// from: `{"name", "extends", "default_mode": "system" | <mode>, "modes":
/// [{"name", "scheme", "values": {<token>: {"value", "theme", "derive"?}}}],
/// "kinds", "groups", "problems"}`. `value` is the token's value in that
/// mode (a model literal), `theme` the theme in the `extends` chain that set
/// it (or its formula), `derive` that formula. A theme that can't be
/// resolved at all has only `name`, `extends` and `problems`.
///
/// The values are [`v3::resolve`]'s; only the attribution is worked out
/// here.
pub fn resolved_theme(project: &Project, name: &str) -> Json {
    let lib = project.library();
    let (resolved, diags) = v3::resolve(name, &lib, manifest());
    let file = project.themes().find(|(_, t)| t.name == name).map(|(p, _)| p.to_owned()).unwrap_or_default();
    let problems: Vec<Problem> = diags
        .into_iter()
        .map(|d| Problem {
            severity: if d.severity == Severity::Error { "error" } else { "warning" },
            rule: d.code,
            file: file.clone(),
            node: d.node,
            at: d.at,
            line: None,
            col: None,
            message: d.message,
        })
        .collect();
    // Base first, as the resolver merges them.
    let mut chain: Vec<&Theme> = Vec::new();
    let mut next = Some(name.to_owned());
    while let Some(n) = next.take() {
        let Some(t) = project.theme_named(&n) else { break };
        if chain.iter().any(|c| c.name == t.name) {
            break;
        }
        chain.push(t);
        next = t.extends.clone();
    }
    chain.reverse();
    let extends = chain.last().and_then(|t| t.extends.clone());
    let Some(resolved) = resolved else {
        return json!({"name": name, "extends": extends, "problems": problems});
    };
    let mut derive: v3::OrderedMap<(&str, &str)> = Default::default();
    for t in &chain {
        for (key, formula) in t.derive.iter() {
            derive.insert(key, (formula.as_str(), t.name.as_str()));
        }
    }
    let modes: Vec<Json> = resolved
        .modes
        .iter()
        .map(|mode| {
            // Who set each value: a mode's own entry beats a shared one.
            let mut shared: BTreeMap<String, &str> = BTreeMap::new();
            let mut own: BTreeMap<String, &str> = BTreeMap::new();
            for t in &chain {
                let by = t.name.as_str();
                shared.extend(t.tokens.keys().map(|k| (k.clone(), by)));
                for (g, group) in t.tones.iter() {
                    for (member, values) in group.members.iter() {
                        shared.extend(values.keys().map(|k| (v3::derive::tone_token(g, member, k), by)));
                    }
                }
                if let Some(m) = t.modes.get(&mode.name) {
                    own.extend(m.tokens.keys().map(|k| (k.clone(), by)));
                    for (g, members) in &m.tones {
                        for (member, values) in members {
                            own.extend(values.keys().map(|k| (v3::derive::tone_token(g, member, k), by)));
                        }
                    }
                }
            }
            let values: serde_json::Map<String, Json> = mode
                .values
                .iter()
                .map(|(token, value)| {
                    let entry = match own.get(token).or_else(|| shared.get(token)) {
                        Some(theme) => json!({"value": value, "theme": theme}),
                        // The later of the formulas that cover it wins, as
                        // in the resolver.
                        None => match derive.iter().filter(|(key, _)| covers(key, token, &resolved)).last() {
                            Some((_, (formula, theme))) => json!({"value": value, "theme": theme, "derive": formula}),
                            None => json!({"value": value}),
                        },
                    };
                    (token.clone(), entry)
                })
                .collect();
            json!({"name": mode.name, "scheme": mode.scheme, "values": values})
        })
        .collect();
    let default_mode = match &resolved.default_mode {
        v3::DefaultMode::System => "system".to_owned(),
        v3::DefaultMode::Mode(m) => m.clone(),
    };
    let groups: serde_json::Map<String, Json> =
        resolved.groups.iter().map(|(g, t)| (g.clone(), json!({"members": t.members, "tokens": t.tokens}))).collect();
    json!({
        "name": name,
        "extends": extends,
        "default_mode": default_mode,
        "modes": modes,
        "kinds": resolved.kinds,
        "groups": groups,
        "problems": problems,
    })
}

/// Whether `derive` key `key` (a token, or `group.member-or-*.token`)
/// computes `token`.
fn covers(key: &str, token: &str, theme: &ResolvedTheme) -> bool {
    let mut parts = key.split('.');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(t), None, _) => t == token,
        (Some(group), Some(member), Some(part)) => {
            let members = match member {
                "*" => theme.groups.get(group).map(|g| g.members.clone()).unwrap_or_default(),
                m => vec![m.to_owned()],
            };
            members.iter().any(|m| v3::derive::tone_token(group, m, part) == token)
        }
        _ => false,
    }
}

/// The problems of a report on `path`, a line each.
fn lines(path: &str, problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|p| {
            let file = match (p.file == path, p.line) {
                (true, None) => None,
                (true, Some(line)) => Some(format!("line {line}")),
                (false, None) => Some(p.file.clone()),
                (false, Some(line)) => Some(format!("{}:{line}", p.file)),
            };
            let at = match (&p.node, &p.at) {
                (Some(n), Some(a)) => Some(format!("{n}.{a}")),
                (node, at) => node.clone().or_else(|| at.clone()),
            };
            let place: String = file.into_iter().chain(at).map(|part| format!(" {part}:")).collect();
            format!("- {} [{}]{} {}", p.severity, p.rule, if place.is_empty() { ":" } else { &place }, p.message)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if found.len() >= MAX_FILES {
            return;
        }
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, depth + 1, found);
            }
        } else if path.extension().is_some_and(|e| e == "json") {
            found.push(path);
        }
    }
}

// ---- starters and scaffolds ------------------------------------------------

/// The token set `design_new` writes when a project has none: the spec's
/// example (§4.2), whose names are what `#[derive(Tokens)]` produces.
pub fn starter_tokens() -> TokenSet {
    TokenSet::load(
        &json!({
            "format": 3, "kind": "tokens", "name": "AppTokens",
            "groups": {
                "color": { "background": "color", "surface": "color", "text": "color", "text_muted": "color",
                           "border": "color", "primary": "color", "on_primary": "color", "danger": "color" },
                "spacing": { "xs": "length", "sm": "length", "md": "length", "lg": "length", "xl": "length" },
                "radius": { "sm": "length", "md": "length", "pill": "length" },
                "type": { "body_size": "length", "heading_size": "length", "body_line": "number" }
            }
        })
        .to_string(),
    )
    .expect("the starter token set parses")
}

/// The theme `design_new` writes beside [`starter_tokens`]: light and dark
/// modes over shared sizes, following the OS. `type-body-line` is a
/// `line_height`, which the framework reads in points (idea-ui's body text
/// uses `line_height: 24.0`), not a multiple of the font size: 22 is about
/// 1.45 × the 15pt body size. A multiplier here gave 1.45pt lines and
/// wrapped text drawn on top of itself.
pub fn starter_theme() -> Theme {
    Theme::load(
        &json!({
            "format": 3, "kind": "theme", "name": "default",
            "tokens": {
                "spacing-xs": {"px": 4}, "spacing-sm": {"px": 8}, "spacing-md": {"px": 12},
                "spacing-lg": {"px": 16}, "spacing-xl": {"px": 24},
                "radius-sm": {"px": 4}, "radius-md": {"px": 8}, "radius-pill": {"full": true},
                "type-body-size": {"px": 15}, "type-heading-size": {"px": 28}, "type-body-line": {"number": 22}
            },
            "modes": {
                "light": { "scheme": "light", "tokens": {
                    "color-background": {"color": "#F7F8FA"}, "color-surface": {"color": "#FFFFFF"},
                    "color-text": {"color": "#14161A"}, "color-text-muted": {"color": "#5B6270"},
                    "color-border": {"color": "#DADDE3"}, "color-primary": {"color": "#3355FF"},
                    "color-on-primary": {"color": "#FFFFFF"}, "color-danger": {"color": "#D12C3C"} } },
                "dark": { "scheme": "dark", "tokens": {
                    "color-background": {"color": "#0F1115"}, "color-surface": {"color": "#171A20"},
                    "color-text": {"color": "#ECEEF2"}, "color-text-muted": {"color": "#9AA1AE"},
                    "color-border": {"color": "#2A2F38"}, "color-primary": {"color": "#7B93FF"},
                    "color-on-primary": {"color": "#0F1115"}, "color-danger": {"color": "#FF6B78"} } }
            },
            "default_mode": "system"
        })
        .to_string(),
    )
    .expect("the starter theme parses")
}

/// The primitives scaffold: a screen is one `view` filling the page with
/// sheet `body`; a component is one `view` with sheet `root` around its
/// `children`. Each style property that names a token is kept only when
/// `kinds` (the project's token kinds) has that token with the right kind,
/// so a scaffold checks clean on any token set.
pub fn scaffold(kind: DefKind, name: &str, kinds: &BTreeMap<String, String>) -> Result<Definition, String> {
    if !name.starts_with(|c: char| c.is_ascii_uppercase()) || !name.chars().all(|c| c.is_ascii_alphanumeric()) || name == "Self" {
        return Err(format!("`{name}` must be a PascalCase name"));
    }
    let token = |name: &str, kind: &str| (kinds.get(name).map(String::as_str) == Some(kind)).then(|| json!({"token": name}));
    let mut rules = serde_json::Map::new();
    rules.insert("flex_direction".into(), json!({"choice": "Column"}));
    let (sheet, def) = match kind {
        DefKind::Screen => {
            rules.insert("flex_grow".into(), json!({"number": 1}));
            for (prop, tok, k) in [("gap", "spacing-md", "length"), ("padding", "spacing-lg", "length"), ("background", "color-background", "color"), ("color", "color-text", "color")] {
                if let Some(v) = token(tok, k) {
                    rules.insert(prop.into(), v);
                }
            }
            ("body", json!({"format": FORMAT_3, "kind": "screen", "name": name, "body": [{"id": "body", "c": "view", "props": {"style": {"sheet": "body"}}}]}))
        }
        DefKind::Component => {
            if let Some(v) = token("spacing-sm", "length") {
                rules.insert("gap".into(), v);
            }
            (
                "root",
                json!({"format": FORMAT_3, "kind": "component", "name": name,
                    "props": [{"name": "children", "type": "children"}],
                    "body": [{"id": "root", "c": "view", "props": {"style": {"sheet": "root"}}, "children": [{"id": "content", "slot": "children"}]}]}),
            )
        }
    };
    let mut def = def;
    def["sheets"] = json!({ sheet: {"base": rules} });
    Definition::load(&def.to_string())
}

/// A file's conventional path for `kind` and `name`.
pub fn default_path(kind: &str, name: &str) -> String {
    let snake = design_model::snake_case(name);
    match kind {
        "tokens" => TOKENS_FILE.into(),
        "theme" => format!("{THEMES_DIR}/{snake}.theme.json"),
        "app" => format!("{DESIGN_DIR}/{snake}.app.json"),
        "component" => format!("{DESIGN_DIR}/{snake}.component.json"),
        _ => format!("{DESIGN_DIR}/{snake}.screen.json"),
    }
}

/// The definitions, token set and themes `vocabulary` lists, as names.
pub fn component_list(project: &Project) -> Vec<String> {
    let mut seen = BTreeSet::new();
    project
        .definitions()
        .filter(|(_, d)| d.kind == DefKind::Component && seen.insert(d.name.clone()))
        .map(|(path, d)| format!("{PROJECT_PREFIX}{} (declarative, {path}): {}", d.name, d.doc.lines().next().unwrap_or("")))
        .collect()
}

/// Where generated modules go, relative to the project root.
pub const GENERATED_DIR: &str = "src/design";

/// One file [`generate`] makes.
#[derive(Clone, Debug, PartialEq)]
pub struct Generated {
    /// Project-relative (`src/design/badge.rs`).
    pub path: String,
    pub text: String,
    /// A slot module: written only when the file doesn't exist, since the
    /// developer owns it after that.
    pub once: bool,
}

/// The Rust for the design file at `path` (§9.3): a definition's module
/// and the modules of the project components it places (transitively);
/// for an app, every routed screen's; and the token module (the token set
/// and every theme file, as `#[derive(Tokens)]` and `#[theme]` fns) for
/// any of them, and for a token set or theme file on its own. `notes`
/// says what wasn't generated and why. The caller checks the files first:
/// this reports codegen's own refusals only.
pub fn generate(project: &Project, path: &str, options: &design_codegen::v3::Options) -> Result<(Vec<Generated>, Vec<String>), String> {
    let mut notes = Vec::new();
    let defs: BTreeMap<String, (&str, &Definition)> = project.definitions().map(|(p, d)| (d.name.clone(), (p, d))).collect();
    let mut roots: Vec<String> = match project.files.get(path) {
        Some(File::Definition(d)) => vec![d.name.clone()],
        Some(File::App(app)) => {
            notes.push(format!(
                "The app `{}` itself (its navigator and routes) has no format-3 codegen yet; its screens are generated as components.",
                app.name
            ));
            app.routes
                .iter()
                .filter_map(|r| match project.files.get(&r.screen) {
                    Some(File::Definition(d)) => Some(d.name.clone()),
                    _ => None,
                })
                .collect()
        }
        Some(File::Tokens(_) | File::Theme(_)) => Vec::new(),
        None => return Err(project.unreadable.get(path).cloned().unwrap_or_else(|| format!("{path}: not a design file under design/"))),
    };
    // Every project component the roots place, transitively.
    let mut wanted = BTreeSet::new();
    while let Some(name) = roots.pop() {
        if !wanted.insert(name.clone()) {
            continue;
        }
        // One that is only in Rust is there already.
        let Some((_, d)) = defs.get(&name) else {
            wanted.remove(&name);
            if options.rust.contains_key(&format!("{PROJECT_PREFIX}{name}")) {
                continue;
            }
            return Err(format!("no definition named `{name}`"));
        };
        fn placed(nodes: &[design_model::v3::Node], out: &mut Vec<String>) {
            for n in nodes {
                if let Some(c) = n.c.as_deref().filter(|_| !n.native).and_then(|c| c.strip_prefix(PROJECT_PREFIX)) {
                    out.push(c.to_string());
                }
                n.child_lists().into_iter().for_each(|l| placed(l, out));
            }
        }
        placed(&d.body, &mut roots);
    }

    let lib = project.library();
    let mut themes: Vec<ResolvedTheme> = Vec::new();
    for (tpath, theme) in project.themes() {
        let (resolved, diags) = v3::resolve(&theme.name, &lib, manifest());
        match resolved {
            Some(t) if !diags.iter().any(|d| d.severity == Severity::Error) => themes.push(t),
            _ => return Err(format!("{tpath}: the theme `{}` doesn't resolve; run design_check on it", theme.name)),
        }
    }
    let set = project.generated_set();
    let mut out = Vec::new();
    let mut errors = Vec::new();
    match &set {
        Some((set_path, set)) if !themes.is_empty() => {
            let mut sources: Vec<&str> = set_path.iter().copied().collect();
            sources.extend(project.themes().map(|(p, _)| p));
            let files: Vec<_> = project.themes().zip(&themes).map(|((_, theme), resolved)| design_codegen::v3::ThemeFile { theme, resolved }).collect();
            match design_codegen::v3::generate_tokens(set, &files, manifest(), options, &sources) {
                Ok(f) => out.push(Generated { path: format!("{GENERATED_DIR}/{}", f.path), text: f.text, once: false }),
                Err(e) => errors.push(format!("{}: {e}", sources[0])),
            }
        }
        Some(_) => notes.push("No theme: the token module needs one to give its tokens values; add one with design_new.".into()),
        // The design's theme is Rust's, which a design file has no name for.
        None if !project.theme_names().is_empty() || project.names_rust_theme() => notes.push(format!(
            "The theme is written in Rust, so no token module is generated, and a sheet's tokens have no Rust name here: a theme file that extends it (design_new with kind theme) gives them one."
        )),
        None => {}
    }
    let cg = design_codegen::v3::Project {
        manifest: manifest(),
        tokens: set.as_ref().map(|(_, t)| t),
        themes: &themes,
        definitions: defs.iter().map(|(n, (_, d))| (n.clone(), *d)).collect(),
        options: options.clone(),
    };
    for name in &wanted {
        let (dpath, d) = defs[name];
        match design_codegen::v3::generate_definition(d, &cg, &[dpath]) {
            Ok(files) => {
                out.push(Generated { path: format!("{GENERATED_DIR}/{}", files.module.path), text: files.module.text, once: false });
                if let Some(s) = files.slots {
                    out.push(Generated { path: format!("{GENERATED_DIR}/{}", s.path), text: s.text, once: true });
                }
            }
            Err(e) => errors.push(format!("{dpath}: {e}")),
        }
    }
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    Ok((out, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The starter theme's body line height is a `line_height` in points,
    /// at least the body font size. It was 1.45, a CSS-style multiplier, so
    /// a paragraph using it drew every wrapped line over the one before.
    #[test]
    fn starter_body_line_is_points_not_a_multiplier() {
        let theme: Json = serde_json::from_str(&starter_theme().save()).unwrap();
        let line = theme["tokens"]["type-body-line"]["number"].as_f64().unwrap();
        let size = theme["tokens"]["type-body-size"]["px"].as_f64().unwrap();
        assert!(line >= size, "type-body-line {line} is shorter than the {size}pt body text");
    }

    fn project(files: &[(&str, Json)]) -> (tempfile::TempDir, Project) {
        let dir = tempfile::tempdir().unwrap();
        for (path, body) in files {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, body.to_string()).unwrap();
        }
        let p = Project::load(dir.path());
        (dir, p)
    }

    fn natives() -> Catalogued {
        Catalogued::default()
    }

    /// D-63: the project's own Rust components and functions answer to
    /// `app::` alone. The crate's own name was a second namespace for them.
    #[test]
    fn regression_the_projects_crate_name_is_not_a_second_namespace() {
        let vocab: Vocabulary = Vocabulary {
            project: "my_app".into(),
            components: vec![serde_json::from_value(json!({"path": "my_app::Card", "name": "Card", "module_path": "my_app::cards", "file": "", "tier": "project", "doc": "", "fields": []})).unwrap()],
            functions: vec![serde_json::from_value(json!({"path": "my_app::actions::save", "action": "", "args": []})).unwrap()],
            ..Default::default()
        };
        let catalogued = Catalogued::of(&vocab);
        assert_eq!(catalogued.natives.keys().collect::<Vec<_>>(), ["app::Card"]);
        assert_eq!(catalogued.functions.keys().collect::<Vec<_>>(), ["app::actions::save"]);
        let check = |node: Json| {
            let (_dir, p) = project(&[("design/home.screen.json", json!({"format": 3, "kind": "screen", "name": "Home", "body": [node]}))]);
            report(&p, "design/home.screen.json", &catalogued)
        };
        let (text, errors) = check(json!({"id": "root", "c": "app::Card", "native": true}));
        assert!(!errors, "{text}");
        for native in [true, false] {
            let (text, errors) = check(json!({"id": "root", "c": "my_app::Card", "native": native}));
            assert!(errors && text.contains("`my_app::Card` is this project's own: use `app::Card`"), "{text}");
        }
        let (text, errors) = check(json!({"id": "root", "c": "pressable", "props": {"on_click": {"call": "my_app::actions::save"}}}));
        assert!(errors && text.contains("use `app::actions::save`"), "{text}");
    }

    #[test]
    fn a_handler_fields_type_says_what_it_carries() {
        use PropType::{Number, Text};
        assert_eq!(event_values("Event < (f32 , f32) >"), Some(vec![Some(Number), Some(Number)]));
        assert_eq!(event_values("Option<Rc<dyn Fn(String, Vec<(u8, u8)>)>>"), Some(vec![Some(Text), None]));
        assert_eq!(event_values("Event<()>"), Some(vec![]));
        assert_eq!(event_values("Rc<dyn Fn()>"), Some(vec![]));
        assert_eq!(event_values("Callback"), None);
    }

    #[test]
    fn the_starter_token_set_and_theme_check_clean() {
        let (_dir, p) = project(&[
            (TOKENS_FILE, serde_json::from_str(&starter_tokens().save()).unwrap()),
            ("design/themes/default.theme.json", serde_json::from_str(&starter_theme().save()).unwrap()),
        ]);
        for path in [TOKENS_FILE, "design/themes/default.theme.json"] {
            let (text, errors) = report(&p, path, &natives());
            assert_eq!(text, "No errors or warnings.", "{path}");
            assert!(!errors);
        }
    }

    #[test]
    fn scaffolds_check_clean_with_and_without_a_token_set() {
        let (_dir, themed) = project(&[
            (TOKENS_FILE, serde_json::from_str(&starter_tokens().save()).unwrap()),
            ("design/themes/default.theme.json", serde_json::from_str(&starter_theme().save()).unwrap()),
        ]);
        let (_bare_dir, bare) = project(&[]);
        for p in [themed, bare] {
            let kinds = p.theme_view("x").kinds;
            for (kind, name, path) in [(DefKind::Screen, "Home", "design/home.screen.json"), (DefKind::Component, "Panel", "design/panel.component.json")] {
                let def = scaffold(kind, name, &kinds).unwrap();
                let p = p.clone().with(path, File::Definition(def.clone()));
                let (text, errors) = report(&p, path, &natives());
                assert!(!errors && text.starts_with("No errors or warnings."), "{name}: {text}\n{}", def.save());
            }
        }
        assert!(scaffold(DefKind::Screen, "home", &BTreeMap::new()).is_err());
    }

    #[test]
    fn regression_format_2_files_are_refused_by_name() {
        for text in [
            r#"{"format":2,"kit":"32.2.0","kind":"screen","name":"A","tree":{"id":"a"}}"#,
            r#"{"format":1,"kind":"screen","name":"A","tree":{"id":"a"}}"#,
            r#"{"kind":"screen","tree":{"id":"root"}}"#,
        ] {
            assert_eq!(parse(text).unwrap_err(), FORMAT_2_RETIRED, "{text}");
        }
        assert!(parse(r#"{"format":3,"kind":"widget"}"#).unwrap_err().contains("unknown kind"));
    }

    /// With two themes and no app, the check reads only the tone groups
    /// and members both define, and says so.
    #[test]
    fn several_themes_and_no_app_narrow_tone_groups_to_what_every_theme_defines() {
        let tones = |members: &[&str]| {
            let mut m = serde_json::Map::new();
            for name in members {
                m.insert((*name).into(), json!({"bg": {"color": "#112233"}}));
            }
            json!({"intent": {"tokens": ["bg"], "members": m}})
        };
        let theme = |name: &str, members: &[&str]| {
            let mut t: Json = serde_json::from_str(&starter_theme().save()).unwrap();
            t["name"] = json!(name);
            t["tones"] = tones(members);
            t
        };
        let card = json!({"format":3,"kind":"component","name":"Chip",
            "props":[{"name":"tone","type":{"tone":"intent"},"default":{"tone":"brand"}}],
            "sheets":{"root":{"axes":{"tone":{"default":"brand","arms":{}}}}},
            "body":[{"id":"root","c":"view","props":{"style":{"sheet":"root"}}}]});
        let (_dir, p) = project(&[
            (TOKENS_FILE, serde_json::from_str(&starter_tokens().save()).unwrap()),
            ("design/themes/a.theme.json", theme("a", &["primary", "brand"])),
            ("design/themes/b.theme.json", theme("b", &["primary"])),
            ("design/chip.component.json", card),
        ]);
        let view = p.theme_view("design/chip.component.json");
        assert_eq!(view.groups["intent"].members, ["primary"]);
        assert!(view.note.contains("every theme defines"), "{}", view.note);
        let (text, errors) = report(&p, "design/chip.component.json", &natives());
        assert!(errors && text.contains("brand"), "{text}");
        assert!(text.contains("every theme defines"), "{text}");
    }

    /// G-8: a handler calls the functions the catalog lists as marked, by
    /// path or by action name, each with its argument types.
    #[test]
    fn a_handler_calls_the_functions_the_vocabulary_lists() {
        let function = |path: &str, action: &str, args: Json| -> design_model::vocab::FnSpec {
            serde_json::from_value(json!({"path": path, "action": action, "args": args})).unwrap()
        };
        let vocab = Vocabulary {
            project: "my_app".into(),
            functions: vec![
                function("my_app::actions::save", "", json!([["id", "text"]])),
                function("toaster::show", "toast.show", json!([["message", "text"]])),
            ],
            ..Default::default()
        };
        let catalogued = Catalogued::of(&vocab);
        let check = |handler: Json, uses: Json| {
            let (_dir, p) = project(&[("design/row.component.json", json!({
                "format": 3, "kind": "component", "name": "Row", "uses": uses,
                "props": [{"name": "id", "type": "text"}],
                "body": [{"id": "root", "c": "pressable", "props": {"on_click": handler}}]
            }))]);
            report(&p, "design/row.component.json", &catalogued)
        };
        let id = json!([{"prop": "id"}]);
        for path in ["app::actions::save", "toaster::show"] {
            let (text, errors) = check(json!({"call": path, "args": id}), json!([]));
            assert!(!errors, "{path}: {text}");
        }
        let (text, errors) = check(json!({"action": "toast.show", "args": id}), json!(["toast.show"]));
        assert!(!errors, "{text}");
        for (handler, code) in [
            (json!({"call": "app::actions::drop"}), "unknown-function"),
            (json!({"action": "toast.hide"}), "unknown-action"),
            (json!({"call": "app::actions::save"}), "emit-args"),
            (json!({"call": "app::actions::save", "args": [{"bool": true}]}), "type"),
        ] {
            let (text, errors) = check(handler, json!([]));
            assert!(errors && text.contains(code), "{code}: {text}");
        }
        // The stock kit's catalog can't know the project's functions.
        let (_dir, p) = project(&[("design/row.component.json", json!({
            "format": 3, "kind": "component", "name": "Row", "uses": ["camera.capture"],
            "body": [{"id": "root", "c": "pressable", "props": {"on_click": [{"call": "app::a::b"}, {"action": "camera.capture"}]}}]
        }))]);
        let (text, errors) = report(&p, "design/row.component.json", &Catalogued { partial: true, ..Default::default() });
        assert!(!errors && text.contains("warning [unknown-function]") && text.contains("--project-host"), "{text}");
    }
}
