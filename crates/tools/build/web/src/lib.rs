//! Web build orchestration for `idealyst build web` and the dev
//! server.
//!
//! **No wrapper crate.** Unlike `crates/tools/build/ios/` and
//! `crates/tools/build/android/`, which generate an ephemeral crate to
//! carry the platform entry point, the web target builds the app crate
//! *itself*. The app owns a `src/main.rs` holding one
//! `idealyst::entry!(<lib>)` line, and the `idealyst` facade carries the
//! wasm-only deps (`backend-web`, `web-glue`, `lol_alloc`). See
//! [`ensure_entry_point`], which reports a missing one in the author's
//! terms.
//!
//! Building the app directly means the framework resolves once, in the
//! app's own graph: a separately resolved wrapper can pull a second
//! `runtime_core` and fail with "expected `Element`, found `Element`" at
//! a boundary the author never wrote.
//!
//! What's left here is packaging, which `cargo build` does not do:
//! `cargo build --target wasm32-unknown-unknown` against the app, then the
//! web-glue extraction (`own_glue::extract_for_build` — the framework's
//! bindings ride inside the wasm), which also decides the mode:
//!
//! * **own** (no wasm-bindgen metadata in the module — every
//!   framework-only app): the glue pass writes `pkg/<lib>.js` and
//!   `pkg/<lib>_bg.wasm` itself; the wasm-bindgen CLI never runs;
//! * **hybrid** (wgpu, an app's own web-sys): `wasm-bindgen` over the
//!   stripped `.wasm`, plus `pkg/__idealyst_glue.js`.
//!
//! Then `wasm-split` (unless `--no-split`, which is refused when the app
//! has lazy boundaries — see [`BuildOptions::wasm_split`]), then (release)
//! `wasm-opt`, then staging `pkg/` + `index.html` + assets into
//! `dist/web`.
//!
//! ```text
//! <workspace>/target/idealyst/<project>/web/
//! ```
//! is a staging directory for that output, not a crate.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use build_ios::{
    font_preload_tags, inject_into_head, parse_manifest, remap_path_flags, FrameworkSource,
};

mod premint;
pub mod link_shim;
pub mod remote_table;
pub mod service_worker;
pub use premint::PREMINT_CSS_NAME;

pub mod hotpatch_additive;
pub mod hotpatch_aliases;
pub mod hotpatch_base;
pub mod hotpatch_build;
pub mod hotpatch_fndiff;
pub mod hotpatch_patch;
pub mod hotpatch_prepare;
pub mod hotpatch_statics;
pub mod hotpatch_wasm;
mod local_packages;
mod app_owner;
pub use local_packages::LocalPackages;
pub mod own_glue;
pub mod rustflags;
use flate2::write::GzEncoder;
use flate2::Compression;

#[derive(Clone, Debug)]
pub struct BuildOptions {
    /// Build in release mode. Default: debug, which skips wasm-opt and
    /// carries the debug info [`Self::debuginfo`] selects.
    pub release: bool,
    /// Where framework crates come from (workspace path or registry):
    /// decides the target-dir root, the per-app staging dir, and the
    /// premint dump crate's deps. The CLI constructs this with
    /// `FrameworkSource::detect` before invoking `build()`.
    pub source: FrameworkSource,
    /// Compile the runtime style engine OUT (`--premint-only`).
    ///
    /// Implies [`Self::premint`]. Sets `--cfg idealyst_premint_only`, which
    /// strips `attach_style`'s live-engine arms and `repeat`'s sheet-batching
    /// arm — the only two paths reaching sheet registration, the token
    /// cohort, and `StyleRules` → CSS.
    ///
    /// `--premint` alone cannot drop the engine: the `stylesheet!` builder's
    /// preminted fast path falls through to `Sheet`/`SheetDynamic` for any
    /// reactive or override-carrying application, so the engine stays named
    /// and linked even when every class preminted.
    ///
    /// A PROMISE, not something the build can verify: a style that still
    /// needs the engine panics at mount naming the offending shape.
    pub premint_only: bool,
    /// Diagnose what blocks [`Self::premint_only`] (`--premint-report`).
    ///
    /// Implies [`Self::premint`] and sets `--cfg idealyst_premint_report`.
    /// KEEPS the engine, so the app renders normally and one page load
    /// lists every style that fell through to it — instead of the boot
    /// panic `--premint-only` gives you at the first offender, which names
    /// the shape but not the source.
    ///
    /// Each distinct fall-through logs once to the console, with the
    /// sheet's premint class (or `NONE-no-build-time-css`), the
    /// runtime-valued layers that disqualified it, and a content
    /// fingerprint of the resolved rules to locate it in source.
    pub premint_report: bool,
    /// How much debug information a DEV build's wasm carries
    /// (`--debuginfo`). Ignored on release, which builds with no debug
    /// info at all (`debug = 0`). See [`DebugInfo`]; at
    /// [`DebugInfo::None`] a dev build without the hot-patch tier also
    /// serves its module without the `name` section
    /// ([`strips_name_section`]).
    pub debuginfo: DebugInfo,
    /// Optimization posture for DEV builds (`--dev-opt`). Ignored for
    /// `release`, which has its own fixed profile. See [`DevOpt`] for the
    /// measured trade-off and why `Fast` is the default.
    pub dev_opt: DevOpt,
    /// The `--primitives` flag, which is no longer a build option: the
    /// primitive set lives in the app's
    /// `[package.metadata.idealyst.app] primitives`, where
    /// `idealyst::entry!` declares the `builtin_set!`. `Some` makes the
    /// build fail with that migration message; `None` is the only value
    /// that builds.
    pub primitives: Option<Vec<String>>,
    /// Cargo features to enable on the **user crate** (e.g.
    /// `["dev-hot-reload"]` for runtime-server-mode hot reload). Names in
    /// `FRAMEWORK_FEATURES` are forwarded to the `idealyst` facade
    /// (`robot` → `idealyst/robot`); anything else is the app's own
    /// feature. Empty means "default features" — the common case.
    pub user_features: Vec<String>,
    /// When `Some`, after the normal in-project `pkg/` sync also stage
    /// a self-contained static-site bundle at this path. The bundle
    /// contains `index.html`, the fresh `pkg/`, and every top-level
    /// asset directory the user keeps in their project root (anything
    /// that isn't `src/`, `target/`, `tests/`, Cargo metadata, or a
    /// dotfile). When `None`, the bundle step is skipped — the build
    /// behaves exactly as before.
    pub bundle_out_dir: Option<PathBuf>,
    /// Robot relay to advertise to the browser app, injected into the
    /// staged `index.html` as `window.IDEALYST_ROBOT_RELAY_URL`.
    ///
    /// Only the STAGED path can carry this: a full-stack project's own
    /// server hands out `dist/web/index.html` as a plain file, so there
    /// is no serve-time head injection to hook (the CLI's `dev-http`
    /// static server, which a full-stack project never starts, injects
    /// it there instead). Ignored when `bundle_out_dir` is `None`.
    ///
    /// `None` for every deploy build — a staged bundle must never ship
    /// a dev machine's relay port.
    pub robot_relay_url: Option<String>,
    /// A `<script>` to splice into the staged `index.html` head.
    ///
    /// Carries the livereload + overlay `EventSource` for the FULL-STACK
    /// shape, where the app's own server hands out `index.html` and
    /// `dev-http` never runs as a file server — so there is no
    /// serve-time injection to hook and the page would otherwise have no
    /// push channel at all. The CLI builds it with
    /// `dev_http::reload_script_tag` and an ABSOLUTE URL, because the
    /// stream runs on a different port than the page.
    ///
    /// Ignored when `bundle_out_dir` is `None`, same as
    /// `robot_relay_url`.
    pub head_script: Option<String>,
    /// WebSocket URL of the dev session's runtime-server sidecar, for
    /// wire mode on a FULL-STACK project.
    ///
    /// In wire mode the browser runs none of the app's code: it opens
    /// this socket and replays the commands the native sidecar sends.
    /// `idealyst::boot::web` reads the global at boot and falls back to
    /// a local mount (with a console error) when it is missing, so a
    /// dropped injection looks like "hot reload silently does nothing"
    /// rather than a blank page.
    ///
    /// The non-full-stack path gets the same global from `dev-http` at
    /// SERVE time (`inject_aas_url`). A full-stack project's own server
    /// hands out `index.html` as a plain file, so there is no serve-time
    /// hook and the value has to be written INTO the staged copy —
    /// exactly the situation `robot_relay_url` above exists for.
    ///
    /// Ignored when `bundle_out_dir` is `None`.
    pub runtime_server_url: Option<String>,
    /// Build a base module a subsecond PATCH can link against.
    ///
    /// Dev-only and off by default: it links with `--no-gc-sections`,
    /// exports the table, memory and stack/heap globals, and roots every
    /// function in the table (`hotpatch_base`). That is the whole point (a patch imports
    /// what it does not define from the base) and it is not something a
    /// shipped bundle should carry. See [`wasm_link_args`].
    pub hot_patch: bool,
    /// Pre-gzip every text-ish file in the staged bundle, writing
    /// gzipped bytes under the original filename. Only meaningful
    /// when `bundle_out_dir` is `Some`; ignored otherwise. The static
    /// host must send `Content-Encoding: gzip` on these responses for
    /// the browser to inflate them transparently.
    pub gzip: bool,
    /// Emit precompressed `.br` SIBLINGS (`foo.wasm` → `foo.wasm.br`,
    /// original kept) for every compressible file in the staged
    /// bundle, using brotli q11. Only meaningful when
    /// `bundle_out_dir` is `Some`. Unlike `gzip` (which rewrites
    /// bytes in place for fixed-header hosts), siblings are the
    /// standard static-host shape: nginx `brotli_static on`, Caddy
    /// `file_server precompressed`, and CDN edges serve the `.br`
    /// when the client sends `Accept-Encoding: br` and fall back to
    /// the original otherwise. Runs BEFORE the in-place gzip pass so
    /// the `.br` is always encoded from the original bytes. The CLI
    /// defaults this ON for release bundles (brotli q11 beats
    /// gzip -9 by ~20% on wasm); `--no-brotli` opts out.
    pub brotli: bool,
    /// Strip panic machinery (`-Z build-std-features=panic_immediate_abort`).
    /// Every panic becomes a bare `unreachable` trap with no message.
    /// Requires a nightly toolchain + the `rust-src` component and
    /// recompiles std from source. Only honored alongside `release`
    /// (the CLI flips `release` on when this is set). The dev loop
    /// always leaves this `false`.
    pub strip_panics: bool,
    /// Enable `backend-web/hydrate`. Compile in the in-place hydration
    /// machinery (cursor + remount bookkeeping + per-primitive
    /// `hydrate_next` paths + the divergence-diagnostic) so the bundle
    /// can adopt SSR/SSG HTML on boot instead of clearing it. SPA-only
    /// builds (`idealyst build --web` without `--ssg`/`--ssr`) leave
    /// this `false` to shave the machinery out of the wasm. Set to
    /// `true` when SSG/SSR is being built alongside web — the
    /// CLI does this automatically.
    pub hydrate: bool,
    /// Zero chunk-only data symbols `>= min_bytes` in the main bundle.
    /// `None` disables. `Some(min)` recovers significant bytes
    /// (≈400 KB gzipped on a wgpu-sim-bearing app like the website)
    /// when there's a heavy lazy chunk that pulled big static tables
    /// into the wasm. `min` matters: the heuristic call graph
    /// misclassifies small vtables as chunk-only and zeroing them
    /// triggers null-function traps at runtime. `Some(24)` is the
    /// verified-safe floor on the website example; the CLI defaults
    /// to that for release web builds.
    pub prune_dead_data_min: Option<usize>,
    /// Preminted styles: run the ephemeral native style-dump build
    /// (every `stylesheet!` in the app graph emits its full variant
    /// space as CSS into `pkg/premint.css`) and compile the wasm with
    /// `--cfg idealyst_premint`, so all-constant style applications
    /// ship as build-time class references instead of invoking the
    /// runtime style engine. Pair with `default-features = false` on
    /// backend-web (dropping `style-dynamic`) to remove the engine
    /// from the bundle entirely. Opt-in while the parity soak is
    /// running. Composes with `hydrate`: the SSR/SSG server is built
    /// with the same premint cfgs (build-ssr), so both sides stamp
    /// identical `iy-*` classes and adoption stays clean.
    pub premint: bool,
    /// Run `wasm-split` over the bindgened module. `idealyst build`
    /// defaults to `true` (`--no-split` opts out); `idealyst dev` defaults
    /// to `false` (`--split` opts in), because lazy loading is a
    /// deploy-time optimization and the splitter is a per-save cost that
    /// scales with the whole module.
    ///
    /// Off does not remove lazy boundaries; it declines to *extract*
    /// them. The bodies ship in the main module and their loaders resolve
    /// on a microtask instead of a network round trip, so a
    /// `#[component(lazy)]` still mounts (its `loading` state just barely
    /// flashes). See [`write_inline_split_loader`] for how the imports
    /// the macro emitted get answered without a chunk.
    ///
    /// The flag changes the whole pipeline, not just one pass. A
    /// splitting build emits relocations from rustc (and, in hybrid mode,
    /// runs wasm-bindgen with `--keep-lld-exports --no-demangle`) so the
    /// splitter can match references — which also pins every export as a
    /// GC root, so the splitter is then the only thing that compacts the
    /// module. A non-splitting build emits no relocations; in hybrid mode
    /// wasm-bindgen's own dead-code pass and debug-strip do the compaction,
    /// in own mode LLD's `--gc-sections` already did and the glue pass
    /// strips DWARF. Measured on CrewForge in hybrid mode (a 217 MB dev
    /// module with relocations, 157 MB without; interleaved UI-edit
    /// rebuilds):
    ///
    /// ```text
    ///            post-cargo passes      served wasm
    /// split      21-42 s                68.7 MB
    /// no-split    6-10 s                79.1 MB   (bindgen + neutralize only)
    /// ```
    ///
    /// So off buys most of the packaging tail and costs ~15% of served
    /// bytes, which the browser compiles on every reload. That only holds
    /// because a non-splitting build also drops the relocations and the
    /// pinned exports: with them it served 113.7 MB.
    pub wasm_split: bool,
    /// Where the build reports: each stage as it starts and ends, cargo's
    /// progress and diagnostics, and the build's own log lines.
    /// `Reporter::default()` prints them to stderr as plain lines.
    pub reporter: dev_events::Reporter,
}

/// How much debug information the wasm carries.
///
/// wasm has no split-debuginfo: DWARF cannot live in a sidecar file, so
/// every byte of it ships inside the module and every post-cargo pass
/// (wasm-bindgen, wasm-split, staging, and the browser's own compile on
/// reload) pays for it. Cargo's dev default is `debug = 2` — measured on
/// `websites/website`, 173 MB of a 298 MB debug module, and 7.7s of a
/// single wasm-bindgen run. Release carries none (`debug = 0`).
///
/// Panic *messages* keep their `file:line` at every level here: those are
/// `#[track_caller]` `Location` strings in live `.rodata`, not debug info
/// (the release path's `remap_path_flags` exists precisely because
/// `wasm-opt --strip-debug` can't reach them). What the levels change is
/// what a DWARF-aware debugger can do with a *stack frame*.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DebugInfo {
    /// Line tables only — stack frames still symbolize to source lines,
    /// but locals and types are gone. The default for dev builds: it is
    /// what makes a panic trace readable, at a fraction of the bytes.
    #[default]
    LineTables,
    /// Cargo's dev default (`debug = 2`). Full DWARF — variable and type
    /// inspection in a wasm-aware debugger. `--debuginfo full`.
    Full,
    /// No debug info at all. Panic messages still name their source
    /// location; stack frames do not symbolize. `--debuginfo none`.
    ///
    /// A dev build without the hot-patch tier also drops the `name`
    /// section from the served module ([`strips_name_section`]), so a
    /// browser stack frame reads `wasm-function[N]`. The hot-patch tier
    /// keeps it whatever the level: it pairs base and patch by name.
    None,
}

/// Whether a build serves its modules without the `name` section.
///
/// The `name` section is what the browser's stack traces and profiler
/// show function names from, and on a large dev module it is half the
/// bytes (CrewForge: 130 MB of 263 MB), all fetched and compiled on
/// every page load. It is dropped only when the build asked for no debug
/// info ([`DebugInfo::None`]) and nothing downstream reads it:
///
/// * the hot-patch tier pairs base and patch functions by their names in
///   the served base (`hotpatch_wasm`), so a hot-patch base keeps it;
/// * release keeps it through cargo for wasm-split's call-graph matching,
///   and `wasm-opt` drops it at the end on its own.
///
/// `idealyst test`'s lean build (`idealyst dev --lean`) is the caller this
/// exists for: no hot-patch tier, `--debuginfo none`.
pub fn strips_name_section(release: bool, hot_patch: bool, debuginfo: DebugInfo) -> bool {
    !release && !hot_patch && debuginfo == DebugInfo::None
}

impl DebugInfo {
    /// The value cargo's `debug` profile key takes.
    fn cargo_value(self) -> &'static str {
        match self {
            DebugInfo::LineTables => "\"line-tables-only\"",
            DebugInfo::Full => "2",
            DebugInfo::None => "0",
        }
    }

    /// Parse the `--debuginfo` CLI value.
    pub fn from_cli(value: &str) -> Result<Self> {
        match value {
            "line-tables" | "line-tables-only" => Ok(DebugInfo::LineTables),
            "full" => Ok(DebugInfo::Full),
            "none" => Ok(DebugInfo::None),
            other => anyhow::bail!(
                "unknown --debuginfo `{other}` (expected `line-tables`, `full`, or `none`)"
            ),
        }
    }
}

/// Optimization posture for DEV (non-release) web builds.
///
/// [`Optimized`][Self::Optimized] is the default. [`Fast`][Self::Fast]
/// wins only with incremental compilation off.
///
/// `profile.dev.package."*"` does not match workspace members, so under
/// `Optimized` framework crates compile at the workspace `[profile.dev]`
/// (`opt-level = "z"` here). Dropping them to `opt-level = 0` makes cargo
/// cheaper but inflates the module ~37% (41.9 MB vs 30.5 MB on
/// `charts-demo`), and wasm-bindgen / wasm-split are O(module size) on
/// every rebuild. End-to-end, warm target dir, two rounds:
///
/// | edit | `Fast` | `Optimized` |
/// |---|---|---|
/// | framework crate | 8.66s / 6.87s | **4.52s / 5.70s** |
/// | leaf app crate | 4.90s / 5.63s | **3.37s / 3.16s** |
///
/// With incremental compilation off (after `cargo clean`, or with
/// `CARGO_INCREMENTAL=0`) the cargo half dominates — a framework-crate
/// edit measured 7.33s under `Fast` vs 14.19s under `Optimized` — and
/// `Fast` wins. A slow incremental build can also be a target dir shared
/// across configurations that evict each other; [`config_key`] gives each
/// configuration its own dir, so check that before reaching for
/// `--dev-opt fast`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DevOpt {
    /// Workspace members inherit the workspace's own `[profile.dev]`,
    /// registry dependencies at `opt-level = 3`. Default: smaller module,
    /// and the post-cargo passes that run on every rebuild are cheaper
    /// because of it.
    #[default]
    Optimized,
    /// App + framework crates at `opt-level = 0`, registry dependencies
    /// at `1`. Cheaper cargo, ~37% larger module. Wins only when
    /// incremental compilation is off — see the type docs.
    /// `--dev-opt fast`.
    Fast,
    /// Registry dependencies at `opt-level = 3`, as [`Self::Optimized`],
    /// and the workspace members (the app, and a path-sourced framework)
    /// at this `opt-level` (0–3) whatever the workspace's `[profile.dev]`
    /// says. Debug assertions and overflow checks stay as the dev profile
    /// has them. `idealyst test --optimized` builds its app this way
    /// (`idealyst dev --optimized`): a run's pages spend most of their CPU
    /// in the app's own code, which the other postures leave to the
    /// workspace's setting, usually unoptimized.
    App(u8),
}

impl DevOpt {
    /// Stable identity for [`config_key`].
    ///
    /// MUST NOT be the enum discriminant. Hashing `self as u8` ties the
    /// target-dir key to declaration ORDER, so reordering the variants
    /// silently hands one posture the other's directory — a full,
    /// unexplained rebuild of the framework the next time either is used,
    /// exactly the failure `config_key` exists to prevent.
    fn key_tag(self) -> &'static str {
        match self {
            DevOpt::Optimized => "opt-optimized",
            DevOpt::Fast => "opt-fast",
            DevOpt::App(0) => "opt-app-0",
            DevOpt::App(1) => "opt-app-1",
            DevOpt::App(2) => "opt-app-2",
            DevOpt::App(_) => "opt-app-3",
        }
    }

    /// Parse the `--dev-opt` CLI value.
    pub fn from_cli(value: &str) -> Result<Self> {
        match value {
            "fast" => Ok(DevOpt::Fast),
            "optimized" => Ok(DevOpt::Optimized),
            other => anyhow::bail!("unknown --dev-opt `{other}` (expected `fast` or `optimized`)"),
        }
    }
}

/// The wasm import-module string `#[wasm_split]` (what
/// `#[component(lazy)]` expands to) names for its loader, and therefore
/// the marker that tells us a module has split points at all.
const WASM_SPLIT_LOADER: &str = "./__wasm_split.js";

#[derive(Debug)]
pub struct BuildArtifact {
    /// The `pkg/` the dev server / static serve points at: the staged
    /// bundle's `pkg/` when `bundle_out_dir` was set, else
    /// `<project>/pkg/`.
    pub pkg_dir: PathBuf,
    /// The per-app staging dir (`<wrapper root>/<app>/web`) holding the
    /// packaged `pkg/` and the premint dump crate. Not a crate itself;
    /// the name follows `FrameworkSource::wrapper_root`.
    pub wrapper_dir: PathBuf,
    /// Path to the staged static-site bundle, when `bundle_out_dir`
    /// was set on the build options. `None` otherwise.
    pub bundle_dir: Option<PathBuf>,
    /// File name (within the bundle's `pkg/`) of the content-hashed
    /// entry-point JS shim, e.g. `website.3f9a12bc44d0e1a7.js`. Set
    /// when a bundle was staged (staging fingerprints the pkg);
    /// `None` on the dev-loop path, whose pkg keeps plain names and
    /// is served with `Cache-Control: no-store`.
    pub entry_js: Option<String>,
    /// Whether this build ran the post-cargo passes (wasm-bindgen,
    /// wasm-split, wasm-opt) — i.e. whether `pkg/` may differ from the
    /// previous build's. `false` means cargo left the `.wasm` untouched
    /// and the passes were skipped; the staged bundle was refreshed from
    /// the existing `pkg/`, so nothing downstream needs to reload.
    pub wasm_changed: bool,
    /// The wasm module the BROWSER runs — the packaged
    /// `pkg/<lib>_bg.wasm` (in hybrid mode, after wasm-bindgen and the
    /// command-export neutralize pass).
    ///
    /// The hot-patch tier reads its function table from here and nowhere
    /// else: packaging rewrites the module, so a table index
    /// taken from cargo's own artifact names a different function than
    /// the one the page will call.
    pub served_wasm: PathBuf,
    /// Where this build's captured rustc invocations were written, when
    /// the hot-patch tier was armed. `None` otherwise.
    pub captures_dir: Option<PathBuf>,
    /// The symbol-alias map read from the LINKED module, when the
    /// hot-patch tier was armed. `None` otherwise.
    ///
    /// Written during base prep and not recoverable later: it comes from
    /// the `linking` section's function indices, which base prep drops
    /// (and wasm-bindgen, in hybrid mode, renumbers). See [`hotpatch_aliases`].
    pub symbol_aliases: Option<PathBuf>,
    /// The base's data-symbol addresses, read from the LINKED module
    /// beside [`Self::symbol_aliases`], when the hot-patch tier was armed.
    /// The served base has no `linking` section left to read them from.
    pub data_symbols: Option<PathBuf>,
    /// The local packages this build compiled, read from its cargo
    /// messages. `None` when cargo did not run ([`restage`]); the caller
    /// then knows only what `cargo metadata` over-approximates.
    pub local_packages: Option<LocalPackages>,
}

/// The primitive names a `builtin_set!` keep-list accepts — one per
/// method on `runtime_vocabulary::BuiltinSet`. Only [`resolve_primitive_set`]
/// reads it; nothing checks it against the trait.
pub const SELECTABLE_PRIMITIVES: &[&str] = &[
    "view",
    "text",
    "button",
    "pressable",
    "image",
    "icon",
    "link",
    "toggle",
    "slider",
    "activity_indicator",
    "text_input",
    "text_area",
    "scroll_view",
    "repeat",
    "lazy",
    "virtualizer",
    "graphics",
    "portal",
    "presence",
    "nav",
];

/// Presets accepted in place of an explicit list.
const PRIMITIVE_PRESETS: &[(&str, &[&str])] = &[
    // "Just the core framework": the reactive kernel, scene model, style
    // engine and backend, with nothing composable on top.
    ("core", &["view", "text"]),
    ("all", SELECTABLE_PRIMITIVES),
];

/// Normalize a `--primitives` spec into a concrete keep-list, or `None`
/// for "every builtin" (the flag's absence).
///
/// Accepts a preset (`core`, `all`) or an explicit comma-separated list.
/// An unknown name is rejected here, with the valid set in the message —
/// the alternative is a `no rules expected this token` error pointing
/// into a generated file the user never wrote.
pub fn resolve_primitive_set(spec: Option<&[String]>) -> Result<Option<Vec<String>>> {
    let Some(spec) = spec else { return Ok(None) };

    let requested: Vec<String> = spec
        .iter()
        .flat_map(|s| s.split(','))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if requested.is_empty() {
        anyhow::bail!(
            "--primitives was given no names. Pass a preset (`core`, `all`) or a \
             comma-separated list, e.g. `--primitives view,text,button`. Omit the \
             flag entirely to register every builtin."
        );
    }

    if requested.len() == 1 {
        if let Some((_, preset)) = PRIMITIVE_PRESETS
            .iter()
            .find(|(name, _)| *name == requested[0])
        {
            return Ok(Some(preset.iter().map(|s| s.to_string()).collect()));
        }
    }

    let mut keep: Vec<String> = Vec::new();
    for name in requested {
        if !SELECTABLE_PRIMITIVES.contains(&name.as_str()) {
            anyhow::bail!(
                "--primitives: `{name}` is not a builtin primitive.\n\n\
                 Valid names: {}\n\
                 Presets: {}\n\n\
                 Note `overlay` / `anchored_overlay` are compositions over \
                 `portal`, and `flat_list` is `virtualizer` — select those \
                 spellings instead.",
                SELECTABLE_PRIMITIVES.join(", "),
                PRIMITIVE_PRESETS
                    .iter()
                    .map(|(n, _)| *n)
                    .collect::<Vec<_>>()
                    .join(", "),
            );
        }
        if !keep.contains(&name) {
            keep.push(name);
        }
    }
    Ok(Some(keep))
}

/// Directory (under the framework target root, beside the
/// `idealyst-web-<key>` dirs) recording which key each build slot last
/// used. See [`record_web_key`].
pub const WEB_KEYS_DIR: &str = "idealyst-web-keys";

/// The build "slot" a web build occupies: one per app, dev vs release,
/// with and without the hot-patch tier. A slot holds one live
/// `idealyst-web-<key>` dir at a time — when its key moves (a `--premint`
/// toggle, a feature change, a debuginfo change), the previous dir is
/// superseded.
///
/// Release and hot-patch are separate slots, not part of what can be
/// superseded, because they are the configurations a developer genuinely
/// alternates between (`idealyst dev` vs `idealyst build --release`);
/// treating them as one slot would delete a warm dir on every switch.
/// An optimized build ([`DevOpt::App`], `idealyst test --optimized`) is a
/// slot of its own for the same reason: a project that runs its suite
/// both lean and optimized keeps both builds warm, and its optimized build
/// is what a CI box caches and restores (#3381).
pub fn web_key_slot(app: &str, opts: &BuildOptions) -> String {
    format!(
        "{app}.{}{}{}",
        if opts.release { "release" } else { "dev" },
        if opts.hot_patch { ".hotpatch" } else { "" },
        if matches!(opts.dev_opt, DevOpt::App(_)) && !opts.release { OPTIMIZED_SLOT_SUFFIX } else { "" },
    )
}

/// What an optimized build's slot name ends in ([`web_key_slot`]).
const OPTIMIZED_SLOT_SUFFIX: &str = ".optimized";

