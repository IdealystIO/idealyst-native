+++
title = "Component Hygiene"
order = 45
tags = ["components", "patterns", "best-practices"]
+++

# Component Hygiene

Components in this framework have one canonical shape. New or modified
components conform to it — these are the rules a generated component
should already follow, not a cleanup pass for later.

## Declare with `#[component]`

Always declare a component with the [[component]] attribute. It
generates the props struct's `BuildElement` impl, the
`pub type Tag = TagProps` alias that makes `Tag(...)` work as a
[[ui]] call site, and the `Default` glue struct-literal dispatch needs.
Don't hand-roll `BuildElement` impls, builder methods, or a
`pascal_to_snake` shim — if the macro can't express what you need, grow
the macro (`#[component(children)]` for containers,
`#[component(default(field = expr))]` for non-`Default` starts).

Name container fns PascalCase to match the tag (`fn Card`, not
`fn card`). The fn-call form `Card(props)` and the struct-literal form
`ui! { Card(...) }` both work.

## Render with `ui!` (or `jsx!`)

Compose the tree with [[ui]]. [[jsx]] is a fine peer — pick one per
file and stay in it; don't mix `ui!` / `jsx!` / hand-built `Element` in
one component without a documented reason.

**Primitives are lowercase, components are PascalCase — strictly.**
The leaf primitives ([[view]], [[text]], `button`, `image`, `icon`,
`text_input`, `scroll_view`, `slider`, `toggle`, …) are snake_case
*only*. A PascalCase tag always routes to `#[component]` dispatch, which
is what lets a library define a component named `Image` / `Link` /
`Toggle` without the primitive shadowing it. Mirrors React's `<div>` vs
`<MyButton>`.

**`ui!` is already an `Element`.** The macro coerces its output through
`IntoElement`, so `ui! { … }` can be returned, matched on, or handed to a
`switch` arm directly. Don't write `ui! { … }.into_element()` — `impl
IntoElement for Element` is the identity, so the call does nothing but
teach the next reader that it is needed. (One app measured 811 of them —
three quarters of its `.into_element()` calls — every one a no-op.)
`.into_element()` is only real on a primitive builder chained outside the
macro, and most of those are the hand-built trees the next section is
about.

## Build children inside the macro

Don't assemble a `Vec<Element>` outside the macro and splat it in to
populate a parent. `ui!` supports `for item in items { … }` iteration,
`if` / `if let` / `match` branches, and bare-identifier child splats —
use those.

```rust
// NO — children built ad-hoc outside the macro
let mut kids = Vec::new();
kids.push(ui! { Foo() });
kids.push(ui! { Bar() });
ui! { view { kids } }

// YES — children live where they're rendered
ui! {
    view {
        Foo()
        Bar()
        for item in items {
            Row(label = item.name)
        }
    }
}
```

The out-of-macro push loop defeats keyed reconciliation, hides children
from reactive-scope inference, and obscures the tree. The one legitimate
`Vec<Element>` shape is a container component that accepts
`children: Vec<Element>` as a prop and flattens incoming fragments with
[[children]] / `ChildList::append_to` before splatting — that's about
flattening *received* children, not authoring new ones in a loop.

## Conditionals and iteration belong inside the macro

If a child only sometimes appears, express it with `if` / `if let` /
`match` *inside* `ui!` — not by conditionally pushing into a `Vec`
before the macro call, and not by hand-calling `idealyst::when(…)` /
`switch(…)` (the functions `ui!` lowers a reactive `if` / `match` to). Same
for iteration: `for … { … }` inside the macro is the standard form.

The macro can't express only two shapes, and those keep the direct call
with a reasoned suppression: a **static-prop fast path** (a branch picked by
a value derived from a `Reactive<T>` prop, built with no reactive hole when
the prop is static) and a **keyed rebuild of one shape** (one subtree
rebuilt when a derived key changes). A choice between different shapes is
always a `ui!` `match`, even over a tuple key. See [[idiomatic-components]].

## Effects: `effect!` in the tree, `watch` outside it

Inside a component body, write side effects with [[effect]]. The macro
inserts the `move ||`, tracks dependencies by what the body reads (no deps
array), and is owned by the surrounding scope — there is no handle to bind.

```rust
let count = signal(0);
effect!({
    log::info!("count is {}", count.get());   // re-runs when count changes
});
```

For reactivity wired up **outside** the component tree — app init, an async
callback, a platform/service install — use `watch(…)` instead. It returns a
caller-owned `Subscription`: store it where its lifetime should match (a
struct field, the owning service), or `Subscription::leak()` it for a
process-lifetime pin. `effect!` debug-asserts a scope is active, so using it
out-of-tree fails loudly rather than silently cancelling.

The raw `Effect::new` constructor is private to the framework (`pub(crate)`) —
writing it in author code is a compile error, by design. Reach for `effect!`
or `watch`, never it. Pair either with
`on_cleanup(...)` for teardown — it fires before the next re-run and on
disposal. Don't reach for `mem::forget` to keep an effect alive; that's what
scope adoption and `Subscription::leak()` are for.

## Optional callbacks: bind only when present

For `Option<Rc<dyn Fn()>>` props, attach the handler conditionally
rather than wiring an unconditional closure that silently no-ops on
`None`:

```rust
if let Some(cb) = on_press {
    bound = bound.on_press(move || (cb)());
}
```

A silent no-op handler can block hit-test fall-through on some backends
and confuses event-routing assertions.

## Promote a helper to a component when it grows

A snake_case `fn xyz() -> Element` is fine as a one-off, prop-less,
single-call-site helper. The moment it takes a parameter, gets a second
call site, or grows variants, promote it to a `#[component]` so call
sites use struct-literal syntax (`Phones(variant = …)`) instead of
positional arguments. Don't grow positional helper signatures.

