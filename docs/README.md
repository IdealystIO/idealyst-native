# idealyst-native architecture

These docs explain the design of the framework: what each layer does, why
the seams are where they are, and how to extend the system without
reaching into other layers' internals.

The framework is built around one structural decision: **structure,
reactivity, styling, and rendering are four orthogonal concerns**, each
addressable on its own. A new front-end syntax, a new primitive, a new
backend, or a new style strategy can be added without modifying any of
the others.

## Reading order

If you're new to the codebase, read the docs in this order:

1. [`ui-layer.md`](./ui-layer.md). The author-facing surface. Components,
   `ui!` / `jsx!`, `Element`, the primitive builders, refs,
   `stylesheet!`. Read this first to see what application code looks
   like.

2. [`primitives.md`](./primitives.md). The framework's structural
   vocabulary. The fixed set of "things the renderer knows about,"
   what each one's contract is, and how to build a component suite
   on top. The entry point if you're designing your own widget kit.

3. [`reactivity.md`](./reactivity.md). `World`, `Signal<T>`, `Effect`,
   `Memo<T>`, staged writes, ownership scopes, fine-grained updates. The
   reactive substrate everything else assumes — including the debug-build
   [staged-read diagnostic](./reactivity.md#the-staged-read-diagnostic-dev-builds),
   which warns when a read returns the value from before a `set` in the
   same turn.
   [`automatic-batching.md`](./automatic-batching.md) is its companion:
   the flush model and the per-backend flush drivers.

4. [`styling.md`](./styling.md). Themes, stylesheets, variants,
   overrides, interaction states. How application style declarations
   reach a backend as concrete `StyleRules`.

5. [`animation.md`](./animation.md). The gesture/spring/decay-driven
   animation system. Value handles, animator factories, the
   per-thread clock, and how the `AnimationOps::set_animated_*` pair
   carries per-frame writes to native widgets. Complements styling's
   `Transition` (declarative) with imperative, interruptible motion.

6. [`fonts.md`](./fonts.md). Bundling custom typefaces with the
   `typeface!` + `face!` macros, and how each backend turns that
   declaration into a native font registration (CoreText on iOS,
   `Typeface.createFromFile` on Android, `@font-face` on web).
   Read this when you're adding a custom font or debugging why one
   isn't rendering the weight you expected.

7. [`backend.md`](./backend.md). The `runtime_scene::Host` trait, the 31
   capability traits, the `Registry` mount path, the flush driver, and
   the rules a backend must follow. Read this last; it's where the seam
   between framework and platform lives, and it makes more sense after
   you've seen what gets handed across it.

8. [`accessibility.md`](./accessibility.md). The author-facing
   accessibility guide — default roles, the `AccessibilityProps` model
   (roles, traits, live regions, actions), and how it maps to each
   platform's native AX system.
   [`accessibility-design.md`](./accessibility-design.md) has the
   internals: per-platform mapping tables and the GPU-backend semantics
   tree.
   [`keyboard-input.md`](./keyboard-input.md) covers app-level keyboard
   input (key presses and releases for games and shortcuts);
   [`app-input.md`](./app-input.md) covers app-wide mouse input,
   pointer lock, and app state signals (focus, visibility,
   reduce-motion, touch-only, user activation);
   [`keyboard.md`](./keyboard.md) covers the on-screen keyboard.

9. [`server-functions.md`](./server-functions.md). The full-stack layer:
   `#[server]` fns (one function, two compilations), the `server` cargo
   feature split and what does/doesn't need cfg-gating, extractors
   (`State`/`Auth`/`Cookies`), typed `ServerError<E>`, the `DispatchHook`
   policy seam + the `server-kit` middleware/guard layer built on it, the
   cookie/bearer auth patterns, streaming (`#[subscription]` /
   `#[channel]` / `#[sse]`), schema versioning, batching, and serving.
   Read this when your app grows a backend.

10. [`web-platform-coverage.md`](./web-platform-coverage.md). Every
    browser capability an app has needed (the URL, new tabs, storage,
    network status, highlighted text input, WebSocket binary frames and
    close codes, microphone buffers), the SDK call that covers each one,
    and how each backend answers. Apps do not call `web-sys` / `js-sys`
    / `wasm-bindgen` themselves; a missing capability becomes a row there
    and an SDK method.

## Platforms

- [`registration.md`](./registration.md). The one registration hook,
  `register_scene_extensions<H: AllCaps>`, that installs every SDK's
  payload handler on every target; how an SDK's `register` picks a host's
  handler (registry type, `HostOutput`); a hand-written entry point per
  target that calls the hook without the CLI; and migrating off the old
  per-target hooks.
- [`android-packaging.md`](./android-packaging.md). How an Android APK is
  built: the app's `[package.metadata.idealyst.app.android]` (versionCode,
  kiosk attributes, background keep-alive, release signing), system Back
  (`on_back`), the manifest fragments and resources an SDK can contribute,
  and device-owner QR provisioning.
