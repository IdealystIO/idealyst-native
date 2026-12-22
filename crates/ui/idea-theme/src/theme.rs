//! The theme abstraction — a *trait* idea-ui's stylesheets consume
//! and that downstream code is free to implement on any struct.
//!
//! The framework stores the active theme as `Rc<dyn Any>` and
//! stylesheets downcast at the closure boundary. To preserve that
//! contract while letting apps swap in their own theme types, idea-ui
//! wraps every active theme in [`IdeaThemeRef`] — a concrete `Any`
//! type that holds a trait object. Stylesheet closures receive
//! `&IdeaThemeRef`, then call trait methods on it; the trait dispatch
//! happens once per resolution, not once per property.
//!
//! # Color organization
//!
//! Colors are split into:
//!
//! - **Neutrals**: page background, surfaces, text colors, borders,
//!   focus ring, overlay — independent of intent.
//! - **Intent palettes**: one [`IntentColors`] block per built-in
//!   intent (Primary, Secondary, Neutral, Success, Danger, Warning,
//!   Info). Each block carries the tokens every intent-aware
//!   component needs to render across the three visual `kind`s
//!   (Solid, Soft, Outlined / Ghost).

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use runtime_core::{watch, Color, FontFamily, Length, Subscription, Tokenized, Tokens};
use crate::theme_runtime::{ThemeTokens, TokenEntry, TokenValue};

runtime_tls::thread_local! {
    /// Owns [`install_idea_theme_reactive`]'s theme `watch` for the process
    /// lifetime. The install runs outside any render scope (app boot, tests,
    /// top-level binaries), so the subscription is caller-owned and this is
    /// the caller. Single-slot, so repeated installs supersede rather than
    /// leak — same posture as `theme_runtime::INSTALL_THEMES_KEEPALIVE`.
    static REACTIVE_THEME_KEEPALIVE: RefCell<Option<Subscription>> = const { RefCell::new(None) };

    /// The light/dark pair [`install_idea_theme_schemes`] installed, for
    /// [`set_idea_color_scheme`] to switch between.
    static SCHEMES: RefCell<Option<(Rc<dyn IdeaTheme>, Rc<dyn IdeaTheme>)>> = const { RefCell::new(None) };

    /// The scheme the app chose through [`set_idea_color_scheme`] /
    /// [`install_idea_theme_schemes`] (which chooses `Auto`). `None` once
    /// it installs a theme of its own: then an OS switch changes nothing.
    static SCHEME_CHOICE: std::cell::Cell<Option<runtime_core::ColorScheme>> = const { std::cell::Cell::new(None) };

    /// Whether this thread's OS-scheme observer is registered.
    static FOLLOWING_SYSTEM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The pair's member for `dark`: the installed pair's, else idea's own.
fn scheme_theme(dark: bool) -> IdeaThemeRef {
    let installed = SCHEMES.with(|s| s.borrow().as_ref().map(|(l, d)| if dark { d.clone() } else { l.clone() }));
    match installed {
        Some(theme) => IdeaThemeRef::from_rc(theme),
        None => IdeaThemeRef::new(if dark { dark_theme() } else { light_theme() }),
    }
}

/// Whether `choice` lands on the dark member, with the OS at `system`.
fn wants_dark(choice: runtime_core::ColorScheme, system: runtime_core::ColorScheme) -> bool {
    match choice {
        runtime_core::ColorScheme::Dark => true,
        runtime_core::ColorScheme::Light => false,
        runtime_core::ColorScheme::Auto => matches!(system, runtime_core::ColorScheme::Dark),
    }
}

/// Re-pick the pair's member when the OS switches while the app is in
/// `Auto`. An observer of the host's reports, not an effect: the choice
/// can be made from an event handler or remote code (`set_idea_color_scheme`
/// is a `#[host_fn]`), outside any world to own an effect.
fn follow_system_scheme() {
    if FOLLOWING_SYSTEM.with(|f| f.replace(true)) {
        return;
    }
    runtime_core::host::observe_color_scheme(|system| {
        if SCHEME_CHOICE.with(|c| c.get()) != Some(runtime_core::ColorScheme::Auto) {
            return;
        }
        let theme = scheme_theme(wants_dark(runtime_core::ColorScheme::Auto, system));
        sync_default_text_font(&theme);
        crate::theme_runtime::set_idea(theme);
    });
}

/// The default body font for every idea-ui text surface.
///
/// This is a **system-sans stack**, not a bundled face. Its single
/// most important job is correctness on the **web** backend: a browser
/// with no `font-family` set falls back to its serif default (Times),
/// so a stock idea-ui app would render in serif. Naming a sans stack
/// here makes a fresh app render in the platform's UI sans on web,
/// matching native (where `UILabel`/`TextView` already default to a
/// system sans). The stack walks modern UI fonts on each OS before the
/// generic `sans-serif`, so it's a safe default everywhere and pulls in
/// no font binary.
///
/// Apps wanting a brand face override [`IdeaTheme::font_family`] (via
/// the `font` field on [`IdeaThemeDefaults`], the [`app_theme!`] wrapper,
/// or a hand-rolled `IdeaTheme` impl) with a registered
/// [`Typeface`](runtime_core::Typeface) or their own family string.
pub const DEFAULT_FONT_STACK: &str =
    "system-ui, -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, \
     \"Helvetica Neue\", Arial, sans-serif";

// =============================================================================
// IntentColors — per-intent palette
// =============================================================================

/// Color tokens for a single intent across the visual "kinds":
///
/// - **Solid**: filled background (`solid_bg`) + contrasting text (`solid_text`).
/// - **Soft**: tinted background (`soft_bg`) + intent-colored text (`soft_text`).
/// - **Outlined / Ghost**: transparent background; intent color used as
///   text (`fg`) and as the border color (`border`) for Outlined.
///
/// Hover and pressed feedback come from a uniform opacity dim at the
/// component-stylesheet level — no per-state color slots here.
/// (A future framework feature for per-state overrides would let us
/// add `*_hover` / `*_pressed` slots without breaking call sites; the
/// per-component opacity-dim is a v1 placeholder.)
#[derive(Clone, Tokens)]
pub struct IntentColors {
    /// Filled background (Solid kind).
    pub solid_bg: Tokenized<Color>,
    /// Text/icon color rendered on top of `solid_bg`.
    pub solid_text: Tokenized<Color>,
    /// Tinted background (Soft kind).
    pub soft_bg: Tokenized<Color>,
    /// Text/icon color rendered on top of `soft_bg` — usually the
    /// intent's "foreground" tone, picked for legibility on the soft
    /// tint.
    pub soft_text: Tokenized<Color>,
    /// The intent color used as text for Outlined / Ghost kinds, and
    /// as the border color for Outlined. Picked for legibility on the
    /// page background, not on a filled surface.
    pub fg: Tokenized<Color>,
    /// Border color for Outlined kind. Usually equal to `fg`, but kept
    /// separate so themes can dial it independently.
    pub border: Tokenized<Color>,
}

// =============================================================================
// Intents — bundle of all 7 IntentColors blocks
// =============================================================================

/// All seven intent palettes a theme exposes. Accessed via the
/// [`Intents`] getters so call sites don't need to know which fields
/// the struct has.
#[derive(Clone, Tokens)]
pub struct Intents {
    pub primary: IntentColors,
    pub secondary: IntentColors,
    pub neutral: IntentColors,
    pub success: IntentColors,
    pub danger: IntentColors,
    pub warning: IntentColors,
    pub info: IntentColors,
}

// =============================================================================
// Palette — general-purpose hues with no semantic meaning
// =============================================================================

/// The twelve general-purpose hues a theme exposes, for components whose
/// color is a *categorization* rather than a meaning — an avatar
/// placeholder, a tag or chip a user colored, a badge per project.
///
/// [`Intents`] answer "what does this action mean?"; a palette hue answers
/// nothing — `blue` is just blue. Keeping the two apart is what lets a
/// theme retint `danger` without every red label in the app following it,
/// and gives categorization more than seven distinguishable colors.
///
/// Each hue is an [`IntentColors`] block — the same six slots, so it reads
/// through the same `kind`s: `solid_bg` + `solid_text` is the filled
/// background and its contrast color, `soft_bg` + `soft_text` the tinted
/// pair, `fg` / `border` the outlined/ghost colors. Reached from
/// components as built-in tones (`tone::Blue`, …) and from a `stylesheet!`
/// as `t.palette.blue.solid_bg()`. Token names are
/// `palette-<hue>-<slot>`.
#[derive(Clone, Tokens)]
pub struct Palette {
    pub red: IntentColors,
    pub orange: IntentColors,
    pub amber: IntentColors,
    pub yellow: IntentColors,
    pub lime: IntentColors,
    pub green: IntentColors,
    pub teal: IntentColors,
    pub cyan: IntentColors,
    pub blue: IntentColors,
    pub indigo: IntentColors,
    pub violet: IntentColors,
    pub pink: IntentColors,
}

// =============================================================================
// Colors — non-intent neutrals
// =============================================================================

/// Theme-wide color tokens that aren't tied to a single intent.
///
/// Every field may be written as a bare literal
/// (`Tokenized::Literal(Color("#18181b".into()))`) or as a
/// `Tokenized::token(name, fallback)` with any name at all — both are
/// keyed by the field's CANONICAL token name
/// ([`CANONICAL_NEUTRAL_TOKENS`]) when the theme is installed AND when a
/// component sheet reads it back through [`IdeaThemeRef`]. Keeping the
/// read half canonical is what lets a customized theme still swap at
/// runtime — a literal baked into a component's class can never repaint.
///
/// # The three surfaces
///
/// - [`surface`](Self::surface) — the PRIMARY surface: where the work
///   is. Pages, cards, dialogs, menus.
/// - [`background`](Self::background) — the SECONDARY surface: the
///   ground the primary one stands on. The app canvas, a sidebar behind
///   a raised page.
/// - [`control`](Self::control) — the fill of what is set ON a surface
///   and is not coloured: a text field, a select, an outlined button, a
///   card. It is a surface in that things are drawn on it, but its job
///   is to make those read against whichever surface they stand on, so
///   it is a step apart from `surface`.
///
/// [`surface_alt`](Self::surface_alt) is a WASH, not a surface: a hover,
/// a selected row, a well inside a surface.
#[derive(Clone, Tokens)]
pub struct Colors {
    /// The secondary surface: the ground behind the primary one.
    pub background: Tokenized<Color>,
    /// The primary surface: where the work is.
    pub surface: Tokenized<Color>,
    /// A wash on a surface: hover, selection, a recessed well.
    pub surface_alt: Tokenized<Color>,
    /// The fill of what is set on a surface: fields, selects, outlined
    /// buttons, cards.
    pub control: Tokenized<Color>,

    pub text: Tokenized<Color>,
    pub text_muted: Tokenized<Color>,
    pub text_inverse: Tokenized<Color>,

    pub border: Tokenized<Color>,
    pub border_hover: Tokenized<Color>,
    pub border_strong: Tokenized<Color>,

    pub focus_ring: Tokenized<Color>,
    pub overlay: Tokenized<Color>,

    /// The header band on a `Table` (`<th>` cells — a head row, and any
    /// footer row built from `head = true` cells).
    ///
    /// Component-scoped rather than one of the neutrals above: it
    /// defaults to the same value as `surface_alt`, but it is its own
    /// token so an app
    /// can retint table headers without dragging every other
    /// `surface_alt` consumer — cards, field wells, row hover — along
    /// with it.
    pub table_header: Tokenized<Color>,

    /// A framed `Table`'s own fill: its frame, its frozen body cells, its
    /// rows while a row is dragged, and its `TableCards` cards (its narrow
    /// form). Follows `surface` by default: the stock themes set it to the
    /// `color-surface` token, which installs as this theme's `surface`
    /// value, so a theme that recolours `surface` moves its tables with
    /// it. Set a value of its own to fill framed tables apart.
    ///
    /// Component-scoped so an app can fill framed tables apart from the
    /// page around them (white cards on a grey page) without restyling
    /// the cells, which would cover the row tones. A `Plain` table has no
    /// fill of its own: its frozen cells keep `surface`, the page they
    /// sit on.
    pub table_surface: Tokenized<Color>,

    /// Row tones on a `Table` (`TableRow(tone = …)`): the resting tint
    /// of a highlighted / warning / danger row, and the tint it takes
    /// while hovered or pressed.
    ///
    /// Component-scoped, and OPAQUE by contract — unlike the intent
    /// `soft_bg` slots they resemble, which are translucent in the dark
    /// theme. A frozen (`pinned`) column slides over the columns behind
    /// it, so a translucent tint on a toned row would show their content
    /// through. The dark defaults are the intent tints precomposited
    /// over the dark `surface`.
    pub table_row_highlight: Tokenized<Color>,
    /// Hovered/pressed tint of a `highlight` row.
    pub table_row_highlight_hover: Tokenized<Color>,
    /// Resting tint of a `warning` row.
    pub table_row_warning: Tokenized<Color>,
    /// Hovered/pressed tint of a `warning` row.
    pub table_row_warning_hover: Tokenized<Color>,
    /// Resting tint of a `danger` row.
    pub table_row_danger: Tokenized<Color>,
    /// Hovered/pressed tint of a `danger` row.
    pub table_row_danger_hover: Tokenized<Color>,
}

/// The theme's **effect** colors: the resting drop shadow, a glow per intent,
/// and an accent gradient. Same contract as [`Colors`] — every field installs
/// under a canonical `effect-*` token and is read back canonicalized through
/// [`IdeaThemeRef`], so a swap re-tints them (web through `var()`, natives on
/// re-apply).
///
/// Components bake the GEOMETRY (offset, blur, gradient angle) and take only
/// the colors from here. That split is what keeps one build-time stylesheet
/// valid for every theme: a theme without glows sets the glow colors fully
/// transparent rather than removing the shadow, so the minted class is the
/// same and only the token value differs.
#[derive(Clone, Tokens)]
pub struct Effects {
    /// Resting drop-shadow color of raised surfaces (an `Elevated` Card).
    pub shadow: Tokenized<Color>,
    /// Glow cast by an interactive `primary` surface on hover — a blurred,
    /// zero-offset shadow. Fully transparent in a theme without glows.
    pub glow_primary: Tokenized<Color>,
    /// `secondary` peer of [`glow_primary`](Self::glow_primary).
    pub glow_secondary: Tokenized<Color>,
    /// `neutral` peer of [`glow_primary`](Self::glow_primary).
    pub glow_neutral: Tokenized<Color>,
    /// `success` peer of [`glow_primary`](Self::glow_primary).
    pub glow_success: Tokenized<Color>,
    /// `danger` peer of [`glow_primary`](Self::glow_primary).
    pub glow_danger: Tokenized<Color>,
    /// `warning` peer of [`glow_primary`](Self::glow_primary).
    pub glow_warning: Tokenized<Color>,
    /// `info` peer of [`glow_primary`](Self::glow_primary).
    pub glow_info: Tokenized<Color>,
    /// First stop of the accent gradient (a `Gradient` Button / Card fill).
    pub gradient_start: Tokenized<Color>,
    /// Middle stop of the accent gradient.
    pub gradient_mid: Tokenized<Color>,
    /// Last stop of the accent gradient.
    pub gradient_end: Tokenized<Color>,
    /// Text and icons drawn on the accent gradient — legible on all three
    /// stops.
    pub gradient_text: Tokenized<Color>,
}

impl Effects {
    /// The glow color for `intent` (a built-in intent key such as
    /// `"primary"`), or `None` for a name with no glow slot.
    pub fn glow(&self, intent: &str) -> Option<&Tokenized<Color>> {
        Some(match intent {
            "primary" => &self.glow_primary,
            "secondary" => &self.glow_secondary,
            "neutral" => &self.glow_neutral,
            "success" => &self.glow_success,
            "danger" => &self.glow_danger,
            "warning" => &self.glow_warning,
            "info" => &self.glow_info,
            _ => return None,
        })
    }
}

/// The spacing scale, in px. Stored as bare `f32`; each step installs as a
/// `Length::Px` token (`spacing-md`).
#[derive(Clone, Tokens)]
#[tokens(as = Length)]
pub struct Spacing {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    pub xxl: f32,
}

/// The corner-radius scale, in px (`radius-sm` … `radius-lg`), plus the
/// computed `radius-pill`.
#[derive(Clone, Tokens)]
#[tokens(as = Length, computed(pill: Length = Radius::pill_length))]
pub struct Radius {
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    // No `pill` field: "fully round" is a property of the BOX, not a number a
    // theme can pick. It is the computed `radius-pill` token (`pill_length`),
    // always `Length::Full`, resolved against the element at paint. A number
    // like `999.0` stops being a pill on any box taller than 1998px.
}

impl Radius {
    /// The `radius-pill` token's value: `Length::Full`, for every theme.
    fn pill_length(&self) -> Length {
        Length::Full
    }
}

/// Per-kind font size knobs. Each field corresponds to one `kind` value
/// of the `Typography` component. Themes
/// override individual fields to retune the type scale without
/// touching the rest of the stylesheet system.
///
/// Font weight, line height, and letter spacing are not theme-tokenized
/// at this layer — they're encoded per-variant in the `Typography`
/// stylesheet block. Tokenizing every property per variant would emit
/// 40+ extra tokens per theme; sizes are by far the most-overridden
/// knob, so they're the only thing pulled up to the theme struct.
#[derive(Clone, Tokens)]
#[tokens(as = Length)]
pub struct Typography {
    pub display_size: f32,
    pub h1_size: f32,
    pub h2_size: f32,
    pub h3_size: f32,
    pub body_xl_size: f32,
    pub body_lg_size: f32,
    pub body_size: f32,
    pub body_sm_size: f32,
    pub caption_size: f32,
    pub overline_size: f32,
}

// =============================================================================
// The trait
// =============================================================================

/// The contract idea-ui's stylesheets depend on. Implement this on
/// any `'static` struct to make it a valid theme.
///
/// Implementors return colors in whatever `Tokenized` shape is
/// convenient — literals are fine. Every install path wraps the theme in
/// [`IdeaThemeRef`], which is what component sheets actually read, and
/// that rewrites each color into a canonical token reference so runtime
/// theme swaps work regardless of how the theme was authored.
pub trait IdeaTheme: Any + 'static {
    fn colors(&self) -> &Colors;
    fn intents(&self) -> &Intents;
    /// The general-purpose hues — see [`Palette`].
    fn palette(&self) -> &Palette;
    /// Shadow, glow and gradient colors — see [`Effects`].
    fn effects(&self) -> &Effects;
    fn spacing(&self) -> &Spacing;
    fn radius(&self) -> &Radius;
    fn typography(&self) -> &Typography;

    /// The theme's default body font family. Applied as the base
    /// `font_family` on every idea-ui text surface (Typography, and
    /// any component whose sheet pulls it in), so a fresh app renders
    /// in a sans face instead of the browser serif fallback on web.
    ///
    /// Returns a [`FontFamily`] — either a free-form system stack
    /// (the default, [`DEFAULT_FONT_STACK`]) or a registered
    /// [`Typeface`](runtime_core::Typeface). The framework registers a
    /// `Typeface` with the backend on first observation; a `System`
    /// stack is passed verbatim to the platform font lookup.
    ///
    /// The default returns [`DEFAULT_FONT_STACK`]. Custom themes
    /// override this to ship a brand face.
    fn font_family(&self) -> FontFamily {
        FontFamily::System(DEFAULT_FONT_STACK.to_string())
    }

    /// Translucent "state layer" painted over an interactive surface on
    /// **hover**. Used by the Button/IconButton state-overlay compounds for
    /// the transparent-resting variants (Ghost, Outlined) where a fill — not
    /// just an opacity dim — is the affordance (the toolbar-button feel).
    ///
    /// The default is a theme-neutral grey scrim that reads on both light and
    /// dark surfaces; a custom theme that knows its own mode (e.g. a light/dark
    /// flag) can override with a tuned value. It must be translucent so it
    /// composites over whatever it covers.
    fn hover_overlay(&self) -> Tokenized<Color> {
        Tokenized::Literal(Color("rgba(127, 127, 140, 0.14)".into()))
    }

    /// Translucent state layer for the **pressed** state — a stronger scrim
    /// than [`hover_overlay`](Self::hover_overlay). See it for the rationale.
    fn pressed_overlay(&self) -> Tokenized<Color> {
        Tokenized::Literal(Color("rgba(127, 127, 140, 0.24)".into()))
    }

    /// The app's own tones this theme brings. Installing the theme
    /// registers each one ([`register_tone`](crate::extensible::register_tone)),
    /// so every tone-aware component draws them — `app_theme! { …, tones:
    /// [Brand] }` fills this in. Default: none.
    fn extension_tones(&self) -> Vec<crate::extensible::ToneRef> {
        Vec::new()
    }

    /// Tokens this theme adds beyond idea's own vocabulary: the app's
    /// brand colours, a tone's `tokens = [...]` block. Installing the theme
    /// registers them beside idea's tokens, and swapping themes swaps their
    /// values, so a light and a dark theme may give one name two values.
    /// `app_theme! { …, tones: [Brand] }` fills this in from its tones.
    /// Default: none.
    fn extension_tokens(&self) -> Vec<TokenEntry> {
        Vec::new()
    }
}

