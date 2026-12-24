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
const ICON: &str = include_str!("imp/primitives/icon.rs");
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

/// REGRESSION (#3943 review): a live `lanes` change called `setLayoutManager`
/// under the backend's borrow. It recycles every mounted row before it
/// returns, and a row's teardown borrows the backend, so the app aborted. Only
/// a device runs that path; this pins the deferral.
#[test]
fn regression_a_live_lanes_change_waits_for_the_backend_borrow_to_end() {
    let from = VIRTUALIZER.find("pub(crate) fn update_layout(").expect("update_layout");
    let body = &VIRTUALIZER[from..from + VIRTUALIZER[from..].find("\n}").expect("its end")];
    assert!(body.contains("schedule_microtask(move || apply_layout("), "applied inline: {body}");
    assert!(!body.contains("replace_layout_manager"), "replaced under the borrow: {body}");
}

/// REGRESSION (#3943 review): `update_text_input_placeholder` kept the trait's
/// silent no-op, so a live `placeholder` on a `text_input` was ignored while a
/// `text_area`'s was followed. Both write the same `EditText` hint.
#[test]
fn regression_a_live_text_input_placeholder_is_written_like_a_text_area_s() {
    const NEWCORE: &str = include_str!("newcore.rs");
    for op in ["fn update_text_input_placeholder(", "fn update_text_area_placeholder("] {
        let from = NEWCORE.find(op).unwrap_or_else(|| panic!("{op} is not implemented"));
        let body = &NEWCORE[from..from + NEWCORE[from..].find('}').expect("its end")];
        assert!(body.contains("update_placeholder_impl(self, node, placeholder)"), "{op} {body}");
    }
    assert!(LIVE.contains("\"setHint\""));
}

/// REGRESSION (#4029): `update_icon_data` kept the trait's silent no-op, so
/// `icon(data = signal)` drew the first glyph for good. The swap must reshape
/// the mounted drawable: a new one loses the tint, level and stroke animator.
#[test]
fn regression_live_icon_data_swaps_glyph_4029() {
    const NEWCORE: &str = include_str!("newcore.rs");
    let from = NEWCORE.find("fn update_icon_data(").expect("update_icon_data is not implemented");
    let body = &NEWCORE[from..from + NEWCORE[from..].find('}').expect("its end")];
    assert!(body.contains("update_icon_data_impl(self, node, data)"), "{body}");

    let from = ICON.find("pub(crate) fn update_data(").expect("update_data");
    let body = &ICON[from..from + ICON[from..].find("\n}").expect("its end")];
    for call in ["\"setShape\"", "set_paint_style(env, &paint, data.filled)", "\"invalidate\""] {
        assert!(body.contains(call), "the swap lacks {call}: {body}");
    }
    assert!(!body.contains("setImageDrawable"), "the drawable is replaced: {body}");
}
