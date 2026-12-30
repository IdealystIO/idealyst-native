//! `idealyst mcp` — launch the framework MCP catalog server.
//!
//! Run as a long-lived stdio process — wire it into Claude Desktop /
//! claude.ai/code / any MCP client as their `command`. The server
//! exposes:
//!
//! - The **static catalog** of `#[component]` / `#[idealyst_tool]`
//!   functions, plus framework primitives / utilities / guides.
//!   Sourced live from running apps over their Robot bridge's
//!   `get_catalog` command (discovered via `~/.idealyst/apps/`
//!   registration files), or — when no app is running — from an
//!   ephemeral catalog wrapper crate the CLI generates for the project
//!   (see `catalog_wrapper`).
//! - The **Robot tools**: `find_element`, `click`, `type_text`,
//!   `get_snapshot`, and so on. These proxy to the running app's
//!   Robot bridge over TCP, discovered via the same
//!   `~/.idealyst/apps/<name>-<pid>.json` files.
//!
//! Either side degrades gracefully — when no app is running the
//! catalog falls back to the in-process catalog (or `--project-root`
//! extracted catalog), and Robot tools return "no app running."
//!
//! With no `--project-root` / `--from-bin`, the catalog is extracted
//! from the **current directory** — Claude Code launches the server
//! with the project root as cwd via the scaffolded `.mcp.json`, so the
//! bare `idealyst mcp` invocation populates the catalog from the
//! project around it.
//!
//! ```text
//! idealyst mcp                      # catalog (from cwd) + Robot
//! idealyst mcp --no-robot           # catalog-only (e.g. CI doc-gen)
//! idealyst mcp --project-root DIR   # build + extract DIR's catalog via a generated wrapper
//! idealyst mcp --check              # lint pass, exit non-zero on findings
//! ```

use anyhow::{Context, Result};
use clap::{Args as ClapArgs, Subcommand};

#[derive(ClapArgs, Debug)]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Skip the Robot tools, leaving only the catalog. Pass this when
    /// you specifically want a catalog-only server (CI doc-gen, etc.).
    /// Fully disables robot control: no `~/.idealyst/apps/` discovery,
    /// no bridge contact at all, and the Robot tools error out.
    #[arg(long)]
    pub no_robot: bool,

    /// Connect the Robot tools to an explicit bridge port instead of
    /// discovering the running app via `~/.idealyst/apps/` (and the
    /// project's `.idealyst/robot.json`). Use when
    /// the port is known up front (e.g. `idealyst dev` established it).
    /// Ignored when `--no-robot` is set.
    #[arg(long, value_name = "PORT")]
    pub robot_port: Option<u16>,

    /// Host for `--robot-port`. Defaults to 127.0.0.1 (the bridge and
    /// MCP server run on the same machine).
    #[arg(long, value_name = "HOST", default_value = "127.0.0.1")]
    pub robot_host: String,

    /// Lint the project's catalog and exit non-zero on findings instead
    /// of starting the server. Useful as a CI gate.
    ///
    /// Builds the catalog the same way the server does — honoring
    /// `--project-root`, and discovering every idealyst member of a
    /// workspace root — so it lints what the server would actually
    /// serve. It fails if the catalog cannot be built, and if it builds
    /// empty: a gate that examined nothing must not report success.
    #[arg(long)]
    pub check: bool,

    /// With `--check`: treat an unscoped first-party component as an
    /// error (not a warning), failing the build. Structural scope issues
    /// (cycles, dangling parents) are always errors regardless.
    #[arg(long)]
    pub strict_scopes: bool,

    /// Path to a project directory whose catalog should populate the
    /// server at startup. The CLI generates an ephemeral catalog wrapper
    /// crate (under `target/idealyst/<name>/catalog/`) and runs it — the
    /// wrapper turns on the framework's `catalog` feature and each
    /// component-library dependency's own `catalog` feature, then
    /// force-links those deps, so the catalog is complete (every
    /// `#[component]` plus dependency-provided entries like icon sets). Use
    /// this when running the MCP server against a project that isn't
    /// currently running — when an app IS running, the catalog flows
    /// automatically over its Robot bridge.
    ///
    /// **Pass once per project** to cover several at once: they are linked
    /// into ONE wrapper, so a single catalog spans every app and each
    /// component still reports the crate it came from.
    ///
    /// **May also be a cargo workspace root**, in which case every member
    /// crate with a `[package.metadata.idealyst]` section is discovered
    /// and wrapped together — so a monorepo needs no flag at all.
    ///
    /// **Defaults to the current directory** when neither this flag nor
    /// `--from-bin` is given, so the bare `idealyst mcp` the scaffolded
    /// `.mcp.json` runs populates the catalog from the cwd — whether that
    /// is a project or the workspace above it.
    #[arg(long, value_name = "DIR")]
    pub project_root: Vec<std::path::PathBuf>,

    /// Path to an explicit catalog binary. Bypasses the
    /// `--project-root` lookup. Same emit contract: invoked with
    /// `--emit-catalog`, stdout parsed as the catalog JSON.
    #[arg(long)]
    pub from_bin: Option<std::path::PathBuf>,

    /// Watch source directories and refresh the catalog on change.
    /// Overrides the default watch set (the `src/` + `Cargo.toml` of every
    /// workspace crate the catalog reads). A refresh reads the workspace's
    /// catalog from source and compiles only the dependencies, and those
    /// only when they change, so adding a component or a dependency
    /// refreshes the catalog without restarting the server — or building
    /// the app. Pass once per dir.
    #[arg(long = "watch", value_name = "DIR")]
    pub watch_dirs: Vec<std::path::PathBuf>,

    /// Disable the default catalog file-watch. By default `idealyst mcp`
    /// watches the workspace crates' `src/` + `Cargo.toml` and refreshes
    /// the catalog on change (`catalog-json --scan`), so new components /
    /// dependencies appear in a running session. `--no-watch` turns that
    /// off: the catalog is loaded once at startup and a pre-built
    /// `target/{debug,release}/catalog` binary is preferred (lock-free,
    /// no `cargo run` contending with `idealyst dev`'s build lock).
    #[arg(long)]
    pub no_watch: bool,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Write a `.mcp.json` file at the current directory pointing at
    /// `idealyst mcp`. Claude Code auto-loads `.mcp.json` from the
    /// project root, so this is what hooks an existing project into
    /// the framework's MCP server. Idempotent — overwrites any
    /// existing `.mcp.json` with the canonical default contents.
    Install(InstallArgs),
    /// Forward to design-mcp on PATH. Pass --project DIR or run in the app crate.
    #[command(disable_help_flag = true)]
    Design {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<std::ffi::OsString>,
    },
}

