//! A primitive's accessibility props with their live parts.
//!
//! Every `a11y_*` setter takes `impl IntoValue<T>`. A plain value lands
//! in [`A11yProp::base`], which is what the `create_*` call receives; a
//! signal or closure is kept as an edit re-applied over `base`, and the
//! mount handler re-sends the result through
//! `A11yOps::update_accessibility` when it changes.

use std::ops::{Deref, DerefMut};
use std::rc::Rc;

use runtime_shared::accessibility::{AccessibilityProps, Role};
use runtime_world::Value;

/// One live edit of the props, reading its source each time it runs.
type Edit = Box<dyn Fn(&mut AccessibilityProps)>;

#[derive(Default)]
pub struct A11yProp {
    /// The statically-set props. A `Deref` target, so `prim.a11y.label`
    /// and `&prim.a11y` read them.
    pub base: AccessibilityProps,
    live: Option<Box<Vec<Edit>>>,
}

impl From<AccessibilityProps> for A11yProp {
    fn from(base: AccessibilityProps) -> Self {
        A11yProp { base, live: None }
    }
}

impl Deref for A11yProp {
    type Target = AccessibilityProps;
    fn deref(&self) -> &AccessibilityProps {
        &self.base
    }
}

impl DerefMut for A11yProp {
    fn deref_mut(&mut self) -> &mut AccessibilityProps {
        &mut self.base
    }
}

impl A11yProp {
    /// Set one prop from `value`, in call order.
    pub fn set<T: 'static + Clone>(&mut self, value: Value<T>, apply: fn(&mut AccessibilityProps, T)) {
        match value {
            Value::Const(v) => {
                // A later plain setter must win over an earlier live one.
                if let Some(live) = &mut self.live {
                    let v2 = v.clone();
                    live.push(Box::new(move |p| apply(p, v2.clone())));
                }
                apply(&mut self.base, v);
            }
            Value::Dyn(f) => self
                .live
                .get_or_insert_with(Default::default)
                .push(Box::new(move |p| apply(p, f()))),
        }
    }

    /// `a11y_heading_level`: a heading without an authored role is a
    /// [`Role::Header`].
    pub fn set_heading_level(&mut self, value: Value<u8>) {
        self.set(value, |p, level| {
            p.heading_level = Some(level);
            if p.role.is_none() {
                p.role = Some(Role::Header);
            }
        });
    }

    /// Take the live edits. `self.base` then holds the current values (what
    /// `create_*` gets); the returned [`LiveA11y`] rebuilds them on change.
    pub fn resolve(&mut self) -> Option<LiveA11y> {
        let edits = *self.live.take()?;
        let authored = self.base.clone();
        let live = LiveA11y { authored, edits: Rc::new(edits) };
        self.base = runtime_world::untrack(|| live.current());
        Some(live)
    }
}

/// The live half of an [`A11yProp`] after [`A11yProp::resolve`].
#[derive(Clone)]
pub struct LiveA11y {
    authored: AccessibilityProps,
    edits: Rc<Vec<Edit>>,
}

impl LiveA11y {
    /// The props with every live source read now (tracked).
    pub fn current(&self) -> AccessibilityProps {
        let mut props = self.authored.clone();
        for edit in self.edits.iter() {
            edit(&mut props);
        }
        props
    }

    /// The current `a11y_label`, read on demand without subscribing: the
    /// name the robot reports, since its registry entry is built once.
    #[cfg(feature = "robot")]
    pub(crate) fn label_reader(&self) -> Rc<dyn Fn() -> Option<String>> {
        let live = self.clone();
        Rc::new(move || runtime_world::untrack(|| live.current().label))
    }
}
