use design_model::stock::KIT;

/// idea-ui was released at 33.0.0 and 34.0.0 while `KIT` stayed 32.2.0, so new
/// designs were pinned to a kit that no longer matched the one linked in.
#[test]
fn regression_4160_kit_matches_the_ui_release() {
    assert!(include_str!("../../../ui/idea-ui/Cargo.toml")
        .lines()
        .any(|line| line == format!("version = \"{KIT}\"")));
}
