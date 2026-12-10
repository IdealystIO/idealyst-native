//! iOS build orchestration for `idealyst build ios`.
//!
//! The user's app crate is intentionally platform-agnostic — it just
//! exposes `pub fn app() -> Element`. iOS needs (a) a `staticlib`
//! crate-type producing a `.a`, (b) a C-callable `ios_main` entry
//! point, and (c) the chain of iOS deps (`backend-ios-mobile`, `objc2*`).
//! Putting all of that in the user's crate would defeat the
//! platform-agnostic principle, so instead the CLI **generates** a
//! tiny staticlib wrapper at:
//!
//! ```text
//! <workspace>/target/idealyst/<project>/ios/wrapper/
//! ```
//!
//! The wrapper depends on the user's crate (path dep) and on the
//! framework's iOS bits, and its `lib.rs` is the iOS entry-point
//! boilerplate — identical for every project, modulo the
//! `<project>::app()` call site.
//!
//! Regenerated on every build (the wrapper is just a build artifact;
//! `idealyst scaffold ios` will eventually materialize it into the
//! repo if you want to take ownership) — but written only when its
//! content changes, with its `Cargo.lock` seeded from the app's
//! ([`wrapper_lock`]), and built into a private target dir that is
//! pruned to the current dev + non-dev builds afterwards
//! ([`target_gc`]). `docs/registry.md` "Generated wrappers".
//!
//! ## Why the manifest + source helpers are public
//!
//! Sibling crates — `run-ios`, `build-android`, `build-runtime-server`,
//! `build-roku` — reuse [`parse_manifest`] and the
//! [`source::FrameworkSource`] resolver so they don't re-parse the
//! same Cargo.toml twice or reimplement workspace-vs-git discovery.
//! The shared pieces live here because this crate already owns the
//! wrapper-generation contract that depends on them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use serde::Deserialize;

/// Which registration hooks an app exports — the SSR and sidecar wrappers'
/// fallback to an app's pre-one-hook seams. See the module docs.
pub mod app_hooks;
/// Copying the app crate's `assets/` into each platform's output (`asset!`).
pub mod android_app;
/// The `idealyst::boot` call a generated desktop or terminal wrapper makes,
/// and the terminal `cell_size` rule it shares with `idealyst::entry!`.
pub mod facade_boot;
/// The machine-wide list of target dirs the CLI builds into, and the
/// age and size-budget eviction over it.
pub mod build_dirs;
pub mod app_assets;
pub mod capabilities;
pub mod links;
pub mod nfc_app;
/// Building an SDK-declared package (a plug-in, an extension, a DLL) as a
/// product of its own for the app's target.
pub mod sdk_products;
pub mod source;
pub mod splash;
/// Pruning of the target dirs the CLI builds into: every build records
/// its units and a prune removes what no recorded variant uses; recency
/// only where no record can exist. Cargo-lock-aware. See the module docs.
pub mod target_gc;
/// A hermetic offline cargo world for wrapper lock tests (vendored
/// registry, stub framework checkout). Test support for the sibling build
/// crates; not part of the CLI.
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
pub mod web_html;
/// `write_if_changed` + seeding a wrapper's lock from the app's.
pub mod wrapper_lock;
/// Carrying the app workspace's debug-info and incremental profile
/// settings into a generated wrapper's manifest.
pub mod wrapper_profile;

pub use source::{
    isolated_target, registry_config_block, remap_path_flags, require_workspace_root,
    session_isolation, set_session_isolation, validate_isolation_key, FrameworkSource,
    FrameworkVersions, GitDefaults, GitRef, RegistryDefaults, REGISTRY_NAME,
};
pub use splash::{SplashConfig, SplashLook};
pub use web_html::{font_preload_tags, inject_into_head};
pub use wrapper_lock::{record_resolved_lock, seed_wrapper_lockfile, write_if_changed, LockSeed};
pub use wrapper_profile::with_app_profiles;

#[derive(Clone, Debug)]
pub struct BuildOptions {
    /// Build in release mode (`--release`). Default: debug.
    pub release: bool,
    /// Target a physical device (`aarch64-apple-ios`) instead of the
    /// host-arch simulator (default).
    pub device: bool,
    /// Where the wrapper Cargo.toml should source framework crates
    /// from. The CLI constructs this with `FrameworkSource::detect`
    /// before invoking `build()`.
    pub source: FrameworkSource,
    /// Cargo features to enable on the cargo invocation. Forwarded
    /// as `--features <list>`. Used by `idealyst dev` to pass `dev`
    /// (→ `runtime-core/dev` + `runtime-shared/robot`) so the Robot
    /// bridge auto-starts; left empty for plain `idealyst build`.
    pub user_features: Vec<String>,
    /// Draw the whole app with the GPU renderer (`host-ios-gpu` +
    /// `render-wgpu`) instead of UIKit widgets: `--ios --gpu`. Same Swift
    /// host and entry points; the wrapper mounts through
    /// `host_ios_gpu::run_in_view`. Built in its own wrapper directory, so
    /// the two never share a build cache.
    pub gpu: bool,
}

#[derive(Debug)]
pub struct BuildArtifact {
    /// Path to the produced `lib<project>_ios_wrapper.a`.
    pub staticlib: PathBuf,
    /// The rustc target triple the staticlib was built for.
    pub target_triple: &'static str,
    /// Path to the generated wrapper crate. Useful for debugging and
    /// for the eventual `scaffold ios` command to copy from.
    pub wrapper_dir: PathBuf,
}

/// Parsed view of the user project's `Cargo.toml`, including the
/// `[package.metadata.idealyst]` block. All call sites in this crate
/// and in `run-ios` route through this struct so the schema lives in
/// one place.
#[derive(Debug, Clone)]
pub struct Manifest {
    /// Cargo package name (e.g. `docs`). Used to name the wrapper
    /// crate and as the path-dep key in the wrapper's Cargo.toml.
    pub name: String,
    /// Cargo lib name (defaults to package name with `-` → `_`).
    /// Used to compute the produced staticlib filename, and as the
    /// Rust identifier the wrapper imports `app()` from.
    pub lib_name: String,
    /// Idealyst app config from `[package.metadata.idealyst.app]`.
    pub app: AppMetadata,
}

#[derive(Debug, Clone)]
pub struct AppMetadata {
    /// Human-facing app name (e.g. `"Idealyst Docs"`). May contain
    /// spaces. Falls back to title-cased `package.name`.
    pub name: String,
    /// Reverse-DNS bundle identifier (e.g.
    /// `"io.idealyst.docs"`). Required by every platform
    /// except Roku (which has no equivalent), so we keep it as
    /// `Option<String>` and let each platform's build/run path
    /// validate at point of use via [`AppMetadata::require_bundle_id`].
    /// This way a Roku-only project with no `bundle_id` still
    /// flows through `idealyst build --roku` without a misleading
    /// "iOS error" surfacing at CLI parse time.
    pub bundle_id: Option<String>,
    /// User-visible version string (→ `CFBundleShortVersionString`).
    /// Falls back to `"0.0.1"`.
    pub version: String,
    /// Build number (→ `CFBundleVersion`). App Store Connect requires
    /// this to be unique and monotonically increasing across uploads of
    /// the same `version`; the dev/sim paths don't care, so it defaults
    /// to `"1"`. Set in TOML as
    /// `[package.metadata.idealyst.app].build_number`, or override per
    /// upload via `idealyst publish ios --build-number`.
    pub build_number: String,
    /// The native launch screen from
    /// `[package.metadata.idealyst.app.splash]` (see [`splash`]). `None`
    /// when the block is absent: iOS shows its default blank launch
    /// screen and Android its default launch window.
    pub splash: Option<SplashConfig>,
    /// Platforms this project ships on. Drives the default behavior
    /// of `idealyst dev` and `idealyst build` when no platform flag
    /// is passed: every target listed here is launched / built.
    /// Empty when the user didn't declare any; the CLI errors out
    /// in that case unless an explicit platform flag was given.
    pub targets: Vec<Target>,
    /// Optional cargo bin name to run as the project's server.
    /// When set, `idealyst dev --web` builds the user's wasm bundle
    /// into `pkg/` and then `cargo run`s this bin with
    /// `--features server` instead of launching `dev-http`'s static
    /// server — the user's bin is expected to serve both `/_srv/*`
    /// and the static assets at `/` itself (the `server` SDK's
    /// `router()` composed with a `ServeDir`). Set in TOML as:
    /// ```toml
    /// [package.metadata.idealyst.app]
    /// server_bin = "server"
    /// ```
    /// Leave unset for client-only projects.
    ///
    /// For non-trivial full-stack apps the server is usually a
    /// *standalone* workspace (so enabling its `--features server`
    /// deps can't leak into the client build via Cargo
    /// feature-unification) — declare [`server_manifest`] instead, and
    /// optionally keep `server_bin` to name which bin in that manifest
    /// to run.
    ///
    /// [`server_manifest`]: AppMetadata::server_manifest
    pub server_bin: Option<String>,
    /// Optional path to a *standalone* server workspace's `Cargo.toml`,
    /// relative to this app crate's directory. When set, `idealyst run
    /// server` builds the web bundle into `dist/web` and then
    /// `cargo run --manifest-path <server_manifest>` (adding `--bin
    /// <server_bin>` when that's also set) — instead of the in-crate
    /// `cargo run -p <pkg> --features server` path that [`server_bin`]
    /// alone selects.
    ///
    /// This is the recommended shape for real full-stack apps: the
    /// server lives in its own `[workspace]` so its server-only deps
    /// (axum/sqlx/the `server` feature) never feature-unify into the
    /// client/wasm build. Set in TOML as:
    /// ```toml
    /// [package.metadata.idealyst.app]
    /// server_manifest = "../../server/Cargo.toml"
    /// server_bin       = "server"   # optional: names the bin to run
    /// ```
    ///
    /// [`server_bin`]: AppMetadata::server_bin
    pub server_manifest: Option<String>,
    /// Port the project's server binds in dev / `run server`, unless the
    /// CLI is given an explicit override (`idealyst dev --port`,
    /// `idealyst run server --port`), which wins. The CLI
    /// passes the resolved value through as the `PORT` env var when it
    /// spawns the server,
    /// and advertises `http://<host>:<port>` to every client it launches
    /// (web via a `window.IDEALYST_SERVER_URL` global, native via the
    /// `IDEALYST_SERVER_URL` env var) so the app's `server::configure`
    /// can point at the dev backend without hardcoding the port. Defaults
    /// to `3000`. Set in TOML as:
    /// ```toml
    /// [package.metadata.idealyst.app]
    /// server_port = 3000
    /// ```
    pub server_port: u16,
    /// In-crate worker binary — the `jobs` SDK's queue drainer, analogous to
    /// [`server_bin`]. `worker_bin = "worker"` runs `cargo run -p <pkg> --bin
    /// worker --features server`. `idealyst worker` runs it standalone, and
    /// `idealyst dev` auto-spawns it alongside the server when a shared queue
    /// backend is configured (see the `[jobs]` block in `dev.toml`).
    ///
    /// [`server_bin`]: AppMetadata::server_bin
    pub worker_bin: Option<String>,
    /// Standalone-workspace worker manifest, analogous to [`server_manifest`].
    /// When set, the worker runs via `cargo run --manifest-path <worker_manifest>`
    /// (adding `--bin <worker_bin>` when that's also set).
    ///
    /// [`server_manifest`]: AppMetadata::server_manifest
    pub worker_manifest: Option<String>,
    /// Web-target-specific knobs. Always present — empty defaults if
    /// the user didn't declare a `[package.metadata.idealyst.app.web]`
    /// block.
    pub web: WebMetadata,
    /// macOS-target-specific knobs. Always present — defaults if the
    /// user didn't declare a `[package.metadata.idealyst.app.macos]`
    /// block. Drives `idealyst publish macos` (App Store category,
    /// minimum-OS, copyright).
    pub macos: MacosMetadata,
    /// User-facing reason strings for capabilities, keyed by capability
    /// name, from `[package.metadata.idealyst.app.permissions]`:
    /// ```toml
    /// [package.metadata.idealyst.app.permissions]
    /// microphone = "Record voice notes"
    /// ```
    /// The *requirement* (which permission) comes from an SDK's
    /// `capabilities` declaration; this map supplies the *justification*
    /// the OS prompt shows. A capability with no entry here gets a
    /// generic default and a build-time warning. See
    /// [`capabilities`](crate::capabilities).
    pub permissions: std::collections::BTreeMap<String, String>,
    /// Inbound links the app declares — custom URL schemes and
    /// universal / App Link domains — from
    /// `[package.metadata.idealyst.app.links]`. Drives the Info.plist URL
    /// types, the associated-domains entitlement, the Android intent
    /// filters and the web build's `.well-known` files. See [`links`].
    pub links: links::LinksMetadata,
    /// Android-only app knobs — versionCode, the kiosk attributes on the
    /// main activity, release signing — from
    /// `[package.metadata.idealyst.app.android]`. See [`android_app`].
    pub android: android_app::AndroidAppMetadata,
    /// Core NFC tag lists — ISO 7816 application ids and FeliCa system
    /// codes the iOS Info.plist declares — from
    /// `[package.metadata.idealyst.app.nfc]`. See [`nfc_app`].
    pub nfc: nfc_app::NfcAppMetadata,
}

