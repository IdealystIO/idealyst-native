//! Lazy chunk-boundary behavior (`handlers/lazy.rs`), exercised against
//! the recording `host-mock` harness with its manually-pumped executor
//! (`host_mock::pump`) so deferred chunk loads are deterministic:
//! placeholder-first paint, body swap on load, SSR loading-UI freeze,
//! error → retry, teardown-mid-load abandonment, and chunk-scope
//! ownership of construction-time state.

use std::cell::{Cell, RefCell};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

use host_mock::pump::{install_executor, pending_tasks, pump_tasks};
use host_mock::Harness;
use runtime_scene::{Element, Realized};
use runtime_vocabulary::glue::primitives::lazy::{lazy_split, LazyBodyThunk, LazyFuture};
use runtime_vocabulary::glue::IntoElement as _;

// ===========================================================================
// Harness
// ===========================================================================

/// The stock host-mock harness with the manually-pumped executor
/// installed and the SSR posture flag set (`renders_lazy_chunks() ==
/// false` is the server contract this suite gates on).
fn harness(renders_lazy_chunks: bool) -> Harness {
    install_executor();
    let h = Harness::new();
    h.shared.renders_lazy_chunks.set(renders_lazy_chunks);
    h
}

/// A loader whose future stays `Pending` until `ready` is set, then
/// resolves with the given outcome-producer (simulating the chunk
/// fetch landing on a later executor poll — the web shape).
fn gated_loader(
    ready: Rc<Cell<bool>>,
    outcome: impl Fn() -> Result<LazyBodyThunk, String> + 'static,
) -> impl Fn() -> LazyFuture + 'static {
    let outcome = Rc::new(outcome);
    move || {
        let ready = ready.clone();
        let outcome = outcome.clone();
        Box::pin(async move {
            GateFut { ready }.await;
            outcome()
        })
    }
}

struct GateFut {
    ready: Rc<Cell<bool>>,
}

