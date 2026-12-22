//! `maps` — third-party `MapView` primitive for the framework.
//!
//! Demonstrates the third-party extension pattern: a shared types
//! crate (`maps-core`), this umbrella facade, and per-backend leaf
//! crates (`maps-web`, `maps-ios`) wired
//! together via target-specific Cargo dependencies. User code stays
//! target-agnostic; the umbrella selects the right leaf at compile
//! time.
//!
//! # Implementation
//!
//! The scene [`Registry`] is the runtime's unified primitive==external
//! contract, so the SDK registers a payload handler there. [`register`] is
//! generic over the host and type-dispatches on the registry:
//!
//! - **Web (wasm32)** — on a `WebBackend` registry it installs a
//!   handler that delegates to the `maps-web` leaf: the OpenStreetMap
//!   embed iframe built by `maps_web::build_map_element`, followed by
//!   author style via `attach_style` and the scope-tied
//!   `release_external` teardown.
//! - **iOS** — on an `IosBackend` registry it installs a handler
//!   that delegates to the `maps-ios` leaf: a native `MKMapView`
//!   (`maps_ios::build_map_view`) centered + zoomed from the props and
//!   registered with the backend's layout tree, then the same mount
//!   tail.
//! - **Every other host** — it installs the
//!   External-placeholder degradation path
//!   ([`ExternalOps::create_external`]): the host's "not supported" box
//!   (a bare `<div>` on SSR), with author style + `release_external`
//!   teardown still flowing.
//!
//! No handler installs DOM/platform event listeners or invokes author
//! callbacks (the props are plain `Copy` data), so the "external glue
//! must call `schedule_flush` after author callbacks" rule has no call
//! site in this SDK. A future leaf that DOES run author code from a raw
//! platform event must wrap it with the backend's `schedule_flush`.
//!
//! # Usage
//!
//! ```ignore
//! // In the app's bootstrap — the boot entry's `register` argument IS
//! // the registration seam (one line per third-party SDK):
//! backend_web::newcore::start_in("#app", maps::register, app);
//!
//! // Inside a `ui!` block. Third-party primitives don't get block
//! // syntax (the macro only recognizes the first-party set), so the
//! // constructor is interpolated as an expression — but the
//! // PascalCase name reads identically to a first-party `overlay { }`
//! // or `view { }`.
//! ui! {
//!     view {
//!         { MapView(MapViewProps { lat: 37.7749, lon: -122.4194, zoom: 12.0 }) }
//!     }
//! }
//! ```
//!
//! An UNREGISTERED payload panics at realize (the scene contract), so a
//! missed `register` fails loud.
#![deny(missing_docs)]

use std::any::Any;
use std::cell::RefCell;
use std::rc::Rc;

use runtime_scene::{item, Element, Host, MountCx, Registry};
use runtime_vocabulary::caps::ExternalOps;
use runtime_vocabulary::glue::IntoElement;
use runtime_vocabulary::style_attach::{
    attach_style, on_teardown, IntoStyleProp, StyleProp, StyleServices,
};

pub use maps_core::MapViewProps;

// ============================================================================
// Payload + builder — `MapView(props)` + `.with_style(…)` then element
// coercion. No ref plumbing: the props are plain data and the leaves
// expose no imperative ops, so no consumer binds a ref on a map.
// ============================================================================

/// Scene payload for the `MapView` item. Single-take style slot (the
/// vocabulary `PrimCell` discipline, inlined): the scene hands the
/// handler a shared `&Rc<Self>`, but the `StyleProp` must move at
/// mount.
struct MapsPrim {
    props: Rc<MapViewProps>,
    style: RefCell<Option<StyleProp>>,
}

/// Author-side builder returned by [`MapView`].
pub struct MapViewBound {
    props: Rc<MapViewProps>,
    style: Option<StyleProp>,
}

/// Construct a map view primitive.
///
/// PascalCase intentionally — matches the visual cadence of first-
/// party primitives inside a `ui!` block. Interpolate with
/// `{ MapView(MapViewProps { .. }) }`.
#[allow(non_snake_case)]
pub fn MapView(props: MapViewProps) -> MapViewBound {
    MapViewBound {
        props: Rc::new(props),
        style: None,
    }
}

