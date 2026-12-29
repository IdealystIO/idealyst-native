//! The studio's frame, file side and footer in the real layout (spec 3868
//! UI-1, 2, 4, 5, 6, 14), the findings of the studio review (LumiTask #4188).
//! Positions and sizes are checked, not only that text is present: a control
//! drawn over another still "shows".

use runtime_shared::primitives::key::{AppKeyEvent, KeyOutcome};

use runtime_core::JustifyContent;

use super::*;
use crate::logic::{Design3, Route, ThemeChoice};
use crate::shell::connect;

/// Every live node under `node` (itself included) that `want` accepts.
fn nodes(laid: &Laid, node: u32, want: &dyn Fn(&str) -> bool, out: &mut Vec<u32>) {
    if laid.h.kind_of(node).is_some_and(|k| want(&k)) {
        out.push(node);
    }
    for c in laid.h.children_of(node) {
        nodes(laid, c, want, out);
    }
}

fn of_kind(laid: &Laid, prefix: &str) -> Vec<u32> {
    let mut out = Vec::new();
    nodes(laid, laid.root, &|k| k.starts_with(prefix), &mut out);
    out
}

/// `node` and its ancestors.
fn line(laid: &Laid, node: u32) -> Vec<u32> {
    let mut line = vec![node];
    while let Some(p) = laid.parent.get(line.last().expect("a node")) {
        line.push(*p);
    }
    line
}

fn node_of(laid: &Laid, content: &str) -> u32 {
    find(&laid.h, laid.root, content).unwrap_or_else(|| panic!("no text {content:?} among {:?}", laid.all()))
}

/// The band at the window's foot that holds `content`: its highest ancestor
/// no taller than a footer.
fn foot_of(laid: &Laid, content: &str) -> Frame {
    let band = line(laid, node_of(laid, content)).into_iter().take_while(|n| laid.frames[n].height <= 60.0 || laid.h.kind_of(*n).as_deref() == Some("anchor"));
    band.filter(|n| laid.h.kind_of(*n).as_deref() != Some("anchor")).map(|n| laid.frames[&n]).last().expect("a band")
}

fn overlap(a: Frame, b: Frame) -> bool {
    a.x + a.width > b.x + 0.5 && b.x + b.width > a.x + 0.5 && a.y + a.height > b.y + 0.5 && b.y + b.height > a.y + 0.5
}

/// An app with two routes and two themes, one with dark and a named mode: the
/// most pickers the footer shows.
fn crowded(s: Studio) {
    busy(s);
    s.lost.set(false);
    s.mode.set("both".into());
    let route = |id: &str, label: &str| Route { id: id.into(), label: label.into(), path: format!("/{id}"), screen: format!("design/{id}.screen.json") };
    s.routes.set(vec![route("home", "Home"), route("about", "About")]);
    s.route.set("home".into());
}

/// Every control of the footer: in the window, apart from every other, and
/// holding what it draws. Returns their frames.
fn footer_controls(window @ (width, height): (f32, f32), change: fn(Studio)) -> Vec<Frame> {
    let laid = lay_out(window, change);
    let (start, end) = (line(&laid, node_of(&laid, "Both")), line(&laid, node_of(&laid, "brand")));
    let footer = *start.iter().find(|n| end.contains(n)).expect("the footer holds both ends");
    let mut controls = Vec::new();
    nodes(&laid, footer, &|k| k.starts_with("pressable") || k.starts_with("text_input"), &mut controls);
    assert!(controls.len() >= 9, "the widths, two pickers and two pane buttons at {window:?}: {}", controls.len());
    for &node in &controls {
        let frame = laid.frames[&node];
        assert!(frame.width >= 1.0 && frame.x >= -0.5 && frame.x + frame.width <= width + 0.5, "cut off at {window:?}: {frame:?}");
        assert!(frame.y + frame.height <= height + 0.5, "below the window at {window:?}: {frame:?}");
        for &other in &controls {
            let b = laid.frames[&other];
            if other != node && !line(&laid, node).contains(&other) && !line(&laid, other).contains(&node) {
                assert!(!overlap(frame, b), "one control covers another at {window:?}: {frame:?} and {b:?}");
            }
        }
        let mut parts = Vec::new();
        nodes(&laid, node, &|k| k.starts_with("text ") || k.starts_with("icon"), &mut parts);
        for part in parts {
            let p = laid.frames[&part];
            assert!(
                p.x >= frame.x - 0.5 && p.x + p.width <= frame.x + frame.width + 0.5,
                "a control's content spills out of it at {window:?}: {p:?} in {frame:?}"
            );
        }
    }
    controls.iter().map(|n| laid.frames[n]).collect()
}

