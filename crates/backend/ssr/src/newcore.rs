//! SSR rendering: the `runtime_scene::Host` + capability-trait surface
//! and the per-request-world render entries.
//!
//! [`SsrBackend`] implements [`runtime_scene::Host`] plus every
//! capability trait (`runtime_vocabulary::caps`). The method bodies in
//! this file are the SSR mechanism (node building, class minting,
//! `<head>` accumulation); methods SSR has nothing to do for are left to
//! the caps-trait DEFAULT bodies.
//!
//! # SSR is ANCHORED — the hydration contract
//!
//! [`Host::supports_splice`] is **hard-coded `false`**: every reactive
//! region (`Dyn`, `Keyed`) nests under a [`Host::create_anchor`]
//! `<div style="display: contents">`. The web backend's hydration boot
//! (`backend-web`'s `newcore_hydrate`) adopts SSR DOM cursor-style in
//! creation order and gates its own splice support on
//! `!is_hydrating()` — it can only adopt what an anchored render
//! produced. `newcore_host_is_anchored` pins the value.
//!
//! # Per-request worlds — the multi-world payoff
//!
//! [`render_path`]/[`render_to_string`] create a **fresh
//! [`World`] per request**: enter, realize through
//! [`runtime_vocabulary::register_builtins`], flush once, serialize,
//! drop. The kernel routes handles to their OWN world, so any number of
//! requests can render on one thread — interleaved or nested — with
//! fully independent signals, effects, and theme state
//! (`runtime_vocabulary::theme` keeps the token table / cohort / version
//! signal in world context, not thread-locals). Dropping the `Realized`
//! runs every cleanup; dropping the `World` removes its TLS registry
//! entry — nothing accumulates across requests
//! (`tests/newcore_isolation.rs` pins this with weak-probe assertions).
//!
//! # Golden output
//!
//! `tests/newcore_byte_identity.rs` compares the emitted `html` and
//! `head_css` against committed goldens in `tests/goldens/` across
//! static trees, sheet/token styling, state overlays, dyn branches,
//! keyed lists, styled-text runs, and a swap navigator with chrome. A
//! mismatch is a real rendering change, and hydration adopts this DOM
//! cursor-style, so it can break adoption too (the wasm hydrate fixtures
//! live in backend-web).
//!
//! # What SSR deliberately does NOT install
//!
//! - **No flush driver / dispatch hook.** A request renders the
//!   committed initial state; there is no event dispatch, so the single
//!   post-realize `world.flush()` is the whole commit story.
//! - **No URL sync.** The initial path is seeded through the
//!   `set_initial_path` slot; the vocabulary navigator handlers
//!   `peek_initial_path()` during mount, so deep links need no deferral.
//! - **Frames/timers are dropped** by the crate's queue-only scheduler
//!   (presence exit timers, repeat release deferrals): the live bundle
//!   drives animation after hydration, and the world drop frees
//!   everything a dropped timer would have released.
//!
//! # Server flows (SSG crawl + per-request serving)
//!
//! - **SSG crawl** ([`render_all`]): a hierarchy-driven loop over the
//!   route collector — the vocabulary navigator handlers publish their
//!   screen path patterns at mount via `record_route_paths`, so nested
//!   navigators surface their routes when their parent screen mounts. No
//!   `reset_for_ssg_render` between pages: the per-world theme tables
//!   own registration/typeface dedup, so every fresh `World`
//!   re-registers against its fresh backend by construction.
//! - **Per-request serving** ([`serve`], feature `serve`): the HTTP loop
//!   in `serve::serve_loop` (asset resolution, thread-per-request, panic
//!   fallback) with this module's [`render_path_with`] as the route
//!   renderer. The CLI's generated SSR wrapper calls it (see
//!   `crates/tools/build/ssr`).
//!
//! # Residual seams (each named, none silent)
//!
//! - **Streaming SSR**: not supported; the accumulated
//!   `HtmlNode` tree serializes at the end of the request.

use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{realize, Element, Host, Registry};
use runtime_shared::accessibility::{AccessibilityProps, Role};
use runtime_shared::StyleRules;
use runtime_vocabulary::caps;
use runtime_world::World;

use crate::{
    add_class, add_inline_style, nref, remove_attr, scheduler, set_attr,
    set_styled_class, HtmlNode, NodeRef, RenderedPage, SsrBackend, SSR_VIEWPORT,
};

// ===========================================================================
// Render entry points
// ===========================================================================

/// Render an element tree to its body HTML string on a fresh
/// per-request world. The build closure runs inside `World::enter`, so
/// free `signal()`/`effect()`/`memo()` calls work; the world (and every
/// signal/effect the render created) is torn down before this returns.
///
/// This is the minimal per-request seam ([`render_path`] adds the
/// URL/`<head>` plumbing and returns the full [`RenderedPage`]).
pub fn render_to_string<F>(build: F) -> String
where
    F: FnOnce() -> Element,
{
    render_path("/", build).html
}

/// Render an app headlessly at a given URL path (seeding the initial
/// navigator path and the [`SSR_VIEWPORT`] size), returning a
/// [`RenderedPage`].
///
/// Per-request lifecycle: fresh backend + registry + `World`; realize
/// inside `enter`; `finish` the single root; one `flush`; serialize;
/// drop the realized tree, then the world.
pub fn render_path<F>(path: &str, build: F) -> RenderedPage
where
    F: FnOnce() -> Element,
{
    render_path_with(path, |_| {}, build)
}

/// [`render_path`] with a registration seam: `register` runs after
/// [`runtime_vocabulary::register_builtins`], so apps/SDKs can register
/// their own payload handlers on the same registry before the tree
/// realizes.
#[inline]
pub fn render_path_with<S, F>(path: &str, register: S, build: F) -> RenderedPage
where
    S: FnOnce(&mut Registry<SsrBackend>),
    F: FnOnce() -> Element,
{
    render_path_with_builtins::<runtime_vocabulary::AllBuiltins, S, F>(path, register, build)
}

/// [`render_path_with`], registering only the builtin primitives `B`
/// selects.
///
/// **Must be given the same set as the client bundle that hydrates this
/// HTML.** SSR rendering a primitive the client did not register produces
/// server DOM the client cannot adopt — it takes the mismatch/remount path
/// instead of hydrating, silently losing the point of SSR. The CLI passes
/// `--primitives` to both sides for exactly this reason.
///
/// (`B` rather than `S`: `S` is already this function's registration-seam
/// closure.)
pub fn render_path_with_builtins<B, S, F>(path: &str, register: S, build: F) -> RenderedPage
where
    B: runtime_vocabulary::BuiltinSet,
    S: FnOnce(&mut Registry<SsrBackend>),
    F: FnOnce() -> Element,
{
    // Queue-only scheduler: microtasks queue and drain below; frames/timers drop (module docs).
    scheduler::ensure_installed();
    // Premint builds: arm this thread's minted-class guard from the
    // process-global set the wrapper installed at startup, so the server
    // makes the SAME premint-vs-engine-fallback decision per sheet as
    // the hydrating client (which scans the loaded CSS at boot).
    // Per-render on purpose: serve mode renders each request on a FRESH
    // thread and the guard is thread-local; export mode's single thread
    // just re-installs idempotently. No-op on non-premint servers.
    crate::arm_minted_class_guard_if_installed();
    // Seed the initial path and viewport. The vocabulary navigator
    // handlers peek the `set_initial_path` slot; the viewport seed
    // keeps breakpoint folding + sheet closures at the identical
    // SSR-assumed size (the value the served page embeds as
    // `data-ssr-viewport` for the hydrating client). Seeding runs
    // OUTSIDE the world on purpose — these slots are thread-level state,
    // exactly as backend-web's `newcore_hydrate` boot treats them.
    runtime_shared::primitives::navigator::set_initial_path(Some(path.to_string()));
    runtime_shared::set_viewport_size(SSR_VIEWPORT);

    let backend = Rc::new(RefCell::new(SsrBackend::new()));
    // Ambient environment services (platform identity, color scheme, URL
    // opener, full-screen setter, AX announcer) -> the thread-locals
    // `platform()` / `open_url()` / `announce()` etc. read. MUST precede
    // the build: a component body may read `platform()` while
    // constructing. See `runtime_vocabulary::backend`.
    runtime_vocabulary::backend::install_env_services(&backend);
    let mut registry: Registry<SsrBackend> = Registry::new();
    runtime_vocabulary::register_builtins_with::<_, B>(&mut registry);
    register(&mut registry);
    let registry = Rc::new(registry);

    // THE per-request world. `World::new` registers it in the thread's
    // world table; the drop at the end of this function removes it —
    // N requests on one thread never accumulate reactive state.
    let world = World::new();
    let realized = world.enter(|| {
        let element = build();
        realize(&backend, &registry, element)
    });

    // Single-root contract, matching the web boot: `finish` roots the
    // HTML serialization.
    let mut roots = realized.collect_nodes();
    let root = match roots.len() {
        1 => roots.pop().expect("len checked"),
        n => panic!(
            "backend_ssr::newcore::render_path: the app root must contribute exactly one \
             top-level node (got {n}) — wrap fragment/multi-root trees in a view"
        ),
    };
    caps::LifecycleOps::finish(&mut *backend.borrow_mut(), root);

    // Commit anything staged during mount (write-backs, driver-effect
    // state) — the request's one and only flush.
    world.flush();

    // Clear in case the tree had no navigator to consume it (the root
    // navigator clears it itself).
    runtime_shared::primitives::navigator::set_initial_path(None);
    // Run any queued microtasks with no backend borrow held.
    scheduler::drain();

    let page = {
        let b = backend.borrow();
        RenderedPage {
            html: b.into_html(),
            metadata: b.metadata.clone(),
            head_css: b.head_css(),
        }
    };

    // Teardown order matters: the realized tree unmounts (cleanups fire)
    // BEFORE the world — its slots' owner — dies. Then the world's drop
    // removes it from the thread's registry: no TLS accumulation.
    drop(realized);
    drop(world);
    page
}

