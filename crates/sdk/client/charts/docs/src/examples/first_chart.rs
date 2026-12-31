use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE};

/// Visits to a site, week by week.
#[component(lazy)]
pub fn FirstChart() -> Element {
    let visits = vec![
        datum(1.0, 310.0),
        datum(2.0, 420.0),
        datum(3.0, 390.0),
        datum(4.0, 560.0),
        datum(5.0, 610.0),
        datum(6.0, 580.0),
        datum(7.0, 720.0),
    ];
    let line = Series::new("Visits", SeriesKind::smooth_line(), BLUE, visits);
    let spec = ChartSpec::new(vec![line])
        .x(Axis::linear().tick_format(|week| format!("Week {week}")))
        .y(Axis::linear().tick_format(|visits| format!("{visits}")));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
