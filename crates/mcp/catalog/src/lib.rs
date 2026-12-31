//! Framework MCP catalog.
//!
//! Defines the [`ComponentEntry`] record and the [`inventory`]
//! distributed slices that `#[component]` (and the other catalog macros)
//! populate when the `runtime-macros/catalog` feature is on. Provides
//! [`entries`] to walk every registered entry and [`dump_catalog_json`] to
//! emit the catalog as JSON on stdout (the CLI's generated catalog wrapper
//! calls it).
//!
//! See `docs/framework-mcp-spec.md` for the design. Entries carry
//! `composes` edges as bare idents; the [`resolve`] module turns those
//! into fully-qualified [`EntryRef`]s — same-module-first, then closest
//! ancestor, then workspace-wide (spec §6).

pub use inventory;

pub mod resolve;
pub use resolve::{
    BuildFromJsonError, EdgeStatus, EntityKind, EntityMatch, EntryRef, ResolvedCatalog,
    ResolvedEdge,
};

pub mod slice;
pub use slice::{CatalogSlice, LeakFromJson};

mod parts;
pub use parts::{CatalogParts, ControlsDoc};

mod primitives;
pub use primitives::{is_set_once, SET_ONCE_PROPS};
mod utilities;
mod macros;
mod states;
mod guides;
mod scopes;
mod sdks;

pub mod declarative;
pub use declarative::{
    attach_sheets, choice_types, declarative_calls, declarative_entries, declarative_fns, declarative_sheets, themes, ThemeEntry,
    call_paths, declarative_verdicts, ChoiceTypeEntry, FRAMEWORK_CHOICES, FRAMEWORK_CHOICE_DEFAULTS, DeclarativeCallsEntry, DeclarativeEntry, DeclarativeFnArg, DeclarativeFnEntry, RESOLVED_CALL,
    DeclarativeReason, DeclarativeSheetEntry, DeclarativeVerdict, Verdict, VerdictReason,
};

/// A single composition edge emitted by `#[component]` when it walked
/// the function body. `name` is the bare ident as written at the call
/// site — proc-macros run before name resolution, so the runtime is
/// responsible for resolving these to fully-qualified `ComponentEntry`
/// references (see [`resolve`], spec §6).
///
/// `line` is the source line of the ident *within the same file as
/// the parent entry* — the parent's `file` field plus this `line` is
/// enough to locate the edge in the user's editor.
#[derive(Debug)]
pub struct EdgeRef {
    pub name: &'static str,
    pub line: u32,
}

/// One parameter of a `#[component]` function's signature, as
/// extracted by the proc-macro at definition time.
///
/// Records the surface-level info available directly from
/// `syn::Signature`: parameter name and pretty-printed type. Per-field
/// information about a props struct (when the signature is
/// `fn foo(props: &FooProps)`) comes from `#[derive(IdealystSchema)]`: a
/// single-struct signature surfaces as one `ParamSpec` whose `type_str`
/// names the struct, and consumers cross-reference that struct's own
/// [`PropsSchemaEntry`]. When the parameters are the props themselves, the
/// macro registers the `<Name>Props` struct it generates, and that holds
/// their docs.
///
/// `type_str` is `quote!`-stringified, so a borrow shows as `"& Foo"`
/// (space between `&` and the type) — the catalog is for tooling /
/// AI consumption, which normalize trivially.
#[derive(Debug)]
pub struct ParamSpec {
    pub name: &'static str,
    pub type_str: &'static str,
    /// Last path segment of the type, with reference / lifetime /
    /// generic wrappers stripped. `&PlanetProps` → `"PlanetProps"`,
    /// `&'a Foo<T>` → `"Foo"`. Empty when the type isn't a path
    /// (tuples, primitives, function types, …). The MCP runtime
    /// uses this to join against [`PropsSchemaEntry`] when
    /// expanding a component's prop fields.
    pub type_short_name: &'static str,
}

/// One field of a props struct, captured by
/// `#[derive(IdealystSchema)]`. Each named field of the derived
/// struct becomes one of these.
#[derive(Debug)]
pub struct PropFieldSpec {
    pub name: &'static str,
    pub type_str: &'static str,
    /// Joined `///` doc comments on the field.
    pub doc: &'static str,
    /// Free-form constraint hint from `#[schema(constraint = "...")]`.
    /// Empty when the attribute is absent.
    pub constraint: &'static str,
}

/// A whole props struct's schema. `inventory::submit!`'d by the
/// `#[derive(IdealystSchema)]` macro, and by `#[component]` for the struct
/// it generates from inline props. `short_name` is the struct's bare ident;
/// `module_path` is `module_path!()` at the derive site.
#[derive(Debug)]
pub struct PropsSchemaEntry {
    pub short_name: &'static str,
    pub module_path: &'static str,
    pub fields: &'static [PropFieldSpec],
}

/// The crate a catalog entry originated in — the first segment of its
/// `module_path`.
///
/// This is the catalog's notion of provenance. One extractor can link
/// several projects (see the CLI's catalog wrapper), so a single catalog
/// routinely spans multiple apps plus their shared component libraries;
/// this is what tells them apart, and what the MCP `app` filter matches
/// against. Derived rather than stored: `module_path` already carries it,
/// so nothing extra has to cross the wire.
///
/// ```
/// # use mcp_catalog::origin_crate;
/// assert_eq!(origin_crate("crewforge_main::screens::crew"), "crewforge_main");
/// assert_eq!(origin_crate("solo"), "solo");
/// ```
pub fn origin_crate(module_path: &str) -> &str {
    module_path
        .split("::")
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(module_path)
}

/// A component the `#[component]` proc-macro registered at compile time.
/// Fields are all `&'static str` so the entry can live in a linker
/// section without any heap allocation. `line` is a `u32` because
/// `line!()` returns that.
#[derive(Debug)]
pub struct ComponentEntry {
    /// The component function's bare identifier — e.g. `"planet"`.
    pub name: &'static str,
    /// `module_path!()` at the registration site.
    pub module_path: &'static str,
    /// `file!()` at the registration site.
    pub file: &'static str,
    /// `line!()` at the registration site.
    pub line: u32,
    /// Concatenated `///` doc comments on the function, or the empty
    /// string when none. Newlines preserved.
    pub docs: &'static str,
    /// Components this one composes — every ident captured from
    /// `ui!` / `jsx!` invocations in the function body, in source
    /// order. Bare names; unresolved. See spec §3.2 / §6.
    pub composes: &'static [EdgeRef],
    /// Function parameters in declaration order. Empty for zero-arg
    /// components. See [`ParamSpec`].
    pub params: &'static [ParamSpec],
}

/// What a [`PreviewEntry`] renders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PreviewKind {
    /// A `#[component]`: the symbol is a
    /// `fn() -> runtime_core::previews::Preview`.
    Component,
    /// A zero-argument `recipe!`: the symbol is a `fn() -> Element`.
    Recipe,
}

impl PreviewKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PreviewKind::Component => "component",
            PreviewKind::Recipe => "recipe",
        }
    }
}

/// The exported symbol of a docs preview, registered by `#[component]` /
/// `recipe!` only in a build with `runtime-core/previews` (`idealyst
/// docs`). Keyed to its [`ComponentEntry`] or [`RecipeEntry`] by
/// `(module_path, name)`; the catalog document writes it as that entry's
/// `"preview"` key ([`CatalogParts::to_json`]), and
/// [`ResolvedCatalog::component_preview`] / [`ResolvedCatalog::recipe_preview`]
/// look it up.
///
/// A registration of its own, not a field on the entries: the entries are
/// built by struct literal in macro output, so a field there would break
/// every macro crate older or newer than the catalog.
#[derive(Debug)]
pub struct PreviewEntry {
    pub kind: PreviewKind,
    /// `module_path!()` of the component or recipe.
    pub module_path: &'static str,
    /// The component's or recipe's name, as its entry records it.
    pub name: &'static str,
    /// The exported (`#[no_mangle]`) symbol `idealyst docs` links.
    pub symbol: &'static str,
}

