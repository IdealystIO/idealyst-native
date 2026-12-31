//! The native node box and catalog (spec 3868 WP-X12, T-31): a native node
//! the host can't build says so in its place, and [`native_nodes`] lists
//! what it can build.
//!
//! [`native_nodes`]: design_live::v3::native_nodes

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;

use design_live::v3::{self as live, BoxReason, Host, Interpreter, NativeBox, Revision};
use design_manifest::Manifest;
use design_model::v3::Definition;
use runtime_core::{component, ui, Element};
use serde_json::{json, Value as Json};

const SENTENCE: &str = "This node is native and not in the native node catalog.";

/// A hand-written component this binary links.
#[component]
pub fn LinkedChart() -> Element {
    ui! { text { "drawn by the chart itself" } }
}

thread_local! {
    /// What `on_native` was last told, and what [`FussyChart`]'s body saw.
    static TOLD: RefCell<Vec<Option<String>>> = const { RefCell::new(Vec::new()) };
    static SEEN: RefCell<Vec<Option<String>>> = const { RefCell::new(Vec::new()) };
}

/// One that needs what only the running app provides.
#[component]
pub fn FussyChart(#[prop(static)] fail: bool) -> Element {
    SEEN.with_borrow_mut(|s| s.push(TOLD.with_borrow(|t| t.last().cloned().flatten())));
    assert!(!fail, "no store in context");
    ui! { text { "drawn" } }
}

/// One that fails when its text is first read, as it is mounted.
#[component]
pub fn LateChart(#[prop(static)] fail: bool) -> Element {
    ui! {
        text { move || {
            assert!(!fail, "no rows");
            "drawn".to_string()
        } }
    }
}

/// One with room for others.
#[component]
pub fn ChartFrame(children: Vec<Element>) -> Element {
    ui! { view { children } }
}

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

fn linked_path() -> String {
    linked("LinkedChart")
}

fn linked(name: &str) -> String {
    let name = format!("::{name}");
    live::native_nodes().into_iter().find(|p| p.ends_with(&name)).expect("the test's component is in the catalog")
}

/// A screen placing `path` between two texts, with the node's `props`.
fn screen(path: &str, props: Json) -> Revision {
    let def = json!({"format": 3, "kind": "screen", "name": "Sales", "body": [{"id": "r", "c": "view", "children": [
        {"id": "above", "c": "text", "props": {"content": {"text": "above the chart"}}},
        {"id": "chart", "c": path, "native": true, "props": props},
        {"id": "below", "c": "text", "props": {"content": {"text": "below the chart"}}},
    ]}]});
    let mut rev = Revision::single("design/sales.screen.json", Definition::load(&def.to_string()).unwrap(), None);
    let names = props.as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
    rev.natives.insert(path.to_string(), names);
    rev
}

/// The still page (head CSS and body) and the interpreter's notes.
fn still(rev: Revision, host: Host) -> (String, String, Vec<String>) {
    let notes = Rc::new(RefCell::new(Vec::new()));
    let n = notes.clone();
    let page = backend_ssr::newcore::render_path("/", move || {
        let interp = Interpreter::still(rev, Rc::new(manifest().clone()), &host, n).unwrap_or_else(|p| panic!("{}", p.join("\n")));
        interp.root(&BTreeMap::new())
    });
    let notes = notes.borrow().clone();
    (page.head_css, page.html, notes)
}

/// T-31: the node used to draw `⟨path⟩` and give its reason only in a note
/// the studio never shows.
#[test]
fn regression_4364_an_unlinked_native_node_says_why() {
    let (css, html, notes) = still(screen("charts::SalesChart", json!({})), Host::default());
    let text = design_host::render::visible_text(&html);
    for want in ["above the chart", "charts::SalesChart", SENTENCE, "below the chart"] {
        assert!(text.contains(want), "{want}: {text:?}");
    }
    assert!(!html.contains('⟨'), "{html}");
    assert!(html.contains(&format!("aria-label=\"charts::SalesChart\n{SENTENCE}\"")), "its name is both lines: {html}");
    let all = format!("{css}{html}");
    for rule in ["dashed", "min-height:70px", "monospace"] {
        assert!(all.replace(": ", ":").contains(rule), "{rule}: {all}");
    }
    assert_eq!(notes.len(), 1, "--project-host prints why: {notes:?}");
    assert!(notes[0].contains("charts::SalesChart"), "{notes:?}");
}

#[test]
fn the_box_takes_the_nodes_own_size() {
    let (css, html, _) = still(screen("charts::SalesChart", json!({"width": {"number": 320}, "height": {"number": 180}})), Host::default());
    let all = format!("{css}{html}").replace(": ", ":");
    assert!(all.contains("width:320px") && all.contains("height:180px"), "{all}");
    assert!(!all.contains("min-height:70px"), "the node's height stands: {all}");
}

