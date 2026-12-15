//! `Popover` — an element-anchored overlay with no backdrop scrim.
//!
//! A robot `test_id` names the wrapper. Enter and exit hold that id and `<id>_panel` for
//! the moving surface.
//!
//! Typical use is for menu / dropdown / contextual UI that follows
//! a trigger element. The host owns:
//!
//! 1. A `Signal<bool>` for open/closed state.
//! 2. A `Ref<H>` on the trigger element so the popover can be
//!    anchored to it.
//!
//! ```ignore
//! let trigger: Ref<ButtonHandle> = Ref::new();
//! let open = signal(false);
//! ui! {
//!     Pressable(
//!         label = "Options".to_string(),
//!         on_click = move || open.set(true),
//!         intent = Neutral.into_rc()
//!     ).bind(trigger)
//!     if open.get() {
//!         Popover(
//!             target = AnchorTarget::from(trigger),
//!             side = ElementSide::Below,
//!             on_dismiss = move || open.set(false)
//!         ) {
//!             Stack {
//!                 Pressable(label = "Edit".to_string(), on_click = on_edit, intent = Ghost.into_rc())
//!                 Pressable(label = "Delete".to_string(), on_click = on_delete, intent = Danger.into_rc())
//!             }
//!         }
//!     }
//! }
//! ```
//!
//! The popover has no *visible* scrim — the page behind it stays
//! visually unchanged. It dismisses two ways:
//!
//! - **Escape** (via the underlying portal's `on_dismiss`).
//! - **Outside click**: an invisible, full-bleed backdrop sits behind
//!   the surface and routes a tap *outside* the popover to `on_dismiss`
//!   (mirroring [`Modal`](super::modal::Modal)'s backdrop-press
//!   behaviour). The backdrop is fully transparent, so the page looks
//!   unscrimmed — but a tap anywhere off the surface closes the popover,
//!   the near-universal dropdown/menu UX. A tap *on* the surface lands on
//!   the surface (painted above the backdrop) and is not treated as
//!   "outside", so it doesn't dismiss.
//!
//! Note this means the page behind a popover is not click-through
//! while it's open — the first outside tap is consumed to dismiss it.
//! That's the standard menu behaviour and matches `Modal`. `on_dismiss`
//! is only wired to the backdrop when the host supplied it; with no
//! `on_dismiss` the backdrop is inert (an outside tap is swallowed but
//! does nothing) so an unwired popover can't silently no-op-close.
//!
//! Below `Sm` (unless `sheet_on_phone = false`) the same contents open in
//! a bottom sheet instead, chosen when the popover mounts. The sheet
//! slides in as it mounts and out when the host's `if` drops it. Its
//! scrim, Escape and back close it and run `on_dismiss`; with no
//! `on_dismiss` they still close it, because a sheet covers the screen.
//!
//! `bare = true` drops the surface: no fill, border, padding, corner
//! radius, shadow or width floor. Use it when the content is itself the
//! box (a search field opened under its glyph), and give that box
//! [`popover_shadow`] so it lifts in its own shape. Restyling the surface
//! slot to look bare does not work: the radius, shadow and width floor
//! come from separate places and keep drawing a panel round the content.

use std::rc::Rc;

use runtime_core::primitives::overlay::{overlay, BackdropMode};
use runtime_core::primitives::portal::{AnchorTarget, ElementAlign, ElementSide, ViewportPlacement};
use runtime_core::{
    component, component_styles, stylesheet, ui, ChildList, Color, Element, FlexDirection, IdealystSchema,
    IntoElement, Length, Position, Reactive, Ref, StyleApplication, StyleRules, StyleSheet, Tokenized,
    ViewHandle,
};

use crate::theme::IdeaThemeRef;

