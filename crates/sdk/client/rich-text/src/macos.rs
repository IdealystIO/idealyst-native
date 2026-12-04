//! macOS: the `text_area`'s `NSTextView`, with each U+FFFC carrying an
//! `NSTextAttachment` whose image is the chip.
//!
//! An attachment IS a U+FFFC with an attachment attribute to the text
//! system, so `NSTextView` already treats it as one glyph: the caret
//! steps over it, Delete removes it, a drag selects it whole. The chip is
//! drawn once into an image at the text view's font and backing scale and
//! set as the attachment's image, sitting on the baseline (its bounds start
//! at the font's descender).
//!
//! A press is found with a click recognizer on the text view that does not
//! delay the view's own mouse handling (the click still places the caret):
//! the glyph under the point, if it is an attachment, is the chip.
//!
//! Markdown mode's styles are text-storage attributes, laid over the text
//! view's own font and color on every draw: a font per run (bold, italic,
//! a heading's size, monospace for code), the link color with an
//! underline, strikethrough, a tint behind code, and quiet markup at a
//! lower alpha.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use backend_macos::{MacosBackend, MacosNode};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSRange, NSString};

use crate::doc::{ChipStyle, Doc};
use crate::markdown::{TextStyle, CODE_BLOCK_TINT_ALPHA, CODE_SCALE, CODE_TINT_ALPHA, HEADING_SCALE, MUTED_ALPHA, QUOTE_ALPHA};
use crate::engine::Engine;
use crate::Chips;

pub(crate) struct MacosChips;

/// The `NSTextView` inside a `text_area` node: container → scroll view →
/// document view.
fn text_view(node: &MacosNode) -> Option<Retained<AnyObject>> {
    let MacosNode::View(container) = node else { return None };
    unsafe {
        let subviews: Retained<AnyObject> = msg_send_id![container, subviews];
        let count: usize = msg_send![&subviews, count];
        for i in 0..count {
            let v: Retained<AnyObject> = msg_send_id![&subviews, objectAtIndex: i];
            let is_scroll: bool = msg_send![&v, isKindOfClass: objc2::class!(NSScrollView)];
            if is_scroll {
                return msg_send_id![&v, documentView];
            }
        }
    }
    None
}

fn nscolor(c: &runtime_shared::Color) -> Retained<AnyObject> {
    let rgba = runtime_shared::color::parse_or(&c.0, runtime_shared::color::Rgba::BLACK);
    unsafe {
        msg_send_id![
            objc2::class!(NSColor),
            colorWithSRGBRed: rgba.r as f64 / 255.0,
            green: rgba.g as f64 / 255.0,
            blue: rgba.b as f64 / 255.0,
            alpha: rgba.a as f64 / 255.0
        ]
    }
}

/// The chip for `label` in `font`, as an attachment sized to the line.
fn chip_attachment(label: &str, style: &ChipStyle, font: &AnyObject, text_color: &AnyObject) -> Retained<AnyObject> {
    unsafe {
        let ns_label = NSString::from_str(label);
        let color: Retained<AnyObject> = match &style.color {
            Some(c) => nscolor(c),
            None => Retained::retain(text_color as *const AnyObject as *mut AnyObject).expect("color"),
        };
        let keys = [NSString::from_str("NSFont"), NSString::from_str("NSColor")];
        let values: [&AnyObject; 2] = [font, &color];
        let attrs: Retained<AnyObject> = msg_send_id![
            objc2::class!(NSDictionary),
            dictionaryWithObjects: values.as_ptr(),
            forKeys: keys.iter().map(|k| &**k as *const NSString).collect::<Vec<_>>().as_ptr(),
            count: 2usize
        ];
        let text_size: CGSize = msg_send![&ns_label, sizeWithAttributes: &*attrs];
        let ascender: f64 = msg_send![font, ascender];
        let descender: f64 = msg_send![font, descender];
        let line_h = ascender - descender;
        let pad = style.padding_x as f64;
        let size = CGSize { width: (text_size.width + 2.0 * pad).ceil(), height: line_h.ceil() };

        let image: Retained<AnyObject> = msg_send_id![msg_send_id![objc2::class!(NSImage), alloc], initWithSize: size];
        let _: () = msg_send![&image, lockFocus];
        let rect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size };
        if let Some(bg) = &style.background {
            let path: Retained<AnyObject> = msg_send_id![
                objc2::class!(NSBezierPath),
                bezierPathWithRoundedRect: rect,
                xRadius: style.radius as f64,
                yRadius: style.radius as f64
            ];
            let fill = nscolor(bg);
            let _: () = msg_send![&fill, setFill];
            let _: () = msg_send![&path, fill];
        }
        // The image is unflipped: y counts up from the bottom, where the
        // descender sits.
        let at = CGPoint { x: pad, y: (size.height - text_size.height) / 2.0 };
        let _: () = msg_send![&ns_label, drawAtPoint: at, withAttributes: &*attrs];
        let _: () = msg_send![&image, unlockFocus];

        let attachment: Retained<AnyObject> = msg_send_id![objc2::class!(NSTextAttachment), new];
        let _: () = msg_send![&attachment, setImage: &*image];
        let bounds = CGRect { origin: CGPoint { x: 0.0, y: descender }, size };
        let _: () = msg_send![&attachment, setBounds: bounds];
        attachment
    }
}

