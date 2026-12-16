use runtime_core::{Breakpoints, Length, install_breakpoints};

#[test]
fn width_follows_theme_breakpoint() {
    let table = Breakpoints {
        md_min: 799.0,
        ..Breakpoints::DEFAULT
    };
    install_breakpoints(table).unwrap();
    assert_eq!(arena_small_app::panel_width(), Length::Px(table.md_min));
}
