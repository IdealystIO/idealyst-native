//! Hydration (adopt-mode) boot — the SSR/SSG counterpart of
//! [`super::start`] / [`super::start_in`].
//!
//! [`hydrate`] / [`hydrate_in`] mount a `runtime_scene::Element` tree by
//! ADOPTING the server-rendered DOM under the mount instead of creating
//! fresh nodes: the backend is constructed via [`WebBackend::hydrate`],
//! which arms `WebBackend`'s hydration machinery (the pre-order adoption
//! cursor, the mismatch → subtree-remount policy, the microtask
//! buffering window). Every `runtime_vocabulary::caps` method on
//! [`WebBackend`] forwards to the cursor-aware `WebBackend::*_impl`
//! methods (see the module docs in `newcore.rs`), so the whole
//! adoption/mismatch policy lives there; this module only sequences the
//! boot around it.
//!
//! # Why adoption lines up with realize order
//!
//! The cursor adopts in pre-order **creation** order. SSR
//! (`backend_ssr`) and this boot realize the same author tree through the
//! same scene core, so `create_*` order matches by construction
//! (`crates/dev/scene-parity` pins that order). One driver property is
//! REQUIRED here: the scene drivers never `clear_children` a fresh
//! anchor on first fire. Under hydration the adopted anchor is NOT empty
//! (it holds the SSR branch), and clearing it would delete the very
//! nodes the branch build is about to adopt.
//!
//! # Anchored-mode gate
//!
//! SSR renders with `supports_child_splice() == false`, so the server DOM
//! nests every reactive region (`Dyn` hole, `Keyed` list) under a
//! `display:contents` anchor `<div>`. The client must take the anchored
//! path while adopting: `Host::supports_splice` (`newcore.rs`) reports
//! `false` while `is_hydrating()`. Without it the spliced drivers
//! would adopt the SSR *anchor* as the region's first content node — off
//! by one tree level — and every following sibling would mismatch (the
//! `[hydrate] diverge` remount cascade). Regions first mounted AFTER
//! `finish` clears `is_hydrating` splice as usual; a region adopted
//! anchored keeps its anchor for its lifetime.
//!
//! # Boot sequence
//!
//! 1. `WebBackend::hydrate(selector)` — cursor at the SSR root, microtask
//!    buffering ON (deferred builds must not escape the adoption window).
//! 2. Seed the SSR-assumed viewport (`data-ssr-viewport`) so anything
//!    that reads `runtime_shared`'s viewport during the build sees the
//!    server's value, not the real one (first client render must equal
//!    the server render — the clean-adoption prerequisite).
//! 3. `world.enter`: build + `realize` (every `create_*` adopts), then
//!    `drain_buffered_microtasks()` — deferred builds run while the
//!    cursor is still live. Skipping the drain would let deferred subtree builds fire after
//!    `finish` and build FRESH beside the already-adopted DOM
//!    (duplicated content — the bug the buffering exists to prevent).
//! 4. `WebBackend::finish_impl(root)` — exits hydration mode, ends
//!    buffering, and (root already being the mount's child) leaves the
//!    server DOM in place: no clear, no flash.
//! 5. First `world.flush()` + flush-driver (dispatch hook) install —
//!    identical to [`super::start_in`] from here on.
//!
//! # Mismatch policy
//!
//! A tag mismatch parks the cursor, `hydrate_note_fresh` records the freshly-built node as a
//! subtree-local remount root (with a `[hydrate] SSR/client diverge`
//! `console.warn`), the remount subtree builds fresh, and the
//! `insert`/`insert_at`/`insert_many` resync swaps it in for the stale
//! SSR node in place — siblings keep adopting. `finish` detaches any
//! leftover stale node as a safety net.
//!
//! # Degraded modes
//!
//! - Mount has no server DOM (`page_is_prerendered` false): falls through
//!   to [`super::start_in`] — a plain fresh boot.
//! - `hydrate` cargo feature off: `WebBackend::hydrate` stubs to
//!   `WebBackend::new`, so this boot degrades to clear-and-rebuild (same
//!   flicker as a fresh boot, nothing broken).
//!
//! # Navigator adoption (cursor steering)
//!
//! The vocabulary navigator handlers build the author layout (with the
//! outlet) before the initial SCREEN, so the screen can see what the
//! layout provides, while the server document nests the screen INSIDE
//! the outlet — an out-of-document-order build that would shift the
//! adoption cursor for the whole page (chrome after the outlet adopts
//! screen nodes, then the remount cascade). Closed by cursor steering:
//! SSR stamps every outlet with `data-iy-nav-outlet="<base>"`
//! (`LifecycleOps::annotate_nav_outlet`); before the layout the
//! handlers call `hydrate_nav_outlet_reserve`, so the layout adopts the
//! outlet without descending into its subtree, and they bracket the
//! initial-screen realize with `hydrate_nav_screen_begin`/`_end`, which
//! jump the cursor to the marked outlet's first child and back. Pinned by
//! `tests.rs::regression_nav_screen_cursor_steering_adopts_out_of_order_build`
//! and backend-ssr's `newcore_nav_outlet_marker` suite. A document
//! without the marker (from an SSR build predating it) degrades
//! gracefully: the screen builds fresh (`show_in_outlet`'s
//! clear-and-insert swaps it in), the chrome around it still adopts.
//!
//! # Known gaps (deliberate, documented)
//!
//! - **Portal hydration**: portal content is never server-rendered in
//!   place, so it always builds fresh. Deferred (microtask) screen
//!   builds — lazy chunks resolving after `finish` — still take the
//!   mismatch-remount path rather than adopting.
//!
//! # Viewport reconciliation
//!
//! The per-world viewport ctx (`runtime_vocabulary::viewport`) seeds from
//! the SSR viewport written in step 2 (which also covers
//! `runtime_shared` value reads during the build); post-`finish` the boot
//! installs the resize source and pushes the REAL window size through
//! it, so a client window that differs from the server's assumption
//! reconciles reactively.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Element, Registry};
use runtime_world::World;

