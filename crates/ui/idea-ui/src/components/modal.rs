//! `Modal` — a viewport overlay with a themed surface.
//!
//! A robot `test_id` names the placement container. The backdrop and moving panel use
//! local names `backdrop` and `panel`. The root waits for both finite animators.
//!
//! Sugar over [`runtime_core::overlay`]: one fullscreen portal holding a
//! dimming backdrop and a themed, `Card`-like surface. The modal is ALWAYS
//! mounted and driven by its `open` prop; a typical call site is:
//!
//! ```ignore
//! let open = signal(false);
//! ui! {
//!     Button(label = "Open", on_click = move || open.set(true))
//!     Modal(
//!         open = open,
//!         on_dismiss = Some(Rc::new(move || open.set(false)) as Rc<dyn Fn()>),
//!         content = move || ui! {
//!             Typography(content = "Confirm", kind = typography_kind::H2)
//!             Typography(content = "Are you sure?")
//!         },
//!     )
//! }
//! ```
//!
//! ## Presentations
//! [`ModalPresentation`] picks where the surface sits: `Centered` (the
//! default) centers a card in the safe rect; `Top` pins the card's TOP edge
//! a fixed distance below the top of the safe rect, so its top — and a
//! search field in it — stays put while the content height changes (a
//! command palette); `Sheet` pins a full-width surface to the bottom edge;
//! `FullScreen` fills the viewport with no scrim, the phone form of a long
//! form, and shrinks for the keyboard where the others lift.
//! Only the placement container, the surface geometry, the keyboard
//! behaviour and the enter/exit motion differ — the portal, backdrop layer,
//! focus trap, dismissal and scrolling body are shared.
//!
//! ## One portal, two layered children
//! A single fullscreen portal whose content is `[backdrop, card]` as
//! siblings — the backdrop is an absolutely-positioned full-bleed layer
//! behind a flex-placed card. (Two separate portals layer fine on web/iOS
//! but break on Android, where each portal is its own touch-modal Dialog
//! window and the scrim window never gets the outside tap.) The card is
//! content-sized, so a tap outside it lands on the backdrop on every
//! backend. The card is `position: relative` so it paints above the
//! absolutely-positioned backdrop on web (where positioned elements stack
//! above in-flow siblings regardless of DOM order).
//!
//! ## Enter and exit animation
//! Driven by [`runtime_core::AnimatedValue`] bound to the layers'
//! `ViewHandle`s (this reliably animates portal content on every backend —
//! `presence` only animates its direct child, which for a portal is the
//! escaped placeholder). The **backdrop fades** (opacity only — no slide,
//! so there's no hard dark edge sweeping across), while a **card fades
//! and slides** a few DIPs: up from below for a centered card or a full
//! screen, down from above for a top-anchored one (it settles toward the
//! edge it hangs from). A **sheet slides**, at full opacity: its whole
//! height, up from the bottom edge and back down, on a steep ease-out.
//! Under reduced motion nothing slides, a sheet included: the surface fades
//! where it rests. Opacity/translate are used rather than scale, which
//! raced with layout and stuttered. `presence` holds the portal mounted
//! through the exit, then unmounts it.
//!
//! The wrappers around the moving card state `overflow: visible`. Their
//! default is the same on web and Apple, but Android clips by default, and
//! the wrappers are exactly the card's size: left clipping, they would hold
//! the card's edge still while its contents slid.
//!
//! ## Backdrop press is a handler, not a hardcoded close
//! [`ModalProps::on_backdrop_press`] fires when the backdrop is tapped.
//! Unset → falls back to [`ModalProps::on_dismiss`] *if* `dismissable`, and
//! to nothing when non-dismissable. Set it to intercept the tap without
//! assuming dismissal. Escape / back reach `on_dismiss` only when
//! `dismissable` too.
//!
//! ## Back apart from Escape
//! [`ModalProps::on_back`] takes the system Back alone, for a surface where
//! Back goes one step and Escape closes it. Unset, Back calls
//! [`ModalProps::on_dismiss`]. Only Android sends Back to a portal.
//!
//! ## Mounting at rest
//! A modal that is built already open (a surface restored by a link or a
//! breakpoint crossing) can skip its enter with
//! [`ModalProps::mount_at_rest`]. Every later open animates as usual.
//!
//! ## Width and height
//! [`ModalProps::width`] is the surface's desired width on a roomy viewport;
//! it is capped to the viewport width (minus a margin) reactively so the
//! surface never overflows a phone. For a centered or top-anchored card it
//! REPLACES the theme sheet's `max_width` (560) — any width, including one
//! above 560, is honored up to the viewport cap. A sheet takes the
//! viewport's width up to the theme's `max_width`, centered: full width on a
//! phone, a phone-width sheet on a tablet, with the scrim taking taps on
//! either side of it. The surface height is likewise
//! capped to the safe viewport height (a centered card keeps a margin top
//! and bottom; a top-anchored card keeps its offset above and a margin
//! below) — a `max-height`, not a fixed height, so a short modal stays
//! content-sized. When the content is taller than the cap, the card clips
//! (`overflow: hidden`, keeping the rounded corners) and an inner
//! `scroll_view` scrolls the body. The `surface` slot is the frame's look
//! (bg, radius, border, shadow); the padding lives on the `body` slot, the
//! view *inside* the scroller. The cap is public as [`modal_max_height`]
//! (with [`MODAL_EDGE_MARGIN`], [`MODAL_MIN_HEIGHT_FIT`] and
//! [`SHEET_MAX_HEIGHT_FRACTION`]) for an app that sizes something to it.
//! [`ModalProps::sheet_height`] holds a sheet at one height instead, for
//! content that changes height while the sheet is open.
//!
//! ## Fixed header and footer
//! [`ModalProps::header`] and [`ModalProps::footer`] render OUTSIDE the
//! scroller, as the surface's first and last children: a title row with a
//! close button, a Save/Cancel row. They keep their natural height
//! (`flex_shrink: 0`) and the scroller between them shrinks
//! (`flex_shrink: 1`, `min_height: 0`), so once the surface hits its cap
//! only `content` scrolls and the header and footer stay in view. Their
//! looks are the `header` and `footer` slots. With neither set, the surface
//! holds the scroller alone.
//!
//! ```ignore
//! Modal(
//!     open = open,
//!     header = move || ui! { Typography(content = "Edit crew", kind = typography_kind::H3) },
//!     content = move || ui! { /* a long form */ },
//!     footer = move || ui! { Button(label = "Save", on_click = move || save()) },
//! )
//! ```

use std::rc::Rc;
use std::time::Duration;

use runtime_core::animation::{AnimProp, AnimatedValue, TweenTo};
use runtime_core::scheduling::frames_run;
use runtime_core::primitives::overlay::BackdropMode;
use runtime_core::primitives::portal::ViewportPlacement;
use runtime_core::{
    after_animation_frame, component, component_styles, effect, on_cleanup, presence, reduce_motion, IntoStyleProp, EdgeInsets, safe_area_insets, stylesheet, viewport_size, AlignItems, Color,
    Easing, Element, FlexDirection, IdealystSchema, IntoElement, JustifyContent, Length, Overflow,
    PointerEvents, Position, PresenceAnim, PresenceState, Reactive, LiveValue, Ref, Role, StyleApplication, StyleRules,
    StyleSheet, Tokenized, ViewHandle
};

use crate::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`Modal`]. The positioning layers (the
    /// fullscreen centering container, the animation wrapper, the scroller)
    /// are structure, not look, and stay private.
    pub Modal<IdeaThemeRef> {
        /// The card frame: background, border, radius, shadow. Width and
        /// height caps are viewport-derived and ride the inline layer; for a
        /// card the inline `max_width` is the author's `width`, so the
        /// `max_width` here caps only a sheet.
        slot surface {
            base(t) {
            background: t.color.surface(),
            border_radius: t.radius.lg(),
            border_width: 1.0,
            border_color: t.color.border(),
            flex_direction: FlexDirection::Column,
            min_width: 320.0,
            max_width: 560.0,
            shadow: runtime_core::Shadow {
                x: 0.0,
                y: 12.0,
                blur: 32.0,
                color: Color("rgba(15, 17, 21, 0.25)".into()).into(),
            },
            }
            transitions {
            background: 250ms EaseInOut,
            border_color: 250ms EaseInOut,
            }
        }

        /// The fixed row above the scroller that holds
        /// [`ModalProps::header`]; rendered only when `header` is set. It
        /// never shrinks, so it stays in view however long the body is.
        slot header {
            base(t) {
                flex_direction: FlexDirection::Column,
                flex_shrink: 0.0,
                gap: t.spacing.md(),
                padding: t.spacing.lg(),
                border_bottom_width: 1.0,
                border_color: t.color.border(),
            }
        }

        /// The fixed row below the scroller that holds
        /// [`ModalProps::footer`]; rendered only when `footer` is set. It
        /// never shrinks, so its actions stay in view however long the body
        /// is.
        slot footer {
            base(t) {
                flex_direction: FlexDirection::Column,
                flex_shrink: 0.0,
                gap: t.spacing.md(),
                padding: t.spacing.lg(),
                border_top_width: 1.0,
                border_color: t.color.border(),
            }
        }

        /// The padded column inside the scroller that holds `content`. Set
        /// its padding to zero (per instance, through `styles`) to let an
        /// edge-to-edge illustration sit flush.
        slot body {
            base(t) {
                flex_direction: FlexDirection::Column,
                // Don't shrink inside the scroll viewport. The scroller is
                // capped at the viewport height (`max_height` on
                // `modal_scroll_sheet`); without `flex_shrink:0` the body
                // would shrink to fit the capped scroller and there'd be
                // nothing to scroll. With it, tall content keeps its full
                // height and overflows the viewport → it scrolls.
                flex_shrink: 0.0,
                gap: t.spacing.md(),
                padding: t.spacing.lg(),
            }
        }

        /// The dimming scrim: a full-bleed, near-black wash, absolutely
        /// positioned with zero insets so it fills the fullscreen portal
        /// behind the card. A restyle must keep it full-bleed.
        ///
        /// It starts fully transparent so the FIRST painted frame is
        /// invisible and the `AnimatedValue` fades it up from there: the
        /// animator's bind runs before the view mounts, so its initial write
        /// is skipped, and without a static `opacity: 0` the scrim paints
        /// one full-opacity frame (the open flicker).
        slot backdrop {
            base(_t) {
                position: Position::Absolute,
                top: Length::Px(0.0),
                left: Length::Px(0.0),
                right: Length::Px(0.0),
                bottom: Length::Px(0.0),
                background: Color("rgba(15, 17, 21, 0.45)".into()),
                opacity: 0.0,
            }
        }
    }
}

/// Desired surface width when the viewport has room for it.
const DEFAULT_MODAL_WIDTH: f32 = 520.0;
/// Breathing room kept on each side between the surface and the viewport
/// edge when the surface would otherwise be wider (or, for a centered card,
/// taller) than the safe rect. One input to [`modal_max_height`].
pub const MODAL_EDGE_MARGIN: f32 = 16.0;
/// Don't shrink the surface below this even on a very narrow viewport.
const MODAL_MIN_FIT: f32 = 280.0;
/// Don't cap the surface height below this even on a very short viewport
/// (e.g. a landscape phone). Mirrors [`MODAL_MIN_FIT`] for the height axis
/// so a tiny viewport still leaves a usable, scrollable surface. One input
/// to [`modal_max_height`].
pub const MODAL_MIN_HEIGHT_FIT: f32 = 200.0;
/// Enter animation duration.
const ENTER_MS: u64 = 180;
/// Exit animation duration. The modal stays mounted this long after `open`
/// flips false so the fade/slide-out can play before `presence` unmounts it.
const EXIT_MS: u64 = 150;
/// How long a SHEET takes to slide up into place. Longer than a card's
/// fade because it travels its whole height, and [`SHEET_CURVE`] spends
/// the second half of it on the last twentieth of the way.
const SHEET_ENTER_MS: u64 = 350;
/// How long a SHEET takes to leave by the edge it came from.
pub(crate) const SHEET_EXIT_MS: u64 = 280;
/// A sheet's curve, both ways: off quickly and a long settle, close to the
/// one iOS moves its own sheets and pushed screens on. A dismissal needs the
/// quick start too: on an ease-in the sheet creeps, then unmounts with most
/// of it still on screen.
const SHEET_CURVE: Easing = Easing::CubicBezier(0.32, 0.72, 0.0, 1.0);
/// How far below its resting position the card starts before sliding up.
const CARD_SLIDE_PX: f32 = 14.0;
/// How far below its resting position a full screen starts before rising.
const SCREEN_SLIDE_PX: f32 = 32.0;
/// How far below its resting position a sheet is off the screen when its
/// own height isn't known yet: the height it was given
/// ([`ModalProps::sheet_height`]), or the tallest it can be.
fn sheet_travel(room: f32, asked: Option<f32>) -> f32 {
    asked.map_or_else(|| modal_max_height(ModalPresentation::Sheet, room, None), |h| set_sheet_height(h, room))
}

/// The laid-out height of the surface bound to `surface`, `None` before
/// its first layout.
fn laid_out_height(surface: Ref<ViewHandle>) -> Option<f32> {
    use runtime_core::primitives::portal::AnchorableHandle as _;
    surface.with(|s| s.rect().height).filter(|h| *h > 0.0)
}

/// The height a modal may take: the viewport less the safe-area insets
/// and, for a sheet, the keyboard. The keyboard lifts a sheet by its
/// whole height, so a sheet capped against the full screen would rise
/// past the top edge, taking its first rows (an `Autocomplete`'s search)
/// with it. The keyboard covers the bottom inset rather than adding to it.
fn modal_room(presentation: ModalPresentation, viewport_h: f32) -> f32 {
    let insets = safe_area_insets().get();
    let below = match presentation {
        ModalPresentation::Sheet | ModalPresentation::FullScreen => {
            insets.bottom.max(runtime_core::keyboard_inset().get().height)
        }
        ModalPresentation::Centered | ModalPresentation::Top => insets.bottom,
    };
    viewport_h - insets.top - below
}

/// A sheet's height cap, as a fraction of the SAFE viewport height. A sheet
/// deliberately never covers the whole screen: the strip of page left
/// visible above it is what says "layered over what you were reading"
/// rather than "a new screen". One input to [`modal_max_height`].
pub const SHEET_MAX_HEIGHT_FRACTION: f32 = 0.78;
/// The tallest [`ModalProps::sheet_height`] may make a sheet, as a fraction
/// of the safe height above the keyboard. Higher than
/// [`SHEET_MAX_HEIGHT_FRACTION`] because the height was asked for, and
/// still short of the whole, so a strip of the page shows above it.
const SHEET_SET_HEIGHT_LIMIT: f32 = 0.92;

/// A sheet's height when [`ModalProps::sheet_height`] asks for one:
/// `asked`, within the room it has. `room` is [`modal_room`]'s.
fn set_sheet_height(asked: f32, room: f32) -> f32 {
    asked.min(room * SHEET_SET_HEIGHT_LIMIT).max(0.0)
}
/// A top-anchored card's default distance below the top of the SAFE rect,
/// as a fraction of the safe height. A fraction rather than a fixed DIP
/// value because the command palettes this presentation exists for float
/// in the upper part of the window at a viewport-relative height — about
/// a sixth of the way down — rather than hugging the edge: on a 900pt
/// desktop window it is 135pt, on an 800pt phone 120pt. Override per
/// call site with [`ModalProps::top_offset`].
const TOP_OFFSET_FRACTION: f32 = 0.15;
/// How a [`Modal`] presents itself.
///
/// It is the SAME component either way — one portal, one backdrop, the same
/// focus trap, the same dismissal contract, the same scrolling body. Only
/// the geometry and the enter animation differ, which is why this is a prop
/// and not a second component: a sheet that drifted apart from the modal
/// would be a second place to fix the next Android hit-testing or safe-area
/// bug.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default, IdealystSchema, runtime_core::Remote, runtime_core::PropControl)]
pub enum ModalPresentation {
    /// A centered, width-capped card that fades and settles into place.
    /// The default, and what every existing call site gets.
    #[default]
    Centered,
    /// A width-capped card whose TOP edge is pinned a fixed distance below
    /// the top of the safe rect ([`ModalProps::top_offset`], default
    /// [`TOP_OFFSET_FRACTION`] of the safe height), growing DOWNWARD as its
    /// content grows.
    ///
    /// Reach for it when the content height changes while the user is
    /// typing into it — a command palette or a search-as-you-type picker.
    /// A centered card re-centers on every height change, so a field at
    /// its top moves under the caret; a top-anchored card keeps the field
    /// still at any height. It is capped to the safe height below the
    /// offset (minus a margin), then scrolls, like a centered card. It
    /// drops into place from a few DIPs above and fades out the same way.
    Top,
    /// A surface pinned to the BOTTOM edge — the viewport's width up to the
    /// `surface` slot's `max_width` (560 by default), centered; rounded top corners,
    /// capped at [`SHEET_MAX_HEIGHT_FRACTION`] of the safe height — that
    /// rises from below.
    ///
    /// It slides up from that edge at full opacity and leaves by it, while
    /// the scrim fades. Under reduced motion it fades in place instead.
    ///
    /// It carries no grabber and no drag gesture of its own; an app that
    /// wants either builds them in `content` and drives the surface through
    /// [`ModalProps::sheet_slide`].
    ///
    /// The thumb-reachable form. Reach for it when a phone user drives the
    /// surface from the bottom of the screen: filter and sort panels, row
    /// action menus, record detail. An anchored popover next to a 44dp row
    /// is not reachable with a thumb; this is what it becomes.
    Sheet,
    /// The whole viewport: no scrim, no corner radius, no border. The
    /// safe-area insets become the surface's padding, so its background
    /// runs under the notch and the home indicator while its content stays
    /// clear of them. The `header` sits at the top, the `footer` at the
    /// bottom edge, and `content` scrolls in all the height between, however
    /// short it is.
    ///
    /// The soft keyboard SHRINKS it (a `Padding` keyboard avoider) instead
    /// of lifting it, so the header stays on screen and the footer sits on
    /// the keyboard. The strip the keyboard takes is painted in the
    /// surface's background, so nothing of the page shows behind a
    /// browser's translucent keyboard bar. It rises a little and fades in, and fades out where it
    /// stands. `width` and `top_offset` are ignored.
    ///
    /// The phone form of a long or multi-step form: a sheet capped at
    /// [`SHEET_MAX_HEIGHT_FRACTION`] leaves a form like that too little
    /// room. Pick it by width (a breakpoint read in an `rx!`), never by
    /// platform; idea-ui-layout's `Dialog` does that with its `phone` prop.
    FullScreen,
}