#[derive(ClapArgs, Debug)]
pub struct InstallArgs {
    /// Project directory. Defaults to the current directory.
    #[arg(default_value = ".")]
    pub dir: std::path::PathBuf,

    /// Server name in `.mcp.json`. Defaults to `idealyst`. Change
    /// only if you already have another server registered under
    /// that name in the same project.
    #[arg(long, default_value = "idealyst")]
    pub name: String,

    /// Path to the `idealyst` binary the MCP client should spawn.
    /// Defaults to bare `idealyst` (resolved from `$PATH` at launch
    /// time — works after `cargo install idealyst-cli`).
    #[arg(long, default_value = "idealyst")]
    pub command: String,

    /// Overwrite an existing `.mcp.json` without prompting.
    /// Without `--force`, the command refuses if the file already
    /// exists.
    #[arg(long)]
    pub force: bool,

    /// Also register `design-mcp` as
    /// `idealyst-design`. For projects built on idea-ui.
    #[arg(long)]
    pub design: bool,
}

pub fn run(args: Args) -> Result<()> {
    if let Some(cmd) = args.command {
        return match cmd {
            Command::Install(install_args) => run_install(install_args),
            Command::Design { args } => run_design(args),
        };
    }
    if args.check {
        return run_check(
            args.strict_scopes,
            args.project_root.clone(),
            std::env::current_dir().ok(),
        );
    }

    let mut opts = mcp_server::ServerOptions::new();
    // Robot routing reads `~/.idealyst/apps/<name>-<pid>.json` files
    // the running app's bridge writes on bind. No explicit `--bridge`
    // flag; the CatalogService's discovery thread maintains a live
    // table from that directory and the resolver picks the unique
    // live app, or by `app` arg when multiple are running. Off when
    // `--no-robot` is set.
    if !args.no_robot {
        opts = match args.robot_port {
            Some(port) => opts.with_robot_address(format!("{}:{}", args.robot_host, port)),
            None => opts.with_robot_discovery(),
        };
    }

    // The project root the catalog source and the default watch set are
    // both derived from. With NO flags this is the cwd, because Claude
    // Code launches `idealyst mcp` with the project root as cwd via the
    // scaffolded `.mcp.json` (`{"args": ["mcp"]}`).
    let cwd = std::env::current_dir().ok();

    // Whether we'll watch + auto-refresh. Default ON (so adding a
    // component or dependency refreshes the catalog without restarting
    // the server); `--no-watch` opts out. An explicit `--watch DIR`
    // overrides the default watch set but still implies watching.
    let explicit_watch = !args.watch_dirs.is_empty();
    let want_watch = !args.no_watch;

    // Catalog source resolution (see `resolve_catalog_source`). The
    // factory the server preloads — and re-runs on each watch event —
    // must print the project's catalog JSON to stdout. Unless `--from-bin`
    // points at a prebuilt emitter, this is the managed wrapper, which
    // rebuilds via `cargo run` so new components and dependencies surface.
    //
    // `managed` records whether the chosen source rebuilds, so we only
    // default-enable the watcher when refreshing it would do something.
    let mut managed = false;
    // The projects the wrapper actually covers, after workspace roots
    // are expanded. The default watch set comes from THESE, not from the
    // raw flag: watching a workspace root directly would observe the
    // wrapper's own build output under `target/` and self-trigger.
    let mut managed_projects: Vec<std::path::PathBuf> = Vec::new();
    match resolve_catalog_source(
        args.from_bin.clone(),
        args.project_root.clone(),
        cwd.clone(),
    ) {
        CatalogSource::Prebuilt(bin) => {
            let bin = std::sync::Arc::new(bin);
            opts = opts.with_subprocess_catalog(move || {
                let mut c = std::process::Command::new(bin.as_path());
                c.arg("--emit-catalog");
                c
            });
        }
        CatalogSource::Managed(roots) => {
            // Expand each root: a project directory yields itself, a
            // workspace root yields every member carrying
            // `[package.metadata.idealyst]`. This is what makes a bare
            // `idealyst mcp` work at a monorepo root instead of serving an
            // empty catalog.
            let mut projects: Vec<std::path::PathBuf> = Vec::new();
            let mut expand_errors: Vec<String> = Vec::new();
            for root in &roots {
                match super::catalog_wrapper::resolve_project_roots(root) {
                    Ok(found) => {
                        for p in found {
                            if !projects.contains(&p) {
                                projects.push(p);
                            }
                        }
                    }
                    Err(e) => expand_errors.push(format!("{}: {:#}", root.display(), e)),
                }
            }

            if projects.is_empty() {
                // Nothing wrappable. Leave the catalog to live apps / the
                // in-process fallback rather than failing startup — but
                // record why on the SERVICE, not just stderr. An MCP
                // client never sees our stderr, so a stderr-only
                // explanation is invisible exactly where it is needed:
                // `list(kind: "component")` would return `[]` and read as "this
                // project has no components".
                for err in &expand_errors {
                    eprintln!("[idealyst mcp] no project catalog available from {err}");
                }
                opts = opts.with_unavailable_catalog(if expand_errors.is_empty() {
                    "no idealyst project was found to build a catalog from".to_string()
                } else {
                    expand_errors.join("; ")
                });
            } else {
                if !expand_errors.is_empty() {
                    for err in &expand_errors {
                        eprintln!("[idealyst mcp] skipping {err}");
                    }
                }
                if projects.len() > 1 {
                    let names: Vec<String> = projects
                        .iter()
                        .map(|p| {
                            p.file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| p.display().to_string())
                        })
                        .collect();
                    eprintln!(
                        "[idealyst mcp] catalog covers {} projects: {}",
                        projects.len(),
                        names.join(", ")
                    );
                }
                // Generate the catalog wrapper crate now (cheap,
                // idempotent) — this both validates the projects and
                // builds the initial wrapper. The subprocess factory then
                // regenerates it on every (re)load: regeneration re-reads
                // each project's `Cargo.toml`, so a dependency added
                // mid-session is force-linked into the wrapper (see
                // `catalog_wrapper`) before the rebuild. `cargo run -q`
                // keeps progress chatter off stdout so the child's stdout
                // stays pure catalog JSON; build diagnostics still go to
                // stderr.
                // `--no-watch` means "load once, never refresh", so an
                // already-built extractor is exactly what it asks for:
                // ~70ms to exec versus ~470ms of `cargo run` plus ~450ms
                // of `cargo metadata`, and no cargo build lock taken at
                // all. This is the path the --no-watch help has always
                // documented and never actually had.
                let prebuilt = if want_watch {
                    // Watching implies refreshing, which needs the
                    // managed wrapper that can actually rebuild.
                    None
                } else {
                    super::catalog_wrapper::prebuilt_catalog_bin(&projects)
                };
                if let Some(bin) = prebuilt {
                    eprintln!(
                        "[idealyst mcp] --no-watch: using the prebuilt extractor at {}",
                        bin.display()
                    );
                    managed_projects = projects.clone();
                    let bin = std::sync::Arc::new(bin);
                    opts = opts.with_subprocess_catalog(move || {
                        let mut c = std::process::Command::new(bin.as_path());
                        c.arg("--emit-catalog");
                        c
                    });
                    // `managed` stays false: this source cannot rebuild,
                    // which is precisely why the watcher must not be
                    // default-enabled for it.
                } else if let Some(source) = scanned_catalog_source(&projects) {
                    // The refresh reads the workspace from source; only
                    // its dependencies are compiled, and only when they
                    // change (`catalog-json --scan`).
                    managed = true;
                    managed_projects = source.watch_roots;
                    opts = opts.with_namespaces(source.namespaces);
                    let exe = std::sync::Arc::new(source.exe);
                    let args = std::sync::Arc::new(source.args);
                    opts = opts.with_subprocess_catalog(move || {
                        let mut c = std::process::Command::new(exe.as_path());
                        c.args(args.iter());
                        c
                    });
                } else {
                match super::catalog_wrapper::generate_for_roots(&projects) {
                    Ok(wrapper_dir) => {
                        managed = true;
                        managed_projects = projects.clone();
                        let projects = std::sync::Arc::new(projects);
                        let wrapper_dir = std::sync::Arc::new(wrapper_dir);
                        opts = opts.with_subprocess_catalog(move || {
                            // Idempotent — only rewrites files when their
                            // contents change, so a steady-state reload
                            // (no dep change) doesn't churn cargo
                            // fingerprints.
                            if let Err(e) =
                                super::catalog_wrapper::generate_for_roots(&projects)
                            {
                                eprintln!(
                                    "[idealyst mcp] catalog wrapper regenerate failed: {:#}",
                                    e
                                );
                            }
                            // Built (and the sidecar pruned) here, then the
                            // binary is what the server runs. On a build
                            // failure, hand back `cargo run` instead: it
                            // fails the same way, with the diagnostics on
                            // the stderr the server captures and reports.
                            match super::catalog_wrapper::build_extractor(&wrapper_dir, "catalog") {
                                Ok(exe) => std::process::Command::new(exe),
                                Err(e) => {
                                    eprintln!("[idealyst mcp] {e:#}");
                                    let mut c = std::process::Command::new("cargo");
                                    c.current_dir(wrapper_dir.as_path());
                                    c.args(["run", "-q", "--bin", "catalog"]);
                                    c
                                }
                            }
                        });
                    }
                    Err(e) => {
                        eprintln!("[idealyst mcp] could not build a catalog wrapper: {e:#}");
                        opts = opts
                            .with_unavailable_catalog(format!("catalog wrapper could not be generated: {e:#}"));
                    }
                }
                }
            }
        }
        CatalogSource::None => {}
    }

    // Wire the watcher. Explicit `--watch DIR` always wins. Otherwise,
    // when watching is on and the source can rebuild, default to the
    // project's `src/` + `Cargo.toml`. We deliberately do NOT watch the
    // whole project root — `target/` holds the wrapper's own build
    // output, so a recursive watch there would self-trigger forever.
    let watch_paths = if explicit_watch {
        args.watch_dirs.clone()
    } else if want_watch && managed {
        default_watch_paths(&managed_projects)
    } else {
        Vec::new()
    };
    if !watch_paths.is_empty() {
        opts = opts.with_watch(watch_paths);
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");

    rt.block_on(async move {
        mcp_server::run_stdio_with_full_options(opts).await
    })
    .map_err(|e| anyhow::anyhow!("mcp server exited: {:?}", e))
}

