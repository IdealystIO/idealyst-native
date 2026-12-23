//! Media payloads: `image`, `icon`, `link`.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::assets::{kinds, Asset};
use runtime_shared::primitives::icon::{IconData, IconHandle, StrokeAnimation};
use runtime_shared::primitives::image::{FetchPriority, ImageBytes, ImageHandle, ImageLoading, ImageSize, ImageSrcSet};
use runtime_shared::primitives::link::LinkHandle;
use runtime_shared::{Color, ImageErrorHandler, ImageLoadHandler};
use runtime_world::Value;

use crate::style_attach::StyleProp;

/// The `image` primitive.
///
/// - `src`: `Const` and `Dyn` both emit one `update_image_src` at mount
///   after handler installation (the src effect is installed
///   unconditionally — its first fire is that update), then `Dyn`
///   re-fires on dependency changes.
/// - `alt`: `Const` rides `create_image`; `Dyn` creates with `None` and
///   updates in place (`update_image_alt`), first fire at mount.
/// - `asset`: registered with the backend BEFORE `create_image` so the
///   `asset://{id}` sentinel resolves.
/// - `bytes`: when set, the image shows these encoded bytes and `src` is
///   unused. `create_image_bytes(initial)` replaces `create_image`, and
///   only bytes from a different allocation than the last applied
///   (`!Rc::ptr_eq`) reach `update_image_bytes` — so unlike `src` there is
///   no repeat apply at mount.
pub struct ImagePrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    pub src: Value<String>,
    pub bytes: Option<Value<ImageBytes>>,
    pub alt: Value<Option<String>>,
    /// Responsive sources (`ImageSrcSet`). A browser-backed backend gets
    /// them as `srcset`/`sizes`; for any other the mount handler picks one
    /// (`crate::image_sources`) and shows it as the `src`.
    pub srcset: Option<Value<ImageSrcSet>>,
    pub loading: ImageLoading,
    pub fetch_priority: FetchPriority,
    /// The author's intrinsic size, laid out before the file decodes.
    pub size: Option<Value<ImageSize>>,
    pub on_load: Option<ImageLoadHandler>,
    pub on_error: Option<ImageErrorHandler>,
    pub asset: Option<Asset<kinds::Image>>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(ImageHandle)>>,
}

/// The `icon` primitive. `data` is required (the builder panics at
/// `build()` without it). `Dyn` color/data create at the closure's initial
/// value and update in place; `stroke` applies inline at mount and (when
/// `Dyn`) re-applies per fire; `draw_in` snaps to `from` then schedules
/// the stroke animation on the next microtask.
pub struct IconPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    pub data: Value<IconData>,
    pub color: Option<Value<Color>>,
    pub stroke: Option<Value<f32>>,
    pub draw_in: Option<StrokeAnimation>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(IconHandle)>>,
}

/// An in-app route destination riding on [`LinkPrim`] (`link(route =
/// …)`). The mount handler composes the activation: it captures the
/// ambient [`LinkActivator`](crate::prims::LinkActivator) at mount and
/// dispatches `(name, url, make_params())` through it — push-vs-select
/// decided by the enclosing navigator. No activator ambient ⇒ activation
/// silently no-ops.
pub struct RouteLink {
    /// `Route::name()` — also surfaced as `LinkConfig::route`.
    pub name: &'static str,
    /// Fresh boxed params per activation (`P: Clone` reproduces).
    pub make_params: Rc<dyn Fn() -> Box<dyn std::any::Any>>,
}

/// The `link` primitive. Carries the activation callback directly:
/// `external` links default `on_activate` to the platform URL opener;
/// in-app route links carry a [`RouteLink`] the mount handler resolves
/// against the ambient `LinkActivator`; links with NONE of callback/external/route
/// panic at mount — a link that silently does nothing is a footgun.
pub struct LinkPrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the builder
    /// setter compiles in every build; read only by the `robot`-feature
    /// registration in the mount handler.
    ///
    /// Don't drop it: a silently discarded `test_id = …` makes in-app
    /// navigation unaddressable — a route-based app's only navigation
    /// affordance could not be found by `find_element`, so nothing could
    /// drive it to a screen.
    pub test_id: Option<crate::TestId>,
    pub url: Value<String>,
    pub external: bool,
    /// Where the link opens on web; resolved into
    /// `LinkConfig::new_tab` at mount.
    pub target: runtime_shared::primitives::link::LinkTarget,
    pub on_activate: Option<Rc<dyn Fn()>>,
    /// In-app route destination (see [`RouteLink`]).
    pub route_link: Option<RouteLink>,
    /// The in-page anchor a route link scrolls to once its screen shows
    /// (`link(route = …, anchor = "team")`, a `path#team` URL). `None`:
    /// the screen opens at its top.
    pub anchor: Option<String>,
    pub style: Option<StyleProp>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(LinkHandle)>>,
}
