//! `Spinner` — passthrough to the framework's `ActivityIndicator`
//! primitive with a small/large size knob.
//!
//! No tone/variant axes — the framework primitive's color is
//! platform-native. When the framework primitive grows a tint hook,
//! a Tone axis would land here (so `Spinner(tone = tone::Primary)`
//! could tint the wheel). Until then this is identical to the
//! closed-enum [`crate::components::spinner`].

use runtime_core::primitives::activity_indicator::ActivityIndicatorSize;
use runtime_core::{component, component_styles, ui, Element, IdealystSchema, Length, VariantEnum};

use crate::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`Spinner`].
    pub Spinner<IdeaThemeRef> {
        /// The indicator. It hugs by size, so a flex parent's `align-items:
        /// stretch` can't grow it and the parent's alignment places it. A row of
        /// mixed sizes centres with `align = Center`.
        slot root {
            base(_t) { width: Length::FitContent, height: Length::FitContent }
        }
    }
}

/// Size knob for the [`Spinner`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
#[derive(IdealystSchema, runtime_core::Remote, runtime_core::PropControl)]
pub enum SpinnerSize {
    /// Compact spinner. The default.
    #[default]
    Small,
    /// Larger spinner for prominent loading states.
    Large,
}

impl VariantEnum for SpinnerSize {
    fn as_variant_str(self) -> &'static str {
        match self {
            SpinnerSize::Small => "small",
            SpinnerSize::Large => "large",
        }
    }
    fn all_variants() -> &'static [Self] {
        &[SpinnerSize::Small, SpinnerSize::Large]
    }
}

/// Renders an indeterminate loading spinner — a thin passthrough to the
/// framework's `activity_indicator` primitive with a small/large size knob.
#[component(declarative)]
pub fn Spinner(
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    test_id: Option<&'static str>,
    /// Spinner scale (`Small`/`Large`). Default `Small`.
    size: SpinnerSize,
    /// Per-instance slot overrides — one optional override per slot of [`SpinnerStyles`], layered over that slot's style on this element (after the theme, every restyle and every state).
    #[prop(static)]
    styles: SpinnerSlotStyles,
) -> Element {
    // A combinator rather than a `match`: a live `size` resizes the one
    // indicator in place (web; native ignores it), a static one is read once.
    let native = size.eq(SpinnerSize::Large).select(ActivityIndicatorSize::Large, ActivityIndicatorSize::Small);
    ui! {
        activity_indicator(size = native, style = SpinnerStyles::root().overridden(styles.root.as_ref()), test_id = test_id)
    }
}
