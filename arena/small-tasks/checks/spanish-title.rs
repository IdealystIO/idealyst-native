use arena_small_app::workspace_title;

#[test]
fn routes_spanish_and_preserves_fallback() {
    assert_eq!(workspace_title("es"), "Espacio de trabajo");
    assert_eq!(workspace_title("en"), "Workspace");
    assert_eq!(workspace_title("pt"), "Workspace");
}
