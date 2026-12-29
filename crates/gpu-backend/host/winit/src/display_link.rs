//! macOS: the `CADisplayLink` that pulses `raf_loop` and
//! `after_animation_frame` while the window is in front.
//!
//! The link comes from `-[NSView displayLinkWithTarget:selector:]` (macOS
//! 14+) on the window's content view, rather than from a timer at
//! `refresh_rate_millihertz`: it calls back on the display's own vsync (a
//! timer drifts against it, so frames land unevenly), runs at the rate of
//! the display (120 Hz on ProMotion), and follows the view when the window
//! moves to another screen, which `NSScreen`'s link and `CVDisplayLink`
//! would need re-binding for. `CVDisplayLink` also calls back on its own
//! thread and is deprecated. Before macOS 14 the scheduler's worker timer
//! runs at the monitor's refresh rate instead ([`crate::pacing`]).
//!
//! A tick only tells the scheduler's worker a frame began
//! ([`crate::scheduler::display_tick`]). The worker keeps a slow backstop
//! timer for when the link is silent (the view is on no display).
//!
//! The link is paused unless the window is in front AND a `raf_loop` client
//! is alive, so an idle window wakes nothing. Main thread only.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr::NonNull;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{declare_class, msg_send, msg_send_id, mutability, sel, ClassType, DeclaredClass};
use objc2_foundation::MainThreadMarker;

thread_local! {
    static LINK: RefCell<Option<Retained<NSObject>>> = const { RefCell::new(None) };
    static FOREGROUND: Cell<bool> = const { Cell::new(false) };
    static CLIENTS: Cell<bool> = const { Cell::new(false) };
}

extern "C" {
    static NSRunLoopCommonModes: *const AnyObject;
}

declare_class!(
    struct LinkTarget;

    unsafe impl ClassType for LinkTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystWinitDisplayLinkTarget";
    }

    impl DeclaredClass for LinkTarget {
        type Ivars = ();
    }

    unsafe impl LinkTarget {
        #[method(step:)]
        fn step(&self, _link: &NSObject) {
            crate::scheduler::display_tick();
        }
    }
);

/// Make the link for `view`'s display, paused. `false` before macOS 14, off
/// the main thread, or when the view vends none.
pub(crate) fn attach(view: NonNull<c_void>) -> bool {
    let Some(mtm) = MainThreadMarker::new() else {
        return false;
    };
    // SAFETY: the caller passes the live window's content NSView.
    let view: &NSObject = unsafe { view.cast::<NSObject>().as_ref() };
    let responds: bool =
        unsafe { msg_send![view, respondsToSelector: sel!(displayLinkWithTarget:selector:)] };
    if !responds {
        return false;
    }
    let this = mtm.alloc::<LinkTarget>().set_ivars(());
    let target: Retained<LinkTarget> = unsafe { msg_send_id![super(this), init] };
    // The link retains its target.
    let link: Option<Retained<NSObject>> =
        unsafe { msg_send_id![view, displayLinkWithTarget: &*target, selector: sel!(step:)] };
    let Some(link) = link else {
        return false;
    };
    let run_loop: Retained<NSObject> = unsafe { msg_send_id![objc2::class!(NSRunLoop), mainRunLoop] };
    // Common modes: keep ticking through a scroll, drag or menu tracking.
    let _: () = unsafe { msg_send![&*link, addToRunLoop: &*run_loop, forMode: NSRunLoopCommonModes] };
    LINK.with(|slot| *slot.borrow_mut() = Some(link));
    apply();
    true
}

/// The window is focused and not covered (or no longer is).
pub(crate) fn set_foreground(foreground: bool) {
    FOREGROUND.with(|f| f.set(foreground));
    apply();
}

/// Whether any `raf_loop` client is alive. `try_with`: a raf handle may
/// drop during thread teardown.
pub(crate) fn set_clients(clients: bool) {
    if CLIENTS.try_with(|c| c.set(clients)).is_ok() {
        apply();
    }
}

fn apply() {
    let run = FOREGROUND.try_with(Cell::get).unwrap_or(false) && CLIENTS.try_with(Cell::get).unwrap_or(false);
    let _ = LINK.try_with(|slot| {
        if let Some(link) = slot.borrow().as_ref() {
            let _: () = unsafe { msg_send![&**link, setPaused: !run] };
        }
    });
}