// Reactive-by-default: `#[props]` wraps the scalar data props (`dismissable`,
// `width`, `presentation`) → `Reactive<…>`. `open` is already `Reactive<bool>` (structural —
// drives presence mount/unmount, untouched); `content` is a custom
// element-builder newtype (`#[prop(static)]`); the `Rc<dyn Fn>` handlers and
// the per-slot `styles` overrides are auto-skipped.
#[runtime_core::props(styles = ModalStyles)]
#[derive(IdealystSchema)]
pub struct ModalProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// Open state. `Reactive<bool>` — pass your open-state `Signal<bool>`
    /// directly (it coerces). The modal is **always mounted**; flipping this
    /// false plays the exit animation and then unmounts via `presence`. Do
    /// NOT gate the modal with `if open.get() { Modal(...) }` — that unmounts
    /// instantly and skips the exit animation (the bug this replaced).
    #[schema(constraint = "reactive: static bool or Signal/rx!")]
    pub open: Reactive<bool>,
    /// Builds the modal body, laid out in a column inside the scrollable
    /// surface. A closure (not a `{ }` child block) because `presence`
    /// rebuilds the content on each open — so it must be reconstructable.
    /// Author it as `content = move || ui! { … }` (a `move` closure; multiple
    /// nodes → a `Vec<Element>`). State inside is rebuilt fresh on each open.
    #[prop(static)]
    pub content: ModalContent,
    /// Builds a fixed section ABOVE the scrolling body — a title and close
    /// button. It never scrolls: when the content is taller than the
    /// surface's cap, only `content` scrolls and this stays in view. Unset
    /// (the default) renders nothing there. Same closure form as `content`:
    /// `header = move || ui! { … }`. Its look is the `header` slot.
    #[prop(static)]
    pub header: ModalSection,
    /// Builds a fixed section BELOW the scrolling body — the Save / Cancel
    /// actions. Like `header`, it never scrolls out of view. Unset (the
    /// default) renders nothing there. Its look is the `footer` slot.
    #[prop(static)]
    pub footer: ModalSection,
    /// Centered card (default), top-anchored card, bottom sheet or the
    /// whole screen — see [`ModalPresentation`]. Everything else about the modal is unchanged
    /// by this choice. Read when the modal OPENS: a signal or `rx!` (a
    /// presentation picked by breakpoint) takes effect on the next open,
    /// and a change while open waits for it to close.
    pub presentation: ModalPresentation,
    /// Distance in DIPs from the top of the safe rect to the card's top
    /// edge, for [`ModalPresentation::Top`]. `None` (the default) uses
    /// [`TOP_OFFSET_FRACTION`] of the safe height. Read live, so a signal
    /// moves the card. On a viewport too short to fit it, the offset gives
    /// way so the card keeps its minimum usable height. Ignored by the
    /// other presentations.
    pub top_offset: Option<f32>,
    /// Fires when the user dismisses (backdrop tap — unless
    /// `on_backdrop_press` overrides it — or Escape / back), only while
    /// `dismissable`. The host is
    /// expected to flip its open-state signal in response; idea-ui's modal
    /// doesn't auto-unmount itself.
    pub on_dismiss: Option<Rc<dyn Fn()>>,
    /// Fires when the backdrop is pressed. Unset → falls back to
    /// `on_dismiss` when `dismissable`, else does nothing. Set it to take
    /// over the tap (e.g. confirm before closing) instead of assuming
    /// dismissal.
    pub on_backdrop_press: Option<Rc<dyn Fn()>>,
    /// `true` (default) lets the backdrop tap dismiss (via `on_dismiss`)
    /// and routes Escape/back to `on_dismiss`. `false` makes both inert:
    /// Escape/back are swallowed without reaching `on_dismiss` (Android's
    /// back key does not fall through to the screen under the modal), and
    /// the backdrop does nothing unless `on_backdrop_press` is set. Close a non-dismissable modal
    /// from its own content (flip `open`). Read when the modal opens, like
    /// `presentation`.
    pub dismissable: bool,
    /// Desired surface width on a roomy viewport, in DIPs (default 520).
    /// Capped to the viewport width reactively so it never overflows a
    /// phone; otherwise honored as given — it overrides the theme sheet's
    /// 560 `max_width`. Applies to `Centered` and `Top`; ignored by
    /// `ModalPresentation::Sheet`, which is capped by the `surface` slot's
    /// `max_width` instead. Read when the
    /// modal opens, like `presentation`.
    pub width: f32,
    /// The sheet's translate-Y animator, handed in by the app so it can drive
    /// the surface itself — drag-to-dismiss, a snap point, a peek state.
    ///
    /// `None` (the default) makes the modal create its own, which is what
    /// every call site that only wants enter/exit should do.
    ///
    /// When set, the modal still owns the enter and exit tweens and still
    /// resets the value to the entry offset at the start of each open cycle;
    /// between those, whatever the app writes lands on the surface. Units are
    /// DIPs below the resting position, so positive is DOWN, toward the edge
    /// a sheet leaves by. The exit tween starts from wherever the value is,
    /// so releasing a drag past your own threshold and flipping `open` false
    /// continues the travel instead of snapping back first.
    ///
    /// Meaningful only with [`ModalPresentation::Sheet`]; a centered card's
    /// slide is a 14px settle that nothing should be driving by hand. Pair it
    /// with your own `on_dismiss` — the modal has no opinion about what your
    /// gesture means.
    ///
    /// ```ignore
    /// let slide = AnimatedValue::new(0.0_f32);
    /// // …in `content`, a handle whose pan does `slide.set(dy)` and, past
    /// // your threshold on release, `open.set(false)`.
    /// Modal(presentation = ModalPresentation::Sheet, sheet_slide = Some(slide))
    /// ```
    #[prop(static)]
    pub sheet_slide: Option<AnimatedValue<f32>>,
    /// `true` (the default): the modal scrolls `content` when it is taller
    /// than the surface. `false`: `content` fills the surface's column
    /// unscrolled, for content that scrolls itself between its own pinned
    /// rows (a walk with its own title and verbs). It then takes the
    /// surface's capped height and must clamp itself: a column whose one
    /// `scroll_view` has `min_height: 0`. A short one still hugs its
    /// content on a card.
    #[prop(static)]
    pub scrolls: bool,
    /// `true`: the surface is as tall as its height cap (the viewport's,
    /// lowered by `max_height`) instead of hugging its content, so
    /// `content` has a definite height to fill. Pair it with
    /// `scrolls = false` for content that lays out against that height (a
    /// split view of panes, each scrolling itself). Default `false`. The
    /// whole screen fills already.
    #[prop(static)]
    pub fill: bool,
    /// Lowers the surface's height cap for a card (`Centered`, `Top`), in
    /// DIPs: never taller than this, nor than the viewport allows. `None`
    /// (the default) keeps the viewport's cap. Read live. Ignored by
    /// `Sheet` and `FullScreen`.
    pub max_height: Option<f32>,
    /// A sheet's height in DIPs, held whatever its content's height, so the
    /// top edge stays put while the content changes (a sheet of levels).
    /// The content then has a definite height to fill, as with `fill`. May
    /// pass the cap a content-sized sheet stops at
    /// ([`SHEET_MAX_HEIGHT_FRACTION`]), but not 92% of the safe height above
    /// the keyboard. `None` (the default) hugs the content. Read live.
    /// Ignored by the other presentations.
    pub sheet_height: Option<f32>,
    /// The dialog's name for assistive tech: the surface is a dialog
    /// (`Role::Dialog`, modal on the web) and this is what a screen reader
    /// calls it, usually the title. Read live, so a signal or `rx!` renames
    /// an open dialog. `Dialog` passes its `title`.
    pub accessibility_label: Option<String>,
    /// Fires for the system Back alone, in place of `on_dismiss`, while
    /// `dismissable`. Unset, Back calls `on_dismiss`. See the module docs.
    pub on_back: Option<Rc<dyn Fn()>>,
    /// `true`: a modal built while `open` is already `true` appears in its
    /// resting place in the first frame, with no enter animation. Default
    /// `false`. Later opens animate.
    #[prop(static)]
    pub mount_at_rest: bool,
}

/// The modal body builder. A newtype over `Rc<dyn Fn() -> Element>` whose
/// `From<closure>` lets a call site pass a bare `move || ui! { … }` (the `ui!`
/// macro feeds prop values through `.into()`, which can't unsize a
/// `Rc<{closure}>` to a `Rc<dyn Fn …>` — this newtype bridges that). The
/// closure returns one `Element` — exactly what a `ui! { … }` block yields
/// (multi-node blocks are view-wrapped by the macro). Cloned cheaply (`Rc`).
#[derive(Clone, runtime_core::Remote)]
pub struct ModalContent(pub Rc<dyn Fn() -> Element>);

impl<F: Fn() -> Element + 'static> From<F> for ModalContent {
    fn from(f: F) -> Self {
        ModalContent(Rc::new(f))
    }
}

impl Default for ModalContent {
    fn default() -> Self {
        ModalContent(Rc::new(|| runtime_core::view(Vec::new()).into_element()))
    }
}

/// An optional fixed section of the modal ([`ModalProps::header`],
/// [`ModalProps::footer`]): `None` renders nothing. `From<closure>` lets a
/// call site pass a bare `move || ui! { … }`, as for [`ModalContent`] — a
/// closure because `presence` rebuilds the section on each open.
#[derive(Clone, Default, runtime_core::Remote)]
pub struct ModalSection(pub Option<Rc<dyn Fn() -> Element>>);

impl<F: Fn() -> Element + 'static> From<F> for ModalSection {
    fn from(f: F) -> Self {
        ModalSection(Some(Rc::new(f)))
    }
}

/// `idealyst docs` and a design model edit the modal's body as a lazy
/// region (rebuilt on each open): the docs page as the text of one element,
/// a model as a subtree it renders into it. Compiled only in a previews
/// build.
#[runtime_core::prop_control]
impl runtime_core::previews::PropControl for ModalContent {
    fn control() -> runtime_core::previews::Control {
        runtime_core::previews::Control::Element { lazy: true }
    }
    /// A built body doesn't keep its text.
    fn to_value(&self) -> runtime_core::previews::ControlValue {
        runtime_core::previews::ControlValue::Text(String::new())
    }
    fn from_value(value: &runtime_core::previews::ControlValue) -> Option<Self> {
        runtime_core::previews::region_from_value(value).map(ModalContent)
    }
    fn from_region(build: Rc<dyn Fn() -> Element>) -> Option<Self> {
        Some(ModalContent(build))
    }
    fn value_code(value: &runtime_core::previews::ControlValue) -> Option<String> {
        runtime_core::previews::region_value_code(value)
    }
    fn imports(_: &runtime_core::previews::ControlValue) -> Vec<String> {
        vec!["runtime_core::ui".to_string()]
    }
}

/// A header or footer is an optional lazy region: [`ModalContent`]'s
/// control inside an "is it set" switch.
#[runtime_core::prop_control]
impl runtime_core::previews::PropControl for ModalSection {
    fn control() -> runtime_core::previews::Control {
        runtime_core::previews::Control::Optional {
            inner: Box::new(<ModalContent as runtime_core::previews::PropControl>::control()),
            // The text a switched-on header or footer shows.
            example: Some(Box::new(runtime_core::previews::ControlValue::Text("Section".to_string()))),
        }
    }
    fn to_value(&self) -> runtime_core::previews::ControlValue {
        runtime_core::previews::ControlValue::Optional(
            self.0.is_some().then(|| Box::new(runtime_core::previews::ControlValue::Text(String::new()))),
        )
    }
    fn from_value(value: &runtime_core::previews::ControlValue) -> Option<Self> {
        use runtime_core::previews::ControlValue;
        match value {
            ControlValue::Optional(None) => Some(ModalSection(None)),
            ControlValue::Optional(Some(inner)) => runtime_core::previews::region_from_value(inner).map(|b| ModalSection(Some(b))),
            _ => None,
        }
    }
    fn from_region(build: Rc<dyn Fn() -> Element>) -> Option<Self> {
        Some(ModalSection(Some(build)))
    }
    fn value_code(value: &runtime_core::previews::ControlValue) -> Option<String> {
        match value {
            runtime_core::previews::ControlValue::Optional(Some(inner)) => runtime_core::previews::region_value_code(inner),
            _ => None,
        }
    }
    fn imports(value: &runtime_core::previews::ControlValue) -> Vec<String> {
        match value {
            runtime_core::previews::ControlValue::Optional(Some(_)) => vec!["runtime_core::ui".to_string()],
            _ => Vec::new(),
        }
    }
}

impl ModalSection {
    fn build(&self) -> Option<Element> {
        self.0.as_ref().map(|f| f())
    }
}

impl Default for ModalProps {
    fn default() -> Self {
        Self {
            test_id: None,
            open: Reactive::Static(false),
            content: ModalContent::default(),
            header: ModalSection::default(),
            footer: ModalSection::default(),
            presentation: Reactive::Static(ModalPresentation::Centered),
            top_offset: Reactive::Static(None),
            on_dismiss: None,
            on_backdrop_press: None,
            dismissable: Reactive::Static(true),
            width: Reactive::Static(DEFAULT_MODAL_WIDTH),
            sheet_slide: None,
            scrolls: true,
            fill: false,
            max_height: Reactive::Static(None),
            sheet_height: Reactive::Static(None),
            accessibility_label: Reactive::Static(None),
            on_back: None,
            mount_at_rest: false,
            styles: Default::default(),
        }
    }
}

/// The surface's resolved width: the desired width, capped so it (plus a
/// margin on each side) fits the viewport, but never shrunk below
/// [`MODAL_MIN_FIT`]. Pure so the cap is unit-testable without a backend.
fn effective_modal_width(desired: f32, viewport_width: f32) -> f32 {
    desired.min((viewport_width - MODAL_EDGE_MARGIN * 2.0).max(MODAL_MIN_FIT))
}

/// The surface's height cap: the viewport height minus a margin on the top
/// and bottom, but never below [`MODAL_MIN_HEIGHT_FIT`] on a very short
/// viewport. This is a `max-height`, not a fixed height — a modal whose
/// content is shorter than the cap stays content-sized; only a taller one
/// is clamped here (and then scrolls internally). Pure so the cap is
/// unit-testable without a backend.
fn effective_modal_max_height(viewport_height: f32) -> f32 {
    (viewport_height - MODAL_EDGE_MARGIN * 2.0).max(MODAL_MIN_HEIGHT_FIT)
}

/// A top-anchored card's resolved distance below the top of the safe rect.
///
/// `requested` is the author's [`ModalProps::top_offset`] (honored as given,
/// floored at 0); `None` is [`TOP_OFFSET_FRACTION`] of the safe height.
/// Either way it is then capped so the
/// card still gets [`MODAL_MIN_HEIGHT_FIT`] above a bottom margin — on a
/// landscape phone the offset gives way before the card becomes a sliver.
/// Depends only on the safe height, never on the content, which is the
/// whole point: the card's top does not move as its content grows.
fn resolve_top_offset(requested: Option<f32>, safe_height: f32) -> f32 {
    let wanted = match requested {
        Some(v) => v.max(0.0),
        None => safe_height * TOP_OFFSET_FRACTION,
    };
    let room = (safe_height - MODAL_EDGE_MARGIN - MODAL_MIN_HEIGHT_FIT).max(0.0);
    wanted.min(room)
}

/// The modal surface's height cap for one presentation, in DIPs.
///
/// `safe_height` is the SAFE viewport height — `viewport_size().height`
/// minus the top and bottom `safe_area_insets()`. A centered card keeps
/// [`MODAL_EDGE_MARGIN`] top and bottom; a top-anchored card keeps its
/// offset above and a margin below; a sheet takes
/// [`SHEET_MAX_HEIGHT_FRACTION`], so a strip of the page it is layered over
/// stays visible above it. Never below [`MODAL_MIN_HEIGHT_FIT`].
/// `top_offset` is [`ModalProps::top_offset`], read only by the `Top` arm.
///
/// This is the surface's border-box `max_height`: it includes the
/// surface's 1px border and, for a sheet, the bottom safe-area inset the
/// sheet carries as padding. A fixed header or footer belongs in
/// [`ModalProps::header`] / [`ModalProps::footer`]; this is for an app
/// sizing something else to the modal.
pub fn modal_max_height(
    presentation: ModalPresentation,
    safe_height: f32,
    top_offset: Option<f32>,
) -> f32 {
    match presentation {
        ModalPresentation::Centered => effective_modal_max_height(safe_height),
        ModalPresentation::Top => {
            let offset = resolve_top_offset(top_offset, safe_height);
            (safe_height - offset - MODAL_EDGE_MARGIN).max(MODAL_MIN_HEIGHT_FIT)
        }
        ModalPresentation::Sheet => {
            (safe_height * SHEET_MAX_HEIGHT_FRACTION).max(MODAL_MIN_HEIGHT_FIT)
        }
        // All of it: the surface fills the viewport rather than being
        // capped, and its insets are padding inside that height.
        ModalPresentation::FullScreen => safe_height,
    }
}

/// How far from its resting position the surface starts, and returns to as
/// it leaves (DIPs, positive = below). A centered card rises a little into
/// place; a top-anchored card DROPS a little into place, toward the edge it
/// hangs from (rising into a top anchor reads as overshooting it); a sheet
/// comes from off the screen, `travel` below. Under reduced motion nothing
/// moves: the surface fades where it rests.
fn enter_offset(presentation: ModalPresentation, reduced: bool, travel: f32) -> f32 {
    if reduced {
        return 0.0;
    }
    match presentation {
        ModalPresentation::Centered => CARD_SLIDE_PX,
        ModalPresentation::Top => -CARD_SLIDE_PX,
        ModalPresentation::FullScreen => SCREEN_SLIDE_PX,
        ModalPresentation::Sheet => travel,
    }
}

/// Whether the presentation fills the viewport, so every wrapper between
/// the placement container and the surface stretches instead of hugging
/// the surface.
fn fills_viewport(presentation: ModalPresentation) -> bool {
    matches!(presentation, ModalPresentation::FullScreen)
}

/// How long a [`Modal`] of this `presentation` keeps playing its exit after
/// `open` turns false, in milliseconds: a sheet slides out for longer than a
/// card or a full screen fades. For a caller that owns the modal's lifetime
/// (a navigator presenter) and must wait for the exit to finish.
pub fn modal_exit_ms(presentation: ModalPresentation) -> u32 {
    exit_hold_ms(presentation) as u32
}

/// How long `presence` keeps the portal mounted after `open` goes false:
/// the length of that presentation's exit. A sheet's slide takes
/// [`SHEET_EXIT_MS`]; a card's fade takes `EXIT_MS`.
fn exit_hold_ms(presentation: ModalPresentation) -> u64 {
    match presentation {
        ModalPresentation::Sheet => SHEET_EXIT_MS,
        ModalPresentation::Centered | ModalPresentation::Top | ModalPresentation::FullScreen => EXIT_MS,
    }
}

