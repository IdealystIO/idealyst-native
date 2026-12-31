//! `/sdk/charts/series`

use docs_kit::{Api, DocPage, Example, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::{
    AreaUnderLine, BesideANumber, BusyHours, JoinThePoints, ReadsAndWrites, TwoGroups,
};

/// The kinds of series a chart can draw.
#[component(declarative)]
pub fn SeriesPage() -> Element {
    ui! {
        DocPage(title = "Series", summary = "Lines, areas, bars, points and heatmaps, and how to style each.") {
            Prose(md = r#"
                A series has a name, a kind, a color and a list of points. `datum(x, y)` makes a point. The
                kind decides how the points are drawn, and one chart can mix kinds.

                | Kind | Draws |
                |---|---|
                | `SeriesKind::line()` | Straight lines from point to point |
                | `SeriesKind::smooth_line()` | A curve through the points |
                | `SeriesKind::step_line(StepAt::After)` | Flat steps |
                | `SeriesKind::area()` | A line, filled down to the axis |
                | `SeriesKind::bar()` | A bar for each point |
                | `SeriesKind::scatter()` | A dot for each point |
                | `SeriesKind::heatmap(ramp)` | A grid of colored cells |
            "#)

            Section(id = "lines", title = "Lines") {
                Prose(md = "The same eight points look different depending on how you join them.")
                Example(file = "join_the_points") { JoinThePoints() }
                Prose(md = r#"
                    Use steps for a value that holds until it changes, such as a price or the number of people
                    in a room. A straight line between two readings would suggest it drifted from one to the
                    other. `StepAt::After` holds each value until the next point, `StepAt::Before` jumps as
                    soon as it leaves a point, and `StepAt::Mid` changes halfway.

                    The smooth curve never goes above or below the points it joins, so it doesn't show a peak
                    that isn't in the data.

                    For more control, build the kind from a style:
                    `SeriesKind::Line(LineStyle::new(2.0).smooth())`. `LineStyle` also sets the width, a dash
                    pattern and a marker for each point.
                "#)
            }

            Section(id = "areas", title = "Areas") {
                Prose(md = r#"
                    An area is a line with a fill under it. The fill uses the series' color, either at one
                    strength or fading from top to bottom as it does here.
                "#)
                Example(file = "area_fill") { AreaUnderLine() }
            }

            Section(id = "bars", title = "Bars") {
                Prose(md = r#"
                    When a chart has several bar series, they share each slot on the x axis. Draw them side by
                    side to compare them, or stacked to show the total.
                "#)
                Example(file = "reads_and_writes") { ReadsAndWrites() }
                Prose(md = r#"
                    `max_width` stops bars getting too wide when there are only a few of them. `gap` leaves
                    space between bars that touch. In a stack, the gap is cut from the bars themselves, so the
                    total keeps its height, and a piece shorter than the gap can disappear. Both are in
                    pixels, and neither applies unless you set it. Give all the series in a stack the same
                    `BarStyle`, or their edges won't line up.

                    `.legend(true)` adds the legend. It wraps onto another line when it runs out of room.
                "#)
            }

            Section(id = "points", title = "Points") {
                Prose(md = r#"
                    A scatter chart draws a dot for each point and doesn't join them. Use it to show how two
                    measurements relate. `PointStyle` sets the size and shape of a dot, and how large it gets
                    when someone points at it.
                "#)
                Example(file = "two_groups") { TwoGroups() }
            }

            Section(id = "heatmaps", title = "Heatmaps") {
                Prose(md = r#"
                    A heatmap colors each cell of a grid by its value. Each series is one row, and
                    `cell(column, row, value)` makes a cell in it.
                "#)
                Example(file = "busy_hours") { BusyHours() }
                Prose(md = r#"
                    - Use `Axis::category` for both axes. It leaves room for whole cells at the edges.
                    - Row 0 is at the bottom, because the y axis points up as it does in every chart. To read
                      from the top down, list the rows in reverse, as this example does.
                    - `domain(0.0, 100.0)` sets the values at the two ends of the color ramp. Without it each
                      row uses its own lowest and highest value, and the same color means a different number
                      in each.
                    - A row has a range of colors instead of one, so it doesn't appear in the legend.
                "#)
            }

            Section(id = "sparkline", title = "Small charts beside a number") {
                Prose(md = r#"
                    `.sparkline()` removes the grid, the labels, the titles and the legend, and gives their
                    space to the plot. What's left is small enough to sit in a table cell or next to a total.
                "#)
                Example(file = "beside_a_number") { BesideANumber() }
                Prose(md = r#"
                    To remove less, use `.grid(false)` or `.labels(false)` on one axis, or `.bare()` for both.
                    An axis with no labels and no title takes no space.
                "#)
            }

            Section(id = "api", title = "API") {
                Api(items = "LineStyle, Interpolation, StepAt, AreaStyle, AreaFill, BarStyle, BarLayout, PointStyle, HeatmapStyle, ColorRamp")
            }
        }
    }
}
