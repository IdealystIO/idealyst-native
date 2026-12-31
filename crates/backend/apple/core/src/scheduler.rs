//! Apple scheduler: NSTimer for `after_ms`, DispatchQueue.main.async
//! for microtasks, and a display-synced animation clock for `raf_loop` /
//! `after_animation_frame`.
//!
//! Pure Foundation at link time — works the same on iOS, tvOS, and macOS. The
//! UIKit-flavored leaf crates and the AppKit-flavored macOS backend
//! both consume this through [`install_scheduler`].
//!
//! The animation clock, per platform:
//!
//! - **iOS/tvOS**: one `CADisplayLink` (`+[CADisplayLink
//!   displayLinkWithTarget:selector:]`) per `raf_loop`, in common run-loop
//!   modes. `after_animation_frame` is a 1/60 s timer.
//! - **macOS 14+**: one shared `CADisplayLink` vended by the backend's host
//!   root view (`-[NSView displayLinkWithTarget:selector:]`, handed over via
//!   [`set_frame_clock_view`]), in common run-loop modes, fanned out to every
//!   `raf_loop` and `after_animation_frame` subscriber by
//!   [`frame_clock`](crate::frame_clock). The view-vended link follows the
//!   window between screens, so ticks match each display's refresh (120 Hz on
//!   ProMotion). A common-mode NSTimer backstop runs beside it and ticks only
//!   while the link is silent (the view is on no display: a window never shown
//!   or minimized). Both are paused/invalidated when nothing is subscribed.
//! - **macOS 11–13** (no `displayLinkWithTarget:` on NSView), or no host root
//!   view registered: the same shared clock driven by the NSTimer alone, at the
//!   screen's `maximumFramesPerSecond` (60 when unknown).
//!
//! `runtime_shared::scheduling` falls back to synchronous execution
//! on native when no scheduler is installed — fine for
//! `schedule_microtask` (immediate dispatch is correct semantics on
//! single-threaded native), but **wrong for `after_ms`** since
//! firing-now defeats the delay. The long-press touch recognizer is
//! the first thing to trip over this; presence animations and any
//! other timer-driven feature follow.
//!
//! Hosts call [`install_scheduler`] once at startup, before the
//! first `runtime_shared::render(...)`.

use std::cell::RefCell;
use std::rc::Rc;

use block2::{Block, RcBlock, StackBlock};
use runtime_shared::scheduling::{install_scheduler as install, ScheduleHandle, Scheduler};
use objc2::{msg_send, msg_send_id};
use objc2::rc::Retained;
use objc2_foundation::{NSObject, NSString};

/// CADisplayLink target for the iOS/tvOS `raf_loop` — a vsync-driven animation
/// tick. Unlike an NSTimer (even one in common modes) it keeps firing reliably
/// while a finger tracks a `UIScrollView` (`UITrackingRunLoopMode`); the run
/// loop services the display-synced source promptly during tracking but starves
/// a wall-clock timer. macOS uses one shared view-vended link instead (see
/// `mac_frame_clock`), since there the link comes from a view, not the class.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
mod raf_link {
    use std::cell::RefCell;
    use std::rc::Rc;

    use objc2::rc::Retained;
    use objc2::runtime::NSObject;
    use objc2::{declare_class, msg_send_id, mutability, ClassType, DeclaredClass};
    use objc2_foundation::MainThreadMarker;

    pub(super) struct RafTargetIvars {
        state: Rc<RefCell<Box<dyn FnMut() + 'static>>>,
    }

    declare_class!(
        pub(super) struct RafTarget;

        unsafe impl ClassType for RafTarget {
            type Super = NSObject;
            type Mutability = mutability::InteriorMutable;
            const NAME: &'static str = "IdealystRafDisplayLinkTarget";
        }

        impl DeclaredClass for RafTarget {
            type Ivars = RafTargetIvars;
        }

        unsafe impl RafTarget {
            #[method(tick:)]
            fn tick(&self, _sender: &NSObject) {
                // Count this animation frame for the frame-pacing trace (debug).
                #[cfg(debug_assertions)]
                crate::perf_trace::on_raf_tick();
                crate::crash::abort_on_panic("CADisplayLink raf tick", || {
                    (self.ivars().state.borrow_mut())();
                });
            }
        }
    );

