use arena_small_app::App;
mod support;

#[test]
fn renamed_badge_is_used_by_app() {
    runtime_core::__World::new().enter(|| {
        let _: arena_small_app::ReadinessBadgeProps = Default::default();
        assert!(support::texts(runtime_core::ui! { App() }).contains(&"Ready".into()));
    });
}
