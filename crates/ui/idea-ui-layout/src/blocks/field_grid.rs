//! [`FieldGrid`] — fields in columns on a wide screen, one column on a
//! phone (rule `field-grid`).

use runtime_core::{component, component_styles, ui, DisplayKind, Element, FlexDirection, GridPlacement, Length, TrackSize};

/// Fields in `columns` columns on a tablet or desktop and in one on a
/// phone, `md` apart both ways. Reading order is source order at every
/// width, so a form reads the same on both.
///
/// ```ignore
/// FieldGrid(columns = 2_usize) {
///     Field(label = Some("First name".to_string()), …)
///     Field(label = Some("Last name".to_string()), …)
///     FieldGridRow { Textarea(label = Some("Notes".to_string()), …) }
/// }
/// ```
#[component(declarative, children)]
pub fn FieldGrid(
    /// Columns from `Sm` up: 1, 2 or 3. A phone always has one.
    #[prop(static, default = 2usize)]
    columns: usize,
    /// The fields, in reading order at every width. A field that spans
    /// the row is wrapped in a [`FieldGridRow`].
    children: Vec<Element>,
) -> Element {
    ui! {
        view(style = FieldGridStyles::root().cols(
            if columns == 0 {
                FieldGridCols::One
            } else if columns == 1 {
                FieldGridCols::One
            } else if columns == 2 {
                FieldGridCols::Two
            } else {
                FieldGridCols::Three
            }
        )) {
            children
        }
    }
}

component_styles! {
    FieldGrid<idea_ui::IdeaThemeRef> {
        slot root {
            // One column track is an equal share of the row whose minimum
            // is zero (`minmax(0, 1fr)`). A bare `1fr` has an `auto`
            // minimum, the widest field's min-content, so a field with
            // intrinsic-width adornments (a time input's AM/PM chips)
            // widened its own track and pushed the row's last column past
            // the grid's edge. With a zero minimum the columns stay equal
            // and each field fits the width it is given.
            base(t) {
                display: DisplayKind::Grid,
                grid_template_columns: vec![TrackSize::Minmax(TrackSize::Px(0.0).into(), TrackSize::Fr(1.0).into())],
                gap: t.spacing.md(),
                width: Length::pct(100.0),
            }
            // From `sm` only: a phone is one column whatever the count.
            variant cols {
                one(_t) {}
                #[default]
                two(_t) {
                    breakpoint sm(_t) {
                        grid_template_columns: vec![
                            TrackSize::Minmax(TrackSize::Px(0.0).into(), TrackSize::Fr(1.0).into()),
                            TrackSize::Minmax(TrackSize::Px(0.0).into(), TrackSize::Fr(1.0).into()),
                        ],
                    }
                }
                three(_t) {
                    breakpoint sm(_t) {
                        grid_template_columns: vec![
                            TrackSize::Minmax(TrackSize::Px(0.0).into(), TrackSize::Fr(1.0).into()),
                            TrackSize::Minmax(TrackSize::Px(0.0).into(), TrackSize::Fr(1.0).into()),
                            TrackSize::Minmax(TrackSize::Px(0.0).into(), TrackSize::Fr(1.0).into()),
                        ],
                    }
                }
            }
        }
    }
}

/// A child of a [`FieldGrid`] that spans every column: a notes box, an
/// address line.
///
/// ```ignore
/// FieldGrid(columns = 2_usize) {
///     Field(…)
///     FieldGridRow { Textarea(label = Some("Notes".to_string()), …) }
/// }
/// ```
#[component(declarative, children)]
pub fn FieldGridRow(
    /// The field.
    children: Vec<Element>,
) -> Element {
    ui! { view(style = FieldGridRowStyles::root()) { children } }
}

component_styles! {
    FieldGridRow<idea_ui::IdeaThemeRef> {
        slot root {
            base(_t) {
                flex_direction: FlexDirection::Column,
                // Every column: `GridPlacement::SPAN_ALL`, spelled out.
                grid_column: GridPlacement::Lines(1, -1),
            }
        }
    }
}
