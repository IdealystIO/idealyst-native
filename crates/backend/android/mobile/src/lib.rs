//! Android backend: realizes the framework's scene tree into the
//! Android Java View hierarchy via JNI.
//!
//! # File layout
//!
//! - [`imp`] — full Android implementation, gated on
//!   `target_os = "android"`. Split into:
//!   - `imp/mod.rs` — `JNI_OnLoad`, `with_env`, the `AndroidBackend`
//!     struct and its inherent `*_impl` methods (delegating to
//!     per-primitive modules); [`newcore`] adapts them onto
//!     `runtime_scene::Host` + the caps traits.
//!   - `imp/callbacks.rs` — leaked-box wrappers for Click / State /
//!     TextChange / ToggleChange / SliderChange callbacks.
//!   - `imp/jni_exports.rs` — every `Java_io_idealyst_runtime_*`
//!     trampoline the Kotlin runtime calls back into.
//!   - `imp/style.rs` — `apply_rules` plus the GradientDrawable path.
//!   - `imp/animation.rs` — animator builders + the
//!     `Easing → Interpolator` mapping.
//!   - `imp/primitives/*.rs` — one module per primitive kind.
//! - Small shared JNI utilities (`set_text`, `dp_to_px`, `parse_color`,
//!   default LayoutParams) live in `backend_android_core::helpers`.
//! - [`stub`] — non-Android `unreachable!()` stub so the workspace
//!   `cargo check`s on host platforms without an NDK.
//!
//! # Threading
//!
//! The framework's reactive world is thread-local. All backend calls
//! happen on the Android UI thread (where `newcore::start` ran), so
//! `AndroidBackend` is `!Send`/`!Sync` and assumes single-threaded
//! access.
//!
//! JNI access is acquired lazily per call by attaching the current
//! thread to the cached `JavaVM`. The `JavaVM` is captured in
//! `JNI_OnLoad` and stashed in a `static`. This is what lets
//! `AndroidBackend: 'static` — there's no `'local` lifetime tied to a
//! `JNIEnv` living on the stack.

#![allow(unused_imports)]

#[cfg(target_os = "android")]
mod imp;

#[cfg(target_os = "android")]
mod logger;
mod native_readback_policy;
#[cfg(any(target_os = "android", test))]
mod splice_policy;

/// Post-dispatch hook: thread-local `fn()` slot the scheduler /
/// async-executor fire after invoking a callback that may run author
/// code. No-op default; `newcore::start` installs the flush driver
/// here. Mirrors `backend-web/src/dispatch_hook.rs` — the slot is a
/// const-init `Cell`: one thread-local read per fire site.
pub mod dispatch_hook;

/// `runtime_scene::Host` + the `runtime_vocabulary::caps` traits on
/// `AndroidBackend`, the
/// `newcore::start` boot path, and the dispatch-site flush driver.
/// The caps/boot half is android-gated inside the module; the flush
/// driver + its regression tests compile on the host.
pub mod newcore;

/// Phase-timer wrapper around `runtime_shared::debug`'s aggregator.
/// Zero-cost stub when `debug-stats` is off (the macro expansion is
/// a let-binding the optimizer elides). Enabled by passing
/// `--features debug-stats` to the variant at build time. See
/// `phase_timer.rs` for the on/off shapes.
#[cfg(target_os = "android")]
mod phase_timer;

/// Pure-compute helpers + host-runnable regression coverage for
/// `Position::Sticky` on Android. The full registry / JNI-driven
/// pipeline lives in `imp::sticky` (target_os = "android"); this
/// module mirrors the math + the lifecycle invariants in a form
/// that compiles and runs on the host so `cargo test
/// -p backend-android-mobile` exercises the regression coverage
/// from any platform.
///
/// The iOS reference pins all of its sticky tests inside the
/// `cfg(target_os = "ios")` `imp` gate, which means they don't
/// run from host. We deliberately diverge here: the math
/// regression and the empty-registry invariant don't need JNI
/// types, so there's no reason to make them target-gated.
mod sticky_compute;

/// Per-view `on_layout` subscriber registry (fire → post-dispatch hook).
/// Un-gated so its regression test runs on the
/// host; `imp`'s `subscribe_layout` / `run_layout_pass` consume it.
#[allow(dead_code)]
mod layout_subs;

