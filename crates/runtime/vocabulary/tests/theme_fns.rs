//! `#[theme]` fns and `derived!` in an app (T-30 of
//! docs/specs/3868-design-primitives.md): the fn installs like any other,
//! and a formula is computed from what the theme ends up holding.

use runtime_macros::{derived, theme, Tokens};
use runtime_shared::TokenValue;
use runtime_vocabulary::glue::{Color, Length, TokenTheme, Tokens};
use runtime_vocabulary::tokens::{Derived, ToneGroup};
use runtime_world::World;

#[derive(Tokens, Clone)]
#[tokens(default = acme_light, prefix = "acme")]
pub struct Acme {
    pub color: Colors,
    pub intent: Intents,
    pub swatch: Swatches,
    #[tokens(tones)]
    pub badge: ToneGroup<Tone>,
    pub radius: Length,
    /// Not a token, so any expression.
    #[tokens(skip)]
    pub label: String,
}

#[derive(Tokens, Clone)]
pub struct Colors {
    pub paper: Color,
    pub border: Color,
    pub border_strong: Derived<Color>,
    /// From a colour that is itself a formula.
    pub edge: Derived<Color>,
}

#[derive(Tokens, Clone)]
#[tokens(computed(faint: Color = "alpha(self.bg, 50%)"))]
pub struct Tone {
    pub bg: Color,
    pub hover: Derived<Color>,
}

/// A namespace that is a tone group, its members' own fields kept.
#[derive(Tokens, Clone)]
#[tokens(tones, computed(pressed: Color = "darken(self.bg, 20%)"))]
pub struct Intents {
    pub primary: Tone,
    pub danger: Tone,
}

#[derive(Tokens, Clone)]
#[tokens(tones, also = "intent")]
pub struct Swatches {
    pub blue: Tone,
}

const PAPER: &str = "#FFFFFF";

fn tone(bg: &str) -> Tone {
    Tone { bg: bg.into(), hover: derived!(mix(self.bg, black, 10%)) }
}

#[theme(name = "acme", mode = "light", scheme = "light")]
pub fn acme_light() -> Acme {
    Acme {
        color: Colors {
            paper: PAPER.into(),
            border: "#DADDE3".into(),
            border_strong: derived!(mix(color.border, black, 10%)),
            edge: derived!(darken(color.border_strong, 50%)),
        },
        intent: Intents { primary: tone("#3355FF"), danger: tone("#D12C3C") },
        swatch: Swatches { blue: tone("#0000FF") },
        badge: ToneGroup::new().tone("new", tone("#00FF00")),
        radius: Length::Px(4.0),
        label: ["ac", "me"].concat(),
    }
}

#[theme(name = "acme", mode = "dark", scheme = "dark")]
pub fn acme_dark() -> Acme {
    let light = acme_light();
    Acme { color: Colors { border: "#202020".into(), ..light.color }, ..light }
}

fn color(theme: &impl TokenTheme, name: &str) -> String {
    let entries = theme.token_entries();
    let e = entries.iter().find(|e| e.name == name);
    match &e.unwrap_or_else(|| panic!("no `{name}`: {:?}", entries.iter().map(|e| e.name).collect::<Vec<_>>())).value {
        TokenValue::Color(c) => c.0.to_string(),
        other => panic!("`{name}`: {other:?}"),
    }
}

#[test]
fn a_formula_follows_a_theme_that_recolours_its_base() {
    assert_eq!(color(&acme_light(), "acme-color-border-strong"), "#C4C7CC");
    assert_eq!(color(&acme_light(), "acme-color-edge"), "#626466");
    // `..light.color` took the formula along, not the light shade.
    assert_eq!(color(&acme_dark(), "acme-color-border-strong"), "#1D1D1D");
    assert_eq!(color(&acme_dark(), "acme-color-edge"), "#0F0F0F");
    // A plain override too.
    let red = acme_light().with(|t| t.color.border = "#FF0000".into());
    assert_eq!(color(&red, "acme-color-border-strong"), "#E60000");
}

