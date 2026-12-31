//! The renderer's format-3 path (docs/specs/3868-design-primitives.md
//! §4.2 Preview, §5.2, §8.5): one frame of the live studio or of
//! `design_preview`, drawing a format-3 upload with design-live's
//! interpreter.
//!
//! The upload is what design-mcp's `live::source3` builds: the opened
//! definition and every declarative component it places (the project's and
//! its libraries', read from Rust with the library tokens they read), the
//! app it runs under, the token set, the themes and the framework manifest
//! the check ran against (a wasm build doesn't generate one). [`Upload::parse`]
//! reads it; [`Frame`] draws it and takes the page's controls.
//!
//! **Routes.** An app's page shows several frames, so it owns the current
//! route: a `navigate` or `back` in a frame is handed to the page, which
//! tells every frame (`{"route": id}`) and moves its route picker. A frame
//! whose page doesn't take it (`design_preview`'s) goes there itself.
//!
//! **Paper.** Behind the drawing the page paints the theme's page colour,
//! the [`PAPER_TOKEN`] token of the mode showing ([`paper_css`]), so a mode
//! or theme switch repaints it with the rest.
//!
//! A frame holds four things the page changes in place, so a change keeps
//! the drawing's state and scroll:
//! - **the mode**: `light`, `dark` or `system` (or any mode by name), as
//!   `ThemeHandle::select` installs it: `update_tokens` with the tokens
//!   that differ;
//! - **the theme**, from those the upload offers, as `ThemeHandle::set_theme`;
//! - **the root's props**: the studio's harness (§5.2, D-15). Each is a
//!   literal in the model's own form (`{"bool": true}`); a prop the harness
//!   doesn't set takes its default;
//! - **the root's events** (`{"events": {name: bool}}`): `true` binds a
//!   listener, so `is_set` of the event reads true; `false` leaves it unset
//!   and unheard. An event not named is unset but still reported; a required
//!   event is always bound.
//!
//! Every `emit` at the root goes to the page as `{"event", "args"}`, args
//! as model literals: the harness logs it and, for an event with
//! `updates`, holds the value it reports. A call the interpreter can't make
//! (a Rust function, an unregistered action) goes to the page as
//! `{"call", "args"}` each time it runs.
//!
//! In the studio a component is drawn in a **seat** (the upload's `seat`,
//! in pixels of padding); `design_preview`'s upload has none. The page asks
//! whether a drawing has anything to see with [`visible`].
//!
//! A new revision of the upload ([`Frame::revise`]) is put in place when
//! the app's routes are the same; the theme is re-installed with only the
//! tokens that changed. A revision that fails the interpreter's check is
//! refused with the reason and the frame keeps its last good drawing.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use design_live::theme::{self, LiveTheme, ThemeHandle};
use design_live::v3::{self as live, DefinitionView, Host, Revision, V};
use design_manifest::Manifest;
use design_model::v3::{self, App, DefaultMode, Definition, Library, LibraryTokens, Literal, PropType, ResolvedTheme, Theme, TokenSet};
use runtime_core::{signal, ui, Element, Signal};
use runtime_shared::{Color, FlexDirection, Length, StyleRules, StyleSheet, TokenValue, Tokenized};
use serde::Deserialize;
use serde_json::{json, Value as Json};

/// The token a theme names its page colour with.
pub const PAPER_TOKEN: &str = "color-background";

/// What the page paints behind a drawing: [`PAPER_TOKEN`] as the installed
/// theme's CSS variable, clear when its token set has none.
pub fn paper_css() -> String {
    format!("var(--{PAPER_TOKEN}, transparent)")
}

/// Whether `source` is a format-3 upload.
pub fn is_format3(source: &str) -> bool {
    serde_json::from_str::<Json>(source).ok().is_some_and(|v| v.get("format").and_then(Json::as_u64) == Some(u64::from(v3::FORMAT_3)))
}