/// The placement container's style: which sheet lays the card out, plus
/// the safe-area padding (and, for `Top`, the offset) on the INLINE layer.
///
/// - `Centered`: centered in the safe rect — padded by every inset.
/// - `Top`: `justify_content: FlexStart`, padded by every inset, with the
///   resolved top offset added to the top padding. The card's top edge is
///   therefore `insets.top + offset` regardless of its height.
/// - `Sheet`: pinned to the bottom edge with no side padding (it may run to
///   the screen's edges on a phone), so only the TOP inset constrains it (it must not grow under the notch); the surface
///   itself carries the bottom inset as frame padding so its background
///   reaches the screen edge.
/// - `FullScreen`: no padding at all; the surface carries all four insets
///   as its own padding.
///
/// Insets/offset are viewport-derived continuous values — the INLINE layer,
/// not a `with_computed` keyed on them: inline stays premintable (the
/// computed layer forced this one node onto the live engine, a
/// `--premint-only` panic) and applies out of band. Pure so each arm is
/// testable without a backend.
fn placement_container_style(
    presentation: ModalPresentation,
    insets: EdgeInsets,
    safe_height: f32,
    top_offset: Option<f32>,
) -> StyleApplication {
    let (sheet, pad_t, pad_r, pad_b, pad_l) = match presentation {
        ModalPresentation::Centered => (
            center_container_sheet(),
            insets.top,
            insets.right,
            insets.bottom,
            insets.left,
        ),
        ModalPresentation::Top => (
            top_container_sheet(),
            insets.top + resolve_top_offset(top_offset, safe_height),
            insets.right,
            insets.bottom,
            insets.left,
        ),
        ModalPresentation::Sheet => (sheet_container_sheet(), insets.top, 0.0, 0.0, 0.0),
        // The surface carries every inset itself, so its background meets
        // all four edges.
        ModalPresentation::FullScreen => (full_screen_container_sheet(), 0.0, 0.0, 0.0, 0.0),
    };
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    StyleApplication::new(sheet).with_inline(StyleRules {
        padding_top: px(pad_t),
        padding_right: px(pad_r),
        padding_bottom: px(pad_b),
        padding_left: px(pad_l),
        ..Default::default()
    })
}

/// Fullscreen flex container that pins the card's TOP edge (the offset
/// rides the inline padding — see [`placement_container_style`]) and
/// centers it horizontally. The `Top` counterpart of
/// [`center_container_sheet`]: identical but for `justify_content`, so a
/// change in the card's height grows it downward instead of re-centering.
fn top_container_sheet() -> Rc<StyleSheet> {
    ModalTopContainerSheet::sheet()
}

stylesheet! {
    ModalTopContainerSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::FlexStart,
            width: Length::pct(100.0),
            height: Length::pct(100.0),
            overflow: Overflow::Visible,
        }
    }
}

/// Fullscreen flex container that pins the sheet to the BOTTOM edge and
/// stretches its wrappers to the full width (the surface is capped and
/// centered inside them). The sheet counterpart of
/// [`center_container_sheet`].
fn sheet_container_sheet() -> Rc<StyleSheet> {
    ModalSheetContainerSheet::sheet()
}

stylesheet! {
    ModalSheetContainerSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            // Stretch, not Center: the sheet's `width: 100%` needs a
            // definite width to resolve against, and a centered wrapper
            // would hug its content instead.
            align_items: AlignItems::Stretch,
            justify_content: JustifyContent::FlexEnd,
            width: Length::pct(100.0),
            height: Length::pct(100.0),
            overflow: Overflow::Visible,
        }
    }
}

/// Fullscreen flex container whose wrappers stretch on both axes, so a
/// [`ModalPresentation::FullScreen`] surface fills the viewport. Its
/// children (the avoider, the card layer, the animation view) take the
/// `*_fill` sheets below, which grow along the column.
fn full_screen_container_sheet() -> Rc<StyleSheet> {
    ModalFullScreenContainerSheet::sheet()
}

stylesheet! {
    ModalFullScreenContainerSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            justify_content: JustifyContent::FlexStart,
            width: Length::pct(100.0),
            height: Length::pct(100.0),
            overflow: Overflow::Visible,
        }
    }
}

/// Static sheet for the card's animation wrapper: starts at `opacity: 0` so
/// the card's first painted frame is invisible (the AnimatedValue fades it up
/// + slides it). Same first-frame-flicker reason as the `backdrop` slot's.
/// MUST be static (not in the surface's reactive width closure, which re-runs
/// on viewport change and would re-zero the alpha mid-animation). The AV binds
/// this view's `ViewHandle` (a pressable can't carry one), so it's a distinct
/// layer between the touch-consuming card pressable and the visible surface.
fn card_anim_sheet() -> Rc<StyleSheet> {
    ModalCardAnimSheet::sheet()
}

// The private Modal sheets are `stylesheet!` declarations, NOT ad-hoc
// closure sheets, and that choice is load-bearing for `--premint`: a
// Modal's styles first construct when it OPENS, and the premint dump's
// crawl mounts routes without opening anything — so a runtime-registered
// sheet here would get no build-time CSS and `--premint-only` would panic
// on the first open. The macro registers at LINK time, construction-
// independent (the `component_styles!` slots above register the same way).
stylesheet! {
    ModalCardAnimSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            // Centers a SHEET in the stretched wrappers once its width cap
            // (the surface slot's `max_width`) is narrower than the
            // viewport. A card's wrappers hug its px width, so it is a
            // no-op there.
            align_items: AlignItems::Center,
            opacity: 0.0,
        }
    }
}

/// Transparent full-fill pressable that sits inside the backdrop layer and
/// catches taps. (The scrim color + fade live on the parent layer view so a
/// single opacity animation fades the whole backdrop.)
fn backdrop_hit_sheet() -> Rc<StyleSheet> {
    ModalBackdropHitSheet::sheet()
}

stylesheet! {
    ModalBackdropHitSheet<()> {
        base(_t) {
            width: Length::pct(100.0),
            height: Length::pct(100.0),
        }
    }
}

/// Positioned wrapper around the card. On web, the absolutely-positioned
/// backdrop paints (and hit-tests) above any *static* sibling regardless of
/// DOM order, so the card needs to be positioned to sit on top. `position:
/// relative` via a plain base sheet emits reliably (the dynamic
/// `with_computed` layer drops `position`), and a positioned sibling that
/// comes later in DOM stacks above the earlier absolute backdrop. No-op on
/// native (z-order there follows insertion order, which already puts the
/// card on top).
fn card_layer_sheet() -> Rc<StyleSheet> {
    ModalCardLayerSheet::sheet()
}

stylesheet! {
    ModalCardLayerSheet<()> {
        base(_t) {
            position: Position::Relative,
            flex_direction: FlexDirection::Column,
        }
    }
}

/// The scroll_view that sits between the clipping frame and the body, sized
/// to its content up to the viewport cap (the cap is applied reactively as a
/// `max_height` at the call site).
///
/// `scroll_view` creation seeds the scroll node with `flex_grow:1 /
/// flex_basis:0` — the "fill a bounded parent" shape used when a scroll view
/// is a flex child of a fixed-size region (e.g. a screen). That shape is
/// WRONG for a modal: the surface is content-sized (auto height), so a
/// fill-parent scroller contributes 0 to the surface's intrinsic height and
/// the entire card collapses to 0×0 — the modal renders nothing but the
/// backdrop. Override to the "content-sized up to a cap, then scroll" shape:
///
/// - `flex_grow:0` + `flex_basis:auto` — the scroller sizes to its body's
///   content, so the surface (and card) size to it. A short modal hugs its
///   content instead of collapsing.
/// - `min_height:0` — paired with the scroll node's `overflow:scroll` (set by
///   `scroll_view`), this lets the reactive `max_height` cap clamp the
///   scroller BELOW its content height, so a modal taller than the viewport
///   scrolls internally instead of overflowing the screen.
/// - `flex_shrink:1` — with a fixed header/footer beside it, the surface's
///   cap is shared; the scroller is the only child that shrinks, so it gives
///   up exactly the sections' height and they stay in view.
///
/// Verified in runtime-layout (`regression_modal_scroller_content_sized_then_capped`,
/// `regression_modal_footer_outside_scroller_stays_in_view`).
/// MUST emit `flex_grow`/`flex_basis`/`min_height` to override the
/// `scroll_view` seed (`set_style` only writes the fields the sheet sets).
fn modal_scroll_sheet() -> Rc<StyleSheet> {
    ModalScrollSheet::sheet()
}

stylesheet! {
    ModalScrollSheet<()> {
        base(_t) {
            flex_grow: 0.0,
            flex_shrink: 1.0,
            flex_basis: Length::Auto,
            min_height: Length::Px(0.0),
            // The scroller is itself a column so its body child lays out
            // top-to-bottom and can grow past the visible region.
            flex_direction: FlexDirection::Column,
        }
    }
}

/// The keyboard avoider around the card. Its only job in the look is not to
/// clip the card's slide; see the module docs.
fn card_avoider_sheet() -> Rc<StyleSheet> {
    ModalCardAvoiderSheet::sheet()
}

stylesheet! {
    ModalCardAvoiderSheet<()> {
        base(_t) {
            overflow: Overflow::Visible,
            // The wrappers around the surface span the viewport under a
            // sheet, so they must not take taps: a tap beside a sheet
            // narrower than the screen reaches the scrim. The surface opts
            // back in (`pointer_events: Auto`, CSS inheritance on every
            // backend; on Android a non-clickable view passes the tap on
            // anyway).
            pointer_events: PointerEvents::None,
        }
    }
}

// The `FullScreen` counterparts of the avoider, card-layer, animation and
// scroller sheets: identical in role, but each GROWS along the column (and
// stretches across) so the surface fills the viewport instead of hugging
// its content. A wrapper that hugged would leave the surface content-sized
// and the footer floating mid-screen above a short form.

/// The avoider around a full-screen surface. It fills the container, and
/// its `Padding` keyboard avoidance pads its bottom by what the keyboard
/// covers, so everything inside ends at the keyboard's top edge.
fn card_avoider_fill_sheet() -> Rc<StyleSheet> {
    ModalCardAvoiderFillSheet::sheet()
}

stylesheet! {
    ModalCardAvoiderFillSheet<()> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_height: Length::Px(0.0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            overflow: Overflow::Visible,
            pointer_events: PointerEvents::None,
        }
    }
}

/// [`card_layer_sheet`], growing.
fn card_layer_fill_sheet() -> Rc<StyleSheet> {
    ModalCardLayerFillSheet::sheet()
}

stylesheet! {
    ModalCardLayerFillSheet<()> {
        base(_t) {
            position: Position::Relative,
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_height: Length::Px(0.0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
        }
    }
}

/// [`card_anim_sheet`], growing. Starts transparent for the same
/// first-frame reason.
fn card_anim_fill_sheet() -> Rc<StyleSheet> {
    ModalCardAnimFillSheet::sheet()
}

stylesheet! {
    ModalCardAnimFillSheet<()> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            min_height: Length::Px(0.0),
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Stretch,
            opacity: 0.0,
        }
    }
}

/// [`modal_scroll_sheet`] for a full-screen surface: the scroller takes
/// all the height the header and footer leave (`flex_grow: 1` from a zero
/// basis), so the footer sits at the bottom edge however short the body
/// is. No `max_height`: the surface's own height bounds it.
fn modal_scroll_fill_sheet() -> Rc<StyleSheet> {
    ModalScrollFillSheet::sheet()
}

stylesheet! {
    ModalScrollFillSheet<()> {
        base(_t) {
            flex_grow: 1.0,
            flex_shrink: 1.0,
            flex_basis: Length::Px(0.0),
            min_height: Length::Px(0.0),
            flex_direction: FlexDirection::Column,
        }
    }
}

/// The body of an unscrolled modal ([`ModalProps::scrolls`] `false`): it
/// grows into the column and may shrink below its content
/// (`min_height: 0`), so the content's own scroller is what gives way when
/// the surface reaches its cap. The slot's `flex_shrink: 0` is right only
/// inside a scroller.
fn unscrolled_body_rules() -> StyleRules {
    StyleRules {
        flex_grow: Some(Tokenized::Literal(1.0)),
        flex_shrink: Some(Tokenized::Literal(1.0)),
        min_height: Some(Tokenized::Literal(Length::Px(0.0))),
        ..Default::default()
    }
}

/// Fullscreen flex container that centers the card over the backdrop.
fn center_container_sheet() -> Rc<StyleSheet> {
    ModalCenterSheet::sheet()
}

stylesheet! {
    ModalCenterSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            align_items: AlignItems::Center,
            justify_content: JustifyContent::Center,
            width: Length::pct(100.0),
            height: Length::pct(100.0),
            overflow: Overflow::Visible,
        }
    }
}

/// Full opacity over a layer's transparent base, for an open that skips its
/// enter.
fn shown_rules() -> StyleRules {
    StyleRules { opacity: Some(Tokenized::Literal(1.0)), ..Default::default() }
}

/// A full-screen avoider's paint: the surface's background (with any
/// app restyle of the slot), so the padding it grows for the keyboard is
/// the surface, not a hole onto the page.
fn full_screen_avoider_rules(surface_look: &StyleApplication) -> StyleRules {
    StyleRules { background: runtime_core::resolve_style(surface_look).background.clone(), ..Default::default() }
}

/// A full-screen surface's viewport-derived rules: fill the column, square
/// and borderless, the safe-area insets as padding. The bottom inset
/// collapses under the keyboard (there is no home indicator to clear
/// there), and is stated even at zero: an unset padding leaves the native
/// view's last one in place. Pure so it is testable without a backend.
fn full_screen_surface_rules(insets: EdgeInsets, keyboard_h: f32) -> StyleRules {
    let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
    StyleRules {
        flex_grow: Some(Tokenized::Literal(1.0)),
        flex_shrink: Some(Tokenized::Literal(1.0)),
        width: Some(Tokenized::Literal(Length::pct(100.0))),
        // The slot's 560 / 320 caps are a card's; a screen has neither.
        max_width: Some(Tokenized::Literal(Length::pct(100.0))),
        min_width: px(0.0),
        min_height: px(0.0),
        overflow: Some(Overflow::Hidden),
        padding_top: px(insets.top),
        padding_right: px(insets.right),
        padding_bottom: px((insets.bottom - keyboard_h).max(0.0)),
        padding_left: px(insets.left),
        border_top_left_radius: px(0.0),
        border_top_right_radius: px(0.0),
        border_bottom_left_radius: px(0.0),
        border_bottom_right_radius: px(0.0),
        border_top_width: Some(Tokenized::Literal(0.0)),
        border_right_width: Some(Tokenized::Literal(0.0)),
        border_bottom_width: Some(Tokenized::Literal(0.0)),
        border_left_width: Some(Tokenized::Literal(0.0)),
        // Re-enables hits under the avoider's `none`.
        pointer_events: Some(PointerEvents::Auto),
        ..Default::default()
    }
}

/// Renders a centered viewport overlay: one fullscreen portal holding a
/// fading dimming backdrop and a themed, viewport-capped, scrollable
/// surface that fades and slides in. Dismissal is delegated to the host
/// via `on_dismiss`/`on_backdrop_press`.
#[component]
pub fn Modal(props: ModalProps) -> Element {
    // A press inside often closes the modal; work it starts keeps its reply
    // while whatever opened the modal stays (see `mark_overlay`). Here for a
    // modal an `if` removes whole; again in `build_overlay` for one whose
    // `open` turns false, where only the content leaves.
    runtime_core::mark_overlay();
    let test_id = props.test_id;
    let open = props.open;
    let content = props.content;
    let header = props.header;
    let footer = props.footer;
    let on_dismiss = props.on_dismiss;
    let on_backdrop_press = props.on_backdrop_press;
    let on_back = props.on_back;
    // Armed only for a modal built open, so a later first open still animates.
    let at_rest = Rc::new(std::cell::Cell::new(
        props.mount_at_rest && runtime_core::untrack(|| open.get()),
    ));
    // `dismissable`, `width` and `presentation` drive STRUCTURE (the
    // backdrop handler, the surface geometry, the container and the
    // animation distance), so each is read ONCE PER OPEN, inside `build`,
    // and holds until that open's exit finishes. Not once per Modal: a
    // Modal is usually built with its screen while closed, and a value that
    // depends on the viewport (a breakpoint-chosen presentation) is still
    // the pre-measure seed there on a cold Android boot (the viewport is 0
    // until the first layout pass), so a read at build would pin a tablet's
    // `Top` card as a phone `Sheet`. Not live either: a change while open
    // would rebuild the overlay and drop the content's state.
    let dismissable = props.dismissable;
    let width = props.width;
    let presentation = props.presentation;
    // `presence`'s exit hold is fixed when the Modal is built, so it can't
    // follow a per-open presentation. A fixed presentation gets its own
    // hold; one that can change gets the longest (a card's portal then
    // stays mounted, invisible, `SHEET_EXIT_MS - EXIT_MS` after its fade —
    // unmounting a sheet at a card's hold would cut its slide off halfway
    // down).
    let exit_hold_ms = match &presentation.live() {
        LiveValue::Static(p) => exit_hold_ms(*p),
        LiveValue::Dynamic(_) => SHEET_EXIT_MS.max(EXIT_MS),
    };
    // Read LIVE (inside the container/surface style closures), unlike the
    // per-open reads above: it moves the card but changes no structure.
    let top_offset = props.top_offset;
    let sheet_slide = props.sheet_slide;
    let scrolls = props.scrolls;
    let fill = props.fill;
    let max_height = props.max_height;
    let sheet_height = props.sheet_height;
    let accessibility_label = props.accessibility_label;
    let styles = props.styles;

    // `presence` keeps the portal mounted through the EXIT window, then truly
    // unmounts it — so a closed modal leaves the tree on every backend (no
    // blocking, no focus trap), and `trap_focus(true)` is safe again. `build`
    // is re-run on each open, so the body content + its state are rebuilt
    // fresh (`content` is a closure, not an owned `Vec`, precisely so it can
    // be reconstructed). The visual fade/slide stays on `AnimatedValue`s bound
    // to the inner real views — presence's own opacity/translate no-op on a
    // *portal* child (see the module docs), so we only use presence for the
    // mount/unmount TIMING and drive the animation ourselves, now
    // bidirectionally via an effect that reads `open`.
    let build = {
        let open = open.clone();
        // `presence` builds its child untracked, so these reads take the
        // values current at this open without subscribing anything.
        move || build_overlay(
            ModalParts {
                test_id,
                header: header.build(),
                content: (content.0)(),
                footer: footer.build(),
                scrolls,
                fill,
                max_height: max_height.clone(),
                sheet_height: sheet_height.clone(),
                label: accessibility_label.clone(),
                on_back: on_back.clone().filter(|_| dismissable.get()),
                at_rest: at_rest.replace(false),
            },
            open.clone(),
            on_dismiss.clone(),
            on_backdrop_press.clone(),
            dismissable.get(),
            width.get(),
            presentation.get(),
            top_offset.clone(),
            styles.clone(),
            sheet_slide.clone(),
        )
    };

    presence(build)
        .present(move || open.get())
        // Timing-only exit: hold the portal mounted so the animate-out
        // (driven inside `build`) can play, then unmount. The PresenceState
        // is a no-op on the portal child; the visual lives on the inner
        // views.
        .exit(PresenceAnim::new(PresenceState::default(), exit_hold_ms as u32, Easing::EaseIn))
        .into_element()
}

