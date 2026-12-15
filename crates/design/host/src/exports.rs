//! Each component crate's public names, so generated code imports
//! `idea_ui::Button` rather than its defining module. The resolver is the
//! docs app's (it walks each crate's module tree from `src/lib.rs`,
//! following `pub use` chains, globs and renames), shared by path as the
//! docs app's own build script shares it.

use std::path::Path;

use design_model::Vocabulary;

#[allow(dead_code)]
#[path = "../../../tools/docs-app/src/source_extract.rs"]
mod source_extract;

/// Fill `vocab.exports` from the sources of its components' crates.
/// Component files the catalog records relative to a workspace are
/// resolved against `root` and its ancestors.
pub fn fill(vocab: &mut Vocabulary, root: &Path) {
    crate::server_fns::fill(vocab, root);
    let components: Vec<serde_json::Value> = vocab
        .components
        .iter()
        .map(|c| serde_json::json!({"module_path": c.module_path, "file": c.file}))
        .collect();
    let (exports, _) = source_extract::crate_exports(&serde_json::json!({ "components": components }), root);
    vocab.exports = exports.into_iter().map(|(krate, e)| (krate, e.public)).collect();
}
