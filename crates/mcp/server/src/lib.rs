//! Stdio MCP server over the framework's component catalog.
//!
//! Consumers wire this up by calling [`run_stdio`] from their own
//! binary's `tokio::main`. The catalog is read from the global
//! `mcp_catalog::inventory` slice at server-start time. For live
//! catalog updates on source changes see [`run_stdio_with_watch`].
//!
//! See `docs/framework-mcp-spec.md` §5 for the MCP surface this
//! implements.

mod adb;
mod app_discovery;
mod build_metrics;
mod build_wait;
mod catalog_service;
mod catalog_status;
mod dev_runner;
mod dev_sessions;
mod dev_status;
pub mod lint;
mod robot_bridge;
pub mod schema_minify;
mod tool_docs;
mod watch;

pub use app_discovery::{DiscoveredApp, DiscoveryTable};
pub use dev_runner::{DevLaunch, DevRunner, DevSessionInfo};

/// Every session registered in `registry` whose process is alive. An entry
/// whose process is gone is deleted on the way, so `idealyst dev` starting
/// prunes the registry by the same rule `list_dev_sessions` does.
pub fn live_dev_sessions_in(registry: &std::path::Path) -> Vec<dev_events::sessions::SessionEntry> {
    dev_sessions::live_in(registry).into_iter().map(|l| l.entry).collect()
}

pub use catalog_service::CatalogService;
pub use lint::{run as lint_catalog, run_with as lint_catalog_with, LintFinding, LintOptions, Severity};
pub use robot_bridge::{RobotBridge, DEFAULT_BRIDGE};

use anyhow::Result;
use rmcp::ServiceExt;

/// Optional knobs for the MCP server. Default constructor gives
/// the catalog-only static-snapshot shape (same as the legacy
/// [`run_stdio`]); builder methods opt into Robot tools, a
/// subprocess catalog extractor, and source-directory watching.
#[derive(Default)]
pub struct ServerOptions {
    /// When true, the server's Robot tools (find_element, click, ...)
    /// are advertised. Routing is file-discovery only — the server's
    /// `DiscoveryTable` scans `~/.idealyst/apps/<name>-<pid>.json`
    /// registration files written by the running app's Robot bridge,
    /// and the resolver picks one per call. When false, robot control
    /// is fully off: no discovery thread, no bridge contact (control
    /// OR catalog), and the Robot tools return a clear error.
    robot_enabled: bool,
    /// Explicit `host:port` of a Robot bridge to target directly,
    /// skipping `~/.idealyst/apps/` discovery. Set via
    /// [`Self::with_robot_address`] (the CLI's `--robot-port` /
    /// `--robot-host`). Implies `robot_enabled`. `None` → discovery.
    robot_addr: Option<String>,
    /// Command factory for the subprocess catalog extractor. When
    /// set, the server invokes the command at startup (and on each
    /// source change if `watch_paths` is also set) and parses its
    /// stdout as catalog JSON to replace the in-process catalog.
    /// This is how `--project-root` / `--from-bin` populate the
    /// catalog when no app is currently running.
    subprocess: Option<std::sync::Arc<dyn Fn() -> std::process::Command + Send + Sync>>,
    watch_paths: Vec<std::path::PathBuf>,
    /// Why no catalog extractor could be set up, when that is the case.
    /// Recorded on the service so `catalog_status` and the freshness
    /// marker can say WHY the catalog is empty — otherwise an empty
    /// `list_components` reads as "this project has no components", which
    /// is the confusion this whole path exists to prevent.
    unavailable_reason: Option<String>,
    /// See [`Self::with_namespaces`].
    namespaces: std::collections::BTreeMap<String, String>,
}

impl ServerOptions {
    pub fn new() -> Self {
        Self::default()
    }

    /// The namespace `list` groups a crate's components under, where it
    /// isn't the crate's own name: `app` for the project, and the name the
    /// project's `Cargo.toml` gives a dependency it renames (crate →
    /// namespace).
    pub fn with_namespaces(mut self, namespaces: std::collections::BTreeMap<String, String>) -> Self {
        self.namespaces = namespaces;
        self
    }

