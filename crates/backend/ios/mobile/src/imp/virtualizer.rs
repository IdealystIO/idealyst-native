//! The virtualizer primitive — `UICollectionView` with a flow layout
//! that drives real cell recycling. Supports vertical and horizontal
//! single-section lists.
//!
//! Architecture:
//!
//! - The collection view is a `UICollectionView` (`IdealystCollectionView`,
//!   which overrides the z-ordered `hitTest:` and `layoutSubviews` for end
//!   anchoring), built
//!   with a `UICollectionViewFlowLayout` instance. Scroll direction
//!   is set from the `horizontal` flag handed to
//!   `VirtualizerOps::create_virtualizer`.
//! - A custom `NSObject` subclass [`VirtualizerDataSource`] implements
//!   `UICollectionViewDataSource` + `UICollectionViewDelegateFlowLayout`
//!   and trampolines every lifecycle event back to the
//!   `VirtualizerCallbacks` the framework handed us. It also tracks
//!   the orientation so `sizeForItemAt` returns axis-correct sizes.
//! - A stock `UICollectionViewCell` hosts a single child UIView produced
//!   by `callbacks.mount_item(idx)`. On reuse, or when a data change takes
//!   its item away, the cell's host child is removed and
//!   `callbacks.release_item(scope_id)` fires so the per-item Scope drops
//!   (freeing every Signal / Effect nested inside the item).
//!
//! ## Cell hosting
//!
//! Each cell carries a single hosted subview pinned to the cell's
//! `contentView` via the autoresizing mask. The hosted view is the
//! framework-produced node returned by `callbacks.mount_item(idx)`.
//! UICollectionView recycles cells aggressively; on every
//! `cellForItemAt`, if the cell still has a previously-hosted view,
//! we first release that item's scope and detach the old subview,
//! then mount a fresh one.
//!
//! ## Item-size strategy
//!
//! `ItemSize::Known`: the data source returns `callbacks.item_size(idx)`
//! as the cell's main-axis size (height in vertical mode, width in
//! horizontal mode); the cross axis is the collection view's bounds minus
//! content inset (divided by the lane count for a grid).
//!
//! `ItemSize::Measured`: the same, with `item_size(idx)` starting at the
//! author's estimate and replaced by each row's rendered size. The hosted
//! row is a detached Taffy root that the layout pass lays out against its
//! cell's `contentView` bounds and, for a Measured list, measures there
//! first (`LayoutTree::measure_main`); a size its cell does not have is
//! reported through `callbacks.set_measured_size` and the collection
//! view's layout is invalidated. See "Row boxes and measurement" below.
//!
//! ## Sections
//!
//! Multi-section lists (sticky headers, section insets, grouped data)
//! also block on a framework-core gap: `VirtualizerCallbacks` is flat
//! — `item_count` returns the global item count and `item_key` /
//! `item_size` / `mount_item` are keyed by a flat `usize` index. The
//! UICollectionView side trivially supports sections; the missing
//! piece is a section-aware `VirtualizerCallbacks` shape.
//!
//! ## Ownership / safety
//!
//! - UIKit holds the dataSource + delegate as **weak** references.
//!   We retain the `VirtualizerDataSource` in a side map keyed by the
//!   collection view's pointer so it outlives the collection view; the
//!   map entry is removed in `release_virtualizer`.
//! - The `VirtualizerCallbacks` live inside the data source's ivars
//!   (an `Rc`-wrapped struct) — they're freed when the data source
//!   drops, which happens at `release_virtualizer` time. This is what
//!   prevents queued UIKit callbacks from firing into a freed Signal
//!   slot after the framework scope has dropped.
//! - The map of `scope_id -> cell_ptr -> child_view` lives on the data
//!   source so we can release the right scope on reuse / teardown.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use runtime_shared::primitives::virtualizer::{ContentInset, ItemKey};
use runtime_shared::primitives::virtualizer_anchor::{
    self as anchor_rules, AnchorDriver, AnchorGeometry, RowSpan, VirtualizerAnchor,
};
use runtime_shared::primitives::virtualizer_diff::{diff_keys, KeyedUpdate, MAX_BATCH_OPS};
use runtime_shared::{VirtualizerCallbacks, VirtualLayout};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol};
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{
    CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker, NSInteger, NSObject as NSObjectFoundation,
};
use objc2_ui_kit::{UIView, UIViewAutoresizing};

use super::IosNode;

// =========================================================================
// Per-cell state — what scope_id is currently mounted in this cell, and
// the hosted child UIView (so we can detach it on reuse / teardown).
// =========================================================================

#[derive(Clone)]
struct CellMount {
    scope_id: u64,
    /// The item key the row was mounted for.
    key: ItemKey,
    child: Retained<UIView>,
}

/// Retire a cell's hosted subtree: drop its layout-side registration
/// FIRST, then detach it, then free the framework scope.
///
/// The order is load-bearing. `unregister_subtree` walks `subviews()`
/// to find the descendants, so it must run while the row is still
/// attached — and it is what stops the row from leaking. Without it a
/// released row keeps its `view_to_layout` entry (a STRONG
/// `Retained<UIView>`) and its Taffy node, and because the row was
/// mounted DETACHED its node is a Taffy ROOT: every later
/// `run_layout_pass_global` finds the dead root and recomputes it
/// against the viewport. That is the same leak `unregister_subtree`
/// was written for on the tab-switch path, and the virtualizer had it
/// far worse — measured on a phone, scrolling a 50-row list took
/// `registered_views` from 161 to 13801 and the Taffy root count from
/// 3 to 123, neither ever falling, with layout passes stalling the
/// main thread for up to 438 ms.
///
/// `with_backend` takes the backend only if it is free (`try_borrow_mut`),
/// so this is a no-op on the teardown path, where the whole collection
/// view is being released under a live borrow and its subtree is
/// unregistered by the parent's own `clear_children`.
fn retire_mount(mount: &CellMount, release: Option<&Rc<dyn Fn(u64)>>) {
    ROWS.with(|r| r.borrow_mut().remove(&view_key(&mount.child)));
    crate::imp::with_backend(|b| b.unregister_subtree(&mount.child));
    unsafe { mount.child.removeFromSuperview() };
    if let Some(release) = release {
        (release)(mount.scope_id);
    }
}

// =========================================================================
// Row boxes and measurement.
//
// A mounted row is a Taffy ROOT (it is built detached and hosted in a
// cell's `contentView`, outside the framework tree). The layout pass
// computes every root against a box; a row's box is its cell's
// `contentView` bounds — the cross extent UIKit gave the cell (the list's
// width less its insets) by the main extent `sizeForItemAt` returned.
// Computed against the viewport instead, every row was laid out
// window-wide: in a list padded 16pt each side a card was 402pt in a
// 370pt cell, and its right 32pt — where its actions menu sits — was off
// screen.
//
// A row of an `ItemSize::Measured` list is also MEASURED in that pass
// (`LayoutTree::measure_main` at the cell's cross extent). A row whose
// content needs a different main extent than its cell reports it through
// `set_measured_size` — the vocabulary keeps it by item key, so
// `item_size(idx)` (what `sizeForItemAt` reads) returns it from then on —
// and the collection view's layout is invalidated so its cells take the
// new sizes. Without this the list spaced rows by the author's estimate
// forever: 132pt-estimated cards that were 200pt tall overlapped the next
// card by 58pt.
// =========================================================================

/// What the layout pass needs about a mounted row.
struct Row {
    scope_id: u64,
    /// `Some` for a row of an `ItemSize::Measured` list.
    measure: Option<RowMeasure>,
}

#[derive(Clone)]
struct RowMeasure {
    report: Rc<dyn Fn(u64, f32)>,
    horizontal: bool,
    /// The collection view, to invalidate after a report.
    list: Retained<UIView>,
}

thread_local! {
    /// Mounted rows by their root view's key. An entry lives exactly as
    /// long as the row is hosted (inserted in `cell_for_item_impl`,
    /// removed in `retire_mount`).
    static ROWS: RefCell<HashMap<usize, Row>> = RefCell::new(HashMap::new());
}

fn view_key(view: &UIView) -> usize {
    view as *const UIView as usize
}

/// The box a mounted row is laid out against: its cell's `contentView`
/// bounds. `None` for a view that is not a hosted row, or a cell UIKit
/// has not sized yet.
pub(crate) fn row_box(key: usize, view: &UIView) -> Option<(f32, f32)> {
    if !ROWS.with(|r| r.borrow().contains_key(&key)) {
        return None;
    }
    let content: Option<Retained<UIView>> = unsafe { msg_send_id![view, superview] };
    let bounds: CGRect = unsafe { msg_send![&content?, bounds] };
    let (w, h) = (bounds.size.width as f32, bounds.size.height as f32);
    (w > 0.0 && h > 0.0).then_some((w, h))
}

/// A row the layout pass must measure: `(scope id, how to report,
/// horizontal, the list)`. `None` unless the row's list is `Measured`.
pub(crate) fn measured_row(key: usize) -> Option<(u64, Rc<dyn Fn(u64, f32)>, bool, Retained<UIView>)> {
    ROWS.with(|r| {
        let rows = r.borrow();
        let row = rows.get(&key)?;
        let m = row.measure.as_ref()?;
        Some((row.scope_id, m.report.clone(), m.horizontal, m.list.clone()))
    })
}

/// Re-query every item size after a measured size changed: UIKit then
/// resizes the affected cells (and moves the ones after them), and the
/// next layout pass lays their rows out at the new boxes.
///
/// Called from a microtask, never inside the layout pass: applying the
/// new layout can dequeue cells for rows that just scrolled into range,
/// and mounting a row borrows the backend the pass is holding.
pub(crate) fn relayout_measured(list: &UIView) {
    let ds = data_source_of(list);
    if let Some(ds) = &ds {
        ds.anchor_before(list);
    }
    let layout: *mut objc2::runtime::AnyObject = unsafe { msg_send![list, collectionViewLayout] };
    if !layout.is_null() {
        let _: () = unsafe { msg_send![layout, invalidateLayout] };
    }
    let _: () = unsafe { msg_send![list, layoutIfNeeded] };
    if let Some(ds) = &ds {
        ds.anchor_settle(list);
    }
}

/// The list's data source (which is also its delegate and holds its
/// anchor state), or `None` once it is released.
fn data_source_of(list: &UIView) -> Option<Retained<VirtualizerDataSource>> {
    let ds: Option<Retained<NSObject>> = unsafe { msg_send_id![list, dataSource] };
    let ds = ds?;
    let is_ours: bool = unsafe { msg_send![&ds, isKindOfClass: VirtualizerDataSource::class()] };
    if !is_ours {
        return None;
    }
    // SAFETY: checked to be a `VirtualizerDataSource` just above.
    Some(unsafe { Retained::cast::<VirtualizerDataSource>(ds) })
}

