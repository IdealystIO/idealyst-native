//! Native views over the GPU surface: a platform view (a web view, a
//! map) that an SDK places above the pixels the render backend draws,
//! at a node's frame.
//!
//! Three parties, none of which imports another:
//!
//! - **The SDK** registers a [`NativeViewFactory`] for its payload type
//!   ([`register_native_view`]). Its scene handler mounts the payload
//!   through the backend's `ExternalOps::create_external`, as it does on
//!   any host it has no leg for.
//! - **The host** (the window shell) says what to attach views under
//!   ([`set_native_parent`]) and how many window points one logical px
//!   is ([`set_native_scale`]).
//! - **The render backend**, given a payload whose type has a factory
//!   while a parent is set, builds the view through it and, after each
//!   frame, hands it its placement: where it is, what of it shows, and
//!   what the backend painted over it (a later sibling, an overlay, a
//!   menu), or `None` when it is not on screen (scrolled out, under a
//!   branch that hid it). A platform view always sits above the GPU
//!   surface, so a view either cuts those parts out of itself
//!   ([`NativeView::place_covered`]) or hides while it is covered,
//!   rather than cover a panel, a menu or a dialog.
//!
//! A host that sets no parent keeps every payload on the backend's
//! placeholder.

use std::any::{Any, TypeId};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::rc::Rc;

/// What a host's native views attach under. A factory matches the
/// variants of the platforms it supports and keeps the placeholder
/// view for any other (new hosts add variants).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NativeParent {
    /// The `NSView` the GPU surface is drawn in, on macOS.
    AppKit {
        /// The view, alive while the window is open.
        ns_view: NonNull<c_void>,
    },
    /// The `UIView` the GPU surface is drawn in, on iOS. Views added to
    /// it sit above the surface and take the touches that land on them.
    UiKit {
        /// The view, alive while the app is running.
        ui_view: NonNull<c_void>,
    },
    /// The `android.view.ViewGroup` holding the GPU `SurfaceView`, on
    /// Android: a `FrameLayout`, so a child is placed by its layout
    /// params' margins, and draws above the surface (a `SurfaceView`
    /// draws behind its window).
    Android {
        /// A JNI global reference (`jobject`) to the group, alive while
        /// the app is attached. Use it on the main thread only.
        view_group: NonNull<c_void>,
    },
    /// The window the GPU surface is drawn in, on Windows: views are
    /// child windows of it (`WS_CHILD`), placed in its client area's
    /// physical pixels and drawn above the surface.
    Win32 {
        /// The `HWND`, alive while the window is open.
        hwnd: NonNull<c_void>,
    },
    /// The `<canvas>` the GPU surface is drawn in, in a browser: views
    /// are elements laid over it, placed in CSS px from its top left.
    /// The canvas carries `data-native-parent="<id>"`, which is how a
    /// view finds it (a canvas is a JS object, not a pointer). A page can
    /// show the canvas at any CSS size, so a view scales by the canvas's
    /// CSS size over `logical_size` when it places itself (not
    /// [`native_scale`], which is one per thread).
    WebCanvas {
        /// The canvas's `data-native-parent` id, unique in the page.
        id: u32,
        /// The size, in logical px, the app is laid out at in the canvas.
        logical_size: (u32, u32),
    },
}

/// A rectangle in the window's logical px, origin at the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeRect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl NativeRect {
    /// The rectangle `(x, y, w, h)`.
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    /// The part both rectangles cover, `None` when they do not overlap.
    pub fn intersect(self, other: NativeRect) -> Option<NativeRect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = (self.x + self.width).min(other.x + other.width);
        let y1 = (self.y + self.height).min(other.y + other.height);
        (x1 > x0 && y1 > y0).then(|| NativeRect::new(x0, y0, x1 - x0, y1 - y0))
    }

    /// What is left of this rectangle once every one of `holes` is cut
    /// out of it, as disjoint rectangles: empty when the holes cover it
    /// all, `[self]` when none touches it.
    pub fn subtract(self, holes: &[NativeRect]) -> Vec<NativeRect> {
        let mut pieces = vec![self];
        for hole in holes {
            let mut next = Vec::with_capacity(pieces.len() + 3);
            for piece in pieces {
                let Some(cut) = piece.intersect(*hole) else {
                    next.push(piece);
                    continue;
                };
                // The bands above and below the cut span the piece's
                // width; those left and right of it, the cut's height.
                let (px1, py1) = (piece.x + piece.width, piece.y + piece.height);
                let (cx1, cy1) = (cut.x + cut.width, cut.y + cut.height);
                let bands = [
                    NativeRect::new(piece.x, piece.y, piece.width, cut.y - piece.y),
                    NativeRect::new(piece.x, cy1, piece.width, py1 - cy1),
                    NativeRect::new(piece.x, cut.y, cut.x - piece.x, cut.height),
                    NativeRect::new(cx1, cut.y, px1 - cx1, cut.height),
                ];
                next.extend(bands.into_iter().filter(|b| b.width > 0.0 && b.height > 0.0));
            }
            pieces = next;
        }
        pieces
    }
}

/// Where a native view stands for one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativePlacement {
    /// The node's whole frame.
    pub frame: NativeRect,
    /// The part of `frame` that shows: the frame cut to every
    /// scrolling or clipping ancestor. Never empty.
    pub visible: NativeRect,
}

