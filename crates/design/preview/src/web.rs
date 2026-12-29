use design_live::{DesignView, Palette};
use design_model::{
    Model, Value, Vocabulary,
    app::{App, Navigator},
    stock::{self, Base, Theme, Token},
};
use idea_ui::{ToastHost, dark_theme, install_idea_theme, light_theme};
use idea_ui_nav as _;
use runtime_core::{Element, component, provide, rx, signal, ui};
use runtime_shared::{Color, Length, TokenEntry, TokenValue};
use runtime_vocabulary::{
    previews::{self, IconChoice},
    robot::{Query, Robot, style_json},
};
use serde_json::json;
use std::{collections::BTreeMap, rc::Rc};
use wasm_bindgen::prelude::*;
include!(concat!(env!("OUT_DIR"), "/frame.rs"));

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace=parent)]
    fn design_input() -> String;
    #[wasm_bindgen(js_namespace=parent)]
    fn vocabulary_input() -> String;
    #[wasm_bindgen(js_namespace=parent)]
    fn design_ready(child: &JsValue, metadata: String, inspect: JsValue, revise: JsValue);
    /// The page's 5-argument form: a format-3 frame also hands over its
    /// `control` (mode, theme, props).
    #[wasm_bindgen(js_namespace=parent, js_name=design_ready)]
    fn design_ready_v3(child: &JsValue, metadata: String, inspect: JsValue, revise: JsValue, control: JsValue);
    /// A format-3 frame's root `emit`, `{"event","args"}`. Caught: a page
    /// that doesn't listen (the drop page) leaves it undefined.
    #[wasm_bindgen(catch, js_namespace=parent)]
    fn design_event(child: &JsValue, event: String) -> Result<(), JsValue>;
    /// After a format-3 frame draws: `{"visible": bool}`, whether there is
    /// anything to see. Caught, as [`design_event`].
    #[wasm_bindgen(catch, js_namespace=parent)]
    fn design_drawn(child: &JsValue, drawn: String) -> Result<(), JsValue>;
    /// `new Function(argument, body)`, in this frame.
    #[wasm_bindgen(js_name=Function)]
    type Script;
    #[wasm_bindgen(constructor, js_class="Function")]
    fn new(argument: &str, body: &str) -> Script;
    #[wasm_bindgen(method)]
    fn call(this: &Script, this_arg: &JsValue, argument: &JsValue) -> JsValue;
    #[wasm_bindgen(thread_local_v2,js_name=window)]
    static CHILD: JsValue;
    /// This frame's window and its address, read for the `mode` the page
    /// put in it (`render.html?mode=dark`).
    type FrameWindow;
    #[wasm_bindgen(method, getter)]
    fn location(this: &FrameWindow) -> FrameLocation;
    type FrameLocation;
    #[wasm_bindgen(method, getter)]
    fn search(this: &FrameLocation) -> String;
}

/// Calls its argument once the page has drawn, and again whenever an image
/// or other resource finishes loading (its size is then known).
const AFTER_DRAW: &str = "const run = () => requestAnimationFrame(() => requestAnimationFrame(report)); \
    if (!report.listening) { report.listening = true; document.addEventListener('load', run, true) } run()";

/// The body measured as [`crate::v3::Drawn`] trees, as JSON. The body and
/// root element's own paint is the page's background, not the design's.
const MEASURE: &str = r#"
const clear = c => c === 'transparent' || c === 'rgba(0, 0, 0, 0)'
const media = ['IMG','SVG','VIDEO','CANVAS','INPUT','TEXTAREA','SELECT','IFRAME']
const walk = el => {
  const style = getComputedStyle(el)
  if (style.display === 'none' || style.visibility === 'hidden' || parseFloat(style.opacity) === 0) return {hidden: true}
  const box = el.getBoundingClientRect()
  const text = [...el.childNodes].some(n => n.nodeType === 3 && n.textContent.trim())
  const painted = el !== document.body && (!clear(style.backgroundColor) || style.backgroundImage !== 'none' || style.boxShadow !== 'none' ||
    ['Top','Right','Bottom','Left'].some(k => parseFloat(style['border' + k + 'Width']) > 0 && !clear(style['border' + k + 'Color'])))
  return {width: box.width, height: box.height, content: text || media.includes(el.tagName.toUpperCase()) || painted,
    children: [...el.children].map(walk)}
}
return JSON.stringify(walk(document.body))
"#;

