+++
# generated from crates/sdk/client/charts/docs/src/pages by `cargo run -p docs-build -- export`
title = "Charts"
order = 75
tags = ["charts", "chart", "graph", "plot", "line", "bar", "pie", "donut", "gauge", "heatmap", "sparkline", "canvas", "sdk", "dataviz"]
+++

# Charts

Line, area, bar, scatter, heatmap, pie and gauge charts that update with your data.

You describe a chart with a spec: the series to draw, their colors, and the axes to draw them
against. Give the spec to a `Chart` component, and it draws the marks on a canvas and the
labels as ordinary text.

```rust
use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE};

/// Visits to a site, week by week.
#[component(lazy)]
pub fn FirstChart() -> Element {
    let visits = vec![
        datum(1.0, 310.0),
        datum(2.0, 420.0),
        datum(3.0, 390.0),
        datum(4.0, 560.0),
        datum(5.0, 610.0),
        datum(6.0, 580.0),
        datum(7.0, 720.0),
    ];
    let line = Series::new("Visits", SeriesKind::smooth_line(), BLUE, visits);
    let spec = ChartSpec::new(vec![line])
        .x(Axis::linear().tick_format(|week| format!("Week {week}")))
        .y(Axis::linear().tick_format(|visits| format!("{visits}")));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
```

## Set it up

```toml
[dependencies]
charts = { version = "18", registry = "idealyst" }
```

```rust
canvas_native::register(registry);
```

Charts are drawn on a canvas, so the app also needs a canvas renderer. Add the
`canvas-native` crate to your dependencies the same way, then call its `register` from
your app's `register_scene_extensions`. It uses each platform's own 2D drawing, which
suits most apps.

`canvas-vello` draws on the GPU instead. If you register both, register `canvas-vello`
last, because the last one registered is the one that's used. An app that runs on the wgpu
host needs `canvas-vello`: with only `canvas-native` there, you see the labels around an
empty plot.

## Give the chart a height

A chart fills the box you put it in, so that box needs a height of its own. Set a fixed
height, or use `flex_grow` inside a parent that has one. If the box takes its height from
its contents, the chart has nothing to fill and comes out blank.

The examples on these pages all use the same box. This file also holds the colors they
share:

```rust
use charts::{datum, Color, Datum};
use idea_ui::IdeaThemeRef;
use idealyst::{component, component_styles, ui, Children, Element};
use idealyst::{Length, PointerEvents, Position};

// These four stay apart for color-blind readers, on white and on black.
pub const BLUE: Color = Color::rgb(0x33, 0x8c, 0xed);
pub const ORANGE: Color = Color::rgb(0xe7, 0x66, 0x24);
pub const GREEN: Color = Color::rgb(0x00, 0xa8, 0x88);
pub const YELLOW: Color = Color::rgb(0xd2, 0x8e, 0x05);

// See-through, for a fill behind data.
pub const FAINT_BLUE: Color = Color::rgba(0x33, 0x8c, 0xed, 40);
pub const FAINT_GREEN: Color = Color::rgba(0x00, 0xa8, 0x88, 40);

/// One point per value, evenly spaced from x = 0.
pub fn points(values: &[f64]) -> Vec<Datum> {
    values.iter().enumerate().map(|(x, y)| datum(x as f64, *y)).collect()
}

/// The box a chart fills. It has a height, so the chart has one too.
#[component]
pub fn Plot(children: Children) -> Element {
    // These examples load late on web, and bring their renderer with them.
    #[cfg(target_arch = "wasm32")]
    canvas_native::register_from_chunk();

    ui! {
        view(style = PlotStyles::plot()) { children }
    }
}

// idealyst-lint-disable-file theme-only -- a chart's size has no theme token
component_styles! {
    pub Plot<IdeaThemeRef> {
        slot plot {
            base(_t) {
                position: Position::Relative,
                width: Length::pct(100.0),
                height: 240.0,
            }
        }
        slot spark {
            base(_t) { width: 160.0, height: 40.0 }
        }
        slot tip {
            base(t) {
                position: Position::Absolute,
                width: 128.0,
                padding: t.spacing.sm(),
                border_radius: t.radius.md(),
                background: t.color.text(),
                // Or the bubble would end the hover that opened it.
                pointer_events: PointerEvents::None,
            }
        }
        slot tip_text {
            base(t) { color: t.color.background() }
        }
    }
}
```

## Update it

When the data is in a signal, build the spec inside `rx!(…)`. Each time the signal
changes, idealyst builds the spec again and the chart redraws.

```rust
use charts::prelude::*;
use idea_ui::{Button, Stack};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, GREEN};

/// A chart of a list that grows.
#[component(lazy)]
pub fn LiveReadings() -> Element {
    let readings = signal(vec![12.0, 14.5, 13.0, 16.0, 15.0]);
    let spec = rx!({
        let area = SeriesKind::area();
        let data = points(&readings.get());
        ChartSpec::new(vec![Series::new("Temperature", area, GREEN, data)])
            .y(Axis::linear().include_zero(true).tick_format(|c| format!("{c}°")))
    });

    ui! {
        Stack {
            Plot { Chart(spec = spec) }
            Button(label = "Take a reading", on_click = move || {
                readings.update(|before| {
                    let mut all = before.clone();
                    all.push(12.0 + (all.len() * 7 % 9) as f64);
                    all
                });
            })
        }
    }
}
```

A chart compares the new spec with the last one and skips the redraw if they are equal.
You can also animate the change.

## Pick a component

| Component | Spec | Draws |
|---|---|---|
| `Chart` | `ChartSpec` | Lines, areas, bars, points and heatmaps |
| `PieChart` | `PieSpec` | Pies and donuts |
| `RadialChart` | `RadialSpec` | Gauges and rings |

A pie has no axes, gridlines or columns, which is most of what a `ChartSpec` holds, so
pies and gauges have specs of their own. All three draw the same way underneath, and they
share the same hover, selection and transitions.

## Style the labels

Tick labels, titles and legends are `text`, laid out around the canvas. They use your
app's font, they take the color of the text around them, and they grow with the reader's
text size setting. To change how they look, pass a stylesheet as `label_style`.

The space for the labels is a fixed size: 44 pixels beside the plot and 22 below it. If
your numbers are long, make more room with `y_axis_width` or `x_axis_height`.

## Load charts only where they're used

On the web, a renderer you register at startup is part of the first download, even for
someone who never opens a chart. You can move it into the part of the app that needs it.

At startup, tell the registry that a canvas renderer will come later. This is the function
these docs call:

```rust
use idealyst::{AllCaps, Registry};

/// Call this from the app's `register_scene_extensions`.
pub fn register<H: AllCaps + 'static>(registry: &mut Registry<H>) {
    // Web: say that a renderer for canvases will come later.
    #[cfg(target_arch = "wasm32")]
    registry.defer::<canvas_core::CanvasPrim>();

    // Everywhere else there is nothing to split, so register it now.
    #[cfg(not(target_arch = "wasm32"))]
    canvas_native::register(registry);
}
```

Then mark the component that shows the chart `#[component(lazy)]`, and call
`canvas_native::register_from_chunk()` in it. The browser fetches the component and the
renderer together, the first time the component is shown. The charts on these pages work
like this, which is why their components say `lazy`.

> **Warning.** If you defer the canvas and never call `register_from_chunk`, the chart draws nothing
> and no error is shown.

## What draws it

| Platform | How |
|---|---|
| Web | Canvas 2D |
| iOS | Core Graphics |
| Android | android.graphics |
| macOS | Core Graphics |
| Windows | Direct2D |
| Linux | Cairo |

