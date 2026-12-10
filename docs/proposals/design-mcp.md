# Proposal: a design-model MCP

An agent building idealyst UI today writes Rust straight away. It reads
design advice from the `idealyst-design` MCP, looks props up in the
`idealyst` MCP's catalog, and then translates both into `#[component]` +
`ui!` code by hand. Most of the mistakes we see in agent-written screens
happen in that translation, not in the design.

This proposal adds a second kind of design tool: a **design model**. A
screen or component is first written as typed data in the framework's
own vocabulary (idea-ui components with their real props, style tokens,
breakpoints, state, handlers, routes). An MCP edits that data, checks it
against the project's catalog and the house design rules, renders it at
phone and desktop width, and generates the `#[component]` + `ui!` code
mechanically. The same model is what a visual app builder would edit
later.

> **Status: proposal.** Nothing here is built. It was written after
> reading `crates/mcp/design-server`, `crates/mcp/catalog`,
> `crates/runtime/macros-parse`, `crates/runtime/template`,
> `crates/runtime/vocabulary/src/previews.rs`, the SSR backend and the
> idea-ui surface. The direction it was asked to test is mostly sound;
> §2.3 and §4.1 change it in one important way (previews and code
> spelling come from a compiled **preview host**, not from the catalog
> alone), and §5 recommends a narrower round-trip than "model as source
> of truth for everything".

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
| `subtitle = "…"` where the prop is `Option<String>`, or the reverse; `label = rx!(Some(label.get()))` to pass an inline prop on | prop spelling depends on `#[props]` wrapping rules the agent has to remember | the value is data (`{"text": "…"}`); codegen spells it from the prop's real type |
| `ButtonVariant::Outlined` vs `variant::Outlined`, `tone::Danger` vs `Tone::Danger` | open-set markers and enums are spelled differently per component | the value is a choice key from the catalog; codegen writes the path and its `use` |
| `Rc::new(closure)` in a prop position that won't coerce (the `settings_form` recipe carries a comment explaining the workaround) | handler types are trait objects | handlers are named entries; codegen binds them with `handle(…)` |
| `View(...)`, `Image(...)` PascalCase primitives, routed to component dispatch | §9.2 casing rule | node kinds come from the catalog; the generator writes the canonical name |
| `.into_element()` after `ui!` (811 of them in one app) | copied from an old example | the generator never writes it |
| children pushed into a `Vec<Element>` outside `ui!`, unkeyed reactive `for` | §9.3, §9.4 | children are tree nodes; a `for` over state needs a `key` to validate |
| an `Option` handler wired to a no-op closure | §9.6 | an unset handler prop is simply absent from the generated call |
| `Signal<T>` prop where `ReadSignal<T>` is enough; a two-way prop given a plain value | §9.6a | bindings are checked against the prop's capability |
| hex colours and px gaps in screens; a `Color` token on a `Length` prop | the house "tokens only" rule is prose | the model has no raw style values; token refs are typed by `value_type` |
| breakpoint read once at build time, so the phone layout sticks | `.get()` outside a reactive closure | responsive values are a node kind; codegen always emits the reactive form |
| a data screen with no loading, empty or error state | the `states` skill is prose | a `resource` binding requires its states, or the check warns |

None of these are design errors. The agent knew what screen it wanted.
They are translation errors, and they are the ones agents repeat across
sessions because each session re-learns the spelling rules.

---

## 2. The design model

### 2.1 What a model file holds

A model file describes one **component** (a reusable piece with props)
or one **screen** (a component that a route mounts). An **app** file,
added in phase 2, holds navigators and routes and points at screen
files.

