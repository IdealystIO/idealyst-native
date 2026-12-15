//! Animated-lifecycle payload: `presence` — declarative mount/unmount
//! animation over the scene's Dyn-driver + retire-hook contract.

use std::rc::Rc;

use runtime_shared::accessibility::AccessibilityProps;
use runtime_shared::primitives::presence::{PresenceAnim, PresenceHandle};
use runtime_scene::Element;

/// The `presence` primitive. `child` is called once per real mount
/// (each `false → true` flip of `present`); `enter`/`exit` carry the
/// animation halves (`None` = mount/unmount without animation).
pub struct PresencePrim {
    /// Robot/automation anchor (`test_id = …`). Always present so the
    /// builder setter compiles in every build; read only by the
    /// `robot`-feature registration in the mount handler.
    pub test_id: Option<crate::TestId>,
    /// Deferred child constructor — built fresh (untracked) on every
    /// mount, inside the subtree's own scope (the guarded Dyn build).
    pub child: Box<dyn Fn() -> Element>,
    /// The presence predicate. `Rc` because the handler installs it in
    /// two tracked closures (the structural hole's guard + the
    /// enter-animation effect) that must share one dependency source.
    pub present: Rc<dyn Fn() -> bool>,
    pub enter: Option<PresenceAnim>,
    pub exit: Option<PresenceAnim>,
    pub a11y: AccessibilityProps,
    pub ref_fill: Option<Box<dyn FnOnce(PresenceHandle)>>,
}
