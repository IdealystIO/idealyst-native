//! Backend-provided `*Ops` impls so `AnimatedValue::bind(...)` writes
//! actually reach our [`TerminalBackend::set_animated_f32`] /
//! [`set_animated_color`] paths.
//!
//! Without these, the framework's `Ref<ViewHandle>::with(|h| ...)`
//! call ends up on `NoopViewOps`, every animation tick silently
//! discards its value, and the screen never updates. Mirrors the
//! macOS / iOS handle-ops bridge.

use std::any::Any;
use std::rc::Rc;

use runtime_shared::animation::AnimProp;
use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::{TextHandle, TextOps, ViewHandle, ViewOps};

use crate::node::TermNode;
use crate::GLOBAL_BACKEND;

pub(crate) struct TermViewOps;

thread_local! {
    /// A `ViewHandle::focus` that found the backend busy and waits for its
    /// microtask; a `blur` of the same view before then cancels it.
    static PENDING_FOCUS: std::cell::Cell<Option<u32>> = const { std::cell::Cell::new(None) };
}

impl ViewOps for TermViewOps {
    /// Focus a focusable view. A terminal node is reachable as soon as it
    /// exists, so this applies at once. Called while the backend is
    /// borrowed (from inside a backend call), it finishes on a microtask.
    fn focus(&self, node: &dyn Any) {
        let Some(n) = node.downcast_ref::<TermNode>() else { return };
        let id = n.id;
        PENDING_FOCUS.with(|p| p.set(None));
        if with_backend(|b| b.focus_view(id)).is_some() {
            return;
        }
        PENDING_FOCUS.with(|p| p.set(Some(id)));
        runtime_shared::scheduling::schedule_microtask(move || {
            if PENDING_FOCUS.with(|p| p.get()) == Some(id) {
                PENDING_FOCUS.with(|p| p.set(None));
                with_backend(|b| b.focus_view(id));
            }
        });
    }

    fn blur(&self, node: &dyn Any) {
        let Some(n) = node.downcast_ref::<TermNode>() else { return };
        let id = n.id;
        PENDING_FOCUS.with(|p| {
            if p.get() == Some(id) {
                p.set(None);
            }
        });
        if with_backend(|b| b.blur_view(id)).is_none() {
            runtime_shared::scheduling::schedule_microtask(move || {
                with_backend(|b| b.blur_view(id));
            });
        }
    }

    fn rect(&self, node: &dyn Any) -> ViewportRect {
        frame_of(node).unwrap_or(ViewportRect {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        })
    }

    fn frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        frame_of(node)
    }

    /// Where the last composed frame drew the node, in layout px: the
    /// parent-relative `frame` summed down the tree, less scroll offsets,
    /// plus translates and sticky pins.
    fn absolute_frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        let n = node.downcast_ref::<TermNode>()?;
        with_backend(|b| b.absolute_frame_px(n.id)).flatten()
    }

    fn set_animated_f32(&self, node: &dyn Any, prop: AnimProp, value: f32) {
        let Some(n) = node.downcast_ref::<TermNode>() else { return };
        with_backend(|b| {
            use runtime_vocabulary::caps::AnimationOps;
            b.set_animated_f32(n, prop, value);
        });
    }

    fn set_animated_color(&self, node: &dyn Any, prop: AnimProp, value: [f32; 4]) {
        let Some(n) = node.downcast_ref::<TermNode>() else { return };
        with_backend(|b| {
            use runtime_vocabulary::caps::AnimationOps;
            b.set_animated_color(n, prop, value);
        });
    }
}

pub(crate) struct TermTextOps;

impl TextOps for TermTextOps {
    fn set_animated_color(&self, node: &dyn Any, prop: AnimProp, value: [f32; 4]) {
        let Some(n) = node.downcast_ref::<TermNode>() else { return };
        with_backend(|b| {
            use runtime_vocabulary::caps::AnimationOps;
            b.set_animated_color(n, prop, value);
        });
    }
}

pub(crate) static TERM_VIEW_OPS: TermViewOps = TermViewOps;
pub(crate) static TERM_TEXT_OPS: TermTextOps = TermTextOps;

pub(crate) fn make_view_handle(node: &TermNode) -> ViewHandle {
    ViewHandle::new(Rc::new(*node) as Rc<dyn Any>, &TERM_VIEW_OPS)
}

pub(crate) fn make_text_handle(node: &TermNode) -> TextHandle {
    TextHandle::new(Rc::new(*node) as Rc<dyn Any>, &TERM_TEXT_OPS)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn frame_of(node: &dyn Any) -> Option<ViewportRect> {
    let n = node.downcast_ref::<TermNode>()?;
    with_backend(|b| {
        let data = b.nodes.get(&n.id)?;
        let f = b.layout.frame_of(data.layout);
        Some(ViewportRect {
            x: f.x,
            y: f.y,
            width: f.width,
            height: f.height,
        })
    })
    .flatten()
}

fn with_backend<R>(f: impl FnOnce(&mut crate::TerminalBackend) -> R) -> Option<R> {
    let weak = GLOBAL_BACKEND.with(|s| s.borrow().clone())?;
    let rc = weak.upgrade()?;
    let mut b = rc.try_borrow_mut().ok()?;
    Some(f(&mut b))
}

/// A scroll view's handle: `scroll_to` moves its offset (layout px,
/// clamped), as `ScrollOps::set_node_scroll` does. A write that finds the
/// backend busy finishes on a microtask.
pub(crate) fn make_scroll_view_handle(node: &TermNode) -> runtime_shared::primitives::scroll_view::ScrollViewHandle {
    runtime_shared::primitives::scroll_view::ScrollViewHandle::new(Rc::new(node.clone()), &TERM_SCROLL_VIEW_OPS)
}

struct TermScrollViewOps;

static TERM_SCROLL_VIEW_OPS: TermScrollViewOps = TermScrollViewOps;

impl runtime_shared::primitives::scroll_view::ScrollViewOps for TermScrollViewOps {
    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {
        let Some(n) = node.downcast_ref::<TermNode>() else { return };
        let id = n.id;
        match with_backend(|b| b.set_node_scroll_px(id, x, y)) {
            Some(report) => crate::scroll::report_scroll(report),
            None => runtime_shared::scheduling::schedule_microtask(move || {
                if let Some(report) = with_backend(|b| b.set_node_scroll_px(id, x, y)) {
                    crate::scroll::report_scroll(report);
                }
            }),
        }
    }
}
