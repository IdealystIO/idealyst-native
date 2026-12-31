//! Hand-curated registration table for [`SdkEntry`] — the opt-in crates
//! under `crates/sdk/{client,server}/*`, `crates/api/*`, and `crates/ui/*` that ship
//! outside `runtime-core`.
//!
//! Same lock pattern as `primitives.rs` / `macros.rs`: `SdkEntry` carries
//! a private `_seal: ()` so only this crate constructs one. Every entry
//! names a crate that actually exists in the workspace; the prose home
//! for the roster is the `sdks` guide (`guides/sdks.md`), and the
//! `#[server]` flow has its own [[server-functions]] guide. The drift
//! audit (`.claude/audits/mcp-catalog-drift.md`) checks this table
//! against the `crates/{sdk,api,ui}/*` directory listing, so adding or
//! renaming a crate means updating this file in the same change.
//!
//! `dep_line` is a copy-pasteable `Cargo.toml` line. We use the
//! `{ workspace = true }` form (correct inside the workspace and for
//! examples); an external project mirrors its `runtime-core` git/rev/path
//! source — the `sdks` guide spells that out.

use crate::{SdkCategory, SdkEntry, SdkKind};

macro_rules! sdk {
    ($name:literal, $cat:expr, $kind:expr, $summary:literal) => {
        sdk!($name, $cat, $kind, $summary, guide = "sdks");
    };
    // Entries whose prose home is a dedicated guide (e.g. the navigator
    // crates → `navigation`) override the default `sdks` anchor so
    // `describe` (kind `sdk`) points an agent at the guide that actually documents
    // the crate's API shape.
    ($name:literal, $cat:expr, $kind:expr, $summary:literal, guide = $guide:literal) => {
        sdk!($name, $cat, $kind, $summary, guide = $guide,
             dep = concat!($name, " = { workspace = true }"));
    };
    // Entries needing a non-default dependency line — the server-tier crates
    // are OPTIONAL deps gated behind the app's `server` feature, and the
    // default `{ workspace = true }` line would drag tokio into the wasm
    // client build.
    ($name:literal, $cat:expr, $kind:expr, $summary:literal, guide = $guide:literal, dep = $dep:expr) => {
        inventory::submit! {
            SdkEntry {
                name: $name,
                summary: $summary,
                dep_line: $dep,
                category: $cat,
                kind: $kind,
                guide: $guide,
                _seal: (),
            }
        }
    };
}

/// The dependency line for a server-tier crate: optional, enabled from the
/// app's `server` feature so the wasm/native client never compiles it.
macro_rules! server_dep {
    ($name:literal) => {
        concat!(
            $name,
            " = { workspace = true, optional = true }  # + `server` feature: server = [\"dep:",
            $name,
            "\", ...]"
        )
    };
}

// ---------------------------------------------------------------------
// Data — networking, persistence, server relay, i18n
// ---------------------------------------------------------------------

sdk!(
    "net",
    SdkCategory::Data,
    SdkKind::Api,
    "Cross-platform async networking — HTTP, WebSocket, and Server-Sent Events. `net::Client` is the HTTP entry point; the transport the server-functions layer composes. `net::WebSocket` carries text and binary frames (`WsMessage::Binary(Vec<u8>)`); after `recv()` returns None, `close_status()` reports the peer's `WsClose { code, reason }` (1000 = normal; 1005/1006 synthesized identically on every target). Use it instead of `web_sys::WebSocket`."
);
sdk!(
    "server",
    SdkCategory::Data,
    SdkKind::Api,
    "Full-stack server functions: `#[server] async fn`, `server::configure`, `server::router`, request extractors, auth guards. See the [[server-functions]] guide."
);
sdk!(
    "graphql",
    SdkCategory::Data,
    SdkKind::Api,
    "Typed GraphQL client + server-side execution. Client: `#[derive(GraphQLQuery)]` codegen over `.graphql` operation files (`graphql_client` is re-exported, so no second dependency), driven through the `GraphqlClient` + `Transport` seam — `GraphqlClient::http(url)` for any endpoint, or `graphql::graphql_transport!(AppGraphql, my_endpoint)` to ride an app-authored `#[server] async fn(GraphqlRequest) -> Result<GraphqlResponse, _>` and inherit its auth / CSRF / per-platform base URL. The crate deliberately has NO dependency on the `server` SDK (same posture as `sync`). Reactive: `use_query` / `use_mutation` wrap runtime-core's `resource` / `mutation`, so a component re-renders as results arrive. SERVER EXECUTION IS FEATURE-GATED: `execute_request` / `Schema` / `sdl` exist ONLY under the `server` cargo feature (off by default so client/wasm builds never pull async-graphql) — enable it on the server build only. SCOPE (v1): queries + mutations end to end; SUBSCRIPTIONS ARE NOT IMPLEMENTED — they are a documented extension seam (`execute_stream` + a WebSocket transport), not a shipped API."
);
sdk!(
    "storage",
    SdkCategory::Data,
    SdkKind::Api,
    "Cross-platform INSECURE key-value storage for non-sensitive app data. PREFERRED for signal-backed state: `storage::persisted_signal(namespace, key, initial) -> Signal<T>` (crate feature `reactive`) — hydrates on creation, persists on change, race-correct (a user write before the async load resolves WINS; hand-rolled load/persist wiring almost always clobbers it). Raw API: `storage::platform_storage(namespace) -> Arc<dyn Storage>` with ASYNC `get(key) -> Result<Option<String>, StorageError>` / `set` / `remove`, plus SYNCHRONOUS `get_now` / `set_now` / `remove_now` for the few values needed before first paint (a saved theme — an async read boots in the default and flips a tick later); every shipped store answers them, a custom store that would wait returns `NotSupported` — call via `idealyst::spawn_then(future, |result| { … })`, which keeps every signal write in a callback that runs inside a turn or not at all (needs runtime-core's `async-driver` feature; generated wrappers enable it). Do NOT write signals inside the future: every `.await` is a flush boundary, so an unmount mid-flight leaves the continuation writing a freed slot and the app aborts with `idealyst[stale-signal-handle]`. Backends: localStorage (web), NSUserDefaults (iOS/macOS), SharedPreferences (Android), JSON file (desktop). The `persisted_signal` recipe registers once storage is a dependency of the build. No security claims — use `credentials` for secrets. See the [[storage]] guide.",
    guide = "storage"
);
sdk!(
    "sync",
    SdkCategory::Data,
    SdkKind::Api,
    "Offline-first cache + server synchronization: download a named PARTITION of server data (`\"project:123\"`), read and mutate it offline against a reactive `Signal`, and replay a durable outbox when connectivity returns. YOU WRITE BOTH HALVES OF THE WIRE — the SDK owns persistence (on the `storage` SDK), the outbox, the sync engine, and the `pull`/`push` protocol types; the APP owns its entity type, the server bodies of `pull`/`push`, and the per-entity `Merge` policy, bridged with `sync::sync_transport!(MyTransport, Entity, pull = pull_fn, push = push_fn)`. Like `graphql`, it has NO dependency on the `server` SDK — the protocol types are the only contract. CORRECTNESS SCOPE (v1): no silent data loss, crash-safe across restarts, conflicts surfaced to the app — under a SINGLE-WRITER-PER-DEVICE assumption. It is NOT automatic multi-device convergence, real-time push, or CRDTs; those layer on top. Crash safety rests on `storage`'s single-`set` atomicity, so nothing spans two keys. Web multi-tab is coordinated with Web Locks + BroadcastChannel (`SharedPartition`). The in-memory reference `Authority<T>` server is behind the off-by-default `reference-server` feature — do not expect it in a client build."
);
sdk!(
    "credentials",
    SdkCategory::Data,
    SdkKind::Api,
    "Cross-platform SECURE storage for secrets (auth tokens, API keys) — Keychain / Keystore on device. Web errors rather than faking security."
);
sdk!(
    "files",
    SdkCategory::Data,
    SdkKind::Api,
    "Cross-platform blob/file storage for binary data — recordings, downloads."
);
sdk!(
    "file-export",
    SdkCategory::Data,
    SdkKind::Api,
    "Save a file to a user-chosen location through the platform's native save UI (no permission prompt)."
);
sdk!(
    "file-picker",
    SdkCategory::Data,
    SdkKind::Api,
    "Inverse of file-export: let the user pick local file(s) via the native picker. Yields a lazily-streamed `PickedFile` (path / open-chunk / copy_to) — never reads the whole file into RAM. Documents vs Media (dedicated mobile photo picker). The same `PickedFile` comes from a drop (`FileDropZone` + `view().on_file_drop(dz.handler())`) and a paste (`pasted_files(e)` inside a text field's `on_paste`)."
);
sdk!(
    "i18n",
    SdkCategory::Data,
    SdkKind::Api,
    "Localization / translation / multi-language — the internationalization SDK (locale, language switcher, i18n). Declare translations inline with the `i18n!` macro inside a `mod t`: `i18n::i18n! { locales: { En = \"en\" (default), Es = \"es\" } greeting(name) { En: \"Hello, {name}\", Es: \"Hola, {name}\" } }` — a missing translation or bad `{placeholder}` is a COMPILE error. Each message becomes a fn returning `LiveValue<String>`, so pass it straight to any text prop: `Typography(content = t::greeting(\"Ada\"))` / `text(t::tagline())`, or read it with `.get()` anywhere, event handlers included. Switch language live with the generated typed `t::set_locale(t::Locale::Es)` (or untyped `i18n::set_locale_code(\"es\")`) — every visible translated string re-renders in place, no manual refresh, every backend. Bundled locales compile into the binary; `(lazy)` locales fetch a JSON pack on demand (feature `lazy-fetch`). See the [[i18n]] guide.",
    guide = "i18n"
);

