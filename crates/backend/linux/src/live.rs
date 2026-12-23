//! Live setters: a prop that changes after mount is written into the node's
//! existing widget, never by rebuilding the element.
//!
//! The vocabulary calls these only for live (`Value::Dyn`) props. The
//! `newcore.rs` caps impls forward here.
//!
//! Three of them have nothing to write on GTK, matching what creation does:
//! `create_button` draws no icons, a link has no new tab, and a desktop has
//! no soft keyboard to avoid. Those are empty overrides in `newcore.rs`,
//! since the trait defaults panic.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk4::prelude::*;

use runtime_shared::primitives::portal::PortalTarget;
use runtime_shared::primitives::scroll_view::EndReach;
use runtime_shared::{Color, PressActivation, StyleRules, Tokenized, VirtualLayout};

use crate::{portal, text_area, virtualizer, LinuxBackend, LinuxNode};

/// What a node needs kept so a later prop change can reach it. Cleared per
/// node by [`LiveState::forget`], from `forget_node`.
#[derive(Default)]
pub(crate) struct LiveState {
    /// Pressables: which moment of a press fires, read by the node's one
    /// activation gesture.
    pub pressable_modes: HashMap<u64, Rc<Cell<PressActivation>>>,
    /// Focus-preserving regions (see [`PreserveFocus`]).
    preserve_focus: HashMap<u64, PreserveFocus>,
    /// The end-reached watcher of each observed scroller.
    pub scroll_ends: HashMap<u64, Rc<RefCell<EndReach>>>,
    /// Whether each portal traps focus, read by its `map` handler.
    pub portal_traps: HashMap<u64, Rc<Cell<bool>>>,
    /// The author style last applied to each portal container, layered over
    /// a new placement.
    pub portal_styles: HashMap<u64, Rc<StyleRules>>,
    /// The `color` each spinner's own style sets, painted again when its
    /// `color` prop goes back to none.
    pub spinner_sheet_colors: HashMap<u64, Color>,
}

impl LiveState {
    /// Entries held, for the per-node state counts.
    pub(crate) fn len(&self) -> usize {
        self.pressable_modes.len()
            + self.preserve_focus.len()
            + self.scroll_ends.len()
            + self.portal_traps.len()
            + self.portal_styles.len()
            + self.spinner_sheet_colors.len()
    }

    pub(crate) fn forget(&mut self, id: u64) {
        self.pressable_modes.remove(&id);
        self.preserve_focus.remove(&id);
        self.scroll_ends.remove(&id);
        self.portal_traps.remove(&id);
        self.portal_styles.remove(&id);
        self.spinner_sheet_colors.remove(&id);
    }
}

/// A region a press inside of moves no focus: a combobox's option menu keeps
/// its text input focused (web cancels `pointerdown`'s default).
///
/// GTK has no such default to cancel; each widget grabs focus from its own
/// click gesture when `focus-on-click` is set. So a capture-phase gesture on
/// the region, which runs before any descendant's, turns the flag off along
/// the pressed widget's chain. Doing it per press covers children mounted
/// after the mark. A press on a text-entry widget is left alone, so a search
/// field inside the region can still be clicked into (as on web).
struct PreserveFocus {
    gesture: gtk4::GestureClick,
    /// The widgets this region turned `focus-on-click` off on, to restore.
    turned_off: Rc<RefCell<Vec<gtk4::glib::WeakRef<gtk4::Widget>>>>,
}

/// The name of a preserve-focus region's gesture.
const PRESERVE_GESTURE_NAME: &str = "idealyst-preserve-focus";

fn is_text_entry(w: &gtk4::Widget) -> bool {
    w.is::<gtk4::Entry>() || w.is::<gtk4::Text>() || w.is::<gtk4::TextView>()
}

/// Turn `focus-on-click` off from `target` up to `region`, unless the press
/// is inside a text-entry widget.
fn keep_focus_on_press(
    region: &gtk4::Widget,
    target: gtk4::Widget,
    turned_off: &RefCell<Vec<gtk4::glib::WeakRef<gtk4::Widget>>>,
) {
    let mut chain = Vec::new();
    let mut next = Some(target);
    while let Some(w) = next {
        if is_text_entry(&w) {
            return;
        }
        let done = &w == region;
        next = w.parent();
        chain.push(w);
        if done {
            break;
        }
    }
    let mut turned_off = turned_off.borrow_mut();
    turned_off.retain(|w| w.upgrade().is_some());
    for w in chain {
        if w.gets_focus_on_click() {
            w.set_focus_on_click(false);
            turned_off.push(w.downgrade());
        }
    }
}

