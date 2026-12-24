//! The robot names an element the way a screen reader does: a pressable
//! or view with no text of its own is found by its a11y label.
//!
//! An icon-only button (`IconButton(label = "Open menu")`) carries its
//! name only as an a11y label; the pressable registered `label: None`, so
//! VoiceOver read "Open menu" while `find_element(label = "Open menu")`
//! found nothing on any backend.
#![cfg(feature = "robot")]

use host_mock::Harness;
use runtime_scene::realize;
use runtime_shared::accessibility::AccessibilityProps;
use runtime_vocabulary::a11y_prop::A11yProp;
use runtime_vocabulary::builders::{pressable, text_area, text_input, view};
use runtime_world::{signal, Value};

fn named(label: &str) -> AccessibilityProps {
    AccessibilityProps { label: Some(label.into()), ..Default::default() }
}
use runtime_vocabulary::robot::{Query, Robot};

#[test]
fn regression_an_icon_only_pressable_is_found_by_its_a11y_label() {
    let robot = Robot::new();
    robot.reset();
    let h = Harness::new();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(pressable(|| {}).a11y(named("Open menu")).test_id("menu").build())
                .child(view().a11y(named("Notifications panel")).test_id("panel").build())
                .child(pressable(|| {}).test_id("unnamed").build())
                .build(),
        )
    });
    let by_id = |id: &str| robot.find(Query::test_id(id)).unwrap_or_else(|| panic!("{id} registered"));

    let menu = robot.find(Query::label("Open menu")).expect("found by its a11y label");
    assert_eq!(menu.id, by_id("menu").id);
    assert_eq!(by_id("menu").label.as_deref(), Some("Open menu"), "element JSON carries the name");
    let panel = robot.find(Query::label("Notifications panel")).expect("a labelled view too");
    assert_eq!(panel.id, by_id("panel").id);
    assert!(robot.find(Query::label_contains("menu")).is_some(), "label_contains reads it as well");
    assert_eq!(by_id("unnamed").label, None, "no a11y label, no name");
    robot.reset();
}

/// A live `a11y_label` updated the widget but not the robot's registry,
/// which is built once at mount, so `find(label = …)` kept answering with
/// the first name.
#[test]
fn regression_the_robot_label_follows_a_live_a11y_label_3977() {
    let robot = Robot::new();
    robot.reset();
    let h = Harness::new();
    let name = h.world.enter(|| signal(String::from("first")));
    let _realized = h.world.enter(|| {
        let live = move |kind: &'static str| {
            let mut a11y = A11yProp::default();
            a11y.set(Value::Dyn(Box::new(move || format!("{kind} {}", name.get()))), |p, v| p.label = Some(v));
            a11y
        };
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(view().a11y(live("view")).test_id("view").build())
                .child(pressable(|| {}).a11y(live("press")).test_id("press").build())
                .child(text_input().a11y(live("input")).test_id("input").build())
                .child(text_area().a11y(live("area")).test_id("area").build())
                .child(
                    text_input()
                        .placeholder(move || format!("hint {}", name.get()))
                        .test_id("hinted")
                        .build(),
                )
                .child(
                    text_area()
                        .placeholder(move || format!("note {}", name.get()))
                        .test_id("noted")
                        .build(),
                )
                .build(),
        )
    });
    let label = |id: &str| robot.find(Query::test_id(id)).expect("registered").label;
    let check = |value: &str| {
        for (id, kind) in [
            ("view", "view"),
            ("press", "press"),
            ("input", "input"),
            ("area", "area"),
            ("hinted", "hint"),
            ("noted", "note"),
        ] {
            assert_eq!(label(id), Some(format!("{kind} {value}")), "{id}");
        }
    };
    check("first");
    h.world.enter(|| name.set("second".into()));
    h.world.flush();
    check("second");
    assert!(robot.find(Query::label("press second")).is_some());
    assert!(robot.find(Query::label("press first")).is_none());
    robot.reset();
}
