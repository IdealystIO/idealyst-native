//! Work that must wait for a backend's next layout pass.
//!
//! A backend whose layout runs later than the tree mutation (a queued pass
//! on the next run-loop turn or frame) cannot answer a request that
//! depends on the new geometry at the moment it is made. The navigator's
//! scroll restore is the case that needs it: a scroller clamps an offset
//! to the content it has NOW, which is still the outgoing screen's until
//! the pass lays the incoming one out, so a restore written right after
//! the commit lands short.
//!
//! Such a backend implements `LifecycleOps::after_next_layout_pass` by
//! [`queue`]ing the callback and calls [`run_queued`] once its pass has
//! applied the frames (after any backend borrow is released, since the
//! callbacks re-enter it). Backends that lay out synchronously keep the
//! trait default, which needs none of this.

use std::cell::RefCell;

runtime_tls::thread_local! {
    static QUEUED: RefCell<Vec<Box<dyn FnOnce()>>> = const { RefCell::new(Vec::new()) };
}

/// Hold `f` until the backend next calls [`run_queued`].
pub fn queue(f: Box<dyn FnOnce()>) {
    QUEUED.with(|q| q.borrow_mut().push(f));
}

/// Run every callback queued so far, oldest first. Callbacks queued while
/// these run wait for the NEXT pass: they asked about a layout that has
/// not happened yet.
pub fn run_queued() {
    let batch = QUEUED.with(|q| std::mem::take(&mut *q.borrow_mut()));
    for f in batch {
        f();
    }
}

/// Whether anything is waiting. A backend can skip the work of reaching
/// its drain point when nothing is.
pub fn has_queued() -> bool {
    QUEUED.with(|q| !q.borrow().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[test]
    fn queued_work_runs_once_in_order_at_the_drain() {
        let log = Rc::new(RefCell::new(Vec::new()));
        for i in 0..3 {
            let log = log.clone();
            queue(Box::new(move || log.borrow_mut().push(i)));
        }
        assert!(log.borrow().is_empty(), "nothing runs before the pass");
        assert!(has_queued());
        run_queued();
        assert_eq!(*log.borrow(), [0, 1, 2]);
        run_queued();
        assert_eq!(*log.borrow(), [0, 1, 2], "each callback runs once");
        assert!(!has_queued());
    }

    #[test]
    fn work_queued_during_a_drain_waits_for_the_next_pass() {
        let log = Rc::new(RefCell::new(Vec::new()));
        {
            let log = log.clone();
            queue(Box::new(move || {
                log.borrow_mut().push("first");
                let log = log.clone();
                queue(Box::new(move || log.borrow_mut().push("second")));
            }));
        }
        run_queued();
        assert_eq!(*log.borrow(), ["first"]);
        run_queued();
        assert_eq!(*log.borrow(), ["first", "second"]);
    }
}