/// Pure layout-scheduling policy (when an `insert` must kick a layout pass),
/// kept un-gated like `sticky_compute` so its regression coverage runs on the
/// host. The JNI-driven insert path that consumes it lives in `imp`.
mod layout_policy;

#[cfg(test)]
mod selectable_link_source_tests;

#[cfg(test)]
mod jni_frame_source_tests;

#[cfg(test)]
mod callback_source_tests;

/// The holders behind each view's Kotlin listeners, owned by the view and
/// freed with it. Un-gated so its tests run on the host.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod callback_registry;

/// One queued poll per async task, however often it is woken. Un-gated so
/// its tests run on the host; `imp/async_executor.rs` holds the queue.
#[cfg_attr(not(all(target_os = "android", feature = "async-driver")), allow(dead_code))]
mod wake_queue;

/// Pure animate-vs-snap decision + interpolator mapping for static
/// `transform:` changes with `transitions { transform: … }` (the
/// AppShell drawer slide). Un-gated like `sticky_compute` so the
/// regression tests run on the host; the `ViewPropertyAnimator` JNI
/// half lives in `imp/style.rs`.
mod transform_transition_policy;

/// Hit slop: which events use it, which views take a press, the walk of the
/// view tree `RustHitSlop.kt` reports, the registry, and the remap of a slop
/// press. Un-gated like `sticky_compute` so the tests run on the host; the
/// JNI half is `imp/hit_slop.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod hit_slop_policy;
// `pointer_events`: the value and its inheritance rule, shared by the hit slop
// walk and `imp/pointer_events.rs`; the dispatch half is `RustPointerEvents.kt`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod pointer_events_policy;
// Whether a tap is on a control, which keeps the soft keyboard up. Un-gated so
// the tests run from any host; the JNI half is in `imp/jni_exports.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod keyboard_dismiss_policy;

/// The packed `TouchResponse` bits `RustTouchListener.kt` reads (consumed,
/// claim, observe). Un-gated like `sticky_compute` so its test runs on the
/// host; the JNI export lives in `imp/jni_exports.rs`.
#[allow(dead_code)]
mod touch_response_policy;

/// Dashed / dotted border geometry handed to `RustBorderDrawable.kt`
/// over JNI (fitted from `runtime_shared::border_dash`), plus the
/// style wire codes. Un-gated like `sticky_compute` so its tests run
/// on the host; the JNI exports live in `imp/jni_exports.rs`.
mod border_dash_policy;

/// `max_lines` → `setMaxLines` / `setEllipsize` mapping and its
/// skip-if-unchanged decision. Un-gated like `sticky_compute` so the
/// tests run on the host; the JNI calls live in `imp/style.rs`.
mod text_truncation_policy;

/// Which curve Android's font scale takes (linear, or the API 34+
/// converter). Un-gated so the tests run on the host; the JNI half lives
/// in `imp/text_size.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod text_scale_policy;

/// What a `.safe_area(...)` view still owes after the host root's own
/// system-bar margins. Un-gated like `sticky_compute` so the regression
/// tests run on the host; the JNI half lives in `imp/mod.rs`.
mod safe_area_policy;

/// Soft-keyboard (IME) overlap state + viewport/transition math. Un-gated
/// like `sticky_compute` so the regression tests run on the host; the
/// JNI half (`RustKeyboardInsets` install + per-frame reports) lives in
/// `imp/soft_keyboard.rs`.
#[allow(dead_code)]
mod soft_keyboard_policy;

/// A CSS-style font stack → the one family name `Typeface.create` takes.
/// Un-gated like `soft_keyboard_policy` so the walk is tested on the host.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod font_family_policy;

/// `text_input`'s return-key label → `EditorInfo` IME action. Un-gated
/// like `soft_keyboard_policy`.
#[allow(dead_code)]
mod return_key_policy;

/// The `EditorInfo` (`inputType`, `imeOptions`) a text field hands the soft
/// keyboard, shared with the Android GPU shell, whose view is the editor
/// the keyboard connects to. Un-gated like `return_key_policy`.
pub mod editor_info_policy;

/// `on_paste`: a paste's clip items → `DroppedFile`s. Un-gated like
/// `soft_keyboard_policy`; the JNI half is `imp/jni_exports.rs`
/// (`nativePaste`) and `RustEditText.pasteFiles`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod paste_policy;

