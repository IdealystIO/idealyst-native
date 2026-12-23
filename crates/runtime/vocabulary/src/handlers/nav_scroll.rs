//! The scroll surface a navigator moves when it changes screen.
//!
//! An app that scrolls whole pages wraps the outlet in a scroll view
//! (`scroll_view { navigator_outlet() footer }`), so one scroller is shared
//! by every screen. A navigator moving to a new screen scrolls it to the
//! top; going back (or, on web, forward) to a history entry restores the
//! offset that entry was left at, which the navigator keeps in its own
//! history record (`handlers::navigator`, "Scroll"). Both need
//! the navigator to reach a scroller its author's layout owns, so this
//! module is how the two meet:
//!
//! - `mount_scroll_view` publishes its surface on a thread-local stack for
//!   exactly the synchronous realize of its children ([`enclose`]).
//! - `mount_navigator_outlet` records the innermost surface around it
//!   ([`innermost`]); the navigator fills its own [`ScrollTarget`] from
//!   that once the layout is built, falling back to the outlet node itself
//!   (an outlet styled as its own scroll box on web).
//! - A navigator publishes its own target the same way while it realizes a
//!   screen, so a navigator nested in that screen, with no scroller of its
//!   own, scrolls the page its parent scrolls.
//! - A reactive region captures the innermost surface when it is created
//!   and re-publishes it whenever it rebuilds
//!   ([`install_region_capture`]), so a navigator mounted after data
//!   lands still finds the scroller around it.
//!
//! Each entry also says whether what realizes under it is SCROLL CONTENT:
//! laid out along a vertical scroller's unbounded axis, where a box only
//! has the height of what it holds ([`in_scroll_content`]). A vertical or
//! two-axis scroll view publishes `true`; a navigator publishes what its
//! outlet resolved to (an outlet that grows with its screen keeps its
//! screens in scroll content; a bounded one doesn't). The navigator's
//! outlet and screen defaults read it, so an outlet in a page scroller
//! grows with its screen instead of filling a height of 0
//! (`outlet_fill_rules`). This is the one ambient "where am I scrolling"
//! context: the nearest scroll ancestor and whether this is its content.
//!
//! A stack rather than world `provide`: a component's body runs when its
//! element is BUILT, before the scroll view's handler mounts, and the
//! realize walk re-enters the frame the body ran in. A provision made from
//! inside the scroll view's handler would never reach an outlet inside a
//! component under it; the synchronous stack does.
//!
//! Targets resolve LAZILY: a navigator's target is filled when its outlet
//! is captured (the layout builds before any screen), and a nested
//! navigator holds its parent's target, not what it resolved to at its own
//! mount, so a target that changes hands later still reaches the right
//! scroller.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::caps::LifecycleOps;

/// The scroller's own top edge in window coordinates, and the band at
/// its top an anchor scroll keeps clear (`scroll_padding_top`). What
/// `nav_anchor` needs on top of the offset to put an anchor at the top.
pub(crate) struct SurfaceGeometry {
    pub(crate) frame: Box<dyn Fn() -> Option<runtime_shared::primitives::portal::ViewportRect>>,
    pub(crate) padding_top: Box<dyn Fn() -> f32>,
}

/// One scroller's offset, read and written.
pub(crate) struct ScrollSurface {
    read: Box<dyn Fn() -> (f32, f32)>,
    write: Box<dyn Fn(f32, f32)>,
    /// `None` for a surface with no frame to measure (the outlet stand-in
    /// when the layout has no outlet).
    geometry: Option<SurfaceGeometry>,
    /// Bumped by every navigator write, so a deferred after-layout write
    /// from an earlier navigation never lands on top of a later one.
    generation: Cell<u64>,
}

impl ScrollSurface {
    pub(crate) fn new(read: impl Fn() -> (f32, f32) + 'static, write: impl Fn(f32, f32) + 'static) -> Self {
        Self { read: Box::new(read), write: Box::new(write), geometry: None, generation: Cell::new(0) }
    }

