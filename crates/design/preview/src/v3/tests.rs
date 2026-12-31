//! The renderer's format-3 frame, mounted on the recording scene host:
//! the studio's controls (mode, theme, harness props) change a drawn frame
//! in place, a root `emit` reaches the page as model literals, and a
//! revision is put in place, refused with its reason, or sent back for a
//! fresh frame. The definitions and theme are design-live's interpreter
//! fixtures.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;

use design_manifest::Manifest;
use design_mcp::format3::{Catalogued, Project};
use design_mcp::rust::{self, Start};
use design_model::vocab::Vocabulary;
use host_mock::Harness;
use runtime_scene::Realized;
use runtime_shared::{Color, TokenValue};
use runtime_vocabulary::robot::{Query, Robot};
use serde_json::{json, Value as Json};

use super::*;

// Linked for the previews they register, as the renderer's build has them.
use idea_ui as _;
use idea_ui_layout as _;

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

fn fixture(name: &str) -> Json {
    let path = format!("{}/../live/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"))).unwrap()
}

/// A second theme: the brand's tokens with another surface colour.
fn night() -> Json {
    let mut t = fixture("brand.theme.json");
    t["name"] = json!("night");
    t["modes"]["light"]["tokens"]["color-surface"] = json!({"color": "#EEEEEE"});
    t
}

/// The upload design-mcp builds for the Tabs component, with the brand
/// theme, and `night` too when `two_themes`.
fn tabs_upload(two_themes: bool) -> Json {
    let mut themes = vec![fixture("brand.theme.json")];
    if two_themes {
        themes.push(night());
    }
    let offered: Vec<Json> = themes.iter().map(|t| t["name"].clone()).collect();
    json!({
        "format": 3, "path": "design/tabs.component.json", "kind": "component", "root": "app::Tabs",
        "definitions": {"app::Tabs": fixture("showcase/tabs.component.json")},
        "app": null, "tokens": fixture("tokens.json"), "themes": themes, "offered": offered, "theme": "brand",
        "manifest": manifest(),
    })
}

fn showcase_upload() -> Json {
    json!({
        "format": 3, "path": "design/showcase.app.json", "kind": "app", "root": "design/home.screen.json",
        "definitions": {
            "app::Badge": fixture("badge.component.json"),
            "app::Card": fixture("showcase/card.component.json"),
            "app::Tabs": fixture("showcase/tabs.component.json"),
            "design/home.screen.json": fixture("showcase/home.screen.json"),
            "design/about.screen.json": fixture("showcase/about.screen.json"),
        },
        "app": fixture("showcase/showcase.app.json"), "tokens": fixture("tokens.json"),
        "themes": [fixture("brand.theme.json")], "offered": ["brand"], "theme": "brand",
        "manifest": manifest(),
    })
}

fn tabs_props() -> BTreeMap<String, Json> {
    let tab = |id: &str, label: &str| json!({"record": {"id": {"text": id}, "label": {"text": label}}});
    BTreeMap::from([
        ("tabs".to_string(), json!({"list": [tab("overview", "Overview"), tab("usage", "Usage")]})),
        ("active".to_string(), json!({"text": "overview"})),
    ])
}

struct Mounted {
    h: Harness,
    frame: Rc<Frame>,
    emitted: Rc<RefCell<Vec<Json>>>,
    /// What the page was told of native nodes, last last.
    native: Rc<RefCell<Vec<Option<String>>>>,
    _realized: Realized<host_mock::Node>,
}

fn mount(request: Request) -> Mounted {
    host_mock::pump::install_scheduler();
    Robot::new().reset();
    let h = Harness::new();
    let emitted: Rc<RefCell<Vec<Json>>> = Rc::default();
    let seen = emitted.clone();
    let native: Rc<RefCell<Vec<Option<String>>>> = Rc::default();
    let told = native.clone();
    let (frame, element) = h.world.enter(|| {
        // No page takes its navigations, as under `design_preview`.
        let frame = Frame::new(&request, Rc::new(move |e| seen.borrow_mut().push(e)), Rc::new(|_| false)).unwrap_or_else(|e| panic!("{e}"));
        let element = frame.view(Rc::new(move |path| told.borrow_mut().push(path.map(str::to_string))));
        (frame, element)
    });
    let realized = h.mount(element);
    h.flush();
    Mounted { h, frame, emitted, native, _realized: realized }
}

