//! Live setters: a prop that changes after mount is written into the node's
//! existing view, never by rebuilding the element. The vocabulary calls these
//! only for live (`Value::Dyn`) props; `newcore.rs` forwards here.
//!
//! Two have nothing to write, matching what creation does:
//! `create_button_impl` draws no icons and a link has no new tab. Those are
//! empty overrides in `newcore.rs`, since the trait defaults panic.
//!
//! List layout and overlay changes live with their primitives
//! (`primitives::virtualizer`, `primitives::overlay`).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use jni::objects::{GlobalRef, JObject, JValue};
use runtime_shared::{Color, PressActivation, StyleRules, Tokenized};

use crate::imp::{primitives, scheduler, soft_keyboard, with_env, AndroidBackend};
use crate::scroll_end_policy::EndWatch;
use crate::slider_policy::SliderRange;

/// What a node needs kept so a later prop change can reach it, keyed like
/// `view_to_layout` and cleared by `forget_view_key`.
#[derive(Default)]
pub(crate) struct LiveState {
    /// The end-reached watcher of each observed scroller.
    pub(crate) scroll_ends: HashMap<usize, Rc<RefCell<EndWatch>>>,
    /// Each slider's range, shared with its change listener.
    pub(crate) sliders: HashMap<usize, Rc<Cell<SliderRange>>>,
    /// The author style last applied to each portal's overlay, layered over a
    /// new placement.
    pub(crate) portal_styles: HashMap<usize, Rc<StyleRules>>,
    /// The `color` each spinner's own style sets, painted again when its
    /// `color` prop goes back to none.
    pub(crate) spinner_sheet_colors: HashMap<usize, Color>,
}

impl LiveState {
    pub(crate) fn forget(&mut self, key: usize) {
        self.scroll_ends.remove(&key);
        self.sliders.remove(&key);
        self.portal_styles.remove(&key);
        self.spinner_sheet_colors.remove(&key);
    }
}

/// `view.<method>(Z)V`, logging nothing: a missing method leaves the pending
/// exception cleared.
fn call_bool(node: &GlobalRef, method: &str, value: bool) {
    with_env(|env| {
        let _ = env.call_method(node.as_obj(), method, "(Z)V", &[JValue::Bool(value as u8)]);
        let _ = env.exception_clear();
    });
}

impl AndroidBackend {
    /// `mark_preserves_focus`'s live form; the mark is read back by
    /// `RustKeyboardDismiss`.
    pub(crate) fn set_preserves_focus_impl(&mut self, node: &GlobalRef, preserve: bool) {
        with_env(|env| {
            let class = match env.find_class("io/idealyst/runtime/RustKeyboardDismiss") {
                Ok(c) => c,
                Err(_) => {
                    let _ = env.exception_clear();
                    return;
                }
            };
            let _ = env.call_static_method(
                &class,
                "setPreservesFocus",
                "(Landroid/view/View;Z)V",
                &[JValue::Object(node.as_obj()), JValue::Bool(preserve as u8)],
            );
            let _ = env.exception_clear();
        });
    }

    /// Every pressable is a `RustPressDownLayout`; this picks its mode. The
    /// click listener is the one it was created with.
    pub(crate) fn set_pressable_activation_impl(&mut self, node: &GlobalRef, activation: PressActivation) {
        call_bool(node, "setPressDown", activation == PressActivation::Down);
    }

    /// A live `selectable` text is created as a `TextView`
    /// (`create_switchable_text`), so this is its flag. A `RustLabel` only
    /// gets here from a sender that created it as plain text (the
    /// runtime-server wire, which carries no "switchable"); it can't select.
    pub(crate) fn set_text_selectable_impl(&mut self, node: &GlobalRef, selectable: bool) {
        let is_text_view = with_env(|env| crate::imp::is_text_view(env, &node.as_obj()));
        if !is_text_view {
            log::warn!("set_text_selectable({selectable}) on a text created without selection support");
            return;
        }
        call_bool(node, "setTextIsSelectable", selectable);
    }

