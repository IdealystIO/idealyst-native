//! An overlay patch writes a literal straight to the backend. The robot's
//! registry is built at mount, so it has to hear of the write too.
#![cfg(all(feature = "robot", feature = "ui-overlay"))]

use host_mock::Harness;
use runtime_scene::{realize, with_tag, NodeTag};
use runtime_template::{Edit, LiteralValue};
use runtime_vocabulary::builders::{button, text, text_input, view};
use runtime_vocabulary::overlay::apply_live_to;
use runtime_vocabulary::robot::{Query, Robot};

const SITE: u64 = 4065;

#[test]
fn regression_the_robot_label_follows_a_live_overlay_edit_4065() {
    let robot = Robot::new();
    robot.reset();
    let h = Harness::new();
    let tag = |node| NodeTag { site: SITE, node };
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .child(with_tag(text().content("Welcome").test_id("title").build(), tag(1)))
                .child(with_tag(button().label("Save").test_id("save").build(), tag(2)))
                .child(with_tag(text_input().placeholder("Email").test_id("field").build(), tag(3)))
                .build(),
        )
    });

    for (node, prop, value, test_id, mounted) in [
        (1, "content", "Goodbye", "title", "Welcome"),
        (2, "label", "Send", "save", "Save"),
        (3, "placeholder", "Phone", "field", "Email"),
    ] {
        // Twice: the second patch replaces the first one's text.
        for text in [value.to_string(), format!("{value}!")] {
            let edit = Edit::SetProp {
                node,
                name: prop.to_string().into(),
                value: LiteralValue::Str(text.clone().into()),
            };
            let outcome = h.world.enter(|| apply_live_to(&h.backend, &h.registry, SITE, &[edit]));
            assert_eq!((outcome.applied, outcome.refused), (1, 0), "{prop}");

            let found = robot.find(Query::label(&text)).unwrap_or_else(|| panic!("{prop}: {text}"));
            assert_eq!(found.id, robot.find(Query::test_id(test_id)).expect("registered").id);
            assert!(robot.find(Query::label(mounted)).is_none(), "{prop}: still found as {mounted}");
        }
    }
    robot.reset();
}
