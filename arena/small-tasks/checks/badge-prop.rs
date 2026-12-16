mod support;

use arena_small_app::{App, StatusBadge};
use runtime_core::ui;

#[test]
fn prefix_is_optional_and_works_for_custom_labels() {
    runtime_core::__World::new().enter(|| {
        assert_eq!(
            support::texts(ui! { StatusBadge(label = "Queued") }),
            ["Queued"]
        );
        assert_eq!(
            support::texts(ui! { StatusBadge(label = "Queued", prefix = "Job: ") }),
            ["Job: Queued"]
        );
        assert!(support::texts(ui! { App() }).contains(&"Status: Ready".into()));
    });
}