impl Mounted {
    fn shows(&self, text: &str) -> bool {
        self.h.ops().iter().any(|op| op.contains(text))
    }

    fn token(&self, name: &str) -> Option<TokenValue> {
        self.h.world.enter(|| runtime_core::token_value(name))
    }

    fn control(&self, message: Json) -> Json {
        let answer = self.h.world.enter(|| self.frame.control(&message));
        self.h.flush();
        answer
    }

    fn revise(&self, upload: &Json) -> Json {
        let answer = self.h.world.enter(|| self.frame.revise(&upload.to_string()));
        self.h.flush();
        answer
    }
}

fn color(hex: &str) -> Option<TokenValue> {
    Some(TokenValue::Color(Color(hex.into())))
}

fn request(upload: Json, props: BTreeMap<String, Json>) -> Request {
    Request { source: upload.to_string(), props, ..Request::default() }
}

#[test]
fn an_upload_reads_and_names_each_route_screen() {
    let u = Upload::parse(&showcase_upload().to_string()).unwrap();
    assert_eq!(u.screen(None).unwrap(), "design/home.screen.json");
    assert_eq!(u.screen(Some("about")).unwrap(), "design/about.screen.json");
    assert!(u.screen(Some("nowhere")).unwrap_err().contains("nowhere"));
    let tabs = Upload::parse(&tabs_upload(false).to_string()).unwrap();
    assert_eq!(tabs.screen(Some("ignored")).unwrap(), "app::Tabs", "a component draws itself, whatever the route");
    assert!(is_format3(&tabs_upload(false).to_string()));
    assert!(!is_format3(r#"{"format":2}"#));
}

#[test]
fn harness_values_are_read_against_the_prop_types() {
    let u = Upload::parse(&tabs_upload(false).to_string()).unwrap();
    let def = &u.definitions["app::Tabs"];
    let mut given = tabs_props();
    given.insert("active".into(), json!({"bool": true}));
    given.insert("renamed".into(), json!({"text": "gone"}));
    let read = props(def, &given);
    assert!(read.contains_key("tabs"));
    assert!(!read.contains_key("active"), "a bool for a text prop is dropped");
    assert!(!read.contains_key("renamed"), "a prop the definition doesn't declare is dropped");
    let choice = v3::PropDecl { name: "size".into(), ty: PropType::Choice(vec!["sm".into(), "md".into()]), ..decl() };
    assert_eq!(prop_value(&choice, &json!({"choice": "md"})), Some(V::Choice("md".into())));
    assert_eq!(prop_value(&choice, &json!({"choice": "xl"})), None, "a key the choice doesn't list");
    let image = v3::PropDecl { ty: PropType::Image, ..decl() };
    assert_eq!(prop_value(&image, &json!({"text": "/assets/a.png"})), Some(V::Image("/assets/a.png".into())));
    assert_eq!(literal(&V::List(vec![V::Bool(true)])), json!({"list": [{"bool": true}]}));
    assert_eq!(literal(&V::Unset), Json::Null);
}

fn decl() -> v3::PropDecl {
    serde_json::from_value(json!({"name": "x", "type": "text"})).unwrap()
}

#[test]
fn harness_props_draw_and_change_in_place() {
    let m = mount(request(tabs_upload(false), tabs_props()));
    assert!(m.shows("Usage"), "{:?}", m.h.ops());
    let mut next = tabs_props();
    next.insert("tabs".into(), json!({"list": [{"record": {"id": {"text": "only"}, "label": {"text": "Only tab"}}}]}));
    assert_eq!(m.control(json!({"props": next})), json!({}));
    assert!(m.shows("Only tab"));
    assert_eq!(design_live::v3::__last_builds("app::Tabs"), 1, "a harness prop rebuilds no instance");
}

/// The `updates` pairing's half in the frame: the root's `emit` reaches
/// the page with its arguments as model literals.
#[test]
fn a_root_emit_reaches_the_page_as_literals() {
    let m = mount(request(tabs_upload(false), tabs_props()));
    let robot = Robot::new();
    let rows = robot.find_all(Query::test_id("tab"));
    assert_eq!(rows.len(), 2);
    m.h.world.enter(|| robot.click(&rows[1])).unwrap();
    m.h.flush();
    assert_eq!(*m.emitted.borrow(), [json!({"event": "on_change", "args": [{"text": "usage"}]})]);
}

/// T-5's frame half: a mode switch writes the colour tokens and rebuilds
/// nothing.
#[test]
fn a_mode_switch_retints_in_place() {
    let m = mount(Request { mode: Some("light".into()), ..request(tabs_upload(false), tabs_props()) });
    assert_eq!(m.token("color-surface"), color("#FFFFFF"));
    assert_eq!(m.control(json!({"mode": "dark"})), json!({}));
    assert_eq!(m.token("color-surface"), color("#171A20"));
    assert_eq!(m.frame.showing(), Some(("brand".into(), "dark")));
    assert_eq!(design_live::v3::__last_builds("app::Tabs"), 1, "a mode switch rebuilds nothing");
    assert!(m.control(json!({"mode": "sepia"}))["error"].as_str().unwrap().contains("sepia"));
}

#[test]
fn a_frame_starts_in_the_requested_mode() {
    let m = mount(Request { mode: Some("dark".into()), ..request(tabs_upload(false), tabs_props()) });
    assert_eq!(m.token("color-surface"), color("#171A20"));
}

#[test]
fn the_theme_picker_swaps_theme_and_keeps_the_mode() {
    let m = mount(Request { mode: Some("light".into()), ..request(tabs_upload(true), tabs_props()) });
    assert_eq!(m.control(json!({"theme": "night"})), json!({}));
    assert_eq!(m.token("color-surface"), color("#EEEEEE"));
    assert_eq!(m.frame.showing(), Some(("night".into(), "light")));
    assert!(m.control(json!({"theme": "missing"}))["error"].as_str().unwrap().contains("missing"));
    assert_eq!(design_live::v3::__last_builds("app::Tabs"), 1);
}

#[test]
fn a_revision_is_put_in_place_refused_or_sent_back() {
    let m = mount(request(tabs_upload(false), tabs_props()));
    // A theme edit re-tints in place.
    let mut edited = tabs_upload(false);
    edited["themes"][0]["modes"]["light"]["tokens"]["color-surface"] = json!({"color": "#FAFAFA"});
    m.control(json!({"mode": "light"}));
    assert_eq!(m.revise(&edited), json!({"notes": []}));
    assert_eq!(m.token("color-surface"), color("#FAFAFA"));
    assert!(m.shows("Usage"), "the harness's props survive a revision");
    // A definition that fails its check keeps the last good drawing.
    let mut broken = edited.clone();
    broken["definitions"]["app::Tabs"]["body"][0]["c"] = json!("no_such_primitive");
    assert!(m.revise(&broken)["error"].is_string());
    assert!(m.shows("Usage"));
    // Another file: a fresh frame.
    let mut other = edited.clone();
    other["path"] = json!("design/other.component.json");
    assert_eq!(m.revise(&other), json!({"reload": true}));
}

#[test]
fn an_app_frame_navigates_between_its_routes() {
    let m = mount(Request { route: Some("about".into()), ..request(showcase_upload(), BTreeMap::new()) });
    assert_eq!(m.frame.name(), "About");
    m.h.world.enter(|| m.frame.navigate("home"));
    m.h.flush();
    assert_eq!(m.frame.name(), "Home");
    m.h.world.enter(|| m.frame.navigate("back"));
    m.h.flush();
    assert_eq!(m.frame.name(), "About");
}

fn upload_of(kind: &str, name: &str, def: Json) -> Json {
    json!({
        "format": 3, "path": "design/x.component.json", "kind": kind, "root": name,
        "definitions": {name: def},
        "app": null, "tokens": fixture("tokens.json"), "themes": [fixture("brand.theme.json")],
        "offered": ["brand"], "theme": "brand", "manifest": manifest(),
    })
}

fn badge_upload() -> Json {
    upload_of("component", "app::Badge", fixture("badge.component.json"))
}

/// S-5: Badge's remove button is there when the page binds `on_remove`, and
/// gone again when it sends `false`.
#[test]
fn s5_control_binds_and_unbinds_a_root_event() {
    let m = mount(request(badge_upload(), BTreeMap::new()));
    let remove = || Robot::new().find_all(Query::test_id("remove")).len();
    assert_eq!(remove(), 0, "an optional event nobody bound is unset");
    assert_eq!(m.control(json!({"events": {"on_remove": true}})), json!({}));
    assert_eq!(remove(), 1);
    let button = Robot::new().find(Query::test_id("remove")).expect("the button");
    m.h.world.enter(|| Robot::new().click(&button)).unwrap();
    m.h.flush();
    assert_eq!(*m.emitted.borrow(), [json!({"event": "on_remove", "args": []})]);
    assert_eq!(m.control(json!({"events": {"on_remove": false}})), json!({}));
    assert_eq!(remove(), 0, "`false` leaves the event unset");
    assert!(m.control(json!({"events": {"on_remove": "yes"}}))["error"].as_str().unwrap().contains("events"));
}

/// S-5: the frame can be asked to start with a listener bound.
#[test]
fn s5_a_frame_starts_with_the_events_the_request_binds() {
    let events = BTreeMap::from([("on_remove".to_string(), true)]);
    let _m = mount(Request { events, ..request(badge_upload(), BTreeMap::new()) });
    assert_eq!(Robot::new().find_all(Query::test_id("remove")).len(), 1);
}

/// S-5: a required event is always bound, and `false` for an optional one
/// that emits without `is_set` reaches nobody.
#[test]
fn s5_required_events_stay_bound_and_an_unbound_one_is_not_heard() {
    let def = |optional: bool| {
        json!({"format": 3, "kind": "component", "name": "Go",
            "props": [{"name": "on_go", "type": {"event": []}, "optional": optional}],
            "body": [{"id": "root", "c": "view", "children": [
                {"id": "set", "if": {"is_set": {"prop": "on_go"}}, "then": [{"id": "bound", "c": "view"}]},
                {"id": "go", "c": "pressable", "props": {"on_click": {"emit": "on_go"}}}]}]})
    };
    for (optional, heard) in [(false, 1), (true, 0)] {
        let m = mount(request(upload_of("component", "app::Go", def(optional)), BTreeMap::new()));
        m.control(json!({"events": {"on_go": false}}));
        assert_eq!(Robot::new().find_all(Query::test_id("bound")).len(), heard, "optional: {optional}");
        let go = Robot::new().find(Query::test_id("go")).expect("the pressable");
        m.h.world.enter(|| Robot::new().click(&go)).unwrap();
        m.h.flush();
        assert_eq!(m.emitted.borrow().len(), heard, "optional: {optional}");
    }
}

/// S-6: what counts as something to see.
#[test]
fn s6_a_drawing_is_visible_only_with_content_that_has_an_area() {
    let tree = |v: Json| visible(&serde_json::from_value::<Drawn>(v).unwrap());
    // A Badge with an empty label: boxes with nothing in them.
    assert!(!tree(json!({"width": 390, "height": 0, "children": [{"width": 390, "height": 0, "content": true}]})));
    assert!(!tree(json!({"width": 390, "height": 48, "children": [{"width": 16, "height": 24}]})));
    assert!(tree(json!({"width": 390, "height": 48, "children": [{"width": 16, "height": 24, "content": true}]})));
    assert!(!tree(json!({"width": 390, "height": 48, "children": [
        {"hidden": true, "children": [{"width": 16, "height": 24, "content": true}]}]})));
    // An overlay outside a zero-high root is still seen.
    assert!(tree(json!({"width": 390, "height": 0, "children": [{"width": 100, "height": 40, "content": true}]})));
}

/// T-30.3: a design whose theme is Rust's draws in its modes, from the
/// upload alone: idea's page colour, light and dark.
#[test]
fn t30_a_rust_theme_draws_in_both_modes() {
    let idea = kit().source.theme("idea_theme::idea").expect("the stock kit has its theme");
    let mut upload = showcase_upload();
    upload["app"] = Json::Null;
    upload["kind"] = json!("screen");
    upload["definitions"] = json!({"home": {"format": 3, "kind": "screen", "name": "Home", "body": [{"id": "page", "c": "view"}]}});
    upload["root"] = json!("home");
    upload["tokens"] = Json::Null;
    upload["themes"] = json!([idea.theme]);
    upload["rust_tokens"] = json!({"idea_theme::idea": idea.tokens});
    upload["offered"] = json!(["idea_theme::idea"]);
    upload["theme"] = json!("idea_theme::idea");
    let m = mount(request(upload, BTreeMap::new()));
    for (mode, page) in [("dark", idea_ui::dark_theme()), ("light", idea_ui::light_theme())] {
        assert_eq!(m.control(json!({"mode": mode})), json!({}));
        let paper = m.h.world.enter(|| m.frame.paper()).expect("a page colour");
        assert_eq!(paper.to_lowercase(), page.colors.background.value().0.to_lowercase(), "{mode}");
    }
}

/// S-7: a call the interpreter can't make reaches the page each time it
/// runs, with its arguments.
#[test]
fn s7_a_call_the_interpreter_cant_make_reaches_the_page_each_time() {
    let def = json!({"format": 3, "kind": "component", "name": "Save",
        "body": [{"id": "save", "c": "pressable", "props": {"on_click": [
            {"call": "app::actions::save", "args": [{"text": "a1"}]}]}}]});
    let m = mount(request(upload_of("component", "app::Save", def), BTreeMap::new()));
    let save = Robot::new().find(Query::test_id("save")).expect("the pressable");
    for _ in 0..2 {
        m.h.world.enter(|| Robot::new().click(&save)).unwrap();
        m.h.flush();
    }
    let call = json!({"call": "app::actions::save", "args": [{"text": "a1"}]});
    assert_eq!(*m.emitted.borrow(), [call.clone(), call]);
}

/// S-8: with a `seat` a component sits in 24 px of padding; without one, or
/// for a screen, it is drawn edge to edge.
#[test]
fn s8_a_component_is_drawn_in_the_uploads_seat() {
    let seated = |mut upload: Json, seat: Json| {
        upload["seat"] = seat;
        let m = mount(request(upload, BTreeMap::new()));
        let seats = Robot::new().find_all(Query::test_id("design-seat")).len();
        (seats, m.frame.seat())
    };
    assert_eq!(seated(badge_upload(), json!(24)), (1, Some(24.0)));
    assert_eq!(seated(badge_upload(), Json::Null), (0, None));
    let screen = json!({"format": 3, "kind": "screen", "name": "Home", "body": [{"id": "body", "c": "view"}]});
    assert_eq!(seated(upload_of("screen", "design/x.component.json", screen), json!(24)), (0, None));
}

/// The page's route control draws that route's screen; an unknown one is
/// refused and the frame keeps its screen.
#[test]
fn the_route_control_draws_that_screen() {
    let m = mount(request(showcase_upload(), BTreeMap::new()));
    assert_eq!(m.frame.name(), "Home");
    assert_eq!(m.control(json!({"route": "about"})), json!({}));
    assert_eq!(m.frame.name(), "About");
    assert!(m.control(json!({"route": "nowhere"}))["error"].as_str().unwrap().contains("nowhere"));
    assert_eq!(m.frame.name(), "About");
}

/// UI-3: the paper behind a frame is the theme's page colour, in each mode.
#[test]
fn regression_4193_the_paper_is_the_themes_page_colour_in_each_mode() {
    let mut upload = showcase_upload();
    let mut contrast = upload["themes"][0]["modes"]["dark"].clone();
    contrast.as_object_mut().unwrap().remove("scheme");
    contrast["tokens"]["color-background"] = json!({"color": "#000000"});
    upload["themes"][0]["modes"]["high-contrast"] = contrast;
    let theme = upload["themes"][0].clone();
    let page = |mode: &str| theme["modes"][mode]["tokens"]["color-background"]["color"].as_str().expect(mode).to_owned();
    let m = mount(Request { mode: Some("light".into()), ..request(upload, BTreeMap::new()) });
    let paper = |m: &Mounted| m.h.world.enter(|| m.frame.paper());
    for mode in ["light", "dark", "high-contrast", "light"] {
        assert_eq!(m.control(json!({"mode": mode})), json!({}));
        assert_eq!(paper(&m), Some(page(mode)), "{mode}");
    }
    assert_ne!(page("light"), page("dark"));
    assert_eq!(paper_css(), "var(--color-background, transparent)");
}

/// What design-mcp knows with no Cargo project: the kit from the stock
/// vocabulary.
fn kit() -> &'static Catalogued {
    static KIT: OnceLock<Catalogued> = OnceLock::new();
    KIT.get_or_init(|| Catalogued::of(&Vocabulary { source: crate::stock::kit(), ..Default::default() }))
}

/// The upload of a folder with no theme: `root` drawn by `def`, with what
/// design-mcp settles for each kit component it reaches.
fn over_the_kit(root: &str, def: &Definition) -> Json {
    let dir = tempfile::tempdir().unwrap();
    let project = Project::load(dir.path());
    let design = project.scope("", kit());
    let opened = kit().source.component(root);
    let start = opened.map_or(Start::File("design/x.component.json", def), |c| Start::Rust(&c.path));
    let mut reached = rust::reach(&project, kit(), [start]);
    let mut settled = rust::settle(&reached.rust, &design, kit());
    match opened {
        Some(c) if c.definition.is_none() => {
            settled.add(c, def.clone(), &design, kit());
            reached.natives.insert(c.path.clone(), c.prop_names());
        }
        Some(_) => {}
        None => {
            settled.definitions.insert(root.to_owned(), def.clone());
        }
    }
    json!({
        "format": 3, "path": root, "kind": "component", "root": root,
        "definitions": settled.definitions, "library": settled.tokens, "natives": reached.natives,
        "app": null, "tokens": null, "themes": [], "offered": [], "theme": null, "manifest": manifest(),
    })
}

/// T-29.4: with no Cargo project, a placed library component is built from
/// its own definition, and one that is Rust draws as itself.
#[test]
fn a_kit_component_draws_from_its_definition() {
    let card = json!({"format": 3, "kind": "component", "name": "Card", "body": [
        {"id": "line", "c": "idea_ui::Divider", "props": {"axis": {"choice": "vertical"}}},
        {"id": "again", "c": "idea_ui::Divider", "props": {"axis": {"choice": "horizontal"}}},
        {"id": "go", "c": "idea_ui::Button", "native": true, "props": {"label": {"text": "Go now"}}},
    ]});
    let m = mount(request(over_the_kit("app::Card", &Definition::load(&card.to_string()).unwrap()), BTreeMap::new()));
    assert_eq!(design_live::v3::__last_builds("idea_ui::Divider"), 2, "each instance from the definition");
    assert!(m.shows("Go now"), "the button is the renderer's own:\n{}", m.h.ops().join("\n"));
}

/// D-83: a kit component opens by itself, a declarative one from its
/// definition and a Rust one placed with its props set.
#[test]
fn a_kit_component_opens_by_itself() {
    let source = &kit().source;
    let open: Vec<_> = source.components.iter().filter(|c| c.definition.is_some() && !c.private).collect();
    assert!(open.len() >= 10, "{}", open.len());
    for c in open {
        let def = rust::root(c, kit()).unwrap();
        let m = mount(request(over_the_kit(&c.path, &def), BTreeMap::new()));
        assert_eq!(m.frame.name(), c.name);
        assert_eq!(design_live::v3::__last_builds(&c.path), 1, "{}", c.path);
    }
    let button = rust::root(source.component("idea_ui::Button").unwrap(), kit()).unwrap();
    let props = BTreeMap::from([("label".to_string(), json!({"text": "Ship it"}))]);
    let m = mount(request(over_the_kit("idea_ui::Button", &button), props));
    assert!(m.shows("Ship it"), "{}", m.h.ops().join("\n"));
    m.control(json!({"props": {"label": {"text": "Shipped"}}}));
    assert!(m.shows("Shipped"), "{}", m.h.ops().join("\n"));
}

/// UI-13, T-31: in a studio frame, a Rust component this renderer doesn't
/// link is a box that says so, and the nodes beside it draw.
#[test]
fn regression_4364_an_unlinked_native_node_says_why() {
    let chart = json!({"format": 3, "kind": "component", "name": "Chart", "props": [{"name": "title", "type": "text", "optional": true}],
        "body": [{"id": "r", "c": "view", "children": [
            {"id": "component", "c": "charts::Chart", "native": true, "props": {"title": {"prop": "title"}}},
            {"id": "beside", "c": "text", "props": {"content": {"text": "beside the chart"}}},
        ]}]});
    let mut upload = over_the_kit("charts::Chart", &Definition::load(&chart.to_string()).unwrap());
    upload["natives"] = json!({"charts::Chart": ["title", "paint"]});
    let m = mount(request(upload, BTreeMap::from([("title".to_string(), json!({"text": "Sales"}))])));
    for want in ["charts::Chart", "This node is native and not in the native node catalog.", "beside the chart"] {
        assert!(m.shows(want), "{want}: {}", m.h.ops().join("\n"));
    }
}

/// API-4: a page that saw a component stop a frame asks for it boxed, with
/// what it said, and the rest draws. The page is told which node is being
/// built, so a report can name it.
#[test]
fn a_boxed_native_node_draws_its_error_and_the_rest_draws() {
    let badge = "idea_ui::Tag";
    let def = json!({"format": 3, "kind": "screen", "name": "Home", "body": [
        {"id": "title", "c": "text", "props": {"content": {"text": "Sales"}}},
        {"id": "badge", "c": badge, "native": true, "props": {"label": {"text": "new"}}},
    ]});
    let upload = json!({
        "format": 3, "path": "design/home.screen.json", "kind": "screen", "root": "design/home.screen.json",
        "definitions": {"design/home.screen.json": def}, "app": null, "tokens": null, "themes": [], "offered": [], "theme": null,
        "natives": {badge: ["label"]}, "manifest": manifest(),
    });
    let drawn = mount(request(upload.clone(), BTreeMap::new()));
    assert!(drawn.shows("Sales") && drawn.shows("new") && !drawn.shows("stopped with an error"));
    let once = [Some(badge.to_string()), None];
    assert_eq!(*drawn.native.borrow(), [once.clone(), once].concat(), "built, then mounted");

    // As the page sends it.
    let boxed: Request = serde_json::from_value(json!({"source": upload.to_string(), "boxed": {badge: "no store in context"}})).unwrap();
    let boxed = mount(boxed);
    assert!(boxed.shows("Sales") && boxed.shows("This node is native and stopped with an error: no store in context"));
    assert!(boxed.native.borrow().is_empty(), "it isn't built");
}

/// A frame says which protocol it speaks and what it can draw.
#[test]
fn a_ready_frame_names_its_protocol_and_native_nodes() {
    let ready = ready("Home");
    assert_eq!((&ready["title"], &ready["format"], &ready["protocol"]), (&json!("Home"), &json!(3), &json!(design_model::stock::PROTOCOL)));
    let natives: Vec<&str> = ready["natives"].as_array().unwrap().iter().filter_map(Json::as_str).collect();
    assert!(natives.contains(&"idea_ui::Tag"), "{natives:?}");
}
