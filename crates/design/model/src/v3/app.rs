//! The format-3 app file (docs/specs/3868-design-primitives.md §5.1): the
//! routes and navigator, plus the project's token set and themes. A route's `screen` is a format-3 definition of kind
//! `screen`; the app names its themes and which one it starts with.
//!
//! ```json
//! { "format": 3, "kind": "app", "name": "Portfolio", "navigator": "swap",
//!   "routes": [ { "id": "home", "path": "/", "label": "Home", "screen": "design/home.screen.json" } ],
//!   "tokens": "design/tokens.json",
//!   "themes": ["design/themes/default.theme.json"],
//!   "default_theme": "default" }
//! ```
//!
//! `themes` are files, or themes written in Rust by the path a component
//! has (`app::acme`, `idea_theme::idea`; §9.7), which bring their own token
//! set. `default_theme` is a theme's `name` (the name `extends` uses too; a
//! Rust theme's is its path). Without `default_theme` the app starts in its
//! first listed theme.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::def::{DefKind, FORMAT_3};
pub use crate::app::Navigator;
use crate::check::Diagnostic;

/// One format-3 app file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub format: u32,
    /// Always `app`.
    pub kind: String,
    /// PascalCase.
    pub name: String,
    pub navigator: Navigator,
    /// Root first.
    pub routes: Vec<Route>,
    /// The token set file, project-relative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<String>,
    /// Theme files, project-relative, and Rust themes by path
    /// ([`is_rust_theme`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub themes: Vec<String>,
    /// The `name` of the theme the app starts in; the first listed when
    /// absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_theme: Option<String>,
}

/// One destination.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// What `navigate` actions name (`back` is reserved).
    pub id: String,
    /// A static URL path from `/`.
    pub path: String,
    pub label: String,
    /// The screen definition file, project-relative.
    pub screen: String,
}

/// What [`App::check`] needs to read the files an app names.
pub trait AppFiles {
    /// The definition at `path`: its kind and name, or why it can't be read.
    fn definition(&self, path: &str) -> Result<(DefKind, String), String>;
    /// Whether `path` holds a token set, or why not.
    fn token_set(&self, path: &str) -> Result<(), String>;
    /// The `name` of the theme at `path`, a file or a Rust theme, or why it
    /// can't be read.
    fn theme(&self, path: &str) -> Result<String, String>;
    /// Whether the theme at `path` has tokens with no token set of the
    /// project's: a Rust theme's own, or those of the one it extends.
    fn brings_tokens(&self, path: &str) -> bool {
        is_rust_theme(path)
    }
}

/// Whether `path` names a theme written in Rust: `app::acme`,
/// `idea_theme::idea`.
pub fn is_rust_theme(path: &str) -> bool {
    let ident = |s: &str| s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    path.contains("::") && path.split("::").all(ident)
}

impl App {
    /// A new app with these routes and no token set or themes.
    pub fn new(name: &str, navigator: Navigator, routes: Vec<Route>) -> App {
        App {
            format: FORMAT_3,
            kind: "app".into(),
            name: name.into(),
            navigator,
            routes,
            tokens: None,
            themes: Vec::new(),
            default_theme: None,
        }
    }

    pub fn load(json: &str) -> Result<App, String> {
        serde_json::from_str(json).map_err(|e| format!("app: {e}"))
    }

    /// The file's text: pretty JSON with a trailing newline.
    pub fn save(&self) -> String {
        let mut s = serde_json::to_string_pretty(self).expect("an app serializes");
        s.push('\n');
        s
    }

    /// A route by id or path; the root (first) route when `key` is `None`.
    pub fn route(&self, key: Option<&str>) -> Result<&Route, String> {
        match key {
            None => self.routes.first().ok_or_else(|| "the app has no routes".into()),
            Some(k) => self.routes.iter().find(|r| r.id == k || r.path == k).ok_or_else(|| format!("unknown route {k:?}")),
        }
    }

