//! File templates shared by `idealyst new` and `idealyst init`.
//!
//! Two flavours:
//!
//! - **Project** — a full Idealyst app. The default scaffold is a
//!   verbatim copy of the in-tree `examples/welcome` project: a
//!   three-act cinematic intro driven by springs / tweens / a raf-
//!   pulse, complete with bundled Inter typeface. The source is
//!   embedded into the CLI binary via `include_str!` /
//!   `include_bytes!`, so the scaffold is always identical to the
//!   reference welcome example — no separate template to drift. A
//!   registry install embeds the copy the release staged from it (see
//!   build.rs, "Package assets").
//! - **Library** — a third-party primitive extension. Pure `rlib`,
//!   defines a `*Props` payload + a PascalCase constructor + a scene
//!   `Registry` handler per backend, gated on `target_arch` /
//!   `target_os`. Mirrors the in-tree `crates/sdk/client/svg` pattern.
//!
//! Both flavours emit framework deps using the source the CLI resolved
//! (workspace path-deps in-tree, git deps outside). Same dep specs the
//! build crates write into their generated wrapper Cargo.tomls — keeps
//! the convention single.

use std::borrow::Cow;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use build_ios::FrameworkSource;

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Project,
    Library,
}

/// `.cargo/config.toml`, naming the framework registry.
///
/// A scaffolded project pins the framework by version, and every one of those
/// deps carries `registry = "idealyst"` — which cargo cannot resolve until the
/// registry is defined. Without this file the project does not build at all
/// ("registry index was not found"). It goes in the project rather than in the
/// developer's `~/.cargo/config.toml` so a fresh clone builds with no setup.
///
/// Written for every source, not just a registry one: path and git
/// framework crates name `registry = "idealyst"` on their own internal
/// deps, so cargo needs the index defined even when this project's direct
/// deps are paths — without it a scaffold outside the framework checkout
/// fails with "registry index was not found in any configuration".
fn cargo_config_toml() -> String {
    format!(
        "# Where the idealyst framework crates resolve from.\n\
         #\n\
         # Each framework dependency names this registry explicitly. That is not\n\
         # optional: several framework crates share a name with an unrelated\n\
         # package on crates.io, so a bare version requirement would silently\n\
         # resolve to the wrong crate.\n{}",
        build_ios::registry_config_block().trim_start_matches('\n'),
    )
}

/// One file of a scaffold: where it goes, relative to the project root, and
/// what goes in it.
pub struct ScaffoldFile {
    pub path: &'static str,
    pub contents: Cow<'static, [u8]>,
}

fn text(path: &'static str, contents: impl Into<Cow<'static, str>>) -> ScaffoldFile {
    let contents = match contents.into() {
        Cow::Borrowed(s) => Cow::Borrowed(s.as_bytes()),
        Cow::Owned(s) => Cow::Owned(s.into_bytes()),
    };
    ScaffoldFile { path, contents }
}

/// Every file the chosen scaffold writes.
///
/// This list is the only description of a scaffold: [`write_files`] writes
/// it and `init` checks it for existing files first. Add a new file here and
/// both follow.
pub fn files(
    name: &str,
    kind: Kind,
    source: &FrameworkSource,
    bundle_id: Option<&str>,
) -> Vec<ScaffoldFile> {
    let lib_name = name.replace('-', "_");
    match kind {
        Kind::Project => project_files(name, &lib_name, source, bundle_id),
        Kind::Library => library_files(name, &lib_name, source),
    }
}

/// Write `files` under `dir`, creating parent directories and replacing
/// whatever is at those paths. A caller that must not replace anything
/// checks the list first.
pub fn write_files(dir: &Path, files: &[ScaffoldFile]) -> Result<()> {
    for file in files {
        let path = dir.join(file.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("create {}", parent.display()))?;
        }
        fs::write(&path, &file.contents).with_context(|| format!("write {}", path.display()))?;
    }
    Ok(())
}

/// Materialize the chosen scaffold under `dir`, which must not hold anything
/// worth keeping: `new` calls this on a directory it just created.
pub fn write(
    dir: &Path,
    name: &str,
    kind: Kind,
    source: &FrameworkSource,
    bundle_id: Option<&str>,
) -> Result<()> {
    write_files(dir, &files(name, kind, source, bundle_id))
}

// =============================================================================
// Project (app) — verbatim copy of the welcome example
// =============================================================================
//
// Each source file is pulled from `examples/welcome/` at compile time
// so any change to the reference welcome propagates here on the next
// CLI rebuild. `IDEALYST_WELCOME_DIR` is set by build.rs: the workspace's
// `examples/welcome` when there is one, and the copy the release staged
// into `package-assets/welcome` in a registry install. Cargo.toml + index.html are reformatted with the
// caller's name / bundle id / framework source; everything else is
// dropped through unchanged. The welcome source is intentionally
// name-agnostic (no `welcome::*` self-references, no `mod welcome`)
// so the verbatim copy compiles under any crate name.

const WELCOME_LIB_RS: &str = include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/lib.rs"));
const WELCOME_BRAND_RS: &str = include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/brand.rs"));
const WELCOME_APP_RS: &str = include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/app.rs"));
const WELCOME_COORDINATOR_RS: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/coordinator.rs"));
const WELCOME_CONSTANTS_RS: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/constants.rs"));
const WELCOME_TYPEFACE_RS: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/typeface.rs"));
const WELCOME_COLOR_RS: &str = include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/color.rs"));
const WELCOME_STYLE_HELPERS_RS: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/style_helpers.rs"));
const WELCOME_COMPONENTS_RS: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/components.rs"));
const WELCOME_COMPONENT_PAGE: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/components/page.rs"));
const WELCOME_COMPONENT_VIGNETTE: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/components/vignette.rs"));
const WELCOME_COMPONENT_SUN_GLARE: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/components/sun_glare.rs"));
const WELCOME_COMPONENT_PLANET: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/components/planet.rs"));
const WELCOME_COMPONENT_WELCOME_PHRASE: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/components/welcome_phrase.rs"));
const WELCOME_COMPONENT_SUBTITLE: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/components/subtitle.rs"));
const WELCOME_COMPONENT_CONTENT_LAYER: &str =
    include_str!(concat!(env!("IDEALYST_WELCOME_DIR"), "/src/components/content_layer.rs"));