// ---------------------------------------------------------------------
// Server tier — crates that run ONLY in the server binary. Apps depend
// on them as OPTIONAL deps enabled by their `server` feature (the same
// feature `#[server]` compiles under), so the wasm client never pulls
// tokio/redis/sqlx. The `sdks` guide's "Server tier" section documents
// the shared-connection + configuration story.
// ---------------------------------------------------------------------

sdk!(
    "cache",
    SdkCategory::Server,
    SdkKind::Api,
    "Server-tier KV cache with TTL — centralized memory storage shared across server instances. Object-safe `Cache` trait (`get`/`set`(+TTL)/`delete`, bytes) + blanket `CacheExt::get_json`/`set_json`; backends: `MemoryCache` (always), `RedisCache` (feature `redis`). Configure at boot via `cache::configure(...)` / `configure_from_env()` (`IDEALYST_CACHE_BACKEND`=memory|redis, `IDEALYST_CACHE_URL`) or the `[cache]` section in `idealyst.toml` (idealyst-config), then read anywhere server-side via `cache::configured()` — or install as `#[ctx]` state (`server::install_state(Arc<dyn Cache>)`). `RedisCache::from_installed()` reuses the app-installed `redis::Client`, so ONE client serves cache + sessions + rate-limit + pubsub. Deliberately excludes atomic read-modify-write — rate limits/counters belong in server-kit's `LimitStore`, not get/set races.",
    guide = "sdks",
    dep = server_dep!("cache")
);
sdk!(
    "pubsub",
    SdkCategory::Server,
    SdkKind::Api,
    "Server-tier publish/subscribe — cross-instance broadcast fan-out (at-most-once, ephemeral). Typed topics: `const ROOM: pubsub::Topic<Msg> = Topic::new(\"room\")`, then `ROOM.publish(&msg).await` from any instance and `ROOM.subscribe() -> impl Stream<Item = Msg>` dropped straight into a `#[subscription]` body — the decentralized WebSocket-notification bridge (client on instance A receives events produced on B). Backends: memory (`tokio::broadcast`, default), redis (native Pub/Sub), postgres (LISTEN/NOTIFY). Configure via `pubsub::configure`/`configure_from_env` (`IDEALYST_PUBSUB_*`) or `[pubsub]` in `idealyst.toml`; `RedisBackend::from_installed()` reuses the app-installed `redis::Client`. Sibling of `jobs`: jobs delivers each message to ONE consumer, pubsub to EVERY subscriber.",
    guide = "sdks",
    dep = server_dep!("pubsub")
);
sdk!(
    "jobs",
    SdkCategory::Server,
    SdkKind::Api,
    "Server-tier background job queue — durable one-consumer work delivery with retries, backoff, and dead-lettering. `#[job]` mirrors `#[server]`: it generates `name::enqueue(args)` (builder: `.delay`/`.queue`/`.max_attempts`/`.backoff`, awaitable) everywhere, and the handler body only under your `server` feature. Handlers run in a worker: `jobs::worker().run()` (dedicated bin / `idealyst worker`) or `.spawn()` (in-process). Backends: memory (default), redis, postgres, sqs. Configure via `jobs::configure`/`configure_from_env` (`IDEALYST_JOBS_*`) or `[jobs]` in `idealyst.toml`. Sibling of `pubsub`: jobs = one consumer per message, pubsub = fan-out.",
    guide = "sdks",
    dep = server_dep!("jobs")
);
sdk!(
    "email",
    SdkCategory::Server,
    SdkKind::Api,
    "Server-tier transactional email. Fluent builder — `Email::to(..).subject(..).text(..)` — or render an idealyst `#[component]` to email-safe HTML with `.template(|| Welcome(props))` (styles inlined, tokens resolved, no wasm). `email::configure(provider)` at boot, `email::send(...).await` anywhere server-side. Providers: `MemoryProvider` (in-process capture for dev/tests, default), `SesProvider` (feature `ses`). `[email]` section in `idealyst.toml` wires it via idealyst-config.",
    guide = "sdks",
    dep = server_dep!("email")
);
sdk!(
    "idealyst-config",
    SdkCategory::Server,
    SdkKind::Api,
    "Unified boot configuration for the server-tier SDKs (jobs, pubsub, email, cache). Named connection profiles — `[connections.<name>]` (kind = aws|redis|postgres) defined ONCE in `idealyst.toml`, referenced per tool (`connection = \"main\"`) so two SDKs share one AWS account or redis endpoint by name (flat env can't express that). Files compose: base + per-tool `jobs.toml`/`pubsub.toml`/`email.toml`/`cache.toml` + `extends`, env vars as the override layer. ONE call at startup — `idealyst_config::configure_all().await?` — wires every SDK whose cargo feature is enabled (`jobs`/`pubsub`/`email`/`cache`, backends via `redis`/`postgres`/`sqs`/`ses`).",
    guide = "sdks",
    dep = server_dep!("idealyst-config")
);
sdk!(
    "server-kit",
    SdkCategory::Server,
    SdkKind::Api,
    "The conventional policy layer over the `server` crate (which itself holds no policy): ordered middleware chain (`install_middleware`/`from_fn`), `Auth<T>` principal extractor (real 401 on missing), `csrf_guard` origin allow-list, path-prefix `require` guards, `Sessions` (ticket store built ON the `cache` crate's `Cache` trait), and rate limiting (`rate_limit` + `LimitStore`: `MemoryLimitStore`/`RedisLimitStore` — the atomic counters a get/set cache can't express). Occupies `server`'s single `DispatchHook` seam. See the [[server-functions]] guide.",
    guide = "server-functions",
    dep = server_dep!("server-kit")
);
sdk!(
    "server-aws",
    SdkCategory::Server,
    SdkKind::Api,
    "Run every linked `#[server]` fn as ONE AWS Lambda. `#[tokio::main] async fn main() -> Result<(), server_aws::Error> { server::install_state(...); server_aws::run().await }` — or `server_aws::run_router(app)` to compose extra axum routes (health check, static fallback) onto `server::router()` first. It is a thin `lambda_http::run(server::router())` wrapper over the SAME dispatch core, so extractors, `#[ctx]` state, middleware, cookies, the `_batch` route, and schema-drift headers all work unchanged, and the client's existing transport posts to `<base>/_srv/<fn>` against a Function URL or API Gateway route. The router is built once at cold start and reused across warm invocations, so install pools/state/middleware BEFORE calling `run()`. STREAMING DOES NOT PORT: `#[channel]` / `#[subscription]` (WebSockets) and `#[sse]` do NOT work over plain Lambda request/response — they need an API Gateway WebSocket API and a response-streaming Function URL (`InvokeMode: RESPONSE_STREAM`) respectively, which this adapter does not provide. Always implies `server/server`; there is no client build of it, which is why it is an optional server-feature dep.",
    guide = "sdks",
    dep = server_dep!("server-aws")
);
sdk!(
    "push",
    SdkCategory::Server,
    SdkKind::Api,
    "Server-tier remote push to the token a device got from `notifications::push_token()`. `Pusher::new().web(VapidKey, contact).apple(ApnsKey, bundle_id, ApnsEnvironment).android(FcmAccount)`, then `pusher.send(&Device::Web|Apple|Android(token), &PushMessage::new(title, body).id(..).with(key, value)).await`. Web Push (VAPID, aes128gcm), APNs over HTTP/2 (.p8 key), FCM HTTP v1 (service account; the client needs `notifications-fcm`). The push shows like a local notification, so taps and buttons reach `on_response`. `PushError::Gone` means the device dropped the token: stop sending to it.",
    guide = "sdks",
    dep = server_dep!("push")
);

// ---------------------------------------------------------------------
// Media — capture, playback, drawing
// ---------------------------------------------------------------------