// =========================================================================
// End anchoring (`ListAnchor::End`) and the edge observers.
//
// The rules are `runtime_shared::primitives::virtualizer_anchor`'s, run by
// its `AnchorDriver` over [`ListGeometry`]. UIKit has no reverse layout, so
// the list keeps the reader's place by setting `contentOffset` after each
// geometry change: a data change ([`VirtualizerDataSource::apply_data_change`]),
// a measured size ([`relayout_measured`]), and a bounds change
// ([`IdealystCollectionView`]'s `layoutSubviews`: a keyboard, a rotation,
// the first layout that gives the list a size). Scroll events only
// recapture (`scrollViewDidScroll:`). Content shorter than the list is
// pushed to its end by `contentInset.top` (`.left` when horizontal), which
// the framework does not otherwise use: the safe area reaches a list
// through `contentInsetAdjustmentBehavior`, which UIKit adds on top. That
// inset is left out of every offset the list reports or accepts
// (`on_scroll`, the handle), so a short list reads 0 as on web.
// =========================================================================

/// A collection view seen through the anchor rules' frame: offsets from
/// the top of the scroll range (`contentOffset` + the adjusted inset), and
/// rows from the layout's attributes in the same frame.
struct ListGeometry<'a> {
    cv: &'a UIView,
    ds: &'a VirtualizerDataSource,
    horizontal: bool,
}

impl ListGeometry<'_> {
    fn insets(&self) -> UIEdgeInsets {
        unsafe { msg_send![self.cv, adjustedContentInset] }
    }

    /// The leading adjusted inset: where the scroll range starts.
    fn lead(&self) -> f64 {
        let i = self.insets();
        if self.horizontal { i.left } else { i.top }
    }

    fn item_span(&self, idx: usize) -> Option<(f32, f32)> {
        let layout: Retained<NSObject> = unsafe { msg_send_id![self.cv, collectionViewLayout] };
        let path = index_path(idx);
        let attrs: Option<Retained<NSObject>> =
            unsafe { msg_send_id![&layout, layoutAttributesForItemAtIndexPath: &*path] };
        let frame: CGRect = unsafe { msg_send![&attrs?, frame] };
        let lead = self.lead();
        Some(if self.horizontal {
            ((frame.origin.x + lead) as f32, (frame.origin.x + frame.size.width + lead) as f32)
        } else {
            ((frame.origin.y + lead) as f32, (frame.origin.y + frame.size.height + lead) as f32)
        })
    }

    fn set_offset(&self, t: f32) {
        let current: CGPoint = unsafe { msg_send![self.cv, contentOffset] };
        let raw = t as f64 - self.lead();
        let next = if self.horizontal { CGPoint::new(raw, current.y) } else { CGPoint::new(current.x, raw) };
        // `setContentOffset:animated:` (even with NO) stops every scroll
        // animation, a fling's deceleration included, and this runs mid-fling
        // each time a row scrolling in is measured. So while the reader is
        // touching or a fling decelerates, the `contentOffset` property
        // setter moves the content and the fling runs on from there.
        //
        // Otherwise the stop is wanted: when measured rows shrink the content,
        // UIKit starts its own animated offset adjustment
        // (`-[UIScrollView _adjustContentOffsetIfNecessary]`, which it skips
        // during a drag or deceleration), and left running it drags the
        // offset back from the restore: a list opens at its top, not its end.
        if self.reader_in_motion() {
            let _: () = unsafe { msg_send![self.cv, setContentOffset: next] };
        } else {
            let _: () = unsafe { msg_send![self.cv, setContentOffset: next, animated: false] };
        }
    }

    /// Whether the reader is touching the list or a fling is decelerating.
    fn reader_in_motion(&self) -> bool {
        let tracking: bool = unsafe { msg_send![self.cv, isTracking] };
        let dragging: bool = unsafe { msg_send![self.cv, isDragging] };
        let decelerating: bool = unsafe { msg_send![self.cv, isDecelerating] };
        tracking || dragging || decelerating
    }

    /// Rule 4: pad short content to the end with the leading
    /// `contentInset`. The pad fills exactly the gap, so the scroll range
    /// stays empty.
    fn apply_end_pad(&self) {
        let bounds: CGRect = unsafe { msg_send![self.cv, bounds] };
        let size: CGSize = unsafe { msg_send![self.cv, contentSize] };
        let own: UIEdgeInsets = unsafe { msg_send![self.cv, contentInset] };
        let adj = self.insets();
        // The leading `contentInset` is the author's start inset plus the
        // pad; everything else around the rows counts as content.
        let start = self.ds.ivars().content_inset.get().start as f64;
        let (viewport, content, others, current) = if self.horizontal {
            (bounds.size.width, size.width, adj.left - own.left + start + adj.right, own.left - start)
        } else {
            (bounds.size.height, size.height, adj.top - own.top + start + adj.bottom, own.top - start)
        };
        let pad = anchor_rules::end_leading_pad(viewport as f32, (content + others) as f32) as f64;
        if (pad - current).abs() < 0.5 {
            return;
        }
        let mut next = own;
        if self.horizontal {
            next.left = start + pad;
        } else {
            next.top = start + pad;
        }
        let _: () = unsafe { msg_send![self.cv, setContentInset: next] };
    }
}

impl AnchorGeometry for ListGeometry<'_> {
    fn offset(&self) -> f32 {
        let o: CGPoint = unsafe { msg_send![self.cv, contentOffset] };
        ((if self.horizontal { o.x } else { o.y }) + self.lead()) as f32
    }

    fn viewport(&self) -> f32 {
        let b: CGRect = unsafe { msg_send![self.cv, bounds] };
        (if self.horizontal { b.size.width } else { b.size.height }) as f32
    }

    fn content(&self) -> f32 {
        let size: CGSize = unsafe { msg_send![self.cv, contentSize] };
        let i = self.insets();
        (if self.horizontal { size.width + i.left + i.right } else { size.height + i.top + i.bottom }) as f32
    }

    /// The rows the layout places in the viewport, from its attributes
    /// rather than `indexPathsForVisibleItems`: right after a
    /// `setContentOffset:` the visible cells are still the old ones until
    /// the next layout pass.
    fn rows(&self) -> Vec<RowSpan> {
        let known = self.ds.ivars().known_keys.borrow().clone().unwrap_or_default();
        let layout: Retained<NSObject> = unsafe { msg_send_id![self.cv, collectionViewLayout] };
        let bounds: CGRect = unsafe { msg_send![self.cv, bounds] };
        let attrs: Option<Retained<NSObject>> =
            unsafe { msg_send_id![&layout, layoutAttributesForElementsInRect: bounds] };
        let Some(attrs) = attrs else { return Vec::new() };
        let n: usize = unsafe { msg_send![&attrs, count] };
        let lead = self.lead();
        (0..n)
            .filter_map(|i| {
                let a: Retained<NSObject> = unsafe { msg_send_id![&attrs, objectAtIndex: i] };
                // UICollectionElementCategoryCell = 0.
                let category: usize = unsafe { msg_send![&a, representedElementCategory] };
                if category != 0 {
                    return None;
                }
                let path: Retained<NSObject> = unsafe { msg_send_id![&a, indexPath] };
                let row: NSInteger = unsafe { msg_send![&path, item] };
                let key = *known.get(usize::try_from(row).ok()?)?;
                let frame: CGRect = unsafe { msg_send![&a, frame] };
                let (start, end) = if self.horizontal {
                    (frame.origin.x, frame.origin.x + frame.size.width)
                } else {
                    (frame.origin.y, frame.origin.y + frame.size.height)
                };
                Some(RowSpan { key, start: (start + lead) as f32, end: (end + lead) as f32 })
            })
            .collect()
    }

    fn row_end(&self, key: ItemKey) -> Option<f32> {
        let idx = self.ds.ivars().known_keys.borrow().as_ref()?.iter().position(|k| *k == key)?;
        self.item_span(idx).map(|(_, end)| end)
    }

    /// From the layout's attributes, as `row_end`: a held row may be
    /// outside the rect `rows` reads.
    fn row_start(&self, key: ItemKey) -> Option<f32> {
        let idx = self.ds.ivars().known_keys.borrow().as_ref()?.iter().position(|k| *k == key)?;
        self.item_span(idx).map(|(start, _)| start)
    }
}

/// `VirtualizerHandle::scroll_to_index`: put item `index`'s row at the
/// leading edge of the content area, past the start inset and the safe area.
///
/// `scrollToItemAtIndexPath:` places the row by the layout's attributes at
/// that moment, which are estimates for rows not sized yet; the rows the
/// jump brings in then size themselves and move the row (by 22 pt with 18 pt
/// rows estimated at 60). So the offset is corrected from the row's laid-out
/// span until it holds still. The list then holds the row there while later
/// measures land ([`AnchorDriver::hold_row`]): UIKit goes on sizing rows it
/// lays out above the viewport, and an end-anchored list would keep its last
/// row in view still instead.
pub(crate) fn scroll_to_index(cv: &UIView, index: usize) {
    let path = index_path(index);
    // UICollectionViewScrollPositionTop = 1 << 0. UIKit ignores the off-axis
    // component for a single-direction flow layout, so one constant serves
    // both axes.
    let _: () = unsafe {
        msg_send![cv, scrollToItemAtIndexPath: &*path, atScrollPosition: 1usize, animated: false]
    };
    let Some(ds) = data_source_of(cv) else { return };
    let g = ds.geometry(cv);
    let lead = g.lead() as f32;
    for _ in 0..MAX_JUMP_STEPS {
        let _: () = unsafe { msg_send![cv, layoutIfNeeded] };
        let Some((start, _)) = g.item_span(index) else { return };
        let target = (start - lead).clamp(0.0, anchor_rules::max_offset(g.viewport(), g.content()));
        if (target - g.offset()).abs() < 0.5 {
            break;
        }
        g.set_offset(target);
    }
    let Some(key) = ds.ivars().known_keys.borrow().as_ref().and_then(|keys| keys.get(index).copied()) else {
        return;
    };
    // A list with no anchor configured (start-anchored, no edge observers)
    // gets a driver now: holding the row is its only job there.
    let driver = ds.anchor_driver().unwrap_or_else(|| {
        let driver = Rc::new(RefCell::new(AnchorDriver::new(VirtualizerAnchor::default())));
        *ds.ivars().anchor.borrow_mut() = Some(driver.clone());
        driver
    });
    driver.borrow_mut().hold_row(key, lead, Some(g.offset()));
}

/// `VirtualizerHandle::hold_leading`: hold the row showing `key` where it
/// is now ([`AnchorDriver::hold_in_place`]), read from the flow layout's
/// attributes as they stand before the change the hold is for.
pub(crate) fn hold_leading(cv: &UIView, key: ItemKey) {
    let Some(ds) = data_source_of(cv) else { return };
    let g = ds.geometry(cv);
    // A list with no anchor configured gets a driver now, as for a jump.
    let driver = ds.anchor_driver().unwrap_or_else(|| {
        let driver = Rc::new(RefCell::new(AnchorDriver::new(VirtualizerAnchor::default())));
        *ds.ivars().anchor.borrow_mut() = Some(driver.clone());
        driver
    });
    driver.borrow_mut().hold_in_place(key, &g);
}

