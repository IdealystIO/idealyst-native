//! `IdealystLabel` — a `UILabel` subclass that honors per-side
//! text insets.
//!
//! The framework's `StyleRules.padding_*` fields are applied by
//! Taffy as the node's padding rect, which insets a container's
//! children inside its bounds. UILabel has no children — its drawn
//! glyphs are intrinsic to the view — so Taffy padding on a `text(...)`
//! node grows the label's outer frame but does nothing to push the
//! glyphs in: by default `UILabel.drawText(in:)` paints at
//! `bounds.origin`, ignoring any margins.
//!
//! Result before this subclass: a `text(style = NavLink)` with
//! `padding_horizontal: 12` rendered text flush against the parent's
//! content edge — the 12 pt was added to the label's outer width but
//! the glyphs sat at x = 0.
//!
//! `IdealystLabel` exposes a `text_insets: UIEdgeInsets` ivar. The
//! iOS backend's `apply_style` writes Taffy padding values into it,
//! and the overridden `drawText(in:)` / `intrinsicContentSize` /
//! `sizeThatFits:` honor the insets so the glyphs land in the
//! content area and the measure_fn reports a size that includes the
//! padded chrome.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use objc2::encode::{Encode, Encoding};
use objc2::rc::Retained;
use objc2::{declare_class, msg_send, msg_send_id, mutability, ClassType, DeclaredClass};
use backend_apple_core::word_overflow;
use objc2_foundation::{CGFloat, CGPoint, CGRect, CGSize, MainThreadMarker, NSAttributedString, NSObject, NSString};
use objc2_ui_kit::{UIColor, UILabel, UITextField, UITextView, UIView};

/// Per-side text inset, in points. Layout matches `UIEdgeInsets`
/// (top, left, bottom, right) so the same struct can be sent over
/// the obj-c boundary via `setTextInsets:` and stored on the label
/// without per-field marshalling.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(crate) struct TextInsets {
    pub top: CGFloat,
    pub left: CGFloat,
    pub bottom: CGFloat,
    pub right: CGFloat,
}

unsafe impl Encode for TextInsets {
    const ENCODING: Encoding = Encoding::Struct(
        "UIEdgeInsets",
        &[CGFloat::ENCODING, CGFloat::ENCODING, CGFloat::ENCODING, CGFloat::ENCODING],
    );
}

pub(crate) struct LabelIvars {
    insets: Cell<TextInsets>,
    /// The text's widest unbreakable run in points
    /// (`backend_apple_core::word_overflow`), `None` until measured after
    /// the text, its font or its line limit changes.
    widest_run: Cell<Option<CGFloat>>,
    /// The box layout last gave the label (`setBounds:` / `setCenter:`),
    /// before [`IdealystLabel::place`] widens it for a word that overflows.
    box_bounds: Cell<CGRect>,
    box_center: Cell<CGPoint>,
    /// Layout has placed the label at least once: before that there is no
    /// box to widen.
    placed: Cell<bool>,
    /// The label's link runs and what activates them.
    links: RefCell<LabelLinks>,
}

/// A label's link runs (`TextRun::link`) and what activates them.
#[derive(Default)]
struct LabelLinks {
    /// The runs the label shows, kept to map a character to its run.
    runs: Vec<runtime_shared::TextRun>,
    /// `TextOps::set_text_link_handler`'s callback. `None` leaves the label
    /// out of touch handling entirely.
    handler: Option<Rc<dyn Fn(&str)>>,
    /// The link a touch went down on, until it ends.
    pressed: Option<String>,
}

declare_class!(
    pub(crate) struct IdealystLabel;

    unsafe impl ClassType for IdealystLabel {
        type Super = UILabel;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystLabel";
    }

    impl DeclaredClass for IdealystLabel {
        type Ivars = LabelIvars;
    }

    unsafe impl IdealystLabel {
        /// `drawText(in:)` is the entry point UILabel uses to paint
        /// glyphs into a rect inside its bounds. Insetting the rect
        /// before forwarding to super is the canonical way to add
        /// padding to a UILabel — no need to override `drawRect:` or
        /// touch the text-layout pipeline.
        ///
        /// Super centres the text vertically in the rect it is handed, so
        /// the rect is also cut to the text's own height at the top of the
        /// content area: a label taller than its text draws from its top,
        /// as web does (`label_rect_policy`).
        #[method(drawTextInRect:)]
        fn draw_text_in_rect(&self, rect: CGRect) {
            let insets = self.ivars().insets.get();
            let content = crate::label_rect_policy::Rect {
                x: rect.origin.x + insets.left,
                y: rect.origin.y + insets.top,
                width: (rect.size.width - insets.left - insets.right).max(0.0),
                height: (rect.size.height - insets.top - insets.bottom).max(0.0),
            };
            let content_rect = CGRect {
                origin: CGPoint { x: content.x, y: content.y },
                size: CGSize { width: content.width, height: content.height },
            };
            let lines: isize = unsafe { msg_send![self, numberOfLines] };
            let text: CGRect = unsafe {
                msg_send![super(self), textRectForBounds: content_rect, limitedToNumberOfLines: lines]
            };
            let drawn = crate::label_rect_policy::top_aligned_text_rect(content, text.size.height);
            let drawn_rect = CGRect {
                origin: CGPoint { x: drawn.x, y: drawn.y },
                size: CGSize { width: drawn.width, height: drawn.height },
            };
            let _: () = unsafe { msg_send![super(self), drawTextInRect: drawn_rect] };
        }

        /// `sizeThatFits:` is what Taffy's `measure_fn` calls during
        /// layout to discover the label's natural size given a
        /// container width. Account for the insets so the resolver
        /// reserves room for the padding chrome alongside the
        /// glyphs — otherwise text would wrap as if the padding
        /// didn't exist, then get clipped when drawn into the inset
        /// rect.
        ///
        /// A word wider than the width offered keeps its line: the text is
        /// fitted at least as wide as its widest word, and that width is
        /// what the label reports, past the space it was offered (see
        /// [`IdealystLabel::place`]).
        #[method(sizeThatFits:)]
        fn size_that_fits(&self, size: CGSize) -> CGSize {
            let insets = self.ivars().insets.get();
            let widest = self.widest_run_if_wrapping();
            let avail = CGSize {
                width: word_overflow::layout_width((size.width - insets.left - insets.right).max(0.0), widest, false),
                height: (size.height - insets.top - insets.bottom).max(0.0),
            };
            let inner: CGSize = unsafe { msg_send![super(self), sizeThatFits: avail] };
            CGSize {
                width: inner.width.max(widest) + insets.left + insets.right,
                height: inner.height + insets.top + insets.bottom,
            }
        }

        /// Layout's box for the label. The label keeps it, and is drawn
        /// wider when a word overflows it ([`IdealystLabel::place`]).
        #[method(setBounds:)]
        fn set_bounds(&self, bounds: CGRect) {
            self.ivars().box_bounds.set(bounds);
            self.ivars().placed.set(true);
            self.place();
        }

        #[method(setCenter:)]
        fn set_center(&self, center: CGPoint) {
            self.ivars().box_center.set(center);
            self.ivars().placed.set(true);
            self.place();
        }

        #[method(setText:)]
        fn set_text(&self, text: *mut NSObject) {
            let _: () = unsafe { msg_send![super(self), setText: text] };
            self.text_changed();
        }

        #[method(setAttributedText:)]
        fn set_attributed_text(&self, text: *mut NSObject) {
            let _: () = unsafe { msg_send![super(self), setAttributedText: text] };
            self.text_changed();
        }

        #[method(setFont:)]
        fn set_font(&self, font: *mut NSObject) {
            let _: () = unsafe { msg_send![super(self), setFont: font] };
            self.text_changed();
        }

        #[method(setNumberOfLines:)]
        fn set_number_of_lines(&self, lines: isize) {
            let _: () = unsafe { msg_send![super(self), setNumberOfLines: lines] };
            self.text_changed();
        }

        /// `intrinsicContentSize` is the autolayout entry point for
        /// the same question `sizeThatFits:` answers — UIKit reads
        /// it when no width has been pinned. Adding the insets here
        /// keeps the label honest in both routes.
        #[method(intrinsicContentSize)]
        fn intrinsic_content_size(&self) -> CGSize {
            let insets = self.ivars().insets.get();
            let inner: CGSize = unsafe { msg_send![super(self), intrinsicContentSize] };
            CGSize {
                width: inner.width + insets.left + insets.right,
                height: inner.height + insets.top + insets.bottom,
            }
        }

        /// Obj-c-exposed setter for the inset ivar. Lets
        /// `backend-ios-core::style::apply_text_insets_if_label`
        /// write the values via a plain `msg_send![view,
        /// setTextInsets: insets]` without needing a Rust-level dep
        /// on this crate.
        #[method(setTextInsets:)]
        fn set_text_insets_objc(&self, insets: TextInsets) {
            self.ivars().insets.set(insets);
            let _: () = unsafe { msg_send![self, setNeedsDisplay] };
            let _: () = unsafe { msg_send![self, invalidateIntrinsicContentSize] };
        }

        /// A label with links takes touches only over a link run, so a tap
        /// anywhere else still reaches what is behind it (a row, a
        /// scroll view), as on web.
        #[method(pointInside:withEvent:)]
        fn point_inside(&self, point: CGPoint, _event: *mut NSObject) -> bool {
            self.ivars().links.borrow().handler.is_some() && self.link_at(point).is_some()
        }

        // A link activates when the touch ends on the link it began on,
        // as a click on an `<a>` does; a drag off it or a scroll that
        // takes the touch cancels it.
        #[method(touchesBegan:withEvent:)]
        fn touches_began(&self, touches: *mut NSObject, _event: *mut NSObject) {
            let at = self.touch_point(touches);
            let link = at.and_then(|p| self.link_at(p));
            self.ivars().links.borrow_mut().pressed = link;
        }

        #[method(touchesEnded:withEvent:)]
        fn touches_ended(&self, touches: *mut NSObject, _event: *mut NSObject) {
            let at = self.touch_point(touches);
            let (pressed, handler) = {
                let mut links = self.ivars().links.borrow_mut();
                (links.pressed.take(), links.handler.clone())
            };
            if let (Some(pressed), Some(handler), Some(at)) = (pressed, handler, at) {
                if self.link_at(at).as_deref() == Some(pressed.as_str()) {
                    handler(&pressed);
                }
            }
        }

        #[method(touchesCancelled:withEvent:)]
        fn touches_cancelled(&self, _touches: *mut NSObject, _event: *mut NSObject) {
            self.ivars().links.borrow_mut().pressed = None;
        }

        /// With links, the label is a container: its whole text as one
        /// static-text element, then one link element per link run (per
        /// line it wraps onto) that VoiceOver can activate.
        // Single tail expressions (no early `return`): `declare_class!`
        // wraps each body, so a `return` would leave the wrapper's type.
        #[method(isAccessibilityElement)]
        fn is_accessibility_element(&self) -> bool {
            let own: bool = unsafe { msg_send![super(self), isAccessibilityElement] };
            own && !self.has_live_links()
        }

        #[method_id(accessibilityElements)]
        fn accessibility_elements(&self) -> Option<Retained<objc2_foundation::NSArray<NSObject>>> {
            let handler = self.ivars().links.borrow().handler.clone();
            match handler.filter(|_| self.has_link_runs()) {
                Some(handler) => Some(self.link_accessibility_elements(handler)),
                None => unsafe { msg_send_id![super(self), accessibilityElements] },
            }
        }
    }
);

