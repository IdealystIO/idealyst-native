//! iOS backend: builds UIKit views via objc2.
//!
//! Real `objc2-ui-kit` calls under `target_os = "ios"`;
//! a stub on other hosts so the crate type-checks during cross-compile.

#[cfg(target_os = "ios")]
mod imp;

#[cfg(not(target_os = "ios"))]
mod stub;

// Pure splice index-clamping policy. Kept un-gated (no `target_os`) so its
// regression test runs from any host — the objc `insert_at` that consumes it
// is ios-only, but the decision it makes is host-testable. See the module docs.
mod splice_policy;

// Pure passthrough hit-test geometry for the screen_recorder PrivateLayer's
// overlay window. Kept un-gated so its regression test (the recursion +
// per-level coordinate conversion that decides whether a canvas touch passes
// through to the app window beneath) runs from any host; the objc traversal
// that feeds it is ios-only. See the module docs.
mod private_layer_hittest;

// Pure portal mount/teardown decisions (which inserted child the anchor
// tracker pins; the de-duplicated key set a portal release must drop).
// Kept un-gated so its regression coverage runs from any host; the objc
// mount/release that consumes it is ios-only. See the module docs.
mod portal_policy;

// Pure animate-vs-snap decision + easing mapping for static
// `transform:` changes with `transitions { transform: … }` (the
// AppShell drawer slide). Un-gated so the regression tests run from
// any host; the `UIView animateWithDuration:` half is ios-only.
mod transform_transition_policy;
mod layout_transition_policy;

// Pure decision for a plain label's `accessibilityLabel` under a
// `text-transform`: UIKit has no such property, so the transform is the
// STRING, and the untransformed text has to be pinned for VoiceOver.
// Un-gated so the regression tests run from any host; the `setText:` /
// `performSelector:` half is ios-only. See the module docs.
mod label_text_policy;
// Where a label draws its text in a frame taller than the text: at the top,
// as web does. Un-gated so the tests run from any host; the
// `drawTextInRect:` override is ios-only (`imp/text_inset.rs`).
mod label_rect_policy;

// Pure four-way decision for draining the coalesced layout pass (run /
// retry / abandon / no-op). Un-gated so the regression tests run from
// any host; the half that borrows the backend and runs Taffy is
// ios-only. See the module docs for the dropped-pass bug it pins.
mod layout_drain_policy;
// Pure never-drop delivery of soft-keyboard frame changes (latest-wins
// mailbox drained by the layout pass when the backend is borrowed).
// Un-gated so the regression tests run from any host; the UIKit observer
// and overlap math are ios-only. See the module docs for the stuck
// keyboard-height band it pins.
mod keyboard_frame_policy;
// Pure halves of the app-level keyboard source: HID usage → Web
// `KeyboardEvent.code`/`.key`, UIKey → `AppKeyEvent`, and the per-press
// forwarding ledger. Un-gated so the tests run from any host; the
// `UIResponder` that feeds them is ios-only (`imp/keyboard.rs`).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod key_input_policy;

// A text area's hardware-press bookkeeping: a press reported from
// `pressesBegan:` is not reported again from the edit it types. Un-gated
// so the tests run from any host.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod field_key_policy;
// A focusable view's press routing (`imp/focus_view.rs`): the key order
// and which `deleteBackward` came from the soft keyboard. Un-gated so the
// tests run from any host.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod focus_view_policy;
// Pure halves of the app-level pointer source + app-situation reporting
// (GameController translation, scroll-pan wheel, pointer-lock state
// machine, UIApplicationState mapping). Un-gated so the tests run on any
// host; the UIKit / GameController code that feeds them is ios-only.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod pointer_input_policy;
/// How the layout pass treats a root that is a `virtual_grid` cell.
mod root_box_policy;
// Which windows the `user_activity()` source observes. Un-gated so the
// tests run from any host; the UIKit recognizer is ios-only
// (`imp/activity.rs`).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod user_activity_policy;
// The robot's UIKit geometry reads: whether a tap at a point reaches a node
// (a label reached through its interactive ancestor) and how a node clips
// its descendants. Un-gated so the tests run from any host; the UIKit walk
// is ios-only. See the module docs.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod hit_reach_policy;
// `object_fit` / `object_position` for the image view: the centred
// `contentMode`, the off-centre content subview's frame, and the intrinsic
// size the measure reads. Un-gated so the tests run from any host.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod image_position_policy;

// Hit slop on iOS: which events use it, which views take a press, the
// registry of views that ask for slop, the re-entrancy flag. Un-gated so
// the tests run from any host; the `hitTest:` half is ios-only
// (`imp/hit_slop.rs`).
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
mod hit_slop_policy;

/// The `keeps_keyboard` mark is read inside UIKit's dispatch, which no test
/// process can drive: pin the two halves.
#[cfg(test)]
mod keeps_keyboard_source_tests {
    #[test]
    fn regression_4319_the_dismiss_recognizer_skips_keeps_keyboard_views() {
        let callbacks = include_str!("imp/callbacks.rs");
        assert!(callbacks.contains(".is_some_and(|v| v.keeps_keyboard())"));
        assert!(include_str!("imp/mod.rs").contains("view.set_keeps_keyboard();"));
        assert!(include_str!("newcore.rs").contains("IosBackend::mark_keeps_keyboard_impl"));
    }
}

