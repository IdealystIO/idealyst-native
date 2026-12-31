//! `/sdk/charts/color-and-motion`

use docs_kit::{Api, DocPage, Example, Prose, Section};
use idealyst::{component, ui, Element};

use crate::examples::{NewNumbers, OverBudget};

/// Color marks by their value, and animate a change.
#[component(declarative)]
pub fn ColorAndMotionPage() -> Element {
    ui! {
        DocPage(title = "Color and motion", summary = "Color a mark by its value, and animate from one set of numbers to the next.") {
            Section(id = "conditional", title = "Color by value") {
                Prose(md = r#"
                    Give a series a function with `.styled(…)`, and the chart calls it for each bar or point. It
                    returns what to change: the color, the size or the opacity.
                "#)
                Example(file = "over_budget") { OverBudget() }
                Prose(md = r#"
                    The function gets a `MarkContext` with the point, its position in the series, its usual color
                    and whether it is hovered or selected. A line is drawn in one stroke, so the function applies
                    to its markers and not to the line itself.

                    For a pie, `PieSpec::styled` takes a `SliceStyleFn`. It also receives the slice's share of
                    the total, which is handy for graying out the small ones.
                "#)
            }

            Section(id = "transitions", title = "Animate a change") {
                Prose(md = r#"
                    By default a chart jumps to its new values. Set `value_transition` to move the marks there,
                    and `color_transition` to fade their colors.
                "#)
                Example(file = "new_numbers") { NewNumbers() }
                Prose(md = r#"
                    | Prop | Animates | A good length |
                    |---|---|---|
                    | `value_transition` | The marks' positions and the range of the axes | 300 to 500 ms, `Easing::EaseInOut` |
                    | `color_transition` | Series colors, and the colors your function returns | 120 to 200 ms, `Easing::EaseOut` |

                    They are separate because they need different speeds. A bar that moves is easy to follow for
                    half a second, but a color that takes that long to change looks slow. `Transition` and
                    `Easing` are the same types you use in a stylesheet.

                    When a bar crosses a limit, as Ben's does here, its color fades from the old one to the new
                    one over the whole transition. It doesn't switch partway up.

                    Pies and gauges take both props too. If a gauge's maximum changes, its scale moves with it.
                "#)
            }

            Section(id = "jumps", title = "What still jumps") {
                Prose(md = r#"
                    - **Highlights.** Hovering or selecting something shows at once, because a delay there feels
                      slow.
                    - **Tick labels.** They change to the new numbers right away instead of counting through the
                      ones between.
                    - **A chart that changes shape.** If you add or remove a series or a point, or change a
                      series' kind, there is no old mark for each new one to move from.
                "#)
            }

            Section(id = "once", title = "Make the function once") {
                Prose(md = r#"
                    The chart skips a redraw when the new spec equals the old one. Rust can't compare two
                    closures, so a style function only counts as equal to a clone of itself.

                    That's why the example above makes `high` in the component's body and clones it into each
                    spec. If you made the closure inside `rx!`, every spec would look different, and the chart
                    would redraw each time the `rx!` ran.
                "#)
            }

            Section(id = "api", title = "API") {
                Api(items = "StyleFn, MarkContext, MarkOverride, SliceStyleFn, SliceContext, SliceOverride")
            }
        }
    }
}
