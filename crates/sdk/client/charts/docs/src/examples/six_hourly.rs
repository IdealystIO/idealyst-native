use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE};

/// Midnight on 1 March 2026, UTC, in milliseconds.
const START: f64 = 1_772_323_200_000.0;
const SIX_HOURS: f64 = 6.0 * 60.0 * 60.0 * 1000.0;

/// A reading every six hours for three days.
#[component(lazy)]
pub fn SixHourly() -> Element {
    let level = [2.1, 3.4, 2.2, 3.3, 2.0, 3.6, 2.3, 3.5, 1.9, 3.7, 2.2, 3.8, 2.1];
    let data = level.iter().enumerate();
    let data = data.map(|(n, y)| datum(START + n as f64 * SIX_HOURS, *y)).collect();
    let line = Series::new("Tide", SeriesKind::smooth_line(), BLUE, data);
    let spec = ChartSpec::new(vec![line])
        .x(Axis::time())
        .y(Axis::linear().tick_format(|meters| format!("{meters} m")));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
