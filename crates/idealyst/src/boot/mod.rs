//! Per-platform boot sequences.
//!
//! Each submodule holds one platform's `run`, and `run` is re-exported
//! from here under whichever `cfg` selects that platform. That keeps
//! platform choice in **one place** (this file's `cfg` arms) instead of
//! smeared across a build tool, and it keeps the boot sequence in
//! ordinary source you can read, test, and set a breakpoint in.
//!
//! The uniform signature across platforms is:
//!
//! ```ignore
//! pub fn run<E: SceneExtensions, S: BuiltinSet>(app: impl FnOnce() -> Element, config: AppConfig)
//! ```
//!
//! `S` is the set of builtin primitives the app registers. Anything
//! outside it is never named, so LLVM drops its handler along with the
//! imports and JS glue only that handler reached — measured at
//! 195,255 → 126,813 bytes brotli on a `view`+`text` app. `entry!`
//! reads it from `[package.metadata.idealyst.app].primitives` and
//! defaults to the full vocabulary. Native shells ignore it: it exists
//! to shrink a shipped bundle, and a native binary has none.

use runtime_scene::Registry;
// Only the "no shell selected" arm below names `Element` directly —
// every real platform's `run` lives in its own module.
#[cfg(not(any(
    target_arch = "wasm32",
    feature = "terminal",
    all(target_os = "macos", feature = "appkit"),
    all(target_os = "macos", feature = "gpu"),
    all(target_os = "linux", feature = "gtk"),
    all(target_os = "windows", feature = "win32"),
)))]
use runtime_scene::Element;

// ---------------------------------------------------------------------
// Shell selection.
//
// A shell is ACTIVE when its feature is on and the target is the OS it
// runs on (terminal: any native target). Exactly one active shell
// provides `run`; each `pub use` below also excludes the shells listed
// before it, so two active shells produce only the `compile_error!`, not
// a second "`run` is defined multiple times" error on top of it.
// ---------------------------------------------------------------------

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
pub use web::run;

#[cfg(all(not(target_arch = "wasm32"), feature = "terminal"))]
pub mod terminal;
#[cfg(all(not(target_arch = "wasm32"), feature = "terminal"))]
pub use terminal::run;

#[cfg(all(target_os = "macos", feature = "appkit"))]
pub mod appkit;
#[cfg(all(target_os = "macos", feature = "appkit", not(feature = "terminal")))]
pub use appkit::run;

#[cfg(all(target_os = "macos", feature = "gpu"))]
pub mod winit;
#[cfg(all(
    target_os = "macos",
    feature = "gpu",
    not(feature = "terminal"),
    not(feature = "appkit"),
))]
pub use winit::run;

#[cfg(all(target_os = "linux", feature = "gtk"))]
pub mod gtk;
#[cfg(all(target_os = "linux", feature = "gtk", not(feature = "terminal")))]
pub use gtk::run;

#[cfg(all(target_os = "windows", feature = "win32"))]
pub mod win32;
#[cfg(all(target_os = "windows", feature = "win32", not(feature = "terminal")))]
pub use win32::run;

// iOS: no `run`. The Swift host owns the process and calls the C entries
// `ios_entry!` emits over `boot::ios`.
#[cfg(target_os = "ios")]
pub mod ios;

// Android: no `run` either. The Activity owns the process and calls the
// JNI exports `android_entry!` emits over `boot::android`.
#[cfg(target_os = "android")]
pub mod android;

// Two shells active on one target. Cargo features unify across a
// workspace, so this is how two apps asking for different shells meet:
// failing here names the cause, where booting either shell would
// silently run the wrong one for the other app.
#[cfg(any(
    all(
        not(target_arch = "wasm32"),
        feature = "terminal",
        any(
            all(target_os = "macos", feature = "appkit"),
            all(target_os = "macos", feature = "gpu"),
            all(target_os = "linux", feature = "gtk"),
            all(target_os = "windows", feature = "win32"),
        ),
    ),
    all(target_os = "macos", feature = "appkit", feature = "gpu"),
))]
compile_error!(
    "more than one idealyst shell is selected for this target. Enable one of \
     the `idealyst` features `terminal`, `appkit`, `gpu`, `gtk`, `win32` per \
     target. Features unify across a workspace: if two apps in it ask for \
     different shells, give them separate workspaces or select the shell \
     with `cargo build --features idealyst/<shell>`."
);

/// `E::register` against host `H`, as a plain `fn` pointer.
///
/// The windowed hosts keep the registration closure until their event loop
/// starts, so they ask for `'static`. A closure or fn item named inside a
/// shell's `run` carries `E` in its type and would need `E: 'static`; a
/// `fn` pointer's type names only `H`, so the shells' signatures stay the
/// same as every other platform's.
#[allow(dead_code)]
pub(crate) fn registration<E: SceneExtensions, H: SceneHost>() -> fn(&mut Registry<H>) {
    E::register::<H>
}

/// The window a desktop shell opens at, in logical px: the size the CLI's
/// desktop builds open at too, so an app looks the same built either way.
#[allow(dead_code)]
pub(crate) const WINDOW_SIZE: (u32, u32) = (1024, 768);

