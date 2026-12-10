//! Android build orchestration for `idealyst build android`.
//!
//! Same shape as [`build-ios`](../build_ios/index.html): the user's
//! app crate is platform-agnostic (just `pub fn app() -> Element`),
//! and we generate an ephemeral wrapper crate that adds the
//! Android-specific bits — `cdylib` crate-type, `jni` glue,
//! `backend-android` dep, and JNI entry points the Kotlin side
//! calls via `NativeBridge.attach(context, root)`. The wrapper
//! lives at:
//!
//! ```text
//! <workspace>/target/idealyst/<project>/android/wrapper/
//! ```
//!
//! Unlike iOS, Android cross-compilation needs the NDK's linker —
//! a stock `cargo build --target aarch64-linux-android` will fail
//! at link time without it. We sidestep `cargo-ndk` (which a user
//! might not have installed) by generating the wrapper's own
//! `.cargo/config.toml` that points `linker` + `ar` at the NDK's
//! Clang wrapper directly. `ANDROID_NDK_HOME` is the one
//! environment variable we require; we resolve the prebuilt
//! toolchain directory from it.
//!
//! ## JNI symbol naming
//!
//! The Kotlin side defines `package <bundle_id>; object NativeBridge`
//! and expects native methods named
//! `Java_<bundle_id_mangled>_NativeBridge_attach` (and `..._detach`).
//! We bake the bundle-id-derived prefix into the generated wrapper
//! by running it through [`bundle_id_to_jni_package`], which applies
//! the JNI Native Method Naming spec: `.` → `_` (segment separator),
//! `_` → `_1` (underscore in a segment), `$` → `_00024` (inner-class
//! marker). So `com.example.nicho_portfolio` becomes
//! `com_example_nicho_1portfolio`, matching what the Kotlin runtime
//! mangler produces for `NativeBridge.attach` in that package.
//!
//! What's still TODO before this produces a runnable Android app:
//!
//! - APK assembly. Today this returns the path to the `.so`; a
//!   future `run-android` will mirror `run-ios`: generate Kotlin
//!   sources + AndroidManifest.xml, run `aapt2`/`d8`/`apksigner`
//!   directly, push to device via `adb`.
//! - Additional architectures (`armeabi-v7a`, `x86_64`) for
//!   broader emulator/device coverage. Today: arm64-v8a only.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use build_ios::{
    build_wrapper, parse_manifest, seed_wrapper_lockfile, target_gc, write_if_changed,
    FrameworkSource, Manifest,
};

#[derive(Clone, Debug)]
pub struct BuildOptions {
    /// Build with `--release`. Default: debug. Release builds are
    /// dramatically smaller (the framework + backend-android come
    /// to ~60MB in debug, ~5MB in release) and worth running before
    /// any actual device install testing.
    pub release: bool,
    /// Minimum Android API level the produced `.so` targets. NDK
    /// ships per-API clang wrappers (`aarch64-linux-android21-clang`,
    /// `..-android24-clang`, etc.); we pick the matching one.
    /// Android 21 (Lollipop) covers >99% of devices in 2026.
    pub api_level: u32,
    /// Whether the wrapper hosts the user's `app()` locally
    /// ([`BuildMode::Local`]) or acts as a thin runtime-server client
    /// ([`BuildMode::RuntimeServer`]). runtime-server-mode wrappers don't depend on the
    /// user crate at all — they delegate to
    /// `backend_android::runtime_server::{attach, drain, detach}` and let the
    /// dev-host run the reactive tree.
    pub mode: BuildMode,
    /// Where the wrapper Cargo.toml sources framework crates from.
    /// runtime-server mode requires `Workspace` because the runtime-server-host build crate
    /// must come out of the framework workspace's `target/`.
    pub source: FrameworkSource,
    /// Cargo features to enable on the cargo invocation. Forwarded
    /// as `--features <list>`. Used by `idealyst dev` to pass `dev`
    /// (→ `runtime-core/dev` + `runtime-shared/robot`) so the Robot
    /// bridge auto-starts.
    pub user_features: Vec<String>,
}

/// Which kind of cdylib wrapper to generate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildMode {
    /// User's `app()` runs in-process. Wrapper depends on the user
    /// crate and exports `Java_<pkg>_NativeBridge_attach(ctx, root)`
    /// + `_detach()`.
    Local,
    /// Thin runtime-server client. Wrapper imports `backend-android` with
    /// `runtime-server` on, doesn't depend on the user crate, exports
    /// `Java_<pkg>_NativeBridge_attachRuntimeServer(ctx, root, appId)` +
    /// `_drainRuntimeServer()` + `_detach()`. UI runs on the dev-host;
    /// commands stream over a WebSocket at the URL the CLI bakes into
    /// the manifest.
    RuntimeServer,
    /// User's `app()` runs in-process and every pixel is drawn by the GPU
    /// renderer (`host-android-gpu` + `render-wgpu`): `--android --gpu`.
    /// Same JNI exports and `.so` name as [`BuildMode::Local`], so the
    /// Java glue is unchanged; `attach` fills the root `ViewGroup` with the
    /// shell's `RustGpuView`.
    Gpu,
}

// No `Default` impl — `source` has no sensible default; the CLI
// constructs it via `FrameworkSource::detect`.

#[derive(Debug)]
pub struct BuildArtifact {
    /// Path to the produced `lib<project>_android.so`. Ready to be
    /// packaged into an APK under `lib/<abi>/`.
    pub dylib: PathBuf,
    /// Rust target triple the cdylib was built for.
    pub target_triple: &'static str,
    /// Android ABI directory name the `.so` belongs in inside an
    /// APK (`arm64-v8a`, `armeabi-v7a`, …). Matches `target_triple`.
    pub abi: &'static str,
    /// Wrapper crate directory.
    pub wrapper_dir: PathBuf,
    /// JNI package prefix the generated wrapper exports (e.g.
    /// `io_idealyst_docs`). The Kotlin side's package must
    /// match this (with dots in place of underscores) for the
    /// runtime lookup to find `NativeBridge.attach` / `detach`.
    pub jni_package: String,
}

pub fn build(project_dir: &Path, opts: BuildOptions) -> Result<BuildArtifact> {
    let project_dir = fs::canonicalize(project_dir)
        .with_context(|| format!("resolve project dir {}", project_dir.display()))?;
    let manifest = parse_manifest(&project_dir)?;

    // runtime-server mode reaches into the framework workspace's `target/` for
    // the host's hotpatch builder (`build-runtime-server`); it can't be wired
    // through git deps. Fail loudly rather than producing a wrapper
    // that won't compile.
    if matches!(opts.mode, BuildMode::RuntimeServer) && !opts.source.is_workspace() {
        anyhow::bail!(
            "android runtime-server mode requires an in-tree idealyst framework checkout. \
             Run from inside the workspace, or set IDEALYST_FRAMEWORK_PATH."
        );
    }

    let ndk_home = std::env::var("ANDROID_NDK_HOME")
        .map(PathBuf::from)
        .map_err(|_| anyhow::anyhow!(
            "ANDROID_NDK_HOME is not set — point it at your NDK install \
             (e.g. ~/Library/Android/sdk/ndk/<version>/)"
        ))?;
    if !ndk_home.is_dir() {
        anyhow::bail!(
            "ANDROID_NDK_HOME={} does not exist or isn't a directory",
            ndk_home.display()
        );
    }
    let toolchain_bin = ndk_toolchain_bin(&ndk_home)?;

    let jni_package = bundle_id_to_jni_package(manifest.app.require_bundle_id()?)?;
    let target_triple = "aarch64-linux-android";
    let abi = "arm64-v8a";

    // runtime-server and Local wrappers live in sibling dirs so cargo's build
    // cache doesn't get confused by their (different) feature
    // resolutions of `backend-android`.
    let wrapper_subdir = match opts.mode {
        BuildMode::Local => "android/wrapper",
        BuildMode::Gpu => "android-gpu/wrapper",
        BuildMode::RuntimeServer => "android-runtime-server/wrapper",
    };
    let wrapper_dir = opts
        .source
        .wrapper_root(&project_dir)
        .join(&manifest.name)
        .join(wrapper_subdir);
    generate_wrapper(
        &wrapper_dir,
        &project_dir,
        &opts.source,
        &manifest,
        &jni_package,
        &toolchain_bin,
        target_triple,
        opts.api_level,
        opts.mode,
    )?;

    let target_dir = wrapper_target_dir(&wrapper_dir);
    cargo_build(
        &wrapper_dir,
        &target_gc::BuildSpec::wrapper(&target_dir, Some(target_triple), opts.release, &opts.user_features),
        &opts.user_features,
    )?;

    let profile = if opts.release { "release" } else { "debug" };
    let dylib_name = match opts.mode {
        BuildMode::Local | BuildMode::Gpu => format!("lib{}_android_wrapper.so", manifest.lib_name),
        BuildMode::RuntimeServer => format!("lib{}_android_aas_wrapper.so", manifest.lib_name),
    };
    // The wrapper's private target dir — see `wrapper_target_dir`.
    let dylib = target_dir
        .join(target_triple)
        .join(profile)
        .join(&dylib_name);

    if !dylib.is_file() {
        anyhow::bail!(
            "cargo build reported success but {} was not produced",
            dylib.display(),
        );
    }

    Ok(BuildArtifact {
        dylib,
        target_triple,
        abi,
        wrapper_dir,
        jni_package,
    })
}

