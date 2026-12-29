use design_model::{
    stock::{self, KIT},
    Model, Vocabulary,
};
use serde_json::{json, Value as Json};
use std::collections::BTreeMap;

fn vocab() -> Vocabulary {
    design_host::vocabulary::build("")
}
fn settings() -> Json {
    serde_json::from_str(include_str!("../../fixture/design/settings.screen.json")).unwrap()
}
fn checked(source: &Json, legacy: bool) -> Result<stock::Checked, String> {
    stock::check(
        &Model::load(&source.to_string())?,
        &vocab(),
        legacy,
        &BTreeMap::new(),
    )
}
#[test]
fn labels_only_declared_non_kit_paths_and_keeps_source() {
    let mut s = settings();
    assert!(checked(&s, false).err().unwrap().contains("try_legacy"));
    let legacy = checked(&s, true).unwrap();
    assert_eq!(s["format"], 1);
    assert!(legacy.notes.iter().any(|n| n.contains("UsageChart")));
    assert!(legacy.notes.iter().any(|n| n.contains("name_note")));
    s["kit"] = json!(KIT);
    s["format"] = json!(2);
    assert!(checked(&s, false).is_err());
    s["project_components"] = json!(["design_fixture::UsageChart"]);
    let m = checked(&s, false).unwrap();
    assert_eq!(
        m.model.tree.find("u1").unwrap().c.as_deref(),
        Some("idea_ui::Typography")
    );
    let typo = s
        .to_string()
        .replace("design_fixture::UsageChart", "idea_ui::Buton");
    assert!(checked(&serde_json::from_str(&typo).unwrap(), false)
        .err()
        .unwrap()
        .contains("Buton"));
    s["kit"] = json!("0.0.1");
    assert!(checked(&s, true).err().unwrap().contains(KIT));
}

#[test]
fn brand_is_checked_against_release_and_reset_to_base() {
    let mut s = settings();
    s["theme"] = json!({"base":"dark","tokens":{"color.surface":{"color":"#abcdef"},"spacing.md":{"px":12}}});
    checked(&s, true).unwrap();
    s["theme"]["tokens"]["spacing.md"] = json!({"color":"#abcdef"});
    assert!(checked(&s, true).err().unwrap().contains("spacing.md"));
    s["theme"] = json!({"tokens":{"bad.path":{"px":4}}});
    assert!(checked(&s, true).err().unwrap().contains("bad.path"));
    assert!(checked(&settings(), true).unwrap().model.theme.is_none());
}

#[test]
fn missing_route_names_both_route_and_file() {
    let app: Json =
        serde_json::from_str(include_str!("../../fixture/design/workspace.app.json")).unwrap();
    let err = stock::open(&json!({"app":app,"screens":{}}).to_string()).unwrap_err();
    assert!(
        err.contains("route projects") && err.contains("design/projects.screen.json"),
        "{err}"
    );
}

#[test]
fn sample_defers_server_types_but_checks_state_and_bounded_expansion() {
    let mut s: Json =
        serde_json::from_str(include_str!("../../fixture/design/invite.screen.json")).unwrap();
    s["handlers"][0]["do"][0]["preview"] = json!({"ok":true,"rows":["Ada","Sam"]});
    checked(&s, true).unwrap();
    for (field, value) in [
        ("busy", json!("name")),
        ("args", json!({"name":{"read":"missing"}})),
        ("refresh", Json::Null),
        ("preview", json!({"ok":true,"rows":["x","x"]})),
    ] {
        let mut bad = s.clone();
        bad["handlers"][0]["do"][0][field] = value;
        assert!(checked(&bad, true).is_err(), "{field}");
    }
    s["resources"][0]["preview"] =
        json!({"rows":(0..10001).map(|i|i.to_string()).collect::<Vec<_>>()});
    assert!(checked(&s, true).err().unwrap().contains("expanded"));
}

/// idea-ui was released at 33.0.0 and 34.0.0 while `KIT` stayed 32.2.0, so new
/// designs were pinned to a kit that no longer matched the one linked in.
#[test]
fn regression_4160_kit_matches_the_ui_release() {
    assert!(include_str!("../../../ui/idea-ui/Cargo.toml")
        .lines()
        .any(|line| line == format!("version = \"{KIT}\"")));
}

#[test]
fn uploaded_apps_use_only_embedded_screens_and_one_brand() {
    let mut bundle = json!({
        "app":serde_json::from_str::<Json>(include_str!("../../fixture/design/workspace.app.json")).unwrap(),
        "screens":{
            "design/projects.screen.json":serde_json::from_str::<Json>(include_str!("../../fixture/design/projects.screen.json")).unwrap(),
            "design/setup.screen.json":serde_json::from_str::<Json>(include_str!("../../fixture/design/setup.screen.json")).unwrap()
        }
    });
    bundle["app"]["theme"] = json!({"base":"dark"});
    let (app, mut screens) = stock::open(&bundle.to_string()).unwrap();
    let app = app.unwrap();
    assert_eq!(screens.len(), 2);
    let v = vocab();
    let theme = stock::app_theme(&app, &screens, &v, false).unwrap();
    assert_eq!(theme.base, stock::Base::Dark);
    screens[1].theme = Some(stock::Theme::default());
    assert!(stock::app_theme(&app, &screens, &v, false)
        .unwrap_err()
        .contains("setup"));
    screens[1].kit = None;
    assert!(stock::app_theme(&app, &screens, &v, true)
        .unwrap_err()
        .contains("kit"));
    bundle["app"]["routes"][0]["screen"] = json!("https://example.invalid/screen.json");
    assert!(stock::open(&bundle.to_string()).is_err());
}

#[test]
fn image_and_native_sheet_are_substituted_in_the_copy() {
    // A source the stock page has nothing to load from (a bare relative
    // path) keeps the labelled placeholder.
    let source = json!({
        "format":2,"kit":KIT,"name":"Picture","kind":"component","palette":["primitives"],
        "tree":{"id":"frame","c":"view","props":{"style":{"sheet":"crate::tiles::Title"}},"children":[
            {"id":"photo","c":"image","props":{"src":{"text":"pictures/pic.png"},"alt":{"text":"Portrait"}}}
        ]}
    });
    let copy = checked(&source, false).unwrap();
    assert!(copy.notes.join(" ").contains("crate::tiles::Title"));
    assert!(copy.notes.join(" ").contains("Portrait"));
    assert!(copy.placeholders.contains("photo"));
    assert!(!copy.model.save().contains("pictures/pic.png"));
    assert!(!copy.model.save().contains("sheet"));
}

/// Website builder D-11 / API-5: the `image` primitive draws project
/// images and web addresses in the stock preview instead of the "Image
/// unavailable" label.
#[test]
fn image_primitive_draws_project_and_https_sources() {
    for src in ["/assets/hero.png", "https://example.com/pic.jpg"] {
        let source = json!({
            "format":2,"kit":KIT,"name":"Picture","kind":"component","palette":["primitives"],
            "tree":{"id":"frame","c":"view","children":[
                {"id":"photo","c":"image","props":{"src":{"text":src},"alt":{"text":"Portrait"}}}
            ]}
        });
        let copy = checked(&source, false).unwrap();
        assert!(copy.placeholders.is_empty(), "{src}: {:?}", copy.notes);
        assert_eq!(copy.model.tree.find("photo").unwrap().c.as_deref(), Some("image"), "{src}");
        assert!(copy.model.save().contains(src));
        assert!(!copy.notes.join(" ").contains("Image unavailable"), "{src}: {:?}", copy.notes);
    }
}