/// `image()` routing (which loader a `src` takes), the iOS-matching Taffy
/// measurement, and the SVG re-raster gate. Un-gated like `sticky_compute`
/// so the regression tests run on the host; the JNI half lives in
/// `imp/primitives/image.rs`.
mod image_policy;

/// Anchored-portal placement (`AnchoredPlacer` wrapper, screen px →
/// viewport dp, overlay root style). Un-gated like `sticky_compute` so the
/// regression tests run on the host; the JNI half lives in
/// `imp/primitives/overlay.rs`.
mod anchored_portal_policy;

/// How a portal overlay reaches the whole window past the system bars.
/// Un-gated like `sticky_compute` so the regression tests run on the host;
/// the JNI half lives in `imp/primitives/overlay.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod window_fill_policy;

/// `overflow` → a view's own `clipToOutline`, with every container built
/// unclipped, so a child overhangs its parent unless that parent states
/// `overflow: hidden`, as on iOS and web. Un-gated like `sticky_compute`
/// so the regression tests run on the host; the JNI half lives in
/// `imp/style.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod overflow_clip_policy;

/// Which registered views a discarded subtree frees (`Host::release_subtree`,
/// a portal's release). Un-gated like `sticky_compute` so the regression
/// tests run on the host; the JNI half lives in `imp/mod.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod subtree_release_policy;

/// Native measure probes asked once per layout pass: the memo a text
/// leaf's and an external view's measure_fn go through. Un-gated like
/// `sticky_compute` so the regression tests run on the host; the JNI half
/// is `imp::probe_measure`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod measure_memo_policy;

/// What `AccessibilityProps` write to a View, and whether a view being
/// created needs any of it. Un-gated like `sticky_compute` so the tests
/// run on the host; the JNI half is `imp::a11y`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod a11y_policy;

/// A style `shadow` as an elevation shadow: elevation and the outline
/// shadow color. Un-gated like `sticky_compute` so the tests run on the
/// host; the JNI half is `style::apply_box_shadow`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod box_shadow_policy;

/// Android `KeyEvent` → Web `key` / `code` / modifiers, and the app-level
/// `AppKeyEvent` built from them. Un-gated like `sticky_compute` so the
/// key tables' tests run on the host; the JNI trampolines that consume it
/// live in `imp/jni_exports.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod app_key_policy;

/// Android `MotionEvent` → app-level `AppPointerEvent` (button-state diffs,
/// wheel units/sign, finger filtering, px → dp, press-stream swallowing for
/// `PreventDefault`) and the app-situation prefs (reduce motion, primary
/// pointer). Un-gated so the tests run on the host; the JNI half lives in
/// `imp/pointer.rs` + `imp/jni_exports.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod app_pointer_policy;

/// How a view clips its descendants, for the robot's `visible_frame`
/// (`IntrospectionOps::content_clip`). Un-gated so the tests run on the
/// host; the JNI read lives in `imp/view_rect.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod content_clip_policy;

/// The robot's key press → the Android `KeyEvent` (keycode + meta state, or
/// committed characters) a hardware keyboard would deliver. Un-gated so the
/// tables are tested on the host; the JNI delivery lives in
/// `imp/native_key.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod native_key_policy;

/// A text field's `on_focus` / `on_blur` dispatch behind its one focus
/// listener. Un-gated so the tests run on the host; the JNI half lives in
/// `imp/text_focus.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod text_focus_policy;

/// A focusable `view`'s keys: the order of its handlers and the app's,
/// which unprevented keys are its text, dead keys, the paste chord, and
/// which releases it swallows. Un-gated so the tests run on the host; the
/// JNI half lives in `imp/focus_view.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod focus_view_policy;

/// Where a text field's caret goes after the app writes its value: the
/// end, as on web and iOS. Un-gated for host tests; the JNI call is in
/// `imp/primitives/text_input.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod text_caret_policy;

/// Which Taffy roots are stack-presenter screens and in what order the
/// pass computes them against their outlet. Un-gated like
/// `sticky_compute` so the ordering tests run on the host; the registry
/// lives in `imp/hosted_root.rs`.
mod hosted_root_policy;

/// Which host's dispatcher a system Back reaching `RustSystemBack` runs
/// (this backend's or the GPU shell's). Un-gated so the tests run on the
/// host.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod system_back_route;

