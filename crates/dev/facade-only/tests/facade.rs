//! The crate type-checks against the facade alone (that is the test: see
//! `src/lib.rs`). This pins the entry points an `idealyst::entry!` needs.

#[test]
fn the_app_entry_points_have_the_boot_shapes() {
    let _: fn() -> idealyst::Element = facade_only::app;
}

/// What app code names by path outside `ui!` resolves through the facade,
/// so the docs can teach `idealyst::…` for it.
#[test]
fn vocabulary_paths_resolve_through_the_facade() {
    use idealyst::caps::TextOps as _;
    use idealyst::prims::StackNav as _;
    use idealyst::style_attach::StyleServices as _;
    let _: fn(idealyst::PortalTarget) -> idealyst::builders::PortalBuilder = idealyst::portal;
    let _: fn() -> bool = idealyst::robot::is_test_driven;
    let _ = idealyst::robot_fn::register;
    idealyst::robot_select! {
        on: { compile_error!("facade-only is not built with robot"); }
        off: { let in_robot_build = false; }
    }
    assert!(!in_robot_build);
}

/// The derives, `#[host_fn]`, `#[robot_fn]` and the catalog macros in
/// `src/macros.rs` expand to paths that resolve through the facade: the
/// crate builds, and what they made is usable.
#[test]
fn regression_facade_only_app_builds_the_derives_host_and_robot_fns_and_catalog_macros() {
    use facade_only::macros::{label_length, shout, Priority, Settings, SortKey, Spacing};
    assert_eq!(Spacing::standard(), Spacing { gap: 8.0.into() });
    assert_eq!(label_length("four".into()), 4);
    assert_eq!(shout("hi"), "HI");
    let _ = (Priority::High, Settings { page_size: 20 }, SortKey { dept: 1, name: "a".into() });
}