impl MapViewBound {
    /// Attach the author style — lands on the outer node (the iframe on
    /// web, the `MKMapView` on iOS).
    pub fn with_style(mut self, style: impl IntoStyleProp) -> Self {
        self.style = Some(style.into_style_prop());
        self
    }
}

impl IntoElement for MapViewBound {
    fn into_element(self) -> Element {
        item(
            MapsPrim {
                props: self.props,
                style: RefCell::new(self.style),
            },
            Vec::new(),
        )
    }
}

/// Element coercion for the constructor form.
impl From<MapViewBound> for Element {
    fn from(b: MapViewBound) -> Element {
        b.into_element()
    }
}

// ============================================================================
// Handlers + registration seam
// ============================================================================

/// Shared mount tail, run after node creation: (children are none for
/// maps) → author style → scope-tied `release_external`.
fn finish_mount<H>(backend: &Rc<RefCell<H>>, node: &H::Node, prim: &MapsPrim)
where
    H: ExternalOps + StyleServices,
{
    if let Some(style) = prim.style.borrow_mut().take() {
        attach_style(backend, node, style);
    }
    let backend = backend.clone();
    let node = node.clone();
    on_teardown(move || {
        backend.borrow_mut().release_external(&node);
    });
}

/// Placeholder handler for hosts with no map leaf — the External
/// degradation path (`create_external` renders each host's "not
/// supported" box; SSR renders a bare `<div>`).
fn mount_placeholder<H>(
    cx: &mut MountCx<'_, H>,
    prim: &Rc<MapsPrim>,
    _children: Vec<Element>,
) -> H::Node
where
    H: ExternalOps + StyleServices,
{
    let backend = cx.backend().clone();
    let payload: Rc<dyn Any> = prim.props.clone();
    let node = backend.borrow_mut().create_external(
        std::any::TypeId::of::<MapViewProps>(),
        std::any::type_name::<MapViewProps>(),
        &payload,
        &runtime_shared::accessibility::AccessibilityProps::default(),
    );
    finish_mount(&backend, &node, prim);
    node
}

/// Register the maps payload handler on a scene registry. Pass this as
/// the boot registration seam: an app's `register_scene_extensions`, or
/// the `register` argument of `backend_web::newcore::start_in` /
/// `backend_ssr::newcore::render_path_with`.
///
/// Generic over the host, so one call site works on every target. It
/// type-dispatches on the registry (`H: 'static` makes it `Any`): the web
/// backend gets the OpenStreetMap iframe (the `maps-web` leaf's DOM), the
/// iOS backend a real `MKMapView` (the `maps-ios` leaf), a served document
/// (SSR/SSG) the `<iframe>` the web leg adopts on hydration, and every
/// other host the External placeholder.
pub fn register<H>(registry: &mut Registry<H>)
where
    H: ExternalOps + StyleServices + 'static,
{
    #[cfg(target_arch = "wasm32")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_web::WebBackend>>() {
            reg.register::<MapsPrim, _>(mount_map_web);
            return;
        }
    }
    if H::OUTPUT == runtime_vocabulary::caps::HostOutput::Document {
        registry.register::<MapsPrim, _>(mount_map_document::<H>);
        return;
    }
    #[cfg(target_os = "ios")]
    {
        let any: &mut dyn Any = registry;
        if let Some(reg) = any.downcast_mut::<Registry<backend_ios::IosBackend>>() {
            reg.register::<MapsPrim, _>(mount_map_ios);
            return;
        }
    }
    registry.register::<MapsPrim, _>(mount_placeholder::<H>);
}

