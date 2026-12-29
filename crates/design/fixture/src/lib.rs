//! A small app the design model is proven on (`docs/proposals/design-mcp.md`
//! §8, phase 1): its theme (`brand`), one project component (`charts`),
//! and a settings screen designed as a model (`design/settings.screen.json`)
//! and generated into `design::settings_screen`, with its hand-written
//! slots beside it.

pub mod action;
pub mod actions;
pub mod brand;
pub mod charts;
pub mod tiles;
pub mod design;
pub mod fixed_tile;
pub mod directory;

/// The format-3 modules design-mcp generates from `v3/design/`
/// (`tests/round_trip.rs` keeps them current and checks what they hold).
#[path = "../v3/src/design/app_tokens.rs"]
pub mod v3_app_tokens;

/// The token module of `design_new`'s starter token set and theme (the
/// spec's §4.2 example, with its `type` group as `r#type`). Committed so it
/// compiles with this crate; `tests/round_trip.rs` keeps it current.
#[path = "../v3/starter/app_tokens.rs"]
pub mod v3_starter_tokens;

/// The generated format-3 definition modules, and the functions they call
/// (`panel_slots`, `row_slots`: stubs the developer owns).
#[path = "../v3/src/design"]
pub mod v3_design {
    pub use super::v3_app_tokens as app_tokens;
    #[path = "badge.rs"]
    pub mod badge;
    #[path = "card.rs"]
    pub mod card;
    #[path = "cell.rs"]
    pub mod cell;
    #[path = "chip.rs"]
    pub mod chip;
    #[path = "duo.rs"]
    pub mod duo;
    #[path = "home.rs"]
    pub mod home;
    #[path = "overview.rs"]
    pub mod overview;
    #[path = "panel.rs"]
    pub mod panel;
    #[path = "panel_slots.rs"]
    pub mod panel_slots;
    #[path = "picker.rs"]
    pub mod picker;
    #[path = "row.rs"]
    pub mod row;
    #[path = "row_slots.rs"]
    pub mod row_slots;
    #[path = "shelf.rs"]
    pub mod shelf;
    #[path = "summary.rs"]
    pub mod summary;
    #[path = "tabs.rs"]
    pub mod tabs;
}
