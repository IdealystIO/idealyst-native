//! T-11 of docs/specs/3868-design-primitives.md: idea-theme as data equals
//! Rust.
//!
//! - The files in `design/` are what [`design_data`] writes from the Rust
//!   themes (regenerate with `IDEA_THEME_BLESS_DATA=1`).
//! - Resolved through the design model (`extends`, modes, tone groups,
//!   `derive`), every token and tone token of the light and dark modes
//!   equals, byte for byte, the value idea-theme's Rust installs for the
//!   stock light and dark themes, and the two sides name the same tokens.
//!   That covers the 28 soft-fill hover and pressed steps, which the data
//!   derives with `over` (D-21).
//! - An app tone registered with `register_tone` installs its colours
//!   under both groups' names, and a data theme extending `idea` with the
//!   same tone resolves those names to the same colours: a component's
//!   tone template (`intent-{tone}-solid-bg`) reads one value whichever
//!   side installed it.

use std::sync::OnceLock;

use design_manifest::Manifest;
use design_model::check::Severity;
use design_model::v3::theme::{resolve, Library, ResolvedTheme, Theme, TokenSet};
use idea_theme::design_data::{self, THEME_PATH, TOKEN_SET_PATH};
use idea_theme::extensible::{register_tone, ToneRef};
use idea_theme::{color_token, dark_theme, install_idea_theme, light_theme, tone, IdeaThemeRef, ThemeTokens, TokenValue};
use runtime_core::color::{parse, Rgba};
use runtime_core::Length;
use serde_json::{json, Value as Json};

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

fn path(rel: &str) -> String {
    format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"))
}

/// The checked-in files, after checking they are the export's output.
/// Once per test binary, so the tests (run in parallel) don't race on the
/// regenerate path.
fn files() -> (TokenSet, Theme) {
    static FILES: OnceLock<(TokenSet, Theme)> = OnceLock::new();
    FILES.get_or_init(load_files).clone()
}

fn load_files() -> (TokenSet, Theme) {
    let pairs = [(TOKEN_SET_PATH, design_data::token_set_json()), (THEME_PATH, design_data::theme_json())];
    for (rel, want) in &pairs {
        if std::env::var_os("IDEA_THEME_BLESS_DATA").is_some() {
            let p = path(rel);
            std::fs::create_dir_all(std::path::Path::new(&p).parent().unwrap()).unwrap();
            std::fs::write(&p, want).unwrap();
        }
        let got = std::fs::read_to_string(path(rel)).unwrap_or_default();
        assert!(got == *want, "{rel} is not what design_data writes; regenerate with IDEA_THEME_BLESS_DATA=1");
    }
    (TokenSet::load(&pairs[0].1).expect("token set loads"), Theme::load(&pairs[1].1).expect("theme loads"))
}

fn resolved(extra: Option<Theme>, name: &str) -> ResolvedTheme {
    let (set, theme) = files();
    let mut lib = Library::new();
    lib.add(theme, set.clone());
    if let Some(t) = extra {
        lib.add(t, set);
    }
    let (r, diags) = resolve(name, &lib, manifest());
    let errors: Vec<_> = diags.iter().filter(|d| matches!(d.severity, Severity::Error)).collect();
    assert!(errors.is_empty(), "{name}: {errors:#?}");
    r.expect("resolves")
}

/// What a value means, for comparing the two sides: a colour as the
/// framework parses it, a length as a `Length`.
#[derive(Debug, PartialEq)]
enum Meaning {
    Color(Rgba),
    Length(Length),
    Number(f32),
}

fn rust_meaning(v: &TokenValue) -> Meaning {
    match v {
        TokenValue::Color(c) => Meaning::Color(parse(&c.0).unwrap_or_else(|e| panic!("`{}`: {e:?}", c.0))),
        TokenValue::Length(l) => Meaning::Length(l.clone()),
        TokenValue::Number(n) => Meaning::Number(*n),
    }
}

fn data_meaning(v: &Json) -> Meaning {
    if let Some(c) = v.get("color").and_then(Json::as_str) {
        return Meaning::Color(parse(c).unwrap_or_else(|e| panic!("`{c}`: {e:?}")));
    }
    if let Some(px) = v.get("px").and_then(Json::as_f64) {
        return Meaning::Length(Length::Px(px as f32));
    }
    if v.get("full") == Some(&json!(true)) {
        return Meaning::Length(Length::Full);
    }
    if let Some(n) = v.get("number").and_then(Json::as_f64) {
        return Meaning::Number(n as f32);
    }
    panic!("unexpected value {v}");
}

