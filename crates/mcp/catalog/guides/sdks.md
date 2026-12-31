+++
title = "SDKs & opt-in crates"
order = 65
tags = ["sdk", "crates", "net", "storage", "credentials", "discovery", "cache", "pubsub", "jobs", "email", "server-tier"]
+++

# SDKs & opt-in crates

The framework core (`runtime-core`) ships only the lowest UI primitives and the
reactive system. Everything else — networking, persistence, camera, maps, a full
component library — lives in **separate opt-in crates** you add to your project's
`Cargo.toml` as you need them. This keeps binaries small: you only link what you
use.

These crates are **not** in the `list(kind: "component")` / `list(kind: "primitive")` catalog
surface, because they expose plain Rust functions and types (e.g.
`net::Client`, `storage::platform_storage()`), not `#[component]`s or `ui!`
primitives. This guide is the index for them.

## Adding an SDK

Add the crate the same way your project references `idealyst` — by the bare
crate name (no `idealyst-` prefix), pointing at the same source your
`idealyst` line uses (git `rev`, path, or workspace):

```toml
[dependencies]
net = { git = "https://github.com/.../idealyst-native", rev = "<same rev as idealyst>" }
storage = { git = "...", rev = "..." }
```

Inside the workspace, examples use `net = { workspace = true }`. After adding the
dep, the SDK's functions are importable (`use net::Client;`).

Writing your own SDK rather than consuming one? See [[sdk-components]] for the
payload/handler shape, the registration seam names, and how to support lazy
loading.

## Networking & data

| Crate | What it gives you |
|---|---|
| **`net`** | Cross-platform async networking — HTTP, WebSocket, and Server-Sent Events. `net::Client` is the HTTP entry point. `net::WebSocket` carries text and binary frames; after `recv()` ends, `close_status()` gives the peer's code/reason (1000 normal; 1005/1006 synthesized identically on every target). The transport layer the server-functions layer composes (see [[server-functions]]). |
| **`server`** | Full-stack server functions — `#[server] async fn`, `server::configure`, `server::router`, extractors, auth guards. See the dedicated [[server-functions]] guide. |
| **`storage`** | Cross-platform **insecure** key-value storage for non-sensitive app data. For signal-backed state PREFER `storage::persisted_signal(ns, key, initial)` (feature `reactive`): hydrates on creation, persists on change, and a user write before the async load resolves WINS — don't hand-roll load/persist wiring, it almost always clobbers that write. Raw store: `storage::platform_storage(ns) -> Arc<dyn Storage>`; async `get(key) -> Result<Option<String>, _>` / `set` / `remove` (see "Calling async APIs" below), and synchronous `get_now` / `set_now` / `remove_now` for values needed before first paint (a saved theme). Backends: localStorage / NSUserDefaults / SharedPreferences / JSON file. Once storage is a dependency, the `persisted_signal` recipe registers in `list(kind: "recipe")`. Use `credentials` for secrets. |
| **`graphql`** | Typed GraphQL — `#[derive(GraphQLQuery)]` codegen over `.graphql` files (`graphql_client` re-exported), driven through the `GraphqlClient` + `Transport` seam. Point `GraphqlClient::http(url)` at any endpoint, or bridge an app-authored `#[server] async fn(GraphqlRequest) -> Result<GraphqlResponse, _>` with `graphql::graphql_transport!` to inherit its auth/CSRF/base URL — the crate has **no** dependency on the `server` SDK. `use_query` / `use_mutation` wrap `resource` / `mutation`. Server execution (`execute_request`, `Schema`, `sdl`) is behind the off-by-default `server` feature so wasm never pulls async-graphql. v1 is queries + mutations; **subscriptions are not implemented**. |
| **`sync`** | Offline-first cache + server synchronization. Download a named **partition** of server data, read/mutate it offline against a reactive `Signal`, and replay a durable outbox on reconnect. The SDK owns persistence (on `storage`), the outbox, the engine and the `pull`/`push` protocol; **you** own the entity type, both server bodies, and the per-entity `Merge` policy — bridged with `sync::sync_transport!`. No dependency on `server`. Correctness scope: no silent data loss, crash-safe, conflicts surfaced, under **single-writer-per-device** — not CRDTs or multi-device convergence. Reference in-memory server is behind the off-by-default `reference-server` feature. |
| **`credentials`** | Cross-platform **secure** storage for secrets (auth tokens, API keys) — Keychain / Keystore on device. Web errors rather than faking security. |
| **`files`** | Cross-platform blob/file storage for **binary data** (recordings, downloads). |
| **`file-export`** | Save a file to a user-chosen location through the platform's native "save" UI (no permission prompt). |
| **`i18n`** | Localization / translation / multi-language — the internationalization SDK. Declare translations inline with the `i18n!` macro in a `mod t` (`locales: { En = "en" (default), Es = "es" } greeting(name) { En: "Hello, {name}", Es: "Hola, {name}" }`); a missing translation or bad `{placeholder}` is a COMPILE error. Each message is a fn returning `LiveValue<String>` you pass to any text prop (`Typography(content = t::greeting("Ada"))`), or read with `.get()` anywhere, handlers included. Switch language live with `t::set_locale(t::Locale::Es)` / `i18n::set_locale_code("es")` — every visible translated string re-renders in place. Bundled locales compile in; `(lazy)` locales fetch a JSON pack (feature `lazy-fetch`). Full walkthrough in the [[i18n]] guide. |

