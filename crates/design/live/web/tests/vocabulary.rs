//! The committed vocabulary is the kit's, trimmed to the settings screen's
//! components: regenerated here from the catalog of this build and
//! compared. `UPDATE_VOCABULARY=1` rewrites it.
#![cfg(not(target_arch = "wasm32"))]

use design_live_web::{trimmed, COMPONENTS, VOCABULARY};

#[test]
fn the_committed_vocabulary_is_the_kits() {
    let _ = idea_ui_layout::PageVariant::Content;
    let built = trimmed(design_host::vocabulary::build("demo"));
    assert_eq!(built.components.len(), COMPONENTS.len(), "every component the screen uses is in the kit");
    let json = serde_json::to_string_pretty(&built).unwrap() + "\n";
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/settings.vocabulary.json");
    if std::env::var_os("UPDATE_VOCABULARY").is_some() {
        std::fs::write(path, &json).unwrap();
        return;
    }
    assert!(VOCABULARY == json, "the kit's vocabulary changed: regenerate with UPDATE_VOCABULARY=1");
}
