//! Stable pointer ids for fingers.
//!
//! The platform names a finger by its own key: UIKit by the `UITouch`
//! object, which lives from `touchesBegan` to `touchesEnded`/
//! `touchesCancelled`; Android by the `MotionEvent` pointer id, which
//! lives from its down to its up. The engine wants
//! a [`PointerId`] that is stable for that interaction and is never
//! [`PointerId::MOUSE`] (0): a mouse id would route a finger into the
//! app-level mouse API (`runtime_shared::pointer_input`) and the hover
//! state, which fingers do not have.
//!
//! Ids are the smallest free number from 1, reused after release, so a
//! long session never grows them and a test can predict them.

use std::collections::HashMap;

use render_api::PointerId;

/// Maps a live touch's key (the `UITouch` address, the Android pointer
/// id) to its pointer id.
#[derive(Default, Debug)]
pub struct TouchIds {
    live: HashMap<usize, PointerId>,
}

impl TouchIds {
    pub fn new() -> Self {
        Self::default()
    }

    /// Id for a touch that just began. A key that is already live (UIKit
    /// re-sent a began for the same touch) keeps its id.
    pub fn begin(&mut self, key: usize) -> PointerId {
        if let Some(id) = self.live.get(&key) {
            return *id;
        }
        let mut n = 1u64;
        while self.live.values().any(|id| id.0 == n) {
            n += 1;
        }
        let id = PointerId(n);
        self.live.insert(key, id);
        id
    }

    /// Id for a moving touch. `None` for a touch this map never saw
    /// begin (it began before the shell mounted); the caller drops it.
    pub fn get(&self, key: usize) -> Option<PointerId> {
        self.live.get(&key).copied()
    }

    /// Id for a touch that ended or was cancelled, freeing it for reuse.
    pub fn end(&mut self, key: usize) -> Option<PointerId> {
        self.live.remove(&key)
    }

    /// Forget every live touch (the app went to the background, where
    /// UIKit cancels touches without always telling the view).
    pub fn clear(&mut self) -> Vec<PointerId> {
        let mut ids: Vec<PointerId> = self.live.drain().map(|(_, id)| id).collect();
        ids.sort_by_key(|id| id.0);
        ids
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finger_never_gets_the_mouse_id() {
        let mut ids = TouchIds::new();
        assert_eq!(ids.begin(0xA0), PointerId(1));
        assert_ne!(ids.begin(0xB0), PointerId::MOUSE);
    }

    #[test]
    fn ids_stay_stable_for_a_touch_and_are_reused_after_release() {
        let mut ids = TouchIds::new();
        let a = ids.begin(0xA0);
        let b = ids.begin(0xB0);
        assert_eq!((a, b), (PointerId(1), PointerId(2)));
        assert_eq!(ids.get(0xA0), Some(a));
        assert_eq!(ids.begin(0xA0), a, "a repeated began keeps its id");
        assert_eq!(ids.end(0xA0), Some(a));
        // The freed 1 is the smallest free id, so a new finger takes it.
        assert_eq!(ids.begin(0xC0), PointerId(1));
        assert_eq!(ids.get(0xB0), Some(b));
    }

    #[test]
    fn an_unknown_touch_has_no_id() {
        let mut ids = TouchIds::new();
        assert_eq!(ids.get(0xA0), None);
        assert_eq!(ids.end(0xA0), None);
    }

    #[test]
    fn clear_returns_every_live_id_in_order() {
        let mut ids = TouchIds::new();
        ids.begin(0xB0);
        ids.begin(0xA0);
        assert_eq!(ids.clear(), vec![PointerId(1), PointerId(2)]);
        assert!(ids.is_empty());
    }
}
