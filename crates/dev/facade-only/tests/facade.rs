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
