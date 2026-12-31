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
