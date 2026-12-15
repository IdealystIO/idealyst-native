# Proposal: a design-model MCP

An agent building idealyst UI today writes Rust straight away. It reads
design advice from the `idealyst-design` MCP, looks props up in the
`idealyst` MCP's catalog, and then translates both into `#[component]` +
`ui!` code by hand. Most of the mistakes we see in agent-written screens
happen in that translation, not in the design.

This proposal adds a second kind of design tool: a **design model**. A
screen or component is first written as typed data in the framework's
own vocabulary. An MCP edits that data, checks it against the project's
catalog and the house design rules, renders it at phone and desktop
width, and generates the `#[component]` + `ui!` code mechanically. The
same model is what a visual app builder would edit later.

**The model builds from the design system first.** Its default palette
is idea-ui's components and the `idea-ui-layout` kit (`AppFrame`,
`Page`, `PageHeader`, `SplitView`, `Flow`, the blocks and the adaptive
overlays), with their real props. A screen built that way stays inside
the theme by construction: tokens, `idea-theme`, the app's own restyles,
and no style value that isn't a token. Raw primitives and custom components are
still there for something very custom, behind an escape hatch that
keeps them on the theme too (§2.2). That makes the model good for fast
prototypes that already look like the product, and it keeps agents in a
clean design and theme system without asking them to remember to.

