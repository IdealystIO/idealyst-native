//! The two navigator-outlet defaults resolve as their placements need,
//! on the layout engine every native and GPU backend uses.
//!
//! - A: an outlet filling a BOUNDED parent (a column the window sizes,
//!   with a header above) takes `outlet_fill_rules`: exactly the space
//!   left, whatever the screen's height.
//! - B: an outlet in SCROLL CONTENT (a vertical scroller, with a footer
//!   after it) takes `outlet_scroll_content_rules`: as tall as its screen,
//!   and filling what a short screen leaves, so the footer follows it.
//!
//! The vocabulary picks the default (`runtime-vocabulary`'s
//! `navigator_outlet_fill` tests pin the choice); this file pins what each
//! choice lays out to. REGRESSION (#3855): with the bounded default in a
//! scroller the outlet collapsed and the footer drew over the screen.

use runtime_layout::{LayoutNode, LayoutTree};
use runtime_shared::primitives::navigator::{outlet_fill_rules, outlet_scroll_content_rules};
use runtime_shared::{Length, StyleRules};

const VIEW_W: f32 = 300.0;
const VIEW_H: f32 = 400.0;
const HEADER_H: f32 = 50.0;
const FOOTER_H: f32 = 80.0;

fn fixed_height(tree: &mut LayoutTree, h: f32) -> LayoutNode {
    let node = tree.new_node();
    tree.set_style(node, &StyleRules { height: Some(Length::Px(h).into()), ..Default::default() });
    node
}

/// `root(viewport) > column > [header, outlet(rules) > screen(screen_h)]`.
fn bounded(outlet_rules: &StyleRules, screen_h: f32) -> (LayoutTree, LayoutNode) {
    let mut tree = LayoutTree::new();
    let root = tree.new_node();
    let column = tree.new_node();
    tree.set_style(
        column,
        &StyleRules {
            width: Some(Length::Percent(100.0).into()),
            height: Some(Length::Percent(100.0).into()),
            ..Default::default()
        },
    );
    tree.add_child(root, column);
    let header = fixed_height(&mut tree, HEADER_H);
    tree.add_child(column, header);
    let outlet = tree.new_node();
    tree.set_style(outlet, outlet_rules);
    tree.add_child(column, outlet);
    let screen = fixed_height(&mut tree, screen_h);
    tree.add_child(outlet, screen);
    tree.compute(root, VIEW_W, VIEW_H);
    (tree, outlet)
}

/// `root(viewport) > scroll_view(vertical) > [outlet(rules) > screen(screen_h), footer]`.
fn in_scroller(outlet_rules: &StyleRules, screen_h: f32) -> (LayoutTree, LayoutNode, LayoutNode) {
    let mut tree = LayoutTree::new();
    let root = tree.new_node();
    let scroller = tree.new_node();
    tree.set_overflow_scroll(scroller, false);
    tree.add_child(root, scroller);
    let outlet = tree.new_node();
    tree.set_style(outlet, outlet_rules);
    tree.add_child(scroller, outlet);
    let screen = fixed_height(&mut tree, screen_h);
    tree.add_child(outlet, screen);
    let footer = fixed_height(&mut tree, FOOTER_H);
    tree.add_child(scroller, footer);
    tree.compute(root, VIEW_W, VIEW_H);
    (tree, outlet, footer)
}

#[test]
fn a_bounded_outlet_fills_the_space_left_for_any_screen() {
    for screen_h in [100.0, 1000.0] {
        let (tree, outlet) = bounded(&outlet_fill_rules(), screen_h);
        assert_eq!(
            tree.frame_of(outlet).height,
            VIEW_H - HEADER_H,
            "a {screen_h}px screen: the outlet takes the space under the header, no more"
        );
    }
}

#[test]
fn regression_outlet_in_a_scroll_view_collapsed_to_zero_height() {
    // A tall screen: the outlet is as tall as it, the footer follows.
    let (tree, outlet, footer) = in_scroller(&outlet_scroll_content_rules(), 1000.0);
    assert_eq!(tree.frame_of(outlet).height, 1000.0, "the outlet grows with its screen");
    assert_eq!(tree.frame_of(footer).y, 1000.0, "the footer sits after the screen");

    // A short screen: the outlet fills what the footer leaves.
    let (tree, outlet, footer) = in_scroller(&outlet_scroll_content_rules(), 100.0);
    assert_eq!(tree.frame_of(outlet).height, VIEW_H - FOOTER_H, "a short screen still fills the page");
    assert_eq!(tree.frame_of(footer).y, VIEW_H - FOOTER_H, "the footer sits at the bottom");
}

/// Why the handler doesn't use the bounded default in a scroller: it
/// sizes the outlet to the viewport's leftover, not the screen, and the
/// footer lands on top of the screen.
#[test]
fn the_bounded_default_in_a_scroller_puts_the_footer_over_the_screen() {
    let (tree, outlet, footer) = in_scroller(&outlet_fill_rules(), 1000.0);
    assert!(tree.frame_of(outlet).height < 1000.0, "the outlet is shorter than its screen");
    assert!(tree.frame_of(footer).y < 1000.0, "the footer overlaps the screen");
}