/// A component's preview controls as data, registered by `#[component]`
/// beside its [`PreviewEntry`] in a `previews` build: one object per
/// controlled prop, `{name, type, control, initial, default, children}`
/// (the `runtime_core::previews::FieldSpec` fields, the control and its
/// values in the preview layer's own JSON shape). Written as the
/// component's `"controls"` key ([`CatalogParts::to_json`]) and read with
/// [`ResolvedCatalog::component_controls`]: what a design model validates
/// prop values against without linking the component.
///
/// A registration of its own for the reason [`PreviewEntry`] is. The
/// controls are JSON text from a function rather than data, because they
/// are read off the props type at run time, in a reactive scope.
#[derive(Debug)]
pub struct PreviewControlsEntry {
    /// `module_path!()` of the component.
    pub module_path: &'static str,
    /// The component's name, as its entry records it.
    pub name: &'static str,
    /// The controls, as a JSON array.
    pub controls: fn() -> String,
}

/// A `#[component]` the author tagged `external` — i.e. it should be
/// emitted as a framework-agnostic Web Component by `idealyst export`.
///
/// Registered only when the `catalog` feature is on (the export
/// pipeline builds the project with that feature, exactly like
/// `idealyst docs` / `idealyst mcp`). The prop *fields* themselves are
/// NOT duplicated here — they come from the component's props struct
/// via [`PropsSchemaEntry`] (which `#[derive(IdealystSchema)]` emits);
/// join on [`props_short_name`](Self::props_short_name).
#[derive(Debug)]
pub struct ExternalEntry {
    /// The component function's bare identifier — e.g. `"Greeter"`.
    pub name: &'static str,
    /// `module_path!()` at the registration site.
    pub module_path: &'static str,
    /// Short name of the component's props struct (`"GreeterProps"`) —
    /// the join key to [`PropsSchemaEntry`]/[`TypeEntry`] for the prop
    /// fields. Empty for a zero-prop component.
    pub props_short_name: &'static str,
    /// The custom-element tag the export emits, e.g. `"idl-greeter"`.
    /// Defaults to `idl-<kebab(name)>`; overridable via
    /// `#[component(external(tag = "..."))]`.
    pub tag: &'static str,
}

inventory::collect!(ComponentEntry);
inventory::collect!(ExternalEntry);
inventory::collect!(PropsSchemaEntry);
inventory::collect!(ToolEntry);
inventory::collect!(PrimitiveEntry);
inventory::collect!(UtilityEntry);
inventory::collect!(MacroEntry);
inventory::collect!(StateEntry);
inventory::collect!(StyleTokenEntry);
inventory::collect!(StyleTokenSetEntry);
inventory::collect!(StylesheetEntry);
inventory::collect!(ComponentStylesEntry);
inventory::collect!(StylePropertySetEntry);
inventory::collect!(GuideEntry);
inventory::collect!(MethodEntry);
inventory::collect!(AnimationEntry);
inventory::collect!(TypeEntry);
inventory::collect!(ValueEntry);
inventory::collect!(RecipeEntry);
inventory::collect!(PreviewEntry);
inventory::collect!(PreviewControlsEntry);
inventory::collect!(ScopeEntry);
inventory::collect!(SdkEntry);
inventory::collect!(IconSetEntry);

/// A built-in framework primitive — the leaf nodes of the `ui!` /
/// `jsx!` grammar (`View`, `Text`, `Button`, `ScrollView`, ...).
///
/// **Locked**: only `mcp-catalog`'s own `primitives.rs` table can
/// construct one. The `_seal` field is private, so external crates
/// can't write `PrimitiveEntry { name: ..., _seal: () }` — `#[non_exhaustive]`
/// further blocks struct-literal construction at any call site. The
/// open extension point for third-party "primitive-like" things is a
/// payload handler on the scene `Registry`, not this slice.
///
/// Read-only consumption: every metadata field is `pub`, so callers
/// iterate the inventory slice and project entries normally.
#[derive(Debug)]
#[non_exhaustive]
pub struct PrimitiveEntry {
    /// snake_case identifier — the stable catalog key for this
    /// primitive (the snake_case form of the `pascal_name` tag).
    /// Stable across versions.
    pub name: &'static str,
    /// PascalCase tag — what authors actually type inside `ui!` /
    /// `jsx!`. Mirrors the variant ident on `Element`.
    pub pascal_name: &'static str,
    /// Concatenated `///` doc comments describing the primitive.
    /// Same shape/empty-string rules as [`ComponentEntry::docs`].
    pub docs: &'static str,
    /// Author-facing prop slots — name, type-string, doc, optional
    /// constraint hint. Reuses [`PropFieldSpec`] for symmetry with
    /// `#[derive(IdealystSchema)]` consumers.
    pub props: &'static [PropFieldSpec],
    /// Broad classification for catalog grouping. Not part of the
    /// resolver / runtime — purely for organizing MCP/doc-site
    /// output.
    pub category: PrimitiveCategory,
    /// Backends that fully support this primitive. The MCP server
    /// uses this to warn (not block) when a composes graph mixes
    /// primitives with the targeted backend's support set. Use
    /// `"all"` as a shorthand entry when every backend supports it.
    pub backends: &'static [&'static str],
    #[doc(hidden)]
    pub _seal: (),
}

/// Broad classification for [`PrimitiveEntry`]. Purely organizational
/// — not consulted by the renderer or resolver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimitiveCategory {
    /// Layout/structure: `View`, `ScrollView`, ...
    Structural,
    /// User input: `Button`, `TextInput`, `Toggle`, `Slider`, ...
    Input,
    /// Display-only: `Text`, `Image`, `Icon`, `ActivityIndicator`, ...
    Display,
    /// Media: `Video`, ...
    Media,
    /// Control flow: `When`, `Switch`, `Repeat`, ...
    ControlFlow,
    /// Composition / overlay: `Portal`, `Presence`, `Link`, `Overlay`, ...
    Composition,
    /// Advanced / framework-internal escape hatch: `External`,
    /// `Graphics`, `Virtualizer`.
    Advanced,
}

impl PrimitiveCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Structural => "structural",
            Self::Input => "input",
            Self::Display => "display",
            Self::Media => "media",
            Self::ControlFlow => "control-flow",
            Self::Composition => "composition",
            Self::Advanced => "advanced",
        }
    }
}

/// A framework-defined utility surface — a free function in
/// `runtime_core` (or a sibling) that authors call from regular
/// Rust code (not inside `ui!`). Distinct from [`ToolEntry`]
/// (`#[idealyst_tool]`): tools are MCP-callable at chat-time;
/// utilities are author-time API documentation.
///
/// **Locked** — same `_seal: ()` pattern as [`PrimitiveEntry`].
/// Third parties wanting to expose chat-callable helpers use
/// `#[idealyst_tool]`.
#[derive(Debug)]
#[non_exhaustive]
pub struct UtilityEntry {
    pub name: &'static str,
    pub module_path: &'static str,
    pub docs: &'static str,
    pub params: &'static [ParamSpec],
    /// `quote!`-stringified return type, e.g. `"Platform"` or
    /// `"Option<Rgba>"`.
    pub return_type: &'static str,
    /// Last path segment of the return type — joins to
    /// [`TypeEntry::short_name`] so consumers can inline variant
    /// docs for enum returns.
    pub return_type_short: &'static str,
    pub category: UtilityCategory,
    /// Insertable call shape in LSP snippet syntax (`${1:name}`
    /// placeholders, `$0` final cursor, `\t` for one indent level) —
    /// `"let ${1:name} = signal(${2:value});"`. Editor completion
    /// inserts it verbatim; an agent reads it as the canonical call
    /// with the arguments an author has to supply marked. Empty when
    /// the bare `name()` call is the whole story.
    pub snippet: &'static str,
    #[doc(hidden)]
    pub _seal: (),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UtilityCategory {
    Platform,
    Color,
    Time,
    Theme,
    Layout,
    Math,
    /// Reactive-surface functions (`signal(value)`, `memo(move || …)`) —
    /// plain fns, so they live here rather than in the macros table.
    Reactive,
}

impl UtilityCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Platform => "platform",
            Self::Color => "color",
            Self::Time => "time",
            Self::Theme => "theme",
            Self::Layout => "layout",
            Self::Math => "math",
            Self::Reactive => "reactive",
        }
    }
}