/// Crawl every route reachable from the app's navigator hierarchy and
/// render each as an SSG'd page — drives `idealyst build --ssg`.
///
/// Crawl contract: the route collector
/// (`runtime_shared::primitives::navigator`) is enabled before each render; the vocabulary navigator handlers
/// publish every mounting navigator's `NavScreenEntry.path` set; the
/// loop drains discovered literal paths and queues the unrendered
/// ones, so nested navigators fall out of the same loop. Routes with
/// `:placeholder` segments are returned in
/// [`skipped_parameterized`](crate::CrawlResult::skipped_parameterized).
///
/// There is no per-page reset: registration/typeface dedup lives in the per-world theme context,
/// and each page renders on a fresh [`World`] (module docs).
pub fn render_all<S, F>(register: S, app: F) -> crate::CrawlResult
where
    S: Fn(&mut Registry<SsrBackend>),
    F: Fn() -> Element,
{
    use runtime_shared::primitives::navigator::{enable_route_collector, take_route_collector};
    use std::collections::{HashMap, HashSet, VecDeque};

    let mut pages: HashMap<String, RenderedPage> = HashMap::new();
    let mut skipped: Vec<&'static str> = Vec::new();
    let mut queue: VecDeque<String> = VecDeque::from(["/".to_string()]);
    let mut seen: HashSet<String> = HashSet::new();
    seen.insert("/".to_string());

    while let Some(path) = queue.pop_front() {
        enable_route_collector();
        let page = render_path_with(&path, |r| register(r), || app());
        let discovered = take_route_collector().unwrap_or_default();
        pages.insert(path, page);

        for p in discovered {
            if p.contains(':') {
                if !skipped.contains(&p) {
                    skipped.push(p);
                }
                continue;
            }
            let ps = p.to_string();
            if seen.insert(ps.clone()) {
                queue.push_back(ps);
            }
        }
    }

    crate::CrawlResult { pages, skipped_parameterized: skipped }
}

