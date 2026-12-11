# `sdk/` — opt-in capability crates

SDKs are organized by **tier**:

- **[`client/`](./client)** — capabilities that run in the app (device, media,
  UI primitives, navigators). Everything documented in the tables below lives
  here (paths are `client/<name>`).
- **[`server/`](./server)** — capabilities that run in the server / worker
  binary, building on the `server` RPC layer (`crates/api/server`) the way
  client SDKs build on `runtime-core`. See **[Server SDKs](#server-sdks)**.

## Client SDKs (scene-`Registry` primitives + capabilities)

The Runtime ships a vocabulary of builtin primitives — view, text,
button, scroll_view, text_input, … — whose mount handlers
`runtime_vocabulary::register_builtins` installs at boot. Those handlers
live on the scene **`Registry`** (`runtime_scene::Registry`), a
`TypeId`-keyed map from a primitive's *payload type* to the closure that
mounts it. There is no privileged builtin path: a third party registers
its own payload type on the same registry and gets a first-class
primitive.

That's what the crates under `client/` are. None of them is part of
runtime-core. Each is a self-contained crate that an app opts into by
passing its `register` fn to the boot entry — e.g.
`backend_web::newcore::start_in("#app", webview::register, app)` — which
runs right after `register_builtins`, on the same registry, before the
tree realizes. A payload with no registered handler panics at realize,
so a missed registration fails loud rather than rendering blank.

Two registration windows exist: **boot** (`registry.register::<T, _>(…)`,
`&mut self`, statically reachable from the entry point) and **late**
(`registry.defer::<T>()` at boot + `registry.register_deferred::<T, _>(…)`
from inside a lazily loaded wasm chunk, or through the
`runtime_scene::defer_registration` mailbox). Late registration exists
for bundle size: a handler main never names can be split out of
`main.wasm`. Items of a deferred kind are *parked* — a
layout-transparent placeholder holds their slot — until the handler
arrives.

| Crate | Path | What it adds |
| --- | --- | --- |
| `webview` | [`webview/`](./client/webview) | A `WebView` primitive backed by `WKWebView` on iOS, `android.webkit.WebView` on Android, and `<iframe>` on web. The canonical single-crate `cfg`-gated pattern — one crate ships every backend. |
| `maps` (+ nested `maps-core` / `maps-ios` / `maps-web`) | [`maps/`](./client/maps) — leaves under [`maps/core/`](./client/maps/core), [`maps/ios/`](./client/maps/ios), [`maps/web/`](./client/maps/web) | A `MapView` primitive. Demonstrates the multi-crate split: a shared core (`maps-core`) + per-backend leaves (`maps-ios` = `MKMapView`, `maps-web` = OSM iframe), nested under the umbrella so the SDK feature reads as one entry. Useful when backends have independent maintainers or wildly different transitive deps. |
| `video` | [`video/`](./client/video) | A `Video` primitive — `<video>` on web, `AVPlayer` on iOS, `VideoView` on Android, placeholder elsewhere. |
| `svg` | [`svg/`](./client/svg) | An `Svg` primitive — resolution-independent vector rendering: browser-native on web, `usvg`→CoreGraphics on iOS, `usvg`→`Picture` on Android. |
| `table` | [`table/`](./client/table) | `Table` / `TableRow` / `TableCell` — real HTML `<table>`/`<tr>`/`<th>`/`<td>` on web, equal-width flex views on native. |
| `form` | [`form/`](./client/form) | A `Form` container — real `<form>` (Enter-to-submit, autofill) on web, transparent passthrough on native. |
| `toolbar` | [`toolbar/`](./client/toolbar) | A `Toolbar` window-chrome primitive — `NSToolbar` on macOS, zero-size no-op elsewhere. |
| `codeblock` | [`codeblock/`](./client/codeblock) | Syntax-highlighted code rendering. Used by the docs site. |
| `pull-refresh` | [`pull-refresh/`](./client/pull-refresh) | `Refreshable` — pull-to-refresh around a scrolling child with the platform's own control (`UIRefreshControl` on iOS, `SwipeRefreshLayout` on Android); the child renders unchanged elsewhere. |

## Utility SDKs (no registered primitive)

Some crates here add a cross-platform *capability* rather than a
rendered primitive — they have no `*Props` and register no mount
handler. They follow the same single-crate `cfg`-gated shape, but the
public surface is a plain Rust API (a trait or a handle), not a tag you
drop into `ui!`.

| Crate | Path | What it adds |
| --- | --- | --- |
| `net` | [`net/`](./client/net) | Async HTTP client over each platform's native stack. |
| `storage` | [`storage/`](./client/storage) | Plaintext key-value persistence (preferences, cache). The `AsyncStorage` half. |
| `credentials` | [`credentials/`](./client/credentials) | **Secure** key-value for secrets — Keychain / Android Keystore / Windows Credential Manager / Linux Secret Service; web errors (use a server httpOnly cookie). The `SecureStore` half. |
| `biometrics` | [`biometrics/`](./client/biometrics) | Biometric **auth gate** — Face/Touch ID (`LAContext`), Android `BiometricPrompt`, Windows Hello (`UserConsentVerifier`); web maps to WebAuthn (assertion verified server-side). The unopinionated "prove the owner is present" capability. |
| `files` | [`files/`](./client/files) | Binary blob/file storage by path — real filesystem on native (per-app dir), IndexedDB on web. For recordings, images, downloads. |
| `microphone` | [`microphone/`](./client/microphone) | Live microphone capture — a raw f32 PCM stream via cpal (desktop/iOS), `getUserMedia`+Web Audio (web), and `AudioRecord`/JNI (Android). |
| `camera` | [`camera/`](./client/camera) | Live camera capture — yields a `MediaStream` (see `media-stream`). `AVCaptureSession` (iOS/macOS), `getUserMedia`+`<canvas>` (web), `Camera2`+`ImageReader` via a Kotlin shim (Android). No preview widget. |
| `media-stream` | [`media-stream/`](./client/media-stream) | The platform-agnostic live-video-source abstraction — the common currency between capture SDKs (`camera`, `screen-recorder`) and display/compositing consumers. Thin + GPU-free: a CPU frame tap (`subscribe`/`latest`) plus an opaque zero-copy `native_source` handle. |
| `qr` | [`qr/`](./client/qr) | QR codes on every target. **Show**: a `QrCode` component drawn as vector rectangles in a `canvas`. **Export**: `QrMatrix::to_svg` for a standalone SVG (pure Rust, works server-side). **Scan**: `QrScanner` reads codes out of any `MediaStream` (camera, screen) or a still image; it consumes the stream and never opens its own camera. Pure-Rust `qrcode`/`rqrr` everywhere; decoding runs off the main thread via `offload`. Each half is behind a feature. |
| `screen-recorder` | [`screen-recorder/`](./client/screen-recorder) | Screen / window frame capture as a raw frame stream. Capability API plus a private-layer overlay primitive (`register_scene`). |
| `menu` | [`menu/`](./client/menu) | OS menu-bar definitions — `NSMenu` / native app menus. A capability API (no rendered primitive); reactivity is full on macOS, one-shot elsewhere. |

## Device / platform-integration SDKs

OS-integration capabilities. `permissions` is the shared runtime-grant
substrate — any SDK that prompts the user (`notifications`, `location`, and the
media SDKs `camera` / `microphone`) delegates to it instead of re-implementing
an OS grant flow.

| Crate | Path | What it adds |
| --- | --- | --- |
| `permissions` | [`permissions/`](./client/permissions) | Cross-platform runtime permission requests — `request(Permission)` / `status(Permission)` → a uniform `PermissionStatus`. The shared grant substrate every prompting capability depends on. |
| `notifications` | [`notifications/`](./client/notifications) | Local + scheduled notifications and the raw device push token. Authorization via `permissions`; server-side push delivery is the app's job. |
| `location` | [`location/`](./client/location) | Device geolocation — one-shot `current()` and continuous `watch()` yielding a `Position`. Permission via `permissions`. |
| `clipboard` | [`clipboard/`](./client/clipboard) | System copy/paste of plain text — `set_text` / `text`. |
| `share` | [`share/`](./client/share) | The system share sheet (outbound) — hand text/url/files to another app. The inverse of `file-picker`. |
| `deep-link` | [`deep-link/`](./client/deep-link) | Inbound URL handling — `initial_link()` + `on_link()` deliver the parsed launch/resume URL (custom scheme / universal / app link). |
| `connectivity` | [`connectivity/`](./client/connectivity) | Network reachability — `current()` snapshot + `watch()` of online/offline and coarse transport. |
| `random` | [`random/`](./client/random) | OS entropy for secrets (`secure_bytes`) plus a seedable xoshiro256++ `Rng` and `range` / `shuffle` / `choose` that produce the same sequence on every platform. |
| `nfc` | [`nfc/`](./client/nfc) | Read and write NFC tags — a reader session yields `Tag`s to read/write NDEF on or send raw commands to. Core NFC (iOS), reader mode (Android), Web NFC (Chrome Android), PC/SC USB readers (macOS / Windows / Linux behind `linux-pcsc`). |
| `keep-awake` | [`keep-awake/`](./client/keep-awake) | Keep the display on while the app needs it — `keep_screen_on` guard / `use_keep_screen_on` for a component's scope. Counted; only while the app is on screen. |
| `haptics` | [`haptics/`](./client/haptics) | Tactile feedback — `impact` / `notify` / `selection`. Best-effort, fire-and-forget. |
| `datetime` | [`datetime/`](./client/datetime) | The current date and time — `now_utc()`, `local_offset_at(t)` (DST-correct), `local_timezone()`; `chrono` feature replaces `Utc::now()` / `Local::now()` without chrono's `wasmbind`. |
| `audio` | [`audio/`](./client/audio) | Sound playback — `load(AudioSource)` → a `Sound` you `play()`. The playback peer of the capture SDKs. |

## Navigator SDKs

Navigators are extension SDKs too. They lower to the vocabulary's own
navigator builders + handlers, which `register_builtins` installs on
**every** host — there are no per-backend twins to drift apart, and no
registration call for an app to forget (each crate's `register` exists
only so historical bootstrap code keeps compiling). An app composes one
as its root, registers screens against it, and wraps its own chrome
around the navigator's `{nav.outlet}`.

| Crate | Path | What it adds |
| --- | --- | --- |
| `swap-navigator` | [`navigators/swap/`](./client/navigators/swap) | A flat set of co-equal screens switched by `Select` — no push/pop depth. Replaces the deleted `tab` and `drawer` navigators: a tab bar or a drawer panel is now ordinary author layout wrapped around the outlet. |
| `stack-navigator` | [`navigators/stack/`](./client/navigators/stack) | Push/pop stack navigation with a header bar + typed `StackHandle` (`push`/`pop`/`replace`/`reset`). |

The per-platform glue lives in internal helper crates under
[`navigators/helpers/`](./client/navigators/helpers) —
[`helpers/android/`](./client/navigators/helpers/android),
[`helpers/ios/`](./client/navigators/helpers/ios) — which are **not**
author-facing; the navigator crates above consume them.

## Server SDKs

Server-tier capabilities live under [`server/`](./server). They run in the
server / worker binary and build on the `server` RPC layer
(`crates/api/server`) — reusing its `State<T>` / `#[ctx]` / `install_state`
dependency injection — the way client SDKs build on `runtime-core`. They register
no scene primitive and never compile into the wasm client.

| Crate | Path | What it adds |
| --- | --- | --- |
| `jobs` (+ nested `jobs-macros`) | [`server/jobs/`](./server/jobs) | Background job / queue SDK. `#[job]` defines a unit of deferred work with a typed `enqueue` surface; a worker (`jobs::worker()`, dedicated process or in-process) drains a pluggable backend (`memory` / `redis` / `postgres` / `sqs`) with retries, backoff, and dead-lettering. The CLI auto-spawns the worker in `dev` and adds `idealyst worker`. See [`server/jobs/README.md`](./server/jobs/README.md) and [`crates/sdk/server/jobs/examples/jobs-demo`](./server/jobs/examples/jobs-demo). |
| `pubsub` | [`server/pubsub/`](./server/pubsub) | Publish/subscribe (fan-out) SDK — the broadcast sibling of `jobs`. A typed `Topic<T>` publishes to every current subscriber over a pluggable backend (`memory` / `redis` / `postgres` LISTEN-NOTIFY). Its headline use is **decentralized WebSocket notifications**: a `#[subscription]` body returns `topic.subscribe()`, so a client on one instance receives events published on another. See [`server/pubsub/README.md`](./server/pubsub/README.md) and [`crates/sdk/server/pubsub/examples/pubsub-demo`](./server/pubsub/examples/pubsub-demo). |
| `email` | [`server/email/`](./server/email) | Transactional email SDK. `Email::to(addr).subject(…).template(…)` sends through a pluggable `EmailProvider` (`memory` capture / AWS `ses`), rendering the body from an **idealyst template** to email-safe inline-styled HTML (via [`backend-email`](../backend/email) — theme tokens resolved to literals, no WASM). Email-safe building blocks live in [`idea-ui-mail`](../ui/idea-ui-mail). See [`server/email/README.md`](./server/email/README.md) and [`crates/sdk/server/email/examples/email-demo`](./server/email/examples/email-demo). |
| `cache` | [`server/cache/`](./server/cache) | Centralized KV cache with TTL — the `Cache` trait (`get`/`set`(+TTL)/`delete` over bytes, `get_json`/`set_json` typed convenience) with `MemoryCache` (always) and `RedisCache` (feature `redis`) backends. Configure at boot via `cache::configure(...)` / `configure_from_env()` (`IDEALYST_CACHE_*`) or the `[cache]` section in `idealyst.toml`; `RedisCache::from_installed()` reuses the app-installed `redis::Client` so one connection serves cache, sessions, rate-limiting, and pubsub. Deliberately excludes atomic read-modify-write — rate limits/counters belong in `server-kit`'s `LimitStore`. |
| `idealyst-config` | [`server/config/`](./server/config) | Unified configuration for the server-tier SDKs. **Named connection profiles** (`[connections.<name>]`) let `jobs`/`pubsub`/`email`/`cache` share one AWS/Redis/Postgres identity — or not — which flat env can't express. `configure_all()` loads + merges `idealyst.toml` (+ per-tool files, `extends` inheritance, env override) and wires every enabled SDK in one call. See [`server/config/README.md`](./server/config/README.md). |

## Testing & verification status

What's covered by automated tests, and — for the SDKs that wrap a native
facility — how far each backend has actually been *exercised* vs. only
*compiled*. This is deliberately honest: a backend that compiles for a
target but has never run on a device says so.

Each SDK's own `README.md` ends with a **`## Testing checklist`** — the
concrete, per-platform manual steps that turn a ⚠️ *compile-checked* backend
into a ✅ *verified* one. The matrix below is the summary; the per-crate
checklist is what you actually run on the device.

**Why two axes.** Much of an SDK's surface is pure logic (framing math,
parsers, builder/macro lowering) that unit tests pin down on any host. But
the part that matters most — does the platform's camera/keychain/biometric
API actually work — only resolves at runtime on real hardware, often behind
JNI/Obj-C symbol resolution that the compiler can't check. So a green
`cargo test` does **not** imply a backend is device-proven; the
"Native verification" column is where that's tracked.