use super::{schedule_flush, App, APP, FLUSH_WORLD};
use crate::WebBackend;

/// Boot by adopting server-rendered DOM under `#app`.
/// Falls back to a fresh [`super::start`]-style mount when `#app` holds
/// no server DOM. See the module docs for the full sequence.
// `#[inline]` is load-bearing, not a perf hint: as a plain `pub` non-generic
// fn this is codegen'd into backend-web's rlib and survives to the final
// link (the pipeline passes `--keep-lld-exports`, and the wrapper builds
// with `lto = "off"`), which instantiates `register_builtins_with::<_,
// AllBuiltins>` and re-anchors the WHOLE builtin vocabulary even for an app
// that selected a smaller set through the `_with` entry. Measured: a
// `--primitives core` build stayed at 560,997 bytes instead of 357,581.
// `#[inline]` makes it available for cross-crate inlining without emitting a
// standalone symbol, so an unused default set is never instantiated.
#[inline]
pub fn hydrate(build: impl Fn() -> Element + 'static) {
    hydrate_in("#app", |_| {}, build)
}

/// [`hydrate`] with an explicit mount selector and the same registration
/// seam as [`super::start_in`]: `register` runs after
/// [`runtime_vocabulary::register_builtins`], before the tree realizes.
// `#[inline]` is load-bearing, not a perf hint: as a plain `pub` non-generic
// fn this is codegen'd into backend-web's rlib and survives to the final
// link (the pipeline passes `--keep-lld-exports`, and the wrapper builds
// with `lto = "off"`), which instantiates `register_builtins_with::<_,
// AllBuiltins>` and re-anchors the WHOLE builtin vocabulary even for an app
// that selected a smaller set through the `_with` entry. Measured: a
// `--primitives core` build stayed at 560,997 bytes instead of 357,581.
// `#[inline]` makes it available for cross-crate inlining without emitting a
// standalone symbol, so an unused default set is never instantiated.
#[inline]
pub fn hydrate_in(
    selector: &str,
    register: impl FnOnce(&mut Registry<WebBackend>),
    build: impl Fn() -> Element + 'static,
) {
    hydrate_in_with::<runtime_vocabulary::AllBuiltins>(selector, register, build)
}