// =============================================================================
// IdeaThemeRef — the framework-side concrete carrier
// =============================================================================

/// The concrete `Any` carrier every installed theme is wrapped in — and
/// the type component-sheet closures downcast to.
///
/// Besides carrying the trait object it **canonicalizes the read path**:
/// the `colors()` / `intents()` it hands back reference tokens by their
/// canonical names whatever the wrapped theme wrote. That is what makes
/// a literal-authored or free-form-named theme swap at runtime.
pub struct IdeaThemeRef {
    inner: Rc<dyn IdeaTheme>,
    /// The wrapped theme's colors, rewritten so every field is a
    /// `Tokenized::Token` under its CANONICAL name — see
    /// [`canonicalize_color`] for why the read path has to do this.
    /// Computed once per install, not per style resolution.
    colors: Colors,
    /// Same treatment for all seven intent palettes.
    intents: Intents,
    /// Same treatment for the twelve general-purpose hues.
    palette: Palette,
    /// Same treatment for the effect colors.
    effects: Effects,
}

impl IdeaThemeRef {
    pub fn new<T: IdeaTheme>(theme: T) -> Self {
        Self::from_rc(Rc::new(theme))
    }

    pub fn from_rc(inner: Rc<dyn IdeaTheme>) -> Self {
        let colors = canonicalize_colors(inner.colors());
        let intents = canonicalize_intents(inner.intents());
        let palette = canonicalize_palette(inner.palette());
        let effects = canonicalize_effects(inner.effects());
        Self { inner, colors, intents, palette, effects }
    }

    /// The theme as the author wrote it — colors NOT canonicalized.
    /// Style code wants [`IdeaTheme::colors`] on the ref instead; this
    /// is for callers that need the original struct back.
    pub fn inner(&self) -> &dyn IdeaTheme {
        &*self.inner
    }
}

impl IdeaTheme for IdeaThemeRef {
    fn colors(&self) -> &Colors {
        &self.colors
    }
    fn intents(&self) -> &Intents {
        &self.intents
    }
    fn palette(&self) -> &Palette {
        &self.palette
    }
    fn effects(&self) -> &Effects {
        &self.effects
    }
    fn spacing(&self) -> &Spacing {
        self.inner.spacing()
    }
    fn radius(&self) -> &Radius {
        self.inner.radius()
    }
    fn typography(&self) -> &Typography {
        self.inner.typography()
    }
    fn font_family(&self) -> FontFamily {
        self.inner.font_family()
    }
    fn hover_overlay(&self) -> Tokenized<Color> {
        self.inner.hover_overlay()
    }
    fn pressed_overlay(&self) -> Tokenized<Color> {
        self.inner.pressed_overlay()
    }
    fn extension_tones(&self) -> Vec<crate::extensible::ToneRef> {
        self.inner.extension_tones()
    }
    fn extension_tokens(&self) -> Vec<TokenEntry> {
        self.inner.extension_tokens()
    }
}

// =============================================================================
// Canonicalizing the READ path
// =============================================================================

/// Rewrite one theme color field into a token reference under its
/// **canonical** name, keeping the author's value as the fallback.
///
/// Why this exists: `ThemeTokens::tokens()` registers every field's
/// value under the field's canonical name regardless of what the field
/// itself says (see its comment — that's what makes a non-canonical
/// `color_token!` override take effect instead of silently no-opping).
/// That fixes the WRITE side only. If the READ side — what a component
/// sheet emits into a rule — handed back the field verbatim, the two
/// could disagree:
///
/// - A **literal** field (`Color("#18181b").into()`, the shape a
///   hand-rolled `Colors { .. }` produces) emitted a baked hex. Web has
///   nothing to swap; the node is frozen at its mount-time color while
///   `:root` updates underneath it.
/// - A field carrying a **free-form** name emitted
///   `var(--ok-surface, #abcdef)` while the value was registered under
///   `--color-surface`. `--ok-surface` is defined nowhere, so the rule
///   resolves to its fallback — right on first paint, frozen forever
///   after.
///
/// Both present as a half-themed app: canvas, scrollbars, and
/// author-written `stylesheet!` rules (which reference canonical names
/// directly) re-tint on swap while every idea-ui component keeps the
/// palette it mounted with.
///
/// A field that is ALREADY canonical is cloned through untouched, so
/// correctly-authored themes emit byte-identical rules and no
/// content-hashed class churns.
fn canonicalize_color(name: &'static str, t: &Tokenized<Color>) -> Tokenized<Color> {
    match t {
        Tokenized::Token { name: n, .. } if *n == name => t.clone(),
        _ => Tokenized::Token { name, fallback: t.value().clone() },
    }
}

/// What `table_surface` installs: its own value, or, while it still
/// names the `color-surface` token (the stock themes' default, or an app
/// that copied `colors.surface` into it), the theme's `surface`. So a
/// theme that recolours `surface` and never mentions `table_surface`
/// keeps its framed tables on its own surface rather than the stock one.
fn table_surface_of(c: &Colors) -> &Tokenized<Color> {
    match &c.table_surface {
        Tokenized::Token { name: "color-surface", .. } => &c.surface,
        own => own,
    }
}

/// [`canonicalize_color`] over every [`Colors`] field. The name each
/// field maps to must stay in sync with [`CANONICAL_NEUTRAL_TOKENS`]
/// and with `ThemeTokens::tokens()`; the
/// `canonical_read_path_covers_every_color_field` test pins that.
fn canonicalize_colors(c: &Colors) -> Colors {
    Colors {
        background: canonicalize_color("color-background", &c.background),
        surface: canonicalize_color("color-surface", &c.surface),
        surface_alt: canonicalize_color("color-surface-alt", &c.surface_alt),
        control: canonicalize_color("color-control", &c.control),
        text: canonicalize_color("color-text", &c.text),
        text_muted: canonicalize_color("color-text-muted", &c.text_muted),
        text_inverse: canonicalize_color("color-text-inverse", &c.text_inverse),
        border: canonicalize_color("color-border", &c.border),
        border_hover: canonicalize_color("color-border-hover", &c.border_hover),
        border_strong: canonicalize_color("color-border-strong", &c.border_strong),
        focus_ring: canonicalize_color("color-focus-ring", &c.focus_ring),
        overlay: canonicalize_color("color-overlay", &c.overlay),
        table_header: canonicalize_color("color-table-header", &c.table_header),
        table_surface: canonicalize_color("color-table-surface", table_surface_of(c)),
        table_row_highlight: canonicalize_color("color-table-row-highlight", &c.table_row_highlight),
        table_row_highlight_hover: canonicalize_color("color-table-row-highlight-hover", &c.table_row_highlight_hover),
        table_row_warning: canonicalize_color("color-table-row-warning", &c.table_row_warning),
        table_row_warning_hover: canonicalize_color("color-table-row-warning-hover", &c.table_row_warning_hover),
        table_row_danger: canonicalize_color("color-table-row-danger", &c.table_row_danger),
        table_row_danger_hover: canonicalize_color("color-table-row-danger-hover", &c.table_row_danger_hover),
    }
}

/// [`canonicalize_color`] over every [`Effects`] field, under the
/// [`CANONICAL_EFFECT_TOKENS`] names.
fn canonicalize_effects(e: &Effects) -> Effects {
    Effects {
        shadow: canonicalize_color("effect-shadow", &e.shadow),
        glow_primary: canonicalize_color("effect-glow-primary", &e.glow_primary),
        glow_secondary: canonicalize_color("effect-glow-secondary", &e.glow_secondary),
        glow_neutral: canonicalize_color("effect-glow-neutral", &e.glow_neutral),
        glow_success: canonicalize_color("effect-glow-success", &e.glow_success),
        glow_danger: canonicalize_color("effect-glow-danger", &e.glow_danger),
        glow_warning: canonicalize_color("effect-glow-warning", &e.glow_warning),
        glow_info: canonicalize_color("effect-glow-info", &e.glow_info),
        gradient_start: canonicalize_color("effect-gradient-start", &e.gradient_start),
        gradient_mid: canonicalize_color("effect-gradient-mid", &e.gradient_mid),
        gradient_end: canonicalize_color("effect-gradient-end", &e.gradient_end),
        gradient_text: canonicalize_color("effect-gradient-text", &e.gradient_text),
    }
}

/// [`canonicalize_color`] over one intent block, under
/// `intent-<intent>-<slot>` names.
fn canonicalize_intent(intent: &str, ic: &IntentColors) -> IntentColors {
    IntentColors {
        solid_bg: canonicalize_color(intent_slot_token(intent, "solid-bg"), &ic.solid_bg),
        solid_text: canonicalize_color(intent_slot_token(intent, "solid-text"), &ic.solid_text),
        soft_bg: canonicalize_color(intent_slot_token(intent, "soft-bg"), &ic.soft_bg),
        soft_text: canonicalize_color(intent_slot_token(intent, "soft-text"), &ic.soft_text),
        fg: canonicalize_color(intent_slot_token(intent, "fg"), &ic.fg),
        border: canonicalize_color(intent_slot_token(intent, "border"), &ic.border),
    }
}

/// [`canonicalize_intent`] over all seven built-in intent palettes.
fn canonicalize_intents(i: &Intents) -> Intents {
    Intents {
        primary: canonicalize_intent("primary", &i.primary),
        secondary: canonicalize_intent("secondary", &i.secondary),
        neutral: canonicalize_intent("neutral", &i.neutral),
        success: canonicalize_intent("success", &i.success),
        danger: canonicalize_intent("danger", &i.danger),
        warning: canonicalize_intent("warning", &i.warning),
        info: canonicalize_intent("info", &i.info),
    }
}

/// [`canonicalize_color`] over one palette hue, under
/// `palette-<hue>-<slot>` names. A macro rather than a lookup like
/// [`intent_slot_token`]: the names are `concat!`-built `&'static str`s,
/// so no table and no allocation.
macro_rules! canonicalize_swatch {
    ($p:ident . $hue:ident) => {
        IntentColors {
            solid_bg: canonicalize_color(concat!("palette-", stringify!($hue), "-solid-bg"), &$p.$hue.solid_bg),
            solid_text: canonicalize_color(concat!("palette-", stringify!($hue), "-solid-text"), &$p.$hue.solid_text),
            soft_bg: canonicalize_color(concat!("palette-", stringify!($hue), "-soft-bg"), &$p.$hue.soft_bg),
            soft_text: canonicalize_color(concat!("palette-", stringify!($hue), "-soft-text"), &$p.$hue.soft_text),
            fg: canonicalize_color(concat!("palette-", stringify!($hue), "-fg"), &$p.$hue.fg),
            border: canonicalize_color(concat!("palette-", stringify!($hue), "-border"), &$p.$hue.border),
        }
    };
}