**Legend**

- **Tests** — what `cargo test -p <crate>` exercises:
  - 🧪 *unit* — portable unit tests for the crate's pure logic (run anywhere).
  - 🔌 *integration* — `tests/` integration or recording/SSR snapshot tests.
  - 🖥️ *host/device* — a real-hardware test, `#[ignore]`d by default (run with `-- --ignored`).
  - — *none* — no automated tests yet.
- **Native verification** — how far the platform backends have been run:
  - ✅ *hardware-verified* — confirmed working on a real device/host.
  - 🟢 *compiles, run-exercised in examples* — built into a demo/app and seen working, though not in an automated test.
  - ⚠️ *compile-checked only* — builds for the target, but the native path is **not** yet device-verified (JNI/Obj-C symbols resolve only at runtime).

### Rendered-primitive SDKs (scene-`Registry` handlers)

| Crate | Tests | Native verification |
| --- | --- | --- |
| `webview` | — none | 🟢 web/iOS/Android compile + run in docs/examples |
| `maps` · `maps-core` · `maps-ios` · `maps-web` | — none | 🟢 iOS (`MKMapView`) + web (OSM iframe) run in examples; core is pure data |
| `video` | — none | 🟢 web/iOS/Android compile + run in examples |
| `svg` | — none | 🟢 web/iOS/Android compile + run in examples |
| `table` | — none | 🟢 web (real `<table>`) + native flex |
| `form` | 🧪 unit (macro/builder lowering) | 🟢 web (`<form>`) + native passthrough |
| `toolbar` | — none | 🟢 macOS (`NSToolbar`); no-op elsewhere |
| `codeblock` | — none | 🟢 runs in the docs site |
| `pull-refresh` | 🧪 unit (sync/tint/scroller policy, reactive binding) · 🔌 integration (passthrough mount on host-mock) | ⚠️ iOS/Android compile-checked only; passthrough elsewhere |