/// The refresh command for the scanned catalog: this binary's
/// `catalog-json --scan` over `projects`, and the crate directories to
/// watch — every member the scan reads, not only the projects, since a
/// refresh costs no build. `None` (with the reason on stderr)
/// when the scan cannot be planned; the caller then compiles the catalog
/// as before.
struct ScannedCatalogSource {
    exe: std::path::PathBuf,
    args: Vec<std::ffi::OsString>,
    watch_roots: Vec<std::path::PathBuf>,
    namespaces: std::collections::BTreeMap<String, String>,
}

fn scanned_catalog_source(projects: &[std::path::PathBuf]) -> Option<ScannedCatalogSource> {
    let plan = match catalog_scan::plan::plan(projects) {
        Ok(plan) => plan,
        Err(e) => {
            eprintln!("[idealyst mcp] cannot read the catalog from source ({e:#}); compiling it on each refresh instead");
            return None;
        }
    };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            eprintln!("[idealyst mcp] cannot locate this binary ({e}); compiling the catalog on each refresh instead");
            return None;
        }
    };
    let mut args: Vec<std::ffi::OsString> = vec!["catalog-json".into(), "--scan".into()];
    args.extend(projects.iter().map(|p| p.clone().into_os_string()));
    let mut watch_roots = plan.member_dirs;
    for p in projects {
        if !watch_roots.contains(p) {
            watch_roots.push(p.clone());
        }
    }
    Some(ScannedCatalogSource { exe, args, watch_roots, namespaces: plan.namespaces })
}