/// `scroll_to_index`'s corrections: each lays out the rows the last one
/// brought in, so the second usually holds; the bound keeps rows that keep
/// changing size from spinning it.
const MAX_JUMP_STEPS: usize = 4;

/// `scroll_offset` / `on_scroll` / `scroll_to` leave out the leading
/// `contentInset` the list sets itself: the end pad (0 unless end-anchored
/// with short content) and the author's start inset. Leaving the start
/// inset out puts offset 0 at its top, as on every backend: the rows begin
/// at offset `start`.
pub(crate) fn end_pad(cv: &UIView, horizontal: bool) -> f64 {
    let own: UIEdgeInsets = unsafe { msg_send![cv, contentInset] };
    if horizontal { own.left } else { own.top }
}

/// `set_virtualizer_content_inset`: hold `inset` in the collection view's
/// `contentInset` (the trailing edge whole, the leading edge on top of the
/// end pad), which UIKit counts in the scroll range, so the anchor
/// geometry ([`ListGeometry`]) and `is_at_end` see it with no change of
/// their own. An end-anchored list treats the change as a geometry
/// change: captured before, restored after, so a pinned list stays
/// pinned and a scrolled-up reader's rows stay put. A start-anchored list
/// at the top of its range stays there.
///
/// Applied on a later turn, as [`data_changed`] is: the relayout mounts
/// rows, and mounting re-borrows the backend this is called under. Queued
/// before the first data change, so the first fill already counts it.
pub(crate) fn set_content_inset(
    instances: &HashMap<usize, VirtualizerInstance>,
    view: &UIView,
    inset: ContentInset,
) {
    let Some(instance) = instances.get(&(view as *const UIView as usize)) else {
        return;
    };
    let ds = instance.data_source.clone();
    let view: Retained<UIView> =
        unsafe { Retained::retain(view as *const UIView as *mut UIView) }.expect("retain UIView");
    runtime_shared::scheduling::schedule_microtask(move || apply_content_inset(&ds, &view, inset));
}

fn apply_content_inset(ds: &VirtualizerDataSource, cv: &UIView, inset: ContentInset) {
    if !*ds.ivars().alive.borrow() {
        return;
    }
    let old = ds.ivars().content_inset.get();
    if old == inset {
        return;
    }
    let horizontal = ds.ivars().layout.get().axis.is_horizontal();
    let at_top = {
        let o: CGPoint = unsafe { msg_send![cv, contentOffset] };
        let adj: UIEdgeInsets = unsafe { msg_send![cv, adjustedContentInset] };
        (if horizontal { o.x + adj.left } else { o.y + adj.top }) <= 0.5
    };
    ds.anchor_before(cv);
    ds.ivars().content_inset.set(inset);
    let mut own: UIEdgeInsets = unsafe { msg_send![cv, contentInset] };
    let (start_delta, end) = ((inset.start - old.start) as f64, inset.end as f64);
    if horizontal {
        own.left += start_delta;
        own.right = end;
    } else {
        own.top += start_delta;
        own.bottom = end;
    }
    let _: () = unsafe { msg_send![cv, setContentInset: own] };
    let _: () = unsafe { msg_send![cv, layoutIfNeeded] };
    if ds.anchor_driver().is_some() {
        ds.anchor_settle(cv);
    } else if at_top {
        let adj: UIEdgeInsets = unsafe { msg_send![cv, adjustedContentInset] };
        let o: CGPoint = unsafe { msg_send![cv, contentOffset] };
        let top = if horizontal { CGPoint::new(-adj.left, o.y) } else { CGPoint::new(o.x, -adj.top) };
        let _: () = unsafe { msg_send![cv, setContentOffset: top, animated: false] };
    }
}

/// The end pad as an `(x, y)` offset shift, for the handle's
/// `scroll_offset` / `scroll_to`.
pub(crate) fn end_pad_shift(cv: &UIView) -> (f64, f64) {
    let horizontal = data_source_of(cv).is_some_and(|ds| ds.ivars().layout.get().axis.is_horizontal());
    let pad = end_pad(cv, horizontal);
    if horizontal { (pad, 0.0) } else { (0.0, pad) }
}

/// Whether `cv` is at the end of its scroll range
/// (`virtualizer_anchor::is_at_end`), for the handle.
pub(crate) fn is_at_end(cv: &UIView) -> bool {
    let horizontal = data_source_of(cv).is_some_and(|ds| ds.ivars().layout.get().axis.is_horizontal());
    let o: CGPoint = unsafe { msg_send![cv, contentOffset] };
    let b: CGRect = unsafe { msg_send![cv, bounds] };
    let size: CGSize = unsafe { msg_send![cv, contentSize] };
    let i: UIEdgeInsets = unsafe { msg_send![cv, adjustedContentInset] };
    let (offset, viewport, content) = if horizontal {
        (o.x + i.left, b.size.width, size.width + i.left + i.right)
    } else {
        (o.y + i.top, b.size.height, size.height + i.top + i.bottom)
    };
    anchor_rules::is_at_end(offset as f32, viewport as f32, content as f32)
}

/// Scroll `cv` to the end of its range and re-pin an end-anchored list,
/// for the handle.
pub(crate) fn scroll_to_end(cv: &UIView) {
    let ds = data_source_of(cv);
    let horizontal = ds.as_ref().is_some_and(|ds| ds.ivars().layout.get().axis.is_horizontal());
    if let Some(driver) = ds.as_ref().and_then(|ds| ds.anchor_driver()) {
        driver.borrow_mut().pin();
    }
    let b: CGRect = unsafe { msg_send![cv, bounds] };
    let size: CGSize = unsafe { msg_send![cv, contentSize] };
    let i: UIEdgeInsets = unsafe { msg_send![cv, adjustedContentInset] };
    let current: CGPoint = unsafe { msg_send![cv, contentOffset] };
    let next = if horizontal {
        CGPoint::new((size.width + i.right - b.size.width).max(-i.left), current.y)
    } else {
        CGPoint::new(current.x, (size.height + i.bottom - b.size.height).max(-i.top))
    };
    let _: () = unsafe { msg_send![cv, setContentOffset: next, animated: false] };
}

/// `configure_virtualizer_anchor`: install the list's [`AnchorDriver`].
/// The observers are delivered on a later turn, like `on_scroll` (see
/// `create`): UIKit calls `scrollViewDidScroll:` and `layoutSubviews`
/// synchronously from `setContentOffset:`, inside whatever author code
/// scrolled.
pub(crate) fn configure_anchor(
    instances: &HashMap<usize, VirtualizerInstance>,
    view: &UIView,
    mut anchor: VirtualizerAnchor,
) {
    let Some(instance) = instances.get(&(view as *const UIView as usize)) else {
        return;
    };
    anchor.on_start_reached = anchor.on_start_reached.map(|f| -> Rc<dyn Fn()> {
        Rc::new(move || {
            let f = f.clone();
            runtime_shared::schedule_microtask(move || f());
        })
    });
    anchor.on_at_end = anchor.on_at_end.map(|f| -> Rc<dyn Fn(bool)> {
        Rc::new(move |v| {
            let f = f.clone();
            runtime_shared::schedule_microtask(move || f(v));
        })
    });
    *instance.data_source.ivars().anchor.borrow_mut() =
        Some(Rc::new(RefCell::new(AnchorDriver::new(anchor))));
}

// =========================================================================
// Row stacking — `z_index` on a virtualized item.
//
// On web a virtualized list's rows are plain siblings in one container,
// so a `z_index` on an item's root orders that ROW against its
// neighbours, for paint and for the pointer. Here every row sits inside
// its own `UICollectionViewCell`, and the cells are the siblings: the
// item root's `zPosition` (written by `apply_style` /
// `AnimProp::ZIndex`) only orders it inside its own cell. So the CELL
// carries its hosted item root's z — written when the item mounts in
// `cellForItemAt` (after the dequeue has applied the flow layout's
// attributes) and when the item's z changes later
// (`sync_cell_z_for_item`). Not via the layout attributes' `zIndex`: the
// z belongs to the mounted item's style, which the layout computes
// attributes for BEFORE `cellForItemAt` mounts it, so feeding it through
// the layout would need a relayout after every mount. Relayouts (bounds
// change, invalidation, scrolling) leave a cell's `zPosition` alone —
// the regression test re-checks it after one. A recycled cell re-reads
// its NEW item's z, so a raised row never leaks its z into the row that
// reuses its cell.
//
// Paint then follows Core Animation's sibling sort; touches follow it
// because the collection view is an `IdealystCollectionView`, whose
// `hitTest:` walks the cells in paint order (`touch::z_ordered_hit_test`)
// where UIKit's stock walk goes by subview index.
// =========================================================================

declare_class!(
    /// The virtualizer's collection view: its `hitTest:` walks the cells
    /// in `z_index` paint order. See "Row stacking".
    pub(crate) struct IdealystCollectionView;

    unsafe impl ClassType for IdealystCollectionView {
        type Super = objc2_ui_kit::UICollectionView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystCollectionView";
    }

    impl DeclaredClass for IdealystCollectionView {}

    unsafe impl IdealystCollectionView {
        /// A bounds change (a keyboard, a rotation, the first layout that
        /// gives the list a size) restores the end anchor. Scrolling
        /// lays the collection view out every frame too; the driver only
        /// acts when the viewport SIZE moved (`viewport_changed`).
        #[method(layoutSubviews)]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            crate::imp::ffi_guard::guard_ffi("IdealystCollectionView::layoutSubviews", || {
                let view: &UIView = unsafe { &*(self as *const Self as *const UIView) };
                if let Some(ds) = data_source_of(view) {
                    ds.anchor_after_layout(view);
                }
            });
        }

        #[method_id(hitTest:withEvent:)]
        fn hit_test(
            &self,
            point: CGPoint,
            event: Option<&objc2_ui_kit::UIEvent>,
        ) -> Option<Retained<UIView>> {
            crate::imp::hit_slop::hit_test(self, point, event, &|p| {
                match crate::imp::touch::z_ordered_hit_test(self, p, event) {
                    Some(resolved) => resolved,
                    None => unsafe { msg_send_id![super(self), hitTest: p, withEvent: event] },
                }
            })
        }
    }
);

fn layer_z(view: &UIView) -> CGFloat {
    let layer: *mut NSObject = unsafe { msg_send![view, layer] };
    if layer.is_null() {
        0.0
    } else {
        unsafe { msg_send![layer, zPosition] }
    }
}