/// Finding 4: the mode and theme seats were 134 and 128 px around a `Select`
/// with a 160 px floor, so mode covered theme and theme ran under the
/// settings button at every width.
#[test]
fn regression_4188_no_footer_control_overlaps_another() {
    for window in [DESKTOP, TABLET, (700.0, 900.0), PHONE] {
        footer_controls(window, crowded);
        footer_controls(window, busy);
    }
}

/// Finding 4: on a phone the footer took three rows, not two.
#[test]
fn regression_4188_a_phone_footer_is_two_rows() {
    for window in [PHONE, (700.0, 900.0)] {
        let mut middles: Vec<f32> = footer_controls(window, crowded).iter().map(|f| f.y + f.height / 2.0).collect();
        middles.sort_by(f32::total_cmp);
        middles.dedup_by(|a, b| (*a - *b).abs() < 20.0);
        assert_eq!(middles.len(), 2, "at {window:?}: {middles:?}");
    }
}

/// UI-6: the named modes stand under a rule.
#[test]
fn a_rule_parts_the_named_modes_from_the_schemes() {
    let laid = lay_out(DESKTOP, |_| {});
    laid.h.world.enter(|| {
        let options: Vec<String> = ["system", "light", "dark", "both", "mode:high_contrast", "mode:sepia"].map(String::from).into();
        let rules: Vec<bool> = crate::footer::mode_rows(laid.s, &options).iter().map(|o| o.rule_before).collect();
        assert_eq!(rules, [false, false, false, false, true, false]);
        let named: Vec<String> = ["mode:sepia", "mode:night"].map(String::from).into();
        assert!(crate::footer::mode_rows(laid.s, &named).iter().all(|o| !o.rule_before), "nothing to part them from");
    });
}

/// Finding 5: the filter was rebuilt as soon as it had text, so typing "bad"
/// left "b" and focus on the page.
#[test]
fn regression_4188_the_filter_keeps_focus_while_typing() {
    let laid = lay_out(DESKTOP, |_| {});
    let field = of_kind(&laid, "text_input");
    assert_eq!(field.len(), 1, "the filter");
    for typed in ["h", "he", "hel"] {
        laid.h.world.enter(|| laid.h.text_input_change(0)(typed.into()));
        laid.h.flush();
        assert_eq!(of_kind(&laid, "text_input"), field, "the same field after {typed:?}");
    }
    assert_eq!(laid.h.world.enter(|| laid.s.filter.peek()), "hel");
}

fn key(laid: &Laid, key: &str) -> KeyOutcome {
    let event = AppKeyEvent::down(key, key);
    let outcome = laid.h.world.enter(|| laid.s.files_key_event(&event));
    laid.h.flush();
    outcome
}

