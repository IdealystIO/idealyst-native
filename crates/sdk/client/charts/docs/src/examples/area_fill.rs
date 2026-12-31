use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{points, Plot, GREEN};

/// Rain through a week, filled down to zero.
#[component(lazy)]
pub fn AreaUnderLine() -> Element {
    let style = AreaStyle::default()
        .line(LineStyle::new(2.0).smooth())
        .fill(AreaFill::Gradient { top_opacity: 0.5, bottom_opacity: 0.05 });
    let rain = points(&[2.0, 5.0, 11.0, 8.0, 3.0, 6.0, 4.0]);
    let series = Series::new("Rain", SeriesKind::Area(style), GREEN, rain);
    let spec = ChartSpec::new(vec![series])
        .x(Axis::category(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]))
        .y(Axis::linear().include_zero(true).tick_format(|mm| format!("{mm} mm")));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
