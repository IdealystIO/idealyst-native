//! `idealyst build` — produce shippable artifacts for one or more
//! platforms.
//!
//! Mirrors the flag shape of `idealyst dev`: `--web`, `--ios`,
//! `--android`, optional `--aas` (build the dev-host binary even
//! though it's not a deploy target), plus `--release` to flip every
//! platform into its production pipeline (wasm-opt for web,
//! xcodebuild Release for iOS, a release cdylib for Android).
//!
//! With no platform flags, the active set falls back to
//! `[package.metadata.idealyst.app].targets`. Builds run sequentially
//! — there's no point parallelizing cargo invocations against the
//! same target dir.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use build_ios::{Target, parse_manifest};

#[derive(clap::Args, Debug)]
pub struct Args {
    /// Project directory.
    #[arg(default_value = ".")]
    pub dir: PathBuf,

    /// Build for the web (wasm bundle).
    #[arg(long)]
    pub web: bool,

    /// Build for iOS (staticlib + Xcode wrapper).
    #[arg(long)]
    pub ios: bool,

    /// Build for Android: a signed APK at `<project>/dist/android/`, signed
    /// with `[package.metadata.idealyst.app.android.signing]` (the debug
    /// keystore when unset).
    #[arg(long)]
    pub android: bool,

    /// Build for Roku (package layout + manifest).
    #[arg(long)]
    pub roku: bool,

    /// Build for native macOS (AppKit `.app` via `host-appkit` +
    /// `backend-macos`). Different from `--sim` — that's the wgpu
    /// phone-shaped preview; `--macos` is the desktop-native target.
    #[arg(long)]
    pub macos: bool,

    /// Build for the terminal (TTY binary via `host-terminal` +
    /// `backend-terminal`).
    #[arg(long)]
    pub terminal: bool,

    /// Build for native Linux (GTK4 binary via `host-gtk` +
    /// `backend-linux`).
    #[arg(long)]
    pub linux: bool,

    /// Build for native Windows (Win32 `.exe` via `host-win32` +
    /// `backend-windows`).
    #[arg(long)]
    pub windows: bool,

    /// Build the runtime-server dev-host binary on its own. Not a
    /// deploy target — useful for running the host outside of
    /// `idealyst dev --runtime-server`. `--aas` accepted as a
    /// deprecated alias for one release.
    #[arg(long, alias = "aas")]
    pub runtime_server: bool,

    /// Build the native SSR server binary. Renders `app()` per request
    /// and (in hydration mode) emits the boot `<script>` so the live
    /// web bundle adopts the server DOM. The produced binary takes
    /// `--addr <host:port>` / `--static` / `--static-dir <path>` /
    /// `--bundle <url>` at run time. For hydration to work, the wasm
    /// bundle must be staged alongside — pair with `--web` (or run
    /// `idealyst build --web` separately) so `dist/web` contains the
    /// `pkg/` directory the binary serves.
    #[arg(long)]
    pub ssr: bool,

    /// Static-site generation: crawl every literal route in the app's
    /// navigator hierarchy and write `<out>/<path>.html` per page (root
    /// becomes `index.html`). Drops cleanly into S3 / CloudFront /
    /// nginx with no runtime SSR server. Builds the SSR wrapper binary
    /// under the hood and invokes it in `--export` mode against
    /// `dist/web/`. Parameterized routes (`:placeholder` segments) are
    /// skipped with a warning. Pair with `--web` so the emitted pages
    /// can hydrate via the wasm bundle; pair with `--ssg-static` to
    /// suppress the boot script for a pure-static deploy.
    #[arg(long)]
    pub ssg: bool,

    /// Build the app's `#[server]` fns as an AWS Lambda `bootstrap`
    /// (`provided.al2023` custom runtime) via `cargo lambda build`.
    /// Generates an ephemeral wrapper that runs `server::router()` under
    /// the Lambda runtime (`server_aws::run()`), then stages the
    /// `bootstrap` + an RIE Dockerfile under `dist/serverless-lambda/` for
    /// image-fidelity local testing and `cargo lambda deploy`. Requires
    /// `cargo lambda` (`cargo install cargo-lambda`). Server-side target —
    /// not part of the client `targets` set.
    #[arg(long)]
    pub serverless_lambda: bool,

    /// Build the app's remote-component bundles for release: every bundle
    /// declared under `[package.metadata.idealyst.remote]` (a workspace
    /// crate's library each), compiled to wasm, checked to import only
    /// what the loader provides, stamped with its metadata, and signed
    /// with `--sign-key`. Writes `<name>.wasm` + `<name>.json` to
    /// `target/idealyst/remote/` (or `--remote-out`). On its own it builds
    /// no app targets.
    #[arg(long)]
    pub remote: bool,

    /// `--remote` only: build just this bundle (repeatable).
    #[arg(long = "bundle", value_name = "NAME")]
    pub bundles: Vec<String>,

    /// `--remote` only: sign every bundle with the key in this file
    /// (`idealyst remote keygen`). Without it, the key in
    /// `IDEALYST_REMOTE_SIGNING_KEY` is used if set; otherwise bundles are
    /// unsigned.
    #[arg(long, value_name = "FILE")]
    pub sign_key: Option<PathBuf>,

    /// `--remote` only: where the bundles go.
    #[arg(long, value_name = "PATH")]
    pub remote_out: Option<PathBuf>,

