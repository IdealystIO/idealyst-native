//! Portal primitive — render a subtree at a different location in the
//! host tree, escaping the parent's layout and clipping context. The
//! lowest-level "floating UI" capability backends provide.
//!
//! Portals are the only render-elsewhere primitive in the framework.
//! Modals, popovers, dropdowns, tooltips, sheets, alerts — all
//! decompose into `portal()` + (optional) backdrop child + (optional)
//! dismissal handler. The framework ships those as compositions in
//! [`primitives::overlay`]; authors building novel floating UX
//! reach for `portal()` directly.
//!
//! # Cross-platform mapping
//!
//! Each backend implements `runtime_vocabulary::caps::PortalOps::create_portal`
//! against its native window-level mount API:
//!
//! - **Web**: a `<div>` appended to `document.body` (escapes
//!   `overflow:hidden` and stacking contexts). The div's
//!   `position`/`inset`/anchor offset is derived from the target.
//! - **iOS**: window-level `addSubview:` against the key window,
//!   with the frame computed from the target.
//! - **Android**: a full-bleed overlay view added to the Activity
//!   root (same window as the app), for both viewport and anchored
//!   portals.
//! - **wgpu / native skins**: top-of-stack rectangle inserted into
//!   the renderer's scene graph at root z.
//! - **Roku**: a `Group` parented to the root scene above all other
//!   content.
//!
//! # Target & positioning
//!
//! [`PortalTarget`] carries the positioning intent rather than a
//! separate "placement" argument. The variants are:
//!
//! - [`PortalTarget::Viewport`] — viewport-relative, positioned by
//!   the embedded [`ViewportPlacement`]. The backend translates
//!   `Center` / `Top` / `Bottom` / `Left` / `Right` / `FullScreen`
//!   into native frames or CSS positioning. Use for modals,
//!   drawers, sheets, alerts.
//! - [`PortalTarget::Anchor`] — element-tracking, positioned by
//!   [`ElementSide`] + [`ElementAlign`] + offset. The backend
//!   subscribes to scroll / layout / orientation events AND to the
//!   portal content's own size changes, re-queries `target.rect()` on
//!   each, and re-places the portal through one long-lived
//!   [`AnchoredPlacer`] (flip + clamp + sticky side). The shared portal
//!   handler retains the last measured rect for this mount when the
//!   trigger disappears or measures zero in both dimensions. This keeps
//!   a closing popover attached through its exit. A fresh measurement
//!   resumes tracking immediately. Use for popovers, tooltips, dropdowns.
//! - [`PortalTarget::Named`] — mount into a named container
//!   previously registered with the backend. Reserved for future
//!   "slot" routing.
//!
//! # Stacking
//!
//! Portals stack freely. Mounting a second portal while the first
//! is alive layers it on top. Backends order by mount order
//! (document order on web, addSubview order on iOS, attachment order on
//! Android). Platform dismiss events (Android back, web Escape,
//! iOS swipe-down) are routed to the topmost portal whose
//! `on_dismiss` is set.
//!
//! A portal root's `z_index` orders it among the other portals before
//! mount order does: the higher one paints (and takes hits) on top,
//! equal ones stack by mount order — the shared
//! [`z_paint_order`](crate::style::z_paint_order) rule. [`PortalLayer`]
//! names the one layer the framework reserves: a
//! [`PortalLayer::Topmost`] portal (a toast stack) gets
//! [`TOPMOST_PORTAL_Z`] on its root, so a modal, drawer or popover
//! mounted after it still stacks beneath it.
//!
//! # Dismissal
//!
//! `on_dismiss` fires only for platform-level dismissal events —
//! NOT for backdrop taps. Backdrop-tap dismissal is composition-
//! level: callers wire a backdrop child (typically a fullscreen
//! `pressable()`) whose `on_click` flips the open-state signal.
//! The framework never auto-tears-down — the host's reactive state
//! is the source of truth; flipping it drops the surrounding scope
//! and triggers `PortalOps::release_portal`.

use crate::safe_area::EdgeInsets;
use crate::Ref;
use std::any::Any;
use std::rc::Rc;

// =============================================================================
// AnchorTarget + AnchorableHandle
// =============================================================================

/// Type-erased handle to an anchor target. Constructed via
/// [`AnchorTarget::from`] on any `Ref<H>` whose handle type
/// implements [`AnchorableHandle`].
///
/// The erasure here lets a single [`PortalTarget::Anchor`] accept any
/// primitive's ref without itself being generic. Backends query the
/// target through the [`AnchorableHandle::rect`] trait method, which
/// downcasts the type-erased node back to its concrete backend type
/// at the call site.
#[derive(Clone)]
pub struct AnchorTarget {
    inner: Rc<dyn AnchorTargetInner>,
}

