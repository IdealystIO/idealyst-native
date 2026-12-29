//! The Theme tab, the token and theme pages (spec 3868 UI-10, UI-11) and the
//! Images panel (UI-12) in the mounted page.

use serde_json::{json, Value as Json};

use super::*;
use crate::assets::Why;

const BRAND: &str = "design/themes/brand.theme.json";
const NIGHT: &str = "design/themes/night.theme.json";
const TOKENS: &str = "design/tokens.json";

fn resolved(missing: &[&str]) -> Json {
    let values = |surface: &str| {
        let mut v = json!({
            "color-surface": {"value": {"color": surface}},
            "color-muted": {"value": {"color": "#00000080"}, "derive": "mix(color-text, color-surface, 85%)"},
            "space-md": {"value": {"px": 12}},
            "radius-pill": {"value": {"px": 9999}},
            "type-line": {"value": {"number": 1.45}},
            "intent-info-bg": {"value": {"color": "#111111"}},
        });
        for name in missing {
            v.as_object_mut().unwrap().remove(*name);
        }
        v
    };
    json!({
        "default_mode": "system",
        "kinds": {"color-surface": "color", "color-muted": "color", "space-md": "length", "radius-pill": "length",
            "type-line": "number", "intent-info-bg": "color"},
        "groups": {"intent": {"members": ["info"], "tokens": ["bg"]}},
        "modes": [
            {"name": "light", "scheme": "light", "values": values("#FFFFFF")},
            {"name": "dark", "scheme": "dark", "values": values("#101010")},
        ],
    })
}

fn files() -> String {
    files_with(json!({"path": BRAND, "kind": "theme", "name": "brand", "default": true, "errors": 0, "resolved": resolved(&[])}))
}

fn files_with(brand: Json) -> String {
    let set = json!({"path": TOKENS, "kind": "tokens", "name": "AppTokens", "groups": [
        {"name": "space", "tokens": ["space-md"]},
        {"name": "radius", "tokens": ["radius-pill"]},
        {"name": "type", "tokens": ["type-line"]},
        {"name": "color", "tokens": ["color-surface", "color-muted"]},
    ]});
    let night = json!({"path": NIGHT, "kind": "theme", "name": "night", "errors": 0, "resolved": resolved(&["space-md"])});
    format!("{set},{brand},{night}")
}

fn listed(s: Studio) {
    on_project(s, "models", &models(HELLO, &files(), ""));
}

/// The settings pane on its Theme tab, the picked theme `brand`.
fn tab(s: Studio) {
    let choice = |name: &str| ThemeChoice {
        name: name.into(),
        default_mode: "system".into(),
        modes: vec![("light".into(), Some("light".into())), ("dark".into(), Some("dark".into()))],
        // Fields the harness adds keep their defaults.
        ..ThemeChoice::default()
    };
    s.d3.design.set(Some(Design3 {
        kind: "screen".into(),
        themes: vec![choice("brand")],
        theme: Some("brand".into()),
        ..Design3::default()
    }));
    s.tab.set(crate::settings::THEME_TAB.to_string());
}

#[test]
fn the_theme_tab_lists_the_picked_themes_values_by_group() {
    let laid = lay_out_open(DESKTOP, FILE, listed, tab);
    for text in [
        "brand", "Follows the system", "Copy", "space", "radius", "type", "color · light · dark", "space-md", "12",
        "radius-pill", "full", "type-line", "1.45", "color-surface", "#FFFFFF", "mix(color-text, color-surface, 85%)",
        "Intent · 1 tones", "info", "1 tokens",
    ] {
        assert!(laid.text(text).is_some(), "{text:?} among {:?}", laid.all());
    }
    let (space, radius, color) = (laid.must_text("space"), laid.must_text("radius"), laid.must_text("color · light · dark"));
    assert!(space.y < radius.y && radius.y < color.y, "the token set's order, not the alphabet's");
}

#[test]
fn a_changed_value_says_what_it_was() {
    let laid = lay_out_open(DESKTOP, FILE, listed, |s| {
        tab(s);
        let changed = files().replace("#FFFFFF", "#3355FF");
        on_project(s, "models", &models(HELLO, &changed, ""));
    });
    assert!(laid.text("was #FFFFFF").is_some(), "{:?}", laid.all());
}

#[test]
fn a_theme_with_errors_keeps_its_last_good_values_under_an_alert() {
    let laid = lay_out_open(DESKTOP, FILE, listed, |s| {
        tab(s);
        let broken = json!({"path": BRAND, "kind": "theme", "name": "brand", "errors": 1, "problems": [
            {"severity": "error", "rule": "unknown-token", "file": BRAND, "message": "no such token"}]});
        on_project(s, "models", &models(HELLO, &files_with(broken), ""));
    });
    assert!(laid.text("Showing the last good save").is_some(), "{:?}", laid.all());
    assert!(laid.text("#FFFFFF").is_some(), "{:?}", laid.all());
}