> **Status: phase 0 built** (Nicho's go, 2026-12-13). Built: §2.4
> item 1, the controls and defaults as catalog data (each component's
> `"controls"` key in a `previews` build); item 2, region props
> (`Control::Element { lazy }`, `PropControl::from_region`, and `Slot` /
> `OptionalSlot` as regions, filled through `Preview::render_filled`;
> an optional region is `Control::Optional` around it, so there is no
> separate `optional` flag); item 5, shared state (`previews::State`, a
> type-erased signal plus reader; `Preview::new_state` and
> `Preview::render_filled` with `Fill::Region` / `Fill::Bound`); item 3,
> lists and records (`Control::List`, `Vec<T>` controls, `Action` and
> `Crumb` as records whose code is the builder chain; sidebar items are a
> component's props already, so they need no record); item 4, overlays
> (a `Modal` or `Dialog` held open by `open` or bound state; an anchored
> overlay open while its `Option<AnchorTarget>` is set, `Control::Anchor`,
> against a stand-in or a model's trigger with `Fill::Anchor`; modal and
> hover-card content as lazy regions; `Tooltip` and `HoverCard` preview as
> their trigger, since only the pointer opens them); item 6, stylesheets
> in the catalog (`StylesheetEntry` under `"stylesheets"`: vocabulary,
> axes, overrides, states, properties; read by the source scan too); item
> 7, restyle slots as data (`ComponentStylesEntry` under
> `"component_styles"`, each slot with the properties it sets;
> `ResolvedCatalog::component_styles_of`; `"style_properties"` gives each
> `StyleRules` property's value kind, read off the field types). Phase 0
> is complete.
>
> **Phase 1 built** (Nicho's go, 2026-12-13), including the Arena
> comparison (§8 item 5, results under it): `crates/design/{model,rules,host,codegen,mcp}`, the
> `theme-only` lint rule, and `crates/design/fixture`, whose tests prove
> §8 items 1-4 on the settings screen. Differences from the text below:
> phase 1 has seven tools (no `design_guide`); the vocabulary is served
> by the host in its own schema (`design_model::Vocabulary`), with each
> crate's public import paths; a node's look in a PNG preview omits an
> open overlay until backend-ssr draws one at its settled state (LumiTask
> #3047), though the outline and HTML show it. The rest of this document
> was written as a proposal. It was written after
> reading `crates/mcp/design-server`, `crates/mcp/catalog`,
> `crates/runtime/macros-parse`, `crates/runtime/template`,
> `crates/runtime/vocabulary/src/previews.rs`, the SSR backend, idea-ui,
> and `idea-ui-layout` with its `RULES.md`. The direction it was asked to
> test is mostly sound; §2.4 and §4.1 change it in one important way
> (previews and code spelling come from a compiled **preview host**, not
> from the catalog alone), and §5 recommends a narrower round-trip than
> "model as source of truth for everything".

---

## 1. The problem: where agents translate

The `idealyst-design` MCP (`crates/mcp/design-server`, served as
`idealyst mcp design`) is advice only: 14 skills, 9 recipes and four
prompts behind five read-only tools. The recipes are good. Each is a
whole module compiled against idea-ui and server-rendered at phone and
desktop width by `recipes-check`, so they can't drift from the real API.
But an agent still has to adapt a recipe to its own screen, and that
adaptation is free-hand Rust.

These are the mistakes that come out of that step. Each one is
something a typed model either cannot express or rejects before code
exists.

| Mistake | Why it happens | What the model does |
|---|---|---|
| `title = "…"` where the prop wants `"…".to_string()`; `label = "…"` where `Field` wants `Some("…".to_string())`; `columns = 2` where `FieldGrid` wants `2_usize` | prop spelling depends on each prop's exact type and the `#[props]` wrapping rules | the value is data (`{"text": "…"}`); codegen spells it from the prop's real type |
| `header = PageHeader(…)` instead of `header = ui! { PageHeader(…) }`; `leading = ui! {…}` where the prop is `Option<Element>`; `body = ui! {…}` where `Dialog.body` is a `Slot` closure | layout regions are `Element`, `Option<Element>`, `Slot` or `OptionalSlot`, each spelled differently | regions are named subtrees; codegen wraps each the way its type needs |
| `actions = vec![Action::new("Edit", h).primary().icon(PENCIL)]` with two primaries, or a verb built as a loose `Button` in the header | header verbs are a builder value type with rules (`header-actions`) | actions are a list of records; the check allows one primary |
| a `scroll_view` inside a `Content` page body; a second `Page` inside a tab; dialogs placed in `body` where a rebuild tears them down | layout rules (`one-scroller`, `header-per-screen`) live in `RULES.md` prose | kit rules are checks, cited by their `RULES.md` names |
| `ButtonVariant::Outlined` vs `variant::Outlined`, `tone::Danger` vs `Tone::Danger` | open-set markers and enums are spelled differently per component | the value is a choice key from the catalog; codegen writes the path and its `use` |
| `Rc::new(closure)` in a prop position that won't coerce (the `settings_form` recipe carries a comment explaining the workaround) | handler types are trait objects | handlers are named entries; codegen binds them with `handle(…)` |
| `View(...)`, `Image(...)` PascalCase primitives, routed to component dispatch | §9.2 casing rule | node kinds come from the catalog; the generator writes the canonical name |
| `.into_element()` after `ui!` (811 of them in one app) | copied from an old example | the generator never writes it |
| children pushed into a `Vec<Element>` outside `ui!`, unkeyed reactive `for` | §9.3, §9.4 | children are tree nodes; a `for` over state needs a `key` to validate |
| an `Option` handler wired to a no-op closure | §9.6 | an unset handler prop is absent from the generated call |
| `Signal<T>` prop where `ReadSignal<T>` is enough; a two-way prop given a plain value | §9.6a | bindings are checked against the prop's capability |
| hex colours and px gaps in screens, a one-off `styles = …` override with literal values, a `Color` token on a `Length` prop | "tokens only" and `theme-owns-look` are prose | the model has no raw style values; a one-instance restyle takes tokens only; token refs are typed |
| breakpoint read once at build time, so the phone layout sticks | `.get()` outside a reactive closure | the kit layouts own their breakpoints; a responsive value is a node kind with a reactive spelling |
| a data screen with no loading, empty or error state | the `states` skill is prose | a collection bound to a `resource` goes through `ListStates`, or the check warns |

None of these are design errors. The agent knew what screen it wanted.
They are translation errors, and agents repeat them across sessions
because each session re-learns the spelling rules.

---

## 2. The design model

### 2.1 What a model file holds

A model file describes one **component** (a reusable piece with props)
or one **screen** (a component that a route mounts). An **app** file,
added in phase 2, holds the `AppFrame`, navigators and routes, and
points at screen files.

The example is a settings screen built only from the kit and idea-ui,
plus one project component to show the escape hatch:

```jsonc
{
  "format": 1,                          // schema version (§2.5)
  "kind": "screen",                      // component | screen
  "name": "SettingsScreen",              // becomes the #[component] fn name
  "doc": "Profile, notifications and the danger zone.",
  "palette": ["kit", "project"],         // §2.2; "kit" alone is the default
  "catalog": { "idea-ui": "13.2", "idea-ui-layout": "4.1", "my-app": "0.4.0" },

  "state": [                             // becomes signal(...) locals
    { "id": "display_name",    "type": "String", "init": { "text": "" } },
    { "id": "email",           "type": "String", "init": { "text": "" } },
    { "id": "product_updates", "type": "bool",   "init": { "bool": true } },
    { "id": "confirm_delete",  "type": "bool",   "init": { "bool": false } }
  ],

  "derived": [                           // rx!/memo; the expression is code
    { "id": "name_error", "type": "Option<String>", "slot": "name_error" }
  ],

  "handlers": [
    { "id": "ask_delete",   "do": [{ "set": "confirm_delete", "to": { "bool": true } }] },
    { "id": "close_delete", "do": [{ "set": "confirm_delete", "to": { "bool": false } }] },
    { "id": "save",         "slot": "save_profile" },            // hand-written
    { "id": "delete",       "slot": "delete_workspace" }
  ],

  "tree": {
    "id": "page", "c": "idea_ui_layout::Page",
    "props": { "variant": { "choice": "Content" } },
    "regions": {
      "header": { "id": "hdr", "c": "idea_ui_layout::PageHeader",
        "props": {
          "title": { "text": "Settings" },
          "actions": { "list": [
            { "record": "idea_ui_layout::Action",
              "label": { "text": "Save" }, "on_press": { "handler": "save" }, "primary": { "bool": true } }
          ] }
        } },
      "body": { "id": "body", "c": "idea_ui::Stack", "props": { "gap": { "choice": "Lg" } },
        "children": [
          { "id": "s1", "c": "idea_ui_layout::Section", "props": { "title": { "text": "Profile" } },
            "children": [
              { "id": "fg", "c": "idea_ui_layout::FieldGrid", "props": { "columns": { "number": 2 } },
                "children": [
                  { "id": "f1", "c": "idea_ui::Field", "props": {
                      "label": { "text": "Display name" },
                      "value": { "bind": "display_name" },        // two-way prop: needs state
                      "error": { "read": "name_error" } } },
                  { "id": "f2", "c": "idea_ui::Field", "props": {
                      "label": { "text": "Email" }, "value": { "bind": "email" } } }
                ] }
            ] },
          { "id": "s2", "c": "idea_ui_layout::Section",
            "props": { "title": { "text": "Notifications" }, "subtitle": { "text": "Changes apply immediately." } },
            "children": [
              { "id": "sw", "c": "idea_ui::Switch",
                "props": { "label": { "text": "Product updates" }, "value": { "bind": "product_updates" } } }
            ] },
          { "id": "s3", "c": "idea_ui_layout::Section", "props": { "title": { "text": "Usage" } },
            "children": [
              { "id": "u1", "c": "crate::charts::UsageChart",            // project component (§2.2)
                "props": { "range": { "choice": "Week" } } }
            ] },
          { "id": "s4", "c": "idea_ui_layout::Section", "props": { "title": { "text": "Danger zone" } },
            "children": [
              { "id": "del", "c": "idea_ui::Button", "props": {
                  "label": { "text": "Delete workspace" }, "tone": { "choice": "Danger" },
                  "variant": { "choice": "Outlined" }, "on_click": { "handler": "ask_delete" } } }
            ] }
        ] }
    },
    "children": [                          // a Page's children are its dialogs
      { "id": "dlg", "c": "idea_ui_layout::Dialog",
        "props": { "open": { "read": "confirm_delete" }, "title": { "text": "Delete this workspace?" },
                   "on_close": { "handler": "close_delete" } },
        "regions": {
          "body":   { "id": "dlg-b", "c": "idea_ui::Typography",
                      "props": { "content": { "text": "Every project and member is removed." } } },
          "footer": { "id": "dlg-f", "c": "idea_ui::Button",
                      "props": { "label": { "text": "Delete workspace" }, "tone": { "choice": "Danger" },
                                 "on_click": { "handler": "delete" } } }
        } }
    ]
  }
}
```

The parts:

- **Nodes.** Every node has a stable `id` (never reused in a file) and
  one of:
  - `c`: a catalog component, by path. What paths are allowed depends on
    the file's palette (§2.2).
  - `if` / `match` / `for`: control flow, as the `ui!` macro has it.
    `if` and `match` take a state or derived ref as the condition; `for`
    takes a list state, an `as` name and a required `key` field.
  - `code`: an element slot, a named hand-written `#[component]` the
    generated module calls through `ui!` (§2.2, §4.2).
- **Regions.** Layouts take most of their content through named props,
  not children: `Page.header` and `Page.body`, `SplitView.first` and
  `second`, `PageHeader.leading` and `status`, `Dialog.body` and
  `footer`, `ListStates.rows` and `loading`. In the model these are
  `regions`, each a subtree. Whether the prop is `Element`,
  `Option<Element>`, `Slot` or `OptionalSlot` is the generator's
  problem, not the model's. `children` stays for what the component
  takes as children (a `Section`'s content, a `Page`'s dialogs).
- **Prop values.** One small closed set:

  | Value | Meaning |
  |---|---|
  | `{"text": …}`, `{"bool": …}`, `{"number": …}`, `{"choice": key}`, `{"some": v}`, `{"none": true}`, `{"group": […]}` | literal data. Exactly the preview `ControlValue` shapes (§2.4). |
  | `{"list": […]}`, `{"record": type, field: value, …}` | a list prop and a value-type record, for props like `PageHeader.actions: Vec<Action>`, breadcrumb trails, `SidebarItem`s |
  | `{"token": "spacing.md"}` | a style token by path, from the catalog's token slice |
  | `{"icon": "lucide::pencil"}` | an icon from a registered icon set |
  | `{"read": id}` | read-only binding to state or derived |
  | `{"bind": id}` | two-way binding: the prop must be a `Signal<T>` of the state's type. A kit control (`Field`, `Switch`, `Select`, …) only reads its `value` and reports edits through `on_change: Fn(T)`, so codegen writes the state from `on_change`; a model's own `on_change` handler runs after that write |
  | `{"handler": id}` | a handler entry |
  | `{"responsive": {"base": v, "md": v, …}}` | a value per breakpoint, any of the above inside |
  | `{"prop": name}` | pass one of the component's own props through |
  | `{"slot": name}` | a hand-written expression of the prop's type |

  There is no raw colour, length or style value of any kind (§2.2).
- **State.** `state` entries become `signal(init)` locals. `derived`
  entries become `rx!`/`memo` and their expression is always a slot: the
  model does not grow an expression language.
- **Handlers.** Either a short list of closed **actions** (`set`,
  `toggle`, `navigate`, `toast`, and in phase 2 `call` for a `#[server]`
  function) or a slot. Built so far: `{"set": state, "to": value}`,
  `{"toggle": state}` and `{"toast": "message"}` (idea-ui's `push_toast` in
  the neutral tone); `navigate` waits for models with routes. The action list is what lets a no-code builder
  wire simple behaviour later; anything more is a slot. This closed set
  is a first pass. A builder will need a fuller low-code action system
  (sequences, conditions, results of a call feeding state), designed as
  its own piece of work on top of the same handler entries.
- **Slots** are the boundary with hand-written Rust. A slot has a name
  and a type the generator derives from where it is used (`Fn()` for a
  handler, `Option<String>` for `name_error`, a `#[component]` for a
  `code` node). §4.2 shows the code they become.

### 2.2 The palette: design system first, with a themed escape hatch

A model file names which **palette tiers** it may use. The default is
the first tier alone.

| Tier | What | In the default palette | Styling input |
|---|---|---|---|
| `kit` | idea-ui components and `idea-ui-layout` (layouts, header, toolbar, blocks, adaptive overlays) | yes | choice props (tone, variant, size, gap keys), and a token-only `restyle` per instance |
| `project` | the app's own `#[component]`s from the catalog | opt in | whatever its props are; its insides are code and get the theme lint |
| `primitives` | `view`, `text`, `image`, `icon`, `scroll_view`, … | opt in | only `{"sheet": path}`: a reference to a `stylesheet!` written in code over the theme's token vocabulary |
| `code` | a slot `#[component]` taking the screen's state | opt in | none in the model; its code gets the theme lint |

**The kit tier is the design system.** `vocabulary` lists it first, and
`design_new` builds every new screen on a kit layout. Two things keep it
clean:

- **The look is app-wide first.** Changing how every `Button` looks is
  the app's `brand.rs` job (theme tokens, `set_default`, `restyle`),
  which is code, owned by the app, and run by the preview host, so
  previews show the real brand. This is the `brand` skill's rule and
  `RULES.md` rule `theme-owns-look`.
- **One instance can still be restyled, in theme terms.** For more
  control over one component on one screen (this card's padding, that
  button's radius), a kit node takes a `restyle` entry: per slot, a
  property and a **token** (`{"root": {"radius": {"token": "radius.lg"}}}`).
  Codegen writes it as the component's slot override (`styles =
  ButtonSlotStyles::default().root(…)`). It can only name tokens, so it
  can't leave the theme, and `design_check` lists every restyled node so
  a pattern that repeats can be moved into `brand.rs`.
- **The layout is picked, not drawn.** `design_new` asks for a layout
  kind and scaffolds it by `RULES.md` "Choosing a layout": a `Content`,
  `Table` or `Blank` page, `SplitView` in `Nav`, `Detail` or
  `Inspector` mode, or a `Flow`. The kit's layouts own every breakpoint
  decision (the ladder: phone drawer vs pinned sidebar, sheet vs
  anchored menu), so a kit-only screen never reads the breakpoint and is
  adaptive without trying.

**The escape hatch** is for something the kit can't draw: a chart, a
canvas, a board. It works at three levels, and none of them lets a
prototype drift off the theme quietly:

1. **Nothing in the model can carry a raw value.** Not in any tier.
   Colours, lengths, radii and fonts come from tokens or from code. A
   primitive's only style input is a reference to a named `stylesheet!`,
   and the check confirms that sheet is written over the app's theme
   vocabulary (`IdeaThemeRef`, or whatever token vocabulary the theme
   registers). That needs the catalog to list sheets with their
   vocabulary (phase 0).
2. **Escape code gets a theme lint.** A new `idealyst lint` rule,
   `theme-only`, flags literal colours (`Color::rgb`, hex strings),
   literal lengths in style blocks, and stylesheets over another
   vocabulary. `design_check` runs it over exactly the code a model
   reaches through its escape nodes: the project components it uses, its
   slot module, the sheets it references. `brand.rs` is exempt, since
   that is where the theme is made. It warns by default and is an error
   when the file sets `"strict_theme": true`.
3. **Drift is visible and measurable.** `design_check` lists every node
   outside the kit tier ("3 of 41 nodes are outside the kit: …"), so a
   reviewer sees it. And `design_preview` can render with a **probe
   theme**, a deliberately different palette and scale. A kit node
   always changes under it. An escape node whose colours and sizes come
   out identical under both themes is using fixed values, whatever the
   lint saw. That turns "stays on the theme" into a mechanical check.

So the default path is fenced into the design system by construction,
and the custom path is allowed but has to show its work.

### 2.3 What the model deliberately leaves out

- An expression language. Every expression that isn't a literal, a
  binding or one of the closed actions is a slot. The hot-reload study
  of CrewForge history found 61% of `ui!` edits add or change a dynamic
  expression; trying to model those as data would turn the model into a
  worse Rust.
- Raw styles, `stylesheet!` bodies, `component_styles!` axes and theme
  values. Those stay code (`brand.rs`, app sheets). The model picks
  values from axes and tokens the catalog lists.
- Async plumbing. `resource` and `mutation` appear in phase 2 as a
  binding kind (`{"resource": id}`), drawn through `ListStates` with its
  loading, empty and failed regions; the fetch itself is a slot or a
  `#[server]` call.

### 2.4 Types come from the catalog, plus one thing the catalog lacks

The model validator must know, for every component, its props, each
prop's kind, its default, which values a choice allows and whether it
takes a plain value, a read signal or a two-way signal. None of this
should be a hand-kept list.

What the catalog has today:

- `ComponentEntry` and `PropsSchemaEntry` (`crates/mcp/catalog/src/lib.rs`):
  prop names, docs, a free-text `constraint`, and the type as a
  stringified token stream (`type_str`). Enough for a human, not for a
  validator: `"Reactive < String >"` and `"ToneRef"` say nothing about
  what values are legal.
- `StyleTokenEntry`: every token with its `path`, `namespace` and
  `value_type` (`Color` or `Length`). Already typed and usable as is.
- Icon sets, recipes, scopes, SDKs, `#[server]` functions as utilities.

What already exists **outside** the catalog and fits exactly: the
**preview controls** in `crates/runtime/vocabulary/src/previews.rs`,
built for `idealyst docs`. Under the `previews` feature every
`#[props]` and inline-props `#[component]` implements `PreviewProps`,
which gives per prop:

- a `Control`: `Text`, `Bool`, `Number{min,max,step,integer}`,
  `Choice(keys)` (every `component_styles!` axis and every
  `VariantEnum`; idea-theme's `ToneRef` has its own impl), `Optional`,
  `Group`, `Handler`, plus children;
- `preview_base`, the `#[prop(example = …)]` starting values;
- `Preview::render(&[ControlValue]) -> Element`, which builds the real
  component from data;
- `Preview::code(index, value)` and `imports`, which spell a value as
  `ui!` prop code with the `use` paths it needs.

That is a typed prop schema, a data-to-element renderer and a code
speller, all derived from the component's own types. The model uses it
rather than building a second one. So the catalog grows one thing:
**the catalog document records each prop's `Control` and default as
data** when extracted from a build with `previews` on. The model's
literal value shapes are `ControlValue` on purpose, so a value in a
model file is exactly what the docs page's controls already produce.

The layout kit leans on prop kinds the preview layer doesn't cover yet.
These are the phase 0 gaps (§8):

1. **Region props.** `Control` covers `children` but not a prop of type
   `Element`, `Option<Element>`, `Slot` or `OptionalSlot`. Nearly every
   layout takes its content that way. Add `Control::Element` (with an
   optional flag and a "built lazily" flag) that the renderer fills
   from a subtree.
2. **Lists and records.** `PageHeader.actions: Vec<Action>`, crumbs and
   sidebar items are lists of a value type built with a builder
   (`Action::new(label, h).icon(…).primary()`). Add `Control::List` and
   `#[prop_control]` impls for the kit's value types, whose `code`
   spells the builder chain.
3. **Overlay components.** Components that reach `Modal`, `Menu`,
   `Popover`, `Tooltip`, `HoverCard` or `ToastHost` get no live preview
   today, and the kit's `Dialog`, `ActionMenu`, `AdaptivePopover` and
   `DrillSheet` are all overlays. The preview renderer needs to mount
   them, closed or held open by state.
4. **Shared state.** `Preview::render` creates each controlled signal
   itself. A model binds two nodes to one state, so the renderer needs a
   way to pass an existing signal in (`ControlValue::Bound(handle)`, or
   a render hook).
5. **Defaults as data.** Record each prop's `Default` value next to its
   example, so the validator can tell "unset" from "set to the default"
   and codegen can leave defaults out.
6. **Stylesheets in the catalog.** List each `stylesheet!` with its
   token vocabulary, so a primitive's `{"sheet": …}` can be checked
   (§2.2).
7. **Restyle slots as data.** Record each component's style slots and
   which properties they take, so a node's `restyle` entry can be
   checked and spelled without a hand-kept list.

Everything else (tokens, icons, server functions, recipes) is already
in the catalog as data.

### 2.5 Versioning

- `format` is an integer for the schema itself. The `design-model`
  crate holds one migration function per step (`1 → 2`), run on load.
  The MCP always writes the newest format.
- `catalog` records the versions of the component crates the file was
  last checked against. When the project's catalog changes, `check`
  re-validates and reports exact problems: a removed prop, a renamed
  choice key, a prop whose kind changed. A rename the catalog can
  detect (same docs, same kind) is offered as a one-op fix. It is never
  applied silently.
- Node ids are stable strings, so edits, diffs, previews and a future
  builder's selection all name nodes the same way across versions.

---

## 3. The MCP tool surface

The main MCP went from 87 tools to 44 because each tool's description
costs context in every session that loads it. This server stays under
ten and uses one tool with an enum argument where the main MCP does.

| Tool | Input | Output |
|---|---|---|
| `vocabulary` | `kind`: `component` \| `layout` \| `token` \| `icon` \| `server_fn` \| `recipe`; `name?`; `filter?`; `palette?` (default `kit`) | What the model can use, as model types: a component's props with kind, choices, default, binding capability and doc; a layout's regions and which `RULES.md` case it is for. Never Rust type strings. |
| `design_new` | `kind`, `name`, `layout` (`content` \| `table` \| `blank` \| `split_nav` \| `split_detail` \| `inspector` \| `flow`), `from?` (a recipe or another model) | the new file, scaffolded on that kit layout with its header in place |
| `design_get` | `path`, `node?` | the model or one subtree, with ids |
| `design_edit` | `path`, `ops[]` | the new model revision and the check result for the changed nodes; all ops apply or none do |
| `design_check` | `path` | diagnostics: errors (won't generate), warnings (house and kit rules), and the list of nodes outside the kit |
| `design_preview` | `path`, `widths?` (default phone 390, desktop 1280), `theme?` (`light` \| `dark` \| `probe`), `state?` (values to force, e.g. `confirm_delete: true`) | per width: a PNG, a text outline of what rendered, any render error mapped to a node id; with `probe`, the escape nodes that didn't change |
| `design_generate` | `path`, `write` (default false), `check` (run `cargo check` on the crate) | the generated module, the slot stubs it needs, and where they go |
| `design_guide` | `kind`: `skill` \| `recipe` \| `rule` \| `search`; `name?` / `query?` | the existing advice content and the kit's `RULES.md` by rule name (§6.3) |

Eight tools. Two choices in it are worth explaining.

**Edits are operations, not whole-file rewrites.** `ops` is a short
list: `insert {parent, region?, index, node}`, `remove {id}`, `move {id,
parent, region?, index}`, `wrap {ids, node}`, `set {id, prop, value}`,
`unset {id, prop}`, `add_state`, `add_handler`, `rename`,
`set_layout {kind}`. An agent changing one label sends one op, not the
whole tree. Each op is validated as it applies, so an error points at
the op that caused it. An op log is also what a builder needs for undo,
and later for more than one editor.

**Validation runs on every edit and is layered.**

1. *Schema*: unknown component or prop, a component outside the file's
   palette, wrong value kind, a choice key not in the list, a region the
   component doesn't have, missing required prop, duplicate id.
2. *Bindings*: `bind` only to a two-way prop and a state of the same
   type; `read` only where the prop takes a read signal or a plain value
   (codegen reads inside `rx!` for the latter); a `for` over a list
   state has a `key`; a handler slot's type matches the prop.
3. *Theme*: tokens exist and their `value_type` fits the prop; a
   primitive's sheet is over the theme vocabulary; a `restyle` entry
   names real slots and properties and gives them tokens only. These three are structural and make `design_generate`
   refuse.
4. *Kit rules*, from `idea-ui-layout/RULES.md`, each reported under the
   rule's own name: `header-per-screen` (a screen has one `Page` with a
   `PageHeader`), `one-scroller` (nothing scrolls inside a `Content`
   page's body), `header-actions` (at most one primary verb), the page's
   dialogs mounted as its children, `blank-state` / `empty-state` /
   `loading-state` / `failed-state` for a collection bound to data.
5. *House rules*, from the design skills: one filled primary button per
   view, labelled inputs, no horizontal overflow at phone width.
6. *Escape code*: the `theme-only` lint over code the escape nodes
   reach (§2.2).

Layers 1–3 are facts about the framework and the theme, and block
generation. Layers 4–6 are opinion and warn (layer 6 blocks under
`strict_theme`). That keeps the catalog a mirror: the opinions live in
this server and in the kit's own rules file, as they already do in the
design skills, and nothing in the catalog or the main MCP grows them.

---

## 4. Previews and code generation

### 4.1 The preview host

A preview has to run the real components with the project's theme, or
it isn't a preview. Two ways to get there:

- **Generate code, compile, render.** Correct, but every edit pays a
  cargo build. The fiddle server measures about a second warm for a tiny
  app; a real app is much slower, and cold is minutes.
- **Compile once, render data.** Build a small host binary per project
  that links the project's component crates with `previews` and
  `catalog` on, and runs the app's `brand.rs` install. The host reads a
  model, walks its tree and builds each node with `Preview::render`,
  regions and children filled from the subtree, state as real signals.
  Model edits then cost milliseconds; only a change to the project's
  Rust rebuilds the host.

Recommend the second. The parts already exist: `idealyst docs` builds
exactly this kind of host (`catalog_wrapper::generate_for_docs`, links
the projects, previews on), and `recipes-check` already renders an
`app()` through `backend_ssr::newcore::render_path_with` at a set
viewport size. The host is a native process speaking JSON on stdin and
stdout:

```text
design-mcp ──stdin──▶ preview host (native, links project + idea-ui + idea-ui-layout, previews on)
            render {model, width, theme}    → html + outline + node map
            catalog                         → catalog JSON with Controls (§2.4)
            spell {component, prop, value}  → ui! code + imports
```

So one build gives the catalog, the renderer and the code speller, from
the same types. Pixels come from the SSR HTML rasterised by the
headless Chromium that `idealyst dev --headless-client` already
drives. The text outline (what rendered, in order, with node ids) is
what an agent reads first; the PNG is for when layout matters. The
probe theme (§2.2) is a second theme the host installs instead of the
app's, built by perturbing every token the app registers.

The host lives under `target/idealyst/<project>/design/host`, like the
docs crate. A rebuild is triggered when the project's sources change
and is reported, not hidden: a preview made with a stale host says so.

Web is the only preview platform in phases 1 and 2. The long-term
preview renders through idealyst's GPU backend instead: it draws the
same tree on every platform without a webview, so one host gives a
native-faithful preview and the builder's canvas the same pixels on a
Mac, a tablet or the web. The host's protocol (model in; image, outline
and node map out) doesn't change when the renderer does.

### 4.2 What the generator writes

One model file becomes one Rust module. The model in §2.1 produces
this (the Notifications and Danger zone sections are left out):

```rust
// @generated by design-mcp from design/settings.screen.json — edit the model, not this file.
use crate::charts::{UsageChart, UsageRange};
use idea_ui::{tone, Button, Field, Stack, StackGap, Typography};
use idea_ui_layout::{Action, Dialog, FieldGrid, Page, PageHeader, PageVariant, Section};
use runtime_core::{component, handle, rx, signal, ui, Element};

use super::settings_logic as logic;

/// Profile, notifications and the danger zone.
#[component]
pub fn SettingsScreen() -> Element {
    let display_name = signal(String::new());
    let email = signal(String::new());
    let product_updates = signal(true);
    let confirm_delete = signal(false);
    let state = logic::State { display_name, email, product_updates, confirm_delete };

    let name_error = rx!(logic::name_error(&state));
    let save = handle(move || logic::save_profile(&state));
    let ask_delete = handle(move || confirm_delete.set(true));
    let close_delete = handle(move || confirm_delete.set(false));
    let delete = handle(move || logic::delete_workspace(&state));

    ui! {
        Page(
            variant = PageVariant::Content,
            header = ui! {
                PageHeader(
                    title = "Settings".to_string(),
                    actions = vec![Action::new("Save", save.clone()).primary()],
                )
            },
            body = ui! {
                Stack(gap = StackGap::Lg) {
                    Section(title = "Profile".to_string()) {
                        FieldGrid(columns = 2_usize) {
                            Field(label = Some("Display name".to_string()), value = display_name, error = name_error)
                            Field(label = Some("Email".to_string()), value = email)
                        }
                    }
                    Section(title = "Usage".to_string()) {
                        UsageChart(range = UsageRange::Week)
                    }
                }
            },
        ) {
            Dialog(
                open = confirm_delete,
                title = "Delete this workspace?".to_string(),
                on_close = close_delete,
                body = move || ui! { Typography(content = "Every project and member is removed.") },
                footer = Some(move || ui! { Button(label = "Delete workspace", tone = tone::Danger, on_click = delete.clone()) }),
            )
        }
    }
}
```

The exact spelling of each region and value (`Some(…)`, `.to_string()`,
`2_usize`, a `Slot` closure) is whatever the prop's type needs, which
is the point: the generator asks the host, and the agent never has to
know.

And, once, a stub the developer owns:

```rust
// design/settings.screen.json slots. Written once by design-mcp; yours from now on.
use runtime_core::Signal;

#[derive(Clone, Copy)]
pub struct State {
    pub display_name: Signal<String>,
    pub email: Signal<String>,
    pub product_updates: Signal<bool>,
    pub confirm_delete: Signal<bool>,
}

pub fn name_error(s: &State) -> Option<String> { todo!("name_error") }
pub fn save_profile(s: &State) { todo!("save_profile") }
pub fn delete_workspace(s: &State) { todo!("delete_workspace") }
```

A `code` node's slot is the one that draws, so it is a component, not a
function: the slot `usage_note` becomes

```rust
#[component]
pub fn UsageNote(#[prop(required)] state: State) -> Element { todo!("usage_note") }
```

and the generated module imports it by name and calls it inside its
`ui!` as `UsageNote(state = state)` (a `ui!` tag is one identifier, so a
code slot can't share a name with a component the screen uses). The model keeps the snake_case slot
name; only the Rust is PascalCase. A plain `fn usage_note(state: &State)
-> Element` would be a component outside `#[component]` (CLAUDE.md §9.5),
which `idealyst lint`'s `prefer-component` rule flags.

Rules the generator follows, and how each is checked:

- **CLAUDE.md §9.** `#[component]` with inline props (an explicit
  `#[props]` struct only when the model asks for extra derives); one
  `ui!` per component; children written inline; `if`/`match`/`for`
  inside `ui!` with `key =` on reactive loops; an unset optional handler
  or region is left out; signal props take the narrowest capability the
  binding allows; lowercase primitives, PascalCase components; no
  `.into_element()`.
- **Prop spelling comes from the host**, not from a table in the
  generator: `spell` calls the prop type's own `PropControl::value_code`
  and `imports`. A new component library is supported the day it
  compiles.
- **Default values are left out.** A prop set to its default doesn't
  appear in the call.
- **Output is rustfmt'd and must pass `idealyst lint`** (the `lint`
  crate, the same engine `recipes-check` runs over recipes), including
  the new `theme-only` rule. The generator's own tests keep a set of
  model fixtures, compile their output in a check crate and SSR-render
  it against declared text, the way `recipes-check` does for recipes. A
  generator change that emits non-idiomatic code fails there.
- **Slots are typed by the compiler.** If a slot function is missing or
  has the wrong signature, rustc points at the `logic::` call in the
  generated file. `design_generate` with `check: true` runs that build
  and maps the errors back to slot names.

A side effect worth having: the generated module's static parts (text,
choice paths, token paths) are exactly what the `ui!` template
hot-reload tier treats as data, so a model edit that only changes
literals reaches a running `idealyst dev` app without a rebuild.

---

## 5. Round-trip: who owns a screen

There are three workable arrangements.

**A. Model-owned screens, code-owned slots.** The model file is the
source of truth for the tree, state and wiring; the generated module is
never edited; logic lives in the slot module. Editing a screen means
editing the model (by agent or builder) and regenerating.

- For: the model never goes stale; the builder can always open the
  screen; regeneration is safe because the generated file has no
  hand-written content; the slot boundary is typed.
- Against: a developer who wants to add one `if` in the tree must go
  through the model; a slot-heavy screen has its logic in two files;
  screens that are mostly custom drawing gain nothing.

**B. Code-owned screens, read back into a model.** The `.rs` file stays
the source of truth, and the MCP parses `ui!` back into a model to
preview and edit it, then writes code again.

- `macros-parse` makes this partly possible: it is the `ui!` parser as a
  library, and its split pass already classifies each prop as static
  data (`classify_static`: literals, `"x".to_string()`, enum paths,
  token accessors) or dynamic. `runtime-template` serialises the static
  half as a `Descriptor`.
- But only the static half comes back. The surrounding Rust (signals,
  closures, helper calls, the 61% of `ui!` edits that touch dynamic
  expressions) is opaque, and writing the file back means preserving
  every byte of it around the edited tree. That is a code-transforming
  tool with its own long tail, and every formatting choice becomes a
  merge question.

**C. One-shot scaffold.** Generate once; from then on the code is
hand-owned and the model is discarded.

- For: zero lock-in, simple.
- Against: no builder, no re-preview, the model is a fancy template.

**Recommendation: A for screens the builder owns, with C always
available as "eject", and B limited to a one-way import later.**

- New screens start as models. `design_generate` writes the module and
  the slot stub.
- `design_generate` with `eject: true` removes the `@generated` header
  and deletes the model file. The screen is plain code from then on, and
  nothing tracks it. This is also the answer for a screen that outgrows
  the kit: eject it rather than filling the model with escape nodes.
- Later, a one-way import (`design_new` with `from` pointing at a `.rs`
  file) uses `macros-parse` to turn an existing `ui!` tree into a model,
  with every dynamic expression becoming a slot whose body is the
  original expression. It doesn't write the source file back; it
  produces a new model-owned screen the developer then switches to.

The mixed case, a hand-written screen containing a model-owned
component, works without special support: a model-owned component is a
normal `#[component]` and can be called from any `ui!`.

---

## 6. Packaging

### 6.1 Crates and binary

All new, none in `crates/tools/cli`:

| Crate | What | Depends on |
|---|---|---|
| `crates/design/model` → `design-model` | schema types, ops, migrations, validation layers 1–3 against a catalog JSON | serde only. Must build for wasm32 (§7). |
| `crates/design/rules` → `design-rules` | layers 4–5: the kit rules (named after `RULES.md`) and the house rules | `design-model` |
| `crates/design/codegen` → `design-codegen` | model → Rust module + slot stub | `design-model`, `prettyplease` |
| `crates/design/host` → `design-host` | the preview host's library: model walker over `Preview`, the stdio protocol, SSR render, probe theme | `runtime-vocabulary` (`previews`), `backend-ssr`, `mcp-catalog`, `idea-theme` |
| `crates/design/mcp` → `design-mcp` (binary) | the MCP server: tools, host lifecycle, files | the above, `rmcp`, `mcp-design-server` (as a content library, §6.3) |

The `theme-only` lint rule goes in the existing `lint` crate, so
`idealyst lint` enforces it on hand-written code too. No `idealyst-`
prefixes, per the repo's naming rule. The binary is published to the
`idealyst` registry and installed with `cargo install design-mcp`.

### 6.2 Finding a project and its catalog

- The server takes `--project <dir>` or uses its working directory, and
  discovers the nearest project crate and its `runtime-core` dependency
  on the first project tool call. The handshake and bundled advice are
  available independently. Project tools report discovery failures,
  including Cargo's stderr when available and an MCP environment hint
  when Cargo fails.
- It generates the host crate under that workspace's
  `target/idealyst/<project>/design/host`, with the project's own
  `[patch]` block carried over (the same problem `idealyst docs` already
  solves in `catalog_wrapper`), and builds it with `cargo`. It does not
  call the `idealyst` CLI.
- It finds the app's theme install (`brand::install` by the `setup`
  skill's convention, or named in the app file) so previews use the
  real brand.
- The catalog comes from the host (`catalog` request), so it always
  matches the components the previews run. Model files live in each
  crate's `design/` folder; generated modules go where the model says
  (default `src/design/<name>.rs`).
- The host build is a heavy build. The server follows the machine rules
  in `~/Development/CLAUDE.md`: it reports when it would start a cold
  build, and it never runs two host builds at once.

### 6.3 Relation to the existing `idealyst-design` MCP

Options: sit beside it, merge into it, or replace it.

**Recommendation: replace it, keeping its content.** The skills,
recipes and the kit's `RULES.md` are what an agent needs while designing
a model; two servers means two sets of instructions and an agent that
reads advice in one and edits in the other. `mcp-design-server` already
keeps its content as a library (`content.rs`), so `design-mcp` depends
on it and serves it through `design_guide`. The recipes become starting
models too: `design_new from: "settings_form"`, once each recipe has a
model twin (checked by generating it and comparing the SSR text with the
recipe's `//! render:` lines).

For one release, `idealyst mcp design` keeps working and prints that it
has moved; `idealyst mcp install --design` registers `design-mcp`
instead. After that the CLI drops its `mcp-design-server` dependency,
which is the decoupling asked for.

---

## 7. The path to an app builder

A visual builder is a UI over the same model: a canvas showing the
preview, a tree, a property panel, a state and handler list. For it to
arrive without redesigning the model, the model needs these from
phase 1:

- **Stable node ids.** Canvas selection, the tree view and edits all
  name nodes by id.
- **Ops as the only way to change a model.** The builder sends the same
  `ops` the MCP accepts. Undo is the inverse op; two editors later is an
  op log.
- **The kit as the builder's palette.** Layouts as page templates
  (`design_new`'s layout kinds), kit components in the insert panel,
  regions as drop targets. Because nothing in the palette takes a raw style value, a
  person dragging things around can't leave the design system either.
- **`design-model` builds for wasm32.** The builder validates in the
  browser with the same code the MCP runs.
- **A live renderer: built, as `design-live`** (#3193,
  `docs/design-live.md`). It draws a model live in an app on any backend
  (web included, through the generated table), with real signals and the
  closed actions, so a toggle in the canvas toggles. A builder uses it.
- **Node-to-element mapping: built.** `design-live` tags each component
  node's first element with its node id as its `test_id`
  (`robot::with_test_id`), so the Robot finds it and an editor can map an
  element back to its node. Selecting by a press on the canvas still needs
  an edit mode that takes presses from the components.
- **Property panels from `Control`.** `docs-app` already draws an
  editor for each `Control` kind. A builder's property panel is that,
  plus token, icon and binding pickers.
- **Closed actions for no-code behaviour.** `set`, `toggle`,
  `navigate`, `toast`, `call` cover forms, settings, simple CRUD and
  navigation without code. Anything else stays a slot, which a
  developer fills.
- **App files with routes and the `AppFrame`.** Phase 2 adds them for
  agents; the builder needs them to show more than one screen.

What can wait for the builder itself: the canvas, drag and drop, more
than one editor, hosting.

---

## 8. Phases

**Phase 0: preview-layer gaps (framework).** The seven items in §2.4:
`Control`s and defaults in the catalog document, region props, lists
and the kit's value records, overlays in previews, shared-signal render
input, stylesheets in the catalog, restyle slots as data. Each is a
framework-core change with its own tests, and each also improves
`idealyst docs`, whose live previews can't show most of the layout kit
today.

**Phase 1: one whole screen, end to end, on the kit.** The smallest
slice that proves the idea:

- `design-model` with nodes, regions, literal/list/record/token/icon/
  choice values, `read`/`bind`, `state`, `derived` slots, `set`/`toggle`
  actions and handler slots, `if`/`for`, the `kit` and `project`
  palette tiers. No primitives tier, no routes, no resources.
- `design-rules` with the kit rules for pages and headers.
- `design-host` rendering at phone and desktop over SSR with the app's
  theme and the probe theme; text outline and PNG.
- `design-codegen` writing the module and the slot stub.
- `design-mcp` with `vocabulary`, `design_new`, `design_get`,
  `design_edit`, `design_check`, `design_preview`, `design_generate`.
- The `theme-only` lint rule.

The proof is the settings screen of §2.1, built by an agent through the
MCP on a `Content` page: `Page`, `PageHeader` with a primary action,
`Section`s, a `FieldGrid` of `Field`s, `Switch`es, a danger `Button`
and a `Dialog`, plus one project component.

1. The model validates against the catalog, with no kit-rule warnings.
2. Its preview at phone and desktop shows the kit's two forms (header
   verbs folding on the phone, the dialog as a bottom sheet when held
   open) and the expected text.
3. Under the probe theme every kit node changes; a deliberately
   hard-coded colour inside the project component is caught both by
   `theme-only` and by the probe comparison.
4. The generated module and the filled-in slots compile, pass
   `idealyst lint`, and SSR-render the same text.
5. An MCP Arena scenario (the `arena-bench` setup) for the same screen,
   run with and without `design-mcp`, shows fewer compile cycles, fewer
   §9 lint findings and no off-theme values. If it doesn't, we learn
   that before building more.

   **Result (2026-12-14, one run per arm).** Scenario
   `arena/scenarios/design-settings`, Opus, both arms on framework
   `3e8e71b0c` (a pinned snapshot) with the same prompt; ledger in
   `arena/results/design-settings.csv`.

   | | idealyst MCP only | + design-mcp |
   |---|---|---|
   | Rubric (compile, kit use, theme, §9 spelling, 7 browser checks) | 39 / 39 | 39 / 39 |
   | `idealyst lint` findings | 0 | 0 |
   | Off-theme values (hex, rgb, px) | 0 | 0 |
   | Compile commands the agent ran | 4 | 4, plus 2 `design_generate` |
   | Active time / turns | 14.3 min / 52 | 6.1 min / 87 |
   | Agent tokens / MCP payload | 178k / 19k | 255k / 12k |
   | Cost | $1.58 | $1.77 |
   | MCP calls (errors) / framework-source reads | 24 (0) / 10 | 60 (2) / 11 |

   The prediction didn't hold on this screen: a naive agent with the
   idealyst MCP alone already built it correctly, on the kit and the
   theme, with no lint findings, so design-mcp had nothing to remove.
   With design-mcp the agent finished in less than half the time, but
   spent more turns and tokens editing the model in small ops, and its
   hand-written code shrank to the slot functions (83 lines beside 109
   generated). Neither arm's result separates them; one run each is
   anecdote, and a screen the plain agent gets wrong is the test that
   would. What the run found in design-mcp: four bugs against an
   `idealyst new` app, fixed before the runs (generated code imported
   `runtime_core`, the `rlib` library and `.cargo/config.toml` weren't
   found, `design_new` scaffolded a gap its check rejects); `design_edit`
   didn't show handler action shapes, now documented; and `vocabulary`
   couldn't describe a record type such as `idea_ui_layout::Action`, now
   fixed (it lists the record's parts, what each accepts, and the props
   that take it). Two more, fixed after the runs: a `bind` on a kit control left its
   `on_change` at the no-op default, so a generated `Field` or `Switch`
   ignored input (the design agent wrote a setter slot per control
   around it; `crates/design/fixture/tests/input.rs` now types and
   presses); and the design arm's app never installed a theme while its
   previews ran under idea-ui's light theme, with nothing saying so
   (`design_check`, `design_preview` and `design_generate` now warn
   `theme-install`). Both
   arms' confirmation dialogs render without `role=dialog`, a kit or web
   backend finding (LumiTask #3114).

   **Challenge suite (approved 2026-12-14).** Six scenarios
   (`arena/scenarios/DESIGN-SUITE.md`), three runs per arm, Opus, every
   run on framework `e48a2baf0` (a pinned snapshot). Each cell is the
   mean, with each run's value in brackets. "idealyst MCP payload" counts
   the idealyst server's answers only, not design-mcp's.

   `design-settings` (max 39 points; runs run-2, run-3, run-4 plain, run-5, run-6, run-7 design)

   | | idealyst MCP only | + design-mcp |
   |---|---|---|
   | Rubric points, mean (each run) | 39 (39/39/39) | 38 (35/39/39) |
   | `idealyst lint` findings | 0 (0/0/0) | 2 (7/0/0) |
   | Off-theme items failed (hex, px) | 0 (0/0/0) | 1 (2/0/0) |
   | Compile commands the agent ran | 2 (3/2/2) | 2 (1/3/2) |
   | `design_generate` calls | 0 (0/0/0) | 2 (2/1/2) |
   | Active time, min | 4.8 (8.3/3.2/3.0) | 4.9 (3.9/4.7/6.1) |
   | Turns | 47 (43/45/52) | 56 (58/52/57) |
   | Agent tokens, k | 221 (147/154/361) | 161 (171/146/165) |
   | idealyst MCP payload, k | 21.7 (20.0/12.1/33.1) | 0.9 (1.1/0.8/0.7) |
   | Cost, $ | 1.29 (1.22/1.22/1.42) | 0.99 (1.02/0.94/1.01) |
   | MCP calls | 27 (23/24/35) | 41 (43/40/39) |
   | MCP errors | 0 (0/0/0) | 1 (0/2/0) |
   | Framework-source reads | 6 (7/8/3) | 1 (1/0/1) |

   design-settings: the arms tie on the rubric except one design run
   (35/39), which left the `idealyst new` template's demo components
   (`planet`, `sun_glare`, …) in `src/`; their hex colours and px sizes
   failed both off-theme items and gave its 7 lint findings. The plain
   agent deleted them every time. With design-mcp the agent read the
   framework source less (1 read against 6) and cost less ($0.99
   against $1.29), with more turns.

   `design-notes` (max 32 points; runs run-0, run-1, run-2 plain, run-3, run-4, run-5 design)

   | | idealyst MCP only | + design-mcp |
   |---|---|---|
   | Rubric points, mean (each run) | 32 (32/32/32) | 32 (32/32/32) |
   | `idealyst lint` findings | 0 (0/0/0) | 1 (2/1/1) |
   | Off-theme items failed (hex, px) | 0 (0/0/0) | 0 (0/0/0) |
   | Compile commands the agent ran | 4 (5/3/3) | 4 (2/6/4) |
   | `design_generate` calls | 0 (0/0/0) | 2 (1/2/2) |
   | Active time, min | 4.5 (4.6/4.6/4.3) | 8.6 (6.2/9.9/9.8) |
   | Turns | 67 (78/65/58) | 110 (96/119/115) |
   | Agent tokens, k | 195 (184/197/203) | 272 (297/267/253) |
   | idealyst MCP payload, k | 16.3 (13.7/20.9/14.3) | 2.8 (2.0/2.3/4.2) |
   | Cost, $ | 1.83 (1.90/1.94/1.65) | 2.79 (2.57/2.85/2.96) |
   | MCP calls | 37 (45/34/32) | 62 (54/71/62) |
   | MCP errors | 0 (1/0/0) | 1 (0/3/1) |
   | Framework-source reads | 11 (12/10/10) | 24 (24/21/26) |

   design-notes: both arms scored full marks on every run. With
   design-mcp the agent took about twice as long, spent 50% more, and
   read the framework source twice as often (24 reads against 11). Every
   design run drew a `prefer-component` lint warning on its slot
   function (`fn note_list(state: &State) -> Element`): the slot shape
   design-mcp asks for trips the lint, so either the slot stub or the
   lint should change. The stub changed: a `code` slot is now a
   `#[component]` (§4.2, LumiTask #3271).

   `design-members` (max 42 points; runs run-0, run-1, run-2 plain, run-3, run-4, run-5 design)

   | | idealyst MCP only | + design-mcp |
   |---|---|---|
   | Rubric points, mean (each run) | 39 (40/40/38) | 40 (40/40/40) |
   | `idealyst lint` findings | 0 (0/0/0) | 2 (2/2/3) |
   | Off-theme items failed (hex, px) | 0 (0/0/1) | 0 (0/0/0) |
   | Compile commands the agent ran | 3 (4/2/3) | 4 (4/2/5) |
   | `design_generate` calls | 0 (0/0/0) | 4 (1/6/5) |
   | Active time, min | 5.6 (6.9/5.6/4.3) | 9.3 (10.2/8.9/8.8) |
   | Turns | 81 (89/78/75) | 106 (94/109/116) |
   | Agent tokens, k | 320 (367/259/334) | 294 (258/292/333) |
   | idealyst MCP payload, k | 32.3 (33.4/26.1/37.3) | 8.0 (9.5/4.8/9.5) |
   | Cost, $ | 2.60 (2.85/2.45/2.49) | 2.81 (2.51/2.84/3.08) |
   | MCP calls | 50 (55/49/46) | 64 (54/66/72) |
   | MCP errors | 1 (2/1/1) | 5 (1/5/9) |
   | Framework-source reads | 10 (12/9/10) | 16 (20/15/14) |

   design-members: no run in either arm used `ListStates` (every run
   lost those 2 points), though all eight browser checks, the loading,
   empty, error-with-retry and no-results states among them, passed in
   all six. Scored under the zero-length rule (below): the plain arm's
   stylesheets set `min_width` / `min_height` to `Length::Px(0.0)`, which
   now passes; plain run-2 still fails the px item for
   `Length::Px(SEARCH_FIELD_MAX_WIDTH)`. The design arm wrote no
   stylesheet. So the arms tie but for that one run, and design-mcp took
   more time (9.3 against 5.6 min) at slightly more cost. Its slot
   functions drew `prefer-component` again (2 to 3 per run; the suite
   stays on the pinned `e48a2baf0`, before #3271). Its MCP errors were
   mostly `design_edit` ops missing a field, and in one run
   `design_generate` and `vocabulary` failed with "the preview host
   didn't build" followed by framework file paths, which point the agent
   away from its own code.

   **Rubric change (Nicho, 2026-12-14):** `no_px_sizes` lets a zero
   length through (`Length::Px(0.0)`, `px(0)`) in all six scenarios; the
   layouts guide asks for it on a flex child's min size, and the
   `theme-only` lint already allows it. Any nonzero literal, constant or
   expression still fails. design-members and design-invite run-0 were
   rescored from their saved locator verdicts (plain runs 0 and 1 went
   from 38 to 40, nothing else changed); design-settings and
   design-notes had no run that failed on a zero.

   The transcripts show every run *did* read `ListStates` (all six
   described it) and turned it down because the screen's words didn't
   fit: its retry button always said "Retry", its no-results state took
   no "Clear search", and its lines were fixed at build time, so they
   couldn't name the team or quote the search. The design MCP's `states`
   skill and `collection_states` recipe also taught the hand-built shape.
   Fixed after the runs (#3282): `ListStates` takes `retry_label`,
   `no_match_action` and live `no_match` / `failed_title` / `Blank`
   titles, and `ListPhase::of(loading, error)` maps a `resource`; the
   skill and recipe use it; lint rule `prefer-list-states` flags the
   hand-built shape; the idealyst MCP's `search` ranks the `layouts` guide
   first for the words agents use; `design_edit` answers a bad op with a
   whole example of it; and a failed preview build quotes its errors.
   The px item counted `Length::Px(0.0)` on `min_width` / `min_height`,
   which the layouts guide asks for and `theme-only` passes; the rubric's
   pattern, not the code, is off there.

   **Rubric change (Nicho, 2026-12-14):** the async item (`async_send` in
   design-invite, and the same pattern in design-members, design-setup
   and design-projects) counts `spawn_then_in(` as well as `spawn_then(`.
   `spawn_then_in(&alive, task, then)` is the scoped form of `spawn_then`
   and sends through the same async path; a blocking call still fails.
   design-invite runs 0, 1 and 4 used it and were rescored from their
   saved locator verdicts (45 to 47 each). No design-members run had
   failed the item.

   `design-invite` (max 47 points; runs run-0, run-1, run-2 plain, run-3, run-4, run-5 design)

   | | idealyst MCP only | + design-mcp |
   |---|---|---|
   | Rubric points, mean (each run) | 47 (47/47/47) | 47 (47/47/47) |
   | `idealyst lint` findings | 0 (0/0/0) | 3 (3/2/3) |
   | Off-theme items failed (hex, px) | 0 (0/0/0) | 0 (0/0/0) |
   | Compile commands the agent ran | 4 (4/4/4) | 6 (7/6/5) |
   | `design_generate` calls | 0 (0/0/0) | 7 (7/4/9) |
   | Active time, min | 7.7 (7.7/5.6/9.7) | 11.6 (11.2/11.6/12.0) |
   | Turns | 95 (106/94/86) | 120 (119/112/130) |
   | Agent tokens, k | 287 (292/265/303) | 309 (331/303/295) |
   | idealyst MCP payload, k | 29.3 (22.3/31.0/34.6) | 5.0 (7.1/1.7/6.4) |
   | Cost, $ | 2.84 (3.11/2.75/2.65) | 3.01 (2.98/2.86/3.19) |
   | MCP calls | 58 (66/57/52) | 80 (87/64/88) |
   | MCP errors | 0 (0/0/1) | 9 (9/5/12) |
   | Framework-source reads | 12 (12/16/8) | 8 (1/16/8) |

   design-invite: both arms scored full marks on every run; all ten
   browser checks (validation, sending, already-a-member, retry, the
   phone sheet) passed in all six. With design-mcp the agent took half
   as long again (11.6 against 7.7 min) at slightly more cost, and read
   the framework source a little less. Its lint findings are again
   `prefer-component` on slot functions (the snapshot predates #3271).
   Its MCP errors were `design_edit` ops that named a missing state or a
   used id, or set `imports`, which a model doesn't own, and, in every
   design run, "the preview host didn't build" followed by framework file
   paths while the agent's own slot code didn't compile (quoted since
   #3282).

   **Rulings (Nicho, 2026-12-14), from design-setup:** a failed browser
   check counts against the agent. Every result here is out of the full
   maximum. The arena spine neutralizes a failed outcome whose
   `depends_on` decision passed, and every browser item in these rubrics
   depends on `compile_web`, so a run's own `scored.json` drops such a
   failure from both its score and its maximum; the tables don't. Before
   design-setup run-3, no suite run had failed a browser check. And
   design-setup's `pw_plan_rule` accepts a disabled Next: the prompt says
   only that Next "doesn't move on" with Free and more than two
   teammates. Run-3 disabled it and was re-judged from its saved
   evidence (42 of 45 to 45).

   `design-setup` (max 45 points; runs run-0, run-1, run-2 plain, run-3, run-4, run-5 design)

   | | idealyst MCP only | + design-mcp |
   |---|---|---|
   | Rubric points, mean (each run) | 45 (45/45/45) | 45 (45/45/45) |
   | `idealyst lint` findings | 0 (0/0/0) | 4 (0/9/4) |
   | Off-theme items failed (hex, px) | 0 (0/0/0) | 0 (0/0/0) |
   | Compile commands the agent ran | 6 (5/6/6) | 9 (10/8/8) |
   | `design_generate` calls | 0 (0/0/0) | 2 (0/0/7) |
   | Active time, min | 10.8 (16.6/7.2/8.7) | 10.7 (11.5/10.4/10.2) |
   | Turns | 139 (173/95/149) | 172 (182/182/152) |
   | Agent tokens, k | 359 (393/276/407) | 352 (371/334/350) |
   | idealyst MCP payload, k | 26.9 (28.9/15.4/36.3) | 11.0 (16.2/11.1/5.8) |
   | Cost, $ | 4.22 (4.81/2.92/4.93) | 4.38 (4.46/4.67/4.02) |
   | MCP calls | 97 (132/58/100) | 116 (118/128/101) |
   | MCP errors | 1 (0/1/1) | 4 (3/2/7) |
   | Framework-source reads | 14 (9/13/19) | 17 (16/18/17) |

   design-setup: all six runs scored full marks. The design arm mostly
   didn't design: the model couldn't hold `Flow`'s `steps` or
   `RadioGroup`'s `options` (`FlowStep` and `RadioOption` had no
   `PropControl`, so `design_check` said "Flow has no prop `steps`").
   Run-3 read the vocabulary and hand-wrote the screen; run-4 started a
   model, hit that check and hand-wrote it; only run-5 generated, with the
   steps in code slots. So the arms cost the same, and design-mcp
   bought nothing here but more turns. Its lint findings are
   `prefer-component`: run-5's on slot functions (before #3271), run-4's on
   hand-written positional helpers that the plain arm never wrote.
   run-0's 16.6 active minutes ran while the machine was loaded by
   other sessions' builds. Fixed after the runs: `FlowStep`,
   `RadioOption`, `SelectOption` and `SegmentOption` are records a model
   can set (LumiTask #3345, ad814ec5d).

   **Ruling (Nicho, 2026-12-14), from design-projects:** `arena live`
   serves the build with plain `python3 -m http.server`, which answers
   404 at a route such as `/projects/2`, so four of design-projects'
   eight browser items (13 of 22 points) failed in every run on the 404
   alone. Each design-projects run is served instead through a static
   server that sends `index.html` for an extensionless route
   (`suite-tools/spa-serve.py`, swapped in on the same port once the
   app is live). Plain run-0 was re-judged under it. `arena live`'s own
   fallback is LumiTask #3349.

   `design-projects` (max 41 points; runs run-0, run-1, run-2 plain, run-3, run-4, run-5 design)

   | | idealyst MCP only | + design-mcp |
   |---|---|---|
   | Rubric points, mean (each run) | 41 (41/41/41) | 40 (41/37/41) |
   | `idealyst lint` findings | 1 (4/0/0) | 2 (0/2/4) |
   | Off-theme items failed (hex, px) | 0 (0/0/0) | 0 (0/0/0) |
   | Compile commands the agent ran | 10 (9/9/11) | 9 (10/10/7) |
   | `design_generate` calls | 0 (0/0/0) | 2 (1/3/1) |
   | Active time, min | 13.3 (11.2/17.5/11.0) | 10.8 (10.3/12.0/10.2) |
   | Turns | 168 (174/149/180) | 177 (165/196/170) |
   | Agent tokens, k | 486 (430/511/518) | 473 (413/496/509) |
   | idealyst MCP payload, k | 50.9 (45.3/61.2/46.1) | 31.1 (31.5/27.0/34.7) |
   | Cost, $ | 6.65 (6.82/5.92/7.20) | 6.52 (6.08/7.32/6.16) |
   | MCP calls | 86 (90/81/87) | 98 (80/115/100) |
   | MCP errors | 2 (3/1/2) | 2 (1/2/2) |
   | Framework-source reads | 24 (28/20/25) | 21 (22/15/25) |

   design-projects: five of six runs scored full marks. Design run-4 lost
   the keyboard reorder (37 of 41): after two Alt+Up moves the focus
   fell to the page, so Alt+Down did nothing. Every run in both arms
   wrote its own code to put focus back on a task after it moved,
   because on web a keyed `for` moves a row with `insertBefore`, which
   blurs what was focused inside it; run-4's version held for one move.
   That is a framework gap (LumiTask #3350). Every design run built a
   model and generated, with the list rows and the keyboard handling in
   code slots. The arms cost the same, design-mcp a little faster. The
   lint findings are `prefer-component` in both arms: plain run-0 on its
   positional screen functions, the design runs on slot functions
   (before #3271).

   **The suite (six scenarios, 18 runs per arm):**

   | | idealyst MCP only | + design-mcp |
   |---|---|---|
   | Rubric points, of the full maximum | 730 / 738 (98.9%) | 724 / 738 (98.1%) |
   | Runs below full marks | 3 (all in members) | 5 (members 3, settings 1, projects 1) |
   | `idealyst lint` findings, all runs | 4 | 45 |
   | Cost per run, $ | 3.24 | 3.42 |
   | Active time per run, min | 7.8 | 9.3 |

   The proposal predicted fewer compile cycles, lint findings and
   off-theme values with design-mcp. None of that showed: a naive agent
   with the idealyst MCP alone built every scenario to within a few
   points of full marks (members' `ListStates` points were missed in
   both arms), on the kit and the theme, so design-mcp had little
   to remove. Where it helped: the agent read far less of the idealyst
   MCP's answers (its payload fell by 39% to 96%); it read less
   framework source on settings, invite and projects; and
   design-settings was cheaper with it ($0.99 against $1.29). Where it
   hurt: more turns everywhere, more time on notes, members and invite
   (notes about twice as long and 50% dearer), more framework-source
   reads on notes, members and setup,
   `design_edit` ops the agent got wrong, a preview-host error that
   pointed at framework paths, and lint findings from the slot shape it
   asked for (#3271, after the snapshot). The model also couldn't hold
   every kit prop: design-setup's agents abandoned it for hand-written
   code when `Flow`'s steps and `RadioGroup`'s options were missing
   (#3345). The design arm's two extra misses (settings run-5 left the
   template's demo code in place; projects run-4's focus workaround held
   for one move) are agent slips the plain arm happened not to make. With the fixes since
   the snapshot (#3271, #3282, #3345) a rerun should lose most of the
   design arm's lint and errors; whether it then beats the plain arm is
   not shown here.

**Phase 2: apps and data.** App files with `AppFrame`, swap and stack
navigators and routes; `SplitView` and `Flow` screens; the primitives
tier with sheet references; `resource` bindings through `ListStates`;
`call` actions for `#[server]` functions; recipes as starting models;
`design_guide`; `idealyst mcp design` moved over.

**Phase 3: builder.** `design-model` in wasm, the web host, the canvas
and property panel, and the one-way import from existing `ui!` code.

---

## 9. Decisions

Nicho answered these on 2026-12-10.

1. **Generated modules are committed**, with the `@generated` header,
   and `design_check` in CI catches hand edits.
2. **`design-mcp` replaces `idealyst mcp design`**, with one release
   where the old command points to the new binary (§6.3).
3. **The host build turns on `previews`**, like `idealyst docs`. Dev
   and release builds still never compile `PropControl`.
4. **One instance can be restyled**, for more control on one screen, but
   only with tokens, through a node's `restyle` entry (§2.2). The theme
   stays in charge; a restyle that repeats belongs in `brand.rs`.
5. **The closed action set is the first pass**: `set`, `toggle`,
   `navigate`, `toast`, then `call` in phase 2. A low-code action system
   for the builder is its own later design (§2.1).
6. **Previews are web-only until the builder.** Long term they render
   through the GPU backend, which is cross-platform with no webview
   (§4.1).
7. **Model files are JSON.**

8. **Escape nodes are switched on per file, and hard-coded values
   warn.** A new model file allows only the kit; project components,
   primitives and code nodes are each switched on in that file's
   `palette`. The `theme-only` check warns on a hard-coded colour or
   size in escape code, and refuses to generate only when the file sets
   `strict_theme`.

No questions are open.