/// How the server should obtain the project's catalog JSON, decided
/// purely from the CLI flags + the process cwd. Kept side-effect-free
/// so the decision is unit-testable without spawning anything.
#[derive(Debug, PartialEq, Eq)]
enum CatalogSource {
    /// Execute a prebuilt binary directly: `<path> --emit-catalog`.
    /// Acquires no cargo build lock, so it never contends with a
    /// concurrent `idealyst dev` build. Only produced by an explicit
    /// `--from-bin` — the no-toolchain / lock-free escape hatch.
    Prebuilt(std::path::PathBuf),
    /// Generate ONE catalog wrapper crate linking every project listed
    /// and run it. The projects need no `[[bin]] catalog` and no `catalog`
    /// feature — the wrapper supplies both (see [`super::catalog_wrapper`]).
    ///
    /// More than one entry when the user passed `--project-root` several
    /// times, or when a workspace root expanded to its idealyst members.
    Managed(Vec<std::path::PathBuf>),
    /// No project context at all (no cwd) — leave the catalog to the
    /// live-app bridge / in-process fallback.
    None,
}

/// Decide where the catalog comes from:
///
/// 1. `--from-bin PATH` wins — run that prebuilt binary. The no-cargo
///    escape hatch (CI, doc-gen, sandboxes without a toolchain): the one
///    way to point the server at a pre-built emitter.
/// 2. Otherwise resolve a project root: `--project-root <dir>` if
///    given, else the current directory. This cwd default is what makes
///    the scaffolded `.mcp.json` (`{"args": ["mcp"]}`) populate the
///    catalog — Claude Code launches the server with the project root
///    as cwd. Within that root, the CLI generates + runs a managed
///    wrapper (see [`super::catalog_wrapper`]).
///
/// The managed wrapper is the single source of truth: it turns on
/// the framework's `catalog` feature (and each component-library dep's own `catalog`
/// feature) across the whole graph, so the catalog is always complete —
/// every `#[component]` plus dependency-provided entries (icon sets, …).
/// There is no auto-discovered "prebuilt project `catalog` bin" fast path:
/// projects don't scaffold such a bin, and one built from a project's
/// static `catalog` feature couldn't see dependency-only entries anyway.
/// Use `--from-bin` for the explicit lock-free / no-toolchain case.
fn resolve_catalog_source(
    from_bin: Option<std::path::PathBuf>,
    project_roots: Vec<std::path::PathBuf>,
    cwd: Option<std::path::PathBuf>,
) -> CatalogSource {
    if let Some(bin) = from_bin {
        return CatalogSource::Prebuilt(bin);
    }
    if !project_roots.is_empty() {
        return CatalogSource::Managed(project_roots);
    }
    match cwd {
        Some(root) => CatalogSource::Managed(vec![root]),
        None => CatalogSource::None,
    }
}

