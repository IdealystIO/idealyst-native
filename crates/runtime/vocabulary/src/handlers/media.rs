//! Media handlers: `image`, `icon`, `link`.

use std::rc::Rc;

use runtime_shared::image_src::with_base;
use runtime_shared::primitives::link::LinkConfig;
use runtime_shared::accessibility::{default_role, PrimitiveKind};
use runtime_scene::{Element, MountCx};
use runtime_world::{effect, Value};

use crate::caps::{A11yOps, AssetOps, IconOps, ImageOps, IntrospectionOps, LinkOps};
use crate::prims::{IconPrim, ImagePrim, LinkPrim};
use crate::style_attach::{attach_style, StyleServices};

use super::{bind_dyn, bind_value, initial_of};

/// Mount an `image`.
///
/// Sequence: guard `on_load`/`on_error` with the mounting scope
/// (`ScopeAlive`; a late load after unmount is a no-op) →
/// (`register_asset`) → `create_image(initial src, static alt)` →
/// attach_style → load/error handler installs (before the src binding,
/// so a cached decode can't race the handler) → src binding (one
/// `update_image_src` at mount for Const AND Dyn — an unconditional
/// effect) → `Dyn` alt binding → ref-fill.
///
/// A bytes image (`ImagePrim::bytes`) swaps the two src steps for
/// `create_image_bytes(initial bytes)` and a binding that calls
/// `update_image_bytes` only for bytes in a new allocation.
///
/// Every `src` passes through `image_src::with_base` first, so a
/// root-relative `/uploads/x.png` reaches every backend as the same
/// absolute URL once a base is set (`docs/image-src.md`). So does every
/// `srcset` candidate.
///
/// Hints (`srcset`, `loading`, `fetch_priority`, `intrinsic_size`): an
/// image with any is created through `create_image_hinted` (a bytes image
/// through `create_image_bytes`, then `update_image_hints`), and a
/// reactive `srcset` or size re-sends them with `update_image_hints`. For
/// a backend that doesn't pick among sources itself
/// (`picks_image_candidates` false, every native one) the `srcset` never
/// reaches it: the `src` becomes the pick of `image_sources::pick_source`,
/// recomputed when the `src`, the set, the viewport width or
/// `display_scale` changes.
pub fn mount_image<H>(cx: &mut MountCx<'_, H>, prim: ImagePrim, _children: Vec<Element>) -> H::Node
where
    H: ImageOps + StyleServices + AssetOps + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    if let Some(asset) = prim.asset {
        backend
            .borrow_mut()
            .register_asset(asset.id, asset.tag, &asset.source);
    }
    let mut prim = prim;
    // A load or decode finishes whenever the network says, often after the
    // mounting scope has been rebuilt or dropped (the web `<img>` keeps its
    // `load` listener until the element is collected). Guard both
    // callbacks so a late event is a no-op instead of a write through a
    // freed signal (#3806, `stale-signal-handle`). Done first, so the
    // sandbox's deferred `on_error` below gets the guarded one too.
    let alive = crate::callback_guard::ScopeAlive::current();
    prim.on_load = prim.on_load.map(|f| alive.wrap_ref(f));
    prim.on_error = alive.wrap0_opt(prim.on_error);
    // Bytes are already local, so a sandbox has nothing to deny (it allows
    // `data:` srcs for the same reason).
    let bytes = prim.bytes.take().map(|v| {
        let initial = initial_of(&v);
        (v, initial)
    });
    let picks = backend.borrow().picks_image_candidates();
    let mut srcset = prim.srcset.take();
    let size = prim.size.take();
    let picking = !picks && srcset.is_some();
    if picking {
        if let Some(set) = srcset.take() {
            prim.src = picked_src(prim.src, set);
        }
    }
    if let Some(policy) = crate::sandbox::current() {
        prim.src = sandboxed_src(prim.src, policy.clone(), prim.on_error.clone());
        srcset = srcset.map(|set| sandboxed_srcset(set, policy));
    }
    let (loading, fetch_priority) = (prim.loading, prim.fetch_priority);
    // The reactive half of the hints, recomputed together (`update_image_hints`
    // takes the whole set).
    let reactive_hints = matches!(srcset, Some(Value::Dyn(_))) || matches!(size, Some(Value::Dyn(_)));
    let hints_of = {
        let srcset: Option<Rc<dyn Fn() -> runtime_shared::ImageSrcSet>> = srcset.map(shared_value);
        let size: Option<Rc<dyn Fn() -> runtime_shared::ImageSize>> = size.map(shared_value);
        move || runtime_shared::ImageHints {
            srcset: srcset.as_ref().map(|f| based_srcset(f())).filter(|s| !s.is_empty()),
            loading,
            fetch_priority,
            size: size.as_ref().map(|f| f()).filter(|s| s.is_usable()),
        }
    };
    let initial_hints = hints_of();
    let (initial_alt, dyn_alt) = match prim.alt {
        Value::Const(alt) => (alt, None),
        Value::Dyn(f) => (None, Some(f)),
    };
    let initial_src = initial_of(&prim.src);
    let live_a11y = prim.a11y.resolve();
    let node = match &bytes {
        Some((_, initial)) => {
            let node = backend
                .borrow_mut()
                .create_image_bytes(initial, initial_alt.as_deref(), &prim.a11y);
            if !initial_hints.is_empty() {
                backend.borrow_mut().update_image_hints(&node, &initial_hints);
            }
            node
        }
        None if initial_hints.is_empty() => backend.borrow_mut().create_image(
            &with_base(&initial_src),
            initial_alt.as_deref(),
            &prim.a11y,
        ),
        None => backend.borrow_mut().create_image_hinted(
            &with_base(&initial_src),
            initial_alt.as_deref(),
            &prim.a11y,
            &initial_hints,
        ),
    };
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Image), |_| {});
    #[cfg(feature = "robot")]
    let _robot = crate::robot::register_mount(
        &backend,
        &node,
        crate::robot::ElementKind::Image,
        prim.test_id,
        None,
        None,
        crate::robot::MountActions::default(),
    );
    if let Some(style) = prim.style {
        attach_style(&backend, &node, style);
        #[cfg(feature = "robot")]
        crate::robot::link_interaction(&_robot);
    }
    if let Some(h) = prim.on_load {
        backend.borrow_mut().install_image_load_handler(&node, h);
    }
    if let Some(h) = prim.on_error {
        backend.borrow_mut().install_image_error_handler(&node, h);
    }
    if let Some((value, initial)) = bytes {
        // Only bytes in a new allocation reach the backend: the initial
        // value is already showing, and a re-run of the closure that hands
        // back the same `Rc` is not a new frame. Holding the last `Rc`
        // keeps no more than the node already shows.
        let b = backend.clone();
        let n = node.clone();
        let mut shown = initial;
        bind_dyn(value, move |bytes| {
            if !Rc::ptr_eq(&shown, bytes) {
                shown = bytes.clone();
                b.borrow_mut().update_image_bytes(&n, bytes);
            }
        });
    } else {
        let b = backend.clone();
        let n = node.clone();
        // A picked `src` re-runs on every viewport or scale change, mostly
        // to the same file: send only a new pick, so a resize doesn't
        // reload the image.
        // Seeded with the pick the node was created with.
        let mut sent: Option<String> = picking.then_some(initial_src);
        bind_value(prim.src, move |url| {
            if picking {
                if sent.as_deref() == Some(url.as_str()) {
                    return;
                }
                sent = Some(url.clone());
            }
            b.borrow_mut().update_image_src(&n, &with_base(url));
        });
    }
    if let Some(f) = dyn_alt {
        let b = backend.clone();
        let n = node.clone();
        let _binding = effect(move || {
            let alt = f();
            b.borrow_mut().update_image_alt(&n, alt.as_deref());
        });
    }
    if reactive_hints {
        // The creation already carried the first value; re-send only a
        // changed one.
        let b = backend.clone();
        let n = node.clone();
        let mut sent = initial_hints;
        let _binding = effect(move || {
            let hints = hints_of();
            if hints != sent {
                b.borrow_mut().update_image_hints(&n, &hints);
                sent = hints;
            }
        });
    }
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_image_handle(&node);
        fill(handle);
    }
    node
}

