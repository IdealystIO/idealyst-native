#[cfg(target_arch = "wasm32")]
idealyst::entry!(design_studio);

/// A web app only: `design-mcp serve` (or any model tool call) serves the
/// packaged build (crates/design/README.md, Live preview).
#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("design-studio is a web app: package it with crates/design/preview/package.sh and open it with `design-mcp serve`.");
}
