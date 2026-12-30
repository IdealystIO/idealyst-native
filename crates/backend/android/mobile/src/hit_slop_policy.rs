//! Hit slop on Android: the decisions that need no JNI, so their tests run
//! on any host. The JNI half (`imp/hit_slop.rs`) hands this module plain
//! facts read off the view tree by `RustHitSlop.kt`; the rules about which
//! view a press goes to are `runtime_shared::touch::hit_slop::resolve`, run
//! here over [`FactTree`].
//!
//! ## What lives here
//!
//! - **Units.** Kotlin reports window pixels, the shared rules work in
//!   logical px (dp on Android); [`Density`] converts at the boundary.
//! - **Which events use slop** ([`event_allows_slop`]): a finger, pen or the
//!   primary mouse button. A secondary-button press, hover, wheel and
//!   `ACTION_BUTTON_PRESS` never reach `resolve`.
//! - **Press owners** ([`is_press_owner`], [`takes_slop`]) from the
//!   [`ViewFacts`] bits. A view acts on a press when Android's own dispatch
//!   would hand it the touch: clickable or long-clickable (a disabled one
//!   still consumes it), an `EditText`, or a view given a `RustTouchListener`
//!   (`RustStateListener` shares that listener slot, so the slot says
//!   nothing). A `SeekBar` is an owner, so its own box beats a neighbour's
//!   slop, but never gets slop itself, and neither does a scroller or
//!   embedded content. A text field scrolls and still takes slop.
//! - **Effective `pointer_events`** ([`hit_from_walk`]). This backend does
//!   not implement the style, so each view's explicit value is recorded for
//!   the slop walk alone; a view whose nearest explicit value on the way up
//!   is `None` is skipped, as are its non-`Auto` descendants. Without that,
//!   an always-mounted click-through overlay (a toast host fills the screen)
//!   would count as the layer everywhere and turn all slop off.
//! - **The walk** ([`hit_from_walk`]). Kotlin lists the views whose box
//!   holds the point in the order `ViewGroup` offers them the touch (parent
//!   first, children from the highest `View.z` to the lowest, ties from the
//!   last child to the first), each with its depth. Android hands the touch
//!   to the first view in that walk that finishes with an owner: a child
//!   subtree is tried completely before a sibling beneath it, and a view
//!   that owns no press lets the touch fall through to the sibling
//!   underneath. The layer is the window's direct child that holds the owner,
//!   or, with no owner, the topmost view that accepts hits.
//! - **Clipping** ([`view_clips`], [`FactTree`]'s `clipped_at`): an ancestor
//!   clips when it has `clipToOutline` or is a scroller, whether or not it
//!   can scroll now.
//! - **The registry** ([`SyncedKeys`]): which views `RustHitSlop.kt` holds
//!   numbers for, so a style pass that asks for nothing costs one set lookup
//!   and a teardown clears exactly what was set. The numbers themselves live
//!   in Kotlin, weakly by view identity, so Rust holds no JNI reference and a
//!   reused address can never inherit a dead view's slop.
//! - **The pointer remap** ([`shift_model`], tests only): see below.
//!
//! ## The remap of a slop press
//!
//! `RustHitSlop.prepare` rebuilds each touch event of a gesture that began
//! in slop, moving that pointer's coordinates (`RustHitSlop.kt`
//! `PointerShift`). The press then runs through Android's own dispatch, so
//! pressed state, focus, long press and an ancestor scroller's interception
//! work as on the view's box. A move costs no JNI call, so the arithmetic is
//! in Kotlin; this module computes the numbers it needs once, at the press's
//! start ([`SlopShift`]), and `shift_model` states the arithmetic so the rule
//! is testable here. `tests/hit_slop_host.rs` runs the Kotlin itself, over
//! Android's own events and view dispatch, where Android Studio is
//! installed. Per axis, with the finger at `v`:
//!
//! - inside the tap area: `v + shift`, held inside the view's box (and less
//!   than Android's touch slop past it), so the press stays down;
//! - outside the tap area: a point beyond the box plus Android's touch slop,
//!   so the press ends.
//!
//! A view's own `pressed` state ends when a move leaves its box plus the
//! touch slop, and a release completes only while pressed. The remap makes
//! "box plus touch slop" mean "the tap area", which is the rule: the press
//! completes if the finger lifts within the tap area, however far it moved
//! inside it and however the tap area compares with the touch slop.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use runtime_shared::touch::hit_slop::{resolve, HitAt, HitRect, HitSlop, HitSlopTree, SlopCandidate, MAX_HIT_REACH_PX};
use runtime_shared::TouchPoint;

// ---- Units ---------------------------------------------------------------

/// A display density: physical px per dp. Anything unusable reads as 1, the
/// value `RustTouchListener` also falls back to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Density(f32);

impl Density {
    pub(crate) fn new(raw: f32) -> Self {
        Density(if raw.is_finite() && raw > 0.0 { raw } else { 1.0 })
    }

    pub(crate) fn px_to_dp(self, px: f32) -> f32 {
        px / self.0
    }

    pub(crate) fn dp_to_px(self, dp: f32) -> f32 {
        dp * self.0
    }

    /// A box reported by Kotlin as `[x, y, width, height]` in window px.
    pub(crate) fn rect_to_dp(self, x: f32, y: f32, w: f32, h: f32) -> HitRect {
        HitRect::new(self.px_to_dp(x), self.px_to_dp(y), self.px_to_dp(w), self.px_to_dp(h))
    }
}

// ---- Which events use slop ----------------------------------------------

/// `MotionEvent.TOOL_TYPE_MOUSE`.
const TOOL_TYPE_MOUSE: i32 = 3;
/// `MotionEvent.BUTTON_PRIMARY`.
const BUTTON_PRIMARY: i32 = 1;

/// Whether the press that begins with this pointer may use slop. A finger,
/// a pen and anything else that isn't a mouse always may. A mouse press
/// must have its primary button down, or no button reported at all (an
/// injected mouse tap carries none), the rule `RustPressDownLayout` applies
/// to its own press. Hover, wheel and `ACTION_BUTTON_PRESS` don't arrive
/// through the touch dispatch this is asked from.
pub(crate) fn event_allows_slop(tool_type: i32, button_state: i32) -> bool {
    tool_type != TOOL_TYPE_MOUSE || button_state == 0 || button_state & BUTTON_PRIMARY != 0
}

// ---- Facts ----------------------------------------------------------------

/// What `RustHitSlop.kt` reads off one view, as bits. The values are the
/// Kotlin constants of the same names (a test reads them from the source).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ViewFacts(pub(crate) u32);

impl ViewFacts {
    /// `isClickable || isLongClickable`.
    pub(crate) const CLICKABLE: u32 = 1;
    pub(crate) const EDIT_TEXT: u32 = 2;
    /// Given a `RustTouchListener` (`on_touch`).
    pub(crate) const TOUCH_LISTENER: u32 = 4;
    pub(crate) const SLIDER: u32 = 8;
    /// Any scroller class.
    pub(crate) const SCROLLER: u32 = 16;
    /// A web view, surface or texture.
    pub(crate) const EMBEDDED: u32 = 32;
    pub(crate) const CLIPS_OUTLINE: u32 = 64;
    /// A host view that is never the hit itself: a portal container, a plain
    /// `android.view.View` backdrop (status or navigation bar background).
    /// Its children are hit as usual; a press beside them goes through to
    /// what is beneath.
    pub(crate) const PASSIVE: u32 = 128;
    /// Can take a horizontal drag from a gesture that starts on a view
    /// beneath it (a scroller that can scroll sideways, a drawer).
    pub(crate) const SCROLLS_X: u32 = 256;
    /// Can take a vertical drag from a gesture that starts on a view beneath
    /// it.
    pub(crate) const SCROLLS_Y: u32 = 512;
    /// A `RustView` that takes focus when pressed (`focusable` without a
    /// press handler).
    pub(crate) const FOCUS_TARGET: u32 = 1024;
    /// A view with a press action: an `OnClickListener` (`button`,
    /// `pressable`, `link`, a navigation bar's button) or a toggle. Read by
    /// `keyboard_dismiss_policy` only.
    pub(crate) const PRESS_ACTION: u32 = 2048;
    /// A pressable that is a dialog surface or hidden from assistive tech: it
    /// swallows taps and is no control to the user. Read by
    /// `keyboard_dismiss_policy` only.
    pub(crate) const SURFACE: u32 = 4096;
    /// A `keeps_keyboard` view. Read by `keyboard_dismiss_policy` only.
    pub(crate) const KEEPS_KEYBOARD: u32 = 8192;

