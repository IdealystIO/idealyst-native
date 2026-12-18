//! The app's entry point. `entry!` reads `[package.metadata.idealyst.app]`
//! and emits the platform `main`; the shell comes from this crate's features
//! (or from `idealyst dev`).
idealyst::entry!(window_bars);
