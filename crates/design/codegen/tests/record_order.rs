//! A record's generated struct keeps the fields in declared order.

use std::collections::BTreeMap;

use design_codegen::v3::{generate_definition, Options, Project};
use design_model::v3::Definition;

/// Review finding 18: record fields came out sorted by name, so the struct,
/// and the studio's controls, didn't follow the definition.
#[test]
fn regression_review_18_a_record_struct_keeps_its_declared_field_order() {
    let def = Definition::load(
        r#"{"format": 3, "kind": "component", "name": "Crew",
            "props": [{"name": "people", "type": {"list": {"record": {"name": "text", "id": "text", "age": "number"}}}, "default": {"list": []}}],
            "body": [{"id": "r", "for": {"prop": "people"}, "as": "p", "key": {"item": "p", "field": "id"},
                      "body": [{"id": "t", "c": "text", "props": {"content": {"item": "p", "field": "name"}}}]}]}"#,
    )
    .expect("loads");
    let manifest = design_manifest::generate();
    let project = Project { manifest: &manifest, tokens: None, themes: &[], definitions: BTreeMap::new(), options: Options::default() };
    let out = generate_definition(&def, &project, &[]).expect("generates");
    let text = out.module.text;
    let at = |field: &str| text.find(&format!("pub {field}:")).unwrap_or_else(|| panic!("no {field} in {text}"));
    assert!(at("name") < at("id") && at("id") < at("age"), "{text}");
}
