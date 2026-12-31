//! Author-defined token sets: the machinery behind `#[derive(Tokens)]`.
//!
//! A **token** is a stable name with a type (`surface`, a `Color`). A
//! **theme** is one assignment of values to every token. Switching themes
//! writes new values under the same names, and everything that references
//! a token re-resolves. An app declares both with an ordinary struct:
//!
//! ```ignore
//! use runtime_core::{stylesheet, Color, Length, Tokens};
//!
//! #[derive(Tokens, Clone)]
//! pub struct Swatch { pub solid_bg: Color, pub soft_bg: Color }
//!
//! #[derive(Tokens, Clone)]
//! #[tokens(default = light)]
//! pub struct AppTheme {
//!     #[tokens(app_background)]
//!     pub background: Color,
//!     pub surface: Color,
//!     pub accent: Swatch,   // a nested token set is a namespace
//!     pub gap: Length,
//! }
//!
//! fn light() -> AppTheme { /* every value, once */ }
//! fn dark() -> AppTheme { light().with(|t| t.surface = "#111827".into()) }
//!
//! stylesheet! {
//!     pub Card<AppTheme> {
//!         base(t) { background: t.surface(), border_color: t.accent.soft_bg(), gap: t.gap() }
//!     }
//! }
//!
//! AppTheme::follow_system(light(), dark()); // inside `app()`
//! ```
//!
//! # Names
//!
//! A leaf's token name is its field path in kebab case: `surface` →
//! `surface`, `accent.soft_bg` → `accent-soft-bg` (and, with
//! `#[tokens(prefix = "app")]` on the theme, `app-accent-soft-bg`). The
//! names are `&'static str`s computed at compile time: the derive emits
//! each struct's field tree as a `const` [`TokenNode`] slice, and the
//! THEME (the root) flattens the whole tree into one name table by const
//! evaluation ([`__table`] / [`__split`]). The root is the only place the
//! full path of a leaf is known — a shape like `Swatch` may sit under
//! `accent` and `danger` at once — so the accessors of a nested shape are
//! generic over the root `R` and index `R::NAMES` at an offset fixed when
//! the root builds its accessor tree. Two paths that kebab to the same
//! name (`a_b` and `a.b`) fail that const evaluation, so a theme cannot
//! alias two tokens.
//!
//! # Fallbacks — the `default` theme supplies them
//!
//! Every `Tokenized::Token` carries a fallback. It is observed in exactly
//! three places, all *before or outside* an installed theme:
//!
//! 1. `Tokenized::resolve` before any theme is installed (it reads the
//!    registry, and an installed value always wins);
//! 2. the second argument of the web backend's `var(--name, fallback)`,
//!    which a `:root` definition shadows once tokens install — and the
//!    build-time (premint) CSS, which bakes the same `var()` with no theme
//!    in sight;
//! 3. the MCP catalog's displayed default, extracted from a binary that
//!    never runs the app.
//!
//! Case 3 rules out "take the fallback from whatever theme is installed"
//! (nothing is installed there), and case 2's premint bakes CSS whose
//! fallback must not depend on boot order. So a theme root names a
//! function returning its default instance — `#[tokens(default = light)]`
//! — and every fallback is read from that instance, cached once per
//! thread ([`__fallback`]). Values are written once, in the theme
//! functions; nothing restates them. This is the contract idea-theme's
//! vocabulary already lives by (its accessors read a thread-local
//! `light_theme()`). A struct without `default` is a **shape**: it can be
//! nested in a theme but cannot be installed or named as a stylesheet
//! vocabulary on its own — the compiler says so via [`TokenTheme`].
//!
//! # Composing sets
//!
//! - `#[tokens(flatten)]` on a field embeds another set: its tokens keep
//!   their own names and accessor paths (an app theme that flattens
//!   idea's reaches `t.color.surface()` through `Deref`), and the
//!   embedding set adds its own. A name or accessor the two share is a
//!   compile error (`__assert_unique` / `__assert_no_shadow`).
//! - `#[tokens(rename = "color")]` names a field's accessor AND its token
//!   segment (idea stores `colors`, names `color-…`).
//! - `#[tokens(as = Length)]` (on a field or a whole struct) installs a
//!   leaf as another registry kind, converted with `From` (idea stores
//!   spacing as `f32`).
//! - `#[tokens(computed(pill: Length = Radius::pill))]` declares a token
//!   with no stored field, valued by `fn(&Self)`.
//!
//! # Tone groups
//!
//! `#[tokens(tones)] intent: ToneGroup<Intent>` declares a group whose
//! tokens (the shape `Intent`'s) every tone defines, over an OPEN set of
//! tone keys: a theme may add a tone its default lacks. Each member
//! installs `<prefix-><group>-<key>-<token>` (`intent-brand-solid-bg`),
//! and a sheet reads one with `t.intent(tone).solid_bg()`, where `tone` is
//! any [`ToneKey`] (a `&str`, or idea-theme's `ToneRef`).
//!
//! The keys are only known at run time, so tone tokens sit outside the
//! const name table: the derive counts groups (`TONE_GROUPS`) the way it
//! counts leaves, every accessor carries a [`TokenBase`] (leaf index plus
//! group count), and `t.intent(key)` builds that member's names once per
//! (theme, group, key) through a process-wide interner — so a theme switch
//! or re-install allocates no new names. A tone leaf's fallback is the
//! default theme's member for the key, else the group's FIRST member (an
//! app tone the default theme lacks); a debug build warns once per group
//! and key when the key is in neither the default theme nor the installed
//! tokens, so a misspelled key doesn't silently paint the first tone. The
//! one-owner claim below covers the static names only.
//!
//! A namespace can be a group as well: `#[tokens(tones)]` on a struct whose
//! fields all have one type (`Intents { primary: IntentColors, … }`) makes
//! those fields the group's members for the design tools. Its accessors stay
//! a namespace's (`t.intent.primary.solid_bg()`). `computed(soft_bg_hover:
//! Color = "…")` there gives every member a token more, with no accessor, and
//! `also = "intent"` gives the group the members of another, each token that
//! group's own value.
//!
//! # Derived colours
//!
//! A [`Derived<Color>`](Derived) field holds a colour, or a `derived!`
//! formula over other tokens (`derived!(mix(color.border, black, 10%))`).
//! `computed(name: Color = "…")` takes the same formulas. They are computed
//! in [`Tokens::token_entries`], when every value the theme sets is known, so
//! an override moves what is derived from it (see [`derived`]).
//!
//! # Ownership
//!
//! Every token name belongs to ONE set per world. `install` / `set` claim
//! the theme's names; a set claiming a name owned by an unrelated set
//! panics, in every build, naming both sets and the token
//! (`ThemeCtx::claim_token_names`). Sets related by `flatten` may share:
//! the embedding set installs its base's names by design. Untyped
//! `install_tokens` / `update_tokens` writes claim nothing.
//!
//! # Reading the theme struct
//!
//! [`Tokens::current`] returns the active theme (`Rc<Self>`) for code
//! outside a stylesheet; it is a reactive read (an effect re-runs on a
//! swap). Stylesheets keep naming tokens, which re-tint without re-running.
//!
//! # Install / swap
//!
//! The [`Tokens`] methods (`install`, `set`, `follow_system`,
//! `install_reactive`) flatten a theme into `TokenEntry`s and hand them to
//! the same `install_tokens` / `update_tokens` / `install_theme_palettes`
//! every theme goes through, so resolution, premint, the web `var()`
//! cascade and the native cohort re-apply are untouched. They must run
//! inside the mounted world (inside `app()`), like every theme install;
//! `set` is also safe from an event handler.

mod derived;

use std::any::TypeId;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use runtime_shared::{Color, ColorScheme, Length, ThemePalette, TokenEntry, TokenValue, Tokenized};

use derived::Pending;
pub use derived::{Derived, Formula, Percent, Srgb8, ToneSet, __unsettled};
#[doc(hidden)]
pub use derived::__join;

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Color {}
    impl Sealed for super::Length {}
    impl Sealed for f32 {}
}

/// One of the three value kinds the token registry stores — [`Color`],
/// [`Length`] and `f32` (a `TokenValue::Number`) — and therefore one of
/// the three `Tokenized<T>` a style property accepts. Sealed: a new kind
/// would need a registry variant and a backend lowering, not just an impl.
pub trait TokenPrimitive: Clone + 'static + sealed::Sealed {
    /// The catalog's name for the kind: `"Color"`, `"Length"`, `"Number"`.
    const KIND: &'static str;
    /// Wrap as the registry's value.
    fn into_token_value(self) -> TokenValue;
    /// Unwrap from the registry's value; `None` for another kind.
    fn from_token_value(value: &TokenValue) -> Option<Self>;
}

