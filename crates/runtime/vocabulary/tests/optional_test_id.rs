//! `test_id` takes an id a caller may leave out, as `test_id = test_id` with
//! a component's `Option` prop. A component written as one `ui!` call can't
//! branch around the setter, so the setter takes the `Option`.
#![cfg(feature = "robot")]

use host_mock::Harness;
use runtime_macros::{component, ui};
use runtime_vocabulary::builders::{pressable, text, view};
use runtime_vocabulary::glue::*;
use runtime_vocabulary::robot::{Query, Robot};

#[component(declarative)]
fn Tile(label: String, #[prop(static)] test_id: Option<&'static str>) -> Element {
    ui! { view(test_id = test_id) { text { label } } }
}

/// REGRESSION #4239: a declarative component had no way to forward an
/// optional `test_id`. Given, it is the root's id; left out, the root has
/// none.
#[test]
fn bug_4239_a_declarative_component_forwards_an_optional_test_id() {
    let robot = Robot::new();
    robot.reset();
    let h = Harness::new();
    let _root = h.mount(h.world.enter(|| {
        ui! { view(test_id = "page") { Tile(label = "found", test_id = Some("tile")) Tile(label = "plain") } }
    }));
    let above = |label: &str| {
        let text = robot.find(Query::label(label)).unwrap_or_else(|| panic!("the text {label:?}"));
        robot.parent_of(&text).expect("its view").test_id
    };
    assert_eq!(above("found").as_deref(), Some("tile"));
    assert_eq!(above("plain"), None);
    robot.reset();
}

/// Every kind of id a setter took before still works, and `None` keeps the
/// one already set.
#[test]
fn a_setter_takes_an_id_or_an_optional_one() {
    let robot = Robot::new();
    robot.reset();
    let h = Harness::new();
    let _root = h.mount(h.world.enter(|| {
        view()
            .test_id("literal")
            .child(view().test_id(String::from("owned")).build())
            .child(view().test_id(format!("{}-{}", "made", 1)).build())
            .child(text().content("t").test_id(Some(String::from("some-owned"))).build())
            .child(pressable(|| {}).test_id("kept").test_id(None::<&'static str>).build())
            .build()
    }));
    for id in ["literal", "owned", "made-1", "some-owned", "kept"] {
        assert!(robot.find(Query::test_id(id)).is_some(), "{id}");
    }
    robot.reset();
}
