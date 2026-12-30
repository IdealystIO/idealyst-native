//! Render-elsewhere and animated-lifecycle primitives: portal,
//! presence, navigator extensions, and the graphics surface.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives;
use runtime_shared::{Easing, StyleRules};

use super::noop;
use super::{ExternalOps, ViewOps};

/// The `overlay` / portal primitive — render children at a window-level
/// target, escaping layout and clipping. Mounted by `handlers/portal.rs`.
pub trait PortalOps: ExternalOps {
    /// A live overlay `placement`, `side`, `align`, `offset` or
    /// `collision_insets`: place the portal again. The variant and an
    /// anchor's target stay the ones it was created with.
    #[allow(unused_variables)]
    fn update_portal_target(&mut self, node: &Self::Node, target: primitives::portal::PortalTarget) {
        unimplemented!("update_portal_target not implemented for this backend")
    }

    /// A live `trap_focus`.
    #[allow(unused_variables)]
    fn update_portal_trap_focus(&mut self, node: &Self::Node, trap: bool) {
        unimplemented!("update_portal_trap_focus not implemented for this backend")
    }

    /// Stand up the platform's render-elsewhere mount at `target`.
    #[allow(unused_variables)]
    fn create_portal(
        &mut self,
        target: primitives::portal::PortalTarget,
        on_dismiss: Option<Rc<dyn Fn()>>,
        trap_focus: bool,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder("portal (backend compiled without `prim-portal`)")
    }

    /// Tear down the portal's backend-side state.
    #[allow(unused_variables)]
    fn release_portal(&mut self, node: &Self::Node) {
        // default no-op
    }

    /// Show/hide a mounted portal WITHOUT tearing it down: the portal
    /// handler hides the portals of a screen a navigator keeps behind the
    /// one shown, and shows them when it returns. Hidden means neither
    /// drawn nor hit-tested; shown again, the portal is as it was. Every
    /// backend with portals implements it; the no-op default is for a
    /// backend that has none.
    #[allow(unused_variables)]
    fn set_portal_hidden(&mut self, node: &Self::Node, hidden: bool) {
        // default no-op
    }

    /// The action that takes keyboard focus away from whatever element
    /// inside this portal holds it (a text field the user was typing
    /// into), firing that element's blur as a user's blur would. When
    /// it runs and focus is elsewhere, it does nothing. Focus is released,
    /// not handed to another element. The portal handler runs it when the
    /// portal hides because its screen went behind, so keys typed on the
    /// screen now in front don't land in a field nobody can see.
    ///
    /// Returned rather than performed, like
    /// [`IntrospectionOps::move_focus`](super::IntrospectionOps::move_focus):
    /// the blur runs the element's focus handlers, author code that may
    /// borrow the backend, so the caller runs it after releasing its
    /// borrow. `None` = the backend has no keyboard focus to release.
    #[allow(unused_variables)]
    fn portal_focus_release(&self, node: &Self::Node) -> Option<Box<dyn FnOnce()>> {
        None
    }

    /// Send the system Back to `on_back` while this portal takes it,
    /// instead of to the `on_dismiss` it was created with; Escape and every
    /// other dismissal stay on `on_dismiss`. Called once, right after
    /// [`create_portal`](Self::create_portal), and only for a portal whose
    /// author gave an `on_back`. The default changes nothing, so Back keeps
    /// calling `on_dismiss`: right for a backend that sends no Back to its
    /// portals, which is all but Android's.
    #[allow(unused_variables)]
    fn set_portal_on_back(&mut self, node: &Self::Node, on_back: Rc<dyn Fn()>) {
        // default no-op
    }

    /// Remember which element has keyboard focus (on iOS, VoiceOver's
    /// focus too), for a later [`restore_focus`](Self::restore_focus). The
    /// stack handler calls it before a surface opens over a screen, and
    /// before it moves a live screen to another outlet. `None`: nothing has
    /// focus, or the backend can't tell.
    ///
    /// The value must not keep the element alive, nor name another element
    /// once this one is gone.
    fn save_focus(&self) -> Option<Box<dyn std::any::Any>> {
        None
    }

    /// Focus the element [`save_focus`](Self::save_focus) remembered, and
    /// say whether it was done. Called when the surface has left the tree,
    /// or the moved screen is in its new outlet.
    ///
    /// Return `false` and leave focus alone when that element is no longer
    /// mounted, or the user has moved on: another element that takes input
    /// has focus. A container focused only to trap focus is not such an
    /// element.
    ///
    /// Focusing runs the element's focus handlers, author code that may
    /// borrow the backend, and the caller holds a borrow. A backend whose
    /// toolkit runs them synchronously must defer the change.
    #[allow(unused_variables)]
    fn restore_focus(&self, saved: Box<dyn std::any::Any>) -> bool {
        false
    }

    /// Imperative-ref handle for a portal. Default: no-op.
    #[allow(unused_variables)]
    fn make_portal_handle(&self, node: &Self::Node) -> primitives::portal::PortalHandle {
        primitives::portal::PortalHandle::new(Rc::new(()), &noop::NoopPortalOps)
    }
}

