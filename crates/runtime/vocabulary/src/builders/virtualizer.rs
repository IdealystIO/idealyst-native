//! Virtualizer builder: `virtualizer()` (`flat_list`'s type-erased core).

use std::rc::Rc;

use runtime_shared::primitives::virtualizer::{
    Axis, ItemDiff, ItemKey, ItemSize, Lanes, VirtualLayout, VirtualizerHandle,
};
use runtime_shared::primitives::virtualizer_anchor::{ListAnchor, VirtualizerAnchor};
use runtime_scene::{item, Element};
use runtime_world::{IntoValue, Value};

use crate::prims::{PrimCell, VirtualizerPrim};
use crate::style_attach::IntoStyleProp;

/// Start a `virtualizer`. The four required callbacks are positional;
/// the typed `flat_list<T>` wrapper (`glue::primitives::flat_list`) sits
/// on this builder. Defaults: `overscan = 1.0`,
/// `VirtualLayout::default()` (vertical single-lane list, no gaps).
pub fn virtualizer(
    item_count: impl Fn() -> usize + 'static,
    item_key: impl Fn(usize) -> ItemKey + 'static,
    item_size: ItemSize,
    render_item: impl Fn(usize) -> Element + 'static,
) -> VirtualizerBuilder {
    VirtualizerBuilder {
        prim: VirtualizerPrim {
            item_count: Box::new(item_count),
            item_key: Box::new(item_key),
            item_size,
            render_item: Rc::new(render_item),
            item_diff: None,
            overscan: Value::Const(1.0),
            layout: VirtualLayout::default(),
            lanes: None,
            main_spacing: None,
            cross_spacing: None,
            style: None,
            a11y: Default::default(),
            test_id: None,
            ref_fill: None,
            on_scroll: None,
            on_end_reached: None,
            end_reached_threshold: Value::Const(0.0),
            start_reached_threshold: None,
            safe_area: None,
            content_inset_start: None,
            content_inset_end: None,
            anchor: VirtualizerAnchor::default(),
        },
    }
}

/// One value feeding two props.
fn shared<T: Clone + 'static>(v: Value<T>) -> (Value<T>, Value<T>) {
    match v {
        Value::Const(v) => (Value::Const(v.clone()), Value::Const(v)),
        Value::Dyn(f) => {
            let f: Rc<dyn Fn() -> T> = Rc::from(f);
            let g = f.clone();
            (Value::Dyn(Box::new(move || f())), Value::Dyn(Box::new(move || g())))
        }
    }
}

pub struct VirtualizerBuilder {
    prim: VirtualizerPrim,
}

impl VirtualizerBuilder {
    /// Buffer factor outside the visible window. Default `1.0` (one
    /// viewport extent above and below). Live.
    pub fn overscan(mut self, factor: impl IntoValue<f32>) -> Self {
        self.prim.overscan = factor.into_value();
        self
    }

    /// Item-change detection for keyed rows: with it, a row whose key
    /// survives a data change but whose item changed is re-rendered,
    /// while an unchanged survivor keeps its node. `flat_list` wires
    /// this from `T: PartialEq`; the raw builder has no `T` to compare,
    /// so without it every survivor is kept as-is.
    pub fn item_diff(mut self, diff: ItemDiff) -> Self {
        self.prim.item_diff = Some(diff);
        self
    }

    /// Scroll axis. Default `Axis::Vertical`. Set once at mount.
    pub fn axis(mut self, axis: Axis) -> Self {
        self.prim.layout.axis = axis;
        self
    }

    /// Cross-axis lane subdivision. `Lanes::Fixed(1)` (default) is a
    /// list; `Fixed(N)` an N-lane grid; `AutoFit` responsive. Live.
    pub fn lanes(mut self, lanes: impl IntoValue<Lanes>) -> Self {
        self.prim.lanes = Some(lanes.into_value());
        self
    }