    fn has(self, bit: u32) -> bool {
        self.0 & bit != 0
    }
}

/// Whether Android's own dispatch hands a press to this view when nothing
/// below it takes it.
pub(crate) fn is_press_owner(f: ViewFacts) -> bool {
    f.has(ViewFacts::CLICKABLE) || f.has(ViewFacts::EDIT_TEXT) || f.has(ViewFacts::TOUCH_LISTENER) || f.has(ViewFacts::SLIDER) || f.has(ViewFacts::FOCUS_TARGET)
}

/// Whether a view's tap area may reach past its box: an owner, but not a
/// slider, a scroller or embedded content.
pub(crate) fn takes_slop(f: ViewFacts) -> bool {
    is_press_owner(f) && !f.has(ViewFacts::SLIDER) && !f.has(ViewFacts::SCROLLER) && !f.has(ViewFacts::EMBEDDED)
}

/// Whether a view cuts off its descendants' slop: `clipToOutline`
/// (`overflow: hidden`, a rounded clip) or a scroller's viewport.
pub(crate) fn view_clips(f: ViewFacts) -> bool {
    f.has(ViewFacts::CLIPS_OUTLINE) || f.has(ViewFacts::SCROLLER)
}

// ---- pointer_events -------------------------------------------------------

/// A view's own `pointer_events`, as `RustHitSlop.setPointerEvents` records
/// it: 0 unset, 1 `Auto`, 2 `None`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExplicitPointerEvents {
    Unset,
    Auto,
    None,
}

impl ExplicitPointerEvents {
    pub(crate) fn from_code(code: i32) -> Self {
        match code {
            1 => Self::Auto,
            2 => Self::None,
            _ => Self::Unset,
        }
    }

    pub(crate) fn to_code(style: Option<runtime_shared::PointerEvents>) -> i32 {
        match style {
            None => 0,
            Some(runtime_shared::PointerEvents::Auto) => 1,
            Some(runtime_shared::PointerEvents::None) => 2,
        }
    }
}

// ---- The walk -------------------------------------------------------------

/// One view of the walk, in the order `ViewGroup` offers it the touch.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WalkEntry {
    /// The handle `RustHitSlop.kt` gave the view for this resolution.
    pub node: i32,
    /// 0 for the window's decor view, then each level below it.
    pub depth: i32,
    pub facts: ViewFacts,
    pub pointer_events: ExplicitPointerEvents,
}

/// Which entries accept hits: an entry is out when its nearest explicit
/// `pointer_events` (itself, then up the walk) is `None`.
fn accepts_hits(entries: &[WalkEntry]) -> Vec<bool> {
    // `by_depth[d]`: whether the latest entry seen at depth `d` accepts.
    let mut by_depth: Vec<bool> = Vec::new();
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let depth = e.depth.max(0) as usize;
        by_depth.truncate(depth);
        let inherited = by_depth.last().copied().unwrap_or(true);
        let accepts = match e.pointer_events {
            ExplicitPointerEvents::Auto => true,
            ExplicitPointerEvents::None => false,
            ExplicitPointerEvents::Unset => inherited,
        };
        by_depth.push(accepts);
        out.push(accepts);
    }
    out
}

/// The window's direct child that holds `entries[index]`: the latest entry
/// at depth 1 at or before it. Depth 0 (the decor view) is its own layer.
fn layer_node(entries: &[WalkEntry], index: usize) -> i32 {
    if entries[index].depth <= 0 {
        return entries[index].node;
    }
    entries[..=index]
        .iter()
        .rev()
        .find(|e| e.depth == 1)
        .map_or(entries[index].node, |e| e.node)
}

/// The ordinary hit test, without slop, from a walk: the view Android hands
/// the press to (the owner), and the layer it is in.
///
/// Android tries a view's children before the view, top child first, and
/// each child's whole subtree before the next: the first view to finish its
/// turn that owns a press takes it. A view that owns none lets the touch
/// fall through to what is beneath. `None` when no view that accepts hits is
/// under the point.
pub(crate) fn hit_from_walk(entries: &[WalkEntry]) -> Option<HitAt<i32>> {
    let accepts = accepts_hits(entries);
    // Walk in finishing order: a view finishes once the walk moves on to an
    // entry at its depth or above, or ends.
    let mut open: Vec<usize> = Vec::new();
    let mut owner: Option<usize> = None;
    let finish = |i: usize, owner: &mut Option<usize>| {
        if owner.is_none() && accepts[i] && is_press_owner(entries[i].facts) {
            *owner = Some(i);
        }
    };
    for (i, e) in entries.iter().enumerate() {
        while let Some(&top) = open.last() {
            if entries[top].depth >= e.depth {
                open.pop();
                finish(top, &mut owner);
            } else {
                break;
            }
        }
        if owner.is_some() {
            break;
        }
        open.push(i);
    }
    while owner.is_none() {
        let Some(top) = open.pop() else { break };
        finish(top, &mut owner);
    }
    match owner {
        Some(i) => Some(HitAt { owner: Some(entries[i].node), layer: layer_node(entries, i) }),
        None => {
            // A passive host (a portal container filling the window) is never
            // the hit itself, so a point beside its content falls to the app.
            let topmost = entries
                .iter()
                .enumerate()
                .find(|(i, e)| e.depth >= 1 && accepts[*i] && !e.facts.has(ViewFacts::PASSIVE))?
                .0;
            Some(HitAt { owner: None, layer: layer_node(entries, topmost) })
        }
    }
}

// ---- The tree handed to `resolve` -----------------------------------------

/// A registered view that may take slop, as `RustHitSlop.candidates`
/// reports it. Boxes are in dp, in the window's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RawCandidate {
    pub node: i32,
    pub facts: ViewFacts,
    pub own: HitRect,
    pub slop: HitSlop,
}

/// An ancestor of a view, nearest first, up to and including the decor view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ancestor {
    pub node: i32,
    pub facts: ViewFacts,
    pub rect: HitRect,
}

/// The view tree as `RustHitSlop.kt` answers for it. Points and boxes are in
/// dp. The JNI implementation converts from px (`imp/hit_slop.rs`); tests
/// supply a fake.
pub(crate) trait TreeSource {
    fn walk(&self, p: TouchPoint) -> Vec<WalkEntry>;
    /// Registered views, left out when their reach (at most `max_reach` past
    /// the box) misses `p`.
    fn candidates(&self, p: TouchPoint, max_reach: f32) -> Vec<RawCandidate>;
    fn ancestors(&self, node: i32) -> Vec<Ancestor>;
}