impl IdealystLabel {
    /// The label has a link handler and its runs have a link.
    fn has_live_links(&self) -> bool {
        self.ivars().links.borrow().handler.is_some() && self.has_link_runs()
    }

    fn link_accessibility_elements(&self, handler: Rc<dyn Fn(&str)>) -> Retained<objc2_foundation::NSArray<NSObject>> {
            let mut items: Vec<Retained<NSObject>> = Vec::new();
            let text: Option<Retained<NSString>> = unsafe { msg_send_id![self, text] };
            let bounds: CGRect = unsafe { msg_send![self, bounds] };
            items.push(Retained::into_super(LinkElement::new(
                self,
                None,
                text.map(|t| t.to_string()).unwrap_or_default(),
                bounds,
                handler.clone(),
            )));
            for (target, words, rect) in self.link_rects() {
                items.push(Retained::into_super(LinkElement::new(self, Some(target), words, rect, handler.clone())));
            }
            objc2_foundation::NSArray::from_vec(items)
    }
}

declare_class!(
    /// One accessibility element of a label with links: its whole text
    /// (`target: None`, static text) or one link run (the link trait, and
    /// `accessibilityActivate` opens it). UIKit takes any object answering
    /// the `UIAccessibility` methods in `accessibilityElements`.
    pub(crate) struct LinkElement;

    unsafe impl ClassType for LinkElement {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystLinkElement";
    }

    impl DeclaredClass for LinkElement {
        type Ivars = LinkElementIvars;
    }

    unsafe impl LinkElement {
        #[method(isAccessibilityElement)]
        fn is_accessibility_element(&self) -> bool {
            true
        }

        #[method_id(accessibilityLabel)]
        fn accessibility_label(&self) -> Retained<NSString> {
            NSString::from_str(&self.ivars().words)
        }

        /// `UIAccessibilityTraitLink` for a link, `StaticText` for the text.
        #[method(accessibilityTraits)]
        fn accessibility_traits(&self) -> u64 {
            const LINK: u64 = 1 << 1;
            const STATIC_TEXT: u64 = 1 << 6;
            if self.ivars().target.is_some() { LINK } else { STATIC_TEXT }
        }

        #[method_id(accessibilityContainer)]
        fn accessibility_container(&self) -> Option<Retained<UIView>> {
            self.ivars().label.load().map(|l| Retained::into_super(Retained::into_super(l)))
        }

        /// The element's rect on screen, from its rect in the label.
        #[method(accessibilityFrame)]
        fn accessibility_frame(&self) -> CGRect {
            let Some(label) = self.ivars().label.load() else { return CGRect::ZERO };
            unsafe {
                let window: Option<Retained<NSObject>> = msg_send_id![&*label, window];
                match window {
                    Some(w) => {
                        let screen: Retained<NSObject> = msg_send_id![&*w, screen];
                        let space: Retained<NSObject> = msg_send_id![&*screen, coordinateSpace];
                        msg_send![&*label, convertRect: self.ivars().rect, toCoordinateSpace: &*space]
                    }
                    None => self.ivars().rect,
                }
            }
        }

        #[method(accessibilityActivate)]
        fn accessibility_activate(&self) -> bool {
            match &self.ivars().target {
                Some(target) => {
                    (self.ivars().handler)(target);
                    true
                }
                None => false,
            }
        }
    }
);

pub(crate) struct LinkElementIvars {
    label: objc2::rc::Weak<IdealystLabel>,
    target: Option<String>,
    words: String,
    rect: CGRect,
    handler: Rc<dyn Fn(&str)>,
}

impl LinkElement {
    fn new(label: &IdealystLabel, target: Option<String>, words: String, rect: CGRect, handler: Rc<dyn Fn(&str)>) -> Retained<Self> {
        let mtm = MainThreadMarker::from(label);
        let this = mtm.alloc::<Self>().set_ivars(LinkElementIvars {
            label: objc2::rc::Weak::from(label),
            target,
            words,
            rect,
            handler,
        });
        unsafe { msg_send_id![super(this), init] }
    }
}

impl IdealystLabel {
    /// `label` as an `IdealystLabel`, when it is one.
    fn ours(label: &UIView) -> Option<&Self> {
        let ours: bool = unsafe { msg_send![label, isKindOfClass: Self::class()] };
        // SAFETY: checked above.
        ours.then(|| unsafe { &*(label as *const UIView as *const Self) })
    }

    /// Record the runs a styled label shows, so a point can be mapped to
    /// its link run. Called on every realization of the runs.
    /// A selectable text ([`IdealystSelectableText`]) keeps them the same way.
    pub(crate) fn set_link_runs(label: &UIView, runs: &[runtime_shared::TextRun]) {
        if let Some(this) = Self::ours(label) {
            this.ivars().links.borrow_mut().runs = runs.to_vec();
        } else if let Some(text) = IdealystSelectableText::ours(label) {
            text.ivars().links.borrow_mut().runs = runs.to_vec();
        }
    }

    /// `TextOps::set_text_link_handler`: from now on the label takes
    /// touches over its link runs and calls `handler` with a run's target.
    /// A selectable text takes a tap on a link instead
    /// ([`IdealystSelectableText::set_link_handler`]).
    pub(crate) fn set_link_handler(label: &UIView, handler: Rc<dyn Fn(&str)>) {
        if let Some(text) = IdealystSelectableText::ours(label) {
            text.set_link_handler(handler);
            return;
        }
        if let Some(this) = Self::ours(label) {
            this.ivars().links.borrow_mut().handler = Some(handler);
            // A `UILabel` ignores touches by default; `pointInside:` keeps
            // it to the link runs.
            let _: () = unsafe { msg_send![this, setUserInteractionEnabled: true] };
        }
    }

