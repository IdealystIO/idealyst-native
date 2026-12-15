//! Linux GTK4-host build orchestration for `idealyst build --linux`.
//!
//! Same shape as `build-terminal` / `build-macos`: generate a tiny
//! binary wrapper that depends on the user crate and boots its `app()`
//! in-process through `idealyst::boot::gtk::run` (the same boot an app's
//! own `idealyst::entry!` reaches under the `gtk` feature), plus the
//! dev-only wiring. Cargo-build the wrapper and return the produced
//! binary's path.
//!
//! Wrapper layout: `<wrapper_root>/<project>/linux/`.
//!
//! Only [`BuildMode::Local`] exists today — the GTK host has no
//! runtime-server (dev-host streaming) variant yet. A `RuntimeServer`
//! mode can be added here (mirroring `build-terminal`) once
//! `host_gtk::run_runtime_server` lands.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use build_ios::{parse_manifest, FrameworkSource, Manifest};

/// Which wrapper to generate. Only `Local` is implemented today
/// (mounts the user crate's `app()` in-process); the enum exists so
/// the CLI plumbing matches the other native targets and a
/// runtime-server variant can slot in later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildMode {
    Local,
}

#[derive(Clone, Debug)]
pub struct BuildOptions {
    /// Compile with `--release`. Default: debug.
    pub release: bool,
    /// Selects the wrapper template. Only [`BuildMode::Local`] today.
    pub mode: BuildMode,
    /// Cargo features to enable on the build. `idealyst dev` passes the
    /// wrapper-local `dev` feature so the Robot bridge auto-starts.
    pub user_features: Vec<String>,
    /// Framework-source resolution for the wrapper crate's deps.
    pub source: FrameworkSource,
}

#[derive(Debug)]
pub struct BuildArtifact {
    pub binary: PathBuf,
    pub wrapper_dir: PathBuf,
}

/// Build the Linux wrapper for `project_dir` with `opts`.
pub fn build(project_dir: &Path, opts: BuildOptions) -> Result<BuildArtifact> {
    let project_dir = fs::canonicalize(project_dir)
        .with_context(|| format!("resolve project dir {}", project_dir.display()))?;
    let manifest = parse_manifest(&project_dir)?;

    let wrapper_root = opts.source.wrapper_root(&project_dir);
    let wrapper_dir = wrapper_root.join(&manifest.name).join("linux");
    build_ios::retention::prepare(&wrapper_dir)?;
    // The wrapper builds into its OWN target directory, not the project's.
    //
    // Sharing the project's `target/` to avoid recompiling common
    // dependencies is unsound here: the wrapper is a SEPARATE workspace
    // (its own `[workspace]`, its own lockfile) that depends on the app crate
    // by path, so it resolves the app and every framework crate under its own
    // feature set and its own dependency resolution — then writes those
    // artifacts next to the project workspace's. The next plain
    // `cargo test`/`cargo build` in the project then links a MIXTURE, and
    // rustc reports "multiple different versions of crate `runtime_scene`"
    // against a graph that contains exactly one, pointing at the same source
    // file as both the expected and the found type.
    //
    // It is a nasty failure because it is delayed and misattributed: the
    // wrapper build succeeds, and the breakage lands on the NEXT unrelated
    // build of the project, which looks like the app is broken. Running a
    // parity sweep poisoned every later sweep this way, each needing a manual
    // `cargo clean -p runtime-scene -p idealyst` to recover.
    //
    // A private target dir costs a one-time recompile of the shared deps and
    // makes the two workspaces incapable of corrupting each other.
    let cargo_target_dir = wrapper_target_dir(&wrapper_dir);

    generate_wrapper(&wrapper_dir, &cargo_target_dir, &project_dir, &manifest, &opts)?;
    cargo_build(&wrapper_dir, &cargo_target_dir, opts.release, &opts.user_features)?;

    let profile = if opts.release { "release" } else { "debug" };
    let bin_name = binary_name(&manifest.name);
    let binary = cargo_target_dir.join(profile).join(&bin_name);
    if !binary.is_file() {
        anyhow::bail!(
            "cargo build reported success but linux binary not at {}",
            binary.display(),
        );
    }
    ship_assets(&project_dir, &binary)?;
    Ok(BuildArtifact {
        binary,
        wrapper_dir,
    })
}

