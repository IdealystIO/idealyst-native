//! What `ui!`'s `match` and `if let` report about the code in them.
//! Regenerate the `.stderr` snapshots after an intentional message change
//! with `TRYBUILD=overwrite`.

#[test]
fn control_flow_reports_mistakes_in_its_arms() {
    trybuild::TestCases::new().compile_fail("tests/control_flow_ui/*.rs");
}
