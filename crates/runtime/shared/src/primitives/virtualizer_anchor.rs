//! End-anchored virtualizers (`ListAnchor::End`): the rules every backend
//! follows, as pure functions over scroll geometry.
//!
//! A chat list keeps index 0 as its oldest item, opens at its last one,
//! stays there while items arrive, and keeps what the reader is reading
//! still while pages are prepended above it. Each backend owns its own
//! scroller (a DOM overflow box, a `UICollectionView`, a `RecyclerView`,
//! …), so each one captures an [`EndAnchor`] before it changes the list's
//! geometry and asks it for the offset to apply afterwards. The rules
//! live here once so they agree:
//!
//! 1. **Open at the end.** A list starts [`EndAnchor::pinned`]: its first
//!    fill lands at the end, before the first frame paints.
//! 2. **Pinned stays pinned.** A reader within [`AT_END_TOLERANCE`] of
//!    the end before a change is at the new end after it.
//! 3. **Otherwise the last row in view stays put.** The trailing edge of
//!    the last row in view keeps its distance from the viewport's
//!    trailing edge; if that row is gone, the next one up that survived
//!    is used. Growth above the anchor, or inside it, pushes content
//!    toward the start, so the bottom of what the reader sees holds.
//! 4. **Short content sits at the end** ([`end_leading_pad`]). The pad is
//!    layout only: the scroll range stays `0..=max(0, content - viewport)`.
//! 5. **The reader's own scrolling is never fought.** Backends apply
//!    rules 2 and 3 only around geometry changes (data, measurement,
//!    viewport resize), never from a scroll event.
//! 6. **A jump holds its row.** After `scroll_to_index`, the row it put at
//!    the leading edge stays there through those changes until the reader
//!    scrolls ([`AnchorDriver::hold_row`]), in place of rules 2 and 3: the
//!    rows a jump brings in measure after it, and rule 3 would move the row
//!    the author asked for. A start-anchored list holds it the same way.
//! 7. **A row can be held where it is.** `VirtualizerHandle::hold_leading`
//!    holds the row showing a key at its current leading edge, the same
//!    way and until the reader scrolls ([`AnchorDriver::hold_in_place`]):
//!    a row the reader expands grows downward, pushing the rows below it
//!    down and moving nothing above it, where rule 3 would push it and
//!    everything above it up. In an end-anchored list the hold also ends
//!    when a change settles the list at its end (a collapse, or growth
//!    that still fits): the list is pinned again (rule 2).
//!
//! Coordinates are the content's own: offset 0 is index 0's leading edge,
//! the same space `VirtualizerHandle::scroll_offset` reports in both
//! modes, with no leading pad counted.

use std::rc::Rc;

use super::scroll_view::EndReach;
use super::virtualizer::ItemKey;

/// Which edge of its content a virtualizer keeps still.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ListAnchor {
    /// The list opens at index 0, and its scroll position counts from
    /// there. The default.
    #[default]
    Start,
    /// The list opens at its last item and keeps to it: a chat. See the
    /// module docs for the rules.
    End,
}

impl ListAnchor {
    pub fn is_end(self) -> bool {
        matches!(self, ListAnchor::End)
    }
}

/// How close to the end, in logical px, still counts as "at the end".
///
/// Not zero: scroll offsets land on device pixels (a 1.5x or 2.75x
/// screen rounds a logical offset), and a rubber band settles a fraction
/// of a pixel off, so an exact test would unpin a reader who never moved.
/// Small enough that a reader who scrolls a row away is not at the end.
pub const AT_END_TOLERANCE: f32 = 2.0;

/// The furthest the scroller can travel: `0` when the content fits.
pub fn max_offset(viewport: f32, content: f32) -> f32 {
    (content - viewport).max(0.0)
}

/// Whether `offset` is at the end of the content, within
/// [`AT_END_TOLERANCE`]. Content that fits its viewport is always at its
/// end (and at its start).
pub fn is_at_end(offset: f32, viewport: f32, content: f32) -> bool {
    max_offset(viewport, content) - offset <= AT_END_TOLERANCE
}

/// Rule 4: the space before the first row of an `End` list whose content
/// is shorter than its viewport, so the rows sit against the trailing
/// edge. `0` once the content fills the viewport.
pub fn end_leading_pad(viewport: f32, content: f32) -> f32 {
    if viewport <= 0.0 {
        return 0.0;
    }
    (viewport - content).max(0.0)
}

/// One mounted row, in content coordinates along the main axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowSpan {
    pub key: ItemKey,
    pub start: f32,
    pub end: f32,
}

/// What an `End` list keeps still across one geometry change. Capture it
/// before the change, [`restore`](Self::restore) after it.
#[derive(Clone, Debug, PartialEq)]
pub struct EndAnchor {
    pinned: bool,
    /// Rows in view, last first: each key with the distance from its
    /// trailing edge to the viewport's trailing edge.
    rows: Vec<(ItemKey, f32)>,
}

impl EndAnchor {
    /// The anchor a list starts with (rule 1): pinned, so its first fill
    /// lands at the end.
    pub fn pinned() -> Self {
        Self { pinned: true, rows: Vec::new() }
    }

    /// Record the reader's place. `rows` are the mounted rows, in any
    /// order; only those overlapping the viewport are kept.
    pub fn capture(
        offset: f32,
        viewport: f32,
        content: f32,
        rows: impl IntoIterator<Item = RowSpan>,
    ) -> Self {
        if is_at_end(offset, viewport, content) {
            return Self::pinned();
        }
        let bottom = offset + viewport;
        let mut in_view: Vec<RowSpan> = rows
            .into_iter()
            .filter(|r| r.end > offset && r.start < bottom)
            .collect();
        in_view.sort_by(|a, b| b.end.total_cmp(&a.end));
        Self {
            pinned: false,
            rows: in_view.into_iter().map(|r| (r.key, bottom - r.end)).collect(),
        }
    }

    /// Whether the reader was at the end when this was captured.
    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    /// The offset to apply after the change, given the new viewport and
    /// content extents and each surviving row's new trailing edge.
    /// `None` when nothing captured survived: the backend leaves its
    /// offset where its toolkit put it.
    pub fn restore(
        &self,
        viewport: f32,
        content: f32,
        row_end: impl Fn(ItemKey) -> Option<f32>,
    ) -> Option<f32> {
        let max = max_offset(viewport, content);
        if self.pinned {
            return Some(max);
        }
        self.rows.iter().find_map(|&(key, gap)| {
            row_end(key).map(|end| (end + gap - viewport).clamp(0.0, max))
        })
    }
}

/// Reports `on_at_end` transitions: the first sample, then only changes.
#[derive(Clone, Debug, Default)]
pub struct AtEndWatch {
    last: Option<bool>,
}

impl AtEndWatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one sample. `Some(at_end)` means "report this now".
    pub fn update(&mut self, offset: f32, viewport: f32, content: f32) -> Option<bool> {
        let now = is_at_end(offset, viewport, content);
        if self.last == Some(now) {
            return None;
        }
        self.last = Some(now);
        Some(now)
    }
}

/// The anchor settings a virtualizer was built with, handed to the
/// backend once (`VirtualizerOps::configure_virtualizer_anchor` in the
/// vocabulary's caps) when any of them is set.
#[derive(Clone, Default)]
pub struct VirtualizerAnchor {
    pub anchor: ListAnchor,
    /// Fired when the reader arrives within `start_reached_threshold` of
    /// index 0, with [`EndReach`]'s rules (edge-triggered, re-arms on
    /// leaving).
    pub on_start_reached: Option<Rc<dyn Fn()>>,
    pub start_reached_threshold: f32,
    /// Fired with `true` when the reader arrives at the end and `false`
    /// when they leave it ([`AtEndWatch`]); first with the state the list
    /// opens in.
    pub on_at_end: Option<Rc<dyn Fn(bool)>>,
}