```jsonc
{
  "format": 1,                          // schema version (§2.4)
  "kind": "screen",                      // component | screen
  "name": "SettingsScreen",              // becomes the #[component] fn name
  "doc": "Profile, notifications and the danger zone.",
  "catalog": { "idea-ui": "13.2", "my-app": "0.4.0" }, // what it was checked against

  "props": [                             // only for kind = component
    { "name": "workspace", "type": "String", "doc": "Workspace display name." }
  ],

  "state": [                             // becomes signal(...) locals
    { "id": "display_name",   "type": "String", "init": { "text": "" } },
    { "id": "updates",        "type": "bool",   "init": { "bool": true } },
    { "id": "confirm_delete", "type": "bool",   "init": { "bool": false } }
  ],

  "derived": [                           // memo/rx!; the expression is code
    { "id": "name_error", "type": "Option<String>", "slot": "name_error" }
  ],

  "handlers": [
    { "id": "ask_delete", "do": [{ "set": "confirm_delete", "to": { "bool": true } }] },
    { "id": "save",       "slot": "save_profile" },          // hand-written
    { "id": "delete",     "slot": "delete_workspace" }
  ],

  "tree": {
    "id": "n1", "c": "crate::page_layout::Page",
    "props": { "title": { "text": "Settings" }, "width": { "choice": "Narrow" } },
    "children": [
      { "id": "n2", "c": "crate::page_layout::Section",
        "props": { "title": { "text": "Profile" } },
        "children": [
          { "id": "n3", "c": "idea_ui::Field",
            "props": {
              "label": { "text": "Display name" },
              "value": { "bind": "display_name" },          // two-way prop: needs state
              "error": { "read": "name_error" }
            } },
          { "id": "n4", "c": "idea_ui::Button",
            "props": { "label": { "text": "Save profile" }, "on_click": { "handler": "save" } } }
        ] },
      { "id": "n5", "c": "idea_ui::Stack",
        "props": {
          "axis": { "responsive": { "base": { "choice": "Column" }, "md": { "choice": "Row" } } },
          "gap":  { "token": "spacing.md" }
        },
        "children": [ { "id": "n6", "code": "usage_chart" } ] }   // an Element slot
    ]
  }
}
```

`Page` and `Section` here are the app's own components (the `page_layout`
recipe's), which is the point: a model uses whatever the project's
catalog has, not only idea-ui.

The parts:

- **Nodes.** Every node has a stable `id` (never reused in a file) and
  one of:
  - `c`: a catalog component or primitive, by path. Primitives use their
    lowercase name (`view`, `text`).
  - `if` / `match` / `for`: control flow, as the `ui!` macro has it.
    `if` and `match` take a state or derived ref as the condition; `for`
    takes a list state, an `as` name and a required `key` field.
  - `code`: an element slot. A named hand-written function returning
    `Element` goes here (a chart, a canvas, anything the model doesn't
    cover).
- **Prop values.** One small closed set:

  | Value | Meaning |
  |---|---|
  | `{"text": …}`, `{"bool": …}`, `{"number": …}`, `{"choice": key}`, `{"some": v}`, `{"none": true}`, `{"group": […]}` | literal data. Exactly the preview `ControlValue` shapes (§2.3). |
  | `{"token": "spacing.md"}` | a style token by path, from the catalog's token slice |
  | `{"icon": "lucide::check"}` | an icon from a registered icon set |
  | `{"read": id}` | read-only binding to state or derived |
  | `{"bind": id}` | two-way binding: the prop must be a `Signal<T>` of the state's type |
  | `{"handler": id}` | a handler entry |
  | `{"responsive": {"base": v, "md": v, …}}` | a value per breakpoint, any of the above inside |
  | `{"prop": name}` | pass one of the component's own props through |
  | `{"slot": name}` | a hand-written expression of the prop's type |

  There is deliberately no raw colour or length value. Spacing, colour,
  radius and type come from tokens. A screen that needs styling idea-ui
  doesn't offer goes through an element slot that owns its own
  `stylesheet!`, which is what the `stylesheets` skill already says.
- **State.** `state` entries become `signal(init)` locals. `derived`
  entries become `rx!`/`memo` and their expression is always a slot: the
  model does not grow an expression language.
- **Handlers.** Either a short list of closed **actions** (`set`,
  `toggle`, `navigate`, `toast`, and in phase 2 `call` for a `#[server]`
  function) or a slot. The action list is what lets a no-code builder
  wire simple behaviour later; anything more is a slot.
- **Slots** are the boundary with hand-written Rust. A slot has a name
  and a type the generator derives from where it is used (`Fn()` for a
  handler, `Option<String>` for `name_error`, `Element` for a `code`
  node). §4.3 shows the code they become.

