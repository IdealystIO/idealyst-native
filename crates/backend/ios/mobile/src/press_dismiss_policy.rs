//! A press on a control takes focus off the text field being typed in, as
//! a click on one does on web and a tap does on Android.
//!
//! The host root's tap recognizer (`imp/callbacks.rs`,
//! `KeyboardDismissTarget`) does this for blank space, and can't for a
//! control. UIKit lets one of two recognizers tracking a touch recognize
//! unless a delegate allows both, and between two taps the deeper view's
//! wins: a pressable's or link's own recognizer always beats the root's. A
//! `UIButton` takes a tap from its ancestors' tap recognizers outright. And
//! a portal is in the window beside the host root, so the root's recognizer
//! never sees a touch in one. So the control's own action dismisses.
//!
//! Dismissing before the action rather than letting both recognizers run:
//! an action that focuses a field (a search button) must keep that focus,
//! and UIKit doesn't promise which of two actions it sends first.
//!
//! Un-gated so the tests run from any host. What reaches them on iOS (the
//! touch's view, its ancestors' tags, the recognizer's action) is in
//! `imp/callbacks.rs`. UIKit can't be made to run a real touch from a test
//! process, so that a press ends editing on a device isn't covered here.

#![cfg_attr(not(target_os = "ios"), allow(dead_code))]

/// Whether a touch dismisses the keyboard. Not on a text input, which moves
/// focus itself, and not inside a view carrying `keeps_tag`
/// (`InputOps::mark_preserves_focus`). `tags` are those of the touched view
/// and its ancestors.
pub(crate) fn dismisses(on_text_input: bool, tags: impl IntoIterator<Item = isize>, keeps_tag: isize) -> bool {
    !on_text_input && tags.into_iter().all(|tag| tag != keeps_tag)
}

/// Run a control's action, dismissing the keyboard first when the press
/// does that.
pub(crate) fn press(dismisses: bool, action: impl FnOnce()) {
    if dismisses {
        runtime_shared::dismiss_keyboard();
    }
    action();
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::{text_entry_focused, TextEntryFocus};
    use std::rc::{Rc, Weak};

    const KEEPS: isize = 7;

    fn field() -> Rc<TextEntryFocus> {
        Rc::new_cyclic(|me: &Weak<TextEntryFocus>| {
            let me = me.clone();
            TextEntryFocus::with_blur(Rc::new(move || me.upgrade().unwrap().set(false)))
        })
    }

    /// #4314: tapping the header's menu button left the keyboard up, though
    /// a tap on blank space beside it put it away.
    #[test]
    fn regression_4314_a_press_on_a_button_dismisses_the_keyboard() {
        let typing = field();
        typing.set(true);
        let mut ran = false;
        press(dismisses(false, [0, 0, 0], KEEPS), || {
            assert!(!text_entry_focused(), "dismissed before the action");
            ran = true;
        });
        assert!(ran);
    }

    #[test]
    fn a_press_that_focuses_a_field_keeps_that_focus() {
        let (typing, search) = (field(), field());
        typing.set(true);
        press(true, || search.set(true));
        assert!(search.is_focused() && !typing.is_focused());
    }

    #[test]
    fn a_text_input_and_a_focus_preserving_region_keep_the_keyboard() {
        assert!(!dismisses(true, [0], KEEPS), "the field moves focus itself");
        assert!(!dismisses(false, [0, KEEPS, 0], KEEPS), "an ancestor preserves focus");
        let typing = field();
        typing.set(true);
        press(false, || {});
        assert!(typing.is_focused());
    }
}
