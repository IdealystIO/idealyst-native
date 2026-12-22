//! A server render never runs a view's `on_mount`: "mounted" means realized
//! on a live host, and SSR serializes the tree and drops it (its
//! `HostOutput` is `Document`). Content gated on a flag `on_mount` sets
//! is therefore absent from the static HTML and appears once the
//! hydrating client mounts the view.
//!
//! REGRESSION (#3854): `on_mount` ran during the SSR/SSG render, so a branch
//! gated on its flag was already in the exported page, and an app had to
//! reach for `cfg!(target_arch = "wasm32")` to keep work client-only.

use std::cell::Cell;
use std::rc::Rc;

use runtime_vocabulary::glue::{text, view, IntoElement};
use runtime_world::signal;

#[test]
fn regression_on_mount_runs_during_ssr() {
    let ran = Rc::new(Cell::new(false));
    let seen = ran.clone();
    let html = backend_ssr::newcore::render_to_string(move || {
        let live = signal(false);
        let label = move || if live.get() { "client only" } else { "placeholder" }.to_string();
        view(vec![text(label).into_element()])
            .on_mount(move |_h| {
                seen.set(true);
                live.set(true);
            })
            .into_element()
    });
    assert!(!ran.get(), "on_mount must not run on the server");
    assert!(html.contains("placeholder"), "{html}");
    assert!(!html.contains("client only"), "{html}");
}