    /// Whether a `navigate` action may name `id`.
    pub fn has_route(&self, id: &str) -> bool {
        self.routes.iter().any(|r| r.id == id)
    }

    /// Every finding about the file and the files it names. No errors
    /// means every route mounts a screen definition and the theme the app
    /// starts in exists. The screens' and themes' own checks run on those
    /// files.
    pub fn check(&self, files: &dyn AppFiles) -> Vec<Diagnostic> {
        let mut out = Vec::new();
        let err = |out: &mut Vec<Diagnostic>, code: &str, at: &str, msg: String| out.push(Diagnostic::error(code, None, Some(at), msg));
        if self.format != FORMAT_3 {
            err(&mut out, "format", "format", format!("a format-3 app is format {FORMAT_3}"));
        }
        if self.kind != "app" {
            err(&mut out, "format", "kind", "an app's kind is `app`".into());
        }
        if !pascal(&self.name) {
            err(&mut out, "name", "name", format!("app name `{}` must be PascalCase", self.name));
        }
        if self.routes.is_empty() {
            err(&mut out, "route", "routes", "the app needs a root route".into());
        }
        let mut ids = BTreeSet::new();
        let mut paths = BTreeSet::new();
        let mut screens = BTreeSet::new();
        for r in &self.routes {
            let at = format!("routes.{}", r.id);
            if !route_id(&r.id) {
                err(&mut out, "route", &at, format!("route id `{}` must be letters, digits and _, and not `back`", r.id));
            }
            if !ids.insert(r.id.as_str()) {
                err(&mut out, "route", &at, format!("route id `{}` is used twice", r.id));
            }
            if !static_path(&r.path) {
                err(&mut out, "route", &at, format!("route path `{}` must be a static path from `/`", r.path));
            }
            if !paths.insert(r.path.as_str()) {
                err(&mut out, "route", &at, format!("route path `{}` is used twice", r.path));
            }
            if r.label.trim().is_empty() {
                err(&mut out, "route", &at, "a route needs a label".into());
            }
            if !file_path(&r.screen) {
                err(&mut out, "route", &at, format!("screen `{}` must be a project-relative .json path", r.screen));
                continue;
            }
            match files.definition(&r.screen) {
                Ok((DefKind::Screen, name)) => {
                    if !screens.insert(name.clone()) {
                        err(&mut out, "route", &at, format!("screen `{name}` is mounted by two routes; each route has its own screen"));
                    }
                }
                Ok((DefKind::Component, name)) => {
                    err(&mut out, "route", &at, format!("`{}` is component `{name}`; a route mounts a screen", r.screen))
                }
                Err(e) => err(&mut out, "route", &at, format!("{}: {e}", r.screen)),
            }
        }
        if let Some(tokens) = &self.tokens {
            if !file_path(tokens) {
                err(&mut out, "tokens", "tokens", format!("`{tokens}` must be a project-relative .json path"));
            } else if let Err(e) = files.token_set(tokens) {
                err(&mut out, "tokens", "tokens", format!("{tokens}: {e}"));
            }
        }
        let mut names = Vec::new();
        let mut listed = BTreeSet::new();
        for path in &self.themes {
            let at = format!("themes.{path}");
            if !listed.insert(path) {
                err(&mut out, "theme", &at, format!("`{path}` is listed twice"));
                continue;
            }
            if !file_path(path) && !is_rust_theme(path) {
                err(&mut out, "theme", &at, format!("`{path}` must be a project-relative .json path or a Rust theme's (`app::acme`)"));
                continue;
            }
            match files.theme(path) {
                Ok(name) => names.push(name),
                Err(e) => err(&mut out, "theme", &at, format!("{path}: {e}")),
            }
        }
        if let Some(name) = &self.default_theme {
            if !names.contains(name) {
                err(&mut out, "theme", "default_theme", format!("default theme `{name}` is not one of the app's themes ({})", names.join(", ")));
            }
        }
        if self.tokens.is_none() && self.themes.iter().any(|t| !files.brings_tokens(t)) {
            err(&mut out, "tokens", "tokens", "an app with theme files names its token set".into());
        }
        out
    }

