//! The idealyst proc macros: `#[component]`, `ui!`, `jsx!`,
//! `stylesheet!`, `#[props]`, the catalog macros (`#[derive(IdealystSchema)]`,
//! `#[idealyst_tool]`, `recipe!`, `doc_scope!`), and the rest below.
//!
//! This crate is only the proc-macro boundary. Each macro converts its
//! `proc_macro` token streams to `proc_macro2` and calls the function of
//! the same name in `runtime_macros_expand`, where the expansion — and
//! its documentation — lives. The split exists because a proc-macro
//! crate can't be used as a library, and the catalog scanner has to run
//! this exact expansion outside rustc (see `runtime-macros-expand`).

use proc_macro::TokenStream;
use runtime_macros_expand as expand;

/// `#[derive(Remote)]` — let a value type cross between an app and its
/// remote bundles (an app component's prop set by remote code, a remote
/// component's prop, context), field by field. A field type that can't
/// cross fails by name when a value does, never at compile time; the whole
/// expansion is empty unless the app hosts remote components. See
/// `remote_derive`.
#[proc_macro_derive(Remote)]
pub fn derive_remote(input: TokenStream) -> TokenStream {
    expand::derive_remote(input.into()).into()
}

/// `__remote_key_table!(path::to::__remote_key; ty, |v| key, value)` —
/// `runtime_vocabulary::__remote_key!` with the name of its wasm32
/// registration export minted, for a keyed value a `macro_rules!` declares
/// (idea-theme's `tone!`). Not an API. See `remote_component`.
#[doc(hidden)]
#[proc_macro]
pub fn __remote_key_table(input: TokenStream) -> TokenStream {
    expand::remote_key_table(input.into()).into()
}

/// `#[derive(Key)]` — a struct or enum a generic `#[host_fn]` can compare,
/// hash and clone without knowing its type
/// (`runtime_vocabulary::host_types::Key`). Also emits `PartialEq`, `Eq`,
/// `PartialOrd`, `Ord` and `Hash` (fields in order, an enum's variant
/// first), so its order and its key bytes can't disagree; derive `Clone`
/// yourself. See `key_derive`.
#[proc_macro_derive(Key)]
pub fn derive_key(input: TokenStream) -> TokenStream {
    expand::derive_key(input.into()).into()
}

/// `#[derive(Tokens)]` — an ordinary struct becomes a token set: every
/// field is a token (`Color`, `Length`, `f32`, or a `TokenLeaf` newtype)
/// named by its kebab-case field path, or a namespace (another
/// `#[derive(Tokens)]` struct). With `#[tokens(default = path::to::fn)]`
/// the struct is a THEME: it can be installed and swapped
/// (`AppTheme::install(light())`, `AppTheme::set(dark())`,
/// `AppTheme::follow_system(light(), dark())`), named as a stylesheet's
/// vocabulary (`stylesheet! { pub Card<AppTheme> { base(t) { background:
/// t.surface() } } }`), and its tokens are listed in the MCP catalog. See
/// `runtime_vocabulary::tokens` for the contract, and `tokens_derive` for
/// what is emitted.
#[proc_macro_derive(Tokens, attributes(tokens))]
pub fn derive_tokens(input: TokenStream) -> TokenStream {
    expand::derive_tokens(input.into()).into()
}