/// [`hydrate_in`], booting only the builtin families `S` selects.
///
/// Must be given the SAME set as the app's [`super::start_in_with`] call.
/// A CLI-generated wrapper compiles in both boot paths and picks one at
/// runtime, so if either still names [`runtime_vocabulary::AllBuiltins`]
/// the full handler set stays reachable from the boot entry and *neither*
/// path shrinks — this was measured: converting `start_in` alone moved a
/// hello-world by 0.4%, because `hydrate_in` was re-anchoring everything.
pub fn hydrate_in_with<S: runtime_vocabulary::BuiltinSet>(
    selector: &str,
    register: impl FnOnce(&mut Registry<WebBackend>),
    build: impl Fn() -> Element + 'static,
) {
    // Idempotent installs, same as `start_in` — the flush driver and the
    // hydration buffering both ride the scheduler, so it must exist first.
    crate::install_scheduler();
    crate::install_time_source();
    crate::install_wall_clock_source();
    // Navigator URL services, gated on the set exactly as in
    // `start_in_with` — see the comment there for why this can't be an
    // unconditional call (it anchors `NavigatorControl` + drop glue,
    // 10,827 bytes, in nav-less bundles).
    //
    // Without this a PRERENDERED page's outlet navigators register no URL
    // sync service and pushState/popstate silently do nothing. Both run
    // before the build, which is what the handlers' `resolve_initial`
    // deep-link seed requires.
    S::nav_services(|| {
        crate::url_provider::install_url_provider();
        crate::newcore_url_sync::install();
    });
    // Route `runtime_shared::driver::spawn` futures through the hooked
    // executor so future polls fire the post-dispatch flush hook.
    #[cfg(feature = "async-driver")]
    crate::install_async_executor();
    // Premint builds: arm the minted-class guard BEFORE any style
    // attaches, exactly as `start_in_with` does. Without it
    // `minted_class_known` answers true for every class and a sheet whose
    // class has no CSS in the shipped asset is silently unstyled instead
    // of falling back to the engine. The non-prerendered branch below
    // forwards to `start_in_with`, whose second install harmlessly
    // overwrites this one.
    #[cfg(idealyst_premint)]
    crate::premint_guard::install_minted_class_guard();

    // No server DOM → nothing to adopt; plain fresh boot.
    //
    // MUST forward `S`, not call the non-generic `start_in`. Correctness:
    // the fallback would otherwise register a DIFFERENT builtin set than
    // the path the caller selected. Size: `start_in` is
    // `start_in_with::<AllBuiltins>`, so naming it here instantiates the
    // full vocabulary and re-anchors every handler — a `--primitives core`
    // build measured 560,997 bytes instead of 357,581 because of this one
    // call.
    if !crate::page_is_prerendered(selector) {
        return super::start_in_with::<S>(selector, register, build);
    }

    // Adoption-mode backend: cursor on the SSR root, microtask buffering
    // armed (see module docs step 1).
    let backend = Rc::new(RefCell::new(WebBackend::hydrate(selector)));
    crate::install_global_self(&backend);

    // Seed the SSR-assumed viewport BEFORE the build so the first client
    // render matches the server render (module docs step 2). `None` when
    // the server didn't stamp `data-ssr-viewport` — then there's nothing
    // to diverge from.
    if let Some((w, h)) = crate::ssr_viewport(selector) {
        runtime_shared::set_viewport_size(runtime_shared::ViewportSize::new(w, h));
    }

    // Ambient environment services (platform identity, color scheme, URL
    // opener, full-screen setter, AX announcer) -> the thread-locals
    // `platform()` / `open_url()` / `announce()` etc. read. MUST precede
    // the build: a component body may read `platform()` while
    // constructing. See `runtime_vocabulary::backend`.
    runtime_vocabulary::backend::install_env_services(&backend);
    let mut registry: Registry<WebBackend> = Registry::new();
    runtime_vocabulary::register_builtins_with::<WebBackend, S>(&mut registry);
    register(&mut registry);
    let registry = Rc::new(registry);

    let world = World::new();
    let (vp_sig, realized) = world.enter(|| {
        let element = build();
        let realized = realize(&backend, &registry, element);
        // Drain deferred builds INSIDE the adoption window (module docs
        // step 3): buffered microtasks may build subtrees, so they run
        // under the world ambient, before `finish` retires the cursor.
        runtime_shared::scheduling::drain_buffered_microtasks();
        // Capture the per-world viewport ctx AFTER the build (same
        // rationale as `start_in`: the derived-bucket memo captures the
        // breakpoint table at creation, and apps install custom tables
        // inside their build). A ctx created mid-build seeded from the
        // SSR viewport written above, so the adopted first render
        // agreed with the server about the breakpoint; the REAL window
        // size is pushed post-finish (below).
        let vp_sig = runtime_vocabulary::viewport::viewport_ctx().size_signal();
        (vp_sig, realized)
    });

    // Single-root contract, same as `start_in`.
    let mut roots = realized.collect_nodes();
    let root = match roots.len() {
        1 => roots.pop().expect("len checked"),
        n => panic!(
            "backend_web::newcore::hydrate: the app root must contribute exactly one \
             top-level node (got {n}) — wrap fragment/multi-root trees in a view"
        ),
    };
    // Exits hydration mode + ends microtask buffering. The root was
    // adopted (it IS the mount's first child), so `finish` returns
    // without clearing — the server's DOM stays live, no flash.
    WebBackend::finish_impl(&mut *backend.borrow_mut(), root);

    // Commit anything staged during mount — AFTER `finish`, so reactive
    // rebuilds triggered by staged writes run off the hydration path
    // (fresh creates), never against a retired cursor.
    world.flush();

    // Install the flush driver — same two reachability points as
    // `start_in`: the author-callback wrappers in the caps impls and the
    // scheduler/executor post-dispatch hook. Installed AFTER `finish`, so
    // nothing can flush inside the adoption window.
    crate::dispatch_hook::install_dispatch_hook(schedule_flush);
    FLUSH_WORLD.with(|w| *w.borrow_mut() = Some(world.clone()));
    APP.with(|slot| {
        *slot.borrow_mut() = Some(App {
            realized,
            _backend: backend,
            _registry: registry,
            world,
        })
    });

    // Live viewport source + one immediate push of the REAL window size:
    // the build ran at the SSR-assumed viewport; if the client window
    // differs, the staged write commits on the scheduled flush and
    // breakpoint-dependent reactivity reconciles (off the hydration
    // path — fresh creates, same posture as any post-boot resize).
    super::install_viewport_source(vp_sig);
    // `font_metrics` signals follow web fonts as they load.
    crate::font_metrics::install_fonts_listener();
    super::push_current_viewport_now(vp_sig);
    // Soft-keyboard avoidance (mobile browsers) — see `keyboard_source`.
    crate::keyboard_source::install_keyboard_source();
    // Focus / visibility / reduce-motion / pointer kind / activation —
    // after adoption, like the viewport push: the server rendered the
    // defaults, the real values land on the scheduled flush.
    crate::app_state_source::install();
}