/// [`canonicalize_color`] over all twelve palette hues.
fn canonicalize_palette(p: &Palette) -> Palette {
    Palette {
        red: canonicalize_swatch!(p.red),
        orange: canonicalize_swatch!(p.orange),
        amber: canonicalize_swatch!(p.amber),
        yellow: canonicalize_swatch!(p.yellow),
        lime: canonicalize_swatch!(p.lime),
        green: canonicalize_swatch!(p.green),
        teal: canonicalize_swatch!(p.teal),
        cyan: canonicalize_swatch!(p.cyan),
        blue: canonicalize_swatch!(p.blue),
        indigo: canonicalize_swatch!(p.indigo),
        violet: canonicalize_swatch!(p.violet),
        pink: canonicalize_swatch!(p.pink),
    }
}

// =============================================================================
// Canonical token names — the single source of truth
// =============================================================================
//
// idea-ui's component slots resolve theme colors by these *canonical*
// names (e.g. `t.color.surface()` is `Tokenized::token("color-surface", ..)`).
// They are the keys the token registry must be populated under, so they
// drive `ThemeTokens::tokens()` (the install path) below. They're also the
// only names `idea_color`/`color_token!`-built overrides effectively need:
// the value an override carries is what matters; its `name` argument is
// cosmetic because install keys off the field's canonical name regardless.

/// Canonical token names for the non-intent neutral colors, in the same
/// field order as [`Colors`]. The Nth entry is the canonical key for the
/// Nth `Colors` field.
pub const CANONICAL_NEUTRAL_TOKENS: [&str; 20] = [
    "color-background",
    "color-surface",
    "color-surface-alt",
    "color-control",
    "color-text",
    "color-text-muted",
    "color-text-inverse",
    "color-border",
    "color-border-hover",
    "color-border-strong",
    "color-focus-ring",
    "color-overlay",
    "color-table-header",
    "color-table-surface",
    "color-table-row-highlight",
    "color-table-row-highlight-hover",
    "color-table-row-warning",
    "color-table-row-warning-hover",
    "color-table-row-danger",
    "color-table-row-danger-hover",
];

/// The seven built-in intent names, in [`Intents`] field order.
pub const INTENT_NAMES: [&str; 7] =
    ["primary", "secondary", "neutral", "success", "danger", "warning", "info"];

/// The six slot suffixes on each intent, in [`IntentColors`] field order.
/// Canonical intent token = `intent-<intent>-<slot>`.
pub const INTENT_SLOTS: [&str; 6] =
    ["solid-bg", "solid-text", "soft-bg", "soft-text", "fg", "border"];

/// The twelve palette hue names, in [`Palette`] field order. Canonical
/// palette token = `palette-<hue>-<slot>`, slots as [`INTENT_SLOTS`].
pub const PALETTE_NAMES: [&str; 12] = [
    "red", "orange", "amber", "yellow", "lime", "green",
    "teal", "cyan", "blue", "indigo", "violet", "pink",
];

/// Map an (`intent`, `slot`) pair to its canonical `&'static str` token
/// name (`intent-<intent>-<slot>`). Returns a static string for every
/// built-in combination; panics on an unknown pair (only reachable from a
/// programming error inside this crate, never from author input).
///
/// A `match` over the fixed combinations avoids `Box::leak`/`format!`
/// allocation on the install hot path — the same compile-time-dedup
/// rationale as `intent_colors!`'s `concat!`.
fn intent_slot_token(intent: &str, slot: &str) -> &'static str {
    macro_rules! arm {
        ($i:literal, $s:literal) => {
            (concat!($i, "/", $s), concat!("intent-", $i, "-", $s))
        };
    }
    // (key, canonical) for every intent × slot. `key` is "intent/slot".
    const TABLE: &[(&str, &str)] = &[
        arm!("primary", "solid-bg"), arm!("primary", "solid-text"),
        arm!("primary", "soft-bg"), arm!("primary", "soft-text"),
        arm!("primary", "fg"), arm!("primary", "border"),
        arm!("secondary", "solid-bg"), arm!("secondary", "solid-text"),
        arm!("secondary", "soft-bg"), arm!("secondary", "soft-text"),
        arm!("secondary", "fg"), arm!("secondary", "border"),
        arm!("neutral", "solid-bg"), arm!("neutral", "solid-text"),
        arm!("neutral", "soft-bg"), arm!("neutral", "soft-text"),
        arm!("neutral", "fg"), arm!("neutral", "border"),
        arm!("success", "solid-bg"), arm!("success", "solid-text"),
        arm!("success", "soft-bg"), arm!("success", "soft-text"),
        arm!("success", "fg"), arm!("success", "border"),
        arm!("danger", "solid-bg"), arm!("danger", "solid-text"),
        arm!("danger", "soft-bg"), arm!("danger", "soft-text"),
        arm!("danger", "fg"), arm!("danger", "border"),
        arm!("warning", "solid-bg"), arm!("warning", "solid-text"),
        arm!("warning", "soft-bg"), arm!("warning", "soft-text"),
        arm!("warning", "fg"), arm!("warning", "border"),
        arm!("info", "solid-bg"), arm!("info", "solid-text"),
        arm!("info", "soft-bg"), arm!("info", "soft-text"),
        arm!("info", "fg"), arm!("info", "border"),
    ];
    let key_len = intent.len() + 1 + slot.len();
    for (key, canonical) in TABLE {
        // Cheap pre-filter on length, then compare the "intent/slot" key.
        if key.len() == key_len
            && key.as_bytes()[intent.len()] == b'/'
            && &key[..intent.len()] == intent
            && &key[intent.len() + 1..] == slot
        {
            return canonical;
        }
    }
    panic!("intent_slot_token: unknown intent/slot pair '{intent}/{slot}'");
}

/// Is `name` the canonical token key for an idea-ui theme color/length
/// field? This is the predicate that distinguishes a name idea-ui will
/// actually resolve from a free-form name that nothing reads.
///
/// The install path ([`ThemeTokens::tokens`]) does not *depend* on the
/// author using a canonical name — it keys every field off its fixed
/// canonical name regardless — so a non-canonical `color_token!` override
/// still takes effect. This predicate exists for
/// tooling/lints (and the regression test) that want to flag a token name
/// the registry would otherwise ignore.
pub fn is_canonical_token(name: &str) -> bool {
    if CANONICAL_NEUTRAL_TOKENS.contains(&name)
        || CANONICAL_SOFT_STATE_TOKENS.contains(&name)
        || CANONICAL_TONE_ALIAS_TOKENS.contains(&name)
    {
        return true;
    }
    // intent-<intent>-<slot>
    if let Some(rest) = name.strip_prefix("intent-") {
        return INTENT_NAMES.iter().any(|intent| {
            rest.strip_prefix(intent)
                .and_then(|r| r.strip_prefix('-'))
                .is_some_and(|slot| INTENT_SLOTS.contains(&slot))
        });
    }
    // palette-<hue>-<slot>
    if CANONICAL_PALETTE_TOKENS.contains(&name) {
        return true;
    }
    if CANONICAL_EFFECT_TOKENS.contains(&name) {
        return true;
    }
    // Spacing / radius / typography length tokens.
    CANONICAL_LENGTH_TOKENS.contains(&name)
}

// =============================================================================
// Canonical token names + the string-driven reference path
// =============================================================================
//
// The typed path is [`crate::tokens`]: a stylesheet names a token as
// `t.color.surface()`, so the name is checked by the compiler and the
// fallback comes from the base palette. Prefer it — everything here is for
// the cases it can't cover.
//
// What's left in this section:
//
// - `CANONICAL_*` name lists + the `is_canonical_*` predicates, which
//   tooling (lints, the catalog) uses to validate a name it only has as a
//   string. `tokens.rs` asserts its accessors agree with these lists, so
//   the two spellings of "which tokens exist" can't diverge.
// - `theme_color(name)` / `theme_length(name)`, the runtime-checked
//   reference for a name computed at runtime (an author-supplied token, a
//   name read from data). An unknown name returns a transparent/0px
//   fallback and warns in debug — the loud version of the failure the
//   typed path makes impossible.

/// Flattened canonical intent color token names (`intent-<intent>-<slot>`),
/// intents in [`INTENT_NAMES`] order, each expanded through [`INTENT_SLOTS`]
/// order. The materialized companion to [`INTENT_NAMES`]/[`INTENT_SLOTS`],
/// so [`is_canonical_color_token`] can scan a single list.
pub const CANONICAL_INTENT_TOKENS: [&str; 42] = {
    macro_rules! intent_tokens {
        ($($i:literal),+ $(,)?) => {
            [ $(
                concat!("intent-", $i, "-solid-bg"),
                concat!("intent-", $i, "-solid-text"),
                concat!("intent-", $i, "-soft-bg"),
                concat!("intent-", $i, "-soft-text"),
                concat!("intent-", $i, "-fg"),
                concat!("intent-", $i, "-border"),
            )+ ]
        };
    }
    intent_tokens!("primary", "secondary", "neutral", "success", "danger", "warning", "info")
};

/// Flattened canonical palette color token names (`palette-<hue>-<slot>`),
/// hues in [`PALETTE_NAMES`] order, each expanded through [`INTENT_SLOTS`]
/// order. Palette peer of [`CANONICAL_INTENT_TOKENS`].
pub const CANONICAL_PALETTE_TOKENS: [&str; 72] = {
    macro_rules! palette_tokens {
        ($($h:literal),+ $(,)?) => {
            [ $(
                concat!("palette-", $h, "-solid-bg"),
                concat!("palette-", $h, "-solid-text"),
                concat!("palette-", $h, "-soft-bg"),
                concat!("palette-", $h, "-soft-text"),
                concat!("palette-", $h, "-fg"),
                concat!("palette-", $h, "-border"),
            )+ ]
        };
    }
    palette_tokens!(
        "red", "orange", "amber", "yellow", "lime", "green",
        "teal", "cyan", "blue", "indigo", "violet", "pink",
    )
};

/// Canonical effect color token names, in [`Effects`] field order. Backs
/// [`is_canonical_color_token`] for the effect group.
pub const CANONICAL_EFFECT_TOKENS: [&str; 12] = [
    "effect-shadow",
    "effect-glow-primary",
    "effect-glow-secondary",
    "effect-glow-neutral",
    "effect-glow-success",
    "effect-glow-danger",
    "effect-glow-warning",
    "effect-glow-info",
    "effect-gradient-start",
    "effect-gradient-mid",
    "effect-gradient-end",
    "effect-gradient-text",
];

/// Canonical length token names — spacing, radius, and typography size
/// tokens, in [`ThemeTokens::tokens`] emission order. Backs
/// [`is_canonical_length_token`].
pub const CANONICAL_LENGTH_TOKENS: [&str; 20] = [
    "spacing-xs", "spacing-sm", "spacing-md", "spacing-lg", "spacing-xl", "spacing-xxl",
    "radius-sm", "radius-md", "radius-lg", "radius-pill",
    "typography-display-size", "typography-h1-size", "typography-h2-size", "typography-h3-size",
    "typography-body-xl-size", "typography-body-lg-size", "typography-body-size",
    "typography-body-sm-size", "typography-caption-size", "typography-overline-size",
];

/// `const`-context `&str` equality (no `PartialEq` in const fn). Compares
/// bytes; only used by the canonical-token compile-time predicates below.
const fn const_str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Compile-time predicate: is `name` a canonical **color** token — a
/// neutral ([`CANONICAL_NEUTRAL_TOKENS`]), an intent slot
/// ([`CANONICAL_INTENT_TOKENS`]) or a palette slot
/// ([`CANONICAL_PALETTE_TOKENS`])? Backs the string-driven [`theme_color`]
/// and the tooling that validates a name it only has as a string; `const`
/// so a caller can check a name at compile time.
pub const fn is_canonical_color_token(name: &str) -> bool {
    let mut i = 0;
    while i < CANONICAL_NEUTRAL_TOKENS.len() {
        if const_str_eq(CANONICAL_NEUTRAL_TOKENS[i], name) {
            return true;
        }
        i += 1;
    }
    let mut j = 0;
    while j < CANONICAL_INTENT_TOKENS.len() {
        if const_str_eq(CANONICAL_INTENT_TOKENS[j], name) {
            return true;
        }
        j += 1;
    }
    let mut k = 0;
    while k < CANONICAL_PALETTE_TOKENS.len() {
        if const_str_eq(CANONICAL_PALETTE_TOKENS[k], name) {
            return true;
        }
        k += 1;
    }
    let mut e = 0;
    while e < CANONICAL_EFFECT_TOKENS.len() {
        if const_str_eq(CANONICAL_EFFECT_TOKENS[e], name) {
            return true;
        }
        e += 1;
    }
    let mut f = 0;
    while f < CANONICAL_SOFT_STATE_TOKENS.len() {
        if const_str_eq(CANONICAL_SOFT_STATE_TOKENS[f], name) {
            return true;
        }
        f += 1;
    }
    let mut a = 0;
    while a < CANONICAL_TONE_ALIAS_TOKENS.len() {
        if const_str_eq(CANONICAL_TONE_ALIAS_TOKENS[a], name) {
            return true;
        }
        a += 1;
    }
    false
}

/// Compile-time predicate: is `name` a canonical **length** token (spacing
/// / radius / typography size, [`CANONICAL_LENGTH_TOKENS`])? Length peer of
/// [`is_canonical_color_token`].
pub const fn is_canonical_length_token(name: &str) -> bool {
    let mut i = 0;
    while i < CANONICAL_LENGTH_TOKENS.len() {
        if const_str_eq(CANONICAL_LENGTH_TOKENS[i], name) {
            return true;
        }
        i += 1;
    }
    false
}

/// The canonical default **color** for a token `name`, as a theme-tracking
/// [`Tokenized::Token`] whose `fallback` is idea-theme's own base (light)
/// palette value. Resolves from the installed theme's registry at runtime;
/// the fallback only shows before a theme installs. `None` if `name` isn't
/// a canonical color token.
///
/// This is the bridge that lets a stylesheet reference a theme color *by
/// name only* — the concrete default comes from the one place it's defined
/// ([`light_theme`]), never restated at the call site. Built off the same
/// [`ThemeTokens::tokens`] pipeline `install_idea_theme` uses, so the name↔
/// value mapping can't drift from what actually installs.
pub fn canonical_color(name: &str) -> Option<Tokenized<Color>> {
    IdeaThemeRef::new(light_theme())
        .tokens()
        .into_iter()
        .find(|e| e.name == name)
        .and_then(|e| match e.value {
            // `e.name` is the `&'static str` canonical key, so the
            // returned token carries a `'static` name as `Tokenized`
            // requires.
            TokenValue::Color(c) => Some(Tokenized::token(e.name, c)),
            _ => None,
        })
}

/// The canonical default **length** for a token `name` (spacing / radius /
/// typography size), as a theme-tracking [`Tokenized::Token`]. Length peer
/// of [`canonical_color`]; see it for the semantics. `None` if `name` isn't
/// a canonical length token.
pub fn canonical_length(name: &str) -> Option<Tokenized<Length>> {
    IdeaThemeRef::new(light_theme())
        .tokens()
        .into_iter()
        .find(|e| e.name == name)
        .and_then(|e| match e.value {
            TokenValue::Length(l) => Some(Tokenized::token(e.name, l)),
            _ => None,
        })
}

/// Reference a canonical theme **color** by a name computed at runtime.
///
/// Prefer the typed path — [`crate::tokens`], `t.color.surface()` inside a
/// `stylesheet!` — which checks the name at compile time. Reach for this
/// only when the name genuinely isn't known until runtime (author-supplied
/// token, a name read from data).
///
/// On an unknown name it returns `Tokenized::token(name, transparent)` (and
/// warns in debug builds): the reference still resolves from the registry
/// if some non-canonical token by that name was installed, but carries no
/// design-system default.
pub fn theme_color(name: &'static str) -> Tokenized<Color> {
    canonical_color(name).unwrap_or_else(|| {
        #[cfg(debug_assertions)]
        eprintln!(
            "idea_theme::theme_color: '{name}' is not a canonical color token; using a \
             transparent fallback. Use a CANONICAL_NEUTRAL_TOKENS entry or an \
             intent-<intent>-<slot> name — or a `tokens()` accessor to catch this at \
             compile time."
        );
        Tokenized::token(name, Color("transparent".into()))
    })
}

