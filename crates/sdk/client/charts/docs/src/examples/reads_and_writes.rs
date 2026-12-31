use charts::prelude::*;
use idea_ui::{SegmentOption, SegmentedControl, Stack};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE, ORANGE};

fn spec(stacked: bool) -> ChartSpec {
    let bar = SeriesKind::Bar(BarStyle::new(3.0).max_width(24.0).gap(2.0));
    let reads = points(&[42.0, 55.0, 48.0, 61.0, 70.0, 66.0]);
    let writes = points(&[18.0, 22.0, 30.0, 25.0, 28.0, 35.0]);
    ChartSpec::new(vec![
        Series::new("Reads", bar.clone(), BLUE, reads),
        Series::new("Writes", bar, ORANGE, writes),
    ])
    .bars(if stacked { BarLayout::Stacked } else { BarLayout::Grouped })
    .x(Axis::category(["Jan", "Feb", "Mar", "Apr", "May", "Jun"]))
    .y(Axis::linear().include_zero(true))
    .legend(true)
}

/// Two series of bars, side by side or stacked.
#[component(lazy)]
pub fn ReadsAndWrites() -> Element {
    let layout = signal("grouped".to_string());
    ui! {
        Stack {
            SegmentedControl(
                value = layout,
                on_change = move |id| layout.set(id),
                options = vec![
                    SegmentOption::new("grouped", "Side by side"),
                    SegmentOption::new("stacked", "Stacked"),
                ],
            )
            Plot { Chart(spec = rx!(spec(layout.get() == "stacked"))) }
        }
    }
}
