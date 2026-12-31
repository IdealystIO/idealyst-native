use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{points, Plot, BLUE, FAINT_GREEN, ORANGE, YELLOW};

/// Response times against what was promised.
#[component(lazy)]
pub fn Limits() -> Element {
    let times = points(&[140.0, 155.0, 150.0, 170.0, 260.0, 310.0, 280.0, 190.0, 165.0]);
    let line = Series::new("Response", SeriesKind::line(), BLUE, times);
    let spec = ChartSpec::new(vec![line])
        .y(Axis::linear().include_zero(true).tick_format(|ms| format!("{ms} ms")))
        .annotate(Annotation::y_band(0.0, 200.0, FAINT_GREEN).label("Normal"))
        .annotate(Annotation::y_line(300.0, ORANGE).dashed([6.0, 4.0]).label("Limit"))
        .annotate(Annotation::x_line(4.0, YELLOW).label("Release"));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
