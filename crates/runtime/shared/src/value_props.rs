//! `IntoValue` for the framework's own prop types, so a primitive setter
//! that takes `impl IntoValue<T>` also accepts a plain `T`. (The kernel
//! can't name these types, and `IntoValue` can't be implemented for them
//! anywhere else: the trait is the kernel's and the types are this crate's.)

use runtime_world::{IntoValue, Value};

macro_rules! const_props {
    ($($t:ty),+ $(,)?) => {$(
        impl IntoValue<$t> for $t {
            fn into_value(self) -> Value<$t> {
                Value::Const(self)
            }
        }
    )+};
}

const_props!(
    crate::Color,
    crate::SafeAreaSides,
    crate::EdgeInsets,
    crate::KeyboardAvoidBehavior,
    crate::PressActivation,
    crate::accessibility::AccessibilityProps,
    crate::accessibility::AccessibilityTraits,
    crate::accessibility::LiveRegionPriority,
    crate::accessibility::Role,
    crate::Breakpoint,
    crate::FontWeight,
    crate::TextAlign,
    crate::primitives::activity_indicator::ActivityIndicatorSize,
    crate::primitives::image::FetchPriority,
    crate::primitives::image::ImageLoading,
    crate::primitives::text_input::ContentSensitivity,
    crate::primitives::text_input::KeyboardKind,
    crate::primitives::text_input::ReturnKey,
    crate::primitives::icon::IconData,
    crate::primitives::link::LinkTarget,
    crate::primitives::overlay::BackdropMode,
    crate::primitives::portal::ElementAlign,
    crate::primitives::portal::ElementSide,
    crate::primitives::portal::ViewportPlacement,
    crate::primitives::presence::PresenceAnim,
    crate::primitives::virtualizer::Lanes,
);
