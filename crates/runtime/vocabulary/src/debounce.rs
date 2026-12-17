//! [`Debounce`]: run an action once its triggers have stopped for a delay
//! — an autosave after typing, a search after the last keystroke — with the
//! pending run visible to the robot's settle.
//!
//! # Why it is its own type
//!
//! A debounce written by hand (`after_ms_detached` plus a generation check)
//! is invisible to the robot: timers never count as pending work, because
//! most timers never "finish" in a way a test should wait for (a toast's
//! dismissal, a tooltip's delay, a poll that re-arms itself). So a test
//! that claims a debounced save did NOT happen had to watch a fixed window
//! (CrewForge #3626: a 2 s "no save" window). A `Debounce` holds a robot
//! busy guard from each trigger until its action has run or it is
//! cancelled, so `wait_settled_all()` (and every action's own wait) waits
//! for it, and "nothing was saved" is a settle plus one read.
//!
//! # Contract
//!
//! - [`trigger`](Debounce::trigger) (re)arms the timer: the action runs
//!   once, `delay_ms` after the LAST trigger. Each trigger replaces the
//!   pending run (its timer is cancelled), so twenty keystrokes are one
//!   save.
//! - While a run is pending the debounce is foreground work for the robot,
//!   counted in "everything" and in a component subtree wait (it is held
//!   by the component that triggered it). [`named`](Debounce::named) puts
//!   it under an id a test can wait on by name; [`background`](Debounce::background)
//!   leaves it out of "everything" (only a wait that names it waits).
//! - The guard is held while the action runs and dropped after it, so the
//!   work the action starts (a save request) is already pending when the
//!   debounce stops being.
//! - Dropping the last clone cancels a pending run (and drops its guard).
//!   The timer's callback holds the debounce weakly, so the action may
//!   capture a clone of the debounce without keeping a dropped screen's
//!   timer alive — but a clone captured by the action itself is a cycle:
//!   hold the debounce in the component (or an effect), not in its action.
//! - Without an installed scheduler (SSR, a headless test without one) a
//!   trigger runs the action at once, as `after_ms`'s off-web fallback does.
//! - In a build without the robot the guards are zero-sized no-ops.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use runtime_shared::scheduling::{after_ms, is_scheduler_installed, ScheduledTask};

/// An action that runs once its triggers stop for `delay_ms`, pending to
/// the robot meanwhile. See the module docs. Clones share one debounce.
///
/// ```ignore
/// let save = Debounce::new(AUTOSAVE_MS, move || save_tick.update(|n| n + 1)).named("rule-autosave");
/// effect!({
///     if dirty.get() > 0 {
///         save.trigger();
///     }
/// });
/// ```
#[derive(Clone)]
pub struct Debounce(Rc<Inner>);

struct Inner {
    delay_ms: i32,
    action: RefCell<Box<dyn FnMut()>>,
    name: RefCell<Option<String>>,
    background: Cell<bool>,
    pending: RefCell<Option<Pending>>,
}

/// One armed run: its timer and the robot guard that marks it pending.
struct Pending {
    task: ScheduledTask,
    _busy: crate::robot::Busy,
}

impl Debounce {
    /// A debounce that runs `action` `delay_ms` after its last
    /// [`trigger`](Self::trigger).
    pub fn new(delay_ms: i32, action: impl FnMut() + 'static) -> Self {
        Debounce(Rc::new(Inner {
            delay_ms,
            action: RefCell::new(Box::new(action)),
            name: RefCell::new(None),
            background: Cell::new(false),
            pending: RefCell::new(None),
        }))
    }

    /// Hold the pending run under `id` (like `robot::busy(id)`), so a test
    /// can wait for it by name: `app.wait_settled(&["rule-autosave"])`.
    /// Applies from the next trigger.
    pub fn named(self, id: impl Into<String>) -> Self {
        *self.0.name.borrow_mut() = Some(id.into());
        self
    }

    /// Leave the pending run out of the robot's "everything" wait: only a
    /// wait that names it ([`named`](Self::named)) waits for it. For a
    /// debounce that re-arms on its own (a poll) or one no test asserts
    /// on. Applies from the next trigger.
    pub fn background(self) -> Self {
        self.0.background.set(true);
        self
    }

    /// Arm (or re-arm) the run: the action runs `delay_ms` from now unless
    /// triggered again or cancelled first.
    pub fn trigger(&self) {
        if !is_scheduler_installed() {
            // No timers to wait on: run now, as `after_ms` does off the web.
            self.cancel();
            (self.0.action.borrow_mut())();
            return;
        }
        let busy = match self.0.name.borrow().clone() {
            Some(id) => crate::robot::busy(id),
            None => crate::robot::busy_owned(),
        };
        let busy = if self.0.background.get() { busy.background() } else { busy };
        let weak: Weak<Inner> = Rc::downgrade(&self.0);
        let task = after_ms(self.0.delay_ms, move || {
            if let Some(inner) = weak.upgrade() {
                inner.fire();
            }
        });
        // The new guard is live before the old one drops, so a re-trigger
        // never shows the robot a quiet moment. Dropping the old run's task
        // cancels it; it is not running (a run takes its own task first).
        let old = self.0.pending.borrow_mut().replace(Pending { task, _busy: busy });
        drop(old);
    }

    /// Drop a pending run, if any: its action won't run, and the robot no
    /// longer waits for it.
    pub fn cancel(&self) {
        let old = self.0.pending.borrow_mut().take();
        drop(old);
    }

    /// Whether a run is armed and has not run yet.
    pub fn is_pending(&self) -> bool {
        self.0.pending.borrow().is_some()
    }
}

impl Inner {
    /// The timer fired: run the action, then let the robot see it done.
    fn fire(&self) {
        let Some(Pending { task, _busy: busy }) = self.pending.borrow_mut().take() else { return };
        // This runs inside `task`'s own callback, and dropping a handle
        // whose closure is still on the stack is the web hazard
        // (`ScheduledTask::detach`'s docs): hand it to the runtime, which
        // sweeps it once it has run.
        task.detach();
        (self.action.borrow_mut())();
        drop(busy);
    }
}

impl std::fmt::Debug for Debounce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Debounce")
            .field("delay_ms", &self.0.delay_ms)
            .field("name", &self.0.name.borrow())
            .field("pending", &self.is_pending())
            .finish()
    }
}
