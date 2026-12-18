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
    /// A focusable view takes the backend's focus slot at once: a GPU node
    /// is reachable as soon as it exists, so attach-safety needs nothing
    /// pending (as for a text field's `focus`).
    fn focus(&self, node: &dyn Any) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        if !n.borrow().focusable || n.borrow().disabled {
            return;
        }
        if let Some(rc) = crate::backend_impl::global_self().and_then(|w| w.upgrade()) {
            crate::backend_impl::move_focus(&rc, Some(n.clone()));
        }
    }
    fn blur(&self, node: &dyn Any) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        let Some(rc) = crate::backend_impl::global_self().and_then(|w| w.upgrade()) else { return };
        let focused = rc.try_borrow().is_ok_and(|b| b.focused_input.as_ref().is_some_and(|f| std::rc::Rc::ptr_eq(f, n)));
        if focused {
            crate::backend_impl::move_focus(&rc, None);
        }
    }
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
    /// Reported after each frame's layout when the view's size changed
    /// (`crate::layout_subs`).
    fn subscribe_layout(&self, node: &dyn Any, callback: Box<dyn Fn(f32, f32)>) -> runtime_shared::LayoutSubscription {
        match node.downcast_ref::<WgpuNode>() {
            Some(n) => crate::layout_subs::subscribe(n, callback),
            None => runtime_shared::LayoutSubscription::noop(),
        }
    }
}

/// The press closure a `pressable` or `button` node runs when activated.
fn press_action(node: &dyn Any) -> Option<std::rc::Rc<dyn Fn()>> {
    let n = node.downcast_ref::<WgpuNode>()?;
    match &n.borrow().kind {
        crate::node::NodeKind::Pressable { on_click, .. } | crate::node::NodeKind::Button { on_click, .. } => {
            Some(on_click.clone())
        }
        _ => None,
    }
}

/// A pressable's handle. Its `rect` is what an `anchored_overlay` targeting
/// it is placed against (idea-ui's `IconButton(bind_to)`, a `SubMenu` row):
/// left at the trait's zero rect, every such menu opened at the window's top
/// left.
pub(crate) struct WgpuPressableOps;
pub(crate) static WGPU_PRESSABLE_OPS: WgpuPressableOps = WgpuPressableOps;

impl runtime_shared::PressableOps for WgpuPressableOps {
    /// One press, in either `PressActivation` mode, like web's
    /// `HTMLElement.click()`. The closure is cloned out first: it may
    /// rebuild the tree that holds this node.
    fn click(&self, node: &dyn Any) {
        if let Some(fire) = press_action(node) {
            fire();
        }
    }
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        absolute_frame_of(node).unwrap_or_default()
    }
}

/// A button's handle: the same anchor rect and press as a pressable's.
pub(crate) struct WgpuButtonOps;
pub(crate) static WGPU_BUTTON_OPS: WgpuButtonOps = WgpuButtonOps;

impl runtime_shared::ButtonOps for WgpuButtonOps {
    fn click(&self, node: &dyn Any) {
        if let Some(fire) = press_action(node) {
            fire();
        }
    }
    fn rect(&self, node: &dyn Any) -> ViewportRect {
        absolute_frame_of(node).unwrap_or_default()
    }
}

/// An icon's handle: the stroke reveal, on the same per-node progress and
/// tween the icon's `stroke_progress` / `animate_stroke` props drive.
pub(crate) struct WgpuIconOps;
pub(crate) static WGPU_ICON_OPS: WgpuIconOps = WgpuIconOps;

impl runtime_shared::primitives::icon::IconOps for WgpuIconOps {
    fn animate_stroke(&self, node: &dyn Any, from: f32, to: f32, duration_ms: u32, easing: runtime_shared::Easing) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        with_backend(|b| b.animate_icon_stroke_impl(n, from, to, duration_ms, easing, false, false));
    }

    fn set_stroke_progress(&self, node: &dyn Any, progress: f32) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        with_backend(|b| b.update_icon_stroke_impl(n, progress));
    }
}

/// A link's handle: `activate` runs the link's navigation, as a press on it
/// does. The closure is cloned out first: navigating may release the link.
pub(crate) struct WgpuLinkOps;
pub(crate) static WGPU_LINK_OPS: WgpuLinkOps = WgpuLinkOps;

