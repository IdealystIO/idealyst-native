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
//! slow a background tab.
//!
//! The `raf_loop` pulse (which also runs `after_animation_frame`) of a
//! window in front follows the display: on macOS 14+ a `CADisplayLink`
//! (`display_link`), elsewhere a timer at the current monitor's refresh
//! rate ([`refresh_interval`]). In a background window the pulse slows to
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

/// The refresh rate assumed when the platform reports none, in mHz.
const FALLBACK_REFRESH_MHZ: u32 = 60_000;

/// The time between two refreshes of a display running at `millihertz`
/// (winit's `refresh_rate_millihertz`). A missing or implausible rate
/// (under 10 Hz, over 1000 Hz) counts as 60 Hz.
pub(crate) fn refresh_interval(millihertz: Option<u32>) -> Duration {
    let mhz = millihertz
        .filter(|m| (10_000..=1_000_000).contains(m))
        .unwrap_or(FALLBACK_REFRESH_MHZ);
    Duration::from_nanos(1_000_000_000_000 / u64::from(mhz))
}

/// When the pulse after the one due at `due`, sent at `now`, is due. Keeps
/// to the period's grid, so a late wake doesn't slow the rate; a pulse
/// more than a period late starts a new grid instead of bursting.
pub(crate) fn next_pulse(due: Instant, now: Instant, period: Duration) -> Instant {
    let next = due + period;
    if next > now {
        next
    } else {
        now + period
    }
}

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
    /// The current monitor's refresh interval.
    refresh: Duration,
    /// A display link paces the pulse of a window in front.
    display_link: bool,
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
            refresh: refresh_interval(None),
            display_link: false,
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

    /// The window's monitor refreshes at `millihertz`. Returns whether
    /// that changes the refresh interval.
    pub(crate) fn set_refresh(&mut self, millihertz: Option<u32>) -> bool {
        let refresh = refresh_interval(millihertz);
        std::mem::replace(&mut self.refresh, refresh) != refresh
    }

    /// A display link now pulses the window while it is in front.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn use_display_link(&mut self) {
        self.display_link = true;
    }

    /// Whether a display link paces this window, so its monitor's refresh
    /// rate need not be read.
    pub(crate) fn has_display_link(&self) -> bool {
        self.display_link
    }

    /// Focused and not covered.
    pub(crate) fn in_front(&self) -> bool {
        self.focused && self.visible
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

    /// The period the scheduler's `raf_loop` pulse timer should run at.
    /// Under a display link the timer is only the backstop for a silent
    /// link: each link tick puts it off again.
    pub(crate) fn raf_period(&self) -> Duration {
        if self.in_front() && !self.display_link {
            self.refresh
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
        assert_eq!(p.raf_period(), refresh_interval(None));
    }

    /// Regression for #4141: a focused window's animation frames came from
    /// a fixed 16 ms timer, about 60 Hz on a 120 Hz display.
    #[test]
    fn regression_4141_focused_window_animated_at_60hz_on_a_120hz_display() {
        let mut p = FramePacer::default();
        assert!(p.set_refresh(Some(120_000)));
        assert_eq!(p.raf_period(), Duration::from_nanos(8_333_333));
    }

    #[test]
    fn refresh_rate_to_interval() {
        assert_eq!(refresh_interval(Some(60_000)), Duration::from_nanos(16_666_666));
        assert_eq!(refresh_interval(Some(143_981)), Duration::from_nanos(6_945_360));
        for unknown in [None, Some(0), Some(5_000), Some(u32::MAX)] {
            assert_eq!(refresh_interval(unknown), refresh_interval(Some(60_000)), "{unknown:?}");
        }
    }

    #[test]
    fn the_pulse_follows_a_move_to_another_monitor() {
        let mut p = FramePacer::default();
        assert!(p.set_refresh(Some(120_000)));
        assert!(!p.set_refresh(Some(120_000)), "same monitor, nothing to tell the scheduler");
        assert!(p.set_refresh(Some(60_000)));
        assert_eq!(p.raf_period(), refresh_interval(Some(60_000)));
    }

    #[test]
    fn a_background_window_ignores_the_refresh_rate() {
        let mut p = FramePacer::default();
        p.set_refresh(Some(120_000));
        p.set_focused(false);
        assert_eq!(p.raf_period(), UNFOCUSED_FRAME);
        p.set_focused(true);
        p.set_visible(false);
        assert_eq!(p.raf_period(), UNFOCUSED_FRAME);
        p.set_visible(true);
        assert_eq!(p.raf_period(), refresh_interval(Some(120_000)));
    }

    #[test]
    fn under_a_display_link_the_timer_is_only_a_backstop() {
        let mut p = FramePacer::default();
        p.use_display_link();
        p.set_refresh(Some(120_000));
        assert_eq!(p.raf_period(), UNFOCUSED_FRAME);
    }

    #[test]
    fn late_wakes_do_not_slow_the_pulse() {
        let t0 = Instant::now();
        let period = ms(8);
        assert_eq!(next_pulse(t0, t0 + ms(2), period), t0 + ms(8), "on the grid");
        assert_eq!(next_pulse(t0, t0 + ms(30), period), t0 + ms(38), "far behind: no burst");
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