    /// Target CPU architecture. serverless-lambda: `arm64` (default) or
    /// `x86_64`. Windows: `x64` (default) or `arm64` — build `arm64` for
    /// Arm64 PCs: components Windows loads into its own native processes
    /// (e.g. a virtual camera's media source) must match the app. No
    /// effect on other targets.
    #[arg(long, value_name = "arm64|x86_64|x64")]
    pub arch: Option<String>,

    /// SSG only: suppress the hydration boot `<script>`. The exported
    /// HTML is pure server-render — useful for SEO/marketing pages
    /// where no client takeover is wanted. No effect outside `--ssg`.
    #[arg(long)]
    pub ssg_static: bool,

    /// Build with the release profile.
    #[arg(long)]
    pub release: bool,

    /// iOS only: build for a physical device rather than the
    /// simulator.
    #[arg(long)]
    pub device: bool,

    /// Web only: pre-gzip every text-ish file in the staged bundle.
    /// Filenames stay the same — the bytes are gzipped. The host
    /// must send `Content-Encoding: gzip` on those responses for the
    /// browser to inflate. Skip this if a CDN in front of the bucket
    /// already does on-the-fly compression. Has no effect on non-web
    /// targets.
    #[arg(long)]
    pub gzip: bool,

    /// Web only: skip emitting precompressed `.br` siblings in the
    /// staged bundle. By default a release build writes `<file>.br`
    /// next to every compressible bundle file (brotli q11, ~20%
    /// smaller than gzip -9 on wasm) so hosts with nginx
    /// `brotli_static` / Caddy `precompressed` / a CDN edge serve
    /// max-quality brotli at zero per-request cost. Originals are
    /// kept — hosts without brotli support are unaffected. With `--ssg`
    /// the exported pages get theirs after the export writes them.
    #[arg(long)]
    pub no_brotli: bool,

    /// Web only: override where the bundle is written. Default is
    /// `<project>/dist/web`. Has no effect on non-web targets.
    #[arg(long, value_name = "PATH")]
    pub out_dir: Option<PathBuf>,

    /// Web only: also write the build's events — progress, compiler
    /// diagnostics with their file/line/column, stage timings, the
    /// outcome — as one JSON object per line to this file (created
    /// fresh). The same objects `idealyst dev --events-file` writes, so a
    /// tool driving builds reads diagnostics as data instead of parsing
    /// rustc's rendering. The plain lines on stderr are unchanged.
    #[arg(long, value_name = "PATH")]
    pub events_file: Option<PathBuf>,

    /// Accepted for compatibility: data pruning is on by default for
    /// release web builds (see `--no-data-prune`).
    #[arg(long)]
    pub data_prune: bool,

    /// Web + release: keep every data symbol in the main wasm bundle.
    ///
    /// By default a release build zeroes main's copy of every data symbol
    /// (≥ 24 bytes) that main's code cannot reach — an SDK's embedded
    /// tables, a lazy area's constants — and the lazy modules whose code
    /// reads them put them back when they load. What main can reach is
    /// computed exactly from the linker's relocation records (see
    /// `wasm-carve`'s `liveness`), not guessed, and the build refuses to
    /// prune a module whose relocations don't account for every address.
    /// On CrewForge it takes 36% off the main bundle's download.
    #[arg(long)]
    pub no_data_prune: bool,

    /// Web + release only: strip panic machinery from the wasm bundle
    /// via `-Z build-std-features=panic_immediate_abort`. Every panic
    /// (incl. `unwrap`/`expect`) becomes a bare `unreachable` trap with
    /// NO message — only enable this for production builds where you've
    /// accepted losing crash diagnostics. REQUIRES a nightly toolchain
    /// with the `rust-src` component (`rustup component add rust-src
    /// --toolchain nightly`) and recompiles std from source, so the
    /// first build is slow. Implies `--release`. Modest size win
    /// (~30 KB gzip on a large app); has no effect on non-web targets.
    #[arg(long)]
    pub strip_panics: bool,

    /// Web only: premint static styles at build time. Runs an ephemeral
    /// native dump build that emits every `stylesheet!`'s full variant
    /// space into a content-addressed `pkg/premint.<hash>.css` (linked
    /// from index.html), and compiles the wasm with
    /// `--cfg idealyst_premint` so all-constant style applications ship
    /// as class references instead of invoking the runtime style
    /// engine. The full size win additionally needs the app to disable
    /// the `style-dynamic` feature on `backend-web` so the engine drops
    /// out of the bundle — without that edit the classes premint but the
    /// engine still ships. Composes with `--ssg`/`--ssr`: the server
    /// binary is built with the same premint cfgs, stamps the same
    /// `iy-*` classes the hydrating client stamps, links `premint.css`
    /// from every page, and arms the same minted-class guard.
    #[arg(long)]
    pub premint: bool,

    /// Web only, debug builds only: how much debug info the wasm carries.
    /// `line-tables` (default) keeps stack frames symbolizing to source
    /// lines while dropping the DWARF for locals and types — on a large
    /// app that is most of the module's bytes, and wasm has no sidecar to
    /// move them to. `full` restores cargo's `debug = 2` for a session
    /// with a wasm-aware debugger; `none` drops it entirely. Panic
    /// messages name their `file:line` at every level (that is `.rodata`,
    /// not debug info). Release builds set their own posture and ignore
    /// this.
    #[arg(long, default_value = "line-tables")]
    pub debuginfo: String,

