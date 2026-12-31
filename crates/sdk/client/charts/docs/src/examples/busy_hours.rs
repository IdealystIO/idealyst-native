use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE, FAINT_BLUE};

const HOURS: [&str; 6] = ["8:00", "10:00", "12:00", "14:00", "16:00", "18:00"];
/// Row 0 is drawn at the bottom, so the week is listed from its end.
const DAYS: [(&str, [f64; 6]); 5] = [
    ("Fri", [12.0, 30.0, 85.0, 60.0, 72.0, 95.0]),
    ("Thu", [10.0, 28.0, 70.0, 42.0, 38.0, 55.0]),
    ("Wed", [14.0, 35.0, 78.0, 40.0, 33.0, 48.0]),
    ("Tue", [9.0, 22.0, 64.0, 31.0, 30.0, 41.0]),
    ("Mon", [6.0, 18.0, 52.0, 25.0, 21.0, 30.0]),
];

/// Visitors to a café, by day and hour.
#[component(lazy)]
pub fn BusyHours() -> Element {
    let ramp = ColorRamp::two(FAINT_BLUE, BLUE);
    let style = HeatmapStyle::new(ramp).domain(0.0, 100.0);
    let row = |(y, (day, visitors)): (usize, &(&str, [f64; 6]))| {
        let cells = visitors.iter().enumerate();
        let cells = cells.map(|(x, n)| cell(x as f64, y as f64, *n));
        // The ramp colors the cells, so the series' own color isn't used.
        Series::new(*day, SeriesKind::Heatmap(style.clone()), BLUE, cells.collect())
    };
    let spec = ChartSpec::new(DAYS.iter().enumerate().map(row).collect())
        .x(Axis::category(HOURS))
        .y(Axis::category(DAYS.map(|(day, _)| day)));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
