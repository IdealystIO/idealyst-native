//! `idea-theme` — theming abstraction + extensibility for the idealyst
//! design system.
//!
//! This crate is the *abstraction layer*: theme trait surface, modifier
//! traits, declarative macros, and reference defaults (light/dark). It
//! has no knowledge of any particular component — `idea-ui` (and any
//! other component library built on this design system) depends on
//! this crate for theming primitives.
//!
//! # What's here
//!
//! - **Theme trait + data shapes** — [`theme::IdeaTheme`], [`theme::Colors`],
//!   [`theme::Intents`], [`theme::IntentColors`], [`theme::Palette`] (the
//!   twelve general-purpose hues), [`theme::Spacing`],
//!   [`theme::Radius`], [`theme::Typography`]. The data shapes define
//!   *what* a theme provides; the trait is the contract stylesheets
//!   resolve through. The trait also carries a default body
//!   [`theme::IdeaTheme::font_family`] — a system-sans stack
//!   ([`theme::DEFAULT_FONT_STACK`]) out of the box so web text isn't
//!   serif; override it (the `font` field on [`theme::IdeaThemeDefaults`])
//!   to ship a brand [`runtime_core::Typeface`].
//! - **Reference themes** — [`theme::light_theme`] and [`theme::dark_theme`]
//!   provide opinionated defaults. Apps install one via
//!   [`theme::install_idea_theme`] (or compose them into a custom
//!   theme via the [`theme!`] macro).
//! - **Tones and recipes** — [`extensible::Tone`] (a semantic palette;
//!   the tone registry every tone-aware component renders from) and
//!   [`extensible::Variant`] (a tone-aware surface recipe, rendered into a
//!   component slot's `variant` arms by [`extensible::tone_variant_arms`]).
//! - **Token vocabulary** — [`theme::IdeaThemeDefaults`] is a
//!   `#[derive(Tokens)]` token set, and [`tokens::IdeaTokens`] is its
//!   generated accessor tree. A `stylesheet!` names a token through the
//!   binding in its block header (`base(t) { padding: t.spacing.md() }`);
//!   code outside one uses [`tokens()`]. Either way the name is a path the
//!   compiler checks and the fallback comes from [`theme::light_theme`], so
//!   a stylesheet tracks the installed theme without restating any hex and
//!   a name nothing installs won't compile. As a token set it owns its
//!   names: another set installing a `color-…` / `spacing-…` (…) token
//!   panics instead of silently repainting idea-ui. An app theme builds on
//!   it with `#[tokens(flatten)] idea: IdeaThemeDefaults` (see
//!   `docs/styling.md`).
//! - **Macros** — [`tone!`], [`app_theme!`], [`color_token!`] make
//!   defining custom tones and app themes a one-block declaration each.
//! - **Theme runtime** — [`install_idea_theme`] / [`set_idea_theme`]
//!   (through the derived set) and the untyped [`install_theme`],
//!   [`set_theme`], [`install_themes`], plus [`ThemeTokens`] /
//!   [`TokenEntry`] / [`TokenValue`] for theme installation and live swap.
//! - **Design data** — [`design_data`] writes idea's token set, theme and
//!   tone groups as format-3 design files (`design/` in this crate), so a
//!   design project can use idea-ui's look as data.

pub mod extensible;

#[doc(hidden)]
pub use runtime_vocabulary as __vocab;
#[doc(hidden)]
pub use runtime_core as __core;

/// Let a remote bundle name the tone `$marker` by its key: registers the
/// app's own `$ref` built from it. Emitted next to every tone marker's
/// declaration — the built-ins here, and `tone!` in apps. A no-op unless
/// the app hosts remote components.
#[doc(hidden)]
#[macro_export]
macro_rules! __remote_marker {
    ($ref:ty, $marker:expr) => {
        $crate::__core::__remote_key_table!($crate::__vocab::__remote_key; $ref, |v| v.0.key(), <$ref>::from($marker));
    };
}
pub mod intent;
mod theme_runtime;

