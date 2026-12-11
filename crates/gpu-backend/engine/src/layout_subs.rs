//! `ViewHandle::on_layout` on the GPU engine (`ViewOps::subscribe_layout`),
//! the analog of the web backend's `ResizeObserver`.
//!
//! The size reported is the view's content box (inside its border and
//! padding), as the web reports a `ResizeObserver` entry's `contentRect`.
//!
//! A subscription holds its view weakly. [`fire`] runs at the end of every
//! frame's layout ([`crate::renderer::lay_out`], after the virtualizers
//! have settled) and calls each callback whose view's laid-out size
//! differs from the size it last reported — the first layout after
//! subscribing always reports, as a `ResizeObserver` reports on
//! `observe`. Then it fires the post-dispatch hook, because an
//! `on_layout` body writes signals (`width.set(w)`) and the kernel only
//! stages writes until the flush driver commits them; the layout pass is
//! not an event dispatch that would flush on its own. The flush is a
//! scheduled microtask, so the restyle it commits lands on the next frame.
//!
//! Thread-local rather than a backend field so subscribing never needs the
//! backend borrow: authors subscribe from effects and frame callbacks that
//! may run while the backend is borrowed.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use runtime_shared::LayoutSubscription;

use crate::backend_impl::WgpuBackend;
use crate::node::{NodeData, WgpuNode};

type LayoutCallback = Rc<dyn Fn(f32, f32)>;

struct Sub {
    id: u64,
    node: Weak<RefCell<NodeData>>,
    callback: LayoutCallback,
    /// The size last reported; `None` until the first report.
    reported: Option<(f32, f32)>,
}

thread_local! {
    static SUBS: RefCell<Vec<Sub>> = const { RefCell::new(Vec::new()) };
    static NEXT_ID: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Register `callback` for `node`. Dropping the returned subscription
/// removes it.
pub(crate) fn subscribe(node: &WgpuNode, callback: Box<dyn Fn(f32, f32)>) -> LayoutSubscription {
    let id = NEXT_ID.with(|n| {
        let id = n.get();
        n.set(id + 1);
        id
    });
    SUBS.with(|s| {
        s.borrow_mut().push(Sub { id, node: Rc::downgrade(node), callback: Rc::from(callback), reported: None })
    });
    crate::scheduler::request_redraw();
    LayoutSubscription::new(move || {
        // `try_with`: a subscription dropped during thread teardown finds
        // the registry already gone, and has nothing left to remove.
        let _ = SUBS.try_with(|s| s.borrow_mut().retain(|sub| sub.id != id));
    })
}

/// Report every subscribed view whose size changed in this frame's layout,
/// with the backend unborrowed (the callbacks are author code), then
/// schedule the flush that commits what they wrote (module docs).
pub(crate) fn fire(rc: &Rc<RefCell<WgpuBackend>>) {
    let due: Vec<(LayoutCallback, f32, f32)> = {
        let b = rc.borrow();
        SUBS.with(|s| {
            let mut subs = s.borrow_mut();
            subs.retain(|sub| sub.node.strong_count() > 0);
            subs.iter_mut()
                .filter_map(|sub| {
                    let node = sub.node.upgrade()?;
                    let layout = node.borrow().layout;
                    // A view released from the tree (its handle can
                    // outlive it) has no layout left to report.
                    if b.layout.is_dropped(layout) {
                        return None;
                    }
                    // The content box, as a `ResizeObserver`'s
                    // `contentRect` on web (the reference backend).
                    let f = b.layout.content_box_of(layout);
                    let size = (f.width, f.height);
                    let changed = sub.reported.is_none_or(|(w, h)| {
                        (w - size.0).abs() >= SIZE_EPSILON || (h - size.1).abs() >= SIZE_EPSILON
                    });
                    changed.then(|| {
                        sub.reported = Some(size);
                        (sub.callback.clone(), size.0, size.1)
                    })
                })
                .collect()
        })
    };
    if due.is_empty() {
        return;
    }
    for (callback, w, h) in due {
        callback(w, h);
    }
    crate::dispatch_hook::fire_dispatch_hook();
}

/// A size change smaller than this is layout rounding, not a resize.
const SIZE_EPSILON: f32 = 0.01;