This is what `canvas-native` uses. `canvas-vello` draws with wgpu on all of them.

## Limits

- Colors are fixed. A series doesn't follow your theme, so pick colors that are clear on
  both a light and a dark background, or build a different spec for each.
- A chart is a picture to a screen reader, which reads only its labels. Give the numbers in
  text or a table as well.
- There is no built-in tooltip, and no built-in gestures for
  zooming.
- A chart has one y axis. For two units, draw two charts.

## API

### Chart

```rust
Chart
```

Renders a chart: marks on a canvas, labels and legend as real elements.

- `spec: ChartSpec`: The chart to draw. `Reactive<ChartSpec>` — swap the whole spec to change data, series visibility, or the axis domain (which is how a pan/zoom addon drives the viewport).
- `y_axis_width: f32`: Pixels reserved for y-axis labels. Default `DEFAULT_Y_AXIS_WIDTH`.
- `x_axis_height: f32`: Pixels reserved for x-axis labels. Default `DEFAULT_X_AXIS_HEIGHT`.
- `highlight_on_hover: bool`: Let hovering drive the spec's `Highlight` — enlarged markers, thicker lines, recolored bars. Default `true`.
- `dim_others: bool`: Fade series containing nothing emphasised, so the highlighted one stands out. Default `false`.
- `value_transition: Option<Transition>`: Animate datum values and the axis domain. `None` (the default) snaps.
- `color_transition: Option<Transition>`: Animate colour changes. `None` (the default) snaps.
- `selected: Vec<DatumRef>`: Points to render as selected. Reactive, so a host can drive selection from its own signal without rebuilding the whole spec.
- `on_hover: Option<HoverCallback>`: Called on every pointer move over the plot, and with `None` when the pointer leaves. This is the ONLY tooltip mechanism the SDK provides: the chart draws marks, labels and legend, and a caller renders any hover surface itself, outside the chart's tree. See `ChartHover`.
- `label_style: Option<Rc<StyleSheet>>`: Style for tick labels and legend names. The SDK ships a deliberately plain default (small, inheriting color) so a chart picks up the surrounding theme rather than imposing one; pass a sheet to size or color them.
- `style: Option<Rc<StyleSheet>>`: Style for the chart's root box.

### PieChart

```rust
PieChart
```

A pie or donut chart.

- `spec: PieSpec`: The pie or donut to draw.
- `highlight_on_hover: bool`: Let hovering drive the spec's highlight — the hovered slice grows and pulls out per `hover_grow` / `hover_explode`. Default `true`.
- `dim_others: bool`: Fade the slices that are neither hovered nor selected. Default `false`.
- `value_transition: Option<Transition>`: Animate values. `None` (the default) snaps. A change in the number of slices snaps too.
- `color_transition: Option<Transition>`: Animate slices colours, including a `SliceStyleFn`'s answer. `None` (the default) snaps. See `ChartProps::color_transition`.
- `selected: Vec<usize>`: Slices to render as selected, by index. `#prop(reactive)` because `#props` treats a bare `Vec` as children.
- `on_hover: Option<PolarHoverCallback>`: Called whenever the hovered slice changes, and with `None` on leave.
- `label_style: Option<Rc<StyleSheet>>`: Style for slice and legend labels.
- `style: Option<Rc<StyleSheet>>`: Style for the chart's root box.

### RadialChart

```rust
RadialChart
```

A radial bar chart, or a gauge.

- `spec: RadialSpec`: The radial bar chart or gauge to draw.
- `highlight_on_hover: bool`: Let hovering thicken the ring under the pointer. Default `true`.
- `dim_others: bool`: Fade the rings that are neither hovered nor selected. Default `false`.
- `value_transition: Option<Transition>`: Animate values and the range. `None` (the default) snaps. A change in the number of rings snaps too.
- `color_transition: Option<Transition>`: Animate rings colours, including a `SliceStyleFn`'s answer. `None` (the default) snaps. See `ChartProps::color_transition`.
- `selected: Vec<usize>`: Rings to render as selected, by index.
- `on_hover: Option<PolarHoverCallback>`: Called whenever the hovered ring changes, and with `None` on leave.
- `label_style: Option<Rc<StyleSheet>>`: Style for ring and legend labels.
- `style: Option<Rc<StyleSheet>>`: Style for the chart's root box.

### ChartSpec

```rust
pub struct ChartSpec
```

A complete chart.

- `series: Vec<Series>`
- `x: Axis`
- `y: Axis`
- `bar_layout: BarLayout`
- `bar_group_padding: f32`: Fraction of a category slot left empty between groups, 0..1.
- `legend: bool`: Emit legend label placements.
- `annotations: Vec<Annotation>`: Reference lines and bands. See `Annotation`.
- `highlight: Highlight`: Which points are emphasised. See `Highlight`.
- `highlight_band: Option<Color>`: Translucent band painted behind the highlighted column, spanning the plot's full height.
- `grid_color: Color`: Colors for the axis furniture. Text color is the host's business — labels carry no color unless they are series-tinted — but lines have to be drawn by us, so they live here.
- `axis_color: Color`

### Series

```rust
pub struct Series
```

One named, colored series.

- `name: String`
- `kind: SeriesKind`
- `color: Color`
- `data: Vec<Datum>`
- `style_fn: Option<StyleFn>`: Optional per-mark styling. See `StyleFn` — note the identity rule.
- `visible: bool`: Hidden series keep their color slot and legend entry but draw nothing — that is what a legend toggle needs, and dropping the series from the vec instead would reshuffle every other color.

### SeriesKind

```rust
pub enum SeriesKind
```

How a series is drawn.

- `Line(LineStyle)`
- `Area(AreaStyle)`
- `Bar(BarStyle)`
- `Scatter(PointStyle)`
- `Heatmap(HeatmapStyle)`: A grid of colored cells. Each series is one ROW: the series name is the row label, `Datum::x` is the column, `Datum::y` is the row index, and `Datum::w` carries the value the ramp is sampled with.

# Series

Lines, areas, bars, points and heatmaps, and how to style each.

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

## Lines

The same eight points look different depending on how you join them.

```rust
use charts::prelude::*;
use idea_ui::{SegmentOption, SegmentedControl, Stack};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE};

fn joined(how: &str) -> SeriesKind {
    match how {
        "smooth" => SeriesKind::smooth_line(),
        "step" => SeriesKind::step_line(StepAt::After),
        _ => SeriesKind::line(),
    }
}

/// The same readings, joined three ways.
#[component(lazy)]
pub fn JoinThePoints() -> Element {
    let how = signal("straight".to_string());
    let heard = points(&[3.0, 3.0, 8.0, 7.0, 2.0, 2.0, 9.0, 5.0]);
    let spec = rx!(ChartSpec::new(vec![
        Series::new("Listeners", joined(&how.get()), BLUE, heard.clone()),
    ]));

    ui! {
        Stack {
            SegmentedControl(
                value = how,
                on_change = move |id| how.set(id),
                options = vec![
                    SegmentOption::new("straight", "Straight"),
                    SegmentOption::new("smooth", "Smooth"),
                    SegmentOption::new("step", "Steps"),
                ],
            )
            Plot { Chart(spec = spec) }
        }
    }
}
```

Use steps for a value that holds until it changes, such as a price or the number of people
in a room. A straight line between two readings would suggest it drifted from one to the
other. `StepAt::After` holds each value until the next point, `StepAt::Before` jumps as
soon as it leaves a point, and `StepAt::Mid` changes halfway.