### 2.2 What it deliberately leaves out

- An expression language. Every expression that isn't a literal, a
  binding or one of the closed actions is a slot. The hot-reload study
  of CrewForge history found 61% of `ui!` edits add or change a dynamic
  expression; trying to model those as data would turn the model into a
  worse Rust.
- Raw styles, `stylesheet!` bodies and `component_styles!` axes. Those
  stay code. The model picks values from axes the catalog lists.
- Async plumbing. `resource` and `mutation` appear in phase 2 as a
  binding kind (`{"resource": id}` with required loading/empty/error
  children); the fetch itself is a slot or a `#[server]` call.

### 2.3 Types come from the catalog, plus one thing the catalog lacks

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
  `value_type` (`Color` or `Length`). This is already typed and usable
  as is.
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
speller, all derived from the component's own types. The model should
use it rather than build a second one. So the catalog grows one thing:
**the catalog document records each prop's `Control` and default as
data** when extracted from a build with `previews` on. The model's
literal value shapes are `ControlValue` on purpose, so a value in a
model file is exactly what the docs page's controls already produce.

Gaps the model needs closed in the preview layer (phase 0, §8):

1. **Element-typed props.** `Control` covers `children` but not a prop
   of type `Element` or `Fn() -> Element` (`Modal.content`, a header's
   `actions`). Add a `Control::Element` that the renderer fills from a
   subtree.
2. **Overlay components.** Components that reach `Modal`, `Menu`,
   `Popover`, `Tooltip`, `HoverCard` or `ToastHost` get no live preview
   today. A model that can't contain a `Modal` can't do the
   `settings_form` screen. The preview renderer needs to mount them
   (closed, or open when a state forces them open).
3. **Shared state.** `Preview::render` creates each controlled signal
   itself. A model binds two nodes to one state, so the renderer needs a
   way to pass an existing signal in (`ControlValue::Bound(handle)`, or
   a render hook).
4. **Defaults as data.** Record the `Default` value of each prop next to
   its example, so the validator can tell "unset" from "set to the
   default" and codegen can omit default values.

Everything else (tokens, icons, server functions, recipes) is already
in the catalog as data.

### 2.4 Versioning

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
costs context in every session that loads it. This server should stay
under ten and use one tool with an enum argument where the main MCP
does.