    /// Web only, debug builds only: how much CPU each rebuild spends
    /// optimizing. `optimized` (default) keeps workspace members at the
    /// workspace's own `[profile.dev]` and dependencies at `opt-level =
    /// 3`; `fast` drops the app and every framework crate to `0` and
    /// dependencies to `1`.
    ///
    /// `fast` cuts the cargo half but produces a ~37% larger module, and
    /// the packaging passes are O(module size) and run on every
    /// rebuild — so with incremental compilation on (cargo's default) it
    /// is a net LOSS end-to-end, on framework-crate and leaf edits alike.
    /// Reach for it when incremental is off (`CARGO_INCREMENTAL=0`, or
    /// right after a `cargo clean`), where a framework-crate edit
    /// measured 7.3s under `fast` vs 14.2s under `optimized`. Release
    /// builds set their own posture and ignore this.
    #[arg(long, default_value = "optimized")]
    pub dev_opt: String,

    /// Web only: skip the `wasm-split` pass. `#[component(lazy)]`
    /// boundaries still work — their bodies ship in the main bundle and
    /// resolve immediately instead of over the network. Without a
    /// splitter the build also drops the flags that only served it
    /// (relocations from rustc, pinned exports and kept debug info into
    /// wasm-bindgen), so wasm-bindgen's own gc compacts the module
    /// instead: measured on a large app, the post-cargo tail fell from
    /// 21-42 s to 6-10 s for a served module ~15% larger (79 MB vs 69 MB).
    /// This is the posture `idealyst dev` uses by default; here it stays
    /// opt-in because a deploy bundle wants its chunks. Supported with
    /// `--release` too — the shape for CI and e2e bundles that are never
    /// deployed: it skips the splitter, the most memory-hungry pass that
    /// runs inside the CLI, and wasm-opt still runs on the single module.
    #[arg(long)]
    pub no_split: bool,

    /// Web only: enable the Robot bridge in the bundle (`robot` feature →
    /// `backend-web/robot`). A browser app can't host
    /// the bridge itself, so it dials a `robot-relay` whose URL it reads from
    /// `window.IDEALYST_ROBOT_RELAY_URL`; the relay exposes the ordinary TCP
    /// bridge to the MCP server / an evaluator. Off by default; the MCP Arena
    /// and `idealyst dev --web --local --robot` pass it. A build with no web
    /// target refuses it: for a native app with the Robot, use
    /// `idealyst run <macos|linux|windows|terminal> --robot`, which also
    /// takes `--release`.
    #[arg(long)]
    pub robot: bool,

    /// Accepted no-op alias: runtime v2 is the only runtime, so every
    /// build already runs on it. Kept so existing invocations, scripts,
    /// and CI files don't break (see `crate::core_mode`).
    #[arg(long)]
    pub new_core: bool,

    /// Rejected with a pointer to `docs/migrating-to-runtime-v2.md`: there
    /// is no other runtime to select (`crate::core_mode`).
    #[arg(long)]
    pub old_core: bool,


    /// Web + release only: additionally compile the runtime style engine OUT
    /// of the bundle. Implies `--premint`.
    ///
    /// `--premint` mints build-time CSS but CANNOT remove the engine: the
    /// `stylesheet!` builder's preminted fast path falls through to the live
    /// engine for any reactive or override-carrying style, so the engine
    /// stays linked even when every class preminted. This strips those
    /// fallthrough paths.
    ///
    /// A promise the build cannot verify. Styles that still need the engine
    /// — a reactive input, a runtime slot override, `signal_class`, a raw
    /// `StyleRules` closure, or passing the raw sheet (`style =
    /// card_style()`) instead of the builder (`style = Card()`) — panic at
    /// mount with a message naming the shape. Use `--premint` alone if
    /// unsure; it is always safe.
    #[arg(long)]
    pub premint_only: bool,

    /// Web only: report every style that still needs the runtime style
    /// engine. The diagnostic for "why can't this app use
    /// `--premint-only`?". Implies `--premint`.
    ///
    /// KEEPS the engine, so the app renders normally and one page load
    /// lists everything that fell through — rather than the boot panic
    /// `--premint-only` gives you at the first offender, which names the
    /// shape but not the source.
    ///
    /// Each distinct fall-through logs once to the browser console as
    /// `[premint-report] #N <shape> css=… overrides=… computed=… axes=…
    /// rules=…`. `css=NONE-no-build-time-css` means the sheet never
    /// preminted at all (give it an identity); a `computed=` key means a
    /// `with_computed` layer, whose rules are produced at runtime under a
    /// key the build cannot enumerate — that one needs the layer turned
    /// into a bounded variant axis, or the app keeps the engine.
    ///
    /// Not a size flag: a `--premint-report` build is a debugging build.
    #[arg(long)]
    pub premint_report: bool,

    /// MOVED to the app's manifest — passing this is an error that tells
    /// you what to write instead. The primitive set is a property of the
    /// app, not of one invocation of a build tool, and it has to be a
    /// *type* at the boot call site for the dead-code elimination to fire
    /// at all, so it now lives where `idealyst::entry!` can read it:
    ///
    ///     [package.metadata.idealyst.app]
    ///     primitives = ["view", "text", "button"]
    ///
    /// Omit it to register every builtin (the default). `entry!` also
    /// accepts the `core` (`view` + `text`) and `all` presets.
    ///
    /// Unlisted primitives are never named at the boot seam, so their
    /// handlers, the backend code behind them, and the web-sys imports and
    /// JS glue they alone reached are all dropped by LLVM. Measured on a
    /// `view`+`text` app: 195,255 → 126,813 bytes brotli (-35%) and 236 →
    /// 163 wasm imports.
    ///
    /// Rendering a primitive the set omits panics at mount — deliberately
    /// loud, the same failure a missing third-party payload gets. Note a
    /// component library counts: `idea_ui::Button` needs `button`.
    ///
    /// Kept as an argument rather than deleted so the migration message
    /// reaches anyone with it in a script; see `build_web::build`.
    #[arg(long, value_delimiter = ',')]
    pub primitives: Option<Vec<String>>,
}

