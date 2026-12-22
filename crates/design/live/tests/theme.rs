//! Format-3 themes at run time (`design_live::theme`, spec 3868 WP-D,
//! T-5): a resolved theme installs as core tokens and palettes, follows
//! the OS scheme, and a mode switch writes only the colour tokens that
//! change, re-tints in place and keeps state and scroll; a static render
//! carries both palettes, so a page follows the reader's OS with no
//! script.
//!
//! The palette snapshot (`goldens/brand_palettes.css`) is the spec's §4.2
//! `brand` theme. Rerun with `UPDATE_GOLDENS=1` to rewrite it after an
//! intended change, and review the diff.

use std::sync::OnceLock;

use design_live::sheet::{self, Fallbacks};
use design_live::theme::{self, changed, LiveTheme};
use design_manifest::Manifest;
use design_model::v3::{self, DefaultMode, Definition, Library, ResolvedTheme, Theme, TokenSet};
use host_mock::Harness;
use runtime_core::signal;
use runtime_shared::host::report_color_scheme;
use runtime_shared::{Color, ColorScheme, Length, StyleApplication, TokenEntry, TokenValue};
use runtime_vocabulary::builders::{scroll_view, text_input, view};
use runtime_vocabulary::glue::token_value;
use serde_json::json;

fn manifest() -> &'static Manifest {
    static M: OnceLock<Manifest> = OnceLock::new();
    M.get_or_init(design_manifest::generate)
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).expect("fixture")
}

fn resolve(theme: Theme) -> ResolvedTheme {
    let mut lib = Library::new();
    lib.add(theme, TokenSet::load(&fixture("tokens.json")).unwrap());
    let (resolved, diags) = v3::resolve("brand", &lib, manifest());
    assert!(!design_model::has_errors(&diags), "{diags:?}");
    resolved.expect("resolves")
}

fn brand_json() -> serde_json::Value {
    serde_json::from_str(&fixture("brand.theme.json")).unwrap()
}

/// The fixture as written: a `serde_json::Value` sorts its keys, so
/// edited copies list their modes alphabetically.
fn brand() -> ResolvedTheme {
    resolve(Theme::load(&fixture("brand.theme.json")).unwrap())
}

fn live() -> LiveTheme {
    LiveTheme::new(&brand(), manifest()).expect("converts")
}

fn color(v: &str) -> Option<TokenValue> {
    Some(TokenValue::Color(Color(v.into())))
}

#[test]
fn a_resolved_theme_converts_to_core_tokens() {
    let t = live();
    assert_eq!(t.modes.iter().map(|m| (m.name, m.scheme)).collect::<Vec<_>>(), [
        ("light", Some(ColorScheme::Light)),
        ("dark", Some(ColorScheme::Dark))
    ]);
    let light = t.mode("light").unwrap();
    let get = |n: &str| light.entries.iter().find(|e| e.name == n).map(|e| e.value.clone());
    assert_eq!(get("color-surface"), color("#FFFFFF"));
    assert_eq!(get("spacing-md"), Some(TokenValue::Length(Length::Px(12.0))));
    assert_eq!(get("radius-pill"), Some(TokenValue::Length(Length::Full)));
    assert_eq!(get("type-body-line"), Some(TokenValue::Number(1.45)));
    assert_eq!(light.entries.len(), 19, "every token of the set, shared and per mode");
    assert_eq!(t.default_mode, DefaultMode::System);
    assert_eq!(t.palettes().len(), 2);
}

/// Derived values reach the runtime as plain colours: core never sees a
/// formula (§4.3).
#[test]
fn derived_tokens_install_as_plain_colours() {
    let mut j = brand_json();
    j["derive"] = json!({"color-border": "mix(color-surface, black, 10%)"});
    for mode in ["light", "dark"] {
        j["modes"][mode]["tokens"].as_object_mut().unwrap().remove("color-border");
    }
    let t = LiveTheme::new(&resolve(serde_json::from_value(j).unwrap()), manifest()).unwrap();
    let border = |mode: &str| t.mode(mode).unwrap().entries.iter().find(|e| e.name == "color-border").unwrap().value.clone();
    // #FFFFFF mixed 10% with black: 255 - 25.5 → 230 (round half up) = #E6E6E6.
    assert_eq!(Some(border("light")), color("#E6E6E6"));
    assert_ne!(border("light"), border("dark"), "computed per mode");
}

/// D-21: an `over` formula installs as the plain composited colour.
#[test]
fn an_over_formula_installs_as_a_plain_colour() {
    let mut j = brand_json();
    j["derive"] = json!({"color-border": "over(alpha(#7F7F8C, 14.118%), color-surface)"});
    for mode in ["light", "dark"] {
        j["modes"][mode]["tokens"].as_object_mut().unwrap().remove("color-border");
    }
    let t = LiveTheme::new(&resolve(serde_json::from_value(j).unwrap()), manifest()).unwrap();
    let border = |mode: &str| t.mode(mode).unwrap().entries.iter().find(|e| e.name == "color-border").unwrap().value.clone();
    // #7F7F8C at alpha 36 over #FFFFFF: 255 - (255 - 127)·36/255 = 236.9 → 237
    // (and 238.8 → 239 for blue).
    assert_eq!(Some(border("light")), color("#EDEDEF"));
}

