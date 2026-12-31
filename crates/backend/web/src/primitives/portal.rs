//! The `portal` primitive — a floating subtree mounted directly to `<body>`,
//! escaping the parent's layout and clipping context.
//!
//! # Why we portal
//!
//! Modals, popovers, dropdowns, etc. need to render *above* every
//! other element in the layout, including parents with `overflow:
//! hidden`, `transform`, or `position` styles that establish new
//! stacking contexts. The browser's z-index doesn't reach across
//! those boundaries. The standard fix on the web is to "portal" —
//! render the floating content outside its logical parent, directly
//! under `<body>`, where no ancestor can clip or restack it.
//!
//! Backdrops are not the backend's concern. The framework's
//! composition layer (`primitives::overlay`) renders a backdrop
//! primitive as a child of the portal — the backend just sees a portal
//! whose children include whatever scrim the caller put there.
//!
//! # The insert hijack
//!
//! The scene calls `Host::insert(parent, child)` to
//! parent every primitive into its surrounding container. For
//! portals we don't want that — the portal element is already attached
//! to `<body>`. To keep the scene uniform, we stamp every portal-
//! created `<div>` with `data-overlay-skip-insert` and the global
//! `view::insert` checks the attribute and skips the `append_child`
//! call.

use crate::WebBackend;
// `css_num`, not `f32: Display` — a bare `{}` on an f32 reinstates core's
// ~12-15 KB flt2dec float formatter in every bundle (see css::css_num).
use css::css_num;
use runtime_shared::primitives::portal::{
    AnchorTarget, AnchoredPlacer, ElementAlign, ElementSide, PortalHandle, PortalOps, PortalTarget,
    ViewportPlacement, ViewportRect,
};
use std::cell::RefCell;
use runtime_shared::FxHashMap;
use std::rc::Rc;
use web_glue::JsCast;
use web_glue::dom::Node;

/// Per-portal runtime state. Stored in `WebBackend::portal_instances`,
/// keyed by the `data-portal-id` attribute stamped on the portal
/// element. Holds the JS closures so they stay alive while the portal
/// is mounted; dropping the instance fires `Closure::Drop`, which
/// revokes the glue callback and frees its JS-side allocation.
pub(crate) struct PortalInstance {
    /// The outer `<div>` parented to `<body>`. Removing this from
    /// `<body>` on `release` tears down the entire portal subtree.
    /// We look up by `data-portal-id` from the framework-supplied
    /// node in `release`, so this stored reference is unused at
    /// runtime — it's held purely for debugging (introspection from
    /// the instance map).
    #[allow(dead_code)]
    portal_root: web_glue::dom::Element,
    /// This portal's place on the backend's [`EscapeStack`]. Dropping it
    /// (in `release_portal`) takes the portal off the stack. Only
    /// populated when the portal has an `on_dismiss` callback.
    #[allow(dead_code)]
    escape_entry: Option<EscapeEntry>,
    /// Scroll + resize handlers that re-measure the anchor target
    /// and rewrite the content's inline `top`/`left` so the portal
    /// keeps tracking the trigger as the page scrolls or the
    /// viewport resizes. Only populated for `PortalTarget::Anchor`
    /// portals — viewport-anchored portals pin via `inset` /
    /// `transform` already.
    ///
    /// `scroll` is registered with `capture: true` because scroll
    /// events from nested scroll containers don't bubble. Each is a
    /// `web_glue::dom::Listener`, which DETACHES as it drops, so
    /// dropping the instance in `release` removes them — the browser
    /// never fires a listener whose closure is gone.
    #[allow(dead_code)]
    reposition_scroll_handler: Option<web_glue::dom::Listener>,
    #[allow(dead_code)]
    reposition_resize_handler: Option<web_glue::dom::Listener>,
    /// First-paint reposition task. The scene calls
    /// `create_portal` *before* it inserts the portal's children,
    /// so the content element has no size when we install the
    /// initial inline `top`/`left`. We schedule a one-shot
    /// `requestAnimationFrame` here that fires once the children
    /// have mounted and a paint has measured them.
    #[allow(dead_code)]
    initial_measure_task: Option<runtime_shared::ScheduledTask>,
    /// Re-places an anchored portal when its OWN rendered size changes
    /// (a menu's header search filtering its rows, async content
    /// arriving). Scroll / resize / first-paint only cover the trigger
    /// and viewport moving; without this, a panel flipped `Above` kept
    /// its stale top after shrinking and floated away from its trigger.
    /// Disconnects as it drops (`release`).
    #[allow(dead_code)]
    content_resize_watch: Option<ContentResizeWatch>,
    /// Focus-trap `focusin` handler attached to the window. Only
    /// populated when `trap_focus = true`. Routes focus back to the
    /// first focusable child of the portal when it tries to leave
    /// the subtree.
    ///
    /// `Fn`, not `FnMut`: the handler's own `.focus()` call
    /// synchronously re-dispatches `focusin`, re-entering this very
    /// closure. A `FnMut` glue closure refuses re-entry ("invoked
    /// recursively"); an `Fn` one (`Closure::new_fn`) is re-entry-safe,
    /// so the inner call runs the body and the `in_progress` flag
    /// short-circuits it.
    /// See [`install_focus_trap`].
    #[allow(dead_code)]
    focus_trap_handler: Option<web_glue::dom::Listener>,
}

/// All live portal instances, keyed by `data-portal-id`.
pub(crate) type PortalInstances = FxHashMap<u32, PortalInstance>;

/// Base inline style applied to every portal root before the
/// target-specific positioning rules are layered on top
/// ([`css::PORTAL_ROOT_BASE_STYLE`], shared with SSR).
///
/// `pointer-events` is not hardcoded: its initial value is `auto`, so a
/// portal with no `style` (modals, popovers, dropdowns) hit-tests as
/// usual, while a non-modal overlay (e.g. `ToastHost`, which fills a
/// viewport strip but must not swallow clicks in the empty band) can set
/// `pointer-events: none` through its `style` (an inline declaration
/// would beat that minted class) and have its interactive descendants
/// opt back into `pointer-events: auto`.
///
/// `z-index` is not inline either, for the same reason: the root's base
/// `z-index` (above the app's own content) is the zero-specificity
/// [`css::PORTAL_ROOT_RESET`] rule, so a `z_index` in the portal's style —
/// a [`PortalLayer::Topmost`](runtime_shared::primitives::portal::PortalLayer)
/// portal's [`TOPMOST_PORTAL_Z`](runtime_shared::primitives::portal::TOPMOST_PORTAL_Z)
/// — orders it among the portals as it does on every native backend.
const PORTAL_ROOT_BASE_STYLE: &str = css::PORTAL_ROOT_BASE_STYLE;

