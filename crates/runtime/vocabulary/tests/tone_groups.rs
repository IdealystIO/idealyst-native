//! Tone groups in `#[derive(Tokens)]` (T-15, runtime half): a theme field
//! `#[tokens(tones)] intent: ToneGroup<Intent>` installs
//! `intent-<key>-<token>` for every tone it defines, and a sheet names a
//! tone's token by key with `t.intent(tone).solid_bg()`, for the theme's
//! own tones and for keys only an app installs.

use runtime_macros::{stylesheet, Tokens};
use runtime_shared::{StyleApplication, TokenValue};
use runtime_vocabulary::glue::{Color, Length, TokenTheme, Tokens};
use runtime_vocabulary::tokens::{ToneGroup, ToneKey};
use runtime_world::World;

/// The tokens every tone of the `intent` group defines.
#[derive(Tokens, Clone, Debug, PartialEq)]
pub struct Intent {
    pub solid_bg: Color,
    pub solid_fg: Color,
    pub soft_bg: Color,
}

#[derive(Tokens, Clone, Debug, PartialEq)]
pub struct Spacing {
    pub md: Length,
}

#[derive(Tokens, Clone, Debug, PartialEq)]
#[tokens(default = light)]
pub struct ToneTheme {
    pub surface: Color,
    #[tokens(tones)]
    pub intent: ToneGroup<Intent>,
    pub space: Spacing,
}

fn intent(solid: &str, fg: &str, soft: &str) -> Intent {
    Intent { solid_bg: solid.into(), solid_fg: fg.into(), soft_bg: soft.into() }
}

fn light() -> ToneTheme {
    ToneTheme {
        surface: "#ffffff".into(),
        intent: ToneGroup::new()
            .tone("primary", intent("#3355ff", "#ffffff", "#e8ecff"))
            .tone("danger", intent("#d12c3c", "#ffffff", "#fdeaec")),
        space: Spacing { md: 12.0.into() },
    }
}

/// `light` plus an app tone the default theme lacks.
fn with_brand() -> ToneTheme {
    light().with(|t| t.intent.set("brand", intent("#7a3cff", "#ffffff", "#f0e8ff")))
}

fn color(v: &str) -> TokenValue {
    TokenValue::Color(Color(v.into()))
}

fn installed(world: &World, name: &str) -> Option<TokenValue> {
    world.enter(|| runtime_vocabulary::glue::token_value(name))
}

