//! T-20, compile half (docs/specs/3868-design-primitives.md §5.13): what an
//! event refuses, each with a message that says what to write. Regenerate
//! the `.stderr` snapshots after an intentional message change with
//! `TRYBUILD=overwrite`.

#[test]
fn misused_events_fail_to_compile() {
    trybuild::TestCases::new().compile_fail("tests/event_ui/*.rs");
}
