//! Native scheduler for the wgpu sim runtime.
//!
//! The framework's `runtime_shared::scheduling` helpers
//! (`after_ms`, `raf_loop`, `schedule_microtask`) all dispatch
//! through a single installed [`Scheduler`]. Without one:
//! - `after_ms` runs *synchronously* (delay ignored), so a timeline
//!   that schedules act 1 at +400 ms fires before mount returns
//!   and every act collapses to the same instant.
//! - `raf_loop` is INERT — the registered closure never fires, so
//!   `AnimatedValue`s never tick (the clock's tick driver is a
//!   `raf_loop`), and per-frame author code (welcome's sun/planet
//!   pulse) never runs.
//!
//! On mobile, `backend-ios-core` / `backend-android` install
//! NSTimer / Handler-based schedulers. The sim runtime had no
//! native equivalent, which is why every author-driven animation
//! silently froze on `idealyst run sim`.
//!
//! # Design
//!
//! - **Closures live on the main thread** (`MAIN_QUEUE`
//!   thread-local). The `Send + Sync` trait bound on `Scheduler`
//!   would otherwise force the closures themselves to be `Send`,
//!   which isn't representable for the framework's `FnOnce` /
//!   `FnMut` builders that capture `Rc` state.
//! - **A single worker thread** holds a min-heap of deadlines and
//!   sleeps until the next one. On fire it sends a wake event via
//!   the winit `EventLoopProxy<AppEvent>`; the main thread's
//!   `user_event` handler calls back into [`drain_due`] to run
//!   any callbacks whose deadlines have passed.
//! - **Microtasks** (`schedule_microtask`, which is how the flush is
//!   dispatched) wait in their own FIFO queue, not among the timers.
//!   Every drain runs them first, and again after each timer, as a
//!   browser runs its microtask queue before the next task. A timer set
//!   right after a signal write therefore runs after the flush that
//!   commits the write and reads the new value.
//! - **`raf_loop` clients** (and `after_animation_frame` one-shots) are
//!   stored in a parallel `Vec<RafEntry>` in `MAIN_QUEUE`. The worker
//!   thread emits a pulse whenever at least one entry is alive: once per
//!   display refresh while the window is in front (from a display link's
//!   ticks on macOS, see [`display_tick`]), slower behind another app's or
//!   covered ([`set_raf_period`]). At most one pulse waits to be handled,
//!   so a main thread slower than the display skips frames rather than
//!   queueing them. Pulses become `AppEvent::RafPulse` and the
//!   main thread drains every `raf` closure in order. A drain draws
//!   nothing itself: closures that change the scene ask for the frame.
//!
//! Cancellation is cooperative: handle `Drop` removes the entry
//! from `MAIN_QUEUE`; the worker discovers the absence on the
//! next wake and skips it.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use runtime_shared::scheduling::{install_scheduler, ScheduleHandle, Scheduler};
use winit::event_loop::EventLoopProxy;

use crate::app::AppEvent;

/// Commands the main thread sends to the worker.
enum WorkerCmd {
    /// Register a new one-shot timer with the given absolute
    /// deadline. The id matches an entry already inserted in
    /// `MAIN_QUEUE.timers`.
    AfterMs { id: u64, deadline: Instant },
    /// Send one `SchedTick` now: a microtask is waiting.
    Wake,
    /// Ensure the worker's raf pulse is active. Idempotent —
    /// the worker tracks pulse state itself.
    EnableRaf,
    /// Hint that no raf clients are alive (the last one just
    /// dropped). The worker stops emitting pulses on the next
    /// loop iteration. Live state on the main thread is the
    /// authority; this is purely an optimization.
    DisableRaf,
    /// Pulse raf clients this far apart: slower while the window is
    /// behind another app's or covered (see [`crate::pacing`]).
    RafPeriod(Duration),
    /// The display began a frame: pulse now, and put the timer off.
    #[cfg(any(target_os = "macos", test))]
    DisplayTick,
}

/// One pending one-shot timer. The deadline is duplicated here
/// (the worker also tracks it) so the main-thread drain step
/// fires only what's actually due — a single `SchedTick` event
/// may arrive ahead of N still-future timers when at least one
/// has expired.
struct PendingTimer {
    f: Option<Box<dyn FnOnce() + 'static>>,
    deadline: Instant,
}

/// One active raf-loop client. `alive` is shared with the matching
/// [`RafHandle`] so cancellation can flip the entry off without
/// touching `MAIN_QUEUE.rafs` directly — which matters because
/// [`drain_due`] temporarily `mem::take`s that Vec while ticking,
/// so a cancel that fires mid-tick (the AV clock's `raf_handle =
/// None` on settle) would otherwise find an empty MAIN_QUEUE and
/// silently lose its retain.
struct RafEntry {
    id: u64,
    f: Box<dyn FnMut() + 'static>,
    alive: Rc<Cell<bool>>,
}

