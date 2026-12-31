# The backend layer

A backend is the platform-specific renderer. It implements one small
structural trait plus the capability traits for the primitives it
supports, and the framework knows nothing else about it. This is the
seam that makes the same application code run on the DOM, on
`android.view.View`s, on UIKit, on AppKit, on a wgpu pipeline, or on
anything else you can drive from Rust.

This doc covers the contract a backend implements, the guarantees it can
rely on, and the lifecycle rules that keep things from blowing up at
teardown.

Implementation:

- `runtime_vocabulary::backend` — **the single import a backend needs**
  (`crates/runtime/vocabulary/src/backend.rs`); everything below is
  re-exported from it.
- `runtime_scene::Host` — the structural seam
  (`crates/runtime/scene/src/host.rs`).
- `runtime_vocabulary::caps::*` — 30 per-primitive capability traits
  (`crates/runtime/vocabulary/src/caps/`), with
  `crates/runtime/vocabulary/COVERAGE.md` as the trait-by-trait map.
- `runtime_scene::Registry` + `realize` — the mount path
  (`crates/runtime/scene/src/{registry,realize}.rs`).
- The backend's own `newcore` module — boot entry + flush driver (e.g.
  `crates/backend/web/src/newcore.rs`).

---

## The seam, in three parts

### 1. `Host` — the structural operations

```rust
pub trait Host: 'static {
    type Node: Clone + 'static;

    fn insert(&mut self, parent: &mut Self::Node, child: Self::Node);
    fn insert_many(&mut self, parent: &mut Self::Node, children: Vec<Self::Node>) { /* per-child default */ }
    fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, index: usize);
    fn remove_child(&mut self, parent: &Self::Node, child: &Self::Node);
    fn clear_children(&mut self, node: &Self::Node);
    fn release_subtree(&mut self, node: &Self::Node) { /* no-op default */ }
    fn create_anchor(&mut self) -> Self::Node;
    fn supports_splice(&self) -> bool;
}
```

That is the *entire* structural interface. The scene's drivers — reactive
holes, keyed lists, fragments — emit nothing else. Four are worth
calling out:

- **`create_anchor`** returns a layout-transparent container the anchored
  drivers swap subtrees under. The scene holds it as a stable handle, but
  the author never wrote it, so it must not take part in layout or
  hit-testing: its children lay out and hit-test as if they were the
  parent's own. Web is `display: contents`; a Taffy-driven host registers
  `runtime_layout::LayoutTree::new_contents_node` (the node never enters
  the flat Taffy tree — its children link into the real ancestor, and its
  own `frame_of` is that ancestor's box at the origin, so the children's
  frames apply unchanged under the anchor's native view) and makes the
  native view hit-transparent for itself (iOS/macOS override `hitTest:`
  to try the subviews and never answer with the anchor; Android needs
  nothing — a non-clickable `ViewGroup` falls through; Windows, whose
  views are painted, skips the anchor as a target in its hit walk). A
  plain view is
  NOT a correct anchor: it is a flex item, and a default flex item hugs a
  `flex_grow` child to nothing, stacks a row parent's children vertically
  and swallows its `gap` — the shapes `runtime_layout`'s contents-node
  tests pin.
- **`release_subtree`** is called when a subtree is disposed (a swapped-out
  branch, a removed keyed row, a popped screen). Hosts that keep no per-node
  state outside the node itself (SSR) leave the no-op default; a host with a
  side registry keyed by node (iOS's `view_to_layout`: a retained `UIView`
  plus a Taffy node per view) must drop those entries here, or disposed
  screens live forever in every later layout pass. Web drops the listener
  closures that hold a handle to their own element, which otherwise pin the
  detached subtree. The dev-server recorder forwards it as
  `Command::ReleaseSubtree`, so the dev client forgets the subtree's nodes
  and releases it in its own backend.
- **`supports_splice`** answers "can this host splice children directly
  into a real parent (`remove_child` + `insert_at`)?" `true` → style-less
  reactive regions go anchorless; `false` → every reactive region nests
  under a `create_anchor` node. SSR, web hydration, and splice-incapable
  native hosts return `false`.
- **`insert_at`** on a splicing host inserts a new child and also MOVES
  one already in `parent`: the keyed reconciler reorders rows that way,
  toward the start and toward the end. It must behave like DOM
  `insertBefore`, with the reference resolved before the move: the child
  lands before the sibling at `index` as counted with the child still in
  place, an `index` at or past the end appends, and a child placed before
  itself stays put. UIKit's `insertSubview:atIndex:` counts the index
  after taking the view out, so iOS places the view before the reference
  sibling (`insertSubview:belowSubview:`, or `addSubview:` to append);
  Android translates the index (`splice_policy::placement`), and
  `runtime_layout::LayoutTree::add_child_at_index` follows the same rule
  for the Taffy tree.

`Self::Node: Clone` is the only constraint on the node type, and `Clone`
is required because structural regions retain node handles across effect
fires — a spliced region must `remove_child` the exact nodes it inserted.
Backends use a cheap-to-clone wrapper (`web_glue::dom::Node` is already a
refcounted handle; `GlobalRef` wraps a JVM ref-counted handle).

### 2. Capability traits — one per primitive family

Everything else a platform does — creating primitives, setting props,
styling, wiring events, minting imperative handles — lives in the
`runtime_vocabulary::caps` traits. Each is a subtrait of `Host`, so they
share the `Node` type and the structural ops:

| Trait group | Traits |
|---|---|
| Environment / lifecycle | `AppEnvOps`, `LifecycleOps` |
| Containers + input | `ViewOps`, `InputOps`, `PressableOps`, `ScrollOps`, `SafeAreaOps` |
| Text | `TextOps`, `ButtonOps` |
| Media | `ImageOps`, `IconOps`, `LinkOps` |
| Widgets | `TextInputOps`, `ToggleOps`, `SliderOps`, `ActivityIndicatorOps` |
| Structure-bearing prims | `VirtualizerOps`, `GridOps`, `GraphicsOps`, `PortalOps`, `PresenceOps`, `NavigatorOps` |
| Styling + assets | `StyleOps`, `AssetOps`, `DocumentOps` |
| Cross-cutting | `A11yOps`, `AnimationOps`, `IntrospectionOps`, `BatchOps`, `WireBindingOps`, `ExternalOps` |

`caps::AllCaps` is the umbrella: a blanket impl makes any type
implementing all 31 traits `AllCaps` automatically, and
`register_builtins::<H: AllCaps>()` bounds on it
(`crates/runtime/vocabulary/src/caps/mod.rs`). The per-primitive
`register_view` / `register_text` / … (re-exported from
`runtime_vocabulary::backend`) bound on only their primitive's
capabilities, so a backend can register the primitives it has before it
implements the rest (`tests/partial_backend.rs`).

**A backend can ship incrementally**, because every capability method
except a handful of required ones has a default, and the default target is
declared as a supertrait so the delegation is visible in the type system
([`COVERAGE.md`](../crates/runtime/vocabulary/COVERAGE.md) lists every
method and marks the required ones):

- **Placeholder defaults** — `create_image`, `create_icon`,
  `create_text_input`, `create_text_area`, `create_toggle`,
  `create_slider`, `create_activity_indicator`, `create_virtualizer`,
  `create_virtual_grid`, `create_graphics`, `create_portal` all default to
  `ExternalOps::missing_primitive_placeholder`, which is why those traits
  declare `: ExternalOps`.
- **Container degradation** — `create_pressable`, `create_link`,
  `create_element` default to a plain container, hence `: ViewOps`.
  `create_presence_placeholder` is the exception: it defaults to
  `Host::create_anchor`, because a presence must be layout-transparent
  (see Presence / Portal below).
  `create_pressable_on_down` has no fallback at all: its default panics,
  because quietly firing on release would make one tree behave
  differently on that backend. Implement it natively — fire `on_press`
  at the primary pointer-down and swallow the rest of that press.
- **Lowering defaults** — `create_styled_text` / `update_styled_text`
  concatenate runs into plain text; `update_button_label` lowers to
  `update_text` (hence `ButtonOps: TextOps`);
  `apply_styled_variants` → `apply_styled_states` → `apply_style`;
  `apply_scroll_view_safe_area_inset` → `apply_safe_area_padding`;
  `execute_batch_with_attach` → `execute_batch` + `Host::insert_many`.
- **Opt-in fast paths** report `false` / `None` by default:
  `create_text_with_id`, `supports_js_text_bindings`,
  `supports_js_class_bindings`, `supports_preminted_styles`,
  `supports_batched_repeat`, `supports_native_introspection`,
  `supports_screenshot`, `handles_states_natively`.

So a backend that implements `Host`, `create_view`, `create_text`,
`update_text`, `create_button`, `apply_style`, and `finish` runs a
non-trivial app; every other primitive degrades to a placeholder or a
container rather than failing to compile.

### 3. `Registry` — the mount path

The scene never interprets a primitive. It carries type-erased payloads
and dispatches each one to a handler registered by `TypeId`
(`crates/runtime/scene/src/registry.rs`):

```rust
registry.register::<MyPayload, _>(|cx, payload: &Rc<MyPayload>, children| -> H::Node {
    // create → bind props → realize children → attach handlers
});
```

Three consequences:

- **First-party and third-party primitives use the same contract.** A
  "third-party primitive" is just a payload type whose handler ships
  outside the framework. See [`external-export.md`](external-export.md).
- **TypeId keying is collision-free by construction** — two crates' own
  `MapViewProps` types have distinct TypeIds, where a string-keyed
  registry would conflict.
- **An unregistered payload panics at realize**, naming the SDK crate and
  the hook to add it to: `"runtime-scene: no handler registered for item
  payload codeblock::CodeBlockPrim (…) — it comes from the `codeblock` SDK:
  call `codeblock::register(registry)` from your app's
  `register_scene_extensions` …"` (`crates/runtime/scene/src/realize.rs::mount_item`,
  advice from `element::registration_advice`). The crate is the payload
  type's first path segment, or the call an SDK recorded with
  `runtime_scene::name_registration::<T>` when its handlers live in another
  crate (canvas records `canvas_native::register(registry)`). A payload
  from the framework's own `runtime_*` crates is a builtin, and its advice
  points at the booted builtin set (`primitives`) instead. A missed
  registration fails loud rather than rendering a placeholder box, and
  `idealyst lint`'s `unregistered-sdk` rule catches it before it runs.

**`H::Node` on the web is `web_glue::dom::Node`**, the framework-owned
JS boundary's handle — not `web_sys::Node` (see
[`proposals/own-web-bindings.md`](proposals/own-web-bindings.md)). A web
handler builds its DOM with `web_glue::dom` and returns the element as a
`web_glue::dom::Node`; its ops downcast the `&dyn Any` they receive to
`web_glue::dom::Node` and cast from there (`dyn_ref::<Element>()`, an
SDK-local `js_class!`). Downcasting that `&dyn Any` to `web_sys::Node`
compiles and silently yields `None`; there is no `web_sys` bridge.