#[test]
fn a_value_set_directly_wins_over_the_formula() {
    let t = acme_light().with(|t| t.color.border_strong = "#A3A3A0".into());
    assert_eq!(color(&t, "acme-color-border-strong"), "#A3A3A0");
    assert_eq!(color(&t, "acme-color-edge"), "#525250");
}

#[test]
fn a_swap_installs_the_new_themes_shade() {
    let world = World::new();
    let read = |name: &str| world.enter(|| runtime_vocabulary::glue::token_value(name));
    world.enter(|| Acme::install(acme_light()));
    assert_eq!(read("acme-color-border-strong"), Some(TokenValue::Color("#C4C7CC".into())));
    world.enter(|| Acme::set(acme_dark()));
    world.flush();
    assert_eq!(read("acme-color-border-strong"), Some(TokenValue::Color("#1D1D1D".into())));
    assert_eq!(read("acme-intent-danger-pressed"), Some(TokenValue::Color("#A72330".into())));
}

/// `self.` is the tone's own token, whichever way the group is declared.
#[test]
fn self_names_the_same_tones_token() {
    let t = acme_light();
    for (tone, hover, faint) in [
        ("intent-primary", "#2E4DE6", "#3355FF80"),
        ("intent-danger", "#BC2836", "#D12C3C80"),
        ("swatch-blue", "#0000E6", "#0000FF80"),
        ("badge-new", "#00E600", "#00FF0080"),
    ] {
        assert_eq!(color(&t, &format!("acme-{tone}-hover")), hover);
        assert_eq!(color(&t, &format!("acme-{tone}-faint")), faint);
    }
}

/// `also` gives a group the other's members, reading the other's tokens.
#[test]
fn also_mirrors_the_other_groups_members() {
    let t = acme_light().with(|t| t.intent.danger.bg = "#101010".into());
    assert_eq!(color(&t, "acme-swatch-danger-bg"), "#101010");
    assert_eq!(color(&t, "acme-swatch-danger-hover"), color(&t, "acme-intent-danger-hover"));
    assert_eq!(color(&t, "acme-swatch-danger-faint"), "#10101080");
    // `pressed` is the intents' own.
    assert!(t.token_entries().iter().all(|e| e.name != "acme-swatch-danger-pressed"));
}

/// A formula in a set another one embeds names the embedded set's tokens.
#[test]
fn a_formula_in_a_flattened_set_reads_the_apps_value() {
    #[derive(Tokens, Clone)]
    #[tokens(default = base)]
    pub struct Base {
        pub ink: Color,
        pub muted: Derived<Color>,
    }
    fn base() -> Base {
        Base { ink: "#000000".into(), muted: derived!(lighten(ink, 50%)) }
    }
    #[derive(Tokens, Clone)]
    #[tokens(default = app)]
    pub struct App {
        #[tokens(flatten)]
        pub base: Base,
        pub brand: Derived<Color>,
    }
    fn app() -> App {
        App { base: Base { ink: "#804020".into(), ..base() }, brand: derived!(alpha(ink, 25%)) }
    }
    assert_eq!(color(&app(), "muted"), "#C0A090");
    assert_eq!(color(&app(), "brand"), "#80402040");
}

/// An app draws without a colour it can't read, and so does what is made
/// from it.
#[test]
fn a_formula_over_an_unreadable_colour_counts_it_as_transparent() {
    let t = acme_light().with(|t| t.color.border = "not-a-colour".into());
    assert_eq!(color(&t, "acme-color-border-strong"), "#0000001A");
}

fn with_strong(strong: Derived<Color>) -> Acme {
    acme_light().with(|t| t.color.border_strong = strong)
}

#[test]
#[should_panic(expected = "names `acme-color-bordr`, which the theme lacks")]
fn a_formula_naming_no_token_panics() {
    with_strong(derived!(mix(color.bordr, black, 10%))).token_entries();
}

#[test]
#[should_panic(expected = "acme-color-border-strong → acme-color-edge → acme-color-border-strong")]
fn a_formula_that_reads_itself_panics() {
    with_strong(derived!(darken(color.edge, 10%))).token_entries();
}

#[test]
#[should_panic(expected = "reads `acme-radius`, which isn't a colour")]
fn a_formula_over_a_length_panics() {
    with_strong(derived!(darken(radius, 10%))).token_entries();
}
