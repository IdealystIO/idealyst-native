# Live design models

`design-live` draws a design model (the screens `design-mcp` edits, see
[proposals/design-mcp.md](proposals/design-mcp.md)) live inside your app,
with the components your app links, on any backend. An agent or a visual
editor changes the model, and the screen updates in place.

```rust
use design_live::{DesignView, Palette};
use design_model::{Model, Vocabulary};
use runtime_core::{signal, ui, ComponentSet};

let palette = Palette::new(
    ComponentSet::crates(["idea_ui", "idea_ui_layout"]),
    Vocabulary::parse(include_str!("vocabulary.json"))?,
);
let model = signal(Model::load(&first_revision)?);   // set it as revisions arrive
ui! { DesignView(model = model.read_only(), palette = palette) }
```

## The palette

`Palette::new(components, vocabulary)` is what a model may use:

- `vocabulary` describes your component crates in model terms: each
  component's public path, props and controls. An app can't work it out
  itself (it needs the crates' sources), so you write it at build time:

  ```sh
  idealyst design vocabulary --project path/to/app --out vocabulary.json
  ```

  This builds the app's preview host, as design-mcp does (the first run
  takes a cargo build), and writes every component the app links. It is
  the same JSON design-mcp's `vocabulary` tool serves, so a service that
  checks models for the app can read the same file.
- `components` limits it, with the same entries a plugin sandbox's
  `ComponentSet` takes (`ComponentSet::crates([..])` or `paths([..])`).

A model that names a component outside the palette doesn't draw. The view
shows why instead.

## What runs

- **State** is real signals. A `bind` on a controlled component (a
  `Switch`'s `value`, a `Field`'s) writes its state through the
  component's `on_change`, as generated code does.
- **Handlers** run `set`, `toggle` and `toast`. `navigate` uses an
  injected route callback or reports a missing navigator. A handler
  slot reports its name. A `call` can play a canned success or failure
  and refresh sample rows. It never contacts the server. Mount a
  `ToastHost` to see notices. A `code` node draws its slot's name.
- **`state`** holds state at given values (a dialog held open), set again
  with each revision.

## Revisions

Set the `model` signal to a new revision. Only the nodes whose own
component, props or regions changed are rebuilt. A parent's children are
rebuilt when which children it has changes. State keeps its value while
the model still declares it with the same type, so a switch the user
flipped stays flipped across an edit elsewhere.

A revision is checked against the palette before anything builds
(`design_model::check`), and limited to `MAX_NODES` (2000) nodes and
`MAX_DEPTH` (64) levels. A revision that fails shows its errors in place,
and the last good one is not kept. On web a panic inside a component ends
the app, so nothing unchecked is built.

## Finding nodes

Each component node's first element has its model node id as its
`test_id`, through `runtime_vocabulary::robot::with_test_id`. The Robot
finds `test_id = "del"`, and an editor can map an element back to its node.
Each distinct id is kept once for the life of the thread.

## What it compiles

Building a component from values needs each component's preview builder.
`design-live` turns on `runtime-core`'s `design-live` feature, which is
the builder half of `previews`: each props struct's `PreviewProps`, the
component's preview fn and its registration, and `#[prop_control]`
impls. The catalog, the docs and the controls JSON stay out. `previews`
(what `idealyst docs` and design-host use) implies it. Cargo unifies
features, so in an app that links `design-live` every component in the
graph gets its builder.

Measured on the settings fixture (`idealyst build --web --release`), main
wasm:

| | Raw | Brotli |
|---|---|---|
| The screen as generated code | 1.80 MB | 0.44 MB |
| Drawn live (`design-live`) | 4.92 MB | 0.97 MB |
| Drawn live with all of `previews` | 6.26 MB | 1.32 MB |

Drawing live costs every linked component's builder (133 here) and the
model's data and checks; the slim feature keeps the catalog and docs out.

## On web

A wasm bundle drops `inventory` registrations, so on web each component's
builder is an exported function, and `idealyst build --web` / `dev --web`
writes a table naming them that `idealyst::entry!` installs from `main`.
This is the same table remote plugins use. A plain `cargo build` of the web
app has no table, and every node shows that its component has no preview
in the build. A host that boots without `entry!` (a test) installs one with
`runtime_vocabulary::previews::install_table`.