/// Give `cell` its hosted item root's `zPosition` (0 when it hosts
/// nothing). See "Row stacking".
fn sync_cell_z(cell: &UIView) {
    let content: Option<Retained<UIView>> = unsafe { msg_send_id![cell, contentView] };
    let z = content
        .and_then(|c| c.subviews().to_vec().first().map(|child| layer_z(child)))
        .unwrap_or(0.0);
    let layer: *mut NSObject = unsafe { msg_send![cell, layer] };
    if !layer.is_null() {
        let _: () = unsafe { msg_send![layer, setZPosition: z] };
    }
}

/// After `view`'s own `zPosition` changed: when `view` is a virtualized
/// item's root (hosted in a `UICollectionViewCell`'s `contentView`; the
/// virtualizer is the only producer of those), carry the new z to the
/// cell. No-op for every other view.
pub(crate) fn sync_cell_z_for_item(view: &UIView) {
    let content: Option<Retained<UIView>> = unsafe { msg_send_id![view, superview] };
    let Some(content) = content else { return };
    let cell: Option<Retained<UIView>> = unsafe { msg_send_id![&content, superview] };
    let Some(cell) = cell else { return };
    let is_cell: bool =
        unsafe { msg_send![&cell, isKindOfClass: objc2::class!(UICollectionViewCell)] };
    if is_cell {
        sync_cell_z(&cell);
    }
}

// =========================================================================
// VirtualizerDataSource — NSObject subclass implementing
// UICollectionViewDataSource + UICollectionViewDelegateFlowLayout.
// =========================================================================

pub(crate) struct VirtualizerDataSourceIvars {
    /// The `VirtualizerCallbacks` bundle the framework handed us.
    /// Wrapped in `Rc<RefCell<Option<_>>>` so `release_virtualizer`
    /// can drop them deterministically (taking the option) before
    /// the data source itself is freed — that way any UIKit event
    /// queued for the next runloop turn sees `None` and bails
    /// cleanly instead of reaching into a freed framework Scope.
    callbacks: Rc<RefCell<Option<VirtualizerCallbacks<IosNode>>>>,
    /// Map from cell pointer to its current mount. UIKit reuses
    /// cells (the same `UICollectionViewCell` instance gets handed out
    /// for different indices over time), so we key by the cell's
    /// own address to know which scope to release on reuse.
    mounts: Rc<RefCell<HashMap<usize, CellMount>>>,
    /// `false` once `release_virtualizer` has fired. Guards every
    /// callback path so queued UIKit events firing after teardown
    /// no-op cleanly. Tracked separately from `callbacks` being
    /// `None` because UIKit also calls `numberOfItemsInSection` on
    /// every `reloadData()`, and we need a single check at the top
    /// of each entry point.
    alive: Rc<RefCell<bool>>,
    /// Scroll axis + lane subdivision + gaps. `sizeForItemAt` reads
    /// this to compute each cell's cross-axis size: a list (one lane)
    /// fills the cross axis, a grid divides it into `lanes` columns.
    /// Stored on the data source (not just on the flow layout) so the
    /// delegate's size-callback has it available without reaching back
    /// into the layout. `AutoFit` resolves against the live container
    /// bounds inside `sizeForItemAt`, so a rotation re-lanes the grid.
    layout: Rc<Cell<VirtualLayout>>,
    /// End-of-scroll observation, when the author asked for one.
    /// Lives HERE rather than on a second delegate object because
    /// UIKit allows exactly one `delegate` and this object already
    /// holds it — installing a `ScrollDelegate` over the top would
    /// take the data source down with it and empty the list.
    end: RefCell<Option<crate::imp::callbacks::EndObserver>>,
    /// The item keys the collection view was last given, in order — `None`
    /// until it first asks for its item count. This, not the live
    /// `item_count`, is what `numberOfItemsInSection` answers: a batch
    /// update is checked against the count the collection view had before
    /// it (old count − deletes + inserts must equal the count after, or
    /// UIKit raises), so the data source must not show a change before the
    /// batch that applies it. See [`data_changed`].
    known_keys: RefCell<Option<Vec<ItemKey>>>,
    /// A data change is waiting for its deferred apply.
    pending: Cell<bool>,
    /// A row was mounted while a change was pending. Its index path is the
    /// collection view's old one but its content came from the new data, so
    /// a keyed batch would keep a wrong row: the apply reloads.
    mounted_while_pending: Cell<bool>,
    /// End anchoring and the edge observers, when configured (see "End
    /// anchoring"). Cloned out before use: the driver's own calls scroll,
    /// and a scroll re-enters this object.
    anchor: RefCell<Option<Rc<RefCell<AnchorDriver>>>>,
    /// Set from [`VirtualizerDataSource::anchor_before`] to the end of
    /// the settle. The change and the settle's own `setContentInset:` /
    /// `setContentOffset:` call `scrollViewDidScroll:` synchronously; a
    /// recapture there would replace the anchor taken before the change
    /// (clearing the pad as short content grows reads "not at the end"
    /// and drops the pin).
    anchor_settling: Cell<bool>,
    /// The author's `ContentInset`, held in the collection view's own
    /// `contentInset`: the trailing edge whole, the leading edge on top of
    /// the end pad (see "End anchoring").
    content_inset: Cell<ContentInset>,
}

declare_class!(
    pub(crate) struct VirtualizerDataSource;

    unsafe impl ClassType for VirtualizerDataSource {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystVirtualizerDataSource";
    }

    impl DeclaredClass for VirtualizerDataSource {
        type Ivars = VirtualizerDataSourceIvars;
    }

    unsafe impl NSObjectProtocol for VirtualizerDataSource {}

    // ---- UICollectionViewDataSource ----
    unsafe impl VirtualizerDataSource {
        #[method(numberOfSectionsInCollectionView:)]
        fn number_of_sections(&self, _cv: &NSObject) -> NSInteger {
            // Phase-1: single section. Sections support is phase-2.
            1
        }

        #[method(collectionView:numberOfItemsInSection:)]
        fn number_of_items(&self, _cv: &NSObject, _section: NSInteger) -> NSInteger {
            if !*self.ivars().alive.borrow() {
                return 0;
            }
            // Guard the framework callbacks — this is an extern "C" IMP.
            crate::imp::ffi_guard::guard_ffi("VirtualizerDataSource::numberOfItems", || {
                let mut known = self.ivars().known_keys.borrow_mut();
                if known.is_none() {
                    // First load: the collection view starts from the live data.
                    let cb_opt = self.ivars().callbacks.borrow();
                    *known = cb_opt.as_ref().map(live_keys);
                }
                known.as_ref().map_or(0, |k| k.len())
            }) as NSInteger
        }

        #[method_id(collectionView:cellForItemAtIndexPath:)]
        fn cell_for_item_at(
            &self,
            cv: &NSObject,
            index_path: &NSObject,
        ) -> Retained<NSObject> {
            // Dequeue + mount in a helper so the method body has a
            // single tail expression (the macro's IdReturnValue
            // shim doesn't gracefully handle early `return`s in a
            // body that produces a `Retained<_>`).
            //
            // Guard the mount path: cellForItem is an extern "C" IMP and
            // mounting runs the full framework build (Taffy, reactive
            // scope, RefCell borrows) — the most panic-prone callback
            // here. A panic must abort, not unwind into UICollectionView.
            crate::imp::ffi_guard::guard_ffi(
                "VirtualizerDataSource::cellForItem",
                || self.cell_for_item_impl(cv, index_path),
            )
        }
    }

    // ---- UICollectionViewDelegate ----
    unsafe impl VirtualizerDataSource {
        #[method(collectionView:didEndDisplayingCell:forItemAtIndexPath:)]
        fn did_end_displaying_cell(
            &self,
            _cv: &NSObject,
            _cell: &NSObject,
            _index_path: &NSObject,
        ) {
            // DELIBERATELY EMPTY. A cell's mount is released when the
            // cell is REUSED (`cellForItemAt`, which releases the
            // previous mount before installing the new one) and at
            // teardown (`shutdown`). Not here.
            //
            // Releasing here produces the "gaps appear when scrolling up
            // and down" bug. UIKit
            // delivers this callback for a cell it has ALREADY handed
            // back out through `cellForItemAt` for the SAME index path
            // — reproducibly, when a fast scroll reverses and the
            // window refills from the other end. Releasing there tears
            // the freshly mounted child out of an on-screen cell:
            //
            //     MOUNT        idx=3 cell=…5b00 scope=294
            //     MOUNT        idx=2 cell=…6a00 scope=295
            //     END-DISPLAY  idx=3 cell=…5b00 scope=294   <- kills 3
            //     END-DISPLAY  idx=2 cell=…6a00 scope=295   <- kills 2
            //
            // and nothing re-mounts those rows, so they stay blank
            // until they are scrolled far enough away to be recycled.
            // The cell keeps its `sizeForItemAt` height, so the list
            // shows a correctly-sized hole with nothing in it.
            //
            // There is no usable in-callback test for "is this cell
            // still live". Both `indexPathForCell:` and
            // `cellForItemAtIndexPath:` answer with the ending index
            // path in the healthy case AND the stale one — measured
            // over 613 consecutive callbacks, every single one looked
            // "still displayed", so a guard built on either is just
            // this empty body with extra steps.
            //
            // What is lost is promptness: a row that scrolls off keeps
            // its scope until its cell is reused. That is bounded by
            // the reuse pool (measured: `registered_views` plateaus
            // ~360 either way) rather than unbounded, and the pool is
            // small. Correctness on screen beats freeing a handful of
            // signals a few hundred milliseconds sooner.
        }
    }

    // ---- UIScrollViewDelegate ----
    //
    // `UICollectionViewDelegate` refines `UIScrollViewDelegate`, and a
    // UICollectionView IS a UIScrollView, so the author's `on_scroll`
    // rides the delegate this object already is — no second delegate
    // object to install, and no risk of one clobbering the other
    // (UIKit allows exactly one `delegate`).
    unsafe impl VirtualizerDataSource {
        #[method(scrollViewDidScroll:)]
        fn scroll_view_did_scroll(&self, scroll_view: &NSObject) {
            if !*self.ivars().alive.borrow() {
                return;
            }
            // The end-reach check comes FIRST because it must not sit
            // behind `on_scroll`'s early return: a list that pages on
            // scroll and never asked for an offset is the common case,
            // and gating one on the other is how it silently never
            // fires.
            //
            // `fire` is computed in a scope that ends before the call,
            // so no borrow of `end` is held while author code runs —
            // the callback re-enters this object through a data change.
            let fire = {
                let obs = self.ivars().end.borrow();
                match obs.as_ref() {
                    Some(o) => {
                        let bounds: objc2_foundation::CGRect =
                            unsafe { msg_send![scroll_view, bounds] };
                        let content: CGSize =
                            unsafe { msg_send![scroll_view, contentSize] };
                        let (offset, viewport, extent) = if o.horizontal {
                            (
                                bounds.origin.x as f32,
                                bounds.size.width as f32,
                                content.width as f32,
                            )
                        } else {
                            (
                                bounds.origin.y as f32,
                                bounds.size.height as f32,
                                content.height as f32,
                            )
                        };
                        o.reach
                            .borrow_mut()
                            .update(offset, viewport, extent)
                            .then(|| o.on_end.clone())
                    }
                    None => None,
                }
            };
            if let Some(on_end) = fire {
                crate::imp::ffi_guard::guard_ffi(
                    "VirtualizerDataSource::endReached",
                    || on_end(),
                );
            }
            // The reader's place moves with the scroll; it is never
            // restored from here (rule 5).
            if let Some(driver) = self.anchor_driver().filter(|_| !self.ivars().anchor_settling.get()) {
                let view: &UIView = unsafe { &*(scroll_view as *const NSObject as *const UIView) };
                let g = self.geometry(view);
                crate::imp::ffi_guard::guard_ffi("VirtualizerDataSource::anchorScrolled", || {
                    anchor_rules::scrolled(&driver, &g)
                });
            }
            let on_scroll = {
                let cb_opt = self.ivars().callbacks.borrow();
                cb_opt.as_ref().and_then(|c| c.on_scroll.clone())
            };
            let Some(on_scroll) = on_scroll else { return };
            // `contentOffset` in UIKit points — the same units the web
            // backend reports in CSS pixels and macOS reports from its
            // clip-view bounds origin. Delivery to the author is
            // deferred (see `create`, which wraps the closure), so what
            // runs here is only the read + enqueue.
            let offset: CGPoint = unsafe { msg_send![scroll_view, contentOffset] };
            // Without the end pad (see "End anchoring").
            let view: &UIView = unsafe { &*(scroll_view as *const NSObject as *const UIView) };
            let horizontal = self.ivars().layout.get().axis.is_horizontal();
            let pad = end_pad(view, horizontal);
            let (x, y) = if horizontal { (offset.x + pad, offset.y) } else { (offset.x, offset.y + pad) };
            crate::imp::ffi_guard::guard_ffi("VirtualizerDataSource::scrollViewDidScroll", || {
                on_scroll(x as f32, y as f32)
            });
        }
    }

    // ---- UICollectionViewDelegateFlowLayout ----
    unsafe impl VirtualizerDataSource {
        #[method(collectionView:layout:sizeForItemAtIndexPath:)]
        fn size_for_item_at(
            &self,
            cv: &NSObject,
            flow_layout: &NSObject,
            index_path: &NSObject,
        ) -> CGSize {
            if !*self.ivars().alive.borrow() {
                return CGSize::new(0.0, 0.0);
            }
            let cb_opt = self.ivars().callbacks.borrow();
            let Some(cb) = cb_opt.as_ref() else {
                return CGSize::new(0.0, 0.0);
            };
            let row: NSInteger = unsafe { msg_send![index_path, row] };
            let idx = if row < 0 { 0usize } else { row as usize };
            // Between a data change and its deferred apply UIKit still has
            // the old count, and a layout in that gap asks about rows the
            // data no longer has.
            if idx >= (cb.item_count)() {
                return CGSize::new(0.0, 0.0);
            }
            // Guard the framework size callback (extern "C" IMP).
            let size_f = crate::imp::ffi_guard::guard_ffi(
                "VirtualizerDataSource::sizeForItem",
                || (cb.item_size)(idx),
            ) as CGFloat;
            // Read the collection view's bounds; subtract content
            // insets so cells don't get clipped under nav bars / safe
            // area when the user has set `contentInset`, and the list's
            // own padding (the section inset, see [`sync_padding`]).
            let bounds: CGRect = unsafe { msg_send![cv, bounds] };
            let content: UIEdgeInsets = unsafe { msg_send![cv, contentInset] };
            let section: UIEdgeInsets = unsafe { msg_send![flow_layout, sectionInset] };
            let insets = UIEdgeInsets {
                top: content.top + section.top,
                left: content.left + section.left,
                bottom: content.bottom + section.bottom,
                right: content.right + section.right,
            };
            let layout = self.ivars().layout.get();
            // Cross-axis extent available to lanes (perpendicular to
            // scroll), then split into `lanes` columns minus gaps. With
            // one lane this is plain list behavior (cell fills the
            // cross axis); with N it's a uniform grid. The flow layout
            // wraps N cells per line because each is `lane_cross` wide.
            let (usable_cross, lane_cross) = {
                let usable = if layout.axis.is_horizontal() {
                    (bounds.size.height - insets.top - insets.bottom).max(0.0)
                } else {
                    (bounds.size.width - insets.left - insets.right).max(0.0)
                };
                let lanes = layout.lanes.resolve(usable as f32, layout.cross_spacing) as CGFloat;
                let lane = if lanes >= 1.0 {
                    ((usable - (lanes - 1.0) * layout.cross_spacing as CGFloat) / lanes).max(0.0)
                } else {
                    usable
                };
                (usable, lane)
            };
            let _ = usable_cross;
            if layout.axis.is_horizontal() {
                // Horizontal flow → user `item_size` is the cell's
                // width (main axis); cross-axis is the lane height.
                CGSize::new(size_f, lane_cross)
            } else {
                // Vertical flow → user `item_size` is the cell's
                // height (main axis); cross-axis is the lane width.
                CGSize::new(lane_cross, size_f)
            }
        }
    }
);