/// Gutter (CSS px) between the portal and the viewport edges when
/// the anchor-positioning clamp kicks in.
const EDGE_GAP: f32 = runtime_shared::primitives::portal::ANCHOR_EDGE_GAP;

pub(crate) fn create(
    b: &mut WebBackend,
    target: PortalTarget,
    on_dismiss: Option<Rc<dyn Fn()>>,
    trap_focus: bool,
) -> Node {
    let id = b.next_portal_id;
    b.next_portal_id += 1;

    // ---- Portal root: viewport-pinned, parented to <body> ----
    let portal_root = b
        .doc
        .create_element("div")
        .expect("create_element div failed");
    let _ = portal_root.set_attribute("data-portal-id", &id.to_string());
    // `data-overlay-skip-insert` keeps the framework's later
    // `insert(parent, this)` call from yanking the portal back into
    // the surrounding layout tree — see `view::insert`.
    let _ = portal_root.set_attribute("data-overlay-skip-insert", "1");

    // Apply target-specific positioning on top of the base style.
    let placement_style = position_styles_for_target(&target);
    let _ = portal_root.set_attribute(
        "style",
        &format!("{} {}", PORTAL_ROOT_BASE_STYLE, placement_style),
    );

    // ---- Attach to <body> ----
    if let Some(body) = b.doc.body() {
        let _ = body.append_child(&portal_root);
    }
    // Hydrating: the server rendered this portal in place, not on <body>,
    // so its subtree builds fresh here and the cursor skips the server's
    // copy (`WebBackend::hydrate_portal_begin`).
    b.hydrate_portal_begin(portal_root.as_ref());

    // ---- Escape (platform dismissal) ----
    //
    // For viewport-rooted portals this is the canonical "user wants
    // out" signal. Anchor portals (popovers, dropdowns) also honor
    // Escape — the caller flips their open-state signal in response.
    // Only the topmost dismissable portal hears it ([`PortalEscape`]).
    // Named portals have no window mounted, so they never register.
    let escape_entry = match (&on_dismiss, &target) {
        (Some(_), PortalTarget::Named(_)) | (None, _) => None,
        (Some(dismiss), _) => Some(b.portal_escape.register(dismiss.clone())),
    };

    // ---- Scroll / resize reposition for anchored portals ----
    //
    // Anchor portals measure the trigger and re-place themselves on
    // every scroll + resize. `capture: true` on scroll is the
    // standard trick: scroll events from nested scroll containers
    // don't bubble (spec disables bubbling for `scroll`), so a
    // `window` listener with `useCapture=true` is the only way to
    // catch ancestor scrolls without attaching one listener per
    // container.
    //
    // Viewport portals don't need re-measurement — `inset`/`transform`
    // already pin them to the viewport regardless of scroll.
    let (
        reposition_scroll_handler,
        reposition_resize_handler,
        initial_measure_task,
        content_resize_watch,
    ) = if let PortalTarget::Anchor { target: anchor_target, side, align, offset, collision_insets } = &target {
            install_anchor_reposition(
                &portal_root,
                anchor_target.clone(),
                *side,
                *align,
                *offset,
                *collision_insets,
            )
        } else {
            (None, None, None, None)
        };

    // ---- Focus trap ----
    //
    // When `trap_focus` is on, install a `focusin` listener on
    // `document` that catches focus moving outside the portal's
    // subtree and routes it back to the first focusable child. Not a
    // full WAI-ARIA dialog implementation, but enough that Tab
    // doesn't immediately escape into the page underneath.
    let focus_trap_handler = if trap_focus {
        install_focus_trap(&b.doc, portal_root.clone())
    } else {
        None
    };

    // ---- Stash the instance for cleanup ----
    b.portal_instances.insert(
        id,
        PortalInstance {
            portal_root: portal_root.clone(),
            escape_entry,
            reposition_scroll_handler,
            reposition_resize_handler,
            initial_measure_task,
            content_resize_watch,
            focus_trap_handler,
        },
    );

    portal_root.unchecked_into::<Node>()
}

// ---------------------------------------------------------------------------
// Escape → the topmost portal
// ---------------------------------------------------------------------------

/// The open portals that have an `on_dismiss`, in mount order. The last
/// one is the topmost: an overlay opened from inside another (an
/// `overlay(…, on_dismiss)` above a dismissable `Modal`) mounts after it.
///
/// Escape calls the topmost's `on_dismiss` and no other — the rule
/// `runtime_vocabulary::escape_dismiss`, macOS's `field_keys` and Android's
/// system Back follow. Not one listener per portal dismissing its own: every
/// open overlay would hear the same Escape and close together.
///
/// The backend keeps its own stack rather than reading
/// `runtime_vocabulary::escape_dismiss`: the dev client mounts portals by
/// calling `create_portal` directly, without the vocabulary's portal
/// handler that fills that registry.
#[derive(Default)]
pub(crate) struct EscapeStack {
    next_id: u64,
    entries: Vec<(u64, Rc<dyn Fn()>)>,
}

impl EscapeStack {
    /// Put a portal on top; returns its id for [`EscapeStack::remove`].
    pub(crate) fn push(&mut self, dismiss: Rc<dyn Fn()>) -> u64 {
        self.next_id += 1;
        self.entries.push((self.next_id, dismiss));
        self.next_id
    }

    pub(crate) fn remove(&mut self, id: u64) {
        self.entries.retain(|(e, _)| *e != id);
    }

    /// The `on_dismiss` an unconsumed Escape runs: the topmost portal's.
    pub(crate) fn topmost(&self) -> Option<Rc<dyn Fn()>> {
        self.entries.last().map(|(_, d)| d.clone())
    }
}

/// A portal's place on the [`EscapeStack`]; dropping it removes the portal.
pub(crate) struct EscapeEntry {
    stack: std::rc::Weak<RefCell<EscapeStack>>,
    id: u64,
}

impl Drop for EscapeEntry {
    fn drop(&mut self) {
        if let Some(stack) = self.stack.upgrade() {
            stack.borrow_mut().remove(self.id);
        }
    }
}

/// The backend's Escape dispatch: the stack plus the ONE window `keydown`
/// listener that reads it, installed with the first dismissable portal and
/// kept for the backend's life. It is never dropped from inside its own
/// callback, which a per-portal listener released by its own dismissal
/// would risk.
#[derive(Default)]
pub(crate) struct PortalEscape {
    stack: Rc<RefCell<EscapeStack>>,
    listener: Option<web_glue::dom::Listener>,
}