#[test]
fn no_token_set_says_there_is_no_theme() {
    let laid = lay_out(DESKTOP, tab);
    laid.shown("No theme yet").expect("the tab");
}

#[test]
fn a_theme_page_has_the_default_tag_counts_cards_and_tones() {
    let laid = lay_out_open(DESKTOP, BRAND, listed, |_| {});
    for text in [
        "brand", "Default", "Light and dark, follows the system · 5 tokens, 1 tones", BRAND, "color", "color-surface",
        "#FFFFFF", "#101010", "space-md", "Intent · 1 tones", "Copy for your agent",
    ] {
        assert!(laid.text(text).is_some(), "{text:?} among {:?}", laid.all());
    }
}

#[test]
fn the_token_set_page_says_which_theme_lacks_a_value() {
    let laid = lay_out_open(DESKTOP, TOKENS, listed, |_| {});
    for text in ["AppTokens", "The names every theme gives a value to.", "space-md: Not set in night", "#FFFFFF"] {
        assert!(laid.text(text).is_some(), "{text:?} among {:?}", laid.all());
    }
}

fn assets_json(n: usize) -> String {
    let list: Vec<Json> = (0..n)
        .map(|i| {
            json!({"path": format!("/assets/img{i:02}.png"), "width": 4, "height": 4, "bytes": 10, "format": "png", "modified": i,
                "references": if i == 1 { json!([{"file": FILE, "node": "a"}]) } else if i == 2 {
                    json!([{"file": FILE, "node": "a"}, {"file": "design/other.screen.json", "node": "b"}])
                } else { json!([]) }})
        })
        .collect();
    json!({"assets": list}).to_string()
}

fn images(s: Studio, n: usize) {
    s.side.set(crate::files::IMAGES_SIDE.to_string());
    s.images.on_event(&assets_json(n));
}

#[test]
fn images_are_newest_first_with_who_uses_them() {
    let laid = lay_out(DESKTOP, |s| images(s, 3));
    let (newest, oldest) = (laid.must_text("img02.png"), laid.must_text("img00.png"));
    assert!(newest.y < oldest.y, "{newest:?} {oldest:?}");
    laid.must_text("Used by 2 designs");
    laid.must_text("Used by hello");
    laid.must_text("Not used yet");
    laid.must_text("4×4 · 10 B");
    laid.must_text("Copy for your agent");
    assert!(laid.text("Find an image").is_none());
}

#[test]
fn an_empty_project_of_images_says_so() {
    let laid = lay_out(DESKTOP, |s| images(s, 0));
    laid.shown("No images yet").expect("empty");
    laid.shown("Add image").expect("the button");
    laid.shown("Drop images here").expect("the zone");
    let phone = lay_out(PHONE, |s| {
        s.toggle_files();
        images(s, 0)
    });
    assert!(phone.text("Drop images here").is_none(), "no dropping on a phone");
}

#[test]
fn over_twenty_images_offer_a_filter() {
    let laid = lay_out(DESKTOP, |s| {
        images(s, 21);
        s.images.filter.set("img00".into());
    });
    assert!(laid.text("img00.png").is_some() && laid.text("img20.png").is_none(), "{:?}", laid.all());
}

#[test]
fn an_upload_says_which_file_of_how_many() {
    let laid = lay_out(DESKTOP, |s| {
        images(s, 0);
        s.images.upload.set(crate::assets::Upload::Sending { name: "hero.jpg".into(), share: 0.5, at: 2, total: 3 });
    });
    laid.must_text("Adding hero.jpg · 2 of 3");
}

#[test]
fn each_refusal_reason_is_shown_for_its_file() {
    let reasons = [
        (Why::NotImage, "It isn't an image. Use png, jpg, webp, gif, svg, avif or ico."),
        (Why::TooLarge, "It's over 20 MB."),
        (Why::BadName, "Its name can't be used. Rename it and try again."),
        (Why::Stale, "This page is out of date. Reload it and try again."),
        (Why::NoAnswer, "The preview server didn't answer. Try again when it's back."),
    ];
    let laid = lay_out(DESKTOP, |s| {
        images(s, 0);
        for (i, (why, _)) in reasons.iter().enumerate() {
            s.images.refuse(format!("f{i}.txt"), why.clone());
        }
    });
    for (i, (_, text)) in reasons.iter().enumerate() {
        laid.must_text(&format!("f{i}.txt wasn't added"));
        laid.must_text(text);
    }
}
