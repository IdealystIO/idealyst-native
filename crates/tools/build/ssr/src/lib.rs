//! SSR build orchestration for `idealyst dev --ssr` (and `--static`).
//!
//! Mirror of `crates/tools/build/web`, `ios`, `android`, `macos`: the
//! user's app crate stays platform-agnostic — it exposes
//! `pub fn app() -> Element` plus the one registration hook every target
//! calls, `pub fn register_scene_extensions<H: AllCaps + 'static>(&mut
//! Registry<H>)`, which the wrapper invokes per request with the fresh
//! `Registry<SsrBackend>` to install SDK payload handlers. Each SDK's
//! `register` picks its served-document handler itself (it reads
//! `HostOutput::Document` off the SSR backend), so the app writes no SSR
//! variant. Everything else lives in this generated wrapper.
//!
//! An app that still exports the older `register_ssr_scene_handlers`
//! keeps it for one release: the wrapper calls it instead when
//! `build_ios::app_hooks::exports_hook` finds it in the app's lib root
//! (a top-level `pub fn` or `pub use … as` of that name; see that module).
//! The app's `ssr` feature is enabled only when the app declares one.
//!
//! `build()` generates an ephemeral `bin` crate at:
//!
//! ```text
//! <workspace>/target/idealyst/<project>/ssr/wrapper/
//! ```
//!
//! whose `src/main.rs` serves the user's `app`. Two modes, picked at
//! run time via CLI args (so one binary serves both):
//!
//! - **default (hydrate)** — emits `<script>import init from "<bundle>"</script>`
//!   so the live web bundle (`dist/web/pkg/<lib>.js`) boots and adopts
//!   the SSR DOM. Requires `idealyst build --web` to have staged the
//!   bundle alongside.
//! - **`--static`** — no `<script>`, no hydration. Pure server-render
//!   for SEO / unfurls / static preview.
//!
//! The wrapper renders through `backend_ssr::newcore::{export_site,
//! serve}` — a fresh `World` per page — with the user's
//! `register_scene_extensions` as the registration seam.
//!
//! **Premint builds** (`BuildOptions::premint`): the wrapper compiles
//! with the same `--cfg idealyst_premint*` posture as the wasm bundle
//! (so both sides stamp identical `iy-*` classes during hydration),
//! bakes `const PREMINT: bool = true`, resolves the staged
//! `premint.css`, links it from every document, and arms the
//! minted-class guard per render. Premint builds get an isolated
//! `target-premint/` dir — the RUSTFLAGS change would otherwise
//! invalidate the project's shared native cache in both directions.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result};
use build_ios::{parse_manifest, FrameworkSource, Manifest};

#[derive(Clone, Debug)]
pub struct BuildOptions {
    /// Build in release mode. Default: debug (fast incremental).
    pub release: bool,
    /// Where the wrapper Cargo.toml should source framework crates
    /// from. The CLI constructs this with `FrameworkSource::detect`
    /// before invoking `build()`.
    pub source: FrameworkSource,
    /// Cargo features to enable on the user crate (in addition to the
    /// always-on `ssr` feature). Typically empty; reserved for future
    /// dev-mode flags.
    pub user_features: Vec<String>,
    /// Compile the server with `--cfg idealyst_premint` — REQUIRED
    /// whenever the paired wasm bundle is a premint build, so the server
    /// stamps the same deterministic `iy-*` classes the hydrating client
    /// stamps (the `IntoStyleProp` premint fast path is cfg-gated).
    /// Mismatched postures diverge in hydration styles.
    pub premint: bool,
    /// Also set `--cfg idealyst_premint_only` (engine + rule closures
    /// compiled out; non-premintable styles panic, same clean-app
    /// contract as the client).
    pub premint_only: bool,
    /// Also set `--cfg idealyst_premint_report` (per-attach fall-through
    /// logging; serve mode re-warns per request since each renders on a
    /// fresh thread — dev-only diagnostics).
    pub premint_report: bool,
}

#[derive(Debug)]
pub struct BuildArtifact {
    /// Path to the built SSR binary. The CLI spawns this with
    /// `--addr <addr>` and optionally `--static`.
    pub binary: PathBuf,
    /// Path to the generated wrapper crate. Useful for debugging.
    pub wrapper_dir: PathBuf,
}

/// Build the user's project at `project_dir` as a native SSR server
/// binary. Returns the path to the produced binary; spawn it with
/// `<binary> --addr <host:port> [--static] [--static-dir <path>]
/// [--bundle <url>]`.
pub fn build(project_dir: &Path, opts: BuildOptions) -> Result<BuildArtifact> {
    let project_dir = fs::canonicalize(project_dir)
        .with_context(|| format!("resolve project dir {}", project_dir.display()))?;
    let manifest = parse_manifest(&project_dir)?;

    let wrapper_dir = opts
        .source
        .wrapper_root(&project_dir)
        .join(&manifest.name)
        .join("ssr/wrapper");
    build_ios::retention::prepare(&wrapper_dir)?;
    generate_wrapper(&wrapper_dir, &project_dir, &opts.source, &manifest, opts.premint)?;

    cargo_build(&wrapper_dir, &opts)?;

    let profile = if opts.release { "release" } else { "debug" };
    let bin_name = binary_name(&manifest.name);
    let binary = ssr_target_dir(&wrapper_dir, opts.premint).join(profile).join(&bin_name);

    if !binary.is_file() {
        anyhow::bail!(
            "cargo build reported success but the SSR binary was not produced at {}",
            binary.display(),
        );
    }

    Ok(BuildArtifact { binary, wrapper_dir })
}