impl Future for GateFut {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.ready.get() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

fn text_el(s: &'static str) -> Element {
    runtime_vocabulary::builders::text().content(s).build()
}

// ===========================================================================
// Tests
// ===========================================================================

/// The core lifecycle: placeholder paints at mount (no clear — fresh
/// container), the chunk body mounts when the load lands (old subtree
/// dropped, container cleared, body inserted), and `on_state` observes
/// Loading → Rendered.
/// A lazily-loaded body must register UNDER the element it is nested in, not as
/// a detached robot-registry root.
///
/// `swap_to` realizes from a callback, outside the mount's dynamic scope, so
/// without re-establishing the ambient parent every state UI it mounts became a
/// registry ROOT: the elements stay individually addressable, but `get_parent` /
/// `get_children` link them to nothing and any tooling that scopes by a
/// `test_id` ancestor sees an EMPTY subtree.
///
/// Measured on the `idea-ui-docs` web build, whose page bodies are all
/// `#[component(lazy)]`: the `page-content` anchor reported 0 children while a
/// detached 399-element root held the actual page, so the cross-platform parity
/// sweep scoped to that anchor compared nothing at all — and, because it only
/// logged on the compare path, did so in silence. Native was unaffected: `lazy`
/// mounts inline there, through the mount context, which keeps the parenting.
#[test]
fn a_lazy_body_registers_under_its_enclosing_element() {
    use runtime_vocabulary::builders::view;
    use runtime_vocabulary::robot::{Query, Robot};

    let robot = Robot::new();
    robot.reset();
    let h = harness(true);
    let ready = Rc::new(Cell::new(false));

    // `#anchor` wraps the lazy boundary, exactly as the docs app's
    // `page-content` wraps each screen's lazily-loaded body.
    let el = view()
        .test_id("anchor")
        .child(
            lazy_split(gated_loader(ready.clone(), || {
                Ok(Box::new(|| {
                    view().test_id("chunk-root").child(text_el("chunk-body")).build()
                }) as LazyBodyThunk)
            }))
            .placeholder(|| text_el("loading"))
            .into_element(),
        )
        .build();
    let realized = h.mount(el);

    // Land the chunk.
    ready.set(true);
    h.world.flush();
    pump_tasks();
    h.world.flush();

    let anchor = robot
        .find(Query::test_id("anchor"))
        .expect("the enclosing element registers");
    let chunk = robot
        .find(Query::test_id("chunk-root"))
        .expect("the lazily-loaded body registers");
    assert_eq!(
        robot.parent_of(&chunk).map(|p| p.id),
        Some(anchor.id),
        "a lazily-loaded body must be parented under the element it is nested \
         in — as a detached root, every test_id-scoped query sees an empty \
         subtree",
    );
    assert!(
        robot.children_of(&anchor).iter().any(|c| c.id == chunk.id),
        "…and the parent must list it among its children",
    );
    drop(realized);
}

#[test]
fn placeholder_renders_then_body_mounts_on_chunk_load() {
    let h = harness(true);
    let ready = Rc::new(Cell::new(false));
    let states: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

    let el = {
        let states = states.clone();
        lazy_split(gated_loader(ready.clone(), || {
            Ok(Box::new(|| text_el("chunk-body")) as LazyBodyThunk)
        }))
        .placeholder(|| text_el("loading"))
        .on_state(move |s| states.borrow_mut().push(format!("{s:?}")))
        .into_element()
    };
    let realized = h.mount(el);

    let ops = h.ops();
    assert_eq!(ops[0], "create n0 view", "container view first: {ops:?}");
    assert!(
        ops.iter().any(|o| o.contains("text \"loading\"")),
        "placeholder painted at mount: {ops:?}"
    );
    assert!(
        !ops.iter().any(|o| o.starts_with("clear")),
        "initial placeholder paint must not clear the fresh container: {ops:?}"
    );
    assert_eq!(states.borrow().as_slice(), ["Loading"], "sync Loading at mount");
    assert_eq!(pending_tasks(), 1, "one chunk load in flight");

    // Chunk still fetching: pump does nothing observable.
    pump_tasks();
    h.world.flush();
    assert!(!h.ops().iter().any(|o| o.contains("chunk-body")));

    // Chunk lands: the continuation mailboxes the thunk + bumps the
    // tick; the flush runs the swap effect (dispatch-hook discipline —
    // tests stand in for the platform's post-poll flush).
    ready.set(true);
    h.clear_ops();
    pump_tasks();
    h.world.flush();

    let ops = h.ops();
    assert!(
        ops.iter().any(|o| o == "clear_children n0"),
        "swap clears the container: {ops:?}"
    );
    assert!(
        ops.iter().any(|o| o.contains("text \"chunk-body\"")),
        "chunk body realized: {ops:?}"
    );
    let clear_at = ops.iter().position(|o| o == "clear_children n0").unwrap();
    let body_at = ops.iter().position(|o| o.contains("chunk-body")).unwrap();
    assert!(clear_at < body_at, "clear before the new subtree builds: {ops:?}");
    assert_eq!(states.borrow().as_slice(), ["Loading", "Rendered"]);
    assert_eq!(pending_tasks(), 0, "load task completed");

    drop(realized);
}

/// SSR gate (`renders_lazy_chunks() == false`): the untouched loading
/// UI is the final output — no load is ever spawned (the client
/// hydrates the placeholder and then loads the real chunk).
#[test]
fn ssr_keeps_loading_ui_and_never_spawns() {
    let h = harness(false);
    let states: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let loader_ran = Rc::new(Cell::new(false));

    let el = {
        let states = states.clone();
        let loader_ran = loader_ran.clone();
        lazy_split(move || -> LazyFuture {
            loader_ran.set(true);
            Box::pin(async { Ok(Box::new(|| text_el("chunk-body")) as LazyBodyThunk) })
        })
        .placeholder(|| text_el("loading"))
        .on_state(move |s| states.borrow_mut().push(format!("{s:?}")))
        .into_element()
    };
    let realized = h.mount(el);
    h.world.flush();
    pump_tasks();

    assert!(!loader_ran.get(), "SSR must never invoke the loader");
    assert_eq!(pending_tasks(), 0, "SSR must never spawn");
    let ops = h.ops();
    assert!(ops.iter().any(|o| o.contains("text \"loading\"")), "{ops:?}");
    assert!(!ops.iter().any(|o| o.contains("chunk-body")), "{ops:?}");
    assert_eq!(states.borrow().as_slice(), ["Loading"]);
    drop(realized);
}

/// Teardown mid-load: dropping the enclosing subtree before the chunk
/// resolves must abandon the load — the body thunk is never invoked,
/// nothing touches the (detached) container (the swap effect died with
/// the subtree, and the teardown-flipped `cancelled` flag stops the late
/// continuation).
#[test]
fn regression_teardown_mid_load_abandons_chunk() {
    let h = harness(true);
    let ready = Rc::new(Cell::new(false));
    let body_built = Rc::new(Cell::new(false));

    let el = {
        let body_built = body_built.clone();
        lazy_split(gated_loader(ready.clone(), move || {
            let body_built = body_built.clone();
            Ok(Box::new(move || {
                body_built.set(true);
                text_el("chunk-body")
            }) as LazyBodyThunk)
        }))
        .placeholder(|| text_el("loading"))
        .into_element()
    };
    let realized = h.mount(el);
    assert_eq!(pending_tasks(), 1);

    // Unmount while the fetch is in flight.
    drop(realized);
    h.clear_ops();

    // The chunk lands late.
    ready.set(true);
    pump_tasks();
    h.world.flush();

    assert!(!body_built.get(), "late chunk must not construct its body");
    let ops = h.ops();
    assert!(ops.is_empty(), "late chunk must not touch the tree: {ops:?}");
}

/// Load failure paints the error UI (with a live retry handle);
/// retrying re-mounts the loading UI and re-runs the loader; a
/// successful second attempt mounts the body.
#[test]
fn error_ui_mounts_and_retry_reloads() {
    let h = harness(true);
    let ready = Rc::new(Cell::new(false));
    let attempts = Rc::new(Cell::new(0u32));
    let retry_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let states: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

    let el = {
        let attempts = attempts.clone();
        let retry_slot = retry_slot.clone();
        let states = states.clone();
        lazy_split(gated_loader(ready.clone(), move || {
            attempts.set(attempts.get() + 1);
            if attempts.get() == 1 {
                Err("fetch failed".to_string())
            } else {
                Ok(Box::new(|| text_el("chunk-body")) as LazyBodyThunk)
            }
        }))
        .placeholder(|| text_el("loading"))
        .on_error(move |e| {
            assert_eq!(e.message(), "fetch failed");
            *retry_slot.borrow_mut() = Some(e.retry());
            text_el("error-ui")
        })
        .on_state(move |s| states.borrow_mut().push(format!("{s:?}")))
        .into_element()
    };
    let realized = h.mount(el);

    // First attempt fails → error UI replaces the placeholder.
    ready.set(true);
    pump_tasks();
    h.world.flush();
    let ops = h.ops();
    assert!(ops.iter().any(|o| o.contains("text \"error-ui\"")), "{ops:?}");
    assert!(
        states.borrow().iter().any(|s| s.contains("Error")),
        "{:?}",
        states.borrow()
    );

    // Retry (as the author's error-UI button would): loading UI
    // re-mounts, the loader runs again, the body lands.
    let retry = retry_slot.borrow().clone().expect("error UI received a retry handle");
    h.clear_ops();
    h.world.enter(|| retry());
    h.world.flush();
    let ops = h.ops();
    assert!(
        ops.iter().any(|o| o.contains("text \"loading\"")),
        "retry resets to the loading UI first: {ops:?}"
    );
    pump_tasks();
    h.world.flush();
    let ops = h.ops();
    assert!(ops.iter().any(|o| o.contains("text \"chunk-body\"")), "{ops:?}");
    assert_eq!(attempts.get(), 2);
    assert!(
        states.borrow().last().unwrap().contains("Rendered"),
        "{:?}",
        states.borrow()
    );
    drop(realized);
}

/// Regression: Retry is pressed from an event handler, which runs outside any
/// build. The loading UI used to be built right there, so one that makes a
/// signal (any component with a prop does) panicked with
/// `idealyst[created-outside-build]` and the load never ran again.
#[test]
fn regression_retry_from_a_handler_builds_a_loading_ui_with_state() {
    let h = harness(true);
    let ready = Rc::new(Cell::new(false));
    let attempts = Rc::new(Cell::new(0u32));
    let retry_slot: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));

    let el = {
        let attempts = attempts.clone();
        let retry_slot = retry_slot.clone();
        lazy_split(gated_loader(ready.clone(), move || {
            attempts.set(attempts.get() + 1);
            if attempts.get() == 1 {
                Err("fetch failed".to_string())
            } else {
                Ok(Box::new(|| text_el("chunk-body")) as LazyBodyThunk)
            }
        }))
        .placeholder(|| {
            let _state = runtime_world::signal(0u32);
            text_el("loading")
        })
        .on_error(move |e| {
            *retry_slot.borrow_mut() = Some(e.retry());
            text_el("error-ui")
        })
        .into_element()
    };
    let realized = h.mount(el);
    ready.set(true);
    pump_tasks();
    h.world.flush();
    let retry = retry_slot.borrow().clone().expect("error UI received a retry handle");
    h.clear_ops();

    retry(); // No `world.enter`: a click handler has none.
    h.world.flush();
    assert!(h.ops().iter().any(|o| o.contains("text \"loading\"")), "{:?}", h.ops());
    pump_tasks();
    h.world.flush();
    assert!(h.ops().iter().any(|o| o.contains("text \"chunk-body\"")), "{:?}", h.ops());

    // One kept past the boundary does nothing.
    drop(realized);
    retry();
    h.world.flush();
    pump_tasks();
    assert_eq!(attempts.get(), 2);
}

