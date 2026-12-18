//! The Robot's reads of what the engine shows, and its direct scroll.
//!
//! A native backend answers these from its toolkit's live objects
//! (`-[NSView hitTest:]`, `isHiddenOrHasHiddenAncestor`, `masksToBounds`, an
//! `NSScrollView`'s clip view). The engine has no toolkit under it: its node
//! tree, the walks the renderer and the pointer dispatch make over it, and the
//! scroll offsets on its scroll views are what the user sees and touches. So
//! each read here asks the same walk the real behaviour comes from:
//!
//! - **shown**: the subtree the renderer paints, the opacity it paints with
//!   (`renderer::walk` multiplies each node's animated or tweened opacity down
//!   the chain).
//! - **clip**: what the renderer clips children to: a scroll view scrolls them,
//!   `overflow: hidden` cuts them (`renderer::walk`'s `clips_children`).
//! - **hit**: the pointer path a press at the point takes
//!   (`host::pointer_path_at`), overlays first, so a covered element answers
//!   `false` as it would to a finger.
//! - **scroll**: the offset and range of a scroll view, moved the way its
//!   handle moves it (`handles::place_scroll`).
//!
//! Every read uses the last layout. The Robot lays out a stale tree before it
//! asks (`newcore`'s verb router runs `lay_out_if_stale`).

use runtime_vocabulary::caps::{ContentClip, NativeInjection, ScrollPort, ScrollTarget};

use crate::animation::{AnimProperty, TweenKey};
use crate::backend_impl::WgpuBackend;
use crate::node::{NodeKind, WgpuNode};

/// Opacity at or below which a node counts as invisible: the bar the native
/// backends' `is_shown` use (macOS `alphaValue` × layer opacity, Windows'
/// painters).
const TRANSPARENT: f32 = 0.003;

impl WgpuBackend {
    /// `IntrospectionOps::is_shown`: `node` is on the subtree the renderer
    /// paints (under the window's root, on a navigator's shown screen, not in
    /// a portal hidden behind another screen) and the opacity it paints with,
    /// its own times every ancestor's, is above ~0. A node created but not
    /// inserted, or detached (a kept screen behind the shown one), is not
    /// shown.
    pub(crate) fn is_shown_impl(&self, node: &WgpuNode) -> bool {
        if self.layout.is_dropped(node.borrow().layout) {
            return false;
        }
        let Some(root) = self.root() else { return false };
        let now = crate::time::Instant::now();
        self.painted_opacity(&root, node, 1.0, now).is_some_and(|o| o > TRANSPARENT)
    }

    /// The opacity `target` paints with when the walk from `node` (whose
    /// ancestors multiplied to `inherited`) reaches it; `None` when it is not
    /// on the painted subtree. A fully transparent branch is still walked:
    /// its descendants are present, only invisible, and answer `Some(0)`.
    fn painted_opacity(&self, node: &WgpuNode, target: &WgpuNode, inherited: f32, now: crate::time::Instant) -> Option<f32> {
        let here = inherited * self.own_opacity(node, now);
        if std::rc::Rc::ptr_eq(node, target) {
            return Some(here);
        }
        crate::host::visible_children_for_input(node)
            .iter()
            .find_map(|child| self.painted_opacity(child, target, here, now))
    }

    /// The renderer's per-node opacity: an animated override, else the
    /// style's, through any running opacity transition.
    fn own_opacity(&self, node: &WgpuNode, now: crate::time::Instant) -> f32 {
        let data = node.borrow();
        data.animated.as_deref().and_then(|a| a.opacity).unwrap_or_else(|| {
            self.animator.sample(TweenKey::new(data.layout, AnimProperty::Opacity), data.render.opacity, now)
        })
    }

    /// `IntrospectionOps::content_clip`: a scroll view (a `scroll_view`, a
    /// list's or a grid's scroller) scrolls its children into its box; a node
    /// styled `overflow: hidden` cuts them at its padding box; anything else
    /// lets them draw outside.
    pub(crate) fn content_clip_impl(&self, node: &WgpuNode) -> ContentClip {
        let data = node.borrow();
        if matches!(data.kind, NodeKind::ScrollView { .. }) {
            ContentClip::Scroll
        } else if data.render.overflow_hidden {
            ContentClip::Hidden
        } else {
            ContentClip::Visible
        }
    }

    /// `IntrospectionOps::hit_contains`: a press at `(x, y)` (window logical
    /// px, `absolute_frame`'s space) lands on `node` or one of its
    /// descendants. The path is the one the pointer dispatch takes: open
    /// overlays first, each node's frame with its scroll offsets, the shown
    /// screens only, `pointer_events: none` passing the press to what is
    /// beneath. `None` with nothing mounted.
    pub(crate) fn hit_contains_impl(&self, node: &WgpuNode, x: f32, y: f32) -> Option<bool> {
        let root = self.root()?;
        let path = crate::host::pointer_path_at(self, &root, (x, y));
        Some(path.iter().any(|entry| std::rc::Rc::ptr_eq(&entry.node, node)))
    }

    /// `IntrospectionOps::scroll_port`: a scroll view's offset and the
    /// largest offset on each axis it scrolls (`0` on one it doesn't). Its
    /// port is its own box (`None`): the engine's scroll bars float over the
    /// content and take no room. A window doesn't scroll, so there is no
    /// `Host` scroller.
    pub(crate) fn scroll_port_impl(&self, node: &WgpuNode, target: ScrollTarget) -> Option<ScrollPort> {
        if target != ScrollTarget::Node || self.layout.is_dropped(node.borrow().layout) {
            return None;
        }
        let (axis, x, y) = match &node.borrow().kind {
            NodeKind::ScrollView { axis, offset_x, offset_y, .. } => (*axis, *offset_x, *offset_y),
            _ => return None,
        };
        let (max_x, max_y) = crate::handles::scroll_range(self, node);
        Some(ScrollPort {
            x,
            y,
            max_x: if axis.scrolls_x() { max_x } else { 0.0 },
            max_y: if axis.scrolls_y() { max_y } else { 0.0 },
            port: None,
        })
    }

    /// `IntrospectionOps::set_scroll_offset`: move the scroller `scroll_port`
    /// reports, through its handle's path (clamped, `on_scroll` told). An
    /// injection: `on_scroll` is author code that may borrow the backend.
    pub(crate) fn set_scroll_offset_impl(
        &self,
        node: &WgpuNode,
        target: ScrollTarget,
        x: f32,
        y: f32,
    ) -> Option<NativeInjection> {
        self.scroll_port_impl(node, target)?;
        let node = node.clone();
        Some(Box::new(move || {
            use runtime_shared::primitives::scroll_view::ScrollViewOps;
            crate::handles::WGPU_SCROLL_VIEW_OPS.scroll_to(&node, x, y);
            Ok(())
        }))
    }

    /// `ScrollOps::set_node_scroll`: set a scroll view's offset (clamped as a
    /// wheel's is); a no-op on anything else, as on the DOM. The caller holds
    /// the backend mutably (a navigator restoring a screen's offset), so
    /// `on_scroll` hears the move on the next microtask, as a browser fires
    /// `scroll` after a `scrollTop` write, and only when the offset changed.
    pub(crate) fn set_node_scroll_impl(&mut self, node: &WgpuNode, x: f32, y: f32) {
        if self.layout.is_dropped(node.borrow().layout) || !crate::handles::place_scroll(self, node, x, y) {
            return;
        }
        let node = node.clone();
        runtime_shared::scheduling::schedule_microtask(move || crate::node::fire_on_scroll(&node));
        crate::scheduler::request_redraw();
    }
}
