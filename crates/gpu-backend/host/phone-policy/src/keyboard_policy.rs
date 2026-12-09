//! How much of the GPU view the system keyboard covers.
//!
//! The engine reserves no keyboard space of its own under a native skin;
//! the shell tells it the height the system keyboard overlaps, from the
//! bottom of the view up, and the engine keeps the focused input clear
//! of it. Only a keyboard docked at the bottom edge covers anything:
//!
//! - a hardware keyboard leaves the soft keyboard off screen (iOS
//!   reports its frame below the screen), so nothing overlaps;
//! - a hidden keyboard has an empty or off-screen frame;
//! - a floating or split keyboard (iPad) sits above the bottom edge and
//!   the content under it stays reachable by scrolling, so it reserves
//!   nothing.
//!
//! All rects are in the view's own coordinates, logical px.

/// A rect as `(x, y, width, height)`.
pub type Rect = (f64, f64, f64, f64);

/// Slack for a docked keyboard whose frame ends a fraction of a point
/// short of the view's bottom after the coordinate conversion.
const DOCKED_SLACK: f64 = 0.5;

/// The height the keyboard covers at the bottom of a view of `view_size`,
/// given the keyboard's frame converted into the view. 0 when it covers
/// nothing or is not docked at the bottom edge.
pub fn overlap(view_size: (f64, f64), keyboard: Rect) -> f32 {
    let (vw, vh) = view_size;
    let (kx, ky, kw, kh) = keyboard;
    let finite = [vw, vh, kx, ky, kw, kh].iter().all(|v| v.is_finite());
    if !finite || vw <= 0.0 || vh <= 0.0 || kw <= 0.0 || kh <= 0.0 {
        return 0.0;
    }
    let left = kx.max(0.0);
    let right = (kx + kw).min(vw);
    let top = ky.max(0.0);
    let bottom = (ky + kh).min(vh);
    if right <= left || bottom <= top {
        return 0.0;
    }
    if bottom < vh - DOCKED_SLACK {
        return 0.0;
    }
    (bottom - top) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHONE: (f64, f64) = (402.0, 874.0);

    #[test]
    fn a_docked_keyboard_covers_its_height() {
        assert_eq!(overlap(PHONE, (0.0, 874.0 - 336.0, 402.0, 336.0)), 336.0);
    }

    #[test]
    fn regression_hardware_keyboard_reserves_nothing() {
        // With the Mac's keyboard in use the Simulator reports the soft
        // keyboard's frame below the screen.
        assert_eq!(overlap(PHONE, (0.0, 874.0, 402.0, 336.0)), 0.0);
    }

    #[test]
    fn a_hidden_or_empty_keyboard_reserves_nothing() {
        assert_eq!(overlap(PHONE, (0.0, 0.0, 0.0, 0.0)), 0.0);
        assert_eq!(overlap(PHONE, (0.0, 900.0, 402.0, 336.0)), 0.0);
    }

    #[test]
    fn a_floating_keyboard_reserves_nothing() {
        assert_eq!(overlap((1032.0, 1376.0), (300.0, 600.0, 320.0, 260.0)), 0.0);
    }

    #[test]
    fn only_the_part_inside_the_view_counts() {
        // A view that stops above the keyboard's bottom (a sheet ending
        // 34 pt above the screen edge) is covered only down to its own
        // bottom, and a keyboard wider than the view is clipped.
        assert_eq!(overlap((402.0, 840.0), (-10.0, 538.0, 500.0, 336.0)), 302.0);
    }

    #[test]
    fn a_frame_a_hair_short_of_the_bottom_still_counts_as_docked() {
        assert_eq!(overlap(PHONE, (0.0, 538.0, 402.0, 335.8)), 335.8_f64 as f32);
    }

    #[test]
    fn non_finite_input_reserves_nothing() {
        assert_eq!(overlap(PHONE, (0.0, f64::NAN, 402.0, 336.0)), 0.0);
    }
}