/// Tell the page whether the frame has anything to see (S-6), once it has
/// drawn.
fn report_drawn() {
    thread_local! {
        static REPORT: std::cell::OnceCell<JsValue> = const { std::cell::OnceCell::new() };
    }
    let report = REPORT.with(|r| {
        r.get_or_init(|| {
            Closure::<dyn Fn()>::new(|| {
                let json = Script::new("", MEASURE).call(&JsValue::NULL, &JsValue::NULL);
                let Some(drawn) = json.as_string().and_then(|j| serde_json::from_str::<crate::v3::Drawn>(&j).ok()) else { return };
                let visible = crate::v3::visible(&drawn);
                CHILD.with(|child| {
                    let _ = design_drawn(child, json!({"visible": visible}).to_string());
                })
            })
            .into_js_value()
        })
        .clone()
    });
    Script::new("report", AFTER_DRAW).call(&JsValue::NULL, &report);
}

/// The `mode` in this frame's address, if any: the studio mounts one frame
/// per mode with **Both** and otherwise names the mode it shows.
fn address_mode() -> Option<String> {
    let search = CHILD.with(|w| w.unchecked_ref::<FrameWindow>().location().search());
    search.trim_start_matches('?').split('&').find_map(|pair| pair.strip_prefix("mode=")).filter(|m| !m.is_empty()).map(str::to_owned)
}

#[derive(serde::Deserialize)]
struct Request {
    source: String,
    route: Option<String>,
    #[serde(default)]
    state: BTreeMap<String, Value>,
    #[serde(default)]
    try_legacy: bool,
    #[serde(default)]
    perturb: bool,
}

pub fn app() -> Element {
    match load() {
        Ok(tree) => tree,
        Err(error) => {
            CHILD.with(|child| {
                design_ready(
                    child,
                    json!({"error":error}).to_string(),
                    JsValue::NULL,
                    JsValue::NULL,
                )
            });
            ui! { text { error } }
        }
    }
}

fn install(theme: &Theme, v: &Vocabulary, perturb: bool) -> Result<(), String> {
    install_idea_theme(match theme.base {
        Base::Light => light_theme(),
        Base::Dark => dark_theme(),
    });
    let names = runtime_core::token_names();
    let mut entries = Vec::new();
    for (path, token) in &theme.tokens {
        let key = &v.token(path).unwrap().name;
        let name = names
            .iter()
            .copied()
            .find(|n| *n == key)
            .ok_or_else(|| format!("unregistered theme token {path}"))?;
        let value = match token {
            Token::Color(s) => TokenValue::Color(Color(s.clone())),
            Token::Px(px) => TokenValue::Length(Length::Px(*px)),
            Token::Number(n) => TokenValue::Number(*n),
        };
        entries.push(TokenEntry { name, value });
    }
    runtime_core::update_tokens(&entries);
    if perturb {
        let entries = names
            .into_iter()
            .filter_map(|name| {
                let value = match runtime_core::token_value(name)? {
                    TokenValue::Color(Color(c)) => TokenValue::Color(Color(
                        if c == "#fa3157" { "#0045bd" } else { "#fa3157" }.into(),
                    )),
                    TokenValue::Length(Length::Px(n)) => {
                        TokenValue::Length(Length::Px(n * 1.5 + 3.))
                    }
                    TokenValue::Number(n) => TokenValue::Number(n * 1.25 + 0.1),
                    value => value,
                };
                Some(TokenEntry { name, value })
            })
            .collect::<Vec<_>>();
        runtime_core::update_tokens(&entries);
    }
    Ok(())
}

fn palette() -> Result<Palette, String> {
    let v = Vocabulary::parse(&vocabulary_input())?;
    if v.crates.get("idea_ui").map(String::as_str) != Some(stock::KIT) {
        return Err("kit and vocabulary differ".into());
    }
    for c in &v.components {
        if previews::preview_fn(&c.module_path, &c.name).is_none() {
            return Err(format!("missing web preview for {}", c.path));
        }
    }
    let icons = icons_lucide::ALL
        .iter()
        .map(|i| (i.name, i.data))
        .collect::<BTreeMap<_, _>>();
    let mut choices = Vec::new();
    for i in &v.icons {
        let icon = i
            .path
            .strip_prefix("icons-lucide::")
            .and_then(|key| icons.get(key))
            .ok_or_else(|| format!("missing web icon {}", i.path))?;
        // A renderer frame owns one immutable release registry for its lifetime.
        choices.push(IconChoice {
            name: Box::leak(i.choice.clone().into_boxed_str()),
            code: Box::leak(i.ident.clone().into_boxed_str()),
            icon: *icon,
        });
    }
    previews::set_icon_choices(choices);
    Ok(Palette::stock(v))
}