impl PortalEscape {
    fn register(&mut self, dismiss: Rc<dyn Fn()>) -> EscapeEntry {
        if self.listener.is_none() {
            if let Some(window) = web_glue::dom::window() {
                let stack = self.stack.clone();
                self.listener = Some(crate::glue_dom::listen(&window, "keydown", Default::default(), move |ev| {
                    let ev: web_glue::dom::KeyboardEvent = web_glue::JsCast::unchecked_into(ev);
                    // A focused field whose `on_key_down` prevented Escape
                    // keeps the overlay open (it may be closing its own
                    // dropdown) — the same rule iOS, Android and macOS
                    // dispatch by.
                    if ev.key() != "Escape" || ev.default_prevented() {
                        return;
                    }
                    // The borrow ends with the statement: the handler closes
                    // the portal, and its release unregisters it.
                    let top = stack.borrow().topmost();
                    if let Some(dismiss) = top {
                        dismiss();
                    }
                }));
            }
        }
        let id = self.stack.borrow_mut().push(dismiss);
        EscapeEntry { stack: Rc::downgrade(&self.stack), id }
    }
}

/// Tear down a portal. Removes it from `<body>`, drops the
/// closures (focus trap, scroll/resize reposition), takes it off the
/// Escape stack, and removes the instance entry.
pub(crate) fn release(b: &mut WebBackend, node: &Node) {
    let portal_root = match node.dyn_ref::<web_glue::dom::Element>() {
        Some(el) => el,
        None => return,
    };
    let id_str = portal_root
        .get_attribute("data-portal-id")
        .unwrap_or_default();
    let id: u32 = id_str.parse().unwrap_or(u32::MAX);

    // Detach from <body>.
    if let Some(body) = b.doc.body() {
        let _ = body.remove_child(portal_root.unchecked_ref());
    }

    // Every document- or window-level listener installed during
    // `create` is a `web_glue::dom::Listener` held by the instance:
    // dropping the instance DETACHES each one before its closure goes,
    // so `document` / `window` never keep a dead listener registered.
    if id != u32::MAX {
        b.portal_instances.remove(&id);
    }
}

/// `PortalOps::set_portal_hidden`: a portal whose screen is behind the
/// one shown is neither drawn nor hit-tested, and stays mounted with its
/// listeners. The root is marked `data-portal-hidden`, which the fixed
/// reset `css::PORTAL_HIDDEN_RESET` turns into `display: none`; a
/// `display: none` subtree takes no pointer events, so a click-away
/// catcher on the hidden screen can't swallow the front screen's clicks.
pub(crate) fn set_hidden(b: &mut WebBackend, node: &Node, hidden: bool) {
    let Some(root) = node.dyn_ref::<web_glue::dom::Element>() else { return };
    if hidden {
        // The reset lives in the framework sheet, which is made on first use.
        b.ensure_style_element();
        let _ = root.set_attribute("data-portal-hidden", "");
    } else {
        let _ = root.remove_attribute("data-portal-hidden");
    }
}

/// `PortalOps::portal_focus_release`: blur the document's active element
/// when it sits inside the portal. A `display: none` / hidden subtree
/// does not lose focus on its own in every browser, so keys typed after
/// the portal's screen went behind would still reach it.
pub(crate) fn focus_release(node: &Node) -> Box<dyn FnOnce()> {
    let portal = node.clone();
    Box::new(move || {
        let Some(doc) = web_glue::dom::window().and_then(|w| w.document()) else { return };
        let Some(active) = doc.active_element() else { return };
        let active_node: &Node = active.as_ref();
        if portal.is_same_node(Some(active_node)) || !portal.contains(Some(active_node)) {
            return;
        }
        if let Ok(active) = active.dyn_into::<web_glue::dom::HtmlElement>() {
            crate::pending_focus::moving_focus(|| {
                let _ = active.blur();
            });
        }
    })
}

pub(crate) fn make_handle(node: &Node) -> PortalHandle {
    let el: web_glue::dom::HtmlElement = node
        .clone()
        .dyn_into()
        .expect("portal node is not an HtmlElement");
    PortalHandle::new(Rc::new(el), &WebPortalOps)
}

struct WebPortalOps;
impl PortalOps for WebPortalOps {}

// ---------------------------------------------------------------------------
// Live props
// ---------------------------------------------------------------------------

/// The properties a placement writes (viewport table, anchor styles and the
/// measured reposition), cleared before the next placement's.
const PLACEMENT_PROPS: [&str; 10] = [
    "top", "left", "right", "bottom", "inset", "transform", "width", "max-width", "display",
    "grid-template-columns",
];

/// `PortalOps::update_portal_target`: re-place the portal, and replace its
/// anchor tracking. Other inline styles on the root are left alone.
pub(crate) fn update_target(b: &mut WebBackend, node: &Node, target: PortalTarget) {
    let Some(root) = node.dyn_ref::<web_glue::dom::Element>() else { return };
    let Some(id) = portal_layer(root) else { return };
    let style = root.unchecked_ref::<web_glue::dom::HtmlElement>().style();
    for property in PLACEMENT_PROPS {
        let _ = style.remove_property(property);
    }
    for declaration in position_styles_for_target(&target).split(';') {
        if let Some((name, value)) = declaration.split_once(':') {
            let _ = style.set_property(name.trim(), value.trim());
        }
    }
    let Some(instance) = b.portal_instances.get_mut(&id) else { return };
    let (scroll, resize, measure, watch) = match &target {
        PortalTarget::Anchor { target, side, align, offset, collision_insets } => {
            install_anchor_reposition(root, target.clone(), *side, *align, *offset, *collision_insets)
        }
        _ => (None, None, None, None),
    };
    instance.reposition_scroll_handler = scroll;
    instance.reposition_resize_handler = resize;
    instance.initial_measure_task = measure;
    instance.content_resize_watch = watch;
}

/// `PortalOps::update_portal_trap_focus`.
pub(crate) fn update_trap_focus(b: &mut WebBackend, node: &Node, trap: bool) {
    let Some(root) = node.dyn_ref::<web_glue::dom::Element>() else { return };
    let Some(id) = portal_layer(root) else { return };
    let handler = if trap { install_focus_trap(&b.doc, root.clone()) } else { None };
    if let Some(instance) = b.portal_instances.get_mut(&id) {
        instance.focus_trap_handler = handler;
    }
}

