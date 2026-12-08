//! The responder-chain rule for one touch, as data: who owns it, who
//! observes it, and who hears each event.
//!
//! Every backend realizes the same dispatch contract (see the
//! [module docs](super)): a `Began` walks deepest-first until a handler
//! consumes it, and handlers that answer [`TouchResponse::observe`] become
//! observers that are offered every later event first and may take the
//! touch over. A backend whose hit-testing and delivery run in its own code
//! (a GPU scene, a test host) drives a [`TouchRouter`] and gets that
//! contract for free; a backend whose toolkit does the walk (DOM bubbling,
//! UIKit's responder chain) implements the same steps around its native
//! delivery and uses these tests as the specification.
//!
//! The router never calls a handler itself. It asks the backend to deliver
//! through a closure, so the backend keeps its own per-node coordinate
//! conversion and its own handler storage.

use super::{TouchId, TouchPhase, TouchResponse};

/// One touch's routing state.
#[derive(Clone, Debug, PartialEq)]
pub struct TouchRoute<N> {
    /// The node whose handler consumed the `Began`, or took the touch over.
    pub owner: Option<N>,
    /// Nodes that observe the touch, deepest first.
    pub observers: Vec<N>,
}

/// What [`TouchRouter::begin`] decided for a `Began`.
#[derive(Clone, Debug, PartialEq)]
pub struct BeganOutcome<N> {
    /// The node that consumed the `Began`, if any.
    pub owner: Option<N>,
    /// Did the owner also claim (preempt native scrollers)?
    pub claim: bool,
    /// Nodes that answered with [`TouchResponse::observe`], deepest first.
    /// Never includes the owner, nor any node above it.
    pub observers: Vec<N>,
}

impl<N> BeganOutcome<N> {
    /// Does any handler still want this touch's later events? A backend
    /// that only tracks touches someone listens to drops it when not.
    pub fn is_live(&self) -> bool {
        self.owner.is_some() || !self.observers.is_empty()
    }
}

/// What [`TouchRouter::route`] decided for a post-`Began` event.
#[derive(Clone, Debug, PartialEq)]
pub struct RoutedOutcome<N> {
    /// The observer that consumed this event and so owns the touch from now
    /// on. The backend moves its delivery guarantee there (web: pointer
    /// capture).
    pub took_over: Option<N>,
    /// Nodes that were sent `Cancelled` because of the takeover: the
    /// previous owner, then the other observers.
    pub cancelled: Vec<N>,
    /// Did the node that handled the event as owner claim?
    pub claim: bool,
    /// Was the event consumed by the owner (old or new)?
    pub consumed: bool,
}

/// Per-touch routing for a backend that walks the chain itself.
///
/// `N` is the backend's node handle. Touches are keyed by [`TouchId`]; a
/// route is dropped when its `Ended` / `Cancelled` has been delivered.
#[derive(Debug)]
pub struct TouchRouter<N> {
    routes: Vec<(TouchId, TouchRoute<N>)>,
}

impl<N> Default for TouchRouter<N> {
    fn default() -> Self {
        Self { routes: Vec::new() }
    }
}

impl<N: Clone + PartialEq> TouchRouter<N> {
    pub fn new() -> Self {
        Self::default()
    }

    /// The live route for `id`, if any handler still hears it.
    pub fn route_of(&self, id: TouchId) -> Option<&TouchRoute<N>> {
        self.routes.iter().find(|(i, _)| *i == id).map(|(_, r)| r)
    }

    /// Run a `Began` up `chain` (deepest node first, only nodes with a
    /// handler). `deliver` hands the event to one node's handler and
    /// returns its reply. The walk stops at the first node that consumes;
    /// unconsumed observers below it are recorded. A route is kept only if
    /// someone owns or observes the touch.
    ///
    /// A `Began` for an id that already has a route (a backend that lost
    /// the previous touch's end) replaces it.
    pub fn begin(
        &mut self,
        id: TouchId,
        chain: impl IntoIterator<Item = N>,
        mut deliver: impl FnMut(&N) -> TouchResponse,
    ) -> BeganOutcome<N> {
        self.routes.retain(|(i, _)| *i != id);
        let mut out = BeganOutcome { owner: None, claim: false, observers: Vec::new() };
        for node in chain {
            let r = deliver(&node);
            if r.consumed {
                out.claim = r.claim;
                out.owner = Some(node);
                break;
            }
            if r.observe {
                out.observers.push(node);
            }
        }
        if out.is_live() {
            self.routes.push((
                id,
                TouchRoute { owner: out.owner.clone(), observers: out.observers.clone() },
            ));
        }
        out
    }