sdk!(
    "media-stream",
    SdkCategory::Media,
    SdkKind::Api,
    "A platform-agnostic handle to a live video source — the common abstraction camera / screen-recorder yield."
);
sdk!(
    "camera",
    SdkCategory::Media,
    SdkKind::Api,
    "Cross-platform camera capture → a `MediaStream`; list cameras with `devices()` and open one by id."
);
sdk!(
    "microphone",
    SdkCategory::Media,
    SdkKind::Api,
    "Cross-platform microphone capture → an audio stream; list inputs with `devices()` and capture from one by id."
);
sdk!(
    "denoise",
    SdkCategory::Media,
    SdkKind::Api,
    "Neural noise suppression as an `AudioStream` -> `AudioStream` transformer (DeepFilterNet 3): `Denoiser::new().process(&noisy).await?` drops between any producer and consumer (`microphone` -> `denoise` -> `media-writer`, camera audio, a decoded file). NO EMBEDDED MODEL ON WEB: `Denoiser::new()` does not even EXIST on wasm32 — it is `#[cfg]`-ed out so the multi-MB weights never enter the bundle. Fetch `DeepFilterNet3_onnx.tar.gz` yourself and call `Denoiser::with_weights(bytes)`, whose slice must be `'static` (park it in a `OnceLock<Vec<u8>>` or `Box::leak` a one-time buffer). OUTPUT IS ALWAYS 48 kHz MONO on its OWN monotonic clock, not the input's timeline — fine for standalone denoised capture, but note it when muxing against the original audio/video for lip-sync. Latency is ~30 ms (one ~10 ms hop + DeepFilterNet's ~20 ms lookahead) — fine for recording and one-way streaming, marginal for full-duplex monitoring. It is noise SUPPRESSION, not acoustic echo cancellation (no far-end reference signal). Pure-Rust inference (`tract`), so one implementation covers macOS / iOS / Android / desktop / web; only the execution context differs — a worker thread on native, inline on the main thread on wasm (no threads there)."
);
sdk!(
    "screen-recorder",
    SdkCategory::Media,
    SdkKind::Api,
    "Cross-platform screen / window recording → a `MediaStream`."
);
sdk!(
    "video-codec",
    SdkCategory::Media,
    SdkKind::Api,
    "Live video encode/decode on the platform's own codecs, realtime (no muxing, keyframes on request): `Encoder::start(&stream, EncoderConfig::realtime(), |event| ...)` emits each `EncodedFrame` of a capture `MediaStream` (`screen-recorder`, `camera`); `Decoder::new(Codec::H264)?.decode(&frame)` turns frames back into a `MediaStream` the `video` SDK plays (`decoder.stream()`). Moving the frames between them (a socket, QUIC datagrams) is the app's job. PLATFORM REALITY: the encoder is Android only (MediaCodec H.264 fed straight from the stream's `PreviewSource`, which it claims: while it encodes, that stream's other consumers get no frames — `InUse` / `NoSurface` otherwise); the decoder is web only (WebCodecs). Everything else returns `VideoCodecError::Unsupported`. `decode` returning false means the decoder needs a keyframe: ask the sender (`request_keyframe`). For playing a video FILE, use `video-decode`."
);
sdk!(
    "media-writer",
    SdkCategory::Media,
    SdkKind::Api,
    "Record live media streams to a file (mp4)."
);
sdk!(
    "video-compose",
    SdkCategory::Media,
    SdkKind::Api,
    "Real-time video compositing that emits a NEW output `MediaStream` — \"the product.\" The input stream is never modified; the ops live only on the emitted stream, which any consumer (a preview `video`, the `media-writer` recorder, WebRTC) treats like any other. `VideoPipeline::new(input).crop(|| rect).watermark(img, Corner::BottomRight, 16.0, || opacity).overlay_stream(pip, || rect).draw(|scene| ...).build()`. Every parameter is a `Fn` closure re-read EACH composited frame, so a moving watermark / live crop / dragged picture-in-picture updates without rebuilding the pipeline; call order is z-order. IT FAILS SILENTLY BY DESIGN: `build()` never errors — with no GPU adapter, or on a target whose compositor is not implemented yet, it returns a LIVE-BUT-EMPTY output stream so callers compile and run everywhere. A blank product therefore means \"no backend,\" not \"bad parameters.\" PLATFORM REALITY: macOS is the implemented, hardware-verified backend (zero-copy IOSurface in and out); web composites through a hidden Canvas2D `<canvas>` + `captureStream()` but does NOT render `.draw()` graphics; other native targets run the same path with no GPU layer compositor yet. `watermark_svg` is behind the off-by-default `svg` feature (resvg is a heavy tree); text watermarks need a caller-supplied font (no system fonts, so it works on wasm)."
);
sdk!(
    "canvas",
    SdkCategory::Media,
    SdkKind::Api,
    "Author-facing facade for the 2D-drawing SDK (GPU canvas + self-capture compositor)."
);
sdk!(
    "canvas3d",
    SdkCategory::Media,
    SdkKind::Api,
    "3D views: `{ canvas3d::Canvas3d(Canvas3dProps { draw: canvas3d::draw(|s: &mut Scene3d| { s.camera(..).light(..); s.model(&model, xf).pick_id(1); }), overlay: Some(canvas::draw(..)), handle: Some(h) }) }` — spliced as a child expression, NOT a `ui!` tag. RENDERER REQUIRED: register `canvas3d_wgpu::register` at boot (an unregistered `Canvas3dPrim` panics at mount; SSR registers `canvas3d::register_ssr`). Three layers like a game engine: `draw` is the 3D scene (glTF models via `Model::from_gltf(bytes)`, directional + ambient light, world-space `Lines` depth-tested or on top — grids/selection boxes belong HERE), `overlay` is a 2D canvas painter composited in the SAME frame (anchor with `camera.project(p, s.size())`), and interactive UI is ordinary views stacked over it. `OrbitCamera` hands out `touch_handler(&handle)` / `wheel_handler()` for the WRAPPING view's `on_touch` / `on_wheel` (drag orbit, shift-drag/two-finger pan, wheel/pinch dolly). `Canvas3dHandle::pick(x, y)` is exact CPU ray picking against `pick_id`'d models. Web: WebGPU, falling back to WebGL2 per view (all shaders are WebGL2-safe); native: Metal/Vulkan/DX12/GL. glTF loads from BYTES only (no fs/URL; an external-URI .gltf errors). ANIMATION: models keep their node hierarchy, skins and clips — `let clock = AnimationClock::new(); clock.play();` (Copy, reactive seconds, ticks only while playing) then `s.model(&m, xf).animation(&clip, clip.looped(clock.time()))`, or build a `Pose` (`Pose::rest(&m).sampled(&a, t).blend(&other, w)`, `pose.set(node, Transform)`) and `.pose(pose)`; picking and `posed_bounds` follow the pose. Morph targets (`weights` channels) are not loaded."
);
sdk!(
    "gpu-surface",
    SdkCategory::Media,
    SdkKind::Api,
    "wgpu on a `graphics` surface, on every target. An app drawing with its own wgpu pipelines calls `connect(ev, req, alpha, label).await` in `on_ready` (swapchain, GTK4's lent GL context with the in-signal present registered, or WebGPU → WebGL2 on web), renders into `target_view()`, presents with `begin_present` / `finish_present`, and calls `resize` from `on_resize`. For renderer crates, the plumbing a scene-registry renderer mounts on — adapter/device bring-up gated on `Requirements` (capabilities, never platform checks), the shared `Rgba8Unorm` frame target, a present blit that converts the frame's `FrameAlpha` (straight or premultiplied) to the surface's, `OverlayCompositor` for layering one frame target onto another, and the mount lifecycle (`mount` + `SurfaceState` natively; `WebGpuProbe::run` → `claim`, or `claim_webgl` behind the `webgl` feature, on web, rAF-paced). `headless_device` + `read_target_rgba` give GPU tests real pixels. canvas-vello and canvas3d-wgpu are built on it."
);
sdk!(
    "qr",
    SdkCategory::Media,
    SdkKind::Api,
    "QR codes: SHOW (`ui! { QrCode(data = url) }` — vector modules drawn into a `canvas`, square at the container's width unless `size = Some(px)`; every prop reactive), EXPORT (`QrMatrix::encode(..)?.to_svg(..)` — pure Rust, works server-side) and SCAN (`QrScanner` over any `MediaStream`, e.g. from `camera`; `decode_rgba8` / `decode_luma8` for stills). Features `component` / `generate` / `scan` are all on by default; a display-only app can take `default-features = false, features = [\"component\"]`. Keep a light background: most scanners can't read light-on-dark codes."
);
sdk!(
    "video",
    SdkCategory::Media,
    SdkKind::External,
    "Third-party `Video` playback primitive (a scene-registry payload). `VideoProps::on_first_frame` (an `Option<Rc<dyn Fn()>>`) fires once the current source's first frame is on screen and again after each source change — hide a placeholder with it; it runs from the scheduler, so it may write signals. REGISTRATION REQUIRED ON EVERY TARGET: call `video::register(registry)` from your `register_scene_extensions` — the scene registry has no fallback handler, so an unregistered payload PANICS at realize. See the `sdks` guide's \"Registering extension SDKs\" section."
);
sdk!(
    "video-decode",
    SdkCategory::Media,
    SdkKind::Api,
    "Decode a video file into frames — the file-decoder peer of `camera` / `screen-recorder`."
);

// ---------------------------------------------------------------------
// UI — component library + scene-registry extension primitives
// ---------------------------------------------------------------------

