//! Robot registration for nodes a scene-`Registry` extension mounts.
//!
//! The builtin handlers register every primitive with the robot registry
//! (`robot::register_mount`), but a third-party payload mounted through
//! `runtime_scene::Registry` had no way in: its nodes were invisible to
//! `find_element` / `get_parent`, and an `on_touch` it installed could not be
//! clicked. The idea-ui Table's web lowering is the case that surfaced it —
//! its `<td>` cells carry the clickable-row tap recognizer, and the robot saw
//! neither the cells nor the handler.
//!
//! Always compiled, so an SDK calls it unconditionally: without the
//! vocabulary's `robot` feature [`register_extension_node`] returns an inert
//! guard and nothing is recorded (the `robot_methods` stub pattern).
//!
//! ```ignore
//! let mut node = backend.borrow_mut().create_element("td");
//! let robot = robot_ext::register_extension_node(&backend, &node, None);
//! cx.realize_children_into(&mut node, children); // children parent to `node`
//! if let Some(h) = on_touch {
//!     robot.attach_touch(&h);
//!     backend.borrow_mut().install_touch_handler(&node, h);
//! }
//! drop(robot); // end of the mount handler
//! ```
//!
//! An extension that draws text, or a link inside text, registers those
//! nodes with what they are, so `find_element` finds them by their words
//! and `click` presses a link ([`ExtensionElement`]):
//!
//! ```ignore
//! let heading = ExtensionElement::view().role(Role::Header).register(&backend, &h1);
//! let text = ExtensionElement::text(plain).register(&backend, &text_node);
//! let link = ExtensionElement::link("the docs", open_it).register(&backend, &text_node);
//! drop(link); drop(text); drop(heading); // innermost first
//! ```

use std::cell::RefCell;
use std::rc::Rc;

use runtime_shared::accessibility::Role;

use crate::caps::IntrospectionOps;

/// Keeps the node on the robot's parent stack while the mount handler
/// realizes its children; drop it when the handler returns (or let it fall
/// out of scope). Inert without the `robot` feature.
#[must_use = "children realized while this guard lives are parented to the node"]
pub struct ExtensionNode {
    #[cfg(feature = "robot")]
    prim: crate::robot::RegisteredPrim,
}

/// Register an extension-mounted node as a robot `View`. Call right after
/// the node exists and BEFORE realizing its children, exactly like the
/// builtin handlers. Shorthand for
/// `ExtensionElement::view().test_id(..).register(..)`.
pub fn register_extension_node<H: IntrospectionOps>(
    backend: &Rc<RefCell<H>>,
    node: &H::Node,
    test_id: Option<&'static str>,
) -> ExtensionNode {
    let element = ExtensionElement::view();
    match test_id {
        Some(id) => element.test_id(id),
        None => element,
    }
    .register(backend, node)
}

/// What the robot registers an extension node as: its kind, its words,
/// what a reader takes it for, and what a press does.
///
/// Elements register in the order they're created and parent to the
/// innermost live [`ExtensionNode`], so register a container before the
/// nodes inside it and drop the guards innermost first. Several elements
/// may name the same host node — a link run inside a text node has no
/// node of its own, so it registers on its text node and shares its
/// frame.
#[must_use = "an ExtensionElement does nothing until `register`ed"]
pub struct ExtensionElement {
    kind: ExtensionKind,
    label: Option<String>,
    role: Option<Role>,
    test_id: Option<crate::TestId>,
    on_click: Option<Rc<dyn Fn()>>,
}

#[derive(Clone, Copy)]
enum ExtensionKind {
    View,
    Text,
    Link,
}

impl ExtensionElement {
    fn new(kind: ExtensionKind, label: Option<String>, on_click: Option<Rc<dyn Fn()>>) -> Self {
        Self { kind, label, role: None, test_id: None, on_click }
    }

    /// A container (kind `View`).
    pub fn view() -> Self {
        Self::new(ExtensionKind::View, None, None)
    }

    /// A text node (kind `Text`) reading `text` — what `find_element`'s
    /// `label` matches.
    pub fn text(text: impl Into<String>) -> Self {
        Self::new(ExtensionKind::Text, Some(text.into()), None)
    }

    /// A link (kind `Link`) reading `text`. The robot's `click` runs
    /// `on_click`: pass what the link's own activation runs, so a robot
    /// press opens it exactly as a reader's does.
    pub fn link(text: impl Into<String>, on_click: Rc<dyn Fn()>) -> Self {
        Self::new(ExtensionKind::Link, Some(text.into()), Some(on_click))
    }

    /// What a reader takes it for beyond its kind (`Role::Header`,
    /// `Role::ListItem`, `Role::Cell`): the element JSON's `role`, and
    /// what `find_element`'s `role` matches.
    pub fn role(mut self, role: Role) -> Self {
        self.role = Some(role);
        self
    }

    /// A stable id for `find_element`'s `test_id`.
    pub fn test_id(mut self, id: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        self.test_id = crate::automation_id(id);
        self
    }

    /// Register it on `node`. Call right after the node exists and BEFORE
    /// realizing or registering anything inside it.
    #[allow(unused_variables)]
    pub fn register<H: IntrospectionOps>(self, backend: &Rc<RefCell<H>>, node: &H::Node) -> ExtensionNode {
        #[cfg(feature = "robot")]
        {
            use crate::robot::ElementKind;
            let kind = match self.kind {
                ExtensionKind::View => ElementKind::View,
                ExtensionKind::Text => ElementKind::Text,
                ExtensionKind::Link => ElementKind::Link,
            };
            let actions = crate::robot::MountActions { click: self.on_click, ..Default::default() };
            let prim = crate::robot::register_mount(backend, node, kind, self.test_id, self.label, None, actions);
            if let Some(role) = self.role {
                crate::robot::set_role(&prim, role);
            }
            ExtensionNode { prim }
        }
        #[cfg(not(feature = "robot"))]
        {
            let _ = (self.kind, self.label, self.role, self.test_id, self.on_click);
            ExtensionNode {}
        }
    }
}

impl ExtensionNode {
    /// Expose the touch handler installed on the node, so robot `click` /
    /// `drag` can drive it. Pass the SAME handler the backend receives.
    #[allow(unused_variables)]
    pub fn attach_touch(&self, handler: &runtime_shared::TouchHandler) {
        #[cfg(feature = "robot")]
        crate::robot::attach_touch_action(&self.prim, handler.clone());
    }
}