impl AnchorTarget {
    pub fn from<H: AnchorableHandle + 'static>(r: Ref<H>) -> Self {
        Self { inner: Rc::new(AnchorTargetRef(r)) }
    }

    /// Resolve to a viewport-relative rect, or `None` if the
    /// underlying ref hasn't been filled yet (its primitive hasn't
    /// mounted) or the backend can't measure this handle type.
    pub fn rect(&self) -> Option<ViewportRect> {
        self.inner.rect()
    }

    /// An anchor whose rect `rect` computes each time the overlay places
    /// itself — for a point inside a node rather than the node's box (a
    /// text caret, see `TextAreaHandle::caret_anchor`), and for a remote
    /// component's anchor, whose `Ref` lives in the bundle.
    pub fn from_fn(rect: impl Fn() -> Option<ViewportRect> + 'static) -> Self {
        Self { inner: Rc::new(AnchorTargetFn(rect)) }
    }
}

struct AnchorTargetFn<F>(F);

impl<F: Fn() -> Option<ViewportRect>> AnchorTargetInner for AnchorTargetFn<F> {
    fn rect(&self) -> Option<ViewportRect> {
        (self.0)()
    }
}

trait AnchorTargetInner {
    fn rect(&self) -> Option<ViewportRect>;
}

struct AnchorTargetRef<H: AnchorableHandle>(Ref<H>);
impl<H: AnchorableHandle> AnchorTargetInner for AnchorTargetRef<H> {
    fn rect(&self) -> Option<ViewportRect> {
        let handle = self.0.get()?;
        Some(handle.rect())
    }
}

/// Marker trait every primitive handle implements (or doesn't) to opt
/// into being used as an anchor target. The `rect()` method goes
/// through the handle's existing `*Ops` trait — backends implement
/// the position measurement once per primitive kind.
pub trait AnchorableHandle: Clone + 'static {
    fn rect(&self) -> ViewportRect;
}

/// Viewport-relative rect, in CSS pixels (or the backend's
/// equivalent point unit). Origin is top-left of the viewport.
#[derive(Copy, Clone, Debug, PartialEq, Default)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ViewportRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

// =============================================================================
// Placement model
// =============================================================================

/// Where a viewport-anchored portal sits in the window.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ViewportPlacement {
    Center,
    Top,
    Bottom,
    Left,
    Right,
    FullScreen,
}

impl Default for ViewportPlacement {
    fn default() -> Self {
        ViewportPlacement::Center
    }
}

/// Layout rules for a native backend's viewport-portal CONTAINER: a
/// full-viewport box whose layout puts the content child where the web
/// backend puts it. Every Taffy backend (iOS, macOS, Linux, Windows,
/// Android) uses this one mapping, so a placement looks the same
/// everywhere (Rule #7).
///
/// Web pins the portal ROOT itself (`backend-web`
/// `viewport_placement_styles`) and lays the content out inside it. The
/// native container spans the viewport, so the same box comes from its
/// layout:
///
/// | placement    | web root CSS                                   | content box               | native container        |
/// |--------------|------------------------------------------------|---------------------------|-------------------------|
/// | `Top`        | `top: 0; left: 0; right: 0`                    | full width, top           | flex `FlexStart` / `Stretch` |
/// | `Bottom`     | `bottom: 0; left: 0; right: 0`                 | full width, bottom        | flex `FlexEnd` / `Stretch`   |
/// | `Left`       | `top: 0; bottom: 0; left: 0`                   | natural size, top-left    | flex `FlexStart` / `FlexStart` |
/// | `Right`      | `top: 0; bottom: 0; right: 0`                  | natural size, top-right   | flex `FlexStart` / `FlexEnd` |
/// | `FullScreen` | `inset: 0; display: grid; grid-template-columns: 1fr` | the whole viewport | grid, one `1fr` column  |
/// | `Center`     | centered, `max-width: 100vw`                   | natural size, centered    | flex `Center` / `Center`     |
///
/// `FullScreen` is the one placement that sizes its content: a one-column
/// grid stretches its item across the column and, with the default
/// `align-content`, its auto row down the container — on the web and in
/// Taffy alike. A flex column could only fill the height through the
/// CHILD's `flex-grow`, which the container cannot set. Filling matters
/// beyond the content's own box: an `absolute; inset: 0` descendant pins
/// to its nearest positioned ancestor, which on web is the fixed root and
/// in Taffy the content box — so with a natural-height content box a
/// full-screen drawer's panel drew 0pt tall on native and full height on
/// web.
///
/// `Left`/`Right` content sits at the TOP, not vertically centered: the
/// web root spans the viewport height but its block child keeps its
/// natural height at the root's top. No safety inset anywhere — web has
/// none, so an oversized child meets the viewport edge on every backend.
pub fn viewport_container_rules(placement: ViewportPlacement) -> crate::StyleRules {
    use crate::{AlignItems, FlexDirection, JustifyContent};
    if placement == ViewportPlacement::FullScreen {
        return crate::StyleRules {
            display: Some(crate::DisplayKind::Grid),
            grid_template_columns: Some(vec![crate::TrackSize::Fr(1.0)]),
            ..Default::default()
        };
    }
    let (justify, align) = match placement {
        ViewportPlacement::Top => (JustifyContent::FlexStart, AlignItems::Stretch),
        ViewportPlacement::FullScreen => unreachable!("returned above"),
        ViewportPlacement::Bottom => (JustifyContent::FlexEnd, AlignItems::Stretch),
        ViewportPlacement::Left => (JustifyContent::FlexStart, AlignItems::FlexStart),
        ViewportPlacement::Right => (JustifyContent::FlexStart, AlignItems::FlexEnd),
        ViewportPlacement::Center => (JustifyContent::Center, AlignItems::Center),
    };
    crate::StyleRules {
        flex_direction: Some(FlexDirection::Column),
        justify_content: Some(justify),
        align_items: Some(align),
        ..Default::default()
    }
}