component_styles! {
    /// The styled sections of [`Popover`]. The width floor is the
    /// component's `min_width` prop (inline layer), not part of the slot.
    pub Popover<IdeaThemeRef> {
        slot surface {
            base(t) {
                background: t.color.surface(),
                padding: t.spacing.sm(),
                border_radius: t.radius.md(),
                border_width: 1.0,
                border_color: t.color.border(),
                gap: t.spacing.xs(),
                flex_direction: FlexDirection::Column,
                shadow: popover_shadow(),
            }
            transitions {
                background: 250ms EaseInOut,
                border_color: 250ms EaseInOut,
            }
        }
    }
}

/// The shadow that lifts a popover off the page. A [`Popover`] with
/// `bare = true` draws none of its own; the content it holds wears this
/// on its own box, in that box's shape.
pub fn popover_shadow() -> runtime_core::Shadow {
    runtime_core::Shadow { x: 0.0, y: 6.0, blur: 18.0, color: Color("rgba(15, 17, 21, 0.18)".into()).into() }
}

/// Default `PopoverProps::min_width`, in px.
pub const POPOVER_DEFAULT_MIN_WIDTH: f32 = 180.0;

/// A layout-neutral (out-of-flow) wrapper sheet for the
/// `view(vec![catcher, anchored])` the Popover returns. Both children are
/// portals that render at the viewport root, so the wrapper holds no
/// visible content — but as a plain in-flow `view` it would still be a
/// flex item, so a gapped/centered parent would *shift its siblings* when
/// the popover mounts/unmounts (the "the popover button moves on open/close"
/// report). `position: absolute` takes the wrapper out of flow entirely, so
/// the trigger stays put. (Same fix the `if`-without-else macro lowering
/// applies to its empty branch.)
pub(crate) fn out_of_flow_wrapper_sheet() -> Rc<StyleSheet> {
    PopoverWrapperSheet::sheet()
}

// `stylesheet!` (LINK-time registration), not `premint_as`: a Popover's
// sheets first construct when it OPENS, and the premint dump's crawl
// mounts routes without opening anything — a runtime-registered identity
// here got no build-time CSS and `--premint-only` panicked on the first
// open (same category as Modal's search-dialog repro).
stylesheet! {
    PopoverWrapperSheet<()> {
        base(_t) {
            position: Position::Absolute,
        }
    }
}

/// The surface's animation layer: the view `pop_in` fades and scales.
/// A separate layer from the surface because the surface's style is
/// reactive (`min_width`), and the start-transparent rule must sit on a
/// STATIC style — a reactive one re-applying would zero the alpha again
/// while the popover is open (see `pop_in::pop_in_start_rules`).
fn pop_in_layer_sheet() -> Rc<StyleSheet> {
    PopoverPopInSheet::sheet()
}

stylesheet! {
    // A `bare` popover's surface: a column and nothing else.
    PopoverBareSurfaceSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
        }
    }
}

stylesheet! {
    PopoverPopInSheet<()> {
        base(_t) {
            flex_direction: FlexDirection::Column,
            opacity: 0.0,
        }
    }
}

/// A full-bleed, fully transparent backdrop sheet. It catches the
/// outside tap (so the popover can dismiss on outside-click) without
/// dimming or recoloring the page behind it — the popover stays
/// scrim-less to the eye. Absolutely positioned with zero insets so it
/// fills the portal behind the anchored surface.
fn transparent_backdrop_sheet() -> Rc<StyleSheet> {
    PopoverBackdropSheet::sheet()
}

stylesheet! {
    PopoverBackdropSheet<()> {
        base(_t) {
            position: Position::Absolute,
            top: Length::Px(0.0),
            left: Length::Px(0.0),
            right: Length::Px(0.0),
            bottom: Length::Px(0.0),
            background: Color("transparent".into()),
        }
    }
}

