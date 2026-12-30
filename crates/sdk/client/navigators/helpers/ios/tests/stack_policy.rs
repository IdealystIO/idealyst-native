//! The stack presenter's off-device decisions. The crate is iOS-only, so the
//! file under test is compiled here for the host.

#[path = "../src/stack_policy.rs"]
mod stack_policy;

use stack_policy::{restack, starts_at_leading_edge, user_pops};

/// A holder (a view controller) is `(its screen, when it was made)`.
fn run(held: &[(&'static str, u32)], screens: &[&'static str]) -> (Vec<(&'static str, u32)>, Vec<usize>) {
    restack(held, screens, |h, s| h.0 == *s, |s| (*s, 1))
}

/// A crossing to the wide form takes the detail out of the container, and
/// one back puts it in again; the screens that stay keep their controller.
#[test]
fn restack_shows_exactly_the_given_screens() {
    let (narrow, dropped) = run(&[("list", 0)], &["list", "item"]);
    assert_eq!((narrow.clone(), dropped), (vec![("list", 0), ("item", 1)], vec![]));
    let (wide, dropped) = run(&narrow, &["list"]);
    assert_eq!((wide, dropped), (vec![("list", 0)], vec![1]));
}

/// Closing a base uncovers several levels at once.
#[test]
fn restack_can_replace_several_levels() {
    let (next, dropped) = run(&[("a", 0), ("b", 0), ("c", 0)], &["a", "d"]);
    assert_eq!((next, dropped), (vec![("a", 0), ("d", 1)], vec![1, 2]));
}

/// A restack updates what the presenter believes before UIKit is told, so
/// its own shorter stack is never taken for a swipe back.
#[test]
fn a_move_of_ours_is_no_user_pop() {
    // UIKit still shows the longer stack, or has not taken the move yet.
    assert_eq!(user_pops(2, 1, false), 0);
    assert_eq!(user_pops(1, 2, false), 0);
    // Taken.
    assert_eq!(user_pops(1, 1, true), 0);
}

#[test]
fn a_swipe_back_reports_each_level() {
    assert_eq!(user_pops(1, 2, true), 1);
    assert_eq!(user_pops(1, 3, true), 2);
}

/// Regression #4327: no swipe went back in the Simulator or in an iPad
/// window. UIKit's screen-edge recognizer ignores a touch without the
/// digitizer's edge flag, and the recognizer that takes the others was off.
/// It is on for touches that start at the leading edge, and only those: the
/// rest belong to the app's own horizontal drags.
#[test]
fn regression_4327_a_swipe_from_the_leading_edge_goes_back() {
    let width = 820.0;
    assert!(starts_at_leading_edge(0.0, width, false));
    assert!(starts_at_leading_edge(5.0, width, false));
    assert!(!starts_at_leading_edge(40.0, width, false), "a drag inside the content is the app's");
    assert!(!starts_at_leading_edge(width, width, false), "the far edge is no way back");
    // Right to left, back is a swipe from the right.
    assert!(starts_at_leading_edge(width - 5.0, width, true));
    assert!(!starts_at_leading_edge(5.0, width, true));
    // A touch outside the window belongs to nobody.
    assert!(!starts_at_leading_edge(-4.0, width, false));
}