/// Reference a canonical theme **length** (spacing / radius / typography
/// size) by a name computed at runtime — length peer of [`theme_color`];
/// see it for when to prefer the typed path. On an unknown name returns
/// `Tokenized::token(name, 0px)` and warns in debug builds.
pub fn theme_length(name: &'static str) -> Tokenized<Length> {
    canonical_length(name).unwrap_or_else(|| {
        #[cfg(debug_assertions)]
        eprintln!(
            "idea_theme::theme_length: '{name}' is not a canonical length token; using a \
             0px fallback. Use a spacing-*, radius-*, or typography-*-size name — or a \
             `tokens()` accessor to catch this at compile time."
        );
        Tokenized::token(name, Length::Px(0.0))
    })
}

impl ThemeTokens for IdeaThemeRef {
    /// The theme's token entries, from the derived vocabulary
    /// ([`IdeaThemeDefaults`]'s `#[derive(Tokens)]`): every field's VALUE
    /// under the field's derived name, in declaration order (neutrals,
    /// intents, palette, effects, spacing, radius, typography).
    ///
    /// The name a field's `Tokenized` carries is ignored on purpose. A
    /// rebrand writes `t.colors.surface = color_token!("ok-surface", "#fff")`;
    /// keying the entry off `"ok-surface"` would land the value where
    /// nothing reads it and the override would silently no-op. The
    /// derived name is the one every sheet references.
    ///
    /// Plus the soft fills' hover and press steps ([`soft_state_entries`]),
    /// computed from this theme's own values, so a theme swap recomputes
    /// them with everything else, and the theme's own
    /// [`extension_tokens`](IdeaTheme::extension_tokens), and the tone
    /// groups' extra members ([`tone_group_entries`]).
    fn tokens(&self) -> Vec<TokenEntry> {
        let mut entries = IdeaThemeDefaults::from_theme(self).token_entries();
        entries.extend(soft_state_entries(self));
        entries.extend(self.extension_tokens());
        entries.extend(tone_group_entries(self));
        entries
    }
}

// =============================================================================
// Tone groups: every tone under both groups' names
// =============================================================================

macro_rules! palette_alias_names {
    ($($key:literal),+ $(,)?) => {
        [$(
            concat!("palette-", $key, "-solid-bg"), concat!("palette-", $key, "-solid-text"),
            concat!("palette-", $key, "-soft-bg"), concat!("palette-", $key, "-soft-text"),
            concat!("palette-", $key, "-fg"), concat!("palette-", $key, "-border"),
        )+]
    };
}

/// The seven intents under the `palette` tone group's names
/// (`palette-primary-solid-bg` …), intents in [`INTENT_NAMES`] order, six
/// slots each in [`INTENT_SLOTS`] order. Installed with the same values as
/// the intent's own tokens ([`tone_group_entries`]); canonical, so
/// [`canonical_color`] and the name predicates accept them.
pub const CANONICAL_TONE_ALIAS_TOKENS: [&str; 42] =
    palette_alias_names!("primary", "secondary", "neutral", "success", "danger", "warning", "info");

/// The tokens that make the two tone groups complete, beyond idea's own
/// fields: each intent's six colours again under the `palette` group's
/// names (the same values), and every registered tone's group tokens
/// ([`registered_tone_entries`](crate::extensible::registered_tone_entries)).
///
/// Categorization components (Tag, Chip, Avatar) draw the intents, the
/// twelve hues and the app's tones, so a template over the `palette` group
/// (`palette-{tone}-solid-bg`) must find every one of them there, and one
/// over `intent` must find an app tone. New names only: no token idea
/// installed before changes value (`tests/installed_tokens.rs`). The data
/// form (`design/themes/idea.theme.json`) derives the aliases from the
/// intents, so a theme that retints an intent moves its alias with it.
pub(crate) fn tone_group_entries(theme: &dyn IdeaTheme) -> Vec<TokenEntry> {
    let i = theme.intents();
    let blocks = [&i.primary, &i.secondary, &i.neutral, &i.success, &i.danger, &i.warning, &i.info];
    let mut out: Vec<TokenEntry> = CANONICAL_TONE_ALIAS_TOKENS
        .chunks(INTENT_SLOTS.len())
        .zip(blocks)
        .flat_map(|(names, b)| {
            let values = [&b.solid_bg, &b.solid_text, &b.soft_bg, &b.soft_text, &b.fg, &b.border];
            names.iter().zip(values).map(|(name, v)| TokenEntry { name, value: TokenValue::Color(v.value().clone()) })
        })
        .collect();
    out.extend(crate::extensible::registered_tone_entries(theme));
    out
}

// =============================================================================
// Soft fills under the pointer
// =============================================================================