/// Finding 12: a row's key held whether it was open or under the cursor, so a
/// press rebuilt it, focus fell to the page, and Up, Down and Enter did
/// nothing.
#[test]
fn regression_4188_a_pressed_row_keeps_focus_and_the_arrows_work() {
    let two = format!(r#"{HELLO},{{"path":"design/other.screen.json","kind":"screen","format":3}}"#);
    let laid = lay_out_open(DESKTOP, "", |s| list(s, &two), |_| {});
    let rows = (node_of(&laid, "hello"), node_of(&laid, "other"));
    laid.h.world.enter(|| laid.s.open_file(FILE.into()));
    laid.h.flush();
    assert_eq!((node_of(&laid, "hello"), node_of(&laid, "other")), rows, "opening restyles the rows in place");
    bridge::fake::focus(Some(&laid.h.world.enter(|| laid.s.labels.peek().files)));
    assert_eq!(key(&laid, "Enter"), KeyOutcome::Default, "no cursor yet: the focused row's own press");
    assert_eq!(key(&laid, "ArrowDown"), KeyOutcome::PreventDefault);
    assert_eq!(laid.h.world.enter(|| laid.s.cursor.peek()), "design/other.screen.json");
    assert_eq!((node_of(&laid, "hello"), node_of(&laid, "other")), rows, "so does the cursor");
    assert_eq!(key(&laid, "Enter"), KeyOutcome::PreventDefault, "the cursor's row, not the focused one");
    assert_eq!(laid.h.world.enter(|| laid.s.current.peek()), "design/other.screen.json");
    bridge::fake::focus(None);
}

/// Finding 7: one design's renderer error stayed up over every design opened
/// after it, until **Try again**.
#[test]
fn regression_4188_a_renderer_error_does_not_stick_to_the_next_design() {
    let two = format!(r#"{HELLO},{{"path":"design/card.component.json","kind":"component","format":3}}"#);
    let laid = lay_out_open(DESKTOP, FILE, |s| list(s, &two), |s| s.renderer.set(Some("boom for badge".into())));
    laid.shown("boom for badge").expect("this design's error");
    laid.h.world.enter(|| {
        laid.s.current.set("design/card.component.json".into());
        connect(laid.s, "design/card.component.json".into());
    });
    laid.h.flush();
    let all = laid.all();
    assert!(all.iter().any(|t| t == &opening("card")), "{all:?}");
    assert!(!all.iter().any(|t| t.contains("boom")), "{all:?}");
}

/// Findings 11 and 17: an app was headed and copied by its drawn screen's name
/// ("Home"), and Light + dark copied as `both`.
#[test]
fn regression_4188_an_app_is_named_and_copied_as_itself() {
    let app = "design/showcase.app.json";
    let upload = serde_json::json!({
        "format": 3, "kind": "app", "path": app, "root": "design/home.screen.json",
        "app": {"name": "Showcase"},
        "definitions": {"design/home.screen.json": {"name": "Home", "doc": "The first screen."}},
        "offered": ["brand"], "theme": "brand",
        "themes": [{"name": "brand", "modes": {"light": {"scheme": "light"}, "dark": {"scheme": "dark"}}}],
    })
    .to_string();
    let listed = format!(r#"{{"path":"{app}","kind":"app","name":"Showcase","format":3}}"#);
    let laid = lay_out_open(DESKTOP, app, |s| list(s, &listed), |s| s.d3.design.set(Design3::read(&upload)));
    assert!(laid.text("Home").is_none() && laid.text("The first screen.").is_none(), "{:?}", laid.all());
    assert!(laid.all().iter().filter(|t| *t == "Showcase").count() >= 2, "the row and the settings head: {:?}", laid.all());
    let copied = || laid.h.world.enter(|| laid.s.head_reference());
    assert_eq!(copied(), format!("{app} › Showcase"));
    laid.h.world.enter(|| laid.s.d3.pick_look("both".into()));
    laid.h.flush();
    assert_eq!(copied(), format!("{app} › Showcase in brand, light and dark"));
    let _ = ThemeChoice::default();
}

/// Finding 16: the file side and the stage stood 24 px apart, and the rules
/// over their feet didn't meet.
#[test]
fn regression_4188_the_side_and_footer_rules_meet() {
    let laid = lay_out(DESKTOP, |_| {});
    let (side, footer) = (foot_of(&laid, "Follow edits"), foot_of(&laid, "Both"));
    assert!(footer.x - (side.x + side.width) <= 1.0, "no gap: {side:?} {footer:?}");
    assert_eq!((side.y, side.height), (footer.y, footer.height), "one line across");
}

/// Finding 19: "Can't read" wrapped and made its row 40 px tall, and the
/// group headings touched the card's edge.
#[test]
fn regression_4188_marks_stay_on_one_line_and_headings_off_the_edge() {
    let broken = r#"{"path":"design/a_very_long_broken_name_indeed.screen.json","kind":"unreadable"}"#;
    let entries = format!("{HELLO},{broken}");
    let laid = lay_out_open(DESKTOP, FILE, |s| list(s, &entries), |_| {});
    let mark = laid.must_text("Can't read");
    assert_eq!(mark.width, "Can't read".len() as f32 * CHAR_ADVANCE, "whole, on one line");
    assert!(mark.x + mark.width <= 240.0, "inside the file side: {mark:?}");
    assert_eq!(laid.must_text("Screens").x, laid.must_text("hello").x, "headings on the rows' column");
}

/// Finding 19: toasts came up over **Follow edits** at the file side's foot.
/// The host's positioner centres them along the top.
#[test]
fn regression_4188_toasts_stay_clear_of_follow_edits() {
    let laid = lay_out(DESKTOP, |_| {});
    let mut under = Vec::new();
    for portal in of_kind(&laid, "portal") {
        nodes(&laid, portal, &|_| true, &mut under);
    }
    let justify: Vec<JustifyContent> = under.iter().filter_map(|n| laid.styles.get(n)).filter_map(|r| r.justify_content).collect();
    let kinds: Vec<String> = under.iter().filter_map(|n| laid.h.kind_of(*n)).collect();
    assert_eq!(justify, [JustifyContent::Center], "bottom left is FlexStart: {kinds:?}");
}
