//! A view's `on_mount` runs where the view is realized on a live host and
//! nowhere else: "mounted" means shown, as React's `useEffect` runs only in
//! the browser. A host that serializes the tree and drops it (SSR, email)
//! is a `HostOutput::Document` host, and the view handler skips the hooks
//! there (`backend-ssr`'s `tests/on_mount.rs` covers that half: the
//! output kind is an associated const, so the recording mock is always
//! live). `bind` and `on_handle` receivers get the handle on every host.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::harness;
use runtime_scene::realize;
use runtime_vocabulary::glue::{view, IntoElement};

fn mount_order() -> Vec<&'static str> {
    let h = harness();
    let order: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let (a, b, c) = (order.clone(), order.clone(), order.clone());
    let _realized = h.world.enter(|| {
        let r: runtime_shared::Ref<runtime_shared::ViewHandle> = runtime_shared::Ref::new();
        let el = view(Vec::new())
            .on_mount(move |_h| a.borrow_mut().push(if r.get().is_some() { "mount 1, after bind" } else { "mount 1" }))
            .bind(r)
            .on_mount(move |_h| b.borrow_mut().push("mount 2"))
            .into_element();
        let realized = realize(&h.backend, &h.registry, el);
        if r.get().is_some() {
            c.borrow_mut().push("bound");
        }
        realized
    });
    let seen = order.borrow().clone();
    seen
}

/// The hooks run in chain order, after `bind` filled its `Ref` even when
/// chained before it.
#[test]
fn on_mount_runs_on_a_live_host_after_bind() {
    assert_eq!(mount_order(), vec!["mount 1, after bind", "mount 2", "bound"]);
}
