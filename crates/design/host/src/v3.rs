//! The render op (docs/specs/3868-design-primitives.md §4.2
//! Preview, §8.5 "Project preview"): a format-3 design drawn by
//! design-live's interpreter in its still mode, with the project's real
//! components linked, over SSR.
//!
//! The request carries the same upload the stock renderer's format-3 path
//! draws (design-mcp's `live::source3`: the opened definition and every
//! declarative component it places, its libraries' too, the app, the token
//! set, the themes and the framework manifest the check ran against) and the
//! same frame controls (design-preview's `src/v3.rs`):
//! - **`mode`**: `light`, `dark` or `system`, or a mode by name. `system`
//!   draws the mode SSR's scheme reports (light) and the page carries the
//!   other modes as `prefers-color-scheme` / `[data-theme]` palettes.
//! - **`theme`**: one of the themes the upload offers; else its start.
//! - **`props`**: the root definition's props as model literals
//!   (`{"bool": true}`); one that doesn't read as its declared type, or
//!   names no prop, is dropped, as the stock harness drops it.
//!
//! The app's own theme install (`HostConfig::install_theme`) runs first,
//! for the native components a design places (`"native": true`); the
//! design's theme installs over it, so the design's own tokens win where
//! the names meet.
//!
//! A still render runs no handlers, so it reports no `emit`s: the stock
//! frame's event log has nothing to hear here. A `navigate` or a slot
//! function shows as a note only when something would run it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use design_live::theme::{self, LiveTheme};
use design_live::v3::{self as live, Host, Interpreter, Revision, V};
use design_manifest::Manifest;
use design_model::v3::{self, App, DefaultMode, Definition, Library, LibraryTokens, Literal, NodeKind, PropType, ResolvedTheme, Theme, TokenSet};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::render::{rendered_text, OutlineEntry, RenderError, RenderRequest, Rendered};

/// Whether a render request's `source` is a format-3 upload.
pub fn is_format3(source: &str) -> bool {
    serde_json::from_str::<Json>(source).ok().is_some_and(|v| v.get("format").and_then(Json::as_u64) == Some(u64::from(v3::FORMAT_3)))
}

/// A format-3 render: the upload and the frame's controls, as the stock
/// renderer's page asks for them.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Request {
    /// The upload, as JSON text (what `live::source3` returns).
    pub source: String,
    /// The route to draw, for an app; its first route when `None`.
    #[serde(default)]
    pub route: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub props: BTreeMap<String, Json>,
}

/// The theme and mode a render drew in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Showing {
    pub theme: String,
    pub mode: String,
}

/// A format-3 upload, read. Mirrors design-preview's `v3::Upload`, which
/// can't be shared: design-preview depends on this crate.
struct Upload {
    kind: String,
    root: String,
    definitions: BTreeMap<String, Definition>,
    app: Option<App>,
    tokens: Option<TokenSet>,
    themes: Vec<Theme>,
    /// The token set of each of `themes` written in Rust, by its name; a
    /// file's is `tokens`.
    rust_tokens: BTreeMap<String, TokenSet>,
    offered: Vec<String>,
    theme: Option<String>,
    /// The tokens the Rust definitions of the upload read, with their
    /// library's values: what each theme lacks of them is added to it.
    library: LibraryTokens,
    /// The Rust components placed, by path, with their prop names.
    natives: BTreeMap<String, Vec<String>>,
    manifest: Manifest,
}

#[derive(Deserialize)]
struct Raw {
    kind: String,
    root: String,
    definitions: BTreeMap<String, Json>,
    app: Option<App>,
    tokens: Option<TokenSet>,
    #[serde(default)]
    themes: Vec<Theme>,
    #[serde(default)]
    rust_tokens: BTreeMap<String, TokenSet>,
    #[serde(default)]
    offered: Vec<String>,
    theme: Option<String>,
    #[serde(default)]
    library: LibraryTokens,
    #[serde(default)]
    natives: BTreeMap<String, Vec<String>>,
    manifest: Manifest,
}

