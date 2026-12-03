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

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use backend_macos::{MacosBackend, MacosNode};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSRange, NSString};

use crate::doc::{ChipStyle, Doc};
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
            let key = NSString::from_str("NSAttachment");
            let _: () = msg_send![&storage, beginEditing];
            for (unit, object) in doc.placed_objects() {
                let attachment = chip_attachment(&object.label, &object.style, &font, &text_color);
                let range = NSRange { location: unit, length: 1 };
                let _: () = msg_send![&storage, addAttribute: &*key, value: &*attachment, range: range];
            }
            let _: () = msg_send![&storage, endEditing];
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