// ---------------------------------------------------------------------------
// Positioning
// ---------------------------------------------------------------------------

/// Inline CSS that positions the portal root for the given target.
/// For element anchors we attempt a one-shot measurement of the
/// target's viewport rect — if the target hasn't been mounted yet
/// (its `Ref` is still empty), we fall back to centering as a safe
/// default. The scroll/resize handlers re-measure once children
/// mount.
fn position_styles_for_target(target: &PortalTarget) -> String {
    match target {
        PortalTarget::Viewport(p) => viewport_placement_styles(*p).to_string(),
        // The insets wait for the reposition: this style only has to hold
        // until the first measured place.
        PortalTarget::Anchor { target: anchor_target, side, align, offset, collision_insets: _ } => {
            // Initial mount only — `requestAnimationFrame` will
            // remeasure and re-place after children have laid out.
            let Some(rect) = anchor_target.rect() else {
                return centered_fallback_styles().to_string();
            };
            anchor_styles(rect, *side, *align, *offset)
        }
        PortalTarget::Named(_) => {
            // No consumer yet — anything that tries to mount a named
            // portal should know it's unimplemented.
            unimplemented!("PortalTarget::Named not implemented on web")
        }
    }
}

/// CSS for the six viewport placements: the shared table in
/// [`css::portal_viewport_placement_css`], which SSR writes too.
fn viewport_placement_styles(placement: ViewportPlacement) -> &'static str {
    css::portal_viewport_placement_css(placement)
}

/// Fallback when the anchor's ref isn't filled yet at create time.
/// Matches the `Center` viewport placement so the portal lands
/// somewhere sensible until the first-paint rAF re-measures.
fn centered_fallback_styles() -> &'static str {
    css::PORTAL_CENTER_CSS
}

/// Initial-mount anchor styles. We don't know the portal's rendered
/// size yet, so we use `transform: translate(...)` to flip the
/// origin based on `side`/`align`. The reposition tick on the next
/// animation frame replaces this with a measured-and-clamped
/// inline `top`/`left`.
fn anchor_styles(rect: ViewportRect, side: ElementSide, align: ElementAlign, offset: f32) -> String {
    let (top, left) = anchor_origin_position(rect, side, align, offset);
    let transform = match side {
        ElementSide::Below | ElementSide::End => match align {
            ElementAlign::Start => "",
            ElementAlign::Center => match side {
                ElementSide::Below => "transform: translateX(-50%);",
                _ => "transform: translateY(-50%);",
            },
            ElementAlign::End => match side {
                ElementSide::Below => "transform: translateX(-100%);",
                _ => "transform: translateY(-100%);",
            },
        },
        ElementSide::Above => match align {
            ElementAlign::Start => "transform: translateY(-100%);",
            ElementAlign::Center => "transform: translate(-50%, -100%);",
            ElementAlign::End => "transform: translate(-100%, -100%);",
        },
        ElementSide::Start => match align {
            ElementAlign::Start => "transform: translateX(-100%);",
            ElementAlign::Center => "transform: translate(-100%, -50%);",
            ElementAlign::End => "transform: translate(-100%, -100%);",
        },
    };
    format!("top: {}px; left: {}px; {}", css_num(top), css_num(left), transform)
}

/// Compute the unmeasured `(top, left)` *anchor point* relative to
/// the trigger. The final visual top-left of the portal is then
/// derived via a CSS `transform: translate(...)`. Used only on
/// initial mount, before the portal has been measured.
fn anchor_origin_position(
    rect: ViewportRect,
    side: ElementSide,
    align: ElementAlign,
    offset: f32,
) -> (f32, f32) {
    match side {
        ElementSide::Below => (rect.y + rect.height + offset, anchor_horizontal(rect, align)),
        ElementSide::Above => (rect.y - offset, anchor_horizontal(rect, align)),
        ElementSide::Start => (anchor_vertical(rect, align), rect.x - offset),
        ElementSide::End => (anchor_vertical(rect, align), rect.x + rect.width + offset),
    }
}

fn anchor_horizontal(rect: ViewportRect, align: ElementAlign) -> f32 {
    match align {
        ElementAlign::Start => rect.x,
        ElementAlign::Center => rect.x + rect.width / 2.0,
        ElementAlign::End => rect.x + rect.width,
    }
}

fn anchor_vertical(rect: ViewportRect, align: ElementAlign) -> f32 {
    match align {
        ElementAlign::Start => rect.y,
        ElementAlign::Center => rect.y + rect.height / 2.0,
        ElementAlign::End => rect.y + rect.height,
    }
}

/// A `ResizeObserver` on an anchored portal's root, kept alive with its
/// callback. Dropping it disconnects the observer before the callback
/// goes, so the browser never delivers into a freed closure.
pub(crate) struct ContentResizeWatch {
    observer: web_glue::dom::ResizeObserver,
    _callback: web_glue::Closure,
}

impl Drop for ContentResizeWatch {
    fn drop(&mut self) {
        self.observer.disconnect();
    }
}

/// Observe `portal_root`'s rendered size and call `reposition` whenever
/// it changes. `None` when the browser has no `ResizeObserver` (then the
/// portal still re-places on scroll / resize, as before).
///
/// Convergence: `reposition` moves the root (`top` / `left`); a move can
/// change a shrink-to-fit `position: fixed` box's width once (squeezed at
/// an edge → natural), which delivers one more callback whose re-place
/// writes the same position. `ResizeObserver` only delivers on a size
/// change, so it settles instead of looping.
fn watch_content_resize(
    portal_root: &web_glue::dom::Element,
    reposition: Rc<dyn Fn()>,
) -> Option<ContentResizeWatch> {
    let callback = web_glue::Closure::new(move |_entries: web_glue::JsValue| {
        (reposition)();
    });
    let observer = web_glue::dom::ResizeObserver::new(callback.as_js().unchecked_ref()).ok()?;
    observer.observe(portal_root);
    Some(ContentResizeWatch { observer, _callback: callback })
}