/// A framework authoring macro — `effect!`, `ui!`,
/// `#[component]`, `stylesheet!`, etc. These are the *verbs* of
/// writing an idealyst app: the `macro_rules!` and proc-macros an
/// author types directly, as opposed to the [`UtilityEntry`] free
/// functions they call. The slice exists because the original macro
/// surface was undocumented in the catalog — agents reached for the
/// lower-level primitive (`Effect::new`) because nothing told them
/// `effect!` existed or what it expanded to.
///
/// **Locked** — same `_seal: ()` pattern as [`PrimitiveEntry`]. The
/// macro surface ships with the framework version; third-party crates
/// extend behavior through `#[idealyst_tool]` / a scene-registry
/// payload handler, not by registering new entries here.
#[derive(Debug)]
#[non_exhaustive]
pub struct MacroEntry {
    /// Bare identifier with no `!` / `#[…]` decoration — `"effect"`,
    /// `"ui"`, `"component"`. Doubles as the `describe(kind: "macro")` lookup
    /// key.
    pub name: &'static str,
    /// Canonical call syntax as an author writes it: `"effect!({ … })"`,
    /// `"ui! { … }"`, `"#[component]"`, `"#[derive(IdealystSchema)]"`.
    /// Carries the `!` / attribute shape the bare `name` drops.
    pub invocation: &'static str,
    pub kind: MacroKind,
    /// Path an app imports the macro from — `"idealyst"` for everything
    /// the facade re-exports (the `macro_rules!` set and the
    /// proc-macros), `"runtime_vocabulary"` for the few that only that
    /// crate exports.
    pub module_path: &'static str,
    pub docs: &'static str,
    /// One-line sketch of what the macro expands to, so a reader sees
    /// the primitive underneath — e.g. `effect!` →
    /// `"Effect::scoped(move || { … });"`. Empty when the
    /// expansion is codegen too large to usefully summarize (`ui!`,
    /// `jsx!`, `stylesheet!`).
    pub expansion: &'static str,
    /// Insertable invocation in LSP snippet syntax (see
    /// [`UtilityEntry::snippet`]) — `"effect!({\n\t$0\n});"`. Empty for
    /// an attribute or derive that is complete as written and for a
    /// catalog-only macro no author types by hand.
    pub snippet: &'static str,
    #[doc(hidden)]
    pub _seal: (),
}

/// Classification for [`MacroEntry`] — the role a macro plays in
/// authoring. Mirrors the `as_str()` lowercase tags used in the
/// catalog JSON and the `list(kind: "macro")` filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacroKind {
    /// State + reactivity: `effect!`, `rx!`. (Signal creation
    /// and memoization are the plain `signal(…)` / `memo(…)` functions —
    /// [`UtilityEntry`]s, not macros.)
    Reactive,
    /// Element-tree construction: `ui!`, `jsx!`, `lazy!` (deprecated),
    /// `node_ref!`.
    Markup,
    /// Motion: `animated!`, `timeline!`.
    Animation,
    /// Typed styles and fonts: `stylesheet!`, `typeface!` / `face!`.
    Styling,
    /// Component declaration: `#[component]`, `#[lazy_component]`,
    /// `#[host_fn]`.
    Component,
    /// Documentation, introspection and test tooling: `recipe!`,
    /// `doc_scope!`, `#[derive(IdealystSchema)]`, `#[idealyst_tool]`,
    /// `#[robot_fn]`, `robot_only!` / `robot_select!`, the `log_*!` macros.
    Catalog,
}

impl MacroKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Reactive => "reactive",
            Self::Markup => "markup",
            Self::Animation => "animation",
            Self::Styling => "styling",
            Self::Component => "component",
            Self::Catalog => "catalog",
        }
    }
}

/// How a [`StyleTokenEntry`] carries its base value.
///
/// Two forms because the entry has two origins. A **live** registration
/// points at the accessor itself, so the catalog displays exactly what
/// the accessor emits as its fallback — a literal there would be a
/// second copy free to drift, the very failure the token vocabulary
/// exists to end. It must also be a plain `fn` pointer, since
/// `inventory::submit!` builds a `static` and a capturing closure isn't
/// const-constructible.
///
/// A catalog **rehydrated from JSON** (what the MCP server serves) has
/// only the already-rendered string, and no accessor to call.
#[derive(Debug, Clone, Copy)]
pub enum TokenDefault {
    /// Live registration: call the vocabulary's accessor.
    Resolver(fn() -> String),
    /// Rehydrated from catalog JSON.
    Value(&'static str),
}

impl TokenDefault {
    /// The rendered base value, whichever form backs it.
    pub fn get(&self) -> String {
        match self {
            TokenDefault::Resolver(f) => f(),
            TokenDefault::Value(v) => (*v).to_string(),
        }
    }
}

/// One theme token, as an author reaches it from a `stylesheet!`.
///
/// A design system registers its whole token vocabulary here, so
/// tooling can offer the token set **as data** rather than guessing at
/// it: the VS Code extension completes `t.spacing.│` from this slice,
/// and `list(kind: "token")` / `describe(kind: "token")` answer the same question over
/// MCP.
///
/// Registration rides the same macro that generates the accessor (see
/// `idea_theme::tokens`), so an entry can't describe a token the
/// vocabulary doesn't have, and a new token can't ship uncatalogued.
///
/// **Open** — any crate defining a `TokenVocabulary` submits its own
/// entries, so there is deliberately no `_seal`/`#[non_exhaustive]`
/// lock here. Unlike [`StateEntry`], this set is not fixed by the
/// cross-platform contract; a design system owns its token names.
#[derive(Debug)]
pub struct StyleTokenEntry {
    /// The registry key the token installs and resolves under —
    /// `spacing-md`, `intent-primary-solid-bg`. What a hand-written
    /// `Tokenized::token(name, …)` would pass.
    pub name: &'static str,
    /// The accessor path relative to the block binding, without the
    /// binding itself — `spacing.md`, `intent.primary.solid_bg`. Held
    /// separately from `name` because the completion inserts THIS while
    /// the user is reasoning about `name`.
    pub path: &'static str,
    /// First path segment (`color`, `intent`, `spacing`, `radius`,
    /// `typography`) — the grouping a completion offers first.
    pub namespace: &'static str,
    /// The `Tokenized<T>` payload: `"Color"` or `"Length"`. Decides
    /// which properties the token is valid on.
    pub value_type: &'static str,
    /// The vocabulary's base value for display (`#ffffff`, `12px`) —
    /// the token's fallback before a theme installs, shown in completion
    /// so the author sees what they're picking without leaving the
    /// editor. See [`TokenDefault`].
    pub default_value: TokenDefault,
    /// Type that names this vocabulary in a sheet's `<…>` slot
    /// (`IdeaThemeRef`), so tooling can tell which sheets the token
    /// applies to when more than one vocabulary is registered.
    pub vocabulary: &'static str,
}

/// A whole token vocabulary registered as one set — what
/// `#[derive(Tokens)]` emits for a theme (`runtime_vocabulary::tokens`).
///
/// A derived theme cannot submit one [`StyleTokenEntry`] per token: its
/// token names are computed by const evaluation over nested shapes that
/// live in other derives' expansions, so no single expansion can spell
/// them out. It registers this instead, and [`style_tokens`] expands every
/// set into ordinary entries — consumers see one flat token slice either
/// way. Expanded entries carry [`TokenDefault::Value`]: `tokens` already
/// rendered the default from the theme's default instance.
#[derive(Debug)]
pub struct StyleTokenSetEntry {
    /// The theme type that names the vocabulary in a sheet's `<…>` slot.
    pub vocabulary: &'static str,
    /// Produces the set's entries. Called once per process, on the first
    /// [`style_tokens`] iteration.
    pub tokens: fn() -> Vec<StyleTokenEntry>,
}

/// One variant axis of a `stylesheet!`: its values as the sheet's arms
/// name them, and the one a call site gets when it picks none.
#[derive(Debug)]
pub struct StyleAxisSpec {
    /// The axis as written (`size`).
    pub name: &'static str,
    /// The type a call site picks a value through (`CardSize`), defined
    /// beside the sheet. A value is its PascalCase key (`CardSize::Small`).
    pub type_name: &'static str,
    /// Each value's key, as its arm is named (`small`).
    pub values: &'static [&'static str],
    /// The `#[default]` value's key; empty when the axis has none.
    pub default: &'static str,
}