fn compare(mode: &str, rust: Vec<idea_theme::TokenEntry>, data: &ResolvedTheme) {
    let values = &data.mode(mode).unwrap_or_else(|| panic!("no mode `{mode}`")).values;
    let mut failures = Vec::new();
    for e in &rust {
        match values.get(e.name) {
            None => failures.push(format!("{}: Rust installs it, the data has none", e.name)),
            Some(v) if data_meaning(v) != rust_meaning(&e.value) => {
                failures.push(format!("{}: Rust {:?}, data {v}", e.name, e.value))
            }
            Some(_) => {}
        }
    }
    for name in values.keys() {
        if !rust.iter().any(|e| e.name == name) {
            failures.push(format!("{name}: in the data, not installed by Rust"));
        }
    }
    assert!(failures.is_empty(), "{mode}: {} differences:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn every_token_of_the_data_equals_the_rust_install_light_and_dark() {
    let data = resolved(None, "idea");
    compare("light", IdeaThemeRef::new(light_theme()).tokens(), &data);
    compare("dark", IdeaThemeRef::new(dark_theme()).tokens(), &data);
    assert_eq!(data.mode("light").unwrap().scheme.as_deref(), Some("light"));
    assert_eq!(data.mode("dark").unwrap().scheme.as_deref(), Some("dark"));
    // The two tone groups, as idea names them.
    assert_eq!(data.groups["intent"].members, ["primary", "secondary", "neutral", "success", "danger", "warning", "info"]);
    assert_eq!(data.groups["palette"].members.len(), 12 + 7, "the hues and the intents");
}

/// D-21's table: the soft fills' hover and pressed steps, every one, as
/// `over` derives them and as idea's Rust composite installs them.
#[test]
fn the_soft_fill_steps_derive_byte_exact() {
    let data = resolved(None, "idea");
    let mut seen = 0;
    for (mode, theme) in [("light", light_theme()), ("dark", dark_theme())] {
        let rust = IdeaThemeRef::new(theme).tokens();
        let values = &data.mode(mode).unwrap().values;
        for intent in idea_theme::INTENT_NAMES {
            for step in ["hover", "pressed"] {
                let name = format!("intent-{intent}-soft-bg-{step}");
                let r = rust.iter().find(|e| e.name == name).expect("installed");
                assert_eq!(data_meaning(&values[&name]), rust_meaning(&r.value), "{mode} {name}");
                seen += 1;
            }
        }
    }
    assert_eq!(seen, 28);
}

tone! {
    Hype using self, theme {
        key = "hype",
        fill_bg = color_token!("hype-fill", "#ff00aa"),
        fill_fg = color_token!("hype-fill-fg", "#ffffff"),
        soft_bg = color_token!("hype-soft", "rgba(255, 0, 170, 0.15)"),
        soft_fg = color_token!("hype-soft-fg", "#660044"),
        stroke_color = color_token!("hype-stroke", "#ff66cc"),
        stroke_fg = color_token!("hype-stroke-fg", "#cc0088"),
        ghost_fg = color_token!("hype-ghost-fg", "#cc0088"),
        disabled = theme.colors().text_muted.clone(),
        focus_ring = theme.colors().focus_ring.clone(),
    }
}

/// The same tone as data: a theme extending `idea` with a `hype` member in
/// both groups (the hover steps left to `idea`'s formulas).
fn hype_theme() -> Theme {
    let six = json!({
        "solid-bg": {"color": "#FF00AA"}, "solid-text": {"color": "#FFFFFF"},
        "soft-bg": {"color": "#FF00AA26"}, "soft-text": {"color": "#660044"},
        "fg": {"color": "#CC0088"}, "border": {"color": "#FF66CC"}
    });
    serde_json::from_value(json!({
        "format": 3, "kind": "theme", "name": "hype", "extends": "idea",
        "tones": { "intent": { "members": { "hype": six } }, "palette": { "members": { "hype": six } } }
    }))
    .expect("a theme")
}

#[test]
fn a_registered_tone_installs_the_group_tokens_its_data_form_resolves() {
    let world = runtime_core::__World::new();
    world.enter(|| {
        install_idea_theme(light_theme());
        // Registered after the install: its tokens arrive now.
        register_tone(Hype);
    });
    world.flush();
    let data = resolved(Some(hype_theme()), "hype");
    let values = &data.mode("light").unwrap().values;
    let names: Vec<String> = ["solid-bg", "solid-text", "soft-bg", "soft-text", "fg", "border", "soft-bg-hover", "soft-bg-pressed"]
        .iter()
        .map(|t| format!("intent-hype-{t}"))
        .chain(["solid-bg", "solid-text", "soft-bg", "soft-text", "fg", "border"].iter().map(|t| format!("palette-hype-{t}")))
        .collect();
    for name in &names {
        let installed = world
            .enter(|| runtime_core::token_value(name))
            .unwrap_or_else(|| panic!("{name}: not installed"));
        assert_eq!(rust_meaning(&installed), data_meaning(&values[name]), "{name}");
    }
    // And the palette (what a static render serializes) carries them too.
    let palette = IdeaThemeRef::new(light_theme()).tokens();
    for name in &names {
        assert!(palette.iter().any(|e| e.name == name), "{name} missing from the theme's token list");
    }
    // A tone is drawn by key: the accessor and the template agree.
    let hype: ToneRef = Hype.into();
    assert_eq!(runtime_vocabulary::tokens::ToneKey::tone_key(&hype), "hype");
}
