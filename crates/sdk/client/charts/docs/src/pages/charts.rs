//! `/sdk/charts`

use docs_kit::{Api, Code, DocPage, Example, Install, Note, Platforms, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::{FirstChart, LiveReadings};

/// Draw data as a chart.
#[component(declarative)]
pub fn ChartsPage() -> Element {
    ui! {
        DocPage(
            title = "Charts",
            summary = "Line, area, bar, scatter, heatmap, pie and gauge charts that update with your data.",
        ) {
            Prose(md = r#"
                You describe a chart with a spec: the series to draw, their colors, and the axes to draw them
                against. Give the spec to a `Chart` component, and it draws the marks on a canvas and the
                labels as ordinary text.
            "#)
            Example(file = "first_chart") { FirstChart() }

            Section(id = "install", title = "Set it up") {
                Install(register = "canvas_native::register(registry);")
                Prose(md = r#"
                    Charts are drawn on a canvas, so the app also needs a canvas renderer. Add the
                    `canvas-native` crate to your dependencies the same way, then call its `register` from
                    your app's `register_scene_extensions`. It uses each platform's own 2D drawing, which
                    suits most apps.

                    `canvas-vello` draws on the GPU instead. If you register both, register `canvas-vello`
                    last, because the last one registered is the one that's used. An app that runs on the wgpu
                    host needs `canvas-vello`: with only `canvas-native` there, you see the labels around an
                    empty plot.
                "#)
            }

            Section(id = "size", title = "Give the chart a height") {
                Prose(md = r#"
                    A chart fills the box you put it in, so that box needs a height of its own. Set a fixed
                    height, or use `flex_grow` inside a parent that has one. If the box takes its height from
                    its contents, the chart has nothing to fill and comes out blank.

                    The examples on these pages all use the same box. This file also holds the colors they
                    share:
                "#)
                Code(file = "look")
            }

            Section(id = "update", title = "Update it") {
                Prose(md = r#"
                    When the data is in a signal, build the spec inside `rx!(…)`. Each time the signal
                    changes, idealyst builds the spec again and the chart redraws.
                "#)
                Example(file = "live_readings") { LiveReadings() }
                Prose(md = r#"
                    A chart compares the new spec with the last one and skips the redraw if they are equal.
                    You can also [animate the change](/sdk/charts/color-and-motion#transitions).
                "#)
            }

            Section(id = "kinds", title = "Pick a component") {
                Prose(md = r#"
                    | Component | Spec | Draws |
                    |---|---|---|
                    | `Chart` | `ChartSpec` | [Lines, areas, bars, points and heatmaps](/sdk/charts/series) |
                    | `PieChart` | `PieSpec` | [Pies and donuts](/sdk/charts/pies-and-gauges#pie) |
                    | `RadialChart` | `RadialSpec` | [Gauges and rings](/sdk/charts/pies-and-gauges#gauge) |

                    A pie has no axes, gridlines or columns, which is most of what a `ChartSpec` holds, so
                    pies and gauges have specs of their own. All three draw the same way underneath, and they
                    share the same hover, selection and transitions.
                "#)
            }

            Section(id = "labels", title = "Style the labels") {
                Prose(md = r#"
                    Tick labels, titles and legends are `text`, laid out around the canvas. They use your
                    app's font, they take the color of the text around them, and they grow with the reader's
                    text size setting. To change how they look, pass a stylesheet as `label_style`.

                    The space for the labels is a fixed size: 44 pixels beside the plot and 22 below it. If
                    your numbers are long, make more room with `y_axis_width` or `x_axis_height`.
                "#)
            }

            Section(id = "late", title = "Load charts only where they're used") {
                Prose(md = r#"
                    On the web, a renderer you register at startup is part of the first download, even for
                    someone who never opens a chart. You can move it into the part of the app that needs it.

                    At startup, tell the registry that a canvas renderer will come later. This is the function
                    these docs call:
                "#)
                Code(file = "load_late")
                Prose(md = r#"
                    Then mark the component that shows the chart `#[component(lazy)]`, and call
                    `canvas_native::register_from_chunk()` in it. The browser fetches the component and the
                    renderer together, the first time the component is shown. The charts on these pages work
                    like this, which is why their components say `lazy`.
                "#)
                Note(kind = "warning") {
                    Prose(md = r#"
                        If you defer the canvas and never call `register_from_chunk`, the chart draws nothing
                        and no error is shown.
                    "#)
                }
            }

            Section(id = "platforms", title = "What draws it") {
                Platforms(
                    web = "Canvas 2D",
                    ios = "Core Graphics",
                    android = "android.graphics",
                    macos = "Core Graphics",
                    windows = "Direct2D",
                    linux = "Cairo",
                )
                Prose(md = "This is what `canvas-native` uses. `canvas-vello` draws with wgpu on all of them.")
            }

            Section(id = "limits", title = "Limits") {
                Prose(md = r#"
                    - Colors are fixed. A series doesn't follow your theme, so pick colors that are clear on
                      both a light and a dark background, or build a different spec for each.
                    - A chart is a picture to a screen reader, which reads only its labels. Give the numbers in
                      text or a table as well.
                    - There is no built-in [tooltip](/sdk/charts/hover#tooltip), and no built-in gestures for
                      [zooming](/sdk/charts/axes#zoom).
                    - A chart has one y axis. For two units, draw two charts.
                "#)
            }

            Section(id = "api", title = "API") {
                Api(items = "Chart, PieChart, RadialChart, ChartSpec, Series, SeriesKind")
            }
        }
    }
}