// `UIEdgeInsets` mirrored locally because `objc2-ui-kit` exposes it
// via the foundation crate's `UIEdgeInsets` type only when extra
// features are enabled — and we don't need any other UIKit primitives
// from this struct here, so duplicating it keeps the feature list
// minimal.
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct UIEdgeInsets {
    top: CGFloat,
    left: CGFloat,
    bottom: CGFloat,
    right: CGFloat,
}
unsafe impl objc2::Encode for UIEdgeInsets {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
        "UIEdgeInsets",
        &[
            <CGFloat as objc2::Encode>::ENCODING,
            <CGFloat as objc2::Encode>::ENCODING,
            <CGFloat as objc2::Encode>::ENCODING,
            <CGFloat as objc2::Encode>::ENCODING,
        ],
    );
}
unsafe impl objc2::RefEncode for UIEdgeInsets {
    const ENCODING_REF: objc2::Encoding =
        objc2::Encoding::Pointer(&<Self as objc2::Encode>::ENCODING);
}

impl VirtualizerDataSource {
    fn anchor_driver(&self) -> Option<Rc<RefCell<AnchorDriver>>> {
        self.ivars().anchor.borrow().clone()
    }

    fn geometry<'a>(&'a self, cv: &'a UIView) -> ListGeometry<'a> {
        ListGeometry { cv, ds: self, horizontal: self.ivars().layout.get().axis.is_horizontal() }
    }

    /// Before a geometry change (see "End anchoring"). Until the
    /// matching [`anchor_settle`](Self::anchor_settle), scroll events are
    /// the change's own (UIKit clamps `contentOffset` as the content
    /// moves), not the reader's.
    fn anchor_before(&self, cv: &UIView) {
        if let Some(driver) = self.anchor_driver() {
            driver.borrow_mut().before_change(&self.geometry(cv));
            self.ivars().anchor_settling.set(true);
        }
    }

    /// After a geometry change is laid out: pad, restore, recapture, and
    /// report the edges.
    fn anchor_settle(&self, cv: &UIView) {
        let Some(driver) = self.anchor_driver() else { return };
        self.ivars().anchor_settling.set(true);
        if *self.ivars().alive.borrow() {
            let g = self.geometry(cv);
            if driver.borrow().is_end() {
                g.apply_end_pad();
            }
            anchor_rules::restore_and_settle(&driver, &g, |t| g.set_offset(t));
        }
        self.ivars().anchor_settling.set(false);
    }

    /// From `layoutSubviews`: restore when the viewport was resized.
    fn anchor_after_layout(&self, cv: &UIView) {
        let Some(driver) = self.anchor_driver() else { return };
        let changed = driver.borrow().viewport_changed(&self.geometry(cv));
        if changed {
            self.anchor_settle(cv);
        }
    }

    /// A live `end_reached_threshold`; see `ScrollDelegate::set_end_threshold`.
    pub(crate) fn set_end_threshold(&self, px: f32) {
        if let Some(observer) = self.ivars().end.borrow().as_ref() {
            observer.reach.borrow_mut().set_threshold(px);
        }
    }

    /// Install (or replace) the end-of-scroll observer. Mirrors
    /// `ScrollDelegate::set_end` — same `EndReach` state machine, so
    /// the arm/re-arm behaviour is identical on both scrollers.
    pub(crate) fn set_end(&self, horizontal: bool, threshold: f32, on_end: Rc<dyn Fn()>) {
        *self.ivars().end.borrow_mut() = Some(crate::imp::callbacks::EndObserver {
            horizontal,
            reach: RefCell::new(runtime_shared::primitives::scroll_view::EndReach::new(
                threshold,
            )),
            on_end,
        });
    }

