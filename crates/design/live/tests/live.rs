//! A design model drawn live (`DesignView`) against the real kit, on the
//! in-process test host: the settings screen renders, its actions run, a
//! revision patches by node id and keeps state, nodes carry their ids, a
//! model that fails its check shows why, and the vocabulary the build
//! writes matches what the app can draw.
//!
//! The GPU twin of the first test is `tests/gpu.rs`.

use design_live::{DesignView, Palette};
use design_model::{Action, Model, Value, Vocabulary};
use host_mock::Harness;
use idea_ui::ToastHost;
use runtime_core::{signal, ui, Signal};
use runtime_scene::Realized;
use runtime_shared::accessibility::AccessibilityTraits;
use runtime_vocabulary::robot::{ElementKind, Query, Robot};
use runtime_vocabulary::ComponentSet;

fn vocab() -> Vocabulary {
    // Keep idea-ui-layout linked: its registrations are the kit.
    let _ = idea_ui_layout::PageVariant::Content;
    design_host::vocabulary::build("demo")
}

fn kit() -> ComponentSet {
    ComponentSet::crates(["idea_ui", "idea_ui_layout"])
}

fn settings() -> Model {
    Model::load(include_str!("../../host/tests/fixtures/settings_kit.screen.json")).expect("the fixture loads")
}

struct Mounted {
    h: Harness,
    model: Signal<Model>,
    _realized: Realized<host_mock::Node>,
}

fn mount(model: Model, palette: Palette) -> Mounted {
    host_mock::pump::install_scheduler();
    Robot::new().reset();
    let h = Harness::new();
    let (element, model) = h.world.enter(|| {
        idea_ui::install_idea_theme(idea_ui::light_theme());
        let model = signal(model);
        let read = model.read_only();
        (ui! { view { DesignView(model = read, palette = palette) ToastHost() } }, model)
    });
    let realized = h.mount(element);
    h.flush();
    Mounted { h, model, _realized: realized }
}

impl Mounted {
    fn shows(&self, text: &str) -> bool {
        self.h.ops().iter().any(|op| op.contains(text))
    }

    fn set_model(&self, next: Model) {
        self.h.world.enter(|| self.model.set(next));
        self.h.flush();
    }

    /// Click the node with model id `id`, as the Robot does: through the
    /// id the live view tagged it with.
    fn click(&self, id: &str) {
        let robot = Robot::new();
        let el = robot.find(Query::test_id(id)).unwrap_or_else(|| panic!("no node tagged {id:?}"));
        self.h.world.enter(|| robot.click(&el)).unwrap_or_else(|e| panic!("click {id}: {e:?}"));
        self.h.flush();
    }

    /// Press the switch with model id `id` (idea-ui's `Switch` is a
    /// pressable, not a native toggle).
    fn flip(&self, id: &str) {
        let robot = Robot::new();
        let inside = Query::test_id(id);
        let el = robot
            .find(Query::kind(ElementKind::Pressable).within(inside.clone()))
            .or_else(|| robot.find(inside))
            .unwrap_or_else(|| panic!("no node tagged {id:?}"));
        self.h.world.enter(|| robot.click(&el)).unwrap_or_else(|e| panic!("flip {id}: {e:?}"));
        self.h.flush();
    }

    fn checked(&self, label: &str) -> bool {
        let props = self.h.a11y_by_label(label).unwrap_or_else(|| panic!("no control labelled {label:?}"));
        props.traits.contains(AccessibilityTraits::CHECKED)
    }

    fn builds(&self, id: &str) -> usize {
        design_live::__last_walker().expect("a live view is mounted").builds(id)
    }
}

/// The want's "done when", on the test host: the fixture's settings screen
/// draws live with the real kit.
#[test]
fn live_renders_fixture_settings_screen() {
    let m = mount(settings(), Palette::new(kit(), vocab()));
    for want in ["Settings", "Profile", "Display name", "Notifications", "Product updates", "Delete workspace"] {
        assert!(m.shows(want), "{want} missing:\n{:#?}", m.h.ops());
    }
    assert!(!m.shows("Delete this workspace?"), "the dialog starts closed");
}

/// A `set` action runs on a press: the danger button opens the dialog.
#[test]
fn live_set_action_sets_state() {
    let m = mount(settings(), Palette::new(kit(), vocab()));
    m.h.clear_ops();
    m.click("del");
    assert!(m.shows("Delete this workspace?"), "ask_delete set confirm_delete: {:#?}", m.h.ops());
}

