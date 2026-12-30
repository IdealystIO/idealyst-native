+++
title = "Authoring Components"
order = 25
tags = ["components", "core"]
+++

# Authoring Components

`#[component]` turns a free function into a reusable composable. The macro handles three things at once: it rewrites the body for reactivity, generates the dispatch glue `ui!`/`jsx!` use (a `Name` tag alias plus a `BuildElement` impl on its props — no per-component `macro_rules!`), and registers a `ComponentEntry` in the MCP catalog so AI/tooling can discover it.

> **Before hand-rolling composite UI, check for an SDK.** Tables/grids,
> code panels, rendered markdown, maps, SVG, and web views all ship as
> first-party extension SDKs — don't rebuild a table out of
> `view`/`text` or a code panel out of styled spans. Run `list(kind: "sdk")` /
> `describe(kind: "sdk")` (or read the [[sdks]] guide) first: `table`, `codeblock`,
> `markdown`, `maps`, `svg`, `webview`, `toolbar`, `video`. Each needs an
> explicit registration step — an unregistered payload panics at realize;
> see the sdks guide's "Registering extension SDKs".

## A minimal component

A component takes **exactly one** parameter — a props struct (`&Props` for a
leaf, owned `Props` for a container). See [[idiomatic-components]] for the full
authoring shape; here's the smallest form:

```rust
use idealyst::{component, ui, Element, IdealystSchema};

#[derive(Default, IdealystSchema)]
pub struct GreetingProps {
    /// Who to greet.
    pub name: String,
}

#[component]
pub fn Greeting(props: &GreetingProps) -> Element {
    let name = props.name.clone();
    ui! {
        text { "Hello, {name}!" }
    }
}
```

Inside `ui!` elsewhere:

```rust
ui! {
    view {
        Greeting(name = "World")
    }
}
```

Dispatch is transform-free: the call site `Greeting` resolves to the verbatim `Greeting` props-type alias `#[component]` emits — no case conversion. The function name, that tag-alias type, and the `ui!`/`jsx!` call site are all the same PascalCase identifier ([[ui_naming_convention]]). `#[component]` suppresses the `non_snake_case` lint so PascalCase fns don't warn.

## Documenting components and props

Documentation is plain Rust doc comments — there's no separate doc format.

- **Component docs**: a `///` doc comment on the `#[component]` function. It flows to the component's catalog entry and is what `describe(kind: "component")` returns + what `list(kind: "component")` shows as the one-line `summary`.
- **Prop docs**: a `///` on each prop. On a parameter (inline props) it needs nothing else. On a field of a props struct it is captured **only when the struct derives `IdealystSchema`** — that derive is what records the per-field docs (and optional `#[schema(constraint = "…")]` hints) into the catalog. Without it, the prop docs stay in your source but never reach the catalog.

```rust
use idealyst::{component, ui, Element, IdealystSchema};

/// Props for the [`Card`] component.
#[derive(Default, IdealystSchema)]
pub struct CardProps {
    /// Card title displayed in the header.
    pub title: String,
    /// Optional secondary line under the title.
    #[schema(constraint = "max 80 chars")]
    pub subtitle: Option<String>,
}

/// A titled surface that groups related content.
///
/// Lines after the first become the component's full docs; the first
/// line is its catalog `summary`.
#[component]
pub fn Card(props: &CardProps) -> Element {
    let title = props.title.clone();
    ui! {
        view() {
            text() { title }
            // ...
        }
    }
}
```

Notes:
- `#[derive(Default)]` is already required by `#[component]` dispatch — just add `IdealystSchema` alongside it.
- `#[schema(constraint = "…")]` is an optional free-form hint (e.g. a range, a max length); it surfaces as the field's `constraint`.
- The MCP catalog inlines the schema's per-field docs/constraints into the component's `params[].schema`, so `describe(kind: "component")` returns the full prop API — docs, types, and constraints — in one place.

### Enforcing docs at compile time — the `strict-docs` feature

Turning on `idealyst`'s `strict-docs` feature makes the **compiler** reject undocumented surface:

- a `#[component]` with no `///` →
  `error: component \`Card\` is missing documentation. Add a \`///\` doc comment …`
- a field of an `#[derive(IdealystSchema)]` struct (or an enum variant) with no `///` →
  `error: prop \`subtitle\` is missing documentation. Add a \`///\` doc comment …`

This is a deliberately strict gate — not the everyday workflow — for catching gaps at build time instead of in a later catalog audit. It's off by default; enable it per build (`cargo build --features idealyst/strict-docs`, or expose your own `strict-docs = ["idealyst/strict-docs"]` passthrough) — typically in CI.