    /// Dequeue + mount helper. Lives outside the `declare_class!`
    /// block so it can use early `return`s + question marks without
    /// fighting the macro's `IdReturnValue` conversion.
    fn cell_for_item_impl(
        &self,
        cv: &NSObject,
        index_path: &NSObject,
    ) -> Retained<NSObject> {
        let identifier = cell_reuse_identifier();
        let cell: Retained<NSObject> = unsafe {
            msg_send_id![
                cv,
                dequeueReusableCellWithReuseIdentifier: &*identifier,
                forIndexPath: index_path
            ]
        };

        if !*self.ivars().alive.borrow() {
            return cell;
        }

        let row: NSInteger = unsafe { msg_send![index_path, row] };
        let idx = if row < 0 { 0usize } else { row as usize };

        // Cell pointer is our key into the mounts map. Same cell
        // instance reused later for a different index will hit the
        // same key — we use that to release the previous mount before
        // installing the new one.
        let cell_ptr = &*cell as *const NSObject as usize;

        // If this cell currently hosts a different item, tear down
        // that mount first. `release_item` drops the framework's
        // per-item Scope (freeing every Signal / Effect inside it);
        // we then detach the now-stale UIView. We clone the
        // release_fn out of the RefCell before invoking it so a
        // re-entrant borrow doesn't panic.
        let previous = self.ivars().mounts.borrow_mut().remove(&cell_ptr);
        if let Some(prev) = previous {
            let release_fn = {
                let cb_opt = self.ivars().callbacks.borrow();
                cb_opt.as_ref().map(|c| c.release_item.clone())
            };
            retire_mount(&prev, release_fn.as_ref());
        }

        // Mount the fresh item. The framework's mount_item builds
        // the subtree inside a new per-item Scope, returns both the
        // native node and the scope id.
        let mount_fn = {
            let cb_opt = self.ivars().callbacks.borrow();
            cb_opt
                .as_ref()
                .map(|c| (c.mount_item.clone(), c.item_key.clone(), (c.item_count)()))
        };
        let Some((mount, key_fn, count)) = mount_fn else {
            return cell;
        };
        // A stale row of a change not applied yet (see `size_for_item_at`):
        // an empty cell, gone with the apply.
        if idx >= count {
            return cell;
        }
        if self.ivars().pending.get() {
            self.ivars().mounted_while_pending.set(true);
        }
        let key = key_fn(idx);
        let (node, scope_id) = (mount)(idx);
        let child_view = node.as_view();
        let measure = {
            let cb = self.ivars().callbacks.borrow();
            cb.as_ref().filter(|c| c.measure_sizes).map(|c| RowMeasure {
                report: c.set_measured_size.clone(),
                horizontal: self.ivars().layout.get().axis.is_horizontal(),
                // SAFETY: `cv` is the live collection view UIKit asked for
                // this cell; retained for as long as the row is hosted.
                list: unsafe { Retained::retain(cv as *const NSObject as *mut UIView) }.expect("collection view"),
            })
        };
        ROWS.with(|r| r.borrow_mut().insert(view_key(child_view), Row { scope_id, measure }));

        // Pin the new child inside the cell's contentView so it fills
        // the available cell bounds. Autoresizing-mask path (not Auto
        // Layout) for two reasons: (1) the framework's Taffy-driven
        // layout doesn't touch cells (they're inside
        // UICollectionView's private layout flow), and (2)
        // autoresizing-mask is cheaper and matches the cell's own
        // resize cycle.
        let content_view: Retained<UIView> =
            unsafe { msg_send_id![&cell, contentView] };
        let bounds: CGRect = unsafe { msg_send![&content_view, bounds] };
        let _: () = unsafe { msg_send![child_view, setFrame: bounds] };
        // flexibleWidth | flexibleHeight = 0x12 — the cell's
        // contentView gets resized by UIKit on every layout pass;
        // the autoresizing mask keeps the child filling it.
        let mask: UIViewAutoresizing = UIViewAutoresizing::from_bits_truncate(0x12);
        let _: () = unsafe { msg_send![child_view, setAutoresizingMask: mask] };
        unsafe { content_view.addSubview(child_view) };
        // The row stacks by its item root's z (see "Row stacking"); a
        // reused cell drops the previous item's.
        let cell_view: &UIView = unsafe { &*(&*cell as *const NSObject as *const UIView) };
        sync_cell_z(cell_view);

        // Retain the child so the cell-mount map owns it even after
        // the caller's IosNode (which is itself a Retained) is dropped.
        let child_retained: Retained<UIView> = unsafe {
            Retained::retain(child_view as *const UIView as *mut UIView)
                .expect("retain mounted child UIView")
        };
        self.ivars().mounts.borrow_mut().insert(
            cell_ptr,
            CellMount {
                scope_id,
                key,
                child: child_retained,
            },
        );

        cell
    }

    fn new(
        mtm: MainThreadMarker,
        callbacks: VirtualizerCallbacks<IosNode>,
        layout: VirtualLayout,
    ) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(VirtualizerDataSourceIvars {
            callbacks: Rc::new(RefCell::new(Some(callbacks))),
            mounts: Rc::new(RefCell::new(HashMap::new())),
            alive: Rc::new(RefCell::new(true)),
            layout: Rc::new(Cell::new(layout)),
            end: RefCell::new(None),
            known_keys: RefCell::new(None),
            pending: Cell::new(false),
            mounted_while_pending: Cell::new(false),
            anchor: RefCell::new(None),
            anchor_settling: Cell::new(false),
            content_inset: Cell::new(ContentInset::default()),
        });
        unsafe { msg_send_id![super(this), init] }
    }

    /// Bring the collection view from the keys it knows to the live data:
    /// one `performBatchUpdates` of the keyed diff ([`diff_keys`]), or a
    /// `reloadData` when the diff is unusable. Runs on a main-loop turn of
    /// its own ([`data_changed`]), never under the backend's borrow: both
    /// paths release rows and mount new ones.
    ///
    /// Survivors keep their cell, view and row scope: UIKit moves a batch's
    /// untouched cells without asking the data source again. A survivor
    /// whose item changed (`item_changed`) is deleted and inserted, which
    /// mounts it from the new item. The scroll offset is UIKit's to keep,
    /// and it does.
    ///
    /// A list in no window reloads: there is no row on screen to keep, and
    /// a batch makes UIKit lay out cells outside a view hierarchy.
    fn apply_data_change(&self, cv: &UIView) {
        self.ivars().pending.set(false);
        let mounted_in_gap = self.ivars().mounted_while_pending.replace(false);
        if !*self.ivars().alive.borrow() {
            return;
        }
        self.anchor_before(cv);
        self.apply_data_change_inner(cv, mounted_in_gap);
        self.anchor_settle(cv);
    }

    fn apply_data_change_inner(&self, cv: &UIView, mounted_in_gap: bool) {
        let (new_keys, changed) = {
            let cb_opt = self.ivars().callbacks.borrow();
            let Some(cb) = cb_opt.as_ref() else {
                return;
            };
            (live_keys(cb), cb.item_changed.clone())
        };
        let old_keys = self.ivars().known_keys.borrow().clone();
        // Never loaded: the collection view reads the live data when it
        // first asks.
        let Some(old_keys) = old_keys else {
            return;
        };
        let window: *mut UIView = unsafe { msg_send![cv, window] };
        let update = if mounted_in_gap || window.is_null() {
            None
        } else {
            diff_keys(
                &old_keys,
                &new_keys,
                |i| changed.as_ref().is_some_and(|f| f(i)),
                MAX_BATCH_OPS,
            )
        };
        let Some(update) = update else {
            *self.ivars().known_keys.borrow_mut() = Some(new_keys);
            let _: () = unsafe { msg_send![cv, reloadData] };
            // Laid out now, so the anchor restores against the new rows.
            let _: () = unsafe { msg_send![cv, layoutIfNeeded] };
            return;
        };
        if update.is_empty() {
            // Same keys, same order, no stale row: no batch. The sizes may
            // still differ (a Known size can come from anything the author's
            // fn reads), and a flow layout keeps the ones it has.
            *self.ivars().known_keys.borrow_mut() = Some(new_keys);
            let layout: Retained<NSObject> = unsafe { msg_send_id![cv, collectionViewLayout] };
            invalidate_item_sizes(&layout);
            let _: () = unsafe { msg_send![cv, layoutIfNeeded] };
            return;
        }
        // The rows the batch takes away, by cell: the cell goes to UIKit's
        // reuse pool with the row still in it, and the row's scope must not
        // outlive its item there.
        let gone: HashSet<ItemKey> = update.deletes.iter().map(|&i| old_keys[i]).collect();
        let stale: Vec<(usize, u64)> = self
            .ivars()
            .mounts
            .borrow()
            .iter()
            .filter(|(_, m)| gone.contains(&m.key))
            .map(|(cell, m)| (*cell, m.scope_id))
            .collect();
        self.perform_batch(cv, new_keys, update);
        let _: () = unsafe { msg_send![cv, layoutIfNeeded] };
        for (cell, scope_id) in stale {
            let mount = {
                let mut mounts = self.ivars().mounts.borrow_mut();
                // Not if the batch reused the cell, which released it.
                match mounts.get(&cell) {
                    Some(m) if m.scope_id == scope_id => mounts.remove(&cell),
                    _ => None,
                }
            };
            if let Some(mount) = mount {
                let release = {
                    let cb_opt = self.ivars().callbacks.borrow();
                    cb_opt.as_ref().map(|c| c.release_item.clone())
                };
                retire_mount(&mount, release.as_ref());
            }
        }
    }

    /// Apply `update` as one non-animated batch. The known keys switch to
    /// `new_keys` INSIDE the updates block, which UIKit runs synchronously:
    /// it reads the item count before the block (old) and after it (new)
    /// and checks the ops against both.
    fn perform_batch(&self, cv: &UIView, new_keys: Vec<ItemKey>, update: KeyedUpdate) {
        let paths = |idxs: &[usize]| -> Retained<NSObject> {
            unsafe {
                let out: Retained<NSObject> = msg_send_id![objc2::class!(NSMutableArray), array];
                for &i in idxs {
                    let path = index_path(i);
                    let _: () = msg_send![&out, addObject: &*path];
                }
                out
            }
        };
        let deletes = paths(&update.deletes);
        let inserts = paths(&update.inserts);
        let moves: Vec<(Retained<NSObject>, Retained<NSObject>)> =
            update.moves.iter().map(|&(o, n)| (index_path(o), index_path(n))).collect();
        // SAFETY: both are live for the synchronous calls below; retained so
        // the blocks own what they touch.
        let this: Retained<Self> =
            unsafe { Retained::retain(self as *const Self as *mut Self) }.expect("data source");
        let list: Retained<UIView> =
            unsafe { Retained::retain(cv as *const UIView as *mut UIView) }.expect("list");
        let new_keys = RefCell::new(Some(new_keys));
        let ops_list = list.clone();
        let ops = block2::RcBlock::new(move || {
            if let Some(keys) = new_keys.borrow_mut().take() {
                *this.ivars().known_keys.borrow_mut() = Some(keys);
            }
            let list = &*ops_list;
            unsafe {
                let _: () = msg_send![list, deleteItemsAtIndexPaths: &*deletes];
                let _: () = msg_send![list, insertItemsAtIndexPaths: &*inserts];
                for (from, to) in &moves {
                    let _: () = msg_send![list, moveItemAtIndexPath: &**from, toIndexPath: &**to];
                }
            }
        });
        let batch = block2::RcBlock::new(move || {
            let _: () = unsafe {
                msg_send![
                    &list,
                    performBatchUpdates: &*ops,
                    completion: Option::<&block2::Block<dyn Fn(objc2::runtime::Bool)>>::None
                ]
            };
        });
        // Without animation, as `reloadData` applies and as web does.
        let _: () = unsafe { msg_send![UIView::class(), performWithoutAnimation: &*batch] };
    }

    /// Tear down — flips the alive flag so further UIKit callbacks
    /// short-circuit, releases every still-mounted scope, and drops
    /// the framework callbacks bundle. After this, the data source
    /// holds no references into framework-owned state and can be
    /// safely dropped on the next ObjC autorelease drain.
    fn shutdown(&self) {
        *self.ivars().alive.borrow_mut() = false;
        // Drain mounts + release every scope. Take the release_fn
        // out of the option first so it survives the callbacks
        // drop on the same path.
        let release_fn = {
            let cb_opt = self.ivars().callbacks.borrow();
            cb_opt.as_ref().map(|c| c.release_item.clone())
        };
        let mounts = std::mem::take(&mut *self.ivars().mounts.borrow_mut());
        for (_cell_ptr, mount) in mounts.into_iter() {
            retire_mount(&mount, release_fn.as_ref());
        }
        // Drop the callbacks bundle — frees the Rc<dyn Fn> closures
        // and, transitively, any framework state they captured (data
        // signals, item-key closures, etc.). Doing this AFTER the
        // mounts-drain ensures `release_item` was reachable while we
        // needed it.
        *self.ivars().callbacks.borrow_mut() = None;
    }
}