/// The keys the optimized slots under `root` record: dirs
/// [`trim_web_builds`] keeps beside its usual two, one per app at most
/// (a slot holds one dir).
fn optimized_web_keys(root: &Path) -> std::collections::HashSet<String> {
    fs::read_dir(root.join(WEB_KEYS_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(OPTIMIZED_SLOT_SUFFIX))
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .map(|k| k.trim().to_string())
        .filter(|k| is_web_key(k))
        .collect()
}

/// Keys some slot under `root` currently records — the `idealyst-web-<key>`
/// dirs that are live. Anything else under `root` is superseded or was
/// built by a CLI that predates the records.
pub fn referenced_web_keys(root: &Path) -> std::collections::HashSet<String> {
    fs::read_dir(root.join(WEB_KEYS_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .map(|k| k.trim().to_string())
        .filter(|k| is_web_key(k))
        .collect()
}

/// What a [`WEB_KEYS_DIR`] record's name ends in when it holds the key of an
/// app's CONFIGURED build rather than the key a slot last built with. See
/// [`protect_configured_build`].
const CONFIGURED_RECORD_SUFFIX: &str = ".configured";

/// Keep `configured`'s dir from being retired, for the project at
/// `project_dir`, whatever key its slot moves to: a one-off `--debuginfo full`
/// must not delete the build the project's `[package.metadata.idealyst.dev]`
/// describes, the one the next plain `idealyst dev` wants.
///
/// A record beside the slot records, so [`referenced_web_keys`] counts it and
/// `idealyst clean --stale` keeps the dir too. The app's previous such record
/// goes first: a project that changes or drops its configuration no longer
/// pins the old directory, which then retires like any other. With `None` (no
/// configuration) that removal is all that happens, and the common case of no
/// record reads one directory.
///
/// `session` locates the target root; `configured` gives the key and slot.
pub fn protect_configured_build(project_dir: &Path, configured: Option<&BuildOptions>, session: &BuildOptions) {
    let Ok(project_dir) = fs::canonicalize(project_dir) else { return };
    let Ok(manifest) = parse_manifest(&project_dir) else { return };
    let Some(root) = web_target_dir(&project_dir, session).parent().map(Path::to_path_buf) else { return };
    let record = configured.map(|c| {
        (format!("{}{CONFIGURED_RECORD_SUFFIX}", web_key_slot(&manifest.name, c)), config_key(c, &project_dir))
    });
    set_configured_record(&root, &manifest.name, record.as_ref().map(|(slot, key)| (slot.as_str(), key.as_str())));
}

fn set_configured_record(root: &Path, app: &str, record: Option<(&str, &str)>) {
    let keys = root.join(WEB_KEYS_DIR);
    for entry in fs::read_dir(&keys).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let of_app = name.split('.').next() == Some(app) && name.ends_with(CONFIGURED_RECORD_SUFFIX);
        if of_app && record.is_none_or(|(slot, _)| slot != name) {
            let _ = fs::remove_file(entry.path());
        }
    }
    if let Some((slot, key)) = record {
        if fs::create_dir_all(&keys).is_ok() {
            let _ = fs::write(keys.join(slot), key);
        }
    }
}

/// The keys of the configured builds recorded under `root`.
fn configured_web_keys(root: &Path) -> std::collections::HashSet<String> {
    fs::read_dir(root.join(WEB_KEYS_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(CONFIGURED_RECORD_SUFFIX))
        .filter_map(|e| fs::read_to_string(e.path()).ok())
        .map(|k| k.trim().to_string())
        .filter(|k| is_web_key(k))
        .collect()
}

/// A key as [`config_key`] renders it: 8 lowercase hex digits. Checked
/// before a recorded key is turned into a path to delete.
fn is_web_key(k: &str) -> bool {
    k.len() == 8 && k.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Record that `slot` now builds with `key` under `root` (the framework
/// target root holding the `idealyst-web-*` dirs), and retire the dir the
/// slot used before if nothing else still uses it. Returns the retired dir.
///
/// Without this, every config change strands its previous
/// `idealyst-web-<key>` dir for good (CrewForge: a 2.6 GB dir three weeks
/// after its config moved on).
///
/// The previous dir is kept when it is the app's configured build
/// ([`protect_configured_build`]), when another slot still records its key
/// (in-tree examples share dirs: the key leaves out the app unless
/// hot-patching), or when a build holds its cargo locks; `idealyst clean
/// --stale` sweeps whatever no record references.
pub fn record_web_key(root: &Path, slot: &str, key: &str) -> Option<PathBuf> {
    let keys = root.join(WEB_KEYS_DIR);
    let record = keys.join(slot);
    let previous = fs::read_to_string(&record).ok().map(|k| k.trim().to_string());
    fs::create_dir_all(&keys).ok()?;
    fs::write(&record, key).ok()?;
    let previous = previous.filter(|p| p != key && is_web_key(p))?;
    let dir = root.join(format!("idealyst-web-{previous}"));
    // Before the shared-dir case below, which forgets this app's units: the
    // next session of the configuration is this app, and a sibling's prune
    // must not take them meanwhile.
    if configured_web_keys(root).contains(&previous) {
        return None;
    }
    if referenced_web_keys(root).contains(&previous) {
        // Another slot still builds there: keep the dir, but stop keeping
        // THIS app's units in it — its record would otherwise pin them
        // until it expired.
        let app = slot.split('.').next().unwrap_or(slot);
        build_ios::target_gc::forget_variant(&dir, &web_record_variant(app));
        return None;
    }
    if !dir.is_dir() {
        return None;
    }
    let _lease = build_ios::retention::exclusive(&dir)?;
    let locks = build_ios::target_gc::CargoBuildLocks::try_acquire_all(&dir)?;
    let removed = fs::remove_dir_all(&dir).is_ok();
    drop(locks);
    removed.then_some(dir)
}

/// Bound even keys that still have slot records (including departed apps).
/// The current build is most recent even when cargo found every unit fresh.
/// A running dev session holds its lease between cargo invocations.
fn trim_web_builds(root: &Path, current: &Path) {
    let _ = fs::write(current.join(".idealyst-last-use"), b"");
    let optimized = optimized_web_keys(root);
    let mut dirs = Vec::new();
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let dir = entry.path();
        if dir == current || !entry.file_type().is_ok_and(|t| t.is_dir())
            || !entry.file_name().to_string_lossy().strip_prefix("idealyst-web-").is_some_and(is_web_key)
            || entry.file_name().to_string_lossy().strip_prefix("idealyst-web-").is_some_and(|k| optimized.contains(k))
            || !build_ios::build_dirs::is_target_dir(&dir)
        {
            continue;
        }
        let last = dir.join(".idealyst-last-use").metadata().or_else(|_| entry.metadata());
        if let Ok(time) = last.and_then(|m| m.modified()) {
            dirs.push((time, dir));
        }
    }
    dirs.sort_unstable();
    // Keep the current key plus the most recently used other key.
    dirs.pop();
    for (_, dir) in dirs {
        let Some(_lease) = build_ios::retention::exclusive(&dir) else { continue };
        let Some(_locks) = build_ios::target_gc::CargoBuildLocks::try_acquire_all(&dir) else { continue };
        let _ = fs::remove_dir_all(dir);
    }
}

/// Incremental caches kept per crate name, per incremental dir, in a web
/// profile dir that has NO records (built by a CLI from before them) —
/// `idealyst clean --stale`'s fallback. A build prunes its own dir by its
/// records instead (see `build_inner`); only the `incremental-hotpatch`
/// entry applies to every build ([`WEB_HOTPATCH_INCREMENTAL_KEEP`]).
///
/// - `incremental/`: 2. A `Workspace`-sourced framework (in-tree examples)
///   shares one `idealyst-web-<key>` dir between every app with the same
///   build flags, and framework crates are path deps — so incremental —
///   with features that can differ per app. Two keeps the common
///   two-apps-alternating case warm; anything older is a superseded
///   graph.
/// - `incremental-hotpatch/`: 1. Hot-patch builds key their target dir on
///   the project path (one app per dir), and a replay compiles exactly the
///   hash the latest base build captured, so only the newest is live. A
///   replay that is creating the newest hash's dir right now is never at
///   risk: that dir is the newest by mtime.
pub const WEB_INCREMENTAL_KEEP: &[(&str, usize)] =
    &[("incremental", 2), ("incremental-hotpatch", 1)];

/// The recency trim every web build applies: only `incremental-hotpatch/`,
/// which no record can name. `incremental/` is pruned by the build's
/// records; [`WEB_INCREMENTAL_KEEP`] is the fallback for a web dir built
/// before records existed (`idealyst clean --stale`).
pub const WEB_HOTPATCH_INCREMENTAL_KEEP: &[(&str, usize)] = &[("incremental-hotpatch", 1)];

/// How long an app's record in a web target dir keeps its units without
/// a rebuild. Long enough that an app you come back to after a holiday is
/// still warm; short enough that an app deleted from the workspace stops
/// pinning a copy of its graph.
pub const WEB_RECORD_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 86_400);

/// The record name an app's web build uses in its target dir.
pub fn web_record_variant(app: &str) -> String {
    build_ios::target_gc::variant_key(app)
}

/// The cargo target dir a web build of `project_dir` with `opts` compiles
/// into: `<framework target dir>/idealyst-web-<config key>` (see
/// [`config_key`] for what the key separates).
///
/// Public so a caller running another build beside this one — the
/// full-stack dev loop builds the project's server concurrently — can
/// tell whether the two would contend for one target dir's lock. The dir
/// is keyed, so in practice they never do; the check keeps that true if
/// the layout changes.
pub fn web_target_dir(project_dir: &Path, opts: &BuildOptions) -> PathBuf {
    let project_dir = fs::canonicalize(project_dir).unwrap_or_else(|_| project_dir.to_path_buf());
    let key = config_key(opts, &project_dir);
    opts.source.cargo_target_dir(&project_dir).join(format!("idealyst-web-{key}"))
}

/// Build the user's project at `project_dir` for the web target.
///
/// Builds the app crate's own binary for `wasm32-unknown-unknown`, packages
/// it (own mode, or `wasm-bindgen` in hybrid mode — see the module docs;
/// plus `wasm-split`, and `wasm-opt` on release), and stages the `pkg/`
/// bundle into `project_dir/pkg/` and `dist/web`. No wrapper crate is
/// involved.
pub fn build(project_dir: &Path, opts: BuildOptions) -> Result<BuildArtifact> {
    build_inner(project_dir, opts, true)
}

/// The cargo half of [`build`] alone: the same command, flags and environment,
/// including the hot-patch capture wrapper, in the same target dir, and then
/// nothing. A dev session's check (`dev_reload`).
///
/// Nothing a page reads moves: no pass runs, `pkg/` and the staged bundle stay
/// as they are, no pass stamp is written and nothing is pruned. So the next
/// [`build`] finds cargo's work done and, because its module no longer matches
/// the stamp of the last completed passes ([`passes_skippable`]), packages and
/// publishes it. Comparing against what cargo found on entry would call that
/// "unchanged" and leave the page on the old bundle.
pub fn compile_only(project_dir: &Path, opts: BuildOptions) -> Result<()> {
    let project_dir = fs::canonicalize(project_dir)
        .with_context(|| format!("resolve project dir {}", project_dir.display()))?;
    let manifest = parse_manifest(&project_dir)?;
    let bin_name = manifest.name.clone();
    ensure_entry_point(&project_dir, &bin_name)?;
    let target_dir = web_target_dir(&project_dir, &opts);
    build_ios::retention::protect(&target_dir, false)?;
    cargo_build_wasm(
        &opts.reporter,
        &project_dir,
        &bin_name,
        &target_dir,
        opts.release,
        opts.wasm_split,
        opts.hot_patch,
        opts.debuginfo,
        opts.dev_opt,
        opts.strip_panics,
        opts.premint,
        opts.premint_only,
        opts.premint_report,
        opts.hydrate,
        &opts.user_features,
        &opts.source,
        &project_dir,
        manifest.app.web.plugin_components.as_deref(),
    )
    .map(drop)
}

/// Why [`restage`] refused: the packaged module is not cargo's current
/// output, so serving it without a build would serve something the last
/// build did not produce. The caller builds instead.
#[derive(Debug)]
pub struct RestageRefused(pub String);

impl std::fmt::Display for RestageRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RestageRefused {}

/// Stage the bundle the LAST build packaged, without running cargo: what
/// [`build`] does when cargo finds nothing to do and the packaging passes
/// are skipped, minus the cargo step.
///
/// For a dev session resuming the previous one's base (`dev_reload`'s
/// resume): the base and the patches on it are reused as they are, and a
/// cargo build would compile the patched sources into a NEW base —
/// correct, but a reload and the whole cost the resume exists to skip.
/// The caller is responsible for knowing nothing cargo reads has moved.
/// Refuses ([`RestageRefused`]) when the packaged module is not the one
/// cargo last produced — the passes never finished over it.
pub fn restage(project_dir: &Path, opts: BuildOptions) -> Result<BuildArtifact> {
    build_inner(project_dir, opts, false)
}

fn build_inner(project_dir: &Path, opts: BuildOptions, run_cargo: bool) -> Result<BuildArtifact> {
    let project_dir = fs::canonicalize(project_dir)
        .with_context(|| format!("resolve project dir {}", project_dir.display()))?;
    let manifest = parse_manifest(&project_dir)?;
    // The primitive set is declared in the manifest, where
    // `idealyst::entry!` reads it. Fail loudly on the flag rather than
    // silently drop the trim — it is worth ~35% of the bundle on a small
    // app.
    if let Some(list) = opts.primitives.as_deref() {
        anyhow::bail!(
            "`--primitives` is no longer a build flag — the primitive set is \
             part of the app's configuration now. Move it into the app's \
             Cargo.toml:\n\n    \
             [package.metadata.idealyst.app]\n    \
             primitives = [{}]\n\n\
             `idealyst::entry!` reads it and declares the `builtin_set!` in \
             your own crate.",
            list.iter()
                .map(|p| format!("\"{p}\""))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }

    // The app crate is the artifact. `bin_name` is the *binary* target's
    // name, which keeps hyphens (unlike `lib_name`, which cargo
    // underscores) because that's what rustc writes to disk.
    let bin_name = manifest.name.clone();
    ensure_entry_point(&project_dir, &bin_name)?;

    // Per-app staging: `pkg/` output and the premint dump crate.
    let build_dir = opts
        .source
        .wrapper_root(&project_dir)
        .join(&manifest.name)
        .join("web");
    // The wasm build gets its own target dir, KEYED BY the build config.
    // Not isolation for its own sake: it carries RUSTFLAGS the app's
    // native builds don't (`--emit-relocs`, `+simd128`, the premint
    // cfgs), so sharing a target dir with `cargo check` would invalidate
    // one fingerprint every time the other ran. Shared across apps under
    // one framework source so sibling apps still reuse dependency builds.
    //
    // The config key is what stops the far nastier version of the same
    // problem — see [`config_key`].
    let key = config_key(&opts, &project_dir);
    let target_dir = web_target_dir(&project_dir, &opts);
    build_ios::retention::protect(&target_dir, false)?;
    let reporter = opts.reporter.clone();
    reporter.log(
        "build-web",
        format!("target dir: {} ({})", target_dir.display(), config_summary(&opts)),
    );

    // The pipeline, ordered by what the splitter (`wasm-carve`) needs to
    // actually extract chunks:
    //
    //   1. `cargo build` with `-C link-args=--emit-relocs` (passed via
    //      `CARGO_ENCODED_RUSTFLAGS`) so the rustc-emitted wasm has the
    //      relocation info wasm-split needs to rewrite indirect calls.
    //   2. Glue extraction, then packaging: own mode writes `pkg/`
    //      directly; hybrid mode runs `wasm-bindgen --keep-lld-exports`
    //      so the LLD-emitted exports wasm-split's reachability walk
    //      uses to identify chunk-only code survive.
    //   3. `wasm-carve` rewrites the packaged wasm into a
    //      lean base + per-chunk wasms + a `__wasm_split.js` loader.
    //      Skippable with `--no-split`. Not skipped by default even
    //      when there is nothing to extract: outside release this is
    //      also the only pass that compacts the module, so skipping it
    //      trades packaging time for a much larger served wasm.
    //   4. `wasm-opt -Oz` runs LAST, per-file, on the base + every
    //      chunk. Run before the split it mangles the symbols wasm-split
    //      matches on, and the chunks come out empty.
    let wrapper_pkg = build_dir.join("pkg");
    let original_wasm = target_dir
        .join("wasm32-unknown-unknown")
        .join(if opts.release { "release" } else { "debug" })
        .join(format!("{bin_name}.wasm"));
    // premint × hydrate compose: the SSR/SSG server binary is built
    // with the same `--cfg idealyst_premint*` posture (build-ssr injects
    // the cfgs and its wrapper links premint.css + arms the minted-class
    // guard), so server and client stamp identical deterministic `iy-*`
    // classes and hydration's `classList.add` re-stamp is a no-op.
    // Everything after `cargo` is O(module size) and blind to whether
    // cargo actually produced a new module — see [`passes_skippable`].
    let stamp_file = build_dir.join(format!(".wasm-stamp-{key}"));
    let passes = passes_key(&opts);
    let before = WasmStamp::of(&original_wasm, passes);
    let mut timings = BuildTimings::new(&reporter);
    // What the build consisted of, for the post-build prune (`target_gc`):
    // incremental mtimes before it, its unit messages after.
    let mut built_units: Option<(build_ios::target_gc::IncrementalSnapshot, build_ios::target_gc::CargoUnits)> =
        None;
    let mut local_packages: Option<LocalPackages> = None;
    // Same-named apps share this dir's app units unless one cleans them
    // (#3777; see `app_owner`). Held through the cargo build.
    let _app_claim;
    if run_cargo {
        let toolchain = opts
            .strip_panics
            .then(|| std::env::var("IDEALYST_NIGHTLY").unwrap_or_else(|_| default_nightly_toolchain()));
        let (claim, owner) = app_owner::claim(&target_dir, &manifest.name, &project_dir, || {
            app_owner::clean_app_units(
                &project_dir,
                &target_dir,
                &manifest.name,
                TARGET_TRIPLE,
                opts.release,
                toolchain.as_deref(),
            )
        })?;
        if let app_owner::Owner::Other(previous) = &owner {
            reporter.log(
                "build-web",
                format!(
                    "`{}` was last built here by {}; rebuilding this project's crate",
                    manifest.name,
                    previous.display()
                ),
            );
        }
        _app_claim = claim;
    } else if app_owner::owner(&target_dir, &manifest.name, &project_dir)? != app_owner::Owner::This {
        return Err(RestageRefused(format!(
            "the last `{}` build in {} may be another project's",
            manifest.name,
            target_dir.display()
        ))
        .into());
    }
    if run_cargo {
        let gc_before = build_ios::target_gc::IncrementalSnapshot::take(&target_dir);
        let messages = timings.time("cargo", || {
            cargo_build_wasm(
                &reporter,
                &project_dir,
                &bin_name,
                &target_dir,
                opts.release,
                opts.wasm_split,
                opts.hot_patch,
                opts.debuginfo,
                opts.dev_opt,
                opts.strip_panics,
                opts.premint,
                opts.premint_only,
                opts.premint_report,
                opts.hydrate,
                &opts.user_features,
                &opts.source,
                &project_dir,
                manifest.app.web.plugin_components.as_deref(),
            )
        })?;
        let mut units = build_ios::target_gc::CargoUnits::default();
        for m in &messages {
            units.absorb(m);
        }
        built_units = Some((gc_before, units));
        local_packages = Some(LocalPackages::from_messages(&messages));
    }
    let after = WasmStamp::of(&original_wasm, passes);
    let outputs_present = wrapper_pkg
        .join(format!("{}_bg.wasm", manifest.lib_name))
        .is_file()
        && wrapper_pkg
            .join(format!("{}.js", manifest.lib_name))
            .is_file();
    let skip_passes = passes_skippable(
        before.as_ref(),
        after.as_ref(),
        WasmStamp::read(&stamp_file).as_ref(),
        outputs_present,
    );
    if !run_cargo && !skip_passes {
        return Err(RestageRefused(format!(
            "the packaged {bin_name} module is not cargo's last output (the passes never \
             finished over it)"
        ))
        .into());
    }
    if skip_passes {
        let bytes = after.as_ref().map(|s| s.len).unwrap_or(0);
        reporter.log(
            "build-web",
            format!(
                "{}.wasm unchanged since the last build ({bytes} bytes, same mtime) — \
                 wasm-bindgen / wasm-split skipped, restaging the existing pkg/",
                bin_name,
            ),
        );
        timings.record("passes-skipped", std::time::Duration::ZERO);
    } else {
        package_passes(
            &reporter,
            &mut timings,
            &original_wasm,
            &wrapper_pkg,
            &bin_name,
            &manifest.lib_name,
            &Passes {
                release: opts.release,
                wasm_split: opts.wasm_split,
                hot_patch: opts.hot_patch,
                prune_dead_data_min: opts.prune_dead_data_min,
                strip_names: strips_name_section(opts.release, opts.hot_patch, opts.debuginfo),
            },
        )?;
        // Recorded only after every pass succeeded, so a build that died
        // mid-bindgen can never be mistaken for a finished one.
        if let Some(after) = &after {
            after.write(&stamp_file, &reporter);
        }
        // `pkg/` is one directory across keys, and it now holds this key's
        // output: another key's stamp would pass it off as its own on the way
        // back (`--debuginfo full`, then a plain session whose kept target dir
        // finds its module unchanged) and serve this build's bundle.
        clear_other_pass_stamps(&build_dir, &stamp_file);
    }

    if opts.premint {
        // Native dump build → `pkg/premint.css`. Written into the
        // build's pkg BEFORE staging/sync so both the staged bundle and
        // the in-project `pkg/` carry it, and before `fingerprint_pkg`
        // so it gets content-addressed with the rest of the bundle.
        let css = timings
            .time("premint-dump", || {
                premint::generate_and_run_dump(
                    &reporter,
                    &build_dir,
                    &project_dir,
                    &opts.source,
                    &manifest,
                )
            })
            .with_context(|| "premint style dump")?;
        fs::write(wrapper_pkg.join(premint::PREMINT_CSS_NAME), &css).with_context(|| {
            format!("write {}", wrapper_pkg.join(premint::PREMINT_CSS_NAME).display())
        })?;
        reporter.log(
            "build-web",
            format!(
                "premint: {} bytes of preminted CSS → pkg/{}",
                css.len(),
                premint::PREMINT_CSS_NAME,
            ),
        );
    }

    let stage_start = timings.begin("stage+fingerprint");
    let (pkg_dir, bundle_dir, entry_js) = if let Some(out) = opts.bundle_out_dir.as_ref() {
        let staged = stage_web_bundle(
            &reporter,
            &project_dir,
            &manifest,
            &wrapper_pkg,
            out,
            &build_dir,
            &StageOptions {
                gzip: opts.gzip,
                brotli: opts.brotli,
                robot_relay_url: opts.robot_relay_url.clone(),
                runtime_server_url: opts.runtime_server_url.clone(),
                head_script: opts.head_script.clone(),
            },
        )?;
        (staged.pkg_dir, Some(staged.dir), Some(staged.entry_js))
    } else {
        let project_pkg = project_dir.join("pkg");
        sync_pkg_dir(&wrapper_pkg, &project_pkg).with_context(|| {
            format!("sync {} → {}", wrapper_pkg.display(), project_pkg.display())
        })?;
        if opts.premint {
            // No staging → no index rewriting; the project's own
            // index.html must link the sheet itself.
            reporter.log(
                "build-web",
                format!(
                    "premint: add <link rel=\"stylesheet\" \
                     href=\"pkg/{}\"> to your index.html <head>",
                    premint::PREMINT_CSS_NAME,
                ),
            );
        }
        (project_pkg, None, None)
    };

    timings.record("stage+fingerprint", stage_start.elapsed());
    timings.report();

    // Prune what this build superseded. Every rehash of a crate (a
    // framework release, `cargo update`, a feature change) leaves the old
    // units AND a dead incremental cache behind, and rustc only ever cleans
    // inside the hash it is compiling. Measured in CrewForge (2026-10-08):
    // 12 and 19 dead caches for `crewforge_main` in `incremental/` and the
    // hot-patch replay's `incremental-hotpatch/`, ~10 GB per dir before an
    // outside GC.
    //
    // Exact, from records (`target_gc`): this build records its units under
    // the app's name, and the prune keeps the union of every app's record —
    // in-tree examples share one `idealyst-web-<key>` dir per config. A
    // record not refreshed in `WEB_RECORD_TTL` stops counting (an app
    // deleted or moved). `incremental-hotpatch/` has no record (the replay
    // writes it outside cargo), so it keeps its newest cache per crate.
    // Never fatal; a profile whose build is running is skipped.
    if let Some((gc_before, units)) = &built_units {
        let spec = build_ios::target_gc::BuildSpec {
            target_dir: &target_dir,
            triple: Some(TARGET_TRIPLE),
            release: opts.release,
            variant: web_record_variant(&manifest.name),
            record_ttl: Some(WEB_RECORD_TTL),
        };
        let report = build_ios::target_gc::record_and_prune_or_log(&spec, units, gc_before);
        if let Some(summary) = report.summary() {
            reporter.log("build-web", summary);
        }
    }
    let pruned = build_ios::target_gc::prune_incremental_dirs(&target_dir, WEB_HOTPATCH_INCREMENTAL_KEEP);
    if pruned > 0 {
        reporter.log("build-web", format!("removed {pruned} superseded hot-patch incremental cache dir(s)"));
    }
    if let Some(parent) = target_dir.parent() {
        if let Some(retired) = record_web_key(parent, &web_key_slot(&manifest.name, &opts), &key) {
            reporter.log(
                "build-web",
                format!("removed {}: this app's {} build moved to {}", retired.display(),
                    if opts.release { "release" } else { "dev" }, target_dir.display()),
            );
        }
        trim_web_builds(parent, &target_dir);
    }

    let served_wasm = served_wasm_path(&wrapper_pkg, &manifest.lib_name);
    Ok(BuildArtifact {
        wasm_changed: !skip_passes,
        served_wasm,
        captures_dir: opts.hot_patch.then(|| captures_dir(&target_dir)),
        symbol_aliases: opts
            .hot_patch
            .then(|| original_wasm.with_extension("aliases.tsv")),
        data_symbols: opts
            .hot_patch
            .then(|| original_wasm.with_extension("datasyms.tsv")),
        pkg_dir,
        wrapper_dir: build_dir,
        bundle_dir,
        entry_js,
        local_packages,
    })
}

/// Which packaging passes a build runs over cargo's module
/// ([`package_passes`]).
struct Passes {
    release: bool,
    wasm_split: bool,
    hot_patch: bool,
    prune_dead_data_min: Option<usize>,
    /// Drop the `name` and DWARF sections from every served module
    /// ([`strips_name_section`]). Never set with `hot_patch`.
    strip_names: bool,
}

/// The packaging passes over cargo's linked module, in the order the
/// splitter needs (see [`build_inner`]): glue extraction, then own-mode
/// packaging or wasm-bindgen (hybrid), then the split (or the inline
/// split loader), then `wasm-opt` on release. Writes `pkg_dir`.
fn package_passes(
    reporter: &dev_events::Reporter,
    timings: &mut BuildTimings,
    original_wasm: &Path,
    wrapper_pkg: &Path,
    bin_name: &str,
    lib_name: &str,
    p: &Passes,
) -> Result<()> {
    // web-glue (backend-web's bindings) rides in the linked module:
    // snippets in its `./__idealyst_glue.js` import names, the runtime
    // and JS modules in a custom section. Pull it out FIRST, so
    // everything downstream sees short `g<N>` imports and no glue
    // section — and learn whether anything in the app still uses
    // wasm-bindgen, which decides the rest of the pipeline. See
    // `own_glue`'s module docs.
    //
    // A hot-patch base reads cargo's module ONCE: the bytes feed the
    // extraction here and the base prep below, and the base's symbol
    // tables (aliases, data symbols — read from the `linking` section
    // the prep drops) are pulled on their own threads meanwhile —
    // inline they are a second read of the whole module and two serial
    // parses inside `hotpatch-base-prep` (CrewForge: 1.18 s of a 2.75 s
    // floor).
    let linked = if p.hot_patch {
        let bytes = fs::read(original_wasm)
            .with_context(|| format!("read {}", original_wasm.display()))?;
        Some(std::sync::Arc::new(bytes))
    } else {
        None
    };
    let mut base_symbols = linked.as_ref().map(|l| BaseSymbols::start(l.clone(), original_wasm));
    let extracted = timings
        .time("glue-extract", || match &linked {
            Some(bytes) => own_glue::extract_bytes(bytes),
            None => own_glue::extract_for_build(original_wasm),
        })
        .with_context(|| "web-glue extraction")?;
    let own_glue::Extracted { mode, glue, .. } = extracted;
    match (&mode, &glue.wasm_bindgen) {
        (own_glue::Mode::Hybrid, Some(why)) => reporter.log(
            "build-web",
            format!(
                "hybrid mode: {bin_name}.wasm carries wasm-bindgen metadata ({why}) — \
                 running the wasm-bindgen CLI over it",
            ),
        ),
        _ => reporter.log(
            "build-web",
            format!(
                "own mode: {bin_name}.wasm carries no wasm-bindgen metadata — \
                 packaging with web-glue alone, no wasm-bindgen CLI",
            ),
        ),
    }
    match mode {
        own_glue::Mode::Own => {
            // Root every function in the element table, so a patch can
            // reach any of them by index (`hotpatch_base`). No GC runs
            // after it in own mode — the table is only what the patch
            // tier itself needs.
            let served = if let Some(symbols) = base_symbols.take() {
                timings.time("hotpatch-base-prep", || {
                    hotpatch_prepare_base(reporter, symbols, &glue.wasm, hotpatch_base::Flavor::Own)
                })?
            } else {
                glue.wasm.clone()
            };
            timings
                .time("glue-package", || {
                    own_glue::write_own_pkg(
                        &served,
                        &glue,
                        wrapper_pkg,
                        &lib_name,
                        own_glue::JsLayout::for_release(p.release),
                    )
                })
                .with_context(|| "write the own-mode pkg/")?;
        }
        own_glue::Mode::Hybrid => {
            // The stripped module goes to a SIBLING file, never over
            // cargo's own artifact. Cargo's freshness check is on mtime
            // and it does not hash what it produced: overwriting
            // `app.wasm` in place would leave a later build reusing a
            // module it considers fresh — with thousands of extra table
            // entries, after a hot-patch prep — and shipping it.
            let bindgen_input = if let Some(symbols) = base_symbols.take() {
                // Root every function in the element table BEFORE
                // wasm-bindgen runs. wasm-bindgen's dead-code pass keeps
                // only what the exports and the table reach — measured,
                // 2993 functions in and 560 out — so this is what decides
                // whether a patch can call anything at all.
                let prepared = timings.time("hotpatch-base-prep", || {
                    hotpatch_prepare_base(reporter, symbols, &glue.wasm, hotpatch_base::Flavor::Hybrid)
                })?;
                let path = original_wasm.with_extension("hotbase.wasm");
                fs::write(&path, prepared).with_context(|| format!("write {}", path.display()))?;
                path
            } else {
                let path = original_wasm.with_extension("glue.wasm");
                fs::write(&path, &glue.wasm).with_context(|| format!("write {}", path.display()))?;
                path
            };
            timings.time("wasm-bindgen", || {
                wasm_bindgen_build(
                    reporter,
                    &bindgen_input,
                    wrapper_pkg,
                    &lib_name,
                    p.wasm_split,
                    p.hot_patch,
                )
            })
            .with_context(|| "wasm-bindgen")?;
            own_glue::write_hybrid_glue_file(
                wrapper_pkg,
                &glue,
                &lib_name,
                own_glue::JsLayout::for_release(p.release),
            )
                .with_context(|| "write pkg/__idealyst_glue.js")?;
            // Rooting every function keeps wasm-bindgen's descriptor
            // machinery alive, and it emits no JS binding for the
            // `__wbindgen_placeholder__` import that machinery calls. Give
            // the leftovers a trapping body so the module can instantiate.
            if p.hot_patch {
                timings.time("hotpatch-strand-imports", || {
                    let path = wrapper_pkg.join(format!("{}_bg.wasm", lib_name));
                    let bindgened =
                        fs::read(&path).with_context(|| format!("read {}", path.display()))?;
                    match hotpatch_base::neutralize_unsupplied_imports(&bindgened)
                        .context("neutralizing the imports wasm-bindgen did not supply")?
                    {
                        Some(fixed) => {
                            reporter.log(
                                "build-web",
                                "hot-patch: gave wasm-bindgen's unsupplied imports a trapping body",
                            );
                            fs::write(&path, fixed)
                                .with_context(|| format!("write {}", path.display()))
                        }
                        None => Ok(()),
                    }
                })?;
            }
            timings.time("command-export-neutralize", || {
                neutralize_command_export_wrappers(reporter, wrapper_pkg, &lib_name)
            })
            .with_context(|| "wasm-bindgen command_export neutralize")?;
        }
    }
    if p.wasm_split {
        timings.time("wasm-split", || {
            run_wasm_split(
                reporter,
                original_wasm,
                wrapper_pkg,
                &lib_name,
                p.prune_dead_data_min,
            )
        })
        .with_context(|| "wasm-split post-build")?;
    } else {
        // `--no-split` means "bundle it anyway", not "drop it": the module
        // still declares whatever imports `#[wasm_split]` emitted, and an
        // unsatisfied import is a module the browser refuses to
        // instantiate. So read them back off the module and answer them
        // locally.
        let bindgened = wrapper_pkg.join(format!("{}_bg.wasm", lib_name));
        let imports = wasm_split_imports(
            &fs::read(&bindgened).with_context(|| format!("read {}", bindgened.display()))?,
        )
        .with_context(|| "wasm-split: scan for split-loader imports")?;
        // Stale chunks + loader from an earlier splitting build go FIRST —
        // `fingerprint_pkg` digests every file under pkg/ and `stage_bundle`
        // copies them, so an orphan would ship. This also clears the path
        // the inline loader is about to be written to.
        clear_wasm_split_artifacts(wrapper_pkg)
            .with_context(|| "wasm-split: clear stale chunk artifacts")?;
        if imports.is_empty() {
            reporter.log(
                "build-web",
                format!(
                    "wasm-split: skipped (--no-split); no lazy boundaries, \
                     {}_bg.wasm is what wasm-bindgen's own gc left",
                    lib_name,
                ),
            );
        } else {
            let inlined =
                write_inline_split_loader(wrapper_pkg, &lib_name, &imports)?;
            reporter.log(
                "build-web",
                format!(
                    "wasm-split: skipped (--no-split); {inlined} lazy \
                     boundary(ies) stay in {}_bg.wasm and resolve immediately",
                    lib_name,
                ),
            );
        }
    }
    if p.strip_names {
        // A hot-patch base read without its names pairs with nothing: every
        // patch would fail to link. `strips_name_section` never asks for
        // both; this keeps a future caller from doing it by hand.
        anyhow::ensure!(!p.hot_patch, "a hot-patch base must keep its `name` section");
        timings
            .time("strip-names", || strip_pkg_name_sections(reporter, wrapper_pkg))
            .with_context(|| "dropping the name section")?;
    }
    if p.release {
        timings
            .time("wasm-opt", || wasm_opt_pkg(reporter, wrapper_pkg))
            .with_context(|| "wasm-opt post-split")?;
    }
    Ok(())
}

/// Drop the `name` and DWARF custom sections from every `.wasm` directly
/// in `pkg_dir` (the main module and any split chunks), in place. Runs
/// after every pass that reads names (wasm-split matches by them).
/// Returns the bytes removed.
fn strip_pkg_name_sections(reporter: &dev_events::Reporter, pkg_dir: &Path) -> Result<u64> {
    let mut before = 0u64;
    let mut after = 0u64;
    for entry in fs::read_dir(pkg_dir).with_context(|| format!("read {}", pkg_dir.display()))? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("wasm") {
            continue;
        }
        let bytes = fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        let stripped = hotpatch_patch::strip_debug_sections(&bytes)
            .with_context(|| format!("scanning {}", path.display()))?;
        before += bytes.len() as u64;
        after += stripped.len() as u64;
        if stripped.len() != bytes.len() {
            fs::write(&path, &stripped).with_context(|| format!("write {}", path.display()))?;
        }
    }
    let removed = before - after;
    reporter.log(
        "build-web",
        format!(
            "--debuginfo none: dropped the name section ({:.1} MB of {:.1} MB)",
            removed as f64 / 1e6,
            before as f64 / 1e6,
        ),
    );
    Ok(removed)
}

/// Package a module cargo linked for `wasm32-unknown-unknown` into
/// `pkg_dir` (`<lib>.js` + `<lib>_bg.wasm`, and the split chunks): the
/// same passes `idealyst build --web` runs after its cargo build, without
/// the dev-only hot-patch tier. `wasm_split` needs a module linked with
/// `--emit-relocs`; without it, lazy boundaries resolve at once through an
/// inline loader, which needs `--export-table` (the link args
/// `docs/web-without-cli.md` puts in `.cargo/config.toml`).
pub fn package_wasm(
    reporter: &dev_events::Reporter,
    linked: &Path,
    pkg_dir: &Path,
    lib_name: &str,
    release: bool,
    wasm_split: bool,
) -> Result<()> {
    let mut timings = BuildTimings::new(reporter);
    let bin_name = linked.file_stem().and_then(|s| s.to_str()).unwrap_or(lib_name).to_string();
    package_passes(
        reporter,
        &mut timings,
        linked,
        pkg_dir,
        &bin_name,
        lib_name,
        &Passes { release, wasm_split, hot_patch: false, prune_dead_data_min: None, strip_names: false },
    )?;
    timings.report();
    Ok(())
}

/// What [`stage_web_bundle`] adds to the page besides the packaged app.
#[derive(Clone, Debug, Default)]
pub struct StageOptions {
    /// Gzip every file in place (a server that serves `Content-Encoding:
    /// gzip` for every request).
    pub gzip: bool,
    /// Write a `.br` beside every compressible file.
    pub brotli: bool,
    /// Dev only: the Robot relay the page dials (see
    /// [`BuildOptions::robot_relay_url`]).
    pub robot_relay_url: Option<String>,
    /// Dev only: wire mode's sidecar URL.
    pub runtime_server_url: Option<String>,
    /// A `<script>` spliced into the `<head>`.
    pub head_script: Option<String>,
}

/// A staged bundle: the directory to serve, its `pkg/`, and the
/// fingerprinted entry module's file name.
#[derive(Clone, Debug)]
pub struct StagedBundle {
    pub dir: PathBuf,
    pub pkg_dir: PathBuf,
    pub entry_js: String,
}

/// Stage a deployable bundle at `out` from the packaged `pkg_dir`: the
/// app's `index.html` (or the default one), `pkg/` content-addressed and
/// the page pointed at its entry, the premint stylesheet link, font
/// preloads, `.well-known` files, the service worker composed from the
/// dependency graph's contributions, linked font dirs, the favicon set,
/// and compression. `work_dir` keeps what staging caches between runs
/// (generated icons, the unchanged-`pkg/` stamp).
pub fn stage_web_bundle(
    reporter: &dev_events::Reporter,
    project_dir: &Path,
    manifest: &build_ios::Manifest,
    wrapper_pkg: &Path,
    out: &Path,
    work_dir: &Path,
    opts: &StageOptions,
) -> Result<StagedBundle> {
    let default_index = default_index_html(&manifest.app.name, &manifest.lib_name);
    // A compressed bundle rewrites its pkg files in place, so only an
    // uncompressed one (every dev loop's) can be kept. See `KeptPkg`.
    let compressed = opts.gzip || opts.brotli;
    let staged_stamp = work_dir.join(STAGED_PKG_STAMP);
    let kept = if compressed { None } else { KeptPkg::set_aside(&staged_stamp, out, wrapper_pkg) };
    let staged = stage_bundle(
        project_dir,
        out,
        Some(&default_index),
        &manifest.app.web.assets,
    )
    .with_context(|| format!("stage static bundle at {}", out.display()))?;
    for warning in stage_well_known(&staged, &manifest.app)? {
        reporter.log("build-web", warning);
    }
    let staged_pkg = staged.join("pkg");
    let fp = match kept.and_then(|k| k.restore(&staged_pkg)) {
        Some(fp) => {
            reporter.log(
                "build-web",
                format!(
                    "fingerprint {}: pkg/ unchanged since it was last staged — kept (entry {})",
                    fp.hash, fp.entry_js,
                ),
            );
            fp
        }
        None => {
            sync_pkg_dir(wrapper_pkg, &staged_pkg).with_context(|| {
                format!("sync {} → {}", wrapper_pkg.display(), staged_pkg.display())
            })?;
            strip_wasm_pack_metadata(&staged_pkg);
            // Content-address the bundle: every pkg file is renamed to
            // carry the build digest and index.html is pointed at the
            // hashed entry, so a redeploy can never be half-served from a
            // stale HTTP cache. Runs after metadata stripping (so junk
            // files don't feed the digest) and before gzip (which rewrites
            // bytes in place under the final names).
            let fp = fingerprint_pkg(&staged_pkg, &manifest.lib_name)
                .with_context(|| format!("fingerprint {}", staged_pkg.display()))?;
            reporter.log(
                "build-web",
                format!(
                    "fingerprint {}: {} pkg file(s) content-addressed (entry {}{})",
                    fp.hash,
                    fp.renamed,
                    fp.entry_js,
                    fp.premint_css
                        .as_deref()
                        .map(|c| format!(", stylesheet {c} — hashed on its own bytes"))
                        .unwrap_or_default(),
                ),
            );
            fp
        }
    };
    let index = staged.join("index.html");
    if !rewrite_index_bundle_ref(&index, &manifest.lib_name, &fp.entry_js)? {
        reporter.warn(
            "build-web",
            format!(
                "⚠ {} doesn't reference pkg/{lib}.js; the fingerprinted entry is /pkg/{entry} — \
                 point your script tag at it (or at pkg/{lib}.js, which the build rewrites) or \
                 browsers may cache a stale bundle",
                index.display(),
                lib = manifest.lib_name,
                entry = fp.entry_js,
            ),
        );
    }
    // Link the preminted stylesheet (content-addressed by the
    // fingerprint pass above). A plain <link> — the browser needs
    // the rules before first paint anyway, and pkg/ is immutable
    // so it caches like the wasm.
    if let Some(css_name) = &fp.premint_css {
        let css = fs::read_to_string(staged_pkg.join(css_name))
            .with_context(|| format!("read staged {css_name}"))?;
        inject_premint_css_link(
            &staged.join("index.html"),
            css_name,
            &premint_font_families(&css),
        )?;
    }
    // Rewrite the staged `index.html` to preload the project's
    // declared fonts. Has to run BEFORE `gzip_bundle` (which
    // overwrites `index.html` with gzipped bytes) so the gzipped
    // copy carries the preload tags. No-op when the user hasn't
    // declared `[package.metadata.idealyst.app.web].preload_fonts`.
    inject_font_preloads_into_staged_index(
        &staged.join("index.html"),
        &manifest.app.web.preload_fonts,
    )?;
    // Robot-on-web for a full-stack project. The app reads this
    // global at boot (`idealyst::boot::web`) and dials the relay,
    // which is what puts a web app in front of the MCP server /
    // inspector / evaluators. Same `</head>` splice and the same
    // pre-gzip ordering as the injections above.
    stage_robot_relay_url(&staged.join("index.html"), opts.robot_relay_url.as_deref())?;
    // Wire mode's sidecar URL, for a full-stack project. Same
    // `</head>` splice and the same pre-gzip ordering as the
    // injections above; see `BuildOptions::runtime_server_url`.
    stage_runtime_server_url(
        &staged.join("index.html"),
        opts.runtime_server_url.as_deref(),
    )?;
    stage_head_script(&staged.join("index.html"), opts.head_script.as_deref())?;
    // The service worker composed from the dependency graph's
    // contributions, and the marker that has the page register it.
    // Before gzip, like the injections above.
    stage_service_worker(project_dir, &staged, &manifest.app.web, reporter)?;
    // Stage any EXTERNAL dirs the app links in (e.g. a component
    // library's `fonts/`), copied under their final path component so
    // `../whiteboard/fonts` → `<bundle>/fonts/`. Lets a library own the
    // font files (native `include_bytes!`) while the app serves them on
    // web — no per-app copy or symlink.
    stage_external_dirs(project_dir, &staged, &manifest.app.web.font_dirs)?;
    // Generate the favicon set into the staged bundle and inject
    // the corresponding `<link>` tags into `index.html`. Driven
    // by `[package.metadata.idealyst.app.icon].source`; no-op
    // when the icon block is absent. Has to run AFTER fonts
    // (independent concerns, but both must finish before gzip)
    // and BEFORE gzip for the same reason.
    sync_and_inject_web_icons(project_dir, &staged, &work_dir.join("web-icons"))?;
    if opts.brotli {
        brotli_precompress_bundle(&staged)
            .with_context(|| format!("brotli-precompress bundle at {}", staged.display()))?;
    }
    if opts.gzip {
        gzip_bundle(&staged).with_context(|| format!("gzip bundle at {}", staged.display()))?;
    }
    if compressed {
        let _ = fs::remove_file(&staged_stamp);
    } else {
        StagedPkg::record(&staged_stamp, out, wrapper_pkg, &staged_pkg, &fp, reporter);
    }
    Ok(StagedBundle { dir: staged, pkg_dir: staged_pkg, entry_js: fp.entry_js })
}

/// Hot-patch base prep, for either packaging mode: read the linked
/// module's symbol aliases and data symbols (from its `linking` section,
/// which the prep drops), write them beside cargo's artifact for the dev
/// loop's base index, and return `module` (the glue-extracted module) with
/// every function rooted in the table (`hotpatch_base::prepare_base_module`).
fn hotpatch_prepare_base(
    reporter: &dev_events::Reporter,
    symbols: BaseSymbols,
    module: &[u8],
    flavor: hotpatch_base::Flavor,
) -> Result<Vec<u8>> {
    // The prep works on the glue-extracted module (the symbol tables come
    // from cargo's own: extraction renames imports and repoints exports
    // only, so no function index or symbol differs).
    let (prepared, census) = hotpatch_base::prepare_base_module(module, flavor)
        .context("preparing the base module for hot patching")?;
    let (linked_len, aliases) = symbols.finish()?;
    reporter.log(
        "build-web",
        format!(
            "hot-patch base: {} → {} bytes; {}; {} symbol aliases",
            linked_len,
            prepared.len(),
            census.summary(),
            aliases,
        ),
    );
    Ok(prepared)
}

/// The base module's symbol aliases and data symbols, read from cargo's
/// linked module and written beside it (`<bin>.aliases.tsv`,
/// `<bin>.datasyms.tsv`) on two threads of their own while the glue
/// extraction and the base prep run. Read BEFORE the prep in effect: both
/// come from the `linking` section, which the prep drops (and whose
/// function indices wasm-bindgen, in hybrid mode, renumbers anyway).
struct BaseSymbols {
    linked_len: usize,
    aliases: std::thread::JoinHandle<Result<usize>>,
    data: std::thread::JoinHandle<Result<()>>,
}

impl BaseSymbols {
    fn start(linked: std::sync::Arc<Vec<u8>>, original_wasm: &Path) -> Self {
        let alias_path = original_wasm.with_extension("aliases.tsv");
        let data_path = original_wasm.with_extension("datasyms.tsv");
        let for_data = linked.clone();
        let linked_len = linked.len();
        Self {
            linked_len,
            aliases: std::thread::spawn(move || {
                let aliases = hotpatch_aliases::read_from_linked(&linked)
                    .context("reading the base module's symbol aliases")?;
                hotpatch_aliases::write(&alias_path, &aliases)?;
                Ok(aliases.len())
            }),
            data: std::thread::spawn(move || {
                let data = hotpatch_aliases::read_data_symbols_from_linked(&for_data)
                    .context("reading the base module's data symbols")?;
                hotpatch_aliases::write_data_symbols(&data_path, &data)
            }),
        }
    }

    /// Wait for both, returning the linked module's length and the
    /// alias count.
    fn finish(self) -> Result<(usize, usize)> {
        let aliases = self.aliases.join().map_err(|_| anyhow::anyhow!("the alias reader panicked"))??;
        self.data.join().map_err(|_| anyhow::anyhow!("the data-symbol reader panicked"))??;
        Ok((self.linked_len, aliases))
    }
}

/// Stage a deployable static-site bundle at `out_dir`. `pkg/` is
/// populated separately by the caller, straight from the build's
/// `pkg/` — that way the project root never has to carry a `pkg/`
/// for the bundle's sake. `out_dir` is fully cleared first so stale
/// files from a prior bundle (renamed wasm, removed assets) never
/// linger.
///
/// # What ships
///
/// Staging is **safe by default** — internal docs, configs, and source
/// must never end up served at the public site root:
///
/// - **`assets` non-empty (allowlist, explicit-is-safe)**: ONLY the
///   declared top-level entries are copied, plus `index.html` and the
///   `asset!` directory `assets/` (always — it is what `asset!` sources
///   resolve against, `/assets/<path>`). `pkg/`
///   and the icon set are emitted by the build later, so they don't
///   need to be listed. Anything not named is skipped — a leak is
///   impossible regardless of what sits in the project root.
/// - **`assets` empty (conventional fallback)**: only the conventional
///   web folders ship ([`FALLBACK_WEB_DIRS`]: `assets/`, `public/`,
///   `static/`, `fonts/`, `images/`, …) and top-level files of a web type
///   (`robots.txt`, `favicon.ico`, css, images; see
///   [`fallback_ships_file`]). Every other folder stays out (a workspace's
///   `crates/`, `deploy/`, `docs/`), with a note naming it, so a project
///   folder never reaches the public site root by being there.
///
/// When the project supplies no `index.html`, `fallback_index` decides
/// what happens: `Some(html)` writes that HTML into the *staged* bundle
/// as `index.html` (the project source tree is never touched), so a
/// project doesn't have to hand-author boilerplate just to be served;
/// `None` errors (there's nothing to serve). Production builds pass the
/// generated default (see [`default_index_html`]); a project's own
/// `index.html`, when present, always wins.
///
/// Returns the canonicalized bundle path.
pub fn stage_bundle(
    project_dir: &Path,
    out_dir: &Path,
    fallback_index: Option<&str>,
    assets: &[String],
) -> Result<PathBuf> {
    let index = project_dir.join("index.html");
    let synth_index = if index.is_file() {
        None
    } else {
        match fallback_index {
            Some(html) => Some(html),
            None => anyhow::bail!(
                "cannot stage web bundle: {} missing (a web bundle needs an index.html at the \
                 project root that loads ./pkg/<lib>.js)",
                index.display(),
            ),
        }
    };
    if out_dir.exists() {
        fs::remove_dir_all(out_dir)
            .with_context(|| format!("clear stale bundle {}", out_dir.display()))?;
    }
    fs::create_dir_all(out_dir)
        .with_context(|| format!("create bundle dir {}", out_dir.display()))?;

    if assets.is_empty() {
        // No explicit allowlist: ship the conventional web folders and
        // top-level web files, nothing else.
        let mut left_out = Vec::new();
        for entry in fs::read_dir(project_dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            let from = entry.path();
            let to = out_dir.join(&name);
            if from.is_dir() {
                if FALLBACK_WEB_DIRS.contains(&name_str.as_ref()) {
                    copy_dir(&from, &to)
                        .with_context(|| format!("copy dir {} → {}", from.display(), to.display()))?;
                } else if !is_excluded_from_bundle(&name_str) {
                    left_out.push(name_str.into_owned());
                }
            } else if from.is_file() && fallback_ships_file(&name_str) {
                fs::copy(&from, &to)
                    .with_context(|| format!("copy file {} → {}", from.display(), to.display()))?;
            }
        }
        if !left_out.is_empty() {
            left_out.sort();
            eprintln!(
                "note: the web bundle leaves out {}: with no \
                 [package.metadata.idealyst.app.web].assets list only {} ship; \
                 name a folder there to ship it",
                left_out.iter().map(|n| format!("{n}/")).collect::<Vec<_>>().join(", "),
                FALLBACK_WEB_DIRS.iter().map(|n| format!("{n}/")).collect::<Vec<_>>().join(", "),
            );
        }
    } else {
        // Explicit allowlist: stage ONLY the declared entries. A
        // declared entry that doesn't exist is silently skipped (e.g.
        // `pkg/` may be listed for clarity but is emitted later by the
        // caller). `index.html` is always staged (handled below /
        // copied here if it exists), never gated by the allowlist —
        // the bundle is unservable without it.
        let mut wanted: Vec<&str> = assets.iter().map(|s| s.as_str()).collect();
        // `index.html` (the bundle is unservable without it) and `assets/`
        // (where `asset!` files are served from, `/assets/<path>`) always
        // ship. `assets/` is the framework's asset directory, not an
        // arbitrary project folder: leaving it out would make every
        // `asset!` image 404 in production while working in dev, which
        // serves the project root. See `docs/image-src.md`.
        for always in ["index.html", build_ios::app_assets::ASSETS_DIR] {
            if !wanted.iter().any(|s| *s == always) {
                wanted.push(always);
            }
        }
        for entry in wanted {
            // Defend against `..`/absolute escapes — only single
            // top-level names are valid allowlist entries. Anything
            // with a path separator or parent ref is rejected.
            if entry.is_empty()
                || entry.contains("..")
                || entry.contains('/')
                || entry.contains('\\')
            {
                anyhow::bail!(
                    "invalid web `assets` entry {:?}: must be a single project-root file or \
                     folder name (no path separators or `..`)",
                    entry,
                );
            }
            let from = project_dir.join(entry);
            let to = out_dir.join(entry);
            if from.is_dir() {
                copy_dir(&from, &to)
                    .with_context(|| format!("copy dir {} → {}", from.display(), to.display()))?;
            } else if from.is_file() {
                fs::copy(&from, &to)
                    .with_context(|| format!("copy file {} → {}", from.display(), to.display()))?;
            }
        }
    }

    // Synthesize a default index.html into the staged bundle when the
    // project supplied none. Written here (the staged out_dir), never
    // into the project source tree.
    if let Some(html) = synth_index {
        fs::write(out_dir.join("index.html"), html)
            .with_context(|| format!("write default index.html into {}", out_dir.display()))?;
    }

    fs::canonicalize(out_dir).with_context(|| format!("canonicalize {}", out_dir.display()))
}

/// Stage EXTERNAL directories (declared via
/// `[package.metadata.idealyst.app.web].font_dirs`) into the bundle. Each entry
/// is resolved relative to the app crate (and MAY contain `..`, unlike the
/// in-crate `assets` allowlist) and copied to `<bundle>/<final-component>/`, so
/// `../whiteboard/fonts` lands at `<bundle>/fonts/`. The motivating case: a
/// component library owns its typeface's font files (native `include_bytes!`)
/// and a consuming app serves the same files on web without a per-app copy or
/// symlink.
fn stage_external_dirs(project_dir: &Path, staged: &Path, dirs: &[String]) -> Result<()> {
    for d in dirs {
        let src = project_dir.join(d);
        if !src.is_dir() {
            anyhow::bail!(
                "[package.metadata.idealyst.app.web].font_dirs entry {:?} is not a directory \
                 (resolved to {})",
                d,
                src.display(),
            );
        }
        let name = src.file_name().ok_or_else(|| {
            anyhow::anyhow!("font_dirs entry {:?} has no final path component", d)
        })?;
        let dest = staged.join(name);
        copy_dir(&src, &dest)
            .with_context(|| format!("stage {} → {}", src.display(), dest.display()))?;
    }
    Ok(())
}

/// The default `index.html` a web bundle is served with when the project
/// doesn't ship its own. Mounts into `#app` and boots the wasm via
/// `/pkg/<lib_name>.js` — identical in shape to what `idealyst scaffold`
/// writes, so an index-less project behaves the same as a scaffolded one.
/// `lib_name` is the package name with `-` → `_` (matches the emitted
/// `pkg/<lib_name>.js`).
pub fn default_index_html(title: &str, lib_name: &str) -> String {
    format!(
        r##"<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <!-- maximum-scale=1: iOS Safari zooms the page when a field under 16px
         takes focus, and honours this for that zoom while still letting
         the user pinch. -->
    <meta name="viewport" content="width=device-width, initial-scale=1, maximum-scale=1, user-scalable=no" />
    <base href="/" />
    <title>{title}</title>
    <style>
      html, body, #app {{ height: 100%; margin: 0; }}
      /* Fill the visible viewport, which follows a phone browser's toolbars;
         `100%` alone is the large viewport, under iOS Safari's toolbar. The
         web backend installs the same rule at boot. */
      html, body {{ height: 100dvh; }}
      /* The platform UI font, as the native backends use for text with no
         font set. Without it an app with no theme font renders in the
         browser's serif default on the web alone. */
      body {{ background: #f7f8fb; font-family: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif; }}
      /* Mount is a flex column so the app's root view fills the viewport
         height; without it the root sizes to content and short screens
         stop short of full height on tall windows. */
      #app {{ display: flex; flex-direction: column; }}
      #app > * {{ flex: 1 1 auto; min-height: 0; }}
    </style>
  </head>
  <body>
    <div id="app"></div>
    <script type="module">
      import init from "/pkg/{lib_name}.js";
      init();
    </script>
  </body>
</html>
"##
    )
}

/// Splice the preminted stylesheet `<link>` into the staged
/// `index.html` head. Same read-modify-write shape as the font-preload
/// injector below; runs before gzip for the same reason.
///
/// `font_families` (comma-joined) rides a `data-iy-font-families`
/// attribute on the link: the web backend's runtime `register_typeface`
/// reads it to skip families whose `@font-face` already ships in this
/// stylesheet. The attribute — not the parsed stylesheet or the
/// document's `FontFaceSet` — because those race the `<link>`'s async
/// load against wasm boot (observed: 4 fonts double-fetched); a DOM
/// attribute is readable the instant the tag is parsed.
fn inject_premint_css_link(index_path: &Path, css_name: &str, font_families: &str) -> Result<()> {
    let html = fs::read_to_string(index_path)
        .with_context(|| format!("read {}", index_path.display()))?;
    let snippet = format!("\n    {}", premint_css_link_tag(css_name, font_families));
    let out = inject_into_head(html, &snippet);
    fs::write(index_path, out).with_context(|| format!("write {}", index_path.display()))?;
    Ok(())
}

/// The premint stylesheet `<link>` tag itself — shared between the
/// staged-bundle injector above and the dev server's head injection
/// (`idealyst dev --web --local --premint`), so the served-HTML tag and
/// the deployed one carry the same shape (incl. the
/// `data-iy-font-families` dedup attribute; see
/// [`inject_premint_css_link`] for why it's an attribute).
pub fn premint_css_link_tag(css_name: &str, font_families: &str) -> String {
    let families_attr = if font_families.is_empty() {
        String::new()
    } else {
        format!(" data-iy-font-families=\"{font_families}\"")
    };
    format!("<link rel=\"stylesheet\" href=\"pkg/{css_name}\"{families_attr}>")
}

/// The unique `@font-face` family names in an emitted premint
/// stylesheet, comma-joined in appearance order. Scans for the exact
/// prefix `css::font_face_css` emits — the dump and this parser share
/// that format by construction.
pub fn premint_font_families(css: &str) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for chunk in css.split("@font-face{font-family:\"").skip(1) {
        if let Some(end) = chunk.find('"') {
            let fam = &chunk[..end];
            if !seen.contains(&fam) {
                seen.push(fam);
            }
        }
    }
    seen.join(",")
}

/// Read `index_path`, splice `<link rel="preload">` tags for every
/// font in `paths` right before `</head>`, write it back. No-op when
/// `paths` is empty — most projects don't declare preloads.
///
/// Mirrors the dev-http path: both call the same `font_preload_tags`
/// + `inject_into_head` helpers so the dev loop and the deployed
/// bundle preload the same set from the same TOML list.
fn inject_font_preloads_into_staged_index(index_path: &Path, paths: &[String]) -> Result<()> {
    let snippet = font_preload_tags(paths);
    if snippet.is_empty() {
        return Ok(());
    }
    let html = fs::read_to_string(index_path)
        .with_context(|| format!("read {}", index_path.display()))?;
    let rewritten = inject_into_head(html, &snippet);
    fs::write(index_path, rewritten)
        .with_context(|| format!("write {}", index_path.display()))?;
    Ok(())
}

/// Splice an arbitrary `<script>` into the staged `index.html` head.
///
/// Same read-modify-write shape as the relay-URL injector, and it must
/// run BEFORE gzip for the same reason.
fn stage_head_script(index_path: &Path, script: Option<&str>) -> Result<()> {
    let Some(script) = script else { return Ok(()) };
    let html = fs::read_to_string(index_path)
        .with_context(|| format!("read {}", index_path.display()))?;
    let rewritten = inject_into_head(html, &format!("\n    {script}"));
    fs::write(index_path, rewritten)
        .with_context(|| format!("write {}", index_path.display()))?;
    Ok(())
}

/// The staged-index relay step, gate included: `None` writes nothing at
/// all.
///
/// The gate lives here rather than at the call site so it is reachable
/// from a test. What it protects is not cosmetic — a deploy bundle that
/// picked up a dev machine's relay port would ship an app that dials a
/// developer's laptop, and every `idealyst build` path relies on this
/// staying a no-op.
/// Compose `idealyst-sw.js` into the staged bundle from what the app's
/// dependency graph contributes, and mark `index.html` so the page
/// registers it (unless the app imports it into its own worker). See
/// [`service_worker`].
fn stage_service_worker(
    project_dir: &Path,
    staged: &Path,
    web: &build_ios::WebMetadata,
    reporter: &dev_events::Reporter,
) -> Result<()> {
    let registration = service_worker::Registration::parse(web.service_worker_registration.as_deref())?;
    let contributions = service_worker::discover(&project_dir.join("Cargo.toml"))?;
    if !service_worker::stage(staged, &contributions)? {
        return Ok(());
    }
    let from: Vec<&str> =
        contributions.iter().map(|c| c.package.as_str()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    reporter.log(
        "build-web",
        format!(
            "service worker: {} handler file(s) from {} → {}{}",
            contributions.len(),
            from.join(", "),
            service_worker::FILE_NAME,
            if registration == service_worker::Registration::Import {
                " (not registered: the app's own worker imports it)"
            } else {
                ""
            },
        ),
    );
    if registration == service_worker::Registration::Auto {
        let index = staged.join("index.html");
        let html = fs::read_to_string(&index).with_context(|| format!("read {}", index.display()))?;
        fs::write(&index, inject_into_head(html, &service_worker::marker_script_tag()))
            .with_context(|| format!("write {}", index.display()))?;
    }
    Ok(())
}

fn stage_robot_relay_url(index_path: &Path, url: Option<&str>) -> Result<()> {
    let Some(url) = url else { return Ok(()) };
    inject_robot_relay_url_into_staged_index(index_path, url)
}

/// Splice `window.IDEALYST_RUNTIME_SERVER_URL` into the staged
/// `index.html` head. See [`BuildOptions::runtime_server_url`].
fn stage_runtime_server_url(index_path: &Path, url: Option<&str>) -> Result<()> {
    let Some(url) = url else { return Ok(()) };
    let html = fs::read_to_string(index_path)
        .with_context(|| format!("read {}", index_path.display()))?;
    let rewritten = inject_into_head(html, &runtime_server_url_script_tag(url));
    fs::write(index_path, rewritten)
        .with_context(|| format!("write {}", index_path.display()))?;
    Ok(())
}

/// The wire-mode `<script>` tag.
///
/// The GLOBAL NAME is a contract with two readers that never see each
/// other: `idealyst::boot::web`, which reads it at boot, and
/// `dev_http`'s serve-time `inject_aas_url`, which produces the same
/// global for the non-full-stack path. A rename in one place and not
/// the others is a page that quietly mounts locally instead of
/// connecting — which looks like a working app that simply never
/// hot-reloads. Pinned by `the_runtime_server_tag_names_the_global_the_boot_path_reads`.
///
/// Escaped rather than interpolated, for the same reason
/// [`robot_relay_script_tag`] is: the URL is assembled from a port the
/// OS chose, but the function is `pub` and an unescaped `"` would leave
/// the rest of the page's `<head>` as executable script.
pub fn runtime_server_url_script_tag(url: &str) -> String {
    format!(
        "\n    <script>window.IDEALYST_RUNTIME_SERVER_URL=\"{}\";</script>",
        escape_js_string(url),
    )
}

/// Splice `window.IDEALYST_ROBOT_RELAY_URL` into the staged
/// `index.html` head, so a browser-hosted app dials the dev session's
/// robot relay. The page tries its own origin's `/__idealyst/relay` first
/// (the dev servers splice it to the relay) and this URL second — see
/// `backend_web::install_robot_relay_client`. Same read-modify-write shape as the injectors above,
/// and it must run BEFORE gzip for the same reason.
fn inject_robot_relay_url_into_staged_index(index_path: &Path, url: &str) -> Result<()> {
    let html = fs::read_to_string(index_path)
        .with_context(|| format!("read {}", index_path.display()))?;
    let rewritten = inject_into_head(html, &robot_relay_script_tag(url));
    fs::write(index_path, rewritten)
        .with_context(|| format!("write {}", index_path.display()))?;
    Ok(())
}

/// The relay `<script>` tag itself — shared with the dev server's
/// serve-time head injection (`cmd/dev.rs`), so the file a full-stack
/// server hands out and the HTML `dev-http` synthesizes advertise the
/// relay identically.
///
/// The URL is escaped rather than interpolated: it reaches us from
/// `IDEALYST_ROBOT_RELAY_URL`, which a user can set to anything, and an
/// unescaped `"` there would close the string literal and leave the rest
/// of the page's `<head>` as executable script.
pub fn robot_relay_script_tag(url: &str) -> String {
    format!(
        "\n    <script>window.IDEALYST_ROBOT_RELAY_URL=\"{}\";</script>",
        escape_js_string(url),
    )
}

/// `window.IDEALYST_TEST_DRIVER` — tells a browser-hosted app an external
/// driver (`idealyst test`) owns it, as the environment variable does a
/// native app (a browser has no environment). Served by the dev server
/// when its own environment carries the flag.
pub fn test_driver_script_tag() -> &'static str {
    "\n    <script>window.IDEALYST_TEST_DRIVER=\"1\";</script>"
}

/// `window.IDEALYST_APP_ENV` — the variables `idealyst dev --app-env`
/// hands the app, as an object of strings: a browser has no environment,
/// so this page global is a web app's copy of what a native app reads with
/// `std::env::var`. Keys and values are escaped like
/// [`robot_relay_script_tag`]'s URL. Empty for no variables.
pub fn app_env_script_tag(env: &[(String, String)]) -> String {
    if env.is_empty() {
        return String::new();
    }
    let fields: Vec<String> = env
        .iter()
        .map(|(k, v)| format!("\"{}\":\"{}\"", escape_js_string(k), escape_js_string(v)))
        .collect();
    format!("\n    <script>window.IDEALYST_APP_ENV={{{}}};</script>", fields.join(","))
}

/// Escape `s` for embedding in a double-quoted JS string literal that
/// lives inside an inline `<script>`.
///
/// `<` becomes `\u003C` — not for the string literal's sake but for the
/// HTML parser's: a literal `</script` anywhere in the body ends the
/// block, whatever it is nested in, so a URL containing one would spill
/// the rest of the tag into the document as markup.
fn escape_js_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '<' => out.push_str("\\u003C"),
            c => out.push(c),
        }
    }
    out
}

/// Rasterize the project's master icon into the staged bundle and
/// splice `<link>` tags for the generated files into `index.html`.
/// No-op when `[package.metadata.idealyst.app.icon]` is absent —
/// nothing is written, nothing is injected, the user's existing
/// icon-handling (or lack of it) survives untouched.
///
/// Files land at the bundle root (`/favicon.ico`,
/// `/favicon-{192,512}.png`, `/apple-touch-icon.png`) so the
/// injected `<link>` tags can reference them with absolute paths,
/// matching how the font-preload pipeline emits `/fonts/...`. The
/// 16/32/48 sizes are bundled into `favicon.ico`; the PNGs cover
/// web-app-manifest and Apple home-screen pinning.
///
/// Rendered into `cache_dir`, which outlives the stage, and copied from
/// there: the stage is cleared on every build, so rendering into it made
/// icon-gen's own cache (keyed by the icon block and the source's bytes)
/// miss every time, and every rebuild rasterized four images again.
fn sync_and_inject_web_icons(project_dir: &Path, staged: &Path, cache_dir: &Path) -> Result<()> {
    let Some(config) = icon_gen::load_config_from_manifest(project_dir)? else {
        return Ok(());
    };
    let block = config.resolved_for(icon_gen::Target::Web);
    let outputs = icon_gen::sync_web_icons(Some(&block), cache_dir)
        .with_context(|| format!("generate web icons into {}", cache_dir.display()))?
        .context("an icon block yields web icons")?;
    for file in [&outputs.favicon_ico, &outputs.favicon_192, &outputs.favicon_512, &outputs.apple_touch_icon] {
        let name = file.file_name().context("an icon file has a name")?;
        fs::copy(file, staged.join(name))
            .with_context(|| format!("copy {} into {}", file.display(), staged.display()))?;
    }

    let index_path = staged.join("index.html");
    let html = fs::read_to_string(&index_path)
        .with_context(|| format!("read {}", index_path.display()))?;
    let snippet = icon_gen::web_icon_link_tags();
    let rewritten = inject_into_head(html, &snippet);
    fs::write(&index_path, rewritten)
        .with_context(|| format!("write {}", index_path.display()))?;
    Ok(())
}

/// Drop npm-package housekeeping files (`.d.ts`, `package.json`,
/// `.gitignore`, `README.md`) from a staged `pkg/`. They have no place
/// in a deployed bundle:
/// `package.json` makes some CDNs mis-guess directory MIME types,
/// and `.d.ts` files just bloat the wire for browsers that don't
/// touch them.
fn strip_wasm_pack_metadata(staged_pkg: &Path) {
    for stem in ["package.json", ".gitignore", "README.md"] {
        let _ = fs::remove_file(staged_pkg.join(stem));
    }
    if let Ok(read) = fs::read_dir(staged_pkg) {
        for entry in read.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("ts") {
                let _ = fs::remove_file(&path);
            }
        }
    }
}