impl runtime_shared::primitives::link::LinkOps for WgpuLinkOps {
    fn activate(&self, node: &dyn Any) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        let fire = match &n.borrow().kind {
            crate::node::NodeKind::Link { on_activate } => Some(on_activate.clone()),
            _ => None,
        };
        if let Some(fire) = fire {
            fire();
        }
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

/// A text field's imperative handle, for a text input and a text area
/// alike. Focus lives on the backend (`WgpuBackend::focused_input`), so
/// `focus` / `blur` take effect at once; the host reconciles the keyboard
/// for it on its next frame. A GPU node is reachable as soon as it exists,
/// so the attach-safe contract needs no pending state here.
pub(crate) struct WgpuTextFieldOps;

pub(crate) static WGPU_TEXT_FIELD_OPS: WgpuTextFieldOps = WgpuTextFieldOps;

/// Run `f` on the backend, then report any text-area selection it moved
/// (with the backend released: the listeners read it back).
fn with_backend(f: impl FnOnce(&mut crate::backend_impl::WgpuBackend)) {
    let Some(rc) = crate::backend_impl::global_self().and_then(|w| w.upgrade()) else { return };
    {
        let Ok(mut b) = rc.try_borrow_mut() else { return };
        f(&mut b);
    }
    crate::backend_impl::report_selection_changes(&rc);
}

fn focus_field(node: &dyn Any) {
    let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
    if n.borrow().disabled {
        return;
    }
    if let Some(rc) = crate::backend_impl::global_self().and_then(|w| w.upgrade()) {
        crate::backend_impl::request_focus(&rc, n.clone());
    }
}

fn blur_field(node: &dyn Any) {
    let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
    let Some(rc) = crate::backend_impl::global_self().and_then(|w| w.upgrade()) else { return };
    if let Ok(mut b) = rc.try_borrow_mut() {
        crate::backend_impl::cancel_pending_focus(&mut b, n);
    }
    let focused = rc.try_borrow().is_ok_and(|b| b.focused_input.as_ref().is_some_and(|f| std::rc::Rc::ptr_eq(f, n)));
    // A programmatic blur is a dismiss: the field's `on_blur` may keep it.
    if focused {
        crate::backend_impl::dismiss_focus(&rc);
    }
}

fn select_all_field(node: &dyn Any) {
    let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
    with_backend(|b| b.update_selection(n, |value, edit| edit.select(0..value.len())));
}

/// Replaces the selection (or inserts at the caret) and fires `on_change`,
/// as typing does.
fn insert_into_field(node: &dyn Any, text: &str) {
    let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
    let mut changed = None;
    with_backend(|b| {
        changed = b.apply_edit(n, crate::text_edit::Command::Insert(text.to_string())).changed;
    });
    // Reported with the backend released: a controlled field's
    // `on_change` pushes the value straight back.
    if let Some((value, on_change)) = changed {
        on_change(value);
    }
}

impl runtime_shared::primitives::text_input::TextInputOps for WgpuTextFieldOps {
    fn focus(&self, node: &dyn Any) {
        focus_field(node)
    }

    fn blur(&self, node: &dyn Any) {
        blur_field(node)
    }

    fn select_all(&self, node: &dyn Any) {
        select_all_field(node)
    }

    fn insert_text(&self, node: &dyn Any, text: &str) {
        insert_into_field(node, text)
    }
}

impl runtime_shared::primitives::text_area::TextAreaOps for WgpuTextFieldOps {
    fn focus(&self, node: &dyn Any) {
        focus_field(node)
    }

    fn blur(&self, node: &dyn Any) {
        blur_field(node)
    }

    fn select_all(&self, node: &dyn Any) {
        select_all_field(node)
    }

    fn insert_text(&self, node: &dyn Any, text: &str) {
        insert_into_field(node, text)
    }

    fn value(&self, node: &dyn Any) -> String {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return String::new() };
        match &n.borrow().kind {
            crate::node::NodeKind::TextArea { value, .. } => value.clone(),
            _ => String::new(),
        }
    }