/// In-place signal read-modify-write.
///
/// The kernel's inherent [`Signal::update`] takes `FnOnce(&T) -> T` —
/// it reads the current (staged-aware) value and stages the returned
/// one. `modify` is the `&mut`-closure spelling on top of it, so
/// `sig.modify(|v| v.push(x))` reads naturally for collection-valued
/// signals. Kept in one place so every idea-* crate (and app code built
/// on them) shares a single definition.
///
/// [`Signal::update`]: runtime_core::Signal::update
pub mod compat {
    /// In-place read-modify-write: `sig.modify(|v| v.push(x))`.
    pub trait SignalModify<T> {
        fn modify(&self, f: impl FnOnce(&mut T));
    }

    impl<T: PartialEq + Clone + 'static> SignalModify<T> for runtime_core::Signal<T> {
        fn modify(&self, f: impl FnOnce(&mut T)) {
            // The kernel's `update` reads the CURRENT (staged-aware)
            // value and stages the returned one — the correct
            // read-modify-write primitive under staged commits (a bare
            // `set(get()+…)` would lose earlier same-turn writes).
            self.update(|v| {
                let mut next = v.clone();
                f(&mut next);
                next
            });
        }
    }
}

/// Test-support shared by this crate's unit tests and idea-ui's.
/// Hidden: not part of the theming surface.
#[doc(hidden)]
pub mod testing {
    /// Run a test body inside a reactive context.
    ///
    /// Signals and effects are world-backed, so they need an ambient
    /// world: `f` runs inside a fresh `World` (entered, flushed, and
    /// dropped afterwards).
    pub fn with_test_world<R>(f: impl FnOnce() -> R) -> R {
        runtime_core::__with_fresh_world(f)
    }

    /// Commit staged signal writes mid-test — flushes the innermost
    /// [`with_test_world`] world so a `set` is observable by a following
    /// `get` (writes stage until the world flushes).
    pub fn commit() {
        runtime_core::__flush_test_world();
    }
}

/// Compile-checked usage recipes (docs / MCP catalog). Present only under
/// the `catalog` feature — see [`recipes`].
#[cfg(feature = "catalog")]
pub mod recipes;

pub mod theme;

// idea's theme as format-3 design data (`design/`).
pub mod design_data;

// The token vocabulary — how a `stylesheet!` names a theme token
// (`t.spacing.md()`) instead of spelling a string literal nothing checks.
pub mod tokens;

pub use tokens::{
    token_descriptors, tokens, ColorTokens, DangerTokens, EffectTokens, IdeaTokens, InfoTokens,
    IntentTokens, NeutralTokens, PaletteTokens, PrimaryTokens, RadiusTokens, SecondaryTokens, SpacingTokens,
    SuccessTokens, TokenDescriptor, TokenKind, TypographyTokens, WarningTokens,
};

// Generic theme-as-struct runtime. Re-exported at the crate root so
// callers can reach `install_theme`, `set_theme`, `ThemeTokens`, and
// the token-entry primitives without an extra `theme_runtime::` path.
pub use theme_runtime::{
    active_font_family, active_theme, active_theme_untracked, install_theme, install_themes,
    set_theme, theme_installed, ThemeTokens, TokenEntry, TokenValue, Tokenized,
};

// The opinionated theme + extensibility surface re-exported at root
// for convenience. Authors writing extension code reach these names
// most often — keeping them flat avoids `idea_theme::theme::IdeaTheme`
// pile-ups in user code.
pub use theme::{
    canonical_color, canonical_length, dark_theme, idea_color, idea_header, install_idea_theme,
    is_canonical_color_token, is_canonical_length_token, is_canonical_token, light_theme,
    set_idea_theme, theme_color, theme_length, Colors, Effects, IdeaTheme, IdeaThemeDefaults,
    IdeaThemeRef, IntentColors, Intents, Palette, Radius, Spacing, Typography,
    CANONICAL_EFFECT_TOKENS, CANONICAL_INTENT_TOKENS, CANONICAL_SOFT_STATE_TOKENS, CANONICAL_TONE_ALIAS_TOKENS, CANONICAL_LENGTH_TOKENS, CANONICAL_NEUTRAL_TOKENS, CANONICAL_PALETTE_TOKENS,
    DEFAULT_FONT_STACK, INTENT_NAMES, INTENT_SLOTS, PALETTE_NAMES,
};

// The legacy `Intent` trait + 7 built-in marker types. No idea-ui
// component takes an `Intent`; components use `tone`/`variant`.
pub use intent::{
    Danger, Info, Intent, IntoRcIntent, Neutral, Primary, Secondary, Success, Warning,
};
