//! A small app the design model is proven on (`docs/proposals/design-mcp.md`
//! §8, phase 1): its theme (`brand`), one project component (`charts`),
//! and a settings screen designed as a model (`design/settings.screen.json`)
//! and generated into `design::settings_screen`, with its hand-written
//! slots beside it.

pub mod brand;
pub mod charts;
pub mod tiles;
pub mod design;
pub mod fixed_tile;
pub mod directory;

/// The format-3 token module design-mcp generates from `v3/design/`
/// (`tests/round_trip.rs` keeps it current and checks its values). The
/// definition modules beside it round-trip but don't compile yet: the
/// generated subset needs `#[component(declarative)]` to emit reactive
/// Rust.
#[path = "../v3/src/design/app_tokens.rs"]
pub mod v3_app_tokens;

/// The token module of `design_new`'s starter token set and theme (the
/// spec's §4.2 example, with its `type` group as `r#type`). Committed so it
/// compiles with this crate; `tests/round_trip.rs` keeps it current.
#[path = "../v3/starter/app_tokens.rs"]
pub mod v3_starter_tokens;

/// The generated format-3 definition modules, behind `generated-v3` until
/// they compile (see that feature).
#[cfg(feature = "generated-v3")]
#[path = "../v3/src/design"]
pub mod v3_design {
    pub use super::v3_app_tokens as app_tokens;
    #[path = "badge.rs"]
    pub mod badge;
    #[path = "card.rs"]
    pub mod card;
    #[path = "home.rs"]
    pub mod home;
    #[path = "panel.rs"]
    pub mod panel;
    #[path = "panel_slots.rs"]
    pub mod panel_slots;
    #[path = "tabs.rs"]
    pub mod tabs;
}