/// Export `app` as a static site: crawl every literal route
/// ([`render_all`]) and write each page's document to
/// [`export_path`](crate::export_path)`(out_dir, path)`. The SSG build:
/// what `idealyst build --ssg` runs, and what a hand-written
/// `src/bin/ssr.rs` calls to export without the CLI.
///
/// A route reachable only inside a lazily loaded screen is not exported:
/// the crawl renders each page once and does not wait for lazy chunks.
pub fn export_site<S, F>(
    out_dir: &std::path::Path,
    options: &crate::ExportOptions,
    register: S,
    app: F,
) -> std::io::Result<crate::ExportReport>
where
    S: Fn(&mut Registry<SsrBackend>),
    F: Fn() -> Element,
{
    let crawl = render_all(register, app);
    let mut written = Vec::with_capacity(crawl.pages.len());
    for (path, page) in &crawl.pages {
        let file = crate::export_path(out_dir, path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let html = crate::render_document(
            page,
            options.bundle_module.as_deref(),
            options.extra_head.as_deref(),
            options.premint_css.as_ref(),
        );
        std::fs::write(&file, html)?;
        written.push(file);
    }
    written.sort();
    Ok(crate::ExportReport { written, skipped_parameterized: crawl.skipped_parameterized })
}

/// Render the complete document for `path`: the per-request body of
/// [`serve`] and of the axum adapter (`crate::axum::router`).
#[cfg(any(feature = "serve", feature = "axum"))]
pub(crate) fn render_page_document<A, R>(path: &str, config: &crate::serve::DocumentParts, register: &R, app: &A) -> String
where
    A: Fn() -> Element,
    R: Fn(&mut Registry<SsrBackend>),
{
    let page = render_path_with(path, |r| register(r), || app());
    crate::render_document(
        &page,
        config.bundle_module.as_deref(),
        config.extra_head.as_deref(),
        config.premint_css.as_ref(),
    )
}

/// Serve `app` over HTTP at `addr` (feature `serve`) through the shared
/// HTTP loop (`serve_loop`: static assets under `static_dir`, thread-per-request
/// render, panic → 500 fallback) with this module's
/// [`render_path_with`] as the per-request renderer. `register` is the
/// scene-registry seam ([`render_path_with`]'s `register`, cloned per
/// request).
#[cfg(feature = "serve")]
pub fn serve<A, R>(
    addr: &str,
    config: crate::ServeConfig,
    register: R,
    app: A,
) -> std::io::Result<()>
where
    A: Fn() -> Element + Send + Sync + Clone + 'static,
    R: Fn(&mut Registry<SsrBackend>) + Send + Sync + Clone + 'static,
{
    let parts = crate::serve::DocumentParts::of(&config);
    crate::serve::serve_loop(addr, config, move |path| render_page_document(path, &parts, &register, &app))
}

// ===========================================================================
// Host — the structural seam
// ===========================================================================

impl Host for SsrBackend {
    type Node = NodeRef;

    fn insert(&mut self, parent: &mut Self::Node, child: Self::Node) {
        parent.borrow_mut().children.push(child);
    }

    // `insert_many` is deliberately NOT implemented: `Host`'s default
    // N-x-`insert` loop is exactly the order SSR needs.

    fn insert_at(&mut self, parent: &mut Self::Node, child: Self::Node, index: usize) {
        let mut p = parent.borrow_mut();
        let index = index.min(p.children.len());
        p.children.insert(index, child);
    }

    /// No-op. Never reached:
    /// [`supports_splice`](Self::supports_splice) is `false`, so every
    /// reactive region tears down through `clear_children` on its own
    /// anchor.
    fn remove_child(&mut self, _parent: &Self::Node, _child: &Self::Node) {
        // default: no-op
    }

    fn clear_children(&mut self, node: &Self::Node) {
        node.borrow_mut().children.clear();
    }

    fn create_anchor(&mut self) -> Self::Node {
        // `display: contents` (matching web) keeps the `when`/`switch`/
        // `each` placeholder layout-transparent: the branch's children
        // inherit the surrounding flex/sizing context and a
        // `position: sticky` child gets the real parent as its containing
        // block (without this, the opaque anchor is a short containing
        // block and sticky stops sticking — e.g. the docs "On this page"
        // rail).
        let mut node = HtmlNode::new("div");
        node.style = Some(css::REACTIVE_ANCHOR_STYLE.to_string());
        nref(node)
    }

    /// Hard `false`, a load-bearing invariant: the web hydration boot
    /// adopts the anchors this render emits, so SSR must stay ANCHORED.
    /// Pinned by `newcore_host_is_anchored`.
    fn supports_splice(&self) -> bool {
        false
    }
}

// ===========================================================================
// App environment + lifecycle
// ===========================================================================

impl caps::AppEnvOps for SsrBackend {
    /// Rendered once and served: SDKs register their document handlers
    /// (canvas emits a bare `<canvas>`) and probe no hardware.
    const OUTPUT: caps::HostOutput = caps::HostOutput::Document;

    fn platform(&self) -> runtime_shared::Platform {
        runtime_shared::Platform::Web
    }

    /// A server has no reader to ask, so it renders the LIGHT palette and
    /// says so. The alternate palettes ride the emitted
    /// `prefers-color-scheme` rules
    /// (`caps::StyleOps::install_theme_palettes`), which is what makes the
    /// first paint match a dark-preferring reader — the render itself
    /// stays deterministic, which SSG requires (one HTML file serves
    /// everyone).
    ///
    /// Reporting `Light` rather than inheriting the trait's `Auto`
    /// default is deliberate. Every app spells the check
    /// `matches!(color_scheme(), ColorScheme::Dark)`, so `Auto` already
    /// produced the light branch — but silently, while claiming no
    /// preference was known. Naming it makes the emitted `:root` block
    /// and the reported scheme agree, which is the invariant the palette
    /// deltas are computed against.
    fn color_scheme(&self) -> runtime_shared::ColorScheme {
        runtime_shared::ColorScheme::Light
    }

    fn set_page_metadata(&mut self, meta: &runtime_shared::PageMetadata) {
        self.metadata = meta.clone();
    }

    fn set_app_background(&mut self, color: &runtime_shared::Tokenized<runtime_shared::Color>) {
        self.app_bg = Some(color.clone());
    }

    fn set_scrollbar_theme(
        &mut self,
        thumb: &runtime_shared::Tokenized<runtime_shared::Color>,
        track: &runtime_shared::Tokenized<runtime_shared::Color>,
    ) {
        self.scrollbar = Some((thumb.clone(), track.clone()));
    }
}

impl caps::LifecycleOps for SsrBackend {
    fn finish(&mut self, root: Self::Node) {
        self.root = Some(root);
    }

    /// Headless render: keep `Element::Lazy` at its placeholder rather
    /// than resolving the chunk. The server can't paint lazy content (GPU
    /// canvas, etc.), and resolving it (the native loader resolves on
    /// first poll) would ship a body the client renders as a placeholder —
    /// a hydration mismatch. The live client loads the real chunk after
    /// adopting the matching placeholder.
    fn renders_lazy_chunks(&self) -> bool {
        false
    }

    /// Stamp the outlet with the structural hydration marker
    /// (`data-iy-nav-outlet="<base>"`). The emitted document is what the
    /// hydrating client's `hydrate_nav_screen_begin` queries to find the
    /// server-rendered screen position — without it the client's
    /// out-of-document-order screen build consumes the outlet's node and
    /// the whole subtree shifts one level (remount cascade).
    fn annotate_nav_outlet(&mut self, outlet: &Self::Node, base: &str) {
        set_attr(
            outlet,
            runtime_shared::primitives::navigator::NAV_OUTLET_HYDRATION_ATTR,
            base.to_string(),
        );
    }
}

// ===========================================================================
// View + input + pressable
// ===========================================================================

impl caps::ViewOps for SsrBackend {
    fn create_view(&mut self, a11y: &AccessibilityProps) -> Self::Node {
        // The marker that makes it a flex column, as on native
        // (`css::VIEW_FLEX_RESET`, which `base_reset_css` puts in `<head>`).
        let mut node = HtmlNode::new("div");
        // The ARIA attributes the web view writes (`web::a11y::apply` with
        // no inferred role), so a landmark (`role="navigation"`) or a
        // labelled group is in the first paint, not only after hydration.
        for (attr, value) in a11y.dom_attributes(None) {
            if let Some(value) = value {
                node.attrs.push((attr, value.to_string()));
            }
        }
        node.attrs.push((css::VIEW_MARKER_ATTR, String::new()));
        nref(node)
    }

    /// Carries `AnimatedValue::bind` writes onto the node (see
    /// `crate::animated`).
    fn make_view_handle(&self, node: &Self::Node) -> runtime_shared::ViewHandle {
        crate::animated::view_handle(node)
    }

    /// The anchor's `id`, as the web view writes it: a `#name` URL jumps
    /// to it in the first paint, before the bundle hydrates.
    fn set_anchor(&mut self, node: &Self::Node, name: &str) {
        node.borrow_mut().attrs.push(("id", name.to_string()));
    }

    /// CSS `scroll-margin-top`, so the browser's own jump to `#name`
    /// stops where the framework's will.
    fn set_scroll_margin_top(&mut self, node: &Self::Node, px: f32) {
        crate::set_inline_style(node, "scroll-margin-top", &format!("{px}px"));
    }
}

impl caps::InputOps for SsrBackend {
    /// Nothing to serialize: focus behavior is a live listener. A live
    /// `preserves_focus` still sends its first value during the render.
    fn set_preserves_focus(&mut self, _node: &Self::Node, _preserve: bool) {}
}

impl caps::PressableOps for SsrBackend {
    fn create_pressable(
        &mut self,
        _on_click: Rc<dyn Fn()>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // A bare clickable `<div>`, matching the web pressable: the same
        // role and ARIA attributes `web::a11y::apply` writes on the adopted
        // element, so a server-rendered checkbox announces its name and
        // state before hydration. No inline cursor — `cursor` is an
        // author/component style property (`StyleRules::cursor`), so the
        // static first paint matches the live web pressable (neither sets
        // an inline cursor) and hydration adoption stays consistent. The
        // click handler is the live bundle's job on hydration.
        let mut node = HtmlNode::new("div");
        for (attr, value) in a11y.dom_attributes(Some(Role::Button)) {
            if let Some(value) = value {
                node.attrs.push((attr, value.to_string()));
                if attr == "role" {
                    node.attrs.push(("tabindex", "0".to_string()));
                }
            }
        }
        node.attrs.push((css::VIEW_MARKER_ATTR, String::new()));
        nref(node)
    }

    /// The same markup as a release pressable: activation is a live
    /// listener the web backend attaches when it hydrates this `<div>`,
    /// so a static first paint has nothing to say about it.
    fn create_pressable_on_down(&mut self, on_press: Rc<dyn Fn()>, a11y: &AccessibilityProps) -> Self::Node {
        <Self as caps::PressableOps>::create_pressable(self, on_press, a11y)
    }

    /// Nothing to serialize, for the same reason.
    fn set_pressable_activation(
        &mut self,
        _node: &Self::Node,
        _on_press: Rc<dyn Fn()>,
        _activation: runtime_shared::PressActivation,
    ) {
    }
}

// ===========================================================================
// Text + button
// ===========================================================================

/// One child per styled run: a `<span>`, or an `<a href>` for a link, from
/// the shared `css::text_run_markup`, so hydration adopts it as-is.
fn run_children(runs: &[runtime_shared::TextRun]) -> Vec<NodeRef> {
    runs.iter()
        .map(|run| {
            let markup = css::text_run_markup(run);
            let mut child = HtmlNode::new(markup.tag);
            child.text = Some(run.text.clone());
            child.is_text = true;
            child.attrs = markup.attrs;
            child.style = markup.style;
            nref(child)
        })
        .collect()
}

impl caps::TextOps for SsrBackend {
    fn create_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        let mut node = HtmlNode::new("span");
        node.text = Some(content.to_string());
        node.is_text = true;
        // No inferred role, as on web: a text span is announced by its
        // content; an authored role (a heading) or label still prints.
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }

    // The web backend's `mark_selectable`, so a hydrated selectable text
    // already carries it.
    fn create_selectable_text(&mut self, content: &str, a11y: &AccessibilityProps) -> Self::Node {
        let node = self.create_text(content, a11y);
        crate::mark_selectable(&node);
        node
    }

    fn create_selectable_styled_text(
        &mut self,
        runs: &[runtime_shared::TextRun],
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let node = self.create_styled_text(runs, a11y);
        crate::mark_selectable(&node);
        node
    }

    fn create_styled_text(
        &mut self,
        runs: &[runtime_shared::TextRun],
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Same structure the web backend builds live (outer <span>,
        // one child per run — a `<span>`, or an `<a href>` for a link —
        // from the shared `css::text_run_markup`) so hydration adopts it
        // as-is. Run colors emit as
        // `var(--token, fallback)` and resolve against the `:root`
        // token block this backend emits — the SSR first paint is
        // theme-correct without any JS.
        let mut outer = HtmlNode::new("span");
        outer.is_text = true;
        outer.children = run_children(runs);
        let outer = nref(outer);
        crate::apply_a11y_attrs(&outer, a11y, None);
        outer
    }

    // Styled runs re-realize from the theme cohort, which can run during
    // the render (a theme installed in the app's build). Replace the run
    // children in place, as the web backend does: the trait default writes
    // the plain text into the outer span beside the old runs, rendering the
    // paragraph twice (`tests/styled_text_reapply.rs`).
    fn set_text_selectable(&mut self, node: &Self::Node, selectable: bool) {
        if selectable {
            crate::mark_selectable(node);
        } else {
            crate::unmark_selectable(node);
        }
    }

    fn update_styled_text(&mut self, node: &Self::Node, runs: &[runtime_shared::TextRun]) {
        let mut outer = node.borrow_mut();
        outer.text = None;
        outer.children = run_children(runs);
    }

    fn update_text(&mut self, node: &Self::Node, content: &str) {
        node.borrow_mut().text = Some(content.to_string());
    }
}

/// The `<svg>` the web backend's icon builds, so `WebBackend::hydrate` can
/// adopt it by tag-matching (`svg` == `svg`). Any other tag mismatches, and
/// since web's icon create doesn't honor the hydration cursor, the fresh
/// `<svg>` would land next to the stale node, leaving both.
fn icon_svg(
    data: &runtime_shared::primitives::icon::IconData,
    color: Option<&runtime_shared::Color>,
) -> HtmlNode {
    let (vw, vh) = data.view_box;
    let mut svg = HtmlNode::new("svg");
    svg.attrs
        .push(("viewBox", format!("0 0 {} {}", vw, vh)));
    svg.attrs.push(("xmlns", "http://www.w3.org/2000/svg".to_string()));
    svg.attrs.push(("width", "1em".to_string()));
    svg.attrs.push(("height", "1em".to_string()));
    // Mirror the web backend: filled icons paint the interior with the
    // icon color and disable the stroke; outlined icons stroke the
    // outline and leave the interior empty. Must match
    // `backend_web::primitives::icon::create` for hydration parity.
    let icon_color = color.map(|c| c.0.clone()).unwrap_or_else(|| "currentColor".to_string());
    if data.filled {
        svg.attrs.push(("fill", icon_color));
        svg.attrs.push(("stroke", "none".to_string()));
    } else {
        svg.attrs.push(("fill", "none".to_string()));
        svg.attrs.push(("stroke", icon_color));
        svg.attrs.push(("stroke-width", "2".to_string()));
        svg.attrs.push(("stroke-linecap", "round".to_string()));
        svg.attrs.push(("stroke-linejoin", "round".to_string()));
    }
    svg.style = Some(css::ICON_STYLE.to_string());
    let fill_rule = match data.fill_rule {
        runtime_shared::primitives::icon::FillRule::NonZero => "nonzero",
        runtime_shared::primitives::icon::FillRule::EvenOdd => "evenodd",
    };
    for path_d in data.paths {
        let mut path = HtmlNode::new("path");
        path.attrs.push(("d", (*path_d).to_string()));
        path.attrs.push(("fill-rule", fill_rule.to_string()));
        path.attrs.push(("pathLength", "1".to_string()));
        path.attrs.push(("stroke-dasharray", "1".to_string()));
        path.attrs.push(("stroke-dashoffset", "0".to_string()));
        svg.children.push(nref(path));
    }
    svg
}

/// Lay a button out as the web backend does: with icons, the content row
/// (`css::BUTTON_CONTENT_STYLE`) of leading `<svg>`, the label in a `<span>`
/// and the trailing `<svg>`; without them, the label as the button's text.
fn set_button_icons(
    button: &mut HtmlNode,
    leading_icon: Option<&runtime_shared::primitives::icon::IconData>,
    trailing_icon: Option<&runtime_shared::primitives::icon::IconData>,
) {
    let label = match button.children.iter().find(|c| c.borrow().tag == "span") {
        Some(span) => span.borrow().text.clone(),
        None => button.text.clone(),
    }
    .unwrap_or_default();
    button.children.clear();
    if leading_icon.is_none() && trailing_icon.is_none() {
        button.text = Some(label);
        return;
    }
    button.text = None;
    let rest = button.style.take().unwrap_or_default();
    let rest = rest.strip_prefix(css::BUTTON_CONTENT_STYLE).unwrap_or(&rest);
    button.style = Some(format!("{}{rest}", css::BUTTON_CONTENT_STYLE));
    if let Some(icon) = leading_icon {
        button.children.push(nref(icon_svg(icon, None)));
    }
    let mut span = HtmlNode::new("span");
    span.text = Some(label);
    button.children.push(nref(span));
    if let Some(icon) = trailing_icon {
        button.children.push(nref(icon_svg(icon, None)));
    }
}

impl caps::ButtonOps for SsrBackend {
    fn create_button(
        &mut self,
        label: &str,
        _on_click: &runtime_shared::Action,
        leading_icon: Option<&runtime_shared::primitives::icon::IconData>,
        trailing_icon: Option<&runtime_shared::primitives::icon::IconData>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let mut node = HtmlNode::new("button");
        node.text = Some(label.to_string());
        set_button_icons(&mut node, leading_icon, trailing_icon);
        // `<button>` carries its role; only an authored one prints.
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }

    fn update_button_label(&mut self, node: &Self::Node, label: &str) {
        let mut button = node.borrow_mut();
        match button.children.iter().find(|c| c.borrow().tag == "span") {
            Some(span) => span.borrow_mut().text = Some(label.to_string()),
            None => button.text = Some(label.to_string()),
        }
    }

    fn update_button_icons(
        &mut self,
        node: &Self::Node,
        leading_icon: Option<&runtime_shared::primitives::icon::IconData>,
        trailing_icon: Option<&runtime_shared::primitives::icon::IconData>,
    ) {
        set_button_icons(&mut node.borrow_mut(), leading_icon, trailing_icon);
    }
}

// ===========================================================================
// Image + icon + link
// ===========================================================================

impl caps::ImageOps for SsrBackend {
    fn create_image(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let mut node = HtmlNode::new("img");
        if let Some(url) = self.resolve_image_src(src) {
            node.attrs.push(("src", url));
        }
        node.attrs.push(("alt", alt.unwrap_or("").to_string()));
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }

    fn update_image_src(&mut self, node: &Self::Node, src: &str) {
        match self.resolve_image_src(src) {
            Some(url) => set_attr(node, "src", url),
            None => remove_attr(node, "src"),
        }
    }

    /// A reactive `alt` that changes before the page serializes; `alt` is
    /// always emitted (empty when unset), as `create_image` does.
    fn update_image_alt(&mut self, node: &Self::Node, alt: Option<&str>) {
        set_attr(node, "alt", alt.unwrap_or("").to_string());
    }

    fn create_image_hinted(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
        hints: &runtime_shared::ImageHints,
    ) -> Self::Node {
        let node = self.create_image(src, alt, a11y);
        self.update_image_hints(&node, hints);
        node
    }

    /// The same `<img>` attributes the web backend writes
    /// (`backend_web::primitives::image::apply_hints`), so a hydrating
    /// client finds them in place and rewrites nothing.
    fn update_image_hints(&mut self, node: &Self::Node, hints: &runtime_shared::ImageHints) {
        use runtime_shared::{FetchPriority, ImageLoading};
        let put = |name: &'static str, value: Option<String>| match value {
            Some(v) => set_attr(node, name, v),
            None => remove_attr(node, name),
        };
        put("loading", matches!(hints.loading, ImageLoading::Lazy).then(|| "lazy".to_string()));
        put(
            "fetchpriority",
            match hints.fetch_priority {
                FetchPriority::High => Some("high".to_string()),
                FetchPriority::Low => Some("low".to_string()),
                FetchPriority::Auto => None,
            },
        );
        let srcset = hints.srcset.as_ref().and_then(|set| {
            // Each URL resolved once (a rejected one is warned about once
            // and left out).
            let mut kept = set.clone();
            kept.candidates = set
                .candidates
                .iter()
                .filter_map(|c| {
                    let url = self.resolve_image_src(&c.url)?;
                    Some(runtime_shared::ImageCandidate { url, descriptor: c.descriptor })
                })
                .collect();
            let attr = kept.to_srcset_attr(str::to_string);
            attr.map(|a| (a, kept.sizes.clone()))
        });
        put("sizes", srcset.as_ref().and_then(|(_, sizes)| sizes.clone()));
        put("srcset", srcset.map(|(attr, _)| attr));
        let (w, h) = match hints.size {
            Some(size) if size.is_usable() => (
                Some((size.width.round() as u32).max(1).to_string()),
                Some((size.height.round() as u32).max(1).to_string()),
            ),
            _ => (None, None),
        };
        put("width", w);
        put("height", h);
    }

    /// The browser picks among the `srcset` candidates the HTML carries.
    fn picks_image_candidates(&self) -> bool {
        true
    }
}