/// `#[theme(name = "acme", mode = "light", scheme = "light")]`: a fn that
/// returns a theme's values for one mode, which the design tools read from
/// source.
///
/// ```ignore
/// #[theme(name = "acme", mode = "light", scheme = "light")]
/// pub fn acme_light() -> AppTokens {
///     AppTokens {
///         color: AppTokensColor {
///             background: Color("#F7F8FA".into()),
///             border: Color("#DADDE3".into()),
///             border_strong: derived!(mix(color.border, black, 10%)),
///         },
///         spacing: SPACING,
///     }
/// }
///
/// #[theme(name = "acme", mode = "dark", scheme = "dark")]
/// pub fn acme_dark() -> AppTokens {
///     let light = acme_light();
///     AppTokens {
///         color: AppTokensColor { background: Color("#0F1115".into()), ..light.color },
///         ..light
///     }
/// }
/// ```
///
/// The fn is kept as written and installs like any other
/// (`AppTokens::install(acme_light())`). Fns of one crate with the same
/// `name` are the modes of one theme, which a design names `app::acme`.
/// `scheme` is the OS scheme the mode is for; without it the mode is only
/// chosen by name. `default_mode` on one of them is the mode an app starts
/// in, or `"system"`.
///
/// Its body is data: `let`s, then a struct literal of the token set, whose
/// fields hold `Color("#…".into())`, `Length::Px`/`Percent`/`Full`, a
/// number, a string or number `.into()`, a const, [`derived!`],
/// `ToneGroup::new().tone("primary", …)`, or a call to a private fn of the
/// same file whose body is such a value. `..` takes the rest from another
/// `#[theme]` fn. Anything else is a compile error at its place, except in a
/// `#[tokens(skip)]` field.
#[proc_macro_attribute]
pub fn theme(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::theme(attr.into(), item.into()).into()
}

/// `derived!(mix(color.border, black, 10%))`: a colour computed from a
/// theme's others when it installs, for a `Derived<Color>` field. A theme
/// that recolours `border` moves it too.
///
/// - `mix(a, b, 10%)` is `a` with 10% of `b`; `lighten(a, 10%)` and
///   `darken(a, 10%)` mix in white and black;
/// - `alpha(a, 50%)` is `a` at half its opacity; `over(a, b)` is `a` drawn
///   on `b`;
/// - a colour is a token as a sheet names it (`color.border`), one of the
///   same tone (`self.soft_bg`), `"#7F7F8C"`, `black` or `white`.
#[proc_macro]
pub fn derived(input: TokenStream) -> TokenStream {
    expand::derived(input.into()).into()
}

/// `#[derive(IdealystSchema)]` — registers a props struct's per-field
/// information into the MCP catalog. Used alongside `#[component]`
/// on the struct that the component takes as its props parameter.
/// Recognises `#[schema(constraint = "...")]` field attributes for
/// free-form constraint hints (spec §4.3).
///
/// With the `catalog` feature on, registers the struct's per-field schema
/// into the catalog. With `strict-docs` on, additionally requires a doc
/// comment on every named field / enum variant (a missing one is a
/// `compile_error!`). With neither feature this derive expands to
/// nothing.
#[proc_macro_derive(IdealystSchema, attributes(schema))]
pub fn derive_idealyst_schema(input: TokenStream) -> TokenStream {
    expand::derive_idealyst_schema(input.into()).into()
}

/// `#[idealyst_tool]` — register a standalone function as an MCP
/// tool (spec §4.2). The function body is left unchanged; the
/// attribute only emits an `inventory::submit!` of a `ToolEntry`
/// alongside it. When the `catalog` feature is off the attribute is a
/// no-op (function emitted unchanged, no registration).
#[proc_macro_attribute]
pub fn idealyst_tool(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::idealyst_tool(attr.into(), item.into()).into()
}

/// `#[prop_control]` on an `impl runtime_core::previews::PropControl for
/// T` block — how `idealyst docs` previews edit a prop of type `T`. The
/// impl compiles only under the `previews` feature (only the docs build
/// turns it on); otherwise the attribute removes it, so dev and release
/// builds never compile it and the trait never needs to exist there.
#[proc_macro_attribute]
pub fn prop_control(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::prop_control(attr.into(), item.into()).into()
}

/// `#[derive(PropControl)]` on a unit-only enum: how `idealyst docs`
/// previews edit a prop of that type — a choice of its variants. In every
/// build it also marks the enum as a choice a `#[component(declarative)]`
/// prop may take (an empty `DeclarativeChoice` impl), and a `catalog`
/// build registers its keys; the preview control itself, like
/// `#[prop_control]`, exists only under the `previews` feature.
#[proc_macro_derive(PropControl)]
pub fn derive_prop_control(input: TokenStream) -> TokenStream {
    expand::derive_prop_control(input.into()).into()
}