pub fn run(args: Args) -> Result<()> {
    // Removed-flag rejection runs FIRST, before the project is even
    // resolved: these errors are about the invocation, not the project,
    // and an operator porting a CI line should read "this flag is gone"
    // rather than an unrelated manifest error from whatever directory
    // the command happened to run in.
    //
    // One core: `--new-core` is a no-op, `--old-core` is a hard error.
    crate::core_mode::validate_flags(args.new_core, args.old_core)?;

    let dir = crate::framework_source::abs_project_dir(&args.dir)?;
    let manifest = parse_manifest(&dir)?;

    // Resolve which targets to build. Explicit flags win; otherwise
    // fall back to manifest. The `--aas` flag is separate from the
    // platform set — it's an extra build that happens alongside the
    // platforms (or alone if no platforms are selected).
    // `--serverless-lambda` is a server-side artifact; on its own it should
    // NOT drag in the manifest's client `targets` (a lambda build shouldn't
    // also emit a web bundle). Combining explicitly still works
    // (`--web --serverless-lambda`). ssr/ssg/runtime-server keep their existing
    // manifest-fallback so hydration can rely on the web bundle being built.
    let explicit_client = args.web
        || args.ios
        || args.android
        || args.roku
        || args.macos
        || args.terminal
        || args.linux
        || args.windows;
    let mut targets = if (args.serverless_lambda || args.remote) && !explicit_client {
        Vec::new()
    } else {
        collect_targets(&args, &manifest.app.targets)
    };
    if targets.is_empty()
        && !args.runtime_server
        && !args.ssr
        && !args.ssg
        && !args.serverless_lambda
        && !args.remote
    {
        anyhow::bail!(
            "no targets to build: pass `--web` / `--ios` / `--android` / `--roku` / `--aas` / \
             `--ssr` / `--ssg` / `--serverless-lambda`, or add `targets = [...]` to \
             `[package.metadata.idealyst.app]`"
        );
    }
    check_robot_targets(args.robot, &targets)?;
    // De-dup while preserving the order the user (or manifest) gave.
    let mut seen: std::collections::HashSet<Target> = std::collections::HashSet::new();
    targets.retain(|t| seen.insert(*t));

    let mut extras: Vec<&str> = Vec::new();
    if args.runtime_server {
        extras.push("aas host");
    }
    if args.ssr {
        extras.push("ssr binary");
    }
    if args.ssg {
        extras.push("ssg export");
    }
    if args.serverless_lambda {
        extras.push("serverless-lambda");
    }
    if args.remote {
        extras.push("remote bundles");
    }
    // `--remote` alone builds no app target (bundles are always release
    // builds, whatever `--release` says).
    if targets.is_empty() && extras == ["remote bundles"] {
        eprintln!("[build] remote bundles (release)");
    } else {
    eprintln!(
        "[build] {} targets: {}{}",
        if args.release { "release" } else { "debug" },
        targets
            .iter()
            .map(|t| t.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        if extras.is_empty() {
            String::new()
        } else {
            format!(" (+ {})", extras.join(", "))
        },
    );
    }

    // The web target's staged bundle is content-hashed; its entry shim
    // name (`<lib>.<hash>.js`) flows into the SSG export so emitted
    // pages hydrate via the fingerprinted URL.
    let mut web_entry: Option<String> = None;
    for target in &targets {
        if let Some(entry) =
            build_target(*target, &dir, &args).with_context(|| format!("build {}", target))?
        {
            web_entry = Some(entry);
        }
    }

    if args.runtime_server {
        build_runtime_server_host(&dir, &args)?;
    }

    if args.ssr {
        build_ssr_binary(&dir, &args, targets.contains(&Target::Web))?;
    }

    if args.ssg {
        build_ssg_export(
            &dir,
            &args,
            targets.contains(&Target::Web),
            web_entry.as_deref(),
        )?;
    }

    if args.serverless_lambda {
        build_serverless_lambda_target(&dir, &args)?;
    }

    if args.remote {
        build_remote_bundles(&dir, &args)?;
    }

    Ok(())
}

/// `--remote`: the app's remote-component bundles (`build_remote`).
fn build_remote_bundles(dir: &Path, args: &Args) -> Result<()> {
    let sign = build_remote::signing_key(args.sign_key.as_deref())?;
    match (&sign, &args.sign_key) {
        (Some(k), Some(f)) => eprintln!("[build] remote: signing with key {} ({})", k.public().id(), f.display()),
        (Some(k), None) => eprintln!("[build] remote: signing with key {} (${})", k.public().id(), build_remote::SIGNING_KEY_ENV),
        (None, _) => eprintln!("[build] remote: bundles are unsigned (pass --sign-key to sign them)"),
    }
    let options = build_remote::Options { out_dir: args.remote_out.clone(), sign, only: args.bundles.clone() };
    for b in build_remote::build(dir, &options)? {
        let m = &b.manifest;
        eprintln!(
            "[build] remote: {} ({} {}) → {} — {:.1} KB, sha256 {}, {}",
            m.name,
            m.package,
            m.version,
            b.wasm.display(),
            m.size as f64 / 1024.0,
            &m.sha256[..16],
            m.signed_by.as_ref().map_or("unsigned".to_string(), |k| format!("signed by {k}")),
        );
    }
    Ok(())
}

/// `--robot` only builds the bridge into a web bundle. On a build with no
/// web target it would do nothing, and a reader who meant a native app
/// with the Robot needs `idealyst run` instead, so say so rather than
/// building without it.
fn check_robot_targets(robot: bool, targets: &[Target]) -> Result<()> {
    if robot && !targets.contains(&Target::Web) {
        anyhow::bail!(
            "`idealyst build --robot` only applies to the web bundle, and this build has no web \
             target. For a native app with the Robot, use `idealyst run \
             <macos|linux|windows|terminal> --robot` (it also takes `--release`); for a phone, \
             use `idealyst dev`."
        );
    }
    Ok(())
}

fn collect_targets(args: &Args, manifest_targets: &[Target]) -> Vec<Target> {
    let mut out = Vec::new();
    if args.web {
        out.push(Target::Web);
    }
    if args.ios {
        out.push(Target::Ios);
    }
    if args.android {
        out.push(Target::Android);
    }
    if args.roku {
        out.push(Target::Roku);
    }
    if args.macos {
        out.push(Target::Macos);
    }
    if args.terminal {
        out.push(Target::Terminal);
    }
    if args.linux {
        out.push(Target::Linux);
    }
    if args.windows {
        out.push(Target::Windows);
    }
    if out.is_empty() {
        out.extend(manifest_targets.iter().copied());
    }
    out
}

/// Returns the web bundle's content-hashed entry shim name for the
/// web target (`Some("<lib>.<hash>.js")`); `None` for every other
/// target.
fn build_target(target: Target, dir: &std::path::Path, args: &Args) -> Result<Option<String>> {
    match target {
        Target::Web => return build_web(dir, args),
        Target::Ios => build_ios_target(dir, args)?,
        Target::Android => build_android_target(dir, args)?,
        Target::Roku => build_roku_target(dir, args)?,
        Target::Macos => build_macos_target(dir, args)?,
        Target::Terminal => build_terminal_target(dir, args)?,
        Target::Linux => build_linux_target(dir, args)?,
        Target::Windows => build_windows_target(dir, args)?,
    }
    Ok(None)
}

fn build_windows_target(dir: &std::path::Path, args: &Args) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_windows::build(
        dir,
        build_windows::BuildOptions {
            release: args.release,
            source,
            user_features: Vec::new(),
            arch: args.arch.as_deref().map(build_windows::Arch::parse).transpose()?,
        },
    )?;
    eprintln!("[build windows] success → {}", artifact.binary.display());
    Ok(())
}

