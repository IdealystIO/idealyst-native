//! #3920: `text(runs = v)` in `ui!` mounts one styled text node, as the
//! `styled_text(v)` constructor does: a `Vec<TextRun>` is static, a
//! closure returning one re-realizes in place when its signals change,
//! and the tag's setters (`selectable`) still apply.

use host_mock::Harness;
use runtime_macros::ui;
use runtime_vocabulary::glue::{TextRun, TextRunStyle};

fn runs(name: &str) -> Vec<TextRun> {
    vec![
        TextRun::plain("Hello, "),
        TextRun {
            style: Some(TextRunStyle { strikethrough: Some(true), ..Default::default() }),
            ..TextRun::new(name)
        },
    ]
}

#[test]
fn text_runs_mounts_one_styled_text_node() {
    let h = Harness::new();
    let v = runs("Ada");
    let _r = h.mount(h.world.enter(|| ui! { text(runs = v) }));
    let log = h.take_log();
    assert!(
        log.iter().any(|l| l.contains("styled_text [\"Hello, \", \"Ada\"]")),
        "{log:?}"
    );
}

#[test]
fn text_runs_from_a_closure_updates_in_place() {
    let h = Harness::new();
    let name = h.world.enter(|| runtime_world::signal("Ada".to_string()));
    let _r = h.mount(h.world.enter(|| ui! { text(runs = move || runs(&name.get())) }));
    h.take_log();
    h.world.enter(|| name.set("Grace".to_string()));
    h.flush();
    let log = h.take_log();
    assert!(
        log.iter().any(|l| l.starts_with("update_styled_text") && l.contains("\"Grace\"")),
        "{log:?}"
    );
}

#[test]
fn text_runs_keeps_the_tags_setters() {
    let h = Harness::new();
    let v = runs("Ada");
    let _r = h.mount(h.world.enter(|| ui! { text(runs = v, selectable = true) }));
    let log = h.take_log();
    assert!(log.iter().any(|l| l.contains("selectable_styled_text")), "{log:?}");
}
