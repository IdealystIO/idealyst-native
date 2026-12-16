# runtime-macros

The author-facing proc macros: `#[component]`, `ui!`, `jsx!`, `stylesheet!`,
`#[derive(Tokens)]`.

This crate is one thin `proc_macro` shim per macro; every expansion lives
in the plain library [`runtime-macros-expand`](../macros-expand) (so the
MCP catalog's source scan can run the same expansion outside rustc), with
the `ui!` front end in [`runtime-macros-parse`](../macros-parse).

It sits between application code and the runtime. It takes the
ergonomic surface (a Rust-shaped DSL, a JSX-flavored DSL, attribute macros
for components and stylesheets) and emits plain function calls into
`runtime_vocabulary::glue`'s primitive constructors (the module
`runtime-core` re-exports as the author surface).

## What each macro emits

### `#[component]`

Rewrites a function into a reusable component:

1. Wraps the body so reactivity reads (`signal.get()`) are recorded against
   the current effect scope.
2. Emits the props struct's `BuildElement` impl and a `pub type Name =
   NameProps` tag alias, so `Name(prop = value) { children }` inside `ui!`
   lowers to a plain struct literal (`BuildElement::build(Name { prop:
   value.into(), ..defaults })`). No per-component `macro_rules!`.
3. With `runtime-macros/hot-reload` (forwarded from the host wrapper's
   own `hot-reload` feature), wraps the body through
   `dev_hot::call` so an updated patch swaps the implementation on
   the next call (see [`../../dev/hot`](../../dev/hot)).
4. With the `catalog` feature (`mcp` is an alias), emits a `ComponentEntry`
   into the `inventory` slice consumed by [`../../mcp`](../../mcp).
5. `#[method]` fns inside the body declare imperative methods the
   parent can call through a `Ref<MyHandle>`. The macro generates the
   handle struct, the dispatch table, and the registration call.

### `ui!`

Function-like macro. Parses `Name(prop = value) { children }` and desugars to:

- `text(...)`, `button(...)`, `view(...)`, `when(...)` for the built-in
  primitive names, which are **snake_case only** (`text`, `button`, `view`,
  `when`, `image`, `icon`, `text_input`, … — see `canonical_primitive` in
  `crates/runtime/macros-parse/src/primitives.rs`). A PascalCase tag is
  always component dispatch.
- A `BuildElement` struct literal for user components (PascalCase tags).
- `.with_style(...)` for `style = …` props, and `.name(v)` for every other
  prop a primitive accepts (`view(on_touch = …, bind = r)` →
  `view(…).on_touch(…).bind(r)`). A prop the primitive does not accept —
  a typo, a duplicate, a conflicting pair, a children block on a
  childless primitive — is a compile error on the prop name listing the
  valid ones. The per-primitive surface is `prim_surface` in
  `crates/runtime/macros-expand/src/ui.rs`.
- `when(cond_closure, then_closure, else_closure)` for `if` expressions that
  read at least one `signal.get()` (the reactive-`if` rewrite).
- Plain `if` for conditions with no `.get()` (chosen once at construction).

Children flow through the `ChildList` trait, which knows how to flatten an
`Element`, an `Option<T: IntoElement>`, a `Vec<Element>`, or a closure
returning one, into the surrounding slot.

### `jsx!`

Structurally equivalent to `ui!`: same emission backend, same `when(...)`
rewrite, same `.with_style` lifting, same `ChildList` flattening. Only the
surface grammar changes (`<Foo prop="x" expr={e}>...</Foo>`, `ref={r}`
lifted to `.bind(r)`).

The choice between `ui!` and `jsx!` is purely ergonomic; the framework sees
the same primitive tree either way. (Project convention: pick one per file
or example and stay in it — [idealyst-components](../../../.claude/skills/idealyst-components/SKILL.md) §9.2.)

### `stylesheet!`