The smooth curve never goes above or below the points it joins, so it doesn't show a peak
that isn't in the data.

For more control, build the kind from a style:
`SeriesKind::Line(LineStyle::new(2.0).smooth())`. `LineStyle` also sets the width, a dash
pattern and a marker for each point.

## Areas

An area is a line with a fill under it. The fill uses the series' color, either at one
strength or fading from top to bottom as it does here.

```rust
use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{points, Plot, GREEN};

/// Rain through a week, filled down to zero.
#[component(lazy)]
pub fn AreaUnderLine() -> Element {
    let style = AreaStyle::default()
        .line(LineStyle::new(2.0).smooth())
        .fill(AreaFill::Gradient { top_opacity: 0.5, bottom_opacity: 0.05 });
    let rain = points(&[2.0, 5.0, 11.0, 8.0, 3.0, 6.0, 4.0]);
    let series = Series::new("Rain", SeriesKind::Area(style), GREEN, rain);
    let spec = ChartSpec::new(vec![series])
        .x(Axis::category(["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]))
        .y(Axis::linear().include_zero(true).tick_format(|mm| format!("{mm} mm")));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
```

## Bars

When a chart has several bar series, they share each slot on the x axis. Draw them side by
side to compare them, or stacked to show the total.

```rust
use charts::prelude::*;
use idea_ui::{SegmentOption, SegmentedControl, Stack};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE, ORANGE};

fn spec(stacked: bool) -> ChartSpec {
    let bar = SeriesKind::Bar(BarStyle::new(3.0).max_width(24.0).gap(2.0));
    let reads = points(&[42.0, 55.0, 48.0, 61.0, 70.0, 66.0]);
    let writes = points(&[18.0, 22.0, 30.0, 25.0, 28.0, 35.0]);
    ChartSpec::new(vec![
        Series::new("Reads", bar.clone(), BLUE, reads),
        Series::new("Writes", bar, ORANGE, writes),
    ])
    .bars(if stacked { BarLayout::Stacked } else { BarLayout::Grouped })
    .x(Axis::category(["Jan", "Feb", "Mar", "Apr", "May", "Jun"]))
    .y(Axis::linear().include_zero(true))
    .legend(true)
}

/// Two series of bars, side by side or stacked.
#[component(lazy)]
pub fn ReadsAndWrites() -> Element {
    let layout = signal("grouped".to_string());
    ui! {
        Stack {
            SegmentedControl(
                value = layout,
                on_change = move |id| layout.set(id),
                options = vec![
                    SegmentOption::new("grouped", "Side by side"),
                    SegmentOption::new("stacked", "Stacked"),
                ],
            )
            Plot { Chart(spec = rx!(spec(layout.get() == "stacked"))) }
        }
    }
}
```

`max_width` stops bars getting too wide when there are only a few of them. `gap` leaves
space between bars that touch. In a stack, the gap is cut from the bars themselves, so the
total keeps its height, and a piece shorter than the gap can disappear. Both are in
pixels, and neither applies unless you set it. Give all the series in a stack the same
`BarStyle`, or their edges won't line up.

`.legend(true)` adds the legend. It wraps onto another line when it runs out of room.

## Points

A scatter chart draws a dot for each point and doesn't join them. Use it to show how two
measurements relate. `PointStyle` sets the size and shape of a dot, and how large it gets
when someone points at it.

```rust
use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE, ORANGE};

/// Trees by height and trunk width.
#[component(lazy)]
pub fn TwoGroups() -> Element {
    let dot = SeriesKind::Scatter(PointStyle::new(4.0).hover(8.0));
    let birch = [(4.1, 11.0), (5.0, 13.5), (5.6, 12.8), (6.3, 16.0), (7.2, 17.4)];
    let oak = [(5.2, 24.0), (6.0, 27.5), (7.1, 33.0), (8.4, 36.0), (9.0, 41.5)];
    let points = |trees: [(f64, f64); 5]| trees.map(|(x, y)| datum(x, y)).to_vec();
    let spec = ChartSpec::new(vec![
        Series::new("Birch", dot.clone(), BLUE, points(birch)),
        Series::new("Oak", dot, ORANGE, points(oak)),
    ])
    .x(Axis::linear().domain(Domain::fixed(3.0, 10.0)).tick_format(|m| format!("{m} m")))
    .y(Axis::linear().tick_format(|cm| format!("{cm} cm")))
    .legend(true);

    ui! {
        Plot { Chart(spec = spec) }
    }
}
```

## Heatmaps

A heatmap colors each cell of a grid by its value. Each series is one row, and
`cell(column, row, value)` makes a cell in it.

```rust
use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE, FAINT_BLUE};

const HOURS: [&str; 6] = ["8:00", "10:00", "12:00", "14:00", "16:00", "18:00"];
/// Row 0 is drawn at the bottom, so the week is listed from its end.
const DAYS: [(&str, [f64; 6]); 5] = [
    ("Fri", [12.0, 30.0, 85.0, 60.0, 72.0, 95.0]),
    ("Thu", [10.0, 28.0, 70.0, 42.0, 38.0, 55.0]),
    ("Wed", [14.0, 35.0, 78.0, 40.0, 33.0, 48.0]),
    ("Tue", [9.0, 22.0, 64.0, 31.0, 30.0, 41.0]),
    ("Mon", [6.0, 18.0, 52.0, 25.0, 21.0, 30.0]),
];

/// Visitors to a café, by day and hour.
#[component(lazy)]
pub fn BusyHours() -> Element {
    let ramp = ColorRamp::two(FAINT_BLUE, BLUE);
    let style = HeatmapStyle::new(ramp).domain(0.0, 100.0);
    let row = |(y, (day, visitors)): (usize, &(&str, [f64; 6]))| {
        let cells = visitors.iter().enumerate();
        let cells = cells.map(|(x, n)| cell(x as f64, y as f64, *n));
        // The ramp colors the cells, so the series' own color isn't used.
        Series::new(*day, SeriesKind::Heatmap(style.clone()), BLUE, cells.collect())
    };
    let spec = ChartSpec::new(DAYS.iter().enumerate().map(row).collect())
        .x(Axis::category(HOURS))
        .y(Axis::category(DAYS.map(|(day, _)| day)));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
```

- Use `Axis::category` for both axes. It leaves room for whole cells at the edges.
- Row 0 is at the bottom, because the y axis points up as it does in every chart. To read
  from the top down, list the rows in reverse, as this example does.
- `domain(0.0, 100.0)` sets the values at the two ends of the color ramp. Without it each
  row uses its own lowest and highest value, and the same color means a different number
  in each.
- A row has a range of colors instead of one, so it doesn't appear in the legend.

## Small charts beside a number

`.sparkline()` removes the grid, the labels, the titles and the legend, and gives their
space to the plot. What's left is small enough to sit in a table cell or next to a total.

```rust
use charts::prelude::*;
use idea_ui::{Stack, StackAlign, StackAxis, Typography, typography_kind};
use idealyst::{component, ui, Element};

use crate::examples::look::{points, PlotStyles, GREEN};

/// A total, and how it got there.
#[component(lazy)]
pub fn BesideANumber() -> Element {
    #[cfg(target_arch = "wasm32")]
    canvas_native::register_from_chunk();

    let sales = points(&[21.0, 24.0, 23.0, 29.0, 27.0, 33.0, 38.0]);
    let line = Series::new("Sales", SeriesKind::smooth_line(), GREEN, sales);

    ui! {
        Stack(axis = StackAxis::Row, align = StackAlign::Center) {
            Typography(content = "38 sold today", kind = typography_kind::H3)
            view(style = PlotStyles::spark()) {
                Chart(spec = ChartSpec::new(vec![line]).sparkline())
            }
        }
    }
}
```