impl Upload {
    fn parse(source: &str) -> Result<Upload, String> {
        let raw: Raw = serde_json::from_str(source).map_err(|e| format!("format-3 upload: {e}"))?;
        let mut definitions = BTreeMap::new();
        for (key, json) in raw.definitions {
            let def = Definition::load(&json.to_string()).map_err(|e| format!("{key}: {e}"))?;
            definitions.insert(key, def);
        }
        Ok(Upload {
            kind: raw.kind,
            root: raw.root,
            definitions,
            app: raw.app,
            tokens: raw.tokens,
            themes: raw.themes,
            rust_tokens: raw.rust_tokens,
            offered: raw.offered,
            theme: raw.theme,
            library: raw.library,
            natives: raw.natives,
            manifest: raw.manifest,
        })
    }

    /// The definition route `id` draws: an app's route (its first when
    /// `None`); a screen or component opened alone draws itself.
    fn screen(&self, route: Option<&str>) -> Result<String, String> {
        let Some(app) = self.app.as_ref().filter(|_| self.kind == "app") else { return Ok(self.root.clone()) };
        let r = match route {
            Some(id) => app.routes.iter().find(|r| r.id == id).ok_or_else(|| format!("unknown route `{id}`"))?,
            None => app.routes.first().ok_or("the app has no routes")?,
        };
        Ok(r.screen.clone())
    }

    /// Theme `name` resolved through its `extends` and `derive`, with the
    /// library tokens it lacks.
    fn resolve(&self, name: &str) -> Result<ResolvedTheme, String> {
        let lib = Library::of(self.tokens.as_ref(), &self.themes, &self.rust_tokens);
        let (resolved, diags) = v3::resolve(name, &lib, &self.manifest);
        if design_model::has_errors(&diags) {
            let errors: Vec<String> =
                diags.iter().filter(|d| d.severity == design_model::Severity::Error).map(|d| d.message.clone()).collect();
            return Err(format!("theme `{name}`: {}", errors.join("; ")));
        }
        let resolved = resolved.ok_or_else(|| format!("theme `{name}` doesn't resolve"))?;
        Ok(resolved.with_library(&self.library))
    }

    /// The theme a design without one draws in: none, unless a Rust
    /// definition it places reads tokens.
    fn bare(&self) -> Option<ResolvedTheme> {
        (!self.library.is_empty()).then(|| ResolvedTheme::bare().with_library(&self.library))
    }

    fn revision(&self, screen: &str, theme: Option<&ResolvedTheme>) -> Revision {
        let routes = self.app.as_ref().map(|a| a.routes.iter().map(|r| (r.id.clone(), r.path.clone())).collect()).unwrap_or_default();
        Revision { definitions: self.definitions.clone(), root: screen.to_owned(), theme: theme.cloned(), routes, natives: self.natives.clone() }
    }
}

/// A root prop's value from the harness, as design-preview's `v3::prop_value`
/// reads it: a model literal of the declared type, else `None`.
fn prop_value(decl: &v3::PropDecl, value: &Json) -> Option<V> {
    let literal: Literal = serde_json::from_value(value.clone()).ok()?;
    let fits = matches!(
        (&decl.ty, &literal),
        (PropType::Text, Literal::Text(_))
            | (PropType::Bool, Literal::Bool(_))
            | (PropType::Number, Literal::Number(_))
            | (PropType::Icon, Literal::Icon(_))
            | (PropType::Image, Literal::Image(_) | Literal::Text(_))
            | (PropType::Choice(_), Literal::Choice(_))
            | (PropType::Tone(_), Literal::Tone(_))
            | (PropType::Token(_), Literal::Token(_))
            | (PropType::List(_), Literal::List(_))
            | (PropType::Record(_), Literal::Record(_))
    );
    if let (PropType::Choice(keys), Literal::Choice(k)) = (&decl.ty, &literal) {
        if !keys.contains(k) {
            return None;
        }
    }
    fits.then(|| match (&decl.ty, literal) {
        // An image may be given as plain text (`/assets/hero.jpg`).
        (PropType::Image, Literal::Text(s)) => V::Image(s),
        (_, l) => V::of(&l),
    })
}

fn props(def: &Definition, given: &BTreeMap<String, Json>) -> BTreeMap<String, V> {
    def.props.iter().filter_map(|decl| Some((decl.name.clone(), prop_value(decl, given.get(&decl.name)?)?))).collect()
}