/// Which of the window's views a modal portal takes out of keyboard focus
/// and the accessibility tree. Un-gated so the tests run on the host; the
/// JNI half is in `imp/primitives/overlay.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod modal_confinement_policy;

/// Which Android view backs each `ScrollAxis` (`RustScrollView`,
/// `RustHorizontalScrollView`, `RustTwoAxisScrollView`), the set the sticky walk
/// recognises, and the inner content container's layout rules. Un-gated like
/// `sticky_compute` so the tests run on the host; the JNI half lives in
/// `imp/primitives/scroll_view.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod scroll_axis_policy;
/// End anchoring and the edge observers on a `RecyclerView`: the frame the
/// shared rules run in; see the module. Un-gated so the tests run on the
/// host.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod list_anchor_policy;
/// A list's exact scroll offset from its rows' sizes, not the toolkit's
/// average-based estimate; see the module. Un-gated so the tests run on the
/// host.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod list_offset_policy;
/// The device-pixel arithmetic of `on_end_reached`; see the module. Un-gated
/// so the regression tests run on the host.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod scroll_end_policy;
#[cfg(any(target_os = "android", test))]
mod slider_policy;
#[cfg(test)]
mod live_setters_source_tests;

/// `z_index` / sticky raise → `View.setTranslationZ` mapping shared by
/// the static style apply and animated `AnimProp::ZIndex`. Un-gated like
/// `sticky_compute` so the tests run on the host; the JNI half lives in
/// `imp/style.rs` + `imp/mod.rs`.
mod z_index_policy;

/// Icon fill rule → `Path.FillType`. Un-gated like `z_index_policy`; the JNI
/// half lives in `imp/primitives/icon.rs`.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod icon_fill_policy;

#[cfg(not(target_os = "android"))]
mod stub;

#[cfg(target_os = "android")]
pub use imp::{
    install_global_self, set_animated_color, set_animated_f32, AndroidBackend,
};

/// SDK extension point: leaked-box callback wrapper for header bar
/// buttons. An SDK building a native Toolbar leaks one per button; the
/// pointer flows through `RustActionBarHelper.buildToolbar` and is
/// invoked by the JNI export
/// `Java_io_idealyst_runtime_RustActionBarHelper_nativeInvoke`.
///
/// Exposed `pub` so an SDK can hand the same concrete type to the JNI
/// export — the export dereferences the
/// pointer as `*const HeaderButtonCallback`, so the box layout must
/// match exactly.
#[cfg(target_os = "android")]
pub use imp::callbacks::HeaderButtonCallback;

/// Stable key for a node's animation/instance state — derived from the
/// `JObject*` pointer the `GlobalRef` wraps. SDK helpers crates index
/// per-instance state by this so lookups match what the backend uses
/// internally.
#[cfg(target_os = "android")]
pub fn node_key_of(node: &jni::objects::GlobalRef) -> usize {
    node.as_obj().as_raw() as usize
}

/// Attach the current thread to the JVM (cached `JavaVM` captured at
/// `JNI_OnLoad`) and run `f` with the resulting `JNIEnv`. Public entry
/// point for third-party SDK code (e.g. `webview`'s `Effect` closures
/// that fire outside the build path and need to reach Java without a
/// `&mut AndroidBackend` in scope).
///
/// Panics if `JNI_OnLoad` hasn't fired — which can only happen if the
/// library wasn't loaded by an Android process. Don't call from
/// non-Android code; gate at the SDK level on `cfg(target_os = "android")`.
#[cfg(target_os = "android")]
pub fn with_jni_env<R>(f: impl FnOnce(&mut jni::JNIEnv) -> R) -> R {
    imp::with_env(f)
}

/// Re-export the JNI `GlobalRef` so author-level animation drivers
/// can downcast `view_handle.as_any()` without having to depend on
/// `jni` directly. Matches the iOS backend's `IosNode` re-export.
#[cfg(target_os = "android")]
pub use jni::objects::GlobalRef as AndroidNode;

#[cfg(all(target_os = "android", feature = "async-driver"))]
pub use backend_android_core::render_loop::install_render_loop;

