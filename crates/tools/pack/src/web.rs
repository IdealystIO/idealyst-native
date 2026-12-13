//! The `web` step: a `.wasm` cargo built for `wasm32-unknown-unknown` →
//! a page that loads.
//!
//! The module cargo links does not load on its own: backend-web's JS
//! bindings ride inside it in a custom section, and its imports name
//! functions no browser supplies until the glue pass pulls them out
//! (`build_web::own_glue`). [`package`] runs that pass and the rest of
//! `idealyst build --web`'s pipeline after the cargo build
//! (`build_web::package_wasm`, then `build_web::stage_web_bundle`), so
//! the output is the CLI's, byte for byte, given the same module.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

/// Whether to split the module at its lazy boundaries.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Split {
    /// Split when the module was linked with `--emit-relocs` (the
    /// splitter's input), otherwise keep lazy code in the main module.
    #[default]
    Auto,
    /// Split; the module must carry relocations.
    Always,
    /// Keep lazy code in the main module: each boundary resolves at once
    /// through an inline loader, which needs `--export-table`.
    Never,
}

#[derive(Clone, Debug, Default)]
pub struct WebOptions {
    /// The app's `Cargo.toml`. Default: the package in the current cargo
    /// workspace with a bin named after the `.wasm` (what `cargo run`'s
    /// runner sees).
    pub manifest_path: Option<PathBuf>,
    /// Where the bundle is staged. Default: `<stem>-web` beside the
    /// `.wasm`, inside cargo's target dir.
    pub out: Option<PathBuf>,
    /// Release passes (`wasm-opt -Oz`, a compact loader). Default: the
    /// `.wasm` sits under a `release` directory.
    pub release: Option<bool>,
    pub split: Split,
    pub gzip: bool,
    pub brotli: bool,
    /// Build and run the app's premint-dump bin of this name first, and
    /// link its stylesheet ([`crate::premint`]). The `.wasm` must have been
    /// built with `--cfg idealyst_premint`.
    pub premint_bin: Option<String>,
}

/// What [`package`] wrote.
#[derive(Debug)]
pub struct WebReport {
    /// The staged bundle: serve this directory.
    pub dir: PathBuf,
    /// The fingerprinted entry module under `dir/pkg/`.
    pub entry_js: String,
    /// Whether the module was split at its lazy boundaries.
    pub split: bool,
}

/// The app a `.wasm` belongs to.
#[derive(Debug)]
pub struct App {
    pub project_dir: PathBuf,
    pub manifest: build_ios::Manifest,
}

/// Package `wasm` and stage the bundle. See the module docs.
pub fn package(wasm: &Path, opts: &WebOptions) -> Result<WebReport> {
    let wasm = std::fs::canonicalize(wasm).with_context(|| format!("no module at {}", wasm.display()))?;
    let stem = wasm
        .file_stem()
        .and_then(|s| s.to_str())
        .with_context(|| format!("{} has no file name", wasm.display()))?
        .to_string();
    let app = find_app(&stem, opts.manifest_path.as_deref())?;
    let bytes = std::fs::read(&wasm).with_context(|| format!("read {}", wasm.display()))?;
    let facts = LinkFacts::of(&bytes)?;
    let split = facts.decide(opts.split)?;
    let release = opts.release.unwrap_or_else(|| is_release_artifact(&wasm));

    let dir = wasm.parent().expect("a canonical file has a parent");
    let work_dir = dir.join("idealyst-pack").join(&stem);
    let pkg_dir = work_dir.join("pkg");
    let reporter = dev_events::Reporter::plain_stderr();
    build_web::package_wasm(&reporter, &wasm, &pkg_dir, &app.manifest.lib_name, release, split)?;
    if let Some(bin) = &opts.premint_bin {
        let css = crate::premint::run(&app.project_dir, bin)?;
        let path = pkg_dir.join(build_web::PREMINT_CSS_NAME);
        std::fs::write(&path, css).with_context(|| format!("write {}", path.display()))?;
    }

    let out = opts.out.clone().unwrap_or_else(|| dir.join(format!("{stem}-web")));
    let staged = build_web::stage_web_bundle(
        &reporter,
        &app.project_dir,
        &app.manifest,
        &pkg_dir,
        &out,
        &work_dir,
        &build_web::StageOptions { gzip: opts.gzip, brotli: opts.brotli, ..Default::default() },
    )?;
    Ok(WebReport { dir: staged.dir, entry_js: staged.entry_js, split })
}

