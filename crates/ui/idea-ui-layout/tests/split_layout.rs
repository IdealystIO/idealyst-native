//! Real layout of a `SplitView`'s side region (`tests/common`: host-mock
//! tree mirrored into Taffy).

mod common;

use common::lay_out;
use idea_ui::Typography;
use idea_ui_layout::{InspectorPhone, SplitMode, SplitResize, SplitView};
use runtime_core::{signal, ui, Cursor, Element, FlexDirection, Length, StyleRules, Tokenized};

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

/// #2979: a resizable split draws its side region at the signal's width,
/// in place of `SPLIT_NAV_WIDTH` or `width`, and puts the handle's 8 px
/// strip over the rule, the split's full height.
#[test]
fn a_resizable_split_draws_its_side_at_the_signals_width_with_the_handle_on_the_rule() {
    for (mode, side_on_left) in [(SplitMode::Nav, true), (SplitMode::Detail, false), (SplitMode::Inspector, false)] {
        let laid = lay_out(DESKTOP, HEIGHT, || {
            ui! {
                SplitView(
                    mode = mode,
                    first = ui! { Typography(content = "FIRST".to_string()) },
                    second = ui! { Typography(content = "SECOND".to_string()) },
                    resize = Some(SplitResize::new(signal(500.0))),
                )
            }
        });
        let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
        let side = laid
            .styles
            .iter()
            .find(|(_, r)| r.width == px(500.0))
            .map(|(n, _)| laid.frames[n])
            .unwrap_or_else(|| panic!("{mode:?}: no region at the signal's width:\n{}", laid.h.tree(laid.root)));
        assert_eq!(side.width, 500.0, "{mode:?}");
        let rule_x = if side_on_left { side.x + side.width } else { side.x };
        assert_eq!(side.x, if side_on_left { 0.0 } else { DESKTOP - 500.0 }, "{mode:?}");
        let strip = laid
            .styles
            .iter()
            .find(|(_, r)| r.cursor == Some(Cursor::ColResize))
            .map(|(n, _)| laid.frames[n])
            .unwrap_or_else(|| panic!("{mode:?}: no handle:\n{}", laid.h.tree(laid.root)));
        assert_eq!((strip.x, strip.width), (rule_x - 4.0, 8.0), "{mode:?}: centred on the rule");
        assert_eq!((strip.y, strip.height), (0.0, HEIGHT), "{mode:?}: the split's full height");
    }
}
