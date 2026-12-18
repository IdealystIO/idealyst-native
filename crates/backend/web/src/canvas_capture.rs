//! Canvases that draw themselves again for the Robot's `dom` screenshot.
//!
//! The `dom` screenshot copies each `<canvas>`'s pixels with `toDataURL`
//! (`robot_screenshot`'s `mirror_canvas_pixels`). A WebGL or WebGPU canvas
//! created without `preserveDrawingBuffer` is cleared once its frame is
//! presented, so a read in a later task comes back blank: the GPU engine's
//! in-page host (`host-web`) drew nothing in a capture. Such a canvas
//! registers a source here: drawing a fresh frame and reading it back in the
//! same task (before the browser composites and clears it) is the one way a
//! page can read those pixels.
//!
//! A source is keyed by the canvas's [`ATTRIBUTE`], so the host shell (on
//! `web-sys`) and this crate (on `web-glue`) need not share an element type.
//! Un-gated: the shell registers whether or not the page runs the Robot.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

/// The canvas attribute naming its source; the value is the key
/// [`register`] returned.
pub const ATTRIBUTE: &str = "data-idealyst-capture";

/// Draws the canvas's current frame and returns it as a PNG `data:` URL,
/// or `None` when it can't now (the host is mid-frame, the surface is
/// lost): the screenshot then reads the canvas as it is.
pub type CanvasSource = Rc<dyn Fn() -> Option<String>>;

thread_local! {
    static SOURCES: RefCell<HashMap<u32, CanvasSource>> = RefCell::new(HashMap::new());
    static NEXT: Cell<u32> = const { Cell::new(1) };
}

/// Register `source` for a canvas; set [`ATTRIBUTE`] on the canvas to the
/// returned key. Dropping the guard removes the source.
pub fn register(source: impl Fn() -> Option<String> + 'static) -> CanvasCaptureGuard {
    let key = NEXT.with(|n| {
        let k = n.get();
        n.set(k.wrapping_add(1).max(1));
        k
    });
    SOURCES.with(|s| s.borrow_mut().insert(key, Rc::new(source)));
    CanvasCaptureGuard { key }
}

/// The registered source's PNG for a canvas whose [`ATTRIBUTE`] is
/// `attribute`; `None` when none is registered or it can't draw now. The
/// source runs with the registry released: it draws, which may run author
/// code.
pub fn capture(attribute: &str) -> Option<String> {
    let key: u32 = attribute.parse().ok()?;
    let source = SOURCES.with(|s| s.borrow().get(&key).cloned())?;
    source()
}

/// Keeps a [`register`]ed source alive; drop it with the canvas's host.
pub struct CanvasCaptureGuard {
    key: u32,
}

impl CanvasCaptureGuard {
    /// The value for the canvas's [`ATTRIBUTE`].
    pub fn key(&self) -> u32 {
        self.key
    }
}

impl Drop for CanvasCaptureGuard {
    fn drop(&mut self) {
        // `try_with`: a guard dropped during thread teardown finds the
        // registry already gone.
        let _ = SOURCES.try_with(|s| s.borrow_mut().remove(&self.key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A registered canvas answers with its source's frame until its guard
    /// drops; an unknown or malformed key answers nothing.
    #[test]
    fn a_source_answers_by_its_key_until_dropped() {
        let guard = register(|| Some("data:image/png;base64,AAAA".to_string()));
        let key = guard.key().to_string();
        assert_eq!(capture(&key).as_deref(), Some("data:image/png;base64,AAAA"));
        assert_eq!(capture("not-a-key"), None);
        drop(guard);
        assert_eq!(capture(&key), None, "dropped with its host");
    }

    /// A source that can't draw now answers `None`, so the screenshot reads
    /// the canvas as it is.
    #[test]
    fn a_source_that_cannot_draw_defers_to_the_canvas() {
        let guard = register(|| None);
        assert_eq!(capture(&guard.key().to_string()), None);
    }
}