// ---------------------------------------------------------------------------
// NDK toolchain resolution
// ---------------------------------------------------------------------------

/// Locate the prebuilt toolchain `bin/` directory inside an NDK
/// install. NDK r25+ ships `darwin-x86_64` (runs via Rosetta on
/// Apple Silicon) and newer revisions ship `darwin-arm64` natively.
/// We probe both; whichever exists wins. Linux/Windows hosts get
/// the analogous probe.
fn ndk_toolchain_bin(ndk_home: &Path) -> Result<PathBuf> {
    let prebuilt = ndk_home.join("toolchains/llvm/prebuilt");
    // Listed in preference order — match the host arch first when
    // the NDK ships a native build, otherwise fall back to x86_64
    // (which works under Rosetta on Apple Silicon).
    let candidates: &[&str] = if cfg!(target_os = "macos") {
        &["darwin-arm64", "darwin-x86_64"]
    } else if cfg!(target_os = "linux") {
        &["linux-x86_64"]
    } else if cfg!(target_os = "windows") {
        &["windows-x86_64"]
    } else {
        &[]
    };
    for c in candidates {
        let p = prebuilt.join(c).join("bin");
        if p.is_dir() {
            return Ok(p);
        }
    }
    anyhow::bail!(
        "could not find a prebuilt toolchain under {}. \
         Tried: {:?}. Is the NDK install complete?",
        prebuilt.display(),
        candidates
    )
}

// ---------------------------------------------------------------------------
// JNI package derivation
// ---------------------------------------------------------------------------

/// Translate a reverse-DNS bundle id (`com.example.nicho_portfolio`)
/// into the JNI symbol prefix (`com_example_nicho_1portfolio`),
/// honoring the JNI Native Method Naming spec:
///
/// - `_` → `_1`   (so a Java package segment `nicho_portfolio`
///   doesn't collide with the package-separator we emit for `.`).
/// - `$` → `_00024`  (inner-class separator; never appears in a
///   package name in practice, included for spec completeness).
/// - `.` → `_`   (package separator).
///
/// Escapes are applied BEFORE the dot→underscore pass so the
/// emitted `_` for a `.` stays a bare `_` (the segment separator),
/// while `_` characters that came from the bundle id itself end
/// up as `_1`. Without this both look the same on the Rust side
/// and `Java_com_example_nicho_portfolio_NativeBridge_attachRuntimeServer`
/// fails to dlsym because the Kotlin runtime mangles the same
/// method as `Java_com_example_nicho_1portfolio_NativeBridge_…`.
fn bundle_id_to_jni_package(bundle_id: &str) -> Result<String> {
    if bundle_id.is_empty() {
        anyhow::bail!("bundle id is empty");
    }
    let escaped: String = bundle_id
        .chars()
        .flat_map(|c| match c {
            '_' => "_1".chars().collect::<Vec<_>>(),
            '$' => "_00024".chars().collect::<Vec<_>>(),
            other => vec![other],
        })
        .collect();
    Ok(escaped.replace('.', "_"))
}