/// What a scene backend must provide for an app to boot on it.
///
/// An alias trait rather than a bound repeated at every call site: the
/// app's own `register_scene_extensions` carries these same supertraits,
/// and having one name for the set means adding a capability to the
/// seam is a one-line change here instead of an edit in every app.
///
/// `AllCaps` — not a hand-picked subset — because this bound is what an
/// app's registration seam is type-checked against, and a seam may ask
/// for ANY capability its handlers touch: the codeblock handler wants
/// `TextOps`, canvas/video want `ExternalOps`, a virtualizer wants
/// `VirtualizerOps`. Naming a subset here doesn't make the boot path
/// cheaper (`E::register` is monomorphized against one concrete backend
/// that implements every trait — it is the same bound
/// `register_builtins` already requires); it only makes seams outside
/// the subset uncompilable, which is exactly the failure the narrower
/// `Host + StyleServices + InputOps` version produced on every app
/// carrying a real SDK handler.
pub trait SceneHost:
    runtime_scene::Host
    + runtime_vocabulary::style_attach::StyleServices
    + runtime_vocabulary::caps::AllCaps
    + 'static
{
}

impl<T> SceneHost for T where
    T: runtime_scene::Host
        + runtime_vocabulary::style_attach::StyleServices
        + runtime_vocabulary::caps::AllCaps
        + 'static
{
}

/// The app's scene-registry seam, lifted to a type.
///
/// SDK payloads (tables, forms, canvases, …) lower to scene items whose
/// handlers must be registered before realize — an unregistered payload
/// panics naming a raw `TypeId`. Apps expose that as a *generic*
/// function, `register_scene_extensions<H>(&mut Registry<H>)`, because
/// each backend realizes them differently.
///
/// A generic function can't be passed as a value, so a uniform
/// `run(app, register, config)` is impossible. Implementing this trait
/// on a zero-sized type moves the genericity into the type system,
/// where each platform's `run` monomorphizes it against its own
/// backend. `entry!` generates the impl; hand-written entry points
/// implement it directly.
pub trait SceneExtensions {
    fn register<H>(registry: &mut Registry<H>)
    where
        H: SceneHost;
}

/// Values read from `[package.metadata.idealyst.app]` at compile time.
///
/// Populated by `entry!`, which can see the consuming crate's
/// `Cargo.toml`. Fields are `&'static str` because they're baked in —
/// there is no runtime source for them on a platform like wasm.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppConfig {
    /// Human-readable app name. Window title, task-switcher label.
    pub name: &'static str,
    /// Reverse-DNS identity (`com.example.app`). Used by the platforms
    /// that require one — macOS/iOS bundles, Android packages.
    pub bundle_id: &'static str,
    /// Web only: the CSS selector this app mounts into.
    pub mount_selector: &'static str,
    /// Terminal only: px per character cell, for translating the layout
    /// engine's pixel geometry to a character grid. `None` leaves the
    /// natural 1px = 1 cell. `entry!` reads `cell_size` from the manifest;
    /// absent, it is `(8, 16)` when `targets` names any platform besides
    /// `terminal` (the app is authored in px) and `None` otherwise.
    pub cell_size: Option<(f32, f32)>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            name: "idealyst-app",
            bundle_id: "ai.idealyst.app",
            mount_selector: "#app",
            cell_size: None,
        }
    }
}

// ---------------------------------------------------------------------
// No shell selected.
//
// A native target with no active shell has no `run` to offer. This
// arm still COMPILES and fails at run time, deliberately.
//
// The compile-time version (an unsatisfiable trait bound with
// `#[diagnostic::on_unimplemented]`) was strictly worse in practice:
// building the app's binary for the host is completely routine —
// `cargo test`, `cargo check`, and every rust-analyzer save do it — so
// a hard error there breaks the app's own test suite and reddens the
// IDE for a web app that is configured perfectly correctly. Failing at
// run time costs nothing (a native binary of a web app was never going
// to do anything useful) and the message is just as actionable. A shell
// feature selected for another OS (`appkit` on Linux) lands here too.
// ---------------------------------------------------------------------

#[cfg(not(any(
    target_arch = "wasm32",
    feature = "terminal",
    all(target_os = "macos", feature = "appkit"),
    all(target_os = "macos", feature = "gpu"),
    all(target_os = "linux", feature = "gtk"),
    all(target_os = "windows", feature = "win32"),
)))]
pub fn run<E: SceneExtensions, S: runtime_vocabulary::BuiltinSet>(
    _app: impl FnOnce() -> Element,
    _config: AppConfig,
) {
    panic!(
        "no idealyst shell is selected for this target.\n\n\
         This binary was built for the HOST, not for a shell that can \
         display anything.\n\n\
         For a web app, set the target in .cargo/config.toml:\n    \
         [build]\n    target = \"wasm32-unknown-unknown\"\n\n\
         For a desktop or terminal app, enable the shell feature for the \
         OS it runs on in Cargo.toml: `terminal` (any desktop OS), \
         `appkit` or `gpu` (macOS), `gtk` (Linux), `win32` (Windows):\n    \
         [target.'cfg(target_os = \"macos\")'.dependencies]\n    \
         idealyst = {{ version = \"14\", features = [\"appkit\"] }}"
    )
}
