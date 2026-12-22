//! The form #3853's parse error points to.
//!
//! `view(…)` with a `{ … }` on the next line took the block as its
//! children: a list item's text rendered inside its hidden bullet. That
//! shape is now rejected (`tests/compile_fail.rs`); closing the element
//! with `view(…) {}` keeps the block a sibling, which this pins at
//! runtime.

use host_mock::Harness;
use runtime_macros::ui;
use runtime_scene::realize;

/// The explicit form #3853's error points to: `view(…) {}` closes the
/// element, so the `{ … }` on the next line is its SIBLING.
#[test]
fn regression_3853_closed_element_then_brace_block_is_a_sibling() {
    let h = Harness::new();
    let _keep = h.world.enter(|| realize(&h.backend, &h.registry, ui! {
        view(a11y_label = "item") {
            view(a11y_hidden = true) {}
            { runtime_core::text("item text") }
        }
    }));
    h.flush();
    let outer = h.live_roots()[0];
    let kids = h.children_of(outer);
    assert_eq!(kids.len(), 2, "bullet and text are siblings:\n{}", h.take_log().join("\n"));
    assert!(h.children_of(kids[0]).is_empty(), "the bullet stays empty");
}