/// The keyboard step of a slider: the author's `step`, else 1% of the range
/// (a fixed `1.0` would make one arrow press jump end to end on a
/// `0.0..=1.0` slider).
pub(crate) fn slider_increment(min: f32, max: f32, step: Option<f32>) -> f64 {
    step.filter(|s| *s > 0.0).unwrap_or((max - min).abs() / 100.0).max(f32::EPSILON) as f64
}

/// The decimals a `GtkScale` rounds its value to for a step, as
/// `gtk_scale_new_with_range` picks them.
fn slider_digits(increment: f64) -> i32 {
    if increment >= 1.0 {
        0
    } else {
        (increment.log10().floor().abs() as i32).min(5)
    }
}

impl LinuxBackend {
    // --- focus -----------------------------------------------------------

    /// `mark_preserves_focus` / a live `preserves_focus`.
    pub(crate) fn set_preserves_focus(&mut self, node: &LinuxNode, preserve: bool) {
        let widget = node.widget.clone();
        if !preserve {
            if let Some(region) = self.live.preserve_focus.remove(&node.id) {
                widget.remove_controller(&region.gesture);
                for w in region.turned_off.borrow().iter().filter_map(|w| w.upgrade()) {
                    w.set_focus_on_click(true);
                }
            }
            return;
        }
        if self.live.preserve_focus.contains_key(&node.id) {
            return;
        }
        let gesture = gtk4::GestureClick::new();
        gesture.set_name(Some(PRESERVE_GESTURE_NAME));
        gesture.set_button(0);
        gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let turned_off: Rc<RefCell<Vec<gtk4::glib::WeakRef<gtk4::Widget>>>> = Default::default();
        let list = turned_off.clone();
        gesture.connect_pressed(move |g, _, x, y| {
            let Some(region) = g.widget() else { return };
            let Some(target) = region.pick(x, y, gtk4::PickFlags::DEFAULT) else { return };
            keep_focus_on_press(&region, target, &list);
        });
        widget.add_controller(gesture.clone());
        self.live.preserve_focus.insert(node.id, PreserveFocus { gesture, turned_off });
    }

    // --- pressable -------------------------------------------------------

    pub(crate) fn set_pressable_activation(&mut self, node: &LinuxNode, activation: PressActivation) {
        if let Some(mode) = self.live.pressable_modes.get(&node.id) {
            mode.set(activation);
        }
    }

    // --- text ------------------------------------------------------------

    pub(crate) fn set_text_selectable(&mut self, node: &LinuxNode, selectable: bool) {
        if let Some(label) = node.widget.downcast_ref::<gtk4::Label>() {
            label.set_selectable(selectable);
        }
    }

    // --- scrolling and lists ---------------------------------------------

    pub(crate) fn update_scroll_end_threshold(&mut self, node: &LinuxNode, px: f32) {
        if let Some(reach) = self.live.scroll_ends.get(&node.id) {
            reach.borrow_mut().set_threshold(px);
        }
    }

    pub(crate) fn update_virtualizer_layout(&mut self, node: &LinuxNode, overscan: f32, layout: VirtualLayout) {
        virtualizer::set_layout(node.id, overscan, layout);
    }

    pub(crate) fn update_virtualizer_start_threshold(&mut self, node: &LinuxNode, px: f32) {
        virtualizer::set_start_threshold(node.id, px);
    }

    // --- text area -------------------------------------------------------

    /// Install the soft-wrap measure for text area `id`, reading its current
    /// hint, rows and wrap. An unwrapped area (the code-editor shape) is
    /// sized by its style, so it measures as a plain leaf.
    pub(crate) fn install_area_measure(&mut self, id: u64) {
        let Some(ta) = self.text_areas.get(&id) else { return };
        let (view, font) = (ta.view.clone(), ta.font.clone());
        let (wrap, rows, hint) = (ta.wrap.clone(), ta.rows.clone(), ta.hint.clone());
        let layout = ta.layout;
        self.layout.set_measure_fn(
            layout,
            Rc::new(move |known, available| {
                if !wrap.get() {
                    return runtime_layout::Size {
                        width: known.width.unwrap_or(0.0),
                        height: known.height.unwrap_or(0.0),
                    };
                }
                let (min, max) = rows.get();
                text_area::measure(&view, hint.borrow().as_deref(), &font.borrow(), min, max, known, available)
            }),
        );
    }