    /// Deliver a post-`Began` event (`Moved`, `Ended` or `Cancelled`).
    /// Observers hear it first, deepest first; the first that consumes takes
    /// the touch over, and the previous owner and the other observers get
    /// `Cancelled` instead (`deliver` is called with that phase). Otherwise
    /// the owner hears it as usual. On `Ended` / `Cancelled` the route ends.
    ///
    /// An id with no route (nobody owns or observes it) delivers nothing.
    pub fn route(
        &mut self,
        id: TouchId,
        phase: TouchPhase,
        mut deliver: impl FnMut(&N, TouchPhase) -> TouchResponse,
    ) -> RoutedOutcome<N> {
        let mut out =
            RoutedOutcome { took_over: None, cancelled: Vec::new(), claim: false, consumed: false };
        let Some(pos) = self.routes.iter().position(|(i, _)| *i == id) else {
            return out;
        };
        let ends = matches!(phase, TouchPhase::Ended | TouchPhase::Cancelled);
        // Take the route out while handlers run: a handler may start or end
        // another touch on this router (re-entrant dispatch), and must not
        // see this one half-updated.
        let (_, route) = self.routes.remove(pos);
        let TouchRoute { owner, observers } = route;

        let mut taker: Option<(usize, TouchResponse)> = None;
        for (k, node) in observers.iter().enumerate() {
            let r = deliver(node, phase);
            // A `Cancelled` cannot be taken over: the touch is gone, and the
            // consuming reply only means "that was mine".
            if r.consumed && phase != TouchPhase::Cancelled {
                taker = Some((k, r));
                break;
            }
        }

        match taker {
            Some((k, r)) => {
                let new_owner = observers[k].clone();
                if let Some(old) = &owner {
                    deliver(old, TouchPhase::Cancelled);
                    out.cancelled.push(old.clone());
                }
                for (j, node) in observers.iter().enumerate() {
                    // Observers before `k` already heard this event and
                    // passed; after `k` never heard it. Both lose the touch.
                    if j != k {
                        deliver(node, TouchPhase::Cancelled);
                        out.cancelled.push(node.clone());
                    }
                }
                out.claim = r.claim;
                out.consumed = true;
                out.took_over = Some(new_owner.clone());
                if !ends {
                    self.routes.push((
                        id,
                        TouchRoute { owner: Some(new_owner), observers: Vec::new() },
                    ));
                }
            }
            None => {
                if let Some(node) = &owner {
                    let r = deliver(node, phase);
                    out.claim = r.claim;
                    out.consumed = r.consumed;
                }
                if !ends {
                    self.routes.push((id, TouchRoute { owner, observers }));
                }
            }
        }
        out
    }

    /// Forget every route that involves `node` (it was destroyed under the
    /// finger). Its handler gets nothing more; a touch it owned keeps its
    /// observers.
    pub fn forget(&mut self, node: &N) {
        for (_, r) in &mut self.routes {
            if r.owner.as_ref() == Some(node) {
                r.owner = None;
            }
            r.observers.retain(|n| n != node);
        }
        self.routes.retain(|(_, r)| r.owner.is_some() || !r.observers.is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const T: TouchId = TouchId(1);

    /// A chain of named nodes whose replies are scripted per phase.
    struct Script {
        log: RefCell<Vec<String>>,
    }

    impl Script {
        fn new() -> Self {
            Self { log: RefCell::new(Vec::new()) }
        }
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut *self.log.borrow_mut())
        }
        fn hear(&self, node: &str, phase: TouchPhase) {
            self.log.borrow_mut().push(format!("{node}:{phase:?}"));
        }
    }

