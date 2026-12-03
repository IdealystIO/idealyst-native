//! iOS: the `text_area`'s `UITextView`, with each U+FFFC carrying an
//! `NSTextAttachment` whose image is the chip — the macOS approach (see
//! `macos.rs`), drawn with UIKit's image context. A tap recognizer that
//! does not cancel the view's own touches reports a tap on a chip.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use backend_ios::{IosBackend, IosNode};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSRange, NSString};

use crate::doc::{ChipStyle, Doc};
use crate::engine::Engine;
use crate::Chips;

extern "C" {
    fn UIGraphicsBeginImageContextWithOptions(size: CGSize, opaque: bool, scale: f64);
    fn UIGraphicsGetImageFromCurrentImageContext() -> *mut AnyObject;
    fn UIGraphicsEndImageContext();
}

pub(crate) struct IosChips;

fn text_view(node: &IosNode) -> Option<Retained<AnyObject>> {
    match node {
        IosNode::TextView(tv) => unsafe { Retained::retain(&**tv as *const _ as *mut AnyObject) },
        _ => None,
    }
}

fn uicolor(c: &runtime_shared::Color) -> Retained<AnyObject> {
    let rgba = runtime_shared::color::parse_or(&c.0, runtime_shared::color::Rgba::BLACK);
    unsafe {
        msg_send_id![
            objc2::class!(UIColor),
            colorWithRed: rgba.r as f64 / 255.0,
            green: rgba.g as f64 / 255.0,
            blue: rgba.b as f64 / 255.0,
            alpha: rgba.a as f64 / 255.0
        ]
    }
}

