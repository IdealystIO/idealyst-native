//! Format 3: declarative components and screens, primitives first
//! (docs/specs/3868-design-primitives.md §5).
//!
//! - [`Definition`]: one `*.component.json` (or screen) — typed props,
//!   sheets in the framework's own style vocabulary, and a body of
//!   primitives, components, slots, `if`, `match` and `for` nodes.
//! - [`Expr`] and [`Action`]: the closed pass-1 expression and action
//!   forms; pass 2's forms parse and are refused by the check by name.
//! - [`check()`]: the definition against the framework manifest
//!   (`design-manifest`) and the project ([`Scope`]).
//! - [`ops`]: edit operations, all-or-nothing.
//! - [`shared`]: the choice and record types definitions pass to each
//!   other, which generated Rust declares once.
//! - [`theme`]: the token set and themes (§4): modes, `extends`, tone
//!   groups and `derive`. [`theme::resolve`] checks a theme and gives the
//!   [`ResolvedTheme`] the definition check reads tokens from. A theme
//!   written in Rust (§9.7) takes the same form, read by design-source and
//!   named by its path (`app::acme`).
//! - [`library`]: the tokens a library's own definitions read, and the
//!   values they draw with where the design's theme has none.
//! - [`app`]: the format-3 app file: routes, navigator, the token set and
//!   the themes the app names, its check and edit ops.
//! - [`derive`]: the closed formula language (`mix`, `alpha`, `lighten`,
//!   `darken`, `over`), computed by `runtime_shared::srgb8` as an app's own
//!   `derived!` colours are.

pub mod app;
pub mod check;
pub mod def;
pub mod derive;
pub mod expr;
pub mod library;
pub mod omap;
pub mod ops;
pub mod shared;
pub mod theme;
pub mod theme_only;
pub mod value;

pub use app::{apply_app, is_rust_theme, App, AppFiles, AppOp, Route};
pub use check::{check, could_mean, used_actions, Scope, ToneGroup, NEEDS_SIGNALS};
pub use def::{
    Arm, Axis, Compound, DefKind, Definition, Literal, Node, NodeKind, PropDecl, PropType, Restyle, Rules, Sheet,
    StyleBinding, FORMAT_3,
};
pub use expr::{Action, Expr, TemplatePart};
pub use library::{check_rust, settle_tokens, Lacking, LibraryTokens, LibraryTones, TokenUses};
pub use omap::OrderedMap;
pub use shared::{shared_types, SharedTypes};
pub use ops::{apply, Op, Place};
pub use derive::{Formula, Percent, Srgb8};
pub use theme::{
    apply_theme, apply_token_set, resolve, DefaultMode, Library, Mode, ResolvedMode, ResolvedTheme, Theme, ThemeLibrary,
    ThemeOp, ToneGroupDecl, TokenSet, TokenSetOp,
};

#[cfg(test)]
mod tests;