/// Install the scroll/resize + content-resize + first-paint reposition
/// pipeline for an anchored portal. Returns the scroll/resize closures
/// and the content-resize watch (so they stay alive until
/// `release_portal` removes them) and the one-shot rAF task for the
/// initial measurement.
fn install_anchor_reposition(
    portal_root: &web_glue::dom::Element,
    target: AnchorTarget,
    side: ElementSide,
    align: ElementAlign,
    offset: f32,
    collision_insets: runtime_shared::EdgeInsets,
) -> (
    Option<web_glue::dom::Listener>,
    Option<web_glue::dom::Listener>,
    Option<runtime_shared::ScheduledTask>,
    Option<ContentResizeWatch>,
) {
    let window = match web_glue::dom::window() {
        Some(w) => w,
        None => return (None, None, None, None),
    };
    let portal_html: web_glue::dom::HtmlElement = portal_root.clone().unchecked_into();
    // One placer per portal, for its whole life: it remembers the side it
    // settled on, so a content resize re-places on THAT side (a flipped
    // menu that shrinks keeps its bottom on the trigger) instead of
    // re-picking from the requested side and jumping across the trigger.
    let placer = std::cell::Cell::new(
        AnchoredPlacer::new(side, align, offset, EDGE_GAP).with_collision_insets(collision_insets),
    );

    // Measure-based reposition: read the portal's *rendered* rect via
    // `getBoundingClientRect`, pick the side with enough room for it,
    // compute the visual top-left directly (no transform-translate
    // trick — we know the size, so we just shift the box manually),
    // and clamp the top-left so the whole rendered rect stays inside
    // the viewport.
    let reposition: Rc<dyn Fn()> = Rc::new(move || {
        let Some(trigger) = target.rect() else {
            return;
        };
        let viewport = viewport_size();
        let portal_size = measure_portal_size(&portal_html);
        // Shared, host-tested placement (side-flip + measured position +
        // viewport clamp + sticky side). Lives in runtime_shared so the
        // backends can't drift (CLAUDE.md §7).
        let mut p = placer.get();
        let placement = p.place(trigger, portal_size, viewport);
        placer.set(p);
        let style = portal_html.style();
        let _ = style.remove_property("transform");
        let _ = style.set_property("top", &format!("{}px", css_num(placement.y)));
        let _ = style.set_property("left", &format!("{}px", css_num(placement.x)));
    });

    let reposition_scroll = reposition.clone();
    // useCapture — catch nested scroll containers.
    let scroll_listener =
        crate::glue_dom::listen(&window, "scroll", crate::glue_dom::capture(true), move |_| {
            (reposition_scroll)();
        });

    let reposition_resize = reposition.clone();
    let resize_listener = crate::glue_dom::listen(&window, "resize", Default::default(), move |_| {
        (reposition_resize)();
    });

    // First-paint reposition: the scene hasn't inserted our
    // children yet, so the portal element has no measurable size
    // right now. The next animation frame runs after the children
    // are inserted and the browser has laid them out.
    let reposition_initial = reposition.clone();
    let initial_measure_task = runtime_shared::after_animation_frame(move || {
        (reposition_initial)();
    });

    let content_resize_watch = watch_content_resize(portal_root, reposition);

    (
        Some(scroll_listener),
        Some(resize_listener),
        Some(initial_measure_task),
        content_resize_watch,
    )
}

/// Read the portal content's NATURAL rendered `(width, height)` from
/// the DOM. If the element has no layout yet, returns `(0, 0)` and the
/// caller's clamp will keep the top-left at the gutter.
///
/// The read parks the element at the viewport origin first. The portal
/// root is `position: fixed` with no width, so it shrink-to-fits against
/// the space between its `left` and the viewport's right edge: measured
/// where it currently sits, a portal near the right edge reports the
/// SQUEEZED width (the browser has re-wrapped its text into what's left),
/// not the width it wants. Feeding that to the placement resolver makes
/// the clamp under-correct — the overlay lands flush against the viewport
/// edge with no gutter, still wearing its squeezed wrap. Reading at the
/// origin gives the natural size the resolver has to reason about.
///
/// The previous `left`/`top` are restored before returning, and the
/// caller writes the resolved position in the same task, so the parked
/// position never paints.
fn measure_portal_size(el: &web_glue::dom::HtmlElement) -> (f32, f32) {
    let style = el.style();
    let prev_left = style.get_property_value("left").unwrap_or_default();
    let prev_top = style.get_property_value("top").unwrap_or_default();
    let _ = style.set_property("left", "0px");
    let _ = style.set_property("top", "0px");

    let rect = el.get_bounding_client_rect();

    let restore = |prop: &str, prev: &str| {
        if prev.is_empty() {
            let _ = style.remove_property(prop);
        } else {
            let _ = style.set_property(prop, prev);
        }
    };
    restore("left", &prev_left);
    restore("top", &prev_top);

    (rect.width() as f32, rect.height() as f32)
}

/// Viewport size in CSS pixels.
fn viewport_size() -> (f32, f32) {
    let Some(window) = web_glue::dom::window() else { return (1024.0, 768.0) };
    let w = window
        .inner_width()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(1024.0) as f32;
    let h = window
        .inner_height()
        .ok()
        .and_then(|v| v.as_f64())
        .unwrap_or(768.0) as f32;
    (w, h)
}

// ---------------------------------------------------------------------------
// Focus trap
// ---------------------------------------------------------------------------

/// CSS selector matching every element that's natively keyboard-
/// focusable. Lifted from the standard focus-trap library set; the
/// `:not([tabindex="-1"])` filter excludes elements explicitly opted
/// out via `tabindex="-1"`.
const FOCUSABLE_SELECTOR: &str = concat!(
    "a[href]:not([tabindex=\"-1\"]),",
    "button:not([disabled]):not([tabindex=\"-1\"]),",
    "input:not([disabled]):not([tabindex=\"-1\"]),",
    "select:not([disabled]):not([tabindex=\"-1\"]),",
    "textarea:not([disabled]):not([tabindex=\"-1\"]),",
    "[tabindex]:not([tabindex=\"-1\"])"
);