    /// The theme name the app starts in: `default_theme`, else the first
    /// listed theme's (read through `files`).
    pub fn starting_theme(&self, files: &dyn AppFiles) -> Option<String> {
        self.default_theme.clone().or_else(|| self.themes.first().and_then(|p| files.theme(p).ok()))
    }
}

fn pascal(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_uppercase()) && s.chars().all(|c| c.is_ascii_alphanumeric()) && s != "Self"
}

fn route_id(s: &str) -> bool {
    !s.is_empty() && s != "back" && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn static_path(p: &str) -> bool {
    p == "/"
        || (p.starts_with('/')
            && p[1..].split('/').all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))))
}

fn file_path(p: &str) -> bool {
    p.ends_with(".json") && p.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

// ---- edit operations ------------------------------------------------------

/// One edit to an app file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum AppOp {
    /// Add a route at `index` (the end when absent), or replace the route
    /// with its id in place.
    SetRoute {
        route: Route,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        index: Option<usize>,
    },
    RemoveRoute { id: String },
    /// Move a route to `index` (0 makes it the root).
    MoveRoute { id: String, index: usize },
    /// Add a theme, a file or a Rust one (at the end), or do nothing when
    /// listed.
    AddTheme { path: String },
    RemoveTheme { path: String },
    /// `name`, `navigator` (`swap` or `stack`), `tokens` or
    /// `default_theme`; `value` absent clears the optional ones.
    SetField {
        field: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<String>,
    },
}

/// Apply `ops` all-or-nothing: on the first that fails `app` is untouched
/// and the error names that op. The result is checked by [`App::check`],
/// not here.
pub fn apply_app(app: &mut App, ops: &[AppOp]) -> Result<(), String> {
    let mut next = app.clone();
    for (i, op) in ops.iter().enumerate() {
        apply_one(&mut next, op).map_err(|e| format!("op {i}: {e}"))?;
    }
    *app = next;
    Ok(())
}