/// `recipe!(Component, fn name() -> Element { … })` — declare a
/// compile-checked usage example ("recipe") for `Component`.
///
/// The recipe's function is emitted verbatim, so it's **compiled and
/// type-checked against the component's live props** — if a prop changes
/// and the recipe isn't updated, it fails to compile. The macro also
/// captures the fn's formatted source, its `///` docs, and the
/// components its `ui!`/`jsx!` body uses, registering a
/// `RecipeEntry` for the catalog (so MCP + docs surface working,
/// verified examples).
///
/// Self-gating: with the `catalog` feature OFF this expands to
/// **nothing** — recipes (and the imports inside them) cost zero in
/// production and aren't compiled at all. So write recipes anywhere
/// (their own file, a `*_recipes.rs`, a separate crate) with no `#[cfg]`
/// of your own; they materialize only when the catalog is built.
///
/// Recipes should be self-contained — put the needed `use`s inside the
/// fn body — both so they read as complete, copy-pasteable examples and
/// so nothing dangles when the macro expands to nothing.
#[proc_macro]
pub fn recipe(input: TokenStream) -> TokenStream {
    expand::recipe(input.into()).into()
}

/// `doc_scope!(Marker = "Title" [, slug = "…"] [, docs = "…"]
/// [, order = N])` — declare a documentation **scope**, a flat label
/// that groups catalog entities by feature area.
///
/// Scopes are flat (no hierarchy); every documentable entity is assigned
/// to the nearest enclosing scope by module proximity — so `#[component]`
/// etc. take **no** scope argument; a component inherits the `doc_scope!`
/// declared in its module (or an ancestor). Identity is the `slug`
/// (default = lowercased marker ident), independent of module location.
/// See `docs/catalog-scopes-spec.md`.
///
/// Self-gating like `recipe!`: with the `catalog` feature OFF this
/// expands to **nothing** (scopes cost zero in production). Write
/// `doc_scope!(...)` anywhere with no `#[cfg]` of your own.
#[proc_macro]
pub fn doc_scope(input: TokenStream) -> TokenStream {
    expand::doc_scope(input.into()).into()
}

/// `ui! { ... }` — JSX-style DSL for component composition.
///
/// See the `ui` module for the grammar.
#[proc_macro]
pub fn ui(input: TokenStream) -> TokenStream {
    expand::ui(input.into()).into()
}

/// `handler!(…)` — an event handler written as data, for a component's event
/// or a primitive's handler. The forms a declarative component uses:
///
/// ```ignore
/// ui! {
///     pressable(on_click = handler!(remove))                      // pass the event on
///     pressable(on_click = handler!(change(checked.not())))       // emit with a mapped payload
///     TextField(on_change = handler!(rename(id, payload)))        // use the incoming payload
///     Canvas(on_dragged = handler!(moved(payload.1, payload.0)))  // or a field of it
///     Button(on_click = handler!([save(form_id), close]))         // call a function; run a list in order
///     Button(on_click = handler!(navigate("settings")))
///     Button(on_click = handler!(open_url(url)))
///     Button(on_click = handler!(action::toast::show("Saved")))
/// }
/// ```
///
/// An argument is `payload`, one field of it, or a value expression without
/// it. A value is coerced to the parameter's type as a component prop is,
/// while the component builds, and read when the event fires: pass a prop or
/// a signal itself, with no `.get()`. What is called returns nothing.
/// `navigate(…)` calls the `navigate` in scope with the route id.
///
/// `open.toggle()` and `query.set(payload)` are reserved for declarative
/// signals. For anything else, write a closure.
///
/// Outside `ui!` / `jsx!` it is a plain closure, taking the payload whole,
/// or nothing when no action uses it; `handler!(remove)` is `remove`.
#[proc_macro]
pub fn handler(input: TokenStream) -> TokenStream {
    expand::handler(input.into()).into()
}

