//! Payload types for the built-in primitives — one struct per
//! primitive, carried inside an [`Element::Item`](runtime_scene::Element)
//! behind a [`PrimCell`].
//!
//! # Prop model
//!
//! - [`runtime_world::Value<T>`] for reactive-capable props — the caller
//!   picks reactivity per prop (`Const` from a literal, `Dyn` from a
//!   signal/closure) and the handler binds it (zero effects for `Const`,
//!   exactly one for `Dyn`).
//! - `Rc<dyn Fn(...)>` for callbacks.
//! - Plain fields for inert config (`AccessibilityProps`, `SafeAreaSides`,
//!   icon data, …), reusing runtime-shared's data types.
//! - [`StyleProp`](crate::style_attach::StyleProp) for the style slot.
//!
//! Field shapes follow what the handlers pass to `create_*`/`update_*`;
//! `scene-parity`'s full-op goldens pin the resulting backend-call
//! streams.

use std::cell::RefCell;

mod graphics;
pub mod lazy;
mod media;
mod navigator;
mod portal;
mod presence;
mod repeat;
mod text;
mod view;
mod virtual_grid;
mod virtualizer;
mod widgets;

pub use graphics::GraphicsPrim;
pub use lazy::LazyPrim;
pub use media::{IconPrim, ImagePrim, LinkPrim, RouteLink};
pub use navigator::{
    DefaultDetail,
    LinkActivator, MountPolicy, NavConfig, NavHandle, NavScreenEntry, NavigatorOutletPrim,
    ParamsFromSegments, Presentation, Presented, Presenter, Screen, ScreenBehavior, ScreenChrome, SelectArgs, StackNav, StackNavigatorPrim,
    StackRetention, SwapNav, SwapNavigatorPrim, NavHandleType, ParamsFromUrl,
};
pub(crate) use portal::{normalize_screen_path, BeneathScreen};
pub use portal::{PortalPrim, ScreenNav};
pub use presence::PresencePrim;
pub use repeat::RepeatPrim;
pub use text::{ButtonPrim, JsTextBinding, TextPrim, TextSourceProp};
pub use view::{KeyboardAvoidProp, PressablePrim, ScrollViewPrim, ViewAnchor, ViewPrim};
pub use virtual_grid::{VirtualGridPrim, VirtualGridRecycle};
pub use virtualizer::VirtualizerPrim;
pub use widgets::{ActivityIndicatorPrim, SliderPrim, TextAreaPrim, TextInputPrim, TogglePrim};

/// Single-mount wrapper for primitive payloads.
///
/// The scene registry hands handlers a shared `&Rc<T>` payload, but a
/// payload's props (a `Value<T>`, a `Box<dyn Fn>` , a `FnOnce` ref-fill)
/// must be consumed **by move** at mount. An `Element` is single-use
/// (realize consumes it), so every payload mounts at most once —
/// `PrimCell` makes that ownership transfer explicit: builders wrap the
/// payload at construction, handlers [`take`](PrimCell::take) it at
/// mount, and a second take (impossible through the scene; reachable only
/// by a hand-rolled handler bug) panics with a diagnostic.
pub struct PrimCell<T>(RefCell<Option<T>>);

impl<T> PrimCell<T> {
    pub fn new(payload: T) -> Self {
        PrimCell(RefCell::new(Some(payload)))
    }

    /// Mutate the (not-yet-mounted) payload in place. Used by the
    /// navigator handlers' style-override fold: the screen
    /// ROOT element's payload gets the handler's overlay rules layered
    /// onto its style prop before realization. No-op after `take`.
    pub fn with_mut(&self, f: impl FnOnce(&mut T)) {
        if let Some(payload) = self.0.borrow_mut().as_mut() {
            f(payload);
        }
    }

    /// Move the payload out for mounting. Panics if already taken.
    pub fn take(&self) -> T {
        self.0.borrow_mut().take().unwrap_or_else(|| {
            panic!(
                "runtime-vocabulary: primitive payload `{}` mounted twice — an Element is \
                 single-use; a handler must take() its payload exactly once",
                std::any::type_name::<T>()
            )
        })
    }
}