/// Regression: reactive state the chunk creates eagerly during
/// CONSTRUCTION (a third-party extension allocating signals in its
/// constructor — the whiteboard
/// `CoreCanvas::new()` shape) must be owned by the chunk subtree and
/// freed at teardown. The mount handler invokes the body thunk inside
/// `component_scope`, so construction-time signals fold into the
/// swapped-in `Realized`; unmounting must drop them.
#[test]
fn regression_chunk_construction_state_owned_by_subtree() {
    struct DropFlag(#[allow(dead_code)] Rc<Cell<bool>>);
    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    impl PartialEq for DropFlag {
        fn eq(&self, _other: &Self) -> bool {
            true
        }
    }

    let h = harness(true);
    let ready = Rc::new(Cell::new(false));
    let dropped = Rc::new(Cell::new(false));

    let el = {
        let dropped = dropped.clone();
        lazy_split(gated_loader(ready.clone(), move || {
            let dropped = dropped.clone();
            Ok(Box::new(move || {
                // Construction-time signal, created while the thunk runs
                // (inside the handler's component_scope).
                let _sig = runtime_world::signal(Rc::new(DropFlag(dropped.clone())));
                text_el("chunk-body")
            }) as LazyBodyThunk)
        }))
        .into_element()
    };
    let realized = h.mount(el);

    ready.set(true);
    pump_tasks();
    h.world.flush();
    assert!(
        h.ops().iter().any(|o| o.contains("chunk-body")),
        "body mounted: {:?}",
        h.ops()
    );
    assert!(!dropped.get(), "construction-time signal lives while the chunk is mounted");

    drop(realized);
    assert!(
        dropped.get(),
        "unmount must free construction-time signals (chunk-scope ownership)"
    );
}

// ===========================================================================
// Off-web fast path
// ===========================================================================

/// A loader whose future is ALREADY COMPLETE at first poll — the shape
/// `wasm_split` emits off wasm32, where the chunk body is a plain fn and
/// there is nothing to fetch.
fn ready_loader(
    outcome: impl Fn() -> Result<LazyBodyThunk, String> + 'static,
) -> impl Fn() -> LazyFuture + 'static {
    let outcome = Rc::new(outcome);
    move || {
        let outcome = outcome.clone();
        Box::pin(async move { outcome() })
    }
}

