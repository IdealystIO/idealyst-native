//! Shared attributed-string assembly for styled text runs
//! (`runtime_shared::styled_text`).
//!
//! Both Apple leaf backends realize a styled text node as ONE
//! `NSAttributedString` on the platform label (UILabel's
//! `attributedText`, NSTextField's `attributedStringValue`) — the
//! platform text engine then wraps the mixed-style paragraph as a
//! single unit, which is the whole point of the runs model.
//!
//! This module owns the toolkit-agnostic half: appending fragments
//! and building attribute dictionaries from already-constructed
//! platform objects. `UIFont`/`NSFont` and `UIColor`/`NSColor` differ
//! per toolkit, but they're all `NSObject`s to the attributed string,
//! and the attribute KEYS share raw values across UIKit and AppKit
//! ("NSFont", "NSColor", "NSBackgroundColor", "NSParagraphStyle") — the same hard-coded
//! strings the codeblock SDK uses to avoid a linker dependency on the
//! imported constants. The leaf backends own font/color construction
//! and hand finished objects in via [`RunAttrs`].
//!
//! Only run DELTAS are attributed. Unattributed ranges take the
//! label's own font/text-color properties (both toolkits merge label
//! properties in for attributes the string doesn't specify), so the
//! paragraph style keeps flowing through the regular
//! `apply_text_style` path. The one ordering rule — set label font
//! properties BEFORE the attributed string, never after — is enforced
//! by the callers: every property change re-realizes the attributed
//! string afterwards (setting `.font` after `attributedText` stomps
//! per-range fonts on UIKit).

use objc2::rc::{Allocated, Retained};
use objc2::runtime::AnyClass;
use objc2::{msg_send, msg_send_id};
use objc2_foundation::{
    NSAttributedString, NSMutableAttributedString, NSMutableDictionary, NSNumber, NSObject, NSString,
};

/// Raw attribute-key strings, identical on UIKit and AppKit.
const KEY_FONT: &str = "NSFont";
const KEY_FOREGROUND: &str = "NSColor";
const KEY_BACKGROUND: &str = "NSBackgroundColor";
const KEY_UNDERLINE: &str = "NSUnderline";
const KEY_UNDERLINE_COLOR: &str = "NSUnderlineColor";
const KEY_STRIKETHROUGH: &str = "NSStrikethrough";
const KEY_PARAGRAPH_STYLE: &str = "NSParagraphStyle";

/// `NSUnderlineStyleSingle` — the "draw one line" bit. The pattern bits
/// below are OR'd on top; a bare `Single` is `NSUnderlineStylePatternSolid`
/// (0x0000), i.e. a continuous line.
const UNDERLINE_SINGLE: i64 = 0x01;
/// `NSUnderlineStylePatternDot`.
const UNDERLINE_PATTERN_DOT: i64 = 0x0100;
/// `NSUnderlineStylePatternDash`.
const UNDERLINE_PATTERN_DASH: i64 = 0x0200;
/// `kCTFontItalicTrait` / `NSFontDescriptorTraitItalic` /
/// `UIFontDescriptorSymbolicTraits.traitItalic` — the same bit in all
/// three spellings, because they all bridge to CoreText's trait mask.
const TRAIT_ITALIC: u32 = 1 << 0;

/// The `NSUnderline` attribute value for a framework underline style.
/// Shared so UIKit and AppKit can't drift on the mask (CLAUDE.md §7).
pub fn underline_mask(style: runtime_shared::UnderlineStyle) -> i64 {
    use runtime_shared::UnderlineStyle;
    UNDERLINE_SINGLE
        | match style {
            UnderlineStyle::Solid => 0,
            UnderlineStyle::Dotted => UNDERLINE_PATTERN_DOT,
            UnderlineStyle::Dashed => UNDERLINE_PATTERN_DASH,
        }
}

/// Derive the italic face of `font` through its font descriptor.
///
/// The descriptor route (rather than AppKit's `NSFontManager
/// convertFont:toHaveTrait:`) is the one spelling that exists on BOTH
/// toolkits — `+[NSFont fontWithDescriptor:size:]` and
/// `+[UIFont fontWithDescriptor:size:]` take the same selector and the
/// trait bit has the same value — so the two backends can share this
/// and produce the same face. `font_class` is `NSFont`/`UIFont`; size
/// `0.0` means "keep the descriptor's own size".
///
/// Returns `None` when the family has no italic face, so the caller can
/// fall back to the upright font rather than rendering nothing.
pub fn with_italic_trait(
    font: &Retained<NSObject>,
    font_class: &AnyClass,
) -> Option<Retained<NSObject>> {
    unsafe {
        let descriptor: Option<Retained<NSObject>> = msg_send_id![&**font, fontDescriptor];
        let descriptor = descriptor?;
        let italic_descriptor: Option<Retained<NSObject>> =
            msg_send_id![&*descriptor, fontDescriptorWithSymbolicTraits: TRAIT_ITALIC];
        let italic_descriptor = italic_descriptor?;
        msg_send_id![font_class, fontWithDescriptor: &*italic_descriptor, size: 0.0f64]
    }
}