// Inter typeface — full upright family bundled with every new project
// so the headline / subtitle render at real weight rather than
// platform fake-bold. ~3.6 MB total; embedded into the CLI binary so
// the scaffold has no out-of-tree dependencies.
const INTER_FONTS: &[(&str, &[u8])] = &[
    (
        "fonts/Inter-Thin.ttf",
        include_bytes!(concat!(env!("IDEALYST_WELCOME_DIR"), "/fonts/Inter-Thin.ttf")),
    ),
    (
        "fonts/Inter-ExtraLight.ttf",
        include_bytes!(concat!(env!("IDEALYST_WELCOME_DIR"), "/fonts/Inter-ExtraLight.ttf")),
    ),
    (
        "fonts/Inter-Light.ttf",
        include_bytes!(concat!(env!("IDEALYST_WELCOME_DIR"), "/fonts/Inter-Light.ttf")),
    ),
    (
        "fonts/Inter-Regular.ttf",
        include_bytes!(concat!(env!("IDEALYST_WELCOME_DIR"), "/fonts/Inter-Regular.ttf")),
    ),
    (
        "fonts/Inter-Medium.ttf",
        include_bytes!(concat!(env!("IDEALYST_WELCOME_DIR"), "/fonts/Inter-Medium.ttf")),
    ),
    (
        "fonts/Inter-SemiBold.ttf",
        include_bytes!(concat!(env!("IDEALYST_WELCOME_DIR"), "/fonts/Inter-SemiBold.ttf")),
    ),
    (
        "fonts/Inter-Bold.ttf",
        include_bytes!(concat!(env!("IDEALYST_WELCOME_DIR"), "/fonts/Inter-Bold.ttf")),
    ),
    (
        "fonts/Inter-ExtraBold.ttf",
        include_bytes!(concat!(env!("IDEALYST_WELCOME_DIR"), "/fonts/Inter-ExtraBold.ttf")),
    ),
    (
        "fonts/Inter-Black.ttf",
        include_bytes!(concat!(env!("IDEALYST_WELCOME_DIR"), "/fonts/Inter-Black.ttf")),
    ),
];

fn project_files(
    name: &str,
    lib_name: &str,
    source: &FrameworkSource,
    bundle_id: Option<&str>,
) -> Vec<ScaffoldFile> {
    let bundle_id = bundle_id
        .map(|s| s.to_string())
        .unwrap_or_else(|| default_bundle_id(name));
    let app_title = title_case(name);

    let mut files = vec![
        text("Cargo.toml", project_cargo_toml(name, &app_title, &bundle_id, source)),
        text("index.html", project_index_html(&app_title, lib_name)),
        text(".gitignore", GITIGNORE),
        text(".cargo/config.toml", cargo_config_toml()),
        text(".mcp.json", MCP_JSON),
        text("dev.toml", DEV_TOML),
        // Source tree — copied verbatim from `examples/welcome/src/`.
        // The welcome source has no self-name references so it compiles
        // under any crate name.
        //
        // `src/main.rs` is the ONE exception: it is generated rather than
        // copied, because `entry!`'s argument IS the crate name and
        // welcome's copy says `entry!(welcome)`.
        text("src/main.rs", project_main_rs(lib_name)),
        text("src/lib.rs", WELCOME_LIB_RS),
        text("src/app.rs", WELCOME_APP_RS),
        text("src/brand.rs", WELCOME_BRAND_RS),
        text("src/coordinator.rs", WELCOME_COORDINATOR_RS),
        text("src/constants.rs", WELCOME_CONSTANTS_RS),
        text("src/typeface.rs", WELCOME_TYPEFACE_RS),
        text("src/color.rs", WELCOME_COLOR_RS),
        text("src/style_helpers.rs", WELCOME_STYLE_HELPERS_RS),
        text("src/components.rs", WELCOME_COMPONENTS_RS),
        text("src/components/page.rs", WELCOME_COMPONENT_PAGE),
        text("src/components/vignette.rs", WELCOME_COMPONENT_VIGNETTE),
        text("src/components/sun_glare.rs", WELCOME_COMPONENT_SUN_GLARE),
        text("src/components/planet.rs", WELCOME_COMPONENT_PLANET),
        text("src/components/welcome_phrase.rs", WELCOME_COMPONENT_WELCOME_PHRASE),
        text("src/components/subtitle.rs", WELCOME_COMPONENT_SUBTITLE),
        text("src/components/content_layer.rs", WELCOME_COMPONENT_CONTENT_LAYER),
    ];

    // No project-level catalog binary or `catalog` feature is scaffolded:
    // `idealyst mcp` generates its own ephemeral wrapper crate that turns
    // the `catalog` feature on (and each component-library dep's own
    // `catalog` feature) for the whole graph — so a project carrying its
    // own `catalog` feature + emitter bin is redundant, and worse, can't
    // enable dependency-only catalog features. See
    // `super::catalog_wrapper`.

    files.extend(INTER_FONTS.iter().map(|&(path, bytes)| ScaffoldFile {
        path,
        contents: Cow::Borrowed(bytes),
    }));
    files
}