sdk!(
    "idea-ui",
    SdkCategory::Ui,
    SdkKind::External,
    "The cross-platform component library — `Button`, `Card`, `Field`, `Select`, etc. Its `#[component]`s surface in `list(kind: \"component\")` once linked."
);
sdk!(
    "idea-ui-mail",
    SdkCategory::Ui,
    SdkKind::External,
    "Email-safe component set — the opinion layer over the deliberately un-opinionated `backend-email` renderer: `EmailBody` (full-bleed canvas), `EmailContainer` (centered fixed-width content column), `Section`, `Heading`, `Text`, `Button` (an `external_link` call-to-action), `Divider`, `Spacer`. FOR EMAIL RENDERS, NOT SCREENS: every component builds its `StyleRules` DIRECTLY and reads no theme, so `idea-theme` tokens do NOT apply and colors are plain CSS-color strings passed as props. That is deliberate — a headless email render has no theme lifecycle and mail clients need inline styles — but it also means these components will not follow your app's theme if you drop them into a normal screen; use `idea-ui` there. Compose a template as an ordinary `#[component]` and hand it to the `email` SDK's `.template(|| Welcome(props))`, which renders it to email-safe HTML with styles inlined."
);
sdk!(
    "idea-theme",
    SdkCategory::Ui,
    SdkKind::Api,
    "Theming abstraction + extensibility for the idealyst design system."
);
sdk!(
    "idea-theme-editor",
    SdkCategory::Ui,
    SdkKind::Api,
    "A live editor for the installed idea-ui theme: `ui! { ThemeEditor(draft = ThemeDraft::from_live()) }` turns every token into a control, commits each edit immediately (the app re-tints as you type), saves/loads a flat JSON file, and exports Rust to paste into the app's theme setup. Only TOKENIZED values move — literals hard-coded in a component stylesheet are out of its reach. Opt-in crate so a dev panel never lands in an app bundle that doesn't ask for it."
);
sdk!(
    "icons-lucide",
    SdkCategory::Ui,
    SdkKind::Api,
    "Lucide icon pack — only icons you reference end up in the binary."
);
sdk!(
    "webview",
    SdkCategory::Ui,
    SdkKind::External,
    "Third-party `WebView` primitive. The canonical single-crate extension pattern. REGISTRATION REQUIRED ON EVERY TARGET: call `webview::register(registry)` from your `register_scene_extensions` — an unregistered payload PANICS at realize. See the `sdks` guide's \"Registering extension SDKs\" section."
);
sdk!(
    "maps",
    SdkCategory::Ui,
    SdkKind::External,
    "Third-party `MapView` primitive. WEB REGISTRATION REQUIRED: call `maps::register(&mut backend)` from your wasm32 `register_extensions` or it renders an unsupported-`External` placeholder (runtime, not compile-time); native self-registers. See the `sdks` guide's \"Registering External UI SDKs\" section."
);
sdk!(
    "svg",
    SdkCategory::Ui,
    SdkKind::External,
    "Third-party SVG renderer: the browser on web, a native vector walk on iOS, macOS and Android, resvg on Linux, Windows and the GPU backend. The GPU backend (render-wgpu) needs the `gpu` feature, or it renders the unsupported-`External` placeholder. WEB REGISTRATION REQUIRED: call `svg::register(&mut backend)` from your wasm32 `register_extensions` or it renders an unsupported-`External` placeholder (runtime, not compile-time); native self-registers. See the `sdks` guide's \"Registering External UI SDKs\" section."
);
sdk!(
    "markdown",
    SdkCategory::Ui,
    SdkKind::External,
    "CommonMark/GFM document primitive: `Markdown(source = text)`, headings, paragraphs, lists, quotes, code blocks, GFM tables, links (`on_link`), bare `https://…` / `http://…` / `www.…` addresses as links by GFM's autolink literal rules (`www.` goes to `http://www.…`; `http://localhost:3000` included; `autolinks = false` turns it off), code block actions (`code_block = Some(Rc::new(|info: CodeBlockInfo, block| …))` returns what goes in each code block's place: the block in a `view` with a copy button on hover; `info.code`, `info.lang`). STYLED LIKE A COMPONENT: every element is a slot of `MarkdownStyles` (`component_styles!`, written in idea theme tokens, so it follows the app's theme and light/dark switch with no props): root (gap between blocks, body text), paragraph, heading (`level` axis h1..h6), list (gap between items), list_item (marker gap, `margin_left` = indent per level), list_marker, code_block, quote, table, table_header_cell, table_cell, rule, and inline strong, emphasis, strikethrough, code_inline, link. App-wide: `MarkdownStyles::restyle(|s| { s.heading().base(|_| StyleRules { font_weight: Some(FontWeight::SemiBold), .. }); })` at boot; per instance: `styles = MarkdownSlotStyles::default().heading(rules)`. A block's margins add to the root gap. `line_height = Some(1.5)` is a multiple of each element's font size. REGISTRATION REQUIRED: pass `markdown::register` at the boot seam (`register_scene_extensions`); an unregistered payload panics at realize."
);
sdk!(
    "codeblock",
    SdkCategory::Ui,
    SdkKind::External,
    "Two code surfaces. `code_block(spans)` is the read-only colored-text panel. `code_editor(value_signal, on_change)` is the EDITABLE one: an editor whose syntax highlighting and underlines come from author-supplied BYTE RANGES — `.decorate(|text| Vec<Decoration>)` for a synchronous tokenizer, `.decorations(read_signal)` for async diagnostics — so the primitive never parses anything and works for any language. Decorations overlap and layer field-by-field, which is how a red `Underline` sits on a syntax-colored token without clearing its color; stale/mid-character ranges clamp rather than panic. Font/size/line-height/padding are `.font()`/`.line_height()`/`.padding()` METRICS, not `.with_style()` — styling one of its two layers and not the other is the drift it exists to prevent. It is code-mode by default (no soft wrap) and does not scroll internally: put it in a `scroll_view`. For a short expression buffer in a fixed-width column (a formula, a filter) call `.soft_wrap(true)` — both layers then wrap under the same rules and the box grows downward. WEB REGISTRATION REQUIRED: call `codeblock::register(&mut backend)` from your wasm32 `register_extensions` (and the SSR bootstrap, so first paint matches) or it renders an unsupported-`External` placeholder (runtime, not compile-time); native self-registers. See the `sdks` guide's \"Registering External UI SDKs\" section."
);
sdk!(
    "rich-text",
    SdkCategory::Ui,
    SdkKind::External,
    "Editable text with INLINE OBJECTS: `rich_text_editor(value_signal, on_change).objects(|text| Vec<InlineObject>)`. An `InlineObject { range, label, style }` is a BYTE RANGE of the text drawn as a chip reading `label` (`{heading.drift_width}` shows as `Heading › Drift width`) and edited as ONE UNIT: the caret never lands inside it, arrows step over it, Backspace/Delete remove all of it, a selection takes it whole, and copy/cut put the underlying text on the clipboard so a paste makes the same chip. The value keeps the source text; only the drawing differs. Objects come FROM THE TEXT, like `code_editor` decorations: the producer runs on the current text, so typing `{qty}` becomes a chip once the producer says so, and nothing typed or pasted can make an object it did not (`.objects_signal(read_signal)` for an out-of-band producer; stale ranges show as plain text). `ChipStyle` carries background, color, `padding_x` and `radius`. `.on_object_press(|range| ..)` reports a press on a chip; `.on_selection_change`, `.on_key_down` (return `KeyOutcome::PreventDefault` to keep Enter out), `.placeholder`, `.min_rows`, `.with_style`. `.bind(Ref<TextAreaHandle>)` gives `text_area`'s handle with SOURCE byte ranges: `selection()`, `replace_range()`, `caret_anchor()` (a typeahead at the caret). UNDO IS THE EDITOR'S: it keeps its own history in source terms (typing groups into words; a paste, cut, `replace_range` or deleted chip is one step; an app write to the value is a step) and takes Cmd/Ctrl+Z, Shift+Cmd/Ctrl+Z and Ctrl+Y for it, because the native widget's history records display edits its redraws invalidate. `.bind_history(Ref<History>)` / `.on_history(..)` give `undo()`, `redo()`, reactive `can_undo()` / `can_redo()` for toolbar buttons, and `clear()` for when the app loads a different document into the same editor. MARKDOWN MODE: `.markdown()` makes the value Markdown, edited WYSIWYG — bold shows bold with its `**` hidden, `- ` a bullet, `# ` a heading, `> ` a quote bar, `- [ ] ` a checkbox a press ticks, links show their text. The value stays the text byte for byte: an edit changes only the bytes it touches, never reformats the rest, and Markdown it does not style (tables, images, HTML, footnotes) shows and stays as written, so an agent editing the same text over an API is not fought. Keys: Cmd/Ctrl+B / I / Shift+X / E (bold, italic, strike, code), Cmd/Ctrl+K calls `.on_link_request(|current: Option<String>| ..)` for the app's link UI; Enter continues a list or quote (ends it on an empty item), Backspace at a block's start removes its bullet/heading/quote level, Tab / Shift+Tab indent list items; typing `# `, `- `, `1. `, `> `, `[ ] ` at a line start starts that block. `.bind_formatting(Ref<Formatting>)` gives a toolbar `toggle(Mark::Bold)`, `set_block(Block::Heading(2) | Bullet | Numbered | Task{..} | Code | Paragraph)` (setting the type a line has toggles it off), `toggle_quote()`, `link(Some(url) | None)`, `indent()`, `outdent()`, `toggle_task()` and reactive `format()` (`Format { bold, italic, strike, code, link, block, quoted }`); `.on_format(|f| ..)` reports it too. Pasted HTML becomes Markdown (`rich_text::html::html_to_markdown`): every paste on the web, Cmd/Ctrl+V natively (an Edit-menu paste inserts plain text). Also `.max_rows(n)`, `.autofocus()`, `.on_focus_change(|focused| ..)`. The editor counts as a text entry: `text_entry_focused()` is true while it has focus, so app shortcuts on bare keys stand down while it is typed in. Use `codeblock::code_editor` instead when every drawn glyph is a glyph of the buffer. Native per platform: `contenteditable` (web), `NSTextAttachment` (macOS, iOS), `ReplacementSpan` (Android), GTK child anchors (Linux). Windows and the drawn backends fall back to a plain text area that shows each chip as a U+FFFC. REGISTRATION REQUIRED: pass `rich_text::register` at the boot seam (`register_scene_extensions`)."
);
sdk!(
    "pdf",
    SdkCategory::Ui,
    SdkKind::External,
    "Render PDF pages as an element — `hayro` interprets the document and this crate bridges every drawing instruction into a renderer-agnostic `canvas_core::Scene` (text becomes GPU glyph runs, vectors Fill/Stroke, images Image). CANVAS RENDERER REQUIRED: a PDF *is* a canvas scene, so there is NOTHING to register on the scene registry, but nothing paints unless the app installs a canvas renderer at boot — `canvas_vello::register` (GPU) or `canvas_native::register` (CPU fallback) — exactly the contract `charts` has. On render-wgpu call `canvas_vello::register` last. It selects the host drawer automatically. `canvas_native::register` alone gives a placeholder there. NOT A `ui!` TAG: it is the fn-call form only, spliced as a child expression — `{ pdf::Pdf(pdf::PdfView { bytes, page, width }) }` (height follows the page aspect ratio; the page is interpreted ONCE at build) or `{ pdf::PdfReactive(move || bytes_signal.get(), page, w, h) }` for a document loaded at runtime, which fits the page into a `w x h` box and re-interprets only when the `Rc<Vec<u8>>` identity changes. `w`/`h` take an `f32` or a live source (`Signal<f32>`, `rx!(..)`): ZOOM BY CHANGING THE SIGNAL, never by rebuilding the element — the same canvas resizes in place and keeps its last frame until the page repaints, while a rebuilt element is a fresh canvas that shows nothing for tens of milliseconds and re-parses the document. `.on_painted(|p: pdf::PdfPainted| ..)` reports each paint into a new box (document change or resize) with the box size and scale. DEGRADES SILENTLY: a corrupt or ENCRYPTED document renders an empty element and logs at `warn` rather than panicking — hayro does not support encrypted PDFs. Known approximations, reported per render in `Warnings` rather than dropped: pattern/shading fills (gradients, tiling) draw as nothing, soft masks are ignored, blend modes outside {Normal, Multiply, Screen} downgrade to Normal, dashed strokes render solid. Standard-14 fallback fonts and the predefined CJK cmaps are bundled, so non-embedded standard fonts still render."
);
sdk!(
    "table",
    SdkCategory::Ui,
    SdkKind::External,
    "Cross-platform table — a real `<table>` on web, shared-track CSS-grid on native. REGISTRATION REQUIRED on every target: call `table::register(&mut registry)` from your `register_scene_extensions`, or the payload panics at realize (the scene registry has no fallback handler — a missed registration fails loud, it does not render a placeholder). To ship the web handlers in a lazy chunk instead, call `table::defer(&mut registry)` at boot and `table::register_from_chunk::<MyBackend>()` from inside a `#[component(lazy)]` body. Before hand-rolling a grid from `view`/`text`, reach for this SDK. See the `sdks` and `sdk-components` guides."
);
sdk!(
    "charts",
    SdkCategory::Ui,
    SdkKind::External,
    "Reactive charting: `Chart` (line / smooth / stepped / area / bar / stacked / scatter / heatmap), `PieChart` (pie / donut), `RadialChart` (radial bars / gauges). Ordinary `#[component]`s — no scene-registry payload, so nothing to register for the components themselves. CANVAS RENDERER REQUIRED: a chart is a canvas AUTHOR and installs none, so call `canvas_native::register` (Canvas2D on web, CoreGraphics on macOS) or `canvas_vello::register` at boot, exactly as any other canvas consumer does — without one the marks never paint and the chart looks blank. On render-wgpu call `canvas_vello::register` last. It selects the host drawer automatically. `canvas_native::register` alone gives a placeholder there. SIZING: the chart fills its container, so that container must have a resolvable height (a fixed height, or `flex_grow` inside a parent that has one) — a chart in a purely auto-height column has no height to take. NO BUILT-IN TOOLTIP by design: `on_hover` is the whole hover mechanism and the app renders its own surface outside the chart\'s tree; `ChartHover` carries a `PointerFrame` (pointer in plot-local AND window space, plus the plot\'s viewport rect) and each `HitResult` carries its anchor `position` and its drawn `MarkBounds`, which is everything a cursor-following, snap-to-mark, or pinned-axis placement needs. Companion crate `charts-core` is renderer-agnostic (spec + rect -> marks, label placements, hit index) and depends on no runtime crate. See the [[charts]] guide.",
    guide = "charts"
);
sdk!(
    "form",
    SdkCategory::Ui,
    SdkKind::External,
    "Third-party `Form` container SDK (a scene-registry payload). Author it as a first-class tag: `ui! { Form(on_submit = Some(cb)) { text_input(value = name) button(label = \"Save\", on_click = cb) } }` — the `on_submit` closure reads your field signals (NOT DOM FormData); share the same `Rc` with your submit button so one action covers every backend. WEB: on web `Form` renders a real `<form>` (free Enter-to-submit, autofill); elsewhere it is a passthrough container (submission is fired by your submit button). Call `form::register(registry)` from your `register_scene_extensions` on EVERY target — an unregistered payload PANICS at realize. Need imperative `.submit()`? Use the fn-call form `form(props).bind(ref)` — the `ui!` tag form drops the handle."
);
sdk!(
    "virtualized",
    SdkCategory::Ui,
    SdkKind::Api,
    "Virtualized-collection constructors over the framework's builtin `flat_list` / virtualizer windowing engine: `list(data, key, size, render)`, `grid(.., columns)`, and `responsive_grid(.., min_item_cross)` — the latter derives its lane count from the measured container width like CSS `repeat(auto-fill, minmax(min, 1fr))`, so a resize or rotation re-lanes it. NOTHING TO REGISTER: the recycling engine is a framework PRIMITIVE (it needs UICollectionView / RecyclerView / NSCollectionView, which cannot be composed from `view`/`scroll_view`), and this crate is only the opinion layer above it — no scene-registry payload, no boot call. Each constructor returns the SAME `GlueFlatList` builder the primitive does, so `.axis(Axis::Horizontal)`, `.gap(n)`, `.spacing(main, cross)`, `.overscan(f)`, and `.bind(ref)` (for `scroll_to_index`) still chain. A list is just a one-lane grid — the constructors differ only in the preset lane count, not the engine, and `grid(.., 1)` degrades to a list. Deliberately data- and style-agnostic: you supply `Signal<Vec<T>>` + key + item-size + render closures, and it has NO styling, headers, or selection model — that is higher-level policy (the `table` SDK can sit on top). Reach for this before hand-rolling windowing over `scroll_view`."
);
sdk!(
    "pull-refresh",
    SdkCategory::Ui,
    SdkKind::External,
    "Native pull-to-refresh around one scrolling child: `Refreshable(refreshing = loading, on_refresh = reload, tint = Some(color)) { flat_list(..) }`. iOS attaches a `UIRefreshControl` to the first vertical `UIScrollView` in the child (the child itself first; text views and sideways scrollers skipped); Android wraps the child in androidx `SwipeRefreshLayout`; every other backend renders the child unchanged. The wrapper is layout-transparent, so the child keeps its own layout. Set `refreshing` true inside `on_refresh` and false when done — a pull the app leaves at false ends the spinner at once. `on_refresh` is `Rc<dyn Fn()>`; work that outlives it needs `after_ms_detached` or a task, since scoped timers are no-ops in an event handler. REGISTRATION REQUIRED: `pull_refresh::register(registry)` in `register_scene_extensions`, or realize panics on the unregistered payload."
);
sdk!(
    "toolbar",
    SdkCategory::Ui,
    SdkKind::External,
    "Desktop window toolbar: `Toolbar(ToolbarProps { items: Box::new(move || vec![ToolbarItem::button(\"Save\").icon(\"square.and.arrow.down\").on_click(..).into(), ToolbarItem::flexible_space()]), visible: true })`. The `items` closure is reactive. macOS: an `NSToolbar` on the main window; Windows: a Common-Controls toolbar docked at the top of the client area (the in-tree view takes its height, so mount it first in the root column); GTK4: a `GtkHeaderBar` titlebar. Works on the native desktop hosts and the GPU host alike; with no main window (phones, web) it is an empty view. Clicks flush on their own. `.bind(Ref<ToolbarHandle>)` for `set_visible`. REGISTRATION REQUIRED: `toolbar::register(registry)` in `register_scene_extensions`, or realize panics on the unregistered payload."
);
sdk!(
    "menu",
    SdkCategory::Ui,
    SdkKind::Api,
    "The application menu bar (desktop): `menu::install(MenuBarSpec { menus: vec![Menu::new(\"File\").items(vec![MenuItem::command(\"New\").shortcut(Shortcut::cmd('n')).on_click(..).into(), MenuItem::separator()])] })`, a plain call (no registration). `install_reactive(|| spec)` rebuilds it when signals the closure reads change. macOS: `NSApp.mainMenu`; Windows: the main window's `HMENU`; GTK4: a `PopoverMenuBar` on the main window; iOS: `UIMenuBuilder`. Works on the native desktop hosts and the GPU host alike; a no-op without a main window. Clicks flush on their own."
);

