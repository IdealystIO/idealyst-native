//! `ViewHandle::on_layout` on the GPU engine: a subscriber hears its
//! view's size after the frame's layout, again whenever a layout leaves
//! the view at a different size, and never after it unsubscribes — the
//! web's `ResizeObserver` behaviour.
//!
//! Each frame is run with `render_wgpu::lay_out`, the layout step the
//! renderer runs before it draws, so these need no GPU.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

use render_wgpu::newcore::{self, NewCoreApp};
use render_wgpu::{NativeSkin, WgpuBackend};
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::{ColorScheme, Length, Platform, StyleRules, Tokenized};
use runtime_vocabulary::glue::{view, IntoElement, Ref, ViewHandle};
use runtime_world::{signal, Signal};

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

const PAD: f32 = 5.0;

struct Fixture {
    app: NewCoreApp,
    backend: Rc<RefCell<WgpuBackend>>,
    view: Ref<ViewHandle>,
    /// What the `on_layout` body wrote, committed only by a flush.
    width: Signal<f32>,
}

/// A view half the viewport tall and as wide as it, padded `PAD` all
/// round, bound to a `Ref<ViewHandle>`.
fn fixture() -> Fixture {
    install_scheduler(Box::new(TestScheduler));
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
    let backend = host.backend().clone();
    let r: Ref<ViewHandle> = Ref::new();
    let slot: Rc<Cell<Option<Signal<f32>>>> = Rc::default();
    let app = {
        let slot = slot.clone();
        newcore::start(backend.clone(), |_| {}, move || {
            slot.set(Some(signal(0.0)));
            view(vec![])
                .bind(r)
                .with_style(StyleRules {
                    width: pct(100.0),
                    height: pct(50.0),
                    padding_top: px(PAD),
                    padding_right: px(PAD),
                    padding_bottom: px(PAD),
                    padding_left: px(PAD),
                    ..Default::default()
                })
                .into_element()
        })
    };
    drain();
    Fixture { app, backend, view: r, width: slot.get().expect("build ran") }
}

impl Fixture {
    /// One frame's layout at `w`×`h`, then the microtasks it scheduled —
    /// and nothing else: no explicit world flush, so a signal the
    /// callback wrote commits only if the layout pass scheduled one.
    fn frame(&self, w: f32, h: f32) {
        render_wgpu::lay_out(&self.backend, [w, h]);
        drain();
    }
}

/// #2980: `on_layout` never fired on the GPU host (the backend had no
/// `subscribe_layout`, so the trait's no-op ran): not at mount, not on a
/// resize. It reports the content box after the first layout, again on a
/// resize, not when nothing changed, and not after the subscription drops;
/// what the callback writes commits without any other event.
#[test]
fn regression_gpu_on_layout_never_fired() {
    let f = fixture();
    let seen: Rc<RefCell<Vec<(f32, f32)>>> = Rc::default();
    let sub = {
        let seen = seen.clone();
        let width = f.width;
        f.view.with(|h| {
            h.on_layout(move |w, h| {
                seen.borrow_mut().push((w, h));
                width.set(w);
            })
        })
    }
    .expect("the ref is filled at mount");

    f.frame(200.0, 100.0);
    assert_eq!(*seen.borrow(), vec![(200.0 - 2.0 * PAD, 50.0 - 2.0 * PAD)], "reported after the first layout");
    assert_eq!(f.width.peek(), 200.0 - 2.0 * PAD, "the write committed with no other event");

    f.frame(200.0, 100.0);
    assert_eq!(seen.borrow().len(), 1, "an unchanged size is not reported again");

    f.frame(300.0, 100.0);
    assert_eq!(seen.borrow().last(), Some(&(300.0 - 2.0 * PAD, 50.0 - 2.0 * PAD)), "a resize is reported");
    assert_eq!(f.width.peek(), 300.0 - 2.0 * PAD);

    drop(sub);
    f.frame(400.0, 100.0);
    assert_eq!(seen.borrow().len(), 2, "a dropped subscription hears nothing");
    drop(f.app);
}