impl VirtualizerAnchor {
    /// Whether the backend needs to hear about it at all.
    pub fn is_default(&self) -> bool {
        !self.anchor.is_end() && self.on_start_reached.is_none() && self.on_at_end.is_none()
    }
}

/// What one scroll sample asks the backend to report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[must_use]
pub struct EdgeEvents {
    pub start_reached: bool,
    pub at_end: Option<bool>,
}

/// The `on_start_reached` / `on_at_end` state of one list. A backend
/// samples it on each scroll event and after each geometry change, then
/// delivers the events with no borrow of its own held (the callbacks are
/// author code).
pub struct EdgeWatch {
    config: VirtualizerAnchor,
    start: EndReach,
    at_end: AtEndWatch,
}

impl EdgeWatch {
    pub fn new(config: VirtualizerAnchor) -> Self {
        let start = EndReach::new(config.start_reached_threshold);
        Self { config, start, at_end: AtEndWatch::new() }
    }

    pub fn anchor(&self) -> ListAnchor {
        self.config.anchor
    }

    /// A live `start_reached_threshold`. The arming is kept, as
    /// [`EndReach::set_threshold`] does: the next sample decides.
    pub fn set_start_threshold(&mut self, px: f32) {
        self.config.start_reached_threshold = px;
        self.start.set_threshold(px);
    }

    /// Feed one sample of the scroller's geometry.
    pub fn sample(&mut self, offset: f32, viewport: f32, content: f32) -> EdgeEvents {
        EdgeEvents {
            start_reached: self.config.on_start_reached.is_some()
                && self.start.update_start(offset, viewport, content),
            at_end: if self.config.on_at_end.is_some() {
                self.at_end.update(offset, viewport, content)
            } else {
                None
            },
        }
    }

    /// The callbacks, cloned out so the caller can drop its borrow of the
    /// watch before running author code.
    pub fn callbacks(&self) -> EdgeCallbacks {
        EdgeCallbacks {
            on_start_reached: self.config.on_start_reached.clone(),
            on_at_end: self.config.on_at_end.clone(),
        }
    }
}

/// The author callbacks of an [`EdgeWatch`], to run after its borrow is
/// released.
#[derive(Clone, Default)]
pub struct EdgeCallbacks {
    pub on_start_reached: Option<Rc<dyn Fn()>>,
    pub on_at_end: Option<Rc<dyn Fn(bool)>>,
}

impl EdgeCallbacks {
    pub fn deliver(&self, events: EdgeEvents) {
        if events.start_reached {
            if let Some(f) = &self.on_start_reached {
                f();
            }
        }
        if let (Some(at_end), Some(f)) = (events.at_end, &self.on_at_end) {
            f(at_end);
        }
    }
}

/// A backend's view of its own scroller, in the content frame the rules
/// use: `offset` 0 is the start of the scroll range, and the rows'
/// spans are in the same frame (a backend that pads short content adds the
/// pad to both). Implemented per backend over its native scroller.
pub trait AnchorGeometry {
    /// The scroll offset along the main axis.
    fn offset(&self) -> f32;
    /// The viewport's extent along the main axis.
    fn viewport(&self) -> f32;
    /// The scrollable content's extent along the main axis (the scroll
    /// range is `0..=max(0, content - viewport)`).
    fn content(&self) -> f32;
    /// The rows the backend has laid out (at least those in view), in any
    /// order.
    fn rows(&self) -> Vec<RowSpan>;
    /// The trailing edge of the row showing `key`, after the change; `None`
    /// when the key is gone.
    fn row_end(&self, key: ItemKey) -> Option<f32>;
    /// The leading edge of the row showing `key`; `None` when it is gone or
    /// not laid out. Read only while a row is held
    /// ([`AnchorDriver::hold_row`], [`AnchorDriver::hold_in_place`]).
    fn row_start(&self, key: ItemKey) -> Option<f32> {
        self.rows().into_iter().find(|r| r.key == key).map(|r| r.start)
    }
}

/// A held row: the one an explicit jump (`scroll_to_index`) put at the
/// leading edge (rule 6), or one held where it was (rule 7), kept there
/// while the rows around it change: `lead` is its start's distance past the
/// viewport's leading edge (the start inset after a jump; negative when the
/// row starts above the viewport), `at` the offset the list last left the
/// scroller at while holding it (`None` until the first settle after a jump
/// that could not read it).
#[derive(Clone, Copy, Debug)]
struct Hold {
    key: ItemKey,
    lead: f32,
    at: Option<f32>,
    /// Rule 7 in an end-anchored list: the content extent when the hold
    /// began, then at each settle. A settle at the end with a different
    /// extent ends the hold. Compared to the extent, so the settles between
    /// the hold and the change it is for (the list already at its end) keep
    /// it; updated each settle, so a collapse back to the extent the hold
    /// began with still counts as a change.
    release_at_end: Option<f32>,
}

/// One list's anchor state: the end anchor of an `End` list and the edge
/// observers of either mode. The same driver serves every native backend;
/// the web shim mirrors it in JS. A backend calls:
///
/// - [`before_change`](Self::before_change) before it applies a geometry
///   change (a data change, a measured size, a relayout);
/// - [`restore_target`](Self::restore_target) once the change is laid
///   out, and scrolls there if it is `Some`, holding no borrow of the
///   driver (a native scroll call can deliver a scroll event
///   synchronously);
/// - [`settled`](Self::settled) after that, and on every scroll event,
///   delivering the returned events with no borrow held;
/// - [`viewport_changed`](Self::viewport_changed) from its layout pass:
///   when `true`, the viewport was resized (a keyboard, a rotation, the
///   first layout) and the backend restores as after a change.
///
/// [`restore_and_settle`] does the last three steps with the borrows in
/// the right places.
pub struct AnchorDriver {
    end: bool,
    anchor: EndAnchor,
    /// `(offset, viewport)` when `anchor` was captured.
    captured_at: Option<(f32, f32)>,
    watch: EdgeWatch,
    /// The list has settled once with a viewport. Scroll events before
    /// that come from the toolkit's first layout (AppKit scrolls its clip
    /// while it loads the rows), not from the reader: a capture there
    /// would replace rule 1's pin with "scrolled to the top".
    opened: bool,
    /// A jump's row, held at the leading edge until the reader scrolls.
    hold: Option<Hold>,
}

impl AnchorDriver {
    pub fn new(config: VirtualizerAnchor) -> Self {
        Self {
            end: config.anchor.is_end(),
            // Rule 1: a new end-anchored list is pinned.
            anchor: EndAnchor::pinned(),
            captured_at: None,
            watch: EdgeWatch::new(config),
            opened: false,
            hold: None,
        }
    }

    /// `VirtualizerOps::update_virtualizer_start_threshold`: move the zone
    /// `on_start_reached` fires in.
    pub fn set_start_threshold(&mut self, px: f32) {
        self.watch.set_start_threshold(px);
    }

    /// After `scroll_to_index` put the row showing `key` at the leading
    /// edge, `lead` past it, scrolling the list to `at` (`None` when the
    /// backend cannot read its offset in the rules' frame outside a layout
    /// pass: the next [`settled`](Self::settled) records it, and scroll
    /// events until then are the jump's own): hold it there until the
    /// reader scrolls. Rows
    /// measured after a jump change size around it, and the end anchor would
    /// keep the LAST row in view still, moving the row the author asked for
    /// (rows a third of their estimate put it near the bottom). A data
    /// change, a measured size and a viewport resize all restore to the held
    /// row; a scroll event at the offset the list settled at is the list's
    /// own, and keeps it. A start-anchored list holds the row too: rows
    /// above it that size after the jump would otherwise move it.
    pub fn hold_row(&mut self, key: ItemKey, lead: f32, at: Option<f32>) {
        self.hold = Some(Hold { key, lead, at, release_at_end: None });
    }

