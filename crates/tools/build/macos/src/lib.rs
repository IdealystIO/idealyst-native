//! Build orchestration for `idealyst build --macos`.
//!
//! Generates a tiny binary wrapper at:
//!
//! ```text
//! <workspace>/target/idealyst/<project>/macos/
//! ```
//!
//! The wrapper depends on the user's crate and boots its `app()` through
//! `idealyst::boot::appkit::run` (or `boot::winit::run` with `--gpu`), the
//! same boot an app's own `idealyst::entry!` reaches under the `appkit` /
//! `gpu` feature, plus the dev-only wiring. Builds the wrapper via
//! `cargo build`, returns the produced binary's path.
//!
//! Mirrors `build-sim` for the sim runtime — same template shape.
//! Like every generated wrapper it builds into a target dir private to
//! it, with its `Cargo.lock` seeded from the app's, and prunes that dir
//! to the units its recorded variants use after each build
//! (`build_ios::wrapper_target_dir`, `docs/registry.md` "Generated
//! wrappers").

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use build_ios::{parse_manifest, FrameworkSource, Manifest};

/// Which wrapper to generate. `Local` builds a binary that depends
/// on the user crate and mounts `app()` in-process via
/// `host_appkit::run`. `Aas` builds a binary that does NOT depend on
/// the user crate — `host_appkit::run_aas` connects to a dev-server
/// over WebSocket and applies the sidecar's command stream. The two
/// modes land in distinct wrapper dirs (`macos/` vs `macos-runtime-server/`)
/// and produce distinct binary names so they coexist on disk.
///
/// `Gpu` mounts `app()` in-process like `Local`, but in a `host-winit`
/// window drawn by the GPU renderer (`render-wgpu`) with the macOS native
/// skin, instead of AppKit widgets: `idealyst dev --macos --gpu`. It has
/// its own wrapper dir (`macos-gpu/`) and binary name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildMode {
    Local,
    RuntimeServer,
    Gpu,
}

impl BuildMode {
    pub fn is_runtime_server(self) -> bool {
        matches!(self, BuildMode::RuntimeServer)
    }
}

#[derive(Clone, Debug)]
pub struct BuildOptions {
    /// Compile with `--release`. Default: debug. Native macOS builds
    /// are usually for dev iteration; release matters for shipping.
    pub release: bool,
    /// Which wrapper template to generate (local-mount vs runtime-server).
    pub mode: BuildMode,
    /// Cargo features to enable on the cargo invocation. Forwarded
    /// as `--features <list>`. Used by `idealyst dev` to pass `dev`
    /// (→ `runtime-core/dev` + `runtime-shared/robot`) so the Robot
    /// bridge auto-starts.
    pub user_features: Vec<String>,
    /// Framework-source resolution: workspace path-deps for in-tree
    /// projects, git deps for external installs. Same shape sim uses.
    pub source: FrameworkSource,
    /// Build a **universal** binary (arm64 + x86_64 lipo'd together) so the
    /// `.app` runs on both Apple Silicon and Intel Macs. Used by `idealyst
    /// publish macos` — the App Store rejects an arm64-only build unless the
    /// deployment target is ≥ 12.0 (error 409). The dev/run path leaves this
    /// `false` and builds the host arch only (one fast compile).
    pub universal: bool,
}

/// SDK-declared bundles nested in the `.app` (plug-ins, system extensions)
/// and the entitlements they need on the app. See the module docs.
pub mod sdk_bundles;

#[derive(Debug)]
pub struct BuildArtifact {
    /// Path to the produced macOS binary (ready to spawn) — the
    /// cargo-emitted binary; `run-macos` wraps it in the `.app`.
    pub binary: PathBuf,
    /// Wrapper crate directory. Useful for debugging the template
    /// or for `idealyst scaffold macos` to take ownership later.
    pub wrapper_dir: PathBuf,
    /// The bundles the app's SDKs declared, built for the same target(s)
    /// as `binary`, and the app entitlements they need. Whatever lays out
    /// the `.app` must place and sign them (`sdk_bundles::assemble`).
    pub sdk: sdk_bundles::SdkBundles,
}

/// Build the macOS wrapper for `project_dir` with `opts`.
pub fn build(project_dir: &Path, opts: BuildOptions) -> Result<BuildArtifact> {
    let project_dir = fs::canonicalize(project_dir)
        .with_context(|| format!("resolve project dir {}", project_dir.display()))?;
    let manifest = parse_manifest(&project_dir)?;

    let wrapper_root = opts.source.wrapper_root(&project_dir);
    let subdir = match opts.mode {
        BuildMode::Local => "macos",
        BuildMode::RuntimeServer => "macos-runtime-server",
        BuildMode::Gpu => "macos-gpu",
    };
    let wrapper_dir = wrapper_root.join(&manifest.name).join(subdir);
    build_ios::retention::prepare(&wrapper_dir)?;
    // PRIVATE to the wrapper — see `build_ios::wrapper_target_dir`. It used
    // to be the project's shared `target/`; what that sharing was worth
    // (nearly nothing) is measured in `docs/registry.md` "Generated
    // wrappers".
    let cargo_target_dir = build_ios::wrapper_target_dir(&wrapper_dir);

    generate_wrapper(&wrapper_dir, &cargo_target_dir, &project_dir, &manifest, &opts)?;
    let extra_features: &[&str] = if opts.mode.is_runtime_server() {
        // Activate the wrapper crate's `aas` feature, which forwards
        // to `host-appkit/runtime-server` → `backend-macos/runtime-server`.
        // Without this, the wrapper's `main()` calls `run_aas` which
        // doesn't exist in the local-render build.
        &["aas"]
    } else {
        &[]
    };
    let profile = if opts.release { "release" } else { "debug" };
    let bin_name = binary_name(&manifest.name, opts.mode);

    let binary = if opts.universal {
        build_universal(
            &wrapper_dir,
            &cargo_target_dir,
            opts.release,
            &opts.user_features,
            extra_features,
            &bin_name,
            profile,
            &manifest.app.macos.min_version,
        )?
    } else {
        cargo_build(
            &wrapper_dir,
            &cargo_target_dir,
            opts.release,
            &opts.user_features,
            extra_features,
            None,
            None,
        )?;
        cargo_target_dir.join(profile).join(&bin_name)
    };
    if !binary.is_file() {
        anyhow::bail!(
            "cargo build reported success but macOS binary not at {}",
            binary.display(),
        );
    }
    ship_assets(&project_dir, &binary)?;
    // A runtime-server wrapper does not depend on the user crate, so its
    // graph holds no SDK declarations.
    let sdk = if opts.mode.is_runtime_server() {
        sdk_bundles::SdkBundles::default()
    } else {
        let patch_block = opts.source.patch_block();
        build_sdk_bundles(
            &SdkSite {
                graph_manifest: &wrapper_dir.join("Cargo.toml"),
                work_dir: &wrapper_dir,
                target_dir: &cargo_target_dir,
                project_dir: &project_dir,
                patch_block: &patch_block,
                release: opts.release,
                universal: opts.universal.then_some(manifest.app.macos.min_version.as_str()),
            },
            &manifest,
        )?
    };
    Ok(BuildArtifact {
        binary,
        wrapper_dir,
        sdk,
    })
}