/// macOS-target-specific config from `[package.metadata.idealyst.app.macos]`.
///
/// Used by `idealyst publish macos`. Distribution to the Mac App Store
/// requires a `category`; the other fields refine the bundle's Info.plist.
/// ```toml
/// [package.metadata.idealyst.app.macos]
/// category = "public.app-category.productivity"  # LSApplicationCategoryType
/// min_version = "12.0"                            # LSMinimumSystemVersion
/// copyright = "© 2026 Acme, Inc."                # NSHumanReadableCopyright
/// ```
#[derive(Debug, Clone)]
pub struct MacosMetadata {
    /// `LSApplicationCategoryType` (an `public.app-category.*` UTI). The
    /// Mac App Store **requires** it — `publish macos --app-store` errors
    /// when it's unset. Optional otherwise (dev/Developer-ID builds).
    pub category: Option<String>,
    /// `LSMinimumSystemVersion`. Defaults to `"11.0"` (Big Sur) — the
    /// floor `backend-macos` targets.
    pub min_version: String,
    /// `NSHumanReadableCopyright`, shown in the About panel. Optional.
    pub copyright: Option<String>,
}

impl Default for MacosMetadata {
    fn default() -> Self {
        Self {
            category: None,
            min_version: "11.0".to_string(),
            copyright: None,
        }
    }
}

/// Web-target-specific config from `[package.metadata.idealyst.app.web]`.
///
/// Lives under `app.web` (not at the top level) so this is the place
/// every future web-only knob lands — keeps the namespace tidy and the
/// non-web `AppMetadata` fields focused on cross-platform identity.
#[derive(Debug, Clone, Default)]
pub struct WebMetadata {
    /// Project-relative paths to font files that should ship as
    /// `<link rel="preload" as="font" crossorigin>` tags in the
    /// staged `index.html`. Declared in TOML as:
    /// ```toml
    /// [package.metadata.idealyst.app.web]
    /// preload_fonts = ["fonts/Inter-Regular.ttf", "fonts/Inter-Bold.ttf"]
    /// ```
    /// Why declarative rather than auto-discovered: the framework
    /// stays out of the "which fonts matter for first paint" question
    /// — only the project author knows which weights / styles are
    /// above-the-fold. Preloading every face the project ships costs
    /// bandwidth for files the page may never reference; preloading
    /// nothing leaves the runtime `@font-face` injection as the only
    /// signal to the browser and the font fetch only starts AFTER wasm
    /// boots. This list is the seam in between.
    ///
    /// Paths are resolved relative to the project root; the build /
    /// dev paths prefix them with `/` to form the URL. Leave empty to
    /// preload nothing (the default — keeps existing projects on
    /// today's behavior).
    pub preload_fonts: Vec<String>,

    /// Explicit allowlist of project-root entries (files or folders)
    /// that should be staged into the served web bundle. Declared as:
    /// ```toml
    /// [package.metadata.idealyst.app.web]
    /// assets = ["assets", "public", "fonts", "robots.txt"]
    /// ```
    /// When NON-EMPTY this is the *only* set that ships (plus the
    /// always-needed `index.html` and the build-emitted `pkg/` + icon
    /// files) — an explicit-is-safe model that guarantees internal docs
    /// (`FEEDBACK.md`, `design-files/`, `dev.toml`, …) can never leak
    /// into production no matter what lands in the project root.
    ///
    /// When EMPTY (the default) only the conventional web folders ship
    /// (`build_web::FALLBACK_WEB_DIRS`: `assets/`, `public/`, `static/`,
    /// `fonts/`, `images/`, …) plus top-level files of a web type; any
    /// other folder stays out and the build names it. Set the list to
    /// ship another folder or to lock the bundle to a known surface.
    pub assets: Vec<String>,

    /// EXTERNAL directories (outside this app crate) to stage into the
    /// served bundle — each copied in under its own final path component.
    /// Declared as:
    /// ```toml
    /// [package.metadata.idealyst.app.web]
    /// font_dirs = ["../whiteboard/fonts"]
    /// ```
    /// The motivating case: a reusable component LIBRARY declares a
    /// typeface (its `face!` `include_bytes!`s the bytes for native), and
    /// a consuming app needs those same font FILES served on web (the web
    /// backend links `@font-face` to `/fonts/<name>`). The library owns
    /// the files (so it stays self-contained), and the app points here to
    /// stage them — no per-app copy, no symlink. Paths are resolved
    /// relative to the app crate and MAY contain `..` (unlike `assets`,
    /// which is the in-crate allowlist). Each dir is copied to
    /// `<bundle>/<dir-final-name>/` (so `../whiteboard/fonts` →
    /// `<bundle>/fonts/`, matching the `/fonts/...` `@font-face` URLs).
    pub font_dirs: Vec<String>,

    /// Who registers the service worker the build composes from the
    /// dependency graph's `[package.metadata.idealyst.web] service_worker`
    /// handlers (`build-web`'s `service_worker` module): `"auto"` (the
    /// default — the page registers `idealyst-sw.js` at boot) or
    /// `"import"` (the app ships its own worker, which calls
    /// `importScripts("idealyst-sw.js")`). Validated by the web build.
    pub service_worker_registration: Option<String>,
}

impl AppMetadata {
    /// Borrow `bundle_id` or surface a helpful error pointing at
    /// the missing field. Called by every platform that needs the
    /// bundle id — iOS, Android, runtime-server, the Robot bridge's app
    /// registration — so the diagnostic lands at the right time (when that
    /// platform was actually selected) instead of upfront in the
    /// shared CLI parser.
    pub fn require_bundle_id(&self) -> anyhow::Result<&str> {
        self.bundle_id
            .as_deref()
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "missing `[package.metadata.idealyst.app].bundle_id` — \
                     this platform needs a reverse-DNS bundle identifier \
                     (e.g. \"com.example.myapp\"). Roku builds don't need it; \
                     iOS / Android / runtime-server / dev do."
                )
            })
    }
}

/// Supported platform targets. Used both as the parsed form of the
/// `targets` field in `[package.metadata.idealyst.app]` and as the
/// switch the CLI's `dev` / `build` commands use to pick a
/// platform-specific code path. Variants are added here as backends
/// land — `Roku` is on the list because the framework already has
/// a `backend-roku` crate, even if the dev-loop story isn't wired.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Target {
    Web,
    Ios,
    Android,
    Roku,
    /// Native macOS app via `backend-macos` + `host-appkit`. Builds a
    /// real `.app` bundle (eventually) — for now produces a binary
    /// the user can launch directly.
    Macos,
    /// TTY app via `backend-terminal` + `host-terminal`. Foreground
    /// crossterm grid in the current shell.
    Terminal,
    /// Native Linux app via `backend-linux` (GTK4) + `host-gtk`. Uses
    /// real GTK widgets in a `gtk::ApplicationWindow`.
    Linux,
    /// Native Windows app via `backend-windows` (Win32) + `host-win32`.
    /// Uses raw HWND child controls under a top-level window.
    Windows,
}