/// Per-thread state. Closures live here so they don't have to be
/// `Send`. Only the main thread mutates this; the worker only
/// signals time via the event-loop proxy.
struct MainQueue {
    timers: HashMap<u64, PendingTimer>,
    /// Microtasks in the order they were scheduled.
    microtasks: VecDeque<Box<dyn FnOnce() + 'static>>,
    rafs: Vec<RafEntry>,
}

thread_local! {
    /// Set while [`drain_due`] runs: a microtask queued then runs in the
    /// same drain, so it needs no wake.
    static DRAINING: Cell<bool> = const { Cell::new(false) };
    static MAIN_QUEUE: RefCell<MainQueue> = RefCell::new(MainQueue {
        timers: HashMap::new(),
        microtasks: VecDeque::new(),
        rafs: Vec::new(),
    });
}

/// Worker's sender, set once at [`install`] and reused by every
/// scheduler call. Held behind a `Mutex<Option<…>>` so the static
/// `Scheduler` impl can clone it on demand without runtime
/// `OnceLock`-from-multi-thread gymnastics.
static CMD_TX: Mutex<Option<Sender<WorkerCmd>>> = Mutex::new(None);

/// A `RafPulse` has been posted and not yet handled.
static PULSE_QUEUED: AtomicBool = AtomicBool::new(false);

/// Monotonic id allocator for both timer and raf entries.
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Live raf-client count. The worker keeps emitting 60 Hz pulses
/// while this is > 0; on `0 → 1` we send `EnableRaf`, on `1 → 0`
/// we send `DisableRaf`. Tracking this separately from
/// `MAIN_QUEUE.rafs.len()` avoids the bug where a `RafHandle`'s
/// `Drop` fires mid-`drain_due` (when `MAIN_QUEUE.rafs` has been
/// `mem::take`-d into a local) and would otherwise observe an
/// empty Vec, send a spurious `DisableRaf`, and stall any other
/// raf clients still running — notably the welcome page's
/// forever-pulse driver, which is what tipped this over.
static RAF_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Install the winit-host scheduler. Called once from `run()`
/// BEFORE the user's `build_ui` mounts and starts dispatching
/// `after_ms` / `raf_loop`. `proxy` is the event-loop's proxy —
/// the worker thread uses it to wake the main thread.
///
/// Idempotent at the framework level (the inner `install_scheduler`
/// uses a `OnceLock`); this function also short-circuits if the
/// worker is already running.
pub(crate) fn install(proxy: EventLoopProxy<AppEvent>) {
    install_with(move |event| { let _ = proxy.send_event(event); });
}

/// A channel drives the same timer and task queues without a window.
pub(crate) fn install_with(proxy: impl Fn(AppEvent) + Clone + Send + 'static) {
    {
        let mut slot = CMD_TX.lock().unwrap();
        if slot.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel::<WorkerCmd>();
        *slot = Some(tx);
        thread::Builder::new()
            .name("idealyst-sim-scheduler".to_string())
            .spawn({
                let proxy = proxy.clone();
                move || worker_main(rx, proxy)
            })
            .expect("spawn scheduler worker");
        // The async executor rides the same proxy: its wakers post
        // re-polls to the main thread instead of `spawn_detached`
        // blocking it.
        crate::async_executor::install(proxy);
    }
    install_scheduler(Box::new(WinitScheduler));
}

