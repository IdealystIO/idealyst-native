//! Where the renderer draws a node, for the renderer and for every pointer
//! walk: hit testing, the touch, wheel and file-drop responder paths, the
//! hover path, the scroll chain and a node's origin. One fold for all of
//! them, so a press lands on the box the reader sees, as it does on web,
//! iOS and Android.
//!
//! A walk carries a [`Placement`] down the tree: where the parent puts its
//! children, the scale its ancestors give them, the scroll view a sticky
//! child pins against, and the map that undoes the ancestors' rotations.
//! [`Placement::place`] folds a node's layout frame into its [`Drawn`] box:
//!
//! 1. the frame, scaled by the ancestors' scale, at the parent's origin;
//! 2. a sticky pin's shift ([`sticky_shift`]);
//! 3. the node's static transform (`NodeData::drawn_transform`) and its
//!    animated one (`AnimatedOverrides`): scale around the box's centre,
//!    then translate, static before animated; and a `Translate` keyboard
//!    avoider's lift;
//! 4. its rotation, static plus animated, which turns the node and its
//!    whole subtree around the drawn box's centre.
//!
//! The renderer draws a rotation by turning everything the subtree staged
//! (`rotate_staged`). A walk turns the pointer back by the same angle
//! instead ([`Drawn::local`], [`Drawn::contains`]) and tests an upright box.
//! For example, a 40×40 pressable at (20, 20) with `translateX(100px)` is
//! drawn at (120, 20): a press at (130, 40) reaches it and reads the local
//! point (10, 20).

use runtime_layout::Frame;

use crate::backend_impl::WgpuBackend;
use crate::node::{NodeData, NodeKind, WgpuNode};
use crate::sticky::EnclosingScroll;
use crate::time::Instant;

/// An affine map of the plane, `(x, y) → (a·x + c·y + e, b·x + d·y + f)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Affine {
    a: f32,
    b: f32,
    c: f32,
    d: f32,
    e: f32,
    f: f32,
}