/// Layout rules for a native backend's ANCHORED-portal container: a
/// neutral top-left column. The content child positions itself with
/// absolute insets against the anchor, so the container only supplies
/// the viewport coordinate space.
pub fn anchored_container_rules() -> crate::StyleRules {
    use crate::{AlignItems, FlexDirection, JustifyContent};
    crate::StyleRules {
        flex_direction: Some(FlexDirection::Column),
        justify_content: Some(JustifyContent::FlexStart),
        align_items: Some(AlignItems::FlexStart),
        ..Default::default()
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ElementSide {
    Above,
    Below,
    Start,
    End,
}

impl Default for ElementSide {
    fn default() -> Self {
        ElementSide::Below
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "remote-serde", derive(serde::Serialize, serde::Deserialize))]
pub enum ElementAlign {
    Start,
    Center,
    End,
}

impl Default for ElementAlign {
    fn default() -> Self {
        ElementAlign::Start
    }
}

// =============================================================================
// Anchored-placement resolver (shared by every backend)
// =============================================================================

/// The resolved placement of an anchored overlay: the side actually used
/// (which may differ from the requested side after a collision flip) and
/// the overlay's visual top-left in viewport coordinates.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AnchorPlacement {
    /// The side the overlay was actually placed on. Equal to the requested
    /// side unless [`resolve_anchored_placement`] flipped it to fit.
    pub side: ElementSide,
    /// Visual top-left x (left edge) in viewport pixels.
    pub x: f32,
    /// Visual top-left y (top edge) in viewport pixels.
    pub y: f32,
}

/// Resolve where an anchored overlay's top-left should sit, given the
/// measured sizes. This is the ONE placement algorithm every backend
/// shares, so the same author intent places identically on every
/// platform (CLAUDE.md §7) — per-backend copies of this geometry drift.
/// The pure math lives here; backends supply the measured rects and apply the
/// result with their native positioning API.
///
/// Inputs are all in viewport pixels (origin = top-left of the viewport):
/// - `trigger` — the anchor element's rect.
/// - `content` — the overlay's measured `(width, height)`.
/// - `viewport` — the viewport's `(width, height)`.
/// - `requested_side` / `align` / `offset` — the author's intent.
/// - `edge_gap` — minimum gutter kept between the overlay and every
///   viewport edge when clamping.
///
/// The algorithm: (1) flip `requested_side` to its opposite if it doesn't
/// fit and the opposite has more room; (2) compute the visual top-left for
/// the chosen side + align using the measured content size; (3) clamp the
/// top-left so the whole content rect stays inside the viewport minus
/// `edge_gap`.
pub fn resolve_anchored_placement(
    trigger: ViewportRect,
    content: (f32, f32),
    viewport: (f32, f32),
    requested_side: ElementSide,
    align: ElementAlign,
    offset: f32,
    edge_gap: f32,
) -> AnchorPlacement {
    let bounds = Bounds::new(viewport, EdgeInsets::ZERO);
    let side = pick_anchor_side(requested_side, trigger, content, bounds, offset);
    place_on_side(trigger, content, bounds, side, align, offset, edge_gap)
}

/// Gutter every backend keeps between an anchored overlay and the
/// viewport edges when the clamp kicks in. One value, shared, because
/// the same author intent must not place differently per platform.
pub const ANCHOR_EDGE_GAP: f32 = 8.0;

/// Stateful anchored placement: [`resolve_anchored_placement`] plus a
/// memory of the side it last settled on. This is what a backend holds
/// for the LIFETIME of an anchored overlay and calls on every re-place
/// (scroll, viewport resize, AND content resize).
///
/// # Why the side is sticky
///
/// A stateless re-resolve re-picks the side from the *requested* one on
/// every call. Take a `Below` menu that opened flipped `Above` because
/// its content was too tall to fit below, then shrank (a header search
/// filtered the rows): the stateless resolver now sees room below and
/// jumps the whole panel to the other side of the trigger — mid-typing,
/// under the caret — and jumps it back as soon as a deleted character
/// regrows the list past the threshold. That flip-flop is worse than the
/// staleness it replaces.
///
/// The placer instead KEEPS the side it settled on for as long as the
/// content still fits there, and re-runs the flip rule (from that side)
/// only when it no longer does. Because the overlay re-places on the side
/// it is on, the edge nearest the anchor stays attached: a flipped-above
/// panel that shrinks keeps its BOTTOM edge on the trigger (its top moves
/// down), instead of keeping a stale top and floating away from the
/// trigger — the pre-fix behavior on web, which never re-placed on a
/// content resize at all.
///
/// The settled side resets only with the placer itself (a fresh overlay
/// mount re-evaluates from the requested side).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct AnchoredPlacer {
    requested_side: ElementSide,
    align: ElementAlign,
    offset: f32,
    edge_gap: f32,
    collision_insets: EdgeInsets,
    settled_side: Option<ElementSide>,
}

