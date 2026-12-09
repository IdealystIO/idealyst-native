//! The GPU view's geometry: from UIKit's bounds (points) and scale to
//! the wgpu surface size (physical px) and the app's logical viewport.
//!
//! UIKit reports bounds and touch locations in points, and the engine
//! lays out and hit-tests in logical CSS px. They are the same unit, so
//! the logical viewport is the bounds and touches need no conversion.
//! The surface is bounds × `contentScaleFactor`, rounded, so the render
//! covers every device pixel.

/// What a layout pass resolves to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    /// The wgpu surface size in physical pixels.
    pub physical: (u32, u32),
    /// The app's viewport in logical px (points).
    pub logical: (f32, f32),
    /// Physical pixels per logical px.
    pub scale: f32,
}

/// The viewport for `bounds` (points) at `scale`, or `None` while the
/// view has no area yet. UIKit lays a view out at zero size before its
/// first real frame; configuring a surface at 0×0 is a wgpu validation
/// error, and mounting at a 0-wide viewport classifies the first build
/// at the smallest breakpoint, so the shell waits for real bounds.
pub fn viewport(bounds: (f64, f64), scale: f64) -> Option<Viewport> {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let (w, h) = bounds;
    if !(w.is_finite() && h.is_finite()) || w < 1.0 || h < 1.0 {
        return None;
    }
    let physical = ((w * scale).round() as u32, (h * scale).round() as u32);
    Some(Viewport {
        physical: (physical.0.max(1), physical.1.max(1)),
        logical: (w as f32, h as f32),
        scale: scale as f32,
    })
}

/// Whether a layout pass changed the surface (rotation, split view,
/// a scale change) so the surface must be reconfigured and the app
/// told its new viewport.
pub fn changed(prev: Option<Viewport>, next: Viewport) -> bool {
    prev != Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_zero_size_first_layout_is_skipped() {
        assert_eq!(viewport((0.0, 0.0), 3.0), None);
        assert_eq!(viewport((393.0, 0.0), 3.0), None);
    }

    #[test]
    fn portrait_phone_at_3x() {
        let v = viewport((393.0, 852.0), 3.0).unwrap();
        assert_eq!(v.physical, (1179, 2556));
        assert_eq!(v.logical, (393.0, 852.0));
        assert_eq!(v.scale, 3.0);
    }

    #[test]
    fn rotation_swaps_both_sizes_and_counts_as_a_change() {
        let p = viewport((393.0, 852.0), 3.0).unwrap();
        let l = viewport((852.0, 393.0), 3.0).unwrap();
        assert_eq!(l.physical, (2556, 1179));
        assert!(changed(Some(p), l));
        assert!(!changed(Some(l), l));
        assert!(changed(None, l));
    }

    #[test]
    fn fractional_points_round_to_whole_pixels() {
        // An iPad split-view column can be a fractional point width.
        let v = viewport((320.5, 100.0), 2.0).unwrap();
        assert_eq!(v.physical, (641, 200));
    }

    #[test]
    fn a_bad_scale_falls_back_to_one() {
        let v = viewport((100.0, 50.0), 0.0).unwrap();
        assert_eq!(v.physical, (100, 50));
        assert_eq!(v.scale, 1.0);
    }
}