impl Chips<MacosBackend> for MacosChips {
    fn draw(_backend: &MacosBackend, node: &MacosNode, doc: &Doc) {
        let Some(tv) = text_view(node) else { return };
        unsafe {
            let storage: Retained<AnyObject> = msg_send_id![&tv, textStorage];
            let font: Option<Retained<AnyObject>> = msg_send_id![&tv, font];
            let font = match font {
                Some(f) => f,
                None => msg_send_id![objc2::class!(NSFont), systemFontOfSize: 13.0f64],
            };
            let text_color: Option<Retained<AnyObject>> = msg_send_id![&tv, textColor];
            let text_color = match text_color {
                Some(c) => c,
                None => msg_send_id![objc2::class!(NSColor), textColor],
            };
            // A chip takes the view's own look too, not a heading's.
            let (font, text_color) = if doc.is_markdown() { base_look(&tv, font, text_color) } else { (font, text_color) };
            let key = NSString::from_str("NSAttachment");
            let _: () = msg_send![&storage, beginEditing];
            if doc.is_markdown() {
                apply_styles(&storage, doc, &font, &text_color);
            }
            for (unit, object) in doc.chips() {
                let attachment = chip_attachment(&object.label, &object.style, &font, &text_color);
                let range = NSRange { location: unit, length: 1 };
                let _: () = msg_send![&storage, addAttribute: &*key, value: &*attachment, range: range];
            }
            let _: () = msg_send![&storage, endEditing];
            if doc.is_markdown() {
                remember_look(&tv, &storage);
            }
        }
    }

    fn clipboard_html(_backend: &MacosBackend) -> Option<String> {
        unsafe {
            let pb: Retained<AnyObject> = msg_send_id![objc2::class!(NSPasteboard), generalPasteboard];
            let html: Option<Retained<NSString>> = msg_send_id![&pb, stringForType: &*NSString::from_str("public.html")];
            html.map(|h| h.to_string())
        }
    }

    fn install(backend: &MacosBackend, node: &MacosNode, engine: Weak<Engine>) {
        let Some(tv) = text_view(node) else { return };
        // Undo is the editor's (see `crate::editor_keys`); the text view's
        // own would undo display edits its redraws have invalidated, and its
        // Edit-menu item would offer them.
        unsafe {
            let _: () = msg_send![&tv, setAllowsUndo: false];
        }
        let target = PressTarget::new(backend.mtm(), Rc::new(move |unit| {
            if let Some(e) = engine.upgrade() {
                e.object_pressed(unit);
                // A native event: what the press wrote reaches the screen
                // with the backend's next flush.
                backend_macos::newcore::schedule_flush();
            }
        }));
        unsafe {
            let recognizer: Retained<AnyObject> = msg_send_id![
                msg_send_id![objc2::class!(NSClickGestureRecognizer), alloc],
                initWithTarget: &*target,
                action: objc2::sel!(clicked:)
            ];
            // The click still reaches the text view: it places the caret.
            let _: () = msg_send![&recognizer, setDelaysPrimaryMouseButtonEvents: false];
            let _: () = msg_send![&tv, addGestureRecognizer: &*recognizer];
        }
        // The recognizer holds its target weakly; the text view keeps the
        // recognizer, and the target rides along in the view's lifetime by
        // being retained here for as long as the recognizer exists.
        KEEP.with(|k| k.borrow_mut().push(target));
    }
}

/// The text view's own font and color, before Markdown mode's styling.
/// Once the text is styled, the view's `font` and `textColor` report its
/// FIRST character's (a heading's font), so they are read once and kept,
/// and read again only when the view's first character no longer carries
/// what the last draw put there (the view's style changed its font).
struct Look {
    base_font: Retained<AnyObject>,
    base_color: Retained<AnyObject>,
    drawn_font: Option<Retained<AnyObject>>,
    drawn_color: Option<Retained<AnyObject>>,
}