    /// Enable Robot tools. Routing reads `~/.idealyst/apps/`
    /// registration files written by the running app's bridge —
    /// no explicit bridge address needed.
    pub fn with_robot_discovery(mut self) -> Self {
        self.robot_enabled = true;
        self
    }

    /// Enable Robot tools against an explicit bridge `host:port`,
    /// skipping discovery. Use when the connection is known up front
    /// (the CLI can establish it for you). Implies robot enabled.
    pub fn with_robot_address(mut self, addr: impl Into<String>) -> Self {
        self.robot_enabled = true;
        self.robot_addr = Some(addr.into());
        self
    }

    /// Deprecated alias for [`Self::with_robot_discovery`] kept so
    /// out-of-tree consumers don't break across the discovery
    /// transport change.
    #[deprecated(note = "renamed to with_robot_discovery; mDNS no longer used")]
    pub fn with_robot_mdns(self) -> Self {
        self.with_robot_discovery()
    }

    pub fn with_subprocess_catalog<F>(mut self, factory: F) -> Self
    where
        F: Fn() -> std::process::Command + Send + Sync + 'static,
    {
        self.subprocess = Some(std::sync::Arc::new(factory));
        self
    }

    pub fn with_watch(mut self, paths: Vec<std::path::PathBuf>) -> Self {
        self.watch_paths = paths;
        self
    }

    /// Record that no catalog could be produced, and why. The server
    /// still starts — live apps may supply one — but every catalog tool
    /// then says the catalog is unavailable rather than looking empty.
    pub fn with_unavailable_catalog(mut self, reason: impl Into<String>) -> Self {
        self.unavailable_reason = Some(reason.into());
        self
    }
}

/// Start the MCP server on stdio with the supplied options. Most
/// consumers reach this through the CLI's `idealyst mcp` subcommand
/// or one of the convenience wrappers ([`run_stdio`],
/// [`run_stdio_with_options`]).
pub async fn run_stdio_with_full_options(opts: ServerOptions) -> Result<()> {
    init_tracing();
    let robot_desc = match (opts.robot_enabled, opts.robot_addr.as_deref()) {
        (false, _) => "disabled".to_string(),
        (true, Some(addr)) => format!("explicit({addr})"),
        (true, None) => "discovery".to_string(),
    };
    tracing::info!(
        "starting MCP server (robot={}, subprocess={}, watch_paths={})",
        robot_desc,
        if opts.subprocess.is_some() { "yes" } else { "no" },
        opts.watch_paths.len(),
    );

    // rmcp's `#[tool]` is a compile-time attribute, so the Robot tools
    // are always present in the tool list. The robot MODE gates their
    // behavior: Disabled → they return a "robot is off" error and no
    // discovery thread runs; Explicit → they hit the pinned bridge;
    // Discovery → per-call `~/.idealyst/apps/` routing.
    let mut svc = CatalogService::with_robot_mode(opts.robot_enabled, opts.robot_addr.clone());
    svc.set_namespaces(opts.namespaces.clone());

    // Status is set BEFORE stdio binds, so the first `tools/call` after
    // connect already reports the truth rather than racing the task that
    // sets it.
    if opts.subprocess.is_some() {
        svc.mark_initializing().await;
    } else if let Some(reason) = &opts.unavailable_reason {
        // No extractor could be set up. Record why, so an empty catalog
        // explains itself instead of looking like a project with no
        // components.
        svc.mark_unavailable(reason.clone()).await;
    }

    let service = svc
        .clone()
        .serve(rmcp::transport::stdio())
        .await
        .inspect_err(|e| tracing::error!("serving error: {:?}", e))?;
    let peer = service.peer().clone();

    let _watcher = start_catalog_work(&svc, &peer, &opts)?;

    let served = service.waiting().await;
    shut_down(&svc);
    served?;
    Ok(())
}