### Utility / capability SDKs

| Crate | Tests | Native verification |
| --- | --- | --- |
| `net` | 🧪 unit (cancel tokens, SSE decoder) · 🔌 integration (HTTP transport, WebSocket, EventSource, cancellation) | 🟢 native + web exercised by the integration suite |
| `storage` | — none | 🟢 runs in examples (UserDefaults / SharedPreferences / localStorage) |
| `credentials` | 🧪 unit (unsupported-fallback) · 🖥️ host (Apple Keychain, `#[ignore]`) | ✅ Apple Keychain (host test); ⚠️ **Android Keystore compile-checked only** |
| `biometrics` | 🧪 unit (builders, error Display, WebAuthn payload) | ⚠️ **Android `BiometricPrompt` + Windows Hello compile-checked only**; iOS/macOS/web run-exercised |
| `files` | 🧪 unit (path-escape safety) | 🟢 native fs + web IndexedDB run in examples |
| `microphone` | 🧪 unit (framing math, config builders) · 🖥️ host capture (`#[ignore]`) | ✅ host capture (cpal); 🟢 web/iOS/Android run in `mic-demo` |
| `camera` | 🧪 unit (config builders) · 🖥️ host capture (`#[ignore]`) | ✅ **macOS hardware-verified** (`host_capture` — AVFoundation through the `MediaStream`/`subscribe` path, shared with iOS); 🟢 web compiles/runs in `camera-demo`; ⚠️ **Android Camera2 compile-checked only** |
| `media-stream` | 🧪 unit (frame channel: subscribe/latest, RGBA/BGRA, lifecycle) | n/a — pure Rust, no native backend (the abstraction layer) |
| `qr` | 🧪 unit (encoding, module runs, SVG, luma box filter) · 🔌 integration (round trips: every EC level, binary/large payloads, the SVG, and the `QrCode` component rasterized on the GPU then decoded; live `MediaStream` scan, `next_frame`, stop/release lifecycle) · 🌐 browser (`web_scanner` — decode in a real Web Worker) | n/a — pure Rust encoder/decoder; drawing goes through `canvas`, the camera is the producer's concern |
| `screen-recorder` | 🧪 unit (portable) | ⚠️ per-platform capture paths compile-checked |
| `menu` | — none | 🟢 macOS (`NSMenu`) reactive; one-shot elsewhere |
| `i18n` · `i18n-macros` | 🧪 unit (locale, packs, format) · 🔌 macro + compile-fail UI tests | n/a — pure Rust, no native backend |