// ---------------------------------------------------------------------------
// Wrapper generation
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn generate_wrapper(
    wrapper_dir: &Path,
    project_dir: &Path,
    source: &FrameworkSource,
    manifest: &Manifest,
    jni_package: &str,
    toolchain_bin: &Path,
    target_triple: &str,
    api_level: u32,
    mode: BuildMode,
) -> Result<()> {
    fs::create_dir_all(wrapper_dir.join("src"))
        .with_context(|| format!("create {}", wrapper_dir.display()))?;
    fs::create_dir_all(wrapper_dir.join(".cargo"))
        .with_context(|| format!("create {}", wrapper_dir.join(".cargo").display()))?;

    let wrapper_name = wrapper_package_name(manifest, mode);
    // `runtime-core` + `runtime-shared` as DIRECT deps so the wrapper's
    // own `dev` feature can map onto them (cargo resolves `<dep>/<feat>`
    // only for direct dependencies): the facade carries the catalog
    // anchor + emission gate, runtime-shared the substrate names the JNI
    // bridge spells directly (`robot::bridge`, `set_initial_path`).
    let runtime_core_dep = source.dep("crates/runtime/core", &[]);
    let shared_dep = source.dep("crates/runtime/shared", &[]);
    // `async-driver` brings in `spawn_detached` + the executor wiring
    // backend-android installs through `install_render_loop`. Without
    // it the framework's `spawn_detached` is a no-op and any async path
    // (the website's `Simulator` calling `host_wgpu::mount(...).await`,
    // SDK code awaiting GPU init) silently never resolves — the
    // simulator's wgpu surface stays blank. Mirrors the iOS wrapper,
    // whose backend-ios-mobile dep enables `async-driver` for the same
    // reason.
    let bandroid_local_dep =
        source.dep("crates/backend/android/mobile", &["async-driver"]);
    let bandroid_aas_dep = source.dep(
        "crates/backend/android/mobile",
        &["runtime-server", "async-driver"],
    );
    // First-party SDKs linked into the runtime-server client (code
    // block, table). They depend on
    // `backend-android-mobile`, so the backend can't depend on them
    // (Cargo cycle) — they're pulled in here at the generated wrapper,
    // which sits above both. Nothing registers them client-side: their
    // scene handlers run on the host (see `attachRuntimeServerUrl` below).
    //
    // Resolved only for the runtime-server wrapper, the one that names
    // them; a local build links the app's own SDK graph instead.
    let (codeblock_dep, table_dep) = match mode {
        BuildMode::RuntimeServer => (
            source.dep("crates/sdk/client/codeblock", &[]),
            source.dep("crates/sdk/client/table", &[]),
        ),
        BuildMode::Local | BuildMode::Gpu => Default::default(),
    };

    let cargo_toml = match mode {
        BuildMode::Local => format!(
            r#"# GENERATED by `idealyst build android`. Do not edit — rewritten
# every build. Run `idealyst scaffold android` to materialize an
# editable copy of this wrapper into your repo (once that command
# lands).

# Empty `[workspace]` declares this wrapper as a standalone project
# even though it physically lives under the main workspace's
# `target/idealyst/...`. Without it, cargo refuses to build because
# the parent Cargo.toml has `[workspace]` and would otherwise claim
# this directory as a member.
[workspace]

[package]
name = "{wrapper_name}"
version = "0.0.1"
edition = "2021"

[lib]
# `cdylib` is what `System.loadLibrary("..._android_wrapper")` on the
# Kotlin side resolves. Loading the .so also fires the Rust runtime's
# `JNI_OnLoad` (supplied by the `jni` crate), which caches the
# `JavaVM` so the backend can attach threads on demand.
crate-type = ["cdylib"]

[features]
# `idealyst dev` builds with `--features dev`: the catalog + automation
# surface (`runtime-core/dev`), the bridge TRANSPORT (`runtime-shared/robot`,
# which makes `robot::bridge::set_app_identity` in the JNI bridge resolve),
# and `backend-android-mobile/robot` — the boot-time `install_robot_env`
# that points the bridge at the registry the mount fills. Without that one
# every element verb answered from an empty registry.
dev = ["runtime-core/dev", "runtime-shared/robot", "backend-android-mobile/robot"]

[dependencies]
runtime-core = {runtime_core_dep}
runtime-shared = {shared_dep}
{user_name} = {user_dep}

[target.'cfg(target_os = "android")'.dependencies]
backend-android-mobile = {bandroid_dep}
jni = "0.21"
log = "0.4"
"#,
            runtime_core_dep = runtime_core_dep,
            shared_dep = shared_dep,
            bandroid_dep = bandroid_local_dep,
            user_name = manifest.name,
            // Plain path dep on the user crate: the app's own defaults
            // select its feature set, and there is one core.
            user_dep = format!("{{ path = \"{}\" }}", project_dir.display()),
        ),
        BuildMode::Gpu => format!(
            r#"# GENERATED by `idealyst build android --gpu`. Do not edit — rewritten
# every build.

# Empty `[workspace]`: a standalone project under the main workspace's
# `target/idealyst/...`.
[workspace]

[package]
name = "{wrapper_name}"
version = "0.0.1"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[features]
# `idealyst dev` builds with `--features dev`. As in the local wrapper the
# third feature is load-bearing: `host-android-gpu/robot` turns on
# `render-wgpu/robot`, which points the bridge at the registry the mount
# fills, and registers the live `screenshot` verb.
dev = ["runtime-core/dev", "runtime-shared/robot", "host-android-gpu/robot"]

[dependencies]
runtime-core = {runtime_core_dep}
runtime-shared = {shared_dep}
{user_name} = {user_dep}

[target.'cfg(target_os = "android")'.dependencies]
# Carries `io.idealyst.gpu.RustGpuView` in its `runtime_kotlin` metadata,
# which the APK build compiles in.
host-android-gpu = {shell_dep}
render-wgpu = {wgpu_dep}
jni = "0.21"
log = "0.4"
"#,
            runtime_core_dep = runtime_core_dep,
            shared_dep = shared_dep,
            user_name = manifest.name,
            user_dep = format!("{{ path = \"{}\" }}", project_dir.display()),
            shell_dep = source.dep("crates/gpu-backend/host/android-gpu", &[]),
            wgpu_dep = source.dep("crates/gpu-backend/engine", &[]),
        ),
        BuildMode::RuntimeServer => format!(
            r#"# GENERATED by `idealyst build android` (runtime-server mode). Do not edit —
# rewritten every build. Unlike the local wrapper, this one doesn't
# depend on the user crate at all: the runtime-server client renders whatever
# the dev-host sends over the wire, not the in-process `app()`.

[workspace]

[package]
name = "{wrapper_name}"
version = "0.0.1"
edition = "2021"

[lib]
crate-type = ["cdylib"]

[features]
# Same dev surface as the local wrapper (see its `[features]` block).
dev = ["runtime-core/dev", "runtime-shared/robot"]

[dependencies]
runtime-core = {runtime_core_dep}
runtime-shared = {shared_dep}

[target.'cfg(target_os = "android")'.dependencies]
# `runtime-server` feature on backend-android compiles in the cross-platform
# `RuntimeServerShell` from dev-client and exposes `backend_android::runtime_server::{{attach,
# drain, detach}}` Rust helpers — the JNI bridge below is a thin
# trampoline over those.
backend-android-mobile = {bandroid_dep}
# First-party SDKs bundled into the runtime-server client so their
# native chrome renders over the wire on device. The JNI bridge below
# registers them on the RS client backend via
# `attach_with_url_with_register`.
codeblock = {codeblock_dep}
table = {table_dep}
jni = "0.21"
log = "0.4"
"#,
            runtime_core_dep = runtime_core_dep,
            shared_dep = shared_dep,
            bandroid_dep = bandroid_aas_dep,
            codeblock_dep = codeblock_dep,
            table_dep = table_dep,
        ),
    };

    let lib_rs = match mode {
        BuildMode::Local => format!(
            r#"//! GENERATED by `idealyst build android`. JNI bridge that mounts
//! `{lib}::app()` underneath the Android `ViewGroup` the Kotlin side
//! hands us via `NativeBridge.attach(context, root)`. The exported
//! symbols' fully-qualified names — `Java_{jni}_NativeBridge_attach`
//! and `..._detach` — must match the Kotlin side's
//! `package {kotlin_pkg}; object NativeBridge`.

#![cfg(target_os = "android")]

use backend_android::AndroidBackend;
use jni::objects::{{JClass, JObject, JString}};
use jni::JNIEnv;
use std::cell::RefCell;
use std::rc::Rc;

/// Attach the framework to an Android `Context` + a parent
/// `ViewGroup`. Idempotent: re-calling tears the previous tree down
/// before building a new one.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_attach<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
    root: JObject<'local>,
) {{
    let attach_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{
        let context_global = env.new_global_ref(&context).expect("new_global_ref context");
        let root_global = env.new_global_ref(&root).expect("new_global_ref root");

        // Register the project's identity for the Robot bridge's
        // discovery registration. The bridge thread reads it when it
        // binds and registers. No-op without `dev`.
        #[cfg(feature = "dev")]
        {{
            ::runtime_shared::robot::bridge::set_app_identity(
                ::runtime_shared::robot::bridge::AppIdentity {{
                    name: "{app_name}".to_string(),
                    bundle_id: Some("{bundle_id}".to_string()),
                    project_root: ::std::option::Option::None,
                }},
            );
        }}

        let backend = Rc::new(RefCell::new(AndroidBackend::new(
            context_global,
            root_global,
        )));
        // Install a `Weak` self-handle so cross-platform animation
        // drivers can reach the backend through `backend_android::set_animated_*`
        // without threading the `Rc<RefCell<>>` through every closure.
        // Same shape as `backend_ios::install_global_self`. Must be
        // called BEFORE `mount`, because `app()` subscribes the AVs
        // synchronously inside `mount`.
        backend_android::install_global_self(Rc::downgrade(&backend));
        // Main-Looper-backed scheduler so `after_ms` /
        // `schedule_microtask` delay correctly. Without it
        // `after_ms` fires the callback synchronously at call
        // time, which breaks the long-press recognizer and
        // every other timer-driven feature.
        backend_android::install_scheduler();
        // Install the Choreographer-driven raf-loop so
        // `runtime_core::driver::render_loop(...)` callbacks fire
        // each vsync. Required by anything that drives per-frame
        // work through the driver: the website's `Simulator`
        // component (host-android-mobile's wgpu render-loop), the
        // welcome scaffold's planet animation, etc. Without it
        // those callbacks register but never run — symptom: the
        // embedded wgpu preview stays blank because draw_frame is
        // never invoked.
        backend_android::install_render_loop();
        // Mount the project's `scene_app()` scene tree through the
        // vocabulary registry. `newcore::start` owns everything from
        // "backend is wired to the host ViewGroup" onward and retains
        // the mounted app in its own slot (torn down by `newcore::detach_activity`
        // when this Activity is destroyed). The user crate's registry-generic
        // `register_scene_extensions` seam runs after
        // `register_builtins` — this is how SDK payload handlers
        // register their per-backend implementations, and an
        // unregistered payload panics at realize.
        backend_android::newcore::start(
            backend,
            {lib}::register_scene_extensions,
            {lib}::scene_app,
        );

        // Start the Robot bridge AFTER the mount: both entry points end
        // in `schedule_periodic_poll()`, which drains the bridge's command
        // queue on the main Looper and needs the scheduler installed above.
        // A relay URL (`setRobotRelayUrl`, from the manifest meta-data
        // `idealyst dev` bakes in + `adb reverse`) means dial the host
        // relay; otherwise bind a device-local listener. Same choice the
        // iOS / macOS / Linux / Windows wrappers make. Once per process:
        // an Activity recreation re-attaches but keeps the bridge.
        #[cfg(feature = "dev")]
        {{
            static BRIDGE_STARTED: ::std::sync::Once = ::std::sync::Once::new();
            BRIDGE_STARTED.call_once(|| {{
                match ::runtime_shared::robot::bridge::relay_url_from_env() {{
                    Some(url) => ::runtime_shared::robot::bridge::start_relay_client(url),
                    None => ::runtime_shared::robot::bridge::start_auto_polling(
                        ::runtime_shared::robot::bridge::DEFAULT_PORT,
                    ),
                }}
            }});
        }}

        log::info!("idealyst: attach complete");
    }}));
    // A swallowed panic here means "app launches to a blank screen
    // with NO log line" — the worst debugging surface there is (a
    // silent no-mount hid a real boot bug during the scene-boot
    // bring-up). Log the payload; the process stays alive (unwinding
    // across the JNI boundary is UB, so we cannot rethrow).
    if let Err(payload) = attach_result {{
        let msg = payload
            .downcast_ref::<&'static str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<panic payload not a string>".to_string());
        log::error!("idealyst: attach PANICKED — nothing was mounted: {{msg}}");
    }}
}}