/// A format-3 upload, read.
#[derive(Clone, Debug)]
pub struct Upload {
    /// The file opened, and its kind (`component`, `screen` or `app`).
    pub path: String,
    pub kind: String,
    /// The definition drawn when no route is chosen.
    pub root: String,
    pub definitions: BTreeMap<String, Definition>,
    pub app: Option<App>,
    pub tokens: Option<TokenSet>,
    pub themes: Vec<Theme>,
    /// The token set of each of `themes` written in Rust, by its name; a
    /// file's is `tokens`.
    pub rust_tokens: BTreeMap<String, TokenSet>,
    /// The themes the theme picker offers, by name.
    pub offered: Vec<String>,
    /// The theme a fresh drawing starts in.
    pub theme: Option<String>,
    /// The padding around a component in the studio, if any.
    pub seat: Option<f32>,
    /// The tokens the Rust definitions of the upload read, with their
    /// library's values: what each theme lacks of them is added to it.
    pub library: LibraryTokens,
    /// The Rust components placed, by path, with their prop names.
    pub natives: BTreeMap<String, Vec<String>>,
    /// The crates the project calls by another name: its name → the crate's.
    pub crates: BTreeMap<String, String>,
    pub manifest: Rc<Manifest>,
}

#[derive(Deserialize)]
struct Raw {
    path: String,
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
    seat: Option<f32>,
    #[serde(default)]
    library: LibraryTokens,
    #[serde(default)]
    natives: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    crates: BTreeMap<String, String>,
    manifest: Manifest,
}

impl Upload {
    pub fn parse(source: &str) -> Result<Upload, String> {
        let raw: Raw = serde_json::from_str(source).map_err(|e| format!("format-3 upload: {e}"))?;
        let mut definitions = BTreeMap::new();
        for (key, json) in raw.definitions {
            let def = Definition::load(&json.to_string()).map_err(|e| format!("{key}: {e}"))?;
            definitions.insert(key, def);
        }
        Ok(Upload {
            path: raw.path,
            kind: raw.kind,
            root: raw.root,
            definitions,
            app: raw.app,
            tokens: raw.tokens,
            themes: raw.themes,
            rust_tokens: raw.rust_tokens,
            offered: raw.offered,
            theme: raw.theme,
            seat: raw.seat,
            library: raw.library,
            natives: raw.natives,
            crates: raw.crates,
            manifest: Rc::new(raw.manifest),
        })
    }

    /// Tell the interpreter what the project calls the crates this renderer
    /// links.
    fn name_crates(&self) {
        let names: Vec<(&str, &str)> = self.crates.iter().map(|(app, krate)| (app.as_str(), krate.as_str())).collect();
        live::rename_crates(&names);
    }

    /// The definition route `id` draws (the first route's when `None`, or
    /// the root when there is no app).
    pub fn screen(&self, route: Option<&str>) -> Result<String, String> {
        let Some(app) = &self.app else { return Ok(self.root.clone()) };
        if self.kind != "app" {
            return Ok(self.root.clone());
        }
        let r = match route {
            Some(id) => app.routes.iter().find(|r| r.id == id).ok_or_else(|| format!("unknown route `{id}`"))?,
            None => app.routes.first().ok_or("the app has no routes")?,
        };
        Ok(r.screen.clone())
    }