Two things to know:
- It's independent of `mcp`: you can enforce docs without building a catalog. (The `IdealystSchema` derive resolves under either feature.)
- Because Cargo unifies features across the whole build, `strict-docs` applies to **every** macro expansion in the dependency graph — including component libraries you depend on. Enable it when your whole component graph is documented; a dependency with an undocumented component will fail the build too.

### Prop coercion — never write `.into()` at the call site

The DSL coerces every prop value into its field type via `.into()` (it builds the props struct literal for you). So you pass the bare value and dispatch does the conversion:

```rust
ui! {
    Typography(content = "Hello", kind = typography_kind::H1)   // not H1.into()
    Tag(label = label_string, tone = tone::Primary)              // not tone::Primary.into()
}
```

Writing `.into()` yourself (`kind = typography_kind::H1.into()`) is a compile error — it double-converts (`(H1.into()).into()`), which is ambiguous. Pass the value bare.

An unsuffixed float literal needs no suffix either: `Card(inset = 16.0)` lands in an `f32`, `f64`, `Option<f32>` or `Reactive<f32>` field as written. The macro picks `f64` when the field takes it and `f32` otherwise, so the literal never relies on rustc's `float_literal_f32_fallback` (a future hard error). This also holds for `#[prop(default = 2.5)]` and `#[component(default(gap = 4.5))]`.

### Required props — a type with no `Default`

Every prop can be left out of a call, so an inline prop's type needs a `Default`. A view over a model row, a handle struct, an enum with no natural first value, a `Memo<T>` or an `Element` has none: mark that parameter `#[prop(required)]`.

```rust
#[component]
fn MemberRow(#[prop(required)] member: Member, note: String) -> Element {
    ui! { text { member.name.clone() } }
}

ui! { MemberRow(member = m, note = "on shift") }
```

A call that leaves `member` out does not compile, and the error names the prop and the component. A required prop is static (pass a `Signal`, `ReadSignal` or `Memo` type for a value that changes) and takes no `default`. A parameter whose type has no `Default` and has neither attribute gets an error that names both fixes.

### Events — sending data up with `Event<T>`

Props carry data down. To tell the caller something, declare an `Event<T>` and emit it; the caller binds `on_<name>`:

```rust
#[component]
fn Checkbox(checked: bool, change: Event<bool>, #[prop(args(x, y))] dragged: Event<(f32, f32)>) -> Element {
    ui! { pressable(on_click = move || change.emit(!checked.get())) { … } }
}

ui! { Checkbox(checked = done, on_change = move |v| done.set(v), on_dragged = move |x, y| place(x, y)) }
```

- `Event<()>` carries nothing (`e.emit(())`); several values are one tuple. `args(x, y)` names them for tools.
- It is unset until bound, so never write `Option<Event<T>>`. `emit` on an unset event does nothing; `is_set()` says whether anyone listens. `#[prop(required)]` makes an unbound event a compile error.
- A param that already starts with `on_` keeps its name (`open: bool` beside `on_open: Event<()>`). In an explicit `#[props]` struct, write the field as the caller binds it (`pub on_change: Event<bool>`).
- It is `Copy`: use it in several closures without cloning.
- The caller may bind a closure with the payload whole (`|p|`), a tuple by field (`|x, y|`) or no argument, an `Rc<dyn Fn(T)>` or an `Option` of one, its own `Event<T>`, or a `handler!`. An event also fills an `Rc<dyn Fn(T)>` prop and a primitive's handler (`pressable(on_click = remove)`).
- `handler!(…)` writes a handler as data: `remove` (pass the payload on), `change(checked.not())`, `rename(id, payload)` or `payload.0`, `save(form_id)`, `navigate("settings")`, `open_url(url)`, or a list `[save(form_id), close]`. Values are read when the event fires, so pass a prop or signal without `.get()`. For logic, write a closure.
- `#[component(declarative)]` takes those forms without `handler!` (`on_click = [save(id), remove]`). A function it calls is marked `#[declarative_fn]`: owned arguments, not `async` or generic, returns nothing. `#[declarative_fn(name = "toast.show")]` names an action.
- A `#[component(declarative)]` takes overrides as `#[prop(static)] styles: PillSlotStyles` and must apply them on each binding of its own slots: `style = PillStyles::root().set(tone).overridden(styles.root.as_ref())`. An optional id is `#[prop(static)] test_id: Option<&'static str>`, passed as `view(test_id = test_id)`.
- A handler returns nothing. Send pending and failed states back down as props (`mutation` holds them). A callback that must answer stays an `Rc<dyn Fn(…) -> R>` prop.