| Tool | Input | Output |
|---|---|---|
| `vocabulary` | `kind`: `component` \| `token` \| `icon` \| `server_fn` \| `recipe`; `name?`; `filter?` | What the model can use, as model types: a component's props with kind, choices, default, binding capability and doc. Never Rust type strings. |
| `design_new` | `kind`, `name`, `from?` (a recipe name or another model file) | the new file's path and its model |
| `design_get` | `path`, `node?` | the model or one subtree, with ids |
| `design_edit` | `path`, `ops[]` | the new model revision and the check result for the changed nodes; all ops apply or none do |
| `design_check` | `path` | diagnostics: errors (won't generate), warnings (house rules) |
| `design_preview` | `path`, `widths?` (default phone 390, desktop 1280), `state?` (values to force, e.g. `confirm_delete: true`) | per width: a PNG, a text outline of what rendered, and any render error mapped to a node id |
| `design_generate` | `path`, `write` (default false), `check` (run `cargo check` on the crate) | the generated module, the slot stubs it needs, and where they go |
| `design_guide` | `kind`: `skill` \| `recipe` \| `search`; `name?` / `query?` | the existing advice content (§6.3) |

Eight tools. Two choices in it are worth explaining.

**Edits are operations, not whole-file rewrites.** `ops` is a short
list: `insert {parent, index, node}`, `remove {id}`, `move {id, parent,
index}`, `wrap {ids, node}`, `set {id, prop, value}`, `unset {id,
prop}`, `add_state`, `add_handler`, `rename`. An agent changing one
label sends one op, not the whole tree. Each op is validated as it
applies, so an error points at the op that caused it. And an op log is
what a builder needs for undo, and later for more than one editor.

**Validation runs on every edit and is layered.**

1. *Schema*: unknown component or prop, wrong value kind, a choice key
   not in the list, missing required prop, duplicate id.
2. *Bindings*: `bind` only to a two-way prop and a state of the same
   type; `read` only where the prop takes a read signal or a plain value
   (codegen passes `.get()` inside `rx!` for the latter); a `for` over a
   list state has a `key`; a handler slot's type matches the prop.
3. *Tokens*: the token exists and its `value_type` fits the prop.
4. *House rules* (warnings, from the design skills): one filled primary
   button per view; a `resource` binding designs loading, empty and
   error; an `Optional` handler prop isn't bound to an empty action
   list; a phone-width preview has no horizontal overflow; text inputs
   have labels.

Layers 1–3 are facts about the framework and make `design_generate`
refuse. Layer 4 is opinion and only warns. That keeps the catalog a
mirror: the opinions live in this server, as they already do in the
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
  `catalog` on. The host reads a model, walks its tree and builds each
  node with `Preview::render`, children and element props filled from
  the subtree, state as real signals. Model edits then cost
  milliseconds; only a change to the project's Rust rebuilds the host.

Recommend the second. The parts already exist: `idealyst docs` builds
exactly this kind of host (`catalog_wrapper::generate_for_docs`, links
the projects, previews on), and `recipes-check` already renders an
`app()` through `backend_ssr::newcore::render_path_with` at a set
viewport size. The host is a native process speaking JSON on stdin and
stdout:

```text
design-mcp ──stdin──▶ preview host (native, links project + idea-ui, previews on)
            render {model, width}   → html + outline + node map
            catalog                 → catalog JSON with Controls (§2.3)
            spell {component, prop, value} → ui! code + imports
```

So one build gives the catalog, the renderer and the code speller, from
the same types. Pixels come from the SSR HTML rasterised by the
headless Chromium that `idealyst dev --headless-client` already
drives. The text outline (what rendered, in order, with node ids) is
what an agent reads first; the PNG is for when layout matters.

The host lives under `target/idealyst/<project>/design/host`, like the
docs crate. A `rebuild` is triggered when the project's sources change
and is reported, not hidden: a preview made with a stale host says so.

Web is the only preview platform in phases 1 and 2. Native previews
would need the wgpu simulator or a device; see §9.

### 4.2 What the generator writes

One model file becomes one Rust module. The model above produces this
(abbreviated):

```rust
// @generated by design-mcp from design/settings.screen.json — edit the model, not this file.
use idea_ui::{Button, Field, Stack, StackAxis, StackGap};
use crate::page_layout::{Page, PageWidth, Section};
use runtime_core::{component, current_breakpoint, handle, rx, signal, ui, Breakpoint, Element};

use super::settings_logic as logic;

/// Profile, notifications and the danger zone.
#[component]
pub fn SettingsScreen() -> Element {
    let display_name = signal(String::new());
    let updates = signal(true);
    let confirm_delete = signal(false);
    let state = logic::State { display_name, updates, confirm_delete };

    let name_error = rx!(logic::name_error(&state));
    let ask_delete = handle(move || confirm_delete.set(true));
    let save = handle(move || logic::save_profile(&state));

    ui! {
        Page(title = "Settings", width = PageWidth::Narrow) {
            Section(title = "Profile") {
                Field(label = "Display name", value = display_name, error = name_error)
                Button(label = "Save profile", on_click = save)
            }
            Stack(
                axis = rx!(if current_breakpoint().get().is_at_least(Breakpoint::Md) {
                    StackAxis::Row
                } else {
                    StackAxis::Column
                }),
                gap = StackGap::Md,
            ) {
                logic::usage_chart(&state)
            }
        }
    }
}
```

And, once, a stub the developer owns:

```rust
// design/settings.screen.json slots. Written once by design-mcp; yours from now on.
use runtime_core::{Element, Signal};

pub struct State {
    pub display_name: Signal<String>,
    pub updates: Signal<bool>,
    pub confirm_delete: Signal<bool>,
}

pub fn name_error(s: &State) -> Option<String> { todo!("name_error") }
pub fn save_profile(s: &State) { todo!("save_profile") }
pub fn usage_chart(s: &State) -> Element { todo!("usage_chart") }
```

Rules the generator follows, and how each is checked:

- **CLAUDE.md §9.** `#[component]` with inline props (an explicit
  `#[props]` struct only when the model asks for extra derives); one
  `ui!` per component; children written inline; `if`/`match`/`for`
  inside `ui!` with `key =` on reactive loops; an unset optional handler
  is left out; signal props take the narrowest capability the binding
  allows; lowercase primitives, PascalCase components; no
  `.into_element()`.
- **Prop spelling comes from the host**, not from a table in the
  generator: `spell` calls the prop type's own `PropControl::value_code`
  and `imports`. A new component library is supported the day it
  compiles.
- **Default values are omitted.** A prop set to its default doesn't
  appear in the call.
- **Output is rustfmt'd and must pass `idealyst lint`** (the `lint`
  crate, the same engine `recipes-check` runs over recipes). The
  generator's own tests keep a set of model fixtures, compile their
  output in a check crate and SSR-render it against declared text, the
  way `recipes-check` does for recipes. A generator change that emits
  non-idiomatic code fails there.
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
- `design_eject` (an op of `design_generate`) removes the `@generated`
  header and deletes the model file. The screen is plain code from then
  on, and nothing tracks it.
