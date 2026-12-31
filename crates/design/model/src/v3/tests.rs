//! Format-3 tests. T-2 of docs/specs/3868-design-primitives.md: the check
//! rejects each pass-1 violation with its reason. The theme's own checks
//! (a missing mode value among them) are tested with the theme module.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use design_manifest::Manifest;
use serde_json::{json, Value as Json};

use super::*;
use crate::check::{Diagnostic, Severity};

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

/// A project with the spec's example token set, one tone group, one
/// registered action, a few components and an app with two routes.
#[derive(Default)]
struct Stub {
    defs: BTreeMap<String, Definition>,
}

impl Scope for Stub {
    fn token_kind(&self, name: &str) -> Option<String> {
        let colors = ["color-surface", "color-text", "color-primary", "color-on-primary", "color-danger"];
        let lengths = ["spacing-xs", "spacing-sm", "spacing-md", "radius-pill", "type-body-size"];
        let tones = ["intent-primary-solid-bg", "intent-danger-solid-bg", "intent-primary-solid-fg", "intent-danger-solid-fg"];
        if colors.contains(&name) || tones.contains(&name) {
            Some("color".into())
        } else if lengths.contains(&name) {
            Some("length".into())
        } else if name == "type-body-line" {
            Some("number".into())
        } else {
            None
        }
    }

    fn tone_group(&self, group: &str) -> Option<ToneGroup> {
        (group == "intent").then(|| ToneGroup {
            members: vec!["primary".into(), "danger".into()],
            tokens: vec!["solid-bg".into(), "solid-fg".into(), "hover-bg".into()],
        })
    }

    fn definition(&self, path: &str) -> Option<&Definition> {
        self.defs.get(path)
    }

    fn native(&self, path: &str) -> Option<Vec<String>> {
        match path {
            "idea_ui::Tooltip" => Some(vec!["label".into()]),
            "idea_ui::Pad" => Some(vec!["on_move".into(), "on_grab".into()]),
            _ => None,
        }
    }

    fn action(&self, name: &str) -> Option<Vec<PropType>> {
        (name == "toast.show").then(|| vec![PropType::Text])
    }

    fn function(&self, path: &str) -> Option<Vec<PropType>> {
        (path == "app::actions::save").then(|| vec![PropType::Text, PropType::Number])
    }

    fn route(&self, id: &str) -> Option<bool> {
        Some(["home", "settings"].contains(&id))
    }

    fn definitions(&self) -> Vec<&Definition> {
        self.defs.values().collect()
    }

    fn native_event(&self, path: &str, prop: &str) -> Option<Vec<Option<PropType>>> {
        (path == "idea_ui::Pad" && prop == "on_move").then(|| vec![Some(PropType::Number), Some(PropType::Number)])
    }

    fn number_types(&self, callee: &str) -> Vec<String> {
        match callee {
            "app::actions::save" => vec![String::new(), "u32".into()],
            _ => Vec::new(),
        }
    }
}

/// The spec's Badge (§5.10), verbatim. Kept as text: `serde_json::Value`
/// sorts object keys, and the sheet-order test needs document order.
const BADGE: &str = r#"{
      "format": 3, "kind": "component", "name": "Badge",
      "doc": "A small status or count pill.",
      "props": [
        { "name": "label", "type": "text", "default": {"text": ""}, "label": true },
        { "name": "tone", "type": {"choice": ["neutral", "primary", "danger"]}, "default": {"choice": "neutral"} },
        { "name": "icon", "type": "icon", "optional": true },
        { "name": "on_remove", "type": {"event": []}, "optional": true },
        { "name": "remove_label", "type": "text", "default": {"text": "Remove"}, "label": true }
      ],
      "sheets": {
        "root":  { "base": { "flex_direction": {"choice": "Row"}, "align_items": {"choice": "Center"},
                             "gap": {"token": "spacing-xs"}, "padding_left": {"token": "spacing-sm"},
                             "padding_right": {"token": "spacing-sm"},
                             "border_top_left_radius": {"token": "radius-pill"}, "border_top_right_radius": {"token": "radius-pill"},
                             "border_bottom_left_radius": {"token": "radius-pill"}, "border_bottom_right_radius": {"token": "radius-pill"} },
                   "axes": { "tone": { "default": "neutral", "arms": {
                     "neutral": { "background": {"token": "color-surface"}, "color": {"token": "color-text"} },
                     "primary": { "background": {"token": "color-primary"}, "color": {"token": "color-on-primary"} },
                     "danger":  { "background": {"token": "color-danger"},  "color": {"token": "color-on-primary"} } } } } },
        "label": { "base": { "font_size": {"token": "type-body-size"}, "font_weight": {"choice": "SemiBold"} } },
        "close": { "base": { "opacity": {"number": 0.65}, "cursor": {"choice": "Pointer"} },
                   "states": { "hovered": { "opacity": {"number": 1} } } }
      },
      "body": [
        { "id": "root", "c": "view", "props": { "style": {"sheet": "root", "axes": {"tone": {"prop": "tone"}}} },
          "children": [
            { "id": "icon_if", "if": {"is_set": {"prop": "icon"}}, "then": [
              { "id": "icon", "c": "icon", "props": { "data": {"prop": "icon"}, "size": {"number": 14} } } ] },
            { "id": "label", "c": "text", "props": { "style": {"sheet": "label"}, "content": {"prop": "label"} } },
            { "id": "remove_if", "if": {"is_set": {"prop": "on_remove"}}, "then": [
              { "id": "remove", "c": "pressable",
                "props": { "style": {"sheet": "close"}, "a11y_label": {"prop": "remove_label"},
                           "on_click": {"emit": "on_remove"} },
                "children": [ { "id": "remove_icon", "c": "icon", "props": { "data": {"icon": "lucide::x"}, "size": {"number": 12} } } ] } ] }
          ] }
      ]
    }"#;

fn badge_json() -> Json {
    serde_json::from_str(BADGE).unwrap()
}

fn badge() -> Definition {
    Definition::load(BADGE).expect("the spec's Badge parses")
}

fn run(def: &Definition) -> Vec<Diagnostic> {
    check(def, manifest(), &Stub::default())
}

fn errors(def: &Definition) -> Vec<Diagnostic> {
    run(def).into_iter().filter(|d| d.severity == Severity::Error).collect()
}

/// The error codes `def` gets.
fn codes(def: &Definition) -> Vec<String> {
    errors(def).into_iter().map(|d| d.code).collect()
}

/// `def` has an error with `code` whose message contains `text`.
#[track_caller]
fn refused(def: &Definition, code: &str, text: &str) {
    let errs = errors(def);
    assert!(
        errs.iter().any(|d| d.code == code && d.message.contains(text)),
        "expected `{code}` containing {text:?}, got {errs:#?}"
    );
}

/// `def` after editing its JSON.
fn edit(f: impl FnOnce(&mut Json)) -> Definition {
    let mut j = badge_json();
    f(&mut j);
    Definition::load(&j.to_string()).unwrap()
}