/// `MainActivity.onDestroy`. `newcore::detach_activity` unmounts the app (realized
/// tree, flush driver, world) only if `activity` is the Activity it was
/// mounted for: Android may create a new Activity before destroying the
/// old one, and the old one's late `onDestroy` must not unmount the new app.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_detach<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    activity: JObject<'local>,
) {{
    backend_android::newcore::detach_activity(&env, &activity);
}}

/// MainActivity.onConfigurationChanged trampoline. Triggers a
/// framework layout pass so rotation / multi-window / density
/// changes reflow against the host root's new dimensions. The
/// manifest's `android:configChanges` declaration keeps the Activity
/// alive across these events; this notify is how the framework
/// hears about them.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_notifyConfigChanged<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {{
    backend_android::notify_config_changed();
}}

{shared}"#,
            shared = shared_jni_exports(jni_package, "backend_android::newcore::deliver_inbound_link(&url);"),
            lib = manifest.lib_name,
            jni = jni_package,
            kotlin_pkg = manifest.app.require_bundle_id()?,
            app_name = manifest.name,
            bundle_id = manifest.app.require_bundle_id()?,
        ),
        BuildMode::Gpu => format!(
            r#"//! GENERATED by `idealyst build android --gpu`. JNI bridge that mounts
//! `{lib}::app()` full screen in the `ViewGroup` the Kotlin side hands
//! us via `NativeBridge.attach(context, root)`, drawn by the GPU renderer
//! through `host_android_gpu::attach`. The exports match the local
//! wrapper's (`package {kotlin_pkg}; object NativeBridge`).

#![cfg(target_os = "android")]

use jni::objects::{{GlobalRef, JClass, JObject, JString}};
use jni::JNIEnv;
use std::cell::RefCell;
use std::rc::Rc;

thread_local! {{
    /// The running app and the Activity it was attached for.
    static APP: RefCell<Option<(GlobalRef, host_android_gpu::GpuApp)>> = const {{ RefCell::new(None) }};
}}

/// Attach the app to the Activity's root `ViewGroup`. Re-attaching (a new
/// Activity) stops the previous app first.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_attach<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
    root: JObject<'local>,
) {{
    let attach_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{
        #[cfg(feature = "dev")]
        {{
            ::runtime_shared::robot::bridge::set_app_identity(
                ::runtime_shared::robot::bridge::AppIdentity {{
                    name: "{app_name}".to_string(),
                    bundle_id: Some("{bundle_id}".to_string()),
                    project_root: ::std::option::Option::None,
                }},
            );
        }}

        if let Some((_, app)) = APP.with(|slot| slot.borrow_mut().take()) {{
            app.stop(&mut env);
        }}
        let activity = env.new_global_ref(&context).expect("new_global_ref context");
        let skin = Rc::new(host_android_gpu::NativeSkin::new(::runtime_shared::Platform::Android));
        let app = host_android_gpu::attach(
            &mut env,
            &context,
            &root,
            skin,
            {lib}::register_scene_extensions,
            || {lib}::app(),
        );
        APP.with(|slot| *slot.borrow_mut() = Some((activity, app)));

        // Start the Robot bridge after `attach`, which installs the
        // scheduler that drains the bridge's command queue. Once per
        // process: an Activity recreation re-attaches but keeps the bridge.
        #[cfg(feature = "dev")]
        {{
            static BRIDGE_STARTED: ::std::sync::Once = ::std::sync::Once::new();
            BRIDGE_STARTED.call_once(|| {{
                match ::runtime_shared::robot::bridge::relay_url_from_env() {{
                    Some(url) => ::runtime_shared::robot::bridge::start_relay_client(url),
                    None => ::runtime_shared::robot::bridge::start_auto_polling(
                        ::runtime_shared::robot::bridge::DEFAULT_PORT,
                    ),
                }}
            }});
        }}

        log::info!("idealyst: GPU attach complete");
    }}));
    // Unwinding across JNI is UB; log the payload so a blank screen has
    // a cause in logcat.
    if let Err(payload) = attach_result {{
        let msg = payload
            .downcast_ref::<&'static str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<panic payload not a string>".to_string());
        log::error!("idealyst: attach PANICKED — nothing was mounted: {{msg}}");
    }}
}}

/// `MainActivity.onDestroy`: stop the app only if `activity` is the one it
/// was attached for. Android may create the new Activity before destroying
/// the old one, and the old one's late `onDestroy` must not stop the new app.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_detach<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    activity: JObject<'local>,
) {{
    let current = APP.with(|slot| {{
        let slot = slot.borrow();
        slot.as_ref().map(|(a, _)| env.is_same_object(a.as_obj(), &activity).unwrap_or(false))
    }});
    if current == Some(true) {{
        if let Some((_, app)) = APP.with(|slot| slot.borrow_mut().take()) {{
            app.stop(&mut env);
        }}
    }}
}}

/// `MainActivity.onConfigurationChanged`. The shell resizes from its
/// surface's own `surfaceChanged`, so there is nothing to do here.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_notifyConfigChanged<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {{
}}

{shared}"#,
            shared = shared_jni_exports(
                jni_package,
                "runtime_shared::inbound_link::deliver(&url);\n            render_wgpu::newcore::schedule_flush();",
            ),
            lib = manifest.lib_name,
            jni = jni_package,
            kotlin_pkg = manifest.app.require_bundle_id()?,
            app_name = manifest.name,
            bundle_id = manifest.app.require_bundle_id()?,
        ),
        BuildMode::RuntimeServer => format!(
            r#"//! GENERATED by `idealyst build android` (runtime-server mode). JNI trampolines
//! over `backend_android::runtime_server::{{attach_with_url, drain, detach}}`.
//! The dev-host runs the user's reactive tree; this side just feeds
//! incoming wire commands into an `RuntimeServerClient<AndroidBackend>` on the
//! UI thread.

#![cfg(target_os = "android")]

use jni::objects::{{JClass, JObject, JString}};
use jni::JNIEnv;

/// Stand up the runtime-server client against the dev-server URL the
/// CLI baked into the manifest's `IdealystRuntimeServerUrl` meta-data
/// entry. The Activity reads that value from the manifest and passes
/// it here.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_attachRuntimeServerUrl<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    context: JObject<'local>,
    root: JObject<'local>,
    url: JString<'local>,
) {{
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{
        let url_str: String = match env.get_string(&url) {{
            Ok(s) => s.into(),
            Err(e) => {{
                log::error!("attachRuntimeServerUrl: bad url JString: {{}}", e);
                return;
            }}
        }};
        // No client-side SDK registration. An SDK
        // primitive is a scene payload whose handler installs on a
        // `runtime_scene::Registry<H>`, and in runtime-server mode the
        // scene is realized on the HOST against
        // `Registry<WireRecordingBackend>` (the dev-server sidecar calls
        // the app's `register_scene_extensions` with it). So the handler
        // already ran server-side and what arrives here is ordinary
        // primitive commands — there is nothing for the client to
        // register. (Delta, hot-reload only: an SDK that type-dispatches to a
        // backend-CONCRETE handler — e.g. `codeblock`'s native Android
        // mount — renders its portable variant here, because the
        // registry it sees is the recorder's. Local device builds go
        // through `register_scene_extensions` and are unaffected.)
        backend_android::runtime_server::attach_with_url_with_register(
            &mut env,
            context,
            root,
            &url_str,
            |_backend| {{}},
        );
    }}));
}}