    impl RafTarget {
        pub(super) fn new(
            mtm: MainThreadMarker,
            state: Rc<RefCell<Box<dyn FnMut() + 'static>>>,
        ) -> Retained<Self> {
            let this = mtm.alloc::<Self>();
            let this = this.set_ivars(RafTargetIvars { state });
            unsafe { msg_send_id![super(this), init] }
        }
    }
}

thread_local! {
    /// Initial-mount microtask buffer. `None` normally (microtasks dispatch
    /// via `dispatch_async(main_queue)`, i.e. the *next* run-loop turn — which
    /// is AFTER the first paint). While a host has opened a mount-buffering
    /// window, microtasks queue here instead and are drained SYNCHRONOUSLY by
    /// [`Scheduler::drain_buffered_microtasks`] (called from `runtime_shared::mount`
    /// before `finish`), so navigator-SDK deferred chrome (the drawer header /
    /// sidebar, built via `schedule_microtask` to escape the `init` backend
    /// borrow) lands in the FIRST layout instead of popping in a turn later.
    /// Mirrors the web backend's hydration buffer — web doesn't flicker because
    /// JS microtasks drain before the browser's first paint; this gives the
    /// Apple hosts the same pre-paint drain. Set by [`begin_mount_buffering`],
    /// cleared by [`end_mount_buffering`].
    static MOUNT_BUFFER: RefCell<Option<std::collections::VecDeque<Box<dyn FnOnce() + 'static>>>> =
        const { RefCell::new(None) };
}

/// Open a mount-buffering window: microtasks scheduled until
/// [`end_mount_buffering`] queue in [`MOUNT_BUFFER`] instead of dispatching to
/// the next run-loop turn. The host calls this immediately before
/// `runtime_shared::mount(...)` so the build's deferred chrome can be drained
/// before the first paint. Idempotent (a second call keeps the existing queue).
pub fn begin_mount_buffering() {
    MOUNT_BUFFER.with(|b| {
        let mut b = b.borrow_mut();
        if b.is_none() {
            *b = Some(std::collections::VecDeque::new());
        }
    });
}

/// Close the mount-buffering window. Any still-buffered tasks (there shouldn't
/// be — `mount` drains before this runs) are dispatched normally so nothing is
/// lost. After this, microtasks dispatch via `dispatch_async` as usual.
pub fn end_mount_buffering() {
    let leftover = MOUNT_BUFFER.with(|b| b.borrow_mut().take());
    if let Some(q) = leftover {
        for f in q {
            dispatch_main_async(f);
        }
    }
}

/// Register this scheduler with `runtime-core`. Idempotent — first
/// install wins. Safe to call from any Apple host (iOS / tvOS / macOS).
pub fn install_scheduler() {
    // First, so a panic anywhere after boot reaches the unified log instead
    // of a stderr nobody captures on a device. First-install wins.
    crate::crash::install_panic_hook();
    install(Box::new(AppleScheduler));
    // Wire `runtime_shared::debug_log` through NSLog so author-side
    // diagnostic instrumentation (e.g. in the welcome example's
    // raf_loop) surfaces in `xcrun simctl spawn booted log show`.
    // First-install wins; subsequent calls no-op.
    runtime_shared::scheduling::install_debug_log(Box::new(|msg| {
        crate::log::apple_log(msg);
    }));
    // Route the author-facing logger (`runtime_shared::log` / `log_info!`)
    // through NSLog too, so app logs surface in the Xcode/Console.app
    // unified log rather than only stderr. First-install wins.
    crate::log::install_logger();
    // Install the cooperative main-thread async executor alongside the
    // scheduler. Without it, `runtime_shared::driver::spawn_detached` falls back
    // to `pollster::block_on` ON THE MAIN THREAD — fine for short one-shot
    // futures, but a long-running `recv` loop (`use_sse` / `use_socket`)
    // would block the main thread forever and freeze the UI. The executor
    // polls cooperatively on the main queue instead. First-install wins.
    // Gated on `async-driver` (the feature that brings `runtime_shared::driver`
    // into scope); without it there is no `spawn_detached` to host.
    #[cfg(feature = "async-driver")]
    crate::async_executor::install_async_executor();

    // Frame-pacing trace (debug iOS/tvOS/macOS) — a display link that logs
    // dropped frames + raf-tick starvation during gestures/scroll. Stripped
    // from release. Self-silencing (only logs while animating).
    #[cfg(all(any(target_os = "ios", target_os = "tvos", target_os = "macos"), debug_assertions))]
    crate::perf_trace::install();
}

