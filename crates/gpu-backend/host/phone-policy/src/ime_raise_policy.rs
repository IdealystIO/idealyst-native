//! When a phone shell raises or lowers the system keyboard.
//!
//! The keyboard follows input focus: it comes up when a text input gains
//! focus and goes down when none has it. Focus alone misses one case:
//! the user can close the keyboard while the input keeps its focus
//! (Android's Back; the iPad's hide key, which resigns the shell's view
//! as first responder), and a tap on that input must bring it back. Focus
//! does not change, so the shell watches the engine's
//! `Host::input_press_count`, which grows on every press that lands on a
//! text input, and asks for the keyboard again on each one while an input
//! has focus.
//!
//! The shell does not need to know whether the system closed the
//! keyboard: asking for one that is already up is a no-op on both
//! platforms, so every press asks. Tracking "the keyboard is up" from the
//! keyboard's height would misread a hardware keyboard (height 0 while
//! the input is live) as closed.

/// What the shell does to the system keyboard this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardAction {
    /// Leave it as it is.
    None,
    /// An input gained focus: start a fresh edit session and bring the
    /// keyboard up.
    Show,
    /// The focused input was pressed: bring the keyboard up if the user
    /// closed it, keeping the edit session (Android's in-progress
    /// composition survives).
    Raise,
    /// No input has focus: put the keyboard away.
    Hide,
}

/// Whether an input had focus at the last sync, and the press count seen
/// then.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImeRaise {
    focused: bool,
    seen_presses: u64,
}

impl ImeRaise {
    /// This frame's action, from whether a text input has focus (and the
    /// app is on screen) and the engine's current press count.
    pub fn sync(&mut self, focused: bool, press_count: u64) -> KeyboardAction {
        let pressed = press_count != self.seen_presses;
        self.seen_presses = press_count;
        let was_focused = std::mem::replace(&mut self.focused, focused);
        match (was_focused, focused) {
            (false, true) => KeyboardAction::Show,
            (true, true) if pressed => KeyboardAction::Raise,
            (true, false) => KeyboardAction::Hide,
            _ => KeyboardAction::None,
        }
    }

    /// Whether the shell has the keyboard asked for (an input had focus at
    /// the last sync): what it puts away when the app stops.
    pub fn wanted(&self) -> bool {
        self.focused
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_focus() {
        let mut k = ImeRaise::default();
        assert_eq!(k.sync(false, 0), KeyboardAction::None);
        assert_eq!(k.sync(true, 1), KeyboardAction::Show);
        assert!(k.wanted());
        assert_eq!(k.sync(true, 1), KeyboardAction::None);
        assert_eq!(k.sync(false, 1), KeyboardAction::Hide);
        assert_eq!(k.sync(false, 1), KeyboardAction::None);
        assert!(!k.wanted());
    }

    /// The bug the press count fixes: the user closed the keyboard (Back)
    /// and the input kept focus, so nothing the shell could see changed
    /// and a tap on the input left the keyboard down. A press on the
    /// focused input now raises it, and frames without a press do not
    /// (re-raising unprompted would fight the user's Back).
    #[test]
    fn regression_press_on_focused_input_reraises_after_user_closes_keyboard() {
        let mut k = ImeRaise::default();
        assert_eq!(k.sync(true, 1), KeyboardAction::Show);
        // The user presses Back: the IME closes, the input keeps focus.
        assert_eq!(k.sync(true, 1), KeyboardAction::None, "no press, no raise");
        assert_eq!(k.sync(true, 1), KeyboardAction::None);
        assert_eq!(k.sync(true, 2), KeyboardAction::Raise, "a press on the focused input raises");
        assert_eq!(k.sync(true, 2), KeyboardAction::None, "once per press");
    }

    /// A press that moves focus to another input keeps the keyboard
    /// wanted: the shell raises it, and the engine's edits go to whichever
    /// input has focus.
    #[test]
    fn a_press_that_moves_focus_between_inputs_raises() {
        let mut k = ImeRaise::default();
        k.sync(true, 1);
        assert_eq!(k.sync(true, 2), KeyboardAction::Raise);
    }

    #[test]
    fn a_press_that_moves_focus_away_hides() {
        let mut k = ImeRaise::default();
        k.sync(true, 1);
        assert_eq!(k.sync(false, 2), KeyboardAction::Hide);
    }

    /// Going to the background reads as losing focus (the shell passes
    /// `focused && on screen`), and returning shows the keyboard again.
    #[test]
    fn background_and_return() {
        let mut k = ImeRaise::default();
        k.sync(true, 1);
        assert_eq!(k.sync(false, 1), KeyboardAction::Hide);
        assert_eq!(k.sync(true, 1), KeyboardAction::Show);
    }
}
