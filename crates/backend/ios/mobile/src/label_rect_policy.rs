//! Where a label draws its text inside a frame taller than the text.
//!
//! `-[UILabel drawTextInRect:]` centres the text vertically in the rect it
//! is given. Web draws a block's text from its top edge, and layout often
//! hands a label a frame taller than its text: a markdown list marker is
//! stretched to its item's height by the default `align-items: stretch`, so
//! on UIKit the "1." sat mid-row beside a two-line item. `IdealystLabel`
//! therefore draws into a rect that starts at the content top and is only
//! as tall as the text (CLAUDE.md §7: the output converges, the mechanism
//! is UIKit's). AppKit's `NSTextField` already draws from the top.
//!
//! Un-gated so the rule is host-testable; the `drawTextInRect:` override
//! that consumes it is ios-only (`imp/text_inset.rs`).

#![cfg_attr(not(target_os = "ios"), allow(dead_code))]

/// A rect as `(x, y, width, height)`, in a top-left-origin space (UIKit's).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The rect to hand `super`'s `drawTextInRect:`: the content rect's top
/// band, `text_height` tall. A text taller than the content (a line limit
/// that truncates, a frame that rounding left a hair short) keeps the whole
/// content rect, which is what UIKit clips and truncates against.
pub(crate) fn top_aligned_text_rect(content: Rect, text_height: f64) -> Rect {
    Rect { height: text_height.clamp(0.0, content.height.max(0.0)), ..content }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTENT: Rect = Rect { x: 4.0, y: 6.0, width: 100.0, height: 60.0 };

    /// #2839 / #2859: a one-line marker in a two-line row's height draws on
    /// the first line, not centred in the row.
    #[test]
    fn regression_tall_label_draws_text_at_the_top() {
        let r = top_aligned_text_rect(CONTENT, 20.0);
        assert_eq!(r, Rect { x: 4.0, y: 6.0, width: 100.0, height: 20.0 });
    }

    #[test]
    fn text_as_tall_as_its_frame_keeps_the_frame() {
        assert_eq!(top_aligned_text_rect(CONTENT, 60.0), CONTENT);
    }

    #[test]
    fn text_taller_than_its_frame_keeps_the_frame_to_clip_against() {
        assert_eq!(top_aligned_text_rect(CONTENT, 90.0), CONTENT);
    }

    #[test]
    fn empty_text_draws_nothing_tall() {
        assert_eq!(top_aligned_text_rect(CONTENT, 0.0).height, 0.0);
    }
}