    /// Theme `name` resolved through its `extends` and `derive`, with the
    /// library tokens it lacks.
    pub fn resolve(&self, name: &str) -> Result<ResolvedTheme, String> {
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

    /// The revision that draws `screen` with `theme`.
    pub fn revision(&self, screen: &str, theme: Option<&ResolvedTheme>) -> Revision {
        let routes = self.app.as_ref().map(|a| a.routes.iter().map(|r| (r.id.clone(), r.path.clone())).collect()).unwrap_or_default();
        Revision { definitions: self.definitions.clone(), root: screen.to_owned(), theme: theme.cloned(), routes, natives: self.natives.clone() }
    }

    /// What a drawn frame was built for: a revision that changes it is
    /// drawn in a fresh frame.
    fn shape(&self) -> Json {
        json!({
            "kind": self.kind,
            "path": self.path,
            "seat": self.seat,
            "app": self.app.as_ref().map(|a| (&a.routes, a.navigator.clone())),
            // With no theme, nothing installs these again.
            "library": self.theme.is_none().then_some(&self.library),
        })
    }
}

/// A root prop's value from the harness: a model literal (`{"bool": true}`)
/// for `decl`, or `None` when it doesn't read as one of that type.
pub fn prop_value(decl: &v3::PropDecl, value: &Json) -> Option<V> {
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

/// The harness's props for `def`: each entry of `given` that names one of
/// its props and reads as its type. Others are dropped (a prop renamed
/// since the harness set it).
pub fn props(def: &Definition, given: &BTreeMap<String, Json>) -> BTreeMap<String, V> {
    def.props
        .iter()
        .filter_map(|decl| Some((decl.name.clone(), prop_value(decl, given.get(&decl.name)?)?)))
        .collect()
}

/// A run-time value as a model literal, for the page; `null` for unset.
pub fn literal(v: &V) -> Json {
    match v {
        V::Unset => Json::Null,
        V::Text(s) => json!({"text": s}),
        V::Number(n) => json!({"number": n}),
        V::Bool(b) => json!({"bool": b}),
        V::Choice(s) => json!({"choice": s}),
        V::Tone(s) => json!({"tone": s}),
        V::Icon(s) => json!({"icon": s}),
        V::Image(s) => json!({"image": s}),
        V::Token(s) => json!({"token": s}),
        V::Color(s) => json!({"color": s}),
        V::List(items) => json!({"list": items.iter().map(literal).collect::<Vec<_>>()}),
        V::Record(fields) => json!({"record": fields.iter().map(|(k, v)| (k.clone(), literal(v))).collect::<serde_json::Map<_, _>>()}),
    }
}

/// One rendered element as the page measured it, for [`visible`].
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Drawn {
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    /// It shows something of its own: text, an image or control, a fill,
    /// border or shadow.
    #[serde(default)]
    pub content: bool,
    /// Not rendered (`display: none`, `visibility: hidden`, fully
    /// transparent), with everything in it.
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub children: Vec<Drawn>,
}

/// Whether `drawn` or anything in it can be seen (S-6): something of its own
/// with an area.
pub fn visible(drawn: &Drawn) -> bool {
    !drawn.hidden && ((drawn.content && drawn.width > 0.0 && drawn.height > 0.0) || drawn.children.iter().any(visible))
}

/// What the page asks a frame for at load: the upload, the route, and the
/// mode, theme, props and events it starts with.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Request {
    pub source: String,
    pub route: Option<String>,
    pub mode: Option<String>,
    pub theme: Option<String>,
    #[serde(default)]
    pub props: BTreeMap<String, Json>,
    #[serde(default)]
    pub events: BTreeMap<String, bool>,
    /// Native nodes to draw as the native node box, by path, each with the
    /// error it stopped an earlier drawing with.
    #[serde(default)]
    pub boxed: BTreeMap<String, String>,
}

/// What a drawn frame tells the page about itself (`design_ready`'s
/// metadata): its title, the protocol it speaks
/// ([`design_model::stock::PROTOCOL`]), and the native nodes it can draw, by
/// the paths this renderer's crates give them.
pub fn ready(title: &str) -> Json {
    json!({"title": title, "notes": [], "format": v3::FORMAT_3, "protocol": design_model::stock::PROTOCOL, "natives": live::native_nodes()})
}

/// The mode `choice` names in `theme`: `system`, `light` or `dark` (the
/// mode serving that scheme), or a mode by name.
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

/// One drawn format-3 frame: what the page's controls and revisions
/// change.
pub struct Frame {
    upload: RefCell<Upload>,
    /// The definition drawn now (the route's screen, or the root), and the
    /// screens visited before it, for `back`.
    history: RefCell<Vec<String>>,
    revision: Signal<Revision>,
    props: Signal<BTreeMap<String, V>>,
    /// The harness's props as the page gave them, re-read against each
    /// revision's declarations.
    given: RefCell<BTreeMap<String, Json>>,
    boxed: BTreeMap<String, String>,
    /// Which root events the page bound or unbound.
    events: Signal<BTreeMap<String, bool>>,
    theme: RefCell<Option<(String, ThemeHandle)>>,
    /// The mode chosen by the page, kept across theme switches.
    mode: RefCell<Option<String>>,
    on_emit: Rc<dyn Fn(Json)>,
    /// Hands a navigation to the page; `false` when no page takes it.
    ask_route: Rc<dyn Fn(&str) -> bool>,
}

impl Frame {
    /// Build the frame for `request`, installing its theme. Call inside the
    /// frame's world, before anything renders. `on_emit` hears each root
    /// `emit` as `{"event", "args"}` and each call that can't run as
    /// `{"call", "args"}`. `ask_route` is given each navigation (a route id,
    /// or `back`) and answers whether the page takes it.
    pub fn new(request: &Request, on_emit: Rc<dyn Fn(Json)>, ask_route: Rc<dyn Fn(&str) -> bool>) -> Result<Rc<Frame>, String> {
        let upload = Upload::parse(&request.source)?;
        upload.name_crates();
        let screen = upload.screen(request.route.as_deref())?;
        let name = request.theme.clone().filter(|t| upload.offered.contains(t)).or_else(|| upload.theme.clone());
        let mut installed = None;
        let mut resolved = None;
        if let Some(name) = name {
            let r = upload.resolve(&name)?;
            let live_theme = LiveTheme::new(&r, &upload.manifest)?;
            let choice = request.mode.as_deref().map(|m| mode_choice(&live_theme, m)).transpose()?;
            let handle = theme::install(live_theme);
            if let Some(choice) = choice {
                handle.select(choice)?;
            }
            installed = Some((name, handle));
            resolved = Some(r);
        } else if let Some(r) = upload.bare() {
            // Never changed in place: `shape` has these tokens.
            let _ = theme::install(LiveTheme::new(&r, &upload.manifest)?);
            resolved = Some(r);
        }
        let rev = upload.revision(&screen, resolved.as_ref());
        let found = live::problems(&rev, &upload.manifest, &Host::default());
        if !found.is_empty() {
            return Err(found.join("\n"));
        }
        let props = match upload.definitions.get(&screen) {
            Some(def) => self::props(def, &request.props),
            None => BTreeMap::new(),
        };
        Ok(Rc::new(Frame {
            upload: RefCell::new(upload),
            history: RefCell::new(vec![screen]),
            revision: signal(rev),
            props: signal(props),
            given: RefCell::new(request.props.clone()),
            boxed: request.boxed.clone(),
            events: signal(request.events.clone()),
            theme: RefCell::new(installed),
            mode: RefCell::new(request.mode.clone()),
            on_emit,
            ask_route,
        }))
    }