- Later, a one-way import (`design_new` with `from` pointing at a `.rs`
  file) uses `macros-parse` to turn an existing `ui!` tree into a model,
  with every dynamic expression becoming a slot whose body is the
  original expression. It doesn't write the source file back; it
  produces a new model-owned screen the developer then switches to.
  That keeps B's useful part (start from what exists) without the
  two-way merge.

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
| `crates/design/rules` → `design-rules` | validation layer 4, the house rules | `design-model` |
| `crates/design/codegen` → `design-codegen` | model → Rust module + slot stub | `design-model`, `prettyplease` |
| `crates/design/host` → `design-host` | the preview host's library: model walker over `Preview`, the stdio protocol, SSR render | `runtime-vocabulary` (`previews`), `backend-ssr`, `mcp-catalog` |
| `crates/design/mcp` → `design-mcp` (binary) | the MCP server: tools, host lifecycle, files | the above, `rmcp`, `mcp-design-server` (as a content library, §6.3) |

No `idealyst-` prefixes, per the repo's naming rule. The binary is
published to the `idealyst` registry and installed with
`cargo install design-mcp`.

### 6.2 Finding a project and its catalog

- The server takes `--project <dir>` or uses its working directory, and
  walks up to the Cargo workspace whose members depend on `idea-ui` or
  `runtime-core`.
- It generates the host crate under that workspace's
  `target/idealyst/<project>/design/host`, with the project's own
  `[patch]` block carried over (the same problem `idealyst docs` already
  solves in `catalog_wrapper`), and builds it with `cargo`. It does not
  call the `idealyst` CLI.
- The catalog comes from the host (`catalog` request), so it always
  matches the components the previews run. Model files live in each
  crate's `design/` folder; generated modules go where the model says
  (default `src/design/<name>.rs`).
- The host build is a heavy build. The server follows the machine rules
  in `~/Development/CLAUDE.md`: it reports when it would start a cold
  build, and it never runs two host builds at once.

### 6.3 Relation to the existing `idealyst-design` MCP

Options: sit beside it, merge into it, or replace it.

**Recommendation: replace it, keeping its content.** The skills and
recipes are what an agent needs while designing a model; two servers
means two sets of instructions and an agent that reads advice in one and
edits in the other. `mcp-design-server` already keeps its content as a
library (`content.rs`), so `design-mcp` depends on it and serves it
through `design_guide`. The recipes become starting models too:
`design_new from: "settings_form"`, once each recipe has a model twin
(checked by generating it and comparing the SSR text with the recipe's
`//! render:` lines).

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
- **`design-model` builds for wasm32.** The builder validates in the
  browser with the same code the MCP runs.
- **A web build of the host.** `idealyst docs` already links a
  project's preview symbols into a wasm bundle (`docs-app`, the
  exported-symbol path that survives wasm dead-code removal). The same
  approach renders a model live in the builder, with real signals, so a
  toggle in the canvas toggles.
