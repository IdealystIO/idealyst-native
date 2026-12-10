//! runtime-server dev-host build orchestration for `idealyst build aas`.
//!
//! runtime-server (Application-as-a-Server) runs the user's reactive runtime on
//! a dev-host process and lets browsers / native shells connect as
//! thin clients that ship primitive commands over a WebSocket.
//!
//! ## Split-process architecture
//!
//! The runtime-server dev host is **two** binaries, generated side by side under
//! `<workspace>/target/idealyst/<project>/runtime-server/`:
//!
//! - `host/`   → `<project>-runtime-server-host`  — long-lived infra (WebSocket
//!                                       server, file watcher).
//!                                       Statically links `dev-server`
//!                                       but NOT the user crate.
//! - `app/`    → `<project>-runtime-server-app`   — short-lived sidecar that
//!                                       statically links the user
//!                                       crate, mounts the user's scene,
//!                                       and streams wire commands /
//!                                       reads events over its
//!                                       stdout / stdin pipes.
//!
//! On file change the host rebuilds the **sidecar** (NOT itself),
//! SIGKILLs the running sidecar, and respawns. The WebSocket listener
//! stays up the entire time — connected clients (Android, iOS) never
//! disconnect, so the perceived hot-reload latency drops to roughly
//! the user-crate rebuild + sidecar startup time, and no save forces
//! a client to reconnect.
//!
//! ## Layout
//!
//! ```text
//! <workspace>/target/idealyst/<project>/runtime-server/
//! ├── host/
//! │   ├── Cargo.toml
//! │   ├── .cargo/config.toml      ← share workspace target dir
//! │   └── src/main.rs             ← spawns sidecar + serves
//! └── app/
//!     ├── Cargo.toml
//!     ├── .cargo/config.toml      ← share workspace target dir
//!     └── src/main.rs             ← mounts the user's scene + frame I/O
//! ```
//!
//! Both crates are regenerated on every build.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use build_ios::{parse_manifest, FrameworkSource, Manifest};

pub mod hotpatch;

#[derive(Clone, Debug)]
pub struct BuildOptions {
    /// Compile with `--release`. Default: debug. The host and sidecar
    /// both run locally — release is almost never worth the slower
    /// rebuild cycle here.
    pub release: bool,
    /// Where the generated wrapper crates should source framework
    /// deps from. The CLI constructs this via
    /// `FrameworkSource::detect(project_dir, git_defaults)` so a
    /// project using `runtime-core = { git = "…", rev = "…" }`
    /// gets a wrapper that uses the same git ref, and a project
    /// with a path-dep gets a wrapper that uses the same path — no
    /// local-checkout-alongside-the-project assumption.
    pub source: FrameworkSource,
    /// The app crate's own cargo features (`idealyst dev --features`).
    /// The app's code runs in the sidecar, so they go on the sidecar
    /// wrapper's dependency on the app — written into its `Cargo.toml`
    /// rather than passed on one `cargo build` line, so every build of
    /// the sidecar (the fat build here, a respawn's rebuild later) gets
    /// them.
    pub app_features: Vec<String>,
}

#[derive(Debug)]
pub struct BuildArtifact {
    /// Path to the produced infra-host executable.
    pub host_binary: PathBuf,
    /// Path to the produced sidecar executable.
    pub sidecar_binary: PathBuf,
    /// Host wrapper crate directory.
    pub wrapper_dir: PathBuf,
    /// Sidecar wrapper crate directory.
    pub sidecar_dir: PathBuf,
}

/// Bind address the generated host uses unless overridden via its
/// first CLI arg. `0.0.0.0:0` means "OS picks a free port and listen
/// on every interface" — the host reports the chosen port through its
/// port sentinel, so nobody has to coordinate a fixed number.
const DEFAULT_BIND_ADDR: &str = "0.0.0.0:0";

pub fn build(project_dir: &Path, opts: BuildOptions) -> Result<BuildArtifact> {
    let project_dir = fs::canonicalize(project_dir)
        .with_context(|| format!("resolve project dir {}", project_dir.display()))?;
    let manifest = parse_manifest(&project_dir)?;
    build_sidecar_mode(&project_dir, &manifest, &opts)
}