/// macOS: drive the animation clock (`raf_loop`, `after_animation_frame`)
/// from `view`'s display. The backend calls this with its host root view
/// (`MacosBackend::set_host_root`); on macOS 14+ the clock's `CADisplayLink`
/// is vended from it and follows its window between screens. A later call
/// rebinds to the new view. No-op off the main thread (AppKit views are
/// main-thread objects), which leaves that thread's clock on its NSTimer.
#[cfg(target_os = "macos")]
pub fn set_frame_clock_view(view: &NSObject) {
    if !crate::mac_frame_clock::is_main_thread() {
        return;
    }
    // SAFETY: `view` is a live object, so retaining it is sound.
    let Some(view) = (unsafe { Retained::retain(view as *const NSObject as *mut NSObject) }) else {
        return;
    };
    crate::mac_frame_clock::set_owner(view);
}

/// macOS: whether this thread's animation clock has a frame source started
/// (a live `raf_loop` or a pending `after_animation_frame`). `false` means no
/// display-link callback or timer is scheduled. Diagnostic, for tests.
#[cfg(target_os = "macos")]
pub fn frame_clock_is_running() -> bool {
    crate::mac_frame_clock::is_running()
}

/// macOS: whether this thread's animation clock is display-synced (it holds a
/// `CADisplayLink` from the view given to [`set_frame_clock_view`]; macOS
/// 14+). Diagnostic, for tests.
#[cfg(target_os = "macos")]
pub fn frame_clock_has_display_link() -> bool {
    crate::mac_frame_clock::has_display_link()
}

struct AppleScheduler;

// SAFETY: `AppleScheduler` is a unit struct with no fields. The
// `Scheduler: Send + Sync` bound is satisfied trivially because we
// hold no shared state on the struct itself — every per-timer state
// is local to the closure scope. The wrapped closures themselves
// aren't `Send`, but the trait doesn't require them to be — and we
// only ever invoke them from the main thread anyway (NSTimer's
// scheduling targets the main run loop).
unsafe impl Send for AppleScheduler {}
unsafe impl Sync for AppleScheduler {}