fn chip_attachment(label: &str, style: &ChipStyle, font: &AnyObject, text_color: &AnyObject) -> Retained<AnyObject> {
    unsafe {
        let ns_label = NSString::from_str(label);
        let color: Retained<AnyObject> = match &style.color {
            Some(c) => uicolor(c),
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
        let line_h: f64 = msg_send![font, lineHeight];
        let descender: f64 = msg_send![font, descender];
        let pad = style.padding_x as f64;
        let size = CGSize { width: (text_size.width + 2.0 * pad).ceil(), height: line_h.ceil() };

        // Scale 0: the screen's.
        UIGraphicsBeginImageContextWithOptions(size, false, 0.0);
        let rect = CGRect { origin: CGPoint { x: 0.0, y: 0.0 }, size };
        if let Some(bg) = &style.background {
            let path: Retained<AnyObject> =
                msg_send_id![objc2::class!(UIBezierPath), bezierPathWithRoundedRect: rect, cornerRadius: style.radius as f64];
            let fill = uicolor(bg);
            let _: () = msg_send![&fill, setFill];
            let _: () = msg_send![&path, fill];
        }
        let at = CGPoint { x: pad, y: (size.height - text_size.height) / 2.0 };
        let _: () = msg_send![&ns_label, drawAtPoint: at, withAttributes: &*attrs];
        let image = Retained::retain(UIGraphicsGetImageFromCurrentImageContext()).expect("chip image");
        UIGraphicsEndImageContext();

        let attachment: Retained<AnyObject> = msg_send_id![objc2::class!(NSTextAttachment), new];
        let _: () = msg_send![&attachment, setImage: &*image];
        let bounds = CGRect { origin: CGPoint { x: 0.0, y: descender }, size };
        let _: () = msg_send![&attachment, setBounds: bounds];
        attachment
    }
}

impl Chips<IosBackend> for IosChips {
    fn draw(_backend: &IosBackend, node: &IosNode, doc: &Doc) {
        let Some(tv) = text_view(node) else { return };
        unsafe {
            let storage: Retained<AnyObject> = msg_send_id![&tv, textStorage];
            let font: Option<Retained<AnyObject>> = msg_send_id![&tv, font];
            let font = match font {
                Some(f) => f,
                None => msg_send_id![objc2::class!(UIFont), systemFontOfSize: 17.0f64],
            };
            let text_color: Option<Retained<AnyObject>> = msg_send_id![&tv, textColor];
            let text_color = match text_color {
                Some(c) => c,
                None => msg_send_id![objc2::class!(UIColor), labelColor],
            };
            let key = NSString::from_str("NSAttachment");
            let _: () = msg_send![&storage, beginEditing];
            for (unit, object) in doc.placed_objects() {
                let attachment = chip_attachment(&object.label, &object.style, &font, &text_color);
                let _: () = msg_send![&storage, addAttribute: &*key, value: &*attachment, range: NSRange { location: unit, length: 1 }];
            }
            let _: () = msg_send![&storage, endEditing];
            // UIKit's undo (shake, three-finger swipe, the edit menu) cannot
            // be routed to the editor's history. Its steps are display edits;
            // after a redraw they would apply to text that is gone, so the
            // redraw drops them. Steps typed since stay valid.
            let undo: Option<Retained<AnyObject>> = msg_send_id![&tv, undoManager];
            if let Some(undo) = undo {
                let _: () = msg_send![&undo, removeAllActions];
            }
        }
    }

    fn install(backend: &IosBackend, node: &IosNode, engine: Weak<Engine>) {
        let Some(tv) = text_view(node) else { return };
        let target = TapTarget::new(backend.mtm(), Rc::new(move |unit| {
            if let Some(e) = engine.upgrade() {
                e.object_pressed(unit);
            }
        }));
        unsafe {
            let recognizer: Retained<AnyObject> = msg_send_id![
                msg_send_id![objc2::class!(UITapGestureRecognizer), alloc],
                initWithTarget: &*target,
                action: objc2::sel!(tapped:)
            ];
            // The tap still reaches the text view: it places the caret.
            let _: () = msg_send![&recognizer, setCancelsTouchesInView: false];
            let _: () = msg_send![&tv, addGestureRecognizer: &*recognizer];
        }
        KEEP.with(|k| k.borrow_mut().push(target));
    }
}

thread_local! {
    /// Tap targets; a gesture recognizer does not retain its target.
    static KEEP: RefCell<Vec<Retained<TapTarget>>> = const { RefCell::new(Vec::new()) };
}

pub(crate) struct TapTargetIvars {
    on_press: Rc<dyn Fn(usize)>,
}

declare_class!(
    pub(crate) struct TapTarget;

    unsafe impl ClassType for TapTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystRichTextTapTarget";
    }

    impl DeclaredClass for TapTarget {
        type Ivars = TapTargetIvars;
    }

    unsafe impl NSObjectProtocol for TapTarget {}

    unsafe impl TapTarget {
        #[method(tapped:)]
        fn tapped(&self, recognizer: &AnyObject) {
            if let Some(unit) = unsafe { attachment_under(recognizer) } {
                (self.ivars().on_press)(unit);
            }
        }
    }
);

impl TapTarget {
    fn new(mtm: MainThreadMarker, on_press: Rc<dyn Fn(usize)>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(TapTargetIvars { on_press });
        unsafe { msg_send_id![super(this), init] }
    }
}

#[repr(C)]
#[derive(Copy, Clone)]
struct UIEdgeInsets {
    top: f64,
    left: f64,
    bottom: f64,
    right: f64,
}

unsafe impl objc2::Encode for UIEdgeInsets {
    const ENCODING: objc2::Encoding =
        objc2::Encoding::Struct("UIEdgeInsets", &[f64::ENCODING, f64::ENCODING, f64::ENCODING, f64::ENCODING]);
}

unsafe fn attachment_under(recognizer: &AnyObject) -> Option<usize> {
    let tv: Retained<AnyObject> = msg_send_id![recognizer, view];
    let point: CGPoint = msg_send![recognizer, locationInView: &*tv];
    let inset: UIEdgeInsets = msg_send![&tv, textContainerInset];
    let in_container = CGPoint { x: point.x - inset.left, y: point.y - inset.top };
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
