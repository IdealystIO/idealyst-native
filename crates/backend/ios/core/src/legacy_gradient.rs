//! The arithmetic behind `style::install_gradient` /
//! `style::set_animated_gradient_stop`, the colour-only gradient pair kept
//! for callers built against the `Vec<[f32; 4]>` signatures (published
//! `backend-ios-mobile` 16.1.0 among them).
//!
//! Those callers hold only the authored stop colours. The layer is painted
//! from the CSS-premultiplied rewrite of the stops, which can have more
//! stops than the author wrote, so a colour write must rebuild that rewrite
//! from the authored offsets too, or `colors` and `locations` disagree in
//! length on the `CAGradientLayer`. `style.rs` keeps the authored offsets on
//! the layer itself; [`rebuild`] pairs them with the caller's colours.
//!
//! Cross-target (the UIKit `style` module compiles only for iOS/tvOS) so
//! the pairing is host-tested against the `GradientStops` path the current
//! callers use.

use runtime_shared::gradient::GradientStops;

/// The stops the colour-only pair paints: `offsets` (stored with the layer
/// at install) zipped with the caller's `colors`. `None` when the lengths
/// differ, which means `colors` is not the list that install returned for
/// this layer; the caller then leaves the layer as it is.
#[cfg_attr(not(any(target_os = "ios", target_os = "tvos")), allow(dead_code))]
pub(crate) fn rebuild(offsets: &[f32], colors: &[[f32; 4]]) -> Option<GradientStops> {
    if offsets.len() != colors.len() {
        return None;
    }
    Some(GradientStops::new(offsets.iter().copied().zip(colors.iter().copied()).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED_CLEAR: [f32; 4] = [1.0, 0.0, 0.0, 0.0];
    const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];
    const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
    const HALF_WHITE: [f32; 4] = [1.0, 1.0, 1.0, 0.5];

    fn authored() -> Vec<(f32, [f32; 4])> {
        vec![(0.0, RED_CLEAR), (0.4, BLUE), (1.0, HALF_WHITE)]
    }

    /// What the colour-only pair hands the caller and keeps on the layer.
    fn install_old(stops: &GradientStops) -> (Vec<f32>, Vec<[f32; 4]>) {
        (
            stops.authored().iter().map(|s| s.0).collect(),
            stops.authored().iter().map(|s| s.1).collect(),
        )
    }

    // Published backend-ios-mobile 16.1.0 pairs the colour-only install
    // with the colour-only setter on a layer painted from the CSS rewrite.
    // Every write must paint exactly what the GradientStops pair paints for
    // the same writes; a colour-only rewrite of `colors` alone would leave
    // `locations` at the old painted length.
    #[test]
    fn regression_ios_old_gradient_pair_paints_like_the_new_pair() {
        let mut new = GradientStops::new(authored());
        let (offsets, mut colors) = install_old(&new);
        assert_eq!(colors.len(), 3, "the old caller indexes authored stops");
        assert_eq!(rebuild(&offsets, &colors).unwrap().painted(), new.painted());

        // Writes that change how many stops the rewrite paints (the
        // transparent stop turns opaque and back), so a colour-only write
        // of `colors` would leave `locations` at another length.
        let mut painted_lens = vec![new.painted().len()];
        for (idx, value) in [(0, GREEN), (1, GREEN), (2, GREEN), (0, RED_CLEAR), (1, HALF_WHITE)] {
            colors[idx] = value;
            assert!(new.set_color(idx, value));
            let old = rebuild(&offsets, &colors).unwrap();
            assert_eq!(old.painted(), new.painted(), "write ({idx}, {value:?})");
            assert_eq!(old.authored(), new.authored());
            painted_lens.push(old.painted().len());
        }
        assert!(painted_lens.iter().any(|&n| n != 3), "{painted_lens:?}");
        painted_lens.dedup();
        assert!(painted_lens.len() > 1, "painted length never changed: {painted_lens:?}");
    }

    #[test]
    fn old_gradient_pair_refuses_a_foreign_colour_list() {
        let (offsets, _) = install_old(&GradientStops::new(authored()));
        assert!(rebuild(&offsets, &[BLUE, BLUE]).is_none());
        assert!(rebuild(&offsets, &[]).is_none());
    }
}