To remove less, use `.grid(false)` or `.labels(false)` on one axis, or `.bare()` for both.
An axis with no labels and no title takes no space.

## API

### LineStyle

```rust
pub struct LineStyle
```

How a line is stroked.

- `width: f32`
- `hover_width: f32`: Stroke width while any point in the series is emphasised. Equal to `width` means "do not thicken".
- `interpolation: Interpolation`: How consecutive samples are joined. See `Interpolation`.
- `dash: Vec<f32>`: Dash pattern; empty is solid. Used for projections and targets.
- `points: Option<PointStyle>`: Draw a marker at each datum.

### Interpolation

```rust
pub enum Interpolation
```

How consecutive samples are joined into a line.

- `Linear`: Straight segments.
- `Monotone`: Fritsch-Carlson monotone cubic — smooth, and guaranteed not to overshoot a local extremum.
- `Step(StepAt)`: Piecewise constant.

### StepAt

```rust
pub enum StepAt
```

Where a step-interpolated line changes value between two samples.

- `After`: Hold each sample's value until the NEXT sample's x, then jump. Horizontal first, then vertical. This is the one a state-over-time series wants: the value was `y` from this timestamp until the next reading, and the chart should not imply it drifted in between.
- `Before`: Jump to the next sample's value at THIS sample's x, then run flat to it. Vertical first, then horizontal.
- `Mid`: Change halfway between the two samples — the neutral reading when the data is a periodic measurement rather than a state that persists.

### AreaStyle

```rust
pub struct AreaStyle
```

An area series: a line plus the fill beneath it.

- `line: LineStyle`
- `fill: AreaFill`

### AreaFill

```rust
pub enum AreaFill
```

How the region between an area's line and its baseline is painted.

- `Flat { opacity: f32 }`: One flat color at `opacity` (0..=1) of the series color.
- `Gradient { top_opacity: f32, bottom_opacity: f32 }`: A vertical fade from the line down to the baseline. Both ends are opacities (0..=1) of the series color, so a fill always stays in the series' hue without the caller restating it.
- `Stops(Vec<crate::scene::GradientStop>)`: Fully explicit stops, for a fill that is not a simple fade — a threshold band, a two-tone gradient, a brand ramp.
- `None`: No fill; the area renders as a bare line.

### BarStyle

```rust
pub struct BarStyle
```

How bars are drawn.

- `radius: f32`: Corner radius on the outer end. In a stack only the outermost segment is rounded, so an interior segment never shows a seam.
- `hover_color: Option<Color>`: Fill while emphasised. `None` leaves the bar's own color.
- `width_fraction: Option<f32>`: Fraction of its slot the bar (or group) occupies, 0..=1. `None` defers to `ChartSpec::bar_group_padding`, so the common case of "same spacing everywhere" stays a single setting.
- `max_width: Option<f32>`: Maximum width in logical pixels per bar, after grouping.
- `gap: f32`: Minimum horizontal clearance and separation inside a stack, in pixels.

### BarLayout

```rust
pub enum BarLayout
```

How multiple bar series share the x axis.

- `Grouped`: Side-by-side within each category slot.
- `Stacked`: Summed, each series stacked on the previous.

### PointStyle

```rust
pub struct PointStyle
```

How point markers are drawn — for a scatter series, and for the optional
markers on a line.

- `radius: f32`: Radius at rest.
- `hover_radius: f32`: Radius while the point is hovered (see `Highlight::column`).
- `selected_radius: f32`: Radius while the point is selected (see `Highlight::points`).
- `shape: PointShape`
- `fill: Option<Color>`: Marker fill. `None` uses the series color.
- `ring: Option<Ring>`: Optional outline.

### HeatmapStyle

```rust
pub struct HeatmapStyle
```

How heatmap cells are drawn.

- `domain: Option<(f64, f64)>`: Value range the ramp spans. `None` fits this series' own values.
- `ramp: ColorRamp`
- `radius: f32`: Corner radius on each cell.
- `gap: f32`: Pixels of space between adjacent cells. A small gap is what makes the grid read as discrete cells rather than a continuous field.
- `emphasis_ring: Option<Ring>`: Outline drawn around an emphasised cell. Heatmap cells fill their slot completely, so there is no room to grow one — an outline is the emphasis that does not move anything.

### ColorRamp

```rust
pub struct ColorRamp
```

A value-to-color ramp.

- `stops: Vec<crate::scene::GradientStop>`: Ordered by `offset`, which runs 0..=1.

# Axes

Choose a scale, format the labels, mark a limit, and zoom in.

## Choose a scale

A `ChartSpec` has an `x` and a `y` axis. Both are linear unless you change them.

| Axis | Use it for |
|---|---|
| `Axis::linear()` | Numbers |
| `Axis::category(["Jan", "Feb"])` | Named slots. A point's `x` is its position in the list, from 0 |
| `Axis::time()` | Dates and times. A point's `x` is milliseconds since 1970, in UTC |
| `Axis::log()` | Numbers that span several powers of ten. Points at zero or below are left out |

Here is a time axis. It picks ticks that suit how long the data runs, from milliseconds up
to years:

```rust
use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE};

/// Midnight on 1 March 2026, UTC, in milliseconds.
const START: f64 = 1_772_323_200_000.0;
const SIX_HOURS: f64 = 6.0 * 60.0 * 60.0 * 1000.0;

/// A reading every six hours for three days.
#[component(lazy)]
pub fn SixHourly() -> Element {
    let level = [2.1, 3.4, 2.2, 3.3, 2.0, 3.6, 2.3, 3.5, 1.9, 3.7, 2.2, 3.8, 2.1];
    let data = level.iter().enumerate();
    let data = data.map(|(n, y)| datum(START + n as f64 * SIX_HOURS, *y)).collect();
    let line = Series::new("Tide", SeriesKind::smooth_line(), BLUE, data);
    let spec = ChartSpec::new(vec![line])
        .x(Axis::time())
        .y(Axis::linear().tick_format(|meters| format!("{meters} m")));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
```

## Set the range

An axis fits its data, and then extends to the nearest tick on each side. Call
`.include_zero(true)` when a chart should start from zero, which bars almost always
should: otherwise a bar twice as tall may stand for a value that is only slightly larger.

To choose the range yourself, use `.domain(Domain::fixed(0.0, 10.0))`.

## Format the labels

`tick_format` takes a function that turns a tick's value into its label. When there are
too many categories to name them all, `label_every(7)` labels the first and then every
seventh after it.

```rust
use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{points, Plot, BLUE};

/// Thirty days of bars, with a label on every seventh.
#[component(lazy)]
pub fn TickLabels() -> Element {
    let sales = (0..30).map(|day| 2000.0 + (day * 37 % 23) as f64 * 100.0);
    let sales = points(&sales.collect::<Vec<_>>());
    let bar = SeriesKind::Bar(BarStyle::new(2.0));
    let spec = ChartSpec::new(vec![Series::new("Sales", bar, BLUE, sales)])
        .x(Axis::category((1..=30).map(|day| format!("{day} Jun"))).label_every(7))
        .y(Axis::linear()
            .include_zero(true)
            .tick_format(|v| format!("${:.0}k", v / 1000.0)));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
```