- **Node-to-element mapping.** The host tags each rendered element with
  its node id (the `NodeTag` mechanism `ui!` hot reload already uses), so
  a click on the canvas selects a node and the Robot can find it.
- **Property panels from `Control`.** `docs-app` already draws an
  editor for each `Control` kind. A builder's property panel is that,
  plus token and binding pickers.
- **Closed actions for no-code behaviour.** `set`, `toggle`,
  `navigate`, `toast`, `call` cover forms, settings, simple CRUD and
  navigation without code. Anything else stays a slot, which a
  developer fills.
- **App files with routes.** Phase 2 adds them for agents; the builder
  needs them to show more than one screen.

What can wait for the builder itself: the canvas, drag and drop, more
than one editor, hosting.

---

## 8. Phases

**Phase 0: preview-layer gaps (framework).** The four items in §2.3:
`Control`s and defaults in the catalog document, `Control::Element`,
overlay components in previews, and shared-signal render input. Each is
a framework-core change with its own tests, and each also improves
`idealyst docs`.

**Phase 1: one screen, end to end.** Smallest slice that proves the
idea:

- `design-model` with nodes, literal/token/icon/choice values,
  `read`/`bind`, `state`, `derived` slots, `set`/`toggle` actions and
  handler slots, `if`/`for`, `code` nodes. No routes, no resources.
- `design-host` rendering at phone and desktop over SSR, text outline
  and PNG.
- `design-codegen` writing the module and the slot stub.
- `design-mcp` with `vocabulary`, `design_new`, `design_get`,
  `design_edit`, `design_check`, `design_preview`, `design_generate`.

The proof is the `settings_form` recipe rebuilt as a model:

1. The model validates against idea-ui's catalog.
2. Its preview shows the recipe's `//! render:` text at both widths.
3. The generated module and the filled-in slots compile, pass
   `idealyst lint`, and SSR-render the same text.
4. An MCP Arena scenario (the `arena-bench` setup) run with and without
   `design-mcp` shows fewer compile cycles and fewer §9 lint findings.
   If it doesn't, we learn that before building more.

**Phase 2: apps and data.** App files with swap and stack navigators and
the shells from the `app_shell_*` recipes; `resource` bindings with
required states; `call` actions for `#[server]` functions; recipes as
starting models; `design_guide`; `idealyst mcp design` moved over.

**Phase 3: builder.** `design-model` in wasm, the web host, the canvas
and property panel, and the one-way import from existing `ui!` code.

---

## 9. Open questions for Nicho

1. **Do generated modules get committed?** Recommend yes: the app then
   builds without `design-mcp` installed, CI needs nothing new, and
   review shows the real code. The `@generated` header and a
   `design_check` in CI catch hand edits.
2. **Replace `idealyst mcp design` or keep both?** Recommend replace,
   with one release where the old command points to the new binary
   (§6.3).
3. **Turn on `previews` for the host build.** `previews` is
   docs-only today, and `PropControl` must never compile into dev or
   release builds. The host is a third kind of build, like `idealyst
   docs`, so this keeps that rule. Recommend yes; confirm it fits what
   you meant by the rule.
4. **No raw style values in the model.** Recommend none in phase 1:
   tokens only, and anything else through a `code` node with its own
   stylesheet. Saying no now is easy to relax later; the reverse is not.
5. **How far the closed action set goes.** Recommend `set`, `toggle`,
   `navigate`, `toast` in phase 1 and `call` in phase 2, then stop. A
   builder that needs more is asking for an expression language, which
   should be its own decision.
6. **Web-only previews until the builder.** Recommend yes. Native
   previews (wgpu simulator build or a device) are the same open
   question the Course's fiddle left open; the model doesn't depend on
   the answer.
7. **Which components a model may use.** Recommend any catalog
   component that has a `Preview` (idea-ui, idea-ui-layout, the
   project's own), with house rules applied only to idea-ui ones. A
   project's custom component without previews shows in the model as
   opaque and can only appear through a `code` node.
8. **Model file format.** Recommend JSON: agents write it reliably, the
   builder reads it natively, and it diffs well enough with stable ids
   and one node per line from the formatter.
