# Live designs

`design-live` draws design definitions (the components and screens
`design-mcp` writes, [spec 3868](specs/3868-design-primitives.md)) live
inside your app, on any backend, with no generated Rust. An agent or a
visual editor changes a definition, and the screen updates in place.
`design_live::v3` is the interpreter.

## Drawing

A `Revision` holds every definition by path, the one to draw, the
resolved theme, the app's routes, and `natives`: the Rust components the
definitions place, with their prop names, which a caller that read the
project's source passes so one this host doesn't link draws as the native
node box.

```rust
use design_live::v3::{DefinitionView, Host, Revision};

let revision = signal(Revision { definitions, root: "app::Badge".into(), theme: Some(theme), routes, natives });
let props = signal(BTreeMap::new());                 // the root's props, by name
ui! { DefinitionView(revision = revision.read_only(), manifest = manifest, props = props.read_only(), host = Host::default()) }
```

- **Primitives** build through the same glue builders `ui!` emits, one
  builder per primitive the framework manifest allows.
- **Declarative components** build their body in a new scope. A prop
  bound to an expression gets one memo; a literal or default gets no
  signal. Slots and `children` build in the caller's scope.
- **Native components** (`"native": true`) build through their compiled
  preview, and [their events and bound props work](#native-components-in-a-design).
  A host that doesn't link one draws the [native node
  box](#the-native-node-box) in its place.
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
Nodes are matched by id, so one added or removed beside a hand-written
component leaves that component and its state alone. A Rust definition's
ids count the nodes from the top of its body, so a node added above the
component does rebuild it.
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
`design_host::site::export_site_v3` publishes them as static
HTML. Each page carries its text and the theme's mode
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

## Native components in a design

A hand-written component placed with `"native": true` keeps working inside the
definition around it.

**Events carry their values.** When the component calls a callback prop or
emits an `Event<T>`, the actions on that prop get the values: `{"arg": 0}`
reads the first, and `{"emit": "on_change"}` with no `args` passes them all on.

| The component's prop | The actions get |
|---|---|
| `Event<String>`, `Rc<dyn Fn(f32)>` and other types with a control | one value |
| `Event<(f32, f32)>`, `Rc<dyn Fn(String, bool)>` | one value per element |
| `Event<()>`, `Rc<dyn Fn()>` | nothing |
| a `component_styles!` or `stylesheet!` choice | its key |

A value whose type has no `PropControl` passes
nothing, and the drawing notes it when an action reads it. A callback that
borrows its argument (`Rc<dyn Fn(&str)>`) has no control at all, so a design
can't bind it.

**Bound props are followed.** A value bound to an expression is written into
state the component is bound to when the prop can follow one: a
`Reactive<T>` (the default for a plain `#[component]` prop), a
`LiveValue<T>`, or a `Signal<T>` / `ReadSignal<T>`. The component is not
rebuilt, so its own signals keep their values. A component that writes its
own signal prop keeps what it wrote until the design's value changes.

The component is built again, and starts over, when:

- a bound `#[prop(static)]` value changes, since the component reads it once;
- an `Option<Reactive<T>>` or `Option<Signal<T>>` prop goes from set to unset
  or back. A `Reactive<Option<T>>` follows that too.

## The native node box

A **native node** is a placement with `"native": true`. The **native node
catalog** is the set of components a binary can build from data, which
`design_live::v3::native_nodes()` lists by the path a placement uses
(`idea_ui::Button`, `app::SalesChart`). It holds what the binary links.
Generic components aren't in it, and neither is a crate nothing names.

A native node the catalog lacks draws a dashed box holding its path over
"This node is native and not in the native node catalog." The rest of the
design draws as usual. The box is 70 high, or takes the node's own `width`
and `height` props (a number or a length token), and both lines are its
accessible name. The drawing also notes why, which `design_preview
--project-host` prints.

`Host` changes the box:

- `native_box` replaces the sentence. It gets a `NativeBox { path, why }`,
  where `why` is `BoxReason::NotInCatalog` or `BoxReason::Failed(message)`.
  Set it to use your own words or to translate them.
- `boxed` maps a path to an error message and draws the box for it although
  it is linked: "This node is native and stopped with an error: {message}".

`on_native` is told a native node's path just before its component is built
and again before it is mounted, and what is around it (`None` for nothing)
after each. A reactive text or an effect first runs as it is mounted. If the
drawing panics, the last path it was told is the component that did it. A host
that can't unwind, as on the web, puts that path in `boxed` and draws again.
It isn't told of later work, such as a press handler's.

```rust
let host = Host {
    native_box: Some(Rc::new(|boxed: &NativeBox| match &boxed.why {
        BoxReason::NotInCatalog => "Not available in this build.".into(),
        BoxReason::Failed(message) => format!("Stopped: {message}"),
    })),
    ..Host::default()
};
```

## What it compiles

Building a native component from values needs each component's preview builder.
`design-live` turns on `runtime-core`'s `design-live` feature, which is
the builder half of `previews`: each props struct's `PreviewProps`, the
component's preview fn and its registration, and `#[prop_control]`
impls. The catalog, the docs and the controls JSON stay out. `previews`
(what `idealyst docs` and design-host use) implies it. Cargo unifies
features, so in an app that links `design-live` every component in the
graph gets its builder.

## On web

A wasm bundle drops `inventory` registrations, so on web each component's
builder is an exported function, and `idealyst build --web` / `dev --web`
writes a table naming them that `idealyst::entry!` installs from `main`.
This is the same table remote plugins use. A plain `cargo build` of the web
app has no table, and every native node draws the box. A host that
boots without `entry!` (a test) installs one with
`runtime_vocabulary::previews::install_table`.

A crate nothing in the app names is not linked, so its components can't
be drawn, on web or natively. An app links its kit by using it.

## Where it is used

design-mcp's `design_preview` and live preview draw with this interpreter,
in the stock renderer (`design-preview`), in a project's own renderer (the
same app with the project linked, which the live preview builds) and in its
preview host (design-host), so a preview and a live design can't disagree. Static
pages publish through `export_site_v3`.