/// The mode `choice` names in `theme`, as the stock frame reads it:
/// `system`, `light` or `dark` (the mode serving that scheme, or a mode of
/// that name), or a mode by name.
fn mode_choice(theme: &LiveTheme, choice: &str) -> Result<DefaultMode, String> {
    use runtime_shared::ColorScheme;
    match choice {
        "system" => Ok(DefaultMode::System),
        "light" | "dark" => {
            let scheme = if choice == "dark" { ColorScheme::Dark } else { ColorScheme::Light };
            theme
                .modes
                .iter()
                .find(|m| m.scheme == Some(scheme))
                .or_else(|| theme.mode(choice))
                .map(|m| DefaultMode::Mode(m.name.to_string()))
                .ok_or_else(|| format!("theme `{}` has no {choice} mode", theme.name))
        }
        name => theme.mode(name).map(|m| DefaultMode::Mode(m.name.to_string())).ok_or_else(|| format!("theme `{}` has no mode `{name}`", theme.name)),
    }
}

/// Draw `req` at `size`. `install_theme` is the app's theme install, run
/// first in the render's world.
pub fn render(req: &Request, size: &RenderRequest, install_theme: fn()) -> Result<Rendered, RenderError> {
    let plain = |message: String| RenderError { node: None, message };
    // Everything a bad upload or control can fail on, before the render
    // thread: the drawing itself then only fails on a component's panic.
    let upload = Upload::parse(&req.source).map_err(plain)?;
    let screen = upload.screen(req.route.as_deref()).map_err(plain)?;
    let name = req.theme.clone().filter(|t| upload.offered.contains(t)).or_else(|| upload.theme.clone());
    let (resolved, live_theme, choice) = match &name {
        Some(name) => {
            let r = upload.resolve(name).map_err(plain)?;
            let l = LiveTheme::new(&r, &upload.manifest).map_err(plain)?;
            let choice = req.mode.as_deref().map(|m| mode_choice(&l, m)).transpose().map_err(plain)?;
            (Some(r), Some(l), choice)
        }
        None if req.mode.is_some() => return Err(plain("this design has no theme, so it has no modes".into())),
        None => match upload.bare() {
            Some(r) => {
                let l = LiveTheme::new(&r, &upload.manifest).map_err(plain)?;
                (Some(r), Some(l), None)
            }
            None => (None, None, None),
        },
    };
    let rev = upload.revision(&screen, resolved.as_ref());
    let found = live::problems(&rev, &upload.manifest, &Host::default());
    if !found.is_empty() {
        return Err(plain(found.join("\n")));
    }
    let root = upload.definitions.get(&screen).expect("the check found the root");
    let root_props = props(root, &req.props);
    let entries = outline(&upload.definitions, root);

    let (page, notes, showing) = ssr(rev, upload.manifest, live_theme, choice, root_props, install_theme, size).map_err(|message| {
        let node = message.strip_prefix("node `").and_then(|r| r.split_once('`')).map(|(id, _)| id.to_string());
        RenderError { node, message }
    })?;
    let text = rendered_text(&page.html, &page.head_css);
    let outline = entries
        .into_iter()
        .map(|mut e| {
            e.shown = (!e.texts.is_empty()).then(|| e.texts.iter().all(|t| text.contains(t.as_str())));
            e
        })
        .collect();
    let document = backend_ssr::render_document(&page, None, None, None);
    Ok(Rendered { html: page.html, head_css: page.head_css, document, text, outline, notes, showing })
}

type Drawn = (backend_ssr::RenderedPage, Vec<String>, Option<Showing>);