/// Wrapper binary name. Suffixed with `-ssr` so it coexists with the
/// other per-target binaries the CLI generates (`<name>-macos`, etc.).
fn binary_name(project_name: &str) -> String {
    format!("{project_name}-ssr")
}

/// The registration closure the wrapper passes to `export_site` / `serve`:
/// the app's one hook, `register_scene_extensions`, unless the app still
/// exports the legacy `register_ssr_scene_handlers` (detected in its lib
/// root by `build_ios::app_hooks::exports_hook`), which wins for one
/// release so an app mid-migration keeps rendering exactly as before.
pub fn registration_call(project_dir: &Path, lib: &str) -> String {
    use build_ios::app_hooks::{exports_hook, LEGACY_SSR_HOOK, ONE_HOOK};
    let hook = if exports_hook(project_dir, LEGACY_SSR_HOOK) { LEGACY_SSR_HOOK } else { ONE_HOOK };
    format!("|r| {lib}::{hook}(r)")
}

/// Materialize the wrapper crate at `wrapper_dir`. Idempotent —
/// overwrites whatever was there.
///
/// The generated binary renders through
/// `backend_ssr::newcore::{export_site, serve}` with the user's
/// `register_scene_extensions` as the scene-registry seam (or its legacy
/// `register_ssr_scene_handlers`, when it still exports one — see
/// [`registration_call`]).
pub fn generate_wrapper(
    wrapper_dir: &Path,
    project_dir: &Path,
    source: &FrameworkSource,
    manifest: &Manifest,
    premint: bool,
) -> Result<()> {
    fs::create_dir_all(wrapper_dir.join("src"))
        .with_context(|| format!("create {}", wrapper_dir.display()))?;

    let bin_name = binary_name(&manifest.name);
    let bssr_dep = source.dep("crates/backend/ssr", &["serve"]);

    // Bake the favicon `<link>` snippet into the wrapper. Empty
    // string when the project has no `[icon]` block — the wrapper
    // still compiles and serves; `extra_head` injection just no-ops
    // for an empty value (see `render_document` in backend-ssr).
    // `{:?}` on a string produces a Rust-quoted literal with `"` and
    // `\` properly escaped — safe to embed inside the outer
    // `format!` without any further escaping work here.
    let extra_head_snippet = match icon_gen::load_config_from_manifest(project_dir)? {
        Some(_) => icon_gen::web_icon_link_tags(),
        None => String::new(),
    };
    let extra_head_literal = format!("{extra_head_snippet:?}");
    // The project's own `index.html`, baked whole: the wrapper hands its
    // `<head>` to `backend_ssr::install_app_head`, which carries it into
    // every page (de-duplicated against what the document writer owns;
    // see `DocumentOptions::app_head`). A project with none gets the default
    // `index.html` that dev and the client build serve it, from the same
    // generator, so its pages keep that head's body background and font.
    let index_html = match fs::read_to_string(project_dir.join("index.html")) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            build_web::default_index_html(&manifest.app.name, &manifest.lib_name)
        }
        Err(e) => return Err(e).with_context(|| format!("read {}", project_dir.join("index.html").display())),
    };
    let index_html_literal = format!("{index_html:?}");
    // `[package.metadata.idealyst.app.web].preload_fonts`, baked as a
    // `&[&str]` literal (`{:?}` quotes and escapes each path).
    let preload_fonts_literal = format!("&{:?}", manifest.app.web.preload_fonts);

    // User-crate dep line: the app's own defaults, plus `ssr` when the app
    // declares it (it gates a legacy hook, or the app's own SSR-only code).
    // A one-hook app needs no `ssr` feature, and naming a feature the app
    // lacks is a hard cargo error.
    let user_features = if build_ios::app_hooks::declares_feature(project_dir, "ssr") {
        ", features = [\"ssr\"]"
    } else {
        ""
    };
    let user_dep = format!(
        "{user_name} = {{ path = \"{user_path}\"{user_features} }}",
        user_name = manifest.name,
        user_path = project_dir.display(),
    );

    let cargo_toml = format!(
        r#"# GENERATED by `idealyst dev --ssr` / `--static`. Do not edit —
# rewritten every build. Run `idealyst scaffold ssr` to materialize an
# editable copy of this wrapper into your repo (once that command lands).

[workspace]

[package]
name = "{bin_name}"
version = "0.0.1"
edition = "2021"

[[bin]]
name = "{bin_name}"
path = "src/main.rs"

[dependencies]
# `serve` feature pulls in the `tiny_http` runtime. The CLI is the
# only caller of build-ssr today; this dep is always wanted.
backend-ssr = {bssr_dep}
# User crate, with its `ssr` feature when it declares one. The wrapper
# calls its `register_scene_extensions` hook with the SSR registry.
{user_dep}
{patch_block}
"#,
        bin_name = bin_name,
        bssr_dep = bssr_dep,
        user_dep = user_dep,
        patch_block = source.patch_block(),
    );

    // Render entries + registration seam.
    let entry_imports = "use backend_ssr::newcore::{export_site, serve};\n\
                         use backend_ssr::{ExportOptions, ServeConfig};";
    let register_arg = registration_call(project_dir, &manifest.lib_name);

    let main_rs = format!(
        r##"//! GENERATED by `idealyst dev --ssr` / `--static` / `idealyst build --ssg`.
//! Three modes selected at run time:
//!
//! - default — runtime HTTP server. Hydration: emits the boot
//!   `<script>` so the live web bundle adopts the server DOM.
//! - `--static` (with no `--export`) — runtime HTTP server, no
//!   `<script>`; pure server-render.
//! - `--export <dir>` — one-shot SSG. Crawls every literal route in
//!   the app's navigator hierarchy and writes `<dir>/<path>/index.html`
//!   per page (`backend_ssr::newcore::export_site`, the same call a
//!   hand-written SSR bin makes). Pair with `--static`
//!   to suppress the boot script for a pure-static deploy.

{entry_imports}
use std::path::PathBuf;

/// Favicon `<link>` tag block baked in at wrapper-generation time from
/// `[package.metadata.idealyst.app.icon]`. Empty string when the
/// project has no icon block — the framework's `render_document`
/// no-ops on empty so an unconfigured project still serves clean
/// HTML.
const EXTRA_HEAD: &str = {extra_head_literal};

/// The project's `index.html` at wrapper-generation time, or the default
/// one dev serves when it has none. Its `<head>` is installed as every page's app head, so an
/// exported or server-rendered page keeps the styles, meta and link tags
/// the dev document has.
const INDEX_HTML: &str = {index_html_literal};

/// Baked at wrapper-generation time: whether the paired wasm bundle is a
/// premint build. When true this binary was ALSO compiled with
/// `--cfg idealyst_premint*`, so it stamps the same `iy-*` classes the
/// hydrating client stamps — and it must link `premint.css` from every
/// document and arm the minted-class guard, below.
const PREMINT: bool = {premint};

/// `[package.metadata.idealyst.app.web].preload_fonts`, baked at
/// wrapper-generation time. When the app lists any, every page preloads
/// exactly these, as the web bundle's `index.html` does; empty keeps
/// backend-ssr's default of preloading every font a page links.
const PRELOAD_FONTS: &[&str] = {preload_fonts_literal};

fn main() {{
    let app_head = backend_ssr::head_inner(INDEX_HTML);
    if !app_head.trim().is_empty() {{
        backend_ssr::install_app_head(app_head.to_string());
    }}
    if !PRELOAD_FONTS.is_empty() {{
        backend_ssr::install_preload_fonts(PRELOAD_FONTS.iter().map(|p| p.to_string()).collect());
    }}
    // Defaults match `idealyst dev`'s out-of-the-box ports + bundle path.
    let mut addr = "127.0.0.1:8081".to_string();
    let mut static_only = false;
    let mut bundle_module: Option<String> = Some("/pkg/{lib}.js".to_string());
    let mut bundle_overridden = false;
    let mut static_dir: Option<PathBuf> = None;
    let mut export_dir: Option<PathBuf> = None;

    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < argv.len() {{
        let arg = argv[i].as_str();
        match arg {{
            "--static" | "static" => {{
                static_only = true;
            }}
            "--addr" if i + 1 < argv.len() => {{
                addr = argv[i + 1].clone();
                i += 1;
            }}
            "--bundle" if i + 1 < argv.len() => {{
                bundle_module = Some(argv[i + 1].clone());
                bundle_overridden = true;
                i += 1;
            }}
            "--static-dir" if i + 1 < argv.len() => {{
                static_dir = Some(PathBuf::from(&argv[i + 1]));
                i += 1;
            }}
            "--export" if i + 1 < argv.len() => {{
                export_dir = Some(PathBuf::from(&argv[i + 1]));
                i += 1;
            }}
            other if !other.starts_with('-') && other.contains(':') => {{
                // bare `host:port` positional, matches the website
                // example's serve CLI.
                addr = other.to_string();
            }}
            _ => {{}}
        }}
        i += 1;
    }}

    // `idealyst build --web` content-addresses the staged bundle
    // (`pkg/<lib>.<hash>.js` — cache busting), so the unhashed default
    // above would 404 against a production `--static-dir`. Resolve the
    // fingerprinted entry from the served dir unless the caller pinned
    // one with `--bundle`. A dev-shaped pkg (plain names) resolves to
    // `None` and the default stands.
    if !bundle_overridden {{
        if let Some(dir) = static_dir.as_deref() {{
            if let Some(found) = backend_ssr::resolve_bundle_module(dir, "{lib}") {{
                bundle_module = Some(found);
            }}
        }}
    }}

    // Premint builds: resolve the staged `premint.css` (export mode from
    // the export dir, serve mode from `--static-dir` — both hold the
    // web build's `pkg/`), arm the process-wide minted-class guard from
    // its scanned classes, and thread the link into every document.
    let mut premint_css: Option<backend_ssr::PremintCss> = None;
    if PREMINT {{
        let root = export_dir.clone().or_else(|| static_dir.clone());
        match root.as_deref().and_then(backend_ssr::resolve_premint_css) {{
            Some(css) => {{
                backend_ssr::install_premint_classes(css.classes.clone());
                premint_css = Some(css);
            }}
            None => eprintln!(
                "[ssr] warning: premint build but no premint.css was found \
                 under the export/static dir's pkg/ — rendered pages will \
                 link no stylesheet and preminted classes will have no CSS. \
                 Run `idealyst build --web` with the same premint flags first."
            ),
        }}
    }}

    if let Some(out) = export_dir {{
        // SSG mode: one-shot crawl + write. No HTTP server.
        if static_only {{
            bundle_module = None;
        }}
        let static_pages = bundle_module.is_none();
        let report = export_site(
            &out,
            &ExportOptions {{
                bundle_module,
                extra_head: Some(EXTRA_HEAD.to_string()),
                premint_css,
            }},
            {register_arg},
            {lib}::app,
        )
        .expect("write the SSG export");
        println!(
            "SSG: wrote {{n}} page(s){{mode}}",
            n = report.written.len(),
            mode = if static_pages {{ " (static, no script)" }} else {{ " (hydration mode)" }},
        );
        for w in &report.written {{
            println!("  {{}}", w.display());
        }}
        if !report.skipped_parameterized.is_empty() {{
            eprintln!(
                "SSG: skipped {{}} parameterized route(s) (need explicit param values):",
                report.skipped_parameterized.len(),
            );
            for p in &report.skipped_parameterized {{
                eprintln!("  {{}}", p);
            }}
        }}
        return;
    }}

    if static_only {{
        bundle_module = None;
        println!("SSR (static, no hydration) on http://{{addr}}");
    }} else {{
        println!("SSR + hydration on http://{{addr}}");
    }}

    serve(
        &addr,
        ServeConfig {{
            bundle_module,
            static_dir,
            extra_head: Some(EXTRA_HEAD.to_string()),
            premint_css,
        }},
        {register_arg},
        {lib}::app,
    )
    .expect("SSR server failed to start");
}}
"##,
        lib = manifest.lib_name,
        extra_head_literal = extra_head_literal,
        index_html_literal = index_html_literal,
        preload_fonts_literal = preload_fonts_literal,
        entry_imports = entry_imports,
        register_arg = register_arg,
        premint = premint,
    );

    write_target_config(wrapper_dir, premint)?;
    // The app workspace's debug-info and incremental settings: a wrapper is
    // its own workspace, so cargo reads no `[profile]` but this manifest's.
    let cargo_toml = build_ios::with_app_profiles(&cargo_toml, wrapper_dir, project_dir);
    build_ios::write_if_changed(&wrapper_dir.join("Cargo.toml"), &cargo_toml)?;
    build_ios::write_if_changed(&wrapper_dir.join("src/main.rs"), &main_rs)?;
    // Build exactly the versions the app locked (re-seeded whenever the
    // app's lock changes) — safe because the target dir is private. See
    // `build_ios::seed_wrapper_lockfile`.
    build_ios::seed_wrapper_lockfile(wrapper_dir, project_dir)?;
    Ok(())
}

