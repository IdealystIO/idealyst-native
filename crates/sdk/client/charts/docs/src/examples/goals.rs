use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE, GREEN, ORANGE};

/// Three goals for a day. The first is the outermost ring.
#[component(lazy)]
pub fn Goals() -> Element {
    let rings = vec![
        RadialBar::new("Move", 82.0, ORANGE),
        RadialBar::new("Stand", 60.0, BLUE),
        RadialBar::new("Sleep", 45.0, GREEN),
    ];
    let spec = RadialSpec::new(rings).thickness(18.0).gap(8.0).labels(true);

    ui! {
        Plot { RadialChart(spec = spec) }
    }
}
