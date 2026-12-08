//! canvas-native's default web graph carries no wasm-bindgen.
//!
//! A module that links wasm-bindgen builds in hybrid mode — the wasm-bindgen
//! CLI runs over it (docs/proposals/own-web-bindings.md). A wasm-bindgen or
//! web-sys dependency here would make every canvas app
//! (examples/whiteboard-demo, charts-demo) a hybrid build for nothing, so
//! this pins that the wasm32 graph stays free of them. canvas-vello, which
//! is on wgpu, crosses its web-sys canvas into web-glue itself.
#![cfg(not(target_arch = "wasm32"))]

use std::process::Command;

fn wasm32_tree() -> String {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["tree", "-p", "canvas-native", "--target", "wasm32-unknown-unknown", "-e", "normal", "--offline"]);
    let out = cmd.output().expect("run cargo tree");
    assert!(out.status.success(), "cargo tree failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn regression_the_web_graph_links_no_wasm_bindgen() {
    let tree = wasm32_tree();
    for banned in ["wasm-bindgen ", "web-sys ", "js-sys "] {
        assert!(!tree.contains(banned), "canvas-native's wasm32 graph has {banned}:\n{tree}");
    }
}
