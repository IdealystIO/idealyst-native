//! Static `*Ops` impls for the wgpu backend's primitive handles.
//!
//! Each Ops trait is implemented by a zero-sized type with a
//! `'static` instance the backend references from `make_*_handle`.
//! The methods receive a type-erased `&dyn Any` (the cloned
//! [`WgpuNode`]) which we downcast back to fetch the Taffy frame
//! through the globally-installed backend.
//!
//! Without these, framework helpers like `view_ref.frame()` and
//! `view_ref.absolute_frame()` (used by the welcome example's
//! raf-driver to read viewport dims) silently return `None`. The
//! defaults in `runtime_shared::handles` are no-op stubs.

use std::any::Any;

use runtime_shared::primitives::portal::ViewportRect;
use runtime_shared::{TextOps, ViewOps};

use crate::node::WgpuNode;

/// Look up the Taffy frame for `node` through the globally-installed
/// backend (see [`crate::backend_impl::install_global_self`]). Returns
/// `None` if no backend is installed, the install has been dropped, or
/// the backend is currently borrowed (e.g. mid-`apply_style`).
fn frame_of(node: &dyn Any) -> Option<ViewportRect> {
    let n = node.downcast_ref::<WgpuNode>()?;
    let weak = crate::backend_impl::global_self()?;
    let rc = weak.upgrade()?;
    let backend = rc.try_borrow().ok()?;
    backend.frame_impl(n)
}

/// Like [`frame_of`] but returns the absolute (viewport-relative)
/// rect. Walks the wgpu node tree on every call — cheap because the
/// tree is small and the walk is read-only.
fn absolute_frame_of(node: &dyn Any) -> Option<ViewportRect> {
    let n = node.downcast_ref::<WgpuNode>()?;
    let weak = crate::backend_impl::global_self()?;
    let rc = weak.upgrade()?;
    let backend = rc.try_borrow().ok()?;
    backend.absolute_frame_impl(n)
}

pub(crate) struct WgpuViewOps;
pub(crate) static WGPU_VIEW_OPS: WgpuViewOps = WgpuViewOps;

impl ViewOps for WgpuViewOps {
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        absolute_frame_of(node).unwrap_or_default()
    }
    fn frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        frame_of(node)
    }
    fn absolute_frame(&self, node: &dyn Any) -> Option<ViewportRect> {
        absolute_frame_of(node)
    }
    // Without these the trait's default no-op runs, so every
    // `AnimatedValue::bind` write silently drops on the floor —
    // the welcome example's planets/vignette/glare all stay at
    // their stylesheet (opacity 0) values forever.
    fn set_animated_f32(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        value: f32,
    ) {
        if let Some(n) = node.downcast_ref::<WgpuNode>() {
            crate::backend_impl::set_animated_f32(n, prop, value);
        }
    }
    fn set_animated_color(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        if let Some(n) = node.downcast_ref::<WgpuNode>() {
            crate::backend_impl::set_animated_color(n, prop, value);
        }
    }
    /// The host steps the loop, booking only the frames it needs (see
    /// `crate::keyframes`).
    fn install_keyframe_animation(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        keyframes: &[(f32, f32)],
        duration_ms: u32,
        repeat_forever: bool,
        autoreverse: bool,
    ) -> bool {
        node.downcast_ref::<WgpuNode>().is_some_and(|n| {
            crate::backend_impl::install_keyframe_animation(n, prop, keyframes, duration_ms, repeat_forever, autoreverse)
        })
    }
}

pub(crate) struct WgpuTextOps;
pub(crate) static WGPU_TEXT_OPS: WgpuTextOps = WgpuTextOps;

impl TextOps for WgpuTextOps {
    fn set_animated_color(
        &self,
        node: &dyn Any,
        prop: runtime_shared::animation::AnimProp,
        value: [f32; 4],
    ) {
        if let Some(n) = node.downcast_ref::<WgpuNode>() {
            crate::backend_impl::set_animated_color(n, prop, value);
        }
    }
}

/// A text input's imperative handle. Focus lives on the backend
/// (`WgpuBackend::focused_input`), so `focus` / `blur` take effect at
/// once; the host reconciles the keyboard for it on its next frame. A
/// GPU node is reachable as soon as it exists, so the attach-safe
/// contract needs no pending state here.
pub(crate) struct WgpuTextInputOps;

pub(crate) static WGPU_TEXT_INPUT_OPS: WgpuTextInputOps = WgpuTextInputOps;

fn with_backend(f: impl FnOnce(&mut crate::backend_impl::WgpuBackend)) {
    let Some(rc) = crate::backend_impl::global_self().and_then(|w| w.upgrade()) else { return };
    let Ok(mut b) = rc.try_borrow_mut() else { return };
    f(&mut b);
}

impl runtime_shared::primitives::text_input::TextInputOps for WgpuTextInputOps {
    fn focus(&self, node: &dyn Any) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        if n.borrow().disabled {
            return;
        }
        with_backend(|b| b.focused_input = Some(n.clone()));
        crate::scheduler::request_redraw();
    }

    fn blur(&self, node: &dyn Any) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        with_backend(|b| {
            if b.focused_input.as_ref().is_some_and(|f| std::rc::Rc::ptr_eq(f, n)) {
                b.focused_input = None;
            }
        });
        crate::scheduler::request_redraw();
    }

    /// The field has no selection: its caret is always at the end.
    fn select_all(&self, _node: &dyn Any) {}

    /// Appends at the caret (always the end) and fires `on_change`, as a
    /// typed key does.
    fn insert_text(&self, node: &dyn Any, text: &str) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        let edit = match &n.borrow().kind {
            crate::node::NodeKind::TextInput { value, on_change, .. }
            | crate::node::NodeKind::TextArea { value, on_change, .. } => {
                Some((format!("{value}{text}"), on_change.clone()))
            }
            _ => None,
        };
        if let Some((value, on_change)) = edit {
            // The field keeps the edit, as a typed key's does (`Host::key`).
            with_backend(|b| b.store_text_edit(n, &value));
            on_change(value);
        }
    }
}
