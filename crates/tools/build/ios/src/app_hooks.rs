//! Which registration hooks an app crate exports, read from its source.
//!
//! An app has ONE registration hook every target calls:
//!
//! ```ignore
//! pub fn register_scene_extensions<H: runtime_core::AllCaps + 'static>(
//!     registry: &mut runtime_core::Registry<H>,
//! ) { codeblock::register(registry); }
//! ```
//!
//! Apps written before it also export per-target hooks —
//! `register_ssr_scene_handlers` (SSR/SSG, behind an `ssr` feature) and
//! `register_scene_extensions_recorder` (the runtime-server sidecar,
//! behind a `sidecar` feature). For one release the SSR and sidecar
//! wrappers keep calling such a hook when the app still exports it, and
//! call `register_scene_extensions` otherwise.
//!
//! **How a hook is detected.** At wrapper-generation time the app's lib
//! root (`[lib] path`, default `src/lib.rs`) is parsed with `syn`, and the
//! hook counts as exported when a TOP-LEVEL item there is a `pub fn` with
//! that name, or a `pub use` whose last segment is that name or renames to
//! it (`pub use codeblock::register as register_ssr_scene_handlers;`).
//! `cfg` attributes are not evaluated: the wrapper enables the feature that
//! gates the hook, so an item present in source is present in the build.
//! A hook produced by a macro, or re-exported through a glob, is not seen;
//! such an app gets the one-hook call, which is the call it should migrate
//! to anyway. Source that does not parse counts as exporting nothing (cargo
//! reports the real error when the wrapper builds).
//!
//! Features are read from the app's `[features]` table, so a wrapper only
//! enables `ssr` / `sidecar` on an app that declares it — a one-hook app
//! needs neither.

use std::path::{Path, PathBuf};

/// The one hook every target calls.
pub const ONE_HOOK: &str = "register_scene_extensions";
/// The SSR/SSG hook apps exported before the one hook. Still called when
/// present, for one release.
pub const LEGACY_SSR_HOOK: &str = "register_ssr_scene_handlers";
/// The runtime-server recorder hook apps exported before the one hook.
/// Still called when present, for one release.
pub const LEGACY_RECORDER_HOOK: &str = "register_scene_extensions_recorder";

/// The app's lib root: `[lib] path` from its manifest, else `src/lib.rs`.
pub fn lib_root(project_dir: &Path) -> PathBuf {
    let manifest = std::fs::read_to_string(project_dir.join("Cargo.toml")).ok();
    let path = manifest
        .as_deref()
        .and_then(|raw| toml::from_str::<toml::Value>(raw).ok())
        .and_then(|v| v.get("lib")?.get("path")?.as_str().map(str::to_owned));
    project_dir.join(path.unwrap_or_else(|| "src/lib.rs".to_owned()))
}

/// Does the app crate at `project_dir` export a hook named `name` from its
/// lib root? See the module docs for what counts.
pub fn exports_hook(project_dir: &Path, name: &str) -> bool {
    let Ok(source) = std::fs::read_to_string(lib_root(project_dir)) else {
        return false;
    };
    source_exports_hook(&source, name)
}

/// [`exports_hook`] over source text (the pure core, for tests).
pub fn source_exports_hook(source: &str, name: &str) -> bool {
    let Ok(file) = syn::parse_file(source) else {
        return false;
    };
    file.items.iter().any(|item| match item {
        syn::Item::Fn(f) => is_pub(&f.vis) && f.sig.ident == name,
        syn::Item::Use(u) => is_pub(&u.vis) && use_tree_exports(&u.tree, name),
        _ => false,
    })
}

fn is_pub(vis: &syn::Visibility) -> bool {
    matches!(vis, syn::Visibility::Public(_))
}

fn use_tree_exports(tree: &syn::UseTree, name: &str) -> bool {
    match tree {
        syn::UseTree::Path(p) => use_tree_exports(&p.tree, name),
        syn::UseTree::Name(n) => n.ident == name,
        syn::UseTree::Rename(r) => r.rename == name,
        syn::UseTree::Group(g) => g.items.iter().any(|t| use_tree_exports(t, name)),
        syn::UseTree::Glob(_) => false,
    }
}

/// Does the app's `[features]` table declare `feature`?
pub fn declares_feature(project_dir: &Path, feature: &str) -> bool {
    std::fs::read_to_string(project_dir.join("Cargo.toml"))
        .ok()
        .and_then(|raw| toml::from_str::<toml::Value>(&raw).ok())
        .and_then(|v| v.get("features")?.get(feature).map(|_| ()))
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pub_fn_exports_the_hook() {
        let src = "#[cfg(feature = \"ssr\")]\npub fn register_ssr_scene_handlers(r: &mut R) {}";
        assert!(source_exports_hook(src, LEGACY_SSR_HOOK));
        assert!(!source_exports_hook(src, LEGACY_RECORDER_HOOK));
    }

    #[test]
    fn a_renaming_pub_use_exports_the_hook() {
        let src = "pub use codeblock::register as register_ssr_scene_handlers;";
        assert!(source_exports_hook(src, LEGACY_SSR_HOOK));
        let grouped = "pub use reg::{other, register_scene_extensions_recorder};";
        assert!(source_exports_hook(grouped, LEGACY_RECORDER_HOOK));
    }

    #[test]
    fn private_items_comments_and_nested_modules_do_not_count() {
        let src = "// pub fn register_ssr_scene_handlers() {}\n\
                   fn register_ssr_scene_handlers() {}\n\
                   mod inner { pub fn register_scene_extensions_recorder() {} }\n\
                   pub use helpers::*;";
        assert!(!source_exports_hook(src, LEGACY_SSR_HOOK));
        assert!(!source_exports_hook(src, LEGACY_RECORDER_HOOK));
    }

    #[test]
    fn unparsable_source_exports_nothing() {
        assert!(!source_exports_hook("pub fn register_ssr_scene_handlers(", LEGACY_SSR_HOOK));
    }

    #[test]
    fn reads_the_lib_path_and_features_from_the_manifest() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"a\"\n[lib]\npath = \"app/root.rs\"\n[features]\nssr = []\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.path().join("app")).unwrap();
        std::fs::write(
            dir.path().join("app/root.rs"),
            "pub fn register_scene_extensions_recorder() {}",
        )
        .unwrap();
        assert!(exports_hook(dir.path(), LEGACY_RECORDER_HOOK));
        assert!(declares_feature(dir.path(), "ssr"));
        assert!(!declares_feature(dir.path(), "sidecar"));
    }
}