/// Web mount handler: build the embed iframe (the leaf's builder), then
/// the standard mount tail (author style + teardown).
#[cfg(target_arch = "wasm32")]
fn mount_map_web(
    cx: &mut MountCx<'_, backend_web::WebBackend>,
    prim: &Rc<MapsPrim>,
    _children: Vec<Element>,
) -> web_glue::dom::Node {
    use runtime_vocabulary::caps::DocumentOps;
    use web_glue::JsCast;
    let backend = cx.backend().clone();
    // Through the backend's cursor-aware `create_element`: while hydrating
    // it hands back the server's `<iframe>` (`mount_map_document`) and moves
    // the cursor past it. Built straight from `document`, the server node
    // stayed at the cursor and every later sibling diverged and remounted
    // (#3850).
    let node: web_glue::dom::Node = backend.borrow_mut().create_element("iframe");
    maps_web::configure_map_element(node.unchecked_ref(), &prim.props);
    finish_mount(&backend, &node, prim);
    node
}

/// Served-document handler (SSR/SSG, `HostOutput::Document`): the
/// `<iframe>` the hydrating web leg adopts, so the page keeps its layout
/// and later siblings are adopted too. It carries no `src` (the embed URL
/// is built by the web leaf); the client sets it on hydration.
fn mount_map_document<H>(cx: &mut MountCx<'_, H>, prim: &Rc<MapsPrim>, _children: Vec<Element>) -> H::Node
where
    H: ExternalOps + StyleServices,
{
    let backend = cx.backend().clone();
    let node = backend.borrow_mut().create_element("iframe");
    {
        let b = backend.borrow();
        b.attach_html_attribute(&node, "loading", "lazy");
        b.attach_html_attribute(&node, "referrerpolicy", "no-referrer");
        b.attach_html_style(&node, "border", "0");
        b.attach_html_attribute(&node, "data-external-kind", "maps_core::MapViewProps");
    }
    finish_mount(&backend, &node, prim);
    node
}

// ============================================================================
// Lazy registration seams. `defer` is generic like `register`, so the two
// are always callable in the same position.
// ============================================================================

/// Declare the maps payload kind **late-bound** instead of installing its
/// handler — the boot half of lazy registration. Pair with
/// [`register_from_chunk`] from inside a `#[component(lazy)]` body.
///
/// Web-only behavior: web is the sole target that code-splits, so every
/// other arm installs the handler eagerly exactly as [`register`] does.
/// Deferring a kind nothing later registers would leave the payload
/// parked behind a placeholder forever — no panic, no log — and native
/// has no chunk to arrive, so `defer` is always safe to call.
#[cfg(target_arch = "wasm32")]
pub fn defer<H: Host>(registry: &mut Registry<H>) {
    registry.defer::<MapsPrim>();
}

/// Non-web `defer` — see the wasm32 arm. Registers eagerly.
#[cfg(not(target_arch = "wasm32"))]
pub fn defer<H>(registry: &mut Registry<H>)
where
    H: Host + ExternalOps + StyleServices + 'static,
{
    register(registry);
}

/// Install the web payload handler from inside a lazy chunk — the chunk
/// half of lazy registration. Requires [`defer`] at boot.
///
/// Web-only by construction: the web handler is `WebBackend`-concrete,
/// and web is the only target that code-splits. The non-web build is an
/// empty stub so a `#[component(lazy)]` body calling this compiles on
/// every target — there, [`defer`] already registered eagerly.
#[cfg(target_arch = "wasm32")]
pub fn register_from_chunk() {
    runtime_scene::defer_registration::<backend_web::WebBackend, _>(|registry| {
        registry.register_deferred::<MapsPrim, _>(mount_map_web);
    });
}

/// Non-web stub — see the wasm32 [`register_from_chunk`].
#[cfg(not(target_arch = "wasm32"))]
pub fn register_from_chunk() {}

/// iOS mount handler: build the `MKMapView` (the leaf's builder, which
/// also registers the view with the backend's layout tree), then the
/// standard mount tail (author style + teardown).
#[cfg(target_os = "ios")]
fn mount_map_ios(
    cx: &mut MountCx<'_, backend_ios::IosBackend>,
    prim: &Rc<MapsPrim>,
    _children: Vec<Element>,
) -> backend_ios::IosNode {
    let backend = cx.backend().clone();
    let node = {
        let mut b = backend.borrow_mut();
        maps_ios::build_map_view(&prim.props, &mut b)
    };
    finish_mount(&backend, &node, prim);
    node
}