/// [`HitSlopTree`] over a [`TreeSource`]: the rules in `resolve` with this
/// backend's facts. One per resolution; nothing outlives the press.
pub(crate) struct FactTree<S: TreeSource> {
    source: S,
    ancestors: RefCell<HashMap<i32, Rc<Vec<Ancestor>>>>,
    seen: RefCell<Vec<RawCandidate>>,
}

impl<S: TreeSource> FactTree<S> {
    pub(crate) fn new(source: S) -> Self {
        Self { source, ancestors: RefCell::new(HashMap::new()), seen: RefCell::new(Vec::new()) }
    }

    fn ancestors_of(&self, node: i32) -> Rc<Vec<Ancestor>> {
        if let Some(a) = self.ancestors.borrow().get(&node) {
            return a.clone();
        }
        let a = Rc::new(self.source.ancestors(node));
        self.ancestors.borrow_mut().insert(node, a.clone());
        a
    }
}

impl<S: TreeSource> HitSlopTree for FactTree<S> {
    type Node = i32;

    fn hit_at(&self, p: TouchPoint) -> Option<HitAt<i32>> {
        hit_from_walk(&self.source.walk(p))
    }

    fn candidates(&self, p: TouchPoint) -> Vec<SlopCandidate<i32>> {
        let raw = self.source.candidates(p, MAX_HIT_REACH_PX);
        let mut seen = self.seen.borrow_mut();
        raw.into_iter()
            .filter(|c| takes_slop(c.facts))
            .map(|c| {
                seen.push(c);
                SlopCandidate { node: c.node, own: c.own, slop: c.slop }
            })
            .collect()
    }

    /// The window's direct child above `n`: the ancestor before the decor
    /// view, `n` itself when its parent is the decor view, nothing for the
    /// decor view.
    fn layer_of(&self, n: &i32) -> Option<i32> {
        let a = self.ancestors_of(*n);
        match a.len() {
            0 => None,
            1 => Some(*n),
            len => Some(a[len - 2].node),
        }
    }

    fn is_ancestor(&self, a: &i32, n: &i32) -> bool {
        self.ancestors_of(*n).iter().any(|x| x.node == *a)
    }

    fn clipped_at(&self, n: &i32, p: TouchPoint) -> bool {
        self.ancestors_of(*n).iter().any(|a| view_clips(a.facts) && !a.rect.contains(p))
    }
}

/// What a slop press hands `RustHitSlop.kt`, in dp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SlopShift {
    /// The view the press goes to (a handle `TreeSource` gave).
    pub node: i32,
    /// Probe point minus touch point.
    pub dx: f32,
    pub dy: f32,
    /// The view's own box.
    pub own: HitRect,
    /// Its tap area (box plus reach).
    pub tap: HitRect,
    /// An ancestor can take a horizontal drag of this gesture.
    pub free_x: bool,
    /// An ancestor can take a vertical drag of this gesture.
    pub free_y: bool,
}

/// Where a press at `p` goes through slop: `None` when the ordinary hit test
/// decides.
pub(crate) fn resolve_press<S: TreeSource>(source: S, p: TouchPoint) -> Option<SlopShift> {
    let tree = FactTree::new(source);
    let press = resolve(&tree, p)?;
    let c = tree.seen.borrow().iter().find(|c| c.node == press.node).copied()?;
    let ancestors = tree.ancestors_of(press.node);
    let free_x = ancestors.iter().any(|a| a.facts.has(ViewFacts::SCROLLS_X));
    let free_y = ancestors.iter().any(|a| a.facts.has(ViewFacts::SCROLLS_Y));
    Some(SlopShift {
        node: press.node,
        dx: press.at.x - p.x,
        dy: press.at.y - p.y,
        own: c.own,
        tap: c.slop.reach(c.own),
        free_x,
        free_y,
    })
}

// ---- The registry -----------------------------------------------------------

/// What a style pass owes `RustHitSlop.kt` for one view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SyncAction {
    /// Push the view's numbers.
    Set,
    /// The style stopped asking: remove what was pushed.
    Clear,
    /// Nothing was set and nothing is: no call.
    Nothing,
}

/// The keys (the view's global-reference address) of views `RustHitSlop.kt`
/// holds something for. It holds no reference to a view, so it can't keep
/// one alive; a key whose view died only costs one `Clear` for an address
/// some later view reuses.
#[derive(Default)]
pub(crate) struct SyncedKeys {
    keys: HashSet<usize>,
}

impl SyncedKeys {
    /// A style pass: `wants` is whether the view's style asks for something.
    /// A view that wants it is always pushed, so a reused address starts
    /// from this view's numbers, never a dead one's.
    pub(crate) fn note(&mut self, key: usize, wants: bool) -> SyncAction {
        if wants {
            self.keys.insert(key);
            SyncAction::Set
        } else if self.keys.remove(&key) {
            SyncAction::Clear
        } else {
            SyncAction::Nothing
        }
    }

    /// A view is being torn down.
    pub(crate) fn forget(&mut self, key: usize) -> bool {
        self.keys.remove(&key)
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.keys.len()
    }
}

#[cfg(test)]
mod shift_model {
    //! Reference for `PointerShift` and `PointerShifts` in `RustHitSlop.kt`,
    //! which apply the same arithmetic and the same transitions to each
    //! event of a gesture (no JNI call per move, so it can't live in Rust).
    //! The Kotlin source is checked against these by `kotlin_source_matches`.

    use super::*;
    use std::collections::BTreeMap;

    /// One pointer's remap, in window px.
    #[derive(Clone, Copy, Debug)]
    pub(super) struct PointerShift {
        pub dx: f32,
        pub dy: f32,
        pub own: HitRect,
        pub tap: HitRect,
        /// `ViewConfiguration.getScaledTouchSlop`.
        pub touch_slop: f32,
        /// An ancestor can take a drag on this axis: the whole gesture
        /// keeps the plain shift there, so a scroll that starts in slop
        /// follows the finger.
        pub free_x: bool,
        pub free_y: bool,
    }

    impl PointerShift {
        pub(super) fn from_shift(s: &SlopShift, touch_slop: f32) -> Self {
            Self { dx: s.dx, dy: s.dy, own: s.own, tap: s.tap, touch_slop, free_x: s.free_x, free_y: s.free_y }
        }

