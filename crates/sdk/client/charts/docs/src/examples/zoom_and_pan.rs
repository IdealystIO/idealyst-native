use charts::prelude::*;
use idea_ui::{variant, Button, Stack, StackAxis};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE};

const ALL: Domain = Domain::fixed(0.0, 99.0);

/// A hundred points, and a window onto them.
#[component(lazy)]
pub fn ZoomAndPan() -> Element {
    let window = signal(ALL);
    let wave = (0..100).map(|x| (x as f64 / 6.0).sin() * x as f64);
    let data = points(&wave.collect::<Vec<_>>());
    let spec = rx!({
        let line = Series::new("Wave", SeriesKind::line(), BLUE, data.clone());
        ChartSpec::new(vec![line]).x(Axis::linear().domain(window.get()))
    });

    ui! {
        Stack {
            Plot { Chart(spec = spec) }
            Stack(axis = StackAxis::Row) {
                Button(label = "Zoom in", on_click = move || {
                    window.update(|now| now.zoom(0.5, 0.5))
                })
                Button(
                    label = "Earlier",
                    variant = variant::Outlined,
                    on_click = move || window.update(|now| now.translate(-0.25)),
                )
                Button(
                    label = "Later",
                    variant = variant::Outlined,
                    on_click = move || window.update(|now| now.translate(0.25)),
                )
                Button(
                    label = "Show all",
                    variant = variant::Outlined,
                    on_click = move || window.set(ALL),
                )
            }
        }
    }
}