fn build_sidecar_mode(
    project_dir: &Path,
    manifest: &Manifest,
    opts: &BuildOptions,
) -> Result<BuildArtifact> {
    // Wrapper crates + their cargo target dir come from the
    // `FrameworkSource`. In-tree workspace mode shares the framework
    // workspace's `target/` so common deps stay warm across rebuilds;
    // external (git-deps) projects use their own `<project>/target/`.
    let wrapper_root = opts.source.wrapper_root(project_dir).join(&manifest.name);
    // Both wrappers + the captures/patches dirs live under the same
    // `runtime-server/` parent so the host's read paths line up with
    // the build's write paths: the host derives the captures dir from
    // `sidecar_dir.parent()`, so a sidecar anywhere else finds no
    // captures, fails every hot-patch, and falls through to the slow
    // respawn path on every save.
    let wrapper_dir = wrapper_root.join("runtime-server/host");
    let sidecar_dir = wrapper_root.join("runtime-server/app");
    let cargo_target = opts.source.cargo_target_dir(project_dir);

    generate_sidecar_wrapper(
        &sidecar_dir,
        project_dir,
        &opts.source,
        &cargo_target,
        manifest,
        &opts.app_features,
    )?;
    generate_host_wrapper(
        &wrapper_dir,
        &sidecar_dir,
        project_dir,
        &opts.source,
        &cargo_target,
        manifest,
    )?;

    // Captures dir for the sidecar's fat build. The hot-patch
    // builder reads `<dir>/<crate>.<crate-type>.json` per crate
    // when re-emitting the user crate's .rcgu.o files.
    let captures_dir = wrapper_dir
        .parent()
        .map(|p| p.join("captures"))
        .unwrap_or_else(|| sidecar_dir.join("captures"));
    fs::create_dir_all(&captures_dir)
        .with_context(|| format!("create captures dir {}", captures_dir.display()))?;
    // Same parent layout for the per-edit patch dylibs.
    let patches_dir = wrapper_dir
        .parent()
        .map(|p| p.join("patches"))
        .unwrap_or_else(|| sidecar_dir.join("patches"));
    fs::create_dir_all(&patches_dir)
        .with_context(|| format!("create patches dir {}", patches_dir.display()))?;

    // Force the user crate to recompile through the wrapper so we
    // get a fresh capture. Otherwise — if the user crate is already
    // cached from a prior workspace build — cargo skips rustc for
    // it and our wrapper never fires for the very crate we need to
    // replay on hot-patch.
    //
    // This costs one extra ~300ms rebuild per `idealyst dev` start,
    // which is a one-time price; subsequent file-change cycles use
    // the cached capture directly.
    let user_lib = project_dir.join("src/lib.rs");
    if user_lib.exists() {
        let now = std::time::SystemTime::now();
        let _ = filetime_set(&user_lib, now);
    }

    // Build the sidecar first so the host (which spawns it on
    // startup) finds the binary present. The sidecar's build is
    // the "fat" build — RUSTC_WRAPPER captures each member's rustc
    // invocation; -Csave-temps + -Clink-dead-code keep .rcgu.o
    // files on disk + every symbol in the bin's text section so
    // the per-edit patch link can resolve them.
    cargo_build_fat(&sidecar_dir, opts.release, "sidecar", &captures_dir)?;
    cargo_build(&wrapper_dir, opts.release, "host")?;

    let profile = if opts.release { "release" } else { "debug" };
    let host_bin_name = host_binary_name(&manifest.name);
    let sidecar_bin_name = sidecar_binary_name(&manifest.name);

    // Wrapper crate's `.cargo/config.toml` directs all build output
    // to `cargo_target`; cargo writes the binaries under
    // `<cargo_target>/<profile>/<binary-name>`.
    let host_binary = cargo_target.join(profile).join(&host_bin_name);
    let sidecar_binary = cargo_target.join(profile).join(&sidecar_bin_name);

    for (label, path) in [
        ("host", &host_binary),
        ("sidecar", &sidecar_binary),
    ] {
        if !path.is_file() {
            anyhow::bail!(
                "cargo build reported success but {label} binary not at {}",
                path.display(),
            );
        }
    }

    Ok(BuildArtifact {
        host_binary,
        sidecar_binary,
        wrapper_dir,
        sidecar_dir,
    })
}

/// Update a file's mtime to `t`. Wrapper around stdlib utime
/// because we don't want to pull in `filetime` for one call.
/// Returns Err if the path doesn't exist; caller can ignore.
#[cfg(unix)]
fn filetime_set(path: &Path, t: std::time::SystemTime) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    // Easiest portable way: open + close. The OS bumps mtime on
    // metadata-write via futimens, but we'd need libc bindings.
    // Re-write the contents byte-for-byte instead — it's a hot path
    // only on dev-host startup, ~1ms.
    let data = std::fs::read(path)?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .truncate(false)
        .custom_flags(0)
        .open(path)?;
    use std::io::Write;
    f.write_all(&data)?;
    let _ = t; // mtime gets bumped automatically by the OS on write
    Ok(())
}

#[cfg(not(unix))]
fn filetime_set(path: &Path, _t: std::time::SystemTime) -> std::io::Result<()> {
    let data = std::fs::read(path)?;
    std::fs::write(path, data)
}

fn host_binary_name(project_name: &str) -> String {
    format!("{project_name}-runtime-server-host")
}

fn sidecar_binary_name(project_name: &str) -> String {
    format!("{project_name}-runtime-server-app")
}

// ---------------------------------------------------------------------------
// Sidecar wrapper generation
// ---------------------------------------------------------------------------

/// The sidecar's dependency on the app crate: its `sidecar` feature plus
/// the app features the developer asked for.
/// The sidecar's dependency on the app: the asked-for features, plus
/// `sidecar` when the app declares it (it gates a legacy recorder hook and
/// its `dev-server` dep). A one-hook app needs no `sidecar` feature, and
/// naming a feature the app lacks is a hard cargo error.
fn sidecar_user_dep(project_dir: &Path, app_features: &[String]) -> String {
    let sidecar = build_ios::app_hooks::declares_feature(project_dir, "sidecar").then_some("sidecar");
    let features: Vec<String> = sidecar
        .into_iter()
        .chain(app_features.iter().map(String::as_str))
        .map(|f| format!("{f:?}"))
        .collect();
    format!("{{ path = \"{}\", features = [{}] }}", project_dir.display(), features.join(", "))
}

