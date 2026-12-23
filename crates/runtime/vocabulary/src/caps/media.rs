//! Image, icon, and link capabilities.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives;
use runtime_shared::primitives::icon::IconData;
use runtime_shared::{Color, Easing, ImageErrorHandler, ImageLoadHandler};

use super::noop;
use super::{ExternalOps, ViewOps};

/// The `image` primitive. Mounted by `handlers/media.rs`.
pub trait ImageOps: ExternalOps {
    /// Create an image node with the initial URL.
    #[allow(unused_variables)]
    fn create_image(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder("image (backend compiled without `prim-image`)")
    }

    /// Create an image node with its loading hints: the responsive
    /// sources, `loading`, `fetchpriority` and the author's intrinsic size
    /// ([`ImageHints`](primitives::image::ImageHints)). The mount handler
    /// calls this instead of [`create_image`](Self::create_image) whenever
    /// an image has hints.
    ///
    /// Default: [`create_image`](Self::create_image), then
    /// [`update_image_hints`](Self::update_image_hints). A browser-backed
    /// backend overrides it to write `loading` and `srcset` BEFORE `src`:
    /// an `<img>` given its `src` first starts that download at once, lazy
    /// or not, and picks again when `srcset` arrives.
    fn create_image_hinted(
        &mut self,
        src: &str,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
        hints: &primitives::image::ImageHints,
    ) -> Self::Node {
        let node = self.create_image(src, alt, a11y);
        self.update_image_hints(&node, hints);
        node
    }

    /// Replace an image's hints, when its reactive `srcset` or intrinsic
    /// size changes (and once after a bytes image is created). A backend
    /// that lays out with the shared layout tree passes `hints.size` to
    /// `runtime_layout::LayoutTree::set_image_size_hint`, which makes it
    /// the image's intrinsic size and aspect ratio before the file decodes.
    /// Default: no-op.
    #[allow(unused_variables)]
    fn update_image_hints(&mut self, node: &Self::Node, hints: &primitives::image::ImageHints) {}

    /// Whether this backend picks among `srcset` candidates itself (a
    /// browser does). When `false`, the default, the mount handler picks
    /// one by the image's shown width times `runtime_shared::display_scale`
    /// and sends it as the `src`; `hints.srcset` is then `None`.
    fn picks_image_candidates(&self) -> bool {
        false
    }

    /// Swap the image URL reactively.
    #[allow(unused_variables)]
    fn update_image_src(&mut self, node: &Self::Node, src: &str) {
        // default: no-op; backends that don't implement images just
        // leave the URL static.
    }

    /// Create an image node showing encoded `bytes` (`image(bytes = …)`,
    /// `ImageSource::Bytes`).
    ///
    /// Default: the bytes as a `data:` URI
    /// ([`image_src::bytes_data_uri`](runtime_shared::image_src::bytes_data_uri))
    /// through [`create_image`](Self::create_image), so every backend shows
    /// them through the `data:` path it already has. A backend overrides it
    /// when it can do better: skip the base64 round trip, reuse the
    /// decoded bitmap's storage, and keep the bytes out of any src-keyed
    /// cache (a stream of frames must not accumulate).
    fn create_image_bytes(
        &mut self,
        bytes: &primitives::image::ImageBytes,
        alt: Option<&str>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.create_image(&runtime_shared::image_src::bytes_data_uri(bytes), alt, a11y)
    }

    /// Show new encoded `bytes` in an image created by
    /// [`create_image_bytes`](Self::create_image_bytes), replacing the
    /// bitmap in place; `on_load` / `on_error` fire for each. The mount
    /// handler only calls it for bytes in a new allocation, never twice
    /// with one. Default: as a `data:` URI through
    /// [`update_image_src`](Self::update_image_src).
    fn update_image_bytes(&mut self, node: &Self::Node, bytes: &primitives::image::ImageBytes) {
        self.update_image_src(node, &runtime_shared::image_src::bytes_data_uri(bytes))
    }