#[test]
fn a_host_replaces_the_boxs_sentence() {
    let seen: Rc<RefCell<Vec<NativeBox>>> = Rc::default();
    let s = seen.clone();
    let host = Host {
        native_box: Some(Rc::new(move |boxed: &NativeBox| {
            s.borrow_mut().push(boxed.clone());
            "Pas dans le catalogue.".to_string()
        })),
        ..Host::default()
    };
    let (_, html, _) = still(screen("charts::SalesChart", json!({})), host);
    let text = design_host::render::visible_text(&html);
    assert!(text.contains("Pas dans le catalogue.") && text.contains("charts::SalesChart") && !text.contains(SENTENCE), "{text:?}");
    assert_eq!(*seen.borrow(), [NativeBox { path: "charts::SalesChart".into(), why: BoxReason::NotInCatalog }]);
}

#[test]
fn a_boxed_path_draws_the_box_although_it_is_linked() {
    let path = linked_path();
    let (_, html, _) = still(screen(&path, json!({})), Host::default());
    assert!(design_host::render::visible_text(&html).contains("drawn by the chart itself"), "{html}");

    let host = Host { boxed: BTreeMap::from([(path.clone(), "no theme in context".to_string())]), ..Host::default() };
    let (_, html, notes) = still(screen(&path, json!({})), host);
    let text = design_host::render::visible_text(&html);
    assert!(text.contains(&path), "{text:?}");
    assert!(text.contains("This node is native and stopped with an error: no theme in context"), "{text:?}");
    assert!(!text.contains("drawn by the chart itself") && text.contains("below the chart"), "{text:?}");
    assert_eq!(notes.len(), 1, "{notes:?}");
}

/// A screen drawn with `chart` in a [`ChartFrame`], by a host that notes what
/// it is told.
fn draw_in_frame(chart: &str, fail: bool) -> (String, String, Vec<String>) {
    let frame = linked("ChartFrame");
    TOLD.take();
    SEEN.take();
    let nested = json!([{"id": "in", "c": chart, "native": true, "props": {"fail": {"bool": fail}}}]);
    let def = json!({"format": 3, "kind": "screen", "name": "Sales", "body": [{"id": "f", "c": frame, "native": true, "children": nested}]});
    let mut rev = Revision::single("design/sales.screen.json", Definition::load(&def.to_string()).unwrap(), None);
    rev.natives.insert(frame, Vec::new());
    rev.natives.insert(chart.to_string(), vec!["fail".into()]);
    let host = Host { on_native: Some(Rc::new(|path| TOLD.with_borrow_mut(|t| t.push(path.map(str::to_string))))), ..Host::default() };
    still(rev, host)
}

/// The path a host is told while a component's body runs is that component's,
/// inside another native node too, so a panic can be put down to it.
#[test]
fn a_host_is_told_which_native_node_is_being_built() {
    let chart = linked("FussyChart");
    let (_, html, _) = draw_in_frame(&chart, false);
    assert!(html.contains("drawn"), "{html}");
    assert_eq!(SEEN.take(), [Some(chart.clone())]);
    assert_eq!(TOLD.with_borrow(|t| t.last().cloned()), Some(None), "nothing is being built once the page is drawn");

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw_in_frame(&chart, true)));
    assert!(panicked.is_err());
    assert_eq!(TOLD.with_borrow(|t| t.last().cloned()), Some(Some(chart.clone())));
}

/// UC-8: only a component's body was told of, so one that failed as it was
/// mounted had no name, and the studio's frames went blank for good.
#[test]
fn regression_a_native_node_that_fails_as_it_mounts_is_named() {
    let chart = linked("LateChart");
    let (_, html, _) = draw_in_frame(&chart, false);
    assert!(html.contains("drawn"), "{html}");
    assert_eq!(TOLD.with_borrow(|t| t.last().cloned()), Some(None), "nothing is being mounted once the page is drawn");

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw_in_frame(&chart, true)));
    assert!(panicked.is_err());
    assert_eq!(TOLD.with_borrow(|t| t.last().cloned()), Some(Some(chart)));
}

#[test]
fn the_catalog_is_every_linked_preview() {
    let listed = live::native_nodes();
    let linked: Vec<_> = runtime_core::previews::preview_fns().collect();
    assert!(!linked.is_empty());
    assert_eq!(listed.len(), linked.len(), "{listed:?}");
    for p in linked {
        let krate = p.module_path.split("::").next().unwrap();
        let short = format!("{krate}::{}", p.name);
        let full = format!("{}::{}", p.module_path, p.name);
        assert!(listed.contains(&short) || listed.contains(&full), "{full}: {listed:?}");
    }
}