impl SsrBackend {
    /// The `docs/image-src.md` contract for server-rendered HTML: the URL
    /// to emit as `<img src>`, or `None` to emit no `src` at all.
    ///
    /// `asset://<id>` is resolved here — emitting the literal sentinel
    /// would give the browser a URL it cannot load. A root-relative
    /// `/x.png` (no image base set) is emitted as-is, for the browser to
    /// resolve against the page, exactly as the web backend does. A
    /// rejected or unregistered src gets no `src` attribute rather than its
    /// raw text: the hydrating web backend reaches the same `<img>` with no
    /// `src`, fails it the same way, and fires `on_error` on the client —
    /// so SSR and client-only renders agree.
    fn resolve_image_src(&self, src: &str) -> Option<String> {
        use runtime_shared::image_src::{self, ImageSrc, RejectReason};
        match image_src::classify(src) {
            ImageSrc::Remote(url) | ImageSrc::Data(url) => Some(url.to_string()),
            ImageSrc::Asset(id) => self.asset_urls.get(&runtime_shared::assets::AssetId(id)).cloned(),
            ImageSrc::Rejected(RejectReason::Relative) if image_src::is_root_relative(src) => {
                Some(src.trim().to_string())
            }
            ImageSrc::Rejected(reason) => {
                image_src::warn_rejected(src, reason);
                None
            }
        }
    }
}

impl caps::IconOps for SsrBackend {
    fn create_icon(
        &mut self,
        data: &runtime_shared::primitives::icon::IconData,
        color: Option<&runtime_shared::Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let svg = icon_svg(data, color);
        // `role="img"` unless authored otherwise, as the web icon writes.
        let svg = nref(svg);
        crate::apply_a11y_attrs(&svg, a11y, Some(Role::Image));
        svg
    }
}

