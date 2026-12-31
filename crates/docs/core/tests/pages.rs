//! The pages as they are drawn before the app starts.

use backend_ssr::newcore::render_path_with;

fn drawn(path: &str) -> String {
    render_path_with(path, core_docs::register_scene_extensions, core_docs::app).html
}

/// T-13: a figure that can't move shows how it ends, and offers no button.
#[test]
fn a_still_figure_shows_its_last_step() {
    let page = drawn("/core/signals");
    assert!(page.contains("The text and the effect that read count run again."));
    assert!(!page.contains(">Pause<") && !page.contains(">Play<"));
}

/// BR-8: a reader who copies an example needs `idealyst` and nothing else.
#[test]
fn the_examples_use_only_the_framework() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/examples");
    for file in std::fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        for line in text.lines().filter_map(|l| l.trim().strip_prefix("use ")) {
            let known = ["idealyst::", "crate::examples", "std::", "futures_channel::"];
            assert!(known.iter().any(|k| line.starts_with(k)), "{}: use {line}", path.display());
        }
    }
}
