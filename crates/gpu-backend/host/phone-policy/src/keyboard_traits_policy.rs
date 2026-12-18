//! Keeping the system keyboard's look (its layout, return key and mask)
//! in step with the focused field.
//!
//! Both platforms read a text editor's traits only when its keyboard comes
//! up: iOS asks the first responder for `keyboardType`, `returnKeyType`… as
//! it becomes first responder or on `reloadInputViews`; Android builds the
//! `EditorInfo` in `onCreateInputConnection`, on `restartInput`. A phone
//! shell's one view stands in for every field, so it must hand the
//! platform new traits, and restart the keyboard, whenever the focused
//! field's differ from those it last handed over: focus moving to a field
//! with another keyboard (a `Show`, which already starts a fresh session),
//! or a live kind or return key changing while the keyboard is up (no focus
//! change, so the shell compares every frame).
//!
//! `T` is the engine's description of the keyboard
//! (`render_wgpu::SoftKeyboard`); generic so this crate needs no engine.

use crate::ime_raise_policy::KeyboardAction;

/// What the shell does with the keyboard's traits this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraitsAction<T> {
    /// They are what the platform has.
    None,
    /// Hand these over before acting on this frame's [`KeyboardAction::Show`]:
    /// the show starts the session that reads them.
    Apply(T),
    /// Hand these over and restart the keyboard that is up, so it reads
    /// them (iOS `reloadInputViews`, Android `restartInput`).
    Restart(T),
}

/// The traits last handed to the platform (`None`: none since the
/// keyboard went away).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyboardTraitsSync<T> {
    applied: Option<T>,
}

impl<T> Default for KeyboardTraitsSync<T> {
    fn default() -> Self {
        Self { applied: None }
    }
}

impl<T: Clone + PartialEq> KeyboardTraitsSync<T> {
    /// This frame's traits action, from the focused field's keyboard
    /// (`None` when nothing wants one) and this frame's [`KeyboardAction`]
    /// (`ImeRaise::sync`).
    pub fn sync(&mut self, wanted: Option<T>, action: KeyboardAction) -> TraitsAction<T> {
        let Some(wanted) = wanted else {
            self.applied = None;
            return TraitsAction::None;
        };
        if action == KeyboardAction::Show {
            self.applied = Some(wanted.clone());
            return TraitsAction::Apply(wanted);
        }
        if self.applied.as_ref() == Some(&wanted) {
            return TraitsAction::None;
        }
        self.applied = Some(wanted.clone());
        TraitsAction::Restart(wanted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_show_hands_over_the_new_fields_traits() {
        let mut t = KeyboardTraitsSync::default();
        assert_eq!(t.sync(None, KeyboardAction::None), TraitsAction::None);
        assert_eq!(t.sync(Some("email"), KeyboardAction::Show), TraitsAction::Apply("email"));
        assert_eq!(t.sync(Some("email"), KeyboardAction::None), TraitsAction::None, "unchanged");
        assert_eq!(t.sync(Some("email"), KeyboardAction::Raise), TraitsAction::None, "a raise keeps them");
        // Focus moves to another field: ImeRaise says Show.
        assert_eq!(t.sync(Some("number"), KeyboardAction::Show), TraitsAction::Apply("number"));
    }

    /// A live kind (or return key) changing while the field keeps focus
    /// comes with no Show; the keyboard that is up must restart to show it.
    #[test]
    fn a_live_change_mid_edit_restarts_the_keyboard() {
        let mut t = KeyboardTraitsSync::default();
        t.sync(Some("text"), KeyboardAction::Show);
        assert_eq!(t.sync(Some("number"), KeyboardAction::None), TraitsAction::Restart("number"));
        assert_eq!(t.sync(Some("number"), KeyboardAction::None), TraitsAction::None, "once");
    }

    /// The keyboard going away forgets the traits, so the next field is
    /// handed its own even when they match the last field's.
    #[test]
    fn hiding_forgets_the_traits() {
        let mut t = KeyboardTraitsSync::default();
        t.sync(Some("email"), KeyboardAction::Show);
        assert_eq!(t.sync(None, KeyboardAction::Hide), TraitsAction::None);
        assert_eq!(t.sync(Some("email"), KeyboardAction::Show), TraitsAction::Apply("email"));
    }
}