/// UI-thread drain. Pulls pending `DevToApp` messages off the
/// worker thread's channel and applies them through the
/// `RuntimeServerClient<AndroidBackend>`. Called from the Kotlin Handler tick
/// every ~16ms; cheap when idle.
///
/// JNI exception cleanup: a panic inside the drain (typically from
/// a JNI call returning `Err(JavaException)`) is caught and logged
/// by the panic hook in `backend_android::aas`, but the pending
/// Java exception remains set on `JNIEnv`. If we returned with that
/// exception unhandled, ART would crash the process the moment Java
/// resumed. We clear it here at the boundary — the cost is
/// swallowing the exception silently, but the panic hook already
/// logged the underlying cause to logcat.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_drainRuntimeServer<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
) {{
    backend_android::runtime_server::drain();
    if env.exception_check().unwrap_or(false) {{
        let _ = env.exception_describe();
        let _ = env.exception_clear();
    }}
}}

/// `MainActivity.onDestroy`: tear down the runtime-server shell if it was
/// attached for `activity` (a newer Activity may already have replaced it).
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_detach<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    activity: JObject<'local>,
) {{
    backend_android::runtime_server::detach_activity(&env, &activity);
}}

/// MainActivity.onConfigurationChanged trampoline. Triggers a
/// framework layout pass so rotation / multi-window / density
/// changes reflow against the host root's new dimensions.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_notifyConfigChanged<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {{
    backend_android::notify_config_changed();
}}

/// MainActivity's OnLayoutChangeListener trampoline. The Kotlin
/// side reports the root FrameLayout's pixel dimensions + the
/// current display density on every layout pass; the runtime-server shell
/// dedupes consecutive identical reports and emits an
/// `AppToDev::ViewportChanged` only on real changes.
///
/// The Hello can't carry the viewport (`View.getWidth()` is zero in
/// `onCreate`), so without these reports the sidecar's
/// `RecordingViewOps::frame()` reads stay on the 393×800 mobile fallback.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_reportViewport<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
    width_px: jni::sys::jint,
    height_px: jni::sys::jint,
    density: jni::sys::jfloat,
) {{
    backend_android::runtime_server::report_viewport(width_px, height_px, density);
}}
"#,
            jni = jni_package,
        ),
    };

    // `.cargo/config.toml` points the Android cross-compile at the
    // NDK's per-API clang wrapper. Without this — and without
    // `cargo-ndk` on the PATH — cargo can't link the cdylib and
    // fails with an obscure "ld: unknown option" or similar.
    let clang_wrapper = toolchain_bin.join(format!("{target_triple}{api_level}-clang"));
    let ar = toolchain_bin.join("llvm-ar");
    // A target dir PRIVATE to this wrapper — see `wrapper_target_dir`.
    let cargo_config = format!(
        r#"# GENERATED. Points the Android cross-compile at the NDK's
# Clang wrapper so cargo can link the cdylib without `cargo-ndk`, and
# builds into a target dir private to this wrapper (its lock is seeded
# from the app's, and its target dir is pruned after every build — see
# `build_android::wrapper_target_dir`).

[build]
target-dir = "{target_dir}"

[target.{target_triple}]
linker = "{linker}"
ar = "{ar}"
# 16 KB ELF segment alignment. Devices with 16 KB memory pages (Android 15+)
# otherwise load the library in page-size compatibility mode behind a
# warning dialog, and Google Play requires it for apps targeting API 35+.
# Loads unchanged on 4 KB-page devices.
rustflags = ["-C", "link-arg=-Wl,-z,max-page-size=16384"]
"#,
        target_dir = wrapper_target_dir(wrapper_dir).display(),
        target_triple = target_triple,
        linker = clang_wrapper.display(),
        ar = ar.display(),
    );

    if !clang_wrapper.is_file() {
        anyhow::bail!(
            "expected NDK clang wrapper at {} but it doesn't exist. \
             Either the NDK install is incomplete or the api_level ({}) \
             isn't supported by this NDK revision.",
            clang_wrapper.display(),
            api_level,
        );
    }

    // Written only on a content change: an identical rewrite of
    // `src/lib.rs` dirties the wrapper crate and relinks the cdylib on
    // every run.
    // The app workspace's debug-info and incremental settings: a wrapper is
    // its own workspace, so cargo reads no `[profile]` but this manifest's.
    let cargo_toml = build_ios::with_app_profiles(&cargo_toml, wrapper_dir, project_dir);
    write_if_changed(&wrapper_dir.join("Cargo.toml"), &cargo_toml)?;
    write_if_changed(&wrapper_dir.join("src/lib.rs"), &lib_rs)?;
    write_if_changed(&wrapper_dir.join(".cargo/config.toml"), &cargo_config)?;
    // The wrapper is its own `[workspace]` with its own lock. Seed it from
    // the app's (re-seeding whenever that changes) so the wrapper builds
    // exactly what the app locked — neither frozen at its first resolve
    // nor re-resolved against the registry every run. See
    // `build_ios::wrapper_lock::seed_wrapper_lockfile`.
    seed_wrapper_lockfile(wrapper_dir, project_dir)?;
    Ok(())
}

/// The JNI exports every local-mount wrapper carries, whatever draws the
/// app: link delivery, the `IdealystEnv` replay and the robot relay URL.
/// `deliver` is the statement that routes a running-app link (`url:
/// String`) and flushes.
fn shared_jni_exports(jni: &str, deliver: &str) -> String {
    format!(
        r#"/// Read a Java string argument for a link export (`None` for null /
/// empty — the "no link" case).
fn link_arg(env: &mut JNIEnv<'_>, url: &JString<'_>) -> Option<String> {{
    // `get_string` errors on a null jstring.
    let js = env.get_string(url).ok()?;
    let s = js.to_str().unwrap_or("").to_string();
    (!s.is_empty()).then_some(s)
}}

/// Crash loud on a panic in a link export: log the payload and abort.
/// Unwinding across JNI is UB, and swallowing it would leave the
/// navigators half-moved with no trace.
fn abort_on_link_panic(what: &str, result: std::thread::Result<()>) {{
    if let Err(payload) = result {{
        let msg = payload
            .downcast_ref::<&'static str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<panic payload not a string>".to_string());
        log::error!("idealyst: {{what}} PANICKED: {{msg}}");
        std::process::abort();
    }}
}}

/// Cold-start inbound link. `MainActivity.onCreate` calls this with the
/// launch `Intent`'s full data URI BEFORE `attach`: it records the launch
/// URL and seeds the navigators' launch-path slot
/// (`runtime_shared::inbound_link::launch`), so the synchronous initial
/// mount opens the linked screen and rebuilds its back stack. Launched
/// without a `VIEW` intent ⇒ the Java side never calls this.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_setLaunchUrl<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    url: JString<'local>,
) {{
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{
        if let Some(url) = link_arg(&mut env, &url) {{
            runtime_shared::inbound_link::launch(&url);
        }}
    }}));
    abort_on_link_panic("setLaunchUrl", result);
}}

/// Inbound link while running. `MainActivity.onNewIntent` calls this
/// (the Activity is `singleTask`, so a link re-delivers to the running
/// instance instead of stacking a second one). Routes through the live
/// navigators and flushes.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_deliverLink<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    url: JString<'local>,
) {{
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{
        if let Some(url) = link_arg(&mut env, &url) {{
            {deliver}
        }}
    }}));
    abort_on_link_panic("deliverLink", result);
}}

/// Set an `IDEALYST_*` variable in the process environment — the
/// `IdealystEnv` manifest meta-data `idealyst dev` bakes in (an Android
/// app has no environment to inherit from the dev process, the way a
/// desktop app does). Only `IDEALYST_` keys: this is dev tooling's
/// channel, not a general env setter. Called from MainActivity BEFORE
/// `attach`.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_setEnv<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    key: JString<'local>,
    value: JString<'local>,
) {{
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{
        let read = |env: &mut JNIEnv<'local>, s: &JString<'local>| {{
            env.get_string(s).ok().map(|js| js.to_str().unwrap_or("").to_string())
        }};
        if let (Some(k), Some(v)) = (read(&mut env, &key), read(&mut env, &value)) {{
            if k.starts_with("IDEALYST_") {{
                ::std::env::set_var(k, v);
            }}
        }}
    }}));
}}