- [`service-worker.md`](./service-worker.md). The one service worker a web
  app gets: how SDKs and the app contribute handler scripts
  (`[package.metadata.idealyst.web] service_worker`), how the build composes
  and the page registers `idealyst-sw.js`, and how an app with its own
  worker imports it instead.
- [`windows.md`](./windows.md). The Windows backend's two renderers (GDI+,
  the default, and the opt-in Direct2D one) and how to choose between them;
  running Windows builds on a Mac with Wine, including the Wine-Staging +
  DXVK setup the Direct2D renderer needs; and running Windows builds, and
  `--parity` checks, on a real Windows machine or VM over SSH.

## Tooling

- [`system-check.md`](./system-check.md). Checking every backend for missing
  capabilities: the static coverage gate (`cargo test -p
  capability-coverage`), what it flags and how to record a gap or a
  not-applicable default; and the conformance app's System check screen,
  which drives each capability with real input and adds a manual checklist
  for what a robot can't judge.
- [`hot-reload.md`](./hot-reload.md). What a save costs. `idealyst dev`
  sorts every save into three outcomes before doing any work — an overlay
  patch (literals only; no compiler), a subsecond hot patch (function
  bodies only; the user crate is re-emitted and the mounted tree re-run
  in place, with signal state carried across), or a rebuild and respawn.
  The decision table, the patch pipeline, what survives a patch and what
  deliberately does not, the diagnostics, and the one feature that turns
  the whole substrate off.
- [`devcontainer.md`](./devcontainer.md). `idealyst configure devcontainer` —
  initialize or update a project's Dev Container and toggle idealyst-managed
  sidecar services (Postgres/MySQL, Redis, MinIO). The two-file ownership model
  (we own `docker-compose.idealyst.yml`, never your `docker-compose.yml`), the
  interactive wizard vs. the non-interactive flags, the shared `configure`
  engine behind the MCP `configure_project` tool, and how to add a service.
- [`vscode.md`](./vscode.md). `idealyst configure vscode` — set up a project's
  `.vscode/` workspace: recommend the editor extensions and wire the idealyst
  linter into rust-analyzer (inline squiggles via a generated `ra-check.sh`).
  The surgical settings/extensions merge, the aspect model, the non-interactive
  flags, and the shared MCP `configure_project` tool.
- [`inspector.md`](./inspector.md). The Inspector, a live debugging dashboard
  for any running app, opened in the browser with `idealyst inspect` or
  `idealyst dev --inspect`. The server owns all debug state and every app
  connection; the front end only renders what the server pushes. Covers the
  protocol, the Origin guard, and how the CLI embeds the front end.

## Migrating

Guides are listed newest first. **Upgrading an app? Start with the
version-pair guide for where you are** — each one links onward.

- [`migrating-to-request-cancellation.md`](./migrating-to-request-cancellation.md).
  A `resource` now drops a fetch nobody can use (the request aborts), so a
  fetcher must not write. Before and after for each load and action shape:
  the `effect!` + `spawn_then` load, hand-rolled latest-wins tickets, busy
  flags against double submit, ordered saves, raw stream loops
  (`spawn_scoped`), and the `mutation(…).concurrency(…)` policies. No
  breaking changes.
- [`migration-1.1-to-1.2.md`](./migration-1.1-to-1.2.md). **The 1.2 front
  door.** The build-time CSS release: the `shadow`/`text_shadow` split
  (the one breaking change), the `--premint` / `--premint-report` /
  `--premint-only` ladder, and what component-library authors need to
  know about auto-preminting static sheets and the inline layer.
- [`migration-0.5-to-1.0.md`](./migration-0.5-to-1.0.md). **The 1.0 front
  door.** The complete breaking-change inventory for 0.5.x → 1.0, derived
  by diffing the exported surface at the `0.5.2` tag against the tree:
  the reactive-semantics changes (staged writes, the `PartialEq` bound),
  all 19 removals from the `runtime_core` author surface, the
  `--primitives` / `prim-*` removal, and a step-by-step upgrade
  procedure. Also states what did *not* change — the wire protocol,
  navigation, `ui!` and the component library — since the diff is large
  and easy to over-read. Links into the runtime-v2 document for depth.
- [`migrating-to-runtime-v2.md`](./migrating-to-runtime-v2.md). Runtime v2 —
  now the only runtime: staged-commit reactivity (writes commit at the driver's flush,
  `update` composes, `batch` removed), drop-as-teardown scopes and the
  tightened `on_cleanup` placement, handlers running outside the world,
  per-platform `newcore` boot entries, the not-yet-ported surface list,
  and the golden-parity guarantees.