#[test]
fn the_spec_badge_passes_and_saves_back_unchanged() {
    let def = badge();
    assert_eq!(errors(&def), Vec::<Diagnostic>::new());
    let saved: Json = serde_json::from_str(&def.save()).unwrap();
    assert_eq!(saved, badge_json());
    // Sheet and axis order survive a save.
    let again = Definition::load(&def.save()).unwrap();
    assert_eq!(again.sheets.keys().collect::<Vec<_>>(), ["root", "label", "close"]);
    assert_eq!(again, def);
}

// ---- T-2: pass-1 limits -------------------------------------------------

#[test]
fn state_is_refused_as_needing_signals() {
    let def = edit(|j| j["state"] = json!([{"id": "open", "type": "bool", "init": {"bool": false}}]));
    refused(&def, "needs-signals", NEEDS_SIGNALS);
}

#[test]
fn derived_is_refused_as_needing_signals() {
    let def = edit(|j| j["derived"] = json!([{"id": "n", "type": "number", "expr": {"number": 1}}]));
    refused(&def, "needs-signals", NEEDS_SIGNALS);
}

#[test]
fn reserved_reads_actions_and_operators_are_refused() {
    let def = edit(|j| j["body"][0]["children"][1]["props"]["content"] = json!({"state": "label"}));
    refused(&def, "needs-signals", NEEDS_SIGNALS);
    let def = edit(|j| j["body"][0]["children"][2]["then"][0]["props"]["on_click"] = json!({"toggle": "open"}));
    refused(&def, "needs-signals", "`toggle`");
    let def = edit(|j| j["body"][0]["children"][1]["props"]["content"] = json!({"op": "date.format", "args": []}));
    refused(&def, "needs-signals", "operator `date.format`");
}

#[test]
fn an_unknown_action_is_refused() {
    let def = edit(|j| j["body"][0]["children"][2]["then"][0]["props"]["on_click"] = json!({"action": "camera.capture"}));
    refused(&def, "unknown-action", "unknown action");
    // A known one must be listed in `uses`.
    let def = edit(|j| {
        j["body"][0]["children"][2]["then"][0]["props"]["on_click"] = json!({"action": "toast.show", "args": [{"prop": "label"}]})
    });
    refused(&def, "uses", "toast.show");
    let mut ok = def.clone();
    ok.uses = used_actions(&def);
    assert_eq!(codes(&ok), Vec::<String>::new());
}

#[test]
fn a_bad_token_is_refused() {
    let def = edit(|j| j["sheets"]["root"]["base"]["gap"] = json!({"token": "spacing-huge"}));
    refused(&def, "unknown-token", "spacing-huge");
    // Right name, wrong kind: a colour token on a length property.
    let def = edit(|j| j["sheets"]["root"]["base"]["gap"] = json!({"token": "color-text"}));
    refused(&def, "token-kind", "color token");
}

/// A tone prop and a sheet reading tone templates.
fn toned(template: &str) -> Definition {
    edit(|j| {
        j["props"].as_array_mut().unwrap().push(json!({"name": "intent", "type": {"tone": "intent"}, "default": {"tone": "primary"}}));
        j["sheets"]["root"]["base"]["background"] = json!({"token": template});
    })
}

#[test]
fn tone_templates_resolve_for_every_member_or_are_refused() {
    assert_eq!(codes(&toned("intent-{intent}-solid-bg")), Vec::<String>::new());
    // `hover-bg` is a group token, but no member defines it here.
    refused(&toned("intent-{intent}-hover-bg"), "unresolved-template", "tone `primary`");
    // Not a token of the group at all.
    refused(&toned("intent-{intent}-glow"), "unresolved-template", "not one of the `intent` group's tokens");
    // The hole names a prop that isn't a tone.
    refused(&toned("intent-{label}-solid-bg"), "unresolved-template", "not a tone prop");
    // The hole must follow the group name.
    refused(&toned("color-{intent}-solid-bg"), "unresolved-template", "must read");
}

// ---- schema -------------------------------------------------------------

#[test]
fn primitives_and_props_come_from_the_manifest() {
    let def = edit(|j| j["body"][0]["c"] = json!("frame"));
    refused(&def, "unknown-primitive", "frame");
    let def = edit(|j| j["body"][0]["children"][1]["c"] = json!("graphics"));
    refused(&def, "refused-primitive", "GPU surface");
    let def = edit(|j| j["body"][0]["props"]["on_touch"] = json!({"emit": "on_remove"}));
    refused(&def, "not-data-prop", "returns a value");
    let def = edit(|j| j["body"][0]["props"]["wobble"] = json!({"bool": true}));
    refused(&def, "unknown-prop", "wobble");
    let def = edit(|j| j["body"][0]["props"]["test_id"] = json!({"text": "x"}));
    refused(&def, "generated-prop", "node id");
    // The one value it takes is the caller's own: an optional text prop.
    let given = |ty: Json, optional: bool| {
        edit(|j| {
            j["props"].as_array_mut().unwrap().push(json!({"name": "test_id", "type": ty, "optional": optional}));
            j["body"][0]["props"]["test_id"] = json!({"prop": "test_id"});
        })
    };
    assert_eq!(codes(&given(json!("text"), true)), Vec::<String>::new());
    refused(&given(json!("text"), false), "generated-prop", "optional text prop");
    refused(&given(json!("bool"), true), "generated-prop", "optional text prop");
    // A choice prop takes one of the framework enum's variants.
    let def = edit(|j| j["body"][0]["children"][1]["c"] = json!("scroll_view"));
    let mut def = def;
    def.find_mut("label").unwrap().props = BTreeMap::from([("axis".into(), json!({"choice": "Diagonal"}))]);
    refused(&def, "choice-key", "Diagonal");
    def.find_mut("label").unwrap().props = BTreeMap::from([("axis".into(), json!({"choice": "Horizontal"}))]);
    assert_eq!(codes(&def), Vec::<String>::new());
}

#[test]
fn style_values_are_checked_against_the_framework_types() {
    let def = edit(|j| j["sheets"]["root"]["base"]["flex_direction"] = json!({"choice": "Sideways"}));
    refused(&def, "style-value", "Sideways");
    let def = edit(|j| j["sheets"]["root"]["base"]["wiggle"] = json!({"px": 1}));
    refused(&def, "unknown-style-property", "wiggle");
    let def = edit(|j| j["sheets"]["root"]["base"]["width"] = json!({"furlongs": 3}));
    refused(&def, "style-value", "furlongs");
    let def = edit(|j| j["sheets"]["root"]["states"] = json!({"wiggled": {}}));
    refused(&def, "unknown-state", "wiggled");
    let def = edit(|j| j["sheets"]["root"]["breakpoints"] = json!({"huge": {}}));
    refused(&def, "unknown-breakpoint", "huge");
    let def = edit(|j| j["sheets"]["root"]["axes"]["tone"]["default"] = json!("loud"));
    refused(&def, "unknown-arm", "loud");
    // Raw values pass (D-11), with the theme-only advice as a warning.
    let def = edit(|j| {
        j["sheets"]["root"]["base"]["background"] = json!({"color": "#FF0000"});
        j["sheets"]["root"]["base"]["padding_left"] = json!({"px": 12});
        j["sheets"]["root"]["base"]["width"] = json!({"percent": 50});
        j["sheets"]["root"]["base"]["grid_template_columns"] = json!([{"fr": 1}, {"minmax": [{"px": 100}, {"fr": 2}]}, {"auto": true}]);
    });
    assert_eq!(codes(&def), Vec::<String>::new());
    let warnings: Vec<String> = run(&def).into_iter().filter(|d| d.severity == Severity::Warning).map(|d| d.code).collect();
    assert_eq!(warnings, ["theme-only", "theme-only"]);
}