/// Export the robot relay URL (baked into the manifest meta-data by
/// `idealyst dev` + reached via `adb reverse`) so the Robot bridge
/// DIALS the host relay instead of self-hosting a device-local TCP listener.
/// Called from MainActivity BEFORE `attach`, so it's set before the bridge
/// starts. NOT gated on the wrapper's `dev` feature — it just sets an
/// env var, a no-op in release where the meta-data is absent so Java
/// never calls it.
#[no_mangle]
pub extern "system" fn Java_{jni}_NativeBridge_setRobotRelayUrl<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    url: JString<'local>,
) {{
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {{
        if let Ok(js) = env.get_string(&url) {{
            let s = js.to_str().unwrap_or("").to_string();
            if !s.is_empty() {{
                ::std::env::set_var("IDEALYST_ROBOT_RELAY_URL", s);
            }}
        }}
    }}));
}}
"#,
    )
}

/// The wrapper's package name.
///
/// NB: the package name MUST translate to the `.so` filename the build +
/// run sides expect (`lib{lib_name}_android_aas_wrapper.so`). Cargo
/// derives the dylib name from the package name with `-` → `_`, so using
/// `-android-runtime-server-wrapper` would emit
/// `lib<name>_android_runtime_server_wrapper.so` instead — paths diverge
/// and the post-build artifact-existence check fails with "cargo build
/// reported success but … was not produced".
fn wrapper_package_name(manifest: &Manifest, mode: BuildMode) -> String {
    match mode {
        // The GPU wrapper keeps the local name: same `.so`, same Java glue.
        BuildMode::Local | BuildMode::Gpu => format!("{}-android-wrapper", manifest.name),
        BuildMode::RuntimeServer => format!("{}-android-aas-wrapper", manifest.name),
    }
}

/// Where the wrapper builds: a target dir PRIVATE to it
/// ([`build_ios::wrapper_target_dir`]).
///
/// Not the project's `target/`: nothing else builds for
/// `aarch64-linux-android` there, so sharing would reuse only host
/// proc-macros and build scripts, while it rules out the two things that keep the wrapper's disk use
/// bounded: a lock seeded from the app's (identically-resolved units from
/// two workspaces interleaved in one dir is the duplicate-crate failure
/// the Linux builder hit), and pruning every unit no wrapper variant
/// recorded (which would delete the app's own build in a shared dir).
/// Pinned with `CARGO_TARGET_DIR` on the cargo invocation so an inherited
/// `build.target-dir` or a global `CARGO_TARGET_DIR` cannot redirect it.
pub fn wrapper_target_dir(wrapper_dir: &Path) -> PathBuf {
    build_ios::wrapper_target_dir(wrapper_dir)
}

// ---------------------------------------------------------------------------
// Cargo invocation
// ---------------------------------------------------------------------------

/// Build the wrapper, then prune its private target dir down to the units
/// the recorded variants (dev / non-dev, per profile) still use — see
/// `build_ios::target_gc`.
fn cargo_build(wrapper_dir: &Path, spec: &target_gc::BuildSpec<'_>, features: &[String]) -> Result<()> {
    let triple = spec.triple.expect("an Android build always passes --target");
    let mut cmd = Command::new("cargo");
    cmd.args(["build", "--target", triple]);
    if spec.release {
        cmd.arg("--release");
    }
    let features = features.join(",");
    if !features.is_empty() {
        cmd.arg("--features").arg(&features);
    }
    eprintln!(
        "[build-android] cargo build --target {triple}{}{} (in {})",
        if spec.release { " --release" } else { "" },
        if features.is_empty() { String::new() } else { format!(" --features {features}") },
        wrapper_dir.display(),
    );
    build_wrapper("build-android", wrapper_dir, &mut cmd, spec)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Regression coverage for the JNI bundle-id mangler: `_` and `$`
    //! in a bundle id (`com.example.nicho_portfolio`) must be escaped
    //! per the JNI Native Method Naming spec so the emitted
    //! `Java_<pkg>_NativeBridge_…` symbols match what Kotlin/Java's
    //! runtime mangler produces.
    use super::bundle_id_to_jni_package;

    #[test]
    fn plain_bundle_id_dots_to_underscores() {
        assert_eq!(
            bundle_id_to_jni_package("com.example.app").unwrap(),
            "com_example_app",
        );
    }

    #[test]
    fn underscores_escape_as_underscore_one() {
        // Real-world case from the nicho-portfolio scaffolding: a
        // `_` in the bundle id.
        assert_eq!(
            bundle_id_to_jni_package("com.example.nicho_portfolio").unwrap(),
            "com_example_nicho_1portfolio",
        );
    }

    #[test]
    fn dollar_signs_escape_as_underscore_zero_zero_zero_two_four() {
        assert_eq!(
            bundle_id_to_jni_package("com.example.foo$bar").unwrap(),
            "com_example_foo_00024bar",
        );
    }

    #[test]
    fn mixed_underscore_and_dollar_compose_independently() {
        // Underscore escape, dollar escape, AND dot separator all
        // in the same id — must not interfere with one another.
        assert_eq!(
            bundle_id_to_jni_package("com.x_y.a$b").unwrap(),
            "com_x_1y_a_00024b",
        );
    }

    #[test]
    fn empty_bundle_id_errors() {
        assert!(bundle_id_to_jni_package("").is_err());
    }
}

#[cfg(test)]
mod regression_tests {
    //! Wrapper-shape regression for `build-android`.
    //!
    //! Both modes' wrappers must declare `runtime-core` +
    //! `runtime-shared` as direct deps and map them through a
    //! wrapper-local `dev` feature, so the launcher's dev `--features`
    //! invocation resolves (cargo only accepts `<dep>/<feat>` for a
    //! direct dependency). Additionally:
    //!  - Local mode must path-dep the user crate (the cdylib's
    //!    JNI bridge calls `<user>::app()` in-process).
    //!  - Runtime-server mode must NOT depend on the user crate —
    //!    that ownership belongs to the sidecar; if the wrapper
    //!    accidentally re-acquired the dep, the Android binary
    //!    would link two copies of the user code with diverging
    //!    reactive kernels and `Element` type mismatches
    //!    would surface at the cdylib's boundary.
    //!
    //! These tests run only the generation step (sub-ms) — no
    //! cargo build, no NDK toolchain access.

    use super::*;
    use build_ios::{AppMetadata, Manifest};

    fn fake_manifest() -> Manifest {
        Manifest {
            name: "demo".to_string(),
            lib_name: "demo".to_string(),
            app: AppMetadata {
                name: "Demo".to_string(),
                bundle_id: Some("ai.example.demo".to_string()),
                version: "0.0.1".to_string(),
                build_number: "1".to_string(),
                splash: None,
                targets: Vec::new(),
                server_bin: None,
                server_manifest: None,
                server_port: 3000,
                // Added by the jobs SDK (b4531004); the fake manifest
                // has no worker sidecar.
                worker_bin: None,
                worker_manifest: None,
                web: Default::default(),
                macos: Default::default(),
                permissions: Default::default(),
                links: Default::default(),
                android: Default::default(),
                nfc: Default::default(),
            },
        }
    }

    fn run_generator(mode: BuildMode) -> (std::path::PathBuf, tempfile::TempDir) {
        run_generator_with(mode, None)
    }

