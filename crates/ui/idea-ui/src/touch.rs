//! Minimum touch target for interactive controls — mobile-first.
//!
//! A tap target on a phone should be at least
//! [`MIN_TOUCH_TARGET_PX`] on each side: Apple's HIG asks for 44 pt, WCAG
//! 2.5.5 for 44 CSS px (Material's 48 dp is the same guideline, rounded
//! for its 8 dp grid). A control's natural size is set by its padding and
//! type scale, which suits a pointer but lands well under that on a phone.
//!
//! # Tap area and touch target
//!
//! Two tools make a small control easy to hit, and they differ in what
//! they touch:
//!
//! - a **tap area** ([`tap_area`]) is invisible. The control keeps its size,
//!   nothing around it moves, and a press that lands within reach of its
//!   edge presses it (`min_hit_size`, see `docs/styling.md`);
//! - a **touch target** ([`touch_target`]) grows the real box to
//!   [`MIN_TOUCH_TARGET_PX`] (`min_width` / `min_height`), which moves
//!   everything around it.
//!
//! # Which controls have which
//!
//! - tap area, the default: the `Button` and `IconButton` roots, a
//!   `Checkbox`'s `indicator` and a `Radio`'s `ring` (the pressable parts);
//! - touch target, both sides: a labelled `Checkbox`, `Radio` or `Switch`
//!   row and `Pagination`'s cells;
//! - tap area sized per field size: a `Field`'s (and `Textarea`'s) adornment
//!   buttons, whose box is their icon;
//! - touch target, height alone: a `Field`'s input, `Select`'s trigger and
//!   options, `Menu` rows, pressable `List` rows and `SegmentedControl`'s
//!   track;
//! - neither: everything else, such as a `Chip`, a tab or a link.
//!
//! A labelled `Checkbox` or `Radio` has both: its row is a 44 pt box, and
//! the square or ring inside it has the tap area. A press near the square
//! goes to the square, so the row's own tap does not fire as well.
//!
//! Choosing for a new component: give a small pressable the tap area when
//! its neighbours can spare the room. Use the touch target when the control
//! must be 44 pt in the layout itself, such as a row in a list or a field
//! that sits beside others of that height, and where neighbours are so
//! close that they would share the gap and each end up under 44 pt.
//!
//! Where two tap areas meet, a view's own box always wins, and a gap
//! between two small controls is split down the middle, each taking the
//! half nearer to it. A tap area stops at an ancestor that clips. Inside a
//! pressable row, a control's tap area beats the row's own press, so a
//! press near the square of a labelled `Checkbox` toggles it once.
//!
//! # Tap area
//!
//! [`tap_area`] sets `min_hit_size` to [`MIN_TOUCH_TARGET_PX`] on the slot's
//! base and to 0 from [`touch_target_release`] up. The tap area reaches past
//! the box by half of what the box lacks of that size on each axis, so a
//! 32 pt button reaches 6 pt on every side, and a control already 44 pt
//! wide gains nothing in width. No `size` or variant of Button, IconButton,
//! Checkbox or Radio sets `min_hit_size`, so it holds for every size.
//!
//! # Touch target
//!
//! [`touch_target`] adds the floor to a component slot through the style
//! system's responsive overlays, so it premints (`@media` on web, the
//! breakpoint merge on native) and costs nothing at runtime:
//!
//! - the slot's **base** (the `Xs` layout, phones in portrait) gets
//!   `min_width` / `min_height` = [`MIN_TOUCH_TARGET_PX`];
//! - the [`TOUCH_TARGET_RELEASE`] breakpoint overlay sets both back to
//!   `auto`, so wider layouts keep the control's natural size.
//!
//! It is a floor, not a size: a control already taller or wider than the
//! target is unchanged at every width.
//!
//! The release is `Md` by default, not `Sm`: the `Sm` band (640–767) is
//! large phones in landscape and small tablets — still fingers. Width is
//! the only signal the style system can branch on; the primary pointer
//! kind is a runtime signal (`runtime_core::primary_pointer`), not an
//! overlay axis.
//!
//! An app whose own layout switches at another breakpoint moves the
//! release with [`set_touch_target_release`], once at boot, so every
//! floored control and every tap area (and any that gains one later) steps
//! at the same width as the rest of the app.
//!
//! # Opting out
//!
//! - A tap area, one instance: pass [`no_tap_area`] as the slot override,
//!   e.g. `styles = ButtonSlotStyles::default().root(no_tap_area())`. App-wide,
//!   restyle the base: `ButtonStyles::restyle(|s| { s.root().base(|_| no_tap_area()); })`.
//! - A touch target, one instance: pass [`no_touch_target`] as the slot override, e.g.
//!   `styles = CheckboxSlotStyles::default().row(no_touch_target())` — the
//!   override layer wins over the base at every width. A slot floored by
//!   height alone ([`touch_target_height`]: list and menu rows, `Field`'s
//!   input) takes [`no_touch_target_height`] instead.
//! - A touch target, app-wide, one component: restyle its base,
//!   `CheckboxStyles::restyle(|s| { s.row().base(|_| no_touch_target()); })`.
//! - A different floor (48 dp): restyle the base with your own
//!   `min_width` / `min_height`. The release overlay still frees it at
//!   [`touch_target_release`] and up.
//!
//! # Using it in a component
//!
//! Call [`tap_area`] or [`touch_target`] from the slot's `extend` hook:
//!
//! ```ignore
//! component_styles! {
//!     pub Pager<IdeaThemeRef> {
//!         slot chevron {
//!             extend(chevron_arms)
//!             base(_t) { … }
//!         }
//!     }
//! }
//! fn chevron_arms(s: &mut SlotRestyle<'_, PagerStyles>) {
//!     crate::touch::touch_target(s);
//! }
//! ```
//!
//! Author arms, states and compounds layer over the responsive overlays
//! (`base < breakpoints < containers < author axes < states < compounds`),
//! so a slot must not set `min_width` / `min_height` (or `min_hit_size`) in a
//! `variant` arm it also wants floored: the arm would win at every width.

