//! The host against the real kit: the settings screen's model checks clean
//! against the vocabulary of this build, renders at phone and desktop width
//! with its dialog closed or held open, follows the probe theme, and spells
//! its prop values.

use std::collections::BTreeMap;

use design_host::render::{outline_text, RenderRequest, ThemeChoice};
use design_model::{check, Model, Value, Vocabulary};

fn install() {
    idea_ui::install_idea_theme(idea_ui::light_theme());
}

fn vocab() -> Vocabulary {
    // Keep idea-ui-layout linked: its registrations are the kit.
    let _ = idea_ui_layout::PageVariant::Content;
    design_host::vocabulary::build("demo")
}

fn model() -> Model {
    Model::load(include_str!("fixtures/settings_kit.screen.json")).expect("the fixture loads")
}

fn render(width: f32, state: &[(&str, Value)]) -> design_host::Rendered {
    let request = RenderRequest {
        width,
        height: 900.0,
        theme: ThemeChoice::App,
        state: state.iter().map(|(k, v)| (k.to_string(), v.clone())).collect::<BTreeMap<_, _>>(),
    };
    design_host::render(&model(), &vocab(), install, &request).unwrap_or_else(|e| panic!("render failed: {e:?}"))
}

/// The vocabulary the host serves parses back as the model reads it: the
/// model's mirror of the preview controls keeps their serde shape.
#[test]
fn the_vocabulary_round_trips_through_the_models_schema() {
    let v = vocab();
    let json = serde_json::to_string(&v).unwrap();
    assert_eq!(Vocabulary::parse(&json).unwrap(), v);
    let page = v.component("idea_ui_layout::Page").expect("the kit's Page");
    assert!(page.field("body").is_some_and(|f| f.control.is_region()));
    assert!(v.component("idea_ui::Button").and_then(|b| b.styles.as_ref()).is_some(), "Button's restyle slots");
    assert!(v.tokens.iter().any(|t| t.path.starts_with("spacing")), "{:?}", &v.tokens[..3]);
    let mut v = v;
    design_host::exports::fill(&mut v, std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
    assert_eq!(v.public_path("idea_ui::components::button::Button"), "idea_ui::Button", "{:?}", v.exports.keys());
    assert_eq!(v.public_path("idea_ui_layout::page::page::PageVariant"), "idea_ui_layout::PageVariant");
}

#[test]
fn the_settings_screen_checks_clean_against_the_kit() {
    let found = check(&model(), &vocab());
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_screen_renders_at_phone_and_desktop_with_its_dialog_closed() {
    for width in [390.0, 1280.0] {
        let r = render(width, &[]);
        for want in ["Settings", "Profile", "Display name", "Notifications", "Product updates", "Delete workspace"] {
            assert!(r.text.contains(want), "{want} at {width}:\n{}", outline_text(&r.outline));
        }
        assert!(!r.text.contains("Delete this workspace?"), "the dialog is closed at {width}");
        let dlg = r.outline.iter().find(|e| e.id == "dlg").unwrap();
        assert_eq!(dlg.shown, Some(false), "{}", outline_text(&r.outline));
        assert!(r.document.starts_with("<!DOCTYPE html>"));
        assert!(r.notes.iter().any(|n| n.contains("name_error")), "{:?}", r.notes);
    }
}

#[test]
fn forced_state_holds_the_dialog_open() {
    for width in [390.0, 1280.0] {
        let r = render(width, &[("confirm_delete", Value::Bool(true))]);
        for want in ["Delete this workspace?", "Every project and member is removed.", "Delete for good"] {
            assert!(r.text.contains(want), "{want} at {width}:\n{}", r.text);
        }
    }
}

#[test]
fn the_phone_and_desktop_forms_differ() {
    let phone = render(390.0, &[("confirm_delete", Value::Bool(true))]);
    let desktop = render(1280.0, &[("confirm_delete", Value::Bool(true))]);
    assert_ne!(phone.html, desktop.html, "the kit picks its own phone and desktop forms");
    // The header's secondary verb folds into the phone's menu.
    assert!(desktop.text.contains("Export"), "{}", desktop.text);
    assert!(!phone.text.contains("Export"), "{}", phone.text);
}

#[test]
fn every_kit_node_follows_the_probe_theme() {
    let report = design_host::probe::compare(&model(), &vocab(), install, 1280.0).unwrap();
    assert!(report.compared > 10, "{report:?}");
    assert!(report.kit_unchanged.is_empty(), "kit nodes that ignore the theme: {:?}", report.kit_unchanged);
    assert!(report.fixed.is_empty(), "no escape nodes here: {:?}", report.fixed);
}

#[test]
fn values_are_spelled_from_the_prop_types() {
    use design_host::spell::{spell, SpellItem};
    use design_model::ControlValue;
    let v = vocab();
    let items = [
        SpellItem { component: "idea_ui::Button".into(), prop: "tone".into(), value: ControlValue::Choice("danger".into()) },
        SpellItem { component: "idea_ui_layout::Page".into(), prop: "variant".into(), value: ControlValue::Choice("Table".into()) },
        SpellItem {
            component: "idea_ui::Field".into(),
            prop: "label".into(),
            value: ControlValue::Optional(Some(Box::new(ControlValue::Text("Email".into())))),
        },
        SpellItem { component: "idea_ui_layout::FieldGrid".into(), prop: "columns".into(), value: ControlValue::Number(2.0) },
    ];
    let spelled = spell(&v, &items).unwrap();
    for s in &spelled {
        println!("{:?} {:?}", s.code, s.imports);
    }
    assert!(spelled.iter().all(|s| s.code.is_some()), "{spelled:?}");
}

/// The stdio protocol answers each request line with its id, and an error
/// as data rather than a dead host.
#[test]
fn the_protocol_answers_by_id_and_reports_errors_as_data() {
    use design_host::protocol::handle;
    let config = design_host::HostConfig { project: "demo", install_theme: install, root: env!("CARGO_MANIFEST_DIR") };
    let v = vocab();
    let model: serde_json::Value = serde_json::from_str(include_str!("fixtures/settings_kit.screen.json")).unwrap();
    let line = serde_json::json!({"id": 7, "op": "render", "model": model, "request": {"width": 390}}).to_string();
    let out = handle(&config, &v, &line);
    assert_eq!(out["id"], 7);
    assert!(out["ok"]["text"].as_str().unwrap().contains("Settings"), "{out}");
    let bad = handle(&config, &v, r#"{"id": 8, "op": "spell", "items": [{"component": "idea_ui::Nope", "prop": "x", "value": {"kind": "bool", "of": true}}]}"#);
    assert_eq!(bad["id"], 8);
    assert!(bad["error"].as_str().unwrap().contains("idea_ui::Nope"), "{bad}");
    let broken = handle(&config, &v, "{not json");
    assert!(broken["error"].is_string());
}

/// `design_new` scaffolded the body `Stack` with `gap: "Lg"`, a key the
/// check (rightly) rejects, so every new model started with an error.
#[test]
fn regression_every_scaffold_checks_clean_against_the_kit() {
    let v = vocab();
    use design_model::Layout;
    for kind in [design_model::ModelKind::Screen, design_model::ModelKind::Component] {
        for layout in [Layout::Content, Layout::Table, Layout::Blank, Layout::SplitNav, Layout::SplitDetail, Layout::Inspector, Layout::Flow] {
            let model = design_model::scaffold(kind, "Fresh", layout).unwrap();
            let errors: Vec<_> = check(&model, &v).into_iter().filter(|d| d.severity == design_model::Severity::Error).collect();
            assert!(errors.is_empty(), "{kind:?} on {layout:?}: {errors:#?}");
        }
    }
}
