//! The `button` primitive's `NSButton`, which also draws the
//! `leading_icon` / `trailing_icon`.
//!
//! `NSButton` has one image slot, so the button draws the icons itself
//! around its title (`-drawRect:`, which AppKit runs even when the title is
//! empty) and its cell moves the title over, as web lays out its row: each icon 1em of the button's font, a
//! 0.4em gap (`css::BUTTON_CONTENT_STYLE`), leading · title · trailing,
//! centred. They take the colour the title is drawn in, and the disabled
//! text colour when the button is disabled. The title stays a plain title,
//! so the accessibility label and introspection read the label alone.
//!
//! The button is built here rather than with `+buttonWithTitle:…` so its
//! ivars are initialised; the settings applied are that constructor's.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use objc2_app_kit::{NSButton, NSButtonCell, NSView};
use objc2_foundation::{CGPoint, CGRect, CGSize, MainThreadMarker, NSAttributedString, NSString};
use runtime_shared::primitives::icon::{FillRule, IconData};

use backend_apple_core::icon_path::{parse_svg_path, PathEmitter};

/// The space between an icon and the title, in ems of the button's font.
const ICON_GAP_EM: f64 = 0.4;

#[derive(Clone, Copy, Default)]
pub(crate) struct Icons {
    leading: Option<IconData>,
    trailing: Option<IconData>,
}

impl Icons {
    fn count(&self) -> usize {
        usize::from(self.leading.is_some()) + usize::from(self.trailing.is_some())
    }
}

#[derive(Default)]
pub(crate) struct ButtonIvars {
    icons: Cell<Icons>,
}

declare_class!(
    /// `NSButton` with room in its ivars for the two icons.
    pub(crate) struct IdealystButton;

    unsafe impl ClassType for IdealystButton {
        type Super = NSButton;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystButton";
    }

    impl DeclaredClass for IdealystButton {
        type Ivars = ButtonIvars;
    }

    unsafe impl IdealystButton {
        #[method(drawRect:)]
        fn draw_rect(&self, dirty: CGRect) {
            let _: () = unsafe { msg_send![super(self), drawRect: dirty] };
            if self.ivars().icons.get().count() > 0 {
                draw_icons(self);
            }
        }
    }
);

declare_class!(
    /// Moves the title over to make room for the icons.
    pub(crate) struct IdealystButtonCell;

    unsafe impl ClassType for IdealystButtonCell {
        type Super = NSButtonCell;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystButtonCell";
    }

    impl DeclaredClass for IdealystButtonCell {}

    unsafe impl IdealystButtonCell {
        #[method(drawTitle:withFrame:inView:)]
        fn draw_title(&self, title: &NSAttributedString, frame: CGRect, view: &NSView) -> CGRect {
            let frame = match as_button(view) {
                Some(button) if button.ivars().icons.get().count() > 0 => {
                    let row = Row::of(button, title);
                    // The cell centres the title in the frame and truncates
                    // one that does not fit, so give it a little room.
                    const SLACK: f64 = 2.0;
                    CGRect {
                        origin: CGPoint { x: row.title_x - SLACK, y: frame.origin.y },
                        size: CGSize { width: row.title_w + SLACK * 2.0, height: frame.size.height },
                    }
                }
                _ => frame,
            };
            unsafe { msg_send![super(self), drawTitle: title, withFrame: frame, inView: view] }
        }
    }
);

