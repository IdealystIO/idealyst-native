//! Runs `tests/scroll/run-host.sh` once: the runtime's Kotlin scrollers under
//! real `MotionEvent`s and Android's own view dispatch, and their borders
//! drawn to a bitmap, on this machine. It needs the layoutlib and Kotlin
//! compiler Android Studio ships; without them it says so and passes, and
//! `scroll_axis_policy` still holds that every scroller takes part.
//!
//! What only a device shows (a finger, a fling, the hardware renderer, the
//! real `RecyclerView`) is in `tests/scroll/CHECKLIST.md`.

use std::process::Command;
use std::sync::OnceLock;

/// The check's output, or `None` when this machine cannot run it.
fn check() -> Option<&'static str> {
    static OUTPUT: OnceLock<Option<String>> = OnceLock::new();
    OUTPUT
        .get_or_init(|| {
            let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/scroll/run-host.sh");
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
            assert!(text.contains("scroll host check: "), "the check did not finish: {text}");
            Some(text)
        })
        .as_deref()
}

fn expect_no_failure(of: &str) {
    let Some(text) = check() else { return };
    assert!(!text.contains(&format!("FAIL {of}:")), "{text}");
}

/// #4336: a vertical `scroll_view` in a vertically scrolling page never
/// scrolled, because the page claimed every drag before it could.
#[test]
fn regression_vertical_scroll_view_inside_a_scrolling_page_never_scrolls() {
    expect_no_failure("nested");
}

/// #4336, reopened: a bordered inner scroller at its end still reported it
/// could scroll, so the page around it never got the drag.
#[test]
fn regression_4336_bordered_inner_scroller_keeps_the_drag_at_its_end() {
    expect_no_failure("nested");
}

/// #4337: a horizontal `scroll_view`'s border moved with its content. So did
/// every other self-scrolling view's.
#[test]
fn regression_horizontal_scroll_view_border_scrolls_away_with_its_content() {
    expect_no_failure("border");
}