/// A platform view a render backend places each frame.
pub trait NativeView {
    /// Where the view stands now, or `None` to hide it. Called after
    /// every frame the backend draws, so an implementation compares
    /// with what it last applied before touching the platform view.
    fn place(&self, at: Option<NativePlacement>);
    /// Where the view stands now and which parts of `at.visible` the
    /// backend painted over this frame (a panel, an image, a menu drawn
    /// above it), each inside `at.visible`. The backend calls this
    /// rather than [`place`](Self::place). A platform view always sits
    /// above the GPU surface, so a view that can cut itself (a mask
    /// made of [`NativeRect::subtract`]'s pieces) overrides this to let
    /// what is drawn above it show through. The default hides the view
    /// while anything covers it.
    fn place_covered(&self, at: Option<NativePlacement>, covered: &[NativeRect]) {
        self.place(if covered.is_empty() { at } else { None });
    }
    /// The node is gone: detach and drop the platform view.
    fn release(&self);
}

/// What a factory builds a view with.
pub struct NativeViewCx {
    /// What to attach the view under.
    pub parent: NativeParent,
    /// Commit state an author callback wrote. Platform callbacks (a
    /// page finished loading) run outside the framework's dispatch, so
    /// the view calls this after each author callback it runs.
    pub flush: Rc<dyn Fn()>,
}

/// Builds the native view for one mounted payload (the `Rc` the SDK
/// passed to `create_external`).
pub type NativeViewFactory = Rc<dyn Fn(&Rc<dyn Any>, &NativeViewCx) -> Rc<dyn NativeView>>;

runtime_tls::thread_local! {
    static FACTORIES: RefCell<HashMap<TypeId, NativeViewFactory>> = RefCell::new(HashMap::new());
    static PARENT: Cell<Option<NativeParent>> = const { Cell::new(None) };
    static SCALE: Cell<(f32, f32)> = const { Cell::new((1.0, 1.0)) };
}

/// Register the factory for payloads of `type_id`. A later call for the
/// same type replaces the earlier one.
pub fn register_native_view(type_id: TypeId, factory: NativeViewFactory) {
    FACTORIES.with(|f| f.borrow_mut().insert(type_id, factory));
}

/// The factory registered for `type_id`, if any.
pub fn native_view_factory(type_id: TypeId) -> Option<NativeViewFactory> {
    FACTORIES.with(|f| f.borrow().get(&type_id).cloned())
}

/// Set (or, with `None`, clear) what native views attach under. A host
/// sets it once its window exists, before it mounts the app. A render
/// backend made while a parent is set keeps that one for its views, so
/// hosts sharing a thread (embedded apps over several canvases) each set
/// theirs before making their backend.
pub fn set_native_parent(parent: Option<NativeParent>) {
    PARENT.with(|p| p.set(parent));
}

/// What native views attach under, if the host set it.
pub fn native_parent() -> Option<NativeParent> {
    PARENT.with(|p| p.get())
}

/// Set how many window points one logical px spans, per axis: not 1
/// where a host draws a fixed device size scaled into its window.
pub fn set_native_scale(points_per_px: (f32, f32)) {
    SCALE.with(|s| s.set(points_per_px));
}

/// How many window points one logical px spans, per axis.
pub fn native_scale() -> (f32, f32) {
    SCALE.with(|s| s.get())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_intersect_or_not() {
        let a = NativeRect::new(0.0, 0.0, 100.0, 100.0);
        assert_eq!(a.intersect(NativeRect::new(50.0, 60.0, 100.0, 100.0)), Some(NativeRect::new(50.0, 60.0, 50.0, 40.0)));
        assert_eq!(a.intersect(NativeRect::new(100.0, 0.0, 10.0, 10.0)), None, "touching edges do not overlap");
    }

    fn area(pieces: &[NativeRect]) -> f32 {
        pieces.iter().map(|p| p.width * p.height).sum()
    }

    #[test]
    fn subtracting_leaves_disjoint_pieces_around_the_holes() {
        let page = NativeRect::new(0.0, 0.0, 400.0, 300.0);
        assert_eq!(page.subtract(&[]), vec![page]);
        assert_eq!(page.subtract(&[NativeRect::new(500.0, 0.0, 10.0, 10.0)]), vec![page], "a hole elsewhere cuts nothing");
        assert!(page.subtract(&[NativeRect::new(-10.0, -10.0, 500.0, 500.0)]).is_empty(), "covered whole");
        // A panel inset from the right, top and bottom edges.
        let panel = NativeRect::new(48.0, 12.0, 340.0, 276.0);
        let pieces = page.subtract(&[panel]);
        assert_eq!(area(&pieces), 400.0 * 300.0 - 340.0 * 276.0);
        for (i, p) in pieces.iter().enumerate() {
            assert!(p.intersect(panel).is_none(), "piece {p:?} overlaps the hole");
            for q in &pieces[i + 1..] {
                assert!(p.intersect(*q).is_none(), "pieces {p:?} and {q:?} overlap");
            }
        }
        // Overlapping holes are not cut twice.
        let two = page.subtract(&[NativeRect::new(0.0, 0.0, 100.0, 100.0), NativeRect::new(50.0, 50.0, 100.0, 100.0)]);
        assert_eq!(area(&two), 400.0 * 300.0 - (100.0 * 100.0 * 2.0 - 50.0 * 50.0));
    }

    #[test]
    fn a_factory_is_found_by_its_payload_type() {
        struct Payload;
        struct Nothing;
        impl NativeView for Nothing {
            fn place(&self, _at: Option<NativePlacement>) {}
            fn release(&self) {}
        }
        assert!(native_view_factory(TypeId::of::<Payload>()).is_none());
        register_native_view(TypeId::of::<Payload>(), Rc::new(|_, _| Rc::new(Nothing)));
        assert!(native_view_factory(TypeId::of::<Payload>()).is_some());
        assert!(native_view_factory(TypeId::of::<Nothing>()).is_none());
    }
}