/// `lazy! { … }` — inline code-splitting boundary. The block's UI
/// is hoisted into a `#[wasm_split]` async fn so the build-time
/// wasm-split step can extract it into a separate wasm chunk
/// loaded on demand. Native targets compile the block inline
/// (wasm-split's macro is transparent off-wasm).
///
/// See the `lazy` module for details, constraints, and naming.
#[deprecated(
    since = "0.5.0",
    note = "use a lazy component instead: `#[component(lazy)] fn Chunk() -> Element { … }` \
            (or the `#[lazy]` shorthand). Same chunking mechanism, but with typed props \
            across the boundary, named chunk files, and the standard `loading`/`error` \
            props instead of builder methods."
)]
#[proc_macro]
pub fn lazy(input: TokenStream) -> TokenStream {
    expand::lazy(input.into()).into()
}

/// `jsx! { ... }` — JSX-flavored variant of `ui!`. Same emission backend,
/// angle-bracket syntax: `<Foo prop="x" expr={e} ref={r}>...</Foo>` or
/// `<Foo />`. See the `jsx` module for the full grammar.
#[proc_macro]
pub fn jsx(input: TokenStream) -> TokenStream {
    expand::jsx(input.into()).into()
}

/// `stylesheet! { ... }` — declaration macro for a typed stylesheet
/// with variants and overrides. See the `stylesheet` module for the
/// grammar.
#[proc_macro]
pub fn stylesheet(input: TokenStream) -> TokenStream {
    expand::stylesheet(input.into()).into()
}

/// `component_styles! { … }` — a component's styled sections declared once
/// as named slots, each a `stylesheet!` body: restylable app-wide by type
/// (`FieldStyles::restyle`), extensible on open per-component variant axes
/// (`FieldAppearance::define`), overridable per instance (`FieldSlotStyles`).
/// See `runtime_core::component_styles` and the theming guide.
#[proc_macro]
pub fn component_styles(input: TokenStream) -> TokenStream {
    expand::component_styles(input.into()).into()
}

/// `axis_values! { … }` — app-defined values of a `component_styles!` axis,
/// named like its built-ins. The key is derived from the name (`Glow` →
/// `"glow"`, `PillShape` → `"pill_shape"`), never written by hand.
///
/// ```ignore
/// // The axis type's own crate: inherent consts — `ChipLook::Glow`.
/// axis_values! { impl ChipLook { Glow, Dashed } }
/// // Any other crate: a trait (bring it into scope) — `ButtonVariant::Raised`.
/// axis_values! { pub trait BrandVariants for ButtonVariant { Raised, Tinted } }
/// ```
///
/// Each value is `<Type>::define("<key>")`: usable in `ui!` props, restyle
/// arms and `match` patterns (with a `_` arm — an axis is open).
#[proc_macro]
pub fn axis_values(input: TokenStream) -> TokenStream {
    expand::axis_values(input.into()).into()
}

/// `#[host_fn]` — an app function remote code can call: the function in the
/// app, a stub asking the app to run it in a remote bundle. Arguments and
/// result cross as `RemoteValue`s. It may be generic over `Key`, `Opaque`
/// and `Numeric` parameters, and a bundle may call it with types the app
/// never compiled. See `host_fn`.
#[proc_macro_attribute]
pub fn host_fn(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::host_fn(attr.into(), item.into()).into()
}

/// `#[plugin_point]` — a point an app offers plugins: a component signature
/// without a body, `pub fn PreviewTab(session: ReadSignal<Head>);`, in a
/// crate the app and its plugins' bundles both compile. Emits the unit type
/// `PreviewTab` (its `PluginPoint` impl, and `PreviewTab::def()` for the
/// lists an app offers bundles) and `PreviewTabProps`, one public field per
/// parameter. Parameters cross as a `#[component(remote)]`'s do: values,
/// `#[derive(Remote)]` types, signals, navigator handles. See
/// `plugin_point`.
#[proc_macro_attribute]
pub fn plugin_point(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::plugin_point(attr.into(), item.into()).into()
}

