//! The pages' policy (`mcp/page/render-head.html`) allows no eval, so page code that needs it
//! throws `EvalError` in a browser and no design draws. The browser proof is
//! design-mcp's ignored
//! `studio_drives_a_format3_component_with_the_harness_and_modes`, on the
//! packaged release; this holds the same line without one.

use std::path::{Path, PathBuf};

/// Ways Rust or JavaScript builds code from a string.
const EVAL: [&str; 8] = [
    "new Function",
    "js_name=Function",
    "js_name = Function",
    "js_class=\"Function\"",
    "js_class = \"Function\"",
    "js_sys::Function::new",
    "js_sys::eval",
    "window.eval",
];

fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != "tests") {
                sources(&path, found);
            }
        } else if path.extension().is_some_and(|e| ["rs", "js", "html", "py"].iter().any(|x| e == *x)) {
            found.push(path);
        }
    }
}

#[test]
fn regression_4183_the_preview_pages_need_no_eval() {
    let preview = Path::new(env!("CARGO_MANIFEST_DIR"));
    let head = std::fs::read_to_string(preview.join("../mcp/page/render-head.html")).unwrap();
    let policy = head.lines().find(|l| l.starts_with("<meta http-equiv=\"Content-Security-Policy\"")).expect("the pages' policy");
    assert!(!policy.contains("'unsafe-eval'"), "the frames draw uploaded designs: {policy}");

    let mut files = Vec::new();
    // Everything the studio and renderer pages run from the design crates.
    sources(preview, &mut files);
    sources(&preview.join("../mcp/page"), &mut files);
    sources(&preview.join("../studio/src"), &mut files);
    sources(&preview.join("../live/src"), &mut files);
    assert!(files.iter().any(|f| f.ends_with("frame.js")), "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        // A bare `eval(` is JavaScript's only in a script; Rust has its own.
        let script = file.extension().is_some_and(|e| e != "rs");
        for (line, content) in text.lines().enumerate() {
            let code = content.trim_start();
            if code.starts_with("//") || code.starts_with('#') {
                // Comments may name what is not allowed; Rust attributes may not.
                if !code.starts_with("#[") {
                    continue;
                }
            }
            let bare = (script && content.contains("eval(")).then_some("eval(");
            if let Some(found) = EVAL.iter().copied().find(|e| content.contains(e)).or(bare) {
                panic!("{}:{}: `{found}` needs eval, which the page's policy refuses", file.display(), line + 1);
            }
        }
    }
}