/// Regression: off web, `lazy` must be a NO-OP — the body mounts
/// synchronously at realize, with no loading placeholder ever painted.
///
/// ## What this pins
///
/// `wasm_split` emits the chunk body as a plain fn off wasm32
/// (`#[cfg(not(target_arch = "wasm32"))] #default_item`), so there is no
/// chunk to fetch and the loader's future is complete on first poll. The
/// handler nevertheless ran the full streaming dance for it: paint the
/// placeholder, `spawn_detached`, mailbox the outcome, bump a tick, then on
/// the next flush tear the placeholder subtree down and realize the body.
///
/// Three costs, all user-visible on desktop:
///
/// 1. a flash of the loading UI on every screen mount;
/// 2. a double realize (placeholder subtree, then body subtree) plus a
///    `clear_children` between them — churning anything the placeholder
///    held;
/// 3. a dependency on a per-executor-poll flush hook, which only the web
///    and Apple backends install. On GTK the swap rode `pollster`'s
///    inline completion — it happened to work, but nothing on that host
///    flushes on a timer, so it was one scheduling change away from
///    screens that never leave "loading".
///
/// The assertions are deliberately about the ABSENCE of the streaming
/// ops (no placeholder paint, no clear, no spawned task), not just the
/// presence of the body: a body that arrives via the slow path would
/// still satisfy a naive "is the body there?" check.
#[test]
fn regression_ready_loader_mounts_body_synchronously_without_placeholder() {
    let h = harness(true);
    let states: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

    let el = {
        let states = states.clone();
        lazy_split(ready_loader(|| {
            Ok(Box::new(|| text_el("chunk-body")) as LazyBodyThunk)
        }))
        .placeholder(|| text_el("loading"))
        .on_state(move |s| states.borrow_mut().push(format!("{s:?}")))
        .into_element()
    };
    let realized = h.mount(el);

    let ops = h.ops();
    assert_eq!(ops[0], "create n0 view", "container view first: {ops:?}");
    assert!(
        ops.iter().any(|o| o.contains("text \"chunk-body\"")),
        "body must realize synchronously at mount: {ops:?}"
    );
    assert!(
        !ops.iter().any(|o| o.contains("text \"loading\"")),
        "the loading placeholder must NEVER be painted when the body is \
         already available — that flash is the whole bug: {ops:?}"
    );
    assert!(
        !ops.iter().any(|o| o.starts_with("clear")),
        "no placeholder subtree to tear down, so nothing may be cleared: {ops:?}"
    );
    assert_eq!(
        pending_tasks(),
        0,
        "no executor task may be spawned for a body that is already resolved"
    );
    assert_eq!(
        states.borrow().as_slice(),
        ["Loading", "Rendered"],
        "state contract is unchanged — authors still observe Loading then \
         Rendered, they just never see a rendered placeholder"
    );

    drop(realized);
}

