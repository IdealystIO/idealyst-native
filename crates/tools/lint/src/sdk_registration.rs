//! `unregistered-sdk`: a payload SDK in the app's dependencies that its
//! registration hook never registers.
//!
//! An SDK that ships a scene payload (a code block, a table, a canvas, …)
//! needs its handler installed in the app's ONE registration hook,
//! `register_scene_extensions`, which every target calls — the web and
//! native boots, the SSR/SSG wrapper, the dev recorder, and a hand-written
//! entry point. Forgetting one compiles fine and panics at realize, and
//! only on the target where the payload first appears. This rule moves
//! that failure to lint time, by name.
//!
//! Unlike the per-file rules this is a CRATE-level check: it reads the
//! crate's `Cargo.toml` for dependencies and every `.rs` file under its
//! `src/` for the hook. It runs from [`lint_path`](crate::lint_path) on
//! each crate found under the linted directory that is an app — one with
//! `[package.metadata.idealyst]`, or one that defines the hook.
//!
//! **What counts as registered.** The hook is every top-level-or-nested
//! `fn register_scene_extensions`, or a `use … as register_scene_extensions`
//! (`pub use codeblock::register as register_scene_extensions;`). An SDK is
//! registered when its crate path (the dependency key, `-` → `_`) appears
//! in a hook's body — directly, or in the body of a local fn the hook
//! calls, followed transitively. Each definition of the hook is checked on
//! its own, since a cfg-split hook that misses an SDK on one target is
//! exactly the bug. Macro-generated hooks are not seen.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};
use quote::ToTokens;

use crate::config::{Config, Level, Suppressions};
use crate::diagnostic::{Diagnostic, Severity};
use crate::source_map::SourceMap;

/// Rule id.
pub(crate) const RULE: &str = "unregistered-sdk";

/// The app's one registration hook.
const HOOK: &str = "register_scene_extensions";

/// One SDK (or SDK family) that ships scene payloads.
struct PayloadSdk {
    /// Dependency packages that bring the payload into the app.
    packages: &'static [&'static str],
    /// Packages whose `register` installs a handler for it; registering
    /// any one satisfies the family.
    registrars: &'static [&'static str],
    /// For an SDK whose payload is one optional item among non-rendering
    /// APIs: the item names that put the payload in a tree. The SDK is
    /// checked only when one of them appears in the crate's source. Empty
    /// means every use of the SDK renders its payload.
    payload_items: &'static [&'static str],
}

/// Every SDK in this repo whose payloads need a handler registered. Kept
/// in step with `crates/sdk/client/*`: an SDK that adds a scene payload
/// adds a row here.
const PAYLOAD_SDKS: &[PayloadSdk] = &[
    PayloadSdk { packages: &["svg"], registrars: &["svg"], payload_items: &[] },
    PayloadSdk { packages: &["maps"], registrars: &["maps"], payload_items: &[] },
    PayloadSdk { packages: &["video"], registrars: &["video"], payload_items: &[] },
    PayloadSdk { packages: &["form"], registrars: &["form"], payload_items: &[] },
    PayloadSdk { packages: &["codeblock"], registrars: &["codeblock"], payload_items: &[] },
    PayloadSdk { packages: &["markdown"], registrars: &["markdown"], payload_items: &[] },
    PayloadSdk { packages: &["webview"], registrars: &["webview"], payload_items: &[] },
    PayloadSdk { packages: &["toolbar"], registrars: &["toolbar"], payload_items: &[] },
    PayloadSdk { packages: &["pull-refresh"], registrars: &["pull-refresh"], payload_items: &[] },
    PayloadSdk { packages: &["table"], registrars: &["table"], payload_items: &[] },
    PayloadSdk { packages: &["rich-text"], registrars: &["rich-text"], payload_items: &[] },
    // The canvas payload lives in canvas-core (re-exported by `canvas`);
    // its handlers live in the two renderer crates.
    PayloadSdk {
        packages: &["canvas", "canvas-core", "canvas-native", "canvas-vello"],
        registrars: &["canvas-native", "canvas-vello"],
        payload_items: &[],
    },
    PayloadSdk {
        packages: &["canvas3d", "canvas3d-core", "canvas3d-wgpu"],
        registrars: &["canvas3d-wgpu"],
        payload_items: &[],
    },
    // Capture is plain API; only `PrivateLayer` (a capture-excluded
    // overlay) is a scene payload.
    PayloadSdk {
        packages: &["screen-recorder"],
        registrars: &["screen-recorder"],
        payload_items: &["PrivateLayer"],
    },
];