impl Affine {
    pub(crate) const IDENTITY: Self = Self { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    /// The turn by `-turn` radians around `pivot`, which undoes a turn by
    /// `turn` there.
    fn unturning(turn: f32, (px, py): (f32, f32)) -> Self {
        let (sin, cos) = turn.sin_cos();
        Self { a: cos, b: -sin, c: sin, d: cos, e: px - px * cos - py * sin, f: py + px * sin - py * cos }
    }

    pub(crate) fn apply(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    /// `then` applied after `self`.
    fn then(self, then: Self) -> Self {
        Self {
            a: then.a * self.a + then.c * self.b,
            b: then.b * self.a + then.d * self.b,
            c: then.a * self.c + then.c * self.d,
            d: then.b * self.c + then.d * self.d,
            e: then.a * self.e + then.c * self.f + then.e,
            f: then.b * self.e + then.d * self.f + then.f,
        }
    }
}

/// A node's drawn box before its rotation, steps 1 to 3 of the module
/// docs, with the scale and rotation that put it there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Fold {
    pub(crate) x: f32,
    pub(crate) y: f32,
    pub(crate) w: f32,
    pub(crate) h: f32,
    /// Drawn size over layout size, per axis: the scale the node's
    /// children inherit.
    pub(crate) scale: (f32, f32),
    /// The rotation of the node and its subtree around the box's centre,
    /// in radians, clockwise.
    pub(crate) turn: f32,
}

/// Steps 1 to 3 of the module docs for `data`, whose layout frame is
/// `frame`: placed at `parent` with the ancestors' scale `acc` and the
/// sticky shift `sticky` (already in drawn px, from [`sticky_shift`]).
/// `now` samples a running `transform_transition`.
pub(crate) fn fold(
    backend: &WgpuBackend,
    data: &NodeData,
    frame: &Frame,
    parent: (f32, f32),
    acc: (f32, f32),
    sticky: (f32, f32),
    now: Instant,
) -> Fold {
    let animated = data.animated.as_deref();
    let local_tx = animated.and_then(|a| a.translate_x).unwrap_or(0.0);
    // A `Translate` keyboard avoider's lift composes with the author's
    // own animated translate.
    let local_ty = animated.and_then(|a| a.translate_y).unwrap_or(0.0) - data.keyboard_lift;
    let local_sx = animated.and_then(|a| a.scale_x).unwrap_or(1.0);
    let local_sy = animated.and_then(|a| a.scale_y).unwrap_or(1.0);
    let local_turn = animated.and_then(|a| a.rotate_z).unwrap_or(0.0);
    let base_w = frame.width * acc.0;
    let base_h = frame.height * acc.1;
    let base_x = parent.0 + frame.x * acc.0 + sticky.0;
    let base_y = parent.1 + frame.y * acc.1 + sticky.1;
    // Percent translates resolve against the node's pre-scale size, as
    // CSS's `translateX(50%)` does. Partway from the previous transform
    // while a `transform_transition` runs.
    let shown = data.drawn_transform(&backend.animator, now);
    let tx = shown.translate.x.map_or(0.0, |t| t.resolve(frame.width)) + local_tx;
    let ty = shown.translate.y.map_or(0.0, |t| t.resolve(frame.height)) + local_ty;
    let sx = shown.scale[0] * local_sx;
    let sy = shown.scale[1] * local_sy;
    let (w, h) = (base_w * sx, base_h * sy);
    Fold {
        x: base_x + base_w * 0.5 - w * 0.5 + tx,
        y: base_y + base_h * 0.5 - h * 0.5 + ty,
        w,
        h,
        scale: (acc.0 * sx, acc.1 * sy),
        turn: (shown.rotate + local_turn).to_radians(),
    }
}

/// A `Position::Sticky` node's pin shift inside the scroll view `scroll`,
/// in drawn px: `runtime_shared::sticky::translate` in layout px, scaled
/// per axis by the ancestors' scale `acc` as the frame is. Zero outside a
/// scroll view, for a node not in the sticky registry, and for one
/// registered against another scroll view (CSS's "no scrolling parent ⇒
/// relative").
pub(crate) fn sticky_shift(
    backend: &WgpuBackend,
    node: &WgpuNode,
    scroll: Option<EnclosingScroll>,
    acc: (f32, f32),
) -> (f32, f32) {
    let Some(scroll) = scroll else { return (0.0, 0.0) };
    let key = std::rc::Rc::as_ptr(node) as usize;
    backend
        .sticky_registry
        .get(&key)
        .filter(|child| child.scroll_layout == Some(scroll.scroll_layout))
        .map(|child| {
            let (dx, dy) = runtime_shared::sticky::translate(
                child.insets,
                child.natural,
                child.size,
                scroll.scroll_offset,
                scroll.scroll_extent,
            );
            (dx * acc.0, dy * acc.1)
        })
        .unwrap_or((0.0, 0.0))
}

/// What a walk knows on its way down: where the parent puts its children.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Placement {
    origin: (f32, f32),
    scale: (f32, f32),
    scroll: Option<EnclosingScroll>,
    /// Screen → this level's upright space: every ancestor's rotation
    /// undone.
    unturn: Affine,
}

impl Placement {
    /// A walk's start: children at `origin`, unscaled, upright and in no
    /// scroll view. The tree's root starts at (0, 0) and an overlay layer
    /// at its portal's origin, as the renderer's passes start them.
    pub(crate) fn at(origin: (f32, f32)) -> Self {
        Self { origin, scale: (1.0, 1.0), scroll: None, unturn: Affine::IDENTITY }
    }

    /// Where `node` is drawn, placed here.
    pub(crate) fn place(&self, backend: &WgpuBackend, node: &WgpuNode) -> Drawn {
        let data = node.borrow();
        let frame = backend.layout.frame_of(data.layout);
        let sticky = sticky_shift(backend, node, self.scroll, self.scale);
        let fold = fold(backend, &data, &frame, self.origin, self.scale, sticky, Instant::now());
        let unturn = if fold.turn == 0.0 {
            self.unturn
        } else {
            self.unturn.then(Affine::unturning(fold.turn, (fold.x + fold.w * 0.5, fold.y + fold.h * 0.5)))
        };
        // A scroll view shifts its children by its offset (unscaled, as
        // the renderer does) and is the scroll view they pin against.
        let (origin, scroll) = match &data.kind {
            NodeKind::ScrollView { offset_x, offset_y, .. } => (
                (fold.x - *offset_x, fold.y - *offset_y),
                Some(EnclosingScroll {
                    scroll_layout: data.layout,
                    scroll_offset: (*offset_x, *offset_y),
                    scroll_extent: (frame.width, frame.height),
                }),
            ),
            _ => ((fold.x, fold.y), self.scroll),
        };
        Drawn { fold, unturn, inner: Placement { origin, scale: fold.scale, scroll, unturn } }
    }
}

