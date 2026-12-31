//! Runs `tests/a11y-tree/run-host.sh` once: what TalkBack can reach and what
//! it reads, over the accessibility tree Android builds from the runtime's own
//! views, on this machine. It needs the layoutlib and Kotlin compiler Android
//! Studio ships; without them it says so and passes, and `a11y_policy` alone
//! holds the importance the backend gives a text.

use std::process::Command;
use std::sync::OnceLock;

/// The check's output, or `None` when this machine cannot run it.
fn check() -> Option<&'static str> {
    static OUTPUT: OnceLock<Option<String>> = OnceLock::new();
    OUTPUT
        .get_or_init(|| {
            let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/a11y-tree/run-host.sh");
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
            assert!(text.contains("a11y-tree host check: "), "the check did not finish: {text}");
            Some(text)
        })
        .as_deref()
}

fn expect_no_failure(of: &str) {
    let Some(text) = check() else { return };
    assert!(!text.contains(&format!("FAIL {of}:")), "{text}");
}

/// #4395: TalkBack skipped a `SheetPushRow`. Its texts were not in the
/// accessibility tree, which left the row holding only its chevron, an image
/// with no name.
#[test]
fn regression_4395_talkback_reaches_a_sheet_push_row() {
    expect_no_failure("push-row");
}

/// #4341: a text outside any control was not in the tree either.
#[test]
fn regression_4341_talkback_reaches_plain_text() {
    expect_no_failure("plain-text");
}

/// A label on a container still replaces its text, now that text is in the
/// tree on its own.
#[test]
fn a_named_container_reads_as_its_name_and_keeps_its_controls() {
    expect_no_failure("named-container");
}

#[test]
fn hidden_text_is_not_reached() {
    expect_no_failure("hidden");
}

/// #4396: a link with no label was read by its route, whatever text it held.
#[test]
fn regression_4396_a_link_is_named_by_its_text() {
    expect_no_failure("link-name");
}