    /// Re-attach the avoider with the new settings, from an unshifted view.
    pub(crate) fn update_keyboard_avoiding_impl(&mut self, node: &GlobalRef, avoid: runtime_shared::KeyboardAvoid) {
        soft_keyboard::unregister(self, Self::node_key(node));
        with_env(|env| {
            let _ = env.call_method(node.as_obj(), "setTranslationY", "(F)V", &[JValue::Float(0.0)]);
            let _ = env.exception_clear();
        });
        let layout = self.layout_for_view(node);
        self.layout.set_keyboard_padding(layout, 0.0);
        soft_keyboard::mark(self, node, avoid);
        scheduler::schedule_layout_pass_retry(0);
    }

    pub(crate) fn update_scroll_end_threshold_impl(&mut self, node: &GlobalRef, px: f32) {
        if let Some(watch) = self.live.scroll_ends.get(&Self::node_key(node)) {
            watch.borrow_mut().set_threshold(px);
        }
    }

    pub(crate) fn update_virtualizer_layout_impl(
        &mut self,
        node: &GlobalRef,
        overscan: f32,
        layout: runtime_shared::VirtualLayout,
    ) {
        primitives::virtualizer::update_layout(self, node, overscan, layout)
    }

    pub(crate) fn update_virtualizer_start_threshold_impl(&mut self, node: &GlobalRef, px: f32) {
        primitives::virtualizer::set_start_threshold(node, px)
    }

    pub(crate) fn update_portal_target_impl(
        &mut self,
        node: &GlobalRef,
        target: runtime_shared::primitives::portal::PortalTarget,
    ) {
        primitives::overlay::update_target(self, node, target)
    }

    pub(crate) fn update_portal_trap_focus_impl(&mut self, node: &GlobalRef, trap: bool) {
        primitives::overlay::update_trap_focus(self, node, trap)
    }

    /// The hint of a `text_input` or a `text_area`; `None` removes it.
    pub(crate) fn update_placeholder_impl(&mut self, node: &GlobalRef, placeholder: Option<&str>) {
        with_env(|env| {
            let hint = match placeholder {
                Some(p) => env.new_string(p).map(JObject::from).unwrap_or_else(|_| JObject::null()),
                None => JObject::null(),
            };
            let _ = env.call_method(node.as_obj(), "setHint", "(Ljava/lang/CharSequence;)V", &[JValue::Object(&hint)]);
            let _ = env.exception_clear();
        });
        self.remeasure(node);
    }

    pub(crate) fn update_text_area_layout_impl(
        &mut self,
        node: &GlobalRef,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
    ) {
        call_bool(node, "setHorizontallyScrolling", !wrap);
        if wrap {
            crate::imp::install_text_area_measure_fn(self, node, min_rows, max_rows);
        } else {
            // The code-editor shape is sized by its style: a plain leaf.
            let layout = self.layout_for_view(node);
            self.layout.set_measure_fn(
                layout,
                Rc::new(|known, _| runtime_layout::Size {
                    width: known.width.unwrap_or(0.0),
                    height: known.height.unwrap_or(0.0),
                }),
            );
        }
        self.remeasure(node);
    }

    fn remeasure(&mut self, node: &GlobalRef) {
        let layout = self.layout_for_view(node);
        self.layout.mark_dirty(layout);
        scheduler::schedule_layout_pass_retry(0);
    }

    pub(crate) fn update_slider_range_impl(&mut self, node: &GlobalRef, min: f32, max: f32, step: Option<f32>) {
        let Some(range) = self.live.sliders.get(&Self::node_key(node)) else { return };
        let next = SliderRange::new(min, max, step);
        range.set(next);
        // The listener ignores what `setMax` does to the progress
        // (`fromUser = false`); the vocabulary re-sends the value after this.
        primitives::slider::set_resolution(node, next.resolution);
    }

    pub(crate) fn update_activity_indicator_color_impl(&mut self, node: &GlobalRef, color: Option<&Color>) {
        let key = Self::node_key(node);
        if !self.glyph_tints.contains(&key) {
            return;
        }
        if color.is_some() {
            self.glyph_tints.set_explicit(key);
            primitives::activity_indicator::paint_tint(node, color);
            return;
        }
        // Back to what a spinner created without a `color` shows: its own
        // style's colour, else the theme's.
        self.glyph_tints.register(key, None);
        let sheet = self.live.spinner_sheet_colors.get(&key).cloned();
        if let Some(c) = &sheet {
            let rules = StyleRules { color: Some(Tokenized::Literal(c.clone())), ..Default::default() };
            self.glyph_tints.update(&key, &rules);
        }
        primitives::activity_indicator::paint_tint(node, sheet.as_ref());
    }
}
