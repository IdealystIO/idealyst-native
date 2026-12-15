//! Single-threaded `Scheduler` implementation for the terminal host.
//!
//! The framework's animation system, presence-anim machinery, and
//! `after_ms` / `raf_loop` helpers all dispatch through
//! [`runtime_shared::scheduling::Scheduler`]. The trait requires
//! `Send + Sync` because the global registry is `OnceLock`-backed —
//! but our terminal host is single-threaded, so the trait object is
//! a zero-sized type and every operation goes through thread-locals.
//!
//! The actual queue state lives in [`TICK_STATE`]; the host's
//! per-frame [`tick`] call drains expired `after_ms` callbacks,
//! pumps `raf_loop` subscribers, and flushes microtasks. If anything
//! is queued, [`has_pending`] returns true so the host can skip the
//! idle sleep and keep redrawing — that's what lets animations
//! actually animate.

use std::cell::{Cell, RefCell};
use std::collections::BinaryHeap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use runtime_shared::scheduling::{ScheduleHandle, Scheduler};

// ---------------------------------------------------------------------------
// Queue state — thread-local, accessed only from the host thread.
// ---------------------------------------------------------------------------

thread_local! {
    static TICK_STATE: RefCell<TickState> = RefCell::new(TickState::default());
}

#[derive(Default)]
struct TickState {
    microtasks: Vec<Box<dyn FnOnce() + 'static>>,
    /// Pending timers ordered by earliest deadline.
    timers: BinaryHeap<TimerEntry>,
    /// `after_animation_frame` callbacks; fired once on the next
    /// `tick(...)` call.
    next_frame: Vec<NextFrameEntry>,
    /// Recurring `raf_loop` subscribers.
    raf: Vec<RafEntry>,
}

struct TimerEntry {
    deadline: Instant,
    cancelled: Rc<Cell<bool>>,
    f: Box<dyn FnOnce() + 'static>,
}

impl PartialEq for TimerEntry {
    fn eq(&self, other: &Self) -> bool {
        self.deadline == other.deadline
    }
}
impl Eq for TimerEntry {}
impl PartialOrd for TimerEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for TimerEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Reverse so BinaryHeap behaves as a min-heap on deadline.
        other.deadline.cmp(&self.deadline)
    }
}

struct NextFrameEntry {
    cancelled: Rc<Cell<bool>>,
    f: Box<dyn FnOnce() + 'static>,
}

struct RafEntry {
    cancelled: Rc<Cell<bool>>,
    f: Box<dyn FnMut() + 'static>,
}

// ---------------------------------------------------------------------------
// Scheduler trait impl. The struct is a ZST so `Send + Sync` is
// vacuously satisfied — every method routes through `TICK_STATE`.
// ---------------------------------------------------------------------------

pub(crate) struct TerminalScheduler;

impl Scheduler for TerminalScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        TICK_STATE.with(|s| s.borrow_mut().microtasks.push(f));
    }

    fn after_animation_frame(&self, f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        let cancelled = Rc::new(Cell::new(false));
        TICK_STATE.with(|s| {
            s.borrow_mut().next_frame.push(NextFrameEntry {
                cancelled: cancelled.clone(),
                f,
            });
        });
        Box::new(TerminalHandle { cancelled })
    }

    fn after_ms(&self, delay_ms: i32, f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
        let cancelled = Rc::new(Cell::new(false));
        let delay = Duration::from_millis(delay_ms.max(0) as u64);
        let deadline = Instant::now() + delay;
        TICK_STATE.with(|s| {
            s.borrow_mut().timers.push(TimerEntry {
                deadline,
                cancelled: cancelled.clone(),
                f,
            });
        });
        Box::new(TerminalHandle { cancelled })
    }

    fn raf_loop(&self, f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        let cancelled = Rc::new(Cell::new(false));
        TICK_STATE.with(|s| {
            s.borrow_mut().raf.push(RafEntry {
                cancelled: cancelled.clone(),
                f,
            })
        });
        Box::new(TerminalHandle { cancelled })
    }
}

// The scheduler is a ZST with all state in thread-locals; the
// `Send + Sync` requirement of the framework's trait is therefore
// safe — no inner data crosses threads.
unsafe impl Send for TerminalScheduler {}
unsafe impl Sync for TerminalScheduler {}

struct TerminalHandle {
    cancelled: Rc<Cell<bool>>,
}

impl ScheduleHandle for TerminalHandle {
    fn cancel(&mut self) {
        // Captures may drop during another cancellation or thread teardown.
        // The entry owns the flag until dispatch, even across multiple ticks.
        self.cancelled.set(true);
    }
}

impl Drop for TerminalHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

// ---------------------------------------------------------------------------
// Host-side hooks
// ---------------------------------------------------------------------------

