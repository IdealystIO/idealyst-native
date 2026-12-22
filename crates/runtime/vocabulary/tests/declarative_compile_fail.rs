//! T-3, compile half (docs/specs/3868-design-primitives.md §9.1): a
//! `#[component(declarative)]` that can't be a declarative definition
//! fails to compile, one case per refusal kind, each with its reason's
//! message at the code that causes it. `choice_not_enumerable` on a prop
//! type comes from the `DeclarativeChoice` bound the macro emits per
//! choice prop, and `sheet_not_data` on a sheet's rules from the
//! `DeclarativeSheets` bound it emits per styles type it binds.
//!
//! Built without `design-live`: the gate is part of every build, not only
//! the design tooling's. Regenerate the `.stderr` snapshots after an
//! intentional message change with `TRYBUILD=overwrite`.

#[test]
fn declarative_components_that_do_not_lower_fail_to_compile() {
    assert!(!cfg!(feature = "design-live"), "this suite proves the gate in a build without design-live");
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/declarative_ui/*.rs");
    // And ones that lower compile, their choice types and sheets checked by
    // the same bounds.
    t.pass("tests/declarative_pass/*.rs");
}
