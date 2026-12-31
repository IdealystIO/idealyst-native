use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE, ORANGE};

/// Trees by height and trunk width.
#[component(lazy)]
pub fn TwoGroups() -> Element {
    let dot = SeriesKind::Scatter(PointStyle::new(4.0).hover(8.0));
    let birch = [(4.1, 11.0), (5.0, 13.5), (5.6, 12.8), (6.3, 16.0), (7.2, 17.4)];
    let oak = [(5.2, 24.0), (6.0, 27.5), (7.1, 33.0), (8.4, 36.0), (9.0, 41.5)];
    let points = |trees: [(f64, f64); 5]| trees.map(|(x, y)| datum(x, y)).to_vec();
    let spec = ChartSpec::new(vec![
        Series::new("Birch", dot.clone(), BLUE, points(birch)),
        Series::new("Oak", dot, ORANGE, points(oak)),
    ])
    .x(Axis::linear().domain(Domain::fixed(3.0, 10.0)).tick_format(|m| format!("{m} m")))
    .y(Axis::linear().tick_format(|cm| format!("{cm} cm")))
    .legend(true);

    ui! {
        Plot { Chart(spec = spec) }
    }
}
