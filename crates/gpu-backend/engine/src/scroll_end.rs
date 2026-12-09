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

/// Sample every watched scroller against this frame's layout, then call
/// the arrivals with the backend unborrowed (they are author code).
pub(crate) fn sample(rc: &Rc<RefCell<WgpuBackend>>) {
    let fire: Vec<Rc<dyn Fn()>> = {
        let b = &mut *rc.borrow_mut();
        b.scroll_end_watchers.retain(|w| w.scroller.strong_count() > 0);
        let layout = &b.layout;
        b.scroll_end_watchers
            .iter_mut()
            .filter_map(|w| {
                let node = w.scroller.upgrade()?;
                let n = node.borrow();
                let NodeKind::ScrollView { offset_x, offset_y, .. } = &n.kind else { return None };
                let frame = layout.frame_of(n.layout);
                let extent = layout.scroll_content_extent(n.layout);
                let (offset, viewport, content) = if w.horizontal {
                    (*offset_x, frame.width, extent.0)
                } else {
                    (*offset_y, frame.height, extent.1)
                };
                w.reach.update(offset, viewport, content).then(|| w.on_end.clone())
            })
            .collect()
    };
    for f in fire {
        f();
    }
}