/// Where the SSR wrapper builds — PRIVATE to the wrapper in both modes
/// (`build_ios::wrapper_target_dir`), and a separate dir per premint
/// posture:
///
/// - Non-premint: `<wrapper>/target`.
/// - Premint: `<wrapper>/target-premint`. The premint build injects
///   `--cfg idealyst_premint*` RUSTFLAGS and cargo fingerprints every unit
///   on RUSTFLAGS, so one dir for both would rebuild the whole native graph
///   on every flip. Kept apart, each caches across its own builds.
///
/// Never the project's shared `target/`: that rules out a lock seeded
/// from the app's and the post-build prune (see
/// `build_ios::wrapper_target_dir`).
pub fn ssr_target_dir(wrapper_dir: &Path, premint: bool) -> PathBuf {
    if premint {
        wrapper_dir.join("target-premint")
    } else {
        build_ios::wrapper_target_dir(wrapper_dir)
    }
}

/// The wrapper's `.cargo/config.toml` — always WRITTEN, since the wrapper
/// dir persists across builds and a stale config from the other premint
/// posture must not survive a flip.
fn write_target_config(dir: &Path, premint: bool) -> Result<()> {
    let config = build_ios::private_target_config("idealyst dev --ssr", &ssr_target_dir(dir, premint));
    fs::create_dir_all(dir.join(".cargo"))?;
    build_ios::write_if_changed(&dir.join(".cargo/config.toml"), &config)?;
    Ok(())
}