thread_local! {
    static LOOKS: RefCell<std::collections::HashMap<usize, Look>> = RefCell::new(std::collections::HashMap::new());
}

unsafe fn same(a: &AnyObject, b: &Option<Retained<AnyObject>>) -> bool {
    match b {
        Some(b) => msg_send![a, isEqual: &**b],
        None => false,
    }
}

/// The base font and color for `tv`, given what the view reports now.
unsafe fn base_look(tv: &AnyObject, font: Retained<AnyObject>, color: Retained<AnyObject>) -> (Retained<AnyObject>, Retained<AnyObject>) {
    let key = tv as *const AnyObject as usize;
    LOOKS.with(|l| {
        let mut l = l.borrow_mut();
        match l.get_mut(&key) {
            Some(look) => {
                if !same(&font, &look.drawn_font) {
                    look.base_font = font;
                }
                if !same(&color, &look.drawn_color) {
                    look.base_color = color;
                }
                (look.base_font.clone(), look.base_color.clone())
            }
            None => {
                l.insert(key, Look { base_font: font.clone(), base_color: color.clone(), drawn_font: None, drawn_color: None });
                (font, color)
            }
        }
    })
}

/// Note what the first character carries after a draw, for [`base_look`].
unsafe fn remember_look(tv: &AnyObject, storage: &AnyObject) {
    let len: usize = msg_send![storage, length];
    if len == 0 {
        return;
    }
    let attr = |k: &str| -> Option<Retained<AnyObject>> {
        msg_send_id![storage, attribute: &*NSString::from_str(k), atIndex: 0usize, effectiveRange: std::ptr::null_mut::<NSRange>()]
    };
    let (font, color) = (attr("NSFont"), attr("NSColor"));
    let key = tv as *const AnyObject as usize;
    LOOKS.with(|l| {
        if let Some(look) = l.borrow_mut().get_mut(&key) {
            look.drawn_font = font;
            look.drawn_color = color;
        }
    });
}

/// Markdown mode's runs as attributes, over the text view's own font and
/// color (reset first: the storage keeps a run's attributes on text that
/// has since left it).
unsafe fn apply_styles(storage: &AnyObject, doc: &Doc, font: &AnyObject, text_color: &AnyObject) {
    let len: usize = msg_send![storage, length];
    let full = NSRange { location: 0, length: len };
    let k = |s: &str| NSString::from_str(s);
    for key in ["NSStrikethrough", "NSUnderline", "NSBackgroundColor"] {
        let _: () = msg_send![storage, removeAttribute: &*k(key), range: full];
    }
    let _: () = msg_send![storage, addAttribute: &*k("NSFont"), value: font, range: full];
    let _: () = msg_send![storage, addAttribute: &*k("NSColor"), value: text_color, range: full];
    let one: Retained<AnyObject> = msg_send_id![objc2::class!(NSNumber), numberWithInteger: 1isize];
    for (r, st) in doc.runs() {
        let range = NSRange { location: r.start, length: r.end.min(len).saturating_sub(r.start) };
        if range.length == 0 {
            continue;
        }
        let f = styled_font(font, st);
        let _: () = msg_send![storage, addAttribute: &*k("NSFont"), value: &*f, range: range];
        let color: Option<Retained<AnyObject>> = if st.link {
            Some(msg_send_id![objc2::class!(NSColor), linkColor])
        } else if st.muted {
            Some(msg_send_id![text_color, colorWithAlphaComponent: MUTED_ALPHA as f64])
        } else if st.quote {
            Some(msg_send_id![text_color, colorWithAlphaComponent: QUOTE_ALPHA as f64])
        } else {
            None
        };
        if let Some(c) = color {
            let _: () = msg_send![storage, addAttribute: &*k("NSColor"), value: &*c, range: range];
        }
        if st.link {
            let _: () = msg_send![storage, addAttribute: &*k("NSUnderline"), value: &*one, range: range];
        }
        if st.strike {
            let _: () = msg_send![storage, addAttribute: &*k("NSStrikethrough"), value: &*one, range: range];
        }
        if st.code || st.code_block {
            let alpha = if st.code { CODE_TINT_ALPHA } else { CODE_BLOCK_TINT_ALPHA };
            let tint: Retained<AnyObject> = msg_send_id![objc2::class!(NSColor), colorWithWhite: 0.5f64, alpha: alpha as f64];
            let _: () = msg_send![storage, addAttribute: &*k("NSBackgroundColor"), value: &*tint, range: range];
        }
    }
}