// ===========================================================================
// Browser-side tests. They need a real DOM — there is no native-Rust
// test path for this boot, so ALL its coverage lives here. Run
// as tests.rs's module docs describe, with `--features hydrate` (not
// `wasm-pack test`, which bypasses the repo's wasm32 test runner).
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_scene::Host;
    use runtime_vocabulary::builders::IntoSceneElement;
    use runtime_vocabulary::{button, text, view};
    use runtime_world::signal;
    use web_glue::{JsCast, JsValue};
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    /// Recreate a fresh `#app` mount seeded with `inner_html` — the
    /// hand-built stand-in for SSR output (server-shaped DOM: the same
    /// tags, in the same pre-order, that `backend_ssr` emits for the
    /// fixture tree — anchors included, since SSR renders anchored).
    fn setup_prerendered(inner_html: &str) -> web_glue::dom::Element {
        let document = web_glue::dom::window().unwrap().document().unwrap();
        if let Some(prior) = document.get_element_by_id("app") {
            prior.remove();
        }
        let el = document.create_element("div").unwrap();
        el.set_id("app");
        el.set_inner_html(inner_html);
        document.body().unwrap().append_child(&el).unwrap();
        el
    }

    /// Await one microtask checkpoint (lets the flush driver's queued
    /// `Promise.then` run).
    async fn microtask() {
        let promise = web_glue::js::Promise::resolve(&JsValue::UNDEFINED);
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// `el.children[i]` without the `HtmlCollection` web-sys feature
    /// (element-sibling walk; panics past the end — tests only).
    fn nth_child(el: &web_glue::dom::Element, i: usize) -> web_glue::dom::Element {
        let mut cur = el.first_element_child().expect("no element children");
        for _ in 0..i {
            cur = cur.next_element_sibling().expect("index past the end");
        }
        cur
    }

    /// SSR-shaped fixture for the shared test tree below: root view,
    /// static text, reactive text, button, a Dyn hole and a Keyed list —
    /// both under `display:contents` anchors, because SSR renders with
    /// `supports_child_splice() == false`.
    const FIXTURE: &str = "<div>\
        <span>static</span>\
        <span>n=0</span>\
        <button>inc</button>\
        <div style=\"display:contents\"><span>off</span></div>\
        <div style=\"display:contents\"><span>row1</span><span>row2</span></div>\
        </div>";

    /// The matching author tree. Returns the count signal so tests can
    /// drive post-hydration updates.
    fn fixture_tree() -> (runtime_world::Signal<i32>, Element) {
        let count = signal(0i32);
        let on = signal(false);
        let rows = signal(vec![1u32, 2]);
        let tree = view()
            .child(text().content("static"))
            .child(text().content(move || format!("n={}", count.get())))
            .child(
                button()
                    .label("inc")
                    .on_press(move || count.update(|n| n + 1)),
            )
            // Dyn hole (closure child) — anchored during hydration.
            .child(move || {
                if on.get() {
                    text().content("on").into_scene_element()
                } else {
                    text().content("off").into_scene_element()
                }
            })
            // Keyed list — anchored during hydration.
            .child(runtime_scene::keyed(
                move || rows.get(),
                |n| *n,
                |n| text().content(format!("row{n}")).build(),
            ))
            .build();
        (count, tree)
    }

    /// The anchored-mode gate: while the backend is hydrating,
    /// `Host::supports_splice` must report `false` (SSR DOM nests
    /// reactive regions under anchors; splicing would adopt the anchor
    /// as content — off by one level). After `finish`, splice again.
    #[cfg(feature = "hydrate")]
    #[wasm_bindgen_test]
    fn supports_splice_gated_off_while_hydrating() {
        let mount = setup_prerendered("<div></div>");
        let mut b = WebBackend::hydrate("#app");
        assert!(
            !Host::supports_splice(&b),
            "hydrating backend must force the anchored region path"
        );
        let root = mount
            .first_element_child()
            .unwrap()
            .unchecked_into::<web_glue::dom::Node>();
        WebBackend::finish_impl(&mut b, root);
        assert!(
            Host::supports_splice(&b),
            "post-finish regions splice as usual"
        );
    }

    /// A server-rendered button holds its icons and label `<span>`. The
    /// hydration cursor must pass over them, or the next node is matched
    /// against an icon and remounted (#3982).
    #[cfg(feature = "hydrate")]
    #[wasm_bindgen_test]
    fn regression_button_icons_drawn_3982_hydrate() {
        const ICON: runtime_shared::IconData = runtime_shared::IconData {
            view_box: (24, 24),
            paths: &["M4 4h16"],
            fill_rule: runtime_shared::FillRule::NonZero,
            filled: false,
        };
        let svg = "<svg viewBox=\"0 0 24 24\"><path d=\"M4 4h16\"></path></svg>";
        let mount = setup_prerendered(&format!(
            "<div><button>{svg}<span>Go</span></button><button>next</button></div>"
        ));
        let root = mount.first_element_child().unwrap();
        let (first, second) = (nth_child(&root, 0), nth_child(&root, 1));

        hydrate(|| {
            view()
                .child(button().label("Go").leading_icon(ICON))
                .child(button().label("next"))
                .build()
        });

        assert_eq!(root.child_element_count(), 2);
        assert!(nth_child(&root, 0).is_same_node(Some(first.as_ref())), "icon button adopted");
        assert!(nth_child(&root, 1).is_same_node(Some(second.as_ref())), "next node adopted");
    }

    /// Adoption: hydrating against server-shaped DOM reuses the server's
    /// nodes — no duplicates, identical node identity for the root, the
    /// button, the anchors and their contents.
    #[cfg(feature = "hydrate")]
    #[wasm_bindgen_test]
    fn regression_hydrate_adopts_server_dom_without_duplicates() {
        let mount = setup_prerendered(FIXTURE);
        let ssr_root = mount.first_element_child().unwrap();
        let ssr_button = nth_child(&ssr_root, 2);
        let ssr_dyn_anchor = nth_child(&ssr_root, 3);
        let ssr_dyn_content = ssr_dyn_anchor.first_element_child().unwrap();
        let ssr_keyed_anchor = nth_child(&ssr_root, 4);

        hydrate(|| fixture_tree().1);

        // No duplicate mount root, no duplicate children anywhere.
        assert_eq!(mount.child_element_count(), 1, "one root, not a rebuild");
        let live_root = mount.first_element_child().unwrap();
        assert!(
            live_root.is_same_node(Some(ssr_root.as_ref())),
            "root ADOPTED (same node), not recreated"
        );
        assert_eq!(live_root.child_element_count(), 5, "5 children as served");
        assert!(
            nth_child(&live_root, 2).is_same_node(Some(ssr_button.as_ref())),
            "button adopted"
        );
        let live_dyn_anchor = nth_child(&live_root, 3);
        assert!(
            live_dyn_anchor.is_same_node(Some(ssr_dyn_anchor.as_ref())),
            "Dyn anchor adopted (anchored-mode gate held)"
        );
        assert_eq!(
            live_dyn_anchor.child_element_count(),
            1,
            "Dyn branch adopted in place, not rebuilt beside the SSR one"
        );
        assert!(
            live_dyn_anchor
                .first_element_child()
                .unwrap()
                .is_same_node(Some(ssr_dyn_content.as_ref())),
            "Dyn branch content adopted"
        );
        let live_keyed_anchor = nth_child(&live_root, 4);
        assert!(
            live_keyed_anchor.is_same_node(Some(ssr_keyed_anchor.as_ref())),
            "Keyed anchor adopted"
        );
        assert_eq!(live_keyed_anchor.child_element_count(), 2, "2 rows, no dupes");

        super::super::stop();
    }

    /// Interactivity on ADOPTED nodes: the click closure was wired onto
    /// the server's `<button>` during adoption; clicking it stages a
    /// write that the flush driver commits — and the update lands in the
    /// ADOPTED reactive `<span>`, proving the batched-text binding
    /// targeted the server node.
    #[cfg(feature = "hydrate")]
    #[wasm_bindgen_test]
    async fn regression_hydrated_button_click_updates_adopted_dom() {
        let mount = setup_prerendered(FIXTURE);
        let ssr_count_span = nth_child(&mount.first_element_child().unwrap(), 1);

        hydrate(|| fixture_tree().1);

        let button: web_glue::dom::HtmlElement =
            nth_child(&mount.first_element_child().unwrap(), 2).unchecked_into();
        button.click();
        // The adopted button's closure is the caps-impl WRAPPED author
        // callback (`flushing0`): author fn, then `schedule_flush` → one
        // deduped microtask → flush. Two checkpoints to let it land.
        microtask().await;
        microtask().await;

        let live_span = nth_child(&mount.first_element_child().unwrap(), 1);
        assert!(
            live_span.is_same_node(Some(ssr_count_span.as_ref())),
            "reactive span is still the adopted server node"
        );
        assert_eq!(
            live_span.text_content().unwrap(),
            "n=1",
            "staged write committed into the adopted node"
        );

        super::super::stop();
    }

    /// Mismatch policy: a diverging server node triggers a subtree-local remount — the stale
    /// SSR node is swapped out for the fresh build IN PLACE, and the
    /// siblings AFTER the divergence still adopt.
    #[cfg(feature = "hydrate")]
    #[wasm_bindgen_test]
    fn regression_hydrate_mismatch_remounts_subtree_siblings_still_adopt() {
        // Server "rendered" a <p> where the client renders a text <span>.
        let bad = FIXTURE.replace("<span>static</span>", "<p>static</p>");
        let mount = setup_prerendered(&bad);
        let ssr_root = mount.first_element_child().unwrap();
        let ssr_button = nth_child(&ssr_root, 2);

        hydrate(|| fixture_tree().1);

        let live_root = mount.first_element_child().unwrap();
        assert!(
            live_root.is_same_node(Some(ssr_root.as_ref())),
            "root still adopted"
        );
        assert_eq!(live_root.child_element_count(), 5, "stale <p> replaced, not doubled");
        let first = nth_child(&live_root, 0);
        assert_eq!(
            first.tag_name().to_lowercase(),
            "span",
            "diverged child remounted fresh as the client's <span>"
        );
        assert!(
            nth_child(&live_root, 2).is_same_node(Some(ssr_button.as_ref())),
            "siblings after the divergence still adopt (cursor resynced)"
        );

        super::super::stop();
    }

    /// backend-ssr's markup for a page with an open full-screen overlay
    /// (`tests/open_overlay.rs` pins it): the overlay's two portal roots,
    /// scrim then content, in place between the page's text and a
    /// trailing sibling.
    const OPEN_OVERLAY: &str = r#"<div data-iv=""><span>page</span><div style="position: fixed; inset: 0; display: grid; grid-template-columns: 1fr;" data-ssr-portal="" class="ui-8fc6f9273d3f515a"><div role="button" tabindex="0" data-iv="" class="ui-ea66c542d94b36f0"></div></div><div style="position: fixed; inset: 0; display: grid; grid-template-columns: 1fr;" data-ssr-portal="" class="ui-8fc6f9273d3f515a"><div data-iv="" class="ui-a7dcb5566fd87405"><div data-iv=""><span>Delete this item?</span></div></div></div><span>after</span></div>"#;

    /// The author tree `OPEN_OVERLAY` was rendered from; `open` drops the
    /// overlay for a client that disagrees with the server.
    fn overlay_page(open: bool) -> Element {
        use runtime_shared::primitives::portal::ViewportPlacement;
        use runtime_vocabulary::builders::overlay;
        let mut page = view().child(text().content("page"));
        if open {
            page = page.child(
                overlay()
                    .placement(ViewportPlacement::FullScreen)
                    .child(view().child(text().content("Delete this item?")))
                    .build(),
            );
        }
        page.child(text().content("after")).build()
    }

    fn document() -> web_glue::dom::Document {
        web_glue::dom::window().unwrap().document().unwrap()
    }

    /// Every portal root on `<body>`, in mount order.
    fn body_portals() -> Vec<web_glue::dom::Element> {
        let all = document().query_selector_all("body > [data-portal-id]").unwrap();
        (0..all.length()).map(|i| all.item(i).unwrap().unchecked_into()).collect()
    }

    fn clear_body_portals() {
        for p in body_portals() {
            p.remove();
        }
    }

    /// Hydrating a page the server rendered with an overlay open adopted
    /// the wrong nodes: the web portal made a fresh root on `<body>` and
    /// left the cursor on the server's portal root, so the portal's first
    /// child adopted that root itself, every later node sat one level off,
    /// and the server's portal stayed in the page. Fails against that
    /// build: the trailing `<span>after</span>` is not adopted and a
    /// `[data-ssr-portal]` is left behind.
    #[cfg(feature = "hydrate")]
    #[wasm_bindgen_test]
    fn regression_hydrate_open_overlay_consumes_the_server_portal() {
        clear_body_portals();
        let mount = setup_prerendered(OPEN_OVERLAY);
        let ssr_root = mount.first_element_child().unwrap();
        let ssr_after = nth_child(&ssr_root, 3);

        hydrate(|| overlay_page(true));

        assert!(
            document().query_selector("[data-ssr-portal]").unwrap().is_none(),
            "the server's portal roots are consumed"
        );
        let live_root = mount.first_element_child().unwrap();
        assert!(live_root.is_same_node(Some(ssr_root.as_ref())), "the page root adopts");
        assert_eq!(live_root.child_element_count(), 2, "the page keeps its text and its trailing sibling");
        assert!(
            nth_child(&live_root, 1).is_same_node(Some(ssr_after.as_ref())),
            "the sibling after the overlay adopts: the cursor resumed past the server's portals"
        );
        let portals = body_portals();
        assert_eq!(portals.len(), 2, "scrim and content each have one root on <body>");
        let content = nth_child(&portals[1], 0);
        let card = nth_child(&content, 0);
        assert_eq!(card.text_content().as_deref(), Some("Delete this item?"));
        assert_eq!(card.child_element_count(), 1, "the card holds its text, not another level");
        assert_eq!(nth_child(&card, 0).tag_name().to_lowercase(), "span");

        super::super::stop();
        clear_body_portals();
    }

    /// A client that opens an overlay the server didn't render builds it
    /// fresh, and the page around it still adopts: the portal's children
    /// must not adopt the server nodes that follow it.
    #[cfg(feature = "hydrate")]
    #[wasm_bindgen_test]
    fn hydrate_an_overlay_the_server_did_not_render_builds_fresh() {
        clear_body_portals();
        let closed = setup_prerendered("<div><span>page</span><span>after</span></div>");
        let ssr_root = closed.first_element_child().unwrap();
        let ssr_after = nth_child(&ssr_root, 1);

        hydrate(|| overlay_page(true));

        let live_root = closed.first_element_child().unwrap();
        assert_eq!(live_root.child_element_count(), 2, "nothing of the overlay lands in the page");
        assert!(nth_child(&live_root, 1).is_same_node(Some(ssr_after.as_ref())), "the trailing sibling adopts");
        assert_eq!(nth_child(&live_root, 1).text_content().as_deref(), Some("after"));
        let portals = body_portals();
        assert_eq!(portals.len(), 2);
        assert_eq!(nth_child(&nth_child(&portals[1], 0), 0).text_content().as_deref(), Some("Delete this item?"));

        super::super::stop();
        clear_body_portals();
    }

    /// Empty mount → `hydrate` falls through to the fresh `start_in`
    /// boot. Works with or without the `hydrate` cargo feature.
    #[wasm_bindgen_test]
    async fn hydrate_on_empty_mount_falls_back_to_fresh_boot() {
        let mount = setup_prerendered("");
        hydrate(|| fixture_tree().1);
        assert_eq!(mount.child_element_count(), 1, "fresh boot mounted a root");
        // Static text is written synchronously at create; REACTIVE text
        // rides the batched-text registry, whose first write flushes in a
        // microtask — await it before asserting the dynamic content.
        assert!(mount.text_content().unwrap().contains("static"));
        microtask().await;
        microtask().await;
        assert!(mount.text_content().unwrap().contains("n=0"));
        super::super::stop();
    }
}

