+++
title = "Implementing a Component"
order = 27
tags = ["components", "patterns", "reactivity", "best-practices"]
+++

# Implementing a Component

This is the end-to-end shape of a real idea-ui component — the template
every component in `crates/ui/idea-ui/src/components/` follows. [[components]]
covers what the `#[component]` macro records; this covers what *you* write.

Three pieces, always in this order:

1. a **props struct** wrapped with `#[props]` (reactive-by-default),
2. the **`#[component]` fn** — `&Props` for a leaf, owned `Props` for a
   container,
3. a **body** composed with [[ui]], plus tests.

## The full skeleton

```rust
use idealyst::{component, ui, ChildList, Element, IdealystSchema, Reactive};

// `#[props]` MUST sit ABOVE the derives — it rewrites the field types
// before `IdealystSchema` / `Default` see them.
#[idealyst::props]
#[derive(Default, IdealystSchema)]
pub struct BadgeProps {
    /// The text shown in the badge. `#[props]` rewrote this to
    /// `Reactive<String>`, so a call site may pass a literal, a
    /// `Signal<String>`, or `rx!(…)`.
    pub label: String,
    /// Semantic palette. Also became `Reactive<Tone>`.
    pub tone: Tone,
}

/// A small pill that labels or counts something.
#[component]
pub fn Badge(props: &BadgeProps) -> Element {
    let label = props.label.clone();
    ui! {
        text(style = badge_style(props.tone.clone())) { label }
    }
}
```

The call site never restates the wrapping — pass bare values, dispatch
coerces via `.into()`:

```rust
ui! {
    Badge(label = "New", tone = tone::Primary)   // static
    Badge(label = count_text, tone = tone::Danger) // count_text: Signal<String> → live
}
```

## 1. The props struct

### `#[props]` makes every data field reactive-by-default

`#[props]` (spell it `#[idealyst::props]` when `idealyst` isn't
glob-imported) rewrites each scalar **data** field `T` → `Reactive<T>`, so
a `ui!` call site can hand it a `Signal`/`rx!` and it carries through live —
without you hand-wrapping every field. A bare (non-signal) value stays a
zero-cost `Static` snapshot on the build-time fast path.

It **skips** shapes that aren't reactive data:

| Skipped | Why |
| --- | --- |
| `Handler`, `Rc`/`Arc`/`Box<dyn Fn…>`, bare `fn` | handlers, not sink-consumed data |
| `Element`, `Vec<…>`, `ChildList` | children have their own reactivity |
| `Ref`, `Bound`, `Bindable`, `RefFill`, `Action` | imperative handles |
| `Signal`, `Reactive`, `Rx` | already reactive (idempotent — never double-wraps) |

`Option<Inner>` is looked through: `Option<String>` →
`Reactive<Option<String>>`, but `Option<Rc<dyn Fn…>>` is left alone.

### Per-field overrides

- `#[prop(static)]` forces a bare `T` — use it for a genuinely build-time
  value or a non-`Clone` type.
- `#[prop(reactive)]` forces the wrap when the heuristic misses (e.g. a
  type alias hiding a data type, or a `Vec` you deliberately want live).
- `#[prop(example = expr)]` is the value an `idealyst docs` preview starts
  the prop at; it has no effect outside a docs build. See the
  "Generated docs and live component previews" guide.

They combine (`#[prop(static, example = 4)]`) and are stripped before the
struct is re-emitted. `default` is for inline props only; a struct's
defaults are its `Default` impl.

```rust
#[idealyst::props]
#[derive(IdealystSchema)]
pub struct ButtonProps {
    pub label: String,                     // → Reactive<String>
    pub tone: ToneRef,                     // → Reactive<ToneRef>
    pub on_click: Handler,                 // left alone (handler)
    pub children: Vec<Element>,            // left alone (children)
    #[prop(static)]
    pub icon_px: f32,                      // stays bare (build-time value)
}
```

### `Default`

Struct-literal dispatch needs a `Default`. Derive it when every field is
`Default`-able; otherwise hand-write `impl Default` (e.g. to seed
`tone: Reactive::Static(ToneRef::default())` or a non-`Default` starting
value). See `ButtonProps`/`CardProps` in the source for the hand-written form.

### `IdealystSchema` records the prop API for the catalog

Add `#[derive(IdealystSchema)]` and put a `///` doc comment on every field —
that derive is what flows the per-field docs (and any
`#[schema(constraint = "…")]` hint) into the MCP catalog so
`describe(kind: "component")` returns the full prop surface. Without it, the docs stay
in your source but never reach tooling.

## 2. The `#[component]` fn — signature tells the story

`#[component]` takes **exactly one parameter** and emits the dispatch glue:
the `pub type Name = NameProps` tag alias, the `BuildElement` impl, and an
`#[allow(non_snake_case)]` so the PascalCase fn name doesn't warn.

