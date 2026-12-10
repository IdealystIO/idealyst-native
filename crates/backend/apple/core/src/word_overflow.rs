//! A word too long for its line stays whole and overflows: the Apple
//! labels' half of the rule every backend follows (CSS's default
//! `overflow-wrap: normal`, which web and the GPU renderer draw).
//!
//! UIKit's `byWordWrapping` and AppKit's wrapping text cell split a word
//! that doesn't fit its line between two characters: a narrow table header
//! drew "ACTIV" / "E". A label avoids that by laying its text out at least
//! as wide as its widest unbreakable run ([`widest_unbreakable_width`],
//! then [`layout_width`]). No run is then wider than a line, so the toolkit
//! only breaks where line breaking allows. The label's view is as wide as
//! its layout width, past its layout box at the end edge, so the long word
//! shows whole, overflowing as it does on web.
//!
//! A run is the text between two line-break opportunities, found by
//! CoreFoundation's line-break tokenizer (Unicode line breaking, the rules
//! the toolkits wrap by): spaces, after a hyphen, between CJK ideographs.
//! Not a split on whitespace: a Chinese sentence has none, and would count
//! as one word and never wrap.

use std::ffi::c_void;

use objc2::rc::Retained;
use objc2::msg_send_id;
use objc2_foundation::{NSAttributedString, NSRange};

type CFTypeRef = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
struct CFRange {
    location: isize,
    length: isize,
}

/// `kCFStringTokenizerUnitLineBreak`: tokens end at line-break opportunities.
const TOKENIZER_UNIT_LINE_BREAK: usize = 3;
/// `kCFStringTokenizerTokenNone`: the tokenizer is past the last token.
const TOKEN_NONE: usize = 0;

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringTokenizerCreate(
        alloc: CFTypeRef,
        string: CFTypeRef,
        range: CFRange,
        options: usize,
        locale: CFTypeRef,
    ) -> CFTypeRef;
    fn CFStringTokenizerAdvanceToNextToken(tokenizer: CFTypeRef) -> usize;
    fn CFStringTokenizerGetCurrentTokenRange(tokenizer: CFTypeRef) -> CFRange;
    fn CFRelease(cf: CFTypeRef);
}

#[link(name = "CoreText", kind = "framework")]
extern "C" {
    fn CTLineCreateWithAttributedString(string: CFTypeRef) -> CFTypeRef;
    fn CTLineGetTypographicBounds(line: CFTypeRef, ascent: *mut f64, descent: *mut f64, leading: *mut f64) -> f64;
}

/// The width a label lays its text out at, inside a box `box_width` wide:
/// at least its widest unbreakable run, so no word breaks. A label that
/// truncates (a line limit) keeps its box, where web clips it too.
pub fn layout_width(box_width: f64, widest_run: f64, truncates: bool) -> f64 {
    if truncates {
        box_width
    } else {
        box_width.max(widest_run)
    }
}

/// The width of the widest run of `text` that no line may break, in
/// points, rounded up to a whole point. The round-up keeps a run's width
/// within the line the toolkit lays out: its own measure can differ from
/// CoreText's by a fraction of a point, and a line a hair too narrow would
/// split the very word this protects.
pub fn widest_unbreakable_width(text: &NSAttributedString) -> f64 {
    break_runs(text).into_iter().map(|run| line_width(text, run)).fold(0.0f64, f64::max).ceil()
}

/// The width of `text`'s widest paragraph laid out on one line, in points,
/// unrounded. A label's own one-line width less this is the padding its
/// toolkit lays text out inside (an AppKit cell's line-fragment padding),
/// which a run must be given on top of its own width.
pub fn widest_line_width(text: &NSAttributedString) -> f64 {
    let units: Vec<u16> = text.string().to_string().encode_utf16().collect();
    let mut widest = 0.0f64;
    let mut start = 0;
    for end in (0..=units.len()).filter(|&i| i == units.len() || is_paragraph_end(units[i])) {
        if end > start {
            widest = widest.max(line_width(text, NSRange::new(start, end - start)));
        }
        start = end + 1;
    }
    widest
}

fn is_paragraph_end(unit: u16) -> bool {
    matches!(unit, 0x0a | 0x0d | 0x2028 | 0x2029)
}