/// A `Value` as a shared getter, so one closure can read it from more than
/// one place.
fn shared_value<T: Clone + 'static>(v: Value<T>) -> Rc<dyn Fn() -> T> {
    match v {
        Value::Const(c) => Rc::new(move || c.clone()),
        Value::Dyn(f) => Rc::from(f),
    }
}

/// `set` with every candidate joined to the image base, as a `src` is.
fn based_srcset(mut set: runtime_shared::ImageSrcSet) -> runtime_shared::ImageSrcSet {
    for c in &mut set.candidates {
        c.url = with_base(&c.url).into_owned();
    }
    set
}

/// The `src` a backend that shows one file gets for an image with a
/// `srcset`: the pick (`crate::image_sources`) for the image's shown width
/// times the display scale. Reads the viewport and the scale, so the pick
/// follows a resize, a rotation or a move to another monitor. The `src`
/// binding's effect runs it and sends only a pick that changed.
fn picked_src(src: Value<String>, set: Value<runtime_shared::ImageSrcSet>) -> Value<String> {
    let src = shared_value(src);
    let set = shared_value(set);
    // The world viewport ctx (captured at mount, inside `enter`): its
    // size and scale are world signals, so the binding effect that reads
    // this closure re-runs — and re-picks — when either changes.
    let viewport = crate::viewport::viewport_ctx();
    let (size, scale) = (viewport.size_signal(), viewport.scale_signal());
    Value::Dyn(Box::new(move || {
        let (src, set) = (src(), set());
        if set.is_empty() {
            return src;
        }
        let viewport = size.get().width;
        let scale = scale.get();
        let slot = crate::image_sources::slot_width(set.sizes.as_deref(), viewport);
        crate::image_sources::pick_source(&src, &set, slot, scale).to_string()
    }))
}

