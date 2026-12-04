//! A callback an AppKit observer defers to the next turn runs only if the
//! observer is still registered by then.
//!
//! The observers in `imp/callbacks.rs` (scroll offset, frame and bounds
//! notifications, key-value changes, end of travel) receive AppKit's
//! notification synchronously, mid layout or mid scroll, and defer their
//! callback a turn with `schedule_microtask` so the runtime is never
//! re-entered there. Removing an observer stops new notifications, but a
//! turn already queued still ran its callback — into a component that had
//! just been torn down. A virtualized `Table` rebuilt or left while its
//! scroll view settled took a scrollport report after its scope was gone,
//! and its `stage_set` on a disposed signal aborted the app (LumiTask #438).
//!
//! So each observer target owns a [`Liveness`], cleared when the observer
//! is removed ([`Liveness::retire`]) or freed (`Drop`), and its deferred
//! turns go through [`defer_while`], which checks it when the turn runs.
//! Un-gated so the tests run from any host; the AppKit half is macos-only.

use std::cell::Cell;
use std::rc::Rc;

/// Whether an observer is still registered. Owned by the observer target;
/// the turns it defers hold a [`Liveness::token`].
pub(crate) struct Liveness(Rc<Cell<bool>>);

impl Liveness {
    pub(crate) fn new() -> Self {
        Liveness(Rc::new(Cell::new(true)))
    }

    /// What a deferred turn checks.
    pub(crate) fn token(&self) -> Rc<Cell<bool>> {
        self.0.clone()
    }

    /// The observer was removed: a turn already queued does nothing.
    pub(crate) fn retire(&self) {
        self.0.set(false);
    }
}

impl Drop for Liveness {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// Queue `f` with `schedule`; when the turn runs, `f` runs only while
/// `live` still holds.
pub(crate) fn defer_while(
    live: &Rc<Cell<bool>>,
    schedule: impl FnOnce(Box<dyn FnOnce()>),
    f: impl FnOnce() + 'static,
) {
    let live = live.clone();
    schedule(Box::new(move || {
        if live.get() {
            f();
        }
    }));
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    type Queue = Rc<RefCell<Vec<Box<dyn FnOnce()>>>>;

    fn queue() -> (Queue, impl Fn(Box<dyn FnOnce()>)) {
        let q: Queue = Rc::default();
        let push = {
            let q = q.clone();
            move |f: Box<dyn FnOnce()>| q.borrow_mut().push(f)
        };
        (q, push)
    }

    fn run(q: &Queue) {
        let turns: Vec<_> = q.borrow_mut().drain(..).collect();
        for f in turns {
            f();
        }
    }

    #[test]
    fn a_turn_queued_while_live_runs() {
        let (q, push) = queue();
        let live = Liveness::new();
        let ran = Rc::new(Cell::new(false));
        let r = ran.clone();
        defer_while(&live.token(), &push, move || r.set(true));
        run(&q);
        assert!(ran.get());
    }

    /// LumiTask #438: the scrollport report queued as the table's scroll
    /// view settled ran after the table — and the signal it writes — were
    /// gone, and the stale write aborted the app.
    #[test]
    fn regression_a_turn_queued_before_the_observer_is_removed_does_nothing() {
        let (q, push) = queue();
        let live = Liveness::new();
        let ran = Rc::new(Cell::new(false));
        let r = ran.clone();
        defer_while(&live.token(), &push, move || r.set(true));
        live.retire();
        run(&q);
        assert!(!ran.get());
    }

    #[test]
    fn freeing_the_observer_retires_it_too() {
        let (q, push) = queue();
        let live = Liveness::new();
        let ran = Rc::new(Cell::new(false));
        let r = ran.clone();
        defer_while(&live.token(), &push, move || r.set(true));
        drop(live);
        run(&q);
        assert!(!ran.get());
    }
}