impl Scheduler for AppleScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        // During the initial-mount buffering window, queue instead of
        // dispatching so `mount` can drain these synchronously before the first
        // paint (see `MOUNT_BUFFER` / `begin_mount_buffering`). Move `f` into the
        // buffer when buffering, else hand it back to dispatch below.
        let f = MOUNT_BUFFER.with(|b| {
            if let Some(q) = b.borrow_mut().as_mut() {
                q.push_back(f);
                None
            } else {
                Some(f)
            }
        });
        let Some(f) = f else {
            return;
        };
        // `dispatch_async(dispatch_get_main_queue(), block)` — the
        // canonical "run this on the next main-loop iteration"
        // primitive on Apple platforms. Independent of NSRunLoop
        // mode, so it fires reliably even when UIKit is inside a
        // tracking mode (scroll, touch) where default-mode NSTimers
        // are paused. NSTimer with 0 delay was the previous impl;
        // it silently dropped microtasks scheduled during high-
        // frequency layout activity because the runloop never
        // entered the timer's mode. libdispatch sidesteps that.
        dispatch_main_async(f);
    }

    fn after_animation_frame(
        &self,
        f: Box<dyn FnOnce() + 'static>,
    ) -> Box<dyn ScheduleHandle> {
        // macOS: a one-shot on the shared display-synced frame clock, so it
        // lands on the same frame boundary as the `raf_loop` ticks (the clock
        // fires the dispatch hook after the tick).
        #[cfg(target_os = "macos")]
        {
            Box::new(crate::mac_frame_clock::subscribe_once(f))
        }
        // iOS/tvOS: a 1/60 s timer ≈ the next animation frame.
        #[cfg(not(target_os = "macos"))]
        {
            Box::new(after_ms_inner(16, f))
        }
    }

    fn after_ms(
        &self,
        delay_ms: i32,
        f: Box<dyn FnOnce() + 'static>,
    ) -> Box<dyn ScheduleHandle> {
        Box::new(after_ms_inner(delay_ms, f))
    }

    fn raf_loop(&self, f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        // Drives the framework's ANIMATION CLOCK (`animation::clock` →
        // AnimatedValue springs) — cheap per frame (CALayer transform + reactive
        // coalescing), and it MUST keep advancing during a gesture or a
        // drag-to-reorder's springs freeze for the whole drag.
        //
        // Both platforms tick from a **CADisplayLink** in common run-loop modes.
        // A common-mode NSTimer is NOT enough on iOS: measured live, an
        // `addTimer:forMode:CommonModes` 60 Hz timer still collapses to ~3/60
        // fires while a finger tracks a UIScrollView (`UITrackingRunLoopMode`),
        // even though the display link beside it holds a clean 60/60 (see
        // `perf_trace`). The run loop services the display-synced source
        // promptly during tracking but starves the wall-clock timer. On macOS a
        // 60 Hz timer also under-ticks a 120 Hz ProMotion display (12 ticks for
        // a 220 ms tween against ~26 refreshes) and lands unevenly against
        // vsync, which reads as judder.
        //
        // This is the "decouple draw from tick" split: the EXPENSIVE wgpu
        // `draw_frame` (Metal encode + present) runs on a SEPARATE loop — the
        // `RenderLoopDriver` in `backend-ios-core::render_loop` /
        // `backend-macos::render_loop`, kept in DEFAULT mode so it still yields
        // to scroll. Different loops, so this cheap tick doesn't pay that cost.

        // macOS: one shared, view-vended link fanned out to every subscriber
        // (`mac_frame_clock`), which also fires the post-dispatch hook once per
        // frame.
        #[cfg(target_os = "macos")]
        {
            Box::new(crate::mac_frame_clock::subscribe_every(f))
        }

        // iOS/tvOS: one `+[CADisplayLink displayLinkWithTarget:selector:]` per
        // loop.
        #[cfg(any(target_os = "ios", target_os = "tvos"))]
        {
            // Post-dispatch flush hook: rAF-loop iterations run author code
            // (animation ticks that stage writes) — fire the hook after each
            // iteration so the flush driver commits them. No-op unless a boot
            // installed the hook (see `dispatch_hook`).
            let mut inner = f.take_inner();
            let hooked: Box<dyn FnMut() + 'static> = Box::new(move || {
                inner();
                crate::dispatch_hook::fire_dispatch_hook();
            });
            let state: Rc<RefCell<Box<dyn FnMut() + 'static>>> = Rc::new(RefCell::new(hooked));
            // SAFETY: the scheduler (and the animation clock it drives) runs on
            // the main thread — the same assumption the rest of this file makes.
            let mtm = unsafe { objc2_foundation::MainThreadMarker::new_unchecked() };
            let target = raf_link::RafTarget::new(mtm, state.clone());
            let link: Retained<NSObject> = unsafe {
                msg_send_id![
                    objc2::class!(CADisplayLink),
                    displayLinkWithTarget: &*target,
                    selector: objc2::sel!(tick:)
                ]
            };
            extern "C" {
                static NSRunLoopCommonModes: *const NSString;
            }
            let run_loop: Retained<NSObject> =
                unsafe { msg_send_id![objc2::class!(NSRunLoop), mainRunLoop] };
            let common_modes: &NSString = unsafe { &*NSRunLoopCommonModes };
            let _: () =
                unsafe { msg_send![&*link, addToRunLoop: &*run_loop, forMode: common_modes] };
            // The link retains its target. `NsTimerHandle::cancel_inner` calls
            // `invalidate` (CADisplayLink has it, same as NSTimer) on drop, which
            // unschedules the link and releases the target.
            Box::new(NsTimerHandle {
                timer: Some(link),
                _state: AnyState::Raf(state),
            })
        }
    }

    /// Synchronously run every microtask queued in the [`MOUNT_BUFFER`] during a
    /// mount-buffering window. Drains in FIFO order and keeps draining tasks
    /// scheduled BY those tasks (a chrome build's follow-up layout-pass
    /// microtask, a `switch`/`when` first-build), so the whole deferred-build
    /// cascade settles before `mount` calls `finish`. No-op when not buffering.
    fn drain_buffered_microtasks(&self) {
        loop {
            let next = MOUNT_BUFFER.with(|b| {
                b.borrow_mut().as_mut().and_then(|q| q.pop_front())
            });
            match next {
                Some(f) => f(),
                None => break,
            }
        }
    }
}