/// `#[implements(Point, name = "…")]` — in a plugin's bundle, a function
/// that implements a `#[plugin_point]` under a name of the bundle's own
/// (the function's name without one). It takes the point's parameters, in
/// order and by name, and returns an `Element`; a mismatch fails to
/// compile. A bundle may implement a point any number of times. See
/// `plugin_point`.
#[proc_macro_attribute]
pub fn implements(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::implements(attr.into(), item.into()).into()
}

/// `#[robot_fn]` / `#[robot_fn(name = "…")]` — a function a test can call
/// by name over the robot bridge. Keeps the function and adds
/// `<name>::robot()`, its record for `runtime_vocabulary::robot_fn::register`;
/// arguments are decoded by parameter name from JSON, the result encoded
/// back, and an `async fn` is driven on the backend's executor. Only robot
/// builds compile the adapter. See `robot_fn`.
#[proc_macro_attribute]
pub fn robot_fn(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::robot_fn(attr.into(), item.into()).into()
}

/// `#[declarative_fn]` / `#[declarative_fn(name = "toast.show")]`: a
/// function a declarative component's handler may call.
///
/// ```ignore
/// /// Save the profile form.
/// #[declarative_fn]
/// pub fn save_profile(id: String, name: String) { … }
///
/// #[component(declarative)]
/// pub fn SaveButton(id: String, name: String) -> Element {
///     ui! { pressable(on_click = save_profile(id, name)) { text { "Save" } } }
/// }
/// ```
///
/// A handler in a `#[component(declarative)]` is data, and a design tool or
/// a running app finds what it calls by path, so the function opts in here.
/// Calling one that doesn't is a compile error at the call
/// (`function_not_declarative`).
///
/// `name = "toast.show"` gives an SDK's function a dotted **action** name,
/// which a design calls as `{"action": "toast.show"}` and Rust as
/// `action::toast::show(…)`, through an `action` module in scope.
///
/// The function is kept unchanged. It is a free function at module level,
/// not generic, `async` or `unsafe`, with at most six owned arguments of
/// types a definition holds: `String`, `bool`, numbers, `IconData`,
/// `ImageSource`, `ToneRef`, a `#[derive(PropControl)]` enum, a
/// `#[derive(IdealystSchema)]` struct, or a `Vec` of one. It returns
/// nothing: an outcome comes back to the component as props.
///
/// The attribute adds a module of the function's name, as `#[robot_fn]` and
/// `#[host_fn]` do, so one function carries only one of the three. Under
/// the `catalog` feature it also registers a `DeclarativeFnEntry`.
#[proc_macro_attribute]
pub fn declarative_fn(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::declarative_fn(attr.into(), item.into()).into()
}

/// `#[props]` — reactive-by-default props struct. Rewrites each scalar-data
/// field `T` → `Reactive<T>` so a `ui!` call site can pass a `Signal`/`rx!`
/// and have it carry through live, while plain values stay zero-overhead
/// `Static` snapshots. Handlers, children, refs, and existing reactive
/// sources are left alone (see `props_attr`); per-field `#[prop(static)]`
/// / `#[prop(reactive)]` override the heuristic. Place ABOVE the derives:
///
/// ```ignore
/// #[props]
/// #[derive(IdealystSchema)]
/// pub struct FooProps {
///     content: String,                 // → Reactive<String>
///     #[prop(static)] size: FooSize,   // stays FooSize
///     on_change: Rc<dyn Fn(String)>,   // left alone (handler)
/// }
/// ```
#[proc_macro_attribute]
pub fn props(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::props(attr.into(), item.into()).into()
}

