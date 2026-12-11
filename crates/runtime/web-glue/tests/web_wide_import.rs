//! A glue import with a long parameter list, through the whole pipeline:
//! `import!` names it, the test runner's `wasm_carve::glue::extract` reads
//! the name back, and the browser runs the snippet.
//!
//! rich-text 7's `js_rte_mount` takes 15 scalars. Its key used to wrap onto
//! a second line, and extraction failed with "unknown flag \"u32)\"" before a
//! test could load (#2917). These imports are wider still.

#![cfg(target_arch = "wasm32")]

use wasm_bindgen_test::{wasm_bindgen_test, wasm_bindgen_test_configure};

wasm_bindgen_test_configure!(run_in_browser);

web_glue::import! {
    fn sum15(
        a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32, h: u32, i: u32,
        j: usize, k: usize, l: usize, m: usize, n: u32, o: u32
    ) -> u32 =
        "(...xs) => {\n  // a multi-line snippet\n  return xs.reduce((s, x) => s + x, 0);\n}";

    #[catch]
    fn throw_if_last_is_zero(
        a: u32, b: u32, c: u32, d: u32, e: u32, f: u32, g: u32, h: u32, i: u32,
        j: usize, k: usize, l: usize, m: usize, n: u32, o: u32, p: f64, q: f64
    ) -> f64 =
        "(...xs) => { if (xs[16] === 0) throw new Error('zero'); return xs[15] + xs[16]; }";
}

#[wasm_bindgen_test]
fn a_15_argument_import_runs() {
    let got = unsafe { sum15(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15) };
    assert_eq!(got, 120);
}

#[wasm_bindgen_test]
fn a_17_argument_catch_import_returns_and_throws() {
    let ok = unsafe { throw_if_last_is_zero(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1.5, 2.0) };
    assert_eq!(ok.ok(), Some(3.5));
    let err = unsafe { throw_if_last_is_zero(0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1.5, 0.0) };
    assert!(err.is_err());
}