impl AnchoredPlacer {
    pub fn new(requested_side: ElementSide, align: ElementAlign, offset: f32, edge_gap: f32) -> Self {
        Self {
            requested_side,
            align,
            offset,
            edge_gap,
            collision_insets: EdgeInsets::ZERO,
            settled_side: None,
        }
    }

    /// Keep the overlay inside the viewport minus these insets: a sticky
    /// bottom bar's height, a pinned header's. The flip decides against this
    /// smaller rect and the clamp holds the overlay inside it, `edge_gap`
    /// included. An inset larger than the viewport leaves no room; the clamp
    /// then pins the overlay to the rect's start, as an oversized overlay
    /// pins to the viewport's.
    pub fn with_collision_insets(mut self, insets: EdgeInsets) -> Self {
        self.collision_insets = insets;
        self
    }

    /// The side the last [`place`](Self::place) settled on, if any.
    pub fn settled_side(&self) -> Option<ElementSide> {
        self.settled_side
    }

    /// Resolve the placement for the current measurements and remember
    /// the side chosen. Same flip / align / clamp geometry as
    /// [`resolve_anchored_placement`]; the only difference is which side
    /// the flip rule starts from (see the type docs).
    pub fn place(
        &mut self,
        trigger: ViewportRect,
        content: (f32, f32),
        viewport: (f32, f32),
    ) -> AnchorPlacement {
        let bounds = Bounds::new(viewport, self.collision_insets);
        let side = match self.settled_side {
            Some(settled) if side_fits(settled, trigger, content, bounds, self.offset) => settled,
            Some(settled) => pick_anchor_side(settled, trigger, content, bounds, self.offset),
            None => pick_anchor_side(self.requested_side, trigger, content, bounds, self.offset),
        };
        self.settled_side = Some(side);
        place_on_side(trigger, content, bounds, side, self.align, self.offset, self.edge_gap)
    }
}

