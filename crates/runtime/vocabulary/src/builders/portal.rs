//! Render-elsewhere builders: `portal()`, plus the `overlay()` /
//! `anchored_overlay()` compositions.
//!
//! `portal()` is the raw primitive; the two overlay builders are
//! build-time compositions that lower to a portal item with the
//! backdrop / content wiring added around the caller's children — they
//! have no payload or handler of their own.

use std::rc::Rc;

use runtime_shared::primitives::overlay::BackdropMode;
use runtime_shared::primitives::portal::{
    AnchorTarget, ElementAlign, ElementSide, PortalHandle, PortalLayer, PortalTarget, ViewportPlacement,
};
use runtime_shared::{
    pointer_button, EdgeInsets, Length, PointerEvents, Position, StyleRules, TouchEvent,
    TouchHandler, TouchPhase, TouchResponse,
};
use runtime_scene::{item, Element};
use runtime_world::{IntoValue, Value};

use crate::prims::{PortalPrim, PressablePrim, PrimCell};
use crate::style_attach::{IntoStyleProp, StyleProp};

use super::SceneChild;

/// Start a raw `portal` mounting its children at `target`. No backdrop
/// defaults — that's a caller concern; the common cases (modal, popover,
/// tooltip) are the [`overlay`] / [`anchored_overlay`] compositions.
pub fn portal(target: PortalTarget) -> PortalBuilder {
    PortalBuilder {
        prim: PortalPrim {
            target: Value::Const(target),
            on_dismiss: None,
            on_back: None,
            trap_focus: Value::Const(false),
            style: None,
            a11y: Default::default(),
            ref_fill: None,
        },
        children: Vec::new(),
        layer: PortalLayer::Normal,
    }
}

pub struct PortalBuilder {
    prim: PortalPrim,
    children: Vec<Element>,
    layer: PortalLayer,
}

impl PortalBuilder {
    pub fn child(mut self, child: impl SceneChild) -> Self {
        self.children.push(child.into_child());
        self
    }

    pub fn children(mut self, children: Vec<Element>) -> Self {
        self.children.extend(children);
        self
    }

    /// Fires when the platform requests dismissal (Android back, web
    /// Escape, iOS swipe-down). The host flips its open-state signal in
    /// response — the framework doesn't auto-unmount. Backdrop-tap
    /// dismissal is composition-level (a backdrop `pressable` child).
    pub fn on_dismiss(mut self, f: impl Fn() + 'static) -> Self {
        self.prim.on_dismiss = Some(Rc::new(f));
        self
    }

    /// Fires for the system Back alone, in place of `on_dismiss`, for an
    /// overlay where Back goes one step and Escape closes it. Unset, Back
    /// calls `on_dismiss`. Only Android sends Back to a portal.
    pub fn on_back(mut self, f: impl Fn() + 'static) -> Self {
        self.prim.on_back = Some(Rc::new(f));
        self
    }

    /// Confine keyboard / accessibility focus to the portal subtree
    /// until it closes. Default `false`.
    pub fn trap_focus(mut self, trap: bool) -> Self {
        self.prim.trap_focus = Value::Const(trap);
        self
    }

    pub fn style(mut self, style: impl IntoStyleProp) -> Self {
        self.prim.style = Some(style.into_style_prop());
        self
    }

    pub fn a11y(mut self, a11y: impl Into<crate::a11y_prop::A11yProp>) -> Self {
        self.prim.a11y = a11y.into();
        self
    }

    /// Receive the imperative-ref handle at mount.
    pub fn on_handle(mut self, fill: impl FnOnce(PortalHandle) + 'static) -> Self {
        self.prim.ref_fill = Some(Box::new(fill));
        self
    }

    /// The stacking layer ([`PortalLayer`]): `Topmost` keeps this portal
    /// above every normal portal, including ones mounted after it. It is
    /// the root's `z_index` ([`TOPMOST_PORTAL_Z`](runtime_shared::primitives::portal::TOPMOST_PORTAL_Z)),
    /// added to this portal's own `style` (a signal-class style, which
    /// carries no rules, cannot take it).
    pub fn layer(mut self, layer: PortalLayer) -> Self {
        self.layer = layer;
        self
    }

    pub fn build(self) -> Element {
        let mut prim = self.prim;
        if let Some(z) = layer_rules(self.layer) {
            prim.style = Some(match prim.style.take() {
                None => StyleProp::Static(Rc::new(z)),
                Some(style) => match with_unset_rules(style, z) {
                    Ok(style) | Err(style) => style,
                },
            });
        }
        item(PrimCell::new(prim), self.children)
    }
}

/// The root rules a portal layer adds (`None` for the normal layer).
fn layer_rules(layer: PortalLayer) -> Option<StyleRules> {
    layer.root_z_index().map(|z| StyleRules { z_index: Some(z), ..Default::default() })
}

// ===========================================================================
// overlay() — viewport-anchored composition
// ===========================================================================

/// Start a viewport-anchored overlay (modal, drawer, sheet). Defaults:
/// `Center` placement, `Dismiss` backdrop, focus-trap ON.
pub fn overlay() -> OverlayBuilder {
    OverlayBuilder {
        children: Vec::new(),
        placement: Value::Const(ViewportPlacement::default()),
        backdrop: Value::Const(BackdropMode::default()),
        backdrop_style: None,
        on_dismiss: None,
        on_back: None,
        trap_focus: Value::Const(true),
        content_style: None,
        ref_fill: None,
        click_through: Value::Const(false),
        layer: PortalLayer::Normal,
    }
}

pub struct OverlayBuilder {
    children: Vec<Element>,
    placement: Value<ViewportPlacement>,
    backdrop: Value<BackdropMode>,
    backdrop_style: Option<StyleProp>,
    on_dismiss: Option<Rc<dyn Fn()>>,
    on_back: Option<Rc<dyn Fn()>>,
    trap_focus: Value<bool>,
    content_style: Option<StyleProp>,
    ref_fill: Option<Box<dyn FnOnce(PortalHandle)>>,
    click_through: Value<bool>,
    layer: PortalLayer,
}