/// A node as drawn ([`Placement::place`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct Drawn {
    fold: Fold,
    /// Screen → the node's upright space, its own rotation undone too.
    unturn: Affine,
    /// Where the node's children go.
    pub(crate) inner: Placement,
}

impl Drawn {
    /// The drawn box's top-left before its rotation, in screen px.
    pub(crate) fn origin(&self) -> (f32, f32) {
        (self.fold.x, self.fold.y)
    }

    /// The drawn box before its rotation: `(x, y, width, height)`.
    pub(crate) fn rect(&self) -> (f32, f32, f32, f32) {
        (self.fold.x, self.fold.y, self.fold.w, self.fold.h)
    }

    /// Whether the screen point `point` is on the drawn box, edges
    /// included.
    pub(crate) fn contains(&self, point: (f32, f32)) -> bool {
        let (x, y) = self.unturn.apply(point);
        let f = &self.fold;
        x >= f.x && x <= f.x + f.w && y >= f.y && y <= f.y + f.h
    }

    /// The screen point `point` in the node's own layout px, (0, 0) at its
    /// top-left: what a touch, wheel or drop handler reads, as UIKit's
    /// `location(in:)` and Android's transformed `MotionEvent` give it. A
    /// node scaled to nothing reads 0 on that axis.
    pub(crate) fn local(&self, point: (f32, f32)) -> (f32, f32) {
        let (x, y) = self.unturn.apply(point);
        let f = &self.fold;
        let per = |d: f32, scale: f32| if scale == 0.0 { 0.0 } else { d / scale };
        (per(x - f.x, f.scale.0), per(y - f.y, f.scale.1))
    }
}