#[test]
fn transitions_take_the_framework_transition_shape() {
    let shape = manifest().style_property("background_transition").unwrap().value.clone();
    // Build a valid transition from the traced shape's fields, so the test
    // follows the framework's `Transition` type.
    let design_manifest::Shape::Named { name } = shape else { panic!("{shape:?}") };
    let Some(design_manifest::TypeSchema::Struct { fields }) = manifest().types.get(&name) else { panic!() };
    assert!(fields.iter().any(|f| f.name == "duration_ms"), "{fields:?}");
    let def = edit(|j| j["sheets"]["close"]["transitions"] = json!({"opacity": {"duration_ms": 150, "easing": {"ease_out": true}}}));
    assert_eq!(codes(&def), Vec::<String>::new(), "{:#?}", errors(&def));
    let def = edit(|j| j["sheets"]["close"]["transitions"] = json!({"wobble": {"duration_ms": 150}}));
    refused(&def, "unknown-transition", "wobble");
}

#[test]
fn shorthands_are_stored_expanded() {
    let def = edit(|j| {
        let base = j["sheets"]["root"]["base"].as_object_mut().unwrap();
        base.retain(|k, _| !k.starts_with("border_") && !k.starts_with("padding"));
        base.insert("border_radius".into(), json!({"token": "radius-pill"}));
        base.insert("padding_horizontal".into(), json!({"token": "spacing-sm"}));
    });
    let base = &def.sheets.get("root").unwrap().base;
    assert!(!base.contains_key("border_radius") && !base.contains_key("padding_horizontal"));
    assert_eq!(base["border_bottom_right_radius"], json!({"token": "radius-pill"}));
    assert_eq!(base["padding_left"], json!({"token": "spacing-sm"}));
    assert_eq!(codes(&def), Vec::<String>::new());
}

#[test]
fn breakpoints_inside_an_arm_follow_the_manifest_and_dont_nest() {
    let arm = |inner: Json| {
        edit(move |j| j["sheets"]["root"]["axes"]["tone"]["arms"]["primary"]["breakpoints"] = json!({"lg": inner}))
    };
    let ok = arm(json!({"padding_left": {"token": "spacing-md"}}));
    if manifest().features.arm_breakpoints {
        assert_eq!(codes(&ok), Vec::<String>::new());
    } else {
        refused(&ok, "arm-breakpoints-unavailable", "#3861");
    }
    let nested = arm(json!({"breakpoints": {"xl": {}}}));
    refused(&nested, "nested-breakpoints", "breakpoints of its own");
    // With the feature off, the manifest's flag refuses the key.
    let mut m = manifest().clone();
    m.features.arm_breakpoints = false;
    let diags = check(&ok, &m, &Stub::default());
    assert!(diags.iter().any(|d| d.code == "arm-breakpoints-unavailable"), "{diags:#?}");
}

// ---- expressions and bindings ------------------------------------------

#[test]
fn expressions_type_check_against_props() {
    let def = edit(|j| j["body"][0]["children"][1]["props"]["content"] = json!({"prop": "tone"}));
    refused(&def, "type-mismatch", "expected a text");
    let def = edit(|j| j["body"][0]["children"][0]["if"] = json!({"eq": [{"prop": "tone"}, {"prop": "label"}]}));
    refused(&def, "type-mismatch", "can't compare");
    let def = edit(|j| j["body"][0]["children"][0]["if"] = json!({"eq": [{"prop": "tone"}, {"choice": "loud"}]}));
    refused(&def, "choice-key", "loud");
    let def = edit(|j| j["body"][0]["children"][0]["if"] = json!({"is_set": {"prop": "label"}}));
    refused(&def, "type-mismatch", "optional");
    let def = edit(|j| j["body"][0]["children"][1]["props"]["content"] = json!({"select": [{"is_set": {"prop": "icon"}}, {"text": "a"}, {"number": 1}]}));
    refused(&def, "type-mismatch", "expected a text, got a number");
    let def = edit(|j| j["body"][0]["children"][0]["if"] = json!({"eq": [{"select": [{"is_set": {"prop": "icon"}}, {"text": "a"}, {"number": 1}]}, {"text": "a"}]}));
    refused(&def, "type-mismatch", "branches differ");
    let def = edit(|j| j["body"][0]["children"][1]["props"]["content"] = json!({"prop": "nope"}));
    refused(&def, "unknown-prop-read", "nope");
    let def = edit(|j| j["body"][0]["children"][1]["props"]["content"] = json!({"arg": 0}));
    refused(&def, "arg-outside-action", "inside an action");
}

#[test]
fn an_axis_takes_choices_within_its_arms_or_a_bool_for_on_off() {
    let def = edit(|j| j["body"][0]["props"]["style"]["axes"]["tone"] = json!({"select": [{"is_set": {"prop": "icon"}}, {"choice": "primary"}, {"choice": "loud"}]}));
    refused(&def, "choice-key", "loud");
    let def = edit(|j| j["body"][0]["props"]["style"]["axes"]["tone"] = json!({"is_set": {"prop": "icon"}}));
    refused(&def, "axis-type", "on/off");
    let def = edit(|j| j["body"][0]["props"]["style"]["axes"]["size"] = json!({"prop": "tone"}));
    refused(&def, "unknown-axis", "size");
    let def = edit(|j| j["body"][0]["props"]["style"]["sheet"] = json!("nowhere"));
    refused(&def, "unknown-sheet", "nowhere");
}

#[test]
fn events_emit_declared_events_with_matching_args() {
    let def = edit(|j| j["body"][0]["children"][2]["then"][0]["props"]["on_click"] = json!({"emit": "on_close"}));
    refused(&def, "unknown-event", "on_close");
    let def = edit(|j| j["body"][0]["children"][2]["then"][0]["props"]["on_click"] = json!({"emit": "on_remove", "args": [{"bool": true}]}));
    refused(&def, "emit-args", "takes 0");
    let def = edit(|j| j["body"][0]["children"][2]["then"][0]["props"]["on_click"] = json!([{"emit": "on_remove"}, {"navigate": "settings"}]));
    assert_eq!(codes(&def), Vec::<String>::new());
    let def = edit(|j| j["body"][0]["children"][2]["then"][0]["props"]["on_click"] = json!({"navigate": "nowhere"}));
    refused(&def, "unknown-route", "nowhere");
}