/// Outcome of [`fingerprint_pkg`]'s content-hash pass over a staged
/// `pkg/`.
#[derive(Debug, Clone)]
pub struct PkgFingerprint {
    /// 16 lowercase hex chars of the SHA-256 digest over every file in
    /// the pkg dir (path + bytes, path-sorted). Stable across
    /// byte-identical rebuilds, different for any change.
    pub hash: String,
    /// File name (within `pkg/`) of the hashed entry-point JS shim,
    /// e.g. `website.3f9a12bc44d0e1a7.js`. Pages boot the app via
    /// `/pkg/<entry_js>`.
    pub entry_js: String,
    /// Content-hashed name of `premint.css` when the bundle carries a
    /// preminted stylesheet (`--premint` builds), e.g.
    /// `premint.3f9a12bc44d0e1a7.css`. `None` when no premint sheet
    /// was in the pkg.
    pub premint_css: Option<String>,
    /// How many pkg files were renamed to carry a hash.
    pub renamed: usize,
}

/// Content-address a staged `pkg/`: rename every top-level `.js` /
/// `.wasm` from `<stem>.<ext>` to `<stem>.<hash>.<ext>` and rewrite
/// the references between them (ES import specifiers, the shim's
/// `new URL('<lib>_bg.wasm')` boot path, the split loader's chunk
/// fetch URLs). The point: a redeploy changes every filename, so an
/// HTTP cache can never mix old and new bundle halves — the classic
/// "index.html cached yesterday's <lib>.js which fetches today's
/// wasm" failure is structurally impossible, and hosts can serve
/// `pkg/` with `Cache-Control: immutable`. `index.html` itself is
/// rewritten separately ([`rewrite_index_bundle_ref`]) because it
/// lives in the bundle root, not in `pkg/`.
///
/// # Why one build-wide hash, not per-file content hashes
///
/// `<lib>.js` and `__wasm_split.js` import each other (the shim's
/// `import * as importN from "./__wasm_split.js"` vs the loader's
/// `import { initSync } from "./<lib>.js"`), so per-file hashing is
/// circular: each file's final bytes depend on the other's final
/// name. One digest over all pre-rewrite bytes breaks the cycle and
/// loses nothing real — any Rust change perturbs the main wasm,
/// whose function-table layout is baked into every chunk, so
/// "only one chunk changed, keep the others cached" essentially
/// never happens for split wasm output anyway.
///
/// # The import-object-key trap (why `.js` renames only rewrite
/// `from "…"` specifiers)
///
/// The main wasm imports its chunk loaders from the literal module
/// string `./__wasm_split.js` (`#[link(wasm_import_module = …)]` in
/// wasm-split-macro), and that string appears in the shim twice: as
/// an ES import specifier (a real URL — MUST follow the rename) and
/// as the wasm import-object key (`"./__wasm_split.js": import1` —
/// MUST stay byte-identical to the string inside the wasm binary,
/// which we can't rewrite without corrupting LEB128 section
/// lengths). So `.js` references are rewritten only in
/// `from "…"` / `from '…'` position, never as bare strings; `.wasm`
/// names are only ever fetch URLs and are replaced anywhere.
pub fn fingerprint_pkg(pkg_dir: &Path, lib_name: &str) -> Result<PkgFingerprint> {
    use sha2::{Digest, Sha256};

    // Digest every file under pkg/ (recursive, so snippet dirs count),
    // path-sorted so the hash is deterministic across filesystems.
    fn collect(dir: &Path, root: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                collect(&path, root, out)?;
            } else {
                let rel = path
                    .strip_prefix(root)
                    .expect("walk stays under root")
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, path));
            }
        }
        Ok(())
    }
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    collect(pkg_dir, pkg_dir, &mut files)
        .with_context(|| format!("walk {}", pkg_dir.display()))?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hasher = Sha256::new();
    for (rel, path) in &files {
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        hasher.update(fs::read(path).with_context(|| format!("read {}", path.display()))?);
    }
    let digest = hasher.finalize();
    let hash: String = digest[..8].iter().map(|b| format!("{b:02x}")).collect();

    // Rename plan: top-level `.js` / `.wasm` only. `snippets/…` (from
    // `#[wasm_bindgen(inline_js)]`) stays put — wasm-bindgen already
    // names those dirs by a per-crate identifier AND their bytes feed
    // the digest above, so a snippet change still rotates the shim
    // that imports it.
    let mut renames: Vec<(String, String)> = Vec::new();
    for (rel, _) in &files {
        if rel.contains('/') {
            continue;
        }
        let Some((stem, ext)) = rel.rsplit_once('.') else {
            continue;
        };
        if ext != "js" && ext != "wasm" && ext != "css" {
            continue;
        }
        // The preminted stylesheet is a LEAF: nothing inside pkg/ links to
        // it (index.html is rewritten separately) and it links to nothing.
        // So it gets its OWN content hash rather than the build-wide one.
        //
        // Sharing the build hash would rotate the CSS URL on every deploy
        // that touched a single line of Rust, evicting a byte-identical
        // stylesheet from every browser cache. That defeats the point of
        // shipping styles as a separate asset: app code changes far more
        // often than styles, and the whole reason premint moves rules out
        // of the wasm is so they can be cached — and re-used — on their
        // own schedule.
        let file_hash = if ext == "css" {
            let bytes = fs::read(pkg_dir.join(rel))
                .with_context(|| format!("read {rel} for content hash"))?;
            let d = Sha256::digest(&bytes);
            d[..8].iter().map(|b| format!("{b:02x}")).collect::<String>()
        } else {
            hash.clone()
        };
        renames.push((rel.clone(), format!("{stem}.{file_hash}.{ext}")));
    }

    // Rewrite references inside each top-level JS file, writing the
    // result under its new name.
    for (old, new) in &renames {
        if !old.ends_with(".js") {
            continue;
        }
        let src = pkg_dir.join(old);
        let mut content =
            fs::read_to_string(&src).with_context(|| format!("read {}", src.display()))?;
        for (o, n) in &renames {
            if o.ends_with(".wasm") {
                content = content.replace(o, n);
            } else {
                content = content.replace(&format!("from \"./{o}\""), &format!("from \"./{n}\""));
                content = content.replace(&format!("from './{o}'"), &format!("from './{n}'"));
            }
        }
        fs::write(pkg_dir.join(new), content)
            .with_context(|| format!("write {}", pkg_dir.join(new).display()))?;
        fs::remove_file(&src).with_context(|| format!("remove {}", src.display()))?;
    }
    for (old, new) in &renames {
        // `.wasm` and `.css` are plain fetch targets — no intra-pkg
        // references to rewrite, so a straight rename suffices.
        if old.ends_with(".wasm") || old.ends_with(".css") {
            fs::rename(pkg_dir.join(old), pkg_dir.join(new))
                .with_context(|| format!("rename {old} → {new}"))?;
        }
    }

    let entry_old = format!("{lib_name}.js");
    let entry_js = renames
        .iter()
        .find(|(o, _)| *o == entry_old)
        .map(|(_, n)| n.clone())
        .ok_or_else(|| {
            anyhow::anyhow!(
                "fingerprint: expected {entry_old} in {} (wasm-bindgen output shape changed?)",
                pkg_dir.display(),
            )
        })?;
    let premint_css = renames
        .iter()
        .find(|(o, _)| *o == premint::PREMINT_CSS_NAME)
        .map(|(_, n)| n.clone());
    Ok(PkgFingerprint { hash, entry_js, premint_css, renamed: renames.len() })
}

/// Point the staged `index.html` at the fingerprinted entry shim:
/// `pkg/<lib>.js` → `pkg/<entry_js>`. Covers `/pkg/…`, `./pkg/…`, and
/// bare `pkg/…` spellings (the replacement is on the common
/// substring). A user-authored index.html that doesn't reference the
/// bundle by the conventional name gets a loud warning instead of a
/// silent stale-cache footgun.
///
/// Returns `false` when the page does not reference the bundle by that
/// name — the caller warns, since nothing was rewritten.
fn rewrite_index_bundle_ref(index_path: &Path, lib_name: &str, entry_js: &str) -> Result<bool> {
    let html = fs::read_to_string(index_path)
        .with_context(|| format!("read {}", index_path.display()))?;
    let old = format!("pkg/{lib_name}.js");
    let new = format!("pkg/{entry_js}");
    if !html.contains(&old) {
        return Ok(false);
    }
    fs::write(index_path, html.replace(&old, &new))
        .with_context(|| format!("write {}", index_path.display()))?;
    Ok(true)
}

/// Locate the fingerprinted entry shim (`<lib>.<16 hex>.js`) in a
/// previously staged `pkg/`, for callers that need the entry name
/// without re-running the build — e.g. `idealyst build --ssg` against
/// a `dist/web` staged by an earlier `--web` run. Returns the bare
/// file name. `backend_ssr::resolve_bundle_module` is the runtime
/// twin of this for the generated SSR wrapper; keep their matching
/// rules in sync.
pub fn find_hashed_entry(pkg_dir: &Path, lib_name: &str) -> Option<String> {
    let prefix = format!("{lib_name}.");
    for entry in fs::read_dir(pkg_dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(mid) = name
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(".js"))
        else {
            continue;
        };
        if mid.len() == 16 && mid.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            return Some(name);
        }
    }
    None
}

/// The project-root folders a web bundle ships when the app declares no
/// `[package.metadata.idealyst.app.web].assets` list. `assets/` is
/// `asset!`'s directory; the rest are the folders web projects keep served
/// files in. Any other folder stays out: a workspace's member crates, a
/// `deploy/` with Terraform state, a `docs/` tree.
pub const FALLBACK_WEB_DIRS: &[&str] =
    &[build_ios::app_assets::ASSETS_DIR, "public", "static", "fonts", "images", "img", "icons", "media"];

/// Whether a top-level FILE ships when no `assets` list is declared: a web
/// type (page, style, script, image, font, `robots.txt`-style text, a web
/// manifest) that [`is_excluded_from_bundle`] doesn't name. A top-level
/// `.json` ships only as `manifest.json`: the root's other JSON is
/// tooling (`package.json`, `tsconfig.json`, credentials).
fn fallback_ships_file(name: &str) -> bool {
    if is_excluded_from_bundle(name) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".json") {
        return lower == "manifest.json";
    }
    const WEB_TYPES: &[&str] = &[
        ".html", ".htm", ".css", ".js", ".mjs", ".wasm", ".webmanifest", ".txt", ".xml", ".ico", ".png",
        ".jpg", ".jpeg", ".gif", ".webp", ".avif", ".svg", ".woff", ".woff2", ".ttf", ".otf",
    ];
    WEB_TYPES.iter().any(|ext| lower.ends_with(ext))
}

/// Top-level entries that never belong in a deployable bundle when no
/// explicit `assets` allowlist is declared: source trees, build outputs,
/// VCS/IDE metadata, package-manager caches, dotfiles, and internal
/// docs/configs (`FEEDBACK.md`, `dev.toml`, `design-files/`, …). A file
/// it names never ships even with a web extension (`FEEDBACK.txt`); a
/// folder it names is left out without a note.
///
/// The matcher is case-insensitive for the extension/prefix checks so
/// `README.MD` / `Feedback.txt` don't slip through on case-sensitive
/// filesystems.
fn is_excluded_from_bundle(name: &str) -> bool {
    if name.starts_with('.') {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    // Exact-name folders/files: source trees, build outputs, caches.
    if matches!(
        lower.as_str(),
        "src"
            | "target"
            | "tests"
            | "benches"
            | "examples"
            | "node_modules"
            | "dist"
            | "pkg"
            | "cargo.toml"
            | "cargo.lock"
            | "design-files"
    ) {
        return true;
    }
    // Doc / license / internal-report prefixes (any extension).
    if lower.starts_with("readme")
        || lower.starts_with("license")
        || lower.starts_with("licence")
        || lower.starts_with("feedback")
        || lower.starts_with("changelog")
        || lower.starts_with("contributing")
    {
        return true;
    }
    // Source / doc / config / log extensions. ALL `*.toml` and
    // `*.lock` (not just the two Cargo names) so a stray `dev.toml`,
    // `app.toml`, or sibling lockfile never ships.
    [
        ".rs", ".md", ".toml", ".lock", ".log", ".markdown", ".mdx",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_dir() {
            copy_dir(&from, &to)?;
        } else if ft.is_file() {
            fs::copy(&from, &to)?;
        }
        // Symlinks intentionally ignored — bundles are meant to be
        // self-contained and portable to remote object storage.
    }
    Ok(())
}
/// Emit the domain-verification files universal links / App Links need,
/// from `[package.metadata.idealyst.app.links]`:
///
/// - `.well-known/apple-app-site-association` (iOS / macOS universal links;
///   needs `apple_team_id`),
/// - `.well-known/assetlinks.json` (Android App Links; needs
///   `android_cert_fingerprints`).
///
/// The OS fetches them from EVERY listed domain before it lets the app open
/// that domain's links, so the web build carries them and whatever serves
/// the domain must serve them (AASA with `Content-Type: application/json`,
/// no redirects). Written after staging (which wipes the dir) and before
/// compression. Returns a warning per file the declared domains need but the
/// manifest lacks the identifier for — the links then open the browser
/// instead of the app, which is otherwise silent.
fn stage_well_known(bundle_dir: &Path, app: &build_ios::AppMetadata) -> Result<Vec<String>> {
    let links = &app.links;
    let mut warnings = Vec::new();
    if links.domains.is_empty() {
        return Ok(warnings);
    }
    let bundle_id = app.require_bundle_id()?;
    let dir = bundle_dir.join(".well-known");
    let mut write = |name: &str, body: Option<String>, missing: &str| -> Result<()> {
        match body {
            Some(body) => {
                fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
                let path = dir.join(name);
                fs::write(&path, body).with_context(|| format!("write {}", path.display()))
            }
            None => {
                warnings.push(format!(
                    "links: `domains` declared but no `{missing}` — skipping .well-known/{name}; \
                     those links will open the browser, not the app"
                ));
                Ok(())
            }
        }
    };
    write(
        "apple-app-site-association",
        links.apple_app_site_association(bundle_id),
        "apple_team_id",
    )?;
    write("assetlinks.json", links.asset_links(bundle_id), "android_cert_fingerprints")?;
    Ok(warnings)
}


/// Replace every compressible file in `bundle_dir` with its gzipped
/// bytes (keeps the original filename). Skips formats that are already
/// compressed — re-gzipping wastes bytes and CPU and would force the
/// host to advertise the wrong Content-Type.
fn gzip_bundle(bundle_dir: &Path) -> Result<()> {
    fn walk(dir: &Path, on_file: &mut dyn FnMut(&Path) -> Result<()>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let ft = entry.file_type()?;
            if ft.is_dir() {
                walk(&path, on_file)?;
            } else if ft.is_file() {
                on_file(&path)?;
            }
        }
        Ok(())
    }
    walk(bundle_dir, &mut |path| {
        if is_already_compressed(path) {
            return Ok(());
        }
        let bytes = fs::read(path).with_context(|| format!("read {} for gzip", path.display()))?;
        let mut enc = GzEncoder::new(Vec::with_capacity(bytes.len()), Compression::best());
        enc.write_all(&bytes)
            .with_context(|| format!("gzip {}", path.display()))?;
        let gz = enc
            .finish()
            .with_context(|| format!("finalize gzip {}", path.display()))?;
        fs::write(path, gz).with_context(|| format!("write gzipped {}", path.display()))?;
        Ok(())
    })
}

/// Emit a brotli-compressed `.br` sibling for every compressible file in
/// the staged bundle (originals untouched). q11/window-22 — the encode is
/// a one-time build cost, so max quality is free at serve time. A sibling
/// is only kept when it's actually smaller than the original; hosts fall
/// back to the uncompressed file otherwise (tiny files where the brotli
/// framing would win nothing get no sibling).
fn brotli_precompress_bundle(bundle_dir: &Path) -> Result<()> {
    fn walk(dir: &Path, on_file: &mut dyn FnMut(&Path) -> Result<()>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let ft = entry.file_type()?;
            if ft.is_dir() {
                walk(&path, on_file)?;
            } else if ft.is_file() {
                on_file(&path)?;
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(bundle_dir, &mut |path| {
        // Skip already-compressed formats AND any `.br` from a previous
        // run (re-staging syncs over the old bundle dir).
        if !is_already_compressed(path) && path.extension().and_then(|s| s.to_str()) != Some("br") {
            files.push(path.to_path_buf());
        }
        Ok(())
    })?;
    // Quality 11 is single-threaded per stream and is most of a release
    // build's staging: on CrewForge the wasm files alone took 36 s one
    // after another, 12 s of it the main module. Side by side the stage is
    // bound by main's 12 s. (Dropping to quality 9 would take 1.5 s total
    // but ships a 12% larger main — the bytes every visitor downloads.)
    let emitted = std::sync::atomic::AtomicUsize::new(0);
    let saved = std::sync::atomic::AtomicU64::new(0);
    in_parallel_largest_first(files, BROTLI_JOBS, |path| {
        if let Some(saving) = brotli_sibling(&path)? {
            emitted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            saved.fetch_add(saving, std::sync::atomic::Ordering::Relaxed);
        }
        Ok(())
    })?;
    let (emitted, saved) = (emitted.into_inner(), saved.into_inner());
    if emitted > 0 {
        println!(
            "[build-web] brotli: {emitted} precompressed .br sibling(s) emitted ({} KB smaller than the originals); hosts with `brotli_static` / `precompressed` serve them automatically",
            saved / 1024
        );
    }
    Ok(())
}

/// Write `<path>.br` (quality 11, window 22: the encoder defaults
/// brotli's own CLI uses at `-q 11`) and return the bytes saved. When the
/// encoding wins nothing, remove any `.br` left from an earlier build
/// instead: a stale sibling would be served in place of the current
/// file by hosts that prefer precompressed files.
fn brotli_sibling(path: &Path) -> Result<Option<u64>> {
    let bytes = fs::read(path).with_context(|| format!("read {} for brotli", path.display()))?;
    let mut out = Vec::with_capacity(bytes.len() / 2);
    {
        let mut enc = brotli::CompressorWriter::new(&mut out, 4096, 11, 22);
        enc.write_all(&bytes)
            .with_context(|| format!("brotli {}", path.display()))?;
    }
    let sibling = br_sibling(path);
    if out.len() >= bytes.len() {
        remove_if_present(&sibling)?;
        return Ok(None);
    }
    fs::write(&sibling, &out).with_context(|| format!("write {}", sibling.display()))?;
    Ok(Some((bytes.len() - out.len()) as u64))
}

fn br_sibling(path: &Path) -> PathBuf {
    let mut sibling = path.as_os_str().to_owned();
    sibling.push(".br");
    PathBuf::from(sibling)
}

fn remove_if_present(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| format!("remove {}", path.display()))
        }
        _ => Ok(()),
    }
}

