//! Icon and link refs on the GPU engine: an `IconHandle` sets and animates
//! the icon's stroke reveal, and a `LinkHandle` activates the link, as a
//! press on it does.
//!
//! No GPU needed: the handles act on the backend's nodes.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use render_wgpu::{Host, NativeSkin, NodeKind, WgpuNode};
use runtime_shared::primitives::icon::IconHandle;
use runtime_shared::primitives::link::LinkHandle;
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, Easing, Platform};
use runtime_vocabulary::builders::{icon, link};
use runtime_vocabulary::glue::{view, IntoElement};

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> = RefCell::new(VecDeque::new());
}

struct TestScheduler;
struct InertHandle;
impl ScheduleHandle for InertHandle {
    fn cancel(&mut self) {}
}
// SAFETY: zero-sized; all state is thread-local.
unsafe impl Send for TestScheduler {}
unsafe impl Sync for TestScheduler {}

impl Scheduler for TestScheduler {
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

const LINE: runtime_shared::IconData = runtime_shared::IconData {
    view_box: (24, 24),
    paths: &["M4 12h16"],
    fill_rule: runtime_shared::FillRule::NonZero,
    filled: false,
};

fn find(node: &WgpuNode, want: &dyn Fn(&NodeKind) -> bool) -> Option<WgpuNode> {
    if want(&node.borrow().kind) {
        return Some(node.clone());
    }
    node.borrow().children.iter().find_map(|c| find(c, want))
}

fn stroke_of(host: &Host) -> f32 {
    let root = host.backend().borrow().root().expect("mounted");
    let icon = find(&root, &|k| matches!(k, NodeKind::Icon { .. })).expect("an icon");
    let data = icon.borrow();
    match &data.kind {
        NodeKind::Icon { stroke_progress, .. } => stroke_progress.get(),
        _ => unreachable!(),
    }
}

/// `make_icon_handle` and `make_link_handle` were the traits' inert
/// handles on the GPU engine: `set_stroke_progress` / `replay` did nothing
/// to the icon, and `activate` never navigated.
#[test]
fn regression_gpu_icon_and_link_refs_were_inert() {
    install_scheduler(Box::new(TestScheduler));
    let host = Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let icon_ref: Rc<RefCell<Option<IconHandle>>> = Rc::default();
    let link_ref: Rc<RefCell<Option<LinkHandle>>> = Rc::default();
    let activated = Rc::new(Cell::new(0u32));
    let _app = {
        let (icon_ref, link_ref, activated) = (icon_ref.clone(), link_ref.clone(), activated.clone());
        render_wgpu::newcore::start(host.backend().clone(), |_| {}, move || {
            let (icon_ref, link_ref, activated) = (icon_ref.clone(), link_ref.clone(), activated.clone());
            let glyph = icon().data(LINE).on_handle(move |h| *icon_ref.borrow_mut() = Some(h)).build();
            let nav = link()
                .url("/settings")
                .on_activate(move || activated.set(activated.get() + 1))
                .on_handle(move |h| *link_ref.borrow_mut() = Some(h))
                .build();
            view(vec![glyph, nav]).into_element()
        })
    };
    runtime_shared::scheduling::drain_buffered_microtasks();
    assert_eq!(stroke_of(&host), 1.0, "an icon starts fully drawn");

    let icon_handle = icon_ref.borrow().clone().expect("icon handle filled");
    icon_handle.set_stroke_progress(0.25);
    assert_eq!(stroke_of(&host), 0.25, "set_stroke_progress reaches the icon");
    icon_handle.replay(0.0, 1.0, 300, Easing::Linear);
    assert_eq!(stroke_of(&host), 0.0, "replay starts the reveal from `from`");

    let link_handle = link_ref.borrow().clone().expect("link handle filled");
    link_handle.activate();
    runtime_shared::scheduling::drain_buffered_microtasks();
    assert_eq!(activated.get(), 1, "activate runs the link's navigation");
}