impl TokenPrimitive for Color {
    const KIND: &'static str = "Color";
    fn into_token_value(self) -> TokenValue {
        TokenValue::Color(self)
    }
    fn from_token_value(value: &TokenValue) -> Option<Self> {
        match value {
            TokenValue::Color(c) => Some(c.clone()),
            _ => None,
        }
    }
}

impl TokenPrimitive for Length {
    const KIND: &'static str = "Length";
    fn into_token_value(self) -> TokenValue {
        TokenValue::Length(self)
    }
    fn from_token_value(value: &TokenValue) -> Option<Self> {
        match value {
            TokenValue::Length(l) => Some(*l),
            _ => None,
        }
    }
}

impl TokenPrimitive for f32 {
    const KIND: &'static str = "Number";
    fn into_token_value(self) -> TokenValue {
        TokenValue::Number(self)
    }
    fn from_token_value(value: &TokenValue) -> Option<Self> {
        match value {
            TokenValue::Number(n) => Some(*n),
            _ => None,
        }
    }
}

/// A field type that IS one token. Implemented for [`Color`], [`Length`]
/// and `f32`; implement it for your own newtype to give a token a
/// domain type while it installs as one of the registry's kinds:
///
/// ```ignore
/// #[derive(Clone)]
/// pub struct Brand(pub Color);
/// impl TokenLeaf for Brand {
///     type Value = Color;
///     fn token_value(&self) -> Color { self.0.clone() }
/// }
/// ```
///
/// The accessor for such a field returns `Tokenized<Self::Value>`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a token value",
    label = "not a `TokenLeaf`",
    note = "a leaf token is a `Color`, a `Length`, an `f32`, or a type implementing `TokenLeaf`; a nested namespace is another `#[derive(Tokens)]` struct; a field that is not a token takes `#[tokens(skip)]`"
)]
pub trait TokenLeaf {
    /// The registry kind this leaf installs as.
    type Value: TokenPrimitive;
    /// This leaf's value.
    fn token_value(&self) -> Self::Value;
    /// The formula this leaf's value comes from, for a [`Derived`] field
    /// that holds one.
    #[doc(hidden)]
    fn formula(&self) -> Option<&'static Formula> {
        None
    }
}

impl TokenLeaf for Color {
    type Value = Color;
    fn token_value(&self) -> Color {
        self.clone()
    }
}

impl TokenLeaf for Length {
    type Value = Length;
    fn token_value(&self) -> Length {
        *self
    }
}

impl TokenLeaf for f32 {
    type Value = f32;
    fn token_value(&self) -> f32 {
        *self
    }
}

/// A `Tokenized<T>` field is a leaf whose value is the one it carries — a
/// literal's value, a token reference's fallback. The reference's NAME is
/// ignored: the token installs under the field's own derived name, so a
/// theme field written as `Tokenized::token("anything", v)` still lands
/// where every stylesheet reads it. (idea-theme's fields are typed this
/// way so a theme can be assembled from token references.)
impl<T: TokenPrimitive> TokenLeaf for Tokenized<T> {
    type Value = T;
    fn token_value(&self) -> T {
        self.value().clone()
    }
}

/// One field of a token set, as compile-time data. The derive emits one
/// per field; the theme root walks the tree to build its name table.
#[derive(Debug, Clone, Copy)]
pub struct TokenNode {
    /// The field's token-name segment, kebab case (`soft-bg`).
    pub name: &'static str,
    /// The field's accessor segment, as written (`soft_bg`).
    pub path: &'static str,
    /// `Some(kind)` for a leaf (`TokenPrimitive::KIND`), `None` for a
    /// nested set.
    pub kind: Option<&'static str>,
    /// A nested set's fields; empty for a leaf.
    pub children: &'static [TokenNode],
    /// A `#[tokens(flatten)]` field: its children join the PARENT's level —
    /// no segment of their own in either the name or the path.
    pub flatten: bool,
    /// A `#[tokens(tones)]` field (a [`ToneGroup`]): `children` is the
    /// group's shape. It has no static leaves, so the name tables skip it;
    /// its members' names are built at install (see "Tone groups").
    pub tones: bool,
}

/// What a leaf field (or a tone group field) holds in an accessor struct.
/// A leaf is read by calling its accessor — `t.surface()`, a tone group
/// by calling it with a tone — `t.intent(tone)` — so this slot exists only
/// because an accessor's fields and methods share names (a nested set is
/// reached through the field: `t.accent.soft_bg()`).
#[derive(Default, Clone, Copy, Debug)]
pub struct LeafSlot;

/// A type that can be a field of a `#[derive(Tokens)]` struct: a
/// [`TokenLeaf`] (one token) or another derived struct (a namespace).
///
/// Implemented by the derive and, for every `TokenLeaf`, by the blanket
/// impl below; authors implement `TokenLeaf` or derive, never this.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be a field of a `#[derive(Tokens)]` struct",
    label = "neither a token value nor a token set",
    note = "a leaf token is a `Color`, a `Length`, an `f32`, or a type implementing `TokenLeaf`; a nested namespace is another `#[derive(Tokens)]` struct; a field that is not a token takes `#[tokens(skip)]`"
)]
pub trait TokenField: 'static {
    /// How many tokens this field contributes (1 for a leaf).
    const LEAF_COUNT: usize;
    /// `Some(kind)` for a leaf, `None` for a set.
    const KIND: Option<&'static str>;
    /// A set's fields; empty for a leaf.
    const NODES: &'static [TokenNode];
    /// How many `#[tokens(tones)]` groups this field contains (0 for a
    /// leaf), counted like `LEAF_COUNT` so an accessor knows which of the
    /// root's groups it reaches.
    const TONE_GROUPS: usize = 0;
    /// What the field's accessor METHOD returns under root `R`: the
    /// `Tokenized` reference for a leaf, the nested accessors for a set.
    type Read<R: TokenTheme>;
    /// What the field's accessor FIELD holds under root `R`: [`LeafSlot`]
    /// for a leaf, the nested accessors for a set.
    type Slot<R: TokenTheme>: Copy;
    /// The accessor-method value for the token(s) starting at `base`.
    fn read<R: TokenTheme>(base: TokenBase) -> Self::Read<R>;
    /// The accessor-field value for the token(s) starting at `base`.
    fn slot<R: TokenTheme>(base: TokenBase) -> Self::Slot<R>;
    /// Append this field's values, in name-table order.
    fn collect_values(&self, out: &mut Vec<TokenValue>);

    /// Append the members of every tone group this field contains, in
    /// group order (the order `TONE_GROUPS` counts).
    fn collect_tone_members(&self, _out: &mut Vec<ToneMembers>) {}

    /// Append the `TypeId` of every set this one embeds with
    /// `#[tokens(flatten)]`, transitively. A set may install names a set it
    /// embeds already owns (see `ThemeCtx::claim_token_names`).
    fn embedded_sets(_out: &mut Vec<TypeId>) {}

    /// Append this field's formulas, each with its leaf's index; the field's
    /// first leaf is at `at`.
    #[doc(hidden)]
    fn collect_formulas(&self, _at: usize, _out: &mut Vec<(usize, &'static Formula)>) {}

    /// Append the formulas of every tone group this field contains, in group
    /// order.
    #[doc(hidden)]
    fn collect_tone_formulas(&self, _out: &mut Vec<ToneFormulas>) {}

    /// Append each namespace of this field that is a tone group
    /// (`#[tokens(tones)]` on its struct). `name` is what the field's token
    /// names start with.
    #[doc(hidden)]
    fn tone_sets(_name: &str, _out: &mut Vec<ToneSet>) {}

    /// The set's `#[tokens(skip)]` fields, and those of the sets in it: what
    /// a `#[theme]` fn may give any expression.
    #[doc(hidden)]
    const NOT_TOKENS: &'static [NotToken] = &[];
}

/// A field whose value a `#[theme]` fn may compute, or a namespace or tone
/// group that may have such fields.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct NotToken {
    pub field: &'static str,
    /// The field itself is `#[tokens(skip)]`.
    pub skip: bool,
    /// Those of the set the field holds.
    pub within: &'static [NotToken],
}

/// Fails to compile with `message` when the field at `path` is a token.
/// `#[theme]` calls it for each value that isn't data, as an array's length.
#[doc(hidden)]
pub const fn __theme_value(mut fields: &'static [NotToken], path: &[&str], message: &'static str) -> usize {
    let mut at = 0;
    while at < path.len() {
        let mut i = 0;
        while i < fields.len() && !str_eq(fields[i].field, path[at]) {
            i += 1;
        }
        if i == fields.len() {
            break;
        }
        if fields[i].skip {
            return 0;
        }
        fields = fields[i].within;
        at += 1;
    }
    panic!("{}", message)
}

