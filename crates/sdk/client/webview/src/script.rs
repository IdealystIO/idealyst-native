//! Target-independent pieces the native leaves share: how a source string
//! is shown, and how a message is handed to page script. Un-gated so they
//! are tested on the host.

/// A source that looks like markup is shown as a document; anything else
/// is navigated to as a URL (the Linux and Windows leaves' rule).
pub(crate) fn is_markup(source: &str) -> bool {
    source.trim_start().starts_with('<')
}

/// `s` as a JavaScript string literal, double-quoted, safe to splice into
/// a script the native side evaluates in the page.
///
/// Escapes the quote, the backslash, every control character, and the two
/// line terminators JavaScript has beyond `\n` and `\r` (U+2028, U+2029),
/// which end a statement mid-string in engines older than ES2019.
pub(crate) fn js_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The script a native leaf evaluates to deliver `msg` to the page: a
/// `message` event on `window` whose `data` is the string, the web leaf's
/// contract (`iframe.contentWindow.postMessage(msg, "*")`).
pub(crate) fn dispatch_message_script(msg: &str) -> String {
    format!(
        "window.dispatchEvent(new MessageEvent('message', {{ data: {} }}));",
        js_string_literal(msg)
    )
}

/// `markup` with `shim` as its first script, so it runs before the page's
/// own (a leaf with no document-start script hook). After a leading
/// doctype, which must stay first or the page renders in quirks mode.
#[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
pub(crate) fn with_shim(markup: &str, shim: &str) -> String {
    let script = format!("<script>{shim}</script>");
    let body = markup.trim_start();
    let doctype = body.get(..9).is_some_and(|head| head.eq_ignore_ascii_case("<!doctype"));
    match body.find('>').filter(|_| doctype) {
        Some(end) => format!("{}{script}{}", &body[..=end], &body[end + 1..]),
        None => format!("{script}{body}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_is_shown_as_a_document_and_anything_else_navigates() {
        assert!(is_markup("<h1>hi</h1>"));
        assert!(is_markup("  \n<!doctype html>"));
        assert!(!is_markup("https://example.com"));
        assert!(!is_markup(""));
    }

    #[test]
    fn a_message_survives_quotes_backslashes_and_line_breaks() {
        assert_eq!(js_string_literal(r#"{"a":"b\c"}"#), r#""{\"a\":\"b\\c\"}""#);
        assert_eq!(js_string_literal("one\ntwo\r\tthree"), r#""one\ntwo\r\tthree""#);
        assert_eq!(js_string_literal("\u{2028}\u{2029}\u{0001}"), "\"\\u2028\\u2029\\u0001\"");
        assert_eq!(js_string_literal("café 🚀"), "\"café 🚀\"");
    }

    /// The Android leaf's shim runs before the page's own scripts, and a
    /// doctype stays first.
    #[test]
    fn the_shim_is_the_first_script_and_a_doctype_stays_first() {
        assert_eq!(with_shim("<h1>hi</h1>", "S"), "<script>S</script><h1>hi</h1>");
        assert_eq!(
            with_shim("  <!DOCTYPE html><html><script>post()</script>", "S"),
            "<!DOCTYPE html><script>S</script><html><script>post()</script>"
        );
    }

    /// A message that tries to close the string and run its own code stays
    /// inside the literal.
    #[test]
    fn a_message_cannot_break_out_of_the_dispatch_script() {
        let script = dispatch_message_script(r#""}));alert(1);(({""#);
        assert_eq!(
            script,
            r#"window.dispatchEvent(new MessageEvent('message', { data: "\"}));alert(1);(({\"" }));"#
        );
    }
}