/// A definition with a toggle, whose `on_change` runs `action`, and with
/// `events` beside its `id` prop.
fn toggled(events: Json, action: Json) -> Definition {
    let mut props = vec![json!({"name": "id", "type": "text"})];
    props.extend(events.as_array().unwrap().iter().cloned());
    Definition::load(
        &json!({
            "format": 3, "kind": "component", "name": "Row", "props": props,
            "body": [{"id": "t", "c": "toggle", "props": {"value": {"bool": false}, "on_change": action}}]
        })
        .to_string(),
    )
    .unwrap()
}

#[test]
fn an_emit_with_no_args_passes_the_payload_on() {
    let change = json!([{"name": "on_change", "type": {"event": ["bool"]}, "optional": true}]);
    assert_eq!(codes(&toggled(change.clone(), json!({"emit": "on_change"}))), Vec::<String>::new());
    assert_eq!(codes(&toggled(change, json!({"emit": "on_change", "args": [{"arg": 0}]}))), Vec::<String>::new());
    // The payload must be what the event takes.
    let renamed = json!([{"name": "on_change", "type": {"event": ["text"]}, "optional": true}]);
    refused(&toggled(renamed, json!({"emit": "on_change"})), "emit-args", "takes text, and the payload passed on is bool");
    let two = json!([{"name": "on_move", "type": {"event": ["number", "number"]}, "args": ["x", "y"], "optional": true}]);
    refused(&toggled(two, json!({"emit": "on_move"})), "emit-args", "takes number, number");
    // An event with no arguments ignores it.
    let close = json!([{"name": "on_close", "type": {"event": []}, "optional": true}]);
    assert_eq!(codes(&toggled(close, json!({"emit": "on_close"}))), Vec::<String>::new());
}

#[test]
fn a_record_payload_is_read_by_field() {
    let scope = Stub {
        defs: BTreeMap::from([(
            "app::Picker".to_string(),
            Definition::load(
                &json!({
                    "format": 3, "kind": "component", "name": "Picker",
                    "props": [{"name": "on_pick", "type": {"event": [{"record": {"id": "text", "count": "number"}}]}, "optional": true}],
                    "body": [{"id": "r", "c": "view"}]
                })
                .to_string(),
            )
            .unwrap(),
        )]),
    };
    let run = |arg: Json| {
        let def = Definition::load(
            &json!({
                "format": 3, "kind": "component", "name": "Host",
                "props": [{"name": "on_picked", "type": {"event": ["text"]}, "optional": true}],
                "body": [{"id": "p", "c": "app::Picker", "props": {"on_pick": {"emit": "on_picked", "args": [arg]}}}]
            })
            .to_string(),
        )
        .unwrap();
        check(&def, manifest(), &scope).into_iter().map(|d| format!("{}: {}", d.code, d.message)).collect::<Vec<_>>()
    };
    assert_eq!(run(json!({"arg": 0, "field": "id"})), Vec::<String>::new());
    assert!(run(json!({"arg": 0, "field": "count"}))[0].contains("expected a text, got a number"));
    assert!(run(json!({"arg": 0, "field": "nope"}))[0].starts_with("unknown-arg-field"));
}

#[test]
fn an_events_arguments_are_named_one_each() {
    let of = |event: Json| run(&toggled(json!([event]), json!([])));
    assert_eq!(of(json!({"name": "on_move", "type": {"event": ["number", "number"]}, "args": ["x", "y"]})), vec![]);
    let warned = of(json!({"name": "on_move", "type": {"event": ["number", "number"]}}));
    assert_eq!((warned[0].code.as_str(), warned[0].severity), ("event-args", Severity::Warning));
    let warned = of(json!({"name": "change", "type": {"event": ["bool"]}}));
    assert_eq!((warned[0].code.as_str(), warned[0].severity), ("event-name", Severity::Warning));
    for args in [json!(["x"]), json!(["x", "x"])] {
        let bad = toggled(json!([{"name": "on_move", "type": {"event": ["number", "number"]}, "args": args}]), json!([]));
        refused(&bad, "event-args", "one distinct name per argument");
    }
    refused(&toggled(json!([{"name": "n", "type": "number", "args": ["x"]}]), json!([])), "event-args", "an event's arguments");
}

#[test]
fn a_call_names_a_marked_function_or_one_of_the_definitions_own() {
    let call = |action: Json| toggled(json!([]), action);
    // The definition's own functions file: any arguments.
    assert_eq!(codes(&call(json!({"call": "save", "args": [{"prop": "id"}, {"arg": 0}]}))), Vec::<String>::new());
    assert_eq!(codes(&call(json!({"slot_fn": "save"}))), Vec::<String>::new());
    assert_eq!(codes(&call(json!({"call": "app::actions::save", "args": [{"prop": "id"}, {"number": 2}]}))), Vec::<String>::new());
    refused(&call(json!({"call": "app::actions::save", "args": [{"prop": "id"}, {"number": 2.5}]})), "number-type", "2.5 is not a `u32`");
    refused(&call(json!({"call": "app::actions::save", "args": [{"prop": "id"}, {"number": -1}]})), "number-type", "-1 is not a `u32`");
    refused(&call(json!({"call": "app::actions::save", "args": [{"prop": "id"}]})), "emit-args", "takes 2 argument(s), not 1");
    refused(&call(json!({"call": "app::actions::save", "args": [{"arg": 0}, {"number": 2}]})), "type-mismatch", "expected a text, got a bool");
    refused(&call(json!({"call": "app::actions::other"})), "unknown-function", "marked `#[declarative_fn]`");
    refused(&call(json!({"call": "app::2"})), "call-path", "not the path");
}

/// Files written before `call` hold `slot_fn`; they load, and save as
/// `call`.
#[test]
fn a_file_with_slot_fn_loads_and_saves_as_call() {
    let def = Definition::load(
        &json!({
            "format": 3, "kind": "component", "name": "Row",
            "body": [{"id": "p", "c": "pressable", "props": {
                "on_click": {"slot_fn": "save", "args": [{"text": "x"}]},
                "on_hover": [{"slot_fn": "peek"}, {"navigate": "home"}],
                "a11y_actions": {"slot_fn": {"slot_fn": "remove"}}
            }}]
        })
        .to_string(),
    )
    .unwrap();
    assert_eq!(codes(&def), Vec::<String>::new());
    let props = &def.body[0].props;
    assert_eq!(props["on_click"], json!({"call": "save", "args": [{"text": "x"}]}));
    assert_eq!(props["on_hover"], json!([{"call": "peek"}, {"navigate": "home"}]));
    assert_eq!(props["a11y_actions"], json!({"slot_fn": {"call": "remove"}}));
    assert!(def.save().contains("\"call\": \"save\""));
}

