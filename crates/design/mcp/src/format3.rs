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
//! The kind comes from the file's `kind` field, not its name, so a file
//! anywhere under `design/` is found. A file whose `format` isn't 3, or
//! that carries format 2's `kit` or `tree`, is format 2: retired (D-5),
//! refused by name with no migration.
//!
//! A definition is checked against the framework manifest and a
//! [`ProjectScope`]: the token kinds and tone groups of the theme it runs
//! under, the project's other definitions (placed as `app::<Name>`), the
//! catalogued components that aren't declarative (placed with
//! `"native": true`), the functions marked `#[declarative_fn]` that a
//! handler may call, by path or by action name ([`Catalogued`]), and the
//! app's route ids. Which theme: the app's
//! starting theme when an app mounts the file (or the project has one
//! app); with no app and one theme, that theme; with several themes and no
//! app, only the tone groups and members every theme defines, so a
//! definition that passes resolves under each.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use design_manifest::Manifest;
use design_model::v3::{
    self, App, AppFiles, DefKind, Definition, Library, PropType, ResolvedTheme, Scope, Theme, TokenSet, ToneGroup, FORMAT_3,
};
use design_model::vocab::Vocabulary;
use design_model::{Diagnostic, Severity};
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

/// What a definition may use from compiled Rust, by path.
#[derive(Clone, Debug, Default)]
pub struct Catalogued {
    /// Components placed with `"native": true`, with their prop names.
    pub natives: BTreeMap<String, Vec<String>>,
    /// Functions marked `#[declarative_fn]`, with their argument types. The
    /// project's own are listed as `app::…` too.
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
}

