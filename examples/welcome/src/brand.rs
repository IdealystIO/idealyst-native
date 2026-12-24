//! The app's look: the colours and theme-scale sizes its sheets use.
//!
//! `idealyst lint`'s `theme-only` rule keeps hard-coded colours, spacing
//! and radii out of components; `brand.rs` is the one file it exempts.
//! Change the app's look here.

/// Gap between the headline and the subtitle.
pub const CONTENT_GAP_PX: f32 = 14.0;

/// CSS-style "max radius": each backend clamps it to half the smaller
/// side, so a square box draws as a circle.
pub const FULL_RADIUS_PX: f32 = 999.0;

// The sun's gradient, centre outwards: bright core, warm corona, soft
// halo, transparent. Each ring's alpha is roughly half the previous so
// the perceived brightness ramp is even.
pub const COLOR_SUN_CORE: &str = "#fff6d8";
pub const COLOR_SUN_CORONA: &str = "rgba(255, 210, 110, 0.70)";
pub const COLOR_SUN_HALO: &str = "rgba(255, 168, 60, 0.22)";
pub const COLOR_SUN_HALO_OUTER: &str = "rgba(255, 168, 60, 0.06)";

/// The warm hue at zero alpha: where the sun's halo ends, and the
/// resting colour of the vignette bands before the pulse driver writes
/// their warm stop.
pub const COLOR_WARM_CLEAR: &str = "rgba(255, 168, 60, 0.0)";
