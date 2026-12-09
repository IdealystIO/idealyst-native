//! When the frame callback draws, and when it stops.
//!
//! A phone shell draws from the display's vsync callback (iOS
//! `CADisplayLink`, Android `Choreographer`). A frame is drawn when the
//! scene asked for one (the engine's redraw hook marked it dirty) or an
//! animation is still in flight (`Host::tick` returned true last frame).
//! After a few frames with neither, the callback stops so an idle app
//! costs no CPU or GPU; the redraw hook starts it again.
//!
//! In the background nothing is drawn: iOS terminates an app that
//! submits Metal work while backgrounded, and Android destroys the
//! surface.

/// Idle frames drawn before the link pauses. A few frames of slack
/// keeps a redraw that lands right after an animation's last tick from
/// paying a pause/resume round trip.
pub const IDLE_FRAMES_BEFORE_PAUSE: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    /// Draw this frame.
    Draw,
    /// Nothing to draw; keep the link running.
    Skip,
    /// Nothing to draw for a while; pause the link.
    Pause,
}

/// The pacing state the shell keeps between display-link ticks.
#[derive(Clone, Copy, Debug, Default)]
pub struct FramePacer {
    idle: u32,
    /// `Host::tick` reported animations in flight on the last drawn frame.
    animating: bool,
}

impl FramePacer {
    /// Decide one display-link tick. `dirty` is the redraw flag (taken,
    /// so the caller clears it); `active` is false in the background.
    pub fn tick(&mut self, active: bool, dirty: bool) -> Tick {
        if !active {
            self.idle = 0;
            return Tick::Pause;
        }
        if dirty || self.animating {
            self.idle = 0;
            return Tick::Draw;
        }
        self.idle += 1;
        if self.idle >= IDLE_FRAMES_BEFORE_PAUSE {
            self.idle = 0;
            Tick::Pause
        } else {
            Tick::Skip
        }
    }

    /// Record what the drawn frame's `Host::tick` returned.
    pub fn drew(&mut self, still_animating: bool) {
        self.animating = still_animating;
    }

    /// Back from the background: the next frame must draw whatever the
    /// surface lost.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_redraw_request_draws() {
        let mut p = FramePacer::default();
        assert_eq!(p.tick(true, true), Tick::Draw);
    }

    #[test]
    fn an_animation_keeps_drawing_without_requests() {
        let mut p = FramePacer::default();
        assert_eq!(p.tick(true, true), Tick::Draw);
        p.drew(true);
        for _ in 0..10 {
            assert_eq!(p.tick(true, false), Tick::Draw);
            p.drew(true);
        }
        p.drew(false);
        assert_eq!(p.tick(true, false), Tick::Skip);
    }

    #[test]
    fn idle_pauses_after_a_few_frames() {
        let mut p = FramePacer::default();
        for _ in 1..IDLE_FRAMES_BEFORE_PAUSE {
            assert_eq!(p.tick(true, false), Tick::Skip);
        }
        assert_eq!(p.tick(true, false), Tick::Pause);
        // A wake after the pause draws at once.
        assert_eq!(p.tick(true, true), Tick::Draw);
    }

    #[test]
    fn regression_background_never_draws_even_when_dirty() {
        let mut p = FramePacer::default();
        p.drew(true);
        assert_eq!(p.tick(false, true), Tick::Pause);
        assert_eq!(p.tick(false, false), Tick::Pause);
    }
}
