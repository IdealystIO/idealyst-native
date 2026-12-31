use charts::prelude::*;
use idea_ui::{SegmentOption, SegmentedControl, Stack};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE, GREEN, ORANGE};

const CITIES: [(&str, Color, [f64; 6]); 3] = [
    ("Oslo", BLUE, [2.0, 5.0, 11.0, 15.0, 17.0, 16.0]),
    ("Rome", ORANGE, [11.0, 14.0, 18.0, 23.0, 26.0, 26.0]),
    ("Lima", GREEN, [21.0, 19.0, 17.0, 16.0, 16.0, 15.0]),
];

/// Pick a city, and the others fade.
#[component(lazy)]
pub fn FollowOne() -> Element {
    let city = signal("Rome".to_string());
    let line = SeriesKind::Line(LineStyle::new(2.0).with_points(PointStyle::new(3.0)));
    let series = CITIES.map(|(name, color, degrees)| {
        Series::new(name, line.clone(), color, points(&degrees))
    });
    let spec = ChartSpec::new(series.to_vec()).legend(true);
    let picked = rx!({
        let picked = CITIES.iter().position(|(name, ..)| *name == city.get());
        let series = picked.unwrap_or(0);
        (0..6).map(|index| DatumRef { series, index }).collect::<Vec<_>>()
    });

    ui! {
        Stack {
            SegmentedControl(
                value = city,
                on_change = move |name| city.set(name),
                options = CITIES
                    .map(|(name, ..)| SegmentOption::new(name, name))
                    .to_vec(),
            )
            Plot { Chart(spec = spec, selected = picked, dim_others = true) }
        }
    }
}
