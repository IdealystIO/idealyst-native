//! DOM `WheelEvent` → engine scroll delta. Un-gated so it tests on the host.

/// CSS px one `deltaMode == 1` (line) unit stands for: a CSS text line,
/// the value the DOM backend (`backend-web`) uses for the same event, so a
/// line-mode wheel (Firefox's mouse wheel) scrolls the same distance on
/// both web hosts.
const WHEEL_LINE_CSS_PX: f32 = 16.0;

/// A browser wheel delta → the engine's [`render_api::ScrollEvent`] delta,
/// in content-logical px.
///
/// The sign passes through unchanged: the browser's `deltaY` is positive
/// when the wheel turns toward the user and content should scroll down,
/// which is exactly `ScrollEvent`'s convention (and what `host-winit`
/// converts winit's opposite sign into). `delta_mode` is the event's
/// `deltaMode` (0 px, 1 lines, 2 pages); `page_css` is the canvas's CSS
/// size, one page per axis; `css_to_logical` scales CSS px to the
/// embedded app's logical px per axis.
pub(crate) fn wheel_scroll_delta(
    delta: (f64, f64),
    delta_mode: u32,
    page_css: (f32, f32),
    css_to_logical: (f32, f32),
) -> (f32, f32) {
    let unit = match delta_mode {
        1 => (WHEEL_LINE_CSS_PX, WHEEL_LINE_CSS_PX),
        2 => page_css,
        _ => (1.0, 1.0),
    };
    (
        delta.0 as f32 * unit.0 * css_to_logical.0,
        delta.1 as f32 * unit.1 * css_to_logical.1,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression for #2982: the browser GPU host negated both wheel
    /// axes, so wheeling down scrolled content up and `on_wheel` saw the
    /// opposite sign from every other backend. `render-wgpu`'s own tests
    /// pin the engine side (`two_axis_wheel_scrolls_and_clamps_both_offsets`:
    /// a positive delta moves the offset down/right). The DOM listener
    /// itself only runs in a browser, so this tests the conversion it calls.
    #[test]
    fn regression_gpu_web_wheel_down_scrolls_content_down() {
        let d = wheel_scroll_delta((12.0, 30.0), 0, (400.0, 300.0), (1.0, 1.0));
        assert_eq!(d, (12.0, 30.0), "browser sign is the engine sign");
        let up = wheel_scroll_delta((0.0, -30.0), 0, (400.0, 300.0), (1.0, 1.0));
        assert!(up.1 < 0.0, "wheel away from the user scrolls content up");
    }

    #[test]
    fn line_and_page_modes_scale_to_px() {
        // Three lines (Firefox's mouse-wheel notch) at a 2x logical scale.
        let lines = wheel_scroll_delta((0.0, 3.0), 1, (400.0, 300.0), (2.0, 2.0));
        assert_eq!(lines, (0.0, 3.0 * WHEEL_LINE_CSS_PX * 2.0));
        // One page is the canvas's CSS size per axis.
        let page = wheel_scroll_delta((1.0, 1.0), 2, (400.0, 300.0), (1.0, 1.0));
        assert_eq!(page, (400.0, 300.0));
    }
}