    /// The #683 shape: a long-press observer (`lp`) under a tap view
    /// (`row`) that consumes. A short press reaches the row; the observer
    /// hears it but never takes it.
    #[test]
    fn regression_683_observer_lets_an_ancestor_own_a_short_press() {
        let s = Script::new();
        let mut r = TouchRouter::new();
        let began = r.begin(T, ["lp", "row"], |n| {
            s.hear(n, TouchPhase::Began);
            if *n == "lp" { TouchResponse::OBSERVED } else { TouchResponse::CONSUMED }
        });
        assert_eq!(began.owner, Some("row"));
        assert_eq!(began.observers, vec!["lp"]);
        assert_eq!(s.take(), ["lp:Began", "row:Began"]);

        let ended = r.route(T, TouchPhase::Ended, |n, p| {
            s.hear(n, p);
            if *n == "lp" { TouchResponse::OBSERVED } else { TouchResponse::CONSUMED }
        });
        assert_eq!(ended.took_over, None);
        assert!(ended.consumed);
        assert_eq!(s.take(), ["lp:Ended", "row:Ended"]);
        assert!(r.route_of(T).is_none(), "the route ends with the touch");
    }

    /// A held press: the observer consumes once it recognizes, takes the
    /// touch, and the ancestor gets `Cancelled` in place of the event.
    #[test]
    fn regression_683_observer_that_consumes_takes_over_and_cancels_the_owner() {
        let s = Script::new();
        let mut r = TouchRouter::new();
        r.begin(T, ["lp", "row"], |n| {
            if *n == "lp" { TouchResponse::OBSERVED } else { TouchResponse::CONSUMED }
        });
        let moved = r.route(T, TouchPhase::Moved, |n, p| {
            s.hear(n, p);
            if *n == "lp" && p == TouchPhase::Moved { TouchResponse::CLAIMED } else { TouchResponse::CONSUMED }
        });
        assert_eq!(moved.took_over, Some("lp"));
        assert_eq!(moved.cancelled, vec!["row"]);
        assert!(moved.claim, "the new owner's claim is honoured");
        assert_eq!(s.take(), ["lp:Moved", "row:Cancelled"]);
        assert_eq!(r.route_of(T), Some(&TouchRoute { owner: Some("lp"), observers: vec![] }));

        // Later events go to the new owner only.
        r.route(T, TouchPhase::Ended, |n, p| {
            s.hear(n, p);
            TouchResponse::CONSUMED
        });
        assert_eq!(s.take(), ["lp:Ended"]);
    }

    /// Takeover on the final event: the owner gets `Cancelled`, not `Ended`,
    /// so a tap never fires for a press a long-press recognized.
    #[test]
    fn takeover_on_ended_cancels_the_owner_instead_of_ending_it() {
        let s = Script::new();
        let mut r = TouchRouter::new();
        r.begin(T, ["lp", "row"], |n| {
            if *n == "lp" { TouchResponse::OBSERVED } else { TouchResponse::CONSUMED }
        });
        let ended = r.route(T, TouchPhase::Ended, |n, p| {
            s.hear(n, p);
            TouchResponse::CONSUMED
        });
        assert_eq!(ended.took_over, Some("lp"));
        assert_eq!(s.take(), ["lp:Ended", "row:Cancelled"]);
        assert!(r.route_of(T).is_none());
    }

    /// An observer with nobody above it to own the touch still hears the
    /// whole touch: a lone long-press must keep working.
    #[test]
    fn observers_without_an_owner_keep_hearing_the_touch() {
        let s = Script::new();
        let mut r = TouchRouter::new();
        let began = r.begin(T, ["lp", "plain"], |n| {
            if *n == "lp" { TouchResponse::OBSERVED } else { TouchResponse::IGNORED }
        });
        assert_eq!(began.owner, None);
        assert!(began.is_live());
        r.route(T, TouchPhase::Moved, |n, p| {
            s.hear(n, p);
            TouchResponse::OBSERVED
        });
        r.route(T, TouchPhase::Ended, |n, p| {
            s.hear(n, p);
            TouchResponse::OBSERVED
        });
        assert_eq!(s.take(), ["lp:Moved", "lp:Ended"]);
    }

    /// Nothing observes unless it opts in: a consuming `Began` stops the
    /// walk exactly as before, so a button under a row still swallows the
    /// row's tap.
    #[test]
    fn a_consuming_began_stops_the_walk_and_records_no_observers() {
        let s = Script::new();
        let mut r = TouchRouter::new();
        let began = r.begin(T, ["button", "row"], |n| {
            s.hear(n, TouchPhase::Began);
            TouchResponse::CONSUMED
        });
        assert_eq!(began.owner, Some("button"));
        assert!(began.observers.is_empty());
        assert_eq!(s.take(), ["button:Began"], "the row never hears it");
    }