    fn has_link_runs(&self) -> bool {
        runtime_shared::styled_text::has_links(&self.ivars().links.borrow().runs)
    }

    fn touch_point(&self, touches: *mut NSObject) -> Option<CGPoint> {
        if touches.is_null() {
            return None;
        }
        unsafe {
            let touch: Option<Retained<NSObject>> = msg_send_id![touches, anyObject];
            let touch = touch?;
            Some(msg_send![&*touch, locationInView: self])
        }
    }

    /// Where the label draws its text: the content area inside the insets,
    /// cut to the text's height at the top (the `drawTextInRect:` rule).
    fn drawn_text_rect(&self) -> CGRect {
        let bounds: CGRect = unsafe { msg_send![self, bounds] };
        let insets = self.ivars().insets.get();
        let content = crate::label_rect_policy::Rect {
            x: bounds.origin.x + insets.left,
            y: bounds.origin.y + insets.top,
            width: (bounds.size.width - insets.left - insets.right).max(0.0),
            height: (bounds.size.height - insets.top - insets.bottom).max(0.0),
        };
        let content_rect = CGRect {
            origin: CGPoint { x: content.x, y: content.y },
            size: CGSize { width: content.width, height: content.height },
        };
        let lines: isize = unsafe { msg_send![self, numberOfLines] };
        let text: CGRect =
            unsafe { msg_send![super(self), textRectForBounds: content_rect, limitedToNumberOfLines: lines] };
        let drawn = crate::label_rect_policy::top_aligned_text_rect(content, text.size.height);
        CGRect { origin: CGPoint { x: drawn.x, y: drawn.y }, size: CGSize { width: drawn.width, height: drawn.height } }
    }

    /// The label's text laid out as UILabel draws it (no line-fragment
    /// padding), with the rect it is drawn in.
    fn text_layout(&self) -> Option<(backend_apple_core::text_links::TextLayout, CGRect)> {
        let text: Option<Retained<NSAttributedString>> = unsafe { msg_send_id![self, attributedText] };
        let text = text?;
        let rect = self.drawn_text_rect();
        let lines: isize = unsafe { msg_send![self, numberOfLines] };
        let layout = backend_apple_core::text_links::TextLayout::new(&text, rect.size.width, 0.0, lines.max(0) as usize)?;
        Some((layout, rect))
    }

    /// The link target of the run under `point` (label coordinates).
    fn link_at(&self, point: CGPoint) -> Option<String> {
        if !self.has_link_runs() {
            return None;
        }
        let (layout, rect) = self.text_layout()?;
        let index = layout.char_at(CGPoint { x: point.x - rect.origin.x, y: point.y - rect.origin.y })?;
        let links = self.ivars().links.borrow();
        runtime_shared::styled_text::link_at_utf16(&links.runs, index).map(str::to_string)
    }

    /// Each link run's target, words and rects (label coordinates, one per
    /// line it wraps onto).
    fn link_rects(&self) -> Vec<(String, String, CGRect)> {
        let links = self.ivars().links.borrow();
        let ranges = runtime_shared::styled_text::link_ranges_utf16(&links.runs);
        if ranges.is_empty() {
            return Vec::new();
        }
        let Some((layout, rect)) = self.text_layout() else { return Vec::new() };
        let mut out = Vec::new();
        for (start, end, target) in ranges {
            let words: String =
                links.runs.iter().find(|r| r.link.as_deref() == Some(target)).map(|r| r.text.clone()).unwrap_or_default();
            for r in layout.rects_for(start, end) {
                out.push((
                    target.to_string(),
                    words.clone(),
                    CGRect { origin: CGPoint { x: rect.origin.x + r.origin.x, y: rect.origin.y + r.origin.y }, size: r.size },
                ));
            }
        }
        out
    }
}

impl IdealystLabel {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(LabelIvars {
            insets: Cell::new(TextInsets::default()),
            widest_run: Cell::new(None),
            box_bounds: Cell::new(CGRect::ZERO),
            box_center: Cell::new(CGPoint::ZERO),
            placed: Cell::new(false),
            links: RefCell::new(LabelLinks::default()),
        });
        let label: Retained<Self> = unsafe { msg_send_id![super(this), init] };
        // Break lines as the web, Android and a `UITextView` do. A
        // `UILabel`'s default `lineBreakStrategy` (`.standard`) pushes a
        // word down to keep a lone word off the last line, which no other
        // backend does: the same paragraph wrapped differently on iOS, and
        // a `code_editor` (a styled text drawn under an editable text area)
        // broke a line a word earlier than the area, leaving the caret a
        // word off after the wrap.
        let _: () = unsafe { msg_send![&label, setLineBreakStrategy: 0usize] };
        label
    }

    /// The widest unbreakable run of the text, or 0 for a label with a
    /// line limit: that one truncates in its box, as web clips it.
    fn widest_run_if_wrapping(&self) -> CGFloat {
        let lines: isize = unsafe { msg_send![self, numberOfLines] };
        if lines != 0 {
            return 0.0;
        }
        if let Some(w) = self.ivars().widest_run.get() {
            return w;
        }
        let text: Option<Retained<NSAttributedString>> = unsafe { msg_send_id![self, attributedText] };
        let w = text.map_or(0.0, |t| word_overflow::widest_unbreakable_width(&t));
        self.ivars().widest_run.set(Some(w));
        w
    }

    fn text_changed(&self) {
        self.ivars().widest_run.set(None);
        if self.ivars().placed.get() {
            self.place();
        }
    }

    /// Set the label's real bounds and center from layout's box: the box
    /// itself, or, when a word is wider than the box's content width, the
    /// box widened to that word at its end edge (right, or left in a
    /// right-to-left layout), the rest of the box where layout put it. The
    /// word draws whole and overflows, as on web.
    ///
    /// Not drawn past the bounds instead: a `UILabel` paints into a backing
    /// store the size of its bounds, so text outside them is cut. A
    /// background on such a label covers the widened box, where web's
    /// covers the box alone.
    fn place(&self) {
        let ivars = self.ivars();
        let mut bounds = ivars.box_bounds.get();
        let mut center = ivars.box_center.get();
        let insets = ivars.insets.get();
        let content = (bounds.size.width - insets.left - insets.right).max(0.0);
        let extra = (word_overflow::layout_width(content, self.widest_run_if_wrapping(), false) - content).max(0.0);
        if extra > 0.0 {
            bounds.size.width += extra;
            let direction: isize = unsafe { msg_send![self, effectiveUserInterfaceLayoutDirection] };
            let end = if direction == 1 { -1.0 } else { 1.0 };
            center.x += end * extra / 2.0;
        }
        unsafe {
            let _: () = msg_send![super(self), setBounds: bounds];
            let _: () = msg_send![super(self), setCenter: center];
        }
    }
}

// =========================================================================
// IdealystTextField — a `UITextField` subclass that (1) insets its text by the
// author's `padding_*` and (2) drives `StateBits::FOCUSED` from first-responder
// changes, so the macOS/web focus ring + padded input render on iOS too.
//
// A plain UITextField paints its text flush to the border — author padding only
// grew the outer frame (same problem `IdealystLabel` solves for glyphs) — and
// offers no focus hook the framework's event-driven state path can use.
// Overriding the text-rect methods adds the inset; overriding
// become/resignFirstResponder fires focus. The iOS analogue of macOS's
// `VCenterTextFieldCell`. It reuses `TextInsets` + the `setTextInsets:`
// selector so the SAME `apply_text_insets_if_label` path feeds both classes.
// =========================================================================

pub(crate) struct TextFieldIvars {
    insets: Cell<TextInsets>,
    /// The framework's `FOCUSED` state driver (`StyleOps::attach_states`).
    focus_setter: RefCell<Option<Rc<dyn Fn(bool)>>>,
    /// The `text_input`'s focus notifier
    /// (`TextInputOps::set_text_input_focus_handler`): the author's
    /// `on_focus`, and the robot's `focused` — the field a window-level
    /// robot key lands in. A separate slot from `focus_setter`: a field
    /// can have either without the other.
    focus_handler: RefCell<Option<Rc<dyn Fn(bool)>>>,
    /// The placeholder text and its ink, kept together: UIKit's plain
    /// `placeholder` setter drops a colored `attributedPlaceholder`, so a
    /// text change must rebuild it with the ink (`apply_placeholder`).
    placeholder: RefCell<Option<String>>,
    placeholder_color: RefCell<Option<Retained<UIColor>>>,
    /// The field's `on_paste` (`set_paste_handler`, `imp::paste`).
    paste_handler: RefCell<Option<runtime_shared::PasteHandler>>,
}

