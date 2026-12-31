//! T-30 points 1 and 2 (docs/specs/3868-design-primitives.md §12): idea's
//! themes, read from their source, equal what an app installs, token by
//! token and byte for byte.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::OnceLock;

use design_manifest::Manifest;
use design_model::v3::{resolve, Library, ResolvedTheme, Theme, TokenSet};
use design_model::vocab::{SourceCatalog, SourceTheme};
use design_source::Reader;
use idea_theme::extensible::{register_tone, ToneRef};
use idea_theme::{color_token, dark_theme, install_idea_theme, light_theme, tone, IdeaThemeRef, ThemeTokens, TokenEntry, TokenValue};
use runtime_core::color::{parse, Rgba};
use runtime_core::{Length, Tokens};
use serde_json::{json, Value as Json};

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

/// The stock preview's crate depends on the kit, under its own names.
fn kit() -> &'static SourceCatalog {
    static KIT: OnceLock<SourceCatalog> = OnceLock::new();
    KIT.get_or_init(|| {
        let s = Reader::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../preview").canonicalize().unwrap(), manifest().clone()).read();
        assert_eq!(s.problems, Vec::new());
        s.catalog.clone()
    })
}

fn theme<'a>(catalog: &'a SourceCatalog, path: &str) -> &'a SourceTheme {
    catalog.theme(path).unwrap_or_else(|| panic!("no {path} in {:?}", catalog.themes.iter().map(SourceTheme::path).collect::<Vec<_>>()))
}

fn resolved(themes: &[SourceTheme], extra: Option<(Theme, TokenSet)>, name: &str) -> ResolvedTheme {
    let mut lib = Library::new();
    for t in themes {
        lib.add(t.theme.clone(), t.tokens.clone());
    }
    if let Some((theme, tokens)) = extra {
        lib.add(theme, tokens);
    }
    let (r, found) = resolve(name, &lib, manifest());
    assert!(!design_model::has_errors(&found), "{name}: {found:#?}");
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
        TokenValue::Length(l) => Meaning::Length(*l),
        TokenValue::Number(n) => Meaning::Number(*n),
    }
}

fn data_meaning(v: &Json) -> Meaning {
    if let Some(c) = v["color"].as_str() {
        return Meaning::Color(parse(c).unwrap_or_else(|e| panic!("`{c}`: {e:?}")));
    }
    if let Some(px) = v["px"].as_f64() {
        return Meaning::Length(Length::Px(px as f32));
    }
    if v["full"] == json!(true) {
        return Meaning::Length(Length::Full);
    }
    if let Some(n) = v["number"].as_f64() {
        return Meaning::Number(n as f32);
    }
    panic!("unexpected value {v}");
}

/// Every token `rust` installs has its value in `data`'s mode, and the two
/// name the same ones.
fn compare(mode: &str, rust: &[TokenEntry], data: &ResolvedTheme) {
    let values = &data.mode(mode).unwrap_or_else(|| panic!("no mode `{mode}`")).values;
    let mut failures = Vec::new();
    for e in rust {
        match values.get(e.name) {
            None => failures.push(format!("{}: Rust installs it, its source gives none", e.name)),
            Some(v) if data_meaning(v) != rust_meaning(&e.value) => {
                failures.push(format!("{}: Rust {:?}, its source {v}", e.name, e.value))
            }
            Some(_) => {}
        }
    }
    for name in values.keys().filter(|name| !rust.iter().any(|e| e.name == **name)) {
        failures.push(format!("{name}: in the source, not installed by Rust"));
    }
    assert!(failures.is_empty(), "{mode}: {} differences:\n{}", failures.len(), failures.join("\n"));
}

#[test]
fn ideas_theme_reads_from_source_as_it_installs_light_and_dark() {
    let data = resolved(&kit().themes, None, "idea_theme::idea");
    compare("light", &IdeaThemeRef::new(light_theme()).tokens(), &data);
    compare("dark", &IdeaThemeRef::new(dark_theme()).tokens(), &data);
    assert_eq!(data.mode("light").unwrap().scheme.as_deref(), Some("light"));
    assert_eq!(data.mode("dark").unwrap().scheme.as_deref(), Some("dark"));
    assert_eq!(data.groups["intent"].members, ["primary", "secondary", "neutral", "success", "danger", "warning", "info"]);
    assert_eq!(data.groups["palette"].members.len(), 12 + 7, "the hues and the intents");
    // The derive's own install says the same as idea's, whose soft steps it
    // makes from each theme's overlays.
    for (mode, theme) in [("light", light_theme()), ("dark", dark_theme())] {
        compare(mode, &theme.token_entries(), &data);
    }
}

/// D-21's table: the soft fills' hover and pressed steps, every one, as
/// `over` derives them and as idea's Rust composite installs them.
#[test]
fn the_soft_fill_steps_derive_byte_exact() {
    let data = resolved(&kit().themes, None, "idea_theme::idea");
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
    let steps: Vec<_> = theme(kit(), "idea_theme::idea").theme.derive.keys().filter(|k| k.starts_with("intent.")).map(str::to_string).collect();
    assert_eq!(steps, ["intent.*.soft-bg-hover", "intent.*.soft-bg-pressed"], "one formula for every intent");
}

#[test]
fn idea_ui_layouts_theme_reads_with_its_prefix() {
    let layout = theme(kit(), "idea_ui_layout::layout");
    assert_eq!(layout.fns, BTreeMap::from([("standard".to_string(), "idea_ui_layout::LayoutTheme::standard".to_string())]));
    let data = resolved(&kit().themes, None, "idea_ui_layout::layout");
    compare("standard", &idea_ui_layout::LayoutTheme::standard().token_entries(), &data);
    assert!(data.kinds.keys().all(|name| name.starts_with("layout-")), "{:?}", data.kinds);
}

// An app tone registered with `register_tone` installs its colours under
// both groups' names, and a theme file extending idea's with the same tone
// resolves those names to the same colours: a component's tone template
// (`intent-{tone}-solid-bg`) reads one value whichever side installed it.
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
        "format": 3, "kind": "theme", "name": "hype", "extends": "idea_theme::idea",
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
    let tokens = theme(kit(), "idea_theme::idea").tokens.clone();
    let data = resolved(&kit().themes, Some((hype_theme(), tokens)), "hype");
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