/// The default set of paths to watch when the user didn't pass an
/// explicit `--watch`: each covered project's `src/` directory and its
/// `Cargo.toml`. A source edit refreshes new/changed components; a
/// `Cargo.toml` edit refreshes added/removed dependencies. With several
/// projects in one catalog, every one of them is watched, so editing any
/// app refreshes the shared catalog.
///
/// Crucially this does NOT include the project root itself: the managed
/// catalog wrapper writes its build output under `<root>/target/...`, so
/// a recursive watch on the root would observe the wrapper's own rebuild
/// and re-trigger endlessly.
fn default_watch_paths(project_roots: &[std::path::PathBuf]) -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    for root in project_roots {
        let src = root.join("src");
        if src.is_dir() {
            paths.push(src);
        }
        let cargo = root.join("Cargo.toml");
        if cargo.is_file() {
            paths.push(cargo);
        }
    }
    paths
}

/// The `.mcp.json` server name `install --design` registers the design MCP
/// under.
const DESIGN_SERVER_NAME: &str = "idealyst-design";

/// The `.mcp.json` body `install` writes.
fn install_body(args: &InstallArgs) -> serde_json::Value {
    let mut servers = serde_json::Map::new();
    servers.insert(
        args.name.clone(),
        serde_json::json!({ "command": args.command, "args": ["mcp"] }),
    );
    if args.design {
        servers.insert(
            DESIGN_SERVER_NAME.to_string(),
            serde_json::json!({ "command": "design-mcp", "args": [] }),
        );
    }
    serde_json::json!({ "mcpServers": servers })
}

/// Preserve the client's stdio pipes and the app's working directory.
fn run_design(args: Vec<std::ffi::OsString>) -> Result<()> {
    eprintln!("[idealyst] idealyst mcp design has moved to design-mcp. Update your MCP command to design-mcp.");
    let mut child = std::process::Command::new("design-mcp");
    child.args(args);
    const HELP: &str = "launch design-mcp. Install design-mcp on PATH and run it in your app crate";
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(child.exec()).context(HELP)
    }
    #[cfg(not(unix))]
    {
        let status = child.status().context(HELP)?;
        if !status.success() {
            std::process::exit(status.code().unwrap_or(1));
        }
        Ok(())
    }
}

