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
//! desktop shells. iOS boots from a `staticlib` whose one line is
//! [`ios_entry!`], and Android from a `cdylib` whose one line is
//! [`android_entry!`]; the `pack` crate's `xcode` and `gradle` steps
//! generate those crates (or an author writes them). And `cargo build`
//! does not *package* an app: a web app needs its JS written from the `.wasm` (the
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

/// The JNI types `android_entry!`'s expansion names. Not an API.
#[cfg(target_os = "android")]
#[doc(hidden)]
pub use jni as __jni;

/// The Android entry point: the natives of the framework's fixed-package
/// bridge class, `io.idealyst.runtime.NativeBridge`, over
/// [`boot::android`](crate::boot::android). Write it in a `cdylib` crate
/// that depends on the app, naming the app's library crate:
///
/// ```ignore
/// // src/lib.rs of a crate with `crate-type = ["cdylib"]`
/// idealyst::android_entry!(my_app);
/// ```
///
/// The app crate provides `pub fn app() -> Element` and
/// `pub fn register_scene_extensions<H>(&mut Registry<H>)`, as for
/// [`entry!`](macro@entry). The natives, which
/// `io.idealyst.runtime.IdealystActivity` calls:
///
/// | `NativeBridge` native | Activity calls it | Forwards to |
/// |---|---|---|
/// | `attach(Context, ViewGroup)` | `onCreate`, with its content root | [`boot::android::attach`](crate::boot::android::attach) |
/// | `detach(Context)` | `onDestroy` | [`boot::android::detach`](crate::boot::android::detach) |
/// | `notifyConfigChanged()` | `onConfigurationChanged` | [`boot::android::notify_config_changed`](crate::boot::android::notify_config_changed) |
/// | `setLaunchUrl(String)` | `onCreate`, before `attach` | [`boot::android::set_launch_url`](crate::boot::android::set_launch_url) |
/// | `deliverLink(String)` | `onNewIntent` | [`boot::android::deliver_link`](crate::boot::android::deliver_link) |
///
/// The bridge's package is fixed, so the export names never carry the
/// app's package: one Kotlin runtime serves every app. `idealyst-pack
/// gradle` generates this crate under `target/`, so an app needs none of
/// its own. Expands to nothing off Android.
#[macro_export]
macro_rules! android_entry {
    ($($app:ident)::+) => {
        #[cfg(target_os = "android")]
        const _: () = {
            use $crate::__jni::objects::{JClass, JObject, JString};
            use $crate::__jni::JNIEnv;

            /// The app's scene-registry seam as a type.
            struct AndroidAppExtensions;

            impl $crate::SceneExtensions for AndroidAppExtensions {
                fn register<H>(registry: &mut $crate::runtime_scene::Registry<H>)
                where
                    H: $crate::SceneHost,
                {
                    $($app)::+::register_scene_extensions(registry);
                }
            }

            #[unsafe(no_mangle)]
            pub extern "system" fn Java_io_idealyst_runtime_NativeBridge_attach<'local>(
                env: JNIEnv<'local>,
                _class: JClass<'local>,
                context: JObject<'local>,
                root: JObject<'local>,
            ) {
                $crate::boot::android::attach::<AndroidAppExtensions>(env, context, root, $($app)::+::app);
            }

            #[unsafe(no_mangle)]
            pub extern "system" fn Java_io_idealyst_runtime_NativeBridge_detach<'local>(
                mut env: JNIEnv<'local>,
                _class: JClass<'local>,
                activity: JObject<'local>,
            ) {
                $crate::boot::android::detach(&mut env, &activity);
            }

            #[unsafe(no_mangle)]
            pub extern "system" fn Java_io_idealyst_runtime_NativeBridge_notifyConfigChanged<'local>(
                _env: JNIEnv<'local>,
                _class: JClass<'local>,
            ) {
                $crate::boot::android::notify_config_changed();
            }

            #[unsafe(no_mangle)]
            pub extern "system" fn Java_io_idealyst_runtime_NativeBridge_setLaunchUrl<'local>(
                mut env: JNIEnv<'local>,
                _class: JClass<'local>,
                url: JString<'local>,
            ) {
                $crate::boot::android::guard_link("setLaunchUrl", || {
                    if let Some(url) = $crate::boot::android::java_string(&mut env, &url) {
                        $crate::boot::android::set_launch_url(&url);
                    }
                });
            }

            #[unsafe(no_mangle)]
            pub extern "system" fn Java_io_idealyst_runtime_NativeBridge_deliverLink<'local>(
                mut env: JNIEnv<'local>,
                _class: JClass<'local>,
                url: JString<'local>,
            ) {
                $crate::boot::android::guard_link("deliverLink", || {
                    if let Some(url) = $crate::boot::android::java_string(&mut env, &url) {
                        $crate::boot::android::deliver_link(&url);
                    }
                });
            }
        };
    };
}