/// Install the Android scheduler (Handler.postDelayed on the main
/// Looper). Must be called once before `newcore::start` so
/// timer-driven features (long-press recognizer, presence
/// animations, anything calling `after_ms` / `schedule_microtask`)
/// delay correctly instead of firing synchronously.
#[cfg(target_os = "android")]
pub use imp::scheduler::install_scheduler;

/// Publish the app's JVM and Android `Context` to `ndk_context`, where
/// SDKs reach the platform (`ndk_context::android_context()`: the
/// clipboard, camera, storage, net…), and capture the app's ClassLoader
/// for finding `io.idealyst.*` classes off the main thread. The backend
/// does this when it is created; a host that draws without it (the GPU
/// shell, `host-android-gpu`) calls it with its activity's context before
/// the app mounts. Call on the main thread; a later call (a relaunched
/// activity) replaces the published context.
#[cfg(target_os = "android")]
pub use imp::init_ndk_context as publish_context;

/// Android's system Back (button and gesture) for another Android host,
/// the GPU shell (`host-android-gpu`): `SystemBack::install(context,
/// dispatch)` before the app mounts, `set_wanted` from the host's
/// `AppEnvOps::set_system_back_wanted`, and drop it when the app stops.
/// This backend routes its own Back the same way: the one implementation
/// of the service on Android (CLAUDE.md §7a). See `imp::system_back`.
#[cfg(target_os = "android")]
pub use imp::system_back::SystemBack;

/// Content sensitivity (Android 15+ `View.setContentSensitivity`) for the
/// GPU shell (`host-android-gpu`), which draws every field into one view:
/// `app_content_sensitivity(view)` is the app-wide setting the CLI writes
/// into the manifest, and `mark_view_sensitive(view, sensitive)` marks the
/// shell's view while a sensitive field is on screen. This backend marks
/// its own fields through the same module (CLAUDE.md §7a). See
/// `imp::content_sensitivity`.
#[cfg(target_os = "android")]
pub use imp::content_sensitivity::{app_content_sensitivity, mark_view_sensitive};

/// Schedule a layout pass retry. The host scheduling layer
/// already wraps this in a retry loop for the initial 0×0 case;
/// SDK code that mutates the view tree outside the normal
/// build path (e.g. drawer's deferred sidebar attach) calls this
/// to force a Taffy → apply_frames cycle once the tree settles.
#[cfg(target_os = "android")]
pub fn schedule_layout_pass() {
    imp::scheduler::schedule_layout_pass_retry(0);
}

/// Synchronously run a Taffy compute + apply_frames pass against
/// the global backend self-handle. Unlike [`schedule_layout_pass`]
/// this does NOT post to the main looper — it runs on the calling
/// thread immediately. Use when the next user-visible frame must
/// reflect a layout change you just made and you can't afford the
/// async hop (drawer screen swap is the canonical case: without a
/// sync layout the new screen flashes briefly with default LPs).
#[cfg(target_os = "android")]
pub fn run_layout_now() {
    if let Some(weak) = imp::backend_self_weak() {
        if let Some(rc) = weak.upgrade() {
            rc.borrow_mut().run_layout();
        }
    }
}

/// Lay `screen` out against `host`'s size instead of the viewport, for
/// a screen a native stack presenter seats in its own container inside
/// the navigator outlet `host` rather than inserting it into the outlet.
/// See `hosted_root_policy` for why. Idempotent; schedules a pass.
#[cfg(target_os = "android")]
pub fn host_screen_root(screen: &jni::objects::GlobalRef, host: &jni::objects::GlobalRef) {
    imp::hosted_root::host(node_key_of(screen), node_key_of(host));
    imp::scheduler::schedule_layout_pass_retry(0);
}

/// Undo [`host_screen_root`] once the presenter has taken `screen` off
/// its stack.
#[cfg(target_os = "android")]
pub fn unhost_screen_root(screen: &jni::objects::GlobalRef) {
    imp::hosted_root::unhost(node_key_of(screen));
}

#[cfg(not(target_os = "android"))]
pub fn run_layout_now() {}

#[cfg(not(target_os = "android"))]
pub fn schedule_layout_pass() {}