/// An `override name: Type` line of a `stylesheet!`: a value the call
/// site passes through the builder's setter of that name.
#[derive(Debug)]
pub struct StyleOverrideSpec {
    pub name: &'static str,
    /// The type as written, `quote!`-stringified.
    pub type_str: &'static str,
}

/// A `stylesheet!` declaration, registered by the macro.
///
/// What a design model's primitive node references by name (its
/// `{"sheet": …}`): the check confirms the sheet exists and is written
/// over the app's token vocabulary, and the codegen writes it as its
/// builder (`Card()`, `Card().size(CardSize::Small)`) imported from
/// `module_path`. The slots of a `component_styles!` are not sheets of
/// their own and are not listed here.
#[derive(Debug)]
pub struct StylesheetEntry {
    /// The builder's name (`Card`): `Card()` builds the sheet, and
    /// `card_style()` is its cached `Rc<StyleSheet>`.
    pub name: &'static str,
    pub module_path: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub docs: &'static str,
    /// The token vocabulary in the sheet's `<…>`, by its last path segment
    /// (`IdeaThemeRef`): the name [`StyleTokenEntry::vocabulary`] records.
    /// Empty for `<()>`, a sheet that reads no tokens.
    pub vocabulary: &'static str,
    pub axes: &'static [StyleAxisSpec],
    pub overrides: &'static [StyleOverrideSpec],
    /// The interaction states it styles (`hovered`, `pressed`, …).
    pub states: &'static [&'static str],
    /// Every `StyleRules` property the sheet sets in any block, shorthands
    /// expanded (`padding` → `padding_top`, …), sorted.
    pub properties: &'static [&'static str],
}

/// One slot of a `component_styles!`: a styled section of a component
/// (a field's `input`, a button's `root`).
#[derive(Debug)]
pub struct StyleSlotSpec {
    pub name: &'static str,
    pub docs: &'static str,
    /// The axes the slot has arms for, in declaration order.
    pub axes: &'static [&'static str],
    /// The interaction states the slot styles.
    pub states: &'static [&'static str],
    /// Every `StyleRules` property the slot's sheet sets, shorthands
    /// expanded, sorted: what it draws. A per-instance override may set
    /// any property ([`StylePropertyEntry`]); these are the ones the
    /// component itself decided.
    pub properties: &'static [&'static str],
}

/// A `component_styles!` declaration: a component's restyle slots,
/// registered by the macro.
///
/// What a design model's `restyle` entry (`{"root": {"padding_top":
/// {"token": …}}}`) is checked against and spelled from: the slot must be
/// one of [`slots`](Self::slots), the property a [`StylePropertyEntry`]
/// whose kind the token's [`StyleTokenEntry::value_type`] matches, and
/// the code is `styles = FieldSlotStyles::default().input(…)`. A
/// component's own declaration is found from its props with
/// [`ResolvedCatalog::component_styles_of`](crate::ResolvedCatalog::component_styles_of).
#[derive(Debug)]
pub struct ComponentStylesEntry {
    /// The declaration's name (`Field`).
    pub name: &'static str,
    pub module_path: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub docs: &'static str,
    /// The token vocabulary its slots are written over, as
    /// [`StylesheetEntry::vocabulary`] records it.
    pub vocabulary: &'static str,
    /// The registry key (`FieldStyles`): `#[props(styles = FieldStyles)]`,
    /// `FieldStyles::restyle(…)`.
    pub styles: &'static str,
    /// The per-instance override set (`FieldSlotStyles`), the type of the
    /// `styles` prop it adds: one setter per slot.
    pub slot_styles: &'static str,
    /// The component's axes, every slot's merged (`type_name` is the
    /// key type, `FieldAppearance`).
    pub axes: &'static [StyleAxisSpec],
    pub slots: &'static [StyleSlotSpec],
}

/// A `StyleRules` property and the kind of value it takes: `Color`,
/// `Length` or `Number` for the token-typed ones (a theme token of that
/// [`StyleTokenEntry::value_type`] fits), `Number` / `Bool` for a plain
/// value, otherwise the value type's name (`FlexDirection`). Read off the
/// field types by `runtime_shared::style_properties`, which registers them
/// as one [`StylePropertySetEntry`].
#[derive(Debug)]
pub struct StylePropertyEntry {
    pub name: &'static str,
    pub value_type: &'static str,
}

/// Every [`StylePropertyEntry`] as one registration: the kinds are
/// computed from the field types at run time, so no literal can carry
/// them. [`style_properties`] expands it.
#[derive(Debug)]
pub struct StylePropertySetEntry {
    pub properties: fn() -> Vec<(&'static str, String)>,
}

/// A framework-defined interaction state — `hovered`, `pressed`,
/// `focused`, `disabled`. These are the four well-known states the
/// `stylesheet!` macro accepts in `state foo(theme) { … }` arms
/// (see [`runtime_macros::stylesheet`]).
///
/// **Locked** — the four states are fixed by the cross-platform
/// contract; new ones would silently never activate on every
/// backend that didn't learn about them. Same `_seal` pattern.
#[derive(Debug)]
#[non_exhaustive]
pub struct StateEntry {
    pub name: &'static str,
    pub docs: &'static str,
    /// Whether this state fires on every backend. `hovered` is
    /// mobile-silent (no pointer); `focused` is desktop/web only
    /// for keyboard-driven UIs.
    pub backends: &'static [&'static str],
    #[doc(hidden)]
    pub _seal: (),
}

/// A bundled framework usage guide — a markdown document shipped
/// inside the catalog so any MCP client gets the framework's
/// official authoring docs without an external download.
///
/// **Locked** — guides ship with the framework version. The user
/// extension point for project-level docs is the project's own
/// MCP layer / README, not this slice. Same `_seal` pattern.
#[derive(Debug)]
#[non_exhaustive]
pub struct GuideEntry {
    /// URL-safe slug; doubles as the lookup key. Mirrors the
    /// markdown filename in `crates/mcp/catalog/guides/<slug>.md`.
    pub slug: &'static str,
    pub title: &'static str,
    /// Display ordering for table-of-contents — lowest first.
    pub order: u32,
    /// Free-form classification tags surfaced through the MCP server's
    /// `list(kind: "guide")` and `search` tools.
    pub tags: &'static [&'static str],
    /// Raw markdown body — `include_str!`'d at build time. Cross-
    /// references between guides / catalog entries use the
    /// `[[name]]` convention (resolved by the MCP server at read
    /// time).
    pub body: &'static str,
    #[doc(hidden)]
    pub _seal: (),
}