// ---------------------------------------------------------------------
// Navigation — render navigators (`Element::Navigator`)
// ---------------------------------------------------------------------

// The two navigator SDK crates that exist today: `stack-navigator` (push/pop
// depth) and `swap-navigator` (flat Select). Tab and drawer experiences are
// author layouts over the swap model with idea-ui-nav chrome (AppShell /
// TabBar / Drawer) — there is no separate tab-/drawer-navigator crate, so no
// entry (the drift audit checks this table against the crate listing).
sdk!(
    "stack-navigator",
    SdkCategory::Ui,
    SdkKind::Api,
    "Push/pop stack navigator with native screen transitions and a back stack. Fluent BUILDER, not a `ui!` tag: `StackNavigator::new(&ROOT).screen(ROUTE, |params| Screen::new(...).title(...)).layout(|nav| ...).bind(nav_ref)` with `const ROOT: Route<()> = Route::<()>::new(\"home\", \"/\")` route consts (typed params via `Route<P>` + `RouteParams`). Import BOTH extension traits — `use stack_navigator::{StackBuilder, StackScreenExt, ...}` — or `.screen(...)`/`.title(...)` won't resolve. Compile-checked `stack_two_screens` recipe registers once this crate is a dependency. See the [[navigation]] guide.",
    guide = "navigation"
);
sdk!(
    "swap-navigator",
    SdkCategory::Ui,
    SdkKind::Api,
    "Tabs and drawers: this is the tab-bar / drawer / bottom-nav / screen-switcher SDK — there is NO separate tab- or drawer-navigator crate. A flat screen-swap navigator (the Select model) — one visible screen, no back stack — is the substrate; the tab bar / drawer is author layout wrapping the navigator's `{ nav.outlet }` with idea-ui-nav's `TabBar` / `Drawer` / `AppShell`, wired to `nav.active_route` + `nav.on_select`. Same builder shape as the stack: `SwapNavigator::new(&HOME).screen(HOME, |_| Screen::new(...)).screen(SEARCH, ...).layout(|nav| ui!{ view { { nav.outlet } TabBar(items = vec![TabItem::new(\"home\", \"Home\")], active_route = nav.active_route, on_select = nav.on_select) } }).bind(nav_ref)`; import the `SwapBuilder` extension trait (`use swap_navigator::{SwapBuilder, SwapHandle, SwapNavigator};`) or `.screen(...)` won't resolve. `swap_three_screens_tab_bar` recipe registers once this crate is a dependency. See the [[navigation]] guide.",
    guide = "navigation"
);
sdk!(
    "idea-ui-nav",
    SdkCategory::Ui,
    SdkKind::External,
    "Themed navigation CHROME for the two navigators: `AppShell` (responsive pinned-sidebar <-> drawer, plus `sidebar_pinned`), `TabBar` (+ `TabItem`, and `TabIndicator` re-exported from idea-ui), `Drawer` (+ `DrawerSide`), and `StackHeader`. IT DOES NOT NAVIGATE: under the outlet model a navigator owns only its single `{ nav.outlet }` and everything wrapping it is ordinary author layout — these components ARE that layout, and they only do anything once you wire them to the context the navigator's `.layout(|nav| ...)` closure hands you (`active_route = nav.active_route`, `on_select = nav.on_select`). This is why there is NO tab- or drawer-navigator crate: a tab bar is `swap-navigator` + this crate's `TabBar`; a drawer is `swap-navigator` + `Drawer`/`AppShell`. Built on the same `idea-theme` as `idea-ui` and piggybacks on its `Tabs` strip rather than reimplementing chrome. Features mirror idea-ui: `docs` (reflective doc-control panels) and `robot` (turns on the runtime's robot bridge; a component's `test_id` is forwarded to its interactive primitive whether or not the feature is on). See the [[navigation]] guide.",
    guide = "navigation"
);
sdk!(
    "idea-ui-layout",
    SdkCategory::Ui,
    SdkKind::External,
    "Responsive SCREEN LAYOUTS over idea-ui: a screen picks a layout and hands it content, and the layout draws the phone, tablet and desktop form, so a screen never reads the breakpoint. `AppFrame` (sidebar pinned on a desktop, a drawer below it; `FrameSurface::Flat` or `Raised`; collapses to an icon rail via `SidebarState` + `SidebarItem` + `SidebarToggle`), `Page` (`PageVariant::Content` scrolls, `Table` bounds a table that owns the scroller, `Blank` decides nothing) with `PageHeader` (slots: `leading`, `nav`, `title`, `menu`, `status`, `trailing`, `actions`; verbs collapse on a phone) and `Toolbar` (`start` / `end` / `below`, with `ToolbarTabs`, `ToolbarSearch`, `ToolbarButton`), `SplitView` (`SplitMode::Nav` / `Detail` / `Inspector`), `Flow`, the blocks (`Section`, `FieldGrid`, `LabelValue`, `StatGrid`, `ActionBar`, `ListStates`, `BottomInset`), and overlays that become bottom sheets on a phone (`ActionMenu`, `AdaptivePopover`, `Dialog`) plus `DrillSheet` (a sheet of one height whose rows push panes). The page gutter is the crate's own `LayoutTheme` tokens. It wraps idea-ui-nav's `AppShell`; it does not navigate. Nothing to register. See the [[layouts]] guide.",
    guide = "layouts"
);

