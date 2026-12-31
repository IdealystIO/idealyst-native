use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{points, Plot, BLUE};

/// Thirty days of bars, with a label on every seventh.
#[component(lazy)]
pub fn TickLabels() -> Element {
    let sales = (0..30).map(|day| 2000.0 + (day * 37 % 23) as f64 * 100.0);
    let sales = points(&sales.collect::<Vec<_>>());
    let bar = SeriesKind::Bar(BarStyle::new(2.0));
    let spec = ChartSpec::new(vec![Series::new("Sales", bar, BLUE, sales)])
        .x(Axis::category((1..=30).map(|day| format!("{day} Jun"))).label_every(7))
        .y(Axis::linear()
            .include_zero(true)
            .tick_format(|v| format!("${:.0}k", v / 1000.0)));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