/// A FULLSCREEN, transparent outside-click catcher portal. Rendered *behind*
/// an anchored surface so a press anywhere off the surface — any button,
/// right-click included (`BackdropMode::Dismiss`) — fires `on_dismiss`
/// (an anchored overlay's own `Dismiss` backdrop only fills its small anchored
/// box, so a click truly away from the surface would miss it). Shared by
/// `Popover` and `Menu` — both want the universal dropdown "click-outside
/// closes" behavior. `None` on_dismiss → an inert catcher (the tap is consumed
/// but does nothing), so an unwired overlay can't silently no-op-close.
///
/// `trap_focus(false)` is LOAD-BEARING, not a default restated. `overlay()`
/// defaults the trap ON (it exists for `Modal`, whose content lives inside
/// the trapping portal), and a trapping portal installs a document-level
/// `focusin` listener that bounces focus back to its own first focusable
/// child. This catcher is EMPTY and is a SIBLING of the anchored surface, so
/// a trap here bounced focus out of the surface the moment anything in it was
/// focused: a text input inside a `Popover`/`Menu` could not be focused or
/// typed into at all (the press landed, focus was yanked to the catcher root).
/// A catcher's whole job is the outside tap; it must never own focus.
///
/// While its branch is held for an exit animation the catcher stops taking
/// clicks: it is invisible and full-screen, so a click in that window (on
/// the trigger, right after Escape) landed on it, re-dismissed a surface
/// that was already closing, and never reached what the reader clicked.
pub(crate) fn dismiss_catcher(on_dismiss: Option<Rc<dyn Fn()>>) -> Element {
    let leaving = runtime_core::signal(false);
    runtime_core::hold_on_exit(0, move || leaving.set(true));
    let backdrop = move || {
        let app = StyleApplication::new(transparent_backdrop_sheet());
        if leaving.get() {
            app.with_inline(StyleRules {
                pointer_events: Some(runtime_core::PointerEvents::None),
                ..Default::default()
            })
        } else {
            app
        }
    };
    let mut c = overlay(Vec::new())
        // FullScreen so the portal (and its inset-0 backdrop) is viewport-sized
        // — the default Center placement would size the portal to its (empty)
        // content, collapsing the catcher to 0×0.
        .placement(ViewportPlacement::FullScreen)
        .backdrop(BackdropMode::Dismiss)
        .backdrop_style(backdrop)
        .trap_focus(false);
    if let Some(d) = on_dismiss {
        c = c.on_dismiss(move || (d)());
    }
    c.into_element()
}

// Reactive-by-default: `#[props]` wraps the scalar data props (`side`/`align`
// enums, `offset`) → `Reactive<…>`. `target` is an anchor handle
// (`#[prop(static)]`, ref-like — like `Ref`), `on_dismiss` is an `Rc` handler
// (auto-skipped), and `children` is a `Vec<Element>` (auto-skipped).
#[runtime_core::props(styles = PopoverStyles)]
#[derive(IdealystSchema)]
pub struct PopoverProps {
    /// Robot id for the surface and its work. Parts use the same id with a suffix.
    #[prop(static)]
    pub test_id: Option<&'static str>,
    /// The element to anchor against. Construct via
    /// `AnchorTarget::from(some_ref)` where `some_ref` is a `Ref<H>`
    /// to any primitive whose handle implements `AnchorableHandle`.
    #[prop(static)]
    pub target: Option<AnchorTarget>,
    /// Which side of the target the popover sits on. Default:
    /// `ElementSide::Below`.
    pub side: ElementSide,
    /// Alignment along the anchor's edge. Default: `ElementAlign::Start`.
    pub align: ElementAlign,
    /// Gap in pixels between the anchor and the popover. Default 4.
    #[schema(constraint = "pixels, >= 0")]
    pub offset: f32,
    /// Narrowest the surface may be, in px. Default 180, so a short menu
    /// still reads as a panel; `0.0` sizes the popover to its content (e.g.
    /// a list of zoom levels under a narrow field). The surface still grows
    /// past it for wider content.
    #[schema(constraint = "pixels, >= 0")]
    pub min_width: f32,
    /// Fires on Escape and on an outside click (a tap anywhere off the
    /// popover surface). Flip your open-state signal here. When unset,
    /// the anchored popover can't dismiss itself — Escape and the outside
    /// tap are swallowed but do nothing. A phone's sheet closes either way.
    pub on_dismiss: Option<Rc<dyn Fn()>>,
    /// Popover surface contents.
    pub children: Vec<Element>,
    /// Below `Sm`, show the contents in a bottom sheet rather than beside
    /// `target`: a panel pinned to a small trigger is hard for a thumb to
    /// reach and the screen's edge clips it. Default `true`; `false` keeps
    /// the anchored surface at every width.
    #[prop(static)]
    pub sheet_on_phone: bool,
    /// No surface: no fill, border, padding, corner radius, shadow or
    /// width floor (`min_width` is ignored). The content's own box is
    /// the only one drawn, and carries its own elevation
    /// ([`popover_shadow`]) — a search field opened under its glyph.
    /// Placement, dismissal, the opening fade and `styles` still apply.
    #[prop(static)]
    pub bare: bool,
}

