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

/// Where an IME inset report comes from, as `RustGpuView` numbers it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImePhase {
    /// `onApplyWindowInsets`: any insets change.
    Apply,
    /// `WindowInsetsAnimation.Callback.onPrepare` for an IME slide.
    Prepare,
    /// `onStart` of the slide; the insets already hold its end state.
    Start,
    /// `onEnd` of the slide.
    End,
}

impl ImePhase {
    /// The phase for `RustGpuView`'s code, or `None` for an unknown one.
    pub fn from_code(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Apply),
            1 => Some(Self::Prepare),
            2 => Some(Self::Start),
            3 => Some(Self::End),
            _ => None,
        }
    }
}

/// Decides which IME inset reports reach the engine, and with what
/// timing (API 30+).
///
/// During a slide Android dispatches the END state through
/// `onApplyWindowInsets` before `onStart`. Sending it from there would
/// move the engine in one step and leave nothing for `onStart` to time,
/// so between `Prepare` and `End` only `Start` reports, with the slide's
/// duration. Outside a slide (a hardware keyboard attached, a rotation)
/// `Apply` reports at once. Repeats of the last overlap are dropped, so
/// `End` only reports when the slide finished somewhere else than it was
/// heading (cancelled or reversed).
#[derive(Debug, Default)]
pub struct ImeReports {
    animating: bool,
    last: Option<f32>,
}

impl ImeReports {
    /// The overlap (logical px) and duration (ms) to send for this
    /// event, or `None` to send nothing.
    pub fn report(&mut self, phase: ImePhase, overlap: f32, duration_ms: i64) -> Option<(f32, i64)> {
        match phase {
            ImePhase::Prepare => {
                self.animating = true;
                None
            }
            ImePhase::Apply if self.animating => None,
            ImePhase::Apply => self.changed(overlap, 0),
            ImePhase::Start => self.changed(overlap, duration_ms),
            ImePhase::End => {
                self.animating = false;
                self.changed(overlap, 0)
            }
        }
    }

    fn changed(&mut self, overlap: f32, duration_ms: i64) -> Option<(f32, i64)> {
        if self.last == Some(overlap) {
            return None;
        }
        self.last = Some(overlap);
        Some((overlap, duration_ms))
    }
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
    /// Regression: the slide's end state arrived through
    /// `onApplyWindowInsets` first and was sent with no duration, and the
    /// timed report from `onStart` was then dropped as a repeat, so the
    /// engine jumped instead of moving with the keyboard.
    #[test]
    fn regression_end_state_before_start_keeps_the_slide_timing() {
        let mut r = ImeReports::default();
        assert_eq!(r.report(ImePhase::Apply, 0.0, 0), Some((0.0, 0)));
        assert_eq!(r.report(ImePhase::Prepare, 0.0, 0), None);
        assert_eq!(r.report(ImePhase::Apply, 336.0, 0), None);
        assert_eq!(r.report(ImePhase::Start, 336.0, 285), Some((336.0, 285)));
        assert_eq!(r.report(ImePhase::End, 336.0, 0), None);
    }

    #[test]
    fn a_change_outside_a_slide_reports_at_once_and_only_once() {
        let mut r = ImeReports::default();
        assert_eq!(r.report(ImePhase::Apply, 0.0, 0), Some((0.0, 0)));
        assert_eq!(r.report(ImePhase::Apply, 0.0, 0), None);
        assert_eq!(r.report(ImePhase::Apply, 120.0, 0), Some((120.0, 0)));
    }

    #[test]
    fn a_slide_that_ends_elsewhere_settles_at_its_end() {
        let mut r = ImeReports::default();
        r.report(ImePhase::Prepare, 0.0, 0);
        assert_eq!(r.report(ImePhase::Start, 336.0, 285), Some((336.0, 285)));
        assert_eq!(r.report(ImePhase::End, 0.0, 0), Some((0.0, 0)));
        // After the slide, plain changes report again.
        assert_eq!(r.report(ImePhase::Apply, 336.0, 0), Some((336.0, 0)));
    }

    #[test]
    fn phase_codes_match_the_view() {
        assert_eq!(ImePhase::from_code(0), Some(ImePhase::Apply));
        assert_eq!(ImePhase::from_code(1), Some(ImePhase::Prepare));
        assert_eq!(ImePhase::from_code(2), Some(ImePhase::Start));
        assert_eq!(ImePhase::from_code(3), Some(ImePhase::End));
        assert_eq!(ImePhase::from_code(4), None);
    }
}