/// The registration fn the sidecar hands `run_newcore`: the app's one hook,
/// `register_scene_extensions` (instantiated at the recorder's registry by
/// the fn-pointer coercion), unless the app still exports the legacy
/// `register_scene_extensions_recorder` — detected in its lib root by
/// `build_ios::app_hooks::exports_hook` — which wins for one release.
fn recorder_registration(project_dir: &Path, lib: &str) -> String {
    use build_ios::app_hooks::{exports_hook, LEGACY_RECORDER_HOOK, ONE_HOOK};
    let hook = if exports_hook(project_dir, LEGACY_RECORDER_HOOK) { LEGACY_RECORDER_HOOK } else { ONE_HOOK };
    format!("{lib}::{hook}")
}

fn generate_sidecar_wrapper(
    sidecar_dir: &Path,
    project_dir: &Path,
    source: &FrameworkSource,
    cargo_target: &Path,
    manifest: &Manifest,
    app_features: &[String],
) -> Result<()> {
    fs::create_dir_all(sidecar_dir.join("src"))
        .with_context(|| format!("create {}", sidecar_dir.display()))?;

    let sidecar_name = sidecar_binary_name(&manifest.name);
    // `dev` enables the framework's Robot bridge auto-start + the
    // MCP catalog inventory — without it the sidecar runs the user's
    // components but `idealyst mcp` finds no components.
    // Local-mount terminal builds get this via `--features
    // runtime-core/dev` at cargo invocation; the sidecar build is
    // driven by build-runtime-server (not the launcher's cargo
    // command), so we declare it on the dep here instead.
    // The facade's `dev` feature (robot + catalog) switches the catalog
    // + automation surface on: `runtime-macros/catalog` (the emission
    // gate, which unifies build-graph-wide) + `runtime-vocabulary/catalog`
    // (the `glue::__mcp` anchor the retargeted emission resolves) +
    // `runtime-vocabulary/robot` (the element registry the session's verb
    // router dispatches against). Without it the user crate's
    // `#[component]`s never register and a dev session has no MCP
    // catalog. `runtime-shared/robot` is the bridge TRANSPORT that serves
    // those registrations to the MCP server.
    //
    // `hot-reload` puts every `#[component]` in the graph behind the
    // subsecond dispatch split (an outer fn that calls through the jump
    // table plus an inner `__<Name>_hot_impl` carrying the body), and
    // links the substrate that applies a table. Without it the host's
    // patch dylib would link, the table would apply, and every component
    // would keep running the OLD body, silently.
    //
    // `runtime-macros` is a proc-macro crate, so this flips the emission
    // for every crate in the sidecar's cargo invocation. Wanted: a
    // half-split tree is a half-patchable app.
    //
    // `ui-overlay` on BOTH sides, and both halves are needed: on
    // `runtime-core` so the user crate's `ui!` sites carry the per-node
    // tags a patch addresses, and on `dev-server` so the sidecar has the
    // applier to honour one. A sidecar with the applier and an app
    // without tags would accept patches and change nothing.
    //
    // Dev-only by construction — this wrapper is only ever generated by
    // `idealyst dev`.
    let runtime_core_dep = source.dep("crates/runtime/core", &["dev", "ui-overlay", "hot-reload"]);
    let shared_dep = source.dep("crates/runtime/shared", &["robot"]);
    // `runtime-server` is dev-server's opt-in for both `host::run` and
    // `sidecar::run_newcore`. It pulls `dev-hot`, `subsecond-types`,
    // `libc`, and `anyhow` into the wrapper transitively, so this
    // Cargo.toml doesn't name them.
    //
    // `screenshot` registers the headless `"screenshot"` Robot-bridge
    // verb in each session, so Robot / the MCP server can rasterize the
    // mocked app's scene to a PNG. It pulls `render-wgpu` (wgpu is
    // already compiled for the workspace, so the marginal cost is the
    // engine crate, not the whole GPU stack). The sidecar already runs
    // the Robot bridge (the dev surface above), so this only
    // adds the verb + the offscreen renderer.
    //
    // The recorder's caps adoption + `run_newcore` (per-session World +
    // realize) are unconditional; no feature selects them.
    let dev_server_dep =
        source.dep(
            "crates/dev/server",
            // `hot-reload` here is the SIDECAR's half of the subsecond
            // tier: harvest the mounted tree's signal values before the
            // re-run and seed them into it. Declared on this dep and
            // not left to feature unification, because dev-server's own
            // `#[cfg(feature = "hot-reload")]` blocks only see its own
            // feature list — without it the patch would apply and every
            // save would reset the app's state.
            &["runtime-server", "screenshot", "ui-overlay", "hot-reload"],
        );

    let cargo_toml = format!(
        r#"# GENERATED by `idealyst build aas`. Do not edit — rewritten
# every build.
#
# Sidecar binary: statically links the user's crate and calls
# `dev_server::sidecar::run_newcore` to host the runtime-server frame loop. Pre-refactor
# this crate carried dev-hot, wire, subsecond-types, libc, and
# serde_json directly — every one of those moved into dev-server
# behind its `sidecar-runtime` feature, so a framework API tweak no
# longer requires regenerating + recompiling the wrapper.

[workspace]

[package]
name = "{sidecar_name}"
version = "0.0.1"
edition = "2021"

[dependencies]
runtime-core = {runtime_core_dep}
runtime-shared = {shared_dep}
dev-server = {dev_server_dep}
# The user crate, with its `sidecar` feature when it declares one (that
# gates a legacy `register_scene_extensions_recorder` hook and its
# `dev-server` dep). Distinct from the web wrapper's `runtime-server`
# feature (which must NOT pull dev-server — it'd break the wasm client
# build).
{user_name} = {user_dep}

# Sidecar is short-lived dev infra — strip everything that costs
# link time. debug = 0 cuts ~half the link work; the patch dylib's
# stub generator doesn't care about debug info.
[profile.dev]
debug = 0
strip = "debuginfo"
{patch_block}
"#,
        sidecar_name = sidecar_name,
        runtime_core_dep = runtime_core_dep,
        shared_dep = shared_dep,
        dev_server_dep = dev_server_dep,
        user_name = manifest.name,
        user_dep = sidecar_user_dep(project_dir, app_features),
        patch_block = source.patch_block(),
    );


    let main_rs = format!(
        r#"//! GENERATED by `idealyst build aas`. Sidecar binary for the
//! split-process runtime-server dev host: each session mounts the
//! user's scene through `dev_server::newcore::SceneSession`
//! (per-session `World` + `realize`). Delegates the entire frame loop
//! to `dev_server::sidecar::run_newcore` — anything beyond pointing at
//! the user crate's `app()` belongs in that library function, not here.

fn main() -> std::io::Result<()> {{
    dev_server::sidecar::run_newcore({lib}::app, {register})
}}
"#,
        lib = manifest.lib_name,
        register = recorder_registration(project_dir, &manifest.lib_name),
    );

    write_shared_target_config(sidecar_dir, cargo_target)?;
    fs::write(sidecar_dir.join("Cargo.toml"), cargo_toml)?;
    fs::write(sidecar_dir.join("src/main.rs"), main_rs)?;
    Ok(())
}