/// The catalog work a server starts once it is bound: the first
/// extraction (in the background) and, with watch paths, the watcher that
/// re-extracts on each change. Returns the watcher, which stops when
/// dropped.
fn start_catalog_work(
    svc: &CatalogService,
    peer: &rmcp::service::Peer<rmcp::RoleServer>,
    opts: &ServerOptions,
) -> Result<Option<watch::WatcherHandle>> {
    // The first catalog extraction runs in the BACKGROUND, after stdio is
    // bound — never before it.
    //
    // Extraction compiles the project: seconds warm, minutes cold. Doing
    // it before binding meant the client's connect timeout (30s in Claude
    // Code) expired first, so a cold cache did not produce a slow server,
    // it produced one that never connected at all — and the process kept
    // compiling, invisible, behind a failed connection.
    //
    // Serving immediately makes that state observable instead: the
    // catalog reports `initializing`, every catalog tool says so on its
    // own response, and `catalog_status(wait_for_current)` can wait for
    // the build. An empty-but-explained catalog beats an unreachable
    // server.
    if let Some(factory) = opts.subprocess.clone() {
        let svc = svc.clone();
        let peer = peer.clone();
        tokio::spawn(async move {
            watch::preload_subprocess_catalog(&svc, factory.as_ref()).await;
            // Nudge the client to re-query now that the catalog is real.
            // Best-effort: the catalog is already swapped, and a missed
            // notification only means stale data until it asks again.
            if let Err(e) = peer.notify_tool_list_changed().await {
                tracing::warn!("failed to notify tool list_changed: {:?}", e);
            }
            if let Err(e) = peer.notify_resource_list_changed().await {
                tracing::warn!("failed to notify resource list_changed: {:?}", e);
            }
        });
    }

    // If a watcher was configured, spawn it. Whether it uses the
    // subprocess flavor or the in-process flavor depends on
    // `opts.subprocess`.
    let watcher = if !opts.watch_paths.is_empty() {
        Some(if let Some(factory) = opts.subprocess.clone() {
            // `false`: the preload above is this start's extraction.
            watch::spawn_subprocess(svc.clone(), peer.clone(), opts.watch_paths.clone(), factory, false)?
        } else {
            watch::spawn(svc.clone(), peer.clone(), opts.watch_paths.clone())?
        })
    } else {
        None
    };
    Ok(watcher)
}

/// What the server does once its client has gone (stdin closed or the
/// transport failed): end the work that only existed for that client —
/// catalog extractions still compiling, and the dev sessions `run_dev`
/// started. Explicit here, not left to drops: the watcher's thread holds
/// clones of the service and is not joined, so a drop-time cleanup could
/// race the process exit.
fn shut_down(svc: &CatalogService) {
    watch::kill_extractors();
    svc.stop_owned_dev_sessions();
}

/// Convenience wrapper: catalog-only, optionally with Robot tools
/// enabled. Discovery scans `~/.idealyst/apps/` for live registrations.
pub async fn run_stdio_with_options(enable_robot: bool) -> Result<()> {
    let mut opts = ServerOptions::new();
    if enable_robot {
        opts = opts.with_robot_discovery();
    }
    run_stdio_with_full_options(opts).await
}

/// Catalog-only stdio server. Convenience wrapper around
/// [`run_stdio_with_options`] for backwards compatibility.
pub async fn run_stdio() -> Result<()> {
    run_stdio_with_options(false).await
}