/// Build the full modal overlay for one open cycle. Called fresh by
/// `presence` on each open, so all animators/effect/content are recreated.
#[allow(clippy::too_many_arguments)]
fn build_overlay(
    parts: ModalParts,
    open: Reactive<bool>,
    on_dismiss: Option<Rc<dyn Fn()>>,
    on_backdrop_press: Option<Rc<dyn Fn()>>,
    dismissable: bool,
    desired: f32,
    presentation: ModalPresentation,
    top_offset: Reactive<Option<f32>>,
    styles: ModalSlotStyles,
    // App-owned slide animator, or `None` to make our own — see
    // [`ModalProps::sheet_slide`].
    sheet_slide: Option<AnimatedValue<f32>>,
) -> Element {
    runtime_core::mark_overlay();
    let at_rest = parts.at_rest;
    let sheet_height = parts.sheet_height.clone();
    let DismissRouting { backdrop: backdrop_handler, platform: platform_dismiss } =
        DismissRouting::resolve(on_dismiss, on_backdrop_press, dismissable);

    // Bidirectional animators: bound to the inner views, then driven by an
    // effect reading `open` — animate IN on open, OUT on close. The backdrop
    // fades only (no slide → no hard dark edge sweep); the card fades + slides;
    // a sheet slides only.
    // A full-screen surface has no scrim: the layer stays in the tree (one
    // structure for every presentation) but is never faded up, and the
    // opaque surface covers its tap target.
    let scrim_to = if fills_viewport(presentation) { 0.0 } else { 1.0 };
    let backdrop_ref: Ref<ViewHandle> = Ref::new();
    let bd_opacity = AnimatedValue::new(if at_rest { scrim_to } else { 0.0_f32 });
    bd_opacity.bind(backdrop_ref, AnimProp::Opacity);
    let surface_ref: Ref<ViewHandle> = Ref::new();
    let card_opacity = AnimatedValue::new(if at_rest { 1.0 } else { 0.0_f32 });
    card_opacity.bind(surface_ref, AnimProp::Opacity);
    let is_sheet = matches!(presentation, ModalPresentation::Sheet);
    // Off the screen for a sheet: its own height once it has one, and past
    // the keyboard that is holding it up.
    let travel = move || {
        runtime_core::untrack(|| {
            let height = laid_out_height(surface_ref).unwrap_or_else(|| {
                sheet_travel(modal_room(ModalPresentation::Sheet, viewport_size().get().height), sheet_height.get())
            });
            height + runtime_core::keyboard_inset().get().height
        })
    };
    let slide_from = enter_offset(presentation, runtime_core::untrack(|| reduce_motion().get()), travel());
    let slide_start = if at_rest { 0.0 } else { slide_from };
    // An app-supplied animator outlives the open cycle (the app owns it), so
    // it still holds wherever the last exit left it. Reset BEFORE the bind:
    // `bind` re-applies the current value once the mount fills the ref, so
    // setting first is what stops a second open from starting a full
    // sheet-height below the screen.
    let card_slide = match sheet_slide {
        Some(av) => {
            av.set(slide_start);
            av
        }
        None => AnimatedValue::new(slide_start),
    };
    card_slide.bind(surface_ref, AnimProp::TranslateY);
    // Scope-adopted by the presence-mounted subtree: freed when presence
    // unmounts after exit. No `mem::forget`.
    let arrived = Rc::new(std::cell::Cell::new(at_rest));
    effect!({
        let is_open = open.get();
        let reduced = runtime_core::untrack(|| reduce_motion().get());
        let slides = is_sheet && !reduced;
        let (curve, enter_ms, exit_ms) =
            if slides { (SHEET_CURVE, SHEET_ENTER_MS, SHEET_EXIT_MS) } else { (Easing::EaseOut, ENTER_MS, EXIT_MS) };
        let tween = move |target, ms| TweenTo::new(target, Duration::from_millis(ms)).curve(curve);
        if is_open {
            bd_opacity.animate(tween(scrim_to, enter_ms));
            if slides && !arrived.get() && frames_run() {
                // Unseen until the first frame, when it has been laid out:
                // only then is its own height known, and a sheet that starts
                // from further down comes in late and faster than the curve.
                // Placed before it is made opaque, so it is never drawn in
                // its resting place first.
                let (arrived, slide, opacity) = (arrived.clone(), card_slide.clone(), card_opacity.clone());
                let first_frame = after_animation_frame(move || {
                    arrived.set(true);
                    slide.set(travel());
                    opacity.set(1.0);
                    slide.animate(tween(0.0, enter_ms));
                });
                on_cleanup(move || drop(first_frame));
            } else {
                card_opacity.animate(tween(1.0, enter_ms));
                card_slide.animate(tween(0.0, enter_ms));
            }
        } else {
            bd_opacity.animate(tween(0.0, exit_ms));
            card_slide.animate(tween(enter_offset(presentation, reduced, travel()), exit_ms));
            // A sheet LEAVES BY ITS EDGE at full opacity: fading as it goes
            // reads as "it disappeared", not "it went back".
            if !slides {
                card_opacity.animate(tween(0.0, exit_ms));
            }
        }
    });

    assemble_overlay(
        parts,
        backdrop_ref,
        surface_ref,
        backdrop_handler,
        desired,
        presentation,
        top_offset,
        platform_dismiss,
        &styles,
    )
}

/// Where the modal's two dismissal gestures go.
struct DismissRouting {
    /// The backdrop tap: `on_backdrop_press` if set, else `on_dismiss`
    /// when dismissable, else inert.
    backdrop: Option<Rc<dyn Fn()>>,
    /// The platform gesture — Escape on web/desktop, the back key on
    /// Android: `on_dismiss` when dismissable. Gating only the backdrop on
    /// the flag would let a non-dismissable modal close on Escape.
    ///
    /// A non-dismissable modal hands the portal a handler that does
    /// nothing rather than none: the Android overlay attaches its back-key
    /// listener (which consumes the key) only when the portal has a
    /// handler, and without one the back key falls through to the
    /// Activity and pops the navigator screen UNDER the modal. The
    /// gesture is swallowed, not routed.
    platform: Option<Rc<dyn Fn()>>,
}

impl DismissRouting {
    fn resolve(
        on_dismiss: Option<Rc<dyn Fn()>>,
        on_backdrop_press: Option<Rc<dyn Fn()>>,
        dismissable: bool,
    ) -> Self {
        if dismissable {
            Self { backdrop: on_backdrop_press.or_else(|| on_dismiss.clone()), platform: on_dismiss }
        } else {
            Self { backdrop: on_backdrop_press, platform: Some(Rc::new(|| {})) }
        }
    }
}

/// The author's sections for one open cycle: the scrolling `content` and
/// the optional fixed `header` / `footer` around it.
struct ModalParts {
    test_id: crate::testing::Id,
    header: Option<Element>,
    content: Element,
    footer: Option<Element>,
    /// The content sits in the modal's scroller; `false` lays it in the
    /// surface's column unscrolled ([`ModalProps::scrolls`]).
    scrolls: bool,
    /// The surface is as tall as its cap ([`ModalProps::fill`]).
    fill: bool,
    /// The author's lower cap ([`ModalProps::max_height`]).
    max_height: Reactive<Option<f32>>,
    /// The height a sheet holds ([`ModalProps::sheet_height`]).
    sheet_height: Reactive<Option<f32>>,
    /// The dialog's accessible name ([`ModalProps::accessibility_label`]).
    label: Reactive<Option<String>>,
    /// The system Back alone ([`ModalProps::on_back`]).
    on_back: Option<Rc<dyn Fn()>>,
    /// This open starts in its resting place ([`ModalProps::mount_at_rest`]):
    /// the scrim and card state full opacity in their styles, so the first
    /// painted frame already has them.
    at_rest: bool,
}

impl ModalParts {
    /// Just a scrolling body, no fixed sections.
    #[cfg(test)]
    fn body(content: Element) -> Self {
        Self {
            test_id: None,
            header: None,
            content,
            footer: None,
            scrolls: true,
            fill: false,
            max_height: Reactive::Static(None),
            sheet_height: Reactive::Static(None),
            label: Reactive::Static(None),
            on_back: None,
            at_rest: false,
        }
    }
}

/// The surface's height cap with the author's [`ModalProps::max_height`]
/// applied: it lowers a card's cap; a sheet and the whole screen keep
/// theirs.
fn author_capped(presentation: ModalPresentation, cap: f32, asked: Option<f32>) -> f32 {
    match presentation {
        ModalPresentation::Centered | ModalPresentation::Top => asked.map_or(cap, |a| cap.min(a)),
        ModalPresentation::Sheet | ModalPresentation::FullScreen => cap,
    }
}

