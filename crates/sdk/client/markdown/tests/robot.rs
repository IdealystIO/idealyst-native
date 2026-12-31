//! Markdown through the robot registry.
//!
//! Regression (#2919): markdown's handler builds host nodes directly, so
//! the robot saw none of a document's headings, paragraphs, list items,
//! table cells or links — `find_element` came back empty for any words
//! inside markdown and an E2E could not press a link in it.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::Harness;
use markdown::{markdown, LinkAction, Markdown};
use runtime_shared::accessibility::Role;
use runtime_vocabulary::glue::{BuildElement, IntoElement};
use runtime_vocabulary::robot::{ElementKind, Query, Robot};

const DOC: &str = "# Title\n\nRead [the docs](https://example.com/docs) now.\n\n- one\n- two\n\n| A | B |\n|---|---|\n| x | y |\n\n---";

#[test]
fn regression_robot_finds_and_clicks_a_markdown_link() {
    let robot = Robot::new();
    robot.reset();
    let h = Harness::with_registry(|r| markdown::register(r));
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let sink = opened.clone();
    let element = markdown(DOC)
        .on_link(Rc::new(move |target: String| {
            sink.borrow_mut().push(target);
            LinkAction::Handled
        }))
        .into_element();
    let _realized = h.mount(element);

    let link = robot.find(Query::label("the docs")).expect("the link is found by its words");
    assert_eq!(link.kind, ElementKind::Link);
    assert_eq!(link.role, Some(Role::Link));
    robot.click(&link).expect("a robot click presses the link");
    assert_eq!(*opened.borrow(), vec!["https://example.com/docs".to_string()], "on_link got the target");

    // The link sits inside its paragraph's text node, inside the paragraph.
    let text = robot.parent_of(&link).expect("link parents to its text node");
    assert_eq!(text.kind, ElementKind::Text);
    assert_eq!(text.label.as_deref(), Some("Read the docs now."));
    let para = robot.parent_of(&text).expect("text parents to its paragraph");
    assert_eq!(para.role, Some(Role::Text));

    // Each block by its role, its words on the text node inside.
    let heading = robot.find(Query::role(Role::Header)).expect("the heading");
    let words = robot.children_of(&heading);
    assert_eq!(words.len(), 1);
    assert_eq!(words[0].label.as_deref(), Some("Title"));
    assert_eq!(robot.find_all(Query::role(Role::List)).len(), 1);
    let items = robot.find_all(Query::role(Role::ListItem));
    assert_eq!(items.len(), 2);
    let two = robot.find(Query::label("two").within(Query::role(Role::ListItem))).expect("item text");
    assert_eq!(robot.parent_of(&two).map(|p| p.id), Some(items[1].id));
    assert_eq!(robot.find_all(Query::role(Role::ColumnHeader)).len(), 2);
    assert_eq!(robot.find_all(Query::role(Role::Cell)).len(), 2);
    assert!(robot.find(Query::label("y").within(Query::role(Role::Cell))).is_some());
    assert!(robot.find(Query::role(Role::Separator)).is_some());
    robot.reset();
}

/// #4250: a markdown link opened whatever it named, so a document from a
/// person or a model could link `javascript:`, a `file:` program or an OS
/// handler, and one click ran it. With no `on_link`, a web link opens and
/// the others open nothing.
#[test]
fn regression_a_markdown_script_or_file_link_opens_nothing() {
    let robot = Robot::new();
    robot.reset();
    let h = Harness::with_registry(markdown::register);
    let doc = "[web](https://example.com/a) [script](javascript:alert(1)) \
               [file](file:///C:/Windows/System32/cmd.exe) [handler](ms-msdt:/id%20PCWDiagnostic)";
    let _realized = h.mount(markdown(doc).into_element());
    runtime_shared::host::capture_url_opens(true);
    for label in ["web", "script", "file", "handler"] {
        let link = robot.find(Query::label(label)).unwrap_or_else(|| panic!("the {label} link"));
        robot.click(&link).expect("a robot click presses the link");
    }
    assert_eq!(runtime_shared::host::captured_url_opens(), vec!["https://example.com/a".to_string()]);
    runtime_shared::host::capture_url_opens(false);
    robot.reset();
}

#[test]
fn bridge_find_element_takes_a_role_and_reports_it() {
    use runtime_shared::__serde_json::json;
    let robot = Robot::new();
    robot.reset();
    let h = Harness::with_registry(|r| markdown::register(r));
    let _realized = h.mount(markdown("## Sub\n\ntext").into_element());

    let found = runtime_vocabulary::robot::bridge::invoke_command("find_element", &json!({ "role": "Header" }))
        .expect("find by role");
    assert!(found.contains("\"role\":\"Header\""), "element JSON names the role: {found}");
    let bad = runtime_vocabulary::robot::bridge::invoke_command("find_element", &json!({ "role": "Nope" }));
    assert!(bad.is_err(), "an unknown role is an error, not a match-all");
    robot.reset();
}

/// #4362: a bare address is a link like a written one: `on_link` gets its
/// href (`http://` added to a `www.` address), and `autolinks(false)`, or
/// the tag's `autolinks = false`, leaves it plain text.
#[test]
fn regression_4362_pressing_a_bare_address_hands_on_link_its_href() {
    Robot::new().reset();
    let h = Harness::with_registry(|r| markdown::register(r));
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let seen = opened.clone();
    let element = markdown("see www.example.com/a. Or https://example.org/b_(c)")
        .on_link(Rc::new(move |target: String| {
            seen.borrow_mut().push(target);
            LinkAction::Handled
        }))
        .into_element();
    let _realized = h.mount(element);
    let robot = Robot::new();

    for label in ["www.example.com/a", "https://example.org/b_(c)"] {
        let link = robot.find(Query::label(label)).unwrap_or_else(|| panic!("the {label} link"));
        assert_eq!(link.kind, ElementKind::Link);
        robot.click(&link).expect("a robot click presses the link");
    }
    assert_eq!(*opened.borrow(), ["http://www.example.com/a", "https://example.org/b_(c)"]);
    robot.reset();
}

#[test]
fn autolinks_off_leaves_a_bare_address_plain() {
    Robot::new().reset();
    let h = Harness::with_registry(|r| markdown::register(r));
    let _built = h.mount(markdown("see www.example.com").autolinks(false).into_element());
    // The tag's props hold a `Reactive`, so it is built in the world.
    let element = h.world.enter(|| {
        Markdown { source: "go to https://example.org".to_string().into(), autolinks: false, ..Default::default() }
            .build()
    });
    let tag = h.mount(element);
    let robot = Robot::new();
    assert!(robot.find(Query::label("www.example.com")).is_none());
    assert!(robot.find(Query::label("https://example.org")).is_none());
    drop(tag);
    robot.reset();
}
