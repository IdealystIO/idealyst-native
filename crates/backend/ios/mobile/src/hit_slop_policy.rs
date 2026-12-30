//! Hit slop on iOS: the decisions that need no UIKit, so their tests run on
//! any host. The UIKit half (`imp/hit_slop.rs`) reads plain facts off the
//! views, asks these functions, and hands the answers to
//! `runtime_shared::touch::hit_slop::resolve`, which owns the rules about
//! which view a press goes to.
//!
//! ## What lives here
//!
//! - **Which events use slop.** Only a primary press from a finger, pen or
//!   mouse. UIKit calls `hitTest:withEvent:` for hovers, pointer regions,
//!   accessibility and the robot too, some of them with a nil event; those
//!   see the view's box alone. A nil event can't be told from a press, so it
//!   is treated as not one.
//! - **Press owners.** A view takes a press when it is a `UIControl` (a
//!   disabled one still takes it and stays inert, as UIKit's own hit test
//!   returns it), a `UITextView`, a framework view with a touch handler, an
//!   activate action or focusability, or any view with an enabled tap
//!   recognizer. A slider is an owner (its box keeps its press) but never
//!   gets slop. Scrollers other than text views get none either.
//! - **The registry** of views whose style asks for slop: filled by
//!   `apply_style`, emptied when the style stops asking and when the view is
//!   torn down. It holds a weak handle, so it never keeps a view alive, and
//!   a handle that no longer resolves (a freed view, its address reused) is
//!   dropped when read.
//! - **The re-entrancy flag**, with a guard that clears it on every exit.
//! - **Clipping**: which views clip their descendants' slop.

use std::cell::Cell;
use std::collections::HashMap;

use runtime_shared::touch::hit_slop::HitSlop;

/// `UIEventTypeTouches`: the event type of a press from a finger, a pen or
/// a pointer button. Hover (11), scroll (10), presses (3) and the rest are
/// not presses.
pub(crate) const EVENT_TYPE_TOUCHES: isize = 0;

/// `UIEventButtonMaskPrimary`.
const BUTTON_MASK_PRIMARY: isize = 1;

/// Whether a hit test for `event_type` (`None`: a nil event) with
/// `button_mask` may use slop. A mask of 0 is a finger or pen; a mouse
/// button must include the primary one, so a secondary click uses the box.
pub(crate) fn event_allows_slop(event_type: Option<isize>, button_mask: isize) -> bool {
    event_type == Some(EVENT_TYPE_TOUCHES)
        && (button_mask == 0 || button_mask & BUTTON_MASK_PRIMARY != 0)
}

/// Whether the outermost framework hit test should run slop resolution:
/// not inside another one, something registered, and a press event.
pub(crate) fn should_resolve(nested: bool, registry_empty: bool, event_is_press: bool) -> bool {
    !nested && !registry_empty && event_is_press
}

/// What the backend reads off one view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ViewFacts {
    /// A `UIControl`: button, switch, text field, slider.
    pub control: bool,
    pub slider: bool,
    pub text_view: bool,
    /// Any `UIScrollView`, a text view included.
    pub scroll_view: bool,
    /// A framework view with an `on_touch` handler, an activate action or
    /// focusability.
    pub touch_view_takes_press: bool,
    /// A tap recognizer that is enabled.
    pub enabled_tap_recognizer: bool,
}

/// Whether a view acts on a press, so an ordinary hit test landing on it or
/// below it belongs to it.
pub(crate) fn is_press_owner(f: ViewFacts) -> bool {
    f.control || f.text_view || f.touch_view_takes_press || f.enabled_tap_recognizer
}

/// Whether a view's tap area may reach past its box: an owner, but not a
/// slider and not a scroller (a text view is the one scroller that takes a
/// press).
pub(crate) fn takes_slop(f: ViewFacts) -> bool {
    is_press_owner(f) && !f.slider && !(f.scroll_view && !f.text_view)
}