// ---------------------------------------------------------------------
// Device — input gestures + device capabilities
// ---------------------------------------------------------------------

sdk!(
    "pan",
    SdkCategory::Device,
    SdkKind::Api,
    "Pan-gesture SDK — a reactive value handle tracking drag offset for author-level pan interactions."
);
sdk!(
    "zoom",
    SdkCategory::Device,
    SdkKind::Api,
    "Zoom-gesture SDK — reactive scale from a pinch recognizer (touch) plus a wheel/magnify channel (web `wheel`+ctrlKey / macOS `magnify:`)."
);
sdk!(
    "gesture",
    SdkCategory::Device,
    SdkKind::Api,
    "Gesture ARBITRATION — drive several recognizers against ONE view's single `on_touch` slot and resolve the conflicts that slot alone cannot: `GestureGroup::add` (add order = priority), `require_to_fail(dependent, prerequisite)` (UIKit's `require(toFail:)` — the tap that waits to see the pan fail so a drag never also selects), and `allow_simultaneous(a, b)` (pan + pinch together). Then `view(...).on_touch(g.handler())`. IT OWNS THE SLOT: `handler()` CONSUMES the group and produces the one `TouchHandler` for that view, so installing any other `on_touch` on the same view replaces the whole arbiter. IT SHIPS NO RECOGNIZERS — the FSMs come from the substrate (`runtime_shared::touch`: `TapRecognizer`, `PanRecognizer`, ... or your own `Recognizer` impl); if you have a single gesture with nothing to arbitrate, use `pan` / `zoom` or the raw recognizer directly and skip this crate. Recognizers are driven in dependency order within each event, so a prerequisite that fails on that same event has already failed by the time its dependent runs — no event replay. A cancelled loser was still `Possible` and has emitted nothing, which is why exclusivity is side-effect-free."
);
sdk!(
    "dnd",
    SdkCategory::Device,
    SdkKind::Api,
    "Cross-platform IN-APP drag and drop — reorderable lists, kanban columns, sortable grids, drag-into-trash. Three handles: a shared `DragContext<T>` (clone it into every participant; `T` is your payload type), `Draggable<T>` (`.on_release(|DropOutcome|)`, installed with `.on_touch(card.handler())`), and `Droppable<T>` (reactive `.is_over()`, `.on_drop(|payload|)`). BOTH SIDES MUST `.bind(Ref<ViewHandle>)`: drop targets are hit-tested in WINDOW space via `absolute_frame()`, so an unbound participant is simply invisible to the drag. MOUNT `dnd::drag_layer(&ctx)` ONCE, as (or near) the LAST child of your app root, or the drag ghost never appears — and do NOT substitute a fullscreen overlay/portal: its viewport-covering root swallows the pointermove/pointerup the drag depends on, leaving a permanently stuck drag that looks like a freeze. IN-APP ONLY: cross-application drag (out to Finder, accepting a drop from another app) and the browser's native HTML5 `DataTransfer` are a documented, NOT-YET-IMPLEMENTED seam (`dnd::native`). Auto-scrolling near a list edge, reorder animations, and multi-select drag are deliberately left as policy — build them on `DragContext::dragging` / `Droppable::is_over`, the way `pan` leaves momentum to the caller. Pure Rust on the same `Recognizer` FSM as `pan`, so no per-platform code. Compile-checked recipes register once this crate is a dependency."
);
sdk!(
    "offload",
    SdkCategory::Device,
    SdkKind::Api,
    "Run a CPU-heavy function OFF the main thread from one platform-agnostic call site: declare `#[offload::job] fn rasterize(req: Req) -> Out { ... }` (a free fn) and call `offload::run(offload::handle!(rasterize), &req).await?`. On web it runs in a real Web Worker that instantiates the SAME app wasm through the framework's own glue (no second build artifact, no wasm-bindgen) with NO `SharedArrayBuffer` — so no COOP/COEP cross-origin-isolation headers are needed and embedding keeps working; the job crosses as a function-table index and its argument/result as postcard bytes. On native it runs on a `std::thread` with a oneshot delivering the result back to the `.await`. The crate that defines a job needs no extra dependencies — `#[offload::job]` is a marker; call sites only ever name `offload`. Job argument and return types must be `serde::Serialize + Deserialize` — the web backend ships them across the worker boundary, native clones them. A job that panics (or a worker that traps or fails to load) resolves to `Err(OffloadError::Canceled)` with the cause logged, never a hung future."
);
sdk!(
    "nfc",
    SdkCategory::Device,
    SdkKind::Api,
    "Read and write NFC tags. `NfcSession::begin(SessionOptions::prompt(\"…\"))?` opens a reader session (the iOS scan sheet), `session.next_tag().await?` waits for a tap, then `tag.read_ndef()` (`Ok(None)` = not NDEF formatted), `tag.write_ndef(&NdefMessage)` or `tag.transceive(&apdu)`. `session.close()` ends it and resolves a pending `next_tag` with `Cancelled`; one session at a time (`Busy`). `NdefRecord::text` / `uri` / `mime` / `external` build records, `as_text` / `as_uri` read them; the codec is pure Rust. Backends: Core NFC (iOS), reader mode (Android, foreground only), Web NFC (Chrome Android, NDEF only, no `transceive`), PC/SC USB readers (macOS / Windows; Linux behind `linux-pcsc`). Depending on the crate adds the platform permission/entitlement; write the iOS reason under `[package.metadata.idealyst.app.permissions] nfc = \"…\"`, and list ISO 7816 AIDs iOS should report under `[package.metadata.idealyst.app.nfc] iso7816_aids = [...]`."
);
sdk!(
    "biometrics",
    SdkCategory::Device,
    SdkKind::Api,
    "Cross-platform biometric authentication — prove the device owner is present."
);

