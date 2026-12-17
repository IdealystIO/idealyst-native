//! #3625 (CrewForge): a lazy chunk on its way is pending work for the
//! robot's settle, so a client can tell a deep link that stopped short for
//! good from one still waiting on a navigator to mount.
//!
//! `open_link` answers how far the link got; a client resumes it while
//! nested navigators mount. A link meant to stop short (a retired URL that
//! resolves to an area's root) never completes, and the client used to
//! poll until its whole timeout. Now the client stops once the app has
//! settled and a resume moves the link no further — which is only sound if
//! "settled" covers the loads that would mount the next navigator. A data
//! fetch already counts (a `net` request); a `#[component(lazy)]` chunk
//! did not. Own binary: busy guards are process-wide.
#![cfg(feature = "robot")]

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use host_mock::Harness;
use runtime_scene::Element;
use runtime_shared::__serde_json::{self as serde_json, json, Value};
use runtime_shared::primitives::navigator::Route;
use runtime_vocabulary::builders::{stack_navigator, swap_navigator, text, view};
use runtime_vocabulary::glue::primitives::lazy::{lazy_split, LazyBodyThunk, LazyFuture};
use runtime_vocabulary::glue::IntoElement as _;
use runtime_vocabulary::robot::bridge::invoke_command;
use runtime_vocabulary::robot::NOT_SETTLED;

const HOME: Route<()> = Route::new("home", "/");
const PROJECTS: Route<()> = Route::new("projects", "/projects");
const LIST: Route<()> = Route::new("list", "");
const PROJECT: Route<()> = Route::new("project", "/:id");
const OVERVIEW: Route<()> = Route::new("overview", "");
const SCHEDULE: Route<()> = Route::new("schedule", "/schedule");

/// A robot-driven harness: `settle` flushes the world, as every real
/// transport's driver env does.
fn harness() -> Harness {
    runtime_vocabulary::robot::Robot::new().reset();
    host_mock::pump::install_executor();
    let h = Harness::new();
    let (enter_world, flush_world) = (h.world.clone(), h.world.clone());
    runtime_vocabulary::robot::install_driver_env(move |f| enter_world.enter(|| f()), move || flush_world.flush());
    h
}

fn leaf(label: &'static str) -> impl Fn(()) -> Element + 'static {
    move |_| view().child(text().content(label)).build()
}

struct Gate(Rc<Cell<bool>>);
impl Future for Gate {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.0.get() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

/// A lazy chunk whose load lands when `ready` is set and the executor is
/// pumped — the web shape of `#[component(lazy)]`.
fn lazy_chunk(ready: Rc<Cell<bool>>, body: impl Fn() -> Element + Clone + 'static) -> Element {
    lazy_split(move || -> LazyFuture {
        let ready = ready.clone();
        let body = body.clone();
        Box::pin(async move {
            Gate(ready).await;
            Ok(Box::new(move || body()) as LazyBodyThunk)
        })
    })
    .placeholder(|| text().content("LOADING").build())
    .into_element()
}

/// Root swap HOME | PROJECTS; PROJECTS is a lazy chunk holding a stack
/// LIST | PROJECT(`/:id`); PROJECT is a second lazy chunk holding a swap
/// OVERVIEW | SCHEDULE.
fn lazy_app(chunk1: Rc<Cell<bool>>, chunk2: Rc<Cell<bool>>) -> Element {
    let project = move |_: ()| {
        lazy_chunk(chunk2.clone(), || {
            swap_navigator(&OVERVIEW).screen(OVERVIEW, leaf("OVERVIEW")).screen(SCHEDULE, leaf("SCHEDULE")).build()
        })
    };
    swap_navigator(&HOME)
        .screen(HOME, leaf("HOME"))
        .screen(PROJECTS, move |_| {
            let project = project.clone();
            lazy_chunk(chunk1.clone(), move || {
                stack_navigator(&LIST).screen(LIST, leaf("LIST")).screen(PROJECT, project.clone()).build()
            })
        })
        .build()
}

fn open_link(args: Value) -> Value {
    serde_json::from_str(&invoke_command("open_link", &args).unwrap()).unwrap()
}

/// In process, `wait_settled` is one look.
fn settled() -> Result<String, String> {
    invoke_command("wait_settled", &json!({}))
}

fn land(h: &Harness) {
    h.world.flush();
    host_mock::pump::pump_tasks();
    h.world.flush();
}

#[test]
fn regression_a_lazy_chunk_on_its_way_keeps_the_app_unsettled_until_the_link_can_move_no_further() {
    let h = harness();
    let (c1, c2) = (Rc::new(Cell::new(false)), Rc::new(Cell::new(false)));
    let _realized = h.mount(lazy_app(c1.clone(), c2.clone()));
    h.flush();
    assert!(settled().is_ok(), "nothing loading at rest");

    // `bogus` matches no screen: the link stops short at `/projects/7` by
    // design, but only once both chunks are in can anyone tell.
    let url = "myapp://projects/7/bogus";
    assert_eq!(open_link(json!({ "url": url }))["reached"], "/projects");
    let err = settled().unwrap_err();
    assert!(err.starts_with(NOT_SETTLED) && err.contains("component work"), "the first chunk is loading: {err}");

    c1.set(true);
    land(&h);
    assert_eq!(open_link(json!({ "url": url, "resume": true }))["reached"], "/projects/7");
    assert!(settled().is_err(), "the project's chunk is loading");

    c2.set(true);
    land(&h);
    // The project's swap mounts on its index: this resume moves nothing
    // (`routed` is per call), and nothing is left to load.
    let last = open_link(json!({ "url": url, "resume": true }));
    assert_eq!(last, json!({ "reached": "/projects/7", "complete": false, "routed": false }));
    assert_eq!(settled().as_deref(), Ok("{\"waited_ms\":0}"), "every chunk is in: the stop-short is final");
    assert_eq!(open_link(json!({ "url": url, "resume": true })), last, "and a resume moves it no further");
}