/// Where [`build_sdk_bundles`] reads and builds.
pub struct SdkSite<'a> {
    /// The manifest whose dependency graph declares the bundles: the app's
    /// own `Cargo.toml` for a plain-cargo build, the CLI wrapper's for
    /// `idealyst build --macos`.
    pub graph_manifest: &'a Path,
    /// Where each bundle's generated build crate goes.
    pub work_dir: &'a Path,
    pub target_dir: &'a Path,
    pub project_dir: &'a Path,
    /// `[patch]` tables for the generated crates (empty when the framework
    /// comes from a registry).
    pub patch_block: &'a str,
    pub release: bool,
    /// `Some(deployment target)` for a universal (lipo'd) build.
    pub universal: Option<&'a str>,
}

/// Discover the SDKs' macOS declarations in `site.graph_manifest`'s graph
/// and build every declared bundle's package for the app's target(s).
pub fn build_sdk_bundles(site: &SdkSite<'_>, manifest: &Manifest) -> Result<sdk_bundles::SdkBundles> {
    let decls = sdk_bundles::discover(site.graph_manifest)?;
    if decls.bundles.is_empty() {
        return Ok(sdk_bundles::SdkBundles { app_entitlements: decls.app_entitlements, bundles: Vec::new() });
    }
    // Nested bundle ids are derived from the app's, and the OS checks the
    // prefix (a system extension's id must extend its app's), so a
    // placeholder id would only fail later.
    let bundle_id = manifest.app.require_bundle_id().with_context(|| {
        format!(
            "{} declares a macOS bundle nested in the app; its id derives from the app's bundle_id",
            decls.bundles[0].declarer
        )
    })?;
    let app = sdk_bundles::AppIdentity {
        bundle_id,
        name: &manifest.app.name,
        version: &manifest.app.version,
        team_id: None,
    };
    let build_site = sdk_bundles::BuildSite {
        wrapper_dir: site.work_dir,
        target_dir: site.target_dir,
        project_dir: site.project_dir,
        patch_block: site.patch_block,
        release: site.release,
        universal: site.universal,
    };
    sdk_bundles::build_all(decls, &app, &build_site)
}

/// Ship the app crate's `assets/` to `<exe dir>/assets/`, where the
/// AppKit host (a bare binary's `NSBundle.mainBundle` resource path IS its directory) reads `asset!` files at runtime. Incremental and symlink-safe;
/// see [`build_ios::app_assets`].
fn ship_assets(project_dir: &Path, binary: &Path) -> Result<()> {
    build_ios::app_assets::stage_app_assets_beside(project_dir, binary).map(|_| ())
}

/// Produced-binary name. Suffixed with `-macos` (local-mount) or
/// `-macos-runtime-server` (runtime-server-client) so the two coexist on disk without
/// colliding with each other or the user crate's lib/bin name.
fn binary_name(project_name: &str, mode: BuildMode) -> String {
    match mode {
        BuildMode::Local => format!("{project_name}-macos"),
        BuildMode::RuntimeServer => format!("{project_name}-macos-runtime-server"),
        BuildMode::Gpu => format!("{project_name}-macos-gpu"),
    }
}