/// A dependency as the app names it: the key it writes in code
/// (`-` → `_`) and the package it resolves to (`package = "…"` renames).
struct Dep {
    package: String,
    ident: String,
    /// The `Cargo.toml` line declaring it (1-based), for the location of a
    /// warning that has no hook to point at.
    line: usize,
}

/// Dependencies from `[dependencies]` and every `[target.*.dependencies]`.
fn dependencies(cargo_toml: &str) -> Vec<Dep> {
    let Ok(value) = toml::from_str::<toml::Value>(cargo_toml) else {
        return Vec::new();
    };
    let mut tables = Vec::new();
    if let Some(t) = value.get("dependencies").and_then(|d| d.as_table()) {
        tables.push(t);
    }
    if let Some(targets) = value.get("target").and_then(|t| t.as_table()) {
        for target in targets.values() {
            if let Some(t) = target.get("dependencies").and_then(|d| d.as_table()) {
                tables.push(t);
            }
        }
    }
    let mut out = Vec::new();
    for table in tables {
        for (key, spec) in table {
            let package = spec
                .get("package")
                .and_then(|p| p.as_str())
                .unwrap_or(key)
                .to_owned();
            let line = cargo_toml
                .lines()
                .position(|l| {
                    let l = l.trim_start();
                    l.strip_prefix(key.as_str())
                        .is_some_and(|rest| rest.trim_start().starts_with('=') || rest.starts_with('.'))
                })
                .map(|i| i + 1)
                .unwrap_or(1);
            out.push(Dep { package, ident: key.replace('-', "_"), line });
        }
    }
    out
}

/// Every identifier in a token stream, through groups (so a macro body's
/// tokens — `ui! { … }`, `cfg_if!` — count too).
fn idents_into(tokens: TokenStream, out: &mut BTreeSet<String>) {
    for tt in tokens {
        match tt {
            TokenTree::Ident(i) => {
                out.insert(i.to_string());
            }
            TokenTree::Group(g) => idents_into(g.stream(), out),
            _ => {}
        }
    }
}

/// One definition of the hook, with where it is.
struct HookDef {
    file: PathBuf,
    span: proc_macro2::Span,
    idents: BTreeSet<String>,
}

/// What the crate's source says: its local fns (name → idents in their
/// bodies, unioned across same-named fns) and its hook definitions.
#[derive(Default)]
struct CrateSource {
    fns: BTreeMap<String, BTreeSet<String>>,
    hooks: Vec<HookDef>,
    /// Every identifier anywhere in the crate's source.
    all_idents: BTreeSet<String>,
}

impl CrateSource {
    fn mentions(&self, ident: &str) -> bool {
        self.all_idents.contains(ident)
    }

    fn scan(&mut self, path: &Path, file: &syn::File) {
        idents_into(file.to_token_stream(), &mut self.all_idents);
        for item in &file.items {
            self.scan_item(path, item);
        }
    }

    fn scan_item(&mut self, path: &Path, item: &syn::Item) {
        match item {
            syn::Item::Fn(f) => {
                let mut idents = BTreeSet::new();
                idents_into(f.block.to_token_stream(), &mut idents);
                if f.sig.ident == HOOK {
                    self.hooks.push(HookDef {
                        file: path.to_path_buf(),
                        span: f.sig.ident.span(),
                        idents: idents.clone(),
                    });
                }
                self.fns.entry(f.sig.ident.to_string()).or_default().extend(idents);
            }
            syn::Item::Use(u) => {
                if let Some(span) = renames_to_hook(&u.tree) {
                    let mut idents = BTreeSet::new();
                    idents_into(u.tree.to_token_stream(), &mut idents);
                    self.hooks.push(HookDef { file: path.to_path_buf(), span, idents });
                }
            }
            syn::Item::Mod(m) => {
                if let Some((_, items)) = &m.content {
                    for item in items {
                        self.scan_item(path, item);
                    }
                }
            }
            _ => {}
        }
    }

