//! `#[theme]` and `derived!` refuse, at its place, what a theme's fn can't
//! hold (T-30.4, docs/specs/3868-design-primitives.md §9.7). design-source's
//! `tests/themes_project.rs` reads `theme_ui/values.rs` too, and holds the
//! source reader to the same places. Regenerate the `.stderr` snapshots after
//! an intentional message change with `TRYBUILD=overwrite`.

#[test]
fn a_theme_refuses_what_isnt_data() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/theme_ui/*.rs");
}