/// The rect an anchored overlay stays inside: the viewport, less any
/// collision insets. Its origin is not always `(0, 0)`, which is why the
/// insets can't be expressed by passing a smaller viewport size.
#[derive(Copy, Clone, Debug, PartialEq)]
struct Bounds {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Bounds {
    fn new(viewport: (f32, f32), insets: EdgeInsets) -> Self {
        Self {
            left: insets.left,
            top: insets.top,
            right: viewport.0 - insets.right,
            bottom: viewport.1 - insets.bottom,
        }
    }
}

fn place_on_side(
    trigger: ViewportRect,
    content: (f32, f32),
    bounds: Bounds,
    side: ElementSide,
    align: ElementAlign,
    offset: f32,
    edge_gap: f32,
) -> AnchorPlacement {
    let (y, x) = anchor_top_left(trigger, side, align, offset, content);
    let (y, x) = clamp_into_bounds(y, x, content, bounds, edge_gap);
    AnchorPlacement { side, x, y }
}

/// The overlay's visual top-left `(top, left)` for a given side + align +
/// offset and measured `content` size — the measured align/side geometry
/// WITHOUT any collision flip or viewport clamp.
///
/// This is the shared piece every backend's anchored-overlay placement is
/// built on. [`resolve_anchored_placement`] and [`AnchoredPlacer`] compose
/// it with flip + clamp, so the align/side math is defined in exactly one
/// place (CLAUDE.md §7). Backends place through [`AnchoredPlacer`], not
/// this.
pub fn anchor_top_left(
    rect: ViewportRect,
    side: ElementSide,
    align: ElementAlign,
    offset: f32,
    content: (f32, f32),
) -> (f32, f32) {
    let (ow, oh) = content;
    let cross_h = |align: ElementAlign| match align {
        ElementAlign::Start => rect.x,
        ElementAlign::Center => rect.x + rect.width / 2.0 - ow / 2.0,
        ElementAlign::End => rect.x + rect.width - ow,
    };
    let cross_v = |align: ElementAlign| match align {
        ElementAlign::Start => rect.y,
        ElementAlign::Center => rect.y + rect.height / 2.0 - oh / 2.0,
        ElementAlign::End => rect.y + rect.height - oh,
    };
    match side {
        ElementSide::Below => (rect.y + rect.height + offset, cross_h(align)),
        ElementSide::Above => (rect.y - offset - oh, cross_h(align)),
        ElementSide::Start => (cross_v(align), rect.x - offset - ow),
        ElementSide::End => (cross_v(align), rect.x + rect.width + offset),
    }
}

/// Room the overlay needs along `side`'s axis, and the room `side` and its
/// opposite have: `(needed, have, opposite_have, opposite)`.
fn side_room(
    side: ElementSide,
    trigger: ViewportRect,
    content: (f32, f32),
    bounds: Bounds,
    offset: f32,
) -> (f32, f32, f32, ElementSide) {
    let (ow, oh) = content;
    let needed = match side {
        ElementSide::Above | ElementSide::Below => oh + offset,
        ElementSide::Start | ElementSide::End => ow + offset,
    };
    let below = bounds.bottom - (trigger.y + trigger.height);
    let above = trigger.y - bounds.top;
    let start = trigger.x - bounds.left;
    let end = bounds.right - (trigger.x + trigger.width);
    let (have, opposite_have, opposite) = match side {
        ElementSide::Below => (below, above, ElementSide::Above),
        ElementSide::Above => (above, below, ElementSide::Below),
        ElementSide::Start => (start, end, ElementSide::End),
        ElementSide::End => (end, start, ElementSide::Start),
    };
    (needed, have, opposite_have, opposite)
}

/// Does the measured content fit on `side` without leaving the bounds?
fn side_fits(
    side: ElementSide,
    trigger: ViewportRect,
    content: (f32, f32),
    bounds: Bounds,
    offset: f32,
) -> bool {
    let (needed, have, _, _) = side_room(side, trigger, content, bounds, offset);
    have >= needed
}

/// Pick the side the overlay anchors on. If the requested side lacks room
/// for the measured content, flip to the opposite — unless the opposite is
/// even tighter (then keep the original and let it overflow, matching what
/// most popover libraries do).
fn pick_anchor_side(
    requested: ElementSide,
    trigger: ViewportRect,
    content: (f32, f32),
    bounds: Bounds,
    offset: f32,
) -> ElementSide {
    let (needed, have, opposite_have, opposite) =
        side_room(requested, trigger, content, bounds, offset);
    if have < needed && opposite_have > have {
        opposite
    } else {
        requested
    }
}

/// Clamp the overlay's `(top, left)` so its full content rect stays inside
/// `bounds` with an `edge_gap` gutter on every side. Content too big to fit
/// pins to the bounds' top-left.
fn clamp_into_bounds(
    top: f32,
    left: f32,
    content: (f32, f32),
    bounds: Bounds,
    edge_gap: f32,
) -> (f32, f32) {
    let (ow, oh) = content;
    let (min_left, min_top) = (bounds.left + edge_gap, bounds.top + edge_gap);
    let max_left = (bounds.right - edge_gap - ow).max(min_left);
    let max_top = (bounds.bottom - edge_gap - oh).max(min_top);
    (crate::num::clamp_f32(top, min_top, max_top), crate::num::clamp_f32(left, min_left, max_left))
}

#[cfg(test)]
mod placement_tests {
    use super::*;

    /// The report behind collision insets, in its own numbers: a 1440x900
    /// window with a sticky bar from y 843, and a Select whose trigger ends at
    /// y 800. Below the trigger the 2-row panel fits the VIEWPORT, so it drew
    /// across the bar.
    fn panel_over_a_sticky_bar(insets: EdgeInsets) -> AnchorPlacement {
        let trigger = ViewportRect { x: 100.0, y: 760.0, width: 200.0, height: 40.0 };
        AnchoredPlacer::new(ElementSide::Below, ElementAlign::Start, 5.0, GAP)
            .with_collision_insets(insets)
            .place(trigger, (200.0, 78.0), (1440.0, 900.0))
    }

    #[test]
    fn regression_panel_flips_above_a_sticky_bottom_bar() {
        let open = panel_over_a_sticky_bar(EdgeInsets::ZERO);
        assert_eq!((open.side, open.y), (ElementSide::Below, 805.0), "no insets: over the bar");
        let flipped = panel_over_a_sticky_bar(EdgeInsets { bottom: 57.0, ..EdgeInsets::ZERO });
        assert_eq!(flipped.side, ElementSide::Above);
        assert_eq!(flipped.y, 760.0 - 5.0 - 78.0);
    }

    #[test]
    fn collision_top_inset_flips_below_a_pinned_header() {
        let trigger = ViewportRect { x: 100.0, y: 90.0, width: 100.0, height: 30.0 };
        let place = |top| {
            AnchoredPlacer::new(ElementSide::Above, ElementAlign::Start, 0.0, GAP)
                .with_collision_insets(EdgeInsets { top, ..EdgeInsets::ZERO })
                .place(trigger, (100.0, 60.0), VP)
        };
        assert_eq!(place(0.0).side, ElementSide::Above, "fits above in the bare viewport");
        let under_header = place(64.0);
        assert_eq!(under_header.side, ElementSide::Below);
        assert_eq!(under_header.y, 120.0);
    }