fn build_linux_target(dir: &std::path::Path, args: &Args) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_linux::build(
        dir,
        build_linux::BuildOptions {
            release: args.release,
            mode: build_linux::BuildMode::Local,
            source,
            user_features: Vec::new(),
        },
    )?;
    eprintln!("[build linux] success → {}", artifact.binary.display());
    Ok(())
}

fn build_terminal_target(dir: &std::path::Path, args: &Args) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_terminal::build(
        dir,
        build_terminal::BuildOptions {
            release: args.release,
            mode: build_terminal::BuildMode::Local,
            source,
            user_features: Vec::new(),
        },
    )?;
    eprintln!(
        "[build terminal] success → {} ({})",
        artifact.binary.display(),
        artifact.wrapper_dir.display(),
    );
    Ok(())
}

/// The web build's reporter: plain lines on stderr, as this command has
/// always printed, plus a JSON-lines sink when `--events-file` asks.
fn build_reporter(events_file: Option<&Path>) -> Result<dev_events::Reporter> {
    let reporter = dev_events::Reporter::default();
    if let Some(path) = events_file {
        let sink = dev_events::JsonLines::file(path)
            .with_context(|| format!("cannot write the events file {}", path.display()))?;
        reporter.add_sink(std::sync::Arc::new(sink));
    }
    Ok(reporter)
}