impl OverlayBuilder {
    pub fn child(mut self, child: impl SceneChild) -> Self {
        self.children.push(child.into_child());
        self
    }

    pub fn children(mut self, children: Vec<Element>) -> Self {
        self.children.extend(children);
        self
    }

    /// Where the content sits in the viewport — the same on every backend:
    /// `FullScreen` makes the content the whole viewport (so an
    /// `absolute; inset: 0` child fills the screen, and the content takes
    /// every tap — over a `Dismiss` backdrop, use `click_through` or a
    /// scrim of your own); `Top` / `Bottom` give it the full width at its
    /// natural height (top / bottom edge); `Left` / `Right` keep its natural
    /// size in the top corner; `Center` keeps its natural size (up to the
    /// viewport width) in the middle. An overlay with no children takes no
    /// taps, so an empty `FullScreen` overlay over a `Dismiss` backdrop is a
    /// click-away catcher. The table is on
    /// [`viewport_container_rules`](runtime_shared::primitives::portal::viewport_container_rules).
    pub fn placement(mut self, p: impl IntoValue<ViewportPlacement>) -> Self {
        self.placement = p.into_value();
        self
    }

    pub fn backdrop(mut self, b: impl IntoValue<BackdropMode>) -> Self {
        self.backdrop = b.into_value();
        self
    }

    pub fn backdrop_style(mut self, s: impl IntoStyleProp) -> Self {
        self.backdrop_style = Some(s.into_style_prop());
        self
    }

    pub fn on_dismiss(mut self, f: impl Fn() + 'static) -> Self {
        // Covers the backdrop-tap path too (the lowering clones this
        // into the backdrop's on_press). No `cycle` wrap needed —
        // writes stage until the driver flush by design.
        self.on_dismiss = Some(Rc::new(f));
        self
    }

    /// See [`PortalBuilder::on_back`].
    pub fn on_back(mut self, f: impl Fn() + 'static) -> Self {
        self.on_back = Some(Rc::new(f));
        self
    }

    pub fn trap_focus(mut self, t: impl IntoValue<bool>) -> Self {
        self.trap_focus = t.into_value();
        self
    }

    /// Let taps in the content's empty areas through to the page beneath
    /// (the ToastHost strip case): the content wrapper inherits the root's
    /// `pointer-events: none` instead of taking taps, and descendants opt
    /// back in with `pointer_events: Auto`. Orthogonal to `backdrop`,
    /// which decides whether a viewport-covering backdrop portal mounts.
    pub fn click_through(mut self, t: impl IntoValue<bool>) -> Self {
        self.click_through = t.into_value();
        self
    }

    /// The stacking layer ([`PortalLayer`]): `Topmost` keeps the overlay
    /// (its backdrop included) above every normal portal, including ones
    /// mounted after it — the ToastHost case.
    pub fn layer(mut self, layer: PortalLayer) -> Self {
        self.layer = layer;
        self
    }

    /// Style for the content wrapper view (the layer above the
    /// backdrop that hosts the caller's children).
    pub fn style(mut self, s: impl IntoStyleProp) -> Self {
        self.content_style = Some(s.into_style_prop());
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(PortalHandle) + 'static) -> Self {
        self.ref_fill = Some(Box::new(fill));
        self
    }

    pub fn build(self) -> Element {
        let target = match self.placement {
            Value::Const(p) => Value::Const(PortalTarget::Viewport(p)),
            Value::Dyn(f) => Value::Dyn(Box::new(move || PortalTarget::Viewport(f()))),
        };
        lower_overlay_portal(
            target,
            self.children,
            self.backdrop,
            self.backdrop_style,
            self.on_dismiss,
            self.on_back,
            self.trap_focus,
            self.content_style,
            self.ref_fill,
            self.click_through,
            self.layer,
        )
    }
}

// ===========================================================================
// anchored_overlay() — element-anchored composition
// ===========================================================================

/// Start an element-anchored overlay (popover, tooltip, dropdown,
/// context menu). Defaults: side `Below`, align
/// `Start`, offset `0`, backdrop `None` (page stays interactive),
/// focus-trap OFF.
pub fn anchored_overlay(target: AnchorTarget) -> AnchoredOverlayBuilder {
    AnchoredOverlayBuilder {
        children: Vec::new(),
        target,
        side: Value::Const(ElementSide::default()),
        align: Value::Const(ElementAlign::default()),
        offset: Value::Const(0.0),
        collision_insets: None,
        backdrop: Value::Const(BackdropMode::None),
        backdrop_style: None,
        on_dismiss: None,
        on_back: None,
        trap_focus: Value::Const(false),
        content_style: None,
        ref_fill: None,
        layer: PortalLayer::Normal,
    }
}

// NOTE: `anchored_overlay` has no `click_through` — popovers /
// tooltips / menus are content-sized, so their root only covers what
// they render; the shared lowering always receives `false` for it.

pub struct AnchoredOverlayBuilder {
    children: Vec<Element>,
    target: AnchorTarget,
    side: Value<ElementSide>,
    align: Value<ElementAlign>,
    offset: Value<f32>,
    collision_insets: Option<Value<EdgeInsets>>,
    backdrop: Value<BackdropMode>,
    backdrop_style: Option<StyleProp>,
    on_dismiss: Option<Rc<dyn Fn()>>,
    on_back: Option<Rc<dyn Fn()>>,
    trap_focus: Value<bool>,
    content_style: Option<StyleProp>,
    ref_fill: Option<Box<dyn FnOnce(PortalHandle)>>,
    layer: PortalLayer,
}

/// The context entry behind [`provide_overlay_insets`].
#[derive(Clone)]
struct OverlayInsets(Rc<dyn Fn() -> EdgeInsets>);

