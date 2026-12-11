//! #2900: a selectable styled text's links stayed inert on Android. A
//! selectable text was a stock `TextView`, whose `ArrowKeyMovementMethod`
//! never clicks a `ClickableSpan`, and the backend only gave a
//! `RustLinkListener` to a `RustLabel`. Now the selectable text is a
//! `RustSelectableText`, which opens the link a tap began and ended on and
//! hands every touch to `TextView` first, so a long press still selects.
//!
//! The behaviour lives in Kotlin, where no host Rust test can construct a
//! view, so the wiring is pinned in the source, as `layout_policy`'s gravity
//! test does. The emulator check is a tap on a link of a selectable text
//! opening it, and a long press on it selecting.

const SELECTABLE_KT: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustSelectableText.kt");
const FACTORY_KT: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustViewFactory.kt");
const LINK_SPAN_KT: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustLinkSpan.kt");
const LABEL_KT: &str = include_str!("../runtime/kotlin/io/idealyst/runtime/RustLabel.kt");
const TEXT_RS: &str = include_str!("imp/primitives/text.rs");

#[test]
fn regression_selectable_text_links_open_on_tap() {
    assert!(
        FACTORY_KT.contains("val v = RustSelectableText(context)"),
        "a selectable text is built as RustSelectableText"
    );
    assert!(
        SELECTABLE_KT.contains("class RustSelectableText(context: Context) : TextView(context), LinkActivator"),
        "it stays a TextView (the platform's selection) and takes a link listener"
    );
    // Selection keeps working: TextView sees every touch before the link check.
    let touch = SELECTABLE_KT.find("override fun onTouchEvent").expect("onTouchEvent");
    let body = &SELECTABLE_KT[touch..];
    let sup = body.find("super.onTouchEvent(event)").expect("calls super");
    let activate = body.find("activateLink(pressed.target)").expect("activates the pressed link");
    assert!(sup < activate, "TextView handles the touch before a link activates");
    // Only a tap opens a link: not a long press, a drag or a selection.
    assert!(body.contains("ViewConfiguration.getLongPressTimeout()"));
    assert!(body.contains("scaledTouchSlop"));
    assert!(body.contains("!hasSelection()"));
}

#[test]
fn regression_link_handler_reaches_both_text_views() {
    assert!(LABEL_KT.contains(": View(context), LinkActivator"), "a label takes a link listener");
    assert!(
        LINK_SPAN_KT.contains("(widget as? LinkActivator)?.activateLink(target)"),
        "TalkBack's link activation reaches a selectable text too"
    );
    assert!(
        TEXT_RS.contains("\"io/idealyst/runtime/LinkActivator\""),
        "set_text_link_handler gives the listener to any LinkActivator, not only a label"
    );
}