/// An imperative method exposed on a `#[component]`'s handle —
/// captured from the component's `#[method] fn name(...) { ... }` declarations
/// block (see [`runtime_macros::methods_block`]). Methods are
/// open: any user component author can declare them.
#[derive(Debug)]
pub struct MethodEntry {
    /// The component the method belongs to. Same identity convention
    /// as [`ComponentEntry`] — `(module_path, name)`. Joining
    /// `MethodEntry` records by `(parent_module_path, parent_name)`
    /// yields the method list for one component.
    pub parent_module_path: &'static str,
    pub parent_name: &'static str,
    /// Method ident as written on the `#[method]` fn.
    pub name: &'static str,
    pub docs: &'static str,
    /// Method params (after `&self`), in declaration order.
    pub params: &'static [ParamSpec],
    /// Pretty-printed return type; empty for `()`. v1 of
    /// `#[method]` forbids return types so this is always `""`
    /// today, but the field is present so a future relax is
    /// schema-compatible.
    pub return_type: &'static str,
}

/// An [`AnimatedValue<T>`]-backed animation declared in a
/// `#[component]` body — captured by the macro's walker when it
/// finds `animated!(…)` calls in the function body.
///
/// Open slice — every component author can declare animations.
/// Drift between body and catalog is tolerated: the walker is
/// best-effort and silently ignores expressions it can't parse.
#[derive(Debug)]
pub struct AnimationEntry {
    pub parent_module_path: &'static str,
    pub parent_name: &'static str,
    /// Local binding name from `let <name> = animated!(...);`.
    /// Empty when the `animated!` call wasn't bound to a `let`
    /// (e.g. an inline expression) — those still get a record so
    /// the catalog reflects every animation, but with no name to
    /// hang docs off.
    pub binding: &'static str,
    /// `quote!`-stringified initial-value expression — e.g.
    /// `"0.0_f32"` or `"(0.0_f32 , 0.0_f32 , 0.0_f32 , 1.0_f32)"`.
    /// Free-form; not parsed, just surfaced to consumers.
    pub initial: &'static str,
    /// Source line of the `animated!` call within the parent's
    /// file. 0 on stable when `span-locations` doesn't fire.
    pub line: u32,
}

/// A usage **recipe** — a compile-checked example, captured by the
/// `recipe!(Target, fn ...)` macro. The recipe's fn is real code built
/// against the target's live API, so if it changes and the recipe isn't
/// updated it FAILS TO COMPILE (whenever the catalog is built). That
/// makes recipes self-verifying docs + trustworthy LLM context: "here is
/// how to use this", proven to still type-check.
///
/// The target is **any** documentable entity — a component, a utility, a
/// free function, a type — not just a component (see
/// `docs/catalog-scopes-spec.md` §6). Consumers join a recipe to an
/// entity by name via [`ResolvedCatalog::recipes_for`].
///
/// Open slice — anyone can write recipes for anything, anywhere (the
/// macro is location-agnostic and emits nothing without the `catalog`
/// feature, so recipes cost zero in production).
#[derive(Debug)]
pub struct RecipeEntry {
    /// The recipe fn's name, e.g. `"select_basic"`.
    pub name: &'static str,
    /// The entity this recipe primarily demonstrates — the `recipe!`
    /// first argument's last path segment, e.g. `"Select"` or
    /// `"parse_color"`. May name a component, utility, function, or type.
    pub target: &'static str,
    /// `module_path!()` at the recipe site.
    pub module_path: &'static str,
    /// `file!()` at the recipe site.
    pub file: &'static str,
    /// `line!()` at the recipe site.
    pub line: u32,
    /// Concatenated `///` docs on the recipe fn — prose context for
    /// humans and the LLM. Empty when undocumented.
    pub docs: &'static str,
    /// The recipe's source code (the whole fn), formatted for display.
    /// This is the copy-pasteable, compile-verified example shown in
    /// docs and handed to the LLM.
    pub source: &'static str,
    /// Every component the recipe's `ui!` / `jsx!` body references (the
    /// composes walk). Lets `describe(kind: "component")` surface recipes that
    /// merely *use* a component, not just the primary one.
    pub uses: &'static [&'static str],
}

/// A documentation **scope** — a flat label that groups documentable
/// entities (components, utilities, …), declared with the `doc_scope!`
/// item macro. Every entity is assigned to the nearest enclosing scope
/// by module proximity (see [`ResolvedCatalog::scope_for`]).
///
/// Scopes are **flat** — there is no parent/child hierarchy. Granularity
/// comes from module nesting (a scope at `crate::ui::inputs` is "nearer"
/// than one at `crate::ui`), not from an explicit tree. Open slice: any
/// crate declares its own scopes. Identity is the
/// [`slug`](ScopeEntry::slug), *independent of module location* so
/// moving/renaming a module never reorganizes the catalog or breaks
/// saved references. See `docs/catalog-scopes-spec.md` §4.1.
#[derive(Debug)]
pub struct ScopeEntry {
    /// Stable, location-independent identity + lookup key. Defaults to
    /// the `doc_scope!` marker ident (lowercased); overridable via
    /// `slug = "..."`.
    pub slug: &'static str,
    /// Human-facing title for tables-of-contents / doc headings.
    pub title: &'static str,
    /// Prose describing the scope. Empty when none was given.
    pub docs: &'static str,
    /// `module_path!()` at the declaration site — drives the ambient
    /// proximity join in [`ResolvedCatalog::scope_for`]. NOT the
    /// identity (that's [`slug`](ScopeEntry::slug)).
    pub module_path: &'static str,
    /// Display ordering — lowest first.
    pub order: u32,
}

/// An opt-in **SDK crate** — a peripheral capability that ships outside
/// `runtime-core` (networking, persistence, camera, the component
/// library, …) and that an author adds to `Cargo.toml` as a dependency.
///
/// These are invisible to the component/primitive/utility slices because
/// they expose plain Rust functions and types (`net::Client`,
/// `storage::platform_storage()`) or scene-registry extension
/// primitives, not `#[component]`s the inventory walker can see. This slice is the
/// discovery surface an agent uses to learn "which crate makes a network
/// request / persists data / renders a map" — backed by the
/// [`sdks`](crate::sdks) guide for the prose.
///
/// **Locked** — same `_seal: ()` pattern as [`PrimitiveEntry`]. The SDK
/// roster ships with the framework version; a third-party crate that
/// wants to be discoverable documents itself, it doesn't register here.
#[derive(Debug)]
#[non_exhaustive]
pub struct SdkEntry {
    /// Crate name as written in `Cargo.toml` (no `idealyst-` prefix) —
    /// `"net"`, `"storage"`, `"idea-ui"`. Doubles as the `describe(kind: "sdk")`
    /// lookup key.
    pub name: &'static str,
    /// One-line summary of what the crate gives you.
    pub summary: &'static str,
    /// The `Cargo.toml` dependency line to add — e.g.
    /// `"net = { workspace = true }"`. A copy-pasteable starting point;
    /// the source (git/rev/path) mirrors the project's `runtime-core`
    /// line.
    pub dep_line: &'static str,
    /// Broad classification for grouping in `list(kind: "sdk")`.
    pub category: SdkCategory,
    /// Whether the crate's surface is plain functions/types (`Api`) or a
    /// `ui!` primitive backed by a scene-registry payload handler
    /// (`External` — the variant name is the catalog JSON's wire value
    /// and predates the scene registry).
    pub kind: SdkKind,
    /// Slug of the guide (this slice's prose home) for cross-reference.
    /// Defaults to `"sdks"`; entries with a dedicated guide override it
    /// (e.g. the navigator crates point at `"navigation"`). `describe(kind: "sdk")`
    /// surfaces this so an agent lands on the guide that documents the
    /// crate's actual API shape.
    pub guide: &'static str,
    #[doc(hidden)]
    pub _seal: (),
}