/// The fast path must not fire when the loader really is async: a
/// `Pending` first poll keeps the streaming behaviour intact. Guards
/// against "optimise off `cfg(not(wasm32))`" — the handler polls to find
/// out rather than assuming, so a native host with a genuinely deferred
/// loader still gets placeholder-then-swap.
#[test]
fn regression_pending_loader_still_streams_on_native() {
    let h = harness(true);
    let ready = Rc::new(Cell::new(false));

    let el = lazy_split(gated_loader(ready.clone(), || {
        Ok(Box::new(|| text_el("chunk-body")) as LazyBodyThunk)
    }))
    .placeholder(|| text_el("loading"))
    .into_element();
    let realized = h.mount(el);

    let ops = h.ops();
    assert!(
        ops.iter().any(|o| o.contains("text \"loading\"")),
        "a Pending loader must still paint the placeholder: {ops:?}"
    );
    assert_eq!(pending_tasks(), 1, "and must still spawn the load");

    ready.set(true);
    h.clear_ops();
    pump_tasks();
    h.world.flush();
    assert!(
        h.ops().iter().any(|o| o.contains("chunk-body")),
        "body still swaps in on completion: {:?}",
        h.ops()
    );

    drop(realized);
}

// ===========================================================================
// Container sizing — the boundary must not break the parent's flex chain
// ===========================================================================

mod container_sizing {
    //! The lazy boundary mounts a wrapper view around whichever state is
    //! showing, and that wrapper is what the parent's flex chain sees.
    //! Unstyled it was a plain block box: every `flex: 1 1 0; min-height:
    //! 0` route body inside collapsed to 0 px and its toolbar overflowed
    //! into an ancestor that intercepted every click — in CrewForge, 69 of
    //! 308 specs failed, every one that clicks inside a lazily-loaded area
    //! body.

    use super::*;
    use runtime_shared::primitives::lazy::lazy_boundary_fill_rules;
    use runtime_shared::primitives::navigator::{screen_flow_fill_rules, Route};
    use runtime_shared::{Length, StyleRules, Tokenized};
    use runtime_vocabulary::builders::{navigator_outlet, stack_navigator, view};