Both change only the labels. Every bar, tick and gridline stays, and every bar still
responds to the pointer. `.title("USD")` names the axis.

`tick_format` compares by identity, so make the axis once and clone it if you rebuild the
spec often. A new closure each time makes each spec look different from the last.

## Where the ticks go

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

## Mark a limit or a period

An annotation draws a line or a band behind or in front of your data, such as a target, a
normal range or the moment of a release.

```rust
use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{points, Plot, BLUE, FAINT_GREEN, ORANGE, YELLOW};

/// Response times against what was promised.
#[component(lazy)]
pub fn Limits() -> Element {
    let times = points(&[140.0, 155.0, 150.0, 170.0, 260.0, 310.0, 280.0, 190.0, 165.0]);
    let line = Series::new("Response", SeriesKind::line(), BLUE, times);
    let spec = ChartSpec::new(vec![line])
        .y(Axis::linear().include_zero(true).tick_format(|ms| format!("{ms} ms")))
        .annotate(Annotation::y_band(0.0, 200.0, FAINT_GREEN).label("Normal"))
        .annotate(Annotation::y_line(300.0, ORANGE).dashed([6.0, 4.0]).label("Limit"))
        .annotate(Annotation::x_line(4.0, YELLOW).label("Release"));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
```

`y_line` and `x_line` draw lines, and `y_band` and `x_band` fill a range. You place them
with the same values as your data, so they stay in the right spot when the chart is resized
or zoomed. Lines are drawn over the data and bands behind it. Call `.above(…)` to change
that.

An annotation doesn't stretch the axis to fit. If your data goes up to 90 and the target is
500, the target isn't drawn, because making room for it would flatten everything else. Set
the range yourself if you want both.

## Zoom and pan

To zoom, keep the range in a signal and change it. `zoom(0.5, 0.5)` halves the range around
its middle, and `translate(0.25)` moves it a quarter of its width to the right.

```rust
use charts::prelude::*;
use idea_ui::{variant, Button, Stack, StackAxis};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE};

const ALL: Domain = Domain::fixed(0.0, 99.0);

/// A hundred points, and a window onto them.
#[component(lazy)]
pub fn ZoomAndPan() -> Element {
    let window = signal(ALL);
    let wave = (0..100).map(|x| (x as f64 / 6.0).sin() * x as f64);
    let data = points(&wave.collect::<Vec<_>>());
    let spec = rx!({
        let line = Series::new("Wave", SeriesKind::line(), BLUE, data.clone());
        ChartSpec::new(vec![line]).x(Axis::linear().domain(window.get()))
    });

    ui! {
        Stack {
            Plot { Chart(spec = spec) }
            Stack(axis = StackAxis::Row) {
                Button(label = "Zoom in", on_click = move || {
                    window.update(|now| now.zoom(0.5, 0.5))
                })
                Button(
                    label = "Earlier",
                    variant = variant::Outlined,
                    on_click = move || window.update(|now| now.translate(-0.25)),
                )
                Button(
                    label = "Later",
                    variant = variant::Outlined,
                    on_click = move || window.update(|now| now.translate(0.25)),
                )
                Button(
                    label = "Show all",
                    variant = variant::Outlined,
                    on_click = move || window.set(ALL),
                )
            }
        }
    }
}
```

The second number given to `zoom` is the point that stays still, from 0 at the left edge to
1 at the right. Pass the pointer's position there for a zoom that follows the cursor or a
pinch.

Both do nothing to `Domain::Auto`, which has no numbers to work from. If your chart starts
that way, `render(&spec, rect).x.domain()` tells you the range it chose.

## API

### Axis

```rust
pub struct Axis
```

Axis configuration.

- `kind: AxisKind`
- `domain: Domain`
- `title: Option<String>`
- `grid: bool`: Draw gridlines at this axis's ticks.
- `labels: bool`: Emit tick-label placements for this axis.
- `tick_count: usize`: Desired tick count. Advisory — the underlying tick selection rounds to human-friendly intervals and may return fewer.
- `label_every: usize`: Category label stride, starting at the first category.
- `include_zero: bool`: Include zero when auto-fitting. Bars are misleading without it; line charts of a narrow range usually want it off.
- `tick_format: Option<TickFormat>`: Writes the tick labels in place of the default. See `Axis::tick_format`.

### AxisKind

```rust
pub enum AxisKind
```

What kind of values an axis carries, and therefore how ticks are chosen
and formatted.

- `Linear`
- `Log`: Base-10 log. Non-positive data is dropped by the scale, since there is no meaningful position for it.
- `Time`: `x` is milliseconds since the Unix epoch.
- `Category(Vec<String>)`: Discrete slots; `x` is the index into this list.

### Domain

```rust
pub enum Domain
```

The visible range of an axis.

- `Auto`: Fit the data, rounded outward to tick boundaries.
- `Fixed { min: f64, max: f64 }`: An explicit window. This is what pan/zoom writes.

### Annotation

```rust
pub struct Annotation
```

A reference marker drawn in the plot but not derived from a series.

- `at: AnnotationAt`
- `color: Color`
- `width: f32`: Stroke width for the rule forms. Ignored by bands.
- `dash: Vec<f32>`: Dash pattern for the rule forms; empty is solid. A dashed rule is the convention for "this is a reference, not a measurement".
- `label: Option<String>`: Text drawn at the marker, emitted as a `LabelRole::Annotation` placement. `None` draws the geometry alone.
- `above: bool`: Paint above the series rather than behind them.

### AnnotationAt

```rust
pub enum AnnotationAt
```

Where an annotation sits, in DATA coordinates.

- `Y(f64)`: A horizontal rule at a constant y — a target, a limit, a mean.
- `X(f64)`: A vertical rule at a constant x — an event, a release, "today".
- `YBand { from: f64, to: f64 }`: A shaded horizontal band — a tolerance range, a normal band.
- `XBand { from: f64, to: f64 }`: A shaded vertical band — a period, an outage window, a weekend.

# Pies and gauges

Show parts of a whole, or how full something is.

## Pies and donuts

`PieSpec::donut(slices, 0.62)` draws a ring. The number is how much of the circle the hole
takes up, so `0.0` gives you a pie. `center` and `center_sub` put text in the hole.

```rust
use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE, GREEN, ORANGE, YELLOW};

/// Where a site's visitors came from.
#[component(lazy)]
pub fn WhereFrom() -> Element {
    let slices = vec![
        Slice::new("Search", 620.0, BLUE),
        Slice::new("Direct", 340.0, ORANGE),
        Slice::new("Email", 210.0, GREEN),
        Slice::new("Social", 114.0, YELLOW),
    ];
    let spec = PieSpec::donut(slices, 0.62)
        .pad_angle(2.0)
        .labels(PieLabels::Leader)
        .center("1,284")
        .center_sub("visits");

    ui! {
        Plot { PieChart(spec = spec) }
    }
}
```

`labels` puts each slice's name inside it, outside it, or outside with a line pointing to it
(`PieLabels::Leader`). Small slices don't have room for a name inside. You can also turn
on `.legend(true)`.

`pad_angle` leaves a gap between slices. The gap is cut from the slices on both sides, so
the line between two shares stays in the right place. A slice thinner than the gap is drawn
whole.

A slice of zero or less isn't drawn and isn't counted in the total. A slice with
`visible: false` isn't counted either, but it stays in the legend so that the reader can
turn it back on.

## Gauges

`RadialSpec::gauge(name, value, max, color)` draws an arc with its opening at the bottom.

```rust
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
```