/// `#[component]` — annotates a component function. Rewrites its body for
/// reactivity (cloning parameter-rooted paths into reactive closures) and
/// emits the dispatch glue `ui!`/`jsx!` target: a `pub type Name =
/// NameProps` tag alias plus an `impl runtime_core::BuildElement for
/// NameProps` (a no-arg component gets an empty marker struct instead;
/// no per-component `macro_rules!` — see `invocation_macro`).
///
/// Props can be declared two ways:
///
/// **Inline** (preferred) — ordinary fn parameters; the macro generates
/// the props struct, wrapping each data param `T` → `Reactive<T>` with
/// the same rules as `#[props]` (so the body sees `Reactive<String>` for
/// a `label: String` param — call `.get()`). Per-arg `#[prop(...)]`
/// accepts `default = expr`, `static`, `reactive` (plus `optional` /
/// `into` as parity no-ops, and `label`, `updates = prop` and
/// `tone_group = "…"`, which only a declarative definition reads), and
/// doc comments on a param become the prop's hover docs. See
/// `inline_props`.
///
/// ```ignore
/// #[component]
/// fn Badge(label: String, #[prop(default = 3)] count: i32) -> Element {
///     ui! { text(move || format!("{} ({})", label.get(), count.get())) }
/// }
/// ```
///
/// **Events** — a param typed `Event<T>` is an output. The body calls
/// `change.emit(true)` and the caller binds `on_change = …`: the prop is
/// named `on_<param>`, unless the param already starts with `on_`. It is
/// unset until bound (never an `Option`), `#[prop(required)]` makes an
/// unbound one a compile error, and `#[prop(args(x, y))]` names the
/// payload's fields.
///
/// ```ignore
/// #[component]
/// fn Checkbox(checked: bool, change: Event<bool>) -> Element {
///     ui! { pressable(on_click = move || change.emit(!checked.get())) { … } }
/// }
/// // ui! { Checkbox(checked = done, on_change = move |v| done.set(v)) }
/// ```
///
/// **Explicit struct** — a single `props: &NameProps` / `props: NameProps`
/// parameter referencing a hand-written (usually `#[props]`) struct. Used
/// when the struct needs extra derives (`IdealystSchema`, doc-controls) or
/// a hand-rolled `Default`.
///
/// Optional attribute arguments:
/// - `default(field = expr, …)` — declare per-field defaults the
///   invocation macro fills in when the caller omits them (explicit-struct
///   form only; inline props use `#[prop(default = …)]`).
/// - `children` — mark this component as a container (informational; the
///   invocation macro is unchanged).
/// - `preview_setup = expr` — a `Fn()` (path or closure) the docs preview
///   runs before each build of the component: `provide` the context it
///   injects, register `server::mock` replies for the calls it makes.
///   Other builds type-check it and emit nothing.
/// - `declarative` — the component must lower to a declarative definition
///   a design can hold as data (docs/specs/3868-design-primitives.md §9):
///   pure `let`s and one `ui!` call over data props. When it can't, each
///   reason is a compile error at the code that causes it; a choice prop
///   whose type isn't a `#[derive(PropControl)]` enum or a
///   `component_styles!` axis fails with `choice_not_enumerable`. A prop
///   is a `Reactive` handle, so expressions over one are combinators
///   (`checked.not()`, `active.eq(id)`, `compact.select(a, b)`): reading
///   it fails with `reactive_read`, naming the one to write, and giving it
///   to a prop read once at mount (`autofocus`) with `set_once_reactive`,
///   which `#[prop(static)]` settles. A
///   catalog build registers the definition; every component, opted in
///   or not, registers its verdict.
#[proc_macro_attribute]
pub fn component(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::component(attr.into(), item.into()).into()
}

/// `#[lazy]` — shorthand for `#[component(lazy)]`. The component's body ships in
/// a separate wasm chunk, loaded on first mount; its props become the args that
/// cross the split. `#[lazy(retryable)]` == `#[component(lazy, retryable)]`;
/// the same `#[component(...)]` argument grammar is accepted, with `lazy`
/// implied. Prefer this for the common "this component is heavy, always
/// chunk it" case; drop to explicit `#[component(lazy, …)]` when you need other
/// component options alongside.
#[proc_macro_attribute]
pub fn lazy_component(attr: TokenStream, item: TokenStream) -> TokenStream {
    expand::lazy_component(attr.into(), item.into()).into()
}