impl caps::LinkOps for SsrBackend {
    fn create_link(
        &mut self,
        config: runtime_shared::primitives::link::LinkConfig,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let mut node = HtmlNode::new("a");
        // Same de-defaulting reset as the web link primitive (strip the
        // browser's blue/underlined anchor styling).
        node.style = Some(css::LINK_RESET_STYLE.to_string());
        // No href for a URL a link must not open by default (`javascript:`,
        // `file:`): the page is live before hydration, and a click on a
        // `javascript:` href would run it. It gets `css::inert_link_attrs`
        // instead, as the web link writes, and keeps the link role.
        let opens = runtime_shared::primitives::link::link_opens_by_default(&config.url);
        if opens {
            node.attrs.push(("href", config.url.clone()));
        } else {
            node.attrs.extend(css::inert_link_attrs(&config.url));
        }
        node.attrs.push((css::VIEW_MARKER_ATTR, String::new()));
        // The same `target` the web link writes (`LinkConfig::new_tab`), so
        // the page behaves the same before hydration: a `mailto:` stays in
        // this tab, an explicit new-tab link opens one.
        if config.new_tab {
            node.attrs.push(("target", "_blank".to_string()));
            node.attrs.push(("rel", "noopener noreferrer".to_string()));
        }
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, (!opens).then_some(Role::Link));
        node
    }

    /// The web link's `set_href`: an allowed URL drops only
    /// `css::LINK_TARGET_ATTR`, since `role` and `tabindex` match an
    /// `<a href>`'s own.
    fn update_link_url(&mut self, node: &Self::Node, url: &str) {
        if runtime_shared::primitives::link::link_opens_by_default(url) {
            set_attr(node, "href", url.to_string());
            remove_attr(node, css::LINK_TARGET_ATTR);
        } else {
            remove_attr(node, "href");
            for (name, value) in css::inert_link_attrs(url) {
                set_attr(node, name, value);
            }
        }
    }

    fn update_link_new_tab(&mut self, node: &Self::Node, new_tab: bool) {
        if new_tab {
            set_attr(node, "target", "_blank".to_string());
            set_attr(node, "rel", "noopener noreferrer".to_string());
        } else {
            remove_attr(node, "target");
            remove_attr(node, "rel");
        }
    }
}

// ===========================================================================
// Form widgets
// ===========================================================================

impl caps::TextInputOps for SsrBackend {
    fn create_text_input(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        _on_change: Rc<dyn Fn(String)>,
        _on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        _on_blur: Option<runtime_shared::primitives::text_input::BlurHandler>,
        secure: bool,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let mut node = HtmlNode::new("input");
        node.attrs
            .push(("type", if secure { "password" } else { "text" }.to_string()));
        node.attrs.push(("value", initial_value.to_string()));
        if let Some(p) = placeholder {
            node.attrs.push(("placeholder", p.to_string()));
        }
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }

    fn update_text_input_value(&mut self, node: &Self::Node, value: &str) {
        set_attr(node,"value", value.to_string());
    }

    fn update_text_input_secure(&mut self, node: &Self::Node, secure: bool) {
        // Mirror the create-time `type` so a reactive `secure` resolved during
        // the server render emits the right input type for hydration.
        set_attr(node, "type", if secure { "password" } else { "text" }.to_string());
    }

    fn update_text_input_keyboard(
        &mut self,
        node: &Self::Node,
        keyboard: runtime_shared::primitives::text_input::KeyboardKind,
    ) {
        // Emit the same attributes the web backend writes, so the first
        // paint already carries the right mobile keyboard and hydration
        // adopts an `<input>` that matches.
        crate::apply_keyboard_attrs(node, keyboard);
    }

    fn update_text_input_return_key(
        &mut self,
        node: &Self::Node,
        key: runtime_shared::primitives::text_input::ReturnKey,
    ) {
        // The web backend's `enterkeyhint`, so hydration adopts a match.
        crate::apply_return_key_attr(node, key);
    }

    fn create_text_area(
        &mut self,
        initial_value: &str,
        placeholder: Option<&str>,
        // Soft-wrap (default) vs. the code-editor no-wrap shape. SSR
        // emits the `wrap="off"` attribute for the latter so the
        // server-rendered first paint matches what the web backend
        // adopts on hydration. (Content-height growth needs no SSR
        // attribute — it's intrinsic sizing the client reproduces.)
        wrap: bool,
        // Row bounds need no SSR attribute: the client backend's autosize
        // reproduces the floor/cap from the same primitive props on hydration
        // (rows→px is a client-side metric). Accepted to match the trait.
        _min_rows: Option<u32>,
        _max_rows: Option<u32>,
        _on_change: Rc<dyn Fn(String)>,
        _on_key_down: Option<runtime_shared::primitives::key::KeyDownHandler>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let mut node = HtmlNode::new("textarea");
        node.text = Some(initial_value.to_string());
        if let Some(p) = placeholder {
            node.attrs.push(("placeholder", p.to_string()));
        }
        if !wrap {
            node.attrs.push(("wrap", "off".to_string()));
        }
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }

    fn update_text_area_placeholder(&mut self, node: &Self::Node, placeholder: Option<&str>) {
        match placeholder {
            Some(p) => set_attr(node, "placeholder", p.to_string()),
            None => remove_attr(node, "placeholder"),
        }
    }

    /// `wrap` is the one layout prop the markup carries (see
    /// `create_text_area`).
    fn update_text_area_layout(&mut self, node: &Self::Node, wrap: bool, _min_rows: Option<u32>, _max_rows: Option<u32>) {
        if wrap {
            remove_attr(node, "wrap");
        } else {
            set_attr(node, "wrap", "off".to_string());
        }
    }

    fn update_text_area_value(&mut self, node: &Self::Node, value: &str) {
        node.borrow_mut().text = Some(value.to_string());
    }
}

impl caps::ToggleOps for SsrBackend {
    fn create_toggle(
        &mut self,
        initial_value: bool,
        _on_change: Rc<dyn Fn(bool)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let mut node = HtmlNode::new("input");
        node.attrs.push(("type", "checkbox".to_string()));
        if initial_value {
            node.attrs.push(("checked", String::new()));
        }
        // `role="switch"`, as the web toggle writes.
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, Some(Role::Switch));
        node
    }

    fn update_toggle_value(&mut self, node: &Self::Node, value: bool) {
        if value {
            set_attr(node,"checked", String::new());
        } else {
            remove_attr(node, "checked");
        }
    }
}

impl caps::SliderOps for SsrBackend {
    fn create_slider(
        &mut self,
        initial_value: f32,
        min: f32,
        max: f32,
        step: Option<f32>,
        _on_change: Rc<dyn Fn(f32)>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let mut node = HtmlNode::new("input");
        node.attrs.push(("type", "range".to_string()));
        node.attrs.push(("min", min.to_string()));
        node.attrs.push(("max", max.to_string()));
        if let Some(s) = step {
            node.attrs.push(("step", s.to_string()));
        }
        node.attrs.push(("value", initial_value.to_string()));
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }

    fn update_slider_range(&mut self, node: &Self::Node, min: f32, max: f32, step: Option<f32>) {
        set_attr(node, "min", min.to_string());
        set_attr(node, "max", max.to_string());
        match step {
            Some(s) => set_attr(node, "step", s.to_string()),
            None => remove_attr(node, "step"),
        }
    }

    fn update_slider_value(&mut self, node: &Self::Node, value: f32) {
        set_attr(node,"value", value.to_string());
    }
}

impl caps::ActivityIndicatorOps for SsrBackend {
    fn create_activity_indicator(
        &mut self,
        _size: runtime_shared::primitives::activity_indicator::ActivityIndicatorSize,
        _color: Option<&runtime_shared::Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Spinner animation is the live bundle's job; reserve a slot that
        // already says `role="progressbar"`, as the web spinner does.
        let node = nref(HtmlNode::new("div"));
        crate::apply_a11y_attrs(&node, a11y, Some(Role::Spinner));
        node
    }

    /// The server's spinner slot carries no color.
    fn update_activity_indicator_color(&mut self, _node: &Self::Node, _color: Option<&runtime_shared::Color>) {}
}

// ===========================================================================
// Scroll + safe area + virtualizer
// ===========================================================================

impl caps::ScrollOps for SsrBackend {
    fn create_scroll_view(
        &mut self,
        axis: runtime_shared::ScrollAxis,
        _on_scroll: Option<Rc<dyn Fn(f32, f32)>>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let mut node = HtmlNode::new("div");
        node.scroll = true;
        node.attrs.push((css::VIEW_MARKER_ATTR, String::new()));
        // Content sized to what it holds along X, as the live web backend
        // marks it (`css::HSCROLL_CONTENT_RESET`, in the base reset).
        if axis.scrolls_x() {
            node.attrs.push((css::HSCROLL_MARKER_ATTR, String::new()));
        }
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }

    /// CSS `scroll-padding-top` (the sticky-header band), so the browser's
    /// own jump to `#name` agrees with the framework's.
    fn set_scroll_padding_top(&mut self, node: &Self::Node, px: f32) {
        crate::set_inline_style(node, "scroll-padding-top", &format!("{px}px"));
    }

    /// Nothing scrolls on the server.
    fn update_scroll_end_threshold(&mut self, _node: &Self::Node, _px: f32) {}
}

impl caps::SafeAreaOps for SsrBackend {
    /// The server has no keyboard; `mark_keyboard_avoiding` writes nothing.
    fn update_keyboard_avoiding(&mut self, _node: &Self::Node, _avoid: runtime_shared::KeyboardAvoid) {}
}

// No two-axis grid engine on this backend yet; every `GridOps`
// method defaults, so `virtual_grid` reports itself as an
// unsupported primitive instead of silently rendering nothing.
impl caps::GridOps for SsrBackend {}

