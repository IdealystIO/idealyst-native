//! The check layers against a small vocabulary shaped like the host's.
//! The host's own tests check a model against the real idea-ui vocabulary.

use design_model::{apply, check, has_errors, outside_kit, Model, Node, Op, Tier, Value, Vocabulary};

fn vocab() -> Vocabulary {
    let text = r#"{"kind":"text"}"#;
    let opt_text = r#"{"kind":"optional","of":{"inner":{"kind":"text"},"example":null}}"#;
    let slot = r#"{"kind":"element","of":{"lazy":true}}"#;
    let opt_slot = r#"{"kind":"optional","of":{"inner":{"kind":"element","of":{"lazy":true}},"example":null}}"#;
    let handler = r#"{"kind":"handler"}"#;
    let field = |name: &str, ty: &str, control: &str, children: bool| {
        format!(r#"{{"name":"{name}","type":"{ty}","control":{control},"initial":{{"kind":"text","of":""}},"default":{{"kind":"text","of":""}},"children":{children}}}"#)
    };
    let comp = |path: &str, tier: &str, fields: Vec<String>, styles: &str| {
        let name = path.rsplit("::").next().unwrap();
        format!(r#"{{"path":"{path}","name":"{name}","module_path":"{}","tier":"{tier}","fields":[{}],"styles":{styles}}}"#, path.rsplit_once("::").unwrap().0, fields.join(","))
    };
    let components = [
        comp("idea_ui_layout::Page", "kit", vec![
            field("variant", "PageVariant", r#"{"kind":"choice","of":["Content","Table","Blank"]}"#, false),
            field("header", "OptionalSlot", opt_slot, false),
            field("body", "Slot", slot, false),
            field("children", "Vec<Element>", text, true),
        ], "null"),
        comp("idea_ui_layout::PageHeader", "kit", vec![
            field("title", "Reactive<String>", text, false),
            field("actions", "Vec<Action>", r#"{"kind":"list","of":{"item":{"kind":"group","of":[["label",{"kind":"text"}],["primary",{"kind":"bool"}]]}}}"#, false),
        ], "null"),
        comp("idea_ui::Stack", "kit", vec![
            field("gap", "StackGap", r#"{"kind":"choice","of":["Sm","Md","Lg"]}"#, false),
            field("children", "Vec<Element>", text, true),
        ], "null"),
        comp("idea_ui_layout::Section", "kit", vec![
            field("title", "Reactive<String>", text, false),
            field("children", "Vec<Element>", text, true),
        ], "null"),
        comp("idea_ui::Field", "kit", vec![
            field("label", "Reactive<Option<String>>", opt_text, false),
            field("value", "Signal<String>", text, false),
            field("error", "Reactive<Option<String>>", opt_text, false),
        ], "null"),
        comp("idea_ui::Button", "kit", vec![
            field("label", "Reactive<String>", text, false),
            field("on_click", "Handler", handler, false),
        ], r#"{"slot_styles":"ButtonSlotStyles","module_path":"idea_ui::button","slots":[{"name":"root","properties":["padding_top"]}]}"#),
        comp("demo::UsageChart", "project", vec![], "null"),
    ];
    let json = format!(
        r#"{{"format":1,"project":"demo","components":[{}],
            "tokens":[{{"path":"spacing.md","name":"spacing-md","value_type":"Length"}},{{"path":"colors.primary","name":"color-primary","value_type":"Color"}}],
            "style_properties":{{"padding_top":"Length","background":"Color"}}}}"#,
        components.join(",")
    );
    Vocabulary::parse(&json).unwrap()
}

fn settings() -> Model {
    Model::load(
        r#"{
        "format": 1, "kind": "screen", "name": "SettingsScreen",
        "state": [
            {"id": "display_name", "type": "String", "init": {"text": ""}},
            {"id": "confirm", "type": "bool", "init": {"bool": false}}
        ],
        "derived": [{"id": "name_error", "type": "Option<String>", "slot": "name_error"}],
        "handlers": [
            {"id": "save", "slot": "save_profile"},
            {"id": "ask", "do": [{"set": "confirm", "to": {"bool": true}}]},
            {"id": "saved", "do": [{"toast": "Saved"}]}
        ],
        "tree": {"id": "page", "c": "idea_ui_layout::Page", "props": {"variant": {"choice": "Content"}},
          "regions": {
            "header": {"id": "hdr", "c": "idea_ui_layout::PageHeader", "props": {
                "title": {"text": "Settings"},
                "actions": {"list": [{"record": "idea_ui_layout::Action", "label": {"text": "Save"}, "primary": {"bool": true}, "on_press": {"handler": "save"}}]}}},
            "body": {"id": "body", "c": "idea_ui::Stack", "props": {"gap": {"choice": "Lg"}}, "children": [
              {"id": "s1", "c": "idea_ui_layout::Section", "props": {"title": {"text": "Profile"}}, "children": [
                {"id": "f1", "c": "idea_ui::Field", "props": {"label": {"text": "Display name"}, "value": {"bind": "display_name"}, "error": {"read": "name_error"}}},
                {"id": "b1", "c": "idea_ui::Button", "props": {"label": {"text": "Delete"}, "on_click": {"handler": "ask"}},
                 "restyle": {"root": {"padding_top": {"token": "spacing.md"}}}}
              ]}
            ]}
          }}
    }"#,
    )
    .unwrap()
}

fn codes(model: &Model) -> Vec<String> {
    check(model, &vocab()).into_iter().map(|d| format!("{}@{}", d.code, d.node.unwrap_or_default())).collect()
}

#[test]
fn the_settings_screen_checks_clean() {
    let model = settings();
    let found = check(&model, &vocab());
    assert!(found.is_empty(), "{found:#?}");
    assert_eq!(Model::load(&model.save()).unwrap(), model, "a model saves and loads unchanged");
}

#[test]
fn schema_errors_name_the_node_and_what_was_wrong() {
    let bad = |op: Op| apply(&settings(), &[op]).unwrap();
    let m = bad(Op::Set { id: "b1".into(), prop: "colour".into(), value: Value::Text("red".into()) });
    assert_eq!(codes(&m), ["unknown-prop@b1"]);
    let m = bad(Op::Set { id: "body".into(), prop: "gap".into(), value: Value::Choice("Huge".into()) });
    let found = check(&m, &vocab());
    assert!(found[0].message.contains("Sm, Md, Lg"), "{found:?}");
    let m = bad(Op::Set { id: "page".into(), prop: "body".into(), value: Value::Text("x".into()) });
    assert_eq!(codes(&m), ["region-as-prop@page"]);
    let mut m = settings();
    m.tree.find_mut("b1").unwrap().c = Some("idea_ui::Buton".into());
    let found = check(&m, &vocab());
    assert!(found[0].message.contains("idea_ui::Button"), "suggests the near name: {found:?}");
}

#[test]
fn bindings_follow_the_props_capability_and_type() {
    let bad = |prop: &str, value: Value| codes(&apply(&settings(), &[Op::Set { id: "f1".into(), prop: prop.into(), value }]).unwrap());
    // `value` is two-way: a read is refused, a bind of the wrong type too.
    assert_eq!(bad("value", Value::Read("display_name".into())), ["bad-binding@f1"]);
    assert_eq!(bad("value", Value::Bind("confirm".into())), ["type-mismatch@f1"]);
    // `label` only follows: a bind is refused, a read of a String into an
    // Option<String> is a type mismatch.
    assert_eq!(bad("label", Value::Bind("display_name".into())), ["bad-binding@f1"]);
    assert_eq!(bad("label", Value::Read("display_name".into())), ["type-mismatch@f1"]);
    assert_eq!(bad("error", Value::Read("nope".into())), ["unknown-state@f1"]);
    let m = apply(&settings(), &[Op::Set { id: "b1".into(), prop: "on_click".into(), value: Value::Handler("nope".into()) }]).unwrap();
    assert_eq!(codes(&m), ["unknown-handler@b1"]);
}

#[test]
fn a_restyle_takes_tokens_of_the_propertys_kind() {
    let restyle = |slot: &str, property: &str, value: Value| {
        codes(&apply(&settings(), &[Op::Restyle { id: "b1".into(), slot: slot.into(), property: property.into(), value: Some(value) }]).unwrap())
    };
    assert_eq!(restyle("root", "padding_top", Value::Token("colors.primary".into())), ["token-kind@b1"]);
    assert_eq!(restyle("label", "padding_top", Value::Token("spacing.md".into())), ["restyle@b1"]);
    assert_eq!(restyle("root", "background", Value::Text("#f00".into())), ["restyle@b1"]);
}

#[test]
fn escape_tiers_are_off_until_the_file_switches_them_on() {
    let chart = Node::component("u1", "demo::UsageChart");
    let m = apply(&settings(), &[Op::Insert { parent: "s1".into(), region: None, index: None, otherwise: false, node: chart }]).unwrap();
    assert_eq!(codes(&m), ["palette@u1"]);
    let on = apply(&m, &[Op::SetFile { field: "palette".into(), value: serde_json::json!(["kit", "project"]) }]).unwrap();
    assert!(codes(&on).is_empty());
    assert_eq!(outside_kit(&on, &vocab()), [("u1".to_string(), Tier::Project)]);
}

#[test]
fn control_flow_needs_a_condition_and_a_keyed_list() {
    let m = apply(
        &settings(),
        &[
            Op::AddState { state: serde_json::from_value(serde_json::json!({"id": "tags", "type": "Vec<String>", "init": {"list": []}})).unwrap() },
            Op::Insert {
                parent: "s1".into(),
                region: None,
                index: None,
                otherwise: false,
                node: serde_json::from_value(serde_json::json!({"id": "loop", "for": "tags", "as": "tag", "children": [
                    {"id": "t", "c": "idea_ui_layout::Section", "props": {"title": {"read": "tag"}}}
                ]}))
                .unwrap(),
            },
            Op::Insert {
                parent: "s1".into(),
                region: None,
                index: None,
                otherwise: false,
                node: serde_json::from_value(serde_json::json!({"id": "when", "if": {"read": "display_name"}})).unwrap(),
            },
        ],
    )
    .unwrap();
    assert_eq!(codes(&m), ["unkeyed-for@loop", "bad-condition@when"]);
    assert!(has_errors(&check(&m, &vocab())));
}

/// `toast` is a closed action with a message and no state to check; one
/// without a message is an error, and it saves as `{"toast": "…"}`.
#[test]
fn a_toast_action_needs_a_message_and_round_trips() {
    let model = settings();
    let saved = model.handlers.iter().find(|h| h.id == "saved").unwrap();
    assert_eq!(saved.actions, [design_model::Action::Toast { toast: "Saved".into() }]);
    assert!(model.save().contains("\"toast\": \"Saved\""), "{}", model.save());
    let mut m = settings();
    m.handlers.iter_mut().find(|h| h.id == "saved").unwrap().actions = vec![design_model::Action::Toast { toast: " ".into() }];
    let found = check(&m, &vocab());
    assert!(found.iter().any(|d| d.code == "bad-action" && d.message.contains("needs a message")), "{found:#?}");
}
