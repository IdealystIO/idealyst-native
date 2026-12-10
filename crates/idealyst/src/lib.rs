//! Build and run an idealyst app with plain `cargo build`.
//!
//! # Why the app crate is the artifact
//!
//! The app crate declares one dependency (this crate), writes one line in
//! `src/main.rs`, and builds with cargo like anything else — no generated
//! wrapper crate owning the entry point and boot sequence. A wrapper
//! resolves the framework in a second dependency graph (any disagreement
//! yields two `runtime_core` crates and "expected `Element`, found
//! `Element`"), puts build errors in generated code the author never saw,
//! and keeps `cargo build` / `cargo test` / check-on-save from producing a
//! runnable app without the CLI.
//!
//! # Layout
//!
//! ```ignore
//! // src/lib.rs — your components, unchanged
//! pub fn app() -> Element { … }
//! pub fn register_scene_extensions<H>(registry: &mut Registry<H>) where H: … { … }
//!
//! // src/main.rs — the whole entry point
//! idealyst::entry!(my_app);
//! ```
//!
//! ```toml
//! # Cargo.toml
//! [dependencies]
//! idealyst = "1.2"
//!
//! [package.metadata.idealyst.app]
//! name      = "My App"
//! bundle_id = "com.example.myapp"
//! ```
//!
//! # Choosing a platform
//!
//! By config, never by code. The target triple settles most of it:
//!
//! ```toml
//! # .cargo/config.toml
//! [build]
//! target = "wasm32-unknown-unknown"
//! ```
//!
//! `cargo build` now produces a web app; drop the file and it produces
//! a native one. The shells that *share* a triple (a terminal app and a
//! desktop-window app are both `target_os = "macos"`) are picked by a
//! feature on this crate: `terminal` (any desktop OS), `appkit` or `gpu`
//! (macOS), `gtk` (Linux), `win32` (Windows). A shell counts only on the OS
//! it runs on, so an app selects one per OS:
//!
//! ```toml
//! [target.'cfg(target_os = "macos")'.dependencies]
//! idealyst = { version = "14", features = ["appkit"] }
//! [target.'cfg(target_os = "linux")'.dependencies]
//! idealyst = { version = "14", features = ["gtk"] }
//! ```
//!
//! Two shells active on one target fail the build (`boot`'s
//! `compile_error!`).
//!
//! # Choosing an allocator
//!
//! Also by config. A web bundle that is size-bound rather than
//! allocation-bound can trade throughput for ~10KB:
//!
//! ```toml
//! [package.metadata.idealyst.app]
//! allocator = "small"   # "default" (dlmalloc) | "small" (free list)
//! ```
//!
//! `entry!` emits the matching `#[global_allocator]`. See the `alloc`
//! module (wasm builds only) for what each one costs and why this is
//! metadata rather than a feature.
//!
//! # What still needs a tool
//!
//! `cargo build` produces a runnable app for the web, the terminal and the
//! desktop shells. iOS and Android still boot from a wrapper the CLI
//! generates. And it does not *package* one: a web app needs its JS written from the `.wasm` (the
//! web-glue pass; the `wasm-bindgen` CLI too, only for an app that still
//! links wasm-bindgen), plus `index.html` and asset staging (and
//! `wasm-split` + `wasm-opt` for release); iOS and Android need their bundles
//! assembled. That work is the dev/bundle server's: it watches,
//! runs `cargo build`, post-processes and serves. It is a *consumer* of
//! the build rather than a precondition for it — which is the whole
//! difference.

pub mod boot;

// Web-only: a native shell uses the system allocator, and the crates
// behind these types are wasm deps.
#[cfg(target_arch = "wasm32")]
pub mod alloc;

/// The entry-point macro. See [`macro@entry`].
pub use idealyst_macros::entry;

#[doc(inline)]
pub use boot::{AppConfig, SceneExtensions, SceneHost};

// Re-exported so an app needs exactly one framework dependency, and so
// `entry!`'s expansion can name these paths without assuming the app
// depends on them directly.
pub use runtime_core;
pub use runtime_scene;
pub use runtime_vocabulary;

/// The framework's author surface: everything `runtime_core` exports —
/// `ui!`, `#[component]`, `signal`, `memo`, `effect!`, `handle`,
/// `Handler`, `Element`, the primitives and the rest — so an app writes
/// `use idealyst::{component, signal, ui, Element};` and depends on this
/// crate alone. This crate's own items (`entry!`, `boot`, `AppConfig`)
/// are declared explicitly, so they win over a name the glob brings in.
#[doc(inline)]
pub use runtime_core::*;

/// Vocabulary modules app code names by path, outside `ui!`: the
/// capability traits an extension's mount handler bounds its host on
/// (`H: caps::TextOps`), the primitive payloads (`prims::StackNav`), the
/// style attach engine that handler calls, the escape-to-dismiss stack,
/// and the Robot test seams
/// (`robot::is_test_driven()`, `robot_fn::register`), which are inert
/// unless the app is built with `robot`.
pub use runtime_vocabulary::{builders, caps, escape_dismiss, prims, robot, robot_fn, style_attach};

/// The builders written as plain calls rather than `ui!` tags: a portal
/// or overlay is often made in a handler and mounted later.
pub use runtime_vocabulary::{anchored_overlay, overlay, portal};

/// Items compiled only into a Robot-driven build (`robot_only!`), or one
/// set or the other (`robot_select!`).
pub use runtime_vocabulary::{robot_only, robot_select};

/// The scene model an app names when it registers extensions:
/// `register_scene_extensions<H: Host>(registry: &mut Registry<H>)`.
pub mod scene {
    pub use runtime_scene::{Host, MountCx, Registry};
}

/// What macro output names in an app that depends only on `idealyst`.
/// `ui!`, `#[component]` and the other framework macros emit absolute
/// paths; in such an app they emit `::idealyst::__private::<crate>::…`,
/// since `::runtime_vocabulary` would not resolve there (see
/// `runtime_macros_expand::new_core`). Not an API.
#[doc(hidden)]
pub mod __private {
    pub use runtime_scene;
    pub use runtime_vocabulary;
    pub use runtime_world;
}
