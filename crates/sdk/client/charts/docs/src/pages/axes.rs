//! `/sdk/charts/axes`

use docs_kit::{Api, DocPage, Example, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::{Limits, SixHourly, TickLabels, ZoomAndPan};

/// Scales, tick labels, reference lines and zoom.
#[component(declarative)]
pub fn AxesPage() -> Element {
    ui! {
        DocPage(title = "Axes", summary = "Choose a scale, format the labels, mark a limit, and zoom in.") {
            Section(id = "kinds", title = "Choose a scale") {
                Prose(md = r#"
                    A `ChartSpec` has an `x` and a `y` axis. Both are linear unless you change them.

                    | Axis | Use it for |
                    |---|---|
                    | `Axis::linear()` | Numbers |
                    | `Axis::category(["Jan", "Feb"])` | Named slots. A point's `x` is its position in the list, from 0 |
                    | `Axis::time()` | Dates and times. A point's `x` is milliseconds since 1970, in UTC |
                    | `Axis::log()` | Numbers that span several powers of ten. Points at zero or below are left out |

                    Here is a time axis. It picks ticks that suit how long the data runs, from milliseconds up
                    to years:
                "#)
                Example(file = "six_hourly") { SixHourly() }
            }

            Section(id = "range", title = "Set the range") {
                Prose(md = r#"
                    An axis fits its data, and then extends to the nearest tick on each side. Call
                    `.include_zero(true)` when a chart should start from zero, which bars almost always
                    should: otherwise a bar twice as tall may stand for a value that is only slightly larger.

                    To choose the range yourself, use `.domain(Domain::fixed(0.0, 10.0))`.
                "#)
            }

            Section(id = "labels", title = "Format the labels") {
                Prose(md = r#"
                    `tick_format` takes a function that turns a tick's value into its label. When there are
                    too many categories to name them all, `label_every(7)` labels the first and then every
                    seventh after it.
                "#)
                Example(file = "tick_labels") { TickLabels() }
                Prose(md = r#"
                    Both change only the labels. Every bar, tick and gridline stays, and every bar still
                    responds to the pointer. `.title("USD")` names the axis.

                    `tick_format` compares by identity, so make the axis once and clone it if you rebuild the
                    spec often. A new closure each time makes each spec look different from the last.
                "#)
            }

            Section(id = "ticks", title = "Where the ticks go") {
                Prose(md = r#"
                    `tick_count` is the most ticks an axis may have. It uses fewer when that gives rounder
                    numbers.

                    - **Linear** ticks step by 1, 2 or 5 times a power of ten. Labels show as many decimals as
                      the step needs, and very small axes use scientific notation, such as `1.5e-9`.
                    - **Log** ticks fall on powers of ten. If those don't all fit, some are skipped. If there
                      is room to spare, ticks between them are added.
                    - **Time** ticks follow the clock in UTC. Up to 12 hours apart they line up with midnight,
                      then they step by whole days or weeks. Over three years or more, they fall on the first
                      of a month or a year.

                    A time label shows only what the step needs: `13:47:12.400`, `13:47:12`, `13:45`,
                    `Mar 11`, `Apr 2024` or `2024`. When times of day cover more than one day, midnight shows
                    the date.

                    To use the same rules in your own code, call the functions in `charts_core::ticks`.
                "#)
            }

            Section(id = "annotations", title = "Mark a limit or a period") {
                Prose(md = r#"
                    An annotation draws a line or a band behind or in front of your data, such as a target, a
                    normal range or the moment of a release.
                "#)
                Example(file = "limits") { Limits() }
                Prose(md = r#"
                    `y_line` and `x_line` draw lines, and `y_band` and `x_band` fill a range. You place them
                    with the same values as your data, so they stay in the right spot when the chart is resized
                    or zoomed. Lines are drawn over the data and bands behind it. Call `.above(…)` to change
                    that.

                    An annotation doesn't stretch the axis to fit. If your data goes up to 90 and the target is
                    500, the target isn't drawn, because making room for it would flatten everything else. Set
                    the range yourself if you want both.
                "#)
            }

            Section(id = "zoom", title = "Zoom and pan") {
                Prose(md = r#"
                    To zoom, keep the range in a signal and change it. `zoom(0.5, 0.5)` halves the range around
                    its middle, and `translate(0.25)` moves it a quarter of its width to the right.
                "#)
                Example(file = "zoom_and_pan") { ZoomAndPan() }
                Prose(md = r#"
                    The second number given to `zoom` is the point that stays still, from 0 at the left edge to
                    1 at the right. Pass the pointer's position there for a zoom that follows the cursor or a
                    pinch.

                    Both do nothing to `Domain::Auto`, which has no numbers to work from. If your chart starts
                    that way, `render(&spec, rect).x.domain()` tells you the range it chose.
                "#)
            }

            Section(id = "api", title = "API") {
                Api(items = "Axis, AxisKind, Domain, Annotation, AnnotationAt")
            }
        }
    }
}
