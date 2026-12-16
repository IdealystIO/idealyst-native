use arena_small_app::CopyPanel;
mod support;

#[test]
fn copy_label() {
    support::button(runtime_core::ui! { CopyPanel() }, "Copy snippet");
}