/// Broad classification for [`SdkEntry`] — the capability area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkCategory {
    /// HTTP / sockets / server relay / persistence: `net`, `server`,
    /// `storage`, `credentials`, `files`, `file-export`, `i18n`.
    Data,
    /// Capture / playback / drawing: `camera`, `microphone`,
    /// `screen-recorder`, `media-writer`, `media-stream`, `video`,
    /// `canvas`.
    Media,
    /// UI components / extension primitives: `idea-ui`,
    /// `idea-theme`, `icons-lucide`, `webview`, `maps`, `svg`,
    /// `markdown`, `codeblock`, `table`, `form`, `toolbar`, `menu`.
    Ui,
    /// Device / platform-integration capabilities that don't fit the
    /// above: `biometrics`, `permissions`, `notifications`, `clipboard`,
    /// `location`, `share`, `deep-link`, `connectivity`, `haptics`,
    /// `keep-awake`, `nfc`, `datetime`, plus
    /// the gesture handles `pan` / `zoom`.
    Device,
    /// Server-tier crates that run ONLY in the server binary (never the
    /// wasm/native client): `cache`, `pubsub`, `jobs`, `email`,
    /// `idealyst-config`, `server-kit`. Apps depend on them as OPTIONAL
    /// deps enabled by their `server` feature.
    Server,
}

impl SdkCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Data => "data",
            Self::Media => "media",
            Self::Ui => "ui",
            Self::Device => "device",
            Self::Server => "server",
        }
    }
}

/// Whether an [`SdkEntry`]'s surface is plain API or a `ui!` primitive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SdkKind {
    /// Plain Rust functions/types called outside `ui!` (`net::Client`).
    Api,
    /// A `ui!` primitive backed by a scene-registry payload handler.
    /// (Name kept: it is the catalog JSON's wire value.)
    External,
}

impl SdkKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::External => "external",
        }
    }
}

/// One icon within an [`IconSetEntry`] — the pair an author needs to go
/// from "I want the arrow-right icon" to a compiling `use`.
///
/// `name` is the icon's catalog/display name (the upstream kebab-case
/// name, e.g. `"arrow-right"`) — what you search for. `ident` is the
/// Rust constant it's exposed as (`"ARROW_RIGHT"`), so the paste-ready
/// import is `use {import_path}::{ident};`. The two are carried
/// separately rather than reconstructed from a rule because the
/// kebab→SCREAMING transform has edge cases (leading digits get an `_`
/// prefix; `a-arrow-down` → `A_ARROW_DOWN`) — the icon pack's build
/// script already knows the real ident, so it ships it verbatim.
#[derive(Debug)]
pub struct IconRef {
    pub name: &'static str,
    pub ident: &'static str,
}

/// An icon pack — a crate (`icons-lucide`, …) that exposes a set of
/// named icon `const`s an author drops into the `icon(...)` primitive.
///
/// Icon packs are invisible to the component / primitive slices: they
/// ship plain `IconData` constants, not `#[component]`s or `Element`s
/// the inventory walker sees. This slice is the discovery surface — an
/// agent learns "which packs exist, and what's the import for the X
/// icon" — and the data backing the docs site's icon gallery.
///
/// **Open** — a pack self-registers from its own `build.rs`-generated
/// table (the `icons` field is a `&'static` slice the pack emits), the
/// same way `#[component]` self-registers. A third-party icon crate
/// becomes discoverable by submitting one of these; nothing here is
/// hand-curated in `mcp-catalog`. The registration is feature-gated in
/// the pack (off by default) so normal apps that import three icons
/// don't pay for the whole name table.
#[derive(Debug)]
pub struct IconSetEntry {
    /// Crate name as written in `Cargo.toml` (`"icons-lucide"`).
    /// Doubles as the `describe(kind: "icon_set")` lookup key.
    pub name: &'static str,
    /// Human-facing pack title — `"Lucide"`.
    pub title: &'static str,
    /// One-paragraph description of the pack.
    pub docs: &'static str,
    /// The `use` path root the `ident`s live under — `"icons_lucide"`.
    /// `use {import_path}::{icon.ident};` is the import for any icon.
    pub import_path: &'static str,
    /// SPDX-ish license id for the icon artwork — `"ISC"` for Lucide.
    pub license: &'static str,
    /// Upstream project homepage, for attribution / browsing.
    pub homepage: &'static str,
    /// Every icon in the pack as a `(name, ident)` pair, sorted by
    /// `name`. The pack's `build.rs` generates this slice. `len()` is
    /// the pack's icon count.
    pub icons: &'static [IconRef],
}

/// A named value that satisfies an **open-set** prop type — the answer
/// to "what can I write after `tone =`?".
///
/// Closed enums answer that through [`TypeEntry`] (shape `Enum`): the
/// variants are the values. But open vocabularies — idea-theme's `ToneRef`,
/// a component's generated axis keys (`ButtonVariant`, `TypographyKind`, …)
/// — are open: a prop takes a marker or a key, built-in values are
/// zero-sized markers or associated consts, and an app adds its own (a
/// `tone!`, a `ButtonVariant::define`). No enum lists them, so completion tooling had nothing to offer
/// for exactly the props authors pick values for most. Each marker
/// registers one of these instead.
///
/// Open — emitted by `#[derive(IdealystSchema)]` with a type-level
/// `#[schema(value_of = "ToneRef", via = "tone")]`; the framework's
/// built-ins and an app's custom markers register the same way.
#[derive(Debug)]
pub struct ValueEntry {
    /// The marker's own name (`Primary`).
    pub short_name: &'static str,
    /// Where the marker is defined (`module_path!()`).
    pub module_path: &'static str,
    pub docs: &'static str,
    /// Short name of the prop type this value coerces into (`ToneRef`).
    /// The join key: a prop whose (unwrapped) type has this short name
    /// accepts every value registered under it.
    pub value_of: &'static str,
    /// How call sites reach the value, as the `use` path of the module
    /// they write it through: `"idea_ui::tone"` spells `tone::Primary`
    /// and imports `idea_ui::tone`. The brace form names a longer
    /// spelling — `"idea_ui::components::{card::variant}"` spells
    /// `card::variant::Flat` and imports `idea_ui::components::card`
    /// (Rust's own `use a::{b::c}` shape, read the same way). A bare
    /// segment (`"tone"`) spells but imports nothing; empty means the
    /// defining module (`module_path`) is the import and its last
    /// segment the spelling — what an app's own `tone!` marker gets.
    pub via: &'static str,
}

/// The [`ValueEntry::via`] rules as a pure function — `(import path,
/// spelled prefix)` for a marker defined in `module_path` annotated with
/// `via`. Shared with the source scanner (`idealyst catalog-scan`), which
/// has the annotation text but no `ValueEntry`, so a scanned value is
/// spelled exactly as the compiled catalog would spell it.
pub fn value_route(module_path: &str, via: &str) -> (String, String) {
    if via.is_empty() {
        let prefix = module_path.rsplit("::").next().unwrap_or("");
        return (module_path.to_string(), prefix.to_string());
    }
    if let Some((head, rest)) = via.split_once('{') {
        let inner = rest.trim_end_matches('}');
        let first = inner.split("::").next().unwrap_or(inner);
        return (format!("{head}{first}"), inner.to_string());
    }
    if via.contains("::") {
        let prefix = via.rsplit("::").next().unwrap_or(via);
        return (via.to_string(), prefix.to_string());
    }
    (String::new(), via.to_string())
}