Declares a themed stylesheet with discrete variants (`size`, `kind`, …),
continuous overrides (`padding`, `radius`, …), and interaction states
(`hover`, `pressed`, `focus`, `disabled`). The theme type is generic; apps
define `struct Theme` however they like. The macro emits:

- A `Style*` struct (the variant tuple).
- A `*_style()` function that resolves variant choices against the current
  theme into a `Rc<StyleRules>`.
- A per-state generator for interaction transitions.

`///` doc comments on the declared sheet land on the builder struct and its
entry fn; `#[cfg]` / lint attributes land on every generated item.

The macro does not own the theme; it operates against whatever token set
the consumer hands it via `runtime_core::install_tokens(...)` — which is
what both `AppTheme::install(...)` (a `#[derive(Tokens)]` theme) and
`idea_theme::install_theme(...)` forward to.

### `#[derive(Tokens)]`

Turns an ordinary struct into a token set: each field is a token (a
`Color`, `Length`, `f32`, or a `TokenLeaf` newtype) named by its
kebab-case field path, or a namespace (another derived struct, reusable
under several fields). With `#[tokens(default = path::to::fn)]` the struct
is a theme — installable (`AppTheme::install`, `set`, `follow_system`,
`install_reactive`), nameable as a `stylesheet!` vocabulary
(`pub Card<AppTheme>`, then `t.surface()` / `t.accent.soft_bg()` in a
block), and listed in the MCP catalog. It emits an accessor struct
(`AppThemeTokens<R>`), the `TokenField` / `Tokens` impls, and for a theme
the `TokenTheme` + `TokenVocabulary` impls, its const-evaluated name
table and the catalog registration. Attributes: struct-level `default`,
`prefix`, `vocabulary`, `as`, `computed(…)`; field-level `skip`,
`rename`, `as`, `flatten` (embed another set under its own names),
`app_background`. The contract (names, fallbacks,
install) is documented in `runtime_vocabulary::tokens` and
`docs/styling.md`.

The generated `*_style()` function memoizes resolved `Rc<StyleRules>` in a
**thread-local** `Rc<StyleSheet>` cache keyed by `(variant tuple, theme
identity)`. Repeat calls in the same component body are cheap; the second
`card_style(.size(.large))` returns the cached `Rc` without re-running the
resolver.

> **Constraint:** the cache is thread-local because the framework runs on
> a single thread per render (the web main thread, the iOS / Android main
> thread, the host thread for native targets). Driving `*_style()` calls
> from a worker thread (speculative renders, future server-side rendering,
> off-main-thread layout) will miss the cache and may also miss the
> installed theme, since `install_theme` writes into the same thread-local
> slot. If you need to compute styles off-thread, route through a snapshot
> of the resolved rules rather than calling the generator directly.

## Heuristics + limitations (deliberate)

- **Reactivity detection is syntactic**: `.get()` calls flag a closure as
  reactive. False positives (e.g. `HashMap::get`) waste work but don't break
  anything. Renamed imports or paths like `my::signal::get(s)` are not
  detected.
- **Primitive dispatch is by literal ident.** `text`, `button`, `view`,
  `when` (and the rest of `canonical_primitive`) are recognized by name
  only; renamed imports won't dispatch.
- **`vec![...]` and `children![...]` are special-cased** in the rewriter;
  other list-shaped macros are opaque.

These are call-site contracts, not bugs to fix; the macros are kept simple
on purpose. If you need a different convention, write your own front-end
macro that emits the same primitive calls (`docs/ui-layer.md` states the
contract a front-end macro must satisfy).

## Where to read more

- `docs/ui-layer.md`: the authoring surface, including the full `ui!` /
  `jsx!` grammar and the contract a new front-end macro needs to satisfy.
- `docs/styling.md`: what `stylesheet!` emits and how theme resolution
  works.

The `#[component]`-generated `BuildElement` glue and the reactivity-rewriter
shape are easy to inspect with `cargo expand` on any component in
`examples/welcome` or `websites/idea-ui-docs`.