backend-web itself depends on neither web-sys nor wasm-bindgen, so how a
web app is packaged depends only on the app: a module with no wasm-bindgen
in it builds in **own mode** (the web-glue pass writes `pkg/<lib>.js`; the
wasm-bindgen CLI is not needed), and one that links wasm-bindgen — wgpu
through `canvas-vello` or the GPU host, or the app's own web-sys — builds in
**hybrid mode**, where the CLI runs at the version in the app's
`Cargo.lock` (`build_web::own_glue`).

The framework's own handlers install through one call —
`runtime_vocabulary::handlers::register_builtins(&mut registry)`: the
leaf primitives (`view`, `text`, `button`, `pressable`, `image`, `icon`,
`toggle`, `slider`, `activity_indicator`, `link`, `scroll_view`,
`text_input`, `text_area`) plus `virtualizer`, `graphics`, `portal`
(which also serves `overlay` / `anchored_overlay`), `presence`, the
navigators, `repeat`, and `lazy`
(`crates/runtime/vocabulary/src/handlers/mod.rs`).

---

## The mount walk

`runtime_scene::realize(backend, registry, element)` is the entry point.
It walks the `Element` tree once, delegates every `Item` to its handler,
and spawns one driver effect per structural hole. It must run with the
owning `World` ambient, and the walk itself runs **untracked** — a mount
is a snapshot; reactive regions subscribe through their own driver
effects.

A handler receives a `MountCx` and drives the sequence itself
(`crates/runtime/vocabulary/src/handlers/view.rs::mount_view` is the
reference shape):

```rust
let backend = cx.backend().clone();                    // Rc<RefCell<H>>
let mut node = backend.borrow_mut().create_view(&prim.a11y);
if prim.is_container { backend.borrow_mut().mark_container(&node); }
cx.realize_children_into(&mut node, children);          // recurse
if let Some(style) = prim.style { attach_style(&backend, &node, style); }
if let Some(h) = prim.on_touch { backend.borrow_mut().install_touch_handler(&node, h); }
// …ref-fill…
node
```

`MountCx` exposes exactly what a handler needs: `backend()`,
`registry()`, `realize_children_into(parent, children)` (children land in
this handler's frame and become the item's live children),
`realized_children()`, `realize_detached(element)` (a navigator screen or
a keyed row root), and `realize_in_place(element)`.

Two structural properties hold for every realization:

### Everything created during a realize is owned by that subtree

Every realization — initial mount, driver rebuild, keyed row — runs
inside one `collect_owned` scope, and the element **producer** (a branch
builder, a row `render`) runs inside it too
(`crates/runtime/scene/src/realize.rs::build_realized`). Dropping the
resulting `Realized` IS unmount: cleanups fire, effects retire, slots
free. There is no separate dispose call, and no way for a driver rebuild
to leak an effect into the world root.

### Updates flow through binding effects, not re-render

A reactive prop becomes a binding effect that calls the matching
capability method:

```rust
// The shape of `bind_value` / `bind_dyn` (crate-internal helpers in
// crates/runtime/vocabulary/src/handlers/mod.rs):
match value {
    Value::Const(v) => apply(&v),                    // no effect at all
    Value::Dyn(f)   => { let _ = effect(move || apply(&f())); }
}
```

The effect runs once for the initial value, then re-runs when the
signals it read commit a change. Each re-run is one capability call.
**The native widget exists once and is mutated in place** — no diff, no
virtual DOM, no re-render pass. A *constant* prop creates no effect at
all (`runtime_world`'s `Value::Const` arm;
`tests.rs::const_values_bind_once_with_no_effect`).

---

## Booting a backend