## Server tier (cache, pubsub, jobs, email, config)

These crates run **only in the server binary** — they use tokio, redis, sqlx.
Never make them unconditional dependencies of an app crate that also compiles to
wasm: depend on them as **optional** deps enabled by the same `server` feature
your `#[server]` bodies compile under:

```toml
[dependencies]
cache  = { workspace = true, optional = true }
pubsub = { workspace = true, optional = true }

[features]
server = ["dep:cache", "dep:pubsub", "server/server"]
```

| Crate | What it gives you |
|---|---|
| **`cache`** | Centralized KV cache with TTL, shared across server instances. `Cache` trait (`get`/`set`(+TTL)/`delete` over bytes) + `CacheExt::get_json`/`set_json`; `MemoryCache` always, `RedisCache` behind feature `redis`. NOT for atomic read-modify-write — rate limits / counters go through server-kit's `LimitStore`. |
| **`pubsub`** | Cross-instance broadcast fan-out (at-most-once, ephemeral). `const ROOM: pubsub::Topic<Msg> = Topic::new("room")`; `ROOM.publish(&msg).await`; `ROOM.subscribe() -> impl Stream<Item = Msg>`. Backends: memory / redis (native Pub/Sub) / postgres (LISTEN/NOTIFY). |
| **`jobs`** | Durable background job queue — each job delivered to ONE worker, with retries/backoff/dead-letter. `#[job]` mirrors `#[server]`; run handlers via `jobs::worker().run()`, `.spawn()`, or `idealyst worker`. Backends: memory / redis / postgres / sqs. |
| **`email`** | Transactional email — fluent `Email` builder, or render an idealyst component to email-safe HTML via `.template(...)`. Providers: memory (dev/test capture), SES. |
| **`idealyst-config`** | Unified boot config for all of the above: named `[connections.<name>]` profiles in `idealyst.toml`, one `configure_all().await` call. See below. |
| **`server-kit`** | Policy layer over `server`: middleware, `Auth<T>`, CSRF, sessions (built on `cache`), rate limiting. See [[server-functions]]. |
| **`server-aws`** | Run every linked `#[server]` fn as **one AWS Lambda** — `server_aws::run().await` from a `#[tokio::main] main` (or `run_router(app)` to compose extra axum routes first). A thin `lambda_http::run(server::router())` wrapper, so extractors, `#[ctx]` state, middleware, cookies and the `_batch` route work unchanged; install cold-start state before calling it. **`#[channel]` / `#[subscription]` (WebSockets) and `#[sse]` do not port** to plain Lambda request/response — those need an API Gateway WebSocket API and a response-streaming Function URL. Always implies `server/server`. |

### One connection, many consumers

The Redis connection is **app-provided context, like a database**: open one
`redis::Client` at boot, and every consumer attaches to it — no per-SDK URLs.

```rust
// boot (server main), before serving:
let client = redis::Client::open(cfg.redis_url)?;
server::install_state(client.clone());

cache::configure(cache::RedisCache::from_installed());          // KV cache
pubsub::configure(pubsub::RedisBackend::from_installed().await?); // fan-out
// server-kit sessions / RedisLimitStore read the same installed client.
```

