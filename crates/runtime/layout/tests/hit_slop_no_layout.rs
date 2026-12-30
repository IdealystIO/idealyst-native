//! Hit slop never changes layout: a row of small buttons gets the same
//! frames with every `hit_slop_*` and `min_hit_size` set as without them.

use runtime_layout::{LayoutNode, LayoutTree};
use runtime_shared::{FlexDirection, Length, StyleRules, Tokenized};

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Length::Px(v).into())
}

/// A 300 x 100 row root holding three 28 x 28 buttons 4 px apart, with
/// `slop` merged into each button's style.
fn frames(slop: &StyleRules) -> Vec<(f32, f32, f32, f32)> {
    let mut tree = LayoutTree::new();
    let root = tree.new_node();
    tree.set_author_style(
        root,
        &StyleRules {
            width: px(300.0),
            height: px(100.0),
            flex_direction: Some(FlexDirection::Row),
            gap: px(4.0),
            ..Default::default()
        },
    );
    let buttons: Vec<LayoutNode> = (0..3)
        .map(|_| {
            let b = tree.new_node();
            let style = StyleRules { width: px(28.0), height: px(28.0), ..Default::default() }.merge(slop);
            tree.set_author_style(b, &style);
            tree.add_child(root, b);
            b
        })
        .collect();
    tree.compute(root, 300.0, 100.0);
    std::iter::once(root)
        .chain(buttons)
        .map(|n| {
            let f = tree.frame_of(n);
            (f.x, f.y, f.width, f.height)
        })
        .collect()
}

#[test]
fn hit_slop_and_min_hit_size_leave_every_frame_alone() {
    let slop = StyleRules {
        hit_slop_top: px(30.0),
        hit_slop_right: px(30.0),
        hit_slop_bottom: px(30.0),
        hit_slop_left: px(30.0),
        min_hit_size: px(44.0),
        ..Default::default()
    };
    assert_eq!(frames(&slop), frames(&StyleRules::default()));
}