fn load() -> Result<Element, String> {
    let input = design_input();
    if crate::v3::is_format3(&serde_json::from_str::<serde_json::Value>(&input).ok().and_then(|r| r["source"].as_str().map(str::to_owned)).unwrap_or_default()) {
        return load_v3(&input);
    }
    let request: Request = serde_json::from_str(&input).map_err(|e| e.to_string())?;
    let palette = palette()?;
    let v = palette.vocabulary();
    let (app, models) = stock::open(&request.source)?;
    let mut active = 0;
    let theme = if let Some(a) = &app {
        let r = a.route(request.route.as_deref())?;
        active = a.routes.iter().position(|dest| dest.id == r.id).unwrap();
        stock::app_theme(a, &models, v, request.try_legacy)?
    } else {
        models[0].theme.clone().unwrap_or_default()
    };
    let empty = BTreeMap::new();
    let mut screens = Vec::new();
    let mut notes = Vec::new();
    let mut ids = Vec::new();
    for (i, m) in models.iter().enumerate() {
        let checked = stock::check(
            m,
            v,
            request.try_legacy,
            if i == active { &request.state } else { &empty },
        )
        .map_err(|e| format!("{}: {e}", m.name))?;
        notes.extend(
            checked
                .notes
                .into_iter()
                .map(|line| format!("{} · {line}", m.name)),
        );
        if i == active {
            ids = checked
                .model
                .tree
                .walk()
                .iter()
                .map(|n| (n.id.clone(), n.c.clone().unwrap_or_default(), !checked.placeholders.contains(&n.id)))
                .collect();
        }
        screens.push(checked.model);
    }
    install(&theme, v, request.perturb)?;
    let title = format!(
        "Stock kit {} · {:?} · {} brand overrides · {}",
        stock::KIT,
        theme.base,
        theme.tokens.len(),
        screens[active].name
    );
    let inspect = Closure::once_into_js(move || {
        let robot = Robot::new();
        let mut nodes = Vec::new();
        let mut styles = BTreeMap::new();
        for (id, component, drawn) in &ids {
            if let Some(el) = robot.find(Query::test_id(id)) {
                nodes.push(format!(
                    "{id} · {component}{}",
                    el.label.as_ref().map_or_else(String::new, |s| format!(" · {s}"))
                ));
                if *drawn {
                    if let Ok(Some((source, s))) = robot.style(&el) {
                        styles.insert(id, style_json(source, &s));
                    }
                }
            }
        }
        json!({"nodes":nodes,"styles":styles}).to_string()
    });
    let screens: Vec<Signal<Model>> = screens.into_iter().map(signal).collect();
    let live = Live {
        app: app.clone(),
        theme,
        active,
        state: request.state.clone(),
        try_legacy: request.try_legacy,
        palette: palette.clone(),
        screens: screens.clone(),
    };
    let revise = Closure::<dyn Fn(String) -> String>::new(move |source: String| {
        live.revise(&source).to_string()
    })
    .into_js_value();
    CHILD.with(|child| {
        design_ready(
            child,
            json!({"title":title,"notes":notes}).to_string(),
            inspect,
            revise,
        )
    });
    let state = request.state;
    let body = if let Some(app) = app {
        ui! { Routes(app=app, screens=screens, initial=active, palette=palette, state=state) }
    } else {
        ui! { DesignView(model=screens[0].read_only(),palette=palette,state=state) }
    };
    Ok(ui! { {body} ToastHost() })
}

/// What a drawn frame needs to take a new revision of its upload in place
/// (the live preview's `revise`, called by the page with each pushed
/// source).
struct Live {
    app: Option<App>,
    theme: Theme,
    active: usize,
    state: BTreeMap<String, Value>,
    try_legacy: bool,
    palette: Palette,
    screens: Vec<Signal<Model>>,
}

impl Live {
    /// Put `source` in place. Answers `{"notes"}` once each screen's signal
    /// holds its checked revision (DesignView patches by node id and keeps
    /// state the model still declares), `{"error"}` when the revision fails
    /// its check (the frame keeps drawing the last good one), or
    /// `{"reload":true}` when the app's routes, navigator or theme changed:
    /// the frame was built for those, so the page draws a fresh one.
    fn revise(&self, source: &str) -> serde_json::Value {
        let (app, models) = match stock::open(source) {
            Ok(opened) => opened,
            Err(error) => return json!({"error":error}),
        };
        let shape = |a: &Option<App>| a.as_ref().map(|a| serde_json::to_value(a).ok());
        if shape(&app) != shape(&self.app) || models.len() != self.screens.len() {
            return json!({"reload":true});
        }
        let v = self.palette.vocabulary();
        let theme = match &app {
            Some(a) => match stock::app_theme(a, &models, v, self.try_legacy) {
                Ok(theme) => theme,
                Err(error) => return json!({"error":error}),
            },
            None => models[0].theme.clone().unwrap_or_default(),
        };
        if theme != self.theme {
            return json!({"reload":true});
        }
        let empty = BTreeMap::new();
        let mut checked = Vec::new();
        let mut notes = Vec::new();
        for (i, m) in models.iter().enumerate() {
            let forced = if i == self.active { &self.state } else { &empty };
            match stock::check(m, v, self.try_legacy, forced) {
                Ok(c) => {
                    notes.extend(c.notes.into_iter().map(|line| format!("{} · {line}", m.name)));
                    checked.push(c.model);
                }
                Err(e) => return json!({"error":format!("{}: {e}", m.name)}),
            }
        }
        for (screen, model) in self.screens.iter().zip(checked) {
            screen.set(model);
        }
        // The page's call is a callback the backend never sees: ask it to
        // commit the writes, as an event handler's return would.
        runtime_shared::host::request_flush();
        json!({"notes":notes})
    }
}