/// gzip's two magic bytes. A staged file that starts with them was
/// already compressed in place by `--gzip`.
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// Bring the precompressed forms of the `*.html` pages under `bundle_dir`
/// up to date after something rewrote them once staging finished: the
/// SSG export writes every crawled page, including `index.html`, after
/// the web bundle was staged and compressed.
///
/// With `brotli`, each page gets a fresh `.br` sibling. Without it, any
/// `.br` beside a page is removed, since it holds an older page. With
/// `gzip`, each page is then gzipped in place like the rest of the
/// bundle. A page that already starts with the gzip magic bytes was
/// compressed by staging and is not touched again, so a page the export
/// did not rewrite keeps its forms. Returns how many pages were updated.
pub fn precompress_pages(bundle_dir: &Path, brotli: bool, gzip: bool) -> Result<usize> {
    fn walk(dir: &Path, pages: &mut Vec<PathBuf>) -> Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let ft = entry.file_type()?;
            if ft.is_dir() {
                walk(&path, pages)?;
            } else if ft.is_file() && path.extension().and_then(|s| s.to_str()) == Some("html") {
                pages.push(path);
            }
        }
        Ok(())
    }
    let mut pages = Vec::new();
    walk(bundle_dir, &mut pages)
        .with_context(|| format!("list pages under {}", bundle_dir.display()))?;
    let mut updated = 0;
    for page in pages {
        let bytes = fs::read(&page).with_context(|| format!("read {}", page.display()))?;
        if bytes.starts_with(&GZIP_MAGIC) {
            continue;
        }
        if brotli {
            brotli_sibling(&page)?;
        } else {
            remove_if_present(&br_sibling(&page))?;
        }
        if gzip {
            let mut enc = GzEncoder::new(Vec::with_capacity(bytes.len()), Compression::best());
            enc.write_all(&bytes)
                .with_context(|| format!("gzip {}", page.display()))?;
            let gz = enc
                .finish()
                .with_context(|| format!("finalize gzip {}", page.display()))?;
            fs::write(&page, gz).with_context(|| format!("write gzipped {}", page.display()))?;
        }
        updated += 1;
    }
    Ok(updated)
}

fn is_already_compressed(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|s| s.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "avif"
            | "ico"
            | "woff"
            | "woff2"
            | "mp4"
            | "mov"
            | "webm"
            | "mp3"
            | "ogg"
            | "m4a"
            | "zip"
            | "gz"
            | "br"
    )
}


/// Pick the nightly toolchain name to use for the `--strip-panics`
/// (`-Z build-std`) build.
///
/// We derive `nightly-<host-triple>` from the **active** rustc rather
/// than passing a bare `+nightly`: rustup expands `+nightly` against
/// its *default host triple*, which can differ from the active
/// toolchain's arch (e.g. an x86_64 rustup install driving an
/// Apple-Silicon default toolchain). That mismatch resolves to a
/// wrong-arch nightly that usually lacks the `rust-src` component, so
/// the build fails confusingly. Matching the active host triple avoids
/// that. Falls back to a bare `nightly` if `rustc -vV` can't be parsed.
fn default_nightly_toolchain() -> String {
    let host = Command::new("rustc")
        .arg("-vV")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("host: ").map(str::to_string))
        });
    match host {
        Some(triple) => format!("nightly-{triple}"),
        None => "nightly".to_string(),
    }
}

/// Features the app forwards to the framework rather than owning.
///
/// These were wrapper features that gated `backend-web`; with the
/// wrapper gone they resolve against the `idealyst` facade the app
/// depends on. Anything NOT listed here is one of the app's own
/// features and is passed through untouched.
const FRAMEWORK_FEATURES: &[&str] =
    &["runtime-server", "robot", "hydrate", "ui-overlay", "hot-reload"];

/// Map a CLI-supplied feature name to the spec cargo needs on the app
/// crate: `robot` → `idealyst/robot`, `my-thing` → `my-thing`.
///
/// `aas` is the deprecated alias for `runtime-server` and normalizes to
/// it, which is what the wrapper's `[features]` block did.
pub fn feature_spec(name: &str) -> String {
    match name {
        "aas" => "idealyst/runtime-server".to_string(),
        f if FRAMEWORK_FEATURES.contains(&f) => format!("idealyst/{f}"),
        other => other.to_string(),
    }
}

/// Wall-clock attribution for the build pipeline.
///
/// The web build is a chain of passes with wildly different cost
/// profiles — cargo, wasm-bindgen, the command-export neutralize,
/// wasm-split, premint's second native build, staging, fingerprinting,
/// compression — and until this existed none of them reported a
/// duration. "Why did that rebuild take two minutes" could only be
/// answered by re-running the pieces by hand, so in practice it was
/// answered by guessing, and the guesses were wrong: the packaging
/// passes are a near-constant few seconds and effectively all variance
/// is cargo recompiling upstream crates.
///
/// Mirrors the runtime's `PhaseTimer` convention (see the profiling
/// section of the repo's CLAUDE.md): stable, specific phase names,
/// because they are aggregation keys. Unlike that one this is always on
/// — a handful of `Instant::now()` calls per build is unmeasurable
/// against passes that take seconds, and a profiler you have to enable
/// is a profiler nobody has enabled when they need it.
#[derive(Default)]
struct BuildTimings {
    phases: Vec<(&'static str, std::time::Duration)>,
    reporter: dev_events::Reporter,
}

/// The row a build's events are filed under.
const TARGET: &str = "web";

/// The wasm target triple the web build compiles for.
const TARGET_TRIPLE: &str = "wasm32-unknown-unknown";

impl BuildTimings {
    fn new(reporter: &dev_events::Reporter) -> Self {
        Self { phases: Vec::new(), reporter: reporter.clone() }
    }

    /// Run `f`, record how long it took under `phase`, return its value.
    /// Generic over the return type so it wraps fallible passes without
    /// forcing a `?` inside the closure. Each phase is reported as it
    /// starts and ends, so a status view can say what the build is doing
    /// now rather than only what it did.
    fn time<T>(&mut self, phase: &'static str, f: impl FnOnce() -> T) -> T {
        let start = self.begin(phase);
        let out = f();
        self.record(phase, start.elapsed());
        out
    }

    /// Report `phase` as started and return its start time, for a phase
    /// too long to wrap in [`time`](Self::time); pair with
    /// [`record`](Self::record). Without the start event, anything
    /// watching the stream (the CLI's per-stage memory tracking) never
    /// sees the phase open.
    fn begin(&self, phase: &'static str) -> std::time::Instant {
        self.reporter.emit(dev_events::DevEvent::StageStarted {
            target: TARGET.into(),
            stage: phase.into(),
        });
        std::time::Instant::now()
    }

    /// Record a phase timed elsewhere.
    fn record(&mut self, phase: &'static str, took: std::time::Duration) {
        self.phases.push((phase, took));
        self.reporter.emit(dev_events::DevEvent::StageFinished {
            target: TARGET.into(),
            stage: phase.into(),
            ms: took.as_millis() as u64,
        });
    }

    /// The per-stage summary, longest phase first, plus the total.
    /// Reported at the end of every build.
    fn report(&self) {
        let total: std::time::Duration = self.phases.iter().map(|(_, d)| *d).sum();
        self.reporter.emit(dev_events::DevEvent::BuildTimed {
            target: TARGET.into(),
            stages: self
                .phases
                .iter()
                .map(|(name, d)| dev_events::Timing::new(*name, *d))
                .collect(),
            total_ms: total.as_millis() as u64,
        });
    }
}

/// Identity of the `.wasm` cargo produced, cheap enough to take twice
/// per build.
///
/// Cargo never rewrites an artifact whose fingerprint is fresh, so an
/// unchanged `(len, mtime)` across the `cargo` step means the module the
/// post-cargo passes would consume is byte-for-byte the one they consumed
/// last time. Everything after cargo — wasm-bindgen, wasm-split, wasm-opt
/// — is O(module size) and was running unconditionally: measured on a
/// 217 MB dev module, ~23 s per save with cargo itself reporting 0.3 s,
/// because a save to server-only code (`#[cfg(feature = "server")]`)
/// changes nothing the wasm target compiles yet still triggers the
/// bundle watcher.
///
/// `version` pins the stamp to the build tooling that wrote it: a CLI
/// upgrade that changes what bindgen or split emit must not inherit a
/// `pkg/` produced by the old one.
///
/// `passes` pins it to the options that shape what the passes emit (see
/// [`passes_key`]): the same module split with `--data-prune` and without is
/// two different bundles, and a stamp recorded under one must not let the
/// other skip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WasmStamp {
    len: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
    passes: u64,
}

/// The post-cargo options that change what wasm-bindgen, the splitter and
/// wasm-opt produce from one module. Options that only shape cargo's build
/// are in [`config_key`] (and its target dir) instead; staging reruns every
/// build anyway.
fn passes_key(opts: &BuildOptions) -> u64 {
    let key = format!(
        "split={} prune={:?} release={} hot_patch={}",
        opts.wasm_split, opts.prune_dead_data_min, opts.release, opts.hot_patch,
    );
    // FNV-1a: stable across runs and toolchains, unlike `DefaultHasher`.
    key.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

impl WasmStamp {
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn of(path: &Path, passes: u64) -> Option<Self> {
        let md = fs::metadata(path).ok()?;
        let mtime = md.modified().ok()?;
        let since = mtime.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some(Self {
            len: md.len(),
            mtime_secs: since.as_secs(),
            mtime_nanos: since.subsec_nanos(),
            passes,
        })
    }

    fn encode(&self) -> String {
        format!(
            "{}\n{}\n{}.{:09}\n{:016x}\n",
            Self::VERSION,
            self.len,
            self.mtime_secs,
            self.mtime_nanos,
            self.passes,
        )
    }

    /// `None` for anything but a stamp this exact tooling version wrote.
    fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != Self::VERSION {
            return None;
        }
        let len = lines.next()?.trim().parse().ok()?;
        let (secs, nanos) = lines.next()?.trim().split_once('.')?;
        let passes = u64::from_str_radix(lines.next()?.trim(), 16).ok()?;
        Some(Self {
            len,
            mtime_secs: secs.parse().ok()?,
            mtime_nanos: nanos.parse().ok()?,
            passes,
        })
    }

    fn read(path: &Path) -> Option<Self> {
        fs::read_to_string(path).ok().and_then(|t| Self::decode(&t))
    }

    /// Best effort: a stamp that fails to write costs one redundant set
    /// of passes next time, which is exactly today's behaviour.
    fn write(&self, path: &Path, reporter: &dev_events::Reporter) {
        if let Err(e) = fs::write(path, self.encode()) {
            reporter.warn(
                "build-web",
                format!("could not record the wasm stamp at {}: {e}", path.display()),
            );
        }
    }
}

/// May the post-cargo passes be skipped?
///
/// Only when all four hold: cargo left the module exactly as it found it
/// (`before == after`, both present), the passes last ran to completion
/// over that same module (`recorded == after` — the stamp is written only
/// after they succeed), and their outputs are still in `pkg/`. Any doubt
/// runs the passes: the failure mode of a wrong `true` is a stale bundle
/// that looks built, and that is worse than 20 s.
fn passes_skippable(
    before: Option<&WasmStamp>,
    after: Option<&WasmStamp>,
    recorded: Option<&WasmStamp>,
    outputs_present: bool,
) -> bool {
    match (before, after, recorded) {
        (Some(b), Some(a), Some(r)) => outputs_present && b == a && r == a,
        _ => false,
    }
}

/// Drop every `.wasm-stamp-*` in `build_dir` except `keep`: see the caller.
fn clear_other_pass_stamps(build_dir: &Path, keep: &Path) {
    for entry in fs::read_dir(build_dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path != keep && entry.file_name().to_string_lossy().starts_with(".wasm-stamp-") {
            let _ = fs::remove_file(path);
        }
    }
}

/// Short stable key for every option that invalidates the WHOLE cargo
/// build graph, used to give each build configuration its own target dir.
///
/// The flags below do not invalidate one crate — they invalidate all of
/// them, because they ride in `CARGO_ENCODED_RUSTFLAGS` (the `--cfg`s,
/// `--export-table`, the panic strategy) or change feature unification
/// (`hydrate`, `user_features`) or the profile (`debuginfo`). Sharing one
/// target dir across them means every toggle is a full cold rebuild of
/// the framework, and — worse — that two *different commands* silently
/// evict each other's cache. `idealyst dev --web` builds with
/// `idealyst/hydrate` on and `idealyst build --web` builds it off, so
/// alternating them used to recompile everything each way; you could see
/// both fingerprints sitting in one dir as two `libidea_ui-*.rlib`s.
///
/// Keying the directory turns "recompile the world" into "switch
/// directories". The cost is disk: each configuration you actually use
/// keeps its own dependency build. Directories are created lazily, so an
/// unused combination costs nothing.
///
/// # One exception to the sharing: an armed hot-patch tier
///
/// With `hot_patch` on, the key also carries the PROJECT, so each app
/// gets a directory of its own. A patch replays the app crate's captured
/// rustc argv minutes after the build that captured it, outside cargo's
/// lock, against whatever rlibs and rmetas are on disk by then — and a
/// sibling app's build in a shared directory rewrites some of them in
/// place. `backend-web` ships a cdylib, so cargo gives its rlib no hash
/// suffix: every app writes the one `libbackend_web.rlib`. Measured: with
/// the user's lab session and CrewForge sharing a directory, the replay
/// failed with "can't find crate for `crewforge_ui_shared`", the
/// locator's log reading `video -> backend_web: Rejecting via hash`. The
/// captures (`idealyst-hotpatch/captures/<crate>.json`, keyed by crate
/// name) live under the directory too, so they separate with it.
fn config_key(opts: &BuildOptions, project_dir: &Path) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    if opts.hot_patch {
        let project = project_dir
            .canonicalize()
            .unwrap_or_else(|_| project_dir.to_path_buf());
        h.update(b"hot-patch\x1f");
        h.update(project.to_string_lossy().as_bytes());
        h.update(b"\x1f");
    }
    // Every field here MUST be one that invalidates the whole graph. Adding
    // a field that doesn't just fragments the cache for no benefit; leaving
    // one out reintroduces the thrash this exists to prevent.
    h.update([
        opts.release as u8,
        opts.premint as u8,
        opts.premint_only as u8,
        opts.premint_report as u8,
        opts.wasm_split as u8,
        opts.strip_panics as u8,
        opts.hydrate as u8,
    ]);
    h.update(opts.debuginfo.cargo_value().as_bytes());
    h.update(b"\x1f");
    h.update(opts.dev_opt.key_tag().as_bytes());

    // Feature order reaches cargo sorted+deduped; mirror that so a caller
    // passing the same set in a different order lands in the same dir.
    let mut features: Vec<&str> = opts.user_features.iter().map(String::as_str).collect();
    features.sort_unstable();
    features.dedup();
    for f in features {
        h.update(b"\x1f");
        h.update(f.as_bytes());
    }
    // An app with `plugin_components` links through the linker shim
    // (`link_shim`), and cargo puts the wasm32 linker in every unit's
    // fingerprint: sharing a dir with an app that links without it would
    // rebuild the whole graph each time the other one built. Hashed only
    // when on, so every other app keeps its key.
    if parse_manifest(project_dir).is_ok_and(|m| m.app.web.plugin_components.is_some()) {
        h.update(b"\x1flink-shim");
    }
    let digest = h.finalize();
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// Human-readable rendering of the same options [`config_key`] hashes.
/// Logged next to the resolved target dir so a directory full of opaque
/// `idealyst-web-<hex>` names is still debuggable.
fn config_summary(opts: &BuildOptions) -> String {
    let mut parts = vec![if opts.release { "release" } else { "dev" }.to_string()];
    if opts.premint_only {
        parts.push("premint-only".into());
    } else if opts.premint {
        parts.push("premint".into());
    }
    if opts.premint_report {
        parts.push("premint-report".into());
    }
    if !opts.wasm_split {
        parts.push("no-split".into());
    }
    if opts.strip_panics {
        parts.push("strip-panics".into());
    }
    if opts.hydrate {
        parts.push("hydrate".into());
    }
    parts.push(format!("debug={}", opts.debuginfo.cargo_value().trim_matches('"')));
    if !opts.release {
        parts.push(format!("opt={:?}", opts.dev_opt).to_lowercase());
    }
    for f in &opts.user_features {
        parts.push(format!("+{f}"));
    }
    parts.join(", ")
}

/// Profile settings wasm-split depends on, passed as `--config` rather
/// than written into a manifest.
///
/// The app crate is built directly, so the profile comes from the
/// *app's* workspace, which the framework doesn't own and shouldn't edit
/// — so they're injected per-invocation.
/// Each is load-bearing:
///
/// * `lto = "off"` — `"fat"` LTO inlines `#[wasm_split]`-annotated
///   functions back into their callers, putting the body in the main
///   bundle and leaving the chunk a stub. wasm-opt's per-chunk pass
///   recovers most of the size win anyway.
/// * `codegen-units = 1` — fewer cross-unit indirections gives
///   wasm-split's reachability walker more precision (it is pessimistic
///   across CU boundaries).
/// * `strip = "none"` — keeps the `name` section wasm-split's call-graph
///   matching pairs functions by; wasm-opt strips it as a final step.
/// * `debug = 0` — no DWARF. The splitter reads `name`, `linking` and
///   `reloc.*` and never DWARF, so `debug = "limited"` only buys a
///   bigger module for every post-cargo pass: on CrewForge 146 MB of
///   232 MB, a 2.9 GB wasm-bindgen instead of 1.5 GB, and a cold release
///   build of 306 s instead of 197 s, for byte-identical split output.
///
/// `[profile.dev.package."*"] opt-level = 3` optimizes DEPENDENCIES
/// only (the glob excludes the app crate, so app iteration stays fast to
/// compile). Without it, compute-heavy dependency crates — a CPU
/// rasterizer's un-inlined inner loops — run 10-40x slower in dev.
///
/// The two dev-only settings beside it are pure iteration cost, and both
/// override whatever the app's own workspace declares (that is what
/// `--config` does — same as the opt-level line above):
///
/// * `debug` — cargo defaults dev to `2`, which on wasm means a dev
///   bundle carries full DWARF with no sidecar to put it in. See [`DebugInfo`]; `--debuginfo full` restores
///   cargo's default for a debugging session.
/// * `lto = "off"` — `false` (cargo's dev default) still runs thin-LOCAL
///   LTO across the crate's own codegen units. `-Ztime-passes` on the
///   website's app crate attributes 0.63s per rebuild to it, buying
///   nothing a dev build wants.
///
/// Under the default [`DevOpt::Optimized`] the app crate's own
/// `opt-level` is deliberately NOT set: dropping
/// it to 0 measured *slower* end-to-end (10.4s vs 9.1s on the website)
/// and 30% larger, because unoptimized IR costs more to emit and link
/// than the `-Oz` passes cost to run.
fn profile_config_args(release: bool, debuginfo: DebugInfo, dev_opt: DevOpt) -> Vec<String> {
    let settings: Vec<String> = if release {
        [
            "profile.release.opt-level=\"z\"",
            "profile.release.codegen-units=1",
            "profile.release.lto=\"off\"",
            "profile.release.panic=\"abort\"",
            "profile.release.strip=\"none\"",
            "profile.release.debug=0",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect()
    } else {
        let debug = debuginfo.cargo_value();
        let mut v = vec![
            format!("profile.dev.debug={debug}"),
            format!("profile.dev.package.\"*\".debug={debug}"),
            "profile.dev.lto=\"off\"".to_string(),
        ];
        match dev_opt {
            DevOpt::Fast => {
                // `profile.dev.opt-level` is the half that does anything
                // here: `package."*"` skips workspace members, so without
                // it a framework-crate edit still recompiles every member
                // at the workspace's `opt-level`. Deps drop to 1 rather
                // than 0 because they rebuild rarely and their codegen
                // quality still shows up in dev runtime.
                v.push("profile.dev.opt-level=0".to_string());
                v.push("profile.dev.package.\"*\".opt-level=1".to_string());
            }
            DevOpt::Optimized => {
                v.push("profile.dev.package.\"*\".opt-level=3".to_string());
            }
            DevOpt::App(level) => {
                v.push("profile.dev.package.\"*\".opt-level=3".to_string());
                v.push(format!("profile.dev.opt-level={}", level.min(3)));
            }
        }
        v
    };
    settings
        .iter()
        .flat_map(|s| ["--config".to_string(), s.clone()])
        .collect()
}

/// Fail early, and in the app author's terms, when the crate has no
/// binary target.
///
/// The app crate is the artifact now, so it needs a `main`. Without this
/// the failure is cargo's `no bin target named ...`, which says nothing
/// about the one line that fixes it.
fn ensure_entry_point(project_dir: &Path, bin_name: &str) -> Result<()> {
    if project_dir.join("src/main.rs").is_file() {
        return Ok(());
    }
    // An explicit `[[bin]]` can put the entry anywhere, so a missing
    // `src/main.rs` is only a problem if the manifest doesn't declare
    // one either.
    //
    // Matched per line with comments stripped, NOT as a substring of the
    // whole file: the scaffold's own Cargo.toml mentions `[[bin]]` in a
    // prose comment, and a raw `contains` therefore reported every
    // freshly-scaffolded project as having an entry point — swapping the
    // one actionable message below for cargo's bare `no bin target
    // named <app>`.
    let manifest = fs::read_to_string(project_dir.join("Cargo.toml")).unwrap_or_default();
    let declares_bin = manifest
        .lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .any(|line| line == "[[bin]]");
    if declares_bin {
        return Ok(());
    }
    anyhow::bail!(
        "{} has no binary target, so there is nothing to build.\n\n\
         An idealyst app IS its binary now — there is no generated wrapper \
         crate supplying the entry point. Add `src/main.rs`:\n\n    \
         idealyst::entry!({});\n\n\
         and depend on the facade in Cargo.toml:\n\n    \
         [dependencies]\n    idealyst = \"1.2\"",
        project_dir.display(),
        bin_name.replace('-', "_"),
    )
}

/// The link args a non-splitting hot-patch base build passes, without
/// the `link-args=` prefix `-C` needs.
///
/// Public so the end-to-end test drives a real build with exactly the set
/// the pipeline uses, rather than a copy of it that drifts.
pub fn hot_patch_link_args() -> Vec<String> {
    wasm_link_args(false, true)
        .into_iter()
        .map(|a| a.trim_start_matches("link-args=").to_string())
        .collect()
}

/// The `-C link-args=…` entries the wasm link needs, as a pure
/// function of the two switches that decide them.
///
/// Extracted so the combination is testable: it is three interacting
/// flags whose wrong pairing is invisible in a build log and shows up
/// as either a bloated release bundle or a hot patch that cannot link.
fn wasm_link_args(wasm_split: bool, hot_patch: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |arg: &str| {
        let arg = format!("link-args={arg}");
        if !out.contains(&arg) {
            out.push(arg);
        }
    };

    if wasm_split {
        // Relocation records are the splitter's input and nothing else's:
        // wasm-bindgen ignores them and the compaction drops them. Emitted
        // without a splitter to consume them they only make the module
        // bigger for every pass — and the browser — to read.
        push("--emit-relocs");
    } else {
        // `--no-split`'s inline loader wakes the Rust future through the
        // main module's function table, which LLD only exports when asked.
        // The splitter adds that export itself, so this rides the no-split
        // path alone rather than being set unconditionally — an exported
        // table roots every entry, which would cost release builds DCE.
        push("--export-table");
    }

    if hot_patch {
        // A patchable base module. Dev-only, and only when the hot-patch
        // tier is actually armed.
        //
        // The shape of this set is decided by one measured fact: in hybrid
        // mode wasm-bindgen runs its own dead-code pass, and it does not care
        // what the linker kept. On the probe crate, rustc linked 2993
        // functions under `--no-gc-sections` and wasm-bindgen cut them to
        // 560, keeping only what the exports and the element segment
        // reach. So the flags below are not the mechanism that makes a
        // function survivable — `hotpatch_base::prepare_base_module` is,
        // by rooting every function in the table before wasm-bindgen
        // runs. These flags exist to give that pass something to work
        // with and to let the runtime grow what it produced.
        //
        // Notably absent, both deliberately:
        //
        // * `--export-dynamic`. It exports ~1700 symbols instead of ~70,
        //   and none of them is a `__<Name>_hot_impl`: a private Rust
        //   `fn` has internal linkage and is not a dynamic symbol. It
        //   buys module size and no patchability.
        // * `-Clink-dead-code`. The obvious companion — keep the
        //   monomorphizations a patch might call rather than only the
        //   reachable ones — and it PANICS wasm-bindgen 0.2.128 outright:
        //
        //       wasm-bindgen-cli-support/src/descriptor.rs:324
        //       index out of bounds: the len is 0 but the index is 0
        //
        //   Measured both with and without `--export-dynamic`; the flag
        //   alone is enough. The cost of leaving it off is that a patch
        //   referencing a never-codegened function fails to link, which is
        //   loud and falls back to a rebuild.
        push("--no-gc-sections");
        push("--export-table");
        push("--export-memory");
        // The page's patch loader calls `funcs.grow(ifunc_count)` to make
        // room for the patch's functions. A fixed-size table makes that
        // throw.
        push("--growable-table");
        // The `linking` custom section, which survives wasm-bindgen and is
        // the only place a merged function's several names are still
        // distinguishable. Merging is rare in dev builds, but a wrong
        // pairing here is a silent mis-dispatch, so we keep
        // the evidence rather than assume.
        push("--emit-relocs");
        // A PIC patch's prologue reads these to find the stack and the
        // heap. They are LLD-internal globals and are not exported by
        // default.
        push("--export=__stack_pointer");
        push("--export=__heap_base");
        push("--export=__data_end");
    }
    out
}

/// The module the page runs, as the hot-patch tier must read it.
///
/// The build's own `pkg/` (`wrapper_pkg`), never the staged bundle's.
/// Staging a full-stack project's bundle content-addresses every file
/// (`<lib>_bg.<hash>.wasm`) and may gzip it in place, so the plain name
/// does not exist there and a patch read from it fails with "No such
/// file or directory". The build's copy is the same bytes: staging only renames and
/// compresses, after packaging finished (own mode's glue pass, or
/// wasm-bindgen and the neutralize pass in hybrid mode).
pub fn served_wasm_path(wrapper_pkg: &Path, lib_name: &str) -> PathBuf {
    wrapper_pkg.join(format!("{lib_name}_bg.wasm"))
}

/// Where a hot-patch base build writes its captured rustc invocations.
///
/// A function rather than a constant because the dev loop has to name
/// the same directory the build wrote to, and the two live in different
/// crates — a path spelled twice is a path that drifts.
pub fn captures_dir(target_dir: &Path) -> PathBuf {
    target_dir.join("idealyst-hotpatch/captures")
}

/// Where a hot-patch dev loop writes the patch modules it serves.
///
/// Under the STAGED bundle directory rather than `target/`, because the
/// page fetches them over the same origin it fetched the bundle from.
pub fn patches_dir(staged_dir: &Path) -> PathBuf {
    staged_dir.join("pkg/hotpatch")
}

/// The URL path a patch written by [`patches_dir`] is served at.
pub fn patch_url_path(file_name: &str) -> String {
    format!("/pkg/hotpatch/{file_name}")
}

/// Run `cargo build --target wasm32-unknown-unknown` against the
/// app crate. When splitting, `-C link-args=--emit-relocs` is set so the
/// rustc-emitted wasm carries the relocation info the splitter needs
/// to identify indirect-call targets per chunk; a non-splitting build
/// leaves them out, because nothing downstream reads them.
///
/// Flags reach cargo through `CARGO_ENCODED_RUSTFLAGS` (`\x1f`-separated)
/// rather than the space-separated `RUSTFLAGS`, because release builds add
/// `--remap-path-prefix` flags that embed filesystem paths — a space in one
/// would otherwise split it into two garbage arguments. Any user-supplied
/// `RUSTFLAGS` is folded in, since cargo ignores it once the encoded form
/// is set.
fn cargo_build_wasm(
    reporter: &dev_events::Reporter,
    project_dir: &Path,
    bin_name: &str,
    target_dir: &Path,
    release: bool,
    wasm_split: bool,
    hot_patch: bool,
    debuginfo: DebugInfo,
    dev_opt: DevOpt,
    strip_panics: bool,
    premint: bool,
    premint_only: bool,
    premint_report: bool,
    hydrate: bool,
    user_features: &[String],
    source: &FrameworkSource,
    project_root: &Path,
    plugin_components: Option<&[String]>,
) -> Result<Vec<String>> {
    let mut cmd = Command::new("cargo");
    // `panic_immediate_abort` lives in std/core, so stripping panics
    // means recompiling std from source with `-Z build-std` — both of
    // which are nightly-only. We select nightly via the rustup `+`
    // shim rather than touching the user's default toolchain. Override
    // the toolchain name with `IDEALYST_NIGHTLY` if the default isn't
    // right on a given machine (e.g. to pin a nightly date).
    if strip_panics {
        let toolchain =
            std::env::var("IDEALYST_NIGHTLY").unwrap_or_else(|_| default_nightly_toolchain());
        cmd.arg(format!("+{toolchain}"));
    }
    cmd.current_dir(project_dir)
        .arg("build")
        .args(["--target", "wasm32-unknown-unknown"])
        // The binary target IS the app entry point. Named explicitly so
        // a crate that also has a lib (the normal shape — components in
        // `lib.rs`, `entry!` in `main.rs`) doesn't build both.
        .args(["--bin", bin_name])
        .arg("--target-dir")
        .arg(target_dir)
        .args(profile_config_args(release, debuginfo, dev_opt));
    if release {
        cmd.arg("--release");
    }
    if strip_panics {
        // Rebuild std so the panic-strip applies to it (not just the user
        // crates). `panic_abort` must be listed explicitly alongside `std`.
        //
        // `panic_immediate_abort` is a panic strategy on current nightlies
        // (rustc ~1.98+), not a build-std feature —
        // `-Z build-std-features=panic_immediate_abort` `compile_error!`s in
        // `core::panicking`. It is selected via `-Zunstable-options
        // -Cpanic=immediate-abort` in RUSTFLAGS below (still requires
        // `-Z build-std` to recompile core).
        cmd.args(["-Z", "build-std=std,panic_abort"]);
    }
    // One `--features` list against the app crate. Framework features
    // are spelled `idealyst/<f>`, which cargo accepts because `idealyst`
    // is a direct dependency of the app.
    let mut features: Vec<String> = user_features.iter().map(|f| feature_spec(f)).collect();
    if hydrate {
        features.push("idealyst/hydrate".to_string());
    }
    features.sort();
    features.dedup();
    if !features.is_empty() {
        cmd.arg("--features").arg(features.join(","));
    }
    // Before compiling, not at the bindgen step after it: a mismatched
    // wasm-bindgen CLI otherwise costs a whole build to discover.
    preflight_wasm_bindgen_cli(reporter, project_dir, bin_name, &features)?;
    // The progress bar's total: this build's dependency closure, resolved
    // beside the build with the same features and platform.
    let closure = dev_events::process::Closure {
        manifest_dir: project_dir.to_path_buf(),
        platform: Some("wasm32-unknown-unknown".into()),
        features: features.clone(),
    };
    // Flags are assembled as a LIST and handed to cargo via
    // `CARGO_ENCODED_RUSTFLAGS` (`\x1f`-separated) rather than the
    // space-separated `RUSTFLAGS`. The remap flags below embed filesystem
    // paths, and a space anywhere in them (`/Users/Jane Smith/...`) would
    // split one flag into two garbage arguments under `RUSTFLAGS`.
    //
    // Setting the encoded form makes cargo ignore every other rustflags
    // source — env `RUSTFLAGS` and cargo config alike — so whatever cargo
    // would have used is folded in first, in cargo's order, plus
    // `IDEALYST_WASM_RUSTFLAGS` for this build alone (see `rustflags`).
    let cargo_home = std::env::var_os("CARGO_HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cargo")));
    let mut flags: Vec<String> = rustflags::base_wasm_rustflags(
        project_dir,
        cargo_home.as_deref(),
        &|k| std::env::var(k).ok(),
        &rustflags::wasm_cfg,
    )
    .flags;
    // `+simd128`: enable wasm SIMD so SIMD-centric deps (e.g. `vello_cpu`/
    // `fearless_simd`, behind `hayro`'s PDF rasterization) take their vectorized
    // path instead of the scalar fallback — a large speedup for CPU rasterization.
    // No `SharedArrayBuffer` / cross-origin isolation involved (that's wasm
    // *threads*); this is pure codegen and orthogonal to wasm-split. Supported by
    // all evergreen browsers (Chrome/Firefox 2021+, Safari 16.4+).
    flags.push("-C".into());
    flags.push("target-feature=+simd128".into());
    for arg in wasm_link_args(wasm_split, hot_patch) {
        flags.push("-C".into());
        flags.push(arg);
    }
    if premint {
        // Flip the `stylesheet!`-generated builders to their preminted
        // fast path (`StyleSource::Preminted` for all-constant
        // applications). Paired with the native dump build that emits
        // the matching `pkg/premint.css` — see the `premint` module.
        flags.push("--cfg".into());
        flags.push("idealyst_premint".into());
    }
    if premint_report {
        // Diagnostic only — the engine STAYS, so the app renders while it
        // reports. See `style_attach::report`.
        flags.push("--cfg".into());
        flags.push("idealyst_premint_report".into());
    }
    if strip_panics {
        // Select the `immediate-abort` panic strategy (the modern replacement
        // for the removed `panic_immediate_abort` build-std feature). Applies to
        // every crate incl. the `-Z build-std` core/std rebuild above, so panic
        // paths + their `#[track_caller]` location strings are dropped bundle-wide.
        flags.push("-Zunstable-options".into());
        flags.push("-Cpanic=immediate-abort".into());
    }
    if premint_only {
        // Strip the runtime style engine. Paired with `--cfg
        // idealyst_premint` (set above) — without that this would remove the
        // engine AND leave nothing to render styles with.
        flags.push("--cfg".into());
        flags.push("idealyst_premint_only".into());
    }
    if release {
        // Keep the build machine's absolute paths out of the shipped wasm.
        // These are NOT debug info — they are panic `Location` strings in live
        // `.rodata` that `wasm-opt --strip-debug` cannot reach — so without
        // this a deployed bundle discloses the builder's home directory,
        // username, toolchain version, and dependency inventory. See
        // `build_ios::remap_path_flags` for the mechanism and the ordering
        // rule. Release only: dev builds keep real paths so panics stay
        // clickable in the terminal and devtools.
        flags.extend(remap_path_flags(source, project_root));
    }
    cmd.env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));

    // Capture each crate's exact rustc invocation, so a later save can
    // replay the user crate's with `--emit=obj` and get a patch whose
    // symbols hash identically to this build's. See `hotpatch_build`
    // for why re-deriving the invocation instead cannot work.
    if hot_patch {
        match std::env::current_exe() {
            Ok(idealyst) => {
                let dir = captures_dir(target_dir);
                if let Err(e) = fs::create_dir_all(&dir) {
                    reporter.warn(
                        "build-web",
                        format!("hot patch disabled: cannot create {}: {e}", dir.display()),
                    );
                } else {
                    for (key, value) in hotpatch_build::capture_env(&idealyst, &dir) {
                        cmd.env(key, value);
                    }
                }
            }
            // Without our own path there is nothing to point RUSTC_WRAPPER
            // at. The build still succeeds; the first save falls back to a
            // rebuild with "no capture" as the stated reason.
            Err(e) => reporter.warn(
                "build-web",
                format!("hot patch disabled: cannot find this binary: {e}"),
            ),
        }
    }

    reporter.log(
        "build-web",
        format!(
            "cargo build --target wasm32-unknown-unknown{}{} (in {})",
            if release { " --release" } else { "" },
            if strip_panics {
                " -Z build-std (panic_immediate_abort)"
            } else {
                ""
            },
            project_dir.display(),
        ),
    );
    // The component table of an app that loads remote bundles: compiled in
    // when one exists, rewritten from the linked module's exports, and the
    // bin relinked when it changed. See `remote_table`.
    let module = target_dir
        .join("wasm32-unknown-unknown")
        .join(if release { "release" } else { "debug" })
        .join(format!("{bin_name}.wasm"));
    let table = remote_table::table_path(&module);
    let mut use_table = fs::read_to_string(&table).is_ok_and(|t| remote_table::is_current(&t));
    // An app that names its `plugin_components` links through the shim, which
    // keeps the registrations from being exported (see `link_shim`) and
    // writes their names here for the table.
    let seen = remote_table::seen_path(&module);
    if plugin_components.is_some() {
        let toolchain = strip_panics.then(|| std::env::var("IDEALYST_NIGHTLY").unwrap_or_else(|_| default_nightly_toolchain()));
        for (key, value) in link_shim::env(&target_dir.join("idealyst-link"), project_dir, toolchain.as_deref(), &bin_name.replace('-', "_"), &seen)? {
            cmd.env(key, value);
        }
    }
    let mut stale_retried = false;
    let mut unit_messages = Vec::new();
    // At most: a link before the shim was in use, a stale table's failed
    // link, the link without it, and the link with the rewritten one.
    for _ in 0..4 {
        // A copy per pass: `run_cargo` appends its own flags to the
        // command it is given, and cargo refuses `--color` twice.
        let mut pass = remote_table::command_copy(&cmd);
        if use_table {
            pass.env(remote_table::TABLE_ENV, &table);
        } else {
            pass.env_remove(remote_table::TABLE_ENV);
        }
        // Captured, not inherited: every line cargo writes becomes an event
        // (the plain sink prints it exactly as cargo would have), and its
        // JSON messages become progress and structured diagnostics.
        let (status, summary) =
            dev_events::process::run_cargo(&mut pass, reporter, TARGET, Some(closure.clone()))
                .with_context(|| "exec cargo")?;
        unit_messages.extend(summary.unit_messages);
        if !status.success() {
            if use_table && !stale_retried && remote_table::stale_table_failure(&summary.error_texts) {
                reporter.log(
                    "build-web",
                    "the component table names a registration that no longer exists: linking without it",
                );
                let _ = fs::remove_file(&table);
                use_table = false;
                stale_retried = true;
                continue;
            }
            return Err(cargo_failure(status, strip_panics));
        }
        let compiled = if use_table { fs::read_to_string(&table).ok() } else { None };
        let linked = if plugin_components.is_some() {
            let Some(names) = link_shim::read_seen(&seen) else {
                // Linked before the shim was in use (cargo found the module
                // fresh): remove cargo's own output for the bin, which makes
                // it link again, through the shim. The copy cargo makes of it
                // (`module`) is not one it checks.
                remove_bin_outputs(&module, &bin_name.replace('-', "_"))?;
                continue;
            };
            remote_table::registrations_named(names.iter().map(String::as_str))?
        } else {
            let wasm = fs::read(&module).with_context(|| format!("read {}", module.display()))?;
            remote_table::registrations(&wasm)?
        }
        .limited_to(plugin_components);
        match remote_table::next_step(compiled.as_deref(), &linked) {
            remote_table::Next::Done => return Ok(unit_messages),
            remote_table::Next::Rebuild(source) => {
                fs::write(&table, source).with_context(|| format!("write {}", table.display()))?;
                reporter.log("build-web", "the component table changed: relinking with the new one");
                use_table = true;
            }
        }
    }
    anyhow::bail!("the component table at {} did not settle after four links", table.display())
}

