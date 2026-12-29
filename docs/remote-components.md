# Remote components

A remote component is part of your app's UI that ships separately from the
app binary. You write it in ordinary Rust with `ui!`, like any component, and
mark it `#[component(remote)]`. It is compiled to WebAssembly as a **bundle**.
Your app downloads the bundle at runtime and runs it on the device, and the
component renders natively, styled by your app's theme, next to your app's own
components.

Use it to:

- **Change screens without an app-store release.** Ship a new bundle, and the
  installed app shows the new screens on its next load.
- **Drive UI from the server.** Send different bundles to different users or
  builds.

The rest of the app (navigation shell, native SDKs, settings, anything not
marked `remote`) stays in the binary as usual.

This guide shows how to use the feature. How it works inside is in
[remote-components-internals.md](remote-components-internals.md).

## Where it runs

- **iOS, Android, macOS, Linux, Windows:** remote components load from bundles.
- **Web:** a `#[component(remote)]` compiles into the web build like any other
  component, since the web app is itself downloaded. Bundles the app didn't
  build (plugins, through [points](#plugin-points)) load at runtime on web
  too: see [Plugins in a web app](#plugins-in-a-web-app).

Bundles run in [wasmi](https://github.com/wasmi-labs/wasmi), an interpreter, so
they work where native code can't be downloaded and generated code can't run
(iOS). Interpreted code is slower than native: UI work stays well within a
frame, and heavy computation should be handed to the app (see
[Calling native code](#calling-native-code)).

## Quick start

### 1. Put the remote components in a library crate

A bundle is a library crate. It can be a crate of its own (`shop-screens`), or
your app's own library. It needs runtime-vocabulary's `remote` feature:

```toml
# shop-screens/Cargo.toml
[dependencies]
runtime-core = { version = "1", registry = "idealyst" }
runtime-vocabulary = { version = "1", registry = "idealyst", features = ["remote"] }
idea-ui = { version = "3", registry = "idealyst" }   # if you use it
```

```rust
// shop-screens/src/lib.rs
use runtime_core::{component, ui, Element, ReadSignal, Signal};

#[component(remote)]
pub fn Offer(title: String, cart: Signal<u32>, compact: ReadSignal<bool>) -> Element {
    ui! {
        view() {
            text() { title }
            if !compact.get() {
                text() { "Free shipping this week" }
            }
            button(label = "Add", on_click = move || cart.update(|n| n + 1))
        }
    }
}
```

### 2. Host it in the app

The app depends on the same crate (so it can render `Offer`) and on the loader,
`remote-host`:

```toml
# app/Cargo.toml
[dependencies]
shop-screens = { path = "../shop-screens" }
runtime-vocabulary = { version = "1", registry = "idealyst", features = ["remote"] }
remote-host = { version = "1", registry = "idealyst" }
```

Install the bundle **before** any remote component mounts, then use the
component like any other:

```rust
fn app() -> Element {
    // Bytes you downloaded, cached, or shipped with the app.
    let bundle: Vec<u8> = load_bundle_bytes();
    let remote = remote_host::remote::install(&bundle).expect("bundle loads");
    keep_for_reloads(remote);

    let cart = signal(0u32);
    let compact = signal(false);
    ui! { Offer(title = "Trail Mug".to_string(), cart = cart, compact = compact.read_only()) }
}
```

In the app's native build, `Offer`'s body isn't compiled in: the function sends
its props to the installed bundle and mounts what the bundle builds. Mounting a
remote component before a loader is installed panics, naming the component.

### 3. Build the bundle

Declare it in the app's `Cargo.toml`, then build:

```toml
[package.metadata.idealyst.remote]
bundles = [{ name = "shop", package = "shop-screens" }]
```

```sh
rustup target add wasm32-unknown-unknown    # once
idealyst build --remote
# → target/idealyst/remote/shop.wasm and shop.json
```

Serve `shop.wasm` however you like. To update the screens, build again and have
the app install the new file.

## Writing remote components

A remote component is an ordinary component in a bundle crate: `ui!`, signals,
effects, `memo`, stylesheets, async tasks, idea-ui, your own helper functions.
What's different is only at the edges, where it meets the app.

### Props

Props are taken exactly as declared:

| Prop type | What the component gets |
|---|---|
| A value: numbers, `bool`, `String`, `&'static str`, `Vec`/`Option` of them, style types (`Color`, `Length`, `StyleRules`, …), `IconData`, `ImageSource` | A copy, fixed at mount |
| Your own type with `#[derive(Remote)]` | A copy, field by field |
| `ReadSignal<T>` | The app's signal, read live: when the app changes it, the component updates |
| `Signal<T>` | The app's signal, read live, and the component can write it |
| `Ref<StackHandle>`, `Ref<NavHandle>`, `NavHandle`, `Option<StackHandle>`, … | The app's navigator, to navigate (see [Navigation](#navigation)) |

A plain value doesn't change after mount. For a live value, declare
`ReadSignal<T>`. To report something back to the app, take a `Signal<T>` and
write it: callbacks, events and children aren't props a remote component can take.

### Your own types: `#[derive(Remote)]`

A type crosses between the app and a bundle when it derives `Remote`:

```rust
#[derive(Clone, Debug, PartialEq, Remote)]
pub struct Product { pub id: u32, pub name: String, pub price_cents: u64 }
```

Put it in a crate both sides compile (the bundle crate, or a shared crate). It
works as a remote component's prop, as a signal's value, as context, and as a
host function's argument or result. The derive expands to nothing in an app
with no remote components, so a library can derive it on every value type.

### Using the app's components

**Every component that isn't marked `remote` lives in the app.** When a remote
component renders `Card()` or `Button(…)`, the bundle doesn't contain them: it
asks the app for its own copy, by name, and the app renders it natively. So:

- idea-ui works in remote code unchanged, and renders with the app's idea-ui.
- Your app's own components are available to remote code the same way.
- Only the props the call site sets are sent. The app fills in its own
  defaults for the rest.
- If the app doesn't have a component the bundle asks for (an older app with a
  newer bundle), that component shows an error in its place, and the rest of
  the screen renders.
- The same happens when the app's component has a `#[prop(required)]` prop the
  bundle didn't send (a newer app with an older bundle): the error names the
  prop and says to rebuild the bundle. A required `Event` is no exception. A
  bundle that passes on an event of its own that nobody bound did send it, so
  the component renders and the event does nothing.
- An `Event<T>` prop takes the bundle's handler, which runs when the app emits.
  An event the call site leaves out is unset in the app.
- A prop the call site sets must have a type that crosses: values (including
  `&'static str` test ids, re-created app-side as interned strings, and
  `ImageSource` — a URL stays live, an asset's bytes cross with it),
  callbacks, events, `Reactive`, signals, children, refs and `#[derive(Remote)]`
  types. A predicate (`Field(trailing_when)`, a `Fn() -> bool`) crosses as a
  live getter, so the app re-reads it as the signals it reads change; a
  paste handler (`Field(on_paste)`, `Textarea(on_paste)`) runs in the bundle
  with the pasted files, and its `skip_text` reaches the field. A prop that
  can't cross (a slot style override, a shared model like idea-ui's table
  columns and the virtualized `Table` built on them) shows an error in that
  component's place: build a remote table from `TableRow` / `TableCell`
  children instead. Every
  app component's props are checked up front by
  `remote::host::uncrossable_app_props()`; a component library asserts on it
  in a test (idea-ui's is in `crates/streaming/spike/tests/idea_ui.rs`) so a
  new prop type that can't cross fails CI rather than the first bundle that
  sets it.

A consequence: a helper that should exist only in the bundle can't be a
`#[component]` (it would be an import of the app's copy). Write it as a plain
function.

### Styling and themes

Stylesheets in remote code name the theme's **tokens** (`t.color.background()`),
and the app resolves them against its installed theme. So remote screens follow
the app's theme, including light/dark switches, exactly as native screens do,
with nothing to wire up.

To change the app's theme from remote code, call idea-ui's
`set_idea_color_scheme(..)`, which is a host function and switches the app's
own theme.

### Context

Remote code reads the app's context with `inject`, for types that derive
`Remote` (and `Clone`):

```rust
#[derive(Clone, Remote)]
pub struct FeedPrefs { pub compact: ReadSignal<bool> }

// In the app:    provide(FeedPrefs { compact: compact.read_only() });
// In the bundle: let prefs: Option<FeedPrefs> = inject::<FeedPrefs>();
```

Signals inside it stay live. Context types that don't derive `Remote` are
invisible to bundles.

### Navigation

A remote component can be a screen in the app's navigator, and navigate it with
the same handles and typed routes as native code:

```rust
#[component(remote)]
pub fn Home(nav: Ref<StackHandle>) -> Element {
    ui! { button(label = "Open", on_click = move || if let Some(h) = nav.get() { h.push(&DETAIL, ItemId(7)) }) }
}
```

Define the routes once, in a crate both sides compile. A remote component can
also define a whole navigator (its screens, typed params, layout and header):
the navigation machinery is the app's, and the screens are the bundle's.

### Refs

Refs work as natively: `text_input(bind = input)`, `on_handle`, layout
subscriptions, anchoring a popover to a node. Calls on a handle go to the app's
real node.

## Calling native code

Code in a bundle can't call platform APIs. When remote code needs the device
(the camera, the file system, the network), a native SDK, or fast computation,
the app provides a **host function**:

```rust
// In a crate both sides compile.
#[host_fn]
pub fn device_name() -> String { … }

#[host_fn]
pub async fn fetch_reviews(product: u32) -> Vec<Review> { … }
```

In the app it is the function as written. In the bundle it becomes a call to
the app. Remote code calls it like any function:

```rust
let name = device_name();
spawn_then(fetch_reviews(id), move |reviews| state.set(reviews));
```

The app lists what bundles may call when it installs the loader:

```rust
use remote_host::remote::{install_with_options, Options};

install_with_options(&bundle, Options {
    host_fns: vec![device_name::export(), fetch_reviews::export()],
    ..Options::default()
})?;
```

A bundle that calls a function the app didn't list, or calls one whose
signature has changed since the app was built, is refused when it loads, with
an error naming the function. Libraries can ship host functions too: idea-ui's
functions that change app state (`push_toast`, `set_idea_color_scheme`, …) are
host functions, and `idea_ui::host_fns()` lists them.

Arguments and results can be any type that crosses: values, `Vec`, `Option`,
tuples, `Result`, and `#[derive(Remote)]` types. A list of numbers crosses as
one block of memory, so passing large numeric data is cheap.

### Generic host functions

A host function can be generic, and a bundle can call it with **its own
types**, ones the app never compiled:

```rust
#[host_fn]
pub fn sort_order<K: Key>(keys: Vec<K>) -> Vec<u32> {          // any key
    let mut order: Vec<u32> = (0..keys.len() as u32).collect();
    order.sort_by(|a, b| keys[*a as usize].cmp(&keys[*b as usize]));
    order
}

#[host_fn]
pub fn group_by<K: Key, V>(rows: Vec<(K, V)>) -> Vec<(K, Vec<V>)> { … }

#[host_fn]
pub fn stats<N: Numeric>(values: Vec<N>) -> Stats { … }
```

```rust
// In the bundle, with a type only the bundle has:
#[derive(Clone, Key)]
struct Seniority { team: String, hired: u16 }

let order = sort_order(staff.iter().map(|s| Seniority { team: s.team.clone(), hired: s.hired }).collect());
```

What a type parameter can be depends on its bound:

| Bound | The function may | Works for |
|---|---|---|
| `K: Key` | compare, hash, clone | any `Key` type, including ones only the bundle has |
| `V` with no bound (or `Opaque`) | move it around (and clone, with `+ Clone`) | any `#[derive(Remote)]` type |
| `N: Numeric` | arithmetic, `total_cmp`, `to_f64` | the number types, `u8` to `f64` |
| any other trait (`S: Area`) | whatever the trait offers | the types the app lists |

- **`#[derive(Key)]`** makes a struct or enum a `Key`. It also gives it `Eq`,
  `Ord` and `Hash`, from its fields in order (an enum's variant first), so don't
  derive those separately. `f32`/`f64` fields compare with `total_cmp`. Numbers,
  `String`, `bool`, `char`, `Vec`, `Option`, tuples, arrays and
  `std::cmp::Reverse` (for descending order) are already keys.
- **Another trait** needs the type's own code, so it only works for types the
  app knows. List them in place of `export()`:
  `runtime_vocabulary::host_fn_instances!(shapes::total_area: Circle, Rect)`.
  A bundle calling it with an unlisted type is stopped, with an error naming
  it.
- A generic parameter can appear as itself, or inside `Vec`, `Option`, tuples
  and arrays. A map crosses as `Vec<(K, V)>`.
- **Closures aren't allowed** (`F: Fn(&T) -> bool`): calling back into the
  bundle for every element would be slower than doing the work in the bundle.
  Pass the data the closure would compute instead (a key, a range, a list of
  fields).

**When it's worth it:** the bundle still encodes every value it sends, in
interpreted code. Sorting 200k numbers through the app takes 7.5 ms, against
176 ms in the bundle. Sorting 200k items by a two-field key takes 67 ms against
196 ms. Linear work (dedup, counting, one pass of group-by) gains about 2×.

## Loading, updating and errors

```rust
use remote_host::remote::{install, install_with, install_with_options, Options};

let remote = install(&bytes)?;           // no host functions
remote.reload(&newer_bytes)?;            // every mounted remote component remounts from it
```

- **Reload** swaps the bundle while the app runs. Every mounted remote
  component remounts from the new bundle. App state (the signals you passed as
  props, context) carries over; state the components kept for themselves starts
  over. If the new bundle doesn't load, the current one keeps running.
- **Several bundles:** `install_empty(options)` starts with none, and
  `remote.set("shop", &bytes)` adds or replaces one by name. Each remote
  component mounts from the bundle that exports it. Replacing one bundle
  remounts only its own components; the others keep their state.
  `remote.on_missing(|component| …)` hears about a component no bundle
  provides yet, which shows an empty place until one is set.
- **Downloading:** the [`ota`](ota.md) crate and `idealyst ota publish`
  deliver bundles over the air, from static files on a CDN. Or use your own
  HTTP client and call `install`, `set` or `reload` with the bytes.
  (`remote_host::fetch` is a plain `http://` GET for local development, not for
  production.)
- **A bundle that fails to load** returns an `Err` saying why: not valid wasm,
  an unlisted or changed host function, a bundle built against a different
  framework codec ("rebuild the bundle"), a refused signature, or a release
  bundle that needs something this app doesn't have (below).
- **A panic in a bundle never takes the app down.** The bundle is stopped, and
  each of its components shows the panic message in its place. The rest of the
  app keeps running, and reloading a fixed bundle brings the components back.
  The same happens to a bundle that sends the app something invalid.
  `remote.on_stopped(|bundle, reason| …)` hears about each one, with a
  `StopReason`.
- A bundle the app built itself has no time limit: one that loops forever
  blocks the UI thread. A bundle from someone else runs sandboxed, with limits
  (next section).

## Bundles from someone else: sandboxes

A plugin is a bundle the app didn't build: someone else's code, installed while
the app runs. Load it with `set_sandboxed` and a `Sandbox`, which says what it
may reach and how much it may run:

```rust
use remote_host::remote::{install_empty, ComponentSet, Limits, Options, PublicKey, Sandbox, Trust};

let plugins = install_empty(Options::default());

let sandbox = Sandbox::new()
    // The host functions it may call. Nothing else, not even idea-ui's.
    .host_fns(my_plugin_api::host_fns())
    // The app components it may build: idea-ui and the layout kit.
    .components(ComponentSet::crates(["idea_ui", "idea_ui_layout"]))
    // No `inject` reaches the app's context (the default).
    .contexts(ComponentSet::none())
    // Its author's key, pinned when the user installed it.
    .trust(Trust::default().key(PublicKey::from_hex(&key)?).require_signature())
    .limits(Limits::default());

plugins.set_sandboxed("acme.pulls", &wasm, sandbox)?;
plugins.on_stopped(|bundle, reason| eprintln!("{bundle} was stopped: {reason}"));
```

`Sandbox::new()` reaches nothing. Each kind of reach opens on its own:

| Reach | Default | How to open it |
|---|---|---|
| Host functions | none | `.host_fns(vec![…])`. A bundle calling another is refused at load, naming it. |
| App components | none | `.components(ComponentSet::crates([..]))` or `ComponentSet::paths([..])`. Another one shows an error in that tree's place; a release bundle naming one is refused at load. |
| Context (`inject`) | none | `.contexts(ComponentSet::paths(["my_app::Theme"]))`, by type path. Another finds nothing. |
| Links | none open | `.open_url(\|url\| …)` is asked with each URL when a link is activated. In-app route links never navigate. |
| Images | `asset:` and `data:` only | `.image_hosts(["avatars.example.com"])`. Any other source loads as a failed image: nothing is fetched and `on_error` fires. |
| Overlays, popovers, modals | none show | `.overlays(true)`. |
| Signing | any bundle | `.trust(..)`, per bundle. |

The link, image and overlay rules hold for everything inside the plugin's
tree, including the app components it is allowed to build: a plugin allowed
idea-ui still can't open idea-ui's `Modal` without `.overlays(true)`. A denial
degrades instead of stopping the plugin, so an older plugin asking for
something the app stopped offering keeps running.

**A sandboxed bundle never serves the app's own `#[component(remote)]`s.**
A plugin that exports the name of one of them doesn't take it over: only
bundles loaded with `install`, `set` or `reload` serve them.

### Limits

Every limit can be set on `Limits` (`Limits::default().fuel(..).signals(..)`):

| Limit | Default | Over it |
|---|---|---|
| `fuel`: work in one call into the bundle | 120 million wasmi fuel (about 200 ms on an Apple M3 Max) | stopped: `OutOfFuel` |
| `memory_bytes`: its linear memory | 64 MB | stopped: `Memory` |
| `recursion_depth`: nested wasm calls | 1 000 (what the app's own bundles get) | stopped: `Stack` |
| `signals`: signals, memos, effects and context provisions it holds in the app | 50 000 | stopped: `Quota("signals")` |
| `callbacks`: handlers, getters and builders the app holds for it | 50 000 | stopped: `Quota("callbacks")` |
| `tree_nodes`: nodes in one tree it builds | 20 000 | that tree shows an error |
| `reply_bytes`: one reply or buffer it hands the app | 16 MB | stopped: `Fault` |
| `async_calls`: async host calls in flight | 32 | stopped: `Quota("async calls")` |

- **Fuel is per call into the bundle**: a mount, an effect, a handler, a
  getter, an async result. A call the bundle makes back into itself through the
  app shares the outer call's fuel, so a plugin can't save fuel up. Fuel counts
  work, not time, so a limit behaves the same on every machine.
- **A stopped plugin stays stopped**, as a panicked bundle does: its internal
  state is half-updated. Its components show why in their place, its async host
  calls are cancelled (the app's futures are dropped), and `on_stopped` is told
  once. Loading it again starts it over.
- **The app's own bundles pay nothing.** Plugins run on an interpreter that
  meters fuel; bundles loaded with `install` or `set` keep one that doesn't.
- **What a sandbox doesn't bound** is work the app does for the plugin in its
  own code: a heavy app component it builds, a host function it calls. Offer
  only what you want a stranger's code to run.
- **Signing proves who wrote a plugin, not that it is safe.** The sandbox is
  what keeps it in.

## Plugin points

A plugin's components are reached through **points**. The app declares a
point, a component signature without a body, in a crate it shares with its
plugins. Any bundle implements it, as many times as it likes, under names of
its own. The app lists what a loaded bundle implements and mounts one by name.
It never names the plugin at build time.

The point, in the shared crate:

```rust
// my-plugin-api/src/lib.rs
use runtime_core::{plugin_point, ReadSignal, Remote, Signal};

#[derive(Clone, Debug, PartialEq, Remote)]
pub struct SessionHead { pub id: String, pub title: String }

/// A tab in the preview pane.
#[plugin_point]
pub fn PreviewTab(session: SessionHead, title: ReadSignal<String>, state: Signal<String>);
```

`#[plugin_point]` makes the unit type `PreviewTab` and its props,
`PreviewTabProps`, with one public field per parameter. Parameters cross as a
remote component's do: values (copied at mount), `#[derive(Remote)]` types,
`ReadSignal<T>` and `Signal<T>` (handles into the app's graph), navigator
handles. No callbacks or children.

An implementation, in the plugin's bundle crate:

```rust
use my_plugin_api::{PreviewTab, SessionHead};
use runtime_core::{implements, ui, Element, ReadSignal, Signal};

#[implements(PreviewTab, name = "pr")]
fn PullRequestTab(session: SessionHead, title: ReadSignal<String>, state: Signal<String>) -> Element {
    let id = session.id;
    ui! { Card() { text { "Pull request {id}: {title}" } } }
}

#[implements(PreviewTab, name = "checks")]
fn ChecksTab(session: SessionHead, title: ReadSignal<String>, state: Signal<String>) -> Element { … }
```

- The function takes the point's parameters with the point's names, in the
  point's order. Anything else fails to compile, in the plugin.
- `name` defaults to the function's name. Names are the bundle's own: two
  bundles can each implement `PreviewTab` as `"pr"`. One bundle implementing a
  point twice under one name is refused at load.
- The body is an ordinary component body: `ui!`, signals, the app's
  components its sandbox allows.

The app offers points per bundle, lists them, and mounts them:

```rust
use remote_host::remote::Sandbox;
use my_plugin_api::{PreviewTab, PreviewTabProps};

plugins.set_sandboxed("acme.pulls", &wasm, sandbox.points([PreviewTab::def()]))?;

for imp in plugins.implementations("acme.pulls") {
    // imp.point: "my_plugin_api::PreviewTab", imp.name: "pr", imp.params
}

let tab: Element = plugins
    .mount::<PreviewTab>("acme.pulls", "pr", PreviewTabProps { session, title, state })
    .fallback(|why| ui! { text() { f"Plugin unavailable: {why}" } });
```

- **Only offered points count.** `Sandbox::points` (or `Options::points` for
  bundles loaded with `set`) lists what a bundle may implement.
  `implementations` lists only those, and `mount` mounts only those. A release
  bundle implementing any other point is refused at load.
- **The element follows the bundle.** Replaced, it remounts from the new one
  with the same props, and the app's signals keep their values. Not installed
  yet, it mounts once it is set. Stopped or removed, it shows the fallback.
- **The fallback gets why** (`Unavailable`): no such bundle, the point isn't
  offered to it, no implementation by that name, the bundle was built against
  another version of the point (other parameters), or it was stopped. Without
  `.fallback(..)`, the `PointMount` is a `ui!` child as it is, showing the
  standard error line.
- **Mount it where a tree is built.** The props' signals are handed to the
  bundle for as long as that scope lives.
- **A trusted bundle may implement points too,** beside the app's own remote
  components. A sandboxed bundle is reached only through points.

## Plugins in a web app

A web app loads and mounts plugins with the same calls as a native one. The
loader and its interpreter (wasmi) are compiled into the app's wasm, so a
bundle runs the same way, under the same sandbox and limits, in a browser as
on a phone. One signed `.wasm` serves both.

```rust
let bytes = my_http_client.get(&plugin.ui_url).await?;   // the app's own client
plugins.set_sandboxed(&plugin.id, &bytes, sandbox)?;      // same checks as native
let tab = plugins.mount::<PreviewTab>(&plugin.id, "pr", props);
```

- **Fetch the bytes yourself.** `remote_host::fetch` (a plain `http://` GET
  for development servers) is native-only.
- **Build with `idealyst build --web` or `idealyst dev --web`.** A bundle
  builds the app's components by name, and on web the app finds them through
  a table the build writes into the app: it reads the component, keyed-value
  and context registrations the linked module exports, and relinks when they
  changed (usually only on the first build, or after you add or remove a
  component). `idealyst::entry!` installs the table from `main`. A plain
  `cargo build` of the web app has no table, and each app component a
  plugin asks for shows why in its place.
- **Booting without `entry!`** (a test, an embedder), install the table
  yourself with `runtime_vocabulary::remote::table::install`.
- **Name the components your plugins may build**, and the rest of a
  component library drops out of the app's wasm:

  ```toml
  [package.metadata.idealyst.app.web]
  plugin_components = ["idea_ui::components::card", "idea_ui::components::button::Button"]
  ```

  Entries are what `ComponentSet::crates` and `ComponentSet::paths` take (a
  crate, a module or a component), so copy the list your `Sandbox` uses.
  Without the list the table names every component the app links, and all
  of them ship. A plugin asking for a component outside the list gets what
  it gets for one the app doesn't have: its tree shows why in its place,
  and it keeps running. Native builds keep every component either way. The
  build links the app through its own linker shim to do this, so it refuses
  a `CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_LINKER` of your own, and an app with
  the list builds in a target directory of its own (the first build after
  adding it is a cold one). In the test app below, listing the three
  components its plugin uses took the main wasm from 5.84 MB to 3.26 MB.
- **It costs** wasmi's code in the app's wasm and interpretation in the
  browser: see "What it costs" in
  [remote-components-internals.md](remote-components-internals.md).

## Building bundles for release

Declare each bundle in the app's `Cargo.toml`. A bundle is a library crate in
the app's workspace, and the app's own library can be one:

```toml
[package.metadata.idealyst.remote]
bundles = [
  { name = "shop", package = "shop-screens" },
  { name = "home", package = "my-app" },
]
```

```sh
idealyst build --remote                         # every bundle
idealyst build --remote --bundle shop           # just one
idealyst build --remote --remote-out dist/remote
```

For each bundle, the build:

- compiles the crate's library for `wasm32-unknown-unknown`, as a bundle;
- checks it only imports what the loader provides. If a crate the bundle
  depends on uses web bindings (wasm-bindgen) or C code, the build fails and
  names the imports;
- stamps it with its name, crate, version, and the framework codec version it
  was built with;
- records what it requires of an app (below);
- signs it, if you pass a key (below);
- writes `<name>.wasm` and `<name>.json`. The JSON holds the size, SHA-256,
  signing key and requirements, for your server or cache.

**Dependencies only the app needs** (the loader, native SDKs, anything that
can't compile to wasm) go in a section the bundle build skips. This matters
when the app's own library is a bundle:

```toml
[target.'cfg(not(idealyst_stream_guest))'.dependencies]
remote-host = { version = "1", registry = "idealyst" }
```

In code, `#[cfg(not(idealyst_stream_guest))]` marks what only the app compiles
(add `unexpected_cfgs = { level = "warn", check-cfg = ['cfg(idealyst_stream_guest)'] }`
under `[lints.rust]` to keep rustc quiet about the name).

### Which apps a bundle runs on

A release bundle carries a list of what it needs from the app, and an app
checks the list before running any of the bundle. The list holds:

- each app component the bundle builds, and each prop it sets, with the prop's
  type;
- each host function it calls, with its argument and return types;
- the parameters of each remote component it provides;
- each plugin point it implements, by name, with the point's parameters;
- the framework codec it was built with.

So a bundle runs on every app that has at least those, with the same types. An
app that adds a component or a prop still runs older bundles. A bundle that
starts using something newer is refused by older apps, with every problem
named:

```text
bundle needs what this app doesn't have:
  `idea_ui::components::button::Button` has no prop `glow` in the app;
  host function `shop::checkout`: the bundle calls `fn(Cart{items:list<str>,coupon:str})->u64`,
  the app has `fn(Cart{items:list<str>})->u64`
```

- **Only what the bundle actually uses counts.** The list comes from the
  bundle's reachable code: a component used only in a function nothing calls
  isn't on it, and a prop counts only if some call site sets it.
- **Types are compared by structure.** A `#[derive(Remote)]` struct that gained
  a field is a different type, even under the same name. Values cross in field
  order, so it would otherwise be misread.
- **An `Event` is not the same type as a callback.** Turning a callback prop of
  an app component into an `Event` changes its shape (`fn(bool)` to
  `event<bool>`), so the app refuses older bundles that set it.
- **A newly required prop isn't on the list**, since an older bundle never sets
  it. That bundle loads, and the component shows the error
  [above](#using-the-apps-components) when it is built.
- **`remote_host::remote::provides(&host_fns)`** gives the app's side
  (`provides_with(&host_fns, &points)` with the plugin points it offers), and
  `remote_bundle::check(&requires, codec, &provides)` compares them. That's how
  a server or an update client can pick a bundle an app can run before
  downloading it. `provides.id()` names an app's side by a hash, so an app
  can send the id instead of the whole list ([docs/ota.md](ota.md#answers-per-app-build)).
  `idealyst remote inspect` prints a bundle's list.
- **Not covered:** a value that crosses by key (a tone or variant name) is
  only checked when it crosses. A key this app doesn't have, as an app
  component's prop, shows an error in the remote component's place, naming
  the key. In a host function's argument, a signal or a callback it becomes
  the type's default instead (the default tone, say), and the app logs a
  warning naming it: there's no place to show an error, and failing the call
  would stop the whole bundle. Types the framework
  defines (`Color`, `StyleRules`) are covered by the codec version, not by
  structure. A context type the bundle reads is compared as a warning only,
  since the list can't tell which ones it reads.

Development bundles (`idealyst dev`, a build script's embedded copy) carry no
list. They're checked as they run: a missing component or prop shows an error
in that component's place.

## Signing bundles

Signatures are optional. An app that downloads its bundles should require them,
so it only runs bundles you built.

**Once, create a key:**

```sh
idealyst remote keygen --out release.key
# private key  release.key (keep it secret)
# key id       acc15dd056392849
# public key   c5dcf42a15f9549735d43964d671e041632796d35e19398c6163f06fe5a3d99f
```

Keep `release.key` out of version control. Anyone with it can sign bundles your
app will run.

**Sign when you build:**

```sh
idealyst build --remote --sign-key release.key
# or, in CI, with the key's contents in an environment variable:
IDEALYST_REMOTE_SIGNING_KEY=… idealyst build --remote
```

**Require the signature in the app:**

```rust
use remote_host::remote::{install_with_options, Options, PublicKey, Trust};

const RELEASE_KEY: &str = "c5dcf42a15f9549735d43964d671e041632796d35e19398c6163f06fe5a3d99f";

let remote = install_with_options(&bundle, Options {
    host_fns: vec![/* … */],
    trust: Trust::default()
        .key(PublicKey::from_hex(RELEASE_KEY)?)
        .require_signature(),
})?;
```

The check runs before any of the bundle runs, at install and at every reload. A
refused reload keeps the current bundle.

| App's policy | Unsigned | Signed by an unknown key | Signed by a trusted key | Changed after signing |
|---|---|---|---|---|
| `.key(..).require_signature()` | refused | refused | loads | refused |
| `.key(..)` only | loads | loads | loads | refused |
| default | loads | loads | loads | loads |

- **Rotating keys:** trust both the old and the new key (`.key(old).key(new)`),
  sign new bundles with the new one, and drop the old key from a later app
  version.
- **Other tools:**
  - `idealyst remote sign bundle.wasm --key release.key` signs a bundle built
    elsewhere, or re-signs it.
  - `idealyst remote verify bundle.wasm --public-key <hex>` checks one.
  - `idealyst remote inspect bundle.wasm` prints what a bundle says it is.

The signature is stored inside the `.wasm` file, so a signed bundle is still one
file to serve and cache.

## Developing

- **Run remote components in-process.** Turn on runtime-vocabulary's
  `remote-inline` feature in the app, and remote components compile into the app
  and run natively, with no bundle. It's useful for debugging, and for measuring
  a component against itself.
- **Try a new bundle without rebuilding the app.** Build with
  `idealyst build --remote` and have a development-only button or hot key call
  `remote.reload(..)` with the new file.

## Limits

- **`graphics` can't be used in remote code.** It hands your code a GPU
  surface, which interpreted code can't drive. Draw in an app component and use
  that from the remote component.
- **No callbacks, events or children as remote component props.** Pass signals, and
  have the component write a `Signal<T>` the app watches.
- **One bundle can't use another bundle's remote component.** Both run in
  the same app, side by side, but a remote component's tree can only hold app
  components and its own bundle's.
- **Large native results** (a photo, a video frame) cross as bytes. Keep them in
  the app and pass small values or ids to the bundle.
- **Your own bundles have no time or memory limit.** A bundle from someone
  else runs sandboxed ([above](#bundles-from-someone-else-sandboxes)).
- **A web app's own remote components don't load from bundles.** On web,
  `#[component(remote)]` compiles its body in; only plugins load at runtime.
- **Measured on a Mac only so far.** iPhone and Android numbers are still to
  come.