use runtime_core::{Breakpoint, ComponentStyles, Length, SlotRestyle, StyleRules, Tokenized};

/// The smallest tap target, in px/pt/dp, applied at the phone breakpoints.
/// Apple HIG 44 pt / WCAG 2.5.5 44 CSS px.
pub const MIN_TOUCH_TARGET_PX: f32 = 44.0;

/// The default first breakpoint that drops the floor — `Xs` and `Sm` keep
/// it. [`set_touch_target_release`] moves it.
pub const TOUCH_TARGET_RELEASE: Breakpoint = Breakpoint::Md;

runtime_tls::thread_local! {
    static RELEASE: std::cell::Cell<Breakpoint> = const { std::cell::Cell::new(TOUCH_TARGET_RELEASE) };
}

/// The breakpoint that currently drops the floor: [`TOUCH_TARGET_RELEASE`]
/// unless the app moved it.
pub fn touch_target_release() -> Breakpoint {
    RELEASE.with(|r| r.get())
}

/// Release the touch floor from `at` up, instead of `Md`, on every
/// component that floors a slot. Call it once at boot, beside
/// `install_theme`: `extend` hooks read it when a component's styles are
/// composed, so this drops every composition (a change after the first
/// mount restyles mounted controls the way a late restyle does, with the
/// same warning).
///
/// `Breakpoint::Xs` releases it at every width, which is the floor off.
pub fn set_touch_target_release(at: Breakpoint) {
    if RELEASE.with(|r| r.replace(at)) != at {
        runtime_core::component_styles::invalidate_all();
    }
}

/// `min_width` / `min_height` at [`MIN_TOUCH_TARGET_PX`] — the rules
/// [`touch_target`] puts on the slot's base.
pub fn touch_target_rules() -> StyleRules {
    let floor = Tokenized::Literal(Length::Px(MIN_TOUCH_TARGET_PX));
    StyleRules {
        min_width: Some(floor.clone()),
        min_height: Some(floor),
        ..Default::default()
    }
}

/// `min_hit_size` at [`MIN_TOUCH_TARGET_PX`]: the rules [`tap_area`] puts on
/// the slot's base.
pub fn tap_area_rules() -> StyleRules {
    StyleRules {
        min_hit_size: Some(Tokenized::Literal(Length::Px(MIN_TOUCH_TARGET_PX))),
        ..Default::default()
    }
}

/// `min_hit_size` back to 0: the release overlay's rules, and the
/// per-instance / app-wide opt-out of a [`tap_area`].
pub fn no_tap_area() -> StyleRules {
    StyleRules {
        min_hit_size: Some(Tokenized::Literal(Length::Px(0.0))),
        ..Default::default()
    }
}

/// Give `slot` a tap area of [`MIN_TOUCH_TARGET_PX`] on phones: presses
/// within reach of its edge press it, and the box, layout and painting stay
/// as they are. The rules go on the base and are released to 0 from
/// [`touch_target_release`] up.
pub fn tap_area<S: ComponentStyles>(slot: &mut SlotRestyle<'_, S>) {
    slot.base(|_| tap_area_rules());
    slot.breakpoint(touch_target_release(), |_| no_tap_area());
}

/// `min_width` / `min_height` back to `auto` (the initial value) — the
/// release overlay's rules, and the per-instance / app-wide opt-out.
pub fn no_touch_target() -> StyleRules {
    StyleRules {
        min_width: Some(Tokenized::Literal(Length::Auto)),
        min_height: Some(Tokenized::Literal(Length::Auto)),
        ..Default::default()
    }
}

/// Floor `slot` at [`MIN_TOUCH_TARGET_PX`] on phones: the rules on the
/// base, released to `auto` from [`touch_target_release`] up.
pub fn touch_target<S: ComponentStyles>(slot: &mut SlotRestyle<'_, S>) {
    slot.base(|_| touch_target_rules());
    slot.breakpoint(touch_target_release(), |_| no_touch_target());
}

/// [`touch_target`] on the height alone, for a full-width row: a menu row
/// already spans its panel, and carries a `min_width` of its own that the
/// width half of the floor (and its `auto` release) would replace.
pub fn touch_target_height<S: ComponentStyles>(slot: &mut SlotRestyle<'_, S>) {
    slot.base(|_| StyleRules {
        min_height: Some(Tokenized::Literal(Length::Px(MIN_TOUCH_TARGET_PX))),
        ..Default::default()
    });
    slot.breakpoint(touch_target_release(), |_| no_touch_target_height());
}

/// `min_height` back to `auto`: the release of [`touch_target_height`], and
/// the opt-out for a slot floored with it. It leaves `min_width` alone,
/// which a height-floored slot may set for itself (an adorned `Field`'s
/// inner input keeps its `min_width: 0`).
pub fn no_touch_target_height() -> StyleRules {
    StyleRules {
        min_height: Some(Tokenized::Literal(Length::Auto)),
        ..Default::default()
    }
}
