//! `#[implements]` checks an implementation against its point at compile
//! time: the parameters' types and count (the point's props taken apart
//! must call it) and their names, in order (two of one type swapped would
//! otherwise cross into each other). A fitting implementation compiles.
//! Regenerate the `.stderr` snapshots after an intentional message change
//! with `TRYBUILD=overwrite`.
//!
//! Needs the `remote` feature (the check lives in the remote module):
//! `cargo test -p runtime-vocabulary --features remote --test point_compile_fail`.

#![cfg(feature = "remote")]

#[test]
fn implements_signature_mismatch_fails_to_compile() {
    let t = trybuild::TestCases::new();
    t.pass("tests/point_ui/fits.rs");
    t.compile_fail("tests/point_ui/wrong_*.rs");
}