    /// Rule 7 (`VirtualizerHandle::hold_leading`): hold the row showing
    /// `key` at its current leading edge through the geometry changes that
    /// follow, until the reader scrolls: the row growing pushes the rows
    /// below it down and moves nothing above it. Call it before the change
    /// (an expand), with the geometry as it is now. In an end-anchored list
    /// it replaces rules 2 and 3 while it holds, and a settle that leaves
    /// the list at its end after the content changed ends it, so a collapse
    /// or growth that still fits keeps a pinned reader pinned. Nothing
    /// happens when the row is not laid out, or before the list has a
    /// viewport.
    pub fn hold_in_place(&mut self, key: ItemKey, g: &impl AnchorGeometry) {
        if g.viewport() <= 0.0 {
            return;
        }
        let Some(start) = g.row_start(key) else { return };
        self.hold = Some(Hold {
            key,
            lead: start - g.offset(),
            at: Some(g.offset()),
            release_at_end: self.end.then(|| g.content()),
        });
    }

    /// Whether the scroller is at the offset the list itself last left it
    /// at while holding a row: the jump, or a restore to the held row.
    fn at_own_offset(&self, g: &impl AnchorGeometry) -> bool {
        self.hold.is_some_and(|h| h.at.is_none_or(|at| (g.offset() - at).abs() < 0.5))
    }

    /// Whether a row is held (rule 6 or 7). A start-anchored backend that
    /// keeps its own place otherwise reads this: while a row is held,
    /// [`restore_target`](Self::restore_target)'s `None` means "already
    /// there", not "yours to restore".
    pub fn holds_row(&self) -> bool {
        self.hold.is_some()
    }

    /// Whether this is an end-anchored list.
    pub fn is_end(&self) -> bool {
        self.end
    }

    /// Whether an end-anchored list is pinned to its end: what its next
    /// restore does. A backend that must ask its toolkit to bring the
    /// last row in BEFORE laying out (Android's `RecyclerView` lays out
    /// only the rows near the reader) reads this first.
    pub fn is_pinned(&self) -> bool {
        self.end && self.hold.is_none() && self.anchor.is_pinned()
    }

    /// The author callbacks, to deliver [`EdgeEvents`] with.
    pub fn callbacks(&self) -> EdgeCallbacks {
        self.watch.callbacks()
    }

    /// Before a geometry change. If the reader scrolled since the anchor
    /// was captured and the scroll event has not been seen yet, recapture
    /// now, while the geometry is still the old one: restoring the stale
    /// anchor would pull the reader back by what they just scrolled. Not
    /// when the viewport changed: then the offset may be the toolkit's
    /// clamp, and the stored anchor is the reader's place.
    pub fn before_change(&mut self, g: &impl AnchorGeometry) {
        if !self.end {
            return;
        }
        let Some((offset, viewport)) = self.captured_at else { return };
        if (g.viewport() - viewport).abs() >= 0.5 {
            return;
        }
        if (g.offset() - offset).abs() >= 0.5 && !self.at_own_offset(g) {
            self.hold = None;
            self.capture(g);
        }
    }

    /// After the change is laid out: where to scroll, if anywhere.
    pub fn restore_target(&self, g: &impl AnchorGeometry) -> Option<f32> {
        if g.viewport() <= 0.0 {
            return None;
        }
        let held = self.hold.and_then(|h| {
            let max = max_offset(g.viewport(), g.content());
            g.row_start(h.key).map(|start| (start - h.lead).clamp(0.0, max))
        });
        if held.is_none() && !self.end {
            return None;
        }
        held.or_else(|| self.anchor.restore(g.viewport(), g.content(), |k| g.row_end(k)))
            .filter(|t| (t - g.offset()).abs() >= 0.5)
    }

    /// After a restore, and on every scroll event: recapture the reader's
    /// place and sample the edge observers.
    pub fn settled(&mut self, g: &impl AnchorGeometry) -> EdgeEvents {
        if g.viewport() <= 0.0 {
            // Not laid out yet: nothing to capture, and nothing has
            // arrived anywhere.
            return EdgeEvents::default();
        }
        self.opened = true;
        if self.end {
            // Captured even while a row is held: if the held row goes, the
            // restore falls back to the rows in view.
            self.capture(g);
        }
        if let Some(h) = &mut self.hold {
            h.at = Some(g.offset());
            if let Some(content) = h.release_at_end {
                if (g.content() - content).abs() >= 0.5
                    && is_at_end(g.offset(), g.viewport(), g.content())
                {
                    // Rule 7's end: the capture above already pinned the list.
                    self.hold = None;
                } else {
                    h.release_at_end = Some(g.content());
                }
            }
        }
        self.watch.sample(g.offset(), g.viewport(), g.content())
    }

    /// A scroll event: [`settled`](Self::settled) once the list has
    /// opened, nothing before.
    pub fn scroll_event(&mut self, g: &impl AnchorGeometry) -> EdgeEvents {
        if !self.opened {
            return EdgeEvents::default();
        }
        if !self.at_own_offset(g) {
            self.hold = None;
        }
        self.settled(g)
    }

    /// From the backend's layout pass: whether the viewport is not the
    /// one the anchor was captured with (or none was, and the list now
    /// has a viewport): the backend then restores.
    pub fn viewport_changed(&self, g: &impl AnchorGeometry) -> bool {
        let viewport = g.viewport();
        if viewport <= 0.0 {
            return false;
        }
        match self.captured_at {
            Some((_, v)) => (viewport - v).abs() >= 0.5,
            None => true,
        }
    }

    fn capture(&mut self, g: &impl AnchorGeometry) {
        self.anchor = EndAnchor::capture(g.offset(), g.viewport(), g.content(), g.rows());
        self.captured_at = Some((g.offset(), g.viewport()));
    }

    /// Re-pin an end-anchored list now (`VirtualizerHandle::scroll_to_end`),
    /// before the scroll event that confirms it.
    pub fn pin(&mut self) {
        if self.end {
            self.anchor = EndAnchor::pinned();
            self.captured_at = None;
            self.hold = None;
        }
    }
}

/// [`AnchorDriver::restore_target`] → scroll → [`AnchorDriver::settled`] →
/// deliver, with no borrow of the driver held across the scroll (which can
/// re-enter it through a synchronous scroll event) or the delivery (author
/// code). `set_offset` scrolls the backend's scroller to an offset in the
/// geometry's frame.
pub fn restore_and_settle<G: AnchorGeometry>(
    driver: &std::cell::RefCell<AnchorDriver>,
    g: &G,
    set_offset: impl FnOnce(f32),
) {
    let target = driver.borrow().restore_target(g);
    if let Some(t) = target {
        set_offset(t);
    }
    let (events, callbacks) = {
        let mut d = driver.borrow_mut();
        (d.settled(g), d.callbacks())
    };
    callbacks.deliver(events);
}

/// A scroll event: recapture and sample, then deliver with no borrow held.
pub fn scrolled<G: AnchorGeometry>(driver: &std::cell::RefCell<AnchorDriver>, g: &G) {
    let (events, callbacks) = {
        let mut d = driver.borrow_mut();
        (d.scroll_event(g), d.callbacks())
    };
    callbacks.deliver(events);
}

/// The anchor of a backend that windows its rows itself, from exact row
/// offsets, in one pass that runs after every geometry change AND every
/// scroll (GTK, the Win32 painted scene, the GPU scene). Such a pass
/// cannot tell a change from a scroll by what triggered it, so it compares:
/// a pass whose content or viewport extent differs from the last settled
/// one is a change (restore, then settle); any other pass whose offset
/// moved is a scroll (recapture only).
pub struct PassAnchor {
    driver: std::cell::RefCell<AnchorDriver>,
    /// `(content, viewport)` of the last settled pass; `None` before the
    /// first.
    settled: std::cell::Cell<Option<(f32, f32)>>,
    /// The offset the last pass ended at.
    offset: std::cell::Cell<f32>,
    /// The next pass restores even with an unchanged geometry: after
    /// [`pin`](Self::pin), or when the scroller could not take the restore
    /// yet (see [`pass`](Self::pass)).
    owed: std::cell::Cell<bool>,
}

