//! `idealyst` — framework CLI.
//!
//! Entry point for everything a developer does outside their editor:
//! scaffold new projects, run the hot-reload dev server, build and
//! deploy to each platform, sync generated assets, and check the
//! local toolchain.
//!
//! Heavy lifting lives in sibling crates — [`dev-http`](dev_http) for
//! the static-file server, [`dev-reload`](dev_reload) for the watch +
//! wasm-pack rebuild loop, [`dev-server`] for the runtime-server wire protocol.
//! This binary is just argument parsing and orchestration.

use clap::Parser;

mod build_priority;
mod cmd;
mod config;
mod core_mode;
mod dev_config;
mod dev_hooks;
mod dev_control;
mod dev_log;
mod dev_metrics;
mod framework_source;
mod headless_client;
mod memory_limit;
mod platform;
mod renderer;
mod server_hot;
mod session_check;

pub use platform::Platform;

#[derive(Parser, Debug)]
#[command(
    name = "idealyst",
    version,
    about = "Idealyst framework CLI",
    arg_required_else_help = true
)]
struct Cli {
    /// Retain generated smoke, probe and test wrappers after the command exits.
    #[arg(long, global = true)]
    keep_build: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(clap::Subcommand, Debug)]
enum Command {
    /// Create a new project or library in a new directory.
    New(cmd::new::Args),
    /// Create a new project or library in the current directory.
    ///
    /// Writes nothing if a file it would create already exists, unless
    /// `--force`.
    Init(cmd::init::Args),
    /// Build and run with hot reload.
    Dev(cmd::dev::Args),
    /// Open the Inspector: a live debugging dashboard for every running
    /// idealyst app, served to the browser from this process.
    Inspect(cmd::inspect::Args),
    /// Build and serve a catalog-driven documentation site for a project
    /// (every `#[component]`, primitive, utility, type, guide, and icon
    /// set in the project and its component-library dependencies).
    Docs(cmd::docs::Args),
    /// Serve a directory over HTTP.
    Serve(cmd::serve::Args),
    /// Build for one or more platforms.
    Build(cmd::build::Args),
    /// Export `#[component(external)]`s as a framework-agnostic Web
    /// Component suite (wasm custom elements + .d.ts + React/Vue wrappers)
    /// into `dist/external/`.
    Export(cmd::export::Args),
    /// Build and launch on a simulator or device.
    Run(cmd::run::Args),
    /// Run the project's `jobs` queue worker as a dedicated process. The
    /// standalone counterpart to the worker `idealyst dev` auto-spawns.
    Worker(cmd::worker::Args),
    /// Run a Robot test suite (find → act → assert a signal/element) against
    /// the app on any platform. Launches the app (or `--attach` to a running
    /// one), drives it over the relay, and reports pass/fail.
    Test(cmd::test::Args),
    /// Build a distribution-signed app and (optionally) ship it. iOS → App
    /// Store Connect (`.ipa`). macOS → Mac App Store (`.pkg`) or Developer ID
    /// notarized `.dmg`.
    Publish(cmd::publish::Args),
    /// Type-check across configured platforms, or (`--session`) build through
    /// a running dev session without applying anything.
    Check(cmd::check::Args),
    /// Lint source for idealyst idiom drift (raw reactive primitives,
    /// hand-built elements, non-PascalCase components). Use
    /// `--format json` as a rust-analyzer `check.overrideCommand`.
    Lint(cmd::lint::Args),
    /// Remove build artifacts.
    Clean(cmd::clean::Args),
    /// Print the project's full catalog JSON to stdout (components,
    /// props schemas, primitives, docs) — the machine-facing entry for
    /// editor tooling. First run compiles the catalog wrapper; `--scan`
    /// reads the workspace from source and compiles only its
    /// dependencies.
    #[command(name = "catalog-json")]
    CatalogJson(cmd::catalog_json::Args),
    /// Print the crate's OWN catalog entries, read from its source by
    /// running the catalog macros' own expansion — exactly what a compiled
    /// catalog holds, with no compile, tolerant of a file mid-edit. The
    /// fast half of editor tooling; dependencies still come from
    /// `catalog-json`.
    #[command(name = "catalog-scan")]
    CatalogScan(cmd::catalog_scan::Args),
    /// Catalog reports. `gaps --crate <name>`: the crate's components
    /// that are not declarative, grouped by reason kind, as Markdown
    /// (`--doc FILE` writes it between the file's markers).
    Catalog(cmd::catalog_gaps::CatalogArgs),
    /// Configure a project aspect: `devcontainer` (a devcontainer and its
    /// idealyst-managed sidecar services) or `vscode` (workspace settings
    /// and extension recommendations).
    Configure(cmd::configure::Args),
    /// Diagnose the local toolchain (Rust, web, iOS, Android; Roku pending).
    Doctor(cmd::doctor::Args),
    /// Update this CLI to the newest release: rebuilds it from the
    /// registry and replaces the running binary. `--check` only reports.
    Update(cmd::update::Args),
    /// Regenerate icons and launch-screen assets.
    Sync(cmd::sync::Args),
    /// Inspect generated icons (preview as platform-style mockups,
    /// list output paths, etc.).
    Icon(cmd::icon::Args),
    /// Materialize a hand-editable copy of a generated platform project.
    Scaffold(cmd::scaffold::Args),
    /// Roku: transpile `#[method]`-tagged functions to BrightScript.
    Brs(cmd::brs::Args),
    /// Android tooling: `provisioning-qr` prints the QR code that makes a
    /// device-owner app the owner of a freshly reset device.
    Android(cmd::android::Args),
    /// Remote-component bundles: signing keys (`keygen`), and signing,
    /// verifying or inspecting a bundle. Release builds are
    /// `idealyst build --remote`.
    Remote(cmd::remote::Args),
    /// Over-the-air releases of the app's remote-component bundles:
    /// `init`, `publish`, `rollback`, `status`.
    Ota(cmd::ota::Args),
    /// Launch the framework MCP catalog server (stdio). Use as the
    /// `command` for an MCP client (Claude Desktop, claude.ai/code).
    /// Robot tools are on by default — pass `--no-robot` to omit them.
    Mcp(cmd::mcp::Args),
    /// Design-model tooling: `vocabulary` writes the project's design
    /// vocabulary (what a live design palette and model checks read).
    Design(cmd::design::Args),
    // Hidden — cargo invokes this when the binary is used as a
    // RUSTC_WORKSPACE_WRAPPER for the runtime-server hot-patch fat build.
    // Users never call it directly.
    #[command(hide = true)]
    RustcCapture(cmd::rustc_capture::Args),
    // Hidden — `idealyst dev` makes it cargo's runner for the project's
    // server, so the linker's output is exec'd rather than cargo's fresh
    // copy (see `cmd::run_linked`).
    #[command(hide = true, name = "run-linked")]
    RunLinked(cmd::run_linked::Args),
}