fn generate_wrapper(
    wrapper_dir: &Path,
    cargo_target_dir: &Path,
    project_dir: &Path,
    manifest: &Manifest,
    opts: &BuildOptions,
) -> Result<()> {
    fs::create_dir_all(wrapper_dir.join("src"))
        .with_context(|| format!("create {}", wrapper_dir.display()))?;

    let bin_name = binary_name(&manifest.name, opts.mode);

    // `host-appkit` is the only required dep in both modes. runtime-server mode
    // additionally needs the `runtime-server` feature forwarded; we
    // declare a wrapper-local `aas` feature that turns it on.
    let host_dep = opts.source.dep("crates/gpu-backend/host/appkit", &[]);
    // `runtime-core` + `runtime-shared` as DIRECT deps: cargo only
    // resolves a `<dep>/<feat>` spec for a direct dependency of the
    // package being built, and the wrapper's own `dev` feature maps onto
    // them. The facade carries the catalog anchor + emission gate;
    // runtime-shared carries the bridge transport and the substrate
    // names this wrapper spells directly (`robot::bridge`).
    let runtime_core_dep = opts.source.dep("crates/runtime/core", &[]);
    let shared_dep = opts.source.dep("crates/runtime/shared", &[]);

    let bundle_id = manifest
        .app
        .bundle_id
        .clone()
        .unwrap_or_else(|| format!("com.example.{}", manifest.name));

    let (deps_block, features_block, main_rs) = match opts.mode {
        BuildMode::Local => {
            // Plain path dep on the user crate: the app's own defaults
            // select its prim families / feature set, and there is only
            // one core to select.
            let user_dep = format!("{{ path = \"{}\" }}", project_dir.display());
            let host_dep = opts
                .source
                .dep("crates/gpu-backend/host/appkit", &[]);
            // The facade's AppKit shell boots the app
            // (`build_ios::facade_boot`); `host-appkit` stays a direct dep
            // for the dev wiring.
            let facade_dep = opts
                .source
                .dep("crates/idealyst", &[build_ios::facade_boot::Shell::Appkit.feature()]);
            let deps = format!(
                "host-appkit = {host_dep}\n\
                 idealyst = {facade_dep}\n\
                 runtime-core = {runtime_core_dep}\n\
                 runtime-shared = {shared_dep}\n\
                 {user_name} = {user_dep}\n",
                host_dep = host_dep,
                runtime_core_dep = runtime_core_dep,
                shared_dep = shared_dep,
                user_name = manifest.name,
                user_dep = user_dep,
            );
            // `dev` turns on THREE things, and all three are load-bearing:
            //   runtime-core/dev      the robot element REGISTRY + catalog
            //                         emission gate
            //   runtime-shared/robot  the bridge TRANSPORT (what makes
            //                         `robot::bridge::set_app_identity`
            //                         below resolve)
            //   host-appkit/robot     the boot-time `install_robot_env`,
            //                         which points the transport at the
            //                         registry this core fills
            // Without the third the bridge binds, answers, and reports an
            // empty app — the Inspector connects and shows no components.
            // Same three as the iOS and Linux wrappers. (Runtime-server
            // mode below needs no third: the sidecar owns the registry and
            // wires its own router.)
            let features = "[features]\n\
                dev = [\"runtime-core/dev\", \"runtime-shared/robot\", \"host-appkit/robot\"]\n"
                .to_string();
            let main = local_main_rs(
                &manifest.lib_name,
                &manifest.name,
                &bundle_id,
                &project_dir.display().to_string(),
            );
            (deps, features, main)
        }
        BuildMode::Gpu => {
            let user_dep = format!("{{ path = \"{}\" }}", project_dir.display());
            let winit_dep = opts.source.dep("crates/gpu-backend/host/winit", &[]);
            // The facade's `gpu` shell builds the profile and the macOS
            // skin and boots the app; `host-winit` stays a direct dep for
            // the dev wiring.
            let facade_dep = opts
                .source
                .dep("crates/idealyst", &[build_ios::facade_boot::Shell::Gpu.feature()]);
            let deps = format!(
                "host-winit = {winit_dep}\n\
                 idealyst = {facade_dep}\n\
                 runtime-core = {runtime_core_dep}\n\
                 runtime-shared = {shared_dep}\n\
                 {user_name} = {user_dep}\n",
                user_name = manifest.name,
            );
            // The same three as the AppKit wrapper, with `host-winit/robot`
            // as the third: it turns on `render-wgpu/robot`, which points the
            // bridge at the registry the mount fills, and registers the live
            // `screenshot` verb. Without it the bridge answers from an empty
            // registry.
            let features = "[features]\n\
                dev = [\"runtime-core/dev\", \"runtime-shared/robot\", \"host-winit/robot\"]\n"
                .to_string();
            let main = gpu_main_rs(
                &manifest.lib_name,
                &manifest.name,
                &bundle_id,
                &project_dir.display().to_string(),
            );
            (deps, features, main)
        }
        BuildMode::RuntimeServer => {
            // No dep on the user crate — the sidecar owns it. The
            // wrapper just connects to the dev-server URL (set by
            // the CLI via `IDEALYST_DEV_ENDPOINT`) and applies
            // whatever stream arrives.
            let shell_dep = opts
                .source
                .dep("crates/dev/runtime-server-shell", &["runtime-server"]);
            let deps = format!(
                "host-appkit = {host_dep}\n\
                 runtime-core = {runtime_core_dep}\n\
                 runtime-shared = {shared_dep}\n\
                 runtime-server-shell-native = {shell_dep}\n",
                host_dep = host_dep,
                runtime_core_dep = runtime_core_dep,
                shared_dep = shared_dep,
                shell_dep = shell_dep,
            );
            // `aas` toggles the host-appkit runtime-server variant; `dev`
            // additionally enables Robot bridge + MCP catalog.
            let features = "[features]\n\
                aas = [\"host-appkit/runtime-server\"]\n\
                dev = [\"runtime-core/dev\", \"runtime-shared/robot\"]\n"
                .to_string();
            let main = aas_main_rs(&bundle_id, &manifest.name, &bin_name);
            (deps, features, main)
        }
    };

    let cargo_toml = format!(
        r#"# GENERATED by `idealyst build --macos` ({mode}). Do not edit — rewritten every build.
#
# AppKit wrapper. {mode_desc}
# Produces a desktop binary at `<target>/<profile>/{bin_name}`.

[workspace]

[package]
name = "{bin_name}"
version = "0.0.1"
edition = "2021"

[dependencies]
{deps_block}
{features_block}
# objc2 verifies every Objective-C message's argument and return encodings
# when IT is built with debug assertions — a class-method lookup plus an
# encoding parse on each `msg_send!`, which in a dev build was about a third
# of the time spent mounting views (a scrolled table builds hundreds). The
# checks exist to catch a wrong `msg_send!` signature in the BACKEND; the
# framework's own test builds keep them. The app and framework crates keep
# their debug assertions.
[profile.dev.package.objc2]
debug-assertions = false
{patch_block}"#,
        mode = match opts.mode {
            BuildMode::Local => "local",
            BuildMode::RuntimeServer => "runtime-server",
            BuildMode::Gpu => "gpu",
        },
        mode_desc = match opts.mode {
            BuildMode::RuntimeServer => {
                "Connects to the dev-server and renders commands from the sidecar; \
                 does NOT depend on the user crate."
            }
            BuildMode::Local => "Depends on `host-appkit` + the user crate, mounts `app()` in-process.",
            BuildMode::Gpu => {
                "Depends on `host-winit` + the user crate, mounts `app()` in-process \
                 and draws it with the GPU renderer."
            }
        },
        bin_name = bin_name,
        deps_block = deps_block,
        features_block = features_block,
        // Redirect the USER crate's git-pinned framework deps onto the same
        // local checkout this wrapper uses. The wrapper is its own
        // `[workspace]`, so a `[patch]` in the user's workspace root is INERT
        // here — cargo only honours the patch table of the workspace being
        // built. Without it, an out-of-tree project whose framework source
        // resolved to `Workspace` gets the wrapper on path deps and the app
        // crate on git deps: two `runtime_scene` instances and "expected
        // `Element`, found `Element`" at the wrapper→app boundary. Empty in
        // `Git` mode. Same fix as the iOS/SSR/runtime-server wrappers.
        patch_block = opts.source.patch_block(),
    );

    write_target_config(wrapper_dir, cargo_target_dir)?;
    // The app workspace's debug-info and incremental settings: a wrapper is
    // its own workspace, so cargo reads no `[profile]` but this manifest's.
    let cargo_toml = build_ios::with_app_profiles(&cargo_toml, wrapper_dir, project_dir);
    build_ios::write_if_changed(&wrapper_dir.join("Cargo.toml"), &cargo_toml)?;
    build_ios::write_if_changed(&wrapper_dir.join("src/main.rs"), &main_rs)?;
    // The wrapper is its own `[workspace]` with its own lock. Seed it from
    // the app's (re-seeding whenever that changes), so the wrapper builds
    // exactly the versions the app locked — neither frozen at its first
    // resolve nor re-resolved against the registry every run. Safe because
    // the target dir is private (`build_ios::seed_wrapper_lockfile`).
    build_ios::seed_wrapper_lockfile(wrapper_dir, project_dir)?;
    Ok(())
}

