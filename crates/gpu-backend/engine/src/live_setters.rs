//! The live setters: each updates a mounted node in place, as web's does.
//! The `caps` impls in `newcore` delegate here.

use std::rc::Rc;

use runtime_shared::primitives::portal::{
    anchored_container_rules, AnchoredPlacer, PortalTarget, ViewportPlacement, ANCHOR_EDGE_GAP,
};
use runtime_shared::{
    AlignItems, Color, FlexDirection, JustifyContent, KeyboardAvoid, KeyboardAvoidBehavior,
    PressActivation, StyleRules,
};

use crate::backend_impl::WgpuBackend;
use crate::node::{NodeKind, WgpuNode};
use crate::scheduler::request_redraw;

impl WgpuBackend {
    /// Turning selection off also drops a selection that covers the text,
    /// which would otherwise stay painted.
    pub(crate) fn set_text_selectable_impl(&mut self, node: &WgpuNode, selectable: bool) {
        node.borrow_mut().selectable = selectable;
        if !selectable && self.text_selection.as_ref().is_some_and(|s| s.range_in(node).is_some()) {
            self.set_text_selection(None);
        }
        request_redraw();
    }

    pub(crate) fn set_pressable_activation_impl(
        &mut self,
        node: &WgpuNode,
        on_press: Rc<dyn Fn()>,
        new_activation: PressActivation,
    ) {
        if let NodeKind::Pressable { on_click, activation } = &mut node.borrow_mut().kind {
            *on_click = Rc::new(move || {
                on_press();
                request_redraw();
            });
            *activation = new_activation;
        }
    }

    pub(crate) fn update_text_area_placeholder_impl(&mut self, node: &WgpuNode, text: Option<&str>) {
        let (layout, shown) = {
            let mut data = node.borrow_mut();
            let layout = data.layout;
            let NodeKind::TextArea { value, placeholder, .. } = &mut data.kind else { return };
            *placeholder = text.map(str::to_string);
            (layout, value.is_empty().then(|| text.unwrap_or("").to_string()))
        };
        // Only an empty area draws (and measures) its placeholder.
        if let Some(shown) = shown {
            self.text.borrow_mut().set_text(&mut self.font_system.borrow_mut(), layout, &shown);
            self.layout.mark_dirty(layout);
        }
        request_redraw();
    }

    pub(crate) fn update_text_area_layout_impl(
        &mut self,
        node: &WgpuNode,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
    ) {
        let layout = node.borrow().layout;
        self.text.borrow_mut().mark_text_area(&mut self.font_system.borrow_mut(), layout, wrap);
        self.install_text_area_measure(layout, min_rows, max_rows);
        self.layout.mark_dirty(layout);
        request_redraw();
    }

    /// The value is clamped into the new range, as a range input's is.
    pub(crate) fn update_slider_range_impl(
        &mut self,
        node: &WgpuNode,
        new_min: f32,
        new_max: f32,
        new_step: Option<f32>,
    ) {
        if let NodeKind::Slider { value, min, max, step, .. } = &mut node.borrow_mut().kind {
            *min = new_min;
            *max = new_max;
            *step = new_step;
            *value = value.max(new_min).min(new_max.max(new_min));
        }
        request_redraw();
    }

    pub(crate) fn update_activity_indicator_color_impl(&mut self, node: &WgpuNode, new: Option<&Color>) {
        if let NodeKind::ActivityIndicator { color, .. } = &mut node.borrow_mut().kind {
            *color = new.map(crate::style_convert::parse_color);
        }
        request_redraw();
    }

    pub(crate) fn update_keyboard_avoiding_impl(&mut self, node: &WgpuNode, avoid: KeyboardAvoid) {
        let Some(avoider) = self
            .keyboard_avoiders
            .iter_mut()
            .find(|a| a.node.upgrade().is_some_and(|n| Rc::ptr_eq(&n, node)))
        else {
            return self.mark_keyboard_avoiding_impl(node, avoid);
        };
        // Take back what the old behaviour applied; the next frame's avoider
        // pass applies the new one.
        if avoider.applied != 0.0 {
            match avoider.avoid.behavior {
                KeyboardAvoidBehavior::Padding => {
                    let layout = node.borrow().layout;
                    self.layout.set_keyboard_padding(layout, 0.0);
                }
                KeyboardAvoidBehavior::Translate => node.borrow_mut().keyboard_lift = 0.0,
            }
        }
        avoider.avoid = avoid;
        avoider.applied = 0.0;
        avoider.lift = None;
        request_redraw();
    }