/// Internal helper trait — works around `Box<dyn FnMut>` not having
/// `take_inner`. We just need a way to move the boxed `FnMut` out
/// of `Box` into `Rc<RefCell<Box>>` for sharing with the StackBlock.
#[cfg(any(target_os = "ios", target_os = "tvos"))]
trait TakeInner {
    type Inner;
    fn take_inner(self) -> Self::Inner;
}
#[cfg(any(target_os = "ios", target_os = "tvos"))]
impl TakeInner for Box<dyn FnMut() + 'static> {
    type Inner = Box<dyn FnMut() + 'static>;
    fn take_inner(self) -> Self::Inner {
        self
    }
}

fn after_ms_inner(delay_ms: i32, f: Box<dyn FnOnce() + 'static>) -> NsTimerHandle {
    // Post-dispatch flush hook: `after_ms` bodies are a primary
    // author-code surface (debounces / delayed writes that set
    // signals) — fire the hook after the body so the flush
    // driver commits the staged writes (see `dispatch_hook`). Wrapped
    // ONCE here so both delivery paths (the 0-delay libdispatch branch
    // and the NSTimer branch below) are covered; iOS/tvOS
    // `after_animation_frame` routes through here too. Cancellation empties the take-once cell
    // BEFORE the wrapper runs, so a cancelled task fires neither the
    // body nor the hook.
    let f: Box<dyn FnOnce() + 'static> = Box::new(move || {
        f();
        crate::dispatch_hook::fire_dispatch_hook();
    });
    // Convert the FnOnce into a take-once cell wrapped in Rc so the
    // ObjC block (which needs Clone) can hold it.
    let cell: Rc<RefCell<Option<Box<dyn FnOnce() + 'static>>>> =
        Rc::new(RefCell::new(Some(f)));
    // Zero-delay path: route through libdispatch instead of an
    // NSTimer at interval 0. `scheduledTimerWith…`
    // at interval 0 is unreliable — the runloop must enter the
    // timer's mode for it to fire (timers pause in UIKit tracking
    // modes), and "next iteration" is a tiny window that
    // high-frequency layout activity (a fresh mount triggering
    // Taffy reflow + Metal encode) can squeeze out. A
    // `session::after_ms` whose deadline already passed collapses
    // to delay_ms=0; if that body silently never fires, the
    // `raf_loop_scoped` it would register never starts and the
    // animation stays frozen.
    //
    // `dispatch_async(main_q, block)` is mode-independent and
    // guaranteed to drain on the next main-thread iteration.
    // Cancellation is honoured via the existing `cell`: if the
    // owning `NsTimerHandle` drops before the block fires, the
    // cell is cleared and the dispatched block becomes a no-op.
    if delay_ms <= 0 {
        let cell_for_dispatch = cell.clone();
        dispatch_main_async(Box::new(move || {
            // Bind through a let so the `RefMut` temporary dies at the
            // semicolon \u{2014} otherwise it lives through the whole
            // if-let body. The closure `g()` regularly drops Rcs whose
            // `NsTimerHandle::Drop` re-borrows this same cell via
            // `cancel_inner`, and the second `borrow_mut` panics
            // ("RefCell already borrowed"). Real crash seen during
            // first-render settle on the iOS website.
            let taken = cell_for_dispatch.borrow_mut().take();
            if let Some(g) = taken {
                g();
            }
        }));
        // No NSTimer to invalidate — cancellation is the cell.take()
        // race resolved by holding `_state` in the returned handle.
        return NsTimerHandle {
            timer: None,
            _state: AnyState::Once(cell),
        };
    }
    let cell_for_block = cell.clone();
    let block = StackBlock::new(move |_t: *const NSObject| {
        // The block is invoked by NSTimer (ObjC); a panic unwinding out of
        // it aborts via `panic_cannot_unwind` with the site lost — this was
        // the kiosk crash in `after_ms_inner`'s block invoke. Name the site,
        // then abort (crash-loud).
        crate::crash::abort_on_panic("NSTimer after_ms block", || {
            // Same `RefMut`-lifetime fix as the libdispatch branch above:
            // bind through a let so the borrow ends before `g()` runs.
            let taken = cell_for_block.borrow_mut().take();
            if let Some(g) = taken {
                g();
            }
        });
    });
    let block = block.copy();
    // `timerWithTimeInterval:` requires a non-negative interval.
    let interval = (delay_ms as f64) / 1000.0;
    // Create the timer UNSCHEDULED, then add it to the main run loop in COMMON
    // modes. `scheduledTimerWithTimeInterval:` (the obvious call) would add it in
    // the default mode only — but UIKit switches the run loop into
    // `UITrackingRunLoopMode` while a finger is tracking a `UIScrollView` (and
    // AppKit into `NSEventTrackingRunLoopMode` during a scroll/drag), so a
    // default-mode timer is PAUSED for the entire touch. That silently broke the
    // long-press drag: holding a card inside a scroll view never fired the commit
    // timer, so only the movement-driven (Immediate) path could start a drag.
    // Common modes keeps it firing during tracking — the same fix the portal /
    // sticky `CADisplayLink`s already use. Benefits every timer-driven feature
    // (presence, debounces, animations) during a scroll, not just the drag.
    extern "C" {
        static NSRunLoopCommonModes: *const NSString;
    }
    let timer: Retained<NSObject> = unsafe {
        msg_send_id![
            objc2::class!(NSTimer),
            timerWithTimeInterval: interval,
            repeats: false,
            block: &*block
        ]
    };
    let run_loop: Retained<NSObject> =
        unsafe { msg_send_id![objc2::class!(NSRunLoop), mainRunLoop] };
    let common_modes: &NSString = unsafe { &*NSRunLoopCommonModes };
    let _: () = unsafe { msg_send![&*run_loop, addTimer: &*timer, forMode: common_modes] };
    NsTimerHandle {
        timer: Some(timer),
        _state: AnyState::Once(cell),
    }
}