/// The app's entry point. One line, every platform.
///
/// The app crate IS the artifact now — there is no CLI-generated web
/// wrapper supplying `main`, so a scaffold without this file produces a
/// project that `idealyst build --web` refuses to build.
fn project_main_rs(lib_name: &str) -> String {
    format!(
        r##"//! The app's entry point — every platform, one line.
//!
//! `entry!` reads `[package.metadata.idealyst.app]` from this crate's
//! Cargo.toml, lifts `{lib_name}::register_scene_extensions` into the
//! `SceneExtensions` impl the boot seam needs, and emits a `main` that
//! hands both to `idealyst::boot::run`.
//!
//! Which shell that resolves to is CONFIG, not code: the target triple
//! settles web/iOS/Android, and a feature on the `idealyst` dep picks
//! between the native shells that share a triple. Nothing here names a
//! platform, so this one file serves every target.
idealyst::entry!({lib_name});
"##
    )
}

fn project_cargo_toml(
    name: &str,
    app_title: &str,
    bundle_id: &str,
    source: &FrameworkSource,
) -> String {
    // `idealyst` is the one framework dependency: platform surface and
    // author surface both. Mirrors `examples/welcome/Cargo.toml`, the
    // scaffold's source of truth.
    let idealyst_dep = source.dep("crates/idealyst", &[]);
    format!(
        r##"[package]
name = "{name}"
version = "0.0.1"
edition = "2021"
license = "MIT OR Apache-2.0"

# The library half stays platform-agnostic — no `web.rs` / `ios.rs` /
# `android.rs`, no `#[cfg(target_os = "...")]` blocks, no `wasm-bindgen`
# / `backend-*` direct deps. Same source ships to every backend.
#
# The platform-specific half is `src/main.rs`: one `idealyst::entry!`
# line whose shell is picked by the target triple. The iOS / Android
# wrappers the CLI still generates at build time depend on this crate as
# an `rlib` and supply their own `staticlib` / `cdylib` crate-type.
[lib]
crate-type = ["rlib"]

# No `catalog` feature or catalog binary is needed for the MCP server:
# `idealyst mcp` generates an ephemeral wrapper crate on demand that turns
# on the `catalog` feature (and each component-library dependency's own
# `catalog` feature) across the whole graph and force-links those deps, so
# every `#[component]` plus dependency-provided catalog entries (icon sets,
# …) surface. See the `catalog_wrapper` module in the CLI.

[features]
# `dev-session`: enabled by nothing. It lists the framework features
# `idealyst dev --web` turns on — in both modes, local (the default) and
# `--runtime-server` — which is what makes Cargo.lock record the packages
# they pull in: cargo locks a dependency's feature only when a feature of
# this crate names it, so without this every dev build re-resolves them
# from the registry.
dev-session = ["idealyst/dev", "idealyst/hot-reload", "idealyst/hydrate", "idealyst/robot", "idealyst/runtime-server", "idealyst/ui-overlay"]

[dependencies]
# The one framework dependency. It is the platform surface (`src/main.rs`'s
# `idealyst::entry!`, carrying whatever the target needs: backend-web on
# wasm, a native shell otherwise, so this manifest names no backend) and the
# author surface (`use idealyst::{{component, signal, ui, Element, …}}` in
# `src/`). The framework macros see that this crate depends on `idealyst`
# alone and root their output at `::idealyst::__private`.
idealyst = {idealyst_dep}

# No backend deps: `register_scene_extensions` is generic over the host
# (`H: AllCaps`), and each SDK's `register` picks its own platform leaf,
# so the app crate is fully platform-agnostic — the wrappers and
# `src/main.rs` bring the concrete backend, and the same hook serves SSR
# and the dev recorder.

# Idealyst project config. The CLI reads this on `idealyst build`,
# `idealyst run`, `idealyst dev`, etc.
[package.metadata.idealyst.app]
name      = "{app_title}"
bundle_id = "{bundle_id}"
version   = "0.0.1"
# Platforms `idealyst dev` and `idealyst build` fan out across when
# no `--web` / `--ios` / `--android` flag is passed on the command
# line. We default to web-only because it's the broadest target with
# zero per-platform toolchain setup (no Xcode, no NDK) — a fresh
# clone of this project will `idealyst dev` straight into a hot-
# reloading browser preview. Add the mobile targets when you're
# ready: `targets = ["web", "ios", "android"]`. The `run ios` /
# `run android` subcommands work regardless of what's listed here
# (they take an explicit platform argument), so you can also just
# leave this alone and invoke them directly.
targets   = ["web"]
"##,
        idealyst_dep = idealyst_dep,
    )
}