/// A `srcset` inside a sandboxed tree: candidates the policy denies are
/// dropped (and reported), so a browser never fetches them.
fn sandboxed_srcset(
    set: Value<runtime_shared::ImageSrcSet>,
    policy: Rc<crate::sandbox::PrimPolicy>,
) -> Value<runtime_shared::ImageSrcSet> {
    let filter = move |mut set: runtime_shared::ImageSrcSet| {
        set.candidates.retain(|c| {
            let allowed = policy.image_allowed(&c.url);
            if !allowed {
                crate::sandbox::denied(&format!("image source `{}` (not on the sandbox's image hosts)", c.url));
            }
            allowed
        });
        set
    };
    match set {
        Value::Const(s) => Value::Const(filter(s)),
        Value::Dyn(f) => Value::Dyn(Box::new(move || filter(f()))),
    }
}

/// An image source inside a sandboxed tree ([`crate::sandbox`]): a source
/// the policy denies becomes the empty source (nothing is fetched) and
/// reports as a failed load, so a component falls back as it does for a
/// broken URL (an avatar shows its initials). `on_error` runs on the next
/// microtask, never inside the src binding's effect.
fn sandboxed_src(
    src: Value<String>,
    policy: Rc<crate::sandbox::PrimPolicy>,
    on_error: Option<runtime_shared::ImageErrorHandler>,
) -> Value<String> {
    let filter = move |url: String| -> String {
        if policy.image_allowed(&url) {
            return url;
        }
        crate::sandbox::denied(&format!("image source `{url}` (not on the sandbox's image hosts)"));
        if let Some(on_error) = on_error.clone() {
            runtime_shared::schedule_microtask(move || on_error());
        }
        String::new()
    };
    match src {
        Value::Const(url) => Value::Const(filter(url)),
        Value::Dyn(f) => Value::Dyn(Box::new(move || filter(f()))),
    }
}

