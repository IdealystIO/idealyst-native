//! Whether a tap takes focus off the field being typed in, decided without
//! JNI so its tests run on any host.
//!
//! A tap on blank space puts the soft keyboard away; a tap on a control keeps
//! it, as in a native iOS app. An app that wants it gone on a press calls
//! `dismiss_keyboard()`. Android gives no touch to "blank space", so
//! `RustKeyboardDismiss.kt` watches the window's touches and asks here, over
//! the walk `RustHitSlop.kt` makes, whether the view Android hands the press
//! to is a control, or is inside a view that acts as one
//! (`keeps_keyboard`). Text inputs, `preserves_focus` regions and a styled text's
//! link runs are geometric checks and stay in Kotlin.

use crate::hit_slop_policy::{hit_from_walk, ViewFacts, WalkEntry};

/// Whether the press goes to a control: a view with a press action
/// (`button`, `pressable`, `link`, a toggle, a navigation bar's button), a
/// slider, or anything inside a `keeps_keyboard` view. Not a surface
/// pressable ([`ViewFacts::SURFACE`]), which only swallows taps, nor a view
/// that just watches touches (`on_touch`).
pub(crate) fn tap_presses_control(walk: &[WalkEntry]) -> bool {
    // A `keeps_keyboard` view counts as taking the press even with no
    // handler of its own, so the hit test finds it, and what covers it
    // still shadows it. Only for this question: hit slop is unchanged.
    let walk: Vec<WalkEntry> = walk
        .iter()
        .map(|e| {
            let mut e = *e;
            if e.facts.0 & ViewFacts::KEEPS_KEYBOARD != 0 {
                e.facts.0 |= ViewFacts::TOUCH_LISTENER;
            }
            e
        })
        .collect();
    let Some(at) = hit_from_walk(&walk)
        .and_then(|hit| hit.owner)
        .and_then(|owner| walk.iter().position(|e| e.node == owner))
    else {
        return false;
    };
    let owner = walk[at].facts.0;
    if owner & (ViewFacts::PRESS_ACTION | ViewFacts::SLIDER) != 0 && owner & ViewFacts::SURFACE == 0 {
        return true;
    }
    // The owner, then its ancestors: the nearest earlier entry at each
    // smaller depth of this preorder walk.
    let mut depth = walk[at].depth + 1;
    walk[..=at].iter().rev().any(|e| {
        if e.depth >= depth {
            return false;
        }
        depth = e.depth;
        e.facts.0 & ViewFacts::KEEPS_KEYBOARD != 0
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pointer_events_policy::ExplicitPointerEvents;

    const BUTTON: u32 = ViewFacts::CLICKABLE | ViewFacts::PRESS_ACTION;

    fn entry(node: i32, depth: i32, facts: u32) -> WalkEntry {
        WalkEntry { node, depth, facts: ViewFacts(facts), pointer_events: ExplicitPointerEvents::Unset }
    }

    /// #4314: every tap outside a field put the keyboard away, on a button,
    /// pressable or link too.
    #[test]
    fn regression_4314_a_tap_on_a_control_keeps_the_keyboard() {
        // Root, page, a button.
        assert!(tap_presses_control(&[entry(0, 0, 0), entry(1, 1, 0), entry(2, 2, BUTTON)]));
        // A pressable row, tapped on the label inside it.
        assert!(tap_presses_control(&[entry(0, 0, 0), entry(1, 1, BUTTON), entry(2, 2, 0)]));
        assert!(tap_presses_control(&[entry(0, 0, 0), entry(1, 1, ViewFacts::SLIDER)]));
    }

    #[test]
    fn regression_4314_a_tap_on_blank_space_still_dismisses() {
        assert!(!tap_presses_control(&[entry(0, 0, 0), entry(1, 1, 0)]));
        // A view that only watches touches, and a selectable text (clickable,
        // no press action).
        assert!(!tap_presses_control(&[entry(0, 0, 0), entry(1, 1, ViewFacts::TOUCH_LISTENER)]));
        assert!(!tap_presses_control(&[entry(0, 0, 0), entry(1, 1, ViewFacts::CLICKABLE)]));
    }

    /// A modal's card is a pressable that swallows taps, so its blank space
    /// reads as blank; a button on it is still a control.
    #[test]
    fn a_surface_pressable_is_blank_space_and_its_controls_are_not() {
        let surface = BUTTON | ViewFacts::SURFACE;
        assert!(!tap_presses_control(&[entry(0, 0, 0), entry(1, 1, surface), entry(2, 2, 0)]));
        assert!(tap_presses_control(&[entry(0, 0, 0), entry(1, 1, surface), entry(2, 2, BUTTON)]));
    }

    /// #4319: a row whose label toggles a checkbox only watches touches, and
    /// is a control all the same.
    #[test]
    fn regression_4319_a_keeps_keyboard_view_keeps_the_keyboard() {
        let row = ViewFacts::TOUCH_LISTENER | ViewFacts::KEEPS_KEYBOARD;
        // The row, tapped on its label.
        assert!(tap_presses_control(&[entry(0, 0, 0), entry(1, 1, row), entry(2, 2, 0)]));
        // A marked view with no handler, and a child that takes the press.
        let marked = ViewFacts::KEEPS_KEYBOARD;
        assert!(tap_presses_control(&[entry(0, 0, 0), entry(1, 1, marked), entry(2, 2, 0)]));
        assert!(tap_presses_control(&[entry(0, 0, 0), entry(1, 1, marked), entry(2, 2, ViewFacts::CLICKABLE)]));
        // A marked sibling of the pressed view does not count.
        let walk = [entry(0, 0, 0), entry(1, 1, ViewFacts::TOUCH_LISTENER), entry(2, 1, marked)];
        assert!(!tap_presses_control(&walk));
    }

    /// A marked row under a modal's card is not what the tap is on.
    #[test]
    fn a_keeps_keyboard_view_covered_by_a_surface_does_not_count() {
        let surface = BUTTON | ViewFacts::SURFACE;
        let walk = [entry(0, 0, 0), entry(1, 1, surface), entry(2, 1, ViewFacts::KEEPS_KEYBOARD)];
        assert!(!tap_presses_control(&walk));
    }

    /// The view on top takes the press, so a button hidden under a modal's
    /// card doesn't keep the keyboard.
    #[test]
    fn a_control_covered_by_a_surface_does_not_count() {
        let walk = [entry(0, 0, 0), entry(1, 1, BUTTON | ViewFacts::SURFACE), entry(2, 1, BUTTON)];
        assert!(!tap_presses_control(&walk));
    }

    const HIT_SLOP: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustHitSlop.kt");

    #[test]
    fn the_kotlin_side_reports_a_keeps_keyboard_view() {
        for code in ["fun markKeepsKeyboard(", "getTag(TAG_KEEPS_KEYBOARD) != null) f = f or KEEPS_KEYBOARD"] {
            assert!(HIT_SLOP.contains(code), "RustHitSlop.kt lacks {code}");
        }
    }

    const DISMISS: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustKeyboardDismiss.kt");

    /// No JVM harness runs on the host: pin the Kotlin half's calls.
    #[test]
    fn the_kotlin_side_asks_before_it_arms() {
        for call in ["RustHitSlop.walkAt(window, event.x, event.y)", "nativeTapPressesControl", "hasLinkAt("] {
            assert!(DISMISS.contains(call), "RustKeyboardDismiss.kt lacks {call}");
        }
    }
}