impl<T: TokenLeaf + 'static> TokenField for T {
    const LEAF_COUNT: usize = 1;
    const KIND: Option<&'static str> = Some(<T::Value as TokenPrimitive>::KIND);
    const NODES: &'static [TokenNode] = &[];
    type Read<R: TokenTheme> = Tokenized<T::Value>;
    type Slot<R: TokenTheme> = LeafSlot;

    fn read<R: TokenTheme>(base: TokenBase) -> Tokenized<T::Value> {
        __read_leaf_at::<R, T::Value>(base)
    }

    fn slot<R: TokenTheme>(_base: TokenBase) -> LeafSlot {
        LeafSlot
    }

    fn collect_values(&self, out: &mut Vec<TokenValue>) {
        out.push(self.token_value().into_token_value());
    }

    fn collect_formulas(&self, at: usize, out: &mut Vec<(usize, &'static Formula)>) {
        if let Some(f) = self.formula() {
            out.push((at, f));
        }
    }
}

/// A `#[derive(Tokens)]` struct — a token set. The derive implements it;
/// importing `runtime_core::Tokens` brings the derive and these methods
/// into scope together.
///
/// The install family is available on a THEME (a set with
/// `#[tokens(default = …)]`, see [`TokenTheme`]).
pub trait Tokens: TokenField + Clone {
    /// A modified copy: `light().with(|t| t.surface = "#111827".into())`.
    /// The way to state a variant theme as "the base, except …".
    fn with(&self, edit: impl FnOnce(&mut Self)) -> Self {
        let mut copy = self.clone();
        edit(&mut copy);
        copy
    }

    /// The theme as registry entries — name and value per token, in
    /// declaration order, then the tone groups' tokens. What `install` /
    /// `set` publish. Formulas are computed here, from this theme's values.
    fn token_entries(&self) -> Vec<TokenEntry>
    where
        Self: TokenTheme,
    {
        let mut values = Vec::with_capacity(Self::LEAF_COUNT);
        self.collect_values(&mut values);
        debug_assert_eq!(values.len(), Self::NAMES.len(), "derive emitted mismatched name/value tables");
        let mut entries: Vec<TokenEntry> =
            Self::NAMES.iter().zip(values).map(|(name, value)| TokenEntry { name, value }).collect();
        let mut pending = static_formulas::<Self>(self);
        let mut groups = Vec::new();
        if Self::TONE_GROUPS > 0 {
            tone_entries::<Self>(self, &mut entries, &mut pending, &mut groups);
        }
        let mut sets = Vec::new();
        Self::tone_sets(Self::PREFIX, &mut sets);
        if !sets.is_empty() {
            derived::tone_set_entries(Self::NAME, Self::PREFIX, &sets, &groups, &mut entries, &mut pending);
        }
        if !pending.is_empty() {
            derived::settle(Self::NAME, Self::PREFIX, &mut entries, pending);
        }
        entries
    }

    /// The token accessors outside a `stylesheet!` block — for a computed
    /// layer or a component that resolves a token itself:
    /// `AppTheme::tokens().accent.solid_bg().resolve()`.
    fn tokens() -> Self::Slot<Self>
    where
        Self: TokenTheme,
    {
        Self::slot::<Self>(TokenBase::ROOT)
    }

    /// Describe this theme as one switchable palette for a static render
    /// (see `install_theme_palettes`) without installing it.
    fn palette(&self, name: &'static str, scheme: Option<ColorScheme>) -> ThemePalette
    where
        Self: TokenTheme,
    {
        ThemePalette { name, scheme, tokens: self.token_entries() }
    }

    /// Install `theme` as the active theme. Once, inside `app()`, before
    /// anything renders.
    ///
    /// # Panics
    ///
    /// When another token set already owns one of this theme's token
    /// names in this world (see `ThemeCtx::claim_token_names`).
    fn install(theme: Self)
    where
        Self: TokenTheme,
    {
        stop_following::<Self>();
        claim::<Self>();
        let entries = theme.token_entries();
        crate::glue::install_tokens(&entries);
        publish_app_background::<Self>(&entries);
        active::store(Rc::new(theme));
    }

    /// Swap the active theme: same names, new values. Everything that
    /// references a token re-resolves. Safe from an event handler.
    /// Panics like [`install`](Self::install) on a name owned by another set.
    fn set(theme: Self)
    where
        Self: TokenTheme,
    {
        stop_following::<Self>();
        claim::<Self>();
        let entries = theme.token_entries();
        crate::glue::update_tokens(&entries);
        publish_app_background::<Self>(&entries);
        active::store(Rc::new(theme));
    }

    /// The active theme — the value last passed to `install` / `set` (or
    /// chosen by `follow_system` / `install_reactive`) — for code outside
    /// a stylesheet that needs the struct itself.
    ///
    /// A REACTIVE read: inside an effect or a reactive `ui!` expression it
    /// subscribes, so the reader re-runs on every swap. A swap is visible
    /// to a read in the same turn (the slot is written in place, then its
    /// subscribers are woken at the next flush). Per world; from an event
    /// handler (outside `World::enter`) it reads the last world that
    /// installed this theme.
    ///
    /// Stylesheets should keep naming tokens (`t.surface()`): a token
    /// reference re-tints through the registry without re-running
    /// anything, while a value read here is a snapshot.
    ///
    /// # Panics
    ///
    /// Before this theme is installed. See [`try_current`](Self::try_current).
    fn current() -> Rc<Self>
    where
        Self: TokenTheme,
    {
        active::current::<Self>().unwrap_or_else(|| {
            panic!(
                "`{}::current()` before the theme was installed — call `{0}::install(…)` \
                 (or `follow_system` / `install_reactive`) first",
                std::any::type_name::<Self>()
            )
        })
    }

    /// [`current`](Self::current), or `None` before an install.
    fn try_current() -> Option<Rc<Self>>
    where
        Self: TokenTheme,
    {
        active::current::<Self>()
    }

    /// Install whichever of `light` / `dark` matches the platform's
    /// color scheme, and keep following it: when the OS switches
    /// ([`system_color_scheme`](crate::glue::system_color_scheme)), the
    /// other one is [`set`](Self::set). Both are declared as palettes
    /// (`"light"`, `"dark"`) so a static render paints the right one for
    /// each reader with no script.
    ///
    /// A manual toggle takes over: an [`install`](Self::install),
    /// [`set`](Self::set) or [`install_reactive`](Self::install_reactive)
    /// of this theme stops the following. Call `follow_system` again to
    /// hand the choice back to the OS.
    fn follow_system(light: Self, dark: Self)
    where
        Self: TokenTheme,
    {
        let palettes = [light.palette("light", Some(ColorScheme::Light)), dark.palette("dark", Some(ColorScheme::Dark))];
        install_reactive_impl::<Self, _>(move || {
            match crate::glue::system_color_scheme().get() {
                ColorScheme::Dark => dark.clone(),
                _ => light.clone(),
            }
        });
        FOLLOWING.with(|f| f.borrow_mut().insert(TypeId::of::<Self>()));
        // After the active set: palettes are serialized relative to it.
        crate::glue::install_theme_palettes(&palettes);
    }

    /// Install a theme chosen by `select`, re-run whenever a signal it
    /// reads changes: the first run installs, later runs [`set`](Self::set).
    ///
    /// ```ignore
    /// let dark = signal(false);
    /// AppTheme::install_reactive(move || if dark.get() { dark_theme() } else { light() });
    /// ```
    ///
    /// One subscription per theme type: calling it again replaces (and
    /// disposes) the previous one.
    fn install_reactive<F>(select: F)
    where
        Self: TokenTheme,
        F: FnMut() -> Self + 'static,
    {
        install_reactive_impl::<Self, F>(select);
    }
}

/// A token set that can be installed: the struct carries
/// `#[tokens(default = path::to::fn)]`. The derive implements it, along
/// with `TokenVocabulary` so `stylesheet! { X<Theme> { … } }` binds the
/// theme's accessors.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is a token shape, not a theme: it names no default values",
    label = "no `#[tokens(default = …)]`",
    note = "add `#[tokens(default = path::to::fn)]` to the struct (a fn returning the theme whose values are the fallbacks), or install the theme struct that contains this one"
)]
pub trait TokenTheme: Tokens {
    /// Every token name, in declaration order (kebab-case field paths).
    const NAMES: &'static [&'static str];
    /// Every accessor path, same order (`accent.soft_bg`).
    const PATHS: &'static [&'static str];
    /// The index of the `#[tokens(app_background)]` leaf, if any.
    const APP_BACKGROUND: Option<usize>;
    /// The theme type's name, as the catalog lists the vocabulary.
    const NAME: &'static str;
    /// The `#[tokens(prefix = "…")]` every name starts with (`""` for none).
    const PREFIX: &'static str = "";
    /// The theme every fallback is read from.
    fn default_theme() -> Self;
}