/// The nearest owner along a walk from the hit view up to the layer's root
/// (both included), each step as `(key, facts)`.
pub(crate) fn nearest_owner<K>(chain: impl IntoIterator<Item = (K, ViewFacts)>) -> Option<K> {
    chain.into_iter().find(|(_, f)| is_press_owner(*f)).map(|(k, _)| k)
}

/// Whether a view cuts off its descendants' slop: it clips its content or
/// is a scroller (its viewport). A reactive anchor is a transparent
/// grouping node and never clips.
pub(crate) fn view_clips(clips_to_bounds: bool, is_scroll_view: bool, is_anchor: bool) -> bool {
    !is_anchor && (clips_to_bounds || is_scroll_view)
}

/// A view's slop ends at a clipping ancestor: it is clipped when that
/// ancestor clips and the point lies outside the ancestor's bounds.
pub(crate) fn clipped_by(ancestor_clips: bool, point_inside_ancestor: bool) -> bool {
    ancestor_clips && !point_inside_ancestor
}

/// What a registry write did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TableChange {
    Added,
    Updated,
    Removed,
    Unchanged,
}

/// Views whose style asks for slop, keyed by the view's address, with a
/// handle `V` that doesn't keep the view alive.
pub(crate) struct SlopTable<V> {
    entries: HashMap<usize, (V, HitSlop)>,
}

impl<V> SlopTable<V> {
    pub(crate) fn new() -> Self {
        Self { entries: HashMap::new() }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Record what the style of the view at `key` asks for. `is_same` says
    /// whether an existing handle is still this very view: after a view is
    /// freed its address can be reused by another, whose entry must start
    /// over. `make` builds the handle for a new entry.
    pub(crate) fn set(
        &mut self,
        key: usize,
        slop: Option<HitSlop>,
        is_same: impl FnOnce(&V) -> bool,
        make: impl FnOnce() -> V,
    ) -> TableChange {
        let Some(slop) = slop else {
            return if self.entries.remove(&key).is_some() {
                TableChange::Removed
            } else {
                TableChange::Unchanged
            };
        };
        match self.entries.get_mut(&key) {
            Some((handle, current)) if is_same(handle) => {
                if *current == slop {
                    TableChange::Unchanged
                } else {
                    *current = slop;
                    TableChange::Updated
                }
            }
            Some(entry) => {
                *entry = (make(), slop);
                TableChange::Updated
            }
            None => {
                self.entries.insert(key, (make(), slop));
                TableChange::Added
            }
        }
    }

    /// Drop the entry of a view being torn down.
    pub(crate) fn forget(&mut self, key: usize) -> bool {
        self.entries.remove(&key).is_some()
    }

    /// The live entries, as `upgrade` resolves their handles. An entry
    /// whose handle no longer resolves is dropped.
    pub(crate) fn live<R>(&mut self, upgrade: impl Fn(&V) -> Option<R>) -> Vec<(usize, R, HitSlop)> {
        let mut out = Vec::with_capacity(self.entries.len());
        self.entries.retain(|key, (handle, slop)| match upgrade(handle) {
            Some(r) => {
                out.push((*key, r, *slop));
                true
            }
            None => false,
        });
        out
    }
}

/// The flag that keeps only the outermost framework hit test resolving
/// slop. The resolution itself runs ordinary hit tests, which reach the
/// same overrides again.
pub(crate) struct Reentry {
    entered: Cell<bool>,
}

impl Reentry {
    pub(crate) const fn new() -> Self {
        Self { entered: Cell::new(false) }
    }

    /// Whether a call is already running.
    pub(crate) fn is_set(&self) -> bool {
        self.entered.get()
    }

    /// Mark a call as running; `None` when one already is. The flag clears
    /// when the guard drops, however the call exits.
    pub(crate) fn enter(&self) -> Option<ReentryGuard<'_>> {
        if self.entered.replace(true) {
            None
        } else {
            Some(ReentryGuard { flag: &self.entered })
        }
    }
}

pub(crate) struct ReentryGuard<'a> {
    flag: &'a Cell<bool>,
}

