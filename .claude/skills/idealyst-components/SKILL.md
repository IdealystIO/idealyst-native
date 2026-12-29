---
name: idealyst-components
description: Author or review Idealyst components in this repo, including idea-ui. Covers component macros, props, children, reactive rendering, callbacks, labels and tests.
---

# §9 Component implementation standards

Use the [worked guide](../../../crates/mcp/catalog/guides/idiomatic-components.md) and [reactivity skill](../idealyst-reactivity/SKILL.md) alongside these rules. Example filenames below are in [idea-ui components](../../../crates/ui/idea-ui/src/components/).

## §9.1 Declare components with `#[component]`

Use a PascalCase function matching the tag. Prefer inline props.

```rust
#[component]
pub fn Badge(label: String, #[prop(default = 3)] count: i32) -> Element {
    ui! { text { move || format!("{} ({})", label.get(), count.get()) } }
}
```

[Inline expansion](../../../crates/runtime/macros-expand/src/inline_props.rs) generates props, Default, BuildElement and the type alias that lets a tag and function share a name. The macro allows `non_snake_case`. Extend the macro for missing functionality. Avoid manual dispatch, custom builder glue, name conversion and central registries.

- Ordinary data becomes `Reactive<T>`. [Wrapping rules](../../../crates/runtime/macros-declarative/src/props.rs) skip handlers, elements, vectors, handles and signals, looking through `Option`. Force a choice with `#[prop(static)]` or `#[prop(reactive)]`.
- Send data up with `Event<T>`: `change: Event<bool>` is bound as `on_change` and emitted with `change.emit(v)`. It is unset until bound, so never an `Option`. See [Events](../../../docs/component-patterns.md#events-data-going-up).
- Set inline defaults with `#[prop(default = expr)]`. For a model, element or memo without a default, use `#[prop(required)]`. It passes the declared type through and excludes a default. Both tag macros check required fields at compile time. A `children: Children` (`Vec<Element>`) parameter receives the block. UI the caller passes in is a slot: a `Slot<T>` parameter (`idealyst::slot::Slot`), filled with `slot name(arg) { … }` inside the block (docs/component-patterns.md §5).
- Use explicit props for schema derives, preview controls or custom defaults. Put `#[props]` above derives, document each field and derive or implement `Default`. The [dispatch glue](../../../crates/runtime/macros-expand/src/invocation_macro.rs) implements `BuildElement` and aliases the tag to the props type. `#[component(default(field = expr))]` customizes tag defaults. See `Divider(props: &DividerProps)` for a borrowed leaf and `#[component(children)]` with owned props in `Card`. The owned signature lets the body move children. The `children` attribute documents the intent. Use `#[component(external)]` for Web Component export. Direct function calls follow the actual Rust signature.

## §9.2 Render with `ui!`

Use one syntax throughout a component. Keep consistent `jsx!` files in that style. Explain departures in teaching examples or document the technical limitation and link its issue. Both macros produce an `Element`. Omit redundant `.into_element()` even in examples. A standalone builder can still need conversion.

Use lowercase primitive tags such as `view`, `pressable`, `text_input`, `text_area` and `keyboard_avoiding_view`. See the [canonical list](../../../crates/runtime/macros-parse/src/primitives.rs). PascalCase tags such as `Image` and `Link` dispatch to components via `BuildElement`. Convert stray primitive spellings as you edit. A clickable box with children is `pressable(on_click = …, disabled = …) { … }`, not `{ pressable(vec![…], f) }`; convert that builder form in files you touch.

Pass reactive props directly to compatible sinks (see `divider.rs`). When splitting a static fast path from a live one, match the prop's `live()` (`LiveValue::Static(v)` / `LiveValue::Dynamic(f)`) and read the dynamic source inside the tracked closure. A `Reactive` is a `Copy` handle owned by the scope that made it: move it into closures without `.clone()`, and don't keep one past that scope. Fields of data structs (options, tabs, menu entries) are `LiveValue<T>`, the owned form, so apps can build them in handlers and keep them in signals. See `button.rs` for slot overrides.

## §9.3 Build children inline

```rust
ui! {
    view() {
        Header()
        for row in rows, key = row.id { Row(item = row) }
        children
    }
}
```

Open a children block on its element's line (`view(…) {`). A `{ … }` on the line below a childless element is a compile error; close the element with `view(…) {}` when the block is a sibling.

Write new siblings where they render. A push loop or collected vector hides the iteration from macro scope and key handling. Splat received children by bare identifier. For owned containers, `card.rs` and `center.rs` use this pattern.

```rust
let mut children = Vec::with_capacity(props.children.len());
for child in props.children {
    ChildList::append_to(child, &mut children);
}
ui! { view() { children } }
```

`ChildList` appends vectors as siblings and pushes a single Element intact, including a fragment.

## §9.4 Put conditions and iteration inside the tree

Use `if`, `if let`, `match` and `for` inside `ui!`. Static collections can omit keys. Reactive collections require a stable key. Hosts with splice support reconcile by key. The anchored fallback rebuilds rows. Keep reads in the branch condition so changes are tracked. See `checkbox.rs`, `select.rs` and `calendar.rs`. Direct `when` or `switch` needs one of the two reasons in `components/mod.rs` (static-prop fast path or keyed rebuild of one shape) and a local `// idealyst-lint-disable-next-line prefer-ui-control-flow -- <reason>`.

When already editing `websites/website/src/pages/further_reading.rs`, convert both prebuilt row vectors to inline loops.

## §9.5 Keep helpers local

A file-local, zero-argument `fn phones() -> Element` used once can stay a plain helper, as in `websites/website/src/pages/targets.rs`. Promote it to a component as soon as it takes parameters, gains variants or has a second call site. Use named props such as `Phones(variant = choice)`.

## §9.6 Attach optional callbacks only when present

For an `Event`, draw a control that exists only for it under `if remove.is_set()`. Passed as a value to a primitive's optional handler (`view(on_hover = hover)`), an unset event attaches nothing. In a `#[component(declarative)]` body, bind handlers as data (`on_click = change(checked.not())`, `[save(id), remove]`) and mark each function they call `#[declarative_fn]`; see "Handlers as data" in `docs/component-patterns.md`. The rest of this section is about callback props.

Use `Handler` or `Handler<dyn Fn(String)>` (aliases over `Rc`). For handlers taking references, use `Rc::new`. For owned arguments, construct with `handle(move |value: String| …)` or use `handle(move || …)` for zero arguments during build to capture the owner for state created later. A closure written inline for a handler prop in `ui!` (`on_change = move |id| …`) is made with `handle` and takes its argument types from the prop. For an `Option<Handler>`, attach inside `if let Some(cb) = on_press`. A dummy listener can claim a hit or change event routing. Test the absent case.

Distinguish intentional interception. Modal keeps its backdrop pressable and can swallow back events even without an app callback (see `DismissRouting` and `assemble_overlay` in `modal.rs`). Button has a non-optional `on_click` with a no-op default.

### §9.6a Signal capabilities

Observe via `ReadSignal<T>`, report via `WriteSignal<T>` and reserve `Signal<T>` for two-way state like `CheckboxProps.value`. Pass `.read_only()`, `.write_only()` or the appropriate half of `.split()`. For a `memo(...)` result, call `.read_only()` to obtain a read signal.

### §9.6b Replaceable labels

Read visible and accessible words from `idea_ui::ui_labels()`, `idea_ui_layout::layout_labels()` or the SDK's label set. Include glyph names, placeholders, loading and empty states, device fallbacks and dialog titles. Add a field with an English default for each new label. Use a function such as `Rc<dyn Fn(usize) -> String>` for interpolated text so translations control word order. Install translations before mounting with `install_ui_labels` or `install_layout_labels`. Let per-instance props win. See [UiLabels](../../../crates/ui/idea-ui/src/labels.rs).

## §9.7 Finish the touched file

Apply these standards throughout component files you edit. Keep cleanup local. Follow [AGENTS.md §§1, 2 and 8](../../../AGENTS.md). For style tests install the theme with `install_idea_theme(light_theme())`, inspect the returned element and assert resolved styles with `resolve_style`. Run `cargo test -p idea-ui` for idea-ui changes. Check `idealyst lint` and, when using MCP, `lint_project`. Fix diagnostics and review the guide checklist. Update the served guide and [component hygiene](../../../crates/mcp/catalog/guides/component-hygiene.md) alongside relevant behavior or convention changes.