### Slots — UI passed in with `Slot<T>`

A `Slot<T>` parameter (`use idealyst::slot::Slot`) is a builder for UI the
caller supplies; `Children` (`Vec<Element>`) takes the rest of the block.

```rust
#[component]
fn ContactList(
    contacts: Vec<Contact>,
    header: Slot,                                  // place it: `header`
    #[prop(args(contact))] row: Slot<Contact>,     // build it: `row.build(contact)`
    children: Children,
) -> Element { … }

ui! {
    ContactList(contacts = contacts) {
        slot header { Heading(content = "Team") }
        slot row(contact) { text { contact.name } }
        text { "Everything else is children." }
    }
}
```

An unset slot draws nothing and `header.is_set()` says whether it was
filled; `#[prop(required)]` makes an unfilled one a compile error. The
same `slot name { … }` syntax fills `Element`, `Option<Element>`,
`Rc<dyn Fn() -> Element>` and builder types with `From<closure>`. A fill is
a `move` closure, so it takes the values it names. A tuple's fields bind
one by one (`slot cell(row, column)`).

### Reactive props — live text with `Reactive<T>` and `rx!`

A prop typed `Reactive<T>` can carry either a static value or a live one, decided by the value's TYPE (no `.get()` scanning):

```rust
pub struct LabelProps {
    pub content: Reactive<String>,   // static OR live
}
```

```rust
ui! {
    Typography(content = "Static")                       // From<&str>  → static
    Typography(content = title_signal)                   // From<Signal> → live
    Typography(content = rx!(format!("{}×", count.get()))) // rx!         → live (computed)
}
```

`rx!(expr)` wraps a computed expression as a live value (a `LiveValue`, which converts into the prop); a bare `Signal<String>` is live too. The component renders it with plain `text(props.content)` — a live value re-paints just that text node when its signals change, with no parent rebuild. idea-ui's `Typography` (`content`), `Button`/`Badge`/`Tag` (`label`), and `Alert` (`title`) all take `Reactive<String>`.

**A `Reactive` is a `Copy` handle.** Like a `Signal`, it points into the world's arena, so it is `Copy` for every `T` (a `String`, a `Vec`) and a component can move the same prop into several closures without `.clone()`. Its value lives as long as the scope that made it (the caller's component, branch or keyed row) and is freed with it; reading a `Reactive` that outlived its scope panics with `idealyst[stale-signal-handle]`, and making one with no world entered panics like `signal()` does (tests wrap their props in `World::new().enter(…)`). To branch on what a prop holds, match its `live()`: `match props.tone.live() { LiveValue::Static(t) => …, LiveValue::Dynamic(f) => … }`, or ask `is_static()` / `static_value()`. It has no `==`: `size.eq(TabSize::Sm)` gives a `Reactive<bool>`, one of the combinators in [[reactivity-in-depth]] (`.not()`, `.and(b)`, `.select(x, y)`, …).

**Data holds a `LiveValue`, not a `Reactive`.** A struct of data (a `SelectOption`, a `Tab`, a `MenuEntry`, an `Action`) is often built outside any build (in a fetch continuation, in a handler) or kept in a `Signal<Vec<…>>` longer than the build that made it. A `Reactive` handle can't serve there, so those fields are `LiveValue<T>`: the same fixed-value-or-closure choice as an owned, `Clone` value with no lifetime of its own. It converts from a value, `&str`, a `Signal`, `ReadSignal` or `Memo`, and `rx!(…)` builds one, so `SelectOption::new("id", "Label")` and `Tab::new(id, rx!(…))` read as before. A `LiveValue` turns into a `Reactive` where a prop wants one (`.into()`, owned by the scope current then); a `Reactive` gives its contents as a `LiveValue` with `live()`. Keep a prop's `Reactive` in data that outlives the build and the next read panics with `idealyst[stale-signal-handle]`.

**Forwarding a prop.** An inline `label: String` parameter arrives as a `Reactive<String>`. Passed on to another component's `Reactive<String>` prop it stays live. Passed to a plain `String` field (`SheetCheckRow(label = label)` where `SheetCheckRow` takes `#[prop(static)] label: String`), it fails with ``the trait `From<Reactive<String>>` is not implemented for `String` ``. Pick one of:

- declare your own parameter `#[prop(static)] label: String`, when the value never changes after the call;
- pass `label = label.get()`, a snapshot that will not follow later changes;
- make the receiving prop `Reactive<String>` (drop its `#[prop(static)]`), when it should follow them.

## Rendering collections

Two mechanisms render a list of items; pick by size and volatility:

- **Keyed `for` inside `ui!`** — the default for small/bounded collections.
  The loop header iterates the `Signal<Vec<T>>` ITSELF (never `items.get()`,
  which freezes a build-time snapshot that never re-renders). The `key =`
  expression drives reconciliation: rows are moved/reused rather than rebuilt
  when the collection reorders.

  ```rust
  ui! {
      for item in items, key = item.id {
          Row(label = item.title.clone())
      }
  }
  ```

- **`flat_list` primitive** — for long or unbounded collections that scroll
  on ONE axis. It windows rendering to the visible range (virtualization), so
  10 000 rows cost what ~20 do. Use it whenever the item count is user-driven
  and can grow.

- **`virtual_grid` primitive** — for collections that scroll on **both** axes:
  a spreadsheet, a schedule grid, a pivot table. Columns have author-chosen
  widths whose sum exceeds the viewport, rows likewise, and only the cells
  overlapping the viewport are mounted — so a 364-column × 30-row schedule
  (10 920 cells) mounts a few dozen.

  Do NOT reach for `flat_list(...).lanes(Lanes::Fixed(n))` for this. Lanes
  *divide* the viewport's cross extent (they're a wrap model, like CSS
  `auto-fill`), so 364 lanes means 364 one-pixel columns, not a scrollable
  second axis. Lanes are for a responsive photo grid; `virtual_grid` is for a
  table.

  ```rust
  virtual_grid(
      move || days.get().len(),      // columns
      move || crew.get().len(),      // rows
      |_col| 120.0,                  // column width
      |_row| 44.0,                   // row height
      move |c, r| cell_id(c, r),     // stable identity
      move |c, r| ui! { ScheduleCell(day = c, crew = r) },
  )
  // Row 0 (the day header) and column 0 (the crew names) hold still.
  .frozen(FrozenPanes { top: 1, left: 1, ..FrozenPanes::NONE })
  ```

  The grid fills its parent by default. To make it fit its content (for
  example exactly as tall as its rows, scrolling sideways), style it
  `flex_grow: 0` + `flex_basis: auto`. Its height then includes the
  horizontal scrollbar wherever scrollbars take space, so don't pin a
  parent to `rows × row_height` with a scrollbar allowance. Cap it with
  `max_height`.

  To know what is visible (how many columns fit, column widths that fill
  the visible width, how close the view is to an edge), read the grid's
  scrollport from its handle instead of measuring a wrapper view. A wrapper
  counts a classic scrollbar as visible content.

  ```rust
  let visible = signal(Scrollport::default());
  virtual_grid(/* … */).on_handle(move |grid| {
      // Called now, then whenever the grid resizes or a scrollbar
      // appears, hides or changes style. Keep `sub` alive (a Ref slot,
      // or a holder dropped in `on_scope_drop`).
      let sub = grid.on_scrollport(move |port| visible.set(port));
      /* hold `sub` */
  })
  ```

  `Scrollport { width, height }` is the box the cells show through, and
  `scrollbar_width` / `scrollbar_height` are what the vertical and the
  horizontal bar took from it. Where scrollbars overlay the content (iOS,
  Android, macOS's default, overlay-scrollbar browsers) both are `0` and
  the scrollport is the grid's whole box. `grid.scrollport()` reads it
  once (`None` before layout). Don't feed it back into the grid's own
  height; fit the grid with the styles above.

  Sizes are per-column and per-row (a cell's box is their intersection), and
  author-supplied — there is no measure-on-mount mode, because a measured cell
  height would have to agree with its whole row. The size closures are
  reactive: a width read from a signal re-lays the grid out.

  For a large grid, build it with `virtual_grid_recycled(…, reuse_class,
  render)` instead: `render` receives the cell's position as a signal, so a
  cell that scrolls out is pointed at one that scrolls in and keeps its
  native views. `reuse_class(col, row)` groups cells built alike; the cell's
  content must read its position (and its data) reactively.

  Freeze header rows, footer rows and edge columns with
  `.frozen(FrozenPanes { top, bottom, left, right })`: a frozen row still
  scrolls sideways, a frozen column vertically, a corner holds still, and
  frozen cells draw above the ones scrolling beneath them (give them a
  background). Don't put `position: Sticky` on a grid cell — the engine
  places cells itself. For a data TABLE, use idea-ui's
  `Table(virtualized = Some(VirtualRows::new(…)))`, which does all of this
  with the table's look, selection and sorting. `VirtualRows::text(…)` (text
  cells) and `VirtualRows::reusing(…)` (content that reads its row) keep a
  reused cell's content instead of rebuilding it as the table scrolls.

  To fade a page in, apply opacity directly to the existing body cells.
  The callback reads signals and the current zero-based row index, including
  after recycling. The header is unaffected. Under `cards_below`, the card
  takes the opacity. Use `hidden` to remove a row from layout.

  ```rust
  let rows = rows
      .row_opacity(move |i| if arriving.get().contains(&i) { 0.25 } else { 1.0 })
      .row_opacity_transition(Transition::new(180, Easing::EaseOut));
  ```

Never assemble rows by pushing into a `Vec<Element>` outside the macro — that
defeats keyed reconciliation and hides the children from reactive-scope
inference. See `describe(kind: "primitive", name: "flat_list")` for its props.

> Compile-checked, copy-pasteable examples exist for these patterns:
> `list(kind: "recipe")` / `describe(kind: "recipe")` — the canonical reactive list is
> `keyed_list_add_remove`, the canonical form is `input_with_submit`.

## Accessibility

Every primitive accepts a11y props (`a11y_label`, `a11y_role`, `a11y_hint`,
`a11y_hidden`, `a11y_heading_level`) and each primitive's builder exposes the
same as methods (`.a11y_role(Role::Header)`). Highlights of
`idealyst::accessibility::Role`: `Header`, `Link`, `List`, `ListItem`,
`Button`. `a11y_heading_level = 2` makes an element a level-2 heading (web
`aria-level`), for a page outline: one level 1 per page, 2 per section.

The rule that trips people: **visual style does not imply semantics** — but
the framework closes the common gap for you. idea-ui's `Typography` with a
heading `kind` (`display`, `h1`…`h6`) auto-attaches `Role::Header` (and
`h1`…`h6` their level; override with `a11y_heading_level`), so a
titled heading is a real heading to screen readers, locators, and the
arena's platform-truth checks (override with `a11y_role = Some(Role::Text)`
for large-but-not-a-heading text). For a bare `text()` primitive there's no
such inference — set `text(title).a11y_role(Role::Header)` yourself. And
icon-only buttons always need an explicit `a11y_label`.