fn project_index_html(title: &str, lib_name: &str) -> String {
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
         height; without it the root sizes to content and short screens stop
         short of full height on tall windows. */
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

// =============================================================================
// Library (External primitive extension)
// =============================================================================

fn library_files(name: &str, lib_name: &str, source: &FrameworkSource) -> Vec<ScaffoldFile> {
    let pascal = pascal_case(name);
    let props_type = format!("{pascal}Props");
    // The author surface (`runtime_core::…` via the crate-root alias) +
    // the two crates a third-party primitive needs directly: the scene
    // `Registry`/`item` contract and the vocabulary capability traits its
    // handlers are generic over.
    let runtime_core_dep = source.dep("crates/runtime/core", &[]);
    let vocab_dep = source.dep("crates/runtime/vocabulary", &[]);
    let scene_dep = source.dep("crates/runtime/scene", &[]);
    let world_dep = source.dep("crates/runtime/world", &[]);
    let bweb_dep = source.dep("crates/backend/web", &[]);
    let glue_dep = source.dep("crates/runtime/web-glue", &[]);
    let bios_dep = source.dep("crates/backend/ios/mobile", &[]);
    let bandroid_dep = source.dep("crates/backend/android/mobile", &[]);

    let cargo_toml = format!(
        r##"[package]
name = "{name}"
version = "0.0.1"
edition = "2021"
license = "MIT OR Apache-2.0"
description = "Third-party Idealyst primitive extension."

[lib]
crate-type = ["rlib"]

[dependencies]
# `runtime-core` is aliased to `runtime_core` at the crate root (see
# src/lib.rs) so this crate spells the author surface the same way app
# code and the framework docs do.
runtime-core = {runtime_core_dep}
# The scene registry: `Registry` (where handlers install), `item` (the
# payload-carrying element), `MountCx` (what a handler receives).
runtime-scene = {scene_dep}
# The capability traits a handler is generic over (`ExternalOps`,
# `StyleServices`, …) plus `style_attach` for the author-style channel.
runtime-vocabulary = {vocab_dep}
# `runtime_world::effect` — for reactive props, a handler subscribes with
# a world effect created during mount; it is collected into the enclosing
# subtree and dies at unmount.
runtime-world = {world_dep}

# Web leaf (`src/web.rs`). The DOM goes through `web-glue`, the
# framework's own JS boundary — `WebBackend`'s node type is
# `web_glue::dom::Node`. Adding `web-sys` / `wasm-bindgen` here would put
# every app using this library into the hybrid (wasm-bindgen) build.
[target.'cfg(target_arch = "wasm32")'.dependencies]
backend-web = {bweb_dep}
web-glue = {glue_dep}

# iOS leaf — a `Registry<IosBackend>`-concrete handler (src/ios.rs).
[target.'cfg(target_os = "ios")'.dependencies]
backend-ios-mobile = {bios_dep}

# Android leaf — a `Registry<AndroidBackend>`-concrete handler
# (src/android.rs).
[target.'cfg(target_os = "android")'.dependencies]
backend-android-mobile = {bandroid_dep}
"##,
    );

    vec![
        text("Cargo.toml", cargo_toml),
        text("src/lib.rs", library_lib_rs(lib_name, &pascal, &props_type)),
        text("src/web.rs", library_web_rs(&pascal, &props_type)),
        text("src/ios.rs", library_ios_rs(&pascal, &props_type)),
        text("src/android.rs", library_android_rs(&pascal, &props_type)),
        text(".gitignore", GITIGNORE),
        text(".cargo/config.toml", cargo_config_toml()),
    ]
}

fn library_lib_rs(lib_name: &str, pascal: &str, props_type: &str) -> String {
    format!(
        r##"//! `{lib_name}` — third-party Idealyst primitive extension.
//!
//! Edit [`{props_type}`] to match the data your primitive needs, then
//! implement the per-platform handlers in `web.rs` / `ios.rs` /
//! `android.rs`. App code uses your primitive via the PascalCase
//! constructor [`{pascal}`].
//!
//! ## How a third-party primitive works
//!
//! The framework has no separate "external" concept: the scene
//! [`Registry`] dispatches first-party primitives and third-party ones
//! through the same contract. You define a payload type, hand it to
//! [`item`] inside an [`Element`], and register a handler that turns the
//! payload into a native node. A payload with no registered handler
//! **panics at realize**, so a missed `register` fails loudly rather
//! than rendering a silent placeholder box.
//!
//! ## Usage from an app crate
//!
//! ```ignore
//! // Bootstrap: one line in the app's `register_scene_extensions`, the
//! // one registration hook every target calls (web, native, SSR, the dev
//! // recorder). `register` picks this platform's leaf itself.
//! pub fn register_scene_extensions<H: runtime_core::AllCaps + 'static>(
//!     registry: &mut runtime_core::Registry<H>,
//! ) {{
//!     {lib_name}::register(registry);
//! }}
//!
//! // In a `ui!` block. Third-party primitives interpolate as
//! // expressions:
//! ui! {{
//!     view {{
//!         {{ {pascal}({props_type} {{ example: "hi".into() }}) }}
//!     }}
//! }}
//! ```

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use runtime_core::AccessibilityProps;
use runtime_scene::{{item, Element, MountCx, Registry}};
use runtime_vocabulary::caps::ExternalOps;
use runtime_vocabulary::glue::IntoElement;
use runtime_vocabulary::style_attach::{{
    attach_style, on_teardown, IntoStyleProp, StyleProp, StyleServices,
}};

/// Props for the [`{pascal}`] primitive. Handlers receive the payload as
/// `&Rc<{pascal}Prim>` and read these fields back out.
#[derive(Clone, Debug, Default)]
pub struct {props_type} {{
    /// Replace with your own fields.
    pub example: String,
}}

/// The scene payload: the author's props plus the two single-take slots
/// every primitive carries — the author style, and the mount-time work
/// the builder recorded.
pub(crate) struct {pascal}Prim {{
    pub(crate) props: Rc<{props_type}>,
    style: RefCell<Option<StyleProp>>,
}}

/// Author-side builder returned by [`{pascal}`].
pub struct {pascal}Bound {{
    props: Rc<{props_type}>,
    style: Option<StyleProp>,
}}

/// Construct an instance of the primitive. Interpolate inside a `ui!`
/// block: `{{ {pascal}({props_type} {{ example: "...".into() }}) }}`.
///
/// PascalCase intentionally — inside `ui!`, lowercase tags are the
/// framework's own leaf primitives and PascalCase tags route to
/// component / third-party dispatch.
#[allow(non_snake_case)]
pub fn {pascal}(props: {props_type}) -> {pascal}Bound {{
    {pascal}Bound {{ props: Rc::new(props), style: None }}
}}

impl {pascal}Bound {{
    /// Attach the author style — lands on the node your handler returns.
    pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {{
        self.style = Some(style.into_style_prop());
        self
    }}
}}

impl IntoElement for {pascal}Bound {{
    fn into_element(self) -> Element {{
        item(
            {pascal}Prim {{ props: self.props, style: RefCell::new(self.style) }},
            Vec::new(),
        )
    }}
}}

impl From<{pascal}Bound> for Element {{
    fn from(b: {pascal}Bound) -> Element {{
        b.into_element()
    }}
}}

/// Shared mount tail: attach the author style and register teardown.
/// Call it from every platform handler after the node exists.
pub(crate) fn finish_mount<H>(backend: &Rc<RefCell<H>>, node: &H::Node, prim: &{pascal}Prim)
where
    H: ExternalOps + StyleServices,
{{
    if let Some(style) = prim.style.borrow_mut().take() {{
        attach_style(backend, node, style);
    }}
    let backend = backend.clone();
    let node = node.clone();
    on_teardown(move || {{
        backend.borrow_mut().release_external(&node);
    }});
}}

// =============================================================================
// `register` — one generic fn, every host.
//
// An app calls it from its one generic `register_scene_extensions<H>`
// hook, which every target runs — web, iOS, Android, SSR, the dev
// recorder — so `register` must accept any host. It picks the native leaf
// by REGISTRY TYPE: each per-platform leaf takes that backend's concrete
// `Registry`, reached by downcasting. A `cfg` alone can't make that
// choice (a macOS SSR render is `target_os = "macos"` too). Every other
// host gets the "not supported" placeholder, so it still mounts instead
// of panicking. A host whose output is a served document
// (`HostOutput::Document`, read as `H::OUTPUT`) is where a
// server-renderable handler would go.
// =============================================================================

#[cfg(target_arch = "wasm32")] mod web;
#[cfg(target_os = "ios")] mod ios;
#[cfg(target_os = "android")] mod android;

/// Install this primitive's handler on `registry`. Call it from the app's
/// `register_scene_extensions`.
pub fn register<H>(registry: &mut Registry<H>)
where
    H: ExternalOps + StyleServices + 'static,
{{
    #[cfg(target_arch = "wasm32")]
    {{
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_web::WebBackend>>() {{
            web::register(reg);
            return;
        }}
    }}
    #[cfg(target_os = "ios")]
    {{
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_ios::IosBackend>>() {{
            ios::register(reg);
            return;
        }}
    }}
    #[cfg(target_os = "android")]
    {{
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_android::AndroidBackend>>() {{
            android::register(reg);
            return;
        }}
    }}
    registry.register::<{pascal}Prim, _>(mount_placeholder::<H>);
}}

fn mount_placeholder<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<{pascal}Prim>,
    _children: Vec<Element>,
) -> H::Node
where
    H: ExternalOps + StyleServices,
{{
    let backend = cx.backend().clone();
    let payload: Rc<dyn Any> = prim.props.clone();
    let node = backend.borrow_mut().create_external(
        std::any::TypeId::of::<{props_type}>(),
        std::any::type_name::<{props_type}>(),
        &payload,
        &AccessibilityProps::default(),
    );
    finish_mount(&backend, &node, prim);
    node
}}
"##
    )
}