/// Every `anchored_overlay` built while the calling scope lives stays clear of
/// these viewport edges, unless it sets its own
/// [`collision_insets`](AnchoredOverlayBuilder::collision_insets). This is how
/// a screen with a sticky bar keeps every dropdown inside it (Select, Menu,
/// Autocomplete) without a prop at each one:
///
/// ```ignore
/// provide_overlay_insets(move || EdgeInsets { bottom: bar_height.get(), ..EdgeInsets::ZERO });
/// ```
///
/// The closure runs when an overlay mounts, untracked: an overlay open while
/// the value changes keeps what it mounted with.
///
/// This is a `provide`, so it follows the tree: every overlay built inside the
/// provider uses it until a nested provision overrides it (`EdgeInsets::ZERO`
/// to opt out), and the entry is retracted when its scope drops.
pub fn provide_overlay_insets(insets: impl Fn() -> EdgeInsets + 'static) {
    runtime_world::provide(OverlayInsets(Rc::new(insets)));
}

/// The insets a `provide_overlay_insets` in scope asks for. Builders may run
/// outside a world (a test building an element up front): no context, none.
fn inherited_overlay_insets() -> EdgeInsets {
    if !runtime_world::is_entered() {
        return EdgeInsets::ZERO;
    }
    runtime_world::inject::<OverlayInsets>()
        .map_or(EdgeInsets::ZERO, |OverlayInsets(f)| runtime_world::untrack(|| f()))
}

impl AnchoredOverlayBuilder {
    pub fn child(mut self, child: impl SceneChild) -> Self {
        self.children.push(child.into_child());
        self
    }

    pub fn children(mut self, children: Vec<Element>) -> Self {
        self.children.extend(children);
        self
    }

    pub fn side(mut self, s: impl IntoValue<ElementSide>) -> Self {
        self.side = s.into_value();
        self
    }

    pub fn align(mut self, a: impl IntoValue<ElementAlign>) -> Self {
        self.align = a.into_value();
        self
    }

    pub fn offset(mut self, o: impl IntoValue<f32>) -> Self {
        self.offset = o.into_value();
        self
    }

    /// Viewport edges this overlay stays clear of: it flips and clamps inside
    /// the viewport minus these insets. Overrides
    /// [`provide_overlay_insets`]; `EdgeInsets::ZERO` opts out of it.
    pub fn collision_insets(mut self, insets: impl IntoValue<EdgeInsets>) -> Self {
        self.collision_insets = Some(insets.into_value());
        self
    }

    pub fn backdrop(mut self, b: impl IntoValue<BackdropMode>) -> Self {
        self.backdrop = b.into_value();
        self
    }

    pub fn backdrop_style(mut self, s: impl IntoStyleProp) -> Self {
        self.backdrop_style = Some(s.into_style_prop());
        self
    }

    pub fn on_dismiss(mut self, f: impl Fn() + 'static) -> Self {
        self.on_dismiss = Some(Rc::new(f));
        self
    }

    /// See [`PortalBuilder::on_back`].
    pub fn on_back(mut self, f: impl Fn() + 'static) -> Self {
        self.on_back = Some(Rc::new(f));
        self
    }

    pub fn trap_focus(mut self, t: impl IntoValue<bool>) -> Self {
        self.trap_focus = t.into_value();
        self
    }

    /// Style for the content wrapper view.
    pub fn style(mut self, s: impl IntoStyleProp) -> Self {
        self.content_style = Some(s.into_style_prop());
        self
    }

    pub fn on_handle(mut self, fill: impl FnOnce(PortalHandle) + 'static) -> Self {
        self.ref_fill = Some(Box::new(fill));
        self
    }

    /// The stacking layer ([`PortalLayer`]) — see [`OverlayBuilder::layer`].
    pub fn layer(mut self, layer: PortalLayer) -> Self {
        self.layer = layer;
        self
    }

    pub fn build(self) -> Element {
        let insets = self.collision_insets.unwrap_or_else(|| Value::Const(inherited_overlay_insets()));
        let (anchor, side, align, offset) = (self.target, self.side, self.align, self.offset);
        let live = matches!(side, Value::Dyn(_))
            || matches!(align, Value::Dyn(_))
            || matches!(offset, Value::Dyn(_))
            || matches!(insets, Value::Dyn(_));
        let place = move || PortalTarget::Anchor {
            target: anchor.clone(),
            side: side.get(),
            align: align.get(),
            offset: offset.get(),
            collision_insets: insets.get(),
        };
        let target = if live { Value::Dyn(Box::new(place)) } else { Value::Const(place()) };
        lower_overlay_portal(
            target,
            self.children,
            self.backdrop,
            self.backdrop_style,
            self.on_dismiss,
            self.on_back,
            self.trap_focus,
            self.content_style,
            self.ref_fill,
            Value::Const(false),
            self.layer,
        )
    }
}

// ===========================================================================
// Lowering — shared between both compositions
// ===========================================================================
//
// What an overlay takes hits on, the same on every backend (the
// `BackdropMode` contract):
//
// - The portal ROOT never does: it is `pointer-events: none`. A native
//   container spans the viewport and web's root spans it for some
//   placements, so an interactive root swallowed the page around the
//   content on some backends and not others.
// - The content wrapper does (`pointer-events: auto`) — unless the overlay
//   is `click_through`, when it inherits `none` and only descendants that
//   opt back in take hits (ToastHost's cards).
// - A `Dismiss` / `Opaque` backdrop covers the VIEWPORT, whatever the
//   placement: it is its own `FullScreen` portal mounted before the
//   content's, holding a pressable that fills it. Inside the content's
//   portal it could only cover the content's box on web (a `Center` root
//   is sized to its content), and nothing at all on iOS.

/// Rules filling the parent: `position: absolute; inset: 0`.
fn fill_rules() -> StyleRules {
    StyleRules {
        position: Some(Position::Absolute),
        top: Some(Length::Px(0.0).into()),
        right: Some(Length::Px(0.0).into()),
        bottom: Some(Length::Px(0.0).into()),
        left: Some(Length::Px(0.0).into()),
        ..Default::default()
    }
}