    /// The frame's drawing. `on_native` hears which native node's component
    /// is being built or mounted ([`Host::on_native`]). A `navigate` in an
    /// app's screen asks for that route (`back` for the one before); a slot function or a navigate
    /// outside an app is noted by the interpreter.
    pub fn view(self: &Rc<Self>, on_native: Rc<dyn Fn(Option<&str>)>) -> Element {
        let report = |key: &'static str| -> Rc<dyn Fn(&str, &[V])> {
            let emit = self.on_emit.clone();
            Rc::new(move |name: &str, args: &[V]| emit(json!({key: name, "args": args.iter().map(literal).collect::<Vec<_>>()})))
        };
        let host = Host {
            on_emit: Some(report("event")),
            on_call: Some(report("call")),
            events: Some(self.events.read_only()),
            boxed: self.boxed.clone(),
            on_native: Some(on_native),
            ..Host::default()
        };
        if self.upload.borrow().kind == "app" {
            let frame = Rc::downgrade(self);
            let go: Rc<dyn Fn(&str)> = Rc::new(move |id: &str| {
                if let Some(frame) = frame.upgrade() {
                    frame.navigate(id);
                }
            });
            runtime_core::provide(go);
        }
        let revision = self.revision.read_only();
        let props = self.props.read_only();
        let manifest = self.upload.borrow().manifest.clone();
        let drawing = ui! { DefinitionView(revision = revision, manifest = manifest, props = props, host = host) };
        match self.seat() {
            Some(padding) => ui! { view(style = seat_style(padding), test_id = "design-seat") { drawing } },
            None => drawing,
        }
    }