#[test]
fn updates_pairs_an_event_with_a_prop_of_its_argument_type() {
    let def = edit(|j| {
        j["props"].as_array_mut().unwrap().extend([
            json!({"name": "checked", "type": "bool", "default": {"bool": false}}),
            json!({"name": "on_change", "type": {"event": ["bool"]}, "updates": "checked", "optional": true}),
        ])
    });
    assert_eq!(codes(&def), Vec::<String>::new());
    let def = edit(|j| {
        j["props"].as_array_mut().unwrap().push(json!({"name": "on_change", "type": {"event": ["text"]}, "updates": "tone", "optional": true}))
    });
    refused(&def, "updates", "one value of `tone`'s type");
}

#[test]
fn defaults_match_their_prop_types() {
    let def = edit(|j| j["props"][1]["default"] = json!({"choice": "loud"}));
    refused(&def, "choice-key", "loud");
    let def = edit(|j| j["props"][0]["default"] = json!({"number": 3}));
    refused(&def, "bad-default", "number");
    let def = edit(|j| j["props"].as_array_mut().unwrap().push(json!({"name": "t", "type": {"tone": "mood"}})));
    refused(&def, "unknown-tone-group", "mood");
}

#[test]
fn hard_coded_text_warns() {
    let def = edit(|j| j["body"][0]["children"][1]["props"]["content"] = json!({"template": ["Hi ", {"prop": "label"}]}));
    assert_eq!(codes(&def), Vec::<String>::new());
    assert!(run(&def).iter().any(|d| d.code == "hard-coded-text" && d.severity == Severity::Warning));
}

// ---- nodes, slots, components ------------------------------------------

/// A Card that takes children and a `header` slot.
fn card() -> Definition {
    Definition::load(
        &json!({
            "format": 3, "kind": "component", "name": "Card",
            "props": [
                {"name": "children", "type": "children"},
                {"name": "header", "type": "slot", "optional": true},
                {"name": "title", "type": "text"}
            ],
            "sheets": {"root": {"base": {"padding_top": {"token": "spacing-md"}}}},
            "body": [{"id": "root", "c": "view", "children": [
                {"id": "h", "slot": "header"},
                {"id": "c", "slot": "children"}
            ]}]
        })
        .to_string(),
    )
    .unwrap()
}

fn screen(body: Json) -> Definition {
    Definition::load(&json!({"format": 3, "kind": "screen", "name": "Home", "body": body}).to_string()).unwrap()
}

fn with_card() -> Stub {
    Stub { defs: BTreeMap::from([("app::Card".to_string(), card())]) }
}

#[test]
fn components_take_their_props_slots_and_restyles() {
    let scope = with_card();
    let ok = screen(json!([{"id": "card", "c": "app::Card", "props": {"title": {"prop": "nope"}}}]));
    let errs = check(&ok, manifest(), &scope);
    assert!(errs.iter().any(|d| d.code == "unknown-prop-read"), "{errs:#?}");
    let placed = screen(json!([{
        "id": "card", "c": "app::Card", "props": {"title": {"text": "Hi"}},
        "slots": {"header": [{"id": "t", "c": "text", "props": {"content": {"text": "Head"}}}]},
        "children": [{"id": "x", "c": "view"}],
        "restyle": {"root": {"base": {"padding_top": {"token": "spacing-sm"}}}}
    }]));
    let errs: Vec<_> = check(&placed, manifest(), &scope).into_iter().filter(|d| d.severity == Severity::Error).collect();
    assert_eq!(errs, Vec::<Diagnostic>::new());
    let bad = screen(json!([{
        "id": "card", "c": "app::Card",
        "slots": {"footer": [], "children": []},
        "restyle": {"frame": {}}
    }]));
    let codes: Vec<String> = check(&bad, manifest(), &scope).into_iter().map(|d| d.code).collect();
    for code in ["missing-prop", "unknown-slot", "children-slot", "unknown-sheet"] {
        assert!(codes.contains(&code.to_string()), "{code} not in {codes:?}");
    }
    let unknown = screen(json!([{"id": "z", "c": "app::Zebra"}]));
    assert!(check(&unknown, manifest(), &scope).iter().any(|d| d.code == "unknown-component"));
    // A catalogued Rust component that isn't declarative is placed native.
    let native = screen(json!([{"id": "tip", "c": "idea_ui::Tooltip", "props": {"label": {"text": "x"}}}]));
    assert!(check(&native, manifest(), &scope).iter().any(|d| d.code == "not-declarative"));
    let native = screen(json!([{"id": "tip", "c": "idea_ui::Tooltip", "native": true, "props": {"label": {"text": "x"}}}]));
    let errs: Vec<_> = check(&native, manifest(), &scope).into_iter().filter(|d| d.severity == Severity::Error).collect();
    assert_eq!(errs, Vec::<Diagnostic>::new());
}

#[test]
fn slots_are_declared_and_children_placed_once() {
    let mut def = card();
    def.body[0].children.push(Node { id: "c2".into(), slot: Some("children".into()), ..Node::default() });
    def.body[0].children.push(Node { id: "f".into(), slot: Some("footer".into()), ..Node::default() });
    let codes: Vec<String> = check(&def, manifest(), &Stub::default()).into_iter().map(|d| d.code).collect();
    assert!(codes.contains(&"children-twice".to_string()), "{codes:?}");
    assert!(codes.contains(&"unknown-slot".to_string()), "{codes:?}");
}

#[test]
fn a_component_that_places_itself_is_refused() {
    let mut card = card();
    card.body[0].children.push(Node { id: "again".into(), c: Some("app::Card".into()), ..Node::default() });
    let scope = Stub { defs: BTreeMap::from([("app::Card".to_string(), card.clone())]) };
    assert!(check(&card, manifest(), &scope).iter().any(|d| d.code == "recursive-component"));
}

#[test]
fn for_nodes_repeat_over_lists_with_a_key() {
    let tabs = |key: Json| {
        Definition::load(
            &json!({
                "format": 3, "kind": "component", "name": "Tabs",
                "props": [
                    {"name": "tabs", "type": {"list": {"record": {"id": "text", "label": "text"}}}, "default": {"list": []}},
                    {"name": "active", "type": "text", "default": {"text": ""}},
                    {"name": "on_change", "type": {"event": ["text"]}, "updates": "active", "optional": true}
                ],
                "body": [{"id": "row", "for": {"prop": "tabs"}, "as": "tab", "key": key, "body": [
                    {"id": "tab", "c": "pressable", "props": {
                        "on_click": {"emit": "on_change", "args": [{"item": "tab", "field": "id"}]},
                        "a11y_role": {"choice": "Tab"}
                    }, "children": [
                        {"id": "label", "c": "text", "props": {"content": {"template": [{"item": "tab", "field": "label"}]}}}
                    ]}
                ]}]
            })
            .to_string(),
        )
        .unwrap()
    };
    let ok = tabs(json!({"item": "tab", "field": "id"}));
    assert_eq!(codes(&ok), Vec::<String>::new(), "{:#?}", errors(&ok));
    refused(&tabs(json!({"item": "tab", "field": "colour"})), "unknown-item", "colour");
}

