//! What the look checks of the kit's private declarative components share
//! (`tests/declarative_snapshots.rs` checks the public ones).

use parity_goldens::Goldens;
use runtime_core::{ui, Element};

pub(crate) fn check(file: &str, text: &str) {
    let goldens = Goldens::at(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/declarative_snapshots"));
    goldens.freeze_text(file, text);
    goldens.check_text(file, text);
}

/// One state rendered on the server.
pub(crate) fn render(name: &str, build: impl Fn() -> Element) -> String {
    let page = backend_ssr::newcore::render_path("/", || {
        idea_ui::install_idea_theme(idea_ui::light_theme());
        let content = build();
        ui! { view { content } }
    });
    format!("== {name}\n{}\n", ssr_snapshot::snapshot(&page))
}

/// One line a mounted node: its id, kind and text. A node that is rebuilt
/// gets a new id; a reactive hole draws nothing, so its children are
/// written in its place.
pub(crate) fn write_live(h: &host_mock::Harness, node: u32, depth: usize, out: &mut String) {
    let line = h.live_tree(node);
    let head = line.lines().next().unwrap_or_default().to_string();
    let depth = if head.ends_with(" anchor") {
        depth
    } else {
        out.push_str(&format!("{}{head}\n", "  ".repeat(depth)));
        depth + 1
    };
    for child in h.children_of(node) {
        write_live(h, child, depth, out);
    }
}
