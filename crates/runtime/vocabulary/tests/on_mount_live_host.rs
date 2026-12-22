//! A view's `on_mount` runs where the view is realized on a live host and
//! nowhere else: "mounted" means shown, as React's `useEffect` runs only in
//! the browser. A host that serializes the tree and drops it (SSR, email)
//! says so with `ViewOps::runs_mount_hooks`, and the view handler skips the
//! hooks there; `bind` and `on_handle` receivers still get the handle.
//! The server-render half is `backend-ssr`'s `tests/on_mount.rs`.

use std::cell::RefCell;
use std::rc::Rc;

use host_mock::harness;
use runtime_scene::realize;
use runtime_vocabulary::glue::{view, IntoElement};

fn mount_order(live: bool) -> Vec<&'static str> {
    let h = harness();
    h.shared.runs_mount_hooks.set(live);
    let order: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let (a, b, c) = (order.clone(), order.clone(), order.clone());
    let _realized = h.world.enter(|| {
        let r: runtime_shared::Ref<runtime_shared::ViewHandle> = runtime_shared::Ref::new();
        let el = view(Vec::new())
            .on_mount(move |_h| a.borrow_mut().push("mount 1"))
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

#[test]
fn on_mount_runs_on_a_live_host_after_bind() {
    assert_eq!(mount_order(true), vec!["mount 1", "mount 2", "bound"]);
}

#[test]
fn on_mount_is_skipped_where_the_host_does_not_run_mount_hooks() {
    assert_eq!(mount_order(false), vec!["bound"], "bind still gets the handle; no hook runs");
}