declare_class!(
    pub(crate) struct IdealystTextField;

    unsafe impl ClassType for IdealystTextField {
        type Super = UITextField;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystTextField";
    }

    impl DeclaredClass for IdealystTextField {
        type Ivars = TextFieldIvars;
    }

    unsafe impl IdealystTextField {
        /// Rect for the resting text. Inset the default by the author padding.
        #[method(textRectForBounds:)]
        fn text_rect_for_bounds(&self, bounds: CGRect) -> CGRect {
            let base: CGRect = unsafe { msg_send![super(self), textRectForBounds: bounds] };
            self.inset_rect(base)
        }

        /// Rect while editing (caret + live text). Same inset so the text
        /// doesn't shift left when the field gains focus.
        #[method(editingRectForBounds:)]
        fn editing_rect_for_bounds(&self, bounds: CGRect) -> CGRect {
            let base: CGRect = unsafe { msg_send![super(self), editingRectForBounds: bounds] };
            self.inset_rect(base)
        }

        /// Rect for the placeholder — must match the text rect. We inset
        /// super's *text* rect, NOT super's placeholder rect: UITextField's
        /// default `placeholderRectForBounds:` internally calls
        /// `textRectForBounds:` (our override, already inset), so insetting the
        /// super placeholder rect would double the padding and shove the
        /// placeholder right. Deriving from super's textRect gives a single,
        /// matching inset.
        #[method(placeholderRectForBounds:)]
        fn placeholder_rect_for_bounds(&self, bounds: CGRect) -> CGRect {
            let base: CGRect = unsafe { msg_send![super(self), textRectForBounds: bounds] };
            self.inset_rect(base)
        }

        /// Attach hook of the attach-safe `focus()`: a field focused before
        /// it had a window becomes first responder once it gets one
        /// (`pending_focus`).
        #[method(didMoveToWindow)]
        fn did_move_to_window(&self) {
            let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
            crate::imp::pending_focus::view_moved_to_window(self);
        }

        /// Focus gained → flip FOCUSED on (the focus ring).
        #[method(becomeFirstResponder)]
        fn become_first_responder(&self) -> bool {
            let became: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if became {
                self.fire_focus(true);
            }
            became
        }

        /// Focus lost → flip FOCUSED off. Only a field that HELD focus
        /// reports the loss: `blur()` resigns unconditionally, and an
        /// unfocused field's `on_focus(false)` would be a blur that never
        /// happened (the web fires no `blur` for one).
        #[method(resignFirstResponder)]
        fn resign_first_responder(&self) -> bool {
            let held: bool = unsafe { msg_send![self, isFirstResponder] };
            let resigned: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if held && resigned {
                self.fire_focus(false);
                // Focus left for nowhere with an overlay open: keep a
                // responder for its Escape (`keyboard::claim_key_focus`).
                crate::imp::keyboard::claim_key_focus_soon();
            }
            resigned
        }

        /// A hardware Escape while the field has focus closes the topmost
        /// overlay (`keyboard::escape_key_commands`).
        #[method_id(keyCommands)]
        fn key_commands(&self) -> Option<Retained<NSObject>> {
            crate::imp::keyboard::escape_key_commands(unsafe { msg_send_id![super(self), keyCommands] })
        }

        #[method(idealystEscapeDismiss:)]
        fn escape_dismiss(&self, _command: *mut NSObject) {
            crate::imp::ffi_guard::guard_ffi("IdealystTextField::escapeDismiss", || {
                crate::imp::keyboard::escape_dismiss();
            });
        }

        /// A hardware keyboard's press, before UIKit types it — see
        /// [`field_presses_began`].
        #[method(pressesBegan:withEvent:)]
        fn presses_began(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystTextField::pressesBegan", || unsafe {
                field_presses_began(self, presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesBegan: &*set, withEvent: event] };
            }
        }

        #[method(pressesEnded:withEvent:)]
        fn presses_ended(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystTextField::pressesEnded", || unsafe {
                field_presses_ended(self, presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesEnded: &*set, withEvent: event] };
            }
        }

        #[method(pressesCancelled:withEvent:)]
        fn presses_cancelled(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystTextField::pressesCancelled", || unsafe {
                field_presses_ended(self, presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesCancelled: &*set, withEvent: event] };
            }
        }

        /// Paste is offered for an image or file too when the field has
        /// `on_paste` (`imp::paste`).
        #[method(canPerformAction:withSender:)]
        fn can_perform_action(&self, action: objc2::runtime::Sel, sender: *mut NSObject) -> bool {
            let native: bool = unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] };
            crate::imp::paste::offers(native, action, self.ivars().paste_handler.borrow().is_some())
        }

        /// A paste hands its images and files to `on_paste` first, then
        /// UIKit inserts the text unless the handler skipped it.
        #[method(paste:)]
        fn paste(&self, sender: *mut NSObject) {
            let handler = self.ivars().paste_handler.borrow().clone();
            let insert = crate::imp::ffi_guard::guard_ffi("IdealystTextField::paste", || crate::imp::paste::deliver(handler.as_ref()));
            if insert {
                let _: () = unsafe { msg_send![super(self), paste: sender] };
            }
        }

        /// Obj-c setter for the inset ivar — `apply_text_insets_if_label`
        /// sends `setTextInsets:` exactly as it does for `IdealystLabel`.
        #[method(setTextInsets:)]
        fn set_text_insets_objc(&self, insets: TextInsets) {
            self.ivars().insets.set(insets);
            let _: () = unsafe { msg_send![self, setNeedsLayout] };
        }
    }
);

impl IdealystTextField {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>();
        let this = this.set_ivars(TextFieldIvars {
            insets: Cell::new(TextInsets::default()),
            focus_setter: RefCell::new(None),
            focus_handler: RefCell::new(None),
            placeholder: RefCell::new(None),
            placeholder_color: RefCell::new(None),
            paste_handler: RefCell::new(None),
        });
        unsafe { msg_send_id![super(this), init] }
    }

    /// Set the placeholder text (`None` clears), keeping its ink.
    pub(crate) fn set_placeholder_text(&self, text: Option<&str>) {
        *self.ivars().placeholder.borrow_mut() = text.map(str::to_owned);
        self.apply_placeholder();
    }

    /// Set the placeholder ink (`None`: UIKit's own), keeping its text.
    pub(crate) fn set_placeholder_color(&self, color: Option<Retained<UIColor>>) {
        *self.ivars().placeholder_color.borrow_mut() = color;
        self.apply_placeholder();
    }

    /// The placeholder as UIKit takes it: plain with no ink (UIKit's own
    /// gray), else attributed with only the foreground color set — the
    /// field's font still applies to the attributes it leaves out.
    fn apply_placeholder(&self) {
        let text = self.ivars().placeholder.borrow().clone();
        let color = self.ivars().placeholder_color.borrow().clone();
        // Clear the attributed one first: the plain setter keeps the ink of
        // an attributed placeholder already set, so `None` would not return
        // to UIKit's own.
        let _: () = unsafe { msg_send![self, setAttributedPlaceholder: std::ptr::null::<NSObject>()] };
        match (text, color) {
            (None, _) => unsafe { self.setPlaceholder(None) },
            (Some(t), None) => unsafe { self.setPlaceholder(Some(&NSString::from_str(&t))) },
            (Some(t), Some(c)) => unsafe {
                let attributed = colored_attributed_string(&t, &c);
                let _: () = msg_send![self, setAttributedPlaceholder: &*attributed];
            },
        }
    }

    /// Inset the text rect HORIZONTALLY only. UITextField already centers a
    /// single line vertically within the rect, so the author's vertical padding
    /// is realized by the field's taller frame (Taffy adds `padding_*` to the
    /// node), NOT by shrinking the text rect — insetting top+bottom here would
    /// collapse the line to nothing on a short field (the "no text" bug). Left/
    /// right insets ARE applied so the text doesn't touch the border.
    fn inset_rect(&self, r: CGRect) -> CGRect {
        let i = self.ivars().insets.get();
        CGRect {
            origin: CGPoint { x: r.origin.x + i.left, y: r.origin.y },
            size: CGSize {
                width: (r.size.width - i.left - i.right).max(0.0),
                height: r.size.height,
            },
        }
    }

    /// Install the focus-state setter (from `StyleOps::attach_states`).
    pub(crate) fn set_focus_setter(&self, setter: Rc<dyn Fn(bool)>) {
        *self.ivars().focus_setter.borrow_mut() = Some(setter);
    }

    /// Install the `text_input`'s focus notifier.
    pub(crate) fn set_focus_handler(&self, handler: Rc<dyn Fn(bool)>) {
        *self.ivars().focus_handler.borrow_mut() = Some(handler);
    }

    /// Both slots are cloned out before either runs: the author's
    /// `on_focus` may re-enter the field (focus another one, blur this).
    fn fire_focus(&self, on: bool) {
        let state = self.ivars().focus_setter.borrow().clone();
        let handler = self.ivars().focus_handler.borrow().clone();
        if let Some(cb) = state {
            cb(on);
        }
        if let Some(cb) = handler {
            cb(on);
        }
    }
}