    /// An observer above the owner is impossible: the walk stops at the
    /// consumer, so nothing past it hears the `Began` at all.
    #[test]
    fn observers_are_only_below_the_owner() {
        let mut r = TouchRouter::new();
        let began = r.begin(T, ["tap", "lp_above"], |n| {
            if *n == "tap" { TouchResponse::CONSUMED } else { TouchResponse::OBSERVED }
        });
        assert!(began.observers.is_empty());
    }

    /// `observe` on a consumed reply is ignored: that handler owns.
    #[test]
    fn consuming_and_observing_together_means_owning() {
        let mut r = TouchRouter::new();
        let began = r.begin(T, ["x"], |_| TouchResponse { consumed: true, claim: false, observe: true });
        assert_eq!(began.owner, Some("x"));
        assert!(began.observers.is_empty());
        assert!(!TouchResponse { consumed: true, claim: false, observe: true }.observes());
        assert!(TouchResponse::OBSERVED.observes());
    }

    /// Two observers: the deeper one hears first; the outer one taking over
    /// cancels both the owner and the deeper observer that passed.
    #[test]
    fn the_outer_observer_taking_over_cancels_the_inner_one_too() {
        let s = Script::new();
        let mut r = TouchRouter::new();
        r.begin(T, ["inner", "outer", "row"], |n| match *n {
            "row" => TouchResponse::CONSUMED,
            _ => TouchResponse::OBSERVED,
        });
        let moved = r.route(T, TouchPhase::Moved, |n, p| {
            s.hear(n, p);
            match (*n, p) {
                ("outer", TouchPhase::Moved) => TouchResponse::CONSUMED,
                _ => TouchResponse::OBSERVED,
            }
        });
        assert_eq!(moved.took_over, Some("outer"));
        assert_eq!(s.take(), ["inner:Moved", "outer:Moved", "row:Cancelled", "inner:Cancelled"]);
    }

    /// A `Cancelled` from the platform reaches everyone and cannot be
    /// taken over.
    #[test]
    fn a_platform_cancel_reaches_observers_and_owner() {
        let s = Script::new();
        let mut r = TouchRouter::new();
        r.begin(T, ["lp", "row"], |n| {
            if *n == "lp" { TouchResponse::OBSERVED } else { TouchResponse::CONSUMED }
        });
        let c = r.route(T, TouchPhase::Cancelled, |n, p| {
            s.hear(n, p);
            TouchResponse::CONSUMED
        });
        assert_eq!(c.took_over, None);
        assert_eq!(s.take(), ["lp:Cancelled", "row:Cancelled"]);
        assert!(r.route_of(T).is_none());
    }

    /// A touch nobody owns or observes leaves no route behind, and its
    /// later events deliver nothing.
    #[test]
    fn an_unheard_touch_keeps_no_route() {
        let mut r: TouchRouter<&str> = TouchRouter::new();
        let began = r.begin(T, ["a", "b"], |_| TouchResponse::IGNORED);
        assert!(!began.is_live());
        assert!(r.route_of(T).is_none());
        let mut heard = false;
        r.route(T, TouchPhase::Ended, |_, _| {
            heard = true;
            TouchResponse::CONSUMED
        });
        assert!(!heard);
    }

    #[test]
    fn forgetting_a_destroyed_owner_keeps_its_observers() {
        let mut r = TouchRouter::new();
        r.begin(T, ["lp", "row"], |n| {
            if *n == "lp" { TouchResponse::OBSERVED } else { TouchResponse::CONSUMED }
        });
        r.forget(&"row");
        assert_eq!(r.route_of(T), Some(&TouchRoute { owner: None, observers: vec!["lp"] }));
        r.forget(&"lp");
        assert!(r.route_of(T).is_none());
    }

    #[test]
    fn or_folds_two_replies() {
        let r = TouchResponse::OBSERVED.or(TouchResponse::CONSUMED);
        assert!(r.consumed && r.observe && !r.observes());
        assert_eq!(
            TouchResponse::IGNORED.or(TouchResponse::IGNORED).observe,
            false
        );
    }
}
