//! Each rule fires on the shape it names and stays quiet on the settings
//! screen built by the kit's own rules.

use design_model::{apply, Model, Node, Op, Value, Vocabulary};

fn settings() -> Model {
    Model::load(include_str!("../../host/tests/fixtures/settings_kit.screen.json")).unwrap()
}

fn codes(m: &Model) -> Vec<String> {
    design_rules::rules(m, &Vocabulary::default()).into_iter().map(|d| format!("{}@{}", d.code, d.node.unwrap_or_default())).collect()
}

fn insert(parent: &str, node: Node) -> Op {
    Op::Insert { parent: parent.into(), region: None, index: None, otherwise: false, node }
}

#[test]
fn the_settings_screen_follows_every_rule() {
    assert!(codes(&settings()).is_empty(), "{:?}", codes(&settings()));
}

#[test]
fn a_second_filled_primary_in_a_view_warns() {
    let m = apply(&settings(), &[insert("s1", Node::component("go", "idea_ui::Button").with_prop("label", Value::Text("Go".into())))]).unwrap();
    assert_eq!(codes(&m), ["one-primary@page"]);
    // The dialog is its own view: a filled primary there is its one.
    let m = apply(&settings(), &[Op::Unset { id: "dlg-f".into(), prop: "tone".into() }]).unwrap();
    assert!(codes(&m).is_empty(), "the dialog's primary doesn't compete with the header's: {:?}", codes(&m));
}

#[test]
fn kit_rules_name_their_rule() {
    let scroller = Node::component("sv", "idea_ui::ScrollView");
    let m = apply(&settings(), &[insert("s1", scroller)]).unwrap();
    assert_eq!(codes(&m), ["one-scroller@sv"]);

    let m = apply(&settings(), &[insert("s1", Node::component("d2", "idea_ui_layout::Dialog"))]).unwrap();
    assert_eq!(codes(&m), ["overlays@d2"]);

    let mut m = settings();
    let actions = (0..4).map(|i| serde_json::json!({"record": "idea_ui_layout::Action", "label": {"text": format!("A{i}")}, "primary": {"bool": true}}));
    let list: Value = serde_json::from_value(serde_json::json!({"list": actions.collect::<Vec<_>>()})).unwrap();
    m.tree.regions.get_mut("header").unwrap().props.insert("actions".into(), list);
    let found = codes(&m);
    assert!(found.contains(&"header-actions@hdr".to_string()), "{found:?}");

    let m = apply(&settings(), &[Op::Unset { id: "f2".into(), prop: "label".into() }]).unwrap();
    assert_eq!(codes(&m), ["labelled-inputs@f2"]);
}