fn run_install(args: InstallArgs) -> Result<()> {
    let target = args.dir.join(".mcp.json");
    if target.exists() && !args.force {
        anyhow::bail!(
            "{} already exists. Pass --force to overwrite.",
            target.display()
        );
    }

    let body = install_body(&args);
    let pretty = serde_json::to_string_pretty(&body)? + "\n";
    std::fs::write(&target, pretty)
        .with_context(|| format!("write {}", target.display()))?;

    eprintln!("[idealyst mcp install] wrote {}", target.display());
    eprintln!(
        "[idealyst mcp install] Server name: {}, command: {}",
        args.name, args.command
    );
    if args.design {
        eprintln!("[idealyst mcp install] Also registered `{DESIGN_SERVER_NAME}` (design-mcp).");
    }
    eprintln!("[idealyst mcp install] {INSTALL_DISCOVERY_NOTE}");
    Ok(())
}

/// What `install` tells the user about how the server finds the app. The
/// server scans `~/.idealyst/apps/` and the project's `.idealyst/robot.json`
/// (`mcp_server::app_discovery`); it does not read `.idealyst/bridge.port`.
const INSTALL_DISCOVERY_NOTE: &str = "Run `idealyst dev` to launch the app; it registers itself in \
    ~/.idealyst/apps/ (and .idealyst/robot.json), which the MCP server scans to find it.";

/// Build the project's catalog the same way the server does, for
/// `--check`.
///
/// Not `ResolvedCatalog::build()`: that is the CLI process's OWN
/// `inventory` slice, which is empty (the CLI links no app crates and is
/// not built with the `catalog` feature), so a gate over it would report
/// "OK — 0 components" for every project and could never fail.
fn check_catalog(
    project_roots: Vec<std::path::PathBuf>,
    cwd: Option<std::path::PathBuf>,
) -> Result<(mcp_catalog::ResolvedCatalog, Vec<std::path::PathBuf>)> {
    let roots: Vec<std::path::PathBuf> = if project_roots.is_empty() {
        cwd.into_iter().collect()
    } else {
        project_roots
    };
    if roots.is_empty() {
        anyhow::bail!("no project directory to check (pass --project-root)");
    }

    let mut projects: Vec<std::path::PathBuf> = Vec::new();
    for root in &roots {
        for p in super::catalog_wrapper::resolve_project_roots(root)
            .with_context(|| format!("resolve idealyst projects under {}", root.display()))?
        {
            if !projects.contains(&p) {
                projects.push(p);
            }
        }
    }

    let wrapper = super::catalog_wrapper::generate_for_roots(&projects)
        .context("generate the catalog extractor")?;
    let exe = super::catalog_wrapper::build_extractor(&wrapper, "catalog")?;
    let output = std::process::Command::new(&exe)
        .output()
        .context("run the catalog extractor")?;
    if !output.status.success() {
        anyhow::bail!(
            "the catalog extractor failed ({}):\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let cat = mcp_catalog::ResolvedCatalog::build_from_json(&String::from_utf8_lossy(
        &output.stdout,
    ))
    .map_err(|e| anyhow::anyhow!("catalog extractor emitted invalid JSON: {e}"))?;
    Ok((cat, projects))
}

