//! Real layout of a `Toolbar` row (`tests/common`: host-mock tree mirrored
//! into Taffy): when its `end` controls share the line with `start`, and
//! when they wrap under it.

mod common;

use common::lay_out;
use idea_ui::Tab;
use idea_ui_layout::{Toolbar, ToolbarTabs, TOOLBAR_START_MIN};
use runtime_core::{signal, stylesheet, ui, Length};
use runtime_layout::Frame;

const PHONE: f32 = 390.0;

/// Three glyph controls' worth of width: wider than what a 200 px start
/// reservation leaves at 390, narrower than what a short count leaves.
const END_WIDTH: f32 = 220.0;

stylesheet! {
    FixedEnd<()> {
        base(_t) {
            width: Length::Px(END_WIDTH),
            height: Length::Px(32.0),
            flex_shrink: 0.0,
        }
    }
}

/// The row's `start` and `end` seats, in order: the first line's items
/// under the toolbar's column, through any layout-transparent anchors.
fn seats(laid: &common::Laid) -> (Frame, Frame) {
    fn items(h: &host_mock::Harness, node: u32, out: &mut Vec<u32>) {
        for c in h.children_of(node) {
            if h.kind_of(c).as_deref() == Some("anchor") {
                items(h, c, out);
            } else {
                out.push(c);
            }
        }
    }
    let mut column = Vec::new();
    items(&laid.h, laid.root, &mut column);
    let mut row = Vec::new();
    items(&laid.h, column[0], &mut row);
    assert_eq!(row.len(), 2, "start and end seats:\n{}", laid.h.tree(laid.root));
    (laid.frames[&row[0]], laid.frames[&row[1]])
}

/// LumiTask #2873 (CrewForge's list toolbar): a short `start` (a list's
/// count) kept a fixed 200 px for itself, so at 390 the controls at the
/// right wrapped to a line of their own though the count needed a third
/// of that. `start` takes only what its content needs at least, and the
/// controls stay on its line.
#[test]
fn regression_short_start_content_keeps_the_controls_on_its_line_on_a_phone() {
    let laid = lay_out(PHONE, 800.0, || {
        ui! {
            Toolbar(
                start = Some(ui! { text { "23 workers" } }),
                end = Some(ui! { view(style = FixedEnd()) {} }),
            )
        }
    });
    let (start, end) = seats(&laid);
    assert!(
        end.y < start.y + start.height && start.y < end.y + end.height,
        "the controls share the count's line: start {start:?}, end {end:?}\n{}",
        laid.h.tree(laid.root)
    );
    assert!((end.width - END_WIDTH).abs() < 0.5, "the controls keep their width: {end:?}");
    assert!(end.x + end.width <= PHONE + 0.5, "the controls stay inside the row: {end:?}");
    assert!(start.x + start.width <= end.x + 0.5, "the count ends before the controls: {start:?} / {end:?}");
}

/// Tabs still keep [`TOOLBAR_START_MIN`]: one pill and "N more" need it,
/// so controls that would leave them less wrap under the tabs.
#[test]
fn tabs_keep_their_room_and_the_controls_wrap_under_them() {
    let laid = lay_out(PHONE, 800.0, || {
        let tabs = signal(vec![Tab::new("all", "All"), Tab::new("active", "Active"), Tab::new("archived", "Archived")]);
        ui! {
            Toolbar(
                start = Some(ui! { ToolbarTabs(tabs = tabs, active = "all".to_string()) }),
                end = Some(ui! { view(style = FixedEnd()) {} }),
            )
        }
    });
    let (start, end) = seats(&laid);
    assert!(start.width >= TOOLBAR_START_MIN - 0.5, "the tabs keep their room: {start:?}");
    assert!(
        end.y >= start.y + start.height - 0.5,
        "the controls wrap under the tabs: start {start:?}, end {end:?}\n{}",
        laid.h.tree(laid.root)
    );
}