## Methods — imperative handles

When a parent needs to imperatively poke a child (`.focus()`, `.scroll_to_top()`, `.reset()`), mark nested fns with `#[method]`:

```rust
#[component]
pub fn Counter() -> Element {
    let value = signal(0);

    /// Reset the counter to zero.
    #[method]
    fn reset() { value.set(0); }

    /// Bump the counter by `n`.
    #[method]
    fn bump_by(n: i32) { value.update(|v| *v += n); }

    ui! { /* ... */ }
}

// Caller — the ordinary tag form binds via the auto-injected prop:
let h: Ref<CounterHandle> = Ref::new();
ui! { Counter(bind_to = h) }
h.get().map(|c| c.bump_by(3));   // .get(), not .with() — methods write signals
```

The macro generates a sibling `CounterHandle` type with the methods as accessors, auto-injects a `bind_to: Option<Ref<CounterHandle>>` prop, and emits one `MethodEntry` per method into the MCP catalog. No `pub`, no `&self` (state comes from the closure over the component body). Methods return `()` only — they are **commands**; expose reads as signals.

## Animations

`animated!(...)` declares an `AnimatedValue` in the component body. The MCP walker captures these so the catalog reflects every animation the component owns:

```rust
#[component]
pub fn Fader(props: &FaderProps) -> Element {
    let opacity = animated!(0.0_f32);
    // ... animate opacity, bind it into a style ...
}
```

## What gets recorded in the catalog

For every `#[component]`:
- The function's name, module path, file/line.
- Doc comments (concatenated, one entry).
- Parameter list (names + pretty-printed types).
- The `composes` graph — every `Foo` / `<Foo>` you reference inside `ui!`/`jsx!`.
- Per-prop docs: on each `params[]` for inline props; for a props struct that derives `IdealystSchema`, with types and constraints in `params[].schema`.
- Every `MethodEntry` from a `#[method]` fn.
- Every `AnimationEntry` from `animated!(...)` calls.

This metadata is what makes the catalog actionable for AI authoring. The more thoroughly you doc-comment your components, the better the catalog gets — without you having to maintain a separate docs site.