/// Install a `focusin` listener on `document` that bounces focus
/// back to the portal's first focusable child whenever it escapes
/// the portal subtree.
///
/// Focus landing in a portal opened AFTER this one (a higher
/// `data-portal-id`) is left alone: that portal is a layer above the
/// trap, typically a `Popover` or menu opened from inside the modal,
/// and pulling focus out of it made its fields unfocusable. Only focus
/// that escapes to the page or to a layer below is sent back.
///
/// ## Why this is an `Fn` closure, not `FnMut`
///
/// The handler's own `.focus()` call (below) synchronously
/// re-dispatches a `focusin` event, which re-enters THIS closure
/// before the outer invocation returns. The glue refuses re-entry of
/// an `FnMut` closure (`Closure::new`) at the FFI boundary: a
/// re-entrant call throws "invoked recursively" *before* the Rust
/// body runs — so the
/// `in_progress` flag never gets a chance to short-circuit it, and
/// the throw surfaces as an uncaught console error during any focus
/// bounce (and on teardown, when removing a focused portal moves
/// focus and triggers the handler). An `Fn` closure carries no such
/// guard — re-entry is memory-safe through the `RefCell` interior
/// mutability — so the inner call runs the body and the
/// `in_progress` flag cleanly bails it out.
pub(crate) fn install_focus_trap(
    doc: &web_glue::dom::Document,
    portal_root: web_glue::dom::Element,
) -> Option<web_glue::dom::Listener> {
    let in_progress: Rc<RefCell<bool>> = Rc::new(RefCell::new(false));
    let portal_root_for_listener = portal_root.clone();
    let own_layer = portal_layer(&portal_root);
    // `tabindex="-1"` lets the portal root itself receive focus
    // programmatically (so the fallback `portal_root.focus()` works)
    // without inserting it into the natural Tab order.
    let _ = portal_root.set_attribute("tabindex", "-1");

    Some(crate::glue_dom::listen_fn(doc, "focusin", Default::default(), move |ev| {
            // Re-entry guard: our own `.focus()` triggers another
            // `focusin`. Bail without recursing.
            if *in_progress.borrow() {
                return;
            }
            let target_node: Option<web_glue::dom::Node> =
                ev.target().and_then(|t| web_glue::JsCast::dyn_into::<web_glue::dom::Node>(t).ok());
            let Some(target_node) = target_node else {
                return;
            };
            // Focus is already inside the portal subtree — nothing
            // to do. `Node.contains` returns true for the node
            // itself, so this also accepts focus landing on the
            // portal root.
            let portal_node: &web_glue::dom::Node = portal_root_for_listener.as_ref();
            if portal_node.contains(Some(&target_node)) {
                return;
            }
            // A layer opened after this one owns its own focus.
            let above = web_glue::JsCast::dyn_ref::<web_glue::dom::Element>(&target_node)
                .and_then(|el| el.closest("[data-portal-id]").ok().flatten())
                .and_then(|layer| portal_layer(&layer));
            if let (Some(above), Some(own)) = (above, own_layer) {
                if above > own {
                    return;
                }
            }
            // Focus escaped. Find the first focusable descendant
            // and route focus back to it. If nothing is focusable,
            // focus the portal root itself (its `tabindex` is set
            // below).
            let first_focusable = portal_root_for_listener
                .query_selector(FOCUSABLE_SELECTOR)
                .ok()
                .flatten();
            *in_progress.borrow_mut() = true;
            if let Some(el) = first_focusable {
                if let Ok(h) = el.dyn_into::<web_glue::dom::HtmlElement>() {
                    let _ = h.focus();
                }
            } else if let Ok(h) = portal_root_for_listener.clone().dyn_into::<web_glue::dom::HtmlElement>() {
                let _ = h.focus();
            }
            *in_progress.borrow_mut() = false;
    }))
}