/// The width of `range` of `text` set on one line.
fn line_width(text: &NSAttributedString, range: NSRange) -> f64 {
    let part: Retained<NSAttributedString> = unsafe { msg_send_id![text, attributedSubstringFromRange: range] };
    // SAFETY: an `NSAttributedString` is toll-free bridged to
    // `CFAttributedString`; the line is released before returning.
    unsafe {
        let line = CTLineCreateWithAttributedString(Retained::as_ptr(&part).cast());
        if line.is_null() {
            return 0.0;
        }
        let width = CTLineGetTypographicBounds(line, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        CFRelease(line);
        width
    }
}

/// The runs of `text` between its line-break opportunities, each without
/// the whitespace that ends it (a line may hang its trailing space; the
/// word alone must fit).
pub(crate) fn break_runs(text: &NSAttributedString) -> Vec<NSRange> {
    let string = text.string();
    let units: Vec<u16> = string.to_string().encode_utf16().collect();
    if units.is_empty() {
        return Vec::new();
    }
    let mut runs = Vec::new();
    // SAFETY: an `NSString` is toll-free bridged to `CFString`; the
    // tokenizer borrows it for the loop and is released after.
    unsafe {
        let tokenizer = CFStringTokenizerCreate(
            std::ptr::null(),
            Retained::as_ptr(&string).cast(),
            CFRange { location: 0, length: units.len() as isize },
            TOKENIZER_UNIT_LINE_BREAK,
            std::ptr::null(),
        );
        if tokenizer.is_null() {
            return vec![NSRange::new(0, units.len())];
        }
        while CFStringTokenizerAdvanceToNextToken(tokenizer) != TOKEN_NONE {
            let range = CFStringTokenizerGetCurrentTokenRange(tokenizer);
            let start = range.location.max(0) as usize;
            let mut end = (start + range.length.max(0) as usize).min(units.len());
            while end > start && is_space(units[end - 1]) {
                end -= 1;
            }
            if end > start {
                runs.push(NSRange::new(start, end - start));
            }
        }
        CFRelease(tokenizer);
    }
    runs
}

/// A UTF-16 unit that is whitespace a line may break after (a no-break
/// space never ends a run, so it is not trimmed as one: the tokenizer does
/// not break after it).
fn is_space(unit: u16) -> bool {
    char::from_u32(unit as u32).is_some_and(|c| c.is_whitespace() && !matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_foundation::NSString;

    fn attributed(text: &str) -> Retained<NSAttributedString> {
        let s = NSString::from_str(text);
        NSAttributedString::from_nsstring(&s)
    }

    fn runs(text: &str) -> Vec<String> {
        let units: Vec<u16> = text.encode_utf16().collect();
        break_runs(&attributed(text))
            .into_iter()
            .map(|r| String::from_utf16(&units[r.location..r.location + r.length]).unwrap())
            .collect()
    }

    #[test]
    fn runs_end_at_spaces_without_the_space() {
        assert_eq!(runs("ACTIVE items  here"), ["ACTIVE", "items", "here"]);
    }

    #[test]
    fn cjk_breaks_between_ideographs() {
        // No spaces, and still four places to break: a whitespace split
        // would make this one unbreakable word.
        assert_eq!(runs("中文句子"), ["中", "文", "句", "子"]);
    }

    #[test]
    fn a_no_break_space_joins_its_words() {
        assert_eq!(runs("10\u{a0}kg bag"), ["10\u{a0}kg", "bag"]);
    }

    #[test]
    fn empty_text_has_no_runs() {
        assert!(runs("").is_empty());
        assert_eq!(widest_unbreakable_width(&attributed("")), 0.0);
    }

    /// Bug (#994): iOS and macOS labels split a word too long for their
    /// box between characters, so a narrow upper-case table header drew
    /// "ACTIV" / "E" where web keeps the word whole and overflows. The
    /// label's layout width is at least its widest word, so the word fits
    /// one line; two words still break between them.
    #[test]
    fn regression_apple_label_broke_a_long_word_mid_word() {
        let word = widest_unbreakable_width(&attributed("ACTIVE"));
        assert!(word > 0.0);
        let box_width = word / 2.0;
        assert_eq!(layout_width(box_width, word, false), word, "the word gets a whole line");

        let two = attributed("ACTIVE items");
        assert_eq!(widest_unbreakable_width(&two), word, "the widest word, not the line");
        assert!(widest_unbreakable_width(&attributed("ACTIVE ACTIVE")) < 2.0 * word, "words still break between them");
    }

    #[test]
    fn the_widest_line_is_the_widest_paragraph() {
        let one = widest_line_width(&attributed("ACTIVE items"));
        assert!(one > widest_line_width(&attributed("ACTIVE")));
        assert_eq!(widest_line_width(&attributed("ACTIVE items\nOK")), one, "each paragraph is its own line");
        assert_eq!(widest_line_width(&attributed("")), 0.0);
    }

    /// Bug (#2831): the min-content probe asked a label to fit at width 0,
    /// which UIKit reads as unbounded, so a label's min-content was its
    /// whole line and a flex row of a list marker and its text overflowed
    /// instead of wrapping. At width 0 the label fits its longest word:
    /// never 0, never the whole line.
    #[test]
    fn regression_min_content_is_the_longest_word_not_the_line() {
        let text = attributed("an extraordinarily long word in a row");
        let word = widest_unbreakable_width(&text);
        let probe = layout_width(0.0, word, false);
        assert_eq!(probe, widest_unbreakable_width(&attributed("extraordinarily")), "the longest word");
        assert!(probe > 0.0, "not 0, which UIKit reads as unbounded");
        assert!(probe < widest_line_width(&text), "not the whole line");
    }

    #[test]
    fn a_truncating_label_keeps_its_box() {
        assert_eq!(layout_width(40.0, 90.0, true), 40.0);
        assert_eq!(layout_width(120.0, 90.0, false), 120.0, "a box wider than every word is the layout width");
    }
}