/// Drain everything the host owes the framework before painting:
/// microtasks → expired timers → next-frame one-shots → recurring
/// `raf_loop` subscribers. Called once per frame by the host's
/// render loop.
///
/// Flush discipline: after each TIMER / NEXT-FRAME / RAF
/// callback (which may run author code that stages signal writes) the
/// backend's post-dispatch hook fires
/// (`backend_terminal::dispatch_hook`), queuing one deduped flush
/// microtask; the trailing microtask drain at the end of this fn
/// commits it BEFORE the host's `render_to_grid` for this frame.
/// Microtasks deliberately do NOT fire the hook: the flush itself
/// rides a microtask, and hooking them would re-arm the flush from
/// inside its own dispatch and spin the drain-until-empty loop forever
/// (see the dispatch_hook module docs). The hook is a no-op single
/// `Cell` read unless a flush driver is installed.
pub(crate) fn tick() {
    let now = Instant::now();

    // 1) Microtasks. Drain into a local first so callbacks that
    //    enqueue more microtasks (the common pattern) get them on
    //    THIS tick, not next — same posture as a JS microtask
    //    queue.
    loop {
        let drained: Vec<_> = TICK_STATE.with(|s| std::mem::take(&mut s.borrow_mut().microtasks));
        if drained.is_empty() {
            break;
        }
        for f in drained {
            f();
        }
    }

    // 2) Expired timers. Pop while the top of the heap is due.
    loop {
        let entry = TICK_STATE.with(|s| {
            let mut s = s.borrow_mut();
            let due = s.timers.peek().map(|t| t.deadline <= now).unwrap_or(false);
            if !due {
                return None;
            }
            s.timers.pop()
        });
        let Some(entry) = entry else { break };
        if !entry.cancelled.get() {
            (entry.f)();
            // Post-dispatch hook: an `after_ms` callback may be author
            // code staging writes (fn docs).
            backend_terminal::dispatch_hook::fire_dispatch_hook();
        }
    }

    // 3) Next-frame one-shots. Drain wholesale.
    let next_frame: Vec<_> = TICK_STATE.with(|s| std::mem::take(&mut s.borrow_mut().next_frame));
    for entry in next_frame {
        if !entry.cancelled.get() {
            (entry.f)();
            backend_terminal::dispatch_hook::fire_dispatch_hook();
        }
    }

    // 4) `raf_loop` subscribers. We swap the vec out, fire each
    //    closure, then put it back — so callbacks dropping their
    //    own handle mid-loop don't perturb iteration. Cancelled
    //    handles are filtered after the swap-back.
    let mut raf: Vec<RafEntry> = TICK_STATE.with(|s| std::mem::take(&mut s.borrow_mut().raf));
    for entry in raf.iter_mut() {
        if !entry.cancelled.get() {
            (entry.f)();
            backend_terminal::dispatch_hook::fire_dispatch_hook();
        }
    }
    // Release captures before borrowing the queue. Their destructors may
    // cancel other handles or register new work.
    raf.retain(|entry| !entry.cancelled.get());
    TICK_STATE.with(|s| {
        let mut state = s.borrow_mut();
        raf.append(&mut state.raf);
        state.raf = raf;
    });

    // 5) Trailing microtask drain: anything the timer/next-frame/raf
    //    phases queued — notably the flush the dispatch hook
    //    schedules — runs BEFORE the host paints this frame. Microtask
    //    semantics ("run ASAP after the current turn") put them here
    //    rather than making them wait for the next tick's phase 1.
    loop {
        let drained: Vec<_> = TICK_STATE.with(|s| std::mem::take(&mut s.borrow_mut().microtasks));
        if drained.is_empty() {
            break;
        }
        for f in drained {
            f();
        }
    }
}

/// `true` if any timer is due soon, a raf subscriber is active, or
/// microtasks are queued. Lets the host skip its idle sleep so the
/// next frame paints animations instead of stalling on `poll`.
pub(crate) fn has_pending() -> bool {
    TICK_STATE.with(|s| {
        let s = s.borrow();
        !s.microtasks.is_empty()
            || !s.next_frame.is_empty()
            || !s.raf.is_empty()
            || !s.timers.is_empty()
    })
}

/// Install the scheduler on this thread. Idempotent — only the
/// first call wins (per the framework's `OnceLock` contract).
pub fn install() {
    runtime_shared::scheduling::install_scheduler(Box::new(TerminalScheduler));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regression_mid_tick_raf_cleanup_cancels_next_ticks_timer() {
        let slot = Rc::new(RefCell::new(None));
        let handle = slot.clone();
        let mut timer = None;
        *slot.borrow_mut() = Some(TerminalScheduler.raf_loop(Box::new(move || {
            timer.replace(
                TerminalScheduler.after_ms(0, Box::new(|| panic!("cancelled timer fired"))),
            );
            handle.borrow_mut().take();
        })));
        tick();
        tick();
        assert!(!has_pending());
    }

    #[test]
    fn cancel_is_reentrancy_safe_when_tick_state_unavailable() {
        let handle =
            TerminalScheduler.after_animation_frame(Box::new(|| panic!("cancelled frame fired")));
        TICK_STATE.with(|s| {
            let _guard = s.borrow();
            drop(handle);
        });
        tick();
        assert!(!has_pending());
    }
}
