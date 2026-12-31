use charts::prelude::*;
use idea_ui::{Slider, Stack, StackAlign};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{Plot, BLUE};

/// A gauge that follows a slider.
#[component(lazy)]
pub fn DiskGauge() -> Element {
    let used = signal(72.0_f32);
    let spec = rx!({
        let used = used.get();
        RadialSpec::gauge("Disk", used as f64, 100.0, BLUE)
            .center(format!("{used:.0}%"))
            .center_sub("of the disk used")
    });

    ui! {
        Stack(align = StackAlign::Center) {
            Plot { RadialChart(spec = spec) }
            Slider(value = used, max = 100.0, on_change = move |v| used.set(v))
        }
    }
}
