//! When the window draws: the one place every frame request goes through.
//!
//! A frame is drawn only when something asked for one: a scene mutation
//! (`render_wgpu::request_redraw`, which every backend write calls), an
//! animation that needs its next step (`Host::tick`), a resize, or the
//! first frame. Timers and async continuations do not draw by themselves:
//! if their work changed the scene, the change asked.
//!
//! A window that is not in front draws at most [`UNFOCUSED_FRAME`] apart,
//! and one that is covered at most [`HIDDEN_FRAME`] apart, as browsers
//! slow a background tab. In both the `raf_loop` pulse slows to
//! [`UNFOCUSED_FRAME`] ([`FramePacer::raf_period`]): animation clocks step
//! less often, but still in real time, so an animation a covered window
//! starts (a Robot run on a window behind others) ends when it should.
//! Input to the window, the Robot's included, lifts the frame limit for
//! [`INPUT_GRACE`]: macOS sends hover and scroll to a window behind
//! another app's, and those must answer at once.

use std::time::{Duration, Instant};

/// Frame period of a visible window that is not in front: 20 frames a
/// second. Not longer: the animation clock caps one step at 64 ms
/// (`runtime_shared::animation::MAX_FRAME_DT`), so a slower pulse would
/// slow animations down instead of only making them coarser.
pub(crate) const UNFOCUSED_FRAME: Duration = Duration::from_millis(50);

/// Frame period of a covered or minimized window. Nothing it draws is
/// seen (its surface reports `Occluded` and the frame is skipped).
pub(crate) const HIDDEN_FRAME: Duration = Duration::from_secs(1);

/// The `raf_loop` pulse of a focused window. Displays run at 60 to 120
/// Hz; the animation clock measures real time between steps, so the
/// exact rate only sets how smooth they are.
pub(crate) const FOCUSED_RAF: Duration = Duration::from_millis(16);

/// How long after input to the window its frames go unthrottled.
pub(crate) const INPUT_GRACE: Duration = Duration::from_millis(250);

/// How soon a visible window tries again after its surface gave it no
/// drawable (`Occluded`, `Timeout`). macOS answers `Occluded` to a window
/// launched in front while its opening animation runs, and sends no
/// `Occluded(false)` afterwards, because winit never reported it covered;
/// without a retry its first frame is never drawn.
pub(crate) const SKIP_RETRY: Duration = Duration::from_millis(50);

/// What to do with a frame request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ask {
    /// Ask the window for a redraw now.
    Now,
    /// Too soon after the last frame: draw at this time instead
    /// ([`FramePacer::due`] reports it).
    Later(Instant),
}

#[derive(Debug)]
pub(crate) struct FramePacer {
    focused: bool,
    visible: bool,
    last_input: Option<Instant>,
    last_frame: Option<Instant>,
    deferred: Option<Instant>,
    /// The surface skipped the last frame drawn, so what is on screen is
    /// stale until a frame is presented.
    owed: bool,
    /// Frame requests made, for tests and diagnostics.
    asked: u64,
}

impl Default for FramePacer {
    fn default() -> Self {
        Self {
            focused: true,
            visible: true,
            last_input: None,
            last_frame: None,
            deferred: None,
            owed: false,
            asked: 0,
        }
    }
}

impl FramePacer {
    pub(crate) fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    pub(crate) fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Input reached the window (pointer, wheel, keys).
    pub(crate) fn input(&mut self, now: Instant) {
        self.last_input = Some(now);
    }

    /// Frame requests made so far.
    #[cfg(test)]
    pub(crate) fn asked(&self) -> u64 {
        self.asked
    }

    /// The shortest gap allowed between two frames right now.
    pub(crate) fn frame_period(&self, now: Instant) -> Duration {
        if !self.visible {
            HIDDEN_FRAME
        } else if self.focused || self.last_input.is_some_and(|t| now.saturating_duration_since(t) < INPUT_GRACE) {
            Duration::ZERO
        } else {
            UNFOCUSED_FRAME
        }
    }

