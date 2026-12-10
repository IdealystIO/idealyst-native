# Registering SDKs: the one hook

An SDK that renders its own element (a code block, a table, a canvas, a
map, a web view) ships a **scene payload**, and the payload needs a
handler installed on the scene `Registry` before the tree realizes. An app
installs every SDK's handler in one function:

```rust
use idealyst::{AllCaps, Registry}; // or runtime_core::{AllCaps, Registry}

pub fn register_scene_extensions<H: AllCaps + 'static>(registry: &mut Registry<H>) {
    codeblock::register(registry);
    table::register(registry);
    canvas_native::register(registry);
}
```

That is the whole registration surface. Every boot path calls this one
function with its own registry: the web boot, the native and GPU hosts,
the SSR/SSG renderer, and the dev recorder `idealyst dev` runs in its
default (runtime-server) mode. An app writes no per-target variant.

- **`H: AllCaps`** is the bound. Every host implements every capability
  trait (each one calls `register_builtins`, which is bounded on
  `AllCaps`), and every SDK's `register` asks for a subset, so this bound
  never grows as you add SDKs.
- **An app with no SDK payloads** still exports the hook, empty. The
  generated wrappers and `idealyst::entry!` name it.
- **Forgetting an SDK** fails loudly in two places. `idealyst lint` (and
  the MCP's `lint_project`) reports the `unregistered-sdk` rule for each
  payload SDK in `[dependencies]` that the hook never registers. At run
  time, realizing the payload panics, naming the SDK crate and the call:
  ``no handler registered for item payload codeblock::CodeBlockPrim (…) —
  it comes from the `codeblock` SDK: call `codeblock::register(registry)`
  from your app's `register_scene_extensions` …``.

## How one `register` serves every host

An SDK's `register<H>(registry: &mut Registry<H>)` is one generic
function on every target. It picks the handler the host can support in
two ways:

1. **By registry type, for a native leaf.** A handler that builds a
   `UIView`, an `NSView`, an Android `View` or a DOM node is
   backend-concrete. `register` downcasts `&mut Registry<H>` (it is
   `Any`, since `H: 'static`) to `Registry<IosBackend>`,
   `Registry<WebBackend>` and so on, and installs that leaf on a hit. A
   `cfg` alone cannot make this choice: `target_os = "macos"` is also
   true for an SSR render or a GPU app built on a Mac.
2. **By [`HostOutput`], for the kind of host.** Registration runs before
   any backend instance exists, so the kind of output is an associated
   const on a capability trait, `caps::AppEnvOps::OUTPUT`:

   | `HostOutput` | Hosts | What an SDK registers |
   |---|---|---|
   | `Live` (the default) | web DOM, UIKit, AppKit, GTK, Win32, Android, wgpu, terminal | its interactive handler |
   | `Document` | `backend-ssr` (hydrated later by the web bundle), `backend-email` | the element a hydrating client adopts; never probes hardware |
   | `Recorded` | the runtime-server dev recorder | what crosses the wire; the device mounts the real view |

   ```rust
   if H::OUTPUT == HostOutput::Document {
       canvas_core::register_ssr(registry); // a bare <canvas>
       return;
   }
   ```

   The branch is a constant, so it folds away and costs nothing at
   mount. canvas-native, canvas-vello and canvas3d-wgpu use it. vello
   also steps aside on `Recorded`, leaving canvas-native's handler,
   because the sidecar has no business probing a GPU.

Any other host gets the SDK's portable handler, or its "not supported"
placeholder (`ExternalOps::create_external`), so it never panics for want
of a handler. `docs/backend.md` and the `sdk-components` guide cover
writing one.

## A hand-written entry point per target

The hook is plain Rust, so an app built without the CLI passes it to the
same public host function the CLI's generated wrapper calls. What follows
is the *entry point*. Packaging (turning a `.wasm` into a loadable
`pkg/`, assembling `.app`/`.apk` bundles, signing) is separate; see
[`proposals/cli-independent-builds.md`](proposals/cli-independent-builds.md)
for what each target still needs from a tool.

**Web, terminal and the desktop shells (the facade).** `src/main.rs` is
one line:

```rust
idealyst::entry!(my_app);
```

`entry!` lifts `my_app::register_scene_extensions` into the
`SceneExtensions` impl `idealyst::boot::run` takes (bounded on
`SceneHost`, which is `AllCaps`). A hand-written equivalent on web is
`backend_web::newcore::start_in("#app", my_app::register_scene_extensions, my_app::app)`.

The target triple picks web. A native target needs one shell feature on
`idealyst`, and a shell counts only on the OS it runs on: `terminal` (any
desktop OS), `appkit` or `gpu` (macOS), `gtk` (Linux), `win32` (Windows).
An app that ships on several desktops selects one per OS:

```toml
[target.'cfg(target_os = "macos")'.dependencies]
idealyst = { version = "14", features = ["appkit"] }
[target.'cfg(target_os = "linux")'.dependencies]
idealyst = { version = "14", features = ["gtk"] }
[target.'cfg(target_os = "windows")'.dependencies]
idealyst = { version = "14", features = ["win32"] }
```

Two shells active on one target fail the build with a `compile_error!`;
features unify across a workspace, so that is how two apps asking for
different shells meet. Then `cargo run` opens the app in a 1024×768
window titled with `[package.metadata.idealyst.app] name`, and `asset!`
files resolve from `<exe dir>/assets` or `<cwd>/assets` (on macOS, from
the `.app` bundle first). `examples/desktop-shells` runs every shell this
way. The CLI's generated desktop and terminal wrappers boot through these
same `idealyst::boot::<shell>::run` functions, adding only dev wiring.

A debug AppKit build is faster with objc2's own debug assertions off,
which the CLI's wrapper sets and an app's workspace can set too:

```toml
[profile.dev.package.objc2]
debug-assertions = false
```

Each shell's boot is a public host function, so an app can also skip the
facade:

**SSR server and SSG export** (`backend-ssr` with `serve`):

```rust
// src/bin/ssr.rs
fn main() -> std::io::Result<()> {
    let config = backend_ssr::ServeConfig {
        bundle_module: Some("/pkg/my_app.js".into()), // the hydrating bundle
        static_dir: Some("dist/web".into()),
        extra_head: None,
        premint_css: None,
    };
    backend_ssr::newcore::serve(
        "127.0.0.1:8081",
        config,
        my_app::register_scene_extensions,
        my_app::app,
    )
}

// SSG: every literal route of the app's navigators.
let site = backend_ssr::newcore::render_all(my_app::register_scene_extensions, my_app::app);
```

The generic hook coerces to the `Fn(&mut Registry<SsrBackend>)` these
take. Build the client bundle with `idealyst/hydrate`.

macOS (AppKit):

```rust
fn main() {
    let opts = host_appkit::RunOptions { title: "My App".into(), ..Default::default() };
    host_appkit::run_with(my_app::app, opts, my_app::register_scene_extensions)
        .expect("app failed to start");
}
```

Linux (GTK) and Windows (Win32):

```rust
fn main() {
    let opts = host_gtk::RunOptions { title: "My App".into(), ..Default::default() };
    std::process::exit(host_gtk::run_with(opts, my_app::register_scene_extensions, my_app::app));
}
// Windows: the same with `host_win32::{run_with, RunOptions}`, after
// `host_win32::set_app_identity(bundle_id, name)` (toasts need it).
```

GPU desktop (`--gpu`): `host_winit::run_with(profile, skin,
my_app::register_scene_extensions, my_app::app)`.

**iOS and Android** boot from a platform host the app does not own (a
Swift `AppDelegate`, a Kotlin `Activity`) that calls into a Rust library.
The library's export passes the hook the same way: on iOS,
`unsafe { backend_ios::newcore::run_in_view(root_view, my_app::register_scene_extensions, my_app::app) }`
from the `ios_main(UIView*)` C entry, and on Android
`backend_android::newcore::start(backend, my_app::register_scene_extensions, my_app::app)`
from the JNI attach. The host projects and the JNI glue are what the CLI
still generates.

**Dev recorder** (CLI only: runtime-server mode is dev machinery):
`dev_server::sidecar::run_newcore(my_app::app, my_app::register_scene_extensions)`.

## Older apps: the per-target hooks

Before the one hook, apps also exported `register_ssr_scene_handlers`
(behind an `ssr` feature) for SSR/SSG and
`register_scene_extensions_recorder` (behind a `sidecar` feature, with a
`dev-server` dependency) for the dev recorder, and some carried a
cfg-gated `register_extensions(&mut Backend)` per target.

- `register_extensions` has not been called by any wrapper since the
  scene registry replaced the backend-held extension table. Delete it.
- For one release, the SSR and sidecar wrappers still call
  `register_ssr_scene_handlers` / `register_scene_extensions_recorder`
  when the app exports one. They detect it by parsing the app's lib root
  (`[lib] path`, default `src/lib.rs`) with `syn` at wrapper-generation
  time: a top-level `pub fn` with that name, or a `pub use … as` that
  exports it (`build_ios::app_hooks`). Otherwise they call
  `register_scene_extensions`, and they enable the app's `ssr` / `sidecar`
  feature only when the app declares it. To migrate, delete both hooks,
  the `sidecar` feature and the optional `dev-server` dependency, and make
  sure `register_scene_extensions` is generic (`H: AllCaps + 'static`) and
  registers every SDK the old hooks did. Drop `canvas_core::register_ssr`
  from SSR code: the renderer crates' `register` installs it on SSR.

[`HostOutput`]: ../crates/runtime/vocabulary/src/caps/app.rs