/// `text` as an `NSAttributedString` whose only attribute is its
/// foreground color (`NSForegroundColorAttributeName`, the string
/// `"NSColor"`).
fn colored_attributed_string(text: &str, color: &UIColor) -> Retained<NSObject> {
    unsafe {
        let key = NSString::from_str("NSColor");
        let attrs: Retained<NSObject> =
            msg_send_id![objc2::class!(NSDictionary), dictionaryWithObject: color, forKey: &*key];
        let alloc: *mut NSObject = msg_send![objc2::class!(NSAttributedString), alloc];
        let ns = NSString::from_str(text);
        let inited: *mut NSObject = msg_send![alloc, initWithString: &*ns, attributes: &*attrs];
        Retained::from_raw(inited).expect("NSAttributedString init returned nil")
    }
}

/// `field` as the `IdealystTextField` every `text_input` is, if it is one.
pub(crate) fn as_idealyst_text_field(field: &UITextField) -> Option<&IdealystTextField> {
    let is_ours: bool = unsafe { msg_send![field, isKindOfClass: IdealystTextField::class()] };
    // SAFETY: just confirmed the dynamic class is `IdealystTextField`.
    is_ours.then(|| unsafe { &*(field as *const UITextField as *const IdealystTextField) })
}

/// Install a focus setter on `view` if it is an `IdealystTextField`; no-op
/// otherwise. The iOS analogue of macOS's `set_text_field_focus_setter`.
pub(crate) fn set_text_field_focus_setter(view: &UIView, setter: Rc<dyn Fn(bool)>) {
    let cls = IdealystTextField::class();
    let is_ours: bool = unsafe { msg_send![view, isKindOfClass: cls] };
    if !is_ours {
        return;
    }
    // SAFETY: just confirmed the dynamic class is `IdealystTextField`.
    let field: &IdealystTextField =
        unsafe { &*(view as *const UIView as *const IdealystTextField) };
    field.set_focus_setter(setter);
}

/// Install a `text_input`'s focus notifier on `view` if it is an
/// `IdealystTextField`; no-op otherwise. The iOS analogue of macOS's
/// `set_text_field_author_focus`.
pub(crate) fn set_text_field_focus_handler(view: &UIView, handler: Rc<dyn Fn(bool)>) {
    let is_ours: bool = unsafe { msg_send![view, isKindOfClass: IdealystTextField::class()] };
    if !is_ours {
        return;
    }
    // SAFETY: just confirmed the dynamic class is `IdealystTextField`.
    let field: &IdealystTextField = unsafe { &*(view as *const UIView as *const IdealystTextField) };
    field.set_focus_handler(handler);
}

/// Install `on_paste` on a `text_input`'s or `text_area`'s view.
pub(crate) fn set_paste_handler(view: &UIView, handler: runtime_shared::PasteHandler) {
    unsafe {
        if msg_send![view, isKindOfClass: IdealystTextField::class()] {
            // SAFETY: just confirmed the dynamic class.
            let field = &*(view as *const UIView as *const IdealystTextField);
            *field.ivars().paste_handler.borrow_mut() = Some(handler);
        } else if msg_send![view, isKindOfClass: IdealystTextView::class()] {
            // SAFETY: just confirmed the dynamic class.
            let area = &*(view as *const UIView as *const IdealystTextView);
            *area.ivars().paste_handler.borrow_mut() = Some(handler);
        }
    }
}

declare_class!(
    /// The `text_area` view: a `UITextView` plus `didMoveToWindow` — the
    /// attach hook of the attach-safe `focus()` (`pending_focus`) — the
    /// hardware-Escape key command, and the overlay-responder reclaim on
    /// resign, all as `IdealystTextField` has.
    ///
    /// Its text lays out as a label's does: on TextKit 1, with no
    /// line-fragment padding, and the author's padding as its
    /// `textContainerInset` (`setTextInsets:`, fed by
    /// `apply_text_insets_if_label` as for the other text views) in place
    /// of UIKit's default 8 pt top and bottom. Stock, its glyphs sat 5 pt
    /// in from where its padding says, under no padding at all: a
    /// `code_editor`, which draws its text in a label and edits it in a
    /// transparent text area laid over it, showed its caret off the text.
    pub(crate) struct IdealystTextView;

    unsafe impl ClassType for IdealystTextView {
        type Super = UITextView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystTextView";
    }

    impl DeclaredClass for IdealystTextView {
        type Ivars = TextViewIvars;
    }

    unsafe impl IdealystTextView {
        /// Paste is offered for an image or file too when the field has
        /// `on_paste` (`imp::paste`).
        #[method(canPerformAction:withSender:)]
        fn can_perform_action(&self, action: objc2::runtime::Sel, sender: *mut NSObject) -> bool {
            let native: bool = unsafe { msg_send![super(self), canPerformAction: action, withSender: sender] };
            crate::imp::paste::offers(native, action, self.ivars().paste_handler.borrow().is_some())
        }

        /// A paste hands its images and files to `on_paste` first, then
        /// UIKit inserts the text unless the handler skipped it.
        #[method(paste:)]
        fn paste(&self, sender: *mut NSObject) {
            let handler = self.ivars().paste_handler.borrow().clone();
            let insert = crate::imp::ffi_guard::guard_ffi("IdealystTextView::paste", || crate::imp::paste::deliver(handler.as_ref()));
            if insert {
                let _: () = unsafe { msg_send![super(self), paste: sender] };
            }
        }

        /// The author's padding, as the text container's inset.
        #[method(setTextInsets:)]
        fn set_text_insets(&self, insets: TextInsets) {
            let current: TextInsets = unsafe { msg_send![self, textContainerInset] };
            let same = (current.top - insets.top).abs() < 0.001
                && (current.left - insets.left).abs() < 0.001
                && (current.bottom - insets.bottom).abs() < 0.001
                && (current.right - insets.right).abs() < 0.001;
            if !same {
                let _: () = unsafe { msg_send![self, setTextContainerInset: insets] };
                let _: () = unsafe { msg_send![self, setNeedsLayout] };
            }
        }

        /// Seat the placeholder label over the first line, in the view's
        /// own font, shown only while the view is empty.
        #[method(layoutSubviews)]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            self.layout_placeholder();
        }

        /// A font set by style moves the placeholder with the text.
        #[method(setFont:)]
        fn set_font(&self, font: *mut NSObject) {
            let _: () = unsafe { msg_send![super(self), setFont: font] };
            let _: () = unsafe { msg_send![self, setNeedsLayout] };
        }

        #[method(didMoveToWindow)]
        fn did_move_to_window(&self) {
            let _: () = unsafe { msg_send![super(self), didMoveToWindow] };
            crate::imp::pending_focus::view_moved_to_window(self);
        }

        /// Focus left for nowhere with an overlay open: keep a responder
        /// for its Escape (`keyboard::claim_key_focus`).
        #[method(resignFirstResponder)]
        fn resign_first_responder(&self) -> bool {
            let held: bool = unsafe { msg_send![self, isFirstResponder] };
            let resigned: bool = unsafe { msg_send![super(self), resignFirstResponder] };
            if held && resigned {
                crate::imp::keyboard::claim_key_focus_soon();
            }
            resigned
        }

        #[method_id(keyCommands)]
        fn key_commands(&self) -> Option<Retained<NSObject>> {
            crate::imp::keyboard::escape_key_commands(unsafe { msg_send_id![super(self), keyCommands] })
        }

        #[method(idealystEscapeDismiss:)]
        fn escape_dismiss(&self, _command: *mut NSObject) {
            crate::imp::ffi_guard::guard_ffi("IdealystTextView::escapeDismiss", || {
                crate::imp::keyboard::escape_dismiss();
            });
        }

        /// A hardware keyboard's press, before UIKit types it — see
        /// [`field_presses_began`].
        #[method(pressesBegan:withEvent:)]
        fn presses_began(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystTextView::pressesBegan", || unsafe {
                field_presses_began(self, presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesBegan: &*set, withEvent: event] };
            }
        }

        #[method(pressesEnded:withEvent:)]
        fn presses_ended(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystTextView::pressesEnded", || unsafe {
                field_presses_ended(self, presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesEnded: &*set, withEvent: event] };
            }
        }

        #[method(pressesCancelled:withEvent:)]
        fn presses_cancelled(&self, presses: *mut NSObject, event: *mut NSObject) {
            let forward = crate::imp::ffi_guard::guard_ffi("IdealystTextView::pressesCancelled", || unsafe {
                field_presses_ended(self, presses)
            });
            if let Some(set) = forward {
                let _: () = unsafe { msg_send![super(self), pressesCancelled: &*set, withEvent: event] };
            }
        }
    }
);