fn build_web(dir: &std::path::Path, args: &Args) -> Result<Option<String>> {
    let source = crate::framework_source::resolve(dir)?;

    // `idealyst build --web` always stages a self-contained bundle at
    // `<project>/dist/web` (override with `--out-dir`). Each target gets
    // its own `dist/<target>` subdir so building several platforms into
    // the same project root doesn't clobber siblings, and `idealyst
    // serve` can default to `dist/web`. The bundle is what gets
    // deployed; nothing lands in the project root. (The dev loop calls
    // `build_web::build` with `bundle_out_dir: None` for the static
    // path, staging `<project>/pkg/` for the dev HTTP server.)
    let bundle_out_dir = Some(
        args.out_dir
            .clone()
            .unwrap_or_else(|| dir.join("dist").join(Target::Web.as_str())),
    );

    let reporter = build_reporter(args.events_file.as_deref())?;
    crate::memory_limit::prepare_web_pipeline(&reporter);
    let artifact = build_web::build(
        dir,
        build_web::BuildOptions {
            primitives: args.primitives.clone(),
            premint_only: args.premint_only,
            premint_report: args.premint_report,
            // `--strip-panics` is a release-only transform, so it implies
            // `--release` (panic_immediate_abort in a debug build would
            // just slow the build for no benefit).
            release: args.release || args.strip_panics,
            source: source.clone(),
            // `robot` is a wrapper-local feature → `backend-web/robot`; the
            // build/web feature filter skips forwarding it to the user crate.
            user_features: if args.robot {
                vec!["robot".to_string()]
            } else {
                Vec::new()
            },
            bundle_out_dir: bundle_out_dir.clone(),
            // A deploy bundle never advertises a dev machine's relay.
            robot_relay_url: None,
            head_script: None,
            // Not wire mode: only the full-stack dev loop stages a sidecar URL.
            runtime_server_url: None,
            gzip: args.gzip,
            // `.br` siblings ride release builds only — the deploy
            // artifact. Debug bundles skip the q11 encode (seconds of
            // build tail for a bundle nobody ships).
            brotli: writes_brotli(args),
            strip_panics: args.strip_panics,
            // Compile in hydration when SSG/SSR is also being built —
            // the emitted HTML expects the wasm to adopt it on boot.
            // Pure SPA builds drop the machinery for a smaller wasm.
            hydrate: args.ssg || args.ssr,
            // Data pruning is on for release unless `--no-data-prune`. See
            // `resolve_prune_data_min`.
            prune_dead_data_min: resolve_prune_data_min(
                args.release,
                args.data_prune,
                args.no_data_prune,
            ),
            wasm_split: !args.no_split,
            // Set only by the --local web loop when the hot-patch tier is armed.
            hot_patch: false,
            debuginfo: build_web::DebugInfo::from_cli(&args.debuginfo)?,
            dev_opt: build_web::DevOpt::from_cli(&args.dev_opt)?,
            // `--premint-only` strips the engine, so it MUST also premint —
            // otherwise the bundle has neither build-time classes nor a
            // runtime to mint them, and every styled node panics.
            premint: args.premint || args.premint_only || args.premint_report,
            // Plain lines on stderr, as this command always printed.
            reporter,
        },
    )?;
    let peaks = crate::memory_limit::format_stage_peaks(&crate::memory_limit::take_stage_peaks());
    if !peaks.is_empty() {
        eprintln!("[build web] peak RSS by stage (this process; child processes in parentheses): {peaks}");
    }
    let bundle = artifact
        .bundle_dir
        .as_deref()
        .expect("CLI always sets bundle_out_dir for --web; this Option is for the dev-loop path");
    eprintln!(
        "[build web] bundle{} → {}",
        if args.gzip { " (gzipped)" } else { "" },
        bundle.display(),
    );
    eprintln!(
        "[build web] pkg/ filenames carry the build hash — safe to serve with \
         `Cache-Control: public, max-age=31536000, immutable`; keep `*.html` at \
         `no-cache` so redeploys are picked up."
    );

    if args.gzip {
        eprintln!(
            "[build web] serve with `Content-Encoding: gzip` on every response (the bundle's \
             filenames are unchanged but their bytes are gzipped). See \
             websites/website/scripts/export-static.sh for a reference S3 upload."
        );
    }
    Ok(artifact.entry_js)
}

/// Resolve the data-prune threshold for a web build: `Some(min_bytes)` to
/// prune, `None` to keep main's data whole.
///
/// On for release, off with `--no-data-prune`, never outside release (a dev
/// build's split is an iteration aid). It was off by default for a while:
/// the walrus splitter chose what to zero from its partition graph, which
/// mis-classified data main reads through pointers and silently corrupted
/// main (fonts stopped registering, lazy routes mounted nothing). The
/// choice is now `wasm-carve`'s exact liveness, which only zeroes what no
/// path from main's code reaches. `--data-prune` is accepted and changes
/// nothing. The 24-byte floor is about size, not safety: each restored
/// symbol costs its module a segment header.
fn resolve_prune_data_min(release: bool, _data_prune: bool, no_data_prune: bool) -> Option<usize> {
    (release && !no_data_prune).then_some(24)
}

fn build_ios_target(dir: &std::path::Path, args: &Args) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_ios::build(
        dir,
        build_ios::BuildOptions {
            release: args.release,
            device: args.device,
            source,
            user_features: Vec::new(),
            gpu: false,
        },
    )?;
    eprintln!(
        "[build ios] success → {} ({})",
        artifact.staticlib.display(),
        artifact.target_triple,
    );
    Ok(())
}

fn build_android_target(dir: &std::path::Path, args: &Args) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let packaged = run_android::package(
        dir,
        &run_android::PackageOptions {
            release: args.release,
            mode: run_android::RunMode::Local,
            source,
            runtime_server_port: None,
            user_features: Vec::new(),
            robot_relay_url: None,
            env_vars: Vec::new(),
            // A distribution APK keeps Android's secure default; only the
            // `run`/`dev` APK talks to an `http://` dev server.
            cleartext: false,
            gpu: false,
        },
    )?;
    let manifest = parse_manifest(dir)?;
    let out = android_dist_apk(dir, &manifest);
    std::fs::create_dir_all(out.parent().expect("dist path has a parent"))?;
    std::fs::copy(&packaged.apk, &out)
        .with_context(|| format!("copy {} → {}", packaged.apk.display(), out.display()))?;
    eprintln!(
        "[build android] success → {} ({} {} / versionCode {})",
        out.display(),
        packaged.package,
        packaged.version_name,
        packaged.version_code,
    );
    Ok(())
}

