//! Hit-testing link runs (`runtime_shared::TextRun::link`) in a label's
//! attributed string, shared by AppKit and UIKit.
//!
//! Neither `NSTextField` nor `UILabel` reports which character is under a
//! point, so the label's attributed string is laid out again with TextKit
//! (`NSTextStorage` → `NSLayoutManager` → `NSTextContainer`), sized to the
//! rect the label draws its text in. TextKit is the engine both labels
//! draw with, and the three classes and their selectors are the same on
//! both toolkits, so one layout answers both. The caller supplies the
//! text rect and the line-fragment padding its label draws with; points
//! and rects here are in that rect's top-left-origin coordinates.
//!
//! The classes are looked up at run time: they live in AppKit / UIKit,
//! which a leaf backend links and this crate does not.

use objc2::rc::{Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject};
use objc2::{msg_send, msg_send_id};
use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, NSAttributedString, NSRange};

/// A TextKit layout of one label's text, kept only for one hit-test or one
/// pass over its link rects.
pub struct TextLayout {
    // The storage owns the layout manager, which owns the container; all
    // three are held so none is freed mid-query.
    _storage: Retained<AnyObject>,
    layout_manager: Retained<AnyObject>,
    container: Retained<AnyObject>,
}

impl TextLayout {
    /// Lay `attributed` out `width` points wide (unbounded height), with
    /// `line_padding` points of line-fragment padding at each line's ends
    /// and at most `max_lines` lines (`0` = no limit), the way the label
    /// draws it. `None` when TextKit isn't loaded.
    pub fn new(attributed: &NSAttributedString, width: CGFloat, line_padding: CGFloat, max_lines: usize) -> Option<Self> {
        let storage_cls = AnyClass::get("NSTextStorage")?;
        let manager_cls = AnyClass::get("NSLayoutManager")?;
        let container_cls = AnyClass::get("NSTextContainer")?;
        unsafe {
            let alloc: Allocated<AnyObject> = msg_send_id![storage_cls, alloc];
            let storage: Retained<AnyObject> = msg_send_id![alloc, initWithAttributedString: attributed];
            let layout_manager: Retained<AnyObject> = msg_send_id![manager_cls, new];
            let size = CGSize { width, height: CGFloat::MAX };
            let alloc: Allocated<AnyObject> = msg_send_id![container_cls, alloc];
            let container: Retained<AnyObject> = msg_send_id![alloc, initWithSize: size];
            let _: () = msg_send![&*container, setLineFragmentPadding: line_padding];
            let _: () = msg_send![&*container, setMaximumNumberOfLines: max_lines];
            let _: () = msg_send![&*layout_manager, addTextContainer: &*container];
            let _: () = msg_send![&*storage, addLayoutManager: &*layout_manager];
            Some(Self { _storage: storage, layout_manager, container })
        }
    }

    /// The UTF-16 index of the character whose glyph is under `point`, or
    /// `None` when the point is past a line's end, between lines, or
    /// outside the text — only a glyph counts.
    pub fn char_at(&self, point: CGPoint) -> Option<usize> {
        unsafe {
            let glyphs: NSRange = msg_send![&*self.layout_manager, glyphRangeForTextContainer: &*self.container];
            if glyphs.length == 0 {
                return None;
            }
            let mut fraction: CGFloat = 0.0;
            let glyph: usize = msg_send![
                &*self.layout_manager,
                glyphIndexForPoint: point,
                inTextContainer: &*self.container,
                fractionOfDistanceThroughGlyph: &mut fraction,
            ];
            let rect: CGRect = msg_send![
                &*self.layout_manager,
                boundingRectForGlyphRange: NSRange { location: glyph, length: 1 },
                inTextContainer: &*self.container,
            ];
            let inside = point.x >= rect.origin.x
                && point.x < rect.origin.x + rect.size.width
                && point.y >= rect.origin.y
                && point.y < rect.origin.y + rect.size.height;
            if !inside {
                return None;
            }
            Some(msg_send![&*self.layout_manager, characterIndexForGlyphAtIndex: glyph])
        }
    }

    /// The rects the characters `start..end` (UTF-16) cover, one per line
    /// they wrap onto.
    pub fn rects_for(&self, start: usize, end: usize) -> Vec<CGRect> {
        let mut out = Vec::new();
        unsafe {
            let chars = NSRange { location: start, length: end.saturating_sub(start) };
            let glyphs: NSRange = msg_send![
                &*self.layout_manager,
                glyphRangeForCharacterRange: chars,
                actualCharacterRange: std::ptr::null_mut::<NSRange>(),
            ];
            let mut at = glyphs.location;
            let stop = glyphs.location + glyphs.length;
            while at < stop {
                let mut line = NSRange { location: 0, length: 0 };
                let _: CGRect = msg_send![
                    &*self.layout_manager,
                    lineFragmentRectForGlyphAtIndex: at,
                    effectiveRange: &mut line,
                ];
                let line_end = (line.location + line.length).min(stop);
                if line_end <= at {
                    break;
                }
                let rect: CGRect = msg_send![
                    &*self.layout_manager,
                    boundingRectForGlyphRange: NSRange { location: at, length: line_end - at },
                    inTextContainer: &*self.container,
                ];
                out.push(rect);
                at = line_end;
            }
        }
        out
    }
}
