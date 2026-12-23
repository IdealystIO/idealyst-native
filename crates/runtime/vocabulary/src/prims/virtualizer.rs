//! Virtualizer payload: `flat_list` / `virtualizer`.

use std::rc::Rc;

use runtime_shared::SafeAreaSides;
use runtime_shared::primitives::virtualizer::{
    ItemDiff, ItemKey, ItemSize, VirtualLayout, VirtualizerHandle,
};
use runtime_shared::primitives::virtualizer_anchor::VirtualizerAnchor;
use runtime_scene::Element;
use runtime_world::Value;

use crate::a11y_prop::A11yProp;
use crate::style_attach::StyleProp;

/// The `virtualizer` / `flat_list` primitive, in CLOSURE form: no
/// structured generator-backend metadata (`Derived<usize>` count, a
/// pre-built `row_template`, a row-index signal id) — every author shape
/// lowers to closures (crate docs). The fields are what runtime backends
/// consume:
///
/// - `item_count` is a plain closure; the handler's data effect calls it
///   so any signal reads inside subscribe, and re-fires
///   `virtualizer_data_changed` on change.
/// - `render_item` produces a **single-root** scene [`Element`] per
///   index. The handler realizes each row DETACHED, in its own
///   ownership scope, when the platform asks for it (lazy inversion of
///   control: the backend owns the visible-window math).
/// - `item_size` is the `Known`/`Measured` split; the handler owns the
///   measured-size cache.
/// - `layout` is the lane model (`VirtualLayout { axis, lanes,
///   spacing }`) that replaced `horizontal: bool` across all backends —
///   inert config passed to `create_virtualizer` once.
pub struct VirtualizerPrim {
    /// Reactive item count — reads inside subscribe the data effect.
    pub item_count: Box<dyn Fn() -> usize>,
    /// Stable identity for an index; the mounted-row and measured-size
    /// caches key off it so state survives reorders.
    pub item_key: Box<dyn Fn(usize) -> ItemKey>,
    /// Size-knowledge strategy (`Known` authoritative / `Measured`
    /// estimate + backend measurement).
    pub item_size: ItemSize,
    /// Materialize the row for an index. Must be single-root (wrap
    /// fragment rows in an item) — same contract as
    /// `MountCx::realize_detached`.
    pub render_item: Rc<dyn Fn(usize) -> Element>,
    /// Item-change detection (`flat_list<T>` supplies it from
    /// `T: PartialEq`). Lets the backend remount a surviving row whose
    /// item changed; `None` keeps every survivor as-is.
    pub item_diff: Option<ItemDiff>,
    /// Buffer factor outside the visible window (viewport extents).
    pub overscan: Value<f32>,
    /// Scroll axis (fixed at mount). Its `lanes` and spacing are the
    /// starting values of [`Self::lanes`] / [`Self::spacing`].
    pub layout: VirtualLayout,
    pub lanes: Option<Value<runtime_shared::primitives::virtualizer::Lanes>>,
    /// Gap between rows along the scroll axis.
    pub main_spacing: Option<Value<f32>>,
    /// Gap between lanes.
    pub cross_spacing: Option<Value<f32>>,
    pub style: Option<StyleProp>,
    pub a11y: A11yProp,
    /// Robot/automation anchor (`test_id = …`): the list's element in the
    /// robot registry, which its rows register under.
    pub test_id: Option<crate::TestId>,
    pub ref_fill: Option<Box<dyn FnOnce(VirtualizerHandle)>>,
    /// Scroll observer for the virtualizer's own scroller. Forwarded
    /// verbatim into `VirtualizerCallbacks::on_scroll`; see there for
    /// the contract.
    pub on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
    /// Called when the reader arrives within `end_reached_threshold` of
    /// the last item. The virtualizer's whole point is that the item
    /// count is large and unbounded, so "fetch the next page as they
    /// approach the end" is the paging idiom it exists to serve — and
    /// it cannot be spelled from `on_scroll`, which reports an offset
    /// and never the content extent it is an offset INTO.
    ///
    /// Same contract as `scroll_view`'s: edge-triggered (once per
    /// arrival, re-arming when the reader leaves the zone) and silent
    /// on a backend that does not answer `observe_scroll_end`.
    pub on_end_reached: Option<Rc<dyn Fn()>>,
    /// How close to the end counts as arriving, in logical px.
    pub end_reached_threshold: Value<f32>,
    /// `start_reached_threshold`; written into [`Self::anchor`] at mount.
    pub start_reached_threshold: Option<Value<f32>>,
    /// Sides on which the virtualizer's own scroller insets its CONTENT
    /// by the safe area, while continuing to draw through it.
    ///
    /// The `scroll_view` counterpart of this is
    /// `ScrollViewPrim::safe_area`; a virtualized list had no way to
    /// say it. The case is a list that reaches the bottom of the
    /// screen on a device with a home indicator: laying it out ABOVE
    /// the indicator leaves a dead band the list stops short of, and
    /// laying it out UNDER one with no inset hides the last item
    /// behind it. What a native list does is neither — it occupies the
    /// whole screen and insets its content, so rows scroll under the
    /// indicator and the last one can still be reached.
    ///
    /// Three-state like its neighbours: `None` is silence and the
    /// backend's default stands, `Some(EMPTY)` is an explicit opt-out.
    pub safe_area: Option<Value<SafeAreaSides>>,
    /// Empty scroll range before the first row and after the last
    /// (`runtime_shared::primitives::virtualizer::ContentInset`), each
    /// edge constant or reactive. `None` on both is silence: the backend
    /// is never called, and the list has no inset.
    pub content_inset_start: Option<Value<f32>>,
    pub content_inset_end: Option<Value<f32>>,
    /// Which edge the list keeps still, and its start / at-end observers
    /// (`runtime_shared::primitives::virtualizer_anchor`). Handed to the
    /// backend through `configure_virtualizer_anchor` only when something
    /// in it is set.
    pub anchor: VirtualizerAnchor,
}