    /// Neither side fits: the clamp holds the panel inside the insets, with
    /// the gutter, on both the near and the far edge.
    #[test]
    fn collision_clamp_holds_a_panel_inside_top_and_bottom_insets() {
        let insets = EdgeInsets { top: 100.0, bottom: 100.0, ..EdgeInsets::ZERO };
        let trigger = ViewportRect { x: 10.0, y: 390.0, width: 50.0, height: 20.0 };
        let mut placer =
            AnchoredPlacer::new(ElementSide::Below, ElementAlign::Start, 0.0, GAP).with_collision_insets(insets);

        let p = placer.place(trigger, (100.0, 300.0), VP);
        assert_eq!(p.side, ElementSide::Below);
        assert_eq!(p.y, 800.0 - 100.0 - GAP - 300.0, "pushed up off the bottom bar");

        let trigger_high = ViewportRect { y: 50.0, ..trigger };
        let p = AnchoredPlacer::new(ElementSide::Above, ElementAlign::Start, 0.0, GAP)
            .with_collision_insets(insets)
            .place(trigger_high, (100.0, 30.0), VP);
        assert_eq!(p.side, ElementSide::Below, "above has no room inside the header inset");
        assert_eq!(p.y, 100.0 + GAP, "the trigger sits under the header: pushed down off it");
    }

    #[test]
    fn collision_left_and_right_insets_clamp_the_cross_axis() {
        let insets = EdgeInsets { left: 240.0, right: 300.0, ..EdgeInsets::ZERO };
        let at = |x| {
            AnchoredPlacer::new(ElementSide::Below, ElementAlign::Start, 0.0, GAP)
                .with_collision_insets(insets)
                .place(ViewportRect { x, y: 100.0, width: 50.0, height: 20.0 }, (200.0, 50.0), VP)
                .x
        };
        assert_eq!(at(10.0), 240.0 + GAP, "out from under a sidebar");
        assert_eq!(at(900.0), 1000.0 - 300.0 - GAP - 200.0, "out from under a right rail");
    }

    /// An inset wider than the viewport leaves no rect. The placer still
    /// returns a position, rather than an inverted clamp's panic or NaN.
    #[test]
    fn collision_insets_bigger_than_the_viewport_pin_to_the_start() {
        let p = AnchoredPlacer::new(ElementSide::Below, ElementAlign::Start, 0.0, GAP)
            .with_collision_insets(EdgeInsets { top: 900.0, bottom: 900.0, ..EdgeInsets::ZERO })
            .place(trigger(), (120.0, 60.0), VP);
        assert_eq!(p.y, 900.0 + GAP);
    }

    /// The sticky side keeps deciding against the insets as content changes.
    #[test]
    fn collision_settled_side_reflips_when_growth_reaches_the_inset() {
        let trigger = ViewportRect { x: 10.0, y: 400.0, width: 50.0, height: 20.0 };
        let mut placer = AnchoredPlacer::new(ElementSide::Below, ElementAlign::Start, 0.0, GAP)
            .with_collision_insets(EdgeInsets { bottom: 100.0, ..EdgeInsets::ZERO });
        assert_eq!(placer.place(trigger, (50.0, 200.0), VP).side, ElementSide::Below);
        assert_eq!(placer.place(trigger, (50.0, 300.0), VP).side, ElementSide::Above, "280 left below");
    }

    const VP: (f32, f32) = (1000.0, 800.0);
    const GAP: f32 = 8.0;

    fn trigger() -> ViewportRect {
        ViewportRect { x: 400.0, y: 300.0, width: 100.0, height: 40.0 }
    }

    #[test]
    fn below_start_sits_under_the_trigger() {
        let p = resolve_anchored_placement(
            trigger(), (120.0, 60.0), VP, ElementSide::Below, ElementAlign::Start, 4.0, GAP,
        );
        assert_eq!(p.side, ElementSide::Below);
        assert_eq!(p.y, 300.0 + 40.0 + 4.0); // below the trigger + offset
        assert_eq!(p.x, 400.0); // start-aligned to trigger left
    }

    #[test]
    fn center_align_centers_content_on_trigger() {
        let p = resolve_anchored_placement(
            trigger(), (120.0, 60.0), VP, ElementSide::Below, ElementAlign::Center, 0.0, GAP,
        );
        // trigger center x = 450; content half-width 60 → left 390.
        assert_eq!(p.x, 390.0);
    }

    #[test]
    fn below_flips_to_above_when_it_does_not_fit() {
        // Trigger near the bottom: not enough room below for a tall overlay,
        // but plenty above → flip to Above.
        let low = ViewportRect { x: 400.0, y: 760.0, width: 100.0, height: 30.0 };
        let p = resolve_anchored_placement(
            low, (120.0, 200.0), VP, ElementSide::Below, ElementAlign::Start, 0.0, GAP,
        );
        assert_eq!(p.side, ElementSide::Above);
        assert_eq!(p.y, 760.0 - 200.0); // above: trigger.y - offset - content height
    }