    /// The period the scheduler's `raf_loop` pulse should run at.
    pub(crate) fn raf_period(&self) -> Duration {
        if self.focused && self.visible {
            FOCUSED_RAF
        } else {
            UNFOCUSED_FRAME
        }
    }

    /// Something wants a frame.
    pub(crate) fn ask(&mut self, now: Instant) -> Ask {
        self.asked += 1;
        let period = self.frame_period(now);
        match self.last_frame {
            Some(last) if now < last + period => {
                let at = last + period;
                let at = self.deferred.map_or(at, |d| d.min(at));
                self.deferred = Some(at);
                Ask::Later(at)
            }
            _ => Ask::Now,
        }
    }

    /// A frame was drawn.
    pub(crate) fn drew(&mut self, now: Instant) {
        self.last_frame = Some(now);
        self.deferred = None;
        self.owed = false;
    }

    /// The frame just drawn never reached the screen: the surface gave no
    /// drawable, or had to be reconfigured. The frame stays owed: it is
    /// retried after [`SKIP_RETRY`] (a covered window after its
    /// [`HIDDEN_FRAME`]), and at once when the window is shown or comes to
    /// the front ([`Self::take_owed`]). Nothing else would ask: an idle
    /// scene requests no frames.
    pub(crate) fn skipped(&mut self, now: Instant) {
        self.owed = true;
        let retry = if self.visible { SKIP_RETRY } else { HIDDEN_FRAME };
        let at = now + retry;
        self.deferred = Some(self.deferred.map_or(at, |d| d.min(at)));
    }

    /// Whether the screen is missing a frame the surface skipped.
    #[cfg(test)]
    pub(crate) fn owed(&self) -> bool {
        self.owed
    }

    /// When a held-back frame is due, if one is.
    pub(crate) fn deferred(&self) -> Option<Instant> {
        self.deferred
    }

    /// Whether a held-back frame is due by `now`; clears it if so.
    pub(crate) fn due(&mut self, now: Instant) -> bool {
        match self.deferred {
            Some(at) if at <= now => {
                self.deferred = None;
                true
            }
            _ => false,
        }
    }

    /// Hand back a held-back frame at once (the window came to the front:
    /// its next frame should not wait out the background period).
    pub(crate) fn take_deferred(&mut self) -> bool {
        self.deferred.take().is_some()
    }