Each backend ships a `newcore` module whose entry has the shape
*(register, build)*: `register` runs after `register_builtins` and lets
the app add its own primitive handlers; `build` is the root component
call. Variants without `register` exist for the common case. The full
per-platform table lives in
[`migrating-to-runtime-v2.md` § Booting](migrating-to-runtime-v2.md#booting);
web is the reference:

```rust
fn main() {
    backend_web::newcore::start(|| app());
}
```

Under the hood `start_in` creates the backend and `Registry`, calls
`register_builtins` + the app seam, creates a `World`, realizes inside
`world.enter(…)`, hands the root node to `finish`, installs the flush
driver and the viewport source, and retains all of it in a thread-local
for the page's lifetime (`crates/backend/web/src/newcore.rs`). The
retained struct's field order is its drop order: the `Realized` unmounts
before the `World` that owns its slots dies.

### `runtime_vocabulary::backend` — the one import a backend needs

Everything above is reachable from a single module. `runtime_vocabulary::backend`
gathers the three layers a backend spans — `Host` / `Registry` / `realize`
from `runtime-scene`, the `caps` traits and the `BuiltinSet` lever from
`runtime-vocabulary`, and the boot-time installers from
`runtime_shared::backend` — plus a `runtime_shared` re-export for the value
types in the capability signatures (`StyleRules`, `AccessibilityProps`,
`Action`, `IconData`, …). A backend crate needs no other framework
dependency, in-tree or out.

A backend must **not** depend on `runtime-core`. That root is the *author*
surface, and its `glue` re-export deliberately shadows several substrate
names with authoring wrappers.

`crates/runtime/vocabulary/tests/third_party_backend.rs` is a complete
worked backend written under exactly the constraints an out-of-tree crate
has, and it scans its own source to prove it never reaches past the public
surface.

### Environment services: `install_env_services`

These author-facing free functions read thread-local slots rather than
taking a backend reference, so author code can call them from any
component body, effect, or event handler:

| Author call | Backend capability |
|---|---|
| `platform()` | `AppEnvOps::platform` |
| `color_scheme()` | `AppEnvOps::color_scheme` |
| `open_url(url)` | `AppEnvOps::url_opener` |
| `open_url_in_place(url)` | `AppEnvOps::url_in_place_opener`, else `url_opener` (only a backend whose app lives in a tab it can replace declares one: web, and the GPU engine when its browser host installs `backend_web::open_url_in_place` through `Host::set_url_in_place_opener`) |
| `set_fullscreen(on)` | `AppEnvOps::fullscreen_setter` |
| `announce(msg, priority)` | `A11yOps::announce_for_accessibility` |

It also wires the app-level input hosts (keyboard, pointer, system Back),
which tell the backend when the app starts or stops listening. For system
Back (`on_back`): implement `AppEnvOps::set_system_back_wanted` to start or
stop intercepting the platform's Back, and while it is on, call
`runtime_shared::system_back::dispatch()` (inside the mounted world, then
schedule the flush) for each Back no native navigator took; perform the
platform default when it returns `false`. A platform without a system Back
leaves the default no-op. On the GPU engine the shell supplies the platform
half: it installs its switch with `Host::set_system_back_hook` and hands
each Back to `render_wgpu::newcore::dispatch_system_back`
(`host-android-gpu` uses the Android backend's `SystemBack`).

Filling those slots is the boot entry's job — there is no central
`mount()` to hang it on, because the backend's boot entry *is* the mount
path. One call does all of them:

```rust
runtime_vocabulary::backend::install_env_services(&backend);
```

`color_scheme()` is the one of these that changes while the app runs. A
backend that can observe the platform's appearance follows it live:
from the platform callback, call
`runtime_shared::backend::report_color_scheme(scheme)` and then schedule
the flush, the same as an `app_state` report. `system_color_scheme()`,
`Tokens::follow_system` and idea-theme's `ColorScheme::Auto` all follow
from there. Every in-house backend does (web: `prefers-color-scheme`
`change`; macOS: KVO on `NSApp.effectiveAppearance`; iOS: a host view's
`traitCollectionDidChange:`; Android: `onConfigurationChanged`'s `uiMode`;
Windows: `WM_SETTINGCHANGE` re-reading `AppsUseLightTheme`; Linux: the
desktop portal's `SettingChanged`).

**It must precede the root build**, since a component body may read
`platform()` or `color_scheme()` while constructing — theme selection at
the app root is the common case. A backend that leaves a capability at
its trait default gets the documented no-op for that one service and
working behavior for the rest.

The announcer is the only one that captures the backend, because
`announce_for_accessibility` takes `&mut self`. It is captured **weakly**:
the thread-local is never cleared on teardown, so a strong `Rc` would pin
the backend and its whole view tree for the life of the thread.
`install_env_services` handles that; a hand-rolled `install_announcer`
call must do the same.

Forgetting the call is silent — the app renders correctly and those
APIs just do nothing. `boot_seam_surface.rs` scans every backend boot file
for it, and `backend_env_seam.rs` pins the behavior.

### The flush driver is part of the backend's job

The kernel stages writes; nothing is observable until someone calls
`World::flush`. Every backend installs a **flush driver** made of three
pieces:

1. **Author-callback wrapping** in the capability impls: call the author
   callback, then `schedule_flush()`. Covers press/click, input/change,
   toggle, slider, scroll, hover, wheel, touch, key, focus/blur,
   file-drop, image load/error, link activation, portal dismiss,
   graphics lifecycle, virtualizer row mount/release, and the app-level
   key handler.
2. **A post-dispatch hook** for author code that runs from non-event
   surfaces — `after_ms` timers, `after_animation_frame` one-shots,
   `raf_loop` iterations, executor future polls, and `on_layout`
   deliveries from `ViewOps::subscribe_layout`. The scheduler, async
   executor and layout-subscriber registry fire `dispatch_hook` after
   each; the boot entry installs `schedule_flush` into it. A backend
   that implements `subscribe_layout` owes the same fire after it runs
   the callbacks (web: the `ResizeObserver` closure; Apple:
   `backend_apple_core::layout_subs`; Android: `layout_subs`).
3. **A flush request for SDKs** whose native callbacks the backend never
   sees: a menu item, a toolbar button. The boot entry installs
   `schedule_flush` with `runtime_shared::backend::install_flush_request`,
   and the SDK calls `runtime_shared::host::request_flush()` after the
   author code. This is how one SDK serves every host, the GPU host
   included, without naming a backend.

Web schedules one deduped microtask; the native backends mirror the
design (`crates/backend/{macos,ios/mobile,android/mobile,terminal,cpu,linux,windows}/src/newcore.rs`
each expose `schedule_flush` + a `dispatch_hook`). Hosts that own the
cadence also expose `flush_sync()` for synchronous settle; Roku spells
the same contract `settle()`. Full model:
[`automatic-batching.md`](automatic-batching.md).

**If a backend forgets the driver, author writes never commit** — the UI
appears frozen with no error. That is the single most important thing to
get right in a new backend after `Host`.

---

## The contract: what the framework guarantees a backend

1. **`create_*` is called once per primitive, in construction order.**
   Children are constructed before their parent's `insert` call. A
   freshly returned node has no parent.
2. **`insert(parent, child)` happens after both nodes exist.**
3. **`update_*` is only called for nodes the backend created via the
   matching `create_*`, while those nodes are alive.** The
   subtree-ownership rule above is what prevents "update a node we tore
   down."
4. **`apply_style(node, rules)` may be called many times.** Each call is
   a fresh authoritative application — overwrite, don't accumulate.
5. **`clear_children(node)` leaves the node itself in place.**
6. **`release_*` hooks fire while the node is still alive.** The backend
   can call into platform code through it; the framework drops its handle
   afterwards.
7. **`on_node_unstyled(node)` fires when a styled node goes away**, so
   per-node bookkeeping (class slots, animator state) can be dropped.
8. **`finish(root)` is called once, at the end of the initial mount.**
   `root` is an anchor (`create_anchor`) when the app is rooted in several
   nodes or in a reactive region. A backend whose anchors are
   `runtime_layout` contents nodes calls `LayoutTree::blockify_root` on it,
   which gives an unattached one the window's box and leaves any other root
   alone; without it nothing lays the app out.
9. **Calls are single-threaded and never re-entrant by the framework's
   own choice** — the mount path holds `Rc<RefCell<H>>` and borrows it
   per call.
10. **Every author callback handed to a backend is scope-guarded.** Once
    the scope that produced it is torn down, calling it does nothing.

### Why #10 exists, and what it does *not* excuse

Author callbacks (`on_press`, `on_activate`, `on_change`, `on_scroll`, the
`attach_states` setter, the `install_*_handler` inputs) capture signals owned
by the mounting scope. Backends store them on native objects whose lifetime
the toolkit owns, and toolkits invoke them after that scope is gone as a
matter of course:

- GTK emits `focus-leave` *while* a focused widget is being unparented — i.e.
  during the very teardown that frees the scope.
- A callback deferred to a run-loop source (GLib idle, `dispatch_async`,
  `Handler.post`) fires after a route change dropped the screen.
- A gesture recognizer or observer outlives the view it was attached to.

Unguarded, the closure writes a freed signal slot and the kernel raises
`idealyst[stale-signal-handle]`. That panic is correct, but it is raised on a
stack the framework does not own — a GObject signal trampoline, an objc
callback — which is `extern "C"` and **cannot unwind**. The process aborts
instead of reporting a panic.

This is fixed at the seam (`runtime_vocabulary::callback_guard`) rather than
per backend, because a backend cannot fix it properly: it has no way to ask
whether the producing scope is still alive. So backends need no lifetime
discipline for framework-supplied callbacks at all.

Two things it does **not** cover:

- **Callbacks a backend or SDK wires itself.** A scene `Registry` extension
  that connects its own GTK signal or UIKit target is handing over a closure
  the framework never saw. Guard those with `runtime_core::ScopeAlive`, which
  is the same mechanism.
- **Releasing native observers.** A guarded callback still costs a call, and
  the native object still holds memory. Detaching on `on_node_unstyled` (or
  the matching `release_*`) is still the right thing — it is now an
  optimization rather than the difference between working and aborting.

## The contract: what a backend must hold up

1. **Make `Self::Node` cheap to clone.** Bump a refcount; don't deep-copy
   widget state.
2. **Invoke author callbacks on the framework's thread.** Reactivity
   isn't `Send`; platform events arriving on other threads must be posted
   back first.
3. **Install the flush driver** (above), including wrapping any callback
   the backend hands to the platform itself.
4. **For controlled widgets, no-op when set to the current value.**
   `update_text_input_value(node, "abc")` on an input already showing
   "abc" must not re-fire `on_change`, or the round trip
   (signal → update → native event → `on_change` → signal) becomes a
   cycle.
5. **Honor the `release_*` lifecycle** for primitives that register
   native listeners capturing framework state — virtualizer, graphics,
   navigator, portal.
6. **Don't synchronously re-enter a capability method** from inside one.
   See below.

---

## `Rc<RefCell<H>>` and re-entrancy

Handlers and binding effects reach the backend through
`Rc<RefCell<H>>` and call `borrow_mut()` per operation. Re-entry panics
with "RefCell already borrowed."

That is intentional: it surfaces "I called back into the framework
synchronously from inside a backend method" as a hard error instead of
silent corruption. Backend methods are expected to be linear — do the
platform work, return.

Two shapes that need care:

- **Backend → platform → synchronous platform callback → Rust →
  backend.** The common case for release hooks. Fix by deferring with
  `runtime_core::scheduling::schedule_microtask`.
- **A capability method that would mount a subtree.** The framework
  splits those instead: `create_navigator` builds the container only, and
  `navigator_attach_initial(node, screen, scope_id)` mounts the initial
  screen from outside the borrow window.

### The two-phase teardown pattern

When the platform's release call synchronously re-enters Rust — the web
virtualizer's `release()` unmounts every visible cell, each unmount drops
a per-row scope, which fires `on_node_unstyled` back into the backend —
split it:

```rust
fn release_virtualizer(b: &mut WebBackend, node: &Node) {
    let instance = b.virtualizer_instances.remove(&id_of(node)).unwrap();

    // 1. Synchronously flip the JS `_released` flag: no further platform
    //    callbacks enter Rust.
    set_released_now(&instance.js);

    // 2. Defer the heavy release, so the outer borrow_mut has been
    //    released by the time we re-enter.
    runtime_core::scheduling::schedule_microtask(move || {
        call_release(&instance.js);
        drop(instance);                 // drops the closures JS held
    });
}
```

**If you add a release hook that calls platform code which may
synchronously invoke Rust, this pattern is the default.**

---

## Structure-bearing primitives

Four primitives hand the backend framework callbacks instead of just
props. Their capability traits are where a new backend's real work is.

### Virtualizer

The framework decides **what** to mount; the backend decides **when** and
**where**. It receives a callback bundle
(`VirtualizerCallbacks<Self::Node>`) with `item_count`, `item_key`,
`item_size`, `measure_sizes`, `mount_item`, `release_item`,
`set_measured_size`, and owns the visible-window math, the scroll
handler, and (on native) cell recycling. `virtualizer_data_changed(node)`
fires from a binding effect on the data signal so the backend can
re-query and diff. That effect holds the backend mutably borrowed, so the
backend must schedule the reload (releasing and remounting rows) for a
later turn instead of doing it inside the call — web and iOS use a
microtask, Linux a high-priority glib idle, Android and macOS the
toolkit's next layout pass. `release_virtualizer` tears down listeners.

Rows mount through `MountCx::realize_detached`, so each row's scope is
freed when the backend calls `release_item`.

Over the runtime-server wire the rows stay on the dev side, with the data
and `render_item`, and the client's own backend keeps the window
(`crates/dev/client/src/virtualizers.rs`). Its `mount_item` must answer
at once, so the client hands back an empty slot view sized to the row's
known or estimated size and asks the dev side for the row
(`AppToDev::VirtualizerMountItem`). The dev side mounts it and answers
`Command::VirtualizerAttachItem`, and the row's subtree lands in the slot.
The slot keeps that size until the row arrives, so a Measured backend
never measures an empty slot. Data changes carry the keys, sizes and
changed survivors; releases, measured sizes, scrolls and anchor edges come
back; anchor, content inset and handle calls go out as commands.

### Navigator

The backend owns the platform stack (`UINavigationController`,
`FragmentManager`, an inline subtree on web); the framework owns the
route table and per-screen scope bookkeeping. `create_navigator` builds
the container and installs the command dispatcher —
**not** the initial screen; `navigator_attach_initial` does that from
outside the borrow. Author-facing navigation is already flush-safe:
`on_select` / `pop` / `NavHandle` stage a command that a driver effect
commits on the flush, so one navigation is one logical update
(`crates/runtime/vocabulary/src/handlers/navigator.rs`).

Some navigation work needs the new screen's geometry: a scroll restore
is clamped to the content it lands in, and an in-page anchor scroll
measures `absolute_frame`. The navigator hands that work to
`LifecycleOps::after_next_layout_pass`. A backend whose layout runs later
than the tree change must hold the work until its pass has run. The
host-driven backends queue it (`runtime_shared::after_layout::queue`) and
drain it on the microtask after the frame that laid out
(terminal `render_to_grid`, CPU `render`), because the host holds the
backend borrowed during that call. The dev-server recorder asks the client
for a layout report and runs the work when the answer arrives (see
[In-page anchors](primitives.md#in-page-anchors--viewanchor-and-fragment-links)).
For the scroll to work, `absolute_frame` must place a node where it was
painted, scroll offsets included, and `set_node_scroll` / the scroll
handle must clamp to the content.

### Graphics

An authored GPU surface. The framework provides the platform drawable
(`<canvas>`, `SurfaceView`, `UIView` + `CAMetalLayer`) and the
`on_ready` / `on_resize` / `on_lost` lifecycle callbacks; the author owns
the rendering. No GPU crate is linked by the framework itself.

On the web the surface's window handle is raw-window-handle's id form,
`WebWindowHandle`: the `<canvas>` carries `data-raw-handle="<id>"` (unique
on the page, never 0), and a consumer finds it with
`document.querySelector('[data-raw-handle="<id>"]')` — which is what
wgpu's `create_surface` does with it. It is not a `WebCanvasWindowHandle`
because that handle's pointer must name a wasm-bindgen `JsValue`, and the
backend holds the canvas as a web-glue handle; a pointer to the latter
names an unrelated object in wasm-bindgen's heap (the bug that left every
GPU canvas blank after the web-glue port — `canvas-vello` and `host-web`
resolve the id now). Like wgpu's own lookup this searches the document, so
a Graphics canvas inside a shadow root is not found.

### Presence / Portal

`create_presence_placeholder` + `apply_presence` drive
enter/exit animation for a mounting/unmounting child;
`create_portal` / `set_portal_hidden` / `release_portal` back
`overlay` and `anchored_overlay`. Portals degrade to containers by default.
`set_portal_hidden` is how a navigator hides the portals of a screen it keeps
behind the one shown: a hidden portal is neither drawn nor hit-tested, and is
not torn down, so it shows again as it was. Every backend with portals
implements it (web marks the root `data-portal-hidden`, UIKit and AppKit
`setHidden:`, Android `INVISIBLE`, wgpu skips it in the overlay pass and the
input walks, and the runtime-server proxy sends `SetPortalHidden`); the trait's
no-op default is only for a backend with no portals to hide.
A portal in the first build is created before `finish` gets the app root. A
backend that mounts both into one host container must put the root in below the
portals already there (AppKit and Android do), or an overlay open at launch is
drawn, and hit-tested, under the app.
An anchored portal places through one `AnchoredPlacer`, held for its life and
built `with_collision_insets` from `PortalTarget::Anchor`, so flip, clamp and the
settled side are the same everywhere. The runtime-server client is the exception:
it has no anchor rect to track and shows a centered portal.

The presence placeholder must be **layout-transparent** — the default is
`Host::create_anchor` (`display: contents` on web, a `runtime_layout`
contents node on Taffy hosts), so presence's child lays out exactly as if
it were the direct child of presence's parent. A plain view there is a
real flex item: it hugs a `flex_grow` child to nothing, takes a slot in
its parent's gap, and wraps a `position: absolute; bottom: …` child in a
zero-height native view that frame-bounded hit-testing (AppKit, UIKit)
never descends into. (Layout resolves that child against its nearest
positioned ancestor either way — an unpositioned `runtime_layout` node is
CSS `static`, not a containing block.) An
override may choose a different native view class (macOS does, for its
deep-descent `hitTest:`) but must still register a contents layout node.
The placeholder is never animated — `apply_presence` targets the child's
own nodes — and the vocabulary handler applies a non-default a11y bag to
it through `A11yOps::update_accessibility` (the same seam a pressable's
`a11y_state` binding uses), so the default ignores the `a11y` argument. Pinned by `runtime-vocabulary/tests/presence_layout.rs`.

---

## Imperative handles

Each primitive has a typed handle (`ButtonHandle`, `TextInputHandle`,
`ScrollViewHandle`, …). Backends mint them in the `make_*_handle`
methods; the handle wraps an `Rc<dyn Any>` the backend owns, and a
per-primitive `Ops` trait defines the callable methods.

```rust
fn make_text_input_handle(&self, node: &Node) -> TextInputHandle {
    TextInputHandle::new(Rc::new(node.clone()), &WebTextInputOps)
}
```

Backends that don't implement an imperative API for a primitive leave the
default, which returns a no-op handle (`caps::noop`). The author's
`handle.focus()` silently does nothing there. The handler fills the
author's `Ref<H>` through the payload's `ref_fill` slot — see
[`reactivity.md` § `Ref<H>`](./reactivity.md#refh--the-imperative-handle-slot)
for the lifetime caveat.

---

## Styling hooks

### Stylesheet pre-generation

```rust
fn register_stylesheet(&mut self, rules: &[Rc<StyleRules>]);
fn unregister_stylesheet(&mut self, rules: &[Rc<StyleRules>]);
```

`rules` is the pregenerated set — one entry for base, one per single-axis
variant, one per declared compound variant. A backend can mint a CSS
class per entry, a `Drawable` per entry, or nothing. Registration happens
once per `(sheet, theme)` pair; on a theme install every active
registration is queued for unregistration. Backends without
ahead-of-time caching leave both as no-ops and handle each `apply_style`
directly.

### Interaction states — two paths

Picked by `handles_states_natively()`:

- **`true`** — the backend receives `apply_styled_states(base, overlays)`
  and emits its own state tracking. Web mints CSS pseudo-class rules
  (`:hover:not([disabled])`,
  `:is(:active,[data-iy-pressed]):not([disabled])`,
  `:focus-visible:not([disabled])`, `[disabled]`, via `css::state_pseudo`) and
  lets the browser activate them; no Rust-side bookkeeping. The overlays
  arrive in state-precedence order (hovered < focused < pressed <
  disabled); emit them in that order, because the interaction rules tie
  on specificity.
- **`false`** — the framework calls `attach_states(node, setter)` with a
  closure that flips per-node state bits. The backend installs native
  touch/focus/press listeners that call the setter; the state signal
  flips, the style binding effect re-runs with the new bits merged into
  the variant set, and the backend gets an ordinary `apply_style`.

Mobile backends use the second path. Both produce the same observable
behavior. That includes the rule that a disabled control shows no
hover, press or focus styling. On the second path the resolver applies
it, so a backend calls the setter with the raw bits and does not need
to filter them. See [State precedence](styling.md#state-precedence).

---

## Batched repeat fast path

A static `for i in 0..n` lowering becomes `Element::Many`: one payload
that mounts N sibling nodes directly into the enclosing parent through a
`Registry::register_many` handler, which receives parent access so a
batching backend can collapse the whole expansion into one FFI round
trip (`crates/runtime/scene/src/element.rs`, the `Many` variant).

Backends opt in through `BatchOps`:

```rust
fn supports_batched_repeat(&self) -> bool { true }
fn execute_batch(&mut self, batch: BackendBatch) -> Vec<Self::Node>;
fn execute_batch_with_attach(&mut self, batch, parent, attach_locals) -> Vec<Self::Node>;
```

`attach_locals` is the list of batch-local ids (the row tops) to parent
under `parent` once the batch's structural ops have run, so creation and
attachment share one round trip. The default lowers to `execute_batch` +
`Host::insert_many`, so a backend that doesn't override gets the
two-step behavior. Web ships the op stream as a single `Uint32Array`
through one wasm→JS call and does the `appendChild`es inside a
`DocumentFragment`.

`Many` is a children-list-only variant: it stands for N siblings, never a
subtree root, so realizing one as a detached root (navigator screen,
keyed row root, spliced hole root) panics.

---

## A minimal new backend

One dependency (`runtime-vocabulary`) and one import
(`runtime_vocabulary::backend`). The order to build it in:

1. **`Host`** — the structural ops and `type Node`. Decide
   `supports_splice` honestly; `false` is always correct and costs an
   anchor node per reactive region — which makes `create_anchor`'s
   layout transparency matter under every `if`/`for`, not only at
   subtree roots.
2. **The six required capability methods.** Everything else has a
   default, but these six do not, so `AllCaps` is unsatisfiable without
   them: `ViewOps::create_view`, `TextOps::create_text`,
   `TextOps::update_text`, `ButtonOps::create_button`,
   `StyleOps::apply_style`, `LifecycleOps::finish`. That is enough for a
   real tree.
3. **A `newcore::start_with::<S>(backend, register, build)` entry**,
   generic over `BuiltinSet` — see the boot-order contract in
   `runtime_shared::backend`. It installs the scheduler and clock, calls
   [`install_env_services`](#environment-services-install_env_services),
   creates the `Registry`, calls `register_builtins_with::<H, S>`, creates
   the `World`, realizes under `enter`, and calls `finish`. Keep it
   generic: an entry that pins `AllBuiltins` re-anchors the whole
   vocabulary and costs every app on the platform ~65 KB.
4. **The flush driver** — wrap author callbacks, install the
   `dispatch_hook`, expose `schedule_flush` (and `flush_sync` if the host
   owns the cadence). This is the one omission that compiles, mounts, and
   then silently never commits an author write.
5. **The remaining caps traits**, in the order your app needs them. Each
   is an empty `impl Trait for MyBackend {}` until you want it; every one
   you skip degrades to a placeholder or a container.

```rust
use runtime_vocabulary::backend::{caps, Host};

impl Host for TuiBackend {
    type Node = TuiNodeRef;
    fn insert(&mut self, parent: &mut TuiNodeRef, child: TuiNodeRef) { /* … */ }
    fn insert_at(&mut self, parent: &mut TuiNodeRef, child: TuiNodeRef, index: usize) { /* … */ }
    fn remove_child(&mut self, parent: &TuiNodeRef, child: &TuiNodeRef) { /* … */ }
    fn clear_children(&mut self, node: &TuiNodeRef) { /* … */ }
    fn create_anchor(&mut self) -> TuiNodeRef { /* a layout-transparent container: `layout.new_contents_node()` */ }
    fn supports_splice(&self) -> bool { false }
}

impl caps::ViewOps for TuiBackend { /* create_view */ }
impl caps::TextOps for TuiBackend { /* create_text, update_text */ }
impl caps::ButtonOps for TuiBackend { /* create_button */ }
impl caps::StyleOps for TuiBackend { /* apply_style */ }
impl caps::LifecycleOps for TuiBackend { /* finish */ }

// The other 25 are empty until you want them — every method defaults.
impl caps::InputOps for TuiBackend {}
impl caps::ScrollOps for TuiBackend {}
// …
```

An in-tree backend should also be added to
`crates/dev/capability-coverage/coverage.toml`. The coverage check then
lists every default it leaves in place that other backends implement
([`system-check.md`](./system-check.md)).

`crates/runtime/vocabulary/tests/third_party_backend.rs` is the complete
version of that sketch, written under out-of-tree constraints and
compiled on every test run.
`crates/backend/terminal/src/newcore.rs` and
`crates/backend/cpu/src/newcore.rs` are the smallest in-tree worked
examples; `crates/backend/web/src/newcore.rs` is the reference with every
fast path turned on.

---

## Selecting a backend at build time

Today the CLI generates a per-platform wrapper crate into
`target/idealyst/<app>/<platform>/wrapper/` whose `Cargo.toml` names
exactly one backend and whose `src/lib.rs` carries the platform entry
symbol (`#[wasm_bindgen(start)]`, `ios_main`, `Java_…_attach`, `fn main`).
The app crate itself stays backend-free (`crate-type = ["rlib"]`), so the
same source ships to every backend. The generators live in
`crates/tools/build/*`.

That means a third-party backend cannot currently go through
`idealyst build`: `crates/tools/cli/src/platform.rs` is a closed clap
`ValueEnum`, so a custom backend has to be booted from a hand-written
wrapper or `main.rs`.

**The intended replacement** is a Cargo dependency alias plus a
per-backend entry macro, which keeps backend choice entirely in the app's
manifest and out of the framework:

```toml
[target.'cfg(target_arch = "wasm32")'.dependencies]
idealyst-backend = { package = "backend-web", version = "…" }

[target.'cfg(target_os = "ios")'.dependencies]
idealyst-backend = { package = "my-company-uikit-backend", path = "../mine" }
```

```rust
idealyst::entry!(app);   // expands to ::idealyst_backend::idealyst_entry! { … }
```

A custom backend is then just a different `package =`. Nothing in the
framework enumerates backends, and the cfg-selection is Cargo's job.

Two constraints any such macro contract has to respect — both discovered
by walking the existing generators, and both the reason the entry macro
belongs to the *backend* rather than to a central `entry!`:

- **The entry symbol shape is platform contract, not detail.** A
  `#[wasm_bindgen(start)]` fn, a `#[no_mangle] extern "C"` fn, a JNI
  symbol whose name embeds the app's Java package, and a plain `fn main`
  cannot be papered over by one signature. Backends also differ in their
  host-attachment argument (`selector`, root-view pointer, JNI context,
  window options), so no single `trait Boot` covers them.
- **A macro that emits `#[wasm_bindgen(start)]` expands in the *app's*
  crate**, so either the app declares `wasm-bindgen` directly or the
  backend re-exports the attribute for its expansion to name. Likewise
  Android's JNI symbol name cannot be built from a string literal by
  `macro_rules!` (no stable `concat_idents!`) — that backend's entry macro
  must be a proc-macro, or the JNI binding must move to
  `JNI_OnLoad` + `RegisterNatives`. The contract is the *invocation
  shape*, not the macro kind, so both are allowed.

Whatever the entry macro does, it must keep forwarding the `BuiltinSet`
type parameter: an entry that pins `AllBuiltins` silently re-anchors the
whole vocabulary (`boot_seam_surface.rs`).

---

## What the framework deliberately doesn't do

- **No layout system in the seam.** The framework hands `StyleRules` to
  the backend; the backend lays out. Web uses CSS flex; the native
  backends drive Taffy through `runtime-layout`; the GPU backend does its
  own pass. There is a flex-like style vocabulary every backend
  interprets in its native idiom.
- **No diff pass.** Updates flow through binding effects into capability
  calls. The framework never compares old to new tree shapes; the
  reactive kernel invalidates exactly what changed.
- **No synthetic event system.** Events are callbacks handed to
  `create_*` / `install_*`. There is no synthetic bubbling, capturing, or
  normalization layer.
- **No render scheduler above the flush.** The flush is the only
  coalescing boundary the framework imposes; a backend that wants
  additional batching (web's rapid-`apply_style` coalescing) does it
  internally.

These omissions are deliberate. Each is a place where a generic
abstraction would have constrained backends to a model that doesn't fit
their platform.
