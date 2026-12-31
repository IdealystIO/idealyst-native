// Link the kit crates: rustc links only a dependency something names, and an
// unlinked crate's previews are missing from the wasm, so its components
// draw as placeholders (`package.sh` fails on that).
use idea_ui as _;
use idea_ui_layout as _;
use idea_ui_nav as _;
use runtime_core::{Element, ui};
use runtime_vocabulary::robot::{Query, Robot};
use serde_json::json;
use std::rc::Rc;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace=parent)]
    fn design_input() -> String;
    #[wasm_bindgen(js_namespace=parent)]
    fn design_ready(child: &JsValue, metadata: String, inspect: JsValue, revise: JsValue);
    /// The page's 5-argument form: a drawn frame also hands over its
    /// `control` (mode, theme, props).
    #[wasm_bindgen(js_namespace=parent, js_name=design_ready)]
    fn design_ready_v3(child: &JsValue, metadata: String, inspect: JsValue, revise: JsValue, control: JsValue);
    /// A frame's root `emit`, `{"event","args"}`. Caught: a page
    /// that doesn't listen (the drop page) leaves it undefined.
    #[wasm_bindgen(catch, js_namespace=parent)]
    fn design_event(child: &JsValue, event: String) -> Result<(), JsValue>;
    /// After a frame draws: `{"visible": bool}`, whether there is
    /// anything to see. Caught, as [`design_event`].
    #[wasm_bindgen(catch, js_namespace=parent)]
    fn design_drawn(child: &JsValue, drawn: String) -> Result<(), JsValue>;
    /// The next six are `frame.js` (design-mcp's `page/`), which the
    /// renderer's page loads. Page code goes there, never through `Function`: the
    /// page's policy allows no eval.
    fn design_frame_measure() -> String;
    fn design_frame_after_draw(report: &JsValue);
    fn design_frame_paper(colour: &str);
    /// Hand a navigation to the page; `false` when no page takes it.
    fn design_frame_ask_route(id: &str) -> bool;
    /// The native node whose component is being built, or none. A page
    /// older than the function leaves it undefined.
    #[wasm_bindgen(catch)]
    fn design_frame_native(path: Option<&str>) -> Result<(), JsValue>;
    #[wasm_bindgen(catch)]
    fn design_frame_panicked(message: &str) -> Result<(), JsValue>;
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

/// Tell the page whether the frame has anything to see (S-6), once it has
/// drawn.
fn report_drawn() {
    thread_local! {
        static REPORT: std::cell::OnceCell<JsValue> = const { std::cell::OnceCell::new() };
    }
    let report = REPORT.with(|r| {
        r.get_or_init(|| {
            Closure::<dyn Fn()>::new(|| {
                let Ok(drawn) = serde_json::from_str::<crate::v3::Drawn>(&design_frame_measure()) else { return };
                let visible = crate::v3::visible(&drawn);
                CHILD.with(|child| {
                    let _ = design_drawn(child, json!({"visible": visible}).to_string());
                })
            })
            .into_js_value()
        })
        .clone()
    });
    design_frame_after_draw(&report);
}

/// The `mode` in this frame's address, if any: the studio mounts one frame
/// per mode with **Both** and otherwise names the mode it shows.
fn address_mode() -> Option<String> {
    let search = CHILD.with(|w| w.unchecked_ref::<FrameWindow>().location().search());
    search.trim_start_matches('?').split('&').find_map(|pair| pair.strip_prefix("mode=")).filter(|m| !m.is_empty()).map(str::to_owned)
}

/// The renderer's app, for a project renderer: `install` installs the
/// project's own theme, which its hand-written components may read. A
/// design's theme goes over it.
pub fn app_with(install: fn()) -> Element {
    install();
    app()
}

/// Leave a panic's message where the page finds it when the trap that
/// follows reaches it.
fn tell_panics() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let text = payload.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| payload.downcast_ref::<String>().cloned());
        let _ = design_frame_panicked(&text.unwrap_or_else(|| info.to_string()));
        before(info);
    }));
}

/// The stock renderer's app.
pub fn app() -> Element {
    tell_panics();
    match load_v3(&design_input()) {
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

/// An upload's frame (`crate::v3`): the interpreter's drawing,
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
    let frame = crate::v3::Frame::new(&request, on_emit, Rc::new(design_frame_ask_route))?;
    let body = frame.view(Rc::new(|path| {
        let _ = design_frame_native(path);
    }));
    // The paper is the theme's page colour; a seat (S-8) with no theme is
    // left clear, and an unthemed screen keeps the page's own.
    if frame.showing().is_some() || frame.seat().is_some() {
        design_frame_paper(&crate::v3::paper_css());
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
    CHILD.with(|child| design_ready_v3(child, crate::v3::ready(&title).to_string(), inspect, revise, control));
    report_drawn();
    Ok(body)
}