        pub(super) fn map(&self, p: TouchPoint) -> TouchPoint {
            TouchPoint::new(
                axis(p.x, self.dx, self.free_x, self.tap.x, self.tap.x + self.tap.width, self.own.x, self.own.x + self.own.width, self.touch_slop),
                axis(p.y, self.dy, self.free_y, self.tap.y, self.tap.y + self.tap.height, self.own.y, self.own.y + self.own.height, self.touch_slop),
            )
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn axis(v: f32, shift: f32, free: bool, tap_lo: f32, tap_hi: f32, own_lo: f32, own_hi: f32, touch_slop: f32) -> f32 {
        if free {
            return v + shift;
        }
        let inside = (touch_slop - 1.0).max(0.0);
        if v < tap_lo {
            v.min(own_lo - touch_slop - 1.0)
        } else if v >= tap_hi {
            v.max(own_hi + touch_slop + 1.0)
        } else {
            (v + shift).max(own_lo - inside).min(own_hi + inside)
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(super) enum Action {
        Down,
        PointerDown(i32),
        Move,
        PointerUp(i32),
        Up,
        Cancel,
    }

    /// The pointers of one gesture that go through a remap, by pointer id.
    #[derive(Default)]
    pub(super) struct ShiftBook {
        pointers: BTreeMap<i32, PointerShift>,
    }

    impl ShiftBook {
        /// Before an event is dispatched. `Down` starts a gesture: anything
        /// left over lost its lift. `resolved` is what the press's own
        /// resolution answered, for `Down` and `PointerDown`.
        pub(super) fn before(&mut self, action: Action, resolved: Option<(i32, PointerShift)>) {
            if action == Action::Down {
                self.pointers.clear();
            }
            if let (Action::Down | Action::PointerDown(_), Some((id, s))) = (action, resolved) {
                self.pointers.insert(id, s);
            }
        }

        /// The remap of pointer `id` at `p`, as an event rebuilt now would
        /// carry it.
        pub(super) fn map(&self, id: i32, p: TouchPoint) -> TouchPoint {
            self.pointers.get(&id).map_or(p, |s| s.map(p))
        }

        /// After the event was dispatched (also when the dispatch threw).
        pub(super) fn after(&mut self, action: Action) {
            match action {
                Action::PointerUp(id) => {
                    self.pointers.remove(&id);
                }
                Action::Up | Action::Cancel => self.pointers.clear(),
                _ => {}
            }
        }

        pub(super) fn is_empty(&self) -> bool {
            self.pointers.is_empty()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::shift_model::{Action, PointerShift, ShiftBook};
    use super::*;

    fn pt(x: f32, y: f32) -> TouchPoint {
        TouchPoint::new(x, y)
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> HitRect {
        HitRect::new(x, y, w, h)
    }

    fn facts(bits: u32) -> ViewFacts {
        ViewFacts(bits)
    }

    const OWNER: u32 = ViewFacts::CLICKABLE;

    // ---- units

    #[test]
    fn px_and_dp_convert_by_density() {
        let d = Density::new(2.625);
        assert_eq!(d.px_to_dp(105.0), 40.0);
        assert_eq!(d.dp_to_px(40.0), 105.0);
        let r = d.rect_to_dp(262.5, 525.0, 105.0, 52.5);
        assert_eq!(r, rect(100.0, 200.0, 40.0, 20.0));
    }

    #[test]
    fn an_unusable_density_reads_as_one() {
        for raw in [0.0, -2.0, f32::NAN, f32::INFINITY] {
            assert_eq!(Density::new(raw).px_to_dp(12.0), 12.0, "{raw}");
        }
    }

    // ---- events

    #[test]
    fn fingers_and_pens_use_slop_and_a_mouse_only_on_its_primary_button() {
        assert!(event_allows_slop(1, 0), "finger");
        assert!(event_allows_slop(2, 0), "stylus");
        assert!(event_allows_slop(2, 32), "stylus with its barrel button");
        assert!(event_allows_slop(0, 0), "unknown tool");
        assert!(event_allows_slop(3, 0), "an injected mouse tap reports no button");
        assert!(event_allows_slop(3, 1), "primary");
        assert!(event_allows_slop(3, 3), "primary with another button");
        assert!(!event_allows_slop(3, 2), "a secondary-button press uses the box");
        assert!(!event_allows_slop(3, 4), "a middle-button press uses the box");
    }

    // ---- press owners

    #[test]
    fn press_owners_by_kind() {
        assert!(!is_press_owner(facts(0)), "a plain view");
        assert!(is_press_owner(facts(ViewFacts::CLICKABLE)), "pressable, button, toggle, link (a disabled one too)");
        assert!(is_press_owner(facts(ViewFacts::EDIT_TEXT)));
        assert!(is_press_owner(facts(ViewFacts::TOUCH_LISTENER)), "a view with on_touch");
        assert!(!is_press_owner(facts(ViewFacts::SCROLLER)), "a plain scroller");
        assert!(!is_press_owner(facts(ViewFacts::CLIPS_OUTLINE)));
    }

    #[test]
    fn a_slider_keeps_its_press_but_gets_no_slop() {
        let slider = facts(ViewFacts::SLIDER);
        assert!(is_press_owner(slider), "its box keeps its press from a neighbour's slop");
        assert!(!takes_slop(slider));
        assert!(!takes_slop(facts(ViewFacts::SLIDER | ViewFacts::CLICKABLE)));
    }

    #[test]
    fn scrollers_and_embedded_content_get_no_slop_but_a_text_field_does() {
        assert!(!takes_slop(facts(ViewFacts::SCROLLER | ViewFacts::CLICKABLE)));
        assert!(!takes_slop(facts(ViewFacts::EMBEDDED | ViewFacts::CLICKABLE)));
        assert!(takes_slop(facts(ViewFacts::EDIT_TEXT)), "a text field scrolls and still takes slop");
        assert!(takes_slop(facts(ViewFacts::CLICKABLE)));
        assert!(takes_slop(facts(ViewFacts::TOUCH_LISTENER)));
        assert!(!takes_slop(facts(0)), "a view that owns no press");
    }

    #[test]
    fn clipping_by_class() {
        assert!(view_clips(facts(ViewFacts::CLIPS_OUTLINE)));
        assert!(view_clips(facts(ViewFacts::SCROLLER)), "a scroller clips whether or not it can scroll now");
        assert!(!view_clips(facts(OWNER)));
        assert!(!view_clips(facts(0)));
    }

    #[test]
    fn explicit_pointer_events_codes() {
        assert_eq!(ExplicitPointerEvents::from_code(0), ExplicitPointerEvents::Unset);
        assert_eq!(ExplicitPointerEvents::from_code(1), ExplicitPointerEvents::Auto);
        assert_eq!(ExplicitPointerEvents::from_code(2), ExplicitPointerEvents::None);
        assert_eq!(ExplicitPointerEvents::from_code(9), ExplicitPointerEvents::Unset);
        assert_eq!(ExplicitPointerEvents::to_code(None), 0);
        assert_eq!(ExplicitPointerEvents::to_code(Some(runtime_shared::PointerEvents::Auto)), 1);
        assert_eq!(ExplicitPointerEvents::to_code(Some(runtime_shared::PointerEvents::None)), 2);
    }

    // ---- the walk

    fn entry(node: i32, depth: i32, bits: u32) -> WalkEntry {
        WalkEntry { node, depth, facts: facts(bits), pointer_events: ExplicitPointerEvents::Unset }
    }

    fn with_pe(mut e: WalkEntry, pe: ExplicitPointerEvents) -> WalkEntry {
        e.pointer_events = pe;
        e
    }

    #[test]
    fn the_innermost_owner_takes_the_press() {
        // decor > app > row(owner) > button(owner) > label
        let walk = [entry(0, 0, 0), entry(1, 1, 0), entry(2, 2, OWNER), entry(3, 3, OWNER), entry(4, 4, 0)];
        let hit = hit_from_walk(&walk).unwrap();
        assert_eq!(hit.owner, Some(3));
        assert_eq!(hit.layer, 1);
    }

    #[test]
    fn a_view_without_an_owner_lets_the_press_fall_through_to_the_sibling_beneath() {
        // decor > app > [ underneath(owner), cover(plain, with a plain child) ]
        // `cover` is the top child, so the walk offers it first.
        let walk = [entry(0, 0, 0), entry(1, 1, 0), entry(5, 2, 0), entry(6, 3, 0), entry(2, 2, OWNER)];
        assert_eq!(hit_from_walk(&walk).unwrap().owner, Some(2));
    }

    #[test]
    fn a_top_sibling_with_an_owner_beats_the_one_beneath() {
        let walk = [entry(0, 0, 0), entry(1, 1, 0), entry(7, 2, OWNER), entry(2, 2, OWNER)];
        assert_eq!(hit_from_walk(&walk).unwrap().owner, Some(7));
    }

    #[test]
    fn a_whole_subtree_is_tried_before_the_sibling_beneath() {
        // top sibling `a` has an owner deep inside; `b` underneath owns a press too.
        let walk = [entry(0, 0, 0), entry(1, 1, 0), entry(10, 2, 0), entry(11, 3, 0), entry(12, 4, OWNER), entry(20, 2, OWNER)];
        assert_eq!(hit_from_walk(&walk).unwrap().owner, Some(12));
    }

    #[test]
    fn an_owner_without_a_child_owner_takes_the_press_for_its_subtree() {
        // The pressable's label is not an owner: the pressable gets it, the
        // sibling beneath does not.
        let walk = [entry(0, 0, 0), entry(1, 1, 0), entry(2, 2, OWNER), entry(3, 3, 0), entry(9, 2, OWNER)];
        assert_eq!(hit_from_walk(&walk).unwrap().owner, Some(2));
    }

    #[test]
    fn with_no_owner_the_layer_is_the_topmost_view() {
        let walk = [entry(0, 0, 0), entry(8, 1, 0), entry(9, 2, 0), entry(1, 1, 0)];
        let hit = hit_from_walk(&walk).unwrap();
        assert_eq!(hit.owner, None);
        assert_eq!(hit.layer, 8);
    }

    #[test]
    fn nothing_under_the_point_is_no_hit() {
        assert_eq!(hit_from_walk(&[]), None);
        assert_eq!(hit_from_walk(&[entry(0, 0, 0)]), None, "only the decor view");
    }

    #[test]
    fn a_click_through_overlay_is_not_the_layer() {
        // A toast host fills the screen above the app and states
        // `pointer_events: None`.
        let none = ExplicitPointerEvents::None;
        let walk = [entry(0, 0, 0), with_pe(entry(8, 1, 0), none), entry(9, 2, 0), entry(1, 1, 0), entry(2, 2, OWNER)];
        let hit = hit_from_walk(&walk).unwrap();
        assert_eq!(hit.owner, Some(2));
        assert_eq!(hit.layer, 1, "the app, not the overlay above it");
        let no_owner = [entry(0, 0, 0), with_pe(entry(8, 1, 0), none), entry(9, 2, 0), entry(1, 1, 0)];
        assert_eq!(hit_from_walk(&no_owner).unwrap().layer, 1);
    }

    #[test]
    fn none_covers_the_subtree_and_a_descendant_auto_opts_back_in() {
        let none = ExplicitPointerEvents::None;
        let auto = ExplicitPointerEvents::Auto;
        // A clickable inside a None overlay is skipped...
        let walk = [entry(0, 0, 0), with_pe(entry(8, 1, 0), none), entry(9, 2, OWNER), entry(1, 1, 0)];
        assert_eq!(hit_from_walk(&walk).unwrap().owner, None);
        // ...unless it states Auto, and then its layer is the overlay's.
        let walk = [entry(0, 0, 0), with_pe(entry(8, 1, 0), none), with_pe(entry(9, 2, OWNER), auto), entry(1, 1, 0)];
        let hit = hit_from_walk(&walk).unwrap();
        assert_eq!(hit.owner, Some(9));
        assert_eq!(hit.layer, 8);
        // A grandchild inherits the nearest explicit value, not the root's.
        let walk = [
            entry(0, 0, 0),
            with_pe(entry(8, 1, 0), none),
            with_pe(entry(9, 2, 0), auto),
            entry(10, 3, OWNER),
        ];
        assert_eq!(hit_from_walk(&walk).unwrap().owner, Some(10));
    }

    #[test]
    fn pointer_events_none_on_the_owner_itself_skips_it_and_not_its_sibling() {
        let none = ExplicitPointerEvents::None;
        let walk = [entry(0, 0, 0), entry(1, 1, 0), with_pe(entry(2, 2, OWNER), none), entry(3, 2, OWNER)];
        assert_eq!(hit_from_walk(&walk).unwrap().owner, Some(3));
    }

    // ---- the whole decision over a fake tree

    #[derive(Clone)]
    struct Fake {
        parent: Option<i32>,
        rect: HitRect,
        facts: u32,
        slop: Option<HitSlop>,
        pointer_events: ExplicitPointerEvents,
    }

    /// Views in paint order (a later sibling is above an earlier one),
    /// node 0 the decor view.
    struct FakeSource(Vec<Fake>);

    impl FakeSource {
        fn new(width: f32, height: f32) -> Self {
            FakeSource(vec![Fake {
                parent: None,
                rect: rect(0.0, 0.0, width, height),
                facts: 0,
                slop: None,
                pointer_events: ExplicitPointerEvents::Unset,
            }])
        }

        fn add(&mut self, parent: i32, r: HitRect, bits: u32, slop: Option<HitSlop>) -> i32 {
            self.0.push(Fake { parent: Some(parent), rect: r, facts: bits, slop, pointer_events: ExplicitPointerEvents::Unset });
            self.0.len() as i32 - 1
        }

        fn set_pointer_events(&mut self, node: i32, pe: ExplicitPointerEvents) {
            self.0[node as usize].pointer_events = pe;
        }

        fn depth(&self, n: i32) -> i32 {
            self.0[n as usize].parent.map_or(0, |p| 1 + self.depth(p))
        }

        fn visit(&self, n: i32, p: TouchPoint, out: &mut Vec<WalkEntry>) {
            let f = &self.0[n as usize];
            out.push(WalkEntry {
                node: n,
                depth: self.depth(n),
                facts: ViewFacts(f.facts),
                pointer_events: f.pointer_events,
            });
            for c in (0..self.0.len() as i32).rev() {
                let child = &self.0[c as usize];
                if child.parent == Some(n) && child.rect.contains(p) {
                    self.visit(c, p, out);
                }
            }
        }
    }

    impl TreeSource for &FakeSource {
        fn walk(&self, p: TouchPoint) -> Vec<WalkEntry> {
            let mut out = Vec::new();
            if self.0[0].rect.contains(p) {
                self.visit(0, p, &mut out);
            }
            out
        }

        fn candidates(&self, _p: TouchPoint, _max_reach: f32) -> Vec<RawCandidate> {
            self.0
                .iter()
                .enumerate()
                .filter_map(|(i, f)| {
                    f.slop.map(|slop| RawCandidate { node: i as i32, facts: ViewFacts(f.facts), own: f.rect, slop })
                })
                .collect()
        }

        fn ancestors(&self, node: i32) -> Vec<Ancestor> {
            let mut out = Vec::new();
            let mut at = self.0[node as usize].parent;
            while let Some(a) = at {
                let f = &self.0[a as usize];
                out.push(Ancestor { node: a, facts: ViewFacts(f.facts), rect: f.rect });
                at = f.parent;
            }
            out
        }
    }

    fn slop(all: f32) -> HitSlop {
        HitSlop { top: all, right: all, bottom: all, left: all, min_size: 0.0 }
    }

    fn pressed(src: &FakeSource, x: f32, y: f32) -> Option<i32> {
        resolve_press(src, pt(x, y)).map(|s| s.node)
    }

    /// An app layer (node 1, a decor child) with one 28 dp button at
    /// (100, 100) that asks for a 44 dp tap area.
    fn app() -> (FakeSource, i32, i32) {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        let hs = HitSlop { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0, min_size: 44.0 };
        let button = s.add(app, rect(100.0, 100.0, 28.0, 28.0), OWNER, Some(hs));
        (s, app, button)
    }

    #[test]
    fn a_near_miss_below_a_small_button_presses_it() {
        let (s, _, button) = app();
        let shift = resolve_press(&s, pt(114.0, 134.0)).expect("6 dp under the box");
        assert_eq!(shift.own, rect(100.0, 100.0, 28.0, 28.0));
        assert_eq!(shift.tap, rect(92.0, 92.0, 44.0, 44.0));
        // The probe is a quarter of 28 in from the bottom edge: y 121.
        assert_eq!(shift.dy, 121.0 - 134.0);
        assert_eq!(shift.dx, 0.0, "already within the box's width");
        assert_eq!(pressed(&s, 114.0, 134.0), Some(button));
    }

    #[test]
    fn a_press_on_the_box_or_beyond_the_tap_area_is_left_to_the_ordinary_hit_test() {
        let (s, ..) = app();
        assert_eq!(resolve_press(&s, pt(114.0, 114.0)), None, "own box");
        assert_eq!(resolve_press(&s, pt(114.0, 140.0)), None, "past the 8 dp reach");
        assert_eq!(resolve_press(&s, pt(10.0, 700.0)), None, "nothing near");
    }

    #[test]
    fn two_neighbours_split_the_gap_and_a_box_beats_the_other_ones_slop() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        let left = s.add(app, rect(100.0, 100.0, 28.0, 28.0), OWNER, Some(slop(8.0)));
        let right = s.add(app, rect(138.0, 100.0, 28.0, 28.0), OWNER, Some(slop(8.0)));
        assert_eq!(pressed(&s, 131.0, 114.0), Some(left), "3 from the left box, 7 from the right");
        assert_eq!(pressed(&s, 135.0, 114.0), Some(right), "3 from the right box");
        assert_eq!(resolve_press(&s, pt(145.0, 114.0)), None, "inside the right box: the box decides");
    }

    #[test]
    fn a_small_button_inside_a_pressable_row_beats_the_row() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        s.add(app, rect(0.0, 100.0, 400.0, 60.0), OWNER, Some(slop(8.0)));
        let row = 2;
        let button = s.add(row, rect(340.0, 120.0, 28.0, 28.0), OWNER, Some(slop(8.0)));
        assert_eq!(pressed(&s, 336.0, 134.0), Some(button), "5 dp left of the button, on the row");
        // A point on the row far from the button: the row's own box.
        assert_eq!(resolve_press(&s, pt(100.0, 130.0)), None);
    }

    #[test]
    fn a_sibling_owner_over_the_point_keeps_it() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        s.add(app, rect(100.0, 100.0, 28.0, 28.0), OWNER, Some(slop(8.0)));
        s.add(app, rect(100.0, 130.0, 60.0, 20.0), OWNER, None);
        assert_eq!(resolve_press(&s, pt(114.0, 134.0)), None, "the box of the one below");
    }

    #[test]
    fn a_scroller_viewport_stops_slop() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        let scroller = s.add(app, rect(0.0, 0.0, 400.0, 300.0), ViewFacts::SCROLLER, None);
        s.add(scroller, rect(100.0, 272.0, 28.0, 28.0), OWNER, Some(slop(8.0)));
        assert!(resolve_press(&s, pt(114.0, 296.0)).is_none(), "inside the viewport, on the box");
        assert!(resolve_press(&s, pt(114.0, 304.0)).is_none(), "below the scroller's edge");
        assert!(resolve_press(&s, pt(114.0, 268.0)).is_some(), "inside the viewport, above the box");
    }

    #[test]
    fn a_plain_ancestor_does_not_stop_slop_and_an_outline_clip_does() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        let plain = s.add(app, rect(90.0, 90.0, 60.0, 60.0), 0, None);
        s.add(plain, rect(120.0, 120.0, 28.0, 28.0), OWNER, Some(slop(10.0)));
        assert!(resolve_press(&s, pt(152.0, 134.0)).is_some(), "past the plain parent's edge");
        s.0[plain as usize].facts = ViewFacts::CLIPS_OUTLINE;
        assert!(resolve_press(&s, pt(152.0, 134.0)).is_none(), "overflow: hidden stops it");
    }

    #[test]
    fn a_cover_over_the_probe_point_blocks_the_press() {
        let (mut s, app, _) = app();
        // A toast over the button's lower half, which holds a press itself.
        s.add(app, rect(90.0, 112.0, 80.0, 40.0), OWNER, None);
        assert_eq!(resolve_press(&s, pt(114.0, 134.0)), None, "the toast's own box");
        // A cover that takes no presses lets the press through to the button
        // underneath, as it does for the button's own box.
        let (mut s, app, button) = self::app();
        s.add(app, rect(90.0, 112.0, 80.0, 40.0), 0, None);
        assert_eq!(pressed(&s, 114.0, 134.0), Some(button));
    }

    #[test]
    fn a_nested_control_at_the_probe_point_blocks_the_press() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        let outer = s.add(app, rect(100.0, 100.0, 40.0, 40.0), OWNER, Some(slop(10.0)));
        s.add(outer, rect(105.0, 105.0, 30.0, 30.0), OWNER, None);
        assert_eq!(resolve_press(&s, pt(120.0, 144.0)), None, "the inner control sits at the probe point");
    }