`cache::configured()` hands the cache back anywhere server-side; to receive it
as injected `#[ctx]` state instead, `server::install_state::<Arc<dyn Cache>>(...)`.

### Configuring — `idealyst.toml` or env

The default authoring surface is `idealyst.toml` + `idealyst_config::configure_all()`:

```toml
[connections.main]
kind = "redis"
url = "redis://127.0.0.1:6379"

[cache]
backend = "redis"
connection = "main"     # same endpoint…

[pubsub]
backend = "redis"
connection = "main"     # …shared by name
```

The flat env spelling (`IDEALYST_CACHE_BACKEND`/`_URL`, `IDEALYST_PUBSUB_*`,
`IDEALYST_JOBS_*`) is the override layer; each SDK also has a
`configure_from_env()`. `idealyst dev` forwards a project's `[cache]` /
`[pubsub]` / `[jobs]` config to the spawned server + worker as those vars. For
the redis backends, env config with **no URL set falls back to the installed
`redis::Client`** — one URL configured at boot serves every consumer.

### Decentralized WebSocket notifications (pubsub × `#[subscription]`)

The headline pubsub use — no changes to the server crate needed, a
`#[subscription]` body just returns the topic's stream:

```rust
const ROOM: pubsub::Topic<Msg> = pubsub::Topic::new("room");

#[subscription]                    // client holds a socket on instance A
async fn feed() -> impl Stream<Item = Msg> { ROOM.subscribe() }

#[server]                          // any instance publishes
async fn say(text: String) -> Result<(), ServerError> {
    ROOM.publish(&Msg { text }).await.map_err(ServerError::failed)?;
    Ok(())
}
```

With a shared backend (redis/postgres), a client connected to one instance
receives events produced on another.

## Media & capture

