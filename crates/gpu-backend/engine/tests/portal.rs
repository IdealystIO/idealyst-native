//! Portals on the GPU engine, laid out with `render_wgpu::lay_out` (the
//! renderer's layout step), so these need no GPU.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use render_wgpu::newcore::{self, NewCoreApp};
use render_wgpu::{NativeSkin, WgpuBackend, WgpuNode};
use runtime_shared::primitives::portal::{PortalTarget, ViewportPlacement};
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, Length, Platform, StyleRules, Tokenized};
use runtime_vocabulary::caps::IntrospectionOps;
use runtime_vocabulary::glue::{view, IntoElement, Ref, ViewHandle};
use runtime_vocabulary::portal;

thread_local! {
    static MICROTASKS: RefCell<VecDeque<Box<dyn FnOnce() + 'static>>> =
        RefCell::new(VecDeque::new());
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

fn drain() {
    runtime_shared::scheduling::drain_buffered_microtasks();
}

fn px(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Px(v)))
}

fn pct(v: f32) -> Option<Tokenized<Length>> {
    Some(Tokenized::Literal(Length::Percent(v)))
}

const VIEWPORT: [f32; 2] = [200.0, 100.0];
const CONTENT: (f32, f32) = (40.0, 20.0);

/// A full-viewport page holding a portal at `target` whose one child is a
/// `CONTENT`-sized view bound to the returned ref.
fn mount(target: PortalTarget) -> (NewCoreApp, Rc<RefCell<WgpuBackend>>, Ref<ViewHandle>) {
    install_scheduler(Box::new(TestScheduler));
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let backend = host.backend().clone();
    let content: Ref<ViewHandle> = Ref::new();
    let app = newcore::start(backend.clone(), |_| {}, move || {
        let inner = view(vec![])
            .bind(content)
            .with_style(StyleRules { width: px(CONTENT.0), height: px(CONTENT.1), ..Default::default() })
            .into_element();
        view(vec![portal(target).child(inner).build()])
            .with_style(StyleRules { width: pct(100.0), height: pct(100.0), ..Default::default() })
            .into_element()
    });
    drain();
    render_wgpu::lay_out(&backend, VIEWPORT);
    drain();
    (app, backend, content)
}

fn frame_of(backend: &Rc<RefCell<WgpuBackend>>, r: &Ref<ViewHandle>) -> (f32, f32, f32, f32) {
    let node = r
        .with(|h| h.as_any().downcast_ref::<WgpuNode>().cloned())
        .flatten()
        .expect("the content view mounted");
    let f = backend.borrow().absolute_frame(&node).expect("laid out");
    (f.x, f.y, f.width, f.height)
}

/// `PortalTarget::Named` hit `unimplemented!` in the engine's
/// `create_portal`, so mounting one panicked and took the app down. Named
/// slots have no registry on any backend; the engine now mounts one as a
/// centered viewport portal, as Android does, at the same frame a
/// `Viewport(Center)` portal gets.
#[test]
fn regression_named_portal_target_panicked() {
    let (app, backend, content) = mount(PortalTarget::Named("slot"));
    let named = frame_of(&backend, &content);
    let expected = ((VIEWPORT[0] - CONTENT.0) / 2.0, (VIEWPORT[1] - CONTENT.1) / 2.0, CONTENT.0, CONTENT.1);
    assert_eq!(named, expected, "centered over the viewport");
    app.stop();

    let (app, backend, content) = mount(PortalTarget::Viewport(ViewportPlacement::Center));
    assert_eq!(frame_of(&backend, &content), named, "the same frame as a centered viewport portal");
    app.stop();
}