impl ValueEntry {
    /// `(import path, spelled prefix)` from `via` / `module_path` per
    /// the rules on [`ValueEntry::via`]. Import is empty when unknown.
    fn route(&self) -> (String, String) {
        value_route(self.module_path, self.via)
    }

    /// The value as written at a `ui!` prop: `tone::Primary`.
    pub fn spelled(&self) -> String {
        let (_, prefix) = self.route();
        if prefix.is_empty() {
            self.short_name.to_string()
        } else {
            format!("{prefix}::{}", self.short_name)
        }
    }

    /// The `use` path that puts [`ValueEntry::spelled`] in scope
    /// (`idea_ui::tone`), or empty when the catalog can't say. A
    /// consumer inside the defining crate rewrites the leading crate
    /// segment to `crate`.
    pub fn import(&self) -> String {
        self.route().0
    }
}

/// Generalized type-catalog entry. Subsumes [`PropsSchemaEntry`]:
/// every props struct also produces a `TypeEntry` (shape `Struct`).
/// Enums get a `TypeEntry` with shape `Enum` listing their variants
/// and per-variant docs/payload.
///
/// Open — any author calling `#[derive(IdealystSchema)]` on a
/// struct or enum gets registered. The framework's own utility
/// surface (`Platform`, `SafeAreaSides`, ...) registers via this
/// slice too — locked construction isn't needed here because the
/// shape is informational, not policy.
#[derive(Debug)]
pub struct TypeEntry {
    pub short_name: &'static str,
    pub module_path: &'static str,
    pub docs: &'static str,
    pub shape: TypeShape,
}

#[derive(Debug)]
pub enum TypeShape {
    Struct { fields: &'static [PropFieldSpec] },
    Enum { variants: &'static [VariantSpec] },
}

/// One enum variant captured by `#[derive(IdealystSchema)]` on
/// an enum type.
#[derive(Debug)]
pub struct VariantSpec {
    pub name: &'static str,
    pub docs: &'static str,
    /// Empty for unit variants. Tuple variants get positional
    /// entries (`name = ""`); struct variants get named.
    pub payload: &'static [PropFieldSpec],
}

/// A standalone function the developer tagged with
/// `#[idealyst_tool]` to expose through MCP. Spec §4.2.
///
/// Unlike `ComponentEntry`, `ToolEntry` has no composes graph — tools
/// are leaf nodes. `params` records the function's parameter list in
/// the same shape as a `#[component]`'s params.
#[derive(Debug)]
pub struct ToolEntry {
    pub name: &'static str,
    pub module_path: &'static str,
    pub file: &'static str,
    pub line: u32,
    pub docs: &'static str,
    pub params: &'static [ParamSpec],
    /// The function's return type, pretty-printed. Empty for `()`
    /// / no-return functions.
    pub return_type: &'static str,
}

/// Iterate every `#[idealyst_tool]`-registered function.
pub fn tools() -> impl Iterator<Item = &'static ToolEntry> {
    inventory::iter::<ToolEntry>()
}

/// Iterate every props schema the `#[derive(IdealystSchema)]` macro
/// has registered. Empty if no struct in the build has the derive.
pub fn schemas() -> impl Iterator<Item = &'static PropsSchemaEntry> {
    inventory::iter::<PropsSchemaEntry>()
}

/// Look up a props schema by its struct's bare ident. Returns the
/// first match in link order — `(module_path, short_name)` is the
/// canonical identity, so where a name is reused across modules this is
/// arbitrary. Joining a component's param to its props struct goes
/// through [`nearest_schema`] instead. If no struct declared the derive,
/// returns `None`.
pub fn lookup_schema(short_name: &str) -> Option<&'static PropsSchemaEntry> {
    schemas().find(|e| e.short_name == short_name)
}

/// The props schema named `short_name` registered nearest `near` (the
/// module path of the component whose param names it). See
/// [`nearest_by_module`].
pub fn nearest_schema(short_name: &str, near: &str) -> Option<&'static PropsSchemaEntry> {
    nearest_by_module(schemas().filter(|s| s.short_name == short_name), |s| s.module_path, near)
}

/// Of `candidates` (entries sharing a short name), the one registered
/// nearest the module path `near`: the most leading `::` segments in
/// common, ties to the lexicographically first module path.
///
/// A param names its props struct by bare ident, and an app reuses those
/// idents freely — CrewForge has `BlockerRowProps` in two crates, and 151
/// components whose props struct shares its name with another one. The
/// struct the code means is the one in scope, which is nearly always the
/// one declared in, or closest to, the component's own module — a
/// first-match-in-link-order join documents those components with another
/// crate's fields. Nearest is also independent of link order, so a
/// compiled catalog and one read from source agree.
pub fn nearest_by_module<T: Copy>(candidates: impl IntoIterator<Item = T>, module_of: impl Fn(T) -> &'static str, near: &str) -> Option<T> {
    let shared = |m: &str| m.split("::").zip(near.split("::")).take_while(|(a, b)| a == b).count();
    candidates.into_iter().max_by(|a, b| {
        let (ma, mb) = (module_of(*a), module_of(*b));
        // Most shared segments wins; on a tie the smaller path does (so
        // `max_by` must see it as the greater).
        shared(ma).cmp(&shared(mb)).then_with(|| mb.cmp(ma))
    })
}

/// Iterate every component the `#[component]` macro has registered. The
/// order is link-order; callers wanting stable ordering should sort by
/// `(module_path, name)`.
pub fn entries() -> impl Iterator<Item = &'static ComponentEntry> {
    inventory::iter::<ComponentEntry>()
}

/// Iterate every `#[component(external)]` the build registered.
pub fn externals() -> impl Iterator<Item = &'static ExternalEntry> {
    inventory::iter::<ExternalEntry>()
}

/// Build the export manifest: every `external` component joined to its
/// prop schema. This is the single source `idealyst export` reads — the
/// join lives here (not in the CLI) because this crate already owns the
/// `ExternalEntry` ⇄ `PropsSchemaEntry` relationship.
///
/// Each prop carries its `name`, raw `type_str` (the codegen classifies
/// it into a TS type + a JS conversion), `doc`, and `constraint`. A
/// tagged component whose props struct lacks `#[derive(IdealystSchema)]`
/// surfaces with an empty `props` array — the CLI warns on that.
pub fn external_components_json() -> serde_json::Value {
    let mut components: Vec<serde_json::Value> = externals()
        .map(|e| {
            let props: Vec<serde_json::Value> = nearest_schema(e.props_short_name, e.module_path)
                .map(|s| {
                    s.fields
                        .iter()
                        .map(|f| {
                            serde_json::json!({
                                "name": f.name,
                                "type_str": f.type_str,
                                "doc": f.doc,
                                "constraint": f.constraint,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            serde_json::json!({
                "name": e.name,
                "module_path": e.module_path,
                "props_struct": e.props_short_name,
                "tag": e.tag,
                "props": props,
            })
        })
        .collect();
    // Stable order so generated output diffs minimally.
    components.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    serde_json::json!({ "external_components": components })
}

/// Print the export manifest as pretty JSON on stdout — the entry
/// point the ephemeral export wrapper invokes.
pub fn dump_external_components_json() {
    println!(
        "{}",
        serde_json::to_string_pretty(&external_components_json()).unwrap()
    );
}

/// Iterate every [`PrimitiveEntry`] in the framework table.
pub fn primitives() -> impl Iterator<Item = &'static PrimitiveEntry> {
    inventory::iter::<PrimitiveEntry>()
}

/// Iterate every [`UtilityEntry`] in the framework table.
pub fn utilities() -> impl Iterator<Item = &'static UtilityEntry> {
    inventory::iter::<UtilityEntry>()
}

/// Iterate every [`StateEntry`] in the framework table.
pub fn states() -> impl Iterator<Item = &'static StateEntry> {
    inventory::iter::<StateEntry>()
}

/// Iterate every registered [`StyleTokenEntry`] — the theme tokens a
/// `stylesheet!` can name through its block binding: each one registered
/// directly, then every [`StyleTokenSetEntry`] expanded.
pub fn style_tokens() -> impl Iterator<Item = &'static StyleTokenEntry> {
    inventory::iter::<StyleTokenEntry>().chain(expanded_token_sets().iter().copied())
}

/// Iterate every registered [`StylesheetEntry`].
pub fn stylesheets() -> impl Iterator<Item = &'static StylesheetEntry> {
    inventory::iter::<StylesheetEntry>()
}

/// Iterate every registered [`ComponentStylesEntry`].
pub fn component_styles() -> impl Iterator<Item = &'static ComponentStylesEntry> {
    inventory::iter::<ComponentStylesEntry>()
}