/// Pure structural assembly of the modal portal (backdrop + scrollable card +
/// safe-area centering container) — no animators/effect, so it can be built
/// WITHOUT a reactive scope (the `regression_modal_card_layer_consumes_touches`
/// test exercises it directly). The animator refs are passed in, already bound
/// by [`build_overlay`].
#[allow(clippy::too_many_arguments)]
fn assemble_overlay(
    parts: ModalParts,
    backdrop_ref: Ref<ViewHandle>,
    surface_ref: Ref<ViewHandle>,
    backdrop_handler: Option<Rc<dyn Fn()>>,
    desired: f32,
    presentation: ModalPresentation,
    top_offset: Reactive<Option<f32>>,
    on_dismiss: Option<Rc<dyn Fn()>>,
    styles: &ModalSlotStyles,
) -> Element {
    let ModalParts { test_id, header, content, footer, scrolls, fill, max_height, sheet_height, label, on_back, at_rest } = parts;
    // Backdrop layer: a full-bleed view (scrim color) that fades, with a
    // transparent pressable inside catching taps.
    let backdrop = {
        let h = backdrop_handler.clone();
        let hit = runtime_core::pressable(Vec::new(), move || {
            if let Some(h) = &h {
                h();
            }
        })
        .with_style(StyleApplication::new(backdrop_hit_sheet()))
        // Not a button to assistive tech: Escape, back and the dialog's
        // own close dismiss it there.
        .a11y_hidden(true)
        .into_element();
        let look = ModalStyles::backdrop().overridden(styles.backdrop.as_ref());
        // A full-screen surface has no scrim to show at rest.
        let look = if at_rest && !fills_viewport(presentation) {
            look.into_style_application().with_inline_merged(shown_rules()).into_style_prop()
        } else {
            look.into_style_prop()
        };
        runtime_core::view(vec![hit])
            .with_style(look)
            .bind(backdrop_ref)
            .into_element()
    };

    // Card: the `surface` slot + viewport-capped width AND height. The
    // frame carries the look (bg, radius, border, shadow); the padding is
    // the inner `body` slot's, so it lives *inside* the scroller. `overflow:
    // hidden` clips the scroll content to the rounded corners. Inside the
    // frame, a content-sized `scroll_view` (see `modal_scroll_sheet`) takes
    // up to the capped height and scrolls its single body child when the
    // content is taller than the cap.
    //
    // A content-shorter-than-the-cap modal stays content-sized: `max_height`
    // is a max, not a fixed height, and the scroll_view only scrolls when its
    // child overflows. The visible surface itself carries NO animator — the
    // fade/slide live on a dedicated `anim_view` wrapper below whose static
    // `opacity: 0` sheet makes the first painted frame invisible (see
    // `card_anim_sheet`).
    let viewport = viewport_size();

    // The content closure yields one Element (a `ui! { … }` block — multi-node
    // blocks are view-wrapped by the macro). Wrap it in the padded, column body
    // view. Inter-item spacing is the content's own concern (wrap it in a
    // `Stack` for a gap); the body supplies padding + scroll behavior.
    let body_look = ModalStyles::body().overridden(styles.body.as_ref());
    let body = if scrolls {
        runtime_core::view(vec![content]).with_style(body_look).into_element()
    } else {
        // Unscrolled, the body is the column's flexible middle: it takes
        // the room the fixed sections leave and gives it to the content,
        // which clamps its own scroller in it. Merged, not set: the inline
        // layer already holds the app's `body` restyle.
        let body_look = body_look.into_style_application();
        runtime_core::view(vec![content])
            .with_style(move || body_look.clone().with_inline_merged(unscrolled_body_rules()))
            .into_element()
    };
    // The scroller carries the viewport-derived height cap. It sizes to its
    // body's content (so a short modal hugs its content) until it hits
    // `max_height`, then `overflow:scroll` takes over. Reactive so the cap
    // tracks orientation / split-view resizes, mirroring the surface width.
    let viewport_for_scroll = viewport_size();
    let top_offset_for_scroll = top_offset.clone();
    let asked_for_scroll = max_height.clone();
    let is_sheet = matches!(presentation, ModalPresentation::Sheet);
    let set_height_for_scroll = sheet_height.clone();
    let scroll_style = move || {
        // A surface of definite height: the scroller takes what the fixed
        // sections leave.
        if fills_viewport(presentation) || fill || (is_sheet && set_height_for_scroll.get().is_some()) {
            return StyleApplication::new(modal_scroll_fill_sheet());
        }
        // Cap to the SAFE height: subtract the top + bottom safe-area
        // insets so a maximally-tall modal can't grow under the notch /
        // Dynamic Island / home indicator (the centering container also
        // pads by the insets — both are needed; see the overlay below).
        let avail_h = modal_room(presentation, viewport_for_scroll.get().height);
        // Same cap the surface uses, or the scroller would want to be
        // taller than the frame that clips it and the overflow would be
        // clipped instead of scrolled.
        let max_h = author_capped(
            presentation,
            modal_max_height(presentation, avail_h, top_offset_for_scroll.get()),
            asked_for_scroll.get(),
        );
        // Measured from the live viewport — continuous, so inline.
        StyleApplication::new(modal_scroll_sheet())
            .with_inline(StyleRules { max_height: Some(Tokenized::Literal(Length::Px(max_h))), ..Default::default() })
    };
    // Unscrolled, the same geometry without the scrolling.
    let scroller = if !scrolls {
        runtime_core::view(vec![body]).with_style(scroll_style).into_element()
    } else {
        runtime_core::primitives::scroll_view::scroll_view(vec![body])
            // No spring when there is nothing to scroll.
            //
            // The framework turns `alwaysBounce*` on for every scroller it
            // makes, so that a short PAGE still feels live. A modal is the
            // other case: it is sized to its content and capped, so the
            // usual state is content that fits — and a surface that
            // rubber-bands under the finger says "this scrolls" when it
            // does not. On a SHEET it says something worse, because a
            // downward drag on a sheet is the gesture a reader expects to
            // dismiss it: the bounce reads as that gesture failing.
            //
            // `bounces` itself is untouched, so a modal whose content is
            // genuinely taller than the cap still springs at its ends the
            // way everything else on the platform does.
            .always_bounce(false)
            .with_style(scroll_style)
            .into_element()
    };

    // The surface is a column of `[header?, scroller, footer?]`. The fixed
    // sections never shrink (their slots carry `flex_shrink: 0`); the
    // scroller does (`modal_scroll_sheet`), so when the surface hits its
    // `max_height` the scroller alone gives up height and scrolls. With
    // neither section set the surface holds the scroller alone, in every
    // presentation. A sheet grabber is the app's to build — see
    // [`ModalProps::sheet_slide`].
    let header = header.map(|h| {
        runtime_core::view(vec![h])
            .with_style(ModalStyles::header().overridden(styles.header.as_ref()))
            .into_element()
    });
    let footer = footer.map(|f| {
        runtime_core::view(vec![f])
            .with_style(ModalStyles::footer().overridden(styles.footer.as_ref()))
            .into_element()
    });
    let top_offset_for_surface = top_offset.clone();
    let surface_style = ModalStyles::surface()
        .inline_with(move || {
            let vp = viewport.get();
            // Cap width/height to the SAFE rect (subtract the horizontal /
            // vertical safe-area insets) so the card fits inside the notch /
            // home-indicator-free region. Mirrors the scroller's height cap.
            let insets = safe_area_insets().get();
            if fills_viewport(presentation) {
                return full_screen_surface_rules(insets, runtime_core::keyboard_inset().get().height);
            }
            let room = modal_room(presentation, vp.height);
            let set_h = sheet_height.get().filter(|_| is_sheet).map(|asked| set_sheet_height(asked, room));
            let max_h = set_h.unwrap_or_else(|| {
                author_capped(
                    presentation,
                    modal_max_height(presentation, room, top_offset_for_surface.get()),
                    max_height.get(),
                )
            });
            // A card is width-capped and centered; a sheet takes the
            // viewport's width up to the surface slot's `max_width`, centered
            // by the animation wrapper (`card_anim_sheet`).
            let width = match presentation {
                ModalPresentation::Centered | ModalPresentation::Top => Length::Px(effective_modal_width(
                    desired,
                    vp.width - insets.left - insets.right,
                )),
                ModalPresentation::Sheet | ModalPresentation::FullScreen => Length::pct(100.0),
            };
            // A sheet meets the bottom edge, so its lower corners are square
            // and its background runs UNDER the home indicator while its
            // content stops above it (the bottom inset becomes frame padding
            // rather than being subtracted from the surface).
            let (bottom_radius, pad_bottom) = match presentation {
                ModalPresentation::Centered | ModalPresentation::Top => (None, 0.0),
                // Under the keyboard there is no home indicator to clear.
                ModalPresentation::Sheet | ModalPresentation::FullScreen => (
                    Some(Tokenized::Literal(Length::Px(0.0))),
                    (insets.bottom - runtime_core::keyboard_inset().get().height).max(0.0),
                ),
            };
            // The `surface` slot carries `max_width: 560` as the THEME's
            // default cap, and a max-width beats `width` in every layout engine — so
            // an inline `width` alone could never exceed 560 and
            // `ModalProps::width = 1200` was silently a no-op (#109). For a
            // card the author's width, already viewport-capped by
            // `effective_modal_width`, IS the cap: pin `max_width` to it.
            // A sheet keeps the slot's cap: full width on a phone, a
            // phone-width sheet centered at the bottom of a tablet.
            let max_width = match presentation {
                ModalPresentation::Centered | ModalPresentation::Top => Some(Tokenized::Literal(width.clone())),
                ModalPresentation::Sheet | ModalPresentation::FullScreen => None,
            };
            StyleRules {
                width: Some(Tokenized::Literal(width)),
                max_width,
                max_height: Some(Tokenized::Literal(Length::Px(max_h))),
                // A filling surface is its cap tall, so its content has a
                // definite height to lay out against.
                height: (fill || set_h.is_some()).then_some(Tokenized::Literal(Length::Px(max_h))),
                // Clip the scroll content to the frame's rounded corners.
                overflow: Some(Overflow::Hidden),
                // A sheet always states its inset, zero included: an unset
                // padding leaves the native view's last one in place, so
                // the inset dropped under the keyboard would stay.
                padding_bottom: (pad_bottom > 0.0 || matches!(presentation, ModalPresentation::Sheet))
                    .then(|| Tokenized::Literal(Length::Px(pad_bottom))),
                border_bottom_left_radius: bottom_radius.clone(),
                border_bottom_right_radius: bottom_radius,
                // Re-enables hits under the avoider's `none`.
                pointer_events: Some(PointerEvents::Auto),
                ..Default::default()
            }
        })
        // The author's per-instance surface override resolves last, on top
        // of the viewport-derived caps.
        .overridden(styles.surface.as_ref());
    let surface_children: Vec<Element> =
        header.into_iter().chain(Some(scroller)).chain(footer).collect();
    // The surface is a `pressable` (no-op handler), NOT a plain `view`, so
    // a tap that lands on the card is CONSUMED here and does not fall
    // through to the backdrop beneath. On iOS/web the topmost view at a
    // point wins hit-testing anyway, but on Android a non-clickable
    // `ViewGroup` returns `false` from `onTouchEvent` and `FrameLayout`
    // keeps dispatching to the earlier (lower) backdrop child, whose
    // pressable consumes the tap and dismisses the modal. Children-first
    // dispatch still delivers taps on the card's own interactive
    // descendants (buttons, inputs) to them; only the card's empty regions
    // are swallowed here.
    //
    // It is the SURFACE, not a wrapper, because the wrappers span the
    // viewport under a sheet: the consuming box must be exactly the visible
    // one, or the scrim beside a centered sheet goes dead.
    //
    // To assistive tech it is the dialog, named by `label`: without the
    // role a pressable reads as a button.
    let mut surface = runtime_core::pressable(surface_children, || {}).with_style(surface_style).a11y_role(Role::Dialog);
    match label.live() {
        LiveValue::Static(Some(label)) => surface = surface.a11y_label(label),
        LiveValue::Static(None) => {}
        LiveValue::Dynamic(label) => surface = surface.a11y_label(move || label().unwrap_or_default()),
    }
    let surface = surface.into_element();

    // Animation wrapper: the fade + translateY slide live on this real
    // `view` (`ViewHandle`), driven by `card_opacity`/`card_slide` (bound +
    // animated by the effect above). Its static `opacity: 0` base
    // (`card_anim_sheet`) keeps the first painted frame invisible, flicker-free.
    let fills = fills_viewport(presentation);
    let anim_look = StyleApplication::new(if fills { card_anim_fill_sheet() } else { card_anim_sheet() });
    let anim_look = if at_rest { anim_look.with_inline(shown_rules()) } else { anim_look };
    let anim_view = runtime_core::view(vec![surface])
        .with_style(anim_look)
        .bind(surface_ref)
        .into_element();

    // Positioned wrapper so the card stacks above the absolute backdrop on
    // web (see `card_layer_sheet`). It takes no taps (it inherits the
    // avoider's `none`); the surface does.
    let card = runtime_core::view(vec![anim_view])
        .with_style(StyleApplication::new(if fills { card_layer_fill_sheet() } else { card_layer_sheet() }))
        .into_element();
    // Keep the card clear of the soft keyboard (a form in a modal). A portal
    // mounts outside the app root, so an app-level `keyboard_avoiding_view`
    // can't reach it — the modal brings its own. `Translate` around the CARD
    // only: it lifts by just what the card itself overlaps (a centered card a
    // little, a bottom sheet by the keyboard's height), nothing re-lays out,
    // and the dimming backdrop stays put.
    //
    // A full-screen surface takes `Padding` instead: lifted by the
    // keyboard's height, its header would leave the top of the screen.
    // Padded, the avoider's content area ends at the keyboard, the
    // scroller between header and footer gives up the height, and the
    // footer sits on the keyboard.
    //
    // The padding the keyboard adds sits OUTSIDE the surface, so a
    // full-screen avoider paints it in the surface's own background: on
    // iOS Safari the measured keyboard includes the translucent accessory
    // bar and URL pill above it, and an unpainted strip there shows the
    // page under the modal (LumiTask #504). Painted, the surface reads as
    // filling the whole screen while its content ends at the keyboard.
    let (avoid, avoider_style) = if fills {
        let surface_look = ModalStyles::surface().overridden(styles.surface.as_ref()).into_style_application();
        (runtime_core::KeyboardAvoidBehavior::Padding, Some(surface_look))
    } else {
        (runtime_core::KeyboardAvoidBehavior::Translate, None)
    };
    let card = runtime_core::keyboard_avoiding_view(vec![card])
        .behavior(avoid)
        .with_style(move || match &avoider_style {
            Some(surface_look) => StyleApplication::new(card_avoider_fill_sheet())
                .with_inline(full_screen_avoider_rules(surface_look)),
            None => StyleApplication::new(card_avoider_sheet()),
        })
        .into_element();

    // One fullscreen portal: backdrop (behind) + card as siblings in a
    // placement container (centered, top-anchored or bottom-pinned).
    // `backdrop(None)` because we supply our own backdrop child; Escape/back
    // routes to `on_dismiss` (`None` for a non-dismissable modal, see
    // `DismissRouting`).
    let viewport_for_container = viewport_size();
    let backdrop = crate::testing::tag(backdrop, crate::testing::part(test_id, "backdrop"));
    let card = crate::testing::tag(card, crate::testing::part(test_id, "panel"));
    let mut overlay = runtime_core::overlay(vec![backdrop, card])
        .placement(ViewportPlacement::FullScreen)
        .backdrop(BackdropMode::None)
        // Place the card within the SAFE rect, not the full window: pad the
        // fullscreen placement container by the platform safe-area insets
        // (see `placement_container_style` for the per-presentation arms).
        // This is what guarantees the card clears the notch / Dynamic Island /
        // home indicator even when the insets are asymmetric (centering in the
        // full window would leave the card under the larger inset). The
        // dimming backdrop is `position: absolute; inset: 0`, which resolves
        // against the container's PADDING box — so it still fills the whole
        // window (verified in runtime-layout); only the card is constrained.
        // On Android that same pinned-to-every-edge shape is what makes the
        // backend extend it past the system bars.
        // Reactive: orientation flips / sheet adaptations re-fire
        // `safe_area_insets()`. Insets are ZERO where no observer is wired
        // (web today), degrading to the previous full-window centering.
        .with_style(move || {
            let insets = safe_area_insets().get();
            // Only `Top` needs the safe height (its offset is a fraction of
            // it) and its offset; the other arms don't subscribe to them.
            let (safe_h, requested) = match presentation {
                ModalPresentation::Top => (
                    viewport_for_container.get().height - insets.top - insets.bottom,
                    top_offset.get(),
                ),
                _ => (0.0, None),
            };
            placement_container_style(presentation, insets, safe_h, requested)
        })
        .trap_focus(true);
    if let Some(d) = on_dismiss {
        overlay = overlay.on_dismiss(move || (d)());
    }
    if let Some(back) = on_back {
        overlay = overlay.on_back(move || (back)());
    }
    crate::testing::tag(runtime_core::IntoElement::into_element(overlay), test_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, P, TStyle};
    use idea_theme::testing::with_test_world;
    use idea_theme::theme::{install_idea_theme, light_theme};
    use runtime_core::resolve_style;

    #[test]
    fn props_default_is_dismissable_with_default_width() {
        with_test_world(|| {
            let p = ModalProps::default();
            assert!(p.dismissable.get());
            assert!(p.styles.backdrop.is_none());
            assert!(p.on_backdrop_press.is_none());
            assert_eq!(p.width.get(), DEFAULT_MODAL_WIDTH);
    });
    }

    #[test]
    fn width_unclamped_when_viewport_has_room() {
        with_test_world(|| {
            assert_eq!(effective_modal_width(520.0, 1280.0), 520.0);
            assert_eq!(effective_modal_width(440.0, 1280.0), 440.0);
    });
    }

    #[test]
    fn regression_width_caps_to_viewport_on_a_phone() {
        with_test_world(|| {
            // The bug: a 520-wide surface centered on a 393pt phone overflowed
            // ~63pt off each edge because `max_width: 100%` didn't clamp against
            // the auto-sized portal wrapper on the native backends. The cap must
            // bring it to viewport - 2*margin so it fits with breathing room.
            let eff = effective_modal_width(520.0, 393.0);
            assert_eq!(eff, 393.0 - MODAL_EDGE_MARGIN * 2.0);
            assert!(eff < 393.0, "surface must fit within the viewport");
    });
    }

    #[test]
    fn width_never_shrinks_below_min_fit_on_tiny_viewports() {
        with_test_world(|| {
            let eff = effective_modal_width(520.0, 300.0);
            assert_eq!(eff, MODAL_MIN_FIT);
    });
    }

    #[test]
    fn max_height_caps_to_viewport_minus_margin() {
        with_test_world(|| {
            // A roomy phone in portrait: the surface may grow to the viewport
            // height minus the top+bottom margin, then scroll past that.
            let h = effective_modal_max_height(852.0);
            assert_eq!(h, 852.0 - MODAL_EDGE_MARGIN * 2.0);
            assert!(h < 852.0, "the surface must fit within the viewport height");
    });
    }

    #[test]
    fn regression_tall_modal_caps_to_viewport_height() {
        with_test_world(|| {
            // The bug: `ModalStyle` capped WIDTH (`max_width: 560`) but never
            // height, so a modal whose content was taller than the screen ran
            // off the top and bottom edges with no way to reach the clipped
            // parts. The height cap brings it to viewport - 2*margin so it fits;
            // the internal scroll_view then reaches the overflow.
            let short_viewport = 500.0;
            let h = effective_modal_max_height(short_viewport);
            assert_eq!(h, short_viewport - MODAL_EDGE_MARGIN * 2.0);
            assert!(h < short_viewport);
    });
    }

    #[test]
    fn max_height_never_shrinks_below_min_on_tiny_viewports() {
        with_test_world(|| {
            // A very short viewport (e.g. a landscape phone) still leaves a
            // usable, scrollable surface rather than collapsing to a sliver.
            let h = effective_modal_max_height(150.0);
            assert_eq!(h, MODAL_MIN_HEIGHT_FIT);
    });
    }

    /// Regression (CrewForge): `dismissable = false` with an
    /// `on_dismiss` still closed on Escape. The flag only gated the
    /// backdrop; `on_dismiss` went to the portal unconditionally, and the
    /// web portal installs its Escape listener whenever it has one.
    #[test]
    fn regression_non_dismissable_modal_ignores_escape() {
        let hits = Rc::new(std::cell::Cell::new(0));
        let h = hits.clone();
        let dismiss: Rc<dyn Fn()> = Rc::new(move || h.set(h.get() + 1));

        let r = DismissRouting::resolve(Some(dismiss.clone()), None, false);
        // The portal still gets a handler, so Android consumes the back
        // key instead of popping the screen under the modal...
        (r.platform.expect("the gesture is swallowed, not passed through"))();
        // ...but it never reaches `on_dismiss`.
        assert_eq!(hits.get(), 0, "Escape/back must not reach on_dismiss");
        assert!(r.backdrop.is_none(), "the backdrop is inert");

        // An explicit backdrop handler still fires on a non-dismissable one.
        let press: Rc<dyn Fn()> = Rc::new(|| {});
        let r = DismissRouting::resolve(Some(dismiss.clone()), Some(press), false);
        assert!(r.backdrop.is_some());

        // Dismissable: both gestures dismiss.
        let r = DismissRouting::resolve(Some(dismiss), None, true);
        (r.platform.expect("Escape/back dismiss"))();
        (r.backdrop.expect("the backdrop dismisses"))();
        assert_eq!(hits.get(), 2);
    }

    /// Regression: the Modal's surface must be a touch-CONSUMING
    /// `pressable`, not a plain `view`.
    ///
    /// The Android portal is a single-window view overlay whose children
    /// are `[backdrop, card]` siblings in one `FrameLayout`. A tap on a
    /// non-clickable card `ViewGroup` returns `false` from `onTouchEvent`,
    /// so `FrameLayout` falls through to the lower backdrop child, whose
    /// pressable consumes the tap and dismisses the modal — tapping the
    /// card *closed* it. iOS/web don't fall through (topmost view at a
    /// point wins hit-testing). A `pressable` surface (no-op handler)
    /// consumes taps on every backend.
    ///
    /// We assert the structure the fix relies on: the surface inside the
    /// portal's second child (the card, painted above the first-child
    /// backdrop) is a `Pressable`. If a refactor reverts it to a plain
    /// `view`, the Android tap-through regression returns and this test
    /// fails.
    #[test]
    fn regression_modal_card_layer_consumes_touches() {
        with_test_world(|| {
            // Assemble the portal structure directly. We call `assemble_overlay`
            // (the pure structural half) rather than the full Modal because
            // `build_overlay` creates an `effect!`, which requires a live reactive
            // scope (provided by realize in real use, absent in a unit test).
            // `AnimatedValue::bind` no-ops without a backend and `viewport_size`
            // just returns a signal, so the structure builds fine here.
            let portal = assemble_overlay(
                ModalParts::body(runtime_core::text("hi").into_element()),
                Ref::new(),
                Ref::new(),
                None,
                DEFAULT_MODAL_WIDTH,
                ModalPresentation::Centered,
                Reactive::Static(None),
                None,
                &ModalSlotStyles::default(),
            );

            // The portal wraps the Modal's content in a single flex-center
            // content view, so it has ONE child (the center container) whose
            // children are [backdrop, card].
            let mut portal_children = match classify(portal) {
                P::Portal { children, .. } => children,
                _ => panic!("assemble_overlay should build a Portal"),
            };
            assert_eq!(
                portal_children.len(),
                1,
                "overlay wraps the Modal's children in one center-container view"
            );
            let mut layers = match classify(portal_children.remove(0)) {
                P::View { children, .. } => children,
                _ => panic!("portal child should be the center-container view"),
            };
            assert_eq!(
                layers.len(),
                2,
                "center container should hold [backdrop, card] as siblings"
            );
            // layer 0 = backdrop (a view wrapping the hit pressable),
            // layer 1 = the card, whose surface must be a Pressable so card
            // taps don't fall through to the backdrop.
            assert!(
                matches!(surface_in_card(layers.remove(1)), P::Pressable { .. }),
                "the surface must be a touch-consuming Pressable so a tap on \
                 the card doesn't fall through to the backdrop and dismiss \
                 the modal (Android FrameLayout fall-through)"
            );
    });
    }

    /// The card layer: a keyboard avoider (a portal's content is outside
    /// any app-level avoider) wrapping the card. Returns the classified
    /// inner layer; `avoider_behavior` pins which avoidance each
    /// presentation takes.
    fn card_layer(layer: Element) -> P {
        avoider(layer).1
    }

    fn avoider(layer: Element) -> (runtime_core::KeyboardAvoidBehavior, P) {
        match classify(layer) {
            P::View { keyboard_avoid: Some(avoid), mut children, .. } => {
                assert_eq!(children.len(), 1, "the avoider wraps exactly the card");
                (avoid.behavior, classify(children.remove(0)))
            }
            _ => panic!(
                "card layer must be a keyboard_avoiding_view around the card, \
                 or a modal form sits under the soft keyboard"
            ),
        }
    }

    /// Walk `avoider → card layer → anim view → surface` and return the
    /// classified surface. The two wrappers between must be plain views:
    /// under a sheet they span the viewport, so a touch-consuming wrapper
    /// would kill the scrim beside the sheet.
    fn surface_in_card(card: Element) -> P {
        let mut layer = match card_layer(card) {
            P::View { children, .. } => children,
            _ => panic!("the card layer is a plain view; the surface takes the taps"),
        };
        let mut anim = match classify(layer.remove(0)) {
            P::View { children, .. } => children,
            _ => panic!("card layer wraps the animation view"),
        };
        classify(anim.remove(0))
    }

    /// Find the body view — the first `View` with a direct `Text` child (the
    /// modal wraps `content` in the padded body view) — and return its resolved
    /// top padding in px.
    fn body_padding_top(portal: Element) -> f32 {
        // `classify` consumes, so the walk classifies each node once and
        // recurses over the normalized kinds.
        fn find_body(node: P) -> Option<TStyle> {
            let (children, style, is_view) = match node {
                P::View { children, style, .. } => (children, style, true),
                P::Pressable { children, .. }
                | P::ScrollView { children, .. }
                | P::Portal { children, .. } => (children, None, false),
                _ => return None,
            };
            let kids: Vec<P> = children.into_iter().map(classify).collect();
            if is_view && kids.iter().any(|k| matches!(k, P::Text { .. })) {
                return Some(style.expect("body carries a style"));
            }
            kids.into_iter().find_map(find_body)
        }
        let style =
            find_body(classify(portal)).expect("modal has a body view wrapping the content");
        let app = match style {
            TStyle::App(a) => a,
            _ => panic!("body uses a static style"),
        };
        match resolve_style(&app).padding_top.as_ref().map(|t| t.resolve()) {
            Some(runtime_core::Length::Px(v)) => v,
            other => panic!("expected a px top padding, got {other:?}"),
        }
    }

    /// User-reported `--premint-only` panic: opening ANY Modal (the docs
    /// search dialog was the repro) hit the stripped-engine violation.
    /// Modal's sheets construct on OPEN, and the premint dump's crawl
    /// mounts routes without opening anything — so runtime-registered
    /// sheets got no build-time CSS. Every Modal sheet must therefore be
    /// a `stylesheet!` (LINK-time registration, construction-independent)
    /// and every default-modal application must premint; the safe-area
    /// padding rides the inline layer (a `with_computed` layer would
    /// disqualify the centering overlay). Fails against the
    /// closure-sheet form: those have no premint class at all.
    #[test]
    fn regression_default_modal_styles_all_premint() {
        with_test_world(|| {
            for (name, sheet) in [
                ("backdrop_hit", backdrop_hit_sheet()),
                ("card_anim", card_anim_sheet()),
                ("card_layer", card_layer_sheet()),
                ("scroll", modal_scroll_sheet()),
                ("center", center_container_sheet()),
                ("top", top_container_sheet()),
                ("sheet_container", sheet_container_sheet()),
                ("full_screen_container", full_screen_container_sheet()),
                ("card_avoider", card_avoider_sheet()),
                ("card_avoider_fill", card_avoider_fill_sheet()),
                ("card_layer_fill", card_layer_fill_sheet()),
                ("card_anim_fill", card_anim_fill_sheet()),
                ("scroll_fill", modal_scroll_fill_sheet()),
            ] {
                assert!(
                    StyleApplication::new(sheet).preminted_class_list().is_some(),
                    "the {name} sheet must premint — Modal styles first construct \
                     on open, which the dump crawl never does, so only link-time \
                     registration gets them build-time CSS"
                );
            }
            for (name, app) in [
                ("surface", ModalStyles::surface().into_style_application()),
                ("body", ModalStyles::body().into_style_application()),
                ("header", ModalStyles::header().into_style_application()),
                ("footer", ModalStyles::footer().into_style_application()),
                ("backdrop", ModalStyles::backdrop().into_style_application()),
            ] {
                assert!(
                    app.preminted_class_list().is_some(),
                    "the {name} slot must premint without the Modal ever opening"
                );
            }
            // The safe-area centering layer must ride INLINE, keeping the
            // overlay's application premintable.
            let app = StyleApplication::new(center_container_sheet()).with_inline(StyleRules {
                padding_top: Some(Tokenized::Literal(Length::Px(47.0))),
                ..Default::default()
            });
            assert!(
                app.preminted_class_list().is_some(),
                "the safe-area inset layer must not drag the overlay onto the engine"
            );
        });
    }

    // Regression (edge-to-edge header couldn't sit flush): the body slot
    // carries `spacing-lg` padding. A per-instance `styles.body` override with
    // zero padding must win, letting an illustration header bleed to the
    // surface edge.
    #[test]
    fn body_slot_override_makes_body_flush() {
        with_test_world(|| {
            install_idea_theme(light_theme());

            let default_portal = assemble_overlay(
                ModalParts::body(runtime_core::text("hi").into_element()),
                Ref::new(),
                Ref::new(),
                None,
                DEFAULT_MODAL_WIDTH,
                ModalPresentation::Centered,
                Reactive::Static(None),
                None,
                &ModalSlotStyles::default(),
            );
            // Under the premint cfg the DEFAULT body application premints
            // to an opaque class stamp — its rules aren't resolvable from
            // the test mirror, and the premintability itself is pinned by
            // `regression_default_modal_styles_all_premint`. The override
            // half below stays on a resolvable application either way,
            // and it is the regression subject here.
            #[cfg(not(idealyst_premint))]
            assert!(
                body_padding_top(default_portal) > 0.0,
                "the default body has non-zero padding (spacing-lg)"
            );
            #[cfg(idealyst_premint)]
            drop(default_portal);

            let flush = StyleRules {
                padding_top: Some(Tokenized::Literal(Length::Px(0.0))),
                padding_right: Some(Tokenized::Literal(Length::Px(0.0))),
                padding_bottom: Some(Tokenized::Literal(Length::Px(0.0))),
                padding_left: Some(Tokenized::Literal(Length::Px(0.0))),
                ..Default::default()
            };
            let flush_portal = assemble_overlay(
                ModalParts::body(runtime_core::text("hi").into_element()),
                Ref::new(),
                Ref::new(),
                None,
                DEFAULT_MODAL_WIDTH,
                ModalPresentation::Centered,
                Reactive::Static(None),
                None,
                &ModalSlotStyles::default().body(flush),
            );
            assert_eq!(
                body_padding_top(flush_portal),
                0.0,
                "a body padding:0 override makes the body flush"
            );
    });
    }

    #[test]
    fn props_default_presentation_is_centered() {
        with_test_world(|| {
            // Every call site that existed before `presentation` keeps the
            // centered card it was written against.
            assert_eq!(
                ModalProps::default().presentation.get(),
                ModalPresentation::Centered
            );
    });
    }

    #[test]
    fn sheet_cap_leaves_a_strip_of_the_page_visible() {
        with_test_world(|| {
            // A sheet is layered OVER what you were reading; if it could grow
            // to the full height it would read as a new screen instead.
            let safe = 852.0;
            let h = modal_max_height(ModalPresentation::Sheet, safe, None);
            assert_eq!(h, safe * SHEET_MAX_HEIGHT_FRACTION);
            assert!(h < safe, "a sheet never covers the whole viewport");
    });
    }

    #[test]
    fn sheet_and_card_caps_differ_at_the_same_height() {
        with_test_world(|| {
            // The two arms are genuinely different geometry, not the same
            // number reached twice: a card keeps a fixed margin top and
            // bottom, a sheet takes a fraction.
            let safe = 852.0;
            let card = modal_max_height(ModalPresentation::Centered, safe, None);
            let sheet = modal_max_height(ModalPresentation::Sheet, safe, None);
            assert_eq!(card, safe - MODAL_EDGE_MARGIN * 2.0);
            assert!(
                sheet < card,
                "a sheet stops well short of a card's cap ({sheet} vs {card})"
            );
    });
    }

    #[test]
    fn sheet_cap_never_shrinks_below_min_on_tiny_viewports() {
        with_test_world(|| {
            // Mirrors `max_height_never_shrinks_below_min_on_tiny_viewports`
            // for the sheet arm: a landscape phone still gets a usable,
            // scrollable surface rather than a sliver.
            assert_eq!(
                modal_max_height(ModalPresentation::Sheet, 150.0, None),
                MODAL_MIN_HEIGHT_FIT
            );
    });
    }

    /// Walk `[center] → [backdrop, card] → anim view → surface` and return
    /// the surface's resolved rules.
    fn surface_rules(portal: Element) -> Rc<StyleRules> {
        let mut portal_children = match classify(portal) {
            P::Portal { children, .. } => children,
            _ => panic!("assemble_overlay should build a Portal"),
        };
        let mut layers = match classify(portal_children.remove(0)) {
            P::View { children, .. } => children,
            _ => panic!("portal child should be the placement container"),
        };
        match surface_in_card(layers.remove(1)) {
            P::Pressable { style: Some(style), .. } => style.resolve(),
            _ => panic!("animation view wraps a styled, pressable surface"),
        }
    }

    /// The width the surface actually lays out at: `width`, clamped by
    /// `max_width` — the clamp every backend's layout engine applies.
    fn laid_out_width(rules: &StyleRules) -> f32 {
        let px = |l: Option<&Tokenized<Length>>| match l.map(|t| t.resolve()) {
            Some(Length::Px(v)) => Some(v),
            None => None,
            other => panic!("expected a px length, got {other:?}"),
        };
        let width = px(rules.width.as_ref()).expect("the surface carries a width");
        match px(rules.max_width.as_ref()) {
            Some(max) => width.min(max),
            None => width,
        }
    }

    /// Regression #109: `ModalProps::width` had no effect above 560.
    /// `ModalStyle` caps `max_width: 560` and the surface only set an
    /// inline `width`, so a max-width that beats width in every layout
    /// engine silently clamped `width = 1200` back to 560.
    /// Android clips a view to its bounds unless its parent says otherwise,
    /// and these wrappers are the card's size, so a clipping one holds the
    /// card's edge still through its slide (the contents appear to move
    /// inside a fixed frame). The clip itself is in the Android backend;
    /// this pins the wrappers' half of the contract.
    #[test]
    fn regression_modal_card_slide_wrappers_do_not_clip() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            for sheet in [
                center_container_sheet(),
                top_container_sheet(),
                sheet_container_sheet(),
                full_screen_container_sheet(),
                card_avoider_sheet(),
                card_avoider_fill_sheet(),
            ] {
                let rules = resolve_style(&StyleApplication::new(sheet));
                assert_eq!(rules.overflow, Some(Overflow::Visible));
            }
        });
    }

    #[test]
    fn regression_modal_width_above_560_is_honored() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            runtime_core::viewport_size().set(runtime_core::ViewportSize {
                width: 1600.0,
                height: 1000.0,
            });
            idea_theme::testing::commit();
            let portal = assemble_overlay(
                ModalParts::body(runtime_core::text("hi").into_element()),
                Ref::new(),
                Ref::new(),
                None,
                1200.0,
                ModalPresentation::Centered,
                Reactive::Static(None),
                None,
                &ModalSlotStyles::default(),
            );
            let w = laid_out_width(&surface_rules(portal));
            assert_eq!(w, 1200.0, "an author width of 1200 lays out at 1200, not the sheet's 560 cap");
        });
    }

    /// The author width stays viewport-capped, like the default: a
    /// 1200-wide card on an 800-wide window fits with a margin each side.
    #[test]
    fn wide_modal_width_still_caps_to_the_viewport() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            runtime_core::viewport_size().set(runtime_core::ViewportSize {
                width: 800.0,
                height: 1000.0,
            });
            idea_theme::testing::commit();
            let portal = assemble_overlay(
                ModalParts::body(runtime_core::text("hi").into_element()),
                Ref::new(),
                Ref::new(),
                None,
                1200.0,
                ModalPresentation::Centered,
                Reactive::Static(None),
                None,
                &ModalSlotStyles::default(),
            );
            assert_eq!(
                laid_out_width(&surface_rules(portal)),
                800.0 - MODAL_EDGE_MARGIN * 2.0
            );
        });
    }

    /// A sheet's surface holds the scroller ALONE, exactly like a centered
    /// card's — the two presentations differ in geometry and animation, not
    /// in structure.
    ///
    /// A built-in grabber + drag-to-dismiss gesture belongs to the app, not
    /// the modal: the bar is a lie unless something drags it, the gesture
    /// stuttered on iOS (two touch origins 8px apart reaching one
    /// recognizer), and what a downward drag MEANS is a screen's decision.
    /// An app that wants one builds it in `content` and drives the surface
    /// through `ModalProps::sheet_slide`. If a child reappears in this arm,
    /// that decision is being taken back.
    ///
    /// This also pins the Android fall-through fix for the sheet arm — the
    /// surface must stay a `Pressable` in every presentation, or a tap on
    /// a sheet dismisses it on Android (see
    /// `regression_modal_card_layer_consumes_touches`).
    #[test]
    fn a_sheet_surface_holds_the_scroller_alone() {
        with_test_world(|| {
            let surface_children = |presentation| {
                let portal = assemble_overlay(
                    ModalParts::body(runtime_core::text("hi").into_element()),
                    Ref::new(),
                    Ref::new(),
                    None,
                    DEFAULT_MODAL_WIDTH,
                    presentation,
                    Reactive::Static(None),
                    None,
                    &ModalSlotStyles::default(),
                );
                let mut portal_children = match classify(portal) {
                    P::Portal { children, .. } => children,
                    _ => panic!("assemble_overlay should build a Portal"),
                };
                let mut layers = match classify(portal_children.remove(0)) {
                    P::View { children, .. } => children,
                    _ => panic!("portal child should be the placement container"),
                };
                assert_eq!(layers.len(), 2, "container holds [backdrop, card]");
                match surface_in_card(layers.remove(1)) {
                    P::Pressable { children, .. } => children.len(),
                    _ => panic!(
                        "the surface must stay a touch-consuming Pressable in \
                         every presentation, or a tap on it falls through to \
                         the backdrop on Android"
                    ),
                }
            };

            assert_eq!(
                surface_children(ModalPresentation::Centered),
                1,
                "a centered card holds the scroller alone"
            );
            assert_eq!(
                surface_children(ModalPresentation::Top),
                1,
                "a top-anchored card holds the scroller alone"
            );
            assert_eq!(
                surface_children(ModalPresentation::Sheet),
                1,
                "a sheet holds the scroller alone too — no grabber, no \
                 gesture. Drag-to-dismiss is the app's to build, over \
                 `ModalProps::sheet_slide`."
            );
    });
    }

    /// Walk `[center] → [backdrop, card] → anim view → surface` and return
    /// the surface's children, unclassified.
    fn surface_children(portal: Element) -> Vec<Element> {
        let mut portal_children = match classify(portal) {
            P::Portal { children, .. } => children,
            _ => panic!("assemble_overlay should build a Portal"),
        };
        let mut layers = match classify(portal_children.remove(0)) {
            P::View { children, .. } => children,
            _ => panic!("portal child should be the placement container"),
        };
        match surface_in_card(layers.remove(1)) {
            P::Pressable { children, .. } => children,
            _ => panic!("animation view wraps the pressable surface"),
        }
    }

    /// Every static text under `node`, depth-first.
    fn texts_in(node: Element) -> Vec<String> {
        match classify(node) {
            P::Text { text, .. } => text.into_iter().collect(),
            P::View { children, .. }
            | P::Pressable { children, .. }
            | P::ScrollView { children, .. }
            | P::Portal { children, .. } => children.into_iter().flat_map(texts_in).collect(),
            _ => Vec::new(),
        }
    }

    fn sectioned_portal(presentation: ModalPresentation, styles: &ModalSlotStyles) -> Element {
        assemble_overlay(
            ModalParts {
                test_id: None,
                header: Some(runtime_core::text("title").into_element()),
                content: runtime_core::text("form").into_element(),
                footer: Some(runtime_core::text("save").into_element()),
                scrolls: true,
                fill: false,
                max_height: Reactive::Static(None),
                sheet_height: Reactive::Static(None),
                label: Reactive::Static(None),
                on_back: None,
                at_rest: false,
            },
            Ref::new(),
            Ref::new(),
            None,
            DEFAULT_MODAL_WIDTH,
            presentation,
            Reactive::Static(None),
            None,
            styles,
        )
    }

    /// Regression (CrewForge, idea-ui 14.1.0): the Modal had one scroll_view
    /// around everything, so a long form scrolled its own title, close
    /// button and Save button out of view. `header` and `footer` must be
    /// siblings of the scroller in the surface — never inside it — with only
    /// `content` in the scroller, in every presentation.
    #[test]
    fn regression_modal_footer_outside_scroller() {
        with_test_world(|| {
            for presentation in [
                ModalPresentation::Centered,
                ModalPresentation::Top,
                ModalPresentation::Sheet,
                ModalPresentation::FullScreen,
            ] {
                let mut kids = surface_children(sectioned_portal(
                    presentation,
                    &ModalSlotStyles::default(),
                ));
                assert_eq!(kids.len(), 3, "{presentation:?}: surface is [header, scroller, footer]");
                let footer = kids.pop().unwrap();
                let scroller = kids.pop().unwrap();
                let header = kids.pop().unwrap();

                let header_texts = match classify(header) {
                    P::View { children, .. } => children.into_iter().flat_map(texts_in).collect::<Vec<_>>(),
                    _ => panic!("{presentation:?}: the header is a plain view, not a scroller"),
                };
                assert_eq!(header_texts, vec!["title".to_string()]);
                match classify(scroller) {
                    P::ScrollView { children, .. } => {
                        let inside: Vec<String> =
                            children.into_iter().flat_map(texts_in).collect();
                        assert_eq!(
                            inside,
                            vec!["form".to_string()],
                            "{presentation:?}: only the body scrolls — the header \
                             and footer must not be inside the scroll_view"
                        );
                    }
                    _ => panic!("{presentation:?}: the middle child is the scroller"),
                }
                let footer_texts = match classify(footer) {
                    P::View { children, .. } => children.into_iter().flat_map(texts_in).collect::<Vec<_>>(),
                    _ => panic!("{presentation:?}: the footer is a plain view, not a scroller"),
                };
                assert_eq!(footer_texts, vec!["save".to_string()]);
            }
        });
    }

    /// A modal told not to scroll lays its content in the surface's
    /// column with no `scroll_view` anywhere, and its body may shrink below
    /// its content: content with its own scroller (a walk with pinned
    /// verbs) clamps that scroller to the surface's cap. A body that kept
    /// the slot's `flex_shrink: 0` would push the content's verbs past the
    /// card's foot. An app's restyle of the `body` slot survives (a bare
    /// dialog zeroes its padding).
    #[test]
    fn an_unscrolled_modal_lays_its_content_in_the_surface_unscrolled() {
        fn scrollers(node: Element) -> usize {
            match classify(node) {
                P::ScrollView { children, .. } => 1 + children.into_iter().map(scrollers).sum::<usize>(),
                P::View { children, .. } | P::Pressable { children, .. } => {
                    children.into_iter().map(scrollers).sum()
                }
                _ => 0,
            }
        }
        with_test_world(|| {
            install_idea_theme(light_theme());
            for presentation in [ModalPresentation::Top, ModalPresentation::Sheet, ModalPresentation::FullScreen] {
                let portal = assemble_overlay(
                    ModalParts {
                        test_id: None,
                        header: None,
                        content: runtime_core::text("walk").into_element(),
                        footer: None,
                        scrolls: false,
                        fill: false,
                        max_height: Reactive::Static(None),
                        sheet_height: Reactive::Static(None),
                        label: Reactive::Static(None),
                        on_back: None,
                        at_rest: false,
                    },
                    Ref::new(),
                    Ref::new(),
                    None,
                    DEFAULT_MODAL_WIDTH,
                    presentation,
                    Reactive::Static(None),
                    None,
                    &ModalSlotStyles::default().body(StyleRules {
                        padding_top: Some(Tokenized::Literal(Length::Px(0.0))),
                        ..Default::default()
                    }),
                );
                let mut kids = surface_children(portal);
                assert_eq!(kids.len(), 1, "{presentation:?}: the surface holds the content's holder alone");
                let holder = kids.pop().unwrap();
                let body = match classify(holder) {
                    P::View { mut children, .. } => children.remove(0),
                    _ => panic!("{presentation:?}: the holder is a plain view, not a scroller"),
                };
                let rules = match classify(body) {
                    P::View { style: Some(TStyle::AppFn(f)), children, .. } => {
                        assert_eq!(
                            children.into_iter().map(scrollers).sum::<usize>(),
                            0,
                            "{presentation:?}: nothing the modal adds scrolls"
                        );
                        resolve_style(&f())
                    }
                    _ => panic!("{presentation:?}: the body is a view styled per open"),
                };
                assert_eq!(rules.flex_shrink.as_ref().map(|t| *t.value()), Some(1.0), "{presentation:?}");
                assert_eq!(rules.flex_grow.as_ref().map(|t| *t.value()), Some(1.0), "{presentation:?}");
                assert_eq!(
                    rules.min_height.as_ref().map(|t| format!("{:?}", t.value())),
                    Some(format!("{:?}", Length::Px(0.0))),
                    "{presentation:?}"
                );
                assert_eq!(
                    rules.padding_top.as_ref().map(|t| format!("{:?}", t.value())),
                    Some(format!("{:?}", Length::Px(0.0))),
                    "{presentation:?}: the app's body restyle survives"
                );
            }
        });
    }

    /// Only the set section renders: a footer alone puts the scroller
    /// first, a header alone puts it last.
    #[test]
    fn modal_renders_only_the_sections_that_are_set() {
        with_test_world(|| {
            let build = |header: bool, footer: bool| {
                let portal = assemble_overlay(
                    ModalParts {
                        test_id: None,
                        header: header.then(|| runtime_core::text("title").into_element()),
                        content: runtime_core::text("form").into_element(),
                        footer: footer.then(|| runtime_core::text("save").into_element()),
                        scrolls: true,
                        fill: false,
                        max_height: Reactive::Static(None),
                        sheet_height: Reactive::Static(None),
                        label: Reactive::Static(None),
                        on_back: None,
                        at_rest: false,
                    },
                    Ref::new(),
                    Ref::new(),
                    None,
                    DEFAULT_MODAL_WIDTH,
                    ModalPresentation::Centered,
                    Reactive::Static(None),
                    None,
                    &ModalSlotStyles::default(),
                );
                surface_children(portal)
                    .into_iter()
                    .map(|c| matches!(classify(c), P::ScrollView { .. }))
                    .collect::<Vec<bool>>()
            };
            assert_eq!(build(false, true), vec![true, false]);
            assert_eq!(build(true, false), vec![false, true]);
            assert_eq!(build(false, false), vec![true]);
        });
    }

    /// The fixed sections must not shrink (or the surface's cap would
    /// squeeze them instead of scrolling the body), and the scroller must —
    /// the layout half is pinned in runtime-layout
    /// (`regression_modal_footer_outside_scroller_stays_in_view`).
    #[test]
    fn modal_sections_hold_their_height_and_the_scroller_shrinks() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            for (name, app) in [
                ("header", ModalStyles::header().into_style_application()),
                ("footer", ModalStyles::footer().into_style_application()),
            ] {
                #[cfg(not(idealyst_premint))]
                assert_eq!(
                    resolve_style(&app).flex_shrink.as_ref().map(|t| t.resolve()),
                    Some(0.0),
                    "the {name} slot must not shrink"
                );
                #[cfg(idealyst_premint)]
                let _ = (name, app);
            }
            let scroll = resolve_style(&StyleApplication::new(modal_scroll_sheet()));
            #[cfg(not(idealyst_premint))]
            {
                assert_eq!(scroll.flex_shrink.as_ref().map(|t| t.resolve()), Some(1.0));
                assert_eq!(
                    scroll.min_height.as_ref().map(|t| t.resolve()),
                    Some(Length::Px(0.0))
                );
            }
            #[cfg(idealyst_premint)]
            drop(scroll);
        });
    }

    /// A per-instance `styles.footer` override reaches the footer view.
    #[test]
    fn footer_slot_override_applies() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let flush = StyleRules {
                padding_top: Some(Tokenized::Literal(Length::Px(0.0))),
                ..Default::default()
            };
            let mut kids = surface_children(sectioned_portal(
                ModalPresentation::Centered,
                &ModalSlotStyles::default().footer(flush),
            ));
            let style = match classify(kids.pop().unwrap()) {
                P::View { style: Some(TStyle::App(app)), .. } => app,
                _ => panic!("the footer carries its slot application"),
            };
            assert_eq!(
                resolve_style(&style).padding_top.as_ref().map(|t| t.resolve()),
                Some(Length::Px(0.0))
            );
        });
    }

    /// The exported cap is the one the surface uses, so an app sizing
    /// something to it lines up with the modal exactly.
    #[test]
    fn exported_max_height_matches_the_surface_cap() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            runtime_core::viewport_size().set(runtime_core::ViewportSize {
                width: 800.0,
                height: 1000.0,
            });
            idea_theme::testing::commit();
            for presentation in
                [ModalPresentation::Centered, ModalPresentation::Top, ModalPresentation::Sheet]
            {
                let portal = assemble_overlay(
                    ModalParts::body(runtime_core::text("hi").into_element()),
                    Ref::new(),
                    Ref::new(),
                    None,
                    DEFAULT_MODAL_WIDTH,
                    presentation,
                    Reactive::Static(None),
                    None,
                    &ModalSlotStyles::default(),
                );
                assert_eq!(
                    surface_rules(portal).max_height.as_ref().map(|t| t.resolve()),
                    Some(Length::Px(crate::modal_max_height(presentation, 1000.0, None))),
                    "{presentation:?}"
                );
            }
            assert_eq!(
                crate::modal_max_height(ModalPresentation::Sheet, 1000.0, None),
                1000.0 * crate::SHEET_MAX_HEIGHT_FRACTION
            );
        });
    }

    /// LumiTask #2889 (ade's settings dialog): a modal was content-sized,
    /// so a split view of panes inside had no height to fill and collapsed.
    /// A `fill` surface is exactly its cap tall; `max_height` lowers a
    /// card's cap (never raises it) and a sheet ignores it.
    #[test]
    fn regression_a_filling_surface_is_its_cap_tall() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            runtime_core::viewport_size().set(runtime_core::ViewportSize { width: 1200.0, height: 1000.0 });
            idea_theme::testing::commit();
            let surface = |presentation, fill, asked: Option<f32>| {
                let parts = ModalParts { fill, max_height: Reactive::Static(asked), ..ModalParts::body(runtime_core::text("split").into_element()) };
                surface_rules(assemble_overlay(
                    parts,
                    Ref::new(),
                    Ref::new(),
                    None,
                    DEFAULT_MODAL_WIDTH,
                    presentation,
                    Reactive::Static(None),
                    None,
                    &ModalSlotStyles::default(),
                ))
            };
            let len = |t: &Option<Tokenized<Length>>| t.as_ref().map(|t| t.resolve());
            let cap = crate::modal_max_height(ModalPresentation::Top, 1000.0, None);

            let hugging = surface(ModalPresentation::Top, false, None);
            assert_eq!(len(&hugging.height), None, "a content-sized surface states no height");

            let filled = surface(ModalPresentation::Top, true, None);
            assert_eq!(len(&filled.height), Some(Length::Px(cap)), "a filling surface is its cap tall");
            assert_eq!(len(&filled.max_height), Some(Length::Px(cap)));

            let lowered = surface(ModalPresentation::Top, true, Some(600.0));
            assert_eq!(len(&lowered.height), Some(Length::Px(600.0)), "max_height lowers the cap");
            let not_raised = surface(ModalPresentation::Top, true, Some(cap + 500.0));
            assert_eq!(len(&not_raised.height), Some(Length::Px(cap)), "and never raises it");

            let sheet = surface(ModalPresentation::Sheet, false, Some(100.0));
            assert_eq!(
                len(&sheet.max_height),
                Some(Length::Px(crate::modal_max_height(ModalPresentation::Sheet, 1000.0, None))),
                "a sheet keeps its own cap"
            );
        });
    }

    /// LumiTask #4316: a sheet whose content changes while it is open needs
    /// one height. `sheet_height` sets it, past the content cap but never
    /// past the room above the keyboard; a card ignores it.
    #[test]
    fn a_sheet_holds_the_height_it_is_given() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            runtime_core::viewport_size().set(runtime_core::ViewportSize { width: 400.0, height: 1000.0 });
            idea_theme::testing::commit();
            let heights = |presentation, asked: Option<f32>| {
                let parts = ModalParts {
                    sheet_height: Reactive::Static(asked),
                    ..ModalParts::body(runtime_core::text("levels").into_element())
                };
                let rules = surface_rules(assemble_overlay(
                    parts,
                    Ref::new(),
                    Ref::new(),
                    None,
                    DEFAULT_MODAL_WIDTH,
                    presentation,
                    Reactive::Static(None),
                    None,
                    &ModalSlotStyles::default(),
                ));
                let len = |t: &Option<Tokenized<Length>>| t.as_ref().map(|t| t.resolve());
                (len(&rules.height), len(&rules.max_height))
            };
            let px = |v: f32| Some(Length::Px(v));
            let cap = modal_max_height(ModalPresentation::Sheet, 1000.0, None);
            assert_eq!(heights(ModalPresentation::Sheet, None), (None, px(cap)), "unset hugs the content");
            assert_eq!(heights(ModalPresentation::Sheet, Some(500.0)), (px(500.0), px(500.0)));
            assert!(850.0 > cap);
            assert_eq!(heights(ModalPresentation::Sheet, Some(850.0)), (px(850.0), px(850.0)), "past the content cap");
            let limit = 1000.0 * SHEET_SET_HEIGHT_LIMIT;
            assert_eq!(heights(ModalPresentation::Sheet, Some(5000.0)), (px(limit), px(limit)), "a strip of page stays");
            assert_eq!(heights(ModalPresentation::Centered, Some(500.0)).0, None, "a card ignores it");
        });
    }

    /// Before it is laid out, a sheet is off the screen by the height it was
    /// given, or by the most a content-sized one can be tall.
    #[test]
    fn an_unmeasured_sheet_travels_its_known_height_or_its_cap() {
        with_test_world(|| {
            let cap = modal_max_height(ModalPresentation::Sheet, 1000.0, None);
            assert_eq!(sheet_travel(1000.0, None), cap);
            assert_eq!(sheet_travel(1000.0, Some(300.0)), 300.0);
            assert_eq!(sheet_travel(1000.0, Some(900.0)), 900.0);
        });
    }

    // ---- ModalPresentation::Top (CrewForge report: a command palette's
    // search field moved under the caret as results filtered, because the
    // only placement on offer re-centered the card on every height change).

    /// The placement container for `Top` must anchor the card's top edge:
    /// `justify_content: FlexStart` and the offset added to the top inset.
    /// Under the centered container (`ModalCenterSheet`, `justify_content:
    /// Center`) a card that grew 35px moved its top up ~17px.
    #[test]
    fn regression_top_modal_anchors_card_top_edge() {
        with_test_world(|| {
            let insets = EdgeInsets { top: 47.0, right: 0.0, bottom: 34.0, left: 0.0 };
            let safe_h = 900.0;
            let rules = resolve_style(&placement_container_style(
                ModalPresentation::Top,
                insets,
                safe_h,
                None,
            ));
            assert_eq!(rules.justify_content, Some(JustifyContent::FlexStart));
            assert_eq!(rules.align_items, Some(AlignItems::Center));
            let pad_top = match rules.padding_top.as_ref().map(|t| t.resolve()) {
                Some(Length::Px(v)) => v,
                other => panic!("expected a px top padding, got {other:?}"),
            };
            assert_eq!(pad_top, 47.0 + safe_h * TOP_OFFSET_FRACTION);
            // The bottom inset is still honored (the card can't grow under
            // the home indicator).
            assert_eq!(
                rules.padding_bottom.as_ref().map(|t| t.resolve()),
                Some(Length::Px(34.0))
            );
        });
    }

    /// One laid-out node of a mirrored modal tree: its kind, its
    /// window-space frame `(x, y, width, height)` and its resolved style.
    struct Laid {
        pressable: bool,
        frame: (f32, f32, f32, f32),
        rules: Option<Rc<StyleRules>>,
    }

    /// Lay `assemble_overlay(presentation)` out at `vw × vh` with the Taffy
    /// wrapper the native backends use, the portal root carrying the shared
    /// `FullScreen` container rules. Returns every node depth-first.
    fn lay_out_modal(presentation: ModalPresentation, vw: f32, vh: f32) -> Vec<Laid> {
        use runtime_layout::{LayoutNode, LayoutTree};
        runtime_core::viewport_size().set(runtime_core::ViewportSize { width: vw, height: vh });
        idea_theme::testing::commit();
        let portal = assemble_overlay(
            ModalParts::body(runtime_core::text("hi").into_element()),
            Ref::new(),
            Ref::new(),
            None,
            DEFAULT_MODAL_WIDTH,
            presentation,
            Reactive::Static(None),
            None,
            &ModalSlotStyles::default(),
        );
        fn mirror(
            p: P,
            layout: &mut LayoutTree,
            parent: Option<LayoutNode>,
            out: &mut Vec<(LayoutNode, Option<LayoutNode>, bool, Option<Rc<StyleRules>>)>,
        ) -> LayoutNode {
            let node = layout.new_node();
            if let Some(parent) = parent {
                layout.add_child(parent, node);
            }
            let (children, style, pressable) = match p {
                P::Portal { children, .. } => {
                    layout.set_style(
                        node,
                        &runtime_shared::primitives::portal::viewport_container_rules(
                            ViewportPlacement::FullScreen,
                        ),
                    );
                    (children, None, false)
                }
                P::View { children, style, .. } => (children, style, false),
                P::Pressable { children, style, .. } => (children, style, true),
                P::ScrollView { children, style } => {
                    layout.set_overflow_scroll(node, false);
                    (children, style, false)
                }
                P::Text { .. } => {
                    layout.set_intrinsic_size(node, 100.0, 20.0);
                    (Vec::new(), None, false)
                }
                _ => panic!("unexpected node in the modal tree"),
            };
            let rules = style.map(|s| s.resolve());
            if let Some(r) = &rules {
                layout.set_style(node, r);
            }
            out.push((node, parent, pressable, rules));
            for child in children {
                mirror(classify(child), layout, Some(node), out);
            }
            node
        }
        let mut layout = LayoutTree::new();
        let mut nodes = Vec::new();
        let root = mirror(classify(portal), &mut layout, None, &mut nodes);
        layout.compute(root, vw, vh);
        let parents: std::collections::HashMap<LayoutNode, Option<LayoutNode>> =
            nodes.iter().map(|(n, p, ..)| (*n, *p)).collect();
        let absolute = |mut n: LayoutNode| {
            let own = layout.frame_of(n);
            let (mut x, mut y) = (0.0, 0.0);
            loop {
                let f = layout.frame_of(n);
                x += f.x;
                y += f.y;
                match parents[&n] {
                    Some(p) => n = p,
                    None => break,
                }
            }
            (x, y, own.width, own.height)
        };
        nodes
            .into_iter()
            .map(|(n, _, pressable, rules)| Laid { pressable, frame: absolute(n), rules })
            .collect()
    }

    /// The touch-consuming boxes in a laid-out modal: `[backdrop hit, surface]`.
    fn pressables(nodes: &[Laid]) -> Vec<(f32, f32, f32, f32)> {
        nodes.iter().filter(|n| n.pressable).map(|n| n.frame).collect()
    }

    /// Regression (CrewForge kiosk report, Android tablet): a sheet on a
    /// viewport wider than its 560 cap sat flush LEFT, and the card's
    /// touch-consuming layer spanned the whole width, so taps on the scrim
    /// beside it did nothing. The surface must be centered and be the only
    /// touch-consuming box over the scrim; the wrappers around it pass taps
    /// through.
    #[test]
    fn regression_wide_sheet_is_centered_and_the_scrim_beside_it_takes_taps() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let (vw, vh) = (1280.0, 800.0);
            let nodes = lay_out_modal(ModalPresentation::Sheet, vw, vh);
            let boxes = pressables(&nodes);
            assert_eq!(boxes.len(), 2, "only the backdrop hit and the surface consume taps");
            assert_eq!(boxes[0], (0.0, 0.0, vw, vh), "the backdrop hit covers the viewport");
            let (x, y, w, h) = boxes[1];
            assert_eq!(w, 560.0, "the sheet keeps the surface slot's cap");
            assert_eq!(x, (vw - 560.0) / 2.0, "the sheet is centered");
            assert_eq!(y + h, vh, "the sheet meets the bottom edge");
            // The wrappers that span the viewport must not take hits.
            let wide_wrapper_pe: Vec<_> = nodes
                .iter()
                .filter(|n| {
                    !n.pressable && n.frame.2 == vw && n.frame.1 > 0.0 && n.frame.1 + n.frame.3 == vh
                })
                .map(|n| n.rules.as_ref().and_then(|r| r.pointer_events))
                .collect();
            assert!(!wide_wrapper_pe.is_empty(), "a sheet's wrappers stretch across the viewport");
            assert_eq!(
                wide_wrapper_pe[0],
                Some(PointerEvents::None),
                "the outermost card wrapper passes taps through to the scrim"
            );
            let surface = nodes.iter().filter(|n| n.pressable).nth(1).unwrap();
            assert_eq!(
                surface.rules.as_ref().and_then(|r| r.pointer_events),
                Some(PointerEvents::Auto),
                "the surface opts back in under the wrapper's `none`"
            );
        });
    }

    /// On a phone the sheet still runs edge to edge.
    #[test]
    fn narrow_sheet_spans_the_viewport() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let (vw, vh) = (390.0, 844.0);
            let boxes = pressables(&lay_out_modal(ModalPresentation::Sheet, vw, vh));
            let (x, y, w, h) = boxes[1];
            assert_eq!((x, w), (0.0, vw));
            assert_eq!(y + h, vh);
        });
    }

    /// A centered card is unchanged by the sheet's restructure: centered on
    /// both axes at its own width, the surface the touch-consuming box.
    #[test]
    fn centered_card_still_lays_out_centered() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let (vw, vh) = (1280.0, 800.0);
            let boxes = pressables(&lay_out_modal(ModalPresentation::Centered, vw, vh));
            let (x, y, w, h) = boxes[1];
            assert_eq!(w, DEFAULT_MODAL_WIDTH);
            assert_eq!(x, (vw - w) / 2.0);
            assert_eq!(y, (vh - h) / 2.0);
        });
    }

    /// The placement container a `Modal`'s presence would mount right now:
    /// build the per-open subtree and resolve the content wrapper's style.
    fn mounted_container_rules(child: &dyn Fn() -> Element) -> Rc<StyleRules> {
        let mut portal_children = match classify(child()) {
            P::Portal { children, .. } => children,
            other => panic!("the presence child should be the overlay Portal, got {}", kind(&other)),
        };
        match classify(portal_children.remove(0)) {
            P::View { style: Some(style), .. } => style.resolve(),
            _ => panic!("portal child should be the styled placement container"),
        }
    }

    fn kind(p: &P) -> &'static str {
        match p {
            P::Other(k) => k,
            _ => "a modeled prim",
        }
    }

    /// Regression (CrewForge kiosk, idea-ui 20.1.0, Android tablet): a
    /// `Top` modal drew flush left and running off the bottom of the
    /// screen, and taps on the scrim in the middle did nothing. Its
    /// presentation was `rx!(breakpoint-dependent)`, and `Modal` read it
    /// once, when built. On a cold Android boot the viewport is 0 until the
    /// first layout pass, so the screen (and its closed Modal) is built at
    /// `Xs` and the modal was a `Sheet` for life: a 560dp bottom sheet in a
    /// stretching container (left-aligned, full-width touch layer).
    /// The presentation must be read when the modal opens.
    #[test]
    fn regression_modal_presentation_read_when_opened_not_when_built() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let wide = runtime_core::signal(false);
            let props = ModalProps {
                presentation: Reactive::derive(move || {
                    if wide.get() { ModalPresentation::Top } else { ModalPresentation::Sheet }
                }),
                ..Default::default()
            };
            let (child, exit_ms) = match classify(Modal(props)) {
                P::Presence { child, exit_ms } => (child, exit_ms),
                other => panic!("Modal should be a presence, got {}", kind(&other)),
            };
            // The presentation can change, so the exit hold covers the
            // longest exit (a sheet's slide).
            assert_eq!(exit_ms, Some(SHEET_EXIT_MS as u32));

            // The viewport is measured after the Modal was built.
            wide.set(true);
            idea_theme::testing::commit();
            let rules = mounted_container_rules(&*child);
            assert_eq!(
                rules.align_items,
                Some(AlignItems::Center),
                "opened on a wide viewport, the card must be centered (Top), not \
                 a stretched sheet"
            );
            assert_eq!(rules.justify_content, Some(JustifyContent::FlexStart));

            // And the next open follows the presentation back.
            wide.set(false);
            idea_theme::testing::commit();
            let rules = mounted_container_rules(&*child);
            assert_eq!(rules.align_items, Some(AlignItems::Stretch));
            assert_eq!(rules.justify_content, Some(JustifyContent::FlexEnd));
        });
    }

    /// A modal built open with `mount_at_rest` states full opacity in its
    /// first frame, over the transparent base that hides an entering card.
    /// One built closed, and every later open, enters as usual.
    #[test]
    fn mount_at_rest_skips_the_enter_of_a_modal_built_open() {
        fn card_opacity(child: &dyn Fn() -> Element) -> Option<f32> {
            let mut portal = match classify(child()) {
                P::Portal { children, .. } => children,
                other => panic!("expected the overlay Portal, got {}", kind(&other)),
            };
            let mut layers = match classify(portal.remove(0)) {
                P::View { children, .. } => children,
                _ => panic!("the placement container"),
            };
            let mut layer = match card_layer(layers.remove(1)) {
                P::View { children, .. } => children,
                _ => panic!("the card layer"),
            };
            match classify(layer.remove(0)) {
                P::View { style: Some(style), .. } => style.resolve().opacity.as_ref().map(|t| t.resolve()),
                _ => panic!("the animation view"),
            }
        }
        with_test_world(|| {
            install_idea_theme(light_theme());
            for (open, at_rest, first) in [(true, true, 1.0), (true, false, 0.0), (false, true, 0.0)] {
                let props = ModalProps {
                    open: Reactive::Static(open),
                    mount_at_rest: at_rest,
                    ..Default::default()
                };
                let child = match classify(Modal(props)) {
                    P::Presence { child, .. } => child,
                    other => panic!("Modal should be a presence, got {}", kind(&other)),
                };
                assert_eq!(card_opacity(&*child), Some(first), "open={open} at_rest={at_rest}");
                assert_eq!(card_opacity(&*child), Some(0.0), "a later open enters");
            }
        });
    }

    /// A fixed presentation keeps its own exit hold: a card unmounts when
    /// its fade ends, a sheet when its slide does.
    #[test]
    fn static_presentation_keeps_its_own_exit_hold() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            for (presentation, hold) in [
                (ModalPresentation::Centered, EXIT_MS),
                (ModalPresentation::Top, EXIT_MS),
                (ModalPresentation::Sheet, SHEET_EXIT_MS),
            ] {
                let props =
                    ModalProps { presentation: Reactive::Static(presentation), ..Default::default() };
                match classify(Modal(props)) {
                    P::Presence { exit_ms, .. } => {
                        assert_eq!(exit_ms, Some(hold as u32), "{presentation:?}")
                    }
                    other => panic!("Modal should be a presence, got {}", kind(&other)),
                }
            }
        });
    }

    /// `Centered` keeps the exact container it had before `Top` existed:
    /// centered on both axes, padded by every inset, no offset.
    #[test]
    fn centered_container_is_unchanged_by_top() {
        with_test_world(|| {
            let insets = EdgeInsets { top: 47.0, right: 5.0, bottom: 34.0, left: 6.0 };
            let rules = resolve_style(&placement_container_style(
                ModalPresentation::Centered,
                insets,
                900.0,
                // Ignored by every arm but `Top`.
                Some(200.0),
            ));
            assert_eq!(rules.justify_content, Some(JustifyContent::Center));
            assert_eq!(rules.align_items, Some(AlignItems::Center));
            let px = |l: &Option<Tokenized<Length>>| l.as_ref().map(|t| t.resolve());
            assert_eq!(px(&rules.padding_top), Some(Length::Px(47.0)));
            assert_eq!(px(&rules.padding_right), Some(Length::Px(5.0)));
            assert_eq!(px(&rules.padding_bottom), Some(Length::Px(34.0)));
            assert_eq!(px(&rules.padding_left), Some(Length::Px(6.0)));
        });
    }

    #[test]
    fn top_offset_explicit_value_is_honored() {
        with_test_world(|| {
            assert_eq!(resolve_top_offset(Some(80.0), 900.0), 80.0);
            // Flush to the safe top is a legitimate request.
            assert_eq!(resolve_top_offset(Some(0.0), 900.0), 0.0);
            assert_eq!(resolve_top_offset(Some(-10.0), 900.0), 0.0);
            let rules = resolve_style(&placement_container_style(
                ModalPresentation::Top,
                EdgeInsets::ZERO,
                900.0,
                Some(80.0),
            ));
            assert_eq!(
                rules.padding_top.as_ref().map(|t| t.resolve()),
                Some(Length::Px(80.0))
            );
        });
    }

    #[test]
    fn top_offset_default_is_a_fraction_of_the_safe_height() {
        with_test_world(|| {
            assert_eq!(resolve_top_offset(None, 1000.0), 1000.0 * TOP_OFFSET_FRACTION);
            assert_eq!(resolve_top_offset(None, 800.0), 800.0 * TOP_OFFSET_FRACTION);
        });
    }

    /// On a viewport too short for the offset AND a usable card, the offset
    /// gives way: the card keeps `MODAL_MIN_HEIGHT_FIT` above a margin and
    /// never runs off the bottom.
    #[test]
    fn top_offset_gives_way_on_a_short_viewport() {
        with_test_world(|| {
            let safe = 260.0;
            let offset = resolve_top_offset(Some(120.0), safe);
            assert_eq!(offset, safe - MODAL_EDGE_MARGIN - MODAL_MIN_HEIGHT_FIT);
            let cap = modal_max_height(ModalPresentation::Top, safe, Some(120.0));
            assert_eq!(cap, MODAL_MIN_HEIGHT_FIT);
            assert!(offset + cap + MODAL_EDGE_MARGIN <= safe, "card fits the safe rect");
        });
    }

    /// A top-anchored card is capped to the room BELOW its offset (minus
    /// the bottom margin), so tall content scrolls inside the card instead
    /// of pushing it off the bottom of the screen.
    #[test]
    fn top_cap_is_the_room_below_the_offset() {
        with_test_world(|| {
            let safe = 900.0;
            let offset = resolve_top_offset(None, safe);
            assert_eq!(
                modal_max_height(ModalPresentation::Top, safe, None),
                safe - offset - MODAL_EDGE_MARGIN
            );
            assert_eq!(
                modal_max_height(ModalPresentation::Top, safe, Some(100.0)),
                safe - 100.0 - MODAL_EDGE_MARGIN
            );
            // The `Top` request never leaks into the other arms.
            assert_eq!(
                modal_max_height(ModalPresentation::Centered, safe, Some(100.0)),
                effective_modal_max_height(safe)
            );
        });
    }

    /// A top-anchored card drops toward the edge it hangs from; a centered
    /// card still rises the same 14px it always did.
    #[test]
    fn top_card_enters_from_above_centered_unchanged() {
        assert_eq!(enter_offset(ModalPresentation::Centered, false, 500.0), CARD_SLIDE_PX);
        assert_eq!(enter_offset(ModalPresentation::Top, false, 500.0), -CARD_SLIDE_PX);
        assert_eq!(enter_offset(ModalPresentation::Sheet, false, 500.0), 500.0);
    }

    /// The `Top` surface is a width-capped card, like `Centered`: the
    /// author width is honored and viewport-capped, not stretched like a
    /// sheet's.
    #[test]
    fn top_surface_is_width_capped_like_a_card() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            runtime_core::viewport_size().set(runtime_core::ViewportSize {
                width: 800.0,
                height: 1000.0,
            });
            idea_theme::testing::commit();
            let portal = assemble_overlay(
                ModalParts::body(runtime_core::text("hi").into_element()),
                Ref::new(),
                Ref::new(),
                None,
                1200.0,
                ModalPresentation::Top,
                Reactive::Static(None),
                None,
                &ModalSlotStyles::default(),
            );
            let rules = surface_rules(portal);
            assert_eq!(laid_out_width(&rules), 800.0 - MODAL_EDGE_MARGIN * 2.0);
            let offset = resolve_top_offset(None, 1000.0);
            assert_eq!(
                rules.max_height.as_ref().map(|t| t.resolve()),
                Some(Length::Px(1000.0 - offset - MODAL_EDGE_MARGIN))
            );
        });
    }

    fn portal_for(presentation: ModalPresentation) -> Element {
        assemble_overlay(
            ModalParts::body(runtime_core::text("hi").into_element()),
            Ref::new(),
            Ref::new(),
            None,
            DEFAULT_MODAL_WIDTH,
            presentation,
            Reactive::Static(None),
            None,
            &ModalSlotStyles::default(),
        )
    }

    /// Walk `[container] → [backdrop, card]` and return the avoider's
    /// behaviour.
    fn avoider_behavior(portal: Element) -> runtime_core::KeyboardAvoidBehavior {
        let mut portal_children = match classify(portal) {
            P::Portal { children, .. } => children,
            _ => panic!("assemble_overlay should build a Portal"),
        };
        let mut layers = match classify(portal_children.remove(0)) {
            P::View { children, .. } => children,
            _ => panic!("portal child should be the placement container"),
        };
        assert_eq!(layers.len(), 2, "container holds [backdrop, card] in every presentation");
        avoider(layers.remove(1)).0
    }

    /// The cards and the sheet LIFT clear of the keyboard without
    /// re-laying out; a full-screen surface must SHRINK instead. Lifted by
    /// the keyboard's height, a surface as tall as the screen would carry
    /// its header and title off the top (LumiTask #434's keyboard half).
    #[test]
    fn regression_full_screen_shrinks_for_the_keyboard_instead_of_lifting() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            for presentation in [ModalPresentation::Centered, ModalPresentation::Top, ModalPresentation::Sheet] {
                assert_eq!(
                    avoider_behavior(portal_for(presentation)),
                    runtime_core::KeyboardAvoidBehavior::Translate,
                    "{presentation:?} lifts clear of the keyboard without re-laying out"
                );
            }
            assert_eq!(
                avoider_behavior(portal_for(ModalPresentation::FullScreen)),
                runtime_core::KeyboardAvoidBehavior::Padding,
                "a full-screen surface ends at the keyboard; lifting it would push its header off screen"
            );
        });
    }

    /// The avoider's resolved background, or `None` when it paints nothing.
    fn avoider_background(portal: Element) -> Option<String> {
        let mut portal_children = match classify(portal) {
            P::Portal { children, .. } => children,
            _ => panic!("Modal renders a portal"),
        };
        let mut layers = match classify(portal_children.remove(0)) {
            P::View { children, .. } => children,
            _ => panic!("portal child is the placement container"),
        };
        match classify(layers.remove(1)) {
            P::View { keyboard_avoid: Some(_), style: Some(TStyle::App(app)), .. } => {
                resolve_style(&app).background.as_ref().map(|t| format!("{:?}", t.resolve()))
            }
            P::View { keyboard_avoid: Some(_), style: Some(TStyle::AppFn(f)), .. } => {
                resolve_style(&f()).background.as_ref().map(|t| format!("{:?}", t.resolve()))
            }
            P::View { keyboard_avoid: Some(_), .. } => None,
            _ => panic!("card layer must be a keyboard_avoiding_view"),
        }
    }

    /// LumiTask #504: on iOS Safari the measured keyboard includes the
    /// translucent accessory bar and URL pill, and the `Padding` avoider
    /// grows that strip OUTSIDE the surface. Unpainted, the page under the
    /// modal showed through it. A full-screen avoider paints the surface's
    /// own background; the others paint nothing, or a sheet's or card's
    /// scrim beside it would go solid.
    #[test]
    fn regression_504_full_screen_paints_the_strip_above_the_keyboard() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            idea_theme::testing::commit();
            let surface = resolve_style(&ModalStyles::surface().into_style_application()).background.as_ref().map(|t| format!("{:?}", t.resolve()));
            assert!(surface.is_some(), "the surface slot has a background");
            assert_eq!(
                avoider_background(portal_for(ModalPresentation::FullScreen)),
                surface,
                "the keyboard's padding is painted as the surface, not left open onto the page"
            );
            for presentation in [ModalPresentation::Centered, ModalPresentation::Top, ModalPresentation::Sheet] {
                assert_eq!(avoider_background(portal_for(presentation)), None, "{presentation:?} keeps its scrim visible");
            }
        });
    }

    /// LumiTask #434: a full-screen surface fills the viewport whatever its
    /// content: full width with no card caps (the slot's 560 max and 320
    /// min), grown along the column rather than capped at a height, square
    /// and borderless.
    #[test]
    fn full_screen_surface_fills_the_viewport_with_no_card_frame() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            runtime_core::viewport_size().set(runtime_core::ViewportSize { width: 390.0, height: 844.0 });
            idea_theme::testing::commit();
            let rules = surface_rules(portal_for(ModalPresentation::FullScreen));
            let len = |l: &Option<Tokenized<Length>>| l.as_ref().map(|t| t.resolve());
            assert_eq!(len(&rules.width), Some(Length::pct(100.0)));
            assert_eq!(len(&rules.max_width), Some(Length::pct(100.0)), "the card's 560 cap is lifted");
            assert_eq!(len(&rules.min_width), Some(Length::Px(0.0)), "the card's 320 floor is lifted");
            assert_eq!(len(&rules.max_height), None, "the surface fills, it is not capped");
            assert_eq!(rules.flex_grow.as_ref().map(|t| t.resolve()), Some(1.0));
            for corner in [
                &rules.border_top_left_radius,
                &rules.border_top_right_radius,
                &rules.border_bottom_left_radius,
                &rules.border_bottom_right_radius,
            ] {
                assert_eq!(len(corner), Some(Length::Px(0.0)), "a screen has square corners");
            }
            for side in [
                &rules.border_top_width,
                &rules.border_right_width,
                &rules.border_bottom_width,
                &rules.border_left_width,
            ] {
                assert_eq!(side.as_ref().map(|t| t.resolve()), Some(0.0), "and no border");
            }
        });
    }

    /// The safe-area insets are the surface's padding (its background runs
    /// under the notch and home indicator, its content stops short of
    /// them), and the placement container adds none of its own. Under the
    /// keyboard the bottom inset collapses, stated as zero.
    #[test]
    fn full_screen_takes_the_safe_area_as_its_own_padding() {
        with_test_world(|| {
            let insets = EdgeInsets { top: 47.0, right: 0.0, bottom: 34.0, left: 0.0 };
            let px = |l: &Option<Tokenized<Length>>| match l.as_ref().map(|t| t.resolve()) {
                Some(Length::Px(v)) => v,
                other => panic!("expected px, got {other:?}"),
            };

            let rules = full_screen_surface_rules(insets, 0.0);
            assert_eq!(px(&rules.padding_top), 47.0);
            assert_eq!(px(&rules.padding_bottom), 34.0);
            assert_eq!(px(&rules.padding_left), 0.0);
            assert_eq!(px(&rules.padding_right), 0.0);

            let under_keyboard = full_screen_surface_rules(insets, 300.0);
            assert_eq!(px(&under_keyboard.padding_bottom), 0.0, "no home indicator to clear under the keyboard");
            assert_eq!(px(&under_keyboard.padding_top), 47.0);

            let inline = resolve_style(&placement_container_style(ModalPresentation::FullScreen, insets, 0.0, None));
            for side in [&inline.padding_top, &inline.padding_right, &inline.padding_bottom, &inline.padding_left] {
                assert_eq!(px(side), 0.0, "the surface carries the insets, not the container");
            }
        });
    }

    /// The footer sits at the bottom edge however short the body is: the
    /// scroller between header and footer GROWS into the height, where a
    /// card's scroller hugs its content up to a cap.
    #[test]
    fn full_screen_scroller_grows_to_pin_the_footer_to_the_bottom() {
        with_test_world(|| {
            install_idea_theme(light_theme());
            let mut kids = surface_children(sectioned_portal(ModalPresentation::FullScreen, &ModalSlotStyles::default()));
            assert_eq!(kids.len(), 3);
            kids.pop();
            let scroller = kids.pop().unwrap();
            let style = match classify(scroller) {
                P::ScrollView { style: Some(style), .. } => style,
                _ => panic!("the middle child is a styled scroller"),
            };
            #[cfg(not(idealyst_premint))]
            {
                let rules = style.resolve();
                assert_eq!(rules.flex_grow.as_ref().map(|t| t.resolve()), Some(1.0));
                assert_eq!(rules.flex_basis.as_ref().map(|t| t.resolve()), Some(Length::Px(0.0)));
                assert_eq!(rules.max_height.as_ref().map(|t| t.resolve()), None);
            }
            #[cfg(idealyst_premint)]
            drop(style);
        });
    }

    #[test]
    fn full_screen_cap_is_the_whole_safe_height() {
        with_test_world(|| {
            assert_eq!(modal_max_height(ModalPresentation::FullScreen, 763.0, None), 763.0);
        });
    }

    /// No scrim over a screen, and it arrives from below like a sheet but
    /// leaves at a card's pace (it fades where it stands).
    #[test]
    fn full_screen_motion_rises_in_and_fades_out() {
        with_test_world(|| {
            assert!(fills_viewport(ModalPresentation::FullScreen));
            for p in [ModalPresentation::Centered, ModalPresentation::Top, ModalPresentation::Sheet] {
                assert!(!fills_viewport(p), "{p:?} hugs its content");
            }
            assert_eq!(enter_offset(ModalPresentation::FullScreen, false, 500.0), SCREEN_SLIDE_PX);
            assert_eq!(exit_hold_ms(ModalPresentation::FullScreen), EXIT_MS);
        });
    }
}