/// Ship the app crate's `assets/` to `<exe dir>/assets/`, where the
/// GTK host reads `asset!` files at runtime. Incremental and symlink-safe;
/// see [`build_ios::app_assets`].
fn ship_assets(project_dir: &Path, binary: &Path) -> Result<()> {
    build_ios::app_assets::stage_app_assets_beside(project_dir, binary).map(|_| ())
}

/// Produced-binary name. Suffixed with `-linux` so it coexists with
/// the user crate's lib/bin and the other targets' wrappers.
fn binary_name(project_name: &str) -> String {
    format!("{project_name}-linux")
}

fn generate_wrapper(
    wrapper_dir: &Path,
    cargo_target_dir: &Path,
    project_dir: &Path,
    manifest: &Manifest,
    _opts: &BuildOptions,
) -> Result<()> {
    fs::create_dir_all(wrapper_dir.join("src"))
        .with_context(|| format!("create {}", wrapper_dir.display()))?;

    let bin_name = binary_name(&manifest.name);
    let host_dep = _opts.source.dep("crates/host/gtk", &[]);
    // `runtime-core` as a direct dep so `idealyst dev` can activate the
    // wrapper-local `dev` feature (→ `runtime-core/dev`) and reach
    // `__mcp::catalog_json()` for `idealyst mcp`.
    let fcore_dep = _opts.source.dep("crates/runtime/core", &[]);
    // `runtime-shared` as a DIRECT dep too: it carries the Robot bridge
    // TRANSPORT (`robot::bridge`), which the identity stamp below calls.
    // `runtime-core` only re-exports the author surface, so reaching the
    // bridge through it does not resolve. Mirrors the macOS wrapper.
    let fshared_dep = _opts.source.dep("crates/runtime/shared", &[]);
    // The facade's GTK shell is what boots the app (`build_ios::facade_boot`);
    // `host-gtk` stays a direct dep for the dev wiring below.
    let facade_dep = _opts.source.dep("crates/idealyst", &[build_ios::facade_boot::Shell::Gtk.feature()]);
    let user_dep = format!("{{ path = \"{}\" }}", project_dir.display());
    let bundle_id = manifest
        .app
        .bundle_id
        .clone()
        .unwrap_or_else(|| format!("com.example.{}", manifest.name));

    let deps_block = format!(
        "host-gtk = {host_dep}\n\
         idealyst = {facade_dep}\n\
         runtime-core = {fcore_dep}\n\
         runtime-shared = {fshared_dep}\n\
         {user_name} = {user_dep}\n",
        user_name = manifest.name,
    );
    // `dev` turns on THREE things, and all three are load-bearing:
    //   runtime-core/dev      the robot element REGISTRY + catalog emission
    //   runtime-shared/robot  the bridge TRANSPORT (`robot::bridge` resolves)
    //   host-gtk/robot        the boot-time `install_robot_env`, which points
    //                         the bridge at the registry this core fills
    // Without the third the bridge binds, answers, and reports an EMPTY app.
    let features_block = "[features]\ndev = [\"runtime-core/dev\",          \"runtime-shared/robot\", \"host-gtk/robot\"]\n"
        .to_string();
    let main_rs = local_main_rs(
        &manifest.lib_name,
        &manifest.name,
        &bundle_id,
        &project_dir.display().to_string(),
    );

    // Workspace mode: redirect the app crate's registry / git framework deps
    // onto the checkout the wrapper's path deps use — without it the graph
    // holds two of every runtime crate ("expected `Element`, found
    // `Element`"). Empty in git mode.
    let patch_block = _opts.source.patch_block();
    let cargo_toml = format!(
        r#"# GENERATED by `idealyst build --linux` (local-mount). Do not edit — rewritten every build.
#
# GTK4 wrapper. Depends on the user crate and boots `app()` through
# `idealyst::boot::gtk` into a `gtk::ApplicationWindow`. Produces a desktop binary
# at `<target>/<profile>/{bin_name}`.

[workspace]

[package]
name = "{bin_name}"
version = "0.0.1"
edition = "2021"

[dependencies]
{deps_block}
{features_block}{patch_block}"#,
    );

    write_target_config(wrapper_dir, cargo_target_dir)?;
    // Written only on a content change: cargo dirties a path package on a
    // newer source mtime, so an identical rewrite relinked the binary on
    // every run.
    // The app workspace's debug-info and incremental settings: a wrapper is
    // its own workspace, so cargo reads no `[profile]` but this manifest's.
    let cargo_toml = build_ios::with_app_profiles(&cargo_toml, wrapper_dir, project_dir);
    build_ios::write_if_changed(&wrapper_dir.join("Cargo.toml"), &cargo_toml)?;
    build_ios::write_if_changed(&wrapper_dir.join("src/main.rs"), &main_rs)?;
    // Build exactly the versions the app locked (re-seeded whenever the
    // app's lock changes) instead of re-resolving against the registry on
    // every run. Safe because the target dir is private. See
    // `build_ios::seed_wrapper_lockfile`.
    build_ios::seed_wrapper_lockfile(wrapper_dir, project_dir)?;
    Ok(())
}