/// Local wrapper `main`: mounts through `host_appkit::run_with`,
/// which owns the world + scene registry + flush driver + viewport
/// source.
fn local_main_rs(
    user_lib: &str,
    app_name: &str,
    bundle_id: &str,
    project_root: &str,
) -> String {
    // A Rust string literal, quotes included — the path is spliced into
    // generated source and may contain `"` or `\`.
    let project_root = format!("{project_root:?}");
    let boot = build_ios::facade_boot::boot_items(
        user_lib,
        build_ios::facade_boot::Shell::Appkit,
        &build_ios::facade_boot::BootConfig { name: app_name, bundle_id, cell_size: None },
    );
    format!(
        r#"//! GENERATED by `idealyst build --macos` (local-mount).
//! Wrapper binary for the AppKit-backed native macOS runtime.

fn main() {{
    // `--emit-catalog`: dump the MCP catalog JSON to stdout and exit
    // without launching the AppKit host. This is what `idealyst mcp`
    // (with `--from-bin <this-binary>`) spawns to extract the project's
    // catalog. Only available in `dev` builds — the `catalog` feature on
    // `runtime-core` (transitively on via `dev`) is what makes
    // `__mcp::catalog_json()` reachable.
    #[cfg(feature = "dev")]
    {{
        if std::env::args().any(|a| a == "--emit-catalog") {{
            let json = ::runtime_core::__mcp::catalog_json();
            println!("{{}}", ::runtime_core::__serde_json::to_string_pretty(&json).unwrap());
            return;
        }}
    }}

    // Register the project's identity for the Robot bridge's per-process
    // registration file (`~/.idealyst/apps/<name>-<pid>.json`), then start
    // the bridge. Absent when the `dev` feature is off (bridge not built).
    //
    // The start is DEFERRED to `on_main_loop_start`: the bridge's poll is
    // scheduler-driven and `run_with` installs the scheduler, then blocks
    // in the run loop. A relay URL (`idealyst dev` hosts one and sets it)
    // means dial out; otherwise bind a local listener — the choice the
    // iOS / Linux wrappers and the runtime-server sidecar make. Without
    // this the app never reached the CLI's relay, which then answered
    // every Inspector / MCP verb "no app connected".
    #[cfg(feature = "dev")]
    {{
        ::runtime_shared::robot::bridge::set_app_identity(
            ::runtime_shared::robot::bridge::AppIdentity {{
                name: "{app_name}".to_string(),
                bundle_id: Some("{bundle_id}".to_string()),
                // Baked in at generation time: project-scoped discovery
                // (`idealyst mcp` / `idealyst test` in a project dir)
                // filters on it.
                project_root: Some({project_root}.to_string()),
            }},
        );
        host_appkit::on_main_loop_start(|| {{
            match ::runtime_shared::robot::bridge::relay_url_from_env() {{
                Some(url) => ::runtime_shared::robot::bridge::start_relay_client(url),
                None => ::runtime_shared::robot::bridge::start_auto_polling(
                    ::runtime_shared::robot::bridge::DEFAULT_PORT,
                ),
            }}
        }});
    }}

    // `idealyst::boot::appkit::run`: the same boot as the app's own
    // `entry!`. It mounts through `host_appkit::run_with`, so the user
    // crate's `register_scene_extensions` seam runs after
    // `register_builtins` — how SDK payload handlers (canvas, codeblock,
    // table, …) register their per-backend implementations. An
    // unregistered payload panics at realize, so the seam is load-bearing.
    boot();
}}

{boot}"#,
        app_name = app_name,
        bundle_id = bundle_id,
    )
}