/// Remove the modules rustc linked for bin crate `krate`
/// (`deps/<krate>-<hash>.wasm` beside `module`), so the next cargo build
/// links it again.
fn remove_bin_outputs(module: &Path, krate: &str) -> Result<()> {
    let deps = module.parent().map(|d| d.join("deps")).context("the module has no directory")?;
    for entry in fs::read_dir(&deps).with_context(|| format!("read {}", deps.display()))? {
        let path = entry?.path();
        if link_shim::is_module_of(&path, krate) {
            fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        }
    }
    Ok(())
}

/// The error for a failed `cargo build` of the app's wasm.
fn cargo_failure(status: std::process::ExitStatus, strip_panics: bool) -> anyhow::Error {
    if strip_panics {
        return anyhow::anyhow!(
            "cargo exited with {status}\n\n\
             `--strip-panics` recompiles std on nightly via `-Z build-std`, which needs:\n  \
             * a *recent* nightly (an old rolling `nightly` may fail to parse the workspace manifest — `rustup update nightly`)\n  \
             * the `rust-src` component for that nightly (`rustup component add rust-src --toolchain <nightly>`)\n\
             Pin a specific known-good nightly with `IDEALYST_NIGHTLY=nightly-YYYY-MM-DD`.\n\
             Or drop `--strip-panics` to build on the default stable toolchain."
        );
    }
    anyhow::anyhow!("cargo exited with {status}")
}

/// The flags `wasm-bindgen --target web` gets beyond the target, by
/// whether the splitter runs afterwards. Pure, so the decision is
/// pinned by `wasm_bindgen_flag_tests` — a wrong pairing is invisible in
/// a build log.
///
/// `--keep-lld-exports` rides BOTH paths, for two different reasons:
///
/// * Splitting: without it wasm-bindgen strips the LLD-emitted exports
///   the splitter uses to identify per-chunk reachable code, and it
///   conservatively keeps everything in main.
/// * Not splitting: the inline `__wasm_split.js` wakes each lazy future
///   through the main module's `__indirect_function_table`, which
///   `cargo_build_wasm` asks LLD to export (`--export-table`) on exactly
///   this path — and wasm-bindgen's gc drops every LLD export it is not
///   told to keep. Without it the table never reaches JS, the loader's
///   `main().__indirect_function_table.get(...)` throws `Cannot read
///   properties of undefined (reading 'get')`, and every
///   `#[component(lazy)]` in a dev session sits on its loading UI
///   forever (CrewForge: 54 exports, no table). The flag pins every export as a GC root, so the
///   no-split module is larger than bindgen's own dead-code pass alone
///   would make it; that is the price of a working loader.
///
/// The splitter adds one of its own:
///
/// * `--no-demangle` keeps the mangled names reloc records carry, so
///   the splitter's matching works — without it the website's lazy
///   hero-simulator chunk measured 469 bytes. A non-splitting build gets
///   demangled names, which is what a person wants in a stack trace.
///
/// It does NOT take `--keep-debug`: the splitter's symbol matching does
/// not need it. wasm-bindgen 0.2.128 passes the `name`, `linking` and
/// `reloc.*` sections through without it; what
/// the flag keeps is DWARF, which the splitter never reads and the
/// neutralize pass dropped anyway. On CrewForge it cost wasm-bindgen
/// 2.9 GB / 7.7 s against 2.1 GB / 1.5 s without.
///
/// A hot-patch base build takes `--no-demangle` for its own reason: the
/// jump table is built by pairing the base's function names against the
/// patch's, and they have to be MANGLED on both sides, since the patch is
/// linked by wasm-ld and never sees wasm-bindgen at all. A demangled base
/// pairs with nothing. It does not take `--keep-debug` either: base prep
/// already drops the DWARF, so the flag would keep nothing and only switch
/// on walrus's per-instruction offset tracking — measured on CrewForge's
/// base, 11.7 s / 6.2 GB with it and 5.7 s /
/// 5.6 GB without, byte-identical output.
fn wasm_bindgen_flags(split: bool, hot_patch: bool) -> &'static [&'static str] {
    if hot_patch {
        &["--keep-lld-exports", "--no-demangle"]
    } else if split {
        &["--keep-lld-exports", "--no-demangle"]
    } else {
        &["--keep-lld-exports"]
    }
}

/// Hybrid mode: run `wasm-bindgen --target web` to turn the
/// glue-extracted wasm into the JS-callable wasm-bindgen output. The flags are
/// [`wasm_bindgen_flags`]'s decision.
/// Fail before compiling when this build will run wasm-bindgen and the
/// installed CLI can't process its module.
///
/// A HYBRID build (the app links wasm-bindgen on wasm32 — wgpu, web-sys)
/// runs the wasm-bindgen CLI over the linked module, and the CLI only
/// accepts a module from EXACTLY its own version ("rust Wasm file schema
/// version: 0.2.129 / this binary schema version: 0.2.125"). An ordinary
/// `cargo update` moves the library; the CLI stays. Without this check the
/// mismatch surfaced only after the whole compile.
///
/// Whether the build is hybrid is asked of `cargo tree -p <app>` on wasm32
/// with the build's own features: it resolves features per package the way
/// `cargo build --bin` does. Not `cargo metadata`, which unifies features
/// across the whole workspace and so reports `web-glue`'s optional
/// wasm-bindgen bridge for an own-mode app that shares a workspace with a
/// hybrid one. When the probe itself fails the build proceeds — this check
/// never blocks a build it can't reason about. Checked once per process per
/// (app, features), so a dev session's rebuilds pay for it once.
fn preflight_wasm_bindgen_cli(
    reporter: &dev_events::Reporter,
    project_dir: &Path,
    package: &str,
    features: &[String],
) -> Result<()> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    static CHECKED: Mutex<Option<HashMap<(PathBuf, String), Option<PathBuf>>>> = Mutex::new(None);
    let key = (project_dir.to_path_buf(), format!("{package}|{}", features.join(",")));
    let seen = CHECKED.lock().ok().and_then(|c| c.as_ref().and_then(|c| c.get(&key).cloned()));
    if let Some(cli) = seen {
        set_bindgen_cli(cli);
        return Ok(());
    }
    // This build's own answer until the check below settles it: an early
    // return (a probe that failed) leaves the PATH CLI, never a stale one
    // from another project's build.
    set_bindgen_cli(None);
    let mut tree = Command::new("cargo");
    tree.current_dir(project_dir)
        .args(["tree", "-q", "-p", package, "--target", "wasm32-unknown-unknown"])
        .args(["-e", "normal,build", "-i", "wasm-bindgen", "--depth", "0"]);
    if !features.is_empty() {
        tree.arg("--features").arg(features.join(","));
    }
    let Ok(out) = tree.output() else { return Ok(()) };
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let locked = if out.status.success() {
        match locked_wasm_bindgen(&stdout) {
            Some(v) => Some(v),
            None => return Ok(()),
        }
    } else if stderr.contains("did not match any packages") {
        None // own mode: nothing to check
    } else {
        return Ok(());
    };
    let installed = Command::new("wasm-bindgen")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| installed_wasm_bindgen(&String::from_utf8_lossy(&o.stdout)));
    let cache_root = bindgen_cache_root(locked.as_deref());
    let cli = match bindgen_cli_plan(
        locked.as_deref(),
        installed.as_deref(),
        cache_root.as_deref().is_some_and(|r| bindgen_cache_binary(r).is_file()),
    ) {
        BindgenCliPlan::NotNeeded => None,
        BindgenCliPlan::UsePath => {
            reporter.log(
                "build-web",
                format!("hybrid build: wasm-bindgen {} (PATH CLI matches)", locked.as_deref().unwrap_or_default()),
            );
            None
        }
        BindgenCliPlan::UseCached => {
            let bin = bindgen_cache_binary(cache_root.as_deref().expect("cached implies a root"));
            reporter.log("build-web", format!("hybrid build: wasm-bindgen {} from {}", locked.as_deref().unwrap_or_default(), bin.display()));
            Some(bin)
        }
        BindgenCliPlan::Install => {
            let v = locked.as_deref().unwrap_or_default();
            let root = cache_root.ok_or_else(|| anyhow::anyhow!(bindgen_manual_install_hint(v, installed.as_deref(), "no home directory for the tool cache")))?;
            Some(install_bindgen_cli(reporter, v, installed.as_deref(), &root)?)
        }
    };
    set_bindgen_cli(cli.clone());
    if let Ok(mut c) = CHECKED.lock() {
        c.get_or_insert_with(HashMap::new).insert(key, cli);
    }
    Ok(())
}

/// `wasm-bindgen v0.2.129` (the `cargo tree -i --depth 0` line) → `0.2.129`.
fn locked_wasm_bindgen(tree_out: &str) -> Option<String> {
    let line = tree_out.lines().find(|l| l.trim_start().starts_with("wasm-bindgen v"))?;
    let v = line.trim_start().strip_prefix("wasm-bindgen v")?;
    Some(v.split_whitespace().next()?.to_string())
}

/// `wasm-bindgen 0.2.125` (the CLI's `--version`) → `0.2.125`.
fn installed_wasm_bindgen(version_out: &str) -> Option<String> {
    let v = version_out.trim().strip_prefix("wasm-bindgen ")?;
    Some(v.split_whitespace().next()?.to_string())
}

/// Which wasm-bindgen CLI a build runs.
#[derive(Debug, PartialEq, Eq)]
enum BindgenCliPlan {
    /// An own-mode build: no CLI.
    NotNeeded,
    /// The CLI on PATH is exactly the locked version.
    UsePath,
    /// The per-version cache already holds the locked version.
    UseCached,
    /// Neither matches: install the locked version into the cache.
    Install,
}

/// Decide the CLI for a build whose wasm32 graph locks wasm-bindgen `locked`
/// (`None`: an own-mode build) given the PATH CLI's version `installed` and
/// whether the per-version cache holds `locked`.
///
/// The CLI only accepts a module from exactly its own version, and a
/// machine has ONE `~/.cargo/bin/wasm-bindgen` while every project locks
/// its own version, so "install the matching CLI" on PATH fixes one project
/// by breaking the next. The match is kept per version in
/// [`bindgen_cache_root`] instead.
fn bindgen_cli_plan(locked: Option<&str>, installed: Option<&str>, cached: bool) -> BindgenCliPlan {
    match locked {
        None => BindgenCliPlan::NotNeeded,
        Some(l) if installed == Some(l) => BindgenCliPlan::UsePath,
        Some(_) if cached => BindgenCliPlan::UseCached,
        Some(_) => BindgenCliPlan::Install,
    }
}

/// `~/.idealyst/tools/wasm-bindgen/<version>` — the `cargo install --root`
/// of one wasm-bindgen CLI version. `None` without a version or home dir.
fn bindgen_cache_root(locked: Option<&str>) -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(bindgen_cache_root_in(Path::new(&home), locked?))
}

fn bindgen_cache_root_in(home: &Path, version: &str) -> PathBuf {
    home.join(".idealyst").join("tools").join("wasm-bindgen").join(version)
}

fn bindgen_cache_binary(root: &Path) -> PathBuf {
    root.join("bin").join(if cfg!(windows) { "wasm-bindgen.exe" } else { "wasm-bindgen" })
}

fn bindgen_manual_install_hint(locked: &str, installed: Option<&str>, why: &str) -> String {
    let have = match installed {
        Some(i) => format!("the CLI on PATH is {i}"),
        None => "none is on PATH".to_string(),
    };
    format!(
        "this app links wasm-bindgen {locked} on wasm32 (a hybrid build), which needs the \
         wasm-bindgen CLI at exactly that version ({have}), and installing it into the tool \
         cache failed: {why}. Install it by hand:\n\n    cargo install wasm-bindgen-cli \
         --version {locked} --locked --root <dir>\n\nand put <dir>/bin first on PATH."
    )
}

/// `cargo install wasm-bindgen-cli --version <locked> --locked --root <root>`,
/// once per version per machine; later builds find it in the cache.
fn install_bindgen_cli(
    reporter: &dev_events::Reporter,
    locked: &str,
    installed: Option<&str>,
    root: &Path,
) -> Result<PathBuf> {
    reporter.log(
        "build-web",
        format!(
            "wasm-bindgen CLI {locked} is not installed (PATH has {}); installing it into {} (first use per version, a few minutes)",
            installed.unwrap_or("none"),
            root.display()
        ),
    );
    let status = dev_events::process::run_lines(
        Command::new("cargo")
            .args(["install", "wasm-bindgen-cli", "--version", locked, "--locked", "--root"])
            .arg(root),
        reporter,
        "cargo-install",
    )
    .map_err(|e| anyhow::anyhow!(bindgen_manual_install_hint(locked, installed, &e.to_string())))?;
    let bin = bindgen_cache_binary(root);
    if !status.success() || !bin.is_file() {
        anyhow::bail!(bindgen_manual_install_hint(locked, installed, &format!("cargo install exited with {status}")));
    }
    Ok(bin)
}

/// The CLI the current build's preflight chose (`None`: the one on PATH).
/// Process-wide because the bindgen step has no project in hand; a dev
/// session builds one project, and every build runs the preflight first
/// (it sets this, even when its verdict is cached).
static BINDGEN_CLI: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

fn set_bindgen_cli(cli: Option<PathBuf>) {
    if let Ok(mut g) = BINDGEN_CLI.lock() {
        *g = cli;
    }
}

fn bindgen_program() -> std::ffi::OsString {
    BINDGEN_CLI
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .map_or_else(|| "wasm-bindgen".into(), PathBuf::into_os_string)
}

fn wasm_bindgen_build(
    reporter: &dev_events::Reporter,
    original_wasm: &Path,
    out_dir: &Path,
    lib_name: &str,
    split: bool,
    hot_patch: bool,
) -> Result<()> {
    if out_dir.exists() {
        fs::remove_dir_all(out_dir).with_context(|| format!("clear {}", out_dir.display()))?;
    }
    fs::create_dir_all(out_dir).with_context(|| format!("create {}", out_dir.display()))?;
    let split_flags = wasm_bindgen_flags(split, hot_patch);
    reporter.log(
        "build-web",
        format!("wasm-bindgen --target web {} → {}", split_flags.join(" "), out_dir.display()),
    );
    let status = dev_events::process::run_lines(
        Command::new(bindgen_program())
            .args(["--target", "web"])
            .args(split_flags)
            .args(["--out-name", lib_name])
            .args(["--out-dir"])
            .arg(out_dir)
            .arg(original_wasm),
        reporter,
        "wasm-bindgen",
    )
    .with_context(|| {
            "exec wasm-bindgen — is it on PATH? (cargo install wasm-bindgen-cli --version <matching>)"
        })?;
    if !status.success() {
        anyhow::bail!("wasm-bindgen exited with {status}");
    }
    Ok(())
}

/// Run `wasm-opt -Oz` on every .wasm in `pkg_dir` (the base + each
/// chunk). Runs LAST in the pipeline — after wasm-split — so the
/// optimizer doesn't strip the symbols / reloc info wasm-split
/// needed. Per-chunk optimization keeps chunks lean independently.
fn wasm_opt_pkg(reporter: &dev_events::Reporter, pkg_dir: &Path) -> Result<()> {
    let mut wasms = Vec::new();
    for entry in fs::read_dir(pkg_dir)? {
        let path = entry?.path();
        if path.extension().and_then(|e| e.to_str()) == Some("wasm") {
            wasms.push(path);
        }
    }
    // Every file is independent, so they run side by side, largest first:
    // the main module is the long pole, and a split build has a dozen or
    // more small chunks that finish while it runs. On CrewForge (19
    // files) one after another took ~20 s; together the stage is bound by
    // main's own ~4 s. Each wasm-opt is itself multi-threaded, so the
    // bound is on processes, not cores: memory stays at main's ~0.4 GB
    // plus the small ones.
    in_parallel_largest_first(wasms, WASM_OPT_JOBS, |path| {
        let tmp = path.with_extension("wasm.opt");
        let status = dev_events::process::run_lines(
            Command::new("wasm-opt")
                .arg("-Oz")
                .arg("--strip-debug")
                .arg("--strip-producers")
                .arg("--enable-bulk-memory")
                .arg("--enable-nontrapping-float-to-int")
                .arg("-o")
                .arg(&tmp)
                .arg(&path),
            reporter,
            "wasm-opt",
        )
        .with_context(|| {
                "exec wasm-opt — is binaryen installed? (`brew install binaryen` / apt etc.)"
            })?;
        if !status.success() {
            anyhow::bail!("wasm-opt failed on {}: {status}", path.display());
        }
        fs::rename(&tmp, &path)?;
        reporter.log("build-web", format!("wasm-opt → {}", path.display()));
        Ok(())
    })
}

/// How many quality-11 brotli streams run at once. Each holds ~60 MB of
/// encoder state; 14 at once put a release build's staging at 0.9 GB on
/// CrewForge, and six still finish every other file inside the main
/// module's 12 s.
const BROTLI_JOBS: usize = 6;

/// How many wasm-opt processes run at once. See [`wasm_opt_pkg`].
const WASM_OPT_JOBS: usize = 6;

/// Run `job` on every item, at most `jobs` at a time, starting with the
/// largest file — the one that bounds the stage's wall time. Stops at the
/// first error.
fn in_parallel_largest_first(
    mut items: Vec<PathBuf>,
    jobs: usize,
    job: impl Fn(PathBuf) -> Result<()> + Sync,
) -> Result<()> {
    items.sort_by_key(|p| std::cmp::Reverse(fs::metadata(p).map(|m| m.len()).unwrap_or(0)));
    let queue = std::sync::Mutex::new(items.into_iter());
    let jobs = jobs.clamp(1, std::thread::available_parallelism().map_or(1, |n| n.get()));
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..jobs)
            .map(|_| {
                scope.spawn(|| -> Result<()> {
                    loop {
                        let next = queue.lock().expect("job queue").next();
                        let Some(item) = next else { return Ok(()) };
                        job(item)?;
                    }
                })
            })
            .collect();
        workers.into_iter().try_for_each(|w| w.join().expect("job thread panicked"))
    })
}

/// Every `./__wasm_split.js` import the bindgened module declares.
///
/// The `#[wasm_split]` macro emits exactly two imports per split point:
///
/// * `__wasm_split_load_<module>_<hash>_<name>(callback, data)` — the
///   loader the Rust future awaits, and
/// * `__wasm_split_00___<module>___00_import_<hash>_<name>` — the body
///   itself, which the splitter would have moved into a chunk.
///
/// Both must be satisfied by whatever `__wasm_split.js` the build
/// writes, so `--no-split` needs their exact names. Scans the import
/// section only — `walrus`-parsing a multi-hundred-MB debug module is
/// most of the cost `--no-split` exists to avoid.
fn wasm_split_imports(wasm: &[u8]) -> Result<Vec<String>> {
    use wasmparser::{Parser, Payload};

    let mut names = Vec::new();
    for payload in Parser::new(0).parse_all(wasm) {
        if let Payload::ImportSection(reader) = payload.context("wasm: parse sections")? {
            for import in reader {
                let import = import.context("wasm: parse import")?;
                if import.module == WASM_SPLIT_LOADER {
                    names.push(import.name.to_string());
                }
            }
        }
    }
    Ok(names)
}

/// Write the `__wasm_split.js` a NON-split build needs.
///
/// Nothing was extracted, so every `#[wasm_split]` body is still in the
/// main module — under its `…_export_…` name, which the macro emits as a
/// `#[no_mangle]` export next to the `…_import_…` declaration. This
/// loader is what makes "don't split" mean "bundle it anyway" instead of
/// "ship a module with unresolved imports":
///
/// * each `__wasm_split_load_*` resolves immediately — there is nothing
///   to fetch — by waking the Rust future through the main module's
///   function table, exactly as [`wasm_carve::MAKE_LOAD_JS`] does;
/// * each `…_import_…` forwards straight to its `…_export_…` twin.
///
/// The lazy boundary therefore still *works* — `loading` shows for one
/// microtask instead of one network round trip — while the body ships in
/// the main bundle.
///
/// Reaching the table requires the wasm to export it, which is why the
/// no-split cargo invocation adds `--export-table` (see
/// [`cargo_build_wasm`]); the splitter adds that export itself on the
/// split path, which is why the flag is not set unconditionally.
fn write_inline_split_loader(pkg_dir: &Path, lib_name: &str, imports: &[String]) -> Result<usize> {
    use std::fmt::Write as _;

    let mut js = format!(
        "// Generated by `idealyst build --web --no-split`.\n\
         //\n\
         // Nothing was split out, so every `#[wasm_split]` body is still in\n\
         // {lib_name}_bg.wasm. These exports satisfy the imports the macro\n\
         // emitted: the loaders resolve immediately, and each `_import_`\n\
         // forwards to the `_export_` twin already present in the main module.\n\
         import {{ initSync }} from \"./{lib_name}.js\";\n\
         \n\
         let mainExports;\n\
         function main() {{\n\
         \x20 return (mainExports ??= initSync(undefined, undefined));\n\
         }}\n\
         \n\
         // Mirrors the real loader's signalling path: the callback arrives as\n\
         // an index into the main module's function table. Deferred to a\n\
         // microtask so it never fires inside `SplitLoaderFuture::poll`, which\n\
         // is still mid-way through setting its waker when it calls us.\n\
         function loadedAlready(callbackIndex, callbackData) {{\n\
         \x20 queueMicrotask(() => {{\n\
         \x20   if (callbackIndex === undefined) return;\n\
         \x20   main().__indirect_function_table.get(callbackIndex)(callbackData, true);\n\
         \x20 }});\n\
         }}\n\
         \n",
    );

    let mut loaders = 0usize;
    for name in imports {
        if name.starts_with("__wasm_split_load_") {
            writeln!(js, "export const {name} = loadedAlready;")?;
            loaders += 1;
        } else {
            // `…___00_import_…` ⇄ `…___00_export_…`: the macro derives both
            // from one hash, so the twin's name is this one with the single
            // `_import_` segment swapped. Replacing only that segment (not
            // every occurrence) keeps a user function literally named
            // `_import_something` from being mangled.
            let export = name.replacen("___00_import_", "___00_export_", 1);
            writeln!(
                js,
                "export function {name}(...args) {{ return main()[\"{export}\"](...args); }}",
            )?;
        }
    }

    let path = pkg_dir.join("__wasm_split.js");
    fs::write(&path, js).with_context(|| format!("write {}", path.display()))?;
    Ok(loaders)
}

/// Remove the loader + chunk wasms a PREVIOUS split build left in
/// `pkg_dir`.
///
/// pkg/ is incremental — wasm-bindgen overwrites its own outputs and
/// leaves everything else alone. Without this, turning splitting off
/// (or removing the app's last lazy component) would leave orphaned
/// `chunk_*.wasm` / `module_*.wasm` files that `fingerprint_pkg`
/// digests and `stage_bundle` ships.
fn clear_wasm_split_artifacts(pkg_dir: &Path) -> Result<()> {
    let loader = pkg_dir.join("__wasm_split.js");
    if loader.is_file() {
        fs::remove_file(&loader).with_context(|| format!("remove {}", loader.display()))?;
    }
    for entry in fs::read_dir(pkg_dir).with_context(|| format!("read {}", pkg_dir.display()))? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if (name.starts_with("chunk_") || name.starts_with("module_")) && name.ends_with(".wasm") {
            fs::remove_file(&path).with_context(|| format!("remove {}", path.display()))?;
        }
    }
    Ok(())
}

/// Strip wasm-bindgen 0.2.122's `*.command_export` wrappers from the
/// bindgened wasm in place — without this, every JS↔wasm round trip
/// (string marshal, closure invoke) re-runs `__wasm_call_ctors`, which
/// re-executes every `inventory::submit!`, double-submitting items into
/// `inventory`'s global linked list and eventually trapping with
/// `RuntimeError: memory access out of bounds` somewhere in the next
/// list traversal. See [`wasm_carve::neutralize::neutralize_command_export_wrappers`]
/// for the underlying patch (and regression tests). Runs between
/// `wasm-bindgen` and the splitter, whose reachability walk drops the
/// now-orphaned wrapper functions for free. wasm-bindgen 0.2.128 emits no
/// such wrappers; the pass then leaves the file untouched.
fn neutralize_command_export_wrappers(
    reporter: &dev_events::Reporter,
    pkg_dir: &Path,
    lib_name: &str,
) -> Result<()> {
    let bindgened_path = pkg_dir.join(format!("{lib_name}_bg.wasm"));
    let bindgened = fs::read(&bindgened_path)
        .with_context(|| format!("read {}", bindgened_path.display()))?;
    let before_len = bindgened.len();
    let patched = match wasm_carve::neutralize::neutralize_command_export_wrappers(&bindgened)
        .with_context(|| "rewrite *.command_export exports → bare helpers")?
    {
        std::borrow::Cow::Borrowed(_) => return Ok(()),
        std::borrow::Cow::Owned(bytes) => bytes,
    };
    fs::write(&bindgened_path, &patched)
        .with_context(|| format!("write {}", bindgened_path.display()))?;
    reporter.log(
        "build-web",
        format!(
            "command_export neutralized ({} → {} bytes) in {}",
            before_len,
            patched.len(),
            bindgened_path.display(),
        ),
    );
    Ok(())
}

/// Run the splitter (`wasm-carve`) against the packaged module to extract
/// `#[wasm_split]`-annotated functions into separate chunk wasms.
///
/// Inputs:
/// - `original_wasm`: cargo's linked wasm
///   (`<target dir>/wasm32-unknown-unknown/<profile>/<bin>.wasm`). Carries
///   the `linking` / `reloc.*` sections the splitter needs.
/// - `pkg_dir`: the packaged `pkg/`. Contains `<lib>_bg.wasm` and
///   `<lib>.js` (the JS shim). After this fn returns, `<lib>_bg.wasm` is
///   REPLACED by the split main module, and the chunk wasms plus a
///   `__wasm_split.js` loader are written alongside.
///
/// The loader references chunks by `./`-relative URLs and imports
/// `initSync` from `./<lib>.js`, so it resolves against wherever the
/// bundle is served. A module with no `#[wasm_split]` annotations yields
/// no chunks and a loader with no exports.
fn run_wasm_split(
    reporter: &dev_events::Reporter,
    original_wasm: &Path,
    pkg_dir: &Path,
    lib_name: &str,
    prune_dead_data_min: Option<usize>,
) -> Result<()> {
    let bindgened_wasm = pkg_dir.join(format!("{lib_name}_bg.wasm"));
    if !bindgened_wasm.is_file() {
        anyhow::bail!(
            "wasm-split: wasm-bindgen output not found at {}",
            bindgened_wasm.display(),
        );
    }
    if !original_wasm.is_file() {
        anyhow::bail!(
            "wasm-split: rustc-emitted wasm not found at {} \
             (--emit-relocs may not have been applied — RUSTFLAGS issue?)",
            original_wasm.display(),
        );
    }

    let original =
        fs::read(original_wasm).with_context(|| format!("read {}", original_wasm.display()))?;
    let bindgened =
        fs::read(&bindgened_wasm).with_context(|| format!("read {}", bindgened_wasm.display()))?;

    let output = wasm_carve::split(
        &original,
        &bindgened,
        &wasm_carve::SplitOptions { prune_dead_data_min },
    )
    .context("wasm-split")?;

    // Replace the bindgened wasm with the split-extracted main.
    fs::write(&bindgened_wasm, &output.main.bytes)
        .with_context(|| format!("write split main to {}", bindgened_wasm.display()))?;

    // Drop each chunk + module wasm into pkg_dir alongside the main.
    // The names must match the loader URLs written below.
    let mut chunk_count = 0;
    for (idx, chunk) in output.chunks.iter().enumerate() {
        let name = format!("chunk_{idx}_{}.wasm", chunk.module_name);
        fs::write(pkg_dir.join(&name), &chunk.bytes)
            .with_context(|| format!("write chunk {name}"))?;
        chunk_count += 1;
    }
    for (idx, module) in output.modules.iter().enumerate() {
        let cname = module
            .component_name
            .as_deref()
            .unwrap_or(module.module_name.as_str());
        let name = format!("module_{idx}_{cname}.wasm");
        fs::write(pkg_dir.join(&name), &module.bytes)
            .with_context(|| format!("write module {name}"))?;
        chunk_count += 1;
    }

    // JS loader shim: wasm-carve's `makeLoad` factory, then one
    // `export const __wasm_split_load_…` per chunk and per split module.
    use std::fmt::Write as _;
    let mut shim = format!(
        "import {{ initSync }} from \"./{lib_name}.js\";\n{}",
        wasm_carve::MAKE_LOAD_JS,
    );
    for (idx, chunk) in output.chunks.iter().enumerate() {
        writeln!(
            shim,
            "export const __wasm_split_load_chunk_{idx} = \
             makeLoad(\"./chunk_{idx}_{name}.wasm\", [], fusedImports, initSync);",
            name = chunk.module_name,
        )?;
    }
    for (idx, module) in output.modules.iter().enumerate() {
        let cname = module
            .component_name
            .as_deref()
            .unwrap_or(module.module_name.as_str());
        let hash_id = module.hash_id.as_deref().unwrap_or("");
        let deps = module
            .relies_on_chunks
            .iter()
            .map(|i| format!("__wasm_split_load_chunk_{i}"))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            shim,
            "export const __wasm_split_load_{mname}_{hash_id}_{cname} = \
             makeLoad(\"./module_{idx}_{cname}.wasm\", [{deps}], fusedImports, initSync);",
            mname = module.module_name,
        )?;
    }
    // Wrap `fetch(url)` to resolve module-relative — without this
    // the `./` chunk URLs resolve against the page
    // URL, not against __wasm_split.js's own location.
    let shim = shim.replace(
        "const response = await fetch(url);",
        "const response = await fetch(new URL(url, import.meta.url));",
    );
    fs::write(pkg_dir.join("__wasm_split.js"), shim)?;

    reporter.log(
        "build-web",
        format!("wasm-split: {chunk_count} chunk wasm(s) emitted alongside {lib_name}_bg.wasm"),
    );
    Ok(())
}


/// The build dir's record of the last staging of its `pkg/`
/// ([`StagedPkg`]).
const STAGED_PKG_STAMP: &str = ".staged-pkg";

/// One file's identity in a listing: its path under the listed dir, its
/// length and its modification time.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    path: String,
    len: u64,
    mtime_nanos: u128,
}

/// Every file under `dir`, path-sorted. `None` when `dir` cannot be read.
fn list_files(dir: &Path) -> Option<Vec<FileStamp>> {
    fn walk(dir: &Path, root: &Path, out: &mut Vec<FileStamp>) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let md = entry.metadata()?;
            if md.is_dir() {
                walk(&path, root, out)?;
            } else {
                let mtime = md.modified()?.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
                out.push(FileStamp {
                    path: path.strip_prefix(root).unwrap_or(&path).to_string_lossy().replace('\\', "/"),
                    len: md.len(),
                    mtime_nanos: mtime.as_nanos(),
                });
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out).ok()?;
    out.sort_by(|a, b| a.path.cmp(&b.path));
    Some(out)
}

/// What the last staging of a build's `pkg/` produced: the bundle it went
/// to, the build `pkg/` it was staged from and the staged `pkg/` it left,
/// each as a [`list_files`] listing, and the fingerprint it computed.
///
/// Staging copies the build's `pkg/` and reads every byte back to
/// fingerprint it. On a 527 MB debug module in a devcontainer's bind
/// mount that is 12.7 s of a 14.3 s rebuild in which cargo found nothing
/// to do and the post-cargo passes were skipped: the staged result is the
/// one already there. A build whose `pkg/` still matches its listing here
/// (a skipped pass leaves every file untouched) and whose staged `pkg/`
/// matches its own keeps it instead ([`KeptPkg`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct StagedPkg {
    out_dir: String,
    source: Vec<FileStamp>,
    staged: Vec<FileStamp>,
    hash: String,
    entry_js: String,
    premint_css: Option<String>,
    renamed: usize,
}

impl StagedPkg {
    /// Pinned like [`WasmStamp`]: another tooling version may stage differently.
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    fn encode(&self) -> String {
        let mut s = format!(
            "{}\n{}\n{}\t{}\t{}\t{}\n",
            Self::VERSION,
            self.out_dir,
            self.hash,
            self.entry_js,
            self.premint_css.as_deref().unwrap_or("-"),
            self.renamed,
        );
        for (section, files) in [("source", &self.source), ("staged", &self.staged)] {
            s.push_str(&format!("{section} {}\n", files.len()));
            for f in files {
                s.push_str(&format!("{}\t{}\t{}\n", f.len, f.mtime_nanos, f.path));
            }
        }
        s
    }

    /// `None` for anything but a record this exact tooling version wrote.
    fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != Self::VERSION {
            return None;
        }
        let out_dir = lines.next()?.to_string();
        let mut head = lines.next()?.split('\t');
        let (hash, entry_js, premint) = (head.next()?.to_string(), head.next()?.to_string(), head.next()?);
        let renamed = head.next()?.parse().ok()?;
        let mut section = |name: &str| -> Option<Vec<FileStamp>> {
            let n: usize = lines.next()?.strip_prefix(name)?.trim().parse().ok()?;
            (0..n)
                .map(|_| {
                    let mut f = lines.next()?.splitn(3, '\t');
                    Some(FileStamp {
                        len: f.next()?.parse().ok()?,
                        mtime_nanos: f.next()?.parse().ok()?,
                        path: f.next()?.to_string(),
                    })
                })
                .collect()
        };
        let source = section("source")?;
        let staged = section("staged")?;
        Some(Self {
            out_dir,
            source,
            staged,
            hash,
            entry_js,
            premint_css: (premint != "-").then(|| premint.to_string()),
            renamed,
        })
    }

    /// Record a staging just finished. Best effort: a record that fails to
    /// write costs one full staging next time, which is what every build
    /// did before.
    fn record(
        stamp: &Path,
        out_dir: &Path,
        source_pkg: &Path,
        staged_pkg: &Path,
        fp: &PkgFingerprint,
        reporter: &dev_events::Reporter,
    ) {
        let (Some(source), Some(staged)) = (list_files(source_pkg), list_files(staged_pkg)) else {
            let _ = fs::remove_file(stamp);
            return;
        };
        let record = Self {
            out_dir: out_dir.display().to_string(),
            source,
            staged,
            hash: fp.hash.clone(),
            entry_js: fp.entry_js.clone(),
            premint_css: fp.premint_css.clone(),
            renamed: fp.renamed,
        };
        if let Err(e) = fs::write(stamp, record.encode()) {
            reporter.warn("build-web", format!("could not record the staged pkg at {}: {e}", stamp.display()));
        }
    }

    fn fingerprint(&self) -> PkgFingerprint {
        PkgFingerprint {
            hash: self.hash.clone(),
            entry_js: self.entry_js.clone(),
            premint_css: self.premint_css.clone(),
            renamed: self.renamed,
        }
    }
}

/// A staged `pkg/` kept across a restage: [`stage_bundle`] clears the
/// bundle dir, so the `pkg/` is moved beside it first ([`set_aside`]) and
/// moved back after ([`restore`]). A rename within one directory, so
/// nothing is copied; dropped without being restored, it is deleted.
///
/// Only an uncompressed bundle's: `gzip_bundle` rewrites the staged files
/// in place, so a kept gzipped `pkg/` would be gzipped twice.
///
/// [`set_aside`]: KeptPkg::set_aside
/// [`restore`]: KeptPkg::restore
struct KeptPkg {
    aside: PathBuf,
    fingerprint: PkgFingerprint,
}

impl KeptPkg {
    /// The bundle at `out_dir`'s `pkg/`, set aside, when the record at
    /// `stamp` says it is the staging of `source_pkg` as it is now and the
    /// staged files are as that staging left them. `None` — stage afresh —
    /// on any doubt.
    fn set_aside(stamp: &Path, out_dir: &Path, source_pkg: &Path) -> Option<Self> {
        let name = out_dir.file_name()?.to_string_lossy().into_owned();
        let aside = out_dir.with_file_name(format!(".{name}.pkg-kept"));
        // One a failed build left behind.
        let _ = fs::remove_dir_all(&aside);
        let record = StagedPkg::decode(&fs::read_to_string(stamp).ok()?)?;
        let staged_pkg = out_dir.join("pkg");
        let unchanged = record.out_dir == out_dir.display().to_string()
            && list_files(source_pkg)? == record.source
            && list_files(&staged_pkg)? == record.staged;
        if !unchanged {
            return None;
        }
        fs::rename(&staged_pkg, &aside).ok()?;
        Some(Self { aside, fingerprint: record.fingerprint() })
    }

    /// Put the kept `pkg/` back at `staged_pkg`. `None` when something
    /// already staged one there (an `assets` allowlist that names
    /// `pkg`), in which case the caller stages as usual.
    fn restore(self, staged_pkg: &Path) -> Option<PkgFingerprint> {
        if staged_pkg.exists() {
            return None;
        }
        fs::rename(&self.aside, staged_pkg).ok()?;
        Some(self.fingerprint.clone())
    }
}