/// A `.wasm` cargo wrote under a `release` profile directory
/// (`target/wasm32-unknown-unknown/release/app.wasm`).
pub fn is_release_artifact(wasm: &Path) -> bool {
    wasm.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "release")
}

/// Find the app whose bin cargo wrote as `<stem>.wasm`: the package at
/// `manifest_path`, or the one in the current workspace with a bin of
/// that name.
pub fn find_app(stem: &str, manifest_path: Option<&Path>) -> Result<App> {
    let project_dir = match manifest_path {
        Some(path) => path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_path_buf(),
        None => {
            let out = std::process::Command::new("cargo")
                .args(["metadata", "--no-deps", "--format-version", "1"])
                .stdin(std::process::Stdio::null())
                .output()
                .context("run cargo metadata to find the app")?;
            if !out.status.success() {
                bail!("cargo metadata failed: {}", String::from_utf8_lossy(&out.stderr).trim());
            }
            let meta: serde_json::Value = serde_json::from_slice(&out.stdout).context("parse cargo metadata")?;
            package_with_bin(&meta, stem).with_context(|| {
                format!("no package in this workspace has a bin named `{stem}`: pass --manifest-path")
            })?
        }
    };
    let project_dir = std::fs::canonicalize(&project_dir)
        .with_context(|| format!("resolve {}", project_dir.display()))?;
    let manifest = build_ios::parse_manifest(&project_dir)?;
    Ok(App { project_dir, manifest })
}

/// The directory of the package in `meta` (a `cargo metadata` document)
/// with a bin target named `bin`.
pub fn package_with_bin(meta: &serde_json::Value, bin: &str) -> Option<PathBuf> {
    meta["packages"].as_array()?.iter().find_map(|p| {
        let has_bin = p["targets"].as_array()?.iter().any(|t| {
            t["name"] == bin && t["kind"].as_array().is_some_and(|k| k.iter().any(|k| k == "bin"))
        });
        has_bin.then(|| Path::new(p["manifest_path"].as_str()?).parent().map(Path::to_path_buf)).flatten()
    })
}

/// What the module's link args left in it, which decides how it can be
/// packaged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LinkFacts {
    /// Relocation sections (`--emit-relocs`): the splitter's input.
    pub relocs: bool,
    /// The function table is exported (`--export-table`): what the
    /// inline loader reaches lazy code through.
    pub exports_table: bool,
    /// Lazy boundaries (`#[wasm_split]` imports).
    pub lazy_boundaries: usize,
}

