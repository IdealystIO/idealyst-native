//! Robot support shared by components, layouts and navigation.
use runtime_core::{robot, Element};

pub type Id = Option<&'static str>;

/// Parts repeat across instances. Scope a lookup with the component locator.
pub fn part(root: Id, name: &'static str) -> Id {
    root.filter(|_| robot::ENABLED).map(|_| name)
}

/// An explicit item id takes precedence over its local key.
pub(crate) fn keyed(explicit: Id, kind: &str, key: &str) -> Option<std::borrow::Cow<'static, str>> {
    if !robot::ENABLED { return None; }
    Some(explicit.map(Into::into).unwrap_or_else(|| format!("{kind}_{key}").into()))
}

/// Tag an element without adding a layout box.
pub fn tag(element: Element, id: Id) -> Element {
    match id {
        Some(id) => robot::with_test_id(element, id),
        None => element,
    }
}

/// An external loading flag has no request or animator for the runtime to observe.
/// Scope disposal and a change back to idle both release the guard.
pub fn loading(active: impl Fn() -> bool + 'static) {
    if robot::ENABLED {
        runtime_core::effect!({
            if active() {
                let guard = robot::busy_owned();
                runtime_core::on_cleanup(move || drop(guard));
            }
        });
    }
}