fn pointer_events_rules(pe: PointerEvents) -> StyleProp {
    StyleProp::Static(Rc::new(StyleRules { pointer_events: Some(pe), ..Default::default() }))
}

/// `style` with `pointer_events: pe` layered on — see [`with_unset_rules`].
fn with_pointer_events(style: StyleProp, pe: PointerEvents) -> Result<StyleProp, StyleProp> {
    with_unset_rules(style, StyleRules { pointer_events: Some(pe), ..Default::default() })
}

/// `style` with `extra`'s fields layered on where the style leaves them
/// unset (for the rule-carrying variants; the override layer for sheets),
/// or `Err` with `style` back when the variant can't carry an extra rule.
fn with_unset_rules(style: StyleProp, extra: StyleRules) -> Result<StyleProp, StyleProp> {
    let add = {
        let extra = extra.clone();
        move |r: &StyleRules| Rc::new(extra.clone().merge(r))
    };
    Ok(match style {
        StyleProp::Static(r) => StyleProp::Static(add(&r)),
        StyleProp::Dynamic(f) => StyleProp::Dynamic(Box::new(move || add(&f()))),
        StyleProp::Sheet(app) => StyleProp::Sheet(Box::new(app.with_overrides(extra))),
        StyleProp::SheetDynamic(f) => {
            StyleProp::SheetDynamic(Box::new(move || f().with_overrides(extra.clone())))
        }
        StyleProp::Preminted { class, overrides, inline } => StyleProp::Preminted {
            class,
            overrides,
            inline: Some(add(inline.as_deref().unwrap_or(&StyleRules::default()))),
        },
        StyleProp::PremintedDynamic { class_of, overrides } => StyleProp::PremintedDynamic {
            class_of,
            overrides: Some(add(overrides.as_deref().unwrap_or(&StyleRules::default()))),
        },
        other @ StyleProp::SignalClass(_) => return Err(other),
    })
}

/// [`with_unset_rules`] with rules that follow a live source. `Err` for the
/// variants that can't take a changing rule: a signal-class style, and a
/// preminted one, whose rules are fixed at build time.
fn with_unset_live_rules(style: StyleProp, extra: Rc<dyn Fn() -> StyleRules>) -> Result<StyleProp, StyleProp> {
    Ok(match style {
        StyleProp::Static(r) => StyleProp::Dynamic(Box::new(move || Rc::new(extra().merge(&r)))),
        StyleProp::Dynamic(f) => StyleProp::Dynamic(Box::new(move || Rc::new(extra().merge(&f())))),
        StyleProp::Sheet(app) => {
            StyleProp::SheetDynamic(Box::new(move || (*app).clone().with_overrides(extra())))
        }
        StyleProp::SheetDynamic(f) => {
            StyleProp::SheetDynamic(Box::new(move || f().with_overrides(extra())))
        }
        other @ (StyleProp::Preminted { .. } | StyleProp::PremintedDynamic { .. } | StyleProp::SignalClass(_)) => {
            return Err(other)
        }
    })
}

/// A box around content whose own style can't carry `pointer_events`. A
/// one-column grid, as the `FullScreen` container is
/// ([`viewport_container_rules`](runtime_shared::primitives::portal::viewport_container_rules)):
/// the content fills whatever the placement gives this box. In a flex column
/// it would keep its natural height, and an `absolute; inset: 0` layer in it
/// would draw 0pt tall on native.
fn pointer_events_box_rules(pe: PointerEvents) -> StyleRules {
    StyleRules {
        display: Some(runtime_shared::DisplayKind::Grid),
        grid_template_columns: Some(vec![runtime_shared::TrackSize::Fr(1.0)]),
        pointer_events: Some(pe),
        ..Default::default()
    }
}

/// [`content_wrapper`] under a live `click_through`: the rule follows it on
/// the caller's own style node, so the content box is the one a fixed
/// `click_through` gives.
fn live_content_wrapper(
    children: Vec<Element>,
    content_style: Option<StyleProp>,
    through: Box<dyn Fn() -> bool>,
) -> Element {
    let pe = move || if through() { PointerEvents::None } else { PointerEvents::Auto };
    let content = super::view().children(children);
    let style = content_style.unwrap_or_else(|| StyleProp::Static(Rc::new(StyleRules::default())));
    let pe = Rc::new(pe);
    let live = pe.clone();
    let rules = Rc::new(move || StyleRules { pointer_events: Some(live()), ..Default::default() });
    match with_unset_live_rules(style, rules) {
        Ok(style) => content.style(style).build(),
        Err(style) => super::view()
            .style(StyleProp::Dynamic(Box::new(move || Rc::new(pointer_events_box_rules(pe())))))
            .child(content.style(style).build())
            .build(),
    }
}

