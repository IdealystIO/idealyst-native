//! The corner-radius clamp the iOS, tvOS and macOS backends share.
//!
//! Core Animation does not clamp `cornerRadius` the way CSS does: a radius
//! over half the box's shorter side draws nothing. Each backend clamps it in
//! two places, `apply_style` (here) and the layout pass's
//! `sync_corner_radius`, and both must clamp to the size layout gives the
//! view. A declared `width` is not that size: `min_*`, `max_*`, flex grow,
//! shrink and stretch all move it.
//!
//! NOT OS-gated: pure `runtime_shared` logic, unit-tested on the host.

use runtime_shared::{Length, StyleRules, Tokenized};

/// What to do with a requested corner radius at `apply_style` time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CornerRadiusDecision {
    /// No rounding requested (or it resolved to zero). Leave the layer
    /// alone.
    None,
    /// Apply this clamped radius to the layer immediately.
    Apply(f64),
    /// A positive radius and nothing to clamp it by yet (percent or auto
    /// size, bounds still 0×0). The backend stashes the requested radius,
    /// sets the live `cornerRadius` to 0, and the layout pass's
    /// `sync_corner_radius` clamps it once bounds arrive.
    Defer(f64),
}

/// Decide how to apply `requested` corner radius.
///
/// - `px_cap`: [`px_cap_from_style`], the clamp the style declares.
/// - `bounds_min_half`: half the smaller of the view's *current* laid-out
///   width and height, or `None` / `<= 0.0` before the first layout.
///
/// Live bounds win: they are the size the view has. A paint-only re-style
/// (press, hover, a signal) changes no frame, so the layout pass skips the
/// view and whatever is written here stays. A re-style that does resize the
/// view is re-clamped by `sync_corner_radius` when the frame changes.
/// `px_cap` covers the time before the first layout.
pub fn resolve_corner_radius(
    requested: f64,
    px_cap: Option<f64>,
    bounds_min_half: Option<f64>,
) -> CornerRadiusDecision {
    if requested <= 0.0 {
        return CornerRadiusDecision::None;
    }
    match (bounds_min_half, px_cap) {
        (Some(half), _) if half > 0.0 => CornerRadiusDecision::Apply(requested.min(half)),
        (_, Some(cap)) => CornerRadiusDecision::Apply(requested.min(cap.max(0.0))),
        _ => CornerRadiusDecision::Defer(requested),
    }
}

/// Half the smaller side the style declares, for a view not yet laid out.
///
/// Each axis takes its px `width` / `height`, limited by a px `max_*` and
/// then raised to a px `min_*` (CSS: the minimum wins over the maximum). An
/// axis with no px size gives nothing. `None` when neither axis does.
pub fn px_cap_from_style(style: &StyleRules) -> Option<f64> {
    fn px(t: &Option<Tokenized<Length>>) -> Option<f64> {
        match t.as_ref()?.resolve() {
            Length::Px(v) => Some(v as f64),
            _ => None,
        }
    }
    let half = |size, min, max| -> Option<f64> {
        let mut v = px(size)?;
        if let Some(max) = px(max) {
            v = v.min(max);
        }
        if let Some(min) = px(min) {
            v = v.max(min);
        }
        Some(v / 2.0)
    };
    let half_w = half(&style.width, &style.min_width, &style.max_width);
    let half_h = half(&style.height, &style.min_height, &style.max_height);
    match (half_w, half_h) {
        (Some(w), Some(h)) => Some(w.min(h)),
        (w, h) => w.or(h),
    }
}

// The layers these decisions are written to exist only on a device or in an
// AppKit window. The backends read `bounds` and the style, call these two
// functions and write the result, so driving them with the same inputs covers
// the choice of radius.
#[cfg(test)]
mod tests {
    use super::*;

    fn px(v: f32) -> Option<Tokenized<Length>> {
        Some(Tokenized::Literal(Length::Px(v)))
    }

    const PILL: f64 = f64::INFINITY;

    /// `width: 34` with `min_width: 44` lays out 44×44. The clamp read the
    /// width alone, so the pill got 17 and drew as a rounded square, again
    /// after every paint-only re-style.
    #[test]
    fn regression_pill_radius_clamped_to_width_below_min_width() {
        let style = StyleRules {
            width: px(34.0),
            height: px(34.0),
            min_width: px(44.0),
            min_height: px(44.0),
            ..Default::default()
        };
        let cap = px_cap_from_style(&style);
        assert_eq!(cap, Some(22.0));
        // Before layout.
        assert_eq!(resolve_corner_radius(PILL, cap, None), CornerRadiusDecision::Apply(22.0));
        // A paint-only re-style once laid out at 44×44.
        assert_eq!(resolve_corner_radius(PILL, cap, Some(22.0)), CornerRadiusDecision::Apply(22.0));
    }

    /// Flex can give a view a size its style does not name.
    #[test]
    fn regression_pill_radius_ignored_the_laid_out_size_on_restyle() {
        // Declared 100×40, stretched to 100×60.
        assert_eq!(
            resolve_corner_radius(PILL, Some(20.0), Some(30.0)),
            CornerRadiusDecision::Apply(30.0),
        );
        // Declared 100×100, shrunk to 100×40.
        assert_eq!(
            resolve_corner_radius(PILL, Some(50.0), Some(20.0)),
            CornerRadiusDecision::Apply(20.0),
        );
    }

    #[test]
    fn regression_ios_corner_radius_survives_restyle() {
        assert_eq!(
            resolve_corner_radius(999.0, None, Some(20.0)),
            CornerRadiusDecision::Apply(20.0),
        );
    }

    #[test]
    fn before_layout_with_no_px_size_defers() {
        assert_eq!(resolve_corner_radius(999.0, None, None), CornerRadiusDecision::Defer(999.0));
        assert_eq!(resolve_corner_radius(999.0, None, Some(0.0)), CornerRadiusDecision::Defer(999.0));
    }

    #[test]
    fn a_small_radius_is_kept_and_zero_is_none() {
        assert_eq!(resolve_corner_radius(8.0, Some(100.0), Some(20.0)), CornerRadiusDecision::Apply(8.0));
        assert_eq!(resolve_corner_radius(0.0, Some(100.0), Some(20.0)), CornerRadiusDecision::None);
    }

    #[test]
    fn declared_cap_follows_min_and_max() {
        let size = |width, height| StyleRules { width, height, ..Default::default() };
        assert_eq!(px_cap_from_style(&size(px(200.0), px(80.0))), Some(40.0));

        let mut s = size(px(200.0), px(80.0));
        s.max_height = px(40.0);
        assert_eq!(px_cap_from_style(&s), Some(20.0));
        // The minimum wins over the maximum.
        s.min_height = px(60.0);
        assert_eq!(px_cap_from_style(&s), Some(30.0));

        let percent = Some(Tokenized::Literal(Length::Percent(100.0)));
        assert_eq!(px_cap_from_style(&size(percent, None)), None);
        let min_only = StyleRules { min_width: px(44.0), ..Default::default() };
        assert_eq!(px_cap_from_style(&min_only), None);
    }
}