// ---------------------------------------------------------------------
// Device — Tier 1 platform-integration capabilities. `permissions` is the
// shared runtime-grant substrate the prompting ones (notifications,
// location, camera, microphone) delegate to.
// ---------------------------------------------------------------------

sdk!(
    "permissions",
    SdkCategory::Device,
    SdkKind::Api,
    "Cross-platform runtime permission requests — the shared grant substrate. `permissions::request(Permission)` / `status(Permission)` returning a uniform `PermissionStatus`. Capability SDKs that prompt the user depend on this instead of re-implementing an OS grant flow. Robot tests: `permissions::register_robot_controls()` adds `permissions.set {permission, status}` / `permissions.clear` / `permissions.requests`, so a test assumes an answer instead of meeting a dialog (see the `testing` guide)."
);
sdk!(
    "notifications",
    SdkCategory::Device,
    SdkKind::Api,
    "Local + scheduled notifications and the raw device push token. `notify`/`schedule`/`cancel`; authorization goes through `permissions`. The server sends remote pushes to that token with the `push` crate; Android also needs `notifications-fcm`. Robot tests: `notifications::register_robot_controls()` adds `notifications.log` (what the app posted) / `notifications.clear_log` (see the `testing` guide)."
);
sdk!(
    "notifications-fcm",
    SdkCategory::Device,
    SdkKind::Api,
    "Android remote push for `notifications`, through Firebase Cloud Messaging. No Rust API: add the dependency and `notifications::push_token()` returns an FCM token on Android, and pushes from the `push` server crate are shown like local notifications (same id, payload, buttons, `on_response`). Fill the Firebase config strings from the app's google-services.json under `[package.metadata.idealyst.app.android.strings]`."
);
sdk!(
    "clipboard",
    SdkCategory::Device,
    SdkKind::Api,
    "System copy/paste of plain text — `clipboard::set_text` / `text` (async); `text_now()` reads at once on native targets (a backend's own paste). UIPasteboard / NSPasteboard / ClipboardManager / `navigator.clipboard`. Also reads pasted images and files: `clipboard::files()` (sync) returns `Vec<DroppedFile>`, a copied file as its path, a copied image as its bytes (copied files win; macOS `public.png`, else `public.tiff` as PNG; iOS PNG/JPEG, else `UIImage` as PNG); `has_files()` / `has_text()` detect without reading (no iOS \"Allow Paste\" prompt). macOS and iOS only; empty / false elsewhere. Every backend on an OS reads through these; apps take pasted files from a field's `on_paste` (`file_picker::pasted_files`)."
);
sdk!(
    "random",
    SdkCategory::Device,
    SdkKind::Api,
    "Random numbers, identical on every platform — `random::range(1..=6)` / `float` / `shuffle` / `choose`, a seedable xoshiro256++ `Rng` (`random::seed(n)` for reproducible runs), and `secure_bytes` / `secure_u64` from the OS entropy source for tokens and keys. Use it instead of `Math.random` / `js_sys` / `getrandom`."
);
sdk!(
    "location",
    SdkCategory::Device,
    SdkKind::Api,
    "Device geolocation — one-shot `current()` and continuous `watch()` yielding a `Position`. Permission grant goes through `permissions`. Robot tests: `location::register_robot_controls()` adds `location.set {latitude, longitude, …}` / `location.clear` — `current()` and every `watch()` get the fake fix (see the `testing` guide)."
);
sdk!(
    "device-admin",
    SdkCategory::Device,
    SdkKind::Api,
    "Android device-owner policy for kiosks and dedicated devices: lock an app onto the screen (`set_lock_task_packages` / `start_lock_task`), disable the keyguard and status bar, set the home activity, add user restrictions, and silently `install_apk` (certificate-pinned) / `uninstall` / `reboot`, and limit which accessibility services may be switched on (`set_permitted_accessibility_services`), `wake_screen` / `is_screen_on` with `Event::ScreenOn` / `ScreenOff`, and set the screen timeout and brightness (`set_system_setting`), with no MDM or app store. Every policy call returns `Error::NotDeviceOwner` unless the app is the device owner, and `Error::Unsupported` off Android. On iOS only lock-task (Autonomous Single App Mode on a supervised device), `lock_task_state` (Guided Access) and `managed_config` exist."
);
sdk!(
    "accessibility-service",
    SdkCategory::Device,
    SdkKind::Api,
    "The app's own Android accessibility service, to see and operate the whole screen with nobody at the device (remote support of an unattended kiosk): `screenshot(ImageFormat::Jpeg { quality })` of whatever is on screen, other apps included, and `tap` / `long_press` / `swipe` / `global_action(GlobalAction::Back)` / `set_focused_text` anywhere on it. Screenshot pixels and gesture points share one space (the display in its current rotation), so a click on a frame is the point to tap. Only a person (Settings > Accessibility, `open_settings()`) or adb can switch the service on; until then every call is `Error::NotEnabled`, and `is_enabled()` / `on_enabled_change` report it. About three screenshots a second (`TooSoon { retry_after_ms }` sooner); a secure window is `SecureWindow` on API 34+. The app words the Settings entry in `[package.metadata.idealyst.app.android.strings]` (`accessibility_service_label`, `accessibility_service_description`). Off Android every call is `Unsupported`. For live video with on-site approval use `screen-recorder`."
);
sdk!(
    "share",
    SdkCategory::Device,
    SdkKind::Api,
    "The system share sheet (outbound) — hand text/url/files to another app. `share(ShareContent)`. The inverse of `file-picker`. UIActivityViewController / ACTION_SEND / `navigator.share`."
);
sdk!(
    "deep-link",
    SdkCategory::Device,
    SdkKind::Api,
    "Inbound links (custom scheme `myapp://…`, universal / App Links). The FRAMEWORK already routes them — the launch link opens its screen on first mount, a link while running moves the live navigators — once the app declares them under `[package.metadata.idealyst.app.links]` (schemes, domains, apple_team_id, android_cert_fingerprints; see docs/deep-links.md). This SDK is for app code: `on_link()` observes links, `intercept()` claims one before it routes (auth gate) and `route_link()` replays it, `initial_link()` is the launch URL, `DeepLink::route_path()` the app path a link routes to. Also the LIVE address on web: `current_url()` (the address right now, parsed — path + query), `replace_url(url)` (rewrite the address bar without navigating; keeps history.state; no on_link dispatch) and `origin()` (for building absolute share links). Native answers None / no-op — a native app is not at a URL. Use these instead of reading `window.location` / calling `history.replaceState` through web-sys."
);
sdk!(
    "connectivity",
    SdkCategory::Device,
    SdkKind::Api,
    "Network reachability — `current()` snapshot + `watch()` of online/offline and coarse transport (wifi/cellular/ethernet). NWPathMonitor / ConnectivityManager / `navigator.onLine`. Robot tests: `connectivity::register_robot_controls()` adds `connectivity.set {online, transport?}` / `connectivity.clear` (see the `testing` guide)."
);
sdk!(
    "keep-awake",
    SdkCategory::Device,
    SdkKind::Api,
    "Keep the display on at its normal brightness (no dimming, no sleep) while the app needs it — `keep_screen_on()` returns a counted guard that releases on drop; `use_keep_screen_on(on)` (a bool, signal or `rx!`) holds while `on` is true and the calling component is mounted. Only while the app is on screen; the power button still works. No permission. Survives Android Activity recreation and works under lock task. FLAG_KEEP_SCREEN_ON / isIdleTimerDisabled / Screen Wake Lock / IOKit assertion / power request / Inhibit portal. `is_supported()`. Display only: not the CPU or network, not the brightness. `install_keep_awake_labels` translates the reason a desktop may show."
);
sdk!(
    "url-opener",
    SdkCategory::Device,
    SdkKind::Api,
    "The OS service behind `open_url`: `open(url)` hands a URL to the system's default handler (NSWorkspace on macOS, UIApplication on iOS, an ACTION_VIEW intent on Android, ShellExecuteW on Windows, xdg-open on Linux, a `noopener` new tab on web), fire-and-forget; `is_supported()`. Every native backend and GPU shell installs it as its opener. Apps call `open_url` / `open_url_in_place` instead, which also honour a test's capture of external opens."
);
sdk!(
    "app-icon",
    SdkCategory::Device,
    SdkKind::Api,
    "The app's icon where the system shows it, changed at run time — `set_badge(Some(Badge::Count(n)))` / `Badge::Dot`, `use_badge(signal)` while a component is mounted, `set_icon(Some(Icon::from_rgba(w, h, pixels)))` (`None` restores the built icon), `set_badge_image` to override Windows' drawn overlay, `set_progress(Some(0.4))` / `use_progress` (a bar on the icon), `request_attention(Attention::Once | UntilFocused)` (dock bounce, taskbar flash; nothing while in front). Dock tile (macOS, any host) / taskbar overlay, progress, flash + WM_SETICON (Windows) / LauncherEntry count + progress on the session bus (Linux docks that read it) / home-screen badge count (iOS) / `navigator.setAppBadge` + favicon (web). `is_supported(Capability)`; a no-op where unsupported."
);
sdk!(
    "window",
    SdkCategory::Device,
    SdkKind::Api,
    "The app's main window, changed at run time — `set_title` / `use_title(signal)` (the tab title on web), `set_edited` / `use_edited` (macOS close-button dot), `set_represented_file(Some(path))` (macOS proxy icon), `set_size_limits(min, max)` (content size, logical px; a window outside is resized into them), `set_resizable`, `set_always_on_top`, `set_fullscreen`, `minimize` / `maximize` / `restore`, `set_frame(Frame::HiddenTitleBar | Frameless)` with `system_button_insets()` (a ReadSignal of the space the traffic lights take; zero in full screen), a `DragRegion(style = ..) { … }` component that moves the window (its `style` takes whatever a `view`'s does: rules, `Some(rules)`, a `stylesheet!` entry, or a `move ||` closure over signals and style tokens; a double-click there zooms/minimises by the macOS setting, maximises on Windows, follows GTK's), and `set_backdrop(Backdrop::Material | Blur)` (a material behind transparent content; macOS, AppKit and GPU hosts). CUSTOM WINDOW BARS: `close()` (the close button's should-close path, any frame), `is_maximized()` / `is_fullscreen()` / `is_active()` (ReadSignal<bool>s that follow the system: swap the maximise/restore icon, dim the bar while inactive; they rest at false/false/true where unsupported), `set_system_button_placement(Some(SystemButtonPlacement::centered_in(52.0).leading(20.0)))` (macOS: traffic lights centred in a taller HiddenTitleBar header, kept through resize, full screen and appearance changes), and `set_title_bar_color(Some(color))` / `use_title_bar_color(rx!(..))` (tint the STANDARD title bar, title and buttons kept; resolve a style token in the rx! to follow the theme; macOS, Windows 11). A frameless bar with its own close/minimise/maximise is `Frame::Frameless` + `DragRegion` + buttons calling `minimize()` / `maximize()` / `restore()` / `close()`; the Windows hidden title bar is pending, so Windows bars use Frameless. NSWindow on any macOS host / the main HWND (Win32 and GPU) / the GtkWindow (min size only, no keep-above) / `document.title`. Titles and the edited dot stack: the last mounted `use_*` shows. `is_supported(Capability)`; a no-op where unsupported (phones, terminal)."
);
sdk!(
    "haptics",
    SdkCategory::Device,
    SdkKind::Api,
    "Tactile feedback — `impact`/`notify`/`selection`. Fire-and-forget, best-effort. UIFeedbackGenerator / Vibrator / `navigator.vibrate`."
);
sdk!(
    "datetime",
    SdkCategory::Device,
    SdkKind::Api,
    "The current date and time on every target — `now_utc()` (a `Timestamp`, µs since the Unix epoch), `local_offset_at(t)` (the local UTC offset at that instant, DST-correct), `local_offset()`, `local_timezone()` (IANA name). Feature `chrono`: `now_chrono_utc()` replaces `chrono::Utc::now()`, `now_chrono_local()` (a `DateTime<FixedOffset>`) replaces `chrono::Local::now()`, `to_chrono_local(t)`. Use these instead of chrono's clock: on web `Utc::now()` needs chrono's `wasmbind` (wasm-bindgen in the app, hybrid build) and without it PANICS (SystemTime on wasm32). Turn chrono's `clock`/`wasmbind` features off. Works without a mounted backend (server code, tests). Fake time: `with_clock(FixedClock::new(t), || ..)` per thread, `set_clock` process-wide. `Date`/`Intl` on web, libc localtime_r / Win32 natively."
);
sdk!(
    "auto-update",
    SdkCategory::Device,
    SdkKind::Api,
    "Desktop self-update for DIRECTLY-DISTRIBUTED apps — a Developer ID `.dmg` (Sparkle's atomic bundle swap), a `.msix` (MSIX App Installer), a `.AppImage` (AppImageUpdate zsync delta). NOT FOR STORE OR MOBILE BUILDS: on iOS, web, and store distributions every entry point is a deliberate no-op that resolves to `UpdateState::Unsupported` (Apple forbids self-update; a reload IS the update on web) — read `InstallKind` and hide your UI rather than expecting a check to do anything. ONE reactive handle: `auto_update::install(UpdateConfig::new(manifest_url, channel, PUBLIC_KEY, env!(\"CARGO_PKG_VERSION\"), build))` returns an `Updater` whose `Signal<UpdateState>` (Idle -> Checking -> Available -> Downloading{progress} -> ReadyToRelaunch, or UpToDate / Failed) you bind ONCE and render identically on every backend; drive it with `updater.check().await` then `updater.download_and_install().await`. TLS IS NOT THE TRUST ANCHOR — you must set up signing, not just host a JSON file: every manifest entry is Ed25519-signed over its `(version|build|url|sha256)` tuple against a public key baked into the binary at BUILD time, and the downloaded artifact's SHA-256 must match the signed digest before anything is installed, so a compromised CDN cannot ship an accepted release. Manifest fetch rides the `net` SDK (cross-platform); only the apply step is a per-platform seam."
);
sdk!(
    "audio",
    SdkCategory::Media,
    SdkKind::Api,
    "Sound playback — `load(AudioSource)` → a `Sound` you `play()`, with a controllable `Playback` (pause/stop/volume/loop). The playback peer of the capture SDKs. AVAudioPlayer / MediaPlayer / HTMLAudioElement."
);

sdk!(
    "audio-engine",
    SdkCategory::Media,
    SdkKind::Api,
    "Low-latency mixable sound for games — `AudioEngine::start()`, decode a `SoundBuffer`, `play(&buffer, VoiceParams)` many voices at once, each with gain, stereo pan, low-pass and pitch that can change while it plays (`set_lowpass`/`set_rate`/`stop` with ramps), looping, live `AudioStream` playback and a master bus. Same output on every platform."
);

sdk!(
    "synth",
    SdkCategory::Media,
    SdkKind::Api,
    "Procedural sound for games and UI — tones, pitch sweeps, noise bursts, ADSR envelopes, filters, bit-crushing and ready presets, rendered in pure Rust, then `load()` into an `audio::Sound` to play. The make-a-sound-from-nothing peer of `audio` and `microphone`."
);
