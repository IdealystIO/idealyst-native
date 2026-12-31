//! `/sdk/charts/without-idealyst`

use docs_kit::{Code, DocPage, Prose, Section};
use idealyst::{component, ui, Element};

/// Draw a chart in another program.
#[component(declarative)]
pub fn WithoutIdealystPage() -> Element {
    ui! {
        DocPage(
            title = "Without idealyst",
            summary = "Make a chart on a server, in a script, or in another toolkit.",
        ) {
            Prose(md = r#"
                The specs, scales and layout are in a separate crate, `charts-core`, which doesn't depend on
                idealyst. You give it a spec and a size, and it returns a list of shapes, a list of labels with
                their positions, and an index for finding what's under a point.
            "#)

            Section(id = "svg", title = "Make an SVG") {
                Prose(md = "`charts-core` can write its result as an SVG file, which suits an email or a report:")
                Code(file = "chart_as_svg")
                Prose(md = r#"
                    For a pie or a gauge, call `render_pie` or `render_radial` and pass the result's `scene` to
                    `scene_to_svg`.
                "#)
            }

            Section(id = "renderer", title = "Draw it yourself") {
                Prose(md = r#"
                    To draw with something else, go through `scene.marks` and `scene.labels` in the result. The
                    SVG writer does the same, so its source is a good example to start from.

                    Only your program knows how wide its text will be. Pass `Gutters::Measured` with your font's
                    measurements, and the plot is made smaller to leave room for the axis labels and the legend.
                    `ApproxMetrics` is a rough estimate for when you can't measure. With `Gutters::None` the plot
                    takes the whole area and you place the labels around it, which is what the idealyst `Chart`
                    does.
                "#)
            }

            Section(id = "animate", title = "Animate it") {
                Prose(md = r#"
                    `render_tween` draws a point between two specs. It takes a `TweenAt { value, color }`, two
                    numbers from 0 to 1 that say how far the positions and the colors have come. It doesn't apply
                    any easing, so ease the numbers before you pass them. `charts_core::ease_in_out` is there if
                    you have no easing of your own.
                "#)
            }
        }
    }
}
