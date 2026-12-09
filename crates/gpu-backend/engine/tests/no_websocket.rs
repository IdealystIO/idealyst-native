//! The engine's graph carries no WebSocket stack.
//!
//! The engine uses `net` only to GET remote images. `net`'s WebSocket is
//! its default `ws` feature, whose native arm is `tungstenite` plus a TLS
//! stack (about 50 crates on iOS), so the engine names `net` with
//! `default-features = false`. A `workspace = true` dependency would bring
//! the defaults back silently. This pins it on the desktop, iOS and
//! Android graphs.
#![cfg(not(target_arch = "wasm32"))]

use std::process::Command;

#[test]
fn regression_engine_graph_links_no_tungstenite() {
    for target in [
        "aarch64-apple-darwin",
        "aarch64-apple-ios",
        "aarch64-linux-android",
        "x86_64-unknown-linux-gnu",
    ] {
        let out = Command::new(env!("CARGO"))
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .args([
                "tree",
                "-p",
                "render-wgpu",
                "--target",
                target,
                "-e",
                "normal",
                "--offline",
            ])
            .output()
            .expect("run cargo tree");
        assert!(
            out.status.success(),
            "cargo tree failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let tree = String::from_utf8(out.stdout).unwrap();
        assert!(
            tree.contains("net v"),
            "render-wgpu's {target} graph lost net:\n{tree}"
        );
        assert!(
            !tree.contains("tungstenite v"),
            "render-wgpu's {target} graph has tungstenite:\n{tree}"
        );
    }
}
