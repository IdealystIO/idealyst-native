# Proposal: building idealyst apps without the CLI

> **Status:** approved on 2026-12-10 (LumiTask #2865). Nicho answered
> every question that day (recorded under "Decisions"). Slices 1 (desktop
> facade shells), 2 (server-side: `export_site`, the axum adapter, docs),
> 3 (the packaging tool, `pack` / `idealyst-pack`, with its `web` and
> `premint` steps), 4 (premint published) and 5 (its `macos` and `windows`
> steps) are built; 6 and 7 are not. The per-target
> notes below describe the code as audited, before those slices.

Nicho, 2026-12-10: "to some extent I want to be able to build idealyst
apps without 100% needing the CLI". This document maps, for each target,
what it takes today to build and run an idealyst app with plain `cargo`
and the platform's own tools (Xcode, Gradle, `codesign`, a static file
server), and what the framework would have to offer to make that a
supported path.

The line drawn throughout: **a shipped build must not need `idealyst`.**
Dev-only machinery stays CLI-only and is named as such where it appears:
hot reload and hot patching, the runtime server ("aas" / wire mode), the
Robot relay and bridge, the MCP catalog (`--emit-catalog`), the `sim`
preview, and `idealyst test`.

The scene-registration seam is assumed to be the single generic hook
`register_scene_extensions<H>` (LumiTask #2853, in progress), so no
target below needs a second, backend-specific registration function.

Sources read: `crates/idealyst/{Cargo.toml,src/lib.rs,src/boot/*}`,
`crates/idealyst-macros/src/lib.rs` (`entry!`),
`crates/tools/build/*/src/*` (every generated wrapper and the web
pipeline: `build-web`'s `lib.rs`, `own_glue.rs`, `premint.rs`,
`rustflags.rs`, `service_worker.rs`),
`crates/tools/run/{ios,android,macos,windows}/src/*` and their templates,
`crates/tools/cli/src/cmd/{build,run,publish,scaffold,export,ota}.rs`,
`crates/tools/premint-dump/Cargo.toml`,
`crates/backend/ssr/src/{lib,newcore,serve}.rs`,
`crates/api/server{,-aws}/src/*`, the host crates' public entry points
(`host_appkit`, `host_winit`, `host_gtk`, `host_win32`, `host_terminal`,
`backend_ios::newcore`, `host_ios_gpu`, `backend_android::newcore`,
`host_android_gpu`), `crates/backend/apple/core/src/image_source.rs`,
`crates/runtime/shared/src/image_src.rs`, `docs/registry.md` ("Generated
wrappers"), `docs/serverless.md`, `docs/server-functions.md` and
`crates/backend/android/mobile/README.md`.

## Where it stands

The design for this already exists and is half built. The `idealyst`
facade crate's own header is "Build and run an idealyst app with plain
`cargo build`": the app crate is the artifact, `src/main.rs` is one
`idealyst::entry!(my_app)` line, the target triple (or a shell feature)
picks the platform, and `idealyst::boot::run` holds each platform's boot
sequence as ordinary code. `idealyst new` already scaffolds that
`main.rs`.

Two targets use it: **web** (build-web compiles the app crate itself,
with no wrapper) and **terminal** (`features = ["terminal"]`; the CLI
still generates a wrapper for it, but the facade path works). Every other
target still goes through a crate the CLI generates under
`target/idealyst/<app>/<platform>/`, whose only real content is a call to
a public host function plus dev-only blocks.

So the CLI does two different kinds of work for a production build, and
they need different answers:

1. **The entry point.** The generated wrappers. Every one of them calls a
   public, documented host function (`host_appkit::run_with`,
   `host_gtk::run_with`, `backend_ios::newcore::run_in_view`, …). The fix
   is to move those calls into `idealyst::boot` so `entry!` covers every
   target. This is small, and it is framework code.
2. **Packaging.** Everything `cargo build` does not do: turning the
   `.wasm` into a loadable `pkg/`, assembling `.app` / `.apk` bundles,
   Info.plist / AndroidManifest / entitlements, icons, signing, and
   gathering what the app's **dependency graph** contributes through
   `[package.metadata.idealyst.*]` (29 manifests declare iOS or Android
   pieces, 16 SDKs declare `capabilities`, the web SDKs contribute
   service-worker scripts, Windows SDKs contribute DLLs). That gathering
   is the part an author cannot reasonably do by hand: it needs
   `cargo metadata` and the CLI's resolvers. The fix is to publish those
   resolvers as a small packaging tool with no dev machinery, so the
   author's own `cargo build` stays the build and the platform's own
   tools stay the packager.

Two things are already CLI-free for production and only need their docs
turned around: the app server (`server::router()` / `server::serve`) and
the Lambda bootstrap (`server_aws::run()`).

### At a glance

| Target | `cargo build` + run by hand today | What blocks it | Fix | Effort |
|---|---|---|---|---|
| Web (CSR) | Builds; does not load | Post-link glue pass (`wasm-carve`) has no standalone tool | Packaging tool `web` step | M |
| Web SSR | Yes, hand-written `bin` | Only docs; server is tiny_http | Template; axum adapter (decision 4) | M |
| Web SSG | Yes, ~25 lines | Bundle-hash lookup, loop in generated code | `backend_ssr::export_site` | S |
| Premint (web, SSR, SSG) | No, **not even with the CLI** on a registry pin | `premint-dump` is `publish = false` | Publish it; `premint_dump::run` | M |
| macOS AppKit | Runs with `cargo run`; images missing | No facade arm; Apple assets read only the bundle dir | Facade arm, cwd asset fallback; bundle step in tool | S / M |
| macOS GPU | Yes, `host_winit::run_with` | No facade arm | Facade arm | S |
| iOS (UIKit, GPU) | No | Staticlib + C exports, Swift host, framework list, plist | `ios_entry!`, Xcode template, `xcode` glue step | M |
| Android (views, GPU) | No | Bundle-id-mangled JNI names, Kotlin runtime, AndroidX set, manifest | Fixed-package bridge, `IdealystActivity`, Gradle template, glue step | L |
| Linux GTK | Yes | No facade arm | Facade arm | S |
| Windows | Yes, minus SDK DLLs and toast identity | No facade arm; `runtime-files` copy is internal | Facade arm; tool `windows` step | S |
| Terminal | Yes (facade) | `cell_size` default differs from the CLI's | Align default | XS |
| Serverless (Lambda) | Yes (`cargo lambda`) | Docs lead with the CLI | Docs | S |
| App server | Yes | Nothing | Optional `force_link!` | none |
| Sim (wgpu preview) | Only inside this repo | Variant and painter crates unpublished | Keep CLI-only (dev) | — |

## Per target

### Web (client-side)

**What the CLI does** (`build-web`, `build_inner`):

1. `cargo build --target wasm32-unknown-unknown --bin <app>` on the app
   crate, with `CARGO_ENCODED_RUSTFLAGS` adding `+simd128`, link args
   (`--emit-relocs` when splitting, `--export-table` when not; the inline
   lazy loader needs the table), `--cfg idealyst_premint*` when premint is
   on, and path remapping on release. Features: `idealyst/hydrate` when
   paired with SSR/SSG.
2. **The web-glue pass** (`own_glue::extract_for_build`, built on
   `wasm-carve`). backend-web's JS bindings ride inside the linked module
   in a custom section. The pass pulls them out and writes `pkg/<lib>.js`
   and `pkg/<lib>_bg.wasm` (own mode), or runs the `wasm-bindgen` CLI over
   the stripped module and writes `pkg/__idealyst_glue.js` (hybrid mode,
   for wgpu or an app's own `web-sys`). It also unwraps LLD's command-export
   constructor wrappers. **This step is mandatory**: the raw `.wasm`
   imports names no browser or `wasm-bindgen` can supply, so an app built
   with plain cargo does not load.
3. `wasm-split` at `#[wasm_split]` / lazy boundaries, or with `--no-split`
   an inline `__wasm_split.js` that resolves lazy imports at once.
4. Release: `wasm-opt -Oz` per file.
5. Staging into `dist/web`: `index.html` (`default_index_html` or the
   app's own), content-hash fingerprinting of `pkg/`, premint `<link>`,
   font preloads, the composed service worker (`idealyst-sw.js`, from
   every dependency's `[package.metadata.idealyst.web] service_worker`),
   `.well-known` files, external font dirs, favicons (`icon-gen`), gzip /
   brotli.
6. Dev only: hot-patch base prep, Robot relay URL and runtime-server URL
   injection, `IDEALYST_APP_ENV`, target-dir pruning.

**By hand today.** Step 1 works with plain cargo (`.cargo/config.toml`
sets the target and link args). Step 2 does not: `wasm-carve` is a
published library with no binary, so there is no command an author can
run. Steps 3–5 are optional for a working page (an app with no lazy
boundaries needs no split; an author can write `index.html`) except the
service worker, which an app using a notification, push or sync SDK
needs.

**Needs.** One packaging command that does steps 2–5 from a built
`.wasm`, with every step after the glue pass optional. Cargo's own hook
makes it feel native: with

```toml
# .cargo/config.toml
[build]
target = "wasm32-unknown-unknown"
[target.wasm32-unknown-unknown]
runner = "<pack> web --serve"
```

`cargo run` builds, packages and serves the app; `cargo run --release --
--out dist` stages a deployable bundle. The link args move into the
documented config (or the tool rejects a module built without them,
naming the line to add).

**Effort: M.** The logic exists as library code in `build-web`; the work
is a CLI-free entry point that takes a path to a `.wasm` instead of a
project and a `FrameworkSource`, plus a regression test that builds an
example with cargo + the tool and loads it in the headless browser.

### Web SSR and SSG

**What the CLI does.** `build-ssr` generates a bin crate depending on
`backend-ssr` (`serve`) and the app with `features = ["ssr"]`. Its
`main` parses `--addr/--bundle/--static-dir/--export`, resolves the
hashed bundle (`resolve_bundle_module`), installs premint classes when on,
bakes the favicon `<link>`s, and calls `backend_ssr::newcore::serve(…)`
or, for SSG, `render_all` and writes `<dir>/<path>/index.html` per route.
The client bundle is built with `idealyst/hydrate`.

**By hand today.** Everything the wrapper calls is `pub`
(`render_path_with`, `render_all`, `serve`, `render_document`,
`ServeConfig`, `resolve_bundle_module`). `websites/website/examples/serve.rs`
and `websites/website/examples/ssr.rs` are hand-written servers already. Two gaps:
`serve()` is tiny_http and documents itself as "for dev / preview, not
production", so a production app that wants SSR and its server functions
in one process hand-glues `render_path_with` into axum (sync, so
`spawn_blocking`); and SSG's loop plus the bundle-hash lookup live only
in generated code.

**Needs.** `backend_ssr::export_site(out_dir, register, app,
ExportOptions { bundle, extra_head, premint_css })`, which the generated
wrapper then calls too; a documented `src/bin/ssr.rs`; the rule "build
the client with `idealyst/hydrate`, find it with `resolve_bundle_module`".
And an axum adapter for production (decision 4). SSG does not pump lazy screens, so a
route reachable only inside a lazy screen is not exported; the doc
should say so.

**Effort: S** (template + `export_site`), **M** with the axum adapter.

### Premint

**What the CLI does.** Generates a native dump crate that mounts every
route on `host-mock` with the app's `register_scene_extensions`, pumps
lazy tasks, and calls `premint_dump::dump_all_css()`; the output becomes
`pkg/premint.css`. The wasm and the SSR server build with matching
`--cfg idealyst_premint*`.

**Blocker, with or without the CLI.** `premint-dump` is `publish =
false`. `FrameworkSource::dep` panics for an unpublished crate in registry
mode ("is not a published framework crate"), so `--premint` cannot work
for any app that takes the framework from the registry, which is every
app outside this repo. Filed separately as a bug (see "Found along the
way").

**Needs.** Publish `premint-dump` (`host-mock` already is) and expose the
loop as `premint_dump::run(register, app, out)`, so the generated crate
and a hand-written `src/bin/premint-dump.rs` are the same three lines,
plus the documented `RUSTFLAGS` recipe. **Effort: M.**

### macOS AppKit

**What the CLI does.** Wrapper `main` calls
`host_appkit::run_with(app, RunOptions { title, 1024, 768 },
register_scene_extensions)` plus dev blocks; sets
`[profile.dev.package.objc2] debug-assertions = false` (about a third of
mount time in dev). `run-macos` wraps the binary in `<Name>.app` when the
app has an icon, permissions, URL schemes, `assets/` or SDK bundles:
`.icns`, `Info.plist` (bundle keys, usage strings from capabilities, URL
types), `Contents/Resources/assets`, SDK nested bundles from
`[package.metadata.idealyst.macos]`, dev signing with entitlements, and a
LaunchServices registration. Publish adds sandboxing, hardened runtime,
`productbuild`, notarization and a `.dmg`; `lipo` for universal.

**By hand today.** `host_appkit::run_with` is public and published; a
five-line `main` runs with `cargo run`
(`crates/dev/newcore-macos-smoke` does exactly this). What breaks:
`asset!` images, because the Apple backend reads only
`NSBundle.mainBundle.resourcePath` and an unbundled binary's is
`target/<profile>/`. Linux, Windows and wgpu already fall back to
`<cwd>/assets` (`runtime_shared::image_src`). No icon, URL schemes,
entitlements or SDK bundles without the bundle step.

**Needs.** A `boot::appkit` arm; the `<cwd>/assets` fallback in the Apple
backend (one resolver for every native backend, rule 7); the objc2
profile line in the docs; and for shipping, `run-macos`'s
`assemble_app_bundle`, `render_info_plist`, the signing plan and
`sdk_bundles::build_all` made public behind the packaging tool's `macos`
step. **Effort: S** for `cargo run`, **M** for bundle and sign.

### macOS GPU

Not a separate host: `--gpu` builds `host_winit::run_with(profile,
NativeSkin::new(Platform::MacOs), register, app)`. No `.app`, no signing,
even under the CLI. Public and published; assets resolve through the cwd
fallback, so `cargo run` works today. **Needs** a `gpu` shell feature on
the facade that builds the profile and skin from `AppConfig`. **Effort:
S.** Packaging is AppKit's if it ever ships.

### iOS (UIKit and GPU)

**What the CLI does.** A `staticlib` wrapper with four `#[no_mangle]` C
entries: `ios_main(UIView*)` → `backend_ios::newcore::run_in_view(root,
register, app)` (GPU: `host_ios_gpu::run_in_view` with a `NativeSkin`),
`ios_teardown`, `ios_launch_url`, `ios_open_url`; a panic hook; the objc2
profile line. A Swift host from `run-ios/templates` (`AppDelegate`,
`ViewController`, bridging header). The view controller carries a hidden
contract: the backend calls `applyFullscreen:` and `applyPointerLock:` on
it through `respondsToSelector`, and both silently do nothing without
them. On the simulator the CLI links with `swiftc`, assembles the `.app`
by hand and signs ad hoc; for a device and for publish it generates an
`.xcodeproj` that links the prebuilt `.a` (no Run Script phase), with
weak-linked UIKit/Foundation, asset catalogs, entitlements and SDK Swift
files. `Info.plist` keys come from the manifest, `links.rs` (URL types,
associated domains), `nfc_app.rs` and a hard-coded capability table
(`build-ios/src/capabilities.rs`). SDK frameworks and Swift sources come
from `[package.metadata.idealyst.ios]` across the dependency graph.

**By hand today.** The Rust side is about 40 lines against public API
and the Swift host about 100. The rest is guesswork: a staticlib drops
`#[link(kind = "framework")]`, so the author must know the base framework
list plus every SDK's; the capability → plist/entitlement mapping, the
SDK Swift staging and the weak-link rule are CLI-internal. `idealyst
build --ios` produces only the `.a`, and hard-codes `gpu: false`.

**Needs.**
- `idealyst::ios_entry!(my_app)` emitting the four exports, with
  `boot::ios` holding the boot sequence (UIKit, or GPU under the `gpu`
  feature). It cannot be `entry!`: iOS needs a `staticlib` with C
  exports, not `main`, and a crate type cannot vary by target. The
  packaging tool's `xcode` step generates the small crate that holds it
  under `target/`, as the CLI does today, so the app stays one crate
  (decision 3).
- A documented Xcode project template: the Swift host with its
  `applyFullscreen:` / `applyPointerLock:` contract, a Run Script phase
  that runs `cargo build --target …`, the weak-link flags.
- The packaging tool's `xcode` step: from `cargo metadata`, write an
  `.xcconfig` (frameworks, `-l`, search paths), the `Info.plist` and
  entitlements fragments, and the list of SDK Swift files to add. It
  reuses `capabilities::discover` and `frameworks::collect_ios_frameworks`,
  which already take any manifest path.

**Effort: M.** Macro and template S, the `xcode` step M.

### Android (views and GPU)

**What the CLI does.** A `cdylib` wrapper with JNI exports named from
the bundle id (`Java_<mangled id>_NativeBridge_{attach,detach,…}`) whose
`attach` repeats the install sequence (`AndroidBackend::new`,
`install_global_self`, scheduler, render loop) before
`backend_android::newcore::start`; a `.cargo/config.toml` pointing
`linker`/`ar` at the NDK (arm64, API 21, 16 KB pages). No Gradle: it
renders `MainActivity` / `NativeBridge` into the app's package, compiles
the backend's 55-file Kotlin runtime and the SDKs' `runtime_kotlin` with
`kotlinc`, resolves 29 pinned AndroidX artifacts itself, merges SDK
manifest fragments and `res`, and runs `aapt2` → `d8` → `zipalign` →
`apksigner` → `adb`. `MainActivity` carries a hidden contract (extends
`FragmentActivity`, forwards activity results, permission results, home
presses and `onNewIntent`); `configChanges` in the manifest is
load-bearing, because the backend assumes the activity is never
recreated. The GPU variant calls `host_android_gpu::attach`, whose own
exports already use a fixed package (`io.idealyst.gpu.RustGpuView`).

**By hand today.** Not realistic. Every app needs its own Rust exports
because the JNI names carry its bundle id; `newcore::start` needs the
install sequence done first; the Kotlin runtime sits in a version-hashed
cargo registry directory; and `backend/android/mobile/README.md`'s Gradle
recipe omits the AndroidX set, `NativeBridge`, the activity dispatches,
`configChanges` and every SDK contribution.

**Needs.**
- A fixed-package bridge (`io.idealyst.runtime.NativeBridge`, or
  `RegisterNatives` from `JNI_OnLoad`), so the exports live in the
  framework and no per-app name mangling exists. The GPU host is the
  model.
- An `IdealystActivity` base class in the Kotlin runtime holding every
  dispatch, and `backend_android::run_in_root(env, ctx, root, register,
  app)` mirroring iOS's `run_in_view`.
- A documented Gradle template (cargo-ndk or a cargo task, `jniLibs`,
  the AndroidX list exported as Gradle coordinates, the required manifest
  attributes).
- The packaging tool's `gradle` step: from `cargo metadata`, write one
  Gradle library module (Kotlin source dirs, the SDK manifest fragments
  for Gradle's own merger, `res`, `dependencies {}`).

The first two also shrink the CLI's own templates. **Effort: L**, about M
once the fixed-package bridge lands.

### Linux GTK

`host_gtk::run_with` is public and published, `crates/host/gtk/examples/welcome-gtk`
runs with `cargo run`, assets resolve through the cwd fallback and fonts
are embedded. The CLI does no packaging at all for Linux (no `.desktop`
file, icon, AppImage or deb). **Needs** a `gtk` facade arm. **Effort:
S.** Packaging is a separate decision that is the same for the CLI and
plain cargo (decision 6).

### Windows

The wrapper calls `host_win32::set_app_identity(bundle_id, name)` (the
AppUserModelID toasts need) and `run_with`, and copies
`[package.metadata.idealyst.windows] runtime-files` (today only the
webview SDK's `WebView2Loader.dll`) and SDK-built `artifacts` (a COM
server `cdylib`) next to the exe. No manifest or `.rc` is needed;
common controls v6 and DPI awareness are activated at runtime. By hand,
`run_with` works (`cargo run -p host-win32 --example smoke_min`); an app
that forgets `set_app_identity` gets no toasts, and one using the webview
SDK fails at runtime for the missing DLL. **Needs** a `win32` facade arm
that sets the identity from `AppConfig`, and the packaging tool's
`windows` step for the runtime files (a build script cannot see the final
exe directory reliably). **Effort: S.**

### Terminal

Works today: `idealyst = { features = ["terminal"] }`, `entry!`,
`cargo run`. The CLI still generates a wrapper, and its default differs:
it sets `cell_size = (8, 16)` when the manifest lists any non-terminal
target, where `entry!` leaves `None` unless the manifest sets it. Same
app, different layout depending on how it was built. **Needs** one
default, an example, and the CLI building the app crate directly.
**Effort: XS.** This is the model for the other native targets.

### Serverless (Lambda) and the app server

Both CLI-free in production already. The Lambda wrapper is
`let _force_link = <lib>::app; server_aws::run().await`, and
`crates/api/server-aws/examples/contact-form-lambda/src/bin/lambda.rs` is
that bin written by hand, built with `cargo lambda build --release
--arm64 --features server`. The app server is `server::router()` /
`server::serve(addr)` with a static-files fallback
(`docs/server-functions.md` §9); the CLI adds only dev wiring (`PORT`,
`WEB_DIST`, the dev stream and relay variables, server hot patching).
**Needs** docs that lead with the hand-written bin, the Dockerfile as a
snippet, and optionally a `server::force_link!` macro so the inventory
dead-strip trap cannot be hit. **Effort: S.**

### Remote component bundles

`build-remote` (`cargo rustc --crate-type cdylib --target wasm32 --cfg
idealyst_stream_guest`, then import checks, `requires` extraction,
metadata stamping and Ed25519 signing) is a release step for `idealyst
ota`, not an app build. A CLI-free path would be another step on the
packaging tool. **Effort: M**; out of the first slices (decision 6).

### Sim (wgpu phone / tablet / TV preview)

A dev preview. Its `variant-*` and painter crates are `publish = false`,
so it works only inside this repository even through the CLI. Proposed:
stays CLI-only and in-repo, and the CLI says so rather than failing in
registry mode.

## The packaging tool

Every target past the entry point needs the same two things: read the
app's dependency graph for `[package.metadata.idealyst.*]`, and write
files the platform's tools consume. The CLI does both today, inside
crates that are published but shaped around the CLI (`build-ios`,
`build-web`, `run-ios`, `run-android`, `run-macos`, `build-windows`,
`icon-gen`, `wasm-carve`).

Proposed: one small published crate, a library plus a binary, whose
steps each take a manifest path or an artifact and write output, with no
watching, serving beyond a static preview, Robot, catalog or hot reload:

| Step | Input | Output |
|---|---|---|
| `web` | the built `.wasm` | `pkg/`, and optionally a staged bundle (split, opt, `index.html`, fingerprint, service worker, icons, compression) |
| `xcode` | the app manifest | `.xcconfig`, `Info.plist` and entitlements fragments, SDK Swift file list, icon and splash catalogs |
| `gradle` | the app manifest | a Gradle library module with SDK Kotlin, manifest fragments, `res`, dependencies |
| `macos` | the built binary | `<Name>.app` with plist, icon, assets, SDK bundles; optional sign |
| `windows` | the built exe | runtime files and SDK artifacts beside it |
| `premint` | the app manifest | `premint.css` (via `premint_dump::run`) |

The CLI then calls the same library, so there is one implementation and
the CLI keeps only what is dev-only. Nicho chose this shape (decision 1).

## Found along the way

Filed or fixed separately; none of them waits on this proposal.

- **`--premint` panics on a registry-pinned app** (`premint-dump` is
  `publish = false`). Filed in Internal Bugs (#2864); fixed in slice 4.
- `crates/idealyst/Cargo.toml` says `boot::run` rejects two selected
  shells with `compile_error!`; no such arm exists. Added in slice 1.
- `crates/idealyst/src/lib.rs` says "`cargo build` produces the artifact
  for every platform"; true only for web and terminal today. Corrected
  in slice 1.
- The Android views wrapper mounts `<lib>::scene_app`; iOS and both GPU
  wrappers mount `<lib>::app`. One name. Fixed in slice 7 (`app`).
- `build-android`'s module docs say APK assembly is still to do;
  `run-android` builds signed APKs. `idealyst scaffold <platform>` is a
  stub (`todo("scaffold")`) that wrapper comments still point users to.
  `cmd/build.rs`'s header says `build --ios` runs xcodebuild; it produces
  only the staticlib. `run-ios/templates/project.pbxproj.dist.tmpl` is
  referenced nowhere.
- The Lambda wrapper does not follow `docs/registry.md`'s wrapper
  contract (shared target dir, no lock seeding, rewritten every run).

## Slices

Each slice lands with its regression test, its docs, and the CLI moved
onto the same code path.

1. **Facade shells for the desktop.** *(Built.)* `boot::{appkit, winit, gtk, win32}`
   behind `appkit` / `gpu` / `gtk` / `win32` features, lifted from the
   wrapper templates; the missing two-shell `compile_error!`; the Apple
   `<cwd>/assets` fallback; one terminal `cell_size` default.
   **Proof:** a compile-fail test for two shells; a per-shell example run
   with plain `cargo run` (macOS and Linux locally, Windows as a
   cross-compile check while Windows tests are on hold); a unit test for
   the Apple asset resolver's fallback.
2. **Server, Lambda, SSR, SSG docs, `export_site` and the axum adapter.**
   *(Built: `backend_ssr::newcore::export_site`, `backend_ssr::axum::router`,
   `docs/ssr.md`, `docs/serverless.md` and `docs/server-functions.md` §9.)*
   `backend_ssr::export_site`, the `src/bin/ssr.rs` template, an axum
   adapter that serves SSR beside `server::router()`, the Lambda and
   server docs led by the hand-written bin. **Proof:** an SSG test that
   exports an example and checks each route's `index.html` against the
   CLI's export; a test that one axum app answers a page route with
   server-rendered HTML and a server-function route with its result.
3. **The packaging tool, `web` step.** *(Built: crate `pack`, binary
   `idealyst-pack`, `docs/web-without-cli.md`; build-web's
   `package_wasm` / `stage_web_bundle`, which the CLI runs too. The
   `premint` step builds the app's own dump bin.)* Library entry points that take a
   `.wasm`, the binary, the `runner` recipe. **Proof:** an example built
   with `cargo build` + the tool and loaded in the headless browser,
   asserting the app mounted.
4. **Premint published.** *(Built, except the tool's `premint` step,
   which lands with the packaging tool in slice 3 on top of
   `premint_dump::run`.)* `premint-dump` published, `premint_dump::run`,
   the tool's `premint` step. Fixes the registry bug. **Proof:** a
   registry-mode premint build in the release checks.
5. **macOS and Windows packaging steps.** *(Built: `run_macos::bundle_app`,
   `build_windows::ship_beside_exe`, `idealyst-pack macos` / `windows`,
   `docs/desktop-without-cli.md`.)* The `run-macos` assembly and
   `build-windows` runtime-files logic made public behind the tool.
   **Proof:** the tool's `.app` matches the CLI's for an example
   (plist, resources, signature verifies).
6. **iOS.** *(Built: `idealyst::ios_entry!`, `idealyst::boot::ios`,
   `run_ios::xcode`, `idealyst-pack xcode build` / `project`,
   `docs/ios-without-cli.md`; the CLI's iOS wrappers boot through
   `boot::ios`.)* `ios_entry!`, `boot::ios`, the Xcode template, the `xcode`
   step (which generates the shim crate under `target/`). **Proof:** an example built from the template with `xcodebuild`
   for the simulator and launched; a unit test that the generated
   `.xcconfig` carries an SDK's frameworks.
7. **Android.** *(Built: `idealyst::android_entry!` over the fixed-package
   `io.idealyst.runtime.NativeBridge`, `idealyst::boot::android` (which
   holds the install sequence `run_in_root` was to hold, so the backend
   gained no entry point), `IdealystActivity`, `run_android::gradle`,
   `idealyst-pack gradle build` / `project`, `docs/android-without-cli.md`;
   the CLI's Android wrappers boot through `boot::android` and mount
   `app()`, and its generated `MainActivity` is a subclass of
   `IdealystActivity` over the same fixed-package bridge, adding only the
   launch-screen theme, keep-alive and status bar; the runtime-server client
   keeps its own Activity and bridge.)* Fixed-package bridge, `IdealystActivity`, `run_in_root`,
   the Gradle template, the `gradle` step. **Proof:** an example built
   with `./gradlew assembleDebug` and launched on an emulator; the CLI's
   APK path still passing its own tests.

## Decisions

Nicho's answers of 2026-12-10, in his words, relayed by the Idealyst
manager session:

1. **Packaging tool:** "I'm open to breaking the packaging tools out of
   the cli so people can build their own tools on top, while keeping the
   cli option available." So: the packaging code becomes a published
   library (and binary) others can build on, and the CLI stays a full
   option that calls the same code.
2. **CLI drops its native wrappers as the facade covers each target:**
   "If this is feasible, great." Feasibility is checked per target as
   each slice lands; iOS and Android keep a generated shim (see Q3).
3. **iOS entry:** "yes" to the revised recommendation below: the
   packaging tool's `xcode` step generates the shim under `target/`, so
   the app stays one crate. Android's `cdylib` takes the same answer.
   The question and its reasoning, as asked: Nicho asked whether the
   shim crate is a replacement for the CLI or required even with it, and
   said "I like that I can have one crate that runs everywhere."

   With the CLI nothing changes: it already generates the shim under
   `target/idealyst/<app>/ios/` and the author never sees it. The shim
   question is only about the hand-built Xcode path.

   *Recommendation (revised, accepted):* the packaging tool's `xcode` step
   generates the shim under `target/`, the way the CLI does, so the
   author owns one crate on every path. This is feasible with code that
   exists: `build_ios::generate_wrapper` writes the same crate today, and
   `build_ios::wrapper_lock` seeds its `Cargo.lock` from the app's, so the
   shim resolves the framework exactly as the app locked it (the
   "Generated wrappers" contract in `docs/registry.md`). The Xcode
   template's Run Script phase calls the step, which regenerates the shim
   only when its content changes and runs `cargo build` on it. The `xcode`
   step can also write the Xcode project itself (the CLI already renders
   one from `project.pbxproj.tmpl` for device and publish builds), so the
   author owns neither the shim nor the project unless they choose to.

   The cost is the one every generated wrapper carries: a second
   dependency graph, kept identical by lock seeding. A shim-free
   alternative exists if that ever matters: `cargo rustc --lib
   --crate-type staticlib` builds the app's own library as a staticlib
   (`build-remote` already uses `cargo rustc --crate-type cdylib` this
   way), with the four exports coming from one cfg-gated
   `idealyst::ios_entry!` line in the app's `lib.rs`. That still keeps one
   crate and one graph, but puts a platform line in `lib.rs`. Android's
   `cdylib` has the same choice and takes the same answer.
4. **SSR in production:** "Yes": slice 2 adds an axum adapter, so a
   production app serves SSR and its server functions from one process.
   `backend_ssr::serve` is tiny_http and documented as preview-only.
5. **Order:** "Ok." Slices 1–4, then 5, then iOS, then Android.
6. **Out of scope for now:** "Sure for now, once we have a paradigm all
   platforms should conform though." Linux packaging, remote component
   bundles and the sim preview stay out of the first slices, and join
   once the paradigm is set: each gets the same shape (an `idealyst::boot`
   entry, a packaging-tool step, the CLI calling that step).
