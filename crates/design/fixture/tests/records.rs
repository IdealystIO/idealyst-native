//! A model sets a list of value-type records on a kit component: a
//! `Flow`'s steps, and a `RadioGroup`'s, a `Select`'s and a
//! `SegmentedControl`'s options.
//!
//! REGRESSION (#3345, design-mcp challenge suite, design-setup):
//! `FlowStep` and `RadioOption` had no `PropControl`, so `Flow.steps` and
//! `RadioGroup.options` had no preview field and the check answered "Flow
//! has no prop steps". Both design-arm runs gave up on the model and
//! hand-wrote the screen.

use std::collections::BTreeMap;

use design_host::render::{RenderRequest, ThemeChoice};
use design_model::spell::{SpellItem, Spelled};
use design_model::{Model, Vocabulary, check};

fn vocab() -> Vocabulary {
    let mut v = design_host::vocabulary::build("design_fixture");
    design_host::exports::fill(&mut v, std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
    v
}

struct Host(Vocabulary);

impl design_codegen::Speller for Host {
    fn spell(&self, items: &[SpellItem]) -> Result<Vec<Spelled>, String> {
        design_host::spell::spell(&self.0, items)
    }
}

fn setup() -> Model {
    Model::load(
        r#"{
        "format": 1, "kind": "screen", "name": "SetupScreen",
        "state": [{"id": "plan", "type": "String", "init": {"text": "team"}}],
        "tree": {"id": "flow", "c": "idea_ui_layout::Flow",
          "props": {
            "steps": {"list": [
              {"record": "idea_ui_layout::FlowStep", "title": {"text": "Workspace"}, "subtitle": {"text": "Name it"}},
              {"record": "idea_ui_layout::FlowStep", "title": {"text": "Plan"}, "optional": {"bool": true}}
            ]},
            "current": {"number": 1}
          },
          "regions": {
            "header": {"id": "head", "c": "idea_ui::Typography", "props": {"content": {"text": "Set up"}}},
            "body": {"id": "pick", "c": "idea_ui::RadioGroup", "props": {
              "value": {"bind": "plan"},
              "options": {"list": [
                {"record": "idea_ui::RadioOption", "id": {"text": "team"}, "label": {"text": "Team"}},
                {"record": "idea_ui::RadioOption", "id": {"text": "pro"}, "label": {"text": "Pro"}}
              ]}
            }},
            "actions": {"id": "acts", "c": "idea_ui::Stack", "children": [
              {"id": "size", "c": "idea_ui::Select", "props": {
                "value": {"bind": "plan"},
                "options": {"list": [
                  {"record": "idea_ui::SelectOption", "id": {"text": "s"}, "label": {"text": "Small"}, "description": {"text": "Up to 5"}},
                  {"record": "idea_ui::SelectOption", "id": {"text": "l"}, "label": {"text": "Large"}}
                ]}
              }},
              {"id": "span", "c": "idea_ui::SegmentedControl", "props": {
                "value": {"read": "plan"},
                "options": {"list": [
                  {"record": "idea_ui::SegmentOption", "id": {"text": "month"}, "label": {"text": "Monthly"}},
                  {"record": "idea_ui::SegmentOption", "id": {"text": "year"}, "label": {"text": "Yearly"}}
                ]}
              }},
              {"id": "next", "c": "idea_ui::Button", "props": {"label": {"text": "Continue"}}}
            ]}
          }}
    }"#,
    )
    .expect("the model loads")
}

#[test]
fn regression_a_model_sets_a_flows_steps_and_a_radio_groups_options() {
    let v = vocab();
    let flow = v.component("idea_ui_layout::Flow").expect("the kit's Flow");
    assert!(
        flow.field("steps").is_some(),
        "Flow lists its steps: {:?}",
        flow.fields.iter().map(|f| &f.name).collect::<Vec<_>>()
    );
    let radio = v
        .component("idea_ui::RadioGroup")
        .expect("the kit's RadioGroup");
    assert!(
        radio.field("options").is_some(),
        "RadioGroup lists its options"
    );

    let model = setup();
    let found = check(&model, &v);
    assert!(found.is_empty(), "{found:#?}");

    let out = design_codegen::generate(&model, &v, &Host(v.clone()), "design/setup.screen.json")
        .expect("it generates");
    for want in [
        r#"FlowStep::new("Workspace").subtitle("Name it")"#,
        r#"FlowStep::new("Plan").optional()"#,
        r#"RadioOption::new("team", "Team")"#,
        r#"RadioOption::new("pro", "Pro")"#,
        r#"SelectOption::new("s", "Small").with_description("Up to 5")"#,
        r#"SegmentOption::new("year", "Yearly")"#,
    ] {
        assert!(out.module.contains(want), "{want} in:\n{}", out.module);
    }

    let request = RenderRequest {
        width: 1280.0,
        height: 900.0,
        theme: ThemeChoice::App,
        state: BTreeMap::new(),
    };
    let page = design_host::render(&model, &v, design_fixture::brand::install, &request)
        .unwrap_or_else(|e| panic!("{e:?}"));
    for want in ["Workspace", "Plan", "Team", "Pro", "Monthly", "Yearly"] {
        assert!(page.text.contains(want), "{want} drawn:\n{}", page.text);
    }
}