    /// Update `alt` text in place (`None` clears).
    #[allow(unused_variables)]
    fn update_image_alt(&mut self, node: &Self::Node, alt: Option<&str>) {
        // default: no-op
    }

    /// Fire `handler` when the bitmap decodes (MUST fire immediately
    /// if already decoded — cached images).
    #[allow(unused_variables)]
    fn install_image_load_handler(&mut self, node: &Self::Node, handler: ImageLoadHandler) {
        // default: no-op
    }

    /// Fire `handler` when the image fails to load or decode.
    #[allow(unused_variables)]
    fn install_image_error_handler(&mut self, node: &Self::Node, handler: ImageErrorHandler) {
        // default: no-op
    }

    /// Imperative-ref handle for an image. Default: no-op.
    #[allow(unused_variables)]
    fn make_image_handle(&self, node: &Self::Node) -> primitives::image::ImageHandle {
        primitives::image::ImageHandle::new(Rc::new(()), &noop::NoopImageOps)
    }
}

/// The `icon` primitive (vector path data + stroke animation). Mounted
/// by `handlers/media.rs`.
pub trait IconOps: ExternalOps {
    /// Create an icon node from static vector path data.
    #[allow(unused_variables)]
    fn create_icon(
        &mut self,
        data: &IconData,
        color: Option<&Color>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder("icon (backend compiled without `prim-icon`)")
    }

    /// Update the fill color reactively.
    #[allow(unused_variables)]
    fn update_icon_color(&mut self, node: &Self::Node, color: &Color) {
        // default: no-op
    }

    /// Swap the icon's geometry (paths/viewbox) in place.
    #[allow(unused_variables)]
    fn update_icon_data(&mut self, node: &Self::Node, data: &IconData) {
        // default: no-op
    }

    /// Set stroke progress immediately (0.0 = nothing, 1.0 = full).
    #[allow(unused_variables)]
    fn update_icon_stroke(&mut self, node: &Self::Node, progress: f32) {
        // default: no-op — icon stays fully drawn
    }

    /// Animate stroke progress with the platform's animation system.
    #[allow(unused_variables)]
    fn animate_icon_stroke(
        &mut self,
        node: &Self::Node,
        from: f32,
        to: f32,
        duration_ms: u32,
        easing: Easing,
        infinite: bool,
        autoreverses: bool,
    ) {
        // default: no-op — icon renders fully drawn
    }

    /// Imperative-ref handle for an icon. Default: no-op.
    #[allow(unused_variables)]
    fn make_icon_handle(&self, node: &Self::Node) -> primitives::icon::IconHandle {
        primitives::icon::IconHandle::new(Rc::new(()), &noop::NoopIconOps)
    }
}

/// The `link` primitive (in-app navigation container). `: ViewOps`
/// because the default degrades to a non-tappable container (children
/// still mount).
pub trait LinkOps: ViewOps {
    /// A live `link(target = …)`, already resolved against the link's URL
    /// (web only has a new tab).
    #[allow(unused_variables)]
    fn update_link_new_tab(&mut self, node: &Self::Node, new_tab: bool) {
        unimplemented!("update_link_new_tab not implemented for this backend")
    }

    /// Create a navigable container; the backend fires
    /// `config.on_activate()` on activation.
    #[allow(unused_variables)]
    fn create_link(
        &mut self,
        config: primitives::link::LinkConfig,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.create_view(a11y)
    }

    /// Update the `<a href>` destination in place (web only; native
    /// ignores the href).
    #[allow(unused_variables)]
    fn update_link_url(&mut self, node: &Self::Node, url: &str) {}

    /// Imperative-ref handle for a link. Default: no-op.
    #[allow(unused_variables)]
    fn make_link_handle(&self, node: &Self::Node) -> primitives::link::LinkHandle {
        primitives::link::LinkHandle::new(Rc::new(()), &noop::NoopLinkOps)
    }
}