fn library_web_rs(pascal: &str, props_type: &str) -> String {
    format!(
        r##"//! Web leaf — a `Registry<WebBackend>`-concrete handler that builds a
//! DOM node from [`{props_type}`].
//!
//! The DOM goes through `web_glue`, the framework's own JS boundary:
//! `WebBackend`'s node type IS `web_glue::dom::Node`. Don't reach for
//! `web-sys` here — a `web_sys::Node` is a different type, and any crate
//! linking wasm-bindgen puts every app that uses this library into the
//! slower hybrid build.

use std::rc::Rc;

use backend_web::WebBackend;
use runtime_scene::{{Element, MountCx, Registry}};

use crate::{{finish_mount, {pascal}Prim, {props_type}}};

/// Install the handler — called by the crate's generic `register` when
/// the registry is the web backend's.
pub(crate) fn register(registry: &mut Registry<WebBackend>) {{
    registry.register::<{pascal}Prim, _>(mount);
}}

fn mount(
    cx: &mut MountCx<'_, WebBackend>,
    prim: &Rc<{pascal}Prim>,
    _children: Vec<Element>,
) -> web_glue::dom::Node {{
    let backend = cx.backend().clone();
    let document = web_glue::dom::window()
        .expect("no window")
        .document()
        .expect("no document");

    // Replace with your real DOM construction.
    let el = document.create_element("div").expect("create_element(div)");
    let _ = el.set_text_content(Some(&prim.props.example));
    let _ = el.set_attribute("data-primitive", "{props_type}");

    let node: web_glue::dom::Node = el.into();
    finish_mount(&backend, &node, prim);
    node
}}
"##
    )
}