/// Give an already-resolved `font` the requested `style`.
///
/// Every font a label draws with goes through this after its family,
/// weight and size are resolved, whatever the source: a registered
/// typeface, a named system face or the plain system font. `font_style:
/// Italic` therefore lands with or without a `font_family`, as CSS
/// `font-style` does on web. An italic face the registry already picked
/// keeps its trait (the descriptor pass is then a no-op), and a family
/// with no italic cut keeps its upright face.
pub fn with_font_style(
    font: Retained<NSObject>,
    style: runtime_shared::FontStyle,
    font_class: &AnyClass,
) -> Retained<NSObject> {
    match style {
        runtime_shared::FontStyle::Italic => with_italic_trait(&font, font_class).unwrap_or(font),
        runtime_shared::FontStyle::Normal => font,
    }
}

/// Platform attribute objects for one run — `None` fields inherit the
/// label's own properties. Built by the leaf backend (it owns
/// `UIFont`/`NSFont` construction), consumed here.
pub struct RunAttrs {
    pub font: Option<Retained<NSObject>>,
    pub foreground: Option<Retained<NSObject>>,
    pub background: Option<Retained<NSObject>>,
    /// `NSUnderline` mask — see [`underline_mask`].
    pub underline: Option<i64>,
    /// `NSUnderlineColor`; `None` leaves the line following the run's
    /// foreground color, which is the toolkit default.
    pub underline_color: Option<Retained<NSObject>>,
    /// A single line through the run, in its foreground color
    /// (`NSStrikethrough` = `NSUnderlineStyleSingle`).
    pub strikethrough: bool,
}

impl RunAttrs {
    pub fn is_empty(&self) -> bool {
        self.font.is_none()
            && self.foreground.is_none()
            && self.background.is_none()
            && self.underline.is_none()
            && self.underline_color.is_none()
            && !self.strikethrough
    }
}

/// Assemble the full attributed string: one fragment per `(text,
/// attrs)` pair, in order. Plain fragments (empty attrs) are appended
/// without an attribute dictionary so they inherit label properties.
pub fn build_attributed(runs: &[(&str, RunAttrs)]) -> Retained<NSMutableAttributedString> {
    let attributed: Retained<NSMutableAttributedString> = unsafe {
        let cls = objc2::class!(NSMutableAttributedString);
        msg_send_id![cls, new]
    };
    for (text, attrs) in runs {
        let ns_text = NSString::from_str(text);
        let fragment: Retained<NSAttributedString> = if attrs.is_empty() {
            unsafe {
                let cls = objc2::class!(NSAttributedString);
                let alloc: Allocated<NSAttributedString> = msg_send_id![cls, alloc];
                msg_send_id![alloc, initWithString: &*ns_text]
            }
        } else {
            let dict = attrs_dict(attrs);
            unsafe {
                let cls = objc2::class!(NSAttributedString);
                let alloc: Allocated<NSAttributedString> = msg_send_id![cls, alloc];
                msg_send_id![
                    alloc,
                    initWithString: &*ns_text,
                    attributes: &*dict,
                ]
            }
        };
        let _: () = unsafe { msg_send![&*attributed, appendAttributedString: &*fragment] };
    }
    attributed
}

/// Align the whole of `attributed`. An `NSAttributedString` draws by its own
/// paragraph style rather than the label's alignment, and the runs carry none.
/// `alignment` is the toolkit's `NSTextAlignment` value: `Right` and `Center` swap
/// between macOS on x86_64 and everything else, so the leaf backend supplies it.
/// Only the paragraph style changes; per-range fonts and colours stay.
pub fn set_paragraph_alignment(attributed: &NSMutableAttributedString, alignment: isize) {
    let key = NSString::from_str(KEY_PARAGRAPH_STYLE);
    unsafe {
        let style: Retained<NSObject> = msg_send_id![objc2::class!(NSMutableParagraphStyle), new];
        let _: () = msg_send![&*style, setAlignment: alignment];
        let length: usize = msg_send![attributed, length];
        let range = objc2_foundation::NSRange { location: 0, length };
        let _: () = msg_send![attributed, addAttribute: &*key, value: &*style, range: range];
    }
}

