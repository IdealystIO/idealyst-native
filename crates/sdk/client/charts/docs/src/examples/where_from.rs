use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE, GREEN, ORANGE, YELLOW};

/// Where a site's visitors came from.
#[component(lazy)]
pub fn WhereFrom() -> Element {
    let slices = vec![
        Slice::new("Search", 620.0, BLUE),
        Slice::new("Direct", 340.0, ORANGE),
        Slice::new("Email", 210.0, GREEN),
        Slice::new("Social", 114.0, YELLOW),
    ];
    let spec = PieSpec::donut(slices, 0.62)
        .pad_angle(2.0)
        .labels(PieLabels::Leader)
        .center("1,284")
        .center_sub("visits");

    ui! {
        Plot { PieChart(spec = spec) }
    }
}
