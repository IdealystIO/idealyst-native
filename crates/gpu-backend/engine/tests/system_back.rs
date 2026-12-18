//! System Back on the GPU engine: the shell's switch
//! (`Host::set_system_back_hook`) is told whether any back handler is
//! registered, and a Back the shell receives
//! (`newcore::dispatch_system_back`) reaches the handlers inside the
//! mounted world and commits on the flush it schedules.
//!
//! The Android GPU shell (`host-android-gpu`) wires the hook to the Android
//! backend's `SystemBack` and its `RustSystemBack.nativeDispatch` to
//! `dispatch_system_back`; that JNI half needs a device, so these cover the
//! engine half every shell shares, and `backend-android-mobile`'s
//! `system_back_route` tests cover the routing of the export.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use render_wgpu::newcore;
use render_wgpu::NativeSkin;
use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use runtime_shared::system_back::{self, BackOutcome};
use runtime_shared::{ColorScheme, Platform};
use runtime_vocabulary::glue::{on_back, view, IntoElement};
use runtime_world::{effect, signal};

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

/// The Android GPU shell never routed Back: the engine took the default
/// `set_system_back_wanted` (a no-op), so the shell was never told a
/// handler wanted Back, the hardware Back closed the app even with stack
/// history, and `on_back` never ran. The engine now forwards the switch to
/// the shell's hook and offers the shell's Back to the handlers in the
/// mounted world, committing what they staged.
#[test]
fn regression_android_gpu_back_never_reached_on_back() {
    install_scheduler(Box::new(TestScheduler));
    system_back::reset_for_tests();
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::Android)), ColorScheme::Light);
    let wanted: Rc<RefCell<Vec<bool>>> = Rc::default();
    {
        let wanted = wanted.clone();
        host.set_system_back_hook(move |w| wanted.borrow_mut().push(w));
    }
    let backend = host.backend().clone();
    let seen: Rc<RefCell<Vec<u32>>> = Rc::default();
    let app = {
        let seen = seen.clone();
        newcore::start(backend, |_| {}, move || {
            let backs = signal(0u32);
            effect(move || seen.borrow_mut().push(backs.get()));
            on_back(move || {
                // A pop rebuilding the revealed screen creates reactive
                // state, which needs the mounted world.
                let _fresh = signal(());
                backs.set(backs.peek() + 1);
                BackOutcome::Consume
            });
            view(vec![]).into_element()
        })
    };
    drain();
    assert_eq!(wanted.borrow().last(), Some(&true), "the shell is told a handler wants Back");

    assert!(newcore::dispatch_system_back(), "the handler consumed it: the app stays");
    assert_eq!(*seen.borrow(), vec![0], "staged, not yet committed");
    drain();
    assert_eq!(*seen.borrow(), vec![0, 1], "committed on the flush the dispatch queued");

    app.stop();
    drain();
}

/// With no handler, and with one that declines, the shell gets `false`
/// and performs the platform default; the switch goes off when the last
/// handler goes, so the shell stops intercepting Back.
#[test]
fn back_with_no_taker_is_the_platform_default_and_the_switch_goes_off() {
    install_scheduler(Box::new(TestScheduler));
    system_back::reset_for_tests();
    let host = render_wgpu::Host::new(Rc::new(NativeSkin::new(Platform::Android)), ColorScheme::Light);
    let wanted: Rc<RefCell<Vec<bool>>> = Rc::default();
    {
        let wanted = wanted.clone();
        host.set_system_back_hook(move |w| wanted.borrow_mut().push(w));
    }
    let app = newcore::start(host.backend().clone(), |_| {}, || view(vec![]).into_element());
    drain();
    assert!(!wanted.borrow().contains(&true), "nobody asked: the shell leaves Back alone");
    assert!(!newcore::dispatch_system_back());

    let guard = system_back::add_handler(|| BackOutcome::Default);
    drain();
    assert_eq!(wanted.borrow().last(), Some(&true));
    assert!(!newcore::dispatch_system_back(), "declined: the platform default");

    drop(guard);
    drain();
    assert_eq!(wanted.borrow().last(), Some(&false), "the last handler went: switch off");

    app.stop();
    drain();
}