/// A momentary push button, configured as `+[NSButton
/// buttonWithTitle:target:action:]` configures one.
pub(crate) fn new(
    mtm: MainThreadMarker,
    title: &NSString,
    target: &AnyObject,
    action: objc2::runtime::Sel,
) -> Retained<IdealystButton> {
    let this = mtm.alloc::<IdealystButton>().set_ivars(ButtonIvars::default());
    let frame = CGRect::default();
    let button: Retained<IdealystButton> =
        unsafe { msg_send_id![super(this), initWithFrame: frame] };
    unsafe {
        let empty = NSString::from_str("");
        let cell: Retained<IdealystButtonCell> = msg_send_id![
            mtm.alloc::<IdealystButtonCell>(),
            initTextCell: &*empty
        ];
        let _: () = msg_send![&button, setCell: &*cell];
        // NSButtonTypeMomentaryPushIn, NSBezelStyleRounded.
        let _: () = msg_send![&button, setButtonType: 7usize];
        let _: () = msg_send![&button, setBezelStyle: 1usize];
        let size: f64 = msg_send![class!(NSFont), systemFontSize];
        let font: Retained<AnyObject> = msg_send_id![class!(NSFont), systemFontOfSize: size];
        let _: () = msg_send![&button, setFont: &*font];
        let _: () = msg_send![&button, setTitle: title];
        let _: () = msg_send![&button, setTarget: target];
        let _: () = msg_send![&button, setAction: action];
    }
    button
}

/// Set or swap the icons on a button made by [`new`]; a no-op for any other
/// view. Returns whether it was one, so the caller can re-measure.
pub(crate) fn set_icons(
    view: &NSView,
    leading: Option<&IconData>,
    trailing: Option<&IconData>,
) -> bool {
    let Some(button) = as_button(view) else { return false };
    button.ivars().icons.set(Icons { leading: leading.copied(), trailing: trailing.copied() });
    let _: () = unsafe { msg_send![view, setNeedsDisplay: true] };
    true
}

/// The button's intrinsic size: AppKit's for the title, plus the icons and
/// their gaps.
pub(crate) fn intrinsic_size(button: &IdealystButton) -> CGSize {
    let size: CGSize = unsafe { msg_send![button, intrinsicContentSize] };
    let count = button.ivars().icons.get().count();
    if count == 0 {
        return size;
    }
    let em = em_of(button);
    CGSize {
        width: size.width + count as f64 * em * (1.0 + ICON_GAP_EM),
        height: size.height.max(em),
    }
}

fn as_button(view: &NSView) -> Option<&IdealystButton> {
    let is_ours: bool = unsafe { msg_send![view, isKindOfClass: IdealystButton::class()] };
    // SAFETY: just confirmed the dynamic class.
    is_ours.then(|| unsafe { &*(view as *const NSView as *const IdealystButton) })
}

/// The point size of the view's font, the icons' 1em.
fn em_of(view: &NSView) -> f64 {
    let font: Option<Retained<AnyObject>> = unsafe { msg_send_id![view, font] };
    match font {
        Some(font) => unsafe { msg_send![&font, pointSize] },
        None => unsafe { msg_send![class!(NSFont), systemFontSize] },
    }
}

/// Where the row `leading · title · trailing`, centred in the button, puts
/// its parts along the x axis.
struct Row {
    left: f64,
    title_x: f64,
    title_w: f64,
}

impl Row {
    fn of(button: &IdealystButton, title: &NSAttributedString) -> Row {
        let icons = button.ivars().icons.get();
        let em = em_of(button);
        let step = em * (1.0 + ICON_GAP_EM);
        let title_w: f64 = if title.length() == 0 {
            0.0
        } else {
            let size: CGSize = unsafe { msg_send![title, size] };
            size.width.ceil()
        };
        let row_w = title_w + icons.count() as f64 * step;
        let bounds: CGRect = unsafe { msg_send![button, bounds] };
        let left = bounds.origin.x + ((bounds.size.width - row_w) * 0.5).max(0.0);
        let title_x = if icons.leading.is_some() { left + step } else { left };
        Row { left, title_x, title_w }
    }
}

/// Draw the icons either side of where the cell draws the title.
fn draw_icons(button: &IdealystButton) {
    let icons = button.ivars().icons.get();
    let title: Retained<NSAttributedString> = unsafe { msg_send_id![button, attributedTitle] };
    let row = Row::of(button, &title);
    let em = em_of(button);
    let bounds: CGRect = unsafe { msg_send![button, bounds] };
    let y = bounds.origin.y + (bounds.size.height - em) * 0.5;
    let color = icon_color(&title, button);
    if let Some(icon) = icons.leading {
        draw_icon(&icon, CGPoint { x: row.left, y }, em, &color);
    }
    if let Some(icon) = icons.trailing {
        let x = row.title_x + row.title_w + em * ICON_GAP_EM;
        draw_icon(&icon, CGPoint { x, y }, em, &color);
    }
}

