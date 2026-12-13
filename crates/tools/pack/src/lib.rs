//! Packaging steps for an idealyst app built with plain cargo.
//!
//! `cargo build` builds the app; what it produces is not yet what a
//! platform loads. Each step here takes the built artifact (or the app's
//! manifest) and writes what the platform's own tools consume, reading
//! the app's `[package.metadata.idealyst.*]` and its dependency graph's
//! contributions the way the `idealyst` CLI does. The CLI runs the same
//! code; nothing here watches, hot-reloads, or talks to the Robot.
//!
//! - [`web`]: the built `.wasm` → a loadable `pkg/` and a deployable
//!   bundle (`index.html`, content-addressed files, service worker,
//!   icons, compression). Also a cargo `runner`, with `--serve`.
//! - [`premint`]: build and run the app's `premint-dump` bin, writing the
//!   preminted stylesheet.
//! - [`macos`]: the built binary → a signed `<Name>.app`.
//! - [`windows`]: the built `.exe` → the runtime files and SDK artifacts
//!   its dependencies need beside it.
//! - [`xcode`]: the app's manifest → the staticlib, `idealyst.xcconfig`,
//!   Info.plist and the rest an Xcode target links and ships, and a ready
//!   Xcode project whose Run Script phase calls it.
//! - [`gradle`]: the app's manifest → the native library per ABI and a
//!   Gradle library module with the Kotlin runtime, SDK sources, manifest
//!   fragments, resources and dependencies, and a ready Gradle project.
//!
//! The binary is `idealyst-pack`; `docs/web-without-cli.md`,
//! `docs/desktop-without-cli.md`, `docs/ios-without-cli.md` and
//! `docs/android-without-cli.md` are the walkthroughs.

pub mod gradle;
pub mod macos;
pub mod premint;
mod serve;
pub mod web;
pub mod windows;
pub mod xcode;

pub use serve::serve_dir;