    pub(crate) fn update_text_area_placeholder(&mut self, node: &LinuxNode, placeholder: Option<&str>) {
        let Some(ta) = self.text_areas.get_mut(&node.id) else { return };
        *ta.hint.borrow_mut() = placeholder.map(str::to_string);
        match (placeholder, ta.placeholder.as_ref()) {
            // A removed hint stays as an empty label. An overlay child hangs
            // off the view's inner `GtkTextViewChild`, where
            // `gtk_text_view_remove` does not find it, and unparenting it by
            // hand leaves that child snapshotting a widget it no longer owns.
            (text, Some((label, _))) => label.set_text(text.unwrap_or("")),
            (Some(text), None) => {
                let label = text_area::install_placeholder(&ta.view, text);
                ta.placeholder = Some((label, ta.view.clone()));
            }
            (None, None) => {}
        }
        // An empty area is as tall as its hint.
        self.remeasure(node);
    }

    pub(crate) fn update_text_area_layout(
        &mut self,
        node: &LinuxNode,
        wrap: bool,
        min_rows: Option<u32>,
        max_rows: Option<u32>,
    ) {
        let Some(ta) = self.text_areas.get(&node.id) else { return };
        ta.wrap.set(wrap);
        ta.rows.set((min_rows, max_rows));
        ta.view.set_wrap_mode(if wrap { gtk4::WrapMode::WordChar } else { gtk4::WrapMode::None });
        if let Some(scrolled) = node.widget.downcast_ref::<gtk4::ScrolledWindow>() {
            let across = if wrap { gtk4::PolicyType::Never } else { gtk4::PolicyType::Automatic };
            scrolled.set_policy(across, gtk4::PolicyType::Automatic);
        }
        if !wrap {
            if let Some((label, _)) = ta.placeholder.as_ref() {
                label.set_size_request(-1, -1);
            }
        }
        self.install_area_measure(node.id);
        self.remeasure(node);
    }

    fn remeasure(&mut self, node: &LinuxNode) {
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            self.layout.mark_dirty(layout);
        }
        node.widget.queue_resize();
    }

    // --- slider and spinner ----------------------------------------------

    pub(crate) fn update_slider_range(&mut self, node: &LinuxNode, min: f32, max: f32, step: Option<f32>) {
        let Some(scale) = node.widget.downcast_ref::<gtk4::Scale>() else { return };
        let increment = slider_increment(min, max, step);
        // `set_range` clamps the value and fires `value-changed`.
        self.guarded_write(node.id, || {
            scale.set_range(min as f64, max as f64);
            scale.set_increments(increment, 10.0 * increment);
            scale.set_digits(slider_digits(increment));
        });
    }

    pub(crate) fn update_activity_indicator_color(&mut self, node: &LinuxNode, color: Option<&Color>) {
        if !self.glyph_tints.contains(&node.id) {
            return;
        }
        if color.is_some() {
            self.glyph_tints.set_explicit(node.id);
            self.set_spinner_tint(node.id, color);
            return;
        }
        // Back to what a spinner created without a `color` shows: its own
        // style's colour, else the theme's.
        self.glyph_tints.register(node.id, None);
        let sheet = self.live.spinner_sheet_colors.get(&node.id).cloned();
        if let Some(c) = &sheet {
            let rules = StyleRules { color: Some(Tokenized::Literal(c.clone())), ..Default::default() };
            self.glyph_tints.update(&node.id, &rules);
        }
        self.set_spinner_tint(node.id, sheet.as_ref());
    }

    // --- portal ----------------------------------------------------------

    pub(crate) fn update_portal_target(&mut self, node: &LinuxNode, target: PortalTarget) {
        if !self.portal_roots.contains(&node.id) {
            return;
        }
        if let PortalTarget::Anchor { target: anchor, side, align, offset, collision_insets } = &target {
            // A new placer only when the intent changed: it remembers the
            // side it settled on, and a re-sent target must not re-pick it.
            let intent = (*side, *align, *offset, *collision_insets);
            if self.portal_anchors.get(&node.id).is_none_or(|spec| spec.intent != intent) {
                self.portal_anchors.insert(
                    node.id,
                    portal::AnchorSpec::new(anchor.clone(), *side, *align, *offset, *collision_insets),
                );
            }
        }
        if let Some(layout) = self.nodes.get(&node.id).map(|s| s.layout) {
            let placement = portal::placement_style(&target);
            match self.live.portal_styles.get(&node.id) {
                Some(style) => {
                    self.layout.set_author_style(layout, &placement.clone().merge(style));
                }
                None => {
                    self.layout.set_style(layout, &placement);
                }
            }
            self.portal_placements.insert(node.id, placement);
            self.layout.mark_dirty(layout);
        }
        node.widget.queue_resize();
    }

    pub(crate) fn update_portal_trap_focus(&mut self, node: &LinuxNode, trap: bool) {
        let Some(flag) = self.live.portal_traps.get(&node.id) else { return };
        flag.set(trap);
        node.widget.set_focusable(trap);
        if trap && node.widget.is_mapped() {
            node.widget.grab_focus();
        }
    }
}