fn gpu_main_rs(
    user_lib: &str,
    app_name: &str,
    bundle_id: &str,
    project_root: &str,
) -> String {
    let project_root = format!("{project_root:?}");
    let boot = build_ios::facade_boot::boot_items(
        user_lib,
        build_ios::facade_boot::Shell::Gpu,
        &build_ios::facade_boot::BootConfig { name: app_name, bundle_id, cell_size: None },
    );
    format!(
        r#"//! GENERATED by `idealyst build --macos --gpu`.
//! Wrapper binary: the app in a `host-winit` window, drawn by the GPU
//! renderer with the macOS native skin.

fn main() {{
    // `--emit-catalog`: dump the MCP catalog JSON and exit without
    // opening a window (`idealyst mcp --from-bin`). `dev` builds only.
    #[cfg(feature = "dev")]
    {{
        if std::env::args().any(|a| a == "--emit-catalog") {{
            let json = ::runtime_core::__mcp::catalog_json();
            println!("{{}}", ::runtime_core::__serde_json::to_string_pretty(&json).unwrap());
            return;
        }}
    }}

    // Register the project's identity for the Robot bridge, then start
    // it once the loop turns: its poll is scheduler-driven, and
    // `run_with` installs the scheduler. A relay URL (`idealyst dev`
    // sets one) means dial out; otherwise bind a local listener.
    #[cfg(feature = "dev")]
    {{
        ::runtime_shared::robot::bridge::set_app_identity(
            ::runtime_shared::robot::bridge::AppIdentity {{
                name: "{app_name}".to_string(),
                bundle_id: Some("{bundle_id}".to_string()),
                // Project-scoped discovery filters on it.
                project_root: Some({project_root}.to_string()),
            }},
        );
        host_winit::on_main_loop_start(|| {{
            match ::runtime_shared::robot::bridge::relay_url_from_env() {{
                Some(url) => ::runtime_shared::robot::bridge::start_relay_client(url),
                None => ::runtime_shared::robot::bridge::start_auto_polling(
                    ::runtime_shared::robot::bridge::DEFAULT_PORT,
                ),
            }}
        }});
    }}

    // `idealyst::boot::winit::run`: the same boot as the app's own
    // `entry!` under the `gpu` feature. It opens the window with the macOS
    // native skin and mounts through `host_winit::run_with`, so the app's
    // `register_scene_extensions` seam runs after the builtins.
    boot();
}}

{boot}"#,
    )
}

fn aas_main_rs(_bundle_id: &str, app_name: &str, bin_name: &str) -> String {
    // runtime-server wrapper. No user-crate dep — the sidecar runs `app()`
    // remotely and ships commands over WebSocket. The dev-server URL
    // is resolved from the `IDEALYST_DEV_ENDPOINT` env var that
    // `idealyst dev` sets on the spawned macOS child process.
    format!(
        r#"//! GENERATED by `idealyst build --macos --aas` (runtime-server-client).
//! Wrapper binary that runs as a thin client of an runtime-server dev-server;
//! does NOT depend on the user crate.

fn main() {{
    let url = runtime_server_shell_native::endpoint_or_panic();
    let opts = host_appkit::RunOptions {{
        title: "{app_name}".to_string(),
        width: 1024.0,
        height: 768.0,
    }};
    if let Err(e) = host_appkit::run_aas(&url, opts) {{
        eprintln!("[{bin_name}] runtime error: {{e}}");
        std::process::exit(1);
    }}
}}
"#,
        app_name = app_name,
        bin_name = bin_name,
    )
}

/// The wrapper's `.cargo/config.toml`: its private target dir + the
/// framework registry (`build_ios::private_target_config`).
fn write_target_config(dir: &Path, target_dir: &Path) -> Result<()> {
    let config = build_ios::private_target_config("idealyst build --macos", target_dir);
    fs::create_dir_all(dir.join(".cargo"))?;
    build_ios::write_if_changed(&dir.join(".cargo/config.toml"), &config)?;
    Ok(())
}

/// Build the wrapper into `target_dir`, then prune that dir to the units
/// its recorded variants use (`build_ios::build_wrapper`).
#[allow(clippy::too_many_arguments)]
fn cargo_build(
    wrapper_dir: &Path,
    target_dir: &Path,
    release: bool,
    user_features: &[String],
    extra_features: &[&str],
    target: Option<&str>,
    deployment_target: Option<&str>,
) -> Result<()> {
    let mut cmd = Command::new("cargo");
    cmd.args(["build"]);
    if release {
        cmd.arg("--release");
    }
    if let Some(t) = target {
        cmd.args(["--target", t]);
    }
    // Pin the deployment target so BOTH arches report the same minOS as the
    // bundle's `LSMinimumSystemVersion` (x86_64 otherwise defaults to a much
    // older floor than aarch64's 11.0).
    if let Some(dt) = deployment_target {
        cmd.env("MACOSX_DEPLOYMENT_TARGET", dt);
    }
    let mut combined: Vec<String> = user_features.to_vec();
    combined.extend(extra_features.iter().map(|s| (*s).to_string()));
    if !combined.is_empty() {
        cmd.arg("--features").arg(combined.join(","));
    }
    eprintln!(
        "[build-macos] cargo build{}{}{} (in {})",
        if release { " --release" } else { "" },
        target.map(|t| format!(" --target {t}")).unwrap_or_default(),
        if combined.is_empty() {
            String::new()
        } else {
            format!(" --features {}", combined.join(","))
        },
        wrapper_dir.display(),
    );
    let spec = build_ios::target_gc::BuildSpec::wrapper(target_dir, target, release, &combined);
    build_ios::build_wrapper("build-macos", wrapper_dir, &mut cmd, &spec)?;
    Ok(())
}