    /// The hook's idents plus those of every local fn it reaches.
    fn reach(&self, hook: &HookDef) -> BTreeSet<String> {
        let mut seen = hook.idents.clone();
        let mut queue: Vec<String> = seen.iter().cloned().collect();
        let mut visited = BTreeSet::new();
        while let Some(name) = queue.pop() {
            if name == HOOK || !visited.insert(name.clone()) {
                continue;
            }
            if let Some(body) = self.fns.get(&name) {
                for id in body {
                    if seen.insert(id.clone()) {
                        queue.push(id.clone());
                    }
                }
            }
        }
        seen
    }
}

/// `Some(span)` if this use tree renames something to the hook.
fn renames_to_hook(tree: &syn::UseTree) -> Option<proc_macro2::Span> {
    match tree {
        syn::UseTree::Path(p) => renames_to_hook(&p.tree),
        syn::UseTree::Rename(r) if r.rename == HOOK => Some(r.rename.span()),
        syn::UseTree::Name(n) if n.ident == HOOK => Some(n.ident.span()),
        syn::UseTree::Group(g) => g.items.iter().find_map(renames_to_hook),
        _ => None,
    }
}

/// Check one crate: `cargo_toml` is its manifest text at `manifest_path`,
/// `files` its source files. The pure core of [`check_crate`].
pub(crate) fn check_sources(
    cargo_toml: &str,
    manifest_path: &Path,
    files: &[(PathBuf, String)],
    config: &Config,
) -> Vec<Diagnostic> {
    let severity = match config.level_for(RULE) {
        Level::Off => return Vec::new(),
        Level::Warn => Severity::Warn,
        Level::Error => Severity::Error,
    };
    let deps = dependencies(cargo_toml);
    let mut source = CrateSource::default();
    for (path, text) in files {
        if let Ok(file) = syn::parse_file(text) {
            source.scan(path, &file);
        }
    }
    let is_app = cargo_toml.contains("[package.metadata.idealyst") || !source.hooks.is_empty();
    if !is_app {
        return Vec::new();
    }

    let mut out = Vec::new();
    for sdk in PAYLOAD_SDKS {
        let Some(present) = deps.iter().find(|d| sdk.packages.contains(&d.package.as_str())) else {
            continue;
        };
        if !sdk.payload_items.is_empty() && !sdk.payload_items.iter().any(|item| source.mentions(item)) {
            continue;
        }
        // The idents that register this SDK: the app's own key for each
        // registrar package it depends on, else the registrar's default
        // crate name (the call the advice suggests adding, with its dep).
        let registrar_idents: Vec<String> = sdk
            .registrars
            .iter()
            .map(|pkg| {
                deps.iter()
                    .find(|d| d.package == *pkg)
                    .map(|d| d.ident.clone())
                    .unwrap_or_else(|| pkg.replace('-', "_"))
            })
            .collect();
        let call = format!("{}::register(registry)", registrar_idents[0]);
        let needs_dep = !deps.iter().any(|d| sdk.registrars.contains(&d.package.as_str()));
        let dep_note = if needs_dep {
            format!(" (add the `{}` dependency for it)", sdk.registrars[0])
        } else {
            String::new()
        };

        if source.hooks.is_empty() {
            out.push(cargo_diagnostic(
                cargo_toml,
                manifest_path,
                present.line,
                severity,
                format!(
                    "`{}` ships a scene payload, but this app has no `{HOOK}` to register it in",
                    present.package
                ),
                format!(
                    "add `pub fn {HOOK}<H: runtime_core::AllCaps + 'static>(registry: &mut \
                     runtime_core::Registry<H>) {{ {call}; }}`{dep_note} — every target calls it"
                ),
            ));
            continue;
        }
        for hook in &source.hooks {
            let reached = source.reach(hook);
            if registrar_idents.iter().any(|id| reached.contains(id)) {
                continue;
            }
            let text = files
                .iter()
                .find(|(p, _)| p == &hook.file)
                .map(|(_, t)| t.as_str())
                .unwrap_or("");
            if let Some(d) = source_diagnostic(
                text,
                &hook.file,
                hook.span,
                severity,
                format!(
                    "`{}` ships a scene payload that `{HOOK}` never registers — it panics at \
                     realize on any target that shows one",
                    present.package
                ),
                format!("call `{call}` from `{HOOK}`{dep_note}"),
            ) {
                out.push(d);
            }
        }
    }
    out
}

