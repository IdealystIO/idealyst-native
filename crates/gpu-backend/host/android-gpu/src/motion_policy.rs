//! An Android `MotionEvent` as per-finger touch changes.
//!
//! One `MotionEvent` carries every finger on the screen, but only some of
//! them changed: a `DOWN` or `POINTER_DOWN` adds the finger at
//! `actionIndex`, an `UP` or `POINTER_UP` lifts the finger at
//! `actionIndex`, a `MOVE` may have moved any of them, and a `CANCEL`
//! ends them all (the system took the gesture, for example for the back
//! swipe). Positions arrive in physical px and are divided by the
//! display density, since the engine hit-tests in logical px.
//!
//! The Kotlin view passes the event's raw numbers; this module decides
//! what they mean.

/// `MotionEvent.ACTION_DOWN`: the first finger touched.
pub const ACTION_DOWN: i32 = 0;
/// `MotionEvent.ACTION_UP`: the last finger lifted.
pub const ACTION_UP: i32 = 1;
/// `MotionEvent.ACTION_MOVE`: any finger moved.
pub const ACTION_MOVE: i32 = 2;
/// `MotionEvent.ACTION_CANCEL`: the gesture was taken away.
pub const ACTION_CANCEL: i32 = 3;
/// `MotionEvent.ACTION_POINTER_DOWN`: another finger touched.
pub const ACTION_POINTER_DOWN: i32 = 5;
/// `MotionEvent.ACTION_POINTER_UP`: a finger lifted, others remain.
pub const ACTION_POINTER_UP: i32 = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Began,
    Moved,
    Ended,
    Cancelled,
}

/// One finger's change, in logical px.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TouchChange {
    pub phase: Phase,
    /// The `MotionEvent` pointer id: stable from the finger's down to
    /// its up, reused afterwards.
    pub pointer: i32,
    pub position: (f32, f32),
}

/// The changes one `MotionEvent` makes. `pointers` is every finger in
/// the event as `(pointer id, x px, y px)`, in pointer-index order.
/// Actions that are not touches (hover, scroll, outside) make none.
pub fn changes(
    action_masked: i32,
    action_index: i32,
    pointers: &[(i32, f32, f32)],
    density: f32,
) -> Vec<TouchChange> {
    let density = if density.is_finite() && density > 0.0 { density } else { 1.0 };
    let at = |&(pointer, x, y): &(i32, f32, f32), phase| TouchChange {
        phase,
        pointer,
        position: (x / density, y / density),
    };
    let indexed = |phase| {
        usize::try_from(action_index)
            .ok()
            .and_then(|i| pointers.get(i))
            .map(|p| vec![at(p, phase)])
            .unwrap_or_default()
    };
    match action_masked {
        ACTION_DOWN | ACTION_POINTER_DOWN => indexed(Phase::Began),
        ACTION_UP | ACTION_POINTER_UP => indexed(Phase::Ended),
        ACTION_MOVE => pointers.iter().map(|p| at(p, Phase::Moved)).collect(),
        ACTION_CANCEL => pointers.iter().map(|p| at(p, Phase::Cancelled)).collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_begins_and_ends_one_finger_in_logical_px() {
        let down = changes(ACTION_DOWN, 0, &[(0, 300.0, 600.0)], 3.0);
        assert_eq!(
            down,
            vec![TouchChange { phase: Phase::Began, pointer: 0, position: (100.0, 200.0) }]
        );
        let up = changes(ACTION_UP, 0, &[(0, 300.0, 600.0)], 3.0);
        assert_eq!(up[0].phase, Phase::Ended);
    }

    #[test]
    fn a_second_finger_down_names_only_that_finger() {
        let pointers = [(0, 10.0, 10.0), (1, 50.0, 50.0)];
        let c = changes(ACTION_POINTER_DOWN, 1, &pointers, 1.0);
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].phase, c[0].pointer), (Phase::Began, 1));
    }

    #[test]
    fn regression_lifting_the_first_of_two_fingers_ends_that_finger_not_the_other() {
        // Pointer ids and indices diverge: after finger 0 lifts, finger 1
        // keeps id 1 but moves to index 0. The up must name finger 0.
        let pointers = [(0, 10.0, 10.0), (1, 50.0, 50.0)];
        let c = changes(ACTION_POINTER_UP, 0, &pointers, 1.0);
        assert_eq!(c, vec![TouchChange { phase: Phase::Ended, pointer: 0, position: (10.0, 10.0) }]);
    }

    #[test]
    fn a_move_and_a_cancel_cover_every_finger() {
        let pointers = [(0, 10.0, 10.0), (3, 50.0, 50.0)];
        let moved = changes(ACTION_MOVE, 0, &pointers, 1.0);
        assert_eq!(moved.iter().map(|c| c.pointer).collect::<Vec<_>>(), vec![0, 3]);
        assert!(moved.iter().all(|c| c.phase == Phase::Moved));
        let cancelled = changes(ACTION_CANCEL, 0, &pointers, 1.0);
        assert!(cancelled.iter().all(|c| c.phase == Phase::Cancelled));
        assert_eq!(cancelled.len(), 2);
    }

    #[test]
    fn non_touch_actions_and_bad_indices_change_nothing() {
        // ACTION_HOVER_MOVE (7) is a mouse or stylus hovering.
        assert!(changes(7, 0, &[(0, 1.0, 1.0)], 1.0).is_empty());
        assert!(changes(ACTION_DOWN, 4, &[(0, 1.0, 1.0)], 1.0).is_empty());
        assert!(changes(ACTION_DOWN, -1, &[(0, 1.0, 1.0)], 1.0).is_empty());
    }

    #[test]
    fn a_bad_density_does_not_scale() {
        let c = changes(ACTION_DOWN, 0, &[(0, 42.0, 7.0)], 0.0);
        assert_eq!(c[0].position, (42.0, 7.0));
    }
}