impl Drop for KeptPkg {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.aside);
    }
}

/// Mirror the build's `pkg/` (`wrapper_pkg`) → `project_pkg/`. We don't
/// trust an OS-level symlink for this — the dev server's static-file logic uses
/// `is_file` checks that would follow the link but cache filenames,
/// and on Windows symlinks need admin. Plain copy is robust and
/// `pkg/` is small (a few hundred KB).
fn sync_pkg_dir(src: &Path, dst: &Path) -> Result<()> {
    if !src.is_dir() {
        anyhow::bail!(
            "wasm-pack reported success but {} doesn't exist",
            src.display()
        );
    }
    // Clean slate — an earlier build can leave stale files behind
    // (e.g. renaming the lib renames the .js but leaves the old one).
    if dst.exists() {
        fs::remove_dir_all(dst).with_context(|| format!("remove stale {}", dst.display()))?;
    }
    fs::create_dir_all(dst).with_context(|| format!("create {}", dst.display()))?;
    // Recurse so subdirs (notably `snippets/<crate>-<hash>/`
    // for `#[wasm_bindgen(inline_js = ...)]` blocks) come along.
    // Missing snippets/ shows up at runtime as a 404 for
    // `pkg/snippets/.../inline*.js` which the main shim's `import`
    // tries to resolve. `pkg/` is small (a few hundred KB) so
    // straight copy stays cheap.
    copy_dir(src, dst)?;
    Ok(())
}

#[cfg(test)]
mod regression_tests {
    //! Regression coverage for the build's pure decisions — the shape of
    //! the cargo invocation (features, profile, config key), the
    //! pass-skip stamp, target-dir retirement, the entry-point check, and
    //! bundle staging.

    use super::*;
    use std::io::Read;


    #[test]
    fn passes_skip_only_when_cargo_left_the_module_and_the_passes_finished() {
        let a = WasmStamp { len: 10, mtime_secs: 1, mtime_nanos: 2, passes: 7 };
        let b = WasmStamp { len: 10, mtime_secs: 1, mtime_nanos: 3, passes: 7 };
        // The one shape that skips.
        assert!(passes_skippable(Some(&a), Some(&a), Some(&a), true));
        // cargo rewrote the module (mtime moved).
        assert!(!passes_skippable(Some(&a), Some(&b), Some(&a), true));
        // Module unchanged but the last passes never finished over it.
        assert!(!passes_skippable(Some(&a), Some(&a), Some(&b), true));
        assert!(!passes_skippable(Some(&a), Some(&a), None, true));
        // Outputs gone (someone cleaned pkg/).
        assert!(!passes_skippable(Some(&a), Some(&a), Some(&a), false));
        // First build: nothing to compare against.
        assert!(!passes_skippable(None, Some(&a), None, true));
        assert!(!passes_skippable(None, None, None, true));
    }

    /// Regression: toggling `--no-data-prune` (or `--no-split`) between two
    /// builds of an unchanged module skipped the passes and restaged the
    /// PREVIOUS bundle — the flag silently did nothing. Found while
    /// comparing pruned and unpruned website builds: the "pruned" one was
    /// the unpruned bundle. The stamp now carries the pass options, and a
    /// stamp recorded under other options does not allow a skip.
    #[test]
    fn regression_changing_a_pass_option_reruns_the_passes() {
        let base = BuildOptions { release: true, wasm_split: true, ..key_opts() };
        let pruned = BuildOptions { prune_dead_data_min: Some(24), ..base.clone() };
        let unsplit = BuildOptions { wasm_split: false, ..base.clone() };
        assert_ne!(passes_key(&base), passes_key(&pruned));
        assert_ne!(passes_key(&base), passes_key(&unsplit));
        assert_eq!(passes_key(&base), passes_key(&base.clone()), "stable for the same options");
        let recorded = WasmStamp { len: 10, mtime_secs: 1, mtime_nanos: 2, passes: passes_key(&base) };
        let now = WasmStamp { passes: passes_key(&pruned), ..recorded };
        assert!(!passes_skippable(Some(&now), Some(&now), Some(&recorded), true));
        assert!(passes_skippable(Some(&recorded), Some(&recorded), Some(&recorded), true));
    }

    #[test]
    fn wasm_stamp_round_trips_and_refuses_another_tooling_version() {
        let s = WasmStamp { len: 217_610_466, mtime_secs: 1_788_970_000, mtime_nanos: 123, passes: 0xfeed };
        assert_eq!(WasmStamp::decode(&s.encode()), Some(s));
        let foreign = s.encode().replacen(WasmStamp::VERSION, "0.0.0-other", 1);
        assert_eq!(WasmStamp::decode(&foreign), None);
        assert_eq!(WasmStamp::decode(""), None);
        assert_eq!(WasmStamp::decode("garbage\n\n"), None);
    }
    /// Framework features resolve against the facade; the app's own
    /// features pass through untouched. Getting this backwards fails at
    /// cargo time with a message that names neither the app nor the
    /// framework.
    #[test]
    fn framework_features_are_namespaced_app_features_are_not() {
        assert_eq!(feature_spec("robot"), "idealyst/robot");
        assert_eq!(feature_spec("runtime-server"), "idealyst/runtime-server");
        assert_eq!(feature_spec("hydrate"), "idealyst/hydrate");
        // The hot-patch tier is a FRAMEWORK feature. Spelled as the app
        // crate's own it is "the package does not contain this feature"
        // and the whole dev session fails to start, which is how it
        // failed the first time.
        assert_eq!(feature_spec("hot-reload"), "idealyst/hot-reload");
        assert_eq!(feature_spec("my-feature"), "my-feature");
        assert_eq!(feature_spec("dev-hot-reload"), "dev-hot-reload");
        // An already-qualified spec is left alone.
        assert_eq!(feature_spec("idealyst/dev"), "idealyst/dev");
        // `dev` alone is the app's own feature, not the facade's.
        assert_eq!(feature_spec("dev"), "dev");
    }

    /// `aas` is the deprecated alias and must normalize. `idealyst/aas`
    /// would fail resolution; leaving it bare would build a bundle that
    /// mounts locally instead of connecting to the dev host, and saves
    /// would visibly do nothing.
    #[test]
    fn aas_alias_normalizes_to_runtime_server() {
        assert_eq!(feature_spec("aas"), "idealyst/runtime-server");
    }

    /// wasm-split needs `lto = "off"` (fat LTO inlines `#[wasm_split]`
    /// bodies back into their callers, leaving stub chunks) plus the
    /// symbol names `strip = "none"` keeps for call-graph matching. They
    /// are injected per-invocation rather than written into a manifest the
    /// framework doesn't own.
    #[test]
    fn release_profile_config_preserves_what_wasm_split_needs() {
        let args = profile_config_args(true, DebugInfo::default(), DevOpt::default());
        let joined = args.join(" ");
        assert!(joined.contains("profile.release.lto=\"off\""), "{joined}");
        assert!(joined.contains("profile.release.strip=\"none\""), "{joined}");
        assert!(joined.contains("profile.release.debug=0"), "{joined}");
        assert!(joined.contains("profile.release.codegen-units=1"), "{joined}");
        assert_eq!(
            args.iter().filter(|a| *a == "--config").count(),
            args.len() / 2,
            "each setting needs its own --config flag: {args:?}",
        );
    }

    /// Build a `BuildOptions` whose every graph-invalidating field is at
    /// its default, for the `config_key` tests to perturb one at a time.
    fn key_opts() -> BuildOptions {
        BuildOptions {
            release: false,
            source: FrameworkSource::Workspace {
                root: PathBuf::from("/ws"),
            },
            premint: false,
            premint_only: false,
            premint_report: false,
            primitives: None,
            hydrate: false,
            strip_panics: false,
            gzip: false,
            brotli: false,
            wasm_split: true,
            hot_patch: false,
            debuginfo: DebugInfo::default(),
            dev_opt: DevOpt::default(),
            user_features: Vec::new(),
            // Not graph-invalidating: it rewrites the staged
            // `index.html`, never the cargo build.
            robot_relay_url: None,
            head_script: None,
            runtime_server_url: None,
            bundle_out_dir: None,
            prune_dead_data_min: None,
            reporter: dev_events::Reporter::new(),
        }
    }

    /// Regression: `stage+fingerprint` was recorded with a finish and no
    /// start, so the CLI's per-stage memory tracking never saw it open —
    /// and it is where brotli q11 runs. `begin` + `record` must report
    /// both ends, like `time` does.
    #[test]
    fn regression_a_phase_timed_by_hand_reports_its_start() {
        struct Collect(std::sync::Mutex<Vec<String>>);
        impl dev_events::Sink for Collect {
            fn emit(&self, envelope: &dev_events::Envelope) {
                let line = match &envelope.event {
                    dev_events::DevEvent::StageStarted { stage, .. } => format!("start {stage}"),
                    dev_events::DevEvent::StageFinished { stage, .. } => format!("finish {stage}"),
                    _ => return,
                };
                self.0.lock().unwrap().push(line);
            }
        }
        let sink = std::sync::Arc::new(Collect(std::sync::Mutex::new(Vec::new())));
        let reporter = dev_events::Reporter::new();
        reporter.add_sink(sink.clone());
        let mut timings = BuildTimings::new(&reporter);
        let start = timings.begin("stage+fingerprint");
        timings.record("stage+fingerprint", start.elapsed());
        assert_eq!(
            *sink.0.lock().unwrap(),
            vec!["start stage+fingerprint".to_string(), "finish stage+fingerprint".to_string()],
        );
    }

    /// Regression guard for the thrash that made a dev rebuild look like
    /// a cold build: `idealyst dev --web` builds with `idealyst/hydrate`
    /// ON and `idealyst build --web` builds it OFF, and both used one
    /// `target/idealyst-web`. Different feature unification, same
    /// directory — so alternating the two commands recompiled the entire
    /// framework each way, and you could find both fingerprints sitting
    /// in the dir as two `libidea_ui-*.rlib`s.
    ///
    /// Keying the target dir by config is what turns that into a
    /// directory switch instead of a rebuild.
    #[test]
    fn regression_hydrate_toggle_does_not_share_a_target_dir() {
        let mut dev = key_opts();
        dev.hydrate = true;
        let build = key_opts();
        assert_ne!(
            config_key(&dev, Path::new("/project")),
            config_key(&build, Path::new("/project")),
            "dev (hydrate on) and build (hydrate off) must not evict each other",
        );
    }

    /// Every flag that reaches cargo through `CARGO_ENCODED_RUSTFLAGS`,
    /// the feature list, or the profile invalidates the WHOLE graph, so
    /// each must key a distinct target dir. Missing one silently
    /// reintroduces the full-rebuild-on-toggle behavior.
    #[test]
    fn config_key_separates_every_graph_invalidating_flag() {
        let base = config_key(&key_opts(), Path::new("/project"));
        let mut seen = vec![base.clone()];
        let mutate: Vec<(&str, fn(&mut BuildOptions))> = vec![
            ("release", |o| o.release = true),
            ("premint", |o| o.premint = true),
            ("premint_only", |o| o.premint_only = true),
            ("premint_report", |o| o.premint_report = true),
            ("wasm_split", |o| o.wasm_split = false),
            ("strip_panics", |o| o.strip_panics = true),
            ("hydrate", |o| o.hydrate = true),
            ("debuginfo", |o| o.debuginfo = DebugInfo::Full),
            ("dev_opt", |o| o.dev_opt = DevOpt::Fast),
            ("user_features", |o| o.user_features = vec!["vello".into()]),
        ];
        for (name, f) in mutate {
            let mut o = key_opts();
            f(&mut o);
            let k = config_key(&o, Path::new("/project"));
            assert_ne!(k, base, "{name} must change the target dir key");
            assert!(!seen.contains(&k), "{name} collided with an earlier key");
            seen.push(k);
        }
    }

