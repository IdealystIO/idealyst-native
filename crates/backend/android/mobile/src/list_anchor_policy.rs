//! End anchoring (`ListAnchor::End`) and the edge observers on a
//! `RecyclerView`: the frame the shared rules
//! (`runtime_shared::primitives::virtualizer_anchor`) run in. Un-gated so
//! the tests run on the host; the JNI half is `RustEndAnchor` in
//! `RustListAdapter.kt` and its exports in `imp/jni_exports.rs`.
//!
//! A `RecyclerView` lays out only the rows near the reader and knows no
//! absolute offset (`computeVerticalScrollOffset` is an estimate from the
//! average row). So every layout pass sends a [`Snapshot`] of the rows it
//! laid out, relative to the viewport's leading edge, and the frame is
//! built from it:
//!
//! - With row 0 laid out, the offset is exact: how far row 0 starts above
//!   the viewport. Otherwise it is the toolkit's estimate; the rules only
//!   take differences of positions inside one snapshot, which are exact.
//! - With the last row laid out, the content ends exactly where it does.
//!   Otherwise it ends [`UNSEEN_MARGIN`] past the viewport: not at the end,
//!   and no restore is clamped short of a row it can't see.
//!
//! The layout manager runs [`ListAnchorState::layout`] after
//! `LinearLayoutManager.onLayoutChildren` (grids included: `GridLayoutManager`
//! has no `stackFromEnd`) and applies the result in the same pass:
//! `scrollVerticallyBy(delta)`, as `LinearLayoutManager` closes its own end
//! gap, or `offsetChildrenVertical(shift)` to sit short content at the end
//! (rule 4). Before the pass, a pinned list whose last row is not laid out
//! asks for it with `scrollToPosition` ([`ListAnchorState::pinned`]).

use std::cell::{Cell, RefCell};

use runtime_shared::primitives::virtualizer::ItemKey;
use runtime_shared::primitives::virtualizer_anchor::{
    end_leading_pad, is_at_end, AnchorDriver, AnchorGeometry, EdgeEvents, RowSpan, VirtualizerAnchor,
};

/// How far past the viewport the content is taken to reach while its last
/// row is not laid out, in dp.
pub(crate) const UNSEEN_MARGIN: f32 = 100_000.0;

/// The rows one layout pass laid out, in dp along the scroll axis,
/// relative to the viewport's leading edge (inside the list's padding).
#[derive(Clone, Debug, Default)]
pub(crate) struct Snapshot {
    pub viewport: f32,
    /// The toolkit's offset estimate, used while row 0 is not laid out.
    pub estimated_offset: f32,
    pub rows: Vec<(ItemKey, f32, f32)>,
    /// Row 0's leading edge, when it is laid out.
    pub first_start: Option<f32>,
    /// The last row's trailing edge, when it is laid out.
    pub last_end: Option<f32>,
}

impl Snapshot {
    /// The same rows moved by `by`.
    fn shifted(&self, by: f32) -> Self {
        Self {
            rows: self.rows.iter().map(|&(k, s, e)| (k, s + by, e + by)).collect(),
            first_start: self.first_start.map(|v| v + by),
            last_end: self.last_end.map(|v| v + by),
            ..self.clone()
        }
    }
}

/// What the layout manager does after its pass, in dp: the shift first,
/// then the scroll.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Correction {
    /// Scroll by this much (`scrollVerticallyBy`).
    pub delta: f32,
    /// Move every laid-out row by this much (`offsetChildrenVertical`).
    pub shift: f32,
}

/// One list's driver and the short-content pad it last applied.
pub(crate) struct ListAnchorState {
    driver: RefCell<AnchorDriver>,
    /// The pad rows were shifted by on the last pass: part of the layout,
    /// not of the scroll offset.
    pad: Cell<f32>,
    /// Whether the last settle or scroll found the list at its end, for
    /// `VirtualizerHandle::is_at_end`: the toolkit's own
    /// `canScrollVertically` counts the pad as range.
    at_end: Cell<bool>,
    /// The snapshot of the last settle or scroll: where the rows are now,
    /// for [`hold_in_place`](Self::hold_in_place), which runs outside a
    /// layout pass.
    last: RefCell<Option<Snapshot>>,
}

/// A [`Snapshot`] in the shared rules' frame, given the applied pad.
struct Frame<'a> {
    s: &'a Snapshot,
    pad: f32,
}

impl Frame<'_> {
    fn origin(&self) -> f32 {
        match self.s.first_start {
            // Row 0 starts `pad` into the viewport at offset 0.
            Some(start) => self.pad - start,
            None => self.s.estimated_offset,
        }
    }
}

