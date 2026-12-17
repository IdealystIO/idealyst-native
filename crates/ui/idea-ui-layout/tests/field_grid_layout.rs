//! Real layout of a `FieldGrid`'s columns (`tests/common`: host-mock tree
//! mirrored into Taffy, every node at the browser's `min-width: auto`).

mod common;

use common::lay_out;
use idea_ui::Typography;
use idea_ui_layout::FieldGrid;
use runtime_core::{ui, DisplayKind, Element, FlexDirection, Length, StyleRules, Tokenized};

/// Wide enough for the `Sm` two-column form.
const DESKTOP: f32 = 1024.0;
/// The CrewForge dialog's width.
const DIALOG: f32 = 620.0;
const HEIGHT: f32 = 800.0;
/// Each of the time field's two AM/PM chips.
const CHIP: f32 = 180.0;

/// A field whose row ends in fixed-width adornments: a flexible input,
/// then two chips. Its min-content width is the two chips, wider than
/// half the dialog.
fn time_field() -> Element {
    let row = || StyleRules {
        flex_direction: Some(FlexDirection::Row),
        ..Default::default()
    };
    let input = || StyleRules {
        flex_grow: Some(Tokenized::Literal(1.0)),
        min_width: Some(Tokenized::Literal(Length::Px(0.0))),
        height: Some(Tokenized::Literal(Length::Px(32.0))),
        ..Default::default()
    };
    let chip = || StyleRules {
        width: Some(Tokenized::Literal(Length::Px(CHIP))),
        flex_shrink: Some(Tokenized::Literal(0.0)),
        height: Some(Tokenized::Literal(Length::Px(32.0))),
        ..Default::default()
    };
    ui! {
        view(style = row) {
            view(style = input) {}
            view(style = chip) {}
            view(style = chip) {}
        }
    }
}

/// CrewForge #3611: a clock field with AM/PM chips in a two-column
/// `FieldGrid` inside a 620-wide dialog overflowed its column on the web.
/// The tracks were `1fr`, whose minimum in CSS is `auto` (the field's
/// min-content, here the two chips), so the browser widened the first
/// column and pushed the second past the grid's edge. The tracks are now
/// `minmax(0, 1fr)`, which a browser splits evenly whatever the fields'
/// intrinsic widths.
///
/// This harness lays out with the native engine (Taffy), which already
/// kept the columns equal with `1fr` for this field and let the chips
/// overflow the field instead, so it cannot show the browser's widening.
/// The closest reachable check is the one below: the tracks the grid
/// hands every backend, which the web lowers verbatim to
/// `grid-template-columns: minmax(0px, 1fr) minmax(0px, 1fr)`; and the
/// native layout still splitting the row evenly with them.
#[test]
fn regression_3611_field_grid_columns_stay_equal_with_intrinsic_width_fields() {
    let dialog = || StyleRules {
        width: Some(Tokenized::Literal(Length::Px(DIALOG))),
        ..Default::default()
    };
    let laid = lay_out(DESKTOP, HEIGHT, || {
        ui! {
            view(style = dialog) {
                FieldGrid(columns = 2_usize) {
                    time_field()
                    Typography(content = "Crew".to_string())
                }
            }
        }
    });
    let grid = *laid
        .styles
        .iter()
        .find(|(_, r)| r.display == Some(DisplayKind::Grid))
        .map(|(n, _)| n)
        .unwrap_or_else(|| panic!("no grid node:\n{}", laid.h.tree(laid.root)));
    let zero_min_fr = runtime_core::TrackSize::Minmax(
        Box::new(runtime_core::TrackSize::Px(0.0)),
        Box::new(runtime_core::TrackSize::Fr(1.0)),
    );
    assert_eq!(
        laid.styles[&grid].grid_template_columns,
        Some(vec![zero_min_fr.clone(), zero_min_fr]),
        "two zero-minimum fractional tracks at `Sm` and up"
    );
    let grid_frame = laid.frames[&grid];
    assert_eq!(grid_frame.width, DIALOG, "the grid fills the dialog");
    let items = laid.h.children_of(grid);
    assert_eq!(items.len(), 2, "two fields:\n{}", laid.h.tree(laid.root));
    let (first, second) = (laid.frames[&items[0]], laid.frames[&items[1]]);
    assert_eq!(first.y, second.y, "two columns at `Sm` and up");
    assert_eq!(
        first.width, second.width,
        "the columns split the row evenly: {first:?} / {second:?}"
    );
    assert!(
        second.x + second.width <= grid_frame.x + grid_frame.width,
        "the second column ends inside the grid: {second:?} in {grid_frame:?}"
    );
    assert!(first.width < 2.0 * CHIP, "the field's chips no longer widen its column: {first:?}");
}
