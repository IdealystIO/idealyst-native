//! An image's author-given size (`image(intrinsic_size = (w, h))`) lays
//! out before its file decodes, the same on every backend that uses this
//! tree (#3859): unstyled it is `w × h`; with only a width styled the
//! height follows the aspect ratio; an author `aspect_ratio` or size wins;
//! and it replaces the backend's decoded measure while set.

use std::rc::Rc;

use runtime_layout::{LayoutNode, LayoutTree, Size};
use runtime_shared::{FlexDirection, Length, StyleRules};

const VIEW_W: f32 = 400.0;
const VIEW_H: f32 = 1000.0;

/// `root > column > [image, below]`; returns the tree, the image and the
/// node below it (which must not move when the image loads).
fn page(image_style: StyleRules) -> (LayoutTree, LayoutNode, LayoutNode, LayoutNode) {
    let mut tree = LayoutTree::new();
    let root = tree.new_node();
    let column = tree.new_node();
    tree.set_style(
        column,
        &StyleRules {
            flex_direction: Some(FlexDirection::Column),
            align_items: Some(runtime_shared::AlignItems::FlexStart),
            ..Default::default()
        },
    );
    tree.add_child(root, column);
    let image = tree.new_node();
    tree.set_author_style(image, &image_style);
    tree.add_child(column, image);
    let below = tree.new_node();
    tree.set_style(below, &StyleRules { height: Some(Length::Px(10.0).into()), ..Default::default() });
    tree.add_child(column, below);
    (tree, root, image, below)
}

fn compute(tree: &mut LayoutTree, root: LayoutNode) {
    tree.compute(root, VIEW_W, VIEW_H);
}

#[test]
fn an_unstyled_image_takes_the_hinted_size_before_it_decodes() {
    let (mut tree, root, image, below) = page(StyleRules::default());
    tree.set_image_size_hint(image, Some((320.0, 180.0)));
    compute(&mut tree, root);
    let f = tree.frame_of(image);
    assert_eq!((f.width, f.height), (320.0, 180.0));
    assert_eq!(tree.frame_of(below).y, 180.0, "the space below the image is reserved");
}

#[test]
fn a_styled_width_gives_the_height_by_aspect_ratio() {
    let (mut tree, root, image, below) =
        page(StyleRules { width: Some(Length::Px(200.0).into()), ..Default::default() });
    tree.set_image_size_hint(image, Some((800.0, 600.0)));
    compute(&mut tree, root);
    let f = tree.frame_of(image);
    assert_eq!((f.width, f.height), (200.0, 150.0));
    assert_eq!(tree.frame_of(below).y, 150.0);
}

#[test]
fn a_percent_width_follows_the_ratio_too() {
    let (mut tree, root, image, _) =
        page(StyleRules { width: Some(Length::Percent(100.0).into()), ..Default::default() });
    tree.set_image_size_hint(image, Some((1600.0, 900.0)));
    compute(&mut tree, root);
    let f = tree.frame_of(image);
    assert_eq!((f.width, f.height), (VIEW_W, VIEW_W * 9.0 / 16.0));
}

#[test]
fn an_author_size_or_aspect_ratio_wins() {
    let (mut tree, root, image, _) = page(StyleRules {
        width: Some(Length::Px(100.0).into()),
        height: Some(Length::Px(100.0).into()),
        ..Default::default()
    });
    tree.set_image_size_hint(image, Some((800.0, 600.0)));
    compute(&mut tree, root);
    let f = tree.frame_of(image);
    assert_eq!((f.width, f.height), (100.0, 100.0), "an author width and height win");

    let (mut tree, root, image, _) = page(StyleRules {
        width: Some(Length::Px(100.0).into()),
        aspect_ratio: Some(2.0),
        ..Default::default()
    });
    tree.set_image_size_hint(image, Some((800.0, 600.0)));
    compute(&mut tree, root);
    assert_eq!(tree.frame_of(image).height, 50.0, "an author aspect ratio wins");

    // Dropping the author's ratio brings the hint's back.
    tree.set_author_style(image, &StyleRules { width: Some(Length::Px(100.0).into()), ..Default::default() });
    compute(&mut tree, root);
    assert_eq!(tree.frame_of(image).height, 75.0, "the hint's ratio returns");
}

#[test]
fn the_hint_replaces_the_decoded_measure_and_dropping_it_restores_it() {
    let (mut tree, root, image, _) = page(StyleRules::default());
    // What a native backend installs once the bitmap decodes.
    tree.set_measure_fn(image, Rc::new(|_, _| Size { width: 50.0, height: 50.0 }));
    tree.set_image_size_hint(image, Some((320.0, 180.0)));
    compute(&mut tree, root);
    let f = tree.frame_of(image);
    assert_eq!((f.width, f.height), (320.0, 180.0), "the author's size wins over the decoded one");

    tree.set_image_size_hint(image, None);
    compute(&mut tree, root);
    let f = tree.frame_of(image);
    assert_eq!((f.width, f.height), (50.0, 50.0), "without the hint the decoded size is back");
}

#[test]
fn a_size_that_is_not_positive_is_ignored() {
    let (mut tree, root, image, _) = page(StyleRules::default());
    tree.set_image_size_hint(image, Some((0.0, 100.0)));
    compute(&mut tree, root);
    let f = tree.frame_of(image);
    assert_eq!((f.width, f.height), (0.0, 0.0));
}