impl PassAnchor {
    pub fn new(config: VirtualizerAnchor) -> Self {
        Self {
            driver: std::cell::RefCell::new(AnchorDriver::new(config)),
            settled: std::cell::Cell::new(None),
            offset: std::cell::Cell::new(0.0),
            owed: std::cell::Cell::new(false),
        }
    }

    /// Whether this is an end-anchored list (rule 4's pad applies).
    pub fn is_end(&self) -> bool {
        self.driver.borrow().is_end()
    }

    /// [`AnchorDriver::set_start_threshold`].
    pub fn set_start_threshold(&self, px: f32) {
        self.driver.borrow_mut().set_start_threshold(px);
    }

    /// `VirtualizerHandle::scroll_to_end`: pin now; the next pass restores
    /// to the end.
    pub fn pin(&self) {
        self.driver.borrow_mut().pin();
        self.owed.set(true);
    }

    /// `VirtualizerHandle::scroll_to_index`: hold the row showing `key` at
    /// the leading edge, `lead` past it ([`AnchorDriver::hold_row`]); the
    /// next pass restores to it.
    pub fn hold_row(&self, key: ItemKey, lead: f32, at: Option<f32>) {
        self.driver.borrow_mut().hold_row(key, lead, at);
        self.owed.set(true);
    }

    /// `VirtualizerHandle::hold_leading`: hold the row showing `key` where
    /// it is ([`AnchorDriver::hold_in_place`]). `g` is the geometry of the
    /// last pass, as it still stands.
    pub fn hold_in_place(&self, key: ItemKey, g: &impl AnchorGeometry) {
        self.driver.borrow_mut().hold_in_place(key, g);
    }

    /// One windowing pass, run once the pass knows its rows' offsets and
    /// before it windows. `geometry(offset)` is the pass's geometry at an
    /// offset; `offset`, `viewport` and `content` are what the pass read.
    /// `set_offset(target)` scrolls the scroller and returns the offset it
    /// took (a toolkit clamps to the range it has). `range_ready()` says
    /// whether the scroller's range is already `content`'s: GTK applies a
    /// new document size one allocation later, and a restore clamped by the
    /// old range is owed to the next pass instead of being captured.
    ///
    /// Returns the offset to window at. Delivers the edge observers, with
    /// no borrow of the driver held.
    pub fn pass<G: AnchorGeometry>(
        &self,
        geometry: impl Fn(f32) -> G,
        offset: f32,
        viewport: f32,
        content: f32,
        set_offset: impl FnOnce(f32) -> f32,
        range_ready: impl FnOnce() -> bool,
    ) -> f32 {
        if viewport <= 0.0 {
            return offset;
        }
        let changed = self.settled.get() != Some((content, viewport));
        let events = if changed || self.owed.get() {
            let target = self.driver.borrow().restore_target(&geometry(offset));
            let offset = match target {
                Some(t) => set_offset(t),
                None => offset,
            };
            self.offset.set(offset);
            let ready = range_ready();
            self.owed.set(!ready);
            if !ready {
                return offset;
            }
            self.settled.set(Some((content, viewport)));
            self.driver.borrow_mut().settled(&geometry(offset))
        } else if (offset - self.offset.get()).abs() >= 0.5 {
            self.offset.set(offset);
            self.driver.borrow_mut().scroll_event(&geometry(offset))
        } else {
            return offset;
        };
        let callbacks = self.driver.borrow().callbacks();
        callbacks.deliver(events);
        self.offset.get()
    }
}

/// Row spans and ends over parallel `offsets` / `sizes` / `keys`, the
/// shape a pass-based backend ([`PassAnchor`]) already has.
pub struct OffsetsGeometry<'a> {
    pub offsets: &'a [f32],
    pub sizes: &'a [f32],
    pub keys: &'a [ItemKey],
    pub offset: f32,
    pub viewport: f32,
    pub content: f32,
}

impl AnchorGeometry for OffsetsGeometry<'_> {
    fn offset(&self) -> f32 {
        self.offset
    }
    fn viewport(&self) -> f32 {
        self.viewport
    }
    fn content(&self) -> f32 {
        self.content
    }
    fn rows(&self) -> Vec<RowSpan> {
        let (top, bottom) = (self.offset, self.offset + self.viewport);
        (0..self.sizes.len())
            .map(|i| RowSpan {
                key: self.keys[i],
                start: self.offsets[i],
                end: self.offsets[i] + self.sizes[i].max(0.0),
            })
            .skip_while(|r| r.end <= top)
            .take_while(|r| r.start < bottom)
            .collect()
    }
    fn row_end(&self, key: ItemKey) -> Option<f32> {
        let i = self.keys.iter().position(|k| *k == key)?;
        Some(self.offsets[i] + self.sizes[i].max(0.0))
    }
    fn row_start(&self, key: ItemKey) -> Option<f32> {
        let i = self.keys.iter().position(|k| *k == key)?;
        Some(self.offsets[i])
    }
}

#[cfg(test)]
mod live_threshold_tests {
    use super::*;