A value over the maximum fills the arc and stops there.

## Several rings

`RadialSpec::new(bars)` draws one ring for each value. The first is the outermost.

```rust
use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{Plot, BLUE, GREEN, ORANGE};

/// Three goals for a day. The first is the outermost ring.
#[component(lazy)]
pub fn Goals() -> Element {
    let rings = vec![
        RadialBar::new("Move", 82.0, ORANGE),
        RadialBar::new("Stand", 60.0, BLUE),
        RadialBar::new("Sleep", 45.0, GREEN),
    ];
    let spec = RadialSpec::new(rings).thickness(18.0).gap(8.0).labels(true);

    ui! {
        Plot { RadialChart(spec = spec) }
    }
}
```

All the rings share one scale, from 0 to 100. Set `min` and `max` on the spec to change it.
They aren't worked out from your data, because the largest value would then always be a full
circle.

## Angles

Every angle you set is in degrees, clockwise from the top. `start_angle` is where the first
slice begins, and `total_angle` is how far around the chart goes: 180 gives a half circle.

## API

### PieSpec

```rust
pub struct PieSpec
```

A pie or donut chart.

- `slices: Vec<Slice>`
- `inner_radius: f32`: Inner radius as a fraction of the outer, 0..1. `0.0` is a pie; `0.6` is a donut.
- `start_angle: f32`: Where the first slice begins, in degrees clockwise from twelve o'clock.
- `total_angle: f32`: Total angle the slices divide, in degrees. `360` is a full circle; `180` gives a semicircle, which is the shape a "share of budget" readout usually wants above a KPI.
- `pad_angle: f32`: Gap between adjacent slices, in degrees. Applied by insetting each slice, so the boundaries stay where the data puts them.
- `radius_fraction: f32`: Outer radius as a fraction of half the shorter side of the rect.
- `labels: PieLabels`
- `center_label: Option<String>`: Text in the middle of a donut. Ignored geometrically — the host draws it and knows its own font — but emitted as a `LabelRole::Title` placement at the center.
- `center_sublabel: Option<String>`: Second line under `center_label`, as a `LabelRole::DataLabel`.
- `highlight: SliceHighlight`
- `hover_grow: f32`: Pixels added to the outer radius of an emphasised slice.
- `hover_explode: f32`: Fraction of the radius an emphasised slice is pulled out by.
- `style_fn: Option<SliceStyleFn>`: Optional per-slice styling. See `SliceStyleFn` — note the identity rule.
- `legend: bool`: Emit legend label placements.

### Slice

```rust
pub struct Slice
```

One wedge.

- `label: String`
- `value: f64`: Non-positive values draw nothing. A pie asserts that its parts sum to a whole, and a negative part has no share of one — silently plotting its magnitude would be a lie about the data.
- `color: Color`
- `explode: f32`: Pull this slice out of the ring, as a fraction of the outer radius. The static form of emphasis: "this is the one we are talking about", independent of the pointer.
- `visible: bool`: Hidden slices keep their color slot and legend entry but draw nothing, and do not count toward the total — that is what a legend toggle needs.

### PieLabels

```rust
pub enum PieLabels
```

Where slice labels go.

- `None`
- `Inside`: Centred in the slice. Cheapest, and unreadable on thin slices — this crate does not measure text, so it cannot drop the ones that will not fit. Use it when the slices are known to be chunky.
- `Outside`: Just outside the ring, radially.
- `Leader`: Outside, with a leader line from the slice's edge.

### RadialSpec

```rust
pub struct RadialSpec
```

A radial bar chart, or a gauge.

- `bars: Vec<RadialBar>`: Outermost first. That is the convention every radial bar chart uses, and it matches reading order: the first row of a table becomes the outer ring.
- `min: f64`: The value range every bar's sweep is measured against.
- `max: f64`
- `start_angle: f32`: Where every bar begins, in degrees clockwise from twelve o'clock.
- `total_angle: f32`: Angular range a full-valued bar covers, in degrees. `360` is a ring; `270` with `start_angle: -135` is the classic gauge.
- `thickness: f32`: Ring thickness in pixels.
- `gap: f32`: Gap between adjacent rings in pixels.
- `radius_fraction: f32`: Outer radius as a fraction of half the shorter side of the rect.
- `track: Option<Color>`: The unfilled remainder drawn behind each bar. `None` draws none.
- `rounded: bool`: Round the arc ends.
- `center_label: Option<String>`: Text in the middle, as a `LabelRole::Title` placement.
- `center_sublabel: Option<String>`: Second line, as a `LabelRole::DataLabel`.
- `labels: bool`: Emit a label at each ring's start.
- `highlight: SliceHighlight`
- `hover_grow: f32`: Pixels added to an emphasised ring's thickness.
- `legend: bool`

### RadialBar

```rust
pub struct RadialBar
```

One ring.

- `label: String`
- `value: f64`
- `color: Color`
- `visible: bool`

# Hover and selection

Show the value under the pointer, and pick out part of a chart.

## Read the value under the pointer

A chart calls `on_hover` as the pointer moves over it. In a `Chart` you get the point from
every series in that column, so you can show them together. When the pointer leaves, you get
`None`.

```rust
use charts::prelude::*;
use idea_ui::Stack;
use idealyst::{component, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE, ORANGE};

fn describe(hover: &Option<ChartHover>) -> String {
    let Some(hover) = hover else { return "Point at the chart".to_string() };
    let names = ["This year", "Last year"];
    let values = hover.entries.iter();
    let values = values.map(|e| format!("{}: {}", names[e.series], e.datum.y));
    values.collect::<Vec<_>>().join(", ")
}

/// Every series' value under the pointer, in words.
#[component(lazy)]
pub fn Readout() -> Element {
    let hovered = signal(None::<ChartHover>);
    let line = SeriesKind::smooth_line();
    let this_year = points(&[20.0, 34.0, 31.0, 45.0, 52.0, 49.0]);
    let last_year = points(&[18.0, 22.0, 27.0, 30.0, 33.0, 41.0]);
    let spec = ChartSpec::new(vec![
        Series::new("This year", line.clone(), BLUE, this_year),
        Series::new("Last year", line, ORANGE, last_year),
    ])
    .x(Axis::category(["Jan", "Feb", "Mar", "Apr", "May", "Jun"]))
    .legend(true);

    ui! {
        Stack {
            Plot { Chart(spec = spec, on_hover = move |hover| hovered.set(hover)) }
            text { move || hovered.with(describe) }
        }
    }
}
```

On a touch screen the same thing happens as a finger drags across the chart.

In a `PieChart` or `RadialChart` you get the one slice or ring under the pointer, with its
label and value. The hole of a donut gives `None`. A ring responds along its whole length,
including the part that isn't filled.

`on_hover` runs on every move, even within the same column. If your work only depends on the
column, compare `entries` with the last ones first.

The chart also highlights the column it's on. Turn that off with
`highlight_on_hover = false`.

## Add a tooltip

Charts don't come with a tooltip. The right colors, contents and position depend on your
app, so you draw it as an ordinary view and `on_hover` tells you where to put it.

The simplest place for it is the box that holds the chart:

```rust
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
```

Each entry has a `position` and `bounds`, measured in pixels from the plot's top left
corner. `position` is one point: the center of a marker, the end of a bar, or the middle of
a slice. `bounds` is the whole shape, so you can place something beside it.

The `if` decides only whether the bubble is there. It doesn't rebuild the bubble while the
pointer moves from bar to bar, because its condition stays true. That's why the text and the
style are closures that read `hovered` themselves. If you read it into a `let` inside the
`if`, the tooltip would keep showing the first bar.

