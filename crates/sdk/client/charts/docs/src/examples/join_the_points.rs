use charts::prelude::*;
use idea_ui::{SegmentOption, SegmentedControl, Stack};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE};

fn joined(how: &str) -> SeriesKind {
    match how {
        "smooth" => SeriesKind::smooth_line(),
        "step" => SeriesKind::step_line(StepAt::After),
        _ => SeriesKind::line(),
    }
}

/// The same readings, joined three ways.
#[component(lazy)]
pub fn JoinThePoints() -> Element {
    let how = signal("straight".to_string());
    let heard = points(&[3.0, 3.0, 8.0, 7.0, 2.0, 2.0, 9.0, 5.0]);
    let spec = rx!(ChartSpec::new(vec![
        Series::new("Listeners", joined(&how.get()), BLUE, heard.clone()),
    ]));

    ui! {
        Stack {
            SegmentedControl(
                value = how,
                on_change = move |id| how.set(id),
                options = vec![
                    SegmentOption::new("straight", "Straight"),
                    SegmentOption::new("smooth", "Smooth"),
                    SegmentOption::new("step", "Steps"),
                ],
            )
            Plot { Chart(spec = spec) }
        }
    }
}