    #[test]
    fn keeps_requested_side_when_opposite_is_tighter() {
        // Trigger near the top with a very tall overlay: Below doesn't quite
        // fit (750 < 760 needed) but Above is far tighter (only 20) → keep
        // the requested Below and let it overflow.
        let near_top = ViewportRect { x: 10.0, y: 20.0, width: 100.0, height: 30.0 };
        let p = resolve_anchored_placement(
            near_top, (120.0, 760.0), VP, ElementSide::Below, ElementAlign::Start, 0.0, GAP,
        );
        assert_eq!(p.side, ElementSide::Below);
    }

    /// The bug-report geometry: a 900px-tall viewport, a 40px trigger at
    /// y=590, a `Below` menu tall enough (12 rows) to flip `Above`.
    const MENU_VP: (f32, f32) = (1200.0, 900.0);
    fn menu_trigger() -> ViewportRect {
        ViewportRect { x: 300.0, y: 590.0, width: 120.0, height: 40.0 }
    }

    /// Regression (idea-ui `Menu` with a header search, all platforms): a
    /// `Below` menu opened flipped `Above` with its bottom on the trigger;
    /// typing in the header filtered 12 rows to 2, and the panel kept its
    /// old top (~218px) — its bottom ended ~180px above the trigger. Web
    /// never re-placed on a content resize; the backends that did
    /// re-resolve every frame (iOS, Linux) instead jumped the panel to the
    /// other side of the trigger under the caret.
    ///
    /// The placer must re-place on the side it settled on, keeping the
    /// edge nearest the anchor (the bottom) attached. Fails before the fix
    /// two ways: there was no stateful placer to call, and the stateless
    /// resolve on the shrunk content picks `Below` (the jump).
    #[test]
    fn regression_flipped_menu_reanchors_when_content_shrinks() {
        let mut placer = AnchoredPlacer::new(ElementSide::Below, ElementAlign::Start, 4.0, GAP);
        let tall = (240.0, 368.0);
        let opened = placer.place(menu_trigger(), tall, MENU_VP);
        assert_eq!(opened.side, ElementSide::Above, "12 rows don't fit below → flipped");
        assert_eq!(opened.y + tall.1, 590.0 - 4.0, "flipped panel's bottom sits on the trigger");

        let short = (240.0, 96.0);
        let shrunk = placer.place(menu_trigger(), short, MENU_VP);
        assert_eq!(shrunk.side, ElementSide::Above, "a shrink must not jump the panel across the trigger");
        assert_eq!(
            shrunk.y + short.1,
            590.0 - 4.0,
            "the shrunk panel's BOTTOM must stay on the trigger (got top {}, bottom {})",
            shrunk.y,
            shrunk.y + short.1,
        );
        assert!(shrunk.y > opened.y, "the top edge moves down; it must not stay stale");

        // Growing back (characters deleted) keeps it above too — no flicker.
        let regrown = placer.place(menu_trigger(), tall, MENU_VP);
        assert_eq!(regrown, opened);
    }

    /// The stateless resolver is the "fresh mount" answer: the shrunk menu
    /// fits below, so a NEW overlay with that content opens on the
    /// requested side. Pins the difference the placer's memory makes.
    #[test]
    fn stateless_resolve_prefers_requested_side_when_it_fits() {
        let p = resolve_anchored_placement(
            menu_trigger(), (240.0, 96.0), MENU_VP, ElementSide::Below, ElementAlign::Start, 4.0, GAP,
        );
        assert_eq!(p.side, ElementSide::Below);
    }

    /// The settled side is held only while the content fits there. A
    /// flipped-above panel whose content grows past the room above (and
    /// the room below is larger) re-runs the flip rule and goes back below.
    #[test]
    fn placer_reflips_when_settled_side_stops_fitting() {
        // Trigger in the lower-middle: 420 above, 440 below.
        let trigger = ViewportRect { x: 300.0, y: 420.0, width: 120.0, height: 40.0 };
        let mut placer = AnchoredPlacer::new(ElementSide::Above, ElementAlign::Start, 0.0, GAP);
        let first = placer.place(trigger, (240.0, 300.0), MENU_VP);
        assert_eq!(first.side, ElementSide::Above);
        let grown = placer.place(trigger, (240.0, 430.0), MENU_VP);
        assert_eq!(grown.side, ElementSide::Below, "430 > 420 above, 440 below → flip");
        assert_eq!(placer.settled_side(), Some(ElementSide::Below));
        assert_eq!(grown.y, 460.0);
    }

    /// A placer's first call is exactly the stateless resolve.
    #[test]
    fn placer_first_call_matches_stateless_resolve() {
        let low = ViewportRect { x: 400.0, y: 760.0, width: 100.0, height: 30.0 };
        for (side, content) in [
            (ElementSide::Below, (120.0, 200.0)),
            (ElementSide::Below, (120.0, 20.0)),
            (ElementSide::End, (300.0, 50.0)),
        ] {
            let mut placer = AnchoredPlacer::new(side, ElementAlign::Center, 2.0, GAP);
            assert_eq!(
                placer.place(low, content, VP),
                resolve_anchored_placement(low, content, VP, side, ElementAlign::Center, 2.0, GAP),
            );
        }
    }