    #[test]
    fn another_layer_blocks_both_ways() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        let popover = s.add(0, rect(80.0, 132.0, 200.0, 100.0), 0, None);
        s.add(app, rect(100.0, 100.0, 28.0, 28.0), OWNER, Some(slop(8.0)));
        // The press lands on the popover, near the app's button.
        assert_eq!(resolve_press(&s, pt(114.0, 134.0)), None, "the app's slop doesn't reach into a popover");
        // The popover's own button at its top edge, pressed from the app
        // layer just above it.
        s.add(popover, rect(200.0, 132.0, 28.0, 28.0), OWNER, Some(slop(8.0)));
        assert_eq!(resolve_press(&s, pt(214.0, 127.0)), None, "the popover's slop is not for an app press");
        assert!(resolve_press(&s, pt(214.0, 164.0)).is_some(), "inside the popover, its own slop works");
    }

    #[test]
    fn a_click_through_overlay_over_the_app_does_not_switch_slop_off() {
        let (mut s, _, button) = app();
        let toasts = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        s.add(toasts, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        s.set_pointer_events(toasts, ExplicitPointerEvents::None);
        assert_eq!(pressed(&s, 114.0, 134.0), Some(button));
        s.set_pointer_events(toasts, ExplicitPointerEvents::Auto);
        assert_eq!(resolve_press(&s, pt(114.0, 134.0)), None, "an interactive layer above is the layer");
    }

    #[test]
    fn a_slider_beats_a_neighbours_slop_and_gets_none() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        s.add(app, rect(100.0, 100.0, 28.0, 28.0), OWNER, Some(slop(20.0)));
        s.add(app, rect(100.0, 140.0, 200.0, 20.0), ViewFacts::SLIDER, Some(slop(20.0)));
        assert_eq!(resolve_press(&s, pt(150.0, 145.0)), None, "the slider's box");
        assert_eq!(resolve_press(&s, pt(150.0, 165.0)), None, "a slider is never a candidate");
    }