fn library_ios_rs(pascal: &str, props_type: &str) -> String {
    format!(
        r##"//! iOS leaf — a `Registry<IosBackend>`-concrete handler.
//!
//! Build your `UIView` (or any UIKit type) from [`{props_type}`] and
//! return it as the backend's node type. Until you do, this mounts the
//! framework's "not supported" degradation path so the app still runs on
//! iOS while you develop the web leaf.

use std::any::Any;
use std::rc::Rc;

use backend_ios::IosBackend;
use runtime_core::AccessibilityProps;
use runtime_scene::{{Element, MountCx, Registry}};
use runtime_vocabulary::caps::ExternalOps;

use crate::{{finish_mount, {pascal}Prim, {props_type}}};

/// Install the handler — called by the crate's generic `register` when
/// the registry is the iOS backend's.
pub(crate) fn register(registry: &mut Registry<IosBackend>) {{
    registry.register::<{pascal}Prim, _>(mount);
}}

fn mount(
    cx: &mut MountCx<'_, IosBackend>,
    prim: &Rc<{pascal}Prim>,
    _children: Vec<Element>,
) -> <IosBackend as runtime_scene::Host>::Node {{
    let backend = cx.backend().clone();
    // TODO: construct your UIView here and return it instead.
    let payload: Rc<dyn Any> = prim.props.clone();
    let node = backend.borrow_mut().create_external(
        std::any::TypeId::of::<{props_type}>(),
        std::any::type_name::<{props_type}>(),
        &payload,
        &AccessibilityProps::default(),
    );
    finish_mount(&backend, &node, prim);
    node
}}
"##
    )
}

fn library_android_rs(pascal: &str, props_type: &str) -> String {
    format!(
        r##"//! Android leaf — a `Registry<AndroidBackend>`-concrete handler.
//! Same shape as the iOS leaf: build an `android.view.View` from
//! [`{props_type}`] and return it as the backend's node type.

use std::any::Any;
use std::rc::Rc;

use backend_android::AndroidBackend;
use runtime_core::AccessibilityProps;
use runtime_scene::{{Element, MountCx, Registry}};
use runtime_vocabulary::caps::ExternalOps;

use crate::{{finish_mount, {pascal}Prim, {props_type}}};

/// Install the handler — called by the crate's generic `register` when
/// the registry is the Android backend's.
pub(crate) fn register(registry: &mut Registry<AndroidBackend>) {{
    registry.register::<{pascal}Prim, _>(mount);
}}

fn mount(
    cx: &mut MountCx<'_, AndroidBackend>,
    prim: &Rc<{pascal}Prim>,
    _children: Vec<Element>,
) -> <AndroidBackend as runtime_scene::Host>::Node {{
    let backend = cx.backend().clone();
    // TODO: construct your View here and return it instead.
    let payload: Rc<dyn Any> = prim.props.clone();
    let node = backend.borrow_mut().create_external(
        std::any::TypeId::of::<{props_type}>(),
        std::any::type_name::<{props_type}>(),
        &payload,
        &AccessibilityProps::default(),
    );
    finish_mount(&backend, &node, prim);
    node
}}
"##
    )
}

// =============================================================================
// Shared bits
// =============================================================================

// `.env` / `.env.local` are auto-loaded by the CLI (signing team + App Store
// Connect API credentials) — they hold secrets and must never be committed.
const GITIGNORE: &str =
    "/target\n/pkg\nCargo.lock\n/.idealyst/\n/dist/\n.env\n.env.local\n";

/// Project-local MCP server config — Claude Code auto-loads this when
/// the user opens the scaffolded project. Points at the system-
/// installed `idealyst` binary (assumed on PATH after
/// `cargo install idealyst-cli` or similar). The server defaults to
/// Robot tools on, lazy-connecting to the local app's bridge on
/// 127.0.0.1:9718 — works the moment the user runs `idealyst dev`.
///
/// The bare `["mcp"]` args are enough: with no `--project-root` /
/// `--from-bin`, `idealyst mcp` extracts the catalog from its current
/// directory, which Claude Code sets to this project root when it
/// launches the server. The server generates + `cargo run`-builds a
/// managed wrapper crate (force-linking component-library deps and
/// enabling their catalog features) and lists every `#[component]` plus
/// dependency-provided entries (icon sets, …). When an app is also
/// running (`idealyst dev`), the live catalog flows over its Robot
/// bridge and takes precedence.
const MCP_JSON: &str = r#"{
  "mcpServers": {
    "idealyst": {
      "command": "idealyst",
      "args": ["mcp"]
    }
  }
}
"#;

/// Per-project dev-mode config. Optional — every field has a
/// default; absence is fine. The CLI's `idealyst dev` reads this
/// file at startup and falls back to defaults for unset fields.
const DEV_TOML: &str = r#"# Per-project dev-mode configuration. Read by `idealyst dev`.
# All fields are optional — delete this file or any individual field
# to fall back to defaults.

# Web-only, hydrated SSR and static SSR listener defaults. Their CLI flags
# override these values. Full-stack projects set server_port in Cargo.toml.
# port = 8080
# ssr_port = 8081
# static_port = 8082
# host = "127.0.0.1"

# Pin the Robot bridge to a specific port. Default: ephemeral (the
# bridge picks an unused port and writes it to
# `.idealyst/bridge.port` for the MCP server to discover).
#
# Pin a port here only if an external tool needs a stable target —
# normal Claude workflows use the discovery file. CLI flag
# `--bridge-port <PORT>` overrides this setting per-run.
# bridge_port = 9718

# Pin the `--local` dev session's Robot relay (the bridge the MCP server
# and the Inspector connect to) to a port. Default: random, on loopback.
# Pin it to drive an app in a devcontainer from an MCP server on the
# host: the session binds it on every interface in a container, writes
# `.idealyst/robot.json` for the host's MCP server to find, and
# `idealyst configure devcontainer` forwards it. `--robot-port <PORT>`
# overrides this setting per-run.
# robot_port = 4778