fn main() -> anyhow::Result<()> {
    // A web app with `plugin_components` links its wasm through this binary
    // under the name `rust-lld` (`build_web::link_shim`). First, before the
    // rustc-wrapper checks below: a linker started by a wrapped rustc
    // inherits their variables too.
    if let Some(code) = build_web::link_shim::run_if_invoked() {
        std::process::exit(code);
    }
    // When cargo invokes us via `RUSTC_WORKSPACE_WRAPPER`, our
    // argv is `<idealyst-binary> <real-rustc> <rustc-args>` — clap
    // would mis-parse the rustc path as a subcommand. Sniff the
    // env-var the hot-patch fat build sets and route directly to
    // the capture handler before clap touches argv. Ordinary
    // `idealyst <cmd>` invocations don't set this var, so this
    // bypass doesn't fire for normal CLI use.
    // The same for the dev session's server `cargo run`, which may not
    // compile (`cmd::rustc_refuse`). That run's runner, `run-linked`, is
    // started by the same cargo with the same environment, and is not
    // rustc.
    if std::env::var_os(cmd::rustc_refuse::ENV).is_some()
        && std::env::args().nth(1).as_deref() != Some(cmd::run_linked::SUBCOMMAND)
    {
        return cmd::rustc_refuse::run(std::env::args().skip(1).collect());
    }
    if std::env::var_os("IDEALYST_RUSTC_CAPTURE_DIR").is_some()
        && std::env::var_os("IDEALYST_RUSTC_WRAPPER_ACTIVE").is_some()
    {
        let argv: Vec<String> = std::env::args().skip(1).collect();
        return cmd::rustc_capture::run(cmd::rustc_capture::Args { rest: argv });
    }

    // Cap our own address space so a leak in long-running modes
    // (mcp / dev / serve) trips the allocator instead of dragging
    // the editor host down with us. Set AFTER the rustc-capture
    // short-circuit above — when cargo invokes us as a rustc
    // wrapper, this process IS rustc and needs full memory. Cap is
    // per-process, so children (`cargo`, `rustc` from build cmds)
    // get their own budget; this does not constrain compilation.
    memory_limit::apply(memory_limit::DEFAULT_LIMIT_MB);

    // List every target dir this process builds into, so a dir no build
    // returns to can be found and removed later (`build_ios::build_dirs`).
    // After the rustc-capture short-circuit: a rustc wrapper builds nothing.
    if let Some(registry) = build_ios::build_dirs::default_registry() {
        build_ios::build_dirs::enable(registry);
    }

    // Auto-load `.env` / `.env.local` from the invocation dir (walking up
    // to a parent) so credentials — App Store Connect API key, signing
    // team — resolve without a manual `source`. Precedence is
    // real-env > `.env.local` > `.env`: `dotenvy` never overrides an
    // already-set var, so loading `.env.local` FIRST lets it shadow
    // `.env`, and a real shell var set before launch beats both. Missing
    // files are not an error (the common case is no `.env` at all).
    let _ = dotenvy::from_filename(".env.local");
    let _ = dotenvy::dotenv();

    let cli = Cli::parse();
    let _builds = build_ios::retention::Session::start(cli.keep_build);
    match cli.command {
        Command::New(args) => cmd::new::run(args),
        Command::Init(args) => cmd::init::run(args),
        Command::Dev(args) => cmd::dev::run(args),
        Command::Inspect(args) => cmd::inspect::run(args),
        Command::Docs(args) => cmd::docs::run(args),
        Command::Serve(args) => cmd::serve::run(args),
        Command::Build(args) => cmd::build::run(args),
        Command::Export(args) => cmd::export::run(args),
        Command::Run(args) => cmd::run::run(args),
        Command::Worker(args) => cmd::worker::run(args),
        Command::Test(args) => cmd::test::run(args),
        Command::Publish(args) => cmd::publish::run(args),
        Command::Check(args) => cmd::check::run(args),
        Command::Lint(args) => cmd::lint::run(args),
        Command::Clean(args) => cmd::clean::run(args),
        Command::CatalogJson(args) => cmd::catalog_json::run(args),
        Command::CatalogScan(args) => cmd::catalog_scan::run(args),
        Command::Catalog(args) => cmd::catalog_gaps::run(args),
        Command::Configure(args) => cmd::configure::run(args),
        Command::Doctor(args) => cmd::doctor::run(args),
        Command::Update(args) => cmd::update::run(args),
        Command::Sync(args) => cmd::sync::run(args),
        Command::Icon(args) => cmd::icon::run(args),
        Command::Scaffold(args) => cmd::scaffold::run(args),
        Command::Brs(args) => cmd::brs::run(args),
        Command::Android(args) => cmd::android::run(args),
        Command::Remote(args) => cmd::remote::run(args),
        Command::Ota(args) => cmd::ota::run(args),
        Command::Mcp(args) => cmd::mcp::run(args),
        Command::Design(args) => cmd::design::run(args),
        Command::RustcCapture(args) => cmd::rustc_capture::run(args),
        Command::RunLinked(args) => cmd::run_linked::run(args),
    }
}

#[test]
fn temporary_builds_are_opt_in_to_retain() {
    for args in [
        vec!["idealyst", "test", "--gpu"],
        vec!["idealyst", "dev", "--android", "demo-smoke"],
        vec!["idealyst", "run", "ios", "demo-probe"],
    ] {
        assert!(!Cli::try_parse_from(&args).unwrap().keep_build);
        let mut kept = args;
        kept.push("--keep-build");
        assert!(Cli::try_parse_from(kept).unwrap().keep_build);
    }
}
