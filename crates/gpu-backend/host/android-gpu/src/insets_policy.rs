//! The GPU view's safe area, from the window's system-bar and cutout
//! insets.
//!
//! Android reports insets for the whole window (status bar, navigation
//! bar, display cutout), in physical px. Whether they cover the view
//! depends on where the view sits: an activity that draws edge to edge
//! puts the view under the bars, and one that does not puts the view
//! below the status bar already. So the safe area is how far each inset
//! band reaches into the view's own rect, never negative and never more
//! than the view, divided by the density to give logical px.

/// Left, top, right, bottom.
pub type Edges<T> = (T, T, T, T);

/// The view's safe-area insets in logical px.
///
/// - `window_insets`: the window's system-bar and cutout insets, px.
/// - `view`: the view's rect in the window, `(x, y, width, height)`, px.
/// - `window`: the window's size, px.
pub fn safe_area(
    window_insets: Edges<i32>,
    view: (i32, i32, i32, i32),
    window: (i32, i32),
    density: f32,
) -> Edges<f32> {
    let density = if density.is_finite() && density > 0.0 { density } else { 1.0 };
    let (il, it, ir, ib) = window_insets;
    let (vx, vy, vw, vh) = view;
    let (ww, wh) = window;
    let reach = |inset: i32, extent: i32| (inset.clamp(0, extent.max(0)) as f32) / density;
    (
        reach(il - vx, vw),
        reach(it - vy, vh),
        reach((vx + vw) - (ww - ir), vw),
        reach((vy + vh) - (wh - ib), vh),
    )
}

/// The height the soft keyboard covers at the bottom of the view, in
/// logical px, from the window's IME inset (`WindowInsets.Type.ime()`,
/// px). A hardware keyboard, a hidden IME and a floating one report no
/// bottom inset, so they cover nothing.
pub fn keyboard_overlap(
    ime_bottom: i32,
    view: (i32, i32, i32, i32),
    window: (i32, i32),
    density: f32,
) -> f32 {
    safe_area((0, 0, 0, ime_bottom), view, window, density).3
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboard_covers_the_view_from_the_bottom() {
        // 2400 px window, IME 900 px tall, density 2.5.
        assert_eq!(keyboard_overlap(900, (0, 0, 1080, 2400), (1080, 2400), 2.5), 360.0);
        // A view ending 100 px above the window's bottom is covered 800 px.
        assert_eq!(keyboard_overlap(900, (0, 0, 1080, 2300), (1080, 2400), 2.5), 320.0);
    }

    #[test]
    fn regression_hardware_keyboard_reserves_nothing() {
        // With a hardware keyboard the IME inset is 0.
        assert_eq!(keyboard_overlap(0, (0, 0, 1080, 2400), (1080, 2400), 2.5), 0.0);
    }

    #[test]
    fn an_edge_to_edge_view_takes_the_bars_as_its_safe_area() {
        // 1080×2400 at density 2.5: status bar 100 px, gesture bar 60 px.
        let s = safe_area((0, 100, 0, 60), (0, 0, 1080, 2400), (1080, 2400), 2.5);
        assert_eq!(s, (0.0, 40.0, 0.0, 24.0));
    }

    #[test]
    fn regression_a_view_already_below_the_status_bar_gets_no_top_inset() {
        // A non-edge-to-edge activity lays its content out below the
        // status bar; insetting again would leave a double gap.
        let s = safe_area((0, 100, 0, 60), (0, 100, 1080, 2240), (1080, 2400), 2.5);
        assert_eq!(s, (0.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn a_landscape_cutout_insets_the_side_it_is_on() {
        let s = safe_area((120, 0, 0, 0), (0, 0, 2400, 1080), (2400, 1080), 1.0);
        assert_eq!(s, (120.0, 0.0, 0.0, 0.0));
    }

    #[test]
    fn an_inset_never_exceeds_the_view() {
        let s = safe_area((0, 500, 0, 0), (0, 0, 100, 200), (100, 200), 1.0);
        assert_eq!(s.1, 200.0);
        let s = safe_area((0, 0, 0, 0), (0, 0, 0, 0), (0, 0), 1.0);
        assert_eq!(s, (0.0, 0.0, 0.0, 0.0));
    }
}
