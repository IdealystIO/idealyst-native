use arena_small_app::CopyPanel;
mod support;

#[test]
fn copy_button_uses_lucide_copy() {
    let button = support::button(runtime_core::ui! { CopyPanel() }, "Copy");
    assert_eq!(button.leading_icon, Some(icons_lucide::COPY));
}
