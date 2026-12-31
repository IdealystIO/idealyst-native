use std::rc::Rc;

use charts::prelude::*;
use idea_ui::{Button, Stack};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE, ORANGE};

const ROUNDS: [[f64; 5]; 3] =
    [[4.0, 7.0, 3.0, 8.0, 5.0], [9.0, 2.0, 6.0, 4.0, 8.0], [3.0, 8.0, 9.0, 2.0, 6.0]];

/// Bars that move to their new heights, and turn orange from 7 up.
#[component(lazy)]
pub fn NewNumbers() -> Element {
    let round = signal(0);
    // Made once, here. Made inside `rx!`, every spec would look new.
    let high: StyleFn = Rc::new(|mark| {
        let color = if mark.datum.y >= 7.0 { ORANGE } else { BLUE };
        MarkOverride::color(color)
    });
    let spec = rx!({
        let bar = SeriesKind::Bar(BarStyle::new(4.0).max_width(48.0));
        let data = points(&ROUNDS[round.get() % ROUNDS.len()]);
        ChartSpec::new(vec![Series::new("Score", bar, BLUE, data).styled(high.clone())])
            .x(Axis::category(["Ann", "Ben", "Cat", "Dan", "Eve"]))
            .y(Axis::linear().domain(Domain::fixed(0.0, 10.0)))
    });

    ui! {
        Stack {
            Plot {
                Chart(
                    spec = spec,
                    value_transition = Some(Transition::new(420, Easing::EaseInOut)),
                    color_transition = Some(Transition::new(180, Easing::EaseOut)),
                )
            }
            Button(label = "Next round", on_click = move || round.update(|n| n + 1))
        }
    }
}
