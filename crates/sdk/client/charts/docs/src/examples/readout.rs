use charts::prelude::*;
use idea_ui::Stack;
use idealyst::{component, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE, ORANGE};

fn describe(hover: &Option<ChartHover>) -> String {
    let Some(hover) = hover else { return "Point at the chart".to_string() };
    let names = ["This year", "Last year"];
    let values = hover.entries.iter();
    let values = values.map(|e| format!("{}: {}", names[e.series], e.datum.y));
    values.collect::<Vec<_>>().join(", ")
}

/// Every series' value under the pointer, in words.
#[component(lazy)]
pub fn Readout() -> Element {
    let hovered = signal(None::<ChartHover>);
    let line = SeriesKind::smooth_line();
    let this_year = points(&[20.0, 34.0, 31.0, 45.0, 52.0, 49.0]);
    let last_year = points(&[18.0, 22.0, 27.0, 30.0, 33.0, 41.0]);
    let spec = ChartSpec::new(vec![
        Series::new("This year", line.clone(), BLUE, this_year),
        Series::new("Last year", line, ORANGE, last_year),
    ])
    .x(Axis::category(["Jan", "Feb", "Mar", "Apr", "May", "Jun"]))
    .legend(true);

    ui! {
        Stack {
            Plot { Chart(spec = spec, on_hover = move |hover| hovered.set(hover)) }
            text { move || hovered.with(describe) }
        }
    }
}
