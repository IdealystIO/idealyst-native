//! `LayoutTree::set_backend_size`: the slot a virtualizer gives a row
//! whose size the author stated (`ItemSize::Known`). It is a backend layer
//! under the author's style: a restyle that says nothing about the size
//! keeps it, an author size wins while declared, and dropping that
//! declaration brings the slot back.

use runtime_layout::{LayoutNode, LayoutTree};
use runtime_shared::{Color, Length, StyleRules, Tokenized};

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Length::Px(v).into())
}

/// A 400×300 column root holding `row`, which holds a 40×20 box.
fn row_tree() -> (LayoutTree, LayoutNode, LayoutNode) {
    let mut tree = LayoutTree::new();
    let root = tree.new_node();
    tree.set_author_style(root, &StyleRules { width: px(400.0), height: px(300.0), ..Default::default() });
    let row = tree.new_node();
    let content = tree.new_node();
    tree.set_author_style(content, &StyleRules { width: px(40.0), height: px(20.0), ..Default::default() });
    tree.add_child(root, row);
    tree.add_child(row, content);
    (tree, root, row)
}

fn height(tree: &mut LayoutTree, root: LayoutNode, row: LayoutNode) -> f32 {
    tree.compute(root, 400.0, 300.0);
    tree.frame_of(row).height
}

#[test]
fn backend_size_is_a_slot_under_the_author_style() {
    let (mut tree, root, row) = row_tree();
    assert_eq!(height(&mut tree, root, row), 20.0, "content height before a slot");

    tree.set_backend_size(row, false, Some(50.0));
    assert_eq!(height(&mut tree, root, row), 50.0, "the row fills its slot");

    // A restyle that says nothing about height (a hover tint) keeps it.
    let tint = StyleRules {
        background: Some(Tokenized::Literal(Color("#ff0000".to_string()))),
        ..Default::default()
    };
    tree.set_author_style(row, &tint);
    assert_eq!(height(&mut tree, root, row), 50.0, "an unrelated restyle keeps the slot");

    // The author's own height wins while declared...
    tree.set_author_style(row, &StyleRules { height: px(30.0), ..Default::default() });
    assert_eq!(height(&mut tree, root, row), 30.0, "author height wins");
    // ...a new slot written meanwhile is what it reverts to...
    tree.set_backend_size(row, false, Some(60.0));
    assert_eq!(height(&mut tree, root, row), 30.0, "still the author's");
    tree.set_author_style(row, &tint);
    assert_eq!(height(&mut tree, root, row), 60.0, "dropping it restores the slot");

    // ...and `None` returns the row to its content's size.
    tree.set_backend_size(row, false, None);
    assert_eq!(height(&mut tree, root, row), 20.0, "auto again");
}

#[test]
fn backend_size_on_the_horizontal_axis_writes_width() {
    let (mut tree, root, row) = row_tree();
    tree.set_backend_size(row, true, Some(120.0));
    tree.compute(root, 400.0, 300.0);
    let f = tree.frame_of(row);
    assert_eq!((f.width, f.height), (120.0, 20.0));
}