/// The two macOS arches a universal binary spans.
const UNIVERSAL_TARGETS: [&str; 2] = ["aarch64-apple-darwin", "x86_64-apple-darwin"];

/// Build each arch in [`UNIVERSAL_TARGETS`] and `lipo` them into one fat
/// binary, returned. Each arch lands in `target/<triple>/<profile>/`; the
/// merged binary is written to `target/<profile>/<bin>` (the same path a
/// non-universal build would produce, so downstream bundle assembly is
/// unchanged).
#[allow(clippy::too_many_arguments)]
fn build_universal(
    wrapper_dir: &Path,
    cargo_target_dir: &Path,
    release: bool,
    user_features: &[String],
    extra_features: &[&str],
    bin_name: &str,
    profile: &str,
    deployment_target: &str,
) -> Result<PathBuf> {
    let mut arch_binaries = Vec::with_capacity(UNIVERSAL_TARGETS.len());
    for target in UNIVERSAL_TARGETS {
        ensure_rust_target(target);
        cargo_build(
            wrapper_dir,
            cargo_target_dir,
            release,
            user_features,
            extra_features,
            Some(target),
            Some(deployment_target),
        )?;
        let bin = cargo_target_dir.join(target).join(profile).join(bin_name);
        if !bin.is_file() {
            anyhow::bail!(
                "universal build: {target} slice not found at {}",
                bin.display(),
            );
        }
        arch_binaries.push(bin);
    }

    let universal = cargo_target_dir.join(profile).join(bin_name);
    lipo_create(&arch_binaries, &universal)?;
    Ok(universal)
}

/// Best-effort `rustup target add <target>` so the x86_64 slice can build on
/// an Apple-Silicon host (no-op if already installed, or if `rustup` isn't
/// the toolchain manager — the subsequent `cargo build --target` then
/// surfaces a clear "can't find crate for `std`" if the target is missing).
fn ensure_rust_target(target: &str) {
    let _ = Command::new("rustup")
        .args(["target", "add", target])
        .status();
}

/// `lipo -create <slices…> -output <universal>`.
fn lipo_create(slices: &[PathBuf], output: &Path) -> Result<()> {
    eprintln!(
        "[build-macos] lipo -create → {} (universal arm64 + x86_64)",
        output.display(),
    );
    let mut cmd = Command::new("lipo");
    cmd.arg("-create");
    for s in slices {
        cmd.arg(s);
    }
    cmd.arg("-output").arg(output);
    let status = cmd
        .status()
        .with_context(|| "spawn `lipo` — part of the Xcode command-line tools")?;
    if !status.success() {
        anyhow::bail!("[build-macos] lipo failed (exit {status})");
    }
    Ok(())
}