/// `(tone key, hover token, pressed token)`, for one group's tones.
type SoftStateNames = (&'static str, &'static str, &'static str);

macro_rules! soft_state_names {
    ($prefix:literal; $($key:literal),+ $(,)?) => {
        [$(($key, concat!($prefix, "-", $key, "-soft-bg-hover"), concat!($prefix, "-", $key, "-soft-bg-pressed"))),+]
    };
}

/// The seven intents' soft hover / pressed tokens. The intents only: the
/// clickable surfaces that take a hover (Button, IconButton) draw the
/// semantic tones, never the palette hues.
const INTENT_SOFT_STATES: [SoftStateNames; 7] =
    soft_state_names!("intent"; "primary", "secondary", "neutral", "success", "danger", "warning", "info");

macro_rules! soft_state_list {
    ($($key:literal),+ $(,)?) => {
        [$(concat!("intent-", $key, "-soft-bg-hover"), concat!("intent-", $key, "-soft-bg-pressed")),+]
    };
}

/// The soft fills' hover and pressed tokens (`intent-<intent>-soft-bg-hover`
/// / `-pressed`). Canonical, so `color_token!` / [`canonical_color`] accept
/// them, but not fields of a theme: the install path computes their values
/// from each theme's `soft_bg` and overlays ([`soft_state_entries`]).
pub const CANONICAL_SOFT_STATE_TOKENS: [&str; 14] =
    soft_state_list!("primary", "secondary", "neutral", "success", "danger", "warning", "info");

/// The soft fill an intent tone's Soft surface takes while hovered
/// (`press == false`) or pressed: its `soft_bg` with the theme's
/// [`hover_overlay`](IdeaTheme::hover_overlay) /
/// [`pressed_overlay`](IdeaTheme::pressed_overlay) laid over it, as a token
/// the theme installs ([`soft_state_entries`]). A Soft fill is already a
/// pale wash, so the opacity dim the filled variants take does not show
/// on it. `None` for a key that is not one of the seven intents.
pub(crate) fn soft_state_token(
    key: &str,
    soft_bg: &Tokenized<Color>,
    theme: &dyn IdeaTheme,
    press: bool,
) -> Option<Tokenized<Color>> {
    let (_, hover, pressed) = INTENT_SOFT_STATES.iter().find(|(k, ..)| *k == key)?;
    let overlay = if press { theme.pressed_overlay() } else { theme.hover_overlay() };
    let fallback = Color(composite_over(&overlay.value().0, &soft_bg.value().0));
    Some(Tokenized::token(if press { pressed } else { hover }, fallback))
}

/// Every intent's soft hover and pressed fill for `theme`.
fn soft_state_entries(theme: &dyn IdeaTheme) -> Vec<TokenEntry> {
    let i = theme.intents();
    let soft_of = |key: &str| -> &Tokenized<Color> {
        match key {
            "primary" => &i.primary.soft_bg,
            "secondary" => &i.secondary.soft_bg,
            "neutral" => &i.neutral.soft_bg,
            "success" => &i.success.soft_bg,
            "danger" => &i.danger.soft_bg,
            "warning" => &i.warning.soft_bg,
            _ => &i.info.soft_bg,
        }
    };
    let hover = theme.hover_overlay().value().0.clone();
    let pressed = theme.pressed_overlay().value().0.clone();
    INTENT_SOFT_STATES
        .iter()
        .flat_map(|(key, hover_name, pressed_name)| {
            let soft = soft_of(key).value().0.clone();
            [
                TokenEntry { name: hover_name, value: TokenValue::Color(Color(composite_over(&hover, &soft))) },
                TokenEntry { name: pressed_name, value: TokenValue::Color(Color(composite_over(&pressed, &soft))) },
            ]
        })
        .collect()
}

/// `top` laid over `bottom` (source-over, straight alpha), as an `rgba()`
/// string. Either may be translucent: the dark theme's soft fills are.
pub(crate) fn composite_over(top: &str, bottom: &str) -> String {
    use runtime_core::color::{parse_or, Rgba};
    let (t, b) = (parse_or(top, Rgba::TRANSPARENT), parse_or(bottom, Rgba::TRANSPARENT));
    let (ta, ba) = (f32::from(t.a) / 255.0, f32::from(b.a) / 255.0);
    let a = ta + ba * (1.0 - ta);
    if a <= 0.0 {
        return "rgba(0, 0, 0, 0)".to_string();
    }
    let ch = |tc: u8, bc: u8| ((f32::from(tc) * ta + f32::from(bc) * ba * (1.0 - ta)) / a).round() as u8;
    let alpha = (a * 1000.0).round() / 1000.0;
    format!("rgba({}, {}, {}, {alpha})", ch(t.r, b.r), ch(t.g, b.g), ch(t.b, b.b))
}

// =============================================================================
// Default theme implementation
// =============================================================================

/// idea's theme as data — and, through `#[derive(Tokens)]`, its token
/// vocabulary. Every leaf installs under its field path in kebab case, with
/// the three plural groups named in the singular (`colors.surface_alt` →
/// `color-surface-alt`, reached as `t.color.surface_alt()`); the derive's
/// name table is what [`ThemeTokens::tokens`] installs and what
/// [`IdeaTokens`](crate::IdeaTokens) names, so the two cannot disagree.
///
/// Fallbacks (a token's value before a theme installs, and in build-time
/// CSS) come from [`light_theme`]. As a [`Tokens`] theme it owns its token
/// names: installing another token set that names a `color-…`, `spacing-…`
/// (…) token panics rather than silently overwriting idea's.
///
/// Apps normally install it through [`install_idea_theme`] (which also
/// publishes the default font and installs the component sheets) rather
/// than `IdeaThemeDefaults::install`.
#[derive(Clone, Tokens)]
#[tokens(default = light_theme, vocabulary = "IdeaThemeRef")]
pub struct IdeaThemeDefaults {
    #[tokens(rename = "color")]
    pub colors: Colors,
    #[tokens(rename = "intent")]
    pub intents: Intents,
    pub palette: Palette,
    /// Shadow, glow and gradient colors — see [`Effects`].
    #[tokens(rename = "effect")]
    pub effects: Effects,
    pub spacing: Spacing,
    pub radius: Radius,
    pub typography: Typography,
    /// The default body font family. Defaults to a system-sans stack
    /// ([`DEFAULT_FONT_STACK`]) so web text isn't serif; swap in a
    /// `FontFamily::Typeface(...)` (built via `typeface!`) for a brand
    /// face, or another system stack string. Not a token.
    #[tokens(skip)]
    pub font: FontFamily,
}

impl IdeaThemeDefaults {
    /// Any [`IdeaTheme`] as plain data — the values its getters return
    /// (through [`IdeaThemeRef`], so already canonical) plus its font.
    /// What the install path hands the derived token machinery.
    pub fn from_theme(theme: &dyn IdeaTheme) -> Self {
        IdeaThemeDefaults {
            colors: theme.colors().clone(),
            intents: theme.intents().clone(),
            palette: theme.palette().clone(),
            effects: theme.effects().clone(),
            spacing: theme.spacing().clone(),
            radius: theme.radius().clone(),
            typography: theme.typography().clone(),
            font: theme.font_family(),
        }
    }
}

impl IdeaTheme for IdeaThemeDefaults {
    fn colors(&self) -> &Colors {
        &self.colors
    }
    fn intents(&self) -> &Intents {
        &self.intents
    }
    fn palette(&self) -> &Palette {
        &self.palette
    }
    fn effects(&self) -> &Effects {
        &self.effects
    }
    fn spacing(&self) -> &Spacing {
        &self.spacing
    }
    fn radius(&self) -> &Radius {
        &self.radius
    }
    fn typography(&self) -> &Typography {
        &self.typography
    }
    fn font_family(&self) -> FontFamily {
        self.font.clone()
    }
}

const DEFAULT_SPACING: Spacing = Spacing {
    xs: 4.0,
    sm: 8.0,
    md: 12.0,
    lg: 16.0,
    xl: 24.0,
    xxl: 32.0,
};

const DEFAULT_RADIUS: Radius = Radius {
    sm: 4.0,
    md: 8.0,
    lg: 12.0,
};

const DEFAULT_TYPOGRAPHY: Typography = Typography {
    display_size: 40.0,
    h1_size: 32.0,
    h2_size: 24.0,
    h3_size: 19.0,
    body_xl_size: 18.0,
    body_lg_size: 16.0,
    body_size: 14.0,
    body_sm_size: 13.0,
    caption_size: 12.0,
    overline_size: 11.0,
};

fn tok(name: &'static str, fallback: &str) -> Tokenized<Color> {
    Tokenized::token(name, Color(fallback.into()))
}

/// Build an `IntentColors` with token names auto-derived from the
/// intent name (e.g. `"primary"` → tokens `intent-primary-solid-bg`,
/// `intent-primary-solid-text`, …) at **compile time** via `concat!`.
///
/// Order: `solid_bg, solid_text, soft_bg, soft_text, fg, border`.
///
/// A macro rather than a `fn` building names with `format!`: the names
/// must be `&'static str`, and leaking a fresh allocation per theme
/// construction (hot-reload, fixture teardown, tests) would accumulate.
macro_rules! intent_colors {
    (
        $name:literal,
        $solid_bg:expr, $solid_text:expr,
        $soft_bg:expr, $soft_text:expr,
        $fg:expr, $border:expr $(,)?
    ) => {
        IntentColors {
            solid_bg: tok(concat!("intent-", $name, "-solid-bg"), $solid_bg),
            solid_text: tok(concat!("intent-", $name, "-solid-text"), $solid_text),
            soft_bg: tok(concat!("intent-", $name, "-soft-bg"), $soft_bg),
            soft_text: tok(concat!("intent-", $name, "-soft-text"), $soft_text),
            fg: tok(concat!("intent-", $name, "-fg"), $fg),
            border: tok(concat!("intent-", $name, "-border"), $border),
        }
    };
}

/// [`intent_colors!`] for a palette hue: tokens `palette-<hue>-<slot>`.
/// Same slot order.
macro_rules! palette_colors {
    (
        $name:literal,
        $solid_bg:expr, $solid_text:expr,
        $soft_bg:expr, $soft_text:expr,
        $fg:expr, $border:expr $(,)?
    ) => {
        IntentColors {
            solid_bg: tok(concat!("palette-", $name, "-solid-bg"), $solid_bg),
            solid_text: tok(concat!("palette-", $name, "-solid-text"), $solid_text),
            soft_bg: tok(concat!("palette-", $name, "-soft-bg"), $soft_bg),
            soft_text: tok(concat!("palette-", $name, "-soft-text"), $soft_text),
            fg: tok(concat!("palette-", $name, "-fg"), $fg),
            border: tok(concat!("palette-", $name, "-border"), $border),
        }
    };
}

/// The light palette, on the Tailwind hue scales.
///
/// Every `*_text` slot is legible on its own background — the contract an
/// Avatar's initials (or any text-on-fill) relies on. Solid fills use the
/// 600 shade under white text; the hues whose 600 is too light for white
/// at AA (orange, green, teal, cyan) step to 700, and the three yellows
/// (amber, yellow, lime) — which never carry white well — use a bright
/// 400 fill under their 950 shade instead. Soft is the 100 tint under the
/// 800 shade; `fg` (text on the page) is 700; `border` is 300.
fn light_palette() -> Palette {
    Palette {
        red: palette_colors!("red", "#dc2626", "#ffffff", "#fee2e2", "#991b1b", "#b91c1c", "#fca5a5"),
        orange: palette_colors!("orange", "#c2410c", "#ffffff", "#ffedd5", "#9a3412", "#c2410c", "#fdba74"),
        amber: palette_colors!("amber", "#fbbf24", "#451a03", "#fef3c7", "#92400e", "#b45309", "#fcd34d"),
        yellow: palette_colors!("yellow", "#facc15", "#422006", "#fef9c3", "#854d0e", "#a16207", "#fde047"),
        lime: palette_colors!("lime", "#a3e635", "#1a2e05", "#ecfccb", "#3f6212", "#4d7c0f", "#bef264"),
        green: palette_colors!("green", "#15803d", "#ffffff", "#dcfce7", "#166534", "#15803d", "#86efac"),
        teal: palette_colors!("teal", "#0f766e", "#ffffff", "#ccfbf1", "#115e59", "#0f766e", "#5eead4"),
        cyan: palette_colors!("cyan", "#0e7490", "#ffffff", "#cffafe", "#155e75", "#0e7490", "#67e8f9"),
        blue: palette_colors!("blue", "#2563eb", "#ffffff", "#dbeafe", "#1e40af", "#1d4ed8", "#93c5fd"),
        indigo: palette_colors!("indigo", "#4f46e5", "#ffffff", "#e0e7ff", "#3730a3", "#4338ca", "#a5b4fc"),
        violet: palette_colors!("violet", "#7c3aed", "#ffffff", "#ede9fe", "#5b21b6", "#6d28d9", "#c4b5fd"),
        pink: palette_colors!("pink", "#db2777", "#ffffff", "#fce7f3", "#9d174d", "#be185d", "#f9a8d4"),
    }
}

/// The dark palette — the dark intents' shape: a bright 500 fill under the
/// hue's 950 shade, a translucent 500 soft wash under the 300 shade, `fg`
/// 400, and a translucent 500 border. The five hues too saturated for dark
/// text on their 500 (red, blue, indigo, violet, pink) carry white text
/// instead — on their 600, because white on the 500 measures 3.5–4.5:1,
/// under AA (pinned by `palette_text_pairs_meet_wcag_aa`).
fn dark_palette() -> Palette {
    Palette {
        red: palette_colors!("red", "#dc2626", "#ffffff", "rgba(239, 68, 68, 0.16)", "#fca5a5", "#f87171", "rgba(239, 68, 68, 0.36)"),
        orange: palette_colors!("orange", "#f97316", "#431407", "rgba(249, 115, 22, 0.16)", "#fdba74", "#fb923c", "rgba(249, 115, 22, 0.36)"),
        amber: palette_colors!("amber", "#f59e0b", "#451a03", "rgba(245, 158, 11, 0.16)", "#fcd34d", "#fbbf24", "rgba(245, 158, 11, 0.36)"),
        yellow: palette_colors!("yellow", "#eab308", "#422006", "rgba(234, 179, 8, 0.16)", "#fde047", "#facc15", "rgba(234, 179, 8, 0.36)"),
        lime: palette_colors!("lime", "#84cc16", "#1a2e05", "rgba(132, 204, 22, 0.16)", "#bef264", "#a3e635", "rgba(132, 204, 22, 0.36)"),
        green: palette_colors!("green", "#22c55e", "#052e16", "rgba(34, 197, 94, 0.16)", "#86efac", "#4ade80", "rgba(34, 197, 94, 0.36)"),
        teal: palette_colors!("teal", "#14b8a6", "#042f2e", "rgba(20, 184, 166, 0.16)", "#5eead4", "#2dd4bf", "rgba(20, 184, 166, 0.36)"),
        cyan: palette_colors!("cyan", "#06b6d4", "#083344", "rgba(6, 182, 212, 0.16)", "#67e8f9", "#22d3ee", "rgba(6, 182, 212, 0.36)"),
        blue: palette_colors!("blue", "#2563eb", "#ffffff", "rgba(59, 130, 246, 0.16)", "#93c5fd", "#60a5fa", "rgba(59, 130, 246, 0.36)"),
        indigo: palette_colors!("indigo", "#4f46e5", "#ffffff", "rgba(99, 102, 241, 0.16)", "#a5b4fc", "#818cf8", "rgba(99, 102, 241, 0.36)"),
        violet: palette_colors!("violet", "#7c3aed", "#ffffff", "rgba(139, 92, 246, 0.16)", "#c4b5fd", "#a78bfa", "rgba(139, 92, 246, 0.36)"),
        pink: palette_colors!("pink", "#db2777", "#ffffff", "rgba(236, 72, 153, 0.16)", "#f9a8d4", "#f472b6", "rgba(236, 72, 153, 0.36)"),
    }
}

/// The built-in themes' effects: no glow (every glow slot fully transparent —
/// the components still declare the glow, so a theme that sets these colors
/// lights it up without a different stylesheet), the soft neutral drop
/// shadow an `Elevated` Card has always cast, and an indigo → violet → pink
/// accent gradient on the 600 shades, each of which carries white text at
/// WCAG AA (pinned by `effect_gradient_text_meets_wcag_aa`).
fn default_effects() -> Effects {
    const NO_GLOW: &str = "rgba(0, 0, 0, 0)";
    Effects {
        shadow: tok("effect-shadow", "rgba(23, 23, 23, 0.10)"),
        glow_primary: tok("effect-glow-primary", NO_GLOW),
        glow_secondary: tok("effect-glow-secondary", NO_GLOW),
        glow_neutral: tok("effect-glow-neutral", NO_GLOW),
        glow_success: tok("effect-glow-success", NO_GLOW),
        glow_danger: tok("effect-glow-danger", NO_GLOW),
        glow_warning: tok("effect-glow-warning", NO_GLOW),
        glow_info: tok("effect-glow-info", NO_GLOW),
        gradient_start: tok("effect-gradient-start", "#4f46e5"),
        gradient_mid: tok("effect-gradient-mid", "#7c3aed"),
        gradient_end: tok("effect-gradient-end", "#db2777"),
        gradient_text: tok("effect-gradient-text", "#ffffff"),
    }
}

pub fn light_theme() -> IdeaThemeDefaults {
    IdeaThemeDefaults {
        colors: Colors {
            // The neutrals are GRAY with a trace of warmth: no blue in
            // them (not slate) and no visible yellow either.
            //
            // The primary surface is nearly white, and a white control or
            // card on it is a subtle step, read as much by its border as
            // by its fill; the ground behind the surface is a clear step
            // darker.
            background: tok("color-background", "#f1f1f0"),
            surface: tok("color-surface", "#fcfcfb"),
            surface_alt: tok("color-surface-alt", "#f5f5f4"),
            control: tok("color-control", "#ffffff"),

            text: tok("color-text", "#1a1a19"),
            // As light as WCAG AA (4.5:1) allows on every surface muted
            // text sits on; the darkest of them, the table's hovered
            // highlight row, sets it. Same gray hue as the neutrals.
            text_muted: tok("color-text-muted", "#686866"),
            text_inverse: tok("color-text-inverse", "#ffffff"),

            border: tok("color-border", "#e8e8e6"),
            border_hover: tok("color-border-hover", "#d6d6d3"),
            border_strong: tok("color-border-strong", "#a3a3a0"),

            focus_ring: tok("color-focus-ring", "#6366f1"),
            overlay: tok("color-overlay", "rgba(23, 23, 23, 0.45)"),

            // Defaults to the `surface_alt` value — table headers keep
            // the exact tint they had before the token existed.
            table_header: tok("color-table-header", "#f5f5f4"),
            // Names `color-surface`: it follows this theme's `surface`
            // (and an app's recoloured one) until an app sets its own
            // (`table_surface_of`).
            table_surface: tok("color-surface", "#fcfcfb"),

            // Table row tones — the intent soft tints, which are already
            // opaque in this theme; hover steps one shade deeper.
            table_row_highlight: tok("color-table-row-highlight", "#eef2ff"),
            table_row_highlight_hover: tok("color-table-row-highlight-hover", "#e0e7ff"),
            table_row_warning: tok("color-table-row-warning", "#fffbeb"),
            table_row_warning_hover: tok("color-table-row-warning-hover", "#fef3c7"),
            table_row_danger: tok("color-table-row-danger", "#fef2f2"),
            table_row_danger_hover: tok("color-table-row-danger-hover", "#fee2e2"),
        },
        intents: Intents {
            // primary: indigo
            primary: intent_colors!(
                "primary",
                "#4f46e5", "#ffffff",
                "#eef2ff", "#3730a3",
                "#4f46e5", "#c7d2fe",
            ),
            // secondary: gray. Its soft fill is a translucent gray, like
            // neutral's below, one step stronger.
            secondary: intent_colors!(
                "secondary",
                "#525250", "#ffffff",
                "rgba(82, 82, 80, 0.14)", "#404040",
                "#525250", "#d4d4d2",
            ),
            // neutral: solid is a dark gray (think "Cancel" buttons). Soft
            // is a translucent gray wash, so it darkens whatever it sits on
            // by the same step: about 1.2:1 against `surface` and against
            // `background` (dark's neutral wash is 1.22:1), and it follows
            // a theme that recolours either. An opaque wash a shade off
            // `surface` vanishes on `surface` and reads lighter than the
            // `background` ground.
            neutral: intent_colors!(
                "neutral",
                "#404040", "#ffffff",
                "rgba(82, 82, 80, 0.12)", "#404040",
                "#525250", "#e5e5e3",
            ),
            success: intent_colors!(
                "success",
                "#15803d", "#ffffff",
                "#f0fdf4", "#15803d",
                "#16a34a", "#bbf7d0",
            ),
            danger: intent_colors!(
                "danger",
                "#dc2626", "#ffffff",
                "#fef2f2", "#b91c1c",
                "#dc2626", "#fecaca",
            ),
            warning: intent_colors!(
                "warning",
                "#b45309", "#ffffff",
                "#fffbeb", "#92400e",
                "#b45309", "#fde68a",
            ),
            // info: cyan — visually distinct from primary's indigo.
            info: intent_colors!(
                "info",
                "#0e7490", "#ffffff",
                "#ecfeff", "#155e75",
                "#0891b2", "#a5f3fc",
            ),
        },
        palette: light_palette(),
        effects: default_effects(),
        spacing: DEFAULT_SPACING.clone(),
        radius: DEFAULT_RADIUS.clone(),
        typography: DEFAULT_TYPOGRAPHY.clone(),
        font: FontFamily::System(DEFAULT_FONT_STACK.to_string()),
    }
}

pub fn dark_theme() -> IdeaThemeDefaults {
    IdeaThemeDefaults {
        colors: Colors {
            background: tok("color-background", "#0e0e0e"),
            surface: tok("color-surface", "#171716"),
            surface_alt: tok("color-surface-alt", "#252524"),
            // Lifted off the surface, where light's control is brighter
            // than its surface: a control is the lighter thing in both.
            control: tok("color-control", "#1e1e1d"),

            text: tok("color-text", "#f2f2f0"),
            // As dark as WCAG AA (4.5:1) allows on every surface muted
            // text sits on; the lightest of them, the table's hovered
            // warning row, sets it.
            text_muted: tok("color-text-muted", "#a4a4a1"),
            text_inverse: tok("color-text-inverse", "#0e0e0e"),

            border: tok("color-border", "#2a2a29"),
            border_hover: tok("color-border-hover", "#3a3a38"),
            border_strong: tok("color-border-strong", "#525250"),

            focus_ring: tok("color-focus-ring", "#818cf8"),
            overlay: tok("color-overlay", "rgba(0, 0, 0, 0.62)"),

            // Matches dark `surface_alt` — see `light_theme`.
            table_header: tok("color-table-header", "#252524"),
            // Follows dark `surface` — see `light_theme`.
            table_surface: tok("color-surface", "#171716"),

            // Table row tones — the dark intent tints (rgba over the
            // surface) precomposited onto `surface` #171716, so they stay
            // opaque over a frozen column (see `Colors::table_row_highlight`).
            table_row_highlight: tok("color-table-row-highlight", "#232439"),
            table_row_highlight_hover: tok("color-table-row-highlight-hover", "#2b2c4f"),
            table_row_warning: tok("color-table-row-warning", "#382b14"),
            table_row_warning_hover: tok("color-table-row-warning-hover", "#4c3713"),
            table_row_danger: tok("color-table-row-danger", "#371e1d"),
            table_row_danger_hover: tok("color-table-row-danger-hover", "#4b2221"),
        },
        intents: Intents {
            primary: intent_colors!(
                "primary",
                "#6366f1", "#ffffff",
                "rgba(99, 102, 241, 0.16)", "#c7d2fe",
                "#a5b4fc", "rgba(99, 102, 241, 0.42)",
            ),
            secondary: intent_colors!(
                "secondary",
                "#737370", "#ffffff",
                "rgba(163, 163, 160, 0.14)", "#d4d4d2",
                "#d4d4d2", "rgba(163, 163, 160, 0.32)",
            ),
            neutral: intent_colors!(
                "neutral",
                "#525250", "#ffffff",
                "rgba(163, 163, 160, 0.12)", "#d4d4d2",
                "#d4d4d2", "rgba(163, 163, 160, 0.26)",
            ),
            success: intent_colors!(
                "success",
                "#22c55e", "#04210f",
                "rgba(34, 197, 94, 0.15)", "#86efac",
                "#4ade80", "rgba(34, 197, 94, 0.36)",
            ),
            danger: intent_colors!(
                "danger",
                "#ef4444", "#ffffff",
                "rgba(239, 68, 68, 0.15)", "#fca5a5",
                "#f87171", "rgba(239, 68, 68, 0.36)",
            ),
            warning: intent_colors!(
                "warning",
                "#f59e0b", "#231400",
                "rgba(245, 158, 11, 0.15)", "#fcd34d",
                "#fbbf24", "rgba(245, 158, 11, 0.36)",
            ),
            info: intent_colors!(
                "info",
                "#06b6d4", "#04212a",
                "rgba(6, 182, 212, 0.15)", "#67e8f9",
                "#22d3ee", "rgba(6, 182, 212, 0.36)",
            ),
        },
        palette: dark_palette(),
        effects: default_effects(),
        spacing: DEFAULT_SPACING.clone(),
        radius: DEFAULT_RADIUS.clone(),
        typography: DEFAULT_TYPOGRAPHY.clone(),
        font: FontFamily::System(DEFAULT_FONT_STACK.to_string()),
    }
}

// =============================================================================
// Installation API
// =============================================================================

/// Publish the idea theme's default font to runtime-core so EVERY text node
/// whose style sets no `font_family` inherits it at apply time (see
/// [`runtime_core::set_default_text_font`]). This is what makes `theme.font` a
/// true global default — not just a value the `Typography`/component sheets opt
/// into. Called on every install + swap so a theme change re-publishes it.
fn sync_default_text_font(theme: &IdeaThemeRef) {
    runtime_core::set_default_text_font(Some(theme.font_family()));
}

/// Install `theme` as the app's theme. An app that had chosen a scheme
/// ([`set_idea_color_scheme`], [`install_idea_theme_schemes`]) no longer
/// follows the OS: this theme is its choice now.
pub fn install_idea_theme<T: IdeaTheme>(theme: T) {
    SCHEME_CHOICE.with(|c| c.set(None));
    install_idea_theme_ref(IdeaThemeRef::new(theme));
}

fn install_idea_theme_ref(theme: IdeaThemeRef) {
    sync_default_text_font(&theme);
    crate::theme_runtime::install_idea(theme);
}

/// Swap the app's theme. Like [`install_idea_theme`], it ends following
/// the OS.
pub fn set_idea_theme<T: IdeaTheme>(theme: T) {
    SCHEME_CHOICE.with(|c| c.set(None));
    let theme = IdeaThemeRef::new(theme);
    sync_default_text_font(&theme);
    crate::theme_runtime::set_idea(theme);
}

/// Switch the app between its light and dark themes — the pair
/// [`install_idea_theme_schemes`] installed, or idea's built-in
/// [`light_theme`] / [`dark_theme`] if the app installed none. `Auto`
/// follows the platform's preference, live: when the OS switches, so does
/// the theme. `Light` / `Dark` stay put whatever the OS does. Apps that
/// layer their own tokens on the theme follow the same changes through
/// [`system_color_scheme`](runtime_core::system_color_scheme).
///
/// A `#[host_fn]`: remote code calling it switches the APP's theme (a theme
/// is the app's state; the bundle has none of its own), which every screen
/// follows, remote ones through their token stylesheets.
#[runtime_core::host_fn]
pub fn set_idea_color_scheme(scheme: runtime_core::ColorScheme) {
    SCHEME_CHOICE.with(|c| c.set(Some(scheme)));
    follow_system_scheme();
    let theme = scheme_theme(wants_dark(scheme, runtime_core::color_scheme()));
    sync_default_text_font(&theme);
    crate::theme_runtime::set_idea(theme);
}

/// Describe one switchable palette to the framework WITHOUT installing
/// it — its token set plus the name and system preference it answers to.
///
/// Only static rendering consumes these. A live app re-publishes tokens
/// on every swap, so it never needs the inactive palettes; a
/// server-rendered page is written before the reader's preference is
/// knowable, so it must carry them all or it paints the render-time
/// theme and corrects only once the bundle boots — the white flash
/// before a dark page settles.
///
/// Pair with [`install_theme_palettes`](runtime_core::install_theme_palettes):
///
/// ```ignore
/// // Any install style — reactive here — still drives the LIVE app:
/// install_idea_theme_reactive(move || themed(dark_mode().get()));
/// // …and this tells a static render what the other palettes look like:
/// install_theme_palettes(&[
///     idea_theme_palette("light", Some(ColorScheme::Light), themed(false)),
///     idea_theme_palette("dark", Some(ColorScheme::Dark), themed(true)),
/// ]);
/// ```
///
/// `scheme` is what earns a `prefers-color-scheme` block (no JavaScript,
/// no flash). `None` makes the palette reachable only through
/// `[data-theme="<name>"]` — right for a brand or high-contrast variant
/// that no system preference implies.
pub fn idea_theme_palette<T: IdeaTheme>(
    name: &'static str,
    scheme: Option<runtime_core::ColorScheme>,
    theme: T,
) -> runtime_core::ThemePalette {
    runtime_core::ThemePalette {
        name,
        scheme,
        tokens: IdeaThemeRef::new(theme).tokens(),
    }
}

/// Install a light/dark pair: the one matching the platform's reported
/// [`color_scheme`](runtime_core::color_scheme) becomes active, and BOTH
/// are declared so a static render can serialize them
/// ([`idea_theme_palette`] explains why that matters).
///
/// The one-call form of the common case. It gives a statically rendered
/// site a correct first paint for light and dark readers alike with no
/// script at all. The app starts in `Auto`: when the OS switches, the
/// pair's other member takes over. For a manual toggle between the pair,
/// call [`set_idea_color_scheme`] (remote code can too: it is a
/// `#[host_fn]`); `Auto` hands the choice back to the OS. An app whose
/// toggle drives more than the theme can instead run
/// `install_idea_theme_reactive` on its own signal and call
/// [`install_theme_palettes`](runtime_core::install_theme_palettes)
/// directly.
///
/// To let a stored choice survive the first paint, stamp
/// `data-theme="light"|"dark"` on the document element from a small
/// inline `<head>` script; the emitted CSS already answers to it. Keeping
/// that attribute in sync with later toggles is the app's job.
pub fn install_idea_theme_schemes<T: IdeaTheme + Clone>(light: T, dark: T) {
    SCHEMES.with(|s| *s.borrow_mut() = Some((Rc::new(light.clone()), Rc::new(dark.clone()))));
    SCHEME_CHOICE.with(|c| c.set(Some(runtime_core::ColorScheme::Auto)));
    follow_system_scheme();
    install_idea_theme_ref(scheme_theme(wants_dark(runtime_core::ColorScheme::Auto, runtime_core::color_scheme())));
    runtime_core::install_theme_palettes(&[
        idea_theme_palette("light", Some(runtime_core::ColorScheme::Light), light),
        idea_theme_palette("dark", Some(runtime_core::ColorScheme::Dark), dark),
    ]);
}

/// Install an idea theme whose choice is **reactive**: `select` re-runs whenever
/// a signal it reads changes, swapping the active theme — so a dark-mode toggle
/// (or any signal-driven theme) needs no hand-rolled `effect!` that calls
/// [`set_idea_theme`].
///
/// ```ignore
/// let dark = signal(false);
/// install_idea_theme_reactive(move || if dark.get() { dark_theme() } else { light_theme() });
/// // flipping `dark` now re-themes the whole app.
/// ```
///
/// This is the closure-driven peer of [`install_themes`](crate::install_themes)
/// (which is keyed by a `Signal<String>`): reach for it when the source of truth
/// is a `bool`/enum signal you also read elsewhere, so you don't need a parallel
/// string signal. The internal effect's first run applies the initial theme (subscribing to whatever `select`
/// reads) and later runs swap it.
pub fn install_idea_theme_reactive<T, F>(select: F)
where
    T: IdeaTheme + 'static,
    F: FnMut() -> T + 'static,
{
    // `select` is the app's choice now, not the OS: for one that follows
    // the OS, read `system_color_scheme()` inside it.
    SCHEME_CHOICE.with(|c| c.set(None));
    let mut select = select;
    let mut primed = false;
    let sub = watch(move || {
        let theme = IdeaThemeRef::new(select());
        sync_default_text_font(&theme);
        if primed {
            crate::theme_runtime::set_idea(theme);
        } else {
            primed = true;
            crate::theme_runtime::install_idea(theme);
        }
    });
    // Single-slot: replacing the keepalive drops any prior Subscription,
    // disposing the previous install's effect.
    REACTIVE_THEME_KEEPALIVE.with(|k| *k.borrow_mut() = Some(sub));
}

/// Build a reactive color closure for a navigator's `header_*` /
/// `title_color` slot. The closure reads `active_theme()` on each
/// call, so it returns the *current* theme's color and the
/// surrounding Effect (set up by the navigator backend) re-fires on
/// theme swap — header bar and title re-tint without remounting.
///
/// ```ignore
/// Screen::new(page)
///     .header_background(idea_color(|c| c.surface.clone()))
///     .title_color(idea_color(|c| c.text.clone()))
///     .header_tint(idea_color(|c| c.text.clone()))
/// ```
pub fn idea_color<F>(getter: F) -> impl Fn() -> Color + 'static
where
    F: Fn(&Colors) -> Tokenized<Color> + 'static,
{
    move || {
        let theme = crate::theme_runtime::active_theme();
        let idea = theme
            .downcast_ref::<IdeaThemeRef>()
            .expect("idea_color: active theme is not an IdeaThemeRef — call install_idea_theme(...) first");
        getter(idea.colors()).value().clone()
    }
}

/// Build a reactive header-style closure for a navigator's bundled
/// `.header(...)` call. The closure is handed the current `IdeaTheme`
/// reference and returns the SDK's `HeaderStyle` (each navigator SDK
/// defines its own — e.g. `stack_navigator::HeaderStyle`). Re-invoked on
/// every theme swap.
///
/// Generic over `HS` so authors can use `idea_header` with whichever
/// navigator SDK they're driving:
///
/// ```ignore
/// use stack_navigator::{HeaderStyle, StackNavigator};
///
/// StackNavigator::new(&ROUTE)
///     .header(idea_header::<HeaderStyle, _>(|t| HeaderStyle {
///         background: Some(t.colors().surface.value().clone()),
///         title: Some(t.colors().text.value().clone()),
///         tint: Some(t.colors().text.value().clone()),
///         body_background: Some(t.colors().background.value().clone()),
///     }))
/// ```
pub fn idea_header<HS, F>(builder: F) -> impl Fn() -> HS + 'static
where
    HS: 'static,
    F: Fn(&IdeaThemeRef) -> HS + 'static,
{
    move || {
        let theme = crate::theme_runtime::active_theme();
        let idea = theme
            .downcast_ref::<IdeaThemeRef>()
            .expect("idea_header: active theme is not an IdeaThemeRef — call install_idea_theme(...) first");
        builder(idea)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_core::{FontFamily, Length, TokenValue};
    use crate::theme_runtime::{active_theme_untracked, ThemeTokens};

    /// The active theme's `color-background` token value (the cheapest
    /// light-vs-dark discriminant) — read untracked so the test isn't itself a
    /// reactive subscriber.
    fn active_background() -> Color {
        let theme = active_theme_untracked();
        let idea = theme.downcast_ref::<IdeaThemeRef>().expect("active theme is an IdeaThemeRef");
        idea.tokens()
            .into_iter()
            .find(|e| e.name == "color-background")
            .and_then(|e| match e.value {
                TokenValue::Color(c) => Some(c),
                _ => None,
            })
            .expect("color-background token present")
    }

    fn theme_background(t: IdeaThemeDefaults) -> Color {
        IdeaThemeRef::new(t)
            .tokens()
            .into_iter()
            .find(|e| e.name == "color-background")
            .and_then(|e| match e.value {
                TokenValue::Color(c) => Some(c),
                _ => None,
            })
            .expect("color-background token present")
    }

    /// `install_idea_theme_reactive` applies the initial theme AND re-applies
    /// when a signal its selector reads changes — without the app hand-rolling an
    /// `effect!` that calls `set_idea_theme`. (`Signal::set` runs subscribed
    /// effects synchronously, so no flush is needed.)
    #[test]
    fn reactive_theme_swaps_when_its_signal_flips() {
        crate::testing::with_test_world(|| {
            let light_bg = theme_background(light_theme());
            let dark_bg = theme_background(dark_theme());
            assert_ne!(light_bg.0, dark_bg.0, "light/dark backgrounds must differ for this test");

            // The free `signal(...)` constructor — `Signal` has no inherent
            // `new`, because creation is world-ambient.
            let dark = runtime_core::signal(false); // Copy: a clone moves into the selector
            install_idea_theme_reactive(move || if dark.get() { dark_theme() } else { light_theme() });
            assert_eq!(active_background().0, light_bg.0, "initial theme is light");

            dark.set(true);
            // Writes stage until the flush `commit()` runs.
            crate::testing::commit();
            assert_eq!(active_background().0, dark_bg.0, "flipping the signal re-themes");

            dark.set(false);
            crate::testing::commit();
            assert_eq!(active_background().0, light_bg.0, "and flips back");

            // Free the effect's arena slot before thread teardown (see the
            // INSTALL_THEMES_KEEPALIVE test for why).
            super::REACTIVE_THEME_KEEPALIVE.with(|k| *k.borrow_mut() = None);
        });
    }

    /// `set_idea_color_scheme` (the host function remote code toggles the
    /// app's theme with): idea's built-in pair when the app installed none,
    /// the app's own pair once installed. The pair is installed SWAPPED
    /// here, so passing proves the installed one is used.
    #[test]
    fn set_idea_color_scheme_switches_the_installed_pair() {
        crate::testing::with_test_world(|| {
            let light_bg = theme_background(light_theme());
            let dark_bg = theme_background(dark_theme());
            install_idea_theme(light_theme());

            set_idea_color_scheme(runtime_core::ColorScheme::Dark);
            assert_eq!(active_background().0, dark_bg.0, "built-in dark with no pair installed");
            set_idea_color_scheme(runtime_core::ColorScheme::Light);
            assert_eq!(active_background().0, light_bg.0, "built-in light");

            install_idea_theme_schemes(dark_theme(), light_theme());
            set_idea_color_scheme(runtime_core::ColorScheme::Dark);
            assert_eq!(active_background().0, light_bg.0, "the installed pair's dark slot");
            set_idea_color_scheme(runtime_core::ColorScheme::Light);
            assert_eq!(active_background().0, dark_bg.0, "the installed pair's light slot");
            SCHEMES.with(|s| *s.borrow_mut() = None);
        });
    }

    /// CrewForge: in `Auto` the app showed the right theme at launch and
    /// kept it when the OS switched. The pair now follows a reported
    /// change; an explicit `Light` / `Dark`, or a theme of the app's own,
    /// stays put. Installed SWAPPED, so passing proves the pair is used.
    #[test]
    fn regression_auto_follows_the_os_and_an_explicit_choice_does_not() {
        crate::testing::with_test_world(|| {
            runtime_core::host::reset_color_scheme_for_tests();
            FOLLOWING_SYSTEM.with(|f| f.set(false));
            let light_bg = theme_background(light_theme());
            let dark_bg = theme_background(dark_theme());
            runtime_core::host::install_current_color_scheme(runtime_core::ColorScheme::Light);
            install_idea_theme_schemes(dark_theme(), light_theme());
            assert_eq!(active_background().0, dark_bg.0, "Auto under a light OS: the pair's light slot");

            runtime_core::host::report_color_scheme(runtime_core::ColorScheme::Dark);
            assert_eq!(active_background().0, light_bg.0, "the OS went dark: the pair's dark slot");

            set_idea_color_scheme(runtime_core::ColorScheme::Light);
            runtime_core::host::report_color_scheme(runtime_core::ColorScheme::Light);
            runtime_core::host::report_color_scheme(runtime_core::ColorScheme::Dark);
            assert_eq!(active_background().0, dark_bg.0, "explicit Light ignores the OS");

            set_idea_color_scheme(runtime_core::ColorScheme::Auto);
            assert_eq!(active_background().0, light_bg.0, "back to Auto: the OS's dark, at once");

            install_idea_theme(light_theme());
            runtime_core::host::report_color_scheme(runtime_core::ColorScheme::Light);
            runtime_core::host::report_color_scheme(runtime_core::ColorScheme::Dark);
            assert_eq!(active_background().0, light_bg.0, "a theme of the app's own ignores the OS");

            SCHEMES.with(|s| *s.borrow_mut() = None);
            runtime_core::host::reset_color_scheme_for_tests();
        });
    }

    /// Regression: installing a theme read only idea's derived fields, so
    /// a tone's `tokens = [...]` and any token a theme added of its own
    /// were never registered: a sheet naming one drew its fallback, and a
    /// value that differed between light and dark never swapped.
    #[test]
    fn regression_a_themes_own_tokens_install_and_swap() {
        crate::testing::with_test_world(|| {
            crate::tone! {
                Brand using self, theme {
                    key = "brand_tokens_test",
                    fill_bg = theme.colors().text.clone(),
                    fill_fg = theme.colors().background.clone(),
                    soft_bg = theme.colors().surface_alt.clone(),
                    soft_fg = theme.colors().text.clone(),
                    stroke_color = theme.colors().border.clone(),
                    stroke_fg = theme.colors().text.clone(),
                    ghost_fg = theme.colors().text.clone(),
                    disabled = theme.colors().text_muted.clone(),
                    focus_ring = theme.colors().focus_ring.clone(),
                    tokens = ["brand-tokens-test-fill" => "#ff0000"],
                }
            }
            crate::app_theme! {
                BrandTheme { idea: IdeaThemeDefaults, tones: [Brand] }
            }
            let read = |name: &'static str| Tokenized::token(name, Color("fallback".into())).resolve().0;

            install_idea_theme(BrandTheme { idea: light_theme() });
            assert_eq!(read("brand-tokens-test-fill"), "#ff0000", "a tone's tokens install with the theme");

            /// A theme whose own token differs per instance, as a light and
            /// a dark theme's would.
            #[derive(Clone)]
            struct Marked {
                idea: IdeaThemeDefaults,
                mark: &'static str,
            }
            impl IdeaTheme for Marked {
                fn colors(&self) -> &Colors {
                    IdeaTheme::colors(&self.idea)
                }
                fn intents(&self) -> &Intents {
                    IdeaTheme::intents(&self.idea)
                }
                fn palette(&self) -> &Palette {
                    IdeaTheme::palette(&self.idea)
                }
                fn effects(&self) -> &Effects {
                    IdeaTheme::effects(&self.idea)
                }
                fn spacing(&self) -> &Spacing {
                    IdeaTheme::spacing(&self.idea)
                }
                fn radius(&self) -> &Radius {
                    IdeaTheme::radius(&self.idea)
                }
                fn typography(&self) -> &Typography {
                    IdeaTheme::typography(&self.idea)
                }
                fn extension_tokens(&self) -> Vec<TokenEntry> {
                    vec![TokenEntry { name: "brand-tokens-test-mark", value: TokenValue::Color(Color(self.mark.into())) }]
                }
            }
            install_idea_theme(Marked { idea: light_theme(), mark: "#111111" });
            assert_eq!(read("brand-tokens-test-mark"), "#111111");
            set_idea_theme(Marked { idea: dark_theme(), mark: "#222222" });
            assert_eq!(read("brand-tokens-test-mark"), "#222222", "swapping the theme swaps its token's value");
        });
    }

    /// Two theme impls with different spacing/radius/typography should
    /// emit different token values via the `ThemeTokens::tokens()`
    /// pipeline that `install_theme` / `set_theme` consume — that's
    /// the only contract the framework relies on to flow theme values
    /// into rendered stylesheets.
    fn find_length<'a>(toks: &'a [TokenEntry], name: &str) -> &'a Length {
        let entry = toks
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("token '{}' not emitted", name));
        match &entry.value {
            TokenValue::Length(l) => l,
            other => panic!("token '{}' is not a Length ({:?})", name, other),
        }
    }

    fn px(l: &Length) -> f32 {
        match l {
            Length::Px(v) => *v,
            other => panic!("expected Px, got {:?}", other),
        }
    }

    fn make_theme(sm: f32, radius_md: f32, body_size: f32) -> IdeaThemeDefaults {
        let mut t = light_theme();
        t.spacing.sm = sm;
        t.radius.md = radius_md;
        t.typography.body_size = body_size;
        t
    }

    /// The control fill is its own token, and a step apart from the
    /// primary surface in both themes: a control that matched the surface
    /// it stands on would read as a bare frame.
    #[test]
    fn the_control_fill_is_a_token_apart_from_the_surface() {
        for theme in [light_theme(), dark_theme()] {
            assert_eq!(theme.colors.control.name(), Some("color-control"));
            assert_ne!(theme.colors.control.resolve().0, theme.colors.surface.resolve().0);
            assert_ne!(theme.colors.surface.resolve().0, theme.colors.background.resolve().0);
        }
    }

    #[test]
    fn theme_tokens_include_spacing_radius_typography() {
        let theme = IdeaThemeRef::new(make_theme(8.0, 8.0, 14.0));
        let toks = theme.tokens();
        // Spacing.
        assert_eq!(px(find_length(&toks, "spacing-xs")), 4.0);
        assert_eq!(px(find_length(&toks, "spacing-sm")), 8.0);
        assert_eq!(px(find_length(&toks, "spacing-md")), 12.0);
        assert_eq!(px(find_length(&toks, "spacing-lg")), 16.0);
        assert_eq!(px(find_length(&toks, "spacing-xl")), 24.0);
        assert_eq!(px(find_length(&toks, "spacing-xxl")), 32.0);
        // Radius.
        assert_eq!(px(find_length(&toks, "radius-sm")), 4.0);
        assert_eq!(px(find_length(&toks, "radius-md")), 8.0);
        assert_eq!(px(find_length(&toks, "radius-lg")), 12.0);
        // The pill is NOT a px value: it resolves against the box it paints
        // on; a `Px(999.0)` stops being round on any box taller than 1998px.
        assert_eq!(*find_length(&toks, "radius-pill"), Length::Full);
        // Typography — one token per Typography variant.
        assert_eq!(px(find_length(&toks, "typography-display-size")), 40.0);
        assert_eq!(px(find_length(&toks, "typography-h1-size")), 32.0);
        assert_eq!(px(find_length(&toks, "typography-h2-size")), 24.0);
        assert_eq!(px(find_length(&toks, "typography-h3-size")), 19.0);
        assert_eq!(px(find_length(&toks, "typography-body-xl-size")), 18.0);
        assert_eq!(px(find_length(&toks, "typography-body-lg-size")), 16.0);
        assert_eq!(px(find_length(&toks, "typography-body-size")), 14.0);
        assert_eq!(px(find_length(&toks, "typography-body-sm-size")), 13.0);
        assert_eq!(px(find_length(&toks, "typography-caption-size")), 12.0);
        assert_eq!(px(find_length(&toks, "typography-overline-size")), 11.0);
    }

    #[test]
    fn custom_idea_theme_produces_different_tokens() {
        // Theme A: default-ish spacing/radius/typography.
        let a = IdeaThemeRef::new(make_theme(8.0, 8.0, 14.0));
        // Theme B: doubled values across all three categories.
        let b = IdeaThemeRef::new(make_theme(16.0, 16.0, 28.0));

        let a_toks = a.tokens();
        let b_toks = b.tokens();

        // Spacing.sm changes shows up in `spacing-sm`.
        assert_eq!(px(find_length(&a_toks, "spacing-sm")), 8.0);
        assert_eq!(px(find_length(&b_toks, "spacing-sm")), 16.0);

        // Radius.md changes shows up in `radius-md`.
        assert_eq!(px(find_length(&a_toks, "radius-md")), 8.0);
        assert_eq!(px(find_length(&b_toks, "radius-md")), 16.0);

        // Typography.body_size changes shows up in `typography-body-size`.
        assert_eq!(px(find_length(&a_toks, "typography-body-size")), 14.0);
        assert_eq!(px(find_length(&b_toks, "typography-body-size")), 28.0);
    }

    /// Field report 3.1(b): a fresh idea-ui app must NOT render in the
    /// browser's serif fallback. The default theme's `font_family()`
    /// has to be a non-empty *sans* system stack — empty / serif here is
    /// the exact bug. This guards the default both ways: it's a `System`
    /// stack (not unset) and it ends in `sans-serif`, not a serif family.
    #[test]
    fn default_theme_font_is_non_empty_sans_not_serif() {
        for theme in [light_theme(), dark_theme()] {
            match theme.font_family() {
                FontFamily::System(stack) => {
                    assert!(
                        !stack.trim().is_empty(),
                        "default font stack must be non-empty (empty ⇒ browser serif fallback)"
                    );
                    assert!(
                        stack.contains("sans-serif"),
                        "default font stack must resolve to a sans family, got: {stack}"
                    );
                    assert!(
                        !stack.contains("serif,") && !stack.ends_with("serif")
                            || stack.ends_with("sans-serif"),
                        "default font stack must not fall back to serif, got: {stack}"
                    );
                }
                FontFamily::Typeface(_) => {
                    // A bundled sans typeface would also satisfy the
                    // "not serif" intent; the current default is a
                    // system stack, so flag if that changes silently.
                    panic!("default theme font is a Typeface; update this test if intentional");
                }
                FontFamily::Monospace => panic!("default theme font is the monospace face"),
            }
        }
    }

    /// Field report 3.1(a): a custom theme can carry its own font. The
    /// `font` field flows through `IdeaTheme::font_family()`, including
    /// when the theme is wrapped in the framework's `IdeaThemeRef`
    /// carrier (the type stylesheets actually downcast to).
    #[test]
    fn custom_font_flows_through_theme_and_ref() {
        let mut t = light_theme();
        t.font = FontFamily::System("Courier New, monospace".to_string());
        match t.font_family() {
            FontFamily::System(s) => assert_eq!(s, "Courier New, monospace"),
            _ => panic!("expected System font"),
        }
        // Through the IdeaThemeRef carrier (what install_idea_theme wraps in).
        let r = IdeaThemeRef::new(t);
        match r.font_family() {
            FontFamily::System(s) => assert_eq!(s, "Courier New, monospace"),
            _ => panic!("expected System font through IdeaThemeRef"),
        }
    }

    /// Regression test for the `intent_colors` `Box::leak` audit finding.
    /// Token names produced by `light_theme()` / `dark_theme()` must be
    /// compile-time `&'static str`s — repeated calls hand back the same
    /// pointer, not a freshly leaked allocation each time.
    ///
    /// 42 leaked strings per theme call × N theme constructions adds up
    /// over hot-reload / fixture-driven runs; with `concat!` the names
    /// are deduplicated by the compiler.
    #[test]
    fn intent_token_names_are_compile_time_constants() {
        let a = light_theme();
        let b = light_theme();
        let a_name = a.intents.primary.solid_bg.name().expect("token");
        let b_name = b.intents.primary.solid_bg.name().expect("token");
        assert_eq!(a_name, "intent-primary-solid-bg");
        assert_eq!(
            a_name.as_ptr(),
            b_name.as_ptr(),
            "intent-primary-solid-bg name must be the same compile-time &'static str \
             pointer across calls (Box::leak would produce different pointers)",
        );

        // Dark theme uses the same intent names — must share pointers
        // with light theme.
        let d = dark_theme();
        let d_name = d.intents.primary.solid_bg.name().expect("token");
        assert_eq!(
            a_name.as_ptr(),
            d_name.as_ptr(),
            "light and dark themes must share the compile-time name for \
             intent-primary-solid-bg",
        );
    }

    fn find_color<'a>(toks: &'a [TokenEntry], name: &str) -> &'a runtime_core::Color {
        let entry = toks
            .iter()
            .find(|e| e.name == name)
            .unwrap_or_else(|| panic!("token '{}' not emitted", name));
        match &entry.value {
            TokenValue::Color(c) => c,
            other => panic!("token '{}' is not a Color ({:?})", name, other),
        }
    }

    /// Regression for the silent-no-op footgun: a rebrand override written
    /// with a NON-canonical token name (the `color_token!` first arg is
    /// free-form) must still take effect. `install_idea_theme` keys the
    /// install registry off each field's CANONICAL name, so the override's
    /// VALUE lands under `color-surface` / `intent-primary-solid-bg` — the
    /// keys idea-ui's stylesheets actually resolve — regardless of the
    /// bogus name. The failure mode is the value registered under the bogus
    /// name and the whole theme silently falling back to idea-ui defaults.
    #[test]
    fn noncanonical_override_name_still_takes_effect() {
        let mut t = light_theme();
        // Deliberately WRONG names — what a footgunned author would write.
        t.colors.surface = Tokenized::token("ok-surface", Color("#abcdef".into()));
        t.intents.primary.solid_bg = Tokenized::token("ok-primary-bg", Color("#3f73e3".into()));

        let toks = IdeaThemeRef::new(t).tokens();

        // The value must be reachable under the CANONICAL key idea-ui reads…
        assert_eq!(
            find_color(&toks, "color-surface").0,
            "#abcdef",
            "non-canonical surface override must register under canonical 'color-surface'"
        );
        assert_eq!(
            find_color(&toks, "intent-primary-solid-bg").0,
            "#3f73e3",
            "non-canonical intent override must register under canonical \
             'intent-primary-solid-bg'"
        );
        // …and NOT under the bogus name the author typed (nothing reads it).
        assert!(
            !toks.iter().any(|e| e.name == "ok-surface" || e.name == "ok-primary-bg"),
            "the free-form color_token! name must not appear as a registered key — \
             install keys off the field's canonical name"
        );
    }

    /// Regression: a theme field whose `Tokenized` does NOT carry its
    /// canonical token name must still be READ as a canonical token
    /// reference through `IdeaThemeRef`.
    ///
    /// Two authoring shapes reach this: a bare literal
    /// (`Color("#18181b").into()`) and a `color_token!` with a
    /// free-form name. `ThemeTokens::tokens()` already keys the
    /// install registry off the canonical name for both (see
    /// `noncanonical_override_name_still_takes_effect`) — but that only
    /// fixes the WRITE side. The READ side is what idea-ui's component
    /// sheets emit, and on web a non-canonical/literal reference
    /// compiles to a literal or to `var(--nobody-defines-this, hex)`,
    /// so the node freezes at mount-time colors while `:root` swaps
    /// underneath it. Half-themed dark mode.
    #[test]
    fn theme_ref_canonicalizes_literal_and_noncanonical_color_fields() {
        let mut t = light_theme();
        // (a) bare literal — the shape a hand-rolled `Colors { .. }` produces.
        t.colors.text = Tokenized::Literal(Color("#18181b".into()));
        // (b) free-form `color_token!` name — the documented rebrand shape.
        t.colors.surface = Tokenized::token("ok-surface", Color("#abcdef".into()));
        t.intents.primary.solid_bg = Tokenized::token("ok-primary-bg", Color("#3f73e3".into()));

        let r = IdeaThemeRef::new(t);

        for (label, field, canonical, value) in [
            ("literal text", r.colors().text.clone(), "color-text", "#18181b"),
            ("noncanonical surface", r.colors().surface.clone(), "color-surface", "#abcdef"),
            (
                "noncanonical intent",
                r.intents().primary.solid_bg.clone(),
                "intent-primary-solid-bg",
                "#3f73e3",
            ),
        ] {
            match field {
                Tokenized::Token { name, fallback } => {
                    assert_eq!(
                        name, canonical,
                        "{label}: must be read under the canonical token name — that is the \
                         only name `tokens()` registers the value under, so any other name \
                         resolves to nothing and pins the node to its fallback forever"
                    );
                    assert_eq!(fallback.0, value, "{label}: fallback must keep the author's value");
                }
                Tokenized::Literal(v) => panic!(
                    "{label}: read back as a literal ({}) — a literal color reaches the web \
                     backend as a baked hex, so a theme swap can never repaint it",
                    v.0
                ),
            }
        }
    }

    /// The canonicalizing read path must be a NO-OP for a
    /// correctly-authored theme: same names, same fallbacks. Otherwise
    /// every content-hashed class in the app would churn.
    #[test]
    fn theme_ref_leaves_canonical_fields_byte_identical() {
        let plain = light_theme();
        let r = IdeaThemeRef::new(light_theme());
        for (a, b, label) in [
            (&plain.colors.text, &r.colors().text, "color-text"),
            (&plain.colors.background, &r.colors().background, "color-background"),
            (&plain.colors.overlay, &r.colors().overlay, "color-overlay"),
            (
                &plain.intents.danger.soft_bg,
                &r.intents().danger.soft_bg,
                "intent-danger-soft-bg",
            ),
        ] {
            assert_eq!(a.name(), b.name(), "{label}: token name must be unchanged");
            assert_eq!(a.value().0, b.value().0, "{label}: value must be unchanged");
            // Same compile-time &'static str, not a re-derived copy.
            assert_eq!(
                a.name().unwrap().as_ptr(),
                b.name().unwrap().as_ptr(),
                "{label}: canonicalization must reuse the existing &'static str"
            );
        }
    }

    /// The soft fills' hover / pressed steps install with the theme: the
    /// tone's soft_bg under the theme's overlays, so each differs from the
    /// resting wash and from the other, in both stock themes.
    #[test]
    fn soft_state_tokens_install_a_deeper_wash_per_theme() {
        use crate::theme_runtime::ThemeTokens;
        for stock in [light_theme(), dark_theme()] {
            let soft = stock.intents.primary.soft_bg.value().0.clone();
            let toks = IdeaThemeRef::new(stock).tokens();
            let get = |n: &str| find_color(&toks, n).0.clone();
            let (hover, pressed) = (get("intent-primary-soft-bg-hover"), get("intent-primary-soft-bg-pressed"));
            assert!(hover != soft && pressed != hover, "{soft} / {hover} / {pressed}");
            let _ = get("intent-info-soft-bg-pressed");
        }
        // Light primary: #eef2ff under rgba(127,127,140,0.14).
        assert_eq!(composite_over("rgba(127, 127, 140, 0.14)", "#eef2ff"), "rgba(222, 226, 239, 1)");
    }

    /// WCAG contrast ratio of `fill` laid over the opaque `ground`.
    fn contrast_over(fill: &str, ground: &str) -> (f64, f64) {
        use runtime_core::color::{parse_or, Rgba};
        let lum = |c: &str| {
            let c = parse_or(c, Rgba::TRANSPARENT);
            let lin = |v: u8| {
                let v = f64::from(v) / 255.0;
                if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
            };
            0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
        };
        let (f, g) = (lum(&composite_over(fill, ground)), lum(ground));
        ((f.max(g) + 0.05) / (f.min(g) + 0.05), f - g)
    }

    /// Regression (#82): light neutral's Soft fill was the opaque
    /// surface-alt wash `#f5f5f4`, 1.06:1 on `surface` and LIGHTER than
    /// `background`, so a neutral Soft button all but vanished. Its wash
    /// (and secondary's) must be a visible step darker on both grounds,
    /// and on a surface an app recolours.
    #[test]
    fn regression_light_neutral_soft_fill_is_visible_on_every_ground() {
        let t = light_theme();
        let (surface, background) = (t.colors.surface.value().0.clone(), t.colors.background.value().0.clone());
        for (intent, soft) in [("neutral", &t.intents.neutral.soft_bg), ("secondary", &t.intents.secondary.soft_bg)] {
            let soft = soft.value().0.clone();
            for ground in [surface.as_str(), background.as_str(), "#fdf6ec", "#eef4fb"] {
                let (ratio, delta) = contrast_over(&soft, ground);
                assert!(ratio >= 1.15, "{intent} soft {soft} on {ground}: {ratio:.3}:1");
                assert!(delta < 0.0, "{intent} soft {soft} must darken {ground}");
            }
        }
    }

    /// Regression (LumiTask #3783): light muted text `#737370` measured
    /// 4.21:1 on the page background and 4.36:1 on the hover / active wash
    /// (`surface_alt`), under WCAG AA's 4.5:1 for body text. Muted text
    /// must meet AA on every surface it sits on, in both stock themes: the
    /// three surfaces and the control fill, the wash a hovered, active or
    /// selected row takes, a table's header and body, and the row tones a
    /// table's muted cells can sit in.
    #[test]
    fn regression_3783_muted_text_meets_wcag_aa_on_every_surface() {
        const WCAG_AA_TEXT: f64 = 4.5;
        for (name, t) in [("light", light_theme()), ("dark", dark_theme())] {
            let c = &t.colors;
            let muted = c.text_muted.value().0.clone();
            let grounds = [
                ("background", &c.background),
                ("surface", &c.surface),
                ("surface_alt (hover / active wash)", &c.surface_alt),
                ("control", &c.control),
                ("table_header", &c.table_header),
                ("table_surface", &c.table_surface),
                ("table_row_highlight", &c.table_row_highlight),
                ("table_row_highlight_hover", &c.table_row_highlight_hover),
                ("table_row_warning", &c.table_row_warning),
                ("table_row_warning_hover", &c.table_row_warning_hover),
                ("table_row_danger", &c.table_row_danger),
                ("table_row_danger_hover", &c.table_row_danger_hover),
            ];
            for (ground, color) in grounds {
                let (ratio, _) = contrast_over(&muted, &color.value().0);
                assert!(ratio >= WCAG_AA_TEXT, "{name}: muted {muted} is {ratio:.2}:1 on {ground}");
            }
        }
    }

    /// A theme that recolours `surface` and never sets `table_surface`
    /// keeps framed tables on its own surface; one that sets it gets it.
    #[test]
    fn table_surface_follows_surface_until_a_theme_sets_its_own() {
        use crate::theme_runtime::ThemeTokens;
        let installed = |t: IdeaThemeDefaults| {
            IdeaThemeRef::new(t)
                .tokens()
                .into_iter()
                .find(|e| e.name == "color-table-surface")
                .map(|e| match e.value {
                    runtime_core::TokenValue::Color(c) => c.0,
                    other => panic!("not a color: {other:?}"),
                })
        };
        for stock in [light_theme(), dark_theme()] {
            let surface = stock.colors.surface.value().0.clone();
            assert_eq!(installed(stock).as_deref(), Some(surface.as_str()), "stock: the surface value");
        }
        // A brand that recolours its surface moves its tables with it.
        let mut brand = light_theme();
        brand.colors.surface = Tokenized::Literal(Color("#eeeeee".into()));
        assert_eq!(installed(brand.clone()).as_deref(), Some("#eeeeee"));
        // A value of its own is its own.
        brand.colors.table_surface = Tokenized::Literal(Color("#ffffff".into()));
        assert_eq!(installed(brand).as_deref(), Some("#ffffff"));
    }

    /// Drift guard for the canonicalizing read path: EVERY color field a
    /// theme exposes must come back as a canonical token, and the set of
    /// names the read path produces must be exactly the set of color
    /// names the install path registers. A field left out of
    /// `canonicalize_colors` / `canonicalize_intent` reads back as
    /// whatever the author wrote — the half-themed bug this all exists to
    /// prevent — and a name that disagrees with `tokens()` points at a
    /// variable nothing defines.
    #[test]
    fn canonical_read_path_covers_every_color_field() {
        // A theme whose every color field is a bare literal: nothing here
        // carries a token name, so any field the read path forgets shows
        // up as a `Literal` below.
        let lit = || Tokenized::Literal(Color("#123456".into()));
        let intent = || IntentColors {
            solid_bg: lit(), solid_text: lit(), soft_bg: lit(),
            soft_text: lit(), fg: lit(), border: lit(),
        };
        let mut t = light_theme();
        t.colors = Colors {
            background: lit(), surface: lit(), surface_alt: lit(), control: lit(),
            text: lit(), text_muted: lit(), text_inverse: lit(),
            border: lit(), border_hover: lit(), border_strong: lit(),
            focus_ring: lit(), overlay: lit(),
            table_header: lit(),
            table_surface: lit(),
            table_row_highlight: lit(),
            table_row_highlight_hover: lit(),
            table_row_warning: lit(),
            table_row_warning_hover: lit(),
            table_row_danger: lit(),
            table_row_danger_hover: lit(),
        };
        t.intents = Intents {
            primary: intent(), secondary: intent(), neutral: intent(),
            success: intent(), danger: intent(), warning: intent(), info: intent(),
        };
        t.palette = Palette {
            red: intent(), orange: intent(), amber: intent(), yellow: intent(),
            lime: intent(), green: intent(), teal: intent(), cyan: intent(),
            blue: intent(), indigo: intent(), violet: intent(), pink: intent(),
        };
        t.effects = Effects {
            shadow: lit(),
            glow_primary: lit(), glow_secondary: lit(), glow_neutral: lit(),
            glow_success: lit(), glow_danger: lit(), glow_warning: lit(), glow_info: lit(),
            gradient_start: lit(), gradient_mid: lit(), gradient_end: lit(), gradient_text: lit(),
        };

        let r = IdeaThemeRef::new(t);
        let c = r.colors();
        let i = r.intents();
        let p = r.palette();
        let e = r.effects();

        let mut read_names: Vec<&str> = Vec::new();
        for (label, field) in [
            ("background", &c.background), ("surface", &c.surface),
            ("surface_alt", &c.surface_alt), ("control", &c.control), ("text", &c.text),
            ("text_muted", &c.text_muted), ("text_inverse", &c.text_inverse),
            ("border", &c.border), ("border_hover", &c.border_hover),
            ("border_strong", &c.border_strong), ("focus_ring", &c.focus_ring),
            ("overlay", &c.overlay), ("table_header", &c.table_header),
            ("table_surface", &c.table_surface),
            ("table_row_highlight", &c.table_row_highlight),
            ("table_row_highlight_hover", &c.table_row_highlight_hover),
            ("table_row_warning", &c.table_row_warning),
            ("table_row_warning_hover", &c.table_row_warning_hover),
            ("table_row_danger", &c.table_row_danger),
            ("table_row_danger_hover", &c.table_row_danger_hover),
        ] {
            let name = field.name().unwrap_or_else(|| {
                panic!("Colors::{label} read back as a literal — add it to canonicalize_colors")
            });
            assert!(is_canonical_token(name), "Colors::{label} → non-canonical '{name}'");
            read_names.push(name);
        }
        for (intent_name, block) in [
            ("primary", &i.primary), ("secondary", &i.secondary),
            ("neutral", &i.neutral), ("success", &i.success),
            ("danger", &i.danger), ("warning", &i.warning), ("info", &i.info),
            ("palette.red", &p.red), ("palette.orange", &p.orange),
            ("palette.amber", &p.amber), ("palette.yellow", &p.yellow),
            ("palette.lime", &p.lime), ("palette.green", &p.green),
            ("palette.teal", &p.teal), ("palette.cyan", &p.cyan),
            ("palette.blue", &p.blue), ("palette.indigo", &p.indigo),
            ("palette.violet", &p.violet), ("palette.pink", &p.pink),
        ] {
            for (slot, field) in [
                ("solid_bg", &block.solid_bg), ("solid_text", &block.solid_text),
                ("soft_bg", &block.soft_bg), ("soft_text", &block.soft_text),
                ("fg", &block.fg), ("border", &block.border),
            ] {
                let name = field.name().unwrap_or_else(|| {
                    panic!(
                        "Intents::{intent_name}.{slot} read back as a literal — add it to \
                         canonicalize_intent"
                    )
                });
                assert!(
                    is_canonical_token(name),
                    "Intents::{intent_name}.{slot} → non-canonical '{name}'"
                );
                read_names.push(name);
            }
        }
        for (label, field) in [
            ("shadow", &e.shadow),
            ("glow_primary", &e.glow_primary), ("glow_secondary", &e.glow_secondary),
            ("glow_neutral", &e.glow_neutral), ("glow_success", &e.glow_success),
            ("glow_danger", &e.glow_danger), ("glow_warning", &e.glow_warning),
            ("glow_info", &e.glow_info),
            ("gradient_start", &e.gradient_start), ("gradient_mid", &e.gradient_mid),
            ("gradient_end", &e.gradient_end), ("gradient_text", &e.gradient_text),
        ] {
            let name = field.name().unwrap_or_else(|| {
                panic!("Effects::{label} read back as a literal — add it to canonicalize_effects")
            });
            assert!(is_canonical_token(name), "Effects::{label} → non-canonical '{name}'");
            read_names.push(name);
        }
        // The soft fills' hover / pressed steps: no field holds them; a
        // sheet reads them through `Tone::soft_bg_state`.
        read_names.extend(CANONICAL_SOFT_STATE_TOKENS);
        // The intents under the palette group's names: no field holds
        // them; a template over the `palette` group reads them by name.
        read_names.extend(CANONICAL_TONE_ALIAS_TOKENS);
        read_names.sort_unstable();

        // The install path's color keys, for comparison.
        let mut write_names: Vec<&str> = IdeaThemeRef::new(light_theme())
            .tokens()
            .into_iter()
            .filter(|e| matches!(e.value, TokenValue::Color(_)))
            .map(|e| e.name)
            .collect();
        write_names.sort_unstable();

        assert_eq!(
            read_names, write_names,
            "the names component sheets READ must be exactly the color names \
             `ThemeTokens::tokens()` WRITES — any difference is a var() nothing defines"
        );
    }

    /// `is_canonical_token` is the pure decision fn behind the footgun:
    /// it classifies which names idea-ui will actually resolve. The
    /// canonical names a theme emits must all pass; the free-form names an
    /// author might pass to `color_token!` must fail.
    #[test]
    fn is_canonical_token_classifies_emitted_names() {
        // Every name the default theme emits is canonical by construction.
        for entry in IdeaThemeRef::new(light_theme()).tokens() {
            assert!(
                is_canonical_token(entry.name),
                "emitted token '{}' must be classified canonical",
                entry.name
            );
        }
        // Spot-check representative canonical names across categories.
        for name in [
            "color-surface",
            "color-focus-ring",
            "intent-primary-solid-bg",
            "intent-info-border",
            "palette-blue-solid-bg",
            "palette-pink-border",
            "palette-primary-solid-bg",
            "palette-info-border",
            "spacing-md",
            "radius-pill",
            "typography-body-size",
        ] {
            assert!(is_canonical_token(name), "'{name}' should be canonical");
        }
        // Free-form / typo'd names must be rejected.
        for name in [
            "ok-surface",
            "ok-primary-bg",
            "surface",
            "color-surfce",
            "intent-primary-solidbg",
            "intent-bogus-fg",
            "intent-primary-glow",
            "palette-magenta-fg",
            "palette-blue-glow",
            "palette-primary-glow",
        ] {
            assert!(!is_canonical_token(name), "'{name}' should NOT be canonical");
        }
    }

    // ---- Canonical token names + the string-driven reference path --------

    /// The compile-time color/length predicates must partition exactly the
    /// tokens the theme actually emits — a color token passes the color
    /// predicate and fails the length one, and vice versa. This is what the
    /// tooling relies on when all it has is a string, and it locks the
    /// flattened `CANONICAL_INTENT_TOKENS` / `CANONICAL_LENGTH_TOKENS`
    /// arrays to the real emit set so they can't drift apart. (`tokens.rs`
    /// pins the same arrays to the typed accessors from the other side.)
    #[test]
    fn canonical_color_length_predicates_partition_emitted_tokens() {
        for entry in IdeaThemeRef::new(light_theme()).tokens() {
            match entry.value {
                TokenValue::Color(_) => {
                    assert!(
                        is_canonical_color_token(entry.name),
                        "emitted color token '{}' must pass is_canonical_color_token",
                        entry.name
                    );
                    assert!(
                        !is_canonical_length_token(entry.name),
                        "color token '{}' must not pass is_canonical_length_token",
                        entry.name
                    );
                }
                TokenValue::Length(_) => {
                    assert!(
                        is_canonical_length_token(entry.name),
                        "emitted length token '{}' must pass is_canonical_length_token",
                        entry.name
                    );
                    assert!(
                        !is_canonical_color_token(entry.name),
                        "length token '{}' must not pass is_canonical_color_token",
                        entry.name
                    );
                }
                _ => {}
            }
        }
        // Typos rejected; cross-category names rejected by the wrong predicate.
        assert!(!is_canonical_color_token("color-surfaze"));
        assert!(!is_canonical_length_token("spacing-mdd"));
        assert!(!is_canonical_color_token("spacing-md"), "length name must not pass color check");
        assert!(!is_canonical_length_token("color-surface"), "color name must not pass length check");
    }

    /// The heart of the field report: a by-name reference carries idea-theme's
    /// *own* canonical value as its fallback — the author restates no hex, so
    /// there's no second copy of the palette to drift. Guards both color and
    /// length references against the emitted base values.
    #[test]
    fn canonical_reference_fallback_tracks_base_palette() {
        let base = IdeaThemeRef::new(light_theme()).tokens();

        let surface = theme_color("color-surface");
        assert_eq!(surface.name(), Some("color-surface"));
        assert_eq!(
            surface.value().0,
            find_color(&base, "color-surface").0,
            "fallback must equal the canonical base color, not a restated literal"
        );

        let gap = theme_length("spacing-md");
        assert_eq!(gap.name(), Some("spacing-md"));
        assert_eq!(gap.value(), find_length(&base, "spacing-md"));

        // The typed path produces exactly the same reference — same name,
        // same base-palette fallback — so an author can move between the two
        // without a behavior change.
        let t = crate::tokens();
        let intent = t.intent.primary.soft_bg();
        assert_eq!(intent.name(), Some("intent-primary-soft-bg"));
        assert_eq!(intent.value().0, find_color(&base, "intent-primary-soft-bg").0);
        assert_eq!(t.radius.md().value(), find_length(&base, "radius-md"));
    }

    /// The reskin guarantee: after a custom theme installs, resolving a
    /// by-name reference yields the *installed* value — the registry wins and
    /// the base-palette fallback is never shown. This is why "reskin the theme
    /// only" works with zero hardcoded palette values in the stylesheet.
    #[test]
    fn installed_custom_theme_wins_over_reference_fallback() {
        crate::testing::with_test_world(|| {
            // Author writes this in a stylesheet — no hex, just the token name.
            let surface_ref = theme_color("color-surface");
            assert_ne!(
                surface_ref.value().0, "#FBF9F4",
                "precondition: the reskin color is not the base fallback"
            );

            // App installs a reskin overriding color-surface.
            let mut reskin = light_theme();
            reskin.colors.surface = Tokenized::token("color-surface", Color("#FBF9F4".into()));
            install_idea_theme(reskin);

            // The same by-name reference now resolves to the reskin value.
            // (This pins the glue's shared-token-registry seed:
            // `Tokenized::resolve` must see per-world installs.)
            assert_eq!(
                surface_ref.resolve().0,
                "#FBF9F4",
                "installed theme's registry value must win over the reference fallback"
            );
        });
    }

    /// An unknown name is a runtime-checked no-panic on the function path:
    /// transparent fallback + still keyed by the name (so it resolves if some
    /// custom token by that name was installed). The typed path
    /// ([`crate::tokens`]) makes the same name unrepresentable.
    #[test]
    fn unknown_reference_name_falls_back_transparent() {
        assert!(canonical_color("not-a-token").is_none());
        assert!(canonical_length("also-not-a-token").is_none());

        let t = theme_color("not-a-token");
        assert_eq!(t.name(), Some("not-a-token"));
        assert_eq!(t.value().0, "transparent");
    }
}