/// The colour the title is drawn in.
fn icon_color(title: &NSAttributedString, view: &NSView) -> Retained<AnyObject> {
    let enabled: bool = unsafe { msg_send![view, isEnabled] };
    if !enabled {
        return unsafe { msg_send_id![class!(NSColor), disabledControlTextColor] };
    }
    let from_title: Option<Retained<AnyObject>> = (title.length() > 0).then(|| unsafe {
        // `NSForegroundColorAttributeName`.
        let name = NSString::from_str("NSColor");
        msg_send_id![
            title,
            attribute: &*name,
            atIndex: 0usize,
            effectiveRange: std::ptr::null_mut::<objc2_foundation::NSRange>()
        ]
    })
    .flatten();
    from_title.unwrap_or_else(|| unsafe { msg_send_id![class!(NSColor), controlTextColor] })
}

/// Appends a parsed glyph to an `NSBezierPath`, offset to its box.
struct BezierEmitter {
    path: Retained<AnyObject>,
    origin: CGPoint,
}

impl BezierEmitter {
    fn at(&self, x: f64, y: f64) -> CGPoint {
        CGPoint { x: self.origin.x + x, y: self.origin.y + y }
    }
}

impl PathEmitter for BezierEmitter {
    fn move_to(&mut self, x: f64, y: f64) {
        let p = self.at(x, y);
        let _: () = unsafe { msg_send![&self.path, moveToPoint: p] };
    }

    fn line_to(&mut self, x: f64, y: f64) {
        let p = self.at(x, y);
        let _: () = unsafe { msg_send![&self.path, lineToPoint: p] };
    }

    fn curve_to(&mut self, c1x: f64, c1y: f64, c2x: f64, c2y: f64, x: f64, y: f64) {
        let (p, c1, c2) = (self.at(x, y), self.at(c1x, c1y), self.at(c2x, c2y));
        let _: () = unsafe {
            msg_send![&self.path, curveToPoint: p, controlPoint1: c1, controlPoint2: c2]
        };
    }

    fn close(&mut self) {
        let _: () = unsafe { msg_send![&self.path, closePath] };
    }
}

/// Paint `data` in an `em`-square box at `origin` (flipped coordinates, as
/// the button's and SVG's are), the glyph's aspect kept and centred.
fn draw_icon(data: &IconData, origin: CGPoint, em: f64, color: &AnyObject) {
    let (vw, vh) = data.view_box;
    if vw == 0 || vh == 0 {
        return;
    }
    let scale = em / f64::from(vw.max(vh));
    let origin = CGPoint {
        x: origin.x + (em - f64::from(vw) * scale) * 0.5,
        y: origin.y + (em - f64::from(vh) * scale) * 0.5,
    };
    let mut emitter = BezierEmitter {
        path: unsafe { msg_send_id![class!(NSBezierPath), bezierPath] },
        origin,
    };
    for d in data.paths {
        parse_svg_path(d, scale, scale, &mut emitter);
    }
    let path = emitter.path;
    unsafe {
        if data.filled {
            // NSWindingRuleNonZero / NSWindingRuleEvenOdd.
            let rule: usize = match data.fill_rule {
                FillRule::NonZero => 0,
                FillRule::EvenOdd => 1,
            };
            let _: () = msg_send![&path, setWindingRule: rule];
            let _: () = msg_send![color, setFill];
            let _: () = msg_send![&path, fill];
        } else {
            // Web's stroke: 2 view-box units, round caps and joins.
            let _: () = msg_send![&path, setLineWidth: 2.0 * scale];
            let _: () = msg_send![&path, setLineCapStyle: 1usize];
            let _: () = msg_send![&path, setLineJoinStyle: 1usize];
            let _: () = msg_send![color, setStroke];
            let _: () = msg_send![&path, stroke];
        }
    }
}
