//! The format-3 interpreter (`design_live::v3`, spec 3868 WP-E): every
//! primitive the manifest allows has a builder, a definition draws still
//! on the server with its props, ifs, slots, fors, templates and links,
//! a live drawing updates a root prop in place and patches a revision by
//! node and by definition, an `emit` at the root reaches the host, a
//! revision that fails its check shows why, and (T-8) a static publish of
//! the showcase app carries every text with no script and both of the
//! theme's mode palettes.
//!
//! The showcase snapshot (`goldens/showcase_home.html`) is the home
//! page's body. Rerun with `UPDATE_GOLDENS=1` to rewrite it after an
//! intended change, and review the diff.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock};

use design_live::theme::{self, LiveTheme};
use design_live::v3::{self as live, DefinitionView, Host, Interpreter, Pages, Revision, V};
use design_manifest::Manifest;
use design_model::v3::{self, App, Definition, Library, ResolvedTheme, Theme, TokenSet};
use host_mock::Harness;
use runtime_core::{signal, ui, Signal};
use runtime_scene::Realized;
use runtime_vocabulary::robot::{Query, Robot};

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn def(name: &str) -> Definition {
    Definition::load(&fixture(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn brand() -> ResolvedTheme {
    let mut lib = Library::new();
    lib.add(Theme::load(&fixture("brand.theme.json")).unwrap(), TokenSet::load(&fixture("tokens.json")).unwrap());
    let (theme, diags) = v3::resolve("brand", &lib, manifest());
    assert!(!design_model::has_errors(&diags), "{diags:?}");
    theme.expect("brand resolves")
}

/// The showcase library and its screens, by the paths the app names them.
fn showcase() -> BTreeMap<String, Definition> {
    BTreeMap::from([
        ("app::Badge".to_string(), def("badge.component.json")),
        ("app::Card".to_string(), def("showcase/card.component.json")),
        ("app::Tabs".to_string(), def("showcase/tabs.component.json")),
        ("design/home.screen.json".to_string(), def("showcase/home.screen.json")),
        ("design/about.screen.json".to_string(), def("showcase/about.screen.json")),
    ])
}

fn showcase_app() -> App {
    App::load(&fixture("showcase/showcase.app.json")).expect("the showcase app loads")
}

fn routes() -> BTreeMap<String, String> {
    showcase_app().routes.iter().map(|r| (r.id.clone(), r.path.clone())).collect()
}

fn revision(root: &str) -> Revision {
    Revision { definitions: showcase(), root: root.to_string(), theme: Some(brand()), routes: routes(), natives: BTreeMap::new() }
}

/// Every text the home screen shows: the instances' props, a slot's
/// link, the for's rows and a template with a `select`.
const HOME_TEXTS: &[&str] =
    &["Badges", "New", "Failed", "Draft", "Tabs", "Overview", "Usage", "About this library", "Showing usage notes"];

// ---- builders --------------------------------------------------------------

/// The interpreter has a builder for exactly the primitives a model may
/// place: a primitive the manifest adds fails here until it gets one.
#[test]
fn builders_cover_the_manifest() {
    let mut allowed: Vec<&str> =
        manifest().primitives.iter().filter(|p| p.tag && p.refused.is_none()).map(|p| p.name.as_str()).collect();
    allowed.sort();
    let mut built: Vec<&str> = live::prims::BUILDERS.to_vec();
    built.sort();
    assert_eq!(built, allowed);
}

// ---- still mode --------------------------------------------------------------

fn still_html(rev: Revision, props: BTreeMap<String, V>) -> (String, Vec<String>) {
    let notes = Rc::new(RefCell::new(Vec::new()));
    let n = notes.clone();
    let page = backend_ssr::newcore::render_path("/", move || {
        let theme = rev.theme.clone().expect("a theme");
        let _ = theme::install(LiveTheme::new(&theme, manifest()).expect("the theme installs"));
        let interp = Interpreter::still(rev, Rc::new(manifest().clone()), &Host::default(), n)
            .unwrap_or_else(|p| panic!("{}", p.join("\n")));
        interp.root(&props)
    });
    let notes = notes.borrow().clone();
    (page.html, notes)
}

#[test]
fn a_still_badge_draws_its_props_and_skips_unset_branches() {
    let rev = Revision::single("app::Badge", def("badge.component.json"), Some(brand()));
    let props = BTreeMap::from([("label".to_string(), V::Text("Beta".into())), ("tone".to_string(), V::Choice("primary".into()))]);
    let (html, _) = still_html(rev, props);
    let text = design_host::render::visible_text(&html);
    assert!(text.contains("Beta"), "{text:?}");
    // `on_remove` is unset, so the remove button's branch is empty.
    assert!(!html.contains("aria-label=\"Remove\""), "{html}");
}

/// A declarative component's prop typed with a framework enum has its keys
/// in snake case (`idea_ui::Link`'s `target`).
#[test]
fn a_choice_props_snake_case_key_draws_as_the_enums_variant() {
    let go = Definition::load(
        r#"{"format":3,"kind":"component","name":"Go","props":[{"name":"target","type":{"choice":["auto","same_window","new_tab"]}}],
            "body":[{"id":"l","c":"link","props":{"external":{"text":"https://example.com"},"target":{"prop":"target"}},
                "children":[{"id":"t","c":"text","props":{"content":{"text":"Go"}}}]}]}"#,
    )
    .unwrap();
    let html = |key: &str| {
        let props = BTreeMap::from([("target".to_string(), V::Choice(key.into()))]);
        still_html(Revision::single("app::Go", go.clone(), Some(brand())), props).0
    };
    assert!(html("new_tab").contains("target=\"_blank\""), "{}", html("new_tab"));
    assert!(!html("same_window").contains("_blank"), "{}", html("same_window"));
}

#[test]
fn a_still_screen_draws_instances_slots_rows_and_templates() {
    let (html, notes) = still_html(revision("design/home.screen.json"), BTreeMap::new());
    let text = design_host::render::visible_text(&html);
    for t in HOME_TEXTS {
        assert!(text.contains(t), "the home screen lacks {t:?}: {text:?}");
    }
    // The route link writes its path, so the page links without a script.
    assert!(html.contains("href=\"/about\""), "{html}");
    assert!(notes.iter().all(|n| !n.contains("navigate")), "a still draw only notes what it can't draw: {notes:?}");
}

/// A revision that fails its check refuses still mode with the reasons.
#[test]
fn a_still_draw_of_a_failing_revision_names_its_problems() {
    let mut rev = revision("design/home.screen.json");
    rev.definitions.remove("app::Tabs");
    let Err(problems) = Interpreter::still(rev, Rc::new(manifest().clone()), &Host::default(), Rc::default()) else {
        panic!("drew without Tabs")
    };
    assert!(problems.iter().any(|p| p.starts_with("design/home.screen.json") && p.contains("app::Tabs")), "{problems:?}");
}

// ---- live mode -----------------------------------------------------------------

struct Mounted {
    h: Harness,
    revision: Signal<Revision>,
    props: Signal<BTreeMap<String, V>>,
    _realized: Realized<host_mock::Node>,
}

fn mount(rev: Revision, props: BTreeMap<String, V>, host: Host) -> Mounted {
    host_mock::pump::install_scheduler();
    Robot::new().reset();
    let h = Harness::new();
    let (element, revision, props) = h.world.enter(|| {
        let _ = theme::install(LiveTheme::new(rev.theme.as_ref().unwrap(), manifest()).unwrap());
        let revision = signal(rev);
        let props = signal(props);
        let (r, p) = (revision.read_only(), props.read_only());
        let m = Rc::new(manifest().clone());
        (ui! { DefinitionView(revision = r, manifest = m, props = p, host = host) }, revision, props)
    });
    let realized = h.mount(element);
    h.flush();
    Mounted { h, revision, props, _realized: realized }
}

impl Mounted {
    fn shows(&self, text: &str) -> bool {
        self.h.ops().iter().any(|op| op.contains(text))
    }

    fn revise(&self, edit: impl FnOnce(&mut Revision)) {
        let mut next = self.h.world.enter(|| self.revision.with_untracked(Revision::clone));
        edit(&mut next);
        self.h.world.enter(|| self.revision.set(next));
        self.h.flush();
    }

    fn set_prop(&self, name: &str, value: V) {
        let mut next = self.h.world.enter(|| self.props.with_untracked(BTreeMap::clone));
        next.insert(name.to_string(), value);
        self.h.world.enter(|| self.props.set(next));
        self.h.flush();
    }

    fn builds(&self) -> [usize; 3] {
        ["app::Badge", "app::Card", "app::Tabs"].map(live::__last_builds)
    }
}

#[test]
fn a_root_prop_change_updates_in_place() {
    let rev = Revision { root: "app::Card".into(), ..revision("app::Card") };
    let m = mount(rev, BTreeMap::from([("title".to_string(), V::Text("First".into()))]), Host::default());
    assert!(m.shows("First"));
    assert_eq!(live::__last_builds("app::Card"), 1);
    m.set_prop("title", V::Text("Second".into()));
    assert!(m.shows("Second"), "{:?}", m.h.ops());
    assert_eq!(live::__last_builds("app::Card"), 1, "a prop change rebuilds no instance");
}

#[test]
fn a_revision_patches_only_the_changed_node() {
    let m = mount(revision("design/home.screen.json"), BTreeMap::new(), Host::default());
    assert_eq!(m.builds(), [3, 2, 1], "three badges, two cards, one tabs");
    m.revise(|r| {
        let home = r.definitions.get_mut("design/home.screen.json").unwrap();
        let mut json = serde_json::to_value(&*home).unwrap();
        let note = &mut json["body"][0]["children"][1]["children"][1]["props"]["content"];
        *note = serde_json::json!({"text": "Edited note"});
        *home = serde_json::from_value(json).unwrap();
    });
    assert!(m.shows("Edited note"), "{:?}", m.h.ops());
    assert_eq!(m.builds(), [3, 2, 1], "an edit to one node of the screen rebuilds no instance");
}

#[test]
fn a_revision_rebuilds_only_instances_of_a_changed_definition() {
    let m = mount(revision("design/home.screen.json"), BTreeMap::new(), Host::default());
    m.revise(|r| {
        let badge = r.definitions.get_mut("app::Badge").unwrap();
        badge.doc = "A pill, edited.".into();
    });
    assert_eq!(m.builds(), [6, 2, 1], "the three badges rebuild; the cards and tabs holding them don't");
    assert!(m.shows("Failed"));
}

#[test]
fn an_emit_at_the_root_reaches_the_host() {
    let seen: Rc<RefCell<Vec<(String, Vec<V>)>>> = Rc::default();
    let s = seen.clone();
    let host = Host { on_emit: Some(Rc::new(move |name: &str, args: &[V]| s.borrow_mut().push((name.into(), args.to_vec())))), ..Host::default() };
    let tabs = V::List(
        ["overview", "usage"]
            .iter()
            .map(|id| V::Record(BTreeMap::from([("id".to_string(), V::Text(id.to_string())), ("label".to_string(), V::Text(id.to_uppercase()))])))
            .collect(),
    );
    let props = BTreeMap::from([("tabs".to_string(), tabs), ("active".to_string(), V::Text("overview".into()))]);
    let m = mount(revision("app::Tabs"), props, host);
    assert!(m.shows("USAGE"));
    let robot = Robot::new();
    let rows = robot.find_all(Query::test_id("tab"));
    assert_eq!(rows.len(), 2, "one tab per row");
    m.h.world.enter(|| robot.click(&rows[1])).unwrap();
    m.h.flush();
    assert_eq!(*seen.borrow(), [("on_change".to_string(), vec![V::Text("usage".into())])]);
}

/// T-22: every kind of handler runs with its payload, from a primitive's
/// event through a component's own to the root: a payload passed on as it
/// is, mapped, swapped and read by field, and a list run in order.
#[test]
fn handlers_carry_their_payload_through_an_instance() {
    let load = |j: serde_json::Value| Definition::load(&j.to_string()).unwrap();
    let field = load(serde_json::json!({
        "format": 3, "kind": "component", "name": "Field",
        "props": [
            {"name": "on_rename", "type": {"event": ["text"]}, "optional": true},
            {"name": "on_pick", "type": {"event": [{"record": {"id": "text", "count": "number"}}]}, "optional": true},
            {"name": "on_move", "type": {"event": ["number", "number"]}, "args": ["x", "y"], "optional": true}
        ],
        "body": [{"id": "r", "c": "view", "children": [
            {"id": "input", "c": "text_input", "props": {"value": {"text": ""}, "on_change": {"emit": "on_rename"}}},
            {"id": "pick", "c": "pressable", "props": {"on_click":
                {"emit": "on_pick", "args": [{"record": {"id": {"text": "p1"}, "count": {"number": 2}}}]}}},
            {"id": "move", "c": "pressable", "props": {"on_click": {"emit": "on_move", "args": [{"number": 1}, {"number": 2}]}}}
        ]}]
    }));
    let row = load(serde_json::json!({
        "format": 3, "kind": "component", "name": "Row", "uses": ["toast.show", "camera.open"],
        "props": [
            {"name": "id", "type": "text"},
            {"name": "on_renamed", "type": {"event": ["text", "text"]}, "args": ["id", "name"], "optional": true},
            {"name": "on_picked", "type": {"event": ["text"]}, "optional": true},
            {"name": "on_moved", "type": {"event": ["number", "number"]}, "args": ["y", "x"], "optional": true},
            {"name": "on_close", "type": {"event": []}, "optional": true}
        ],
        "body": [{"id": "f", "c": "app::Field", "props": {
            "on_rename": {"emit": "on_renamed", "args": [{"prop": "id"}, {"arg": 0}]},
            "on_pick": {"emit": "on_picked", "args": [{"arg": 0, "field": "id"}]},
            "on_move": [
                {"action": "toast.show", "args": [{"prop": "id"}]},
                {"emit": "on_moved", "args": [{"arg": 1}, {"arg": 0}]},
                {"action": "camera.open"},
                {"call": "app::actions::save", "args": [{"prop": "id"}]},
                {"slot_fn": "export"},
                {"emit": "on_close"}
            ]
        }}]
    }));
    let seen: Rc<RefCell<Vec<(String, Vec<V>)>>> = Rc::default();
    let (emitted, toasted) = (seen.clone(), seen.clone());
    let toast = live::RegisteredAction {
        args: vec![v3::PropType::Text],
        run: Rc::new(move |args| toasted.borrow_mut().push(("toast.show".into(), args.to_vec()))),
    };
    let host = Host {
        actions: BTreeMap::from([("toast.show".to_string(), toast)]),
        on_emit: Some(Rc::new(move |name: &str, args: &[V]| emitted.borrow_mut().push((name.into(), args.to_vec())))),
        ..Host::default()
    };
    let rev = Revision {
        definitions: BTreeMap::from([("app::Field".to_string(), field), ("app::Row".to_string(), row)]),
        root: "app::Row".into(),
        theme: Some(brand()),
        routes: BTreeMap::new(),
        natives: BTreeMap::new(),
    };
    let m = mount(rev, BTreeMap::from([("id".to_string(), V::Text("a".into()))]), host);
    let robot = Robot::new();
    let find = |id: &str| robot.find(Query::test_id(id)).unwrap_or_else(|| panic!("{id}: {:?}", m.h.ops()));
    let text = |s: &str| V::Text(s.into());

    m.h.world.enter(|| robot.type_text(&find("f/input"), "New")).unwrap();
    m.h.flush();
    assert_eq!(seen.take(), [("on_renamed".to_string(), vec![text("a"), text("New")])]);

    // A value argument is read when the event fires.
    m.set_prop("id", text("b"));
    m.h.world.enter(|| robot.type_text(&find("f/input"), "Newer")).unwrap();
    m.h.flush();
    assert_eq!(seen.take(), [("on_renamed".to_string(), vec![text("b"), text("Newer")])]);

    m.h.world.enter(|| robot.click(&find("f/pick"))).unwrap();
    m.h.flush();
    assert_eq!(seen.take(), [("on_picked".to_string(), vec![text("p1")])]);

    // The action and the functions this host lacks do nothing, and the list
    // goes on past them.
    m.h.world.enter(|| robot.click(&find("f/move"))).unwrap();
    m.h.flush();
    assert_eq!(
        seen.take(),
        [
            ("toast.show".to_string(), vec![text("b")]),
            ("on_moved".to_string(), vec![V::Number(2.0), V::Number(1.0)]),
            ("on_close".to_string(), vec![]),
        ]
    );
}

#[test]
fn a_navigate_reaches_the_provided_navigator() {
    let went: Rc<RefCell<Vec<String>>> = Rc::default();
    let w = went.clone();
    host_mock::pump::install_scheduler();
    Robot::new().reset();
    let h = Harness::new();
    let element = h.world.enter(|| {
        let _ = theme::install(LiveTheme::new(&brand(), manifest()).unwrap());
        runtime_world::provide::<Rc<dyn Fn(&str)>>(Rc::new(move |to: &str| w.borrow_mut().push(to.into())));
        let (r, p) = (signal(revision("design/home.screen.json")).read_only(), signal(BTreeMap::new()).read_only());
        ui! { DefinitionView(revision = r, manifest = Rc::new(manifest().clone()), props = p, host = Host::default()) }
    });
    let _realized = h.mount(element);
    h.flush();
    let robot = Robot::new();
    let remove = robot.find(Query::test_id("b_tag/remove")).expect("the draft badge's remove button");
    h.world.enter(|| robot.click(&remove)).unwrap();
    h.flush();
    assert_eq!(*went.borrow(), ["about"]);
}

/// Regression: an in-app link drawn where no navigator is provided (the
/// studio's preview) panicked in the link builder, which refuses a link
/// with nothing to call. It now draws, keeps its href, and a click is
/// noted.
#[test]
fn a_route_link_without_a_navigator_draws_and_notes_its_click() {
    let m = mount(revision("design/about.screen.json"), BTreeMap::new(), Host::default());
    assert!(m.shows("Back to the components"));
    let robot = Robot::new();
    let back = robot.find(Query::test_id("back")).expect("the link");
    m.h.world.enter(|| robot.click(&back)).unwrap();
    m.h.flush();
}

/// Regression: a `for` (and an `if`) was tagged with its own node id,
/// which renamed the first element it drew, so a list's first row lost
/// its id. Rows keep theirs.
#[test]
fn a_for_does_not_rename_its_first_row() {
    let tabs = V::List(
        ["a", "b", "c"]
            .iter()
            .map(|id| V::Record(BTreeMap::from([("id".to_string(), V::Text(id.to_string())), ("label".to_string(), V::Text(id.to_string()))])))
            .collect(),
    );
    let _m = mount(revision("app::Tabs"), BTreeMap::from([("tabs".to_string(), tabs)]), Host::default());
    let robot = Robot::new();
    assert_eq!(robot.find_all(Query::test_id("tab")).len(), 3);
    assert!(robot.find_all(Query::test_id("each")).is_empty(), "a `for` draws no element of its own");
}

#[test]
fn a_failing_revision_shows_its_problems_and_recovers() {
    let m = mount(revision("design/home.screen.json"), BTreeMap::new(), Host::default());
    m.revise(|r| {
        r.definitions.remove("app::Tabs");
    });
    assert!(Robot::new().find(Query::test_id("design-live-problems")).is_some(), "{:?}", m.h.ops());
    assert!(m.shows("app::Tabs"));
    m.revise(|r| *r = revision("design/home.screen.json"));
    assert!(Robot::new().find(Query::test_id("design-live-problems")).is_none());
    assert!(m.shows("Overview"));
}

// ---- T-8: a static publish of the showcase ---------------------------------------

fn pages() -> Pages {
    let files = BTreeMap::from([
        ("design/tokens.json".to_string(), fixture("tokens.json")),
        ("design/themes/brand.theme.json".to_string(), fixture("brand.theme.json")),
    ]);
    Pages::new(&showcase_app(), &showcase(), &files, manifest()).unwrap_or_else(|e| panic!("{e}"))
}

fn scratch(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("design-live-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let out = root.join("site");
    (root, out)
}

/// T-8: each page holds its text before any script (there is none), and
/// its head carries the light palette with the dark one under
/// `prefers-color-scheme`, so the page follows the OS with no script.
#[test]
fn t8_a_static_publish_of_the_showcase_has_all_text_and_both_palettes() {
    let (root, out) = scratch("t8");
    let report = design_host::site::export_site_v3(Arc::new(pages()), &out).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        report.pages.iter().map(|p| (p.path.as_str(), p.file.as_str())).collect::<Vec<_>>(),
        [("/", "index.html"), ("/about", "about/index.html")]
    );
    let texts: [&[&str]; 2] = [HOME_TEXTS, &["About the demo library", "Back to the components"]];
    for (page, texts) in report.pages.iter().zip(texts) {
        let document = std::fs::read_to_string(out.join(&page.file)).unwrap();
        assert!(!document.contains("<script"), "{} has a script", page.file);
        let text = design_host::render::visible_text(&document);
        for t in texts {
            assert!(text.contains(t), "{} lacks {t:?}: {text:?}", page.file);
        }
        let dark = document.find("@media (prefers-color-scheme: dark)").unwrap_or_else(|| panic!("{}: no dark palette", page.file));
        assert!(document[dark..].contains("--color-primary:#7B93FF"), "{}: the dark palette's colours", page.file);
        assert!(document.contains("--color-primary:#3355FF"), "{}: the light palette's colours", page.file);
    }
    assert!(report.notes.is_empty(), "the showcase draws whole: {:?}", report.notes);

    let home = std::fs::read_to_string(out.join("index.html")).unwrap();
    let body = classes_numbered(&home[home.find("<body").expect("a body")..]);
    let path = format!("{}/tests/goldens/showcase_home.html", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("UPDATE_GOLDENS").is_some() {
        std::fs::write(&path, &body).unwrap();
    }
    let golden = std::fs::read_to_string(&path).unwrap_or_default();
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(body, golden, "the showcase home page changed; rerun with UPDATE_GOLDENS=1 and review");
}

/// `html` with each minted class (`ui-…`) replaced by `c<n>` in order of
/// first appearance, so the snapshot pins the structure and which nodes
/// share a style, not the hash scheme.
fn classes_numbered(html: &str) -> String {
    let mut names: Vec<String> = Vec::new();
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find("ui-") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let end = tail[3..].find(|c: char| !c.is_ascii_hexdigit()).map_or(tail.len(), |e| e + 3);
        let name = &tail[..end];
        let i = names.iter().position(|n| n == name).unwrap_or_else(|| {
            names.push(name.to_string());
            names.len() - 1
        });
        out.push_str(&format!("c{i}"));
        rest = &tail[end..];
    }
    out.push_str(rest);
    out
}

#[test]
fn pages_refuse_an_app_whose_screen_is_missing() {
    let mut defs = showcase();
    defs.remove("design/about.screen.json");
    let Err(e) = Pages::new(&showcase_app(), &defs, &BTreeMap::new(), manifest()) else { panic!("built") };
    assert!(e.contains("about"), "{e}");
}

/// The about screen as a page with a `team` section and a link to it.
fn anchored_about() -> Revision {
    let about = Definition::load(
        r#"{
  "format": 3, "kind": "screen", "name": "About",
  "body": [
    { "id": "page", "c": "scroll_view", "children": [
      { "id": "to_team", "c": "link", "props": { "route": {"text": "about"}, "anchor": {"text": "team"} }, "children": [
        { "id": "to_team_text", "c": "text", "props": { "content": {"text": "Meet the team"} } } ] },
      { "id": "team", "c": "view", "props": { "anchor": {"text": "team"} }, "children": [
        { "id": "team_text", "c": "text", "props": { "content": {"text": "The team"} } } ] }
    ] }
  ]
}"#,
    )
    .expect("the anchored about screen loads");
    let mut rev = revision("design/about.screen.json");
    rev.definitions.insert("design/about.screen.json".to_string(), about);
    rev
}

/// #3925: a route link's `anchor` was dropped. Its href now carries the
/// fragment, so a static page jumps to the section with no script.
#[test]
fn a_still_route_link_with_an_anchor_writes_the_fragment() {
    let (html, notes) = still_html(anchored_about(), BTreeMap::new());
    assert!(html.contains("href=\"/about#team\""), "{html}");
    assert!(notes.iter().all(|n| !n.contains("anchor")), "{notes:?}");
}

/// #3925: clicking an anchored route link navigates to the route and
/// scrolls the page to the anchor once laid out (here the route already
/// shows, so nothing navigates and the reveal happens in place).
#[test]
fn a_live_route_link_with_an_anchor_navigates_and_scrolls_to_it() {
    let went: Rc<RefCell<Vec<String>>> = Rc::default();
    let w = went.clone();
    host_mock::pump::install_scheduler();
    Robot::new().reset();
    let h = Harness::new();
    let element = h.world.enter(|| {
        let _ = theme::install(LiveTheme::new(&brand(), manifest()).unwrap());
        runtime_world::provide::<Rc<dyn Fn(&str)>>(Rc::new(move |to: &str| w.borrow_mut().push(to.into())));
        let (r, p) = (signal(anchored_about()).read_only(), signal(BTreeMap::new()).read_only());
        ui! { DefinitionView(revision = r, manifest = Rc::new(manifest().clone()), props = p, host = Host::default()) }
    });
    let _realized = h.mount(element);
    h.flush();
    let ops = h.ops();
    assert!(ops.iter().any(|op| op.contains("url=\"/about#team\"")), "the link's href carries the anchor: {ops:?}");
    let team: u32 = ops
        .iter()
        .find_map(|op| op.strip_prefix("set_anchor n")?.strip_suffix(" team")?.parse().ok())
        .expect("the team view is an anchor");
    let page = *h.shared.kinds.borrow().iter().find(|(_, k)| k.as_str() == "scroll_view").expect("the page scroller").0;
    let rect = |y: f32| runtime_shared::primitives::portal::ViewportRect { x: 0.0, y, width: 300.0, height: 40.0 };
    h.shared.frames.borrow_mut().insert(page, rect(0.0));
    h.shared.frames.borrow_mut().insert(team, rect(700.0));

    let robot = Robot::new();
    let link = robot.find(Query::test_id("to_team")).expect("the link");
    h.world.enter(|| robot.click(&link)).unwrap();
    h.flush();
    assert_eq!(*went.borrow(), ["about"]);
    h.run_layout_pass();
    assert_eq!(h.shared.scroll_offsets.borrow().get(&page).copied(), Some((0.0, 700.0)));
}

/// #4069: `behavior` and `target` became live setters (`impl IntoValue<T>`),
/// which left the interpreter nothing to infer their serde type from, so the
/// crate stopped compiling. Both values still reach their builders.
#[test]
fn a_keyboard_behavior_and_a_link_target_reach_their_live_setters() {
    let screen = Definition::load(
        r#"{
  "format": 3, "kind": "screen", "name": "Form",
  "body": [
    { "id": "avoid", "c": "keyboard_avoiding_view", "props": { "behavior": {"choice": "Translate"} }, "children": [
      { "id": "docs", "c": "link", "props": { "url": {"text": "https://example.com"}, "target": {"choice": "NewTab"} }, "children": [
        { "id": "docs_text", "c": "text", "props": { "content": {"text": "Read the docs"} } } ] }
    ] }
  ]
}"#,
    )
    .expect("the form screen loads");
    let (html, _) = still_html(Revision::single("design/form.screen.json", screen, Some(brand())), BTreeMap::new());
    assert!(html.contains("target=\"_blank\""), "{html}");
    assert!(design_host::render::visible_text(&html).contains("Read the docs"), "{html}");
}