impl Drop for ReentryGuard<'_> {
    fn drop(&mut self) {
        self.flag.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::{Rc, Weak};

    fn slop(all: f32) -> HitSlop {
        HitSlop { top: all, right: all, bottom: all, left: all, min_size: 0.0 }
    }

    fn facts() -> ViewFacts {
        ViewFacts::default()
    }

    #[test]
    fn only_a_primary_press_event_uses_slop() {
        assert!(event_allows_slop(Some(0), 0), "a finger or pen");
        assert!(event_allows_slop(Some(0), 1), "a primary mouse button");
        assert!(event_allows_slop(Some(0), 3), "primary with another button");
        assert!(!event_allows_slop(Some(0), 2), "a secondary click uses the box");
        assert!(!event_allows_slop(Some(11), 0), "hover");
        assert!(!event_allows_slop(Some(10), 0), "scroll");
        assert!(!event_allows_slop(Some(3), 0), "a hardware key press");
        assert!(!event_allows_slop(None, 0), "a nil event is not known to be a press");
    }

    #[test]
    fn only_the_outermost_call_resolves() {
        assert!(should_resolve(false, false, true));
        assert!(!should_resolve(true, false, true), "nested inside a resolution");
        assert!(!should_resolve(false, true, true), "nothing registered");
        assert!(!should_resolve(false, false, false), "not a press");
    }

    #[test]
    fn press_owners_by_kind() {
        assert!(!is_press_owner(facts()), "a plain view");
        assert!(is_press_owner(ViewFacts { control: true, ..facts() }), "button, switch, field");
        assert!(is_press_owner(ViewFacts { text_view: true, scroll_view: true, ..facts() }));
        assert!(is_press_owner(ViewFacts { touch_view_takes_press: true, ..facts() }));
        assert!(is_press_owner(ViewFacts { enabled_tap_recognizer: true, ..facts() }), "a link");
        assert!(!is_press_owner(ViewFacts { scroll_view: true, ..facts() }), "a plain scroller");
    }

    #[test]
    fn a_slider_keeps_its_press_but_gets_no_slop() {
        let slider = ViewFacts { control: true, slider: true, ..facts() };
        assert!(is_press_owner(slider), "its box keeps its press from a neighbour's slop");
        assert!(!takes_slop(slider));
    }

    #[test]
    fn scrollers_get_no_slop_but_a_text_view_does() {
        let scroller = ViewFacts { scroll_view: true, enabled_tap_recognizer: true, ..facts() };
        assert!(!takes_slop(scroller));
        let text = ViewFacts { scroll_view: true, text_view: true, ..facts() };
        assert!(takes_slop(text));
        assert!(takes_slop(ViewFacts { control: true, ..facts() }));
        assert!(!takes_slop(facts()), "a view that owns no press");
    }

    #[test]
    fn the_nearest_owner_is_the_first_on_the_walk_up() {
        let plain = facts();
        let owner = ViewFacts { control: true, ..facts() };
        assert_eq!(nearest_owner([(1, plain), (2, owner), (3, owner)]), Some(2));
        assert_eq!(nearest_owner([(1, plain), (2, plain)]), None);
        assert_eq!(nearest_owner(Vec::<(u8, ViewFacts)>::new()), None);
    }

    #[test]
    fn clipping_by_class_and_point() {
        assert!(view_clips(true, false, false));
        assert!(view_clips(false, true, false), "a scroller clips to its viewport");
        assert!(!view_clips(false, false, false));
        assert!(!view_clips(true, true, true), "an anchor never clips");
        assert!(clipped_by(true, false));
        assert!(!clipped_by(true, true));
        assert!(!clipped_by(false, false), "a plain ancestor does not stop slop");
    }

    /// The handle in these tests: alive while its `Rc` is.
    fn handle(owner: &Rc<u32>) -> Weak<u32> {
        Rc::downgrade(owner)
    }

    fn same(owner: &Rc<u32>) -> impl FnOnce(&Weak<u32>) -> bool + '_ {
        move |w| w.upgrade().is_some_and(|o| Rc::ptr_eq(&o, owner))
    }

    #[test]
    fn a_style_that_asks_for_slop_is_added_then_updated() {
        let mut t = SlopTable::new();
        let v = Rc::new(1);
        assert_eq!(t.set(10, Some(slop(8.0)), same(&v), || handle(&v)), TableChange::Added);
        assert_eq!(t.set(10, Some(slop(8.0)), same(&v), || handle(&v)), TableChange::Unchanged);
        assert_eq!(t.set(10, Some(slop(12.0)), same(&v), || handle(&v)), TableChange::Updated);
        let live = t.live(|w| w.upgrade());
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].2, slop(12.0));
    }

    #[test]
    fn a_style_that_stops_asking_removes_the_entry() {
        let mut t = SlopTable::new();
        let v = Rc::new(1);
        t.set(10, Some(slop(8.0)), same(&v), || handle(&v));
        assert_eq!(t.set(10, None, same(&v), || handle(&v)), TableChange::Removed);
        assert!(t.is_empty());
        assert_eq!(t.set(10, None, same(&v), || handle(&v)), TableChange::Unchanged);
    }

    #[test]
    fn forgetting_a_view_drops_its_entry() {
        let mut t = SlopTable::new();
        let v = Rc::new(1);
        t.set(10, Some(slop(8.0)), same(&v), || handle(&v));
        assert!(t.forget(10));
        assert!(!t.forget(10));
        assert!(t.is_empty());
    }

    #[test]
    fn the_table_does_not_keep_a_view_alive() {
        let mut t = SlopTable::new();
        let v = Rc::new(1);
        t.set(10, Some(slop(8.0)), same(&v), || handle(&v));
        assert_eq!(Rc::strong_count(&v), 1, "only a weak handle is held");
        drop(v);
        assert!(t.live(|w| w.upgrade()).is_empty(), "a freed view reads as gone");
        assert!(t.is_empty(), "and its entry is dropped");
    }

    #[test]
    fn regression_a_reused_address_does_not_inherit_the_old_views_slop() {
        let mut t = SlopTable::new();
        let old = Rc::new(1);
        t.set(10, Some(slop(30.0)), same(&old), || handle(&old));
        drop(old);
        // A new view lands at the same address and asks for less.
        let new = Rc::new(2);
        assert_eq!(t.set(10, Some(slop(4.0)), same(&new), || handle(&new)), TableChange::Updated);
        let live = t.live(|w| w.upgrade());
        assert_eq!(live.len(), 1);
        assert_eq!(*live[0].1, 2, "the entry now belongs to the new view");
        assert_eq!(live[0].2, slop(4.0));
        // A new view at the address that asks for nothing leaves nothing.
        drop(new);
        let other = Rc::new(3);
        t.set(10, None, same(&other), || handle(&other));
        assert!(t.is_empty());
    }

    #[test]
    fn a_stale_entry_is_never_returned_for_an_unstyled_reuse() {
        let mut t = SlopTable::new();
        let old = Rc::new(1);
        t.set(10, Some(slop(30.0)), same(&old), || handle(&old));
        drop(old);
        assert!(t.live(|w| w.upgrade()).is_empty());
    }

    #[test]
    fn the_flag_clears_on_every_exit() {
        let flag = Reentry::new();
        {
            let guard = flag.enter();
            assert!(guard.is_some());
            assert!(flag.is_set());
            assert!(flag.enter().is_none(), "a nested call does not enter");
            assert!(flag.is_set(), "and does not clear the outer one");
        }
        assert!(!flag.is_set(), "cleared when the outer call returns");
        assert!(flag.enter().is_some(), "and can be entered again");
    }

    #[test]
    fn regression_a_panic_inside_the_resolution_clears_the_flag() {
        let flag = Reentry::new();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = flag.enter();
            panic!("resolution failed");
        }));
        assert!(result.is_err());
        assert!(!flag.is_set(), "a stuck flag would turn slop off for good");
    }
}