/// A `toggle` action flips its bool, and a `toast` pushes idea-ui's toast.
#[test]
fn live_toggle_action_flips_state() {
    let mut model = settings();
    let ask = model.handlers.iter_mut().find(|h| h.id == "ask_delete").unwrap();
    ask.actions = vec![Action::Toggle { toggle: "confirm_delete".into() }, Action::Toast { toast: "Asked".into() }];
    let m = mount(model, Palette::new(kit(), vocab()));
    m.click("del");
    assert!(m.shows("Delete this workspace?"), "toggled on: {:#?}", m.h.ops());
    assert!(m.shows("Asked"), "the toast shows: {:#?}", m.h.ops());
}

/// A new revision patches by node id: a switch the user flipped stays
/// flipped across an edit to another node, the edited node rebuilds and
/// the untouched one doesn't.
#[test]
fn live_revision_patch_keeps_untouched_state() {
    let m = mount(settings(), Palette::new(kit(), vocab()));
    assert!(m.checked("Product updates"), "starts on");
    m.flip("sw1");
    assert!(!m.checked("Product updates"), "flipped off by the user");
    let (switch_builds, header_builds) = (m.builds("sw1"), m.builds("hdr"));
    assert!(switch_builds > 0 && header_builds > 0);

    let edited = design_model::apply(
        &m.model.with_untracked(Model::clone),
        &[design_model::Op::Set { id: "hdr".into(), prop: "title".into(), value: Value::Text("Preferences".into()) }],
    )
    .unwrap();
    m.set_model(edited);
    assert!(m.shows("Preferences"), "the edit shows: {:#?}", m.h.ops());
    assert!(!m.checked("Product updates"), "the flipped switch kept its state");
    assert_eq!(m.builds("sw1"), switch_builds, "the untouched switch was not rebuilt");
    assert_eq!(m.builds("hdr"), header_builds + 1, "the edited header was");
}

/// Each component node's first element carries its model id.
#[test]
fn live_nodes_tagged_with_model_ids() {
    let _m = mount(settings(), Palette::new(kit(), vocab()));
    let robot = Robot::new();
    for id in ["page", "hdr", "s1", "f1", "sw1", "del"] {
        assert!(robot.find(Query::test_id(id)).is_some(), "node `{id}` is findable by its id");
    }
    let del = robot.find(Query::test_id("del")).unwrap();
    assert!(robot.find(Query::label("Delete workspace").within(Query::test_id("del"))).is_some() || del.label.as_deref() == Some("Delete workspace"));
}

/// A model naming a component outside the palette shows the check's
/// errors in place and builds nothing; a fixed revision then draws.
#[test]
fn live_invalid_model_shows_check_errors() {
    let m = mount(settings(), Palette::new(ComponentSet::crates(["idea_ui"]), vocab()));
    assert!(m.shows("idea_ui_layout::Page"), "the unknown component is named: {:#?}", m.h.ops());
    assert!(!m.shows("Product updates"), "nothing was built");
    assert!(Robot::new().find(Query::test_id("design-live-problems")).is_some());
}

/// A revision over the node limit is refused in place rather than built.
#[test]
fn live_refuses_a_model_over_the_limits() {
    let m = mount(settings(), Palette::new(kit(), vocab()));
    let mut deep = m.model.with_untracked(Model::clone);
    let mut node = deep.tree.find("del").unwrap().clone();
    for i in 0..design_live::MAX_DEPTH {
        node = design_model::Node {
            id: format!("wrap{i}"),
            c: Some("idea_ui::Stack".into()),
            children: vec![node],
            ..Default::default()
        };
    }
    deep.tree.find_mut("s4").unwrap().children = vec![node];
    m.set_model(deep);
    assert!(m.shows("nests"), "the depth limit is named: {:#?}", m.h.ops());
}

/// The vocabulary the build writes and the components the app links
/// agree: every palette component has a preview builder here, with the
/// same fields under the same controls, so the daemon can't accept a
/// model the app can't draw.
#[test]
fn vocabulary_json_matches_live_palette() {
    let palette = Palette::new(kit(), vocab());
    let world = runtime_world::World::new();
    let json = serde_json::to_string(palette.vocabulary()).unwrap();
    let parsed = Vocabulary::parse(&json).expect("the JSON parses back");
    assert!(parsed.components.len() > 20, "{}", parsed.components.len());
    for spec in &parsed.components {
        let preview = world.enter(|| {
            runtime_core::previews::preview_fn(&spec.module_path, &spec.name).unwrap_or_else(|| panic!("{}: no preview builder linked", spec.path))()
        });
        for field in &spec.fields {
            let live = preview.fields.iter().find(|f| f.name == field.name).unwrap_or_else(|| panic!("{}.{}: not a field here", spec.path, field.name));
            let control = serde_json::to_value(&live.control).unwrap();
            assert_eq!(control, serde_json::to_value(&field.control).unwrap(), "{}.{}", spec.path, field.name);
        }
    }
}