/// The `--cfg` RUSTFLAGS a premint server build injects — a pure fn so
/// the template tests can pin it. Mirrors `build-web`'s wasm-side
/// injection (same cfgs, same premint ⊇ premint_only/report implication
/// handled by the caller setting `premint` for any of the three).
fn premint_rustflags(premint: bool, premint_only: bool, premint_report: bool) -> Vec<String> {
    let mut flags = Vec::new();
    if premint {
        flags.push("--cfg".to_string());
        flags.push("idealyst_premint".to_string());
    }
    if premint_report {
        flags.push("--cfg".to_string());
        flags.push("idealyst_premint_report".to_string());
    }
    if premint_only {
        flags.push("--cfg".to_string());
        flags.push("idealyst_premint_only".to_string());
    }
    flags
}

fn cargo_build(wrapper_dir: &Path, opts: &BuildOptions) -> Result<()> {
    let release = opts.release;
    let user_features = &opts.user_features;
    let mut cmd = Command::new("cargo");
    cmd.args(["build"]);
    if release {
        cmd.arg("--release");
    }
    // Premint cfgs ride CARGO_ENCODED_RUSTFLAGS exactly as the wasm
    // build's do (build-web `cargo_build_wasm`), seeded from any
    // caller-provided flags so we extend rather than clobber.
    let cfgs = premint_rustflags(opts.premint, opts.premint_only, opts.premint_report);
    if !cfgs.is_empty() {
        let mut flags: Vec<String> = match std::env::var("CARGO_ENCODED_RUSTFLAGS") {
            Ok(v) if !v.is_empty() => v.split('\x1f').map(str::to_string).collect(),
            _ => match std::env::var("RUSTFLAGS") {
                Ok(v) if !v.is_empty() => v.split_whitespace().map(str::to_string).collect(),
                _ => Vec::new(),
            },
        };
        flags.extend(cfgs);
        cmd.env("CARGO_ENCODED_RUSTFLAGS", flags.join("\x1f"));
    }
    // User features are forwarded to the wrapper's user-crate dep, NOT
    // applied at the wrapper-crate level (the wrapper itself has no
    // [features]). cargo's `--features` looks them up on the root
    // package by default — for now we treat the wrapper as the root
    // and rely on the always-on `ssr` feature in the dep declaration.
    // If user_features are passed they're appended for the cargo build,
    // which works for transitive feature paths like
    // `user-crate/some-feat`.
    if !user_features.is_empty() {
        cmd.arg("--features").arg(user_features.join(","));
    }
    eprintln!(
        "[build-ssr] cargo build{} (in {})",
        if release { " --release" } else { "" },
        wrapper_dir.display(),
    );
    let target_dir = ssr_target_dir(wrapper_dir, opts.premint);
    let spec = build_ios::target_gc::BuildSpec::wrapper(&target_dir, None, release, user_features);
    build_ios::build_wrapper("build-ssr", wrapper_dir, &mut cmd, &spec)?;
    Ok(())
}

