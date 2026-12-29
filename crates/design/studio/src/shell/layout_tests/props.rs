//! The settings pane's props and event log, laid out (spec 3868 UI-7, UI-9).

use serde_json::json;

use super::*;

const WINDOWS: [(f32, f32); 2] = [(1440.0, 900.0), (390.0, 844.0)];

/// A component with more props than the pane holds, an event and a list.
fn opened(s: Studio) {
    let mut props: Vec<HarnessProp> = (0..12).map(|i| HarnessProp::new(&format!("field_{i}"), Ty::Text)).collect();
    props.insert(0, HarnessProp::new("tabs", Ty::List(Box::new(Ty::Text))));
    props.push(HarnessProp::new("on_change", Ty::Event(vec![Ty::Text])));
    s.d3.design.set(Some(Design3 { kind: "component".into(), name: "Hello".into(), props, ..Design3::default() }));
}

/// Review finding 10: the empty log's words sat under the window's edge,
/// behind the icon of a full state message.
#[test]
fn regression_review_10_the_empty_log_text_is_inside_the_window() {
    for window @ (width, height) in WINDOWS {
        let laid = lay_out(window, |s| {
            opened(s);
            if width < 768.0 {
                s.toggle_settings();
            }
        });
        let words = "Use the component in a frame. Each event it sends shows here.";
        let text = laid.shown(words).unwrap_or_else(|| panic!("{window:?}: {:?}", laid.all()));
        assert!(text.x >= 0.0 && text.x + text.width <= width + 0.5, "{window:?}: {text:?}");
        assert!(text.y >= 0.0 && text.y + text.height <= height + 0.5, "{window:?}: {text:?}");
        let heading = laid.shown("Events").expect("the log's heading");
        assert!(text.y >= heading.y + heading.height, "under its heading: {text:?} {heading:?}");
    }
}

/// Review finding 18: a set list's **Reset** sat on a row of its own above
/// the list's title.
#[test]
fn regression_review_18_a_lists_reset_is_on_its_title_line() {
    let laid = lay_out(DESKTOP, |s| {
        opened(s);
        s.d3.values.set([("tabs".to_string(), json!({"list": [{"text": "One"}]}))].into());
    });
    let title = laid.shown("tabs · 1 items").unwrap_or_else(|| panic!("{:?}", laid.all()));
    let reset = laid.shown("Reset").expect("the list's Reset");
    let middle = |f: Frame| f.y + f.height / 2.0;
    assert!((middle(title) - middle(reset)).abs() < 2.0, "one line: {title:?} {reset:?}");
    assert!(reset.x > title.x + title.width, "at its end: {title:?} {reset:?}");
}
