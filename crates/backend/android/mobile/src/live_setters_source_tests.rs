//! The live setters reach Kotlin by method name, and a misspelled one is
//! swallowed with the pending exception, so a change would silently do
//! nothing. No JVM harness runs on the host: these pin each name the Rust
//! side calls to the Kotlin declaration the APK compiles.

const LIVE: &str = include_str!("imp/live.rs");
const OVERLAY: &str = include_str!("imp/primitives/overlay.rs");
const VIRTUALIZER: &str = include_str!("imp/primitives/virtualizer.rs");
const PRESS: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustPressDownLayout.kt");
const DISMISS: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustKeyboardDismiss.kt");
const MODAL: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustModalOverlay.kt");
const LISTS: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustListAdapter.kt");

#[test]
fn every_kotlin_method_a_live_setter_calls_is_declared() {
    for (rust, call, kotlin, declaration) in [
        (LIVE, "\"setPressDown\"", PRESS, "var pressDown"),
        (LIVE, "\"setPreservesFocus\"", DISMISS, "fun setPreservesFocus(view: View, preserve: Boolean)"),
        (OVERLAY, "\"setModal\"", MODAL, "var modal"),
        (VIRTUALIZER, "\"setOverscanFactor\"", LISTS, "var overscanFactor"),
        (VIRTUALIZER, "\"(FF)V\"", LISTS, "fun set(mainDp: Float, crossDp: Float)"),
    ] {
        assert!(rust.contains(call), "Rust no longer calls {call}");
        assert!(kotlin.contains(declaration), "Kotlin lacks `{declaration}` for {call}");
    }
}