// ===========================================================================
// Native source-shape pins. The minted-class guard install is
// `cfg(idealyst_premint)` and its effect (a veto consulted deep inside
// style attach) only manifests in a full premint browser build — not
// reachable from the browser unit tests, whose builds don't carry the cfg.
// Pinning the source is the closest deterministic test (CLAUDE.md §8):
// each pin fails the moment the install line disappears from its boot
// path, which is exactly the regression shape.
// ===========================================================================

#[cfg(all(test, not(target_arch = "wasm32")))]
mod guard_pin_tests {
    /// Regression: hydrate boots ran with the minted-class guard
    /// DISARMED — `hydrate_in_with` never installed it (only
    /// `start_in_with` did), so under `--premint` a hydrated page
    /// stamped classes with no CSS behind them instead of falling back
    /// to the engine with a warning.
    #[test]
    fn regression_hydrate_boot_arms_minted_class_guard() {
        let hydrate_src = include_str!("newcore_hydrate.rs");
        let boot_src = include_str!("newcore.rs");
        for (name, src) in [("hydrate_in_with", hydrate_src), ("start_in_with", boot_src)] {
            assert!(
                src.contains("premint_guard::install_minted_class_guard()"),
                "{name}'s boot path must arm the minted-class guard before any \
                 style attaches"
            );
        }
    }

    /// The web guard scans loaded stylesheets with an inline-JS regex;
    /// the SSR/SSG server scans `premint.css` text with
    /// `runtime_shared::scan_minted_classes`. The two can never share
    /// code, and if their token grammars drift the server and client
    /// answer `minted_class_known` differently for the same class —
    /// re-introducing the hydration style divergence premint×SSR was
    /// built to avoid. This pins the JS literal to the shared pattern.
    #[test]
    fn premint_guard_js_regex_matches_shared_scanner_pattern() {
        let guard_src = include_str!("premint_guard.rs");
        assert!(
            guard_src.contains(r"(iy-[A-Za-z0-9_-]+)"),
            "premint_guard.rs's JS scan must keep the `.iy-` + \
             [A-Za-z0-9_-] token grammar of runtime_shared::scan_minted_classes; \
             change both together or server/client guard sets drift"
        );
    }
}
