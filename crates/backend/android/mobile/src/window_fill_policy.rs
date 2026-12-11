//! Pure decisions for how a portal overlay reaches the whole window, kept
//! un-gated so the regression coverage runs from any host. The JNI half
//! lives in `imp::primitives::overlay`.
//!
//! # Why a portal needs this on Android
//!
//! The host root sits between the system bars (`RustKeyboardInsets` keeps
//! them as margins), and that root is the viewport every author measures
//! against. iOS and web mount a portal on the window, so a scrim covers the
//! whole screen there. On Android the same scrim stopped at the root's edges
//! and left the status and navigation bars undimmed.
//!
//! The overlay therefore lives on the decor view, the only parent above the
//! opaque bar backgrounds, and fills the window. Its padding is the root's
//! distance from each window edge, so its content keeps viewport coordinates
//! and in-flow content stays between the bars.
//!
//! A child pinned to all four edges of a viewport-filling portal is the one
//! exception: it fills the portal's real extent, the window.

/// How far the host root sits inside the overlay's parent on each side, in
/// `[left, top, right, bottom]` order and device px. Never negative.
pub(crate) fn root_bleed_px(
    root_offset: (i32, i32),
    root_size: (i32, i32),
    parent_size: (i32, i32),
) -> [i32; 4] {
    [
        root_offset.0.max(0),
        root_offset.1.max(0),
        (parent_size.0 - root_offset.0 - root_size.0).max(0),
        (parent_size.1 - root_offset.1 - root_size.1).max(0),
    ]
}

/// Tolerance when comparing a laid-out frame to the viewport, in dp. Taffy
/// rounds frames to whole dp while the viewport keeps its fraction, so a
/// full-bleed child of a 411.43dp viewport comes back 411dp wide.
const VIEWPORT_MATCH_DP: f32 = 1.0;

/// Whether a frame, in dp and relative to its parent, covers the viewport
/// from the parent's origin.
pub(crate) fn covers_viewport(
    (x, y): (f32, f32),
    (width, height): (f32, f32),
    (vw, vh): (f32, f32),
) -> bool {
    x.abs() < VIEWPORT_MATCH_DP
        && y.abs() < VIEWPORT_MATCH_DP
        && (width - vw).abs() <= VIEWPORT_MATCH_DP
        && (height - vh).abs() <= VIEWPORT_MATCH_DP
}

/// The px frame `[x, y, width, height]` of a window-filling child whose
/// parent sits at the viewport origin: back out past the root's offset and
/// span the whole overlay parent.
pub(crate) fn window_fill_frame_px(bleed: [i32; 4], parent_size: (i32, i32)) -> [i32; 4] {
    [-bleed[0], -bleed[1], parent_size.0, parent_size.1]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pixel 6 Pro: 1440x3120, a 145px status bar and an 84px navigation
    /// bar. The scrim stopped at both.
    #[test]
    fn regression_scrim_reaches_past_both_system_bars() {
        let bleed = root_bleed_px((0, 145), (1440, 2891), (1440, 3120));
        assert_eq!(bleed, [0, 145, 0, 84]);
        assert_eq!(window_fill_frame_px(bleed, (1440, 3120)), [0, -145, 1440, 3120]);
    }

    /// 411dp at density 3.5 rounds to 1439px, which left a one-pixel column
    /// of undimmed screen at the right edge. The fill frame is the parent's
    /// px size, so no dp rounding reaches it.
    #[test]
    fn regression_scrim_has_no_rounding_gap_at_a_fractional_density() {
        assert_eq!(window_fill_frame_px([0, 145, 0, 84], (1440, 3120))[2], 1440);
        assert!(covers_viewport((0.0, 0.0), (411.0, 826.0), (411.43, 826.0)));
    }

    /// A root with no system-bar margins (fullscreen, pinned) has nothing to
    /// bleed past, so the fill is the plain viewport.
    #[test]
    fn a_root_filling_the_window_bleeds_nothing() {
        let bleed = root_bleed_px((0, 0), (1440, 3120), (1440, 3120));
        assert_eq!(bleed, [0; 4]);
        assert_eq!(window_fill_frame_px(bleed, (1440, 3120)), [0, 0, 1440, 3120]);
    }

    /// A card, or anything else smaller than the viewport, stays in viewport
    /// coordinates.
    #[test]
    fn only_a_viewport_sized_frame_at_the_origin_counts() {
        let vp = (411.43, 826.0);
        assert!(!covers_viewport((16.0, 300.0), (379.0, 126.0), vp));
        assert!(!covers_viewport((0.0, 0.0), (411.0, 400.0), vp));
        assert!(!covers_viewport((0.0, 40.0), (411.0, 826.0), vp));
    }
}