/// Mount an `icon`.
///
/// Sequence: `create_icon(initial data, initial color)` → attach_style
/// → `Dyn` data binding → `Dyn` color binding → stroke (inline apply +
/// `Dyn` binding — inline apply THEN the effect, so a `Dyn` stroke emits
/// two `update_icon_stroke` at mount) →
/// draw-in (snap to `from`, animate on the next microtask) → ref-fill.
///
/// Microtask scheduling rides `runtime_shared::schedule_microtask` (the
/// host-installed scheduler every backend wires; synchronous fallback
/// without one).
pub fn mount_icon<H>(cx: &mut MountCx<'_, H>, mut prim: IconPrim, _children: Vec<Element>) -> H::Node
where
    H: IconOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let (initial_data, dyn_data) = match prim.data {
        Value::Const(d) => (d, None),
        Value::Dyn(f) => (f(), Some(f)),
    };
    let (initial_color, dyn_color) = match prim.color {
        None => (None, None),
        Some(Value::Const(c)) => (Some(c), None),
        Some(Value::Dyn(f)) => (Some(f()), Some(f)),
    };
    let live_a11y = prim.a11y.resolve();
    let node = backend
        .borrow_mut()
        .create_icon(&initial_data, initial_color.as_ref(), &prim.a11y);
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Icon), |_| {});
    // Passive/visual primitive: no actions, but findable by test_id +
    // kind (see `mount_activity_indicator`).
    #[cfg(feature = "robot")]
    let _robot = crate::robot::register_mount(
        &backend,
        &node,
        crate::robot::ElementKind::Icon,
        prim.test_id,
        None,
        None,
        crate::robot::MountActions::default(),
    );
    if let Some(style) = prim.style {
        attach_style(&backend, &node, style);
        #[cfg(feature = "robot")]
        crate::robot::link_interaction(&_robot);
    }
    if let Some(f) = dyn_data {
        let b = backend.clone();
        let n = node.clone();
        let _binding = effect(move || {
            let data = f();
            b.borrow_mut().update_icon_data(&n, &data);
        });
    }
    if let Some(f) = dyn_color {
        let b = backend.clone();
        let n = node.clone();
        let _binding = effect(move || {
            let color = f();
            b.borrow_mut().update_icon_color(&n, &color);
        });
    }
    if let Some(stroke) = prim.stroke {
        let initial = initial_of(&stroke);
        backend.borrow_mut().update_icon_stroke(&node, initial);
        let b = backend.clone();
        let n = node.clone();
        bind_dyn(stroke, move |&progress| {
            b.borrow_mut().update_icon_stroke(&n, progress);
        });
    }
    if let Some(anim) = prim.draw_in {
        backend.borrow_mut().update_icon_stroke(&node, anim.from);
        let b = backend.clone();
        let n = node.clone();
        runtime_shared::schedule_microtask(move || {
            b.borrow_mut().animate_icon_stroke(
                &n,
                anim.from,
                anim.to,
                anim.duration_ms,
                anim.easing,
                anim.infinite,
                anim.autoreverses,
            );
        });
    }
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_icon_handle(&node);
        fill(handle);
    }
    node
}

/// `url#anchor`, or `url` without an anchor.
fn with_fragment(url: &str, anchor: Option<&str>) -> String {
    match anchor {
        Some(name) => format!("{url}{}", super::nav_anchor::fragment_suffix(name)),
        None => url.to_string(),
    }
}

/// Follow a link's live `url`, `anchor` and `target`. A live `anchor` is
/// part of the href; a live `target` is resolved against the current url
/// (a fixed one was resolved once, from the first url).
fn bind_link_href<H: LinkOps + 'static>(
    backend: &Rc<std::cell::RefCell<H>>,
    node: &H::Node,
    url: Value<String>,
    anchor: Option<Rc<dyn Fn() -> String>>,
    target: Value<runtime_shared::primitives::link::LinkTarget>,
    external: bool,
    shown_new_tab: bool,
) {
    let live_target = match target {
        Value::Dyn(f) => Some(f),
        Value::Const(_) => None,
    };
    let url: Rc<dyn Fn() -> String> = match url {
        Value::Const(u) => {
            // Nothing to follow unless the anchor moves the href.
            Rc::new(move || u.clone())
        }
        Value::Dyn(f) => {
            let f: Rc<dyn Fn() -> String> = Rc::from(f);
            let (b, n, url, anchor) = (backend.clone(), node.clone(), f.clone(), anchor.clone());
            let _ = effect(move || {
                let href = with_fragment(&url(), anchor.as_ref().map(|a| a()).as_deref());
                b.borrow_mut().update_link_url(&n, &href);
            });
            f
        }
    };
    if let Some(anchor) = anchor {
        let (b, n, url) = (backend.clone(), node.clone(), url.clone());
        super::bind_changes(move || anchor(), move |name| {
            let href = with_fragment(&runtime_world::untrack(|| url()), Some(name));
            b.borrow_mut().update_link_url(&n, &href);
        });
    }
    if let Some(target) = live_target {
        let (b, n) = (backend.clone(), node.clone());
        let mut shown = shown_new_tab;
        let _ = effect(move || {
            let next = target().opens_new_tab(&url(), external);
            if next != shown {
                shown = next;
                runtime_world::untrack(|| b.borrow_mut().update_link_new_tab(&n, next));
            }
        });
    }
}

