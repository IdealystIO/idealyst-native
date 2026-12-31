//! `/sdk/charts/hover`

use docs_kit::{Api, Code, DocPage, Example, Note, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::{BarTooltip, FollowOne, Readout};

/// Show values under the pointer, and pick out part of a chart.
#[component(declarative)]
pub fn HoverPage() -> Element {
    ui! {
        DocPage(title = "Hover and selection", summary = "Show the value under the pointer, and pick out part of a chart.") {
            Section(id = "hover", title = "Read the value under the pointer") {
                Prose(md = r#"
                    A chart calls `on_hover` as the pointer moves over it. In a `Chart` you get the point from
                    every series in that column, so you can show them together. When the pointer leaves, you get
                    `None`.
                "#)
                Example(file = "readout") { Readout() }
                Prose(md = r#"
                    On a touch screen the same thing happens as a finger drags across the chart.

                    In a `PieChart` or `RadialChart` you get the one slice or ring under the pointer, with its
                    label and value. The hole of a donut gives `None`. A ring responds along its whole length,
                    including the part that isn't filled.

                    `on_hover` runs on every move, even within the same column. If your work only depends on the
                    column, compare `entries` with the last ones first.

                    The chart also highlights the column it's on. Turn that off with
                    `highlight_on_hover = false`.
                "#)
            }

            Section(id = "tooltip", title = "Add a tooltip") {
                Prose(md = r#"
                    Charts don't come with a tooltip. The right colors, contents and position depend on your
                    app, so you draw it as an ordinary view and `on_hover` tells you where to put it.

                    The simplest place for it is the box that holds the chart:
                "#)
                Example(file = "bar_tooltip") { BarTooltip() }
                Prose(md = r#"
                    Each entry has a `position` and `bounds`, measured in pixels from the plot's top left
                    corner. `position` is one point: the center of a marker, the end of a bar, or the middle of
                    a slice. `bounds` is the whole shape, so you can place something beside it.

                    The `if` decides only whether the bubble is there. It doesn't rebuild the bubble while the
                    pointer moves from bar to bar, because its condition stays true. That's why the text and the
                    style are closures that read `hovered` themselves. If you read it into a `let` inside the
                    `if`, the tooltip would keep showing the first bar.
                "#)
                Note() {
                    Prose(md = r#"
                        Leave out the `else`. If you need one, give it `Position::Absolute` like the bubble, or
                        it takes a place in the layout and the page shifts each time the tooltip closes.
                    "#)
                }
            }

            Section(id = "over-everything", title = "Keep a tooltip on the screen") {
                Prose(md = r#"
                    A tooltip inside a small card can be cut off at the card's edge. To let it cover the rest of
                    the app, draw it at the root of your app instead, and work in window coordinates.

                    The `at` field of a hover has what you need:

                    | Field | What it is |
                    |---|---|
                    | `at.local` | The pointer, from the plot's corner |
                    | `at.window` | The pointer, in the window |
                    | `at.plot` | The plot's position and size in the window |
                    | `at.to_viewport(point)` | A point in the plot, moved to its place in the window |

                    First pick the point the bubble belongs to, then adjust it so the bubble fits:
                "#)
                Code(file = "keep_on_screen")
                Prose(md = r#"
                    This puts the bubble beside the mark. To follow the cursor, use `at.window` as the anchor.
                    To slide along the top of the chart, take x from `at.window` and y from `at.plot`.

                    `idealyst::viewport_size()` gives you the window's size and follows it as it changes. For the
                    bubble's size, bind a `Ref<ViewHandle>` to it and subscribe with `on_layout`, one frame later
                    with `after_animation_frame`, because the handle is empty until the view is mounted. Until
                    the first measurement the size is zero, and the bubble just doesn't switch sides.

                    If the root of your app scrolls, subtract its scroll offset or show the bubble with
                    `anchored_overlay`. The `charts-demo` example app has all three positions working.
                "#)
            }

            Section(id = "select", title = "Pick out a series") {
                Prose(md = r#"
                    `selected` takes the points you want to stand out, and `dim_others` fades every series that
                    has none of them.
                "#)
                Example(file = "follow_one") { FollowOne() }
                Prose(md = r#"
                    A `DatumRef` holds the series' position in the spec and the point's position in the series.
                    Hidden series keep their position, so a selection still fits after you hide one.

                    For a pie or a gauge, set `highlight.selected` on the spec to a list of slice positions.
                "#)
            }

            Section(id = "hits", title = "Find a mark yourself") {
                Prose(md = r#"
                    `render(&spec, rect)` lays a chart out without drawing it, and its `hit` field answers
                    questions about what is where:

                    | Call | Returns |
                    |---|---|
                    | `hit.contains(point)` | The bar, cell or slice that covers the point |
                    | `hit.nearest_within(point, 12.0)` | The nearest mark within 12 pixels |
                    | `hit.pick(point, 12.0)` | What covers the point, or else the nearest |
                    | `hit.column_at(point)` | Every series' value in that column |

                    It checks the shapes as they are drawn. The whole of a bar responds, down to its base, and a
                    slice responds up to its edges.
                "#)
            }

            Section(id = "api", title = "API") {
                Api(items = "ChartHover, PolarHover, PointerFrame, HitResult, MarkBounds, DatumRef, Highlight, HitIndex")
            }
        }
    }
}