/// Handle wrapper. `Drop` and explicit `cancel` both invalidate the
/// NSTimer; the closure's strong ref is held in `_state` so it
/// outlives a fire-then-drop race.
struct NsTimerHandle {
    timer: Option<Retained<NSObject>>,
    _state: AnyState,
}

/// Strong refs kept solely so the closure outlives a fire-then-drop
/// race with the timer's block. The fields are read by `Drop` order
/// — not by name — but rustc can't see that, hence
/// `#[allow(dead_code)]`.
#[allow(dead_code)]
enum AnyState {
    Once(Rc<RefCell<Option<Box<dyn FnOnce() + 'static>>>>),
    Raf(Rc<RefCell<Box<dyn FnMut() + 'static>>>),
}

impl NsTimerHandle {
    fn cancel_inner(&mut self) {
        if let Some(timer) = self.timer.take() {
            let _: () = unsafe { objc2::msg_send![&timer, invalidate] };
        }
        // Clear the FnOnce cell so a libdispatch path (timer=None,
        // delay was 0 — see `after_ms_inner`) becomes a no-op when
        // the dispatched block eventually fires. Without this, the
        // block would run the body *after* the owning reactive scope
        // dropped, leaking a `raf_loop_scoped` whose `on_cleanup`
        // attaches to a dead scope and is never invoked — the
        // NSTimer it installs ticks forever, hits AVs whose listeners
        // have already been unsubscribed, and animations appear
        // frozen after pause/resume. Same idea NSTimer's `invalidate`
        // gives us in the non-zero-delay path; the cell is the
        // libdispatch equivalent.
        if let AnyState::Once(cell) = &self._state {
            cell.borrow_mut().take();
        }
    }
}

impl Drop for NsTimerHandle {
    fn drop(&mut self) {
        self.cancel_inner();
    }
}

impl ScheduleHandle for NsTimerHandle {
    fn cancel(&mut self) {
        self.cancel_inner();
    }
}

// ===========================================================================
// libdispatch FFI for `schedule_microtask`
// ===========================================================================
//
// We can't use NSTimer for microtasks: timers added to the main
// runloop run in `NSDefaultRunLoopMode` (or whichever mode the timer
// is registered in), and UIKit drops to tracking modes (e.g.
// `UITrackingRunLoopMode`) during touch / scroll, suspending those
// timers. `dispatch_async(main_queue, block)` runs in the dispatch
// system independent of NSRunLoop mode and is the canonical way to
// say "do this on the main thread on the next iteration".
//
// `dispatch_async` copies the block it is given (`_Block_copy`) and
// releases that copy once the block has run, so the caller drops its own
// `RcBlock` as usual when the call returns (`dispatch_to_main`).

#[link(name = "System", kind = "dylib")]
extern "C" {
    // Private: the rest of the crate queues work through `dispatch_to_main`.
    fn dispatch_async(queue: *const std::ffi::c_void, block: *const std::ffi::c_void);
    static _dispatch_main_q: std::ffi::c_void;
}

/// Queue `block` on the main queue. libdispatch keeps its own reference
/// until the block has run, so the caller's `RcBlock` drops when this
/// returns. Keeping that reference too (a `mem::forget`) would leak the
/// block and everything it captures on every call, and this runs at least
/// once a frame while anything animates.
pub(crate) fn dispatch_to_main(block: &RcBlock<dyn Fn() + 'static>) {
    let block: &Block<dyn Fn() + 'static> = block;
    // SAFETY: the main queue lives as long as the process, and `block` is a
    // live heap block that `dispatch_async` copies before it returns.
    unsafe {
        dispatch_async(
            std::ptr::addr_of!(_dispatch_main_q),
            block as *const _ as *const std::ffi::c_void,
        );
    }
}

fn dispatch_main_async(f: Box<dyn FnOnce() + 'static>) {
    // The block owns the closure. It runs at most once, so it is taken out
    // of the cell when it does.
    let cell: RefCell<Option<Box<dyn FnOnce() + 'static>>> = RefCell::new(Some(f));
    let block = RcBlock::new(move || {
        // Block is invoked through libdispatch's main-queue drain
        // (extern "C"). A Rust panic propagating out aborts the
        // process via `panic_cannot_unwind` with no readable message.
        // The firewall names the site *before* we abort — the abort
        // is mandatory so we never keep running on the partially-invariant
        // state that produced the panic. Crash-loud is the project policy.
        crate::crash::abort_on_panic("libdispatch main-queue block", || {
            // Bind the take() out so the `RefMut` temporary dies before
            // `g()` runs — same reentrancy fix as the after_ms_inner
            // branches above.
            let taken = cell.borrow_mut().take();
            if let Some(g) = taken {
                g();
            }
        });
    });
    dispatch_to_main(&block);
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
#[cfg(target_os = "macos")]
mod mount_buffer_tests {
    //! Regression: the mount-buffering window holds `schedule_microtask`
    //! callbacks (the navigator SDK's deferred chrome) so `mount` can drain
    //! them synchronously before `finish` — landing the drawer header/sidebar in
    //! the first paint instead of a `dispatch_async` turn later (the "top
    //! toolbar renders after the initial cycle" bug). Exercises only the
    //! buffered path (no libdispatch / run loop needed).
    use super::*;
    use runtime_shared::scheduling::Scheduler;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn buffers_until_drain_then_runs_fifo_including_cascade() {
        // Clean slate (thread-local could carry state from another test).
        end_mount_buffering();

        let log: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(Vec::new()));
        begin_mount_buffering();
        let sched = AppleScheduler;

        let l1 = log.clone();
        sched.schedule_microtask(Box::new(move || l1.borrow_mut().push(1)));
        // A task that schedules ANOTHER task — the drain must pick up the
        // cascade (a chrome build's follow-up insert/layout microtask).
        let l2 = log.clone();
        sched.schedule_microtask(Box::new(move || {
            l2.borrow_mut().push(2);
            let l3 = l2.clone();
            AppleScheduler.schedule_microtask(Box::new(move || l3.borrow_mut().push(3)));
        }));

        // Nothing has run — they're buffered, not dispatched to the next turn.
        assert!(log.borrow().is_empty(), "microtasks must buffer while a mount window is open");

        sched.drain_buffered_microtasks();
        assert_eq!(
            *log.borrow(),
            vec![1, 2, 3],
            "drain runs buffered tasks FIFO and follows cascaded scheduling",
        );

        end_mount_buffering();

        // After the window closes, buffering is off (a later task would dispatch,
        // not queue) — assert the buffer is empty / not capturing.
        let l4 = log.clone();
        // Re-open + immediately drain to confirm a fresh window starts empty.
        begin_mount_buffering();
        sched.drain_buffered_microtasks();
        assert_eq!(*log.borrow(), vec![1, 2, 3], "a fresh window starts empty");
        end_mount_buffering();
        let _ = l4;
    }
}

#[cfg(test)]
#[cfg(target_os = "macos")]
mod tests {
    //! Regression: dropping an `after_ms_inner(0, …)` handle MUST
    //! clear the FnOnce cell so the still-pending `dispatch_main_async`
    //! block becomes a no-op when libdispatch eventually fires it.
    //!
    //! The bug this prevents: the wgpu Host's `pause()` →
    //! `Host::unmount()` chain runs scope cleanups, dropping every
    //! `ScheduledTask` registered via `after_ms_scoped`. If the
    //! 0-delay dispatch path's drop is a no-op (no NSTimer to
    //! invalidate, cell left full), the dispatched body fires
    //! AFTER the scope is gone — installing a `raf_loop_scoped`
    //! whose `on_cleanup` attaches to a dead scope and is never
    //! invoked. The NSTimer it schedules then ticks forever, hitting
    //! AVs whose listeners are already unsubscribed — frozen
    //! animations after the next remount.
    //!
    //! Gated to `target_os = "macos"`: this exercises the apple
    //! scheduler against the host's libdispatch; iOS cargo-test
    //! workflows are non-trivial to set up. The code under test is
    //! identical on both targets.
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn after_ms_inner_zero_delay_clears_cell_on_drop() {
        let fired = Rc::new(Cell::new(false));
        let fired_clone = fired.clone();
        let handle = after_ms_inner(0, Box::new(move || fired_clone.set(true)));

        // The handle's `_state` carries the cell holding the FnOnce.
        // Clone the Rc so we can observe its contents post-drop.
        let cell_observe = match &handle._state {
            AnyState::Once(c) => c.clone(),
            AnyState::Raf(_) => panic!("after_ms_inner returned Raf state"),
        };
        assert!(
            cell_observe.borrow().is_some(),
            "cell should hold the FnOnce until either the dispatched \
             block fires or the handle is dropped",
        );

        // Drop the handle — this simulates `on_cleanup` firing when
        // the owning reactive scope dies. `cancel_inner` must empty
        // the cell so the pending libdispatch block becomes a no-op.
        drop(handle);
        assert!(
            cell_observe.borrow().is_none(),
            "dropping the NsTimerHandle must clear the cell so the \
             pending libdispatch block fires as a no-op",
        );

        // Sanity: the body never ran (we never drained main_q, but
        // even if libdispatch fired the block right now, the cleared
        // cell would make `take()` return None).
        assert!(
            !fired.get(),
            "body must NOT have run before / during this test",
        );
    }
}
