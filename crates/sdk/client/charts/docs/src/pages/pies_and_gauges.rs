//! `/sdk/charts/pies-and-gauges`

use docs_kit::{Api, DocPage, Example, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::{DiskGauge, Goals, WhereFrom};

/// Parts of a whole, and progress around a circle.
#[component(declarative)]
pub fn PiesAndGaugesPage() -> Element {
    ui! {
        DocPage(title = "Pies and gauges", summary = "Show parts of a whole, or how full something is.") {
            Section(id = "pie", title = "Pies and donuts") {
                Prose(md = r#"
                    `PieSpec::donut(slices, 0.62)` draws a ring. The number is how much of the circle the hole
                    takes up, so `0.0` gives you a pie. `center` and `center_sub` put text in the hole.
                "#)
                Example(file = "where_from") { WhereFrom() }
                Prose(md = r#"
                    `labels` puts each slice's name inside it, outside it, or outside with a line pointing to it
                    (`PieLabels::Leader`). Small slices don't have room for a name inside. You can also turn
                    on `.legend(true)`.

                    `pad_angle` leaves a gap between slices. The gap is cut from the slices on both sides, so
                    the line between two shares stays in the right place. A slice thinner than the gap is drawn
                    whole.

                    A slice of zero or less isn't drawn and isn't counted in the total. A slice with
                    `visible: false` isn't counted either, but it stays in the legend so that the reader can
                    turn it back on.
                "#)
            }

            Section(id = "gauge", title = "Gauges") {
                Prose(md = r#"
                    `RadialSpec::gauge(name, value, max, color)` draws an arc with its opening at the bottom.
                "#)
                Example(file = "disk_gauge") { DiskGauge() }
                Prose(md = "A value over the maximum fills the arc and stops there.")
            }

            Section(id = "rings", title = "Several rings") {
                Prose(md = r#"
                    `RadialSpec::new(bars)` draws one ring for each value. The first is the outermost.
                "#)
                Example(file = "goals") { Goals() }
                Prose(md = r#"
                    All the rings share one scale, from 0 to 100. Set `min` and `max` on the spec to change it.
                    They aren't worked out from your data, because the largest value would then always be a full
                    circle.
                "#)
            }

            Section(id = "angles", title = "Angles") {
                Prose(md = r#"
                    Every angle you set is in degrees, clockwise from the top. `start_angle` is where the first
                    slice begins, and `total_angle` is how far around the chart goes: 180 gives a half circle.
                "#)
            }

            Section(id = "api", title = "API") {
                Api(items = "PieSpec, Slice, PieLabels, RadialSpec, RadialBar")
            }
        }
    }
}