impl Target {
    /// Parse one of `web | ios | android | roku | macos | terminal | linux | windows`
    /// (case-insensitive) from the `targets = [...]` array. Anything
    /// else is an error rather than a silent skip — typos in the
    /// manifest should be noisy.
    pub fn from_str(s: &str) -> Result<Self> {
        match s.to_ascii_lowercase().as_str() {
            "web" => Ok(Target::Web),
            "ios" => Ok(Target::Ios),
            "android" => Ok(Target::Android),
            "roku" => Ok(Target::Roku),
            "macos" => Ok(Target::Macos),
            "terminal" => Ok(Target::Terminal),
            "linux" => Ok(Target::Linux),
            "windows" => Ok(Target::Windows),
            other => anyhow::bail!(
                "unknown target {:?}; expected one of: web, ios, android, roku, macos, terminal, linux, windows",
                other
            ),
        }
    }

    /// Stable string form, used by the CLI when echoing what it's
    /// launching ("[dev] launching web…").
    pub fn as_str(&self) -> &'static str {
        match self {
            Target::Web => "web",
            Target::Ios => "ios",
            Target::Android => "android",
            Target::Roku => "roku",
            Target::Macos => "macos",
            Target::Terminal => "terminal",
            Target::Linux => "linux",
            Target::Windows => "windows",
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Build the user's project at `project_dir` for iOS. Returns the
/// produced `.a` and metadata about how it was built.
pub fn build(project_dir: &Path, opts: BuildOptions) -> Result<BuildArtifact> {
    let project_dir = fs::canonicalize(project_dir)
        .with_context(|| format!("resolve project dir {}", project_dir.display()))?;
    let manifest = parse_manifest(&project_dir)?;

    let wrapper_dir = opts
        .source
        .wrapper_root(&project_dir)
        .join(&manifest.name)
        .join(if opts.gpu { "ios-gpu/wrapper" } else { "ios/wrapper" });
    generate_wrapper(&wrapper_dir, &project_dir, &opts.source, &manifest, opts.gpu)?;

    let target = pick_target(opts.device);
    let target_dir = wrapper_target_dir(&wrapper_dir);
    cargo_build(
        &wrapper_dir,
        &target_gc::BuildSpec::wrapper(&target_dir, Some(target), opts.release, &opts.user_features),
        &opts.user_features,
    )?;

    let profile = if opts.release { "release" } else { "debug" };
    let staticlib_name = format!("lib{}_ios_wrapper.a", manifest.lib_name);
    let staticlib = target_dir
        .join(target)
        .join(profile)
        .join(staticlib_name);

    if !staticlib.is_file() {
        anyhow::bail!(
            "cargo build reported success but staticlib was not produced at {}",
            staticlib.display(),
        );
    }

    Ok(BuildArtifact {
        staticlib,
        target_triple: target,
        wrapper_dir,
    })
}

/// Pick the rustc target triple for an iOS build. `device = true`
/// always targets physical devices; otherwise we pick the matching
/// simulator target for the host arch (arm64 sim on Apple Silicon,
/// x86_64 sim on Intel).
pub fn pick_target(device: bool) -> &'static str {
    if device {
        "aarch64-apple-ios"
    } else if cfg!(target_arch = "aarch64") {
        "aarch64-apple-ios-sim"
    } else {
        "x86_64-apple-ios"
    }
}

// ---------------------------------------------------------------------------
// Manifest parsing
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
struct RawManifest {
    package: RawPackage,
    #[serde(default)]
    lib: Option<RawLib>,
}

#[derive(Deserialize)]
struct RawPackage {
    name: String,
    #[serde(default)]
    metadata: RawMetadata,
}

#[derive(Default, Deserialize)]
struct RawMetadata {
    #[serde(default)]
    idealyst: Option<RawIdealystMetadata>,
}

#[derive(Default, Deserialize)]
struct RawIdealystMetadata {
    #[serde(default)]
    app: Option<RawAppMetadata>,
}

#[derive(Default, Deserialize)]
struct RawAppMetadata {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    bundle_id: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    build_number: Option<String>,
    #[serde(default)]
    splash: Option<splash::RawSplashConfig>,
    #[serde(default)]
    targets: Option<Vec<String>>,
    #[serde(default)]
    server_bin: Option<String>,
    #[serde(default)]
    server_manifest: Option<String>,
    #[serde(default)]
    server_port: Option<u16>,
    #[serde(default)]
    worker_bin: Option<String>,
    #[serde(default)]
    worker_manifest: Option<String>,
    #[serde(default)]
    web: Option<RawWebMetadata>,
    #[serde(default)]
    macos: Option<RawMacosMetadata>,
    #[serde(default)]
    permissions: Option<std::collections::BTreeMap<String, String>>,
    #[serde(default)]
    links: Option<links::RawLinksMetadata>,
    #[serde(default)]
    android: Option<android_app::RawAndroidAppMetadata>,
    #[serde(default)]
    nfc: Option<nfc_app::RawNfcAppMetadata>,
}

#[derive(Default, Deserialize)]
struct RawMacosMetadata {
    #[serde(default)]
    category: Option<String>,
    #[serde(default)]
    min_version: Option<String>,
    #[serde(default)]
    copyright: Option<String>,
}

#[derive(Default, Deserialize)]
struct RawWebMetadata {
    #[serde(default)]
    preload_fonts: Option<Vec<String>>,
    #[serde(default)]
    assets: Option<Vec<String>>,
    #[serde(default)]
    font_dirs: Option<Vec<String>>,
    #[serde(default)]
    service_worker_registration: Option<String>,
}

#[derive(Deserialize)]
struct RawLib {
    name: Option<String>,
}

/// Read `<project_dir>/Cargo.toml` and pull out the bits we care
/// about. Public so sibling crates can reuse the same parse instead
/// of re-doing it.
pub fn parse_manifest(project_dir: &Path) -> Result<Manifest> {
    let path = project_dir.join("Cargo.toml");
    let raw = fs::read_to_string(&path)
        .with_context(|| format!("read {}", path.display()))?;
    // Distinguish "you pointed me at a workspace root" from a real
    // malformed manifest. serde's bare `missing field \`package\`` is
    // cryptic, and the more common cause
    // (running `idealyst dev` from the repo root without naming a
    // project) deserves a hint.
    if let Ok(raw_value) = toml::from_str::<toml::Value>(&raw) {
        let has_workspace = raw_value.get("workspace").is_some();
        let has_package = raw_value.get("package").is_some();
        if has_workspace && !has_package {
            anyhow::bail!(
                "{} is a workspace root, not an idealyst project. Pass a project \
                 directory (e.g. `idealyst dev --terminal examples/welcome`), or \
                 `cd` into one before invoking the CLI",
                path.display(),
            );
        }
    }
    let parsed: RawManifest = toml::from_str(&raw)
        .with_context(|| format!("parse {}", path.display()))?;
    let name = parsed.package.name.clone();
    let lib_name = parsed
        .lib
        .as_ref()
        .and_then(|l| l.name.clone())
        .unwrap_or_else(|| name.replace('-', "_"));

    let idealyst_raw = parsed.package.metadata.idealyst.unwrap_or_default();
    let app_raw = idealyst_raw.app.unwrap_or_default();
    // bundle_id is read but not validated here — platforms that
    // need it (iOS, Android, runtime-server, dev) call
    // `manifest.app.require_bundle_id()` so the error is platform-
    // specific and only fires when that platform is selected. Roku
    // builds don't need it at all.
    let bundle_id = app_raw.bundle_id.clone();
    let app_name = app_raw.name.unwrap_or_else(|| title_case(&name));
    let splash = app_raw
        .splash
        .map(|raw| SplashConfig::from_raw(raw, project_dir))
        .transpose()
        .with_context(|| {
            format!("{}: invalid `[package.metadata.idealyst.app.splash]`", path.display())
        })?
        .flatten();
    // Parse target strings into the typed enum. Empty when the
    // user didn't declare any — the CLI flags the missing
    // declaration when the user runs `idealyst dev` / `build`
    // without an explicit platform.
    let targets = match app_raw.targets {
        Some(list) => list
            .iter()
            .map(|s| Target::from_str(s))
            .collect::<Result<Vec<_>>>()
            .with_context(|| {
                format!(
                    "{}: invalid value in `[package.metadata.idealyst.app].targets`",
                    path.display(),
                )
            })?,
        None => Vec::new(),
    };

    let raw_web = app_raw.web.unwrap_or_default();
    let web = WebMetadata {
        preload_fonts: raw_web.preload_fonts.unwrap_or_default(),
        assets: raw_web.assets.unwrap_or_default(),
        font_dirs: raw_web.font_dirs.unwrap_or_default(),
        service_worker_registration: raw_web.service_worker_registration,
    };

    let raw_macos = app_raw.macos.unwrap_or_default();
    let macos = MacosMetadata {
        category: raw_macos.category,
        min_version: raw_macos
            .min_version
            .unwrap_or_else(|| MacosMetadata::default().min_version),
        copyright: raw_macos.copyright,
    };

    let app = AppMetadata {
        name: app_name,
        bundle_id,
        version: app_raw.version.unwrap_or_else(|| "0.0.1".to_string()),
        build_number: app_raw.build_number.unwrap_or_else(|| "1".to_string()),
        splash,
        targets,
        server_bin: app_raw.server_bin,
        server_manifest: app_raw.server_manifest,
        server_port: app_raw.server_port.unwrap_or(3000),
        worker_bin: app_raw.worker_bin,
        worker_manifest: app_raw.worker_manifest,
        web,
        macos,
        permissions: app_raw.permissions.unwrap_or_default(),
        links: links::LinksMetadata::from_raw(app_raw.links.unwrap_or_default())?,
        android: android_app::AndroidAppMetadata::from_raw(app_raw.android.unwrap_or_default())
            .with_context(|| format!("{}", path.display()))?,
        nfc: nfc_app::NfcAppMetadata::from_raw(app_raw.nfc.unwrap_or_default())
            .with_context(|| format!("{}", path.display()))?,
    };

    Ok(Manifest {
        name,
        lib_name,
        app,
    })
}

fn title_case(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Wrapper generation
// ---------------------------------------------------------------------------

/// Write the ephemeral wrapper crate to `wrapper_dir`. Idempotent —
/// overwrites whatever was there. Public so sibling crates can drive
/// the same wrapper without going through the full `build()`. `gpu`
/// mounts the app on the GPU renderer ([`BuildOptions::gpu`]).
pub fn generate_wrapper(
    wrapper_dir: &Path,
    project_dir: &Path,
    source: &FrameworkSource,
    manifest: &Manifest,
    gpu: bool,
) -> Result<()> {
    fs::create_dir_all(wrapper_dir.join("src"))
        .with_context(|| format!("create {}", wrapper_dir.display()))?;

    let wrapper_name = wrapper_package_name(manifest);
    // `runtime-core` + `runtime-shared` are DIRECT deps so the dev
    // build's `--features` spec resolves: cargo only accepts
    // `<dep>/<feat>` for a direct dependency of the package being built.
    // The facade carries the catalog anchor + emission gate
    // (`runtime-core/dev` = robot registry + catalog); runtime-shared
    // carries the substrate names this wrapper spells directly
    // (`set_initial_path`, `robot::bridge`).
    let runtime_core_dep = source.dep("crates/runtime/core", &[]);
    let shared_dep = source.dep("crates/runtime/shared", &[]);
    // `async-driver` so the iOS backend installs the cooperative main-thread
    // async executor in `install_scheduler` (forwards ios-mobile → ios-core →
    // apple-core). Without it, `spawn_detached` falls back to `pollster::block_on`
    // on the main thread and a long-running future (`use_sse` / `use_socket`
    // recv loop) freezes the UI.
    let bios_dep = source.dep("crates/backend/ios/mobile", &["async-driver"]);
    // Plain path dep on the user crate: the app's own defaults select
    // its prim families / feature set, and there is only one core.
    let user_dep = format!("{{ path = \"{}\" }}", project_dir.display());
    // Redirect the USER crate's git-pinned framework deps onto the same
    // local checkout this wrapper uses. The wrapper is its own
    // `[workspace]`, so a `[patch]` in the user's own workspace root is
    // INERT here — cargo only honours the patch table of the workspace
    // being built. Without this block an out-of-tree project whose
    // framework source resolved to `Workspace` (a local checkout, e.g. via
    // `IDEALYST_FRAMEWORK_PATH`) gets the wrapper on path deps and the app
    // crate on git deps: two `runtime_scene`/`runtime_core` instances and
    // the inscrutable "expected `Element`, found `Element`" error at the
    // wrapper→app boundary. Empty string in `Git` mode (both sides already
    // share one rev). The web/SSR wrappers emit this for the same reason.
    let patch_block = source.patch_block();

    let (cargo_toml, lib_rs) = if gpu {
        gpu_wrapper(manifest, &wrapper_name, &runtime_core_dep, &shared_dep, &user_dep, source, &patch_block)
    } else {
        native_wrapper(manifest, &wrapper_name, &runtime_core_dep, &shared_dep, &user_dep, &bios_dep, &patch_block)
    };

    // Content-compared writes: an identical rewrite of `src/lib.rs` moves
    // its mtime, which dirties the wrapper crate, which re-archives the
    // whole staticlib (~1 GB in debug on a large app) on EVERY run.
    // The app workspace's debug-info and incremental settings: a wrapper is
    // its own workspace, so cargo reads no `[profile]` but this manifest's.
    let cargo_toml = with_app_profiles(&cargo_toml, wrapper_dir, project_dir);
    write_if_changed(&wrapper_dir.join("Cargo.toml"), &cargo_toml)?;
    write_if_changed(&wrapper_dir.join("src/lib.rs"), &lib_rs)?;
    fs::create_dir_all(wrapper_dir.join(".cargo"))
        .with_context(|| format!("create {}", wrapper_dir.join(".cargo").display()))?;
    write_if_changed(&wrapper_dir.join(".cargo/config.toml"), &wrapper_cargo_config(wrapper_dir))?;
    // Resolve exactly the app's lock instead of re-resolving per run —
    // see `wrapper_lock::seed_wrapper_lockfile`. Safe here because the
    // target dir is private to the wrapper (`wrapper_target_dir`).
    seed_wrapper_lockfile(wrapper_dir, project_dir)?;
    Ok(())
}

/// The GPU wrapper (`--ios --gpu`): the same C entry points as the UIKit
/// wrapper, so the Swift host is unchanged, but `ios_main` mounts through
/// `host_ios_gpu::run_in_view` and every pixel is drawn by `render-wgpu`.
/// Returns `(Cargo.toml, src/lib.rs)`.
fn gpu_wrapper(
    manifest: &Manifest,
    wrapper_name: &str,
    runtime_core_dep: &str,
    shared_dep: &str,
    user_dep: &str,
    source: &FrameworkSource,
    patch_block: &str,
) -> (String, String) {
    let shell_dep = source.dep("crates/gpu-backend/host/ios-gpu", &[]);
    let wgpu_dep = source.dep("crates/gpu-backend/engine", &[]);
    let cargo_toml = format!(
        r#"# GENERATED by `idealyst build ios --gpu`. Do not edit — regenerated
# every build (written only when its content changes).
#
# Cargo.lock here is SEEDED from the app's own lock (and re-seeded
# whenever that changes), so this wrapper builds exactly the versions
# the app locked. See `build_ios::wrapper_lock`.

# Empty `[workspace]`: a standalone project under the main workspace's
# `target/idealyst/...`.
[workspace]

[package]
name = "{wrapper_name}"
version = "0.0.1"
edition = "2021"

[lib]
crate-type = ["staticlib"]

[dependencies]
runtime-core = {runtime_core_dep}
runtime-shared = {shared_dep}
{user_name} = {user_dep}

[features]
# `idealyst dev` builds with `--features dev`. As in the UIKit wrapper the
# third feature is load-bearing: `host-ios-gpu/robot` turns on
# `render-wgpu/robot`, which points the bridge at the registry the mount
# fills, and registers the live `screenshot` verb. Without it the bridge
# answers from an empty registry.
dev = ["runtime-core/dev", "runtime-shared/robot", "host-ios-gpu/robot"]

[target.'cfg(target_os = "ios")'.dependencies]
host-ios-gpu = {shell_dep}
render-wgpu = {wgpu_dep}
{patch_block}"#,
        user_name = manifest.name,
    );
    let lib_rs = format!(
        r#"//! GENERATED by `idealyst build ios --gpu`. Mounts `{lib}::app()`
//! full screen in the UIView the Swift host provides, drawn by the GPU
//! renderer through `host_ios_gpu::run_in_view`.

#![cfg(target_os = "ios")]

use std::cell::RefCell;
use std::rc::Rc;

thread_local! {{
    /// The running GPU app; `ios_teardown` (and a re-entrant `ios_main`)
    /// stop it.
    static APP: RefCell<Option<host_ios_gpu::GpuApp>> = const {{ RefCell::new(None) }};
}}

/// C-exported entry point called by the Swift host from `viewDidLoad`.
///
/// # Safety
/// - Must be invoked on the main thread.
/// - `root_view` must be a non-null, valid `UIView *`.
#[no_mangle]
pub unsafe extern "C" fn ios_main(root_view: *mut std::ffi::c_void) {{
    std::panic::set_hook(Box::new(|info| {{
        eprintln!("RUST PANIC: {{}}", info);
    }}));

    APP.with(|slot| {{
        if let Some(app) = slot.borrow_mut().take() {{
            app.stop();
        }}
    }});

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

    let skin = Rc::new(host_ios_gpu::NativeSkin::new(::runtime_shared::Platform::Ios));
    let app = unsafe {{
        host_ios_gpu::run_in_view(root_view, skin, {lib}::register_scene_extensions, || {lib}::app())
    }};
    APP.with(|slot| *slot.borrow_mut() = Some(app));

    // Start the Robot bridge after `run_in_view`, which installs the
    // scheduler that drains the bridge's command queue (see the UIKit
    // wrapper for why the order matters).
    #[cfg(feature = "dev")]
    {{
        match ::runtime_shared::robot::bridge::relay_url_from_env() {{
            Some(url) => ::runtime_shared::robot::bridge::start_relay_client(url),
            None => ::runtime_shared::robot::bridge::start_auto_polling(
                ::runtime_shared::robot::bridge::DEFAULT_PORT,
            ),
        }}
    }}
}}

/// Tear down the active mount. Main thread; idempotent.
#[no_mangle]
pub unsafe extern "C" fn ios_teardown() {{
    APP.with(|slot| {{
        if let Some(app) = slot.borrow_mut().take() {{
            app.stop();
        }}
    }});
}}

/// Cold-start inbound link, before `ios_main` (see the UIKit wrapper).
///
/// # Safety
/// Main thread; `url` is a valid NUL-terminated C string or null.
#[no_mangle]
pub unsafe extern "C" fn ios_launch_url(url: *const std::os::raw::c_char) {{
    if let Some(url) = unsafe {{ c_url(url) }} {{
        runtime_shared::inbound_link::launch(url);
    }}
}}

/// Inbound link while running: route it through the live navigators and
/// flush, since the host calls this outside every framework handler.
///
/// # Safety
/// Main thread only; `url` as for [`ios_launch_url`].
#[no_mangle]
pub unsafe extern "C" fn ios_open_url(url: *const std::os::raw::c_char) {{
    if let Some(url) = unsafe {{ c_url(url) }} {{
        runtime_shared::inbound_link::deliver(url);
        render_wgpu::newcore::schedule_flush();
    }}
}}

/// Borrow a non-empty UTF-8 URL from a host C string.
unsafe fn c_url<'a>(url: *const std::os::raw::c_char) -> Option<&'a str> {{
    if url.is_null() {{
        return None;
    }}
    match unsafe {{ std::ffi::CStr::from_ptr(url) }}.to_str() {{
        Ok(s) if !s.is_empty() => Some(s),
        _ => None,
    }}
}}
"#,
        lib = manifest.lib_name,
        app_name = manifest.name,
        bundle_id = manifest
            .app
            .bundle_id
            .clone()
            .unwrap_or_else(|| format!("com.example.{}", manifest.name)),
    );
    (cargo_toml, lib_rs)
}

/// The UIKit wrapper: `ios_main` mounts through
/// `backend_ios::newcore::run_in_view`. Returns `(Cargo.toml, src/lib.rs)`.
fn native_wrapper(
    manifest: &Manifest,
    wrapper_name: &str,
    runtime_core_dep: &str,
    shared_dep: &str,
    user_dep: &str,
    bios_dep: &str,
    patch_block: &str,
) -> (String, String) {
    let cargo_toml = format!(
        r#"# GENERATED by `idealyst build ios`. Do not edit — regenerated
# every build (written only when its content changes). Run
# `idealyst scaffold ios` to materialize an editable copy of this
# wrapper into your repo (once that command lands).
#
# Cargo.lock here is SEEDED from the app's own lock (and re-seeded
# whenever that changes), so this wrapper builds exactly the versions
# the app locked. See `build_ios::wrapper_lock`.

# Empty `[workspace]` declares this wrapper as a standalone project
# even though it physically lives under the main workspace's
# `target/idealyst/...`. Without it, cargo refuses to build because
# the parent Cargo.toml has `[workspace]` and would normally claim
# this directory as a member.
[workspace]

[package]
name = "{wrapper_name}"
version = "0.0.1"
edition = "2021"

[lib]
crate-type = ["staticlib"]

[dependencies]
runtime-core = {runtime_core_dep}
runtime-shared = {shared_dep}
{user_name} = {user_dep}

[features]
# `idealyst dev` builds with `--features dev`: the catalog + automation
# surface. Three features, and all three are load-bearing:
#
#   runtime-core/dev          the robot element REGISTRY + catalog gate
#   runtime-shared/robot      the bridge TRANSPORT (`robot::bridge` resolves)
#   backend-ios-mobile/robot  the boot-time `install_robot_env`, which
#                             POINTS the transport at the registry
#
# Dropping the third yields an app that connects and answers with an
# empty tree — reachable and blind. The Linux wrapper carries the same
# third feature via `host-gtk/robot`.
dev = ["runtime-core/dev", "runtime-shared/robot", "backend-ios-mobile/robot"]

[target.'cfg(target_os = "ios")'.dependencies]
backend-ios-mobile = {bios_dep}
objc2 = "0.5"
objc2-foundation = {{ version = "0.2", features = ["NSString"] }}
objc2-ui-kit = {{ version = "0.2", features = ["UIResponder", "UIView"] }}

# objc2 verifies every Objective-C message's encodings when IT is built
# with debug assertions — a method lookup plus an encoding parse per
# `msg_send!`, which dominated mounting views in a dev build. The checks
# guard the BACKEND's signatures; the framework's own test builds keep them,
# and the app and framework crates keep their debug assertions.
[profile.dev.package.objc2]
debug-assertions = false
{patch_block}"#,
        runtime_core_dep = runtime_core_dep,
        shared_dep = shared_dep,
        bios_dep = bios_dep,
        user_name = manifest.name,
        user_dep = user_dep,
        patch_block = patch_block,
    );

    let lib_rs = format!(
        r#"//! GENERATED by `idealyst build ios`. Mounts
//! `{lib}::app()` under a UIView provided by the Swift host through
//! `backend_ios::newcore::run_in_view` — per-app `World`, scene
//! registry (`register_builtins` + the app's
//! `register_scene_extensions` seam), dispatch-site flush driver.
//! Boilerplate is identical for every project — only the `app()` call
//! site changes.

#![cfg(target_os = "ios")]

use std::cell::RefCell;

thread_local! {{
    /// `run_in_view` returns a `NewCoreApp` (world + realized tree +
    /// flush-driver hooks) that must outlive the mounted UI. Stashed
    /// here so it survives `ios_main` returning; `ios_teardown` (and a
    /// re-entrant `ios_main`) `stop()` it.
    static APP: RefCell<Option<backend_ios::newcore::NewCoreApp>> = const {{ RefCell::new(None) }};
}}

/// C-exported entry point called by the Swift host from `viewDidLoad`.
///
/// # Safety
/// - Must be invoked on the main thread.
/// - `root_view` must be a non-null, valid `UIView *`.
#[no_mangle]
pub unsafe extern "C" fn ios_main(root_view: *mut std::ffi::c_void) {{
    std::panic::set_hook(Box::new(|info| {{
        eprintln!("RUST PANIC: {{}}", info);
    }}));

    // Idempotent re-entry: tear down any previous mount first.
    APP.with(|slot| {{
        if let Some(app) = slot.borrow_mut().take() {{
            app.stop();
        }}
    }});

    // Register the project's identity for the Robot bridge's discovery
    // registration (shared substrate — core-agnostic). No-op when the
    // `dev` feature is off (bridge isn't built).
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

    // `run_in_view` performs the idempotent installs (scheduler,
    // logger, global self-handle), opens
    // the mount-buffering window, runs `register_builtins` + the app's
    // `register_scene_extensions` seam on the scene registry, and
    // realizes `app()` inside `World::enter`.
    let app = unsafe {{
        backend_ios::newcore::run_in_view(
            root_view,
            {lib}::register_scene_extensions,
            || {lib}::app(),
        )
    }};
    APP.with(|slot| *slot.borrow_mut() = Some(app));

    // Start the Robot bridge — AFTER `run_in_view`, which is what
    // installs the platform scheduler.
    //
    // Ordering is load-bearing, not stylistic. Both entry points end in
    // `schedule_periodic_poll()`, and that is what DRAINS the bridge's
    // command queue on the main thread; it needs the scheduler already
    // installed (`start_auto_polling`'s docs say so outright). Started
    // before the mount, the relay still connects and commands still
    // arrive — they simply queue forever, and every Robot call fails
    // with "app response timed out" instead of the more honest "no app
    // connected". Connected-but-inert is the worse failure of the two.
    //
    // A relay URL means "dial out to a host-side relay"; otherwise bind
    // a local listener. Same choice the Linux wrapper and the
    // runtime-server sidecar make. `simctl` delivers the URL to a
    // simulator app as `SIMCTL_CHILD_IDEALYST_ROBOT_RELAY_URL` (stripped
    // on the way in) — see `tools/run/ios`'s `launch_app`, which has
    // always forwarded it; nothing was listening for it.
    #[cfg(feature = "dev")]
    {{
        match ::runtime_shared::robot::bridge::relay_url_from_env() {{
            Some(url) => ::runtime_shared::robot::bridge::start_relay_client(url),
            None => ::runtime_shared::robot::bridge::start_auto_polling(
                ::runtime_shared::robot::bridge::DEFAULT_PORT,
            ),
        }}
    }}
}}

/// Tear down the active mount. Safe to call from anywhere on the main
/// thread; idempotent — a no-op if nothing is mounted.
#[no_mangle]
pub unsafe extern "C" fn ios_teardown() {{
    APP.with(|slot| {{
        if let Some(app) = slot.borrow_mut().take() {{
            app.stop();
        }}
    }});
}}

/// Cold-start inbound link. The Swift host calls this from
/// `application(_:didFinishLaunchingWithOptions:)` (custom-scheme or
/// universal-link launch) BEFORE `ios_main`, passing the FULL URL. It
/// records the launch URL and seeds the navigators' launch-path slot
/// (`runtime_shared::inbound_link::launch`), which the navigator handlers
/// peek at mount so the linked screen opens and its back stack is
/// rebuilt. No launch URL ⇒ the host never calls this.
///
/// # Safety
/// - Must be invoked on the main thread, before `ios_main`.
/// - `url` must be a non-null, valid, NUL-terminated C string, or null
///   (treated as "no link").
#[no_mangle]
pub unsafe extern "C" fn ios_launch_url(url: *const std::os::raw::c_char) {{
    if let Some(url) = unsafe {{ c_url(url) }} {{
        runtime_shared::inbound_link::launch(url);
    }}
}}

/// Inbound link while running — `application(_:open:options:)` (custom
/// scheme) and `application(_:continue:restorationHandler:)` (universal
/// link). Routes through the live navigators and flushes.
///
/// # Safety
/// Main thread only; `url` as for [`ios_launch_url`].
#[no_mangle]
pub unsafe extern "C" fn ios_open_url(url: *const std::os::raw::c_char) {{
    if let Some(url) = unsafe {{ c_url(url) }} {{
        backend_ios::newcore::deliver_inbound_link(url);
    }}
}}

/// Borrow a non-empty UTF-8 URL from a host C string (`None` for null /
/// empty / non-UTF-8).
unsafe fn c_url<'a>(url: *const std::os::raw::c_char) -> Option<&'a str> {{
    if url.is_null() {{
        return None;
    }}
    match unsafe {{ std::ffi::CStr::from_ptr(url) }}.to_str() {{
        Ok(s) if !s.is_empty() => Some(s),
        _ => None,
    }}
}}
"#,
        lib = manifest.lib_name,
        app_name = manifest.name,
        bundle_id = manifest
            .app
            .bundle_id
            .clone()
            .unwrap_or_else(|| format!("com.example.{}", manifest.name)),
    );
    (cargo_toml, lib_rs)
}

/// The wrapper's package name.
fn wrapper_package_name(manifest: &Manifest) -> String {
    format!("{}-ios-wrapper", manifest.name)
}

/// Where a generated wrapper builds: a target dir PRIVATE to it.
///
/// Every wrapper (iOS, Android, macOS, Linux, Windows, terminal, sim,
/// SSR) builds here. Three things depend on nothing else ever building
/// in it:
///
/// - **The seeded lock** ([`seed_wrapper_lockfile`]). Seeded, the
///   wrapper resolves exactly the app's versions, so its units would sit
///   beside the app's own in a shared `target/` differing only in the
///   wrapper's workspace root — and a shared dir is where the Linux
///   builder's "multiple different versions of crate `runtime_scene`"
///   came from (see [`refresh_wrapper_lockfile`]).
/// - **The post-build prune** ([`target_gc::build_and_prune`]), which
///   deletes every unit no wrapper variant recorded. In a shared dir that
///   would be the app's own build.
/// - **The artifact path** `build` returns. The cargo invocation pins
///   the dir with `CARGO_TARGET_DIR` ([`build_wrapper`]), which beats an
///   inherited `build.target-dir` or a user's global `CARGO_TARGET_DIR` —
///   either of which would send the build elsewhere and fail with
///   "staticlib was not produced".
pub fn wrapper_target_dir(wrapper_dir: &Path) -> PathBuf {
    wrapper_dir.join("target")
}

/// A wrapper's `.cargo/config.toml`: `target_dir` (for a hand-run `cargo
/// build` in the wrapper — the CLI's own invocation sets
/// `CARGO_TARGET_DIR`), plus the framework registry. The registry must be
/// defined here: in workspace mode the wrapper carries a
/// `[patch.idealyst]` section, an undefined registry name there is a hard
/// error, and an out-of-tree project pinning the framework by git or path
/// has no ancestor config defining it.
///
/// `generator` names the command in the header (`idealyst build ios`).
/// The path is written with forward slashes, which cargo accepts on every
/// OS and which keep a Windows path valid TOML.
pub fn private_target_config(generator: &str, target_dir: &Path) -> String {
    format!(
        "# GENERATED by `{generator}`. The wrapper's target dir is private\n\
         # to it — see `build_ios::wrapper_target_dir`. Do not point it at\n\
         # the project's own target dir.\n\
         \n\
         [build]\n\
         target-dir = \"{}\"\n{}",
        target_dir.display().to_string().replace('\\', "/"),
        registry_config_block(),
    )
}

fn wrapper_cargo_config(wrapper_dir: &Path) -> String {
    private_target_config("idealyst build ios", &wrapper_target_dir(wrapper_dir))
}

/// Build a generated wrapper: run `cmd` (a `cargo build …` without
/// `--message-format`) in `wrapper_dir` against `spec.target_dir`, record
/// the variant's units and prune the dir to what the recorded variants use
/// ([`target_gc`]), and record the lock cargo resolved
/// ([`record_resolved_lock`]). `label` prefixes the log lines.
///
/// The build's failure is the error; a prune failure only logs.
pub fn build_wrapper(
    label: &str,
    wrapper_dir: &Path,
    cmd: &mut Command,
    spec: &target_gc::BuildSpec<'_>,
) -> Result<target_gc::CargoUnits> {
    cmd.current_dir(wrapper_dir)
        // Pin the private target dir — see `wrapper_target_dir`.
        .env("CARGO_TARGET_DIR", spec.target_dir);
    let built = target_gc::build_and_prune(cmd, spec);
    // Whatever the outcome: cargo resolved (and wrote) the lock first.
    record_resolved_lock(wrapper_dir)?;
    let (units, report) =
        built.with_context(|| format!("[{label}] cargo build in {}", wrapper_dir.display()))?;
    if let Some(summary) = report.summary() {
        eprintln!("[{label}] {summary}");
    }
    Ok(units)
}

/// Delete the generated wrapper's `Cargo.lock` so the next build
/// re-resolves. **Only the Roku wrapper still does this**; every other
/// wrapper seeds its lock from the app's instead
/// ([`seed_wrapper_lockfile`]) and builds into a private target dir
/// ([`wrapper_target_dir`]).
///
/// Deleting re-resolves every run against the registry, so the wrapper
/// builds a graph the app never locked and each framework release becomes
/// a new generation of every crate above it (measured on CrewForge: 25
/// framework crates at two versions in the iOS wrapper's target, 4.2 GB
/// reclaimed by a GC).
///
/// # The trap both approaches close
///
/// The wrapper declares its own `[workspace]`, so it keeps its own
/// lockfile — and nothing invalidates it. A regenerated manifest with
/// unchanged CONTENT leaves cargo holding the versions it locked the
/// first time, so the wrapper's dependency set is frozen at whenever the
/// app was first built for this platform.
///
/// Two ways that bites, and the second is the quiet one:
///
/// - The user crate's dependencies change, which never touches the
///   wrapper's manifest. Cargo resolves the framework path crates TWICE
///   and the build fails with `expected `app` to return `Element`, but
///   it returns `Element` / there are multiple different versions of
///   crate `runtime_scene`` — two identically-named types and no
///   mention of a lockfile.
/// - **A published framework fix never arrives.** `cargo update` in the
///   app's workspace moves the workspace lock and nothing else; the
///   wrapper resolves separately and stays where it was: a backend
///   bumped in the workspace rebuilds clean while the wrapper keeps
///   compiling the old version.
///
/// Seeding closes both (it re-seeds on every change to the app's lock).
///
/// # Why seeding needs a private target dir
///
/// Seeding into the workspace's shared `target/` makes the WORKSPACE
/// build fail with the duplicate-crate error: once both resolutions are
/// identical, the
/// two builds' units of every path crate differed only in the workspace
/// root cargo hashes their path relative to, and the project's next build
/// linked a mixture. (The same failure later hit the unseeded shared
/// Linux wrapper after parity sweeps — sharing, not seeding, is the
/// hazard.) Every wrapper that seeds now builds into its own dir.
pub fn refresh_wrapper_lockfile(wrapper_dir: &Path) -> Result<()> {
    let lock = wrapper_dir.join("Cargo.lock");
    if lock.exists() {
        fs::remove_file(&lock)
            .with_context(|| format!("removing stale {}", lock.display()))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Cargo invocation
// ---------------------------------------------------------------------------

/// Build the wrapper, then prune its target dir down to the units the
/// recorded variants (dev / non-dev, per triple and profile) still use.
fn cargo_build(wrapper_dir: &Path, spec: &target_gc::BuildSpec<'_>, features: &[String]) -> Result<()> {
    let triple = spec.triple.expect("an iOS build always passes --target");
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
        "[build-ios] cargo build --target {triple}{}{} (in {})",
        if spec.release { " --release" } else { "" },
        if features.is_empty() { String::new() } else { format!(" --features {features}") },
        wrapper_dir.display(),
    );
    build_wrapper("build-ios", wrapper_dir, &mut cmd, spec)?;
    Ok(())
}

#[cfg(test)]
mod regression_tests {
    //! Wrapper-shape regression for `build-ios`.
    //!
    //! `idealyst dev` builds with a `--features` spec naming the
    //! framework's dev surface, and cargo only resolves `<dep>/<feat>`
    //! for a DIRECT dependency of the package being built. So the
    //! wrapper must declare `runtime-core` + `runtime-shared`
    //! directly and map them through its own `dev` feature. Otherwise
    //! cargo errors "unknown feature for unknown package" the moment
    //! the launcher fires its build, and the MCP catalog never sees the
    //! components linked into the resulting staticlib.

    use super::*;
    use crate::source::FrameworkSource;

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
                web: WebMetadata::default(),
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
        let workspace_root = tmp.path().join("workspace");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();
        let manifest = fake_manifest();
        let source = FrameworkSource::Workspace { root: workspace_root };
        generate_wrapper(&wrapper_dir, &project_dir, &source, &manifest, false)
            .expect("generate wrapper");
        (wrapper_dir, tmp)
    }

    /// `--ios --gpu`: the GPU wrapper exports the same C entry points the
    /// Swift host calls, mounts through `host_ios_gpu::run_in_view` with the
    /// app's registration seam and starts the Robot bridge after it, and
    /// its `dev` feature wires the shell's Robot surface (registry and live
    /// `screenshot`). It has no UIKit backend dep.
    #[test]
    fn gpu_wrapper_mounts_on_the_gpu_shell_with_the_same_entry_points() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        let wrapper_dir = tmp.path().join("wrapper");
        let workspace_root = tmp.path().join("workspace");
        std::fs::create_dir_all(&project_dir).unwrap();
        std::fs::create_dir_all(&workspace_root).unwrap();
        let source = FrameworkSource::Workspace { root: workspace_root };
        generate_wrapper(&wrapper_dir, &project_dir, &source, &fake_manifest(), true).expect("generate");

        let cargo_text = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap();
        let cargo: toml::Value = toml::from_str(&cargo_text).unwrap();
        let dev: Vec<&str> = cargo["features"]["dev"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert_eq!(dev, ["runtime-core/dev", "runtime-shared/robot", "host-ios-gpu/robot"]);
        let ios = &cargo["target"]["cfg(target_os = \"ios\")"]["dependencies"];
        assert!(ios.get("host-ios-gpu").is_some() && ios.get("render-wgpu").is_some(), "{cargo_text}");
        assert!(ios.get("backend-ios-mobile").is_none(), "no UIKit backend:\n{cargo_text}");
        assert_eq!(cargo["lib"]["crate-type"][0].as_str(), Some("staticlib"));

        let lib_rs = std::fs::read_to_string(wrapper_dir.join("src/lib.rs")).unwrap();
        for entry in ["fn ios_main(", "fn ios_teardown(", "fn ios_launch_url(", "fn ios_open_url("] {
            assert!(lib_rs.contains(entry), "missing {entry}:\n{lib_rs}");
        }
        let mount = lib_rs.find("host_ios_gpu::run_in_view(").expect("mounts on the GPU shell");
        assert!(lib_rs.contains("NativeSkin::new(::runtime_shared::Platform::Ios)"), "{lib_rs}");
        assert!(lib_rs.contains("register_scene_extensions"), "{lib_rs}");
        let bridge = lib_rs.find("start_relay_client(url)").expect("starts the bridge");
        assert!(bridge > mount, "the bridge starts after the mount");
        assert!(lib_rs.contains("runtime_shared::inbound_link::deliver(url)"), "{lib_rs}");
        assert!(!lib_rs.contains("backend_ios::"), "no UIKit calls:\n{lib_rs}");
    }

    /// The wrapper must START a bridge, not merely stamp the identity.
    ///
    /// The sibling Linux test says "every other platform's listener comes
    /// from the dev-server sidecar" — and that assumption is what left this
    /// hole. A real iOS app launched on a simulator by `idealyst dev --ios`
    /// is a native binary; it never runs the sidecar, so nothing ever bound
    /// a listener or dialed the relay. The app registered an identity, the
    /// relay wrote it into `~/.idealyst/apps` (so `list_apps` LISTED it),
    /// and every Robot call then failed with "no app connected to the
    /// relay" — visible but undrivable, which is the worst shape for a
    /// debugging tool to fail in.
    #[test]
    fn dev_builds_start_the_robot_bridge() {
        let (wrapper_dir, _tmp) = run_generator();
        let lib_rs =
            std::fs::read_to_string(wrapper_dir.join("src/lib.rs")).expect("read lib.rs");
        assert!(
            lib_rs.contains("start_relay_client"),
            "the wrapper must dial a host relay when one is configured — \
             `simctl` delivers the URL as SIMCTL_CHILD_IDEALYST_ROBOT_RELAY_URL \
             and nothing was reading it; got:\n{lib_rs}",
        );
        assert!(
            lib_rs.contains("start_auto_polling"),
            "...and bind its own listener when no relay is configured, or a \
             plain `idealyst run ios` is undrivable; got:\n{lib_rs}",
        );
        assert!(
            lib_rs.contains("set_app_identity"),
            "identity still has to be stamped for attribution; got:\n{lib_rs}",
        );

        // ...and start it AFTER the mount. Both entry points end in
        // `schedule_periodic_poll()`, which is what drains the command
        // queue, and that needs the platform scheduler `run_in_view`
        // installs. Started earlier the relay still CONNECTS and
        // commands still arrive — they queue forever, and every Robot
        // call fails with "app response timed out". That is a worse
        // failure than not connecting at all, because the app looks
        // healthy from the outside, so it is worth pinning.
        let mount = lib_rs.find("run_in_view").expect("wrapper mounts via run_in_view");
        let dial = lib_rs.find("start_relay_client").expect("checked above");
        let listen = lib_rs.find("start_auto_polling").expect("checked above");
        assert!(
            dial > mount && listen > mount,
            "the bridge must start after `run_in_view` installs the scheduler \
             (run_in_view at {mount}, relay at {dial}, listener at {listen}); \
             got:\n{lib_rs}",
        );

        // The third feature is what POINTS the transport at the element
        // registry (`backend-ios-mobile`'s boot-time `install_robot_env`).
        // With only the first two the app connects, answers, and reports an
        // empty tree — reachable and blind, which reads as a broken app
        // rather than a missing feature.
        let cargo =
            std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).expect("read Cargo.toml");
        for feat in ["runtime-core/dev", "runtime-shared/robot", "backend-ios-mobile/robot"] {
            assert!(
                cargo.contains(feat),
                "the wrapper's `dev` feature must enable {feat} — registry, \
                 transport and the wiring between them are three separate \
                 gates; got:\n{cargo}",
            );
        }
    }

    /// The wrapper exports every symbol the local bridging header
    /// declares (Swift links against them — a missing one fails the app
    /// link), and the link entry points reach the inbound-link ingress.
    #[test]
    fn wrapper_exports_every_bridging_header_symbol() {
        const HEADER: &str = include_str!("../../../run/ios/templates/BridgingHeader.h");
        let (wrapper_dir, _tmp) = run_generator();
        let lib_rs = std::fs::read_to_string(wrapper_dir.join("src/lib.rs")).unwrap();
        let symbols: Vec<&str> = HEADER
            .lines()
            .filter(|l| !l.trim_start().starts_with("//") && l.contains('('))
            .filter_map(|l| l.split('(').next()?.split_whitespace().last())
            .collect();
        assert!(symbols.contains(&"ios_launch_url") && symbols.contains(&"ios_open_url"));
        for symbol in symbols {
            assert!(
                lib_rs.contains(&format!("extern \"C\" fn {symbol}(")),
                "bridging header declares `{symbol}` but the wrapper doesn't export it"
            );
        }
        assert!(lib_rs.contains("runtime_shared::inbound_link::launch("));
        assert!(lib_rs.contains("backend_ios::newcore::deliver_inbound_link("));
    }

    /// `ios_main` boots through `backend_ios::newcore::run_in_view` and
    /// takes a plain path dep on the user crate (no core pin).
    #[test]
    fn wrapper_boots_run_in_view_with_plain_user_dep() {
        let (wrapper_dir, _tmp) = run_generator();
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap();
        let lib_rs = std::fs::read_to_string(wrapper_dir.join("src/lib.rs")).unwrap();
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
            cargo.contains("backend-ios-mobile"),
            "wrapper must depend on backend-ios-mobile:\n{cargo}",
        );
        assert!(
            lib_rs.contains("backend_ios::newcore::run_in_view"),
            "ios_main must boot through newcore::run_in_view:\n{lib_rs}",
        );
        assert!(
            lib_rs.contains("register_scene_extensions"),
            "ios_main must register through the scene seam:\n{lib_rs}",
        );
    }