fn apply_one(app: &mut App, op: &AppOp) -> Result<(), String> {
    let position = |app: &App, id: &str| app.routes.iter().position(|r| r.id == id).ok_or_else(|| format!("no route `{id}`"));
    match op {
        AppOp::SetRoute { route, index } => match app.routes.iter().position(|r| r.id == route.id) {
            Some(at) => {
                if index.is_some() {
                    return Err(format!("route `{}` exists; move_route changes its place", route.id));
                }
                app.routes[at] = route.clone();
            }
            None => {
                let at = index.unwrap_or(app.routes.len());
                if at > app.routes.len() {
                    return Err(format!("index {at} is past the end ({} routes)", app.routes.len()));
                }
                app.routes.insert(at, route.clone());
            }
        },
        AppOp::RemoveRoute { id } => {
            let at = position(app, id)?;
            app.routes.remove(at);
        }
        AppOp::MoveRoute { id, index } => {
            let at = position(app, id)?;
            if *index >= app.routes.len() {
                return Err(format!("index {index} is past the last route ({} routes)", app.routes.len()));
            }
            let route = app.routes.remove(at);
            app.routes.insert(*index, route);
        }
        AppOp::AddTheme { path } => {
            if !app.themes.contains(path) {
                app.themes.push(path.clone());
            }
        }
        AppOp::RemoveTheme { path } => {
            let at = app.themes.iter().position(|p| p == path).ok_or_else(|| format!("theme `{path}` is not listed"))?;
            app.themes.remove(at);
        }
        AppOp::SetField { field, value } => match (field.as_str(), value) {
            ("name", Some(v)) => app.name = v.clone(),
            ("navigator", Some(v)) => {
                app.navigator = serde_json::from_value(serde_json::json!(v)).map_err(|_| format!("navigator is `swap` or `stack`, not `{v}`"))?
            }
            ("tokens", v) => app.tokens = v.clone(),
            ("default_theme", v) => app.default_theme = v.clone(),
            ("name" | "navigator", None) => return Err(format!("`{field}` can't be cleared")),
            _ => return Err(format!("unknown field `{field}`: name, navigator, tokens or default_theme")),
        },
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Severity;
    use std::collections::BTreeMap;

    struct Files {
        defs: BTreeMap<&'static str, (DefKind, &'static str)>,
        themes: BTreeMap<&'static str, &'static str>,
    }

    impl AppFiles for Files {
        fn definition(&self, path: &str) -> Result<(DefKind, String), String> {
            self.defs.get(path).map(|(k, n)| (*k, n.to_string())).ok_or_else(|| "no such file".into())
        }
        fn token_set(&self, path: &str) -> Result<(), String> {
            (path == "design/tokens.json").then_some(()).ok_or_else(|| "no such file".into())
        }
        fn theme(&self, path: &str) -> Result<String, String> {
            self.themes.get(path).map(|n| n.to_string()).ok_or_else(|| "no such file".into())
        }
    }

    fn files() -> Files {
        Files {
            defs: BTreeMap::from([
                ("design/home.screen.json", (DefKind::Screen, "Home")),
                ("design/about.screen.json", (DefKind::Screen, "About")),
                ("design/badge.component.json", (DefKind::Component, "Badge")),
            ]),
            themes: BTreeMap::from([("design/themes/default.theme.json", "default"), ("design/themes/night.theme.json", "night")]),
        }
    }

    const APP: &str = r#"{
  "format": 3,
  "kind": "app",
  "name": "Portfolio",
  "navigator": "swap",
  "routes": [
    {
      "id": "home",
      "path": "/",
      "label": "Home",
      "screen": "design/home.screen.json"
    },
    {
      "id": "about",
      "path": "/about",
      "label": "About",
      "screen": "design/about.screen.json"
    }
  ],
  "tokens": "design/tokens.json",
  "themes": [
    "design/themes/default.theme.json",
    "design/themes/night.theme.json"
  ],
  "default_theme": "night"
}
"#;

    fn errors(found: &[Diagnostic]) -> Vec<String> {
        found.iter().filter(|d| d.severity == Severity::Error).map(|d| d.message.clone()).collect()
    }

    #[test]
    fn an_app_round_trips_byte_for_byte_and_checks_clean() {
        let app = App::load(APP).unwrap();
        assert_eq!(app.save(), APP);
        assert_eq!(errors(&app.check(&files())), Vec::<String>::new());
        assert_eq!(app.starting_theme(&files()).as_deref(), Some("night"));
        let mut first = app.clone();
        first.default_theme = None;
        assert_eq!(first.starting_theme(&files()).as_deref(), Some("default"));
        assert_eq!(app.route(None).unwrap().id, "home");
        assert_eq!(app.route(Some("/about")).unwrap().id, "about");
        assert!(app.has_route("about") && !app.has_route("back"));
    }

    #[test]
    fn a_format_2_app_with_a_kit_is_refused_by_name() {
        let e = App::load(r#"{"format":2,"kind":"app","kit":"32.2.0","name":"A","navigator":"swap","routes":[]}"#).unwrap_err();
        assert!(e.contains("kit"), "{e}");
    }

    #[test]
    fn the_check_names_each_broken_reference() {
        let mut app = App::load(APP).unwrap();
        app.routes.push(Route { id: "back".into(), path: "/about".into(), label: " ".into(), screen: "design/badge.component.json".into() });
        app.routes.push(Route { id: "gone".into(), path: "/a//b".into(), label: "Gone".into(), screen: "../x.json".into() });
        app.routes.push(Route { id: "again".into(), path: "/again".into(), label: "Again".into(), screen: "design/home.screen.json".into() });
        app.themes.push("design/themes/missing.theme.json".into());
        app.default_theme = Some("dawn".into());
        app.name = "portfolio".into();
        let found = errors(&app.check(&files()));
        for want in [
            "PascalCase",
            "not `back`",
            "`/about` is used twice",
            "needs a label",
            "a route mounts a screen",
            "static path",
            "project-relative .json path",
            "mounted by two routes",
            "missing.theme.json: no such file",
            "default theme `dawn`",
        ] {
            assert!(found.iter().any(|e| e.contains(want)), "{want}: {found:#?}");
        }
        let mut themes_only = App::load(APP).unwrap();
        themes_only.tokens = None;
        assert!(errors(&themes_only.check(&files())).iter().any(|e| e.contains("names its token set")));
        // A Rust theme has its own.
        themes_only.themes = vec!["idea_theme::idea".into()];
        themes_only.default_theme = None;
        let found = errors(&themes_only.check(&files()));
        assert_eq!(found, ["idea_theme::idea: no such file"]);
        themes_only.themes = vec!["app::acme".into(), "app::".into(), "acme".into()];
        assert_eq!(themes_only.check(&files()).iter().filter(|d| d.message.contains("or a Rust theme's")).count(), 2);
        let empty = App::new("Empty", Navigator::Stack, vec![]);
        assert!(errors(&empty.check(&files())).iter().any(|e| e.contains("root route")));
    }

    #[test]
    fn edit_ops_are_all_or_nothing() {
        let mut app = App::load(APP).unwrap();
        let contact = Route { id: "contact".into(), path: "/contact".into(), label: "Contact".into(), screen: "design/contact.screen.json".into() };
        let ops: Vec<AppOp> = serde_json::from_value(serde_json::json!([
            {"op": "set_route", "route": contact, "index": 1},
            {"op": "move_route", "id": "about", "index": 0},
            {"op": "set_field", "field": "navigator", "value": "stack"},
            {"op": "set_field", "field": "default_theme"},
            {"op": "add_theme", "path": "design/themes/dusk.theme.json"},
            {"op": "remove_theme", "path": "design/themes/night.theme.json"},
            {"op": "set_route", "route": {"id": "home", "path": "/home", "label": "Start", "screen": "design/home.screen.json"}}
        ]))
        .unwrap();
        apply_app(&mut app, &ops).unwrap();
        assert_eq!(app.routes.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["about", "home", "contact"]);
        assert_eq!(app.routes[1].label, "Start");
        assert_eq!(app.navigator, Navigator::Stack);
        assert_eq!(app.default_theme, None);
        assert_eq!(app.themes, ["design/themes/default.theme.json", "design/themes/dusk.theme.json"]);

        let before = app.clone();
        let bad: Vec<AppOp> = serde_json::from_value(serde_json::json!([
            {"op": "remove_route", "id": "about"},
            {"op": "set_field", "field": "navigator", "value": "drawer"}
        ]))
        .unwrap();
        let e = apply_app(&mut app, &bad).unwrap_err();
        assert!(e.starts_with("op 1:") && e.contains("swap"), "{e}");
        assert_eq!(app, before, "nothing applied");
        for (op, want) in [
            (serde_json::json!({"op": "remove_route", "id": "nope"}), "no route `nope`"),
            (serde_json::json!({"op": "move_route", "id": "home", "index": 9}), "past the last route"),
            (serde_json::json!({"op": "set_field", "field": "name"}), "can't be cleared"),
            (serde_json::json!({"op": "set_field", "field": "kit", "value": "1"}), "unknown field"),
            (serde_json::json!({"op": "remove_theme", "path": "x.json"}), "not listed"),
        ] {
            let e = apply_app(&mut app, &[serde_json::from_value(op).unwrap()]).unwrap_err();
            assert!(e.contains(want), "{want}: {e}");
        }
    }
}