/// UITextView has no placeholder, so the text area draws its own: a label
/// over the first line, created when a placeholder is set.
pub(crate) struct TextViewIvars {
    placeholder: RefCell<Option<Retained<UILabel>>>,
    /// The area's `on_paste` (`set_paste_handler`, `imp::paste`).
    paste_handler: RefCell<Option<runtime_shared::PasteHandler>>,
}

impl IdealystTextView {
    /// A new text view, typed as the `UITextView` the backend speaks.
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<UITextView> {
        let this = mtm.alloc::<Self>().set_ivars(TextViewIvars { placeholder: RefCell::new(None), paste_handler: RefCell::new(None) });
        let this: Retained<Self> = unsafe { msg_send_id![super(this), init] };
        let view: Retained<UITextView> = Retained::into_super(this);
        unsafe {
            // Reading `layoutManager` puts the view on TextKit 1, the layout
            // a `UILabel` draws with (as `IdealystSelectableText`).
            let _: *mut NSObject = msg_send![&view, layoutManager];
            // No inset but the author's padding (`setTextInsets:`), and no
            // line-fragment padding: the text starts where the padding says.
            let _: () = msg_send![&view, setTextContainerInset: TextInsets::default()];
            let container: *mut NSObject = msg_send![&view, textContainer];
            if !container.is_null() {
                let _: () = msg_send![container, setLineFragmentPadding: 0.0 as CGFloat];
            }
        }
        view
    }

    /// The placeholder label, made on first use: no taps (they reach the
    /// text view), wrapping, in UIKit's own placeholder gray until an ink
    /// is set.
    fn placeholder_label(&self) -> Retained<UILabel> {
        if let Some(l) = self.ivars().placeholder.borrow().as_ref() {
            return l.clone();
        }
        let mtm = MainThreadMarker::from(self);
        let label: Retained<UILabel> = unsafe { msg_send_id![mtm.alloc::<UILabel>(), init] };
        unsafe {
            let _: () = msg_send![&label, setUserInteractionEnabled: false];
            let _: () = msg_send![&label, setNumberOfLines: 0isize];
            let gray: Retained<UIColor> = msg_send_id![objc2::class!(UIColor), placeholderTextColor];
            let _: () = msg_send![&label, setTextColor: &*gray];
            let _: () = msg_send![self, addSubview: &*label];
        }
        *self.ivars().placeholder.borrow_mut() = Some(label.clone());
        label
    }

    fn layout_placeholder(&self) {
        let Some(label) = self.ivars().placeholder.borrow().clone() else { return };
        unsafe {
            let has_text: bool = msg_send![self, hasText];
            let _: () = msg_send![&label, setHidden: has_text];
            let font: *mut NSObject = msg_send![self, font];
            if !font.is_null() {
                let _: () = msg_send![&label, setFont: font];
            }
            // Where UIKit lays the first glyph: the container inset plus the
            // container's line-fragment padding.
            let inset: TextInsets = msg_send![self, textContainerInset];
            let container: *mut NSObject = msg_send![self, textContainer];
            let pad: CGFloat = if container.is_null() { 0.0 } else { msg_send![container, lineFragmentPadding] };
            let bounds: CGRect = msg_send![self, bounds];
            let width = (bounds.size.width - inset.left - inset.right - 2.0 * pad).max(0.0);
            let fit: CGSize = msg_send![&label, sizeThatFits: CGSize { width, height: CGFloat::MAX }];
            let frame = CGRect {
                origin: CGPoint { x: inset.left + pad, y: inset.top },
                size: CGSize { width, height: fit.height },
            };
            let _: () = msg_send![&label, setFrame: frame];
        }
    }
}

/// The height of a text area's placeholder wrapped at `avail_w` (the
/// view's width; ∞ for unbounded), as `layout_placeholder` lays it out:
/// the view's font, at the width inside the container inset and
/// line-fragment padding. `None` when no placeholder shows (none set, or
/// the view has text). The text area's measure takes the larger of this and
/// its text's height (`text_area_content_height`), so a placeholder that
/// wraps isn't clipped to the one line an empty text view measures.
pub(crate) fn text_view_placeholder_height(view: &UITextView, avail_w: f32) -> Option<f32> {
    let tv = as_idealyst_text_view(view)?;
    let label = tv.ivars().placeholder.borrow().clone()?;
    unsafe {
        let has_text: bool = msg_send![view, hasText];
        if has_text {
            return None;
        }
        // The label takes the view's font in `layoutSubviews`, which hasn't
        // run yet when a style just set it; measure with the view's own.
        let font: *mut NSObject = msg_send![view, font];
        if !font.is_null() {
            let _: () = msg_send![&label, setFont: font];
        }
        let inset: TextInsets = msg_send![view, textContainerInset];
        let container: *mut NSObject = msg_send![view, textContainer];
        let pad: CGFloat = if container.is_null() { 0.0 } else { msg_send![container, lineFragmentPadding] };
        let width = if avail_w.is_finite() {
            (avail_w as CGFloat - inset.left - inset.right - 2.0 * pad).max(0.0)
        } else {
            CGFloat::MAX
        };
        let fit: CGSize = msg_send![&label, sizeThatFits: CGSize { width, height: CGFloat::MAX }];
        Some(fit.height as f32)
    }
}

/// Set a text area's placeholder text (`None` removes it).
pub(crate) fn set_text_view_placeholder(view: &UITextView, text: Option<&str>) {
    let Some(tv) = as_idealyst_text_view(view) else { return };
    match text {
        Some(t) => unsafe {
            let label = tv.placeholder_label();
            label.setText(Some(&NSString::from_str(t)));
        },
        None => {
            if let Some(label) = tv.ivars().placeholder.borrow_mut().take() {
                unsafe { label.removeFromSuperview() };
            }
        }
    }
    let _: () = unsafe { msg_send![view, setNeedsLayout] };
}

/// Set a text area's placeholder ink (`None`: UIKit's placeholder gray).
pub(crate) fn set_text_view_placeholder_color(view: &UITextView, color: Option<Retained<UIColor>>) {
    let Some(tv) = as_idealyst_text_view(view) else { return };
    let label = tv.placeholder_label();
    let color = color.unwrap_or_else(|| unsafe { msg_send_id![objc2::class!(UIColor), placeholderTextColor] });
    unsafe { label.setTextColor(Some(&color)) };
}

/// Re-show or hide a text area's placeholder after its text changed.
pub(crate) fn text_view_text_changed(view: &UITextView) {
    let _: () = unsafe { msg_send![view, setNeedsLayout] };
}

fn as_idealyst_text_view(view: &UITextView) -> Option<&IdealystTextView> {
    let is_ours: bool = unsafe { msg_send![view, isKindOfClass: IdealystTextView::class()] };
    // SAFETY: just confirmed the dynamic class is `IdealystTextView`.
    is_ours.then(|| unsafe { &*(view as *const UITextView as *const IdealystTextView) })
}

pub(crate) struct SelectableTextIvars {
    /// The author's padding (`setTextInsets:`). The container inset is
    /// this plus the vertical centring offset, see `layoutSubviews`.
    insets: Cell<TextInsets>,
    /// The text's link runs and what activates them (`pressed` is unused:
    /// the tap recognizer tracks the touch).
    links: RefCell<LabelLinks>,
    /// The link tap recognizer's delegate, once a handler is set. A
    /// recognizer holds its delegate weakly, so the view keeps it.
    link_tap_delegate: RefCell<Option<Retained<LinkTapDelegate>>>,
    /// When the touch the link tap recognizer took began
    /// (`UITouch.timestamp`, seconds of system uptime).
    link_touch_began: Cell<f64>,
}

/// UIKit's long-press duration (`UILongPressGestureRecognizer`'s default
/// `minimumPressDuration`): a touch on a link held this long is a press
/// that selects, not a tap that opens.
const LONG_PRESS_SECONDS: f64 = 0.5;