/// The drawing over SSR on its own large-stack thread: a fresh world and
/// theme, and a panic caught.
fn ssr(
    rev: Revision,
    manifest: Manifest,
    live_theme: Option<LiveTheme>,
    choice: Option<DefaultMode>,
    root_props: BTreeMap<String, V>,
    install_theme: fn(),
    size: &RenderRequest,
) -> Result<Drawn, String> {
    let (width, height) = (size.width, size.height);
    // `Revision`, `LiveTheme` and `V` hold no `Rc`s; they move to the
    // thread as they are.
    std::thread::Builder::new()
        .stack_size(32 << 20)
        .spawn(move || {
            let notes = Rc::new(RefCell::new(Vec::new()));
            let showing = Rc::new(RefCell::new(None));
            let (out, shown) = (notes.clone(), showing.clone());
            let page = backend_ssr::newcore::render_path_with("/", |_| {}, move || {
                runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(width, height));
                install_theme();
                if let Some(l) = live_theme {
                    let handle = theme::install(l);
                    if let Some(choice) = choice {
                        handle.select(choice).expect("the mode was checked against this theme");
                    }
                    // Library tokens alone are no theme of the design's.
                    if !handle.theme().is_empty() {
                        *shown.borrow_mut() = Some(Showing { theme: handle.theme(), mode: handle.mode().to_string() });
                    }
                }
                let interp = Interpreter::still(rev, Rc::new(manifest), &Host::default(), out)
                    .unwrap_or_else(|problems| panic!("{}", problems.join("\n")));
                interp.root(&root_props)
            });
            let notes = notes.borrow().clone();
            let showing = showing.borrow().clone();
            (page, notes, showing)
        })
        .expect("spawn a render thread")
        .join()
        .map_err(|panic| {
            panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_else(|| "the render panicked".to_string())
        })
}

/// One entry per node of the drawn definition, in tree order, with the
/// text it puts on the page when that is a literal: a `text` primitive's
/// `content` (a template's literal pieces), and the literal a component
/// instance passes to a prop its definition shows as a `text`'s content.
/// Other text literals (a link's route, an accessibility label) aren't
/// visible text, so they aren't looked for. `shown` is filled after the
/// render.
fn outline(defs: &BTreeMap<String, Definition>, root: &Definition) -> Vec<OutlineEntry> {
    let mut out = Vec::new();
    for n in &root.body {
        walk(defs, n, 0, &mut out);
    }
    out
}

fn walk(defs: &BTreeMap<String, Definition>, node: &v3::Node, depth: usize, out: &mut Vec<OutlineEntry>) {
    let mut texts = Vec::new();
    let what = match node.kind() {
        Some(NodeKind::Primitive(p)) => {
            if p == "text" {
                if let Some(content) = node.props.get("content") {
                    shown_texts(content, &mut texts);
                }
            }
            p.to_string()
        }
        Some(NodeKind::Component(c)) => {
            if let Some(def) = defs.get(c) {
                for prop in content_props(def) {
                    if let Some(v) = node.props.get(&prop) {
                        shown_texts(v, &mut texts);
                    }
                }
            }
            c.rsplit("::").next().unwrap_or(c).to_string()
        }
        Some(NodeKind::Native(c)) => format!("native {}", c.rsplit("::").next().unwrap_or(c)),
        Some(NodeKind::Slot(s)) => format!("slot {s}"),
        Some(NodeKind::If) => "if".into(),
        Some(NodeKind::Match) => "match".into(),
        Some(NodeKind::For) => "for".into(),
        None => "?".into(),
    };
    out.push(OutlineEntry { depth, id: node.id.clone(), what, texts, shown: None });
    for list in node.child_lists() {
        for c in list {
            walk(defs, c, depth + 1, out);
        }
    }
}

/// A literal text, or a template's literal pieces.
fn shown_texts(v: &Json, out: &mut Vec<String>) {
    if let Some(Json::String(s)) = v.get("text") {
        if !s.is_empty() {
            out.push(s.clone());
        }
    } else if let Some(Json::Array(parts)) = v.get("template") {
        out.extend(parts.iter().filter_map(Json::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string));
    }
}

/// The props `def` shows as a `text` primitive's content, directly or in
/// a template.
fn content_props(def: &Definition) -> Vec<String> {
    let mut out = Vec::new();
    for n in def.nodes() {
        if n.kind() != Some(NodeKind::Primitive("text")) {
            continue;
        }
        let Some(content) = n.props.get("content") else { continue };
        let parts = match content.get("template") {
            Some(Json::Array(parts)) => parts.iter().collect(),
            _ => vec![content],
        };
        for p in parts {
            if let Some(Json::String(name)) = p.get("prop") {
                if !out.contains(name) {
                    out.push(name.clone());
                }
            }
        }
    }
    out
}