// Cells are stock `UICollectionViewCell`s (registered in `create`). We host
// the user's view inside the dequeued cell's `contentView`; the cell's only
// extra state is its `zPosition` (see "Row stacking"), which needs no
// subclass. `registerClass:forCellWithReuseIdentifier:` asserts the class is
// a `UICollectionViewCell` subclass — an `NSObject`-super class crashes there.

// =========================================================================
// Public entry points (called from imp::mod's Backend impl).
// =========================================================================

/// Side map keyed by the collection view's pointer: holds the
/// `VirtualizerDataSource` (UIKit dataSource is a *weak* ref, we need
/// to keep it retained) plus the layout instance (for completeness;
/// not currently mutated after create).
pub(crate) struct VirtualizerInstance {
    pub(crate) data_source: Retained<VirtualizerDataSource>,
    /// Held to keep alive — UIKit doesn't strongly retain assigned
    /// layouts in all cases, and the flow layout has no other owner.
    /// Its `sectionInset` carries the list's padding.
    pub(crate) layout: Retained<NSObject>,
}

/// Realize the virtualizer's own `padding_*` as its flow layout's
/// `sectionInset`. Rows are cells of the collection view, not Taffy
/// children of the list's node, so Taffy's padding on that node reaches
/// no row. The section inset gives the web result: a web virtualizer is a
/// padded scroll container whose rows fill its content box, so the rows
/// sit inside the padding on all four sides and the main-axis padding is
/// part of the scroll extent (the flow layout adds the section's insets
/// to `collectionViewContentSize`). `sizeForItemAtIndexPath` subtracts
/// the cross-axis sides before dividing into lanes. Unset or percent
/// padding is 0. No-op when `view` is not a virtualizer or the insets are
/// unchanged.
pub(crate) fn sync_padding(
    instances: &HashMap<usize, VirtualizerInstance>,
    view: &UIView,
    style: &runtime_shared::StyleRules,
) {
    let key = view as *const UIView as usize;
    let Some(instance) = instances.get(&key) else {
        return;
    };
    // Border plus padding, so rows start inside the border as on web.
    let i = style.content_insets();
    let next = UIEdgeInsets {
        top: i.top as CGFloat,
        left: i.left as CGFloat,
        bottom: i.bottom as CGFloat,
        right: i.right as CGFloat,
    };
    let current: UIEdgeInsets = unsafe { msg_send![&instance.layout, sectionInset] };
    if current == next {
        return;
    }
    let _: () = unsafe { msg_send![&instance.layout, setSectionInset: next] };
    // A section-inset change invalidates the flow layout, but its cached
    // item sizes were sized against the old cross extent: re-query them.
    invalidate_item_sizes(&instance.layout);
}

/// Build a UICollectionView with a vertical flow layout, register our
/// cell class, wire up data source + delegate. Returns the collection
/// view wrapped in `IosNode::View`.
pub(crate) fn create(
    mtm: MainThreadMarker,
    instances: &mut HashMap<usize, VirtualizerInstance>,
    mut callbacks: VirtualizerCallbacks<IosNode>,
    _overscan: f32,
    layout: VirtualLayout,
) -> Retained<UIView> {
    // Deliver the author's `on_scroll` ASYNCHRONOUSLY (next turn),
    // matching `create_scroll_view` and web. `scrollViewDidScroll:`
    // fires synchronously from `setContentOffset`, so a handler that
    // scrolls inside a `Ref::with` (holding the refs/arena borrow)
    // while `on_scroll` writes a signal would re-enter the reactive
    // arena and abort with "RefCell already borrowed". The scroll_view
    // twin hit exactly this; a virtualizer is the same UIScrollView on
    // the same delegate channel, so it needs the same deferral rather
    // than rediscovering the crash (Rule #7).
    callbacks.on_scroll = callbacks.on_scroll.take().map(|cb| -> Rc<dyn Fn(f32, f32)> {
        Rc::new(move |x, y| {
            let cb = cb.clone();
            runtime_shared::schedule_microtask(move || cb(x, y));
        })
    });

    // `overscan` is parked: UICollectionView's built-in cell prefetch
    // (default-on since iOS 10) already overscans implicitly; exposing
    // an exact-count knob would require either a custom
    // UICollectionViewLayout subclass or fiddling with
    // `isPrefetchingEnabled` heuristics. Revisit if a list shows up
    // that the framework wants more aggressive prefetch on.
    let _ = _overscan;

    // 1) Build the flow layout. We tune zero spacing between items
    //    and sections so the user's `item_size` is exactly the
    //    rendered row/column pitch.
    let layout_cls = objc2::class!(UICollectionViewFlowLayout);
    let flow_layout: Retained<NSObject> = unsafe {
        msg_send_id![msg_send_id![layout_cls, alloc], init]
    };
    // UICollectionViewScrollDirection: 0 = vertical, 1 = horizontal.
    let scroll_direction: i64 = if layout.axis.is_horizontal() { 1 } else { 0 };
    let _: () = unsafe { msg_send![&flow_layout, setScrollDirection: scroll_direction] };
    // `minimumLineSpacing` is the gap between successive grid-rows
    // along the scroll axis; `minimumInteritemSpacing` is the gap
    // between lanes (cells on the same line). For a list (one lane)
    // only line spacing applies.
    let _: () = unsafe {
        msg_send![&flow_layout, setMinimumLineSpacing: layout.main_spacing as CGFloat]
    };
    let _: () = unsafe {
        msg_send![&flow_layout, setMinimumInteritemSpacing: layout.cross_spacing as CGFloat]
    };

    // 2) Build the collection view. `initWithFrame:collectionViewLayout:`
    //    needs a CGRect frame and the flow layout we just built; Taffy
    //    rewrites the frame on the next layout pass.
    let cv_cls = IdealystCollectionView::class();
    let frame = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0));
    let cv: Retained<UIView> = unsafe {
        msg_send_id![
            msg_send_id![cv_cls, alloc],
            initWithFrame: frame,
            collectionViewLayout: &*flow_layout
        ]
    };

    // Default background is black on iOS — set clear so the
    // virtualizer doesn't paint over its parent's background while
    // cells are sparse.
    let clear: Retained<NSObject> = unsafe {
        msg_send_id![objc2::class!(UIColor), clearColor]
    };
    let _: () = unsafe { msg_send![&cv, setBackgroundColor: &*clear] };

    // 3) Register the stock `UICollectionViewCell` class against a stable
    //    reuse identifier. We host the user's view inside the dequeued cell's
    //    `contentView` (see `cell_for_item_impl`) and need no custom cell
    //    behavior — and `registerClass:forCellWithReuseIdentifier:` ASSERTS
    //    the class is a `UICollectionViewCell` subclass, so registering an
    //    `NSObject` subclass crashes at register time.
    let cell_cls: &objc2::runtime::AnyClass = objc2::class!(UICollectionViewCell);
    let reuse_id = cell_reuse_identifier();
    let _: () = unsafe {
        msg_send![
            &cv,
            registerClass: cell_cls,
            forCellWithReuseIdentifier: &*reuse_id
        ]
    };

    // 4) Build the data source + delegate. UIKit holds these weakly,
    //    so we keep the Retained ref in `instances` keyed by the
    //    collection view's pointer.
    let data_source = VirtualizerDataSource::new(mtm, callbacks, layout);
    let _: () = unsafe { msg_send![&cv, setDataSource: &*data_source] };
    let _: () = unsafe { msg_send![&cv, setDelegate: &*data_source] };

    // 5) Stash the instance side-state. The pointer used as the key
    //    is stable across the collection view's lifetime — same
    //    convention used by `portal_instances`.
    let cv_key = &*cv as *const UIView as usize;
    instances.insert(
        cv_key,
        VirtualizerInstance {
            data_source: data_source.clone(),
            layout: flow_layout,
        },
    );

    cv
}

/// The layout `view`'s data source reads, shared so the list's measure sees
/// a live change.
pub(crate) fn live_layout(
    instances: &HashMap<usize, VirtualizerInstance>,
    view: &UIView,
) -> Option<Rc<Cell<VirtualLayout>>> {
    let instance = instances.get(&(view as *const UIView as usize))?;
    Some(instance.data_source.ivars().layout.clone())
}

/// A live `lanes`, `gap` or `spacing` (the axis is fixed at creation). Rows
/// stay mounted; the flow layout is asked for every size again.
pub(crate) fn set_layout(
    instances: &HashMap<usize, VirtualizerInstance>,
    view: &UIView,
    layout: VirtualLayout,
) {
    let Some(instance) = instances.get(&(view as *const UIView as usize)) else {
        return;
    };
    let flow = instance.layout.clone();
    let _: () = unsafe { msg_send![&flow, setMinimumLineSpacing: layout.main_spacing as CGFloat] };
    let _: () =
        unsafe { msg_send![&flow, setMinimumInteritemSpacing: layout.cross_spacing as CGFloat] };
    let data_source = instance.data_source.clone();
    data_source.ivars().layout.set(layout);
    let view: Retained<UIView> =
        unsafe { Retained::retain(view as *const UIView as *mut UIView) }.expect("retain UIView");
    // Deferred, as `data_changed` is: this runs under the backend's borrow,
    // and re-laying the list out mounts and releases rows.
    runtime_shared::scheduling::schedule_microtask(move || {
        if !*data_source.ivars().alive.borrow() {
            return;
        }
        data_source.anchor_before(&view);
        invalidate_item_sizes(&flow);
        let _: () = unsafe { msg_send![&view, layoutIfNeeded] };
        data_source.anchor_settle(&view);
    });
}

/// A live `start_reached_threshold`, for a list that watches its start.
pub(crate) fn set_start_threshold(
    instances: &HashMap<usize, VirtualizerInstance>,
    view: &UIView,
    px: f32,
) {
    let driver = instances
        .get(&(view as *const UIView as usize))
        .and_then(|i| i.data_source.anchor_driver());
    if let Some(driver) = driver {
        driver.borrow_mut().set_start_threshold(px);
    }
}