    /// A digest of the fields the fill contract is made of. `width`
    /// alone (the mock's default line) cannot tell a fill from a plain
    /// 100%-wide view.
    fn sizing_digest(h: &Harness) {
        h.set_style_line(|node, s| {
            let f = |v: &Option<Tokenized<f32>>| v.as_ref().map(|v| format!("{v:?}"));
            let l = |v: &Option<Tokenized<Length>>| v.as_ref().map(|v| format!("{v:?}"));
            format!(
                "apply_style n{node} display={:?} dir={:?} width={:?} grow={:?} shrink={:?} \
                 basis={:?} min_h={:?}",
                s.display,
                s.flex_direction,
                l(&s.width),
                f(&s.flex_grow),
                f(&s.flex_shrink),
                l(&s.flex_basis),
                l(&s.min_height),
            )
        });
    }

    fn digest_of(h: &Harness, node: u32, rules: &StyleRules) -> String {
        let line = h.shared.style_line.borrow().clone().expect("digest installed");
        line(node, rules)
    }

    /// Regression: the container carries the fill contract by default —
    /// `flex: 1 1 0; min-height: 0; width: 100%`, an explicit flex
    /// column — so a route body behind the boundary lays out exactly as
    /// it would inline. Before the fix the container received NO style
    /// at all (`prim.style` was `None` and nothing set it), which on web
    /// is `display: block; flex: 0 1 auto`.
    #[test]
    fn regression_container_fills_its_flex_parent_by_default() {
        let h = harness(true);
        sizing_digest(&h);
        let ready = Rc::new(Cell::new(false));
        let el = lazy_split(gated_loader(ready.clone(), || {
            Ok(Box::new(|| text_el("chunk-body")) as LazyBodyThunk)
        }))
        .placeholder(|| text_el("loading"))
        .into_element();
        let realized = h.mount(el);

        let ops = h.ops();
        assert_eq!(ops[0], "create n0 view", "{ops:?}");
        assert_eq!(
            ops[1],
            digest_of(&h, 0, &lazy_boundary_fill_rules()),
            "the container must be styled with the fill contract, right after \
             creation and before any state UI mounts: {ops:?}"
        );
        let fill = lazy_boundary_fill_rules();
        assert_eq!(fill.flex_grow.as_ref().map(|g| format!("{g:?}")).as_deref(), Some("Literal(1.0)"));
        assert!(matches!(fill.flex_basis, Some(Tokenized::Literal(Length::Px(b))) if b == 0.0));
        assert!(matches!(fill.min_height, Some(Tokenized::Literal(Length::Px(m))) if m == 0.0));
        assert!(matches!(fill.width, Some(Tokenized::Literal(Length::Percent(w))) if w == 100.0));

        drop(realized);
    }

    /// An author style REPLACES the default — one source of truth for
    /// the wrapper, like any other view. A boundary that must not
    /// stretch (a widget in a row) opts out this way.
    #[test]
    fn with_style_replaces_the_default_fill() {
        let h = harness(true);
        sizing_digest(&h);
        let own = StyleRules {
            width: Some(Tokenized::Literal(Length::Px(120.0))),
            ..Default::default()
        };
        let el = lazy_split(ready_loader(|| {
            Ok(Box::new(|| text_el("chunk-body")) as LazyBodyThunk)
        }))
        .with_style(own.clone())
        .into_element();
        let realized = h.mount(el);

        let ops = h.ops();
        assert_eq!(ops[1], digest_of(&h, 0, &own), "{ops:?}");
        assert!(
            !ops[1].contains("grow=Some"),
            "the default fill must not leak under an author style: {ops:?}"
        );
        drop(realized);
    }

    /// A `#[component(lazy)]` screen under a stack navigator: the
    /// screen's ROOT is the lazy container, so the stack's flow-fill
    /// overlay has to land on it. `fold_style_overrides` enumerates the
    /// built-in payloads it can fold into and silently skipped
    /// `LazyPrim` — the overlay reached nothing, and the body mounting
    /// inside later never saw it either.
    #[test]
    fn regression_stack_flow_fill_overlay_reaches_a_lazy_screen_root() {
        const HOME: Route<()> = Route::new("home", "/");
        let h = harness(true);
        sizing_digest(&h);

        let el = stack_navigator(&HOME)
            .screen(HOME, |_| {
                lazy_split(ready_loader(|| {
                    Ok(Box::new(|| text_el("chunk-body")) as LazyBodyThunk)
                }))
                .into_element()
            })
            .layout(|| view().child(navigator_outlet()).build())
            .build();
        let realized = h.mount(el);
        h.world.flush();

        // The overlay folds onto `None` as a plain static style, so the
        // container's line is exactly the flow-fill digest — not the
        // lazy default (which carries an explicit column direction the
        // overlay does not), and not nothing.
        let expected_container = digest_of(&h, 0, &screen_flow_fill_rules());
        let ops = h.ops();
        let hit = ops.iter().find(|o| {
            o.starts_with("apply_style") && o.ends_with(&expected_container["apply_style n0".len()..])
        });
        assert!(
            hit.is_some(),
            "the stack's flow-fill overlay must land on the lazy container: {ops:?}"
        );
        drop(realized);
    }
}