// ---------------------------------------------------------------------------
// Host wrapper generation
// ---------------------------------------------------------------------------

fn generate_host_wrapper(
    wrapper_dir: &Path,
    sidecar_dir: &Path,
    project_dir: &Path,
    source: &FrameworkSource,
    cargo_target: &Path,
    manifest: &Manifest,
) -> Result<()> {
    fs::create_dir_all(wrapper_dir.join("src"))
        .with_context(|| format!("create {}", wrapper_dir.display()))?;

    let wrapper_name = host_binary_name(&manifest.name);
    let dev_server_dep = source.dep("crates/dev/server", &["runtime-server"]);
    let build_runtime_server_dep = source.dep("crates/tools/build/runtime-server", &[]);

    let cargo_toml = format!(
        r#"# GENERATED by `idealyst build aas`. Do not edit — rewritten
# every build.
#
# Infra-only runtime-server host: WebSocket server, mDNS, file watcher, and
# the hot-patch builder adapter. Does NOT link the user's crate —
# that lives in the sibling `aas/app` sidecar, which the host spawns
# and either subsecond-patches in place or SIGKILL-respawns. The
# loop body is `dev_server::host::run` (see dev-server's
# `runtime-server` feature); this wrapper exists only to construct a
# `HostConfig` and wire `build_runtime_server::hotpatch::HotPatchBuilder` to
# the `HotPatchAdapter` trait.

[workspace]

[package]
name = "{wrapper_name}"
version = "0.0.1"
edition = "2021"

[dependencies]
dev-server = {dev_server_dep}
# Owns the hot-patch builder: captured-rustc replay, stub-object
# synthesis, dylib link, jump-table construction. The host wrapper
# implements `dev_server::host::HotPatchAdapter` over it; that's
# the only build-tools surface the host depends on.
build-runtime-server = {build_runtime_server_dep}
# `HotPatchAdapter::build`'s return type is `anyhow::Result` — same
# error type the underlying `HotPatchBuilder` returns, so the wrapper
# can `?` through without conversion. Tiny dep; not worth re-exporting
# through dev-server.
anyhow = "1"
{patch_block}
"#,
        wrapper_name = wrapper_name,
        dev_server_dep = dev_server_dep,
        build_runtime_server_dep = build_runtime_server_dep,
        patch_block = source.patch_block(),
    );

    let profile_dir = "debug"; // Mirror what the sidecar lands in. The
                               // host doesn't currently support
                               // release mode through this template.
    let sidecar_bin = cargo_target
        .join(profile_dir)
        .join(sidecar_binary_name(&manifest.name));
    let sidecar_manifest = sidecar_dir.join("Cargo.toml");
    let user_src = project_dir.join("src");
    let captures_dir = sidecar_dir
        .parent()
        .map(|p| p.join("captures"))
        .unwrap_or_else(|| sidecar_dir.join("captures"));
    let patch_target_dir = sidecar_dir
        .parent()
        .map(|p| p.join("patches"))
        .unwrap_or_else(|| sidecar_dir.join("patches"));
    // The CLI binary that is generating this wrapper — the same one
    // `cargo_build_fat` points `RUSTC_WRAPPER` at. Resolved here, at
    // generation time, because the host process cannot find it later.
    let idealyst_bin = std::env::current_exe()
        .context("locate the idealyst CLI binary for the host's respawn env")?;

    // The host doesn't use the bundle id. Resolve it anyway so the
    // template build still fails fast when the manifest is missing one
    // — better than discovering it at platform-launch time.
    let _ = manifest.app.require_bundle_id()?;

    let main_rs = format!(
        r#"//! GENERATED by `idealyst build aas`. Thin runtime-server host shim:
//! builds a `HostConfig`, wraps `HotPatchBuilder` in a
//! `HotPatchAdapter`, hands both to `dev_server::host::run`. The
//! actual host loop (WebSocket listener, file watcher, sidecar
//! lifecycle, hot-patch dispatch, port sentinel) lives in
//! `dev-server` under its `runtime-server` feature — only the
//! project-specific paths are inlined here.

use std::path::PathBuf;
use build_runtime_server::hotpatch::{{HotPatchArtifact, HotPatchBuilder}};
use dev_server::host::{{HostConfig, HotPatchAdapter, JumpTable, PatchRequest, run}};

const DEFAULT_ADDR: &str = "{default_addr}";

/// Bridges the host loop's "give me a `JumpTable` for this crate" to
/// the build-side patch pipeline (replay rustc with `--emit=obj` ->
/// synthesize stubs -> link a dylib -> pair `__*_hot_impl` symbols).
///
/// The sidecar is built with `runtime-core/hot-reload`, so every
/// component body sits behind the jump table and a paired symbol
/// actually rebinds it. If the builder cannot be constructed (no
/// captures, unreadable sidecar symbol table) the host falls back to
/// rebuild-and-respawn, which stays fully live — clients keep their
/// sockets and sessions re-mint on respawn.
struct BuilderAdapter(HotPatchBuilder);

impl HotPatchAdapter for BuilderAdapter {{
    fn build(&self, req: &PatchRequest<'_>) -> anyhow::Result<JumpTable> {{
        let HotPatchArtifact {{ table, .. }} =
            self.0.build(req.user_crate, req.aslr_reference, req.app_reference)?;
        Ok(table)
    }}

    fn rebuild_env(&self) -> Vec<(String, String)> {{
        self.0.rebuild_env()
    }}

    fn sidecar_rebuilt(&self, sidecar_bin: &std::path::Path) -> anyhow::Result<()> {{
        self.0.sidecar_rebuilt(sidecar_bin)
    }}
}}

fn main() -> std::io::Result<()> {{
    let bind_addr = if let Some(a) = std::env::args().nth(1) {{
        a
    }} else if let Ok(p) = std::env::var("IDEALYST_RUNTIME_SERVER_BIND_PORT") {{
        format!("0.0.0.0:{{}}", p)
    }} else {{
        DEFAULT_ADDR.to_string()
    }};

    let sidecar_path = PathBuf::from("{sidecar_bin}");
    let captures_dir = PathBuf::from("{captures_dir}");
    let patch_target_dir = PathBuf::from("{patch_target_dir}");
    // Baked in, not discovered: `current_exe()` here is THIS host
    // binary, which has no `rustc-capture` dispatch. A respawn's cargo
    // build must run through the CLI that produced the fat build, or
    // the captures the next patch replays never refresh.
    let idealyst_bin = PathBuf::from("{idealyst_bin}");

    // The patch builder parses the sidecar binary's symbol table once,
    // here, and reuses it for every edit. Failing to construct it is not
    // fatal: the host logs why and rides rebuild-and-respawn, so a dev
    // session still applies saves live either way.
    let hot_patch: Option<Box<dyn HotPatchAdapter>> =
        match HotPatchBuilder::new(captures_dir, &sidecar_path, patch_target_dir, idealyst_bin) {{
            Ok(b) => Some(Box::new(BuilderAdapter(b)) as Box<dyn HotPatchAdapter>),
            Err(e) => {{
                eprintln!(
                    "[runtime-server-host] hot-patch builder unavailable ({{e:#}}) — \
                     falling back to rebuild-and-respawn"
                );
                None
            }}
        }};

    let cfg = HostConfig {{
        bind_addr,
        sidecar_path,
        sidecar_manifest: PathBuf::from("{sidecar_manifest}"),
        cargo_target: PathBuf::from("{cargo_target}"),
        user_src: PathBuf::from("{user_src}"),
        user_crate: "{user_crate}".to_string(),
    }};

    run(cfg, hot_patch)
}}
"#,
        default_addr = DEFAULT_BIND_ADDR,
        sidecar_bin = sidecar_bin.display(),
        sidecar_manifest = sidecar_manifest.display(),
        user_src = user_src.display(),
        cargo_target = cargo_target.display(),
        captures_dir = captures_dir.display(),
        user_crate = manifest.name,
        patch_target_dir = patch_target_dir.display(),
        idealyst_bin = idealyst_bin.display(),
    );

    write_shared_target_config(wrapper_dir, cargo_target)?;
    fs::write(wrapper_dir.join("Cargo.toml"), cargo_toml)?;
    fs::write(wrapper_dir.join("src/main.rs"), main_rs)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Write a `.cargo/config.toml` that redirects the wrapper crate's