impl AnchorGeometry for Frame<'_> {
    fn offset(&self) -> f32 {
        self.origin()
    }

    fn viewport(&self) -> f32 {
        self.s.viewport
    }

    fn content(&self) -> f32 {
        let o = self.origin();
        match self.s.last_end {
            // With the pad applied, the last row ends at the viewport's end
            // and the offset reads 0: the pad adds no range.
            Some(end) => o + end,
            None => o + self.s.viewport + UNSEEN_MARGIN,
        }
    }

    fn rows(&self) -> Vec<RowSpan> {
        let o = self.origin();
        self.s.rows.iter().map(|&(key, start, end)| RowSpan { key, start: o + start, end: o + end }).collect()
    }

    fn row_end(&self, key: ItemKey) -> Option<f32> {
        let o = self.origin();
        self.s.rows.iter().find(|r| r.0 == key).map(|r| o + r.2)
    }
}

impl ListAnchorState {
    pub(crate) fn new(anchor: VirtualizerAnchor) -> Self {
        Self {
            driver: RefCell::new(AnchorDriver::new(anchor)),
            pad: Cell::new(0.0),
            at_end: Cell::new(true),
            last: RefCell::new(None),
        }
    }

    /// A live `start_reached_threshold`.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn set_start_threshold(&self, px: f32) {
        self.driver.borrow_mut().set_start_threshold(px);
    }

    /// Before a pass: whether to bring the last row in
    /// (`scrollToPosition(count - 1)`) because the list is pinned.
    pub(crate) fn pinned(&self) -> bool {
        self.driver.borrow().is_pinned()
    }

    /// After the toolkit's pass: the correction that puts the reader back.
    pub(crate) fn layout(&self, s: &Snapshot) -> Correction {
        if s.viewport <= 0.0 {
            return Correction::default();
        }
        let end = self.driver.borrow().is_end();
        // Rule 4: all of it laid out and shorter than the viewport.
        if let (true, Some(first), Some(last)) = (end, s.first_start, s.last_end) {
            let pad = end_leading_pad(s.viewport, last - first);
            if pad > 0.0 || self.pad.get() > 0.0 {
                self.pad.set(pad);
                return Correction { delta: 0.0, shift: pad - first };
            }
        }
        // A pad left from an earlier pass that the toolkit did not undo
        // (it keeps laid-out rows where they were) goes first.
        let leftover = match s.first_start {
            Some(first) if self.pad.get() > 0.0 && first > 0.0 => first,
            _ => 0.0,
        };
        self.pad.set(0.0);
        let shifted;
        let s = if leftover > 0.0 {
            shifted = s.shifted(-leftover);
            &shifted
        } else {
            s
        };
        let g = Frame { s, pad: 0.0 };
        let target = self.driver.borrow().restore_target(&g);
        Correction { delta: target.map_or(0.0, |t| t - g.offset()), shift: -leftover }
    }

    /// After the correction is applied, with a fresh snapshot: recapture
    /// and sample the edges.
    pub(crate) fn settled(&self, s: &Snapshot) -> EdgeEvents {
        let g = Frame { s, pad: self.pad.get() };
        self.note_at_end(&g);
        let events = self.driver.borrow_mut().settled(&g);
        *self.last.borrow_mut() = Some(s.clone());
        events
    }

    /// A scroll by the reader (or `scrollBy`): recapture and sample.
    pub(crate) fn scrolled(&self, s: &Snapshot) -> EdgeEvents {
        let g = Frame { s, pad: self.pad.get() };
        self.note_at_end(&g);
        let events = self.driver.borrow_mut().scroll_event(&g);
        *self.last.borrow_mut() = Some(s.clone());
        events
    }

    fn note_at_end(&self, g: &Frame) {
        if g.viewport() > 0.0 {
            self.at_end.set(is_at_end(g.offset(), g.viewport(), g.content()));
        }
    }

    /// Whether the list was at its end when last sampled.
    pub(crate) fn at_end(&self) -> bool {
        self.at_end.get()
    }

    /// `VirtualizerHandle::scroll_to_end`: pinned before the scroll that
    /// confirms it.
    pub(crate) fn pin(&self) {
        self.driver.borrow_mut().pin();
    }

    /// `VirtualizerHandle::scroll_to_index` put the row showing `key` at the
    /// leading edge, `lead` past it: hold it there until the reader scrolls
    /// (`AnchorDriver::hold_row`). The offset in this frame is only known
    /// inside a layout pass, so the next settle records it.
    pub(crate) fn hold(&self, key: ItemKey, lead: f32) {
        self.driver.borrow_mut().hold_row(key, lead, None);
    }

    /// `VirtualizerHandle::hold_leading`: hold the row showing `key` where
    /// the last settle or scroll left it (`AnchorDriver::hold_in_place`).
    /// The rows have not moved since: any layout pass or scroll in between
    /// would have sent a newer snapshot. Nothing happens when the row is
    /// not laid out.
    pub(crate) fn hold_in_place(&self, key: ItemKey) {
        let last = self.last.borrow();
        let Some(s) = last.as_ref() else { return };
        let g = Frame { s, pad: self.pad.get() };
        self.driver.borrow_mut().hold_in_place(key, &g);
    }

    pub(crate) fn callbacks(&self) -> runtime_shared::primitives::virtualizer_anchor::EdgeCallbacks {
        self.driver.borrow().callbacks()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::ListAnchor;
    use std::rc::Rc;

    /// A `RecyclerView` that lays out only the rows overlapping its
    /// viewport, as a toolkit would: `offset` is the true offset, which
    /// the snapshot hides unless row 0 is laid out.
    struct List {
        sizes: Vec<(ItemKey, f32)>,
        offset: f32,
        viewport: f32,
        /// What the toolkit's estimate is off by.
        estimate_error: f32,
    }

    impl List {
        fn new(n: u64, viewport: f32) -> Self {
            Self { sizes: (0..n).map(|k| (k, 50.0)).collect(), offset: 0.0, viewport, estimate_error: 37.0 }
        }
        fn content(&self) -> f32 {
            self.sizes.iter().map(|r| r.1).sum()
        }
        fn max(&self) -> f32 {
            (self.content() - self.viewport).max(0.0)
        }
        fn snapshot(&self, pad: f32) -> Snapshot {
            let mut at = pad;
            let mut rows = Vec::new();
            let (mut first, mut last) = (None, None);
            let n = self.sizes.len();
            for (i, &(key, size)) in self.sizes.iter().enumerate() {
                let (start, end) = (at - self.offset, at + size - self.offset);
                at += size;
                if end > 0.0 && start < self.viewport {
                    rows.push((key, start, end));
                    if i == 0 {
                        first = Some(start);
                    }
                    if i == n - 1 {
                        last = Some(end);
                    }
                }
            }
            Snapshot {
                viewport: self.viewport,
                estimated_offset: self.offset + self.estimate_error,
                rows,
                first_start: first,
                last_end: last,
            }
        }
        /// The toolkit's own pass, then the anchor's correction, then the
        /// settle: what `onLayoutChildren` does. Like `LinearLayoutManager`,
        /// the toolkit lays out afresh for a pending `scrollToPosition` or
        /// a start gap it can close, and otherwise keeps the rows where the
        /// last pass (and its shift) left them.
        fn pass(&mut self, a: &ListAnchorState) -> f32 {
            let left = if a.pinned() {
                // `scrollToPosition(last)`: brought in at the trailing edge.
                self.offset = self.max();
                0.0
            } else if self.content() > self.viewport {
                0.0
            } else {
                a.pad.get()
            };
            let c = a.layout(&self.snapshot(left));
            self.offset = (self.offset + c.delta).clamp(0.0, self.max());
            let events = a.settled(&self.snapshot(a.pad.get()));
            a.callbacks().deliver(events);
            left + c.shift
        }
        fn scroll_to(&mut self, a: &ListAnchorState, to: f32) {
            self.offset = to.clamp(0.0, self.max());
            let events = a.scrolled(&self.snapshot(a.pad.get()));
            a.callbacks().deliver(events);
        }
        fn bottom_gap_of(&self, key: ItemKey) -> f32 {
            let mut at = 0.0;
            for &(k, size) in &self.sizes {
                at += size;
                if k == key {
                    return self.offset + self.viewport - at;
                }
            }
            unreachable!()
        }
    }

    fn end_anchor() -> ListAnchorState {
        ListAnchorState::new(VirtualizerAnchor { anchor: ListAnchor::End, ..Default::default() })
    }

    #[test]
    fn opens_at_its_end_and_stays_pinned_as_items_arrive() {
        let a = end_anchor();
        let mut l = List::new(60, 300.0);
        l.pass(&a);
        assert_eq!(l.offset, l.max(), "opened at the end");
        l.sizes.extend((60..65).map(|k| (k, 50.0)));
        l.pass(&a);
        assert_eq!(l.offset, l.max(), "pinned after an append");
    }

    #[test]
    fn keeps_the_readers_place_through_a_prepend_with_a_wrong_estimate() {
        let a = end_anchor();
        let mut l = List::new(60, 300.0);
        l.pass(&a);
        l.scroll_to(&a, 1200.0);
        let gap = l.bottom_gap_of(29);
        // The toolkit keeps the first row in view where it was (its own
        // start anchoring); the correction moves the reader by the prepend.
        l.sizes.splice(0..0, (100..110).map(|k| (k, 50.0)));
        l.offset += 500.0;
        l.pass(&a);
        assert_eq!(l.bottom_gap_of(29), gap, "the last row in view holds");
        l.sizes.push((200, 50.0));
        l.pass(&a);
        assert_eq!(l.bottom_gap_of(29), gap, "an arrival below moves nothing");
    }

    #[test]
    fn a_row_in_view_that_grows_pushes_the_rows_above_upward() {
        let a = end_anchor();
        let mut l = List::new(60, 300.0);
        l.pass(&a);
        l.scroll_to(&a, 1200.0);
        let gap = l.bottom_gap_of(29);
        l.sizes[26].1 += 40.0;
        l.pass(&a);
        assert_eq!(l.bottom_gap_of(29), gap);
        assert_eq!(l.offset, 1240.0);
    }

    fn top_of(l: &List, key: ItemKey) -> f32 {
        let mut at = 0.0;
        for &(k, size) in &l.sizes {
            if k == key {
                return at - l.offset;
            }
            at += size;
        }
        unreachable!()
    }

    /// #2967: a row held in place grows downward in a pinned list, where
    /// rule 2 would push it (and the rows above it) up; the toolkit keeps
    /// the laid-out rows where they were, and the correction holds the row.
    #[test]
    fn a_row_held_in_place_grows_downward_in_a_pinned_list() {
        let a = end_anchor();
        let mut l = List::new(60, 300.0);
        l.pass(&a);
        let top = top_of(&l, 57);
        a.hold_in_place(57);
        l.sizes[57].1 = 200.0;
        l.pass(&a);
        assert_eq!(top_of(&l, 57), top, "the expanded row stayed");
        assert!(!a.pinned());
        // Collapsing it again settles at the end: pinned once more.
        l.sizes[57].1 = 50.0;
        l.pass(&a);
        assert_eq!(l.offset, l.max());
        assert!(a.pinned());
    }

    #[test]
    fn holding_a_row_that_is_not_laid_out_does_nothing() {
        let a = end_anchor();
        let mut l = List::new(60, 300.0);
        a.hold_in_place(57);
        l.pass(&a);
        a.hold_in_place(3);
        assert!(a.pinned());
    }

    #[test]
    fn short_content_sits_at_the_end_and_reads_offset_zero() {
        let events = Rc::new(RefCell::new(Vec::new()));
        let e = events.clone();
        let a = ListAnchorState::new(VirtualizerAnchor {
            anchor: ListAnchor::End,
            on_at_end: Some(Rc::new(move |v| e.borrow_mut().push(v))),
            ..Default::default()
        });
        let mut l = List::new(3, 300.0);
        assert_eq!(l.pass(&a), 150.0, "rows sit 150 down");
        let g = Frame { s: &l.snapshot(150.0), pad: a.pad.get() };
        assert_eq!((g.offset(), g.content()), (0.0, 300.0), "no scroll range");
        assert!(a.at_end());
        assert_eq!(*events.borrow(), vec![true], "at its end");
        // A fourth row: the pad shrinks, wherever the toolkit left them.
        l.sizes.push((3, 50.0));
        assert_eq!(l.pass(&a), 100.0);
        // It grows past the viewport: the pad goes and the list is pinned.
        l.sizes.extend((4..20).map(|k| (k, 50.0)));
        assert_eq!(l.pass(&a), 0.0, "rows back at the top of their range");
        assert_eq!(l.offset, l.max());
    }

    /// The toolkit kept a pad from the last pass on rows that now
    /// overflow: the correction takes it back out before restoring.
    #[test]
    fn a_leftover_pad_is_undone() {
        let a = end_anchor();
        let l = List::new(3, 300.0);
        a.layout(&l.snapshot(0.0));
        assert_eq!(a.pad.get(), 150.0);
        // Ten rows, laid out from where the old ones sat: row 0 at 150 and
        // the last row not laid out.
        let mut big = List::new(10, 300.0);
        big.sizes.truncate(10);
        let mut s = big.snapshot(150.0);
        s.last_end = None;
        let c = a.layout(&s);
        assert_eq!(c.shift, -150.0);
        assert_eq!(a.pad.get(), 0.0);
    }

    #[test]
    fn a_start_anchored_list_is_never_corrected_but_reports_its_edges() {
        let reached = Rc::new(Cell::new(0));
        let r = reached.clone();
        let a = ListAnchorState::new(VirtualizerAnchor {
            on_start_reached: Some(Rc::new(move || r.set(r.get() + 1))),
            start_reached_threshold: 100.0,
            ..Default::default()
        });
        let mut l = List::new(60, 300.0);
        assert!(!a.pinned());
        assert_eq!(l.pass(&a), 0.0);
        assert_eq!(l.offset, 0.0);
        l.scroll_to(&a, 1200.0);
        let ev = a.scrolled(&l.snapshot(0.0));
        assert!(!ev.start_reached);
        l.offset = 60.0;
        let ev = a.scrolled(&l.snapshot(0.0));
        assert!(ev.start_reached, "exact once row 0 is laid out");
    }
}