## Catch drift automatically: `idealyst lint`

Several of the rules above are machine-checkable, and the `idealyst lint`
command checks them over your source:

- `prefer-signal-fn` / `prefer-memo-fn` / `prefer-effect-macro` —
  flags drift from the canonical reactive surface: signal creation and
  memoization are plain **functions** (`signal(value)`, `memo(move || …)`;
  redundant `Signal::new` and the removed `signal!` / `memo!` macros all
  get flagged), while `effect!` is a real macro — it wraps a bare block
  in a `move` closure and expands to the scope-owned `Effect::scoped`
  (the raw `Effect::new` is sealed — the "my signal stopped updating"
  footgun).
- `prefer-ui-macro` — flags elements built by hand instead of `ui!` /
  `jsx!`: a primitive constructor called directly (`idealyst::view(…)`,
  `glue::text(…)`, `builders::view()`, or a bare `view(…)` / `text(…)` the
  file imports from the framework), `BuildElement::build`, and the old
  `Element::View { … }` literal.
- `prefer-ui-control-flow` — flags a hand-called `idealyst::when(…)` /
  `switch(…)` (also inside `vec![…]`, or bare when the file imports it).
  Write `if` / `match` inside `ui!`; for the two shapes above, suppress
  with the reason:
  `// idealyst-lint-disable-next-line prefer-ui-control-flow -- keyed rebuild of one shape`.
- `component-pascal-case` — flags a `#[component]` fn that isn't
  PascalCase.
- `prefer-component` — flags a free fn that composes a tree and returns
  `Element` but has no `#[component]` (`fn user_row(name: String) ->
  Element`). Called positionally, it bypasses `ui!` dispatch and
  `Reactive<T>` props, and grows a positional signature with every option.
  Annotate it and call `UserRow(name = …)` inside `ui!`. Not flagged: a fn
  used as a value (the `app` entry fn, a screen, a render callback), a
  zero-arg helper called from one place, methods, and tests.
- `prefer-list-states` — flags a list's loading, empty, error or
  no-results states drawn by hand in one `ui!` tree (two `StateMessage`s,
  or one beside a `Spinner`). idea-ui-layout's `ListStates` draws all of
  them in the screen's own words; see the [[layouts]] guide.
- `snapshot-condition` — flags the hoisted-snapshot trap: a `let` whose
  initializer does a bare `.get()` used later as a `ui!` `if` condition
  (the branch silently never updates). Fix with `memo(move || …)`, inline
  the `.get()`, or declare an intentional snapshot with `.peek()` — the
  untracked read on a `Signal` / `ReadSignal` / `Memo`. (`.get_untracked()`
  exists only on the `Reactive<T>` prop wrapper; on a signal it does not
  compile.) Nothing warns at runtime: a component body is untracked by
  construction, so the lint is the guardrail.

Every rule is individually configurable (`off` / `warn` / `error`) in
`idealyst-lint.toml` and suppressible inline with
`// idealyst-lint-disable-next-line <rule> -- <reason>` (everything after
` -- ` is prose; give it whenever the suppression marks a deliberate
exception). Run `idealyst lint --rules`
to list them. The same engine drives a rust-analyzer
`check.overrideCommand` so the findings appear as inline editor squiggles
— see `crates/tools/lint/README.md`. For a build that must never compile a
misnamed component, the `strict-naming` Cargo feature turns
`component-pascal-case` into a hard `compile_error!`.

See [[components]] for the component model and [[reactivity]] for the
state and effect APIs the rules above lean on.

## Robot coverage

Check that a component's optional `test_id` reaches its root or action
target. Exercise the loading or animation state under host-mock and check
that exact waits for the component and moving parts clear on completion
and cancellation. Keep endless indicators out of these waits. Follow
`idea_ui::testing::part` for derived ids and preserve explicit item ids.