#[cfg(test)]
mod regression_tests {
    //! Wrapper-shape regressions for `build-macos`.
    //!
    //! macOS uses a wrapper-local `dev` feature: the cargo
    //! `--features dev` invocation from
    //! `cli/cmd/dev.rs::dev_user_features_native` activates it, and it in
    //! turn pulls in `runtime-core/dev` (catalog + robot registry) and
    //! `runtime-shared/robot` (the bridge transport) — plus, for a
    //! local wrapper, `host-appkit/robot` (the wiring between them). If either half of
    //! that mapping is dropped, `idealyst mcp` against a running macOS
    //! dev session returns an empty catalog.
    //!
    //! These tests don't fire `cargo build`; they only run the
    //! wrapper-generation step (sub-millisecond) and assert on the
    //! produced Cargo.toml.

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
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        let wrapper_dir = tmp.path().join("wrapper");
        let cargo_target = tmp.path().join("target");
        let workspace_root = tmp.path().join("workspace");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();
        let manifest = fake_manifest();
        let opts = BuildOptions {
            release: false,
            mode,
            source: FrameworkSource::Workspace { root: workspace_root },
            user_features: Vec::new(),
            universal: false,
        };
        generate_wrapper(&wrapper_dir, &cargo_target, &project_dir, &manifest, &opts)
            .expect("generate wrapper");
        (wrapper_dir, tmp)
    }

    /// An unchanged regeneration must not touch the wrapper's files. Cargo
    /// dirties a path package on a newer source mtime, so an identical
    /// rewrite of `src/main.rs` recompiles and relinks the wrapper binary
    /// on every run.
    #[test]
    fn regression_macos_wrapper_rewritten_every_run() {
        let (wrapper_dir, tmp) = run_generator(BuildMode::Local);
        let files = ["Cargo.toml", "src/main.rs", ".cargo/config.toml"];
        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for f in files {
            std::fs::File::options().write(true).open(wrapper_dir.join(f)).unwrap().set_modified(past).unwrap();
        }
        let opts = BuildOptions {
            release: false,
            mode: BuildMode::Local,
            source: FrameworkSource::Workspace { root: tmp.path().join("workspace") },
            user_features: Vec::new(),
            universal: false,
        };
        generate_wrapper(&wrapper_dir, &tmp.path().join("target"), &tmp.path().join("project"), &fake_manifest(), &opts)
            .expect("regenerate wrapper");
        for f in files {
            let m = std::fs::metadata(wrapper_dir.join(f)).unwrap().modified().unwrap();
            assert_eq!(m, past, "{f} was rewritten with identical content");
        }
    }

    /// The stub framework the macOS wrapper names, in the shared offline
    /// world (`build_ios::test_support`).
    fn lock_world() -> build_ios::test_support::LockWorld {
        build_ios::test_support::LockWorld::new(
            &[
                ("crates/gpu-backend/host/appkit", "host-appkit", &["robot", "runtime-server"]),
                ("crates/dev/runtime-server-shell", "runtime-server-shell-native", &["runtime-server"]),
            ],
            &[],
        )
    }

    fn generate_in(world: &build_ios::test_support::LockWorld, wrapper: &std::path::Path) {
        let opts = BuildOptions {
            release: false,
            mode: BuildMode::Local,
            source: world.source(),
            user_features: Vec::new(),
            universal: false,
        };
        generate_wrapper(wrapper, &build_ios::wrapper_target_dir(wrapper), &world.app, &fake_manifest(), &opts)
            .expect("generate wrapper");
    }

    /// Regression (the iOS wrapper's twin): the
    /// macOS wrapper deleted its `Cargo.lock` on every generation, so each
    /// run re-resolved against the registry — the newest compatible
    /// versions rather than the app's locked ones (`fakedep` 1.1.0 here,
    /// against an app locked to 1.0.0), and a new generation of the whole
    /// tree on every framework release. It must seed from the app's lock.
    #[test]
    fn regression_macos_wrapper_lock_reresolved_every_run() {
        let world = lock_world();
        let wrapper = world.wrapper_dir("macos");
        world.assert_wrapper_follows_app_lock(&wrapper, || generate_in(&world, &wrapper));
    }

    /// The wrapper builds into its OWN target dir: the seeded lock and the
    /// post-build prune (which deletes whatever no wrapper variant
    /// recorded) both require that nothing else builds there.
    #[test]
    fn macos_wrapper_target_dir_is_private() {
        let world = lock_world();
        let wrapper = world.wrapper_dir("macos");
        generate_in(&world, &wrapper);
        world.assert_private_target_dir(&wrapper, &world.source().cargo_target_dir(&world.app));
    }

    /// Regression: an out-of-tree project whose framework source resolved to a
    /// local `Workspace` checkout could not build for macOS — it died with
    /// "expected `Element`, found `Element`" naming two `runtime_scene`
    /// versions. The wrapper is its own `[workspace]`, so the user's own
    /// `[patch]` table is inert inside it: the wrapper linked framework crates
    /// by PATH while the app crate kept resolving its git-pinned deps. The
    /// generator simply never emitted the `[patch."<git-url>"]` block that
    /// `FrameworkSource::patch_block` already knew how to render. Identical
    /// bug and fix to the iOS wrapper (`build_ios`), found because nicho-ca
    /// failed to build for macOS right after the iOS one was fixed.
    #[test]
    fn regression_macos_wrapper_patches_git_deps_onto_workspace_checkout() {
        for mode in [BuildMode::Local, BuildMode::RuntimeServer, BuildMode::Gpu] {
            let (wrapper_dir, _tmp) = run_generator(mode);
            let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml"))
                .expect("read Cargo.toml");
            let parsed: toml::Value = toml::from_str(&cargo).expect("valid TOML");
            let patch = parsed
                .get("patch")
                .and_then(|p| p.get("https://github.com/IdealystIO/idealyst-native"))
                .unwrap_or_else(|| {
                    panic!(
                        "macOS wrapper ({mode:?}) must emit a `[patch.\"<git-url>\"]` \
                         block in Workspace mode, or the user crate's git-pinned \
                         framework deps stay on git while the wrapper uses path \
                         deps — two instances of every runtime crate. Got:\n{cargo}"
                    )
                });
            for krate in ["runtime-core", "runtime-scene", "runtime-shared"] {
                let entry = patch
                    .get(krate)
                    .unwrap_or_else(|| panic!("patch block missing `{krate}`:\n{cargo}"));
                assert!(
                    entry.get("path").is_some(),
                    "`{krate}` must be redirected to a path dep; got {entry:?}",
                );
            }
        }
    }

    /// The local wrapper boots through `idealyst::boot::appkit` (which calls
    /// `host_appkit::run_with`),
    /// takes a plain path dep on the user crate (no core pin), and keeps the dev
    /// preamble (`--emit-catalog` + Robot identity).
    #[test]
    fn local_wrapper_boots_newcore_run_with_plain_user_dep() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap();
        let main_rs = std::fs::read_to_string(wrapper_dir.join("src/main.rs")).unwrap();
        assert!(
            !cargo.contains("old-core"),
            "wrapper must not pin any core feature on the user crate:\n{cargo}",
        );
        assert!(
            !cargo.contains("default-features = false"),
            "user-crate dep must be a plain path dep so the app's own \
             defaults apply:\n{cargo}",
        );
        assert!(
            cargo.contains("host-appkit"),
            "wrapper must depend on host-appkit:\n{cargo}",
        );
        assert!(
            main_rs.contains("::idealyst::boot::appkit::run::<AppExtensions"),
            "main must boot through the facade's AppKit shell:\n{main_rs}",
        );
        assert!(cargo.contains(r#"features = ["appkit"]"#), "{cargo}");
        assert!(
            main_rs.contains("register_scene_extensions"),
            "main must register through the scene seam:\n{main_rs}",
        );
        assert!(dev_feature_pulls_dev_surface(&cargo));
        assert!(main_rs.contains("--emit-catalog"));
    }

    fn dev_feature_pulls_dev_surface(toml_text: &str) -> bool {
        let parsed: toml::Value = toml::from_str(toml_text).expect("valid TOML");
        let features = match parsed.get("features").and_then(|f| f.as_table()) {
            Some(t) => t,
            None => return false,
        };
        let dev = match features.get("dev").and_then(|d| d.as_array()) {
            Some(a) => a,
            None => return false,
        };
        let names: Vec<&str> = dev.iter().filter_map(|v| v.as_str()).collect();
        names.contains(&"runtime-core/dev") && names.contains(&"runtime-shared/robot")
    }

    #[test]
    fn local_wrapper_dev_feature_pulls_dev_surface() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml"))
            .expect("read Cargo.toml");
        assert!(
            dev_feature_pulls_dev_surface(&cargo),
            "local macOS wrapper missing `[features] dev = [\"runtime-core/dev\", \"runtime-shared/robot\"]`. \
             MCP catalog will be empty in `idealyst dev --macos`. Got:\n{cargo}",
        );
    }

    /// `idealyst dev --macos` launched an app that never started its
    /// Robot bridge: the CLI's relay registered, accepted the Inspector,
    /// and answered every verb "no app connected". The generated main must
    /// start it (dial the relay or listen), deferred past the scheduler
    /// install via `on_main_loop_start`, and before `run_with` blocks.
    #[test]
    fn regression_local_wrapper_starts_the_robot_bridge() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        let main_rs = std::fs::read_to_string(wrapper_dir.join("src/main.rs"))
            .expect("read main.rs");
        let hook = main_rs.find("host_appkit::on_main_loop_start").unwrap_or_else(|| {
            panic!("the bridge start must be deferred to on_main_loop_start; got:\n{main_rs}")
        });
        let run = main_rs.find("    boot();").expect("boot call");
        for start in ["start_relay_client", "start_auto_polling"] {
            let at = main_rs.find(start).unwrap_or_else(|| panic!("{start} missing:\n{main_rs}"));
            assert!(hook < at && at < run, "{start} must sit inside the hook, before the app boots:\n{main_rs}");
        }
        assert!(
            !main_rs.contains("project_root: ::std::option::Option::None"),
            "project-scoped discovery filters on project_root; got:\n{main_rs}"
        );
    }

    /// `idealyst dev --macos` connected the Inspector to a healthy app
    /// and showed no components: the wrapper enabled the registry and the
    /// transport but not the host wiring between them
    /// (`backend_macos::newcore::install_robot_env`).
    #[test]
    fn regression_local_wrapper_dev_feature_points_bridge_at_registry() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Local);
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml"))
            .expect("read Cargo.toml");
        let parsed: toml::Value = toml::from_str(&cargo).expect("valid TOML");
        let dev: Vec<&str> = parsed["features"]["dev"]
            .as_array()
            .expect("dev feature")
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(
            dev.contains(&"host-appkit/robot"),
            "local macOS wrapper's `dev` must enable `host-appkit/robot`, or the bridge \
             answers from an empty registry. Got:\n{cargo}",
        );
    }

    #[test]
    fn runtime_server_wrapper_dev_feature_pulls_dev_surface() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::RuntimeServer);
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml"))
            .expect("read Cargo.toml");
        assert!(
            dev_feature_pulls_dev_surface(&cargo),
            "runtime-server macOS wrapper missing `[features] dev = [\"runtime-core/dev\", \"runtime-shared/robot\"]`. \
             MCP catalog will be empty in `idealyst dev --macos --runtime-server`. Got:\n{cargo}",
        );
    }

    /// `asset!("images/logo.png")` reads `<exe dir>/assets/images/logo.png`.
    #[test]
    fn macos_binary_ships_assets_beside_exe() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir_all(project.join("assets/images")).unwrap();
        std::fs::write(project.join("assets/images/logo.png"), b"png").unwrap();
        let binary = tmp.path().join("target/debug/app-macos");
        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, b"bin").unwrap();
        super::ship_assets(&project, &binary).unwrap();
        assert!(tmp.path().join("target/debug/assets/images/logo.png").is_file());
    }

    /// `--macos --gpu` mounts the app in a `host-winit` window with the
    /// macOS native skin through `idealyst::boot::winit` (which calls
    /// `run_with`, so SDK payload handlers register), in its own wrapper dir
    /// beside the AppKit one.
    #[test]
    fn gpu_wrapper_mounts_on_host_winit_with_the_macos_native_skin() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Gpu);
        let main_rs = std::fs::read_to_string(wrapper_dir.join("src/main.rs")).expect("read main.rs");
        assert!(
            main_rs.contains("::idealyst::boot::winit::run::<AppExtensions")
                && main_rs.contains("demo::register_scene_extensions(registry)"),
            "the GPU wrapper boots through the facade's `gpu` shell (host_winit::run_with \
             with the macOS native skin); got:\n{main_rs}",
        );
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).expect("read Cargo.toml");
        assert!(cargo.contains(r#"features = ["gpu"]"#), "{cargo}");
        assert_eq!(binary_name("demo", BuildMode::Gpu), "demo-macos-gpu");
    }

    /// A `dev --gpu` app must be reachable by the Robot: all three `dev`
    /// pieces (registry, transport, and `host-winit/robot`, which points
    /// the bridge at the registry and registers `screenshot`), and a bridge
    /// started once the loop turns, carrying the project root.
    #[test]
    fn gpu_wrapper_dev_builds_start_a_robot_bridge_that_sees_the_app() {
        let (wrapper_dir, _tmp) = run_generator(BuildMode::Gpu);
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).expect("read Cargo.toml");
        for feature in ["runtime-core/dev", "runtime-shared/robot", "host-winit/robot"] {
            assert!(cargo.contains(feature), "`dev` must enable {feature}; got:\n{cargo}");
        }
        let main_rs = std::fs::read_to_string(wrapper_dir.join("src/main.rs")).expect("read main.rs");
        for needle in ["host_winit::on_main_loop_start", "start_auto_polling", "start_relay_client", "project_root: Some("] {
            assert!(main_rs.contains(needle), "the GPU wrapper must contain `{needle}`; got:\n{main_rs}");
        }
    }

}
