//! Real layout of a `SplitView`'s side region (`tests/common`: host-mock
//! tree mirrored into Taffy).

mod common;

use common::lay_out;
use idea_ui::Typography;
use idea_ui_layout::{InspectorPhone, SplitMode, SplitView};
use runtime_core::{ui, Element, FlexDirection, Length, StyleRules, Tokenized};

const DESKTOP: f32 = 1440.0;
const PHONE: f32 = 390.0;
const HEIGHT: f32 = 800.0;

/// A pane's content that brings its own scroller and fills what it is
/// given, as a web view or a chat log does.
fn filling_content() -> Element {
    let fill = || StyleRules {
        flex_direction: Some(FlexDirection::Column),
        flex_grow: Some(Tokenized::Literal(1.0)),
        min_height: Some(Tokenized::Literal(Length::Px(0.0))),
        ..Default::default()
    };
    ui! {
        scroll_view(style = fill) {
            Typography(content = "LOG".to_string())
        }
    }
}

fn inspector(phone: InspectorPhone, open: bool) -> Element {
    ui! {
        SplitView(
            mode = SplitMode::Inspector,
            phone = phone,
            open = open,
            bare = true,
            side_scrolls = false,
            width = Some(600.0),
            first = ui! { Typography(content = "CANVAS".to_string()) },
            second = filling_content(),
        )
    }
}

/// ade #979: a pane's content that fills its height (a `webview`) got
/// none, since the pane was always a scroller and content in a scroller
/// is its own height. With `side_scrolls = false` the pane is a plain
/// column, and its content fills the pane's height beside the canvas and
/// in a phone's swap alike.
#[test]
fn regression_979_a_pane_that_does_not_scroll_gives_its_content_its_height() {
    for (width, phone, open) in [(DESKTOP, InspectorPhone::Dock, false), (PHONE, InspectorPhone::Swap, true)] {
        let laid = lay_out(width, HEIGHT, || inspector(phone, open));
        let scrollers: Vec<u32> = laid.styles.keys().copied().filter(|n| laid.h.kind_of(*n).is_some_and(|k| k.starts_with("scroll_view"))).collect();
        assert_eq!(scrollers.len(), 1, "the content's own scroller alone, at {width}:\n{}", laid.h.tree(laid.root));
        let frame = laid.frames[&scrollers[0]];
        assert_eq!(frame.height, HEIGHT, "the content fills the pane's height at {width}:\n{}", laid.h.tree(laid.root));
        // A plain `Some(width)` still reads as the reactive width; beside
        // the canvas the content stands inside the pane's 1 px rule.
        let expected = if width == DESKTOP { 600.0 - 1.0 } else { PHONE };
        assert_eq!(frame.width, expected, "the pane's width at {width}");
    }
}
