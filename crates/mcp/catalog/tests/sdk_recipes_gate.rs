//! An SDK whose recipes spawn on the async driver compiles them only under
//! its own `catalog` feature, which turns the driver on.
//!
//! REGRESSION (#3346): `recipe!` bodies compile whenever `runtime-core`'s
//! `catalog` is on anywhere in the graph (a docs build, every dev build),
//! but `runtime_core::driver` exists only with `async-driver`, which an
//! SDK's recipes got from that SDK's own `catalog` feature. docs-app links
//! clipboard without it, so `cargo check -p docs-app` failed on
//! `runtime_core::driver` in clipboard's recipe; eight SDKs had the same
//! ungated `mod recipes`.

use std::path::{Path, PathBuf};

fn sdk_crates() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../sdk");
    let mut out = Vec::new();
    for group in ["client", "server"] {
        let Ok(dir) = std::fs::read_dir(root.join(group)) else { continue };
        for entry in dir.flatten() {
            if entry.path().join("src/recipes.rs").is_file() {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    out
}

/// Whether recipes in `src` reach for the async driver (directly or through
/// the spawns and handles built on it).
fn needs_driver(src: &str) -> bool {
    ["runtime_core::driver", "spawn_then", "spawn_detached", "runtime_core::resource", "runtime_core::mutation"]
        .iter()
        .any(|needle| src.contains(needle))
}

/// Whether `lib` declares `mod recipes` under `#[cfg(feature = "catalog")]`.
fn recipes_gated(lib: &str) -> bool {
    let lines: Vec<&str> = lib.lines().map(str::trim).collect();
    lines.iter().enumerate().any(|(i, line)| {
        (*line == "mod recipes;" || *line == "pub mod recipes;")
            && lines[..i].iter().rev().take_while(|l| l.starts_with("#[") || l.starts_with("///") || l.starts_with("//")).any(|l| *l == "#[cfg(feature = \"catalog\")]")
    })
}

#[test]
fn regression_recipes_that_spawn_compile_only_with_their_crates_catalog() {
    let mut wrong = Vec::new();
    let crates = sdk_crates();
    assert!(crates.len() > 10, "found the SDK crates: {crates:?}");
    for dir in crates {
        let recipes = std::fs::read_to_string(dir.join("src/recipes.rs")).unwrap();
        if !needs_driver(&recipes) {
            continue;
        }
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let lib = std::fs::read_to_string(dir.join("src/lib.rs")).unwrap();
        if !recipes_gated(&lib) {
            wrong.push(format!("{name}: `mod recipes` is not under #[cfg(feature = \"catalog\")]"));
        }
        let manifest = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
        let catalog = manifest.split("\ncatalog = [").nth(1).and_then(|rest| rest.split(']').next()).unwrap_or("");
        if !catalog.contains("runtime-core/async-driver") {
            wrong.push(format!("{name}: its `catalog` feature doesn't turn on runtime-core/async-driver"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