    #[test]
    fn wrapper_has_dev_surface_deps_so_launcher_can_pass_dev_feature() {
        let (wrapper_dir, _tmp) = run_generator();
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml"))
            .expect("read Cargo.toml");
        let parsed: toml::Value = toml::from_str(&cargo).expect("valid TOML");
        assert!(
            parsed
                .get("dependencies")
                .and_then(|d| d.get("runtime-core"))
                .is_some()
                && parsed
                    .get("dependencies")
                    .and_then(|d| d.get("runtime-shared"))
                    .is_some(),
            "iOS wrapper missing the `runtime-core` / `runtime-shared` \
             direct deps — the launcher's dev `--features` spec will fail \
             at cargo time and the MCP catalog will be empty. Got:\n{cargo}",
        );
        let dev: Vec<&str> = parsed
            .get("features")
            .and_then(|f| f.get("dev"))
            .and_then(|d| d.as_array())
            .expect("iOS wrapper must declare a `dev` feature")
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
    fn wrapper_path_deps_user_crate() {
        let (wrapper_dir, _tmp) = run_generator();
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml"))
            .expect("read Cargo.toml");
        let parsed: toml::Value = toml::from_str(&cargo).expect("valid TOML");
        let user_dep = parsed
            .get("dependencies")
            .and_then(|d| d.get("demo"))
            .expect("wrapper depends on user crate `demo`");
        assert!(
            user_dep.get("path").is_some(),
            "iOS wrapper's user-crate dep should be a path dep so the local \
             code is what links into the staticlib; got {:?}",
            user_dep,
        );
    }

    /// Regression: an out-of-tree project whose framework source resolved to
    /// a local `Workspace` checkout failed to build for iOS with "expected
    /// `Element`, found `Element`". The wrapper is its own `[workspace]`, so
    /// the user's own `[patch]` table is inert inside it — the wrapper linked
    /// framework crates by PATH while the app crate kept resolving its
    /// git-pinned deps, producing two `runtime_scene` / `runtime_core`
    /// instances. The iOS wrapper generator simply never emitted the
    /// `[patch."<git-url>"]` block that `FrameworkSource::patch_block`
    /// already knew how to render (the catalog + export wrappers did).
    #[test]
    fn regression_ios_wrapper_patches_git_deps_onto_workspace_checkout() {
        let (wrapper_dir, _tmp) = run_generator();
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml"))
            .expect("read Cargo.toml");
        let parsed: toml::Value = toml::from_str(&cargo).expect("valid TOML");
        let patch = parsed
            .get("patch")
            .and_then(|p| p.get("https://github.com/IdealystIO/idealyst-native"))
            .unwrap_or_else(|| {
                panic!(
                    "iOS wrapper must emit a `[patch.\"<git-url>\"]` block in \
                     Workspace mode, or the user crate's git-pinned framework \
                     deps stay on git while the wrapper uses path deps — two \
                     instances of every runtime crate. Got:\n{cargo}"
                )
            });
        // The redirect has to cover the crates that actually cross the
        // wrapper→app boundary; `runtime-scene` is the one that surfaced the
        // duplicate as "expected `Element`, found `Element`".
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

    /// The mirror of the above: in `Git` mode the wrapper and the app crate
    /// already resolve the same rev, so emitting a patch block would point
    /// framework crates at paths that don't exist on this machine.
    #[test]
    fn git_mode_wrapper_emits_no_patch_block() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        let wrapper_dir = tmp.path().join("wrapper");
        std::fs::create_dir_all(&project_dir).unwrap();
        let source = FrameworkSource::Git {
            url: "https://github.com/IdealystIO/idealyst-native".into(),
            refspec: crate::source::GitRef::Tag("1.3.6".into()),
        };
        generate_wrapper(&wrapper_dir, &project_dir, &source, &fake_manifest(), false)
            .expect("generate wrapper");
        let cargo = std::fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap();
        let parsed: toml::Value = toml::from_str(&cargo).expect("valid TOML");
        assert!(
            parsed.get("patch").is_none(),
            "git-mode wrapper must not emit a patch block:\n{cargo}",
        );
    }

    /// `build_number` (→ `CFBundleVersion`) parses from the manifest when
    /// present and defaults to `"1"` otherwise. App Store Connect rejects a
    /// re-used build number, so the field has to round-trip from TOML.
    #[test]
    fn build_number_parses_and_defaults() {
        fn parse_with(extra: &str) -> Manifest {
            let tmp = tempfile::tempdir().expect("tempdir");
            let cargo = format!(
                "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\
                 [package.metadata.idealyst.app]\nbundle_id = \"ai.example.demo\"\n{extra}",
            );
            std::fs::write(tmp.path().join("Cargo.toml"), cargo).unwrap();
            parse_manifest(tmp.path()).expect("parse manifest")
        }

        assert_eq!(
            parse_with("").app.build_number,
            "1",
            "build_number should default to \"1\" when unset",
        );
        assert_eq!(
            parse_with("build_number = \"42\"\n").app.build_number,
            "42",
            "build_number should round-trip from the manifest",
        );
    }

    /// `[package.metadata.idealyst.app.links]` parses (and validates) into
    /// `LinksMetadata`; absent ⇒ no links; a bad value fails the parse
    /// rather than building an app the OS never sends links to.
    #[test]
    fn links_parse_validate_and_default() {
        fn parse_with(extra: &str) -> anyhow::Result<Manifest> {
            let tmp = tempfile::tempdir().expect("tempdir");
            let cargo = format!(
                "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\
                 [package.metadata.idealyst.app]\nbundle_id = \"ai.example.demo\"\n{extra}",
            );
            std::fs::write(tmp.path().join("Cargo.toml"), cargo).unwrap();
            parse_manifest(tmp.path())
        }

        assert_eq!(parse_with("").unwrap().app.links, links::LinksMetadata::default());
        let m = parse_with(
            "[package.metadata.idealyst.app.links]\n\
             schemes = [\"Demo\"]\ndomains = [\"demo.example.com\"]\n\
             apple_team_id = \"ABCDE12345\"\n",
        )
        .unwrap();
        assert_eq!(m.app.links.schemes, vec!["demo"]);
        assert_eq!(m.app.links.domains, vec!["demo.example.com"]);
        assert_eq!(m.app.links.apple_team_id.as_deref(), Some("ABCDE12345"));

        assert!(parse_with("[package.metadata.idealyst.app.links]\nschemes = [\"https\"]\n").is_err());
        // A misspelled key is an error, not a silently empty block.
        assert!(parse_with("[package.metadata.idealyst.app.links]\nscheme = [\"demo\"]\n").is_err());
    }

    /// `[package.metadata.idealyst.app.macos]` parses into `MacosMetadata`
    /// (drives `idealyst publish macos`), with `min_version` defaulting to
    /// `"11.0"` and `category`/`copyright` optional.
    #[test]
    fn macos_metadata_parses_and_defaults() {
        fn parse_with(extra: &str) -> Manifest {
            let tmp = tempfile::tempdir().expect("tempdir");
            let cargo = format!(
                "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\
                 [package.metadata.idealyst.app]\nbundle_id = \"ai.example.demo\"\n{extra}",
            );
            std::fs::write(tmp.path().join("Cargo.toml"), cargo).unwrap();
            parse_manifest(tmp.path()).expect("parse manifest")
        }

        let bare = parse_with("");
        assert_eq!(bare.app.macos.min_version, "11.0", "min_version defaults to 11.0");
        assert!(bare.app.macos.category.is_none());
        assert!(bare.app.macos.copyright.is_none());

        let full = parse_with(
            "[package.metadata.idealyst.app.macos]\n\
             category = \"public.app-category.productivity\"\n\
             min_version = \"13.0\"\n\
             copyright = \"© 2026 Acme\"\n",
        );
        assert_eq!(
            full.app.macos.category.as_deref(),
            Some("public.app-category.productivity"),
        );
        assert_eq!(full.app.macos.min_version, "13.0");
        assert_eq!(full.app.macos.copyright.as_deref(), Some("© 2026 Acme"));
    }

    /// The `jobs` SDK's worker declaration parses into `worker_bin` /
    /// `worker_manifest` (drives `idealyst worker` + `dev`'s auto-spawn), and
    /// defaults to `None` when absent.
    #[test]
    fn worker_fields_parse_and_default() {
        fn parse_with(extra: &str) -> Manifest {
            let tmp = tempfile::tempdir().expect("tempdir");
            let cargo = format!(
                "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\
                 [package.metadata.idealyst.app]\nbundle_id = \"ai.example.demo\"\n{extra}",
            );
            std::fs::write(tmp.path().join("Cargo.toml"), cargo).unwrap();
            parse_manifest(tmp.path()).expect("parse manifest")
        }

        let bare = parse_with("");
        assert!(bare.app.worker_bin.is_none());
        assert!(bare.app.worker_manifest.is_none());

        let with_worker = parse_with(
            "worker_bin = \"worker\"\nworker_manifest = \"../../worker/Cargo.toml\"\n",
        );
        assert_eq!(with_worker.app.worker_bin.as_deref(), Some("worker"));
        assert_eq!(
            with_worker.app.worker_manifest.as_deref(),
            Some("../../worker/Cargo.toml"),
        );
    }

    // ── Wrapper inputs are stable across runs ─────────────────────────
    //
    // A wrapper that re-resolves its lock every run builds whatever the
    // registry offers newest rather than what the app locked, and every
    // release becomes a new generation of the whole tree beside the
    // previous one (see `refresh_wrapper_lockfile`).

    /// The shared offline world ([`crate::test_support::LockWorld`]) plus
    /// what the iOS wrapper names: `backend-ios-mobile` and stub `objc2*`.
    struct LockWorld {
        world: crate::test_support::LockWorld,
        app: std::path::PathBuf,
        wrapper: std::path::PathBuf,
        source: FrameworkSource,
    }

    impl LockWorld {
        fn new() -> Self {
            let world = crate::test_support::LockWorld::new(
                &[("crates/backend/ios/mobile", "backend-ios-mobile", &["robot", "async-driver"])],
                &[
                    ("0.5.0", "objc2", &[]),
                    ("0.2.0", "objc2-foundation", &["NSString"]),
                    ("0.2.0", "objc2-ui-kit", &["UIResponder", "UIView"]),
                ],
            );
            let wrapper = world.wrapper_dir("ios/wrapper");
            Self { app: world.app.clone(), source: world.source(), wrapper, world }
        }

        fn generate(&self) {
            generate_wrapper(&self.wrapper, &self.app, &self.source, &fake_manifest(), false)
                .expect("generate wrapper");
        }

        fn wrapper_fakedep(&self) -> String {
            self.world.resolved_fakedep(&self.wrapper)
        }

        fn snapshot(&self) -> Vec<(String, Vec<u8>, std::time::SystemTime)> {
            ["Cargo.toml", "Cargo.lock", "src/lib.rs", ".cargo/config.toml"]
                .iter()
                .map(|f| {
                    let p = self.wrapper.join(f);
                    (f.to_string(), fs::read(&p).unwrap(), fs::metadata(&p).unwrap().modified().unwrap())
                })
                .collect()
        }
    }

    /// The wrapper must build the versions the APP locked, not re-resolve
    /// to the newest the registry offers. With the lock deleted on every
    /// generation, cargo picks `fakedep` 1.1.0 although the app is locked
    /// to 1.0.0 — a different graph from the app's, and a new generation
    /// of the tree on every release.
    #[test]
    fn regression_ios_wrapper_lock_reresolved_every_run() {
        let w = LockWorld::new();
        w.generate();
        assert_eq!(w.wrapper_fakedep(), "1.0.0", "the wrapper must resolve the app's locked version");

        // Regenerating with nothing changed keeps the lock cargo wrote —
        // which, unlike a deleted one, still pins the app's version.
        w.generate();
        assert!(w.wrapper.join("Cargo.lock").is_file(), "the wrapper's lock must survive regeneration");
        assert_eq!(w.wrapper_fakedep(), "1.0.0");
    }

    /// When the APP's lock moves (a `cargo update`, a framework release
    /// the app picked up), the wrapper follows on its next generation —
    /// the staleness `refresh_wrapper_lockfile` was introduced to prevent.
    #[test]
    fn ios_wrapper_lock_follows_the_apps_lock() {
        let w = LockWorld::new();
        w.generate();
        assert_eq!(w.wrapper_fakedep(), "1.0.0");
        w.world.set_app_lock("1.1.0");
        w.generate();
        assert_eq!(w.wrapper_fakedep(), "1.1.0", "the wrapper must follow the app's lock");
        // And back down: content, not mtime, decides.
        w.world.set_app_lock("1.0.0");
        w.generate();
        assert_eq!(w.wrapper_fakedep(), "1.0.0");
    }

    /// Generating twice with unchanged inputs leaves every wrapper file
    /// byte-identical AND untouched (mtime) — cargo dirties a path package
    /// on a newer source mtime, and for this staticlib that re-archives
    /// the whole `.a` per run. Also: no re-resolution, i.e. cargo leaves
    /// the lock it already wrote alone.
    #[test]
    fn regression_ios_wrapper_rewritten_every_run() {
        let w = LockWorld::new();
        w.generate();
        w.wrapper_fakedep(); // cargo completes the seeded lock
        // Backdate everything so a rewrite is visible in the mtime.
        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for f in ["Cargo.toml", "Cargo.lock", "src/lib.rs", ".cargo/config.toml"] {
            fs::File::options().write(true).open(w.wrapper.join(f)).unwrap().set_modified(past).unwrap();
        }
        let before = w.snapshot();
        w.generate();
        w.wrapper_fakedep();
        let changed: Vec<String> = before
            .iter()
            .zip(w.snapshot())
            .filter(|(a, b)| **a != *b)
            .map(|(a, b)| {
                let what = if a.1 != b.1 { "content" } else { "mtime only" };
                format!("{} ({what})", a.0)
            })
            .collect();
        assert!(
            changed.is_empty(),
            "an unchanged regeneration must not touch the wrapper's files; rewritten: {changed:?}"
        );
    }

    /// Regression (CrewForge): the wrapper is its own workspace, so the
    /// app workspace's `debug = false` for dependencies never reached it
    /// and every crate compiled with full debug info (`libruntime_layout`
    /// 412 MB against 42 MB in the workspace's own target). The generated
    /// manifest carries those settings, cargo accepts it, the wrapper's own
    /// `objc2` override survives, and once cargo has pruned the wrapper's
    /// lock the manifest stops changing.
    #[test]
    fn regression_ios_wrapper_built_with_default_debug_info() {
        let w = LockWorld::new();
        let app_manifest = w.app.join("Cargo.toml");
        let mut body = fs::read_to_string(&app_manifest).unwrap();
        body.push_str(
            "\n[profile.dev]\ndebug = \"line-tables-only\"\nopt-level = 1\n\n\
             [profile.dev.package.\"*\"]\ndebug = false\n\n\
             [profile.dev.package.not-in-the-wrapper]\nincremental = false\n",
        );
        fs::write(&app_manifest, body).unwrap();

        w.generate();
        assert_eq!(w.wrapper_fakedep(), "1.0.0", "cargo must accept the merged manifest");
        w.generate();
        let after_prune = w.snapshot();
        let manifest: toml::Value =
            toml::from_str(&fs::read_to_string(w.wrapper.join("Cargo.toml")).unwrap()).unwrap();
        let dev = &manifest["profile"]["dev"];
        assert_eq!(dev["debug"].as_str(), Some("line-tables-only"));
        assert_eq!(dev["package"]["*"]["debug"].as_bool(), Some(false));
        assert_eq!(dev["package"]["objc2"]["debug-assertions"].as_bool(), Some(false));
        assert!(dev.get("opt-level").is_none(), "only the on-disk settings are carried");
        assert!(
            dev["package"].get("not-in-the-wrapper").is_none(),
            "an override for a crate outside the wrapper's graph draws a cargo warning"
        );

        w.generate();
        let again = w.snapshot();
        assert_eq!(after_prune, again, "a settled wrapper must not be rewritten");
    }

    /// The wrapper builds into its OWN target dir, pinned on the cargo
    /// command line — an inherited `build.target-dir` would send it
    /// elsewhere ("staticlib was not produced"), and the post-build prune
    /// deletes whatever no wrapper variant recorded.
    #[test]
    fn ios_wrapper_target_dir_is_private_and_configured() {
        let w = LockWorld::new();
        w.generate();
        w.world.assert_private_target_dir(&w.wrapper, &w.source.cargo_target_dir(&w.app));
    }
}