/// Schedule the collection view's update to the list's new data. The
/// update itself is [`VirtualizerDataSource::apply_data_change`]: a keyed
/// `performBatchUpdates` that keeps every unchanged surviving row mounted,
/// or a `reloadData` when the diff is unusable.
///
/// On a later main-loop turn, not now: this runs inside the reactive update
/// that changed the data, under the backend's borrow, and applying the
/// change releases rows (dropping their reactive scopes) and mounts new
/// ones. A burst of changes applies once, against the data as it stands
/// then. Released before it runs, the data source is dead and the apply is a
/// no-op.
pub(crate) fn data_changed(instances: &HashMap<usize, VirtualizerInstance>, view: &UIView) {
    let Some(instance) = instances.get(&(view as *const UIView as usize)) else {
        return;
    };
    let data_source = instance.data_source.clone();
    if data_source.ivars().pending.replace(true) {
        return;
    }
    let view: Retained<UIView> =
        unsafe { Retained::retain(view as *const UIView as *mut UIView) }.expect("retain UIView");
    runtime_shared::scheduling::schedule_microtask(move || {
        data_source.apply_data_change(&view);
    });
}

/// The live data's keys, in order.
fn live_keys(cb: &VirtualizerCallbacks<IosNode>) -> Vec<ItemKey> {
    (0..(cb.item_count)()).map(|i| (cb.item_key)(i)).collect()
}

/// `NSIndexPath` for item `i` of the list's one section.
fn index_path(i: usize) -> Retained<NSObject> {
    unsafe {
        msg_send_id![
            objc2::class!(NSIndexPath),
            indexPathForItem: i as NSInteger,
            inSection: 0 as NSInteger
        ]
    }
}

/// Ask for every item size again. The flow layout keeps the ones it has
/// through a bare `invalidateLayout`.
fn invalidate_item_sizes(layout: &NSObject) {
    let Some(ctx_cls) =
        objc2::runtime::AnyClass::get("UICollectionViewFlowLayoutInvalidationContext")
    else {
        return;
    };
    unsafe {
        let ctx: Retained<NSObject> = msg_send_id![msg_send_id![ctx_cls, alloc], init];
        let _: () = msg_send![&ctx, setInvalidateFlowLayoutDelegateMetrics: true];
        let _: () = msg_send![layout, invalidateLayoutWithContext: &*ctx];
    }
}

/// Tear down the data source's mounts + drop the framework callbacks
/// bundle. The collection view itself is dropped when the framework
/// drops the `IosNode::View`; we just need to make sure no UIKit
/// callback fires into a freed Scope afterwards.
pub(crate) fn release(
    instances: &mut HashMap<usize, VirtualizerInstance>,
    view: &UIView,
) {
    let key = view as *const UIView as usize;
    let Some(instance) = instances.remove(&key) else {
        return;
    };
    // Detach UIKit's references to the data source so any queued
    // event drains as a no-op. UIKit holds weak refs but `setDataSource:nil`
    // also tells UIKit to stop pulling cells; same for setDelegate.
    let _: () = unsafe { msg_send![view, setDataSource: std::ptr::null::<NSObject>()] };
    let _: () = unsafe { msg_send![view, setDelegate: std::ptr::null::<NSObject>()] };
    // Run the in-data-source shutdown to release every mounted scope
    // and drop the callbacks bundle. After this returns, the data
    // source holds no framework references.
    instance.data_source.shutdown();
    // `instance` drops here — its Retained<VirtualizerDataSource> goes
    // away, releasing the ObjC retain count we held against UIKit's
    // weak ref.
    drop(instance);
}

/// Stable, process-wide reuse identifier string. Static `NSString*` so
/// the registerClass + dequeueReusable calls compare against the same
/// string instance every time.
fn cell_reuse_identifier() -> Retained<objc2_foundation::NSString> {
    objc2_foundation::NSString::from_str("IdealystVirtualizerCell")
}

// Re-export NSObjectFoundation so this file's parent module sees the
// type alias even when objc2-foundation hasn't enabled every NSObject
// feature. Currently unused outside this file; kept for symmetry with
// other backend imp/* modules.
#[allow(dead_code)]
type _ForceImportNSObject = NSObjectFoundation;

// =========================================================================
// Tests
// =========================================================================

#[cfg(test)]
mod tests {
    //! Regression coverage for `create_virtualizer`: the caps default
    //! only returns a placeholder, so the smoke test is simply
    //! "does calling it with a minimal callbacks struct return a node
    //! without panicking?"
    //!
    //! ## Why this isn't a tighter test
    //!
    //! UICollectionView only renders meaningfully when attached to a
    //! UIWindow + a view hierarchy with real bounds. Driving cells
    //! through the dequeue/mount/release cycle from a unit test would
    //! require either:
    //!   1. A live UIApplication + UIWindow + run loop, which is
    //!      what a UI test target (XCTest / EarlGrey) is for — not
    //!      reachable from `cargo test`.
    //!   2. Manually calling the data-source methods on a synthesized
    //!      NSIndexPath, which exercises the trampoline but not the
    //!      actual UICollectionView layout flow we depend on.
    //!
    //! The vocabulary's tests cover `VirtualizerCallbacks`
    //! plumbing on a stub backend; this test covers the iOS-specific
    //! "method exists + returns something" property. Cell recycling
    //! behavior is gated to manual on-device QA against the
    //! `examples/welcome` flat-list page until we wire up a UI test
    //! target.
    use super::*;
    use runtime_shared::{Axis, Lanes, VirtualizerCallbacks, VirtualLayout};

    fn vlist(horizontal: bool) -> VirtualLayout {
        VirtualLayout {
            axis: if horizontal { Axis::Horizontal } else { Axis::Vertical },
            ..VirtualLayout::default()
        }
    }

    /// Empty `VirtualizerCallbacks` for tests that exercise the
    /// construction/teardown path. UIKit won't call `cellForItemAt`
    /// when `item_count` returns 0, so `mount_item` is only invoked
    /// in the unreachable path.
    fn empty_callbacks() -> VirtualizerCallbacks<IosNode> {
        VirtualizerCallbacks::<IosNode> {
            item_count: Rc::new(|| 0usize),
            item_key: Rc::new(|i| i as u64),
            item_size: Rc::new(|_| 44.0_f32),
            measure_sizes: false,
            mount_item: Rc::new(|_| {
                let mtm = unsafe { MainThreadMarker::new_unchecked() };
                let view = unsafe { UIView::new(mtm) };
                (IosNode::View(view), 0u64)
            }),
            release_item: Rc::new(|_| {}),
            set_measured_size: Rc::new(|_, _| {}),
            on_scroll: None,
            item_changed: None,
        }
    }

    /// `create_virtualizer` must return a node instead of panicking
    /// (the framework's default impl `unimplemented!()`s, which is
    /// the bug we just fixed). This test verifies the iOS backend's
    /// `create` entry point can be called with a minimal callbacks
    /// struct and produces a real `UIView` (the UICollectionView).
    #[test]
    fn regression_ios_virtualizer_does_not_unimplemented_panic() {
        // Cargo's iOS test runner spawns the test process on the
        // main thread by default; `new_unchecked` is therefore safe.
        // If a future test harness moves us off the main thread, the
        // first `UICollectionView::alloc` call would crash with an
        // NSInternalInconsistencyException anyway, surfacing the
        // misuse loudly.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };

        let mut instances = HashMap::new();
        let view = create(mtm, &mut instances, empty_callbacks(), 1.0, vlist(false));

        // The view must be a real UIView (UICollectionView is-a
        // UIView), and our side-state map must have exactly one
        // entry keyed by the view's pointer.
        let key = &*view as *const UIView as usize;
        assert!(
            instances.contains_key(&key),
            "create() must register the data source in the side map so UIKit's weak \
             delegate reference doesn't dangle"
        );

        // Smoke-test the teardown path. After `release`, the side
        // map must no longer hold the instance — that's what frees
        // the data source and the framework callbacks bundle it owns.
        release(&mut instances, &view);
        assert!(
            !instances.contains_key(&key),
            "release() must remove the instance from the side map so the data source \
             drops and its captured framework callbacks are freed"
        );
    }

    /// Phase-2 regression: when `horizontal = true`, the flow layout
    /// must be configured with `scrollDirection = horizontal (1)` and
    /// the data source must record the orientation so its
    /// `sizeForItemAt` returns axis-swapped sizes. The bug before this
    /// landed was that the `horizontal` parameter was parked
    /// (`let _ = _horizontal;`), so author-side `Virtualizer { horizontal:
    /// true }` rendered identically to the vertical default.
    #[test]
    fn regression_ios_virtualizer_horizontal_sets_scroll_direction() {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let mut instances = HashMap::new();
        let view = create(mtm, &mut instances, empty_callbacks(), 1.0, vlist(true));
        let key = &*view as *const UIView as usize;
        let instance = instances
            .get(&key)
            .expect("create() registers the instance");

        // Read the flow layout's `scrollDirection`. 1 = horizontal.
        let direction: NSInteger =
            unsafe { msg_send![&instance.layout, scrollDirection] };
        assert_eq!(
            direction, 1,
            "horizontal=true must set the flow layout's scrollDirection to 1 \
             (UICollectionViewScrollDirectionHorizontal)"
        );

        // And the data source must remember the orientation so the
        // size-callback reads the correct axis.
        assert!(
            instance.data_source.ivars().layout.get().axis.is_horizontal(),
            "horizontal=true must set the data source's layout axis so \
             `sizeForItemAt` returns axis-swapped sizes"
        );

        release(&mut instances, &view);
    }

    /// Grid regression: a `lanes > 1` layout must propagate the lane
    /// count + inter-lane spacing onto the flow layout
    /// (`minimumInteritemSpacing`) and the data source so
    /// `sizeForItemAt` divides the cross axis into columns. Without a
    /// live window we can't assert the resolved cell width, but we can
    /// assert the layout descriptor reached the data source and the
    /// flow layout's spacing was configured.
    #[test]
    fn regression_ios_virtualizer_grid_lanes_configures_layout() {
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let mut instances = HashMap::new();
        let layout = VirtualLayout {
            axis: Axis::Vertical,
            lanes: Lanes::Fixed(3),
            main_spacing: 8.0,
            cross_spacing: 12.0,
        };
        let view = create(mtm, &mut instances, empty_callbacks(), 1.0, layout);
        let key = &*view as *const UIView as usize;
        let instance = instances.get(&key).expect("instance registered");

        // Inter-item (cross) spacing on the flow layout drives the gap
        // between lanes on a line.
        let interitem: CGFloat =
            unsafe { msg_send![&instance.layout, minimumInteritemSpacing] };
        assert!(
            (interitem - 12.0).abs() < 0.01,
            "cross_spacing must set minimumInteritemSpacing (got {interitem})"
        );
        let line: CGFloat = unsafe { msg_send![&instance.layout, minimumLineSpacing] };
        assert!(
            (line - 8.0).abs() < 0.01,
            "main_spacing must set minimumLineSpacing (got {line})"
        );

        // The data source carries the lane count for `sizeForItemAt`.
        assert_eq!(
            instance.data_source.ivars().layout.get().lanes,
            Lanes::Fixed(3),
            "grid lane count must reach the data source"
        );

        release(&mut instances, &view);
    }
}