#[cfg(test)]
mod tests {
    //! A press lands on the box the reader sees: every pointer walk places
    //! a node where the renderer draws it, its static and animated
    //! transforms included.
    use crate::host::{absolute_origin, hit_test_at, Host};
    use crate::node::WgpuNode;
    use render_api::{PointerButton, PointerEvent, PointerId};
    use runtime_shared::animation::AnimProp;
    use runtime_shared::{
        ColorScheme, Length, Platform, Position, StyleRules, Tokenized, TouchEvent, TouchResponse, Transform,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    type Log = Rc<RefCell<Vec<&'static str>>>;

    fn px(v: f32) -> Option<Tokenized<Length>> {
        Some(Tokenized::Literal(Length::Px(v)))
    }

    /// An absolute `w`×`h` box at (`left`, `top`) with `transform`.
    fn boxed(left: f32, top: f32, w: f32, h: f32, transform: Vec<Transform>) -> Rc<StyleRules> {
        Rc::new(StyleRules {
            width: px(w),
            height: px(h),
            position: Some(Position::Absolute),
            left: px(left),
            top: px(top),
            transform: (!transform.is_empty()).then_some(transform),
            ..Default::default()
        })
    }

    /// A 300×100 root holding one pressable styled `style`, which logs
    /// "pressed" when clicked.
    fn host_with(style: Rc<StyleRules>) -> (Host, WgpuNode, WgpuNode, Log) {
        let host = Host::new(Rc::new(crate::native_skin::NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
        let log: Log = Rc::new(RefCell::new(Vec::new()));
        let (root, pressable) = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            b.apply_style_impl(&root, &Rc::new(StyleRules { width: px(300.0), height: px(100.0), ..Default::default() }));
            let l = log.clone();
            let pressable = b.create_pressable_impl(Rc::new(move || l.borrow_mut().push("pressed")), &Default::default());
            b.apply_style_impl(&pressable, &style);
            b.insert_impl(&mut root, pressable.clone());
            b.finish_impl(root.clone());
            (root, pressable)
        };
        relayout(&host, &root);
        (host, root, pressable, log)
    }

    fn relayout(host: &Host, root: &WgpuNode) {
        let mut b = host.backend().borrow_mut();
        let layout = root.borrow().layout;
        b.layout.compute(layout, 300.0, 100.0);
    }

    fn hits(host: &Host, root: &WgpuNode, node: &WgpuNode, at: (f32, f32)) -> bool {
        let b = host.backend().borrow();
        hit_test_at(&b, root, at).is_some_and(|(hit, ..)| Rc::ptr_eq(&hit, node))
    }

    fn click(host: &mut Host, at: (f32, f32)) {
        let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: at };
        host.pointer_down(ev);
        host.pointer_up(ev);
    }

    /// Regression: a pressable moved by `translateX(100px)` was drawn
    /// 100px right of its layout box but took presses in the layout box,
    /// so a press on it missed and a press on the empty space it left
    /// pressed it.
    #[test]
    fn regression_a_press_lands_on_a_translated_pressable() {
        let (mut host, root, pressable, log) =
            host_with(boxed(20.0, 20.0, 40.0, 40.0, vec![Transform::TranslateX(Length::Px(100.0))]));
        assert!(hits(&host, &root, &pressable, (130.0, 40.0)), "layout x + 110 is on the drawn box");
        assert!(!hits(&host, &root, &pressable, (30.0, 40.0)), "layout x + 10 is where it no longer is");
        click(&mut host, (130.0, 40.0));
        assert_eq!(*log.borrow(), ["pressed"]);
        click(&mut host, (30.0, 40.0));
        assert_eq!(*log.borrow(), ["pressed"], "the vacated space takes no press");
    }

    /// Regression: an animated translate moved the drawn box only.
    #[test]
    fn regression_a_press_lands_on_an_animated_translate() {
        let (host, root, pressable, _log) = host_with(boxed(20.0, 20.0, 40.0, 40.0, vec![]));
        host.backend().borrow_mut().set_animated_f32_impl(&pressable, AnimProp::TranslateX, 100.0);
        assert!(hits(&host, &root, &pressable, (130.0, 40.0)));
        assert!(!hits(&host, &root, &pressable, (30.0, 40.0)));
    }

    /// A scale grows the box around its centre: the 40×40 box at
    /// (20, 20) doubled covers (0, 0)..(80, 80).
    #[test]
    fn a_scaled_pressable_takes_presses_across_its_drawn_box() {
        let (host, root, pressable, _log) = host_with(boxed(20.0, 20.0, 40.0, 40.0, vec![Transform::Scale(2.0)]));
        assert!(hits(&host, &root, &pressable, (75.0, 75.0)));
        assert!(hits(&host, &root, &pressable, (5.0, 5.0)));
        assert!(!hits(&host, &root, &pressable, (85.0, 40.0)));
        let anim = host_with(boxed(20.0, 20.0, 40.0, 40.0, vec![]));
        anim.0.backend().borrow_mut().set_animated_f32_impl(&anim.2, AnimProp::Scale, 0.5);
        assert!(!hits(&anim.0, &anim.1, &anim.2, (25.0, 25.0)), "a half-size box leaves its corners");
        assert!(hits(&anim.0, &anim.1, &anim.2, (35.0, 35.0)));
    }

    /// A rotation turns the box around its centre: an 80×20 box centred
    /// on (60, 50) turned a quarter stands 20 wide and 80 tall there.
    #[test]
    fn a_rotated_pressable_takes_presses_where_it_turned_to() {
        let (host, root, pressable, _log) = host_with(boxed(20.0, 40.0, 80.0, 20.0, vec![Transform::Rotate(90.0)]));
        assert!(hits(&host, &root, &pressable, (60.0, 15.0)), "the top of the turned box");
        assert!(hits(&host, &root, &pressable, (65.0, 85.0)), "its bottom");
        assert!(!hits(&host, &root, &pressable, (25.0, 50.0)), "the end it turned away from");
    }

    /// A child goes where its transformed parent draws it.
    #[test]
    fn a_child_moves_with_its_translated_parent() {
        let host = Host::new(Rc::new(crate::native_skin::NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
        let (root, child) = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            b.apply_style_impl(&root, &Rc::new(StyleRules { width: px(300.0), height: px(100.0), ..Default::default() }));
            let mut parent = b.create_view_impl(&Default::default());
            b.apply_style_impl(&parent, &boxed(0.0, 0.0, 60.0, 60.0, vec![Transform::TranslateX(Length::Px(100.0))]));
            let child = b.create_pressable_impl(Rc::new(|| {}), &Default::default());
            b.apply_style_impl(&child, &boxed(10.0, 10.0, 20.0, 20.0, vec![]));
            b.insert_impl(&mut parent, child.clone());
            b.insert_impl(&mut root, parent);
            b.finish_impl(root.clone());
            (root, child)
        };
        relayout(&host, &root);
        assert!(hits(&host, &root, &child, (120.0, 20.0)));
        assert!(!hits(&host, &root, &child, (20.0, 20.0)));
        assert_eq!(absolute_origin(&host.backend().borrow(), &child), (110.0, 10.0));
    }

    /// A sticky header pinned over a scrolled list takes presses where it
    /// is pinned: scrolled 50px, a header laid out at y 0 is drawn at the
    /// top of the scroll view, not 50px above it.
    #[test]
    fn a_pinned_sticky_header_takes_presses_where_it_is_pinned() {
        let host = Host::new(Rc::new(crate::native_skin::NativeSkin::new(Platform::MacOs)), ColorScheme::Light);
        let (root, header) = {
            let backend = host.backend().clone();
            let mut b = backend.borrow_mut();
            let mut root = b.create_view_impl(&Default::default());
            b.apply_style_impl(&root, &Rc::new(StyleRules { width: px(300.0), height: px(100.0), ..Default::default() }));
            let mut list = b.create_scroll_view_impl(runtime_shared::ScrollAxis::Vertical, None, &Default::default());
            b.apply_style_impl(&list, &Rc::new(StyleRules { width: px(300.0), height: px(100.0), ..Default::default() }));
            let header = b.create_pressable_impl(Rc::new(|| {}), &Default::default());
            b.apply_style_impl(
                &header,
                &Rc::new(StyleRules {
                    width: px(300.0),
                    height: px(20.0),
                    position: Some(Position::Sticky),
                    top: px(0.0),
                    ..Default::default()
                }),
            );
            let rows = b.create_view_impl(&Default::default());
            b.apply_style_impl(&rows, &Rc::new(StyleRules { width: px(300.0), height: px(400.0), ..Default::default() }));
            b.insert_impl(&mut list, header.clone());
            b.insert_impl(&mut list, rows);
            if let crate::node::NodeKind::ScrollView { offset_y, .. } = &mut list.borrow_mut().kind {
                *offset_y = 50.0;
            }
            b.insert_impl(&mut root, list);
            b.finish_impl(root.clone());
            (root, header)
        };
        relayout(&host, &root);
        {
            let mut b = host.backend().borrow_mut();
            let b = &mut *b;
            crate::sticky::refresh_layout_positions(&mut b.sticky_registry, &b.layout);
        }
        assert!(hits(&host, &root, &header, (150.0, 10.0)), "the pinned header");
        assert!(!hits(&host, &root, &header, (150.0, 30.0)), "the rows below it");
    }

    /// A touch handler reads its point in the view's own layout space:
    /// a press 10px into a box drawn 100px right reads x 10, and the
    /// centre of a doubled box reads its layout centre.
    #[test]
    fn a_touch_reads_its_point_in_the_views_own_space() {
        for (transform, press, local) in [
            (Transform::TranslateX(Length::Px(100.0)), (130.0, 25.0), (10.0, 5.0)),
            (Transform::Scale(2.0), (60.0, 60.0), (30.0, 30.0)),
        ] {
            let (mut host, _root, pressable, _log) = host_with(boxed(20.0, 20.0, 40.0, 40.0, vec![transform.clone()]));
            let seen: Rc<RefCell<Vec<(f32, f32)>>> = Rc::default();
            let s = seen.clone();
            host.backend().borrow_mut().install_touch_handler_impl(
                &pressable,
                Rc::new(move |ev: &TouchEvent| {
                    s.borrow_mut().push((ev.position.x, ev.position.y));
                    TouchResponse::CLAIMED
                }),
            );
            let ev = PointerEvent { id: PointerId::MOUSE, button: PointerButton::Primary, position: press };
            host.pointer_down(ev);
            host.pointer_up(ev);
            let seen = seen.borrow();
            assert!(!seen.is_empty(), "{transform:?}: the press reached the handler");
            assert_eq!(seen[0], local, "{transform:?}");
        }
    }
}