declare_class!(
    /// A selectable `text` (`text(selectable = true)`): a `UITextView`, the
    /// UIKit view with the platform's text selection (long-press, handles,
    /// the edit menu), set up to lay out and draw like the `IdealystLabel`
    /// every other text is:
    ///
    /// - not editable, not scrolling, no line-fragment padding, a clear
    ///   background, no clipping, the label's default font and colour;
    /// - on TextKit 1, the layout a label draws with;
    /// - centred vertically in its bounds as a label centres its text, so
    ///   the glyphs land where the label's would (a measured frame is
    ///   rounded up, leaving a fraction of a point the label splits);
    /// - padding through `setTextInsets:`, as the label's, which becomes
    ///   the `textContainerInset` (plus that centring).
    pub(crate) struct IdealystSelectableText;

    unsafe impl ClassType for IdealystSelectableText {
        type Super = UITextView;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystSelectableText";
    }

    impl DeclaredClass for IdealystSelectableText {
        type Ivars = SelectableTextIvars;
    }

    unsafe impl IdealystSelectableText {
        /// A switchable `text` with selection turned off takes touches only
        /// over its link runs, as a label does.
        #[method(pointInside:withEvent:)]
        fn point_inside(&self, point: CGPoint, event: *mut NSObject) -> bool {
            let selectable: bool = unsafe { msg_send![self, isSelectable] };
            if selectable {
                unsafe { msg_send![super(self), pointInside: point, withEvent: event] }
            } else {
                self.link_at(point).is_some()
            }
        }

        #[method(setTextInsets:)]
        fn set_text_insets(&self, insets: TextInsets) {
            self.ivars().insets.set(insets);
            self.recentre();
        }

        #[method(layoutSubviews)]
        fn layout_subviews(&self) {
            let _: () = unsafe { msg_send![super(self), layoutSubviews] };
            self.recentre();
        }

        /// The link tap recognizer's action: a tap that ended on a link
        /// opens it, unless it was held long enough to be a press.
        #[method(idealystLinkTap:)]
        fn link_tap(&self, recognizer: *mut NSObject) {
            // `UIGestureRecognizerStateEnded`.
            let state: isize = unsafe { msg_send![recognizer, state] };
            let point: CGPoint = unsafe { msg_send![recognizer, locationInView: self] };
            let now: f64 = unsafe {
                let info: Retained<NSObject> = msg_send_id![objc2::class!(NSProcessInfo), processInfo];
                msg_send![&info, systemUptime]
            };
            let held = now - self.ivars().link_touch_began.get();
            if state == 3 && held < LONG_PRESS_SECONDS {
                self.open_link_at(point);
            }
        }

        /// Open the link run under `point` (view coordinates); `false` when
        /// there is none or no handler. The tap's action, and a test's
        /// entry point, since a test binary can't synthesize a touch.
        #[method(idealystActivateLinkAt:)]
        fn activate_link_at(&self, point: CGPoint) -> bool {
            self.open_link_at(point)
        }
    }
);

declare_class!(
    /// The delegate of a selectable text's link tap recognizer. It lets the
    /// recognizer take only a touch that begins on a link run, and lets it
    /// recognize alongside the text view's own gestures, so UIKit's
    /// selection (long press, handles, the edit menu) is untouched.
    pub(crate) struct LinkTapDelegate;

    unsafe impl ClassType for LinkTapDelegate {
        type Super = NSObject;
        type Mutability = mutability::MainThreadOnly;
        const NAME: &'static str = "IdealystLinkTapDelegate";
    }

    impl DeclaredClass for LinkTapDelegate {}

    unsafe impl LinkTapDelegate {
        #[method(gestureRecognizer:shouldReceiveTouch:)]
        fn should_receive_touch(&self, recognizer: *mut NSObject, touch: *mut NSObject) -> bool {
            let view: *mut UIView = unsafe { msg_send![recognizer, view] };
            // SAFETY: a live recognizer's view, alive for this call.
            let text = (!view.is_null()).then(|| unsafe { &*view }).and_then(IdealystSelectableText::ours);
            match text {
                Some(text) => {
                    let point: CGPoint = unsafe { msg_send![touch, locationInView: text] };
                    let began: f64 = unsafe { msg_send![touch, timestamp] };
                    text.ivars().link_touch_began.set(began);
                    text.link_at(point).is_some()
                }
                None => false,
            }
        }

        #[method(gestureRecognizer:shouldRecognizeSimultaneouslyWithGestureRecognizer:)]
        fn recognize_simultaneously(&self, _recognizer: *mut NSObject, _other: *mut NSObject) -> bool {
            true
        }
    }
);

impl IdealystSelectableText {
    /// `view` as an `IdealystSelectableText`, when it is one.
    fn ours(view: &UIView) -> Option<&Self> {
        let ours: bool = unsafe { msg_send![view, isKindOfClass: Self::class()] };
        // SAFETY: checked above.
        ours.then(|| unsafe { &*(view as *const UIView as *const Self) })
    }

    /// `TextOps::set_text_link_handler` on a selectable text: a tap on a
    /// link run opens it through `handler`, from a tap recognizer added
    /// beside UIKit's selection gestures (see [`LinkTapDelegate`]). A
    /// touch override can't do it: the text view's own recognizers cancel
    /// the touches a tap would end with.
    fn set_link_handler(&self, handler: Rc<dyn Fn(&str)>) {
        self.ivars().links.borrow_mut().handler = Some(handler);
        if self.ivars().link_tap_delegate.borrow().is_some() {
            return;
        }
        let mtm = MainThreadMarker::from(self);
        let delegate: Retained<LinkTapDelegate> =
            unsafe { msg_send_id![super(mtm.alloc::<LinkTapDelegate>().set_ivars(())), init] };
        unsafe {
            let recognizer: Retained<NSObject> = msg_send_id![
                msg_send_id![objc2::class!(UITapGestureRecognizer), alloc],
                initWithTarget: self,
                action: objc2::sel!(idealystLinkTap:)
            ];
            let _: () = msg_send![&recognizer, setDelegate: &*delegate];
            // The text view keeps its touches: selection sees all of them.
            let _: () = msg_send![&recognizer, setCancelsTouchesInView: false];
            let _: () = msg_send![self, addGestureRecognizer: &*recognizer];
        }
        *self.ivars().link_tap_delegate.borrow_mut() = Some(delegate);
    }

    /// Open the link run under `point` through the handler; `false` when
    /// there is none.
    fn open_link_at(&self, point: CGPoint) -> bool {
        let handler = self.ivars().links.borrow().handler.clone();
        match (handler, self.link_at(point)) {
            (Some(handler), Some(target)) => {
                handler(&target);
                true
            }
            _ => false,
        }
    }

    /// The link target of the run under `point` (view coordinates): the
    /// text laid out as the view draws it, inside its container inset.
    fn link_at(&self, point: CGPoint) -> Option<String> {
        let links = self.ivars().links.borrow();
        if !runtime_shared::styled_text::has_links(&links.runs) {
            return None;
        }
        let text: Option<Retained<NSAttributedString>> = unsafe { msg_send_id![self, attributedText] };
        let text = text?;
        let bounds: CGRect = unsafe { msg_send![self, bounds] };
        let inset: TextInsets = unsafe { msg_send![self, textContainerInset] };
        let width = (bounds.size.width - inset.left - inset.right).max(0.0);
        let lines: usize = unsafe {
            let container: *mut NSObject = msg_send![self, textContainer];
            if container.is_null() { 0 } else { msg_send![container, maximumNumberOfLines] }
        };
        let layout = backend_apple_core::text_links::TextLayout::new(&text, width, 0.0, lines)?;
        let index = layout.char_at(CGPoint { x: point.x - inset.left, y: point.y - inset.top })?;
        runtime_shared::styled_text::link_at_utf16(&links.runs, index).map(str::to_string)
    }
}

impl IdealystSelectableText {
    /// The author's padding.
    pub(crate) fn author_insets(view: &UITextView) -> TextInsets {
        let this: &Self = unsafe { &*(view as *const UITextView as *const Self) };
        this.ivars().insets.get()
    }

    /// Set the container inset to the author's padding plus half the
    /// height the text leaves unused, as `UILabel` centres its text.
    fn recentre(&self) {
        let author = self.ivars().insets.get();
        let bounds: CGRect = unsafe { msg_send![self, bounds] };
        let used = unsafe {
            let container: *mut NSObject = msg_send![self, textContainer];
            let manager: *mut NSObject = msg_send![self, layoutManager];
            if container.is_null() || manager.is_null() {
                return;
            }
            let _: () = msg_send![manager, ensureLayoutForTextContainer: container];
            let rect: CGRect = msg_send![manager, usedRectForTextContainer: container];
            rect.size.height
        };
        let spare = (bounds.size.height - author.top - author.bottom - used).max(0.0) / 2.0;
        let want = TextInsets { top: author.top + spare, ..author };
        let current: TextInsets = unsafe { msg_send![self, textContainerInset] };
        let same = (current.top - want.top).abs() < 0.001
            && (current.left - want.left).abs() < 0.001
            && (current.bottom - want.bottom).abs() < 0.001
            && (current.right - want.right).abs() < 0.001;
        if !same {
            let _: () = unsafe { msg_send![self, setTextContainerInset: want] };
        }
    }
}