### Device / platform-integration SDKs

| Crate | Tests | Native verification |
| --- | --- | --- |
| `permissions` | 🧪 unit (status helpers, oneshot bridge) | 🟢 web (Notification / Permissions / geolocation) run-exercised; 🟢 Android camera request (dialog → Allow/Deny) device-verified; ⚠️ **Apple (`UNUserNotificationCenter` / `CLLocationManager` / `AVCaptureDevice`) compile-checked only** |
| `notifications` | 🧪 unit (id resolution, builder) | 🟢 web immediate `Notification` run-exercised; ⚠️ **Apple `UNUserNotificationCenter` + Android `NotificationManager` compile-checked only**; push token + delay-scheduling are documented seams |
| `location` | 🧪 unit (Position mapping, oneshot) | 🟢 web `geolocation` run-exercised; ⚠️ **Apple `CLLocationManager` + Android `LocationManager` compile-checked only**; Android `watch` needs a host `LocationListener` shim |
| `clipboard` | 🧪 unit (error Display, macOS pasted-file flavour order) | 🟢 web `navigator.clipboard` run-exercised; 🟢 pasted files: macOS `NSPasteboard` reads + TIFF→PNG run in `cargo test`, iOS `UIPasteboard` via the simulator `text_input_paste` test; ⚠️ **Apple text read/write + Android `ClipboardManager` compile-checked only** |
| `random` | 🧪 reference vectors + 10k-draw differential vs `rand_xoshiro`, ranges, shuffle | 🟢 web `crypto.getRandomValues` + the same golden sequences run-exercised in the browser; native entropy via `getrandom`, compile-checked for iOS / Android / Windows |
| `share` | 🧪 unit (builder, empty-guard) | 🟢 web `navigator.share` where supported; ⚠️ **Apple `UIActivityViewController`/`NSSharingServicePicker` + Android `ACTION_SEND` compile-checked only**; Android file-share needs a `FileProvider` seam |
| `deep-link` | 🧪 unit (URL parse, dedupe, dispatch, RAII unsubscribe) | 🟢 web `location.href` run-exercised; ⚠️ **Apple/Android launch-URL forwarding is a host seam (the parse/dispatch core is pure Rust)** |
| `connectivity` | 🧪 unit (snapshot consistency, transport) | 🟢 web `navigator.onLine` run-exercised; ⚠️ **Apple `NWPathMonitor` + Android `ConnectivityManager` compile-checked only**; Android `watch` needs a host `NetworkCallback` shim |
| `nfc` | 🧪 unit (NDEF codec, Type 2/4 NDEF mappings against simulated tags, tag mailbox, ATR classing) · 🖥️ host (PC/SC session lifecycle) · 🌐 browser (`web_nfc`, fake `NDEFReader`) | 🟢 web mapping browser-tested; 🟢 macOS PC/SC service exercised without a reader; 🟢 Android APK builds with the permission + Kotlin shim; ⚠️ **no tag read on real hardware yet — iOS Core NFC + Android reader mode compile-checked** |
| `haptics` | 🧪 unit (style mapping) | 🟢 web `navigator.vibrate` where supported; ⚠️ **Apple `UIFeedbackGenerator`/`NSHapticFeedbackManager` + Android `Vibrator` compile-checked only** |
| `datetime` | 🧪 unit + fake clocks; macOS `$TZ` child-process suite (DST transitions, historic rules) | 🟢 web `Date`/`Intl` run-exercised in Chrome (also under `TZ=America/New_York`); 🟢 macOS `localtime_r` run-exercised; ⚠️ **iOS / Android / Linux / Windows compile-checked only** (iOS and Linux share the run-exercised libc path) |
| `audio` | 🧪 unit (source/handle, async load) | 🟢 web `HTMLAudioElement` run-exercised; ⚠️ **Apple `AVAudioPlayer` + Android `MediaPlayer` compile-checked only**; desktop = `NotSupported` fallback |