    /// Whether the window should draw now because it changed state: it is
    /// visible and either the surface skipped its last frame, or it is
    /// unthrottled and a held-back frame is waiting. Clears what it hands
    /// back.
    pub(crate) fn take_owed(&mut self, now: Instant) -> bool {
        if !self.visible {
            return false;
        }
        let owed = std::mem::take(&mut self.owed);
        let released = self.frame_period(now).is_zero() && self.take_deferred();
        if owed {
            self.deferred = None;
        }
        owed || released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn focused_window_draws_every_request_at_once() {
        let mut p = FramePacer::default();
        let t0 = Instant::now();
        assert_eq!(p.ask(t0), Ask::Now);
        p.drew(t0);
        assert_eq!(p.ask(t0 + ms(1)), Ask::Now);
        assert_eq!(p.raf_period(), FOCUSED_RAF);
    }

    /// Regression for #2840: a visible window behind another app's drew
    /// its animations at the display's full rate.
    #[test]
    fn regression_unfocused_window_animates_at_full_rate() {
        let mut p = FramePacer::default();
        p.set_focused(false);
        let t0 = Instant::now();
        assert_eq!(p.ask(t0), Ask::Now, "the first frame is never held");
        p.drew(t0);
        // The animation's next frame, one display refresh later, waits
        // for the background period.
        assert_eq!(p.ask(t0 + ms(8)), Ask::Later(t0 + UNFOCUSED_FRAME));
        assert_eq!(p.ask(t0 + ms(16)), Ask::Later(t0 + UNFOCUSED_FRAME), "requests coalesce");
        assert!(!p.due(t0 + ms(49)));
        assert!(p.due(t0 + UNFOCUSED_FRAME));
        assert_eq!(p.raf_period(), UNFOCUSED_FRAME);
        // Over a second of continuous requests, no more than 20 frames.
        let mut frames = 1;
        let mut now = t0;
        p.drew(now);
        while now < t0 + Duration::from_secs(1) {
            now += ms(8);
            match p.ask(now) {
                Ask::Now => {
                    p.drew(now);
                    frames += 1;
                }
                Ask::Later(_) => {
                    if p.due(now) {
                        p.drew(now);
                        frames += 1;
                    }
                }
            }
        }
        assert!(frames <= 21, "drew {frames} frames in a second");
    }

    #[test]
    fn input_lifts_the_background_limit() {
        let mut p = FramePacer::default();
        p.set_focused(false);
        let t0 = Instant::now();
        p.drew(t0);
        p.input(t0 + ms(5));
        assert_eq!(p.ask(t0 + ms(8)), Ask::Now, "hover over a background window answers at once");
        let after = t0 + ms(5) + INPUT_GRACE + ms(1);
        p.drew(after);
        assert!(matches!(p.ask(after + ms(8)), Ask::Later(_)), "and the limit returns after the grace");
    }

    #[test]
    fn hidden_window_draws_once_a_second() {
        let mut p = FramePacer::default();
        p.set_visible(false);
        let t0 = Instant::now();
        p.drew(t0);
        assert_eq!(p.ask(t0 + ms(16)), Ask::Later(t0 + HIDDEN_FRAME));
        // The pulse stays within the animation clock's 64 ms step, so an
        // animation keeps real time while the window is covered.
        assert_eq!(p.raf_period(), UNFOCUSED_FRAME);
        assert!(p.raf_period() <= ms(64));
    }

    /// Regression for #2863: a window launched in front got `Occluded`
    /// from its surface for its first frame, and nothing asked again, so
    /// it stayed an empty gray window until the scene changed.
    #[test]
    fn regression_skipped_first_frame_is_never_redrawn() {
        let mut p = FramePacer::default();
        let t0 = Instant::now();
        assert_eq!(p.ask(t0), Ask::Now);
        p.drew(t0);
        p.skipped(t0);
        assert!(p.owed());
        // Retried soon even if no window event ever comes.
        assert_eq!(p.deferred(), Some(t0 + SKIP_RETRY));
        assert!(p.due(t0 + SKIP_RETRY));
        // Or at once when the window reports it is on screen.
        p.skipped(t0);
        assert!(p.take_owed(t0 + ms(1)));
        assert!(!p.owed());
        assert_eq!(p.deferred(), None);
        // A presented frame settles the debt.
        p.skipped(t0);
        p.drew(t0 + ms(2));
        assert!(!p.owed());
        assert!(!p.take_owed(t0 + ms(3)));
    }

    #[test]
    fn covered_window_keeps_a_skipped_frame_until_shown() {
        let mut p = FramePacer::default();
        p.set_visible(false);
        let t0 = Instant::now();
        p.drew(t0);
        p.skipped(t0);
        assert_eq!(p.deferred(), Some(t0 + HIDDEN_FRAME), "a covered window retries slowly");
        assert!(!p.take_owed(t0 + ms(5)), "nothing to show while covered");
        p.set_visible(true);
        assert!(p.take_owed(t0 + ms(6)), "shown: draw it now");
    }

    #[test]
    fn coming_to_the_front_releases_a_held_frame() {
        let mut p = FramePacer::default();
        p.set_focused(false);
        let t0 = Instant::now();
        p.drew(t0);
        assert!(matches!(p.ask(t0 + ms(8)), Ask::Later(_)));
        p.set_focused(true);
        assert!(p.take_deferred());
        assert_eq!(p.deferred(), None);
    }
}