fn source_diagnostic(
    text: &str,
    file: &Path,
    span: proc_macro2::Span,
    severity: Severity,
    message: String,
    help: String,
) -> Option<Diagnostic> {
    let map = SourceMap::new(text);
    let (start, end) = (span.start(), span.end());
    if Suppressions::parse(text).suppresses(RULE, start.line) {
        return None;
    }
    Some(Diagnostic {
        rule: RULE,
        severity,
        message,
        help: Some(help),
        file: file.to_path_buf(),
        line_start: start.line,
        col_start: start.column + 1,
        line_end: end.line,
        col_end: end.column + 1,
        byte_start: map.byte_offset(start),
        byte_end: map.byte_offset(end),
        source_line: map.line_text(start.line).to_string(),
    })
}

fn cargo_diagnostic(
    cargo_toml: &str,
    manifest_path: &Path,
    line: usize,
    severity: Severity,
    message: String,
    help: String,
) -> Diagnostic {
    let map = SourceMap::new(cargo_toml);
    let source_line = map.line_text(line).to_string();
    let start = proc_macro2::LineColumn { line, column: 0 };
    let end = proc_macro2::LineColumn { line, column: source_line.chars().count() };
    Diagnostic {
        rule: RULE,
        severity,
        message,
        help: Some(help),
        file: manifest_path.to_path_buf(),
        line_start: line,
        col_start: 1,
        line_end: line,
        col_end: end.column + 1,
        byte_start: map.byte_offset(start),
        byte_end: map.byte_offset(end),
        source_line,
    }
}

