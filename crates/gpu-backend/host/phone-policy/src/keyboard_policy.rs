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
//!
//! A report can arrive while the shell is busy: UIKit posts the
//! keyboard's frame change synchronously from inside
//! `resignFirstResponder`, which can run while the engine is mid-update.
//! Dropping it would leave the old height in place (a close lost leaves
//! a band the size of the keyboard), so reports wait in a
//! [`KeyboardMailbox`] that keeps only the newest.

use runtime_shared::keyboard::{ANDROID_IME_EASING, IOS_KEYBOARD_EASING};
use runtime_shared::Transition;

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

/// The timing of an iOS keyboard move: the notification's duration
/// (seconds; 0 for an unanimated change such as attaching a hardware
/// keyboard) on UIKit's keyboard curve.
pub fn ios_transition(duration_s: f64) -> Transition {
    let s = if duration_s.is_finite() { duration_s.max(0.0) } else { 0.0 };
    Transition::new((s * 1000.0).round() as u32, IOS_KEYBOARD_EASING)
}

/// The timing of an Android IME move: the insets animation's duration
/// (ms; 0 when the inset changed without one) on the IME's curve.
pub fn android_transition(duration_ms: i64) -> Transition {
    Transition::new(duration_ms.clamp(0, u32::MAX as i64) as u32, ANDROID_IME_EASING)
}

/// The newest keyboard report not yet given to the engine.
#[derive(Debug, Default)]
pub struct KeyboardMailbox {
    pending: Option<(f32, Transition)>,
}

impl KeyboardMailbox {
    /// Hold `height` and its timing, replacing an older report.
    pub fn post(&mut self, height: f32, transition: Transition) {
        self.pending = Some((height, transition));
    }

    /// The report to apply, if any; empties the box.
    pub fn take(&mut self) -> Option<(f32, Transition)> {
        self.pending.take()
    }

    /// Put back a report that could not be applied, unless a newer one
    /// arrived meanwhile.
    pub fn restore(&mut self, height: f32, transition: Transition) {
        if self.pending.is_none() {
            self.pending = Some((height, transition));
        }
    }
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

    #[test]
    fn transitions_carry_the_reported_duration() {
        assert_eq!(ios_transition(0.25), Transition::new(250, IOS_KEYBOARD_EASING));
        assert_eq!(ios_transition(-1.0).duration_ms, 0);
        assert_eq!(ios_transition(f64::NAN).duration_ms, 0);
        assert_eq!(android_transition(285), Transition::new(285, ANDROID_IME_EASING));
        assert_eq!(android_transition(-5).duration_ms, 0);
    }

    #[test]
    fn regression_a_close_reported_while_busy_is_not_lost() {
        // The open lands, then the close arrives while the shell is
        // borrowed: the mailbox keeps it for the next frame.
        let mut mailbox = KeyboardMailbox::default();
        mailbox.post(336.0, ios_transition(0.25));
        assert_eq!(mailbox.take().map(|(h, _)| h), Some(336.0));
        mailbox.post(0.0, ios_transition(0.25));
        assert_eq!(mailbox.take().map(|(h, _)| h), Some(0.0));
        assert!(mailbox.take().is_none());
    }

    #[test]
    fn a_restored_report_never_replaces_a_newer_one() {
        let mut mailbox = KeyboardMailbox::default();
        mailbox.post(336.0, ios_transition(0.25));
        let (h, t) = mailbox.take().unwrap();
        // The engine was busy; meanwhile the keyboard closed.
        mailbox.post(0.0, ios_transition(0.25));
        mailbox.restore(h, t);
        assert_eq!(mailbox.take().map(|(h, _)| h), Some(0.0));
        mailbox.restore(h, t);
        assert_eq!(mailbox.take().map(|(h, _)| h), Some(336.0));
    }

    #[test]
    fn only_the_newest_report_is_applied() {
        let mut mailbox = KeyboardMailbox::default();
        mailbox.post(336.0, ios_transition(0.25));
        mailbox.post(0.0, ios_transition(0.0));
        assert_eq!(mailbox.take(), Some((0.0, ios_transition(0.0))));
    }
}
