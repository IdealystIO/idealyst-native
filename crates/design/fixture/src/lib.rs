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