#[test]
fn a_switch_writes_only_what_differs() {
    let t = live();
    let delta = changed(&t.mode("light").unwrap().entries, &t.mode("dark").unwrap().entries);
    let names: Vec<&str> = delta.iter().map(|e| e.name).collect();
    assert_eq!(names.len(), 8);
    assert!(names.iter().all(|n| n.starts_with("color-")), "only colours differ between brand's modes: {names:?}");
    let same: Vec<TokenEntry> = t.mode("light").unwrap().entries.clone();
    assert!(changed(&same, &same).is_empty());
}

#[test]
fn a_mode_only_selection_reaches_is_kept_and_a_bad_scheme_refused() {
    let mut j = brand_json();
    let mut contrast = j["modes"]["light"]["tokens"].clone();
    contrast["color-text"] = json!({"color": "#000000"});
    j["modes"]["contrast"] = json!({ "tokens": contrast });
    let t = LiveTheme::new(&resolve(serde_json::from_value(j).unwrap()), manifest()).unwrap();
    assert_eq!(t.mode("contrast").unwrap().scheme, None, "reachable by explicit selection only");
    assert_eq!(t.mode_for_scheme(ColorScheme::Auto).name, "light", "an OS that didn't say gets light");
    assert_eq!(t.mode_for_scheme(ColorScheme::Dark).name, "dark");

    let mut r = brand();
    r.modes[0].scheme = Some("sepia".into());
    assert!(LiveTheme::new(&r, manifest()).unwrap_err().contains("sepia"));
}

// ---- T-5: a mode switch in a mounted app -----------------------------------

struct App {
    h: Harness,
    handle: theme::ThemeHandle,
    text: runtime_core::Signal<String>,
    scroll: runtime_core::Signal<(f32, f32)>,
    _realized: runtime_scene::Realized<host_mock::Node>,
}

/// A scroll view holding a styled Badge root and a text input, with the
/// brand theme installed while the OS reports `scheme`.
fn mount(scheme: ColorScheme) -> App {
    host_mock::pump::install_scheduler();
    let h = Harness::new();
    let def = Definition::load(&fixture("badge.component.json")).unwrap();
    let (element, handle, text, scroll) = h.world.enter(|| {
        report_color_scheme(scheme);
        let theme = live();
        let fallbacks: Fallbacks = brand().mode("light").unwrap().values.clone();
        let handle = theme::install(theme);
        let sheets = sheet::build_sheets(&def, manifest(), &fallbacks).unwrap();
        let text = signal(String::new());
        let scroll = signal((0.0f32, 0.0f32));
        let element = scroll_view()
            .on_scroll(move |x, y| scroll.set((x, y)))
            .child(view().style(StyleApplication::new(sheets["root"].clone()).with("tone", "primary")).build())
            .child(text_input().value(text).on_change(move |s| text.set(s)).build())
            .build();
        (element, handle, text, scroll)
    });
    let realized = h.mount(element);
    h.flush();
    App { h, handle, text, scroll, _realized: realized }
}

impl App {
    fn token(&self, name: &str) -> Option<TokenValue> {
        self.h.world.enter(|| token_value(name))
    }

    /// The structural ops since the last clear: a rebuild would show here.
    fn rebuilt(&self) -> Vec<String> {
        self.h
            .ops()
            .into_iter()
            .filter(|op| ["create ", "insert ", "remove ", "destroy "].iter().any(|p| op.starts_with(p)))
            .collect()
    }

    fn token_writes(&self) -> Vec<String> {
        self.h.ops().into_iter().filter(|op| op.starts_with("update_tokens") || op.starts_with("install_tokens")).collect()
    }
}