fn attrs_dict(attrs: &RunAttrs) -> Retained<NSMutableDictionary<NSString, NSObject>> {
    let dict: Retained<NSMutableDictionary<NSString, NSObject>> = unsafe {
        let cls = objc2::class!(NSMutableDictionary);
        msg_send_id![cls, new]
    };
    let mut put = |key: &str, value: &NSObject| {
        let k = NSString::from_str(key);
        let _: () = unsafe { msg_send![&*dict, setObject: value, forKey: &*k] };
    };
    if let Some(f) = &attrs.font {
        put(KEY_FONT, f);
    }
    if let Some(c) = &attrs.foreground {
        put(KEY_FOREGROUND, c);
    }
    if let Some(b) = &attrs.background {
        put(KEY_BACKGROUND, b);
    }
    if let Some(mask) = attrs.underline {
        let number = NSNumber::new_i64(mask);
        let value: &NSObject = unsafe { &*(&*number as *const NSNumber as *const NSObject) };
        put(KEY_UNDERLINE, value);
    }
    if let Some(c) = &attrs.underline_color {
        put(KEY_UNDERLINE_COLOR, c);
    }
    if attrs.strikethrough {
        let number = NSNumber::new_i64(underline_mask(runtime_shared::UnderlineStyle::Solid));
        let value: &NSObject = unsafe { &*(&*number as *const NSNumber as *const NSObject) };
        put(KEY_STRIKETHROUGH, value);
    }
    dict
}

/// Pick a concrete font size for a run: the run's own `font_size`
/// (resolved) when present, else the paragraph's. Shared so iOS and
/// macOS can't drift on the precedence.
pub fn run_font_size(style: &runtime_shared::TextRunStyle, base_size: f64) -> f64 {
    match style.font_size.as_ref().map(|t| t.resolve()) {
        Some(runtime_shared::Length::Px(px)) if px > 0.0 => px as f64,
        _ => base_size,
    }
}

/// Does this run style need a font object at all? (Any of family /
/// weight / style / size set — a color-only run inherits the label
/// font.) `font_style` counts: italic is a different FACE, derived
/// from the base font's descriptor, not an attribute the text engine
/// can apply on its own.
pub fn run_needs_font(style: &runtime_shared::TextRunStyle) -> bool {
    style.font_family.is_some()
        || style.font_weight.is_some()
        || style.font_style.is_some()
        || style.font_size.is_some()
}

/// Classify one entry of a CSS-ish font-family stack for system-font
/// dispatch. The leaf backend walks the stack in order: `Named` gets
/// looked up by PostScript/display name, the generics map to the
/// toolkit's system font constructors.
pub enum StackEntry<'a> {
    Monospace,
    SansSerif,
    Named(&'a str),
}