/// Worker thread entry point. Maintains a sorted list of
/// `(deadline, id)` pairs and a `raf_active` flag; sleeps until
/// either the next timer deadline or the next raf pulse, whichever
/// is sooner, then signals the main thread.
///
/// The worker doesn't hold the closures — those live on the main
/// thread. On a missed deadline (e.g. the closure was cancelled
/// before fire), the main thread's drain step is a no-op.
fn worker_main(rx: mpsc::Receiver<WorkerCmd>, proxy: impl Fn(AppEvent)) {
    let mut raf = RafPulse {
        active: false,
        next: Instant::now(),
        period: crate::pacing::refresh_interval(None),
        now: false,
    };
    let mut timers: Vec<(Instant, u64)> = Vec::new();

    loop {
        // Drain any pending commands without blocking.
        loop {
            match rx.try_recv() {
                Ok(cmd) => requeue(cmd, &mut timers, &mut raf),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }

        let now = Instant::now();

        // Fire every expired timer in a single batch.
        let mut fired_any = false;
        while let Some(&(deadline, _)) = timers.first() {
            if deadline > now {
                break;
            }
            timers.remove(0);
            fired_any = true;
        }
        if fired_any {
            // Tell the main thread to drain due timers from
            // MAIN_QUEUE — we have no closure to send, just a
            // wake signal.
            proxy(AppEvent::SchedTick);
        }

        // Raf pulse: send one wake per period (or display tick) while
        // active.
        if raf.take_pulse(now) && !PULSE_QUEUED.swap(true, Ordering::AcqRel) {
            proxy(AppEvent::RafPulse);
        }

        // Compute next wake. min(next_timer, next_raf if active).
        // If neither, block on the channel until a command arrives.
        let next_wake = match (timers.first().map(|(d, _)| *d), raf.active) {
            (Some(t_d), true) => Some(t_d.min(raf.next)),
            (Some(t_d), false) => Some(t_d),
            (None, true) => Some(raf.next),
            (None, false) => None,
        };
        match next_wake {
            Some(deadline) => {
                let sleep_for = deadline.saturating_duration_since(Instant::now());
                if sleep_for > Duration::ZERO {
                    match rx.recv_timeout(sleep_for) {
                        Ok(cmd) => requeue(cmd, &mut timers, &mut raf),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
            }
            None => {
                match rx.recv() {
                    Ok(cmd) => requeue(cmd, &mut timers, &mut raf),
                    Err(_) => return,
                }
            }
        }
    }
}

/// The worker's raf pulse: whether it runs, when it next fires, and how
/// far apart.
struct RafPulse {
    active: bool,
    next: Instant,
    period: Duration,
    /// A display tick asked for a pulse at once.
    now: bool,
}

impl RafPulse {
    /// Whether to pulse at `now`; books the next one if so.
    fn take_pulse(&mut self, now: Instant) -> bool {
        let ticked = std::mem::take(&mut self.now);
        if !self.active || !(ticked || now >= self.next) {
            return false;
        }
        self.next = if ticked {
            now + self.period
        } else {
            crate::pacing::next_pulse(self.next, now, self.period)
        };
        true
    }
}

/// Apply one worker command.
fn requeue(cmd: WorkerCmd, timers: &mut Vec<(Instant, u64)>, raf: &mut RafPulse) {
    match cmd {
        WorkerCmd::AfterMs { id, deadline } => {
            timers.push((deadline, id));
            timers.sort_by_key(|(d, _)| *d);
        }
        // Due at once: the loop's next pass sends the `SchedTick`.
        WorkerCmd::Wake => {
            timers.insert(0, (Instant::now(), 0));
        }
        WorkerCmd::EnableRaf => {
            if !raf.active {
                raf.active = true;
                // The next frame, not this instant. A client that
                // re-registers from its own frame keeps the booked one.
                let now = Instant::now();
                if raf.next <= now {
                    raf.next = now + raf.period;
                }
            }
        }
        WorkerCmd::DisableRaf => raf.active = false,
        WorkerCmd::RafPeriod(period) => {
            // A shorter period takes effect now, not after the long
            // wait already scheduled (a window coming to the front).
            if period < raf.period {
                raf.next = raf.next.min(Instant::now() + period);
            }
            raf.period = period;
        }
        #[cfg(any(target_os = "macos", test))]
        WorkerCmd::DisplayTick => raf.now = true,
    }
}

/// The display began a frame (macOS `CADisplayLink`): pulse the raf clients.
#[cfg(target_os = "macos")]
pub(crate) fn display_tick() {
    send(WorkerCmd::DisplayTick);
}

/// Run `raf_loop` clients `period` apart from now on.
pub(crate) fn set_raf_period(period: Duration) {
    send(WorkerCmd::RafPeriod(period));
}

/// Send the worker a command, if it is running.
fn send(cmd: WorkerCmd) {
    if let Some(tx) = CMD_TX.lock().unwrap().clone() {
        let _ = tx.send(cmd);
    }
}

/// Run the waiting microtasks, then every timer whose deadline has
/// passed, earliest deadline first (and in the order they were set for
/// one deadline), with the microtasks run again after each. Called from
/// the winit `user_event` handler on `AppEvent::SchedTick` and, before
/// the raf clients, on `AppEvent::RafPulse`.
///
/// Only timers set before the drain began run in it: a timer that sets a
/// 0 ms timer again waits for the next wake instead of keeping the main
/// thread here for good. A timer cancelled by an earlier one in the same
/// drain doesn't run.
pub(crate) fn drain_due() {
    let now = Instant::now();
    let set_before = NEXT_ID.load(Ordering::Relaxed);
    // Restores the flag however the drain ends, a panicking callback
    // included.
    struct Draining(bool);
    impl Drop for Draining {
        fn drop(&mut self) {
            let _ = DRAINING.try_with(|d| d.set(self.0));
        }
    }
    let _draining = Draining(DRAINING.with(|d| d.replace(true)));
    run_microtasks();
    loop {
        // Take one closure out under a short borrow, so callbacks that
        // re-enter `after_ms` (or anything else that takes `MAIN_QUEUE`)
        // don't trip the RefCell. Only timers already due run: a `SchedTick`
        // may arrive while later timers are still waiting.
        let next = MAIN_QUEUE.with(|q| {
            let mut q = q.borrow_mut();
            let id = q
                .timers
                .iter()
                .filter(|(id, t)| **id < set_before && t.deadline <= now && t.f.is_some())
                .min_by_key(|(id, t)| (t.deadline, **id))
                .map(|(id, _)| *id)?;
            q.timers.remove(&id).and_then(|mut t| t.f.take())
        });
        let Some(f) = next else { break };
        f();
        run_microtasks();
    }
}

/// Run queued microtasks until the queue is empty, including any they
/// schedule.
fn run_microtasks() {
    while let Some(f) = MAIN_QUEUE.with(|q| q.borrow_mut().microtasks.pop_front()) {
        f();
    }
}

/// Run every live `raf_loop` client once. Only on a raf pulse
/// (`AppEvent::RafPulse`): ticking them on every timer wake as well made
/// a raf loop feed itself, since its write schedules a 0 ms flush timer
/// whose wake ran the loop again, as fast as the main thread could spin.
pub(crate) fn tick_rafs() {
    PULSE_QUEUED.store(false, Ordering::Release);
    // Tick every active raf client. The closure is `FnMut`, so we
    // need a mutable borrow per call — but a borrow held across
    // every closure would prevent the closure from registering new
    // rafs. We swap-out the Vec, tick the locals, then swap back
    // any survivors.
    //
    // Mid-tick cancellation is reported via `entry.alive` (set to
    // `false` by `RafHandle::cancel`). We skip dead entries in the
    // tick loop AND drop them during the merge — without that
    // filter, the AV clock's `c.raf_handle = None` (which fires
    // when an animation settles, AND can fire mid-`drain_due`)
    // would re-introduce the just-cancelled entry into
    // `MAIN_QUEUE.rafs`, leaving zombie tick closures that
    // accumulate every animation cycle.
    let mut taken: Vec<RafEntry> =
        MAIN_QUEUE.with(|q| std::mem::take(&mut q.borrow_mut().rafs));
    for entry in taken.iter_mut() {
        if entry.alive.get() {
            (entry.f)();
        }
    }
    // A dead callback can own other handles. Release its captures before
    // borrowing the queue to merge new registrations.
    taken.retain(|e| e.alive.get());
    MAIN_QUEUE.with(|q| {
        let mut q = q.borrow_mut();
        let mut merged = taken;
        merged.append(&mut q.rafs);
        q.rafs = merged;
    });
}

/// Public scheduler type stored inside the framework's
/// `install_scheduler` slot. Zero-sized; all live state is in
/// `MAIN_QUEUE` (per-thread closures) + `CMD_TX` (worker channel).
struct WinitScheduler;

// SAFETY: same rationale as `backend_apple_core`'s `AppleScheduler`. We hold no shared
// state on the struct itself — `CMD_TX` is a `Mutex`-guarded
// global, and the closures live in `thread_local` storage. The
// `Send + Sync` bound is satisfied by the empty struct alone.
unsafe impl Send for WinitScheduler {}
unsafe impl Sync for WinitScheduler {}

/// Register a one-shot timer WITHOUT the post-dispatch hook wrap: the
/// registration body of [`Scheduler::after_ms`], which wraps.
pub(crate) fn after_ms_raw(delay_ms: i32, f: Box<dyn FnOnce() + 'static>) -> Box<dyn ScheduleHandle> {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let deadline = Instant::now() + Duration::from_millis(delay_ms.max(0) as u64);
    MAIN_QUEUE.with(|q| {
        q.borrow_mut().timers.insert(
            id,
            PendingTimer { f: Some(f), deadline },
        );
    });
    if let Some(tx) = CMD_TX.lock().unwrap().clone() {
        let _ = tx.send(WorkerCmd::AfterMs { id, deadline });
    }
    Box::new(TimerHandle { id })
}

impl Scheduler for WinitScheduler {
    fn schedule_microtask(&self, f: Box<dyn FnOnce() + 'static>) {
        // "Microtask" = run after the current synchronous stack unwinds,
        // on the same thread, before any timer: queued for the next
        // drain (see `drain_due`), with a wake if none is coming.
        //
        // Never wrapped in the post-dispatch hook, unlike `after_ms`: the
        // flush itself is dispatched as a microtask, so hooking it would
        // schedule a flush from inside the flush's own dispatch, forever
        // (see `render_wgpu::dispatch_hook`'s module docs and the Android
        // scheduler's identical exclusion). No author code reaches the
        // microtask queue outside an already-hooked surface (wrapped
        // event callbacks, timers, frames).
        let first = MAIN_QUEUE.with(|q| {
            let mut q = q.borrow_mut();
            q.microtasks.push_back(f);
            q.microtasks.len() == 1
        });
        if first && !DRAINING.with(Cell::get) {
            if let Some(tx) = CMD_TX.lock().unwrap().clone() {
                let _ = tx.send(WorkerCmd::Wake);
            }
        }
    }

    fn after_animation_frame(
        &self,
        f: Box<dyn FnOnce() + 'static>,
    ) -> Box<dyn ScheduleHandle> {
        // A one-shot raf client, so it runs on the next pulse: the
        // display's next frame, not a fixed delay.
        let alive = Rc::new(Cell::new(true));
        let done = alive.clone();
        let mut once = Some(f);
        add_raf(
            alive,
            Box::new(move || {
                if let Some(f) = once.take() {
                    f();
                    render_wgpu::dispatch_hook::fire_dispatch_hook();
                }
                // After `f`: one that asks for the next frame keeps the
                // pulse running.
                retire_raf(&done);
            }),
        )
    }

    fn after_ms(
        &self,
        delay_ms: i32,
        f: Box<dyn FnOnce() + 'static>,
    ) -> Box<dyn ScheduleHandle> {
        // Flush driver: `after_ms` timers run author code (a
        // debounce that sets a signal); fire the post-dispatch hook
        // after the callback so staged writes commit. A single
        // thread-local read when no hook is installed.
        let f = Box::new(move || {
            f();
            render_wgpu::dispatch_hook::fire_dispatch_hook();
        });
        after_ms_raw(delay_ms, f)
    }

    fn raf_loop(&self, f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
        // Post-dispatch hook per iteration (animation ticks that stage
        // writes — e.g. an author `raf_loop` driving a signal). Same
        // rationale as `after_ms`; deduped downstream, so a running
        // loop costs at most one queued flush per drain.
        let mut f = f;
        add_raf(
            Rc::new(Cell::new(true)),
            Box::new(move || {
                f();
                render_wgpu::dispatch_hook::fire_dispatch_hook();
            }),
        )
    }
}

/// Register a raf client and start the pulse if it is the first.
fn add_raf(alive: Rc<Cell<bool>>, f: Box<dyn FnMut() + 'static>) -> Box<dyn ScheduleHandle> {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    MAIN_QUEUE.with(|q| {
        q.borrow_mut().rafs.push(RafEntry {
            id,
            f,
            alive: alive.clone(),
        });
    });
    // Bump the live-raf count first; if we were the first client,
    // signal the worker to start pulsing. The strict ordering
    // matters when two clients register in quick succession —
    // a fetch_add ≥ 1 by another thread before our send would
    // also have signalled, but Worker treats EnableRaf as
    // idempotent so double-signal is fine.
    let prev = RAF_COUNT.fetch_add(1, Ordering::SeqCst);
    if prev == 0 {
        send(WorkerCmd::EnableRaf);
    }
    #[cfg(target_os = "macos")]
    crate::display_link::set_clients(true);
    Box::new(RafHandle { id, alive })
}

/// Mark a raf client dead and stop the pulse if it was the last.
/// Idempotent: cancel-then-drop, or a one-shot's handle dropped after it
/// ran, must not count down twice. `false` if it was dead already.
fn retire_raf(alive: &Cell<bool>) -> bool {
    if !alive.replace(false) {
        return false;
    }
    if RAF_COUNT.fetch_sub(1, Ordering::SeqCst) == 1 {
        send(WorkerCmd::DisableRaf);
        // Not tracked by the count above: it is process-wide, and the
        // link is this thread's.
        #[cfg(target_os = "macos")]
        crate::display_link::set_clients(false);
    }
    true
}

/// Handle returned from `after_ms` / `schedule_microtask` /
/// `after_animation_frame`. `Drop` removes the closure from
/// `MAIN_QUEUE.timers`; the worker keeps the deadline in its
/// own list but the main-thread drain step skips it because
/// the slot is gone.
struct TimerHandle {
    id: u64,
}

impl ScheduleHandle for TimerHandle {
    fn cancel(&mut self) {
        // `try_with`, NOT `with`: handles can drop during THREAD
        // TEARDOWN, after `MAIN_QUEUE`'s own destructor ran. Concretely:
        // `std::process::exit` on macOS runs the main thread's TLS
        // destructors, `runtime_shared::scheduling::DETACHED_TASKS` drops
        // its parked `ScheduledTask`s (cancel-on-drop), and a plain
        // `with` here aborts the whole exit with "cannot access a TLS
        // value during or after destruction" → "panic in a destructor
        // during cleanup". A destroyed queue needs no cleanup — skip.
        // (app.rs's windowWillClose `_exit` comment describes the same
        // trap; this is the root fix so normal `process::exit` works.)
        // Captures can cancel other handles, so drop outside the queue borrow.
        let removed = MAIN_QUEUE.try_with(|q| q.borrow_mut().timers.remove(&self.id));
        drop(removed);
    }
}

impl Drop for TimerHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Handle returned from `raf_loop`. `Drop` flips the shared
/// `alive` flag to `false` so the matching `RafEntry` (which may
/// currently live in `tick_rafs`'s local `taken` Vec rather than
/// in `MAIN_QUEUE.rafs`) is skipped on the next tick and dropped
/// during the merge. Worker pulses are gated on `RAF_COUNT`
/// reaching zero, not on `MAIN_QUEUE.rafs` being empty — the
/// latter is unreliable mid-drain.
struct RafHandle {
    id: u64,
    alive: Rc<Cell<bool>>,
}

impl ScheduleHandle for RafHandle {
    fn cancel(&mut self) {
        if !retire_raf(&self.alive) {
            return;
        }
        // During tick_rafs the local snapshot owns the entry and checks
        // alive. Otherwise remove it now and release captures outside the borrow.
        let removed = MAIN_QUEUE.try_with(|q| {
            let mut q = q.borrow_mut();
            let index = q.rafs.iter().position(|e| e.id == self.id)?;
            Some(q.rafs.remove(index))
        });
        drop(removed);
    }
}

impl Drop for RafHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

// ===========================================================================
// Tests — the post-dispatch hook contract on this scheduler.
//
// Host-testable without a winit event loop: `after_ms_raw` and the
// `Scheduler` impl only touch `MAIN_QUEUE` (thread-local) when `CMD_TX`
// is empty (no worker running), and `drain_due` fires due closures on
// the calling thread — exactly what the `user_event` handler does. The
// hook slot lives in `render_wgpu::dispatch_hook` (also thread-local),
// so each test thread is isolated.
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use render_wgpu::dispatch_hook::{clear_dispatch_hook, install_dispatch_hook};

    thread_local! {
        /// Ordered event log: "cb" entries from scheduled closures,
        /// "hook" entries from the dispatch hook. Thread-local so
        /// parallel tests don't interleave.
        static LOG: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    }

    fn log_hook() {
        LOG.with(|l| l.borrow_mut().push("hook"));
    }

    fn take_log() -> Vec<&'static str> {
        LOG.with(|l| std::mem::take(&mut *l.borrow_mut()))
    }

    /// `after_ms` timers run author code → the hook must fire AFTER the
    /// callback returns (the flush-driver route for timer-staged
    /// writes).
    #[test]
    fn after_ms_fires_hook_after_callback() {
        install_dispatch_hook(log_hook);
        let handle = WinitScheduler.after_ms(0, Box::new(|| {
            LOG.with(|l| l.borrow_mut().push("cb"));
        }));
        assert!(take_log().is_empty(), "nothing fires before the drain");
        drain_due();
        assert_eq!(take_log(), vec!["cb", "hook"], "hook fires after the author callback");
        drop(handle); // spent timer; cancel is a no-op
        clear_dispatch_hook();
    }

    /// `schedule_microtask` must NOT fire the hook: the flush
    /// itself is dispatched as a microtask (a 0 ms timer here), so a
    /// hooked microtask would re-schedule a flush from inside the
    /// flush's own dispatch and spin the timer queue forever. This is
    /// the regression test for that re-arm loop.
    #[test]
    fn schedule_microtask_does_not_fire_hook() {
        install_dispatch_hook(log_hook);
        WinitScheduler.schedule_microtask(Box::new(|| {
            LOG.with(|l| l.borrow_mut().push("cb"));
        }));
        drain_due();
        assert_eq!(
            take_log(),
            vec!["cb"],
            "microtasks are excluded from the post-dispatch hook"
        );
        clear_dispatch_hook();
    }

    /// Frame one-shots (animation ticks that stage writes) get the hook
    /// too.
    #[test]
    fn after_animation_frame_fires_hook() {
        install_dispatch_hook(log_hook);
        let handle = WinitScheduler.after_animation_frame(Box::new(|| {
            LOG.with(|l| l.borrow_mut().push("cb"));
        }));
        tick_rafs();
        assert_eq!(take_log(), vec!["cb", "hook"]);
        drop(handle);
        clear_dispatch_hook();
    }

    /// Regression for #4141: `after_animation_frame` was a fixed 16 ms
    /// timer, so it ran at 60 Hz whatever the display. It runs once, on
    /// the next pulse.
    #[test]
    fn regression_4141_after_animation_frame_waited_16ms_not_a_frame() {
        clear_dispatch_hook();
        let frames: Rc<RefCell<Vec<u8>>> = Rc::default();
        let f = frames.clone();
        let next: Rc<RefCell<Option<Box<dyn ScheduleHandle>>>> = Rc::default();
        let n = next.clone();
        let first = WinitScheduler.after_animation_frame(Box::new(move || {
            f.borrow_mut().push(1);
            let f = f.clone();
            *n.borrow_mut() = Some(WinitScheduler.after_animation_frame(Box::new(move || f.borrow_mut().push(2))));
        }));
        let mut cancelled = WinitScheduler.after_animation_frame(Box::new(|| panic!("cancelled")));
        cancelled.cancel();
        assert!(frames.borrow().is_empty(), "not before a frame");
        tick_rafs();
        assert_eq!(*frames.borrow(), vec![1], "one asked for inside a frame waits for the next");
        tick_rafs();
        tick_rafs();
        assert_eq!(*frames.borrow(), vec![1, 2], "each runs once");
        MAIN_QUEUE.with(|q| assert!(q.borrow().rafs.is_empty()));
        drop(first);
    }

    /// A display tick pulses at once and puts the backstop timer off; with
    /// no client it pulses nothing.
    #[test]
    fn a_display_tick_pulses_and_puts_the_timer_off() {
        let t0 = Instant::now();
        let period = Duration::from_millis(50);
        let mut raf = RafPulse { active: true, next: t0 + period, period, now: false };
        let mut timers = Vec::new();
        assert!(!raf.take_pulse(t0));
        requeue(WorkerCmd::DisplayTick, &mut timers, &mut raf);
        assert!(raf.take_pulse(t0 + Duration::from_millis(8)));
        assert_eq!(raf.next, t0 + Duration::from_millis(58));
        assert!(!raf.take_pulse(t0 + Duration::from_millis(9)), "one tick, one pulse");
        raf.active = false;
        requeue(WorkerCmd::DisplayTick, &mut timers, &mut raf);
        assert!(!raf.take_pulse(t0 + Duration::from_secs(1)));
    }

    /// Every `raf_loop` iteration fires the hook (per-frame author code
    /// staging writes commits once per drained frame), and cancelling
    /// the loop stops both the callback and the hook.
    #[test]
    fn raf_loop_fires_hook_per_iteration_until_cancelled() {
        install_dispatch_hook(log_hook);
        let mut handle = WinitScheduler.raf_loop(Box::new(|| {
            LOG.with(|l| l.borrow_mut().push("cb"));
        }));
        tick_rafs();
        tick_rafs();
        assert_eq!(take_log(), vec!["cb", "hook", "cb", "hook"]);
        handle.cancel();
        tick_rafs();
        assert!(take_log().is_empty(), "cancelled loop is silent");
        drop(handle);
        clear_dispatch_hook();
    }

    /// Regression for #2840: every timer wake ticked the raf clients too.
    /// A raf loop's signal write schedules the flush as a 0 ms timer; that
    /// timer's wake ran the loop again, whose write scheduled another
    /// flush, so one animated value spun the main thread. Timer wakes now
    /// run timers only.
    #[test]
    fn regression_timer_wake_ticked_raf_loops() {
        clear_dispatch_hook();
        let mut handle = WinitScheduler.raf_loop(Box::new(|| {
            LOG.with(|l| l.borrow_mut().push("raf"));
        }));
        WinitScheduler.schedule_microtask(Box::new(|| {
            LOG.with(|l| l.borrow_mut().push("flush"));
        }));
        drain_due();
        assert_eq!(take_log(), vec!["flush"], "a timer wake runs no raf client");
        tick_rafs();
        assert_eq!(take_log(), vec!["raf"]);
        handle.cancel();
        drop(handle);
    }

    /// Regression for #2870: a microtask was a 0 ms timer in the same
    /// map as `after_ms` timers, and a drain ran them in the map's order.
    /// An app that wrote a signal and then set `after_ms(0, f)` got `f`
    /// before the flush (a microtask) that commits the write, so `f` read
    /// the old value and each notification it posted lagged one event
    /// behind. Microtasks now run first, as on web, whatever order the two
    /// were set in. Thirty-two pairs, so a map's order can't pass by luck.
    #[test]
    fn regression_zero_delay_timer_ran_before_the_flush() {
        clear_dispatch_hook();
        let committed: Rc<RefCell<Vec<bool>>> = Rc::default();
        let seen: Rc<RefCell<Vec<(usize, bool)>>> = Rc::default();
        let mut handles = Vec::new();
        for i in 0..32 {
            committed.borrow_mut().push(false);
            let (c, s) = (committed.clone(), seen.clone());
            handles.push(WinitScheduler.after_ms(0, Box::new(move || s.borrow_mut().push((i, c.borrow()[i])))));
            let c = committed.clone();
            WinitScheduler.schedule_microtask(Box::new(move || c.borrow_mut()[i] = true));
        }
        drain_due();
        let seen = seen.borrow();
        assert_eq!(seen.len(), 32, "every due timer ran");
        assert!(seen.iter().all(|(_, flushed)| *flushed), "a timer ran before the microtask set before it ran: {seen:?}");
        let order: Vec<usize> = seen.iter().map(|(i, _)| *i).collect();
        assert_eq!(order, (0..32).collect::<Vec<_>>(), "timers due together run in the order they were set");
    }

    /// A microtask a timer schedules runs before the next timer, and a
    /// timer cancelled by an earlier one in the same drain doesn't run.
    #[test]
    fn microtasks_run_after_each_timer_and_cancelled_timers_stay_silent() {
        clear_dispatch_hook();
        let second: Rc<RefCell<Option<Box<dyn ScheduleHandle>>>> = Rc::default();
        let s = second.clone();
        let first = WinitScheduler.after_ms(0, Box::new(move || {
            LOG.with(|l| l.borrow_mut().push("first"));
            WinitScheduler.schedule_microtask(Box::new(|| LOG.with(|l| l.borrow_mut().push("micro"))));
            if let Some(mut h) = s.borrow_mut().take() {
                h.cancel();
            }
        }));
        *second.borrow_mut() = Some(WinitScheduler.after_ms(0, Box::new(|| LOG.with(|l| l.borrow_mut().push("second")))));
        let third = WinitScheduler.after_ms(0, Box::new(|| LOG.with(|l| l.borrow_mut().push("third"))));
        drain_due();
        assert_eq!(take_log(), vec!["first", "micro", "third"]);
        drop((first, third));
    }

    #[test]
    fn regression_timer_cancel_during_drain_drops_raf_and_nested_timer() {
        clear_dispatch_hook();
        let timer = WinitScheduler.after_ms(0, Box::new(|| panic!("cancelled timer fired")));
        let raf = WinitScheduler.raf_loop(Box::new(move || {
            let _keep = &timer;
            panic!("cancelled raf fired");
        }));
        let exit = WinitScheduler.after_ms(0, Box::new(move || drop(raf)));
        WinitScheduler.schedule_microtask(Box::new(move || drop(exit)));
        drain_due();
        tick_rafs();
        MAIN_QUEUE.with(|q| assert!(q.borrow().rafs.is_empty()));
    }

    #[test]
    fn regression_mid_tick_raf_cleanup_can_cancel_a_timer() {
        clear_dispatch_hook();
        let timer = WinitScheduler.after_ms(0, Box::new(|| panic!("cancelled timer fired")));
        let slot = Rc::new(RefCell::new(None));
        let handle = slot.clone();
        *slot.borrow_mut() = Some(WinitScheduler.raf_loop(Box::new(move || {
            let _keep = &timer;
            handle.borrow_mut().take();
        })));
        tick_rafs();
        drain_due();
        assert!(slot.borrow().is_none());
    }

    /// A timer that sets another 0 ms timer leaves it for the next drain,
    /// so a self-renewing timer can't hold the main thread in one drain.
    #[test]
    fn a_timer_set_during_a_drain_waits_for_the_next() {
        clear_dispatch_hook();
        let handle = WinitScheduler.after_ms(0, Box::new(|| {
            LOG.with(|l| l.borrow_mut().push("outer"));
            std::mem::forget(WinitScheduler.after_ms(0, Box::new(|| LOG.with(|l| l.borrow_mut().push("inner")))));
        }));
        drain_due();
        assert_eq!(take_log(), vec!["outer"]);
        drain_due();
        assert_eq!(take_log(), vec!["inner"]);
        drop(handle);
    }

    /// With no hook installed, the wrapped closures degrade
    /// to plain dispatch — one thread-local read, no behavior change.
    #[test]
    fn no_hook_installed_is_plain_dispatch() {
        clear_dispatch_hook();
        let handle = WinitScheduler.after_ms(0, Box::new(|| {
            LOG.with(|l| l.borrow_mut().push("cb"));
        }));
        drain_due();
        assert_eq!(take_log(), vec!["cb"]);
        drop(handle);
    }

    /// Regression: a `ScheduleHandle` dropped during THREAD TEARDOWN —
    /// after `MAIN_QUEUE`'s TLS destructor already ran — must not abort.
    /// This is exactly what `std::process::exit` triggers on macOS: the
    /// main thread's TLS destructors run, `runtime_shared::scheduling::
    /// DETACHED_TASKS` drops its parked timer handles, and a plain
    /// `MAIN_QUEUE.with` in `TimerHandle::cancel` panics inside a
    /// destructor → non-unwinding abort of the whole exit. The cancel
    /// uses `try_with` for this reason.
    ///
    /// Reproduction relies on macOS/_tlv_atexit running TLS destructors
    /// in reverse registration order: HOLDER is touched FIRST (destroyed
    /// last), MAIN_QUEUE initializes second (destroyed first), so
    /// HOLDER's drop → `cancel` runs against a destroyed MAIN_QUEUE. On
    /// platforms with a different dtor order the test degrades to a
    /// benign drop — never to a false failure. Without `try_with` this
    /// test aborts the test process.
    #[test]
    fn handle_drop_after_tls_teardown_does_not_abort() {
        thread::Builder::new()
            .name("tls-teardown-repro".into())
            .spawn(|| {
                thread_local! {
                    static HOLDER: RefCell<Vec<Box<dyn ScheduleHandle>>> =
                        const { RefCell::new(Vec::new()) };
                }
                // Register HOLDER's destructor before MAIN_QUEUE exists
                // on this thread.
                HOLDER.with(|_| {});
                // Registers MAIN_QUEUE (timer insert) — its dtor lands
                // after HOLDER's, so it runs first at thread exit.
                let timer = WinitScheduler.after_ms(60_000, Box::new(|| {}));
                let raf = WinitScheduler.raf_loop(Box::new(|| {}));
                HOLDER.with(|h| {
                    h.borrow_mut().push(timer);
                    h.borrow_mut().push(raf);
                });
                // Thread exits holding live handles; drops fire from
                // HOLDER's TLS destructor.
            })
            .expect("spawn repro thread")
            .join()
            .expect("thread exited cleanly (no destructor abort)");
    }
}
