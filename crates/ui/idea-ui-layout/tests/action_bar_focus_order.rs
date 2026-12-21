//! LumiTask #3778: an `ActionBar` put its primary first in the source and
//! reversed the row from `Sm` up (`row-reverse`) to draw it on the right,
//! so Tab went Save, then Cancel: right to left, against what is drawn
//! (WCAG 2.4.3). It showed up in the arena's design-judgment run.
//!
//! Keyboard focus moves through the verbs in tree order on every backend
//! (DOM order on web, the view tree's order natively), so the check is
//! that tree order is reading order: top to bottom down the phone's
//! stack, left to right along a row. Frames come from real layout
//! (`tests/common`: host-mock tree mirrored into Taffy).

mod common;

use std::rc::Rc;

use common::{lay_out, Laid};
use idea_ui_layout::{Action, ActionBar, PhoneActions};
use runtime_core::{ui, Element};

const PHONE: f32 = 390.0;
const TABLET: f32 = 820.0;
const DESKTOP: f32 = 1440.0;
const HEIGHT: f32 = 800.0;

fn bar(phone: PhoneActions, note: Option<&str>) -> Element {
    let noop: Rc<dyn Fn()> = Rc::new(|| {});
    ui! {
        view {
            ActionBar(
                primary = Some(Action::new("Save", noop.clone())),
                secondary = vec![Action::new("Cancel", noop.clone()), Action::new("Discard", noop.clone())],
                note = note.map(str::to_string),
                phone = phone,
            )
        }
    }
}

/// The verbs' labels in tree (focus) order, each with its frame's left
/// edge and vertical center.
fn verbs_in_focus_order(laid: &Laid) -> Vec<(String, f32, f32)> {
    fn walk(laid: &Laid, n: u32, out: &mut Vec<(String, f32, f32)>) {
        let kind = laid.h.kind_of(n).unwrap_or_default();
        if kind.starts_with("pressable") {
            let label = label_inside(laid, n).unwrap_or_else(|| panic!("an unlabelled verb:\n{}", laid.h.tree(laid.root)));
            let f = laid.frames[&n];
            out.push((label, f.x, f.y + f.height / 2.0));
            return;
        }
        for c in laid.h.children_of(n) {
            walk(laid, c, out);
        }
    }
    fn label_inside(laid: &Laid, n: u32) -> Option<String> {
        let kind = laid.h.kind_of(n).unwrap_or_default();
        if let Some(text) = kind.strip_prefix("text ") {
            return Some(text.trim_matches('"').to_string());
        }
        laid.h.children_of(n).into_iter().find_map(|c| label_inside(laid, c))
    }
    let mut out = Vec::new();
    walk(laid, laid.root, &mut out);
    out
}

fn labels(verbs: &[(String, f32, f32)]) -> Vec<&str> {
    verbs.iter().map(|(l, _, _)| l.as_str()).collect()
}

/// A phone's stack: the primary on top and first, the others below it in
/// the order given; focus goes down the stack.
#[test]
fn regression_3778_a_phone_stack_focuses_top_to_bottom() {
    let laid = lay_out(PHONE, HEIGHT, || bar(PhoneActions::Stacked, None));
    let verbs = verbs_in_focus_order(&laid);
    assert_eq!(labels(&verbs), ["Save", "Cancel", "Discard"], "{}", laid.h.tree(laid.root));
    for pair in verbs.windows(2) {
        assert!(pair[0].2 < pair[1].2, "{} is focused before {} but drawn below it", pair[0].0, pair[1].0);
    }
}

/// A row, on a phone that asked for one and from `Sm` up: the primary on
/// the right and last, the first secondary next to it; focus goes left to
/// right.
#[test]
fn regression_3778_a_row_focuses_left_to_right_ending_on_the_primary() {
    for (width, phone) in [
        (PHONE, PhoneActions::Row),
        (TABLET, PhoneActions::Stacked),
        (DESKTOP, PhoneActions::Stacked),
        (DESKTOP, PhoneActions::Row),
    ] {
        for note in [None, Some("Saving publishes the schedule to every crew.")] {
            let laid = lay_out(width, HEIGHT, || bar(phone, note));
            let verbs = verbs_in_focus_order(&laid);
            assert_eq!(labels(&verbs), ["Discard", "Cancel", "Save"], "{width} {phone:?}:\n{}", laid.h.tree(laid.root));
            for pair in verbs.windows(2) {
                assert!(
                    pair[0].1 < pair[1].1 && pair[0].2 == pair[1].2,
                    "{width} {phone:?}: {} is focused before {} but not drawn left of it on its line: {verbs:?}",
                    pair[0].0,
                    pair[1].0
                );
            }
        }
    }
}

/// From `Sm` up the verbs stay packed to the trailing edge: the primary's
/// right edge is the bar's.
#[test]
fn a_wide_row_keeps_its_verbs_at_the_trailing_edge() {
    let laid = lay_out(DESKTOP, HEIGHT, || bar(PhoneActions::Stacked, None));
    let save = common::find(&laid.h, laid.root, "text \"Save\"").expect("a Save label");
    let mut verb = save;
    while !laid.h.kind_of(verb).unwrap_or_default().starts_with("pressable") {
        verb = parent_of(&laid, laid.root, verb).expect("the label sits in its verb");
    }
    let f = laid.frames[&verb];
    assert!((f.x + f.width - DESKTOP).abs() < 1.0, "the primary ends at {}, not at the bar's edge {DESKTOP}", f.x + f.width);
}

fn parent_of(laid: &Laid, n: u32, child: u32) -> Option<u32> {
    let kids = laid.h.children_of(n);
    if kids.contains(&child) {
        return Some(n);
    }
    kids.into_iter().find_map(|c| parent_of(laid, c, child))
}
