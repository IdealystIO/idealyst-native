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
- **Handlers** run the model's closed actions: `set`, `toggle` and
  `toast` (idea-ui's `push_toast`, neutral tone). A handler that is a slot
  is app code, which a design doesn't have, so it does nothing. A `code`
  node draws its slot's name.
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

## Where it is used

design-host's SSR previews use the same walker
(`design_live::walk::Walker::still`), so a preview and a live design
can't disagree.