impl Catalogued {
    pub fn of(vocab: &Vocabulary) -> Catalogued {
        let mut out = Catalogued {
            natives: vocab.components.iter().map(|c| (c.path.clone(), c.fields.iter().map(|f| f.name.clone()).collect())).collect(),
            native_events: vocab
                .components
                .iter()
                .map(|c| {
                    let events = c.fields.iter().filter_map(|f| Some((f.name.clone(), event_values(&f.type_name)?))).collect();
                    (c.path.clone(), events)
                })
                .collect(),
            ..Catalogued::default()
        };
        for f in &vocab.functions {
            let args: Vec<PropType> = f.args.iter().map(|(_, ty)| ty.clone()).collect();
            if !f.numbers.is_empty() {
                let own = f.path.strip_prefix(&format!("{}::", vocab.project)).filter(|_| !vocab.project.is_empty());
                let own = own.map(|own| format!("{PROJECT_PREFIX}{own}"));
                for callee in [Some(f.action.clone()), own, Some(f.path.clone())].into_iter().flatten() {
                    if !callee.is_empty() {
                        out.numbers.insert(callee, f.numbers.clone());
                    }
                }
            }
            if !f.action.is_empty() {
                out.actions.insert(f.action.clone(), args.clone());
            }
            if let Some(own) = f.path.strip_prefix(&format!("{}::", vocab.project)).filter(|_| !vocab.project.is_empty()) {
                out.functions.insert(format!("{PROJECT_PREFIX}{own}"), args.clone());
            }
            out.functions.insert(f.path.clone(), args);
        }
        out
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

    pub fn themes(&self) -> impl Iterator<Item = (&str, &Theme)> {
        self.files.iter().filter_map(|(p, f)| if let File::Theme(t) = f { Some((p.as_str(), t)) } else { None })
    }

    pub fn definitions(&self) -> impl Iterator<Item = (&str, &Definition)> {
        self.files.iter().filter_map(|(p, f)| if let File::Definition(d) = f { Some((p.as_str(), d)) } else { None })
    }

    pub fn apps(&self) -> impl Iterator<Item = (&str, &App)> {
        self.files.iter().filter_map(|(p, f)| if let File::App(a) = f { Some((p.as_str(), a)) } else { None })
    }

    /// Every theme, each with the project's token set (an empty one when
    /// the project has none, so the theme's tokens are reported unknown).
    pub fn library(&self) -> Library {
        let set = self.token_set().map(|(_, t)| t.clone()).unwrap_or_else(|| TokenSet {
            format: FORMAT_3,
            kind: "tokens".into(),
            name: "Tokens".into(),
            groups: Default::default(),
        });
        let mut lib = Library::new();
        for (_, theme) in self.themes() {
            lib.add(theme.clone(), set.clone());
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
        let names: Vec<String> = self.themes().map(|(_, t)| t.name.clone()).collect();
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

    fn theme(&self, path: &str) -> Result<String, String> {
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

impl Scope for ProjectScope<'_> {
    fn token_kind(&self, name: &str) -> Option<String> {
        self.view.kinds.get(name).cloned()
    }

    fn tone_group(&self, group: &str) -> Option<ToneGroup> {
        self.view.groups.get(group).cloned()
    }

    fn definition(&self, path: &str) -> Option<&Definition> {
        self.defs.get(path).copied()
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

/// The check of one file, as text an agent reads, and whether it has
/// errors (an error blocks generation).
pub fn report(project: &Project, path: &str, catalogued: &Catalogued) -> (String, bool) {
    let mut found: Vec<(String, Diagnostic)> = Vec::new();
    let mut notes: Vec<String> = Vec::new();
    let here = |d: Diagnostic| (String::new(), d);
    match project.files.get(path) {
        None => {
            let why = project.unreadable.get(path).cloned().unwrap_or_else(|| "not a design file under design/".into());
            return (format!("{path}: {why}"), true);
        }
        Some(File::Definition(def)) => {
            let scope = project.scope(path, catalogued);
            notes.push(format!("Tokens and tone groups from {}.", scope.view.note));
            found.extend(v3::check(def, manifest(), &scope).into_iter().map(here));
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
            if project.token_set().is_none() {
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
                }
            }
        }
    }
    if catalogued.partial {
        for (_, d) in found.iter_mut().filter(|(_, d)| matches!(d.code.as_ref(), "unknown-function" | "unknown-action")) {
            d.severity = Severity::Warning;
            d.message += " in the stock kit's catalog, which doesn't list the project's functions (--project-host does)";
        }
    }
    let errors = found.iter().filter(|(_, d)| d.severity == Severity::Error).count();
    let mut out = if found.is_empty() {
        "No errors or warnings.".to_string()
    } else {
        format!("{errors} error(s), {} warning(s):\n{}", found.len() - errors, lines(&found))
    };
    for note in notes {
        out += &format!("\n{note}");
    }
    (out, errors > 0)
}

fn lines(found: &[(String, Diagnostic)]) -> String {
    found
        .iter()
        .map(|(file, d)| {
            let sev = if d.severity == Severity::Error { "error" } else { "warning" };
            let file = if file.is_empty() { String::new() } else { format!(" {file}:") };
            let at = match (&d.node, &d.at) {
                (Some(n), Some(a)) => format!(" {n}.{a}"),
                (Some(n), None) => format!(" {n}"),
                (None, Some(a)) => format!(" {a}"),
                (None, None) => String::new(),
            };
            format!("- {sev} [{}]{file}{at}: {}", d.code, d.message)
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
/// modes over shared sizes, following the OS.
pub fn starter_theme() -> Theme {
    Theme::load(
        &json!({
            "format": 3, "kind": "theme", "name": "default",
            "tokens": {
                "spacing-xs": {"px": 4}, "spacing-sm": {"px": 8}, "spacing-md": {"px": 12},
                "spacing-lg": {"px": 16}, "spacing-xl": {"px": 24},
                "radius-sm": {"px": 4}, "radius-md": {"px": 8}, "radius-pill": {"full": true},
                "type-body-size": {"px": 15}, "type-heading-size": {"px": 28}, "type-body-line": {"number": 1.45}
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
/// and every theme, as `#[derive(Tokens)]` and theme constructors) for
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
        let Some((_, d)) = defs.get(&name) else { return Err(format!("no definition named `{name}`")) };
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
    let set = project.token_set();
    let mut out = Vec::new();
    let mut errors = Vec::new();
    match set {
        Some((set_path, set)) if !themes.is_empty() => {
            let mut sources = vec![set_path];
            sources.extend(project.themes().map(|(p, _)| p));
            match design_codegen::v3::generate_tokens(set, &themes, manifest(), options, &sources) {
                Ok(f) => out.push(Generated { path: format!("{GENERATED_DIR}/{}", f.path), text: f.text, once: false }),
                Err(e) => errors.push(format!("{set_path}: {e}")),
            }
        }
        Some(_) => notes.push("No theme: the token module needs one to give its tokens values; add one with design_new.".into()),
        None => {}
    }
    let cg = design_codegen::v3::Project {
        manifest: manifest(),
        tokens: set.map(|(_, t)| t),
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
        for path in ["app::actions::save", "my_app::actions::save", "toaster::show"] {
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
