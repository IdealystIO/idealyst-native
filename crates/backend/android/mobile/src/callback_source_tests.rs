//! Every Kotlin listener on a view reaches Rust through a holder: the
//! click handler, the text watcher, the touch handler and the rest. They
//! were leaked boxes, so each list row bind, screen and dialog added holders
//! that lived for the process, and a touch handler's reference to its view
//! kept the view, its Activity and its subtree alive until ART's global
//! reference table overflowed. They now live in `callback_registry`, owned
//! by their view and freed with it. No JVM runs on the host, and a device
//! check needs a live app that binds and recycles list rows while reading
//! the global reference count, so these pin the ownership in the source;
//! the registry's own tests cover freeing.

/// The files that make a view's listeners, with what they are named for.
const MAKERS: &[(&str, &str)] = &[
    ("button", include_str!("imp/primitives/button.rs")),
    ("link", include_str!("imp/primitives/link.rs")),
    ("toggle", include_str!("imp/primitives/toggle.rs")),
    ("slider", include_str!("imp/primitives/slider.rs")),
    ("text_input", include_str!("imp/primitives/text_input.rs")),
    ("text", include_str!("imp/primitives/text.rs")),
    ("touch", include_str!("imp/primitives/touch.rs")),
    ("overlay", include_str!("imp/primitives/overlay.rs")),
    ("virtualizer", include_str!("imp/primitives/virtualizer.rs")),
    ("focus_within", include_str!("imp/focus_within.rs")),
    ("focus_view", include_str!("imp/focus_view.rs")),
    ("text_focus", include_str!("imp/text_focus.rs")),
    ("imp", include_str!("imp/mod.rs")),
];

const BACKEND: &str = include_str!("imp/mod.rs");

/// The body of the first fn whose signature starts with `signature`.
fn body<'a>(src: &'a str, signature: &str) -> &'a str {
    let from = src.find(signature).unwrap_or_else(|| panic!("{signature} is gone"));
    let line_start = src[..from].rfind('\n').map_or(0, |i| i + 1);
    let indent = &src[line_start..from];
    let end_marker = format!("\n{indent}}}\n");
    let len = src[from..].find(&end_marker).unwrap_or_else(|| panic!("{signature} has no end"));
    &src[from..from + len]
}

#[test]
fn regression_view_callbacks_are_freed_with_their_view() {
    for (name, src) in MAKERS {
        for leak in ["leak(", "Box::into_raw("] {
            assert!(!src.contains(leak), "{name} leaks a listener's holder (`{leak}`)");
        }
    }
    let forget = body(BACKEND, "fn forget_view_key(");
    assert!(
        forget.contains("callback_registry::release_view("),
        "a released view keeps its listeners' holders: {forget}"
    );
}

/// A portal and a list free theirs on their own release paths.
#[test]
fn portals_and_lists_free_their_holders() {
    let portal = body(include_str!("imp/primitives/overlay.rs"), "pub(crate) fn release(");
    assert!(portal.contains("callback_registry::release"), "a released portal keeps its dismiss holder");
    let list = body(include_str!("imp/primitives/virtualizer.rs"), "pub(crate) fn release(");
    assert!(list.contains("callback_registry::release"), "a released list keeps its callbacks");
}