fn local_main_rs(
    user_lib: &str,
    app_name: &str,
    bundle_id: &str,
    project_root: &str,
) -> String {
    let boot = build_ios::facade_boot::boot_items(
        user_lib,
        build_ios::facade_boot::Shell::Gtk,
        &build_ios::facade_boot::BootConfig { name: app_name, bundle_id, cell_size: None },
    );
    format!(
        r#"//! GENERATED by `idealyst build --linux` (local-mount). Wrapper
//! binary for the GTK4-backed native Linux runtime.

fn main() {{
    // `--emit-catalog`: dump the MCP catalog JSON and exit without
    // opening a window. `idealyst mcp` (via `--from-bin`) spawns this
    // to extract the project's catalog. Only in `dev` builds (the
    // `mcp` surface on `runtime-core` is pulled by `dev`).
    #[cfg(feature = "dev")]
    {{
        if std::env::args().any(|a| a == "--emit-catalog") {{
            let json = ::runtime_core::__mcp::catalog_json();
            println!("{{}}", ::runtime_core::__serde_json::to_string_pretty(&json).unwrap());
            return;
        }}
    }}

    // Register the project's identity for the Robot bridge's per-
    // process registration file, then START the bridge. No-op when `dev`
    // is off.
    //
    // Stamping the identity is not enough on its own — that only decides
    // what the registration file WILL say. Every other platform gets its
    // listener from the dev-server sidecar, which calls
    // `start_auto_polling`; Linux has no runtime-server variant (dev
    // --linux is local-mount only), so without this the app came up with
    // the robot registry compiled in, no listener bound, and no
    // registration file — so `list_apps` never saw it, the MCP robot tools
    // could not reach it, and `idealyst test --parity web,linux` sat
    // waiting for a registration that was never coming.
    //
    // Deferred to `on_main_loop_start` because the bridge's poll is
    // scheduler-driven (`schedule_periodic_poll` bails when no scheduler
    // is installed) and `run_with` installs the GTK scheduler on the way
    // into the loop. Calling it here directly would bind the socket and
    // then never poll it.
    #[cfg(feature = "dev")]
    {{
        ::runtime_shared::robot::bridge::set_app_identity(
            ::runtime_shared::robot::bridge::AppIdentity {{
                name: "{app_name}".to_string(),
                bundle_id: Some("{bundle_id}".to_string()),
                // The absolute project root, baked in at generation time.
                // Leaving this `None` wrote a registration with a null root,
                // and every PROJECT-SCOPED discovery filters on it — so
                // `idealyst test --parity` could not attribute the launch it
                // had just made and waited out its timeout, and `idealyst mcp`
                // in a project directory could not find the app either.
                project_root: Some("{project_root}".to_string()),
            }},
        );
        host_gtk::on_main_loop_start(|| {{
            // A relay URL means "dial out to a host-side relay" (container
            // / CI, where nothing can reach into this process); otherwise
            // bind a local listener. Mirrors the sidecar's own choice.
            match ::runtime_shared::robot::bridge::relay_url_from_env() {{
                Some(url) => ::runtime_shared::robot::bridge::start_relay_client(url),
                None => ::runtime_shared::robot::bridge::start_auto_polling(
                    ::runtime_shared::robot::bridge::DEFAULT_PORT,
                ),
            }}
        }});
    }}

    // `idealyst::boot::gtk::run`: the same boot as the app's own
    // `entry!`. It mounts through `host_gtk::run_with`, so the app's
    // `register_scene_extensions` seam runs after `register_builtins`
    // (how SDK payload handlers get into the scene registry), and exits
    // with GTK's code.
    boot();
}}

{boot}"#,
    )
}

