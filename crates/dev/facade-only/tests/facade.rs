//! The crate type-checks against the facade alone (that is the test: see
//! `src/lib.rs`). This pins the entry points an `idealyst::entry!` needs.

#[test]
fn the_app_entry_points_have_the_boot_shapes() {
    let _: fn() -> idealyst::Element = facade_only::app;
}