/// Notify the backend that the host configuration changed (rotation,
/// multi-window resize, density change, the system dark theme, etc.).
/// Schedules a layout pass against the host root's current dimensions;
/// the existing retry loop covers the brief window where
/// `getWidth/getHeight` still report the pre-change values. Re-reads the
/// color scheme (`Configuration.uiMode`'s night bits) and the font scale
/// (`Configuration.fontScale`, as a `TextScaler`) and reports them: the
/// manifest lists `uiMode` and `fontScale` under `configChanges`, so a
/// dark-theme switch or a text-size change arrives here instead of
/// recreating the Activity. Call from the JNI
/// bridge's `notifyConfigChanged` symbol (the generated wrapper crate
/// routes MainActivity.onConfigurationChanged → here).
#[cfg(target_os = "android")]
pub fn notify_config_changed() {
    log::info!("[layout] notify_config_changed → scheduling layout pass");
    imp::scheduler::schedule_layout_pass_retry(0);
    let backend = imp::ANDROID_BACKEND_SELF.with(|s| s.borrow().clone()).and_then(|w| w.upgrade());
    // The read's borrow ends before the report: a theme that follows the
    // system re-tints from inside it, which reaches the backend again.
    let read = backend.and_then(|b| b.try_borrow().ok().map(|b| (b.color_scheme_impl(), b.context.clone())));
    if let Some((scheme, context)) = read {
        newcore::report_color_scheme(scheme);
        // Every styled text restyles at the new size on the flush the
        // report schedules (`runtime_vocabulary::text_scaling`).
        newcore::report_text_scale(&context);
    }
}

#[cfg(not(target_os = "android"))]
pub fn notify_config_changed() {}

/// Follow the OS text size from another Android host (the GPU shell): report
/// `Configuration.fontScale` as a `TextScaler` through the platform's curve
/// and teach the Robot's held factor the same curve. Call at boot, before
/// the first build; call [`report_text_scale`] again on each configuration
/// change, then flush. This backend does both itself. The one reader of the
/// font scale on Android (CLAUDE.md §7a).
#[cfg(target_os = "android")]
pub fn install_text_scale(context: &jni::objects::GlobalRef) {
    imp::text_size::install(context);
}

/// Report the font scale `context` holds now (see [`install_text_scale`]).
#[cfg(target_os = "android")]
pub fn report_text_scale(context: &jni::objects::GlobalRef) {
    imp::text_size::report_current(context);
}

/// An SDK view sized by `AndroidBackend::install_intrinsic_size_measure`
/// has a new intrinsic size: re-measure it on the next layout pass (and
/// schedule one). Needs no backend borrow, so it is safe from an effect or
/// a looper task.
#[cfg(target_os = "android")]
pub fn intrinsic_size_changed(view: &jni::objects::GlobalRef) {
    imp::mark_natural_size_dirty(node_key_of(view));
}

#[cfg(not(target_os = "android"))]
pub use stub::AndroidBackend;

/// Non-Android no-op so cross-compile of host code still type-checks.
#[cfg(all(not(target_os = "android"), feature = "async-driver"))]
pub fn install_render_loop() {}

/// Non-Android no-op so cross-compile of host code still type-checks.
#[cfg(not(target_os = "android"))]
pub fn install_scheduler() {}

/// Non-Android stub for cross-compile. The wasm/iOS targets pull in
/// the host's `app()` and re-export the welcome example's
/// drive-AV bridge under `cfg(target_os = "android")`; this stub
/// keeps non-Android `cargo check` passing.
#[cfg(not(target_os = "android"))]
pub struct AndroidNode;

#[cfg(not(target_os = "android"))]
pub fn install_global_self(_weak: std::rc::Weak<std::cell::RefCell<AndroidBackend>>) {}

#[cfg(not(target_os = "android"))]
pub fn set_animated_f32(
    _node: &AndroidNode,
    _prop: runtime_shared::animation::AnimProp,
    _value: f32,
) {}

#[cfg(not(target_os = "android"))]
pub fn set_animated_color(
    _node: &AndroidNode,
    _prop: runtime_shared::animation::AnimProp,
    _value: [f32; 4],
) {}

/// Optional runtime-server-client glue. Compiled in only when the `runtime-server`
/// Cargo feature is on. The module exposes `attach` / `drain` /
/// `detach` entry points; the consuming staticlib crate defines its
/// own JNI exports (with package-qualified names like
/// `Java_<pkg>_NativeBridge_attachRuntimeServer`) that trampoline into these.
#[cfg(all(target_os = "android", feature = "runtime-server"))]
pub mod runtime_server;
