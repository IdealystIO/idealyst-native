//! An instance's scope: what its expressions read.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use design_model::v3::Restyle;
use runtime_core::Element;

use super::expr::Handler;
use super::value::V;

/// A tracked read of a prop's current value.
pub(crate) type Read = Rc<dyn Fn() -> V>;

/// What builds a slot's fill, in the caller's scope.
pub(crate) type Fill = Rc<dyn Fn() -> Element>;

/// One prop of an instance as the caller passed it.
#[derive(Clone)]
pub(crate) enum PropIn {
    /// A value prop: one signal when the caller bound it to an expression,
    /// the constant path for a literal or a default (§8.2).
    Value { read: Read, constant: bool },
    /// An event prop: the caller's actions, or nothing.
    Event(Option<Handler>),
    /// A slot or `children`: the caller's fill, or nothing.
    Slot(Option<Fill>),
}

/// An element an `anchored_overlay` in the same definition opens against
/// (§3.2: a node id inside one definition), filled when that node mounts.
#[derive(Clone, Copy)]
pub(crate) enum Anchor {
    View(runtime_core::Ref<runtime_shared::ViewHandle>),
    Pressable(runtime_core::Ref<runtime_shared::PressableHandle>),
    Button(runtime_core::Ref<runtime_shared::ButtonHandle>),
}

/// One instance of a definition, and the loop items in scope.
#[derive(Clone)]
pub(crate) struct Scope {
    /// The definition's path (`app::Badge`, or a screen's).
    pub path: Rc<str>,
    pub props: Rc<HashMap<String, PropIn>>,
    /// Loop items by their `as` name. A row's item is a value: a changed
    /// item is a new row (see `build::each`).
    pub items: HashMap<String, V>,
    /// The caller's restyle of this definition's sheet slots.
    pub restyle: Rc<BTreeMap<String, Restyle>>,
    /// Anchors this instance's overlays open against, by node id.
    pub anchors: Rc<HashMap<String, Anchor>>,
    /// Prefix of this instance's test ids: empty at the root, the
    /// placing node's id and `/` inside an instance.
    pub prefix: Rc<str>,
    /// How many component instances enclose this one (0 at the root).
    pub depth: usize,
    /// Nodes are patched by id: the drawn definition of a live drawing,
    /// outside `for` rows.
    pub patch: bool,
}

impl Scope {
    /// The same scope with `name` bound to `item` (one `for` row).
    pub fn with_item(&self, name: &str, item: V) -> Scope {
        let mut s = self.clone();
        s.patch = false;
        s.items.insert(name.to_string(), item);
        s
    }

    /// The test id of node `id` of this instance.
    pub fn test_id(&self, id: &str) -> &'static str {
        if self.prefix.is_empty() {
            crate::intern(id)
        } else {
            crate::intern(&format!("{}{id}", self.prefix))
        }
    }
}