> Leave out the `else`. If you need one, give it `Position::Absolute` like the bubble, or
> it takes a place in the layout and the page shifts each time the tooltip closes.

## Keep a tooltip on the screen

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

```rust
use charts::{ChartHover, MarkBounds, Point};

const GAP: f32 = 12.0;
const MARGIN: f32 = 8.0;

/// The point to put the bubble beside, in the window's pixels: the middle of
/// a bar's right edge, or the mark itself.
pub fn anchor(hover: &ChartHover) -> Point {
    let hit = hover.entries[0];
    let local = match hit.bounds {
        MarkBounds::Rect(bar) => Point { x: bar.x + bar.w, y: bar.y + bar.h / 2.0 },
        _ => hit.position,
    };
    hover.at.to_viewport(local)
}

/// The bubble's top left corner. Past the right edge it moves to the other
/// side of the anchor. Up and down, it stops at the edge.
pub fn keep_on_screen(anchor: Point, bubble: (f32, f32), window: (f32, f32)) -> Point {
    let right = anchor.x + GAP;
    let left = anchor.x - GAP - bubble.0;
    let x = if right + bubble.0 + MARGIN > window.0 && left >= MARGIN {
        left
    } else {
        right.min((window.0 - bubble.0 - MARGIN).max(MARGIN))
    };
    let lowest = (window.1 - bubble.1 - MARGIN).max(MARGIN);
    Point { x, y: (anchor.y - bubble.1 / 2.0).clamp(MARGIN, lowest) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bubble_past_the_right_edge_moves_to_the_left() {
        let at = |x| keep_on_screen(Point { x, y: 100.0 }, (120.0, 40.0), (400.0, 300.0));
        assert_eq!(at(100.0), Point { x: 112.0, y: 80.0 });
        assert_eq!(at(380.0), Point { x: 248.0, y: 80.0 });
    }
}
```

This puts the bubble beside the mark. To follow the cursor, use `at.window` as the anchor.
To slide along the top of the chart, take x from `at.window` and y from `at.plot`.

`idealyst::viewport_size()` gives you the window's size and follows it as it changes. For the
bubble's size, bind a `Ref<ViewHandle>` to it and subscribe with `on_layout`, one frame later
with `after_animation_frame`, because the handle is empty until the view is mounted. Until
the first measurement the size is zero, and the bubble just doesn't switch sides.

If the root of your app scrolls, subtract its scroll offset or show the bubble with
`anchored_overlay`. The `charts-demo` example app has all three positions working.

## Pick out a series

`selected` takes the points you want to stand out, and `dim_others` fades every series that
has none of them.

```rust
use charts::prelude::*;
use idea_ui::{SegmentOption, SegmentedControl, Stack};
use idealyst::{component, rx, signal, ui, Element};

use crate::examples::look::{points, Plot, BLUE, GREEN, ORANGE};

const CITIES: [(&str, Color, [f64; 6]); 3] = [
    ("Oslo", BLUE, [2.0, 5.0, 11.0, 15.0, 17.0, 16.0]),
    ("Rome", ORANGE, [11.0, 14.0, 18.0, 23.0, 26.0, 26.0]),
    ("Lima", GREEN, [21.0, 19.0, 17.0, 16.0, 16.0, 15.0]),
];

/// Pick a city, and the others fade.
#[component(lazy)]
pub fn FollowOne() -> Element {
    let city = signal("Rome".to_string());
    let line = SeriesKind::Line(LineStyle::new(2.0).with_points(PointStyle::new(3.0)));
    let series = CITIES.map(|(name, color, degrees)| {
        Series::new(name, line.clone(), color, points(&degrees))
    });
    let spec = ChartSpec::new(series.to_vec()).legend(true);
    let picked = rx!({
        let picked = CITIES.iter().position(|(name, ..)| *name == city.get());
        let series = picked.unwrap_or(0);
        (0..6).map(|index| DatumRef { series, index }).collect::<Vec<_>>()
    });

    ui! {
        Stack {
            SegmentedControl(
                value = city,
                on_change = move |name| city.set(name),
                options = CITIES
                    .map(|(name, ..)| SegmentOption::new(name, name))
                    .to_vec(),
            )
            Plot { Chart(spec = spec, selected = picked, dim_others = true) }
        }
    }
}
```

A `DatumRef` holds the series' position in the spec and the point's position in the series.
Hidden series keep their position, so a selection still fits after you hide one.

For a pie or a gauge, set `highlight.selected` on the spec to a list of slice positions.

## Find a mark yourself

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

## API

### ChartHover

```rust
pub struct ChartHover
```

What the pointer is currently over.

- `at: PointerFrame`: Where the pointer is. See `PointerFrame`.
- `entries: Vec<HitResult>`: Every series' datum in the hovered column, ordered by series. This is a column rather than a single nearest datum because that is what a multi-series readout shows — see `HitIndex::column_at`.

### PolarHover

```rust
pub struct PolarHover
```

What the pointer is over in a polar chart.

- `at: PointerFrame`: Where the pointer is, in every space. See `PointerFrame`.
- `index: usize`: Index into the spec's `slices` / `bars`.
- `label: String`: The slice's own label, so a caller needs no second lookup.
- `value: f64`
- `hit: HitResult`: The underlying hit — its `position` is the wedge's centroid and its `bounds` the wedge itself, so a caller can place a surface along the slice's own bisector at whatever radius it likes.

### PointerFrame

```rust
pub struct PointerFrame
```

Where the pointer is, in every space the SDK can report it.

- `local: Point`: Pointer in plot-local pixels.
- `window: Point`: Pointer in window pixels.
- `plot: ViewportRect`: The plot box in viewport space.

### HitResult

```rust
pub struct HitResult
```

A matched datum.

- `series: usize`: Index into `ChartSpec::series` — the original list, including hidden series, so callers can look up the name and color without re-filtering.
- `index: usize`: Index into that series' `data`.
- `datum: Datum`
- `position: Point`: Where the datum was drawn: the single point a callout should point at. Per mark type — a marker's centre, a bar's outer end, a wedge's centroid. Use `bounds` when you need the mark's extent rather than one anchor.
- `bounds: MarkBounds`: The mark's drawn geometry, in plot-local pixels. What you place against when `position` is the wrong anchor for the surface you are rendering — e.g. a bar's vertical middle, or its far side.
- `distance: f32`: Pixel distance from the queried point; zero when the pointer is inside the mark.

### MarkBounds

```rust
pub enum MarkBounds
```

The region of the plot that resolves to one datum — the mark's actual
drawn geometry.

- `Point`: A marker: line/area/scatter points. Matched by proximity, since a 3px dot is smaller than anyone can reliably aim at. Carries no extent — the drawn radius is a style concern the index never sees.
- `Rect(Rect)`: A bar, in plot-local pixels. Matched by containment over its whole body, so this is the bar as drawn.
- `Wedge { center: Point, r0: f32, r1: f32, start: f32, sweep: f32 }`: A pie or radial-bar slice. `start` is clockwise from twelve o'clock in radians; `sweep` is non-negative.

### DatumRef

```rust
pub struct DatumRef
```

A reference to one plotted datum.

- `series: usize`: Index into `ChartSpec::series` — the full list, including hidden series, so a reference stays valid across a visibility toggle.
- `index: usize`

### Highlight

```rust
pub struct Highlight
```

Which data points are currently emphasised, and how the rest respond.