A crate nothing in the app names is not linked, so its components can't
be drawn, on web or natively. An app links its kit by using it.

## Format 3

`design_live::v3` draws format-3 definitions (declarative components and
screens, [spec 3868](specs/3868-design-primitives.md)) with no generated
Rust. A `Revision` holds every definition by path, the one to draw, the
resolved theme and the app's routes.

```rust
use design_live::v3::{DefinitionView, Host, Revision};

let revision = signal(Revision { definitions, root: "app::Badge".into(), theme: Some(theme), routes });
let props = signal(BTreeMap::new());                 // the root's props, by name
ui! { DefinitionView(revision = revision.read_only(), manifest = manifest, props = props.read_only(), host = Host::default()) }
```

- **Primitives** build through the same glue builders `ui!` emits, one
  builder per primitive the framework manifest allows.
- **Declarative components** build their body in a new scope. A prop
  bound to an expression gets one memo; a literal or default gets no
  signal. Slots and `children` build in the caller's scope.
- **Native components** (`"native": true`) build through their compiled
  preview. A host that doesn't link one draws a placeholder with its path.
- **Expressions** compile once per revision. A template rewrites its
  text, an `if` swaps through `when`, a `match` through `switch`, and a
  `for` diffs its rows by key.
- **Actions** run in order, each with the event's payload. `emit` calls
  the caller's handler, or `Host::on_emit` at the root. `navigate` and
  route links call an injected `Rc<dyn Fn(&str)>`; with none, a click is
  noted. `open_url` opens the address. A registered action runs from
  `Host::actions`. One the host doesn't link and a called Rust function
  (`call`) only note their name, once; `Host::on_call` hears each run of
  them with its arguments.
- **Root events.** A required event prop of the drawn definition is always
  bound. An optional one is bound while `Host::events` says `true`, so
  `is_set` of it reads true and its `emit` reaches `on_emit`. `false`
  leaves it unset and nobody hears it. An event the map doesn't name is
  unset, and its `emit` still reaches `on_emit`. A change rebuilds the
  root.
- **Sheets** build per revision with the theme's starting mode as token
  fallbacks. An axis bound to an expression re-resolves only when its arm
  changes.

A root prop change updates in place. A new revision rebuilds only the
drawn definition's nodes whose own content changed, plus the instances
of any definition that changed directly or through a component it uses.
A revision that fails `design_model::v3::check` shows its problems
(`test_id = "design-live-problems"`) and builds nothing. In a live
drawing each instance's first element has its node id as its `test_id`,
and the elements inside it have the instance's id as a prefix
(`b_tag/remove`).

`Interpreter::still` builds once, for previews and static pages.
design-host's `render` op draws a format-3 design this way for
`design_preview --project-host` (`design_host::v3::render`). It takes the
same upload and the same `route`, `mode`, `theme` and `props` controls as
the stock renderer, and draws with the project's own components linked.
It runs the app's theme install first and then installs the design's
theme over it. A still render runs no handlers, so it reports no events.
`v3::Pages` holds a format-3 app's pages, and
`design_host::site::export_site_v3` publishes them through the same
export loop as format 2. Each page carries its text and the theme's mode
palettes, so it follows the OS mode with no script.

A `flat_list` draws empty with a note: the format gives it no row
template. Use a `for` node for lists.

Mounting costs about 1.7× the same screens written as Rust. The
measurement mounted the showcase fixture's home screen 50 times on the
test host, in a release build with no instrumentation:

| | 50 screens |
|---|---|
| Rust (the glue builders `ui!` emits, same sheets) | 6.5 ms |
| Interpreted, compiling the revision on the first | 10.8 ms (1.67×) |
| Interpreted, revision already compiled | 9.9 ms (1.52×) |

A fresh revision's first screen, compile included, takes 1.2 ms. Rerun
with `cargo test -p design-live --release --test mount_bench -- --ignored --nocapture`.

## Where it is used

design-host's SSR previews use the same walker
(`design_live::walk::Walker::still`), so a preview and a live design
can't disagree. Format-3 pages publish through `export_site_v3`.