/// Check the crate whose manifest is `crate_dir/Cargo.toml`, reading its
/// `src/` tree. Returns nothing for a crate that isn't an app.
pub fn check_crate(crate_dir: &Path, config: &Config) -> Vec<Diagnostic> {
    let manifest_path = crate_dir.join("Cargo.toml");
    let Ok(cargo_toml) = std::fs::read_to_string(&manifest_path) else {
        return Vec::new();
    };
    if !cargo_toml.contains("[package]") {
        return Vec::new();
    }
    let files: Vec<(PathBuf, String)> = crate::engine::discover_rs_files(&crate_dir.join("src"))
        .into_iter()
        .filter_map(|p| std::fs::read_to_string(&p).ok().map(|t| (p, t)))
        .collect();
    check_sources(&cargo_toml, &manifest_path, &files, config)
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP_TOML: &str = "[package]\nname = \"app\"\n\n[dependencies]\ncodeblock = { workspace = true }\ntable = \"1\"\n\n[package.metadata.idealyst.app]\nname = \"App\"\n";

    fn run(cargo_toml: &str, lib_rs: &str) -> Vec<Diagnostic> {
        check_sources(
            cargo_toml,
            Path::new("Cargo.toml"),
            &[(PathBuf::from("src/lib.rs"), lib_rs.to_owned())],
            &Config::default(),
        )
    }

    #[test]
    fn warns_by_name_for_an_sdk_the_hook_leaves_out() {
        let diags = run(
            APP_TOML,
            "pub fn register_scene_extensions<H>(registry: &mut Registry<H>) {\n    codeblock::register(registry);\n}\n",
        );
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert_eq!(diags[0].rule, RULE);
        assert_eq!(diags[0].severity, Severity::Warn);
        assert!(diags[0].message.contains("`table`"), "{}", diags[0].message);
        assert_eq!(diags[0].help.as_deref(), Some("call `table::register(registry)` from `register_scene_extensions`"));
        assert_eq!(diags[0].line_start, 1, "points at the hook");
    }

    #[test]
    fn registrations_through_a_local_helper_and_a_use_alias_count() {
        let helper = "pub fn register_scene_extensions<H>(r: &mut Registry<H>) {\n    sdks(r);\n}\nfn sdks<H>(r: &mut Registry<H>) {\n    codeblock::register(r);\n    table::register(r);\n}\n";
        assert!(run(APP_TOML, helper).is_empty());
        let one_dep = "[package]\nname = \"app\"\n[dependencies]\ncodeblock = \"1\"\n";
        assert!(run(one_dep, "pub use codeblock::register as register_scene_extensions;\n").is_empty());
    }

    #[test]
    fn each_cfg_variant_of_the_hook_is_checked() {
        let src = "#[cfg(target_arch = \"wasm32\")]\npub fn register_scene_extensions<H>(r: &mut Registry<H>) {\n    codeblock::register(r);\n    table::register(r);\n}\n#[cfg(not(target_arch = \"wasm32\"))]\npub fn register_scene_extensions<H>(r: &mut Registry<H>) {\n    codeblock::register(r);\n}\n";
        let diags = run(APP_TOML, src);
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert_eq!(diags[0].line_start, 7, "the native variant misses table");
    }

    #[test]
    fn an_app_without_the_hook_is_told_at_its_dependency_line() {
        let diags = run(APP_TOML, "pub fn app() {}\n");
        assert_eq!(diags.len(), 2, "{diags:?}");
        assert_eq!(diags[0].file, Path::new("Cargo.toml"));
        assert_eq!(diags[0].line_start, 5, "the codeblock dependency line");
        assert!(diags[0].message.contains("no `register_scene_extensions`"), "{}", diags[0].message);
    }

    #[test]
    fn a_library_crate_is_not_an_app() {
        let lib_toml = "[package]\nname = \"widgets\"\n[dependencies]\ncodeblock = \"1\"\n";
        assert!(run(lib_toml, "pub fn widget() {}\n").is_empty());
    }

    #[test]
    fn canvas_needs_a_renderer_and_a_renamed_dep_is_followed() {
        let toml = "[package]\nname = \"app\"\n[dependencies]\ncanvas = \"1\"\npainter = { package = \"canvas-native\", version = \"1\" }\n";
        let missing = run(toml, "pub fn register_scene_extensions<H>(r: &mut Registry<H>) {}\n");
        assert_eq!(missing.len(), 1, "{missing:?}");
        assert_eq!(missing[0].help.as_deref(), Some("call `painter::register(registry)` from `register_scene_extensions`"));
        assert!(run(toml, "pub fn register_scene_extensions<H>(r: &mut Registry<H>) { painter::register(r); }\n").is_empty());

        let no_renderer = "[package]\nname = \"app\"\n[dependencies]\ncanvas = \"1\"\n";
        let diags = run(no_renderer, "pub fn register_scene_extensions<H>(r: &mut Registry<H>) {}\n");
        assert!(diags[0].help.as_deref().unwrap().contains("add the `canvas-native` dependency"), "{diags:?}");
    }

    #[test]
    fn screen_recorder_is_checked_only_where_a_private_layer_renders() {
        let toml = "[package]\nname = \"app\"\n[dependencies]\nscreen-recorder = \"1\"\n";
        let hook = "pub fn register_scene_extensions<H>(r: &mut Registry<H>) {}\n";
        assert!(run(toml, &format!("{hook}fn start() {{ ScreenRecorder::new(); }}\n")).is_empty());
        let diags = run(toml, &format!("{hook}fn overlay() {{ PrivateLayer(); }}\n"));
        assert_eq!(diags.len(), 1, "{diags:?}");
        assert!(diags[0].help.as_deref().unwrap().contains("screen_recorder::register"), "{diags:?}");
    }

    #[test]
    fn inline_disable_and_config_off_suppress() {
        let src = "// idealyst-lint-disable-next-line unregistered-sdk\npub fn register_scene_extensions<H>(r: &mut Registry<H>) {\n    codeblock::register(r);\n}\n";
        assert!(run(APP_TOML, src).is_empty());
    }
}
