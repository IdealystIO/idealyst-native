//! iOS: the `text_area`'s `UITextView`, with each U+FFFC carrying an
//! `NSTextAttachment` whose image is the chip — the macOS approach (see
//! `macos.rs`), drawn with UIKit's image context. A tap recognizer that
//! does not cancel the view's own touches reports a tap on a chip.
//!
//! Markdown mode's styles are text-storage attributes, as on macOS (see
//! `macos.rs`), with UIKit's fonts and colors.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use backend_ios::{IosBackend, IosNode};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol};
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSRange, NSString};

use crate::doc::{ChipStyle, Doc};
use crate::markdown::{TextStyle, CODE_BLOCK_TINT_ALPHA, CODE_SCALE, CODE_TINT_ALPHA, HEADING_SCALE, MUTED_ALPHA, QUOTE_ALPHA};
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
            // A chip takes the view's own look too, not a heading's.
            let (font, text_color) = if doc.is_markdown() { base_look(&tv, font, text_color) } else { (font, text_color) };
            let key = NSString::from_str("NSAttachment");
            let _: () = msg_send![&storage, beginEditing];
            if doc.is_markdown() {
                apply_styles(&storage, doc, &font, &text_color);
            }
            for (unit, object) in doc.chips() {
                let attachment = chip_attachment(&object.label, &object.style, &font, &text_color);
                let _: () = msg_send![&storage, addAttribute: &*key, value: &*attachment, range: NSRange { location: unit, length: 1 }];
            }
            let _: () = msg_send![&storage, endEditing];
            if doc.is_markdown() {
                remember_look(&tv, &storage);
            }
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

    fn clipboard_html(_backend: &IosBackend) -> Option<String> {
        unsafe {
            let pb: Retained<AnyObject> = msg_send_id![objc2::class!(UIPasteboard), generalPasteboard];
            let v: Option<Retained<AnyObject>> = msg_send_id![&pb, valueForPasteboardType: &*NSString::from_str("public.html")];
            let v = v?;
            let is_string: bool = msg_send![&v, isKindOfClass: objc2::class!(NSString)];
            if is_string {
                let s: &NSString = &*(Retained::as_ptr(&v) as *const NSString);
                return Some(s.to_string());
            }
            let is_data: bool = msg_send![&v, isKindOfClass: objc2::class!(NSData)];
            if !is_data {
                return None;
            }
            // NSUTF8StringEncoding = 4.
            let s: Option<Retained<NSString>> = msg_send_id![msg_send_id![objc2::class!(NSString), alloc], initWithData: &*v, encoding: 4usize];
            s.map(|s| s.to_string())
        }
    }

    fn watch_focus(backend: &Rc<RefCell<IosBackend>>, node: &IosNode, on_focus: Rc<dyn Fn(bool)>) {
        let Some(tv) = text_view(node) else { return };
        let mtm = backend.borrow().mtm();
        let on_focus: Rc<dyn Fn(bool)> = Rc::new(move |f| {
            on_focus(f);
            backend_ios::newcore::schedule_flush();
        });
        unsafe { observe_focus(&tv, FocusTarget::new(mtm, on_focus), "UITextViewTextDidBeginEditingNotification", "UITextViewTextDidEndEditingNotification") };
    }

    fn install(backend: &IosBackend, node: &IosNode, engine: Weak<Engine>) {
        let Some(tv) = text_view(node) else { return };
        let target = TapTarget::new(backend.mtm(), Rc::new(move |unit| {
            if let Some(e) = engine.upgrade() {
                e.object_pressed(unit);
                // A native event: what the press wrote reaches the screen
                // with the backend's next flush.
                backend_ios::newcore::schedule_flush();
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
            let _: () = msg_send![&recognizer, setDelegate: &*target];
            let _: () = msg_send![&tv, addGestureRecognizer: &*recognizer];
        }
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
            Some(msg_send_id![objc2::class!(UIColor), linkColor])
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
            let tint: Retained<AnyObject> = msg_send_id![objc2::class!(UIColor), colorWithWhite: 0.5f64, alpha: alpha as f64];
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
    let f: Retained<AnyObject> = if code {
        msg_send_id![objc2::class!(UIFont), monospacedSystemFontOfSize: size, weight: 0.0f64]
    } else {
        msg_send_id![base, fontWithSize: size]
    };
    // UIFontDescriptorTraitItalic = 1, UIFontDescriptorTraitBold = 2.
    let mut traits: u32 = 0;
    if st.bold || st.heading > 0 {
        traits |= 2;
    }
    if st.italic {
        traits |= 1;
    }
    if traits == 0 {
        return f;
    }
    let descriptor: Retained<AnyObject> = msg_send_id![&f, fontDescriptor];
    let had: u32 = msg_send![&descriptor, symbolicTraits];
    let with: Option<Retained<AnyObject>> = msg_send_id![&descriptor, fontDescriptorWithSymbolicTraits: had | traits];
    match with {
        Some(d) => msg_send_id![objc2::class!(UIFont), fontWithDescriptor: &*d, size: 0.0f64],
        None => f,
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

        // As the recognizer's delegate: recognize beside the text view's own
        // taps. Without it UIKit lets one tap recognizer win, this one did,
        // and the text view's tap (which places the caret and takes focus)
        // never fired, so the editor could not be tapped into.
        #[method(gestureRecognizer:shouldRecognizeSimultaneouslyWithGestureRecognizer:)]
        fn simultaneous(&self, _a: &AnyObject, _b: &AnyObject) -> bool {
            true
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

pub(crate) struct FocusTargetIvars {
    on_focus: Rc<dyn Fn(bool)>,
}

declare_class!(
    /// Receives the text view's begin- and end-editing notifications.
    pub(crate) struct FocusTarget;

    unsafe impl ClassType for FocusTarget {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystRichTextFocusTargetIos";
    }

    impl DeclaredClass for FocusTarget {
        type Ivars = FocusTargetIvars;
    }

    unsafe impl NSObjectProtocol for FocusTarget {}

    unsafe impl FocusTarget {
        #[method(began:)]
        fn began(&self, _note: &AnyObject) {
            (self.ivars().on_focus)(true);
        }

        #[method(ended:)]
        fn ended(&self, _note: &AnyObject) {
            (self.ivars().on_focus)(false);
        }
    }
);

impl FocusTarget {
    fn new(mtm: MainThreadMarker, on_focus: Rc<dyn Fn(bool)>) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(FocusTargetIvars { on_focus });
        unsafe { msg_send_id![super(this), init] }
    }
}

/// Observe `tv`'s editing notifications `began` / `ended` with `target`,
/// kept alive with the press targets.
unsafe fn observe_focus(tv: &AnyObject, target: Retained<FocusTarget>, began: &str, ended: &str) {
    let center: Retained<AnyObject> = msg_send_id![objc2::class!(NSNotificationCenter), defaultCenter];
    let _: () = msg_send![&center, addObserver: &*target, selector: objc2::sel!(began:), name: &*NSString::from_str(began), object: tv];
    let _: () = msg_send![&center, addObserver: &*target, selector: objc2::sel!(ended:), name: &*NSString::from_str(ended), object: tv];
    FOCUS_KEEP.with(|k| k.borrow_mut().push(target));
}

thread_local! {
    /// Focus targets, alive with their editors: the notification center
    /// does not retain an observer.
    static FOCUS_KEEP: RefCell<Vec<Retained<FocusTarget>>> = const { RefCell::new(Vec::new()) };
}