// ===========================================================================
// Ambient navigator scope across the async swap
// ===========================================================================

mod nav_scope {
    //! A `lazy` boundary inside a screen body realizes its chunk from a
    //! callback, long after `mount_screen` returned — so the RAII guards
    //! that build pushed (`NavBaseGuard`, `ScreenStateGuard`,
    //! `ScreenRouteGuard`) are gone when the body finally builds. The
    //! handler must capture them at mount and re-enter them around the
    //! realize; these tests pin each consumer that broke when it didn't.

    use super::*;
    use runtime_shared::primitives::navigator::{
        current_screen_route, screen_query, set_initial_path, NavCommand, Route, RouteParams,
    };
    use runtime_vocabulary::builders::{navigator_outlet, stack_navigator, swap_navigator, view};
    use runtime_vocabulary::handlers::nav_url_sync::{
        clear_url_sync_service, install_url_sync_service, CommittedKind, NavSyncRegistration,
        UrlSyncService,
    };
    use runtime_vocabulary::prims::StackNav;
    use runtime_world::inject;

    #[derive(Debug, Clone, PartialEq)]
    struct IdParams {
        id: String,
    }

    impl RouteParams for IdParams {
        fn to_path(&self, pattern: &str) -> String {
            pattern.replace(":id", &self.id)
        }
        fn from_segments(
            segments: &std::collections::HashMap<String, String>,
        ) -> Option<Self> {
            segments.get("id").map(|id| IdParams { id: id.clone() })
        }
    }

    /// The root swap navigator's section — CrewForge's sidebar area.
    const SECTION: Route<()> = Route::new("section", "/section");
    /// The nested stack inside the lazily-loaded area body: an index
    /// route and a parameterized detail route, the shape that turned
    /// `/projects` into "project not found".
    const LIST: Route<()> = Route::new("list", "");
    const ITEM: Route<IdParams> = Route::new("item", "/:id");

    /// A URL-bearing host with an address bar that reads `live` — the
    /// second initial-resolution source, which a navigator mounting
    /// AFTER boot (a lazy body is exactly that) consults once the root
    /// has consumed the launch slot. Declines registration so no sync
    /// hooks fire; only `current_url` matters here.
    struct AddressBar(String);

    impl UrlSyncService for AddressBar {
        fn register(&self, _reg: NavSyncRegistration) -> Option<u64> {
            None
        }
        fn current_url(&self) -> Option<String> {
            Some(self.0.clone())
        }
        fn before_command(&self, _id: u64, _cmd: &NavCommand) -> bool {
            false
        }
        fn after_commit(&self, _id: u64, _kind: CommittedKind) {}
        fn deregister(&self, _id: u64) {}
    }

    /// What the lazily-loaded body observed of its enclosing screen's
    /// ambient scope when it finally built.
    #[derive(Default)]
    struct Seen {
        route: Cell<Option<&'static str>>,
        query_tab: RefCell<Option<String>>,
        stack: RefCell<Option<StackNav>>,
    }