/// The `presence` primitive — enter/exit transforms around mount and
/// deferred unmount. Serves `handlers/presence.rs`.
pub trait PresenceOps: ViewOps {
    /// Create the mount point a presence subtree is inserted into.
    ///
    /// It MUST be layout-transparent — a reactive anchor
    /// ([`Host::create_anchor`](runtime_scene::Host::create_anchor): `display: contents` on web, a
    /// `runtime_layout` contents node on Taffy hosts). The author never
    /// wrote this node, so presence's child has to lay out exactly as if
    /// it were the direct child of presence's parent. A plain view here
    /// is a real flex item: it hugs a `flex_grow` child to nothing, takes
    /// a slot in its parent's gap, and wraps a `position: absolute` child
    /// in a full-width, ZERO-height native view — the child paints outside
    /// it, where AppKit's and UIKit's frame-bounded `hitTest:` never
    /// reaches. Pinned by `tests/presence_layout.rs`.
    ///
    /// The enter/exit animation never targets this node — the handler
    /// applies [`apply_presence`](Self::apply_presence) to the CHILD's
    /// nodes — so a box-less placeholder loses nothing.
    ///
    /// `a11y` is the author's bag for the presence. The default ignores
    /// it: the handler applies a non-default bag through
    /// [`A11yOps::update_accessibility`](super::A11yOps::update_accessibility)
    /// after creation, so an override need not either. An override
    /// exists only to pick a different native view class (macOS: a
    /// deep-descent hit-test view) — it must still register a contents
    /// layout node.
    #[allow(unused_variables)]
    fn create_presence_placeholder(&mut self, a11y: &AccessibilityProps) -> Self::Node {
        self.create_anchor()
    }

    /// Apply a presence transform (opacity + translate + scale):
    /// pre-mount snap (`transition = None`), animate-to-rest, exit,
    /// or reversal.
    #[allow(unused_variables)]
    fn apply_presence(
        &mut self,
        node: &Self::Node,
        state: primitives::presence::PresenceState,
        transition: Option<(u32, Easing)>,
    ) {
        // default: no-op
    }

    /// Imperative-ref handle for a presence. Default: no-op.
    #[allow(unused_variables)]
    fn make_presence_handle(&self, node: &Self::Node) -> primitives::presence::PresenceHandle {
        primitives::presence::PresenceHandle::new(Rc::new(()), &noop::NoopPresenceOps)
    }
}

/// Backend-side navigator extension hooks. The vocabulary navigators
/// (`handlers::navigator`) mount through the Lifecycle/View caps and
/// don't call these.
pub trait NavigatorOps: ExternalOps {
    // There is deliberately no `create_navigator`: navigators mount
    // through `handlers::navigator` (SwapNav/StackNav over the
    // Lifecycle/View caps), so nothing would call it.

    /// Tear down a navigator extension.
    #[allow(unused_variables)]
    fn release_navigator(&mut self, node: &Self::Node) {
        // default no-op
    }

    /// Apply a slot-style update (e.g. `"header"`, `"tab_bar"`).
    #[allow(unused_variables)]
    fn apply_navigator_slot_style(
        &mut self,
        node: &Self::Node,
        slot: &'static str,
        style: &Rc<StyleRules>,
    ) {
        // default no-op
    }

    /// Imperative-ref handle for a navigator. Default: no-op.
    #[allow(unused_variables)]
    fn make_navigator_handle(&self, node: &Self::Node) -> primitives::navigator::NavigatorHandle {
        primitives::navigator::NavigatorHandle::new(Rc::new(()), &noop::NoopNavigatorOps)
    }

    /// Attach a framework-realized initial screen to a backend navigator
    /// node. Placeholder backends drop the screen instead of panicking.
    #[allow(unused_variables)]
    fn navigator_attach_initial(
        &mut self,
        navigator: &Self::Node,
        screen: Self::Node,
        scope_id: u64,
        options: Box<dyn std::any::Any>,
    ) {
        // Feature-mismatch / no-navigator backends: nothing to attach the
        // screen to — the navigator node is already the placeholder. Drop
        // the screen instead of panicking.
        let _ = (navigator, screen, scope_id, options);
    }
}

/// The `graphics` primitive — a raw GPU-drawable surface. Mounted by
/// `handlers/graphics.rs`.
pub trait GraphicsOps: ExternalOps {
    /// Stand up the native drawable widget and wire its surface
    /// lifecycle to `on_ready` / `on_resize` / `on_lost`.
    #[allow(unused_variables)]
    fn create_graphics(
        &mut self,
        on_ready: primitives::graphics::OnReady,
        on_resize: primitives::graphics::OnResize,
        on_lost: primitives::graphics::OnLost,
        a11y: &AccessibilityProps,
    ) -> Self::Node {
        self.missing_primitive_placeholder("graphics (backend compiled without `prim-graphics`)")
    }

    /// Tear down the surface (device, queue, user render state).
    #[allow(unused_variables)]
    fn release_graphics(&mut self, node: &Self::Node) {
        // default no-op
    }

    /// Imperative-ref handle for a graphics surface. Default: no-op.
    #[allow(unused_variables)]
    fn make_graphics_handle(&self, node: &Self::Node) -> primitives::graphics::GraphicsHandle {
        primitives::graphics::GraphicsHandle::new(Rc::new(()), &noop::NoopGraphicsOps)
    }
}