/// Every [`StylePropertyEntry`]: each [`StylePropertySetEntry`] expanded,
/// built and leaked once (the set is fixed at link time).
pub fn style_properties() -> impl Iterator<Item = &'static StylePropertyEntry> {
    static EXPANDED: std::sync::OnceLock<Vec<&'static StylePropertyEntry>> = std::sync::OnceLock::new();
    EXPANDED
        .get_or_init(|| {
            inventory::iter::<StylePropertySetEntry>()
                .flat_map(|set| (set.properties)())
                .map(|(name, kind)| {
                    &*Box::leak(Box::new(StylePropertyEntry { name, value_type: Box::leak(kind.into_boxed_str()) }))
                })
                .collect()
        })
        .iter()
        .copied()
}

/// The entries of every [`StyleTokenSetEntry`], built and leaked once:
/// the set is fixed at link time, so one expansion serves every caller.
fn expanded_token_sets() -> &'static [&'static StyleTokenEntry] {
    static EXPANDED: std::sync::OnceLock<Vec<&'static StyleTokenEntry>> = std::sync::OnceLock::new();
    EXPANDED.get_or_init(|| {
        inventory::iter::<StyleTokenSetEntry>()
            .flat_map(|set| (set.tokens)())
            .map(|entry| &*Box::leak(Box::new(entry)))
            .collect()
    })
}

/// Iterate every bundled [`GuideEntry`].
pub fn guides() -> impl Iterator<Item = &'static GuideEntry> {
    inventory::iter::<GuideEntry>()
}

/// Iterate every [`MethodEntry`] registered from `#[method]` fns.
pub fn methods() -> impl Iterator<Item = &'static MethodEntry> {
    inventory::iter::<MethodEntry>()
}

/// Iterate every [`AnimationEntry`] captured from `#[component]`
/// bodies.
pub fn animations() -> impl Iterator<Item = &'static AnimationEntry> {
    inventory::iter::<AnimationEntry>()
}

/// Iterate every [`PreviewControlsEntry`] — empty outside a `previews`
/// build.
pub fn preview_controls() -> impl Iterator<Item = &'static PreviewControlsEntry> {
    inventory::iter::<PreviewControlsEntry>()
}

/// Iterate every [`PreviewEntry`] — empty outside a `previews` build.
pub fn previews() -> impl Iterator<Item = &'static PreviewEntry> {
    inventory::iter::<PreviewEntry>()
}

/// Iterate every [`RecipeEntry`] captured by `recipe!(...)`.
pub fn recipes() -> impl Iterator<Item = &'static RecipeEntry> {
    inventory::iter::<RecipeEntry>()
}

/// Iterate every [`TypeEntry`] (struct or enum) registered via
/// `#[derive(IdealystSchema)]`.
pub fn types() -> impl Iterator<Item = &'static TypeEntry> {
    inventory::iter::<TypeEntry>()
}

/// Iterate every [`ValueEntry`] registered via
/// `#[derive(IdealystSchema)]` + `#[schema(value_of = …)]`.
pub fn values() -> impl Iterator<Item = &'static ValueEntry> {
    inventory::iter::<ValueEntry>()
}

/// Iterate every [`ScopeEntry`] declared via `doc_scope!`.
pub fn scopes() -> impl Iterator<Item = &'static ScopeEntry> {
    inventory::iter::<ScopeEntry>()
}

/// Look up a scope by its [`slug`](ScopeEntry::slug).
pub fn lookup_scope(slug: &str) -> Option<&'static ScopeEntry> {
    scopes().find(|s| s.slug == slug)
}

/// Iterate every [`SdkEntry`] in the locked opt-in-crate table.
pub fn sdks() -> impl Iterator<Item = &'static SdkEntry> {
    inventory::iter::<SdkEntry>()
}

/// Look up an SDK crate by its `name` (the `Cargo.toml` crate name).
pub fn lookup_sdk(name: &str) -> Option<&'static SdkEntry> {
    sdks().find(|s| s.name == name)
}

/// Iterate every [`IconSetEntry`] an icon pack self-registered.
pub fn icon_sets() -> impl Iterator<Item = &'static IconSetEntry> {
    inventory::iter::<IconSetEntry>()
}

/// Look up an icon pack by its crate `name` (`"icons-lucide"`).
pub fn lookup_icon_set(name: &str) -> Option<&'static IconSetEntry> {
    icon_sets().find(|s| s.name == name)
}

/// Look up a primitive by its `name` (snake_case) or `pascal_name`.
pub fn lookup_primitive(needle: &str) -> Option<&'static PrimitiveEntry> {
    primitives().find(|p| p.name == needle || p.pascal_name == needle)
}

/// Look up a utility by its bare ident.
pub fn lookup_utility(needle: &str) -> Option<&'static UtilityEntry> {
    utilities().find(|u| u.name == needle)
}

/// Iterate every [`MacroEntry`] in the locked authoring-macro table.
pub fn macros() -> impl Iterator<Item = &'static MacroEntry> {
    inventory::iter::<MacroEntry>()
}

/// Look up an authoring macro by bare `name` (no `!`), tolerating a
/// trailing `!` the caller may have typed (`"effect"` and `"effect!"`
/// both resolve).
pub fn lookup_macro(needle: &str) -> Option<&'static MacroEntry> {
    let trimmed = needle.trim_end_matches('!');
    macros().find(|m| m.name == trimmed)
}

/// Look up a guide by slug.
pub fn lookup_guide(slug: &str) -> Option<&'static GuideEntry> {
    guides().find(|g| g.slug == slug)
}

/// Look up a `TypeEntry` by its bare ident (last path segment of the
/// type). Mirrors [`lookup_schema`]'s contract but unified across
/// structs and enums.
pub fn lookup_type(short_name: &str) -> Option<&'static TypeEntry> {
    types().find(|t| t.short_name == short_name)
}

/// Build the catalog as a JSON value. Schema version 2 surfaces
/// every catalog slice in a single document: components, primitives,
/// utilities, macros, states, guides, methods, animations, types, and
/// tools.
/// Entries within each slice are sorted by a stable key
/// (`module_path::name`, slug, etc.) so JSON diffs are minimal.
///
/// Each slice serializes through its [`CatalogSlice`] impl (see
/// `slice.rs`), assembled by [`CatalogParts::to_json`] — the same writer
/// a catalog merged from several sources goes through.
pub fn catalog_json() -> serde_json::Value {
    CatalogParts::registered().to_json()
}

/// Print the catalog as pretty-formatted JSON on stdout. The CLI's
/// generated catalog wrapper binary calls this.
pub fn dump_catalog_json() {
    let json = catalog_json();
    println!("{}", serde_json::to_string_pretty(&json).unwrap());
}
