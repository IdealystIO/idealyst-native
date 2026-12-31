//! Real layout of a `DialogFooter` (`tests/common`: host-mock tree mirrored
//! into Taffy) holding `block = dialog_block()` buttons, at phone and wider
//! widths.

mod common;

use common::{lay_out, Laid};
use idea_ui::{variant, Button};
use idea_ui_layout::{dialog_block, DialogFooter};
use runtime_core::{ui, Element, Length, StyleRules, Tokenized};
use runtime_layout::Frame;

/// A 390px phone's sheet, less its padding.
const SHEET: f32 = 358.0;
const PHONE: f32 = 390.0;
const HEIGHT: f32 = 800.0;

fn footer(pane: f32, width: f32, build: fn() -> Element) -> Laid {
    lay_out(pane, HEIGHT, || {
        let sized = move || StyleRules {
            width: Some(Tokenized::Literal(Length::Px(width))),
            ..Default::default()
        };
        ui! { view(style = sized) { build() } }
    })
}

fn verb(label: &'static str) -> Element {
    ui! { Button(label = label, block = dialog_block()) }
}

fn two() -> Element {
    ui! {
        DialogFooter {
            Button(label = "Cancel", variant = variant::Ghost, block = dialog_block())
            verb("Create")
        }
    }
}

/// The frame of the button whose label is `label`: its text's parent.
fn button(laid: &Laid, label: &str) -> Frame {
    let text = format!("text \"{label}\"");
    let parent = parent_of_kind(laid, laid.root, &text).unwrap_or_else(|| panic!("no button {label:?}:\n{}", laid.h.tree(laid.root)));
    laid.frames[&parent]
}

fn parent_of_kind(laid: &Laid, node: u32, kind: &str) -> Option<u32> {
    let children = laid.h.children_of(node);
    if children.iter().any(|c| laid.h.kind_of(*c).as_deref() == Some(kind)) {
        return Some(node);
    }
    children.into_iter().find_map(|c| parent_of_kind(laid, c, kind))
}

/// LumiTask #4380: on a phone a `DialogFooter` stacked Cancel over the verb,
/// both full width. Two verbs now share one row in equal widths.
#[test]
fn regression_4380_a_phone_footer_is_one_row_of_equal_buttons() {
    let laid = footer(PHONE, SHEET, two);
    let (cancel, create) = (button(&laid, "Cancel"), button(&laid, "Create"));
    assert_eq!(cancel.y, create.y, "one row: {cancel:?} {create:?}");
    assert!((cancel.width - create.width).abs() < 0.5, "equal widths: {cancel:?} {create:?}");
    assert_eq!(cancel.x, 0.0, "the way out on the left");
    assert!(create.x > cancel.x + cancel.width, "the verb on the right, after a gap");
    assert!((create.x + create.width - SHEET).abs() < 0.5, "the two fill the sheet: {create:?}");
}

/// #4380: a long label doesn't take width from the other button.
#[test]
fn regression_4380_a_long_label_keeps_the_shares_equal() {
    let laid = footer(PHONE, SHEET, || {
        ui! { DialogFooter { verb("Cancel") verb("Delete permanently") } }
    });
    let (cancel, delete) = (button(&laid, "Cancel"), button(&laid, "Delete permanently"));
    assert_eq!(cancel.y, delete.y);
    assert!((cancel.width - delete.width).abs() < 0.5, "{cancel:?} {delete:?}");
}

/// #4380: three verbs don't fit a phone's row, so they stack, full width,
/// in reading order.
#[test]
fn regression_4380_three_verbs_stack_on_a_phone() {
    let laid = footer(PHONE, SHEET, || {
        ui! { DialogFooter { verb("Cancel") verb("Archive instead") verb("Delete") } }
    });
    let frames = ["Cancel", "Archive instead", "Delete"].map(|l| button(&laid, l));
    for f in &frames {
        assert!((f.width - SHEET).abs() < 0.5, "full width: {f:?}");
    }
    assert!(frames[0].y < frames[1].y && frames[1].y < frames[2].y, "top to bottom: {frames:?}");
}

#[test]
fn regression_4380_one_verb_fills_a_phone_footer() {
    let laid = footer(PHONE, SHEET, || ui! { DialogFooter { verb("Done") } });
    assert!((button(&laid, "Done").width - SHEET).abs() < 0.5);
}

/// #4380 changes the phone form only: from `Sm` the buttons hug their
/// labels at the card's right edge, however many there are.
#[test]
fn regression_4380_from_sm_the_footer_is_a_right_aligned_row() {
    const CARD: f32 = 560.0;
    for pane in [640.0, 1440.0] {
        for (build, labels) in [
            (two as fn() -> Element, &["Cancel", "Create"][..]),
            (
                (|| ui! { DialogFooter { verb("Cancel") verb("Archive instead") verb("Delete") } }) as fn() -> Element,
                &["Cancel", "Archive instead", "Delete"][..],
            ),
        ] {
            let laid = footer(pane, CARD, build);
            let frames: Vec<Frame> = labels.iter().map(|l| button(&laid, l)).collect();
            assert!(frames.windows(2).all(|w| w[0].y == w[1].y && w[0].x < w[1].x), "one row: {frames:?}");
            assert!(frames.iter().all(|f| f.width < CARD / 2.0), "they hug their labels: {frames:?}");
            let last = frames.last().unwrap();
            assert!((last.x + last.width - CARD).abs() < 0.5, "right-aligned: {last:?}");
        }
    }
}