/// Where `idealyst build --android` leaves the APK:
/// `<project>/dist/android/<name>-<version>.apk`.
pub(crate) fn android_dist_apk(dir: &Path, manifest: &build_ios::Manifest) -> PathBuf {
    dir.join("dist")
        .join(Target::Android.as_str())
        .join(format!("{}-{}.apk", manifest.name, manifest.app.version))
}

fn build_roku_target(dir: &std::path::Path, _args: &Args) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_roku::build(
        dir,
        build_roku::BuildOptions {
            output_dir: None,
            ui_json: None,
            title: None,
            source,
        },
    )?;
    eprintln!(
        "[build roku] success → {} ({} #[method] fns, {} ui commands)",
        artifact.package_dir.display(),
        artifact.method_count,
        artifact.command_count,
    );
    if artifact.command_count == 0 {
        eprintln!(
            "  ⚠ no `dist/ui.json` found — the package will install but render an empty scene"
        );
    }
    Ok(())
}

fn build_macos_target(dir: &std::path::Path, args: &Args) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_macos::build(
        dir,
        build_macos::BuildOptions {
            release: args.release,
            // `idealyst build --macos` always produces the local-mount
            // wrapper. The runtime-server variant is dev-only (no shipping use
            // case for a binary that requires a dev-server at runtime).
            mode: build_macos::BuildMode::Local,
            source,
            user_features: Vec::new(),
            // `build --macos` is a host-arch dev artifact; the universal
            // (Intel + Apple Silicon) build is `publish macos`'s job.
            universal: false,
        },
    )?;
    eprintln!("[build macos] success → {}", artifact.binary.display(),);
    Ok(())
}

fn build_ssr_binary(dir: &std::path::Path, args: &Args, web_built: bool) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_ssr::build(
        dir,
        build_ssr::BuildOptions {
            release: args.release,
            source,
            user_features: Vec::new(),
            // The server must share the wasm bundle's premint posture:
            // both sides stamp classes during hydration, and only
            // matching cfgs make them stamp the SAME ones.
            premint: args.premint || args.premint_only || args.premint_report,
            premint_only: args.premint_only,
            premint_report: args.premint_report,
        },
    )?;
    eprintln!(
        "[build ssr] success → {} (wrapper at {})",
        artifact.binary.display(),
        artifact.wrapper_dir.display(),
    );
    eprintln!(
        "  run: {} --addr 0.0.0.0:8081 --static-dir {} [--static]",
        artifact.binary.display(),
        dir.join("dist").join("web").display(),
    );
    if !web_built {
        eprintln!(
            "  ⚠ no `--web` in this build — hydration mode needs the wasm bundle at \
             `dist/web/pkg/`. Run `idealyst build --web{}` to stage it, or pass `--static` \
             to the SSR binary for the no-hydration variant.",
            if args.release { " --release" } else { "" },
        );
    }
    Ok(())
}

/// Whether this build writes `.br` siblings. One rule for the web
/// bundle and the SSG pages written after it, so a page never keeps a
/// `.br` from another build.
fn writes_brotli(args: &Args) -> bool {
    !args.no_brotli && (args.release || args.strip_panics)
}

fn build_ssg_export(
    dir: &std::path::Path,
    args: &Args,
    web_built: bool,
    web_entry: Option<&str>,
) -> Result<()> {
    // SSG reuses the SSR wrapper binary — same generator, same dep
    // graph; the wrapper's `--export <dir>` mode calls `render_all` and
    // writes per-path `index.html` files into the bundle dir.
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_ssr::build(
        dir,
        build_ssr::BuildOptions {
            release: args.release,
            source,
            user_features: Vec::new(),
            // The server must share the wasm bundle's premint posture:
            // both sides stamp classes during hydration, and only
            // matching cfgs make them stamp the SAME ones.
            premint: args.premint || args.premint_only || args.premint_report,
            premint_only: args.premint_only,
            premint_report: args.premint_report,
        },
    )?;
    let out_dir = args
        .out_dir
        .clone()
        .unwrap_or_else(|| dir.join("dist").join(Target::Web.as_str()));
    std::fs::create_dir_all(&out_dir)
        .with_context(|| format!("create SSG output dir {}", out_dir.display()))?;
    eprintln!("[build ssg] crawling navigator hierarchy → {}", out_dir.display());
    let mut cmd = std::process::Command::new(&artifact.binary);
    cmd.arg("--export").arg(&out_dir);
    if args.ssg_static {
        cmd.arg("--static");
    } else {
        // Point the emitted pages' hydration script at the
        // content-hashed entry shim. Entry from this run's web build
        // when `--web` was included; otherwise from the pkg/ a prior
        // `idealyst build --web` staged into the same out dir. Without
        // a hashed bundle (nothing staged yet), the wrapper's unhashed
        // default stands and the warning below fires.
        let entry = web_entry.map(str::to_string).or_else(|| {
            build_web::find_hashed_entry(&out_dir.join("pkg"), &parse_manifest(dir).ok()?.lib_name)
        });
        if let Some(entry) = entry {
            cmd.arg("--bundle").arg(format!("/pkg/{entry}"));
        }
    }
    let status = cmd
        .status()
        .with_context(|| format!("spawn SSG wrapper {}", artifact.binary.display()))?;
    if !status.success() {
        anyhow::bail!("SSG export failed (wrapper exit {})", status);
    }
    // The export rewrote `index.html` and wrote every other page after
    // the web stage compressed the bundle, so the pages' precompressed
    // forms are stale or missing. Redo them under the web build's own
    // rules: `.br` on release, gzip in place with `--gzip`.
    let pages = build_web::precompress_pages(&out_dir, writes_brotli(args), args.gzip)
        .with_context(|| format!("precompress the SSG pages in {}", out_dir.display()))?;
    if writes_brotli(args) || args.gzip {
        eprintln!("[build ssg] precompressed {pages} page(s)");
    }
    if !web_built && !args.ssg_static {
        eprintln!(
            "  ⚠ no `--web` in this build — emitted pages reference the wasm bundle for \
             hydration but it isn't staged in this run. Run `idealyst build --web{}` to stage \
             it, or re-run with `--ssg-static` for a no-hydration pure-static export.",
            if args.release { " --release" } else { "" },
        );
    }
    Ok(())
}