    /// Re-place (or re-anchor) a portal; its content stays mounted.
    pub(crate) fn update_portal_target_impl(&mut self, node: &WgpuNode, new: PortalTarget) {
        let new = crate::backend_impl::named_portal_fallback(new);
        let new_placer = match &new {
            PortalTarget::Anchor { side, align, offset, collision_insets, .. } => Some(std::cell::Cell::new(
                AnchoredPlacer::new(*side, *align, *offset, ANCHOR_EDGE_GAP)
                    .with_collision_insets(*collision_insets),
            )),
            _ => None,
        };
        let mut rules = match &new {
            PortalTarget::Viewport(placement) => {
                runtime_shared::primitives::portal::viewport_container_rules(*placement)
            }
            _ => anchored_container_rules(),
        };
        // `set_style` keeps an undeclared flex field, which would carry the
        // old placement's alignment over.
        rules.flex_direction.get_or_insert(FlexDirection::Column);
        rules.justify_content.get_or_insert(JustifyContent::FlexStart);
        rules.align_items.get_or_insert(AlignItems::Stretch);
        rules.position = Some(runtime_shared::Position::Absolute);
        let layout = {
            let mut data = node.borrow_mut();
            let layout = data.layout;
            let NodeKind::Portal { target, placer, .. } = &mut data.kind else { return };
            *target = new;
            *placer = new_placer;
            layout
        };
        self.layout.set_style(layout, &rules);
        self.layout.mark_dirty(layout);
        request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use runtime_shared::accessibility::AccessibilityProps;
    use runtime_shared::primitives::activity_indicator::ActivityIndicatorSize;
    use runtime_shared::{Length, Tokenized, VirtualLayout, VirtualizerCallbacks};
    use runtime_vocabulary::caps::{
        ActivityIndicatorOps, InputOps, PortalOps, PressableOps, ScrollOps, SliderOps,
        TextInputOps, TextOps, ViewOps, VirtualizerOps,
    };

    use super::*;
    use crate::backend_impl::a11y_tests::make_backend;

    fn px(v: f32) -> Option<Tokenized<Length>> {
        Some(Tokenized::Literal(Length::Px(v)))
    }

    fn sized(w: f32, h: f32) -> Rc<StyleRules> {
        Rc::new(StyleRules { width: px(w), height: px(h), ..Default::default() })
    }

    #[test]
    fn live_flags_and_values_change_the_mounted_node() {
        let mut b = make_backend();
        let a11y = AccessibilityProps::default();

        let view = b.create_view(&a11y);
        b.set_preserves_focus(&view, true);
        assert!(view.borrow().preserves_focus);
        b.set_preserves_focus(&view, false);
        assert!(!view.borrow().preserves_focus);

        let text = b.create_switchable_text("words", false, &a11y);
        assert!(!text.borrow().selectable);
        b.set_text_selectable(&text, true);
        assert!(text.borrow().selectable);

        let pressed = Rc::new(Cell::new(0));
        let pressable = b.create_pressable(Rc::new(|| {}), &a11y);
        let p = pressed.clone();
        b.set_pressable_activation(&pressable, Rc::new(move || p.set(p.get() + 1)), PressActivation::Down);
        let NodeKind::Pressable { on_click, activation } = &pressable.borrow().kind else { panic!() };
        assert_eq!(activation, &PressActivation::Down);
        on_click();
        assert_eq!(pressed.get(), 1);

        let slider = b.create_slider(8.0, 0.0, 10.0, None, Rc::new(|_| {}), &a11y);
        b.update_slider_range(&slider, 0.0, 5.0, Some(1.0));
        let NodeKind::Slider { value, max, step, .. } = &slider.borrow().kind else { panic!() };
        assert_eq!((*value, *max, *step), (5.0, 5.0, Some(1.0)));

        let spinner = b.create_activity_indicator(ActivityIndicatorSize::Small, None, &a11y);
        b.update_activity_indicator_color(&spinner, Some(&Color("#ff0000".into())));
        let NodeKind::ActivityIndicator { color, .. } = &spinner.borrow().kind else { panic!() };
        assert!(color.is_some());
    }

    #[test]
    fn live_text_area_and_portal_and_list_relayout() {
        let backend = Rc::new(RefCell::new(make_backend()));
        let a11y = AccessibilityProps::default();
        let lay_out = || crate::renderer::lay_out(&backend, [400.0, 600.0]);

        let (area, portal, strip, list, rows) = {
            let mut b = backend.borrow_mut();
            let mut root = b.create_view(&a11y);
            let area = b.create_text_area("", None, true, None, None, Rc::new(|_| {}), None, &a11y);
            b.apply_style_impl(&area, &Rc::new(StyleRules { width: px(140.0), ..Default::default() }));
            b.insert_impl(&mut root, area.clone());

            let mut portal =
                b.create_portal(PortalTarget::Viewport(ViewportPlacement::Center), None, false, &a11y);
            let strip = b.create_view(&a11y);
            b.apply_style_impl(&strip, &sized(100.0, 50.0));
            b.insert_impl(&mut portal, strip.clone());
            b.insert_impl(&mut root, portal.clone());

            let rows: Rc<RefCell<Vec<WgpuNode>>> = Rc::default();
            let (made, weak) = (rows.clone(), Rc::downgrade(&backend));
            let callbacks = VirtualizerCallbacks {
                item_count: Rc::new(|| 4),
                item_key: Rc::new(|i| i as u64),
                item_size: Rc::new(|_| 50.0),
                measure_sizes: false,
                mount_item: Rc::new(move |i| {
                    let backend = weak.upgrade().expect("backend");
                    let node = backend.borrow_mut().create_view(&AccessibilityProps::default());
                    made.borrow_mut().push(node.clone());
                    (node, i as u64)
                }),
                release_item: Rc::new(|_| {}),
                set_measured_size: Rc::new(|_, _| {}),
                on_scroll: None,
                item_changed: None,
            };
            let list = b.create_virtualizer(callbacks, 0.0, VirtualLayout::default(), &a11y);
            b.apply_style_impl(&list, &sized(400.0, 300.0));
            b.insert_impl(&mut root, list.clone());
            b.finish_impl(root);
            (area, portal, strip, list, rows)
        };
        let frame = |node: &WgpuNode| {
            let layout = node.borrow().layout;
            backend.borrow().layout.frame_of(layout)
        };

        // Text area: the placeholder wraps to more lines, row bounds cap it.
        lay_out();
        let one_line = frame(&area).height;
        backend.borrow_mut().update_text_area_placeholder(
            &area,
            Some("Reply here: Enter sends the message and Shift+Enter starts a new line"),
        );
        lay_out();
        assert!(frame(&area).height > one_line);
        backend.borrow_mut().update_text_area_layout(&area, true, None, Some(1));
        lay_out();
        assert_eq!(frame(&area).height, one_line);

        // Portal: the content moves, without remounting.
        assert_eq!(frame(&strip).y, 275.0);
        let place = |placement| {
            backend.borrow_mut().update_portal_target(&portal, PortalTarget::Viewport(placement));
            lay_out();
            frame(&strip)
        };
        assert_eq!(place(ViewportPlacement::Bottom).y, 550.0);
        let full = place(ViewportPlacement::FullScreen);
        assert_eq!((full.x, full.y), (0.0, 0.0));
        assert_eq!(place(ViewportPlacement::Center).y, 275.0);

        // List: two lanes put the second row beside the first.
        let second = rows.borrow()[1].clone();
        assert!(frame(&second).y > 0.0);
        let mut two = VirtualLayout::default();
        two.lanes = runtime_shared::primitives::virtualizer::Lanes::Fixed(2);
        backend.borrow_mut().update_virtualizer_layout(&list, 0.0, two);
        lay_out();
        lay_out();
        assert_eq!(frame(&second).y, 0.0);
        assert!(frame(&second).x > 0.0);

        // Thresholds land on the watcher and the anchor driver.
        backend.borrow_mut().update_scroll_end_threshold(&list, 10.0);
        backend.borrow_mut().update_virtualizer_start_threshold(&list, 10.0);
    }
}