### Navigator SDKs

| Crate | Tests | Native verification |
| --- | --- | --- |
| `swap-navigator` | 🧪 unit · 🔌 recording + SSR snapshot | 🟢 run across the website + examples |
| `stack-navigator` | 🧪 unit · 🔌 recording + SSR snapshot | 🟢 iOS/macOS/Android/web run in `stack-demo-v2` + the docs site |
| `navigators/helpers/{android,ios}` | — none (internal) | exercised transitively via the navigators |

> **The compile-checked-only backends** (`camera` Android, `credentials`
> Android, `biometrics` Android + Windows) all follow the same JNI/WinRT
> pattern, where the native callback symbols resolve at runtime. Each
> surfaces every failure as a typed error carrying the underlying platform
> message, so device bring-up is a matter of reading those errors — not
> silent breakage. Clearing them to ✅ needs a device run, not more host
> tests.

## Declaring platform permissions (capabilities)

An SDK that needs a device permission declares a **capability** in its own
`Cargo.toml` — it does not hand-edit app manifests:

```toml
[package.metadata.idealyst]
capabilities = ["microphone"]
```

At build time the CLI walks the app's dependency graph, collects every
declared capability, and expands each into the platform artifacts it needs
(iOS/macOS `Info.plist` usage-description keys + entitlements, Android
`<uses-permission>`). The **library declares the requirement; the app
declares the reason** the OS prompt shows:

```toml
[package.metadata.idealyst.app.permissions]
microphone = "Record voice notes"
```

A missing reason falls back to a generic default with a build warning. The
known capabilities and their per-platform mapping live in one registry —
`crates/tools/build/ios/src/capabilities.rs`; add a row there to support a
new one.

## Declaring iOS frameworks

An SDK that links an Apple framework with
`#[link(name = "Network", kind = "framework")]` must also declare it for iOS:

```toml
[package.metadata.idealyst.ios]
frameworks = ["Network"]
```

On iOS the Rust code is linked as a staticlib by Xcode (device) or `swiftc`
(simulator), and a staticlib does not carry `#[link]` directives. The iOS
run tool links a fixed base set (UIKit, Foundation, CoreGraphics, QuartzCore)
plus every framework declared this way across the app's dependency graph
(`crates/tools/run/ios/src/frameworks.rs`). An undeclared framework fails the
device link with undefined symbols, or — for one used only through the Obj-C
runtime — leaves its classes missing at launch. macOS needs no declaration:
there rustc links the binary and honors `#[link]`.
`crates/tools/run/ios/tests/sdk_framework_declarations.rs` scans every crate
under `crates/sdk/` and fails when a framework linked on iOS is not declared.

### Swift on iOS

An Apple API with no Objective-C interface (StoreKit 2's `Product` and
`Transaction`) can't be called through `objc2`. Ship a Swift file that wraps
it in `@_cdecl` functions, declare those `extern "C"` in the SDK's Rust, and
name the file:

```toml
[package.metadata.idealyst.ios]
runtime_swift = ["runtime/swift/StoreBridge.swift"]
frameworks = ["StoreKit"]
```

```swift
import StoreKit

@_cdecl("store_bridge_fetch_products")
public func storeBridgeFetchProducts(_ ids: UnsafePointer<CChar>) { /* … */ }
```

Paths are relative to the SDK's directory. Both iOS builds compile the files
into the app beside its generated `AppDelegate.swift`: the simulator's
`swiftc` call lists them, and the device project's Sources phase references
them (`crates/tools/run/ios/src/swift_sources.rs`). They share the app's
Swift module, so two SDKs can't ship the same file name. Swift packages are
not supported, and the simulator build has no Xcode scheme to attach a
`.storekit` configuration to.

## Declaring build products (macOS bundles, Windows DLLs)

Some integrations are separate executables the OS loads, not code the app
links: a CoreAudio plug-in or a camera system extension nested in the macOS
`.app`, a COM DLL beside the Windows `.exe`. Put that code in its own
package, make it a dependency of the SDK (so it is in the app's graph and
locked with it; with its product feature off it contributes nothing to the
app), and declare it in the SDK's `Cargo.toml`. The CLI builds the package
for the app's target with the declared features — in a shim workspace under
the platform wrapper (`crates/tools/build/ios/src/sdk_products.rs`), so the
features do not leak into the app's own build of the package — and places
the result. A declaration naming a package outside the graph fails the
build.

**Windows** — `<lib name>.dll` beside the `.exe` (see
[`docs/windows.md`](../../docs/windows.md) for `runtime-files`, the
prebuilt-file variant):

```toml
[[package.metadata.idealyst.windows.artifacts]]
package = "my-sdk-camera-source"
kind = "cdylib"
features = ["source"]   # optional
```