/// Where the wrapper's own build artifacts go.
///
/// Private to the wrapper by construction — see the rationale in [`build`].
/// Kept as a function so the invariant ("never the project's target dir") is
/// testable without running a real cargo build.
fn wrapper_target_dir(wrapper_dir: &Path) -> PathBuf {
    build_ios::wrapper_target_dir(wrapper_dir)
}

/// The wrapper's `.cargo/config.toml`: its PRIVATE target dir + the
/// framework registry (`build_ios::private_target_config`). The wrapper is
/// a separate workspace with its own lockfile and feature resolution;
/// sharing the project's `target/` let the two write incompatible copies
/// of the same crates into one directory, and the project's next build
/// linked a mixture ("multiple different versions of crate
/// `runtime_scene`"). Do not point it back at the project's target dir.
fn write_target_config(dir: &Path, target_dir: &Path) -> Result<()> {
    let config = build_ios::private_target_config("idealyst build --linux", target_dir);
    fs::create_dir_all(dir.join(".cargo"))?;
    build_ios::write_if_changed(&dir.join(".cargo/config.toml"), &config)?;
    Ok(())
}

/// Build the wrapper into `target_dir`, then prune that dir to the units
/// its recorded variants use (`build_ios::build_wrapper`).
fn cargo_build(wrapper_dir: &Path, target_dir: &Path, release: bool, user_features: &[String]) -> Result<()> {
    let mut cmd = Command::new("cargo");
    cmd.args(["build"]);
    if release {
        cmd.arg("--release");
    }
    if !user_features.is_empty() {
        cmd.arg("--features").arg(user_features.join(","));
    }
    eprintln!(
        "[build-linux] cargo build{}{} (in {})",
        if release { " --release" } else { "" },
        if user_features.is_empty() {
            String::new()
        } else {
            format!(" --features {}", user_features.join(","))
        },
        wrapper_dir.display(),
    );
    let spec = build_ios::target_gc::BuildSpec::wrapper(target_dir, None, release, user_features);
    build_ios::build_wrapper("build-linux", wrapper_dir, &mut cmd, &spec)?;
    Ok(())
}

#[cfg(test)]
mod regression_tests {
    //! Wrapper-shape regression tests for `build-linux`. Generates the
    //! wrapper for a synthetic manifest and asserts on the produced
    //! files — no cargo build fires.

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

