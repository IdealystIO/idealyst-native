//! The layout and navigation crates forward ids even when only the
//! runtime dependency has its robot feature enabled.
use host_mock::{pump, Harness};
use idea_ui::{install_idea_theme, light_theme};
use idea_ui_layout::{ListPhase, ListStates};
use idea_ui_nav::Drawer;
use runtime_core::{signal, ui};
use runtime_vocabulary::robot::{bridge::invoke_command, ElementKind, Query, Robot};

fn busy(id: &str) -> bool {
    match invoke_command(
        "wait_settled",
        &runtime_shared::__serde_json::json!({"ids": [id]}),
    ) {
        Ok(_) => false,
        Err(e) if e.contains("not settled") && e.contains(id) => true,
        Err(e) => panic!("{e}"),
    }
}

#[test]
fn drawer_reversal_holds_root_and_both_surfaces_until_the_last_transition() {
    pump::install_scheduler();
    let robot = Robot::new();
    robot.reset();
    let h = Harness::new();
    let (tree, open) = h.world.enter(|| {
        install_idea_theme(light_theme());
        let open = signal(false);
        (
            ui! { Drawer(test_id = Some("nav"), is_open = open) { view {} } },
            open,
        )
    });
    let _mounted = h.mount(tree);
    h.flush();
    let ids = ["nav", "nav_panel", "nav_scrim"];
    for id in ids {
        let element = robot.find(Query::test_id(id)).expect(id);
        let kind = if id == "nav_scrim" {
            ElementKind::Pressable
        } else {
            ElementKind::View
        };
        assert_eq!(element.kind, kind);
        assert!(!busy(id));
    }
    for value in [true, false] {
        h.world.enter(|| open.set(value));
        h.flush();
        for id in ids {
            assert!(busy(id), "{id}");
        }
    }
    pump::pump_timers();
    for id in ids {
        assert!(!busy(id), "{id}");
    }
}

#[test]
fn list_releases_loading_on_error() {
    let h = Harness::new();
    let (tree, phase) = h.world.enter(|| {
        install_idea_theme(light_theme());
        let phase = signal(ListPhase::Loading);
        (
            ui! { ListStates(test_id = Some("results"), phase = phase) },
            phase,
        )
    });
    let _mounted = h.mount(tree);
    h.flush();
    assert!(busy("results"));
    h.world
        .enter(|| phase.set(ListPhase::Failed("offline".into())));
    h.flush();
    assert!(!busy("results"));
    assert!(Robot::new().find(Query::test_id("results")).is_some());
}