impl LinkFacts {
    pub fn of(wasm: &[u8]) -> Result<Self> {
        use wasmparser::{ExternalKind, Parser, Payload};
        let mut facts = LinkFacts::default();
        for payload in Parser::new(0).parse_all(wasm) {
            match payload.context("parse the module")? {
                Payload::CustomSection(s) if s.name().starts_with("reloc.") => facts.relocs = true,
                Payload::ImportSection(reader) => {
                    for import in reader {
                        if import.context("parse an import")?.module == "./__wasm_split.js" {
                            facts.lazy_boundaries += 1;
                        }
                    }
                }
                Payload::ExportSection(reader) => {
                    for export in reader {
                        if export.context("parse an export")?.kind == ExternalKind::Table {
                            facts.exports_table = true;
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(facts)
    }

    /// Whether to split, or why the module cannot be packaged as asked.
    pub fn decide(&self, split: Split) -> Result<bool> {
        let split = match split {
            Split::Always if !self.relocs => bail!(
                "this module cannot be split: it was linked without relocations. Add \
                 `\"-C\", \"link-arg=--emit-relocs\"` to the wasm32 target's `rustflags` in \
                 .cargo/config.toml (see docs/web-without-cli.md)"
            ),
            Split::Always => true,
            Split::Never => false,
            Split::Auto => self.relocs,
        };
        if !split && self.lazy_boundaries > 0 && !self.exports_table {
            bail!(
                "this module has {} lazy boundar{} and is not being split, so it loads them \
                 through its function table, which it does not export. Add \
                 `\"-C\", \"link-arg=--export-table\"` (or `--emit-relocs`, to split) to the \
                 wasm32 target's `rustflags` in .cargo/config.toml (see docs/web-without-cli.md)",
                self.lazy_boundaries,
                if self.lazy_boundaries == 1 { "y" } else { "ies" },
            );
        }
        Ok(split)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module with the given custom sections, lazy-boundary imports and
    /// (optionally) an exported function table.
    fn module(custom: &[&str], split_imports: usize, export_table: bool) -> Vec<u8> {
        use wasm_encoder::{
            CustomSection, EntityType, ExportKind, ExportSection, ImportSection, Module, RefType,
            TableSection, TableType, TypeSection,
        };
        let mut m = Module::new();
        let mut types = TypeSection::new();
        types.ty().function([], []);
        m.section(&types);
        let mut imports = ImportSection::new();
        for i in 0..split_imports {
            imports.import("./__wasm_split.js", &format!("__wasm_split_load_{i}"), EntityType::Function(0));
        }
        m.section(&imports);
        let mut tables = TableSection::new();
        tables.table(TableType { element_type: RefType::FUNCREF, minimum: 1, maximum: None, table64: false, shared: false });
        m.section(&tables);
        if export_table {
            let mut exports = ExportSection::new();
            exports.export("__indirect_function_table", ExportKind::Table, 0);
            m.section(&exports);
        }
        for name in custom {
            m.section(&CustomSection { name: (*name).into(), data: (&[][..]).into() });
        }
        m.finish()
    }

    #[test]
    fn relocations_decide_a_split_and_lazy_code_needs_the_table_otherwise() {
        let relocated = LinkFacts::of(&module(&["reloc.CODE"], 2, false)).unwrap();
        assert_eq!(relocated, LinkFacts { relocs: true, exports_table: false, lazy_boundaries: 2 });
        assert!(relocated.decide(Split::Auto).unwrap(), "relocations: split");
        assert!(relocated.decide(Split::Never).is_err(), "kept inline, lazy code needs the table");

        let inline = LinkFacts::of(&module(&[], 2, true)).unwrap();
        assert!(!inline.decide(Split::Auto).unwrap(), "no relocations: inline loader");
        let err = inline.decide(Split::Always).unwrap_err().to_string();
        assert!(err.contains("--emit-relocs"), "names the link arg to add: {err}");

        let bare = LinkFacts::of(&module(&[], 1, false)).unwrap();
        let err = bare.decide(Split::Auto).unwrap_err().to_string();
        assert!(err.contains("--export-table"), "names the link arg to add: {err}");

        let plain = LinkFacts::of(&module(&[], 0, false)).unwrap();
        assert!(!plain.decide(Split::Auto).unwrap(), "no lazy code: nothing needed");
    }

    #[test]
    fn the_app_is_the_package_with_a_bin_named_after_the_module() {
        let meta = serde_json::json!({"packages": [
            {"manifest_path": "/w/lib/Cargo.toml", "targets": [{"name": "my-app", "kind": ["lib"]}]},
            {"manifest_path": "/w/app/Cargo.toml", "targets": [{"name": "my-app", "kind": ["bin"]}]},
        ]});
        assert_eq!(package_with_bin(&meta, "my-app"), Some(PathBuf::from("/w/app")));
        assert_eq!(package_with_bin(&meta, "other"), None);
    }

    #[test]
    fn a_module_under_release_gets_the_release_passes() {
        assert!(is_release_artifact(Path::new("/t/wasm32-unknown-unknown/release/app.wasm")));
        assert!(!is_release_artifact(Path::new("/t/wasm32-unknown-unknown/debug/app.wasm")));
    }
}
