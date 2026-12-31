//! Runs `tests/layout-apply/run-host.sh` once: `RustLayoutApply.applyFrames`,
//! the Kotlin that writes the layout pass's frames onto views, over Android's
//! own views and `LayoutParams` on this machine. It needs the layoutlib and
//! Kotlin compiler Android Studio ships; without them it says so and passes,
//! and `layout_policy::restyle_needs_layout_pass` still holds when a restyle
//! runs a pass.

use std::process::Command;
use std::sync::OnceLock;

/// The check's output, or `None` when this machine cannot run it.
fn check() -> Option<&'static str> {
    static OUTPUT: OnceLock<Option<String>> = OnceLock::new();
    OUTPUT
        .get_or_init(|| {
            let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/layout-apply/run-host.sh");
            let out = match Command::new("bash").arg(script).output() {
                Ok(out) => out,
                Err(e) => {
                    eprintln!("skipped: no bash ({e})");
                    return None;
                }
            };
            let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            if out.status.code() == Some(2) && text.contains("ANDROID_STUDIO") {
                eprintln!("skipped: {text}");
                return None;
            }
            assert!(text.contains("layout-apply host check: "), "the check did not finish: {text}");
            Some(text)
        })
        .as_deref()
}

fn expect_no_failure(of: &str) {
    let Some(text) = check() else { return };
    assert!(!text.contains(&format!("FAIL {of}")), "{text}");
}

/// Every layout pass wrote every view's frame, and `setLayoutParams` asks a
/// view to lay out again whether or not its frame changed. Any pass, a press
/// tint's or a text update's, was an Android measure and layout of the whole
/// tree.
#[test]
fn regression_every_layout_pass_requested_layout_on_every_view() {
    expect_no_failure("unchanged");
}

#[test]
fn a_view_is_placed_by_its_first_frame() {
    expect_no_failure("first");
}

#[test]
fn a_moved_or_resized_frame_is_written() {
    expect_no_failure("moved");
    expect_no_failure("resized");
}

/// A style's size hint, or a cleared trailing margin, written since the
/// pass placed the view: the same frame is put back.
#[test]
fn a_frame_rewritten_since_is_put_back() {
    expect_no_failure("rewritten");
    expect_no_failure("trailing margin");
}

#[test]
fn params_without_margins_are_replaced() {
    expect_no_failure("wrapped");
}

#[test]
fn a_drawer_panel_keeps_its_drawer_params() {
    expect_no_failure("drawer panel");
}