| Crate | What it gives you |
|---|---|
| **`media-stream`** | A platform-agnostic handle to a live video source — the common abstraction camera / screen-recorder yield. |
| **`camera`** | Cross-platform camera capture → a `MediaStream`. |
| **`microphone`** | Cross-platform microphone capture → an audio stream. |
| **`screen-recorder`** | Cross-platform screen / window recording → a `MediaStream`. |
| **`denoise`** | Neural noise suppression as an `AudioStream` → `AudioStream` transformer (DeepFilterNet 3): `Denoiser::new().process(&noisy).await?`. **On web `Denoiser::new()` does not exist** — the model is not bundled into the wasm binary; fetch `DeepFilterNet3_onnx.tar.gz` and pass the (`'static`) bytes to `Denoiser::with_weights`. Output is always **48 kHz mono on its own clock**, so note it when muxing against the original for lip-sync. ~30 ms latency. Suppression, not echo cancellation. |
| **`media-writer`** | Record live media streams to a file (mp4). |
| **`video-compose`** | Real-time compositing that emits a **new** output `MediaStream` — the input is never modified. `VideoPipeline::new(input).crop(..).watermark(..).overlay_stream(..).draw(..).build()`, every param a closure re-read per frame, call order = z-order. `build()` **never errors**: with no GPU adapter it returns a live-but-*empty* stream, so a blank product means "no backend", not "bad params". macOS is the implemented backend (zero-copy IOSurface); web composites via a hidden Canvas2D `<canvas>` + `captureStream()` but does not render `.draw()` graphics. `watermark_svg` is behind the off-by-default `svg` feature. |
| **`video`** | Third-party `Video` playback primitive (a scene-registry payload). |
| **`canvas`** | The author-facing facade for the 2D-drawing SDK (GPU canvas + self-capture compositor). |
| **`canvas3d`** | 3D views — glTF models, lights, an orbit camera, world-space lines, exact CPU picking, and a 2D `canvas` overlay composited in the same frame. A child **expression** (`{ canvas3d::Canvas3d(Canvas3dProps { draw, overlay, handle }) }`), not a `ui!` tag; **register `canvas3d_wgpu::register` at boot**. Web runs WebGPU and falls back to WebGL2 per view; native runs Metal / Vulkan / DX12 / GL. Models load from bytes (`Model::from_gltf`), with their skins and animation clips: play them with `AnimationClock` + `.animation(&clip, t)`, or blend `Pose`s. Morph targets are not loaded yet. |
| **`qr`** | QR codes: `QrCode(data = ..)` draws one into a `canvas`; `QrMatrix::encode(..)?.to_svg(..)` exports SVG (works server-side); `QrScanner` reads codes out of any `MediaStream` (e.g. `camera`). Features `component` / `generate` / `scan`, all on by default. |
| **`gpu-surface`** | wgpu on a `graphics` primitive, on every target: `gpu_surface::connect(ev, …)` in `on_ready` brings up a device on whatever the platform lends (swapchain, GTK4's GL context, WebGPU/WebGL2) and presents your frame. An app drawing with its own wgpu pipelines uses that; a GPU-backed scene-registry renderer uses `mount`, the lifecycle `canvas-vello` and `canvas3d-wgpu` share. |
| **`charts`** | Reactive charting — line/area/bar/scatter/heatmap, pie/donut, radial bars and gauges. Draws onto a `canvas`. See the [charts guide](charts.md). |

## UI primitives & extensions (scene-registry payloads)

These are third-party UI primitives. The framework has one dispatch model for
every primitive: a **payload handler on the scene `Registry`**. First-party
primitives (`view`, `text`, …) register through
`runtime_vocabulary::register_builtins`; a third-party SDK registers exactly
the same way. Adding the crate and calling the primitive in `ui!` is **not
sufficient**: an unregistered payload **panics at realize**. See "Registering
extension SDKs" just below.

| Crate | What it gives you |
|---|---|
| **`idea-ui`** | The cross-platform **component library** — `Button`, `Card`, `Field`, `Select`, etc. Most apps depend on this. Its components ARE catalogued (`list(kind: "component")`) once linked. |
| **`idea-ui-mail`** | Email-safe component set (`EmailBody`, `EmailContainer`, `Section`, `Heading`, `Text`, `Button`, `Divider`, `Spacer`) — the opinion layer over the un-opinionated `backend-email` renderer. Builds its `StyleRules` directly and reads **no theme** (a headless email render has no theme lifecycle), so `idea-theme` tokens do not apply and colors are plain CSS strings. For email templates handed to the `email` SDK's `.template(...)`, not for app screens. Nothing to register. |
| **`idea-ui-nav`** | Themed navigation **chrome** for the navigators — `AppShell` (responsive pinned-sidebar ⇄ drawer), `TabBar`, `Drawer`, `StackHeader`. It does **not** navigate: a navigator owns only `{ nav.outlet }`, and these are the author layout wrapping it, wired to `nav.active_route` / `nav.on_select` from the `.layout(|nav| …)` closure. This is why there is no tab- or drawer-navigator crate. See [[navigation]]. Nothing to register. |
| **`idea-ui-layout`** | Responsive **screen layouts** over idea-ui — `AppFrame` (sidebar ⇄ drawer, collapsible to icons), `Page` (`Content` / `Table` / `Blank`) with a slotted `PageHeader` and `Toolbar`, `SplitView`, `Flow`, layout blocks, and overlays that become bottom sheets on a phone. A screen picks a layout and never reads the breakpoint. See [[layouts]]. Nothing to register. |
| **`idea-theme`** | Theming abstraction + extensibility for the idealyst design system. |
| **`idea-theme-editor`** | A live editor for the installed idea-ui theme — `ThemeEditor(draft = ThemeDraft::from_live())`; every token becomes a control, edits re-tint the app immediately, and the result saves as JSON or exports as Rust. Only tokenized values are editable. Opt-in so it never lands in a bundle that does not ask for it. |
| **`icons-lucide`** | Lucide icon pack — only icons you reference end up in the binary. |
| **`webview`** | Third-party `WebView` primitive. The canonical single-crate cfg-gated External pattern. |
| **`maps`** | Third-party `MapView` primitive. |
| **`svg`** | Third-party SVG renderer. |
| **`markdown`** | CommonMark/GFM document primitive. Bare web addresses are links (`autolinks = false` turns that off). `code_block` renders each code block yourself (the block plus a copy button on hover). |
| **`codeblock`** | `code_block` (read-only colored-text panel) and `code_editor` (editable, highlighted from author-supplied byte ranges; `.soft_wrap(true)` for formula-style buffers in a fixed-width column). |
| **`rich-text`** | `rich_text_editor`: editable text with inline objects, byte ranges drawn as chips with their own label and edited as one unit (a variable reference that reads `Heading › Drift width` over a stored `{heading.drift_width}`). `.markdown()` edits Markdown WYSIWYG (formatting shown, markup hidden, the value kept byte for byte) with a `Formatting` handle for a toolbar. |
| **`pdf`** | Render PDF pages as an element — `hayro` interprets, this crate bridges into a `canvas_core::Scene`. **Not a registry payload and not a `ui!` tag**: it is a canvas *author*, spliced as a child expression (`{ pdf::Pdf(PdfView { bytes, page, width }) }`, or `PdfReactive(|| bytes.get(), page, w, h)` for a runtime-loaded document; `w`/`h` may be signals, so a zoom resizes the same canvas in place, and `.on_painted(..)` reports each paint at a new size). Requires a **canvas renderer installed at boot** (`canvas_vello::register` / `canvas_native::register`) — same contract as `charts`. A corrupt or **encrypted** document renders empty and logs at `warn`. Gradient/tiling fills, soft masks and dashes are approximated; each render reports them in `Warnings`. |
| **`table`** | Cross-platform table — a real `<table>` on web. |
| **`virtualized`** | Virtualized-collection constructors over the builtin `flat_list` / virtualizer engine — `list`, `grid(columns)`, `responsive_grid(min_cross)` (CSS `auto-fill` semantics, re-laned on resize). **Nothing to register**: the recycling engine is a framework primitive (UICollectionView / RecyclerView / NSCollectionView) and this is only the layer above it. Returns the same builder, so `.axis` / `.gap` / `.overscan` / `.bind` still chain. Deliberately has no styling, headers or selection model. Reach for it before hand-rolling windowing over `scroll_view`. |
| **`pull-refresh`** | `Refreshable(refreshing, on_refresh, tint) { scroller }` — pull-to-refresh with the OS control: a `UIRefreshControl` on the first vertical `UIScrollView` in the child (iOS), androidx `SwipeRefreshLayout` around it (Android); the child renders unchanged on every other backend. Layout-transparent wrapper. Set `refreshing` true in `on_refresh`, false when done. Register with `pull_refresh::register`. |
| **`form`** | Third-party `Form` SDK. |
| **`toolbar`** | Third-party `Toolbar` SDK. |
| **`menu`** | OS-level menu-bar SDK (desktop). |

### Registering extension SDKs

Every extension SDK (`webview`, `maps`, `svg`, `form`, `markdown`,
`codeblock`, `table`, `toolbar`, `video`, `pull-refresh`, `rich-text`, the
`canvas-native` / `canvas-vello` / `canvas3d-wgpu` renderers, and
`screen-recorder`'s `PrivateLayer`) exposes a `register(&mut registry)` that
installs its payload handler. Registration is **mandatory on every target**:
the scene registry has no fallback handler, so a payload with no handler is a
panic at realize, not a placeholder. (This is deliberate — a missed `register`
fails loud instead of rendering a silent grey box.) The panic names the SDK
crate and the call: ``it comes from the `table` SDK: call
`table::register(registry)` from your app's `register_scene_extensions` ``.
`idealyst lint` / `lint_project` catch it earlier: the `unregistered-sdk` rule
names each payload SDK in `[dependencies]` the hook leaves out.

Call it from your crate's `register_scene_extensions` — the **one** hook every
target calls (web, native, GPU, SSR/SSG, and `idealyst dev`'s recorder) after
`runtime_vocabulary::register_builtins`:

```rust
pub fn register_scene_extensions<H: idealyst::AllCaps + 'static>(
    registry: &mut idealyst::Registry<H>,
) {
    table::register(registry);      // real <table> on web, CSS-grid on native
    markdown::register(registry);   // CommonMark handler
    // …one line per extension SDK you render.
}
```

`AllCaps` is the bound: every host implements it, so it covers whatever any
SDK asks for. There is no SSR or recorder variant to write: an SDK picks the
handler each host supports itself (a canvas server-renders as a bare
`<canvas>`), and the old `register_ssr_scene_handlers` /
`register_scene_extensions_recorder` hooks are only honoured for one release.
See `docs/registration.md` for a hand-written entry point per target.

Every SDK spells that seam `register` — as of 1.1.0 there are no
`register_handlers` / `register_scene` / `register_generic` variants left, and
no no-op `register(&mut backend)` shims (see [[migration-1-0-0-to-1-1-0]]).

To ship an SDK's handler in a lazy chunk rather than the main bundle, swap the
verb: `table::defer(registry)` at boot, plus
`table::register_from_chunk::<MyBackend>()` from inside a `#[component(lazy)]`
body. Both halves are required — see [[lazy-loading]]. Off-web `defer` simply
registers eagerly, since only web code-splits, so it is always safe to call.

Most SDK `register` fns are **caps-generic** (`register<H>(&mut Registry<H>)`)
and serve every backend from one handler. An SDK with a real platform leg
(`svg`'s iOS/Android vector walk, `video`'s AVPlayer, `toolbar`'s `NSToolbar`)
selects it by **registry type**, not by `cfg`: its `register` downcasts the
registry to the concrete backend's `Registry<MacosBackend>` / `<IosBackend>` /
`<AndroidBackend>` and falls through to the portable handler otherwise. A
`cfg(target_os = "macos")` split alone cannot express that — the cfg is
equally true for an SSG render running on a macOS host, which needs the
portable handler. Keep `register_scene_extensions` generic: a hook pinned to
one backend's registry can't be called by the other targets.

SSR uses the same hook, so first paint matches the client (see the website's
`websites/website/examples/serve.rs`, which passes `website::register_scene_extensions`).

### Code-splitting a heavy extension (web)

If an extension SDK is large but used in only one corner of the app, wrapping
the *usage* in `#[component(lazy)]` splits that corner's **rendering** code
into a chunk. What it does **not** split on its own is the SDK's handler: a
handler named in `register_scene_extensions` at boot — and everything it
statically reaches — is reachable from `main.wasm`.

Registration is the anchor, and the registry has a **late-registration seam**
for moving it out of main: declare the payload kind at boot with
`registry.defer::<T>()` (which lets `realize` park an item of that kind instead
of panicking), then install the real handler from inside the chunk with
`runtime_scene::defer_registration` → `Registry::register_deferred`. Full
recipe and the size measurement in [[lazy-loading]].

Practical consequences:

- Split the **body**, and defer the **handler** when the handler is the heavy
  part. If you do register at boot instead, keep the handler thin: the heavy
  work (a rasterizer, a font stack, an embedded payload) should live behind a
  function the *chunk* calls, not behind one the handler calls at
  registration time.
- Static **data** only the chunk's code reads leaves `main.wasm` with it in a
  release build (see [[lazy-loading]]; `--no-data-prune` keeps it in main).
- Register only the SDKs you actually render. An unused `register` line costs
  its handler's whole reachable graph in the main bundle — and now that
  registration is explicit everywhere, that list is entirely under your
  control.

### There are no `prim-*` features

The `prim-*` cargo features (on `runtime-core`, the backends, and `idea-ui`)
and `idealyst build --web --primitives=…` no longer exist. Drop any
`features = ["prim-…"]` entry (cargo rejects the manifest otherwise) and any
`--primitives` flag (the CLI rejects it with a pointer to the manifest key below);
nothing in your source changes, and the component set is unconditional.

The levers for a smaller bundle are **what you register** — see "Register only
the SDKs you actually render" above — and, for the builtin primitives, the
app manifest's primitive set:

```toml
[package.metadata.idealyst.app]
primitives = ["view", "text", "button"]   # or the `core` / `all` presets
```

`idealyst::entry!` reads it and declares a `BuiltinSet`
(`crates/runtime/vocabulary/src/handlers/mod.rs`), so unlisted primitives'
handlers — and the backend code only they reach — are never named at the boot
seam and drop out of the binary. Omit it to keep every builtin. Rendering a
primitive the set omits panics at mount (a component library counts:
`idea_ui::Button` needs `button`). See [[migration-0-4-0-to-0-5-0]] for the
historical `prim-*` contract.

## Device & platform integration

The OS-integration capabilities. `permissions` is the shared runtime-grant
substrate: any capability that prompts the user (`notifications`, `location`,
and the media SDKs `camera` / `microphone`) goes through it rather than
re-implementing an OS prompt. Each capability SDK declares its own build-time
permission requirement (`[package.metadata.idealyst] capabilities = [...]`); the
app supplies the reason string.

| Crate | What it gives you |
|---|---|
| **`permissions`** | Cross-platform **runtime permission** requests — the shared grant substrate. `permissions::request(Permission)` / `status(Permission)` → a uniform `PermissionStatus`. Other SDKs depend on this instead of re-implementing a grant flow. Robot tests fake the answer: `register_robot_controls()` → `permissions.set` / `.clear` / `.requests` ([[testing]]). |
| **`biometrics`** | Cross-platform biometric authentication ("prove the device owner is present"). |
| **`nfc`** | Read and write NFC tags: `NfcSession::begin` → `next_tag().await` → `Tag::read_ndef` / `write_ndef` / `transceive`, with a pure-Rust NDEF codec. Core NFC (iOS), reader mode (Android), Web NFC (Chrome Android), PC/SC USB readers on desktop. iOS reason under `app.permissions.nfc`; ISO 7816 AIDs under `[package.metadata.idealyst.app.nfc]`. |
| **`notifications`** | Local + scheduled notifications and the raw device push token. Authorization goes through `permissions`; server-side push delivery is the app's job. Robot tests: `register_robot_controls()` → `notifications.log` / `.clear_log` ([[testing]]). |
| **`location`** | Device geolocation — one-shot `current()` + continuous `watch()` yielding a `Position` (its `timestamp_ms` says how old). Permission grant goes through `permissions`; Location off for the device is `LocationError::ServicesOff`. Background use is the app's opt-in: `capabilities = ["location_background"]` in its own `[package.metadata.idealyst]`. Robot tests fake the fix: `register_robot_controls()` → `location.set` / `.clear` ([[testing]]). |
| **`clipboard`** | System copy/paste of plain text — `clipboard::set_text` / `text`. |
| **`share`** | The system share sheet (outbound) — hand text/url/files to another app. The inverse of `file-picker`. |
| **`deep-link`** | Inbound links (custom scheme / universal / App Link). The framework routes them on its own once declared under `[package.metadata.idealyst.app.links]` (see docs/deep-links.md); the SDK lets app code `on_link()` observe, `intercept()` + `route_link()` hold and replay, and read `initial_link()`. Plus the live address on web: `current_url()`, `replace_url(url)` (rewrite without navigating), `origin()`; `None` / no-op on native. |
| **`connectivity`** | Network reachability — `current()` snapshot + `watch()` of online/offline and coarse transport (wifi/cellular/ethernet). Robot tests: `register_robot_controls()` → `connectivity.set` / `.clear` ([[testing]]). |
| **`keep-awake`** | Keep the **display on**, at its normal brightness, while the app needs it (a kiosk, a recipe, a dashboard). `keep_screen_on()` → a guard, counted; `use_keep_screen_on(rx!(…))` holds while the condition is true and the component is mounted. No effect while the app is off screen, and no permission on any platform. `is_supported()` is false where there is nothing to ask. |
| **`url-opener`** | The OS service behind `open_url`: `open(url)` hands a URL to the system's default handler (NSWorkspace, UIApplication, an `ACTION_VIEW` intent, `ShellExecuteW`, `xdg-open`, a `noopener` new tab on web); `is_supported()`. Backends and GPU shells call it; **apps call `open_url` / `open_url_in_place`**, which also honour a test's capture of external opens. |
| **`haptics`** | Tactile feedback — `impact` / `notify` / `selection`. Fire-and-forget, best-effort. |
| **`datetime`** | The current date and time — `now_utc()`, `local_offset_at(t)` (DST-correct), `local_offset()`, `local_timezone()` (IANA name). Feature `chrono`: `now_chrono_utc()` / `now_chrono_local()` replace chrono's `Utc::now()` / `Local::now()`, which need chrono's `wasmbind` on web (wasm-bindgen in the app) and panic without it. Works without a mounted backend; `with_clock(FixedClock::new(t), ..)` fakes time in tests. |
| **`audio`** | Sound playback — `load(AudioSource)` → a `Sound` you `play()`, with a controllable `Playback`. The playback peer of the capture SDKs. |
| **`dnd`** | Cross-platform **in-app** drag and drop — `DragContext<T>` + `Draggable<T>` + `Droppable<T>`. Both sides must `.bind(Ref<ViewHandle>)` (targets are hit-tested in window space), and `dnd::drag_layer(&ctx)` must be mounted **once as the last child of the app root** — a fullscreen overlay/portal instead swallows the pointerup and leaves the drag stuck. Cross-application drag and HTML5 `DataTransfer` are a documented, unimplemented seam. Auto-scroll, reorder animation and multi-select are left to you. |
| **`gesture`** | Gesture **arbitration** — drive several `runtime_shared` recognizers against one view's single `on_touch` slot: add order = priority, `require_to_fail(dependent, prerequisite)` (UIKit's `require(toFail:)`), `allow_simultaneous(a, b)`. `handler()` consumes the group and owns that slot, so any other `on_touch` on the view replaces it. It ships **no recognizers of its own** — a single unconflicted gesture wants `pan` / `zoom` or the raw recognizer instead. |
| **`auto-update`** | Desktop self-update for **directly-distributed** apps (Developer ID `.dmg` via Sparkle, `.msix`, `.AppImage` via zsync). A no-op resolving to `UpdateState::Unsupported` on iOS, web and store builds — check `InstallKind` and hide the UI. One `Updater` handle with a `Signal<UpdateState>` you bind once. **TLS is not the trust anchor**: every manifest entry is Ed25519-signed over `(version|build|url|sha256)` against a key baked in at build time, and the artifact digest must match — you must set up signing keys and a signed manifest. |
| **`offload`** | Run a CPU-heavy fn **off the main thread** from one call site: `#[offload::job] fn f(req) -> Out` + `offload::run(offload::handle!(f), &req).await`. Web runs the job in a real Web Worker that instantiates the same app wasm (no second build, **no `SharedArrayBuffer`** so no COOP/COEP headers, no wasm-bindgen); native uses a `std::thread`. No extra dependencies for the crate that defines a job. Job args/returns must be serde types; a job that panics resolves to `Err(OffloadError::Canceled)` on every platform. |

## How they relate to the catalog

- An SDK that ships `#[component]`s (like `idea-ui`) surfaces those components
  through `list(kind: "component")` / `describe(kind: "component")` **once it's a dependency of
  the build the catalog is extracted from**.
- An SDK that exposes free functions / scene-registry primitives (like
  `net`, `storage`, `webview`) is documented here and in its own crate docs —
  read the crate's `lib.rs` module docs for the full API.

When you're unsure which crate provides a capability, this list is the map:
networking → `net`, persistence → `storage` / `credentials` / `files`,
server relay → `server`, camera/mic/recording → the media crates.

## Calling async APIs from UI code

Several SDK surfaces (`storage`, `net`, …) are `async`. UI handlers and
component bodies are synchronous — bridge with `idealyst::spawn_then`:
IO in the future, every signal read and write in the callback.

```rust
use idealyst::spawn_then;

let items = signal(Vec::new());
spawn_then(
    async move {
        let store = storage::platform_storage("my-app");
        store.get("items").await
    },
    move |saved| {
        if let Ok(Some(saved)) = saved {
            items.set(parse(saved));
        }
    },
);
```

**Do not write signals inside the future.** Every `.await` is a flush
boundary, so the component can be torn down between two adjacent lines of
one async block; a signal write in the resumed continuation lands on a
freed slot and aborts with `idealyst[stale-signal-handle]`. `spawn_then`'s
callback runs inside a turn or not at all, so the update is atomic and
reads are safe too. The in-flight IO still completes — only its result is
discarded — so a save is never abandoned mid-write. The
`signal-across-await` lint flags the raw form.

`spawn_then` is for one-off actions from a handler. Data a screen shows,
keyed on state, loads in `resource(deps, |value, _| fetch(value))`, with
`.refetch()` to reload; it keeps the latest answer and drops a superseded
request, which an `effect!` that calls `spawn_then` does not.

`idealyst::driver::spawn_detached` remains for genuinely detached work
that must outlive the component (a background upload, a storage
write-through). No `Send` bound is required, and the executor is
pre-installed by the CLI-generated app wrappers on every platform — no
setup in app code. Signal writes from the callback notify the UI exactly
like writes from a handler.

`spawn_then` and `spawn_detached` are compiled in by the framework's
`async-driver` feature, which the `idealyst` dependency always turns on, so an
app needs no feature line for them.