/// The iOS entry point: the four C functions a Swift host calls, over
/// [`boot::ios`](crate::boot::ios). Write it in a `staticlib` crate that
/// depends on the app, naming the app's library crate:
///
/// ```ignore
/// // src/lib.rs of a crate with `crate-type = ["staticlib"]`
/// idealyst::ios_entry!(my_app);
/// ```
///
/// The app crate provides `pub fn app() -> Element` and
/// `pub fn register_scene_extensions<H>(&mut Registry<H>)`, as for
/// [`entry!`](macro@entry). The exports are:
///
/// | C symbol | Swift host calls it | Forwards to |
/// |---|---|---|
/// | `void ios_main(void *root_view)` | view controller's `viewDidLoad` | [`boot::ios::main`](crate::boot::ios::main) |
/// | `void ios_teardown(void)` | view controller's `deinit` | [`boot::ios::teardown`](crate::boot::ios::teardown) |
/// | `void ios_launch_url(const char *)` | `didFinishLaunching`, before `ios_main` | [`boot::ios::launch_url`](crate::boot::ios::launch_url) |
/// | `void ios_open_url(const char *)` | a link while running | [`boot::ios::open_url`](crate::boot::ios::open_url) |
///
/// It cannot be [`entry!`](macro@entry): iOS links a `staticlib` with C
/// exports into the host's executable, while `entry!` writes a `main` for
/// a binary, and one crate's type cannot vary by target. `idealyst-pack
/// xcode` generates this crate under `target/`, so an app needs none of
/// its own. Expands to nothing off iOS.
#[macro_export]
macro_rules! ios_entry {
    ($($app:ident)::+) => {
        #[cfg(target_os = "ios")]
        const _: () = {
            /// The app's scene-registry seam as a type (what `entry!`
            /// generates for the other platforms).
            struct IosAppExtensions;

            impl $crate::SceneExtensions for IosAppExtensions {
                fn register<H>(registry: &mut $crate::runtime_scene::Registry<H>)
                where
                    H: $crate::SceneHost,
                {
                    $($app)::+::register_scene_extensions(registry);
                }
            }

            /// # Safety
            /// Main thread; `root_view` is a valid `UIView *`.
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn ios_main(root_view: *mut ::std::ffi::c_void) {
                unsafe { $crate::boot::ios::main::<IosAppExtensions>(root_view, $($app)::+::app) }
            }

            /// # Safety
            /// Main thread.
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn ios_teardown() {
                unsafe { $crate::boot::ios::teardown() }
            }

            /// # Safety
            /// Main thread, before `ios_main`; `url` is null or a C string.
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn ios_launch_url(url: *const ::std::ffi::c_char) {
                unsafe { $crate::boot::ios::launch_url(url) }
            }

            /// # Safety
            /// Main thread; `url` is null or a C string.
            #[unsafe(no_mangle)]
            pub unsafe extern "C" fn ios_open_url(url: *const ::std::ffi::c_char) {
                unsafe { $crate::boot::ios::open_url(url) }
            }
        };
    };
}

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

/// `Slot<T>`, UI passed into a component (`use idealyst::slot::Slot`). By path
/// only: the plain name `Slot` is the deprecated region trait until the next
/// major.
pub use runtime_vocabulary::slot;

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
