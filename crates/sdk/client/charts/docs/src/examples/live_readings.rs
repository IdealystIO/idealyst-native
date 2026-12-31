use charts::prelude::*;
use idea_ui::{Button, Stack};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, GREEN};

/// A chart of a list that grows.
#[component(lazy)]
pub fn LiveReadings() -> Element {
    let readings = signal(vec![12.0, 14.5, 13.0, 16.0, 15.0]);
    let spec = rx!({
        let area = SeriesKind::area();
        let data = points(&readings.get());
        ChartSpec::new(vec![Series::new("Temperature", area, GREEN, data)])
            .y(Axis::linear().include_zero(true).tick_format(|c| format!("{c}°")))
    });

    ui! {
        Stack {
            Plot { Chart(spec = spec) }
            Button(label = "Take a reading", on_click = move || {
                readings.update(|before| {
                    let mut all = before.clone();
                    all.push(12.0 + (all.len() * 7 % 9) as f64);
                    all
                });
            })
        }
    }
}