// ---------------------------------------------------------------------------
// Runtime support
// ---------------------------------------------------------------------------

runtime_tls::thread_local! {
    /// Each theme type's default values, flattened in name-table order —
    /// built from `default_theme()` on the first accessor call and kept
    /// for the thread (the values never change; the INSTALLED values live
    /// in the registry). One map, not one static per theme: a generic fn
    /// cannot own a per-instantiation static.
    static DEFAULT_VALUES: RefCell<HashMap<TypeId, Rc<[TokenValue]>>> = RefCell::new(HashMap::new());

    /// The `install_reactive` subscription per theme type. Replacing one
    /// drops the previous `Subscription`, disposing its effect.
    static REACTIVE_KEEPALIVE: RefCell<HashMap<TypeId, crate::glue::Subscription>> =
        RefCell::new(HashMap::new());
    /// Theme types whose `REACTIVE_KEEPALIVE` entry is `follow_system`'s.
    static FOLLOWING: RefCell<std::collections::HashSet<TypeId>> =
        RefCell::new(std::collections::HashSet::new());
    /// Set while an `install_reactive` effect installs or sets its own
    /// theme, so that call does not count as the app taking over.
    static IN_REACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// An app's own `install` / `set` of `R` ends `follow_system`'s following
/// of it. Not the reactive effect's own calls.
fn stop_following<R: TokenTheme>() {
    if IN_REACTIVE.with(|r| r.get()) {
        return;
    }
    let id = TypeId::of::<R>();
    if !FOLLOWING.with(|f| f.borrow_mut().remove(&id)) {
        return;
    }
    let sub = REACTIVE_KEEPALIVE.with(|k| k.borrow_mut().remove(&id));
    // Dropped outside the borrow: disposing the effect may re-enter.
    drop(sub);
}

fn default_values<R: TokenTheme>() -> Rc<[TokenValue]> {
    let key = TypeId::of::<R>();
    if let Some(values) = DEFAULT_VALUES.with(|m| m.borrow().get(&key).cloned()) {
        return values;
    }
    // Built outside the borrow: `default_theme` is author code.
    let theme = R::default_theme();
    let mut formulas = Vec::new();
    theme.collect_formulas(0, &mut formulas);
    let values: Rc<[TokenValue]> = if formulas.is_empty() {
        let mut values = Vec::with_capacity(R::LEAF_COUNT);
        theme.collect_values(&mut values);
        values.into()
    } else {
        theme.token_entries().into_iter().take(R::LEAF_COUNT).map(|e| e.value).collect()
    };
    DEFAULT_VALUES.with(|m| m.borrow_mut().insert(key, values.clone()));
    values
}

/// The token reference for leaf `index` of theme `R`. Shared by every leaf
/// accessor — a plain field, a `#[tokens(as = …)]` field, a computed token.
#[doc(hidden)]
pub fn __read_leaf<R: TokenTheme, V: TokenPrimitive>(index: usize) -> Tokenized<V> {
    Tokenized::token(R::NAMES[index], __fallback::<R, V>(index))
}

/// The token reference for the leaf at `base`: a static leaf of `R`, or a
/// leaf of the tone member `base` was entered through (`t.intent(tone)`).
#[doc(hidden)]
pub fn __read_leaf_at<R: TokenTheme, V: TokenPrimitive>(base: TokenBase) -> Tokenized<V> {
    let Some(member) = base.member else { return __read_leaf::<R, V>(base.index) };
    let value = &member.fallbacks[base.index];
    let fallback = V::from_token_value(value).unwrap_or_else(|| {
        panic!(
            "token `{}` of `{}`: the tone member's fallback is a {:?}, the accessor reads a {}",
            member.names[base.index],
            R::NAME,
            value,
            V::KIND
        )
    });
    Tokenized::token(member.names[base.index], fallback)
}

/// The fallback for token `index` of theme `R`: its value in
/// `R::default_theme()`. See the module docs for why the default theme,
/// not the installed one.
#[doc(hidden)]
pub fn __fallback<R: TokenTheme, V: TokenPrimitive>(index: usize) -> V {
    let values = default_values::<R>();
    V::from_token_value(&values[index]).unwrap_or_else(|| {
        panic!(
            "token `{}` of `{}`: the default theme holds a {:?}, the accessor reads a {}",
            R::NAMES[index],
            R::NAME,
            values[index],
            V::KIND
        )
    })
}

/// Claim `R`'s names for `R` in the ambient world — the cross-set
/// collision check (within one set, collisions fail at compile time).
fn claim<R: TokenTheme>() {
    let mut embedded = Vec::new();
    R::embedded_sets(&mut embedded);
    crate::theme::claim_token_names(
        crate::theme::TokenOwner { id: TypeId::of::<R>(), name: std::any::type_name::<R>(), embeds: embedded.into() },
        R::NAMES,
    );
}

/// The active-theme slot behind [`Tokens::current`]: one world signal per
/// theme type, in the world's context (keyed by `ActiveTheme<R>`'s
/// `TypeId`), so SSR request worlds and the app world each have their own.
/// A thread-local capture of each slot's handle serves platform event
/// handlers, which run outside `World::enter` where `inject` would panic —
/// the same capture-don't-inject rule `crate::theme` follows. A write
/// through a handle whose world died is a silent no-op, so the capture can
/// go stale but never dangle.
mod active {
    use std::any::{Any, TypeId};
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::rc::Rc;

    use runtime_world::Signal;

    /// The theme value, compared by identity: every install/swap stores a
    /// fresh `Rc`, and pointer equality is the honest "same theme" test
    /// (`Signal` needs `PartialEq`; a theme struct need not implement it).
    pub(super) struct Slot<R>(pub(super) Rc<R>);

    impl<R> Clone for Slot<R> {
        fn clone(&self) -> Self {
            Slot(self.0.clone())
        }
    }

    impl<R> PartialEq for Slot<R> {
        fn eq(&self, other: &Self) -> bool {
            Rc::ptr_eq(&self.0, &other.0)
        }
    }

    /// The world-context key.
    struct ActiveTheme<R: 'static>(Signal<Slot<R>>);

    impl<R> Clone for ActiveTheme<R> {
        fn clone(&self) -> Self {
            ActiveTheme(self.0)
        }
    }

    runtime_tls::thread_local! {
        /// `TypeId::of::<R>()` → the last-stored `Signal<Slot<R>>`.
        static LAST: RefCell<HashMap<TypeId, Box<dyn Any>>> = RefCell::new(HashMap::new());
    }

    fn slot<R: 'static>() -> Option<Signal<Slot<R>>> {
        if runtime_world::is_entered() {
            if let Some(a) = runtime_world::inject::<ActiveTheme<R>>() {
                return Some(a.0);
            }
            return None;
        }
        LAST.with(|l| l.borrow().get(&TypeId::of::<R>()).and_then(|b| b.downcast_ref::<Signal<Slot<R>>>().copied()))
    }

    pub(super) fn store<R: 'static>(theme: Rc<R>) {
        if let Some(sig) = slot::<R>() {
            // In place, then touched — not staged: a component body built
            // right after a (re)install reads the theme untracked, and a
            // staged value would stay invisible to it for good.
            sig.set_untracked(Slot(theme));
            sig.touch();
            if runtime_world::is_entered() {
                // Handlers read the slot of the world that stored last.
                LAST.with(|l| l.borrow_mut().insert(TypeId::of::<R>(), Box::new(sig)));
            }
            return;
        }
        if !runtime_world::is_entered() {
            // No world has installed this theme yet and none is ambient:
            // there is nothing to hold the slot. `install` runs inside
            // `app()`, so this is only a handler `set` before any install.
            return;
        }
        // World-root-owned, the signal AND its provision: the first install
        // may run inside some subtree's scope, and a scope-owned slot would
        // vanish when that subtree unmounts.
        let sig = runtime_world::unscoped(|| runtime_world::signal(Slot(theme)));
        runtime_world::unscoped(|| runtime_world::provide(ActiveTheme(sig)));
        LAST.with(|l| l.borrow_mut().insert(TypeId::of::<R>(), Box::new(sig)));
    }

    pub(super) fn current<R: 'static>() -> Option<Rc<R>> {
        slot::<R>().map(|sig| sig.get().0)
    }
}