    /// The padding this frame draws its component in: only a component sits
    /// in a seat; screens and apps are edge to edge.
    pub fn seat(&self) -> Option<f32> {
        let upload = self.upload.borrow();
        upload.seat.filter(|_| upload.kind == "component")
    }

    /// A navigation in this frame: the page's to make, else this frame's,
    /// which then keeps the screens visited for `back`.
    fn navigate(&self, id: &str) {
        if (self.ask_route)(id) {
            return;
        }
        let screen = {
            let mut history = self.history.borrow_mut();
            if id == "back" {
                if history.len() > 1 {
                    history.pop();
                }
            } else if let Ok(screen) = self.upload.borrow().screen(Some(id)) {
                if history.last() != Some(&screen) {
                    history.push(screen);
                }
            }
            history.last().cloned().expect("a frame always draws a screen")
        };
        self.show(screen);
    }

    /// Draw `screen`.
    fn show(&self, screen: String) {
        let mut rev = self.revision.peek();
        if rev.root != screen {
            rev.root = screen;
            self.revision.set(rev);
        }
    }

    /// The theme drawn now and the mode showing, for the page's title.
    pub fn showing(&self) -> Option<(String, &'static str)> {
        self.theme.borrow().as_ref().map(|(name, h)| (name.clone(), h.mode()))
    }

    /// The name of the definition drawn now.
    pub fn name(&self) -> String {
        let root = self.revision.peek().root;
        self.upload.borrow().definitions.get(&root).map(|d| d.name.clone()).unwrap_or(root)
    }

    /// The node ids of the definition drawn now: what `inspect` looks up.
    pub fn node_ids(&self) -> Vec<String> {
        let root = self.revision.peek().root;
        self.upload.borrow().definitions.get(&root).map(|d| d.nodes().iter().map(|n| n.id.clone()).collect()).unwrap_or_default()
    }

    /// The page colour behind the drawing now ([`PAPER_TOKEN`]), `None`
    /// without a theme or in a token set that has none. Call inside the
    /// frame's world.
    pub fn paper(&self) -> Option<String> {
        self.theme.borrow().as_ref()?;
        match runtime_core::token_value(PAPER_TOKEN)? {
            TokenValue::Color(Color(c)) => Some(c.to_string()),
            _ => None,
        }
    }

    /// A control from the page: `{"mode"}`, `{"theme"}`, `{"props"}`,
    /// `{"events"}` and/or `{"route"}`.
    /// Answers `{}` or `{"error"}`. Nothing rebuilds: modes and themes
    /// write tokens, props write the root's prop signal.
    pub fn control(&self, message: &Json) -> Json {
        match self.apply(message) {
            Ok(()) => json!({}),
            Err(error) => json!({"error": error}),
        }
    }

    fn apply(&self, message: &Json) -> Result<(), String> {
        if let Some(name) = message.get("theme").and_then(Json::as_str) {
            self.set_theme(name)?;
        }
        if let Some(mode) = message.get("mode").and_then(Json::as_str) {
            let theme = self.theme.borrow();
            let (name, handle) = theme.as_ref().ok_or("this design has no theme, so it has no modes")?;
            let live_theme = LiveTheme::new(&self.upload.borrow().resolve(name)?, &self.upload.borrow().manifest)?;
            handle.select(mode_choice(&live_theme, mode)?)?;
            *self.mode.borrow_mut() = Some(mode.to_owned());
        }
        if let Some(given) = message.get("props") {
            let given: BTreeMap<String, Json> = serde_json::from_value(given.clone()).map_err(|e| format!("props: {e}"))?;
            *self.given.borrow_mut() = given;
            self.reprop();
        }
        if let Some(events) = message.get("events") {
            let events: BTreeMap<String, bool> = serde_json::from_value(events.clone()).map_err(|e| format!("events: {e}"))?;
            if self.events.peek() != events {
                self.events.set(events);
            }
        }
        if let Some(id) = message.get("route").and_then(Json::as_str) {
            let screen = self.upload.borrow().screen(Some(id))?;
            self.show(screen);
        }
        Ok(())
    }