#[cfg(test)]
mod wrapper_template_tests {
    //! Shape regression for the generated SSR wrapper. The wrapper is
    //! ephemeral generated source, so drift is invisible until a user
    //! runs it — these tests pin the load-bearing lines.

    use super::*;

    fn generated_wrapper_with(premint: bool) -> (String, String, String) {
        generated_wrapper_for(
            premint,
            "[package]\nname = \"demo-app\"\nversion = \"0.0.1\"\n",
            "pub fn register_scene_extensions<H>(_r: &mut R<H>) {}\n",
        )
    }

    /// Generate the wrapper for an app with this manifest and lib root.
    fn generated_wrapper_for(premint: bool, cargo_toml: &str, lib_rs: &str) -> (String, String, String) {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        let wrapper_dir = tmp.path().join("wrapper");
        fs::create_dir_all(project_dir.join("src")).unwrap();
        fs::write(project_dir.join("Cargo.toml"), cargo_toml).unwrap();
        fs::write(project_dir.join("src/lib.rs"), lib_rs).unwrap();
        let manifest = parse_manifest(&project_dir).expect("parse manifest");
        let source = FrameworkSource::Workspace {
            root: tmp.path().join("workspace"),
        };
        generate_wrapper(&wrapper_dir, &project_dir, &source, &manifest, premint)
            .expect("generate wrapper");
        (
            fs::read_to_string(wrapper_dir.join("src/main.rs")).unwrap(),
            fs::read_to_string(wrapper_dir.join("Cargo.toml")).unwrap(),
            fs::read_to_string(wrapper_dir.join(".cargo/config.toml")).unwrap(),
        )
    }