    /// An app with `plugin_components` links through the shim, and cargo
    /// fingerprints the linker in every unit, so it gets a target dir of its
    /// own: measured, a listed and an unlisted app sharing one rebuilt all
    /// 66 dependencies on every switch. An app without the list keeps the
    /// key it had.
    #[test]
    fn regression_an_app_linking_through_the_shim_gets_its_own_target_dir() {
        let dir = tempfile::tempdir().unwrap();
        let manifest = |extra: &str| {
            format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                 [package.metadata.idealyst.app]\nname = \"App\"\n{extra}"
            )
        };
        fs::write(dir.path().join("Cargo.toml"), manifest("")).unwrap();
        let plain = config_key(&key_opts(), dir.path());
        assert_eq!(plain, config_key(&key_opts(), Path::new("/project")), "no list: the key every app had");
        fs::write(
            dir.path().join("Cargo.toml"),
            manifest("\n[package.metadata.idealyst.app.web]\nplugin_components = [\"idea_ui\"]\n"),
        )
        .unwrap();
        assert_ne!(config_key(&key_opts(), dir.path()), plain);
    }

    /// Regression: with the hot-patch tier armed, two apps must never
    /// share a web target dir. The replay reads rlibs outside cargo's
    /// lock, and a sibling app's build rewrites the unsuffixed
    /// `libbackend_web.rlib` in place — CrewForge's first patch of every
    /// session failed with "can't find crate" while the user's lab session
    /// built in the same directory.
    #[test]
    fn regression_hot_patch_builds_of_two_apps_never_share_a_target_dir() {
        let mut o = key_opts();
        o.hot_patch = true;
        assert_ne!(
            config_key(&o, Path::new("/apps/lab")),
            config_key(&o, Path::new("/apps/crewforge")),
        );
        // Same app, same key: a session's rebuilds reuse its own cache.
        assert_eq!(
            config_key(&o, Path::new("/apps/lab")),
            config_key(&o, Path::new("/apps/lab")),
        );
    }

    /// #3381: switching an app between its lean test build and
    /// `--optimized` retired the optimized dir (one dev slot per app), and
    /// the trim to two dirs per root could take it too, so every optimized
    /// run after a lean one compiled from scratch. The optimized build is
    /// a slot of its own and the trim spares it.
    #[test]
    fn an_optimized_build_survives_lean_builds_of_the_same_app() {
        let mut lean = key_opts();
        lean.dev_opt = DevOpt::Optimized;
        let mut opt = key_opts();
        opt.dev_opt = DevOpt::App(1);
        assert_eq!(web_key_slot("app", &lean), "app.dev");
        assert_eq!(web_key_slot("app", &opt), "app.dev.optimized");
        opt.release = true;
        assert_eq!(web_key_slot("app", &opt), "app.release", "release ignores the dev posture");

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let make = |key: &str, age| {
            let dir = root.join(format!("idealyst-web-{key}"));
            fs::create_dir_all(dir.join("debug/deps")).unwrap();
            fs::File::create(dir.join(".idealyst-last-use")).unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(age)).unwrap();
            dir
        };
        let optimized = make("0000000a", 1);
        assert_eq!(record_web_key(root, "app.dev.optimized", "0000000a"), None);
        let dev = make("0000000b", 2);
        let lean_dir = make("0000000c", 3);
        assert_eq!(record_web_key(root, "app.dev", "0000000b"), None);
        assert_eq!(record_web_key(root, "app.dev", "0000000c"), Some(dev.clone()), "the lean slot moves on");
        let other = make("0000000d", 4);
        trim_web_builds(root, &lean_dir);
        assert!(optimized.exists(), "the optimized build is kept");
        assert!(lean_dir.exists() && other.exists());
    }

    #[test]
    fn web_cache_does_not_grow_with_the_number_of_apps() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let make = |key: &str, age| {
            let dir = root.join(format!("idealyst-web-{key}"));
            fs::create_dir_all(dir.join("debug/deps")).unwrap();
            fs::File::create(dir.join(".idealyst-last-use")).unwrap()
                .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(age)).unwrap();
            dir
        };
        let current = make("aaaaaaaa", 1);
        let old = make("bbbbbbbb", 2);
        record_web_key(root, "app.dev", "bbbbbbbb");
        let newest = make("cccccccc", 9);
        let busy = make("dddddddd", 3);
        let lease = build_ios::retention::exclusive(&busy).unwrap();
        let malformed = make("bad", 2);
        trim_web_builds(root, &current);
        assert!(!old.exists());
        assert!(busy.exists() && current.exists() && newest.exists() && malformed.exists());
        lease.unlock().unwrap();
        trim_web_builds(root, &current);
        assert!(!busy.exists());
    }

    /// Regression: a config change started a new `idealyst-web-<key>` dir
    /// and the old one stayed forever (CrewForge: 2.6 GB, three weeks
    /// stale). A slot moving to a new key retires the dir it used before.
    #[test]
    fn regression_superseded_web_dirs_never_retired() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let old = root.join("idealyst-web-b59982c6");
        std::fs::create_dir_all(old.join("wasm32-unknown-unknown/debug/incremental")).unwrap();
        assert_eq!(record_web_key(root, "app-checkin.dev.hotpatch", "b59982c6"), None);
        let new = root.join("idealyst-web-d9cd1286");
        std::fs::create_dir_all(&new).unwrap();
        assert_eq!(
            record_web_key(root, "app-checkin.dev.hotpatch", "d9cd1286"),
            Some(old.clone()),
        );
        assert!(!old.exists(), "the superseded dir is removed");
        assert!(new.is_dir(), "the current dir is untouched");
        // Rebuilding with the same key retires nothing.
        assert_eq!(record_web_key(root, "app-checkin.dev.hotpatch", "d9cd1286"), None);
        assert!(new.is_dir());
    }

    /// A dir another slot still records is shared, not superseded — and a
    /// release build never retires the dev dir (separate slots).
    #[test]
    fn a_web_dir_another_slot_still_uses_is_kept() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let shared = root.join("idealyst-web-d42137e0");
        std::fs::create_dir_all(&shared).unwrap();
        record_web_key(root, "lab.dev", "d42137e0");
        record_web_key(root, "fiddle.dev", "d42137e0");
        assert_eq!(record_web_key(root, "lab.dev", "0badcafe"), None);
        assert!(shared.is_dir(), "fiddle.dev still builds there");
        record_web_key(root, "fiddle.release", "11111111");
        assert!(shared.is_dir());
        assert_eq!(referenced_web_keys(root).len(), 3);
    }

    /// An app whose config moved off a dir another app still builds in
    /// stops keeping its units there: its record in that dir is dropped,
    /// so the other app's next prune removes them (instead of the record
    /// pinning them until it expired). The other app's record stays.
    #[test]
    fn an_app_leaving_a_shared_web_dir_drops_its_record_there() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let shared = root.join("idealyst-web-d42137e0");
        let records = shared.join("wasm32-unknown-unknown/debug").join(build_ios::target_gc::RECORDS_DIR);
        std::fs::create_dir_all(shared.join("wasm32-unknown-unknown/debug/deps")).unwrap();
        std::fs::create_dir_all(&records).unwrap();
        for app in ["lab", "fiddle"] {
            std::fs::write(records.join(format!("{}.json", web_record_variant(app))), "{\"hashes\":[],\"incremental\":{}}")
                .unwrap();
            record_web_key(root, &format!("{app}.dev"), "d42137e0");
        }
        assert_eq!(record_web_key(root, "lab.dev", "0badcafe"), None, "fiddle still builds there");
        assert!(!records.join("lab.json").exists(), "lab's record no longer pins its units");
        assert!(records.join("fiddle.json").is_file());
    }

    /// A build holding the old dir's cargo lock keeps it; a recorded key
    /// that isn't a key never becomes a path to delete.
    #[test]
    fn a_locked_or_malformed_old_web_dir_is_not_removed() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let old = root.join("idealyst-web-aaaaaaaa");
        let profile = old.join("wasm32-unknown-unknown/debug");
        std::fs::create_dir_all(profile.join("incremental")).unwrap();
        record_web_key(root, "app.dev", "aaaaaaaa");
        let lock = std::fs::File::create(profile.join(".cargo-lock")).unwrap();
        lock.lock().unwrap();
        assert_eq!(record_web_key(root, "app.dev", "bbbbbbbb"), None);
        assert!(old.is_dir());
        drop(lock);

        std::fs::write(root.join(WEB_KEYS_DIR).join("evil.dev"), "../../etc").unwrap();
        assert_eq!(record_web_key(root, "evil.dev", "cccccccc"), None);
        assert!(!referenced_web_keys(root).contains("../../etc"));
    }

    /// A one-off override moves the slot away from the configured build, and
    /// the dir that build lives in stays, with its units still recorded. The
    /// override's own dir is retired on the way back.
    #[test]
    fn regression_a_one_off_flag_retired_the_configured_build() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for k in ["aaaaaaaa", "bbbbbbbb", "cccccccc"] {
            std::fs::create_dir_all(root.join(format!("idealyst-web-{k}"))).unwrap();
        }
        let slot = "app.dev.hotpatch";
        set_configured_record(root, "app", Some(("app.dev.hotpatch.configured", "aaaaaaaa")));
        assert_eq!(record_web_key(root, slot, "aaaaaaaa"), None);
        // The override: without the record this returned the configured dir.
        assert_eq!(record_web_key(root, slot, "bbbbbbbb"), None);
        assert!(root.join("idealyst-web-aaaaaaaa").is_dir(), "the configured build was retired");
        assert!(referenced_web_keys(root).contains("aaaaaaaa"), "`clean --stale` would sweep it");
        // Another override retires the first, not the configured build.
        assert_eq!(record_web_key(root, slot, "cccccccc"), Some(root.join("idealyst-web-bbbbbbbb")));
        assert_eq!(record_web_key(root, slot, "aaaaaaaa"), Some(root.join("idealyst-web-cccccccc")));
        assert!(root.join("idealyst-web-aaaaaaaa").is_dir());
    }

    /// With no configuration nothing is pinned: exactly the retirement every
    /// project without one always had, and dropping a configuration un-pins
    /// the dir it protected. Records of another app are not touched.
    #[test]
    fn no_configuration_pins_nothing_and_dropping_one_unpins_its_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for k in ["aaaaaaaa", "bbbbbbbb"] {
            std::fs::create_dir_all(root.join(format!("idealyst-web-{k}"))).unwrap();
        }
        set_configured_record(root, "app", Some(("app.dev.configured", "aaaaaaaa")));
        set_configured_record(root, "other", Some(("other.dev.configured", "bbbbbbbb")));
        set_configured_record(root, "app", None);
        assert!(!root.join(WEB_KEYS_DIR).join("app.dev.configured").exists());
        assert!(root.join(WEB_KEYS_DIR).join("other.dev.configured").exists(), "another app's record");
        // A changed configuration replaces the record rather than adding one.
        set_configured_record(root, "app", Some(("app.dev.configured", "aaaaaaaa")));
        set_configured_record(root, "app", Some(("app.dev.hotpatch.configured", "bbbbbbbb")));
        assert!(!root.join(WEB_KEYS_DIR).join("app.dev.configured").exists());
        set_configured_record(root, "app", None);
        set_configured_record(root, "other", None);
        assert_eq!(record_web_key(root, "app.dev", "aaaaaaaa"), None);
        assert_eq!(record_web_key(root, "app.dev", "bbbbbbbb"), Some(root.join("idealyst-web-aaaaaaaa")));
    }

    /// `pkg/` is shared across keys while stamps are per key. Going from a
    /// configuration to an override and back keeps the first key's target
    /// dir, so its module is unchanged and its stamp matches, and only this
    /// stops the override's `pkg/` being served as the configuration's.
    #[test]
    fn regression_a_round_trip_through_an_override_served_its_bundle() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for key in ["aaaaaaaa", "bbbbbbbb"] {
            std::fs::write(dir.join(format!(".wasm-stamp-{key}")), "stamp").unwrap();
        }
        std::fs::write(dir.join("unrelated"), "x").unwrap();
        clear_other_pass_stamps(dir, &dir.join(".wasm-stamp-bbbbbbbb"));
        assert!(!dir.join(".wasm-stamp-aaaaaaaa").exists());
        assert!(dir.join(".wasm-stamp-bbbbbbbb").exists());
        assert!(dir.join("unrelated").exists());
    }

    #[test]
    fn web_key_slots_separate_release_and_hot_patch() {
        let mut o = key_opts();
        assert_eq!(web_key_slot("app", &o), "app.dev");
        o.hot_patch = true;
        assert_eq!(web_key_slot("app", &o), "app.dev.hotpatch");
        o.release = true;
        o.hot_patch = false;
        assert_eq!(web_key_slot("app", &o), "app.release");
    }

    /// Without the tier, sibling apps keep sharing dependency builds —
    /// the reason the directory is not per-project in the first place.
    #[test]
    fn without_hot_patch_sibling_apps_still_share_a_target_dir() {
        let o = key_opts();
        assert_eq!(
            config_key(&o, Path::new("/apps/lab")),
            config_key(&o, Path::new("/apps/crewforge")),
        );
    }

    /// Fields that do NOT change what cargo compiles must not fragment
    /// the cache. `gzip`/`brotli` rewrite staged output bytes and
    /// `bundle_out_dir` only says where to copy — keying on them would
    /// mean a second full dependency build for nothing.
    #[test]
    fn config_key_ignores_post_cargo_only_options() {
        let base = config_key(&key_opts(), Path::new("/project"));
        for f in [
            (|o: &mut BuildOptions| o.gzip = true) as fn(&mut BuildOptions),
            |o: &mut BuildOptions| o.brotli = true,
            |o: &mut BuildOptions| o.bundle_out_dir = Some(PathBuf::from("/out")),
            |o: &mut BuildOptions| o.prune_dead_data_min = Some(64),
        ] {
            let mut o = key_opts();
            f(&mut o);
            assert_eq!(config_key(&o, Path::new("/project")), base, "post-cargo options must not fragment");
        }
    }

    /// Regression guard: the target-dir key must not depend on enum
    /// DECLARATION ORDER.
    ///
    /// `config_key` originally hashed `dev_opt as u8`. When `Optimized`
    /// was promoted to the default and moved to the front of the enum,
    /// its discriminant became `0` — the value `Fast` used to have — so
    /// the new default silently inherited the directory full of `Fast`
    /// artifacts and the next build recompiled the entire framework for
    /// no visible reason. Keys must come from stable tags.
    #[test]
    fn regression_config_key_does_not_depend_on_enum_discriminants() {
        assert_eq!(DevOpt::Optimized.key_tag(), "opt-optimized");
        assert_eq!(DevOpt::Fast.key_tag(), "opt-fast");
        assert_ne!(DevOpt::Optimized.key_tag(), DevOpt::Fast.key_tag());
        // And the key itself must actually consume the tag.
        let mut a = key_opts();
        a.dev_opt = DevOpt::Optimized;
        let mut b = key_opts();
        b.dev_opt = DevOpt::Fast;
        assert_ne!(config_key(&a, Path::new("/project")), config_key(&b, Path::new("/project")));
    }

    /// Feature order is a caller detail — cargo receives the list sorted
    /// and deduped, so two spellings of one set must land in one dir.
    #[test]
    fn config_key_is_stable_across_feature_ordering() {
        let mut a = key_opts();
        a.user_features = vec!["vello".into(), "robot".into()];
        let mut b = key_opts();
        b.user_features = vec!["robot".into(), "vello".into(), "robot".into()];
        assert_eq!(config_key(&a, Path::new("/project")), config_key(&b, Path::new("/project")));
    }

    /// #3381: `DevOpt::App(n)` (`idealyst test --optimized`) optimizes the
    /// dependencies as the default does and sets the workspace members to
    /// `n`, leaving the dev profile's debug assertions alone; each level
    /// builds in a target dir of its own, apart from the lean build's.
    #[test]
    fn dev_opt_app_optimizes_the_app_crates_in_a_dir_of_its_own() {
        let joined = profile_config_args(false, DebugInfo::None, DevOpt::App(1)).join(" ");
        assert!(joined.contains("profile.dev.package.\"*\".opt-level=3"), "{joined}");
        assert!(joined.contains("profile.dev.opt-level=1"), "{joined}");
        assert!(!joined.contains("debug-assertions") && !joined.contains("overflow-checks"), "{joined}");
        let key = |dev_opt| {
            let mut o = key_opts();
            o.dev_opt = dev_opt;
            config_key(&o, Path::new("/project"))
        };
        let keys: std::collections::HashSet<_> =
            [DevOpt::Optimized, DevOpt::Fast, DevOpt::App(0), DevOpt::App(1), DevOpt::App(2), DevOpt::App(3)]
                .into_iter()
                .map(key)
                .collect();
        assert_eq!(keys.len(), 6, "one target dir per posture");
    }

    /// `--dev-opt optimized` (the default) optimizes
    /// DEPENDENCIES only — the `"*"` glob excludes workspace members, so
    /// the app crate stays fast to compile while compute-heavy deps don't
    /// run 10-40x slower.
    #[test]
    fn dev_opt_optimized_optimizes_dependencies_only() {
        let joined = profile_config_args(false, DebugInfo::default(), DevOpt::Optimized).join(" ");
        assert!(
            joined.contains("profile.dev.package.\"*\".opt-level=3"),
            "{joined}"
        );
        assert!(
            !joined.contains("profile.dev.opt-level="),
            "workspace members must inherit the workspace profile here: {joined}"
        );
    }

    /// `--dev-opt fast` drops workspace members to `opt-level = 0`.
    ///
    /// That half is the one that does anything: `profile.dev.package."*"`
    /// does NOT match workspace members (cargo: "for any non-workspace
    /// member"), so setting only the glob leaves every framework crate at
    /// the workspace's `opt-level` — which is the whole cost of a
    /// framework-crate edit.
    #[test]
    fn dev_opt_fast_drops_workspace_members_to_zero() {
        let joined = profile_config_args(false, DebugInfo::default(), DevOpt::Fast).join(" ");
        assert!(joined.contains("profile.dev.opt-level=0"), "{joined}");
        assert!(
            joined.contains("profile.dev.package.\"*\".opt-level=1"),
            "deps stay lightly optimized — they rebuild rarely: {joined}"
        );
        assert!(
            !joined.contains("opt-level=3"),
            "the 3 is what `Fast` exists to avoid: {joined}"
        );
    }

    /// `Optimized` is the default.
    ///
    /// `Fast` cuts the cargo half but inflates the module ~37%, and
    /// wasm-bindgen + wasm-split are O(module size) and run on EVERY
    /// rebuild — so end-to-end it loses in the default (incremental-on)
    /// regime, on both framework-crate and leaf edits. Pinned here
    /// because the cargo-only numbers point the other way, and someone
    /// reading only those would flip this back.
    #[test]
    fn dev_opt_defaults_to_optimized() {
        assert_eq!(DevOpt::default(), DevOpt::Optimized);
        assert_eq!(
            profile_config_args(false, DebugInfo::default(), DevOpt::default()),
            profile_config_args(false, DebugInfo::default(), DevOpt::Optimized),
        );
    }

    /// The posture is a DEV-profile concern. Release has its own fixed
    /// profile (`opt-level = "z"`, `codegen-units = 1`, …) that
    /// `--dev-opt` must not perturb — a shipped bundle's size posture
    /// cannot depend on an iteration-speed flag.
    #[test]
    fn dev_opt_never_touches_the_release_profile() {
        let fast = profile_config_args(true, DebugInfo::default(), DevOpt::Fast);
        let optimized = profile_config_args(true, DebugInfo::default(), DevOpt::Optimized);
        assert_eq!(fast, optimized);
        assert!(!fast.join(" ").contains("profile.dev"));
    }

    /// Unknown values are rejected rather than silently falling back —
    /// a typo'd `--dev-opt fst` that quietly built the other posture
    /// would produce timings nobody could explain.
    #[test]
    fn dev_opt_rejects_unknown_values() {
        assert_eq!(DevOpt::from_cli("fast").unwrap(), DevOpt::Fast);
        assert_eq!(DevOpt::from_cli("optimized").unwrap(), DevOpt::Optimized);
        assert!(DevOpt::from_cli("fst").is_err());
    }

    /// The dev default trims debuginfo on BOTH halves of the graph. Only
    /// setting `profile.dev.debug` would leave every dependency at
    /// cargo's `2`, which is where most of the bytes are — the app crate
    /// is one crate out of ~70.
    #[test]
    fn dev_profile_config_trims_debuginfo_for_deps_and_app_alike() {
        let joined = profile_config_args(false, DebugInfo::default(), DevOpt::default()).join(" ");
        assert!(joined.contains("profile.dev.debug=\"line-tables-only\""), "{joined}");
        assert!(
            joined.contains("profile.dev.package.\"*\".debug=\"line-tables-only\""),
            "{joined}"
        );
    }

    /// `lto = false` (cargo's dev default) still runs thin-local LTO;
    /// only `"off"` disables it.
    #[test]
    fn dev_profile_config_disables_thin_local_lto() {
        let joined = profile_config_args(false, DebugInfo::default(), DevOpt::default()).join(" ");
        assert!(joined.contains("profile.dev.lto=\"off\""), "{joined}");
    }

    /// `--debuginfo full` has to reach cargo as `2`, not as the string
    /// `"full"` — cargo rejects that and the build dies before compiling.
    #[test]
    fn debuginfo_levels_map_onto_cargos_own_spelling() {
        let full = profile_config_args(false, DebugInfo::Full, DevOpt::default()).join(" ");
        assert!(full.contains("profile.dev.debug=2"), "{full}");
        let none = profile_config_args(false, DebugInfo::None, DevOpt::default()).join(" ");
        assert!(none.contains("profile.dev.debug=0"), "{none}");
    }

    /// Regression: release built with `debug = "limited"` on the belief
    /// that wasm-split's call-graph matching reads it. It reads `name`,
    /// `linking` and `reloc.*` — never DWARF — and the neutralize pass
    /// dropped the DWARF before the splitter ran anyway. It cost CrewForge
    /// 146 MB of a 232 MB module, a 2.9 GB wasm-bindgen, and 306 s → 197 s
    /// of a cold release build; the split output is byte-identical
    /// without it. `--debuginfo` (a dev knob) must not reach it either.
    #[test]
    fn regression_release_builds_carry_no_dwarf() {
        for level in [DebugInfo::LineTables, DebugInfo::Full, DebugInfo::None] {
            let joined = profile_config_args(true, level, DevOpt::default()).join(" ");
            assert!(joined.contains("profile.release.debug=0"), "{joined}");
            assert!(joined.contains("profile.release.strip=\"none\""), "{joined}");
            assert!(!joined.contains("profile.dev."), "{joined}");
        }
    }

    #[test]
    fn debuginfo_cli_values_parse_and_reject_typos() {
        assert_eq!(DebugInfo::from_cli("line-tables").unwrap(), DebugInfo::LineTables);
        assert_eq!(DebugInfo::from_cli("full").unwrap(), DebugInfo::Full);
        assert_eq!(DebugInfo::from_cli("none").unwrap(), DebugInfo::None);
        let err = DebugInfo::from_cli("lines").unwrap_err().to_string();
        assert!(err.contains("line-tables"), "{err}");
    }

    /// A crate with no binary target can't be an app any more. The error
    /// has to name the fix — cargo's own "no bin target named …" says
    /// nothing about `entry!`.
    #[test]
    fn missing_entry_point_is_reported_in_the_authors_terms() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project = tmp.path().join("demo");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(project.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        std::fs::write(project.join("src/lib.rs"), "pub fn app() {}").unwrap();

        let err = ensure_entry_point(&project, "demo").expect_err("no bin target");
        let msg = format!("{err:#}");
        assert!(msg.contains("idealyst::entry!"), "names the fix: {msg}");
        assert!(msg.contains("src/main.rs"), "names where it goes: {msg}");
    }

    /// `src/main.rs` is the conventional entry, but an explicit
    /// `[[bin]]` can put it anywhere — don't reject those.
    #[test]
    fn explicit_bin_target_satisfies_the_entry_point_check() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project = tmp.path().join("demo");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(
            project.join("Cargo.toml"),
            "[package]\nname = \"demo\"\n\n[[bin]]\nname = \"demo\"\npath = \"src/entry.rs\"\n",
        )
        .unwrap();
        ensure_entry_point(&project, "demo").expect("explicit [[bin]] is an entry point");

        let plain = tmp.path().join("plain");
        std::fs::create_dir_all(plain.join("src")).unwrap();
        std::fs::write(plain.join("Cargo.toml"), "[package]\nname = \"plain\"\n").unwrap();
        std::fs::write(plain.join("src/main.rs"), "fn main() {}").unwrap();
        ensure_entry_point(&plain, "plain").expect("src/main.rs is an entry point");
    }

    /// A `[[bin]]` mentioned in PROSE is not a bin target.
    ///
    /// `idealyst new`'s generated Cargo.toml carries the sentence "No
    /// `catalog` feature or `[[bin]] catalog` is needed…", and the check
    /// used to substring-match the whole file — so every freshly
    /// scaffolded project looked like it had an entry point and the
    /// author got cargo's bare `no bin target named <app>` instead of
    /// the message above.
    #[test]
    fn regression_bin_target_in_a_comment_is_not_an_entry_point() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project = tmp.path().join("demo");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(
            project.join("Cargo.toml"),
            "[package]\nname = \"demo\"\n\n\
             # No `catalog` feature or `[[bin]] catalog` is needed for the MCP server.\n\
             [dependencies]\n",
        )
        .unwrap();
        std::fs::write(project.join("src/lib.rs"), "pub fn app() {}").unwrap();

        let err = ensure_entry_point(&project, "demo")
            .expect_err("a commented-out [[bin]] must not count as a bin target");
        assert!(format!("{err:#}").contains("idealyst::entry!"));
    }

    /// A trailing comment on the real table header must still count.
    #[test]
    fn bin_target_with_a_trailing_comment_is_an_entry_point() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project = tmp.path().join("demo");
        std::fs::create_dir_all(project.join("src")).unwrap();
        std::fs::write(
            project.join("Cargo.toml"),
            "[package]\nname = \"demo\"\n\n[[bin]] # the app entry\nname = \"demo\"\n",
        )
        .unwrap();
        ensure_entry_point(&project, "demo").expect("real [[bin]] header, comment and all");
    }

    /// Regression: when apps became their own binary, the SDK examples and
    /// `docs-app` were left without `src/main.rs`, and
    /// nothing noticed until `idealyst build --web` / `idealyst docs` failed
    /// with "has no binary target". Every workspace package that declares
    /// a `web` app target must pass the same check the web build runs.
    ///
    /// Only `web` is checked because it is the only target that builds the
    /// app's binary; the native targets still generate a wrapper crate
    /// around the library (e.g. `newcore-android-smoke` has none and is
    /// correct).
    #[test]
    fn regression_every_workspace_web_app_has_an_entry_point() {
        let out = std::process::Command::new(env!("CARGO"))
            .args(["metadata", "--no-deps", "--format-version", "1"])
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .output()
            .expect("run cargo metadata");
        assert!(
            out.status.success(),
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let meta: serde_json::Value =
            serde_json::from_slice(&out.stdout).expect("parse cargo metadata");

        let mut checked = 0;
        let mut missing = Vec::new();
        for pkg in meta["packages"].as_array().expect("packages") {
            let targets = &pkg["metadata"]["idealyst"]["app"]["targets"];
            let is_web_app = targets
                .as_array()
                .is_some_and(|t| t.iter().any(|t| t == "web"));
            if !is_web_app {
                continue;
            }
            checked += 1;
            let manifest = Path::new(pkg["manifest_path"].as_str().expect("manifest_path"));
            let name = pkg["name"].as_str().expect("name");
            if let Err(e) = ensure_entry_point(manifest.parent().expect("crate dir"), name) {
                missing.push(format!("{name}: {e:#}"));
            }
        }
        // Guard against the scan silently matching nothing (a metadata
        // shape change would otherwise make this test vacuous).
        assert!(checked > 10, "only {checked} web apps found — is the metadata scan broken?");
        assert!(missing.is_empty(), "web apps without an entry point:\n\n{}", missing.join("\n\n"));
    }

    #[test]
    fn primitive_set_presets_and_lists_resolve() {
        assert_eq!(resolve_primitive_set(None).unwrap(), None);

        let core = resolve_primitive_set(Some(&["core".to_string()])).unwrap();
        assert_eq!(core, Some(vec!["view".to_string(), "text".to_string()]));

        let all = resolve_primitive_set(Some(&["all".to_string()])).unwrap();
        assert_eq!(all.unwrap().len(), SELECTABLE_PRIMITIVES.len());

        // Explicit list: order preserved, duplicates collapsed, case and
        // whitespace normalized.
        let list = resolve_primitive_set(Some(&[
            "View".to_string(),
            " text ".to_string(),
            "view".to_string(),
        ]))
        .unwrap();
        assert_eq!(list, Some(vec!["view".to_string(), "text".to_string()]));
    }

    /// A typo must fail at the CLI with the valid names, not as a
    /// `no rules expected this token` deep inside a generated file.
    #[test]
    fn unknown_primitive_is_rejected_with_the_valid_set() {
        let err = resolve_primitive_set(Some(&["flat_list".to_string()]))
            .unwrap_err()
            .to_string();
        assert!(err.contains("`flat_list` is not a builtin primitive"), "{err}");
        assert!(err.contains("virtualizer"), "message must list valid names: {err}");

        let empty = resolve_primitive_set(Some(&["".to_string()]))
            .unwrap_err()
            .to_string();
        assert!(empty.contains("no names"), "{empty}");
    }

    fn fake_project(tmp: &Path) -> PathBuf {
        let project = tmp.join("proj");
        fs::create_dir_all(project.join("src")).unwrap();
        fs::create_dir_all(project.join("target/debug")).unwrap();
        // A stale project-root pkg/ left over from a previous build —
        // bundling must NOT pick it up (the freshly built pkg comes
        // straight from the wasm-pack output dir).
        fs::create_dir_all(project.join("pkg")).unwrap();
        fs::create_dir_all(project.join("fonts")).unwrap();
        fs::create_dir_all(project.join("assets/images")).unwrap();
        fs::create_dir_all(project.join(".git")).unwrap();
        fs::write(project.join("Cargo.toml"), b"[package]\nname = 'demo'\n").unwrap();
        fs::write(project.join("Cargo.lock"), b"").unwrap();
        fs::write(project.join("index.html"), b"<html><body>hi</body></html>").unwrap();
        fs::write(project.join("src/lib.rs"), b"pub fn app() {}").unwrap();
        fs::write(project.join("target/debug/junk"), b"big-binary").unwrap();
        fs::write(project.join("pkg/STALE_FROM_OLD_BUILD.wasm"), b"old-bytes").unwrap();
        fs::write(project.join("fonts/Inter.ttf"), b"font-bytes").unwrap();
        fs::write(project.join("assets/images/logo.png"), b"png-bytes").unwrap();
        // Internal docs / configs that historically leaked into the
        // served bundle (Field report 3.3). They must NOT ship.
        fs::create_dir_all(project.join("design-files")).unwrap();
        fs::write(project.join("design-files/mock.fig"), b"figma").unwrap();
        fs::write(project.join("FEEDBACK.md"), b"# internal notes").unwrap();
        fs::write(project.join("README.md"), b"# readme").unwrap();
        fs::write(project.join("LICENSE"), b"MIT").unwrap();
        fs::write(project.join("dev.toml"), b"secret = 'value'").unwrap();
        // A real web asset that MUST still auto-ship.
        fs::write(project.join("robots.txt"), b"User-agent: *").unwrap();
        fs::create_dir_all(project.join("public")).unwrap();
        fs::write(project.join("public/manifest.json"), b"{}").unwrap();
        project
    }

    fn read_gzipped(path: &Path) -> Vec<u8> {
        let raw = fs::read(path).expect("read gz");
        let mut dec = flate2::read::GzDecoder::new(&raw[..]);
        let mut out = Vec::new();
        dec.read_to_end(&mut out).expect("decode gz");
        out
    }

    #[test]
    fn stage_bundle_keeps_assets_skips_sources_and_pkg() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        let out = tmp.path().join("dist");

        stage_bundle(&project, &out, None, &[]).expect("stage");

        assert!(
            out.join("index.html").is_file(),
            "index.html must be copied"
        );
        assert!(
            out.join("fonts/Inter.ttf").is_file(),
            "top-level asset dir (fonts/) must auto-ship",
        );
        assert!(
            out.join("assets/images/logo.png").is_file(),
            "nested asset paths must auto-ship",
        );
        assert!(
            out.join("public/manifest.json").is_file(),
            "public/ must auto-ship",
        );
        assert!(
            out.join("robots.txt").is_file(),
            "robots.txt must auto-ship",
        );
        assert!(!out.join("src").exists(), "src/ must be skipped");
        assert!(!out.join("target").exists(), "target/ must be skipped");
        assert!(!out.join(".git").exists(), "dotdirs must be skipped");
        assert!(
            !out.join("Cargo.toml").exists(),
            "Cargo.toml must be skipped"
        );
        // Field report 3.3 (SECURITY): internal docs/configs and the
        // design-files/ folder must NEVER be staged into the served
        // bundle — they previously leaked to the public site root.
        assert!(
            !out.join("FEEDBACK.md").exists(),
            "FEEDBACK.md (internal doc) must NOT ship",
        );
        assert!(
            !out.join("README.md").exists(),
            "README.md must NOT ship",
        );
        assert!(!out.join("LICENSE").exists(), "LICENSE must NOT ship");
        assert!(
            !out.join("dev.toml").exists(),
            "dev.toml (arbitrary config) must NOT ship — all *.toml is excluded",
        );
        assert!(
            !out.join("design-files").exists(),
            "design-files/ folder must NOT ship",
        );
        assert!(
            !out.join("Cargo.lock").exists(),
            "Cargo.lock (and all *.lock) must NOT ship",
        );
        // Bundling owns pkg/ — it gets populated from the build's pkg/
        // by the caller, NOT scraped out of the project root. A stale
        // project-root pkg/ from a previous build must not leak in,
        // or deployments would ship outdated wasm.
        assert!(
            !out.join("pkg").exists(),
            "stage_bundle must not copy project/pkg/ — the caller copies wrapper_pkg straight in",
        );
    }

    /// Regression: with no `assets` list, every top-level folder the
    /// denylist didn't name shipped whole, so a workspace's `crates/`
    /// (every `.rs`), `docs/*.md` and `deploy/terraform` (its tfvars and
    /// state) went into the public bundle.
    #[test]
    fn regression_fallback_bundle_leaves_out_project_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        for (path, bytes) in [
            ("crates/app-core/Cargo.toml", &b"[package]"[..]),
            ("crates/app-core/src/lib.rs", b"pub fn x() {}"),
            ("docs/plan.md", b"# plan"),
            ("deploy/terraform/main.tf", b"resource {}"),
            ("deploy/terraform/terraform.tfvars", b"secret = 1"),
            ("deploy/terraform/policy.json", b"{}"),
            ("package.json", b"{}"),
            ("favicon.ico", b"ico"),
            ("static/app.css", b"body{}"),
        ] {
            let p = project.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, bytes).unwrap();
        }
        let out = tmp.path().join("dist");
        stage_bundle(&project, &out, None, &[]).expect("stage");
        for gone in ["crates", "docs", "deploy", "package.json"] {
            assert!(!out.join(gone).exists(), "{gone} must not ship");
        }
        assert!(out.join("favicon.ico").is_file());
        assert!(out.join("static/app.css").is_file());
    }

    /// `asset!("images/logo.png")` on web is `/assets/images/logo.png`. An
    /// allowlist that doesn't name `assets` must still ship it, or every
    /// `asset!` image 404s in production while working under `dev`.
    #[test]
    fn regression_web_allowlist_without_assets_still_ships_asset_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        let out = tmp.path().join("dist");
        stage_bundle(&project, &out, None, &["robots.txt".to_string()]).expect("stage");
        assert!(out.join("assets/images/logo.png").is_file());
        assert!(!out.join("fonts").exists(), "the rest of the allowlist still holds");
    }

    #[test]
    fn stage_bundle_allowlist_ships_only_declared_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        let out = tmp.path().join("dist");

        // Declare an explicit allowlist: only these top-level entries
        // (plus the always-needed index.html) may ship.
        let assets = vec!["assets".to_string(), "robots.txt".to_string()];
        stage_bundle(&project, &out, None, &assets).expect("stage");

        // index.html is always staged, even when not listed.
        assert!(out.join("index.html").is_file(), "index.html always ships");
        // Declared entries ship.
        assert!(
            out.join("assets/images/logo.png").is_file(),
            "declared `assets` dir must ship (recursively)",
        );
        assert!(
            out.join("robots.txt").is_file(),
            "declared robots.txt must ship",
        );
        // Everything NOT declared is skipped — including otherwise-safe
        // assets like fonts/ and public/. Explicit means explicit.
        assert!(
            !out.join("fonts").exists(),
            "fonts/ was not in the allowlist, so it must NOT ship",
        );
        assert!(
            !out.join("public").exists(),
            "public/ was not in the allowlist, so it must NOT ship",
        );
        // And of course no internal docs/config can leak.
        assert!(!out.join("FEEDBACK.md").exists(), "FEEDBACK.md must NOT ship");
        assert!(!out.join("dev.toml").exists(), "dev.toml must NOT ship");
        assert!(
            !out.join("design-files").exists(),
            "design-files/ must NOT ship",
        );
    }

    #[test]
    fn stage_bundle_allowlist_rejects_path_traversal() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        let out = tmp.path().join("dist");

        let assets = vec!["../secret".to_string()];
        let err = stage_bundle(&project, &out, None, &assets).unwrap_err();
        assert!(
            err.to_string().contains("invalid web `assets` entry"),
            "allowlist must reject path-escaping entries, got: {err}",
        );
    }

    #[test]
    fn stage_bundle_errors_without_index_html_when_no_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("proj");
        fs::create_dir_all(&project).unwrap();
        let err = stage_bundle(&project, &tmp.path().join("dist"), None, &[]).unwrap_err();
        assert!(
            err.to_string().contains("index.html"),
            "missing-index error should mention index.html, got: {err}",
        );
    }

    #[test]
    fn stage_bundle_synthesizes_default_index_when_missing() {
        let tmp = tempfile::tempdir().unwrap();
        // A project with NO index.html (and some other asset to copy).
        let project = tmp.path().join("proj");
        fs::create_dir_all(&project).unwrap();
        fs::write(project.join("robots.txt"), b"User-agent: *").unwrap();
        let out = tmp.path().join("dist");

        let html = default_index_html("My App", "my_app");
        stage_bundle(&project, &out, Some(&html), &[]).expect("stage with fallback");

        // The default index is written into the STAGED dir...
        let staged_index = out.join("index.html");
        assert!(staged_index.is_file(), "default index.html must be staged");
        let contents = fs::read_to_string(&staged_index).unwrap();
        assert!(
            contents.contains("/pkg/my_app.js"),
            "default index must boot the lib's wasm, got:\n{contents}",
        );
        // ...and NOT back into the project source tree.
        assert!(
            !project.join("index.html").exists(),
            "synthesizing a default must never touch the project source tree",
        );
        // Other assets still copy.
        assert!(out.join("robots.txt").is_file(), "non-source assets still copy");
    }

    /// Regression: the generated page set no font, so an app without a
    /// theme font rendered its text in the browser's serif default — on
    /// the web only, since every native backend falls back to the platform
    /// UI font.
    #[test]
    fn regression_default_index_sets_the_platform_ui_font() {
        let html = default_index_html("My App", "my_app");
        assert!(html.contains("font-family: system-ui"), "got:\n{html}");
    }

    /// Regression: the page filled `height: 100%`, the large viewport in
    /// iOS Safari, so its toolbar covered the bottom of the first paint.
    #[test]
    fn regression_default_index_fills_dynamic_viewport() {
        let html = default_index_html("My App", "my_app");
        assert!(html.contains("html, body { height: 100dvh; }"), "got:\n{html}");
    }

    /// Regression: iOS Safari zoomed the page when a field under 16px
    /// took focus; `maximum-scale=1` stops that zoom.
    #[test]
    fn regression_default_index_stops_ios_focus_zoom() {
        let html = default_index_html("My App", "my_app");
        assert!(html.contains("maximum-scale=1"), "got:\n{html}");
    }

    #[test]
    fn stage_bundle_prefers_project_index_over_fallback() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path()); // writes its own index.html
        let out = tmp.path().join("dist");

        let fallback = default_index_html("Fallback", "fallback_lib");
        stage_bundle(&project, &out, Some(&fallback), &[]).expect("stage");

        let contents = fs::read_to_string(out.join("index.html")).unwrap();
        assert!(
            !contents.contains("fallback_lib"),
            "a project's own index.html must win over the fallback, got:\n{contents}",
        );
    }

    #[test]
    fn stage_bundle_replaces_prior_output() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        let out = tmp.path().join("dist");

        // Pretend a previous build left a stale artifact behind.
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("ghost.wasm"), b"old").unwrap();

        stage_bundle(&project, &out, None, &[]).expect("stage");
        assert!(
            !out.join("ghost.wasm").exists(),
            "stale files from a prior bundle must be cleared so renamed/removed assets don't leak",
        );
    }

    #[test]
    fn strip_wasm_pack_metadata_drops_housekeeping_only() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("pkg");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("demo_bg.wasm"), b"wasm").unwrap();
        fs::write(pkg.join("demo.js"), b"js").unwrap();
        fs::write(pkg.join("demo.d.ts"), b"types").unwrap();
        fs::write(pkg.join("demo_bg.wasm.d.ts"), b"types").unwrap();
        fs::write(pkg.join("package.json"), b"{}").unwrap();
        fs::write(pkg.join("README.md"), b"# pkg").unwrap();

        strip_wasm_pack_metadata(&pkg);

        assert!(pkg.join("demo_bg.wasm").is_file(), ".wasm must stay");
        assert!(pkg.join("demo.js").is_file(), ".js must stay");
        assert!(!pkg.join("demo.d.ts").exists(), ".d.ts must be stripped");
        assert!(
            !pkg.join("demo_bg.wasm.d.ts").exists(),
            ".d.ts must be stripped"
        );
        assert!(
            !pkg.join("package.json").exists(),
            "package.json must be stripped"
        );
        assert!(
            !pkg.join("README.md").exists(),
            "README.md must be stripped"
        );
    }

    #[test]
    fn brotli_precompress_emits_siblings_and_skips_binaries() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        let out = tmp.path().join("dist");
        stage_bundle(&project, &out, None, &[]).expect("stage");

        let pkg = out.join("pkg");
        fs::create_dir_all(&pkg).unwrap();
        // Long-and-repetitive so compression clearly wins and the
        // smaller-than-original keep-rule can't flake.
        let wasm_raw = "abcdefgh".repeat(2000).into_bytes();
        fs::write(pkg.join("demo_bg.wasm"), &wasm_raw).unwrap();
        let png_raw = fs::read(out.join("assets/images/logo.png")).unwrap();

        brotli_precompress_bundle(&out).expect("brotli");

        // SIBLING model: the original must be untouched (hosts without
        // brotli support serve it as-is)...
        assert_eq!(
            fs::read(pkg.join("demo_bg.wasm")).unwrap(),
            wasm_raw,
            "original wasm must be left byte-identical — .br is a sibling, not a rewrite",
        );
        // ...and the .br must exist, be smaller, and round-trip.
        let br = fs::read(pkg.join("demo_bg.wasm.br")).expect(".br sibling must be emitted");
        assert!(
            br.len() < wasm_raw.len(),
            "brotli must shrink the wasm (was {}, .br is {})",
            wasm_raw.len(),
            br.len(),
        );
        let mut decoded = Vec::new();
        brotli::Decompressor::new(&br[..], 4096)
            .read_to_end(&mut decoded)
            .expect("decode .br");
        assert_eq!(decoded, wasm_raw, ".br must round-trip to the original bytes");

        // Already-compressed formats get no sibling.
        assert!(
            !out.join("assets/images/logo.png.br").exists(),
            ".png must not get a .br sibling",
        );
        assert_eq!(
            fs::read(out.join("assets/images/logo.png")).unwrap(),
            png_raw,
            ".png bytes untouched",
        );

        // Idempotence: a second pass must not produce `.br.br`.
        brotli_precompress_bundle(&out).expect("brotli again");
        assert!(
            !pkg.join("demo_bg.wasm.br.br").exists(),
            "re-running must skip existing .br siblings",
        );
    }

    /// Every `*.html.br` and gzipped page under `out`, decoded, must equal
    /// the page it stands for.
    fn assert_pages_match_their_br(out: &Path) -> usize {
        let mut checked = 0;
        let mut stack = vec![out.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().and_then(|e| e.to_str()) == Some("html") {
                    let page = fs::read(&path).unwrap();
                    let br = fs::read(br_sibling(&path))
                        .unwrap_or_else(|_| panic!("{} has no .br", path.display()));
                    let mut decoded = Vec::new();
                    brotli::Decompressor::new(&br[..], 4096).read_to_end(&mut decoded).unwrap();
                    assert_eq!(decoded, page, "{}.br holds another page", path.display());
                    checked += 1;
                }
            }
        }
        checked
    }

    /// Regression (#3851): `idealyst build --web --ssg --release` wrote
    /// `index.html.br` while staging, from the empty shell, then the SSG
    /// export overwrote `index.html` and wrote the other pages with no
    /// `.br`. A host serving precompressed files sent the shell for `/`.
    /// The CLI now calls `precompress_pages` after the export; this runs
    /// the same sequence on a staged bundle (a real SSG release build
    /// compiles an app twice, which is too slow for a unit test).
    #[test]
    fn regression_ssg_release_writes_index_br_before_the_export() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        let out = tmp.path().join("dist");
        stage_bundle(&project, &out, Some("<div id=\"app\"></div>"), &[]).expect("stage");
        brotli_precompress_bundle(&out).expect("brotli at staging");

        // The export: a long prerendered home page over the shell, and
        // pages staging never saw.
        let page = |title: &str| format!("<html><body><h1>{title}</h1>{}</body></html>", "<p>prerendered</p>".repeat(200));
        fs::write(out.join("index.html"), page("home")).unwrap();
        fs::create_dir_all(out.join("about")).unwrap();
        fs::write(out.join("about/index.html"), page("about")).unwrap();

        precompress_pages(&out, true, false).expect("precompress pages");
        assert!(assert_pages_match_their_br(&out) >= 2);
    }

    /// A build without brotli removes a page's `.br` from an earlier one,
    /// and `--gzip` gzips the exported pages without gzipping a page
    /// staging already gzipped a second time.
    #[test]
    fn precompress_pages_drops_stale_br_and_gzips_each_page_once() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("dist");
        fs::create_dir_all(out.join("about")).unwrap();
        let home = "<html>home</html>".repeat(100);
        fs::write(out.join("index.html"), &home).unwrap();
        fs::write(out.join("index.html.br"), b"stale").unwrap();

        precompress_pages(&out, false, false).unwrap();
        assert!(!out.join("index.html.br").exists(), "a stale .br must go");
        assert_eq!(fs::read_to_string(out.join("index.html")).unwrap(), home);

        // Staging gzipped `about/index.html`; the export wrote `index.html`.
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(b"<html>about</html>").unwrap();
        let about_gz = enc.finish().unwrap();
        fs::write(out.join("about/index.html"), &about_gz).unwrap();

        assert_eq!(precompress_pages(&out, false, true).unwrap(), 1);
        assert_eq!(fs::read(out.join("about/index.html")).unwrap(), about_gz, "gzipped once");
        let mut decoded = String::new();
        flate2::read::GzDecoder::new(&fs::read(out.join("index.html")).unwrap()[..])
            .read_to_string(&mut decoded)
            .unwrap();
        assert_eq!(decoded, home);
    }

    /// Universal links / App Links are verified against files the web build
    /// serves: both land under `.well-known/` when their identifiers are
    /// declared, and a missing identifier is reported rather than silent.
    #[test]
    fn stage_well_known_emits_verification_files() {
        let tmp = tempfile::tempdir().unwrap();
        let fp = "AB:".repeat(31) + "AB";
        let cargo = format!(
            "[package]\nname = \"demo\"\nversion = \"0.0.1\"\n\
             [package.metadata.idealyst.app]\nbundle_id = \"ai.example.demo\"\n\
             [package.metadata.idealyst.app.links]\ndomains = [\"demo.example.com\"]\n\
             apple_team_id = \"ABCDE12345\"\nandroid_cert_fingerprints = [\"{fp}\"]\n"
        );
        fs::write(tmp.path().join("Cargo.toml"), cargo).unwrap();
        let app = build_ios::parse_manifest(tmp.path()).unwrap().app;
        let out = tmp.path().join("dist");
        fs::create_dir_all(&out).unwrap();

        assert!(stage_well_known(&out, &app).unwrap().is_empty());
        let aasa = fs::read_to_string(out.join(".well-known/apple-app-site-association")).unwrap();
        assert!(aasa.contains("ABCDE12345.ai.example.demo"), "{aasa}");
        let al = fs::read_to_string(out.join(".well-known/assetlinks.json")).unwrap();
        assert!(al.contains("ai.example.demo") && al.contains(&fp), "{al}");

        // Domains without the Android fingerprint: AASA only, plus a warning.
        let mut app = app;
        app.links.android_cert_fingerprints.clear();
        let out2 = tmp.path().join("dist2");
        fs::create_dir_all(&out2).unwrap();
        let warnings = stage_well_known(&out2, &app).unwrap();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("android_cert_fingerprints"));
        assert!(!out2.join(".well-known/assetlinks.json").exists());

        // No domains: nothing written, nothing warned.
        app.links.domains.clear();
        let out3 = tmp.path().join("dist3");
        fs::create_dir_all(&out3).unwrap();
        assert!(stage_well_known(&out3, &app).unwrap().is_empty());
        assert!(!out3.join(".well-known").exists());
    }

    #[test]
    fn gzip_bundle_compresses_text_skips_binaries() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        let out = tmp.path().join("dist");
        stage_bundle(&project, &out, None, &[]).expect("stage");

        // Drop in a synthetic pkg/ the way `build()` would after
        // copying from `wrapper_pkg`. Wasm body is intentionally
        // long-and-repetitive so gzip noticeably shrinks it; without
        // that the test could flake on tiny inputs where the gzip
        // header outweighs the savings.
        let pkg = out.join("pkg");
        fs::create_dir_all(&pkg).unwrap();
        let wasm_raw = "abcdefgh".repeat(2000).into_bytes();
        fs::write(pkg.join("demo_bg.wasm"), &wasm_raw).unwrap();
        fs::write(pkg.join("demo.js"), b"export default function init() {}").unwrap();
        let png_raw = fs::read(out.join("assets/images/logo.png")).unwrap();

        gzip_bundle(&out).expect("gzip");

        // Compressible: wasm replaced by gzip bytes; filename unchanged
        // so the same `Content-Encoding: gzip` response can serve them.
        let wasm_after = fs::read(out.join("pkg/demo_bg.wasm")).unwrap();
        assert_ne!(
            wasm_raw, wasm_after,
            "wasm must be replaced by gzipped bytes (filename preserved)",
        );
        assert!(
            wasm_after.len() < wasm_raw.len(),
            "gzip must shrink the wasm (was {}, now {})",
            wasm_raw.len(),
            wasm_after.len(),
        );
        assert_eq!(
            read_gzipped(&out.join("pkg/demo_bg.wasm")),
            wasm_raw,
            "gzipped wasm must round-trip back to the original bytes",
        );

        // Pre-compressed formats must be left alone — re-gzipping
        // wastes bytes and would confuse the host's Content-Type
        // routing.
        assert_eq!(
            fs::read(out.join("assets/images/logo.png")).unwrap(),
            png_raw,
            ".png must not be re-compressed",
        );
    }

    #[test]
    fn sync_and_inject_web_icons_is_noop_without_block() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        let out = tmp.path().join("dist");
        stage_bundle(&project, &out, None, &[]).unwrap();
        let html_before = fs::read_to_string(out.join("index.html")).unwrap();

        // `fake_project`'s Cargo.toml has no icon block, so the
        // helper must leave the bundle untouched — no extra files,
        // no HTML rewrite.
        sync_and_inject_web_icons(&project, &out, &tmp.path().join("icons")).unwrap();

        assert!(!out.join("favicon.ico").exists());
        assert!(!out.join("favicon-192.png").exists());
        assert!(!out.join("favicon-512.png").exists());
        assert!(!out.join("apple-touch-icon.png").exists());
        assert_eq!(
            fs::read_to_string(out.join("index.html")).unwrap(),
            html_before,
            "no icon block → index.html must be byte-identical",
        );
    }

    #[test]
    fn sync_and_inject_web_icons_emits_files_and_link_tags() {
        let tmp = tempfile::tempdir().unwrap();
        let project = fake_project(tmp.path());
        // Append an icon block + drop an SVG next to Cargo.toml. Both
        // are stripped from the bundle (Cargo.toml is excluded; the
        // SVG isn't a top-level asset directory) so this only affects
        // the icon-gen pipeline.
        fs::write(
            project.join("Cargo.toml"),
            b"[package]\nname = 'demo'\n\n\
              [package.metadata.idealyst.app.icon]\n\
              source = 'icon.svg'\n",
        )
        .unwrap();
        fs::write(
            project.join("icon.svg"),
            br##"<?xml version="1.0"?>
<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64" width="64" height="64">
  <rect width="64" height="64" fill="#ff7a00"/>
</svg>"##,
        )
        .unwrap();

        let out = tmp.path().join("dist");
        let icons = tmp.path().join("icons");
        stage_bundle(&project, &out, None, &[]).unwrap();
        sync_and_inject_web_icons(&project, &out, &icons).unwrap();

        // Regression (CrewForge): rendered into the stage, which every
        // build clears, the icons were rasterized again on every rebuild.
        // A restage copies the cached ones; nothing is rendered.
        let rendered = fs::metadata(icons.join("favicon-512.png")).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        stage_bundle(&project, &out, None, &[]).unwrap();
        sync_and_inject_web_icons(&project, &out, &icons).unwrap();
        assert_eq!(fs::metadata(icons.join("favicon-512.png")).unwrap().modified().unwrap(), rendered);
        let in_bundle: Vec<String> = fs::read_dir(&out)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!in_bundle.iter().any(|n| n.ends_with(".json")), "the cache file is not served: {in_bundle:?}");

        for name in [
            "favicon.ico",
            "favicon-192.png",
            "favicon-512.png",
            "apple-touch-icon.png",
        ] {
            assert!(
                out.join(name).is_file(),
                "{name} must be written into the bundle root",
            );
        }

        let html = fs::read_to_string(out.join("index.html")).unwrap();
        // Tag presence + the specific hrefs we emit. Using the
        // attribute strings keeps the test sensitive to accidental
        // path changes (e.g. someone dropping the leading slash).
        for fragment in [
            r#"rel="icon" type="image/x-icon" href="/favicon.ico""#,
            r#"href="/favicon-192.png""#,
            r#"href="/favicon-512.png""#,
            r#"rel="apple-touch-icon" href="/apple-touch-icon.png""#,
        ] {
            assert!(
                html.contains(fragment),
                "index.html must contain `{fragment}`, got:\n{html}",
            );
        }
    }

    #[test]
    fn is_already_compressed_covers_common_web_assets() {
        // Sanity: the skip-list keys off lowercase extension. A
        // capital-letter extension (.PNG from a careless author) must
        // still skip.
        assert!(is_already_compressed(Path::new("a.png")));
        assert!(is_already_compressed(Path::new("a.PNG")));
        assert!(is_already_compressed(Path::new("a.woff2")));
        assert!(is_already_compressed(Path::new("a.mp4")));
        assert!(!is_already_compressed(Path::new("a.wasm")));
        assert!(!is_already_compressed(Path::new("a.js")));
        assert!(!is_already_compressed(Path::new("a.html")));
        assert!(!is_already_compressed(Path::new("a.ttf")));
    }
}

#[cfg(test)]
mod wasm_split_gate_tests {
    //! Coverage for `--no-split`, whose contract is "bundle the lazy body
    //! anyway" — NOT "drop the boundary". The module keeps importing what
    //! `#[wasm_split]` declared, so the build has to answer those imports
    //! itself; getting that wrong is a module the browser refuses to
    //! instantiate.

    use super::*;

    /// The two imports the macro emits per split point, verbatim from the
    /// website's pre-split module (`#[component(lazy)]` on
    /// `HeroSimulator`). Hard-coded rather than paraphrased: the
    /// `_import_` ⇄ `_export_` twin rule is a naming contract with
    /// `wasm-split-macro`, and a paraphrase would still pass while the
    /// real names drifted.
    const LOAD_IMPORT: &str =
        "__wasm_split_load___idealyst_lazy_HeroSimulator_a3558c2587326b3cb37c2057039bbac0___lazy_body";
    const BODY_IMPORT: &str = "__wasm_split_00_____idealyst_lazy_HeroSimulator___00_import_\
                               a3558c2587326b3cb37c2057039bbac0___lazy_body";
    const BODY_EXPORT: &str = "__wasm_split_00_____idealyst_lazy_HeroSimulator___00_export_\
                               a3558c2587326b3cb37c2057039bbac0___lazy_body";

    fn tmpdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("idealyst-split-gate-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A minimal valid wasm module that imports two functions from
    /// `./__wasm_split.js` (plus one from elsewhere, which must be
    /// ignored). Hand-encoded so the test needs no wasm toolchain.
    fn wasm_importing_split_loader() -> Vec<u8> {
        fn leb(mut n: u32, out: &mut Vec<u8>) {
            loop {
                let mut b = (n & 0x7f) as u8;
                n >>= 7;
                if n != 0 {
                    b |= 0x80;
                }
                out.push(b);
                if n == 0 {
                    break;
                }
            }
        }
        fn name(s: &str, out: &mut Vec<u8>) {
            leb(s.len() as u32, out);
            out.extend_from_slice(s.as_bytes());
        }

        // Type section: one `() -> ()`.
        let mut types = vec![0x01, 0x60, 0x00, 0x00];
        // Import section: three function imports of that type.
        let mut imports = Vec::new();
        leb(3, &mut imports);
        for (module, field) in [
            (WASM_SPLIT_LOADER, LOAD_IMPORT),
            (WASM_SPLIT_LOADER, BODY_IMPORT),
            ("./other.js", "unrelated"),
        ] {
            name(module, &mut imports);
            name(field, &mut imports);
            imports.push(0x00); // kind: func
            leb(0, &mut imports); // type index
        }

        let mut wasm = b"\0asm\x01\0\0\0".to_vec();
        for (id, body) in [(1u8, &mut types), (2u8, &mut imports)] {
            wasm.push(id);
            leb(body.len() as u32, &mut wasm);
            wasm.append(body);
        }
        wasm
    }

    #[test]
    fn import_scan_finds_split_imports_and_ignores_the_rest() {
        let found = wasm_split_imports(&wasm_importing_split_loader()).unwrap();
        assert_eq!(found, vec![LOAD_IMPORT.to_string(), BODY_IMPORT.to_string()]);
    }

    /// An app with no lazy boundary imports nothing from the loader, which
    /// is what lets `--no-split` skip writing a loader at all there.
    #[test]
    fn import_scan_is_empty_for_a_module_without_split_points() {
        let wasm = b"\0asm\x01\0\0\0".to_vec();
        assert!(wasm_split_imports(&wasm).unwrap().is_empty());
    }

    /// The generated loader must answer BOTH imports: the load function
    /// (resolve now — the body never left) and the body itself (forward to
    /// the `_export_` twin the main module still carries).
    #[test]
    fn inline_loader_answers_every_import_the_module_declares() {
        let tmp = tmpdir("inline");
        let pkg = tmp.join("pkg");
        fs::create_dir_all(&pkg).unwrap();

        let inlined = write_inline_split_loader(
            &pkg,
            "demo",
            &[LOAD_IMPORT.to_string(), BODY_IMPORT.to_string()],
        )
        .unwrap();
        assert_eq!(inlined, 1, "one lazy boundary → one loader");

        let js = fs::read_to_string(pkg.join("__wasm_split.js")).unwrap();
        assert!(js.contains(&format!("export const {LOAD_IMPORT} = loadedAlready;")), "{js}");
        assert!(js.contains(&format!("export function {BODY_IMPORT}(")), "{js}");
        // The forwarder must target the EXPORT twin, not re-enter itself.
        assert!(js.contains(&format!("main()[\"{BODY_EXPORT}\"]")), "{js}");
        assert!(js.contains("import { initSync } from \"./demo.js\";"), "{js}");
        fs::remove_dir_all(&tmp).ok();
    }

    /// The callback arrives as a function-table index and MUST be invoked —
    /// `SplitLoaderFuture` stays `Pending` forever otherwise, so the lazy
    /// component would show its `loading` state until the tab closed. The
    /// microtask defer keeps it from firing inside `poll`, which is still
    /// installing its waker when it calls the loader.
    #[test]
    fn inline_loader_wakes_the_future_through_the_function_table() {
        let tmp = tmpdir("wake");
        let pkg = tmp.join("pkg");
        fs::create_dir_all(&pkg).unwrap();
        write_inline_split_loader(&pkg, "demo", &[LOAD_IMPORT.to_string()]).unwrap();

        let js = fs::read_to_string(pkg.join("__wasm_split.js")).unwrap();
        assert!(js.contains("queueMicrotask"), "{js}");
        assert!(
            js.contains("__indirect_function_table.get(callbackIndex)(callbackData, true)"),
            "{js}",
        );
        fs::remove_dir_all(&tmp).ok();
    }

    /// Skipping has to leave pkg/ in the state a never-split build would
    /// have produced. A leftover chunk from an earlier splitting run is
    /// digested by `fingerprint_pkg` and copied by `stage_bundle`, so an
    /// orphan would ship AND would rotate the build hash when it later
    /// disappeared.
    #[test]
    fn clearing_removes_the_loader_and_every_chunk_but_keeps_the_bundle() {
        let tmp = tmpdir("clear");
        let pkg = tmp.join("pkg");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(pkg.join("demo.js"), "export { initSync };").unwrap();
        fs::write(pkg.join("__wasm_split.js"), "makeLoad(...)").unwrap();
        fs::write(pkg.join("chunk_0_split.wasm"), b"\0asm").unwrap();
        fs::write(pkg.join("module_0___idealyst_lazy_body_abc.wasm"), b"\0asm").unwrap();
        fs::write(pkg.join("demo_bg.wasm"), b"\0asm").unwrap();

        clear_wasm_split_artifacts(&pkg).unwrap();

        assert!(!pkg.join("__wasm_split.js").exists());
        assert!(!pkg.join("chunk_0_split.wasm").exists());
        assert!(!pkg.join("module_0___idealyst_lazy_body_abc.wasm").exists());
        assert!(pkg.join("demo_bg.wasm").exists(), "the bundle itself must survive");
        assert!(pkg.join("demo.js").exists(), "the entry shim must survive");
        fs::remove_dir_all(&tmp).ok();
    }

    /// Clearing an already-clean pkg/ is a no-op, not an error — it runs on
    /// every `--no-split` build, including the first one.
    #[test]
    fn clearing_is_idempotent() {
        let tmp = tmpdir("idem");
        let pkg = tmp.join("pkg");
        fs::create_dir_all(&pkg).unwrap();
        clear_wasm_split_artifacts(&pkg).unwrap();
        clear_wasm_split_artifacts(&pkg).unwrap();
        fs::remove_dir_all(&tmp).ok();
    }
}

#[cfg(test)]
mod fingerprint_tests {
    //! Coverage for the content-hash cache-busting pass. Synthetic
    //! pkg dirs shaped like real wasm-bindgen + wasm-split output —
    //! no wasm toolchain needed. The shim/loader fixtures mirror the
    //! exact reference shapes observed in a real build (see the
    //! `fingerprint_pkg` doc comment for why each shape matters).

    use super::*;

    /// A pkg/ shaped like real `wasm-bindgen --target web` +
    /// wasm-split output for a lib named `demo`. The shim carries the
    /// three reference kinds the rewrite has to treat differently:
    /// an ES import specifier, a wasm import-object key (same string,
    /// MUST NOT change), and the `new URL` wasm boot path.
    fn fake_pkg(tmp: &Path) -> PathBuf {
        let pkg = tmp.join("pkg");
        fs::create_dir_all(&pkg).unwrap();
        fs::write(
            pkg.join("demo.js"),
            concat!(
                "import * as import1 from \"./__wasm_split.js\"\n",
                "function __wbg_get_imports() {\n",
                "    const imports = {\n",
                "        \"./__wasm_split.js\": import1,\n",
                "    };\n",
                "    return imports;\n",
                "}\n",
                "module_or_path = new URL('demo_bg.wasm', import.meta.url);\n",
                "export { initSync };\n",
            ),
        )
        .unwrap();
        fs::write(
            pkg.join("__wasm_split.js"),
            concat!(
                "import { initSync } from \"./demo.js\";\n",
                "export const __wasm_split_load_chunk_0 = ",
                "makeLoad(\"./chunk_0_split.wasm\", [], fusedImports, initSync);\n",
                "export const __wasm_split_load_lazy = ",
                "makeLoad(\"./module_0_lazy.wasm\", [__wasm_split_load_chunk_0], fusedImports, initSync);\n",
            ),
        )
        .unwrap();
        fs::write(pkg.join("demo_bg.wasm"), b"\0asm-main").unwrap();
        fs::write(pkg.join("chunk_0_split.wasm"), b"\0asm-chunk").unwrap();
        fs::write(pkg.join("module_0_lazy.wasm"), b"\0asm-module").unwrap();
        // Snippet dirs must feed the digest but keep their paths.
        fs::create_dir_all(pkg.join("snippets/demo-abc123")).unwrap();
        fs::write(pkg.join("snippets/demo-abc123/inline0.js"), b"export {};").unwrap();
        pkg
    }