Pick the signature by whether the component owns children:

**Leaf / passive** — takes `props: &FooProps` (by reference). This is the
common case (Button, Checkbox, Divider, Tag):

```rust
#[component]
pub fn Divider(props: &DividerProps) -> Element { /* … */ }
```

**Container** — declare `#[component(children)]` and take **owned**
`props: FooProps`, so you can move `children: Vec<Element>` out and flatten
incoming fragments with `ChildList::append_to` before rendering (Card,
Center, Stack):

```rust
#[component(children)]
pub fn Card(props: CardProps) -> Element {
    let mut children: Vec<Element> = Vec::with_capacity(props.children.len());
    for c in props.children {
        ChildList::append_to(c, &mut children);
    }
    ui! { view(style = card_style()) { children } }
}
```

`ChildList::append_to` flattens a fragment (a child that is itself a list)
into flat siblings — this is the ONE legitimate `Vec<Element>` you build by
hand. Authoring *new* children in a push loop is not (see [[component-hygiene]]).

Other `#[component(…)]` args: `default(field = expr, …)` for per-field
defaults the invocation fills in, and `external` / `external(tag = "…")` to
mark the component for `idealyst export` (Web Component generation).

## 3. The body — compose with `ui!`

**Primitives are lowercase, components are PascalCase — strictly.** The leaf
primitives (`view`, `text`, `button`, `image`, `icon`, `text_input`,
`scroll_view`, `slider`, `toggle`, `link`, `overlay`, `presence`, `flat_list`,
`virtual_grid`,
`graphics`, …) are snake_case *only*. A PascalCase tag *always* routes to
`#[component]` dispatch — which is what lets a library define a component
named `Image`/`Link`/`Toggle` without the primitive shadowing it. Mirrors
React's `<div>` vs `<MyButton>`.

Build children **inside** the macro — `for`, `if`/`if let`/`match`, and
bare-identifier splats all work there:

```rust
ui! {
    view(style = list_style()) {
        if let Some(title) = header {
            text(style = header_style()) { title }
        }
        for row in rows {
            Row(label = row.name, tone = row.tone)
        }
    }
}
```

For a **reactive** `for` over a `Signal<Vec<_>>`, add a compile-time key so
reconciliation is stable: `for row in rows, key = row.id { … }`.

### Routing a reactive prop into its effect

Because `#[props]` made data fields `Reactive<T>`, a value can be static or
live. The idiomatic routing keeps the **static fast path** while letting a
live value re-run in place. Two shapes cover almost everything:

**Style-axis sink** (Divider, Stack, every idea-ui component) — a component
declares its styled sections with `component_styles!` (see [[design-systems]])
and hands a `Reactive` axis value straight to its slot. A static value takes
the build-time path (and premints); a live one re-resolves the style in place:

```rust
// `#[props(styles = DividerStyles)]` added `styles: DividerSlotStyles`.
let style = DividerStyles::root()
    .set(props.axis)                          // Reactive<DividerAxis> (Copy)
    .overridden(props.styles.root.as_ref());  // the per-instance override
ui! { view(style = style) {} }
```

**Structural branches** (Checkbox, Select) — when a prop change swaps
*which* elements render (not just their style), write `if` / `match`
**inside `ui!`**. A condition that reads `.get()` lowers to a reactive
branch that rebuilds when the condition changes; a missing `else` mounts
nothing, and a branch's nodes join the parent directly, with no box of their own:

```rust
let glyph = ui! {
    if value.get() {
        text { "✓" }
    }
};

ui! {
    view {
        trigger
        if open.get() {
            menu_panel(value, options.clone())   // a snake_case helper call is a child as-is
        }
    }
}
```

A multi-way choice is a `match` in the macro (`match zoom.get() { Zoom::Days
=> { … } Zoom::Months => { … } }`), and so is a choice keyed on a tuple
(`match (visible.get(), zoom.get()) { … }`). If only a node's **text**
changes, don't branch at all — use live text (`text { move || … }` or an
f-string `text { "{count} items" }`), which updates in place.

Don't hand-call `idealyst::when(…)` / `switch(…)`: those are what the
macro generates, and the `prefer-ui-control-flow` lint flags them. The macro
can't express only two shapes, and those sites keep the call with a reasoned
`// idealyst-lint-disable-next-line prefer-ui-control-flow -- <why>`:

- **static-prop fast path** — a branch picked by a value *derived* from a
  `Reactive<T>` prop (`src.is_some()`), where a static prop must build its
  branch with no reactive hole (`avatar.rs`, `tabs.rs`, `progress.rs`).
- **keyed rebuild of one shape** — one subtree rebuilt when a derived key
  changes (`pagination.rs` on `(page, total)`, `button.rs`). The `ui!`
  spelling would be a single-arm `match`, the same thing in disguise.