#[test]
fn t5_a_mode_switch_changes_only_colours_and_keeps_state_and_scroll() {
    let app = mount(ColorScheme::Light);
    assert_eq!(app.handle.mode(), "light");
    assert_eq!(app.token("color-primary"), color("#3355FF"));

    // State the switch must not lose: typed text and a scroll offset.
    app.h.text_input_change(0)("hello".into());
    app.h.scroll_handler(0).expect("the scroll view's handler")(0.0, 120.0);
    app.h.flush();
    let roots = app.h.live_roots();
    app.h.clear_ops();

    let written = app.handle.select(DefaultMode::Mode("dark".into())).unwrap();
    app.h.flush();
    assert_eq!(written.len(), 8);
    assert!(written.iter().all(|n| n.starts_with("color-")), "only colour tokens are written: {written:?}");
    let writes = app.token_writes();
    assert_eq!(writes.len(), 1, "one write: {writes:?}");
    assert!(!writes[0].contains("spacing") && !writes[0].contains("radius") && !writes[0].contains("type-"), "{writes:?}");
    assert!(app.rebuilt().is_empty(), "nothing rebuilds: {:?}", app.rebuilt());
    assert_eq!(app.h.live_roots(), roots, "the same nodes");

    assert_eq!(app.token("color-primary"), color("#7B93FF"));
    assert_eq!(app.token("spacing-md"), Some(TokenValue::Length(Length::Px(12.0))));
    app.h.world.enter(|| {
        assert_eq!(app.text.get(), "hello", "state survives");
        assert_eq!(app.scroll.get(), (0.0, 120.0), "scroll survives");
    });
    assert_eq!(app.handle.choice(), DefaultMode::Mode("dark".into()));

    // Back again writes the colours back, and nothing when unchanged.
    assert_eq!(app.handle.select(DefaultMode::Mode("light".into())).unwrap().len(), 8);
    assert!(app.handle.select(DefaultMode::Mode("light".into())).unwrap().is_empty());
    assert!(app.handle.select(DefaultMode::Mode("sepia".into())).is_err());
}

#[test]
fn t5_system_mode_follows_the_os_until_a_selection() {
    let app = mount(ColorScheme::Dark);
    assert_eq!(app.handle.mode(), "dark", "starts in the mode the OS reports");
    assert_eq!(app.token("color-surface"), color("#171A20"));

    app.h.world.enter(|| report_color_scheme(ColorScheme::Light));
    app.h.flush();
    assert_eq!(app.handle.mode(), "light", "follows the OS");
    assert_eq!(app.token("color-surface"), color("#FFFFFF"));

    app.handle.select(DefaultMode::Mode("dark".into())).unwrap();
    app.h.world.enter(|| report_color_scheme(ColorScheme::Light));
    app.h.flush();
    assert_eq!(app.handle.mode(), "dark", "a selection stops following");

    app.handle.select(DefaultMode::System).unwrap();
    assert_eq!(app.handle.mode(), "light", "System picks the OS's mode again");
    app.h.world.enter(|| report_color_scheme(ColorScheme::Dark));
    app.h.flush();
    assert_eq!(app.handle.mode(), "dark", "and follows it");
}

#[test]
fn set_theme_keeps_the_selected_mode() {
    let app = mount(ColorScheme::Light);
    app.handle.select(DefaultMode::Mode("dark".into())).unwrap();
    let mut j = brand_json();
    j["modes"]["dark"]["tokens"]["color-primary"] = json!({"color": "#00FF00"});
    let other = LiveTheme::new(&resolve(serde_json::from_value(j).unwrap()), manifest()).unwrap();
    let written = app.handle.set_theme(other).unwrap();
    app.h.flush();
    assert_eq!(written, ["color-primary"], "only what differs");
    assert_eq!(app.handle.mode(), "dark");
    assert_eq!(app.token("color-primary"), color("#00FF00"));
}

// ---- T-5: both palettes in a static render ---------------------------------

/// The palette blocks of a page head: from the first `:root` on, up to
/// the first rule of a styled node, one block per line.
fn palette_css(head: &str) -> String {
    let start = head.find(":root").unwrap_or_else(|| panic!("no :root in {head}"));
    let end = head[start..].find(".ui-").map(|i| start + i).unwrap_or(head.len());
    head[start..end].replace("}:", "}\n:").replace("}@", "}\n@").replace("}}", "}}\n").replace(";--", ";\n  --")
}

#[test]
fn t5_a_static_render_carries_both_palettes() {
    let def = Definition::load(&fixture("badge.component.json")).unwrap();
    let page = backend_ssr::newcore::render_path("/", || {
        theme::install(live());
        let fallbacks: Fallbacks = brand().mode("light").unwrap().values.clone();
        let sheets = sheet::build_sheets(&def, manifest(), &fallbacks).unwrap();
        view().style(StyleApplication::new(sheets["root"].clone()).with("tone", "primary")).build()
    });
    let head = page.head_css;
    let dark = head.find("@media (prefers-color-scheme: dark)").unwrap_or_else(|| panic!("no dark block: {head}"));
    assert!(head[dark..].contains("--color-primary:#7B93FF"), "the dark palette's colours: {head}");
    assert!(head.contains("--color-primary:#3355FF"), "the light palette's colours: {head}");

    let snapshot = palette_css(&head);
    let path = format!("{}/tests/goldens/brand_palettes.css", env!("CARGO_MANIFEST_DIR"));
    if std::env::var_os("UPDATE_GOLDENS").is_some() {
        std::fs::write(&path, &snapshot).unwrap();
    }
    let golden = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(snapshot, golden, "the brand palettes' SSR head changed; rerun with UPDATE_GOLDENS=1 and review");
}
