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
use design_model::{check, Model, Vocabulary};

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
    assert!(flow.field("steps").is_some(), "Flow lists its steps: {:?}", flow.fields.iter().map(|f| &f.name).collect::<Vec<_>>());
    let radio = v.component("idea_ui::RadioGroup").expect("the kit's RadioGroup");
    assert!(radio.field("options").is_some(), "RadioGroup lists its options");

    let model = setup();
    let found = check(&model, &v);
    assert!(found.is_empty(), "{found:#?}");

    let out = design_codegen::generate(&model, &v, &Host(v.clone()), "design/setup.screen.json").expect("it generates");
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

    let request = RenderRequest { width: 1280.0, height: 900.0, theme: ThemeChoice::App, state: BTreeMap::new() };
    let page = design_host::render(&model, &v, design_fixture::brand::install, &request).unwrap_or_else(|e| panic!("{e:?}"));
    for want in ["Workspace", "Plan", "Team", "Pro", "Monthly", "Yearly"] {
        assert!(page.text.contains(want), "{want} drawn:\n{}", page.text);
    }
}