**macOS** — a bundle at `<App>.app/<place>/<bundle>/Contents/{Info.plist,
MacOS/<executable>}`, the executable being the binary or the cdylib's file;
universal (both slices, `lipo`'d) when the app build is:

```toml
[package.metadata.idealyst.macos]
# Boolean entitlements added to the APP's signature.
app-entitlements = ["com.apple.developer.system-extension.install"]

[[package.metadata.idealyst.macos.bundles]]
package = "my-sdk-camera-extension"
kind = "bin"                       # or "cdylib"
bin = "my-camera-extension"        # the binary target, for kind = "bin"
features = ["extension"]           # optional
bundle = "{{bundle_id}}.camera-extension.systemextension"
place = "Contents/Library/SystemExtensions"
info-plist = "bundle/Info.plist"   # template, relative to the package's manifest dir
entitlements = "bundle/extension.entitlements"   # optional template, same base
bundle-id = "{{bundle_id}}.camera-extension"
env = { MY_SDK_VENDOR = "{{app_name}}" }   # optional, set while building it
```

Templates:

| Where | Keys |
| --- | --- |
| `bundle`, `bundle-id`, `env` values | `{{bundle_id}}` (the app's), `{{app_name}}` |
| `info-plist`, `entitlements` files | `{{bundle_id}}` (the nested bundle's), `{{app_bundle_id}}`, `{{app_name}}`, `{{version}}`, `{{executable}}`, `{{team_id}}`, `{{uuid:<salt>}}` |

Any other key fails the build, naming the key and the declaring package.
`{{uuid:<salt>}}` is a UUID derived from the nested bundle id and the salt
— the same on every build and CLI release, different per app — for ids
like a CFPlugIn factory: SHA-256 of `idealyst-sdk-bundle-uuid` NUL
`<bundle id>` NUL `<salt>`, first 16 bytes with the version nibble set to 8
and the RFC variant bits, uppercase `8-4-4-4-12`. `{{team_id}}` is the
publishing team for `publish macos`; on a dev run it is
`IDEALYST_DEVELOPMENT_TEAM` / `DEVELOPMENT_TEAM`, else
`[package.metadata.idealyst.app.links] apple_team_id`, else the `OU` of the
signing certificate — and an error only when a template uses it and none
resolves. The app must set `[package.metadata.idealyst.app] bundle_id`.

Signing (dev `run` and `publish macos`): every nested bundle first, with
its own rendered entitlements and the hardened runtime, then the app, with
its entitlements plus every declared `app-entitlements`. An app holding a
nested bundle is not signed `--deep`, which would re-sign the bundles with
the app's entitlements. A declared bundle or app entitlement makes a dev
run wrap the binary in an `.app`. A dev run signs restricted
(`com.apple.developer.*`) app entitlements only when
`IDEALYST_MACOS_PROVISIONING_PROFILE` names a development profile, which it
embeds (with the matching application- and team-identifier entitlements);
without one it leaves them out and warns, since macOS kills an app that claims
them unauthorised, and the SDK feature needing them fails at runtime instead.
Source:
`crates/tools/build/macos/src/sdk_bundles.rs`, `crates/tools/run/macos/src/lib.rs`
(`codesign_plan`).

## The two SDK shapes

Both shapes are valid; pick by ownership model.

**Single crate with `cfg` gates** (the `webview` pattern). One crate
declares the payload type + per-target `[target.'cfg(...)'.dependencies]`
and ships every backend's mount handler from the same release — a
generic `register<H>` for the placeholder path plus `cfg`-gated
backend-concrete `register` overloads. Simpler when one team owns the
SDK and ships all backends in lockstep.

**Umbrella + per-platform leaves** (the `maps` pattern). A core
crate defines the payload type; per-backend crates supply the mount
handler. Justified when backends have independent maintainers or
genuinely heavy disjoint transitive deps.

## Writing your own

`cargo new` a crate that defines a `*Props` struct plus its payload
type, exposes a `register(registry: &mut Registry<H>)` that calls
`registry.register::<MyPrim, _>(mount_fn)` for each backend you
support, and exposes a builder function. The Runtime side is pure data
— the substrate-specific work lives in the mount handlers. See
[the third-party primitives doc page](../../websites/docs/src/pages/third_party_primitives.rs)
for the full pattern.
