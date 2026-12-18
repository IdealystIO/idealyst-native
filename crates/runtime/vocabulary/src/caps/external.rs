//! Third-party (External) primitives and document-backed structural
//! affordances.

use std::any::Any;
use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_scene::Host;

use super::ViewOps;

/// A backend-built node for a type-erased third-party payload, keyed by
/// `TypeId`: what a scene `Registry` mount handler can ask the backend
/// for when it has no backend-specific construction of its own.
///
/// Also home of [`missing_primitive_placeholder`](Self::missing_primitive_placeholder):
/// every `create_*` default that renders the "backend compiled without
/// `prim-*`" box declares `: ExternalOps` for it (a missing primitive
/// renders as a labeled placeholder, uniformly, instead of panicking).
pub trait ExternalOps: Host {
    /// Create a third-party node. `type_id` drives registry dispatch;
    /// `type_name` is for diagnostics only.
    #[allow(unused_variables)]
    fn create_external(
        &mut self,
        type_id: std::any::TypeId,
        type_name: &'static str,
        payload: &Rc<dyn Any>,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        unimplemented!(
            "create_external not implemented for this backend (external primitive: {})",
            type_name
        )
    }

    /// Tear down an external primitive's backend-side state.
    #[allow(unused_variables)]
    fn release_external(&mut self, node: &Self::Node) {
        // default no-op
    }

    /// Fallback node for a primitive this backend does not implement (a
    /// `prim-*` feature compiled out, or a cap the backend has not
    /// implemented yet): a visible, labeled "unsupported" box via
    /// [`create_external`](Self::create_external). Not meant to be
    /// overridden. The `MissingPrimitive` TypeId is unknown to every
    /// registry, so the backend renders its generic unsupported box; a
    /// backend that words that box itself tells this case from a
    /// third-party payload with no handler by [`is_missing_primitive`].
    #[doc(hidden)]
    fn missing_primitive_placeholder(&mut self, label: &'static str) -> Self::Node {
        let payload: Rc<dyn Any> = Rc::new(());
        self.create_external(
            std::any::TypeId::of::<MissingPrimitive>(),
            label,
            &payload,
            &AccessibilityProps::default(),
        )
    }
}

/// The payload type [`ExternalOps::missing_primitive_placeholder`] creates
/// its node under. Private: nothing else can construct one.
struct MissingPrimitive;

/// Whether `create_external` was reached for a built-in primitive this
/// backend does not implement ([`ExternalOps::missing_primitive_placeholder`],
/// `type_name` then names the primitive) rather than for a third-party
/// payload whose SDK registered no handler. The two need different
/// messages: the first is the backend's gap, the second the SDK's.
pub fn is_missing_primitive(type_id: std::any::TypeId) -> bool {
    type_id == std::any::TypeId::of::<MissingPrimitive>()
}

/// Document-backed structural affordances: real HTML tags, id/class/
/// inline-declaration stamping, and raw CSS registration. Web/SSR
/// implement these; native backends keep the no-ops. For third-party
/// handlers that build cross-backend DOM structure. `: ViewOps` because
/// the `create_element` default falls back to a plain container.
pub trait DocumentOps: ViewOps {
    /// Create a structural element with an explicit HTML-ish tag.
    /// Backends with no tag concept fall back to a plain view.
    #[allow(unused_variables)]
    fn create_element(&mut self, tag: &str) -> Self::Node {
        self.create_view(&AccessibilityProps::default())
    }

    /// Stamp a stable, `getElementById`-findable id on `node`.
    #[allow(unused_variables)]
    fn attach_html_id(&self, node: &Self::Node, id: &str) {}

    /// Stamp a structural class name on `node` (hydration markers,
    /// navigator chrome classes).
    #[allow(unused_variables)]
    fn attach_html_class(&self, node: &Self::Node, class: &str) {}

    /// Remove a class previously stamped by
    /// [`attach_html_class`](Self::attach_html_class).
    ///
    /// Needed by [`StyleProp::PremintedDynamic`](crate::style_attach::StyleProp::PremintedDynamic):
    /// a reactive preminted style swaps one build-time class for another
    /// as its axis signal changes, so the outgoing class has to come off.
    /// Every other preminted use is add-once, which is why this arrived
    /// later than its sibling.
    ///
    /// Default no-op, matching `attach_html_class` — a backend with no
    /// class concept never stamped one to begin with.
    #[allow(unused_variables)]
    fn detach_html_class(&self, node: &Self::Node, class: &str) {}

    /// Set an inline CSS custom-property / declaration on `node`.
    #[allow(unused_variables)]
    fn attach_html_style(&self, node: &Self::Node, prop: &str, value: &str) {}

    /// Set a structural HTML attribute on `node` — one whose meaning is
    /// the DOCUMENT's, not a style's: `colspan` on a `<td>`, `scope` on
    /// a `<th>`. The table SDK's spanning cells are the first caller; a
    /// cell's span is a table-layout input the browser reads from the
    /// attribute alone (there is no CSS spelling of it).
    ///
    /// Not for anything a style can express — that belongs in
    /// `StyleRules`, where every backend sees it. Backends with no
    /// document keep the no-op: a native table expresses the same span
    /// as grid placement, decided before mount.
    #[allow(unused_variables)]
    fn attach_html_attribute(&self, node: &Self::Node, name: &str, value: &str) {}

    /// Register a raw CSS stylesheet to ship once (paired with
    /// [`attach_html_class`](Self::attach_html_class)).
    #[allow(unused_variables)]
    fn register_raw_css(&mut self, css: &str) {
        // default: no-op
    }
}