/// `base` as a run of `st` draws it: its size (a heading's, code's), the
/// system monospace for code, bold and italic traits.
unsafe fn styled_font(base: &AnyObject, st: &TextStyle) -> Retained<AnyObject> {
    let size: f64 = msg_send![base, pointSize];
    let code = st.code || st.code_block;
    let scale = if st.heading > 0 {
        HEADING_SCALE.get(st.heading as usize - 1).copied().unwrap_or(1.0)
    } else if code {
        CODE_SCALE
    } else {
        1.0
    };
    let size = size * scale as f64;
    let mut f: Retained<AnyObject> = if code {
        msg_send_id![objc2::class!(NSFont), monospacedSystemFontOfSize: size, weight: 0.0f64]
    } else {
        let descriptor: Retained<AnyObject> = msg_send_id![base, fontDescriptor];
        let sized: Option<Retained<AnyObject>> = msg_send_id![objc2::class!(NSFont), fontWithDescriptor: &*descriptor, size: size];
        sized.unwrap_or_else(|| Retained::retain(base as *const AnyObject as *mut AnyObject).expect("font"))
    };
    let manager: Retained<AnyObject> = msg_send_id![objc2::class!(NSFontManager), sharedFontManager];
    // NSBoldFontMask = 2, NSItalicFontMask = 1.
    if st.bold || st.heading > 0 {
        f = msg_send_id![&manager, convertFont: &*f, toHaveTrait: 2usize];
    }
    if st.italic {
        f = msg_send_id![&manager, convertFont: &*f, toHaveTrait: 1usize];
    }
    f
}

thread_local! {
    /// Press targets, alive with the editors that use them. NSGestureRecognizer
    /// does not retain its target.
    static KEEP: RefCell<Vec<Retained<PressTarget>>> = const { RefCell::new(Vec::new()) };
}

pub(crate) struct PressTargetIvars {
    on_press: Rc<dyn Fn(usize)>,
}

declare_class!(
    pub(crate) struct PressTarget;

    unsafe impl ClassType for PressTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystRichTextPressTarget";
    }

    impl DeclaredClass for PressTarget {
        type Ivars = PressTargetIvars;
    }

    unsafe impl NSObjectProtocol for PressTarget {}

    unsafe impl PressTarget {
        #[method(clicked:)]
        fn clicked(&self, recognizer: &AnyObject) {
            if let Some(unit) = unsafe { attachment_under(recognizer) } {
                (self.ivars().on_press)(unit);
            }
        }
    }
);

impl PressTarget {
    fn new(mtm: MainThreadMarker, on_press: Rc<dyn Fn(usize)>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(PressTargetIvars { on_press });
        unsafe { msg_send_id![super(this), init] }
    }
}

/// The character index of the attachment under the recognizer's point.
unsafe fn attachment_under(recognizer: &AnyObject) -> Option<usize> {
    let tv: Retained<AnyObject> = msg_send_id![recognizer, view];
    let point: CGPoint = msg_send![recognizer, locationInView: &*tv];
    let origin: CGPoint = msg_send![&tv, textContainerOrigin];
    let in_container = CGPoint { x: point.x - origin.x, y: point.y - origin.y };
    let layout: Retained<AnyObject> = msg_send_id![&tv, layoutManager];
    let container: Retained<AnyObject> = msg_send_id![&tv, textContainer];
    let glyph: usize = msg_send![
        &layout,
        glyphIndexForPoint: in_container,
        inTextContainer: &*container,
        fractionOfDistanceThroughGlyph: std::ptr::null_mut::<f64>()
    ];
    let rect: CGRect = msg_send![
        &layout,
        boundingRectForGlyphRange: NSRange { location: glyph, length: 1 },
        inTextContainer: &*container
    ];
    let inside = in_container.x >= rect.origin.x
        && in_container.x <= rect.origin.x + rect.size.width
        && in_container.y >= rect.origin.y
        && in_container.y <= rect.origin.y + rect.size.height;
    if !inside {
        return None;
    }
    let index: usize = msg_send![&layout, characterIndexForGlyphAtIndex: glyph];
    let storage: Retained<AnyObject> = msg_send_id![&tv, textStorage];
    let len: usize = msg_send![&storage, length];
    if index >= len {
        return None;
    }
    let string: Retained<NSString> = msg_send_id![&storage, string];
    let ch: u16 = msg_send![&string, characterAtIndex: index];
    (ch == 0xFFFC).then_some(index)
}