    #[test]
    fn clamps_into_viewport_with_gap() {
        // End-aligned far-right trigger would push content off-screen; clamp.
        let right = ViewportRect { x: 980.0, y: 300.0, width: 15.0, height: 40.0 };
        let p = resolve_anchored_placement(
            right, (200.0, 60.0), VP, ElementSide::Below, ElementAlign::Start, 0.0, GAP,
        );
        // max_left = 1000 - 8 - 200 = 792; content can't exceed it.
        assert_eq!(p.x, 792.0);
        assert!(p.x >= GAP && p.y >= GAP);
    }
}

// =============================================================================
// Target
// =============================================================================

/// Where a portal mounts in the host tree, plus the positioning
/// intent the backend uses to lay out the portal's frame within that
/// target.
#[derive(Clone)]
pub enum PortalTarget {
    /// Viewport-rooted, positioned per the embedded placement.
    Viewport(ViewportPlacement),
    /// Anchored to an element, positioned per side / align / offset.
    Anchor {
        target: AnchorTarget,
        side: ElementSide,
        align: ElementAlign,
        offset: f32,
        /// Viewport edges the overlay stays clear of, in the viewport's own
        /// units: the flip and the clamp treat the viewport as this much
        /// smaller on each side. See [`AnchoredPlacer::with_collision_insets`].
        collision_insets: EdgeInsets,
    },
    /// Named slot (reserved for future use).
    Named(&'static str),
}

// =============================================================================
// Layer
// =============================================================================

/// Which stacking layer a portal mounts in — see the module's
/// "Stacking" section.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PortalLayer {
    /// Mount order among the other normal portals: a later one covers
    /// an earlier one.
    #[default]
    Normal,
    /// Above every [`Normal`](Self::Normal) portal, whenever either
    /// mounted; topmost portals among themselves stack by mount order.
    /// For content that must never be covered by a later overlay and
    /// never blocks it either — a toast stack, which stays click-through.
    Topmost,
}

/// The `z_index` a [`PortalLayer::Topmost`] portal's root carries.
///
/// Every backend already orders portal roots by their `z_index` (web
/// `z-index` on the root under `<body>`, iOS/macOS `zPosition` plus the
/// window-subview reorder, Android `translationZ` among the decor view's
/// children, the GPU renderer's overlay pass), so the layer is that one
/// value. Far above any `z_index` an app gives a portal of its own, and
/// small enough for Android's linear z → `translationZ` mapping to stay
/// shadow-free.
pub const TOPMOST_PORTAL_Z: i32 = 10_000;

impl PortalLayer {
    /// The `z_index` this layer puts on a portal root, or `None` for the
    /// normal layer (the root keeps whatever its own style says).
    pub fn root_z_index(self) -> Option<i32> {
        match self {
            PortalLayer::Normal => None,
            PortalLayer::Topmost => Some(TOPMOST_PORTAL_Z),
        }
    }
}

/// Paint order (bottom first) of live portals given in mount order:
/// what every backend's z-ordering produces from
/// [`PortalLayer::root_z_index`]. The policy the backends realize, named
/// so it can be tested on its own.
pub fn portal_paint_order(layers: &[PortalLayer]) -> Vec<usize> {
    let zs: Vec<f32> = layers.iter().map(|l| l.root_z_index().unwrap_or(0) as f32).collect();
    crate::style::z_paint_order(&zs)
}

#[cfg(test)]
mod layer_tests {
    use super::*;

    /// A toast host mounts first; a modal (scrim + content) and a drawer
    /// mounted after it still paint beneath it.
    #[test]
    fn a_topmost_portal_stays_above_later_normal_portals() {
        use PortalLayer::*;
        assert_eq!(portal_paint_order(&[Topmost, Normal, Normal, Normal]), vec![1, 2, 3, 0]);
    }

    /// Without a topmost portal the order is mount order, and topmost
    /// portals among themselves keep theirs.
    #[test]
    fn mount_order_breaks_ties_within_a_layer() {
        use PortalLayer::*;
        assert_eq!(portal_paint_order(&[Normal, Normal, Normal]), vec![0, 1, 2]);
        assert_eq!(portal_paint_order(&[Topmost, Normal, Topmost, Normal]), vec![1, 3, 0, 2]);
    }

    #[test]
    fn only_the_topmost_layer_sets_a_z_index() {
        assert_eq!(PortalLayer::default(), PortalLayer::Normal);
        assert_eq!(PortalLayer::Normal.root_z_index(), None);
        assert_eq!(PortalLayer::Topmost.root_z_index(), Some(TOPMOST_PORTAL_Z));
    }
}

// =============================================================================
// Handle + ops
// =============================================================================

#[derive(Clone)]
pub struct PortalHandle {
    node: Rc<dyn Any>,
    #[allow(dead_code)]
    ops: &'static dyn PortalOps,
}

impl PortalHandle {
    pub fn new(node: Rc<dyn Any>, ops: &'static dyn PortalOps) -> Self {
        Self { node, ops }
    }

    pub fn node(&self) -> &dyn Any {
        &*self.node
    }
}

pub trait PortalOps {}