/// Split a `System("ui-monospace, SFMono-Regular, Menlo, monospace")`
/// stack into dispatchable entries, trimming whitespace and quotes.
pub fn parse_font_stack(stack: &str) -> Vec<StackEntry<'_>> {
    stack
        .split(',')
        .map(|s| s.trim().trim_matches('"').trim_matches('\''))
        .filter(|s| !s.is_empty())
        .map(|s| match s.to_ascii_lowercase().as_str() {
            "monospace" | "ui-monospace" => StackEntry::Monospace,
            "sans-serif" | "system-ui" | "ui-sans-serif" => StackEntry::SansSerif,
            _ => StackEntry::Named(s),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Foundation-only assembly check (no AppKit/UIKit, runs headless):
    /// fragments append in order to the full concatenated string, and a
    /// styled run's attributes land on exactly its own range. Attribute
    /// VALUES are opaque `NSObject`s to the attributed string, so
    /// placeholder `NSString`s stand in for the platform color/font
    /// objects — the leaf backends' object construction is exercised by
    /// the live robot pass, not here (needs a UI toolkit + main thread).
    #[test]
    fn build_attributed_places_attrs_on_the_styled_range_only() {
        let marker: Retained<NSObject> = unsafe {
            let s = NSString::from_str("#bg-marker");
            Retained::cast(s)
        };
        let runs = [
            (
                "the ",
                RunAttrs {
                    font: None,
                    foreground: None,
                    background: None,
                    underline: None,
                    underline_color: None,
                    strikethrough: false,
                },
            ),
            (
                "ui!",
                RunAttrs {
                    font: None,
                    foreground: None,
                    background: Some(marker),
                    underline: None,
                    underline_color: None,
                    strikethrough: false,
                },
            ),
            (
                " macro",
                RunAttrs {
                    font: None,
                    foreground: None,
                    background: None,
                    underline: None,
                    underline_color: None,
                    strikethrough: false,
                },
            ),
        ];
        let attributed = build_attributed(&runs);

        let s: Retained<NSString> = unsafe { msg_send_id![&*attributed, string] };
        assert_eq!(s.to_string(), "the ui! macro");

        let key = NSString::from_str(KEY_BACKGROUND);
        // Index 5 is inside "ui!" (bytes 4..7) — attribute present.
        let inside: *mut NSObject = unsafe {
            msg_send![
                &*attributed,
                attribute: &*key,
                atIndex: 5usize,
                effectiveRange: std::ptr::null_mut::<objc2_foundation::NSRange>(),
            ]
        };
        assert!(!inside.is_null(), "styled range carries the background attr");
        // Index 1 is inside "the " — no attribute.
        let outside: *mut NSObject = unsafe {
            msg_send![
                &*attributed,
                attribute: &*key,
                atIndex: 1usize,
                effectiveRange: std::ptr::null_mut::<objc2_foundation::NSRange>(),
            ]
        };
        assert!(outside.is_null(), "plain range carries no background attr");
    }

    #[test]
    fn parse_font_stack_classifies_generics_and_names() {
        let entries = parse_font_stack("ui-monospace, \"SF Mono\", Menlo, monospace");
        assert!(matches!(entries[0], StackEntry::Monospace));
        assert!(matches!(entries[1], StackEntry::Named("SF Mono")));
        assert!(matches!(entries[2], StackEntry::Named("Menlo")));
        assert!(matches!(entries[3], StackEntry::Monospace));
    }

    /// The pattern bits ride ON TOP of `NSUnderlineStyleSingle` — a
    /// pattern alone (0x0100) is `NSUnderlineStyleNone` with a pattern
    /// and draws nothing, which is the failure mode this pins.
    #[test]
    fn underline_mask_ors_the_pattern_onto_single() {
        use runtime_shared::UnderlineStyle;
        assert_eq!(underline_mask(UnderlineStyle::Solid), 0x01);
        assert_eq!(underline_mask(UnderlineStyle::Dotted), 0x0101);
        assert_eq!(underline_mask(UnderlineStyle::Dashed), 0x0201);
        for style in [UnderlineStyle::Solid, UnderlineStyle::Dotted, UnderlineStyle::Dashed] {
            assert_eq!(
                underline_mask(style) & 0x01,
                0x01,
                "{style:?} must keep the Single bit or nothing is drawn"
            );
        }
    }

    /// An underline-only run must still produce an attribute dictionary
    /// — `is_empty()` gating it away was how the first cut silently
    /// dropped diagnostics marks.
    #[test]
    fn regression_underline_only_run_is_not_empty() {
        let attrs = RunAttrs {
            font: None,
            foreground: None,
            background: None,
            underline: Some(underline_mask(runtime_shared::UnderlineStyle::Dotted)),
            underline_color: None,
            strikethrough: false,
        };
        assert!(!attrs.is_empty());
    }

    /// A strike-only run (markdown's `~~strike~~`) carries attributes.
    #[test]
    fn strike_only_run_is_not_empty() {
        let attrs = RunAttrs {
            font: None,
            foreground: None,
            background: None,
            underline: None,
            underline_color: None,
            strikethrough: true,
        };
        assert!(!attrs.is_empty());
    }

    #[test]
    fn run_needs_font_counts_italic() {
        use runtime_shared::{FontStyle, TextRunStyle};
        let mut s = TextRunStyle::default();
        assert!(!run_needs_font(&s));
        s.font_style = Some(FontStyle::Italic);
        assert!(run_needs_font(&s), "italic is a different face, not an attribute");
    }

    #[test]
    fn run_font_size_prefers_run_size_over_base() {
        use runtime_shared::{Length, Tokenized, TextRunStyle};
        let mut s = TextRunStyle::default();
        assert_eq!(run_font_size(&s, 17.0), 17.0);
        s.font_size = Some(Tokenized::Literal(Length::Px(13.0)));
        assert_eq!(run_font_size(&s, 17.0), 13.0);
    }
}