    /// Gaps: `main` between grid-rows along the scroll axis, `cross`
    /// between lanes. Live.
    pub fn spacing(mut self, main: impl IntoValue<f32>, cross: impl IntoValue<f32>) -> Self {
        self.prim.main_spacing = Some(main.into_value());
        self.prim.cross_spacing = Some(cross.into_value());
        self
    }

    /// Convenience: equal gap on both axes. Live.
    pub fn gap(self, gap: impl IntoValue<f32>) -> Self {
        let (main, cross) = shared(gap.into_value());
        self.spacing(main, cross)
    }

    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    /// Robot/automation anchor (`test_id = …`): the mount handler
    /// registers the list under `id` in the vocabulary robot registry, and
    /// its rows under the list (`robot` feature; inert otherwise).
    pub fn test_id(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.prim.test_id = crate::automation_id(id);
        self
    }

    pub fn a11y(mut self, a11y: impl Into<crate::a11y_prop::A11yProp>) -> Self {
        self.prim.a11y = a11y.into();
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(VirtualizerHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    /// Observe the virtualizer's own scroll offset. Fires per scroll
    /// event with `(x, y)` in CSS px / native points — identical
    /// contract to `scroll_view`'s `.on_scroll(..)`, including which
    /// component is meaningful: a `Axis::Vertical` virtualizer reports
    /// `y` and a constant `0.0` for `x`, and vice versa.
    ///
    /// A virtualizer owns its scroller, so this is the only way a
    /// sibling can align to it — a sticky header that tracks the list,
    /// a second pane synced to the same offset. (For "load more", reach
    /// for [`on_end_reached`](Self::on_end_reached) instead: an offset
    /// alone cannot say how much is left.) Without it those force the
    /// app to hand-roll
    /// virtualization over a `scroll_view` purely to get the offset
    /// back.
    ///
    /// Runs like any author callback (outside `World::enter`); writes
    /// staged here flush with the surrounding dispatch. Keep it cheap
    /// — it fires at scroll frequency.
    pub fn on_scroll(mut self, handler: impl Fn(f32, f32) + 'static) -> Self {
        self.prim.on_scroll = Some(Rc::new(handler));
        self
    }

    /// Fetch-ahead hook: fires once when the reader comes within
    /// `threshold` px of the last item, and re-arms when they leave.
    ///
    /// Pair it with [`end_reached_threshold`](Self::end_reached_threshold).
    /// A backend that does not implement `observe_scroll_end` never
    /// fires it, so a list that grows ONLY this way stops growing —
    /// keep a manual control as the fallback.
    pub fn on_end_reached(mut self, handler: impl Fn() + 'static) -> Self {
        self.prim.on_end_reached = Some(Rc::new(handler));
        self
    }

    /// How close to the end counts as arriving, in logical px. Default
    /// `0.0` — the very end. A screenful is the usual choice, so the
    /// next page is there before the reader is.
    /// Inset the list's CONTENT by the safe area on `sides` while the
    /// scroller keeps drawing through it — see
    /// `VirtualizerPrim::safe_area`. This is how a list that reaches
    /// the bottom of the screen lets its rows scroll under the home
    /// indicator without the last one hiding behind it.
    pub fn safe_area(mut self, sides: impl IntoValue<runtime_shared::SafeAreaSides>) -> Self {
        self.prim.safe_area = Some(sides.into_value());
        self
    }

    /// Empty scroll range after the last row, in logical px along the
    /// scroll axis: the room a chat leaves under a reply box that floats
    /// over its bottom edge. Rows still scroll under it, and an
    /// end-anchored list rests its last row this far from the edge, stays
    /// pinned as it changes, and keeps a scrolled-up reader's rows where
    /// they are. Constant or reactive (a `Signal`, `ReadSignal` or memo
    /// following the overlay's height). Added to `safe_area`'s inset. See
    /// `runtime_shared::primitives::virtualizer::ContentInset`.
    pub fn content_inset_end(mut self, px: impl IntoValue<f32>) -> Self {
        self.prim.content_inset_end = Some(px.into_value());
        self
    }

    /// Empty scroll range before the first row, as
    /// [`content_inset_end`](Self::content_inset_end) is after the last.
    /// Scroll offsets count from the top of this inset.
    pub fn content_inset_start(mut self, px: impl IntoValue<f32>) -> Self {
        self.prim.content_inset_start = Some(px.into_value());
        self
    }

    /// Live.
    pub fn end_reached_threshold(mut self, px: impl IntoValue<f32>) -> Self {
        self.prim.end_reached_threshold = px.into_value();
        self
    }

    /// Which edge of its content the list keeps still. Default
    /// `ListAnchor::Start`.
    ///
    /// `ListAnchor::End` is a chat: index 0 is still the oldest item, but
    /// the list opens at its last one, stays there while items arrive
    /// and rows grow, and while the reader has scrolled up keeps the last
    /// row in view where it is as pages are prepended and rows above are
    /// measured. Content shorter than the list sits at its end. Scroll
    /// coordinates do not change: `scroll_offset`, `on_scroll` and
    /// `scroll_to_index` count from index 0 in both modes. See
    /// `runtime_shared::primitives::virtualizer_anchor` for the rules.
    ///
    /// Set once at mount.
    pub fn anchor(mut self, anchor: ListAnchor) -> Self {
        self.prim.anchor.anchor = anchor;
        self
    }

    /// Fire once when the reader comes within
    /// [`start_reached_threshold`](Self::start_reached_threshold) of index
    /// 0, and re-arm when they leave: the mirror of
    /// [`on_end_reached`](Self::on_end_reached), for paging back through
    /// older items in an end-anchored list.
    pub fn on_start_reached(mut self, handler: impl Fn() + 'static) -> Self {
        self.prim.anchor.on_start_reached = Some(Rc::new(handler));
        self
    }

    /// How close to the start counts as arriving, in logical px. Default
    /// `0.0`. Live.
    pub fn start_reached_threshold(mut self, px: impl IntoValue<f32>) -> Self {
        self.prim.start_reached_threshold = Some(px.into_value());
        self
    }

    /// Observe whether the reader is at the end of the list: called with
    /// the state the list opens in, then `true` / `false` each time the
    /// reader arrives at the end or leaves it (within
    /// `virtualizer_anchor::AT_END_TOLERANCE`). In an end-anchored list
    /// this is "pinned": drive a "jump to latest" button from it.
    pub fn on_at_end(mut self, handler: impl Fn(bool) + 'static) -> Self {
        self.prim.anchor.on_at_end = Some(Rc::new(handler));
        self
    }

    pub fn build(self) -> Element {
        item(PrimCell::new(self.prim), Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::primitives::virtualizer::ItemKey;
    use runtime_shared::SafeAreaSides;

    fn probe() -> VirtualizerBuilder {
        virtualizer(
            || 0usize,
            |i| i as ItemKey,
            ItemSize::Known(Rc::new(|_| 0.0)),
            |_| runtime_scene::Element::Fragment(Vec::new()),
        )
    }

    /// `safe_area` is the same three-state contract its `scroll_view`
    /// counterpart has: silence leaves the backend's default alone, and
    /// an EMPTY set is a stated opt-out rather than another way of
    /// saying nothing.
    ///
    /// A virtualized list had no way to say either, which is why one
    /// reaching the bottom of a phone screen could only stop short of
    /// the home indicator or hide its last row behind it — never do
    /// what a native list does and scroll under it with the content
    /// inset.
    #[test]
    fn safe_area_distinguishes_silence_from_a_stated_preference() {
        assert!(probe().prim.safe_area.is_none());
        assert_eq!(
            probe().safe_area(SafeAreaSides::BOTTOM).prim.safe_area.map(|v| v.get()),
            Some(SafeAreaSides::BOTTOM)
        );
        assert_eq!(
            probe().safe_area(SafeAreaSides::NONE).prim.safe_area.map(|v| v.get()),
            Some(SafeAreaSides::NONE),
            "an empty set must survive as Some — it is the opt-out, and \
             collapsing it to None would hand the decision back to the backend"
        );
    }
}
