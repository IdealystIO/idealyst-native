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

/// The mounted nodes' ids in `out`, renumbered in the order they first
/// appear. A node keeps its number while it lives and a rebuilt one gets a
/// new one; the ids the unwritten anchors take don't show (D-71).
pub(crate) fn renumber(out: &str) -> String {
    let mut seen: Vec<&str> = Vec::new();
    let mut numbered = String::new();
    for line in out.lines() {
        let node = line.trim_start();
        match node.split_once(' ').filter(|(id, _)| id.starts_with('n')) {
            Some((id, rest)) => {
                let at = seen.iter().position(|s| *s == id).unwrap_or_else(|| {
                    seen.push(id);
                    seen.len() - 1
                });
                let indent = &line[..line.len() - node.len()];
                numbered.push_str(&format!("{indent}#{at} {rest}\n"));
            }
            None => numbered.push_str(&format!("{line}\n")),
        }
    }
    numbered
}

/// One line a mounted node: its id, kind and text. A reactive hole draws
/// nothing, so its children are written in its place.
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