    #[test]
    fn registered_views_that_cannot_take_slop_are_not_candidates() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        s.add(app, rect(100.0, 100.0, 28.0, 28.0), 0, Some(slop(8.0)));
        s.add(app, rect(200.0, 100.0, 28.0, 28.0), ViewFacts::CLICKABLE | ViewFacts::EMBEDDED, Some(slop(8.0)));
        assert_eq!(resolve_press(&s, pt(114.0, 134.0)), None, "owns no press");
        assert_eq!(resolve_press(&s, pt(214.0, 134.0)), None, "embedded content");
    }

    #[test]
    fn a_text_field_takes_slop() {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        let field = s.add(app, rect(20.0, 100.0, 300.0, 36.0), ViewFacts::EDIT_TEXT, Some(slop(8.0)));
        assert_eq!(pressed(&s, 100.0, 95.0), Some(field), "5 dp above the field");
    }

    #[test]
    fn regression_a_mounted_portal_container_does_not_become_the_layer() {
        // An always-mounted portal (a toast host): its container is a plain
        // full-window view above the app, which takes no press. With no
        // owner at the point it must not be the topmost view, or the app's
        // controls would all fail the layer rule.
        let (mut s, _, button) = app();
        let container = s.add(0, rect(0.0, 0.0, 400.0, 800.0), ViewFacts::PASSIVE, None);
        let strip = s.add(container, rect(0.0, 0.0, 400.0, 100.0), 0, None);
        s.add(strip, rect(20.0, 20.0, 200.0, 60.0), 0, None);
        assert_eq!(pressed(&s, 114.0, 134.0), Some(button));
    }

    #[test]
    fn a_hit_on_portal_content_still_makes_the_portal_the_layer() {
        let (mut s, _, button) = app();
        let container = s.add(0, rect(0.0, 0.0, 400.0, 800.0), ViewFacts::PASSIVE, None);
        s.add(container, rect(80.0, 132.0, 200.0, 100.0), 0, None);
        assert_eq!(pressed(&s, 114.0, 134.0), None, "a card over the point blocks the page");
        let _ = button;
    }

    #[test]
    fn a_focus_only_view_owns_the_press() {
        assert!(is_press_owner(facts(ViewFacts::FOCUS_TARGET)));
        assert!(takes_slop(facts(ViewFacts::FOCUS_TARGET)));
    }

    // ---- the registry

    #[test]
    fn a_view_that_asks_for_slop_is_set_each_pass_and_cleared_when_it_stops() {
        let mut k = SyncedKeys::default();
        assert_eq!(k.note(10, false), SyncAction::Nothing, "never asked");
        assert_eq!(k.note(10, true), SyncAction::Set);
        assert_eq!(k.note(10, true), SyncAction::Set, "pushed again: a reused address starts from this view");
        assert_eq!(k.len(), 1);
        assert_eq!(k.note(10, false), SyncAction::Clear);
        assert_eq!(k.note(10, false), SyncAction::Nothing);
        assert_eq!(k.len(), 0);
    }

    #[test]
    fn a_torn_down_view_is_forgotten_once() {
        let mut k = SyncedKeys::default();
        k.note(10, true);
        assert!(k.forget(10));
        assert!(!k.forget(10));
        assert_eq!(k.note(10, false), SyncAction::Nothing, "nothing left to clear");
    }

    // ---- the remap

    /// A 28 px button at (100, 100) with a 44 px tap area, touch slop 8 px,
    /// pressed 6 px below its box.
    fn shift_for_near_miss() -> PointerShift {
        let s = resolve_press(&app().0, pt(114.0, 134.0)).unwrap();
        PointerShift::from_shift(&s, 8.0)
    }

    fn inside_box_plus_slop(s: &PointerShift, p: TouchPoint) -> bool {
        // What `View.pointInView(x, y, touchSlop)` asks.
        p.x >= s.own.x - s.touch_slop
            && p.x < s.own.x + s.own.width + s.touch_slop
            && p.y >= s.own.y - s.touch_slop
            && p.y < s.own.y + s.own.height + s.touch_slop
    }

    #[test]
    fn the_press_starts_where_the_probe_point_is() {
        let s = shift_for_near_miss();
        let at = s.map(pt(114.0, 134.0));
        assert_eq!(at, pt(114.0, 121.0));
        assert!(s.own.contains(at));
    }

    #[test]
    fn a_finger_that_stays_in_the_tap_area_keeps_the_press_wherever_it_goes_in_it() {
        let s = shift_for_near_miss();
        // Every point of the tap area, a finger sliding across the control
        // included, stays inside the box plus the touch slop.
        let mut y = s.tap.y;
        while y < s.tap.y + s.tap.height {
            let mut x = s.tap.x;
            while x < s.tap.x + s.tap.width {
                let mapped = s.map(pt(x, y));
                assert!(inside_box_plus_slop(&s, mapped), "({x}, {y}) -> {mapped:?}");
                x += 1.0;
            }
            y += 1.0;
        }
    }

    #[test]
    fn a_finger_that_leaves_the_tap_area_ends_the_press_even_next_to_its_start() {
        let s = shift_for_near_miss();
        // Just past each edge of the tap area, including the side it started on.
        for p in [pt(114.0, 136.0), pt(114.0, 91.9), pt(91.9, 114.0), pt(136.0, 114.0), pt(300.0, 300.0)] {
            assert!(!inside_box_plus_slop(&s, s.map(p)), "{p:?} -> {:?}", s.map(p));
        }
    }

    #[test]
    fn a_tap_area_smaller_than_the_touch_slop_still_ends_at_its_edge() {
        // Reach 2 with Android's 8 px slop: the finger past the tap area is
        // inside "box plus touch slop" for the real position, not the mapped.
        let s = PointerShift {
            dx: 0.0,
            dy: -3.0,
            own: rect(100.0, 100.0, 28.0, 28.0),
            tap: rect(98.0, 98.0, 32.0, 32.0),
            touch_slop: 8.0,
            free_x: false,
            free_y: false,
        };
        assert!(inside_box_plus_slop(&s, s.map(pt(114.0, 129.5))));
        assert!(!inside_box_plus_slop(&s, s.map(pt(114.0, 130.5))), "0.5 past the tap area");
        assert!(!inside_box_plus_slop(&s, s.map(pt(97.5, 114.0))));
    }

    #[test]
    fn the_remap_keeps_the_swipe_deltas_an_ancestor_scroller_measures() {
        let s = shift_for_near_miss();
        // Moving 5 px along the tap area moves the mapped point by 5.
        let a = s.map(pt(114.0, 134.0));
        let b = s.map(pt(114.0, 131.0));
        assert_eq!(a.y - b.y, 3.0);
        // Leaving the tap area is a jump larger than the touch slop, so the
        // scroller takes the gesture then.
        let out = s.map(pt(114.0, 140.0));
        assert!(out.y - a.y > s.touch_slop);
    }

    fn id_shift(dy: f32, y: f32) -> PointerShift {
        PointerShift {
            dx: 0.0,
            dy,
            own: rect(100.0, y, 28.0, 28.0),
            tap: rect(92.0, y - 8.0, 44.0, 44.0),
            touch_slop: 8.0,
            free_x: false,
            free_y: false,
        }
    }

    #[test]
    fn two_fingers_each_keep_their_own_shift_and_the_first_up_ends_only_its_own() {
        let mut book = ShiftBook::default();
        let first = id_shift(-13.0, 100.0);
        let second = id_shift(-13.0, 300.0);
        // Finger 0 down in slop of the first button.
        book.before(Action::Down, Some((0, first)));
        assert_eq!(book.map(0, pt(114.0, 134.0)), pt(114.0, 121.0));
        book.after(Action::Down);
        // Finger 1 down in slop of the second: resolved on its own down.
        book.before(Action::PointerDown(1), Some((1, second)));
        assert_eq!(book.map(1, pt(114.0, 334.0)), pt(114.0, 321.0));
        assert_eq!(book.map(0, pt(114.0, 134.0)), pt(114.0, 121.0), "the first is unchanged");
        book.after(Action::PointerDown(1));
        // A move carries both.
        book.before(Action::Move, None);
        assert_eq!(book.map(0, pt(114.0, 133.0)), pt(114.0, 120.0));
        assert_eq!(book.map(1, pt(114.0, 333.0)), pt(114.0, 320.0));
        book.after(Action::Move);
        // Finger 0 lifts: the event still carries its shift, then it is gone.
        book.before(Action::PointerUp(0), None);
        assert_eq!(book.map(0, pt(114.0, 133.0)), pt(114.0, 120.0), "the up itself is shifted");
        book.after(Action::PointerUp(0));
        assert_eq!(book.map(0, pt(114.0, 133.0)), pt(114.0, 133.0), "its pointer id is free");
        assert_eq!(book.map(1, pt(114.0, 333.0)), pt(114.0, 320.0), "the other finger keeps its shift");
        // The last finger lifts.
        book.before(Action::Up, None);
        book.after(Action::Up);
        assert!(book.is_empty());
    }

    /// A 20 dp box that asks for a 44 dp tap area, inside a list that
    /// scrolls up and down when `scroller` is set.
    fn short_button_in_list(scroller: bool) -> PointerShift {
        let mut s = FakeSource::new(400.0, 800.0);
        let app = s.add(0, rect(0.0, 0.0, 400.0, 800.0), 0, None);
        let host = if scroller { s.add(app, rect(0.0, 0.0, 400.0, 800.0), ViewFacts::SCROLLER | ViewFacts::SCROLLS_Y, None) } else { app };
        let hs = HitSlop { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0, min_size: 44.0 };
        s.add(host, rect(100.0, 100.0, 28.0, 20.0), OWNER, Some(hs));
        let shift = resolve_press(&s, pt(114.0, 130.0)).expect("10 dp under the box");
        PointerShift::from_shift(&shift, 8.0)
    }

    #[test]
    fn regression_a_swipe_from_slop_moves_the_mapped_point_with_the_finger() {
        // A press 10 dp below a short box, then a swipe up. The list around
        // it must see the finger's own movement at every step.
        let s = short_button_in_list(true);
        let down = s.map(pt(114.0, 130.0));
        let mut y = 130.0;
        while y > 60.0 {
            y -= 1.0;
            let at = s.map(pt(114.0, y));
            assert_eq!(at.y - down.y, y - 130.0, "the mapped point left the finger at y {y}");
        }
        // Down, too.
        let mut y = 130.0;
        while y < 200.0 {
            y += 1.0;
            assert_eq!(s.map(pt(114.0, y)).y - down.y, y - 130.0);
        }
    }

    #[test]
    fn an_axis_no_ancestor_can_scroll_keeps_the_clamp() {
        let s = short_button_in_list(false);
        assert!(!s.free_y && !s.free_x);
        let down = s.map(pt(114.0, 130.0));
        let part = s.map(pt(114.0, 100.0));
        assert_eq!(part.y - down.y, -22.0, "the clamp holds the press at the box's edge plus the touch slop");
        assert!(s.own.contains(down));
    }

    #[test]
    fn only_the_axis_an_ancestor_can_scroll_is_free() {
        let s = short_button_in_list(true);
        assert!(s.free_y);
        assert!(!s.free_x, "the list does not scroll sideways");
        // Sideways, the clamp still holds the press on the box.
        let a = s.map(pt(114.0, 130.0));
        let b = s.map(pt(135.0, 130.0));
        assert!(b.x <= s.own.x + s.own.width + 7.0 && a.x >= s.own.x, "{a:?} {b:?}");
        let c = s.map(pt(140.0, 130.0));
        assert!(c.x > s.own.x + s.own.width + 8.0, "past the tap area the press is pushed out: {c:?}");
    }

    #[test]
    fn a_second_finger_on_the_box_adds_no_shift() {
        let mut book = ShiftBook::default();
        book.before(Action::Down, Some((0, id_shift(-13.0, 100.0))));
        book.after(Action::Down);
        book.before(Action::PointerDown(1), None);
        assert_eq!(book.map(1, pt(250.0, 250.0)), pt(250.0, 250.0));
        assert_eq!(book.map(0, pt(114.0, 134.0)), pt(114.0, 121.0));
    }

    #[test]
    fn a_cancel_ends_every_shift() {
        let mut book = ShiftBook::default();
        book.before(Action::Down, Some((0, id_shift(-13.0, 100.0))));
        book.before(Action::PointerDown(1), Some((1, id_shift(-13.0, 300.0))));
        book.before(Action::Cancel, None);
        assert_eq!(book.map(0, pt(114.0, 134.0)), pt(114.0, 121.0), "the cancel is still shifted");
        book.after(Action::Cancel);
        assert!(book.is_empty());
        assert_eq!(book.map(1, pt(114.0, 334.0)), pt(114.0, 334.0));
    }

    #[test]
    fn a_gesture_that_ended_without_an_up_or_cancel_leaks_nothing_into_the_next() {
        let mut book = ShiftBook::default();
        book.before(Action::Down, Some((0, id_shift(-13.0, 100.0))));
        book.after(Action::Down);
        // No Up, no Cancel: the next gesture's Down arrives. Its own press
        // is on the box (nothing resolved) and must see no old shift.
        book.before(Action::Down, None);
        assert!(book.is_empty());
        assert_eq!(book.map(0, pt(114.0, 134.0)), pt(114.0, 134.0));
    }

    // ---- the Kotlin side

    const KOTLIN: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustHitSlop.kt");

    fn kotlin_const(name: &str) -> u32 {
        let needle = format!("const val {name} = ");
        let rest = KOTLIN.split(&needle).nth(1).unwrap_or_else(|| panic!("RustHitSlop.kt has no `{name}`"));
        rest.split(|c: char| !c.is_ascii_digit()).next().unwrap().parse().unwrap()
    }

    #[test]
    fn kotlin_source_matches() {
        assert_eq!(kotlin_const("CLICKABLE"), ViewFacts::CLICKABLE);
        assert_eq!(kotlin_const("PASSIVE"), ViewFacts::PASSIVE);
        assert_eq!(kotlin_const("SCROLLS_X"), ViewFacts::SCROLLS_X);
        assert_eq!(kotlin_const("SCROLLS_Y"), ViewFacts::SCROLLS_Y);
        assert_eq!(kotlin_const("FOCUS_TARGET"), ViewFacts::FOCUS_TARGET);
        assert_eq!(kotlin_const("PRESS_ACTION"), ViewFacts::PRESS_ACTION);
        assert_eq!(kotlin_const("SURFACE"), ViewFacts::SURFACE);
        assert_eq!(kotlin_const("KEEPS_KEYBOARD"), ViewFacts::KEEPS_KEYBOARD);
        assert_eq!(kotlin_const("EDIT_TEXT"), ViewFacts::EDIT_TEXT);
        assert_eq!(kotlin_const("TOUCH_LISTENER"), ViewFacts::TOUCH_LISTENER);
        assert_eq!(kotlin_const("SLIDER"), ViewFacts::SLIDER);
        assert_eq!(kotlin_const("SCROLLER"), ViewFacts::SCROLLER);
        assert_eq!(kotlin_const("EMBEDDED"), ViewFacts::EMBEDDED);
        assert_eq!(kotlin_const("CLIPS_OUTLINE"), ViewFacts::CLIPS_OUTLINE);
        assert_eq!(kotlin_const("POINTER_EVENTS_AUTO"), 1);
        assert_eq!(kotlin_const("POINTER_EVENTS_NONE"), 2);
        // The remap's clamp and push-out margins.
        assert!(KOTLIN.contains("touchSlop - 1f"), "the in-area clamp");
        assert!(KOTLIN.contains("ownLo - touchSlop - 1f"), "the push below the tap area");
        assert!(KOTLIN.contains("ownHi + touchSlop + 1f"), "the push above the tap area");
    }
}