`ui!` already evaluates to an `Element` — the macro coerces its own output
through `IntoElement` — so an arm, a `return`, or a closure body hands it
back as-is. Never append `.into_element()` to a `ui!` block: it converts an
`Element` into itself. `.into_element()` belongs only on a primitive
*builder* chained outside the macro (`view(…).on_key_down(…)`).

> Depth note: the reactive **fast-path split** (static vs live, per-node
> foreground re-resolution, inline layers, tone-aware `extend` hooks) is
> where the hard components earn their length. When you need it, read
> `button.rs` and `card.rs` in `crates/ui/idea-ui/src/components/` — they're
> the fully-commented reference. Most components don't need more than the two
> shapes above.

### Optional callbacks: bind only when present

Handler props are `Handler` (`Handler<dyn Fn(String)>` with arguments), an
alias of `Rc<dyn Fn…>`. Callers make them with `handle(move || …)`, which
lets the handler create state its component owns, or write the closure
inline in `ui!` (`on_change = move |id| …`): an inline closure prop is made
with `handle` and takes its argument types from the prop.

For an `Option<Handler>`, attach the handler conditionally — an
unconditional closure that no-ops on `None` can block hit-test fall-through
on some backends:

```rust
if let Some(cb) = on_press {
    bound = bound.on_press(move || (cb)());
}
```

## 4. Tests

Every component ships with tests, and every bug fix ships with a regression
test named after the bug. Three things every test needs:

- **A world.** Signals and effects live in a reactive world, and a
  `Reactive` prop, a theme install, or a style closure all touch one. Wrap
  the body in `idea_theme::testing::with_test_world(|| …)` — it enters a
  fresh world and drops it afterwards. (`idea_theme::testing::commit()`
  flushes staged signal writes mid-test, when a test `set`s a signal and
  then reads the result.)
- **A theme.** `install_idea_theme(light_theme())`, inside the world, before
  building anything that resolves a stylesheet.
- **A way into the built tree.** A primitive is an `Element::Item` whose
  payload is type-erased, so a test can't pattern-match it directly.
  `idea_ui::test_support::classify` (`crate::test_support` inside idea-ui)
  downcasts one element to the normalized `P` mirror (`P::View`,
  `P::Text`, `P::Pressable`, …), and its `style` slot resolves to concrete
  rules with `.resolve()`, whether the style is static or reactive.

```rust
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, P};
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use idealyst::AlignItems;

    #[test]
    fn row_align_center_resolves_to_align_items_center() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let el = Stack(StackProps {
                axis: Reactive::Static(StackAxis::Row),
                align: Reactive::Static(StackAlign::Center),
                ..Default::default()
            });
            let rules = match classify(el) {
                P::View { style: Some(style), .. } => style.resolve(),
                _ => panic!("Stack renders a styled view"),
            };
            assert_eq!(rules.align_items, Some(AlignItems::Center));
        });
    }
}
```

Note the props are constructed with `Reactive::Static(...)` in tests — the
struct literal is post-`#[props]`, so the fields are the wrapped types. This
test runs in idea-ui's suite as `crates/ui/idea-ui/tests/guide_test_example.rs`
(with `idea_ui::` paths in place of `super::*` / `crate::`), so the example
can't drift from the harness.

## Checklist

- [ ] `#[idealyst::props]` sits **above** the derives.
- [ ] Data fields are bare (`#[props]` wraps them); handlers/children/refs
      are left as-is; non-reactive fields carry `#[prop(static)]`.
- [ ] `#[derive(IdealystSchema)]` + a `///` on every field.
- [ ] A `Default` (derived or hand-written).
- [ ] Leaf → `props: &Props`; container → `#[component(children)]` + owned
      `props: Props` + a `ChildList::append_to` flatten loop.
- [ ] Body is `ui!`; primitives lowercase, components PascalCase; children
      built inside the macro.
- [ ] Reactive props routed via the `Reactive::Static … / derived(...)` sink,
      reading `.get()` inside the closure; structural branches are `if` /
      `match` inside `ui!`, not hand-called `when` / `switch`.
- [ ] Tests present; bug fixes carry a named regression test.

See [[component-hygiene]] for the DO/DON'T rules, [[reactivity]] for signals
and effects, and [[styling]] / [[theming]] for the stylesheet surface these
components lean on.

## Naming finite component work

In idea-ui, declare `#[prop(static)] pub test_id: Option<&'static str>`.
Keep the id on the interactive primitive, or use `idea_ui::testing::tag`
for a built surface. Derive nested ids with `idea_ui::testing::part`.
Observe an existing loading signal through `idea_ui::testing::loading`.
Finite animations hold the component id and the moving part id together.
The Switch and Modal components show how an animator owns both guards.