    /// Regression: on a full-stack project (a staged, fingerprinted
    /// bundle) the hot-patch tier looked for the base module under its
    /// plain name in the STAGED `pkg/`, where fingerprinting had already
    /// renamed it — every body edit on CrewForge fell back to a rebuild
    /// with "No such file or directory". The path the tier reads must
    /// exist after staging, and hold the bytes the page is served.
    #[test]
    fn regression_the_hot_patch_base_is_read_where_staging_leaves_it() {
        let tmp = tempfile::tempdir().unwrap();
        let wrapper_pkg = fake_pkg(tmp.path());
        let staged_pkg = tmp.path().join("staged/pkg");
        sync_pkg_dir(&wrapper_pkg, &staged_pkg).unwrap();
        fingerprint_pkg(&staged_pkg, "demo").unwrap();

        assert!(
            !staged_pkg.join("demo_bg.wasm").exists(),
            "fixture no longer exercises the rename — staging left the plain name"
        );
        let served = served_wasm_path(&wrapper_pkg, "demo");
        let bytes = fs::read(&served).expect("the path the tier reads must exist after staging");
        let staged_wasm = fs::read_dir(&staged_pkg)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                let n = p.file_name().unwrap().to_string_lossy();
                n.starts_with("demo_bg.") && n.ends_with(".wasm")
            })
            .expect("a fingerprinted base module in the staged bundle");
        assert_eq!(bytes, fs::read(staged_wasm).unwrap());
    }

    /// Regression: a rebuild in which cargo found nothing to do and the
    /// post-cargo passes were skipped still copied the build's `pkg/` into
    /// the bundle and read all of it back to fingerprint it — 12.7 s of a
    /// 14.3 s no-op rebuild on CrewForge's 527 MB debug module. The staged
    /// `pkg/` is kept when neither side changed since it was staged, and
    /// staged afresh when either did.
    #[test]
    fn regression_a_no_op_restage_keeps_the_staged_pkg() {
        let tmp = tempfile::tempdir().unwrap();
        let wrapper_pkg = fake_pkg(tmp.path());
        let out = tmp.path().join("dist/web");
        let stamp = tmp.path().join(STAGED_PKG_STAMP);
        let reporter = dev_events::Reporter::new();
        // A full staging, as `build` runs it: clear, copy, fingerprint, record.
        let stage = || {
            let _ = fs::remove_dir_all(&out);
            let staged_pkg = out.join("pkg");
            sync_pkg_dir(&wrapper_pkg, &staged_pkg).unwrap();
            strip_wasm_pack_metadata(&staged_pkg);
            let fp = fingerprint_pkg(&staged_pkg, "demo").unwrap();
            StagedPkg::record(&stamp, &out, &wrapper_pkg, &staged_pkg, &fp, &reporter);
            fp
        };
        // A restage that may keep: set aside, clear (as `stage_bundle`
        // does), restore.
        let restage = || {
            let kept = KeptPkg::set_aside(&stamp, &out, &wrapper_pkg);
            let _ = fs::remove_dir_all(&out);
            fs::create_dir_all(&out).unwrap();
            let fp = kept.and_then(|k| k.restore(&out.join("pkg")));
            assert!(!tmp.path().join("dist/.web.pkg-kept").exists(), "the set-aside dir was left behind");
            fp
        };
        let wasm_of = |dir: &Path| {
            fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| p.extension().is_some_and(|e| e == "wasm") && p.to_string_lossy().contains("demo_bg."))
                .unwrap()
        };

        let first = stage();
        let staged_wasm = wasm_of(&out.join("pkg"));
        let staged_at = fs::metadata(&staged_wasm).unwrap().modified().unwrap();
        let kept = restage().expect("nothing changed: the staged pkg is kept");
        assert_eq!((kept.hash.as_str(), kept.entry_js.as_str()), (first.hash.as_str(), first.entry_js.as_str()));
        assert_eq!(
            fs::metadata(&staged_wasm).unwrap().modified().unwrap(),
            staged_at,
            "the kept module was rewritten"
        );
        // Recorded again after a kept restage, it keeps again.
        StagedPkg::record(&stamp, &out, &wrapper_pkg, &out.join("pkg"), &kept, &reporter);
        assert!(restage().is_some());

        // The build's pkg changed (a real build): staged afresh.
        StagedPkg::record(&stamp, &out, &wrapper_pkg, &out.join("pkg"), &kept, &reporter);
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(wrapper_pkg.join("demo_bg.wasm"), b"\0asm\x01\0\0\0changed").unwrap();
        assert!(restage().is_none(), "a changed build pkg must be restaged");

        // Something touched the staged pkg (a hand edit, a patch file).
        stage();
        fs::write(out.join("pkg/extra.js"), "x").unwrap();
        assert!(restage().is_none(), "a changed staged pkg must be restaged");

        // Another bundle dir, or another tooling version's record.
        stage();
        let other = tmp.path().join("dist/other");
        assert!(KeptPkg::set_aside(&stamp, &other, &wrapper_pkg).is_none());
        let foreign = fs::read_to_string(&stamp).unwrap().replacen(StagedPkg::VERSION, "0.0.0-other", 1);
        fs::write(&stamp, foreign).unwrap();
        assert!(restage().is_none());
    }

    /// The record reads back as written.
    #[test]
    fn a_staged_pkg_record_round_trips() {
        let r = StagedPkg {
            out_dir: "/p/dist/web".into(),
            source: vec![FileStamp { path: "snippets/a b/x.js".into(), len: 3, mtime_nanos: 1_793_275_944_123_456_789 }],
            staged: vec![],
            hash: "78f18fae1d67dccf".into(),
            entry_js: "demo.78f18fae1d67dccf.js".into(),
            premint_css: None,
            renamed: 3,
        };
        assert_eq!(StagedPkg::decode(&r.encode()), Some(r.clone()));
        let with_css = StagedPkg { premint_css: Some("premint.0011223344556677.css".into()), ..r };
        assert_eq!(StagedPkg::decode(&with_css.encode()), Some(with_css));
        assert_eq!(StagedPkg::decode(""), None);
    }

    fn hashed(name: &str, hash: &str) -> String {
        let (stem, ext) = name.rsplit_once('.').unwrap();
        format!("{stem}.{hash}.{ext}")
    }

    /// The preminted stylesheet must keep its URL across a code-only
    /// deploy.
    ///
    /// Regression: sharing the build-wide digest rotated
    /// `premint.<hash>.css` on a one-line Rust edit even though the CSS
    /// bytes were identical — every browser re-downloaded a stylesheet it
    /// already had. That defeats the reason premint moves rules out of the wasm in
    /// the first place: styles change on a different (much slower)
    /// schedule than app code, and shipping them separately is only worth
    /// anything if they can be cached separately.
    #[test]
    fn stylesheet_url_survives_a_code_only_change() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = fake_pkg(tmp.path());
        fs::write(pkg.join("premint.css"), b".iy-abc { color: red }").unwrap();
        let first = fingerprint_pkg(&pkg, "demo").unwrap();
        let css_first = first.premint_css.clone().expect("stylesheet fingerprinted");

        // Rebuild with CHANGED wasm but byte-identical CSS.
        let pkg2 = fake_pkg(tmp.path().join("second").as_path());
        fs::write(pkg2.join("demo_bg.wasm"), b"\0asm-main-CHANGED").unwrap();
        fs::write(pkg2.join("premint.css"), b".iy-abc { color: red }").unwrap();
        let second = fingerprint_pkg(&pkg2, "demo").unwrap();
        let css_second = second.premint_css.clone().expect("stylesheet fingerprinted");

        assert_ne!(
            first.hash, second.hash,
            "the code change must rotate the build hash, or this test proves nothing"
        );
        assert_eq!(
            css_first, css_second,
            "byte-identical CSS must keep its URL when only code changed \
             ({css_first} → {css_second})"
        );
        assert_ne!(
            first.entry_js, second.entry_js,
            "the entry shim must still rotate — it references the new wasm"
        );
    }

    /// The flip side: a CSS edit MUST rotate the stylesheet URL, or a
    /// restyle silently serves stale cached rules.
    #[test]
    fn stylesheet_url_rotates_when_the_css_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = fake_pkg(tmp.path());
        fs::write(pkg.join("premint.css"), b".iy-abc { color: red }").unwrap();
        let first = fingerprint_pkg(&pkg, "demo").unwrap();

        let pkg2 = fake_pkg(tmp.path().join("second").as_path());
        fs::write(pkg2.join("premint.css"), b".iy-abc { color: blue }").unwrap();
        let second = fingerprint_pkg(&pkg2, "demo").unwrap();

        assert_ne!(
            first.premint_css.unwrap(),
            second.premint_css.unwrap(),
            "a restyle must produce a new stylesheet URL"
        );
    }

    #[test]
    fn fingerprint_renames_every_bundle_file_and_rewrites_references() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = fake_pkg(tmp.path());
        let fp = fingerprint_pkg(&pkg, "demo").unwrap();

        assert_eq!(fp.hash.len(), 16, "16 hex chars, got {:?}", fp.hash);
        assert_eq!(fp.entry_js, hashed("demo.js", &fp.hash));

        for old in [
            "demo.js",
            "demo_bg.wasm",
            "__wasm_split.js",
            "chunk_0_split.wasm",
            "module_0_lazy.wasm",
        ] {
            assert!(!pkg.join(old).exists(), "{old} must be renamed away");
            assert!(
                pkg.join(hashed(old, &fp.hash)).is_file(),
                "{} must exist",
                hashed(old, &fp.hash),
            );
        }
        // Snippets stay path-stable (wasm-bindgen names those dirs).
        assert!(pkg.join("snippets/demo-abc123/inline0.js").is_file());

        let shim = fs::read_to_string(pkg.join(&fp.entry_js)).unwrap();
        let split_new = hashed("__wasm_split.js", &fp.hash);
        assert!(
            shim.contains(&format!("from \"./{split_new}\"")),
            "ES import specifier must follow the loader rename:\n{shim}",
        );
        assert!(
            shim.contains("\"./__wasm_split.js\": import1"),
            "wasm import-object key must stay byte-identical to the string \
             baked into the wasm binary:\n{shim}",
        );
        assert!(
            shim.contains(&format!("new URL('{}'", hashed("demo_bg.wasm", &fp.hash))),
            "wasm boot URL must point at the hashed main wasm:\n{shim}",
        );

        let loader = fs::read_to_string(pkg.join(&split_new)).unwrap();
        assert!(
            loader.contains(&format!("from \"./{}\"", fp.entry_js)),
            "loader's initSync import must follow the shim rename:\n{loader}",
        );
        assert!(
            loader.contains(&format!(
                "makeLoad(\"./{}\"",
                hashed("chunk_0_split.wasm", &fp.hash),
            )),
            "chunk fetch URL must be hashed:\n{loader}",
        );
        assert!(
            loader.contains(&format!(
                "makeLoad(\"./{}\"",
                hashed("module_0_lazy.wasm", &fp.hash),
            )),
            "module fetch URL must be hashed:\n{loader}",
        );
    }

    /// The hybrid glue file is what a `web_glue::worker` Worker imports and
    /// instantiates the module through, by an explicit wasm URL. After
    /// fingerprinting, both its import of the bindgen JS AND that wasm URL
    /// must name the hashed files — a stale `demo_bg.wasm` would 404 in
    /// every worker of a deployed bundle.
    #[test]
    fn fingerprint_rewrites_the_hybrid_glue_files_worker_wasm_url() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = fake_pkg(tmp.path());
        let glue = wasm_carve::glue::Glue {
            wasm: Vec::new(),
            imports: Vec::new(),
            runtime: Some("return { lazyAttach() {}, module() {}, entry() {} };".into()),
            modules: Vec::new(),
            foreign_import_modules: Vec::new(),
            section_bytes: 0,
            wasm_bindgen: None,
        };
        own_glue::write_hybrid_glue_file(&pkg, &glue, "demo", own_glue::JsLayout::Readable).unwrap();
        let fp = fingerprint_pkg(&pkg, "demo").unwrap();
        let file = pkg.join(hashed(own_glue::HYBRID_GLUE_FILE, &fp.hash));
        let js = fs::read_to_string(&file).unwrap();
        assert!(js.contains(&format!("from \"./{}\"", fp.entry_js)), "{js}");
        assert!(
            js.contains(&format!("new URL(\"{}\", import.meta.url)", hashed("demo_bg.wasm", &fp.hash))),
            "the worker's wasm URL must be the hashed wasm:\n{js}",
        );
    }

    #[test]
    fn fingerprint_is_deterministic_and_change_sensitive() {
        let tmp_a = tempfile::tempdir().unwrap();
        let tmp_b = tempfile::tempdir().unwrap();
        let a = fingerprint_pkg(&fake_pkg(tmp_a.path()), "demo").unwrap();
        let b = fingerprint_pkg(&fake_pkg(tmp_b.path()), "demo").unwrap();
        assert_eq!(
            a.hash, b.hash,
            "byte-identical pkgs must fingerprint identically (redeploy of an \
             unchanged app keeps caches valid)",
        );

        let tmp_c = tempfile::tempdir().unwrap();
        let pkg_c = fake_pkg(tmp_c.path());
        fs::write(pkg_c.join("chunk_0_split.wasm"), b"\0asm-chunk-CHANGED").unwrap();
        let c = fingerprint_pkg(&pkg_c, "demo").unwrap();
        assert_ne!(
            a.hash, c.hash,
            "any byte change anywhere in pkg/ must rotate every filename",
        );

        // A snippet-only change must rotate names too — snippet paths
        // stay stable, so the cache-bust has to come from the digest.
        let tmp_d = tempfile::tempdir().unwrap();
        let pkg_d = fake_pkg(tmp_d.path());
        fs::write(
            pkg_d.join("snippets/demo-abc123/inline0.js"),
            b"export {}; // changed",
        )
        .unwrap();
        let d = fingerprint_pkg(&pkg_d, "demo").unwrap();
        assert_ne!(a.hash, d.hash, "snippet bytes must feed the digest");
    }

    #[test]
    fn index_rewrite_points_every_spelling_at_hashed_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("index.html");
        fs::write(
            &index,
            "<script type=\"module\">import init from \"/pkg/demo.js\"; init();</script>\n\
             <link rel=\"modulepreload\" href=\"./pkg/demo.js\" />",
        )
        .unwrap();
        assert!(rewrite_index_bundle_ref(&index, "demo", "demo.0123456789abcdef.js").unwrap());
        let html = fs::read_to_string(&index).unwrap();
        assert!(html.contains("/pkg/demo.0123456789abcdef.js"), "{html}");
        assert!(html.contains("./pkg/demo.0123456789abcdef.js"), "{html}");
        assert!(!html.contains("pkg/demo.js"), "{html}");
    }

    #[test]
    fn index_without_conventional_ref_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("index.html");
        let original = "<script src=\"/custom/boot.js\"></script>";
        fs::write(&index, original).unwrap();
        // Reported as not rewritten, so the build warns.
        assert!(!rewrite_index_bundle_ref(&index, "demo", "demo.0123456789abcdef.js").unwrap());
        assert_eq!(fs::read_to_string(&index).unwrap(), original);
    }

    #[test]
    fn find_hashed_entry_matches_only_the_fingerprinted_shim() {
        // Decoys only — nothing matching `<lib>.<16 lower hex>.js`.
        // The uppercase twin lives in its own dir because on a
        // case-insensitive filesystem (macOS default) it would share
        // a directory entry with the real lowercase name.
        let decoys = tempfile::tempdir().unwrap();
        let pkg = decoys.path();
        fs::write(pkg.join("demo.js"), b"").unwrap();
        fs::write(pkg.join("demo.notahash.js"), b"").unwrap();
        fs::write(pkg.join("demo.0123456789ABCDEF.js"), b"").unwrap(); // uppercase = not ours
        fs::write(pkg.join("demo_bg.0123456789abcdef.wasm"), b"").unwrap();
        assert_eq!(find_hashed_entry(pkg, "demo"), None);

        let real = tempfile::tempdir().unwrap();
        let pkg = real.path();
        fs::write(pkg.join("demo.notahash.js"), b"").unwrap();
        fs::write(pkg.join("demo_bg.0123456789abcdef.wasm"), b"").unwrap();
        fs::write(pkg.join("demo.0123456789abcdef.js"), b"").unwrap();
        assert_eq!(
            find_hashed_entry(pkg, "demo").as_deref(),
            Some("demo.0123456789abcdef.js"),
        );
    }
}

#[cfg(test)]
mod robot_relay_tests {
    use super::*;

    /// A full-stack project's own server hands out the STAGED
    /// `index.html` as a plain file, so the relay URL has to be written
    /// into that file. It used never to be written anywhere, and the
    /// browser app — with nothing on `window` to read — never dialed
    /// the relay.
    ///
    /// This is the closest reachable test: the end-to-end chain
    /// (bundle → browser → relay → MCP verb) needs a cargo build, a
    /// server and a real headless browser, which is what
    /// `robot-relay/tests/browser_handshake.rs` covers under `#[ignore]`.
    /// What is unit-testable — and what actually broke — is that the
    /// served HTML carries the global at all.
    #[test]
    fn regression_staged_index_advertises_the_relay() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("index.html");
        fs::write(&index, "<html><head><title>App</title></head><body></body></html>").unwrap();

        inject_robot_relay_url_into_staged_index(&index, "ws://127.0.0.1:44885").unwrap();

        let html = fs::read_to_string(&index).unwrap();
        assert!(
            html.contains(r#"window.IDEALYST_ROBOT_RELAY_URL="ws://127.0.0.1:44885";"#),
            "staged index must advertise the relay, got:\n{html}",
        );
        // Before `</head>`, like every other staged-index injection —
        // the app reads the global at boot, so it must be set before
        // the bundle's own script runs.
        let script = html.find("IDEALYST_ROBOT_RELAY_URL").unwrap();
        assert!(script < html.find("</head>").unwrap());
    }

    /// The URL arrives from an environment variable, so it is not
    /// trusted input. A `"` would close the string literal and a
    /// `</script>` would close the block, either one turning the rest
    /// of the head into markup the browser executes.
    #[test]
    fn app_env_tag_sets_an_escaped_page_global() {
        assert_eq!(app_env_script_tag(&[]), "");
        let tag = app_env_script_tag(&[
            ("A".to_string(), "1".to_string()),
            ("B".to_string(), "x\"</script><b>".to_string()),
        ]);
        assert_eq!(
            tag.trim(),
            r#"<script>window.IDEALYST_APP_ENV={"A":"1","B":"x\"\u003C/script>\u003Cb>"};</script>"#
        );
    }

    #[test]
    fn test_driver_tag_sets_the_page_global() {
        assert_eq!(test_driver_script_tag().trim(), r#"<script>window.IDEALYST_TEST_DRIVER="1";</script>"#);
    }

    #[test]
    fn relay_url_cannot_break_out_of_the_script_tag() {
        let tag = robot_relay_script_tag(r#"ws://x"</script><script>alert(1)"#);

        // Exactly one script element, and it is ours — the payload's
        // `</script><script>` must not have survived as markup.
        assert_eq!(tag.matches("<script>").count(), 1, "escaped: {tag}");
        assert_eq!(tag.matches("</script>").count(), 1, "escaped: {tag}");

        // Assert on the ESCAPES themselves, not on the presence of
        // characters our own `<script>` wrapper contributes anyway:
        // `tag.contains("<")` is true of every tag ever produced and so
        // tests nothing.
        assert!(tag.contains(r#"\u003C/script"#), "`<` must become \\u003C: {tag}");
        assert!(tag.contains(r#"ws://x\""#), "the quote must be backslash-escaped: {tag}");

        // And nothing from the URL reaches the document as raw markup.
        let body = tag.strip_prefix("\n    <script>").unwrap().strip_suffix("</script>").unwrap();
        assert!(!body.contains('<'), "no raw `<` may survive into the script body: {body}");
    }

    // ---------------------------------------------------------------
    // Wire mode's sidecar URL, for a full-stack project.
    // ---------------------------------------------------------------

    /// The GLOBAL NAME is a contract with two readers that never see
    /// each other — `idealyst::boot::web`, which reads it at boot, and
    /// `dev_http`'s serve-time injector, which produces the same global
    /// for the non-full-stack path. A rename in one place and not the
    /// others is a page that quietly mounts locally instead of
    /// connecting, which presents as a working app that simply never
    /// hot-reloads.
    #[test]
    fn the_runtime_server_tag_names_the_global_the_boot_path_reads() {
        let tag = runtime_server_url_script_tag("ws://127.0.0.1:44321");
        assert!(
            tag.contains("window.IDEALYST_RUNTIME_SERVER_URL=\"ws://127.0.0.1:44321\""),
            "{tag}"
        );
    }

    /// Same untrusted-input posture as the relay URL beside it: the
    /// function is `pub`, and an unescaped `"` would leave the rest of
    /// the page's head as executable script.
    #[test]
    fn the_runtime_server_url_cannot_break_out_of_the_script_tag() {
        let tag = runtime_server_url_script_tag(r#"ws://x"</script><script>alert(1)"#);
        assert_eq!(tag.matches("<script>").count(), 1, "escaped: {tag}");
        assert_eq!(tag.matches("</script>").count(), 1, "escaped: {tag}");
        let body = tag
            .strip_prefix("\n    <script>")
            .unwrap()
            .strip_suffix("</script>")
            .unwrap();
        assert!(!body.contains('<'), "no raw `<` may survive: {body}");
    }

    /// It must land INSIDE the head, before the module script that
    /// boots wasm — the global is read synchronously at boot, so a tag
    /// after the bundle's own `<script>` would be too late.
    #[test]
    fn the_runtime_server_url_is_staged_into_the_head() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.html");
        std::fs::write(
            &index,
            "<html><head><title>x</title></head><body><script type=\"module\"></script></body></html>",
        )
        .unwrap();
        stage_runtime_server_url(&index, Some("ws://127.0.0.1:1234")).unwrap();
        let html = std::fs::read_to_string(&index).unwrap();
        let at = html.find("IDEALYST_RUNTIME_SERVER_URL").expect("injected");
        assert!(at < html.find("</head>").unwrap(), "{html}");
        assert!(at < html.find("type=\"module\"").unwrap(), "{html}");
    }

    /// `None` is a no-op, so every non-wire build path — including
    /// every `idealyst build` — is byte-unchanged.
    #[test]
    fn no_runtime_server_url_leaves_the_index_alone() {
        let dir = tempfile::tempdir().unwrap();
        let index = dir.path().join("index.html");
        let original = "<html><head></head><body></body></html>";
        std::fs::write(&index, original).unwrap();
        stage_runtime_server_url(&index, None).unwrap();
        assert_eq!(std::fs::read_to_string(&index).unwrap(), original);
    }

    /// A deploy bundle must never carry a dev machine's relay port —
    /// the injection is opt-in via `robot_relay_url`, and every
    /// `idealyst build` path leaves it `None`.
    #[test]
    fn plain_staged_index_carries_no_relay_global() {
        let tmp = tempfile::tempdir().unwrap();
        let index = tmp.path().join("index.html");
        let original = "<html><head><title>App</title></head><body></body></html>";
        fs::write(&index, original).unwrap();

        // Drive the REAL gate `build()` calls. Asserting on a file we
        // just wrote and never handed to production code would pass just
        // as happily against an unconditional injection.
        stage_robot_relay_url(&index, None).unwrap();

        let html = fs::read_to_string(&index).unwrap();
        assert_eq!(html, original, "a None relay must leave the staged index byte-identical");
        assert!(!html.contains("IDEALYST_ROBOT_RELAY_URL"));

        // And the same gate with Some(..) does inject — otherwise this
        // test would also pass against a function that never writes.
        stage_robot_relay_url(&index, Some("ws://127.0.0.1:44885")).unwrap();
        assert!(fs::read_to_string(&index).unwrap().contains("IDEALYST_ROBOT_RELAY_URL"));
    }
}

#[cfg(test)]
mod name_section_tests {
    use super::*;

    fn custom(name: &str, data: &[u8]) -> Vec<u8> {
        let mut body = vec![name.len() as u8];
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(data);
        let mut out = vec![0u8, body.len() as u8];
        out.extend(body);
        out
    }

    /// A module carrying a `name` section (module-name subsection), a
    /// DWARF section and a `producers` section that must survive.
    fn module_with_names() -> Vec<u8> {
        let mut m = b"\0asm\x01\0\0\0".to_vec();
        m.extend(custom("producers", b"\x00"));
        m.extend(custom("name", &[0, 4, 3, b'a', b'p', b'p']));
        m.extend(custom(".debug_line", &[1, 2, 3, 4]));
        m
    }

    fn customs(wasm: &[u8]) -> Vec<String> {
        wasmparser::Parser::new(0)
            .parse_all(wasm)
            .filter_map(|p| match p.unwrap() {
                wasmparser::Payload::CustomSection(c) => Some(c.name().to_string()),
                _ => None,
            })
            .collect()
    }

    /// The `idealyst dev` default session (hot-patch tier armed) keeps its
    /// names at EVERY debug level: the tier pairs base and patch functions
    /// by name, and a base without them links no patch at all.
    #[test]
    fn regression_a_hot_patch_base_always_keeps_its_name_section() {
        for level in [DebugInfo::LineTables, DebugInfo::Full, DebugInfo::None] {
            assert!(!strips_name_section(false, true, level), "{level:?}");
        }
    }

    #[test]
    fn only_a_dev_build_without_debug_info_or_hot_patch_drops_names() {
        assert!(strips_name_section(false, false, DebugInfo::None));
        assert!(!strips_name_section(false, false, DebugInfo::LineTables));
        assert!(!strips_name_section(false, false, DebugInfo::Full));
        // Release keeps it for wasm-split; wasm-opt drops it afterwards.
        assert!(!strips_name_section(true, false, DebugInfo::None));
    }

    #[test]
    fn the_pkg_pass_drops_names_and_dwarf_from_every_module_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let pkg = dir.path();
        let wasm = module_with_names();
        fs::write(pkg.join("app_bg.wasm"), &wasm).unwrap();
        fs::write(pkg.join("chunk_0_split.wasm"), &wasm).unwrap();
        fs::write(pkg.join("app.js"), "// not a module").unwrap();

        let removed = strip_pkg_name_sections(&dev_events::Reporter::default(), pkg).unwrap();

        for file in ["app_bg.wasm", "chunk_0_split.wasm"] {
            let out = fs::read(pkg.join(file)).unwrap();
            assert_eq!(customs(&out), vec!["producers".to_string()], "{file}");
            wasmparser::Validator::new().validate_all(&out).unwrap();
        }
        assert_eq!(removed, 2 * (wasm.len() as u64 - (8 + custom("producers", b"\x00").len()) as u64));
        assert_eq!(fs::read_to_string(pkg.join("app.js")).unwrap(), "// not a module");
    }
}

#[cfg(test)]
mod wasm_bindgen_flag_tests {
    use super::wasm_bindgen_flags;

    /// Regression: the no-split path dropped `--keep-lld-exports` along
    /// with the splitter-only flags, and wasm-bindgen's gc then removed
    /// the `__indirect_function_table` export that `cargo_build_wasm` had
    /// asked LLD for on that very path. The inline lazy loader calls
    /// through that table, so every `#[component(lazy)]` in a dev
    /// session sat on its loading UI forever.
    #[test]
    fn regression_no_split_keeps_the_lld_exports_the_inline_loader_calls_through() {
        assert!(
            wasm_bindgen_flags(false, false).contains(&"--keep-lld-exports"),
            "without this the function table never reaches JS"
        );
    }

    /// And ONLY that one: `--no-demangle` serves the splitter's symbol
    /// matching, `--keep-debug` serves nothing, and a non-splitting build
    /// wants bindgen's debug strip and demangled stack traces.
    #[test]
    fn no_split_does_not_carry_the_splitter_only_flags() {
        let flags = wasm_bindgen_flags(false, false);
        assert!(!flags.contains(&"--keep-debug"), "{flags:?}");
        assert!(!flags.contains(&"--no-demangle"), "{flags:?}");
    }

    /// The splitting path needs both; losing either silently degrades to
    /// "everything stays in main" with empty chunks.
    #[test]
    fn split_carries_the_lld_exports_and_mangled_names() {
        let flags = wasm_bindgen_flags(true, false);
        for f in ["--keep-lld-exports", "--no-demangle"] {
            assert!(flags.contains(&f), "missing {f} in {flags:?}");
        }
    }

    /// Regression: the split path passed `--keep-debug`, which carries
    /// DWARF through wasm-bindgen (and turns on walrus's per-instruction
    /// offset tracking) only for the neutralize pass to drop it. On
    /// CrewForge: wasm-bindgen 2.9 GB / 7.7 s with it, 2.1 GB / 1.5 s
    /// without, and the `name`, `linking` and `reloc.*` sections the
    /// splitter reads come through either way.
    #[test]
    fn regression_split_does_not_carry_dwarf_through_bindgen() {
        assert!(!wasm_bindgen_flags(true, false).contains(&"--keep-debug"));
    }

    /// A hot-patch base keeps its names mangled — its jump table pairs
    /// them with the patch's — and the table exported.
    #[test]
    fn hot_patch_keeps_its_own_flags() {
        let flags = wasm_bindgen_flags(false, true);
        for f in ["--keep-lld-exports", "--no-demangle"] {
            assert!(flags.contains(&f), "missing {f} in {flags:?}");
        }
    }

    /// Regression: the hot-patch base passed `--keep-debug` though base
    /// prep had already dropped the DWARF, costing wasm-bindgen 6 s on
    /// CrewForge (11.7 s vs 5.7 s) for byte-identical output.
    #[test]
    fn regression_hot_patch_does_not_ask_bindgen_to_keep_dwarf() {
        assert!(!wasm_bindgen_flags(false, true).contains(&"--keep-debug"));
    }
}

#[cfg(test)]
mod wasm_link_args_tests {
    use super::*;

    fn has(args: &[String], flag: &str) -> bool {
        args.iter().any(|a| a == &format!("link-args={flag}"))
    }

    /// A shipped bundle must not carry the patch scaffolding. The tell
    /// is `--no-gc-sections`: it keeps every function rustc emitted, which is right for a base a patch links against and
    /// wrong for anything a browser downloads.
    #[test]
    fn a_normal_build_carries_no_hot_patch_flags() {
        for split in [true, false] {
            let args = wasm_link_args(split, false);
            for flag in [
                "--no-gc-sections",
                "--growable-table",
                "--export-memory",
                "--export=__stack_pointer",
            ] {
                assert!(
                    !has(&args, flag),
                    "a normal build asked for {flag}: {args:?}"
                );
            }
        }
    }

    /// What a patchable base needs, and why each is there. Together they
    /// keep rustc's output whole through the link, expose the memory and
    /// table the patch imports, and leave the table growable so
    /// `apply_patch` can make room for the patch's own functions.
    #[test]
    fn a_hot_patch_base_keeps_its_functions_and_can_grow_its_table() {
        let args = wasm_link_args(false, true);
        for flag in [
            "--no-gc-sections",
            "--export-table",
            "--export-memory",
            "--growable-table",
            "--emit-relocs",
            "--export=__stack_pointer",
            "--export=__heap_base",
            "--export=__data_end",
        ] {
            assert!(has(&args, flag), "missing {flag}: {args:?}");
        }
    }

    /// `--export-dynamic` looks like the way to make a patch's imports
    /// resolve and is not: it takes the module from ~70 exports to
    /// ~1700 and still exports no `__*_hot_impl`, because a private Rust
    /// `fn` has internal linkage and is not a dynamic symbol. Rooting
    /// functions in the element table is what actually works, and that
    /// is `hotpatch_base`'s job, not the linker's.
    #[test]
    fn a_hot_patch_base_does_not_bother_with_export_dynamic() {
        for split in [true, false] {
            let args = wasm_link_args(split, true);
            assert!(
                !args.iter().any(|a| a.contains("export-dynamic")),
                "{args:?}"
            );
        }
    }

    /// `-Clink-dead-code` is the obvious companion flag — keep the
    /// monomorphizations a patch might call — and it PANICS wasm-bindgen
    /// 0.2.128 in its descriptor interpreter, at descriptor.rs:324
    /// "index out of bounds: the len is 0 but the index is 0". Measured
    /// both with and without `--export-dynamic`; the flag alone does it.
    /// See `docs/hot-reload.md`.
    #[test]
    fn regression_a_hot_patch_base_never_asks_for_link_dead_code() {
        for split in [true, false] {
            let args = wasm_link_args(split, true);
            assert!(
                !args.iter().any(|a| a.contains("link-dead-code")),
                "link-dead-code panics wasm-bindgen 0.2.128: {args:?}"
            );
        }
    }

    /// Splitting still gets its relocation records, and the hot-patch
    /// set asks for them too — so the flag must appear once, not twice.
    /// A duplicated `-C link-args` is accepted by rustc but makes the
    /// arg list impossible to diff against a log.
    #[test]
    fn splitting_and_hot_patching_do_not_displace_or_duplicate_each_other() {
        let args = wasm_link_args(true, true);
        assert_eq!(
            args.iter().filter(|a| *a == "link-args=--emit-relocs").count(),
            1,
            "{args:?}"
        );
        assert!(has(&args, "--no-gc-sections"), "{args:?}");
    }
}

#[cfg(test)]
mod parallel_stage_tests {
    use super::*;
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    };

    fn files(tag: &str, sizes: &[usize]) -> Vec<PathBuf> {
        let dir = std::env::temp_dir().join(format!("idealyst-parallel-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        sizes
            .iter()
            .enumerate()
            .map(|(i, size)| {
                let path = dir.join(format!("f{i}.wasm"));
                fs::write(&path, vec![0u8; *size]).unwrap();
                path
            })
            .collect()
    }

    /// The largest file bounds the stage (CrewForge's main module: ~4 s
    /// of wasm-opt, 12 s of brotli, against a second or two for any chunk),
    /// so it starts first. With one job the order is exactly by size.
    #[test]
    fn runs_every_file_once_largest_first() {
        let paths = files("order", &[10, 300, 20, 200]);
        let seen = Mutex::new(Vec::new());
        in_parallel_largest_first(paths, 1, |p| {
            seen.lock().unwrap().push(fs::metadata(&p).unwrap().len());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen.into_inner().unwrap(), vec![300, 200, 20, 10]);
    }

    /// The bound is what keeps memory flat: each wasm-opt or q11 brotli
    /// stream holds its own state, so `jobs` of them must be the most alive.
    #[test]
    fn never_runs_more_than_jobs_at_once() {
        let paths = files("bound", &[1; 12]);
        let (live, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        in_parallel_largest_first(paths, 3, |_| {
            let now = live.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(10));
            live.fetch_sub(1, Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
        let most = most.into_inner();
        assert!(most <= 3, "{most} ran at once with 3 jobs");
    }

    /// A failed wasm-opt fails the build rather than shipping the
    /// unoptimized file.
    #[test]
    fn an_error_fails_the_stage() {
        let paths = files("error", &[5, 6, 7]);
        let err = in_parallel_largest_first(paths, 2, |p| {
            if fs::metadata(&p).unwrap().len() == 6 {
                anyhow::bail!("wasm-opt failed on {}", p.display());
            }
            Ok(())
        })
        .unwrap_err();
        assert!(err.to_string().contains("wasm-opt failed"), "{err}");
    }
}

#[cfg(test)]
mod wasm_bindgen_preflight_tests {
    use super::*;

    /// Regression (#3604): the machine has one `wasm-bindgen` on PATH while
    /// each project locks its own version, so a mismatch used to demand
    /// `cargo install -f`, which broke every other project. A mismatch now
    /// resolves to a per-version cached CLI (installed on first use).
    #[test]
    fn regression_a_mismatched_wasm_bindgen_cli_resolves_to_a_per_version_cache() {
        assert_eq!(bindgen_cli_plan(Some("0.2.129"), Some("0.2.125"), false), BindgenCliPlan::Install);
        assert_eq!(bindgen_cli_plan(Some("0.2.129"), None, false), BindgenCliPlan::Install);
        assert_eq!(bindgen_cli_plan(Some("0.2.129"), Some("0.2.125"), true), BindgenCliPlan::UseCached);
        // The PATH CLI wins when it already matches: nothing is installed.
        assert_eq!(bindgen_cli_plan(Some("0.2.129"), Some("0.2.129"), false), BindgenCliPlan::UsePath);
        assert_eq!(bindgen_cli_plan(Some("0.2.129"), Some("0.2.129"), true), BindgenCliPlan::UsePath);
    }

    #[test]
    fn own_mode_needs_no_cli() {
        assert_eq!(bindgen_cli_plan(None, None, false), BindgenCliPlan::NotNeeded);
        assert_eq!(bindgen_cli_plan(None, Some("0.2.1"), true), BindgenCliPlan::NotNeeded);
    }

    #[test]
    fn each_version_gets_its_own_cache_root() {
        let home = Path::new("/h");
        let a = bindgen_cache_root_in(home, "0.2.126");
        let b = bindgen_cache_root_in(home, "0.2.130");
        assert_ne!(a, b);
        assert_eq!(a, Path::new("/h/.idealyst/tools/wasm-bindgen/0.2.126"));
        assert!(bindgen_cache_binary(&a).starts_with(&a));
        assert!(bindgen_cache_binary(&a).ends_with(if cfg!(windows) { "bin/wasm-bindgen.exe" } else { "bin/wasm-bindgen" })
            || cfg!(windows));
    }

    #[test]
    fn the_manual_hint_names_the_version_and_a_private_root() {
        let hint = bindgen_manual_install_hint("0.2.129", Some("0.2.125"), "offline");
        assert!(hint.contains("0.2.129") && hint.contains("0.2.125") && hint.contains("offline"), "{hint}");
        assert!(hint.contains("--root"), "{hint}");
        assert!(!hint.contains("cargo install -f"), "{hint}");
    }

    /// The bindgen step runs the CLI the preflight chose, else PATH's.
    #[test]
    fn the_bindgen_step_runs_the_chosen_cli() {
        set_bindgen_cli(Some(PathBuf::from("/c/bin/wasm-bindgen")));
        assert_eq!(bindgen_program(), std::ffi::OsString::from("/c/bin/wasm-bindgen"));
        set_bindgen_cli(None);
        assert_eq!(bindgen_program(), std::ffi::OsString::from("wasm-bindgen"));
    }

    #[test]
    fn versions_parse_from_cargo_tree_and_the_cli() {
        assert_eq!(locked_wasm_bindgen("wasm-bindgen v0.2.128\n").as_deref(), Some("0.2.128"));
        assert_eq!(
            locked_wasm_bindgen("wasm-bindgen v0.2.128 (registry `crates-io`)\n").as_deref(),
            Some("0.2.128")
        );
        assert_eq!(installed_wasm_bindgen("wasm-bindgen 0.2.125\n").as_deref(), Some("0.2.125"));
        assert_eq!(installed_wasm_bindgen("something else"), None);
    }
}