    /// Give the surface its frame and top padding, so an anchor inside it
    /// can be scrolled to (`nav_anchor`).
    pub(crate) fn with_geometry(mut self, geometry: SurfaceGeometry) -> Self {
        self.geometry = Some(geometry);
        self
    }

    /// The offset now.
    pub(crate) fn offset(&self) -> (f32, f32) {
        (self.read)()
    }

    /// The scroller's frame and top padding, when it has a frame.
    pub(crate) fn geometry(&self) -> Option<&SurfaceGeometry> {
        self.geometry.as_ref()
    }

    /// Move the surface to `(x, y)` and supersede any deferred navigator
    /// write still waiting for a layout pass: a scroll to an anchor that
    /// lands after a restore was queued is the newer intent.
    pub(crate) fn jump(&self, x: f32, y: f32) {
        self.generation.set(self.generation.get() + 1);
        (self.write)(x, y);
    }
}

#[derive(Clone)]
enum Link {
    Surface(Rc<ScrollSurface>),
    Via(ScrollTarget),
}

/// Where a navigator's scroll goes: a scroller, another navigator's
/// target, or (until filled) nowhere.
#[derive(Clone, Default)]
pub(crate) struct ScrollTarget(Rc<RefCell<Option<Link>>>);

/// More hops than any real nesting has; reached only by a cycle, which
/// then resolves to nothing instead of looping.
const MAX_HOPS: usize = 64;

impl ScrollTarget {
    pub(crate) fn surface(surface: ScrollSurface) -> Self {
        Self(Rc::new(RefCell::new(Some(Link::Surface(Rc::new(surface))))))
    }

    fn fill(&self, link: Link) {
        *self.0.borrow_mut() = Some(link);
    }

    pub(crate) fn resolve(&self) -> Option<Rc<ScrollSurface>> {
        let mut at = self.clone();
        for _ in 0..MAX_HOPS {
            let next = match at.0.borrow().as_ref()? {
                Link::Surface(s) => return Some(s.clone()),
                Link::Via(t) => t.clone(),
            };
            at = next;
        }
        None
    }
}

/// One published scroll context: where a navigator's scroll goes, and
/// whether what realizes under it is scroll content.
#[derive(Clone)]
pub(crate) struct Enclosing {
    target: ScrollTarget,
    content: bool,
    /// A horizontal-only scroll view: it can't bring a vertical anchor
    /// into view, so [`innermost_vertical`] looks past it.
    horizontal: bool,
}

runtime_tls::thread_local! {
    /// Innermost-last: the scrollers (and navigators) around the code
    /// realizing right now.
    static ENCLOSING: RefCell<Vec<Enclosing>> = const { RefCell::new(Vec::new()) };
}

/// Publishes a target to everything realized until it drops.
pub(crate) struct EncloseGuard(());

impl Drop for EncloseGuard {
    fn drop(&mut self) {
        let _ = ENCLOSING.try_with(|s| s.borrow_mut().pop());
    }
}

/// Publish `target` as the innermost scroll surface until the guard drops.
/// `content`: what realizes under it lays out as scroll content (see the
/// module docs).
pub(crate) fn enclose(target: ScrollTarget, content: bool) -> EncloseGuard {
    push(Enclosing { target, content, horizontal: false })
}

/// [`enclose`] for a scroll view that scrolls only sideways. It is still
/// the innermost surface for a navigator (whose writes it clamps), but an
/// anchor inside it looks past it for the scroller that moves vertically.
pub(crate) fn enclose_horizontal(target: ScrollTarget) -> EncloseGuard {
    push(Enclosing { target, content: false, horizontal: true })
}

fn push(entry: Enclosing) -> EncloseGuard {
    ENCLOSING.with(|s| s.borrow_mut().push(entry));
    EncloseGuard(())
}

/// The innermost published target, if any.
pub(crate) fn innermost() -> Option<ScrollTarget> {
    ENCLOSING.with(|s| s.borrow().last().map(|e| e.target.clone()))
}

/// The innermost published target that scrolls vertically: the scroller
/// an anchor mounting now is brought into view by (`nav_anchor`). A
/// horizontal-only scroll view in between is skipped, as a browser
/// scrolls every ancestor that can move the anchor toward the top.
pub(crate) fn innermost_vertical() -> Option<ScrollTarget> {
    ENCLOSING.with(|s| s.borrow().iter().rev().find(|e| !e.horizontal).map(|e| e.target.clone()))
}