    fn run_generator() -> (std::path::PathBuf, tempfile::TempDir) {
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
            mode: BuildMode::Local,
            user_features: Vec::new(),
            source: FrameworkSource::Workspace {
                root: workspace_root,
            },
        };
        generate_wrapper(&wrapper_dir, &cargo_target, &project_dir, &manifest, &opts)
            .expect("generate wrapper");
        (wrapper_dir, tmp)
    }

    /// The generated `main.rs` must boot through `idealyst::boot::gtk` (which
    /// calls `host_gtk::run_with`) with the user crate's
    /// `register_scene_extensions`, so SDK payload handlers reach the scene
    /// registry and the CLI opens the same window `cargo run` does.
    ///
    /// Regression: emitting `register_extensions(&mut LinuxBackend)`
    /// instead fails to compile the generated wrapper — apps only expose
    /// the registry-generic seam.
    #[test]
    fn wrapper_calls_run_with_and_register_scene_extensions() {
        let (wrapper_dir, _tmp) = run_generator();
        let main_rs =
            std::fs::read_to_string(wrapper_dir.join("src/main.rs")).expect("read main.rs");
        assert!(
            main_rs.contains("::idealyst::boot::gtk::run::<AppExtensions")
                && main_rs.contains("demo::register_scene_extensions(registry)"),
            "wrapper must boot through the facade's GTK shell with the app's \
             register_scene_extensions; got:\n{main_rs}",
        );
        let cargo =
            std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).expect("read Cargo.toml");
        assert!(cargo.contains("idealyst = { path = ") && cargo.contains(r#"features = ["gtk"]"#), "{cargo}");
    }

    /// An out-of-tree app built against a local framework checkout got two
    /// copies of every runtime crate ("expected `Element`, found
    /// `Element`"): the Linux wrapper never emitted the patch block that
    /// redirects the app's own framework deps onto the checkout.
    #[test]
    fn regression_linux_wrapper_patches_framework_deps_onto_workspace_checkout() {
        let (wrapper_dir, _tmp) = run_generator();
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).expect("read Cargo.toml");
        let parsed: toml::Value = toml::from_str(&cargo).expect("valid TOML");
        assert!(
            parsed.get("patch").and_then(|p| p.get("idealyst")).is_some(),
            "Workspace mode must emit a [patch.idealyst] block; got:\n{cargo}",
        );
    }

    /// The wrapper's `dev` feature must forward to `runtime-core/dev`,
    /// or `idealyst mcp` against a `dev --linux` session returns an
    /// empty catalog (same bug class the macOS/terminal wrappers guard).
    #[test]
    fn dev_feature_pulls_runtime_core_dev() {
        let (wrapper_dir, _tmp) = run_generator();
        let cargo =
            std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).expect("read Cargo.toml");
        assert!(
            cargo.contains("runtime-core/dev") && cargo.contains("runtime-shared/robot"),
            "linux wrapper's `dev` must enable BOTH the robot registry \
             (runtime-core/dev) and the bridge transport (runtime-shared/robot) — \
             the identity stamp in main.rs calls `runtime_shared::robot::bridge`; \
             got:\n{cargo}",
        );
        // The third piece: without it the bridge binds and then answers every
        // verb from the OLD, empty registry — `find_element` → null and
        // `get_snapshot` → [] on a healthy app, which blinds a driver silently
        // instead of failing.
        assert!(
            cargo.contains("host-gtk/robot"),
            "linux wrapper's `dev` must also enable `host-gtk/robot`, which \
             compiles the boot-time `install_robot_env` that points the bridge \
             at the registry this core actually fills; got:\n{cargo}",
        );
    }

    /// The wrapper's stale `Cargo.lock` must not survive regeneration — it is
    /// replaced by the app's (`build_ios::seed_wrapper_lockfile`).
    ///
    /// It goes stale whenever the user crate's dependencies change — which never
    /// touches the wrapper's own manifest — and cargo then resolves the framework
    /// path crates twice, failing with "expected `Element`, found `Element` /
    /// multiple different versions of crate `runtime_scene`": a message that
    /// names neither the lockfile nor the real cause.
    #[test]
    fn a_stale_wrapper_lockfile_is_replaced_on_regeneration() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        let wrapper_dir = tmp.path().join("wrapper");
        let workspace_root = tmp.path().join("workspace");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::write(project_dir.join("Cargo.lock"), "the app's lock").unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();
        std::fs::create_dir_all(&wrapper_dir).unwrap();
        std::fs::write(wrapper_dir.join("Cargo.lock"), "stale").unwrap();

        let opts = BuildOptions {
            release: false,
            mode: BuildMode::Local,
            user_features: Vec::new(),
            source: FrameworkSource::Workspace { root: workspace_root },
        };
        generate_wrapper(
            &wrapper_dir,
            &tmp.path().join("target"),
            &project_dir,
            &fake_manifest(),
            &opts,
        )
        .expect("generate wrapper");

        // Replaced by the app's lock (`build_ios::seed_wrapper_lockfile`),
        // not deleted: deleting re-resolved against the registry every run.
        assert_eq!(
            std::fs::read_to_string(wrapper_dir.join("Cargo.lock")).unwrap(),
            "the app's lock",
            "a stale wrapper lock must not survive regeneration",
        );
    }

    /// The wrapper must START the bridge, not merely stamp the identity.
    ///
    /// Every other platform's listener comes from the dev-server sidecar
    /// (`start_auto_polling`); Linux has no runtime-server variant, so a wrapper
    /// that only calls `set_app_identity` produces an app with the robot
    /// registry compiled in, nothing listening, and no `~/.idealyst/apps/`
    /// registration — invisible to `list_apps`, unreachable by the MCP robot
    /// tools, and a hang for `idealyst test --parity web,linux`, which waits for
    /// that registration.
    #[test]
    fn dev_builds_start_the_robot_bridge() {
        let (wrapper_dir, _tmp) = run_generator();
        let main_rs =
            std::fs::read_to_string(wrapper_dir.join("src/main.rs")).expect("read main.rs");
        assert!(
            main_rs.contains("start_auto_polling"),
            "the wrapper must bind a bridge listener, not just stamp an \
             identity; got:\n{main_rs}",
        );
        assert!(
            main_rs.contains("start_relay_client"),
            "a relay URL must be honored too, for hosts that cannot be reached \
             into (container / CI); got:\n{main_rs}",
        );
        assert!(
            main_rs.contains("project_root: Some("),
            "the registration must carry the project root — every project-scoped \
             discovery filters on it, so a null root makes the app invisible to \
             `idealyst test --parity` and to a project-anchored MCP server; \
             got:\n{main_rs}",
        );
        assert!(
            main_rs.contains("on_main_loop_start"),
            "the bridge start must be deferred until the GTK scheduler exists — \
             `schedule_periodic_poll` bails without one, so an immediate call \
             binds a socket that is never polled; got:\n{main_rs}",
        );
    }

    /// The stub framework the Linux wrapper names, in the shared offline
    /// world (`build_ios::test_support`).
    fn lock_world() -> build_ios::test_support::LockWorld {
        build_ios::test_support::LockWorld::new(&[("crates/host/gtk", "host-gtk", &["robot"])], &[])
    }

    fn generate_in(world: &build_ios::test_support::LockWorld, wrapper: &std::path::Path) {
        let opts = BuildOptions { release: false, mode: BuildMode::Local, user_features: Vec::new(), source: world.source() };
        generate_wrapper(wrapper, &wrapper_target_dir(wrapper), &world.app, &fake_manifest(), &opts)
            .expect("generate wrapper");
    }

    /// Regression (the iOS wrapper's twin): the Linux wrapper deleted its
    /// `Cargo.lock` on every generation, so each run resolved the
    /// registry's newest versions instead of the app's locked ones.
    #[test]
    fn regression_linux_wrapper_lock_reresolved_every_run() {
        let world = lock_world();
        let wrapper = world.wrapper_dir("linux");
        world.assert_wrapper_follows_app_lock(&wrapper, || generate_in(&world, &wrapper));
    }

    /// The wrapper must never build into the project's `target/`.
    ///
    /// Regression: it did, to reuse compiled dependencies. But the wrapper is
    /// a separate workspace with its own lockfile and feature resolution, so
    /// the two wrote incompatible copies of the same crates into one
    /// directory. The wrapper build still succeeded; the NEXT plain
    /// `cargo build`/`cargo test` in the project failed with "multiple
    /// different versions of crate `runtime_scene`" naming one source file as
    /// both the expected and the found type. Delayed and misattributed —
    /// it read as the app being broken, and each recovery needed a manual
    /// `cargo clean`. A parity sweep poisoned every sweep after it.
    #[test]
    fn regression_wrapper_does_not_build_into_the_projects_target_dir() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        let workspace_root = tmp.path().join("workspace");
        let wrapper_dir = tmp.path().join("wrapper");
        let source = FrameworkSource::Workspace {
            root: workspace_root,
        };

        let chosen = wrapper_target_dir(&wrapper_dir);
        assert!(
            chosen.starts_with(&wrapper_dir),
            "the wrapper's target dir must live under the wrapper ({}), got {}",
            wrapper_dir.display(),
            chosen.display(),
        );
        assert_ne!(
            chosen,
            source.cargo_target_dir(&project_dir),
            "the wrapper must not share the project's target dir — two workspaces \
             writing one target dir is what produced the duplicate-crate failure"
        );

        // And the generated cargo config must actually point there, since that
        // file is what cargo obeys.
        std::fs::create_dir_all(&wrapper_dir).unwrap();
        write_target_config(&wrapper_dir, &chosen).expect("write config");
        let cfg = std::fs::read_to_string(wrapper_dir.join(".cargo/config.toml")).unwrap();
        assert!(
            cfg.contains(&format!("target-dir = \"{}\"", chosen.display())),
            "generated cargo config does not point at the private target dir:\n{cfg}",
        );
    }


    /// `asset!("images/logo.png")` reads `<exe dir>/assets/images/logo.png`.
    #[test]
    fn linux_binary_ships_assets_beside_exe() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        std::fs::create_dir_all(project.join("assets/images")).unwrap();
        std::fs::write(project.join("assets/images/logo.png"), b"png").unwrap();
        let binary = tmp.path().join("target/debug/app-linux");
        std::fs::create_dir_all(binary.parent().unwrap()).unwrap();
        std::fs::write(&binary, b"bin").unwrap();
        super::ship_assets(&project, &binary).unwrap();
        assert!(tmp.path().join("target/debug/assets/images/logo.png").is_file());
    }
}
