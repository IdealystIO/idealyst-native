use charts::prelude::*;
use idea_ui::{Stack, StackAlign, StackAxis, Typography, typography_kind};
use idealyst::{component, ui, Element};

use crate::examples::look::{points, PlotStyles, GREEN};

/// A total, and how it got there.
#[component(lazy)]
pub fn BesideANumber() -> Element {
    #[cfg(target_arch = "wasm32")]
    canvas_native::register_from_chunk();

    let sales = points(&[21.0, 24.0, 23.0, 29.0, 27.0, 33.0, 38.0]);
    let line = Series::new("Sales", SeriesKind::smooth_line(), GREEN, sales);

    ui! {
        Stack(axis = StackAxis::Row, align = StackAlign::Center) {
            Typography(content = "38 sold today", kind = typography_kind::H3)
            view(style = PlotStyles::spark()) {
                Chart(spec = ChartSpec::new(vec![line]).sparkline())
            }
        }
    }
}
