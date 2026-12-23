//! `on_end_reached` for scroll views and virtualizers
//! (`ScrollOps::observe_scroll_end`).
//!
//! Sampled once per frame after layout rather than per scroll event, so
//! content that grows or shrinks under a still reader counts the same as
//! the reader moving. `EndReach` holds the edge-trigger and re-arm rules
//! every backend shares.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use runtime_shared::primitives::scroll_view::EndReach;

use crate::backend_impl::WgpuBackend;
use crate::node::{NodeData, NodeKind, WgpuNode};

pub(crate) struct EndWatcher {
    scroller: Weak<RefCell<NodeData>>,
    horizontal: bool,
    reach: EndReach,
    on_end: Rc<dyn Fn()>,
}

pub(crate) fn observe(
    b: &mut WgpuBackend,
    scroller: &WgpuNode,
    horizontal: bool,
    threshold: f32,
    on_end: Rc<dyn Fn()>,
) {
    b.scroll_end_watchers.push(EndWatcher {
        scroller: Rc::downgrade(scroller),
        horizontal,
        reach: EndReach::new(threshold),
        on_end,
    });
}

/// A live `end_reached_threshold`, read at the next sample.
pub(crate) fn set_threshold(b: &mut WgpuBackend, scroller: &WgpuNode, px: f32) {
    for watcher in &mut b.scroll_end_watchers {
        if watcher.scroller.upgrade().is_some_and(|n| Rc::ptr_eq(&n, scroller)) {
            watcher.reach.set_threshold(px);
        }
    }
}

/// Sample every watched scroller against this frame's layout, then call
/// the arrivals with the backend unborrowed (they are author code).
pub(crate) fn sample(rc: &Rc<RefCell<WgpuBackend>>) {
    let mut fire = Vec::new();
    {
        let b = &mut *rc.borrow_mut();
        let layout = &b.layout;
        b.scroll_end_watchers.retain_mut(|w| {
            let Some(node) = w.scroller.upgrade() else { return false };
            let n = node.borrow();
            // A callback can retain the scroller after subtree release.
            // A merely detached screen still owns its layout and can return.
            if layout.is_dropped(n.layout) {
                return false;
            }
            let NodeKind::ScrollView { offset_x, offset_y, .. } = &n.kind else { return false };
            let frame = layout.frame_of(n.layout);
            let extent = layout.scroll_content_extent(n.layout);
            let (offset, viewport, content) = if w.horizontal {
                (*offset_x, frame.width, extent.0)
            } else {
                (*offset_y, frame.height, extent.1)
            };
            if w.reach.update(offset, viewport, content) {
                fire.push(w.on_end.clone());
            }
            true
        });
    }
    for f in fire {
        f();
    }
}