    /// #3898: the wrapper bakes the project's `index.html` and installs its
    /// `<head>` as the app head before any render, so every page `build
    /// --ssg` exports (and every page `--ssr` serves) carries it. The
    /// export itself is covered in backend-ssr's `tests/ssg_app_head.rs`.
    #[test]
    fn ssg_export_drops_index_html_head_3898_wrapper_bakes_it() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        fs::create_dir_all(project_dir.join("src")).unwrap();
        fs::write(project_dir.join("Cargo.toml"), "[package]\nname = \"demo-app\"\nversion = \"0.0.1\"\n").unwrap();
        fs::write(project_dir.join("src/lib.rs"), "").unwrap();
        fs::write(
            project_dir.join("index.html"),
            "<html><head><meta name=\"theme-color\" content=\"#000\"><style>:root{color-scheme:dark}</style></head><body></body></html>",
        )
        .unwrap();
        let manifest = parse_manifest(&project_dir).expect("parse manifest");
        let source = FrameworkSource::Workspace { root: tmp.path().join("workspace") };
        let wrapper_dir = tmp.path().join("wrapper");
        generate_wrapper(&wrapper_dir, &project_dir, &source, &manifest, false).expect("generate wrapper");
        let main_rs = fs::read_to_string(wrapper_dir.join("src/main.rs")).unwrap();
        assert!(main_rs.contains(r#"<style>:root{color-scheme:dark}</style>"#), "{main_rs}");
        assert!(main_rs.contains(r##"<meta name=\"theme-color\" content=\"#000\">"##), "{main_rs}");
        let install = main_rs.find("backend_ssr::install_app_head(").expect("install call");
        assert!(install < main_rs.find("export_site(").unwrap(), "install before any render");
        assert!(install < main_rs.find("serve(").unwrap(), "install before serving");
    }

    /// #3961: a project with no `index.html` is served the default one in
    /// dev, so the wrapper bakes that same one, and the head an exported
    /// page takes from it has its body background and system font.
    #[test]
    fn ssg_export_without_index_html_loses_default_head_3961() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        fs::create_dir_all(project_dir.join("src")).unwrap();
        fs::write(project_dir.join("Cargo.toml"), "[package]\nname = \"demo-app\"\nversion = \"0.0.1\"\n").unwrap();
        fs::write(project_dir.join("src/lib.rs"), "").unwrap();
        let manifest = parse_manifest(&project_dir).expect("parse manifest");
        let source = FrameworkSource::Workspace { root: tmp.path().join("workspace") };
        let wrapper_dir = tmp.path().join("wrapper");
        generate_wrapper(&wrapper_dir, &project_dir, &source, &manifest, false).expect("generate wrapper");
        let main_rs = fs::read_to_string(wrapper_dir.join("src/main.rs")).unwrap();

        let served_in_dev = build_web::default_index_html(&manifest.app.name, &manifest.lib_name);
        assert!(main_rs.contains(&format!("const INDEX_HTML: &str = {served_in_dev:?};")), "{main_rs}");

        // What the wrapper does with it: the head goes into each document.
        let page = backend_ssr::RenderedPage {
            html: String::new(),
            metadata: Default::default(),
            head_css: String::new(),
        };
        let doc = backend_ssr::render_document_with(
            &page,
            &backend_ssr::DocumentOptions {
                app_head: Some(backend_ssr::head_inner(&served_in_dev)),
                ..Default::default()
            },
        );
        assert!(doc.contains("background: #f7f8fb; font-family: system-ui"), "{doc}");
        assert_eq!(doc.matches("name=\"viewport\"").count(), 1, "{doc}");
    }

    /// The wrapper bakes the app's `preload_fonts` and installs them before
    /// any render, so `build --ssr`, `build --ssg` and `dev --ssr` all
    /// preload the list the web bundle's `index.html` preloads (#3858).
    #[test]
    fn wrapper_installs_the_apps_preload_fonts() {
        let (main_rs, _, _) = generated_wrapper_for(
            false,
            "[package]\nname = \"demo-app\"\nversion = \"0.0.1\"\n\n\
             [package.metadata.idealyst.app.web]\n\
             preload_fonts = [\"fonts/Prompt-Regular.woff2\", \"fonts/Prompt-ExtraBold.woff2\"]\n",
            "pub fn register_scene_extensions<H>(_r: &mut R<H>) {}\n",
        );
        assert!(
            main_rs.contains(
                r#"const PRELOAD_FONTS: &[&str] = &["fonts/Prompt-Regular.woff2", "fonts/Prompt-ExtraBold.woff2"];"#
            ),
            "{main_rs}"
        );
        let install = main_rs.find("backend_ssr::install_preload_fonts(").expect("install call");
        assert!(install < main_rs.find("export_site(").unwrap(), "install before any render");

        // No list: an empty constant, and backend-ssr's default stands.
        let (main_rs, _, _) = generated_wrapper_with(false);
        assert!(main_rs.contains("const PRELOAD_FONTS: &[&str] = &[];"), "{main_rs}");
    }

    /// An unchanged regeneration must not touch the wrapper's files: cargo
    /// dirties a path package on a newer source mtime, so an identical
    /// rewrite of `src/main.rs` recompiled and relinked the SSR binary on
    /// every run.
    #[test]
    fn regression_ssr_wrapper_rewritten_every_run() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let project_dir = tmp.path().join("project");
        let wrapper_dir = tmp.path().join("wrapper");
        fs::create_dir_all(&project_dir).unwrap();
        fs::write(project_dir.join("Cargo.toml"), "[package]\nname = \"demo-app\"\nversion = \"0.0.1\"\n").unwrap();
        let manifest = parse_manifest(&project_dir).expect("parse manifest");
        let source = FrameworkSource::Workspace { root: tmp.path().join("workspace") };
        generate_wrapper(&wrapper_dir, &project_dir, &source, &manifest, false).expect("generate");
        let files = ["Cargo.toml", "src/main.rs", ".cargo/config.toml"];
        let past = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        for f in files {
            fs::File::options().write(true).open(wrapper_dir.join(f)).unwrap().set_modified(past).unwrap();
        }
        generate_wrapper(&wrapper_dir, &project_dir, &source, &manifest, false).expect("regenerate");
        for f in files {
            let m = fs::metadata(wrapper_dir.join(f)).unwrap().modified().unwrap();
            assert_eq!(m, past, "{f} was rewritten with identical content");
        }
    }

    /// The stub framework the SSR wrapper names, in the shared offline
    /// world (`build_ios::test_support`).
    fn lock_world() -> build_ios::test_support::LockWorld {
        build_ios::test_support::LockWorld::new(&[("crates/backend/ssr", "backend-ssr", &["serve"])], &[])
    }

    fn generate_in(world: &build_ios::test_support::LockWorld, wrapper: &Path, premint: bool) {
        let manifest = parse_manifest(&world.app).expect("parse manifest");
        generate_wrapper(wrapper, &world.app, &world.source(), &manifest, premint).expect("generate wrapper");
    }

    /// Regression (the iOS wrapper's twin): the SSR
    /// wrapper deleted its `Cargo.lock` on every generation, so each run
    /// resolved the registry's newest versions instead of the app's locked
    /// ones — a different graph from the app's and a new generation of the
    /// tree per framework release.
    #[test]
    fn regression_ssr_wrapper_lock_reresolved_every_run() {
        let world = lock_world();
        let wrapper = world.wrapper_dir("ssr/wrapper");
        world.assert_wrapper_follows_app_lock(&wrapper, || generate_in(&world, &wrapper, false));
    }

    /// The wrapper builds into its OWN target dir in both premint postures
    /// (seeded lock + post-build prune both require it), one per posture.
    #[test]
    fn ssr_wrapper_target_dir_is_private() {
        let world = lock_world();
        let wrapper = world.wrapper_dir("ssr/wrapper");
        let project_target = world.source().cargo_target_dir(&world.app);
        generate_in(&world, &wrapper, false);
        world.assert_private_target_dir(&wrapper, &project_target);
        generate_in(&world, &wrapper, true);
        let premint = build_ios::test_support::LockWorld::configured_target_dir(&wrapper);
        assert_eq!(premint, wrapper.join("target-premint"));
        assert_ne!(premint, project_target);
    }

    fn generated_wrapper() -> (String, String) {
        let (main_rs, cargo_toml, _) = generated_wrapper_with(false);
        (main_rs, cargo_toml)
    }

    fn generated_main_rs() -> String {
        generated_wrapper().0
    }

    /// A production bundle staged by `idealyst build --web` has a
    /// content-hashed entry (`pkg/<lib>.<hash>.js`); the wrapper must
    /// resolve it from `--static-dir` instead of hardcoding the
    /// unhashed default (which would 404 → silent no-hydration).
    #[test]
    fn wrapper_resolves_fingerprinted_bundle_from_static_dir() {
        let main_rs = generated_main_rs();
        assert!(
            main_rs.contains("backend_ssr::resolve_bundle_module(dir, \"demo_app\")"),
            "wrapper must resolve the hashed entry for the project's lib_name:\n{main_rs}",
        );
        assert!(
            main_rs.contains("if !bundle_overridden {"),
            "an explicit --bundle must win over auto-resolution:\n{main_rs}",
        );
        assert!(
            main_rs.contains("bundle_overridden = true;"),
            "--bundle parsing must record the override:\n{main_rs}",
        );
    }

    /// The wrapper renders through `backend_ssr::newcore::{export_site,
    /// serve}` with the app's ONE hook, and an app that declares no `ssr`
    /// feature gets a plain path dep — no core pin, no feature it lacks.
    #[test]
    fn wrapper_uses_newcore_entries_and_the_one_hook() {
        let (main_rs, cargo_toml) = generated_wrapper();
        assert!(
            main_rs.contains("use backend_ssr::newcore::{export_site, serve};"),
            "wrapper imports the newcore entries:\n{main_rs}",
        );
        assert!(
            main_rs.contains("|r| demo_app::register_scene_extensions(r)"),
            "wrapper registers through the one hook:\n{main_rs}",
        );
        assert!(
            !main_rs.contains("register_ssr_scene_handlers") && !main_rs.contains("register_ssr_extensions"),
            "a one-hook app's wrapper names no SSR-only hook:\n{main_rs}",
        );
        assert!(
            !cargo_toml.contains("features = [\"ssr\"]"),
            "an app without an `ssr` feature must not be asked for one:\n{cargo_toml}",
        );
        assert!(
            !cargo_toml.contains("default-features = false"),
            "wrapper must not pin a core on the user crate:\n{cargo_toml}",
        );
        assert!(
            !cargo_toml.contains("old-core"),
            "wrapper must not mention old-core anywhere:\n{cargo_toml}",
        );
    }

    /// Fallback for an app that predates the one hook: it still exports
    /// `register_ssr_scene_handlers` behind its `ssr` feature, so the
    /// wrapper enables `ssr` and calls that hook, exactly as before.
    #[test]
    fn wrapper_falls_back_to_a_legacy_ssr_hook() {
        let (main_rs, cargo_toml, _) = generated_wrapper_for(
            false,
            "[package]\nname = \"demo-app\"\nversion = \"0.0.1\"\n[features]\nssr = []\n",
            "pub fn register_scene_extensions<H>(_r: &mut R<H>) {}\n\
             #[cfg(feature = \"ssr\")]\n\
             pub use codeblock::register as register_ssr_scene_handlers;\n",
        );
        assert!(
            main_rs.contains("|r| demo_app::register_ssr_scene_handlers(r)"),
            "a legacy SSR hook wins while it exists:\n{main_rs}",
        );
        assert!(
            cargo_toml.contains("features = [\"ssr\"] }"),
            "the feature gating the legacy hook is enabled:\n{cargo_toml}",
        );
    }

    /// An app with an `ssr` feature but only the one hook: the feature is
    /// still enabled (it may gate the app's own SSR code), and the call is
    /// the one hook.
    #[test]
    fn wrapper_calls_the_one_hook_when_the_ssr_feature_has_no_legacy_hook() {
        let (main_rs, cargo_toml, _) = generated_wrapper_for(
            false,
            "[package]\nname = \"demo-app\"\nversion = \"0.0.1\"\n[features]\nssr = []\n",
            "pub fn register_scene_extensions<H>(_r: &mut R<H>) {}\n",
        );
        assert!(main_rs.contains("|r| demo_app::register_scene_extensions(r)"), "{main_rs}");
        assert!(cargo_toml.contains("features = [\"ssr\"] }"), "{cargo_toml}");
    }

    /// WIRING half of the premint×SSR contract (the mechanism half —
    /// stamping, guard veto, link ordering — lives in backend-ssr's unit
    /// tests). A premint wrapper must: bake `PREMINT = true`, resolve
    /// `premint.css` from the export/static dir, arm the process guard,
    /// and thread the link into both render modes. A non-premint wrapper
    /// must bake `false` and change nothing else.
    #[test]
    fn premint_wrapper_bakes_flag_resolves_css_and_arms_guard() {
        let (main_rs, _cargo, config) = generated_wrapper_with(true);
        assert!(
            main_rs.contains("const PREMINT: bool = true;"),
            "premint wrapper bakes the flag:\n{main_rs}"
        );
        assert!(
            main_rs.contains("backend_ssr::resolve_premint_css"),
            "wrapper resolves the staged premint.css:\n{main_rs}"
        );
        assert!(
            main_rs.contains("backend_ssr::install_premint_classes"),
            "wrapper arms the process-wide minted-class guard:\n{main_rs}"
        );
        assert!(
            main_rs.contains("extra_head: Some(EXTRA_HEAD.to_string()),\n                premint_css,\n            }"),
            "export mode threads the link through ExportOptions:\n{main_rs}"
        );
        assert!(
            main_rs.contains("premint_css,"),
            "serve mode threads the link through ServeConfig:\n{main_rs}"
        );
        // Premint builds get their own dir — the --cfg RUSTFLAGS would
        // otherwise rebuild the whole graph on every posture flip.
        assert!(
            config.contains("/target-premint\""),
            "premint wrapper isolates its target dir:\n{config}"
        );

        let (main_rs, _cargo, config) = generated_wrapper_with(false);
        assert!(
            main_rs.contains("const PREMINT: bool = false;"),
            "non-premint wrapper bakes false:\n{main_rs}"
        );
        assert!(
            !config.contains("target-premint"),
            "non-premint wrapper builds into its plain private dir:\n{config}"
        );
    }

    /// The premint server build must inject the SAME cfgs the wasm build
    /// injects, or the two sides of hydration disagree about premint
    /// posture.
    #[test]
    fn premint_build_sets_cfgs_and_isolates_target_dir() {
        assert_eq!(
            premint_rustflags(true, false, false),
            vec!["--cfg", "idealyst_premint"],
        );
        assert_eq!(
            premint_rustflags(true, true, false),
            vec!["--cfg", "idealyst_premint", "--cfg", "idealyst_premint_only"],
        );
        assert_eq!(
            premint_rustflags(true, false, true),
            vec!["--cfg", "idealyst_premint", "--cfg", "idealyst_premint_report"],
        );
        assert!(premint_rustflags(false, false, false).is_empty());
    }
}