- `column: Option<f64>`: Emphasise every datum at this data-x — the hovered column. Keyed on the DATA x, not a pixel, so it changes only when the pointer crosses into a new column and a host can memoise on it safely.
- `points: Vec<DatumRef>`: Emphasise specific points — selection, pins, annotations.
- `dim_others: bool`: Fade series that contain no emphasised datum, so the highlighted one stands out instead of merely being slightly bigger.
- `dim_opacity: f32`: Opacity multiplier applied by `dim_others`, 0..=1.

### HitIndex

```rust
pub struct HitIndex
```

Spatial index over every plotted datum, in pixel space.

# Color and motion

Color a mark by its value, and animate from one set of numbers to the next.

## Color by value

Give a series a function with `.styled(…)`, and the chart calls it for each bar or point. It
returns what to change: the color, the size or the opacity.

```rust
use std::rc::Rc;

use charts::prelude::*;
use idealyst::{component, ui, Element};

use crate::examples::look::{points, Plot, BLUE, ORANGE};

const BUDGET: f64 = 100.0;

/// Months over budget are orange.
#[component(lazy)]
pub fn OverBudget() -> Element {
    let warn: StyleFn = Rc::new(|mark| {
        if mark.datum.y > BUDGET {
            MarkOverride::color(ORANGE)
        } else {
            MarkOverride::default()
        }
    });
    let spent = points(&[72.0, 88.0, 121.0, 95.0, 134.0, 81.0]);
    let bar = SeriesKind::Bar(BarStyle::new(4.0).max_width(40.0));
    let bars = Series::new("Spent", bar, BLUE, spent).styled(warn);
    let spec = ChartSpec::new(vec![bars])
        .x(Axis::category(["Jan", "Feb", "Mar", "Apr", "May", "Jun"]))
        .y(Axis::linear().include_zero(true))
        .annotate(Annotation::y_line(BUDGET, ORANGE).dashed([6.0, 4.0]).label("Budget"));

    ui! {
        Plot { Chart(spec = spec) }
    }
}
```

The function gets a `MarkContext` with the point, its position in the series, its usual color
and whether it is hovered or selected. A line is drawn in one stroke, so the function applies
to its markers and not to the line itself.

For a pie, `PieSpec::styled` takes a `SliceStyleFn`. It also receives the slice's share of
the total, which is handy for graying out the small ones.

## Animate a change

By default a chart jumps to its new values. Set `value_transition` to move the marks there,
and `color_transition` to fade their colors.

```rust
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
```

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

## What still jumps

- **Highlights.** Hovering or selecting something shows at once, because a delay there feels
  slow.
- **Tick labels.** They change to the new numbers right away instead of counting through the
  ones between.
- **A chart that changes shape.** If you add or remove a series or a point, or change a
  series' kind, there is no old mark for each new one to move from.

## Make the function once

The chart skips a redraw when the new spec equals the old one. Rust can't compare two
closures, so a style function only counts as equal to a clone of itself.

That's why the example above makes `high` in the component's body and clones it into each
spec. If you made the closure inside `rx!`, every spec would look different, and the chart
would redraw each time the `rx!` ran.

## API

### StyleFn

```rust
pub type StyleFn = Rc<dyn Fn(&MarkContext) -> MarkOverride>
```

A callback that styles individual marks — conditional formatting.

### MarkContext

```rust
pub struct MarkContext
```

What a `StyleFn` is told about the mark it is styling.

- `series: usize`: Index into `ChartSpec::series`.
- `index: usize`: Index into that series' `data`.
- `datum: Datum`
- `emphasis: Emphasis`: Emphasis this mark already resolved to, so a callback can build ON the hover/selection state rather than having to reimplement it.
- `base_color: Color`: The color the mark would have used, after emphasis and dimming.

### MarkOverride

```rust
pub struct MarkOverride
```

Per-mark overrides returned by a `StyleFn`. Every field is optional;
`None` keeps what the series style already resolved.

- `color: Option<Color>`
- `radius: Option<f32>`: Point/marker radius. Ignored by bars.
- `opacity: Option<f32>`: Multiplier on the resolved alpha, 0..=1.

### SliceStyleFn

```rust
pub type SliceStyleFn = Rc<dyn Fn(&SliceContext<'_>) -> SliceOverride>
```

A callback that styles individual slices — conditional formatting.

### SliceContext

```rust
pub struct SliceContext<'a>
```

What a `SliceStyleFn` is told about the slice it is styling.

- `index: usize`
- `label: &'a str`
- `value: f64`
- `fraction: f64`: Share of the total, 0..=1 — the number a conditional format usually wants ("grey out anything under 5%"), and awkward to recompute in a callback that only sees one slice.
- `emphasis: Emphasis`
- `base_color: Color`

### SliceOverride

```rust
pub struct SliceOverride
```

Per-slice overrides. Every field is optional.

- `color: Option<Color>`
- `opacity: Option<f32>`: Multiplier on the resolved alpha, 0..=1.
- `explode: Option<f32>`: Pull-out, as a fraction of the outer radius. Replaces `Slice::explode` for this slice.

# Without idealyst

Make a chart on a server, in a script, or in another toolkit.

The specs, scales and layout are in a separate crate, `charts-core`, which doesn't depend on
idealyst. You give it a spec and a size, and it returns a list of shapes, a list of labels with
their positions, and an index for finding what's under a point.

## Make an SVG

`charts-core` can write its result as an SVG file, which suits an email or a report:

```rust
use charts_core::{
    datum, render_with, to_svg, ApproxMetrics, ChartSpec, Color, Gutters, Rect, Series,
    SeriesKind,
};

// idealyst-lint-disable-file theme-only -- an SVG file has no theme
const BLUE: Color = Color::rgb(0x33, 0x8c, 0xed);
const TEXT: Color = Color::rgb(0x44, 0x44, 0x44);

/// A chart for an email or a report, as the text of an SVG file.
pub fn chart_as_svg(sales: &[f64]) -> String {
    let (width, height) = (480.0, 300.0);
    let points = sales.iter().enumerate();
    let points = points.map(|(x, y)| datum(x as f64, *y)).collect();
    let line = Series::new("Sales", SeriesKind::line(), BLUE, points);

    let area = Rect::new(0.0, 0.0, width, height);
    let gutters = Gutters::Measured(&ApproxMetrics);
    let chart = render_with(&ChartSpec::new(vec![line]), area, &gutters);
    to_svg(&chart, (width, height), TEXT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_an_svg_with_its_labels() {
        let svg = chart_as_svg(&[3.0, 5.0, 4.0]);
        assert!(svg.starts_with("<svg") && svg.contains("<text"));
    }
}
```

For a pie or a gauge, call `render_pie` or `render_radial` and pass the result's `scene` to
`scene_to_svg`.

## Draw it yourself

To draw with something else, go through `scene.marks` and `scene.labels` in the result. The
SVG writer does the same, so its source is a good example to start from.

Only your program knows how wide its text will be. Pass `Gutters::Measured` with your font's
measurements, and the plot is made smaller to leave room for the axis labels and the legend.
`ApproxMetrics` is a rough estimate for when you can't measure. With `Gutters::None` the plot
takes the whole area and you place the labels around it, which is what the idealyst `Chart`
does.

## Animate it

`render_tween` draws a point between two specs. It takes a `TweenAt { value, color }`, two
numbers from 0 to 1 that say how far the positions and the colors have come. It doesn't apply
any easing, so ease the numbers before you pass them. `charts_core::ease_in_out` is there if
you have no easing of your own.
