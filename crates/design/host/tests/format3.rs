//! The render op on format 3 (LumiTask #3910): `design_preview
//! --project-host` hands the host the same upload and frame controls the
//! stock renderer's format-3 path takes, and the host draws it with
//! design-live's interpreter over SSR. The showcase app (design-live's
//! fixtures) draws each route with its text, in the mode asked for, a
//! component opened alone takes its props from the harness, and a request
//! the host can't draw is refused with why. Format 2 keeps its own path
//! (`tests/settings.rs`).

use std::sync::OnceLock;

use design_host::render::RenderRequest;
use design_host::v3::{self, Showing};
use design_host::HostConfig;
use design_manifest::Manifest;
use serde_json::{json, Value as Json};

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

fn fixture(name: &str) -> Json {
    let path = format!("{}/../live/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// The upload design-mcp's `live::source3` builds for `path` in the
/// showcase project: `kind` and `root` as it picks them.
fn upload(path: &str, kind: &str, root: &str) -> String {
    json!({
        "format": 3,
        "path": path,
        "kind": kind,
        "root": root,
        "definitions": {
            "app::Badge": fixture("badge.component.json"),
            "app::Card": fixture("showcase/card.component.json"),
            "app::Tabs": fixture("showcase/tabs.component.json"),
            "design/home.screen.json": fixture("showcase/home.screen.json"),
            "design/about.screen.json": fixture("showcase/about.screen.json"),
        },
        "app": fixture("showcase/showcase.app.json"),
        "tokens": fixture("tokens.json"),
        "themes": [fixture("brand.theme.json")],
        "offered": ["brand"],
        "theme": "brand",
        "manifest": manifest(),
    })
    .to_string()
}

fn app_upload() -> String {
    upload("design/showcase.app.json", "app", "design/home.screen.json")
}

fn size(width: f32) -> RenderRequest {
    serde_json::from_value(json!({"width": width})).unwrap()
}

fn no_theme() {}

fn render(req: v3::Request, width: f32) -> design_host::Rendered {
    v3::render(&req, &size(width), no_theme).unwrap_or_else(|e| panic!("render failed: {e:?}"))
}

/// The light and dark values of `color-primary` in the brand theme.
const LIGHT_PRIMARY: &str = "--color-primary:#3355FF";
const DARK_PRIMARY: &str = "--color-primary:#7B93FF";

/// The head CSS before its first `@media` block: the tokens installed now.
fn active_css(r: &design_host::Rendered) -> &str {
    let css = &r.head_css;
    &css[..css.find("@media").unwrap_or(css.len())]
}

#[test]
fn project_host_render_draws_a_format3_app_route_with_its_text() {
    let r = render(v3::Request { source: app_upload(), ..Default::default() }, 390.);
    for t in ["Badges", "New", "Failed", "Draft", "Tabs", "Overview", "Usage", "About this library", "Showing usage notes"] {
        assert!(r.text.contains(t), "lacks {t:?}: {:?}", r.text);
    }
    assert!(r.notes.is_empty(), "the showcase draws whole: {:?}", r.notes);
    assert_eq!(r.showing, Some(Showing { theme: "brand".into(), mode: "light".into() }));
    // The design's theme reaches the page, with the dark mode as a palette.
    assert!(active_css(&r).contains(LIGHT_PRIMARY), "{}", r.head_css);
    assert!(r.document.contains("@media (prefers-color-scheme: dark)"));

    // The outline is the screen's nodes; literal text a node shows is
    // checked, a link's route and an accessibility label are not.
    let entry = |id: &str| r.outline.iter().find(|e| e.id == id).unwrap_or_else(|| panic!("no {id}: {:?}", r.outline));
    assert_eq!(entry("page").what, "view");
    assert_eq!(entry("page").depth, 0);
    assert_eq!((entry("b_new").what.as_str(), entry("b_new").texts.clone(), entry("b_new").shown), ("Badge", vec!["New".to_string()], Some(true)));
    assert!(entry("b_tag").texts.iter().all(|t| t != "Remove draft"), "remove_label is an a11y label: {:?}", entry("b_tag"));
    assert_eq!(entry("about_link").texts, Vec::<String>::new(), "a link's route isn't page text");
    assert_eq!(entry("note").texts, ["Showing", "notes"]);
    assert_eq!(entry("note").shown, Some(true));
    assert!(r.outline.iter().all(|e| e.shown != Some(false)), "{:?}", r.outline);
}

#[test]
fn project_host_render_draws_the_route_asked_for() {
    let r = render(v3::Request { source: app_upload(), route: Some("about".into()), ..Default::default() }, 1280.);
    assert!(r.text.contains("About the demo library"), "{:?}", r.text);
    assert!(!r.text.contains("Badges"), "{:?}", r.text);
    assert_eq!(r.outline[0].id, "about");
}

#[test]
fn project_host_render_draws_the_mode_asked_for() {
    let dark = render(v3::Request { source: app_upload(), mode: Some("dark".into()), ..Default::default() }, 390.);
    assert_eq!(dark.showing, Some(Showing { theme: "brand".into(), mode: "dark".into() }));
    assert!(active_css(&dark).contains(DARK_PRIMARY), "{}", dark.head_css);
    let system = render(v3::Request { source: app_upload(), mode: Some("system".into()), ..Default::default() }, 390.);
    assert_eq!(system.showing.map(|s| s.mode), Some("light".into()), "SSR's scheme is light");
    // An unknown theme name falls back to the upload's start, as the stock
    // frame does; an unknown mode is refused.
    let other = render(v3::Request { source: app_upload(), theme: Some("nope".into()), ..Default::default() }, 390.);
    assert_eq!(other.showing.map(|s| s.theme), Some("brand".into()));
    let e = v3::render(&v3::Request { source: app_upload(), mode: Some("sepia".into()), ..Default::default() }, &size(390.), no_theme).unwrap_err();
    assert!(e.message.contains("no mode `sepia`"), "{e:?}");
}

#[test]
fn project_host_render_sets_a_components_props_from_the_harness() {
    let source = upload("design/badge.component.json", "component", "app::Badge");
    let props = |v: Json| serde_json::from_value(v).unwrap();
    let r = render(v3::Request { source: source.clone(), props: props(json!({"label": {"text": "Shipped"}})), ..Default::default() }, 390.);
    assert!(r.text.contains("Shipped"), "{:?}", r.text);
    // A value of the wrong type, or for no prop, is dropped: the default
    // (empty) label draws.
    let r = render(
        v3::Request { source, props: props(json!({"label": {"bool": true}, "gone": {"text": "x"}})), ..Default::default() },
        390.,
    );
    assert!(!r.text.contains("true") && !r.text.contains('x'), "{:?}", r.text);
}

#[test]
fn project_host_render_refuses_what_it_cant_draw() {
    let refused = |req: v3::Request, needle: &str| {
        let e = v3::render(&req, &size(390.), no_theme).unwrap_err();
        assert!(e.message.contains(needle), "{needle}: {e:?}");
    };
    refused(v3::Request { source: app_upload(), route: Some("missing".into()), ..Default::default() }, "unknown route `missing`");
    refused(v3::Request { source: "{\"format\": 3}".into(), ..Default::default() }, "format-3 upload");
    // A definition that fails its check names the problem.
    let mut broken: Json = serde_json::from_str(&app_upload()).unwrap();
    broken["definitions"].as_object_mut().unwrap().remove("app::Tabs");
    refused(v3::Request { source: broken.to_string(), ..Default::default() }, "app::Tabs");
}

fn config() -> HostConfig {
    HostConfig { project: "demo", install_theme: no_theme, root: env!("CARGO_MANIFEST_DIR") }
}

fn handle(req: Json) -> Json {
    design_host::protocol::handle(&config(), &Default::default(), &req.to_string())
}

/// The stdio protocol: a `render` with a `source` takes the format-3 path,
/// with the frame controls beside it.
#[test]
fn project_host_render_op_takes_a_format3_source() {
    let ok = handle(json!({"id": 7, "op": "render", "source": app_upload(), "route": "about", "mode": "dark", "request": {"width": 390}}));
    assert_eq!(ok["id"], 7);
    assert!(ok["ok"]["text"].as_str().unwrap().contains("About the demo library"), "{ok}");
    assert_eq!(ok["ok"]["showing"], json!({"theme": "brand", "mode": "dark"}));

    let neither = handle(json!({"id": 9, "op": "render", "request": {"width": 390}}));
    assert!(neither["error"].as_str().unwrap().contains("missing field `source`"), "{neither}");
    let format2 = handle(json!({"id": 10, "op": "render", "source": "{\"format\": 2}", "request": {"width": 390}}));
    assert!(format2["error"].as_str().unwrap().contains("isn't a format-3 upload"), "{format2}");
}

/// T-31: design-host's still page draws the same box, and the render's
/// notes say why.
#[test]
fn regression_4364_an_unlinked_native_node_says_why() {
    let def = json!({"format": 3, "kind": "screen", "name": "Sales", "body": [{"id": "r", "c": "view", "children": [
        {"id": "chart", "c": "charts::SalesChart", "native": true},
        {"id": "beside", "c": "text", "props": {"content": {"text": "beside the chart"}}},
    ]}]});
    let source = json!({
        "format": 3, "path": "design/sales.screen.json", "kind": "screen", "root": "design/sales.screen.json",
        "definitions": {"design/sales.screen.json": def}, "natives": {"charts::SalesChart": []},
        "app": null, "tokens": null, "themes": [], "offered": [], "theme": null, "manifest": manifest(),
    });
    let r = render(v3::Request { source: source.to_string(), ..Default::default() }, 390.0);
    for want in ["charts::SalesChart", "This node is native and not in the native node catalog.", "beside the chart"] {
        assert!(r.text.contains(want), "{want}: {}", r.text);
    }
    assert!(r.notes.iter().any(|n| n.contains("charts::SalesChart")), "{:?}", r.notes);
}
