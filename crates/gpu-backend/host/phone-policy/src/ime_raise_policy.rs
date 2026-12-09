//! When a phone shell raises or lowers the system keyboard.
//!
//! The keyboard follows input focus: it comes up when a text input gains
//! focus, starts over for another input that takes it, and goes down when
//! none has it. The shell reconciles every frame, so a focus set from code
//! or by the Robot (which no touch announces) raises it too. Focus alone misses one case:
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
    /// An input gained focus, or focus moved to another input: start a
    /// fresh edit session (the new input's keyboard type and text) and
    /// bring the keyboard up.
    Show,
    /// The focused input was pressed: bring the keyboard up if the user
    /// closed it, keeping the edit session (Android's in-progress
    /// composition survives).
    Raise,
    /// No input has focus: put the keyboard away.
    Hide,
}

/// The input that had focus at the last sync (`K` identifies an input,
/// such as its layout node), and the press count seen then.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImeRaise<K> {
    focused: Option<K>,
    seen_presses: u64,
}

impl<K> Default for ImeRaise<K> {
    fn default() -> Self {
        Self { focused: None, seen_presses: 0 }
    }
}

impl<K: PartialEq> ImeRaise<K> {
    /// This frame's action, from the text input that has focus (`None`
    /// when none has, or the app is off screen) and the engine's current
    /// press count.
    pub fn sync(&mut self, focused: Option<K>, press_count: u64) -> KeyboardAction {
        let pressed = press_count != self.seen_presses;
        self.seen_presses = press_count;
        let was = std::mem::replace(&mut self.focused, focused);
        match (was, &self.focused) {
            (None, None) => KeyboardAction::None,
            (Some(_), None) => KeyboardAction::Hide,
            (Some(a), Some(b)) if a == *b => {
                if pressed {
                    KeyboardAction::Raise
                } else {
                    KeyboardAction::None
                }
            }
            (_, Some(_)) => KeyboardAction::Show,
        }
    }

    /// Whether the shell has the keyboard asked for (an input had focus at
    /// the last sync): what it puts away when the app stops.
    pub fn wanted(&self) -> bool {
        self.focused.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Option<u32> = Some(1);
    const B: Option<u32> = Some(2);

    #[test]
    fn follows_focus() {
        let mut k = ImeRaise::default();
        assert_eq!(k.sync(None, 0), KeyboardAction::None);
        assert_eq!(k.sync(A, 1), KeyboardAction::Show);
        assert!(k.wanted());
        assert_eq!(k.sync(A, 1), KeyboardAction::None);
        assert_eq!(k.sync(None, 1), KeyboardAction::Hide);
        assert_eq!(k.sync(None, 1), KeyboardAction::None);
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
        assert_eq!(k.sync(A, 1), KeyboardAction::Show);
        // The user presses Back: the IME closes, the input keeps focus.
        assert_eq!(k.sync(A, 1), KeyboardAction::None, "no press, no raise");
        assert_eq!(k.sync(A, 1), KeyboardAction::None);
        assert_eq!(k.sync(A, 2), KeyboardAction::Raise, "a press on the focused input raises");
        assert_eq!(k.sync(A, 2), KeyboardAction::None, "once per press");
    }

    /// Bug (#940): focus set from code or by the Robot comes with no
    /// press, and the shells reconciled the keyboard only after a touch,
    /// so the keyboard stayed down. Reconciled every frame, the policy
    /// shows it for focus gained without a press, and puts it away for a
    /// blur without one.
    #[test]
    fn regression_programmatic_focus_shows_the_keyboard() {
        let mut k = ImeRaise::default();
        assert_eq!(k.sync(None, 0), KeyboardAction::None, "an idle frame");
        assert_eq!(k.sync(A, 0), KeyboardAction::Show, "focus() with no press");
        assert_eq!(k.sync(A, 0), KeyboardAction::None, "later frames leave it");
        assert_eq!(k.sync(None, 0), KeyboardAction::Hide, "blur() with no press");
    }

    /// Focus moving to another input, by a press or from code, starts a
    /// new edit session for it: the new input's keyboard type and text.
    #[test]
    fn focus_moving_between_inputs_shows_for_the_new_one() {
        let mut k = ImeRaise::default();
        k.sync(A, 1);
        assert_eq!(k.sync(B, 2), KeyboardAction::Show, "by a press");
        assert_eq!(k.sync(A, 2), KeyboardAction::Show, "from code");
    }

    #[test]
    fn a_press_that_moves_focus_away_hides() {
        let mut k = ImeRaise::default();
        k.sync(A, 1);
        assert_eq!(k.sync(None, 2), KeyboardAction::Hide);
    }

    /// Going to the background reads as losing focus (the shell passes
    /// `None` while off screen), and returning shows the keyboard again.
    #[test]
    fn background_and_return() {
        let mut k = ImeRaise::default();
        k.sync(A, 1);
        assert_eq!(k.sync(None, 1), KeyboardAction::Hide);
        assert_eq!(k.sync(A, 1), KeyboardAction::Show);
    }
}