fn run_check(
    strict_scopes: bool,
    project_roots: Vec<std::path::PathBuf>,
    cwd: Option<std::path::PathBuf>,
) -> Result<()> {
    let (cat, projects) = check_catalog(project_roots, cwd)?;
    let names: Vec<String> = projects
        .iter()
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string())
        })
        .collect();
    eprintln!(
        "[idealyst mcp --check] linting {} components from {}",
        cat.entries().len(),
        names.join(", ")
    );
    // An empty catalog is a failed check, not a passed one. Reaching here
    // means extraction SUCCEEDED and still found nothing, which for a
    // project that declares itself an idealyst app is a misconfiguration
    // — and reporting OK for it is the exact bug this gate had.
    if cat.entries().is_empty() {
        anyhow::bail!(
            "the catalog built but contains no components. That is almost \
             always a misconfiguration rather than a project with nothing \
             in it; refusing to report OK for a check that examined nothing"
        );
    }
    let opts = mcp_server::LintOptions {
        strict_scopes,
        // `--check` runs against the project's own catalog; treat every
        // entry as first-party. (A dep-aware list could be passed here.)
        first_party_crates: Vec::new(),
    };
    let findings = mcp_server::lint_catalog_with(&cat, &opts);
    if findings.is_empty() {
        println!(
            "OK — {} components, no catalog-integrity issues",
            cat.entries().len()
        );
        return Ok(());
    }
    let mut errors = 0usize;
    for f in &findings {
        let tag = match f.severity {
            mcp_server::Severity::Warning => "warn",
            mcp_server::Severity::Error => {
                errors += 1;
                "error"
            }
        };
        println!("[{}] {} — {}", tag, f.fqn, f.message);
    }
    println!("\n{} findings ({} errors)", findings.len(), errors);
    // Warnings inform but don't fail the build (the lint is adopted
    // incrementally); only errors gate CI. `--strict-scopes` promotes
    // unscoped-component findings to errors.
    if errors > 0 {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn tmp_dir(tag: &str) -> PathBuf {
        // No `tempfile` dep in the CLI crate; derive a unique-enough dir
        // from the test's tag plus this process's id. Tests create
        // disjoint tags, so no collision.
        let dir = std::env::temp_dir().join(format!(
            "idealyst-mcp-test-{}-{}",
            tag,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `install` claimed the server discovers the app from
    /// `.idealyst/bridge.port`; discovery scans the app registrations.
    #[test]
    fn regression_install_note_names_the_registrations_the_server_scans() {
        assert!(INSTALL_DISCOVERY_NOTE.contains("~/.idealyst/apps/"));
        assert!(INSTALL_DISCOVERY_NOTE.contains("robot.json"));
        assert!(!INSTALL_DISCOVERY_NOTE.contains("bridge.port"));
    }

    fn install_args(design: bool) -> InstallArgs {
        InstallArgs { dir: ".".into(), name: "idealyst".into(), command: "idealyst".into(), force: false, design }
    }

    /// `install` writes only the framework server unless asked for the
    /// design one — a project without idea-ui gains nothing from it.
    #[test]
    fn install_registers_design_server_only_when_asked() {
        let plain = install_body(&install_args(false));
        assert_eq!(plain["mcpServers"].as_object().unwrap().len(), 1);
        assert_eq!(plain["mcpServers"]["idealyst"]["args"], serde_json::json!(["mcp"]));

        let with = install_body(&install_args(true));
        assert_eq!(with["mcpServers"]["idealyst"]["args"], serde_json::json!(["mcp"]));
        assert_eq!(with["mcpServers"][DESIGN_SERVER_NAME]["args"], serde_json::json!([]));
        assert_eq!(with["mcpServers"][DESIGN_SERVER_NAME]["command"], "design-mcp");
    }

    /// Regression: `idealyst mcp` with NO flags must default to the
    /// current directory and wire a catalog subprocess. Before the fix
    /// the resolver returned `None` here, so `list(kind: "component")` served
    /// the empty in-process catalog — the "no components appear" bug
    /// reported against scaffolded projects (whose `.mcp.json` invokes
    /// the server as `{"args": ["mcp"]}`, i.e. no `--project-root`).
    #[test]
    fn no_flags_defaults_to_cwd_not_none() {
        let cwd = tmp_dir("cwd-default");
        // No --from-bin → the managed wrapper for the cwd project.
        let src = resolve_catalog_source(None, Vec::new(), Some(cwd.clone()));
        assert_eq!(src, CatalogSource::Managed(vec![cwd]));

        // The pre-fix behavior we must never regress to:
        assert_ne!(
            resolve_catalog_source(None, Vec::new(), Some(std::env::temp_dir())),
            CatalogSource::None,
            "no-flag invocation must not yield an empty catalog source \
             when a cwd is available"
        );
    }

    #[test]
    fn project_root_uses_managed_wrapper() {
        // A project root (explicit or cwd) always resolves to the managed
        // wrapper — there is no auto-discovered prebuilt-bin fast path. The
        // wrapper is the single source of truth (turns on every dep's
        // catalog feature), so the catalog is always complete.
        let root = tmp_dir("proj-root");
        assert_eq!(
            resolve_catalog_source(None, vec![root.clone()], None),
            CatalogSource::Managed(vec![root.clone()])
        );
        // cwd default resolves the same way.
        assert_eq!(
            resolve_catalog_source(None, Vec::new(), Some(root.clone())),
            CatalogSource::Managed(vec![root])
        );
    }

    #[test]
    fn several_project_roots_are_all_carried_into_one_wrapper() {
        // `--project-root a --project-root b` covers BOTH in one catalog.
        // The flag order is preserved here; the wrapper generator sorts,
        // so the emitted crate stays byte-stable either way.
        let a = tmp_dir("multi-a");
        let b = tmp_dir("multi-b");
        assert_eq!(
            resolve_catalog_source(None, vec![a.clone(), b.clone()], None),
            CatalogSource::Managed(vec![a, b])
        );
    }

    #[test]
    fn explicit_project_roots_beat_the_cwd_default() {
        // An explicit root must not be silently unioned with the cwd —
        // the user narrowed on purpose.
        let root = tmp_dir("explicit-wins");
        let cwd = tmp_dir("explicit-wins-cwd");
        assert_eq!(
            resolve_catalog_source(None, vec![root.clone()], Some(cwd)),
            CatalogSource::Managed(vec![root])
        );
    }

    #[test]
    fn from_bin_wins_over_project_root_and_cwd() {
        // The one prebuilt path: explicit --from-bin. Wins over both
        // --project-root and the cwd default.
        let root = tmp_dir("from-bin");
        let explicit = root.join("custom-catalog");
        assert_eq!(
            resolve_catalog_source(Some(explicit.clone()), vec![root.clone()], Some(root)),
            CatalogSource::Prebuilt(explicit)
        );
    }

    #[test]
    fn no_cwd_and_no_flags_yields_none() {
        // Only when there is genuinely no project context (no cwd, no
        // flags) do we leave the catalog to live apps / in-process.
        assert_eq!(
            resolve_catalog_source(None, Vec::new(), None),
            CatalogSource::None
        );
    }

    #[test]
    fn default_watch_paths_are_src_and_cargo_toml_only() {
        // The watch set must be src/ + Cargo.toml — never the project
        // root, whose target/ holds the wrapper's own build output and
        // would cause the watcher to self-trigger forever.
        let root = tmp_dir("watch-paths");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Cargo.toml"), b"[package]\n").unwrap();
        // A target/ dir exists, as it would after a build — it must not
        // be watched.
        fs::create_dir_all(root.join("target").join("idealyst")).unwrap();

        let paths = default_watch_paths(std::slice::from_ref(&root));
        assert_eq!(paths, vec![root.join("src"), root.join("Cargo.toml")]);
        assert!(
            !paths.iter().any(|p| p.ends_with("target")),
            "target/ must never be in the default watch set: {paths:?}"
        );
    }

    #[test]
    fn default_watch_paths_skip_missing_entries() {
        // Only existing paths are watched; a project missing src/ (or
        // not yet written) shouldn't hand notify a non-existent path.
        let root = tmp_dir("watch-paths-missing");
        fs::write(root.join("Cargo.toml"), b"[package]\n").unwrap();
        let paths = default_watch_paths(std::slice::from_ref(&root));
        assert_eq!(paths, vec![root.join("Cargo.toml")]);

        assert!(default_watch_paths(&[]).is_empty());
    }

    #[test]
    fn default_watch_paths_cover_every_covered_project() {
        // With several projects in one catalog, editing ANY of them must
        // refresh it — so each contributes its own src/ + Cargo.toml.
        let a = tmp_dir("watch-multi-a");
        let b = tmp_dir("watch-multi-b");
        for d in [&a, &b] {
            fs::create_dir_all(d.join("src")).unwrap();
            fs::write(d.join("Cargo.toml"), b"[package]\n").unwrap();
        }
        let paths = default_watch_paths(&[a.clone(), b.clone()]);
        assert_eq!(
            paths,
            vec![
                a.join("src"),
                a.join("Cargo.toml"),
                b.join("src"),
                b.join("Cargo.toml"),
            ]
        );
    }

    #[test]
    fn check_refuses_when_there_is_no_project_to_check() {
        // Regression: `--check` linted the CLI's own (empty) inventory
        // slice, so it printed "OK — 0 components" and exited 0 for every
        // project, and could never fail. A gate that examined nothing
        // must not report success.
        let err = check_catalog(Vec::new(), None).expect_err("no roots must fail");
        assert!(
            format!("{err:#}").contains("no project directory"),
            "{err:#}"
        );
    }

    #[test]
    fn check_refuses_a_directory_that_is_not_an_idealyst_project() {
        // A path with no Cargo.toml at all: the failure must surface
        // rather than degrade into an empty-but-green check.
        let dir = tmp_dir("check-not-a-project");
        let err = check_catalog(vec![dir.clone()], None)
            .expect_err("a non-project must fail the check");
        let msg = format!("{err:#}");
        assert!(
            msg.contains("resolve idealyst projects") || msg.contains("cargo metadata"),
            "{msg}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn check_prefers_explicit_roots_over_cwd() {
        // Same precedence as the server's resolve_catalog_source: an
        // explicit --project-root narrows deliberately and must not be
        // unioned with the cwd.
        let explicit = tmp_dir("check-explicit");
        let cwd = tmp_dir("check-cwd");
        // Both are non-projects, so this fails — but the error must name
        // the EXPLICIT root, proving the cwd was not consulted.
        let err = check_catalog(vec![explicit.clone()], Some(cwd.clone())).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains(&explicit.display().to_string()), "{msg}");
        assert!(!msg.contains(&cwd.display().to_string()), "{msg}");
        let _ = fs::remove_dir_all(&explicit);
        let _ = fs::remove_dir_all(&cwd);
    }
}