/// A portal root's `data-portal-id`: its place in mount order.
fn portal_layer(root: &web_glue::dom::Element) -> Option<u32> {
    root.get_attribute("data-portal-id")?.parse().ok()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_bindgen_test::*;

    wasm_bindgen_test_configure!(run_in_browser);

    fn counter() -> (Rc<std::cell::Cell<u32>>, Rc<dyn Fn()>) {
        let n = Rc::new(std::cell::Cell::new(0));
        let n2 = n.clone();
        (n, Rc::new(move || n2.set(n2.get() + 1)))
    }

    /// The Escape policy: the most recently mounted dismissable portal is
    /// the one Escape closes; removing it exposes the one beneath, and
    /// removing one below leaves the top alone.
    #[test]
    fn escape_stack_picks_the_most_recently_mounted_portal() {
        let mut stack = EscapeStack::default();
        assert!(stack.topmost().is_none(), "nothing open, nothing to dismiss");
        let (modal_n, modal) = counter();
        let (overlay_n, overlay) = counter();
        let (menu_n, menu) = counter();
        let modal_id = stack.push(modal);
        let overlay_id = stack.push(overlay);
        stack.topmost().unwrap()();
        assert_eq!((modal_n.get(), overlay_n.get()), (0, 1), "the overlay above the modal");

        let menu_id = stack.push(menu);
        stack.remove(overlay_id);
        stack.topmost().unwrap()();
        assert_eq!((modal_n.get(), menu_n.get()), (0, 1), "removing a lower portal keeps the top");

        stack.remove(menu_id);
        stack.topmost().unwrap()();
        assert_eq!(modal_n.get(), 1, "with the others gone the modal is topmost");
        stack.remove(modal_id);
        assert!(stack.topmost().is_none());
    }

    fn press_escape_on_window() {
        let init = web_glue::dom::KeyboardEventInit::new();
        init.set_key("Escape");
        init.set_bubbles(true);
        init.set_cancelable(true);
        let ev = web_glue::dom::KeyboardEvent::new_with_keyboard_event_init_dict("keydown", &init).unwrap();
        let window = web_glue::dom::window().unwrap();
        let target: &web_glue::dom::EventTarget = window.as_ref();
        target.dispatch_event(&ev).unwrap();
    }

    /// Regression (want_00fb4b9b): with a dismissable Modal open and an
    /// `overlay(…, on_dismiss)` above it, one Escape ran BOTH dismissers —
    /// every portal had its own window listener — so the Modal underneath
    /// closed with the overlay. Only the topmost may hear it, as with
    /// Android's system Back.
    #[wasm_bindgen_test]
    fn regression_escape_dismisses_only_the_topmost_portal() {
        crate::tests::install_mount();
        let mut b = WebBackend::new("#app");
        let (modal_n, modal) = counter();
        let (overlay_n, overlay) = counter();
        let modal_node = create(&mut b, PortalTarget::Viewport(ViewportPlacement::Center), Some(modal), false);
        let overlay_node =
            create(&mut b, PortalTarget::Viewport(ViewportPlacement::Center), Some(overlay), false);
        // A portal without `on_dismiss` never takes Escape from the others.
        let plain_node = create(&mut b, PortalTarget::Viewport(ViewportPlacement::Top), None, false);

        press_escape_on_window();
        assert_eq!(overlay_n.get(), 1, "the overlay on top is dismissed");
        assert_eq!(modal_n.get(), 0, "the modal underneath stays open");

        release(&mut b, &overlay_node);
        press_escape_on_window();
        assert_eq!(modal_n.get(), 1, "once the overlay is gone the modal is topmost");
        assert_eq!(overlay_n.get(), 1, "a released portal hears nothing");

        release(&mut b, &modal_node);
        release(&mut b, &plain_node);
        press_escape_on_window();
        assert_eq!((modal_n.get(), overlay_n.get()), (1, 1), "no portal open, nothing runs");
    }

    /// Build a portal-shaped element — `position: fixed`, no width, so it
    /// shrink-to-fits — holding wrappable text under the same 260px cap the
    /// Tooltip bubble uses. Parked `left` px from the viewport's left edge.
    fn parked_portal(left: f64) -> web_glue::dom::HtmlElement {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let el: web_glue::dom::HtmlElement = doc
            .create_element("div")
            .unwrap()
            .dyn_into::<web_glue::dom::HtmlElement>()
            .unwrap();
        el.set_attribute(
            "style",
            &format!("{PORTAL_ROOT_BASE_STYLE} top: 40px; left: {left}px;"),
        )
        .unwrap();
        let inner = doc.create_element("div").unwrap();
        inner
            .set_attribute("style", "max-width: 260px; font: 14px sans-serif;")
            .unwrap();
        inner.set_text_content(Some(
            "1 timesheet item needs to be resolved before you can finalize.",
        ));
        el.append_child(&inner).unwrap();
        doc.body().unwrap().append_child(&el).unwrap();
        el
    }

    /// Regression: a portal parked near the viewport's right edge measured
    /// SQUEEZED (a shrink-to-fit `position: fixed` box re-wraps into the
    /// space left over), so `resolve_anchored_placement` clamped against a
    /// width smaller than the box would take once moved — landing the
    /// overlay flush against the edge with no `EDGE_GAP` gutter. The
    /// measurement must report the natural size instead.
    #[wasm_bindgen_test]
    fn regression_measure_portal_size_reads_natural_width_near_right_edge() {
        let (vw, _) = viewport_size();
        // 60px of room left: far too little for the 260px-capped content, so
        // the browser squeezes the shrink-to-fit box.
        let el = parked_portal((vw - 60.0) as f64);

        let squeezed = el.get_bounding_client_rect().width() as f32;
        let measured = measure_portal_size(&el).0;

        assert!(
            squeezed < 200.0,
            "test setup: the parked box should be squeezed by the viewport edge, got {squeezed}"
        );
        assert!(
            measured > squeezed + 1.0,
            "measure must report the NATURAL width ({measured}) not the squeezed one ({squeezed})"
        );
        assert!(
            (el.get_bounding_client_rect().width() as f32 - squeezed).abs() < 1.0,
            "measuring must leave the portal where it found it"
        );

        el.remove();
    }

    /// An anchor handle that always reports the same viewport rect.
    #[derive(Clone)]
    struct FixedRect(ViewportRect);
    impl runtime_shared::AnchorableHandle for FixedRect {
        fn rect(&self) -> ViewportRect {
            self.0
        }
    }

    /// Await the next `requestAnimationFrame` callback.
    async fn next_frame() {
        let resolve: Rc<RefCell<Option<web_glue::js::Function>>> = Rc::new(RefCell::new(None));
        let promise = web_glue::js::Promise::new(&mut |res, _rej| {
            *resolve.borrow_mut() = Some(res);
        });
        let on_frame = web_glue::Closure::once(move |_| {
            if let Some(r) = resolve.borrow_mut().take() {
                let _ = r.call0(&web_glue::JsValue::UNDEFINED);
            }
        });
        web_glue::dom::window().unwrap().request_animation_frame(&on_frame);
        let _ = web_glue::JsFuture::new(&promise).await;
    }

    /// Every `ResizeObserver` delivery for a layout change made before this
    /// call has run: "update the rendering" runs rAF callbacks, then layout,
    /// then the resize broadcast — so two frames later it is done.
    async fn resize_observations_delivered() {
        next_frame().await;
        next_frame().await;
    }

    /// Regression (idea-ui `Menu` with a header search): a `Below` menu
    /// near the bottom of the viewport opens flipped `Above`, bottom on the
    /// trigger. Filtering its rows shrank the panel, and the portal kept
    /// its stale `top` — nothing re-placed it on a CONTENT resize (only
    /// scroll / window resize / the first frame did), so its bottom
    /// floated away from the trigger. Fails pre-fix on the post-shrink
    /// bottom-edge assertion.
    #[wasm_bindgen_test]
    async fn regression_flipped_menu_reanchors_when_content_shrinks() {
        crate::install_scheduler();
        let (_, vh) = viewport_size();
        // 100px of room below the trigger, plenty above.
        let trigger = ViewportRect { x: 40.0, y: vh - 140.0, width: 120.0, height: 40.0 };
        let offset = 4.0;
        let anchor: runtime_shared::Ref<FixedRect> = runtime_shared::Ref::new();
        anchor.fill(FixedRect(trigger));

        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let root = doc.create_element("div").unwrap();
        root.set_attribute("style", PORTAL_ROOT_BASE_STYLE).unwrap();
        let rows: web_glue::dom::HtmlElement =
            doc.create_element("div").unwrap().dyn_into().unwrap();
        rows.set_attribute("style", "width: 200px; height: 200px;").unwrap();
        root.append_child(&rows).unwrap();
        doc.body().unwrap().append_child(&root).unwrap();

        let _pipeline = install_anchor_reposition(
            &root,
            AnchorTarget::from(anchor),
            ElementSide::Below,
            ElementAlign::Start,
            offset,
            runtime_shared::EdgeInsets::ZERO,
        );
        resize_observations_delivered().await;

        let bottom_gap = || {
            let r = root.get_bounding_client_rect();
            (trigger.y - offset) - (r.y() + r.height()) as f32
        };
        assert!(
            bottom_gap().abs() < 0.5,
            "200px panel doesn't fit the 100px below → flipped above, bottom on the trigger \
             (gap {})",
            bottom_gap(),
        );

        // The header search filters the rows: 60px now fits BELOW, but the
        // open panel must stay on the side it is on, bottom still attached.
        rows.style().set_property("height", "60px").unwrap();
        resize_observations_delivered().await;
        let r = root.get_bounding_client_rect();
        assert!(
            bottom_gap().abs() < 0.5,
            "after the shrink the panel's bottom must still sit on the trigger; \
             top {} bottom {} (trigger top {})",
            r.y(),
            r.y() + r.height(),
            trigger.y,
        );

        drop(_pipeline);
        root.remove();
    }

    /// want_a400200b, in a real browser: a panel that fits below its trigger
    /// in the bare viewport flips above a sticky bar's collision inset rather
    /// than drawing across the bar.
    #[wasm_bindgen_test]
    async fn regression_anchored_panel_flips_above_a_sticky_bar_inset() {
        crate::install_scheduler();
        let (_, vh) = viewport_size();
        let trigger = ViewportRect { x: 40.0, y: vh - 140.0, width: 120.0, height: 40.0 };
        let placed = |insets: runtime_shared::EdgeInsets| {
            let anchor: runtime_shared::Ref<FixedRect> = runtime_shared::Ref::new();
            anchor.fill(FixedRect(trigger));
            let doc = web_glue::dom::window().unwrap().document().unwrap();
            let root = doc.create_element("div").unwrap();
            root.set_attribute("style", PORTAL_ROOT_BASE_STYLE).unwrap();
            let panel = doc.create_element("div").unwrap();
            panel.set_attribute("style", "width: 200px; height: 78px;").unwrap();
            root.append_child(&panel).unwrap();
            doc.body().unwrap().append_child(&root).unwrap();
            let pipeline = install_anchor_reposition(
                &root,
                AnchorTarget::from(anchor),
                ElementSide::Below,
                ElementAlign::Start,
                0.0,
                insets,
            );
            (root, pipeline)
        };
        let (bare, bare_pipeline) = placed(runtime_shared::EdgeInsets::ZERO);
        let (inset, inset_pipeline) =
            placed(runtime_shared::EdgeInsets { bottom: 57.0, ..runtime_shared::EdgeInsets::ZERO });
        resize_observations_delivered().await;

        let top = |el: &web_glue::dom::Element| el.get_bounding_client_rect().y() as f32;
        assert!((top(&bare) - (trigger.y + trigger.height)).abs() < 0.5, "the bare viewport keeps it below");
        assert!((top(&inset) - (trigger.y - 78.0)).abs() < 0.5, "the inset flips it above: top {}", top(&inset));

        drop((bare_pipeline, inset_pipeline));
        bare.remove();
        inset.remove();
    }

    /// The measure parks the element to read it, so it must put `left`/`top`
    /// back exactly — including restoring the *absence* of an inline value,
    /// which is what the first (pre-position) measure pass sees.
    #[wasm_bindgen_test]
    fn measure_portal_size_restores_absent_inline_position() {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let el: web_glue::dom::HtmlElement = doc
            .create_element("div")
            .unwrap()
            .dyn_into::<web_glue::dom::HtmlElement>()
            .unwrap();
        el.set_attribute("style", PORTAL_ROOT_BASE_STYLE).unwrap();
        el.set_text_content(Some("hint"));
        doc.body().unwrap().append_child(&el).unwrap();

        let _ = measure_portal_size(&el);

        let style = el.style();
        assert_eq!(style.get_property_value("left").unwrap_or_default(), "");
        assert_eq!(style.get_property_value("top").unwrap_or_default(), "");

        el.remove();
    }

    /// A `FullScreen` portal's content box is the whole viewport, as on the
    /// native backends (`viewport_container_rules`): an unsized content
    /// wrapper with a flow child and an `absolute; inset: 0` layer fills
    /// it. Before, the wrapper had natural height — the absolute layer
    /// still filled the window here (it pinned to the fixed root) while it
    /// drew 0pt tall on native, and the flow child's box was not the
    /// screen.
    #[wasm_bindgen_test]
    fn a_fullscreen_portals_content_fills_the_viewport() {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let div = || -> web_glue::dom::HtmlElement { doc.create_element("div").unwrap().dyn_into().unwrap() };
        let root = div();
        root.set_attribute(
            "style",
            &format!("{} {}", PORTAL_ROOT_BASE_STYLE, viewport_placement_styles(ViewportPlacement::FullScreen)),
        )
        .unwrap();
        let content = div();
        let line = div();
        line.set_attribute("style", "height: 20px;").unwrap();
        let layer = div();
        layer.set_attribute("style", "position: absolute; inset: 0;").unwrap();
        content.append_child(&line).unwrap();
        content.append_child(&layer).unwrap();
        root.append_child(&content).unwrap();
        doc.body().unwrap().append_child(&root).unwrap();

        let box_of = |el: &web_glue::dom::HtmlElement| {
            let r = el.get_bounding_client_rect();
            (r.x() as f32, r.y() as f32, r.width() as f32, r.height() as f32)
        };
        // The root's box, not `innerWidth`/`innerHeight`: `inset: 0` spans
        // the viewport less any page scrollbar, which `inner*` includes.
        let viewport = box_of(&root);
        assert!(viewport.3 > 100.0, "the root spans the viewport: {viewport:?}");
        assert_eq!(box_of(&content), viewport, "the content box is the viewport");
        assert_eq!(box_of(&layer), viewport, "an inset-0 layer fills it");
        assert_eq!(box_of(&line).3, 20.0, "flow content keeps its own height, at the top");
        root.remove();
    }

    /// Regression (LumiTask #84): a field focused in a portal whose screen
    /// went behind kept focus, so keys typed on the screen in front went
    /// into it. The release blurs a field inside the portal and leaves one
    /// outside it focused.
    #[wasm_bindgen_test]
    fn regression_portal_focus_release_blurs_only_a_field_inside_the_portal() {
        let doc = web_glue::dom::window().unwrap().document().unwrap();
        let body = doc.body().unwrap();
        let portal: web_glue::dom::Element = doc.create_element("div").unwrap();
        let inside: web_glue::dom::HtmlElement = doc.create_element("input").unwrap().dyn_into().unwrap();
        let outside: web_glue::dom::HtmlElement = doc.create_element("input").unwrap().dyn_into().unwrap();
        portal.append_child(inside.as_ref()).unwrap();
        body.append_child(portal.as_ref()).unwrap();
        body.append_child(outside.as_ref()).unwrap();
        let portal_node: Node = portal.clone().unchecked_into();
        let active_is = |el: &web_glue::dom::HtmlElement| {
            let el: &Node = el.as_ref();
            doc.active_element().is_some_and(|a| el.is_same_node(Some(a.as_ref())))
        };

        inside.focus().unwrap();
        assert!(active_is(&inside), "the field inside the portal took focus");
        focus_release(&portal_node)();
        assert!(!active_is(&inside), "the release blurs the field inside the portal");

        outside.focus().unwrap();
        focus_release(&portal_node)();
        assert!(active_is(&outside), "focus outside the portal stays");

        portal.remove();
        outside.remove();
    }
}
