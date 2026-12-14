//! Animated-value writes on a server-rendered node.
//!
//! `AnimatedValue::bind` delivers through the view's `ViewHandle`. On SSR
//! the value has settled before it is written (the scheduler runs no
//! frames, so `AnimatedValue::animate` lands on its target at once), and
//! this writes it inline, as the web backend's `animated.rs` does on the
//! live page: `opacity`, the independent `translate` / `scale` / `rotate`
//! properties, `z-index`, `max-height`, `background-color`, `color`.
//! Without it an overlay whose sheet starts at `opacity: 0` for its enter
//! fade stayed invisible in the rendered page.
//!
//! Gradient stop colors are not written: SSR keeps no gradient shape to
//! rebuild the `background-image` from, so a node shows its static
//! gradient.

use std::any::Any;
use std::rc::Rc;

use css::css_num;
use runtime_shared::animation::AnimProp;
use runtime_shared::ViewHandle;

use crate::{set_inline_style, NodeRef};

/// The transform components written so far, so one axis's write re-emits
/// the whole `translate` / `scale` pair.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct AnimatedState {
    translate_x: Option<f32>,
    translate_y: Option<f32>,
    scale_x: Option<f32>,
    scale_y: Option<f32>,
}

/// The `ViewHandle` an SSR view hands its `Ref`.
pub(crate) fn view_handle(node: &NodeRef) -> ViewHandle {
    ViewHandle::new(Rc::new(node.clone()), &SsrViewOps)
}

struct SsrViewOps;

impl runtime_shared::handles::ViewOps for SsrViewOps {
    fn set_animated_f32(&self, node: &dyn Any, prop: AnimProp, value: f32) {
        if let Some(node) = node.downcast_ref::<NodeRef>() {
            set_f32(node, prop, value);
        }
    }

    fn set_animated_color(&self, node: &dyn Any, prop: AnimProp, value: [f32; 4]) {
        if let Some(node) = node.downcast_ref::<NodeRef>() {
            set_color(node, prop, value);
        }
    }
}

fn set_f32(node: &NodeRef, prop: AnimProp, value: f32) {
    let v = css_num(value);
    match prop {
        AnimProp::Opacity => set_inline_style(node, "opacity", &v.to_string()),
        AnimProp::TranslateX | AnimProp::TranslateY => {
            let state = {
                let mut n = node.borrow_mut();
                if prop == AnimProp::TranslateX {
                    n.anim.translate_x = Some(value);
                } else {
                    n.anim.translate_y = Some(value);
                }
                n.anim
            };
            let tx = css_num(state.translate_x.unwrap_or(0.0));
            let ty = css_num(state.translate_y.unwrap_or(0.0));
            set_inline_style(node, "translate", &format!("{tx}px {ty}px"));
        }
        AnimProp::Scale | AnimProp::ScaleX | AnimProp::ScaleY => {
            let state = {
                let mut n = node.borrow_mut();
                if prop != AnimProp::ScaleY {
                    n.anim.scale_x = Some(value);
                }
                if prop != AnimProp::ScaleX {
                    n.anim.scale_y = Some(value);
                }
                n.anim
            };
            let sx = css_num(state.scale_x.unwrap_or(1.0));
            let sy = css_num(state.scale_y.unwrap_or(1.0));
            set_inline_style(node, "scale", &format!("{sx} {sy}"));
        }
        AnimProp::RotateZ => set_inline_style(node, "rotate", &format!("{v}deg")),
        // CSS `z-index` is an integer.
        AnimProp::ZIndex => set_inline_style(node, "z-index", &(value.round() as i32).to_string()),
        AnimProp::MaxHeight => set_inline_style(node, "max-height", &format!("{v}px")),
        AnimProp::BackgroundColor | AnimProp::ForegroundColor | AnimProp::GradientStopColor(_) => {}
    }
}

fn set_color(node: &NodeRef, prop: AnimProp, value: [f32; 4]) {
    match prop {
        AnimProp::BackgroundColor => set_inline_style(node, "background-color", &css::rgba_css(value)),
        AnimProp::ForegroundColor => set_inline_style(node, "color", &css::rgba_css(value)),
        _ => {}
    }
}