impl caps::VirtualizerOps for SsrBackend {
    fn create_virtualizer(
        &mut self,
        _callbacks: runtime_shared::VirtualizerCallbacks<Self::Node>,
        _overscan: f32,
        _layout: runtime_shared::VirtualLayout,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // First paint emits the scroll container only; the live bundle
        // mounts visible rows on boot. (Row pre-rendering for SEO of
        // virtualized content is a later enhancement.) `role="list"`, as
        // the web virtualizer writes.
        let node = nref(HtmlNode::new("div"));
        crate::apply_a11y_attrs(&node, a11y, Some(Role::List));
        node
    }

    /// The server renders the empty scroll container only, so neither of
    /// these has anything to change.
    fn update_virtualizer_layout(
        &mut self,
        _node: &Self::Node,
        _overscan: f32,
        _layout: runtime_shared::VirtualLayout,
    ) {
    }

    fn update_virtualizer_start_threshold(&mut self, _node: &Self::Node, _px: f32) {}
}

// ===========================================================================
// Graphics + portal + presence + navigator
// ===========================================================================

impl caps::GraphicsOps for SsrBackend {
    fn create_graphics(
        &mut self,
        _on_ready: runtime_shared::primitives::graphics::OnReady,
        _on_resize: runtime_shared::primitives::graphics::OnResize,
        _on_lost: runtime_shared::primitives::graphics::OnLost,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        let node = nref(HtmlNode::new("canvas"));
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }
}

impl caps::PortalOps for SsrBackend {
    /// The portal root the web backend mounts under `<body>`, placed the
    /// same way (`position: fixed` plus the target's placement, z-index
    /// from `css::PORTAL_ROOT_RESET`), so an overlay open at render time
    /// covers the page instead of sitting in document flow. It stays
    /// where the tree put it: a fixed box is placed against the viewport
    /// wherever it is, unless an ancestor sets a `transform`.
    ///
    /// An anchored portal sits centered, as the live one does until it
    /// first measures its anchor (nothing is measured here). A named
    /// portal has no placement on any backend yet and stays a plain div.
    fn create_portal(
        &mut self,
        target: runtime_shared::primitives::portal::PortalTarget,
        _on_dismiss: Option<Rc<dyn Fn()>>,
        _trap_focus: bool,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        use runtime_shared::primitives::portal::PortalTarget;
        let placement = match &target {
            PortalTarget::Viewport(p) => css::portal_viewport_placement_css(*p),
            PortalTarget::Anchor { .. } => css::PORTAL_CENTER_CSS,
            PortalTarget::Named(_) => {
                let node = nref(HtmlNode::new("div"));
                crate::apply_a11y_attrs(&node, a11y, None);
                return node;
            }
        };
        let mut node = HtmlNode::new("div");
        node.attrs.push((css::SSR_PORTAL_ATTR, String::new()));
        node.style = Some(format!("{} {}", css::PORTAL_ROOT_BASE_STYLE, placement));
        self.has_portal = true;
        let node = nref(node);
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }

    /// The same placement `create_portal` writes, for a target that changed
    /// during the render.
    fn update_portal_target(&mut self, node: &Self::Node, target: runtime_shared::primitives::portal::PortalTarget) {
        use runtime_shared::primitives::portal::PortalTarget;
        let placement = match &target {
            PortalTarget::Viewport(p) => css::portal_viewport_placement_css(*p),
            PortalTarget::Anchor { .. } => css::PORTAL_CENTER_CSS,
            PortalTarget::Named(_) => return,
        };
        node.borrow_mut().style = Some(format!("{} {}", css::PORTAL_ROOT_BASE_STYLE, placement));
    }

    /// Focus trapping is the live bundle's job.
    fn update_portal_trap_focus(&mut self, _node: &Self::Node, _trap_focus: bool) {}
}

impl caps::PresenceOps for SsrBackend {}

// Both `NavigatorOps` methods resolve to their caps DEFAULTS (no-op
// release; `navigator_attach_initial` drops the screen). Navigators
// mount through `runtime_vocabulary::handlers::navigator` over the
// Lifecycle/View caps and never call this trait.
impl caps::NavigatorOps for SsrBackend {}

// ===========================================================================
// External + document
// ===========================================================================

impl caps::ExternalOps for SsrBackend {
    fn create_external(
        &mut self,
        _type_id: std::any::TypeId,
        _type_name: &'static str,
        _payload: &Rc<dyn std::any::Any>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        // Third-party primitives register a scene-`Registry` handler
        // (`codeblock::register`, `table::register`, …) and never
        // reach this method — the registry realizes their real DOM so
        // hydration adopts it. `create_external` therefore only serves
        // `missing_primitive_placeholder`: an empty host `<div>` the
        // client bundle fills in, with the attributes the web external
        // host writes.
        let node = nref(HtmlNode::new("div"));
        crate::apply_a11y_attrs(&node, a11y, None);
        node
    }
}

impl caps::DocumentOps for SsrBackend {
    fn create_element(&mut self, tag: &str) -> Self::Node {
        // `HtmlNode.tag` is `&'static str`; intern the structural tags an
        // External handler might emit to a static (no allocation/leak).
        // Unknown tags fall back to `div`.
        let tag: &'static str = match tag {
            "pre" => "pre",
            "code" => "code",
            "p" => "p",
            "ul" => "ul",
            "ol" => "ol",
            "li" => "li",
            "blockquote" => "blockquote",
            "table" => "table",
            "thead" => "thead",
            "tbody" => "tbody",
            "tfoot" => "tfoot",
            "tr" => "tr",
            "td" => "td",
            "th" => "th",
            "section" => "section",
            "article" => "article",
            "header" => "header",
            "footer" => "footer",
            "h1" => "h1",
            "h2" => "h2",
            "h3" => "h3",
            "h4" => "h4",
            "h5" => "h5",
            "h6" => "h6",
            // A GPU external (canvas) SSR-renders only its HOST element — the
            // content paints client-side after hydration. Interning `canvas`
            // lets an SSR external handler emit the real `<canvas>` the web
            // graphics primitive adopts, instead of the `div` fallback.
            "canvas" => "canvas",
            // The video SDK's server-rendered `<video>`, which its web leg
            // adopts from the hydration cursor (#3850).
            "video" => "video",
            // The form SDK's `<form>` and the webview and maps SDKs'
            // `<iframe>`, which their web legs adopt the same way.
            "form" => "form",
            "iframe" => "iframe",
            _ => "div",
        };
        nref(HtmlNode::new(tag))
    }

    fn attach_html_class(&self, node: &Self::Node, class: &str) {
        add_class(node, class);
    }

    fn attach_html_style(&self, node: &Self::Node, prop: &str, value: &str) {
        add_inline_style(node, prop, value);
    }

    fn attach_html_attribute(&self, node: &Self::Node, name: &str, value: &str) {
        // `HtmlNode.attrs` keys are `&'static str`; intern the structural
        // attributes a handler might set, as `create_element` interns
        // tags. An unknown name is dropped LOUDLY — silently losing a
        // `colspan` would serialize a table whose columns no longer line
        // up, with nothing to say why.
        let name: &'static str = match name {
            "colspan" => "colspan",
            "rowspan" => "rowspan",
            "scope" => "scope",
            "headers" => "headers",
            "abbr" => "abbr",
            // Explicit table roles on a grid-column table, whose rows are
            // `display: contents` (the `table` SDK).
            "role" => "role",
            // The `table` SDK's row groups (`aria-label` on a group's
            // `<tbody>`) and its column-sizing rows (`aria-hidden`).
            "aria-label" => "aria-label",
            "aria-hidden" => "aria-hidden",
            // The video SDK's `<video>` (`mount_video_document`): the
            // attributes its web leg writes, so the adopted element
            // already carries them.
            "src" => "src",
            "autoplay" => "autoplay",
            "muted" => "muted",
            "controls" => "controls",
            "loop" => "loop",
            "playsinline" => "playsinline",
            "data-external-kind" => "data-external-kind",
            // The maps SDK's `<iframe>` (`mount_map_document`).
            "loading" => "loading",
            "referrerpolicy" => "referrerpolicy",
            other => {
                runtime_shared::unsupported::warn_once(
                    "ssr.attach_html_attribute",
                    &format!(
                        "SSR backend: attribute `{other}` is not interned in \
                         `attach_html_attribute`; it was not serialized"
                    ),
                );
                return;
            }
        };
        set_attr(node, name, value.to_string());
    }

    fn register_raw_css(&mut self, css: &str) {
        // Dedupe: navigator chrome registers the same layout sheet on
        // every navigator instance.
        if !self.raw_css.iter().any(|c| c == css) {
            self.raw_css.push(css.to_string());
        }
    }
}

// ===========================================================================
// Style + assets
// ===========================================================================

impl caps::StyleOps for SsrBackend {
    /// As on web: CSS supplies an unstyled text's colour and font, and SSR
    /// markup has to match what web mounts.
    fn keeps_own_text_defaults(&self) -> bool {
        true
    }

