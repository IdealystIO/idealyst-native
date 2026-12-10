//! The `accessibilityValue` string a view's state flags announce, shared by
//! UIKit and AppKit.
//!
//! Neither toolkit has a first-class attribute for a checkbox's tri-state,
//! a disclosure's expanded state or a toggle button's on state, so each rides
//! in the value VoiceOver reads after the label ("Subscribe, 1", "Details,
//! expanded", "Bold, on"): the closest parity with web's `aria-checked`,
//! `aria-expanded` and `aria-pressed`. Pure, so it is tested on any host.

use runtime_shared::accessibility::{AccessibilityProps, AccessibilityTraits, CheckedState};

/// The value string for `props`' state, or `None` to clear it. A checked
/// state wins, then expanded / collapsed, then pressed / unpressed.
pub fn accessibility_value(props: &AccessibilityProps) -> Option<&'static str> {
    let traits = props.traits;
    match props.checked_state() {
        Some(CheckedState::Mixed) => Some("mixed"),
        Some(CheckedState::Checked) => Some("1"),
        Some(CheckedState::Unchecked) => Some("0"),
        None if traits.contains(AccessibilityTraits::EXPANDED) => Some("expanded"),
        None if traits.contains(AccessibilityTraits::COLLAPSED) => Some("collapsed"),
        None if traits.contains(AccessibilityTraits::PRESSED) => Some("on"),
        None if traits.contains(AccessibilityTraits::UNPRESSED) => Some("off"),
        None => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::accessibility::Role;

    fn value_of(traits: AccessibilityTraits) -> Option<&'static str> {
        accessibility_value(&AccessibilityProps { traits, ..Default::default() })
    }

    #[test]
    fn value_reflects_state_traits() {
        assert_eq!(value_of(AccessibilityTraits::CHECKED), Some("1"));
        assert_eq!(value_of(AccessibilityTraits::EXPANDED), Some("expanded"));
        assert_eq!(value_of(AccessibilityTraits::COLLAPSED), Some("collapsed"));
        assert_eq!(value_of(AccessibilityTraits::empty()), None);
        assert_eq!(value_of(AccessibilityTraits::MIXED | AccessibilityTraits::CHECKED), Some("mixed"), "MIXED wins");
    }

    /// #2788: a toggle button reports off as well as on.
    #[test]
    fn regression_toggle_button_says_on_and_off() {
        assert_eq!(value_of(AccessibilityTraits::PRESSED), Some("on"));
        assert_eq!(value_of(AccessibilityTraits::UNPRESSED), Some("off"));
    }

    #[test]
    fn value_says_unchecked_for_an_authored_checkable_role() {
        let unchecked = |role| AccessibilityProps { role: Some(role), ..Default::default() };
        assert_eq!(accessibility_value(&unchecked(Role::Checkbox)), Some("0"));
        assert_eq!(accessibility_value(&unchecked(Role::RadioButton)), Some("0"));
        assert_eq!(accessibility_value(&unchecked(Role::Button)), None);
    }
}
