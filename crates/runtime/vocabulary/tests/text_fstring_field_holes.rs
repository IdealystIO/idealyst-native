//! Text f-strings accept a hole that reads one field of a binding,
//! `{item.field}`, and type it like a bare `{name}` hole: a `Display`
//! field is baked in when the text is built, and a signal field stays live.
//! Design codegen writes this form for a template hole that reads a loop
//! item's field (`"Tab {{{tab.label}}}"`), so these tests also check that
//! the generated spelling compiles and renders.

use host_mock::Harness;
use runtime_macros::ui;

fn texts(log: &[String]) -> Vec<String> {
    log.iter().filter(|l| l.contains(" text ")).cloned().collect()
}

#[derive(Clone)]
struct Tab {
    label: String,
    count: u32,
}

#[test]
fn a_field_hole_in_a_loop_renders_the_items_field() {
    let h = Harness::new();
    let tabs = vec![
        Tab { label: "Inbox".into(), count: 3 },
        Tab { label: "Sent".into(), count: 0 },
    ];
    let _r = h.mount(h.world.enter(|| {
        ui! {
            view() {
                for tab in tabs {
                    // The exact spelling design codegen writes.
                    text { "Tab {{{tab.label}}}" }
                    text(content = "{tab.label}: {tab.count:>2}")
                }
            }
        }
    }));
    let log = texts(&h.take_log());
    let want = ["Tab {Inbox}", "Inbox:  3", "Tab {Sent}", "Sent:  0"];
    assert_eq!(log.len(), want.len(), "{log:?}");
    for (line, want) in log.iter().zip(want) {
        assert!(line.ends_with(&format!("{want:?}")), "{line} should show {want:?}");
    }
}

#[test]
fn a_field_hole_reads_through_a_reference_without_moving() {
    let h = Harness::new();
    let tab = Tab { label: "Drafts".into(), count: 1 };
    let by_ref = &tab;
    let _r = h.mount(h.world.enter(|| ui! { text { "{by_ref.label}" } }));
    assert!(texts(&h.take_log())[0].ends_with("\"Drafts\""));
    // `tab` is still whole: the hole borrowed its field.
    assert_eq!(tab.label, "Drafts");
}

struct Row {
    total: runtime_world::Signal<i32>,
}

#[test]
fn a_signal_field_hole_stays_live() {
    let h = Harness::new();
    let row = h.world.enter(|| Row { total: runtime_world::signal(1) });
    let _r = h.mount(h.world.enter(|| ui! { text { "total {row.total}" } }));
    // A live slot creates the node, then its binding writes the value.
    let log = h.take_log();
    assert_eq!(log.last().map(String::as_str), Some("update_text n0 \"total 1\""), "{log:?}");
    h.world.enter(|| row.total.set(5));
    h.flush();
    let log = h.take_log();
    assert!(
        log.iter().any(|l| l == "update_text n0 \"total 5\""),
        "the field's signal drives the text: {log:?}"
    );
}