    fn apply_inline_style(&mut self, node: &Self::Node, style: &Rc<StyleRules>) {
        // The preminted inline layer (`with_inline` per-instance values —
        // safe-area insets, a per-instance typeface). Delta form ONLY:
        // the full `rules_to_css` lowering would re-assert framework
        // defaults (the flex-direction pin) and stomp the preminted
        // classes this layer rides alongside — same contract as
        // backend-web's `apply_inline_style_impl`. SSR renders each
        // request once, so append semantics suffice; later declarations
        // win within one `style` attribute anyway.
        let css = css::rules_to_css_delta(style);
        for declaration in css.split(';') {
            let declaration = declaration.trim();
            if declaration.is_empty() {
                continue;
            }
            let Some((prop, value)) = declaration.split_once(':') else {
                continue;
            };
            add_inline_style(node, prop.trim(), value.trim());
        }
    }

    fn apply_style(&mut self, node: &Self::Node, style: &Rc<StyleRules>) {
        // Match the web backend's structure: each resolved style becomes a
        // content-keyed class (`ui-<hash>`) plus one shared rule in the
        // document stylesheet — NOT an inline `style="…"`. Same
        // `hash_class_name` + `rules_to_css` as web, so a given style gets
        // the same class name and declarations on both. Dedupe by class so
        // N nodes sharing a style emit one rule (as web's `pregen` does).
        // (`shadow` is always box-shadow and `text_shadow` always
        // text-shadow now — one field per property, so text and box
        // nodes with equal rules share one class by construction.)
        let class = css::hash_class_name(&style.content_key());
        if !self.style_rules.contains_key(&class) {
            self.style_rules.insert(class.clone(), css::rules_to_css(style));
        }
        let change = set_styled_class(node, &class);
        self.book_styled_class(&class, change);
    }

    fn apply_styled_states(
        &mut self,
        node: &Self::Node,
        base: &Rc<StyleRules>,
        overlays: &[(runtime_shared::StateBits, Rc<StyleRules>)],
    ) {
        // States-only entry; delegate to the superset with no breakpoint
        // or container overlays so the combined-key + emission logic lives
        // in one place.
        self.apply_styled_variants(node, base, overlays, &[], &[]);
    }

    fn apply_styled_variants(
        &mut self,
        node: &Self::Node,
        base: &Rc<StyleRules>,
        overlays: &[(runtime_shared::StateBits, Rc<StyleRules>)],
        breakpoint_overlays: &[(runtime_shared::Breakpoint, Rc<StyleRules>)],
        container_overlays: &[(f32, Rc<StyleRules>)],
    ) {
        // Key the class by base + every state overlay + every breakpoint
        // overlay + every container overlay through `css::variant_class_key`
        // — the SINGLE SOURCE shared with the web backend. A separately
        // built key drifts from web's scheme, so the SAME stateful style
        // mints DIFFERENT classes on server vs client and hydration can't
        // reuse the server's styling.
        let combined = css::variant_class_key(
            &base.content_key(),
            overlays,
            breakpoint_overlays,
            container_overlays,
        );
        let class = css::hash_class_name(&combined);
        self.style_rules
            .entry(class.clone())
            .or_insert_with(|| css::rules_to_css(base));
        // Each overlay is a LAYER SHARE (only what its own block sets) and
        // lowers exactly as the web backend's `css::class_rule_group` does:
        // `css::layer_css` / `css::state_layer_css`, plus a `:where()`
        // companion (`css::layer_companion`: the inferred `display: flex`
        // and the column pin) for a layer that flex-promotes. Pins carry
        // no specificity, so their position in `<head>` is free; they ride
        // `media_rules` because that map holds whole rule strings.
        let locked = css::display_locked(base);
        for (state, overlay) in overlays {
            if let (Some(pseudo), Some(rank)) = (css::state_pseudo(*state), state.precedence_rank()) {
                // head_css emits `.ui-<hash>:hover:not([disabled]){ … }`
                // (the node still wears `ui-<hash>`), the class's states in
                // `StateBits::PRECEDENCE` order — see `state_rules`. The
                // (0,2,0)+ state rule wins over the (0,1,0)
                // `@media`/`@container` rules wherever it lands, and only
                // for the properties the state sets.
                self.state_rules
                    .entry((class.clone(), rank))
                    .or_insert_with(|| (pseudo, css::state_layer_css(*state, overlay, locked)));
                if let Some(companion) = css::layer_companion(overlay, locked) {
                    self.media_rules
                        .entry(format!("{class}{pseudo}~pin"))
                        .or_insert_with(|| format!(":where(.{class}{pseudo}) {{ {companion} }}"));
                }
            }
        }
        // Breakpoint overlays → `@media (min-width: …) { .ui-<hash> { … } }`.
        // Keyed by `{class}@{rank}` so `head_css`'s BTreeMap iteration emits
        // them ascending by rank (mobile-first cascade). `None` only for Xs,
        // which is never sent as an overlay.
        for (bp, overlay) in breakpoint_overlays {
            let Some(query) = css::breakpoint_media_query(*bp) else { continue };
            self.media_rules
                .entry(format!("{class}@{}", bp.rank()))
                .or_insert_with(|| format!("{query} {{ .{class} {{ {} }} }}", css::layer_css(overlay, locked)));
            if let Some(companion) = css::layer_companion(overlay, locked) {
                self.media_rules
                    .entry(format!("{class}@{}~pin", bp.rank()))
                    .or_insert_with(|| format!("{query} {{ :where(.{class}) {{ {companion} }} }}"));
            }
        }
        // Container overlays → `@container (min-width: …) { .ui-<hash> { … } }`.
        // Keyed by `{class}@cq<threshold-bits>` so each distinct threshold
        // gets its own rule; the browser resolves it against the nearest
        // `container-type` ancestor (set by `mark_container`). Stacking by
        // source order reproduces the mobile-first cascade.
        for (threshold, overlay) in container_overlays {
            let query = css::container_query_prelude(*threshold);
            self.media_rules
                .entry(format!("{class}@cq{:08x}", threshold.to_bits()))
                .or_insert_with(|| format!("{query} {{ .{class} {{ {} }} }}", css::layer_css(overlay, locked)));
            if let Some(companion) = css::layer_companion(overlay, locked) {
                self.media_rules
                    .entry(format!("{class}@cq{:08x}~pin", threshold.to_bits()))
                    .or_insert_with(|| format!("{query} {{ :where(.{class}) {{ {companion} }} }}"));
            }
        }
        let change = set_styled_class(node, &class);
        self.book_styled_class(&class, change);
    }

    fn mark_container(&mut self, node: &Self::Node) {
        // SSR mirrors web: tag the node as a containment context so
        // descendant `@container` rules resolve against it. Emitted as a
        // shared one-line class kept in `style_rules` (deduped by key).
        self.style_rules
            .entry(css::CONTAINER_TYPE_CLASS.to_string())
            .or_insert_with(|| css::CONTAINER_TYPE_BODY.to_string());
        add_class(node, css::CONTAINER_TYPE_CLASS);
    }

    // SSR opts into the web's declarative state model: interaction-state
    // overlays (`state hovered`, etc.) become CSS pseudo-class rules, so
    // hover/press/focus styling works on the static first paint with no
    // JS — same as the live web build (which the bundle takes over on
    // hydration). The event-driven `attach_states` path needs a runtime.
    fn handles_states_natively(&self) -> bool {
        true
    }

    // Viewport units ship as CSS `vw`/`vh`/…: the server has no viewport
    // to resolve them against, and the browser sizes the first paint.
    fn resolves_viewport_units_itself(&self) -> bool {
        true
    }

    fn install_tokens(&mut self, tokens: &[runtime_shared::TokenEntry]) {
        // Merge, never replace: the web backend `setProperty`s each token
        // onto its existing `:root` rule, so a second install (a base
        // theme, then an extension's token block, flushed in separate
        // windows) ADDS to the active set there. Replacing here dropped
        // the first install's tokens from the rendered output.
        self.update_tokens(tokens);
    }

    /// Capture every declared palette; `head_css` turns them into the
    /// `prefers-color-scheme` / `[data-theme]` rules that make the first
    /// paint match the reader instead of the render.
    fn install_theme_palettes(&mut self, palettes: &[runtime_shared::ThemePalette]) {
        self.palettes = palettes.to_vec();
    }

    fn update_tokens(&mut self, tokens: &[runtime_shared::TokenEntry]) {
        // Merge: `update_tokens` may carry only the changed tokens.
        for incoming in tokens {
            if let Some(slot) = self.tokens.iter_mut().find(|t| t.name == incoming.name) {
                slot.value = incoming.value.clone();
            } else {
                self.tokens.push(incoming.clone());
            }
        }
    }

    // Preminted classes resolve against the same build-time `.css` asset
    // the served page links, so SSR markup carrying them is correct on
    // first paint and adopts cleanly on hydration.
    fn supports_preminted_styles(&self) -> bool {
        true
    }

    fn apply_default_text_font(&mut self, font: Option<&runtime_shared::FontFamily>) {
        self.default_text_font = font.cloned();
    }
}