/// Route the `#[tokens(app_background)]` token to the host surface (body,
/// window, canvas) on every install and swap — the same channel
/// idea-theme feeds from `color-background`. Native backends apply the
/// resolved value directly, so a swap must re-publish it.
fn publish_app_background<R: TokenTheme>(entries: &[TokenEntry]) {
    let Some(index) = R::APP_BACKGROUND else { return };
    if let Some(TokenEntry { name, value: TokenValue::Color(color) }) = entries.get(index) {
        crate::glue::set_app_background(Tokenized::token(name, color.clone()));
    }
}

fn install_reactive_impl<R, F>(select: F)
where
    R: TokenTheme,
    F: FnMut() -> R + 'static,
{
    let mut select = select;
    let mut primed = false;
    let sub = crate::glue::watch(move || {
        let theme = select();
        // Untracked: only what `select` reads should re-run this. The
        // install path touches theme state (the version signal, context)
        // that must not become a dependency of the selector.
        runtime_world::untrack(|| {
            let outer = IN_REACTIVE.with(|r| r.replace(true));
            if primed {
                R::set(theme);
            } else {
                primed = true;
                R::install(theme);
            }
            IN_REACTIVE.with(|r| r.set(outer));
        });
    });
    // A new subscription for `R` replaces `follow_system`'s, if any.
    FOLLOWING.with(|f| f.borrow_mut().remove(&TypeId::of::<R>()));
    let previous = REACTIVE_KEEPALIVE.with(|k| k.borrow_mut().insert(TypeId::of::<R>(), sub));
    // Dropped outside the borrow: disposing the old effect may re-enter.
    drop(previous);
}


// ---------------------------------------------------------------------------
// Tone groups
// ---------------------------------------------------------------------------

/// Where an accessor's tokens start: an index into the root's name table
/// and a count of the root's tone groups before it — or, once a sheet has
/// entered a tone group (`t.intent(tone)`), an index into that tone
/// member's own names. The derive threads one through every accessor;
/// authors never build one.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct TokenBase {
    /// The leaf index (into `R::NAMES`, or into `member`'s names).
    pub index: usize,
    /// How many of the root's tone groups precede this point.
    pub tones: usize,
    /// The tone member this accessor reads, if any.
    pub member: Option<&'static ToneMember>,
}

impl TokenBase {
    /// A theme root's accessors.
    pub const ROOT: TokenBase = TokenBase { index: 0, tones: 0, member: None };

    /// The base of a field `leaves` leaves and `tones` groups further on.
    #[inline]
    pub const fn nested(self, leaves: usize, tones: usize) -> TokenBase {
        TokenBase { index: self.index + leaves, tones: self.tones + tones, member: self.member }
    }
}

/// A value that names a tone: the key a tone group's accessor takes
/// (`t.intent(tone)`). Implemented for string keys here and for
/// idea-theme's `ToneRef` (its `key()`), so a sheet iterating the
/// registered tones passes each tone as it is.
pub trait ToneKey {
    /// The tone's key: the `<key>` in `<group>-<key>-<token>`.
    fn tone_key(&self) -> &str;
}

impl ToneKey for str {
    fn tone_key(&self) -> &str {
        self
    }
}

impl ToneKey for String {
    fn tone_key(&self) -> &str {
        self
    }
}

impl<T: ToneKey + ?Sized> ToneKey for &T {
    fn tone_key(&self) -> &str {
        (**self).tone_key()
    }
}

/// A theme's tone group: one value of shape `S` per tone key, in order.
/// The field type of `#[tokens(tones)]`:
///
/// ```ignore
/// #[derive(Tokens, Clone)]
/// pub struct Intent { pub solid_bg: Color, pub solid_fg: Color }
///
/// #[derive(Tokens, Clone)]
/// #[tokens(default = light)]
/// pub struct AppTheme {
///     #[tokens(tones)]
///     pub intent: ToneGroup<Intent>,
/// }
///
/// fn light() -> AppTheme {
///     AppTheme { intent: ToneGroup::new().tone("primary", Intent { … }).tone("danger", Intent { … }) }
/// }
///
/// // in a sheet, for any tone key:
/// background: t.intent(tone).solid_bg(),   // token `intent-<key>-solid-bg`
/// ```
///
/// Every member installs `<prefix-><group>-<key>-<token>` for every token
/// of `S`. Keys are open: a theme may add tones the default theme lacks.
#[derive(Clone, Debug, PartialEq)]
pub struct ToneGroup<S> {
    members: Vec<(std::borrow::Cow<'static, str>, S)>,
}

impl<S> Default for ToneGroup<S> {
    fn default() -> Self {
        ToneGroup { members: Vec::new() }
    }
}

impl<S> ToneGroup<S> {
    /// An empty group.
    pub fn new() -> Self {
        Self::default()
    }

    /// The group with tone `key` set to `value` (added at the end, or
    /// replaced in place).
    ///
    /// # Panics
    ///
    /// When `key` is not lowercase kebab case (`primary`, `brand-2`): it
    /// is part of a token name.
    pub fn tone(mut self, key: impl Into<std::borrow::Cow<'static, str>>, value: S) -> Self {
        self.set(key, value);
        self
    }

    /// Set tone `key` to `value` in place. Panics like [`tone`](Self::tone).
    pub fn set(&mut self, key: impl Into<std::borrow::Cow<'static, str>>, value: S) {
        let key = key.into();
        assert!(
            !key.is_empty() && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
            "a tone key is lowercase kebab case (`primary`, `brand-2`), not `{key}`"
        );
        match self.members.iter_mut().find(|(k, _)| *k == key) {
            Some(slot) => slot.1 = value,
            None => self.members.push((key, value)),
        }
    }