#[test]
fn node_shape_ids_and_limits() {
    let def = screen(json!([{"id": "a", "c": "view", "slot": "x"}]));
    assert!(codes(&def).contains(&"node-shape".to_string()));
    let def = screen(json!([{"id": "a", "c": "view"}, {"id": "a", "c": "view"}]));
    assert!(codes(&def).contains(&"duplicate-id".to_string()));
    let def = screen(json!([{"id": "a", "c": "text", "children": [{"id": "b", "c": "view"}]}]));
    assert!(codes(&def).contains(&"no-children".to_string()));
    let mut deep = Node { id: "n0".into(), c: Some("view".into()), ..Node::default() };
    for i in 1..=crate::stock::MAX_DEPTH + 1 {
        deep = Node { id: format!("n{i}"), c: Some("view".into()), children: vec![deep], ..Node::default() };
    }
    let mut def = screen(json!([]));
    def.body.push(deep);
    assert!(codes(&def).contains(&"too-deep".to_string()));
    let def = edit(|j| j["kind"] = json!("screen"));
    assert!(codes(&def).contains(&"screen-props".to_string()));
    let def = edit(|j| j["format"] = json!(2));
    assert!(codes(&def).contains(&"format".to_string()));
}

#[test]
fn an_anchored_overlay_targets_a_node_of_the_same_definition() {
    let pop = |target: &str| {
        screen(json!([
            {"id": "trigger", "c": "pressable", "props": {"on_click": {"navigate": "home"}}},
            {"id": "panel", "c": "anchored_overlay", "props": {"target": {"text": target}}}
        ]))
    };
    assert_eq!(codes(&pop("trigger")), Vec::<String>::new());
    refused(&pop("elsewhere"), "unknown-node-ref", "elsewhere");
}

// ---- ops ----------------------------------------------------------------

#[test]
fn ops_edit_all_or_nothing() {
    let def = badge();
    let ops: Vec<Op> = serde_json::from_value(json!([
        {"op": "set", "id": "label", "prop": "selectable", "value": {"bool": true}},
        {"op": "insert", "parent": "root", "index": 0, "node": {"id": "dot", "c": "view"}},
        {"op": "move", "id": "dot", "parent": "remove_if", "list": "else"},
        {"op": "rename", "id": "dot", "to": "spot"},
        {"op": "set_prop_decl", "decl": {"name": "count", "type": "number", "optional": true, "integer": true}},
        {"op": "set_sheet", "name": "dot", "sheet": {"base": {"padding": {"token": "spacing-xs"}}}},
        {"op": "set_field", "field": "doc", "value": "A pill."}
    ]))
    .unwrap();
    let out = apply(&def, &ops).unwrap();
    assert_eq!(out.find("label").unwrap().props["selectable"], json!({"bool": true}));
    assert_eq!(out.find("remove_if").unwrap().otherwise[0].id, "spot");
    assert!(out.prop("count").unwrap().integer);
    // Applied ops normalize too: the shorthand is stored expanded.
    assert!(out.sheets.get("dot").unwrap().base.contains_key("padding_bottom"));
    assert_eq!(out.doc, "A pill.");
    assert_eq!(codes(&out), Vec::<String>::new(), "{:#?}", errors(&out));

    let wrapped = apply(&def, &[Op::Wrap { ids: vec!["icon_if".into(), "label".into()], node: Node { id: "pair".into(), c: Some("view".into()), ..Node::default() } }]).unwrap();
    let pair = wrapped.find("pair").unwrap();
    assert_eq!(pair.children.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), ["icon_if", "label"]);
    assert_eq!(wrapped.find("root").unwrap().children[0].id, "pair");

    // The second op fails, so nothing applies.
    let bad = [Op::Unset { id: "label".into(), prop: "style".into() }, Op::Remove { id: "ghost".into() }];
    assert_eq!(apply(&def, &bad).unwrap_err().0, 1);
    assert!(apply(&def, &[Op::Move { id: "root".into(), at: Place { parent: Some("label".into()), ..Place::default() } }]).is_err());
    assert!(apply(&def, &[Op::Insert { at: Place::default(), node: Node { id: "label".into(), c: Some("view".into()), ..Node::default() } }]).is_err());
}

// ---- shared types (#4120) and number arguments (#4121) -----------------

/// A definition with `props`, sheets, and a body.
fn def(name: &str, props: Json, sheets: Json, body: Json) -> Definition {
    let v = json!({"format": 3, "kind": "component", "name": name, "props": props, "sheets": sheets, "body": body});
    Definition::load(&v.to_string()).unwrap()
}

/// `name` with a `size` choice of `keys`, picking a sheet arm with it when
/// `axis`.
fn sized(name: &str, keys: &[&str], axis: bool, body: Json) -> Definition {
    let props = json!([{"name": "size", "type": {"choice": keys}, "default": {"choice": keys[0]}}]);
    let arms: serde_json::Map<String, Json> = keys.iter().map(|k| (k.to_string(), json!({}))).collect();
    if !axis {
        return def(name, props, json!({}), body);
    }
    let sheets = json!({"root": {"axes": {"size": {"default": keys[0], "arms": arms}}}});
    let mut all = vec![json!({"id": "styled", "c": "view", "props": {"style": {"sheet": "root", "axes": {"size": {"prop": "size"}}}}})];
    all.extend(body.as_array().cloned().unwrap_or_default());
    def(name, props, sheets, Json::Array(all))
}

fn passes() -> Json {
    json!([{"id": "child", "c": "app::Child", "props": {"size": {"prop": "size"}}}])
}

/// The check of `parent` in a project that has `child`.
fn placing(parent: &Definition, child: Definition) -> Vec<Diagnostic> {
    let stub = Stub { defs: BTreeMap::from([("app::Child".to_string(), child)]) };
    check(parent, manifest(), &stub).into_iter().filter(|d| d.severity == Severity::Error).collect()
}

#[test]
fn a_4120_choice_passed_down_is_one_type_when_one_can_be() {
    for (parent_axis, child_axis) in [(false, false), (true, false), (false, true)] {
        let parent = sized("Parent", &["sm", "lg"], parent_axis, passes());
        let child = sized("Child", &["sm", "lg"], child_axis, json!([]));
        assert_eq!(placing(&parent, child.clone()), Vec::new(), "{parent_axis} {child_axis}");
        let shared = shared_types([&parent, &child]);
        let owner = if parent_axis { "Parent" } else { "Child" };
        for own in ["ParentSize", "ChildSize"] {
            assert_eq!(shared.get(own), Some((owner, format!("{owner}Size").as_str())), "{parent_axis} {child_axis}");
        }
    }
}

