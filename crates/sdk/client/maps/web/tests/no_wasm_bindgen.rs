//! maps-web's web graph carries no wasm-bindgen.
//!
//! A module that links wasm-bindgen builds in hybrid mode — the wasm-bindgen
//! CLI runs over it (docs/proposals/own-web-bindings.md). The leaf builds its
//! iframe through web-glue, so a Maps app on web stays in own mode; this pins
//! that no web-sys / wasm-bindgen dependency creeps back in.
#![cfg(not(target_arch = "wasm32"))]

use std::process::Command;

#[test]
fn regression_maps_web_links_no_wasm_bindgen() {
    let out = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tree", "-p", "maps-web", "--target", "wasm32-unknown-unknown", "-e", "normal", "--offline"])
        .output()
        .expect("run cargo tree");
    assert!(out.status.success(), "cargo tree failed: {}", String::from_utf8_lossy(&out.stderr));
    let tree = String::from_utf8(out.stdout).unwrap();
    for banned in ["wasm-bindgen ", "web-sys ", "js-sys "] {
        assert!(!tree.contains(banned), "maps-web's wasm32 graph has {banned}:\n{tree}");
    }
}