/// The content wrapper: the caller's children, its `content_style`, and
/// `pointer_events` (`None` = inherit the root's `none`). The rule rides
/// on the caller's own style node, so the content box is the one it
/// styled; only a signal-class style, which carries no rules, gets an
/// outer wrapper for it.
fn content_wrapper(children: Vec<Element>, content_style: Option<StyleProp>, pe: Option<PointerEvents>) -> Element {
    let content = super::view().children(children);
    match (content_style, pe) {
        (None, None) => content.build(),
        (Some(cs), None) => content.style(cs).build(),
        (None, Some(pe)) => content.style(pointer_events_rules(pe)).build(),
        (Some(cs), Some(pe)) => match with_pointer_events(cs, pe) {
            Ok(cs) => content.style(cs).build(),
            Err(cs) => super::view()
                .style(StyleProp::Static(Rc::new(pointer_events_box_rules(pe))))
                .child(content.style(cs).build())
                .build(),
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn lower_overlay_portal(
    target: Value<PortalTarget>,
    children: Vec<Element>,
    backdrop: Value<BackdropMode>,
    backdrop_style: Option<StyleProp>,
    on_dismiss: Option<Rc<dyn Fn()>>,
    on_back: Option<Rc<dyn Fn()>>,
    trap_focus: Value<bool>,
    content_style: Option<StyleProp>,
    ref_fill: Option<Box<dyn FnOnce(PortalHandle)>>,
    click_through: Value<bool>,
    layer: PortalLayer,
) -> Element {
    // An overlay with no children — every dismiss catcher
    // (`overlay(vec![])` + a `Dismiss` backdrop) — has nothing to hit, and
    // its content portal mounts over its backdrop's: an interactive
    // wrapper would take the outside tap the backdrop exists for. That
    // wrapper is the whole viewport under `FullScreen`, so it inherits the
    // root's `none` instead.
    let has_children = !children.is_empty();
    let (content_pe, live_pe) = match click_through {
        Value::Const(through) => ((!through && has_children).then_some(PointerEvents::Auto), None),
        Value::Dyn(f) => (None, has_children.then_some(f)),
    };
    // Both roots (the backdrop's and the content's) take no hits and carry
    // the layer's `z_index`, so a topmost overlay's backdrop stays with it.
    let root_style = || {
        let mut rules = layer_rules(layer).unwrap_or_default();
        rules.pointer_events = Some(PointerEvents::None);
        StyleProp::Static(Rc::new(rules))
    };
    let content = item(
        PrimCell::new(PortalPrim {
            target,
            on_dismiss: on_dismiss.clone(),
            on_back,
            trap_focus,
            style: Some(root_style()),
            a11y: Default::default(),
            ref_fill,
        }),
        vec![match live_pe {
            None => content_wrapper(children, content_style, content_pe),
            Some(through) => live_content_wrapper(children, content_style, through),
        }],
    );
    if matches!(backdrop, Value::Const(BackdropMode::None)) {
        return content;
    }
    let backdrop_portal = item(
        PrimCell::new(PortalPrim {
            target: Value::Const(PortalTarget::Viewport(ViewportPlacement::FullScreen)),
            // Platform dismissal (Escape, back) belongs to the content's
            // portal; a second listener here would dismiss twice.
            on_dismiss: None,
            on_back: None,
            trap_focus: Value::Const(false),
            style: Some(root_style()),
            a11y: Default::default(),
            ref_fill: None,
        }),
        vec![backdrop_layer(backdrop, backdrop_style, on_dismiss)],
    );
    Element::Fragment(vec![backdrop_portal, content])
}

/// A `Dismiss` / `Opaque` backdrop: a pressable filling its portal.
/// `Dismiss` presses call `on_dismiss`; `Opaque` presses do nothing, which
/// is the point — they don't reach the page. `backdrop_style` paints a
/// layer inside it (a scrim colour, a fade), so to cover the backdrop that
/// style fills its parent too (`position: absolute; inset: 0`, as every
/// in-tree backdrop sheet does).
///
/// A live `backdrop` keeps this layer mounted and reads the mode where it
/// matters: at a press, and in the layer's style, which is `display: none`
/// under `BackdropMode::None`. (A portal mounted later would sit over the
/// content's, so the backdrop's portal is never added after mount.)
fn backdrop_layer(backdrop: Value<BackdropMode>, backdrop_style: Option<StyleProp>, on_dismiss: Option<Rc<dyn Fn()>>) -> Element {
    let (fixed, live): (BackdropMode, Option<Rc<dyn Fn() -> BackdropMode>>) = match backdrop {
        Value::Const(mode) => (mode, None),
        Value::Dyn(f) => (BackdropMode::None, Some(Rc::from(f))),
    };
    let could_dismiss = live.is_some() || fixed == BackdropMode::Dismiss;
    let guarded: Option<Rc<dyn Fn()>> = on_dismiss.filter(|_| could_dismiss).map(|d| {
        let live = live.clone();
        Rc::new(move || {
            let mode = live.as_ref().map_or(fixed, |f| runtime_world::untrack(|| f()));
            if mode == BackdropMode::Dismiss {
                d();
            }
        }) as Rc<dyn Fn()>
    });
    let on_press: Rc<dyn Fn()> = guarded.clone().unwrap_or_else(|| Rc::new(|| {}));
    let mut layers: Vec<Element> = Vec::with_capacity(2);
    if let Some(style) = backdrop_style {
        layers.push(super::view().style(style).build());
    }
    // A `Dismiss` backdrop dismisses on a press of ANY button. The
    // pressable's own activation is the platform "click", which is
    // primary-only on every backend (DOM `click`, AppKit/UIKit tap,
    // Android `OnClickListener`), so without the secondary layer a
    // right-click on the backdrop falls through and the popover stays
    // open. A live mode mounts it whenever it could be `Dismiss`.
    if let Some(d) = guarded {
        layers.push(secondary_press_dismiss_layer(d));
    }
    let filled = move || {
        let mut fill = fill_rules();
        fill.pointer_events = Some(PointerEvents::Auto);
        fill
    };
    let style = match live {
        None => StyleProp::Static(Rc::new(filled())),
        Some(mode) => StyleProp::Dynamic(Box::new(move || {
            let mut rules = filled();
            if mode() == BackdropMode::None {
                rules.display = Some(runtime_shared::DisplayKind::None);
            }
            Rc::new(rules)
        })),
    };
    // PressablePrim constructed directly (not via `pressable()`) so the
    // already-built `Rc<dyn Fn>` installs without a wrapper closure.
    item(
        PrimCell::new(PressablePrim {
            test_id: None,
            on_press,
            activation: Value::Const(runtime_shared::PressActivation::Release),
            on_hover: None,
            on_focus: None,
            disabled: None,
            a11y_state: None,
            preserves_focus: Value::Const(false),
            style: Some(style),
            a11y: Default::default(),
            ref_fill: None,
        }),
        layers,
    )
}

/// The touch handler behind a `Dismiss` backdrop's non-primary press:
/// a `Began` from any button other than
/// [`PointerButton::Primary`](runtime_shared::PointerButton::Primary)
/// fires `on_dismiss` and is consumed; everything else is IGNORED.
///
/// Primary is deliberately left alone — it bubbles to the enclosing
/// backdrop `pressable`, whose click/tap semantics (release-inside,
/// keyboard activation, robot `click`) are unchanged. A non-primary
/// press is contractually `Began`-only (see
/// [`PointerButton`](runtime_shared::PointerButton)), so the
/// `Began` IS the whole click. Consuming it is also what suppresses the
/// native context menu on web (the touch listener's `contextmenu`
/// `preventDefault`) and stops the press reaching anything beneath.
fn secondary_press_dismiss_handler(on_dismiss: Rc<dyn Fn()>) -> TouchHandler {
    Rc::new(move |ev: &TouchEvent| {
        if ev.phase == TouchPhase::Began && !pointer_button().is_primary() {
            (on_dismiss)();
            TouchResponse::CONSUMED
        } else {
            TouchResponse::IGNORED
        }
    })
}

/// Transparent fill layer inside a `Dismiss` backdrop that carries
/// [`secondary_press_dismiss_handler`]. It is a CHILD of the backdrop
/// pressable (not a parent or sibling) for two reasons:
///
/// - hit-testing reaches the deepest node first, so the layer sees the
///   press before the pressable — and a primary press it ignores still
///   bubbles up to the pressable's click unchanged;
/// - `position: absolute; inset: 0` makes the layer cover exactly the
///   backdrop box (the pressable is itself positioned — Taffy positions
///   absolutely against the parent on native, CSS against the positioned
///   backdrop on web).
///
/// A separate `on_touch` node rather than a touch handler on the
/// pressable itself because the pressable's click IS its touch handler
/// on AppKit (`make_tap_handler` in the single `on_touch` slot); a
/// second install there would replace the primary click.
fn secondary_press_dismiss_layer(on_dismiss: Rc<dyn Fn()>) -> Element {
    super::view()
        .style(StyleProp::Static(Rc::new(fill_rules())))
        .on_touch(secondary_press_dismiss_handler(on_dismiss))
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use runtime_shared::PointerButton;

    fn portal_prim_of(el: &Element) -> &PrimCell<PortalPrim> {
        match el {
            Element::Item { data, .. } => data
                .downcast_ref::<PrimCell<PortalPrim>>()
                .expect("an overlay portal is a PortalPrim item"),
            _ => panic!("expected a portal Item"),
        }
    }

    /// `(backdrop portal, content portal)`; `None` for the backdrop when
    /// the overlay has none.
    fn portals(el: &Element) -> (Option<&Element>, &Element) {
        match el {
            Element::Fragment(parts) => {
                assert_eq!(parts.len(), 2, "a backdrop overlay is [backdrop portal, content portal]");
                (Some(&parts[0]), &parts[1])
            }
            item @ Element::Item { .. } => (None, item),
            _ => panic!("unexpected overlay lowering"),
        }
    }

    fn children_of(el: &Element) -> &Vec<Element> {
        match el {
            Element::Item { children, .. } => children,
            _ => panic!("expected an Item"),
        }
    }

    fn static_rules(style: &Option<StyleProp>) -> Rc<StyleRules> {
        match style {
            Some(StyleProp::Static(r)) => r.clone(),
            _ => panic!("expected a static style"),
        }
    }

    fn view_rules(el: &Element) -> Option<Rc<StyleRules>> {
        match el {
            Element::Item { data, .. } => {
                let v = data.downcast_ref::<PrimCell<crate::prims::ViewPrim>>().expect("a view").take();
                match v.style {
                    Some(StyleProp::Static(r)) => Some(r),
                    None => None,
                    _ => panic!("expected a static view style"),
                }
            }
            _ => panic!("expected an Item"),
        }
    }

    /// Every overlay's portal root is `pointer-events: none`, so the
    /// container never takes a hit; the content wrapper takes them
    /// (`auto`). Before, the root was left interactive: a native container
    /// spans the viewport (macOS swallowed every click around a `Center`
    /// overlay with no backdrop), while web's root is the content box.
    #[test]
    fn regression_the_portal_root_never_takes_hits_and_the_content_does() {
        let body = || super::super::view().build();
        for el in [overlay().backdrop(BackdropMode::None).child(body()).build(), overlay().child(body()).build()] {
            let (backdrop, content) = portals(&el);
            for portal in backdrop.into_iter().chain([content]) {
                let prim = portal_prim_of(portal).take();
                assert_eq!(static_rules(&prim.style).pointer_events, Some(PointerEvents::None));
            }
            let wrapper = &children_of(content)[0];
            assert_eq!(view_rules(wrapper).unwrap().pointer_events, Some(PointerEvents::Auto));
        }
    }

    /// Regression (every Select / Popover / Menu / DatePicker stopped
    /// closing on an outside tap): a dismiss catcher is an EMPTY
    /// `FullScreen` overlay over a `Dismiss` backdrop. `FullScreen` content
    /// fills the viewport, and the content portal mounts over the
    /// backdrop's, so an interactive wrapper took every tap. An empty
    /// overlay's wrapper inherits the root's `none`.
    #[test]
    fn regression_an_empty_fullscreen_catcher_leaves_the_tap_to_its_backdrop() {
        let el = overlay().placement(ViewportPlacement::FullScreen).backdrop(BackdropMode::Dismiss).on_dismiss(|| {}).build();
        let (backdrop, content) = portals(&el);
        assert!(backdrop.is_some(), "the backdrop takes the tap");
        assert!(view_rules(&children_of(content)[0]).is_none(), "the empty wrapper takes none");
    }

    // Regression (empty ToastHost swallowed clicks): a `click_through`
    // overlay's content inherits the root's `none`, so only descendants
    // that opt back in take hits.
    #[test]
    fn click_through_content_inherits_the_root_s_none() {
        let el = overlay().backdrop(BackdropMode::None).click_through(true).build();
        let (_, content) = portals(&el);
        assert!(view_rules(&children_of(content)[0]).is_none(), "no pointer-events on the wrapper");
    }

    /// REGRESSION (#3943 review): a live `click_through` put the rule on an
    /// extra box around the content. Under `FullScreen` the grid stretched
    /// only that box, so the content kept its natural height and an
    /// `absolute; inset: 0` layer in it drew 0pt tall on native. The rule
    /// rides on the content's own node, as a fixed one's does.
    #[test]
    fn regression_a_live_click_through_adds_no_box_around_the_content() {
        let through = Rc::new(std::cell::Cell::new(false));
        let style = || StyleRules { padding_top: Some(Length::Px(8.0).into()), ..Default::default() };
        for content_style in [None, Some(StyleProp::Static(Rc::new(style())))] {
            let styled = content_style.is_some();
            let live = through.clone();
            let read: Box<dyn Fn() -> bool> = Box::new(move || live.get());
            let el = live_content_wrapper(vec![super::super::view().build()], content_style, read);
            let Element::Item { data, children, .. } = &el else { panic!("expected an Item") };
            assert!(children_of(&children[0]).is_empty(), "the caller's view is the content box's own child");
            let prim = data.downcast_ref::<PrimCell<crate::prims::ViewPrim>>().expect("a view").take();
            let Some(StyleProp::Dynamic(rules)) = prim.style else { panic!("expected a live style") };
            for on in [false, true] {
                through.set(on);
                let now = rules();
                let want = if on { PointerEvents::None } else { PointerEvents::Auto };
                assert_eq!(now.pointer_events, Some(want));
                assert_eq!(now.padding_top.is_some(), styled, "the caller's own rules stay");
            }
        }
    }

    /// The box around content whose style can't carry the rule passes the
    /// placement's size on: an `absolute; inset: 0` layer in a `FullScreen`
    /// overlay still fills the viewport through it.
    #[test]
    fn the_pointer_events_box_hands_the_viewport_to_its_content() {
        use runtime_shared::primitives::portal::viewport_container_rules;
        let mut tree = runtime_layout::LayoutTree::new();
        let mut parent = tree.new_node();
        let root = parent;
        tree.set_style(root, &viewport_container_rules(ViewportPlacement::FullScreen));
        for rules in [pointer_events_box_rules(PointerEvents::Auto), StyleRules::default(), fill_rules()] {
            let node = tree.new_node();
            tree.set_style(node, &rules);
            tree.add_child(parent, node);
            parent = node;
        }
        tree.compute(root, 400.0, 300.0);
        let layer = tree.frame_of(parent);
        assert_eq!((layer.width, layer.height), (400.0, 300.0));
    }

    /// A `Dismiss` / `Opaque` backdrop covers the VIEWPORT whatever the
    /// placement: its own `FullScreen` portal, mounted before the
    /// content's, holding a pressable that fills it. Inside the content's
    /// portal it covered only the content's box on web (a `Center` root is
    /// content-sized) and nothing on iOS, so a tap outside a default
    /// overlay neither dismissed it nor stayed off the page.
    #[test]
    fn regression_a_backdrop_is_a_full_screen_portal_that_fills_it() {
        for mode in [BackdropMode::Dismiss, BackdropMode::Opaque] {
            let el = overlay().placement(ViewportPlacement::Center).backdrop(mode).build();
            let (backdrop, content) = portals(&el);
            let backdrop = backdrop.expect("a backdrop portal");
            let prim = portal_prim_of(backdrop).take();
            assert!(matches!(prim.target.get(), PortalTarget::Viewport(ViewportPlacement::FullScreen)));
            assert!(prim.on_dismiss.is_none(), "platform dismissal is the content portal's");
            let pressable = match &children_of(backdrop)[0] {
                Element::Item { data, .. } => data.downcast_ref::<PrimCell<PressablePrim>>().expect("a pressable").take(),
                _ => panic!(),
            };
            let fill = static_rules(&pressable.style);
            assert_eq!(fill.position, Some(Position::Absolute));
            assert!(fill.top.is_some() && fill.left.is_some() && fill.right.is_some() && fill.bottom.is_some());
            assert_eq!(fill.pointer_events, Some(PointerEvents::Auto));
            assert!(matches!(portal_prim_of(content).take().target.get(), PortalTarget::Viewport(ViewportPlacement::Center)));
        }
        assert!(portals(&overlay().backdrop(BackdropMode::None).build()).0.is_none());
    }

    /// ToastHost drew under every modal and drawer opened after it: portals
    /// stacked by mount order alone, and the host mounts first. A
    /// `Topmost` overlay's roots — its backdrop's too — carry
    /// `TOPMOST_PORTAL_Z`, the `z_index` every backend orders portal roots
    /// by; a normal overlay's carry none, so mount order still decides
    /// among them.
    #[test]
    fn regression_a_topmost_overlay_carries_the_topmost_z_on_every_root() {
        use runtime_shared::primitives::portal::TOPMOST_PORTAL_Z;
        let body = || super::super::view().build();
        let topmost = overlay().layer(PortalLayer::Topmost).child(body()).build();
        let (backdrop, content) = portals(&topmost);
        for portal in backdrop.into_iter().chain([content]) {
            let rules = static_rules(&portal_prim_of(portal).take().style);
            assert_eq!(rules.z_index, Some(TOPMOST_PORTAL_Z));
            assert_eq!(rules.pointer_events, Some(PointerEvents::None), "still takes no hits");
        }
        let anchor: runtime_shared::Ref<runtime_shared::ViewHandle> = runtime_shared::Ref::new();
        let anchored = anchored_overlay(AnchorTarget::from(anchor))
            .layer(PortalLayer::Topmost)
            .child(body())
            .build();
        assert_eq!(static_rules(&portal_prim_of(portals(&anchored).1).take().style).z_index, Some(TOPMOST_PORTAL_Z));

        let normal = overlay().child(body()).build();
        let (backdrop, content) = portals(&normal);
        for portal in backdrop.into_iter().chain([content]) {
            assert_eq!(static_rules(&portal_prim_of(portal).take().style).z_index, None);
        }
    }

    /// A raw `portal().layer(Topmost)` adds the z to its own style and keeps
    /// the rest of it; without a style it gets one carrying only the z.
    #[test]
    fn a_raw_topmost_portal_keeps_its_own_style() {
        use runtime_shared::primitives::portal::TOPMOST_PORTAL_Z;
        let styled = portal(PortalTarget::Viewport(ViewportPlacement::Top))
            .style(StyleProp::Static(Rc::new(StyleRules { opacity: Some(runtime_shared::Tokenized::Literal(0.5)), ..Default::default() })))
            .layer(PortalLayer::Topmost)
            .build();
        let rules = static_rules(&portal_prim_of(&styled).take().style);
        assert_eq!(rules.z_index, Some(TOPMOST_PORTAL_Z));
        assert!(rules.opacity.is_some(), "its own rules stay");
        let bare = portal(PortalTarget::Viewport(ViewportPlacement::Top)).layer(PortalLayer::Topmost).build();
        assert_eq!(static_rules(&portal_prim_of(&bare).take().style).z_index, Some(TOPMOST_PORTAL_Z));
        let normal = portal(PortalTarget::Viewport(ViewportPlacement::Top)).build();
        assert!(portal_prim_of(&normal).take().style.is_none(), "the normal layer adds nothing");
    }

    /// The backdrop pressable's children.
    fn backdrop_children(el: &Element) -> &Vec<Element> {
        let backdrop = portals(el).0.expect("a backdrop portal");
        match &children_of(backdrop)[0] {
            Element::Item { data, children, .. } => {
                assert!(
                    data.downcast_ref::<PrimCell<PressablePrim>>().is_some(),
                    "the backdrop portal holds the backdrop pressable"
                );
                children
            }
            _ => panic!("backdrop must be an Item"),
        }
    }

    /// `backdrop_style` paints a layer inside the backdrop, under the
    /// secondary-press layer.
    #[test]
    fn backdrop_style_paints_a_layer_inside_the_backdrop() {
        let el = overlay()
            .backdrop_style(StyleProp::Static(Rc::new(StyleRules { opacity: Some(runtime_shared::Tokenized::Literal(0.5)), ..Default::default() })))
            .on_dismiss(|| {})
            .build();
        let kids = backdrop_children(&el);
        assert_eq!(kids.len(), 2);
        assert_eq!(view_rules(&kids[0]).unwrap().opacity, Some(0.5.into()));
    }

    /// A sheet content style keeps its own node; an outer wrapper carries
    /// the `pointer-events`. A static one takes it directly.
    #[test]
    fn a_content_style_keeps_its_rules_and_gains_pointer_events() {
        let el = overlay()
            .backdrop(BackdropMode::None)
            .child(super::super::view().build())
            .style(StyleProp::Static(Rc::new(StyleRules { opacity: Some(0.2.into()), ..Default::default() })))
            .build();
        let rules = view_rules(&children_of(portals(&el).1)[0]).unwrap();
        assert_eq!((rules.opacity, rules.pointer_events), (Some(0.2.into()), Some(PointerEvents::Auto)));
    }

    fn touch_began() -> TouchEvent {
        TouchEvent {
            id: runtime_shared::TouchId(1),
            phase: TouchPhase::Began,
            position: runtime_shared::TouchPoint::new(5.0, 5.0),
            window_position: runtime_shared::TouchPoint::new(5.0, 5.0),
            timestamp_ns: 0,
            force: None,
        }
    }

    /// Regression: a right-click on a `Dismiss`
    /// backdrop did nothing — the backdrop's only activation was the
    /// pressable's primary-only click, so the popover/menu stayed open.
    /// The lowering now puts a secondary-press layer inside the backdrop
    /// whose `on_touch` dismisses on ANY non-primary `Began` (consuming
    /// it, which is what suppresses the native context menu) and ignores
    /// primary so the pressable's click path is untouched. Fails if the
    /// backdrop pressable has no secondary-press child.
    #[test]
    fn regression_dismiss_backdrop_right_click_dismisses() {
        let fired = Rc::new(std::cell::Cell::new(0u32));
        let f = fired.clone();
        let el = overlay().on_dismiss(move || f.set(f.get() + 1)).build();
        let kids = backdrop_children(&el);
        assert_eq!(kids.len(), 1, "Dismiss backdrop carries the secondary-press layer");
        let layer = match &kids[0] {
            Element::Item { data, .. } => data
                .downcast_ref::<PrimCell<crate::prims::ViewPrim>>()
                .expect("secondary-press layer is a view")
                .take(),
            _ => panic!("secondary-press layer must be an Item"),
        };
        let on_touch = layer.on_touch.expect("layer carries an on_touch handler");

        // Primary press: ignored (bubbles to the pressable's click).
        runtime_shared::set_pointer_button(PointerButton::Primary);
        let r = on_touch(&touch_began());
        assert!(!r.consumed, "primary Began must bubble to the backdrop pressable");
        assert_eq!(fired.get(), 0, "primary Began must not dismiss by itself");

        // Every non-primary button dismisses and is consumed.
        for b in [
            PointerButton::Secondary,
            PointerButton::Middle,
            PointerButton::Other(3),
        ] {
            runtime_shared::set_pointer_button(b);
            let r = on_touch(&touch_began());
            assert!(r.consumed, "{b:?} Began on a Dismiss backdrop is consumed");
        }
        runtime_shared::set_pointer_button(PointerButton::Primary);
        assert_eq!(fired.get(), 3, "each non-primary press dismissed once");
    }

    /// The secondary layer exists only where there is something to
    /// dismiss: an `Opaque` backdrop (modal swallow) and a `Dismiss`
    /// backdrop with no `on_dismiss` keep the bare pressable.
    #[test]
    fn secondary_press_layer_only_on_wired_dismiss_backdrops() {
        let opaque = overlay()
            .backdrop(BackdropMode::Opaque)
            .on_dismiss(|| {})
            .build();
        assert!(backdrop_children(&opaque).is_empty());
        let unwired = overlay().build();
        assert!(backdrop_children(&unwired).is_empty());
    }
}