#[test]
fn a_4120_choice_with_no_single_type_is_refused() {
    let check = |parent: Definition, child: Definition| {
        let found = placing(&parent, child);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].code, "shared-type");
        assert!(found[0].message.contains("`match` node"), "{}", found[0].message);
        found[0].message.clone()
    };
    let two_axes = check(sized("Parent", &["sm", "lg"], true, passes()), sized("Child", &["sm", "lg"], true, json!([])));
    assert!(two_axes.contains("`Child.size` takes `ChildSize`") && two_axes.contains("`Parent.size` takes `ParentSize`"), "{two_axes}");
    for child in [&["sm", "md", "lg"][..], &["lg", "sm"][..]] {
        let keys = check(sized("Parent", &["sm", "lg"], false, passes()), sized("Child", child, false, json!([])));
        assert!(keys.contains("their keys differ"), "{keys}");
    }
}

#[test]
fn a_data_prop_named_like_an_event_is_refused() {
    let data = def("Sale", json!([{"name": "on_sale", "type": "bool", "default": {"bool": false}}]), json!({}), json!([]));
    refused(&data, "data-prop-name", "rename it");
}

/// A native component's event carries what its field type says, and one
/// whose type the catalog lacks gives a handler nothing to read.
#[test]
fn a_native_events_values_come_from_its_field_type() {
    let pad = |prop: &str, action: Json| {
        def(
            "Board",
            json!([{"name": "on_moved", "type": {"event": ["number", "number"]}, "optional": true}]),
            json!({}),
            json!([{"id": "pad", "c": "idea_ui::Pad", "native": true, "props": {prop: action}}]),
        )
    };
    let second = json!({"emit": "on_moved", "args": [{"arg": 1}, {"arg": 0}]});
    assert_eq!(codes(&pad("on_move", second.clone())), Vec::<String>::new());
    assert_eq!(codes(&pad("on_move", json!({"emit": "on_moved"}))), Vec::<String>::new());
    refused(&pad("on_grab", second), "native-payload", "doesn't say what");
    refused(&pad("on_grab", json!({"emit": "on_moved"})), "native-payload", "doesn't say what");
}

// ---- component namespaces (§5.5, D-63) ---------------------------------

fn placing_body(name: &str, c: &str) -> Definition {
    def(name, json!([]), json!({}), json!([{"id": "n", "c": c}]))
}

/// The cycle check compared last segments, so a project `Card` placing
/// idea-ui's `Card` was refused as placing itself.
#[test]
fn regression_app_card_placing_idea_ui_card_is_not_recursive() {
    let card = placing_body("Card", "idea_ui::Card");
    let theirs = placing_body("Card", "other::Card");
    let scope = Stub { defs: BTreeMap::from([("app::Card".to_string(), card.clone()), ("idea_ui::Card".to_string(), theirs)]) };
    let codes: Vec<String> = check(&card, manifest(), &scope).into_iter().map(|d| d.code).collect();
    assert!(!codes.contains(&"recursive-component".to_string()), "{codes:?}");
}

#[test]
fn a_bare_name_means_only_the_projects_component() {
    let bare = placing_body("Page", "Child");
    assert_eq!(bare.body[0].c.as_deref(), Some("app::Child"));
    assert_eq!(placing(&bare, placing_body("Child", "view")), Vec::new());
    let crates_only = Stub { defs: BTreeMap::from([("other::Child".to_string(), placing_body("Child", "view"))]) };
    let codes: Vec<String> = check(&bare, manifest(), &crates_only).into_iter().map(|d| d.code).collect();
    assert!(codes.contains(&"unknown-component".to_string()), "a crate's component isn't found by its bare name: {codes:?}");
}

#[test]
fn a_path_that_could_mean_two_components_is_an_error_naming_both() {
    struct Two;
    impl Scope for Two {
        fn token_kind(&self, _: &str) -> Option<String> {
            None
        }
        fn tone_group(&self, _: &str) -> Option<ToneGroup> {
            None
        }
        fn ambiguous(&self, path: &str) -> Vec<String> {
            could_mean(path, ["kit::a::Card", "kit::b::Card", "kit::Pill", "other::a::Card"])
        }
    }
    for native in [false, true] {
        let mut page = placing_body("Page", "kit::Card");
        page.body[0].native = native;
        let found: Vec<Diagnostic> = check(&page, manifest(), &Two).into_iter().filter(|d| d.severity == Severity::Error).collect();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].code, "ambiguous-component");
        assert!(found[0].message.contains("`kit::a::Card` or `kit::b::Card`"), "{}", found[0].message);
    }
    assert!(could_mean("kit::Pill", ["kit::Pill"]).is_empty());
}

/// Review finding 18: a record's fields were sorted by name when a file was
/// read, so an edit saved them back sorted. They keep their declared order
/// through a load, the ops `design_edit` applies and the save.
#[test]
fn regression_review_18_record_fields_keep_their_declared_order() {
    // Text, not `json!`, whose objects sort their keys.
    let row = Definition::load(
        r#"{"format": 3, "kind": "component", "name": "Row",
            "props": [{"name": "people", "type": {"list": {"record": {"name": "text", "age": "number", "pet": {"record": {"nick": "text", "kind": "text"}}}}}, "default": {"list": []}}],
            "body": []}"#,
    )
    .expect("loads");
    let next = apply(&row, &[Op::SetField { field: "doc".into(), value: json!("People.") }]).expect("applies");
    let saved = next.save();
    let fields = &saved[saved.find("\"record\"").expect("the record")..];
    let at = |key: &str| fields.find(&format!("\"{key}\":")).unwrap_or_else(|| panic!("no {key} in {saved}"));
    assert!(at("name") < at("age") && at("nick") < at("kind"), "{saved}");
    assert_eq!(Definition::load(&saved).unwrap(), next);
}

// ---- framework enums ---------------------------------------------------------

/// A declarative component's prop typed `LinkTarget` has snake-case keys,
/// and the primitive's enum its variants' names: `idea_ui::Link`'s source
/// failed its own check on `link(target = target)`.
#[test]
fn a_choice_prop_feeds_a_framework_enum_by_its_snake_case_keys() {
    let codes = |keys: Json, target: Json| {
        let def = Definition::load(
            &json!({"format": 3, "kind": "component", "name": "Go",
                "props": [{"name": "target", "type": {"choice": keys}}, {"name": "on", "type": "bool"}],
                "body": [{"id": "l", "c": "link", "props": {"external": {"text": "https://example.com"}, "target": target}}]})
            .to_string(),
        )
        .unwrap();
        check(&def, manifest(), &Stub::default())
            .into_iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| d.code)
            .collect::<Vec<_>>()
    };
    let prop = json!({"prop": "target"});
    let none: Vec<String> = Vec::new();
    assert_eq!(codes(json!(["auto", "new_tab"]), prop.clone()), none);
    assert_eq!(codes(json!(["Auto", "NewTab"]), prop.clone()), none);
    assert_eq!(codes(json!(["auto", "NewTab"]), prop.clone()), ["type-mismatch"]);
    assert_eq!(codes(json!(["elsewhere"]), prop.clone()), ["type-mismatch"]);
    let pick = json!({"select": [{"prop": "on"}, prop, {"choice": "NewTab"}]});
    assert_eq!(codes(json!(["auto"]), pick), none);
    assert_eq!(codes(json!(["auto"]), json!({"choice": "new_tab"})), ["choice-key"], "a literal is a variant's name");
}

