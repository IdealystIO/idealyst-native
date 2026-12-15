//! `robot::with_test_id` names an element built elsewhere: the first node
//! registered inside it takes the id, it adds no node of its own, and an
//! id with nothing to land on is not handed to a sibling.
//!
//! A live design model (design-live) tags each component node with its
//! model id this way: a component's built element can't take `.test_id`
//! after the fact.
#![cfg(feature = "robot")]

use host_mock::Harness;
use runtime_scene::{fragment, realize};
use runtime_vocabulary::builders::{pressable, text, view};
use runtime_vocabulary::robot::{with_test_id, ElementKind, Query, Robot};

#[test]
fn a_built_element_is_found_by_the_id_it_is_wrapped_with() {
    let robot = Robot::new();
    robot.reset();
    let h = Harness::new();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .test_id("root")
                .child(with_test_id(view().child(text().content("inside").build()).build(), "card"))
                // Its own id gives way to the wrapper's.
                .child(with_test_id(pressable(|| {}).test_id("own").build(), "action"))
                .child(with_test_id(
                    view().child(with_test_id(view().child(text().content("deep").build()).build(), "inner")).build(),
                    "outer",
                ))
                .build(),
        )
    });
    let find = |id: &str| robot.find(Query::test_id(id));
    let card = find("card").expect("the wrapped view takes the id");
    assert_eq!(card.kind, ElementKind::View, "the subtree's root, not its text");
    assert_eq!(robot.parent_of(&card).and_then(|p| p.test_id).as_deref(), Some("root"), "no node of its own between");
    assert!(find("action").is_some());
    assert!(find("own").is_none(), "the wrapper's id wins");
    let outer = find("outer").expect("outer");
    let inner = find("inner").expect("inner, nested inside outer");
    assert_eq!(robot.parent_of(&inner).map(|p| p.id), Some(outer.id));
    robot.reset();
}

/// REGRESSION: an id set aside for a subtree that registers nothing (an
/// empty fragment) must not land on the next node mounted after it.
#[test]
fn regression_an_id_with_nothing_to_land_on_is_not_handed_to_a_sibling() {
    let robot = Robot::new();
    robot.reset();
    let h = Harness::new();
    let _realized = h.world.enter(|| {
        realize(
            &h.backend,
            &h.registry,
            view()
                .test_id("root")
                .child(with_test_id(fragment(Vec::new()), "empty"))
                .child(view().child(text().content("sibling").build()).build())
                .build(),
        )
    });
    assert!(robot.find(Query::test_id("empty")).is_none(), "nothing took it");
    let sibling = robot.find(Query::label("sibling")).expect("the sibling's text");
    let parent = robot.parent_of(&sibling).expect("its view");
    assert_eq!(parent.test_id, None, "the sibling view kept no id");
    robot.reset();
}