// Keep uploaded paths out of the browser's history and URL. The frame
// handles the kit's responsive sidebar and tabs, with local Back history.
#[component]
fn Routes(
    #[prop(required, static)] app: App,
    #[prop(static)] screens: Vec<Signal<Model>>,
    #[prop(static)] initial: usize,
    #[prop(required, static)] palette: Palette,
    #[prop(static)] state: BTreeMap<String, Value>,
) -> Element {
    let tabs = signal(
        app.routes
            .iter()
            .map(|r| Tab::new(r.id.clone(), r.label.clone()))
            .collect::<Vec<_>>(),
    );
    let history = signal(vec![initial]);
    let index = runtime_core::memo(move || *history.get().last().unwrap());
    let routes = app.routes;
    let go: Rc<dyn Fn(&str)> = Rc::new(move |id| {
        history.update(|previous| {
            let mut next = previous.clone();
            if id == "back" {
                if next.len() > 1 {
                    next.pop();
                }
            } else if let Some(i) = routes.iter().position(|r| r.id == id) {
                if next.last() != Some(&i) {
                    next.push(i)
                }
            }
            next
        });
    });
    provide(go.clone());
    let current = rx!(tabs.get()[index.get()].id.clone());
    let swap = app.navigator == Navigator::Swap;
    ui! {
        RouteFrame(tabs=tabs,active=current,navigate=go,swap=swap,sidebar_title=app.sidebar_title){
            match index.get() {
                i => {
                    DesignView(model=screens[*i].read_only(),palette=palette.clone(),state=if *i==initial {state.clone()} else {BTreeMap::new()})
                }
            }
        }
    }
}

/// A format-3 upload's frame (`crate::v3`): the interpreter's drawing,
/// with `revise` and `control` handed to the page and each root `emit`
/// reported to it.
fn load_v3(input: &str) -> Result<Element, String> {
    let mut request: crate::v3::Request = serde_json::from_str(input).map_err(|e| e.to_string())?;
    if let Some(mode) = address_mode() {
        request.mode = Some(mode);
    }
    let on_emit: Rc<dyn Fn(serde_json::Value)> = Rc::new(|event| {
        CHILD.with(|child| {
            let _ = design_event(child, event.to_string());
        })
    });
    let frame = crate::v3::Frame::new(&request, on_emit)?;
    let body = frame.view();
    if frame.seat().is_some() {
        // The seat is on the theme's background.
        Script::new("", "document.body.style.background = 'var(--color-background, transparent)'").call(&JsValue::NULL, &JsValue::NULL);
    }
    let name = frame.name();
    let title = match frame.showing() {
        Some((theme, mode)) => format!("Format 3 · theme {theme} · {mode} · {name}"),
        None => format!("Format 3 · no theme · {name}"),
    };
    let ids = frame.clone();
    let inspect = Closure::once_into_js(move || {
        let robot = Robot::new();
        let nodes: Vec<String> = ids
            .node_ids()
            .into_iter()
            .filter_map(|id| {
                let el = robot.find(Query::test_id(&id))?;
                Some(format!("{id}{}", el.label.as_ref().map_or_else(String::new, |s| format!(" · {s}"))))
            })
            .collect();
        json!({"nodes": nodes, "styles": {}}).to_string()
    });
    let revising = frame.clone();
    let revise = Closure::<dyn Fn(String) -> String>::new(move |source: String| {
        let answer = revising.revise(&source).to_string();
        runtime_shared::host::request_flush();
        report_drawn();
        answer
    })
    .into_js_value();
    let controlled = frame.clone();
    let control = Closure::<dyn Fn(String) -> String>::new(move |message: String| {
        let answer = match serde_json::from_str(&message) {
            Ok(m) => controlled.control(&m),
            Err(e) => json!({"error": e.to_string()}),
        };
        // A call from the page the backend never sees: commit its writes.
        runtime_shared::host::request_flush();
        report_drawn();
        answer.to_string()
    })
    .into_js_value();
    CHILD.with(|child| design_ready_v3(child, json!({"title": title, "notes": [], "format": 3}).to_string(), inspect, revise, control));
    report_drawn();
    Ok(body)
}
