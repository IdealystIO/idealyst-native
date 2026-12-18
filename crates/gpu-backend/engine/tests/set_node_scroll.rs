//! `ScrollOps::set_node_scroll` on the GPU engine: a navigator restoring a
//! screen's scroll offset. The caller holds the backend mutably, so the
//! scroll view's `on_scroll` (author code, which may read the backend)
//! hears the move on the next microtask, as a browser fires `scroll` after
//! a `scrollTop` write.
//!
//! Its own test binary: a scheduler that queues microtasks, as every real
//! host's does (host-mock's runs them inline, which would hide the
//! deferral).

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use render_wgpu::{NativeSkin, WgpuNode};
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, Length, Platform, ScrollAxis, StyleRules, Tokenized};
use runtime_vocabulary::caps::ScrollOps;
use runtime_vocabulary::{scroll_view, view};

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> = RefCell::new(VecDeque::new());
}

struct QueueingScheduler;
struct InertHandle;
impl ScheduleHandle for InertHandle {
    fn cancel(&mut self) {}
}
// SAFETY: zero-sized; all state is thread-local.
unsafe impl Send for QueueingScheduler {}
unsafe impl Sync for QueueingScheduler {}

impl Scheduler for QueueingScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        MICROTASKS.with(|q| q.borrow_mut().push_back(f));
    }
    fn after_animation_frame(&self, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn after_ms(&self, _ms: i32, _f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn raf_loop(&self, _f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        Box::new(InertHandle)
    }
    fn drain_buffered_microtasks(&self) {
        while let Some(f) = MICROTASKS.with(|q| q.borrow_mut().pop_front()) {
            f();
        }
    }
}

fn drain() {
    runtime_shared::scheduling::drain_buffered_microtasks();
}

fn sized(w: f32, h: f32) -> StyleRules {
    let px = |v| Some(Tokenized::Literal(Length::Px(v)));
    StyleRules { width: px(w), height: px(h), ..Default::default() }
}

/// The offset is set at once, clamped to the range on the axis the view
/// scrolls; `on_scroll` hears it after the caller's borrow ends (it reads
/// the backend here, which would panic under the borrow), and only when the
/// offset moved. A view that doesn't scroll ignores it, as on the DOM.
#[test]
fn set_node_scroll_moves_a_gpu_scroll_view_and_reports_it_after_the_borrow() {
    install_scheduler(Box::new(QueueingScheduler));
    let mut host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    host.set_viewport(200.0, 120.0);
    let backend = host.backend().clone();
    let heard = Rc::new(RefCell::new(Vec::new()));
    let (h, b) = (heard.clone(), backend.clone());
    let _app = render_wgpu::newcore::start(backend.clone(), |_| {}, move || {
        let (h, b) = (h.clone(), b.clone());
        view()
            .child(
                scroll_view()
                    .axis(ScrollAxis::Vertical)
                    .on_scroll(move |x, y| {
                        // Author code that reads the backend, as a reactive
                        // re-style does.
                        let _ = b.borrow().root();
                        h.borrow_mut().push((x, y));
                    })
                    .style(sized(100.0, 100.0))
                    .child(view().style(sized(100.0, 300.0)).build())
                    .build(),
            )
            .build()
    });
    drain();
    render_wgpu::lay_out(&backend, [200.0, 120.0]);
    let root: WgpuNode = backend.borrow().root().expect("mounted");
    let sv = root.borrow().children[0].clone();

    backend.borrow_mut().set_node_scroll(&sv, 30.0, 120.0);
    assert_eq!(backend.borrow().node_scroll(&sv), (0.0, 120.0), "vertical only");
    assert!(heard.borrow().is_empty(), "not under the caller's borrow");
    drain();
    assert_eq!(*heard.borrow(), [(0.0, 120.0)]);

    backend.borrow_mut().set_node_scroll(&sv, 0.0, 999.0);
    assert_eq!(backend.borrow().node_scroll(&sv), (0.0, 200.0), "clamped to the range");
    drain();
    backend.borrow_mut().set_node_scroll(&sv, 0.0, 200.0);
    drain();
    assert_eq!(*heard.borrow(), [(0.0, 120.0), (0.0, 200.0)], "no report when it didn't move");

    backend.borrow_mut().set_node_scroll(&root, 0.0, 50.0);
    assert_eq!(backend.borrow().node_scroll(&root), (0.0, 0.0), "a view doesn't scroll");
}