impl Default for PopoverProps {
    fn default() -> Self {
        Self {
            test_id: None,
            target: None,
            side: Reactive::Static(ElementSide::Below),
            align: Reactive::Static(ElementAlign::Start),
            offset: Reactive::Static(4.0),
            min_width: Reactive::Static(POPOVER_DEFAULT_MIN_WIDTH),
            on_dismiss: None,
            children: Vec::new(),
            sheet_on_phone: true,
            bare: false,
            styles: Default::default(),
        }
    }
}

/// Renders a visually scrim-less surface anchored to `target`, holding
/// the composed children. A tap outside the surface (or Escape)
/// dismisses via `on_dismiss`.
///
/// `target` is `Option` because the host gates the popover behind an
/// open-state signal and only fills the anchor `Ref` once the trigger has
/// mounted — so a popover can legitimately be built for one frame with no
/// target yet. When `target` is `None` there's nothing to anchor to, so
/// this renders an empty (no-op) element rather than panicking. The host
/// supplies a real `AnchorTarget` once the trigger is bound.
#[component(children)]
pub fn Popover(props: PopoverProps) -> Element {
    let test_id = props.test_id;
    // A press inside often closes the popover; work it starts keeps its
    // reply while whatever opened the popover stays (see `mark_overlay`).
    runtime_core::mark_overlay();
    // No anchor → nothing to position against. Degrade to an empty,
    // layout-free element instead of panicking (pinned by the
    // `none_target_*` tests below).
    let Some(target) = props.target else {
        return runtime_core::view(Vec::new()).into_element();
    };

    let min_width = props.min_width.clone();
    // The popover is held mounted while it fades out (`pop_in`). Its
    // content is whatever the caller put there, still live for that
    // moment; taking it out of hit testing keeps a second click from
    // landing on a control that is on its way out.
    let leaving = runtime_core::signal(false);
    runtime_core::hold_on_exit(0, move || leaving.set(true));
    let bare = props.bare;
    let surface_style = PopoverStyles::surface()
        .inline_with(move || StyleRules {
            min_width: Some(Tokenized::Literal(Length::Px(min_width.get()))),
            pointer_events: leaving.get().then_some(runtime_core::PointerEvents::None),
            ..Default::default()
        })
        .overridden(props.styles.surface.as_ref());
    // A bare popover keeps none of the slot's look: stripping it property
    // by property left the radius, shadow and width floor drawing a box
    // round the content.
    let surface_override = props.styles.surface.clone();
    let bare_style = move || {
        let mut app = StyleApplication::new(PopoverBareSurfaceSheet::sheet());
        if let Some(o) = &surface_override {
            app = app.with_inline((*o.resolve(&Default::default())).clone());
        }
        if leaving.get() {
            app = app.with_inline_merged(StyleRules {
                pointer_events: Some(runtime_core::PointerEvents::None),
                ..Default::default()
            });
        }
        app
    };

    let mut content: Vec<Element> = Vec::with_capacity(props.children.len());
    for c in props.children {
        ChildList::append_to(c, &mut content);
    }
    // Mounting a popover is opening it, so the width now decides: below
    // `Sm`, the same contents in a sheet that slides in as it mounts and
    // out when the host's `if` drops it. Its scrim closes it even without
    // `on_dismiss`: a sheet covers the screen, so one that cannot be
    // closed would trap it.
    if super::picker_sheet::SheetChoice::new(props.sheet_on_phone).now() {
        let body = std::cell::RefCell::new(Some(content));
        return super::picker_sheet::picker_sheet(test_id, props.on_dismiss.clone(), move || {
            body.borrow_mut().take().unwrap_or_default()
        });
    }
    // The surface arrives with a quick fade and slight scale (`pop_in`),
    // carried by a static layer around it.
    let pop_layer: Ref<ViewHandle> = Ref::new();
    crate::components::pop_in::pop_in(props.test_id, pop_layer);
    let layer_style = || StyleApplication::new(pop_in_layer_sheet());
    let surface = if bare {
        ui! {
            view(style = layer_style, bind = pop_layer) {
                view(style = bare_style) { content }
            }
        }
    } else {
        ui! {
            view(style = layer_style, bind = pop_layer) {
                view(style = surface_style) { content }
            }
        }
    };

    // Outside-click dismissal: a FULLSCREEN, transparent dismiss catcher
    // rendered *behind* the anchored surface. An anchored overlay's own
    // `Dismiss` backdrop only fills its small anchored box (the portal is
    // positioned at the trigger; there's no `position: fixed` to escape
    // it), so a click truly *away* from the surface misses it and the
    // popover never closes. A fullscreen `overlay()` portal IS
    // viewport-sized, so its transparent Dismiss backdrop catches every
    // outside click and fires `on_dismiss`. A tap *on* the surface lands on
    // the surface (rendered after the catcher, so above it) and never
    // reaches the catcher, so it doesn't dismiss. (Same fix as `Select`.)
    let surface = crate::testing::tag(surface, crate::testing::part(test_id, "panel"));
    let dismiss = props.on_dismiss;
    let catcher = crate::testing::tag(dismiss_catcher(dismiss.clone()), crate::testing::part(test_id, "backdrop"));

    // The anchored surface sits ABOVE the catcher (same layer, rendered
    // after). Its own backdrop is None — the catcher owns outside-click
    // dismissal; Escape still closes via this `on_dismiss`.
    // TODO(reactive-sweep): route `side`/`align`/`offset` reactively into the
    // `anchored_overlay` placement. They're consumed by value as builder args
    // (`.side()/.align()/.offset()`) that drive STRUCTURE (portal anchoring),
    // not a style closure — a live signal would need the anchored overlay
    // rebuilt on change. The host gates the popover behind an open-signal and
    // rebuilds it on toggle, so a value change between opens is picked up.
    let anchored = {
        let mut a = runtime_core::anchored_overlay(target, vec![surface])
            .side(props.side.get())
            .align(props.align.get())
            .offset(props.offset.get())
            .backdrop(BackdropMode::None)
            .trap_focus(false);
        if let Some(d) = dismiss {
            a = a.on_dismiss(move || (d)());
        }
        a.into_element()
    };

    // Out-of-flow wrapper: both children are viewport portals, so the
    // wrapper must not occupy a flex slot or it shifts the trigger's
    // siblings on open/close (see `out_of_flow_wrapper_sheet`).
    with_test_id!(runtime_core::view(vec![catcher, anchored]), test_id)
        .with_style(out_of_flow_wrapper_sheet())
        .into_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{classify, P};
    use idea_theme::testing::with_test_world;

    /// Regression: building a `Popover` with `target: None` used to
    /// `.expect()` and panic. A host gates the popover behind an
    /// open-state signal and fills the anchor `Ref` only after the
    /// trigger mounts, so a `None` target is a legitimate transient
    /// state. It must degrade to a harmless empty element, not crash.
    #[test]
    fn none_target_does_not_panic() {
        with_test_world(|| {
            // Must not panic.
            let el = Popover(PopoverProps {
                target: None,
                children: vec![runtime_core::text("hi").into_element()],
                sheet_on_phone: false,
                ..Default::default()
            });
            // Degenerate output: a plain (childless) view — there's nothing to
            // anchor so nothing is rendered. A *targeted* popover is a View too
            // (catcher + anchored), so distinguish on child count: None = empty.
            match classify(el) {
                P::View { children, .. } => assert!(
                    children.is_empty(),
                    "a None-target Popover must render an EMPTY View (nothing to anchor)"
                ),
                _ => panic!("a None-target Popover must render an empty View, not panic / build a Portal"),
            }
    });
    }

    /// Regression: an outside click dismisses. Like `Select`, the popover
    /// composes a FULLSCREEN dismiss catcher (a viewport-sized `overlay()`
    /// portal whose transparent backdrop is a `Pressable` wired to
    /// `on_dismiss`) *behind* the anchored surface. An anchored overlay's
    /// own backdrop only fills its small anchored box, so a click away from
    /// the surface would miss it — the fullscreen catcher is what makes
    /// click-away actually close. If a refactor drops the catcher (or
    /// shrinks it from FullScreen), outside-click dismissal silently
    /// disappears and this test fails.
    #[test]
    fn outside_click_uses_fullscreen_catcher_behind_surface() {
        with_test_world(|| {
            use runtime_core::primitives::portal::{AnchorTarget, PortalTarget};
            use runtime_core::{PressableHandle, Ref};

            let trigger: Ref<PressableHandle> = Ref::new();
            let el = Popover(PopoverProps {
                target: Some(AnchorTarget::from(trigger)),
                children: vec![runtime_core::text("body").into_element()],
                sheet_on_phone: false,
                ..Default::default()
            });

            // Top level: a View wrapping [catcher, anchored].
            let mut kids = match classify(el) {
                P::View { children, .. } => children,
                _ => panic!("a targeted Popover should wrap [catcher, anchored] in a View"),
            };
            assert_eq!(kids.len(), 2, "Popover = fullscreen catcher + anchored surface");

            // child[0]: the fullscreen catcher portal. Its backdrop pressable is
            // the first portal child, and its target is the FullScreen viewport.
            match crate::test_support::portals(kids.remove(0)).remove(0) {
                P::Portal { mut children, target, .. } => {
                    assert!(
                        matches!(target, PortalTarget::Viewport(ViewportPlacement::FullScreen)),
                        "the catcher must be a FULLSCREEN viewport portal so its backdrop covers the page"
                    );
                    assert!(
                        !children.is_empty()
                            && matches!(classify(children.remove(0)), P::Pressable { .. }),
                        "the catcher's first child must be the tap-catching backdrop Pressable"
                    );
                }
                _ => panic!("Popover's first child must be the fullscreen catcher Portal"),
            }

            // child[1]: the anchored surface portal (backdrop None → no catcher
            // pressable of its own; the surface view is its content).
            assert!(
                matches!(classify(kids.remove(0)), P::Portal { .. }),
                "Popover's second child must be the anchored surface Portal"
            );
    });
    }

    /// Regression: a text input inside a `Popover` could not be focused or
    /// typed into. The catcher is built from `overlay()`, whose focus trap
    /// defaults ON (it exists for `Modal`, whose content sits INSIDE the
    /// trapping portal). Here the trapping portal is EMPTY and is a SIBLING
    /// of the anchored surface, so the web backend's document-level `focusin`
    /// bounce fired on every press inside the surface and yanked focus back
    /// to the catcher root — the input took the click and immediately lost
    /// focus, so nothing could be typed. NEITHER portal a Popover builds may
    /// trap focus: the catcher is a tap target, and the surface deliberately
    /// leaves focus where it is (a menu is not modal).
    #[test]
    fn regression_neither_popover_portal_traps_focus() {
        with_test_world(|| {
            use runtime_core::primitives::portal::AnchorTarget;
            use runtime_core::{PressableHandle, Ref};

            let trigger: Ref<PressableHandle> = Ref::new();
            let el = Popover(PopoverProps {
                target: Some(AnchorTarget::from(trigger)),
                // The shape that broke: a focusable child on the surface.
                children: vec![
                    runtime_core::text_input(runtime_core::signal(String::new()), |_| {})
                        .into_element(),
                ],
                sheet_on_phone: false,
                ..Default::default()
            });

            let kids = match classify(el) {
                P::View { children, .. } => children,
                _ => panic!("a targeted Popover should wrap [catcher, anchored] in a View"),
            };
            assert_eq!(kids.len(), 2, "Popover = fullscreen catcher + anchored surface");

            for (i, portal) in kids.into_iter().flat_map(crate::test_support::portals).enumerate() {
                match portal {
                    P::Portal { trap_focus, .. } => assert!(
                        !trap_focus,
                        "Popover portal {i} traps focus — a trapping catcher/surface bounces \
                         focus out of the surface and makes an input in a popover untypable"
                    ),
                    _ => panic!("both of a Popover's children must be Portals"),
                }
            }
    });
    }

    /// The anchored surface's resolved `min_width`.
    fn surface_min_width(props: PopoverProps) -> Option<Tokenized<Length>> {
        use crate::test_support::TStyle;
        let props = PopoverProps { sheet_on_phone: false, ..props };
        let mut kids = match classify(Popover(props)) {
            P::View { children, .. } => children,
            _ => panic!("a targeted Popover wraps [catcher, anchored] in a View"),
        };
        let surface = match classify(kids.remove(1)) {
            P::Portal { mut children, .. } => children.remove(0),
            _ => panic!("the second child is the anchored Portal"),
        };
        // The anchored overlay hosts its content in a wrapper view (styled
        // only `pointer-events: auto`). Under it: the pop-in layer (the
        // first sheet-styled view, starting transparent), then the surface.
        let mut node = classify(surface);
        let mut layer_seen = false;
        let app = loop {
            match node {
                P::View { style: Some(style @ (TStyle::AppFn(_) | TStyle::App(_))), mut children, .. } => {
                    let app = match style {
                        TStyle::AppFn(f) => f(),
                        TStyle::App(a) => a,
                        _ => unreachable!(),
                    };
                    if layer_seen {
                        break app;
                    }
                    assert_eq!(
                        runtime_core::resolve_style(&app).opacity.as_ref().map(|o| o.resolve()),
                        Some(0.0),
                        "the pop-in layer starts transparent so the first frame doesn't flash"
                    );
                    layer_seen = true;
                    node = classify(children.remove(0));
                }
                P::View { style: None | Some(TStyle::Rules(_)), mut children, .. } if children.len() == 1 => {
                    node = classify(children.remove(0));
                }
                _ => panic!("expected the surface View under the anchored portal"),
            }
        };
        runtime_core::resolve_style(&app).min_width.clone()
    }

    fn targeted(min_width: Option<f32>) -> PopoverProps {
        use runtime_core::primitives::portal::AnchorTarget;
        use runtime_core::{PressableHandle, Ref};
        let trigger: Ref<PressableHandle> = Ref::new();
        let mut props = PopoverProps {
            target: Some(AnchorTarget::from(trigger)),
            children: vec![runtime_core::text("100%").into_element()],
            ..Default::default()
        };
        if let Some(w) = min_width {
            props.min_width = Reactive::Static(w);
        }
        props
    }

    // The surface's 180px floor was baked into the sheet with no prop, so a
    // popover of short items (zoom levels under a 72px field) could never be
    // narrower than 180px.
    #[test]
    fn regression_popover_min_width_is_not_overridable() {
        with_test_world(|| {
            idea_theme::theme::install_idea_theme(idea_theme::theme::light_theme());
            let px = |v: f32| Some(Tokenized::Literal(Length::Px(v)));
            assert_eq!(surface_min_width(targeted(None)), px(POPOVER_DEFAULT_MIN_WIDTH));
            assert_eq!(surface_min_width(targeted(Some(72.0))), px(72.0));
            assert_eq!(surface_min_width(targeted(Some(0.0))), px(0.0), "0 sizes to content");
        });
    }
}