/// Whether the code realizing now lays out as scroll content: the
/// innermost entry is a vertical scroller, or a navigator whose outlet
/// grows with its screens. A box between the scroller and the reader
/// (a fixed-height view) isn't seen; an author style on the outlet is
/// the escape hatch for that case (`outlet_fill_rules`).
pub(crate) fn in_scroll_content() -> bool {
    ENCLOSING.with(|s| s.borrow().last().is_some_and(|e| e.content))
}

/// Carry the innermost target into every later rebuild of a reactive
/// region created under it. Installed once per thread with the navigator
/// handlers (the only readers).
pub(crate) fn install_region_capture() {
    runtime_scene::install_region_context(|| {
        let captured = ENCLOSING.with(|s| s.borrow().last().cloned());
        Rc::new(move |f: &mut dyn FnMut()| {
            let _guard = captured.clone().map(push);
            f();
        })
    });
}

/// One navigator's side of it: its target, whether it may move it at all
/// (`scroll_restoration`), and a restore waiting for the layout pass.
pub(crate) struct NavScroll {
    enabled: bool,
    target: ScrollTarget,
    /// Whether this navigator's screens lay out as scroll content: its
    /// outlet took the scroll-content default. Set by [`Self::seat`].
    content: Cell<bool>,
    pending: RefCell<Option<(Rc<ScrollSurface>, u64, (f32, f32))>>,
}

impl NavScroll {
    pub(crate) fn new(enabled: bool) -> Self {
        Self { enabled, target: ScrollTarget::default(), content: Cell::new(false), pending: RefCell::new(None) }
    }

    /// Publish this navigator's target, and whether its screens are scroll
    /// content, around a screen it realizes.
    pub(crate) fn enclose_screen(&self) -> EncloseGuard {
        enclose(self.target.clone(), self.content.get())
    }

    /// Whether this navigator's screens lay out as scroll content.
    pub(crate) fn screens_are_scroll_content(&self) -> bool {
        self.content.get()
    }

    /// Fill the target once the layout is built: the scroller the outlet
    /// sat in, else the outlet node itself. `content`: the outlet took the
    /// scroll-content default.
    pub(crate) fn seat(
        &self,
        around_outlet: Option<ScrollTarget>,
        content: bool,
        outlet: impl FnOnce() -> ScrollSurface,
    ) {
        self.content.set(content);
        match around_outlet {
            Some(t) => self.target.fill(Link::Via(t)),
            None => self.target.fill(Link::Surface(Rc::new(outlet()))),
        }
    }

    /// The offset the surface is at now. `None` when this navigator leaves
    /// scroll alone or has no surface.
    pub(crate) fn offset(&self) -> Option<(f32, f32)> {
        if !self.enabled {
            return None;
        }
        self.target.resolve().map(|s| (s.read)())
    }

    /// Move the surface to `at` now. A non-zero offset is written once
    /// more after the next layout pass ([`Self::after_layout`]): until
    /// then the scroller may still have the outgoing screen's content
    /// size and clamp it.
    pub(crate) fn scroll_to(&self, at: (f32, f32)) {
        if !self.enabled {
            return;
        }
        let Some(surface) = self.target.resolve() else { return };
        let generation = surface.generation.get() + 1;
        surface.generation.set(generation);
        (surface.write)(at.0, at.1);
        let pending = (at != (0.0, 0.0)).then(|| (surface, generation, at));
        *self.pending.borrow_mut() = pending;
    }

    /// Hand a pending restore to the host's after-layout hook. Called by
    /// the driver after it scheduled the post-navigation layout pass.
    pub(crate) fn after_layout<H: LifecycleOps>(&self) {
        let Some((surface, generation, (x, y))) = self.pending.borrow_mut().take() else { return };
        H::after_next_layout_pass(Box::new(move || {
            if surface.generation.get() == generation {
                (surface.write)(x, y);
            }
        }));
    }
}