    fn selection_utf16(&self, node: &dyn Any) -> Option<(usize, usize)> {
        let n = node.downcast_ref::<WgpuNode>()?;
        match &n.borrow().kind {
            crate::node::NodeKind::TextArea { value, edit, .. } => {
                let range = edit.selection();
                Some((
                    crate::text_edit::utf16_offset(value, range.start),
                    crate::text_edit::utf16_offset(value, range.end),
                ))
            }
            _ => None,
        }
    }

    /// Moves the selection without focusing the field, as on every other
    /// backend.
    fn set_selection_utf16(&self, node: &dyn Any, start: usize, end: usize) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        with_backend(|b| {
            b.update_selection(n, |value, edit| {
                let (s, e) = (
                    runtime_shared::primitives::text_area::utf16_to_byte(value, start),
                    runtime_shared::primitives::text_area::utf16_to_byte(value, end),
                );
                edit.select(s..e);
            })
        });
    }

    /// Where the renderer last drew the caret: `None` before the field's
    /// first frame.
    fn caret_rect(&self, node: &dyn Any) -> Option<ViewportRect> {
        let n = node.downcast_ref::<WgpuNode>()?;
        let rc = crate::backend_impl::global_self()?.upgrade()?;
        let backend = rc.try_borrow().ok()?;
        backend.field_caret_rect(n)
    }
}

/// A plain `scroll_view`'s imperative handle (`scroll_ref.scroll_to`, the
/// Robot's `set_scroll`). The offset is clamped to the scroller's range as
/// a wheel's is, on the axes it scrolls; `on_scroll` hears the move.
pub(crate) struct WgpuScrollViewOps;

pub(crate) static WGPU_SCROLL_VIEW_OPS: WgpuScrollViewOps = WgpuScrollViewOps;

impl runtime_shared::primitives::scroll_view::ScrollViewOps for WgpuScrollViewOps {
    fn scroll_to(&self, node: &dyn Any, x: f32, y: f32) {
        let Some(n) = node.downcast_ref::<WgpuNode>() else { return };
        let Some(rc) = crate::backend_impl::global_self().and_then(|w| w.upgrade()) else { return };
        {
            let Ok(backend) = rc.try_borrow() else { return };
            // A zero range would still dispatch on_scroll on a released handle.
            if backend.layout.is_dropped(n.borrow().layout) {
                return;
            }
            place_scroll(&backend, n, x, y);
        }
        // Reported with the backend released: `on_scroll` is author code.
        crate::node::fire_on_scroll(n);
        crate::scheduler::request_redraw();
    }
}

/// Move scroll view `n` to `(x, y)`, each offset clamped to
/// `[0, content - viewport]` as a wheel's is, on the axes it scrolls (the
/// other axis keeps its offset). `true` when an offset changed. Fires
/// nothing: the caller reports the move to `on_scroll` once no borrow is
/// held, since `on_scroll` is author code. A no-op off a scroll view.
pub(crate) fn place_scroll(backend: &crate::backend_impl::WgpuBackend, n: &WgpuNode, x: f32, y: f32) -> bool {
    let (max_x, max_y) = scroll_range(backend, n);
    let mut data = n.borrow_mut();
    let crate::node::NodeKind::ScrollView { axis, offset_x, offset_y, .. } = &mut data.kind else { return false };
    let (old_x, old_y) = (*offset_x, *offset_y);
    if axis.scrolls_x() {
        *offset_x = x.clamp(0.0, max_x);
    }
    if axis.scrolls_y() {
        *offset_y = y.clamp(0.0, max_y);
    }
    *offset_x != old_x || *offset_y != old_y
}

/// The largest offset scroll view `n` can take on each axis: its content
/// extent less its frame, from the last layout: the range a wheel scrolls
/// in. The handle, `set_node_scroll` and the Robot's `scroll_port` read it.
pub(crate) fn scroll_range(backend: &crate::backend_impl::WgpuBackend, n: &WgpuNode) -> (f32, f32) {
    let frame = backend.layout.frame_of(n.borrow().layout);
    let extent = crate::host::scrollview_content_extent(backend, n);
    ((extent.0 - frame.width).max(0.0), (extent.1 - frame.height).max(0.0))
}