#[test]
fn bounded_layouts_check_generate_and_preview() {
    use design_model::{Layout, ModelKind, Node, Value, scaffold};

    let v = vocab();
    for (layout, name, file) in [
        ("split_nav", "ProjectsScreen", "projects"),
        ("split_detail", "DetailScreen", "detail"),
        ("inspector", "InspectorScreen", "inspector"),
        ("flow", "SetupScreen", "setup"),
    ] {
        let mut model = scaffold(ModelKind::Screen, name, Layout::parse(layout).unwrap()).unwrap();
        let body = model.tree.regions.get_mut("body").unwrap();
        if layout == "flow" {
            let wizard = setup();
            body.props = wizard.tree.props;
            body.regions
                .insert("body".into(), wizard.tree.regions["body"].clone());
            model.state = wizard.state;
        } else {
            for (id, text) in [("first", "Projects"), ("second", "Overview")] {
                let label = Node::component(&format!("{id}_label"), "idea_ui::Typography")
                    .with_prop("content", Value::Text(text.into()));
                body.regions.get_mut(id).unwrap().children.push(label);
            }
        }
        let diagnostics = check(&model, &v);
        assert!(diagnostics.is_empty(), "{layout}: {diagnostics:#?}");
        let warnings = design_rules::rules(&model, &v);
        assert!(warnings.is_empty(), "{layout}: {warnings:#?}");
        let path = format!("design/{file}.screen.json");
        let out = design_codegen::generate(&model, &v, &Host(v.clone()), &path).unwrap();
        let module = format!("src/design/{file}_screen.rs");
        if std::env::var_os("DESIGN_FIXTURE_WRITE").is_some() {
            std::fs::write(&path, model.save()).unwrap();
            std::fs::write(&module, &out.module).unwrap();
        }
        assert_eq!(std::fs::read_to_string(path).unwrap(), model.save());
        assert_eq!(std::fs::read_to_string(module).unwrap(), out.module);
        for width in [390.0, 1280.0] {
            let request = RenderRequest {
                width,
                height: 900.0,
                theme: ThemeChoice::App,
                state: BTreeMap::new(),
            };
            let page =
                design_host::render(&model, &v, design_fixture::brand::install, &request).unwrap();
            assert!(
                page.text
                    .contains(if layout == "flow" { "Team" } else { "Projects" }),
                "{layout}: {}",
                page.text
            );
            let html = std::thread::Builder::new()
                .stack_size(32 << 20)
                .spawn(move || {
                    backend_ssr::newcore::render_path_with(
                        "/",
                        |_| {},
                        move || {
                            use design_fixture::design::*;
                            runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(
                                width, 900.0,
                            ));
                            design_fixture::brand::install();
                            match layout {
                                "flow" => runtime_core::ui! { setup_screen::SetupScreen() },
                                "split_nav" => {
                                    runtime_core::ui! { projects_screen::ProjectsScreen() }
                                }
                                "split_detail" => {
                                    runtime_core::ui! { detail_screen::DetailScreen() }
                                }
                                "inspector" => {
                                    runtime_core::ui! { inspector_screen::InspectorScreen() }
                                }
                                _ => unreachable!(),
                            }
                        },
                    )
                    .html
                })
                .unwrap()
                .join()
                .unwrap();
            let text = design_host::render::visible_text(&html);
            assert!(
                text.split_whitespace().eq(page.text.split_whitespace()),
                "{layout} at {width}: {text} vs {}",
                page.text
            );
        }
        model
            .tree
            .props
            .insert("variant".into(), Value::Choice("Content".into()));
        assert!(!design_rules::rules(&model, &v).is_empty());
    }
}
