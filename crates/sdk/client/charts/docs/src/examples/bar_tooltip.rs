use charts::prelude::*;
use charts::DEFAULT_Y_AXIS_WIDTH;
use idealyst::{component, signal, ui, Element, Length, StyleRules};

use crate::examples::look::{points, Plot, PlotStyles, BLUE};

const DAYS: [&str; 5] = ["Mon", "Tue", "Wed", "Thu", "Fri"];
const GAP: f32 = 8.0;

/// Beside the bar, on the side that has more room.
fn beside(hover: &Option<ChartHover>) -> StyleRules {
    let mut rules = StyleRules::default();
    let Some(hover) = hover else { return rules };
    let hit = hover.entries[0];
    let MarkBounds::Rect(bar) = hit.bounds else { return rules };
    let plot = hover.at.plot;

    rules.top = Some(Length::Px(hit.position.y).into());
    if bar.x < plot.width / 2.0 {
        // The bubble's box starts at the axis labels, the plot after them.
        let left = DEFAULT_Y_AXIS_WIDTH + bar.x + bar.w + GAP;
        rules.left = Some(Length::Px(left).into());
    } else {
        rules.right = Some(Length::Px(plot.width - bar.x + GAP).into());
    }
    rules
}

/// Bars that say their value when you point at them.
#[component(lazy)]
pub fn BarTooltip() -> Element {
    let hovered = signal(None::<ChartHover>);
    let orders = points(&[34.0, 51.0, 47.0, 62.0, 58.0]);
    let bar = SeriesKind::Bar(BarStyle::new(4.0).max_width(48.0));
    let spec = ChartSpec::new(vec![Series::new("Orders", bar, BLUE, orders)])
        .x(Axis::category(DAYS))
        .y(Axis::linear().include_zero(true));
    let words = move || {
        let hit = hovered.get().map(|h| h.entries[0].datum);
        hit.map(|d| format!("{}: {} orders", DAYS[d.x as usize], d.y)).unwrap_or_default()
    };

    ui! {
        Plot {
            Chart(spec = spec, on_hover = move |hover| hovered.set(hover))
            if hovered.get().is_some() {
                view(style = PlotStyles::tip().inline_with(move || hovered.with(beside))) {
                    text(style = PlotStyles::tip_text()) { words }
                }
            }
        }
    }
}