fn build_serverless_lambda_target(dir: &std::path::Path, args: &Args) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let arch = build_serverless_lambda::Arch::parse(args.arch.as_deref())?;
    let artifact = build_serverless_lambda::build(
        dir,
        build_serverless_lambda::BuildOptions {
            release: args.release,
            arch,
            source,
            user_features: Vec::new(),
        },
    )?;
    eprintln!(
        "[build serverless-lambda] success ({}) → {}",
        arch.as_str(),
        artifact.bootstrap.display(),
    );
    eprintln!(
        "  staged deploy/test context → {}",
        artifact.deploy_dir.display(),
    );
    eprintln!(
        "  local (real image via RIE): docker build --platform {plat} -t {name} {dir} && \
         docker run --rm --platform {plat} -p 9000:8080 {name}",
        plat = if matches!(arch, build_serverless_lambda::Arch::Arm64) {
            "linux/arm64"
        } else {
            "linux/amd64"
        },
        name = "idealyst-lambda",
        dir = artifact.deploy_dir.display(),
    );
    eprintln!("  deploy: cargo lambda deploy (see docs/serverless.md)");
    Ok(())
}

fn build_runtime_server_host(dir: &std::path::Path, args: &Args) -> Result<()> {
    let source = crate::framework_source::resolve(dir)?;
    let artifact = build_runtime_server::build(
        dir,
        build_runtime_server::BuildOptions {
            release: args.release,
            source,
            app_features: Vec::new(),
        },
    )?;
    eprintln!(
        "[build aas] success → {} (wrapper at {})",
        artifact.host_binary.display(),
        artifact.wrapper_dir.display(),
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{build_reporter, check_robot_targets, resolve_prune_data_min};
    use build_ios::Target;

    /// Regression (#465): `build --macos --robot` built a macOS app without
    /// the Robot and said nothing; it must point at `idealyst run --robot`.
    #[test]
    fn regression_build_robot_without_web_points_to_run() {
        let err = check_robot_targets(true, &[Target::Macos]).unwrap_err().to_string();
        assert!(err.contains("idealyst run"), "{err}");
        assert!(check_robot_targets(true, &[Target::Web, Target::Macos]).is_ok());
        assert!(check_robot_targets(false, &[Target::Macos]).is_ok());
    }

    /// `--events-file` receives every event the web pipeline reports, one
    /// JSON envelope per line, including a diagnostic's location fields —
    /// the contract a tool driving `idealyst build` (the fiddle's compile
    /// server) reads errors through.
    #[test]
    fn events_file_receives_diagnostics_as_json_lines() {
        let dir = std::env::temp_dir().join(format!("idealyst-build-events-{}", std::process::id()));
        let path = dir.join("events.jsonl");
        let reporter = build_reporter(Some(&path)).expect("events file opens");
        reporter.emit(dev_events::DevEvent::Diagnostic {
            target: "web".into(),
            diagnostic: dev_events::Diagnostic {
            level: "error".into(),
            message: "cannot find value `x` in this scope".into(),
            code: Some("E0425".into()),
            file: Some("src/app.rs".into()),
            line: Some(7),
            column: Some(13),
            package: None,
            rendered: "error[E0425]: cannot find value `x` in this scope".into(),
            ansi: None,
            },
        });
        let text = std::fs::read_to_string(&path).expect("events file written");
        let _ = std::fs::remove_dir_all(&dir);
        let line = text.lines().next().expect("one event line");
        let v: serde_json::Value = serde_json::from_str(line).expect("a JSON object");
        assert_eq!(v.get("type").and_then(|t| t.as_str()), Some("diagnostic"));
        assert_eq!(v.pointer("/diagnostic/file").and_then(|f| f.as_str()), Some("src/app.rs"));
        assert_eq!(v.pointer("/diagnostic/line").and_then(|l| l.as_u64()), Some(7));
    }

    /// Pruning is on for release builds and `--no-data-prune` turns it
    /// off. It was off by default while the splitter's choice of what to
    /// zero was a guess from its partition (it corrupted main by zeroing
    /// data main reads through pointers); `wasm-carve` computes it exactly,
    /// and its tests hold that
    /// (`a_pointer_main_holds_keeps_its_data_and_takes_the_function_back`,
    /// `main_keeps_data_it_reaches_only_through_data`).
    #[test]
    fn data_prune_is_on_for_release_unless_opted_out() {
        assert_eq!(resolve_prune_data_min(true, false, false), Some(24));
        assert_eq!(resolve_prune_data_min(true, true, false), Some(24), "--data-prune is a no-op");
        assert_eq!(resolve_prune_data_min(true, false, true), None);
        assert_eq!(resolve_prune_data_min(true, true, true), None, "opting out wins");
        assert_eq!(resolve_prune_data_min(false, false, false), None, "never outside release");
    }
}