// ---- a library's tokens (D-84) -------------------------------------------------

fn library_theme() -> ResolvedTheme {
    let mode = |name: &str, scheme: &str, ink: &str| ResolvedMode {
        name: name.into(),
        scheme: Some(scheme.into()),
        values: BTreeMap::from([
            ("color-ink".to_string(), json!({"color": ink})),
            ("spacing-md".to_string(), json!({"px": 9})),
            ("intent-primary-line".to_string(), json!({"color": "#111111"})),
            ("intent-info-line".to_string(), json!({"color": "#222222"})),
        ]),
        formulas: BTreeMap::new(),
    };
    ResolvedTheme {
        name: "lib".into(),
        kinds: [("color-ink", "color"), ("spacing-md", "length"), ("intent-primary-line", "color"), ("intent-info-line", "color")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into(),
        groups: BTreeMap::from([(
            "intent".to_string(),
            ToneGroup { members: vec!["primary".into(), "info".into()], tokens: vec!["line".into()] },
        )]),
        modes: vec![mode("dark", "dark", "#eeeeee"), mode("light", "light", "#101010")],
        default_mode: DefaultMode::System,
    }
}

/// The design's: `spacing-md` is its own, `color-ink` a length, and its
/// `intent` has another token and one tone the library lacks.
fn design_theme() -> ResolvedTheme {
    let values = BTreeMap::from([
        ("spacing-md".to_string(), json!({"px": 4})),
        ("color-ink".to_string(), json!({"px": 1})),
        ("intent-primary-solid".to_string(), json!({"color": "#0000ff"})),
        ("intent-brand-solid".to_string(), json!({"color": "#00ff00"})),
    ]);
    let mode = |name: &str| ResolvedMode { name: name.into(), scheme: Some(name.into()), values: values.clone(), formulas: BTreeMap::new() };
    ResolvedTheme {
        name: "app".into(),
        kinds: [("color-ink", "length"), ("spacing-md", "length"), ("intent-primary-solid", "color"), ("intent-brand-solid", "color")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into(),
        groups: BTreeMap::from([(
            "intent".to_string(),
            ToneGroup { members: vec!["primary".into(), "brand".into()], tokens: vec!["solid".into()] },
        )]),
        modes: vec![mode("light"), mode("dark")],
        default_mode: DefaultMode::Mode("light".into()),
    }
}

/// The scope a theme's names alone make.
struct Themed(ResolvedTheme);

impl Scope for Themed {
    fn token_kind(&self, name: &str) -> Option<String> {
        self.0.token_kind(name)
    }
    fn tone_group(&self, group: &str) -> Option<ToneGroup> {
        self.0.tone_group(group)
    }
}

const RULE: &str = r#"{"format":3,"kind":"component","name":"Rule",
    "props":[{"name":"tone","type":{"tone":"intent"},"default":{"tone":"info"}}],
    "sheets":{"line":{"base":{"background":{"token":"color-ink"},"height":{"token":"spacing-md"},"width":{"token":"size-hair"},
        "color":{"token":"intent-{tone}-line"}}}},
    "body":[{"id":"v","c":"view","props":{"style":{"sheet":"line"}}}]}"#;

fn rule() -> (Definition, TokenUses) {
    let def = Definition::load(RULE).unwrap();
    let uses = TokenUses::of(&def, manifest(), &Themed(ResolvedTheme::bare()));
    (def, uses)
}

#[test]
fn a_librarys_tokens_draw_with_the_designs_value_then_its_own_then_zero() {
    let library = LibraryTokens::of_theme(&library_theme());
    assert_eq!(library.values["color-ink"], json!({"color": "#101010"}), "the light mode's, for a theme that follows the system");

    let (mut def, uses) = rule();
    assert_eq!(uses.tokens["color-ink"].as_deref(), Some("color"));
    let picked = library.pick(&uses);
    let lacking = picked.lacking(None);
    assert_eq!(lacking.library, ["color-ink", "spacing-md", "intent-*-line"]);
    assert_eq!(lacking.unread, ["size-hair"]);

    // The design has `color-ink` as a length, so the library's is renamed.
    let design = design_theme();
    let settled = settle_tokens(&mut def, &uses, &Themed(design.clone()));
    let line = &def.sheets.get("line").unwrap().base;
    assert_eq!(line["background"], json!({"token": "color-ink--color"}));
    assert_eq!(line["height"], json!({"token": "spacing-md"}));
    assert!(settled.tokens.contains_key("color-ink--color") && !settled.tokens.contains_key("color-ink"));
    assert_eq!(library.pick(&settled).values["color-ink--color"], json!({"color": "#101010"}), "the library's value goes with it");

    // One tone's token named in full is the group's.
    let named = TokenUses { tokens: [("intent-primary-line".to_owned(), Some("color".to_owned()))].into(), ..TokenUses::default() };
    assert_eq!(library.pick(&named).values["intent-primary-line"], json!({"color": "#111111"}));
}

#[test]
fn a_librarys_tokens_join_the_design_theme_in_every_mode() {
    let (_, uses) = rule();
    let library = LibraryTokens::of_theme(&library_theme()).pick(&uses);
    let design = design_theme();
    let theme = design.with_library(&library);
    for mode in &theme.modes {
        assert_eq!(mode.values["spacing-md"], json!({"px": 4}), "the design's own value stays");
        assert_eq!(mode.values["color-ink"], json!({"px": 1}));
        assert_eq!(mode.values["size-hair"], json!({"px": 0}));
        assert_eq!(mode.values["intent-primary-line"], json!({"color": "#111111"}));
        assert_eq!(mode.values["intent-info-line"], json!({"color": "#222222"}));
        // Each side's tone the other lacks: a colour that draws nothing.
        assert_eq!(mode.values["intent-brand-line"], json!({"color": "#00000000"}));
        assert_eq!(mode.values["intent-info-solid"], json!({"color": "#00000000"}));
    }
    assert_eq!(theme.tone_group("intent").unwrap().members, ["primary", "brand", "info"]);
    assert_eq!(library.lacking(Some(&design)).library, ["intent-*-line"], "a token of another kind is settled first");

    let bare = ResolvedTheme::bare().with_library(&library);
    let errors: Vec<_> =
        check(&rule().0, manifest(), &Themed(bare)).into_iter().filter(|d| d.severity == Severity::Error).collect();
    assert!(errors.is_empty(), "{errors:?}");
}
