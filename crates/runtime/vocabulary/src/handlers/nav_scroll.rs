//! The scroll surface a navigator moves when it changes screen.
//!
//! An app that scrolls whole pages wraps the outlet in a scroll view
//! (`scroll_view { navigator_outlet() footer }`), so one scroller is shared
//! by every screen. A navigator moving to a new screen scrolls it to the
//! top; going back restores the offset the screen was left at. Both need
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

/// One scroller's offset, read and written.
pub(crate) struct ScrollSurface {
    read: Box<dyn Fn() -> (f32, f32)>,
    write: Box<dyn Fn(f32, f32)>,
    /// Bumped by every navigator write, so a deferred after-layout write
    /// from an earlier navigation never lands on top of a later one.
    generation: Cell<u64>,
}

impl ScrollSurface {
    pub(crate) fn new(read: impl Fn() -> (f32, f32) + 'static, write: impl Fn(f32, f32) + 'static) -> Self {
        Self { read: Box::new(read), write: Box::new(write), generation: Cell::new(0) }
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

    fn resolve(&self) -> Option<Rc<ScrollSurface>> {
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

runtime_tls::thread_local! {
    /// Innermost-last: the scrollers (and navigators) around the code
    /// realizing right now.
    static ENCLOSING: RefCell<Vec<ScrollTarget>> = const { RefCell::new(Vec::new()) };
}

/// Publishes a target to everything realized until it drops.
pub(crate) struct EncloseGuard(());

impl Drop for EncloseGuard {
    fn drop(&mut self) {
        let _ = ENCLOSING.try_with(|s| s.borrow_mut().pop());
    }
}

/// Publish `target` as the innermost scroll surface until the guard drops.
pub(crate) fn enclose(target: ScrollTarget) -> EncloseGuard {
    ENCLOSING.with(|s| s.borrow_mut().push(target));
    EncloseGuard(())
}

/// The innermost published target, if any.
pub(crate) fn innermost() -> Option<ScrollTarget> {
    ENCLOSING.with(|s| s.borrow().last().cloned())
}

/// Carry the innermost target into every later rebuild of a reactive
/// region created under it. Installed once per thread with the navigator
/// handlers (the only readers).
pub(crate) fn install_region_capture() {
    runtime_scene::install_region_context(|| {
        let captured = innermost();
        Rc::new(move |f: &mut dyn FnMut()| {
            let _guard = captured.clone().map(enclose);
            f();
        })
    });
}

/// One navigator's side of it: its target, whether it may move it at all
/// (`scroll_restoration`), and a restore waiting for the layout pass.
pub(crate) struct NavScroll {
    enabled: bool,
    target: ScrollTarget,
    pending: RefCell<Option<(Rc<ScrollSurface>, u64, (f32, f32))>>,
}

impl NavScroll {
    pub(crate) fn new(enabled: bool) -> Self {
        Self { enabled, target: ScrollTarget::default(), pending: RefCell::new(None) }
    }

    /// This navigator's target, published around each screen it realizes.
    pub(crate) fn target(&self) -> ScrollTarget {
        self.target.clone()
    }

    /// Fill the target once the layout is built: the scroller the outlet
    /// sat in, else the outlet node itself.
    pub(crate) fn seat(&self, around_outlet: Option<ScrollTarget>, outlet: impl FnOnce() -> ScrollSurface) {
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