/// Start the MCP server on stdio AND on every source change spawn
/// `subprocess_cmd` as a child, read its stdout as a catalog JSON
/// document, and replace the live catalog with what the child
/// produced. Pushes `notifications/resources/list_changed` after
/// every successful swap.
///
/// This is the deployment shape spec §8.1 describes —
/// the server stays up across catalog rebuilds; only the child
/// process restarts.
///
/// The caller supplies a `Fn -> Command` factory rather than a
/// concrete `Command` so the spawn can be repeated. A typical
/// invocation points at the current binary in an `--emit-catalog`
/// mode (which prints `mcp_catalog::catalog_json()` then exits):
///
/// ```ignore
/// mcp_server::run_stdio_with_subprocess(
///     vec![std::path::PathBuf::from("src")],
///     || {
///         let mut c = std::process::Command::new(
///             std::env::current_exe().unwrap(),
///         );
///         c.arg("--emit-catalog");
///         c
///     },
/// ).await
/// ```
pub async fn run_stdio_with_subprocess(
    paths: Vec<std::path::PathBuf>,
    subprocess_cmd: impl Fn() -> std::process::Command + Send + Sync + 'static,
) -> Result<()> {
    init_tracing();
    tracing::info!(
        "starting MCP catalog server (subprocess reload watching {:?})",
        paths
    );

    let service = CatalogService::new();
    let running = service
        .clone()
        .serve(rmcp::transport::stdio())
        .await
        .inspect_err(|e| tracing::error!("serving error: {:?}", e))?;
    let peer = running.peer().clone();

    let watcher_handle = watch::spawn_subprocess(
        service,
        peer,
        paths,
        std::sync::Arc::new(subprocess_cmd),
        true,
    )?;

    let served = running.waiting().await;
    drop(watcher_handle);
    watch::kill_extractors();
    served?;
    Ok(())
}

/// Start the MCP server on stdio AND watch the supplied source
/// directories for changes. On any change, [`CatalogService`] is
/// signalled to re-extract the catalog from inventory and push
/// `notifications/resources/list_changed` to the client.
///
/// **Important**: rebuilding the catalog at runtime only picks up
/// components whose `inventory::submit!` ctors are already linked
/// into THIS process. Editing source files alone does not magically
/// surface new components; the recommended deployment pattern is to
/// spawn a separate "catalog extractor" subprocess on each rebuild,
/// pipe its catalog JSON back, and replace the in-memory catalog —
/// [`run_stdio_with_subprocess`] (watcher details in `src/watch.rs`).
pub async fn run_stdio_with_watch(paths: Vec<std::path::PathBuf>) -> Result<()> {
    init_tracing();
    tracing::info!("starting MCP catalog server (live reload watching {:?})", paths);

    let service = CatalogService::new();
    // Bind the service to the stdio transport first so we have a
    // peer handle to send `notifications/resources/list_changed`
    // through. The watcher gets a clone of both the service (for
    // `replace_catalog`) and the peer (for the notification).
    let running = service
        .clone()
        .serve(rmcp::transport::stdio())
        .await
        .inspect_err(|e| tracing::error!("serving error: {:?}", e))?;
    let peer = running.peer().clone();

    let watcher_handle = watch::spawn(service, peer, paths)?;

    running.waiting().await?;
    drop(watcher_handle);
    Ok(())
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn regression_a_watched_start_extracts_the_catalog_once() {
        // With watch paths, the background preload and the watcher's own
        // first reload each ran an extractor at start: two compiles of the
        // project at once on every `idealyst mcp` launch.
        let extractions = Arc::new(AtomicUsize::new(0));
        let watched = std::env::temp_dir().join(format!("idealyst-watched-start-{}", std::process::id()));
        std::fs::create_dir_all(&watched).unwrap();
        let opts = ServerOptions::new()
            .with_subprocess_catalog({
                let extractions = extractions.clone();
                move || {
                    extractions.fetch_add(1, Ordering::SeqCst);
                    let mut c = std::process::Command::new("sh");
                    c.arg("-c").arg(r#"printf '%s' '{"components":[]}'"#);
                    c
                }
            })
            .with_watch(vec![watched.clone()]);

        // A served service on an in-memory transport; the client's half of
        // the handshake is written up front.
        let (server_io, mut client_io) = tokio::io::duplex(1 << 20);
        client_io
            .write_all(
                concat!(
                    r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"test","version":"0"}}}"#,
                    "\n",
                    r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                    "\n",
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let svc = CatalogService::with_robot_mode(false, None);
        let running = svc.clone().serve(tokio::io::split(server_io)).await.unwrap();

        let _watcher = start_catalog_work(&svc, running.peer(), &opts).unwrap();
        for _ in 0..500 {
            if extractions.load(Ordering::SeqCst) > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        // The watcher thread's first reload, if it ran one, starts at once.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert_eq!(extractions.load(Ordering::SeqCst), 1, "extractions run at start");
        let _ = std::fs::remove_dir_all(&watched);
    }
}