impl IdealystSelectableText {
    /// A new selectable text, typed as the `UITextView` the backend speaks.
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<UITextView> {
        let this = mtm.alloc::<Self>().set_ivars(SelectableTextIvars {
            insets: Cell::new(TextInsets::default()),
            links: RefCell::new(LabelLinks::default()),
            link_tap_delegate: RefCell::new(None),
            link_touch_began: Cell::new(0.0),
        });
        let this: Retained<Self> = unsafe { msg_send_id![super(this), init] };
        let view: Retained<UITextView> = Retained::into_super(this);
        unsafe {
            // Reading `layoutManager` puts the view on TextKit 1, the layout
            // a `UILabel` draws with. On TextKit 2 (the default) the glyphs
            // sat half a point off the label's.
            let _: *mut NSObject = msg_send![&view, layoutManager];
            let _: () = msg_send![&view, setEditable: false];
            let _: () = msg_send![&view, setSelectable: true];
            let _: () = msg_send![&view, setScrollEnabled: false];
            let _: () = msg_send![&view, setTextContainerInset: TextInsets::default()];
            let container: *mut objc2::runtime::AnyObject = msg_send![&view, textContainer];
            if !container.is_null() {
                let _: () = msg_send![container, setLineFragmentPadding: 0.0 as CGFloat];
                // Word wrap, no line limit: the label's create-time
                // configuration (`apply_label_line_config` with `None`).
                let _: () = msg_send![container, setLineBreakMode: 0isize];
                let _: () = msg_send![container, setMaximumNumberOfLines: 0usize];
            }
            // A text view's natural font is 12pt and its colour black; a
            // label's are the system 17pt and `labelColor`. Take them from
            // a real label, so a text that no style touches renders as one.
            let label: Retained<UILabel> = msg_send_id![mtm.alloc::<UILabel>(), init];
            let font: *mut NSObject = msg_send![&label, font];
            let color: *mut NSObject = msg_send![&label, textColor];
            let _: () = msg_send![&view, setFont: font];
            let _: () = msg_send![&view, setTextColor: color];
            let clear: Retained<objc2_ui_kit::UIColor> = objc2_ui_kit::UIColor::clearColor();
            let _: () = msg_send![&view, setBackgroundColor: &*clear];
            // A label doesn't clip (glyph overhang, a text shadow); a text
            // view does by default, and `apply_clip` keeps the natural value.
            let _: () = msg_send![&view, setClipsToBounds: false];
        }
        view
    }
}

/// The size a selectable text needs at `avail_w` points wide (∞ for
/// unbounded), for its Taffy measure_fn: what the label's `sizeThatFits:`
/// answers — the widest laid-out line, the height of the lines shown, plus
/// the author's padding. A text view's own `sizeThatFits:` answers the
/// width it is given, so the text is laid out in a scratch TextKit 1 stack
/// (the layout the view draws with: same string, line limit and wrap mode)
/// at that width instead. The centring offset is not padding and is left
/// out.
pub(crate) fn selectable_text_fit(view: &UITextView, avail_w: f32) -> CGSize {
    let insets = IdealystSelectableText::author_insets(view);
    let pad_w = insets.left + insets.right;
    let pad_h = insets.top + insets.bottom;
    let bound = if avail_w.is_finite() {
        (avail_w as CGFloat - pad_w).max(0.0)
    } else {
        CGFloat::MAX
    };
    let used = unsafe {
        let attributed: *mut NSObject = msg_send![view, attributedText];
        let live: *mut NSObject = msg_send![view, textContainer];
        let storage: Retained<NSObject> = msg_send_id![
            msg_send_id![objc2::class!(NSTextStorage), alloc],
            initWithAttributedString: attributed
        ];
        let manager: Retained<NSObject> = msg_send_id![objc2::class!(NSLayoutManager), new];
        let container: Retained<NSObject> = msg_send_id![
            msg_send_id![objc2::class!(NSTextContainer), alloc],
            initWithSize: CGSize { width: bound, height: CGFloat::MAX }
        ];
        let _: () = msg_send![&container, setLineFragmentPadding: 0.0 as CGFloat];
        if !live.is_null() {
            let lines: usize = msg_send![live, maximumNumberOfLines];
            let mode: isize = msg_send![live, lineBreakMode];
            let _: () = msg_send![&container, setMaximumNumberOfLines: lines];
            let _: () = msg_send![&container, setLineBreakMode: mode];
        }
        let _: () = msg_send![&manager, addTextContainer: &*container];
        let _: () = msg_send![&storage, addLayoutManager: &*manager];
        let _: () = msg_send![&manager, ensureLayoutForTextContainer: &*container];
        let rect: CGRect = msg_send![&manager, usedRectForTextContainer: &*container];
        rect.size
    };
    CGSize { width: used.width.min(bound) + pad_w, height: used.height + pad_h }
}

/// `pressesBegan:` of a text field or text view (`IdealystTextField`,
/// `IdealystTextView`): a hardware keyboard's press, before UIKit types it.
/// That is the one place its modifiers are known, so the field's
/// `on_key_down` hears it from here (Shift+Enter apart from Enter). Returns
/// the presses to forward to `super`: a prevented press isn't, so nothing is
/// typed; a forwarded one's edit isn't reported again
/// ([`crate::field_key_policy`]). With no `TextKeyDelegate` (no key
/// handler) all of them go.
pub(crate) unsafe fn field_presses_began(field: &NSObject, presses: *mut NSObject) -> Option<Retained<NSObject>> {
    route_field_presses(field, presses, |delegate, press| {
        let Some(ev) =
            crate::imp::keyboard::app_key_event_from_press(press, runtime_shared::primitives::key::KeyPhase::Down)
        else {
            return true;
        };
        let r: objc2_foundation::NSRange = selected_range(field);
        let event = runtime_shared::primitives::key::KeyEvent {
            selection_start: r.location,
            selection_end: r.location + r.length,
            composing: crate::imp::callbacks::has_marked_text(field),
            ..ev.to_key_event()
        };
        delegate.press_began(press as usize, event)
    })
}

/// `pressesEnded:` / `pressesCancelled:` of a field: the presses to forward,
/// exactly those whose `began` was.
pub(crate) unsafe fn field_presses_ended(field: &NSObject, presses: *mut NSObject) -> Option<Retained<NSObject>> {
    route_field_presses(field, presses, |delegate, press| delegate.press_ended(press as usize))
}

unsafe fn route_field_presses(
    field: &NSObject,
    presses: *mut NSObject,
    decide: impl Fn(&crate::imp::callbacks::TextKeyDelegate, *mut NSObject) -> bool,
) -> Option<Retained<NSObject>> {
    let all = crate::imp::keyboard::presses_of(presses);
    let keep: Vec<*mut NSObject> = match crate::imp::callbacks::TextKeyDelegate::of_field(field).as_deref() {
        Some(d) => all.iter().copied().filter(|&p| decide(d, p)).collect(),
        None => all.clone(),
    };
    crate::imp::keyboard::forward_set(presses, &all, &keep)
}

/// A `UITextInput`'s selection as a UTF-16 range. `UITextView` has
/// `selectedRange`; `UITextField` only the `UITextRange` API, measured from
/// the start of its document.
unsafe fn selected_range(field: &NSObject) -> objc2_foundation::NSRange {
    let responds: bool = msg_send![field, respondsToSelector: objc2::sel!(selectedRange)];
    if responds {
        return msg_send![field, selectedRange];
    }
    let range: *mut NSObject = msg_send![field, selectedTextRange];
    if range.is_null() {
        return objc2_foundation::NSRange::new(0, 0);
    }
    let begin: *mut NSObject = msg_send![field, beginningOfDocument];
    let start: *mut NSObject = msg_send![range, start];
    let end: *mut NSObject = msg_send![range, end];
    let from: isize = msg_send![field, offsetFromPosition: begin, toPosition: start];
    let len: isize = msg_send![field, offsetFromPosition: start, toPosition: end];
    objc2_foundation::NSRange::new(from.max(0) as usize, len.max(0) as usize)
}
