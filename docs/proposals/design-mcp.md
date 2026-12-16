# Proposal: a design-model MCP and a stock preview app

**Ship one preview app per kit release.** Open it in a browser, upload
the design JSON and try the screen at phone and desktop widths. Change
a field, flip a switch, open the dialog. A teammate with just the file
can see the same branded screen. Neither person needs the app's source,
a Rust toolchain or a working build.

The agent edits the same JSON through `design-mcp`. The default palette
is `idea-ui` and `idea-ui-layout`, with real controls, regions and theme
tokens. The stock preview draws that kit and labels the places where the
app supplies code. To see the app's own chart, opt into the project host.
To ship the screen, export `#[component]` and `ui!` code (§4.2).

> **Status.** Phases 0–2 are built (LumiTask #2785). The
> [current tools](../../crates/design/README.md) use a per-project
> native host for vocabulary, SSR previews and prop spelling.
> [`design-live`](../design-live.md) already draws a model interactively,
> including on web. The stock app, its JSON additions and the change of
> default are proposed for phase 3 (§8, #3581).

---

## 1. The problem: where agents translate

An agent can start with a compiled recipe and still get the Rust wrong
when adapting it to a screen. A typed model gives the checker and the
generator a share of that work. The agent can review the design before
it exports any Rust.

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
| breakpoint read once at build time, so the phone layout sticks | `.get()` outside a reactive closure | the kit layouts own their breakpoints |
| a data screen with no loading, empty or error state | the `states` skill is prose | a collection bound to a `resource` must go through `ListStates` |

None of these are design errors. The agent knew what screen it wanted.
They are translation errors, and agents repeat them across sessions
because each session re-learns the spelling rules.

---

## 2. The design model

### 2.1 What a model file holds

A model describes one **component** or **screen**. An **app** names
a navigator and routes pointing at screen files. The
[settings fixture](../../crates/design/fixture/design/settings.screen.json)
shows the current format. This shorter example shows the proposed kit
target (§2.5) and marks the chart as a project component (§4.1).

```jsonc
{
  "format": 2,                           // proposed schema version
  "kit": "2026.12.1",                    // illustrative release id
  "kind": "screen",
  "name": "SettingsScreen",
  "doc": "Profile, notifications and the danger zone.",
  "palette": ["kit", "project"],
  "project_components": ["design_fixture::UsageChart"],
  "theme": {
    "base": "light",
    "tokens": {
      "color.surface": { "color": "#f8f9ff" },
      "spacing.md": { "px": 16 }
    }
  },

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
      "body": { "id": "body", "c": "idea_ui::Stack", "props": { "gap": { "choice": "lg" } },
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
              { "id": "u1", "c": "design_fixture::UsageChart",            // project component (§2.2)
                "props": { "range": { "choice": "Month" } } }
            ] },
          { "id": "s4", "c": "idea_ui_layout::Section", "props": { "title": { "text": "Danger zone" } },
            "children": [
              { "id": "del", "c": "idea_ui::Button", "props": {
                  "label": { "text": "Delete workspace" }, "tone": { "choice": "danger" },
                  "variant": { "choice": "outlined" }, "on_click": { "handler": "ask_delete" } } }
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
                      "props": { "label": { "text": "Delete workspace" }, "tone": { "choice": "danger" },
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
  - `if` tests a bool or optional value read from state or a derived
    slot. `for` takes a list state or resource, an `as` name and a `key`.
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
  | `{"text": …}`, `{"bool": …}`, `{"number": …}`, `{"choice": key}`, `{"some": v}`, `{"none": true}`, `{"group": […]}` | literal data, lowered to `ControlValue` (§2.4) |
  | `{"list": […]}`, `{"record": type, field: value, …}` | a list prop and a value-type record, for props like `PageHeader.actions: Vec<Action>`, breadcrumb trails, `SidebarItem`s |
  | `{"token": "spacing.md"}` | a style token by path, from the catalog's token slice |
  | `{"icon": "icons-lucide::pencil"}` | an icon from a registered icon set |
  | `{"read": id}` | read-only binding to state or derived |
  | `{"bind": id}` | two-way binding to matching state. A kit control (`Field`, `Switch`, `Select`, …) only reads its `value` and reports edits through `on_change: Fn(T)`, so codegen writes the state from `on_change`; a model's own `on_change` handler runs after that write |
  | `{"handler": id}` | a handler entry |
  | `{"sheet": path}` | a primitive's project stylesheet |
  | `{"slot": name}` | a hand-written expression of the prop's type |

  Node props cannot define raw colours, lengths or styles (§2.2).
- **State.** `state` entries become `signal(init)` locals. `derived`
  entries become `rx!`/`memo` and their expression is always a slot: the
  model does not grow an expression language.
- **Handlers.** A handler names a slot or lists closed actions. `set`
  and `toggle` change state, `navigate` selects a route or goes back,
  `toast` shows a message and `call` names a server function. A fuller
  action language for the builder is a separate design.
- **Slots** are the boundary with hand-written Rust. A slot has a name
  and a type the generator derives from where it is used (`Fn()` for a
  handler, `Option<String>` for `name_error`, a `#[component]` for a
  `code` node). §4.2 links the generated module and its slots.

### 2.2 The palette: design system first, with a themed escape hatch

A model file names which **palette tiers** it may use. The default is
the first tier alone.

| Tier | What | In the default palette | Styling input |
|---|---|---|---|
| `kit` | idea-ui components and `idea-ui-layout` (layouts, header, toolbar, blocks, adaptive overlays) | yes | choice props (tone, variant, size, gap keys), and a token-only `restyle` per instance |
| `project` | the app's own `#[component]`s from the catalog | opt in | whatever its props are; its insides are code and get the theme lint |
| `primitives` | `view`, `text`, `image`, `icon`, `scroll_view`, … | opt in | only `{"sheet": path}`: a reference to a `stylesheet!` written in code over the theme's token vocabulary |
| `code` | a slot `#[component]` taking the screen's state | opt in | none in the model; its code gets the theme lint |

**The kit tier is the design system.** `design_new` scaffolds a screen
on a kit layout.

- **The brand travels with the design.** Propose an optional `theme`
  object on the screen, component or app. Start from the kit's light or
  dark theme and overlay a map of token paths to typed values. Only
  this map can define a colour or size. Check each path and value kind
  against the release's token vocabulary before installing it. An
  omitted token inherits the base. An unknown token or the wrong kind
  points back to the entry. An app supplies one theme for its routes,
  so flag conflicting screen themes when assembling it.

  The stock app installs those tokens before mounting the tree.
  A fresh upload starts from the base again. The same JSON can supply
  the app's token values at export. Keep arbitrary defaults, style
  functions and other Rust in the app's `brand.rs`. Only the project
  host can run that install. Report which theme was used, including
  the kit default for a file with no brand data.

- **One instance can still be restyled, in theme terms.** For more
  control over one component on one screen (this card's padding, that
  button's radius), a kit node takes a `restyle` entry: per slot, a
  property and a **token** (`{"root": {"radius": {"token": "radius.lg"}}}`).
  The current walker draws the theme and notes an unapplied restyle.
  Stock previews should resolve these overrides from the same tokens
  as export and flag any they cannot draw. Move recurring choices to
  the brand.
- **The kit owns the breakpoints.** Following “Choosing a layout” in
  `RULES.md`, `design_new` offers a `Content`, `Table` or `Blank` page,
  `SplitView` in `Nav`, `Detail` or `Inspector` mode, or a `Flow`.
  The same screen can show a drawer on a phone and a pinned sidebar
  on desktop.

**The escape hatch** is for something the kit can't draw: a chart, a
canvas, a board. It works at three levels, and none of them lets a
prototype drift off the theme quietly:

1. **Nodes take tokens.** A primitive's only styling input is a named
   `stylesheet!`. A project check verifies its token vocabulary. The
   stock app cannot load the sheet's Rust and flags the missing style.
2. **Project checks reach into code.** `design_check` looks for the
   project component sources, referenced sheets and slot module and
   reports `theme-only` findings. `brand.rs` defines the theme and is
   exempt. Findings warn unless `strict_theme` makes them errors.
   An upload has no Rust to lint. Say which checks were skipped (§8).
3. **Drift is visible.** List the nodes outside the kit. The host's
   probe perturbs registered tokens and compares the resulting styles.
   Report unchanged kit nodes and fixed values in escape nodes. A
   placeholder tells us nothing about the component's colours or sizes,
   so exclude it from that comparison and list it as untested.

### 2.3 What the model deliberately leaves out

- An expression language. Every expression that isn't a literal, a
  binding or one of the closed actions is a slot. The hot-reload study
  of CrewForge history found 61% of `ui!` edits add or change a dynamic
  expression; trying to model those as data would turn the model into a
  worse Rust.
- Raw styles on nodes, `stylesheet!` bodies and `component_styles!`
  definitions. Brand data sets tokens, and nodes use those tokens.
- Async plumbing. A `resource` declaration names a fetch slot or server
  function. A `ListStates` node names the resource and supplies a rows
  region. Only the exported app fetches data or sends mutations.

### 2.4 Types come from the catalog and preview controls

The catalog's Rust type strings alone can't tell the editor what choices
a `ToneRef` allows. A `previews` build records the controls, examples and
defaults derived from the props. `design-host` builds a
`design_model::Vocabulary` from the linked catalog and preview functions.
It includes public paths, binding information, tokens, icons, sheets and
restyle slots. The project host also reads server signatures from source.

- `design-model` lowers literal values to `ControlValue` against the
  prop's `Control`. `Control::List` and groups cover lists and records
  such as `PageHeader.actions`.
- `Preview::render_filled` takes the values plus regions and bound
  signals. `Control::Element { lazy }` describes a region, wrapped in
  `Optional` when needed. `Fill::Anchor` supplies an overlay trigger.
- `Preview::code` and `imports` spell values for export. Rendering a
  component and compiling its generated call exercise different paths.

### 2.5 Versioning

**Which JSON can I read?** `format` is the schema version. Today it is
1. `Model::load` runs the migration table, and `App::resolve` checks the
app format. Extend both for the new fields. Keep node ids stable across
migrations, edits and canvas selection.

**Which components will I see?** Propose a required `kit` release id on
new models and apps. It selects one published combination of component
crates, icon sets and vocabulary. The existing optional `Model.catalog`
map records crate versions at the last check. It can't select a renderer
on its own.

`design_new` stamps the release it uses. Require the same target across
an app's screens. On a mismatch, show the requested and installed
versions and offer the matching previewer or an explicit upgrade.
Recheck choices, props, tokens and icons before saving an upgrade.
For untargeted format 1 files, offer to try the installed kit with a
warning and pin it only on confirmation. Opening a file never rewrites it.

---

## 3. The MCP tool surface

Keep the eight tools. In the proposed default mode they read JSON
relative to the chosen directory and use the shipped kit vocabulary.
Only project-specific requests and Rust export need project discovery
(§6.2).

| Tool | Input | Output |
|---|---|---|
| `vocabulary` | `kind`: component, layout, primitive, sheet, token, icon, server_fn, recipe, skill or rule; `name?`; `filter?`; `palette?` (default `kit`) | What the model can use, as model types: a component's props with kind, choices, default, binding capability and doc; a layout's regions and which `RULES.md` case it is for. Never Rust type strings. |
| `design_new` | `kind`, `name`, `layout?`, `from?` (a recipe or another model), `navigator?`, `routes?`, `path?` | a component, a screen on a kit layout or an app referencing screens |
| `design_get` | `path`, `node?` | the model or one subtree, with ids |
| `design_edit` | `path`, `ops[]` | apply the batch and report diagnostics for the resulting model |
| `design_check` | `path` | diagnostics: errors (won't generate), warnings (house and kit rules), and the list of nodes outside the kit |
| `design_preview` | `path`, `widths?` (default 390 and 1280), `route?`, `state?`, `image?`, `theme?` | outline, notes and optional PNG per width, or a comparison report for `probe` |
| `design_generate` | `path`, `write` (default false), `check` (run `cargo check` on the crate) | the generated module, the slot stubs it needs, and where they go |
| `design_guide` | `kind`: `skill` \| `recipe` \| `rule` \| `search`; `name?` / `query?` | the existing advice content and the kit's `RULES.md` by rule name (§6.3) |

**Edits are operations.** Send an array of objects. A label change is
one `set`. Other operations include `insert`, `move`, `wrap`, `restyle`,
`add_state` and `add_handler`. Use `set_file` for resources or app
routes. A parse or application failure leaves the batch unapplied.
A successful edit can save a model with diagnostics. For instance, an
agent may need another edit to supply a missing binding.

**Validation depends on what the checker can see.** Keep the layers
distinct in the report.

1. *Schema* checks the palette, component paths, props, choice keys,
   regions, required values and unique ids.
2. *Bindings* check state types and the prop's read or write capability,
   handler references, loop keys and resources. A collection needs a
   `ListStates` with a matching `for` in `regions.rows`.
3. *Theme* checks the token kinds and restyle slots, and the vocabulary
   of a primitive's sheet when project definitions are available.
4. *Kit rules* cover `header-per-screen`, `one-scroller`,
   `header-actions` and `overlays` from `idea-ui-layout/RULES.md`.
5. *House rules* cover `one-primary` and `labelled-inputs`.
6. *Escape code* gets the `theme-only` lint (§2.2).

Layers 1–3 block export on errors. Kit and house rules warn. Layer 6
runs with project sources and follows `strict_theme`. The stock report
lists deferred project checks separately. Never describe a successful
preview as proof that the Rust compiles.

---

## 4. Previews and code generation

### 4.1 The stock preview app

**Build once per release.** Link `idea-ui`, `idea-ui-layout`, their
navigation components and the supported icon sets with `previews` on.
Publish the wasm app, its assets and the matching `Vocabulary` together
under the kit id. Generate the vocabulary at release time. On web,
`idealyst build --web` supplies the component table installed by
`idealyst::entry!`. Check the shipped vocabulary against that table and
the icon registries. The [web fixture](../../crates/design/live/web/src/lib.rs)
uses a trimmed vocabulary for Settings. The release needs the whole kit.
In particular, the primitive icon fallback in `design-live` knows Lucide
today. Verify every advertised set in the web build.

**Open a design.** Choose or drop one JSON file. Read it locally in
the browser. A screen or component stands alone. For an app, propose
one JSON object containing the app and a map of screen paths to models.
Resolve `routes[].screen` against that map with `App::resolve`. The MCP
can assemble the same input from the files under `design/`. Missing
screens name the route and path. An upload cannot read local files,
follow URLs to fetch missing screens or write to a model's `output`.
Use bundled assets and mark unavailable images.

**Check before mounting.** Validate the format and kit, then the
palette, ids, bindings, regions, routes, tokens and samples. Keep
`design-live`'s limits of 2,000 nodes and 64 levels per screen. Bound
the input size and expanded rows too. Show a bad revision's diagnostics
in place of the design, naming the screen and node where possible.

Today `DesignView` checks the model against its `Palette`. An unknown
component, a missing sheet or an unknown server function can fail that
check before the walker sees it. Add a shared stock check that produces
a renderable copy and a list of substitutions. Preserve the source
model for editing and export. Require an explicit `project_components`
entry and the `project` tier for custom paths. Keep the kit namespaces
reserved, so `idea_ui::Buton` still fails. For older designs, offer
to mark unrecognised paths outside the kit as project components for
this preview. Check the local
parts of fetches and calls, including state references and refresh
targets. Defer only the checks needing project definitions, such as
server argument types. The live view and still renderer must accept the
same checked copy.

**Try it.** Mount `DesignView` with the release palette and real
signals. Supply the app frame, navigator and toast host. A new upload
starts a fresh session. Revisions of the same screen keep compatible
state by id, as `design-live` does today.

| What the design names | What the stock app does |
|---|---|
| Kit component or layout | Build the real component with its props, children and regions. A bound Field or Switch writes back to state. |
| Project component or `code` node | Draw a labelled placeholder with the component path or slot name and node id. In §2.1 the chart is a box marked `UsageChart`. The fields around it still work. |
| Prop, derived or handler slot | Name the slot in the outline and on its control. Use a forced value or the available default for data. A press reports the handler slot without running Rust. |
| Primitive with a project sheet | Show the primitive and note the omitted sheet by name. Never look up a missing native sheet factory on web. |
| `set`, `toggle`, `navigate`, `toast` | Run the existing live actions. Wire `navigate` to the injected route callback, including Back. A standalone screen reports that it has no navigator. |
| Collection | Use the existing `resources[].preview` data for `ListStates`. Accept `"loading"`, `{"failed":"Offline"}` or `{"rows":["Ada"]}`. Rows are unique strings keyed by `self`. Empty rows with a nonempty query show no matches. |
| `call` | Play a canned success or failure from the JSON. Never dispatch an RPC or run a fetch slot. |

Today the walker ignores `call`. Propose a `preview` field on each
call action with a canned result such as `{"error":"Offline"}` or
`{"ok":true,"rows":["Ada","Sam"]}`. Rows require a `refresh` target.
For the [invite fixture](../../crates/design/fixture/design/invite.screen.json),
a failure sets `failure` to “Offline”. Retrying with a success clears it
and can replace `members` with sample rows including the new name.
Mirror the generated handler's `busy` guard and completion, leaving
other actions in the handler free to run immediately. With no sample,
name the unplayed call and leave state alone. Export ignores samples.

**For an agent**, `design_preview` uses the same release at 390 and
1280 by default. Pass in the selected route and forced state, such as
`confirm_delete`. Return the rendered text in node order, notes naming
the substitutions, and a PNG at each requested width unless `image`
is false. Label the kit, theme and mode. A probe compares only the
nodes the renderer can draw.

**For a project**, explicitly select the existing native host (§6.2).
It can draw the real `UsageChart`, apply project sheets and run the
app's theme install. Its SSR stills use the same walker with inert
handlers. Linking the project doesn't make slot bodies or live server
calls part of a preview. A build failure affects only this option and
project-dependent exports. Never start a project build to resolve an
upload.

### 4.2 What the generator writes

**Generation is an explicit export.** Nothing in the upload, edit or
preview loop needs a generated module, slot stub, `spell` request or
`cargo check`. When the user asks for Rust, `design_generate` validates
against the destination project's full vocabulary. Resolve every
placeholder to the original declaration, check sheets and server
signatures and report any kit mismatch. Never emit the preview copy.

The [settings model](../../crates/design/fixture/design/settings.screen.json),
[generated module](../../crates/design/fixture/src/design/settings_screen.rs)
and [filled slots](../../crates/design/fixture/src/design/settings_screen_slots.rs)
show the boundary.

- `design-codegen` writes a `#[component]` with `ui!`, inline children,
  bindings and handler wiring. The host's `spell` request uses
  `Preview::code` and `imports` for literal props. A bound Field gets
  an `on_change` that writes its signal. A node's `restyle` becomes a
  token-based slot override.
- A `code` slot is itself a `#[component]`. The generator imports
  `NameNote` for `name_note` and calls it with the screen state.
  `name_error` is a derived value and `save_profile` a handler. Their
  functions live in the developer's `_slots.rs` file, created once.
- Exporting an app emits the frame and its screens together. The
  default destination is `src/design/`. With `write` off, inspect the
  output first. With `write` and `check` on, run `cargo check` after
  writing. Compiler errors belong to export and leave the JSON usable.

Keep the generator accountable to CLAUDE.md §9. Leave default props
and absent optional handlers out, use the narrowest signal capability
and key reactive loops. The
[fixture proof](../../crates/design/fixture/tests/proof.rs) compares the
committed module with fresh output, lints the screen and slots, and
checks compiled SSR against the project preview at both widths. A
stock placeholder cannot stand in for that check.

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
- A proposed `eject: true` option removes the `@generated` header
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

### 6.1 What ships

The [design crates](../../crates/design/) divide the work this way.

| Crate | Job |
|---|---|
| `design-model` | JSON, migrations, ops, app resolution and checks against a vocabulary. Builds for wasm32 with serde and serde_json. |
| `design-rules` | Kit and house rules over the model. |
| `design-live` | `DesignView`, the palette and the walker shared with SSR. |
| `design-host` | Native vocabulary, SSR, probe comparison and prop spelling over a JSON lines protocol. |
| `design-codegen` | Modules and slot stubs, asking a speller for prop code. |
| `design-mcp` | The eight tools, files, project discovery, host process and screenshots. |
| `design-fixture` | Models, generated modules, hand-written slots and checks against compiled screens. |

**Proposed release.** Ship the static web app in §4.1 and give
`design-mcp` the same assets and vocabulary. Recommend using that wasm
app in headless Chromium for MCP stills. This keeps the interactive view
and screenshots on one renderer. It needs a browser even for an outline,
so report a missing browser separately from a bad design.

**Native option.** A prebuilt stock host inside `design-mcp` could link
the kit once and reuse `design-host` for fast SSR outlines and probes
without a browser. PNGs would still need Chromium. It adds binary size
and a second rendering path to check for agreement on text, theme,
routes and substitutions. Measure that cost against browser startup
before shipping both. This option is independent of the per-project
host and of the longer-term GPU renderer.

### 6.2 Where Cargo enters

**Today**, the handshake and bundled guidance work without a project.
Even reading a model goes through `DesignService::root`, which gets the
project via `cargo metadata`. Obtaining the vocabulary or rendering a
preview starts the host. `Host::ensure` rebuilds it when the project's
Rust sources change.

**In stock mode**, resolve files under `--project` or the working
directory directly. Serve the release vocabulary and run `design_new`,
`design_get`, `design_edit`, `design_check` and `design_preview` without
project discovery. Keep screenshot storage independent of Cargo's
target directory. A broken app or absent toolchain must have no effect
on these operations.

**In project mode or at export**, discover the library crate and
generate the host under `target/idealyst/<package>/design/host`.
It links the app and kit with `previews` on and uses `brand::install`
when detected in `src/brand.rs`, otherwise the kit's light theme. The
protocol has four requests, `vocabulary`, `render`, `probe` and `spell`.
The MCP takes PNGs from the SSR document with headless Chrome. Keep
this path available for project vocabulary, source checks, real project
components and export. An uploaded file cannot select it.

### 6.3 Relation to the design guidance

`design-mcp` embeds the skills, recipes and layout rules and exposes
them through `design_guide` and `vocabulary`. All nine recipes have
starting models. The `brand_module` starter currently demonstrates the
brand and leaves installation to Rust. Give its stock version the
corresponding token data. For one release `idealyst mcp design` forwards
to `design-mcp` on PATH. `idealyst mcp install --design` registers it
directly.

---

## 7. The path to an app builder

**The stock app is the builder's first slice.** Give it a file picker
and a live viewport first. A reviewer can use the whole design before
there is a canvas editor. Keep the same loader, kit vocabulary, model
checks, theme and simulated responses when editing arrives.

- **Play and edit.** In play mode, presses reach the components.
  In edit mode, intercept a press to select a node. `design-live` tags
  each component's first element with the node id as its `test_id`.
  Map that id back to the tree, scoped to the selected screen.
- **Insert and change.** Use the kit layouts as templates, regions as
  drop targets and `Control`s for the property panel alongside token,
  icon and binding pickers. Show the sample data next to its resource
  or call.
- **Save.** Send the same ops as `design_edit` to `design-model` in
  wasm. Keep prior revisions for undo. Save the source JSON with its
  kit target, preserving project references even where the canvas
  shows placeholders. Export to Rust stays a separate command.

---

## 8. Phases

**Phase 0 (built).** Preview controls and defaults in the catalog,
region props, lists and records, overlays, shared state, stylesheets
and restyle slots (§2.4).

**Phase 1 (built).** One whole screen, end to end, on the kit.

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

The proof uses the settings fixture linked in §2.1 through the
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

**Phase 2 (built).** Apps with `AppFrame`, swap and stack navigation,
routes, `SplitView` and `Flow` screens, themed primitives, collections,
server calls, recipe starters, `design_guide` and CLI forwarding.
The [fixture tests](../../crates/design/fixture/tests/) cover the nine
recipes' 27 render cases, resource states, retry, navigation and input.

### What the Arena runs tell us

In the four design-MCP runs of Settings and Members in
[LumiTask #3451](https://lumitask.app/lumi/idealyst/t/3451), previews
that rebuilt the project host took 13–17 seconds. In three runs a
broken app blocked previews even when the model was valid. Moving
the kit build to release time removes that dependency. It says
nothing about whether the exported Rust will compile.

The transcripts also point to three fixes.

| Finding | Where it belongs and how to check the fix |
|---|---|
| `design_edit` rejected operations sent as JSON strings with an unclear error in three of four runs. | **Fold into phase 3a.** Keep the array-of-objects contract. Catch a quoted array at the tool boundary and a quoted entry at its index. Show a valid example such as `"ops":[{"op":"remove","id":"s1"}]`. Check that neither error changes the file. |
| `design_generate` wrote a `settings_screen.rs` that failed to compile after `design_edit` accepted the model. Rust reported `Reactive<Option<ToneRef>>: From<Option<idea_ui::tone::Danger>>`. | **Separate export fix.** Reproduce the optional tone in a generated fixture and compile it. Check the spelling of the inner `ToneRef` before wrapping it in `Some`. A rendered Button alone cannot catch this. |
| `design_check` missed hex colours and px sizes in slot code. | **Separate project lint fix.** `DesignService::theme_only` already includes `model.slots_path()`. It skips missing or unreadable files and only forwards `theme-only` findings. Reproduce the missed forms in a filled slot, distinguish skipped files from clean ones and check warnings plus refusal under `strict_theme`. Keep theme-derived lengths valid. |

### Phase 3 (proposed)

**3a. Ship the stock previewer.** Package the wasm model, web host and
kit vocabulary. Add the kit target, brand data, upload, stand-ins and
sample responses. Switch the MCP default with it. Keep the current
project host as an explicit option. Prove the boundary with these cases.

1. Open Settings without a checkout. Change the brand, toggle the
   switch and open the dialog. Compare the browser and MCP at 390 and
   1280. The chart and code slot have labels. Project mode draws the
   actual chart and the probe can inspect it.
2. Open an app with two routes. Navigate and go back. Show Members
   loading, failed, empty, filtered and populated. Try Invite with
   failure and success. Observe no server traffic.
3. Repeat the MCP edit and preview with a broken project and with
   Cargo unavailable. Neither invokes Cargo, builds a host, generates
   Rust or touches slots. Record first-open and repeat-preview times
   separately.
4. Reject an unknown kit component, invalid token, missing route file
   and incompatible kit with actionable diagnostics. Verify an older
   file can be tried without changing it.

**3b. Edit on the same canvas.** Add selection, tree, property panel,
drag and drop, bindings, sample editing, undo and save (§7). Round-trip
a design through the builder and MCP and check that both reopen it with
the same ids and kit.

**3c. Import existing screens.** Use `macros-parse` for the one-way
`ui!` import in §5. Keep dynamic expressions in code-owned slots. A
richer low-code action system and GPU rendering remain separate designs.

---

## 9. Decisions

**Standing decisions from Nicho (#2785).**

1. Commit generated modules with their `@generated` header. The model
   owns the tree and the developer owns the slots. Check for drift in CI.
2. `design-mcp` replaces `idealyst mcp design` with one release of
   forwarding (§6.3).
3. Enable `previews` for preview builds. Ordinary apps need no preview
   dependency to run exported screens.
4. Allow one-instance restyles with tokens only.
5. Keep the first action set closed to `set`, `toggle`, `navigate`,
   `toast` and `call`.
6. Target the web for previews. The longer-term GPU renderer should
   draw the same tree across platforms without a webview.
7. Store models as JSON.
8. Enable escape tiers per file. Hard-coded colours and sizes in escape
   code warn and block generation under `strict_theme`.

**Proposed changes for review (#3581).** Make the versioned stock web
app the default for both people and agents. Build it with `previews`
once per release. Carry brand tokens and sample behaviour in JSON.
Label app code and deferred checks. Keep the project host for explicit
project previews and full project validation at export. Make upload
and playback the first deliverable of the builder.

### Open questions for Nicho

1. **How should people open a preview?** I recommend a hosted,
   versioned web app that reads the file locally. Should the first
   release also include an offline bundle?
2. **Does the MCP need browser-free outlines and probes from day one?**
   I recommend starting with the same wasm app in headless Chromium
   and measuring it before adding a native stock host.
3. **Where should the brand live?** I recommend inline tokens for a
   standalone design and one shared theme on an app. Do teams also
   need a sibling theme file shared across independent designs?
4. **How strict should kit matching be?** I recommend an exact release
   for targeted designs and a warning before trying older files. Should
   compatible patch releases open automatically?