/// builds into `target_dir`. For in-tree (workspace) projects this is
/// the framework workspace's shared `target/` so common deps stay
/// warm; for external (git-deps) projects it's the user project's
/// own `target/` so runtime-server output lives alongside the rest of the
/// project's build artifacts.
fn write_shared_target_config(dir: &Path, target_dir: &Path) -> Result<()> {
    let config = format!(
        "# GENERATED. Redirect this wrapper's build output to the\n\
         # shared target dir so subsequent builds reuse the cache and\n\
         # the resulting binary lives at a predictable path.\n\
         \n\
         [build]\n\
         target-dir = \"{}\"\n",
        target_dir.display(),
    );
    // The wrapper Cargo.toml carries a `[patch.<registry>]` section, and an
    // undefined registry name there is a hard error. Define it here rather
    // than relying on an ancestor config having done so.
    let config = config + &build_ios::registry_config_block();
    fs::create_dir_all(dir.join(".cargo"))?;
    fs::write(dir.join(".cargo/config.toml"), config)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Cargo invocation
// ---------------------------------------------------------------------------

/// The row this crate's builds are filed under: the host and the sidecar
/// it runs are the runtime-server session's engine.
const EVENTS_TARGET: &str = "runtime-server";

/// The wrapper's dependency closure, for the progress total. Host
/// platform: the wrapper builds natively.
fn closure(wrapper_dir: &Path) -> dev_events::process::Closure {
    dev_events::process::Closure {
        manifest_dir: wrapper_dir.to_path_buf(),
        platform: None,
        features: Vec::new(),
    }
}

fn cargo_build(wrapper_dir: &Path, release: bool, label: &str) -> Result<()> {
    let mut cmd = Command::new("cargo");
    cmd.args(["build"]).current_dir(wrapper_dir);
    if release {
        cmd.arg("--release");
    }

    let reporter = dev_events::global();
    reporter.log(
        format!("build-runtime-server:{label}"),
        format!("cargo build{} (in {})", if release { " --release" } else { "" }, wrapper_dir.display()),
    );
    let (status, _) = dev_events::process::run_cargo(
        &mut cmd,
        &reporter,
        EVENTS_TARGET,
        Some(closure(wrapper_dir)),
    )
    .with_context(|| "spawn `cargo` — is it on your PATH?")?;
    if !status.success() {
        anyhow::bail!("[build-runtime-server:{label}] cargo build exited with {status}");
    }
    Ok(())
}

/// "Fat" build for the sidecar: cargo with `RUSTC_WORKSPACE_WRAPPER`
/// pointing at the running idealyst CLI binary (which dispatches to
/// the `rustc-capture` subcommand via the env-var discriminator),
/// plus `RUSTFLAGS` augmented with `-Csave-temps=true
/// -Clink-dead-code`. Both flags are what dx ships for its
/// equivalent fat build — save-temps keeps the .rcgu.o files on disk
/// past link, and link-dead-code stops the linker from dropping
/// symbols the patch may want to resolve.
fn cargo_build_fat(
    wrapper_dir: &Path,
    release: bool,
    label: &str,
    captures_dir: &Path,
) -> Result<()> {
    let idealyst_bin = std::env::current_exe()
        .context("locate idealyst CLI binary for RUSTC_WORKSPACE_WRAPPER")?;
    let env = hotpatch::fat_build_env(&idealyst_bin, captures_dir);

    let mut cmd = Command::new("cargo");
    cmd.args(["build"]).current_dir(wrapper_dir);
    if release {
        cmd.arg("--release");
    }
    for (k, v) in &env {
        cmd.env(k, v);
    }

    let reporter = dev_events::global();
    reporter.log(
        format!("build-runtime-server:{label}"),
        format!(
            "cargo build (fat){} (in {}; captures → {})",
            if release { " --release" } else { "" },
            wrapper_dir.display(),
            captures_dir.display(),
        ),
    );
    let (status, _) = dev_events::process::run_cargo(
        &mut cmd,
        &reporter,
        EVENTS_TARGET,
        Some(closure(wrapper_dir)),
    )
    .with_context(|| "spawn `cargo` — is it on your PATH?")?;
    if !status.success() {
        anyhow::bail!("[build-runtime-server:{label}] cargo build exited with {status}");
    }
    Ok(())
}

#[cfg(test)]
mod regression_tests {
    //! Wrapper-shape regression tests for `build-runtime-server`.
    //!
    //! These run the wrapper-generation step (cheap, ~ms) without
    //! the `cargo build` that follows it in the real build flow.
    //! They guard against pure plumbing bugs — the kind where the
    //! sidecar compiles fine but, at runtime, doesn't expose what
    //! the rest of the system expects.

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
                worker_bin: None,
                worker_manifest: None,
                server_port: 3000,
                web: Default::default(),
                macos: Default::default(),
                permissions: Default::default(),
                links: Default::default(),
                android: Default::default(),
                nfc: Default::default(),
            },
        }
    }

    fn fake_source(workspace_root: &Path) -> FrameworkSource {
        FrameworkSource::Workspace {
            root: workspace_root.to_path_buf(),
        }
    }

    /// Generate both wrappers into a temp dir; the `TempDir` guard is
    /// returned so the caller keeps them alive.
    fn generate_both() -> (PathBuf, PathBuf, tempfile::TempDir) {
        generate_both_with(&[])
    }

    /// The app these tests generate for: a pre-one-hook app, with a
    /// `sidecar` feature and a legacy recorder hook.
    const LEGACY_APP_TOML: &str = "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n[features]\nsidecar = []\n";
    const LEGACY_APP_LIB: &str = "pub fn register_scene_extensions<H>(_r: &mut R<H>) {}\n\
         #[cfg(feature = \"sidecar\")]\n\
         pub fn register_scene_extensions_recorder(r: &mut dev_server::newcore::SceneRegistry) {\n\
             register_scene_extensions(r);\n\
         }\n";

    fn generate_both_with(app_features: &[String]) -> (PathBuf, PathBuf, tempfile::TempDir) {
        generate_both_for(app_features, LEGACY_APP_TOML, LEGACY_APP_LIB)
    }

    fn generate_both_for(
        app_features: &[String],
        app_toml: &str,
        app_lib: &str,
    ) -> (PathBuf, PathBuf, tempfile::TempDir) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        let sidecar_dir = tmp.path().join("sidecar");
        let host_dir = tmp.path().join("host");
        let cargo_target = tmp.path().join("target");
        let workspace_root = tmp.path().join("framework_workspace");
        std::fs::create_dir_all(project_dir.join("src")).unwrap();
        std::fs::write(project_dir.join("Cargo.toml"), app_toml).unwrap();
        std::fs::write(project_dir.join("src/lib.rs"), app_lib).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();
        let manifest = fake_manifest();
        let source = fake_source(&workspace_root);
        generate_sidecar_wrapper(
            &sidecar_dir,
            &project_dir,
            &source,
            &cargo_target,
            &manifest,
            app_features,
        )
        .expect("generate sidecar wrapper");
        generate_host_wrapper(
            &host_dir,
            &sidecar_dir,
            &project_dir,
            &source,
            &cargo_target,
            &manifest,
        )
        .expect("generate host wrapper");
        (sidecar_dir, host_dir, tmp)
    }

    fn dep_features(deps: &toml::Value, name: &str) -> Vec<String> {
        deps.get(name)
            .and_then(|d| d.get("features"))
            .and_then(|f| f.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The sidecar must enable the dev surface (robot + catalog), the
    /// overlay, AND `hot-reload` — and the host must install the
    /// hot-patch adapter that feeds it.
    ///
    /// dev surface: without it the MCP catalog inventory never registers
    /// and `idealyst mcp` returns zero components in runtime-server mode
    /// (local mode passes the dev feature via cargo instead).
    ///
    /// `hot-reload`: the sidecar and the host are two halves of one
    /// mechanism, and either alone fails SILENTLY — the sidecar without
    /// the split dispatches nothing through the jump table (every save
    /// re-renders the old body); the host without the adapter never
    /// builds a table at all. Both are asserted here so neither can be
    /// dropped on its own.
    #[test]
    fn sidecar_wrapper_enables_dev_overlay_and_hot_reload() {
        let (sidecar_dir, host_dir, _tmp) = generate_both();

        let cargo_toml = std::fs::read_to_string(sidecar_dir.join("Cargo.toml"))
            .expect("read generated sidecar Cargo.toml");
        let parsed: toml::Value = toml::from_str(&cargo_toml).expect("valid TOML");
        let deps = parsed.get("dependencies").expect("deps table");

        // `runtime-core/dev` is the emission gate
        // (`runtime-macros/catalog`) + the `glue::__mcp` anchor + the
        // vocabulary robot registry; `runtime-shared/robot` is the bridge
        // transport that serves them. Dropping either regresses dev
        // sessions to an empty MCP catalog.
        let facade_feats = dep_features(deps, "runtime-core");
        assert!(
            facade_feats.iter().any(|f| f == "dev"),
            "sidecar runtime-core dep must enable `dev`: {facade_feats:?}",
        );
        // Both halves of the overlay, and both are load-bearing: the
        // tags come from `runtime-core/ui-overlay` on the USER crate's
        // sites, the applier from `dev-server/ui-overlay` in the
        // sidecar. Either alone is a dev loop that accepts patches and
        // changes nothing.
        assert!(
            facade_feats.iter().any(|f| f == "ui-overlay"),
            "sidecar runtime-core dep must enable `ui-overlay` so the app's \
             `ui!` sites carry tags: {facade_feats:?}",
        );
        let dev_server_feats = dep_features(deps, "dev-server");
        assert!(
            dev_server_feats.iter().any(|f| f == "ui-overlay"),
            "sidecar dev-server dep must enable `ui-overlay` so it can apply \
             a patch: {dev_server_feats:?}",
        );

        let shared_feats = dep_features(deps, "runtime-shared");
        assert!(
            shared_feats.iter().any(|f| f == "robot"),
            "sidecar runtime-shared dep must enable `robot` (the bridge \
             transport): {shared_feats:?}",
        );
        // `hot-reload` is what puts every component body behind the
        // subsecond jump table. Without it on the SIDECAR, the host
        // would build and apply a patch that rebinds nothing and each
        // save would silently re-render the old code.
        assert!(
            facade_feats.iter().any(|f| f == "hot-reload"),
            "sidecar runtime-core dep must enable `hot-reload` (the #[component] \
             dispatch split): {facade_feats:?}",
        );

        let host_main = std::fs::read_to_string(host_dir.join("src/main.rs")).unwrap();
        // The other half of the same pair: the sidecar can dispatch
        // through a table only if the host builds and ships one.
        assert!(
            host_main.contains("HotPatchBuilder::new(captures_dir"),
            "host must construct the hot-patch builder:\n{host_main}",
        );
        assert!(
            host_main.contains("Some(Box::new(BuilderAdapter(b))"),
            "host must install the adapter, not ride the respawn path:\n{host_main}",
        );
        // Construction failure stays non-fatal — respawn is the
        // always-works fallback and a dev session must still come up.
        assert!(
            host_main.contains("falling back to rebuild-and-respawn"),
            "host must degrade to respawn when the builder cannot be built:\n{host_main}",
        );
        // The respawn fallback has to rebuild through the same rustc
        // wrapper the fat build used, and the host cannot find that
        // binary itself (`current_exe()` there is the host). Baked in
        // at generation time; without it every respawn recompiles the
        // world and leaves the captures describing the old source.
        assert!(
            host_main.contains("let idealyst_bin = PathBuf::from(\""),
            "host must bake the CLI path for the respawn env:\n{host_main}",
        );
        assert!(
            host_main.contains("fn rebuild_env") && host_main.contains("fn sidecar_rebuilt"),
            "adapter must forward both respawn hooks:\n{host_main}",
        );
    }

    /// `idealyst dev --features vello` did nothing in runtime-server mode:
    /// the app's code runs in the sidecar, whose dependency on the app
    /// carried only `sidecar`. The asked-for features ride on that
    /// dependency.
    #[test]
    fn regression_app_features_reach_the_sidecar_dependency() {
        let (sidecar_dir, _host_dir, _tmp) = generate_both_with(&["vello".to_string()]);
        let cargo_toml = std::fs::read_to_string(sidecar_dir.join("Cargo.toml")).unwrap();
        let parsed: toml::Value = toml::from_str(&cargo_toml).expect("valid TOML");
        let deps = parsed.get("dependencies").expect("deps table");
        assert_eq!(dep_features(deps, "demo"), vec!["sidecar".to_string(), "vello".to_string()], "{cargo_toml}");
    }

    /// An app with only the one hook and no `sidecar` feature: the
    /// sidecar hands `run_newcore` the app's `register_scene_extensions`
    /// (the fn-pointer coercion instantiates it at the recorder registry)
    /// and asks the app for no feature it doesn't declare.
    #[test]
    fn sidecar_wrapper_calls_the_one_hook() {
        let (sidecar_dir, _host_dir, _tmp) = generate_both_for(
            &[],
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n",
            "pub fn register_scene_extensions<H>(_r: &mut R<H>) {}\n",
        );
        let main_rs = std::fs::read_to_string(sidecar_dir.join("src/main.rs")).unwrap();
        assert!(
            main_rs.contains("run_newcore(demo::app, demo::register_scene_extensions)"),
            "{main_rs}",
        );
        assert!(!main_rs.contains("register_scene_extensions_recorder"), "{main_rs}");
        let cargo_toml = std::fs::read_to_string(sidecar_dir.join("Cargo.toml")).unwrap();
        let parsed: toml::Value = toml::from_str(&cargo_toml).expect("valid TOML");
        let deps = parsed.get("dependencies").expect("deps table");
        assert!(dep_features(deps, "demo").is_empty(), "{cargo_toml}");
    }

    /// The fallback: an app that still exports the legacy
    /// `register_scene_extensions_recorder` (behind `sidecar`) boots
    /// through `dev_server::sidecar::run_newcore` with that hook, and takes
    /// a plain `features = ["sidecar"]` dep (no core pin — there is one
    /// core).
    #[test]
    fn sidecar_wrapper_falls_back_to_a_legacy_recorder_hook() {
        let (sidecar_dir, _host_dir, _tmp) = generate_both();

        let cargo_toml = std::fs::read_to_string(sidecar_dir.join("Cargo.toml")).unwrap();
        let parsed: toml::Value = toml::from_str(&cargo_toml).expect("valid TOML");
        let deps = parsed.get("dependencies").expect("deps table");

        let user = deps.get("demo").expect("user crate dep");
        assert!(
            user.get("default-features").is_none(),
            "user crate keeps its own defaults (one core):\n{cargo_toml}",
        );
        assert_eq!(dep_features(deps, "demo"), vec!["sidecar".to_string()], "{cargo_toml}");
        assert!(
            !cargo_toml.contains("old-core"),
            "wrapper must not mention old-core:\n{cargo_toml}",
        );
        // The scene-session module is unconditional; the wrapper must not
        // name a `new-core` feature (an unknown feature is a hard cargo
        // resolution error, and a generated Cargo.toml is not type-checked).
        assert!(
            !dep_features(deps, "dev-server").iter().any(|f| f == "new-core"),
            "dev-server has no `new-core` feature any more:\n{cargo_toml}",
        );

        let main_rs = std::fs::read_to_string(sidecar_dir.join("src/main.rs")).unwrap();
        assert!(
            main_rs.contains("dev_server::sidecar::run_newcore"),
            "sidecar boots through run_newcore:\n{main_rs}",
        );
        assert!(
            main_rs.contains("demo::register_scene_extensions_recorder"),
            "sidecar registers through the scene-registry seam:\n{main_rs}",
        );
    }
}