/// Mount a `link`.
///
/// Sequence: build [`LinkConfig`] (external links default activation to
/// the platform URL opener; route links resolve the ambient
/// [`LinkActivator`](crate::prims::LinkActivator) AT MOUNT, and
/// mounted-outside-any-navigator links silently no-op on activation;
/// links with none of
/// callback/external/route panic) → `create_link` → children →
/// attach_style → `Dyn` url binding (`update_link_url`, first fire at
/// mount) → ref-fill.
pub fn mount_link<H>(cx: &mut MountCx<'_, H>, prim: LinkPrim, children: Vec<Element>) -> H::Node
where
    H: LinkOps + StyleServices + IntrospectionOps + A11yOps,
{
    match crate::sandbox::current() {
        Some(policy) => mount_link_inner(cx, sandboxed_link(prim, policy), children),
        None => mount_link_inner(cx, prim, children),
    }
}

/// A `link` inside a sandboxed tree ([`crate::sandbox`]). Every activation
/// goes through the policy: a URL link opens only when the app's
/// `open_url` says yes, a route link never navigates (a bundle reaches the
/// app's navigators only through handles its props pass), and a link with
/// its own `on_activate` runs it (bundle code, which opens nothing by
/// itself). The link is mounted as an in-app link with an empty URL, so no
/// backend opens anything natively (web's `<a href>` on a modified click,
/// or `target="_blank"` for an external link).
fn sandboxed_link(prim: LinkPrim, policy: Rc<crate::sandbox::PrimPolicy>) -> LinkPrim {
    let url = Rc::new(std::cell::RefCell::new(initial_of(&prim.url)));
    if let Value::Dyn(f) = prim.url {
        let url = url.clone();
        let _binding = effect(move || *url.borrow_mut() = f());
    }
    let on_activate: Rc<dyn Fn()> = match (prim.on_activate, prim.route_link) {
        (Some(cb), _) => cb,
        (None, Some(route)) => {
            let name = route.name;
            Rc::new(move || crate::sandbox::denied(&format!("navigation to route `{name}` from a link")))
        }
        (None, None) => Rc::new(move || {
            let url = url.borrow().clone();
            if policy.may_open(&url) {
                runtime_shared::primitives::link::open_link_by_default(&url);
            } else {
                crate::sandbox::denied(&format!("opening `{url}` from a link"));
            }
        }),
    };
    LinkPrim {
        url: Value::Const(String::new()),
        external: false,
        // A new-tab anchor is left to the browser, which would open the
        // empty href in a new tab without asking the policy.
        target: Value::Const(runtime_shared::primitives::link::LinkTarget::SameWindow),
        on_activate: Some(on_activate),
        route_link: None,
        anchor: None,
        ..prim
    }
}

fn mount_link_inner<H>(cx: &mut MountCx<'_, H>, mut prim: LinkPrim, children: Vec<Element>) -> H::Node
where
    H: LinkOps + StyleServices + IntrospectionOps + A11yOps,
{
    let backend = cx.backend().clone();
    let initial_url = initial_of(&prim.url);
    // An external link to a URL a link must not open by default
    // (`javascript:`, `file:`, an OS handler; `link_opens_by_default`) is
    // mounted as an in-app one whose activation logs the refusal: on web
    // the click is the framework's instead of the browser's, and the web
    // and SSR anchors carry no href for it. One behaviour on every backend.
    if prim.external && !runtime_shared::primitives::link::link_opens_by_default(&initial_url) {
        prim.external = false;
        prim.target = Value::Const(runtime_shared::primitives::link::LinkTarget::SameWindow);
        let url = initial_url.clone();
        prim.on_activate.get_or_insert_with(|| {
            Rc::new(move || runtime_shared::primitives::link::open_link_by_default(&url)) as Rc<dyn Fn()>
        });
    }
    let route_name = prim.route_link.as_ref().map(|r| r.name).unwrap_or("");
    // A route link's anchor rides its activation (`nav_anchor`) and its
    // href (`path#anchor`), so a modified click or a copied link lands on
    // the same section. Only a route link has a screen to scroll. A live
    // anchor is read again at each activation.
    let anchor: Option<Rc<dyn Fn() -> String>> = prim.anchor.filter(|_| prim.route_link.is_some()).map(|a| match a {
        Value::Const(name) => Rc::new(move || name.clone()) as Rc<dyn Fn() -> String>,
        Value::Dyn(f) => Rc::from(f),
    });
    let initial_anchor = anchor.as_ref().map(|f| runtime_world::untrack(|| f()));
    let href = with_fragment(&initial_url, initial_anchor.as_deref());
    let live_anchor = anchor.clone();
    let on_activate: Rc<dyn Fn()> = match (prim.on_activate, prim.route_link) {
        (Some(cb), _) => cb,
        (None, Some(route_link)) => {
            // Capture the enclosing navigator's activator NOW (mount
            // runs inside the navigator's provide window); each
            // activation reproduces fresh params and stages the
            // navigator-kind command (swap Select / stack Push).
            let ambient = runtime_world::inject::<crate::prims::LinkActivator>();
            let url = initial_url.clone();
            Rc::new(move || {
                if let Some(activator) = &ambient {
                    let params = (route_link.make_params)();
                    match anchor.as_ref().map(|f| runtime_world::untrack(|| f())) {
                        Some(name) => activator.activate_anchored(route_link.name, url.clone(), params, &name),
                        None => activator.activate(route_link.name, url.clone(), params),
                    }
                }
            })
        }
        (None, None) if prim.external => {
            let url = initial_url.clone();
            Rc::new(move || runtime_shared::primitives::link::open_link_by_default(&url))
        }
        (None, None) => panic!(
            "link(): a non-external link needs .route(...) or .on_activate(...) — a link \
             that silently does nothing is a footgun"
        ),
    };
    #[cfg(feature = "robot")]
    let robot_click = on_activate.clone();
    // Scope-guard: for an in-app link `on_activate` wraps navigator
    // push/replace dispatch, and a backend can fire it from a gesture that
    // outlives the screen. See `callback_guard`.
    let alive = crate::callback_guard::ScopeAlive::current();
    let initial_target = initial_of(&prim.target);
    let initial_new_tab = initial_target.opens_new_tab(&initial_url, prim.external);
    let config = LinkConfig {
        route: route_name,
        new_tab: initial_new_tab,
        url: href,
        external: prim.external,
        on_activate: alive.wrap0(on_activate),
    };
    let live_a11y = prim.a11y.resolve();
    let mut node = backend.borrow_mut().create_link(config, &prim.a11y);
    super::bind_a11y(&backend, &node, live_a11y, default_role(PrimitiveKind::Link), |_| {});
    // The robot's `click` is the same activation the backend wires on tap, and
    // `test_id` is honored — a link is usually an app's ONLY way to reach
    // another screen, so a dropped anchor here means automation cannot navigate
    // at all.
    #[cfg(feature = "robot")]
    let _robot = crate::robot::register_mount(
        &backend,
        &node,
        crate::robot::ElementKind::Link,
        prim.test_id,
        None,
        None,
        crate::robot::MountActions {
            click: Some(robot_click),
            ..Default::default()
        },
    );
    cx.realize_children_into(&mut node, children);
    if let Some(style) = prim.style {
        attach_style(&backend, &node, style);
        #[cfg(feature = "robot")]
        crate::robot::link_interaction(&_robot);
    }
    bind_link_href(&backend, &node, prim.url, live_anchor, prim.target, prim.external, initial_new_tab);
    if let Some(fill) = prim.ref_fill {
        let handle = backend.borrow().make_link_handle(&node);
        fill(handle);
    }
    node
}
