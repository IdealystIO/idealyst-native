//! T-21, compile half (docs/specs/3868-design-primitives.md §5.14): what a
//! slot fill refuses. Regenerate the `.stderr` snapshots after an intentional
//! message change with `TRYBUILD=overwrite`.

#[test]
fn misused_slot_fills_fail_to_compile() {
    trybuild::TestCases::new().compile_fail("tests/slot_ui/*.rs");
}