impl caps::AssetOps for SsrBackend {
    fn register_asset(
        &mut self,
        id: runtime_shared::assets::AssetId,
        kind: runtime_shared::assets::AssetTag,
        source: &runtime_shared::assets::AssetSource,
    ) {
        if self.asset_urls.contains_key(&id) {
            return;
        }
        // An `embed_asset!` image has no served file: inline its bytes as
        // a `data:` URI so the `<img>` paints on first load (the client
        // then swaps in its own blob URL for the same bytes). Other
        // `Embedded` assets (fonts) still have no URL on a headless
        // server — they'd need a runtime blob, which is web-only.
        let url = match source {
            runtime_shared::assets::AssetSource::Embedded { bytes, extension }
                if kind == runtime_shared::assets::AssetTag::Image =>
            {
                Some(css::data_uri(css::asset_mime(extension), bytes))
            }
            _ => css::asset_url(kind, source),
        };
        if let Some(url) = url {
            self.asset_urls.insert(id, url);
        }
    }

    fn register_typeface(
        &mut self,
        _id: runtime_shared::assets::TypefaceId,
        family_name: &str,
        faces: &[runtime_shared::assets::TypefaceFace],
        _fallback: runtime_shared::assets::SystemFallback,
    ) {
        for face in faces {
            if let Some(url) = self.asset_urls.get(&face.asset) {
                let rule = css::font_face_css(family_name, face, url);
                if !self.font_faces.contains(&rule) {
                    self.font_faces.push(rule);
                }
            }
        }
    }
}

// ===========================================================================
// A11y + animation + introspection
// ===========================================================================

impl caps::A11yOps for SsrBackend {
    /// A bag replaced during the render (a pressable's `a11y_state`
    /// binding settling, a presence placeholder) rewrites the node's
    /// attributes as the web backend's `update_accessibility` does, so the
    /// HTML carries the state at serialization time rather than the
    /// state at creation.
    fn update_accessibility(&mut self, node: &Self::Node, a11y: &AccessibilityProps, inferred_role: Option<Role>) {
        crate::apply_a11y_attrs(node, a11y, inferred_role);
    }
}

impl caps::AnimationOps for SsrBackend {}

impl caps::IntrospectionOps for SsrBackend {}

// ===========================================================================
// Batch + wire bindings
// ===========================================================================

impl caps::BatchOps for SsrBackend {}

impl caps::WireBindingOps for SsrBackend {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server's first paint names a checkable pressable's role and state,
    /// as the hydrated element will. SSR hard-coded `role="button"`, so a
    /// checkbox was announced as a button until the bundle ran.
    #[test]
    fn regression_ssr_pressable_writes_authored_role_and_checked_state() {
        use runtime_shared::accessibility::AccessibilityTraits;
        let attrs = |role, traits| {
            let mut b = SsrBackend::new();
            let node = <SsrBackend as caps::PressableOps>::create_pressable(
                &mut b,
                Rc::new(|| {}),
                &AccessibilityProps { role, traits, ..Default::default() },
            );
            let attrs = node.borrow().attrs.clone();
            attrs
        };
        let get = |attrs: &[(&'static str, String)], name: &str| {
            attrs.iter().find(|(a, _)| *a == name).map(|(_, v)| v.clone())
        };

        let off = attrs(Some(Role::Checkbox), AccessibilityTraits::empty());
        assert_eq!(get(&off, "role").as_deref(), Some("checkbox"));
        assert_eq!(get(&off, "aria-checked").as_deref(), Some("false"));

        let on = attrs(Some(Role::Checkbox), AccessibilityTraits::CHECKED);
        assert_eq!(get(&on, "aria-checked").as_deref(), Some("true"));

        let plain = attrs(None, AccessibilityTraits::empty());
        assert_eq!(get(&plain, "role").as_deref(), Some("button"));
        assert_eq!(get(&plain, "aria-checked"), None);
    }

    /// `text(selectable = true)` renders the `user-select: text` the live
    /// web backend sets, so a hydrated selectable text keeps it; plain text
    /// carries none.
    #[test]
    fn selectable_text_renders_user_select_text() {
        use runtime_shared::TextRun;
        let mut b = SsrBackend::new();
        let a11y = AccessibilityProps::default();
        let style = |n: NodeRef| n.borrow().style.clone().unwrap_or_default();
        let plain = <SsrBackend as caps::TextOps>::create_text(&mut b, "x", &a11y);
        assert!(!style(plain).contains("user-select"));
        let sel = <SsrBackend as caps::TextOps>::create_selectable_text(&mut b, "x", &a11y);
        assert!(style(sel).contains("user-select:text"));
        let runs = [TextRun::plain("a")];
        let sel_runs = <SsrBackend as caps::TextOps>::create_selectable_styled_text(&mut b, &runs, &a11y);
        assert!(style(sel_runs).contains("user-select:text"));
    }

    /// REGRESSION: SSR's `Host::supports_splice` must be `false`. An
    /// anchored render is what the web hydration boot adopts (module
    /// docs), and every golden in `tests/goldens/` was recorded in
    /// anchored mode. This literal assertion is the only thing standing
    /// between a typo and silently-broken hydration.
    #[test]
    fn newcore_host_is_anchored() {
        let b = SsrBackend::new();
        assert!(
            !Host::supports_splice(&b),
            "SSR Host must be anchored (hydration adopts the anchors)"
        );
    }

    /// Premint × SSR contract, attach half: a `StyleProp::Preminted`
    /// stamps every whitespace-separated class segment onto the node
    /// (additively — the hydrating client's `classList.add` then finds
    /// them already present and no-ops), and NO `iy-*` rule leaks into
    /// `head_css` — preminted attach bypasses `apply_style`, which is
    /// what lets the served page link `premint.css` without duplicating
    /// its rules inline.
    #[test]
    fn ssr_preminted_attach_stamps_class_segments_and_keeps_head_css_clean() {
        let backend = Rc::new(RefCell::new(SsrBackend::new()));
        let node = <SsrBackend as caps::ViewOps>::create_view(
            &mut *backend.borrow_mut(),
            &runtime_shared::AccessibilityProps::default(),
        );
        // Inside a World: the Preminted arm reaches the theme driver
        // (`ensure_theme_driver` creates reactive state) — same ambient
        // the real render paths provide.
        // Inline layer included: the first premint×SSG export of the
        // website panicked at `caps::StyleOps::apply_inline_style`'s
        // unreachable!() default — SSR advertised
        // `supports_preminted_styles()` without implementing the inline
        // half. (`with_inline` is common: safe-area insets, Card tint.)
        let inline = Rc::new(runtime_shared::StyleRules {
            opacity: Some(runtime_shared::Tokenized::Literal(0.5)),
            ..Default::default()
        });
        let world = runtime_world::World::new();
        let _restyle = world.enter(|| {
            runtime_vocabulary::style_attach::attach_style(
                &backend,
                &node,
                runtime_vocabulary::style_attach::StyleProp::Preminted {
                    class: std::borrow::Cow::Borrowed("iy-aaa111 iy-aaa111-tone-danger"),
                    overrides: None,
                    inline: Some(inline),
                },
            )
        });
        let n = node.borrow();
        let class_attr = n
            .attrs
            .iter()
            .find(|(k, _)| *k == "class")
            .map(|(_, v)| v.clone())
            .unwrap_or_default();
        for cls in ["iy-aaa111", "iy-aaa111-tone-danger"] {
            assert!(
                class_attr.split(' ').any(|c| c == cls),
                "segment {cls:?} stamped; got class attr {class_attr:?}"
            );
        }
        let inline_style = n.style.clone().unwrap_or_default();
        assert!(
            inline_style.contains("opacity:0.5"),
            "regression: the inline layer must land as an inline style \
             alongside the stamped classes; got {inline_style:?}"
        );
        drop(n);
        let head = backend.borrow().head_css();
        assert!(
            !head.contains("iy-"),
            "preminted rules must NOT be duplicated into the inline head CSS \
             (they live in the linked premint.css); got:\n{head}"
        );
    }

    /// Premint × SSR contract, guard half: `install_premint_classes` at
    /// process level arms the THREAD-local minted-class guard inside a
    /// render on a fresh thread — the serve-mode shape (one thread per
    /// request). An unknown class must veto (`minted_class_known` false)
    /// while an installed class passes, so the server makes the same
    /// premint-vs-fallback decision the hydrating client makes from its
    /// stylesheet scan.
    ///
    /// NOTE: the slot is a first-install-wins `OnceLock`, so this test
    /// leaves it set for the rest of the process — harmless, since no
    /// other test in this binary exercises preminted eligibility.
    #[test]
    fn premint_classes_slot_arms_guard_per_render_thread() {
        crate::install_premint_classes(vec!["iy-knownclass".to_string()]);
        let handle = std::thread::spawn(|| {
            let mut seen: Option<(bool, bool)> = None;
            let seen_ref = &mut seen;
            let _page = render_path_with(
                "/",
                |_| {},
                move || {
                    *seen_ref = Some((
                        runtime_shared::minted_class_known("iy-knownclass"),
                        runtime_shared::minted_class_known("iy-bogusclass"),
                    ));
                    runtime_vocabulary::builders::text().content("x").build()
                },
            );
            seen.expect("build ran")
        });
        let (known, bogus) = handle.join().expect("render thread");
        assert!(known, "installed class must be known during the render");
        assert!(
            !bogus,
            "unknown class must veto — the guard was armed on the render thread"
        );
    }
}