/// A stand-in for idea-theme's `ToneRef`: anything with a key.
struct Tone(&'static str);

impl ToneKey for Tone {
    fn tone_key(&self) -> &str {
        self.0
    }
}

stylesheet! {
    pub BrandButton<ToneTheme> {
        base(t) {
            background: t.intent("brand").solid_bg(),
            color: t.intent("brand").solid_fg(),
        }
    }
}

// ===========================================================================
// Names
// ===========================================================================

/// T-15: the accessor yields `intent-<key>-<token>` for a tone of the
/// default theme and for any other key.
#[test]
fn tone_accessor_names_group_key_token() {
    let t = ToneTheme::tokens();
    assert_eq!(t.intent("primary").solid_bg().name(), Some("intent-primary-solid-bg"));
    assert_eq!(t.intent(&Tone("danger")).soft_bg().name(), Some("intent-danger-soft-bg"));
    assert_eq!(t.intent(String::from("brand")).solid_fg().name(), Some("intent-brand-solid-fg"), "an app tone");
}

/// Tone groups add no static names: the name table holds the fixed
/// tokens only, and the tone group does not shift the offsets after it.
#[test]
fn tone_groups_stay_out_of_the_static_name_table() {
    assert_eq!(ToneTheme::NAMES, ["surface", "space-md"]);
    assert_eq!(ToneTheme::PATHS, ["surface", "space.md"]);
    assert_eq!(<ToneTheme as runtime_vocabulary::glue::TokenField>::TONE_GROUPS, 1);
    assert_eq!(ToneTheme::tokens().space.md().name(), Some("space-md"));
}

#[test]
fn a_prefix_leads_tone_names() {
    #[derive(Tokens, Clone)]
    #[tokens(default = prefixed, prefix = "app")]
    struct Prefixed {
        #[tokens(tones, rename = "tone")]
        tones: ToneGroup<Intent>,
    }
    fn prefixed() -> Prefixed {
        Prefixed { tones: ToneGroup::new().tone("primary", intent("#000000", "#111111", "#222222")) }
    }
    assert_eq!(Prefixed::tokens().tone("primary").soft_bg().name(), Some("app-tone-primary-soft-bg"));
    let names: Vec<&str> = prefixed().token_entries().iter().map(|e| e.name).collect();
    assert_eq!(names, ["app-tone-primary-solid-bg", "app-tone-primary-solid-fg", "app-tone-primary-soft-bg"]);
}

/// A tone group inside a nested set takes the set's segment, and a
/// flattened set's groups keep their own names.
#[test]
fn nested_and_flattened_groups_name_from_the_root() {
    #[derive(Tokens, Clone)]
    struct Colors {
        text: Color,
        #[tokens(tones)]
        intent: ToneGroup<Intent>,
    }
    #[derive(Tokens, Clone)]
    #[tokens(default = base)]
    struct Base {
        color: Colors,
    }
    fn base() -> Base {
        Base {
            color: Colors {
                text: "#000000".into(),
                intent: ToneGroup::new().tone("primary", intent("#010101", "#020202", "#030303")),
            },
        }
    }
    #[derive(Tokens, Clone)]
    #[tokens(default = app)]
    struct App {
        #[tokens(flatten)]
        base: Base,
        #[tokens(tones)]
        category: ToneGroup<Intent>,
    }
    fn app() -> App {
        App { base: base(), category: ToneGroup::new().tone("red", intent("#ff0000", "#ffffff", "#ffeeee")) }
    }
    let t = App::tokens();
    assert_eq!(t.color.intent("primary").solid_bg().name(), Some("color-intent-primary-solid-bg"));
    assert_eq!(t.category("red").soft_bg().name(), Some("category-red-soft-bg"));
    assert_eq!(t.category("red").soft_bg().value(), &Color("#ffeeee".into()), "the second group's own fallback");
    let names: Vec<&str> = app().token_entries().iter().map(|e| e.name).collect();
    assert_eq!(
        names,
        [
            "color-text",
            "color-intent-primary-solid-bg",
            "color-intent-primary-solid-fg",
            "color-intent-primary-soft-bg",
            "category-red-solid-bg",
            "category-red-solid-fg",
            "category-red-soft-bg",
        ]
    );
}

// ===========================================================================
// Fallbacks
// ===========================================================================

/// The fallback is the default theme's member for the key, or the group's
/// first member for a key the default theme lacks.
#[test]
fn tone_fallbacks_come_from_the_default_member_or_the_first() {
    let t = ToneTheme::tokens();
    assert_eq!(t.intent("danger").solid_bg().value(), &Color("#d12c3c".into()));
    assert_eq!(t.intent("brand").solid_bg().value(), &Color("#3355ff".into()), "first member: primary");
}

/// An installed app tone wins over the first-member fallback: the sheet
/// naming `brand` paints brand's colours once a theme defining it is in.
#[test]
fn an_installed_app_tone_resolves_to_its_own_values() {
    let world = World::new();
    world.enter(|| ToneTheme::install(with_brand()));
    world.flush();
    world.enter(|| {
        assert_eq!(ToneTheme::tokens().intent("brand").solid_bg().resolve(), Color("#7a3cff".into()));
    });
    let rules = world.enter(|| runtime_shared::resolve_style(&StyleApplication::new(brand_button_style())));
    let bg = rules.background.clone().expect("background set");
    assert_eq!(bg.name(), Some("intent-brand-solid-bg"));
    world.enter(|| assert_eq!(bg.resolve(), Color("#7a3cff".into())));
}

/// A key in neither the default theme nor the installed tokens warns once
/// per group and key (debug builds): a typo must not quietly paint the
/// first tone.
#[cfg(debug_assertions)]
#[test]
fn an_unresolved_tone_key_warns_once() {
    let world = World::new();
    world.enter(|| ToneTheme::install(light()));
    world.flush();
    world.enter(|| {
        let _ = ToneTheme::tokens().intent("primray").solid_bg();
        let _ = ToneTheme::tokens().intent("primray").soft_bg();
        let _ = ToneTheme::tokens().intent("danger").solid_bg();
    });
    let warned = runtime_vocabulary::tokens::__take_tone_warnings();
    assert_eq!(warned, [("intent".to_string(), "primray".to_string())]);
}

// ===========================================================================
// Install / swap
// ===========================================================================

#[test]
fn install_and_set_write_every_tone_token() {
    let world = World::new();
    world.enter(|| ToneTheme::install(light()));
    world.flush();
    assert_eq!(installed(&world, "intent-primary-solid-bg"), Some(color("#3355ff")));
    assert_eq!(installed(&world, "intent-danger-soft-bg"), Some(color("#fdeaec")));
    assert_eq!(installed(&world, "intent-brand-solid-bg"), None);
    assert_eq!(installed(&world, "space-md"), Some(TokenValue::Length(Length::Px(12.0))));

    world.enter(|| ToneTheme::set(with_brand()));
    world.flush();
    assert_eq!(installed(&world, "intent-brand-solid-bg"), Some(color("#7a3cff")), "a theme's added tone");
    assert_eq!(installed(&world, "intent-primary-solid-bg"), Some(color("#3355ff")));
}

/// A palette (static render) carries the tone tokens too.
#[test]
fn a_palette_carries_the_tone_tokens() {
    let palette = with_brand().palette("light", None);
    let names: Vec<&str> = palette.tokens.iter().map(|e| e.name).collect();
    assert!(names.contains(&"intent-brand-soft-bg"), "{names:?}");
    assert_eq!(names.len(), 2 + 3 * 3);
}

/// The catalog lists the default theme's tone members.
#[test]
fn the_catalog_lists_default_tone_members() {
    let rows = runtime_vocabulary::tokens::__catalog_rows::<ToneTheme>();
    let row = rows.iter().find(|r| r.name == "intent-danger-solid-fg").expect("danger listed");
    assert_eq!(row.path, "intent.danger.solid_fg");
    assert_eq!(row.namespace, "intent");
    assert_eq!(row.default_value, "#ffffff");
    assert!(!rows.iter().any(|r| r.name.starts_with("intent-brand")), "only the default theme's tones");
}

#[test]
#[should_panic(expected = "lowercase kebab case")]
fn a_tone_key_must_be_kebab_case() {
    let _ = ToneGroup::new().tone("Brand", intent("#000000", "#000000", "#000000"));
}