# Pin the session's control endpoint and event stream, so an MCP server on
# the host drives a session in a devcontainer (`dev_session`, `rebuild_dev`,
# `wait_for_build`): in a container both bind every interface and the
# session writes `.idealyst/dev-session.json` for the host to find;
# `idealyst configure devcontainer` forwards them. Override these values
# per run with `--control-port` and `--events-port`. Unset or busy ports
# fall back to an ephemeral loopback listener.
# control_port = 4779
# events_port = 4780
"#;

fn default_bundle_id(name: &str) -> String {
    // Underscores not hyphens — Android JNI symbol mangler doesn't
    // handle hyphens, and this is the bundle id used to derive JNI
    // symbol prefixes.
    format!("com.example.{}", name.replace('-', "_"))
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
        .collect::<Vec<_>>()
        .join(" ")
}

fn pascal_case(s: &str) -> String {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(|w| {
            let mut chars = w.chars();
            match chars.next() {
                Some(c) => c.to_uppercase().collect::<String>() + &chars.as_str().to_lowercase(),
                None => String::new(),
            }
        })
        .collect::<String>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Regression: the scaffolded page set no font, so an app without a
    /// theme font rendered its text in the browser's serif default on the
    /// web, unlike every native backend.
    #[test]
    fn regression_scaffold_index_sets_the_platform_ui_font() {
        let html = project_index_html("My App", "my_app");
        assert!(html.contains("font-family: system-ui"), "got:\n{html}");
    }

    /// Regression: the scaffolded page filled `height: 100%`, the large
    /// viewport in iOS Safari, so its toolbar covered the bottom of the
    /// first paint.
    #[test]
    fn regression_scaffold_index_fills_dynamic_viewport() {
        let html = project_index_html("My App", "my_app");
        assert!(html.contains("html, body { height: 100dvh; }"), "got:\n{html}");
    }

    /// Regression: iOS Safari zoomed the page when a field under 16px
    /// took focus; `maximum-scale=1` stops that zoom.
    #[test]
    fn regression_scaffold_index_stops_ios_focus_zoom() {
        let html = project_index_html("My App", "my_app");
        assert!(html.contains("maximum-scale=1"), "got:\n{html}");
    }

    /// The scaffold must emit an entry point.
    ///
    /// The app crate IS the artifact — there is no CLI-generated web
    /// wrapper supplying `main` any more — so a scaffold that writes only
    /// `src/lib.rs` produces a project `idealyst build --web` refuses to
    /// build. That was the state `idealyst new` shipped in: the front door
    /// of the framework generated a project that could not be built.
    #[test]
    fn regression_scaffold_emits_an_entry_point_naming_the_projects_own_crate() {
        let main_rs = project_main_rs("my_app");
        assert!(
            main_rs.contains("idealyst::entry!(my_app);"),
            "entry! must name the scaffolded crate, not `welcome`: {main_rs}"
        );
    }

    /// `src/main.rs` is generated rather than copied from
    /// `examples/welcome/` like the rest of the tree, because `entry!`'s
    /// argument IS the crate name. Copying welcome's verbatim would emit
    /// `entry!(welcome)` into every new project.
    #[test]
    fn regression_scaffold_entry_point_is_not_welcomes_copy() {
        assert!(
            !project_main_rs("my_app").contains("entry!(welcome)"),
            "the welcome copy must not leak into a differently-named project"
        );
    }

    /// `entry!` and `boot::run` live in the `idealyst` facade, so a
    /// scaffold that doesn't depend on it emits a `src/main.rs` that
    /// cannot resolve its own first token.
    #[test]
    fn regression_scaffold_manifest_depends_on_the_facade() {
        let source = FrameworkSource::Workspace { root: PathBuf::from("/framework") };
        let manifest = project_cargo_toml("my-app", "My App", "com.example.my_app", &source);
        assert!(
            manifest.contains("idealyst = { path = \"/framework/crates/idealyst\" }"),
            "the facade must be a dependency of every scaffolded project: {manifest}"
        );
    }

    /// A scaffolded project's `dev-session` feature list must name every
    /// framework feature an `idealyst dev --web` build turns on, in both
    /// modes. It named only the local-mode ones, so runtime-server
    /// mode's `idealyst/runtime-server` (and `dev-client`
    /// with it) went unlocked: every wire-mode build re-resolved it from
    /// the registry and warned about it. Read from the same functions the
    /// dev command builds with, so a feature added there fails here until
    /// the template names it.
    #[test]
    fn regression_scaffold_dev_session_covers_both_web_dev_modes() {
        let source = FrameworkSource::Workspace { root: PathBuf::from("/framework") };
        let manifest = project_cargo_toml("my-app", "My App", "com.example.my_app", &source);
        let line = manifest
            .lines()
            .find(|l| l.starts_with("dev-session = ["))
            .expect("the scaffold declares dev-session");
        let mut wanted: Vec<String> = crate::cmd::dev::web_dev_features_with(false, true);
        wanted.extend(crate::cmd::dev::wire_web_features());
        // build-web adds `idealyst/hydrate` itself to every dev bundle.
        wanted.push("hydrate".to_string());
        for f in wanted {
            let spec = if f.contains('/') { f.clone() } else { format!("idealyst/{f}") };
            assert!(line.contains(&format!("\"{spec}\"")), "dev-session must name `{spec}`: {line}");
        }
    }

    fn scaffold_library(name: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let source = FrameworkSource::Workspace { root: root.canonicalize().expect("workspace root") };
        write(dir.path(), name, Kind::Library, &source, None).expect("scaffold library");
        dir
    }

    fn code_lines(src: &str) -> impl Iterator<Item = &str> {
        src.lines().map(str::trim).filter(|l| !l.starts_with("//") && !l.starts_with('#'))
    }

    /// The library scaffold's web leaf was written against `web-sys`:
    /// `mount` returned `web_sys::Node`, but `WebBackend`'s node type is
    /// `web_glue::dom::Node`, so a fresh `idealyst new --lib` failed to
    /// build for wasm32 (E0271). Fixing the types alone would still be
    /// wrong — any crate linking wasm-bindgen puts every app using the
    /// library into the hybrid build.
    #[test]
    fn regression_library_web_leaf_builds_on_web_glue_not_web_sys() {
        let dir = scaffold_library("my-widget");
        let web_rs = fs::read_to_string(dir.path().join("src/web.rs")).unwrap();
        let manifest = fs::read_to_string(dir.path().join("Cargo.toml")).unwrap();

        assert!(web_rs.contains("-> web_glue::dom::Node"), "{web_rs}");
        for line in code_lines(&web_rs) {
            assert!(!line.contains("web_sys") && !line.contains("wasm_bindgen"), "web.rs: {line}");
        }
        assert!(manifest.contains("web-glue = { path = "), "{manifest}");
        for line in code_lines(&manifest) {
            assert!(
                !line.starts_with("web-sys") && !line.starts_with("wasm-bindgen"),
                "Cargo.toml: {line}"
            );
        }
    }

    /// A path-sourced scaffold outside the framework checkout must still
    /// resolve: the framework crates it points at name the `idealyst`
    /// registry on their own deps.
    #[test]
    fn regression_path_sourced_scaffold_defines_the_registry() {
        let dir = scaffold_library("my-widget");
        let config = fs::read_to_string(dir.path().join(".cargo/config.toml"))
            .expect("a path-sourced scaffold writes .cargo/config.toml");
        assert!(config.contains("[registries.idealyst]"), "{config}");
    }

    fn scaffold_app() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let root = root.canonicalize().expect("workspace root");
        let source = FrameworkSource::Workspace { root: root.clone() };
        write(dir.path(), "my-app", Kind::Project, &source, None).expect("scaffold app");
        (dir, root)
    }

    /// `idealyst dev` lints the project as it starts, so a fresh
    /// `idealyst init` app opened with seven `theme-only` warnings: the
    /// welcome source hard-coded colours and sizes outside `brand.rs`.
    #[test]
    fn regression_generated_app_is_lint_clean_4041() {
        let (dir, _root) = scaffold_app();
        let run = lint::lint_path(dir.path(), &lint::Config::default());
        assert!(run.files_scanned > 10, "linted the generated sources: {}", run.files_scanned);
        assert!(run.parse_errors.is_empty(), "{:?}", run.parse_errors);
        let found: Vec<_> = run
            .diagnostics
            .iter()
            .map(|d| format!("{}:{} [{}] {}", d.file.display(), d.line_start, d.rule, d.message))
            .collect();
        assert!(found.is_empty(), "{found:#?}");
    }

    /// A generated app built against this checkout compiles with no
    /// warnings at all — in its own code (including what the framework's
    /// macros expand into it) and in the framework crates, which a
    /// path dependency reports and a registry one caps. Checked for the
    /// host and wasm32, each with and without `dev-session` (the features
    /// `idealyst dev` turns on): a warning in cfg-gated code shows in only
    /// some of the four.
    ///
    /// Also covers framework warnings in path-dependency builds (#4071).
    #[test]
    #[ignore = "compiles the framework for the host and wasm32; run with --ignored"]
    fn regression_generated_app_compiles_without_warnings_4041() {
        let (dir, root) = scaffold_app();
        for target in [None, Some("wasm32-unknown-unknown")] {
            for features in [None, Some("dev-session")] {
                let mut cmd = std::process::Command::new(env!("CARGO"));
                cmd.args(["check", "--message-format=json"])
                    .current_dir(dir.path())
                    .env("CARGO_TARGET_DIR", root.join("target/scaffold-app-check"));
                if let Some(t) = target {
                    cmd.args(["--target", t]);
                }
                if let Some(f) = features {
                    cmd.args(["--features", f]);
                }
                let out = cmd.output().expect("run cargo check");
                let variant = format!("target {target:?}, features {features:?}");
                assert!(
                    out.status.success(),
                    "cargo check ({variant}) failed:\n{}",
                    String::from_utf8_lossy(&out.stderr)
                );
                // Cargo replays cached diagnostics, so a warm target dir
                // still reports every warning.
                let warnings = rustc_warnings(&String::from_utf8_lossy(&out.stdout));
                assert!(warnings.is_empty(), "warnings ({variant}):\n{}", warnings.join("\n"));
            }
        }
    }

    /// The rendered rustc warnings in cargo's JSON message stream.
    fn rustc_warnings(messages: &str) -> Vec<String> {
        messages
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|m| m["reason"] == "compiler-message" && m["message"]["level"] == "warning")
            .map(|m| m["message"]["rendered"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    /// End to end: the generated library type-checks for the host and for
    /// wasm32 against this checkout. Slow (compiles the framework), so
    /// `--ignored` like the other scaffold/build E2Es.
    #[test]
    #[ignore = "compiles the framework for the host and wasm32; run with --ignored"]
    fn library_scaffold_builds_for_host_and_wasm32() {
        let dir = scaffold_library("my-widget");
        let target_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../target/scaffold-library-check");
        for target in [None, Some("wasm32-unknown-unknown")] {
            let mut cmd = std::process::Command::new(env!("CARGO"));
            cmd.arg("check").current_dir(dir.path()).env("CARGO_TARGET_DIR", &target_dir);
            if let Some(t) = target {
                cmd.args(["--target", t]);
            }
            let out = cmd.output().expect("run cargo check");
            assert!(
                out.status.success(),
                "cargo check ({target:?}) failed:\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