    /// A live `start_reached_threshold` moves the zone the next sample is
    /// judged against.
    #[test]
    fn start_threshold_moves_the_zone() {
        let mut watch = EdgeWatch::new(VirtualizerAnchor {
            on_start_reached: Some(std::rc::Rc::new(|| {})),
            start_reached_threshold: 10.0,
            ..Default::default()
        });
        assert!(!watch.sample(50.0, 100.0, 1000.0).start_reached);
        watch.set_start_threshold(60.0);
        assert!(watch.sample(50.0, 100.0, 1000.0).start_reached);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn rows(sizes: &[(ItemKey, f32)]) -> Vec<RowSpan> {
        let mut at = 0.0;
        sizes
            .iter()
            .map(|&(key, size)| {
                let r = RowSpan { key, start: at, end: at + size };
                at += size;
                r
            })
            .collect()
    }

    fn end_of(rows: &[RowSpan], key: ItemKey) -> Option<f32> {
        rows.iter().find(|r| r.key == key).map(|r| r.end)
    }

    fn total(rows: &[RowSpan]) -> f32 {
        rows.last().map_or(0.0, |r| r.end)
    }

    #[test]
    fn a_new_list_opens_at_its_end() {
        let after = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (4, 100.0)]);
        let a = EndAnchor::pinned();
        assert_eq!(a.restore(250.0, total(&after), |k| end_of(&after, k)), Some(150.0));
    }

    #[test]
    fn a_pinned_list_stays_pinned_when_items_arrive() {
        let before = rows(&[(1, 100.0), (2, 100.0), (3, 100.0)]);
        // 300 of content in a 200 viewport, at the end (100).
        let a = EndAnchor::capture(100.0, 200.0, total(&before), before.clone());
        assert!(a.is_pinned());
        let after = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (4, 80.0)]);
        assert_eq!(a.restore(200.0, total(&after), |k| end_of(&after, k)), Some(180.0));
    }

    #[test]
    fn a_pinned_list_stays_pinned_when_its_last_row_grows_or_the_viewport_shrinks() {
        let before = rows(&[(1, 100.0), (2, 100.0), (3, 100.0)]);
        let a = EndAnchor::capture(100.0, 200.0, total(&before), before.clone());
        let grown = rows(&[(1, 100.0), (2, 100.0), (3, 260.0)]);
        assert_eq!(a.restore(200.0, total(&grown), |k| end_of(&grown, k)), Some(260.0));
        // A keyboard takes 120 of the viewport.
        assert_eq!(a.restore(80.0, total(&before), |k| end_of(&before, k)), Some(220.0));
    }

    #[test]
    fn within_tolerance_counts_as_pinned_and_beyond_it_does_not() {
        let before = rows(&[(1, 100.0), (2, 100.0), (3, 100.0)]);
        assert!(EndAnchor::capture(100.0 - AT_END_TOLERANCE, 200.0, 300.0, before.clone()).is_pinned());
        assert!(!EndAnchor::capture(100.0 - AT_END_TOLERANCE - 1.0, 200.0, 300.0, before).is_pinned());
    }

    /// The reader scrolled up: rows 2 to 4 are in view, 4's bottom 30 px
    /// below the viewport's. A page prepended above and a row above
    /// measured taller must leave row 4 exactly there.
    #[test]
    fn a_reader_scrolled_up_keeps_the_last_row_in_view_through_a_prepend() {
        let before = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (4, 100.0), (5, 100.0), (6, 100.0)]);
        // Viewport 200 at offset 170: shows 170..370, i.e. rows 2..4.
        let a = EndAnchor::capture(170.0, 200.0, total(&before), before.clone());
        assert!(!a.is_pinned());
        let after = rows(&[
            (100, 50.0), (101, 70.0), // prepended page
            (1, 140.0),             // measured taller than its estimate
            (2, 100.0), (3, 100.0), (4, 100.0), (5, 100.0), (6, 100.0),
        ]);
        let offset = a.restore(200.0, total(&after), |k| end_of(&after, k)).unwrap();
        let bottom = offset + 200.0;
        assert_eq!(end_of(&after, 4).unwrap(), bottom + 30.0);
        // The same content shift as the 160 px added above.
        assert_eq!(offset, 170.0 + 160.0);
    }

    #[test]
    fn a_reader_scrolled_up_is_not_moved_by_items_arriving_below() {
        let before = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (4, 100.0)]);
        let a = EndAnchor::capture(50.0, 200.0, total(&before), before.clone());
        let after = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (4, 100.0), (5, 100.0)]);
        assert_eq!(a.restore(200.0, total(&after), |k| end_of(&after, k)), Some(50.0));
    }

    #[test]
    fn a_row_in_view_that_grows_pushes_content_above_it_upward() {
        let before = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (4, 100.0), (5, 100.0)]);
        // 150..350: the last row in view is 4 (300..400).
        let a = EndAnchor::capture(150.0, 200.0, total(&before), before.clone());
        let after = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (4, 160.0), (5, 100.0)]);
        // Row 4's bottom was 50 below the viewport's bottom; it stays so.
        let offset = a.restore(200.0, total(&after), |k| end_of(&after, k)).unwrap();
        assert_eq!(end_of(&after, 4).unwrap() - (offset + 200.0), 50.0);
    }

    #[test]
    fn a_removed_anchor_row_falls_back_to_the_next_one_up() {
        let before = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (4, 100.0), (5, 100.0)]);
        let a = EndAnchor::capture(120.0, 200.0, total(&before), before.clone());
        // Row 4 (the last in view) is deleted.
        let after = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (5, 100.0)]);
        let offset = a.restore(200.0, total(&after), |k| end_of(&after, k)).unwrap();
        // Row 3's bottom (300) was 20 above the viewport's bottom (320).
        assert_eq!(offset + 200.0 - end_of(&after, 3).unwrap(), 20.0);
    }

    #[test]
    fn nothing_surviving_leaves_the_offset_alone() {
        let before = rows(&[(1, 100.0), (2, 100.0), (3, 100.0)]);
        let a = EndAnchor::capture(10.0, 100.0, total(&before), before);
        assert_eq!(a.restore(100.0, 300.0, |_| None), None);
    }

    #[test]
    fn restore_clamps_to_the_scroll_range() {
        let before = rows(&[(1, 100.0), (2, 100.0), (3, 100.0), (4, 100.0)]);
        // 250..350: rows 3 and 4 in view.
        let a = EndAnchor::capture(250.0, 100.0, total(&before), before.clone());
        // Row 4 goes, so row 3 anchors, but keeping its gap would need
        // offset 250 of a range that now ends at 200.
        let after = rows(&[(1, 100.0), (2, 100.0), (3, 100.0)]);
        assert_eq!(a.restore(100.0, total(&after), |k| end_of(&after, k)), Some(200.0));
    }

    #[test]
    fn short_content_is_padded_to_the_end_and_only_then() {
        assert_eq!(end_leading_pad(500.0, 120.0), 380.0);
        assert_eq!(end_leading_pad(500.0, 500.0), 0.0);
        assert_eq!(end_leading_pad(500.0, 900.0), 0.0);
        // An unlaid-out list (no viewport yet) is not padded.
        assert_eq!(end_leading_pad(0.0, 120.0), 0.0);
    }

    #[test]
    fn at_end_watch_reports_the_first_state_then_changes_only() {
        let mut w = AtEndWatch::new();
        assert_eq!(w.update(400.0, 100.0, 500.0), Some(true));
        assert_eq!(w.update(399.0, 100.0, 500.0), None);
        assert_eq!(w.update(300.0, 100.0, 500.0), Some(false));
        assert_eq!(w.update(200.0, 100.0, 500.0), None);
        assert_eq!(w.update(400.0, 100.0, 500.0), Some(true));
    }

    #[test]
    fn edge_watch_delivers_start_reached_once_per_arrival_and_at_end_transitions() {
        let starts = Rc::new(RefCell::new(0));
        let ends = Rc::new(RefCell::new(Vec::new()));
        let mut w = EdgeWatch::new(VirtualizerAnchor {
            anchor: ListAnchor::End,
            on_start_reached: Some({
                let s = starts.clone();
                Rc::new(move || *s.borrow_mut() += 1)
            }),
            start_reached_threshold: 50.0,
            on_at_end: Some({
                let e = ends.clone();
                Rc::new(move |v| e.borrow_mut().push(v))
            }),
        });
        let cb = w.callbacks();
        // Opens at the end of 1000 px in a 200 px viewport.
        cb.deliver(w.sample(800.0, 200.0, 1000.0));
        // Scrolls to the top: start reached, no longer at the end.
        cb.deliver(w.sample(30.0, 200.0, 1000.0));
        cb.deliver(w.sample(0.0, 200.0, 1000.0));
        // A page is prepended and the anchor keeps the reader 600 px in:
        // out of the zone, so the next arrival counts again.
        cb.deliver(w.sample(600.0, 200.0, 1600.0));
        cb.deliver(w.sample(10.0, 200.0, 1600.0));
        assert_eq!(*starts.borrow(), 2);
        assert_eq!(*ends.borrow(), vec![true, false]);
    }

    #[test]
    fn a_default_anchor_needs_no_backend_call() {
        assert!(VirtualizerAnchor::default().is_default());
        assert!(!VirtualizerAnchor { anchor: ListAnchor::End, ..Default::default() }.is_default());
        assert!(!VirtualizerAnchor { on_at_end: Some(Rc::new(|_| {})), ..Default::default() }.is_default());
    }

    /// A fake scroller over a column of rows, to drive [`AnchorDriver`].
    struct Fake {
        rows: RefCell<Vec<(ItemKey, f32)>>,
        offset: std::cell::Cell<f32>,
        viewport: std::cell::Cell<f32>,
    }

    impl Fake {
        fn new(sizes: &[(ItemKey, f32)], viewport: f32) -> Self {
            Self {
                rows: RefCell::new(sizes.to_vec()),
                offset: std::cell::Cell::new(0.0),
                viewport: std::cell::Cell::new(viewport),
            }
        }
        fn spans(&self) -> Vec<RowSpan> {
            rows(&self.rows.borrow())
        }
        fn top_of(&self, key: ItemKey) -> f32 {
            self.spans().iter().find(|r| r.key == key).unwrap().start - self.offset.get()
        }
        fn at_end(&self) -> bool {
            is_at_end(self.offset.get(), self.viewport.get(), self.content())
        }
    }

    impl AnchorGeometry for Fake {
        fn offset(&self) -> f32 {
            self.offset.get()
        }
        fn viewport(&self) -> f32 {
            self.viewport.get()
        }
        fn content(&self) -> f32 {
            total(&self.spans())
        }
        fn rows(&self) -> Vec<RowSpan> {
            self.spans()
        }
        fn row_end(&self, key: ItemKey) -> Option<f32> {
            end_of(&self.spans(), key)
        }
    }

    fn driver(end: bool) -> RefCell<AnchorDriver> {
        RefCell::new(AnchorDriver::new(VirtualizerAnchor {
            anchor: if end { ListAnchor::End } else { ListAnchor::Start },
            ..Default::default()
        }))
    }

    fn settle(d: &RefCell<AnchorDriver>, g: &Fake) {
        restore_and_settle(d, g, |t| g.offset.set(t));
    }

    #[test]
    fn driver_opens_at_the_end_on_its_first_layout_and_follows_appends() {
        let g = Fake::new(&(0..10).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        assert!(d.borrow().viewport_changed(&g), "the first layout restores");
        settle(&d, &g);
        assert!(g.at_end());
        d.borrow_mut().before_change(&g);
        g.rows.borrow_mut().push((10, 80.0));
        settle(&d, &g);
        assert!(g.at_end());
        assert!(!d.borrow().viewport_changed(&g));
    }

    /// REGRESSION (macOS): AppKit scrolls its clip view while it first
    /// loads the rows, before the list has settled. Captured, that event
    /// read "scrolled to the top" and the list opened at index 0.
    #[test]
    fn regression_driver_ignores_scroll_events_before_the_list_opens() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        scrolled(&d, &g);
        assert!(d.borrow().viewport_changed(&g), "still owes its first restore");
        settle(&d, &g);
        assert!(g.at_end(), "opened at the end");
        // After it opened, scroll events are the reader's.
        g.offset.set(300.0);
        scrolled(&d, &g);
        g.rows.borrow_mut().push((20, 50.0));
        settle(&d, &g);
        assert_eq!(g.offset.get(), 300.0, "the reader stays where they scrolled");
    }

    #[test]
    fn driver_does_not_pull_back_a_reader_whose_scroll_event_is_late() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        // The reader scrolls up to 300, but the event has not arrived
        // when a page is prepended.
        g.offset.set(300.0);
        d.borrow_mut().before_change(&g);
        let before = g.top_of(8);
        g.rows.borrow_mut().splice(0..0, [(100, 40.0), (101, 40.0)]);
        settle(&d, &g);
        assert_eq!(g.top_of(8), before, "row 8 held at its place");
        assert_eq!(g.offset.get(), 380.0);
    }

    #[test]
    fn driver_restores_through_a_viewport_resize_with_the_stored_anchor() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        // A keyboard takes 80: the toolkit keeps the offset, so the end
        // goes out of view, until the driver restores.
        g.viewport.set(120.0);
        assert!(d.borrow().viewport_changed(&g));
        d.borrow_mut().before_change(&g);
        settle(&d, &g);
        assert!(g.at_end());
        // Scrolled up, a resize keeps the last row in view's bottom gap.
        g.offset.set(400.0);
        scrolled(&d, &g);
        // 400..520: the last row in view is 10 (500..550), 30 below the bottom.
        g.viewport.set(200.0);
        settle(&d, &g);
        assert_eq!(g.offset.get() + 200.0 - 550.0, -30.0);
    }

    #[test]
    fn a_start_anchored_driver_never_scrolls_but_samples_edges() {
        let ends = Rc::new(RefCell::new(Vec::new()));
        let e = ends.clone();
        let d = RefCell::new(AnchorDriver::new(VirtualizerAnchor {
            on_at_end: Some(Rc::new(move |v| e.borrow_mut().push(v))),
            ..Default::default()
        }));
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        settle(&d, &g);
        assert_eq!(g.offset.get(), 0.0, "a start-anchored list stays at the start");
        g.offset.set(800.0);
        scrolled(&d, &g);
        assert_eq!(*ends.borrow(), vec![false, true]);
    }

    #[test]
    fn an_unlaid_out_list_reports_nothing() {
        let ends = Rc::new(RefCell::new(Vec::new()));
        let e = ends.clone();
        let d = RefCell::new(AnchorDriver::new(VirtualizerAnchor {
            anchor: ListAnchor::End,
            on_at_end: Some(Rc::new(move |v| e.borrow_mut().push(v))),
            ..Default::default()
        }));
        let g = Fake::new(&[(1, 50.0)], 0.0);
        settle(&d, &g);
        assert!(ends.borrow().is_empty());
        assert!(!d.borrow().viewport_changed(&g));
    }

    /// Scrolled to `key` (its start at the top) and held there, as a
    /// backend's `scroll_to_index` does.
    fn jump(d: &RefCell<AnchorDriver>, g: &Fake, key: ItemKey) {
        g.offset.set(g.spans().iter().find(|r| r.key == key).unwrap().start);
        d.borrow_mut().hold_row(key, 0.0, Some(g.offset.get()));
    }

    /// Rows `range` measure at `size` (they were estimates).
    fn measure(d: &RefCell<AnchorDriver>, g: &Fake, range: std::ops::Range<ItemKey>, size: f32) {
        d.borrow_mut().before_change(g);
        for r in g.rows.borrow_mut().iter_mut().filter(|r| range.contains(&r.0)) {
            r.1 = size;
        }
        settle(d, g);
    }

    /// REGRESSION (#2965): after `scroll_to_index`, the rows at the target
    /// measured (60 estimated, 18 real) and the end anchor kept the LAST row
    /// in view still, which put the row jumped to near the bottom.
    #[test]
    fn regression_a_jumped_to_row_holds_the_leading_edge_while_rows_measure() {
        let g = Fake::new(&(0..100).map(|k| (k, 60.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        jump(&d, &g, 50);
        // The jump's own scroll event, late (web delivers them a frame on).
        scrolled(&d, &g);
        measure(&d, &g, 45..62, 18.0);
        assert_eq!(g.top_of(50), 0.0, "row 50 still starts the viewport");
        // A data change above keeps it there too.
        d.borrow_mut().before_change(&g);
        g.rows.borrow_mut().splice(0..0, [(1000, 40.0)]);
        settle(&d, &g);
        assert_eq!(g.top_of(50), 0.0);
        assert!(!d.borrow().is_pinned());
    }

    /// A backend that cannot read its offset outside a layout pass holds
    /// with `at: None`: scroll events before the next settle are the
    /// jump's own.
    #[test]
    fn a_hold_without_an_offset_takes_the_next_settles() {
        let g = Fake::new(&(0..100).map(|k| (k, 60.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        g.offset.set(3000.0);
        d.borrow_mut().hold_row(50, 0.0, None);
        scrolled(&d, &g);
        measure(&d, &g, 45..62, 18.0);
        assert_eq!(g.top_of(50), 0.0);
        g.offset.set(g.offset.get() + 30.0);
        scrolled(&d, &g);
        let before = g.top_of(53);
        measure(&d, &g, 45..53, 30.0);
        assert_eq!(g.top_of(53), before, "released by the reader's scroll");
    }

    #[test]
    fn the_reader_scrolling_releases_a_held_row() {
        let g = Fake::new(&(0..100).map(|k| (k, 60.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        jump(&d, &g, 50);
        settle(&d, &g);
        g.offset.set(g.offset.get() + 30.0);
        scrolled(&d, &g);
        // Back to rule 3: the last row in view (53, 3180..3240, viewport
        // 3030..3230) keeps its place as rows above it measure.
        let before = g.top_of(53);
        measure(&d, &g, 45..53, 18.0);
        assert_eq!(g.top_of(53), before);
        assert_ne!(g.top_of(50), 0.0);
    }

    #[test]
    fn a_held_row_that_goes_falls_back_to_the_rows_in_view() {
        let g = Fake::new(&(0..100).map(|k| (k, 60.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        jump(&d, &g, 50);
        settle(&d, &g);
        let before = g.top_of(53);
        d.borrow_mut().before_change(&g);
        g.rows.borrow_mut().retain(|r| r.0 != 50);
        settle(&d, &g);
        assert_eq!(g.top_of(53), before, "the last row in view holds");
    }

    /// Rows above a start-anchored list's jumped-to row that size later
    /// (UIKit sizes the rows it prefetches above the viewport) move it too.
    #[test]
    fn a_start_anchored_list_holds_a_jumped_to_row_until_the_reader_scrolls() {
        let g = Fake::new(&(0..100).map(|k| (k, 60.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(false);
        settle(&d, &g);
        jump(&d, &g, 50);
        measure(&d, &g, 40..50, 18.0);
        assert_eq!(g.top_of(50), 0.0);
        g.offset.set(g.offset.get() + 30.0);
        scrolled(&d, &g);
        let offset = g.offset.get();
        measure(&d, &g, 30..40, 18.0);
        assert_eq!(g.offset.get(), offset, "released, a start-anchored list scrolls itself no more");
    }

    /// Row `key` grows to `size` (the reader expanded it), as a measure.
    fn grow(d: &RefCell<AnchorDriver>, g: &Fake, key: ItemKey, size: f32) {
        measure(d, g, key..key + 1, size);
    }

    /// REGRESSION (#2967): in a pinned end-anchored list, a row the reader
    /// expands grew upward: rule 2 kept the end in place, so the row they
    /// pressed, and everything above it, moved up away from the pointer.
    #[test]
    fn regression_a_row_held_in_place_grows_downward_in_a_pinned_list() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        assert!(g.at_end());
        // Rows 16..19 are in view; 17 starts 50 down.
        let (top17, top16) = (g.top_of(17), g.top_of(16));
        d.borrow_mut().hold_in_place(17, &g);
        grow(&d, &g, 17, 170.0);
        assert_eq!(g.top_of(17), top17, "the expanded row did not move");
        assert_eq!(g.top_of(16), top16, "nor did the row above it");
        assert_eq!(g.top_of(18), top17 + 170.0, "the row below moved down");
        assert!(!g.at_end(), "the growth pushed the end out of view");
        assert!(!d.borrow().is_pinned());

        // Without the hold, the same growth moves the row up (rule 2).
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        let top17 = g.top_of(17);
        grow(&d, &g, 17, 170.0);
        assert_eq!(g.top_of(17), top17 - 120.0);
    }

    #[test]
    fn a_row_held_in_place_grows_downward_for_a_scrolled_up_reader() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        g.offset.set(300.0);
        scrolled(&d, &g);
        // 300..500: rows 6..9, row 7 at 50.
        d.borrow_mut().hold_in_place(7, &g);
        grow(&d, &g, 7, 140.0);
        assert_eq!(g.top_of(7), 50.0, "rule 3 would have moved it up 90");
        assert_eq!(g.offset.get(), 300.0);
    }

    /// An expand measures more than once (an estimate, the real size, an
    /// image arriving): the hold lasts through all of them, and through
    /// items arriving, until the reader scrolls.
    #[test]
    fn a_row_held_in_place_holds_until_the_reader_scrolls() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        let top = g.top_of(17);
        d.borrow_mut().hold_in_place(17, &g);
        // A settle before the change (a layout pass, the list already at
        // its end) keeps the hold.
        settle(&d, &g);
        for size in [120.0, 260.0, 300.0] {
            grow(&d, &g, 17, size);
            assert_eq!(g.top_of(17), top);
        }
        d.borrow_mut().before_change(&g);
        g.rows.borrow_mut().push((20, 50.0));
        settle(&d, &g);
        assert_eq!(g.top_of(17), top, "an arrival does not pull the reader along");

        g.offset.set(g.offset.get() + 40.0);
        scrolled(&d, &g);
        // Released: rule 3 again. The last row in view (17, 50..350 of a
        // 200 viewport) keeps its trailing edge as 17 grows further.
        let before = g.offset.get() + 200.0 - g.row_end(17).unwrap();
        grow(&d, &g, 17, 340.0);
        assert_eq!(g.offset.get() + 200.0 - g.row_end(17).unwrap(), before);
    }

    /// A collapse at the end settles the list at its end: the hold ends and
    /// the list is pinned again, so it follows what arrives next.
    #[test]
    fn a_row_held_in_place_that_collapses_at_the_end_re_pins_the_list() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        g.rows.borrow_mut()[18].1 = 200.0;
        settle(&d, &g);
        assert!(g.at_end());
        d.borrow_mut().hold_in_place(18, &g);
        grow(&d, &g, 18, 50.0);
        assert!(g.at_end());
        assert!(d.borrow().is_pinned(), "pinned again");
        d.borrow_mut().before_change(&g);
        g.rows.borrow_mut().push((20, 80.0));
        settle(&d, &g);
        assert!(g.at_end(), "follows the arrival");
    }

    /// Expanded, then collapsed back: the content returns to the extent the
    /// hold began with, and the list settles at its end, pinned again.
    #[test]
    fn a_row_held_in_place_expanded_then_collapsed_re_pins_the_list() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        let top = g.top_of(17);
        d.borrow_mut().hold_in_place(17, &g);
        grow(&d, &g, 17, 200.0);
        assert!(!g.at_end());
        grow(&d, &g, 17, 50.0);
        assert!(g.at_end());
        assert_eq!(g.top_of(17), top);
        assert!(d.borrow().is_pinned(), "pinned again");
    }

    #[test]
    fn a_row_held_in_place_in_a_start_anchored_list_holds_through_rows_above_sizing() {
        let g = Fake::new(&(0..40).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(false);
        settle(&d, &g);
        g.offset.set(500.0);
        scrolled(&d, &g);
        let top = g.top_of(11);
        d.borrow_mut().hold_in_place(11, &g);
        measure(&d, &g, 5..10, 20.0);
        grow(&d, &g, 11, 150.0);
        assert_eq!(g.top_of(11), top);
        assert_eq!(g.top_of(12), top + 150.0);
        assert!(d.borrow().holds_row());
        g.offset.set(g.offset.get() + 10.0);
        scrolled(&d, &g);
        assert!(!d.borrow().holds_row(), "released by the reader's scroll");
    }

    #[test]
    fn holding_a_row_that_is_not_laid_out_does_nothing() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        d.borrow_mut().hold_in_place(999, &g);
        assert!(d.borrow().is_pinned());
        // And nothing before the list has a viewport.
        let unlaid = Fake::new(&[(1, 50.0)], 0.0);
        let d = driver(true);
        d.borrow_mut().hold_in_place(1, &unlaid);
        assert!(d.borrow().is_pinned());
    }

    #[test]
    fn pass_anchor_holds_a_row_in_place() {
        let p = Pass::new(20, 200.0);
        p.run();
        assert_eq!(p.offset.get(), 800.0);
        let sizes: Vec<f32> = p.sizes.borrow().iter().map(|r| r.1).collect();
        let keys: Vec<ItemKey> = p.sizes.borrow().iter().map(|r| r.0).collect();
        let offsets: Vec<f32> = (0..20).map(|i| i as f32 * 50.0).collect();
        p.anchor.hold_in_place(
            17,
            &OffsetsGeometry { offsets: &offsets, sizes: &sizes, keys: &keys, offset: 800.0, viewport: 200.0, content: 1000.0 },
        );
        p.sizes.borrow_mut()[17].1 = 170.0;
        p.run();
        assert_eq!(p.offset.get(), 800.0, "row 17 (850) stayed 50 down");
        assert_eq!(*p.at_end.borrow(), vec![true, false]);
    }

    #[test]
    fn pin_re_pins_before_the_scroll_event() {
        let g = Fake::new(&(0..20).map(|k| (k, 50.0)).collect::<Vec<_>>(), 200.0);
        let d = driver(true);
        settle(&d, &g);
        g.offset.set(100.0);
        scrolled(&d, &g);
        d.borrow_mut().pin();
        g.rows.borrow_mut().push((20, 50.0));
        settle(&d, &g);
        assert!(g.at_end());
    }

    /// A pass-based list: offsets recomputed each pass, the scroller
    /// clamping to `[0, content - viewport]`.
    struct Pass {
        sizes: RefCell<Vec<(ItemKey, f32)>>,
        offset: std::cell::Cell<f32>,
        viewport: f32,
        anchor: PassAnchor,
        at_end: Rc<RefCell<Vec<bool>>>,
    }

    impl Pass {
        fn new(n: u64, viewport: f32) -> Self {
            let at_end: Rc<RefCell<Vec<bool>>> = Rc::default();
            let log = at_end.clone();
            Self {
                sizes: RefCell::new((0..n).map(|k| (k, 50.0)).collect()),
                offset: std::cell::Cell::new(0.0),
                viewport,
                anchor: PassAnchor::new(VirtualizerAnchor {
                    anchor: ListAnchor::End,
                    on_at_end: Some(Rc::new(move |v| log.borrow_mut().push(v))),
                    ..Default::default()
                }),
                at_end,
            }
        }
        fn run(&self) {
            let sizes: Vec<f32> = self.sizes.borrow().iter().map(|r| r.1).collect();
            let keys: Vec<ItemKey> = self.sizes.borrow().iter().map(|r| r.0).collect();
            let mut offsets = Vec::new();
            let mut at = end_leading_pad(self.viewport, sizes.iter().sum());
            for s in &sizes {
                offsets.push(at);
                at += s;
            }
            let content = at.max(self.viewport);
            let max = max_offset(self.viewport, content);
            let geometry = |offset| OffsetsGeometry {
                offsets: &offsets,
                sizes: &sizes,
                keys: &keys,
                offset,
                viewport: self.viewport,
                content,
            };
            self.offset.set(self.offset.get().clamp(0.0, max));
            self.anchor.pass(
                geometry,
                self.offset.get(),
                self.viewport,
                content,
                |t| {
                    self.offset.set(t.clamp(0.0, max));
                    self.offset.get()
                },
                || true,
            );
        }
    }

    #[test]
    fn pass_anchor_opens_at_the_end_and_holds_the_reader_across_a_prepend() {
        let p = Pass::new(20, 200.0);
        p.run();
        assert_eq!(p.offset.get(), 800.0, "opened at the end");
        assert_eq!(*p.at_end.borrow(), vec![true]);
        p.offset.set(300.0);
        p.run();
        assert_eq!(*p.at_end.borrow(), vec![true, false], "a moved offset is a scroll");
        p.sizes.borrow_mut().splice(0..0, [(100, 40.0), (101, 40.0)]);
        p.run();
        assert_eq!(p.offset.get(), 380.0, "the rows in view stay in view");
        p.run();
        assert_eq!(p.offset.get(), 380.0, "an unchanged pass changes nothing");
    }

    #[test]
    fn pass_anchor_re_pins_and_owes_a_restore_the_range_could_not_take() {
        let p = Pass::new(20, 200.0);
        p.run();
        p.offset.set(100.0);
        p.run();
        p.anchor.pin();
        p.run();
        assert_eq!(p.offset.get(), 800.0, "pinned again");

        // A scroller whose range lags one pass behind the content.
        let q = PassAnchor::new(VirtualizerAnchor { anchor: ListAnchor::End, ..Default::default() });
        let (offsets, sizes, keys) = (vec![0.0, 50.0, 100.0, 150.0, 200.0], vec![50.0; 5], vec![0, 1, 2, 3, 4]);
        let g = |offset| OffsetsGeometry { offsets: &offsets, sizes: &sizes, keys: &keys, offset, viewport: 100.0, content: 250.0 };
        let took = q.pass(g, 0.0, 100.0, 250.0, |_| 100.0, || false);
        assert_eq!(took, 100.0, "clamped by the old range");
        let took = q.pass(g, 100.0, 100.0, 250.0, |t| t, || true);
        assert_eq!(took, 150.0, "restored once the range caught up");
    }

    /// A list with a `ContentInset` reports geometry with it folded in:
    /// rows start after `start`, and the content runs `end` past the last
    /// row. The rules then hold the inset with no change of their own.
    fn inset_rows(sizes: &[(ItemKey, f32)], inset: crate::primitives::virtualizer::ContentInset) -> (Vec<RowSpan>, f32) {
        let rows: Vec<RowSpan> = rows(sizes)
            .into_iter()
            .map(|r| RowSpan { start: r.start + inset.start, end: r.end + inset.start, ..r })
            .collect();
        let content = total(&rows) + inset.end;
        (rows, content)
    }

    #[test]
    fn an_end_inset_keeps_a_pinned_lists_last_row_clear_of_the_trailing_edge() {
        use crate::primitives::virtualizer::ContentInset;
        let sizes = [(1, 100.0), (2, 100.0), (3, 100.0), (4, 100.0)];
        let (rows, content) = inset_rows(&sizes, ContentInset::new(0.0, 60.0));
        let offset = EndAnchor::pinned().restore(250.0, content, |k| end_of(&rows, k)).unwrap();
        // Opens with the last row's bottom 60 above the viewport's.
        assert_eq!(end_of(&rows, 4).unwrap(), offset + 250.0 - 60.0);
        assert!(is_at_end(offset, 250.0, content));

        // The reply box grows to 140 while the reader is pinned: still
        // pinned, the last row rides up with it.
        let a = EndAnchor::capture(offset, 250.0, content, rows.clone());
        assert!(a.is_pinned());
        let (grown, content) = inset_rows(&sizes, ContentInset::new(0.0, 140.0));
        let offset = a.restore(250.0, content, |k| end_of(&grown, k)).unwrap();
        assert_eq!(end_of(&grown, 4).unwrap(), offset + 250.0 - 140.0);
    }

    #[test]
    fn an_inset_change_leaves_a_scrolled_up_readers_rows_where_they_are() {
        use crate::primitives::virtualizer::ContentInset;
        let sizes = [(1, 100.0), (2, 100.0), (3, 100.0), (4, 100.0), (5, 100.0), (6, 100.0)];
        let (rows, content) = inset_rows(&sizes, ContentInset::new(30.0, 60.0));
        // 200..400: rows 2 and 3 in view (130..230, 230..330), 4 partly.
        let a = EndAnchor::capture(200.0, 200.0, content, rows.clone());
        assert!(!a.is_pinned());
        let before = end_of(&rows, 4).unwrap() - 400.0;
        // Both edges change: the start inset moves every row down 20.
        let (moved, content) = inset_rows(&sizes, ContentInset::new(50.0, 10.0));
        let offset = a.restore(200.0, content, |k| end_of(&moved, k)).unwrap();
        assert_eq!(offset, 220.0, "followed the rows the start inset moved");
        assert_eq!(end_of(&moved, 4).unwrap() - (offset + 200.0), before);
    }

    #[test]
    fn short_content_sits_against_the_end_inset() {
        use crate::primitives::virtualizer::ContentInset;
        let inset = ContentInset::new(10.0, 60.0);
        let (rows, content) = inset_rows(&[(1, 50.0), (2, 50.0)], inset);
        let pad = end_leading_pad(400.0, content);
        // The last row ends 60 above the viewport's end, with no scroll range.
        assert_eq!(pad + end_of(&rows, 2).unwrap(), 400.0 - 60.0);
        assert_eq!(max_offset(400.0, pad + content), 0.0);
    }

    #[test]
    fn content_inset_is_never_negative() {
        use crate::primitives::virtualizer::ContentInset;
        assert_eq!(ContentInset::new(-5.0, 12.0), ContentInset { start: 0.0, end: 12.0 });
        assert_eq!(ContentInset::new(4.0, 6.0).total(), 10.0);
    }
}