    fn set_theme(&self, name: &str) -> Result<(), String> {
        let upload = self.upload.borrow();
        if !upload.offered.iter().any(|t| t == name) {
            return Err(format!("no theme `{name}` in this design"));
        }
        let resolved = upload.resolve(name)?;
        let live_theme = LiveTheme::new(&resolved, &upload.manifest)?;
        let mut theme = self.theme.borrow_mut();
        let (current, handle) = theme.as_mut().ok_or("this design has no theme")?;
        handle.set_theme(live_theme)?;
        *current = name.to_owned();
        drop(theme);
        drop(upload);
        let mut rev = self.revision.peek();
        rev.theme = Some(resolved);
        self.revision.set(rev);
        Ok(())
    }

    /// Re-read the harness's props against the drawn definition.
    fn reprop(&self) {
        let root = self.revision.peek().root;
        let next = match self.upload.borrow().definitions.get(&root) {
            Some(def) => props(def, &self.given.borrow()),
            None => BTreeMap::new(),
        };
        if self.props.peek() != next {
            self.props.set(next);
        }
    }

    /// Put a new revision of the upload in place. Answers `{"notes"}` when
    /// it is drawn, `{"error"}` when it fails its check (the frame keeps
    /// the last good drawing) and `{"reload": true}` when the frame was
    /// built for another file or other routes.
    pub fn revise(&self, source: &str) -> Json {
        let next = match Upload::parse(source) {
            Ok(u) => u,
            Err(error) => return json!({"error": error}),
        };
        if next.shape() != self.upload.borrow().shape() {
            return json!({"reload": true});
        }
        next.name_crates();
        let theme_name = self.theme.borrow().as_ref().map(|(n, _)| n.clone());
        // The theme drawn now, else (it went away) the upload's start.
        let theme_name = theme_name.filter(|n| next.offered.contains(n)).or_else(|| next.theme.clone());
        let (resolved, live_theme) = match &theme_name {
            Some(name) => match next.resolve(name).and_then(|r| LiveTheme::new(&r, &next.manifest).map(|l| (r, l))) {
                Ok((r, l)) => (Some(r), Some(l)),
                Err(error) => return json!({"error": error}),
            },
            None => (next.bare(), None),
        };
        // A route the app no longer draws falls back to its first.
        let current = self.revision.peek().root;
        let screen = if next.definitions.contains_key(&current) { current } else { next.root.clone() };
        let rev = next.revision(&screen, resolved.as_ref());
        let found = live::problems(&rev, &next.manifest, &Host::default());
        if !found.is_empty() {
            return json!({"error": found.join("\n")});
        }
        match (live_theme, &mut *self.theme.borrow_mut()) {
            (Some(l), Some((name, handle))) => {
                // Keep the page's mode when the theme still has it.
                let keep = self.mode.borrow().clone().and_then(|m| mode_choice(&l, &m).ok());
                if let Err(error) = handle.set_theme(l) {
                    return json!({"error": error});
                }
                if let Some(choice) = keep {
                    let _ = handle.select(choice);
                }
                *name = theme_name.clone().expect("a live theme has a name");
            }
            (None, None) => {}
            // A theme added or removed: the frame installed none, or the
            // one it has is gone.
            _ => return json!({"reload": true}),
        }
        *self.upload.borrow_mut() = next;
        {
            let mut history = self.history.borrow_mut();
            history.retain(|s| rev.definitions.contains_key(s));
            if history.last() != Some(&screen) {
                history.push(screen.clone());
            }
        }
        self.revision.set(rev);
        self.reprop();
        json!({"notes": []})
    }
}

/// The seat's padding. Its background is the page's paper.
fn seat_style(padding: f32) -> Rc<StyleSheet> {
    let side = Some(Tokenized::Literal(Length::Px(padding)));
    Rc::new(StyleSheet::r#static(StyleRules {
        padding_top: side.clone(),
        padding_right: side.clone(),
        padding_bottom: side.clone(),
        padding_left: side,
        flex_direction: Some(FlexDirection::Column),
        ..Default::default()
    }))
}

#[cfg(test)]
mod tests;
