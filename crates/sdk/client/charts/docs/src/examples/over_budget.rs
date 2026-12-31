use std::rc::Rc;

use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{points, Plot, BLUE, ORANGE};

const BUDGET: f64 = 100.0;

/// Months over budget are orange.
#[component(lazy)]
pub fn OverBudget() -> Element {
    let warn: StyleFn = Rc::new(|mark| {
        if mark.datum.y > BUDGET {
            MarkOverride::color(ORANGE)
        } else {
            MarkOverride::default()
        }
    });
    let spent = points(&[72.0, 88.0, 121.0, 95.0, 134.0, 81.0]);
    let bar = SeriesKind::Bar(BarStyle::new(4.0).max_width(40.0));
    let bars = Series::new("Spent", bar, BLUE, spent).styled(warn);
    let spec = ChartSpec::new(vec![bars])
        .x(Axis::category(["Jan", "Feb", "Mar", "Apr", "May", "Jun"]))
        .y(Axis::linear().include_zero(true))
        .annotate(Annotation::y_line(BUDGET, ORANGE).dashed([6.0, 4.0]).label("Budget"));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