/// UIKit's order on a tap (the view's `touchesBegan:`, then the dismiss
/// recognizer's action) needs a real window, so
/// `tests/focusable_view.rs` runs the fix on the simulator. This pins its
/// two halves on the host.
#[cfg(test)]
mod focusable_tap_source_tests {
    #[test]
    fn regression_4335_tapping_a_focusable_view_does_not_blur_it() {
        let callbacks = include_str!("imp/callbacks.rs");
        let body = |from: &str, to: &str| {
            let rest = callbacks.split_once(from).expect(from).1;
            rest.split_once(to).expect(to).0.to_string()
        };
        let receive = body("fn should_receive_touch(", "impl KeyboardDismissTarget");
        assert!(receive.contains("focusable.push(Weak::from(ancestor))"), "the touch records its focusable views");
        let before_end_editing = body("fn dismiss(", "endEditing: true");
        assert!(
            before_end_editing.contains("if self.tap_is_in_focused_view() {\n                return;"),
            "a tap in a focused view returns before `endEditing:`"
        );
    }
}

// `runtime_scene::Host` + the `runtime_vocabulary::caps` traits on
// `IosBackend`, the mount path (`newcore::run_in_view`), and its
// dispatch-site flush driver. NOT target-gated as a whole (unlike
// backend-macos): the flush-driver glue is pure
// scheduler/world code kept host-compilable so its regression tests
// run from any host — the UIKit-dependent Host/caps impls and boot
// path are `cfg(target_os = "ios")` inside the module.
pub mod newcore;

#[cfg(target_os = "ios")]
pub use imp::{
    install_global_self, mount_screen_in_vc, pin_to_edges, schedule_layout_pass,
    set_animated_color, set_animated_f32, with_backend, IosBackend, IosNode,
};

/// Re-export of the helpers crate's most common ObjC anchor type so
/// downstream SDKs can build callback targets without depending on
/// internals of `backend-ios-mobile::imp::callbacks` directly.
#[cfg(target_os = "ios")]
pub use imp::callbacks::CallbackTarget;

#[cfg(target_os = "ios")]
#[doc(hidden)]
pub use imp::paste::use_pasteboard_for_tests;

#[cfg(all(target_os = "ios", feature = "async-driver"))]
pub use backend_ios_core::render_loop::install_render_loop;

/// Install the iOS scheduler (NSTimer-backed). Must be called once
/// before `runtime_shared::render(...)` so timer-driven features
/// (long-press recognizer, presence animations, anything calling
/// `after_ms` / `schedule_microtask`) delay correctly instead of
/// firing synchronously.
#[cfg(target_os = "ios")]
pub use backend_ios_core::scheduler::install_scheduler;

/// Install the Apple NSLog-backed `Logger` so `runtime_shared::log_*` reach the
/// iOS system log (Xcode console / `simctl log show`). Without it,
/// `log_info!`/`log_error!` fall back to `StderrLogger`, whose stderr the
/// system log doesn't capture — Rust-side logs (e.g. an in-app E2E suite's
/// `[E2E-RESULT]` line) silently vanish. Mirror of the web logger install.
#[cfg(target_os = "ios")]
pub use backend_apple_core::log::install_logger;

/// Non-iOS no-op so cross-compile of host code still type-checks.
#[cfg(not(target_os = "ios"))]
pub fn install_logger() {}

#[cfg(not(target_os = "ios"))]
pub use stub::IosBackend;

/// Non-iOS no-op so cross-compile of host code still type-checks.
#[cfg(all(not(target_os = "ios"), feature = "async-driver"))]
pub fn install_render_loop() {}

/// Non-iOS no-op so cross-compile of host code still type-checks.
#[cfg(not(target_os = "ios"))]
pub fn install_scheduler() {}

// Optional runtime-server-client entry point. Exposes `ios_main` /
// `ios_teardown` C symbols the Swift host calls to run the iOS app
// as a thin client of an runtime-server dev-server. Only compiled when
// `--features runtime-server` is set — the native-rendering build path
// pays zero binary cost.
#[cfg(all(target_os = "ios", feature = "runtime-server"))]
mod runtime_server;

// Re-export the C entry points at Rust-path level so the consuming
// staticlib crate can write a linker-anchor that references them.
// Without an anchor, Rust DCEs the symbols from the final .a even
// though they're `#[no_mangle] pub extern "C"` — staticlib output
// only retains symbols that are reachable from the crate's own
// items, and the consumer crate is otherwise empty.
#[cfg(all(target_os = "ios", feature = "runtime-server"))]
pub use runtime_server::{ios_main_with_register, ios_teardown_impl};

// Back-compat C entry symbols, only when a direct consumer (no
// RS-shell crate) needs them. The RS-shell defines its own, so these
// stay gated off to avoid duplicate `#[no_mangle]` symbols.
#[cfg(all(target_os = "ios", feature = "runtime-server", feature = "entry-symbols"))]
pub use runtime_server::{ios_main, ios_teardown};

/// No-op stub for `install_global_self` on non-iOS hosts so the
/// host-platform cross-compile of consumer code still type-checks.
#[cfg(not(target_os = "ios"))]
pub fn install_global_self(_weak: std::rc::Weak<std::cell::RefCell<IosBackend>>) {}

/// Non-iOS no-op stub for the animation property helper. The
/// matching `IosNode` is exposed only on iOS, so consumer code that
/// reaches this path is necessarily host-target only.
#[cfg(not(target_os = "ios"))]
pub fn set_animated_f32<T>(_node: &T, _prop: runtime_shared::animation::AnimProp, _value: f32) {}

#[cfg(not(target_os = "ios"))]
pub fn set_animated_color<T>(
    _node: &T,
    _prop: runtime_shared::animation::AnimProp,
    _value: [f32; 4],
) {
}