    /// Mount `swap(/section) → screen body = lazy → stack(list "", item
    /// /:id)` with the app launched at `url`, land the chunk, and return
    /// what the body saw.
    fn mount_section_with_lazy_stack(url: &str) -> (Harness, Realized<u32>, Rc<Seen>) {
        let h = harness(true);
        let ready = Rc::new(Cell::new(false));
        let seen: Rc<Seen> = Rc::default();

        // Cold load at `url`: the launch slot answers the root's initial
        // resolution; the address bar answers everything mounted later.
        set_initial_path(Some(url.to_string()));
        install_url_sync_service(Rc::new(AddressBar(url.to_string())));

        let el = {
            let seen = seen.clone();
            let ready = ready.clone();
            swap_navigator(&SECTION)
                .screen(SECTION, move |_| {
                    let seen = seen.clone();
                    lazy_split(gated_loader(ready.clone(), move || {
                        let seen = seen.clone();
                        Ok(Box::new(move || {
                            // The body build itself — where `screen_state`
                            // / `current_screen_route` / `use_focus` run in
                            // an author's `#[component(lazy)]`.
                            seen.route.set(current_screen_route());
                            *seen.query_tab.borrow_mut() =
                                screen_query().get("tab").map(str::to_string);
                            let seen = seen.clone();
                            stack_navigator(&LIST)
                                .screen(LIST, |_| text_el("list"))
                                .screen(ITEM, |_p: IdParams| text_el("item"))
                                .layout(move || {
                                    *seen.stack.borrow_mut() = inject::<StackNav>();
                                    view().child(navigator_outlet()).build()
                                })
                                .build()
                        }) as LazyBodyThunk)
                    }))
                    .placeholder(|| text_el("loading"))
                    .into_element()
                })
                .layout(|| view().child(navigator_outlet()).build())
                .build()
        };
        let realized = h.mount(el);
        h.world.flush();

        // Land the chunk — the body realizes from the swap callback, with
        // `mount_screen` long returned.
        ready.set(true);
        pump_tasks();
        h.world.flush();
        assert!(
            h.ops().iter().any(|o| o.contains("text \"list\"") || o.contains("text \"item\"")),
            "the nested navigator mounted a screen: {:?}",
            h.ops()
        );
        (h, realized, seen)
    }

    /// Regression: a navigator inside a lazily-loaded screen body must
    /// resolve the URL relative to the screen it sits in, not as the
    /// root.
    ///
    /// Before the fix the nested stack read `current_nav_base() == ""`
    /// at realize, treated the whole address bar as its own URL, and
    /// matched `/section` against `/:id` with `id = "section"` — every
    /// CrewForge area with a nested navigator opened on its detail
    /// screen ("Project not found") the moment the area went lazy, 122
    /// of 308 e2e specs. The three areas without a nested navigator
    /// were unaffected, which is what pointed at the base.
    #[test]
    fn regression_navigator_inside_a_lazy_body_keeps_the_screens_base() {
        let (h, realized, seen) = mount_section_with_lazy_stack("/section");

        let stack = seen.stack.borrow().clone().expect("the nested stack mounted");
        assert_eq!(
            stack.active_route.get(),
            "list",
            "`/section` is the section's INDEX — the nested stack must not \
             read it as `/:id` with id = \"section\""
        );
        assert_eq!(
            stack.active_path.get(),
            "/section",
            "the nested stack composes its paths onto the screen's base"
        );
        assert!(
            h.ops().iter().any(|o| o.contains("text \"list\"")),
            "the list screen is what mounted: {:?}",
            h.ops()
        );

        drop(realized);
        clear_url_sync_service();
        set_initial_path(None);
    }

    /// The other two guards `mount_screen` pushes are lost the same way
    /// and must be restored the same way: the body sees the route name
    /// and the query the navigation carried, exactly as an inline body
    /// would.
    #[test]
    fn regression_lazy_body_sees_its_screens_route_and_query() {
        let (_h, realized, seen) = mount_section_with_lazy_stack("/section?tab=notes");

        assert_eq!(
            seen.route.get(),
            Some("section"),
            "`current_screen_route()` inside a lazy body names the enclosing screen"
        );
        assert_eq!(
            seen.query_tab.borrow().as_deref(),
            Some("notes"),
            "`screen_query()` inside a lazy body is the query the screen was navigated with"
        );

        drop(realized);
        clear_url_sync_service();
        set_initial_path(None);
    }

    /// A deep link BELOW the section still reaches the nested detail
    /// route — the base restore must not over-correct into "always the
    /// index".
    #[test]
    fn deep_link_below_the_section_still_selects_the_nested_detail() {
        let (_h, realized, seen) = mount_section_with_lazy_stack("/section/p1");

        let stack = seen.stack.borrow().clone().expect("the nested stack mounted");
        assert_eq!(stack.active_route.get(), "item");
        assert_eq!(stack.active_path.get(), "/section/p1");

        drop(realized);
        clear_url_sync_service();
        set_initial_path(None);
    }
}
