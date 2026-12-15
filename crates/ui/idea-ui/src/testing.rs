//! Robot support shared by components, layouts and navigation.
use runtime_core::{
    animation::{Animator, AnimatorFactory, Sample},
    robot, Element,
};
use std::{cell::RefCell, collections::HashSet, time::Duration};

pub type Id = Option<&'static str>;

/// Primitive ids are static. Intern each distinct part once across remounts.
/// Use bounded, stable keys (never a row's contents or a frame counter).
pub fn part(id: Id, name: &str) -> Id {
    if !robot::ENABLED {
        return None;
    }
    let key = format!("{}_{name}", id?);
    runtime_tls::thread_local! {
        static IDS: RefCell<HashSet<&'static str>> = RefCell::new(HashSet::new());
    }
    Some(IDS.with(|ids| {
        let mut ids = ids.borrow_mut();
        if let Some(id) = ids.get(key.as_str()) {
            return *id;
        }
        let id: &'static str = key.leak();
        ids.insert(id);
        id
    }))
}

/// Tag an element without adding a layout box.
pub fn tag(element: Element, id: Id) -> Element {
    match id {
        Some(id) => robot::with_test_id(element, id),
        None => element,
    }
}

/// Scope disposal and a change back to idle both release the guard.
pub fn loading(id: Id, active: impl Fn() -> bool + 'static) {
    if let Some(id) = id.filter(|_| robot::ENABLED) {
        runtime_core::effect!({
            if active() {
                let guard = robot::busy(id);
                runtime_core::on_cleanup(move || drop(guard));
            }
        });
    }
}

/// Host-driven style transitions and Presence expose their duration only.
/// A reversal cancels the previous timer with its effect scope.
pub fn transition<T: Clone + PartialEq + 'static>(
    id: Id,
    parts: &'static [&'static str],
    ms: u32,
    enter: bool,
    state: impl Fn() -> T + 'static,
) {
    let Some(id) = id.filter(|_| robot::ENABLED && ms > 0) else {
        return;
    };
    let ids = std::iter::once(id)
        .chain(parts.iter().filter_map(|p| part(Some(id), p)))
        .collect();
    observe(ids, enter, move || (state(), ms));
}

/// Changing the motion preference alone does not move an icon. Only a
/// changed transform starts the timer, and reduced motion cancels it.
pub(crate) fn transform_transition<T: Clone + PartialEq + 'static>(
    id: Id,
    ms: u32,
    transform: impl Fn() -> T + 'static,
) {
    let Some(id) = id.filter(|_| robot::ENABLED) else { return };
    let transform = runtime_core::memo(transform);
    let previous = RefCell::new(transform.get());
    runtime_core::effect!({
        let reduced = runtime_core::reduce_motion().get();
        let next = transform.get();
        if *previous.borrow() != next {
            previous.replace(next);
            if !reduced {
                hold_for(&[id], ms);
            }
        }
    });
}

fn hold_for(ids: &[&'static str], ms: u32) {
    let guards = ids.iter().copied().map(robot::busy).collect::<Vec<_>>();
    runtime_core::after_ms_scoped(ms.min(i32::MAX as u32) as i32, move || drop(guards));
}

/// A selection change animates only the old and new items. Explicit item
/// ids are independent of the parent naming convention.
pub(crate) fn selection(root: Id, item: Id, state: impl Fn() -> (bool, u32) + 'static) {
    if robot::ENABLED && (root.is_some() || item.is_some()) {
        observe(root.into_iter().chain(item).collect(), false, state);
    }
}

fn observe<T: Clone + PartialEq + 'static>(
    ids: Vec<&'static str>,
    enter: bool,
    state: impl Fn() -> (T, u32) + 'static,
) {
    let state = runtime_core::memo(state);
    let first = std::cell::Cell::new(true);
    runtime_core::effect!({
        let (_, ms) = state.get();
        if (!first.replace(false) || enter) && ms != 0 {
            hold_for(&ids, ms);
        }
    });
}

/// Keep guards on the actual finite animator. Completion, replacement,
/// cancellation and teardown all drop it, including springs with no deadline.
pub(crate) fn tracked(
    id: Id,
    name: &'static str,
    factory: impl AnimatorFactory<f32>,
) -> impl AnimatorFactory<f32> {
    struct Tracked<F>(Id, Id, F);
    struct Running {
        inner: Box<dyn Animator<f32>>,
        _root: robot::Busy,
        _part: Option<robot::Busy>,
    }
    impl Animator<f32> for Running {
        fn sample(&mut self, dt: Duration) -> Sample<f32> {
            self.inner.sample(dt)
        }
    }
    impl<F: AnimatorFactory<f32>> AnimatorFactory<f32> for Tracked<F> {
        fn build(self, current: f32, velocity: f32) -> Box<dyn Animator<f32>> {
            let inner = self.2.build(current, velocity);
            match self.0 {
                Some(id) if robot::ENABLED => Box::new(Running {
                    inner,
                    _root: robot::busy(id),
                    _part: self.1.map(robot::busy),
                }),
                _ => inner,
            }
        }
    }
    Tracked(id, part(id, name), factory)
}