    /// [`run_generator`] against `source` (default: a workspace checkout).
    fn run_generator_with(
        mode: BuildMode,
        source: Option<FrameworkSource>,
    ) -> (std::path::PathBuf, tempfile::TempDir) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        let wrapper_dir = tmp.path().join("wrapper");
        let workspace_root = tmp.path().join("workspace");
        let toolchain_bin = tmp.path().join("ndk_bin");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();
        std::fs::create_dir_all(&toolchain_bin).unwrap();
        // `generate_wrapper` probes for the NDK clang wrapper before
        // writing the .cargo/config.toml linker pin. Stub one so the
        // existence check passes — we never actually invoke it.
        std::fs::write(toolchain_bin.join("aarch64-linux-android21-clang"), b"").unwrap();
        let manifest = fake_manifest();
        let source = source.unwrap_or(FrameworkSource::Workspace { root: workspace_root });
        generate_wrapper(
            &wrapper_dir,
            &project_dir,
            &source,
            &manifest,
            "ai_example_demo",
            &toolchain_bin,
            "aarch64-linux-android",
            21,
            mode,
        )
        .expect("generate wrapper");
        (wrapper_dir, tmp)
    }

    /// A registry-sourced app's local wrapper resolves only published
    /// crates. The runtime-server SDKs are never linked locally, so a
    /// registry source without them must still generate — it panicked
    /// for every registry-sourced app before (CrewForge, CLI 1.18.3).
    #[test]
    fn local_wrapper_from_a_registry_source_skips_the_runtime_server_sdks() {
        let source = FrameworkSource::Registry {
            registry: "idealyst".to_string(),
            versions: build_ios::FrameworkVersions::new([
                ("crates/runtime/core", "runtime-core", "3.2.0"),
                ("crates/runtime/shared", "runtime-shared", "3.1.0"),
                ("crates/backend/android/mobile", "backend-android-mobile", "4.1.0"),
            ]),
        };
        let (wrapper, _tmp) = run_generator_with(BuildMode::Local, Some(source));
        let cargo = std::fs::read_to_string(wrapper.join("Cargo.toml")).unwrap();
        for sdk in ["codeblock", "table ="] {
            assert!(!cargo.contains(sdk), "local wrapper names `{sdk}`:\n{cargo}");
        }
    }

    /// Regression: the runtime-server wrapper depended on
    /// `crates/sdk/client/navigators/drawer` after that crate was deleted,
    /// so `idealyst dev --android --runtime-server` could
    /// not build any app. Every workspace path the wrapper names must exist
    /// in this checkout.
    #[test]
    fn regression_runtime_server_wrapper_names_only_crates_that_exist() {
        let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        for mode in [BuildMode::RuntimeServer, BuildMode::Local] {
            let (wrapper, tmp) = run_generator_with(mode, None);
            let cargo = std::fs::read_to_string(wrapper.join("Cargo.toml")).unwrap();
            let workspace = tmp.path().join("workspace");
            let prefix = workspace.to_string_lossy().to_string();
            let mut checked = 0;
            for rest in cargo.split(prefix.as_str()).skip(1) {
                let rel = rest.trim_start_matches('/').split('"').next().unwrap();
                assert!(repo.join(rel).join("Cargo.toml").exists(), "wrapper names missing crate `{rel}`:\n{cargo}");
                checked += 1;
            }
            assert!(checked > 0, "no workspace paths found in the wrapper:\n{cargo}");
        }
    }

    fn parse(toml_text: &str) -> toml::Value {
        toml::from_str(toml_text).expect("valid TOML")
    }

    /// Both wrappers must carry the dev-surface deps + the `dev`
    /// feature that maps onto them; without it the launcher's dev
    /// `--features` spec fails at cargo time and the MCP catalog is
    /// empty.
    fn assert_dev_surface(cargo: &str) {
        let parsed = parse(cargo);
        let deps = parsed.get("dependencies").expect("deps table");
        assert!(
            deps.get("runtime-core").is_some() && deps.get("runtime-shared").is_some(),
            "Android wrapper missing the dev-surface direct deps. Got:\n{cargo}",
        );
        let dev: Vec<&str> = parsed
            .get("features")
            .and_then(|f| f.get("dev"))
            .and_then(|d| d.as_array())
            .expect("Android wrapper must declare a `dev` feature")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(
            dev.contains(&"runtime-core/dev") && dev.contains(&"runtime-shared/robot"),
            "`dev` must switch on the catalog anchor AND the bridge \
             transport; got {dev:?}",
        );
    }

    #[test]
    fn local_wrapper_has_dev_surface() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        assert_dev_surface(&std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap());
    }

    /// The local Android wrapper never wired the Robot to the app: its
    /// `dev` turned on the registry and the transport but not the backend's
    /// `install_robot_env`, and nothing started the bridge, so `idealyst
    /// test --android` timed out and every element verb answered from an
    /// empty registry. `dev` now turns on `backend-android-mobile/robot`,
    /// and the attach starts the bridge AFTER the mount (its poll needs the
    /// scheduler the attach installs).
    #[test]
    fn regression_local_wrapper_wires_and_starts_the_robot_bridge() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        let cargo = parse(&std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap());
        let dev: Vec<&str> = cargo["features"]["dev"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert!(dev.contains(&"backend-android-mobile/robot"), "dev = {dev:?}");
        let lib_rs = std::fs::read_to_string(wrapper_dir.join("src/lib.rs")).unwrap();
        let mount = lib_rs.find("backend_android::newcore::start(").expect("the attach mounts");
        let bridge = lib_rs.find("start_relay_client(url)").expect("the attach starts the bridge");
        assert!(bridge > mount, "the bridge starts after the mount");
        assert!(lib_rs.contains("start_auto_polling("), "no relay: a device-local listener");
    }

    #[test]
    fn local_wrapper_path_deps_user_crate() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap();
        let parsed = parse(&cargo);
        let user_dep = parsed
            .get("dependencies")
            .and_then(|d| d.get("demo"))
            .expect("local Android wrapper deps the user crate by name");
        assert!(
            user_dep.get("path").is_some(),
            "user-crate dep must be a path dep; got {:?}",
            user_dep,
        );
    }

    /// Every `native` method `NativeBridge.java` declares must have a JNI
    /// export in the generated local wrapper — a missing one is an
    /// `UnsatisfiedLinkError` the first time Java calls it (for the link
    /// trampolines, the first time a deep link arrives). The template lives
    /// in run-android; the wrapper is generated here.
    #[test]
    fn local_wrapper_exports_every_native_bridge_method() {
        const NATIVE_BRIDGE: &str =
            include_str!("../../../run/android/templates/NativeBridge.java");
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        let lib_rs = std::fs::read_to_string(wrapper_dir.join("src/lib.rs")).unwrap();
        let natives: Vec<&str> = NATIVE_BRIDGE
            .lines()
            .filter(|l| l.contains("static native"))
            .filter_map(|l| l.split('(').next()?.split_whitespace().last())
            .collect();
        assert!(natives.contains(&"setLaunchUrl") && natives.contains(&"deliverLink"));
        for name in natives {
            assert!(
                lib_rs.contains(&format!("_NativeBridge_{name}<")),
                "NativeBridge.{name} has no JNI export in the wrapper"
            );
        }
        assert!(lib_rs.contains("runtime_shared::inbound_link::launch("));
        assert!(lib_rs.contains("backend_android::newcore::deliver_inbound_link("));
    }

    /// The Local wrapper boots the scene core: `attach` mounts
    /// `scene_app()` through `newcore::start` with the app's
    /// registry-generic `register_scene_extensions` seam, and `detach`
    /// hands the destroyed Activity to `newcore::detach_activity`, which unmounts
    /// only the app mounted in it. The user-crate dep pins no core feature.
    #[test]
    fn local_wrapper_boots_scene_core_with_registration_seam() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap();
        assert!(
            !cargo.contains("old-core") && !cargo.contains("default-features = false"),
            "user-crate dep must be a plain path dep:\n{cargo}",
        );
        let lib_rs = std::fs::read_to_string(wrapper_dir.join("src/lib.rs")).unwrap();
        assert!(
            lib_rs.contains("backend_android::newcore::start("),
            "attach must mount through newcore::start:\n{lib_rs}",
        );
        assert!(
            lib_rs.contains("demo::register_scene_extensions"),
            "attach must pass the app's scene-registration seam:\n{lib_rs}",
        );
        assert!(
            lib_rs.contains("demo::scene_app"),
            "attach must mount the app's scene_app():\n{lib_rs}",
        );
        assert!(
            lib_rs.contains("backend_android::newcore::detach_activity(&env, &activity)"),
            "detach must pass the destroyed Activity so a newer mount survives:\n{lib_rs}",
        );
        assert!(
            !lib_rs.contains("#[cfg(feature = \"new-core\")]")
                && !lib_rs.contains("runtime_core::mount("),
            "there is one boot path — no cfg'd core branches:\n{lib_rs}",
        );
    }

    /// `--android --gpu`: the GPU wrapper mounts through
    /// `host_android_gpu::attach` with the app's registration seam, keeps
    /// every JNI export the Java glue declares (so it loads the same `.so`
    /// name), and its `dev` feature wires the shell's Robot surface, without
    /// which the bridge answers from an empty registry and has no live
    /// `screenshot`.
    #[test]
    fn gpu_wrapper_mounts_on_the_gpu_shell_with_the_same_jni_surface() {
        const NATIVE_BRIDGE: &str =
            include_str!("../../../run/android/templates/NativeBridge.java");
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Gpu);
        let cargo_text = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap();
        assert_dev_surface(&cargo_text);
        let cargo = parse(&cargo_text);
        assert_eq!(cargo["package"]["name"].as_str(), Some("demo-android-wrapper"), "same .so name as local");
        let dev: Vec<&str> = cargo["features"]["dev"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert!(dev.contains(&"host-android-gpu/robot"), "dev = {dev:?}");
        let android = &cargo["target"]["cfg(target_os = \"android\")"]["dependencies"];
        assert!(android.get("host-android-gpu").is_some() && android.get("render-wgpu").is_some(), "{cargo_text}");
        assert!(android.get("backend-android-mobile").is_none(), "no widget backend:\n{cargo_text}");
        assert!(cargo["dependencies"]["demo"].get("path").is_some(), "user crate is a path dep");

        let lib_rs = std::fs::read_to_string(wrapper_dir.join("src/lib.rs")).unwrap();
        let mount = lib_rs.find("host_android_gpu::attach(").expect("attach mounts on the GPU shell");
        assert!(lib_rs.contains("demo::register_scene_extensions"), "{lib_rs}");
        assert!(lib_rs.contains("NativeSkin::new(::runtime_shared::Platform::Android)"), "{lib_rs}");
        let bridge = lib_rs.find("start_relay_client(url)").expect("attach starts the bridge");
        assert!(bridge > mount, "the bridge starts after the mount");
        assert!(lib_rs.contains("is_same_object"), "detach stops only the Activity's own app:\n{lib_rs}");
        assert!(lib_rs.contains("runtime_shared::inbound_link::deliver(&url)"), "{lib_rs}");
        assert!(!lib_rs.contains("backend_android::"), "no widget backend calls:\n{lib_rs}");
        let natives: Vec<&str> = NATIVE_BRIDGE
            .lines()
            .filter(|l| l.contains("static native"))
            .filter_map(|l| l.split('(').next()?.split_whitespace().last())
            .collect();
        for name in natives {
            assert!(lib_rs.contains(&format!("_NativeBridge_{name}<")), "NativeBridge.{name} has no JNI export");
        }
    }

    #[test]
    fn runtime_server_wrapper_has_dev_surface() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::RuntimeServer);
        assert_dev_surface(&std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap());
    }

    #[test]
    fn runtime_server_wrapper_does_not_dep_user_crate() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::RuntimeServer);
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap();
        let parsed = parse(&cargo);
        assert!(
            parsed
                .get("dependencies")
                .and_then(|d| d.get("demo"))
                .is_none(),
            "runtime-server Android wrapper must NOT depend on the user crate \
             (the sidecar owns it); leaks two reactive kernels. Got:\n{cargo}",
        );
    }

    fn regenerate(tmp: &std::path::Path, mode: BuildMode) {
        let source = FrameworkSource::Workspace { root: tmp.join("workspace") };
        generate_wrapper(
            &tmp.join("wrapper"),
            &tmp.join("project"),
            &source,
            &fake_manifest(),
            "ai_example_demo",
            &tmp.join("ndk_bin"),
            "aarch64-linux-android",
            21,
            mode,
        )
        .expect("regenerate wrapper");
    }

    /// Regression (same bug as iOS): the wrapper's lock was DELETED on
    /// every generation, so every build re-resolved
    /// against the registry — a different graph from the app's lock and a
    /// new generation of the tree per framework release. It must instead
    /// be seeded from the app's lock and then left alone while that lock
    /// is unchanged. (`build-ios`'s `regression_ios_wrapper_lock_reresolved_every_run`
    /// proves with real cargo that a seeded lock pins the app's versions.)
    #[test]
    fn regression_android_wrapper_lock_reresolved_every_run() {
        for mode in [BuildMode::Local, BuildMode::RuntimeServer] {
            let tmp = tempfile::tempdir().expect("tempdir");
            std::fs::create_dir_all(tmp.path().join("project")).unwrap();
            std::fs::write(tmp.path().join("project/Cargo.lock"), "app lock").unwrap();
            std::fs::create_dir_all(tmp.path().join("workspace")).unwrap();
            std::fs::create_dir_all(tmp.path().join("ndk_bin")).unwrap();
            std::fs::write(tmp.path().join("ndk_bin/aarch64-linux-android21-clang"), b"").unwrap();
            regenerate(tmp.path(), mode);
            let lock = tmp.path().join("wrapper/Cargo.lock");
            assert_eq!(std::fs::read_to_string(&lock).unwrap(), "app lock", "{mode:?}: seeded from the app");
            // Cargo completes the lock with the wrapper's own entries; an
            // unchanged regeneration must keep that, not delete it.
            std::fs::write(&lock, "app lock + wrapper entries").unwrap();
            build_ios::record_resolved_lock(&tmp.path().join("wrapper")).unwrap();
            regenerate(tmp.path(), mode);
            assert_eq!(
                std::fs::read_to_string(&lock).unwrap(),
                "app lock + wrapper entries",
                "{mode:?}: an unchanged app lock must leave the wrapper's lock alone"
            );
        }
    }

    /// An unchanged regeneration must not touch any wrapper file: cargo
    /// dirties a path package on a newer source mtime, which recompiles
    /// the wrapper crate and relinks the cdylib on every run.
    #[test]
    fn regression_android_wrapper_rewritten_every_run() {
        let (wrapper_dir, tmp) = run_generator(BuildMode::Local);
        let files = ["Cargo.toml", "src/lib.rs", ".cargo/config.toml"];
        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for f in files {
            std::fs::File::options().write(true).open(wrapper_dir.join(f)).unwrap().set_modified(past).unwrap();
        }
        regenerate(tmp.path(), BuildMode::Local);
        for f in files {
            let m = std::fs::metadata(wrapper_dir.join(f)).unwrap().modified().unwrap();
            assert_eq!(m, past, "{f} was rewritten with identical content");
        }
    }

    /// Without 16 KB segment alignment an Android 15+ device with 16 KB
    /// pages ran every idealyst app in page-size compatibility mode, behind
    /// a warning dialog at each launch.
    #[test]
    fn regression_android_wrapper_links_with_16k_page_alignment() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        let cfg = std::fs::read_to_string(wrapper_dir.join(".cargo/config.toml")).unwrap();
        assert!(cfg.contains(r#"rustflags = ["-C", "link-arg=-Wl,-z,max-page-size=16384"]"#), "{cfg}");
    }

    /// The wrapper builds into its OWN target dir: a seeded lock and the
    /// post-build prune are both unsafe in the project's shared `target/`.
    #[test]
    fn android_wrapper_target_dir_is_private() {
        let (wrapper_dir, tmp) = run_generator(BuildMode::Local);
        let cfg = std::fs::read_to_string(wrapper_dir.join(".cargo/config.toml")).unwrap();
        let private = wrapper_target_dir(&wrapper_dir);
        assert!(cfg.contains(&format!("target-dir = \"{}\"", private.display())), "{cfg}");
        let shared = FrameworkSource::Workspace { root: tmp.path().join("workspace") }
            .cargo_target_dir(&tmp.path().join("project"));
        assert!(!cfg.contains(&format!("target-dir = \"{}\"", shared.display())), "{cfg}");
    }
}