- [`migration-0.2-to-0.3.md`](./migration-0.2-to-0.3.md). The reactive-surface
  unification: `signal!` / `memo!` macros removed (plain `signal(v)` /
  `memo(move || …)` fns), `memo` returns read-only `ReadSignal<T>`, the
  `ReadSignal` / `WriteSignal` capability halves + `.split()`, and inline
  component props. Two `sed`s cover most of it. Also catalogs the
  additive 0.3 tooling: snapshot-trap guardrails, `ui!` IDE recovery,
  `idealyst catalog-json`, the VS Code extension, and the proven
  rust-analyzer wiring.
- [`migration-0.1-to-0.2.md`](./migration-0.1-to-0.2.md). Moving navigation
  to the 0.2 model — the `swap` / `stack` primitives, the outlet + author
  layout, and the `idea-ui-nav` chrome (`TabBar` / `Drawer` / `StackHeader`).
  `tab` / `drawer` / `stack` → `swap-navigator` / `stack-navigator-v2`.

## Crate map

The repo is grouped by concern (`crates/runtime/`, `crates/backend/`,
`crates/gpu-backend/`, `crates/ui/`, `crates/sdk/`, `crates/dev/`,
`crates/tools/`). The crates these design docs refer to:

| Crate | Path | Role |
| --- | --- | --- |
| `runtime-world` | `crates/runtime/world` | The reactive kernel: per-world arenas, `Copy` handles, staged-commit flush |
| `runtime-scene` | `crates/runtime/scene` | `Element`, `Host`, `Registry`, `realize` + the structural drivers |
| `runtime-vocabulary` | `crates/runtime/vocabulary` | The primitives (payloads + handlers), the 31 `caps::*Ops` traits, `glue` (the author surface) |
| `runtime-shared` | `crates/runtime/shared` | The permanent substrate: style engine, colors, assets/fonts, animation, event types, scheduling, robot registry, per-primitive handles |
| `runtime-core` | `crates/runtime/core` | The author surface's root — re-exports `glue::*` plus the macro set. No implementation lives here |
| `idealyst` | `crates/idealyst` | The app facade, and the one framework crate an app names: re-exports `runtime_core::*` (apps spell it `idealyst::…`), the scene types the registration seam names (`idealyst::scene::{Host, Registry, MountCx}`), and `entry!` / `boot`, carrying whatever backend the target needs |
| `runtime-macros` | `crates/runtime/macros` | `#[component]`, `ui!`, `jsx!`, `stylesheet!` proc-macros |
| `runtime-layout` | `crates/runtime/layout` | Taffy flex-layout helper used by native backends |
| `css` | `crates/css` | `StyleRules` → CSS, shared by the web and SSR backends |
| `wire` | `crates/dev/wire` | Hot-reload + server-driven UI wire protocol |
| `backend-web` | `crates/backend/web` | WASM + DOM backend (the reference implementation) |
| `backend-ssr` | `crates/backend/ssr` | Server-side render / SSG / SSR server |
| `backend-android-mobile` | `crates/backend/android/mobile` | JNI + Android `View` hierarchy backend |
| `backend-ios-mobile` | `crates/backend/ios/mobile` | UIKit / objc2 backend |
| `backend-macos` | `crates/backend/macos` | AppKit / objc2 backend |
| `backend-terminal`, `backend-cpu`, `backend-roku`, `backend-email`, `backend-linux`, `backend-windows` | `crates/backend/*` | The remaining hosts |
| `render-wgpu` | `crates/gpu-backend/engine` | wgpu-backed renderer; the GPU host/variant crates live beside it |

Per-backend behaviour notes live in `README.md` files next to each backend
crate. Start there if you're investigating a platform-specific quirk.

Application crates depend on `idealyst` alone. They do **not** depend on
any backend or runtime crate: the facade brings the backend the target
needs, and the framework macros route their output through it. `examples/welcome` is the scaffold's
source of truth for the dep set.

## One-screen summary

```
Application code
   │  declares a tree of `Element` values via `ui!` / `jsx!`
   │  + `Signal<T>` for reactive state
   │  + `StyleSheet` for styling
   ▼
realize  (runtime-scene)
   │  walks Element once; dispatches each payload by TypeId to its handler
   │  + spawns one driver effect per structural hole
   ▼
Primitive handlers  (runtime-vocabulary)
   │  call the backend's caps::*Ops methods to create + bind + style
   │  + install binding effects so signal changes drive capability calls
   ▼
Backend  (your platform impl)
   │  Host (structural ops) + the caps traits it supports
   │  + a flush driver that commits staged writes after author code runs
   ▼
Native UI on screen
```

The framework controls **what** to render and **when** to update.
The backend controls **how** that happens on the target platform.