    /// Tone `key`'s value.
    pub fn get(&self, key: &str) -> Option<&S> {
        self.members.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Tone `key`'s value, to edit (`light().with(|t| …)`).
    pub fn get_mut(&mut self, key: &str) -> Option<&mut S> {
        self.members.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// The tone keys, in order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.members.iter().map(|(k, _)| &**k)
    }
}

/// One tone group's members as installable values: `(key, values)` with
/// the values in the shape's leaf order.
#[doc(hidden)]
pub type ToneMembers = Vec<(String, Vec<TokenValue>)>;

/// One tone group's formulas: the member's index, the leaf's index in the
/// shape, and the formula.
#[doc(hidden)]
pub type ToneFormulas = Vec<(usize, usize, &'static Formula)>;

/// The field type a `#[tokens(tones)]` field must have: a [`ToneGroup`].
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "a `#[tokens(tones)]` field is a `ToneGroup<Shape>`, not `{Self}`",
    label = "not a `ToneGroup`",
    note = "the shape is a `#[derive(Tokens)]` struct naming the tokens every tone defines"
)]
pub trait ToneGroupField {
    /// The group's shape.
    type Shape: TokenField;
    /// Append this group's members.
    fn collect_members(&self, out: &mut Vec<ToneMembers>);
    /// Append this group's formulas.
    fn collect_formulas(&self, _out: &mut Vec<ToneFormulas>) {}
}

impl<S: TokenField> ToneGroupField for ToneGroup<S> {
    type Shape = S;
    fn collect_members(&self, out: &mut Vec<ToneMembers>) {
        out.push(
            self.members
                .iter()
                .map(|(key, value)| {
                    let mut values = Vec::with_capacity(S::LEAF_COUNT);
                    value.collect_values(&mut values);
                    (key.to_string(), values)
                })
                .collect(),
        );
    }
    fn collect_formulas(&self, out: &mut Vec<ToneFormulas>) {
        let mut found = Vec::new();
        for (member, (_, value)) in self.members.iter().enumerate() {
            let mut formulas = Vec::new();
            value.collect_formulas(0, &mut formulas);
            found.extend(formulas.into_iter().map(|(leaf, f)| (member, leaf, f)));
        }
        out.push(found);
    }
}

/// One tone of one group as accessors read it: its token names and the
/// fallback per token. Built once per (theme, group, key) and kept.
#[doc(hidden)]
#[derive(Debug)]
pub struct ToneMember {
    names: Box<[&'static str]>,
    fallbacks: Box<[TokenValue]>,
}

/// One tone group of a theme root, found by walking its field tree.
struct GroupInfo {
    /// `<prefix-><path-to-group>`, kebab (`app-intent`).
    name: String,
    /// The accessor path (`intent`).
    path: String,
    /// The shape's leaves, relative names (`solid-bg`) and paths (`solid_bg`).
    leaves: Vec<(String, String)>,
}

fn join(parent: &str, seg: &str, sep: char) -> String {
    if parent.is_empty() {
        seg.to_string()
    } else {
        format!("{parent}{sep}{seg}")
    }
}

fn shape_leaves(nodes: &[TokenNode], name: &str, path: &str, out: &mut Vec<(String, String)>) {
    for node in nodes {
        if node.tones {
            continue;
        }
        if node.flatten {
            shape_leaves(node.children, name, path, out);
        } else if node.kind.is_some() {
            out.push((join(name, node.name, '-'), join(path, node.path, '.')));
        } else {
            shape_leaves(node.children, &join(name, node.name, '-'), &join(path, node.path, '.'), out);
        }
    }
}

/// The tone groups under `nodes`, in the order `TONE_GROUPS` counts them.
fn walk_groups(nodes: &[TokenNode], name: &str, path: &str, out: &mut Vec<GroupInfo>) {
    for node in nodes {
        if node.flatten {
            walk_groups(node.children, name, path, out);
        } else if node.tones {
            let mut leaves = Vec::new();
            shape_leaves(node.children, "", "", &mut leaves);
            out.push(GroupInfo { name: join(name, node.name, '-'), path: join(path, node.path, '.'), leaves });
        } else if node.kind.is_none() {
            walk_groups(node.children, &join(name, node.name, '-'), &join(path, node.path, '.'), out);
        }
    }
}

runtime_tls::thread_local! {
    /// Each theme type's tone groups (see [`walk_groups`]).
    static GROUPS: RefCell<HashMap<TypeId, Rc<[GroupInfo]>>> = RefCell::new(HashMap::new());
    /// Each theme type's default tone members, like `DEFAULT_VALUES`.
    static DEFAULT_TONES: RefCell<HashMap<TypeId, Rc<[ToneMembers]>>> = RefCell::new(HashMap::new());
    /// (theme, group, key) → the member accessors read.
    static MEMBERS: RefCell<HashMap<(TypeId, usize, String), &'static ToneMember>> = RefCell::new(HashMap::new());
    /// (group name, key) pairs already warned about (debug builds).
    static WARNED: RefCell<std::collections::HashSet<(String, String)>> =
        RefCell::new(std::collections::HashSet::new());
    /// (group path, key) per warning emitted, for [`__take_tone_warnings`].
    static TONE_WARNINGS: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

/// Drain the unresolved-tone warnings this thread has emitted, as
/// (group path, key). For tests; always empty in a release build.
#[doc(hidden)]
pub fn __take_tone_warnings() -> Vec<(String, String)> {
    TONE_WARNINGS.with(|w| std::mem::take(&mut *w.borrow_mut()))
}

fn groups<R: TokenTheme>() -> Rc<[GroupInfo]> {
    let key = TypeId::of::<R>();
    if let Some(g) = GROUPS.with(|m| m.borrow().get(&key).cloned()) {
        return g;
    }
    let mut out = Vec::new();
    walk_groups(R::NODES, R::PREFIX, "", &mut out);
    debug_assert_eq!(out.len(), R::TONE_GROUPS, "derive counted tone groups differently");
    let g: Rc<[GroupInfo]> = out.into();
    GROUPS.with(|m| m.borrow_mut().insert(key, g.clone()));
    g
}

fn default_tones<R: TokenTheme>() -> Rc<[ToneMembers]> {
    let key = TypeId::of::<R>();
    if let Some(t) = DEFAULT_TONES.with(|m| m.borrow().get(&key).cloned()) {
        return t;
    }
    // Built outside the borrow: `default_theme` is author code.
    let mut out: Vec<ToneMembers> = Vec::new();
    let theme = R::default_theme();
    theme.collect_tone_members(&mut out);
    let mut formulas = Vec::new();
    theme.collect_tone_formulas(&mut formulas);
    if formulas.iter().any(|f| !f.is_empty()) {
        // The theme's entries have the groups' leaves in this order.
        let settled = theme.token_entries().into_iter().skip(R::LEAF_COUNT).map(|e| e.value);
        let places = out.iter_mut().flatten().flat_map(|(_, values)| values);
        places.zip(settled).for_each(|(place, value)| *place = value);
    }
    let t: Rc<[ToneMembers]> = out.into();
    DEFAULT_TONES.with(|m| m.borrow_mut().insert(key, t.clone()));
    t
}

/// The process-wide set of tone token names and paths. A tone token's name
/// is built from a run-time key, but `Tokenized` and `TokenEntry` hold
/// `&'static str`; interning leaks each DISTINCT string once, so the set is
/// bounded by the tones the app defines — re-installing or switching
/// themes finds every name already here.
static INTERNED: std::sync::OnceLock<std::sync::Mutex<std::collections::HashSet<&'static str>>> =
    std::sync::OnceLock::new();

fn intern(s: String) -> &'static str {
    let mut set = INTERNED.get_or_init(Default::default).lock().unwrap_or_else(|p| p.into_inner());
    if let Some(found) = set.get(s.as_str()) {
        return found;
    }
    let leaked: &'static str = Box::leak(s.into_boxed_str());
    set.insert(leaked);
    leaked
}

/// How many strings the tone-name interner holds. For the test that pins
/// "a theme switch interns nothing new".
#[doc(hidden)]
pub fn __interned_count() -> usize {
    INTERNED.get().map_or(0, |set| set.lock().unwrap_or_else(|p| p.into_inner()).len())
}

/// `<group>-<key>-<token>`.
fn tone_name(group: &str, key: &str, leaf: &str) -> &'static str {
    intern(format!("{group}-{key}-{leaf}"))
}

/// The accessors of tone `key` in tone group `group` (counted from `base`)
/// of theme `R`: what `t.intent(tone)` returns. Each leaf names
/// `<prefix-><group>-<key>-<token>`.
///
/// The FALLBACK of each leaf (see "Fallbacks" in the module docs) is the
/// default theme's member for `key`, or, for a key the default theme
/// lacks (an app's own tone), the group's FIRST member. An installed value
/// always wins, so an app tone whose tokens are installed paints its own
/// colours. A debug build warns once per group and key when the key is in
/// neither the default theme nor the installed tokens: a misspelled key
/// would otherwise quietly paint the first tone.
#[doc(hidden)]
pub fn __tone<R: TokenTheme, S: TokenField>(base: TokenBase, group: usize, key: &str) -> S::Slot<R> {
    debug_assert!(base.member.is_none(), "a tone group inside a tone group (refused by the derive)");
    let index = base.tones + group;
    let cache = (TypeId::of::<R>(), index, key.to_string());
    let member = match MEMBERS.with(|m| m.borrow().get(&cache).copied()) {
        Some(m) => m,
        None => {
            let groups = groups::<R>();
            let info = &groups[index];
            let defaults = default_tones::<R>();
            let members = &defaults[index];
            let values = match members.iter().find(|(k, _)| k == key).or_else(|| members.first()) {
                Some((_, values)) => values,
                None => panic!(
                    "tone group `{}` of `{}` has no members in the default theme; a fallback needs one",
                    info.path,
                    R::NAME
                ),
            };
            let names: Box<[&'static str]> =
                info.leaves.iter().map(|(leaf, _)| tone_name(&info.name, key, leaf)).collect();
            let member: &'static ToneMember =
                Box::leak(Box::new(ToneMember { names, fallbacks: values.clone().into_boxed_slice() }));
            MEMBERS.with(|m| m.borrow_mut().insert(cache, member));
            member
        }
    };
    #[cfg(debug_assertions)]
    warn_unresolved_tone::<R>(index, key, member);
    S::slot::<R>(TokenBase { index: 0, tones: 0, member: Some(member) })
}

/// The debug warning [`__tone`] documents. Checked on every call (not only
/// the first) because the app may install the tone's tokens after a sheet
/// first named it; warned at most once per group and key.
#[cfg(debug_assertions)]
fn warn_unresolved_tone<R: TokenTheme>(index: usize, key: &str, member: &ToneMember) {
    let defaults = default_tones::<R>();
    let members = &defaults[index];
    if members.iter().any(|(k, _)| k == key) {
        return;
    }
    // Outside a world there is no installed table to consult.
    let Some(first) = member.names.first() else { return };
    if !runtime_world::is_entered() || crate::theme::token_value(first).is_some() {
        return;
    }
    let groups = groups::<R>();
    let group = &groups[index];
    if !WARNED.with(|w| w.borrow_mut().insert((group.name.clone(), key.to_string()))) {
        return;
    }
    TONE_WARNINGS.with(|w| w.borrow_mut().push((group.path.clone(), key.to_string())));
    let fallback = members.first().map_or("", |(k, _)| k.as_str());
    runtime_shared::log_warn!(
        "tone `{key}` of group `{}` ({}) is not in the default theme and its tokens are not installed \
         (`{first}` has no value); it falls back to the group's first tone `{fallback}`. Check the key's \
         spelling, or install a theme that defines it.",
        group.path,
        R::NAME
    );
}

/// `theme`'s formulas outside its tone groups, waiting for the values they
/// read.
fn static_formulas<R: TokenTheme>(theme: &R) -> Vec<Pending> {
    let mut found = Vec::new();
    theme.collect_formulas(0, &mut found);
    if found.is_empty() {
        return Vec::new();
    }
    let mut scopes = Vec::with_capacity(R::LEAF_COUNT);
    leaf_scopes(R::NODES, R::PREFIX, &mut scopes);
    found.into_iter().map(|(at, f)| Pending { entry: at, scope: scopes[at].clone(), from: derived::Source::Formula(f) }).collect()
}

/// What the names of each leaf's set start with, in name-table order.
fn leaf_scopes(nodes: &[TokenNode], name: &str, out: &mut Vec<String>) {
    for node in nodes.iter().filter(|n| !n.tones) {
        if node.flatten {
            leaf_scopes(node.children, name, out);
        } else if node.kind.is_some() {
            out.push(name.to_string());
        } else {
            leaf_scopes(node.children, &join(name, node.name, '-'), out);
        }
    }
}

/// Append `theme`'s tone tokens to its static entries, their formulas to
/// `pending`, and each group's name and keys to `keys`.
fn tone_entries<R: TokenTheme>(
    theme: &R,
    entries: &mut Vec<TokenEntry>,
    pending: &mut Vec<Pending>,
    keys: &mut Vec<(String, Vec<String>)>,
) {
    let groups = groups::<R>();
    let mut members = Vec::with_capacity(R::TONE_GROUPS);
    theme.collect_tone_members(&mut members);
    let mut formulas = Vec::with_capacity(R::TONE_GROUPS);
    theme.collect_tone_formulas(&mut formulas);
    for (i, (info, group)) in groups.iter().zip(members).enumerate() {
        keys.push((info.name.clone(), group.iter().map(|(key, _)| key.clone()).collect()));
        let start = entries.len();
        for (member, leaf, f) in formulas.get(i).into_iter().flatten() {
            let scope = join(&info.name, &group[*member].0, '-');
            pending.push(Pending { entry: start + member * info.leaves.len() + leaf, scope, from: derived::Source::Formula(f) });
        }
        for (key, values) in group {
            debug_assert_eq!(values.len(), info.leaves.len(), "tone shape and values disagree");
            for ((leaf, _), value) in info.leaves.iter().zip(values) {
                entries.push(TokenEntry { name: tone_name(&info.name, &key, leaf), value });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Compile-time name tables
//
// `const fn`s the derive's emitted `const`s call. Concatenating strings at
// compile time needs a byte array whose length is itself a constant, so a
// theme's table is built in three steps, each a `const` item on the
// concrete theme type: the total length (`__table_len`), the bytes plus
// each name's end offset (`__table`), and the `&'static str` slices
// (`__split`).
// ---------------------------------------------------------------------------

/// Longest field path (in bytes) a name may have.
const MAX_PATH: usize = 512;

const fn segment(node: &TokenNode, path: bool) -> &'static str {
    if path {
        node.path
    } else {
        node.name
    }
}

const fn walk_len(nodes: &[TokenNode], parent_len: usize, path: bool) -> usize {
    let mut total = 0;
    let mut i = 0;
    while i < nodes.len() {
        let node = &nodes[i];
        if node.tones {
            // No static leaves: a tone group's names are built at install.
            i += 1;
            continue;
        }
        if node.flatten {
            total += walk_len(node.children, parent_len, path);
            i += 1;
            continue;
        }
        let seg = segment(node, path).len();
        let len = if parent_len == 0 { seg } else { parent_len + 1 + seg };
        total += if node.kind.is_some() { len } else { walk_len(node.children, len, path) };
        i += 1;
    }
    total
}

/// Total bytes of every leaf's full name (`path = false`, kebab, joined
/// with `-`, after `prefix`) or accessor path (`path = true`, joined with
/// `.`; `prefix` ignored).
#[doc(hidden)]
pub const fn __table_len(nodes: &[TokenNode], prefix: &str, path: bool) -> usize {
    let parent = if path { 0 } else { prefix.len() };
    walk_len(nodes, parent, path)
}

struct Cursor<'a> {
    out: &'a mut [u8],
    pos: usize,
    ends: &'a mut [usize],
    count: usize,
}

const fn write_nodes(
    nodes: &[TokenNode],
    parent: &mut [u8; MAX_PATH],
    parent_len: usize,
    path: bool,
    cur: &mut Cursor<'_>,
) {
    let sep = if path { b'.' } else { b'-' };
    let mut i = 0;
    while i < nodes.len() {
        let node = &nodes[i];
        if node.tones {
            i += 1;
            continue;
        }
        if node.flatten {
            write_nodes(node.children, parent, parent_len, path, cur);
            i += 1;
            continue;
        }
        let seg = segment(node, path).as_bytes();
        let mut len = parent_len;
        if len > 0 {
            if len >= MAX_PATH {
                panic!("a token path is longer than 512 bytes");
            }
            parent[len] = sep;
            len += 1;
        }
        let mut j = 0;
        while j < seg.len() {
            if len >= MAX_PATH {
                panic!("a token path is longer than 512 bytes");
            }
            parent[len] = seg[j];
            len += 1;
            j += 1;
        }
        if node.kind.is_some() {
            let mut k = 0;
            while k < len {
                cur.out[cur.pos] = parent[k];
                cur.pos += 1;
                k += 1;
            }
            cur.ends[cur.count] = cur.pos;
            cur.count += 1;
        } else {
            write_nodes(node.children, parent, len, path, cur);
        }
        i += 1;
    }
}

/// Every leaf's name (or path) concatenated, plus where each one ends.
/// `L` must be [`__table_len`] and `N` the root's `LEAF_COUNT`.
#[doc(hidden)]
pub const fn __table<const L: usize, const N: usize>(
    nodes: &[TokenNode],
    prefix: &str,
    path: bool,
) -> ([u8; L], [usize; N]) {
    let mut out = [0u8; L];
    let mut ends = [0usize; N];
    let mut parent = [0u8; MAX_PATH];
    let mut parent_len = 0;
    if !path {
        let p = prefix.as_bytes();
        if p.len() > MAX_PATH {
            panic!("a token prefix is longer than 512 bytes");
        }
        while parent_len < p.len() {
            parent[parent_len] = p[parent_len];
            parent_len += 1;
        }
    }
    let mut cur = Cursor { out: &mut out, pos: 0, ends: &mut ends, count: 0 };
    write_nodes(nodes, &mut parent, parent_len, path, &mut cur);
    if cur.pos != L || cur.count != N {
        panic!("token name table: length or count disagrees with the tree");
    }
    (out, ends)
}

/// Slice the concatenated table into one `&'static str` per token, and
/// reject a theme whose names collide.
#[doc(hidden)]
pub const fn __split<const N: usize>(bytes: &'static [u8], ends: &[usize; N]) -> [&'static str; N] {
    let mut out = [""; N];
    let mut start = 0;
    let mut i = 0;
    while i < N {
        let (_, rest) = bytes.split_at(start);
        let (name, _) = rest.split_at(ends[i] - start);
        out[i] = match core::str::from_utf8(name) {
            Ok(s) => s,
            Err(_) => panic!("token name is not UTF-8"),
        };
        start = ends[i];
        i += 1;
    }
    out
}

const fn str_eq(a: &str, b: &str) -> bool {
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

/// Fail const evaluation when two leaves kebab to one name (`a_b` and
/// `a.b` are both `a-b`): they would install as ONE token, so the theme
/// could never give them different values.
#[doc(hidden)]
pub const fn __assert_unique(names: &[&str]) {
    let mut i = 0;
    while i < names.len() {
        let mut j = i + 1;
        while j < names.len() {
            if str_eq(names[i], names[j]) {
                panic!("two fields of this token set produce the same token name (e.g. `a_b` and `a.b` are both `a-b`); rename one");
            }
            j += 1;
        }
        i += 1;
    }
}

/// Implemented only for [`Color`]: the derive's check that an
/// `#[tokens(app_background)]` field installs as a colour (the host
/// surface takes nothing else).
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`#[tokens(app_background)]` needs a token that installs as a `Color`, not `{Self}`",
    label = "the host surface is painted with a colour"
)]
pub trait __IsColor {}
impl __IsColor for Color {}

/// Fail const evaluation when an accessor of the struct embedding a
/// `#[tokens(flatten)]` set has the same name as one of the flattened
/// set's top-level accessors. The embedding struct's own accessor would
/// win method resolution and silently hide the base's (`t.color` reaching
/// the app's leaf instead of the base's namespace), so it is refused even
/// when the TOKEN names happen to differ.
#[doc(hidden)]
pub const fn __assert_no_shadow(own: &[&str], base: &[TokenNode]) {
    let mut i = 0;
    while i < base.len() {
        let node = &base[i];
        if node.flatten {
            __assert_no_shadow(own, node.children);
        } else {
            let mut j = 0;
            while j < own.len() {
                if str_eq(own[j], node.path) {
                    panic!("a field of this token set has the same accessor name as a field of the set it flattens; rename one (`#[tokens(rename = \"…\")]`)");
                }
                j += 1;
            }
        }
        i += 1;
    }
}

// ---------------------------------------------------------------------------
// Catalog
// ---------------------------------------------------------------------------

/// Render a token value as the catalog displays a default (`#fff`,
/// `12px`, `0.5`).
fn display_value(value: &TokenValue) -> String {
    match value {
        TokenValue::Color(c) => c.0.clone(),
        TokenValue::Length(Length::Px(v)) => format!("{v}px"),
        TokenValue::Length(Length::Percent(v)) => format!("{v}%"),
        TokenValue::Length(Length::Auto) => "auto".to_string(),
        TokenValue::Length(Length::Full) => "full".to_string(),
        TokenValue::Length(Length::FitContent) => "fit-content".to_string(),
        TokenValue::Length(
            l @ (Length::Vw(_)
            | Length::Vh(_)
            | Length::Vmin(_)
            | Length::Vmax(_)
            | Length::Dvh(_)
            | Length::Svh(_)
            | Length::Lvh(_)),
        ) => {
            let (v, unit) = l.viewport_unit().expect("a viewport unit");
            format!("{v}{unit}")
        }
        TokenValue::Number(n) => format!("{n}"),
    }
}

fn kind_of(value: &TokenValue) -> &'static str {
    match value {
        TokenValue::Color(_) => <Color as TokenPrimitive>::KIND,
        TokenValue::Length(_) => <Length as TokenPrimitive>::KIND,
        TokenValue::Number(_) => <f32 as TokenPrimitive>::KIND,
    }
}

/// One catalog row per token of `R`: name, accessor path, first path
/// segment, kind, and the default theme's value. Ungated so the shape of
/// the rows is testable without the catalog; [`__catalog_tokens`] maps
/// them onto the catalog's entry type. A tone group lists the default
/// theme's members (`intent.primary.solid_bg`); tones an app adds at run
/// time are not known here.
#[doc(hidden)]
pub fn __catalog_rows<R: TokenTheme>() -> Vec<CatalogRow> {
    let values = default_values::<R>();
    let row = |name: &'static str, path: &'static str, value: &TokenValue| CatalogRow {
        name,
        path,
        namespace: path.split('.').next().unwrap_or(path),
        kind: kind_of(value),
        default_value: display_value(value),
        vocabulary: R::NAME,
    };
    let mut rows: Vec<CatalogRow> =
        R::NAMES.iter().zip(R::PATHS).zip(values.iter()).map(|((name, path), value)| row(name, path, value)).collect();
    if R::TONE_GROUPS > 0 {
        let defaults = default_tones::<R>();
        for (info, members) in groups::<R>().iter().zip(defaults.iter()) {
            for (key, values) in members {
                for ((leaf, leaf_path), value) in info.leaves.iter().zip(values) {
                    let path = intern(format!("{}.{key}.{leaf_path}", info.path));
                    rows.push(row(tone_name(&info.name, key, leaf), path, value));
                }
            }
        }
    }
    rows
}

/// A token as the catalog lists it — see [`__catalog_rows`].
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
pub struct CatalogRow {
    pub name: &'static str,
    pub path: &'static str,
    pub namespace: &'static str,
    pub kind: &'static str,
    pub default_value: String,
    pub vocabulary: &'static str,
}

/// The catalog entries of theme `R`, for `register_style_token_set!`.
#[cfg(feature = "catalog")]
#[doc(hidden)]
pub fn __catalog_tokens<R: TokenTheme>() -> Vec<mcp_catalog::StyleTokenEntry> {
    __catalog_rows::<R>()
        .into_iter()
        .map(|row| mcp_catalog::StyleTokenEntry {
            name: row.name,
            path: row.path,
            namespace: row.namespace,
            value_type: row.kind,
            default_value: mcp_catalog::TokenDefault::Value(Box::leak(row.default_value.into_boxed_str())),
            vocabulary: row.vocabulary,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEAF_COLOR: TokenNode =
        TokenNode { name: "", path: "", kind: Some("Color"), children: &[], flatten: false, tones: false };

    const fn leaf(name: &'static str, path: &'static str) -> TokenNode {
        TokenNode { name, path, ..LEAF_COLOR }
    }

    const SWATCH: &[TokenNode] = &[leaf("solid-bg", "solid_bg"), leaf("soft-bg", "soft_bg")];
    const TREE: &[TokenNode] = &[
        leaf("surface", "surface"),
        TokenNode { name: "accent", path: "accent", kind: None, children: SWATCH, flatten: false, tones: false },
        TokenNode { name: "danger", path: "danger", kind: None, children: SWATCH, flatten: false, tones: false },
        TokenNode { name: "intent", path: "intent", kind: None, children: SWATCH, flatten: false, tones: true },
    ];
    const FLAT: &[TokenNode] = &[
        leaf("own", "own"),
        TokenNode { name: "", path: "", kind: None, children: TREE, flatten: true, tones: false },
    ];
    const FLAT_LEN: usize = __table_len(FLAT, "", false);
    const FLAT_TABLE: ([u8; FLAT_LEN], [usize; 6]) = __table(FLAT, "", false);
    const FLAT_NAMES: [&str; 6] = __split(&FLAT_TABLE.0, &FLAT_TABLE.1);

    const NAME_LEN: usize = __table_len(TREE, "", false);
    const NAME_TABLE: ([u8; NAME_LEN], [usize; 5]) = __table(TREE, "", false);
    const NAMES: [&str; 5] = __split(&NAME_TABLE.0, &NAME_TABLE.1);

    const PATH_LEN: usize = __table_len(TREE, "app", true);
    const PATH_TABLE: ([u8; PATH_LEN], [usize; 5]) = __table(TREE, "app", true);
    const PATHS: [&str; 5] = __split(&PATH_TABLE.0, &PATH_TABLE.1);

    const PREFIXED_LEN: usize = __table_len(TREE, "app", false);
    const PREFIXED_TABLE: ([u8; PREFIXED_LEN], [usize; 5]) = __table(TREE, "app", false);
    const PREFIXED: [&str; 5] = __split(&PREFIXED_TABLE.0, &PREFIXED_TABLE.1);

    /// A shape reused under two prefixes yields two disjoint name sets,
    /// both computed at compile time.
    #[test]
    fn names_are_kebab_field_paths_and_a_reused_shape_takes_each_prefix() {
        assert_eq!(
            NAMES,
            ["surface", "accent-solid-bg", "accent-soft-bg", "danger-solid-bg", "danger-soft-bg"]
        );
    }

    #[test]
    fn paths_keep_the_accessor_spelling_and_ignore_the_prefix() {
        assert_eq!(PATHS, ["surface", "accent.solid_bg", "accent.soft_bg", "danger.solid_bg", "danger.soft_bg"]);
    }

    #[test]
    fn a_prefix_leads_every_name() {
        assert_eq!(PREFIXED[0], "app-surface");
        assert_eq!(PREFIXED[4], "app-danger-soft-bg");
    }

    /// A flattened set contributes its own names unchanged — no segment
    /// for the embedding field.
    #[test]
    fn a_flattened_set_keeps_its_own_names() {
        assert_eq!(
            FLAT_NAMES,
            ["own", "surface", "accent-solid-bg", "accent-soft-bg", "danger-solid-bg", "danger-soft-bg"]
        );
    }

    #[test]
    fn unique_names_pass_the_collision_check() {
        __assert_unique(&NAMES);
    }

    #[test]
    #[should_panic(expected = "same token name")]
    fn colliding_names_are_rejected() {
        __assert_unique(&["a-b", "c", "a-b"]);
    }

    #[test]
    fn primitives_round_trip_through_the_registry_value() {
        let c = Color("#123456".into());
        assert_eq!(Color::from_token_value(&c.clone().into_token_value()), Some(c));
        assert_eq!(Length::from_token_value(&Length::Px(4.0).into_token_value()), Some(Length::Px(4.0)));
        assert_eq!(f32::from_token_value(&0.5f32.into_token_value()), Some(0.5));
        assert_eq!(f32::from_token_value(&TokenValue::Length(Length::Auto)), None);
    }

    #[test]
    fn catalog_display_matches_the_idea_theme_spelling() {
        assert_eq!(display_value(&TokenValue::Length(Length::Px(12.0))), "12px");
        assert_eq!(display_value(&TokenValue::Color(Color("#fff".into()))), "#fff");
        assert_eq!(display_value(&TokenValue::Number(0.5)), "0.5");
    }
}
